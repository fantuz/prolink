#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Build and test Prolink Desktop with helpers from the exact native CLI ZIP."""

import argparse
import ctypes
import hashlib
import json
import os
from pathlib import Path
import plistlib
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
    "aarch64-unknown-linux-gnu": ("aarch64", "live", ".tar.gz"),
    "x86_64-apple-darwin": ("x86_64", "live", ".zip"),
    "aarch64-apple-darwin": ("arm64", "live", ".zip"),
    "x86_64-pc-windows-msvc": ("AMD64", "wired", "-setup.exe"),
    "aarch64-pc-windows-msvc": ("ARM64", "wired", "-setup.exe"),
}
APP_NAME = "ProlinkDesktop"
MAC_APP = "Prolink Desktop.app"
MAC_BUNDLE_ID = "com.github.fantuz.prolink-desktop"
MAC_MINIMUM = "15.0"
MAC_SMOKE_RESULT = b"PROLINK DESKTOP SMOKE OK\n"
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
    suffix = ".zip" if target == "universal-apple-darwin" else TARGETS[target][2]
    return f"Prolink-Desktop-{version}-{target}{suffix}"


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
    # Both front ends must create a window and exercise the bundled helper
    # without sending packets to a deck.
    run(executable, "--smoke-test", cwd=executable.parent, timeout=35)


def bundle_tree(bundle):
    """Read-only snapshot of regular files and symlink targets."""
    rows = {}
    for item in bundle.rglob("*"):
        relative = item.relative_to(bundle).as_posix()
        if item.is_symlink():
            rows[relative] = ("link", os.readlink(item))
        elif item.is_file():
            rows[relative] = ("file", digest(item), item.stat().st_mode & 0o777)
        elif item.is_dir():
            rows[relative] = ("directory",)
        else:
            raise ValueError(f"Unexpected app bundle member: {relative}")
    return rows


def verify_developer_id(path, team=None, *, disk_image=False):
    """Require the release team and timestamp, plus hardened runtime on executable code."""
    run("/usr/bin/codesign", "--verify", "--strict", path)
    signature = subprocess.run(
        ["/usr/bin/codesign", "--display", "--verbose=4", str(path)],
        capture_output=True, check=True, timeout=30,
    ).stderr.decode("utf-8")
    signer = re.search(r"^TeamIdentifier=([A-Z0-9]{10})$", signature, re.MULTILINE)
    if (not signer or (team is not None and signer[1] != team)
            or "\nAuthority=Developer ID Application:" not in signature
            or "\nTimestamp=" not in signature
            or (disk_image and f"\nIdentifier={MAC_BUNDLE_ID}.dmg\n" not in signature)
            or (not disk_image and "(runtime)" not in signature)):
        raise ValueError(f"Unexpected Developer ID signature for {path.name}")
    return signer[1]


def mac_identity(version):
    return {
        "CFBundleIdentifier": MAC_BUNDLE_ID,
        "CFBundleExecutable": APP_NAME,
        "CFBundlePackageType": "APPL",
        "CFBundleName": INSTALL_NAME,
        "CFBundleDisplayName": INSTALL_NAME,
        "CFBundleShortVersionString": version,
        "CFBundleVersion": version,
        "LSMinimumSystemVersion": MAC_MINIMUM,
        "NSHighResolutionCapable": True,
        "NSLocalNetworkUsageDescription": (
            "Listen for DJ decks or share an export on the wired network you select."
        ),
    }


def build_macos_bundle(app, arch, version, helpers, metadata):
    contents = app / "Contents"
    resources = contents / "Resources"
    (contents / "MacOS").mkdir(parents=True)
    with (contents / "Info.plist").open("xb") as stream:
        plistlib.dump(mac_identity(version), stream)
    sources = sorted((ROOT / "desktop" / "macos").glob("*.swift"))
    run("/usr/bin/xcrun", "swiftc", "-swift-version", "5", "-parse-as-library", "-O",
        "-target", f"{arch}-apple-macosx{MAC_MINIMUM}", *sources, "-o", contents / "MacOS" / APP_NAME,
        timeout=240)
    # Never modify the CLI bytes when preparing the ad-hoc archive.
    shutil.copytree(helpers, resources / "helpers")
    shutil.copytree(metadata, resources / "provenance")
    shutil.copy2(metadata / "VERSION", resources / "VERSION")
    run("/usr/bin/codesign", "--force", "--sign", "-", "--timestamp=none", app)


