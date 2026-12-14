// SPDX-License-Identifier: GPL-3.0-only

//! The Test Deck screen: source, Tracks / Playlists / Find, the
//! listing, "Open / test load" and the report panel. Pure drawing: it reads
//! a [`Model`] and says what was clicked.

use eframe::egui::{self, RichText};
use prolink_cli::test_deck::Source;

use crate::test_deck::{Phase, QUERY_LIMIT, Row};
use crate::text::{LABEL_LIMIT, clean};

/// The source and the network boundary stay visible while browsing.
pub(crate) const HEADER: &str = "Browse a read-only library using Prolink's real server and \
     client. This runs only on this PC. Nothing is announced to physical decks.";

/// What the user asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Open the folder picker.
    Choose,
    /// Use the built-in synthetic library.
    Demo,
    /// List the tracks.
    Tracks,
    /// Browse the playlists.
    Playlists,
    /// Find track titles matching the search box.
    Find,
    /// Select this listing row.
    Select(usize),
    /// Open the selected row.
    Open,
    /// Open this double-clicked row.
    OpenRow(usize),
}

/// Everything the screen shows.
#[derive(Debug)]
pub(crate) struct Model<'a> {
    /// The active library, if any.
    pub(crate) source: Option<&'a Source>,
    /// What is running.
    pub(crate) phase: Phase,
    /// The status line.
    pub(crate) note: &'a str,
    /// The listing.
    pub(crate) rows: &'a [Row],
    /// The selected row.
    pub(crate) selected: Option<usize>,
    /// The report panel text.
    pub(crate) panel: &'a str,
}

/// The listing line for a row, with its ID.
pub(crate) fn row_line(row: &Row) -> String {
    format!(
        "{:<9}{}   (ID {})",
        row.kind.label(),
        clean(&row.title, LABEL_LIMIT),
        row.id
    )
}

/// Choose the input independently of the current listing and selection.
fn source_picker(ui: &mut egui::Ui, model: &Model<'_>) -> Option<Action> {
    let mut action = None;
    let idle = model.phase == Phase::Idle;
    ui.horizontal(|ui| {
        if ui
            .add_enabled(idle, egui::Button::new("Choose export\u{2026}"))
            .clicked()
        {
            action = Some(Action::Choose);
        }
        if ui
            .add_enabled(idle, egui::Button::new("Try demo"))
            .clicked()
        {
            action = Some(Action::Demo);
        }
        match model.source {
            Some(Source::Demo) => {
                ui.strong("Synthetic demo");
            }
            Some(Source::Export(folder)) => {
                let path = clean(&folder.display().to_string(), LABEL_LIMIT);
                ui.add(egui::Label::new(path).truncate());
            }
            None => {}
        }
    });
    action
}

/// Draw the screen and return what was clicked, if anything. `search` is the
/// text of the search box.
pub(crate) fn show(ui: &mut egui::Ui, model: &Model<'_>, search: &mut String) -> Option<Action> {
    let idle = model.phase == Phase::Idle;
    let loaded = idle && model.source.is_some();
    ui.heading("Test Deck");
    ui.add_space(8.0);
    ui.label(HEADER);
    ui.add_space(8.0);
    let mut action = source_picker(ui, model);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(loaded, egui::Button::new("Tracks"))
            .clicked()
        {
            action = Some(Action::Tracks);
        }
        if ui
            .add_enabled(loaded, egui::Button::new("Playlists"))
            .clicked()
        {
            action = Some(Action::Playlists);
        }
        let field = ui.add_enabled(
            loaded,
            egui::TextEdit::singleline(search)
                .char_limit(QUERY_LIMIT)
                .desired_width(160.0),
        );
        let entered = field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
        if ui
            .add_enabled(loaded, egui::Button::new("Find track titles"))
            .clicked()
            || entered
        {
            action = Some(Action::Find);
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let can_open = loaded && model.selected.is_some();
            if ui
                .add_enabled(can_open, egui::Button::new("Open / test load"))
                .clicked()
            {
                action = Some(Action::Open);
            }
        });
    });
    ui.add_space(4.0);
    // Rows are all one height, so only the visible ones are laid out.
    let height = ui.spacing().interact_size.y;
    egui::ScrollArea::vertical()
        .id_salt("test_deck_rows")
        .max_height((ui.available_height() - 150.0).max(80.0))
        .auto_shrink(false)
        .show_rows(ui, height, model.rows.len(), |ui, range| {
            let visible = model
                .rows
                .iter()
                .enumerate()
                .skip(range.start)
                .take(range.len());
            for (index, row) in visible {
                let line = RichText::new(row_line(row)).monospace();
                let response = ui.add_enabled_ui(idle, |ui| {
                    ui.selectable_label(model.selected == Some(index), line)
                });
                let response = response.inner;
                if response.double_clicked() {
                    action = Some(Action::OpenRow(index));
                } else if response.clicked() {
                    action = Some(Action::Select(index));
                }
            }
        });
    ui.add_space(4.0);
    ui.label(model.note);
    ui.add_space(4.0);
    egui::ScrollArea::vertical()
        .id_salt("test_deck_report")
        .show(ui, |ui| {
            ui.label(model.panel);
        });
    action
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use crate::test_deck::Kind;

    #[test]
    fn row_lines_show_kind_title_and_id_cleaned() {
        let row = Row {
            id: 42,
            kind: Kind::Playlist,
            title: "Set\u{202e}one".to_owned(),
        };
        assert_eq!(row_line(&row), "Playlist Set one   (ID 42)");
    }
}
