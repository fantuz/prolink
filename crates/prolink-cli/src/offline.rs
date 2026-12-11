// Copyright (C) 2026 the prolink authors.
//
// This program is free software: you can redistribute it and/or modify it under
// the terms of the GNU General Public License as published by the Free Software
// Foundation, version 3.
//
// SPDX-License-Identifier: GPL-3.0-only

//! Inspect existing local export or capture files without live LINK.

pub(crate) type BoxedError = Box<dyn std::error::Error + Send + Sync>;

/// Read a rekordbox database and print what is on the medium.
pub(crate) fn list_tracks(
    path: &std::path::Path,
    playlists: bool,
    search: Option<&str>,
) -> Result<(), BoxedError> {
    let raw = std::fs::read(path)?;
    let library = prolink_rekordbox::Library::parse(&raw)?;
    let summary = library.summary();
    eprintln!(
        "{} tracks, {} artists, {} albums, {} genres, {} keys, {} playlists in {} folders",
        summary.tracks,
        summary.artists,
        summary.albums,
        summary.genres,
        summary.keys,
        summary.playlists,
        summary.folders,
    );

    if playlists {
        print_playlists(&library, &library.root_playlists(), 0);
        return Ok(());
    }

    let tracks = match search {
        Some(term) => library.search(term),
        None => library.track_list(),
    };
    for track in tracks {
        println!(
            "{:>8}  {:>6}  {:>6.1}  {:<4} {:<28}  {}",
            track.id,
            track.duration_text(),
            track.bpm(),
            track.key,
            truncate(&track.artist, 28),
            truncate(&track.title, 40),
        );
    }
    Ok(())
}

fn print_playlists(
    library: &prolink_rekordbox::Library,
    playlists: &[&prolink_rekordbox::Playlist],
    depth: usize,
) {
    for playlist in playlists {
        let indent = "  ".repeat(depth);
        let marker = if playlist.is_folder { "[+]" } else { "   " };
        let count = if playlist.is_folder {
            String::new()
        } else {
            format!("  ({} tracks)", playlist.track_count())
        };
        println!(
            "{indent}{marker} {}{count}  #{}",
            playlist.name, playlist.id
        );
        let children: Vec<&prolink_rekordbox::Playlist> = playlist
            .children
            .iter()
            .filter_map(|id| library.playlists.get(id))
            .collect();
        print_playlists(library, &children, depth + 1);
    }
}

pub(crate) fn truncate(text: &str, width: usize) -> String {
    if text.chars().count() <= width {
        return text.to_owned();
    }
    text.chars()
        .take(width.saturating_sub(1))
        .chain(std::iter::once('…'))
        .collect()
}

/// Count the Pro DJ Link traffic in a capture.
///
/// Filters on the **destination** port throughout. The type byte at 0x0a is
/// shared across ports and the layouts behind it are not — 0x06 is a keep-alive
/// on 50000 and a media response on 50002 — so counting "either endpoint" would
/// attribute a tool's keep-alives, which it sends *from* 50002, to the wrong
/// protocol and decode them into confident nonsense.
pub(crate) fn summarise_capture(path: &std::path::Path) -> Result<(), BoxedError> {
    use std::collections::BTreeMap;

    let capture = prolink_capture::Capture::open(path)?;
    eprintln!("{} ({:?})", path.display(), capture.format());

    let mut per_port: BTreeMap<u16, usize> = BTreeMap::new();
    let mut djl_kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut status_kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut tcp_bytes = 0usize;

    for packet in capture {
        let packet = packet?;
        let port = packet.destination.port();
        *per_port.entry(port).or_default() += 1;
        if packet.transport.is_tcp() {
            tcp_bytes += packet.payload.len();
            continue;
        }

        match port {
            prolink_capture::DISCOVERY_PORT => {
                if let Ok(decoded) = prolink_proto::djl::Packet::decode(&packet.payload) {
                    let kind = decoded.kind();
                    let name = kind
                        .name()
                        .map_or_else(|| format!("{kind:?}"), str::to_owned);
                    *djl_kinds.entry(name).or_default() += 1;
                }
            }
            prolink_capture::STATUS_PORT => {
                if let Ok(decoded) = prolink_proto::status::decode(&packet.payload) {
                    let kind = decoded.kind();
                    let name = kind
                        .name()
                        .map_or_else(|| format!("{kind:?}"), str::to_owned);
                    *status_kinds.entry(name).or_default() += 1;
                }
            }
            _ => {}
        }
    }

    println!("packets by destination port:");
    for (port, count) in &per_port {
        let label = match *port {
            prolink_capture::DISCOVERY_PORT => "  discovery",
            prolink_capture::BEAT_PORT => "  beat",
            prolink_capture::STATUS_PORT => "  status",
            111 => "  portmap",
            2049 => "  nfs",
            48276 => "  mountd",
            1051 => "  dbserver",
            12523 => "  dbserver port query",
            _ => "",
        };
        println!("  {port:>6}  {count:>8}{label}");
    }
    if tcp_bytes > 0 {
        println!("  TCP payload bytes: {tcp_bytes}");
    }
    for (title, counts) in [("UDP 50000", &djl_kinds), ("UDP 50002", &status_kinds)] {
        if counts.is_empty() {
            continue;
        }
        println!("{title} by kind:");
        for (kind, count) in counts {
            println!("  {kind:<20} {count:>8}");
        }
    }
    Ok(())
}

/// Print the phrase structure (`PSSI`) of an `ANLZ*.EXT` analysis file.
///
/// rekordbox writes PSSI when phrase analysis is on; CDJ-3000s show it as the
/// coloured phrase bar and Lighting mode drives fixtures from it. rekordbox 6+
/// masks the tag body; the parser unmasks it.
pub(crate) fn print_phrases(path: &std::path::Path, json: bool) -> Result<(), BoxedError> {
    let raw = std::fs::read(path)?;
    let file = prolink_rekordbox::AnlzFile::parse(&raw)?;
    let Some(structure) = file.song_structure() else {
        return Err(
            "no PSSI song structure in this file; phrases are in ANLZ*.EXT when rekordbox phrase analysis is on"
                .into(),
        );
    };
    let mood = structure.mood;
    let phrases: Vec<(u16, u16, String, bool)> = structure
        .phrases
        .iter()
        .map(|phrase| {
            (
                phrase.index,
                phrase.beat,
                phrase
                    .label(mood)
                    .map_or_else(|| format!("kind {}", phrase.kind), str::to_owned),
                phrase.fill != 0,
            )
        })
        .collect();
    let bank = structure
        .bank
        .name()
        .map_or_else(|| format!("bank {}", structure.bank.0), str::to_owned);
    if json {
        let value = serde_json::json!({
            "schema_version": 1,
            "mood": format!("{mood:?}"),
            "bank": bank,
            "end_beat": structure.end_beat,
            "was_masked": structure.was_masked,
            "phrases": phrases.iter().map(|(index, beat, label, fill)| serde_json::json!({
                "index": index, "beat": beat, "label": label, "fill": fill,
            })).collect::<Vec<_>>(),
        });
        println!("{}", serde_json::to_string_pretty(&value)?);
        return Ok(());
    }
    println!(
        "mood {mood:?}, bank {bank}, {} phrases, last phrase ends at beat {}",
        phrases.len(),
        structure.end_beat
    );
    println!("{:>3}  {:>5}  {:<10}  FILL", "#", "BEAT", "PHRASE");
    for (index, beat, label, fill) in &phrases {
        println!(
            "{index:>3}  {beat:>5}  {label:<10}  {}",
            if *fill { "fill-in" } else { "-" }
        );
    }
    Ok(())
}
