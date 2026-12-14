// SPDX-License-Identifier: GPL-3.0-only

//! The application window: the role chooser and the screen each role opens.

use std::collections::{BTreeMap, VecDeque};
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender, TryRecvError};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use eframe::egui::{self, RichText};
use prolink::Interface;
use prolink::local_cdj;
use prolink_cli::doctor::Report;
use prolink_cli::test_deck::Source;
use tokio_util::sync::CancellationToken;

use crate::check;
use crate::listen::{DeckRow, DeckTile, ListenStatus};
use crate::share::{ShareEvent, ShareRequest, ShareStatus};
use crate::test_deck::{self, Query, TestDeckState};
use crate::text::{ADAPTER_LIMIT, clean};
use crate::views::check as check_view;
use crate::views::find::{self, Action, Adapters, Phase};
use crate::views::share::{self as share_view, LOG_LINES};
use crate::views::test_deck as deck_view;
use crate::views::virtual_cdj as cdj_view;
use crate::worker::{self, Command, Event};

/// The version shown in the title and by `--version`.
pub(crate) const VERSION: &str = env!("CARGO_PKG_VERSION");

/// The role a user can open the application in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub(crate) enum Role {
    /// Find decks, check an export, share to a wired DJ network.
    Share,
    /// A simulated client on this computer only.
    TestDeck,
    /// Experimental local player for rekordbox. Opens idle.
    VirtualCdj,
}

/// The window title, `Prolink Desktop <VERSION>`.
pub(crate) fn title() -> String {
    format!("Prolink Desktop {VERSION}")
}

/// The role cards: button label, description, role.
const CARDS: [(&str, &str, Role); 3] = [
    (
        "Share / Monitor",
        "Find decks, check an export, or share to a dedicated wired DJ network.",
        Role::Share,
    ),
    (
        "Test Deck",
        "Try a synthetic demo or test a USB export on this computer only.",
        Role::TestDeck,
    ),
    (
        "Virtual CDJ",
        "Experimental. Simulate player 2 for rekordbox on this computer.",
        Role::VirtualCdj,
    ),
];

/// The UI holds a stop token until the worker confirms all sockets have
/// closed. This prevents a late event from reaching a subsequent run.
#[derive(Debug)]
struct VirtualCdj {
    seconds: u16,
    root_count: bool,
    session: Option<(Instant, CancellationToken)>,
    note: String,
    result: Option<local_cdj::Event>,
}

impl Default for VirtualCdj {
    fn default() -> Self {
        Self {
            seconds: 45,
            root_count: false,
            session: None,
            note: "Player 2 is off.".to_owned(),
            result: None,
        }
    }
}

impl VirtualCdj {
    fn model(&self) -> cdj_view::Model<'_> {
        use cdj_view::Phase;
        let phase = match &self.session {
            None => Phase::Idle,
            Some((_, stop)) if stop.is_cancelled() => Phase::Stopping,
            Some((started, _)) => {
                Phase::Running(u64::from(self.seconds).saturating_sub(started.elapsed().as_secs()))
            }
        };
        cdj_view::Model {
            phase,
            seconds: self.seconds,
            root_count: self.root_count,
            note: &self.note,
            result: self.result,
        }
    }

    fn stop(&self) {
        if let Some((_, stop)) = &self.session {
            stop.cancel();
        }
    }

    fn progress(&mut self, event: local_cdj::Event) {
        match event {
            local_cdj::Event::Started => self.note = event.to_string(),
            local_cdj::Event::Linked { .. } => {
                "Root check complete. You can disconnect LINK in rekordbox."
                    .clone_into(&mut self.note);
                self.result = Some(event);
            }
        }
    }

    fn finished(&mut self, result: Result<(), &'static str>) {
        self.session = None;
        self.root_count = false;
        self.note = match result {
            Ok(()) => {
                "Player 2 stopped. Disconnect LINK in rekordbox if you enabled it.".to_owned()
            }
            Err(why) => format!("Player 2 stopped. {why}"),
        };
    }
}

/// The tabs of the Share / Monitor role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    /// Adapters, scan and live tiles.
    Find,
    /// The export check.
    Check,
    /// Sharing an export.
    Share,
}

/// Why Find decks refuses to listen during a share.
const SHARING: &str = "Stop sharing first";

/// The status line while the window waits for the eject before closing.
const CLOSING: &str = "Stopping sharing; waiting for decks to eject\u{2026}";

/// Shown everywhere once the worker thread is gone.
const WORKER_GONE: &str = "The background worker stopped unexpectedly; restart Prolink Desktop.";

/// The running application.
#[derive(Debug)]
// Independent settings and flags (analysis, CDJ-3000, closing, worker gone),
// not a state machine in disguise.
#[allow(clippy::struct_excessive_bools)]
pub(crate) struct App {
    /// `None` shows the role chooser.
    role: Option<Role>,
    adapters: Adapters,
    /// Index of the chosen adapter in the found list.
    selected: usize,
    phase: Phase,
    /// The Find decks status line.
    note: String,
    /// Why live beats are off, kept until the next monitor session starts.
    beats_unavailable: Option<String>,
    /// The adapter the running session listens on, for the status notes.
    listening_on: String,
    decks: Vec<DeckRow>,
    tiles: BTreeMap<u8, DeckTile>,
    tab: Tab,
    /// The export folder chosen on the Check screen.
    check_root: Option<PathBuf>,
    check_analysis: bool,
    check_phase: check_view::Phase,
    check_note: String,
    report: Option<Report>,
    /// The Test Deck role's screen state.
    deck: TestDeckState,
    /// The Test Deck search box.
    deck_search: String,
    cdj: VirtualCdj,
    commands: Sender<Command>,
    events: Receiver<Event>,
    worker: Option<JoinHandle<()>>,
    share_phase: share_view::Phase,
    share_note: String,
    /// The latest helper output, at most [`LOG_LINES`].
    share_log: VecDeque<String>,
    /// The player number the helper announced.
    share_player: Option<u8>,
    preferred: Option<u8>,
    cdj3000: bool,
    /// The window asked to close while sharing: close once the share ends.
    closing: bool,
    /// Development-only helper location (`--helper-dir`).
    helper_dir: Option<PathBuf>,
    /// The worker thread ended (it panicked): nothing more will happen.
    worker_gone: bool,
    ctx: egui::Context,
}

