// SPDX-License-Identifier: GPL-3.0-only

//! The Find decks screen: adapter choice, scan and monitor buttons, the deck
//! list and the live beat tiles. Pure drawing: it reads a [`Model`] and says
//! what the user asked for through an [`Action`].

use std::collections::BTreeMap;

use eframe::egui::{self, Color32, RichText, Sense, vec2};
use prolink::Interface;

use crate::listen::{DeckRow, DeckTile, deck_label};
use crate::text::{ADAPTER_LIMIT, clean};

/// The step text, as in the Tk application.
pub(crate) const STEP: &str = "1. Select the Ethernet adapter connected to your DJ switch.";

/// What the adapter list currently says.
#[derive(Debug, Default)]
pub(crate) enum Adapters {
    /// Not asked for yet, or an answer is on its way.
    #[default]
    Pending,
    /// The eligible adapters.
    Found(Vec<Interface>),
    /// None qualify, or listing failed: the explanation.
    Unavailable(String),
}

/// What the listener is doing, which decides which buttons work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Nothing running.
    #[default]
    Idle,
    /// A one-shot scan is listening.
    Scanning,
    /// The live monitor runs.
    Monitoring,
}

/// What the user asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Re-list the adapters.
    Refresh,
    /// Pick the adapter at this index.
    Select(usize),
    /// Listen once.
    Scan,
    /// Listen continuously.
    Monitor,
    /// End the continuous listener.
    Stop,
}

/// Everything the screen shows.
#[derive(Debug)]
pub(crate) struct Model<'a> {
    /// The adapter list.
    pub(crate) adapters: &'a Adapters,
    /// Index of the chosen adapter in the list.
    pub(crate) selected: usize,
    /// What is running.
    pub(crate) phase: Phase,
    /// Whether a share runs: the network is taken, so nothing here starts.
    pub(crate) sharing: bool,
    /// The status line.
    pub(crate) note: &'a str,
    /// Why live beats are off, drawn on its own line.
    pub(crate) beats_note: Option<&'a str>,
    /// The devices heard.
    pub(crate) decks: &'a [DeckRow],
    /// Live beat state by device number.
    pub(crate) tiles: &'a BTreeMap<u8, DeckTile>,
}

/// The text for a tile's tempo, `128.00`.
pub(crate) fn bpm_text(bpm: f64) -> String {
    format!("{bpm:.2}")
}

/// One tile per known number: every device in the list, and every number that
/// has beaten, in number order. A device without beats is "quiet".
fn tile_numbers(decks: &[DeckRow], tiles: &BTreeMap<u8, DeckTile>) -> Vec<u8> {
    let mut numbers: Vec<u8> = decks
        .iter()
        .map(|deck| deck.number)
        .chain(tiles.keys().copied())
        .collect();
    numbers.sort_unstable();
    numbers.dedup();
    numbers
}

/// Draw the screen and return what was clicked, if anything.
pub(crate) fn show(ui: &mut egui::Ui, model: &Model<'_>) -> Option<Action> {
    let mut action = None;
    ui.heading("Find decks");
    ui.add_space(8.0);
    ui.label(STEP);
    match model.adapters {
        Adapters::Pending => {
            ui.label("Looking for wired adapters...");
        }
        Adapters::Found(found) => {
            for (index, interface) in found.iter().enumerate() {
                let label = format!(
                    "{} ({})",
                    clean(&interface.name, ADAPTER_LIMIT),
                    interface.ip
                );
                if ui
                    .add_enabled(
                        model.phase == Phase::Idle && !model.sharing,
                        egui::RadioButton::new(model.selected == index, label),
                    )
                    .clicked()
                {
                    action = Some(Action::Select(index));
                }
            }
        }
        Adapters::Unavailable(reason) => {
            ui.label(reason);
        }
    }
    let usable = matches!(model.adapters, Adapters::Found(found) if !found.is_empty());
    let idle = model.phase == Phase::Idle && !model.sharing;
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(idle, egui::Button::new("Refresh adapters"))
            .clicked()
        {
            action = Some(Action::Refresh);
        }
        if ui
            .add_enabled(usable && idle, egui::Button::new("Scan once"))
            .clicked()
        {
            action = Some(Action::Scan);
        }
        if ui
            .add_enabled(usable && idle, egui::Button::new("Monitor decks"))
            .clicked()
        {
            action = Some(Action::Monitor);
        }
        if ui
            .add_enabled(
                model.phase == Phase::Monitoring,
                egui::Button::new("Stop listening"),
            )
            .clicked()
        {
            action = Some(Action::Stop);
        }
    });
    if !model.note.is_empty() {
        ui.add_space(4.0);
        ui.label(model.note);
    }
    if let Some(note) = model.beats_note {
        ui.colored_label(Color32::from_rgb(0xe6, 0x7e, 0x22), note);
    }
    ui.add_space(8.0);
    egui::ScrollArea::vertical().show(ui, |ui| {
        deck_list(ui, model.decks);
        ui.add_space(8.0);
        tile_grid(ui, model.decks, model.tiles);
    });
    action
}

