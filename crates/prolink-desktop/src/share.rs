// SPDX-License-Identifier: GPL-3.0-only

//! Sharing an export: find and verify the bundled `prolink` helper, then run
//! `prolink serve --usb … --stop-on-stdin-eof` as a supervised child.
//!
//! The child's stdin is the supervision pipe. It stays open for the whole
//! session; closing it (Stop, closing the window, or this process dying) asks
//! the helper to eject the media from every deck and exit. The supervisor
//! never kills first: it waits [`STOP_GRACE`] after closing stdin, and only a
//! helper that is still running then is ended, as the Tk application does
//! (after 8 s there).
//!
//! stdout and stderr are drained by their own threads for the child's whole
//! life, so a chatty helper can never block on a full pipe; only the first
//! [`OUTPUT_LIMIT`] bytes of each are shown, but every stdout line is still
//! classified, so the eject line is seen even after the cap.

use std::ffi::OsString;
use std::io::{self, BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use prolink::adapters::{self, Policy};
use prolink_cli::doctor::{self, Severity};
use prolink_cli::share_lines::{ShareLine, classify};

use crate::app::VERSION;
use crate::text::{LABEL_LIMIT, clean};

/// The helper's file name.
pub(crate) const HELPER_NAME: &str = if cfg!(windows) {
    "prolink.exe"
} else {
    "prolink"
};

/// How much of each output stream is shown, as Tk's `OUTPUT_LIMIT`.
pub(crate) const OUTPUT_LIMIT: usize = 2 * 1024 * 1024;

/// How long the helper may take to stop after its stdin closed.
pub(crate) const STOP_GRACE: Duration = Duration::from_secs(30);

/// How long the helper may take to report ready before it is asked to stop,
/// as in Tk.
const READY_DEADLINE: Duration = Duration::from_secs(35);

/// How long `--version` may take.
const VERSION_TIMEOUT: Duration = Duration::from_secs(5);

/// How long the readers may take to reach end of output after the child exited.
const READER_GRACE: Duration = Duration::from_secs(2);

/// How often the supervisor looks at the child.
const POLL: Duration = Duration::from_millis(50);

/// The longest line kept; the rest of a longer line is dropped (Tk reads
/// lines of up to 4096 bytes).
const LINE_LIMIT: usize = 4096;

/// The refusal for an export with blocking findings, as in Tk.
pub(crate) const BLOCKED: &str =
    "The classic export has blocking findings. Open Check USB export for details.";

/// The refusal for a missing or relative export folder, as in Tk.
pub(crate) const BAD_ROOT: &str = "Choose an existing export folder using an absolute path.";

/// The refusal for a preferred number outside 1-4, as in Tk.
pub(crate) const BAD_NUMBER: &str = "Use Auto or a preferred player number from 1 to 4.";

/// Shown once when an output stream passes [`OUTPUT_LIMIT`].
pub(crate) const LIMIT_NOTE: &str = "Further helper output is not shown (2 MiB limit).";

/// The outcome when the helper had to be ended.
pub(crate) const FORCED: &str = "The helper did not stop within 30 seconds and was ended. \
                                 Check the decks before unplugging.";

/// The outcome when the helper exited before it was ready, as in Tk.
pub(crate) const NOT_READY: &str = "The helper stopped before sharing became ready. Check its log.";

/// What to share, and how to announce it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ShareRequest {
    /// The adapter name, as the helper's `--interface` takes it.
    pub(crate) interface: String,
    /// The folder holding `PIONEER`.
    pub(crate) root: PathBuf,
    /// The player number to ask for, 1-4, or `None` for automatic.
    pub(crate) preferred: Option<u8>,
    /// Allow the CDJ-3000 numbers 5 and 6 (`--generation 0x64`).
    pub(crate) cdj3000: bool,
}

/// Where the share is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ShareStatus {
    /// The helper runs and has not reported ready yet.
    Starting,
    /// The helper announces the export; decks can browse it.
    Sharing,
    /// The helper ejected the media from every deck and exited cleanly.
    Ejected,
    /// The helper stopped while decks still held `pending` mounts.
    EjectTimedOut {
        /// Mounts still held.
        pending: u32,
    },
    /// Sharing could not start, or ended badly: the reason.
    Failed(String),
    /// The helper exited after sharing, without reporting an eject.
    Stopped,
}

/// What the supervisor reports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum ShareEvent {
    /// The share moved on.
    Status(ShareStatus),
    /// The helper announced itself as this player number.
    Player(u8),
    /// One line of helper output, cleaned.
    Line(String),
}

/// Where supervisor events go; called from the supervisor's threads.
pub(crate) type Notify = Arc<dyn Fn(ShareEvent) + Send + Sync>;

/// The helper's arguments, after the program, in the order Tk passes them:
/// `--interface <name> serve --usb <root> --stop-on-stdin-eof`, then
/// `--number <n>` and `--generation 0x64` when asked for.
pub(crate) fn share_args(request: &ShareRequest) -> Vec<OsString> {
    let mut argv: Vec<OsString> = vec![
        "--interface".into(),
        request.interface.clone().into(),
        "serve".into(),
        "--usb".into(),
        request.root.clone().into(),
        "--stop-on-stdin-eof".into(),
    ];
    if let Some(number) = request.preferred {
        argv.push("--number".into());
        argv.push(number.to_string().into());
    }
    if request.cdj3000 {
        argv.push("--generation".into());
        argv.push("0x64".into());
    }
    argv
}

