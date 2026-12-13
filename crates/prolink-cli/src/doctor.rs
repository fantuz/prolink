// SPDX-License-Identifier: GPL-3.0-only

//! Read-only health report for a user-selected USB-style export root.

use std::{
    collections::BTreeSet,
    fs::{self, File, Metadata},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

use clap::Args as ClapArgs;
use prolink_rekordbox::{Library, Pdb, pdb::PlaylistEntryRow};
use serde::Serialize;

use crate::BoxedError;

const CLASSIC: &str = "PIONEER/rekordbox/export.pdb";
const ONE_LIBRARY: &str = "PIONEER/rekordbox/exportLibrary.db";
const CATALOG_BYTES: u64 = 128 * 1024 * 1024;
const ANALYSIS_BYTES: u64 = 16 * 1024 * 1024;
const ANALYSIS_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const MAX_FINDINGS: usize = 500;

/// Arguments of the `doctor` command.
#[derive(Debug, ClapArgs)]
pub struct Args {
    /// The mounted or copied USB root (the directory containing PIONEER).
    root: PathBuf,
    /// Emit a versioned machine-readable report; do not emit text on stdout.
    #[arg(long)]
    json: bool,
    /// Also check ANLZ container and tag framing, within a fixed read budget.
    #[arg(long)]
    check_analysis: bool,
}

/// Which catalogs an export root holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Format {
    /// Neither a classic catalog nor OneLibrary.
    None,
    /// A classic `export.pdb` only.
    Classic,
    /// OneLibrary (`exportLibrary.db`) only.
    OneLibrary,
    /// Both catalogs.
    Both,
}

/// How serious a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Severity {
    /// Blocks sharing.
    Error,
    /// Worth fixing; does not block.
    Warning,
    /// Informational.
    Info,
}

/// One observation about the export.
#[derive(Debug, Clone, Copy, Serialize)]
pub struct Finding<T = String> {
    /// How serious it is.
    pub severity: Severity,
    /// A stable machine-readable code.
    pub code: &'static str,
    /// The human-readable explanation.
    pub message: &'static str,
    /// The track concerned, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub track_id: Option<u32>,
    /// The playlist concerned, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub playlist_id: Option<u32>,
    /// The 1-based playlist position concerned, if any.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub position: Option<usize>,
    /// The export-relative file path concerned, if any (untrusted text).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub relative_path: Option<T>,
}

impl Finding<&str> {
    const fn new(severity: Severity, code: &'static str, message: &'static str) -> Self {
        Self {
            severity,
            code,
            message,
            track_id: None,
            playlist_id: None,
            position: None,
            relative_path: None,
        }
    }
}

/// Totals across all findings, including any omitted from the list.
#[derive(Debug, Default, Serialize)]
pub struct Counts {
    /// Error findings.
    pub errors: usize,
    /// Warning findings.
    pub warnings: usize,
    /// Informational findings.
    pub information: usize,
    /// Findings counted but left out of the list (over the cap).
    pub omitted_findings: usize,
}

// Keep these independent status flags as stable JSON fields for CLI consumers.
/// The versioned health report; serialised as the `doctor --json` output.
#[allow(clippy::struct_excessive_bools)]
#[derive(Debug, Serialize)]
pub struct Report {
    schema_version: u8,
    format: Format,
    classic_inspected: bool,
    one_library_detected: bool,
    /// True only when built with the `onelibrary` feature and the database
    /// opened read-only and answered queries.
    one_library_inspected: bool,
    one_library_tracks: usize,
    one_library_playlists: usize,
    analysis_validation_requested: bool,
    analysis_validation_budget_exhausted: bool,
    tracks: usize,
    playlists: usize,
    counts: Counts,
    // Paths are owned only for the bounded, emitted subset of findings.
    findings: Vec<Finding>,
}

