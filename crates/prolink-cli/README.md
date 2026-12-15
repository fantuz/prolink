# prolink-cli

Command line tools for the Pioneer Pro DJ Link protocol: watch the network,
pull a player's database, browse it, and serve a rekordbox medium to real
hardware.

Part of [prolink](https://github.com/fantuz/prolink) (fork of [usr-ein/prolink](https://github.com/usr-ein/prolink)).

## Virtual CDJ for rekordbox (experimental)

Open rekordbox in EXPORT mode on the same computer. Use an isolated network
and a disposable library. **rekordbox can share the collection on all network
interfaces**, even though the simulated player sends only to `127.0.0.1`.

Run `prolink virtual-cdj` to announce idle player 2 for 45 seconds and look
for the LINK button in rekordbox. This default makes no library requests.
To check the database connection, run
`prolink virtual-cdj --seconds 60 --root-count` and enable LINK.
The command reports the server number and
the number of top-level categories. It opens no playlists or tracks.

Press Ctrl+C to stop early or set `--seconds` to a value from 5 through 120.
**Disconnect LINK manually in rekordbox** after testing. Stopping the player
does not turn off sharing in rekordbox.

For a self-contained demonstration without rekordbox, run
`prolink test-deck --demo`.

## XDJ-RX3 computer source (experimental)

The full CLI supports `link-export` on a dedicated RX3 USB Ethernet adapter.
Recordbox selects a private export and starts the separate USB MIDI activation.
See the [setup and verification guide](https://github.com/fantuz/prolink/blob/main/docs/RX3-USB-LINK-EXPORT.md)
before connecting a unit. The CLI by itself does not activate the RX3.

## File-only edition

Build or test this edition with the networking dependency disabled:

```sh
cargo build --locked --release -p prolink-cli --no-default-features --bin prolink-offline
cargo test --locked -p prolink-cli --no-default-features --test offline
```

`prolink-offline pcap <capture-file>` summarizes a local pcap/pcapng.
`prolink-offline tracks <export.pdb> --playlists` inspects a classic Device Library
export. No network interface, administrator access or Npcap is needed. This edition
does not discover players, fetch their files or serve media. It does not read
rekordbox's desktop database or OneLibrary exports. The default `prolink` binary
retains its existing live features on supported platforms.
