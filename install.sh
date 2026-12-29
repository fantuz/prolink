#!/bin/sh
# SPDX-License-Identifier: GPL-3.0-only
#
# Install the prolink CLI on Linux or macOS from a verified GitHub release.
#
#   curl -fsSL https://raw.githubusercontent.com/fantuz/prolink/main/install.sh | sh
#   sh install.sh --version v0.6.0 --dir /usr/local/bin
#   sh install.sh --from-source          # build the checkout with cargo
#   sh install.sh --uninstall
#
# The archive is checked against the release's SHA256SUMS before anything is
# extracted; a mismatch aborts. Nothing is installed system-wide unless you
# pick a system directory, no service is created and no network or firewall
# setting is changed.
#
# Serving to real decks needs UDP/111, which is privileged. On Linux, allow it
# without root with `sudo sysctl net.ipv4.ip_unprivileged_port_start=111`;
# macOS has no equivalent, so serving there needs sudo (docs/TESTING.md has a
# sudoers rule).
set -eu

REPO="fantuz/prolink"
VERSION="latest"
DIR="${PROLINK_INSTALL_DIR:-$HOME/.local/bin}"
MODE="download"

say() { printf 'prolink-install: %s\n' "$*"; }
die() { printf 'prolink-install: error: %s\n' "$*" >&2; exit 1; }

usage() {
	sed -n '4,9p' "$0" 2>/dev/null | sed 's/^# \{0,1\}//'
	cat <<'EOF'
Options:
  --version vX.Y.Z   install that release (default: latest)
  --dir DIR          install directory (default: $PROLINK_INSTALL_DIR or ~/.local/bin)
  --from-source      build this checkout with cargo instead of downloading
  --uninstall        remove prolink from DIR
  -h, --help         show this help
EOF
}

while [ $# -gt 0 ]; do
	case "$1" in
	--version) [ $# -ge 2 ] || die "--version needs a value"; VERSION="$2"; shift 2 ;;
	--dir) [ $# -ge 2 ] || die "--dir needs a value"; DIR="$2"; shift 2 ;;
	--from-source) MODE="source"; shift ;;
	--uninstall) MODE="uninstall"; shift ;;
	-h | --help) usage; exit 0 ;;
	*) die "unknown option: $1 (see --help)" ;;
	esac
done

if [ "$VERSION" != latest ]; then
	case "${VERSION#v}" in
		*[!0-9.]*) die "--version must look like v0.7.1" ;;
	esac
	printf '%s\n' "$VERSION" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$' || die "--version must look like v0.7.1"
fi

# Use sudo only when the chosen directory is not writable by this user.
SUDO=""
prepare_dir() {
	if mkdir -p "$DIR" 2>/dev/null && [ -w "$DIR" ]; then
		return
	fi
	command -v sudo >/dev/null 2>&1 || die "$DIR is not writable and sudo is unavailable"
	say "$DIR is not writable; using sudo for the install step only"
	SUDO="sudo"
	$SUDO mkdir -p "$DIR"
}

put() { # put SOURCE NAME
	$SUDO install -m 755 "$1" "$DIR/$2"
	say "installed $("$DIR/$2" --version 2>/dev/null || echo "$2") to $DIR/$2"
	case ":$PATH:" in
	*":$DIR:"*) ;;
	*) say "note: $DIR is not on PATH; add it to your shell profile" ;;
	esac
}

if [ "$MODE" = "uninstall" ]; then
	if [ -e "$DIR/prolink" ]; then
		[ -w "$DIR" ] || SUDO="sudo"
		$SUDO rm -f "$DIR/prolink"
		say "removed $DIR/prolink"
	else
		say "nothing to remove at $DIR/prolink"
	fi
	exit 0
fi