impl Report {
    const fn new(check_analysis: bool) -> Self {
        Self {
            schema_version: 1,
            format: Format::None,
            classic_inspected: false,
            one_library_detected: false,
            one_library_inspected: false,
            one_library_tracks: 0,
            one_library_playlists: 0,
            analysis_validation_requested: check_analysis,
            analysis_validation_budget_exhausted: false,
            tracks: 0,
            playlists: 0,
            counts: Counts {
                errors: 0,
                warnings: 0,
                information: 0,
                omitted_findings: 0,
            },
            findings: Vec::new(),
        }
    }

    fn add(&mut self, finding: Finding<&str>) {
        match finding.severity {
            Severity::Error => self.counts.errors += 1,
            Severity::Warning => self.counts.warnings += 1,
            Severity::Info => self.counts.information += 1,
        }
        if self.findings.len() < MAX_FINDINGS {
            self.findings.push(Finding {
                severity: finding.severity,
                code: finding.code,
                message: finding.message,
                track_id: finding.track_id,
                playlist_id: finding.playlist_id,
                position: finding.position,
                relative_path: finding.relative_path.map(str::to_owned),
            });
        } else {
            self.counts.omitted_findings += 1;
        }
    }

    /// Whether the export must not be shared: the classic catalog was not
    /// inspected, or an error was found.
    #[must_use]
    pub const fn blocking(&self) -> bool {
        !self.classic_inspected || self.counts.errors != 0
    }

    /// Which catalogs were found.
    #[must_use]
    pub const fn format(&self) -> Format {
        self.format
    }

    /// Whether the classic catalog was read.
    #[must_use]
    pub const fn classic_inspected(&self) -> bool {
        self.classic_inspected
    }

    /// Tracks in the classic catalog.
    #[must_use]
    pub const fn tracks(&self) -> usize {
        self.tracks
    }

    /// Playlists (not folders) in the classic catalog.
    #[must_use]
    pub const fn playlists(&self) -> usize {
        self.playlists
    }

    /// Whether a OneLibrary database was found by filename.
    #[must_use]
    pub const fn one_library_detected(&self) -> bool {
        self.one_library_detected
    }

    /// Whether OneLibrary was opened and read.
    #[must_use]
    pub const fn one_library_inspected(&self) -> bool {
        self.one_library_inspected
    }

    /// Whether the analysis read budget ran out.
    #[must_use]
    pub const fn analysis_budget_exhausted(&self) -> bool {
        self.analysis_validation_budget_exhausted
    }

    /// The finding totals.
    #[must_use]
    pub const fn counts(&self) -> &Counts {
        &self.counts
    }

    /// The listed findings (capped; see [`Counts::omitted_findings`]).
    #[must_use]
    pub fn findings(&self) -> &[Finding] {
        &self.findings
    }
}

#[derive(Debug)]
enum FileIssue {
    UnsafePath,
    Missing,
    Unreadable,
    NotFile,
    TooLarge,
}

impl From<io::Error> for FileIssue {
    fn from(error: io::Error) -> Self {
        if error.kind() == io::ErrorKind::NotFound {
            Self::Missing
        } else {
            Self::Unreadable
        }
    }
}

#[cfg(windows)]
fn is_link(metadata: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(windows))]
fn is_link(metadata: &Metadata) -> bool {
    metadata.file_type().is_symlink()
}

#[cfg(windows)]
fn supported_root(root: &Path) -> bool {
    use std::path::{Component, Prefix};
    !matches!(
        root.components().next(),
        Some(Component::Prefix(prefix))
            if matches!(prefix.kind(), Prefix::UNC(..) | Prefix::VerbatimUNC(..)
                | Prefix::DeviceNS(..) | Prefix::Verbatim(_))
    )
}

#[cfg(not(windows))]
const fn supported_root(_root: &Path) -> bool {
    true
}

