#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Build and smoke-test one native CLI archive from a specific Git commit."""

import argparse
import hashlib
import io
import json
import os
import re
import shutil
import stat
import struct
import subprocess
import tarfile
import tempfile
import tomllib
import zipfile
from pathlib import Path, PurePosixPath

TARGETS = {
    "x86_64-unknown-linux-gnu": "live",
    "aarch64-unknown-linux-gnu": "live",
    "x86_64-apple-darwin": "live",
    "aarch64-apple-darwin": "live",
    "x86_64-pc-windows-msvc": "wired",
    "aarch64-pc-windows-msvc": "wired",
}
SOURCE_PATHS = (
    "Cargo.toml", "Cargo.lock", "VERSION", "LICENSE", "README.md", "CHANGELOG.md", "releases",
    "rust-toolchain.toml", "rustfmt.toml", "clippy.toml", "deny.toml",
    "crates", "desktop", "packaging", ".github/workflows/package-cli.yml",
    "docs/EXPORT-INTEGRITY.md", "docs/DECK-QUALIFICATION.md", "docs/DESKTOP.md",
    "docs/WINDOWS-LINK-EXPERIMENT.md", "docs/PERFORMANCE-PARITY.md", "docs/TESTING.md",
    "docs/images", "docs/ENCRYPTED-LINK.md", "docs/RX3-USB-LINK-EXPORT.md",
    "tools/deck_qualification.py", "tools/test_deck_qualification.py", "tools/virtual_cdj_check.py",
)


def run(args, cwd, *, capture=False, env=None, timeout=None):
    return subprocess.run(
        [str(part) for part in args], cwd=cwd, env=env, check=True,
        capture_output=capture, timeout=timeout,
    ).stdout


def stage_source(repo: Path, commit: str, source: Path):
    # Archive tracked build inputs from the checkout SHA, not arbitrary local
    # files, target directories, or upstream hardware/audio captures.
    data = run(["git", "archive", "--format=tar", commit, "--", *SOURCE_PATHS],
               repo, capture=True)
    with tarfile.open(fileobj=io.BytesIO(data), mode="r:") as archive:
        for member in archive:
            rel = PurePosixPath(member.name)
            if rel.is_absolute() or ".." in rel.parts or "\\" in member.name:
                raise ValueError(f"Unexpected Git archive path: {member.name}")
            dst = source.joinpath(*rel.parts)
            if member.isdir():
                dst.mkdir(parents=True, exist_ok=True)
            elif member.isfile():
                dst.parent.mkdir(parents=True, exist_ok=True)
                with archive.extractfile(member) as src, dst.open("xb") as target:
                    shutil.copyfileobj(src, target)
                dst.chmod(member.mode & 0o755)
            elif member.issym() and rel.name == "LICENSE" and member.linkname == "../../LICENSE":
                # Resolve the existing per-crate link to the tracked top-level
                # license so Windows can extract and rebuild without symlink support.
                dst.parent.mkdir(parents=True, exist_ok=True)
                dst.write_bytes((source / "LICENSE").read_bytes())
            else:
                raise ValueError(f"Unexpected Git archive entry: {member.name}")


