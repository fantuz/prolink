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
        "link-export",
        "virtual-cdj",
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

struct UsbFixture(std::path::PathBuf);

impl UsbFixture {
    fn create(name: &str) -> std::io::Result<Self> {
        let root =
            std::env::temp_dir().join(format!("prolink-doctor-{}-café {name}", std::process::id()));
        std::fs::create_dir(&root)?;
        let fixture = Self(root);
        std::fs::create_dir_all(fixture.0.join("PIONEER/rekordbox"))?;
        Ok(fixture)
    }

    fn check(&self) -> Result<(Option<i32>, serde_json::Value), Box<dyn std::error::Error>> {
        let output = Command::new(env!("CARGO_BIN_EXE_prolink-offline"))
            .args(["doctor", "--json", "--check-analysis", "--"])
            .arg(&self.0)
            .output()?;
        Ok((
            output.status.code(),
            serde_json::from_slice(&output.stdout)?,
        ))
    }
}

impl Drop for UsbFixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn doctor_distinguishes_mixed_and_onelibrary_only_without_reading_onelibrary()
-> Result<(), Box<dyn std::error::Error>> {
    let fixture = UsbFixture::create("detect catalogs")?;
    let classic_path = fixture.0.join("PIONEER/rekordbox/export.pdb");
    let one_library = fixture.0.join("PIONEER/rekordbox/exportLibrary.db");
    // Deliberately not a database: filename-only detection, no claim of validity.
    let sentinel = b"OneLibrary path sentinel";
    std::fs::write(&one_library, sentinel)?;
    let (status, report) = fixture.check()?;
    assert_eq!(status, Some(1));
    assert_eq!(
        report
            .pointer("/schema_version")
            .and_then(serde_json::Value::as_u64),
        Some(1)
    );
    assert_eq!(
        report
            .pointer("/format")
            .and_then(serde_json::Value::as_str),
        Some("one_library")
    );
    assert_eq!(
        report
            .pointer("/classic_inspected")
            .and_then(serde_json::Value::as_bool),
        Some(false)
    );
    assert_eq!(
        report
            .pointer("/one_library_detected")
            .and_then(serde_json::Value::as_bool),
        Some(true)
    );

    let pdb: Vec<u8> = [0u32, 4096, 1]
        .into_iter()
        .flat_map(u32::to_le_bytes)
        .chain(std::iter::repeat_n(0, 4096 - 12))
        .collect();
    std::fs::write(&classic_path, &pdb)?;
    let (status, report) = fixture.check()?;
    assert_eq!(status, Some(0));
    assert_eq!(
        report
            .pointer("/format")
            .and_then(serde_json::Value::as_str),
        Some("both")
    );
    assert_eq!(
        report
            .pointer("/classic_inspected")
            .and_then(serde_json::Value::as_bool),
        Some(true)
    );
    assert_eq!(
        report
            .pointer("/analysis_validation_requested")
            .and_then(serde_json::Value::as_bool),
        Some(true)
    );
    assert_eq!(
        report
            .pointer("/counts/errors")
            .and_then(serde_json::Value::as_u64),
        Some(0)
    );
    // With the `onelibrary` feature the sentinel is opened read-only, fails to
    // decrypt, and adds a `one_library_unreadable` warning.
    assert_eq!(
        report
            .pointer("/counts/warnings")
            .and_then(serde_json::Value::as_u64),
        Some(if cfg!(feature = "onelibrary") { 2 } else { 1 })
    );
    assert_eq!(
        report
            .pointer("/one_library_inspected")
            .and_then(serde_json::Value::as_bool),
        Some(false)
    );
    assert_eq!(std::fs::read(one_library)?, sentinel);
    assert_eq!(std::fs::read(classic_path)?, pdb);
    Ok(())
}

#[test]
fn doctor_returns_machine_readable_classic_format_error() -> Result<(), Box<dyn std::error::Error>>
{
    let fixture = UsbFixture::create("invalid classic")?;
    std::fs::write(
        fixture.0.join("PIONEER/rekordbox/export.pdb"),
        b"not a catalog",
    )?;
    let (status, report) = fixture.check()?;
    assert_eq!(status, Some(1));
    assert_eq!(
        report
            .pointer("/format")
            .and_then(serde_json::Value::as_str),
        Some("classic")
    );
    assert_eq!(
        report
            .pointer("/classic_inspected")
            .and_then(serde_json::Value::as_bool),
        Some(false)
    );
    assert_eq!(
        report
            .pointer("/findings/0/code")
            .and_then(serde_json::Value::as_str),
        Some("classic_catalog_invalid")
    );
    Ok(())
}

#[cfg(unix)]
#[test]
fn doctor_does_not_follow_catalog_links() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = UsbFixture::create("link export")?;
    let other = UsbFixture::create("different export")?;
    let catalog = other.0.join("PIONEER/rekordbox/export.pdb");
    std::fs::write(&catalog, b"not a catalog")?;
    std::os::unix::fs::symlink(catalog, fixture.0.join("PIONEER/rekordbox/export.pdb"))?;
    let (status, report) = fixture.check()?;
    assert_eq!(status, Some(1));
    assert_eq!(
        report
            .pointer("/format")
            .and_then(serde_json::Value::as_str),
        Some("none")
    );
    assert_eq!(
        report
            .pointer("/findings/0/code")
            .and_then(serde_json::Value::as_str),
        Some("classic_catalog_not_accessible")
    );
    Ok(())
}

