// SPDX-License-Identifier: GPL-3.0-only

//! The Test Deck role: browse a demo or an export with the simulated client of
//! `prolink_cli::test_deck`. The probe talks to a dbserver and an NFS server
//! that it starts on 127.0.0.1 only, and opens no Pro DJ Link socket, so
//! nothing is announced to a deck. This module holds the state of the screen
//! and the pure code that turns the probe's JSON into rows and report text.

use std::path::PathBuf;

use prolink_cli::test_deck::{Request, Source, probe};
use serde_json::Value;

use crate::text::{LABEL_LIMIT, clean};

/// Most rows ever shown, as in the Tk application.
pub(crate) const MAX_ROWS: usize = 500;

/// Longest search text sent to the deck, as in the Tk application.
pub(crate) const QUERY_LIMIT: usize = 256;

/// The audio range the probe reads three times.
const SAMPLE: u64 = 4096;

/// The status line before a source is chosen.
pub(crate) const START_NOTE: &str = "Try the synthetic demo or choose a classic USB export folder.";

/// The status line once a source is chosen.
pub(crate) const CHOSEN_NOTE: &str = "Choose Tracks or Playlists to open this library.";

/// The status line while a probe runs.
pub(crate) const RUNNING_NOTE: &str = "Running a private loopback request\u{2026}";

/// The status line after an audio test load.
pub(crate) const LOADED_NOTE: &str =
    "Audio ranges received from the server. This is not a playback or hardware test.";

/// Run the probe. Everything it opens is on this computer; it fails after
/// 25 seconds at the latest. A panic inside it is reported, never lost, so
/// the screen cannot stay busy.
pub(crate) async fn run(request: Request<Source>) -> Result<Value, String> {
    match tokio::spawn(probe(request)).await {
        Ok(Ok(report)) => Ok(report),
        Ok(Err(error)) => Err(clean(&error.to_string(), LABEL_LIMIT)),
        Err(error) => Err(clean(&format!("the test stopped: {error}"), LABEL_LIMIT)),
    }
}

/// What a listing row is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    /// A deck menu entry.
    Menu,
    /// A playlist folder.
    Folder,
    /// A playlist.
    Playlist,
    /// A track.
    Track,
}

impl Kind {
    /// The kind named by the probe, if it is one we know.
    fn parse(name: &str) -> Option<Self> {
        match name {
            "menu" => Some(Self::Menu),
            "folder" => Some(Self::Folder),
            "playlist" => Some(Self::Playlist),
            "track" => Some(Self::Track),
            _ => None,
        }
    }

    /// The column text, as the Tk list shows it.
    pub(crate) const fn label(self) -> &'static str {
        match self {
            Self::Menu => "Menu",
            Self::Folder => "Folder",
            Self::Playlist => "Playlist",
            Self::Track => "Track",
        }
    }
}

/// One row of a listing: what the deck's menu returned.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Row {
    /// The deck's identifier, used to open it.
    pub(crate) id: u32,
    /// What it is.
    pub(crate) kind: Kind,
    /// The title, cleaned.
    pub(crate) title: String,
}

/// One audio read the server answered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Sample {
    /// Where in the audio file.
    pub(crate) offset: u64,
    /// How many bytes came back.
    pub(crate) bytes: u64,
}

/// The result of opening a track.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Loaded {
    /// Title, cleaned.
    pub(crate) title: String,
    /// Artist, cleaned.
    pub(crate) artist: String,
    /// Audio file size.
    pub(crate) size: u64,
    /// The start, middle and end reads.
    pub(crate) reads: Vec<Sample>,
    /// Size of the cue-point answer (not decoded).
    pub(crate) cue_bytes: u64,
    /// Size of the beat-grid answer (not decoded).
    pub(crate) beat_grid_bytes: u64,
}

/// A validated probe report, ready to show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Parsed {
    /// The deck's root menu.
    pub(crate) menus: Vec<Row>,
    /// The listing, at most [`MAX_ROWS`].
    pub(crate) rows: Vec<Row>,
    /// How many entries the server returned in all.
    pub(crate) total: u64,
    /// Present for a track test load.
    pub(crate) load: Option<Loaded>,
}

fn unsigned(value: &Value, key: &str) -> Option<u64> {
    value.get(key).and_then(Value::as_u64)
}