/// The single leading slash in a DeviceSQL path is the player's volume root,
/// not the current machine's filesystem root. Never interpret host aliases.
fn relative_path(path: &str) -> Result<&str, FileIssue> {
    let relative = path.strip_prefix('/').unwrap_or(path);
    if relative.split('/').any(|part| {
        part.is_empty()
            || matches!(part, "." | "..")
            || part.contains(['\\', ':', '\0'])
            || unsupported_component(part)
    }) {
        return Err(FileIssue::UnsafePath);
    }
    Ok(relative)
}

#[cfg(not(windows))]
const fn unsupported_component(_component: &str) -> bool {
    false
}

#[cfg(windows)]
fn unsupported_component(component: &str) -> bool {
    // Disallow Win32 namespace/device aliases and characters that can be
    // normalized away. An exported name must identify an actual local file.
    if component.ends_with([' ', '.'])
        || component.contains(['<', '>', '"', '|', '?', '*'])
        || component.chars().any(|ch| ch < ' ')
    {
        return true;
    }
    let stem = component.split('.').next().unwrap_or_default().trim_end();
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
    ) || upper
        .strip_prefix("COM")
        .or_else(|| upper.strip_prefix("LPT"))
        .is_some_and(|suffix| {
            matches!(
                suffix,
                "1" | "2" | "3" | "4" | "5" | "6" | "7" | "8" | "9" | "¹" | "²" | "³"
            )
        })
}

fn local_file(root: &Path, relative: &str) -> Result<(PathBuf, Metadata), FileIssue> {
    let mut path = root.to_path_buf();
    let mut parts = relative.split('/').peekable();
    while let Some(part) = parts.next() {
        path.push(part);
        let metadata = fs::symlink_metadata(&path)?;
        if is_link(&metadata) {
            return Err(FileIssue::UnsafePath);
        }
        if parts.peek().is_none() {
            if metadata.is_file() {
                return Ok((path, metadata));
            }
            return Err(FileIssue::NotFile);
        }
        if !metadata.is_dir() {
            return Err(FileIssue::NotFile);
        }
    }
    Err(FileIssue::UnsafePath)
}

fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, FileIssue> {
    let file = File::open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() {
        return Err(FileIssue::NotFile);
    }
    if metadata.len() > limit {
        return Err(FileIssue::TooLarge);
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes)?;
    if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > limit {
        return Err(FileIssue::TooLarge);
    }
    Ok(bytes)
}

