# CLI build artifacts

The **Package Rust CLI** action builds the exact checkout on native Linux x64 and Arm64,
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

The release publisher checks all six packages and exact-commit CI before
creating a stable tag and release. The public `release-manifest.json` uses
`schema_version: 1`. Its `packages` list identifies each download by Rust
target and mode and records the asset URL, size, SHA-256 and binary versions.
The manifest and all six ZIPs are covered by `SHA256SUMS`; the publisher
also compares uploaded release asset digests before publishing.

From 0.6.0 every package is also uploaded under a version-free name,
`prolink-<target>.zip` (and `Prolink-Desktop-<target>.<ext>`), byte-identical
to the versioned asset and listed in `SHA256SUMS`, and the manifest records it
as `stable_asset`. So `releases/latest/download/prolink-<target>.zip` always
resolves, which is what the installers use. The publisher also attests build
provenance for every asset; check one with
`gh attestation verify <file> -R fantuz/prolink`.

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
- **Standalone CLI:** run `install.sh` (Linux, macOS) or `install.ps1`
  (Windows), use Homebrew, or verify and extract the matching release ZIP
  yourself. The installers verify `SHA256SUMS` first and install for the
  current user. There is no background service or automatic network start. On Windows,
  use `prolink-offline.exe` for file checks and saved captures. Run
  `prolink.exe` for Test Deck, Virtual CDJ and wired LINK. The two local
  deck modes need no Ethernet adapter. On macOS and Linux one executable
  covers all these operations.
- **Library Workbench:** install the optional offline helper in a trusted
  local directory and configure its absolute path and executable SHA-256.
  The ZIP checksum verifies the download, not the extracted executable pin.

The experimental [RX3 computer source](../docs/RX3-USB-LINK-EXPORT.md)
uses UDP 50111 and TCP 12523 on the selected USB adapter. The full CLI
provides the network service. Recordbox provides MIDI activation.

A deck can only browse a `serve` player share if both UDP 111 and TCP 12523 are
available to the helper. Do not elevate the whole GUI, or change global
firewall or port policy to work around a clash. Check actual deck firmware
with the [wired qualification plan](../docs/DECK-QUALIFICATION.md).

## Installers and Homebrew

- [`install.sh`](../install.sh) and [`install.ps1`](../install.ps1) pick the
  package for the host OS and CPU, verify it against the release's
  `SHA256SUMS`, and install per user (see the README's *Quick install*).
  They fall back to the versioned asset names for releases before 0.6.0.
  `.github/workflows/installers.yml` runs both against the latest release;
  the publisher starts it after each release.
- `homebrew_formula.py` writes `Formula/prolink.rb` from a release's
  `release-manifest.json` after checking every digest against `SHA256SUMS`
  and every URL against the release. `.github/workflows/homebrew.yml` runs it
  when the release publisher starts it (or by hand, with the tag), installs and tests the formula with `brew` on
  macOS Intel, Apple Silicon and Linux, and opens a pull request with the pin.
- Executables are not code-signed or notarized (macOS Desktop is ad-hoc
  signed). Verify checksums or provenance attestations instead.

## Native Prolink Desktop packages (preview, CI artifacts only)

`.github/workflows/desktop-native.yml` builds `prolink-desktop` and `prolink`
from one commit per target and packages them with `packaging/desktop-native/`:
`linux-deb.sh` (`.deb` and `.tar.gz`), `macos-dmg.sh` (ad-hoc signed DMG),
`windows-setup.ps1` with `prolink-desktop.nsi` (per-user NSIS Setup; no ZIP)
and `verify-windows-static-crt.ps1`. Files are named
`Prolink-Desktop-<version>-<target>{-setup.exe,.dmg,.tar.gz,.deb}`. The
workflow runs on pull requests (macOS Intel only; Apple Silicon on manual
runs) and by hand, uploads workflow artifacts and publishes no release assets.
The Tk desktop and its installers are unchanged. Windows binaries use the
static CRT, set by `RUSTFLAGS` in this workflow only. Smoke tests: `--version`,
a headless window launch (`--smoke-exit`, a hidden flag that closes the window
after one frame; Xvfb and Mesa on Linux), `dpkg-deb` content checks, DMG mount
and signature checks, and a Windows install, upgrade and uninstall. The
Windows and macOS legs also run `cargo clippy` and `cargo test` for
`prolink-desktop` (the CI workflow tests it on Linux only), including the
helper supervision tests, which re-run the test binary as a fake helper so
they work without a shell. `PROLINK_DESKTOP_NO_DIALOG` keeps a failed window
from waiting on its error dialog.

Windows runners have no GPU, so the window smoke there uses Mesa's software
`opengl32.dll` (mmozeiko/build-mesa, pinned by version and SHA-256), copied in
CI only and never packaged. Without a GPU driver, a real PC or VM that offers
only Microsoft's OpenGL 1.1 renderer cannot open the window: the app shows a
"Prolink Desktop cannot open its window" dialog naming OpenGL 2.0 (`egui_glow
requires opengl 2.0+` in its details) and exits with an error.

The preview Windows Setup has its own identity so it installs next to the Tk
app instead of over it: `%LOCALAPPDATA%\Programs\Prolink Desktop Preview`,
uninstall key `fantuz.ProlinkDesktopPreview`, and a "Prolink Desktop (preview)"
Start Menu entry and Add/Remove Programs name. CI proves coexistence: it
creates a Tk-shaped install directory and uninstall key, installs, upgrades and
uninstalls the preview, and checks the Tk entries are untouched. The follow-up
that replaces the Tk app (PR2) will take over the shared identity
(`Prolink Desktop`, `fantuz.ProlinkDesktop`) and remove the Tk payload on
upgrade.
