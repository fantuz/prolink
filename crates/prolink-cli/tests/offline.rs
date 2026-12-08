// SPDX-License-Identifier: GPL-3.0-only

//! File-only command-line smoke tests. Never opens a live LINK socket.

use std::process::{Command, Output};

fn run(args: &[&str]) -> std::io::Result<Output> {
    Command::new(env!("CARGO_BIN_EXE_prolink-offline"))
        .args(args)
        .output()
}

#[test]
fn offline_help_and_dispatch_do_not_expose_live_commands() -> std::io::Result<()> {
    let help = run(&["--help"])?;
    assert!(help.status.success());
    let text = String::from_utf8_lossy(&help.stdout);
    assert!(text.contains("tracks") && text.contains("pcap"));
    for command in [
        "interfaces",
        "devices",
        "status",
        "announce",
        "media",
        "rpcinfo",
        "pull-db",
        "browse",
        "serve",
        "--interface",
    ] {
        assert!(
            !run(&[command])?.status.success(),
            "unexpected live operation {command}"
        );
    }
    Ok(())
}

#[test]
fn local_pcap_parses_and_invalid_pdb_returns_an_error() -> std::io::Result<()> {
    // Empty Ethernet pcap, version 2.4, 65535 byte snap length. Only a file;
    // no adapter, Npcap installation, fixture corpus or privilege required.
    let fixture = std::env::temp_dir().join(format!(
        "prolink-offline-{}-fixture.pcap",
        std::process::id()
    ));
    let bytes = [
        0xd4u8, 0xc3, 0xb2, 0xa1, 2, 0, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xff, 0xff, 0, 0, 1, 0, 0, 0,
    ];
    std::fs::write(&fixture, bytes)?;
    let pcap = Command::new(env!("CARGO_BIN_EXE_prolink-offline"))
        .arg("pcap")
        .arg(&fixture)
        .output();
    let invalid_pdb = Command::new(env!("CARGO_BIN_EXE_prolink-offline"))
        .arg("tracks")
        .arg(&fixture)
        .output();
    std::fs::remove_file(fixture)?;

    let pcap = pcap?;
    assert!(
        pcap.status.success(),
        "{}",
        String::from_utf8_lossy(&pcap.stderr)
    );
    assert!(String::from_utf8_lossy(&pcap.stdout).contains("packets by destination port:"));
    let invalid_pdb = invalid_pdb?;
    assert!(!invalid_pdb.status.success());
    assert!(String::from_utf8_lossy(&invalid_pdb.stderr).contains("error:"));
    Ok(())
}

#[test]
fn valid_empty_device_library_works_on_a_unicode_path() -> std::io::Result<()> {
    // An empty classic Device Library with one table directory entry and no rows.
    // Do not depend on a captured database or a DJ's personal collection.
    let fixture = std::env::temp_dir().join(format!(
        "prolink-offline-{}-café mix.pdb",
        std::process::id()
    ));
    let pdb: Vec<u8> = [0u32, 4096, 1]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .chain(std::iter::repeat_n(0, 4096 - 12))
        .collect();
    std::fs::write(&fixture, pdb)?;
    let result = Command::new(env!("CARGO_BIN_EXE_prolink-offline"))
        .args(["tracks", "--playlists", "--"])
        .arg(&fixture)
        .output();
    std::fs::remove_file(fixture)?;
    let result = result?;
    let summary = String::from_utf8_lossy(&result.stderr);
    assert!(result.status.success(), "{summary}");
    assert!(summary.contains("0 tracks") && summary.contains("0 playlists"));
    assert_eq!(result.stdout.as_slice(), b"");
    Ok(())
}
