// SPDX-License-Identifier: GPL-3.0-only

//! The Virtual CDJ role sends packets to this computer. The separate LINK
//! switch in rekordbox can make its collection available beyond this computer.
//! Keep that distinction visible before, during and after the countdown.

use eframe::egui;

/// The timer is informational. The protocol task enforces the time limit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Phase {
    Idle,
    Running(u64),
    Stopping,
}

/// Everything shown in the panel, including the last successful root count.
#[derive(Debug)]
pub(crate) struct Model<'a> {
    pub(crate) phase: Phase,
    pub(crate) seconds: u16,
    pub(crate) root_count: bool,
    pub(crate) note: &'a str,
    pub(crate) result: Option<prolink::local_cdj::Event>,
}

/// Only the Start button begins a session.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    Duration(u16),
    CountRoot(bool),
    Start,
    Stop,
    Back,
}

/// Draw the role and return the user's action.
pub(crate) fn show(ui: &mut egui::Ui, model: &Model<'_>) -> Option<Action> {
    let mut action = None;
    let idle = model.phase == Phase::Idle;
    egui::ScrollArea::vertical().show(ui, |ui| {
        ui.horizontal(|ui| {
            ui.heading("Virtual CDJ");
            ui.weak("Experimental");
        });
        ui.label(
            "Open rekordbox in EXPORT mode on this computer. Start player 2 here and \
             look for LINK in rekordbox.",
        );
        ui.add_space(8.0);
        ui.group(|ui| {
            ui.strong("Prolink sends only to 127.0.0.1");
            ui.label(
                "rekordbox may share your collection over Wi-Fi or Ethernet. Use an \
                 isolated network and a disposable library.",
            );
            ui.label(
                "If you press LINK, disconnect it in rekordbox when done. \
                 Stopping the player here only stops Prolink.",
            );
        });
        ui.add_space(8.0);
        ui.add_enabled_ui(idle, |ui| {
            let mut seconds = model.seconds;
            if ui
                .add(
                    egui::Slider::new(&mut seconds, 5..=120)
                        .suffix(" s")
                        .text("Stop after"),
                )
                .changed()
            {
                action = Some(Action::Duration(seconds));
            }
            let mut count = model.root_count;
            if ui
                .checkbox(
                    &mut count,
                    "Count top-level categories once when LINK is active",
                )
                .changed()
            {
                action = Some(Action::CountRoot(count));
            }
        });
        ui.weak(if model.root_count {
            "The check opens the root menu only. Playlists and tracks stay closed."
        } else {
            "Leave unchecked for discovery and idle status only, without database requests."
        });
        ui.add_space(8.0);
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(idle, egui::Button::new("Start Virtual CDJ"))
                .clicked()
            {
                action = Some(Action::Start);
            }
            if ui
                .add_enabled(
                    matches!(model.phase, Phase::Running(_)),
                    egui::Button::new("Stop"),
                )
                .clicked()
            {
                action = Some(Action::Stop);
            }
            match model.phase {
                Phase::Idle => {
                    if ui.link("Choose another role").clicked() {
                        action = Some(Action::Back);
                    }
                }
                Phase::Running(left) => {
                    ui.spinner();
                    ui.label(format!("{left} s remaining"));
                }
                Phase::Stopping => {
                    ui.spinner();
                    ui.label("Stopping…");
                }
            }
        });
        ui.separator();
        ui.label(model.note);
        if let Some(result) = model.result {
            ui.strong(result.to_string());
        }
    });
    action
}
