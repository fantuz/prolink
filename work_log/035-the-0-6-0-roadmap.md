# 035 — The 0.6.0 roadmap

0.6.0 brings in two open pull requests, prepares the fork for the encrypted
LINK firmware AlphaTheta shipped on 2026-12-10, and adds the first features
that point *outward*: to lighting and VJ software, to OneLibrary sticks, and
to people who just want to install a binary. It was built on
`integration/0.6.0` (PR #23). The work is tracked in issues #13–#22.

## Bringing in #11 and #12 without losing either

Both PRs branched from 0.5.4 and both bumped the version, #11 to 0.5.5 and
#12 to 0.5.6. Merging them in order into one branch keeps every commit and
lets GitHub mark both merged when #23 lands. Conflicts came up in three
places only:

- **Version files:** #11 changed nothing but the number, so 0.5.6 wins.
- **The Windows command allowlist in `main.rs`:** both PRs added commands.
  The result is the union, `TestDeck | PullDb | Browse`, and the message
  lists all of them.
- **CHANGELOG:** both sections kept, 0.5.6 above 0.5.5.

Neither 0.5.5 nor 0.5.6 was ever tagged, so 0.6.0 is the first release of
either, and `releases/v0.6.0.md` folds their notes.

## `deckA-usb.pdb` is not an Arduino file

It came in with c45f450 ("Fix three bugs a real CDJ found") and was never
mentioned. The header reads `00 00 00 00 | 00 10 00 00 | 14 00 00 00`:
DeviceSQL, page size 0x1000, 20 tables. That makes it a rekordbox
`export.pdb`, not a debugger PDB or an Arduino sketch. It is the same size as
`testdata/export.pdb`, and the two differ in **two bytes**, both in the
volatile header that F13 describes: `unknown1` at 0x10 (4 vs 5) and the write
counter at 0x14 (34 vs 23). It is the copy the deck held of the same stick,
after the deck had written history to it. That is a second, independent F13
pair. `tests/pdb.rs` now checks that the two files differ only inside
`VOLATILE_HEADER`, that their `stable_digest`s match, and that they parse to
identical `Library` values. It also seeds the `pdb` fuzz corpus.

## CI

- Every third-party action is pinned to a commit SHA, tokens are read-only
  unless a job needs more, and pull-request runs cancel when superseded.
- Toolchain 1.97.1 everywhere (`offline-cli.yml` had drifted to 1.100.0).
  `rust-cache` is used in every Rust job, including packaging, whose
  out-of-tree target directory is now passed in through
  `PROLINK_PACKAGE_TARGET_DIR` so it can be cached.
- A `cargo check` on macOS, so a Unix-only API change cannot reach the
  packaging stage first. Dependabot opens grouped weekly updates for actions
  and crates.
- Release assets get build-provenance attestations, and a version-free alias
  (`prolink-<target>.zip`) so `releases/latest/download/...` links never
  break.
- Linux Arm64 joins the package matrix on `ubuntu-22.04-arm` (glibc 2.35,
  the same floor as x64).
- Apple Silicon (`macos-15`) runners were so scarce that pull-request jobs
  sat unassigned for 20 minutes and were cancelled. Only `Package Rust CLI`
  (and `install.sh` on releases) still asks for one. The macOS type check,
  the offline CLI and the installer test run on `macos-15-intel`.

## Fuzzing

Nine libFuzzer targets cover every parser that reads untrusted bytes
(`docs/FUZZING.md`). One lesson from the first run: current cargo-fuzz picks
`x86_64-unknown-linux-musl` by default on that runner, and AddressSanitizer
refuses a statically linked libc. The workflow therefore passes
`--target x86_64-unknown-linux-gnu`.

## OneLibrary: rusqlite, not rbox

`exportLibrary.db` is SQLCipher 4 with default settings and one key shared by
every installation. The `rbox` crate can read it, but it pulled in about 180
crates (image codecs, the desktop `master.db` model) to read two tables.
`rusqlite` with `bundled-sqlcipher-vendored-openssl` adds about 13. The key is
stored shifted by one byte, as rbox stores it, so a plain-text search of the
binary does not find it. The connection is read-only and `query_only`.
Behind the optional `onelibrary` feature, so default builds and the published
packages do not grow.

## OSC as the first bridge

Of the four bridges people ask for (OSC, Ableton Link, MIDI clock, LTC), OSC
is the only one that needs no new dependency and no clock discipline: one
UDP datagram per monitor event. Each address keeps fixed type tags, and an
unknown value is sent as 0, -1 or `"unknown"` rather than left out, so
receivers that bind by type keep working. The bridge uses the same
`open_monitor` path as `status --watch`, so `--announce` means the same
thing in both.

## Encrypted LINK: detection before decoding

Nobody has published the encrypted wire form yet. What can be done now is
to stop a deck from silently disappearing. Discovery counts datagrams on
50000 that do not decode, per source, records whether the Pro DJ Link magic
survived, and warns once per source. `devices` explains the most likely
cause. Without the counter, a deck on 3.64 firmware looks exactly like a bad
cable.

## Installers

These follow the sibling repositories. Like entropy-service, they rely on
stable asset names. Like recordbox, the Homebrew pin comes from verified
checksums, published as a PR from a workflow. Like DNSProxy, PowerShell
parameters are validated and uninstall removes only what the installer added.
The old `install.sh` built from source and ran `install -g wheel`, which
fails on Linux, where there is no `wheel` group. The new one downloads by
default (`--from-source` keeps the build path, now `--locked`) and installs
per user unless you choose a system directory.