/// The bundled helper, or with `helper_dir` (a source checkout only) the one
/// there. Bundled means beside the desktop executable: on Windows and Linux
/// that is the install folder, and on macOS it is `Contents/MacOS/prolink`
/// inside the app.
///
/// # Errors
/// [`io::ErrorKind::PermissionDenied`] when `helper_dir` is given but a
/// bundled helper exists (a packaged app runs only its own helper), and
/// [`io::ErrorKind::NotFound`] when there is no helper where it should be.
pub(crate) fn helper_path(helper_dir: Option<&Path>) -> io::Result<PathBuf> {
    let exe = std::env::current_exe()?;
    let beside = exe
        .parent()
        .ok_or_else(|| io::Error::other("cannot tell where Prolink Desktop is installed"))?;
    resolve_helper(beside, helper_dir)
}

/// [`helper_path`] for an executable in `exe_dir`.
fn resolve_helper(exe_dir: &Path, helper_dir: Option<&Path>) -> io::Result<PathBuf> {
    let bundled = exe_dir.join(HELPER_NAME);
    match helper_dir {
        Some(_) if bundled.is_file() => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "A packaged app uses only its bundled helper; --helper-dir is for a source checkout.",
        )),
        Some(dir) => {
            let chosen = dir.join(HELPER_NAME);
            if chosen.is_file() {
                Ok(chosen)
            } else {
                Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    format!("Missing {HELPER_NAME} in the --helper-dir folder."),
                ))
            }
        }
        None if bundled.is_file() => Ok(bundled),
        None => Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("Missing {HELPER_NAME}. Use the complete Desktop package."),
        )),
    }
}

/// Keep a console window from opening for the helper on Windows.
#[cfg(windows)]
fn no_window(command: &mut Command) {
    use std::os::windows::process::CommandExt;
    /// `CREATE_NO_WINDOW` from the Win32 process creation flags.
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    command.creation_flags(CREATE_NO_WINDOW);
}

/// Nothing to do outside Windows.
#[cfg(not(windows))]
fn no_window(_command: &mut Command) {}

/// Check that the helper at `path` is this version: `--version` must print
/// exactly `prolink <VERSION>` within 5 s.
///
/// # Errors
/// Why the helper cannot be used, ready to show.
pub(crate) fn verify_helper(path: &Path) -> Result<(), String> {
    verify_within(path, VERSION_TIMEOUT)
}

/// [`verify_helper`] with a chosen timeout.
fn verify_within(path: &Path, timeout: Duration) -> Result<(), String> {
    let name = path.file_name().map_or_else(
        || HELPER_NAME.to_owned(),
        |name| name.to_string_lossy().into_owned(),
    );
    let mismatch = || {
        clean(
            &format!("{name} does not match Prolink Desktop {VERSION}."),
            LABEL_LIMIT,
        )
    };
    let mut command = Command::new(path);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    no_window(&mut command);
    let mut child = command
        .spawn()
        .map_err(|error| clean(&format!("Cannot run {name}: {error}"), LABEL_LIMIT))?;
    let stdout = child.stdout.take();
    let (sender, receiver) = mpsc::channel();
    thread::spawn(move || {
        let mut kept = Vec::new();
        if let Some(mut stdout) = stdout {
            let _ = stdout.by_ref().take(256).read_to_end(&mut kept);
            // Keep draining, so the child never blocks on a full pipe.
            let _ = io::copy(&mut stdout, &mut io::sink());
        }
        let _ = sender.send(kept);
    });
    let deadline = Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if Instant::now() < deadline => thread::sleep(POLL),
            // Too slow, or unobservable: end it rather than leave it running.
            Ok(None) | Err(_) => {
                let _ = child.kill();
                let _ = child.wait();
                break None;
            }
        }
    };
    let Some(status) = status else {
        return Err(clean(
            &format!("{name} did not answer --version in time."),
            LABEL_LIMIT,
        ));
    };
    let output = receiver.recv_timeout(READER_GRACE).unwrap_or_default();
    let printed = String::from_utf8_lossy(&output);
    if status.success() && printed.trim() == format!("prolink {VERSION}") {
        Ok(())
    } else {
        Err(mismatch())
    }
}

/// A share that passed every check: the verified helper and what to share.
#[derive(Debug)]
pub(crate) struct Prepared {
    helper: PathBuf,
    request: ShareRequest,
}

/// Everything that must hold before a helper is spawned, in Tk's order: the
/// export folder exists and the check finds nothing blocking, the adapter is
/// still eligible under the strict wired rules, and the helper is found and
/// is this version. Nothing is spawned here but the `--version` probe; the
/// caller decides whether to [`Prepared::launch`] (Stop may have come first).
///
/// # Errors
/// Why sharing cannot start, ready to show.
pub(crate) fn preflight(
    request: &ShareRequest,
    helper_dir: Option<&Path>,
) -> Result<Prepared, String> {
    if !request.root.is_absolute() || !request.root.is_dir() {
        return Err(BAD_ROOT.to_owned());
    }
    let report = doctor::check(&request.root, false);
    if report.blocking() {
        let first = report
            .findings()
            .iter()
            .find(|finding| finding.severity == Severity::Error)
            .map_or("Classic Device Library was not inspected.", |finding| {
                finding.message
            });
        return Err(clean(&format!("{BLOCKED} {first}"), LABEL_LIMIT));
    }
    adapters::choose(Some(&request.interface), Policy::StrictWired)
        .map_err(|error| clean(&format!("The adapter cannot be used: {error}"), LABEL_LIMIT))?;
    let helper = helper_path(helper_dir).map_err(|error| clean(&error.to_string(), LABEL_LIMIT))?;
    verify_helper(&helper)?;
    Ok(Prepared {
        helper,
        request: request.clone(),
    })
}

