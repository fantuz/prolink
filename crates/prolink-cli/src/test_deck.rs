// SPDX-License-Identifier: GPL-3.0-only

//! A read-only local test using the real serve handlers and consume clients.
//! It never creates a virtual player or opens a LINK discovery socket.
//! Only a load starts NFS, with just the selected recording in its tree.

use std::io;
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::sync::{Arc, RwLock};
use std::time::Duration;

use prolink::consume::{Analysis, DbClient, DbConfig, NfsClient};
use prolink::serve::dbserver::{DbServer, DbServerConfig};
use prolink::serve::nfs::NfsServer;
use prolink::serve::{Medium, ServedSlot, Vfs};
use prolink::{BrowsableDeviceNumber, Slot};
use prolink_proto::dbserver::{ItemType, MenuItem, SortOrder, unwrap_menu_label};
use prolink_rekordbox::{Container, Library, Playlist, Track};
use serde::Serialize;

use crate::BoxedError;

const MAX_ROWS: usize = 500;
const SAMPLE: u64 = 4096;
const PROBE_TIMEOUT: Duration = Duration::from_secs(25);

/// Arguments of the `test-deck` command.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Directory containing PIONEER/rekordbox/export.pdb.
    #[arg(required_unless_present = "demo", conflicts_with = "demo")]
    export: Option<PathBuf>,
    /// Browse and test-load three synthetic tracks in memory, without a USB export.
    #[arg(long)]
    demo: bool,
    /// Show matching tracks; with no filter the response shows the first 500.
    #[arg(long, conflicts_with_all = ["playlist", "folder", "track"])]
    search: Option<String>,
    /// Track order from this playlist, by ID.
    #[arg(long, conflicts_with_all = ["folder", "track"])]
    playlist: Option<u32>,
    /// Descend into this playlist folder, by ID.
    #[arg(long, conflicts_with = "track")]
    folder: Option<u32>,
    /// Fetch the metadata and sample audio ranges for this track ID.
    #[arg(long)]
    track: Option<u32>,
}

#[derive(Serialize)]
struct Row {
    id: u32,
    title: String,
    kind: &'static str,
}

fn label(text: &str) -> String {
    unwrap_menu_label(text)
        .unwrap_or(text)
        .chars()
        .filter(|c| !c.is_control())
        .take(256)
        .collect()
}

fn rows(items: Vec<MenuItem>, kind: impl Fn(ItemType) -> &'static str) -> Vec<Row> {
    items
        .into_iter()
        .take(MAX_ROWS)
        .map(|item| Row {
            id: item.id,
            title: label(&item.label1),
            kind: kind(item.item_type.masked()),
        })
        .collect()
}

#[derive(Serialize)]
struct AudioRead {
    offset: u64,
    bytes: usize,
}

#[derive(Serialize)]
struct Load {
    title: String,
    artist: String,
    size: u64,
    reads: Vec<AudioRead>,
    cue_response_bytes: usize,
    beat_grid_response_bytes: usize,
}

#[derive(Serialize)]
struct Report {
    schema_version: u8,
    mode: &'static str,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    demo: bool,
    menus: Vec<Row>,
    rows: Vec<Row>,
    entries_returned_by_server: usize,
    load: Option<Load>,
}

async fn load(db: &mut DbClient, vfs: Vfs, id: u32) -> Result<Load, BoxedError> {
    let metadata = db.metadata(Slot::USB, id).await?;
    let info = db.track_info(Slot::USB, id).await?;
    if info.path.is_empty() || info.size == 0 {
        return Err("The server returned no readable audio path or size for this track.".into());
    }
    let cue_response_bytes = db.analysis(Slot::USB, id, Analysis::CuePoints).await?.len();
    let beat_grid_response_bytes = db.analysis(Slot::USB, id, Analysis::BeatGrid).await?.len();
    let server = NfsServer::start_loopback(Arc::new(RwLock::new(vfs)))?;
    let mut client = NfsClient::connect_loopback(server.ports().portmap).await?;
    let mounted = client.mount_slot(Slot::USB).await?;
    let sampled = async {
        let file = client.open(&mounted, &info.path).await?;
        let size = file.size();
        if size != info.size {
            return Err("The dbserver and NFS reported different audio file sizes.".into());
        }
        let mut positions = [
            0,
            size.saturating_sub(SAMPLE) / 2,
            size.saturating_sub(SAMPLE),
        ]
        .to_vec();
        positions.dedup();
        let mut reads = Vec::new();
        for offset in positions {
            let bytes = client.read_range(&file, offset, SAMPLE).await?.len();
            if u64::try_from(bytes)? != SAMPLE.min(size - offset) {
                return Err("The server returned a short audio read.".into());
            }
            reads.push(AudioRead { offset, bytes });
        }
        Ok::<_, BoxedError>((size, reads))
    }
    .await;
    let unmounted = client.unmount(&mounted).await;
    let (size, reads) = sampled?;
    unmounted?;
    Ok(Load {
        title: label(&metadata.title),
        artist: label(&metadata.artist),
        size,
        reads,
        cue_response_bytes,
        beat_grid_response_bytes,
    })
}

