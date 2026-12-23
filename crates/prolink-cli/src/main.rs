// Copyright (C) 2026 the prolink authors.
//
// This program is free software: you can redistribute it and/or modify it under
// the terms of the GNU General Public License as published by the Free Software
// Foundation, version 3.
//
// SPDX-License-Identifier: GPL-3.0-only

//! Command line tools for the Pioneer Pro DJ Link protocol.
//!
//! Discovery listens only. Reading files sends unicast requests without claiming a
//! player number. Browsing, sharing, and explicit announcements join the LINK network.
//! The experimental Virtual CDJ sends only to rekordbox on this computer.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

use std::io::{IsTerminal, Write as _};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use clap::{Parser, Subcommand};
use prolink::adapters::{self, Policy};
use prolink::consume::{DbClient, NfsClient};
use prolink::local_cdj;
use prolink::serve::{Medium, ServedSlot, ShutdownOutcome, VirtualPlayer, VirtualPlayerConfig};
use prolink::virtual_cdj::{Numbering, VirtualCdjConfig};
use prolink::{
    BeatInBar, BrowsableDeviceNumber, DeviceName, DeviceNumber, Discovery, Interface, Monitor,
    PeerSlot, PlayerState, Slot, VirtualCdj, discovery::SCAN_DURATION,
};
use tokio::sync::broadcast;
use tracing_subscriber::EnvFilter;

mod offline;
mod osc;

use offline::{BoxedError, list_tracks, print_phrases, summarise_capture, truncate};
use prolink_cli::share_lines;

/// Browse and serve Pioneer Pro DJ Link media.
#[derive(Debug, Parser)]
#[command(name = "prolink", version, about, long_about = None)]
struct Cli {
    /// The interface facing the CDJs.
    #[cfg_attr(
        windows,
        arg(
            help = "Required for wired Windows LINK commands. Copy an eligible Ethernet adapter name from interfaces"
        )
    )]
    #[arg(long, short, global = true)]
    interface: Option<String>,

    /// More detail. Repeat for more still.
    #[arg(long, short, global = true, action = clap::ArgAction::Count)]
    verbose: u8,

    #[command(subcommand)]
    command: Command,
}

#[derive(Debug, Subcommand)]
enum Command {
    /// List the network interfaces that could carry Pro DJ Link traffic.
    Interfaces {
        /// Print a versioned JSON list instead of a terminal table.
        #[arg(long)]
        json: bool,
    },

    /// Watch the network and list the players on it. Transmits nothing.
    Devices {
        /// Keep watching and report changes as they happen.
        #[arg(long, short)]
        watch: bool,

        /// Print a versioned JSON snapshot, or JSON Lines with --watch.
        #[arg(long)]
        json: bool,

        /// Stop a JSON watch when the supervising input pipe closes.
        #[arg(long, requires_all = ["watch", "json"])]
        stop_on_stdin_eof: bool,

        /// How long to listen for before reporting, in seconds.
        #[arg(long, default_value_t = SCAN_DURATION.as_secs_f32())]
        seconds: f32,
    },

    /// Watch player tempo, beat and bar phase.
    ///
    /// Passive listening receives broadcast beats on UDP 50001. The loaded
    /// track, play state and tempo master require an announcement. Windows
    /// supports passive listening only on a selected wired adapter.
    Status {
        /// Keep watching and repaint the table as it changes.
        #[arg(long, short)]
        watch: bool,

        /// How long to listen before reporting, in seconds (default 4.5).
        #[arg(long, value_parser = status_duration)]
        seconds: Option<Duration>,

        /// Announce as a virtual CDJ, so players unicast their status to us.
        ///
        /// **This transmits.** It takes a device number outside the 1–6 player
        /// range, so it cannot collide with hardware, and it does not emit
        /// status of its own — announcing is all it takes to be told.
        #[cfg(not(windows))]
        #[arg(long)]
        announce: bool,
    },

    /// Forward beats, tempo, play state and tempo master as OSC over UDP.
    ///
    /// For lighting desks, VJ software and show control (TouchDesigner,
    /// Resolume, QLab, Max). Passive by default: beats and tempo only. Add
    /// `--announce` for play state, master and sync, which players publish
    /// only to announced peers. See `docs/OSC.md` for the address map.
    #[cfg_attr(windows, command(hide = true))]
    Osc {
        /// Where to send, e.g. 127.0.0.1:9000.
        #[arg(long, default_value = "127.0.0.1:9000")]
        target: std::net::SocketAddr,

        /// Announce as a virtual CDJ outside the player range (transmits).
        #[arg(long)]
        announce: bool,
    },

    /// Announce as a virtual CDJ, so peers will unicast their status to us.
    ///
    /// **This transmits.** Without `--claim` it takes a device number outside
    /// the 1–6 player range and cannot collide with hardware; with it, it
    /// contends for a real player slot.
    #[cfg_attr(windows, command(hide = true))]
    Announce {
        /// Claim a browsable number in 1–4. Required to be browsed by a peer,
        /// and the only mode that can disturb a live rig.
        #[arg(long)]
        claim: bool,

        /// The number to try first when claiming.
        #[arg(long, value_parser = browsable_number)]
        number: Option<BrowsableDeviceNumber>,

        /// The name to announce. `CDJ-2000nexus` is what real hardware sends.
        #[arg(long, default_value = DeviceName::CDJ_2000_NEXUS)]
        name: String,

        /// Keep-alive byte 0x35. `0x64` is required to coexist with CDJ-3000s
        /// set to player 5 or 6.
        #[arg(long, default_value_t = 0x00, value_parser = maybe_hex)]
        generation: u8,
    },

    /// List what media the players have in their slots, and what is on it.
    ///
    /// **This transmits.** Slot occupancy is published only in status packets,
    /// which a player unicasts to peers that have announced themselves, and the
    /// volume name and the track and playlist counts have to be asked for with
    /// a media query. So this announces as a virtual CDJ and then asks.
    #[cfg_attr(windows, command(hide = true))]
    Media {
        /// How long to wait for the answers, in seconds.
        ///
        /// A deck answers in about a millisecond, so this is a bound on a lost
        /// datagram rather than on a slow player.
        #[arg(long, default_value_t = 0.5)]
        seconds: f32,

        /// Claim a browsable number in 1–4 rather than announcing outside the
        /// player range.
        ///
        /// **Untested either way.** Every captured media query came from a real
        /// player number, so whether a deck answers one from device 7 is not
        /// something the corpus settles. This is the fallback if it does not.
        #[arg(long)]
        claim: bool,

        /// The number to try first when claiming.
        #[arg(long, value_parser = browsable_number)]
        number: Option<BrowsableDeviceNumber>,
    },

    /// Ask a player what ONC RPC services it runs. Passive.
    #[cfg_attr(windows, command(hide = true))]
    Rpcinfo {
        /// The player's address, from `prolink devices`.
        address: Ipv4Addr,
    },

    /// Copy a player's classic export.pdb over NFS without claiming a player number.
    PullDb {
        /// The player's address.
        address: Ipv4Addr,

        /// Which of its slots to read.
        #[arg(long, default_value = "usb", value_parser = slot)]
        slot: Slot,

        /// New output file (default: export.pdb in the current directory). Never overwrites.
        #[arg(long, short)]
        output: Option<PathBuf>,
    },

    /// Browse a player's library the way its LINK button does.
    ///
    /// **This transmits.** dbserver needs a device number in 1–4, so this
    /// announces as a virtual CDJ first and contends for one. Use a dedicated wired DJ network.
    Browse {
        /// The player's address.
        address: Ipv4Addr,

        /// Which of its slots to browse.
        #[arg(long, default_value = "usb", value_parser = slot)]
        slot: Slot,

        /// List every track instead of the root menu.
        #[arg(long)]
        tracks: bool,

        /// Search as the deck does, one request per keystroke.
        #[arg(long)]
        search: Option<String>,

        /// Show one track's metadata and the path a load would read.
        #[arg(long)]
        track: Option<u32>,

        /// The device number to try first.
        #[arg(long, value_parser = browsable_number)]
        number: Option<BrowsableDeviceNumber>,

        /// LINK generation: 0x00 for legacy, 0x64 for CDJ-3000 setups.
        #[arg(long, default_value_t = 0x00, value_parser = maybe_hex)]
        generation: u8,
    },

    /// Experimental XDJ-RX3 computer source on a dedicated USB Ethernet adapter.
    ///
    /// Requires --interface and a classic export. Recordbox provides the
    /// separate MIDI activation. Never use this on a shared network.
    LinkExport {
        /// Root of the disposable classic export with PIONEER/rekordbox/export.pdb.
        #[arg(long)]
        usb: PathBuf,

        /// Stop when the supervising process closes its input pipe.
        #[arg(long)]
        stop_on_stdin_eof: bool,
    },

