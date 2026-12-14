// SPDX-License-Identifier: GPL-3.0-only

//! The worker thread: it owns a tokio runtime and does everything that is not
//! drawing. The UI sends [`Command`]s and drains [`Event`]s; after every event
//! the worker asks egui for a repaint, so the UI never has to poll.

use std::path::PathBuf;
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use eframe::egui;
use prolink::Interface;
use prolink::adapters::{self, Policy};
use prolink_cli::doctor::Report;
use prolink_cli::test_deck::{Request, Source};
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
    TestDeck(Request<Source>),
    /// Announce idle player 2 to a local copy of rekordbox for a limited time.
    VirtualCdj {
        seconds: u16,
        root_count: bool,
        stop: CancellationToken,
    },
    /// Ask the user for the export folder, in a native dialog.
    PickFolder,
    /// Ask the user where to save the report, in a native dialog.
    PickReportFile,
    /// Write the serialised report to a new file (never over one).
    SaveReport { path: PathBuf, json: Vec<u8> },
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
    /// The report was saved, or why not: the words for the status line.
    ReportSaved(String),
    /// What the sharing supervisor reported.
    Share(ShareEvent),
    /// The Test Deck probe's report, or why it failed.
    TestDeck(Result<serde_json::Value, String>),
    /// Progress contains no category labels or collection records.
    VirtualCdj(prolink::local_cdj::Event),
    /// Sent after dropping the player's sockets, including on cancellation.
    VirtualCdjDone(Result<(), &'static str>),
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

/// Write the report on a blocking thread and tell the UI how it went.
fn save_report(
    runtime: &tokio::runtime::Runtime,
    ctx: &egui::Context,
    events: &Sender<Event>,
    path: PathBuf,
    json: Vec<u8>,
) {
    let (ctx, events) = (ctx.clone(), events.clone());
    // File I/O on a possibly slow disk is blocking work.
    runtime.spawn(async move {
        let note = tokio::task::spawn_blocking(move || check::save_note(&path, &json))
            .await
            .unwrap_or_else(|error| clean(&format!("saving stopped: {error}"), LABEL_LIMIT));
        emit(&ctx, &events, Event::ReportSaved(note));
    });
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

/// Sends an event to the UI from any thread.
type Emit = Arc<dyn Fn(Event) + Send + Sync>;

/// An [`Emit`] that wakes the UI.
fn emitter(ctx: &egui::Context, events: &Sender<Event>) -> Emit {
    let (ctx, events) = (ctx.clone(), events.clone());
    Arc::new(move |event| emit(&ctx, &events, event))
}

/// The outcome when Stop (or closing the window) came before the helper ran.
const CANCELLED: &str = "Sharing was cancelled before it started.";

/// The outcome when the checks before sharing stopped unexpectedly (a
/// hostile or broken export must not take the worker down with it).
const PREFLIGHT_LOST: &str =
    "The checks before sharing stopped unexpectedly; sharing did not start.";

/// What one share session holds, under one lock: Stop sets `cancelled`, and
/// the session spawns its helper only while holding the lock and only if
/// `cancelled` is still false, so a Stop can never be overtaken by a spawn.
#[derive(Debug, Default)]
struct Slot {
    cancelled: bool,
    running: Option<Supervisor>,
}

/// One share, from its checks to the end of its helper.
#[derive(Debug)]
struct Session {
    slot: Arc<Mutex<Slot>>,
    /// The checks and the launch; finished once the helper runs (or not).
    task: tokio::task::JoinHandle<()>,
}

impl Session {
    /// Run `checks` off the worker loop (a panic in them is contained), then
    /// `launch` what they returned unless the session was cancelled first.
    /// Every refusal goes out as a [`ShareStatus::Failed`].
    fn begin<T, C, L>(runtime: &tokio::runtime::Handle, emit: Emit, checks: C, launch: L) -> Self
    where
        T: Send + 'static,
        C: FnOnce() -> Result<T, String> + Send + 'static,
        L: FnOnce(T) -> Result<Supervisor, String> + Send + 'static,
    {
        let slot = Arc::new(Mutex::new(Slot::default()));
        let shared = Arc::clone(&slot);
        let task = runtime.spawn(async move {
            let checked = tokio::task::spawn_blocking(checks)
                .await
                .unwrap_or_else(|_| Err(PREFLIGHT_LOST.to_owned()));
            let started =
                checked.and_then(|prepared| launch_unless_cancelled(&shared, prepared, launch));
            if let Err(reason) = started {
                emit(Event::Share(ShareEvent::Status(ShareStatus::Failed(
                    reason,
                ))));
            }
        });
        Self { slot, task }
    }

    /// Whether the checks still run or the helper has not finished.
    fn busy(&self) -> bool {
        !self.task.is_finished()
            || share::lock(&self.slot)
                .running
                .as_ref()
                .is_some_and(Supervisor::running)
    }

    /// Stop: a helper not yet spawned never will be; a running one is asked
    /// to eject and exit (its final status follows).
    fn cancel(&self) {
        let mut slot = share::lock(&self.slot);
        slot.cancelled = true;
        if let Some(running) = &slot.running {
            running.stop();
        }
    }

    /// Cancel, then wait for a helper that did start to eject (dropping the
    /// supervisor waits up to [`share::STOP_GRACE`]; see [`Supervisor`]).
    fn finish(self) {
        let running = {
            let mut slot = share::lock(&self.slot);
            slot.cancelled = true;
            slot.running.take()
        };
        drop(running);
    }
}

/// Launch `prepared` with the session lock held, unless it was cancelled.
fn launch_unless_cancelled<T>(
    slot: &Mutex<Slot>,
    prepared: T,
    launch: impl FnOnce(T) -> Result<Supervisor, String>,
) -> Result<(), String> {
    let mut slot = share::lock(slot);
    if slot.cancelled {
        return Err(CANCELLED.to_owned());
    }
    slot.running = Some(launch(prepared)?);
    Ok(())
}

/// Start sharing unless a session already runs or a listener does. The
/// checks run off the worker loop, so Stop and Shutdown are served while
/// they run, and a session cancelled meanwhile never spawns its helper.
fn start_share(
    runtime: &tokio::runtime::Handle,
    emit: Emit,
    notify: share::Notify,
    session: &mut Option<Session>,
    listening: bool,
    request: ShareRequest,
    helper_dir: Option<PathBuf>,
) {
    let refuse = |reason: &str| {
        emit(Event::Share(ShareEvent::Status(ShareStatus::Failed(
            reason.to_owned(),
        ))));
    };
    if listening {
        refuse("Stop listening first");
    } else if session.as_ref().is_some_and(Session::busy) {
        // Not a status: the running share must not look finished.
        emit(Event::Share(ShareEvent::Line(
            "Sharing is already running.".to_owned(),
        )));
    } else {
        // A finished session, if any, is dropped (it returns at once).
        *session = Some(Session::begin(
            runtime,
            emit,
            move || share::preflight(&request, helper_dir.as_deref()),
            move |prepared: share::Prepared| prepared.launch(notify),
        ));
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

/// Reading a catalog and its files is blocking work.
async fn check_export(root: PathBuf, analysis: bool, emit: Emit) {
    let result = tokio::task::spawn_blocking(move || check::run_check(&root, analysis))
        .await
        .map_err(|error| clean(&format!("the check stopped: {error}"), LABEL_LIMIT));
    emit(Event::Checked(result));
}

/// Prefer Stop even if the window closed before the first poll. Dropping
/// the run future stops the player. Join the task so a panic also releases
/// the UI, just as for Test Deck.
async fn virtual_cdj(seconds: u16, root_count: bool, stop: CancellationToken, emit: Emit) {
    let progress = Arc::clone(&emit);
    let result = tokio::spawn(async move {
        tokio::select! {
            biased;
            () = stop.cancelled() => Ok(()),
            result = prolink::local_cdj::run(seconds, root_count, |event| {
                progress(Event::VirtualCdj(event));
            }) => result,
        }
    })
    .await
    .unwrap_or(Err("Virtual CDJ stopped unexpectedly."));
    emit(Event::VirtualCdjDone(result));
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
    let mut sharing: Option<Session> = None;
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
                if sharing.as_ref().is_some_and(Session::busy) {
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
                runtime.spawn(check_export(root, analysis, emitter(ctx, events)));
            }
            Command::VirtualCdj {
                seconds,
                root_count,
                stop,
            } => {
                runtime.spawn(virtual_cdj(seconds, root_count, stop, emitter(ctx, events)));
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
            Command::SaveReport { path, json } => save_report(&runtime, ctx, events, path, json),
            Command::StartShare {
                request,
                helper_dir,
            } => {
                let listening = listener
                    .as_ref()
                    .is_some_and(|running| !running.task.is_finished());
                start_share(
                    runtime.handle(),
                    emitter(ctx, events),
                    share_notifier(ctx, events),
                    &mut sharing,
                    listening,
                    request,
                    helper_dir,
                );
            }
            Command::StopShare => {
                if let Some(session) = &sharing {
                    session.cancel();
                }
            }
            Command::StopMonitor => retire(&mut listener, |event| emit(ctx, events, event)),
            Command::Shutdown => break,
        }
    }
    wind_down(listener, sharing, runtime);
}

/// After Shutdown, or when the UI is gone: stop the listener, then the share,
/// then the runtime.
fn wind_down(
    listener: Option<Listener>,
    sharing: Option<Session>,
    runtime: tokio::runtime::Runtime,
) {
    if let Some(running) = listener {
        running.stop.cancel();
    }
    // Before the runtime, and not bound by its short timeout: a session still
    // in its checks is cancelled and never spawns; a running helper's
    // supervisor is dropped, which closes its stdin and waits for its eject
    // (up to `STOP_GRACE`; the helper is ended only after that). Its statuses
    // still go out while it waits.
    if let Some(session) = sharing {
        session.finish();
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

    #[tokio::test]
    async fn a_finished_session_is_retired_without_a_stopped_event() {
        let sent = Mutex::new(Vec::new());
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

    /// A runtime like the worker's.
    fn runtime() -> tokio::runtime::Runtime {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
    }

    /// An [`Emit`] that collects, and the collection.
    fn collector() -> (Emit, Receiver<Event>) {
        let (sender, receiver) = mpsc::channel();
        let sender = Mutex::new(sender);
        let emit: Emit = Arc::new(move |event| {
            let _ = share::lock(&sender).send(event);
        });
        (emit, receiver)
    }

    #[tokio::test]
    async fn cancelling_a_queued_virtual_cdj_skips_the_first_announcement() {
        let (emit, events) = collector();
        let stop = CancellationToken::new();
        stop.cancel();
        virtual_cdj(45, true, stop, emit).await;
        assert!(matches!(
            events.try_recv(),
            Ok(Event::VirtualCdjDone(Ok(())))
        ));
        assert!(
            events.try_recv().is_err(),
            "no progress for a cancelled player"
        );
    }

    /// Wait until the session's checks and launch are over.
    fn settle(runtime: &tokio::runtime::Runtime, session: &Session) {
        runtime.block_on(async {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
            while !session.task.is_finished() && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        assert!(session.task.is_finished(), "the session never settled");
    }

    /// The reasons of every `Failed` share status, refusing any other event.
    fn failures(events: &Receiver<Event>) -> Vec<String> {
        events
            .try_iter()
            .map(|event| match event {
                Event::Share(ShareEvent::Status(ShareStatus::Failed(reason))) => reason,
                other => panic!("unexpected {other:?}"),
            })
            .collect()
    }

    #[test]
    fn share_is_refused_while_listening_and_on_a_blocking_export() {
        let runtime = runtime();
        let (emit, events) = collector();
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
            runtime.handle(),
            Arc::clone(&emit),
            Arc::clone(&notify),
            &mut sharing,
            true,
            request.clone(),
            None,
        );
        assert!(sharing.is_none(), "refused at once while listening");
        start_share(
            runtime.handle(),
            emit,
            notify,
            &mut sharing,
            false,
            request,
            None,
        );
        settle(&runtime, sharing.as_ref().unwrap());
        std::fs::remove_dir_all(&empty).unwrap();
        assert!(!sharing.as_ref().unwrap().busy());
        let reasons = failures(&events);
        assert_eq!(reasons.len(), 2, "{reasons:?}");
        assert_eq!(
            reasons.first().map(String::as_str),
            Some("Stop listening first")
        );
        assert!(reasons.get(1).unwrap().starts_with(share::BLOCKED));
    }

    #[test]
    fn stop_during_the_checks_spawns_nothing() {
        use std::sync::atomic::{AtomicU32, Ordering};
        let runtime = runtime();
        let (emit, events) = collector();
        let launched = Arc::new(AtomicU32::new(0));
        let counter = Arc::clone(&launched);
        // Slow checks: they finish only when the test lets them.
        let (release, wait) = mpsc::channel::<()>();
        let session = Session::begin(
            runtime.handle(),
            emit,
            move || {
                let _ = wait.recv_timeout(Duration::from_secs(20));
                Ok(())
            },
            move |()| {
                counter.fetch_add(1, Ordering::SeqCst);
                Err("the helper must not be spawned".to_owned())
            },
        );
        assert!(session.busy(), "the checks are still running");
        // StopShare arrives while the checks run: the loop serves it at once.
        session.cancel();
        release.send(()).unwrap();
        settle(&runtime, &session);
        assert_eq!(launched.load(Ordering::SeqCst), 0, "a helper was spawned");
        assert_eq!(failures(&events), [CANCELLED.to_owned()]);
        assert!(!session.busy());
    }

    #[test]
    fn a_panicking_preflight_fails_the_share_not_the_worker() {
        let runtime = runtime();
        let (emit, events) = collector();
        let session = Session::begin(
            runtime.handle(),
            emit,
            || -> Result<(), String> { panic!("a hostile export") },
            |()| panic!("nothing may launch"),
        );
        settle(&runtime, &session);
        assert_eq!(failures(&events), [PREFLIGHT_LOST.to_owned()]);
        assert!(!session.busy());
        // Shutdown after it returns at once.
        session.finish();
    }

    #[test]
    fn shutdown_during_the_checks_spawns_nothing() {
        let runtime = runtime();
        let (emit, events) = collector();
        let (release, wait) = mpsc::channel::<()>();
        let session = Session::begin(
            runtime.handle(),
            emit,
            move || {
                let _ = wait.recv_timeout(Duration::from_secs(20));
                Ok(())
            },
            |()| -> Result<Supervisor, String> { panic!("nothing may launch") },
        );
        let slot = Arc::clone(&session.slot);
        // What `run` does on Shutdown; it does not wait for the checks.
        let started = std::time::Instant::now();
        session.finish();
        assert!(
            started.elapsed() < Duration::from_secs(1),
            "finish waited for the checks"
        );
        release.send(()).unwrap();
        runtime.block_on(async {
            let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
            while Arc::strong_count(&slot) > 1 && tokio::time::Instant::now() < deadline {
                tokio::time::sleep(Duration::from_millis(20)).await;
            }
        });
        assert!(share::lock(&slot).running.is_none(), "a helper was spawned");
        assert_eq!(failures(&events), [CANCELLED.to_owned()]);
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
