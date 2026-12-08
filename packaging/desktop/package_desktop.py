#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Freeze and test Prolink Desktop with helpers from the exact native CLI ZIP."""

import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import sys
import tarfile
import tempfile
import zipfile

ROOT = Path(__file__).resolve().parents[2]
TARGETS = {
    "x86_64-unknown-linux-gnu": ("x86_64", "live", ".tar.gz"),
    "x86_64-apple-darwin": ("x86_64", "live", ".zip"),
    "aarch64-apple-darwin": ("arm64", "live", ".zip"),
    "x86_64-pc-windows-msvc": ("AMD64", "wired", "-setup.exe"),
    "aarch64-pc-windows-msvc": ("ARM64", "wired", "-setup.exe"),
}
APP_NAME = "ProlinkDesktop"
MAC_APP = "Prolink Desktop.app"
INSTALL_NAME = "Prolink Desktop"
UNINSTALL_KEY = r"Software\Microsoft\Windows\CurrentVersion\Uninstall\fantuz.ProlinkDesktop"
SCHEMA_VERSION = 1


def run(*args, cwd=None, timeout=90, capture=False):
    return subprocess.run([str(a) for a in args], cwd=cwd, check=True,
                          stdout=subprocess.PIPE if capture else None, timeout=timeout).stdout


def digest(path):
    with path.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def asset_name(version, target):
    return f"Prolink-Desktop-{version}-{target}{TARGETS[target][2]}"


def get_helpers(directory, headers, target, version, commit, stage):
    mode = TARGETS[target][1]
    filename = f"prolink-{target}-{mode}-{commit[:12]}.zip"
    archive = directory / filename
    if (directory / "SHA256SUMS").read_bytes() != f"{digest(archive)}  {filename}\n".encode("ascii"):
        raise ValueError("CLI ZIP checksum mismatch")
    expected = {"prolink.exe": f"prolink {version}", "prolink-offline.exe": f"prolink-offline {version}"} if mode == "wired" else {"prolink": f"prolink {version}"}
    with zipfile.ZipFile(archive) as package:
        entries = package.namelist()
        if len(entries) != len(set(entries)) or {p for p in entries if p.startswith("bin/")} != {f"bin/{p}" for p in expected}:
            raise ValueError("CLI ZIP contains unexpected executable paths")
        build = json.loads(package.read("BUILD.json"))
        if (build.get("target"), build.get("mode"), build.get("source_commit"), build.get("binaries")) != (target, mode, commit, expected):
            raise ValueError("CLI ZIP does not match the native target, version and source")
        version_file = package.read("source/VERSION").decode("ascii").strip()
        if version_file != version:
            raise ValueError("CLI ZIP VERSION mismatch")
        stage.mkdir()
        helpers = {}
        for name in expected:
            path = stage / name
            path.write_bytes(package.read(f"bin/{name}"))
            path.chmod(0o755)
            helpers[name] = digest(path)
        headers.write_bytes(package.read("LICENSE"))
    return helpers


def windows_machine(executable):
    """Read PE machine field; never infer payload architecture from the stub."""
    with executable.open("rb") as stream:
        if stream.read(2) != b"MZ":
            raise ValueError(f"Expected executable: {executable}")
        stream.seek(0x3C)
        stream.seek(struct.unpack("<I", stream.read(4))[0])
        if stream.read(4) != b"PE\0\0":
            raise ValueError(f"Expected PE signature: {executable}")
        return struct.unpack("<H", stream.read(2))[0]


