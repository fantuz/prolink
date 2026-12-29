# SPDX-License-Identifier: GPL-3.0-only
"""No signing credentials, Apple submissions, network or physical decks."""
import json
from pathlib import Path
import plistlib
import struct
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch
import uuid
import zipfile

import apple_release as apple
import homebrew_formula
import macos_universal as mac
from test_apple_release import member
import test_verify_release as fixtures
from verify_release import digest, prepare, verify_assets


def thin(arch, payload=b""):
    cpu = next(c for c, name in mac.CPUS.items() if name == arch)
    return struct.pack("<8I", 0xFEEDFACF, cpu, 0, 2, 0, 0, 0, 0) + payload


def joined(payload=b""):
    data = bytearray(struct.pack(">II", 0xCAFEBABE, 2))
    offset = 48
    for cpu, arch in mac.CPUS.items():
        size = len(thin(arch, payload))
        data.extend(struct.pack(">IIIII", cpu, 0, offset, size, 0))
        offset += size
    return bytes(data) + b"".join(thin(arch, payload) for arch in mac.ARCHES)


class ArchitectureTests(unittest.TestCase):
    def test_fat_mach_o_requires_two_valid_native_executables(self):
        good = joined()
        self.assertEqual(mac.slices(good), {a: mac.hash_bytes(thin(a)) for a in mac.ARCHES})
        for bad in (b"", good[:10], good[:-1], thin("x86_64")):
            with self.assertRaises(ValueError):
                mac.slices(bad)
        for start, value in [(4, 1), (8, 0), (12, 1), (16, 0), (24, 45), (28, 0x01000007), (36, 48)]:
            bad = bytearray(good)
            struct.pack_into(">I", bad, start, value)
            with self.subTest(offset=start), self.assertRaises(ValueError):
                mac.slices(bad)
        with self.assertRaises(ValueError):
            mac.slices(good[:48] + thin("arm64") + thin("x86_64"))

    def test_lipo_may_not_replace_either_tested_executable(self):
        with tempfile.TemporaryDirectory() as folder:
            dest = Path(folder) / "joined"
            paths = {arch: Path(folder) / arch for arch in mac.ARCHES}
            for arch, path in paths.items():
                path.write_bytes(thin(arch))
            with patch.object(subprocess, "run"):
                dest.write_bytes(joined(b"changed"))
                with self.assertRaisesRegex(ValueError, "differs"):
                    mac.join(paths, dest)
                dest.write_bytes(joined())
                mac.join(paths, dest)

    @unittest.skipUnless(sys.platform == "darwin", "requires Xcode and lipo")
    def test_real_mach_o_join_and_signature_without_an_identity(self):
        with tempfile.TemporaryDirectory() as folder:
            paths = {arch: Path(folder) / arch for arch in mac.ARCHES}
            for arch, path in paths.items():
                subprocess.run(["/usr/bin/xcrun", "clang", "-target", arch + "-apple-macosx15.0",
                                "-x", "c", "-", "-o", path], check=True, timeout=80,
                               input=b"int main(void) { return 0; }\n")
            dest = Path(folder) / "joined"
            mac.join(paths, dest)
            subprocess.run(["/usr/bin/codesign", "--force", "--sign", "-", dest], check=True, timeout=30)
            subprocess.run(["/usr/bin/codesign", "--verify", "--all-architectures", "--strict", dest],
                           check=True, timeout=30)
            self.assertEqual(set(mac.slices(dest.read_bytes())), set(mac.ARCHES))