impl App {
    /// Start the worker and open `role`, or the chooser when it is `None`.
    pub(crate) fn new(ctx: egui::Context, role: Option<Role>, helper_dir: Option<PathBuf>) -> Self {
        let (commands, events, worker) = worker::spawn(ctx.clone());
        let mut app = Self {
            role: None,
            adapters: Adapters::Pending,
            selected: 0,
            phase: Phase::Idle,
            note: String::new(),
            beats_unavailable: None,
            listening_on: String::new(),
            decks: Vec::new(),
            tiles: BTreeMap::new(),
            tab: Tab::Find,
            check_root: None,
            check_analysis: false,
            check_phase: check_view::Phase::Idle,
            check_note: String::new(),
            report: None,
            deck: TestDeckState::default(),
            deck_search: String::new(),
            cdj: VirtualCdj::default(),
            commands,
            events,
            worker: Some(worker),
            share_phase: share_view::Phase::Idle,
            share_note: "Sharing is off.".to_owned(),
            share_log: VecDeque::new(),
            share_player: None,
            preferred: None,
            cdj3000: false,
            closing: false,
            helper_dir,
            worker_gone: false,
            ctx,
        };
        if let Some(role) = role {
            app.select(role);
        }
        app
    }

    /// Open a role.
    fn select(&mut self, role: Role) {
        self.role = Some(role);
        if role == Role::Share {
            self.refresh_adapters();
        }
    }

    /// Ask the worker for the adapter list.
    fn refresh_adapters(&mut self) {
        self.adapters = Adapters::Pending;
        // A dead worker has nothing more to say; the screen stays pending.
        let _ = self.commands.send(Command::RefreshAdapters);
    }