impl Prepared {
    /// Start the checked helper.
    ///
    /// # Errors
    /// Why the helper did not start, ready to show.
    pub(crate) fn launch(self, notify: Notify) -> Result<Supervisor, String> {
        Supervisor::start(&self.helper, &self.request, notify)
            .map_err(|error| clean(&format!("Cannot start the helper: {error}"), LABEL_LIMIT))
    }
}

/// What the helper has said on stdout so far.
#[derive(Debug, Default)]
struct Seen {
    ready: bool,
    ejected: bool,
    pending: Option<u32>,
}

/// State shared by the supervisor, its watcher and its readers.
#[derive(Debug)]
struct Control {
    /// The supervision pipe; `None` once closed.
    stdin: Mutex<Option<ChildStdin>>,
    /// When stdin was closed.
    stop_at: Mutex<Option<Instant>>,
    seen: Mutex<Seen>,
}

/// Lock `mutex`, carrying on past a panicked holder: the state stays usable.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Control {
    /// Close the supervision pipe, asking the helper to eject and exit.
    fn close_stdin(&self) {
        lock(&self.stop_at).get_or_insert_with(Instant::now);
        drop(lock(&self.stdin).take());
    }
}

/// The running helper. Dropping it closes the supervision pipe and waits for
/// the helper to finish its eject (see [`STOP_GRACE`]).
#[derive(Debug)]
pub(crate) struct Supervisor {
    control: Arc<Control>,
    watcher: Option<JoinHandle<()>>,
}

impl Supervisor {
    /// Run the helper at `helper` for `request`. Events go to `notify`, from
    /// [`ShareStatus::Starting`] to one final status.
    ///
    /// # Errors
    /// A preferred number outside 1-4, or a failure to spawn.
    pub(crate) fn start(helper: &Path, request: &ShareRequest, notify: Notify) -> io::Result<Self> {
        if request
            .preferred
            .is_some_and(|number| !(1..=4).contains(&number))
        {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, BAD_NUMBER));
        }
        let mut command = Command::new(helper);
        command.args(share_args(request));
        Self::spawn(command, STOP_GRACE, notify)
    }

    /// Spawn `command` with its stdin held as the supervision pipe.
    fn spawn(mut command: Command, grace: Duration, notify: Notify) -> io::Result<Self> {
        command
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        no_window(&mut command);
        let mut child = command.spawn()?;
        let control = Arc::new(Control {
            stdin: Mutex::new(child.stdin.take()),
            stop_at: Mutex::new(None),
            seen: Mutex::new(Seen::default()),
        });
        notify(ShareEvent::Status(ShareStatus::Starting));
        let mut readers = Vec::new();
        if let Some(stdout) = child.stdout.take() {
            let (control, notify) = (Arc::clone(&control), Arc::clone(&notify));
            readers.push(thread::spawn(move || {
                read_output(stdout, Some(&control), &notify);
            }));
        }
        if let Some(stderr) = child.stderr.take() {
            let notify = Arc::clone(&notify);
            // Logged, never classified: only stdout carries the contract.
            readers.push(thread::spawn(move || read_output(stderr, None, &notify)));
        }
        let watched = Arc::clone(&control);
        let watcher = thread::spawn(move || watch(child, readers, &watched, grace, &notify));
        Ok(Self {
            control,
            watcher: Some(watcher),
        })
    }

    /// Close the supervision pipe: the helper ejects and exits. Returns at
    /// once; the final status follows through the notifier.
    pub(crate) fn stop(&self) {
        self.control.close_stdin();
    }

    /// Whether the helper has not finished yet.
    pub(crate) fn running(&self) -> bool {
        self.watcher
            .as_ref()
            .is_some_and(|watcher| !watcher.is_finished())
    }
}

impl Drop for Supervisor {
    /// Close stdin, then wait for the watcher: at most [`STOP_GRACE`] for the
    /// helper, which is ended only after that, plus a moment for its output.
    fn drop(&mut self) {
        self.stop();
        if let Some(watcher) = self.watcher.take() {
            let _ = watcher.join();
        }
    }
}

/// The pause before asking a pipe again after "no data yet" or a timeout.
/// An anonymous pipe in blocking mode never reports either; a descriptor
/// someone made non-blocking would. That is not a failure, so it is retried
/// for as long as it lasts: giving up would leave the helper blocked on a
/// full pipe. The reader runs on its own thread and ends at end of output
/// (the helper closing it) or on a hard error.
/// (Shorter in tests, which stall on purpose many times.)
const STALL_PAUSE: Duration = Duration::from_millis(if cfg!(test) { 1 } else { 10 });

/// Read one line into `line` (cut to [`LINE_LIMIT`] bytes, break kept) and
/// return how many bytes it took, or `None` at the end of the output. On a
/// hard error, `line` keeps whatever part of a line came before it.
fn next_line(reader: &mut impl BufRead, line: &mut Vec<u8>) -> io::Result<Option<usize>> {
    line.clear();
    let mut taken = 0usize;
    loop {
        let available = match reader.fill_buf() {
            Ok(available) => available,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
            {
                thread::sleep(STALL_PAUSE);
                continue;
            }
            Err(error) => return Err(error),
        };
        if available.is_empty() {
            return Ok((taken != 0).then_some(taken));
        }
        let (chunk, complete) = match available.iter().position(|&byte| byte == b'\n') {
            Some(at) => (available.get(..=at).unwrap_or(available), true),
            None => (available, false),
        };
        let room = LINE_LIMIT.saturating_sub(line.len());
        line.extend(chunk.iter().take(room));
        let used = chunk.len();
        taken = taken.saturating_add(used);
        reader.consume(used);
        if complete {
            return Ok(Some(taken));
        }
    }
}

