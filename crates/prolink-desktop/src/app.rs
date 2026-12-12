// SPDX-License-Identifier: GPL-3.0-only

//! The application window: the role chooser and the screen each role opens.

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, Sender};
use std::thread::JoinHandle;

use eframe::egui::{self, RichText};
use prolink::Interface;

use crate::text::{ADAPTER_LIMIT, clean};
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

/// What the adapter list currently says.
#[derive(Debug, Default)]
enum Adapters {
    /// Not asked for yet, or an answer is on its way.
    #[default]
    Pending,
    /// The eligible adapters.
    Found(Vec<Interface>),
    /// None qualify, or listing failed: the explanation.
    Unavailable(String),
}

/// The running application.
#[derive(Debug)]
pub(crate) struct App {
    /// `None` shows the role chooser.
    role: Option<Role>,
    adapters: Adapters,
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
        ui.heading("Share / Monitor");
        ui.add_space(8.0);
        match &self.adapters {
            Adapters::Pending => {
                ui.label("Looking for wired adapters...");
            }
            Adapters::Found(found) => {
                ui.label("Wired adapters:");
                for interface in found {
                    ui.label(format!(
                        "{} ({})",
                        clean(&interface.name, ADAPTER_LIMIT),
                        interface.ip
                    ));
                }
            }
            Adapters::Unavailable(reason) => {
                ui.label(reason);
            }
        }
        ui.add_space(8.0);
        if ui.button("Refresh adapters").clicked() {
            self.refresh_adapters();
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
