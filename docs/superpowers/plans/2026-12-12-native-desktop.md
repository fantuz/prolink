# Native Prolink Desktop (PR1: alongside Tk) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** A native Rust Prolink Desktop (`prolink-desktop`) at feature parity with
the Tk app. It adds live deck tiles, ships native installers for six targets as
CI artifacts, and leaves the Tk release untouched.

**Architecture:** A hybrid. Read-only work runs in-process:
- adapters, through a shared `prolink::adapters` module;
- listening, through `Discovery` and `Monitor::start`, which transmits nothing;
- the export check and Test Deck, through a new `prolink_cli` library target.

Sharing stays a supervised `prolink serve --usb … --stop-on-stdin-eof` child
process. The UI is eframe/egui on all three operating systems. A worker thread
owns a tokio runtime, and the UI and worker talk through command and event
channels.

**Tech Stack:** Rust 1.97 (edition 2024), eframe/egui, tokio, `rfd` (native
file dialogs, `xdg-portal` backend on Linux), serde_json. Packaging uses NSIS
(existing `.nsi`), `hdiutil`, `dpkg-deb`, and GitHub Actions.

**Spec:** `docs/superpowers/specs/2026-12-12-native-desktop-design.md`

## Global Constraints

- Workspace lints apply to the new crate: `unsafe_code = "forbid"`, clippy
  `all` + `pedantic` + `cargo`, and `-D warnings` in CI. No `unwrap`,
  `expect`, indexing or `as` casts outside tests.
- `rust-version.workspace = true`; GPL-3.0-only. `cargo deny` must pass, and
  any new licence needs a crate-scoped exception in `deny.toml`.
- Find decks never transmits: no `VirtualCdj`, no `send_to` on that path.
- The sharing child's stdin is the supervision pipe and stays open until stop
  or GUI exit. Dropping the GUI closes it.
- The helper version must match: `prolink --version` must equal
  `prolink <VERSION>` before sharing.
- Labels from peers or exports go through `text::clean` (printable only,
  capped at 512 chars, or 120 for adapter names).
- A saved JSON report never overwrites an existing file
  (`OpenOptions::create_new`).
- The `prolink-offline` binary and the CLI ZIPs gain no GUI dependencies.
- Everything builds and tests in GitHub Actions. There is no local MSVC or
  Python.
- PR1 publishes no release assets. Desktop-native packages are CI artifacts
  only.
- Windows: static CRT for `prolink-desktop.exe`, checked like OpenTheremin's
  `verify-windows-static-crt.ps1`.

## Review Focus

1. **The adapter disappears or changes address while monitoring.** The
   listener stops and shows "adapter changed: refresh". It never keeps
   running on a changed route and never silently re-routes.
2. **Deck names with control characters, RTL marks or 200+ chars** show cleaned
   and capped, and the layout doesn't break. Test in Task 3 (`clean`) and
   Task 4 (tile label).
3. **The GUI window closes mid-share.** The child gets EOF on stdin and still
   reports, or attempts, its eject. The GUI doesn't kill it first. Test in
   Task 6.
4. **The export folder holds no PIONEER folder, is a OneLibrary-only export,
   or is on a network drive.** The check reports the same findings the CLI
   does, and Share refuses a blocking finding before spawning. Test in Tasks 5
   and 6.
5. **Two sessions at once.** Starting Monitor while sharing, or sharing while
   monitoring, is refused in the UI with "Stop listening first", as in Tk.
   Test in Task 6.

---

## File structure