    /// Apply everything the worker has said since the last frame, and notice
    /// a worker that is gone.
    fn pump(&mut self) {
        loop {
            match self.events.try_recv() {
                Ok(event) => self.apply(event),
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
                    self.worker_lost();
                    return;
                }
            }
        }
        // Supervisor threads may still hold a sender; the thread is the truth.
        if self.worker.as_ref().is_some_and(JoinHandle::is_finished) {
            self.worker_lost();
        }
    }

    /// The worker died (a panic): end every activity so nothing stays pinned
    /// on it, and let the window close. Its helper, if any, was given its
    /// eject while the worker unwound.
    fn worker_lost(&mut self) {
        if self.worker_gone {
            return;
        }
        self.worker_gone = true;
        self.share_ended(WORKER_GONE);
        self.stop_listening(WORKER_GONE);
        self.check_phase = check_view::Phase::Idle;
        WORKER_GONE.clone_into(&mut self.check_note);
        self.deck.phase = test_deck::Phase::Idle;
        WORKER_GONE.clone_into(&mut self.deck.note);
        self.cdj.stop();
        self.cdj.finished(Err(WORKER_GONE));
        if matches!(self.adapters, Adapters::Pending) {
            self.adapters = Adapters::Unavailable(WORKER_GONE.to_owned());
        }
    }

    /// Apply one event from the worker.
    fn apply(&mut self, event: Event) {
        match event {
            Event::Adapters(Ok(found), _) if !found.is_empty() => {
                // Keep the same adapter chosen across a refresh when it
                // is still there; otherwise start from the first.
                let previous = self.chosen().map(|chosen| (chosen.name, chosen.ip));
                self.selected = previous
                    .and_then(|(name, ip)| {
                        found
                            .iter()
                            .position(|other| other.name == name && other.ip == ip)
                    })
                    .unwrap_or(0);
                self.adapters = Adapters::Found(found);
            }
            Event::Adapters(listed, reason) => {
                self.adapters = Adapters::Unavailable(
                    reason
                        .map(str::to_owned)
                        .or_else(|| listed.err())
                        .unwrap_or_else(|| "No eligible adapter.".to_owned()),
                );
            }
            Event::Decks(rows) => {
                self.decks = rows;
                if self.phase == Phase::Scanning {
                    self.phase = Phase::Idle;
                    self.note = format!(
                        "Scan finished: {} device(s) heard. Nothing was sent.",
                        self.decks.len()
                    );
                }
            }
            Event::Tile(tile) => {
                self.tiles.insert(tile.number, tile);
            }
            Event::Listen(status) => self.listen_status(status),
            Event::Checked(result) => self.checked(result),
            Event::FolderPicked(folder) if self.role == Some(Role::TestDeck) => {
                // Like Tk: choosing an export lists its tracks.
                if self.deck.folder_picked(folder) {
                    self.deck_search.clear();
                    self.deck_query(&Query::Tracks);
                }
            }
            Event::FolderPicked(folder) => {
                self.check_phase = check_view::Phase::Idle;
                if let Some(folder) = folder {
                    self.check_root = Some(folder);
                    self.report = None;
                    "Ready to check.".clone_into(&mut self.check_note);
                }
            }
            Event::ReportFilePicked(path) => self.save_to(path),
            Event::ReportSaved(note) => {
                self.check_phase = check_view::Phase::Idle;
                self.check_note = note;
            }
            Event::Share(event) => self.share_event(event),
            Event::TestDeck(result) => self.deck.finished(&result),
            Event::VirtualCdj(event) => self.cdj.progress(event),
            Event::VirtualCdjDone(result) => self.cdj.finished(result),
        }
    }

    /// Show the outcome of an export check.
    fn checked(&mut self, result: Result<Report, String>) {
        self.check_phase = check_view::Phase::Idle;
        match result {
            Ok(report) => {
                self.check_note = check_view::summary(&report);
                self.report = Some(report);
            }
            Err(reason) => self.check_note = format!("The check failed: {reason}"),
        }
    }

    /// Write the report to the path the user picked, never over a file.
    fn save_to(&mut self, path: Option<PathBuf>) {
        self.check_phase = check_view::Phase::Idle;
        let (Some(path), Some(report)) = (path, &self.report) else {
            return;
        };
        // Serialising is quick CPU work; the file I/O (which can stall on a
        // slow or removable disk) happens on the worker.
        match check::report_bytes(report) {
            Ok(json) => {
                self.check_phase = check_view::Phase::Checking;
                "Saving the report...".clone_into(&mut self.check_note);
                // The worker owns the receiver: if it is gone, so is the save,
                // and nothing would ever end the "Saving" phase.
                if self
                    .commands
                    .send(Command::SaveReport { path, json })
                    .is_err()
                {
                    self.worker_lost();
                }
            }
            Err(error) => self.check_note = check::save_failure(&error),
        }
    }

    /// Apply what the sharing supervisor reported.
    fn share_event(&mut self, event: ShareEvent) {
        match event {
            ShareEvent::Line(line) => {
                if self.share_log.len() >= LOG_LINES {
                    self.share_log.pop_front();
                }
                self.share_log.push_back(line);
            }
            ShareEvent::Player(number) => {
                self.share_player = Some(number);
                if self.share_phase == share_view::Phase::Sharing {
                    self.share_note = self.sharing_note();
                }
            }
            ShareEvent::Status(status) => self.share_status(status),
        }
    }

    /// "Sharing as player N…", as in Tk.
    fn sharing_note(&self) -> String {
        let identity = self
            .share_player
            .map_or_else(String::new, |number| format!(" as player {number}"));
        format!("Sharing{identity}. Press LINK on your deck and choose this source.")
    }

    /// Follow the share to its end; close the window if it was waiting.
    fn share_status(&mut self, status: ShareStatus) {
        use share_view::Phase;
        let stopping = self.share_phase == Phase::Stopping;
        match status {
            ShareStatus::Starting if !stopping => {
                self.share_phase = Phase::Starting;
                "Waiting for Prolink to start sharing\u{2026}".clone_into(&mut self.share_note);
            }
            ShareStatus::Sharing if !stopping => {
                self.share_phase = Phase::Sharing;
                self.share_note = self.sharing_note();
            }
            ShareStatus::Starting | ShareStatus::Sharing => {}
            ShareStatus::Ejected => self.share_ended("Media ejected. Sharing is off."),
            ShareStatus::EjectTimedOut { pending } => self.share_ended(&format!(
                "Sharing stopped before all decks released the export ({pending} still \
                 mounted). Check the decks before unplugging."
            )),
            ShareStatus::Failed(reason) => self.share_ended(&reason),
            ShareStatus::Stopped => {
                self.share_ended("Sharing stopped without a clean eject. Check the helper log.");
            }
        }
    }

    /// Back to idle with `note`; finish closing if the window was waiting.
    fn share_ended(&mut self, note: &str) {
        self.share_phase = share_view::Phase::Idle;
        note.clone_into(&mut self.share_note);
        if self.closing {
            self.ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    /// Whether Find decks is scanning or monitoring.
    fn listening(&self) -> bool {
        self.phase != Phase::Idle
    }

    /// Carry out what the Share export screen asked for. Sharing and
    /// listening never run together: each refuses while the other runs.
    fn act_share(&mut self, action: share_view::Action) {
        use share_view::{Action, Phase};
        let idle = self.share_phase == Phase::Idle;
        match action {
            Action::Preferred(number) if idle => {
                self.preferred = number.filter(|number| (1..=4).contains(number));
            }
            Action::Cdj3000(on) if idle => self.cdj3000 = on,
            Action::Start | Action::Confirm if self.listening() => {
                self.share_phase = Phase::Idle;
                share_view::LISTENING.clone_into(&mut self.share_note);
            }
            Action::Start if idle => {
                if self.chosen().is_some() && self.check_root.is_some() {
                    self.share_phase = Phase::Confirming;
                }
            }
            Action::Confirm if self.share_phase == Phase::Confirming => self.confirm_share(),
            Action::Cancel if self.share_phase == Phase::Confirming => {
                self.share_phase = Phase::Idle;
            }
            Action::Stop if matches!(self.share_phase, Phase::Starting | Phase::Sharing) => {
                self.stop_share();
            }
            _ => {}
        }
    }

    /// The user confirmed: ask the worker to check and start.
    fn confirm_share(&mut self) {
        let (Some(interface), Some(root)) = (self.chosen(), self.check_root.clone()) else {
            self.share_phase = share_view::Phase::Idle;
            return;
        };
        self.share_phase = share_view::Phase::Starting;
        self.share_player = None;
        self.share_log.clear();
        "Checking the classic export before starting\u{2026}".clone_into(&mut self.share_note);
        let request = ShareRequest {
            interface: interface.name,
            root,
            preferred: self.preferred,
            cdj3000: self.cdj3000,
        };
        let _ = self.commands.send(Command::StartShare {
            request,
            helper_dir: self.helper_dir.clone(),
        });
    }

    /// Ask the helper to eject and exit; the final status follows.
    fn stop_share(&mut self) {
        self.share_phase = share_view::Phase::Stopping;
        "Stopping: waiting for the helper to eject the media\u{2026}"
            .clone_into(&mut self.share_note);
        let _ = self.commands.send(Command::StopShare);
    }

    /// The window was asked to close. With a share running, refuse: stop it
    /// and close once the helper has reported its eject (or its timeout).
    /// Returns whether the window may close now.
    fn close_requested(&mut self) -> bool {
        self.cdj.stop();
        if !self.share_phase.active() {
            return true;
        }
        if !self.closing {
            self.closing = true;
            if self.share_phase != share_view::Phase::Stopping {
                self.stop_share();
            }
            CLOSING.clone_into(&mut self.share_note);
            if self.phase == Phase::Monitoring {
                self.act(Action::Stop);
            }
        }
        false
    }

    /// Carry out what the Check USB export screen asked for.
    fn act_check(&mut self, action: check_view::Action) {
        use check_view::Action;
        // The folder being shared stays put until sharing ends.
        if self.share_phase != share_view::Phase::Idle
            && matches!(action, Action::Choose | Action::Check)
        {
            return;
        }
        match action {
            Action::Analysis(on) => self.check_analysis = on,
            Action::Choose => {
                self.check_phase = check_view::Phase::Dialog;
                let _ = self.commands.send(Command::PickFolder);
            }
            Action::Save => {
                self.check_phase = check_view::Phase::Dialog;
                let _ = self.commands.send(Command::PickReportFile);
            }
            Action::Check => {
                let Some(root) = self.check_root.clone() else {
                    return;
                };
                self.check_phase = check_view::Phase::Checking;
                self.report = None;
                "Checking the export locally...".clone_into(&mut self.check_note);
                let _ = self.commands.send(Command::Check {
                    root,
                    analysis: self.check_analysis,
                });
            }
        }
    }

    /// Ask the simulated deck, unless a request already runs.
    fn deck_query(&mut self, query: &Query) {
        if let Some(request) = self.deck.begin(query) {
            let _ = self.commands.send(Command::TestDeck(request));
        }
    }

    /// Carry out what the Test Deck screen asked for.
    fn act_deck(&mut self, action: deck_view::Action) {
        use deck_view::Action;
        match action {
            Action::Choose => {
                if self.deck.phase == test_deck::Phase::Idle {
                    self.deck.dialog_opened();
                    let _ = self.commands.send(Command::PickFolder);
                }
            }
            Action::Demo => {
                if self.deck.phase == test_deck::Phase::Idle {
                    self.deck.choose(Source::Demo);
                    self.deck_search.clear();
                    self.deck_query(&Query::Tracks);
                }
            }
            Action::Tracks => self.deck_query(&Query::Tracks),
            Action::Playlists => self.deck_query(&Query::Playlists),
            Action::Find => {
                let search = self.deck_search.clone();
                self.deck_query(&Query::Find(search));
            }
            Action::Select(index) => self.deck.selected = Some(index),
            Action::Open => self.deck_open(),
            Action::OpenRow(index) => {
                self.deck.selected = Some(index);
                self.deck_open();
            }
        }
    }

    /// Only Start queues traffic. Keep the role and options locked until the
    /// worker confirms the last player stopped, even if Stop was clicked.
    fn act_virtual_cdj(&mut self, action: cdj_view::Action) {
        use cdj_view::Action;
        if self.cdj.session.is_some() {
            if action == Action::Stop {
                self.cdj.stop();
            }
            return;
        }
        match action {
            Action::Duration(seconds) => self.cdj.seconds = seconds.clamp(5, 120),
            Action::CountRoot(count) => self.cdj.root_count = count,
            Action::Start => {
                let stop = CancellationToken::new();
                self.cdj.session = Some((Instant::now(), stop.clone()));
                self.cdj.result = None;
                "Starting player 2…".clone_into(&mut self.cdj.note);
                let request = Command::VirtualCdj {
                    seconds: self.cdj.seconds,
                    root_count: self.cdj.root_count,
                    stop,
                };
                if self.commands.send(request).is_err() {
                    self.worker_lost();
                }
            }
            Action::Back => {
                self.cdj = VirtualCdj::default();
                self.role = None;
            }
            Action::Stop => {}
        }
    }

    /// Open the selected listing row.
    fn deck_open(&mut self) {
        if let Some(row) = self.deck.selected_row().cloned() {
            self.deck_query(&Query::Open(row));
        }
    }

    /// Show what the listener reported.
    fn listen_status(&mut self, status: ListenStatus) {
        match status {
            ListenStatus::Listening => {
                self.note = format!("Listening on {}. Nothing is sent.", self.listening_on);
            }
            ListenStatus::Quiet { hint } => hint.clone_into(&mut self.note),
            ListenStatus::Fallback { reason } => {
                self.beats_unavailable = Some(format!(
                    "Live beats are unavailable ({reason}). The deck list still updates where it can."
                ));
            }
            ListenStatus::Failed { reason } => {
                self.stop_listening(&format!("Listening failed: {reason}"));
            }
            ListenStatus::AdapterChanged => {
                self.stop_listening("adapter changed: refresh");
            }
            ListenStatus::Stopped => self.stop_listening("Stopped listening."),
        }
    }

    /// Back to idle with `note`; tiles stay but go quiet, since nothing feeds them.
    fn stop_listening(&mut self, note: &str) {
        self.phase = Phase::Idle;
        note.clone_into(&mut self.note);
        for tile in self.tiles.values_mut() {
            *tile = DeckTile::quiet(tile.number);
        }
    }

    /// The adapter currently chosen, if any are listed.
    fn chosen(&self) -> Option<Interface> {
        match &self.adapters {
            Adapters::Found(found) => found.get(self.selected).cloned(),
            Adapters::Pending | Adapters::Unavailable(_) => None,
        }
    }

    /// Carry out what the Find decks screen asked for.
    fn act(&mut self, action: Action) {
        if self.share_phase != share_view::Phase::Idle
            && matches!(
                action,
                Action::Refresh | Action::Select(_) | Action::Scan | Action::Monitor
            )
        {
            SHARING.clone_into(&mut self.note);
            return;
        }
        match action {
            Action::Refresh => self.refresh_adapters(),
            Action::Select(index) => self.selected = index,
            Action::Scan => {
                let Some(interface) = self.chosen() else {
                    return;
                };
                self.phase = Phase::Scanning;
                self.listening_on.clone_from(&interface.name);
                self.decks.clear();
                self.tiles.clear();
                self.note = format!(
                    "Listening on {} for {} seconds. Nothing is sent.",
                    interface.name,
                    crate::listen::SCAN_SECONDS
                );
                let _ = self.commands.send(Command::Scan(interface));
            }
            Action::Monitor => {
                let Some(interface) = self.chosen() else {
                    return;
                };
                self.phase = Phase::Monitoring;
                self.listening_on.clone_from(&interface.name);
                self.beats_unavailable = None;
                self.decks.clear();
                self.tiles.clear();
                self.note = format!("Starting to listen on {}...", interface.name);
                let _ = self.commands.send(Command::StartMonitor(interface));
            }
            Action::Stop => {
                // Never leave the buttons pinned on a worker that went quiet.
                self.stop_listening("Stopped listening.");
                let _ = self.commands.send(Command::StopMonitor);
            }
        }
    }

    fn chooser(&mut self, ui: &mut egui::Ui) {
        ui.heading("Choose a Prolink role");
        for (label, info, role) in CARDS {
            ui.add_space(12.0);
            if ui.button(RichText::new(label).size(15.0)).clicked() {
                self.select(role);
            }
            ui.label(info);
        }
    }

    fn share_screen(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.selectable_value(&mut self.tab, Tab::Find, "Find decks");
            ui.selectable_value(&mut self.tab, Tab::Check, "Check USB export");
            ui.selectable_value(&mut self.tab, Tab::Share, "Share export");
        });
        ui.separator();
        match self.tab {
            Tab::Find => self.find_screen(ui),
            Tab::Check => self.check_screen(ui),
            Tab::Share => self.share_export_screen(ui),
        }
    }

    fn find_screen(&mut self, ui: &mut egui::Ui) {
        let model = find::Model {
            adapters: &self.adapters,
            selected: self.selected,
            phase: self.phase,
            sharing: self.share_phase != share_view::Phase::Idle,
            note: &self.note,
            beats_note: self.beats_unavailable.as_deref(),
            decks: &self.decks,
            tiles: &self.tiles,
        };
        if let Some(action) = find::show(ui, &model) {
            self.act(action);
        }
    }

    fn check_screen(&mut self, ui: &mut egui::Ui) {
        let model = check_view::Model {
            root: self.check_root.as_deref(),
            analysis: self.check_analysis,
            phase: self.check_phase,
            folder_locked: self.share_phase != share_view::Phase::Idle,
            note: &self.check_note,
            report: self.report.as_ref(),
        };
        if let Some(action) = check_view::show(ui, &model) {
            self.act_check(action);
        }
    }

    fn share_export_screen(&mut self, ui: &mut egui::Ui) {
        let adapter = self
            .chosen()
            .map(|chosen| format!("{} ({})", clean(&chosen.name, ADAPTER_LIMIT), chosen.ip));
        let model = share_view::Model {
            adapter: adapter.as_deref(),
            root: self.check_root.as_deref(),
            preferred: self.preferred,
            cdj3000: self.cdj3000,
            phase: self.share_phase,
            listening: self.listening(),
            note: &self.share_note,
            log: &self.share_log,
        };
        if let Some(action) = share_view::show(ui, &model) {
            self.act_share(action);
        }
    }

    fn test_deck_screen(&mut self, ui: &mut egui::Ui) {
        let panel = self.deck.panel();
        let model = deck_view::Model {
            source: self.deck.source.as_ref(),
            phase: self.deck.phase,
            note: &self.deck.note,
            rows: &self.deck.rows,
            selected: self.deck.selected,
            panel: &panel,
        };
        if let Some(action) = deck_view::show(ui, &model, &mut self.deck_search) {
            self.act_deck(action);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.pump();
        // Closing mid-share waits for the eject with the window still drawn;
        // `share_ended` closes it. If the window goes anyway, dropping the
        // app waits for the eject in the worker (see `Drop`).
        if ui.ctx().input(|input| input.viewport().close_requested()) && !self.close_requested() {
            ui.ctx()
                .send_viewport_cmd(egui::ViewportCommand::CancelClose);
        }
        // A worker that dies sends nothing more: keep looking while a share
        // or a close is pending, so the window never waits on it for ever.
        if self.share_phase.active() || self.closing || self.cdj.session.is_some() {
            ui.ctx().request_repaint_after(Duration::from_secs(1));
        }
        egui::CentralPanel::default().show(ui, |ui| match self.role {
            _ if self.worker_gone => {
                ui.heading(WORKER_GONE);
            }
            None => self.chooser(ui),
            Some(Role::Share) => self.share_screen(ui),
            Some(Role::TestDeck) => self.test_deck_screen(ui),
            Some(Role::VirtualCdj) => {
                if let Some(action) = cdj_view::show(ui, &self.cdj.model()) {
                    self.act_virtual_cdj(action);
                }
            }
        });
    }
}

