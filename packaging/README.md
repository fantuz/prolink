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
are omitted. The Mac package job uses ad-hoc signatures for local tests.
A package job alone creates no tag or release.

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

## Build the SwiftUI desktop

Use a committed checkout on macOS 15+ with Xcode command-line tools,
Python 3.12+ for packaging and rustup. Use fresh output directories for
each build. Select the native target for the current Mac.

```sh
case "$(uname -m)" in
  arm64) target=aarch64-apple-darwin ;;
  x86_64) target=x86_64-apple-darwin ;;
  *) exit 1 ;;
esac
python3 packaging/package_cli.py --install-toolchain --target "$target" --mode live --out dist
python3 packaging/desktop/package_desktop.py --target "$target" --cli-dir dist --out desktop-dist
python3 -B packaging/apple_release.py preflight "$target" "$(git rev-parse HEAD)"
```

The desktop build compiles `desktop/macos` with the system Swift compiler,
checks the architecture and linked libraries of both executables and
rejects external runtime paths. The app has no Homebrew, Python or Tk
runtime. The preflight mounts a temporary disk image and compares the
app with the ZIP. Neither command submits code to Apple.

## Verify a Mac release

Starting with v0.8.4 the Intel and Apple Silicon release ZIPs contain a
Developer ID signed CLI and a notarized **Prolink Desktop.app**. Each CPU
has one Apple submission covering the app and the standalone CLI. The app
includes its stapled ticket. The standalone executable relies on macOS
looking up its notarization online. Older releases and ordinary CI builds
retain their original signing status.

Releases after v0.8.4 also provide a compressed, read-only disk image for
each CPU. Choose **macOS DMG** in the release table for Intel
(`x86_64-apple-darwin`) or Apple Silicon (`aarch64-apple-darwin`). The DMG
contains the same stapled app as the Desktop ZIP. Verify its SHA-256 against
the same release's `SHA256SUMS`. To check the signed image before opening it,
set `image` to the downloaded filename, for example the Intel stable alias.

```sh
image=Prolink-Desktop-x86_64-apple-darwin.dmg
shasum -a 256 "$image"
codesign --verify --strict "$image"
xcrun stapler validate "$image"
spctl --assess --type open --context context:primary-signature "$image"
```

Open the image, drag **Prolink Desktop.app** to the **Applications** shortcut
and eject the volume. The standalone CLI ZIP remains available separately.

Download the matching ZIPs and `SHA256SUMS` from the same release. Compare
their hashes with the listed values. After extraction, run these checks
from the folder containing the app and the CLI's `bin/` directory.

```sh
codesign --verify --deep --strict "Prolink Desktop.app"
xcrun stapler validate "Prolink Desktop.app"
spctl --assess --type execute "Prolink Desktop.app"
codesign --verify --strict bin/prolink
cmp bin/prolink "Prolink Desktop.app/Contents/Resources/helpers/prolink"
```

The manifest records each Mac pair under
`desktop_packages[].apple_notarization`. Both the CLI and Desktop digests
must match the signed downloads. The submission ID for Intel differs from
the one for Apple Silicon. Stable file names carry exactly the same bytes
as the corresponding versioned files. Each Mac entry with a DMG adds
`disk_image` for its URL, file names, size and SHA-256. The separate
`apple_notarization.dmg` ticket records its submission ID, acceptance,
stapled filename and final digest.

### Release process

The first Apple Silicon attempt uses `macos-15`. A rerun uses native
`macos-26` for the same target. Intel stays on `macos-15-intel`. The
[package workflow](../.github/workflows/package-cli.yml) and publisher
have separate attempt counters. A package retry therefore leaves the
publisher's first attempt on macOS 15. If a job times out waiting for a
runner, wait for the run to finish and retry only that job. Retrying
qualification alone reuses the signed artifact by ID.

The Swift app still targets macOS 15.0. For Apple Silicon the bundle check
also reads the minimum OS in both the launcher and the bundled CLI. A newer
SDK is fine, but an unknown minimum or one above 15.0 fails the check.
Record which OS actually ran the smoke tests. A pass on macOS 26 leaves
runtime testing on macOS 15 unverified for that build.

The [publisher](../.github/workflows/publish-cli.yml) accepts a successful
push build of the current `fantuz/prolink` main commit and an unused
version. Review the exact SHA, six native packages, source checks and
curated notes before approving [Apple signing](../.github/workflows/apple-release.yml)
for the two architectures. Restrict the `apple-signing` environment to the
`main` branch, require a reviewer and keep the following secrets there.

