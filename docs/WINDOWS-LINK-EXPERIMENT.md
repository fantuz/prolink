<!-- SPDX-License-Identifier: GPL-3.0-only -->

# Windows wired LINK

Windows x64 and Arm64 downloads include `prolink.exe` for wired LINK and
the two local deck modes. Use `prolink-offline.exe` for file-only checks.
On one computer, `prolink.exe test-deck --demo` and the experimental
[`prolink.exe virtual-cdj`](DESKTOP.md#virtual-cdj) use loopback without
an Ethernet adapter. Enabling LINK in rekordbox can still share its
collection on other interfaces.

For wired LINK, run `prolink.exe interfaces`, then use
an exact listed name with `--interface` for `devices`, `status`, `browse`, `pull-db` or `serve --usb`.
Use an isolated Ethernet switch with no uplink and a disposable export.
Do not connect the share to a normal office, venue or home LAN. The adapter
must use 169.254.x.x/16. No Wi-Fi fallback or automatic adapter selection.

- Wired LINK requires a named, active physical Ethernet adapter
  with link-local IPv4, and rejects weak-host networking. No system policy is
  changed. UDP uses a verified receive-interface list and outgoing adapter,
  while file services reserve ports exclusively and bind to the selected local
  address. It does not fall back to an unscoped listener.
- The Windows command accepts one explicitly selected local classic Device Library export
  folder; network drives, junctions and reparse points are rejected. Use a
  temporary export rather than a personal music collection. The original
  Library folder is not needed for this test.
- `serve --stop-file <new-absolute-path>` accepts a regular file created in
  a private directory owned by the caller as a graceful shutdown request.
  Keep that directory outside the exported folder. The helper still supports
  manual Ctrl-C; it does not elevate or adjust global firewall settings.
- Native CI exercises exclusive binding and the interface options on localhost
  (a real second adapter is not required for this test). A localhost pass
  alone is not evidence that another network interface cannot reach the
  source on a real laptop.

## Watch beats without announcing a player

On a dedicated wired link, replace `Ethernet` with the exact name from
`prolink.exe interfaces`. For a single snapshot or a continuous view, run
one of these commands.

```powershell
prolink.exe --interface Ethernet status --seconds 5
prolink.exe --interface Ethernet status --watch
```

Press Ctrl+C to stop watching. Windows `status` listens for broadcast beats
on UDP 50001 without claiming a player number or transmitting. Play a
rekordbox-analyzed track to check the tempo and beat within the bar.
The track, play state, sync and tempo master remain unknown (`?`) because
those details require a player announcement. Windows rejects `--announce`.

Without hardware, run
`cargo test --locked -p prolink passive_monitor_hears_a_simulated_deck_over_loopback`
from a source checkout. This sends a 145 BPM beat from a simulated player 2
to the monitor on a temporary localhost port. The test checks beat 3 in
the bar and verifies that the passive listener leaves player status unknown.
Physical adapter selection and deck interoperability require a separate wired test.

## Read from a connected player

1. List adapters and run `devices` on the dedicated Ethernet link. Copy the
   IPv4 address of the CDJ; this is not a USB/HID connection.
2. Run `prolink --interface Ethernet pull-db <deck-ip> --slot usb --output cdj-export.pdb`
   to copy a classic Device Library catalog. It requires a fresh filename,
   validates the download before writing it, and never claims a player number.
   It copies the catalog only, not the audio, and does not read OneLibrary.
   If the CDJ refuses an unknown host, the command reports that refusal rather
   than announcing automatically or modifying the deck.
3. Run `prolink --interface Ethernet browse <deck-ip> --slot usb --tracks`
   to read its track list. It listens first and announces only if the selected
   address is seen. This occupies one free player number in 1–4 while browsing;
   it does not offer media or control playback. If a CDJ-3000 holds
   player 5 or 6, it announces generation `0x64` on its own so that deck is
   not knocked off the link; `--generation 0x64` forces it. Both TCP connections stay on the selected adapter.
4. Native packaging verifies the command surface and that missing or invalid
   adapters fail before the commands can contact a deck. Confirm live use
   separately on real hardware: compare playlist/catalog results, verify
   no traffic on the Wi-Fi interface, and record the exact firmware and
   occupied player numbers. Test a denied mount and a cable disconnect.

These are CLI commands. The Test Deck GUI is a separate, local loopback test.

For physical deck qualification, run on native
Windows x64 and Arm64, verify no reachability from the other adapter alongside
normal wired discovery and one disposable-CDJ load, seek, playback and graceful
eject. Repeat with Ethernet unplug/replug and a conflicting port, with no
unscoped fallback. Compare times and file-read behavior on Linux, macOS and
Windows with the same decks and fixture via [the parity procedure](PERFORMANCE-PARITY.md).