/// A local source for Test Deck. A demo never falls back to a filesystem path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// Read an existing classic USB export.
    Export(PathBuf),
    /// Build a small synthetic library and audio files in memory.
    Demo,
}

impl From<PathBuf> for Source {
    fn from(path: PathBuf) -> Self {
        Self::Export(path)
    }
}

/// Two seconds of quiet metronome clicks as mono, 16-bit PCM. This lets the
/// probe exercise the actual NFS range reads without shipping music or a PDB.
fn demo_wav(bpm: u32) -> Vec<u8> {
    const RATE: u32 = 44_100;
    const BYTES: u32 = RATE * 2 * 2;
    let mut data = b"RIFF".to_vec();
    data.extend((36 + BYTES).to_le_bytes());
    data.extend(b"WAVEfmt ");
    data.extend(16_u32.to_le_bytes());
    data.extend(1_u16.to_le_bytes());
    data.extend(1_u16.to_le_bytes());
    data.extend(RATE.to_le_bytes());
    data.extend((RATE * 2).to_le_bytes());
    data.extend(2_u16.to_le_bytes());
    data.extend(16_u16.to_le_bytes());
    data.extend(b"data");
    data.extend(BYTES.to_le_bytes());
    for frame in 0..RATE * 2 {
        let phase = (frame * bpm % (RATE * 60)) / bpm;
        let sample: i16 = if phase < 220 {
            if phase % 44 < 22 { 2048 } else { -2048 }
        } else {
            0
        };
        data.extend(sample.to_le_bytes());
    }
    data
}

fn demo_medium(selected: Option<u32>) -> io::Result<(Medium, Vfs)> {
    let mut library = Library::default();
    let mut vfs = Vfs::new();
    for (id, title, bpm) in [
        (1, "First Light", 120),
        (2, "Night Bus", 128),
        (3, "Last Train", 140),
    ] {
        let data = demo_wav(bpm);
        let filename = format!("demo-{id}.wav");
        let file_path = format!("/Contents/{filename}");
        let track = Track {
            id,
            title: title.into(),
            artist: "Prolink Demo".into(),
            file_size: u32::try_from(data.len()).map_err(io::Error::other)?,
            file_path,
            filename,
            tempo: bpm * 100,
            sample_rate: 44_100,
            sample_depth: 16,
            duration: 2,
            container: Container::WAV,
            ..Track::default()
        };
        if selected == Some(id) {
            vfs.add_file(
                &format!("/{}{}", ServedSlot::USB.vfs_prefix(), track.file_path),
                data,
            );
        }
        library.tracks.insert(id, track);
    }
    if selected.is_some_and(|id| !library.tracks.contains_key(&id)) {
        return Err(io::Error::other("Unknown demo track ID."));
    }
    library.playlists.insert(
        1,
        Playlist {
            id: 1,
            name: "Demo set".into(),
            track_ids: vec![2, 1, 3],
            ..Playlist::default()
        },
    );
    Ok((Medium::synthetic(ServedSlot::USB, library, "DEMO"), vfs))
}