def check_macos_runtime(app):
    """The SwiftUI launcher and the Rust helper are the only shipped code."""
    contents = app / "Contents"
    allowed = {contents / "MacOS" / APP_NAME, contents / "Resources" / "helpers" / "prolink"}
    if (contents / "Frameworks").exists():
        raise ValueError("Unexpected bundled runtime")
    for item in app.rglob("*"):
        if item.is_symlink() or (item.is_file() and item.stat().st_mode & 0o111 and item not in allowed):
            raise ValueError(f"Unexpected executable or link in app: {item}")


def check_macos_dependencies(executable, arch):
    libraries = run("/usr/bin/otool", "-arch", arch, "-L", executable, capture=True).decode().splitlines()[1:]
    if not libraries:
        raise ValueError("Missing Mac dependency information")
    for line in libraries:
        path = line.strip().split(" (", 1)[0]
        if (".." in Path(path).parts or not (path.startswith(("/System/Library/", "/usr/lib/"))
                or re.fullmatch(r"@rpath/libswift[A-Za-z0-9_]+\.dylib", path))):
            raise ValueError(f"Unexpected Mac library: {path}")
    commands = run("/usr/bin/otool", "-arch", arch, "-l", executable, capture=True).decode()
    # Older Intel deployment targets still use LC_VERSION_MIN_MACOSX.
    versions = re.findall(r"^[ \t]+minos[ \t]+(\d+(?:\.\d+){0,2})[ \t]*$", commands, re.MULTILINE)
    versions += re.findall(r"cmd LC_VERSION_MIN_MACOSX\s+cmdsize \d+\s+version (\d+(?:\.\d+){0,2})\s", commands)
    if len(versions) != 1:
        raise ValueError(f"Missing or ambiguous minimum macOS version: {executable}")
    minimum = tuple(map(int, versions[0].split(".")))
    if minimum > (*map(int, MAC_MINIMUM.split(".")), 0):
        raise ValueError(f"Unsupported minimum macOS {versions[0]}: {executable}")
    for path in re.findall(r"^\s+path (.+?) \(offset \d+\)$", commands, re.MULTILINE):
        if path.rstrip("/") not in {"/usr/lib/swift", "@executable_path/../Frameworks"}:
            raise ValueError(f"Unexpected Mac runtime search path: {path}")


def verify_macos_bundle(app, arch, version, helpers, *, team=None):
    plist = app / "Contents" / "Info.plist"
    run("/usr/bin/plutil", "-lint", plist)
    with plist.open("rb") as stream:
        info = plistlib.load(stream)
    if (any(info.get(key) != value for key, value in mac_identity(version).items())
            or info.get("LSUIElement") or info.get("LSBackgroundOnly")):
        raise ValueError("Unexpected Finder bundle identity or version")
    check_macos_runtime(app)
    launcher = app / "Contents" / "MacOS" / APP_NAME
    helper_dir = app / "Contents" / "Resources" / "helpers"
    check_helper_bytes(helper_dir, helpers)
    for executable in (launcher, *(helper_dir / name for name in helpers)):
        if not executable.is_file() or not os.access(executable, os.X_OK):
            raise ValueError(f"Missing Finder executable: {executable}")
        actual = run("/usr/bin/lipo", "-archs", executable, capture=True).decode().split()
        if sorted(actual) != (["arm64", "x86_64"] if arch == "universal" else [arch]):
            raise ValueError(f"Wrong native architecture: {executable}")
        for cpu in actual:
            check_macos_dependencies(executable, cpu)
        run("/usr/bin/codesign", "--verify", "--all-architectures", "--strict", executable)
    run("/usr/bin/codesign", "--verify", "--deep", "--strict", app)
    signature = subprocess.run(
        ["/usr/bin/codesign", "--display", "--verbose=4", str(app)],
        capture_output=True, check=True, timeout=30,
    ).stderr.decode("utf-8")
    if (f"Identifier={MAC_BUNDLE_ID}\n" not in signature or (team is None and "Signature=adhoc" not in signature)
            or "Sealed Resources version=" not in signature):
        raise ValueError("Unexpected Finder bundle signature metadata")
    if team is not None:
        verify_developer_id(app, team)
        for name in helpers:
            verify_developer_id(helper_dir / name, team)
    return launcher