/// Inspect a USB-style export root without modifying it.
#[must_use]
pub fn check(root: &Path, check_analysis: bool) -> Report {
    let mut report = Report::new(check_analysis);
    if !supported_root(root)
        || !fs::symlink_metadata(root).is_ok_and(|meta| meta.is_dir() && !is_link(&meta))
    {
        report.add(Finding::new(
            Severity::Error,
            "invalid_root",
            "Select an accessible USB root directory, not a file, link, or UNC path.",
        ));
        return report;
    }
    let classic = local_file(root, CLASSIC);
    let one_library = local_file(root, ONE_LIBRARY);
    report.one_library_detected = one_library.is_ok();
    report.format = match (classic.is_ok(), one_library.is_ok()) {
        (true, true) => Format::Both,
        (true, false) => Format::Classic,
        (false, true) => Format::OneLibrary,
        (false, false) => Format::None,
    };
    if report.one_library_detected {
        report.add(Finding::new(
            Severity::Info,
            "one_library_detected",
            if cfg!(feature = "onelibrary") {
                "OneLibrary is present; it is opened read-only and its track files are checked below."
            } else {
                "OneLibrary is present by filename. Its contents were not opened or validated."
            },
        ));
        #[cfg(feature = "onelibrary")]
        if let Ok((path, _)) = &one_library {
            check_one_library(root, path, &mut report);
        }
    } else if !matches!(one_library, Err(FileIssue::Missing)) {
        report.add(Finding::new(
            Severity::Warning,
            "one_library_not_accessible",
            "The OneLibrary path could not be checked as a regular file inside the export.",
        ));
    }
    let (path, _) = match classic {
        Ok(found) => found,
        Err(reason) => {
            report.add(Finding::new(
                Severity::Error,
                if matches!(reason, FileIssue::Missing) {
                    "classic_catalog_missing"
                } else {
                    "classic_catalog_not_accessible"
                },
                "No accessible classic Device Library catalog was found; export a classic catalog to run this check.",
            ));
            return report;
        }
    };
    let Some(bytes) = read_catalog(&path, &mut report) else {
        return report;
    };
    let Ok(pdb) = Pdb::new(&bytes) else {
        report.add(Finding::new(
            Severity::Error,
            "classic_catalog_invalid",
            "The classic catalog is not readable as DeviceSQL; re-export it from rekordbox.",
        ));
        return report;
    };
    if !complete_catalog(&bytes, &pdb) {
        report.add(Finding::new(
            Severity::Error,
            "classic_catalog_incomplete",
            "The classic catalog has an incomplete page or table directory; re-export it from rekordbox.",
        ));
        return report;
    }
    let library = Library::from_pdb(&pdb);
    report.classic_inspected = true;
    check_library(root, &library, &mut report);
    // The joined library preserves ordered entries but discards entries whose
    // playlist is missing. Inspect those raw rows separately.
    for entry in pdb.rows::<PlaylistEntryRow>() {
        if !library.playlists.contains_key(&entry.playlist_id) {
            let mut issue = Finding::new(
                Severity::Warning,
                "playlist_missing",
                "An entry names a playlist missing from the catalog; re-export the affected playlist.",
            );
            issue.playlist_id = Some(entry.playlist_id);
            issue.track_id = Some(entry.track_id);
            report.add(issue);
        }
    }
    report
}

/// Read-only OneLibrary (`exportLibrary.db`) access.
///
/// OneLibrary (rekordbox 7.2.5+, formerly Device Library Plus) is a SQLCipher 4
/// database with default cipher settings and one passphrase shared by every
/// export; it is the only catalog CDJ-3000X, XDJ-AZ, Opus Quad and Omnis-Duo
/// read. Behind the `onelibrary` feature because it compiles SQLCipher and a
/// vendored OpenSSL into the binary.
#[cfg(feature = "onelibrary")]
mod one_library {
    use std::path::Path;

    use rusqlite::{Connection, OpenFlags};

    /// The OneLibrary passphrase, stored shifted up by one byte as the GPL-3.0
    /// `rbox` crate (Dylan Jones) stores it, so it is not a plain string in the
    /// binary.
    const SHIFTED_KEY: &[u8] = b"s9heeos5l958941bs7dr{cll1fm7rzunc4usccy916kn85wf{75j6p9gosrszrmt";

    pub(super) struct Summary {
        pub(super) tracks: usize,
        pub(super) playlists: usize,
        pub(super) paths: Vec<String>,
    }

    /// Open read-only and query-only, so the stick is never written.
    pub(super) fn inspect(path: &Path) -> rusqlite::Result<Summary> {
        let connection = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        let key: String = SHIFTED_KEY
            .iter()
            .map(|&byte| char::from(byte.wrapping_sub(1)))
            .collect();
        connection.pragma_update(None, "key", &key)?;
        connection.pragma_update(None, "query_only", true)?;
        let tracks = count(&connection, "SELECT count(*) FROM content")?;
        let playlists = count(&connection, "SELECT count(*) FROM playlist")?;
        let mut statement = connection.prepare("SELECT path FROM content ORDER BY content_id")?;
        let paths = statement
            .query_map([], |row| row.get::<_, String>(0))?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        Ok(Summary {
            tracks,
            playlists,
            paths,
        })
    }

    fn count(connection: &Connection, sql: &str) -> rusqlite::Result<usize> {
        let rows: i64 = connection.query_row(sql, [], |row| row.get(0))?;
        Ok(usize::try_from(rows).unwrap_or(0))
    }
}

