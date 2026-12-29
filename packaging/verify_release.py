# SPDX-License-Identifier: GPL-3.0-only
"""Verify packages from an exact native run before exposing release downloads."""

import hashlib
import json
from pathlib import Path
import re
import shutil
import sys
import zipfile

import macos_universal as universal

MATRIX = (
    ("Linux x64", "x86_64-unknown-linux-gnu", "live"),
    ("Linux Arm64", "aarch64-unknown-linux-gnu", "live"),
    ("macOS Intel", "x86_64-apple-darwin", "live"),
    ("macOS Apple Silicon", "aarch64-apple-darwin", "live"),
    ("Windows x64", "x86_64-pc-windows-msvc", "wired"),
    ("Windows Arm64", "aarch64-pc-windows-msvc", "wired"),
)


def require(condition, message):
    if not condition:
        raise ValueError(message)


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def desktop_filename(version, target):
    suffix = "-setup.exe" if "windows" in target else ".zip" if "darwin" in target else ".tar.gz"
    return f"Prolink-Desktop-{version}-{target}{suffix}"


def stable_cli_filename(target):
    """Version-free alias, so releases/latest/download/<name> never moves.

    install.sh, install.ps1 and package managers download this name. It is a
    byte-identical copy of the versioned archive and is listed in SHA256SUMS.
    """
    return f"prolink-{target}.zip"


def stable_desktop_filename(target):
    suffix = "-setup.exe" if "windows" in target else ".zip" if "darwin" in target else ".tar.gz"
    return f"Prolink-Desktop-{target}{suffix}"


def verify_desktop(folder, sha, version, target, helpers):
    filename = desktop_filename(version, target)
    require({entry.name for entry in folder.iterdir()} == {filename, "DESKTOP-BUILD.json", "SHA256SUMS"},
            f"Unexpected Desktop package files: {target}")
    archive = folder / filename
    size = archive.stat().st_size
    require(size > 0, f"Empty Desktop package: {target}")
    sha256 = digest(archive)
    line = f"{sha256}  {filename}\n"
    require((folder / "SHA256SUMS").read_bytes() == line.encode("ascii"),
            f"Desktop checksum mismatch: {target}")
    build = json.loads((folder / "DESKTOP-BUILD.json").read_bytes())
    require((build.get("schema_version"), build.get("source_commit"), build.get("version"), build.get("target"),
             build.get("asset"), build.get("sha256"), build.get("size_bytes")) ==
            (1, sha, version, target, filename, sha256, size), f"Unexpected Desktop build identity: {target}")
    require(build.get("native_smoke_verified") is True, f"Missing native Desktop smoke evidence: {target}")
    if "windows" in target:
        require(build.get("windows_install_upgrade_uninstall_verified") is True,
                f"Missing Windows installer lifecycle evidence: {target}")
    if "darwin" in target:
        require(build.get("macos_finder_launch_verified") is True,
                f"Missing macOS Finder launch evidence: {target}")
        if tuple(map(int, version.split("."))) >= (0, 8, 5):
            require(build.get("macos_normal_launch_idle_quit_verified") is True,
                    f"Missing normal Mac launch, idle CPU and Quit evidence: {target}")
    require(build.get("helpers") == helpers, f"Desktop did not bundle the same CLI helper(s): {target}")
    return archive, line, sha256, size


