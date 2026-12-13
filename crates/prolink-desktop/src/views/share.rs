// SPDX-License-Identifier: GPL-3.0-only

//! The Share export screen: adapter and folder, player options, start and
//! stop, the status line and the helper log, plus the confirmation dialog.
//! Pure drawing: it reads a [`Model`] and says what was clicked.

use std::collections::VecDeque;
use std::path::Path;

use eframe::egui;

use crate::text::{LABEL_LIMIT, clean};

/// The warning lines, as in the Tk application.
pub(crate) const HEADER: &str =
    "Serve the selected classic USB export over Ethernet. This sends LINK traffic.";
/// The second warning line.
pub(crate) const ADVICE: &str = "Use a dedicated wired switch and a disposable local export. \
                                 This is not rekordbox computer LINK Export.";
/// Why Start sharing is off while Find decks listens.
pub(crate) const LISTENING: &str = "Stop listening first";

/// How many helper output lines are kept, as Tk's `MAX_LOG_LINES`.
pub(crate) const LOG_LINES: usize = 80;

/// Where sharing is.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Not sharing.
    #[default]
    Idle,
    /// The confirmation dialog is open.
    Confirming,
    /// Checks run or the helper starts.
    Starting,
    /// The helper is ready.
    Sharing,
    /// Stop was asked for; waiting for the eject.
    Stopping,
}

impl Phase {
    /// Whether a helper may be running or about to run.
    pub(crate) const fn active(self) -> bool {
        matches!(self, Self::Starting | Self::Sharing | Self::Stopping)
    }
}

/// What the user asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Choose the preferred player, or `None` for Auto.
    Preferred(Option<u8>),
    /// Set "CDJ-3000 players numbered 5 or 6".
    Cdj3000(bool),
    /// Open the confirmation dialog.
    Start,
    /// The dialog said yes.
    Confirm,
    /// The dialog said no.
    Cancel,
    /// Stop sharing.
    Stop,
}

/// Everything the screen shows.
#[derive(Debug)]
pub(crate) struct Model<'a> {
    /// The chosen adapter, as a label, if any.
    pub(crate) adapter: Option<&'a str>,
    /// The export folder chosen on the Check screen.
    pub(crate) root: Option<&'a Path>,
    /// The preferred player, `None` for Auto.
    pub(crate) preferred: Option<u8>,
    /// Whether the CDJ-3000 numbers are allowed.
    pub(crate) cdj3000: bool,
    /// Where sharing is.
    pub(crate) phase: Phase,
    /// Whether Find decks is scanning or monitoring.
    pub(crate) listening: bool,
    /// The status line.
    pub(crate) note: &'a str,
    /// The latest helper output lines.
    pub(crate) log: &'a VecDeque<String>,
}

/// The export folder as shown.
pub(crate) fn root_label(root: &Path) -> String {
    clean(&root.display().to_string(), LABEL_LIMIT)
}

/// The confirmation text, as in Tk's dialog.
pub(crate) fn confirmation(root: &Path, adapter: &str) -> String {
    format!(
        "Publish the classic library in:\n{}\n\nOver {adapter}. Decks on the wired network \
         can browse and load the export. Proceed only on a dedicated DJ network.",
        root_label(root)
    )
}

/// Draw the screen and return what was clicked, if anything.
pub(crate) fn show(ui: &mut egui::Ui, model: &Model<'_>) -> Option<Action> {
    let mut action = None;
    let idle = model.phase == Phase::Idle;
    ui.heading("Share export");
    ui.add_space(8.0);
    ui.label(HEADER);
    ui.label(ADVICE);
    ui.add_space(8.0);
    ui.label(format!(
        "Adapter: {}",
        model.adapter.unwrap_or("choose one in Find decks")
    ));
    ui.label(format!(
        "Export: {}",
        model
            .root
            .map_or_else(|| "choose one in Check USB export".to_owned(), root_label)
    ));
    ui.add_space(8.0);
    ui.add_enabled_ui(idle && !model.listening, |ui| {
        ui.horizontal(|ui| {
            ui.label("Preferred player:");
            let shown = model
                .preferred
                .map_or_else(|| "Auto".to_owned(), |number| number.to_string());
            let mut preferred = model.preferred;
            egui::ComboBox::from_id_salt("preferred-player")
                .selected_text(shown)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut preferred, None, "Auto");
                    for number in 1..=4u8 {
                        ui.selectable_value(&mut preferred, Some(number), number.to_string());
                    }
                });
            if preferred != model.preferred {
                action = Some(Action::Preferred(preferred));
            }
            let mut cdj3000 = model.cdj3000;
            if ui
                .checkbox(&mut cdj3000, "CDJ-3000 players numbered 5 or 6")
                .changed()
            {
                action = Some(Action::Cdj3000(cdj3000));
            }
        });
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let ready = idle && !model.listening && model.adapter.is_some() && model.root.is_some();
        if ui
            .add_enabled(ready, egui::Button::new("Start sharing\u{2026}"))
            .clicked()
        {
            action = Some(Action::Start);
        }
        if ui
            .add_enabled(
                matches!(model.phase, Phase::Starting | Phase::Sharing),
                egui::Button::new("Stop sharing"),
            )
            .clicked()
        {
            action = Some(Action::Stop);
        }
        if model.listening && idle {
            ui.label(egui::RichText::new(LISTENING).weak());
        }
    });
    if !model.note.is_empty() {
        ui.add_space(4.0);
        ui.label(model.note);
    }
    ui.add_space(8.0);
    egui::ScrollArea::vertical()
        .stick_to_bottom(true)
        .show(ui, |ui| {
            for line in model.log {
                ui.monospace(line);
            }
        });
    if model.phase == Phase::Confirming
        && let (Some(root), Some(adapter)) = (model.root, model.adapter)
    {
        egui::Window::new("Share this export?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .show(ui.ctx(), |ui| {
                ui.label(confirmation(root, adapter));
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    if ui.button("Start sharing").clicked() {
                        action = Some(Action::Confirm);
                    }
                    if ui.button("Cancel").clicked() {
                        action = Some(Action::Cancel);
                    }
                });
            });
    }
    action
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn confirmation_names_folder_and_adapter_cleaned() {
        let text = confirmation(Path::new("/Volumes/US\u{202e}B"), "en7 (169.254.1.2)");
        assert!(text.contains("/Volumes/US B"), "{text}");
        assert!(text.contains("Over en7 (169.254.1.2)."), "{text}");
        assert!(!text.contains('\u{202e}'));
    }

    #[test]
    fn only_running_phases_are_active() {
        assert!(!Phase::Idle.active());
        assert!(!Phase::Confirming.active());
        assert!(Phase::Starting.active() && Phase::Sharing.active() && Phase::Stopping.active());
    }
}
