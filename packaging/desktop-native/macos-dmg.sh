#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# Build the native Prolink Desktop DMG from already built binaries (same
# commit and target), ad-hoc sign it, and check the mounted copy.
#
#   macos-dmg.sh BINARY_DIR VERSION TARGET OUTPUT_DIR [--smoke-window]
#
# TARGET is x86_64-apple-darwin or aarch64-apple-darwin. Ad-hoc signing only
# (`codesign -s -`): there is no notarization.
set -euo pipefail

if [[ $# -lt 4 || $# -gt 5 || "$(uname -s)" != Darwin || ( $# == 5 && ${5:-} != --smoke-window ) ]]; then
  echo 'Usage on macOS: macos-dmg.sh BINARY_DIR VERSION TARGET OUTPUT_DIR [--smoke-window]' >&2
  exit 2
fi
binary_dir="$(cd "$1" && pwd)"
version="$2"
target="$3"
case "$target" in
  x86_64-apple-darwin|aarch64-apple-darwin) ;;
  *) echo "Unsupported target: $target" >&2; exit 2 ;;
esac
smoke_window="${5:-}"
mkdir -p "$4"
output="$(cd "$4" && pwd)"
project="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
name="Prolink-Desktop-$version-$target.dmg"
scratch="$(mktemp -d)"
mount="$scratch/mounted"
mounted=false
cleanup() {
  if [[ "$mounted" == true ]]; then
    hdiutil detach "$mount" || return 1
  fi
  rm -rf -- "$scratch"
}
trap cleanup EXIT

app_name="Prolink Desktop.app"
app="$scratch/image/$app_name"
contents="$app/Contents"
mkdir -p "$contents/MacOS" "$contents/Resources"
install -m 755 "$binary_dir/prolink-desktop" "$contents/MacOS/"
install -m 755 "$binary_dir/prolink" "$contents/MacOS/"
install -m 644 "$project/LICENSE" "$contents/Resources/"
short_version="${version%%[-+]*}"
cat > "$contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "https://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>CFBundleDevelopmentRegion</key><string>en</string>
  <key>CFBundleExecutable</key><string>prolink-desktop</string>
  <key>CFBundleIdentifier</key><string>io.github.fantuz.ProlinkDesktop</string>
  <key>CFBundleInfoDictionaryVersion</key><string>6.0</string>
  <key>CFBundleName</key><string>Prolink Desktop</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$short_version</string>
  <key>CFBundleVersion</key><string>$short_version</string>
  <key>LSMinimumSystemVersion</key><string>14.0</string>
  <key>NSHighResolutionCapable</key><true/>
</dict>
</plist>
PLIST
plutil -lint "$contents/Info.plist"
codesign --force --sign - "$contents/MacOS/prolink"
codesign --force --sign - "$app"
codesign --verify --deep --strict "$app"
ln -s /Applications "$scratch/image/Applications"
hdiutil create -volname 'Prolink Desktop' -srcfolder "$scratch/image" \
  -format UDZO "$output/$name"
hdiutil verify "$output/$name"

# Mount the image and copy the app out, as a user would.
mkdir "$mount" "$scratch/Installed Applications"
hdiutil attach -readonly -nobrowse -mountpoint "$mount" "$output/$name"
mounted=true
[[ "$(readlink "$mount/Applications")" == /Applications ]]
installed="$scratch/Installed Applications/$app_name"
ditto "$mount/$app_name" "$installed"
hdiutil detach "$mount"
mounted=false
codesign --verify --deep --strict "$installed"
[[ "$(/usr/libexec/PlistBuddy -c 'Print :CFBundleIdentifier' "$installed/Contents/Info.plist")" == io.github.fantuz.ProlinkDesktop ]]
[[ "$("$installed/Contents/MacOS/prolink-desktop" --version)" == "prolink-desktop $version" ]]
[[ "$("$installed/Contents/MacOS/prolink" --version)" == "prolink $version" ]]
if [[ "$smoke_window" == --smoke-window ]]; then
  # The executable first: its exit status is reliable (a window that cannot
  # open exits non-zero; `open` hides that). Then the bundle the way Finder
  # launches it. Both close themselves after one frame; perl bounds the wait.
  perl -e 'alarm 90; exec @ARGV' "$installed/Contents/MacOS/prolink-desktop" --role test-deck --smoke-exit
  perl -e 'alarm 90; exec @ARGV' open -W -n "$installed" --args --role test-deck --smoke-exit
fi

(cd "$output" && shasum -a 256 "$name" > "${name%.dmg}.sha256")
printf 'DMG built and checked: %s\n' "$output/$name"