def normal_launch(app, stage):
    """Test the no-arguments launch and normal Quit, independently of in-app smoke mode."""
    observer = stage / "ProlinkLaunchCheck"
    run("/usr/bin/xcrun", "swiftc", "-swift-version", "5", "-parse-as-library",
        ROOT / "packaging/desktop/LaunchCheck.swift", "-o", observer, timeout=120)
    run(observer, app, timeout=55)


def finder_smoke(app, result):
    """Do not trust `open`'s status alone; require the app's own evidence."""
    result.parent.mkdir(mode=0o700)
    stdout = result.parent / "finder.stdout"
    stderr = result.parent / "finder.stderr"
    stdout.touch(mode=0o600)
    stderr.touch(mode=0o600)
    try:
        subprocess.run([
            "/usr/bin/open", "-n", "-W", "--stdout", str(stdout), "--stderr", str(stderr),
            "-a", str(app), "--args", "--smoke-test", "--smoke-result", str(result),
        ], check=True, timeout=45)
    except (subprocess.TimeoutExpired, subprocess.CalledProcessError) as error:
        detail = stderr.read_text(errors="replace")[-4000:]
        raise RuntimeError(f"Finder launch failed ({type(error).__name__}): {detail}") from error
    if result.is_symlink() or not result.is_file() or result.read_bytes() != MAC_SMOKE_RESULT:
        raise RuntimeError(f"Finder did not complete desktop smoke: {stderr.read_text(errors='replace')[-4000:]}")


def qualify_macos_archive(release, stage, arch, version, helpers, *, team=None):
    # Drag-install semantics without modifying the real Applications folder.
    extracted = stage / "Relocated Applications Folder"
    run("/usr/bin/ditto", "-x", "-k", release, extracted)
    alias = stage / "Current Applications"
    alias.symlink_to(extracted, target_is_directory=True)
    app = alias / MAC_APP
    launcher = verify_macos_bundle(app, arch, version, helpers, team=team)
    if team is not None:
        run("/usr/bin/xcrun", "stapler", "validate", app)
        run("/usr/sbin/spctl", "--assess", "--type", "execute", app)
    before = bundle_tree(app)
    # Use a genuine first launch before a smoke invocation can register a copy.
    normal_launch(app, stage)
    finder_smoke(app, stage / "Finder Launch Evidence" / "completion.txt")
    direct = stage / "direct-completion.txt"
    run(launcher, "--smoke-test", "--smoke-result", direct, cwd=launcher.parent, timeout=35)
    if direct.is_symlink() or not direct.is_file() or direct.read_bytes() != MAC_SMOKE_RESULT:
        raise RuntimeError("Direct launch did not complete the desktop smoke test")
    if bundle_tree(app) != before:
        raise ValueError("The app bundle changed during direct or Finder launch")
    verify_macos_bundle(app, arch, version, helpers, team=team)
    # Download quarantine must not break the code seal.
    quarantined = stage / "Quarantined Copy" / MAC_APP
    quarantined.parent.mkdir()
    run("/usr/bin/ditto", app, quarantined)
    run("/usr/bin/xattr", "-w", "com.apple.quarantine", "0081;00000000;Prolink CI;", quarantined)
    run("/usr/bin/xattr", "-p", "com.apple.quarantine", quarantined)
    verify_macos_bundle(quarantined, arch, version, helpers, team=team)
    # Negative control on the test copy only: a changed bundled data file
    # must invalidate the resource seal; never re-sign the changed copy.
    version_resource = quarantined / "Contents" / "Resources" / "VERSION"
    if version_resource.is_symlink() or not version_resource.is_file():
        raise ValueError("Expected a sealed VERSION resource")
    with version_resource.open("ab") as stream:
        stream.write(b"altered\n")
    result = subprocess.run(
        ["/usr/bin/codesign", "--verify", "--deep", "--strict", str(quarantined)],
        capture_output=True, timeout=30,
    )
    if result.returncode == 0:
        raise ValueError("macOS accepted a modified sealed resource")
    print(f"{arch}: relocated Finder launch completed; signature and sealed content unchanged")
    return app


def check_helper_bytes(directory, helpers):
    actual = {item.name: digest(item) for item in directory.iterdir() if item.is_file()}
    if actual != helpers:
        raise ValueError(f"Bundled helper hashes differ from the CLI package: {directory}")


WINDOWS_INSTALL_ERRORS = {
    20: "native architecture detection failed or target does not match",
    21: "could not inspect an installation path",
    22: "installation path contains a link or junction",
    23: "existing install directory is not owned by Prolink Desktop",
    24: "uninstaller is outside the fixed per-user directory",
    25: "failed to write the per-user installation",
    26: "could not remove packaged files",
}


