# OSC bridge

`prolink osc` turns what the players broadcast into
[OSC 1.0](https://opensoundcontrol.stanford.edu/spec-1_0.html) messages over
UDP, for lighting desks, VJ software (Resolume, TouchDesigner), show control
(QLab) and patching environments (Max, Pure Data).

```sh
prolink osc --interface eth0 --target 127.0.0.1:9000            # beats only, transmits nothing on LINK
prolink osc --interface eth0 --target 192.168.1.50:7000 --announce
```

Without `--announce` Prolink listens passively and sends only the beat,
master-beat, tempo-master, stopped and gone messages. Players only unicast
their full status to a device that joins LINK, so the `status` and `onair`
addresses need `--announce`, which claims a free player number like `watch`
does (a DJM's on-air packet is broadcast, so a change it reports is forwarded
without `--announce` too, with the status fields unknown).
Messages are sent as events arrive, with no polling. Each message is
self-contained, so a receiver can bind any address without keeping state.

The command is hidden on Windows, where wired LINK is limited to the
commands listed in [WINDOWS-LINK-EXPERIMENT.md](WINDOWS-LINK-EXPERIMENT.md).

## Address space

| Address | Type tags | Arguments | Sent when |
|---|---|---|---|
| `/prolink/player/<n>/beat` | `if` | beat in bar (1–4, 0 unknown), BPM | every beat packet |
| `/prolink/master/beat` | `ifi` | beat in bar, BPM, player number | the beat came from the tempo master |
| `/prolink/player/<n>/status` | `fsii` | BPM, play state, master, sync | a status packet (needs `--announce`) |
| `/prolink/player/<n>/onair` | `i` | on air: `1`, `0`, or `-1` not known (always `-1` until a mixer has been heard) | right after each `status` message |
| `/prolink/master` | `i` | player number (0 = none) | the tempo master changed |
| `/prolink/player/<n>/stopped` | (none) | | beats from that player stopped |
| `/prolink/player/<n>/gone` | (none) | | the device left LINK |

`<n>` is the player number (1–6 on most setups). An unknown value is sent
as `0`, `0.0` or `"unknown"` rather than left out, so the type tags of an
address never change. The master and sync flags are `1` (yes), `0` (no) or
`-1` (not yet known).

BPM is the **effective** tempo: track BPM adjusted by the pitch fader, as
the deck shows it.

**On air** says whether the player's channel is audible in the mix. It comes
from a DJM's channels-on-air packet when one is on the network, otherwise
from the deck's own on-air flag, which a CDJ sets only because a mixer told it
so. Both are decoded from Deep Symmetry's protocol analysis alone, since no
DJM appears in Prolink's captures, so treat the value as untested against
hardware. Until a mixer has been heard (a packet from one, or any device
numbered 33 or above) the value is `-1`, since a deck's clear flag means
nothing without one. The message also goes out when only the on-air state
changed.

## Recipes

- **Tap tempo / strobe on the downbeat:** bind `/prolink/master/beat` and
  fire when the first argument is `1`.
- **Follow only one deck:** bind `/prolink/player/2/beat`.
- **Blackout when the music stops:** `/prolink/player/<n>/stopped` from the
  master's player number.

## Not yet bridged

Ableton Link ([#32](https://github.com/fantuz/prolink/issues/32)), MIDI clock
([#33](https://github.com/fantuz/prolink/issues/33)) and SMPTE/LTC timecode
([#35](https://github.com/fantuz/prolink/issues/35)) are tracked as issues. OSC covers most lighting
and VJ uses today; anything that needs a clock can derive it from the beat
messages.
