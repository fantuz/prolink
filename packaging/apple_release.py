#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Join tested Intel and Apple Silicon builds. Only native qualification runs the signed code."""

import argparse
from contextlib import contextmanager
import copy
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import platform
import posixpath
import re
import shutil
import stat
import subprocess
import sys
import tempfile
import uuid
import zipfile

from desktop import package_desktop as desktop
import package_cli
import macos_universal as universal

TARGETS = tuple(universal.ARCHES.values())
RECEIPT = "macos-receipt.json"
RESOURCES = "Contents/Resources"
HELPER = f"{RESOURCES}/helpers/prolink"
PROVENANCE = f"{RESOURCES}/provenance/BUILD.json"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def provenance(sha, version, target, helper_hash):
    return {"schema_version": 1, "source_commit": sha, "version": version,
            "target": target, "helpers": {"prolink": helper_hash}}


def names(sha, version, target):
    return f"prolink-{target}-live-{sha[:12]}.zip", desktop.asset_name(version, target)


def requires_dmg(version):
    # Preserve the original v0.8.4 ZIP-only receipt format.
    return tuple(map(int, version.split("."))) > (0, 8, 4)


def submission_id(value):
    token = uuid.UUID(str(value))
    require(token.int and str(token) == value, "Invalid Apple submission ID")
    return value


def image_receipt(image, identifier):
    require(image.stat().st_size > 0, "Empty Mac disk image")
    return {"id": submission_id(identifier), "status": "Accepted", "stapled": image.name,
            "sha256": desktop.digest(image)}


def check_bundle_paths(archive):
    """Reject alternate roots, symlink traversal and special files before ditto."""
    root = desktop.MAC_APP
    with zipfile.ZipFile(archive) as z:
        require(len(z.infolist()) <= 10000 and sum(m.file_size for m in z.infolist()) <= 1024**3,
                "Oversized Desktop archive")
        paths, links = set(), set()
        for item in z.infolist():
            name = item.filename.rstrip("/")
            path = PurePosixPath(name)
            require(path.parts and path.parts[0] == root and name == str(path)
                    and ".." not in path.parts and "\\" not in name, "Unsafe app archive path")
            folded = PurePosixPath(name.casefold())
            require(folded not in paths, "Duplicate app archive entry")
            paths.add(folded)
            mode = item.external_attr >> 16
            if stat.S_ISLNK(mode):
                links.add(folded)
                require(item.file_size <= 4096, "Oversized app symlink")
                dest = z.read(item).decode()
                resolved = posixpath.normpath(posixpath.join(str(path.parent), dest))
                require(not dest.startswith("/") and resolved.startswith(root + "/"),
                        "External app symlink")
            else:
                require(stat.S_ISREG(mode) or stat.S_ISDIR(mode), "Unexpected app member type")
        require(all(links.isdisjoint(path.parents) for path in paths), "App member below symlink")
        for path in (HELPER, PROVENANCE, "Contents/MacOS/" + desktop.APP_NAME):
            entry = PurePosixPath(root.casefold(), path.casefold())
            require(entry not in links, "Unexpected symlink in signed application")
            require(stat.S_ISREG(z.getinfo(root + "/" + path).external_attr >> 16),
                    "App executable or provenance is not a regular file")


def unpack_app(archive, directory):
    check_bundle_paths(archive)
    desktop.run("/usr/bin/ditto", "-x", "-k", archive, directory)
    app = directory / desktop.MAC_APP
    require(not app.is_symlink() and app.is_dir(), "Expected one app directory")
    for path in app.rglob("*"):
        if path.is_symlink():
            require(path.resolve(strict=True).is_relative_to(app.resolve()), "External app link")
    return app


def replace_cli(original, signed, helper, record=None):
    """Preserve vendored sources and include both native build records in a joined ZIP."""
    with zipfile.ZipFile(original) as source, zipfile.ZipFile(signed, "x") as result:
        for info in source.infolist():
            if info.filename == "bin/prolink":
                package_cli.add_file(result, helper, info.filename, executable=True)
            elif info.filename == "BUILD.json" and record is not None:
                result.writestr(copy.copy(info), json.dumps(record, indent=2) + "\n")
            else:
                with source.open(info) as src, result.open(copy.copy(info), "w") as dst:
                    shutil.copyfileobj(src, dst)


