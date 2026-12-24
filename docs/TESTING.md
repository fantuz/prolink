<!-- SPDX-License-Identifier: GPL-3.0-only -->

# Testing against real hardware

## CDJ family checks without a deck

These tests replay packets in memory. With dependencies cached, run them
from the repository root. They require neither a network adapter nor a
running virtual player.

```sh
cargo test --locked --offline -p prolink-proto -p prolink --lib -- cdj_2000_ cdj_3000_ cdj_3000x_ nothing_is_sent_without_the_matching_usb_peer
cargo test --locked --offline -p prolink-desktop --bin prolink-desktop cdj_3000x_and_rekordbox
```

| Player | What these checks establish |
| --- | --- |
| Stock [CDJ-1000](https://www.pioneerdj.com/en/product/dj-players-turntables/cdj-1000/), [MK2](https://www.pioneerdj.com/en/product/dj-players-turntables/cdj-1000mk2/) and [MK3](https://www.pioneerdj.com/en/product/dj-players-turntables/cdj-1000mk3/) | These CD players have no native PRO DJ LINK. The negative test gives an artificial USB announcement each model name and checks that the RX3 computer source stays quiet. |
| Original CDJ-2000 | A synthetic 208-byte status exercises playback inference using the transport and motion bytes. A held jog, pause or truncated header cannot trigger that inference. The unavailable beat counter stays unknown. |
| CDJ-2000nexus and CDJ-2000NXS2 | Synthetic 212-, 284- and 292-byte statuses preserve the USB source and track ID. The local nexus 1.44 corpus also uses 284 bytes. Length alone cannot identify a model. |
| CDJ-3000 | Synthetic 512-byte statuses keep players 5 and 6 distinct. A separate test expires the absolute position after one second. |
| CDJ-3000X | Two captured announcements from players 1 and 2 identify the X in the device list. A captured 1,152-byte firmware 1.31 status preserves the unknown extension, reports a finished track and retains master and on-air indications with a mixer present. |

The synthetic packets follow [Deep Symmetry’s status analysis](https://djl-analysis.deepsymmetry.org/djl-analysis/vcdj.html).
The CDJ-3000X [announcements](https://github.com/key2/libdjlink/blob/main/tests/test_wire.c)
and [status](https://github.com/key2/libdjlink/blob/main/tests/vector_cdj3000x.h)
come from a public capture with a DJM-A9. Discovery and status checks
do not exercise media transfers, USB HID control or [encrypted LINK](ENCRYPTED-LINK.md).
For hardware tests, keep protections enabled on an isolated booth network.
Record the model, firmware and player number, then compare play, pause,
held jog, track end, the source deck and the displayed tempo against the deck.

## XDJ family checks without a deck

Run the synthetic LINK session and the desktop discovery tests offline.

```sh
cargo test --locked --offline -p prolink-proto -p prolink --lib -- xdj_ nothing_is_sent_without_the_matching_usb_peer
cargo test --locked --offline -p prolink-desktop --bin prolink-desktop -- xdj_ cdj_3000x_and_rekordbox
```

The session puts two XDJ-700s, an XDJ-1000 and an XDJ-1000MK2 on one
network. All four load different tracks from player 1's USB stick. The
monitor must retain the source, player number, track ID, tempo master and
beat position for each player. Only the second player sends a beat
datagram in this test. No packets leave the test process.

| Player | Evidence used to construct the datagrams |
| --- | --- |
| XDJ-700 | [Aggeggino's two-player measurements, §§1.2–1.5](https://alekappa75.github.io/aggeggino/docs/protocol-notes.html) give the 54-byte announcement layout, 96-byte beats and 284-byte statuses. A 125 BPM track at +5.6% reports a nominal 480 ms to the next beat. Playback is at 132 BPM, about 455 ms per beat. |
| XDJ-1000 | The test combines the [283-byte status](https://djl-analysis.deepsymmetry.org/djl-analysis/vcdj.html) with the [payload length discrepancy reported by Beat Link 0.6.1](https://github.com/Deep-Symmetry/beat-link/blob/main/CHANGELOG.md#061---2020-02-09). The receiver uses the available datagram even when the deck subtracts the header twice. |
| XDJ-1000MK2 | [AudioDestrukt's comparison with a physical MK2](https://audiodestrukt.com/blog/posts/cloning-an-xdj-1000.html) gives header bytes `01 05` and a 256-byte payload. The test adds the 36-byte header and uses player 4. |

The discovery test uses synthetic addresses and substitutes the two 1000
model names into the 700 layout. The desktop identifies these three players
by their full announcements. An RX3-shaped USB announcement carrying any
of those names, XDJ-XZ or XDJ-AZ must leave computer sharing silent.

For a hardware check, record each firmware version and player number.
Load one local track and one from another player's USB drive. Confirm the
source and track ID on each load. On a playing XDJ-700, nudge the jog
wheel and compare `CdjStatus::instantaneous_pitch()` with the sustained
`pitch()`. On a synced follower, check for the BPM-only indicator in
`StatusFlags` after a nudge. Verify actual library browsing, media transfer
and USB controller operation separately on each model.

## Serving needs a privileged port

A CDJ finds a peer's file server by asking its portmapper on **UDP/111**, and
with nothing there it retries `GETPORT` once a second for ever rather than
falling back to the well-known ports (F46). So `prolink serve` must be able to
bind 111.

- **Linux**: no root needed. `sudo sysctl -w net.ipv4.ip_unprivileged_port_start=111`,
  or put `net.ipv4.ip_unprivileged_port_start=111` in `/etc/sysctl.d/` to make it
  survive a reboot. This is the right answer on a deployed unit.
- **macOS**: there is no equivalent. It needs `sudo`.

Everything else — `devices`, `status`, `osc`, `rpcinfo`, `pull-db`, `browse`,
`tracks`, `phrases`, `pcap` — runs as an ordinary user.

## Not retyping your password on macOS

Install to a root-owned path and add a `sudo` rule scoped to exactly that path:

```sh
sh install.sh --dir /usr/local/bin  # root-owned copy (sudo for that step); add --from-source to build this checkout

sudo tee /etc/sudoers.d/prolink >/dev/null <<'RULE'
your-username ALL=(root) NOPASSWD: /usr/local/bin/prolink
RULE
sudo chmod 0440 /etc/sudoers.d/prolink
sudo visudo -cf /etc/sudoers.d/prolink   # verify before trusting it
```

Then `sudo prolink serve --usb /Volumes/MY_STICK` runs without a prompt. Re-run
`sh install.sh --from-source --dir /usr/local/bin` after each rebuild — the rule points at the installed copy, not
at `target/release`.

**What this does and does not give away.** It does not grant you any privilege
you did not already have: you can run `sudo` anyway, so this only removes the
prompt. What it *does* remove is the pause in which you would notice something
running `prolink` as root on your behalf. Because the rule names a path only
root can write, a program running as you cannot replace the binary — which is
why the rule names a copy installed into `/usr/local/bin` as root (the
installer's default, `~/.local/bin`, is yours to write and must not be used
here) rather than pointing the
rule at your build directory. **Do not point it at `target/release/prolink`**:
anything you run could then overwrite that file and be executed as root without
a password.

Remove it with `sudo rm /etc/sudoers.d/prolink`.

If your Mac is managed and `/etc/sudoers.d` is overwritten by MDM, there is no
good way around it; use `sudo -v` to refresh the timestamp before a session, so
one password lasts five minutes of testing.

### Why not make the binary setuid root

`sudo chmod u+s` would also work and is worse. A setuid binary is root for
*anyone* who can run it, not just for you; it stays root across reboots with no
audit trail; and if you ever `cargo build` over an installed copy you own, you
have handed root to anything that can write that file. The sudoers rule is
narrower, revocable in one command, and logged.

## Capturing when something misbehaves

```sh
sudo tcpdump -i en9 -w ~/prolink-issue.pcap -s 0 \
  'udp port 50000 or udp port 50001 or udp port 50002 or udp port 111 \
   or udp port 2049 or udp port 48276 or tcp port 1051 or tcp port 12523'
```

`prolink pcap ~/prolink-issue.pcap` gives a first read. A capture plus the `-v`
log is what every fix in this repository was made from — three separate bugs
were found by diffing our replies against a real deck's for the same requests,
and none of them produced an error message anywhere.

### Capturing deck-to-deck

**Which interface depends on who is serving.** A bridge member carries the
traffic the bridge *forwards* between the decks; the bridge interface carries
the host's own. Tapping one and not the other has cost a session in each
direction, so `capture-deck-to-deck.sh` now taps all of them.

**Tap a bridge *member* for deck-to-deck.** A BSD bridge floods
broadcast to every member and to the host, but forwards learned unicast
**directly from one member port to the other**. A tap on `bridge1` therefore
sees the host's own traffic and the broadcast — UDP 50000 keep-alives and UDP
50001 beats — and none of the unicast that carries everything worth having:
status on 50002, dbserver on 1051, NFS on 2049.

The resulting capture looks healthy and is worthless. This has now cost four
sessions, two of them after this file already warned about it.

```sh
sudo tools/capture-deck-to-deck.sh ~/prolink-key
```

taps every member of the bridge to its own file and, on Ctrl-C, prints how much
dbserver, status and NFS traffic each one caught. A frame between the decks
crosses both members, so one file is normally enough; both are taken because
which direction lands on which member is a property of the bridge and not worth
betting a session on.

**Verify with unicast, never with broadcast.** Seeing keep-alives proves only
that the cable is live. The check that matters is `tcp port 1051`.

## Test the loopback commands

Close rekordbox and other programs using UDP 50000, UDP 50002 or TCP 12523.
The following checks run on this computer with generated media and a
synthetic desktop peer. Leave `--interface` off both local commands.

```sh
cargo build --locked -p prolink-cli --bin prolink
target/debug/prolink test-deck --demo --track 2
python3 tools/virtual_cdj_check.py target/debug/prolink
```

Test Deck reads the beginning, middle and end of the selected track.
Browsing starts no file server. During a load, other local processes
could read the selected file, so use only a trusted test export and keep
it unchanged. The Virtual CDJ check runs four sessions through one local
query listener and covers compact and padded replies, idle announcements
and shutdown when the desktop owner closes its pipe.

## Automated tests that need no deck

| What | Where | Runs |
|---|---|---|
| Unit, corpus replay and loopback tests | `cargo test --workspace --all-features` | CI on Linux x64 and Arm64; Windows LINK checks; a macOS build check |
| Real rekordbox exports | `testdata/export.pdb` and `deckA-usb.pdb` in `crates/prolink-rekordbox/tests/pdb.rs` | with the tests above |
| OneLibrary (`onelibrary` feature) | `crates/prolink-cli/tests/offline.rs` builds an encrypted `exportLibrary.db` and checks `doctor` reads it without changing it | with `--all-features` |
| Fuzzing | [`FUZZING.md`](FUZZING.md) | 45 s per parser on changes, 15 min weekly |
| Installers | `.github/workflows/installers.yml` runs `install.sh` / `install.ps1` against the latest release on six runners and checks that a bad checksum aborts | on installer changes and each release |
| Packages | `Package Rust CLI` builds and smoke-tests every platform package | on every push |

Testing against a deck is still needed for anything the corpus does not
show; use the [deck qualification plan](DECK-QUALIFICATION.md).

### Beatgrid timing and server uptime

```sh
cargo test -p prolink-proto -p prolink --lib -- long_uptimes_saturate edited_grids_keep_the_raw_records
```

The tests advance a simulated clock past 29 hours in one step. Only the
fifth prefix word depends on uptime. It stops at `0xffffffff` in both the
beatgrid and detail waveform replies. The beat records still use raw DAT
`PQTZ` milliseconds, even when a signed shift or EXT fraction changes the
effective beat time. A matched deck capture is still needed to confirm
how hardware serves edited grids ([#49](https://github.com/fantuz/prolink/issues/49)).