    /// Serve local media to real CDJs, as a virtual player: a rekordbox
    /// medium, or a directory of plain music files, browsed by its folders.
    ///
    /// **This transmits.** Real decks need UDP 111 and TCP 12523 available to
    /// the helper. Use a dedicated wired DJ network; do not elevate Recordbox
    /// or alter host-wide port policy to get around a bind failure.
    Serve(ServeArgs),

    /// Test a classic USB export or an in-memory demo with a local simulated deck.
    TestDeck(prolink_cli::test_deck::Args),

    /// Simulate idle player 2 for rekordbox on this computer (experimental).
    ///
    /// Sends only to 127.0.0.1. Open rekordbox in EXPORT mode first. LINK can
    /// expose your collection on all network interfaces. Use an isolated network
    /// and disconnect LINK manually in rekordbox when finished.
    VirtualCdj {
        /// Stop after 5 to 120 seconds. Press Ctrl+C to stop sooner.
        #[arg(long, default_value_t = 45, value_parser = clap::value_parser!(u16).range(5..=120))]
        seconds: u16,

        /// Count the top-level categories once after LINK. No playlists or tracks are opened.
        #[arg(long)]
        root_count: bool,

        /// Emit JSON Lines for the desktop and stop when its input pipe closes.
        #[arg(long, hide = true)]
        stop_on_stdin_eof: bool,
    },

    /// Inspect a local USB export without modifying it.
    Doctor(prolink_cli::doctor::Args),

    /// Read a rekordbox `export.pdb` and list what is on it.
    Tracks {
        /// The database, usually `PIONEER/rekordbox/export.pdb` on the medium.
        file: PathBuf,

        /// Show the playlist tree instead of the tracks.
        #[arg(long)]
        playlists: bool,

        /// Only tracks matching this term, in title, artist or album.
        #[arg(long)]
        search: Option<String>,
    },

    /// Summarise the Pro DJ Link traffic in a pcap or pcapng capture.
    Pcap {
        /// The capture file.
        file: PathBuf,
    },

    /// Print the phrase structure (PSSI: intro, up, chorus, ...) of an
    /// ANLZ*.EXT analysis file.
    Phrases {
        /// The analysis file, usually PIONEER/USBANLZ/.../ANLZ0000.EXT.
        file: PathBuf,

        /// Print a versioned JSON document instead of a table.
        #[arg(long)]
        json: bool,
    },
}

#[derive(Debug, clap::Args)]
struct ServeArgs {
    /// The medium to present in the USB slot.
    #[arg(long, required_unless_present = "sd")]
    usb: Option<PathBuf>,

    /// The medium to present in the SD slot. A second USB stick shown as an
    /// SD card is exactly what a CDJ expects to see.
    #[arg(long)]
    sd: Option<PathBuf>,

    /// The device number to try first. Must be 1–4 to be browsable.
    #[arg(long, value_parser = browsable_number)]
    number: Option<BrowsableDeviceNumber>,

    /// The name to announce.
    #[arg(long, default_value = DeviceName::CDJ_2000_NEXUS)]
    name: String,

    /// Keep-alive byte 0x35. `0x64` is required to coexist with CDJ-3000s.
    #[arg(long, default_value_t = 0x00, value_parser = maybe_hex)]
    generation: u8,

    /// Put the portmapper somewhere else. Useful only for experiments: at
    /// anything but 111 no real player will ever find us.
    #[arg(long, default_value_t = 111)]
    portmap_port: u16,

    /// Optional NEW path in a caller-owned private directory. Creating a
    /// regular file there requests graceful eject, like Ctrl-C.
    #[arg(long, value_name = "NEW_FILE")]
    stop_file: Option<PathBuf>,

    /// Eject on closed standard input. Use only with a supervising process and a pipe.
    #[arg(long)]
    stop_on_stdin_eof: bool,
}

fn browsable_number(text: &str) -> Result<BrowsableDeviceNumber, String> {
    let raw: u8 = text
        .parse()
        .map_err(|_| format!("{text} is not a number"))?;
    BrowsableDeviceNumber::new(raw).ok_or_else(|| {
        format!(
            "{raw} is not browsable: a peer only ever browses devices 1-{}, and outside that \
             range it accepts the announcement and then silently never asks",
            DeviceNumber::MAX_BROWSABLE
        )
    })
}

fn slot(text: &str) -> Result<Slot, String> {
    Slot::parse(text).ok_or_else(|| format!("{text} is not a slot; try usb, sd, cd or rekordbox"))
}

fn status_duration(text: &str) -> Result<Duration, &'static str> {
    const INVALID: &str = "expected a positive, finite number of seconds within the timer range";
    let seconds = text.parse::<f64>().map_err(|_| INVALID)?;
    let duration = Duration::try_from_secs_f64(seconds).map_err(|_| INVALID)?;
    if duration.is_zero() || std::time::Instant::now().checked_add(duration).is_none() {
        return Err(INVALID);
    }
    Ok(duration)
}

fn maybe_hex(text: &str) -> Result<u8, String> {
    let parsed = match text.strip_prefix("0x") {
        Some(hex) => u8::from_str_radix(hex, 16),
        None => text.parse(),
    };
    parsed.map_err(|_| format!("{text} is not a byte"))
}

#[tokio::main]
async fn main() -> ExitCode {
    let cli = Cli::parse();
    let machine_output = matches!(
        &cli.command,
        Command::Interfaces { json: true }
            | Command::LinkExport { .. }
            | Command::Devices { json: true, .. }
            | Command::TestDeck(_)
            | Command::Serve(ServeArgs {
                stop_on_stdin_eof: true,
                ..
            })
    );
    // The database client's trace events include decoded menu labels. Virtual
    // CDJ only reports a count, even with -vvv or RUST_LOG=trace.
    if !matches!(&cli.command, Command::VirtualCdj { .. }) {
        init_tracing(cli.verbose, machine_output);
    }

    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            let mut source = std::error::Error::source(&*error);
            while let Some(inner) = source {
                eprintln!("  caused by: {inner}");
                source = inner.source();
            }
            ExitCode::FAILURE
        }
    }
}

fn init_tracing(verbosity: u8, machine_output: bool) {
    let default = match verbosity {
        0 => "warn",
        1 => "info",
        2 => "debug",
        _ => "trace",
    };
    let filter = EnvFilter::try_from_default_env()
        .unwrap_or_else(|_| EnvFilter::new(format!("prolink={default},prolink_cli={default}")));
    let subscriber = tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_target(false);
    if machine_output {
        subscriber.with_writer(std::io::stderr).init();
    } else {
        subscriber.init();
    }
}

async fn run(cli: Cli) -> Result<(), BoxedError> {
    if cli.interface.is_some() && matches!(&cli.command, Command::TestDeck(_)) {
        return Err("test-deck uses 127.0.0.1 only. Omit --interface.".into());
    }
    #[cfg(windows)]
    if !matches!(
        &cli.command,
        Command::Interfaces { .. }
            | Command::LinkExport { .. }
            | Command::Devices { .. }
            | Command::Status { .. }
            | Command::Serve(_)
            | Command::TestDeck(_)
            | Command::VirtualCdj { .. }
            | Command::PullDb { .. }
            | Command::Browse { .. }
            | Command::Doctor(_)
            | Command::Tracks { .. }
            | Command::Pcap { .. }
            | Command::Phrases { .. }
    ) {
        return Err(
            "Windows LINK supports devices, passive status, serve, link-export, pull-db and browse on a selected Ethernet adapter. Use interfaces to list adapters or test-deck for a local check."
                .into(),
        );
    }
    run_commands(cli).await
}

