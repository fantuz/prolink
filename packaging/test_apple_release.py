# SPDX-License-Identifier: GPL-3.0-only
"""Exercise the publication gate with synthetic packages, never a signing identity."""
from contextlib import nullcontext
import json
import os
from pathlib import Path
import re
import stat
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import uuid
import zipfile

import apple_release as apple
from desktop import package_desktop as desktop
import test_verify_release as fixtures
from verify_release import prepare, digest, verify_assets


def member(bundle, name, contents, mode=stat.S_IFREG | 0o755):
    info = zipfile.ZipInfo(desktop.MAC_APP + "/" + name)
    info.create_system = 3
    info.external_attr = mode << 16
    bundle.writestr(info, contents)


class SigningWorkflowTests(unittest.TestCase):
    def test_only_apple_silicon_uses_the_retry_image(self):
        workflows = Path(__file__).resolve().parents[1] / ".github" / "workflows"
        package = (workflows / "package-cli.yml").read_text(encoding="utf-8")
        worker = (workflows / "apple-release.yml").read_text(encoding="utf-8")
        # The matrix keeps its original first-attempt labels. No extra jobs.
        self.assertIn("os: macos-15, target: aarch64-apple-darwin", package)
        self.assertIn("os: macos-15-intel, target: x86_64-apple-darwin", package)
        retry = "github.run_attempt > 1 && 'macos-26'"
        self.assertIn(f"matrix.target == 'aarch64-apple-darwin' && {retry} || matrix.os", package)
        sign, qualify = worker.split("\n  qualify:\n")
        self.assertIn("runs-on: &mac_runner", sign)
        self.assertIn(
            f"inputs.target == 'x86_64-apple-darwin' && 'macos-15-intel' || {retry} || 'macos-15'", sign
        )
        self.assertIn("runs-on: *mac_runner", qualify)
        self.assertIn("    needs: sign\n", qualify)
        self.assertNotIn("secrets.", qualify)

    def test_both_callers_forward_only_the_required_environment_secrets(self):
        workflows = Path(__file__).resolve().parents[1] / ".github" / "workflows"
        caller = (workflows / "publish-cli.yml").read_text(encoding="utf-8")
        worker = (workflows / "apple-release.yml").read_text(encoding="utf-8")
        intel = caller.split("\n  intel:\n", 1)[1].split("\n  arm:\n", 1)[0]
        arm = caller.split("\n  arm:\n", 1)[1].split("\n  publish:\n", 1)[0]
        required = set(re.findall(r"^      (APPLE_\w+): \{required: true\}$", worker, re.M))
        consumed = set(re.findall(r"secrets\.(APPLE_\w+)", worker))
        self.assertEqual(len(consumed), 7)
        self.assertEqual(required, consumed)
        self.assertIn("    environment: apple-signing\n", worker)
        # Environment approval alone does not forward a reusable workflow's secrets.
        for name, job in (("intel", intel), ("arm", arm)):
            with self.subTest(job=name):
                self.assertIn("    uses: ./.github/workflows/apple-release.yml\n", job)
                self.assertIn("    secrets:\n", job)
                forwarded = re.findall(r"^      (\w+): \$\{\{ secrets\.(\w+) \}\}$", job, re.M)
                self.assertCountEqual(forwarded, [(key, key) for key in required])