/// The player number in an `announcing as device <n>` line.
fn player_number(line: &str) -> Option<u8> {
    line.trim_end_matches(['\r', '\n'])
        .strip_prefix("announcing as device ")
        .filter(|digits| !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|digits| digits.parse::<u8>().ok())
        .filter(|number| (1..=6).contains(number))
}

/// What [`read_output`] has shown so far.
#[derive(Default)]
struct Shown {
    /// Bytes of output seen.
    passed: usize,
    /// Whether [`LIMIT_NOTE`] has been shown.
    capped: bool,
}

impl Shown {
    /// Classify (stdout only) and show one line that took `taken` bytes.
    fn line(&mut self, line: &[u8], taken: usize, control: Option<&Control>, notify: &Notify) {
        self.passed = self.passed.saturating_add(taken);
        let text = String::from_utf8_lossy(line);
        if let Some(control) = control {
            note_line(&text, control, notify);
        }
        if self.passed <= OUTPUT_LIMIT {
            let shown = clean(&text, LABEL_LIMIT);
            if !shown.is_empty() {
                notify(ShareEvent::Line(shown));
            }
        } else if !self.capped {
            self.capped = true;
            notify(ShareEvent::Line(LIMIT_NOTE.to_owned()));
        }
    }
}

/// Drain `pipe` to its end. Stdout (with `control`) is classified line by
/// line, always; lines are shown until [`OUTPUT_LIMIT`] bytes have passed.
fn read_output(pipe: impl Read, control: Option<&Control>, notify: &Notify) {
    let mut reader = BufReader::new(pipe);
    let mut line = Vec::new();
    let mut shown = Shown::default();
    loop {
        match next_line(&mut reader, &mut line) {
            Ok(Some(taken)) => shown.line(&line, taken, control, notify),
            Ok(None) => break,
            Err(error) => {
                // The part of a line read before the error is output too.
                if !line.is_empty() {
                    shown.line(&line, line.len(), control, notify);
                }
                // Not the end of the output: say why the log stops here.
                notify(ShareEvent::Line(clean(
                    &format!("Helper output stopped: {error}"),
                    LABEL_LIMIT,
                )));
                break;
            }
        }
    }
}

/// Act on one stdout line.
fn note_line(text: &str, control: &Control, notify: &Notify) {
    match classify(text) {
        ShareLine::Ready => {
            let first = !std::mem::replace(&mut lock(&control.seen).ready, true);
            if first {
                notify(ShareEvent::Status(ShareStatus::Sharing));
            }
        }
        ShareLine::Ejected => lock(&control.seen).ejected = true,
        ShareLine::EjectTimedOut { pending } => lock(&control.seen).pending = Some(pending),
        ShareLine::Other => {
            if let Some(number) = player_number(text) {
                notify(ShareEvent::Player(number));
            }
        }
    }
}

/// The final status, from what the helper said and how it ended (Tk's
/// `finished_status`).
fn outcome(seen: &Seen, exited_cleanly: bool, forced: bool) -> ShareStatus {
    if forced {
        ShareStatus::Failed(FORCED.to_owned())
    } else if let Some(pending) = seen.pending {
        ShareStatus::EjectTimedOut { pending }
    } else if seen.ejected && exited_cleanly {
        ShareStatus::Ejected
    } else if !seen.ready {
        ShareStatus::Failed(NOT_READY.to_owned())
    } else {
        ShareStatus::Stopped
    }
}