fn text(value: &Value, key: &str) -> Option<String> {
    value
        .get(key)
        .and_then(Value::as_str)
        .map(|label| clean(label, LABEL_LIMIT))
}

/// The rows under `key`, cleaned; none of them may be unknown or too many.
fn parse_rows(report: &Value, key: &str) -> Result<Vec<Row>, String> {
    const BAD: &str = "Unexpected test deck menu.";
    let rows = report
        .get(key)
        .and_then(Value::as_array)
        .filter(|rows| rows.len() <= MAX_ROWS)
        .ok_or(BAD)?;
    rows.iter()
        .map(|row| {
            Some(Row {
                id: u32::try_from(unsigned(row, "id")?).ok()?,
                kind: Kind::parse(row.get("kind")?.as_str()?)?,
                title: text(row, "title")?,
            })
        })
        .collect::<Option<Vec<_>>>()
        .ok_or_else(|| BAD.to_owned())
}

fn parse_load(load: &Value) -> Option<Loaded> {
    let size = unsigned(load, "size")?;
    let reads = load
        .get("reads")?
        .as_array()?
        .iter()
        .map(|read| {
            let sample = Sample {
                offset: unsigned(read, "offset")?,
                bytes: unsigned(read, "bytes")?,
            };
            let fits = (1..=SAMPLE).contains(&sample.bytes)
                && sample.offset.checked_add(sample.bytes)? <= size;
            fits.then_some(sample)
        })
        .collect::<Option<Vec<_>>>()?;
    (1..=3).contains(&reads.len()).then_some(())?;
    Some(Loaded {
        title: text(load, "title")?,
        artist: text(load, "artist")?,
        size,
        reads,
        cue_bytes: unsigned(load, "cue_response_bytes")?,
        beat_grid_bytes: unsigned(load, "beat_grid_response_bytes")?,
    })
}

impl Parsed {
    /// Validate the probe's report the way the Tk application does.
    /// `expect_load` is whether a track was requested.
    pub(crate) fn from_value(report: &Value, expect_load: bool) -> Result<Self, String> {
        let menus = parse_rows(report, "menus")?;
        let rows = parse_rows(report, "rows")?;
        let total = unsigned(report, "entries_returned_by_server");
        let valid = report.get("mode").and_then(Value::as_str) == Some("loopback")
            && total.is_some_and(|total| total >= u64::try_from(rows.len()).unwrap_or(u64::MAX));
        let (true, Some(total)) = (valid, total) else {
            return Err("Unexpected test deck report.".to_owned());
        };
        let load = match report.get("load") {
            None | Some(Value::Null) => None,
            Some(load) => Some(
                parse_load(load).ok_or_else(|| "Unexpected test deck audio report.".to_owned())?,
            ),
        };
        if load.is_some() != expect_load {
            return Err("The test deck did not report the requested operation.".to_owned());
        }
        Ok(Self {
            menus,
            rows,
            total,
            load,
        })
    }

    /// The status line for this report.
    pub(crate) fn status(&self) -> String {
        if self.load.is_some() {
            LOADED_NOTE.to_owned()
        } else {
            format!(
                "Server returned {} entries; showing {}.",
                grouped(self.total),
                grouped(u64::try_from(self.rows.len()).unwrap_or(u64::MAX))
            )
        }
    }

    /// The report panel text: the deck menus, or the test load's findings.
    pub(crate) fn panel(&self) -> String {
        let Some(load) = &self.load else {
            let menus: Vec<&str> = self.menus.iter().map(|row| row.title.as_str()).collect();
            return format!("Deck menus: {}", menus.join(", "));
        };
        let samples: Vec<String> = load
            .reads
            .iter()
            .map(|read| format!("{} bytes at {}", grouped(read.bytes), grouped(read.offset)))
            .collect();
        format!(
            "{} \u{b7} {}\nAudio file: {} bytes\nNFS reads: {}\n\
             DB responses: {} cue bytes, {} beat-grid bytes (not decoded)",
            load.title,
            load.artist,
            grouped(load.size),
            samples.join(", "),
            grouped(load.cue_bytes),
            grouped(load.beat_grid_bytes),
        )
    }
}