#[expect(
    clippy::too_many_lines,
    reason = "one match arm per subcommand; splitting it would only move the dispatch table"
)]
async fn run_commands(cli: Cli) -> Result<(), BoxedError> {
    match cli.command {
        Command::Interfaces { json } => list_interfaces(json),
        Command::Devices {
            watch,
            seconds,
            json,
            stop_on_stdin_eof,
        } => {
            let interface = choose_interface(cli.interface.as_deref())?;
            devices(interface, watch, seconds, json, stop_on_stdin_eof).await
        }
        Command::Status {
            watch,
            seconds,
            #[cfg(not(windows))]
            announce,
        } => {
            #[cfg(windows)]
            let announce = false;
            let interface = choose_interface(cli.interface.as_deref())?;
            watch_status(interface, watch, seconds.unwrap_or(SCAN_DURATION), announce).await
        }
        Command::Osc { target, announce } => {
            let interface = choose_interface(cli.interface.as_deref())?;
            let (monitor, announcing) = open_monitor(interface, announce).await?;
            let _held = &announcing;
            osc::bridge(&monitor, target).await
        }
        Command::Announce {
            claim,
            number,
            name,
            generation,
        } => {
            let interface = choose_interface(cli.interface.as_deref())?;
            announce(interface, claim, number, &name, generation).await
        }
        Command::Media {
            seconds,
            claim,
            number,
        } => {
            let interface = choose_interface(cli.interface.as_deref())?;
            list_media(interface, Duration::from_secs_f32(seconds), claim, number).await
        }
        Command::Rpcinfo { address } => {
            let interface = choose_interface(cli.interface.as_deref()).ok();
            rpcinfo(address, interface.as_ref()).await
        }
        Command::PullDb {
            address,
            slot,
            output,
        } => {
            validate_pull_slot(slot)?;
            #[cfg(windows)]
            let interface = {
                let interface = choose_interface(cli.interface.as_deref())?;
                validate_wired_peer(&interface, address)?;
                Some(interface)
            };
            #[cfg(not(windows))]
            let interface = match cli.interface.as_deref() {
                Some(name) => Some(choose_interface(Some(name))?),
                None => choose_interface(None).ok(),
            };
            pull_db(address, slot, output.as_deref(), interface.as_ref()).await
        }
        Command::Browse {
            address,
            slot,
            tracks,
            search,
            track,
            number,
            generation,
        } => {
            let interface = choose_interface(cli.interface.as_deref())?;
            #[cfg(windows)]
            validate_wired_peer(&interface, address)?;
            browse(
                interface,
                address,
                slot,
                BrowseWhat {
                    tracks,
                    search,
                    track,
                },
                number,
                generation,
            )
            .await
        }
        Command::LinkExport {
            usb,
            stop_on_stdin_eof,
        } => link_export(cli.interface.as_deref(), &usb, stop_on_stdin_eof).await,
        Command::Serve(args) => run_serve(cli.interface.as_deref(), &args).await,
        Command::TestDeck(args) => prolink_cli::test_deck::run(args).await,
        Command::VirtualCdj {
            seconds,
            root_count,
            stop_on_stdin_eof,
        } => {
            if cli.interface.is_some() {
                return Err("virtual-cdj uses 127.0.0.1 only. Omit --interface.".into());
            }
            run_virtual_cdj(seconds, root_count, stop_on_stdin_eof).await
        }
        Command::Doctor(args) => prolink_cli::doctor::run(&args),
        Command::Tracks {
            file,
            playlists,
            search,
        } => list_tracks(&file, playlists, search.as_deref()),
        Command::Pcap { file } => summarise_capture(&file),
        Command::Phrases { file, json } => print_phrases(&file, json),
    }
}

/// Only these two events cross the desktop pipe. Never serialize a database reply.
fn virtual_cdj_event(event: local_cdj::Event) -> serde_json::Value {
    match event {
        local_cdj::Event::Started => serde_json::json!({"schema_version": 1, "event": "started"}),
        local_cdj::Event::Linked { server, categories } => serde_json::json!({
            "schema_version": 1, "event": "linked", "server": server, "categories": categories
        }),
    }
}

async fn run_virtual_cdj(
    seconds: u16,
    root_count: bool,
    supervised: bool,
) -> Result<(), BoxedError> {
    let owner = stdin_owner(supervised)?;
    eprintln!(
        "Experimental Virtual CDJ for up to {seconds}s. Press Ctrl+C to stop.\n\
         rekordbox can share your collection on all network interfaces. Use an isolated network."
    );
    if root_count {
        eprintln!("Enable LINK in rekordbox EXPORT mode to count the top-level categories once.");
    } else {
        eprintln!("Sending idle player packets only. No library requests.");
    }
    let (failed, mut errors) = tokio::sync::mpsc::channel(1);
    let report = |event| {
        let mut out = std::io::stdout().lock();
        let write = if supervised {
            writeln!(out, "{}", virtual_cdj_event(event))
        } else {
            writeln!(out, "{event}")
        };
        if let Err(error) = write.and_then(|()| out.flush()) {
            let _ = failed.try_send(error);
        }
    };
    let result = tokio::select! {
        () = wait_for_owner(owner) => Ok(()),
        Some(error) = errors.recv() => Err(BoxedError::from(error)),
        stop = tokio::signal::ctrl_c() => stop.map_err(BoxedError::from),
        done = local_cdj::run(seconds, root_count, report) => done.map_err(BoxedError::from),
    };
    eprintln!("Virtual CDJ stopped. If you enabled LINK, disconnect it manually in rekordbox.");
    result
}

/// Ask a player's portmapper what it runs. The go/no-go check for the whole
/// file-access path, and entirely passive.
async fn rpcinfo(address: Ipv4Addr, interface: Option<&Interface>) -> Result<(), BoxedError> {
    let mut client = NfsClient::connect(address, interface).await?;
    let ports = client.ports();
    println!("mountd on {}, nfsd on {}", ports.mount, ports.nfs);
    println!();
    println!(
        "{:<10} {:<8} {:<6} {:<6}",
        "PROGRAM", "VERSION", "PROTO", "PORT"
    );
    for mapping in client.dump().await? {
        println!(
            "{:<10} {:<8} {:<6?} {:<6}  {:?}",
            mapping.program.0, mapping.version, mapping.protocol, mapping.port, mapping.program,
        );
    }
    Ok(())
}

#[cfg(any(windows, test))]
fn validate_wired_peer(interface: &Interface, peer: Ipv4Addr) -> Result<(), BoxedError> {
    if !peer.is_link_local()
        || !interface.contains(peer)
        || peer == interface.ip
        || peer == Interface::LINK_LOCAL
        || peer == interface.broadcast()
    {
        return Err("Choose a different player at a unicast 169.254.x.x address on the selected Ethernet adapter".into());
    }
    Ok(())
}

fn validate_pull_slot(slot: Slot) -> Result<(), BoxedError> {
    if matches!(slot, Slot::USB | Slot::SD) {
        Ok(())
    } else {
        Err("pull-db supports the player's usb or sd slot only".into())
    }
}

const MAX_PULLED_DB: u64 = 256 * 1024 * 1024;

/// Copy a classic export without claiming a player number. Decks that require a
/// known host can refuse the mount; never silently announce on their behalf.
async fn pull_db(
    address: Ipv4Addr,
    slot: Slot,
    output: Option<&std::path::Path>,
    interface: Option<&Interface>,
) -> Result<(), BoxedError> {
    let default = PathBuf::from("export.pdb");
    let path = output.unwrap_or(&default);
    if path.symlink_metadata().is_ok() {
        return Err(format!(
            "Output already exists: {}. Choose a new --output path.",
            path.display()
        )
        .into());
    }

    let mut client = NfsClient::connect(address, interface).await?;
    let mounted = client.mount_slot(slot).await?;
    eprintln!("mounted {} on {address}", mounted.export());
    let received = tokio::time::timeout(Duration::from_mins(3), async {
        let file = client
            .open(&mounted, prolink::consume::nfs::EXPORT_PDB)
            .await?;
        if file.size() > MAX_PULLED_DB {
            return Err(format!(
                "The classic export is {} bytes; pull-db is limited to 256 MiB.",
                file.size()
            )
            .into());
        }
        eprintln!("export.pdb is {} bytes", file.size());
        Ok::<_, BoxedError>(client.read_file(&file).await?)
    })
    .await;
    let unmounted = client.unmount(&mounted).await;
    let bytes = received??;
    if let Err(error) = unmounted {
        eprintln!("warning: the deck did not confirm unmount: {error}");
    }
    let library = prolink_rekordbox::Library::parse(&bytes)?;
    let summary = library.summary();
    let mut file = std::fs::File::create_new(path)?;
    file.write_all(&bytes)?;
    let stats = client.stats();
    eprintln!(
        "wrote {} to {} ({} reads, {} retries)",
        bytes.len(),
        path.display(),
        stats.reads,
        stats.retries,
    );
    println!(
        "{} tracks, {} artists, {} albums, {} playlists",
        summary.tracks, summary.artists, summary.albums, summary.playlists
    );
    Ok(())
}

/// What a browse should show.
struct BrowseWhat {
    tracks: bool,
    search: Option<String>,
    track: Option<u32>,
}