def write_windows_includes(payload, destination):
    installs = []
    uninstalls = []
    directories = set()
    check_paths = []

    def winpath(path):
        return "\\".join(path.parts)

    for item in sorted(payload.rglob("*")):
        relative = item.relative_to(payload)
        if item.is_symlink() or not all(re.fullmatch(r"[A-Za-z0-9 _.+=-]+", part)
                                        and not part.endswith((" ", "."))
                                        for part in relative.parts):
            raise ValueError(f"Unexpected installer member: {relative}")
        check_paths.append(f'  !insertmacro RejectReparse "$INSTDIR\\{winpath(relative)}"')
        if item.is_dir():
            directories.add(relative)
            continue
        if not item.is_file():
            raise ValueError(f"Expected a file: {relative}")
        subdir = relative.parent
        install_path = "$INSTDIR" if subdir == Path(".") else f"$INSTDIR\\{winpath(subdir)}"
        installs.extend((f'  SetOutPath "{install_path}"',
                         f'  File "payload\\{winpath(relative)}"'))
        uninstalls.append(f'  Delete "$INSTDIR\\{winpath(relative)}"')
    uninstalls.append("  IfErrors +2")
    uninstalls.append("  Goto +2")
    uninstalls.append("  Goto uninstallError")
    for relative in sorted(directories, key=lambda path: (-len(path.parts), str(path))):
        uninstalls.append(f'  RMDir "$INSTDIR\\{winpath(relative)}"')
    # Failure to remove a non-empty directory is intentional: local files
    # not installed by this package must survive uninstall.
    uninstalls.append("  ClearErrors")
    for filename, lines in (("install-files.nsh", installs), ("uninstall-files.nsh", uninstalls),
                            ("check-paths.nsh", check_paths)):
        (destination / filename).write_text("\n".join(lines) + "\n", encoding="utf-8")


def windows_known_folder(index):
    buffer = ctypes.create_unicode_buffer(260)
    result = ctypes.windll.shell32.SHGetFolderPathW(None, index, None, 0, buffer)
    if result:
        raise OSError(f"Could not locate Windows user folder {index}: {result}")
    return Path(buffer.value)


def compile_setup(compiler, stage, version, arch, destination):
    run(compiler, "/NOCD", f"/DAPP_VERSION={version}", f"/DNATIVE_ARCH={arch}",
        "prolink.nsi", cwd=stage, timeout=240)
    (stage / "Prolink-Setup.exe").replace(destination)


def smoke(executable):
    # PyInstaller --windowed applications have no stdout/stderr on Windows.
    # The app's exit status is the actual result of creating a Tk window and
    # invoking the bundled helper versions, with no network.
    run(executable, "--smoke-test", cwd=executable.parent, timeout=35)


def check_helper_bytes(directory, helpers):
    actual = {item.name: digest(item) for item in directory.iterdir() if item.is_file()}
    if actual != helpers:
        raise ValueError(f"Bundled helper hashes differ from the CLI package: {directory}")