/// `value` with a comma between each group of three digits.
pub(crate) fn grouped(value: u64) -> String {
    let digits = value.to_string();
    let len = digits.chars().count();
    let mut text = String::with_capacity(len.saturating_add(len / 3));
    for (index, digit) in digits.chars().enumerate() {
        if index != 0 && len.saturating_sub(index).is_multiple_of(3) {
            text.push(',');
        }
        text.push(digit);
    }
    text
}

/// What the user asked the simulated deck.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Query {
    /// The first rows of the track list.
    Tracks,
    /// The top-level playlist folder.
    Playlists,
    /// Track titles matching this text.
    Find(String),
    /// Open a row: descend into a folder, list a playlist, test-load a track.
    Open(Row),
}

/// Every request uses the current source, including drill-downs and searches.
fn build_request(source: &Source, query: &Query) -> Option<Request<Source>> {
    let mut request = Request {
        export: source.clone(),
        search: None,
        playlist: None,
        folder: None,
        track: None,
    };
    match query {
        Query::Tracks => {}
        Query::Playlists => request.folder = Some(0),
        Query::Find(text) => {
            let text = text.trim();
            if text.is_empty() {
                return None;
            }
            request.search = Some(text.chars().take(QUERY_LIMIT).collect());
        }
        Query::Open(row) => match row.kind {
            Kind::Folder => request.folder = Some(row.id),
            Kind::Playlist => request.playlist = Some(row.id),
            Kind::Track => request.track = Some(row.id),
            Kind::Menu => return None,
        },
    }
    Some(request)
}

/// What the Test Deck screen is doing.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Phase {
    /// Nothing running.
    #[default]
    Idle,
    /// The folder dialog is open.
    Dialog,
    /// A probe runs; the controls are off.
    Running,
}

/// Everything the Test Deck screen remembers.
#[derive(Debug)]
pub(crate) struct TestDeckState {
    /// The demo or the chosen export folder.
    pub(crate) source: Option<Source>,
    /// The listing shown, at most [`MAX_ROWS`]; it stays while a track opens.
    pub(crate) rows: Vec<Row>,
    /// The last report, for the report panel.
    pub(crate) report: Option<Parsed>,
    /// The row selected in the listing.
    pub(crate) selected: Option<usize>,
    /// What is running.
    pub(crate) phase: Phase,
    /// The status line.
    pub(crate) note: String,
    /// Whether the running probe is a track test load.
    loading: bool,
}

impl Default for TestDeckState {
    fn default() -> Self {
        Self {
            source: None,
            rows: Vec::new(),
            report: None,
            selected: None,
            phase: Phase::Idle,
            note: START_NOTE.to_owned(),
            loading: false,
        }
    }
}

impl TestDeckState {
    /// The selected row, if any.
    pub(crate) fn selected_row(&self) -> Option<&Row> {
        self.rows.get(self.selected?)
    }

    /// The report panel text, empty before a report.
    pub(crate) fn panel(&self) -> String {
        self.report.as_ref().map(Parsed::panel).unwrap_or_default()
    }

    /// The folder dialog opened.
    pub(crate) fn dialog_opened(&mut self) {
        self.phase = Phase::Dialog;
    }

    /// The folder dialog closed; true when a folder was chosen (the caller
    /// then lists its tracks, as Tk does).
    pub(crate) fn folder_picked(&mut self, folder: Option<PathBuf>) -> bool {
        self.phase = Phase::Idle;
        let Some(folder) = folder else {
            return false;
        };
        self.choose(Source::Export(folder));
        true
    }

    /// Reset the listing before the caller requests tracks from a new source.
    pub(crate) fn choose(&mut self, source: Source) {
        self.source = Some(source);
        self.rows.clear();
        self.report = None;
        self.selected = None;
        CHOSEN_NOTE.clone_into(&mut self.note);
    }

    /// Start a query: the request to send, or none when busy or nothing to ask.
    pub(crate) fn begin(&mut self, query: &Query) -> Option<Request<Source>> {
        if self.phase != Phase::Idle {
            return None;
        }
        let request = build_request(self.source.as_ref()?, query)?;
        self.loading = request.track.is_some();
        self.phase = Phase::Running;
        RUNNING_NOTE.clone_into(&mut self.note);
        self.report = None;
        Some(request)
    }