/// Browse a player's library. Needs a device number in 1–4, so it announces.
async fn browse(
    interface: Interface,
    address: Ipv4Addr,
    slot: Slot,
    what: BrowseWhat,
    preferred: Option<BrowsableDeviceNumber>,
    generation: u8,
) -> Result<(), BoxedError> {
    let discovery = Discovery::start(interface).await?;
    eprintln!("watching before claiming a device number…");
    tokio::time::sleep(SCAN_DURATION).await;
    #[cfg(windows)]
    {
        let online = discovery.online();
        if !online.iter().any(|peer| {
            peer.ip == address
                && peer.number.is_player()
                && peer.kind != prolink_proto::DeviceKind::MIXER
        }) {
            return Err("That player did not announce on the selected adapter. Run devices and recheck the address. Nothing was announced.".into());
        }
    }

    let cdj = VirtualCdj::observe(
        &discovery,
        VirtualCdjConfig {
            numbering: Numbering::Claim { preferred },
            generation,
            ..VirtualCdjConfig::default()
        },
    )
    .await?;
    let device = cdj
        .browsable_number()
        .ok_or("no browsable device number is free")?;
    eprintln!("announced as device {device}");

    let mut client = DbClient::connect_on(address, device, discovery.interface()).await?;
    eprintln!(
        "connected to device {} on port {}",
        client.server(),
        client.port()
    );

    if let Some(id) = what.track {
        let metadata = client.metadata(slot, id).await?;
        println!("title    {}", metadata.title);
        println!("artist   {}", metadata.artist);
        println!("album    {}", metadata.album);
        println!("genre    {}", metadata.genre);
        println!("key      {}", metadata.key);
        println!("tempo    {:.2}", metadata.tempo());
        println!("duration {}s", metadata.duration().as_secs());
        let info = client.track_info(slot, id).await?;
        println!("path     {}", info.path);
        println!("size     {} bytes", info.size);
        client.close().await?;
        return Ok(());
    }

    let items = if let Some(term) = what.search.as_deref() {
        client
            .search(slot, term, prolink_proto::dbserver::SortOrder::DEFAULT)
            .await?
    } else if what.tracks {
        client
            .tracks(slot, prolink_proto::dbserver::SortOrder::DEFAULT)
            .await?
    } else {
        client.root_menu(slot).await?
    };

    for item in &items {
        let second = if item.label2.is_empty() {
            String::new()
        } else {
            format!("  —  {}", item.label2)
        };
        println!("{:>10}  {}{second}", item.id, item.label1);
    }
    eprintln!("{} items", items.len());
    let _ = client.close().await;
    Ok(())
}

async fn run_serve(interface: Option<&str>, args: &ServeArgs) -> Result<(), BoxedError> {
    serve(
        interface,
        args.usb.as_deref(),
        args.sd.as_deref(),
        args.number,
        &args.name,
        args.generation,
        ServeOptions {
            portmap_port: args.portmap_port,
            stop_file: args.stop_file.as_deref(),
            stop_on_stdin_eof: args.stop_on_stdin_eof,
        },
    )
    .await
}

async fn link_export(
    interface: Option<&str>,
    usb: &std::path::Path,
    stop_on_stdin_eof: bool,
) -> Result<(), BoxedError> {
    let name = interface
        .filter(|s| !s.trim().is_empty())
        .ok_or("link-export requires --interface with the dedicated RX3 USB adapter name")?;
    let owner = stdin_owner(stop_on_stdin_eof)?;
    let mut source = prolink::serve::link_export::LinkExport::start(name, usb).await?;
    // The MIDI lease starts only after the entire source can answer. This
    // line does not assert that an RX3 has joined, browsed or played audio.
    println!("LINK_EXPORT_READY");
    std::io::stdout().flush()?;
    let result: Result<(), BoxedError> = tokio::select! {
        result = source.run() => result.map_err(Into::into),
        result = tokio::signal::ctrl_c() => result.map_err(Into::into),
        () = wait_for_owner(owner) => Ok(()),
    };
    source.shutdown().await;
    result?;
    println!("LINK_EXPORT_STOPPED");
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn link_export_never_chooses_a_default_adapter() {
    let args = Cli::try_parse_from([
        "prolink",
        "--interface",
        "rx3",
        "link-export",
        "--usb",
        "snapshot",
        "--stop-on-stdin-eof",
    ])
    .unwrap();
    assert_eq!(args.interface.as_deref(), Some("rx3"));
    assert!(
        matches!(
            args.command,
            Command::LinkExport {
                stop_on_stdin_eof: true,
                ..
            }
        ),
        "the supervised command must retain its parent lifetime guard"
    );
    assert!(
        Cli::try_parse_from(["prolink", "link-export"]).is_err(),
        "export required"
    );
    let error = link_export(None, std::path::Path::new("snapshot"), false)
        .await
        .unwrap_err();
    assert!(
        error.to_string().contains("--interface"),
        "fail before opening media or sockets"
    );
}

struct ServeOptions<'a> {
    portmap_port: u16,
    stop_file: Option<&'a std::path::Path>,
    stop_on_stdin_eof: bool,
}

/// Serve local media to real CDJs.
async fn serve(
    interface_name: Option<&str>,
    usb: Option<&std::path::Path>,
    sd: Option<&std::path::Path>,
    number: Option<BrowsableDeviceNumber>,
    name: &str,
    generation: u8,
    options: ServeOptions<'_>,
) -> Result<(), BoxedError> {
    let ServeOptions {
        portmap_port,
        stop_file,
        stop_on_stdin_eof,
    } = options;
    let mut owner = stdin_owner(stop_on_stdin_eof)?;
    check_stop_file(stop_file)?;
    #[cfg(windows)]
    if interface_name.is_none() || usb.is_none() || sd.is_some() {
        return Err(
            "Windows sharing requires one explicit local --usb export and --interface".into(),
        );
    }
    #[cfg(windows)]
    if portmap_port != 111 {
        return Err("Windows sharing requires the standard UDP port 111".into());
    }
    let interface = choose_interface(interface_name)?;
    let mut media = Vec::new();
    for (path, slot) in [(usb, ServedSlot::USB), (sd, ServedSlot::SD)] {
        let Some(path) = path else { continue };
        let medium = Medium::open(path, slot)?;
        #[cfg(windows)]
        if medium.is_plain() {
            return Err("Windows sharing requires a classic Device Library export containing PIONEER/rekordbox/export.pdb".into());
        }
        if let Some(folders) = medium.folders() {
            eprintln!(
                "{}: {} — no rekordbox library: {} files in {} folders, by FOLDER",
                slot.export_path(),
                path.display(),
                folders.file_count(),
                folders.folder_count(),
            );
        } else {
            eprintln!(
                "{}: {} — {} tracks, {} playlists",
                slot.export_path(),
                path.display(),
                medium.library().tracks.len(),
                medium.library().summary().playlists,
            );
        }
        media.push(std::sync::Arc::new(medium));
    }

    let config = VirtualPlayerConfig {
        preferred_number: number,
        name: DeviceName::new(name),
        generation,
        portmap_port,
        ..VirtualPlayerConfig::new(interface)
    };
    if owner.as_mut().is_some_and(|pipe| {
        !matches!(
            pipe.try_recv(),
            Err(tokio::sync::oneshot::error::TryRecvError::Empty)
        )
    }) {
        return Err("The share owner disconnected before starting".into());
    }
    let server = VirtualPlayer::start(config, media).await?;

    let ports = server.nfs_ports();
    println!("announcing as device {}", server.device_number());
    println!(
        "portmap {} · mountd {} · nfsd {} · dbserver {}",
        ports.portmap,
        ports.mount,
        ports.nfs,
        server.dbserver_port(),
    );
    if server.is_discoverable() {
        println!("{}", share_lines::READY);
    } else if portmap_port == 111 {
        // Recordbox uses the readiness line above. Do not report ready, or
        // leave a half-started source on the LAN, when the browse port is busy.
        server.shutdown().await;
        return Err("LINK browse port TCP 12523 is unavailable; sharing stopped".into());
    } else {
        println!(
            "WARNING: the portmapper is not on 111, so no real player will find us. \
             Use the standard port on a dedicated wired interface for real decks."
        );
    }
    println!("ctrl-c to stop");

    let stop = tokio::select! {
        stop = tokio::signal::ctrl_c() => stop,
        stop = wait_for_stop_file(stop_file) => stop,
        () = wait_for_owner(owner) => Ok(()),
    };

    // Not a `drop`: a deck reading from us holds a mount, and the eject is what
    // tells it to let go. Two to three seconds when something is actually
    // reading and about half of one when nothing is, so say what is happening —
    // and take a second ctrl-c as "I know, go now".
    println!("ejecting our media so the players reading it can unmount cleanly...");
    tokio::select! {
        outcome = server.shutdown_with_outcome() => println!("{}", share_stop_line(outcome)),
        result = tokio::signal::ctrl_c() => {
            result?;
            eprintln!("stopping now; a player may be left holding a stale mount");
        }
    }
    stop?;
    Ok(())
}