async fn probe_report(args: Request<impl Into<Source>>) -> Result<Report, BoxedError> {
    let source = args.export.into();
    let demo = source == Source::Demo;
    let selected = args.track;
    let (medium, vfs) = tokio::task::spawn_blocking(move || {
        let Source::Export(export) = source else {
            return demo_medium(selected);
        };
        let medium = Medium::from_volume(&export, ServedSlot::USB).map_err(io::Error::other)?;
        let vfs = match selected {
            Some(id) => Vfs::for_track(&medium, id)?,
            None => Vfs::new(),
        };
        Ok((medium, vfs))
    })
    .await??;
    let server_number = BrowsableDeviceNumber::new(4).ok_or("Invalid test server number")?;
    let client_number = BrowsableDeviceNumber::new(2).ok_or("Invalid test client number")?;
    let server = DbServer::start(
        DbServerConfig {
            device: server_number,
            address: Ipv4Addr::LOCALHOST,
            interface: None,
            port: 0,
            query_port: Some(0),
        },
        [Arc::new(medium)],
    )
    .await?;
    let query_port = server
        .query_port()
        .ok_or("Test dbserver port query did not bind")?;
    let db_port =
        DbClient::query_port_at(Ipv4Addr::LOCALHOST, query_port, Duration::from_secs(3)).await?;
    if db_port != server.port() {
        return Err("Test dbserver returned an unexpected port.".into());
    }
    let mut db = DbClient::connect_at(
        Ipv4Addr::LOCALHOST,
        db_port,
        client_number,
        DbConfig::default(),
    )
    .await?;
    let menus = rows(db.root_menu(Slot::USB).await?, |_| "menu");
    let mut report = Report {
        schema_version: 1,
        mode: "loopback",
        demo,
        menus,
        rows: Vec::new(),
        entries_returned_by_server: 0,
        load: None,
    };
    if let Some(id) = selected {
        report.load = Some(load(&mut db, vfs, id).await?);
    } else {
        let playlist_folders = args.folder.is_some();
        let items = if let Some(id) = args.playlist {
            db.playlist(Slot::USB, id, false, SortOrder::DEFAULT)
                .await?
        } else if let Some(id) = args.folder {
            db.playlist(Slot::USB, id, true, SortOrder::DEFAULT).await?
        } else if let Some(search) = args.search {
            db.search(Slot::USB, &search, SortOrder::DEFAULT)
                .await?
                .into_iter()
                .filter(|row| row.item_type.masked() == ItemType::TRACK_TITLE)
                .collect()
        } else {
            db.tracks(Slot::USB, SortOrder::DEFAULT).await?
        };
        report.entries_returned_by_server = items.len();
        report.rows = rows(items, |kind| match kind {
            ItemType::FOLDER if playlist_folders => "folder",
            ItemType::PLAYLIST if playlist_folders => "playlist",
            _ => "track",
        });
    }
    db.close().await?;
    Ok(report)
}

/// Run the `test-deck` command: print the probe report as one JSON line.
///
/// # Errors
/// The probe fails or exceeds its 25 second budget.
pub async fn run(args: Args) -> Result<(), BoxedError> {
    let request = Request::<Source>::try_from(args)?;
    let report = tokio::time::timeout(PROBE_TIMEOUT, probe_report(request)).await??;
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}

/// What to ask the simulated deck for. Mirrors the `test-deck` arguments.
#[derive(Debug, Clone)]
pub struct Request<S = PathBuf> {
    /// Classic export directory or an explicit demo source.
    pub export: S,
    /// Show matching tracks.
    pub search: Option<String>,
    /// Track order from this playlist, by ID.
    pub playlist: Option<u32>,
    /// Descend into this playlist folder, by ID.
    pub folder: Option<u32>,
    /// Fetch the metadata and sample audio ranges for this track ID.
    pub track: Option<u32>,
}

impl TryFrom<Args> for Request<Source> {
    type Error = &'static str;

    fn try_from(args: Args) -> Result<Self, Self::Error> {
        let export = match (args.demo, args.export) {
            (true, None) => Source::Demo,
            (false, Some(path)) => Source::Export(path),
            _ => return Err("Choose either --demo or a classic export folder."),
        };
        Ok(Self {
            export,
            search: args.search,
            playlist: args.playlist,
            folder: args.folder,
            track: args.track,
        })
    }
}