```
crates/prolink/src/adapters.rs        NEW  shared adapter rules (Permissive | StrictWired)
crates/prolink/src/lib.rs             MOD  pub mod adapters
crates/prolink/src/error.rs           MOD  Error::NoEligibleAdapter
crates/prolink-cli/Cargo.toml         MOD  [lib] name = "prolink_cli"
crates/prolink-cli/src/lib.rs         NEW  pub mod doctor, share_lines, test_deck(live)
crates/prolink-cli/src/share_lines.rs NEW  READY / EJECTED / EJECT_TIMEOUT contract
crates/prolink-cli/src/doctor.rs      MOD  pub fn check, pub Report
crates/prolink-cli/src/test_deck.rs   MOD  pub Request, pub async fn probe
crates/prolink-cli/src/main.rs        MOD  use lib modules; choose_interface → adapters
crates/prolink-cli/src/offline_main.rs MOD use lib doctor
crates/prolink-desktop/               NEW  crate
  Cargo.toml
  src/main.rs        args (--role, --version, --helper-dir), eframe launch
  src/app.rs         role chooser, tabs, Test Deck window, event pump
  src/worker.rs      Command / Event, tokio runtime thread
  src/text.rs        clean()
  src/listen.rs      scan + live tiles + fallback + firewall hint
  src/check.rs       export check, save JSON
  src/share.rs       helper discovery, version check, child supervision
  src/test_deck.rs   Test Deck worker side
  src/views/{find,check,share,test_deck}.rs   pure egui drawing
packaging/desktop-native/linux-deb.sh       NEW
packaging/desktop-native/macos-dmg.sh       NEW
packaging/desktop-native/windows-setup.ps1  NEW (drives existing packaging/desktop/prolink.nsi)
packaging/desktop-native/verify-windows-static-crt.ps1 NEW
.github/workflows/desktop-native.yml        NEW
docs/DESKTOP.md, packaging/README.md, README.md, CHANGELOG.md  MOD
```

---

### Task 1: Shared adapter rules in `prolink::adapters`

**Files:**
- Create: `crates/prolink/src/adapters.rs`
- Modify: `crates/prolink/src/lib.rs`, `crates/prolink/src/error.rs`, `crates/prolink-cli/src/main.rs` (both `choose_interface`s, `list_interfaces`)

**Interfaces:**
- Produces:
  - `pub enum Policy { Permissive, StrictWired }`
  - `pub fn eligible(policy: Policy) -> Result<Vec<Interface>>`: under
    `StrictWired`, only physical Ethernet with carrier, excluding names that
    have more than one IPv4. Windows is always strict
    (`require_wired_link`).
  - `pub fn choose(name: Option<&str>, policy: Policy) -> Result<Interface>`
  - `pub fn diagnose(policy: Policy) -> Option<&'static str>`: the
    empty-list explanation. Strings copied from Tk `adapters(diagnose=True)`:
    "No active wired Ethernet adapter. Connect to the dedicated DJ switch and
    refresh.", "Wired adapter has several IPv4 addresses. Choose an
    unambiguous adapter.", "Wired Ethernet found, but it has no usable IPv4
    address.", and on Windows "No eligible Windows LINK address. Check for an
    active physical adapter with a 169.254.x.x/16 address and strong-host
    networking."
  - `Error::NoEligibleAdapter { reason: String }`.
  - Linux reads a sysfs root passed to an internal
    `fn wired_names_in(root: &Path) -> BTreeSet<String>`, so tests use
    fixtures: entry has `device/`, has neither `wireless/` nor `phy80211/`,
    `type` == "1", `carrier` == "1".
  - macOS parses `/sbin/ifconfig -a` with an internal
    `fn wired_names_from_ifconfig(text: &str) -> BTreeSet<String>`: an `enN:`
    block with a `media:` line matching `base[0-9a-z-]*` and
    `status: active`.

- [ ] **Step 1: Write failing tests** in `adapters.rs`:
  - `sysfs_keeps_wired_ethernet_with_carrier`: fixture dirs `eth0` (device,
    type 1, carrier 1) → kept; `wlan0` (device, wireless/) → dropped; `eth1`
    (carrier 0) → dropped; `veth0` (no device/) → dropped.
  - `ifconfig_keeps_active_wired_media_only`: sample text with `en0`
    (`media: autoselect (1000baseT <full-duplex>)`, `status: active`) → kept;
    `en1` (`IEEE 802.11`) → dropped; `en5` (`status: inactive`) → dropped.
  - `a_name_with_two_ipv4s_is_not_strictly_eligible`: pure helper
    `fn unambiguous(rows: Vec<Interface>) -> Vec<Interface>`.
