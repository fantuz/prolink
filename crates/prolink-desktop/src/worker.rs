// SPDX-License-Identifier: GPL-3.0-only

//! The worker thread: it owns a tokio runtime and does everything that is not
//! drawing. The UI sends [`Command`]s and drains [`Event`]s; after every event
//! the worker asks egui for a repaint, so the UI never has to poll.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use eframe::egui;
use prolink::Interface;
use prolink::adapters::{self, Policy};
use prolink_cli::doctor::Report;
use tokio_util::sync::CancellationToken;

use crate::check;
use crate::listen::{self, DeckRow, DeckTile, ListenStatus, SCAN_SECONDS};
use crate::share::{self, ShareEvent, ShareRequest, ShareStatus, Supervisor};
use crate::test_deck;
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
    /// Check the export under `root`; `analysis` also validates analysis files.
    Check { root: PathBuf, analysis: bool },
    /// Check, verify and start sharing; refused while a listener runs.
    StartShare {
        request: ShareRequest,
        /// Development-only helper folder (`--helper-dir`).
        helper_dir: Option<PathBuf>,
    },
    /// Close the helper's supervision pipe, so it ejects and exits.
    StopShare,
    /// Ask the simulated deck on this computer (loopback only; no LINK socket).
    TestDeck(prolink_cli::test_deck::Request),
    /// Ask the user for the export folder, in a native dialog.
    PickFolder,
    /// Ask the user where to save the report, in a native dialog.
    PickReportFile,
    /// Stop everything and end the worker thread. A running share is stopped
    /// first and given its full grace to eject, so this can take up to
    /// [`share::STOP_GRACE`] and a little more.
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
    /// The export check finished, or its task failed.
    Checked(Result<Report, String>),
    /// The folder the user picked, or `None` when they cancelled.
    FolderPicked(Option<PathBuf>),
    /// The report path the user picked, or `None` when they cancelled.
    ReportFilePicked(Option<PathBuf>),
    /// What the sharing supervisor reported.
    Share(ShareEvent),
    /// The Test Deck probe's report, or why it failed.
    TestDeck(Result<serde_json::Value, String>),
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

