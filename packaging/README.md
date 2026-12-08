# CLI build artifacts

The **Package Rust CLI** action builds the exact checkout on native Linux x64,
macOS Intel and Apple Silicon, and Windows x64 and Arm64 runners. Linux and macOS
artifacts contain the live `prolink` CLI. Each Windows ZIP contains
`prolink.exe` for discovery and sharing on an explicitly selected wired adapter,
plus `prolink-offline.exe` for local capture and classic Device Library inspection.
A successful build is not evidence of physical CDJ interoperability.

Each artifact contains one platform ZIP and `SHA256SUMS`. The ZIP includes
the native executable(s), GPL-3.0-only license, the precise source revision,
target and build arguments in `BUILD.json`, and a `source/` copy with
`VERSION`, curated notes and locked, vendored dependencies. Hardware captures
are omitted, and the executables are not signed. A package job alone creates
no tag or release.

The release publisher checks all five packages and exact-commit CI before
creating a stable tag and release. The public `release-manifest.json` uses
`schema_version: 1`. Its `packages` list identifies each download by Rust
target and mode and records the asset URL, size, SHA-256 and binary versions.
The manifest and all five ZIPs are covered by `SHA256SUMS`; the publisher
also compares uploaded release asset digests before publishing.

Run from a committed checkout with Git, Python 3.11+ and rustup:

```sh
python packaging/package_cli.py --install-toolchain --target x86_64-unknown-linux-gnu --mode live --out dist
```

To rebuild from an extracted archive, use the recorded build command in
`BUILD.json` from inside `source/`, with the pinned toolchain installed.
The actual packaged executable is smoke-tested from a temporary directory
using a synthetic PCAP and USB library; none of the smoke cases needs a CDJ. On Unix,
if an extraction tool discards executable permissions, restore them only
after verifying the archive checksum.

## Choose an installation

- **Recordbox:** prefer its bundled, pinned helper from the platform ZIP or
  binary macOS cask. It needs no separate installation or PATH change.
  Source-formula installs do not build that companion.
- **Standalone CLI:** verify and extract the matching release ZIP; there is
  no installer, background service or automatic network start. On Windows,
  use `prolink-offline.exe` for local checks and `prolink.exe` only for
  wired LINK; on macOS/Linux one executable covers both.
- **Library Workbench:** install the optional offline helper in a trusted
  local directory and configure its absolute path and executable SHA-256.
  The ZIP checksum verifies the download, not the extracted executable pin.

A deck can only browse a running share if both UDP 111 and TCP 12523 are
available to the helper. Do not elevate the whole GUI, or change global
firewall or port policy to work around a clash. Check actual deck firmware
with the [wired qualification plan](../docs/DECK-QUALIFICATION.md).
