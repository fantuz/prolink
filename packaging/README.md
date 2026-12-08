# CLI build artifacts

The **Package Rust CLI** action builds the exact checkout on native Linux x64,
macOS Intel and Apple Silicon, and Windows x64 and Arm64 runners. Linux and macOS
artifacts contain the live `prolink` CLI; Windows packages contain only
`prolink-offline.exe` (local capture and classic Device Library inspection).
A successful build is not evidence of physical CDJ interoperability.

Each artifact contains one platform ZIP and `SHA256SUMS`. The ZIP includes
the native executable, GPL-3.0-only license, the precise source revision,
target and build arguments in `BUILD.json`, and a `source/` copy with locked
vendored dependencies. Hardware captures are omitted. No tag or GitHub Release
is created, and the executables are not signed.

Run from a committed checkout with Git, Python 3.11+ and rustup:

```sh
python packaging/package_cli.py --install-toolchain --target x86_64-unknown-linux-gnu --mode live --out dist
```

To rebuild from an extracted archive, use the recorded build command in
`BUILD.json` from inside `source/`, with the pinned toolchain installed.
The actual packaged executable is smoke-tested from a temporary directory
using a synthetic PCAP; the smoke test makes no network connections. On Unix,
if an extraction tool discards executable permissions, restore them only
after verifying the archive checksum.