class MacReleaseFixture(unittest.TestCase):
    tag = "v0.8.4"

    def setUp(self):
        self.matrix = fixtures.ReleaseTests()
        self.matrix.tag = self.tag
        self.addCleanup(self.matrix.doCleanups)
        self.matrix.setUp()
        self.matrix.desktop_artifacts()
        self.sha = self.matrix.sha
        self.signed = Path("signed")
        self.version = self.matrix.tag[1:]
        self.intel, self.arm = apple.TARGETS
        for target in apple.TARGETS:
            self.signed_pair(target)

    def signed_pair(self, target, *, helper_override=None):
        cli_name, app_name = apple.names(self.sha, self.version, target)
        original = self.matrix.incoming / f"prolink-{target}-live-{self.sha}" / cli_name
        original_app = self.matrix.incoming / f"prolink-desktop-{target}-{self.sha}" / app_name
        out = self.signed / target
        out.mkdir(parents=True, exist_ok=True)
        cli, app = out / cli_name, out / app_name
        helper = Path("prolink")
        helper.write_bytes(f"Signed CLI {target}".encode())
        apple.replace_cli(original, cli, helper)
        with zipfile.ZipFile(app, "w") as bundle:
            member(bundle, "Contents/MacOS/ProlinkDesktop", b"Launcher")
            member(bundle, apple.HELPER, helper_override or helper.read_bytes())
            if self.tag == "v0.8.4":
                member(bundle, "Contents/Frameworks/helpers", b"../Resources/helpers", stat.S_IFLNK | 0o755)
            member(bundle, apple.PROVENANCE, json.dumps(
                apple.provenance(self.sha, self.version, target, digest(helper))))
        evidence = {
            "source_commit": self.sha, "version": self.version, "target": target,
            "id": str(uuid.uuid4()), "status": "Accepted", "signing": "Developer ID Application",
            "stapled": desktop.MAC_APP, "cli_sha256": digest(cli), "desktop_sha256": digest(app),
            "helper_sha256": digest(helper),
            "input_sha256": {p.name: digest(p) for p in (original, original_app)},
        }
        if self.tag != "v0.8.4":
            image = app.with_suffix(".dmg")
            image.write_bytes(f"Stapled image {target}".encode())
            evidence["dmg"] = {"id": str(uuid.uuid4()), "status": "Accepted",
                               "stapled": image.name, "sha256": digest(image)}
        (out / apple.RECEIPT).write_text(json.dumps(evidence))

    def publish(self):
        prepare(self.sha, self.matrix.tag, self.matrix.incoming,
                self.matrix.outgoing, desktop=True, signed=self.signed)