#[cfg(feature = "onelibrary")]
fn check_one_library(root: &Path, path: &Path, report: &mut Report) {
    let Ok(summary) = one_library::inspect(path) else {
        report.add(Finding::new(
            Severity::Warning,
            "one_library_unreadable",
            "OneLibrary could not be opened read-only as a rekordbox database; re-export it from rekordbox 7.",
        ));
        return;
    };
    report.one_library_inspected = true;
    report.one_library_tracks = summary.tracks;
    report.one_library_playlists = summary.playlists;
    if summary.tracks == 0 {
        report.add(Finding::new(
            Severity::Warning,
            "one_library_empty",
            "OneLibrary lists no tracks.",
        ));
    }
    for file in &summary.paths {
        let mut issue = match relative_path(file) {
            Ok(relative) if local_file(root, relative).is_ok() => continue,
            Ok(relative) => {
                let mut issue = Finding::new(
                    Severity::Warning,
                    "one_library_track_missing",
                    "A OneLibrary track file is missing or is not a regular file inside the export.",
                );
                issue.relative_path = Some(relative);
                issue
            }
            Err(_) => Finding::new(
                Severity::Warning,
                "one_library_unsafe_path",
                "A OneLibrary track path is not a safe path inside the export.",
            ),
        };
        if issue.relative_path.is_none() {
            issue.relative_path = Some(file.as_str());
        }
        report.add(issue);
    }
}

fn read_catalog(path: &Path, report: &mut Report) -> Option<Vec<u8>> {
    match read_bounded(path, CATALOG_BYTES) {
        Ok(bytes) => Some(bytes),
        Err(reason) => {
            let (code, message) = if matches!(reason, FileIssue::TooLarge) {
                (
                    "classic_catalog_too_large",
                    "The classic catalog exceeds the 128 MiB inspection limit.",
                )
            } else {
                (
                    "classic_catalog_unreadable",
                    "The classic catalog could not be read.",
                )
            };
            report.add(Finding::new(Severity::Error, code, message));
            None
        }
    }
}

fn complete_catalog(bytes: &[u8], pdb: &Pdb<'_>) -> bool {
    bytes.len().is_multiple_of(4096)
        && bytes
            .get(8..12)
            .and_then(|field| <[u8; 4]>::try_from(field).ok())
            .map(u32::from_le_bytes)
            .and_then(|n| usize::try_from(n).ok())
            == Some(pdb.tables().len())
}

fn check_library(root: &Path, library: &Library, report: &mut Report) {
    report.tracks = library.tracks.len();
    report.playlists = library.playlists.values().filter(|p| !p.is_folder).count();
    if library.tracks.is_empty() {
        report.add(Finding::new(
            Severity::Warning,
            "classic_catalog_empty",
            "The classic catalog lists no tracks.",
        ));
    }
    check_playlists(library, report);
    let mut budget = ANALYSIS_TOTAL_BYTES;
    for (&id, track) in &library.tracks {
        let (path, result) = match relative_path(&track.file_path) {
            Ok(path) => (
                Some(path),
                local_file(root, path).and_then(|(file, metadata)| {
                    if metadata.len() == 0 {
                        Ok(false)
                    } else {
                        File::open(file).map(|_| true).map_err(FileIssue::from)
                    }
                }),
            ),
            Err(reason) => (None, Err(reason)),
        };
        let pair = match result {
            Ok(true) => None,
            Ok(false) => Some((
                "audio_empty",
                "The audio file is empty; copy a working source file.",
            )),
            Err(FileIssue::Missing) => Some((
                "audio_missing",
                "The audio file was not found at its catalog path; copy or re-export it.",
            )),
            Err(FileIssue::UnsafePath) => Some((
                "audio_unsafe_path",
                "The audio path is not a safe local export path; re-export the track.",
            )),
            Err(_) => Some((
                "audio_unreadable",
                "The audio path is not a readable regular file; check the drive and re-export it.",
            )),
        };
        if let Some((code, message)) = pair {
            let mut issue = Finding::new(Severity::Error, code, message);
            issue.relative_path = path;
            issue.track_id = Some(id);
            report.add(issue);
        }

        let Some(path) = relative_path(&track.analyze_path).ok() else {
            let (code, message) = if track.analyze_path.is_empty() {
                (
                    "analysis_not_referenced",
                    "No analysis file is referenced; waveform or cue data may be absent.",
                )
            } else {
                (
                    "analysis_unsafe_path",
                    "The analysis path is not a safe local export path; re-export the track.",
                )
            };
            let mut issue = Finding::new(Severity::Warning, code, message);
            issue.track_id = Some(id);
            report.add(issue);
            continue;
        };
        check_analysis_file(root, path, id, true, &mut budget, report);
        // Extended analysis is optional and differs by player/export version.
        if report.analysis_validation_requested
            && let Some(ext) = track.analyze_ext_path()
            && let Ok(ext) = relative_path(&ext)
            && ext != path
        {
            check_analysis_file(root, ext, id, false, &mut budget, report);
        }
    }
}

