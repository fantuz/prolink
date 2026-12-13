# Prolink and similar projects

This guide is for DJs, lighting and video operators, and developers. It should help you decide whether Prolink fits your job, and which project fits better when it doesn't.

Several tools speak Pioneer/AlphaTheta **PRO DJ LINK**, but they do different jobs. Some watch the network, some join it as a player, a few serve music to the decks, and others turn it into lighting, video or timecode signals.

Facts were checked against each project's own repository or product page on **2026-12-13**. "Last activity" is the latest release or push seen that day; a push can be a docs or bot commit. Anything not confirmed is marked "not stated". Corrections are welcome as issues or pull requests.

## Prolink in one paragraph

Prolink is a Rust library, CLI and desktop app (with a C++ binding):
- **Watches the link:** devices, tempo, beat and bar phase, play state, the tempo master and what is loaded.
- **Joins as a virtual CDJ:** it can serve a **rekordbox USB/SD export from your computer to real CDJs**, which browse and play it as if it were a stick in a slot.
- **Reads other players' media:** catalogs, tracks and analysis.
- **Works offline:** validates exports and replays packet captures.
- **Bridges to OSC:** for Resolume, TouchDesigner, QLab, Max and lighting desks.

It runs on Windows (x64, Arm64), macOS (Intel, Apple Silicon) and Linux (x64, Arm64).

**Validated hardware:** two CDJ-2000NXS (firmware 1.44).

**Not supported yet:** encrypted LINK (CDJ-3000 firmware 3.64+, CDJ-3000X 1.83+). Such a deck is listed as heard but not decodable.

## At a glance

Legend: **Y** yes, **–** no, **?** not stated. "Joins link" means it takes part as a player. "Serves media" means real CDJs can load music from it.

