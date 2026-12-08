<!-- SPDX-License-Identifier: GPL-3.0-only -->

# CDJ sharing qualification

This procedure measures **physical-deck** behavior, not server throughput. The
Python tool only compares human-entered local records. It opens no network
connections and cannot verify that an observation was actually performed.
Nothing here enables live sharing in ordinary Windows downloads. For that
experiment’s platform requirements, see [Windows sharing](WINDOWS-LINK-EXPERIMENT.md)
once that change has landed.

## Isolate and freeze the setup

Use your own deck and a dedicated wired switch with **no uplink**, and a
disposable classic Device Library export. Never use a performance, office,
home, or venue LAN or your normal music library. Keep a second adapter on a
separate test segment for the isolation check. Confirm manually from that
segment, with no alternative path to wired Ethernet, that the source cannot
be discovered or accessed. This is required in addition to positive tests
from the wired deck. Do not weaken host/firewall settings or elevate the
application to make a test pass. Stop the session if isolation fails or is
unconfirmed.

Use the same deck and exact firmware, OS architecture, prolink Git commit,
scenario, switch, cables, target track and position on each platform. Record
the OS versions individually. Hash a single immutable archive of the fixture
before unpacking copies on each host; use that archive’s SHA-256 in all records.
The archive can use self-generated or licensed audio with permission to copy.
Use track and playlist aliases, not private library names. Do not submit
captures, account details, hostnames, network addresses, or tracks as results.

Record stopwatch or frame-count times in integer milliseconds. Prefer a
consistent video timing method and use the same observer if possible. Fix the
playback state, browse path, target seek position, warm/cold-cache treatment,
and number of trials in the scenario notes (e.g. `fixture-a-warm-v1`).
Describe these alongside the reports. Reset to the same state before every
trial; record at least five attempts per action per OS. Do not exclude
failures. Use 30,000 ms as the timeout. Repeat with a different scenario ID
if testing cold/warm states or a different deck action.

| Operation | Start | Stop / success |
| --- | --- | --- |
| Browse | Open the selected LINK source from the same deck screen | The designated playlist and its ordered entries are visible |
| Load | Select the same track | Track is loaded and ready to play without an error |
| Seek | Select the same supported position during playback | The deck resumes audible playback from that position |
| Reconnect | Restore the same Ethernet connection after a planned idle disconnect | Same source can browse and load the fixture again; no duplicate source |
| Eject | Request graceful stop using the helper’s documented control | Source disappears cleanly and the helper exits without a forced kill |

During load/seek, listen for glitches or wrong audio and mark such attempts as
failed. Record manual operating details and failure reasons separately. Repeat
the experiment separately per deck model/firmware and architecture. Current
loopback tests and VFS benchmarks do not substitute for this procedure.

## Record and compare

Python 3.9+; no dependencies. The example uses placeholders. Use a real
40-character Git SHA and 64-character SHA-256.

```sh
python3 tools/deck_qualification.py init --os windows --os-version 11 --arch x86_64 \
  --deck-model CDJ-2000NXS --deck-firmware 1.44 --scenario fixture-a-warm-v1 \
  --source-commit "$COMMIT" --fixture-sha256 "$FIXTURE_SHA256" > windows.json
python3 tools/deck_qualification.py compare linux.json macos.json windows.json
```

Edit each generated record after observing the run. Set each prerequisite to
`true` only if independently confirmed; if the other adapter was not tested,
leave it `false`. Enter trial objects like `{"outcome":"ok","ms":420}`,
`{"outcome":"failed","ms":610}`, or `{"outcome":"timeout","ms":30000}`
under each operation. For examples/CI only, use `init --kind synthetic`;
synthetic and hardware records cannot be mixed.

The first input is the baseline. The tool refuses mismatched fixture, source
commit, model, firmware, architecture, or scenario. It always counts failures
and reports incomplete checks, exits 2 on invalid or incomplete/failed
records, and suppresses comparisons where the success and isolation checks
are not met. It reports the median and worst successful time and identifies
any missing platform. 'Observations complete' describes the submitted runs
only, not performance equivalence or support for other firmware, topologies or
decks. Small differences may only reflect stopwatch/frame resolution.
