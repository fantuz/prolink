# Fuzzing

Every parser that reads bytes from the network or from a USB stick has a
[cargo-fuzz](https://rust-fuzz.github.io/book/cargo-fuzz.html) (libFuzzer)
target in [`fuzz/`](../fuzz). A parser must return an error on bad input,
never panic, hang or allocate without limit: a crash on a malformed packet
takes a DJ's set down with it.

| Target | Parser | Input source |
|---|---|---|
| `djl` | discovery packets, UDP 50000, and the number-assignment reads of `Body::Unknown` | network |
| `beat` | beat packets, UDP 50001, and `AbsolutePosition` | network |
| `status` | status packets, UDP 50002, and `MixerStatus` | network |
| `dbserver` | port reply and the message stream, TCP 1051/12523 | network |
| `rpc` | ONC-RPC plus NFSv2, MOUNT and portmap calls and replies | network |
| `pdb` | `export.pdb` pages and the `Library` built from them | USB stick |
| `anlz` | `ANLZ*.DAT/.EXT/.2EX` analysis files | USB stick |
| `settings` | `MYSETTING*.DAT`, `DJMMYSETTING.DAT` | USB stick |
| `capture` | pcap and pcapng files | capture files |

## In CI

[`.github/workflows/fuzz.yml`](../.github/workflows/fuzz.yml) runs each
target for 45 seconds when a pull request or a push to `main` touches a
parser crate or `fuzz/`. It also runs each target for 15 minutes every
Sunday and on demand (*Run workflow*, with a per-target time). The `pdb`
corpus is seeded with `testdata/export.pdb` and `deckA-usb.pdb`, and
`capture` with the committed pcaps. A crash uploads its reproducer as a
`fuzz-artifacts-<target>` artifact.

## Locally (Linux or macOS)

```sh
rustup toolchain install nightly
cargo install cargo-fuzz
cd fuzz
cargo +nightly fuzz run pdb -- -max_total_time=60
cargo +nightly fuzz run pdb artifacts/pdb/crash-<hash>     # reproduce
cargo +nightly fuzz tmin pdb artifacts/pdb/crash-<hash>    # minimise
```

On Linux, add `--target x86_64-unknown-linux-gnu`: AddressSanitizer refuses
the statically linked musl libc that newer cargo-fuzz can pick by default.
The fuzz crate is a separate workspace, so the main build stays on the
pinned stable toolchain.

When a crash is fixed, add the minimised input as a unit test in the
parser's crate, so the regression is caught without a fuzzer.

## Regressions

`fuzz/regressions/<target>/` keeps every input that once crashed or exhausted
memory. CI copies them into the corpus, so each run replays them first.

| Target | Input | Finding |
|---|---|---|
| `anlz` | `oom-4186d4c5…` | A `PCP2` cue whose comment length read `0xdbdbdbdb`. binrw's `Vec<u8>` reader reserves the whole declared length before reading, so a 410-byte file asked for 3.7 GB. Byte fields in ANLZ are now read through a bounded reader that grows only as bytes arrive. |
