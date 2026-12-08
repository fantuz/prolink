<!-- SPDX-License-Identifier: GPL-3.0-only -->

# Windows LINK sharing experiment

This branch builds the live Windows command for qualification. Regular Windows
packages still contain only the offline CLI. Do not use an experimental build on
a normal Wi-Fi, office, venue or home network. Wi-Fi can remain active on the
test computer to prove it cannot see the share, but the players and payload
must be on a separate wired switch, with disposable files and no uplink.

- The live Windows command requires a named, active physical Ethernet adapter
  with link-local IPv4, and rejects weak-host networking. No system policy is
  changed. UDP uses a verified receive-interface list and outgoing adapter,
  while file services reserve ports exclusively and bind to the selected local
  address. It does not fall back to an unscoped listener.
- The Windows command accepts one explicitly selected local USB-style export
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

Before moving this into Recordbox's normal Windows package: run on native
Windows x64 and Arm64, verify no reachability from the other adapter alongside
normal wired discovery and one disposable-CDJ load, seek, playback and graceful
eject. Repeat with Ethernet unplug/replug and a conflicting port, with no
unscoped fallback. Compare times and file-read behavior on Linux, macOS and
Windows with the same decks and fixture via [the parity procedure](PERFORMANCE-PARITY.md).