def member_digest(archive, name):
    with archive.open(name) as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def check_sources(original, signed):
    with zipfile.ZipFile(original) as before, zipfile.ZipFile(signed) as after:
        require(before.namelist() == after.namelist(), "CLI file list changed")
        for name in before.namelist():
            if name != "bin/prolink":
                require(before.getinfo(name).external_attr == after.getinfo(name).external_attr
                        and member_digest(before, name) == member_digest(after, name),
                        f"CLI source or build evidence changed: {name}")


def verify_pair(folder, sha, version, target, originals=None):
    """Read the Apple job's immutable artifact without executing anything."""
    cli_name, app_name = names(sha, version, target)
    files = {cli_name, app_name, RECEIPT}
    image = (folder / app_name).with_suffix(".dmg")
    if requires_dmg(version):
        files.add(image.name)
    require(not folder.is_symlink() and folder.is_dir()
            and {p.name for p in folder.iterdir()} == files
            and all(p.is_file() and not p.is_symlink() for p in folder.iterdir()),
            "Unexpected signed Mac files")
    cli, app = folder / cli_name, folder / app_name
    evidence = json.loads((folder / RECEIPT).read_bytes())
    submission = submission_id(evidence["id"])
    inputs = evidence["input_sha256"]
    joined = target == universal.TARGET
    expected_names = {n for cpu in TARGETS for n in names(sha, version, cpu)} if joined else {cli_name, app_name}
    require(isinstance(inputs, dict) and set(inputs) == expected_names
            and all(re.fullmatch("[0-9a-f]{64}", value) for value in inputs.values()),
            "Invalid digests of the tested packages")
    check_bundle_paths(app)
    with zipfile.ZipFile(cli) as command, zipfile.ZipFile(app) as bundle:
        require(len(command.namelist()) == len(set(command.namelist())), "Duplicate signed CLI member")
        helper = member_digest(command, "bin/prolink")
        prefix = desktop.MAC_APP + "/"
        require(member_digest(bundle, prefix + HELPER) == helper, "Signed helper mismatch")
        require(json.loads(bundle.read(prefix + PROVENANCE)) == provenance(sha, version, target, helper),
                "Signed app provenance mismatch")
    expected = {
        "source_commit": sha, "version": version, "target": target, "id": submission,
        "status": "Accepted", "signing": "Developer ID Application", "stapled": desktop.MAC_APP,
        "cli_sha256": desktop.digest(cli), "desktop_sha256": desktop.digest(app), "helper_sha256": helper,
        "input_sha256": evidence["input_sha256"],
    }
    if requires_dmg(version):
        ticket = evidence.get("dmg")
        require(isinstance(ticket, dict) and ticket.get("id") != submission,
                "Expected a separate disk image submission")
        expected["dmg"] = image_receipt(image, ticket.get("id"))
    if joined:
        expected["slices"] = universal.verify_products(cli, app, originals, sha, version)
    require(evidence == expected, "Apple receipt mismatch")
    require(evidence["cli_sha256"] not in inputs.values() and evidence["desktop_sha256"] not in inputs.values(),
            "Signing did not replace both ad-hoc inputs")
    if originals is not None:
        paths = [p for pair in originals for p in pair] if joined else originals
        require(evidence["input_sha256"] == {p.name: desktop.digest(p) for p in paths},
                "Apple receipt does not match the tested packages")
        if not joined:
            check_sources(originals[0], cli)
    return evidence


def sign(path, *, identifier=None, disk_image=False):
    args = ["/usr/bin/codesign", "--force", "--sign", os.environ["APPLE_SIGN_ID"],
            "--keychain", os.environ["APPLE_KEYCHAIN"], "--timestamp"]
    if not disk_image:
        args.extend(["--options", "runtime"])
    if identifier:
        args.extend(["--identifier", identifier])
    desktop.run(*args, path)
    desktop.verify_developer_id(path, os.environ["APPLE_TEAM_ID"], disk_image=disk_image)


