// Copyright (C) 2026 the prolink authors.
//
// This program is free software: you can redistribute it and/or modify it under
// the terms of the GNU General Public License as published by the Free Software
// Foundation, version 3.
//
// SPDX-License-Identifier: GPL-3.0-only

//! File-only CLI, built without the live LINK dependencies.

use clap::{Parser, Subcommand};
use std::path::PathBuf;
use std::process::ExitCode;

#[derive(Debug, Parser)]
#[command(
    name = "prolink-offline",
    version,
    about = "Inspect local PRO DJ LINK files offline"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// Inspect a local USB export without modifying it.
    Doctor(prolink_cli::doctor::Args),

    /// List tracks or playlists in a local rekordbox export.pdb.
    Tracks {
        file: PathBuf,
        #[arg(long)]
        playlists: bool,
        #[arg(long)]
        search: Option<String>,
    },
    /// Summarise PRO DJ LINK traffic in an existing local pcap or pcapng file.
    Pcap { file: PathBuf },
    /// Print the phrase structure (PSSI) of an ANLZ*.EXT analysis file.
    Phrases {
        file: PathBuf,
        #[arg(long)]
        json: bool,
    },
}

mod offline;

use offline::{list_tracks, print_phrases, summarise_capture};

fn main() -> ExitCode {
    let result = match Cli::parse().command {
        Command::Doctor(args) => prolink_cli::doctor::run(&args),
        Command::Tracks {
            file,
            playlists,
            search,
        } => list_tracks(&file, playlists, search.as_deref()),
        Command::Pcap { file } => summarise_capture(&file),
        Command::Phrases { file, json } => print_phrases(&file, json),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