if [ "$MODE" = "source" ]; then
	command -v cargo >/dev/null 2>&1 || die "cargo not found; install Rust from https://rustup.rs"
	here=$(CDPATH='' cd -- "$(dirname -- "$0")" && pwd)
	[ -f "$here/Cargo.toml" ] || die "--from-source must run from a prolink checkout"
	(cd "$here" && cargo build --release --locked -p prolink-cli --bin prolink)
	prepare_dir
	put "$here/target/release/prolink" prolink
	exit 0
fi

os=$(uname -s)
arch=$(uname -m)
case "$arch" in
x86_64 | amd64) arch="x86_64" ;;
aarch64 | arm64) arch="aarch64" ;;
*) die "no prebuilt package for CPU $arch; use --from-source" ;;
esac
case "$os" in
Linux) target="$arch-unknown-linux-gnu" ;;
Darwin) target="$arch-apple-darwin" ;;
*) die "unsupported OS $os; on Windows use install.ps1" ;;
esac

if [ "$VERSION" = "latest" ]; then
	base="https://github.com/$REPO/releases/latest/download"
else
	base="https://github.com/$REPO/releases/download/$VERSION"
fi

fetch() { # fetch URL FILE
	if command -v curl >/dev/null 2>&1; then
		curl -fsSL --proto '=https' --tlsv1.2 --retry 3 -o "$2" "$1"
	elif command -v wget >/dev/null 2>&1; then
		wget -q --https-only -O "$2" "$1"
	else
		die "need curl or wget"
	fi
}

sha256() {
	if command -v sha256sum >/dev/null 2>&1; then
		sha256sum "$1" | cut -d' ' -f1
	elif command -v shasum >/dev/null 2>&1; then
		shasum -a 256 "$1" | cut -d' ' -f1
	else
		die "need sha256sum or shasum to verify the download"
	fi
}

work=$(mktemp -d 2>/dev/null || mktemp -d -t prolink)
trap 'rm -rf "$work"' EXIT INT TERM

say "fetching SHA256SUMS for $VERSION"
fetch "$base/SHA256SUMS" "$work/SHA256SUMS" || die "could not download $base/SHA256SUMS"

# Older releases have separate native ZIPs. Prefer the universal one when available.
if [ "$os" = Darwin ] && grep -q '  prolink-universal-apple-darwin\.zip$' "$work/SHA256SUMS"; then
	target=universal-apple-darwin
fi

# Prefer the version-free alias (0.6.0+); fall back to the versioned name
# that older releases publish (prolink-<target>-live-<commit>.zip).
asset="prolink-$target.zip"
expected=$(awk -v a="$asset" '$2 == a { print $1 }' "$work/SHA256SUMS")
if [ -z "$expected" ]; then
	asset=$(awk -v t="prolink-$target-" 'index($2, t) == 1 && $2 ~ /\.zip$/ { print $2; exit }' "$work/SHA256SUMS")
	[ -n "$asset" ] || die "release $VERSION has no package for $target"
	expected=$(awk -v a="$asset" '$2 == a { print $1 }' "$work/SHA256SUMS")
fi

say "downloading $asset"
fetch "$base/$asset" "$work/$asset" || die "could not download $asset"
actual=$(sha256 "$work/$asset")
[ "$actual" = "$expected" ] || die "checksum mismatch for $asset (expected $expected, got $actual)"
say "checksum verified ($actual)"

mkdir "$work/x"
if command -v unzip >/dev/null 2>&1; then
	unzip -q "$work/$asset" 'bin/prolink' -d "$work/x"
elif command -v bsdtar >/dev/null 2>&1; then
	bsdtar -xf "$work/$asset" -C "$work/x" bin/prolink
elif command -v python3 >/dev/null 2>&1; then
	python3 - "$work/$asset" "$work/x" <<'PY'
import sys
import zipfile

with zipfile.ZipFile(sys.argv[1]) as archive:
    archive.extract("bin/prolink", sys.argv[2])
PY
else
	die "need unzip, bsdtar or python3 to extract the archive"
fi
[ -s "$work/x/bin/prolink" ] || die "archive has no bin/prolink"

prepare_dir
put "$work/x/bin/prolink" prolink