/// A OneLibrary written the way rekordbox writes one (SQLCipher 4 defaults,
/// the shared passphrase) is opened read-only, counted, and its track paths
/// are resolved inside the export.
#[cfg(feature = "onelibrary")]
#[test]
fn doctor_reads_an_encrypted_onelibrary_read_only() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = UsbFixture::create("onelibrary")?;
    let database = fixture.0.join("PIONEER/rekordbox/exportLibrary.db");
    std::fs::create_dir_all(fixture.0.join("Contents/Artist"))?;
    std::fs::write(fixture.0.join("Contents/Artist/present.mp3"), b"audio")?;
    {
        let connection = rusqlite::Connection::open(&database)?;
        let key: String = b"s9heeos5l958941bs7dr{cll1fm7rzunc4usccy916kn85wf{75j6p9gosrszrmt"
            .iter()
            .map(|&byte| char::from(byte.wrapping_sub(1)))
            .collect();
        connection.pragma_update(None, "key", &key)?;
        connection.execute_batch(
            "CREATE TABLE content(content_id INTEGER PRIMARY KEY, title TEXT, path TEXT NOT NULL);
             CREATE TABLE playlist(playlist_id INTEGER PRIMARY KEY, sequenceNo INTEGER NOT NULL,
                 name TEXT NOT NULL, image_id INTEGER, attribute INTEGER NOT NULL,
                 playlist_id_parent INTEGER NOT NULL);
             INSERT INTO content VALUES (1, 'present', '/Contents/Artist/present.mp3');
             INSERT INTO content VALUES (2, 'missing', '/Contents/Artist/missing.mp3');
             INSERT INTO content VALUES (3, 'unsafe', '../outside.mp3');
             INSERT INTO playlist VALUES (1, 1, 'Set', NULL, 0, 0);",
        )?;
    }
    let before = std::fs::read(&database)?;
    // Encrypted: the plain SQLite header must not be on disk.
    assert!(!before.starts_with(b"SQLite format 3\0"));

    let (_, report) = fixture.check()?;
    let field = |pointer: &str| report.pointer(pointer).cloned();
    assert_eq!(field("/one_library_inspected"), Some(true.into()));
    assert_eq!(field("/one_library_tracks"), Some(3.into()));
    assert_eq!(field("/one_library_playlists"), Some(1.into()));
    let findings = report
        .pointer("/findings")
        .and_then(serde_json::Value::as_array)
        .ok_or("expected doctor findings")?;
    let finding = |code: &str| {
        findings
            .iter()
            .find(|item| item.get("code").and_then(serde_json::Value::as_str) == Some(code))
    };
    let missing = finding("one_library_track_missing").ok_or("expected missing track")?;
    assert_eq!(
        missing
            .get("relative_path")
            .and_then(serde_json::Value::as_str),
        Some("Contents/Artist/missing.mp3")
    );
    let unsafe_path = finding("one_library_unsafe_path").ok_or("expected unsafe path warning")?;
    assert_eq!(
        unsafe_path
            .get("severity")
            .and_then(serde_json::Value::as_str),
        Some("warning")
    );
    assert!(unsafe_path.get("relative_path").is_none());
    assert!(!report.to_string().contains("outside.mp3"));
    assert!(finding("one_library_unreadable").is_none());
    assert_eq!(
        std::fs::read(&database)?,
        before,
        "doctor must not write the stick"
    );
    Ok(())
}

#[test]
fn library_check_matches_the_cli_json() -> Result<(), Box<dyn std::error::Error>> {
    let fixture = UsbFixture::create("library parity")?;
    let catalog =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/export.pdb");
    // The release source archive omits the upstream hardware fixture; the
    // parity still holds for the empty export, which reports its findings.
    if catalog.exists() {
        std::fs::copy(&catalog, fixture.0.join("PIONEER/rekordbox/export.pdb"))?;
    }
    for check_analysis in [false, true] {
        let mut command = Command::new(env!("CARGO_BIN_EXE_prolink-offline"));
        command.args(["doctor", "--json"]);
        if check_analysis {
            command.arg("--check-analysis");
        }
        let output = command.arg("--").arg(&fixture.0).output()?;
        let mut library = Vec::new();
        prolink_cli::doctor::write_json(
            &mut library,
            &prolink_cli::doctor::check(&fixture.0, check_analysis),
        )?;
        assert_eq!(
            library, output.stdout,
            "raw bytes differ, check_analysis={check_analysis}"
        );
        let report: serde_json::Value = serde_json::from_slice(&library)?;
        assert!(
            report.get("schema_version").is_some(),
            "the report is the unwrapped object"
        );
    }
    Ok(())
}
