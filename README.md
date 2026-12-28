# prolink

<!-- project-badges:start -->
<p align="center">
  <a href="https://github.com/fantuz/prolink/actions/workflows/ci.yml?query=branch%3Amain"><img src="https://github.com/fantuz/prolink/actions/workflows/ci.yml/badge.svg?branch=main" alt="Fork CI on main" height="20"></a>
  <a href="https://github.com/fantuz/prolink/actions/workflows/package-cli.yml?query=branch%3Amain"><img src="https://github.com/fantuz/prolink/actions/workflows/package-cli.yml/badge.svg?branch=main" alt="Release packages built on main" height="20"></a>
  <a href="https://github.com/fantuz/prolink/actions/workflows/github-code-scanning/codeql?query=branch%3Amain"><img src="https://github.com/fantuz/prolink/actions/workflows/github-code-scanning/codeql/badge.svg?branch=main" alt="CodeQL analysis on main" height="20"></a>
  <a href="https://github.com/fantuz/prolink/releases/latest"><img src="https://img.shields.io/github/v/release/fantuz/prolink?label=release" alt="Latest stable release" height="20"></a>
  <a href="https://github.com/fantuz/prolink/releases"><img src="https://img.shields.io/github/downloads/fantuz/prolink/total?label=downloads" alt="GitHub release downloads" height="20"></a>
  <a href="https://github.com/fantuz/prolink/stargazers"><img src="https://img.shields.io/github/stars/fantuz/prolink?style=flat" alt="Stars on the fork" height="20"></a>
  <a href="https://github.com/fantuz/prolink/forks"><img src="https://img.shields.io/github/forks/fantuz/prolink?style=flat" alt="Forks of this repository" height="20"></a>
  <br>
  <a href="https://github.com/fantuz/prolink/actions/workflows/offline-cli.yml?query=branch%3Amain"><img src="https://github.com/fantuz/prolink/actions/workflows/offline-cli.yml/badge.svg?branch=main" alt="Offline CLI checks on main" height="20"></a>
  <a href="https://github.com/fantuz/prolink/actions/workflows/windows-link-experiment.yml?query=branch%3Amain"><img src="https://github.com/fantuz/prolink/actions/workflows/windows-link-experiment.yml/badge.svg?branch=main" alt="Windows LINK interface checks on main" height="20"></a>
  <a href="https://github.com/fantuz/prolink/actions/workflows/fuzz.yml?query=branch%3Amain"><img src="https://github.com/fantuz/prolink/actions/workflows/fuzz.yml/badge.svg?branch=main" alt="Parser fuzzing: every parser change and weekly" height="20"></a>
  <a href="https://github.com/fantuz/prolink/actions/workflows/installers.yml?query=branch%3Amain"><img src="https://github.com/fantuz/prolink/actions/workflows/installers.yml/badge.svg?branch=main" alt="Install scripts tested against the published release" height="20"></a>
  <a href="https://github.com/fantuz/prolink/actions/workflows/homebrew.yml?query=branch%3Amain"><img src="https://github.com/fantuz/prolink/actions/workflows/homebrew.yml/badge.svg?branch=main" alt="Homebrew formula tests" height="20"></a>
  <br>
  <a href="#download-and-run"><img src="https://img.shields.io/badge/Windows-x64%20%7C%20Arm64-0078d4" alt="Windows x64 and Arm64 packages" height="20"></a>
  <a href="#download-and-run"><img src="https://img.shields.io/badge/macOS-Apple%20Silicon%20%7C%20Intel-333333" alt="macOS packages for Apple Silicon and Intel" height="20"></a>
  <a href="#download-and-run"><img src="https://img.shields.io/badge/Linux-x86--64%20%7C%20Arm64-6e5719" alt="Linux x86-64 and Arm64 packages" height="20"></a>
  <a href="#quick-install-cli"><img src="https://img.shields.io/badge/Homebrew-formula-FBB040?logo=homebrew" alt="Install the CLI using Homebrew" height="20"></a>
  <br>
  <a href="#serving-your-own-media-to-real-cdjs"><img src="https://img.shields.io/badge/PRO%20DJ%20LINK-USB%20%2F%20SD%20sharing-365aa2" alt="PRO DJ LINK player-source sharing" height="20"></a>
  <a href="#bridging-to-lighting-vj-and-show-software-osc"><img src="https://img.shields.io/badge/OSC-bridge-72509a" alt="OSC bridge for lighting, VJ and show software" height="20"></a>
  <a href="#offline"><img src="https://img.shields.io/badge/captures-offline%20replay-507269" alt="Offline capture replay" height="20"></a>
  <a href="#download-and-run"><img src="https://img.shields.io/badge/Windows-wired%20%2B%20offline-8250df" alt="Windows wired and offline CLI" height="20"></a>
  <br>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/built%20with-Rust-555555?logo=rust" alt="Built with Rust" height="20"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/MSRV-1.97-blue?logo=rust" alt="Minimum supported Rust version: 1.97" height="20"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPL--3.0--only-blue" alt="GPL-3.0-only license" height="20"></a>
  <a href="deny.toml"><img src="https://img.shields.io/badge/dependencies-license%20policy-507269" alt="Dependency license policy" height="20"></a>
  <a href="https://github.com/usr-ein/prolink/actions/workflows/ci.yml"><img src="https://github.com/usr-ein/prolink/actions/workflows/ci.yml/badge.svg?branch=main" alt="Original upstream CI" height="20"></a>
  <br>
  <a href="https://crates.io/crates/prolink"><img src="https://img.shields.io/crates/v/prolink?logo=rust&amp;label=upstream%20crate" alt="Upstream crate version on crates.io" height="20"></a>
  <a href="https://docs.rs/prolink"><img src="https://img.shields.io/docsrs/prolink?logo=docsdotrs&amp;label=upstream%20docs.rs" alt="Upstream API documentation on docs.rs" height="20"></a>
  <a href="https://github.com/fantuz/prolink/commits/main"><img src="https://img.shields.io/github/last-commit/fantuz/prolink/main" alt="Last commit on the fork’s main branch" height="20"></a>
  <a href="https://github.com/fantuz/prolink/issues"><img src="https://img.shields.io/github/issues/fantuz/prolink" alt="Open issues on the fork" height="20"></a>
  <a href="https://github.com/fantuz/prolink/pulls"><img src="https://img.shields.io/github/issues-pr/fantuz/prolink" alt="Open pull requests on the fork" height="20"></a>
  <br>
  <a href="docs/DECK-QUALIFICATION.md"><img src="https://img.shields.io/badge/upstream_deck_tests-CDJ--2000NXS_firmware_1.44-507269" alt="The upstream project reports tests on two CDJ-2000NXS on firmware 1.44" height="20"></a>
  <a href="#testing"><img src="https://img.shields.io/badge/tests-replay_of_real_captures-507269" alt="Tests replay network captures of real decks" height="20"></a>
  <a href="docs/PROTOCOL.md"><img src="https://img.shields.io/badge/protocol-documented-507269" alt="PRO DJ LINK protocol notes" height="20"></a>
  <a href="docs/EXPORT-INTEGRITY.md"><img src="https://img.shields.io/badge/USB_export-offline_check-507269" alt="Offline check of a rekordbox USB export" height="20"></a>
  <a href="docs/DESKTOP.md"><img src="https://img.shields.io/badge/Prolink_Desktop-graphical_app-365aa2" alt="Prolink Desktop graphical app" height="20"></a>
  <br>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Rust_edition-2024-555555?logo=rust&amp;logoColor=white" alt="Rust edition 2024" height="20"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/unsafe_Rust-forbidden_in_core_crates-2E7D32?logo=rust&amp;logoColor=white" alt="Unsafe Rust is forbidden in the core crates" height="20"></a>
  <a href="crates/prolink-cxx"><img src="https://img.shields.io/badge/C%2B%2B-binding-00599c?logo=cplusplus&amp;logoColor=white" alt="C++ binding" height="20"></a>
  <a href=".github/dependabot.yml"><img src="https://img.shields.io/badge/Dependabot-weekly-025E8C?logo=dependabot&amp;logoColor=white" alt="Weekly Dependabot updates" height="20"></a>
  <a href="CHANGELOG.md"><img src="https://img.shields.io/badge/changelog-on--the--wire_changes-507269" alt="Changelog, with the changes on the wire listed separately" height="20"></a>
  <br>
  <a href="https://fantuz.github.io/prolink/"><img src="https://img.shields.io/website?url=https%3A%2F%2Ffantuz.github.io%2Fprolink%2F&amp;label=website&amp;logo=github&amp;logoColor=white" alt="Project website" height="20"></a>
  <a href="https://github.com/fantuz/prolink/graphs/commit-activity"><img src="https://img.shields.io/github/commit-activity/m/fantuz/prolink" alt="Commit activity on the fork" height="20"></a>
  <a href="https://github.com/usr-ein/prolink"><img src="https://img.shields.io/badge/fork_of-usr--ein%2Fprolink-6e7781" alt="Fork of usr-ein/prolink" height="20"></a>