- [ ] **Step 2: Run them; expect failures.** Push and read the CI result, or
  run `cargo test -p prolink adapters` on a machine with a linker.
- [ ] **Step 3: Implement `adapters.rs`.** Make the CLI's non-Windows
  `choose_interface` call `adapters::choose(name, Policy::Permissive)`, keeping
  its stderr note about 169.254. The Windows one calls
  `choose(name, Policy::StrictWired)`, and `list_interfaces` uses
  `eligible(Policy::StrictWired)` on Windows. CLI behaviour must not change
  (spec: CLI adapter behaviour unchanged).
- [ ] **Step 4: CI green** (fmt, clippy, test, Windows LINK scope).
- [ ] **Step 5: Commit** "Share adapter rules between CLI and Desktop".

### Task 2: `prolink_cli` library target (doctor, Test Deck, share lines)

**Files:**
- Modify: `crates/prolink-cli/Cargo.toml` (`[lib] name = "prolink_cli", path = "src/lib.rs"`), `src/doctor.rs`, `src/test_deck.rs`, `src/main.rs`, `src/offline_main.rs`
- Create: `crates/prolink-cli/src/lib.rs`, `crates/prolink-cli/src/share_lines.rs`

**Interfaces:**
- Produces:
  - `prolink_cli::doctor::check(root: &Path, check_analysis: bool) -> Report`
    (`Report: Serialize`, unchanged JSON shape).
  - `prolink_cli::doctor::REPORT_KEY: &str = "doctor"` (the envelope key the
    CLI already emits).
  - `#[cfg(feature = "live")] prolink_cli::test_deck::Request { export: PathBuf, search: Option<String>, playlist: Option<u32>, folder: Option<u32>, track: Option<u32> }`
  - `prolink_cli::test_deck::probe(request: Request) -> Result<serde_json::Value, BoxedError>`
    (the same object `run` prints today, under the same 25 s timeout).
  - `prolink_cli::share_lines::{READY, EJECTED, EJECT_TIMEOUT_PREFIX}` and
    `pub enum ShareLine { Ready, Ejected, EjectTimedOut { pending: u32 }, Other }`
    with `pub fn classify(line: &str) -> ShareLine`. The strings come from
    `main.rs:839/880/884`: `"press LINK on a CDJ; we should be listed as a source"`,
    `"media ejected; stopped"`,
    `"sharing stopped; waiting for deck eject timed out (pending mounts: N)"`.
  - `BoxedError` moves to `prolink_cli::BoxedError`.
  - Both binaries use the lib modules instead of `mod doctor;`.

- [ ] **Step 1: Write failing tests.**
  - `share_lines::classify_recognises_the_three_contract_lines`: each string →
    its variant, `pending: 3` parsed, and `"pending mounts: 0"` → `Other`
    (Tk requires 1–99999).
  - `doctor::check_matches_the_cli_json`: `serde_json::to_value(check(testdata_root, false))`
    equals the `doctor --json` envelope's inner object for `testdata/`.
- [ ] **Step 2: Run; expect failures.**
- [ ] **Step 3: Implement.** Move code and change visibility only. `main.rs`
  prints the `share_lines` constants (no literal duplicates remain;
  `grep -c '"media ejected; stopped"' main.rs` is 0 outside tests).
- [ ] **Step 4: CI green on all workflows.** The offline CLI must still build
  without `live`.
- [ ] **Step 5: Commit** "Expose doctor, Test Deck and the share-line contract as a library".

### Task 3: `prolink-desktop` crate skeleton, worker, text cleaning

**Files:**
- Create: `crates/prolink-desktop/Cargo.toml`, `src/main.rs`, `src/app.rs`, `src/worker.rs`, `src/text.rs`
- Modify: `deny.toml` (only if eframe pulls a new licence)

