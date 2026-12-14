// SPDX-License-Identifier: GPL-3.0-only

//! Prolink Desktop: the native application for the Pro DJ Link tools.

// A release build on Windows is a GUI program: no console window opens with
// it. Debug builds keep the console for development output.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod check;
mod listen;
mod share;
mod test_deck;
mod text;
mod views;
mod worker;

use std::path::PathBuf;
use std::process::ExitCode;

use clap::Parser;

use crate::app::{App, Role, title};
use crate::text::{LABEL_LIMIT, clean};

/// Set (to anything) to skip the window-failure dialog, for unattended runs.
const NO_DIALOG: &str = "PROLINK_DESKTOP_NO_DIALOG";

/// The title of the dialog shown when the window cannot open.
const FAILURE_TITLE: &str = "Prolink Desktop cannot open its window";

/// Command line of the desktop application.
#[derive(Debug, Parser)]
#[command(name = "prolink-desktop", version, about)]
struct Args {
    /// Open this role without showing the startup chooser.
    #[arg(long, value_enum)]
    role: Option<Role>,
    /// Source checkout only: the directory holding the built `prolink` helper.
    #[arg(long, value_name = "DIR")]
    helper_dir: Option<PathBuf>,
    /// Packaging smoke test: close the window after the first rendered frame
    /// and exit 0. A window that cannot open exits non-zero.
    #[arg(long, hide = true)]
    smoke_exit: bool,
}

/// Wraps the application for `--smoke-exit`: the window closes once a frame
/// has been drawn and presented.
struct SmokeExit {
    inner: App,
    frames: u8,
}

impl eframe::App for SmokeExit {
    fn ui(&mut self, ui: &mut eframe::egui::Ui, frame: &mut eframe::Frame) {
        eframe::App::ui(&mut self.inner, ui, frame);
        // The first frame is only presented after this call returns, so the
        // close is requested from the second one.
        self.frames = self.frames.saturating_add(1);
        if self.frames >= 2 {
            ui.ctx()
                .send_viewport_cmd(eframe::egui::ViewportCommand::Close);
        } else {
            ui.ctx().request_repaint();
        }
    }
}

/// What the window-failure dialog says. A missing OpenGL 2.0 (a PC or VM
/// without a GPU driver offers only Microsoft's OpenGL 1.1) is named as such.
fn failure_text(detail: &str) -> String {
    let cause = if detail.to_ascii_lowercase().contains("opengl") {
        "This computer's graphics driver does not provide OpenGL 2.0 or newer, \
         which Prolink Desktop needs"
    } else {
        "The window could not be created"
    };
    format!(
        "{cause} (details: {detail}). Update the graphics driver, or use the \
         Prolink Desktop (Tk) app on this computer."
    )
}

/// Tell the user why there is no window: a GUI program has no console to
/// print to. Skipped for `--smoke-exit` and with [`NO_DIALOG`] set, so an
/// unattended run never hangs on a modal dialog.
fn report_failure(detail: &str, smoke_exit: bool) {
    eprintln!("prolink-desktop: cannot open the window: {detail}");
    if smoke_exit || std::env::var_os(NO_DIALOG).is_some() {
        return;
    }
    rfd::MessageDialog::new()
        .set_level(rfd::MessageLevel::Error)
        .set_title(FAILURE_TITLE)
        .set_description(failure_text(detail))
        .set_buttons(rfd::MessageButtons::Ok)
        .show();
}

fn main() -> ExitCode {
    let args = Args::parse();
    let smoke_exit = args.smoke_exit;
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([760.0, 520.0])
            .with_min_inner_size([520.0, 360.0]),
        ..Default::default()
    };
    let opened = eframe::run_native(
        &title(),
        options,
        Box::new(move |cc| {
            let app = App::new(cc.egui_ctx.clone(), args.role, args.helper_dir);
            if smoke_exit {
                Ok(Box::new(SmokeExit {
                    inner: app,
                    frames: 0,
                }))
            } else {
                Ok(Box::new(app))
            }
        }),
    );
    match opened {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            report_failure(&clean(&error.to_string(), LABEL_LIMIT), smoke_exit);
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn version_flag_prints_the_workspace_version() {
        let command = Args::command();
        assert_eq!(command.get_version(), Some(env!("CARGO_PKG_VERSION")));
        assert_eq!(command.get_name(), "prolink-desktop");
        assert_eq!(app::VERSION, env!("CARGO_PKG_VERSION"));
    }

    #[test]
    fn role_flag_parses_all_roles() {
        let share = Args::try_parse_from(["prolink-desktop", "--role", "share"]).unwrap();
        assert_eq!(share.role, Some(Role::Share));
        let deck = Args::try_parse_from(["prolink-desktop", "--role", "test-deck"]).unwrap();
        assert_eq!(deck.role, Some(Role::TestDeck));
        let cdj = Args::try_parse_from(["prolink-desktop", "--role", "virtual-cdj"]).unwrap();
        assert_eq!(cdj.role, Some(Role::VirtualCdj));
    }

    #[test]
    fn the_failure_dialog_names_a_missing_opengl() {
        let text = failure_text("egui_glow requires opengl 2.0+.");
        assert!(
            text.starts_with("This computer's graphics driver does not provide OpenGL 2.0"),
            "{text}"
        );
        assert!(
            text.contains("(details: egui_glow requires opengl 2.0+.)"),
            "{text}"
        );
        assert!(text.ends_with("use the Prolink Desktop (Tk) app on this computer."));
        let other = failure_text("no display");
        assert!(
            other.starts_with("The window could not be created"),
            "{other}"
        );
    }
}