| Project | Language | Licence | Last activity | Monitors | Joins link | Serves media to CDJs | Reads player media | Bridges | Interface | Platforms |
|---|---|---|---|---|---|---|---|---|---|---|
| **Prolink** | Rust, C++ binding | GPL-3.0 | 0.7.0, 2026-12 | Y | Y | **Y** (rekordbox export) | Y | OSC | CLI, desktop app, library | Windows, macOS, Linux (x64 and Arm64) |
| [beat-link](https://github.com/Deep-Symmetry/beat-link) | Java | EPL-2.0 | 2026-12 | Y | Y | – | Y (metadata, art, waveforms) | Ableton Link | library | any JVM |
| [Beat Link Trigger](https://github.com/Deep-Symmetry/beat-link-trigger) | Clojure (JVM) | EPL-2.0 | 2026-12 | Y | Y | – | Y | MIDI, Ableton Link, show cues, OBS overlays | desktop app | Windows, macOS, JVM |
| [Open Beat Control](https://github.com/Deep-Symmetry/open-beat-control) | Clojure (JVM) | EPL-2.0 | 2025-03 | Y | Y | – | partial | OSC, Ableton Link | headless | JVM, Raspberry Pi |
| [prolink-connect](https://github.com/evanpurkhiser/prolink-connect) | TypeScript | MIT | 2026-12 | Y | Y (cannot be tempo master) | – | Y | – | library | Node.js |
| [prolink-tools](https://github.com/evanpurkhiser/prolink-tools) | TypeScript | MIT | beta (2021 release) | Y | Y | – | Y | OBS overlays | desktop app | ? |
| [prolink-go](https://github.com/evanpurkhiser/prolink-go) | Go | MIT | 2026-11 | Y | Y | – | Y | – | library | Go |
| [python-prodj-link](https://github.com/flesniak/python-prodj-link) | Python (Qt) | Apache-2.0 | 2025-05 | Y | Y | – | Y (browse, load, download) | MIDI clock | desktop app | mainly Linux |
| [prodjlink-rs](https://github.com/Compellerai/prodjlink-rs) | Rust | MIT | 0.2.0, 2026-05 | Y | Y | – | metadata | – | library | ? |
| [vynull](https://github.com/vynulldev/vynull) | Go | GPL-3.0 | 0.6.0, 2026-10 | Y | Y | **Y** (from a PC library) | Y | – | web app | Linux (x64, Arm64) |
| [SuperTimecodeConverter](https://github.com/fiverecords/SuperTimecodeConverter) | C++ (JUCE) | MIT | 2026-11 | Y | Y | – | – | LTC, MTC, Art-Net, TCNet | desktop app | ? |
| [PRO DJ LINK Bridge](https://www.pioneerdj.com/product/software-interfaces/pro-dj-link-bridge) (official) | – | proprietary | 1.1.8, 2024-11 | Y | Y | – | – | Resolume, ChamSys, Avolites, SoundSwitch, TCNet | desktop app | ? |
| ShowKontrol (TC Supply) | – | commercial | ? | Y | Y | – | – | TCNet, timecode | desktop app | ? |

**Offline tools** (no live link) read the files a rekordbox export or library contains:
- [rekordcrate](https://github.com/Holzhaus/rekordcrate) (Rust, MPL-2.0): `export.pdb`, ANLZ and settings files.
- [crate-digger](https://github.com/Deep-Symmetry/crate-digger) (Java): exports and ANLZ files.
- [pyrekordbox](https://github.com/dylanljones/pyrekordbox) (Python, MIT): the rekordbox desktop database, XML and ANLZ.

Prolink's `prolink-rekordbox` crate and `prolink-offline doctor` do the export part of this job.

**Protocol research:** [dysentery](https://github.com/Deep-Symmetry/dysentery) and its [protocol analysis](https://djl-analysis.deepsymmetry.org/) are where most community knowledge of PRO DJ LINK comes from, Prolink's included.

## Which one for which job

**Play music from a laptop on real CDJs, without a USB stick**
: Prolink, on Windows, macOS or Linux. It serves a rekordbox export. vynull also serves media, from a PC library with a web manager, on Linux only; its author calls it a hobby project. AlphaTheta's own way is rekordbox's LINK Export. Third-party tools generally cannot share a computer with rekordbox.

**Show automation: MIDI on play/stop, cues painted on the beat grid, OBS overlays**
: Beat Link Trigger. It is the most complete tool for this. Prolink has no show or cue editor.

**Ableton Link, MIDI clock or timecode (LTC/MTC) today**
: Beat Link Trigger, or Open Beat Control, for Ableton Link. python-prodj-link for MIDI clock on Linux. SuperTimecodeConverter or ShowKontrol for LTC, MTC and TCNet. Prolink has these planned ([#32](https://github.com/fantuz/prolink/issues/32) Ableton Link, [#33](https://github.com/fantuz/prolink/issues/33) MIDI clock, [#35](https://github.com/fantuz/prolink/issues/35) LTC) but does not offer them yet.

**Lighting desks and media servers (ChamSys, Avolites, Resolume, SoundSwitch)**
: The official PRO DJ LINK Bridge, or ShowKontrol and TCNet, for licensed integrations. SuperTimecodeConverter for an open-source TCNet or timecode path. Prolink's OSC bridge suits software that takes OSC, such as Resolume, TouchDesigner, QLab, Max and many desks. See [OSC.md](OSC.md).

**A library for your own program**
- Rust or C++: Prolink (the widest scope, including serving media), or prodjlink-rs (smaller, tested on CDJ-3000).
- Java: beat-link.
- TypeScript: prolink-connect.
- Go: prolink-go.
- Python: python-prodj-link.

**Check a USB export before a gig, or read one in a script**
: `prolink-offline doctor` checks an export the way a deck reads it. rekordcrate, crate-digger and pyrekordbox parse exports or the rekordbox library from code.

**Study or debug the protocol**
: dysentery and the Deep Symmetry analysis. Prolink adds a corpus of real captures with replay tests (see [`captures/`](../captures/README.md)) and `prolink-offline` for pcap files.

## Where Prolink stands out, and where it doesn't

Stands out:
- **Serves media to real CDJs on all three desktop systems.** The only other project found that serves media at all is vynull, on Linux only.
- **Windows is first-class.** The desktop app and CLI share over a wired link-local adapter; Windows has its own wired-adapter checks.
- **Offline confidence:** export validation, phrase analysis, a capture corpus with replay tests, and fuzzing of every parser.
- **One stack:** Rust crates, a C++ binding, a CLI, a desktop app and an OSC bridge, released together with checksums and build provenance.

Doesn't (yet):
- **Hardware coverage is narrow:** only two CDJ-2000NXS have been tested. beat-link, Beat Link Trigger and SuperTimecodeConverter list CDJ-3000 and newer hardware. See [DECK-QUALIFICATION.md](DECK-QUALIFICATION.md).
- **No show automation, no MIDI, no Ableton Link, no timecode.**
- **No encrypted LINK.** Most other projects don't say whether they handle it. Only the official Bridge and SuperTimecodeConverter list the CDJ-3000X, and that alone doesn't show they decode encrypted LINK. See [ENCRYPTED-LINK.md](ENCRYPTED-LINK.md).