class MacReleaseTests(MacReleaseFixture):
    def test_only_qualified_pairs_and_their_exact_aliases_are_published(self):
        self.publish()
        out = self.matrix.outgoing
        report = json.loads((out / "release-manifest.json").read_bytes())
        sums = {s[1]: s[0] for s in (line.split() for line in (out / "SHA256SUMS").read_text().splitlines())}
        self.assertEqual(len(sums), 25)
        for item in report["desktop_packages"]:
            target = item["target"]
            if target not in apple.TARGETS:
                self.assertNotIn("apple_notarization", item)
                continue
            receipt = item["apple_notarization"]
            self.assertEqual(receipt["status"], "Accepted")
            self.assertEqual(item["helpers"], {"prolink": receipt["helper_sha256"]})
            command = next(c for c in report["packages"] if c["target"] == target)
            for package, key in ((item, "desktop_sha256"), (command, "cli_sha256")):
                self.assertEqual(receipt[key], digest(self.signed / target / package["asset"]))
                for name in ("asset", "stable_asset"):
                    self.assertEqual(digest(out / package[name]), receipt[key])
                    self.assertEqual(sums[package[name]], receipt[key])

    def test_cannot_fall_back_to_unsigned_or_only_one_arch(self):
        with self.assertRaisesRegex(ValueError, "Both signed"):
            prepare(self.sha, self.matrix.tag, self.matrix.incoming, self.matrix.outgoing, desktop=True)
        (self.signed / self.arm).rename("missing")
        with self.assertRaisesRegex(ValueError, "exactly two"):
            self.publish()

    def test_rejects_same_submission_for_both_cpus(self):
        arm = self.signed / self.arm / apple.RECEIPT
        intel = self.signed / self.intel / apple.RECEIPT
        record = json.loads(arm.read_bytes())
        record["id"] = json.loads(intel.read_bytes())["id"]
        arm.write_text(json.dumps(record))
        with self.assertRaisesRegex(ValueError, "Duplicate Apple"):
            self.publish()

    def test_rejects_missing_ticket_wrong_commit_cpu_input_and_tampering(self):
        folder = self.signed / self.arm
        record = folder / apple.RECEIPT
        base = json.loads(record.read_bytes())
        for field, value in (("stapled", ""), ("signing", "adhoc"), ("status", "In Progress"),
                             ("target", self.intel), ("source_commit", "b" * 40), ("id", "invalid"),
                             ("cli_sha256", "0" * 64), ("desktop_sha256", "0" * 64)):
            with self.subTest(field=field):
                record.write_text(json.dumps({**base, field: value}))
                with self.assertRaises(ValueError):
                    apple.verify_pair(folder, self.sha, self.version, self.arm)
        record.write_text(json.dumps({**base, "input_sha256": {}}))
        with self.assertRaisesRegex(ValueError, "tested packages"):
            self.publish()

    def test_mismatched_embedded_cli_rejected_even_with_correct_archive_digest(self):
        (self.signed / self.intel).rename("superseded")
        self.signed_pair(self.intel, helper_override=b"Other helper")
        with self.assertRaisesRegex(ValueError, "helper mismatch"):
            self.publish()

    def test_rejects_source_changes_during_signing(self):
        first, second = Path("first.zip"), Path("second.zip")
        for path in (first, second):
            with zipfile.ZipFile(path, "w") as bundle:
                bundle.writestr("source/Cargo.lock", str(path))
        with self.assertRaisesRegex(ValueError, "source or build"):
            apple.check_sources(first, second)

    def test_inputs_must_match_the_original_run(self):
        path = self.signed / self.intel / apple.RECEIPT
        record = json.loads(path.read_bytes())
        key = next(iter(record["input_sha256"]))
        record["input_sha256"][key] = "e" * 64
        path.write_text(json.dumps(record))
        with self.assertRaisesRegex(ValueError, "tested packages"):
            self.publish()

    def test_signed_archive_qualification_needs_no_signing_environment(self):
        with patch.dict(os.environ, {}, clear=True), patch.object(desktop, "verify_developer_id",
                return_value="ABCDEFGHIJ"), patch.object(apple.package_cli, "check_archive") as check, \
                patch.object(desktop, "qualify_macos_archive") as finder:
            work = Path("qualified")
            work.mkdir()
            apple.qualify(self.arm, self.sha, self.version, work, self.signed / self.arm)
            check.assert_called_once()
            finder.assert_called_once()
            self.assertEqual(finder.call_args.kwargs["team"], "ABCDEFGHIJ")
            self.assertEqual(finder.call_args.args[4], {"prolink": digest(work / "prolink")})

    def test_symlink_escape_and_files_below_symlinks_are_rejected(self):
        target = self.arm
        archive = self.signed / target / apple.names(self.sha, self.version, target)[1]
        with zipfile.ZipFile(archive, "a") as bundle:
            member(bundle, "Contents/Frameworks/helpers/extra", b"extra")
        with self.assertRaisesRegex(ValueError, "below symlink"):
            apple.check_bundle_paths(archive)
        with zipfile.ZipFile(archive, "w") as bundle:
            member(bundle, "Contents/Resources/escape", "../../../out", stat.S_IFLNK | 0o777)
        with self.assertRaisesRegex(ValueError, "External app symlink"):
            apple.check_bundle_paths(archive)