/// The device table from discovery.
fn deck_list(ui: &mut egui::Ui, decks: &[DeckRow]) {
    if decks.is_empty() {
        return;
    }
    egui::Grid::new("decks").striped(true).show(ui, |ui| {
        for heading in ["No.", "Name", "Type", "Address", ""] {
            ui.strong(heading);
        }
        ui.end_row();
        for deck in decks {
            ui.label(deck.number.to_string());
            ui.label(deck_label(&deck.name));
            ui.label(deck.kind);
            ui.label(deck.address.to_string());
            ui.label(if deck.online { "" } else { "offline" });
            ui.end_row();
        }
    });
}

/// The live tiles: number, name, BPM and four beat dots, or "quiet".
fn tile_grid(ui: &mut egui::Ui, decks: &[DeckRow], tiles: &BTreeMap<u8, DeckTile>) {
    ui.horizontal_wrapped(|ui| {
        for number in tile_numbers(decks, tiles) {
            let tile = tiles
                .get(&number)
                .copied()
                .unwrap_or(DeckTile::quiet(number));
            let name = decks
                .iter()
                .find(|deck| deck.number == number)
                .map_or_else(|| format!("Deck {number}"), |deck| deck_label(&deck.name));
            ui.group(|ui| {
                ui.set_width(150.0);
                ui.vertical(|ui| {
                    ui.label(RichText::new(number.to_string()).strong().size(18.0));
                    ui.add(egui::Label::new(name).truncate());
                    if tile.beating {
                        let text = tile.bpm.map_or_else(String::new, bpm_text);
                        ui.label(RichText::new(text).size(20.0));
                        beat_dots(ui, tile.beat_in_bar);
                    } else {
                        ui.label(RichText::new("quiet").weak());
                    }
                });
            });
        }
    });
}

/// Four dots with the current beat of the bar filled.
fn beat_dots(ui: &mut egui::Ui, current: Option<u8>) {
    let (rect, _) = ui.allocate_exact_size(vec2(72.0, 14.0), Sense::hover());
    for beat in 1..=4u8 {
        let centre = rect.left_center() + vec2(7.0 + f32::from(beat - 1) * 18.0, 0.0);
        let colour = if current == Some(beat) {
            Color32::from_rgb(0x2e, 0xcc, 0x71)
        } else {
            ui.visuals().widgets.noninteractive.bg_stroke.color
        };
        ui.painter().circle_filled(centre, 6.0, colour);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bpm_shows_two_decimals() {
        assert_eq!(bpm_text(128.0), "128.00");
        assert_eq!(bpm_text(145.004), "145.00");
    }

    #[test]
    fn tiles_cover_listed_and_beating_decks_once() {
        let row = |number| DeckRow {
            number,
            name: String::new(),
            address: std::net::Ipv4Addr::LOCALHOST,
            kind: "CDJ",
            online: true,
        };
        let mut tiles = BTreeMap::new();
        tiles.insert(3, DeckTile::quiet(3));
        tiles.insert(1, DeckTile::quiet(1));
        assert_eq!(tile_numbers(&[row(2), row(1)], &tiles), [1, 2, 3]);
    }
}
