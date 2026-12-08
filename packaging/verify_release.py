# SPDX-License-Identifier: GPL-3.0-only
"""Verify packages from an exact native run before exposing release downloads."""

import hashlib
import json
from pathlib import Path
import re
import shutil
import sys
import zipfile

MATRIX = (
    ("Linux x64", "x86_64-unknown-linux-gnu", "live"),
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


def prepare(sha, tag, incoming, outgoing):
    require(re.fullmatch(r"[0-9a-f]{40}", sha), "Invalid commit SHA")
    require(re.fullmatch(r"v(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)", tag), "Invalid tag")
    folders = {f"prolink-{target}-{mode}-{sha}" for _, target, mode in MATRIX}
    require({entry.name for entry in incoming.iterdir()} == folders, "Unexpected artifact set")
    version = tag.removeprefix("v")
    notes_path = Path("releases", f"{tag}.md")
    notes = notes_path.read_text(encoding="utf-8")
    require(bool(notes.strip()), "Missing curated release notes")
    bundled_notes = f"source/{notes_path.as_posix()}"
    links = ["", "## Downloads", "", "| Platform | Package |", "| --- | --- |"]
    entries = []
    packages = []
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
        shutil.copyfile(archive, outgoing / filename)
        entries.append(line)
        url = f"https://github.com/fantuz/prolink/releases/download/{tag}/{filename}"
        packages.append({
            "platform": label,
            "target": target,
            "mode": mode,
            "asset": filename,
            "url": url,
            "sha256": sha256,
            "size_bytes": (outgoing / filename).stat().st_size,
            "binaries": binaries,
        })
        links.append(f"| {label} | [{mode} ZIP]({url}) |")
    manifest = outgoing / "release-manifest.json"
    manifest.write_text(json.dumps({
        "schema_version": 1,
        "tag": tag,
        "version": version,
        "source_commit": sha,
        "packages": packages,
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
        _, sha, tag, incoming, outgoing = sys.argv
        prepare(sha, tag, Path(incoming), Path(outgoing))
