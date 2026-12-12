# Prolink Desktop in native Rust: design

Status: approved by the owner, 2026-12-12.

## Intent

Prolink Desktop is the graphical front end for people who don't want a
terminal. They use it to find decks on a wired DJ network, check a classic USB
export, share that export to the decks, and try an export against a simulated
deck (Test Deck). Today it is about 1,100 lines of Python/Tk, frozen with
PyInstaller. Every action runs the `prolink` CLI as a separate process and
parses its JSON.

The port to Rust is meant to:

- **Show the booth live.** For each deck, show its BPM, its beat in the bar,
  whether it is playing, and whether it has gone quiet, updated as packets
  arrive. Today's list stops at name, number and address because it can only
  show what the CLI prints.
- **Drop Python and PyInstaller.** That means smaller downloads, a single Rust
  toolchain in CI, and no PyInstaller antivirus false positives on Windows,
  which matter more because releases are not code-signed (no paid signing:
  owner's decision).
- **Install properly on all three operating systems.** Windows: per-user Setup
  with a Start-menu entry and uninstaller (exists today). macOS: a DMG holding
  a Finder app. Linux: a `.deb` with a menu entry, plus the TAR.GZ.
- **Follow the pattern already proven in OpenTheremin Bridge**
  (`fantuz/OpenTheremin-Bridge`): a `gui` feature, a separate GUI binary, a
  worker thread feeding a UI over a channel, and installers built in CI.

## Goals

1. Feature parity with today's app. Both roles from the launch chooser
   (`--role share|test-deck` still skips it):
   - **Find decks:** refresh adapters, scan once, monitor (live), stop.
   - **Check USB export:** choose folder, optional ANLZ structure check,
     findings, save JSON (never overwrite an existing file).
   - **Share export:** confirm folder and adapter, preferred player 1–4,
     "CDJ-3000 numbered 5 or 6", start, stop, the "Media ejected" status, and
     the shutdown-timeout warning.
   - **Test Deck:** choose export, track list (first 500), find titles,
     playlists, open / test load, report.
2. **Live deck tiles** in Find decks, from in-process listening.
3. Native installers on all six targets (Windows, macOS and Linux, each on x64
   and Arm64), built and smoke-tested in GitHub Actions.
4. Remove `desktop/prolink_desktop.py`, its tests and the PyInstaller packaging
   once parity is shown in CI.

## Non-goals

- New network features: the GUI starts no LINK service that the CLI could not.
- The bridges (#32–#35), mixer modelling (#40), or anything needing status
  packets without announcing (see Constraints).
- Code signing or notarization.
- An auto-updater.

## Anti-goals

These would make the port a failure even if it worked:

- **Losing safe shutdown while sharing.** If the GUI crashes or is killed while
  sharing, the decks must still be asked to eject. Today the sharing process
  sees its supervision pipe close and ejects. This must stay true.
- **Transmitting from Find decks.** Scanning and monitoring must stay
  listen-only, as the docs promise ("listen for announcements without
  transmitting").
- **Weaker Windows network rules.** The Windows checks must not drift between
  the CLI and the GUI: physical Ethernet, `169.254.0.0/16`, strong-host, no
  weak-host send/receive, one unambiguous IPv4 per adapter.
- **Showing raw peer text.** Deck names, media names and file names from the
  network or an export must not reach labels with control characters (today's
  `clean()`).

## Constraints

- **Workspace rules.** Edition 2024, Rust 1.97, `unsafe_code = "forbid"`,
  clippy pedantic plus cargo lints, GPL-3.0-only. `cargo deny` licence policy:
  egui/eframe are MIT/Apache, which is fine.
- **Listening is beats only.** Decks unicast status (play state, master, track)
  only to peers that announce (F21). Listen-only Find decks therefore gets
  discovery keep-alives and **beat packets**: BPM, pitch, beat in bar, and
  whether beats are arriving. It does **not** get tempo master, loaded track or
  cue/pause. Tiles show what beats prove: "playing at 128.00 BPM, beat 3/4" or
  "quiet". This is the accepted limitation of the hybrid.
- **Windows build.** The Windows CLI is built as the `wired` package and only
  allows some commands (`run` in `prolink-cli/src/main.rs`). `devices` is
  allowed; `status` and `osc` are not, because they haven't been qualified on
  Windows. In-process beat listening on Windows is new ground and must be
  qualified on a real rig; until then Windows relies on the fallback below
  (owner's decision).
- **No local builds.** There is no MSVC linker or Python locally. Everything
  builds and tests in GitHub Actions (owner's standing instruction).
- **Linux.** eframe needs the X11/Wayland, EGL/GL and xkbcommon runtime
  libraries. The `.deb` declares them, as OpenTheremin's does. The CLI zips
  must not gain these dependencies.

## Approaches considered

1. **Faithful port:** the Rust GUI keeps running the CLI and parsing its JSON.
   Lowest risk, but the deck list stays as limited as today, unless
   `status --watch` first grows a JSON mode, which still can't hear status
   without announcing.
2. **Fully in-process:** the GUI uses the `prolink` library for everything,
   sharing included. One binary and the richest data, but a GUI crash while
   sharing means no eject request, and the Windows rules get duplicated.
   Rejected because of the first anti-goal.
3. **Hybrid (chosen by the owner):** the read-only work runs in-process
   (adapters, listening, export check, Test Deck on 127.0.0.1). Sharing still
   runs the `prolink` CLI with `serve --usb … --stop-on-stdin-eof`. Live tiles
   for the cost of a shared adapter and validation module. Safe shutdown is
   kept exactly where it matters.

**Toolkit (builder's call, stated):** `eframe`/egui on **all three** operating
systems. OpenTheremin uses `native-windows-gui` on Windows, but this app has
two roles, four views, tables and live tiles. Two UI codebases would double
the work for every screen, and egui covers all of it. Revisit only if egui's
Windows startup or size proves unacceptable in packaging.

## Architecture

```
prolink-desktop (new crate, bin "prolink-desktop"; not part of prolink-offline)
├── app.rs        eframe App: role chooser, tabs, Test Deck window
├── views/        find.rs  check.rs  share.rs  test_deck.rs   (pure UI, no I/O)
├── worker.rs     one tokio runtime on a background thread; commands in,
│                 events out (std mpsc / crossbeam), egui repaint on event
├── listen.rs     in-process Discovery + beat-only Monitor (listen-only)
├── share.rs      supervises `prolink serve` child: stdin pipe held open,
│                 stdout/stderr bounded readers, READY / EJECTED / timeout lines
├── check.rs      in-process doctor (prolink-rekordbox) → findings + JSON
├── test_deck.rs  in-process loopback share + dbclient, as `prolink test-deck`
└── text.rs       clean(): printable-only, length-capped labels
```

- **Shared adapter rules.** Adapter listing and wired/Windows validation move
  from `prolink-cli/src/main.rs` (`choose_interface`, `validate_wired_peer`,
  and the Unix "physical Ethernet with carrier" filters that today live in
  Python `wired_names()`) into one library module. A new `prolink::adapters`
  is preferred; the builder may choose its home. The CLI and the GUI both call
  it, so the rules exist once. Unix detection reads `/sys/class/net` on Linux
  and the interface flags and media type on macOS. The macOS
  `ifconfig` parsing may stay as a fallback, behind the "never guess a route"
  rule.
- **Listening.** `Discovery::start` plus a `Monitor` built **without** `ours`
  (beats only). It never constructs a `VirtualCdj` and never sends. A unit or
  loopback test asserts that no datagram leaves the listen path.
- **Sharing.** It stays a child process and is version-matched: the GUI checks
  `prolink --version` equals its own version before starting, as today. The
  child's stdin is the supervision pipe, and dropping the GUI closes it. The
  READY, EJECTED and timeout strings remain the contract. They become
  constants shared with the CLI so they can't drift.
- **Export check.** It calls the same code `prolink-offline doctor --json`
  uses. The JSON is byte-compatible with today's saved reports.
- **Test Deck.** It runs the same loopback flow as `prolink test-deck`. Refactor
  that into a library function both call, returning a typed report.
- **Threading.** The UI thread never blocks. Every action is a worker command,
  and the result comes back as an event.

## Packaging and permanent installation

| OS | Portable | Installer | Notes |
|---|---|---|---|
| Windows x64/Arm64 | ZIP | **NSIS Setup EXE** (existing `packaging/desktop/prolink.nsi`, per-user `%LOCALAPPDATA%\Programs\Prolink Desktop`, Start menu, uninstaller, HKCU uninstall key) | Kept so upgrades from 0.6.x Setup work in place. Static CRT check as in OpenTheremin (`dumpbin` gate). Bundles `prolink.exe` (wired) beside `prolink-desktop.exe`. |
| macOS x64/arm64 | ZIP of `.app` | **DMG** with `Prolink Desktop.app`, `Info.plist` (`LSMinimumSystemVersion`, `NSHighResolutionCapable`), ad-hoc signed | `prolink` CLI inside `Contents/MacOS/`. The Launch Services smoke test is kept. Not notarized. |
| Linux x64/arm64 | TAR.GZ | **`.deb`** with `/usr/bin/prolink-desktop`, `/usr/bin/prolink`, `.desktop` entry `io.github.fantuz.ProlinkDesktop`, declared GL/Wayland/X11 deps | The Homebrew formula and `install.sh` stay CLI-only. |

The packaging lives in `packaging/desktop/` and is rewritten from
`package_desktop.py` to shell/PowerShell scripts, OpenTheremin style. The
scripts keep the existing guarantees: the GUI and the bundled CLI come from the
same commit and target, and installed files are checked for reparse points and
version. `publish-cli.yml` and `verify_release.py` keep asset names
(`Prolink-Desktop-<ver>-<target>{.zip,.tar.gz,-setup.exe}`) and add `.dmg` and
`.deb`.

## Delivery

Two PRs. The second removes Python only after the first is proven.

1. **Native desktop alongside Tk.** The new crate, the shared adapter module,
   all four views, live tiles, installers for all six targets, and CI smoke
   tests (launch headless or with xvfb, `--version`, a role switch, and on
   Windows install, upgrade and uninstall). The Tk app keeps shipping.
2. **Switch and remove.** Release assets point at the Rust app. Remove
   `desktop/`, the PyInstaller steps and the Python tests. Update the docs
   (`docs/DESKTOP.md`, README "Prolink Desktop", the `packaging/README.md`
   Layout table, CHANGELOG).

## Testing

- **Unit:** label cleaning, adapter filtering (fixtures for `/sys/class/net`
  and Windows rows), share-output line parsing, and JSON compatibility of the
  check report against fixtures saved from today's app.
- **Integration (CI, all runners):**
  - Listening gets beats from a loopback beat sender.
  - Test Deck against `testdata/export.pdb`.
  - Supervised share: start `prolink serve` on loopback ports where the
    platform allows, close the GUI handle, and assert the child exits through
    its eject path.
- **Manual (real rig, `docs/DECK-QUALIFICATION.md`):** tiles track a CDJ tempo
  change and a stop. Share, eject, and unplugging during a share. Windows beat
  listening, which is new.

## Decisions from the builder check

Calls made by the designer (marked so the owner can overrule them):

- **CLI adapter behaviour does not change (designer's call).** The shared
  module holds *both* rule sets: the permissive Unix rules the CLI uses today
  (any named adapter, `best_guess()` fallback, a warning off link-local) and
  the strict "physical Ethernet with carrier, one unambiguous IPv4" rules the
  GUI applies. Windows stays strict for both. Nothing that works with
  `prolink` on Wi-Fi or loopback today stops working, and the CI loopback
  tests stay possible.
- **Release assets (designer's call).**
  - In PR1 the Rust packages are **CI artifacts only**. Releases keep shipping
    Tk.
  - In PR2 the existing names and file types keep their meaning:
    `Prolink-Desktop-<ver>-<target>-setup.exe` on Windows, `.zip` (the `.app`)
    on macOS, `.tar.gz` on Linux. The version-free "latest" copies keep those
    same types, so no existing link changes file type.
  - New assets follow the same pattern: `Prolink-Desktop-<ver>-<target>.dmg`
    and `Prolink-Desktop-<ver>-<target>.deb`, each with a version-free copy.
    They don't use Debian's `_amd64` naming, so they match the release.
  - A Windows ZIP is **not** added: Setup is the Windows install path.
  - `verify_release.py` grows to allow the two new types.
- **No offline helper in the desktop bundle (designer's call).** On Windows,
  `prolink-offline.exe` exists so that the *CLI* package has a binary with no
  network commands. The GUI's in-process export check is file parsing only and
  never opens a socket. The desktop bundle ships `prolink-desktop.exe` plus
  the `prolink.exe` sharing helper, and the CLI ZIPs are unchanged.
- **Firewall (designer's call).** The GUI never configures the firewall. If an
  adapter is up but no datagram at all arrives on 50000 within 15 s, Find
  decks says why that may be: decks not connected yet, or the OS firewall
  prompt was dismissed. It also says where to allow `prolink-desktop`.

Owner's decision:

- **Windows ships with a fallback, not blocked on a rig.** Live tiles are on
  for Windows too. If the beat port cannot be bound, or the listener keeps
  reporting receive errors, Find decks drops to the discovery list (name, number, address, as
  in 0.6) with a one-line explanation, and keeps listening. A deck that is simply stopped sends no beats and
  shows as "quiet" in its tile; that is not a failure. PR2 (removing Tk)
  is not blocked by hardware qualification. Real-rig qualification of
  Windows beat listening stays on `docs/DECK-QUALIFICATION.md` and is
  recorded when done.

## Left to the builder

- Where the shared adapter module lives, and its exact API.
- Tile layout and the egui styling details, within "readable in a dark booth".
- Whether the GUI and CLI binaries share one Cargo package or two.
- How the packaging scripts are split, as long as the guarantees above hold.