fn check_playlists(library: &Library, report: &mut Report) {
    let mut linked = BTreeSet::new();
    for (&id, node) in &library.playlists {
        if node.parent_id != 0
            && !library
                .playlists
                .get(&node.parent_id)
                .is_some_and(|p| p.is_folder)
        {
            let mut issue = Finding::new(
                Severity::Warning,
                "playlist_parent_missing",
                "The playlist parent is missing or not a folder; re-export this playlist.",
            );
            issue.playlist_id = Some(id);
            report.add(issue);
        }
        for (index, &track_id) in node.track_ids.iter().enumerate() {
            if !library.tracks.contains_key(&track_id) {
                let mut issue = Finding::new(
                    Severity::Warning,
                    "playlist_track_missing",
                    "This playlist position references a missing track; re-export the playlist.",
                );
                issue.track_id = Some(track_id);
                issue.playlist_id = Some(id);
                issue.position = Some(index + 1);
                report.add(issue);
            }
        }
        let mut chain = BTreeSet::new();
        let mut current = id;
        while current != 0 && !linked.contains(&current) {
            let Some(node) = library.playlists.get(&current) else {
                break;
            };
            if !chain.insert(current) {
                let mut issue = Finding::new(
                    Severity::Warning,
                    "playlist_folder_cycle",
                    "This playlist folder hierarchy loops instead of reaching the root; re-export the folders.",
                );
                issue.playlist_id = Some(current);
                report.add(issue);
                break;
            }
            current = node.parent_id;
        }
        linked.append(&mut chain);
    }
}

fn check_analysis_file(
    root: &Path,
    path: &str,
    id: u32,
    required: bool,
    budget: &mut u64,
    report: &mut Report,
) {
    let pair = match local_file(root, path) {
        Ok((file, metadata)) => {
            if report.analysis_validation_requested {
                validate_analysis_file(&file, metadata.len(), budget, report)
            } else if metadata.len() == 0 || File::open(file).is_err() {
                Some((
                    "analysis_unreadable",
                    "The analysis file is empty or unreadable; reanalyze or re-export the track.",
                ))
            } else {
                None
            }
        }
        Err(FileIssue::Missing) if required => Some((
            "analysis_missing",
            "The analysis file is missing; waveform or cue data may be absent.",
        )),
        Err(FileIssue::Missing) => None,
        Err(_) => Some((
            "analysis_unreadable",
            "The analysis path is not a readable regular file inside the export.",
        )),
    };
    if let Some((code, message)) = pair {
        let mut issue = Finding::new(Severity::Warning, code, message);
        issue.track_id = Some(id);
        issue.relative_path = Some(path);
        report.add(issue);
    }
}