def windows_setup_step(command, phase, expected_code=0):
    result = subprocess.run(command, check=False, timeout=120)
    if result.returncode != expected_code:
        detail = WINDOWS_INSTALL_ERRORS.get(result.returncode, "NSIS reported no further detail")
        raise RuntimeError(
            f"Windows {phase}: expected exit {expected_code}, got {result.returncode}: {detail}"
        )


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
        windows_setup_step([str(old_setup), "/S"], "clean install of upgrade fixture")
        if edition() != previous or not shortcut.is_file():
            raise ValueError("Previous-version setup failed")
        smoke(install / f"{APP_NAME}.exe")
        foreign.write_text("leave me in place", encoding="utf-8")
        windows_setup_step(f'"{release}" /S /D={wrong_directory}', "upgrade")
        if edition() != version or set(wrong_directory.iterdir()) != {wrong_sentinel}:
            raise ValueError("Upgrade failed or attempted to honor a custom directory")
        check_helper_bytes(install / "_internal" / "helpers", helpers)
        smoke(install / f"{APP_NAME}.exe")
        # _?= is NSIS's synchronous uninstall mode; run a temporary copy
        # so the real installed uninstaller can delete itself.
        uninstall_copy = stage / "TestUninstall.exe"
        shutil.copy2(install / "Uninstall.exe", uninstall_copy)
        windows_setup_step(f'"{uninstall_copy}" /S _?={install}', "uninstall")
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
        # Native negative control: the fixed profile path must not redirect
        # setup to a different directory. mklink /J is scoped to our clean CI
        # profile and both endpoints are synthetic; no administrator needed.
        foreign.unlink()
        install.rmdir()
        redirected = stage / "junction target"
        redirected.mkdir()
        sentinel = redirected / "keep.txt"
        sentinel.write_text("preserve redirected data", encoding="utf-8")
        cmd = Path(os.environ["SystemRoot"]) / "System32" / "cmd.exe"
        run(cmd, "/d", "/c", "mklink", "/J", install, redirected, timeout=20)
        try:
            if not install.is_junction():
                raise ValueError("The qualification fixture must be a directory junction")
            windows_setup_step([str(release), "/S"], "junction refusal", expected_code=22)
            if (set(redirected.iterdir()) != {sentinel} or
                    sentinel.read_text(encoding="utf-8") != "preserve redirected data"):
                raise ValueError("Setup modified the rejected junction target")
        finally:
            # On Windows rmdir removes the junction entry, not its contents.
            if install.is_junction():
                install.rmdir()
    finally:
        if not install.is_junction() and foreign.is_file():
            foreign.unlink()
        if not install.is_junction() and install.is_dir() and not any(install.iterdir()):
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

        (metadata / "SOURCE.txt").write_text(
            f"Source commit: {sha}\nhttps://github.com/fantuz/prolink/tree/{sha}\n"
            f"Matching release and vendored CLI build source: "
            f"https://github.com/fantuz/prolink/releases/tag/v{version}\n",
            encoding="utf-8")
        (metadata / "BUILD.json").write_text(json.dumps({
            "schema_version": SCHEMA_VERSION, "source_commit": sha, "version": version,
            "target": target, "helpers": hashes,
        }, indent=2) + "\n", encoding="utf-8")
        release = stage / published_name
        if suffix == ".zip":
            app = stage / "dist" / MAC_APP
            build_macos_bundle(app, arch, version, helpers, metadata)
            verify_macos_bundle(app, arch, version, hashes)
            run("/usr/bin/ditto", "-c", "-k", "--keepParent", app, release)
            qualify_macos_archive(release, stage, arch, version, hashes)
        else:
            shutil.copytree(ROOT / "packaging" / "desktop" / "licenses", metadata / "licenses")
            args = [
                sys.executable, "-m", "PyInstaller", "--noconfirm", "--noupx",
                "--onedir", "--name", APP_NAME,
                "--add-data", f"{metadata / 'VERSION'}:.",
                "--add-data", f"{metadata}:provenance",
            ]
            if sys.platform == "win32":
                args += ["--windowed"]
            run(*args, ROOT / "desktop" / "prolink_desktop.py", cwd=stage, timeout=300)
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
        if suffix == ".zip":
            manifest["macos_finder_launch_verified"] = True
            manifest["macos_normal_launch_idle_quit_verified"] = True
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