</p>
<!-- project-badges:end -->

<p align="center">
  <a href="https://github.com/fantuz/prolink/releases"><img src="https://img.shields.io/badge/Download-Releases-16794b?style=for-the-badge&amp;logo=github" alt="Download from GitHub Releases"></a>
</p>

Choose **Prolink Desktop** for a graphical app. These links download the latest stable build directly.

| System | Intel / AMD 64-bit | Arm64 |
| --- | --- | --- |
| Windows | [x64 installer](https://github.com/fantuz/prolink/releases/latest/download/Prolink-Desktop-x86_64-pc-windows-msvc-setup.exe) | [Arm64 installer](https://github.com/fantuz/prolink/releases/latest/download/Prolink-Desktop-aarch64-pc-windows-msvc-setup.exe) |
| Linux | [x86-64 tar.gz](https://github.com/fantuz/prolink/releases/latest/download/Prolink-Desktop-x86_64-unknown-linux-gnu.tar.gz) | [Arm64 tar.gz](https://github.com/fantuz/prolink/releases/latest/download/Prolink-Desktop-aarch64-unknown-linux-gnu.tar.gz) |

**macOS 15 or later** · [Universal DMG](https://github.com/fantuz/prolink/releases/latest/download/Prolink-Desktop-universal-apple-darwin.dmg) · [Universal app ZIP](https://github.com/fantuz/prolink/releases/latest/download/Prolink-Desktop-universal-apple-darwin.zip) · [Universal CLI](https://github.com/fantuz/prolink/releases/latest/download/prolink-universal-apple-darwin.zip)

The same download runs natively on Intel and Apple Silicon. Older versions
have separate downloads in their [release tables](https://github.com/fantuz/prolink/releases).

For terminal use, choose a **portable CLI ZIP** under [Releases → Assets](https://github.com/fantuz/prolink/releases). Check the download against `SHA256SUMS`. GitHub's **Source code** archives are for developers.

<p align="center">
  <a href="docs/DESKTOP.md"><img src="docs/images/choose-role.png" alt="Choose Share / Monitor, Test Deck or Virtual CDJ at startup" width="30%"></a>
  <a href="docs/DESKTOP.md#test-deck-try-an-export-without-a-cdj"><img src="docs/images/test-deck.png" alt="Test Deck showing a three-track demo playlist and three successful local file reads" width="39%"></a>
  <a href="docs/DESKTOP.md#virtual-cdj"><img src="docs/images/virtual-cdj.png" alt="Virtual CDJ in its idle state with category counting off" width="28%"></a>
  <br>
  <a href="docs/DESKTOP.md">Desktop guide</a> · <a href="#try-a-simulated-deck">Try a simulated deck</a> · <a href="docs/DESKTOP.md#compatibility-and-test-coverage">Compatibility</a>
</p>

Choose **Test Deck** for a self-contained demo or **Virtual CDJ** for an
experimental connection to rekordbox on the same computer. Both are
available since Prolink Desktop 0.8.0. Prolink 0.8.1 adds an experimental
[XDJ-RX3 USB Link Export helper](docs/RX3-USB-LINK-EXPORT.md) to the full CLI.

This is [Massimiliano Fantuzzi’s fork](https://github.com/fantuz/prolink) of
[usr-ein/prolink](https://github.com/usr-ein/prolink). The crates.io package and
API documentation linked above are maintained upstream.

A Pioneer **Pro DJ Link** implementation in Rust, both directions:

1. **Consume** — see the media in CDJs on the network, browse their libraries the
   way the LINK button does, and stream their tracks.
2. **Serve** — appear as another CDJ with a USB and an SD slot, and let real
   players browse and play a local rekordbox medium, or a stick of plain
   music files by its folders, as a CDJ offers one.

It is written from captures of real hardware: two CDJ-2000NXS on firmware 1.44,
37 pcapng sessions, and a working Python proof of concept and C++ port that
preceded it. Where the published reverse-engineering literature disagrees with
what the hardware does, the hardware wins and the doc comment says so.

> **Hardware evidence:** [upstream prolink](https://github.com/usr-ein/prolink)
> reports browse, load, playback, and analysis tests on two CDJ-2000NXS units
> running firmware 1.44. The packaged fork runs native CI and loopback tests;
> those do not qualify other models, firmware, or real rigs. See the
> [deck qualification checklist](docs/DECK-QUALIFICATION.md).
> See [deck limits and fault isolation](docs/LINK-RELIABILITY.md) for player
> numbers, discovery versus sharing, and a stage-by-stage LINK checklist.
>
> **Encrypted firmware:** CDJ-3000 3.64+ and CDJ-3000X 1.83+ can encrypt
> PRO DJ LINK. Prolink does not speak the encrypted form; `devices` names a
> deck it can hear but not decode. See [`docs/ENCRYPTED-LINK.md`](docs/ENCRYPTED-LINK.md).
>
> One known gap: the **key-matching indicator** does not light on a deck
> browsing this server, and every field we send has been byte-compared against
> a real CDJ serving the same medium without finding the difference. See
> [`work_log/028`](work_log/028-the-key-matching-indicator.md).

## Download and run

The [latest Prolink release](https://github.com/fantuz/prolink/releases/latest)
offers **Prolink Desktop** for a graphical workflow and **portable CLI ZIPs**
for scripting, library integrations and terminal use. Neither requires Cargo.
Verify your selected installer or archive against `SHA256SUMS`, not GitHub’s
auto-generated source ZIP.

### Quick install (CLI)

Each installer downloads the latest release for your OS and CPU and checks it
against `SHA256SUMS` before extracting. It installs for your user only,
without a service or firewall change.

```sh
# Linux (x64, Arm64) and macOS (Intel, Apple Silicon): installs to ~/.local/bin
curl -fsSL https://raw.githubusercontent.com/fantuz/prolink/main/install.sh | sh
```

```powershell
# Windows (x64, Arm64): installs to %LOCALAPPDATA%\Programs\prolink\bin and adds it to your PATH
irm https://raw.githubusercontent.com/fantuz/prolink/main/install.ps1 | iex
```

```sh
# Homebrew (macOS, Linux)
brew tap fantuz/prolink https://github.com/fantuz/prolink
brew install fantuz/prolink/prolink
```

`install.sh` accepts `--version vX.Y.Z`, `--dir DIR`, `--from-source` and
`--uninstall`. `install.ps1` accepts `-Version`, `-InstallDir`, `-Uninstall`
and `-NoModifyPath`. From 0.6.0 every package is also published under a
version-free name, so scripts can fetch
`https://github.com/fantuz/prolink/releases/latest/download/prolink-<rust-target>.zip`.

### Prolink Desktop

- **Windows x64 or Arm64:** run the matching Prolink Desktop Setup for your
  account from the release's Desktop column. Setup adds a Start menu shortcut
  and uninstall entry. It does not add a system service or modify firewall rules.
- **macOS 15+ on Intel or Apple Silicon** uses SwiftUI from v0.8.5. Open the
  universal DMG and drag **Prolink Desktop.app** to **Applications**, then
  eject the image. The ZIP contains the same app. Desktop runs without
  Homebrew, Python or Tcl/Tk. The Homebrew formula is optional for CLI users.
  Starting with v0.8.4, both the release app and
  the standalone CLI require Developer ID signing and Apple notarization.
  See [Mac download verification](packaging/README.md#verify-a-mac-release).
- **Linux x64 or Arm64:** extract the Desktop TAR.GZ and open `ProlinkDesktop` from the
  extracted folder. An X11/XWayland graphical session is required.

Opening the app is offline. Select an active wired adapter, then click
**Scan once** or **Monitor decks** to listen without announcing. On Mac,
use **Scan for 12 seconds** or **Listen continuously**.
**Check USB export** runs locally
and can save a JSON report. **Share export** requires explicit confirmation and
serves only the selected classic export, not your entire desktop library.
Use **Stop sharing** to eject.

### Try a simulated deck

Choose **Test Deck → Try demo**. Select a track and click **Open / test load**
to test the database and file servers on this computer. The three synthetic
tracks live in memory. You can also choose a classic rekordbox USB export.
Neither option needs a CDJ or an Ethernet adapter.

The full CLI offers the same loopback session.

```sh
prolink test-deck --demo
prolink test-deck --demo --playlist 1
prolink test-deck --demo --track 2
```

The last command reads three regions of a generated WAV file. See
[the Desktop guide](docs/DESKTOP.md#test-deck-try-an-export-without-a-cdj)
for what this checks and how to try your own export.

### Try Virtual CDJ with rekordbox

Choose **Virtual CDJ** in Prolink Desktop or the native preview
or run `prolink virtual-cdj --seconds 45`. This experimental role sends
idle player 2 to rekordbox on this computer. Open EXPORT mode and look for
LINK. No database request is made unless you select the root count option.

**Use a disposable collection and an isolated network.** Prolink sends to
loopback only, but rekordbox can share its collection over Wi-Fi or Ethernet.
Disconnect LINK in rekordbox when finished. See the
[Virtual CDJ guide](docs/DESKTOP.md#virtual-cdj) for the optional one-time check.

### Portable command-line tools

Extract the ZIP into a local folder you control. Use the executables in
`bin/`.

| Platform | What to run after extraction |
| --- | --- |
| Windows x64 or Arm64 | Use `bin/prolink-offline.exe` for USB export checks and saved captures. Use `bin/prolink.exe` for Test Deck, Virtual CDJ and wired LINK. |
| macOS Intel or Apple Silicon | `bin/prolink` for offline checks and live LINK. |
| Linux x64 or Arm64 | `bin/prolink` for offline checks and live LINK. |

From the extracted folder, check `./bin/prolink --version` (PowerShell:
`.\bin\prolink.exe --version`). Both local deck modes work without a
wired adapter. The portable tools run on demand and install no service.

**Recordbox users:** Use the helper included in compatible Recordbox binary
packages. **Library Workbench users:** Follow the
[optional offline-helper setup](https://github.com/fantuz/rekordbox-migration-helper/blob/main/docs/USB-EXPORT-INTEGRITY.md#set-up-the-optional-helper);
it requires the hash of the extracted executable, not the ZIP.

Adapter listing, `devices`, and `status` without `--announce` are passive.
`doctor`, `tracks`, `phrases` and `pcap` read local inputs. `osc` without
`--announce` is passive on LINK and sends OSC only to the target you name. Announcing, sharing, and
directly querying a deck can send traffic. Use a dedicated wired DJ network
and start sharing only when you intend to expose the selected export.

### Build this fork from source

Use this path if you are developing Prolink or need a custom build. Clone
this repository, use its pinned Rust toolchain, and run
`cargo build --release --locked -p prolink-cli --bin prolink`.
For the offline-only companion, select `--no-default-features --bin prolink-offline` instead.
See [packaging and rebuild instructions](packaging/README.md). The crates.io
package and [docs.rs API documentation](https://docs.rs/prolink) are maintained
upstream and are not a substitute for these fork packages.

### Seeing what is on the network

```sh
prolink devices --watch                     # who is here, as it changes
prolink status --watch                      # tempo and beat/bar phase, passively
prolink status --watch --announce           # ...plus the loaded track and who is master
```

Tempo and phase come from beat packets, which are broadcast. The loaded track,
the play state and the **tempo master** are published only in status packets,
which a player unicasts to peers that have announced themselves — so those need
`--announce`, which takes a device number outside the 1–6 player range and
cannot collide with hardware.

### Bridging to lighting, VJ and show software (OSC)

```sh
prolink osc --target 127.0.0.1:9000              # beats and tempo master, passively
prolink osc --target 192.168.1.50:7000 --announce # ...plus play state, sync and on-air per player
```

Every beat, tempo change, master handover and stop becomes an OSC 1.0
message such as `/prolink/master/beat 1 128.0 2`, for Resolume,
TouchDesigner, QLab, Max or a lighting desk. See [`docs/OSC.md`](docs/OSC.md)
for the address space. Ableton Link, MIDI clock and LTC timecode are tracked in
[#32](https://github.com/fantuz/prolink/issues/32),
[#33](https://github.com/fantuz/prolink/issues/33) and
[#35](https://github.com/fantuz/prolink/issues/35).

### What media the players have

```sh
prolink media                               # every player's slots, named and counted
```

```text
device 1 — CDJ-2000nexus at 169.254.103.172
  USB  SAM2 — 692 tracks, 35 playlists — 14.9 GiB free of 29.8 GiB
  SD   empty
```

This transmits, and for two reasons. Whether a slot holds anything is published
only in status packets, which a player unicasts to peers that have announced
themselves; the label and the counts are a separate question-and-answer on
UDP 50002, and a deck replies to it in about a millisecond.

### Reading another player's media

```sh
prolink rpcinfo 169.254.244.181                       # does it serve NFS?
prolink pull-db 169.254.244.181 --slot usb            # fetch its export.pdb
prolink tracks export.pdb                             # ...and read it
prolink browse 169.254.244.181 --slot usb             # the root menu, as LINK shows it
prolink browse 169.254.244.181 --slot sd --tracks
prolink browse 169.254.244.181 --slot usb --search "gesaffelstein"
prolink browse 169.254.244.181 --slot usb --track 366 # metadata and the path a load reads
```

`pull-db` sends file requests to the selected deck without claiming a player
number. `browse` also announces first because dbserver requires a browsable
player number (1–4). These are active operations, unlike `devices`.

### Serving your own media to real CDJs

Use a dedicated wired Ethernet interface and a test export, not your whole
collection. On Linux and macOS, run from the unpacked ZIP:

```sh
./bin/prolink serve --interface "<wired adapter>" --usb "/path/to/export"
```

For Windows, use the [Windows wired LINK instructions](#windows-wired-link)
and a classic Device Library export. Real decks require the helper to bind
UDP 111 and TCP 12523. If a port is busy or not available to the user running
the helper, sharing cannot become ready. Do not elevate the whole Recordbox
app or change global firewall or port policy to get around a bind error.

On Linux and macOS, a second USB stick presented with `--sd` appears to a CDJ as an SD card, which is
exactly what it expects to see. Both media are served over one dbserver
connection and told apart by the slot byte in each request.

On Linux and macOS, a stick with no `PIONEER/rekordbox/export.pdb` is served by its folders, the
way a CDJ serves a stick rekordbox never saw: a player's LINK shows one
category, FOLDER, and a file's tags are read when a player first asks about
it. What a player is told is in
[`emu-captures/PLAIN-STICKS.md`](emu-captures/PLAIN-STICKS.md) §10.1, and how we
differ from a CDJ in `docs/PROTOCOL.md` §8.

Ctrl-C **ejects** before it stops, the way pulling the stick out of a real deck
does: the slot goes unmounting, the players reading from it send `UMNT` and let
go, and only then do the servers close. Two to three seconds when a deck is
actually reading, about half of one when none is. A second Ctrl-C skips the wait
and leaves whoever was reading holding a stale mount.

### Experimental XDJ-RX3 USB Link Export

The [computer-source guide](docs/RX3-USB-LINK-EXPORT.md) describes
`link-export` for a dedicated RX3 USB network adapter. Recordbox supervises
MIDI activation and a read-only classic export. The RX3 plays the music.
This mode is separate from `serve --usb` and awaits a hardware test.

### Offline

```sh
prolink pcap run.pcap                       # what Pro DJ Link traffic is in a capture
prolink phrases /path/to/PIONEER/USBANLZ/P016/0000875E/ANLZ0000.EXT   # phrase analysis
prolink doctor /path/to/export --check-analysis
```

On Windows PowerShell: `prolink-offline.exe doctor 'E:/' --json --check-analysis`.
Pass the root of the USB-style export, not the database file. The checker does not modify the media,
open network sockets, or try to decode entire audio tracks. It checks classic
Device Library references and optionally reads ANLZ sidecars. Use the JSON
report for automation and review it before sharing, since it can contain track
paths from the export. See [the report format and exit codes](docs/EXPORT-INTEGRITY.md).

If `exportLibrary.db` is present, the checker reports **OneLibrary detected**.
Builds with the `onelibrary` feature (`cargo build --release --locked -p prolink-cli --features onelibrary`)
also open it read-only and report its track and playlist counts, missing
audio files and unsafe paths; Prolink never writes or serves that catalog.
A valid classic report is not proof that the OneLibrary playlists match. See [AlphaTheta’s OneLibrary
FAQ](https://rekordbox.com/en/support/faq/onelibrary-7/).

For real players, use the [deck qualification procedure](docs/DECK-QUALIFICATION.md)
to compare browse, load and seek timings on a disposable export. The report
helper records observations without opening sockets. Windows downloads include
a wired CLI and a separate file-only CLI.


### Windows wired LINK

Use a dedicated Ethernet switch with no uplink. These commands do not choose a
default adapter; copy the exact eligible name shown by `interfaces`.

```powershell
.\prolink.exe interfaces
.\prolink.exe --interface 'Ethernet' devices
.\prolink.exe --interface 'Ethernet' status --watch
.\prolink.exe --interface 'Ethernet' pull-db 169.254.42.6 --slot usb --output 'cdj-export.pdb'
.\prolink.exe --interface 'Ethernet' browse 169.254.42.6 --slot usb --tracks
.\prolink.exe --interface 'Ethernet' serve --usb 'E:/'
```

The selected physical adapter must have a link-local IPv4 address
(`169.254.x.x/16`). Use the player address shown by `devices`. `pull-db` copies
its classic catalog to a new file without claiming a player number; some
players may refuse an unannounced peer. `browse` joins LINK using a free
player number and never starts a share. Sharing requires a local classic
Device Library export. Windows `status` listens for broadcast beats. It can
show tempo and phase. Track, play state and tempo master require active
announcements, so Windows leaves those fields unknown.
The command does not change Windows network policy, firewall settings or
privileges. Press Ctrl+C once for graceful eject. See the
[Windows wired LINK guide](docs/WINDOWS-LINK-EXPERIMENT.md) for the deployment
limits and real-deck verification procedure.

## Release versions

The fork’s GitHub releases use `vMAJOR.MINOR.PATCH` tags, with the same
number in `VERSION` and the packaged CLI. For example, `v0.5.0` in this
repository is the fork’s release based on upstream 0.5.0, not the upstream
tag or a crates.io publication. Use the fork release link when sharing a download.

## Why this exists

Looking for something else? See [Prolink and similar projects](docs/COMPARISON.md)
for how Prolink compares with beat-link, Beat Link Trigger, prolink-connect,
python-prodj-link, vynull and others, and which one fits which job.

The reference projects in this space are all *consumers*: they watch a Pro DJ
Link network and read from it. Serving — being the device a CDJ browses and
loads from — needs a different set of things to be right, and most of them fail
**silently**:

- A device number outside 1–4 is accepted in full and then never browsed.
- A slot not advertised in a status packet is a slot no player will ask about.
- Answering an unknown dbserver request with an error makes a deck fetch the
  root menu and disconnect without opening anything.
- Without a portmapper on UDP/111 a deck retries `GETPORT` once a second
  forever and never falls back to the well-known ports.
- Hand a player the analysis bytes rekordbox wrote and the waveform does not
  draw; hand it the wrong container byte and it fetches the whole file and then
  refuses to decode it.

None of those produce an error message anywhere. This library encodes each of
them — several of them in the *type system*, so the mistake cannot be written.

## Layout

| Crate | | What |
|---|---|---|
| [`prolink-proto`](crates/prolink-proto) | [![crates.io](https://img.shields.io/crates/v/prolink-proto.svg)](https://crates.io/crates/prolink-proto) | The wire codecs. No I/O, no clock. UDP 50000 discovery, UDP 50001 beats, UDP 50002 status, TCP 1051 dbserver, ONC RPC v2 / NFSv2, and the ANLZ→wire analysis transforms. |
| [`prolink-rekordbox`](crates/prolink-rekordbox) | [![crates.io](https://img.shields.io/crates/v/prolink-rekordbox.svg)](https://crates.io/crates/prolink-rekordbox) | Classic Device Library `export.pdb`, selected ANLZ fields, device settings, and the joined USB library model. |
| [`prolink-capture`](crates/prolink-capture) | [![crates.io](https://img.shields.io/crates/v/prolink-capture.svg)](https://crates.io/crates/prolink-capture) | Reading Pro DJ Link traffic out of pcap/pcapng, with TCP reassembly. What lets the codecs be tested against real hardware traffic. |
| [`prolink`](crates/prolink) | [![crates.io](https://img.shields.io/crates/v/prolink.svg)](https://crates.io/crates/prolink) | Sockets, timers and state machines: discovery, the virtual CDJ, the NFS and dbserver clients and servers, and the shared adapter rules (`adapters`). |
| [`prolink-cli`](crates/prolink-cli) | [![crates.io](https://img.shields.io/crates/v/prolink-cli.svg)](https://crates.io/crates/prolink-cli) | The `prolink` binary (live LINK, OSC bridge) and `prolink-offline` (file-only), plus a `prolink_cli` library (doctor, Test Deck, share-line contract) that the native Desktop reuses. Optional `onelibrary` feature. |
| [`prolink-cxx`](crates/prolink-cxx) | [![crates.io](https://img.shields.io/crates/v/prolink-cxx.svg)](https://crates.io/crates/prolink-cxx) | A C++ binding over `prolink`, generated by [`cxx`](https://cxx.rs). The one crate that does not inherit the workspace's `unsafe_code = "forbid"`. |
| [`prolink-win-net`](crates/prolink-win-net) | fork only | The Windows-only Win32 calls (wired adapter discovery and binding), kept apart so every other crate can forbid `unsafe`. Not published to crates.io. |
| [`prolink-desktop`](crates/prolink-desktop) | fork only | The native Prolink Desktop preview (eframe/egui, glow). Built as CI artifacts; not published to crates.io. |

Outside the crates:

| Path | What |
|---|---|
| [`fuzz/`](fuzz) | cargo-fuzz targets for every network and file parser ([`docs/FUZZING.md`](docs/FUZZING.md)). Its own workspace, built with nightly. |
| [`desktop/`](desktop) | Prolink Desktop, the SwiftUI Mac and Python/Tk Windows and Linux front ends for the CLI ([`docs/DESKTOP.md`](docs/DESKTOP.md)). |
| [`packaging/`](packaging) | Reproducible CLI and Desktop packaging, release verification and the Homebrew formula generator. |
| [`install.sh`](install.sh), [`install.ps1`](install.ps1), [`Formula/`](Formula) | Verified installers and the Homebrew tap. |
| [`captures/`](captures), [`emu-captures/`](emu-captures) | Committed pcap corpus of real CDJ traffic that the tests replay. |
| [`testdata/export.pdb`](testdata), [`deckA-usb.pdb`](deckA-usb.pdb) | A real 651-track rekordbox `export.pdb`, read off the stick, and the same database as the CDJ held it while playing. They differ only in the header write counter (F13). Both are test and fuzz fixtures. This is a rekordbox DeviceSQL file, not an Arduino or debugger `.pdb`. |
| [`work_log/`](work_log) | How each piece was worked out, in order. |

## Design

Read [`CONVENTIONS.md`](CONVENTIONS.md) before contributing. The short version:

- **Parse, don't validate.** Checks happen once, at the boundary, and the result
  is a value whose type records that the check passed. `DeviceNumber` is
  non-zero. `BrowsableDeviceNumber` is 1–4. `PrefixWord` cannot be zero, because
  zero stops the waveform drawing. A `CdjStatus` is proof that the buffer is
  long enough for every field its accessors read.
- **Byte-exactness is a feature.** The goal is to be indistinguishable from a
  real CDJ, so packets we do not fully understand are built from captured
  skeletons with only understood fields substituted, and decoding preserves
  every byte so a captured packet re-encodes exactly.
- **Provenance in the doc comment.** Every non-obvious constant carries the
  finding that establishes it, and where a value is reproduced without being
  understood, the comment says so in those words.

## What Prolink reads from a rekordbox export

Prolink is an independent GPL-3.0-only implementation. It is not AlphaTheta
rekordbox, does not bundle its code, and is not endorsed by AlphaTheta.

| Data | Support in Prolink |
| --- | --- |
| Classic Device Library (`PIONEER/rekordbox/export.pdb`) | Read-only DeviceSQL parsing for track metadata, playlist order, and the references used by the player-source share. |
| Referenced ANLZ files (`.DAT`, `.EXT` and other recognized sidecars) | The built-in reader handles selected analysis data. `doctor --check-analysis` checks container and tag framing, not the meaning of every tag or whether a deck can play the track. |
| OneLibrary (`PIONEER/rekordbox/exportLibrary.db`) | `doctor` reports its presence. With the `onelibrary` build feature it opens the encrypted SQLite catalog read-only and checks tracks, playlists and audio paths. Prolink does not write or serve this catalog. When both formats are present, a passing report covers only the classic catalog. |
| Desktop `master.db`, backup ZIPs and collection XML | Outside the classic USB reader’s scope. Desktop inspection and migration are separate jobs handled by tools such as [Library Workbench](https://github.com/fantuz/rekordbox-migration-helper). |

The local checker never contacts a deck or decodes audio. The virtual player
shares a supported export as a player’s USB source. The separate
[RX3 computer source](docs/RX3-USB-LINK-EXPORT.md) uses the classic catalog too.
[AlphaTheta distinguishes Device Library from OneLibrary](https://alphatheta.com/en/information/important-notice-for-customers-using-usb-devices-with-our-dj-equipment/).
See the [checker contract](docs/EXPORT-INTEGRITY.md), the
[reader source](crates/prolink-rekordbox/src/lib.rs), and Deep Symmetry’s
[DeviceSQL](https://djl-analysis.deepsymmetry.org/rekordbox-export-analysis/exports.html)
and [ANLZ](https://djl-analysis.deepsymmetry.org/rekordbox-export-analysis/anlz.html) notes.
[rekordcrate](https://github.com/Holzhaus/rekordcrate) is another open-source
reader for device exports; Prolink’s built-in media reader is its own implementation.

### What the sibling projects can share

- **A common test fixture:** generate a small classic export with Unicode paths,
  playlist order and repeats, optional or missing analysis, and a OneLibrary
  presence marker. Compare finding codes and ordered references in Prolink,
  Recordbox, and Library Workbench. Include each known layout and case variant
  as a separate fixture; don’t silently rewrite catalog paths.
- **From Recordbox and Workbench to Prolink:** compare the read-only checker’s
  diagnostics with the actual share staging rules. In particular, report when
  an export may open locally but cannot be staged by this sharing path. Keep
  that separate from player-specific codec or firmware claims.
- **From Prolink to both apps:** reuse the versioned `doctor` report and its
  explicit bounds, and test from immutable fixtures with pinned versions.
  Prolink’s DeviceSQL [stable digest](crates/prolink-rekordbox/src/pdb.rs) also
  illustrates how to ignore a known volatile header counter when comparing
  equivalent captures; keep whole-file SHA-256 for download verification.
  Run deck tests separately and record model, firmware and observed results.

## Testing

```sh
cargo test --workspace                                   # automated tests; no physical deck needed
PROLINK_CAPTURES=/other/captures cargo test --workspace   # ...against a different corpus
```

The corpus replay is the test that matters, and it needs nothing set up: the
272 MB of traffic it replays is committed, in [`captures/`](captures/). It reads
37 pcap and pcapng captures of two CDJ-2000NXS and pushes every datagram through
the codecs: 9,308 discovery packets that must re-encode byte for byte, 46,103
status packets, 5,594 beat packets, 65,705 dbserver messages whose framing must
account for the stream exactly, and 60,138 ONC RPC calls that must parse into the
shape their procedure implies. Zero failures. A checkout without the captures —
the published crates carry none — makes those tests skip, and a committed fixture
floor keeps them meaningful anyway.

Fuzzing is separate: see [`docs/FUZZING.md`](docs/FUZZING.md). CI runs every
parser under libFuzzer on each parser change and weekly.

`crates/prolink/tests/loopback.rs` runs this library's servers against its own
clients over loopback: a real 651-track `export.pdb` served, browsed, drilled,
sorted, searched, and pulled back byte for byte. Two implementations agreeing is
weaker evidence than one agreeing with a CDJ — that is what the corpus is for —
but it is what proves the wiring.

## Licence

GPL-3.0-only. See [`LICENSE`](LICENSE).

The protocol knowledge behind this comes from the author's own captures of the
author's own hardware. Reference projects in this space were read for context;
no code was copied from any of them.
