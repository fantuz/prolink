<!-- SPDX-License-Identifier: GPL-3.0-only -->

# Check a USB export before sharing it

Run `prolink doctor <export-root> --check-analysis` on macOS or Linux, or
`prolink-offline.exe doctor <export-root> --check-analysis` on Windows. Select
the mounted root or a local copy that contains the `PIONEER` folder. Check a
stable export: do not run while rekordbox is updating or removing files.

- **Errors** report a missing or unreadable classic catalog, or references to
  audio the checker could not open as a readable, nonempty file beneath the
  export. This checks file access, not audio codecs, file contents or player
  support.
- **Warnings** include broken playlist references and missing analysis sidecars.
  These can affect navigation, waveforms, cue points or other deck features
  without necessarily blocking playback. With `--check-analysis`, the
  checker also validates ANLZ container and tag framing, not every typed
  tag's meaning. Analysis reads have per-file and total bounds.
- **OneLibrary** is detected at `PIONEER/rekordbox/exportLibrary.db`. Builds
  with the `onelibrary` feature also try to read it without writing to it.
  They count tracks and playlists and check that track paths resolve to
  regular files inside the export. A warning reports unreadable catalogs,
  empty track lists, missing files or unsafe paths. Other builds check
  only for the filename. Neither check compares the two catalogs.

## Automation

Use `--json` for a report on stdout. Exit 0 means the classic catalog was
inspected and produced no errors; warnings can remain. Exit 1 means it could
not be inspected or at least one error was found. Parse the JSON in either
case. A OneLibrary-only export still exits 1 even when its inspection
succeeds. Exit 2 indicates a command-line usage error.

The report has `schema_version: 1`, `format` (`classic`, `one_library`,
`both`, or `none`), `classic_inspected`, `one_library_detected`, numeric
`tracks` and `playlists` counts, and analysis validation flags. Each finding
contains `severity`, a machine-readable `code`, and a human-readable
`message`. Depending on the finding, it can also include a track ID,
playlist ID, one-based playlist position, or export-relative path. Use
`counts` for aggregate totals: `findings` contains at most the first 500
individually reported problems and notices. `counts.omitted_findings` shows
how many were not itemized. Consumers should tolerate added finding codes
and optional fields. Inspect reports before sharing; relative filenames can
identify tracks. A `one_library_track_missing` warning can include a checked
relative path. A `one_library_unsafe_path` warning omits the rejected path.

The `tracks` and `playlists` fields count classic records. Read
`one_library_tracks` and `one_library_playlists` separately and only when
`one_library_inspected` is true. These three additional fields may be absent
in older schema 1 reports. Zero counts with a false inspection flag provide
no evidence of an empty catalog. An unsuccessful read gives a
`one_library_unreadable` warning.

References: [AlphaTheta OneLibrary FAQ](https://rekordbox.com/en/support/faq/onelibrary-7/),
[Deep Symmetry’s database export notes](https://djl-analysis.deepsymmetry.org/rekordbox-export-analysis/exports.html),
and [ANLZ notes](https://djl-analysis.deepsymmetry.org/rekordbox-export-analysis/anlz.html).
