# SPDX-License-Identifier: GPL-3.0-only
"""Upgrade the CLI using consecutive tap versions, with an existing export and separate Desktop."""
import os
import platform
import subprocess
import sys
import tempfile
from pathlib import Path
from uuid import uuid4

from upgrade_fixture import reopen, seed

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "packaging/desktop"))
import package_desktop as desktop

# 0.8.4 was a release but never a pin on the default branch.
PINS = {"0.8.3": "a551739f9d4cbe49faef36798873f2287b947dd6",
        "0.8.5": "f58a6f258d265e38116198f22a3db5fd18b31f8b"}
OLD, NEW = PINS
DESKTOP_SHA = "186a0c82b0b3d5a8a2b9851a46d1020c05a5fe90aaa43b6ef210cd26a8f10569"
FRAME = "NSWindow Frame ProlinkDesktop"


def require(ok, message):
    if not ok:
        raise RuntimeError(message)


def output(*args):
    return subprocess.check_output(args, text=True, timeout=60).strip()


def inventory(folder):
    require(folder.is_dir() and not folder.is_symlink(), "Missing or linked folder")
    files = {}
    for file in sorted(folder.rglob("*")):
        require(not file.is_symlink(), "Unexpected link in test folder")
        if file.is_file():
            files[file.relative_to(folder)] = desktop.digest(file)
    require(files, "Empty inventory")
    return files


def pin(tap, version):
    data = subprocess.check_output(["git", "show", PINS[version] + ":Formula/prolink.rb"], timeout=30)
    require(f'version "{version}"'.encode() in data, "Wrong formula revision")
    (tap / "Formula/prolink.rb").write_bytes(data)
    desktop.run("git", "-C", tap, "add", "Formula/prolink.rb")
    desktop.run("git", "-C", tap, "-c", "user.name=CI", "-c", "user.email=ci@example.invalid",
                "commit", "-qm", version)
    return data


def companion(root):
    # Desktop has its own helper and is not installed by the formula.
    archive = root / "Desktop.zip"
    url = ("https://github.com/fantuz/prolink/releases/download/v0.8.5/"
           "Prolink-Desktop-0.8.5-universal-apple-darwin.zip")
    desktop.run("curl", "-fsSL", "--retry", "2", "--max-filesize", "12000000", "-o", archive, url)
    require(desktop.digest(archive) == DESKTOP_SHA, "Unexpected Desktop ZIP")
    applications = root / "Applications"
    desktop.run("ditto", "-x", "-k", archive, applications)
    app = applications / desktop.MAC_APP
    desktop.run("codesign", "--verify", "--deep", "--strict", app)
    desktop.run("xcrun", "stapler", "validate", app)
    desktop.run("spctl", "--assess", "--type", "execute", app)
    return app


def smoke(app, result):
    binary = app / "Contents/MacOS" / desktop.APP_NAME
    desktop.run(binary, "--smoke-test", "--smoke-result", result, timeout=60)
    require(result.read_bytes() == desktop.MAC_SMOKE_RESULT, "Desktop offline smoke failed")
    desktop.run("codesign", "--verify", "--deep", "--strict", app)


def check(root):
    os.environ.update(HOMEBREW_NO_AUTO_UPDATE="1", HOMEBREW_NO_SUDO="1", HOMEBREW_NO_ANALYTICS="1")
    cellar = Path(output("brew", "--cellar")) / "prolink"
    prefs = Path.home() / "Library/Preferences" / (desktop.MAC_BUNDLE_ID + ".plist")
    require(not cellar.exists() and not cellar.is_symlink() and not prefs.exists(), "Use a clean runner")
    tap = "prolink-ci/upgrade-" + uuid4().hex[:10]
    package = tap + "/prolink"
    source = root / "tap"
    (source / "Formula").mkdir(parents=True)
    work = root / "Prolink workspace 日本"
    work.mkdir()
    desktop.run("git", "init", "-qb", "main", source)
    before = pin(source, OLD)
    desktop.run("brew", "tap", tap, source.as_uri())
    clone = Path(output("brew", "--repo", tap))
    formula = clone / "Formula/prolink.rb"
    require(formula.read_bytes() == before, "Wrong baseline formula")

    def installed(version):
        prefix = Path(output("brew", "--prefix", package))
        binary = prefix / "bin/prolink"
        require(prefix.resolve() == (cellar / version).resolve(), "Wrong active keg")
        require(binary.samefile(Path(output("brew", "--prefix")) / "bin/prolink"), "CLI link not updated")
        require(version in output(binary, "--version"), "Unexpected Prolink version")
        arches = output("lipo", "-archs", binary).split()
        expected = [platform.machine()] if version == OLD else ["arm64", "x86_64"]
        require(sorted(arches) == sorted(expected), "Unexpected native slices")
        if version == NEW:
            desktop.run("codesign", "--verify", "--strict", binary)
        desktop.run("brew", "test", package, timeout=180)
        print(f"Verified {version} active CLI and formula test, slices {arches}")
        return binary

    try:
        desktop.run("brew", "install", package, timeout=300)
        binary = installed(OLD)
        seed(binary, work)
        require(len(inventory(work)) == 9, "Incomplete synthetic workspace")
        files = inventory(work)
        app = companion(root)
        # Desktop smoke intentionally disables autosave. Put a known window frame
        # in its preference domain to check preservation, not GUI restoration.
        value = "100 100 980 680 0 0 1440 900 "
        desktop.run("defaults", "write", desktop.MAC_BUNDLE_ID, FRAME, "-string", value)
        smoke(app, root / "before.txt")
        bundle = inventory(app)

        def preserved():
            require(inventory(work) == files, "Workspace changed")
            require(inventory(app) == bundle, "Separate Desktop bundle changed")
            require(output("defaults", "read", desktop.MAC_BUNDLE_ID, FRAME) == value.strip(), "Window setting changed")

        preserved()
        new = pin(source, NEW)
        desktop.run("git", "-C", clone, "pull", "--ff-only", "origin", "main")
        require(formula.read_bytes() == new, "Updated pin did not reach the installed tap")
        print(f"Running brew upgrade {package} from {OLD} to {NEW}")
        desktop.run("brew", "upgrade", package, timeout=300)
        preserved()
        print(f"Verified all {len(files)} workspace files and {len(bundle)} Desktop files before reopening")
        upgraded = installed(NEW)
        require(upgraded == binary, "Changed Homebrew command path")
        reopen(upgraded, work)
        smoke(app, root / "after.txt")
        preserved()
        print("Verified unchanged Desktop window preference and independent Desktop offline launch before and after")
    finally:
        if cellar.exists():
            # Auto-cleanup is off. Homebrew can retain both versions and a
            # plain uninstall removes just the most recent keg.
            require(not cellar.is_symlink() and all(p.name in PINS and not p.is_symlink()
                                                    for p in cellar.iterdir()), "Unexpected keg in test cellar")
            desktop.run("brew", "uninstall", "--force", package)
        desktop.run("brew", "untap", tap)


if __name__ == "__main__":
    require(sys.platform == "darwin" and os.environ.get("GITHUB_ACTIONS") == "true"
            and os.environ.get("BREW_TEST_RUNNER") == "github-hosted", "Use a disposable GitHub-hosted Mac")
    with tempfile.TemporaryDirectory(prefix="prolink-upgrade-") as directory:
        check(Path(directory).resolve())
    print(f"PASS Prolink {OLD} to {NEW} on {platform.machine()} macOS {platform.mac_ver()[0]}")