    /// Show the probe's answer, or its error.
    pub(crate) fn finished(&mut self, result: &Result<Value, String>) {
        self.phase = Phase::Idle;
        let parsed = match result {
            Ok(value) => Parsed::from_value(value, self.loading),
            Err(reason) => Err(clean(reason, LABEL_LIMIT)),
        };
        match parsed {
            Ok(report) => {
                self.note = report.status();
                if report.load.is_none() {
                    self.rows.clone_from(&report.rows);
                    self.selected = None;
                }
                self.report = Some(report);
            }
            Err(reason) => {
                self.note = if reason.is_empty() {
                    "The test failed.".to_owned()
                } else {
                    reason
                };
            }
        }
        self.loading = false;
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]
    use super::*;
    use prolink_rekordbox::Library;
    use serde_json::json;
    use std::fs;
    use std::path::Path;

    fn row(id: u32, kind: &str, title: &str) -> Value {
        json!({"id": id, "kind": kind, "title": title})
    }

    fn listing(rows: &[Value], total: u64) -> Value {
        json!({
            "schema_version": 1, "mode": "loopback",
            "menus": [row(1, "menu", "PLAYLIST"), row(2, "menu", "TRACK")],
            "rows": rows, "entries_returned_by_server": total, "load": null,
        })
    }

    #[test]
    fn rows_are_cleaned_and_capped_at_500() {
        let hostile = format!("a\u{202e}b\u{7}{}", "x".repeat(900));
        let report = listing(&[row(7, "track", &hostile)], 1);
        let parsed = Parsed::from_value(&report, false).unwrap();
        let title = &parsed.rows.first().unwrap().title;
        assert!(title.starts_with("a b "), "{title}");
        assert_eq!(title.chars().count(), LABEL_LIMIT);

        let many: Vec<Value> = (0..MAX_ROWS)
            .map(|id| row(1, "track", &id.to_string()))
            .collect();
        assert_eq!(
            Parsed::from_value(&listing(&many, 40_000), false)
                .unwrap()
                .rows
                .len(),
            MAX_ROWS
        );
        let mut over = many;
        over.push(row(1, "track", "one too many"));
        assert_eq!(
            Parsed::from_value(&listing(&over, 501), false).unwrap_err(),
            "Unexpected test deck menu."
        );
    }

    #[test]
    fn a_malformed_report_is_refused_with_the_tk_wording() {
        let bad_kind = listing(&[row(1, "album", "x")], 1);
        assert_eq!(
            Parsed::from_value(&bad_kind, false).unwrap_err(),
            "Unexpected test deck menu."
        );
        let too_few = listing(&[row(1, "track", "x")], 0);
        assert_eq!(
            Parsed::from_value(&too_few, false).unwrap_err(),
            "Unexpected test deck report."
        );
        let mut remote = listing(&[], 0);
        remote["mode"] = json!("network");
        assert_eq!(
            Parsed::from_value(&remote, false).unwrap_err(),
            "Unexpected test deck report."
        );
        // A listing where a test load was requested, and the reverse.
        assert_eq!(
            Parsed::from_value(&listing(&[], 0), true).unwrap_err(),
            "The test deck did not report the requested operation."
        );
    }

    #[test]
    fn a_test_load_reads_back_as_the_tk_panel() {
        let mut report = listing(&[], 0);
        report["load"] = json!({
            "title": "Song\u{7}", "artist": "Band", "size": 1_234_567,
            "reads": [
                {"offset": 0, "bytes": 4096},
                {"offset": 615_235, "bytes": 4096},
                {"offset": 1_230_471, "bytes": 4096},
            ],
            "cue_response_bytes": 1200, "beat_grid_response_bytes": 80,
        });
        let parsed = Parsed::from_value(&report, true).unwrap();
        assert_eq!(parsed.status(), LOADED_NOTE);
        assert_eq!(
            parsed.panel(),
            "Song \u{b7} Band\nAudio file: 1,234,567 bytes\n\
             NFS reads: 4,096 bytes at 0, 4,096 bytes at 615,235, 4,096 bytes at 1,230,471\n\
             DB responses: 1,200 cue bytes, 80 beat-grid bytes (not decoded)"
        );
        report["load"]["reads"][0]["bytes"] = json!(5000);
        assert_eq!(
            Parsed::from_value(&report, true).unwrap_err(),
            "Unexpected test deck audio report."
        );
    }

