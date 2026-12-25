# SPDX-License-Identifier: GPL-3.0-only
"""Exercise the publication gate with synthetic packages, never a signing identity."""
import json
import os
from pathlib import Path
import re
import stat
import tempfile
import unittest
from unittest.mock import patch
import uuid
import zipfile

import apple_release as apple
from desktop import package_desktop as desktop
import test_verify_release as fixtures
from verify_release import prepare, digest


def member(bundle, name, contents, mode=stat.S_IFREG | 0o755):
    info = zipfile.ZipInfo(desktop.MAC_APP + "/" + name)
    info.create_system = 3
    info.external_attr = mode << 16
    bundle.writestr(info, contents)


class SigningWorkflowTests(unittest.TestCase):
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


class MacReleaseTests(unittest.TestCase):
    def setUp(self):
        self.matrix = fixtures.ReleaseTests()
        self.matrix.tag = "v0.8.4"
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
        (out / apple.RECEIPT).write_text(json.dumps(evidence))

    def publish(self):
        prepare(self.sha, self.matrix.tag, self.matrix.incoming,
                self.matrix.outgoing, desktop=True, signed=self.signed)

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


class SigningTests(unittest.TestCase):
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

    def test_nested_native_code_precedes_its_framework(self):
        with tempfile.TemporaryDirectory() as directory, patch.object(apple, "sign") as sign:
            root = Path(directory)
            framework = root / "Contents/Frameworks/Python.framework"
            lib = framework / "Versions/3.14/Python"
            lib.parent.mkdir(parents=True)
            lib.write_bytes(b"\xcf\xfa\xed\xfe")
            (lib.parent / "data").write_bytes(b"data")
            apple.sign_runtime(root)
            self.assertEqual([call.args[0] for call in sign.call_args_list], [lib, framework])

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


if __name__ == "__main__":
    unittest.main()
