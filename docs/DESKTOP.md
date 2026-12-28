# Prolink Desktop

Starting with v0.8.5, the Intel and Apple Silicon builds for macOS 15 or
later use SwiftUI. Windows and Linux keep the Python/Tk interface. The
[Rust desktop preview](#native-prolink-desktop-preview) remains a separate CI artifact.

Download the Desktop build for your OS and architecture from
[Prolink Releases](https://github.com/fantuz/prolink/releases/latest). Verify its
SHA-256 using the published `SHA256SUMS`. The application uses the same Rust CLI
build as the portable ZIP for its platform; it does not download a helper.

## Getting started on Mac

Open the universal DMG on either processor, drag **Prolink Desktop** to **Applications**
and eject the image. You can also extract the ZIP. Keep the app intact.
It includes the Rust helper and needs no Homebrew, Python or Tcl/Tk setup.

Choose **Share / Monitor**, **Test Deck** or **Virtual CDJ** on the overview.
Use the sidebar to change roles. The status bar shows the active operation
and keeps **Stop** available while it runs. Quit requests the same shutdown.
Opening a role does not start LINK. Launch options still work, for example
`open -a "Prolink Desktop" --args --role test-deck` with the app closed.

| Task | macOS | Windows and Linux |
| --- | --- | --- |
| Passive discovery | Scan for 12 seconds or Listen continuously | Scan once or Monitor decks |
| Review the wired source | Share export → Review sharing… | Share export → Start sharing |
| Browse test data | Load demo | Try demo |
| Open a folder or read a track | Open selection or Test track load | Open / test load |

### If the Mac window does not appear

Check which copy you opened. Version 0.8.4 used a bundled Python/Tk launcher.
Quit the old copy in Activity Monitor before starting the native app in
Applications. Avoid opening both versions together. A normal first launch
shows the window before validating the helper and starts no LINK traffic.

If the app stops responding, select **ProlinkDesktop** in Activity Monitor and
choose **Sample Process** from its More menu. Note the app version, macOS
version, processor and whether a window appeared. Remove private paths and
names before sharing a sample. If ordinary Quit fails, force quit that copy
only. When sharing, check the decks before disconnecting media.

## Check an export offline

In **Check USB export**, select the folder containing `PIONEER` and click
**Check export**. The checker reads classic Device Library, reports missing
audio and playlist references, and can optionally check ANLZ container framing.
OneLibrary is detected by filename only. It does not edit exports, test audio
decoding, contact players or check whether a saved playlist matches on a deck.
Saved JSON may contain export-relative filenames. The app never overwrites an
existing file when saving a JSON report.

## Find decks and share an export

Use a dedicated wired DJ LAN. Connect the decks and computer by Ethernet,
usually through a switch. In **Find decks**, click **Refresh adapters**, choose
the connected wired adapter, then click **Scan once** or **Monitor decks**.
Both listen for announcements without transmitting. Monitoring updates a
single list as decks appear or time out; **Stop listening** clears the old
results. If a deck just powered on, give it time to finish booting. Stop the
monitor before you start sharing. No LINK service starts when the app opens.

Windows requires an active physical Ethernet adapter with a `169.254.x.x/16`
address and the helper's strong-host checks. On Linux and macOS the selector
only lists adapters it can identify as active wired Ethernet; a USB adapter or
virtual interface that does not report the required OS properties may not be
listed. A configured IPv4 address needs to be on the decks' subnet. If adapters
or addresses change, refresh rather than selecting another route automatically.

To share, select a **disposable local classic export** in the USB tab, then
open **Share export** and confirm the source folder and wired adapter. If a
CDJ-3000 already holds player 5 or 6 when sharing starts, the export announces
the CDJ-3000 generation by itself. Tick **CDJ-3000 players numbered 5 or 6**
to force it, for example when those decks are switched on later. It checks
for blocking classic-export findings first. It presents that export, including
its playlists and media, to decks on the selected network. It is **not** an
implementation of AlphaTheta's computer LINK Export and does not serve your
live desktop database. Do not change the export while sharing. Only open the
source on the decks after the app says it is sharing.

Use **Stop sharing** and wait for **Media ejected** before unplugging the drive.
Closing the app also requests shutdown; if the app is killed the helper sees the
supervision pipe close and attempts the same eject. If Desktop says sharing
stopped before all decks released the export, the helper has shut down but
tracked mounts were still outstanding at its deadline. Check the decks and
leave time for them to release the source before unplugging anything. Even a
clean report reflects the helper's mount table, not deck-screen confirmation.

If the helper cannot reserve a required port (including UDP 111 and TCP 12523),
stop any competing Prolink share and check the log. Do not run the app elevated
or change machine-wide networking to get past a bind error. The installer does
not configure the firewall or start background services.

## Test Deck: try an export without a CDJ

Choose **Test Deck** at launch (or pass `--role test-deck`).
Click **Try demo** to load a synthetic three-track library.
Open **Playlists → Demo set** and select **Night Bus**. **Open / test load**
reads 4 KiB each at the start, middle and end of a generated WAV, through
the same dbserver and NFS clients used for a real export. Demo tracks have
no ANLZ, so the cue and beat-grid responses are empty. The demo stores
everything in memory and never shares a folder.

For your own tracks, choose **Choose export** and pick the
folder containing `PIONEER/rekordbox/export.pdb` from AlphaTheta rekordbox
or another tool that produced a **classic Device Library export**. A Workbench
project/database, rekordbox XML, or a OneLibrary-only export is not a classic
USB export. If both formats exist, this mode tests only the classic one.

- **Tracks** lists the first 500 results. **Find track titles** helps find a
  track outside that list. **Playlists** browses folders and playlist order.
- Select a track and choose **Open / test load** to request metadata, query
  analysis responses, mount the share, and read up to 4 KiB at each of the
  start, middle and end of its audio file. The analysis byte counts are
  protocol evidence, not cue counts or a decoder result.
- Each request runs a temporary share through the real dbserver and NFS
  handlers on `127.0.0.1` and closes it afterward. It needs no Ethernet
  adapter or privileged ports, and does not expose the selected export to
  the LAN. It does not connect to an already running live share or test
  discovery, physical CDJ behavior, playback, or network performance.

The same check is available through the main CLI, including the Windows
wired build, without selecting an adapter:

```sh
prolink test-deck --demo --folder 0
prolink test-deck --demo --playlist 1
prolink test-deck --demo --search Night
prolink test-deck --demo --track 2
prolink test-deck -- "/path/to/export"
prolink test-deck --folder 0 -- "/path/to/export"
prolink test-deck --track 123 -- "/path/to/export"
```

The demo reports `"mode":"loopback"` and `"demo":true`. A real export
keeps the existing report format. Choose either `--demo` or an export path.

### What about rekordbox LINK Export?

The [experimental XDJ-RX3 computer source](RX3-USB-LINK-EXPORT.md) is
available in the full CLI and through Recordbox. The Desktop Share role
still advertises a virtual player's media.

In [rekordbox EXPORT mode](https://cdn.rekordbox.com/files/20261125175011/rekordbox7.3.0_manual_EN.pdf#page=113),
the computer supplies tracks to compatible DJ players. For a check on one
computer, use rekordbox to prepare a classic export and open that folder in
Test Deck. To verify discovery, menu behaviour and playback on hardware,
follow the [deck checklist](DECK-QUALIFICATION.md) on a dedicated network.
Running both programs on the same host can put them in contention for LINK
ports. Leave the [connection protections](ENCRYPTED-LINK.md) in place.

## Virtual CDJ

Prolink Desktop 0.8.0 and the native preview include this experimental
role. Choose **Virtual CDJ** or pass `--role virtual-cdj` to open the
screen. It stays idle until you click **Start Virtual CDJ**. It needs no
Ethernet adapter. For a self-contained test with no other application,
use **Test Deck** instead.

| Before starting | After a simulated root check |
| --- | --- |
| ![Virtual CDJ idle with the database option off](images/virtual-cdj.png) | ![Stopped player with eight synthetic categories reported by server 17](images/virtual-cdj-result.png) |

These Windows screenshots show a local simulation. The category count
depends on the service answering on your computer.

1. Use a disposable library on an isolated network. Open rekordbox in
   EXPORT mode on the same computer.
2. Start Virtual CDJ. Prolink sends idle player 2 announcements and status
   to 127.0.0.1 only. Check for LINK in rekordbox. Sending these packets
   alone does not confirm that a peer received them.
3. For a database check, select **Count top-level categories** before
   starting and press LINK in rekordbox. Prolink waits for the local
   service, asks for the root menu once and closes its database connection.
   Only the server number and category count appear in the report.
   No playlist, track or file is opened.
4. **Disconnect LINK in rekordbox** when finished. The application can
   expose its library on Wi-Fi or Ethernet, even when Prolink uses only
   loopback. **Stop**, window close and timeout end the simulated player.
   They do not control the LINK switch in rekordbox.

The default is 45 seconds. SwiftUI, the Rust preview and the full CLI accept 5–120
seconds. In the terminal, use Ctrl+C to stop early. The second command
below opts into the database check and fails if it receives no root menu.

```sh
prolink virtual-cdj --seconds 45
prolink virtual-cdj --seconds 60 --root-count
```

An experimental client reached the root menu of rekordbox 7.3.0 on
Windows. This is a discovery and browsing check only. It does not establish
that a hardware deck can play audio or that deeper menus are compatible.
The wired network rules for Share and Monitor still apply.

For a local developer test, close rekordbox first and run
`python tools/virtual_cdj_check.py target/debug/prolink` from the checkout
(add `.exe` on Windows). This Python 3.10+ check needs exclusive use of
loopback UDP 50000 and 50002 and TCP 12523. It provides its own synthetic
service, verifies both padded and compact eight-row replies, and checks
that timeouts and closing the desktop helper pipe stop the player.

## Compatibility and test coverage

| Setup | Verification | Limits |
| --- | --- | --- |
| **Test Deck** with the built-in demo | Browse three tracks and a playlist. Read the start, middle and end of a generated WAV through the local file server. | The demo has no cue or grid data. |
| **Test Deck** and the local database and NFS clients with a disposable classic export | Playlist, metadata, all 16 beat positions at 120 BPM, hot cue A at 2.1 seconds, preview and scrolling waveforms, full WAV transfer and reconnect. | The full transfer and analysis comparisons used a separate test client. The desktop shows sample reads and analysis sizes. |
| **Virtual CDJ** with a simulated local service | The final client handled padded and compact replies. The count was off by default. Stop, timeout and closing the helper ended the player. | A count confirms a compatible response. It does not identify the program that answered. |
| **rekordbox 7.3.0 on Windows** in EXPORT mode | An instrumented client made LINK appear, completed the introduction as player 2 and received eight root categories from server 17. | The final stricter decoder was tested offline. No playlist, track or audio was requested from that installation. |
| **RX3 USB Link Export** in the full CLI, introduced in 0.8.1 | Synthetic computer-source packets, browse requests and loopback file reads. | Use [Recordbox and the RX3 guide](RX3-USB-LINK-EXPORT.md). The desktop role picker does not start USB MIDI activation. Physical testing is pending. |
| **Physical DJ hardware** | Existing recordings exercise protocol parsing. | Live playback and device compatibility with this build still need a [wired test](DECK-QUALIFICATION.md). |

Use `prolink.exe` on Windows or `prolink` on Linux and macOS for either
local deck mode. The Windows `prolink-offline.exe` provides file checks only.

## Native Prolink Desktop (preview)

The Rust preview in `crates/prolink-desktop` (eframe/egui with the glow
renderer) is available only as a **CI artifact** of the `Desktop native`
workflow (`.github/workflows/desktop-native.yml`). It is separate from the
SwiftUI Mac app and the Windows and Linux releases.

Choose **Share / Monitor** (tabs **Find decks**, **Check USB export** and
**Share export**), **Test Deck** or **Virtual CDJ** at launch. To skip the
chooser, use `--role share`, `--role test-deck` or `--role virtual-cdj`.
`--version` prints the version. `--helper-dir` points a source checkout at a
development build of `prolink`; it is refused beside a bundled `prolink`.

What it adds or changes compared with Tk:

- **Live deck tiles** in **Find decks**: tempo (BPM), beat-in-bar dots, and
  "quiet" when a deck stops sending beats. This is **beats only**. Player
  status and track details need an announced virtual CDJ, which Find decks
  never starts, so it shows no play state or track. It still never transmits.
- A scan listens for 12 seconds. If no LINK traffic arrives for 15 seconds, a
  firewall hint appears. If the beat port cannot be bound, or the beat
  socket keeps failing, the deck list stays and the app says why instead of showing
  stale tiles.
- Every 5 seconds the chosen adapter is compared with the system. If it
  disappears or its address changes, listening stops with "adapter changed:
  refresh" and never re-routes by itself.
- If UDP 50000 is busy (another Prolink or rekordbox on the same computer),
  listening fails with a clear reason.
- **Check USB export** is the same report as `prolink-offline doctor --json`;
  a saved JSON file is byte-identical and never overwrites an existing file.
- **Share export** runs the bundled `prolink serve --stop-on-stdin-eof` as a
  supervised child after a preflight: a wired adapter, no blocking doctor
  finding, and a helper whose version equals the app's. It cannot run at the
  same time as listening. Stop (or closing the window) while the preflight
  runs cancels the share before the helper starts. Closing the window
  mid-share keeps it open with
  "Stopping sharing; waiting for decks to eject..." for up to 30 seconds (Tk
  waits 8); the helper is ended only if it has not stopped by then. Helper
  output is capped at 2 MiB on screen but always read. The CDJ-3000
  generation is chosen automatically when a CDJ-3000 already holds player 5
  or 6; **CDJ-3000 players numbered 5 or 6** forces it (the helper gets
  `--generation 0x64`), for decks switched on after sharing starts.
- **Test Deck** is the same local loopback probe (first 500 rows, find,
  playlists, open / test load).

**Packages** are named `Prolink-Desktop-<version>-<target>`: a Windows
`-setup.exe` (per-user NSIS, static CRT), an ad-hoc signed macOS preview
`.dmg` and a Linux `.deb` and `.tar.gz`. The
Apple Silicon DMG is built only on a manual run of the workflow. The Windows
Setup installs as **Prolink Desktop Preview** in its own folder with its own
uninstall entry and a Start Menu shortcut "Prolink Desktop (preview)", so it
sits next to the Tk app instead of replacing it. Layout and CI checks:
[packaging/README.md](../packaging/README.md).

**Known limitations**

- The window needs OpenGL 2.0 or newer. A Windows PC or VM with no GPU driver
  (some remote sessions and GPU-less VMs offer only Microsoft's OpenGL 1.1)
  cannot open it: a "Prolink Desktop cannot open its window" dialog says the
  graphics driver does not provide OpenGL 2.0 (details: "egui_glow requires
  opengl 2.0+") and suggests updating the driver or using the Tk app; the app
  then exits with an error. CI works around this with a software renderer for
  its smoke test only; nothing is bundled.
- On Windows the release build is a GUI program: it opens no console window,
  so `--version` prints only when its output is redirected or piped (for
  example `prolink-desktop --version | more`).
- The live tiles are not yet qualified on a real Windows rig; follow the
  [deck qualification checklist](DECK-QUALIFICATION.md).
- Not part of this preview: switching releases to the native app, taking over
  the Tk installer identity and removing the Tk app.

Design and plan:
[spec](superpowers/specs/2026-12-12-native-desktop-design.md),
[plan](superpowers/plans/2026-12-12-native-desktop.md).

## Test and build

The release tests check native package startup, the offline checker and, on
Windows, setup, an upgrade rehearsal and uninstall. The macOS package test
also launches a relocated app via Launch Services (the same launch mechanism
Finder uses) and confirms its ad-hoc signature. From v0.8.4 the public
Desktop ZIP goes through a separate [Developer ID and notarization gate](../packaging/README.md#verify-a-mac-release)
and repeats the launch checks on a fresh Mac. Releases after v0.8.4 also
offer the same SwiftUI app in a separately notarized DMG. Open the disk image,
drag the app to **Applications** and eject the volume before launching it.
The native Rust preview DMG remains a CI artifact with an ad-hoc signature.
These checks do not exercise physical
decks. On a real rig, verify discovery, browse and load, disconnect/reconnect
and eject using [the deck qualification checklist](DECK-QUALIFICATION.md).

For SwiftUI development on a Mac with Xcode command-line tools, run
these checks from the repository root. The executable tests use synthetic
reports and a local subprocess. They do not send network traffic.

```sh
xcrun swiftc -swift-version 5 -parse-as-library -typecheck desktop/macos/*.swift
xcrun swiftc -swift-version 5 -parse-as-library desktop/macos/{Reports,Runner,Helper}.swift \
  desktop/macos/tests/Checks.swift -o "$TMPDIR/prolink-desktop-checks"
"$TMPDIR/prolink-desktop-checks"
```

For an end-to-end test, follow the [native Mac build steps](../packaging/README.md#build-the-swiftui-desktop).
The installed app accepts only its own version-matched helper.

For Windows and Linux development with Python 3 and Tk, build the helper with
`cargo build --locked --release -p prolink-cli --bins`, then run
`python desktop/prolink_desktop.py`. Source checkouts can point at a different
build directory with `--helper-dir`. Only version-matched helpers are accepted.
Run `python -m unittest discover -s desktop` for offline controller tests.
