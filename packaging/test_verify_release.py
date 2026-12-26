# SPDX-License-Identifier: GPL-3.0-only
import hashlib
import json
import os
from pathlib import Path
import tempfile
import unittest
import zipfile

from package_cli import SOURCE_PATHS
from verify_release import MATRIX, desktop_filename, digest, prepare, verify_assets


class TestingGuideTests(unittest.TestCase):
    root = Path(__file__).resolve().parents[1]

    def test_testing_guide_is_in_the_source_bundle(self):
        self.assertIn("docs/TESTING.md", SOURCE_PATHS)
        self.assertTrue((self.root / "docs/TESTING.md").is_file())

    def test_testing_links_work_on_the_release_page(self):
        # The publisher copies the notes verbatim to a page outside the source tree.
        headings = (self.root / "docs/TESTING.md").read_text(encoding="utf-8").splitlines()
        for tag in ("v0.8.1", "v0.8.2", "v0.8.3", "v0.8.4", "v0.8.5"):
            notes = (self.root / f"releases/{tag}.md").read_text(encoding="utf-8")
            guide = f"https://github.com/fantuz/prolink/blob/{tag}/docs/TESTING.md"
            if tag == "v0.8.3":
                self.assertIn("### Beatgrid timing and server uptime", headings)
                self.assertIn(f"]({guide}#beatgrid-timing-and-server-uptime)", notes)
            for family in ("cdj", "xdj"):
                with self.subTest(tag=tag, family=family):
                    self.assertIn(f"## {family.upper()} family checks without a deck", headings)
                    self.assertIn(f"]({guide}#{family}-family-checks-without-a-deck)", notes)