def smoke(exe: Path, stage: Path, *, offline: bool, wired: bool = False):
    version = run([exe, "--version"], stage, capture=True, timeout=15).decode().strip()
    if not re.fullmatch(r"prolink(?:-offline)? \S+", version):
        raise ValueError(f"Unrecognized executable version: {version!r}")
    help_text = run([exe, "--help"], stage, capture=True, timeout=15).decode()
    commands = {line.split()[0] for line in help_text.splitlines() if line.startswith("  ") and line.split()}
    if not {"tracks", "pcap", "doctor"} <= commands:
        raise ValueError("Missing offline CLI commands")
    if offline and commands & {
        "interfaces", "devices", "status", "announce", "serve", "media", "rpcinfo",
        "browse", "pull-db", "test-deck", "virtual-cdj", "link-export",
    }:
        raise ValueError("Windows offline artifact exposes live network operations")
    if not offline:
        if not {"devices", "serve", "test-deck", "virtual-cdj", "link-export"} <= commands:
            raise ValueError("Live artifact lacks discovery, serving or a local deck command")
        # Opening help must work without sending packets or running rekordbox.
        local_help = run([exe, "virtual-cdj", "--help"], stage, capture=True, timeout=10)
        if b"--seconds" not in local_help or b"--root-count" not in local_help:
            raise ValueError("Missing Virtual CDJ duration or root count option")
        link_help = run([exe, "link-export", "--help"], stage, capture=True, timeout=10)
        if any(flag not in link_help for flag in (b"--interface", b"--usb", b"--stop-on-stdin-eof")):
            raise ValueError("Missing supervised RX3 USB Link Export options")
        # No real interface, MIDI output or library is needed for this check.
        missing = subprocess.run([exe, "link-export", "--usb", "unused"], cwd=stage,
                                 capture_output=True, timeout=10)
        if missing.returncode != 1 or b"--interface" not in missing.stderr or b"LINK_EXPORT_READY" in missing.stdout:
            raise ValueError("Link Export must reject a missing USB adapter before startup")
    if wired:
        if not {"interfaces", "devices", "status", "serve", "browse", "pull-db"} <= commands or commands & {
            "announce", "media", "rpcinfo", "osc",
        }:
            raise ValueError("Windows wired CLI exposes the wrong network commands")
        status_help = run([exe, "status", "--help"], stage, capture=True, timeout=10)
        if b"--announce" in status_help or b"--watch" not in status_help:
            raise ValueError("Windows status help must offer passive monitoring only")
        active = subprocess.run([exe, "status", "--announce"], cwd=stage, capture_output=True, timeout=10)
        if active.returncode != 2 or b"--announce" not in active.stderr:
            raise ValueError("Windows status must reject --announce during argument parsing")
        # All these invocations must fail before opening a socket.
        for argv, marker in (
            (["devices"], b"--interface"),
            (["--interface", "__prolink_nonexistent_adapter__", "devices"], b"No eligible"),
            (["status"], b"--interface"),
            (["--interface", "__prolink_nonexistent_adapter__", "status"], b"No eligible"),
            (["serve", "--usb", "missing"], b"--interface"),
            (["browse", "169.254.42.6"], b"--interface"),
            (["pull-db", "169.254.42.6"], b"--interface"),
            (["--interface", "__prolink_nonexistent_adapter__", "browse", "169.254.42.6"], b"No eligible"),
            (["--interface", "__prolink_nonexistent_adapter__", "pull-db", "169.254.42.6"], b"No eligible"),
            (["rpcinfo", "127.0.0.1"], b"Windows LINK supports"),
        ):
            failure = subprocess.run([exe, *argv], cwd=stage, capture_output=True, timeout=10)
            if failure.returncode != 1 or marker not in failure.stderr:
                raise ValueError(f"Windows wired CLI did not reject {argv!r}: {failure.stderr!r}")
    if not offline:
        stop_marker = stage / "already-stopped"
        stop_marker.touch()
        stale = subprocess.run(
            [exe, "serve", "--interface", "__prolink_nonexistent_adapter__",
             "--usb", "unused", "--stop-file", stop_marker],
            cwd=stage, capture_output=True, timeout=15,
        )
        if stale.returncode != 1 or b"The --stop-file already exists" not in stale.stderr:
            raise ValueError("Sharing helper did not reject a stale stop marker before setup")
    fixture = stage / "smoke.pcap"
    # Empty synthetic Ethernet capture (pcap v2.4), no socket, driver or CDJ.
    fixture.write_bytes(struct.pack("<IHHIIII", 0xA1B2C3D4, 2, 4, 0, 0, 65535, 1))
    report = run([exe, "pcap", fixture], stage, capture=True, timeout=15)
    if b"packets by destination port:" not in report:
        raise ValueError("Built executable did not parse the synthetic capture")
    root = stage / "synthetic café USB"
    catalog = root / "PIONEER" / "rekordbox"
    catalog.mkdir(parents=True)
    # Classic empty table directory; the OneLibrary sentinel is never opened.
    (catalog / "export.pdb").write_bytes(struct.pack("<III", 0, 4096, 1) + bytes(4096 - 12))
    sentinel = catalog / "exportLibrary.db"
    sentinel.write_bytes(b"OneLibrary presence-only fixture")
    before = sentinel.read_bytes()
    doctor = json.loads(run([exe, "doctor", root, "--json", "--check-analysis"], stage, capture=True, timeout=15))
    if doctor.get("schema_version") != 1 or doctor.get("format") != "both" or sentinel.read_bytes() != before:
        raise ValueError("Built executable did not inspect the synthetic two-format export read-only")
    if not offline:
        catalog_before = (catalog / "export.pdb").read_bytes()
        test_deck = json.loads(run([exe, "test-deck", "--", root], stage, capture=True, timeout=30))
        if (test_deck.get("schema_version") != 1 or test_deck.get("mode") != "loopback"
                or not test_deck.get("menus") or test_deck.get("rows") != []
                or test_deck.get("entries_returned_by_server") != 0
                or (catalog / "export.pdb").read_bytes() != catalog_before
                or sentinel.read_bytes() != before):
            raise ValueError("Built executable did not browse the synthetic export over loopback")
        demo = json.loads(run([exe, "test-deck", "--demo", "--track", "2"], stage, capture=True, timeout=30))
        loaded = demo.get("load") or {}
        if (demo.get("mode") != "loopback" or demo.get("demo") is not True
                or loaded.get("title") != "Night Bus"
                or [read["bytes"] for read in loaded.get("reads", [])] != [4096] * 3):
            raise ValueError("Built executable did not load the demo track over loopback")
    return version


