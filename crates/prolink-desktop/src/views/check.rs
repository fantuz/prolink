// SPDX-License-Identifier: GPL-3.0-only

//! The Check USB export screen: folder, options, findings and Save JSON.
//! Pure drawing: it reads a [`Model`] and says what was clicked.

use std::path::Path;

use eframe::egui::{self, Color32, RichText};
use prolink_cli::doctor::{Finding, Format, Report, Severity};

use crate::text::{LABEL_LIMIT, clean};

/// The header line, as in the Tk application.
pub(crate) const HEADER: &str = "Inspect an export without editing it or contacting decks.";

/// What the check is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Nothing running.
    #[default]
    Idle,
    /// A folder or save dialog is open.
    Dialog,
    /// The check runs.
    Checking,
}

/// What the user asked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Action {
    /// Open the folder picker.
    Choose,
    /// Set "Also check analysis file structure".
    Analysis(bool),
    /// Run the check.
    Check,
    /// Open the save dialog.
    Save,
}

/// Everything the screen shows.
#[derive(Debug)]
pub(crate) struct Model<'a> {
    /// The chosen export folder.
    pub(crate) root: Option<&'a Path>,
    /// Whether to also validate analysis files.
    pub(crate) analysis: bool,
    /// What is running.
    pub(crate) phase: Phase,
    /// Whether the folder is being shared, so it cannot change or be checked.
    pub(crate) folder_locked: bool,
    /// The status line.
    pub(crate) note: &'a str,
    /// The last report, if any.
    pub(crate) report: Option<&'a Report>,
}

/// The label for a format.
const fn format_name(format: Format) -> &'static str {
    match format {
        Format::None => "none",
        Format::Classic => "classic",
        Format::OneLibrary => "one_library",
        Format::Both => "both",
    }
}

/// The one-line outcome: format and counts.
pub(crate) fn summary(report: &Report) -> String {
    let counts = report.counts();
    format!(
        "{}: {} error(s), {} warning(s).",
        format_name(report.format()),
        counts.errors,
        counts.warnings
    )
}

/// One finding as a line: severity, message and the export path, cleaned.
pub(crate) fn finding_line(finding: &Finding) -> String {
    let severity = match finding.severity {
        Severity::Error => "ERROR",
        Severity::Warning => "WARNING",
        Severity::Info => "INFO",
    };
    let path = finding
        .relative_path
        .as_deref()
        .map(|path| clean(path, LABEL_LIMIT))
        .unwrap_or_default();
    format!("{severity}: {} {path}", clean(finding.message, LABEL_LIMIT))
        .trim_end()
        .to_owned()
}

/// Everything below the summary: findings, then the notes the Tk screen adds.
pub(crate) fn lines(report: &Report) -> Vec<(Severity, String)> {
    let mut lines: Vec<(Severity, String)> = report
        .findings()
        .iter()
        .map(|finding| (finding.severity, finding_line(finding)))
        .collect();
    let omitted = report.counts().omitted_findings;
    if omitted != 0 {
        lines.push((
            Severity::Info,
            format!("{omitted} additional findings omitted."),
        ));
    }
    if report.analysis_budget_exhausted() {
        lines.push((
            Severity::Warning,
            "Analysis budget exhausted. Some files were not inspected.".to_owned(),
        ));
    }
    if report.one_library_detected() && !report.one_library_inspected() {
        lines.push((
            Severity::Info,
            "OneLibrary detected by filename only; it was not inspected.".to_owned(),
        ));
    }
    if !report.classic_inspected() {
        lines.push((
            Severity::Error,
            "Classic Device Library was not inspected.".to_owned(),
        ));
    }
    lines
}

/// Draw the screen and return what was clicked, if anything.
pub(crate) fn show(ui: &mut egui::Ui, model: &Model<'_>) -> Option<Action> {
    let mut action = None;
    let idle = model.phase == Phase::Idle;
    ui.heading("Check USB export");
    ui.add_space(8.0);
    ui.label(HEADER);
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let shown = model.root.map_or_else(String::new, |root| {
            clean(&root.display().to_string(), LABEL_LIMIT)
        });
        ui.add(egui::Label::new(shown).truncate());
        if ui
            .add_enabled(
                idle && !model.folder_locked,
                egui::Button::new("Choose folder\u{2026}"),
            )
            .clicked()
        {
            action = Some(Action::Choose);
        }
    });
    let mut analysis = model.analysis;
    if ui
        .add_enabled(
            idle && !model.folder_locked,
            egui::Checkbox::new(&mut analysis, "Also check analysis file structure"),
        )
        .changed()
    {
        action = Some(Action::Analysis(analysis));
    }
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        if ui
            .add_enabled(
                idle && !model.folder_locked && model.root.is_some(),
                egui::Button::new("Check export"),
            )
            .clicked()
        {
            action = Some(Action::Check);
        }
        if ui
            .add_enabled(
                idle && model.report.is_some(),
                egui::Button::new("Save JSON\u{2026}"),
            )
            .clicked()
        {
            action = Some(Action::Save);
        }
    });
    if !model.note.is_empty() {
        ui.add_space(4.0);
        ui.label(model.note);
    }
    if let Some(report) = model.report {
        ui.add_space(8.0);
        egui::ScrollArea::vertical().show(ui, |ui| {
            let all = lines(report);
            if all.is_empty() {
                ui.label("No findings in the checks performed.");
            }
            for (severity, line) in all {
                let colour = match severity {
                    Severity::Error => Color32::from_rgb(0xe7, 0x4c, 0x3c),
                    Severity::Warning => Color32::from_rgb(0xe6, 0x7e, 0x22),
                    Severity::Info => ui.visuals().text_color(),
                };
                ui.label(RichText::new(line).color(colour));
            }
        });
    }
    action
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;

    #[test]
    fn finding_lines_clean_export_paths() {
        let finding = Finding {
            severity: Severity::Error,
            code: "audio_missing",
            message: "The audio file was not found.",
            track_id: Some(1),
            playlist_id: None,
            position: None,
            relative_path: Some(format!("Contents/a\u{202e}b\u{7}{}", "x".repeat(900))),
        };
        let line = finding_line(&finding);
        assert!(line.starts_with("ERROR: The audio file was not found. Contents/a b"));
        assert!(!line.contains('\u{202e}'));
        assert!(line.chars().count() < 600, "path is capped");
    }

    #[test]
    fn an_empty_folder_summarises_as_none_with_a_blocking_note() {
        let root = std::env::temp_dir().join(format!("prolink-check-view-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let report = prolink_cli::doctor::check(&root, false);
        std::fs::remove_dir_all(&root).unwrap();
        assert!(
            summary(&report).starts_with("none: 1 error(s)"),
            "{}",
            summary(&report)
        );
        assert!(
            lines(&report)
                .iter()
                .any(|(_, line)| line == "Classic Device Library was not inspected.")
        );
    }
}