class ReleaseTests(unittest.TestCase):
    sha = "a" * 40
    tag = "v0.5.0"

    def setUp(self):
        staging = tempfile.TemporaryDirectory()
        self.addCleanup(staging.cleanup)
        saved = Path.cwd()
        self.addCleanup(os.chdir, saved)
        os.chdir(staging.name)
        Path("releases").mkdir()
        Path("releases", self.tag + ".md").write_text("Curated notes.\n")
        self.incoming, self.outgoing = Path("incoming"), Path("outgoing")
        version = self.tag[1:]
        for _, target, mode in MATRIX:
            folder = self.incoming / f"prolink-{target}-{mode}-{self.sha}"
            folder.mkdir(parents=True)
            archive = folder / f"prolink-{target}-{mode}-{self.sha[:12]}.zip"
            binary = "prolink.exe" if mode == "wired" else "prolink"
            binaries = {binary: f"prolink {version}"}
            if mode == "wired":
                binaries["prolink-offline.exe"] = f"prolink-offline {version}"
            with zipfile.ZipFile(archive, "w") as package:
                for entry in (*[f"bin/{name}" for name in binaries], "LICENSE", "source/Cargo.lock", "source/vendor/a/LICENSE"):
                    package.writestr(entry, "fixture")
                package.writestr("source/VERSION", version + "\n")
                package.writestr(f"source/releases/{self.tag}.md", "Curated notes.\r\n")
                package.writestr("BUILD.json", json.dumps({
                    "source_commit": self.sha, "target": target, "mode": mode,
                    "version": binaries[binary], "binaries": binaries,
                }))
            (folder / "SHA256SUMS").write_bytes(f"{digest(archive)}  {archive.name}\n".encode("ascii"))

    def desktop_artifacts(self):
        for _, target, mode in MATRIX:
            folder = self.incoming / f"prolink-desktop-{target}-{self.sha}"
            folder.mkdir()
            filename = desktop_filename(self.tag[1:], target)
            app = folder / filename
            app.write_bytes(b"tested desktop payload")
            build = {
                "schema_version": 1, "source_commit": self.sha, "version": self.tag[1:],
                "target": target, "asset": filename, "sha256": digest(app), "size_bytes": app.stat().st_size,
                "helpers": {name: hashlib.sha256(b"fixture").hexdigest() for name in
                            (("prolink.exe", "prolink-offline.exe") if mode == "wired" else ("prolink",))},
                "native_smoke_verified": True,
            }
            if mode == "wired":
                build["windows_install_upgrade_uninstall_verified"] = True
            if "darwin" in target:
                build["macos_finder_launch_verified"] = True
            (folder / "DESKTOP-BUILD.json").write_text(json.dumps(build))
            (folder / "SHA256SUMS").write_bytes(f"{digest(app)}  {filename}\n".encode("ascii"))

    def test_desktop_checksums_and_downloads_preserve_cli_contract(self):
        self.desktop_artifacts()
        prepare(self.sha, self.tag, self.incoming, self.outgoing, desktop=True)
        data = json.loads((self.outgoing / "release-manifest.json").read_bytes())
        self.assertEqual(len(MATRIX), len(data["packages"]))
        self.assertEqual(len(MATRIX), len(data["desktop_packages"]))
        notes = (self.outgoing / "NOTES.md").read_text()
        self.assertIn("Portable CLI | Desktop app", notes)
        sums = self.outgoing / "SHA256SUMS"
        # Versioned + stable name for each CLI and Desktop package, plus the manifest.
        self.assertEqual(4 * len(MATRIX) + 1, len(sums.read_text().splitlines()))
        for package in data["desktop_packages"]:
            self.assertIn(package["url"], notes)
            self.assertIn(f"{package['sha256']}  {package['asset']}", sums.read_text())
            self.assertIn(f"{package['sha256']}  {package['stable_asset']}", sums.read_text())
            self.assertEqual(digest(self.outgoing / package["stable_asset"]), package["sha256"])
            self.assertNotIn("0.5.0", package["stable_asset"])
        response = Path("release.json")
        response.write_text(json.dumps({"assets": [
            {"name": file.name, "digest": f"sha256:{digest(file)}", "state": "uploaded"}
            for file in self.outgoing.iterdir() if file.name != "NOTES.md"
        ]}))
        verify_assets(response, sums)

    def test_desktop_requires_full_matrix(self):
        with self.assertRaisesRegex(ValueError, "Unexpected artifact set"):
            prepare(self.sha, self.tag, self.incoming, self.outgoing, desktop=True)

    def test_desktop_rejects_stale_source_and_wrong_helper(self):
        self.desktop_artifacts()
        record = next(self.incoming.glob("prolink-desktop-*linux*/DESKTOP-BUILD.json"))
        original = json.loads(record.read_bytes())
        for key, value, message in (("source_commit", "b" * 40, "build identity"),
                                    ("helpers", {"prolink": "a" * 64}, "same CLI"),
                                    ("native_smoke_verified", False, "smoke evidence")):
            with self.subTest(key=key):
                record.write_text(json.dumps({**original, key: value}))
                target = Path("out-" + key)
                with self.assertRaisesRegex(ValueError, message):
                    prepare(self.sha, self.tag, self.incoming, target, desktop=True)

    def test_desktop_rejects_missing_windows_lifecycle_evidence(self):
        self.desktop_artifacts()
        record = next(self.incoming.glob("prolink-desktop-*windows*/DESKTOP-BUILD.json"))
        evidence = json.loads(record.read_bytes())
        evidence.pop("windows_install_upgrade_uninstall_verified")
        record.write_text(json.dumps(evidence))
        with self.assertRaisesRegex(ValueError, "installer lifecycle"):
            prepare(self.sha, self.tag, self.incoming, self.outgoing, desktop=True)

    def test_desktop_rejects_missing_mac_finder_evidence(self):
        self.desktop_artifacts()
        record = next(self.incoming.glob("prolink-desktop-*darwin*/DESKTOP-BUILD.json"))
        data = json.loads(record.read_bytes())
        data.pop("macos_finder_launch_verified")
        record.write_text(json.dumps(data))
        with self.assertRaisesRegex(ValueError, "Finder launch"):
            prepare(self.sha, self.tag, self.incoming, self.outgoing, desktop=True)

    def test_exact_set_and_uploaded_digests(self):
        prepare(self.sha, self.tag, self.incoming, self.outgoing)
        sums = self.outgoing / "SHA256SUMS"
        manifest = self.outgoing / "release-manifest.json"
        self.assertEqual(2 * len(MATRIX) + 1, len(sums.read_text().splitlines()))
        notes = (self.outgoing / "NOTES.md").read_text()
        self.assertIn("Windows Arm64", notes)
        self.assertIn(f"/{self.tag}/{manifest.name}", notes)
        data = json.loads(manifest.read_text())
        self.assertEqual((1, self.tag, "0.5.0", self.sha),
                         (data["schema_version"], data["tag"], data["version"], data["source_commit"]))
        self.assertEqual({target for _, target, _ in MATRIX},
                         {package["target"] for package in data["packages"]})
        self.assertEqual(len(MATRIX), len(data["packages"]))
        for package in data["packages"]:
            asset = self.outgoing / package["asset"]
            self.assertEqual((digest(asset), asset.stat().st_size),
                             (package["sha256"], package["size_bytes"]))
            self.assertIn(package["url"], notes)
            self.assertEqual(package["mode"] == "wired", "prolink-offline.exe" in package["binaries"])
            self.assertEqual(package["stable_asset"], f"prolink-{package['target']}.zip")
            self.assertEqual(digest(self.outgoing / package["stable_asset"]), package["sha256"])
            self.assertIn(f"{package['sha256']}  {package['stable_asset']}", sums.read_text())
        self.assertIn(f"{digest(manifest)}  {manifest.name}", sums.read_text())
        assets = [
            {"name": file.name, "digest": f"sha256:{digest(file)}", "state": "uploaded"}
            for file in [*self.outgoing.glob("*.zip"), manifest, sums]
        ]
        result = Path("release.json")
        result.write_text(json.dumps({"assets": assets}))
        verify_assets(result, sums)
        assets[0]["state"] = "new"
        result.write_text(json.dumps({"assets": assets}))
        with self.assertRaisesRegex(ValueError, "digest mismatch"):
            verify_assets(result, sums)

    def test_refuses_non_release_tags(self):
        for tag in ("v0.5.0-rc.1", "v0.5.0-fantuz.1", "v0.05.0", "0.5.0", "v0.5"):
            with self.subTest(tag=tag), self.assertRaisesRegex(ValueError, "Invalid tag"):
                prepare(self.sha, tag, self.incoming, self.outgoing)

    def test_refuses_incomplete_matrix(self):
        next(self.incoming.glob("*/SHA256SUMS")).unlink()
        with self.assertRaisesRegex(ValueError, "Unexpected package files"):
            prepare(self.sha, self.tag, self.incoming, self.outgoing)

    def test_refuses_wrong_digest(self):
        next(self.incoming.glob("*/*.zip")).write_bytes(b"different archive")
        with self.assertRaisesRegex(ValueError, "Checksum mismatch"):
            prepare(self.sha, self.tag, self.incoming, self.outgoing)

    def test_refuses_windows_bundle_without_offline_companion(self):
        archive = next(self.incoming.glob("*windows-msvc-wired-*/*.zip"))
        with zipfile.ZipFile(archive) as package:
            contents = {name: package.read(name) for name in package.namelist()
                        if name != "bin/prolink-offline.exe"}
        with zipfile.ZipFile(archive, "w") as package:
            for name, data in contents.items():
                package.writestr(name, data)
        archive.with_name("SHA256SUMS").write_bytes(
            f"{digest(archive)}  {archive.name}\n".encode("ascii"))
        with self.assertRaisesRegex(ValueError, "Missing or duplicate ZIP members"):
            prepare(self.sha, self.tag, self.incoming, self.outgoing)

    def rewrite_bundle_entry(self, name, value):
        archive = next(self.incoming.glob("*/*.zip"))
        with zipfile.ZipFile(archive) as package:
            contents = {entry: package.read(entry) for entry in package.namelist()}
        contents[name] = value
        with zipfile.ZipFile(archive, "w") as package:
            for entry, data in contents.items():
                package.writestr(entry, data)
        archive.with_name("SHA256SUMS").write_bytes(
            f"{digest(archive)}  {archive.name}\n".encode("ascii"))

    def test_refuses_inconsistent_bundled_version_with_valid_digest(self):
        self.rewrite_bundle_entry("source/VERSION", "0.5.1\n")
        with self.assertRaisesRegex(ValueError, "Unexpected bundled VERSION"):
            prepare(self.sha, self.tag, self.incoming, self.outgoing)

    def test_refuses_inconsistent_bundled_notes_with_valid_digest(self):
        self.rewrite_bundle_entry(f"source/releases/{self.tag}.md", "Older notes.\n")
        with self.assertRaisesRegex(ValueError, "Unexpected bundled release notes"):
            prepare(self.sha, self.tag, self.incoming, self.outgoing)

    def test_refuses_empty_curated_notes(self):
        Path("releases", f"{self.tag}.md").write_text(" \n")
        with self.assertRaisesRegex(ValueError, "Missing curated release notes"):
            prepare(self.sha, self.tag, self.incoming, self.outgoing)

    def test_refuses_wrong_build_commit_with_valid_digest(self):
        archive = next(self.incoming.glob("*/*.zip"))
        with zipfile.ZipFile(archive) as package:
            contents = {name: package.read(name) for name in package.namelist()}
        build = json.loads(contents["BUILD.json"])
        build["source_commit"] = "b" * 40
        contents["BUILD.json"] = json.dumps(build)
        with zipfile.ZipFile(archive, "w") as package:
            for name, data in contents.items():
                package.writestr(name, data)
        archive.with_name("SHA256SUMS").write_bytes(f"{digest(archive)}  {archive.name}\n".encode("ascii"))
        with self.assertRaisesRegex(ValueError, "Unexpected build identity"):
            prepare(self.sha, self.tag, self.incoming, self.outgoing)


if __name__ == "__main__":
    unittest.main()
