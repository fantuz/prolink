<!-- SPDX-License-Identifier: GPL-3.0-only -->

# Windows wired LINK sharing

Windows x64 and Arm64 downloads include `prolink.exe` for wired sharing and
`prolink-offline.exe` for local files. Run `prolink.exe interfaces`, then use
an exact listed name with `--interface` for `devices` or `serve --usb`.
Use an isolated Ethernet switch with no uplink and a disposable export.
Do not connect the share to a normal office, venue or home LAN. The adapter
must use 169.254.x.x/16. No Wi-Fi fallback or automatic adapter selection.

- The live Windows command requires a named, active physical Ethernet adapter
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

For physical deck qualification, run on native
Windows x64 and Arm64, verify no reachability from the other adapter alongside
normal wired discovery and one disposable-CDJ load, seek, playback and graceful
eject. Repeat with Ethernet unplug/replug and a conflicting port, with no
unscoped fallback. Compare times and file-read behavior on Linux, macOS and
Windows with the same decks and fixture via [the parity procedure](PERFORMANCE-PARITY.md).