def windows_installer(stage, frozen, release, helpers, version, target, compiler):
    import winreg

    full_appdata = windows_known_folder(0x1C)
    install = full_appdata / "Programs" / INSTALL_NAME
    shortcut = windows_known_folder(0x02) / INSTALL_NAME / f"{INSTALL_NAME}.lnk"
    env_arch = TARGETS[target][0]
    machine = 0xAA64 if env_arch == "ARM64" else 0x8664
    if windows_machine(frozen / f"{APP_NAME}.exe") != machine:
        raise ValueError("PyInstaller froze the wrong Windows architecture")
    for filename in helpers:
        if windows_machine(frozen / "_internal" / "helpers" / filename) != machine:
            raise ValueError(f"Helper has wrong Windows architecture: {filename}")
    if os.environ.get("GITHUB_ACTIONS") != "true":
        raise ValueError("The exact installer test requires an isolated GitHub Actions profile")
    if install.exists() or shortcut.exists():
        raise ValueError("Refusing to test over an existing installation")
    try:
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, UNINSTALL_KEY):
            raise ValueError("Refusing to test over an existing uninstall registration")
    except FileNotFoundError:
        pass
    shutil.copy2(ROOT / "packaging" / "desktop" / "prolink.nsi", stage / "prolink.nsi")
    frozen.rename(stage / "payload")
    write_windows_includes(stage / "payload", stage)
    compile_setup(compiler, stage, version, machine, release)
    # Simulate a previous install using the same native payload, with only
    # the earlier setup version changed. No earlier desktop release exists.
    major, minor, patch = map(int, version.split("."))
    if patch == 0:
        previous = f"{major}.{minor-1}.0" if minor else f"{major-1}.0.0"
    else:
        previous = f"{major}.{minor}.{patch-1}"
    old_setup = stage / "PreviousSetup.exe"
    compile_setup(compiler, stage, previous, machine, old_setup)
    wrong_directory = stage / "never install here"
    wrong_directory.mkdir()
    wrong_sentinel = wrong_directory / "external-data.txt"
    wrong_sentinel.write_text("outside setup", encoding="utf-8")
    foreign = install / "untracked-user-file.txt"

    def edition():
        with winreg.OpenKey(winreg.HKEY_CURRENT_USER, UNINSTALL_KEY) as key:
            return winreg.QueryValueEx(key, "DisplayVersion")[0]

    try:
        run(old_setup, "/S", timeout=120)
        if edition() != previous or not shortcut.is_file():
            raise ValueError("Previous-version setup failed")
        smoke(install / f"{APP_NAME}.exe")
        foreign.write_text("leave me in place", encoding="utf-8")
        subprocess.run(f'"{release}" /S /D={wrong_directory}', check=True, timeout=120)
        if edition() != version or set(wrong_directory.iterdir()) != {wrong_sentinel}:
            raise ValueError("Upgrade failed or attempted to honor a custom directory")
        check_helper_bytes(install / "_internal" / "helpers", helpers)
        smoke(install / f"{APP_NAME}.exe")
        # _?= is NSIS's synchronous uninstall mode; run a temporary copy
        # so the real installed uninstaller can delete itself.
        uninstall_copy = stage / "TestUninstall.exe"
        shutil.copy2(install / "Uninstall.exe", uninstall_copy)
        subprocess.run(f'"{uninstall_copy}" /S _?={install}', check=True, timeout=120)
        if shortcut.exists() or {p.name for p in install.iterdir()} != {foreign.name}:
            raise ValueError("Uninstall left packaged files or touched local user data")
        if foreign.read_text(encoding="utf-8") != "leave me in place":
            raise ValueError("Uninstall modified unrelated user data")
        try:
            edition()
        except FileNotFoundError:
            pass
        else:
            raise ValueError("Uninstall left a per-user registration")
    finally:
        if foreign.is_file():
            foreign.unlink()
        if install.is_dir() and not any(install.iterdir()):
            install.rmdir()


