<!-- SPDX-License-Identifier: GPL-3.0-only -->

# PRO DJ LINK: deck limits and reliability checks

## How many decks?

| Job | Player-number budget | Practical limit |
| --- | --- | --- |
| **Scan / passive monitoring** | Prolink does not claim a player number. Discovery can show mixers and other LINK peers as well as decks. Passive beat data does not include track or play state. | AlphaTheta specifies up to 6 CDJ-3000/3000X players, or 4 when other compatible player models are mixed in. This is the hardware topology limit, not evidence of six-deck Prolink qualification. |
| **Monitor with announcements** | The helper sends packets under observer number 7, outside the hardware deck range. It can receive additional unicast status without claiming 1–4. | This is not passive and is not a share. Treat compatibility with a given model or firmware as separate from passive discovery. |
| **Share a library** | Prolink must claim one free browsable number from 1 to 4, even if 5 or 6 is unused. | Plan on up to 3 physical decks on a classic rig. A newer-only rig could fit 5 by numbering three decks in 1–4 and two in 5–6, leaving one of 1–4 to Prolink. That is address arithmetic, not qualified serving capacity. |

See [AlphaTheta's player-limit FAQ](https://pioneer-support.zendesk.com/hc/en-us/articles/48489516530329-Can-I-connect-the-CDJ-3000X-with-another-type-of-PRO-DJ-LINK-compatible-multi-player-or-the-DJS-1000-via-PRO-DJ-LINK) for its separate DJS-1000 firmware exception and the [CDJ-3000X cabling guide](https://downloads.support.alphatheta.com/manuals/dj-players/CDJ-3000X/html/en/000_CDJ-3000X_IM_01_EN_DRI1956-A_en/Connections_%28basic_styles%29/Connections_%28basic_styles%29.htm) for switch and mixer requirements. The CDJ-3000X's documented OneLibrary USB path is not Prolink's classic Device Library share. Native rekordbox computer LINK Export is a different role again.

## Before turning on sharing

1. Use an isolated wired switch and explicitly choose the Ethernet adapter. Scan once or run `prolink --interface "<wired-adapter>" devices --watch` first. Check the expected players and unique deck numbers. On Windows follow the [Windows prerequisites](WINDOWS-LINK-EXPERIMENT.md). Do not turn off the firewall or change machine-wide port permissions to diagnose a failed bind.
2. Record model, firmware, mixer and player number. The [CDJ-3000 firmware history](https://downloads.support.alphatheta.com/firmwares/dj-players/CDJ-3000/CDJ-3000-Firmware-Change-History-Ver322-en.pdf) documents the move to six players and fixes for stuck browsing and a particular mixer pairing. A report without firmware cannot distinguish those failures from a Prolink regression.
3. A CDJ-3000 on number 5 or 6 is not just another row. [Beat Link Trigger's change log](https://github.com/Deep-Symmetry/beat-link-trigger/blob/main/CHANGELOG.md) reports that its **startup and keepalive** compatibility changes stopped warnings and disconnects on these numbers. Prolink Desktop already offers **CDJ-3000 players numbered 5 or 6** when sharing (the CLI uses an explicit generation setting); it is not proof that every startup exchange or the 3000X library path works. Begin with passive discovery, and test active modes only on an isolated bench with another playable source available. Do not auto-switch protocol generation from a device name alone or run multiple active helpers with the same observer number on one segment.

## Isolate the first failing step

| Step | What a good run shows | If it fails |
| --- | --- | --- |
| Discover | All expected decks announce distinct numbers on the chosen adapter. | Check cabling, link/IPv4, firmware and number assignment first. Allow multiple keepalives; do not shorten the scan to hide a slow start. |
| Announce / claim | Passive discovery stays unchanged, or the active helper uses its own expected number. | Log number occupancy and which mode was requested. A request for an occupied number or a full 1–4 range is not a library failure. |
| Browse | The deck lists the source and opens a known playlist in order. | Separate service bind, mount, and database stages from a missing/mismatched export. Run the offline export checker against the exact snapshot. |
| Load / seek | The same known-good track loads, plays and seeks while another deck browses. | Record per-stage latency and first failing operation, including retries/timeouts and whether local USB has the same symptom. Emergency Loop is a symptom, not proof of a particular switch, firmware or server bug. |
| Reconnect / eject | A brief interruption is shown as stale/unknown, then the right deck and track recover. Deliberate shutdown follows the eject path. | Keep beat liveness separate from track, play and master status. Check that a changed device or remount cannot reuse old status or a stale file handle indefinitely. |

A **ready** banner means the local helper started, not that a deck mounted or browsed it. During a planned stop, leave Ethernet connected until ejection finishes. The stop sequence has a bounded wait. If any tracked mounts remain at the
deadline, Prolink reports a timeout instead of “media ejected.” The count is
mounts, not decks. Even a clean stop does not confirm what a deck displayed.

The vendor's [troubleshooting guide](https://forums.pioneerdj.com/hc/en-us/articles/205021519-Read-this-article-before-posting-for-help-with-rekordbox) and [community support discussion on Emergency Loop](https://forums.pioneerdj.com/hc/en-us/community/posts/206779386-CDJ-2000-NXS2-EMERGENCY-LOOP-NO-LINK-TO-REKORDBOX) are useful symptom triage, not a guarantee of the cause in any given rig.

## Three failures that look alike from the deck

- **File exists but load fails.** The [CDJ-3000X error table](https://downloads.support.alphatheta.com/manuals/dj-players/CDJ-3000X/html/en/000_CDJ-3000X_IM_01_EN_DRI1956-A_en/Additional_information/Additional_information.htm) distinguishes unreadable data from unsupported formats. A successful offline check means the file is present and readable, not that a specific deck can decode it. Start with a known-good stereo PCM WAV (16-bit, 44.1 kHz), then qualify other codecs with that model and firmware. A catalog path that differs only by case or Unicode normalization may work on one host but not another. The [served lookup rules](PROTOCOL.md#47-name-matching-confirmed) and the local filesystem are not equivalent; log exact path spelling, without renaming or guessing between aliases.
- **Audio keeps playing but waveform or browse disappears.** The upstream [one-minute investigation](../work_log/025-the-one-minute-failure.md) ruled out lost file reads in its captured CDJ-2000NXS case. The [later resolution](../work_log/README.md) and [dbserver replay test](../crates/prolink/src/serve/dbserver/tests.rs) establish that replying to that particular no-reply request shifts the command stream. That compatibility fix is already in Prolink; do not replace its behavior with a generic acknowledgement. For a new report, record separately whether audio, waveform and browsing fail.
- **Eject works, but a cable pull does not.** [Capture-backed shutdown notes](../work_log/028-stopping-cleanly.md) document why the normal stop path gives consumers a chance to release mounts before closing. Cable loss cannot send that sequence. Test the two independently; after reconnect, verify a fresh mount and usable audio rather than just the return of the discovery row.

## Measure before tuning

Use the existing [physical-deck checklist](DECK-QUALIFICATION.md) with the same
export and tracks for one, then two, then three decks. Only after isolated
checks pass, qualify the newer topologies separately. Exercise simultaneous
browsing and playback, brief cable interruption, remount, and graceful eject.
Record successful and failed trials, median and worst latency, and p95 only
with enough repeats. Keep cold and warm results separate.

For automated tests, use isolated fixtures for 3 decks plus helper, all
numbers 1–4 occupied, and discovery of 6 unique deck numbers. Include status
loss while beats continue, reconnect, and one slow browser while another
client reads data. [VFS benchmarks](PERFORMANCE-PARITY.md) measure local file read
cost, not network latency, audible playback or operating-system parity. Do not
raise timeouts or increase file-read sizes globally based on a local throughput
score.