def add_file(zip_file, path: Path, name: str, *, executable: bool = False):
    if path.is_symlink() or not path.is_file():
        raise ValueError(f"Unexpected nonregular archive file: {path}")
    entry = zipfile.ZipInfo(name, date_time=(1980, 1, 1, 0, 0, 0))
    entry.create_system = 3
    entry.external_attr = (stat.S_IFREG | (0o755 if executable else 0o644)) << 16
    entry.compress_type = zipfile.ZIP_DEFLATED
    with zip_file.open(entry, "w") as dst, path.open("rb") as src:
        shutil.copyfileobj(src, dst)


def check_archive(path: Path, stage: Path, binaries: list[tuple[Path, bool]], *, wired: bool):
    with zipfile.ZipFile(path) as package:
        entries = {"bin/" + exe.name for exe, _ in binaries}
        expected = entries | {"LICENSE", "BUILD.json", "source/Cargo.lock", "source/VERSION",
                              "source/.cargo/config.toml", "source/packaging/package_cli.py",
                              "source/tools/virtual_cdj_check.py", "source/docs/images/virtual-cdj.png",
                              "source/docs/RX3-USB-LINK-EXPORT.md", "source/docs/TESTING.md"}
        names = package.namelist()
        if (not expected.issubset(names) or {name for name in names if name.startswith("bin/")} != entries
                or len(names) != len(set(names)) or package.testzip() is not None):
            raise ValueError("Artifact contents or CRC verification failed")
        for exe, offline in binaries:
            smoke_dir = stage / ("extracted-" + exe.stem)
            smoke_dir.mkdir()
            copy = smoke_dir / exe.name
            copy.write_bytes(package.read("bin/" + exe.name))
            copy.chmod(0o755)
            smoke(copy, smoke_dir, offline=offline, wired=wired and not offline)