def submit(submission, work):
    archive = work / "submission.zip"
    desktop.run("/usr/bin/ditto", "-c", "-k", "--keepParent", submission, archive)
    return notarize(archive)


def notarize(archive):
    # Submit the signed DMG directly. Only the app and CLI use a transport ZIP.
    result = json.loads(subprocess.check_output([
        "/usr/bin/xcrun", "notarytool", "submit", archive, "--keychain-profile", "prolink-notary",
        "--keychain", os.environ["APPLE_KEYCHAIN"], "--wait", "--timeout", "45m",
        "--output-format", "json",
    ], text=True, timeout=2820))
    identifier = uuid.UUID(str(result.get("id")))
    require(identifier.int and result.get("status") == "Accepted",
            f"Apple did not accept submission {identifier}")
    print("Apple accepted submission", identifier)
    return str(identifier)


def build_image(app, image, work):
    stage = work / "Image"
    stage.mkdir()
    desktop.run("/usr/bin/ditto", app, stage / desktop.MAC_APP)
    (stage / "Applications").symlink_to("/Applications", target_is_directory=True)
    desktop.run("/usr/bin/hdiutil", "create", "-srcfolder", stage, "-volname", desktop.INSTALL_NAME,
                "-fs", "HFS+", "-format", "UDZO", image, timeout=180)


def sign_image(app, image, work):
    build_image(app, image, work)
    sign(image, identifier=desktop.MAC_BUNDLE_ID + ".dmg", disk_image=True)
    identifier = notarize(image)
    desktop.run("/usr/bin/xcrun", "stapler", "staple", image)
    desktop.run("/usr/bin/xcrun", "stapler", "validate", image)
    return image_receipt(image, identifier)


@contextmanager
def mounted_image(image, work):
    mount = work / "Mounted"
    mount.mkdir()
    try:
        desktop.run("/usr/bin/hdiutil", "attach", "-readonly", "-nobrowse", "-noautoopen",
                    "-mountpoint", mount, image, timeout=180)
        require(os.path.ismount(mount) and os.statvfs(mount).f_flag & os.ST_RDONLY,
                "Expected a read-only disk image mount")
        yield mount
    finally:
        # Also clean up if attach mounted the volume but then timed out.
        if os.path.ismount(mount):
            try:
                desktop.run("/usr/bin/hdiutil", "detach", mount, timeout=30)
            except (subprocess.CalledProcessError, subprocess.TimeoutExpired):
                if os.path.ismount(mount):
                    desktop.run("/usr/bin/hdiutil", "detach", "-force", mount, timeout=30)
            require(not os.path.ismount(mount), "Disk image did not detach")


def verify_image(image, reference, work, arch, version, helpers, *, team=None):
    """Exercise the same mount and tree comparison on PRs, without signing secrets."""
    desktop.run("/usr/bin/hdiutil", "verify", image, timeout=180)
    if team is not None:
        desktop.verify_developer_id(image, team, disk_image=True)
        desktop.run("/usr/bin/xcrun", "stapler", "validate", image)
        desktop.run("/usr/sbin/spctl", "--assess", "--type", "open",
                    "--context", "context:primary-signature", image)
    with mounted_image(image, work) as mount:
        app, link = mount / desktop.MAC_APP, mount / "Applications"
        require({p.name for p in mount.iterdir() if not p.name.startswith(".")} == {app.name, link.name}
                and app.is_dir() and not app.is_symlink() and link.is_symlink()
                and os.readlink(link) == "/Applications", "Unexpected disk image layout")
        # The ZIP reference has already passed the source, version and helper
        # checks. Match every file, file mode and link, including BUILD.json.
        require(desktop.bundle_tree(app) == desktop.bundle_tree(reference),
                "Disk image differs from the verified Desktop ZIP")
        desktop.verify_macos_bundle(app, arch, version, helpers, team=team)
        if team is not None:
            desktop.run("/usr/bin/xcrun", "stapler", "validate", app)
            desktop.run("/usr/sbin/spctl", "--assess", "--type", "execute", app)


