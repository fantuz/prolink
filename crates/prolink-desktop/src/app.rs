// SPDX-License-Identifier: GPL-3.0-only

//! The application window: the role chooser and the screen each role opens.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::thread::JoinHandle;

use eframe::egui::{self, RichText};
use prolink::Interface;
use prolink_cli::doctor::Report;

use crate::check;
use crate::listen::{DeckRow, DeckTile, ListenStatus};
use crate::views::check as check_view;
use crate::views::find::{self, Action, Adapters, Phase};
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
}

/// The window title, `Prolink Desktop <VERSION>`.
pub(crate) fn title() -> String {
    format!("Prolink Desktop {VERSION}")
}

/// The role cards: button label, description, role.
const CARDS: [(&str, &str, Role); 2] = [
    (
        "Share / Monitor",
        "Find decks, check an export, or share to a dedicated wired DJ network.",
        Role::Share,
    ),
    (
        "Test Deck",
        "Test an export with a simulated client on this computer only.",
        Role::TestDeck,
    ),
];

/// The tabs of the Share / Monitor role.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tab {
    /// Adapters, scan and live tiles.
    Find,
    /// The export check.
    Check,
}

/// The running application.
#[derive(Debug)]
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
    commands: Sender<Command>,
    events: Receiver<Event>,
    worker: Option<JoinHandle<()>>,
    /// Development-only helper location, used once sharing exists.
    #[allow(dead_code, reason = "consumed by the share screen in a later task")]
    helper_dir: Option<PathBuf>,
}

impl App {
    /// Start the worker and open `role`, or the chooser when it is `None`.
    pub(crate) fn new(ctx: egui::Context, role: Option<Role>, helper_dir: Option<PathBuf>) -> Self {
        let (commands, events, worker) = worker::spawn(ctx);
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
            commands,
            events,
            worker: Some(worker),
            helper_dir,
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

    /// Apply everything the worker has said since the last frame.
    fn pump(&mut self) {
        while let Ok(event) = self.events.try_recv() {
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
                Event::FolderPicked(folder) => {
                    self.check_phase = check_view::Phase::Idle;
                    if let Some(folder) = folder {
                        self.check_root = Some(folder);
                        self.report = None;
                        "Ready to check.".clone_into(&mut self.check_note);
                    }
                }
                Event::ReportFilePicked(path) => self.save_to(path),
            }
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
        self.check_note = match check::save_report(&path, report) {
            Ok(()) => "Report saved. Review any track paths before sharing it.".to_owned(),
            Err(error) => check::save_failure(&error),
        };
    }

    /// Carry out what the Check USB export screen asked for.
    fn act_check(&mut self, action: check_view::Action) {
        use check_view::Action;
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
        });
        ui.separator();
        if self.tab == Tab::Check {
            self.check_screen(ui);
            return;
        }
        let model = find::Model {
            adapters: &self.adapters,
            selected: self.selected,
            phase: self.phase,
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
            note: &self.check_note,
            report: self.report.as_ref(),
        };
        if let Some(action) = check_view::show(ui, &model) {
            self.act_check(action);
        }
    }

    fn test_deck_screen(ui: &mut egui::Ui) {
        ui.heading("Test Deck");
        ui.add_space(8.0);
        ui.label("Test an export with a simulated client on this computer only.");
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.pump();
        egui::CentralPanel::default().show(ui, |ui| match self.role {
            None => self.chooser(ui),
            Some(Role::Share) => self.share_screen(ui),
            Some(Role::TestDeck) => Self::test_deck_screen(ui),
        });
    }
}

impl Drop for App {
    /// Closing the window ends the worker and waits for it.
    fn drop(&mut self) {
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
        let mut app = app();
        app.checked(Ok(check::run_check(&dir, false)));
        let target = dir.join("report.json");
        app.save_to(Some(target.clone()));
        assert!(app.check_note.contains("saved"), "{}", app.check_note);
        app.save_to(Some(target));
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
}