    #[test]
    fn grouping_and_status_lines() {
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1000), "1,000");
        assert_eq!(grouped(1_234_567), "1,234,567");
        let parsed = Parsed::from_value(&listing(&[row(1, "track", "t")], 12_345), false).unwrap();
        assert_eq!(
            parsed.status(),
            "Server returned 12,345 entries; showing 1."
        );
        assert_eq!(parsed.panel(), "Deck menus: PLAYLIST, TRACK");
    }

    #[test]
    fn queries_become_requests() {
        let export = &Source::Export(PathBuf::from("deck"));
        let request = |query: &Query| build_request(export, query).unwrap();
        assert_eq!(request(&Query::Playlists).folder, Some(0));
        assert!(request(&Query::Tracks).search.is_none());
        let long = format!("  {}  ", "q".repeat(400));
        assert_eq!(
            request(&Query::Find(long)).search.unwrap().chars().count(),
            QUERY_LIMIT
        );
        assert!(build_request(export, &Query::Find("   ".to_owned())).is_none());
        let open = |kind, id| {
            request(&Query::Open(Row {
                id,
                kind,
                title: String::new(),
            }))
        };
        assert_eq!(open(Kind::Folder, 4).folder, Some(4));
        assert_eq!(open(Kind::Playlist, 5).playlist, Some(5));
        assert_eq!(open(Kind::Track, 6).track, Some(6));
        let menu = Row {
            id: 1,
            kind: Kind::Menu,
            title: String::new(),
        };
        assert!(build_request(export, &Query::Open(menu)).is_none());
    }

    #[test]
    fn the_screen_is_busy_until_the_probe_answers_and_shows_errors_cleaned() {
        let mut state = TestDeckState::default();
        assert_eq!(state.note, START_NOTE);
        assert!(state.begin(&Query::Tracks).is_none(), "no export yet");
        state.dialog_opened();
        assert!(state.begin(&Query::Tracks).is_none(), "dialog open");
        assert!(!state.folder_picked(None));
        assert_eq!(state.phase, Phase::Idle);
        assert!(state.folder_picked(Some(PathBuf::from("deck"))));
        assert_eq!(state.note, CHOSEN_NOTE);

        assert!(state.begin(&Query::Tracks).is_some());
        assert_eq!(state.phase, Phase::Running);
        assert_eq!(state.note, RUNNING_NOTE);
        assert!(state.begin(&Query::Playlists).is_none(), "one at a time");
        state.finished(&Err("bad\u{7}\u{202e} export".to_owned()));
        assert_eq!(state.phase, Phase::Idle);
        assert_eq!(state.note, "bad   export");

        assert!(state.begin(&Query::Tracks).is_some());
        state.finished(&Ok(listing(&[row(3, "track", "Song")], 1)));
        assert_eq!(state.rows.len(), 1);
        state.selected = Some(0);
        assert_eq!(state.selected_row().map(|row| row.id), Some(3));
        // Opening a track keeps the listing and fills the panel.
        let open = state
            .begin(&Query::Open(state.rows.first().unwrap().clone()))
            .unwrap();
        assert_eq!(open.track, Some(3));
        state.finished(&Ok(listing(&[], 0)));
        assert!(state.note.starts_with("The test deck did not report"));
        assert_eq!(state.rows.len(), 1);
    }

    /// An export in a fresh temp folder from the upstream fixture, or `None`
    /// (printing why) when the fixture is absent, as in a source archive.
    struct Export(PathBuf);

    impl Export {
        fn new() -> Option<(Self, Vec<u8>)> {
            let catalog = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/export.pdb");
            let Ok(bytes) = fs::read(&catalog) else {
                // A source archive may lack the fixture; CI never may, or
                // every test here would pass by skipping.
                assert!(
                    std::env::var_os("CI").is_none(),
                    "the fixture {} is missing on CI",
                    catalog.display()
                );
                eprintln!("SKIPPED: {} is absent", catalog.display());
                return None;
            };
            let unique = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "prolink desktop deck {} {unique}",
                std::process::id()
            ));
            fs::create_dir_all(root.join("PIONEER/rekordbox")).unwrap();
            fs::write(root.join("PIONEER/rekordbox/export.pdb"), &bytes).unwrap();
            Some((Self(root), bytes))
        }

        fn request(&self) -> Request<Source> {
            build_request(&Source::Export(self.0.clone()), &Query::Tracks).unwrap()
        }
    }

    impl Drop for Export {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[tokio::test]
    async fn demo_playlist_and_track_open_on_loopback_without_an_export() {
        let mut state = TestDeckState::default();
        state.choose(Source::Demo);
        let request = state.begin(&Query::Playlists).unwrap();
        let listing = run(request).await.unwrap();
        assert_eq!(listing.get("demo"), Some(&Value::Bool(true)));
        state.finished(&Ok(listing));
        let playlist = state.rows.first().unwrap().clone();
        assert_eq!(playlist.kind, Kind::Playlist);
        let request = state.begin(&Query::Open(playlist)).unwrap();
        assert_eq!(request.playlist, Some(1));
        state.finished(&run(request).await);
        let track = state.rows.first().unwrap().clone();
        assert_eq!(track.kind, Kind::Track);
        let request = state.begin(&Query::Open(track.clone())).unwrap();
        assert_eq!(request.track, Some(track.id));
        state.finished(&run(request).await);
        assert_eq!(state.note, LOADED_NOTE);
        let load = state.report.unwrap().load.unwrap();
        assert_eq!(load.title, track.title);
        assert_eq!(load.reads.len(), 3);
    }

    #[tokio::test]
    async fn listing_testdata_returns_rows() {
        let Some((export, catalog)) = Export::new() else {
            return;
        };
        let library = Library::parse(&catalog).unwrap();
        let value = run(export.request()).await.unwrap();
        let parsed = Parsed::from_value(&value, false).unwrap();
        assert!(!parsed.rows.is_empty(), "the fixture has tracks");
        assert!(parsed.rows.len() <= MAX_ROWS);
        assert_eq!(parsed.total, u64::try_from(library.tracks.len()).unwrap());
        assert!(parsed.rows.iter().all(|row| row.kind == Kind::Track));
        assert!(parsed.menus.iter().any(|row| row.title == "PLAYLIST"));
    }

    #[tokio::test]
    async fn open_track_reports_three_samples() {
        let Some((export, catalog)) = Export::new() else {
            return;
        };
        let library = Library::parse(&catalog).unwrap();
        let track = library
            .tracks
            .values()
            .find(|track| track.file_size > 8192)
            .unwrap();
        let file = export.0.join(track.file_path.trim_start_matches('/'));
        fs::create_dir_all(file.parent().unwrap()).unwrap();
        // A sparse file of the catalogued size: transport, not anyone's music.
        fs::File::create(&file)
            .unwrap()
            .set_len(u64::from(track.file_size))
            .unwrap();
        let mut state = TestDeckState::default();
        state.folder_picked(Some(export.0.clone()));
        let row = Row {
            id: track.id,
            kind: Kind::Track,
            title: String::new(),
        };
        let request = state.begin(&Query::Open(row)).unwrap();
        state.finished(&run(request).await);
        let report = state
            .report
            .as_ref()
            .unwrap_or_else(|| panic!("{}", state.note));
        let load = report.load.as_ref().unwrap();
        let size = u64::from(track.file_size);
        let starts: Vec<u64> = load.reads.iter().map(|read| read.offset).collect();
        assert_eq!(starts, [0, (size - SAMPLE) / 2, size - SAMPLE]);
        assert!(load.reads.iter().all(|read| read.bytes == SAMPLE));
        assert_eq!(state.note, LOADED_NOTE);
        assert!(state.panel().contains("NFS reads: 4,096 bytes at 0"));
    }

    #[tokio::test]
    async fn an_export_without_a_classic_catalog_is_an_error_not_a_hang() {
        let dir =
            std::env::temp_dir().join(format!("prolink desktop deck none {}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let request = build_request(&Source::Export(dir.clone()), &Query::Tracks).unwrap();
        let error = run(request).await.unwrap_err();
        fs::remove_dir_all(&dir).unwrap();
        assert!(error.contains("export.pdb is missing"), "{error}");
    }
}