| Secret | Contents |
| --- | --- |
| `APPLE_CERTIFICATE_P12`, `APPLE_CERTIFICATE_PASSWORD` | Base64 of the binary, password-protected `.p12` with the Developer ID Application identity, and its password |
| `APPLE_SIGN_ID`, `APPLE_TEAM_ID` | Signing certificate SHA-1 fingerprint and Apple team ID |
| `APPLE_API_ISSUER`, `APPLE_API_KEY_ID`, `APPLE_API_KEY_P8` | App Store Connect issuer, key ID and the private key: Base64 of the `.p8` file, or its PEM text |

Both publisher jobs forward the seven secret names explicitly. The
[reusable workflow](https://docs.github.com/en/actions/how-tos/reuse-automations/reuse-workflows#using-inputs-and-secrets-in-a-reusable-workflow)
requires each name. Keep the values in the protected environment. A missing
grant fails workflow validation, and the keychain script also rejects empty
values before importing an identity.

[`apple-keychain.sh`](apple-keychain.sh) checks both encodings before it
creates a keychain or contacts any host: the `.p12` value must decode to a
PKCS#12 file, and the `.p8` value must be, or decode to, a PEM private key
that parses. A raw PEM key is never Base64-decoded, and a refusal names the
secret, never a value. The step adds its temporary keychain in front of the
keychain search list and restores the list when it ends, whether it succeeded
or failed. [`test_apple_keychain.py`](test_apple_keychain.py) runs the step
against stand-in tools, and its helpers against the real tools on both Mac
package jobs.

The Developer ID Application certificate identifies the team, not this app.
The one that signed v0.8.4 belongs to team `Z5RR42UDV5`, has SHA-256
`63416FCDCF2FA177AA346A85DDF8E0CA7B1090569EEE332D472C4EC0E5DFD633` and is
valid until 23 January 2028. Releases signed before then keep working. Signing
after that date needs a new certificate, with `APPLE_CERTIFICATE_P12`,
`APPLE_CERTIFICATE_PASSWORD` and `APPLE_SIGN_ID` updated. Do not revoke the old
certificate as part of a renewal: Apple stops software signed with a revoked
Developer ID certificate from being installed or launched. A team can hold
five Developer ID Application certificates.

Only the signing step on each protected runner receives these values.
It uses a temporary keychain, signs the CLI once and installs those same
bytes in the app. It checks the SwiftUI bundle and signs the outer app,
requires Apple acceptance and verifies the ticket after extraction.
For each DMG the job copies that extracted app, adds the Applications link,
signs the image with Developer ID and submits the image itself to Apple.
Only after acceptance does the job staple the image and record its digest.

A fresh runner without signing credentials tests that artifact's CLI,
Gatekeeper assessment, relocated Finder launch and tamper rejection.
It validates both tickets and checks Gatekeeper on the DMG and the app on
the read-only volume. All app files, helper hashes, build provenance and
symlink targets must match the ZIP. Pull request CI exercises image creation,
mount, tree comparison and detach using the test app without credentials.
Publication checks the original builds and both qualified artifact IDs
before producing the final manifest, aliases, checksums and attestations.

If a runner never starts, retry only that job. If a submission times out,
check its status with Apple before submitting again. A missing ticket,
failed launch, changed input digest or missing CPU blocks both uploads.
Keep the current release in place until the complete new set passes.

## Native Prolink Desktop packages (preview, CI artifacts only)

`.github/workflows/desktop-native.yml` builds `prolink-desktop` and `prolink`
from one commit per target and packages them with `packaging/desktop-native/`:
`linux-deb.sh` (`.deb` and `.tar.gz`), `macos-dmg.sh` (ad-hoc signed DMG),
`windows-setup.ps1` with `prolink-desktop.nsi` (per-user NSIS Setup; no ZIP)
and `verify-windows-static-crt.ps1`. Files are named
`Prolink-Desktop-<version>-<target>{-setup.exe,.dmg,.tar.gz,.deb}`. The
workflow runs on pull requests (macOS Intel only; Apple Silicon on manual
runs) and by hand, uploads workflow artifacts and publishes no release assets.
The preview leaves the release installers unchanged. Windows binaries use the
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
