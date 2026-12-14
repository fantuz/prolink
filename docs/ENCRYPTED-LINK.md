# Encrypted PRO DJ LINK

On 2026-08-08 AlphaTheta disclosed a vulnerability in the NFS-based media
sharing of PRO DJ LINK. Firmware released on 2026-12-10 adds
**PRO DJ LINK encryption**: CDJ-3000 3.64 and CDJ-3000X 1.83. No public
description of the encrypted form exists yet, and Prolink does not speak
it. This page explains how to recognise the problem and how to collect
evidence safely. Progress is tracked in
[#17](https://github.com/fantuz/prolink/issues/17).

## What you will see

A deck with updated firmware may be visible even if media sharing fails.
[AlphaTheta's December update](https://alphatheta.com/en/information/important-notice-second-update-on-our-response-to-the-pro-dj-link-vulnerability/)
describes a warning when an updated player detects a legacy peer. Discovery
alone does not establish compatibility. Keep connection protections enabled.

Since 0.6.0 discovery counts datagrams on UDP 50000 that
it cannot decode, per sending address, and `devices` reports them:

```text
note: 169.254.12.34 sent 17 datagram(s) on UDP 50000 this version cannot decode
(92 bytes, no Pro DJ Link header). A deck on encrypted PRO DJ LINK firmware ...
```

`devices --json` carries the same information in an additive `undecodable`
array (`address`, `datagrams`, `last_bytes`, `has_magic`). The library API
exposes it as `Discovery::undecodable()`. At most 64 sources are remembered; past that
the one heard from least recently is forgotten, and a warning says so once.

- `has_magic: false` means the expected header was absent. An unrecognised
  packet alone cannot establish whether traffic is encrypted.
- `has_magic: true` more likely means a legacy packet kind this version does
  not model. Please open an issue with a capture.

## What to do today

- Check each deck's firmware on its UTILITY screen and record the exact
  model and version when reporting compatibility.
- Do not mix encrypted and unencrypted decks on one link if you need
  Prolink to see all of them.

## Capture lab (helping to document the wire form)

Only capture traffic on an isolated link that you own. Never share a
capture that holds licence keys, account tokens or other people's music
libraries.

1. Build an isolated link: one updated deck, one older deck or a
   DJM mixer, and a computer on a switch, with no internet uplink. Use
   link-local addresses (169.254.x.x).
2. Capture everything from power-on:
   `sudo tcpdump -i <iface> -w encrypted-boot.pcapng 'udp portrange 50000-50002 or tcp port 1051 or tcp port 12523 or port 111 or port 2049'`
3. Repeat with encryption off (if the firmware allows it) and with an
   older firmware deck, so the three captures can be compared.
4. Run `prolink pcap encrypted-boot.pcapng` to see which datagrams still
   decode. A count that rises only in the encrypted capture locates the
   change.
5. Attach the summaries (and the captures, if they hold nothing private) to
   [#17](https://github.com/fantuz/prolink/issues/17).

## Scope

This project will interoperate with what a deck sends once it is publicly
documented. It does not include key extraction from firmware or
circumvention of access controls.