class UniversalReleaseTests(unittest.TestCase):
    def write_app(self, path, target, launcher, helper, resource=b"0.8.5\n"):
        with zipfile.ZipFile(path, "w") as z:
            member(z, mac.LAUNCHER, launcher)
            member(z, mac.HELPER, helper)
            member(z, mac.BUILD, json.dumps(apple.provenance(self.sha, self.version, target, mac.hash_bytes(helper))))
            member(z, "Contents/Resources/VERSION", resource)
            member(z, mac.PLIST, plistlib.dumps({"CFBundleVersion": self.version}))

    def setUp(self):
        matrix = self.matrix = fixtures.ReleaseTests()
        self.addCleanup(matrix.doCleanups)
        matrix.tag = "v0.8.5"
        matrix.setUp()
        matrix.desktop_artifacts()
        self.sha, self.version = matrix.sha, matrix.tag[1:]
        self.pairs = apple.native_pairs(self.sha, self.version)
        for (arch, target), (cli, app) in zip(mac.ARCHES.items(), self.pairs, strict=True):
            helper = Path(arch)
            helper.write_bytes(thin(arch))
            new = cli.with_suffix(".new")
            apple.replace_cli(cli, new, helper)
            new.replace(cli)
            self.write_app(app, target, thin(arch, b"app"), helper.read_bytes())
            for f in (app, cli):
                (f.parent / "SHA256SUMS").write_bytes(f"{digest(f)}  {f.name}\n".encode())
            meta = app.parent / "DESKTOP-BUILD.json"
            data = json.loads(meta.read_bytes())
            data.update(sha256=digest(app), size_bytes=app.stat().st_size, helpers={"prolink": digest(helper)},
                        macos_normal_launch_idle_quit_verified=True)
            meta.write_text(json.dumps(data))
        self.record, _ = mac.inspect_inputs(self.pairs, self.sha, self.version)
        self.signed = Path("signed") / mac.TARGET
        self.signed.mkdir(parents=True)
        cli, app = (self.signed / n for n in apple.names(self.sha, self.version, mac.TARGET))
        self.cli, self.app = cli, app
        helper = Path("universal-helper")
        helper.write_bytes(joined(b"signed"))
        apple.replace_cli(self.pairs[0][0], cli, helper, self.record)
        self.write_app(app, mac.TARGET, joined(b"app-signed"), helper.read_bytes())
        image = app.with_suffix(".dmg")
        image.write_bytes(b"mounted and checked in real CI")
        self.receipt = {
            "source_commit": self.sha, "version": self.version, "target": mac.TARGET,
            "id": str(uuid.uuid4()), "status": "Accepted", "signing": "Developer ID Application",
            "stapled": apple.desktop.MAC_APP, "cli_sha256": digest(cli), "desktop_sha256": digest(app),
            "helper_sha256": digest(helper), "input_sha256": {p.name: digest(p) for pair in self.pairs for p in pair},
            "slices": mac.verify_products(cli, app, None, self.sha, self.version),
            "dmg": apple.image_receipt(image, str(uuid.uuid4())),
        }

    def publish(self):
        (self.signed / apple.RECEIPT).write_text(json.dumps(self.receipt))
        prepare(self.sha, self.matrix.tag, self.matrix.incoming, self.matrix.outgoing,
                desktop=True, signed=self.signed.parent)

    def test_mac_downloads_include_the_signed_zip_and_both_disk_image_names(self):
        self.publish()
        out = self.matrix.outgoing
        report = json.loads((out / "release-manifest.json").read_bytes())
        notes = (out / "NOTES.md").read_text(encoding="utf-8")
        sums = out / "SHA256SUMS"
        for package in report["desktop_packages"]:
            target = package["target"]
            self.assertIn(package["url"], notes)
            if target != mac.TARGET:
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

    def test_single_row_two_tickets_and_legacy_downloads(self):
        self.publish()
        out = self.matrix.outgoing
        manifest = json.loads((out / "release-manifest.json").read_bytes())
        self.assertEqual(len(manifest["packages"]), 5)
        app, = [p for p in manifest["desktop_packages"] if "darwin" in p["target"]]
        cli, = [p for p in manifest["packages"] if "darwin" in p["target"]]
        self.assertEqual(app["target"], mac.TARGET)
        self.assertEqual(app["apple_notarization"], self.receipt)
        notes = (out / "NOTES.md").read_text(encoding="utf-8")
        self.assertEqual(notes.count("| macOS Intel + Apple Silicon |"), 1)
        for p in [app, cli, app["disk_image"]]:
            self.assertIn(p["url"], notes)
            self.assertEqual(len(p["legacy_assets"]), 2)
            for name in [p["asset"], p["stable_asset"], *p["legacy_assets"]]:
                self.assertEqual(digest(out / name), p["sha256"])
        _, formulas = homebrew_formula.load(out / "release-manifest.json", out / "SHA256SUMS")
        self.assertEqual(formulas[apple.TARGETS[0]], formulas[apple.TARGETS[1]])
        for line in (out / "SHA256SUMS").read_text().splitlines():
            sha, name = line.split("  ")
            self.assertEqual(digest(out / name), sha)

    def test_missing_native_quit_test_blocks_publication(self):
        meta = self.pairs[0][1].parent / "DESKTOP-BUILD.json"
        data = json.loads(meta.read_bytes())
        data.pop("macos_normal_launch_idle_quit_verified")
        meta.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError, "normal Mac launch"):
            self.publish()

    def test_missing_or_duplicate_ticket_blocks_publication(self):
        self.receipt["dmg"]["id"] = self.receipt["id"]
        with self.assertRaisesRegex(ValueError, "separate"):
            self.publish()

    def test_foreign_build_or_resource_is_rejected(self):
        with self.assertRaisesRegex(ValueError, "revision"):
            mac.inspect_inputs(self.pairs, "b" * 40, self.version)
        self.write_app(self.pairs[1][1], apple.TARGETS[1], thin("arm64"), thin("arm64"), b"other")
        with self.assertRaisesRegex(ValueError, "resources"):
            mac.inspect_inputs(self.pairs, self.sha, self.version)

    def test_source_equivalence_and_signed_slice_evidence(self):
        self.receipt["slices"]["signed"]["launcher"]["arm64"] = "f" * 64
        with self.assertRaisesRegex(ValueError, "receipt mismatch"):
            self.publish()
        with zipfile.ZipFile(self.cli, "a") as changed:
            changed.writestr("source/extra", "foreign")
        with self.assertRaisesRegex(ValueError, "sources"):
            mac.verify_products(self.cli, self.app, self.pairs, self.sha, self.version)

    def test_universal_release_rejects_native_output_fallback(self):
        self.signed.rename(self.signed.parent / apple.TARGETS[0])
        with self.assertRaisesRegex(ValueError, "single universal"):
            prepare(self.sha, self.matrix.tag, self.matrix.incoming, self.matrix.outgoing,
                    desktop=True, signed=self.signed.parent)


if __name__ == "__main__":
    unittest.main()