/// Watch the child until it exits, then report the final status.
///
/// A helper not ready after [`READY_DEADLINE`] is asked to stop, as in Tk.
/// Once stdin is closed the helper has `grace` to exit; only then is it
/// ended.
fn watch(
    mut child: Child,
    readers: Vec<JoinHandle<()>>,
    control: &Control,
    grace: Duration,
    notify: &Notify,
) {
    let started = Instant::now();
    let mut forced = false;
    let status = loop {
        if let Ok(Some(status)) = child.try_wait() {
            break Some(status);
        }
        if !lock(&control.seen).ready && started.elapsed() >= READY_DEADLINE {
            control.close_stdin();
        }
        let stop_at = *lock(&control.stop_at);
        if stop_at.is_some_and(|at| at.elapsed() >= grace) {
            forced = true;
            let _ = child.kill();
            break child.wait().ok();
        }
        thread::sleep(POLL);
    };
    drop(lock(&control.stdin).take());
    // The output ends with the child; a stray grandchild holding a pipe
    // must not keep the final status back for long.
    let deadline = Instant::now() + READER_GRACE;
    for reader in readers {
        while !reader.is_finished() && Instant::now() < deadline {
            thread::sleep(POLL);
        }
        if reader.is_finished() {
            let _ = reader.join();
        }
    }
    let exited_cleanly = status.is_some_and(|status| status.success());
    let last = outcome(&lock(&control.seen), exited_cleanly, forced);
    notify(ShareEvent::Status(last));
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use std::fs;
    use std::io::Write as _;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// A scratch directory removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "prolink-desktop-share-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A notifier that collects events, and the collection.
    fn collector() -> (Notify, mpsc::Receiver<ShareEvent>) {
        let (sender, receiver) = mpsc::channel();
        let sender = Mutex::new(sender);
        let notify: Notify = Arc::new(move |event| {
            let _ = lock(&sender).send(event);
        });
        (notify, receiver)
    }

    /// Wait for the first status matching `wanted`.
    fn await_status(events: &mpsc::Receiver<ShareEvent>, wanted: &ShareStatus) {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            if let Ok(ShareEvent::Status(status)) = events.recv_timeout(Duration::from_millis(200))
            {
                if &status == wanted {
                    return;
                }
                assert!(
                    matches!(status, ShareStatus::Starting),
                    "ended early: {status:?}"
                );
            }
        }
        panic!("no {wanted:?}");
    }

    /// Every status left in `events`.
    fn statuses(events: &mpsc::Receiver<ShareEvent>) -> Vec<ShareStatus> {
        events
            .try_iter()
            .filter_map(|event| match event {
                ShareEvent::Status(status) => Some(status),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn share_args_match_tk() {
        let request = ShareRequest {
            interface: "en7".to_owned(),
            root: PathBuf::from("/Volumes/USB"),
            preferred: Some(2),
            cdj3000: true,
        };
        let expected: Vec<OsString> = [
            "--interface",
            "en7",
            "serve",
            "--usb",
            "/Volumes/USB",
            "--stop-on-stdin-eof",
            "--number",
            "2",
            "--generation",
            "0x64",
        ]
        .iter()
        .map(OsString::from)
        .collect();
        assert_eq!(share_args(&request), expected);
        let plain = ShareRequest {
            preferred: None,
            cdj3000: false,
            ..request
        };
        assert_eq!(share_args(&plain).len(), 6);
    }

    #[test]
    fn helper_dir_is_refused_beside_a_bundled_helper() {
        let (exe_dir, dev_dir) = (Scratch::new(), Scratch::new());
        fs::write(dev_dir.0.join(HELPER_NAME), b"dev").unwrap();
        // A source checkout: no bundled helper, the override is honoured.
        assert_eq!(
            resolve_helper(&exe_dir.0, Some(&dev_dir.0)).unwrap(),
            dev_dir.0.join(HELPER_NAME)
        );
        assert_eq!(
            resolve_helper(&exe_dir.0, None).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
        // A package: only the bundled helper runs.
        fs::write(exe_dir.0.join(HELPER_NAME), b"bundled").unwrap();
        let refused = resolve_helper(&exe_dir.0, Some(&dev_dir.0)).unwrap_err();
        assert_eq!(refused.kind(), io::ErrorKind::PermissionDenied);
        assert!(refused.to_string().contains("--helper-dir"), "{refused}");
        assert_eq!(
            resolve_helper(&exe_dir.0, None).unwrap(),
            exe_dir.0.join(HELPER_NAME)
        );
    }

    #[test]
    fn outcomes_follow_tk() {
        let seen = |ready, ejected, pending| Seen {
            ready,
            ejected,
            pending,
        };
        assert_eq!(
            outcome(&seen(true, true, None), true, false),
            ShareStatus::Ejected
        );
        assert_eq!(
            outcome(&seen(true, false, Some(2)), true, false),
            ShareStatus::EjectTimedOut { pending: 2 }
        );
        assert_eq!(
            outcome(&seen(true, true, None), false, false),
            ShareStatus::Stopped,
            "an eject line from a failing helper is not a clean eject"
        );
        assert_eq!(
            outcome(&seen(false, false, None), true, false),
            ShareStatus::Failed(NOT_READY.to_owned())
        );
        assert_eq!(
            outcome(&seen(true, true, None), true, true),
            ShareStatus::Failed(FORCED.to_owned())
        );
    }

    #[test]
    fn long_lines_are_cut_and_announcements_parsed() {
        let mut input = vec![b'x'; LINE_LIMIT * 3];
        input.extend_from_slice(b"\nannouncing as device 2\r\nlast");
        let mut reader = BufReader::new(input.as_slice());
        let mut line = Vec::new();
        assert_eq!(
            next_line(&mut reader, &mut line).unwrap(),
            Some(LINE_LIMIT * 3 + 1)
        );
        assert_eq!(line.len(), LINE_LIMIT);
        next_line(&mut reader, &mut line).unwrap();
        assert_eq!(player_number(&String::from_utf8_lossy(&line)), Some(2));
        assert_eq!(next_line(&mut reader, &mut line).unwrap(), Some(4));
        assert_eq!(next_line(&mut reader, &mut line).unwrap(), None);
        assert_eq!(player_number("announcing as device 9"), None);
        assert_eq!(
            player_number("announcing as device 5 — a peer will offer us as a source"),
            None
        );
    }

    #[test]
    fn blocking_findings_refuse_before_spawn() {
        let (export, helpers) = (Scratch::new(), Scratch::new());
        // A helper that would leave a mark if anything ran it.
        let marker = helpers.0.join("ran");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let script = helpers.0.join(HELPER_NAME);
            fs::write(
                &script,
                format!(
                    "#!/bin/sh\ntouch '{}'\necho \"prolink {VERSION}\"\n",
                    marker.display()
                ),
            )
            .unwrap();
            fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        }
        let request = ShareRequest {
            interface: "eth0".to_owned(),
            // No PIONEER folder: the check blocks.
            root: export.0.clone(),
            preferred: None,
            cdj3000: false,
        };
        let refused = preflight(&request, Some(&helpers.0)).unwrap_err();
        assert!(refused.starts_with(BLOCKED), "{refused}");
        // A relative or missing folder is refused the same way.
        let relative = ShareRequest {
            root: PathBuf::from("relative/export"),
            ..request.clone()
        };
        assert_eq!(
            preflight(&relative, Some(&helpers.0)).unwrap_err(),
            BAD_ROOT
        );
        assert!(!marker.exists(), "the helper must not run");
    }

    /// Write an executable script (callers retry the brief "text file busy"
    /// window when another test thread forks while it is being written).
    #[cfg(unix)]
    fn script(dir: &Path, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(HELPER_NAME);
        fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// [`verify_within`], retried past "text file busy".
    #[cfg(unix)]
    fn verify_retrying(path: &Path, timeout: Duration) -> Result<(), String> {
        for _ in 0..20 {
            match verify_within(path, timeout) {
                Err(reason) if reason.contains("busy") => thread::sleep(POLL),
                other => return other,
            }
        }
        verify_within(path, timeout)
    }

    #[cfg(unix)]
    #[test]
    fn version_mismatch_is_refused() {
        let dir = Scratch::new();
        let old = script(&dir.0, "echo 'prolink 0.0.1'");
        let refused = verify_retrying(&old, VERSION_TIMEOUT).unwrap_err();
        assert!(refused.contains("does not match"), "{refused}");
        let other = Scratch::new();
        let right = script(&other.0, &format!("echo 'prolink {VERSION}'"));
        verify_retrying(&right, VERSION_TIMEOUT).unwrap();
        let wrong_name = Scratch::new();
        let offline = script(&wrong_name.0, &format!("echo 'prolink-offline {VERSION}'"));
        assert!(verify_retrying(&offline, VERSION_TIMEOUT).is_err());
        let hung = Scratch::new();
        let slow = script(&hung.0, &format!("sleep 10; echo 'prolink {VERSION}'"));
        let started = Instant::now();
        let refused = verify_retrying(&slow, Duration::from_millis(300)).unwrap_err();
        assert!(refused.contains("in time"), "{refused}");
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    /// Set in the environment of a re-run of this test binary: it then acts
    /// as a fake helper (see [`fake_helper_entry`]) instead of testing.
    const FAKE_HELPER: &str = "PROLINK_DESKTOP_FAKE_HELPER";

    /// This test binary, re-run as a fake helper in `mode`. Portable, unlike
    /// a shell script: the supervision pipe, the Windows `CREATE_NO_WINDOW`
    /// spawn and the kill after the grace run the same way everywhere.
    fn fake(mode: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command
            .args([
                "--exact",
                "share::tests::fake_helper_entry",
                "--nocapture",
                "--test-threads=1",
                "-q",
            ])
            .env(FAKE_HELPER, mode);
        command
    }

    /// Write `bytes` of `x` as 100-character lines, the last one shorter.
    fn flood(out: &mut impl io::Write, bytes: usize) {
        let line = [b'x'; 100];
        let mut left = bytes;
        while left > 0 {
            let take = left.min(line.len());
            out.write_all(line.get(..take).unwrap()).unwrap();
            out.write_all(b"\n").unwrap();
            left -= take;
        }
        out.flush().unwrap();
    }

    /// Print one line on stdout, flushed.
    fn say(line: &str) {
        let mut out = io::stdout().lock();
        // A blank line first: the test harness may have left its own text
        // unterminated, and the contract lines must stand alone.
        writeln!(out, "\n{line}").unwrap();
        out.flush().unwrap();
    }

    /// Not a real test: the fake helper's entry point. Run normally it does
    /// nothing; with [`FAKE_HELPER`] set it plays that mode and exits.
    #[test]
    fn fake_helper_entry() {
        let Some(mode) = std::env::var_os(FAKE_HELPER) else {
            return;
        };
        let drain = || {
            let _ = io::copy(&mut io::stdin().lock(), &mut io::sink());
        };
        let code = match mode.to_string_lossy().as_ref() {
            // Ready; on EOF of stdin, eject and exit 0.
            "eject" => {
                say(prolink_cli::share_lines::READY);
                drain();
                say(prolink_cli::share_lines::EJECTED);
                0
            }
            // 3 MiB on each stream, then wait for EOF, then 3 MiB more and
            // the eject line: a reader that stopped at the cap would leave
            // the helper blocked on a full pipe, and it would be ended after
            // the grace instead of ejecting.
            "flood" => {
                say(prolink_cli::share_lines::READY);
                flood(&mut io::stdout().lock(), 3 * 1024 * 1024);
                flood(&mut io::stderr().lock(), 3 * 1024 * 1024);
                drain();
                flood(&mut io::stdout().lock(), 3 * 1024 * 1024);
                say(prolink_cli::share_lines::EJECTED);
                0
            }
            // Ready, then deaf to EOF.
            "ignore" => {
                say(prolink_cli::share_lines::READY);
                loop {
                    thread::sleep(Duration::from_secs(1));
                }
            }
            // A start-up failure before ready.
            "fail" => {
                let mut err = io::stderr().lock();
                writeln!(err, "\nport busy").unwrap();
                err.flush().unwrap();
                1
            }
            other => panic!("unknown fake helper mode {other}"),
        };
        std::process::exit(code);
    }

    #[test]
    fn closing_the_gui_lets_the_helper_eject() {
        let (notify, events) = collector();
        let supervisor = Supervisor::spawn(fake("eject"), STOP_GRACE, notify).unwrap();
        await_status(&events, &ShareStatus::Sharing);
        assert!(supervisor.running());
        // What closing the window does: the supervisor goes away.
        drop(supervisor);
        // Ejected is reported only for an eject line and exit status 0.
        assert_eq!(statuses(&events).last(), Some(&ShareStatus::Ejected));
    }

    #[test]
    fn output_past_the_cap_is_drained() {
        let (notify, events) = collector();
        let supervisor = Supervisor::spawn(fake("flood"), STOP_GRACE, notify).unwrap();
        await_status(&events, &ShareStatus::Sharing);
        let stopped = Instant::now();
        drop(supervisor);
        assert!(stopped.elapsed() < STOP_GRACE, "the helper was not ended");
        let all: Vec<ShareEvent> = events.try_iter().collect();
        // Each stream shows about 2 MiB of 101-byte lines, then one note.
        let notes = all
            .iter()
            .filter(|event| matches!(event, ShareEvent::Line(line) if line == LIMIT_NOTE))
            .count();
        let lines = all
            .iter()
            .filter(|event| matches!(event, ShareEvent::Line(line) if line != LIMIT_NOTE))
            .count();
        assert_eq!(notes, 2, "{lines} lines");
        assert!((40_000..=42_000).contains(&lines), "{lines} lines");
        // Classified past the cap, after a clean exit.
        assert_eq!(all.last(), Some(&ShareEvent::Status(ShareStatus::Ejected)));
    }

    #[test]
    fn a_helper_ignoring_eof_is_ended_only_after_the_grace() {
        let (notify, events) = collector();
        let grace = Duration::from_millis(1500);
        let supervisor = Supervisor::spawn(fake("ignore"), grace, notify).unwrap();
        await_status(&events, &ShareStatus::Sharing);
        let stopped = Instant::now();
        drop(supervisor);
        assert!(
            stopped.elapsed() >= grace,
            "killed before the grace ran out"
        );
        assert_eq!(
            statuses(&events).last(),
            Some(&ShareStatus::Failed(FORCED.to_owned()))
        );
    }

    #[test]
    fn a_helper_exiting_before_ready_fails() {
        let (notify, events) = collector();
        let supervisor = Supervisor::spawn(fake("fail"), STOP_GRACE, notify).unwrap();
        let deadline = Instant::now() + Duration::from_secs(20);
        while supervisor.running() && Instant::now() < deadline {
            thread::sleep(POLL);
        }
        let all: Vec<ShareEvent> = events.try_iter().collect();
        assert!(all.contains(&ShareEvent::Line("port busy".to_owned())));
        assert_eq!(
            all.last(),
            Some(&ShareEvent::Status(ShareStatus::Failed(
                NOT_READY.to_owned()
            )))
        );
    }

    /// The real `prolink` helper, as `cargo test --workspace` builds it beside
    /// this test binary, shares the fixture export, reports ready, and ejects
    /// and exits 0 once the supervisor goes away.
    ///
    /// The helper cannot serve on `lo`: `Interface::list` leaves loopback out
    /// on purpose. CI creates a dummy interface with a link-local address and
    /// lets unprivileged processes bind port 111 (see ci.yml), then names it
    /// in `PROLINK_TEST_SERVE_INTERFACE`. Elsewhere the test is skipped, but
    /// never on Linux CI.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_real_helper_shares_and_ejects() {
        let skip = |why: &str| {
            assert!(
                std::env::var_os("CI").is_none(),
                "must not be skipped on Linux CI: {why}"
            );
            eprintln!("skipped: {why}");
        };
        let Ok(interface) = std::env::var("PROLINK_TEST_SERVE_INTERFACE") else {
            skip("PROLINK_TEST_SERVE_INTERFACE names no test interface");
            return;
        };
        // target/<profile>/deps/<this test> -> target/<profile>/prolink
        let exe = std::env::current_exe().unwrap();
        let helper = exe
            .parent()
            .and_then(Path::parent)
            .unwrap()
            .join(HELPER_NAME);
        if !helper.is_file() {
            skip("no built prolink beside the test binary (run cargo test --workspace)");
            return;
        }
        let export = Scratch::new();
        let library = export.0.join("PIONEER").join("rekordbox");
        fs::create_dir_all(&library).unwrap();
        fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/export.pdb"),
            library.join("export.pdb"),
        )
        .unwrap();
        // The listener tests use the same UDP ports.
        let _ports = crate::listen::tests::PORTS.blocking_lock();
        let (notify, events) = collector();
        let request = ShareRequest {
            interface,
            root: export.0.clone(),
            preferred: None,
            cdj3000: false,
        };
        let supervisor = Supervisor::start(&helper, &request, notify).unwrap();
        let (mut seen, mut ready) = (Vec::new(), false);
        let deadline = Instant::now() + READY_DEADLINE + Duration::from_secs(5);
        while Instant::now() < deadline {
            match events.recv_timeout(Duration::from_millis(200)) {
                Ok(ShareEvent::Status(ShareStatus::Sharing)) => {
                    ready = true;
                    break;
                }
                Ok(ShareEvent::Status(ShareStatus::Starting)) | Err(_) => {}
                Ok(event) => {
                    let finished = matches!(event, ShareEvent::Status(_));
                    seen.push(event);
                    assert!(!finished, "the helper did not get ready: {seen:#?}");
                }
            }
        }
        assert!(ready, "never ready: {seen:#?}");
        drop(supervisor);
        seen.extend(events.try_iter());
        // Ejected means the eject line and exit status 0.
        assert_eq!(
            seen.last(),
            Some(&ShareEvent::Status(ShareStatus::Ejected)),
            "{seen:#?}"
        );
    }

    /// A reader that hands out `pieces` one `read` at a time, then ends.
    struct Script {
        pieces: std::collections::VecDeque<io::Result<Vec<u8>>>,
    }

    impl Read for Script {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.pieces.pop_front() {
                None => Ok(0),
                Some(Err(error)) => Err(error),
                Some(Ok(bytes)) => {
                    let n = bytes.len().min(buf.len());
                    let (dest, from) = (buf.get_mut(..n).unwrap(), bytes.get(..n).unwrap());
                    dest.copy_from_slice(from);
                    Ok(n)
                }
            }
        }
    }

    fn drip(pieces: Vec<io::Result<Vec<u8>>>) -> Script {
        Script {
            pieces: pieces.into(),
        }
    }

    fn fresh_control() -> Control {
        Control {
            stdin: Mutex::new(None),
            stop_at: Mutex::new(None),
            seen: Mutex::new(Seen::default()),
        }
    }

    /// Everything `read_output` reported for `pipe` as stdout.
    fn read_all(pipe: Script) -> (Vec<ShareEvent>, Control) {
        let (notify, events) = collector();
        let control = fresh_control();
        read_output(pipe, Some(&control), &notify);
        drop(notify);
        (events.try_iter().collect(), control)
    }

    fn ready_count(events: &[ShareEvent]) -> usize {
        events
            .iter()
            .filter(|event| matches!(event, ShareEvent::Status(ShareStatus::Sharing)))
            .count()
    }

    #[test]
    fn ready_split_across_reads_is_still_ready() {
        let line = format!("{}\n", prolink_cli::share_lines::READY).into_bytes();
        // One byte per read: every possible split point.
        let (events, control) = read_all(drip(line.iter().map(|byte| Ok(vec![*byte])).collect()));
        assert_eq!(ready_count(&events), 1);
        assert!(lock(&control.seen).ready);
        // And split in two halves.
        let (head, tail) = line.split_at(line.len() / 2);
        let (events, _) = read_all(drip(vec![Ok(head.to_vec()), Ok(tail.to_vec())]));
        assert_eq!(ready_count(&events), 1);
    }

    #[test]
    fn ready_ending_in_crlf_is_ready_and_shown_clean() {
        let line = format!("{}\r\n", prolink_cli::share_lines::READY).into_bytes();
        let (events, control) = read_all(drip(vec![Ok(line)]));
        assert_eq!(ready_count(&events), 1);
        assert!(lock(&control.seen).ready);
        let shown = events.iter().find_map(|event| match event {
            ShareEvent::Line(text) => Some(text.as_str()),
            _ => None,
        });
        assert_eq!(shown, Some(prolink_cli::share_lines::READY));
    }

    #[test]
    fn a_transient_read_error_does_not_end_the_output() {
        let wait = || Err(io::Error::from(io::ErrorKind::WouldBlock));
        let ready = format!("{}\n", prolink_cli::share_lines::READY).into_bytes();
        let (head, tail) = ready.split_at(5);
        // The stall falls in the middle of a line: nothing is lost.
        let (events, _) = read_all(drip(vec![
            Ok(head.to_vec()),
            wait(),
            wait(),
            Ok(tail.to_vec()),
        ]));
        assert_eq!(ready_count(&events), 1);
    }

    #[test]
    fn a_hard_read_error_says_why_the_output_stopped() {
        let broken = Err(io::Error::other("pipe exploded"));
        let (events, control) =
            read_all(drip(vec![Ok(b"announcing as device 3\n".to_vec()), broken]));
        assert!(!lock(&control.seen).ready);
        let last = events.iter().rev().find_map(|event| match event {
            ShareEvent::Line(text) => Some(text.clone()),
            _ => None,
        });
        assert_eq!(
            last.as_deref(),
            Some("Helper output stopped: pipe exploded")
        );
    }

    #[test]
    fn a_long_stall_never_gives_up() {
        // Far more "no data yet" answers in a row than the reader once allowed
        // (500): it keeps waiting, and the line after the stall arrives whole.
        let mut pieces = vec![Ok(b"announcing as ".to_vec())];
        pieces.extend((0..600).map(|_| Err(io::Error::from(io::ErrorKind::WouldBlock))));
        pieces.push(Err(io::Error::from(io::ErrorKind::TimedOut)));
        pieces.push(Ok(b"device 4\n".to_vec()));
        let (events, _) = read_all(drip(pieces));
        assert!(
            events.contains(&ShareEvent::Player(4)),
            "the line split by the stall was lost: {events:?}"
        );
        assert!(
            !events.iter().any(|event| matches!(event, ShareEvent::Line(text) if text.starts_with("Helper output stopped"))),
            "a stall is not a failure: {events:?}"
        );
    }

    #[test]
    fn a_hard_error_mid_line_still_shows_the_partial_line() {
        let (events, _) = read_all(drip(vec![
            Ok(b"announcing as device 5".to_vec()),
            Err(io::Error::other("pipe exploded")),
        ]));
        let lines: Vec<&str> = events
            .iter()
            .filter_map(|event| match event {
                ShareEvent::Line(text) => Some(text.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            lines,
            [
                "announcing as device 5",
                "Helper output stopped: pipe exploded"
            ]
        );
        assert!(events.contains(&ShareEvent::Player(5)), "{events:?}");
    }
}