def prepare_inputs(target, sha, version, work, cli_dir, desktop_dir):
    """Run the same input checks on PRs and the protected signing runner."""
    cli_name, app_name = names(sha, version, target)
    original_cli = cli_dir / cli_name
    original_app = desktop_dir / app_name
    helpers = work / "helpers"
    hashes = desktop.get_helpers(original_cli.parent, work / "LICENSE", target, version, sha, helpers)
    from verify_release import verify_desktop
    verify_desktop(original_app.parent, sha, version, target, hashes)
    arch = desktop.TARGETS[target][0]
    submission = work / "Submit"
    app = unpack_app(original_app, submission)
    desktop.verify_macos_bundle(app, arch, version, hashes)
    build = app / PROVENANCE
    require(json.loads(build.read_bytes()) == provenance(sha, version, target, hashes["prolink"]),
            "Tested app provenance mismatch")
    helper = submission / "prolink"
    shutil.copy2(helpers / "prolink", helper)
    return original_cli, original_app, app, helper


def native_pairs(sha, version):
    return [(Path("incoming") / f"prolink-{cpu}-live-{sha}" / cli,
             Path("incoming") / f"prolink-desktop-{cpu}-{sha}" / app)
            for cpu in TARGETS for cli, app in [names(sha, version, cpu)]]


def join_release(sha, version, work, stage):
    """No signing identity, keychain, notary access or downloaded program execution."""
    pairs = native_pairs(sha, version)
    native = {}
    for (arch, cpu), (cli, desktop_zip) in zip(universal.ARCHES.items(), pairs, strict=True):
        folder = work / arch
        folder.mkdir()
        _, _, native[arch], _ = prepare_inputs(cpu, sha, version, folder, cli.parent, desktop_zip.parent)
    record, _ = universal.inspect_inputs(pairs, sha, version)
    stage.mkdir()
    app, helper = universal.join_app(native, stage / "Submit")
    desktop.check_macos_runtime(app)
    (stage / "BUILD.json").write_text(json.dumps(record, indent=2), encoding="utf-8")
    (stage / "input.json").write_text(json.dumps(
        {p.name: desktop.digest(p) for pair in pairs for p in pair}), encoding="ascii")
    print("Joined and verified both native launchers and CLI executables before signing")


def sign_release(target, sha, version, work, out):
    require(target == universal.TARGET, "Only the verified universal package may be signed")
    stage = Path("joined").resolve()
    app, helper = stage / "Submit" / desktop.MAC_APP, stage / "Submit" / "prolink"
    pairs = native_pairs(sha, version)
    inputs = json.loads((stage / "input.json").read_bytes())
    record = json.loads((stage / "BUILD.json").read_bytes())
    require(inputs == {p.name: desktop.digest(p) for pair in pairs for p in pair}
            and record["source_commit"] == sha and record["target"] == target,
            "Prepared build identity changed")
    for binary, path in (("launcher", app / universal.LAUNCHER), ("prolink", helper)):
        require(universal.slices(path.read_bytes()) ==
                {arch: record["tested_slices"][arch][binary] for arch in universal.ARCHES},
                "Prepared slices changed before signing")
    arch = "universal"
    cli_name, app_name = names(sha, version, target)
    sign(helper, identifier="com.github.fantuz.prolink")
    hashes = {"prolink": desktop.digest(helper)}
    shutil.copy2(helper, app / HELPER)
    (app / PROVENANCE).write_text(json.dumps(provenance(sha, version, target, hashes["prolink"]), indent=2) + "\n")
    # The native bundle contains only the signed CLI and the SwiftUI launcher.
    desktop.check_macos_runtime(app)
    sign(app)
    team = os.environ["APPLE_TEAM_ID"]
    desktop.verify_macos_bundle(app, arch, version, hashes, team=team)
    identifier = submit(app.parent, work)
    desktop.run("/usr/bin/xcrun", "stapler", "staple", app)
    desktop.run("/usr/bin/xcrun", "stapler", "validate", app)
    out.mkdir()
    signed_cli, signed_app = out / cli_name, out / app_name
    replace_cli(pairs[0][0], signed_cli, helper, record)
    desktop.run("/usr/bin/ditto", "-c", "-k", "--keepParent", app, signed_app)
    reopened = unpack_app(signed_app, work / "Check")
    desktop.run("/usr/bin/xcrun", "stapler", "validate", reopened)
    desktop.verify_macos_bundle(reopened, arch, version, hashes, team=team)
    evidence = {
        "source_commit": sha, "version": version, "target": target, "id": identifier,
        "status": "Accepted", "signing": "Developer ID Application", "stapled": desktop.MAC_APP,
        "cli_sha256": desktop.digest(signed_cli), "desktop_sha256": desktop.digest(signed_app),
        "helper_sha256": hashes["prolink"],
        "input_sha256": inputs,
        "slices": universal.verify_products(signed_cli, signed_app, None, sha, version),
    }
    if requires_dmg(version):
        evidence["dmg"] = sign_image(reopened, signed_app.with_suffix(".dmg"), work)
    (out / RECEIPT).write_text(json.dumps(evidence, indent=2) + "\n", encoding="ascii")
    verify_pair(out, sha, version, target, pairs)