def prepare(sha, tag, incoming, outgoing, *, desktop=False, signed=None):
    require(re.fullmatch(r"[0-9a-f]{40}", sha), "Invalid commit SHA")
    require(re.fullmatch(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", tag), "Invalid tag")
    folders = {f"prolink-{target}-{mode}-{sha}" for _, target, mode in MATRIX}
    if desktop:
        folders.update(f"prolink-desktop-{target}-{sha}" for _, target, _ in MATRIX)
    require({entry.name for entry in incoming.iterdir()} == folders, "Unexpected artifact set")
    version = tag.removeprefix("v")
    joined = tuple(map(int, version.split("."))) >= (0, 8, 5)
    native_pairs = []
    if tuple(map(int, version.split("."))) >= (0, 8, 4):
        require(desktop and signed is not None, "A universal signed Mac package is required"
                if joined else "Both signed Mac packages are required")
    submissions = set()
    if signed is not None:
        from apple_release import TARGETS, requires_dmg, verify_pair
        signed_targets = {universal.TARGET} if joined else set(TARGETS)
        require(desktop and signed.is_dir() and not signed.is_symlink()
                and {p.name for p in signed.iterdir()} == signed_targets,
                "Expected a single universal artifact" if joined else "Expected exactly two signed Mac artifact directories")
    notes_path = Path("releases", f"{tag}.md")
    notes = notes_path.read_text(encoding="utf-8")
    require(bool(notes.strip()), "Missing curated release notes")
    bundled_notes = f"source/{notes_path.as_posix()}"
    links = ["", "## Downloads", "", "| Platform | Package |", "| --- | --- |"]
    entries = []
    packages = []
    desktops = []
    if desktop:
        links[-2:] = ["| Platform | Portable CLI | Desktop app |", "| --- | --- | --- |"]
    outgoing.mkdir()
    for label, target, mode in MATRIX:
        folder = incoming / f"prolink-{target}-{mode}-{sha}"
        filename = f"prolink-{target}-{mode}-{sha[:12]}.zip"
        archive = folder / filename
        require({entry.name for entry in folder.iterdir()} == {filename, "SHA256SUMS"},
                f"Unexpected package files: {target}")
        sha256 = digest(archive)
        line = f"{sha256}  {filename}\n"
        require((folder / "SHA256SUMS").read_bytes() == line.encode("ascii"),
                f"Checksum mismatch: {target}")
        binary = "prolink.exe" if mode == "wired" else "prolink"
        binaries = {binary: f"prolink {version}"}
        if mode == "wired":
            binaries["prolink-offline.exe"] = f"prolink-offline {version}"
        executable_paths = {f"bin/{name}" for name in binaries}
        with zipfile.ZipFile(archive) as package:
            expected = executable_paths | {"LICENSE", "BUILD.json", "source/Cargo.lock", "source/VERSION", bundled_notes}
            members = package.namelist()
            require(expected <= set(members) and len(set(members)) == len(members),
                    f"Missing or duplicate ZIP members: {target}")
            require(any(member.startswith("source/vendor/") for member in members),
                    f"Missing vendored dependencies: {target}")
            require({member for member in members if member.startswith("bin/")} == executable_paths,
                    f"Unexpected executable in package: {target}")
            require(package.read("source/VERSION").decode("ascii").strip() == version,
                    f"Unexpected bundled VERSION: {target}")
            # Git's Windows checkout may have CRLF even though the ZIP came
            # from git archive. Compare the notes as text, not line endings.
            require(package.read(bundled_notes).decode("utf-8").replace("\r\n", "\n") == notes,
                    f"Unexpected bundled release notes: {target}")
            build = json.loads(package.read("BUILD.json"))
            require((build["source_commit"], build["target"], build["mode"],
                     build["version"]) == (sha, target, mode, binaries[binary]),
                    f"Unexpected build identity: {target}")
            require(build.get("binaries") == binaries, f"Unexpected binary versions: {target}")
            if desktop:
                helper_hashes = {}
                for name in binaries:
                    with package.open(f"bin/{name}") as stream:
                        helper_hashes[name] = hashlib.file_digest(stream, "sha256").hexdigest()
        receipt = None
        if desktop:
            folder = incoming / f"prolink-desktop-{target}-{sha}"
            desktop_asset, desktop_line, desktop_hash, size = verify_desktop(
                folder, sha, version, target, helper_hashes)
            if signed is not None and target in TARGETS:
                # Use only downloads that passed the credential-free native job.
                # Keep the original package set intact for cross-checks and retries.
                if joined:
                    native_pairs.append((archive, desktop_asset))
                    if len(native_pairs) < len(TARGETS):
                        continue
                    target, label = universal.TARGET, "macOS Intel + Apple Silicon"
                    filename = f"prolink-{target}-{mode}-{sha[:12]}.zip"
                folder = signed / target
                originals = native_pairs if joined else (archive, desktop_asset)
                receipt = verify_pair(folder, sha, version, target, originals)
                for ticket in [receipt] + ([receipt["dmg"]] if "dmg" in receipt else []):
                    require(ticket["id"] not in submissions, "Duplicate Apple submission")
                    submissions.add(ticket["id"])
                archive, desktop_asset = folder / filename, folder / desktop_filename(version, target)
                sha256, desktop_hash = receipt["cli_sha256"], receipt["desktop_sha256"]
                size = desktop_asset.stat().st_size
                line = f"{sha256}  {filename}\n"
                desktop_line = f"{desktop_hash}  {desktop_asset.name}\n"
                helper_hashes = {"prolink": receipt["helper_sha256"]}
        shutil.copyfile(archive, outgoing / filename)
        entries.append(line)
        alias = stable_cli_filename(target)
        shutil.copyfile(archive, outgoing / alias)
        entries.append(f"{sha256}  {alias}\n")
        url = f"https://github.com/fantuz/prolink/releases/download/{tag}/{filename}"
        packages.append({
            "platform": label,
            "target": target,
            "mode": mode,
            "asset": filename,
            "stable_asset": alias,
            "url": url,
            "sha256": sha256,
            "size_bytes": (outgoing / filename).stat().st_size,
            "binaries": binaries,
        })
        cli_link = f"| {label} | [{mode} ZIP]({url}) |"
        if desktop:
            desktop_url = f"https://github.com/fantuz/prolink/releases/download/{tag}/{desktop_asset.name}"
            shutil.copyfile(desktop_asset, outgoing / desktop_asset.name)
            entries.append(desktop_line)
            desktop_alias = stable_desktop_filename(target)
            shutil.copyfile(desktop_asset, outgoing / desktop_alias)
            entries.append(f"{desktop_hash}  {desktop_alias}\n")
            kind = "Windows setup" if "windows" in target else "macOS app ZIP" if "darwin" in target else "Linux portable"
            desktops.append({
                "platform": label, "target": target, "asset": desktop_asset.name,
                "stable_asset": desktop_alias, "url": desktop_url,
                "sha256": desktop_hash, "size_bytes": size, "helpers": helper_hashes,
                **({"apple_notarization": receipt} if receipt else {}),
            })
            desktop_links = f"[{kind}]({desktop_url})"
            if receipt and "dmg" in receipt:
                image = desktop_asset.with_suffix(".dmg")
                image_alias = Path(desktop_alias).with_suffix(".dmg").name
                image_url = f"https://github.com/fantuz/prolink/releases/download/{tag}/{image.name}"
                image_hash = receipt["dmg"]["sha256"]
                for name in (image.name, image_alias):
                    shutil.copyfile(image, outgoing / name)
                    entries.append(f"{image_hash}  {name}\n")
                desktops[-1]["disk_image"] = {
                    "asset": image.name, "stable_asset": image_alias, "url": image_url,
                    "sha256": image_hash, "size_bytes": image.stat().st_size,
                }
                desktop_links = f"[macOS DMG]({image_url}) · {desktop_links}"
                if joined:
                    # Older installers and pinned links use CPU-specific stable names.
                    # These are copies of the same signed bytes, never extra builds.
                    for item, source in ((packages[-1], archive), (desktops[-1], desktop_asset),
                                         (desktops[-1]["disk_image"], image)):
                        item["legacy_assets"] = []
                        for cpu in TARGETS:
                            old = item["stable_asset"].replace(universal.TARGET, cpu)
                            shutil.copyfile(source, outgoing / old)
                            entries.append(f"{item['sha256']}  {old}\n")
                            item["legacy_assets"].append(old)
            cli_link += f" {desktop_links} |"
        links.append(cli_link)
    if signed is not None:
        require(len(submissions) == len(signed_targets) * (2 if requires_dmg(version) else 1),
                "Expected distinct Apple submissions for every archive set")
    manifest = outgoing / "release-manifest.json"
    manifest.write_text(json.dumps({
        "schema_version": 1,
        "tag": tag,
        "version": version,
        "source_commit": sha,
        "packages": packages,
        **({"desktop_packages": desktops} if desktop else {}),
    }, indent=2) + "\n", encoding="utf-8")
    entries.append(f"{digest(manifest)}  {manifest.name}\n")
    (outgoing / "SHA256SUMS").write_bytes("".join(entries).encode("ascii"))
    release_url = f"https://github.com/fantuz/prolink/releases/download/{tag}"
    links.extend(["",
                  f"[SHA256SUMS]({release_url}/SHA256SUMS) · "
                  f"[Release manifest (JSON)]({release_url}/{manifest.name})", ""])
    (outgoing / "NOTES.md").write_text(notes.rstrip() + "\n" + "\n".join(links), encoding="utf-8")


def verify_assets(response, checksums):
    expected = dict(line.split("  ")[::-1] for line in checksums.read_text().splitlines())
    expected[checksums.name] = digest(checksums)
    assets = json.loads(response.read_text())["assets"]
    actual = {item["name"]: item["digest"] for item in assets if item["state"] == "uploaded"}
    require(len(assets) == len(expected), "Wrong release asset count")
    require(actual == {name: f"sha256:{value}" for name, value in expected.items()},
            "Uploaded release digest mismatch")


if __name__ == "__main__":
    if len(sys.argv) == 4 and sys.argv[1] == "--verify-assets":
        verify_assets(Path(sys.argv[2]), Path(sys.argv[3]))
    else:
        args = sys.argv[1:]
        desktop = args[:1] == ["--desktop"]
        sha, tag, incoming, outgoing, *signed = args[1:] if desktop else args
        require(len(signed) <= 1, "Expected at most one signed package root")
        prepare(sha, tag, Path(incoming), Path(outgoing), desktop=desktop,
                signed=Path(signed[0]) if signed else None)
