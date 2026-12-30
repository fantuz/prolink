# Changelog

What changed between releases of the prolink crates, and above all what
changed **on the wire**. A real CDJ sees only the wire, so every change there
is listed under its own heading, with the capture that justifies it.

Releases before 0.4.0 are described by their tags (`v0.1.0` to `v0.3.0`) and
by [`work_log/`](work_log/README.md).

## Unreleased

- `doctor` keeps the OneLibrary warning when it rejects a track path and
  omits that path from the report. Tools reading schema 1 can still use
  the other findings and the catalog counts (#88).

## 0.8.5 (fantuz fork)

### Desktop and installation

- On macOS 15 or later, use SwiftUI for Share / Monitor, Test Deck and
  Virtual CDJ. Ship one universal app, CLI and disk image. Verify the native
  builds before signing and test the same signed result on both CPUs.
- Restore an off-screen window, bring it forward on reopen and cancel the
  startup helper when quitting. Check a real first launch, idle CPU and Quit.
- Preserve CPU-specific stable links and support both manifest formats in
  the Homebrew generator. See the [release notes](releases/v0.8.5.md).
- Windows C++ bridge builds keep media selection explicit. A drive letter
  cannot become an automatic mount identity. Unix device IDs are unchanged.

### Protocol compatibility

- The codec now reads complete words and records in typed chunks. Partial
  VBR words still round-trip and truncated beat records add no marker.
  The wire format is unchanged.

## 0.8.4 (fantuz fork)

### Mac downloads

- Prolink Desktop and the command-line tool now use Developer ID signing and
  Apple notarization on Intel and Apple Silicon. Desktop carries a stapled
  ticket for offline checks. The release verifies the signed helper against
  the standalone CLI before publishing the downloads and their checksums.

### On the wire and local exports

- XDJ-RX3 USB Link Export rejects late announcements after timeout and
  closes idle database connections when sharing stops. Pending file reads
  recheck access before replying. See the [Recordbox companion guide](docs/RX3-USB-LINK-EXPORT.md#companion-application).
- Classic exports reject a database outside the chosen volume and ignore
  external settings. Test Deck opens a loopback file server only for a
  selected track and rejects an explicit network adapter.
- The Virtual CDJ check keeps the same local query listener for all four
  simulated sessions, including the desktop owner's two stop checks.

### Capture tools

- The capture library and emudump now use `etherparse` 0.21.2. CI audits both
  lockfiles. See [#71](https://github.com/fantuz/prolink/pull/71).

## 0.8.3 (fantuz fork)

### On the wire

- The simulated uptime counter in beatgrid (`0x4602`) and detail waveform
  (`0x4a02`) replies now stops at `0xffffffff` after 29 h 7 min 37.6 s.
  It used to fall to 1. The first four prefix words, beat records and
  waveform samples stay unchanged. The [offline tests](docs/TESTING.md#beatgrid-timing-and-server-uptime)
  check both replies across the boundary.

## 0.8.2 (fantuz fork)

### On the wire

- No packet formats changed. The RX3 computer source now clears database
  and file access as soon as the run ends or its future is dropped, even
  when a library caller keeps the source alive. Explicit shutdown still
  sends the departure packet for a joined player.

### Packages

- Include [the testing guide](docs/TESTING.md) in each CLI source bundle.
  Archive verification checks for the guide. The CDJ and XDJ links in
  the release notes point to the matching tagged revision.
- Update the Windows file-locking dependency to fs4 1.1.1 and the CI
  installer action to 2.91.1.

## 0.8.1 (fantuz fork)

### On the wire

- Identify the XDJ-700, XDJ-1000 and XDJ-1000MK2 in passive discovery.
  Expose the BPM-only sync flag and a separate XDJ-700 jog pitch reading.
  The sustained tempo and outgoing packets are unchanged. See the
  [four-player simulation](docs/TESTING.md#xdj-family-checks-without-a-deck).
- Distinguish the CDJ-3000X from a rekordbox computer in the passive
  device list. Estimate playback on an original CDJ-2000 from transport
  and motion when the newer playback flags are unavailable. See
  [CDJ monitoring tests](docs/TESTING.md) for the capture and simulation limits.
- [#57](https://github.com/fantuz/prolink/pull/57) adds a separate XDJ-RX3
  computer source. The new command waits for a matching announcement,
  probes for an available computer number and answers SOURCE queries.
  It serves RX3 browse and track requests through RemoteDB and exposes
  listed audio through a read-only virtual NFS root on the USB adapter.
  The computer portmapper uses UDP 50111. The regular player source
  retains UDP 111 and the previous framing.
- The [RX3 guide](docs/RX3-USB-LINK-EXPORT.md) identifies the interoperability
  references, connection requirements and outstanding physical tests.
  Automated coverage uses synthetic packets and loopback transfers.

### Packages

- The full CLI includes `link-export` for use with a supervising MIDI
  owner such as Recordbox. The file-only CLI excludes it. Package checks
  exercise help, rejection of missing adapters and guide inclusion.
- No new dependencies. Test Deck and Virtual CDJ remain separate modes.

## 0.8.0 (fantuz fork)

### On the wire

- **Compact rekordbox replies** ([#54](https://github.com/fantuz/prolink/pull/54)).
  The database client previously rejected the introduction from rekordbox
  7.3.0 on Windows. `Message::decode_reply` now accepts two argument tags
  for an introduction, root acknowledgement or menu header and zero for
  a menu footer in the matching request context. The client still checks
  transaction IDs. Server decoding and outgoing messages retain the
  twelve-byte tag list. Tests cover fragmented, adjacent and malformed
  frames and replay the existing capture corpus.
- **Experimental Virtual CDJ** ([#55](https://github.com/fantuz/prolink/pull/55)).
  Starting the player sends keepalives and idle status for player 2 to
  `127.0.0.1` on UDP 50000 and 50002. Opting into `--root-count` adds a
  local service lookup on TCP 12523, an introduction and one root menu
  check. The client closes the database connection after the check.
  **Disconnect LINK in rekordbox separately.** Its own service can share
  the collection on other interfaces.
- **Passive Windows beat monitoring** ([#52](https://github.com/fantuz/prolink/pull/52)).
  `prolink.exe --interface Ethernet status --watch` listens on UDP 50001
  without claiming a player number. Use the adapter name from `interfaces`.
  Track, play state and tempo master remain unknown in passive mode.
  Windows rejects `status --announce`.

### Desktop and CLI

- **Test Deck → Try demo** and `prolink test-deck --demo` browse a
  synthetic three-track playlist in memory. A test load reads the start,
  middle and end of a generated WAV through loopback NFS. The demo has
  no analysis files. Classic exports keep their existing JSON report
  format ([#52](https://github.com/fantuz/prolink/pull/52)).
- **Virtual CDJ** opens idle in both desktop apps. Start it explicitly or
  run `prolink virtual-cdj`. The default is 45 seconds. The full CLI and
  native preview accept 5–120 seconds. The optional count reports only
  the server number and number of categories. `prolink-offline` stays
  file-only ([#55](https://github.com/fantuz/prolink/pull/55)).
- **CLI installers** extract only the executables. PowerShell checks
  both helpers before replacing an installation and respects
  `-NoModifyPath` on install and uninstall. The shell installer checks
  explicit version strings more strictly ([#47](https://github.com/fantuz/prolink/pull/47)).
  The [README](README.md#download-and-run) now links directly to desktop
  downloads by platform ([#53](https://github.com/fantuz/prolink/pull/53)).

### Rust API

- `prolink::local_cdj::run` reports `Started` and `Linked` events.
  Dropping the future stops the simulated player.
- In `prolink_cli::test_deck`, callers converting parsed arguments should
  use `Request::<Source>::try_from(args)?` in place of `Request::from(args)`.
  A request built with a `PathBuf` still works. `Source::Demo` selects
  the in-memory library.

### Validation

- New regression tests cover populated `GET_BEAT_GRID` replies after
  positive and negative shifts, fractional edits and a cleared `PQT2`
  mirror. The current server preserves the raw `PQTZ` beat records.
  Test Deck also checks missing and edited analysis through a disposable
  export ([#51](https://github.com/fantuz/prolink/pull/51),
  [#53](https://github.com/fantuz/prolink/pull/53)). Matching hardware
  captures are still needed for [#49](https://github.com/fantuz/prolink/issues/49).
- An instrumented client reached eight top-level categories in rekordbox
  7.3.0 on Windows. The final client passed simulated compact and padded
  reply tests. A separate local export test verified 16 beat positions,
  a hot cue, both waveforms and the full WAV over NFS. See
  [compatibility and test coverage](docs/DESKTOP.md#compatibility-and-test-coverage)
  for the limits of these checks.

## 0.7.1 (fantuz fork)

Stability fixes from the runtime audit ([#37](https://github.com/fantuz/prolink/issues/37),
[#38](https://github.com/fantuz/prolink/issues/38), [#39](https://github.com/fantuz/prolink/issues/39)),
and the protocol follow-ups from the same audit: the deck-style media query
policy in the library ([#41](https://github.com/fantuz/prolink/issues/41)),
mixers in the monitor ([#40](https://github.com/fantuz/prolink/issues/40)),
mixer number assignment ([#42](https://github.com/fantuz/prolink/issues/42))
and the CDJ-3000 absolute position ([#34](https://github.com/fantuz/prolink/issues/34)).
The mixer and CDJ-3000 decodes are **literature-only** (Deep Symmetry's DJ Link
analysis): no DJM or CDJ-3000 is in `captures/`. All API changes are additive.

### On the wire

- **TCP keepalive on accepted dbserver connections** (30 s idle, then a
  probe every 10 s, 3 probes; where a platform has no per-socket interval or
  count, only the idle time is set). Keepalive probes are empty TCP segments:
  no Pro DJ Link message is new or different.
- **Media queries (`0x05`) are sent the way a deck sends them, from the
  library** ([#41](https://github.com/fantuz/prolink/issues/41)). The C++
  binding now uses `VirtualCdj::ask_due_media`, which follows the policy it
  already had (a player's slot once when its status shows it loaded, then
  every 5 s until answered; never a mixer, never an empty slot), so its
  traffic is unchanged. `prolink media` now uses
  `VirtualCdj::survey_loaded_media` and so sends **fewer** queries than
  before: none to mixers or rekordbox, none for empty or already described
  slots. The query packet itself is unchanged.
- The mixer, on-air, number-assignment and position decodes below only read;
  nothing new is transmitted.

### Fixed

- **A tempo master held by a DJM no longer expires after 3 s**
  ([#40](https://github.com/fantuz/prolink/issues/40)). When a deck handed
  master to the mixer (`0x21` in `0x9f`), nothing refreshed the claim and the
  monitor reported `TempoMaster(None)` three seconds later. A mixer's beats,
  which it sends continuously, now keep its mastership fresh, and the mixer's
  own status (`0x29`, literature only) sets and moves it, so a mixer that was
  master before the monitor started is seen too.
- **Discovery types `0x01` and `0x03` are logged and their number recorded**
  ([#42](https://github.com/fantuz/prolink/issues/42), still open). A `0x03`'s
  number now goes into `numbers_seen`, so a claim steers around it; nothing
  honours an assignment yet. The `0x03` layout matches the one an emulated
  CDJ-2000nexus sends (`emu-captures/E10`–`E20`); the mixer's use of it is
  literature only. Each (sender, number) is logged at info level once and at
  debug level after that (at most 64 remembered), so a repeating DJM or an
  emulated deck answering every joiner no longer fills the log.
- **A deck that loses power no longer holds a dbserver slot forever.** Besides
  keepalive, when all 32 connections of a listener are taken the session idle
  longest is closed for the newcomer, with a warning, instead of the newcomer
  being dropped with a debug line. If every session is busy (each has a 10 s
  I/O deadline) the newcomer is refused with a warning.
- **The dbserver request buffer is capped at 1 MiB.** A client that sends that
  much without completing a request is dropped; before, one connection could
  pin about 200 MB.
- **A served medium's analysis and artwork caches are bounded.** Analysis is
  cached only for track ids the library has (a made-up id from the wire is
  answered empty and not remembered), and both caches keep what was asked
  for lately within a byte budget (`ANALYSIS_BUDGET`, 16 MiB; artwork shares
  `COVER_BUDGET`, 4 MiB), least recently asked for first out. A loaded
  track's analysis and artwork stay for as long as the medium is served, as
  plain covers already did.
- **Discovery remembers at most 64 sources of undecodable datagrams**, dropping
  the least recently seen. The once-per-source warning is kept; sources new
  after the table overflowed are logged at debug level, with one warning for
  the overflow.
- **Desktop: saving the check report no longer blocks the window** and a
  failed write removes the partial file (it never touches an existing one).
  If the background worker has stopped, the save says so instead of showing
  "Saving the report..." forever.
- **Desktop: the share log keeps reading through any stall.** "No data yet"
  and timeouts from the helper's pipe are waited out for as long as they last
  (before, 5 s of them ended the log); on a hard error the part of a line
  already read is shown before the reason the log stopped. No wire change.

### New

- `prolink::serve::medium::ANALYSIS_BUDGET`.
- **Deck-style media queries in `prolink`** (#41): `MediaQueryPolicy`,
  `MEDIA_RETRY`, `VirtualCdj::ask_due_media` and
  `VirtualCdj::survey_loaded_media`. `VirtualCdj::survey_media` keeps its old
  behaviour (both slots of every online device) and is documented as
  superseded.
- **On air per player** (#40): `Monitor::on_air`, from a mixer's
  channels-on-air packet while fresh, otherwise the deck's own status flag.
  It is `None` until a mixer has been heard (a decoded mixer packet, or any
  device numbered `0x21` or above): without one a deck's clear flag says
  nothing. A change of on-air alone is now a `MonitorEvent::Status`. OSC
  sends `/prolink/player/<n>/onair` (`-1` while unknown) after every `status`
  message (`docs/OSC.md`); a DJM's on-air packet is broadcast, so a change it
  reports is forwarded as `status` and `onair` even without `--announce`
  (with the status fields unknown). The C++ binding has
  `Session::player_on_air`.
- **Mixer status `0x29`** (#40, literature only):
  `prolink_proto::status::MixerStatus`, read with `MixerStatus::from_packet`
  from the `Packet::Other` that `status::decode` still returns. Only subtype
  `0x00` (byte `0x20`) is read as a mixer status; rekordbox's kind `0x29`
  with subtype `0x01` stays `Packet::Other`.
- **Mixer number assignment** (#42, literature only):
  `prolink_proto::djl::{MixerAssignIntent, MixerAssign}` and
  `Packet::mixer_assign_intent`/`Packet::mixer_assign`, read from
  `Body::Unknown`.
- **CDJ-3000 absolute position** (#34, literature only, still open):
  `prolink_proto::beat::AbsolutePosition` (track length, playhead, pitch,
  effective BPM), read with `AbsolutePosition::from_packet` from the
  `Packet::Other` that `beat::decode` still returns; `Monitor::position`
  (with `PositionSource::PrecisePacket`), `Monitor::absolute_position` and
  `POSITION_STALE_AFTER`. A beat-grid estimate for older decks is not done.
- `docs/COMPARISON.md`: how Prolink compares with the other PRO DJ LINK
  projects, linked from the README.
- The `djl`, `beat` and `status` fuzz targets drive the new decoders.
- `docs/PROTOCOL.md` §2.6, §3.5 and §3.6 describe the literature-only
  layouts with their sources; §3.3 describes the media query code as it is.

## 0.7.0 (fantuz fork)

The runtime hardening ([#36](https://github.com/fantuz/prolink/pull/36)), the
native Prolink Desktop preview ([#43](https://github.com/fantuz/prolink/pull/43))
and the December dependency updates ([#31](https://github.com/fantuz/prolink/pull/31)).
One wire change: the generation byte next to a CDJ-3000 on player 5 or 6.

### On the wire

- **Generation byte `0x64` chosen automatically.** A virtual CDJ that sees a
  CDJ-3000 (generation `0x64`) holding player 5 or 6 before it claims now
  announces `0x64` itself, on every platform and for C++ hosts too. Before,
  only the Windows CLI checked, and it refused rather than adapted.

### Fixed

- **Network tasks no longer stop on their first socket error.** Discovery,
  the monitor, the 50002 responder and the NFS servers ride out transient
  errors (on Windows, an ICMP "port unreachable" from a rebooting deck is
  reported as `WSAECONNRESET` on the next receive) and back off on others.
  The dbserver listener survives failed accepts.
- The number defender and the peer list keep running when they fall behind
  on events; the peer list rebuilds itself from the device table.
- A dbserver menu claiming more than a million rows is refused, and counts
  and file sizes from the wire no longer decide up-front allocations (a
  hostile count could abort the process, C++ host included).
- The monitor no longer lists our own virtual deck as a player when it plays.
- C++ hosts see a CDJ-3000 as `DeviceKind::Cdj`, not `Rekordbox`.

### New

No wire change.

- **Native Prolink Desktop preview** (`crates/prolink-desktop`, eframe/egui),
  published as CI artifacts only; the Tk app remains the released Desktop.
  Live deck tiles (tempo and beat-in-bar, listen-only), export check, share
  and Test Deck. Packages: Windows Setup (installs beside the Tk app), macOS
  DMG (ad-hoc signed), Linux `.deb` and `.tar.gz`
  (Apple Silicon DMG on manual dispatch only). See
  [`docs/DESKTOP.md`](docs/DESKTOP.md).
- `prolink::adapters` holds the adapter rules (permissive or strict wired)
  that the CLI and the native Desktop share. The CLI's selection rules and
  messages are unchanged, with one exception on Windows: `interfaces` no
  longer lists an adapter that has several eligible IPv4 addresses (it could
  never be selected by name anyway).
- `prolink-cli` gains a library target (`prolink_cli`: doctor, Test Deck and
  the `serve` share-line contract) so the Desktop reuses them in process.
- `Monitor::beats_alive()` reports whether beats can still arrive: `false`
  once the beat task has ended or its socket has failed three times in a row
  with no datagram in between. Since the receive loops ride out errors, this
  is how a front end tells a broken beat socket from a quiet network.

### Dependencies

No wire change. Folds Dependabot #24 to #29 into one update.

- `lofty` 0.24 to **0.26** (0.25 skipped: no 0.25.x builds without
  compressed-ID3v2 support). The probe now returns `FileParseError`.
- `windows-sys` 0.61 to **0.101** (`prolink-win-net`): `BOOLEAN` fields such
  as `MIB_IPINTERFACE_ROW::Connected` are now `u8`, compared against zero.
- `sha2` 0.10 to 0.11, `etherparse` 0.19 to 0.21, and the semver-compatible
  lockfile refresh (clap, serde, tokio and others).
- `dtolnay/rust-toolchain` action pin refreshed.

## 0.6.0 (fantuz fork)

Folds the unpublished 0.5.5 and 0.5.6 work, the upstream TriMixxx 1.0.2
fixes, and the 0.6.0 roadmap ([#23](https://github.com/fantuz/prolink/pull/23)).
No wire change on a legacy (unencrypted) link.

### New

- **OSC bridge** (`prolink osc --target host:port`): beats, tempo, play
  state, tempo master, stops and departures as OSC 1.0 over UDP, event
  driven. Address space in [`docs/OSC.md`](docs/OSC.md). ([#18](https://github.com/fantuz/prolink/issues/18))
- **Phrases** (`prolink phrases` / `prolink-offline phrases <ANLZ*.EXT>`):
  rekordbox phrase analysis (PSSI) as a table or JSON. ([#19](https://github.com/fantuz/prolink/issues/19))
- **OneLibrary read support** behind the `onelibrary` feature: `doctor`
  opens `exportLibrary.db` read-only and checks its tracks and playlists.
  ([#16](https://github.com/fantuz/prolink/issues/16))
- **Encrypted PRO DJ LINK hints:** discovery counts undecodable datagrams
  per source; `devices` names them and the likely cause (CDJ-3000 3.64+,
  CDJ-3000X 1.83+), and its JSON gains an additive `undecodable` array.
  See [`docs/ENCRYPTED-LINK.md`](docs/ENCRYPTED-LINK.md). ([#17](https://github.com/fantuz/prolink/issues/17))
- **Installers:** `install.sh` (Linux, macOS) and `install.ps1` (Windows)
  download a release and verify it against `SHA256SUMS`; the repository
  is a Homebrew tap. ([#20](https://github.com/fantuz/prolink/issues/20))
- **Linux Arm64** CLI and Desktop packages, version-free release asset
  aliases (`prolink-<target>.zip`), and build-provenance attestations.

### Quality

- cargo-fuzz targets for every network and file parser, run on each
  parser change and weekly. ([#15](https://github.com/fantuz/prolink/issues/15))
- CI: SHA-pinned actions, least-privilege tokens, concurrency, caching,
  a macOS check, Dependabot. ([#13](https://github.com/fantuz/prolink/issues/13), [#14](https://github.com/fantuz/prolink/issues/14))
- `deckA-usb.pdb` is tested as a second instance of F13.

### Folded in from upstream (TriMixxx 1.0.2)

What a TriMixxx deck served, and where, that it should not have. No wire
change: on the players' link everything is asked and answered as before.

- **prolink:** `local_volumes` offers a plain stick on Linux only where the
  kernel's mount table has a USB disk (`/dev/sd*`), the rule TriMixxx's own
  browser keeps. A deck's release card mounts its read-only root's two
  layers under `/media` (overlayroot's `root-ro` and `root-rw`), and every
  player on the link was offered the first as a stick called `root-ro`: the
  whole system, with the ALSA test sounds as its music, in the USB slot a
  real stick should have had. macOS keeps the mount-point rule.
- **prolink:** the dbserver takes connections only from its player's
  interface, as the player's NFS sockets already did:
  `DbServerConfig::interface`, which `VirtualPlayer` sets to the interface
  it announces on. Its two listeners, the dbserver and the port query on
  12523, were on every interface, so a deck's sticks could be browsed from
  its Wi-Fi network too. `DbServerConfig` is no longer `Copy`.
- **prolink-cxx:** a session opened on a named interface waits for it to
  have an address, as it waits for a network when it chooses, where it
  refused to open. A TriMixxx deck names its Ethernet port, which has none
  until a cable is plugged in, and is a player there and nowhere else: with
  no cable it was one on its Wi-Fi, the next best guess.

## 0.5.6 (fantuz fork, not published; shipped in 0.6.0)

- Enable `browse` and `pull-db` on the Windows wired CLI. Both require the
  explicitly selected Ethernet adapter and a link-local player. Browsing
  joins LINK; pulling a classic catalog does not claim a number.
- Pin both dbserver TCP connections to the selected adapter. Validate a
  downloaded catalog before saving it to a new filename; never overwrite.

## 0.5.5 (fantuz fork, not published; shipped in 0.6.0)

- Prolink Desktop offers **Share / Monitor** or **Test Deck** at startup.
  Test Deck uses the existing dbserver and NFS protocol implementations on
  IPv4 loopback, without announcing a player or exposing the export to the LAN.
- Browse classic USB export tracks and playlists, then test a selected file
  with bounded NFS reads. The diagnostic does not decode audio or test firmware.

## 0.5.4 (fantuz fork)

- Tell a clean LINK share stop from a timeout waiting for deck mounts. The
  CLI reports pending mounts and Desktop prompts you to check the decks
  before unplugging. The eject sequence and network behavior are unchanged.

## 0.5.3 (fantuz fork)

- Expire unavailable track, transport, sync and tempo-master status independently
  of broadcast beats. Recover when unicast status resumes without dropping a
  still-live player's row. The status CLI distinguishes unknown from no track.
- Parse monitor datagrams directly from the reusable receive buffer instead of
  allocating and copying each packet. There is no LINK wire-format change.

## 0.5.2 (fantuz fork)

- Put the verified platform packages first in the README; keep Cargo as the
  source-build option.
- Add optional Prolink Desktop with passive deck discovery on an explicit
  wired adapter, a read-only USB export check and opt-in classic export sharing.
  The portable CLI and its existing human-readable defaults remain available.
- Publish the per-user Windows installer, macOS app ZIP and Linux portable app
  alongside the existing CLI downloads, with matching helper hashes.
- Clarify classic Device Library checks, optional ANLZ framing validation and
  presence-only OneLibrary detection. This does not change the LINK wire format
  or the USB diagnostic report schema. See [#8](https://github.com/fantuz/prolink/pull/8).

## 0.5.1 (fantuz fork)

- Upgrade the offline capture reader to `pcap-file` 3.0, use native per-interface
  pcapng timestamp decoding, and remove the duplicate `thiserror` 1.x dependency
  ([#6](https://github.com/fantuz/prolink/issues/6)).
- Cover both byte orders, timestamp resolutions, pcapng section transitions,
  unsupported link layers, and partial records/blocks. No wire protocol change.

## 0.5.0

Plain sticks both ways, and a medium's size ([work log 034](work_log/034-plain-sticks-both-ways.md)).
None of it has met a real CDJ yet. The first release tagged since v0.3.0:
0.4.0, below, was never tagged, and v0.5.0 carries it too.

### On the wire

- **A medium's size is eight bytes, and ours is the volume's own.** The media
  response carries total and free bytes as eight big-endian bytes at `0xb0`
  and `0xb8` (S13 f98: `00000007 28ca8000` and `00000005 439f8000`, 28.6 GiB
  with 21.1 free; S4b, S15a), and `0x4902` as two little-endian words each,
  the high one first. We read and wrote four bytes at `0xb4` and `0xbc`, and
  left the captured answer's high words in place, so every medium we served
  was announced as that captured 32 GB stick. `docs/PROTOCOL.md` §3.3.
- **Three requests are answered with nothing.** A player hands the server of
  a plain file the preview waveform (`0x2005`) and the seek table (`0x2205`)
  it worked out for it, and says which files it cannot play (`0x3503`); an
  emulated CDJ-2000NXS serving a plain stick answers none of them
  (`emu-captures/PLAIN-STICKS.md` §7.7, E14, E15). **`0x3503` comes about
  rekordbox tracks too**, so this reaches our rekordbox media: real NXSs sent
  it to this library's server about a 24-bit WAV (S11 f53269, S12 f26442,
  track type 1), and a real NXS serving a rekordbox stick answered it with
  nothing (S13 f32340). We acknowledged them, as any request we do not
  implement (S11 and S12: `0x4003`), and a player waiting for no reply takes
  one for the answer to its next request (F16).
- **A stick with no rekordbox library can be served, by its folders**, as a
  CDJ serves one (`emu-captures/PLAIN-STICKS.md` §10.1, read off emulated
  NXSs). It is described with its volume label, no date, no `1000`, no
  counts and `02 00` at `0xaa`, in the media response, and likewise in
  `0x4902` (inferred: no capture has one about a plain stick); its
  root menu is one category, FOLDER; `MENU_FOLDER` lists folders, then
  files; `GET_GENERIC_METADATA` answers a file's tags, read when a player
  first asks; `GET_TRACK_INFO` answers five items and no path; `0x3100`
  answers the file's place in its folder; the preview and the seek index
  are zeros; the artwork is the file's JPEG or its folder's `cover.jpg`,
  read when a player asks for it, the last 4 MiB of them and those of files
  a player has loaded kept (another TriMixxx deck asks about every file); and
  NFS opens the file by the name a player asks for, `?` then `D <folder>
  <entry>`. Until now such a stick was refused. An emulated NXS browses one,
  reads its tags, loads a file and plays it (E23). We list less than a CDJ
  does: only what a player can play (`docs/PROTOCOL.md` §8).
- **Our status can say a plain file is loaded**: track type `2` at `0x2a`,
  with the file's id on its medium, as a CDJ playing one says (`02 03 02 00`
  at `0x28`, `PLAIN-STICKS.md` §7.8); a player then names it with
  `GET_GENERIC_METADATA`. We said `1`, a rekordbox track, for anything
  loaded.
- **We ask about a player's plain files as a player does**: a file's tags
  with `GET_GENERIC_METADATA` and track type 2, never the `0x2002` a
  rekordbox track is asked with; its track info and artwork by its own id;
  and the file itself with one NFS `LOOKUP` of `?` then `D <folder> <entry>`
  on the export's root, the two numbers its track info gives
  (`PLAIN-STICKS.md` §4.4, §7.1-§7.3). An emulated NXS's plain stick is named
  and streamed this way (E24).
- **Each player is asked about its own media.** Covers, preview waveforms,
  and a plain stick's walk, tags and track info went over one dbserver
  connection, to whichever player was asked first, and a player asked about
  another's file answers for its own file of that id: a second player's
  covers and previews came from the first, and its plain stick was walked,
  named and opened as the first one's, which two emulated NXSs showed. One
  connection per player now, each player asked about its own (E24). And a
  connection held from before that fails, as one does once its player has
  restarted, is asked on again once, freshly opened: a player's plain stick
  put back after its player restarted was otherwise not walked at all.

### Behind the API

- **prolink-proto:** `MediaResponse::total_bytes` and `free_bytes` are `u64`,
  and `MediaResponseBuilder::size` takes `u64`; a size not given is sent as
  zero rather than as the template's. `MediaInfo`'s sizes are `u64`, its two
  "unknown" words (7 and 5 in the capture) being their high words.
- **prolink-proto:** `MediaResponse::is_plain` and
  `MediaResponseBuilder::plain`; `MediaInfo::plain`; `LoadedTrack::track_type`.
- **prolink-proto:** `MessageKind::HAND_BACK_WAVEFORM_PREVIEW`,
  `HAND_BACK_VBR_INDEX` and `UNPLAYABLE`. `MessageKind::expects_no_reply` is
  true for them, and for `UNKNOWN_3001`, which the server already left
  unanswered.
- **prolink:** `MediaDescription::total_bytes` and `free_bytes` are
  `Option<u64>`, and `MediaDescription::plain` says a stick is plain.
- **prolink:** `Medium::open` reads a mounted medium of either kind, and
  `Medium::from_folders` a plain one: `folders`, `is_plain`, `track_count`,
  `tags` and `track_files` say what it holds, and `cover_bytes` how much of
  its covers it keeps (`COVER_BUDGET`). `serve::folder` walks a stick as a
  player is shown it (`FolderTree`, `WalkLimits`) and `serve::tags` reads a
  file's tags (`FileTags`, no pictures) and, apart, its `cover`. `local_volumes` finds every mounted
  stick, `Volume::rekordbox` says which kind it is, and `volumes::label_of`
  is public. `Error::NoMusic` refuses a plain stick with nothing to play.
- **prolink:** `DbClient::generic_metadata`, `plain_track_info` and
  `plain_artwork`; `TrackInfo::plain_lookup`; `NfsClient::open_plain`.
- **prolink-cxx:** a session serves every stick mounted on its host, a plain
  one by its folders, where it served rekordbox ones only; a stick it cannot
  serve is looked at again 30 s later, or at once when another is mounted
  there. `MediaInfo::plain` says a player's slot holds a plain stick, and
  `fetch_plain_tree`, `fetch_plain_metadata`, `fetch_plain_artwork` and
  `fetch_plain_file_streaming` read one (`PlainEntry`, `take_plain_tree`,
  `take_metadata`). `set_loaded_track` takes `plain`, and `served_file_id`
  and `served_file_path` turn a file of a plain stick we serve into the id a
  player knows it by, and back.

### Rust 1.97 or later

The workspace's floor is the toolchain it is built with, where it was 1.88:
lofty 0.24 needs 1.89 whatever its manifest says, and Sam wants "the most
modern rust". CI's MSRV job now runs the version it names; it ran the pinned
toolchain all along. CI is green again, after a week red on formatting and
the pinned clippy.

### New dependencies

- **lofty 0.24** (MIT OR Apache-2.0), default features off: a plain file's
  tags, duration, bitrate and picture. Not 0.25: it does not build without
  its default feature, compressed ID3v2 frames, which brings flate2 and four
  crates more.
- **rustix 1** (Apache-2.0 WITH LLVM-exception OR Apache-2.0 OR MIT), `fs`
  only: `statvfs`, for a served medium's size, where the workspace forbids
  `unsafe`.

## 0.4.0

What the CDJ-to-CDJ captures teach ([work log 033](work_log/033-what-the-cdj-to-cdj-captures-teach.md)).
None of it has met a real CDJ yet.

### On the wire

- **We give up keep-alive byte `0x25` to a real deck.** It says whether a
  device was first on the network, and exactly one device on a link says so:
  a deck saying it beside another that says it too re-claims its number every
  few seconds for as long as it hears it (S10-S24: 18-249 claims a session
  beside this library's ancestors; S24b and S18). We used to say it for good
  after starting into an empty network, which kept a CDJ re-claiming for ever
  beside us. Now another device's keep-alive saying `0x02`, or a `0x05`
  answering our own stage-3 claim (S13 17.391, S26 5.606), makes us say `0x01`
  for good, and a `0x05` ends our stage-3 burst there. No new packet type: we
  never send `0x05`. `docs/PROTOCOL.md` §2.5.
- **Status goes out at once when what we publish changes**: the master claim,
  the successor at `0x9f`, sync, play state, the loaded track, a slot's state.
  Never sooner than 62 ms after the last packet (S28's floor, 61.7 ms), and
  otherwise every 200 ms as before. Same packets, same contents; only when
  they leave. A real deck sends status the same way, and a hand-over waits for
  it: one asked for master named its successor 172 ms after its `0x27` here
  before, against 3.3-5.2 ms on S28's decks. `docs/PROTOCOL.md` §3.2, §3.3b.
- **We ask a peer about a slot as a deck does** (prolink-cxx): when its status
  shows the slot loaded, again every 5 s while unanswered, and never once
  answered, until the slot empties and loads again. A real deck asks 0.3-0.9 s
  after a slot turns loaded and retries every 5.03 s until answered (all eight
  answered deck-to-deck queries in the corpus; S10, S10b). We used to ask
  about both slots of every peer every 5 s, answered or not, loaded or not.
  `docs/PROTOCOL.md` §3.3.

### Behind the API

- **prolink-cxx:** taking and handing over tempo master wake on the monitor's
  events instead of a 100 ms poll, so we claim in the packet after a holder's
  `0x9f` names us, and let go in the packet after our successor claims. The
  deadlines stay: the `0x26` once more after 300 ms without a grant, nothing
  more after 2 s, and a successor that never picks up is still given up on.
- **prolink:** `PeerMedia` forgets a slot's description when the slot is empty
  (kept through the eject's unmounting states), so the next medium is
  described afresh; `VirtualCdj::ask_media` asks about one slot without waiting
  for the answer.
- **prolink-cxx:** a slot losing its description is a `MediaInfo` event, so a
  medium taken out of a player still reaches the host as an empty slot. It used
  to reach it as the zeroed answer about an empty slot, which only came because
  every slot was asked about every 5 s.
- **prolink-cxx:** `Player::is_playing`, the status flag `0x40`: what goes
  with beats and with taking master, where the play state does not (a deck
  playing a plain file is at play state 3 with the flag clear; emulated, E12).
- **prolink:** `VirtualCdj::offer_tempo_master` refuses while a hand-over is
  in flight, so a master names one successor at a time: a player claims
  12-69 ms after it is named (S28), and a second name written over the first
  could leave two of them claiming master. A hand-over asked for with a `0x26`
  still overrides an offer.