// The Desktop reads this stdout marker. Keep the clean case compatible with
// existing callers and never emit it when a mount missed the deadline.
fn share_stop_line(outcome: ShutdownOutcome) -> String {
    match outcome {
        ShutdownOutcome::NoMounts | ShutdownOutcome::MountsReleased => {
            share_lines::EJECTED.to_owned()
        }
        ShutdownOutcome::MountTimeout { remaining } => share_lines::eject_timeout_line(remaining),
    }
}

// The desktop keeps this pipe open for the session. A crash or a regular
// close releases it; no PID guessing or detached child is needed.
fn stdin_owner(enabled: bool) -> std::io::Result<Option<tokio::sync::oneshot::Receiver<()>>> {
    if !enabled {
        return Ok(None);
    }
    let (sender, receiver) = tokio::sync::oneshot::channel();
    std::thread::Builder::new()
        .name("prolink-share-owner".into())
        .spawn(move || {
            let _ = std::io::copy(&mut std::io::stdin().lock(), &mut std::io::sink());
            let _ = sender.send(());
        })?;
    Ok(Some(receiver))
}

async fn wait_for_owner(owner: Option<tokio::sync::oneshot::Receiver<()>>) {
    if let Some(owner) = owner {
        let _ = owner.await;
    } else {
        std::future::pending::<()>().await;
    }
}

fn check_stop_file(path: Option<&std::path::Path>) -> std::io::Result<()> {
    let Some(path) = path else {
        return Ok(());
    };
    if !path.is_absolute() || !path.parent().is_some_and(std::path::Path::is_dir) {
        return Err(std::io::Error::other(
            "Provide a new, absolute --stop-file path in a private directory",
        ));
    }
    match std::fs::symlink_metadata(path) {
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Ok(_) => Err(std::io::Error::other(
            "The --stop-file already exists; nothing was started",
        )),
        Err(error) => Err(error),
    }
}