impl Drop for App {
    /// Closing the window ends the worker and waits for it. With a share
    /// still running, that includes the helper's eject (up to
    /// [`crate::share::STOP_GRACE`]): the helper is never killed first.
    fn drop(&mut self) {
        self.cdj.stop();
        let _ = self.commands.send(Command::Shutdown);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    fn app() -> App {
        App::new(egui::Context::default(), None, None)
    }

    #[test]
    fn monitor_and_share_are_exclusive() {
        let mut app = app();
        app.check_root = Some(std::env::temp_dir());
        for listening in [Phase::Monitoring, Phase::Scanning] {
            app.phase = listening;
            app.act_share(share_view::Action::Start);
            assert_eq!(app.share_phase, share_view::Phase::Idle);
            assert_eq!(app.share_note, "Stop listening first");
            // A confirmation left open when listening began is refused too.
            app.share_phase = share_view::Phase::Confirming;
            app.act_share(share_view::Action::Confirm);
            assert_eq!(app.share_phase, share_view::Phase::Idle);
        }
        app.phase = Phase::Idle;
        for sharing in [share_view::Phase::Starting, share_view::Phase::Sharing] {
            app.share_phase = sharing;
            for action in [Action::Monitor, Action::Scan, Action::Refresh] {
                app.note.clear();
                app.act(action);
                assert_eq!(app.phase, Phase::Idle, "{action:?} while sharing");
                assert_eq!(app.note, "Stop sharing first");
            }
        }
    }

    #[test]
    fn closing_mid_share_waits_for_the_eject() {
        let mut app = app();
        app.share_status(ShareStatus::Starting);
        app.share_status(ShareStatus::Sharing);
        assert_eq!(app.share_phase, share_view::Phase::Sharing);
        assert!(!app.close_requested(), "the window must wait");
        assert_eq!(app.share_phase, share_view::Phase::Stopping);
        assert_eq!(app.share_note, CLOSING);
        // A late Sharing does not undo the stop; a second request still waits.
        app.share_status(ShareStatus::Sharing);
        assert!(!app.close_requested());
        assert_eq!(app.share_note, CLOSING);
        app.share_status(ShareStatus::Ejected);
        assert_eq!(app.share_phase, share_view::Phase::Idle);
        assert_eq!(app.share_note, "Media ejected. Sharing is off.");
        assert!(app.close_requested());
    }

    #[test]
    fn a_lost_worker_resets_every_phase_and_lets_the_window_close() {
        let mut app = app();
        app.share_status(ShareStatus::Starting);
        assert!(!app.close_requested(), "the window waits for the share");
        assert_eq!(app.share_phase, share_view::Phase::Stopping);
        app.phase = Phase::Monitoring;
        app.check_phase = check_view::Phase::Checking;
        app.deck.phase = test_deck::Phase::Running;
        // The worker thread died: its event channel is closed.
        let (sender, closed) = std::sync::mpsc::channel();
        drop(sender);
        app.events = closed;
        app.pump();
        assert_eq!(app.share_phase, share_view::Phase::Idle);
        assert_eq!(app.share_note, WORKER_GONE);
        assert_eq!(app.phase, Phase::Idle);
        assert_eq!(app.check_phase, check_view::Phase::Idle);
        assert_eq!(app.deck.phase, test_deck::Phase::Idle);
        assert!(app.close_requested(), "the window must be able to close");
    }

    #[test]
    fn share_outcomes_reach_the_status_line() {
        let mut app = app();
        app.share_status(ShareStatus::Sharing);
        app.share_event(ShareEvent::Player(2));
        assert!(
            app.share_note.starts_with("Sharing as player 2."),
            "{}",
            app.share_note
        );
        app.share_status(ShareStatus::EjectTimedOut { pending: 3 });
        assert!(app.share_note.contains("Check the decks before unplugging"));
        assert_eq!(app.share_phase, share_view::Phase::Idle);
        for index in 0..(LOG_LINES + 5) {
            app.share_event(ShareEvent::Line(index.to_string()));
        }
        assert_eq!(app.share_log.len(), LOG_LINES);
        assert_eq!(app.share_log.back().map(String::as_str), Some("84"));
    }

    #[test]
    fn fallback_note_survives_quiet_and_listening() {
        let mut app = app();
        app.phase = Phase::Monitoring;
        app.listen_status(ListenStatus::Fallback {
            reason: "port busy".to_owned(),
        });
        let kept = app.beats_unavailable.clone().unwrap();
        assert!(kept.contains("port busy"), "reason missing: {kept}");
        app.listen_status(ListenStatus::Quiet { hint: "hint" });
        app.listen_status(ListenStatus::Listening);
        assert_eq!(app.beats_unavailable.as_deref(), Some(kept.as_str()));
        assert_eq!(app.phase, Phase::Monitoring);
    }

    #[test]
    fn saving_over_an_existing_file_is_refused_with_a_clear_note() {
        let dir = std::env::temp_dir().join(format!("prolink-app-save-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (mut app, commands) = app_with_commands();
        app.checked(Ok(check::run_check(&dir, false)));
        let target = dir.join("report.json");
        // The save is a command for the worker; run its job here and feed the
        // answer back as the worker would.
        let save = |app: &mut App, target: &PathBuf| {
            app.save_to(Some(target.clone()));
            assert_eq!(app.check_phase, check_view::Phase::Checking);
            let Ok(Command::SaveReport { path, json }) = commands.try_recv() else {
                panic!("no SaveReport command");
            };
            app.apply(Event::ReportSaved(check::save_note(&path, &json)));
            assert_eq!(app.check_phase, check_view::Phase::Idle);
        };
        save(&mut app, &target);
        assert!(app.check_note.contains("saved"), "{}", app.check_note);
        save(&mut app, &target);
        assert_eq!(
            app.check_note,
            "A file with that name already exists; choose another name."
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn failed_listening_returns_the_ui_to_idle() {
        let mut app = app();
        app.phase = Phase::Monitoring;
        app.listen_status(ListenStatus::Failed {
            reason: "port 50000 is busy".to_owned(),
        });
        assert_eq!(app.phase, Phase::Idle);
        assert!(app.note.contains("port 50000 is busy"), "{}", app.note);
        app.phase = Phase::Monitoring;
        app.act(Action::Stop);
        assert_eq!(app.phase, Phase::Idle, "Stop must not wait for the worker");
    }

    /// An app whose commands go to a receiver the test can read.
    #[test]
    fn a_save_with_the_worker_gone_does_not_stay_saving() {
        let dir =
            std::env::temp_dir().join(format!("prolink-app-save-gone-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (mut app, commands) = app_with_commands();
        app.checked(Ok(check::run_check(&dir, false)));
        drop(commands);
        app.save_to(Some(dir.join("report.json")));
        assert_eq!(app.check_phase, check_view::Phase::Idle);
        assert_eq!(app.check_note, WORKER_GONE);
        assert!(!dir.join("report.json").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn app_with_commands() -> (App, Receiver<Command>) {
        let mut app = app();
        let (sender, receiver) = std::sync::mpsc::channel();
        app.commands = sender;
        (app, receiver)
    }

    #[test]
    fn virtual_cdj_opens_idle_and_requires_explicit_start_and_root_opt_in() {
        use cdj_view::Action;
        let (mut app, commands) = app_with_commands();
        app.select(Role::VirtualCdj);
        assert!(
            commands.try_recv().is_err(),
            "opening the role sends nothing"
        );
        assert_eq!(app.cdj.model().phase, cdj_view::Phase::Idle);
        app.act_virtual_cdj(Action::Start);
        let Command::VirtualCdj {
            seconds,
            root_count,
            stop,
        } = commands.try_recv().unwrap()
        else {
            panic!("expected the local player");
        };
        assert_eq!(seconds, 45);
        assert!(!root_count, "database access must default to off");
        app.apply(Event::VirtualCdj(local_cdj::Event::Started));
        assert_eq!(app.cdj.note, local_cdj::Event::Started.to_string());
        app.act_virtual_cdj(Action::Stop);
        assert!(stop.is_cancelled());
        assert_eq!(app.cdj.model().phase, cdj_view::Phase::Stopping);
        app.act_virtual_cdj(Action::Back);
        app.act_virtual_cdj(Action::Start);
        assert_eq!(app.role, Some(Role::VirtualCdj));
        assert!(commands.try_recv().is_err(), "wait until the sockets close");
        app.apply(Event::VirtualCdjDone(Ok(())));
        app.act_virtual_cdj(Action::CountRoot(true));
        app.act_virtual_cdj(Action::Duration(15));
        app.act_virtual_cdj(Action::Start);
        assert!(matches!(
            commands.try_recv(),
            Ok(Command::VirtualCdj {
                seconds: 15,
                root_count: true,
                ..
            })
        ));
        let linked = local_cdj::Event::Linked {
            server: 17,
            categories: 8,
        };
        app.apply(Event::VirtualCdj(linked));
        app.apply(Event::VirtualCdjDone(Ok(())));
        assert_eq!(app.cdj.model().result, Some(linked));
        assert!(!app.cdj.root_count, "consent lasts for one session");
        app.act_virtual_cdj(Action::Back);
        assert_eq!(app.role, None);
    }

    #[test]
    fn closing_or_dropping_the_window_cancels_the_virtual_cdj() {
        for close_request in [true, false] {
            let (mut app, commands) = app_with_commands();
            app.select(Role::VirtualCdj);
            app.act_virtual_cdj(cdj_view::Action::Start);
            let Command::VirtualCdj { stop, .. } = commands.try_recv().unwrap() else {
                panic!("expected the local player");
            };
            assert!(!stop.is_cancelled());
            if close_request {
                assert!(app.close_requested(), "the local player needs no eject");
                assert!(stop.is_cancelled());
            }
            drop(app);
            assert!(stop.is_cancelled());
        }
    }

    #[test]
    fn a_virtual_cdj_error_unblocks_the_controls_and_resets_consent() {
        let (mut app, _commands) = app_with_commands();
        app.select(Role::VirtualCdj);
        app.act_virtual_cdj(cdj_view::Action::CountRoot(true));
        app.act_virtual_cdj(cdj_view::Action::Start);
        app.apply(Event::VirtualCdjDone(Err("No local service.")));
        assert_eq!(app.cdj.model().phase, cdj_view::Phase::Idle);
        assert!(!app.cdj.root_count);
        assert!(app.cdj.note.contains("No local service."));
    }

    fn deck_row(kind: test_deck::Kind) -> test_deck::Row {
        test_deck::Row {
            id: 7,
            kind,
            title: "row".to_owned(),
        }
    }

    #[test]
    fn an_error_or_an_empty_adapter_list_is_unavailable() {
        let mut app = app();
        app.apply(Event::Adapters(Err("no route".to_owned()), None));
        assert!(matches!(&app.adapters, Adapters::Unavailable(why) if why == "no route"));
        app.apply(Event::Adapters(Ok(Vec::new()), None));
        assert!(
            matches!(&app.adapters, Adapters::Unavailable(why) if why == "No eligible adapter.")
        );
        // The policy's own explanation wins over the generic one.
        app.apply(Event::Adapters(Ok(Vec::new()), Some("Plug in a cable.")));
        assert!(matches!(&app.adapters, Adapters::Unavailable(why) if why == "Plug in a cable."));
    }

    #[test]
    fn trying_the_demo_and_choosing_an_export_both_start_fresh_track_lists() {
        let (mut app, commands) = app_with_commands();
        app.role = Some(Role::TestDeck);
        app.deck.choose(Source::Export(PathBuf::from("old")));
        app.deck.rows = vec![deck_row(test_deck::Kind::Track)];
        app.deck.selected = Some(0);
        app.deck_search = "old search".to_owned();
        app.act_deck(deck_view::Action::Demo);
        let Command::TestDeck(request) = commands.try_recv().unwrap() else {
            panic!("expected the demo track list");
        };
        assert_eq!(request.export, Source::Demo);
        assert!(request.search.is_none() && request.folder.is_none());
        assert!(request.track.is_none() && request.playlist.is_none());
        assert!(app.deck.rows.is_empty() && app.deck.selected.is_none());
        assert!(app.deck_search.is_empty());
        app.act_deck(deck_view::Action::Demo);
        assert!(commands.try_recv().is_err(), "do not overlap requests");
        app.apply(Event::TestDeck(Ok(serde_json::json!({
            "schema_version": 1, "mode": "loopback", "demo": true,
            "menus": [], "rows": [{"id": 1, "kind": "track", "title": "First Light"}],
            "entries_returned_by_server": 1, "load": null
        }))));
        app.act_deck(deck_view::Action::Select(0));
        app.deck_search = "Light".to_owned();
        app.act_deck(deck_view::Action::Choose);
        assert!(matches!(commands.try_recv(), Ok(Command::PickFolder)));
        app.apply(Event::FolderPicked(None));
        assert!(commands.try_recv().is_err());
        assert_eq!(app.deck.source, Some(Source::Demo));
        assert_eq!(app.deck.selected_row().unwrap().id, 1);
        assert_eq!(app.deck_search, "Light");

        app.act_deck(deck_view::Action::Choose);
        assert!(matches!(commands.try_recv(), Ok(Command::PickFolder)));
        let folder = PathBuf::from("new");
        app.apply(Event::FolderPicked(Some(folder.clone())));
        let Command::TestDeck(request) = commands.try_recv().unwrap() else {
            panic!("expected the chosen export's track list");
        };
        assert_eq!(request.export, Source::Export(folder));
        assert!(app.deck.rows.is_empty() && app.deck.selected.is_none());
        assert!(app.deck.report.is_none() && app.deck_search.is_empty());
    }

    #[test]
    fn a_menu_row_is_not_openable() {
        let (mut app, commands) = app_with_commands();
        app.deck.choose(Source::Export(std::env::temp_dir()));
        app.deck.rows = vec![deck_row(test_deck::Kind::Menu)];
        app.act_deck(deck_view::Action::OpenRow(0));
        assert!(commands.try_recv().is_err(), "a menu must send nothing");
        assert_eq!(app.deck.phase, test_deck::Phase::Idle);
        // The same row as a track is sent: the test is not vacuous.
        app.deck.rows = vec![deck_row(test_deck::Kind::Track)];
        app.act_deck(deck_view::Action::OpenRow(0));
        assert!(matches!(commands.try_recv(), Ok(Command::TestDeck(_))));
        assert_eq!(app.deck.phase, test_deck::Phase::Running);
    }

    #[test]
    fn open_row_is_ignored_while_a_probe_runs() {
        let (mut app, commands) = app_with_commands();
        app.deck.choose(Source::Export(std::env::temp_dir()));
        app.deck.rows = vec![deck_row(test_deck::Kind::Track)];
        app.deck.phase = test_deck::Phase::Running;
        app.act_deck(deck_view::Action::OpenRow(0));
        assert!(commands.try_recv().is_err(), "one probe at a time");
        assert_eq!(app.deck.phase, test_deck::Phase::Running);
    }
}
