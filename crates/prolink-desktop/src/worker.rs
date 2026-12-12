// SPDX-License-Identifier: GPL-3.0-only

//! The worker thread: it owns a tokio runtime and does everything that is not
//! drawing. The UI sends [`Command`]s and drains [`Event`]s; after every event
//! the worker asks egui for a repaint, so the UI never has to poll.

use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use eframe::egui;
use prolink::Interface;
use prolink::adapters::{self, Policy};
use tokio_util::sync::CancellationToken;

use crate::listen::{self, DeckRow, DeckTile, ListenStatus, SCAN_SECONDS};
use crate::text::{ADAPTER_LIMIT, LABEL_LIMIT, clean};

/// How long the runtime may take to wind down after `Shutdown`.
const SHUTDOWN_GRACE: Duration = Duration::from_secs(2);

/// What the UI asks the worker to do.
#[derive(Debug)]
pub(crate) enum Command {
    /// List the adapters that may carry Pro DJ Link, and say why if none do.
    RefreshAdapters,
    /// Listen for decks on this adapter for a few seconds, then report them.
    Scan(Interface),
    /// Listen on this adapter continuously: deck list, beat tiles, status.
    StartMonitor(Interface),
    /// End the continuous listener, if one runs.
    StopMonitor,
    /// Stop everything and end the worker thread.
    Shutdown,
}

/// What the worker tells the UI.
#[derive(Debug)]
pub(crate) enum Event {
    /// The eligible wired adapters (or why listing failed), and, when there
    /// are none, the reason to show the user.
    Adapters(Result<Vec<Interface>, String>, Option<&'static str>),
    /// The devices heard so far (the result of a scan, or a changed monitor list).
    Decks(Vec<DeckRow>),
    /// One deck's beat state changed.
    Tile(DeckTile),
    /// What the listener says about itself.
    Listen(ListenStatus),
}

/// The adapters the desktop may use, always under the strict wired policy.
fn adapters_event() -> Event {
    let listed = adapters::eligible(Policy::StrictWired);
    let reason = match &listed {
        Ok(found) if !found.is_empty() => None,
        _ => adapters::diagnose(Policy::StrictWired),
    };
    Event::Adapters(
        listed
            .map(|found| {
                found
                    .into_iter()
                    .map(|mut interface| {
                        interface.name = clean(&interface.name, ADAPTER_LIMIT);
                        interface
                    })
                    .collect()
            })
            .map_err(|error| clean(&error.to_string(), LABEL_LIMIT)),
        reason,
    )
}

/// Send `event` and wake the UI.
fn emit(ctx: &egui::Context, events: &Sender<Event>, event: Event) {
    // A closed channel means the UI is gone; there is nobody to tell.
    if events.send(event).is_ok() {
        ctx.request_repaint();
    }
}

/// The worker's main loop, on its own thread.
fn run(ctx: &egui::Context, commands: &Receiver<Command>, events: &Sender<Event>) {
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            let message = clean(&format!("cannot start the worker: {error}"), LABEL_LIMIT);
            emit(ctx, events, Event::Adapters(Err(message), None));
            return;
        }
    };
    let mut listener: Option<CancellationToken> = None;
    // `recv` fails only when the UI dropped its sender: treat it as Shutdown.
    while let Ok(command) = commands.recv() {
        match command {
            Command::RefreshAdapters => {
                let (ctx, events) = (ctx.clone(), events.clone());
                // Listing interfaces is a blocking system call.
                runtime.spawn_blocking(move || emit(&ctx, &events, adapters_event()));
            }
            Command::Scan(interface) => {
                let (ctx, events) = (ctx.clone(), events.clone());
                runtime.spawn(async move {
                    let event = match listen::scan(interface, SCAN_SECONDS).await {
                        Ok(rows) => Event::Decks(rows),
                        Err(error) => Event::Listen(ListenStatus::Failed {
                            reason: clean(&format!("scan failed: {error}"), LABEL_LIMIT),
                        }),
                    };
                    emit(&ctx, &events, event);
                });
            }
            Command::StartMonitor(interface) => {
                if let Some(running) = listener.take() {
                    running.cancel();
                    emit(ctx, events, Event::Listen(ListenStatus::Stopped));
                }
                let stop = CancellationToken::new();
                listener = Some(stop.clone());
                let (ctx, events) = (ctx.clone(), events.clone());
                runtime.spawn(listen::monitor(
                    interface,
                    move |event| emit(&ctx, &events, event),
                    stop,
                ));
            }
            Command::StopMonitor => {
                if let Some(running) = listener.take() {
                    running.cancel();
                }
                emit(ctx, events, Event::Listen(ListenStatus::Stopped));
            }
            Command::Shutdown => {
                if let Some(running) = listener.take() {
                    running.cancel();
                }
                break;
            }
        }
    }
    runtime.shutdown_timeout(SHUTDOWN_GRACE);
}

/// Start the worker thread.
///
/// The returned sender takes commands, the receiver yields events, and the
/// handle joins the thread after a [`Command::Shutdown`].
pub(crate) fn spawn(ctx: egui::Context) -> (Sender<Command>, Receiver<Event>, JoinHandle<()>) {
    let (command_tx, command_rx) = mpsc::channel();
    let (event_tx, event_rx) = mpsc::channel();
    let handle = thread::spawn(move || run(&ctx, &command_rx, &event_tx));
    (command_tx, event_rx, handle)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn refresh_answers_and_shutdown_joins() {
        let (commands, events, handle) = spawn(egui::Context::default());
        commands.send(Command::RefreshAdapters).unwrap();
        let Event::Adapters(listed, reason) = events.recv_timeout(Duration::from_secs(20)).unwrap()
        else {
            panic!("expected the adapter list");
        };
        // Whatever this machine has, an empty or failed answer explains itself.
        if !listed.as_ref().is_ok_and(|found| !found.is_empty()) {
            assert!(reason.is_some(), "no adapters but no reason given");
        }
        commands.send(Command::Shutdown).unwrap();
        handle.join().unwrap();
    }
}