/// Run the loopback probe and return the same JSON object `test-deck`
/// prints, under the same 25 second timeout. Opens no LINK socket.
///
/// # Errors
/// The export is unsupported or unreadable, the probe fails, or it times out.
pub async fn probe(request: Request<impl Into<Source>>) -> Result<serde_json::Value, BoxedError> {
    let report = tokio::time::timeout(PROBE_TIMEOUT, probe_report(request)).await??;
    Ok(serde_json::to_value(&report)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let path = std::env::temp_dir()
                .join(format!("prolink test deck {} {unique}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(path)
        }

        fn args(&self) -> Request {
            Request {
                export: self.0.clone(),
                search: None,
                playlist: None,
                folder: None,
                track: None,
            }
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn report_labels_drop_control_characters() {
        assert_eq!(label("First\nLight\u{1b}\r"), "FirstLight");
    }

    #[test]
    fn demo_exposes_only_the_requested_recording() {
        let (_, browse) = demo_medium(None).unwrap();
        assert!(browse.read_dir(browse.root()).unwrap().is_empty());
        let (medium, selected) = demo_medium(Some(2)).unwrap();
        assert_eq!(medium.track_count(), 3);
        let folder = Vfs::handle_for("/C/Contents");
        assert_eq!(selected.read_dir(folder).unwrap(), &["demo-2.wav"]);
        assert!(demo_medium(Some(0)).is_err());
    }

    #[tokio::test]
    async fn demo_uses_real_search_playlist_and_nfs_reads() {
        let mut request = Request {
            export: Source::Demo,
            search: Some("Night".into()),
            playlist: None,
            folder: None,
            track: None,
        };
        let found = probe_report(request.clone()).await.unwrap();
        assert!(found.demo);
        let [hit] = found.rows.as_slice() else {
            panic!("expected exactly one demo search result");
        };
        assert_eq!(hit.title, "Night Bus");
        request.search = None;
        request.playlist = Some(1);
        let playlist = probe_report(request.clone()).await.unwrap();
        assert_eq!(
            playlist.rows.iter().map(|r| r.id).collect::<Vec<_>>(),
            [2, 1, 3]
        );
        request.playlist = None;
        request.track = Some(hit.id);
        let track = probe_report(request).await.unwrap().load.unwrap();
        assert_eq!(track.title, hit.title);
        let [start, middle, end] = track.reads.as_slice() else {
            panic!("expected three sample reads");
        };
        assert!(
            track
                .reads
                .iter()
                .all(|r| u64::try_from(r.bytes) == Ok(SAMPLE))
        );
        assert_eq!(start.offset, 0);
        assert_eq!(middle.offset, (track.size - SAMPLE) / 2);
        assert_eq!(end.offset, track.size - SAMPLE);
    }

    #[tokio::test]
    async fn deck_browses_playlists_and_reads_requested_audio_ranges() {
        let root = Fixture::new();
        let export = root.0.join("PIONEER/rekordbox");
        fs::create_dir_all(&export).unwrap();
        let catalog = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../testdata/export.pdb");
        if !catalog.exists() {
            // The release source archive omits the upstream hardware fixture.
            // Native packaging has its own independently generated catalog.
            return;
        }
        let catalog = fs::read(catalog).unwrap();
        fs::write(export.join("export.pdb"), &catalog).unwrap();
        let library = Library::parse(&catalog).unwrap();
        let track = library
            .tracks
            .values()
            .find(|track| track.file_size > 8192)
            .unwrap();
        let file = root.0.join(track.file_path.trim_start_matches('/'));
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        // A sparse file to match the catalog's size. This tests transport,
        // not decoding, and doesn't use anyone's music file.
        fs::File::create(&file)
            .unwrap()
            .set_len(u64::from(track.file_size))
            .unwrap();

        let browse = probe_report(root.args()).await.unwrap();
        assert_eq!(browse.entries_returned_by_server, library.tracks.len());
        assert_eq!(browse.rows.len(), MAX_ROWS);
        assert!(browse.menus.iter().any(|row| row.title == "PLAYLIST"));

        let mut playlists = root.args();
        playlists.folder = Some(0);
        let report = probe_report(playlists).await.unwrap();
        let playlist = report
            .rows
            .iter()
            .find(|row| row.kind == "playlist")
            .unwrap();
        let mut items = root.args();
        items.playlist = Some(playlist.id);
        assert!(
            probe_report(items)
                .await
                .unwrap()
                .rows
                .iter()
                .all(|row| row.kind == "track")
        );

        let mut pick = root.args();
        pick.track = Some(track.id);
        let result = probe_report(pick).await.unwrap().load.unwrap();
        assert_eq!(result.title, track.title);
        assert_eq!(result.size, u64::from(track.file_size));
        assert_eq!(result.reads.len(), 3);
        assert_eq!(result.reads.first().unwrap().offset, 0);
        assert_eq!(result.reads.last().unwrap().offset, result.size - SAMPLE);
        assert!(
            result
                .reads
                .iter()
                .all(|read| u64::try_from(read.bytes) == Ok(SAMPLE))
        );

        fs::remove_file(file).unwrap();
        let mut pick = root.args();
        pick.track = Some(track.id);
        assert!(probe_report(pick).await.is_err());
    }

    #[tokio::test]
    async fn one_library_alone_is_rejected_before_opening_sockets() {
        let root = Fixture::new();
        let export = root.0.join("PIONEER/rekordbox");
        fs::create_dir_all(&export).unwrap();
        fs::write(export.join("exportLibrary.db"), b"not a classic export").unwrap();
        assert!(
            probe_report(root.args())
                .await
                .err()
                .unwrap()
                .to_string()
                .contains("OneLibrary"),
            "the user should know why the export was rejected"
        );
    }
}
