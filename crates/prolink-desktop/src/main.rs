// SPDX-License-Identifier: GPL-3.0-only

//! Prolink Desktop: the native application for the Pro DJ Link tools.

mod app;
mod check;
mod listen;
mod share;
mod test_deck;
mod text;
mod views;
mod worker;

use std::path::PathBuf;

use clap::Parser;

use crate::app::{App, Role, title};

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

fn main() -> eframe::Result {
    let args = Args::parse();
    let smoke_exit = args.smoke_exit;
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([760.0, 520.0])
            .with_min_inner_size([520.0, 360.0]),
        ..Default::default()
    };
    eframe::run_native(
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
    )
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
    fn role_flag_parses_both_roles() {
        let share = Args::try_parse_from(["prolink-desktop", "--role", "share"]).unwrap();
        assert_eq!(share.role, Some(Role::Share));
        let deck = Args::try_parse_from(["prolink-desktop", "--role", "test-deck"]).unwrap();
        assert_eq!(deck.role, Some(Role::TestDeck));
    }
}