fn validate_analysis_file(
    file: &Path,
    bytes_on_disk: u64,
    budget: &mut u64,
    report: &mut Report,
) -> Option<(&'static str, &'static str)> {
    if bytes_on_disk > ANALYSIS_BYTES {
        return Some((
            "analysis_too_large",
            "ANLZ framing was not checked because the file exceeds 16 MiB.",
        ));
    }
    // Debit the amount read (or attempted); never use a changing file's length
    // to grant additional analysis bytes.
    if bytes_on_disk.saturating_add(1) > *budget {
        if report.analysis_validation_budget_exhausted {
            return None;
        }
        report.analysis_validation_budget_exhausted = true;
        return Some((
            "analysis_budget_exhausted",
            "The 512 MiB ANLZ read budget was reached; some analysis framing was not checked.",
        ));
    }
    let Ok(bytes) = read_bounded(file, bytes_on_disk) else {
        *budget -= bytes_on_disk + 1;
        return Some((
            "analysis_unreadable",
            "The analysis file could not be read reliably; check the drive and re-export the track.",
        ));
    };
    *budget -= u64::try_from(bytes.len()).unwrap_or(bytes_on_disk);
    (!valid_analysis_framing(&bytes)).then_some((
        "analysis_invalid",
        "ANLZ container or tag framing is incomplete or invalid; reanalyze or re-export the track.",
    ))
}

fn valid_analysis_framing(bytes: &[u8]) -> bool {
    fn lengths(header: &[u8]) -> Option<(usize, usize)> {
        let read = |offset| {
            let field = <[u8; 4]>::try_from(header.get(offset..offset + 4)?).ok()?;
            usize::try_from(u32::from_be_bytes(field)).ok()
        };
        Some((read(4)?, read(8)?))
    }
    let Some((header, declared)) = lengths(bytes) else {
        return false;
    };
    let end = if declared == 0 { bytes.len() } else { declared };
    if !bytes.starts_with(b"PMAI") || header < 12 || header > end || end > bytes.len() {
        return false;
    }
    let mut offset = header;
    while offset < end {
        let Some((header, total)) = bytes.get(offset..end).and_then(lengths) else {
            return false;
        };
        if header < 12 || total < header || total > end - offset {
            return false;
        }
        offset += total;
    }
    true
}

/// Write `report` as the `doctor --json` bytes: pretty-printed JSON and a
/// trailing newline. The CLI and the desktop both use this, so a saved report
/// is byte-identical to the CLI output.
///
/// # Errors
/// Serialising or writing fails.
pub fn write_json(mut writer: impl Write, report: &Report) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut writer, report)?;
    writeln!(writer)
}

/// Run `doctor`: print the report and fail when it holds a blocking finding.
///
/// # Errors
/// Writing the report fails, or the export check did not pass.
pub fn run(args: &Args) -> Result<(), BoxedError> {
    let report = check(&args.root, args.check_analysis);
    let mut out = io::stdout().lock();
    if args.json {
        write_json(&mut out, &report)?;
    } else {
        writeln!(
            out,
            "{:?}: inspected classic catalog: {}, {} tracks, {} playlists",
            report.format, report.classic_inspected, report.tracks, report.playlists,
        )?;
        if report.one_library_inspected {
            writeln!(
                out,
                "OneLibrary: {} tracks, {} playlists",
                report.one_library_tracks, report.one_library_playlists,
            )?;
        }
        for item in &report.findings {
            writeln!(
                out,
                "{} [{}]{}{}{}{}: {}",
                match item.severity {
                    Severity::Error => "error",
                    Severity::Warning => "warning",
                    Severity::Info => "info",
                },
                item.code,
                format_field(item.track_id, " track "),
                format_field(item.playlist_id, " playlist "),
                format_field(item.position, " position "),
                format_field(item.relative_path.as_deref().map(str::escape_debug), " "),
                item.message,
            )?;
        }
        writeln!(
            out,
            "{} errors, {} warnings; {} additional findings omitted.",
            report.counts.errors, report.counts.warnings, report.counts.omitted_findings
        )?;
    }
    out.flush()?;
    if report.blocking() {
        return Err(io::Error::other("USB export check did not pass; see the report").into());
    }
    Ok(())
}

