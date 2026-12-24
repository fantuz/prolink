// SPDX-License-Identifier: GPL-3.0-only

//! Exercise the public Test Deck report over dbserver and NFS on loopback.
//! The repository supplies only the catalog. The audio placeholder and the
//! analysis tags are created in a fresh, disposable export.

#![cfg(feature = "live")]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use prolink::serve::{Medium, ServedSlot, Vfs};
use prolink_cli::BoxedError;
use prolink_cli::test_deck::{Request, probe};
use prolink_rekordbox::Library;
use serde_json::Value;

// The known paths of track 1 in testdata/export.pdb. Never use a filename
// supplied by the database as a destination for a filesystem write.
const AUDIO: &str =
    "Contents/Anf _ Priori _ Dust-e-1/Mauna Kea/4 - Anf, Priori, Dust-e-1 - Mary Lynne.mp3";
const ANALYSIS: &str = "PIONEER/USBANLZ/P02E/0002B5FE/ANLZ0000.DAT";
const SIZE: u64 = 16_400_232;

struct Export(PathBuf);

impl Export {
    fn new() -> Result<Self, BoxedError> {
        let nonce = SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos();
        let name = format!("prolink-analysis-{}-{nonce}", std::process::id());
        let root = std::env::temp_dir().join(name);
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            fs::DirBuilder::new().mode(0o700).create(&root)?;
        }
        #[cfg(not(unix))]
        fs::create_dir(&root)?;
        Ok(Self(root))
    }
}

impl Drop for Export {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// A 28-byte PMAI header, three 120 BPM beats and a single hot cue.
fn analysis(shift_ms: i16) -> Vec<u8> {
    let mut dat = b"PMAI".to_vec();
    dat.extend(28u32.to_be_bytes());
    dat.extend((28u32 + 48 + 80).to_be_bytes());
    dat.resize(28, 0);

    dat.extend(b"PQTZ");
    dat.extend(24u32.to_be_bytes());
    dat.extend(48u32.to_be_bytes());
    dat.extend(0u32.to_be_bytes());
    dat.extend(8u16.to_be_bytes());
    dat.extend(shift_ms.to_be_bytes());
    dat.extend(3u32.to_be_bytes());
    for (beat, ms) in [(1u16, 100u32), (2, 600), (3, 1_100)] {
        dat.extend(beat.to_be_bytes());
        dat.extend(12_000u16.to_be_bytes());
        dat.extend(ms.to_be_bytes());
    }

    dat.extend(b"PCOB");
    dat.extend(24u32.to_be_bytes());
    dat.extend(80u32.to_be_bytes());
    dat.extend(1u32.to_be_bytes()); // hot cue list
    dat.extend(0u16.to_be_bytes());
    dat.extend(1u16.to_be_bytes()); // one PCPT
    dat.extend(0u32.to_be_bytes()); // no memory cues

    dat.extend(b"PCPT");
    dat.extend(12u32.to_be_bytes());
    dat.extend(56u32.to_be_bytes());
    dat.extend(1u32.to_be_bytes()); // hot cue A
    dat.extend(1u32.to_be_bytes()); // active
    dat.extend(0x0010_0000u32.to_be_bytes());
    dat.extend([0xff; 4]); // first and last cue
    dat.extend([1, 0, 3, 0xe8]); // point
    dat.extend(600u32.to_be_bytes());
    dat.extend(u32::MAX.to_be_bytes()); // no loop
    dat.extend([0; 16]);
    dat
}

async fn response_sizes(root: &Path) -> Result<(u64, u64), BoxedError> {
    let report = probe(Request {
        export: root.to_path_buf(),
        search: None,
        playlist: None,
        folder: None,
        track: Some(1),
    })
    .await?;
    assert_eq!(
        report.get("mode").and_then(Value::as_str),
        Some("loopback"),
        "Test Deck must keep the disposable export on loopback"
    );
    let load = report.get("load").ok_or("missing track load")?;
    let bytes = |key: &str| {
        load.get(key)
            .and_then(Value::as_u64)
            .ok_or("missing byte count")
    };
    assert_eq!(bytes("size")?, SIZE, "NFS must report the full audio size");
    let reads = load
        .get("reads")
        .and_then(Value::as_array)
        .ok_or("missing NFS reads")?;
    assert_eq!(reads.len(), 3, "expected start, middle and end probes");
    for (index, read) in reads.iter().enumerate() {
        assert_eq!(
            read.get("bytes").and_then(Value::as_u64),
            Some(4096),
            "audio probe {index} must return a full 4 KiB block"
        );
    }
    Ok((
        bytes("cue_response_bytes")?,
        bytes("beat_grid_response_bytes")?,
    ))
}

#[tokio::test]
async fn only_the_selected_local_recording_gets_a_file_handle() -> Result<(), BoxedError> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/export.pdb");
    if !source.try_exists()? {
        // The packaged source archive omits the upstream hardware fixture.
        return Ok(());
    }
    let export = Export::new()?;
    let root = &export.0;
    fs::create_dir_all(root.join("PIONEER/rekordbox"))?;
    fs::copy(source, root.join(Medium::PDB_PATH))?;
    let medium = Medium::from_volume(root, ServedSlot::USB)?;
    assert!(Vfs::for_track(&medium, 1).is_err(), "audio is missing");
    let audio = root.join(AUDIO);
    let parent = audio.parent().ok_or("missing audio directory")?;
    fs::create_dir_all(parent)?;
    fs::write(parent.join("private.mp3"), b"other recording")?;
    fs::File::create_new(&audio)?.set_len(SIZE)?;
    let tree = Vfs::for_track(&medium, 1)?;
    let handle = Vfs::handle_for(&format!("/C/{AUDIO}"));
    assert_eq!(tree.read(handle, 0, 4), Some(vec![0; 4]));
    let folder = Vfs::handle_for(&format!(
        "/C/{}",
        AUDIO.rsplit_once('/').ok_or("missing folder")?.0
    ));
    assert!(
        tree.lookup(folder, "private.mp3").is_none(),
        "sibling hidden"
    );
    assert!(
        tree.resolve(Vfs::handle_for("/C/PIONEER/rekordbox/export.pdb"))
            .is_none(),
        "catalog hidden"
    );
    assert_eq!(response_sizes(root).await?, (0, 0));
    #[cfg(unix)]
    {
        let other = Export::new()?;
        let outside = other.0.join("outside.mp3");
        fs::File::create_new(&outside)?.set_len(SIZE)?;
        fs::remove_file(&audio)?;
        std::os::unix::fs::symlink(outside, &audio)?;
        assert!(
            tree.read(handle, 0, 4).is_none(),
            "old handle cannot follow a replacement link"
        );
        assert!(
            response_sizes(root).await.is_err(),
            "new loads reject outside audio"
        );
    }
    Ok(())
}

