// SPDX-License-Identifier: GPL-3.0-only

//! A read-only local test using the real serve handlers and consume clients.
//! It never creates a virtual player or opens a LINK discovery socket.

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
use serde::Serialize;

use crate::BoxedError;

const MAX_ROWS: usize = 500;
const SAMPLE: u64 = 4096;
const PROBE_TIMEOUT: Duration = Duration::from_secs(25);

/// Arguments of the `test-deck` command.
#[derive(Debug, clap::Args)]
pub struct Args {
    /// Directory containing PIONEER/rekordbox/export.pdb.
    export: PathBuf,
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
            kind: kind(item.item_type),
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
    menus: Vec<Row>,
    rows: Vec<Row>,
    entries_returned_by_server: usize,
    load: Option<Load>,
}

async fn load(db: &mut DbClient, server: &NfsServer, id: u32) -> Result<Load, BoxedError> {
    let metadata = db.metadata(Slot::USB, id).await?;
    let info = db.track_info(Slot::USB, id).await?;
    if info.path.is_empty() || info.size == 0 {
        return Err("The server returned no readable audio path or size for this track.".into());
    }
    let cue_response_bytes = db.analysis(Slot::USB, id, Analysis::CuePoints).await?.len();
    let beat_grid_response_bytes = db.analysis(Slot::USB, id, Analysis::BeatGrid).await?.len();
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

async fn probe_report(args: Request) -> Result<Report, BoxedError> {
    let (medium, vfs) = tokio::task::spawn_blocking(move || {
        let classic = args.export.join("PIONEER/rekordbox/export.pdb");
        if !classic.is_file() {
            return Err(io::Error::other(
                "Choose a classic Device Library export: PIONEER/rekordbox/export.pdb is missing. OneLibrary alone is not supported.",
            ));
        }
        let medium = Medium::open(&args.export, ServedSlot::USB).map_err(io::Error::other)?;
        if medium.is_plain() {
            return Err(io::Error::other("The classic export disappeared while opening."));
        }
        let mut vfs = Vfs::new();
        vfs.mount_medium(&medium)?;
        Ok((Arc::new(medium), Arc::new(RwLock::new(vfs))))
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
        [medium],
    )
    .await?;
    let nfs = NfsServer::start_loopback(vfs)?;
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
        menus,
        rows: Vec::new(),
        entries_returned_by_server: 0,
        load: None,
    };
    if let Some(id) = args.track {
        report.load = Some(load(&mut db, &nfs, id).await?);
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
                .filter(|row| row.item_type == ItemType::TRACK_TITLE)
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
    let report = tokio::time::timeout(PROBE_TIMEOUT, probe_report(args.into())).await??;
    println!("{}", serde_json::to_string(&report)?);
    Ok(())
}

/// What to ask the simulated deck for. Mirrors the `test-deck` arguments.
#[derive(Debug, Clone)]
pub struct Request {
    /// Directory containing `PIONEER/rekordbox/export.pdb`.
    pub export: PathBuf,
    /// Show matching tracks.
    pub search: Option<String>,
    /// Track order from this playlist, by ID.
    pub playlist: Option<u32>,
    /// Descend into this playlist folder, by ID.
    pub folder: Option<u32>,
    /// Fetch the metadata and sample audio ranges for this track ID.
    pub track: Option<u32>,
}

impl From<Args> for Request {
    fn from(args: Args) -> Self {
        Self {
            export: args.export,
            search: args.search,
            playlist: args.playlist,
            folder: args.folder,
            track: args.track,
        }
    }
}

/// Run the loopback probe and return the same JSON object `test-deck`
/// prints, under the same 25 second timeout. Opens no LINK socket.
///
/// # Errors
/// The export is unsupported or unreadable, the probe fails, or it times out.
pub async fn probe(request: Request) -> Result<serde_json::Value, BoxedError> {
    let report = tokio::time::timeout(PROBE_TIMEOUT, probe_report(request)).await??;
    Ok(serde_json::to_value(&report)?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use prolink_rekordbox::Library;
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