def qualify(target, sha, version, work, folder):
    evidence = verify_pair(folder, sha, version, target)
    cli_name, app_name = names(sha, version, target)
    helper = work / "prolink"
    with zipfile.ZipFile(folder / cli_name) as package:
        helper.write_bytes(package.read("bin/prolink"))
    helper.chmod(0o755)
    team = desktop.verify_developer_id(helper)
    # Only this job, on a new Mac without the protected environment, runs code.
    package_cli.check_archive(folder / cli_name, work, [(helper, False)], wired=False)
    arch = "universal" if target == universal.TARGET else desktop.TARGETS[target][0]
    helpers = {"prolink": evidence["helper_sha256"]}
    app = desktop.qualify_macos_archive(folder / app_name, work, arch, version, helpers, team=team)
    if requires_dmg(version):
        verify_image((folder / app_name).with_suffix(".dmg"), app, work, arch, version, helpers, team=team)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("operation", choices=("preflight", "join", "sign", "qualify"))
    parser.add_argument("target", choices=(*TARGETS, universal.TARGET))
    parser.add_argument("sha")
    args = parser.parse_args()
    if args.operation == "preflight":
        require(args.target in TARGETS, "Expected native inputs")
        cpu = desktop.TARGETS[args.target][0]
    else:
        require(args.target == universal.TARGET, "Expected a universal Mac release")
        cpu = os.environ["EXPECTED_ARCH"] if args.operation == "qualify" else "x86_64"
    require(sys.platform == "darwin" and cpu in universal.ARCHES and platform.machine() == cpu,
            "Wrong native Mac runner")
    version = Path("VERSION").read_text(encoding="ascii").strip()
    require(re.fullmatch(r"\d+\.\d+\.\d+", version) and re.fullmatch("[0-9a-f]{40}", args.sha)
            and subprocess.check_output(["git", "rev-parse", "HEAD"], text=True).strip() == args.sha,
            "Unexpected release revision")
    with tempfile.TemporaryDirectory(prefix="prolink-apple-") as path:
        if args.operation == "join":
            join_release(args.sha, version, Path(path), Path("joined").resolve())
            return
        if args.operation == "preflight":
            work = Path(path)
            _, _, app, helper = prepare_inputs(args.target, args.sha, version, work, Path("dist"), Path("desktop-dist"))
            image = work / "preflight.dmg"
            build_image(app, image, work)
            verify_image(image, app, work, desktop.TARGETS[args.target][0], version,
                         {"prolink": desktop.digest(helper)})
            return
        operation = sign_release if args.operation == "sign" else qualify
        operation(args.target, args.sha, version, Path(path), Path("signed").resolve())


if __name__ == "__main__":
    main()