**Interfaces:**
- Consumes: Task 1 `adapters`, Task 2 `prolink_cli`.
- Produces:
  - `text::clean(value: &str, limit: usize) -> String`.
  - `worker::Command` enum: `RefreshAdapters`, `Scan(Interface)`,
    `StartMonitor(Interface)`, `StopMonitor`, `Check { root: PathBuf, analysis: bool }`,
    `StartShare(ShareRequest)`, `StopShare`, `TestDeck(test_deck::Request)`,
    `Shutdown`.
  - `worker::Event` enum: `Adapters(Result<Vec<Interface>, String>, Option<&'static str>)`,
    `Decks(Vec<DeckRow>)`, `Tile(DeckTile)`, `Listen(ListenStatus)`,
    `Checked(Result<serde_json::Value, String>)`, `Share(ShareStatus)`,
    `TestDeck(Result<serde_json::Value, String>)`.
  - `worker::spawn(ctx: egui::Context) -> (Sender<Command>, Receiver<Event>, JoinHandle<()>)`.
    It calls `ctx.request_repaint()` after every event.
  - CLI args (clap): `--role share|test-deck`, `--version` printing
    `prolink-desktop <VERSION>`, `--helper-dir <path>` (development only;
    refused when the exe sits beside a bundled `prolink`).
- Deps: `eframe` with `default-features = false`, features
  `["default_fonts", "glow", "wayland", "x11"]` (as OpenTheremin), `rfd` with
  `default-features = false` and `["xdg-portal", "tokio"]`, `tokio`, `tokio-util` (for
  `CancellationToken`), `serde_json`,
  `clap`, `prolink`, `prolink-cli` (lib, `live`).

- [ ] **Step 1: Write failing tests.**
  - `clean_strips_controls_and_caps`:
    `clean("A\u{7}B\u{202e}C", 512) == "A B C"`;
    `clean(&"x".repeat(600), 512).chars().count() == 512`.
  - `version_flag_prints_the_workspace_version`: `assert_cmd`-free. Parse the
    clap struct and assert that the version string equals
    `env!("CARGO_PKG_VERSION")`.
- [ ] **Step 2: Run; expect failures.**
- [ ] **Step 3: Implement.** The app shows the role chooser with the two cards
  and texts from Tk `RolePicker`: "Share / Monitor" / "Find decks, check an
  export, or share to a dedicated wired DJ network." and "Test Deck" / "Test
  an export with a simulated client on this computer only." The title is
  `Prolink Desktop <VERSION>`. Closing the window sends `Shutdown` and joins
  the worker.
- [ ] **Step 4: CI green.** Add the crate to `ci.yml`'s clippy/test matrix;
  Linux needs `libxkbcommon-dev libgl1-mesa-dev libwayland-dev libx11-dev` via
  apt in that job only.
- [ ] **Step 5: Commit** "Add the prolink-desktop crate".

### Task 4: Find decks — scan, live tiles, fallback, firewall hint

**Files:**
- Create: `crates/prolink-desktop/src/listen.rs`, `src/views/find.rs`

**Interfaces:**
- Consumes: `prolink::{Discovery, Monitor, MonitorEvent}`, `adapters::eligible(Policy::StrictWired)`.
- Produces:
  - `pub struct DeckRow { number: u8, name: String, address: Ipv4Addr, kind: &'static str, online: bool }`
  - `pub struct DeckTile { number: u8, bpm: Option<f64>, beat_in_bar: Option<u8>, beating: bool }`
  - `pub enum ListenStatus { Listening, Quiet { hint: &'static str }, Fallback { reason: String }, AdapterChanged, Stopped }`
  - `pub async fn scan(interface: Interface, seconds: u64) -> Result<Vec<DeckRow>>`
    with `seconds = 12` (Tk `SCAN_SECONDS`).
  - `pub async fn monitor(interface: Interface, events: Sender<Event>, stop: CancellationToken)`.
    It uses `Discovery::start` and `Monitor::start`, both of which transmit
    nothing.
  - The firewall hint fires once if no discovery datagram arrives within
    15 s: "No LINK traffic yet. Check the cable and switch, or allow Prolink
    Desktop in the system firewall if you dismissed its prompt."
  - Fallback: if `Monitor::start` errors, or the beat socket reports repeated
    failures, send `Listen(Fallback { reason })` and keep the discovery list.
  - Adapter watch: every 5 s, compare against `adapters::eligible`. If the
    adapter is gone or its IP changed, send `AdapterChanged` and stop without
    re-routing.
  - The view draws tiles in a grid: number, cleaned name (120 chars), BPM as
    `128.00`, beat dots 1–4, "quiet" when not beating.