def build(repo: Path, target: str, mode: str, out: Path, install: bool):
    if TARGETS[target] != mode:
        raise ValueError("Windows uses the wired bundle; Linux and macOS use the live bundle")
    commit = run(["git", "rev-parse", "--verify", "HEAD^{commit}"], repo,
                 capture=True).decode().strip()
    out.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="prolink-package-") as tmp:
        stage = Path(tmp)
        source = stage / "source"
        source.mkdir()
        stage_source(repo, commit, source)
        release_version = (source / "VERSION").read_text(encoding="ascii").strip()
        workspace_version = tomllib.loads((source / "Cargo.toml").read_text("utf-8"))["workspace"]["package"]["version"]
        if release_version != workspace_version:
            raise ValueError("VERSION does not match the Cargo workspace version")
        version_pin = tomllib.loads((source / "rust-toolchain.toml").read_text("utf-8"))["toolchain"]["channel"]
        if not re.fullmatch(r"\d+\.\d+\.\d+", version_pin):
            raise ValueError("Packaging requires a pinned numeric Rust toolchain")
        # Runner rustup may itself be an x64 executable under emulation.
        # Select the actual native compiler rather than its default host.
        toolchain = f"{version_pin}-{target}"
        if install:
            run(["rustup", "toolchain", "install", toolchain, "--profile", "minimal", "--no-self-update"], stage)
        compiler = run(["rustc", f"+{toolchain}", "-vV"], stage, capture=True).decode()
        if f"host: {target}\n" not in compiler.replace("\r\n", "\n"):
            raise ValueError(f"Expected a native {target} runner, got:\n{compiler}")
        cargo = ["cargo", f"+{toolchain}"]
        env = dict(os.environ)
        # CI points PROLINK_PACKAGE_TARGET_DIR at a cached directory so release
        # builds reuse compiled vendored dependencies between runs. Unset, every
        # build starts from an empty target directory inside the stage.
        target_dir = Path(os.environ.get("PROLINK_PACKAGE_TARGET_DIR") or stage / "target")
        env["CARGO_TARGET_DIR"] = str(target_dir)
        vendor = run([*cargo, "vendor", "--locked", "--versioned-dirs", "vendor"],
                     source, capture=True, env=env)
        config = source / ".cargo" / "config.toml"
        config.parent.mkdir(exist_ok=True)
        config.write_bytes(vendor)
        vendor_cfg = tomllib.loads(vendor.decode())
        if vendor_cfg["source"]["vendored-sources"]["directory"] != "vendor":
            raise ValueError("Corresponding source must use a relocatable vendor directory")
        args = ["--locked", "--offline", "--target", target, "-p", "prolink-cli"]
        run([*cargo, "test", *args, "--no-default-features", "--test", "offline"], source, env=env)
        wired = mode == "wired"
        stems = (("prolink", False), ("prolink-offline", True)) if wired else (("prolink", False),)
        binaries = []
        versions = {}
        rebuild = []
        for stem, offline in stems:
            build_args = ["build", *args, "--release", "--bin", stem]
            if offline:
                build_args.append("--no-default-features")
            run([*cargo, *build_args], source, env=env)
            exe = target_dir / target / "release" / (stem + (".exe" if wired else ""))
            if target.endswith("-apple-darwin"):
                # Seal the native helper before it enters the CLI ZIP so the
                # Finder application can bundle the identical signed bytes.
                run(["/usr/bin/codesign", "--force", "--sign", "-", "--timestamp=none",
                     "--identifier", f"com.github.fantuz.{stem}", exe], stage)
                run(["/usr/bin/codesign", "--verify", "--strict", exe], stage)
            smoke_dir = stage / ("built-" + stem)
            smoke_dir.mkdir()
            versions[exe.name] = smoke(exe, smoke_dir, offline=offline, wired=wired and not offline)
            if versions[exe.name] != f"{stem} {release_version}":
                raise ValueError(f"Packaged {stem} does not match VERSION: {versions[exe.name]!r}")
            rebuild.append([*cargo, *build_args])
            binaries.append((exe, offline))
        version = next(iter(versions.values()))
        build_info = stage / "BUILD.json"
        build_info.write_text(json.dumps({
            "source_commit": commit, "target": target, "mode": mode, "version": version,
            "rustc": compiler, "rebuild_argv_in_source": rebuild[0],
            "rebuild_commands": rebuild, "binaries": versions,
            "offline_tests": [*cargo, "test", *args, "--no-default-features", "--test", "offline"],
        }, indent=2) + "\n", encoding="utf-8")
        label = f"prolink-{target}-{mode}-{commit[:12]}.zip"
        archive = stage / label
        with zipfile.ZipFile(archive, "w") as zip_file:
            for exe, _ in binaries:
                add_file(zip_file, exe, "bin/" + exe.name, executable=True)
            add_file(zip_file, source / "LICENSE", "LICENSE")
            add_file(zip_file, build_info, "BUILD.json")
            for path in sorted(source.rglob("*")):
                if path.is_file() or path.is_symlink():
                    add_file(zip_file, path, "source/" + path.relative_to(source).as_posix(),
                             executable=(os.name != "nt" and bool(path.stat().st_mode & 0o111)))
        check_archive(archive, stage, binaries, wired=wired)
        with archive.open("rb") as file:
            digest = hashlib.file_digest(file, "sha256").hexdigest()
        shutil.copyfile(archive, out / label)
        (out / "SHA256SUMS").write_bytes(f"{digest}  {label}\n".encode("ascii"))
        print(f"{version}: {target} {mode} {digest} {label}")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", choices=TARGETS, required=True)
    parser.add_argument("--mode", choices=("live", "wired"), required=True)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--install-toolchain", action="store_true")
    args = parser.parse_args()
    repo = Path(__file__).resolve().parent.parent
    build(repo, args.target, args.mode, args.out.resolve(), args.install_toolchain)


if __name__ == "__main__":
    main()