#[tokio::test]
async fn test_deck_reports_missing_populated_and_edited_analysis() -> Result<(), BoxedError> {
    let source = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/export.pdb");
    if !source.try_exists()? {
        // The packaged source archive omits the upstream hardware fixture.
        return Ok(());
    }
    let catalog = fs::read(source)?;
    let library = Library::parse(&catalog)?;
    let track = library.tracks.get(&1).ok_or("missing fixture track")?;
    assert_eq!(track.file_path.strip_prefix('/'), Some(AUDIO));
    assert_eq!(track.analyze_path.strip_prefix('/'), Some(ANALYSIS));
    assert_eq!(u64::from(track.file_size), SIZE);

    let export = Export::new()?;
    let root = &export.0;
    fs::create_dir_all(root.join("PIONEER/rekordbox"))?;
    fs::write(root.join("PIONEER/rekordbox/export.pdb"), &catalog)?;
    let audio = root.join(AUDIO);
    fs::create_dir_all(audio.parent().ok_or("missing audio directory")?)?;
    fs::File::create_new(audio)?.set_len(SIZE)?;
    assert_eq!(response_sizes(root).await?, (0, 0));

    let dat = root.join(ANALYSIS);
    fs::create_dir_all(dat.parent().ok_or("missing analysis directory")?)?;
    // The shift puts the first beat before zero. It still occupies one full
    // wire record. The probe reports the cue records blob only (36 bytes per
    // cue), and the 20-byte grid prefix plus 16 bytes per raw beat.
    for shift in [0, -166] {
        let contents = analysis(shift);
        fs::write(&dat, &contents)?;
        assert_eq!(
            response_sizes(root).await?,
            (36, 20 + 3 * 16),
            "shift {shift}"
        );
        assert_eq!(fs::read(&dat)?, contents);
    }
    assert_eq!(
        fs::read(root.join("PIONEER/rekordbox/export.pdb"))?,
        catalog
    );
    Ok(())
}