fn format_field(item: Option<impl std::fmt::Display>, label: &str) -> String {
    item.map_or_else(String::new, |value| format!("{label}{value}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use prolink_rekordbox::{Playlist, Track};

    #[test]
    fn device_paths_are_relative_to_the_export_root() {
        assert_eq!(
            relative_path("/Contents/Étage/café mix.wav").ok(),
            Some("Contents/Étage/café mix.wav")
        );
        for path in [
            "",
            "/",
            "C:/Music/track.wav",
            "//host/share/track.wav",
            "Contents/../track.wav",
            "Contents//track.wav",
            r"Contents\track.wav",
        ] {
            assert!(relative_path(path).is_err(), "{path}");
        }
    }

    #[cfg(windows)]
    #[test]
    fn windows_rejects_reserved_components_without_opening_them() {
        for path in [
            "Contents/Con.wav",
            "Contents/PRN",
            "Contents/NUL.zip",
            "Contents/LPT¹.n",
            "Contents/COM3",
            "Contents/odd.",
            "Contents/odd ",
        ] {
            assert!(relative_path(path).is_err(), "{path}");
        }
        assert!(relative_path("Contents/volume 2/COM example.wav").is_ok());
    }

    #[test]
    fn ordered_playlist_positions_keep_repeated_track_ids() {
        let library = Library {
            tracks: [
                (
                    1,
                    Track {
                        id: 1,
                        ..Track::default()
                    },
                ),
                (
                    2,
                    Track {
                        id: 2,
                        ..Track::default()
                    },
                ),
            ]
            .into(),
            playlists: [(
                5,
                Playlist {
                    id: 5,
                    name: "Étage".into(),
                    track_ids: vec![2, 2, 7, 1, 7],
                    ..Playlist::default()
                },
            )]
            .into(),
            ..Library::default()
        };
        let mut report = Report::new(false);
        check_playlists(&library, &mut report);
        let dangling: Vec<_> = report
            .findings
            .iter()
            .map(|f| (f.code, f.track_id, f.playlist_id, f.position))
            .collect();
        assert_eq!(
            dangling,
            [
                ("playlist_track_missing", Some(7), Some(5), Some(3)),
                ("playlist_track_missing", Some(7), Some(5), Some(5)),
            ]
        );
        assert_eq!(
            library
                .playlist_tracks(5)
                .iter()
                .map(|track| track.id)
                .collect::<Vec<_>>(),
            [2, 2, 1]
        );
    }

    #[test]
    fn verifies_only_anlz_framing_and_tolerates_declared_trailing_slack() {
        let mut bytes =
            b"PMAI\x00\x00\x00\x0c\x00\x00\x00\x18FUTR\x00\x00\x00\x0c\x00\x00\x00\x0c".to_vec();
        assert!(valid_analysis_framing(&bytes));
        assert!(
            bytes
                .get(..23)
                .is_some_and(|truncated| !valid_analysis_framing(truncated))
        );
        bytes.extend(b"slack");
        assert!(valid_analysis_framing(&bytes));
    }

    #[test]
    fn findings_keep_counts_when_report_is_capped() {
        let mut report = Report::new(false);
        for _ in 0..MAX_FINDINGS + 2 {
            report.add(Finding::new(Severity::Error, "test_error", "Fixture"));
        }
        assert_eq!(report.findings.len(), MAX_FINDINGS);
        assert_eq!(report.counts.errors, MAX_FINDINGS + 2);
        assert_eq!(report.counts.omitted_findings, 2);
    }
}
