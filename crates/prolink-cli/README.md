# prolink-cli

Command line tools for the Pioneer Pro DJ Link protocol: watch the network,
pull a player's database, browse it, and serve a rekordbox medium to real
hardware.

Part of [prolink](https://github.com/fantuz/prolink) (fork of [usr-ein/prolink](https://github.com/usr-ein/prolink)).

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