class DiskImageTests(MacReleaseFixture):
    tag = "v0.8.5"  # Synthetic next release. Never change the ZIP-only v0.8.4 fixture.

    def test_native_qualification_cannot_skip_the_disk_image(self):
        folder = self.signed / self.arm
        work = Path("qualification")
        work.mkdir()
        with patch.dict(os.environ, {}, clear=True), \
                patch.object(desktop, "verify_developer_id", return_value="ABCDEFGHIJ"), \
                patch.object(apple.package_cli, "check_archive"), \
                patch.object(desktop, "qualify_macos_archive", return_value=work / desktop.MAC_APP), \
                patch.object(apple, "verify_image", side_effect=ValueError("bad image")) as verify:
            with self.assertRaisesRegex(ValueError, "bad image"):
                apple.qualify(self.arm, self.sha, self.version, work, folder)
            verify.assert_called_once_with(next(folder.glob("*.dmg")), work / desktop.MAC_APP, work,
                                           "arm64", self.version, {"prolink": digest(work / "prolink")},
                                           team="ABCDEFGHIJ")

    def test_mac_downloads_include_the_signed_zip_and_both_disk_image_names(self):
        self.publish()
        out = self.matrix.outgoing
        report = json.loads((out / "release-manifest.json").read_bytes())
        notes = (out / "NOTES.md").read_text(encoding="utf-8")
        sums = out / "SHA256SUMS"
        for package in report["desktop_packages"]:
            target = package["target"]
            self.assertIn(package["url"], notes)
            if target not in apple.TARGETS:
                self.assertNotIn("disk_image", package)
                continue
            image = package["disk_image"]
            self.assertEqual(image["asset"], f"Prolink-Desktop-{self.version}-{target}.dmg")
            self.assertEqual(image["stable_asset"], f"Prolink-Desktop-{target}.dmg")
            self.assertEqual(image["sha256"], package["apple_notarization"]["dmg"]["sha256"])
            self.assertEqual(image["size_bytes"], (out / image["asset"]).stat().st_size)
            self.assertIn(f'[macOS DMG]({image["url"]})', notes)
            for name in (image["asset"], image["stable_asset"]):
                self.assertEqual(digest(out / name), image["sha256"])
                self.assertIn(f'{image["sha256"]}  {name}', sums.read_text().splitlines())
        response = Path("release.json")
        assets = [{"name": p.name, "digest": "sha256:" + digest(p), "state": "uploaded"}
                  for p in out.iterdir() if p.name != "NOTES.md"]
        self.assertEqual(len(assets), 30)
        response.write_text(json.dumps({"assets": assets}))
        verify_assets(response, sums)
        next(a for a in assets if a["name"].endswith(".dmg"))["digest"] = "sha256:" + "0" * 64
        response.write_text(json.dumps({"assets": assets}))
        with self.assertRaisesRegex(ValueError, "digest mismatch"):
            verify_assets(response, sums)

    def test_missing_changed_or_unaccepted_disk_image_blocks_release(self):
        folder = self.signed / self.intel
        receipt = folder / apple.RECEIPT
        data = json.loads(receipt.read_bytes())
        ticket = data.pop("dmg")
        for bad in ({}, {"id": data["id"]}, {"id": "invalid"}, {"status": "In Progress"},
                    {"stapled": desktop.MAC_APP}, {"sha256": "0" * 64}):
            with self.subTest(bad=bad):
                record = {**data, "dmg": {**ticket, **bad}} if bad else data
                receipt.write_text(json.dumps(record))
                with self.assertRaises(ValueError):
                    apple.verify_pair(folder, self.sha, self.version, self.intel)
        receipt.write_text(json.dumps({**data, "dmg": ticket}))
        image = folder / ticket["stapled"]
        image.write_bytes(b"Modified")
        with self.assertRaisesRegex(ValueError, "receipt mismatch"):
            apple.verify_pair(folder, self.sha, self.version, self.intel)
        image.unlink()
        with self.assertRaisesRegex(ValueError, "Unexpected signed"):
            self.publish()

    def test_all_four_apple_submissions_are_distinct(self):
        arm = self.signed / self.arm / apple.RECEIPT
        intel = self.signed / self.intel / apple.RECEIPT
        record = json.loads(arm.read_bytes())
        record["dmg"]["id"] = json.loads(intel.read_bytes())["id"]
        arm.write_text(json.dumps(record))
        with self.assertRaisesRegex(ValueError, "Duplicate Apple"):
            self.publish()