async fn wait_for_stop_file(path: Option<&std::path::Path>) -> std::io::Result<()> {
    let Some(path) = path else {
        return std::future::pending().await;
    };
    loop {
        match std::fs::symlink_metadata(path) {
            Ok(metadata) if metadata.is_file() => return Ok(()),
            Ok(_) => {
                return Err(std::io::Error::other(
                    "The stop marker was not a regular file",
                ));
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => return Err(error),
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Windows refusal: no eligible adapter has the `--interface` name.
#[cfg(any(windows, test))]
const NO_LINK_MATCH: &str = "No eligible physical Ethernet adapter matches --interface; run interfaces to check its 169.254.x.x/16 address";

/// Windows refusal: the named adapter has several eligible IPv4 addresses.
#[cfg(any(windows, test))]
const SEVERAL_LINK_ADDRESSES: &str =
    "Selected Ethernet adapter has multiple eligible IPv4 addresses";

/// The CLI's long-standing Windows message for a `--interface` that the
/// shared strict rules refused: several eligible rows with that name, or
/// none. `eligible` is the Windows LINK check.
#[cfg(any(windows, test))]
fn windows_refusal(
    rows: &[Interface],
    name: &str,
    eligible: impl Fn(&Interface) -> bool,
) -> &'static str {
    let matching = rows
        .iter()
        .filter(|row| row.name == name && eligible(row))
        .count();
    if matching > 1 {
        SEVERAL_LINK_ADDRESSES
    } else {
        NO_LINK_MATCH
    }
}

#[cfg(windows)]
fn choose_interface(name: Option<&str>) -> Result<Interface, BoxedError> {
    let name =
        name.ok_or("Windows LINK requires --interface; run interfaces to list eligible adapters")?;
    match adapters::choose(Some(name), Policy::StrictWired) {
        Ok(interface) => Ok(interface),
        // The shared rules decide; the words stay the CLI's own.
        Err(prolink::Error::NoEligibleAdapter { .. }) => {
            let rows = Interface::list()?;
            Err(windows_refusal(&rows, name, |row| row.require_wired_link().is_ok()).into())
        }
        Err(other) => Err(other.into()),
    }
}

#[cfg(not(windows))]
fn choose_interface(name: Option<&str>) -> Result<Interface, BoxedError> {
    let interface = adapters::choose(name, Policy::Permissive)?;
    if !interface.is_link_local() {
        eprintln!(
            "note: {} is not on 169.254.0.0/16, which is what Pro DJ Link self-assigns from. \
             Pass --interface if this is the wrong one.",
            interface.name
        );
    }
    Ok(interface)
}

fn list_interfaces(json: bool) -> Result<(), BoxedError> {
    #[cfg(windows)]
    let interfaces = adapters::eligible(Policy::StrictWired)?;
    #[cfg(not(windows))]
    let interfaces = adapters::eligible(Policy::Permissive)?;
    if json {
        let rows: Vec<_> = interfaces
            .iter()
            .map(|interface| {
                serde_json::json!({
                    "name": interface.name,
                    "index": interface.index,
                    "address": interface.ip,
                    "netmask": interface.netmask,
                })
            })
            .collect();
        println!(
            "{}",
            serde_json::json!({"schema_version": 1, "interfaces": rows})
        );
        return Ok(());
    }
    if interfaces.is_empty() {
        #[cfg(windows)]
        println!(
            "No eligible physical Ethernet adapter with 169.254.x.x/16 IPv4; connect an isolated wired LAN and check adapter settings"
        );
        #[cfg(not(windows))]
        println!("no interface has both an IPv4 address and a MAC");
        return Ok(());
    }
    println!(
        "{:<10}  {:<15}  {:<15}  {:<17}",
        "NAME", "ADDRESS", "BROADCAST", "MAC"
    );
    for interface in interfaces {
        println!(
            "{:<10}  {:<15}  {:<15}  {:<17}  {}",
            interface.name,
            interface.ip,
            interface.broadcast(),
            interface.mac,
            if interface.is_link_local() {
                "link-local"
            } else {
                ""
            },
        );
    }
    Ok(())
}

async fn devices(
    interface: Interface,
    watch: bool,
    seconds: f32,
    json: bool,
    stop_on_stdin_eof: bool,
) -> Result<(), BoxedError> {
    let duration = Duration::try_from_secs_f32(seconds)?;
    eprintln!("listening on {interface} (transmitting nothing)");
    let discovery = Discovery::start(interface).await?;
    if json {
        if watch {
            watch_device_snapshots(&discovery, stdin_owner(stop_on_stdin_eof)?).await?;
        } else {
            tokio::time::sleep(duration).await;
            println!("{}", device_snapshot(&discovery));
        }
    } else {
        watch_devices(&discovery, watch, duration).await?;
    }
    Ok(())
}

fn device_snapshot(discovery: &Discovery) -> serde_json::Value {
    let rows: Vec<_> = discovery
        .devices()
        .iter()
        .filter(|device| !device.offline)
        .map(|device| {
            serde_json::json!({
                "name": device.name.to_string(),
                "number": device.number.get(),
                "address": device.ip,
                "mac": device.mac.to_string(),
            })
        })
        .collect();
    let undecodable: Vec<_> = discovery
        .undecodable()
        .iter()
        .map(|source| {
            serde_json::json!({
                "address": source.from,
                "datagrams": source.count,
                "last_bytes": source.last_len,
                "has_magic": source.has_magic,
            })
        })
        .collect();
    serde_json::json!({"schema_version": 1, "devices": rows, "undecodable": undecodable})
}

async fn watch_device_snapshots(
    discovery: &Discovery,
    owner: Option<tokio::sync::oneshot::Receiver<()>>,
) -> Result<(), BoxedError> {
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut owner = std::pin::pin!(wait_for_owner(owner));
    loop {
        tokio::select! {
            () = &mut owner => return Ok(()),
            result = tokio::signal::ctrl_c() => return Ok(result?),
            _ = tick.tick() => println!("{}", device_snapshot(discovery)),
        }
    }
}

/// Name the addresses whose discovery datagrams did not decode, with the most
/// likely reason, rather than leaving a deck silently missing from the list.
fn report_undecodable(discovery: &Discovery) {
    for source in discovery.undecodable() {
        eprintln!(
            "note: {} sent {} datagram(s) on UDP 50000 this version cannot decode ({} bytes, {}). \
             A deck on encrypted PRO DJ LINK firmware (CDJ-3000 3.64+, CDJ-3000X 1.83+) looks \
             like this; see docs/ENCRYPTED-LINK.md.",
            source.from,
            source.count,
            source.last_len,
            if source.has_magic {
                "Pro DJ Link header present"
            } else {
                "no Pro DJ Link header"
            },
        );
    }
}

async fn watch_devices(
    discovery: &Discovery,
    watch: bool,
    duration: Duration,
) -> Result<(), BoxedError> {
    if !watch {
        tokio::time::sleep(duration).await;
        let devices = discovery.devices();
        if devices.is_empty() {
            println!(
                "nothing found in {:.1}s. A CDJ broadcasts every 2 s and takes about nine \
                 seconds to say anything after power-on.",
                duration.as_secs_f32()
            );
        }
        for device in devices {
            println!("{device}");
        }
        report_undecodable(discovery);
        return Ok(());
    }

    let mut events = discovery.subscribe();
    for device in discovery.devices() {
        println!("{device}");
    }
    loop {
        tokio::select! {
            update = next_watch_update(&mut events) => match update {
                Some(WatchUpdate::Event(event)) => {
                    println!("{:<12} {}", label(&event), event.device());
                }
                Some(WatchUpdate::Resync(skipped)) => {
                    eprintln!("Device watch fell behind ({skipped} events missed); refreshing the list.");
                    for device in discovery.devices() {
                        println!("{:<12} {device}", "current");
                    }
                }
                None => return Ok(()),
            },
            result = tokio::signal::ctrl_c() => {
                result?;
                return Ok(());
            }
        }
    }
}

#[derive(Debug, PartialEq, Eq)]
enum WatchUpdate<T> {
    Event(T),
    Resync(u64),
}

async fn next_watch_update<T: Clone>(
    events: &mut broadcast::Receiver<T>,
) -> Option<WatchUpdate<T>> {
    match events.recv().await {
        Ok(event) => Some(WatchUpdate::Event(event)),
        Err(broadcast::error::RecvError::Lagged(skipped)) => {
            // Subscribe at the current tail before the caller takes a fresh device snapshot.
            // Events retained from before the snapshot may describe superseded device state.
            *events = events.resubscribe();
            Some(WatchUpdate::Resync(skipped))
        }
        Err(broadcast::error::RecvError::Closed) => None,
    }
}

fn label(event: &prolink::DeviceEvent) -> &'static str {
    match event {
        prolink::DeviceEvent::Found(_) => "found",
        prolink::DeviceEvent::Updated(_) => "updated",
        prolink::DeviceEvent::WentOffline(_) => "offline",
        prolink::DeviceEvent::CameBack(_) => "back",
        prolink::DeviceEvent::Forgotten(_) => "gone",
    }
}

/// What a passive run cannot answer, said once rather than shown as blanks.
const NO_STATUS_NOTE: &str = "\
note: passive monitoring listens only on UDP 50001. It is broadcast, so tempo
      and beat phase are visible — but the loaded track, the play state and the
      tempo master are published only in status packets, which a player unicasts
      to peers that have announced themselves. Those columns read '?', meaning
      unknown rather than absent.";

/// Watch tempo, phase and mastership.
async fn watch_status(
    interface: Interface,
    watch: bool,
    duration: Duration,
    announce: bool,
) -> Result<(), BoxedError> {
    let (monitor, announcing) = open_monitor(interface, announce).await?;
    // Held for as long as the monitor runs: dropping either stops announcing,
    // and peers stop unicasting status a few seconds later.
    let _held = &announcing;

    if !watch {
        tokio::time::sleep(duration).await;
        for line in render_players(&monitor) {
            println!("{line}");
        }
        return Ok(());
    }

    let repaint = std::io::stdout().is_terminal();
    let mut ticker = tokio::time::interval(Duration::from_millis(200));
    let mut painted = 0usize;
    loop {
        tokio::select! {
            _ = ticker.tick() => {
                let lines = render_players(&monitor);
                if repaint && painted > 0 {
                    // Back over the last table and clear each line, so a
                    // shrinking table does not leave a ghost behind.
                    print!("\x1b[{painted}F");
                }
                for line in &lines {
                    if repaint {
                        print!("\x1b[2K");
                    }
                    println!("{line}");
                }
                painted = lines.len();
            }
            result = tokio::signal::ctrl_c() => {
                result?;
                return Ok(());
            }
        }
    }
}

/// Start a monitor, announcing first when asked so that players unicast their
/// status to us. The returned pair must be held for as long as the monitor
/// is used.
async fn open_monitor(
    interface: Interface,
    announce: bool,
) -> Result<(Monitor, Option<(Discovery, VirtualCdj)>), BoxedError> {
    let mut announcing: Option<(Discovery, VirtualCdj)> = None;

    let monitor = if announce {
        eprintln!("listening on {interface} (announcing, which transmits)");
        let discovery = Discovery::start(interface.clone()).await?;
        // Watch first, so the virtual CDJ knows whether it was alone.
        tokio::time::sleep(SCAN_DURATION).await;
        let config = VirtualCdjConfig {
            // Announcing is all it takes to be *told* status; emitting our own
            // would take port 50002 away from the monitor for nothing, since
            // two sockets in a SO_REUSEPORT group do not both get a unicast
            // datagram.
            emit_status: false,
            ..VirtualCdjConfig::default()
        };
        let cdj = VirtualCdj::observe(&discovery, config).await?;
        eprintln!(
            "announcing as device {} — players will unicast their status to us",
            cdj.number()
        );
        let monitor = Monitor::with_status(interface, &cdj).await?;
        announcing = Some((discovery, cdj));
        monitor
    } else {
        eprintln!("listening on {interface} (transmitting nothing)");
        eprintln!("{NO_STATUS_NOTE}");
        Monitor::start(interface).await?
    };
    Ok((monitor, announcing))
}

/// One line per player, plus a header.
fn render_players(monitor: &Monitor) -> Vec<String> {
    let known = monitor.watches_status();
    let mut lines = vec![format!(
        "{:>3}  {:<20}  {:>7}  {:<6}  {:>5}  {:<4}  {:<8}  {:<10}  {}",
        "NUM", "NAME", "TEMPO", "BAR", "PHASE", "SYNC", "MASTER", "STATE", "LOADED"
    )];
    let players = monitor.players();
    if players.is_empty() {
        lines.push(String::from(
            "  (nothing yet — a CDJ sends beat packets only while playing a rekordbox track)",
        ));
        return lines;
    }
    for player in players {
        lines.push(format!(
            "{:>3}  {:<20}  {:>7}  {:<6}  {:>5}  {:<4}  {:<8}  {:<10}  {}",
            // `.get()`, because `DeviceNumber`'s `Display` writes through to
            // the inner number and so ignores the field width.
            player.device.get(),
            truncate(&player.name.as_str(), 20),
            tempo_cell(&player),
            bar_cell(&player),
            phase_cell(&player),
            sync_cell(&player, known),
            master_cell(&player, known),
            state_cell(&player),
            loaded_cell(&player, known),
        ));
    }
    lines
}

/// The tempo actually playing — the track's BPM with the pitch fader applied.
fn tempo_cell(player: &PlayerState) -> String {
    player
        .effective_bpm()
        .map_or_else(|| String::from("--"), |bpm| format!("{bpm:.2}"))
}

/// Four cells, one per beat of the bar, with the current one marked.
///
/// Empty when the player is not beating, and also when it is beating without a
/// bar to be in — a deck on a track rekordbox has not analysed sends beat
/// packets with `0` at byte `0x5c`, which is not beat zero.
fn bar_cell(player: &PlayerState) -> String {
    let current = player
        .beat_in_bar()
        .filter(|_| player.is_beating())
        .map(BeatInBar::get);
    let mut cells = String::from("[");
    for beat in 1..=BeatInBar::PER_BAR {
        cells.push(if current == Some(beat) { '#' } else { '.' });
    }
    cells.push(']');
    cells
}

/// Position within the current beat, `0.00` on the beat.
fn phase_cell(player: &PlayerState) -> String {
    player
        .beat_phase()
        .map_or_else(|| String::from("--"), |phase| format!("{phase:.2}"))
}

fn master_cell(player: &PlayerState, known: bool) -> String {
    if !known {
        // Not "no": a listener that has not announced cannot tell "not master"
        // from "cannot know", and must not report the first when it means the
        // second.
        return String::from("?");
    }
    // A handoff in progress is shown as the arrow rather than as plain
    // "master", because for those one or two packets the *other* deck is
    // reporting itself master too and a bare label would look like a fault.
    if let Some(successor) = player.yielding_to() {
        return format!("→{successor}");
    }
    String::from(match player.is_tempo_master() {
        Some(true) => "master",
        Some(false) => "-",
        None => "?",
    })
}

/// Whether SYNC is lit. Published only in status packets, like master.
fn sync_cell(player: &PlayerState, known: bool) -> &'static str {
    if !known {
        return "?";
    }
    match player.is_synced() {
        Some(true) => "sync",
        Some(false) => "-",
        None => "?",
    }
}

fn state_cell(player: &PlayerState) -> String {
    player
        .play_state()
        .map_or_else(|| String::from("?"), |state| state.to_string())
}

fn loaded_cell(player: &PlayerState, known: bool) -> String {
    match player.track() {
        Some(track) => format!(
            "player {} {} #{} ({})",
            track.source_player, track.slot, track.id, track.kind
        ),
        None if player.status.is_some() => String::from("nothing"),
        None if known => String::from("?"),
        #[cfg(windows)]
        None => String::from("? (passive)"),
        #[cfg(not(windows))]
        None => String::from("? (needs --announce)"),
    }
}

/// How long to let peers notice us before asking about their slots.
///
/// Occupancy comes from status packets, which a player only unicasts to peers
/// that have announced themselves (F21). Announcing and asking in the same
/// breath gets the counts but leaves every slot's state unknown, so this is the
/// gap in between: two keep-alive periods, which is the interval a deck adds a
/// peer on.
const STATUS_SETTLE: Duration = Duration::from_secs(4);

/// List what the players have in their slots.
async fn list_media(
    interface: Interface,
    wait: Duration,
    claim: bool,
    preferred: Option<BrowsableDeviceNumber>,
) -> Result<(), BoxedError> {
    let numbering = if claim {
        Numbering::Claim { preferred }
    } else {
        if preferred.is_some() {
            eprintln!("note: --number only applies with --claim; announcing as an observer");
        }
        Numbering::default()
    };

    eprintln!("listening on {interface} (announcing, which transmits)");
    let discovery = Discovery::start(interface).await?;
    tokio::time::sleep(SCAN_DURATION).await;

    // Status emission stays on, and that is the load-bearing part: it is what
    // takes UDP 50002, which is the port a media response comes back to.
    let config = VirtualCdjConfig {
        numbering,
        ..VirtualCdjConfig::default()
    };
    let cdj = VirtualCdj::observe(&discovery, config).await?;
    eprintln!("asking as device {}", cdj.number());

    // A moment for peers to notice us and start unicasting status, which is
    // where occupancy comes from. Without it every slot reads unknown.
    tokio::time::sleep(STATUS_SETTLE).await;
    let slots = cdj.survey_loaded_media(&discovery, wait).await?;

    let devices = discovery.online();
    let mut listed = 0usize;
    for device in &devices {
        if device.number == cdj.number() {
            continue;
        }
        let mine: Vec<_> = slots
            .iter()
            .filter(|entry| entry.device == device.number)
            .collect();
        if mine.is_empty() {
            continue;
        }
        listed += 1;
        println!(
            "device {} — {} at {}",
            device.number, device.name, device.ip
        );
        for entry in mine {
            print_slot(entry);
        }
    }

    if listed == 0 {
        println!("no player answered; none is online, or none would talk to us");
    }
    Ok(())
}

/// One line per slot: what is in it, and what is on that.
fn print_slot(slot: &PeerSlot) {
    let name = match slot.slot {
        Slot::USB => "USB",
        Slot::SD => "SD ",
        other => {
            let _ = other;
            "?  "
        }
    };
    if !slot.has_media() {
        // The state, not just "empty": a slot mid-eject is neither.
        println!("  {name}  {:?}", slot.state);
        return;
    }
    let Some(description) = slot.description.as_ref() else {
        println!("  {name}  loaded, but it did not describe itself");
        return;
    };
    // An unlabelled stick reports no name while carrying a full library, so
    // say so rather than printing nothing.
    let volume = if description.volume_name.is_empty() {
        "(unlabelled)"
    } else {
        &description.volume_name
    };
    print!(
        "  {name}  {volume} — {} tracks, {} playlists",
        description.track_count, description.playlist_count,
    );
    if let (Some(total), Some(free)) = (description.total_bytes, description.free_bytes) {
        print!(" — {} free of {}", gibibytes(free), gibibytes(total));
    }
    if !description.created.is_empty() {
        print!(" — created {}", description.created);
    }
    println!();
}

/// Bytes as a human-readable size.
fn gibibytes(bytes: u64) -> String {
    // Counted in whole MiB, which is all one decimal of a GiB needs: `u64`
    // has no lossless conversion to `f64`, and a MiB count fits a `u32` for
    // any medium under 4 PiB.
    let gib = f64::from(u32::try_from(bytes >> 20).unwrap_or(u32::MAX)) / 1024.0;
    format!("{gib:.1} GiB")
}

async fn announce(
    interface: Interface,
    claim: bool,
    preferred: Option<BrowsableDeviceNumber>,
    name: &str,
    generation: u8,
) -> Result<(), BoxedError> {
    let numbering = if claim {
        Numbering::Claim { preferred }
    } else {
        if preferred.is_some() {
            eprintln!("note: --number only applies with --claim; announcing as an observer");
        }
        Numbering::default()
    };

    let discovery = Discovery::start(interface).await?;
    // Watch first, so the claim chain knows whether we were alone — a real deck
    // latches that at boot and it drives both the repeat count and keep-alive
    // byte 0x25.
    tokio::time::sleep(SCAN_DURATION).await;

    let config = VirtualCdjConfig {
        name: DeviceName::new(name),
        numbering,
        generation,
        ..VirtualCdjConfig::default()
    };
    let cdj = VirtualCdj::observe(&discovery, config).await?;

    match cdj.browsable_number() {
        Some(number) => {
            println!("announcing as device {number} — a peer will offer us as a source");
        }
        None => {
            println!(
                "announcing as device {} — visible, but outside 1-{} no peer will ever browse us",
                cdj.number(),
                DeviceNumber::MAX_BROWSABLE
            );
        }
    }
    println!("ctrl-c to stop");

    tokio::signal::ctrl_c().await?;
    Ok(())
}

#[cfg(test)]
mod virtual_cdj_tests {
    use super::*;

    #[tokio::test]
    async fn test_deck_rejects_an_interface_in_either_position() {
        for args in [
            ["prolink", "--interface", "eth0", "test-deck", "--demo"],
            ["prolink", "test-deck", "--demo", "--interface", "eth0"],
        ] {
            let error = run(Cli::try_parse_from(args).unwrap()).await.unwrap_err();
            assert!(error.to_string().contains("Omit --interface"));
        }
    }

    #[test]
    fn virtual_cdj_defaults_to_a_short_announcement_without_library_access() {
        let options = Cli::try_parse_from(["prolink", "virtual-cdj"]).unwrap();
        assert!(matches!(
            options.command,
            Command::VirtualCdj {
                seconds: 45,
                root_count: false,
                stop_on_stdin_eof: false,
            }
        ));
        for (value, expected) in [("5", 5), ("120", 120)] {
            let options =
                Cli::try_parse_from(["prolink", "virtual-cdj", "--root-count", "--seconds", value])
                    .unwrap();
            assert!(matches!(
                options.command,
                Command::VirtualCdj { seconds, root_count: true, .. } if seconds == expected
            ));
        }
    }

    #[test]
    fn virtual_cdj_supervision_emits_only_status_and_counts() {
        let options = Cli::try_parse_from([
            "prolink",
            "virtual-cdj",
            "--root-count",
            "--stop-on-stdin-eof",
        ])
        .unwrap();
        assert!(matches!(
            options.command,
            Command::VirtualCdj {
                stop_on_stdin_eof: true,
                root_count: true,
                ..
            }
        ));
        assert_eq!(
            virtual_cdj_event(local_cdj::Event::Started),
            serde_json::json!({"schema_version": 1, "event": "started"})
        );
        assert_eq!(
            virtual_cdj_event(local_cdj::Event::Linked {
                server: 17,
                categories: 8
            }),
            serde_json::json!({"schema_version": 1, "event": "linked", "server": 17, "categories": 8})
        );
    }

    #[test]
    fn virtual_cdj_rejects_out_of_range_durations_and_remote_targets() {
        for option in [
            "--seconds=4",
            "--seconds=121",
            "--seconds=5.5",
            "--seconds=-5",
            "--target=192.0.2.5",
            "192.0.2.5",
            "--track=1",
            "--number=1",
        ] {
            assert!(
                Cli::try_parse_from(["prolink", "virtual-cdj", option]).is_err(),
                "{option}"
            );
        }
    }

    #[tokio::test]
    async fn virtual_cdj_refuses_an_interface_on_either_side_of_the_command() {
        for args in [
            ["prolink", "--interface", "Ethernet", "virtual-cdj"],
            ["prolink", "virtual-cdj", "-i", "Ethernet"],
        ] {
            let error = run(Cli::try_parse_from(args).unwrap()).await.unwrap_err();
            assert!(error.to_string().contains("Omit --interface"), "{error}");
        }
    }
}

#[cfg(test)]
mod wired_client_tests {
    use super::*;

    #[test]
    fn rejects_nonlocal_self_and_nonunicast_destinations() {
        let local = Ipv4Addr::new(169, 254, 42, 5);
        let interface = Interface {
            name: "Wired test interface".into(),
            index: 4,
            ip: local,
            netmask: Ipv4Addr::new(255, 255, 0, 0),
            mac: prolink_proto::MacAddress([2, 0, 0, 0, 0, 4]),
        };
        assert!(validate_wired_peer(&interface, Ipv4Addr::new(169, 254, 42, 6)).is_ok());
        for rejected in [
            local,
            Ipv4Addr::new(192, 168, 1, 5),
            Ipv4Addr::LOCALHOST,
            Ipv4Addr::BROADCAST,
            Ipv4Addr::UNSPECIFIED,
            Interface::LINK_LOCAL,
            interface.broadcast(),
        ] {
            assert!(
                validate_wired_peer(&interface, rejected).is_err(),
                "{rejected} is not an eligible peer"
            );
        }
    }

    #[tokio::test]
    async fn existing_output_is_rejected_before_network_access() {
        let root =
            std::env::temp_dir().join(format!("prolink-pull-preserve-{}", std::process::id()));
        std::fs::create_dir(&root).expect("test scratch directory");
        let path = root.join("export.pdb");
        std::fs::write(&path, b"the existing export").expect("existing output");
        let error = pull_db(Ipv4Addr::LOCALHOST, Slot::USB, Some(&path), None)
            .await
            .expect_err("refuse to overwrite");
        assert!(error.to_string().contains("Output already exists"));
        assert_eq!(
            std::fs::read(&path).expect("unchanged file"),
            b"the existing export"
        );
        std::fs::remove_file(path).expect("remove fixture");
        std::fs::remove_dir(root).expect("remove scratch directory");
    }
}

#[cfg(test)]
mod windows_refusal_tests {
    use super::*;

    fn row(name: &str, last: u8) -> Interface {
        Interface {
            name: name.into(),
            index: 7,
            ip: Ipv4Addr::new(169, 254, 1, last),
            netmask: Ipv4Addr::new(255, 255, 0, 0),
            mac: prolink_proto::MacAddress([2, 0, 0, 0, 0, last]),
        }
    }

    #[test]
    fn the_cli_keeps_its_windows_refusal_messages() {
        let rows = [row("Ethernet", 1), row("Ethernet", 2), row("Wi-Fi", 3)];
        let all = |_: &Interface| true;
        assert_eq!(
            windows_refusal(&rows, "Ethernet", all),
            "Selected Ethernet adapter has multiple eligible IPv4 addresses"
        );
        let none_match = "No eligible physical Ethernet adapter matches --interface; run interfaces to check its 169.254.x.x/16 address";
        assert_eq!(windows_refusal(&rows, "Ethernet 2", all), none_match);
        // Only eligible rows count.
        let first_only = |row: &Interface| row.ip == Ipv4Addr::new(169, 254, 1, 1);
        assert_eq!(windows_refusal(&rows, "Wi-Fi", first_only), none_match);
        assert_eq!(windows_refusal(&rows, "Wi-Fi", |_| false), none_match);
    }
}

#[cfg(test)]
mod stop_tests {
    use super::*;

    #[test]
    fn shutdown_timeout_is_not_reported_as_a_clean_eject() {
        assert_eq!(
            share_stop_line(ShutdownOutcome::NoMounts),
            "media ejected; stopped"
        );
        assert_eq!(
            share_stop_line(ShutdownOutcome::MountsReleased),
            "media ejected; stopped"
        );
        assert_eq!(
            share_stop_line(ShutdownOutcome::MountTimeout {
                remaining: std::num::NonZeroUsize::MIN,
            }),
            "sharing stopped; waiting for deck eject timed out (pending mounts: 1)"
        );
    }

    #[test]
    fn test_deck_requires_one_explicit_source() {
        assert!(Cli::try_parse_from(["prolink", "test-deck"]).is_err());
        assert!(Cli::try_parse_from(["prolink", "test-deck", "--demo", "--", "USB"]).is_err());
        assert!(Cli::try_parse_from(["prolink", "test-deck", "--demo", "--track", "2"]).is_ok());
        assert!(Cli::try_parse_from(["prolink", "test-deck", "--", "--demo"]).is_ok());
    }

    #[test]
    fn status_checks_the_timeout_before_any_adapter_lookup() {
        for seconds in ["0", "-1", "NaN", "inf", "-inf", "1e99", "1e-99"] {
            let arg = format!("--seconds={seconds}");
            assert!(
                Cli::try_parse_from(["prolink", "status", &arg]).is_err(),
                "{arg}"
            );
        }
        let options = Cli::try_parse_from(["prolink", "status", "--seconds", "0.125"]).unwrap();
        assert!(matches!(
            options.command,
            Command::Status { seconds: Some(value), .. } if value == Duration::from_millis(125)
        ));
    }

    #[test]
    fn status_announcement_requires_platform_support() {
        let passive =
            Cli::try_parse_from(["prolink", "--interface", "Ethernet", "status", "--watch"]);
        assert!(matches!(
            passive.unwrap().command,
            Command::Status { watch: true, .. }
        ));
        let active = Cli::try_parse_from(["prolink", "status", "--announce"]);
        #[cfg(windows)]
        assert_eq!(
            active.unwrap_err().kind(),
            clap::error::ErrorKind::UnknownArgument
        );
        #[cfg(not(windows))]
        assert!(matches!(
            active.unwrap().command,
            Command::Status { announce: true, .. }
        ));
    }

    #[test]
    fn unknown_status_is_not_displayed_as_an_empty_deck() {
        let player = PlayerState {
            device: DeviceNumber::new(2).unwrap(),
            name: DeviceName::default(),
            beat: None,
            status: None,
        };
        assert_eq!(state_cell(&player), "?");
        assert_eq!(loaded_cell(&player, true), "?");
        #[cfg(windows)]
        assert_eq!(loaded_cell(&player, false), "? (passive)");
        #[cfg(not(windows))]
        assert_eq!(loaded_cell(&player, false), "? (needs --announce)");
        assert_eq!(master_cell(&player, true), "?");
        assert_eq!(sync_cell(&player, true), "?");
    }

    #[test]
    fn only_an_opted_in_json_watch_accepts_an_owner_pipe() -> Result<(), clap::Error> {
        assert!(Cli::try_parse_from(["prolink", "devices", "--stop-on-stdin-eof"]).is_err());
        assert!(
            Cli::try_parse_from(["prolink", "devices", "--watch", "--stop-on-stdin-eof"]).is_err()
        );
        let options = Cli::try_parse_from([
            "prolink",
            "devices",
            "--watch",
            "--json",
            "--stop-on-stdin-eof",
        ])?;
        assert!(matches!(
            options.command,
            Command::Devices {
                watch: true,
                json: true,
                stop_on_stdin_eof: true,
                ..
            }
        ));
        Ok(())
    }

    #[tokio::test]
    async fn device_watch_resyncs_after_lag_and_only_stops_when_closed() {
        let (tx, mut events) = broadcast::channel(2);
        for value in 1..=3 {
            tx.send(value).unwrap();
        }
        assert_eq!(
            next_watch_update(&mut events).await,
            Some(WatchUpdate::Resync(1))
        );
        tx.send(4).unwrap();
        assert_eq!(
            next_watch_update(&mut events).await,
            Some(WatchUpdate::Event(4))
        );
        drop(tx);
        assert_eq!(next_watch_update(&mut events).await, None);
    }

    #[tokio::test]
    async fn stop_marker_safely_requests_shutdown_without_opening_a_socket() -> std::io::Result<()>
    {
        let dir = std::env::temp_dir().join(format!("prolink-stop-test-{}", std::process::id()));
        std::fs::create_dir(&dir)?;
        let file = dir.join("stop");
        let result = async {
            check_stop_file(Some(&file))?;
            assert!(
                tokio::time::timeout(Duration::from_millis(30), wait_for_stop_file(Some(&file)))
                    .await
                    .is_err()
            );
            std::fs::write(&file, [])?;
            assert!(
                check_stop_file(Some(&file)).is_err(),
                "stale marker must not start serving"
            );
            tokio::time::timeout(Duration::from_millis(300), wait_for_stop_file(Some(&file)))
                .await??;
            Ok(())
        }
        .await;
        std::fs::remove_dir_all(dir)?;
        result
    }
}