- [ ] **Step 1: Write failing tests.**
  - `tile_from_beat_event`: build a `PlayerState` with a beat at 145.00 BPM,
    beat 3 → `DeckTile { bpm: Some(145.0), beat_in_bar: Some(3), beating: true }`.
  - `stopped_event_marks_the_tile_quiet`.
  - `listen_path_never_sends` (Review Focus): run `monitor` on loopback against
    an `Interface` for 127.0.0.1 for 1 s with a sniffer socket bound to
    50000/50001 using reuse. Assert that zero datagrams come from our process
    port. Skip with a message where loopback binding of those ports is denied.
  - `adapter_change_stops_without_rerouting` (Review Focus 1): feed the watcher
    a changed list → it emits `AdapterChanged` and nothing more.
  - `deck_label_is_cleaned` (Review Focus 2): a name with `\u{1b}[31m` and 200
    chars → cleaned and capped at 120.
- [ ] **Step 2: Run; expect failures.**
- [ ] **Step 3: Implement** `listen.rs` and `views/find.rs`. Buttons: "Refresh
  adapters", "Scan once", "Monitor decks", "Stop listening". The step text is
  "1. Select the Ethernet adapter connected to your DJ switch.", as in Tk.
- [ ] **Step 4: CI green.**
- [ ] **Step 5: Commit** "Desktop: find decks with live beat tiles".

### Task 5: Check USB export

**Files:**
- Create: `crates/prolink-desktop/src/check.rs`, `src/views/check.rs`

**Interfaces:**
- Consumes: `prolink_cli::doctor::check`.
- Produces:
  - `pub fn run_check(root: &Path, analysis: bool) -> serde_json::Value`,
    wrapped in the same `{"schema_version":…, "doctor":…}` envelope the CLI
    emits, so saved files match.
  - `pub fn save_report(path: &Path, report: &serde_json::Value) -> io::Result<()>`
    using `create_new`.
  - `pub fn blocking(report: &serde_json::Value) -> bool`: true when any
    finding has `severity == "error"`. Share uses it.

- [ ] **Step 1: Write failing tests.**
  - `saved_json_equals_cli_json` against `testdata/`.
  - `save_never_overwrites`: the second save to the same path → `ErrorKind::AlreadyExists`.
  - `missing_pioneer_is_reported_not_panicked` (Review Focus 4): an empty temp
    dir → the report has format `none` and `blocking == true`.
- [ ] **Step 2: Run; expect failures.**
- [ ] **Step 3: Implement.** The view has "Choose folder…" (`rfd` folder
  picker), "Also check analysis file structure", "Check export" and "Save
  JSON…". Its header is "Inspect an export without editing it or contacting
  decks."
- [ ] **Step 4: CI green.**
- [ ] **Step 5: Commit** "Desktop: check a USB export".

### Task 6: Share export (supervised helper)

**Files:**
- Create: `crates/prolink-desktop/src/share.rs`, `src/views/share.rs`