class SigningTests(unittest.TestCase):
    def test_disk_image_itself_is_submitted_and_hash_covers_the_final_staple(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(apple, "build_image"), \
                patch.object(apple, "sign") as sign, patch.object(apple, "notarize") as submit, \
                patch.object(desktop, "run") as run:
            work = Path(directory)
            image = work / "release.dmg"
            image.write_bytes(b"unsigned")
            submit.return_value = str(uuid.uuid4())
            run.side_effect = lambda *cmd: image.write_bytes(b"stapled") if "staple" in cmd else None
            ticket = apple.sign_image(work / desktop.MAC_APP, image, work)
            sign.assert_called_once_with(image, identifier=desktop.MAC_BUNDLE_ID + ".dmg", disk_image=True)
            submit.assert_called_once_with(image)
            self.assertEqual(ticket["sha256"], digest(image))
            self.assertEqual([call.args[2] for call in run.call_args_list], ["staple", "validate"])

    def test_read_only_mount_detaches_on_failure_and_retries_busy_volumes(self):
        for readonly in (True, False):
            with self.subTest(readonly=readonly), tempfile.TemporaryDirectory() as directory, \
                    patch.object(apple.os.path, "ismount", side_effect=[True, True, True, False]), \
                    patch.object(apple.os, "statvfs", create=True) as statvfs, \
                    patch.object(apple.os, "ST_RDONLY", 1, create=True), patch.object(desktop, "run") as run:
                statvfs.return_value.f_flag = int(readonly)
                run.side_effect = [None, subprocess.CalledProcessError(1, "detach"), None]
                with self.assertRaisesRegex(ValueError, "bad app" if readonly else "read-only"):
                    with apple.mounted_image(Path("archive.dmg"), Path(directory)):
                        raise ValueError("bad app")
                attach, detach, retry = [call.args for call in run.call_args_list]
                self.assertIn("-readonly", attach)
                self.assertIn("-nobrowse", attach)
                self.assertEqual(detach[1:], ("detach", Path(directory) / "Mounted"))
                self.assertEqual(retry[1:], ("detach", "-force", Path(directory) / "Mounted"))

    def test_mounted_app_must_match_zip_and_pass_both_gatekeeper_checks(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            image, reference, mount = root / "release.dmg", root / "verified", root / "mount"
            app, shortcut = mount / desktop.MAC_APP, mount / "Applications"
            for path in (app, reference):
                (path / apple.PROVENANCE).parent.mkdir(parents=True)
                (path / apple.PROVENANCE).write_text("same source")
            shortcut.touch()
            with patch.object(apple, "mounted_image", side_effect=lambda *_: nullcontext(mount)), \
                    patch.object(desktop, "run") as run, patch.object(desktop, "verify_developer_id") as identity, \
                    patch.object(desktop, "verify_macos_bundle") as bundle, \
                    patch.object(Path, "is_symlink", autospec=True, side_effect=lambda p: p == shortcut), \
                    patch.object(os, "readlink", return_value="/Applications") as link:
                def inspect():
                    apple.verify_image(image, reference, root, "arm64", "0.8.5", {}, team="ABCDEFGHIJ")

                inspect()
                identity.assert_called_once_with(image, "ABCDEFGHIJ", disk_image=True)
                bundle.assert_called_once_with(app, "arm64", "0.8.5", {}, team="ABCDEFGHIJ")
                commands = [call.args for call in run.call_args_list]
                self.assertIn(("/usr/sbin/spctl", "--assess", "--type", "open", "--context",
                               "context:primary-signature", image), commands)
                self.assertIn(("/usr/sbin/spctl", "--assess", "--type", "execute", app), commands)
                for path in (image, app):
                    self.assertIn(("/usr/bin/xcrun", "stapler", "validate", path), commands)
                (app / apple.PROVENANCE).write_text("another source")
                with self.assertRaisesRegex(ValueError, "differs"):
                    inspect()
                link.return_value = "/tmp"
                with self.assertRaisesRegex(ValueError, "layout"):
                    inspect()

    def test_apple_must_report_acceptance_and_a_real_submission_id(self):
        with patch.dict(os.environ, {"APPLE_KEYCHAIN": "/private/test"}), \
                patch.object(desktop, "run"), patch("apple_release.subprocess.check_output") as run:
            identifier = str(uuid.uuid4())
            for status, token in (("Rejected", identifier), ("In Progress", identifier),
                                  ("Accepted", "invalid"), ("Accepted", str(uuid.UUID(int=0)))):
                run.return_value = json.dumps({"status": status, "id": token})
                with self.assertRaises(ValueError):
                    apple.submit(Path("stage"), Path("work"))
            run.return_value = json.dumps({"status": "Accepted", "id": identifier})
            self.assertEqual(apple.submit(Path("stage"), Path("work")), identifier)
            self.assertIn("--wait", run.call_args.args[0])

    def test_native_mac_app_rejects_an_embedded_runtime(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            desktop.check_macos_runtime(root)
            (root / "Contents/Frameworks/Python.framework").mkdir(parents=True)
            with self.assertRaisesRegex(ValueError, "bundled runtime"):
                desktop.check_macos_runtime(root)

    def test_apple_silicon_rejects_a_higher_or_unknown_minimum_os(self):
        system = b"Helper:\n\t/usr/lib/libSystem.B.dylib (x)\n"
        supported = ("11.0", "14.6.1", "15.0", "15.0.0")
        for version in (*supported, "15.0.1", "15.1", "26.0", "unknown", "", "14.0\n    minos 15.0"):
            commands = f"      cmd LC_BUILD_VERSION\n    minos {version}\n      sdk 26.0\n".encode()
            with self.subTest(version=version), patch.object(desktop, "run", side_effect=[system, commands]):
                if version in supported:
                    desktop.check_macos_dependencies("helper", "arm64")
                else:
                    with self.assertRaisesRegex(ValueError, "minimum macOS"):
                        desktop.check_macos_dependencies("helper", "arm64")

    def test_mac_binaries_accept_system_libraries_and_reject_external_paths(self):
        system = b"Launcher:\n\t/System/Library/Frameworks/SwiftUI.framework/Versions/A/SwiftUI (x)\n"
        system += b"\t@rpath/libswiftCore.dylib (x)\n\t/usr/lib/libSystem.B.dylib (x)\n"
        paths = b"  path /usr/lib/swift (offset 12)\n"
        with patch.object(desktop, "run", side_effect=[system, paths]):
            desktop.check_macos_dependencies("launcher", "x86_64")
        for library in [b"/opt/homebrew/lib/brew.dylib", b"/usr/local/lib/tk.dylib",
                        b"@rpath/libpython.dylib", b"/usr/lib/../local/lib/libfoo.dylib"]:
            with self.subTest(library=library), patch.object(desktop, "run", return_value=system + library):
                with self.assertRaisesRegex(ValueError, "Unexpected Mac library"):
                    desktop.check_macos_dependencies("helper", "x86_64")
        with patch.object(desktop, "run", side_effect=[system, paths + b"  path /usr/local/lib (offset 12)\n"]):
            with self.assertRaisesRegex(ValueError, "search path"):
                desktop.check_macos_dependencies("launcher", "x86_64")

    def test_signature_requires_team_runtime_and_secure_timestamp(self):
        signer = "ABCDEFGHIJ"
        flags = ["Authority=Developer ID Application: Example", "TeamIdentifier=" + signer,
                 "Timestamp=1 Jan 2026", "flags=0x10000(runtime)"]
        with patch.object(desktop, "run"), patch.object(desktop.subprocess, "run") as display:
            for omitted in flags:
                display.return_value.stderr = ("\n" + "\n".join(f for f in flags if f != omitted) + "\n").encode()
                with self.assertRaises(ValueError):
                    desktop.verify_developer_id(Path("app"), signer)
            display.return_value.stderr = ("\n" + "\n".join(flags) + "\n").encode()
            self.assertEqual(desktop.verify_developer_id(Path("app"), signer), signer)
            with self.assertRaises(ValueError):
                desktop.verify_developer_id(Path("app"), "BADTEAM123")
            # Disk images carry a Developer ID signature, but cannot run code.
            with self.assertRaises(ValueError):
                desktop.verify_developer_id(Path("app.dmg"), signer, disk_image=True)
            flags[-1] = "Identifier=" + desktop.MAC_BUNDLE_ID + ".dmg"
            display.return_value.stderr = ("\n" + "\n".join(flags) + "\n").encode()
            self.assertEqual(desktop.verify_developer_id(Path("app.dmg"), signer, disk_image=True), signer)
            with self.assertRaises(ValueError):
                desktop.verify_developer_id(Path("app"), signer)


if __name__ == "__main__":
    unittest.main()