def build(target, cli_dir, out, compiler):
    arch, mode, suffix = TARGETS[target]
    if (target.endswith("msvc") != (sys.platform == "win32") or
            target.endswith("darwin") != (sys.platform == "darwin")):
        raise ValueError(f"Expected a native runner for {target}")
    sha = run("git", "rev-parse", "--verify", "HEAD^{commit}", cwd=ROOT, capture=True).decode().strip()
    version = (ROOT / "VERSION").read_text(encoding="ascii").strip()
    if not re.fullmatch(r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)", version):
        raise ValueError("Invalid desktop version")
    notes = ROOT / "releases" / f"v{version}.md"
    if not notes.is_file():
        raise ValueError("Missing curated release notes")
    out.mkdir()
    published_name = asset_name(version, target)
    with tempfile.TemporaryDirectory(prefix="prolink-desktop-") as directory:
        stage = Path(directory)
        helpers = stage / "helpers"
        metadata = stage / "provenance"
        metadata.mkdir()
        hashes = get_helpers(cli_dir, metadata / "LICENSE", target, version, sha, helpers)
        (metadata / "VERSION").write_text(version + "\n", encoding="ascii")
        shutil.copy2(notes, metadata / "RELEASE-NOTES.md")
        shutil.copytree(ROOT / "packaging" / "desktop" / "licenses", metadata / "licenses")
        (metadata / "SOURCE.txt").write_text(
            f"Source commit: {sha}\nhttps://github.com/fantuz/prolink/tree/{sha}\n"
            f"Matching release and vendored CLI build source: "
            f"https://github.com/fantuz/prolink/releases/tag/v{version}\n",
            encoding="utf-8")
        (metadata / "BUILD.json").write_text(json.dumps({
            "schema_version": SCHEMA_VERSION, "source_commit": sha, "version": version,
            "target": target, "helpers": hashes,
        }, indent=2) + "\n", encoding="utf-8")
        args = [
            sys.executable, "-m", "PyInstaller", "--noconfirm", "--noupx",
            "--onedir", "--name", APP_NAME,
            "--add-data", f"{metadata / 'VERSION'}:.",
            "--add-data", f"{metadata}:provenance",
        ]
        if sys.platform == "darwin":
            args += ["--windowed", "--target-arch", arch,
                     "--osx-bundle-identifier", "com.github.fantuz.prolink-desktop"]
        elif sys.platform == "win32":
            args += ["--windowed"]
        run(*args, ROOT / "desktop" / "prolink_desktop.py", cwd=stage, timeout=300)
        release = stage / published_name
        if suffix == ".zip":
            app = stage / "dist" / f"{APP_NAME}.app"
            app.rename(stage / "dist" / MAC_APP)
            app = stage / "dist" / MAC_APP
            # PyInstaller auto-detects and modifies executable add-data
            # inputs on macOS. Install the exact CLI bytes afterwards and
            # sign the outer bundle without re-signing nested executables.
            shutil.copytree(helpers, app / "Contents" / "Resources" / "helpers")
            (app / "Contents" / "Frameworks" / "helpers").symlink_to("../Resources/helpers", target_is_directory=True)
            run("codesign", "--force", "--sign", "-", app)
            run("codesign", "--verify", "--deep", "--strict", app)
            run("ditto", "-c", "-k", "--keepParent", app, release)
            extracted = stage / "unpacked"
            run("ditto", "-x", "-k", release, extracted)
            app = extracted / MAC_APP
            run("codesign", "--verify", "--deep", "--strict", app)
            launcher = app / "Contents" / "MacOS" / APP_NAME
            if run("lipo", "-archs", launcher, capture=True).decode().split() != [arch]:
                raise ValueError("App binary has the wrong macOS architecture")
            check_helper_bytes(app / "Contents" / "Resources" / "helpers", hashes)
            smoke(launcher)
        else:
            app = stage / "dist" / APP_NAME
            shutil.copytree(helpers, app / "_internal" / "helpers")
            if suffix == "-setup.exe":
                shutil.copy2(metadata / "LICENSE", app / "LICENSE")
                check_helper_bytes(app / "_internal" / "helpers", hashes)
                windows_installer(stage, app, release, hashes, version, target, compiler)
            else:
                with tarfile.open(release, "w:gz") as archive:
                    archive.add(app, arcname=APP_NAME)
                extracted = stage / "unpacked"
                with tarfile.open(release, "r:gz") as archive:
                    archive.extractall(extracted, filter="data")
                app = extracted / APP_NAME
                check_helper_bytes(app / "_internal" / "helpers", hashes)
                smoke(app / APP_NAME)
        sha256 = digest(release)
        manifest = {
            "schema_version": SCHEMA_VERSION, "source_commit": sha, "version": version,
            "target": target, "asset": published_name, "sha256": sha256,
            "size_bytes": release.stat().st_size, "helpers": hashes,
            "native_smoke_verified": True,
        }
        if mode == "wired":
            manifest["windows_install_upgrade_uninstall_verified"] = True
        shutil.copyfile(release, out / published_name)
        (out / "DESKTOP-BUILD.json").write_text(json.dumps(manifest, indent=2) + "\n", encoding="utf-8")
        (out / "SHA256SUMS").write_bytes(f"{sha256}  {published_name}\n".encode("ascii"))
        print(f"{published_name}: native smoke and helper identity verified ({sha256})")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--target", required=True, choices=TARGETS)
    parser.add_argument("--cli-dir", required=True, type=Path)
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--makensis", default="makensis")
    options = parser.parse_args()
    build(options.target, options.cli_dir.resolve(), options.out.resolve(), options.makensis)
