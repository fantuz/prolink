// SPDX-License-Identifier: GPL-3.0-only

//! The export check: run the offline doctor in-process and save its report.

use std::fs::OpenOptions;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use prolink_cli::doctor::{self, Report};

/// The suggested name when saving a report, as in the Tk application.
pub(crate) const DEFAULT_REPORT_NAME: &str = "prolink-export-report.json";

/// Inspect the export under `root` without modifying it.
pub(crate) fn run_check(root: &Path, analysis: bool) -> Report {
    doctor::check(root, analysis)
}

/// Save `report` to a new file at `path`, as the same bytes
/// `prolink-offline doctor --json` prints. An existing file is never touched.
///
/// # Errors
/// [`io::ErrorKind::AlreadyExists`] when `path` exists, or any other failure
/// to create or write the file.
pub(crate) fn save_report(path: &Path, report: &Report) -> io::Result<()> {
    let file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let mut writer = BufWriter::new(file);
    doctor::write_json(&mut writer, report)?;
    writer.flush()
}

/// Whether the export must not be shared: any error finding, or no classic
/// catalog was inspected.
#[allow(dead_code, reason = "consumed by the share screen in a later task")]
pub(crate) const fn blocking(report: &Report) -> bool {
    report.blocking()
}

/// What to tell the user when saving failed.
pub(crate) fn save_failure(error: &io::Error) -> String {
    if error.kind() == io::ErrorKind::AlreadyExists {
        "A file with that name already exists; choose another name.".to_owned()
    } else {
        crate::text::clean(
            &format!("Could not save the report: {error}"),
            crate::text::LABEL_LIMIT,
        )
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use std::fs;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    /// A scratch directory removed on drop.
    struct Scratch(PathBuf);

    impl Scratch {
        fn new() -> Self {
            static NEXT: AtomicU32 = AtomicU32::new(0);
            let path = std::env::temp_dir().join(format!(
                "prolink-desktop-check-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            fs::create_dir_all(&path).unwrap();
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// An export root holding the upstream fixture catalog, when it ships.
    fn export() -> Scratch {
        let scratch = Scratch::new();
        let rekordbox = scratch.0.join("PIONEER/rekordbox");
        fs::create_dir_all(&rekordbox).unwrap();
        let catalog = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdata/export.pdb");
        if catalog.exists() {
            fs::copy(&catalog, rekordbox.join("export.pdb")).unwrap();
        }
        scratch
    }

    #[test]
    fn saved_json_equals_cli_json() {
        let export = export();
        for analysis in [false, true] {
            let report = run_check(&export.0, analysis);
            let mut expected = Vec::new();
            doctor::write_json(&mut expected, &report).unwrap();
            let target = export.0.join(format!("report-{analysis}.json"));
            save_report(&target, &report).unwrap();
            let saved = fs::read(&target).unwrap();
            assert_eq!(saved, expected, "analysis={analysis}");
            assert!(saved.ends_with(b"}\n"), "pretty JSON and one newline");
            // The CLI side of the byte identity (raw stdout against
            // `write_json`) is `library_check_matches_the_cli_json`.
        }
    }

    #[test]
    fn save_never_overwrites() {
        let scratch = Scratch::new();
        let report = run_check(&scratch.0, false);
        let target = scratch.0.join("report.json");
        save_report(&target, &report).unwrap();
        let first = fs::read(&target).unwrap();
        let error = save_report(&target, &report).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::AlreadyExists);
        assert_eq!(fs::read(&target).unwrap(), first);
        assert!(save_failure(&error).contains("already exists"));
        // An existing foreign file is left alone too.
        let other = scratch.0.join("audio.wav");
        fs::write(&other, b"audio").unwrap();
        assert!(save_report(&other, &report).is_err());
        assert_eq!(fs::read(&other).unwrap(), b"audio");
    }

    #[test]
    fn missing_pioneer_is_reported_not_panicked() {
        let scratch = Scratch::new();
        let report = run_check(&scratch.0, false);
        assert_eq!(report.format(), doctor::Format::None);
        assert!(!report.classic_inspected());
        assert!(blocking(&report));
        assert!(
            report
                .findings()
                .iter()
                .any(|finding| finding.severity == doctor::Severity::Error)
        );
    }

    #[test]
    fn a_missing_root_is_blocking_too() {
        let scratch = Scratch::new();
        let report = run_check(&scratch.0.join("absent"), true);
        assert!(blocking(&report));
    }
}