**Interfaces:**
- Consumes: `share_lines::classify`, `check::blocking`, `adapters::choose(Some(name), Policy::StrictWired)`.
- Produces:
  - `pub struct ShareRequest { interface: String, root: PathBuf, preferred: Option<u8>, cdj3000: bool }`
  - `pub fn helper_path(helper_dir: Option<&Path>) -> io::Result<PathBuf>`.
    Bundled locations: beside the exe on Windows and Linux, and
    `Contents/MacOS/prolink` on macOS.
  - `pub fn verify_helper(path: &Path) -> Result<(), String>`: runs
    `--version` with a 5 s timeout and expects exactly `prolink <VERSION>`.
  - `pub fn share_args(req: &ShareRequest) -> Vec<OsString>`:
    `--interface <name> serve --usb <root> --stop-on-stdin-eof`, plus
    `--number <n>` when preferred, plus `--generation 0x64` when `cdj3000`.
    Match the flags Tk's `share_args` passes; read `prolink_desktop.py:346`.
  - `pub enum ShareStatus { Starting, Sharing, Ejected, EjectTimedOut { pending: u32 }, Failed(String), Stopped }`
  - `pub struct Supervisor`, with `start(req) -> Result<Self>`,
    `stop(&mut self)` (closes stdin) and `Drop` (closes stdin, then waits up
    to 30 s for the child before returning; never kills first). stdout and
    stderr are read with a 2 MiB cap, as in Tk `OUTPUT_LIMIT`.
  - UI rule: "Start sharing…" is disabled while monitoring, with the text
    "Stop listening first". "Monitor decks" is disabled while sharing.

- [ ] **Step 1: Write failing tests.**
  - `share_args_match_tk`: for a request with preferred 2 and cdj3000, the
    exact argv vector.
  - `version_mismatch_is_refused`: a fake helper script printing
    `prolink 0.0.1` → `Err`.
  - `closing_the_gui_lets_the_helper_eject` (Review Focus 3, Unix only): spawn
    `sh -c 'echo "press LINK on a CDJ; we should be listed as a source"; cat >/dev/null; echo "media ejected; stopped"'`
    through `Supervisor`. Assert `Sharing`, drop the supervisor, then assert
    the last status is `Ejected` and the child exited 0.
  - `blocking_findings_refuse_before_spawn` (Review Focus 4).
  - `monitor_and_share_are_exclusive` (Review Focus 5): the app-state reducer
    refuses `StartShare` while `monitoring == true`.
- [ ] **Step 2: Run; expect failures.**
- [ ] **Step 3: Implement.** The view shows "Serve the selected classic USB
  export over Ethernet. This sends LINK traffic." and "Use a dedicated wired
  switch and a disposable local export." It has the adapter and path labels,
  "Preferred player:" 1–4 or Auto, "CDJ-3000 players numbered 5 or 6", "Start
  sharing…" (with a confirmation dialog naming folder and adapter) and "Stop
  sharing".
- [ ] **Step 4: CI green.**
- [ ] **Step 5: Commit** "Desktop: share an export through the supervised helper".

### Task 7: Test Deck role

**Files:**
- Create: `crates/prolink-desktop/src/test_deck.rs`, `src/views/test_deck.rs`

**Interfaces:**
- Consumes: `prolink_cli::test_deck::{Request, probe}`.
- Produces: the view state `TestDeckState { export: Option<PathBuf>, rows: Vec<Row>, playlists: Vec<Row>, report: Option<serde_json::Value> }`
  and the commands `TestDeck(Request)` for list, find, folder and track.

- [ ] **Step 1: Write failing tests.**
  - `listing_testdata_returns_rows`: `probe` on `testdata/` → at most 500 rows.
  - `open_track_reports_three_samples`: probe with `track = <first id>` →
    report has start, middle and end sample entries.
- [ ] **Step 2: Run; expect failures.**
- [ ] **Step 3: Implement** the view: Tracks list (first 500), "Find track
  titles", Playlists browse, "Open / test load", and the report panel.
- [ ] **Step 4: CI green.**
- [ ] **Step 5: Commit** "Desktop: Test Deck".

### Task 8: Native packages and installers (CI artifacts)