/// The running continuous listener.
#[derive(Debug)]
struct Listener {
    stop: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

/// End the listener, if any, and say so only if it was still running. A
/// session that ended by itself (failure, adapter change) has already
/// reported; a `Stopped` now would idle whatever replaces it.
fn retire(listener: &mut Option<Listener>, emit: impl Fn(Event)) {
    if let Some(running) = listener.take() {
        let live = !running.task.is_finished();
        running.stop.cancel();
        if live {
            emit(Event::Listen(ListenStatus::Stopped));
        }
    }
}

/// A notifier that forwards supervisor events to the UI.
fn share_notifier(ctx: &egui::Context, events: &Sender<Event>) -> share::Notify {
    let (ctx, events) = (ctx.clone(), events.clone());
    Arc::new(move |event| emit(&ctx, &events, Event::Share(event)))
}

/// Start sharing unless a session already runs. The checks run here, on the
/// worker thread, so a share can never be spawned behind a `Shutdown`: the
/// commands queue meanwhile, and the UI stays responsive.
fn start_share(
    emit: impl Fn(Event),
    notify: share::Notify,
    sharing: &mut Option<Supervisor>,
    listening: bool,
    request: &ShareRequest,
    helper_dir: Option<&Path>,
) {
    let refuse = |reason: &str| {
        emit(Event::Share(ShareEvent::Status(ShareStatus::Failed(
            reason.to_owned(),
        ))));
    };
    if listening {
        refuse("Stop listening first");
    } else if sharing.as_ref().is_some_and(Supervisor::running) {
        // Not a status: the running share must not look finished.
        emit(Event::Share(ShareEvent::Line(
            "Sharing is already running.".to_owned(),
        )));
    } else {
        // A finished supervisor, if any, is dropped (it returns at once).
        *sharing = None;
        match share::start_checked(request, helper_dir, notify) {
            Ok(started) => *sharing = Some(started),
            Err(reason) => refuse(&reason),
        }
    }
}

/// Open a native dialog as a task, so the worker keeps serving commands:
/// the report save dialog when `save`, otherwise the export folder picker.
fn open_dialog(
    runtime: &tokio::runtime::Runtime,
    ctx: &egui::Context,
    events: &Sender<Event>,
    save: bool,
) {
    let (ctx, events) = (ctx.clone(), events.clone());
    runtime.spawn(async move {
        let event = if save {
            let picked = rfd::AsyncFileDialog::new()
                .set_title("Save the export report")
                .set_file_name(check::DEFAULT_REPORT_NAME)
                .add_filter("JSON report", &["json"])
                .save_file()
                .await;
            Event::ReportFilePicked(picked.map(|handle| handle.path().to_path_buf()))
        } else {
            let picked = rfd::AsyncFileDialog::new()
                .set_title("Choose the folder containing PIONEER")
                .pick_folder()
                .await;
            Event::FolderPicked(picked.map(|handle| handle.path().to_path_buf()))
        };
        emit(&ctx, &events, event);
    });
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
    let mut listener: Option<Listener> = None;
    let mut sharing: Option<Supervisor> = None;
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
                // The UI refuses this already; never two sessions at once.
                if sharing.as_ref().is_some_and(Supervisor::running) {
                    let reason = "Stop sharing first".to_owned();
                    emit(ctx, events, Event::Listen(ListenStatus::Failed { reason }));
                    continue;
                }
                retire(&mut listener, |event| emit(ctx, events, event));
                let stop = CancellationToken::new();
                let (ctx, events) = (ctx.clone(), events.clone());
                let task = runtime.spawn(listen::monitor(
                    interface,
                    move |event| emit(&ctx, &events, event),
                    stop.clone(),
                ));
                listener = Some(Listener { stop, task });
            }
            Command::Check { root, analysis } => {
                let (ctx, events) = (ctx.clone(), events.clone());
                // Reading a catalog and its files is blocking work.
                runtime.spawn(async move {
                    let result =
                        tokio::task::spawn_blocking(move || check::run_check(&root, analysis))
                            .await
                            .map_err(|error| {
                                clean(&format!("the check stopped: {error}"), LABEL_LIMIT)
                            });
                    emit(&ctx, &events, Event::Checked(result));
                });
            }
            Command::TestDeck(request) => {
                let (ctx, events) = (ctx.clone(), events.clone());
                // The probe is async and ends itself after 25 seconds.
                runtime.spawn(async move {
                    let result = test_deck::run(request).await;
                    emit(&ctx, &events, Event::TestDeck(result));
                });
            }
            Command::PickFolder => open_dialog(&runtime, ctx, events, false),
            Command::PickReportFile => open_dialog(&runtime, ctx, events, true),
            Command::StartShare {
                request,
                helper_dir,
            } => {
                let listening = listener
                    .as_ref()
                    .is_some_and(|running| !running.task.is_finished());
                start_share(
                    |event| emit(ctx, events, event),
                    share_notifier(ctx, events),
                    &mut sharing,
                    listening,
                    &request,
                    helper_dir.as_deref(),
                );
            }
            Command::StopShare => {
                if let Some(running) = &sharing {
                    running.stop();
                }
            }
            Command::StopMonitor => retire(&mut listener, |event| emit(ctx, events, event)),
            Command::Shutdown => break,
        }
    }
    // Shutdown, or the UI is gone.
    if let Some(running) = listener.take() {
        running.stop.cancel();
    }
    // Before the runtime, and not bound by its short timeout: dropping the
    // supervisor closes the helper's stdin and waits for its eject (up to
    // `STOP_GRACE`; the helper is ended only after that). Its statuses still
    // go out while it waits.
    drop(sharing.take());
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

    #[tokio::test]
    async fn a_finished_session_is_retired_without_a_stopped_event() {
        let sent = std::sync::Mutex::new(Vec::new());
        let note = |event| sent.lock().unwrap().push(event);
        // A session that ended by itself (Failed, AdapterChanged).
        let task = tokio::spawn(async {});
        while !task.is_finished() {
            tokio::task::yield_now().await;
        }
        let mut listener = Some(Listener {
            stop: CancellationToken::new(),
            task,
        });
        retire(&mut listener, note);
        assert!(listener.is_none());
        assert!(sent.lock().unwrap().is_empty(), "spurious Stopped");
        // A live session is cancelled and reported.
        let task = tokio::spawn(std::future::pending::<()>());
        let mut listener = Some(Listener {
            stop: CancellationToken::new(),
            task,
        });
        retire(&mut listener, note);
        assert!(matches!(
            sent.lock().unwrap().as_slice(),
            [Event::Listen(ListenStatus::Stopped)]
        ));
    }

    #[test]
    fn share_is_refused_while_listening_and_on_a_blocking_export() {
        let sent = std::sync::Mutex::new(Vec::new());
        let note = |event| sent.lock().unwrap().push(event);
        let notify: share::Notify = Arc::new(|_: ShareEvent| panic!("nothing may start"));
        let empty =
            std::env::temp_dir().join(format!("prolink-worker-share-{}", std::process::id()));
        std::fs::create_dir_all(&empty).unwrap();
        let request = ShareRequest {
            interface: "eth0".to_owned(),
            root: empty.clone(),
            preferred: None,
            cdj3000: false,
        };
        let mut sharing = None;
        start_share(
            note,
            Arc::clone(&notify),
            &mut sharing,
            true,
            &request,
            None,
        );
        start_share(note, notify, &mut sharing, false, &request, None);
        std::fs::remove_dir_all(&empty).unwrap();
        assert!(sharing.is_none());
        let sent = sent.into_inner().unwrap();
        let reasons: Vec<&str> = sent
            .iter()
            .map(|event| match event {
                Event::Share(ShareEvent::Status(ShareStatus::Failed(reason))) => reason.as_str(),
                other => panic!("unexpected {other:?}"),
            })
            .collect();
        assert_eq!(reasons.len(), 2);
        assert_eq!(reasons.first(), Some(&"Stop listening first"));
        assert!(reasons.get(1).unwrap().starts_with(share::BLOCKED));
    }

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
