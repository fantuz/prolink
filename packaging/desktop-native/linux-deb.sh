#!/usr/bin/env bash
# SPDX-License-Identifier: GPL-3.0-only
# Build the native Prolink Desktop .deb and .tar.gz from already built
# binaries (same commit and target), and check their contents.
#
#   linux-deb.sh BINARY_DIR VERSION TARGET OUTPUT_DIR
#
# TARGET is x86_64-unknown-linux-gnu or aarch64-unknown-linux-gnu.
set -euo pipefail

if [[ $# != 4 || "$(uname -s)" != Linux ]]; then
  echo 'Usage on Linux: linux-deb.sh BINARY_DIR VERSION TARGET OUTPUT_DIR' >&2
  exit 2
fi
binary_dir="$(cd "$1" && pwd)"
version="$2"
target="$3"
case "$target" in
  x86_64-unknown-linux-gnu) arch=amd64 ;;
  aarch64-unknown-linux-gnu) arch=arm64 ;;
  *) echo "Unsupported target: $target" >&2; exit 2 ;;
esac
deb_version="${version/-/\~}"
dpkg --validate-version "$deb_version"
mkdir -p "$4"
output="$(cd "$4" && pwd)"
project="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
base="Prolink-Desktop-$version-$target"
desktop_file=usr/share/applications/io.github.fantuz.ProlinkDesktop.desktop
scratch="$(mktemp -d)"
trap 'rm -rf -- "$scratch"' EXIT

root="$scratch/root"
mkdir -p "$root/DEBIAN" "$root/usr/bin" "$root/usr/share/applications" \
  "$root/usr/share/doc/prolink-desktop"
install -m 755 "$binary_dir/prolink-desktop" "$root/usr/bin/"
install -m 755 "$binary_dir/prolink" "$root/usr/bin/"
install -m 644 "$project/LICENSE" "$root/usr/share/doc/prolink-desktop/copyright"
cat > "$root/DEBIAN/control" <<CONTROL
Package: prolink-desktop
Version: $deb_version
Architecture: $arch
Section: sound
Priority: optional
Maintainer: Prolink contributors <fantuz@users.noreply.github.com>
Depends: libc6 (>= 2.35), libgcc-s1, libegl1, libgl1, libwayland-client0, libwayland-cursor0, libwayland-egl1, libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libxrandr2
Recommends: libgl1-mesa-dri
Homepage: https://github.com/fantuz/prolink
Description: Native desktop application for the Pioneer Pro DJ Link tools
 Listens for Pro DJ Link decks, checks an export and shares it over the
 DJ network, and tests a deck. Includes the prolink command-line helper.
CONTROL
cat > "$root/$desktop_file" <<'DESKTOP'
[Desktop Entry]
Type=Application
Name=Prolink Desktop
Comment=Find decks, check and share a Pioneer export
Exec=prolink-desktop
TryExec=prolink-desktop
Terminal=false
Categories=AudioVideo;Audio;
DESKTOP
dpkg-deb --root-owner-group --build "$root" "$output/$base.deb"

# The package metadata and file list.
[[ "$(dpkg-deb --field "$output/$base.deb" Package)" == prolink-desktop ]]
[[ "$(dpkg-deb --field "$output/$base.deb" Architecture)" == "$arch" ]]
[[ "$(dpkg-deb --field "$output/$base.deb" Version)" == "$deb_version" ]]
dpkg-deb --info "$output/$base.deb"
contents="$(dpkg-deb --contents "$output/$base.deb")"
printf '%s\n' "$contents"
for path in ./usr/bin/prolink-desktop ./usr/bin/prolink "./$desktop_file"; do
  grep -F " $path" <<< "$contents" >/dev/null || { echo "Missing from the package: $path" >&2; exit 1; }
done
dpkg-deb --extract "$output/$base.deb" "$scratch/extracted"
cmp "$binary_dir/prolink-desktop" "$scratch/extracted/usr/bin/prolink-desktop"
cmp "$binary_dir/prolink" "$scratch/extracted/usr/bin/prolink"
grep -Fx 'Exec=prolink-desktop' "$scratch/extracted/$desktop_file" >/dev/null
grep -Fx 'Terminal=false' "$scratch/extracted/$desktop_file" >/dev/null
grep -Fx 'Categories=AudioVideo;Audio;' "$scratch/extracted/$desktop_file" >/dev/null
if command -v desktop-file-validate >/dev/null; then
  desktop-file-validate "$scratch/extracted/$desktop_file"
fi

# The tarball: a folder with both binaries and the licence, beside each other
# (the desktop looks for its helper next to its own executable).
tree="$scratch/$base"
mkdir "$tree"
install -m 755 "$binary_dir/prolink-desktop" "$binary_dir/prolink" "$tree/"
install -m 644 "$project/LICENSE" "$tree/"
tar --owner=0 --group=0 --numeric-owner -C "$scratch" -czf "$output/$base.tar.gz" "$base"
tar -tzf "$output/$base.tar.gz"

(cd "$output" && sha256sum "$base.deb" "$base.tar.gz" > "$base.sha256")
printf 'Debian package and tarball built: %s\n' "$output/$base"