**Files:**
- Create: `packaging/desktop-native/linux-deb.sh`, `macos-dmg.sh`, `windows-setup.ps1`, `verify-windows-static-crt.ps1`, `.github/workflows/desktop-native.yml`
- Modify: `.cargo/config.toml` (create it if it doesn't exist) with
  `[target.x86_64-pc-windows-msvc] rustflags = ["-C", "target-feature=+crt-static"]`
  and the same for `aarch64-pc-windows-msvc`. **Scope:** confirm this doesn't
  change the CLI packages' import table unexpectedly; if it does, apply it to
  the desktop build only via `RUSTFLAGS` in the workflow.

**Interfaces:**
- Consumes: the built `prolink-desktop` and `prolink` (live on Unix, wired on
  Windows) from the **same commit and target**.
- Produces artifacts named
  `Prolink-Desktop-<ver>-<target>{-setup.exe,.zip,.dmg,.tar.gz,.deb}`. The
  Windows ZIP is not built.
  - **`.deb`:** package name `prolink-desktop`, files
    `/usr/bin/prolink-desktop`, `/usr/bin/prolink`, and
    `/usr/share/applications/io.github.fantuz.ProlinkDesktop.desktop`
    (`Exec=prolink-desktop`, `Terminal=false`, `Categories=AudioVideo;Audio;`).
    `Depends` copied from OpenTheremin's `linux.sh`, minus `libasound2` and
    `libudev1`.
  - **DMG:** `Prolink Desktop.app` with `CFBundleIdentifier`
    `io.github.fantuz.ProlinkDesktop`, `LSMinimumSystemVersion` 14.0,
    `NSHighResolutionCapable`, ad-hoc `codesign -s -`, and an Applications
    symlink in the image.
  - **Windows:** the existing `packaging/desktop/prolink.nsi` with the payload
    swapped to `prolink-desktop.exe` + `prolink.exe` + LICENSE. Same install
    dir, uninstall key and reparse checks.

- [ ] **Step 1: Write the workflow** with a matrix of six targets (the runners
  of `package-cli.yml`; macOS PR jobs use `macos-15-intel`, and `macos-15`
  only on dispatch, as in `installers.yml`). It builds both binaries, then
  packages.
- [ ] **Step 2: Add smoke steps.**
  - `prolink-desktop --version` equals `prolink-desktop <VERSION>`.
  - Linux: `xvfb-run -a prolink-desktop --role test-deck` exits 0 under a 5 s
    `--smoke-exit` flag, which closes the window after the first frame.
    Add `--smoke-exit` (hidden) in `main.rs`.
  - `dpkg-deb --info` and `--contents` check the paths.
  - macOS: `hdiutil attach`, then `codesign -v`, then `open -W --args --smoke-exit`.
  - Windows: install silently with `/S`, run `--smoke-exit`, upgrade (install
    twice), uninstall, and assert the install dir is gone. Then run
    `verify-windows-static-crt.ps1` on `prolink-desktop.exe`.
- [ ] **Step 3: Run the workflow on the PR. Expected: all six green and
  artifacts uploaded.**
- [ ] **Step 4: Commit** "Desktop: native installers as CI artifacts".

### Task 9: Documentation

**Files:**
- Modify: `docs/DESKTOP.md` (new section "Native Desktop preview": what it
  adds — live tiles, and their limit of beats only; where the CI artifacts
  are; the Windows fallback; the firewall note), `packaging/README.md` (the
  desktop-native layout), `README.md` (Layout table row for
  `crates/prolink-desktop`), `CHANGELOG.md` (Unreleased → New: "Native Prolink
  Desktop preview (CI artifacts only; Tk remains the released app)"),
  `work_log/README.md` (one step entry).

- [ ] **Step 1: Write the docs.** No stale statements: DESKTOP.md still
  describes Tk as the released app.
- [ ] **Step 2: Commit** "Document the native Desktop preview".
- [ ] **Step 3: Open the PR** "Native Prolink Desktop (preview, alongside Tk)".
  Its body links the spec and the plan and lists what is not done: PR2,
  removing Tk, and Windows real-rig qualification.
