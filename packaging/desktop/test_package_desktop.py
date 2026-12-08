# SPDX-License-Identifier: GPL-3.0-only
import json
from pathlib import Path
import struct
import tempfile
import unittest
import zipfile

from package_desktop import asset_name, digest, get_helpers, windows_machine, write_windows_includes


SHA = "a" * 40
VER = "0.5.2"
WIN = "aarch64-pc-windows-msvc"
LINUX = "x86_64-unknown-linux-gnu"
MAC = "aarch64-apple-darwin"


class PackageDesktopTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.base = Path(tmp.name)
        self.directory = self.base / "archives"
        self.directory.mkdir()
        self.target = WIN
        self.cli = self.directory / f"prolink-{self.target}-wired-{SHA[:12]}.zip"

    def fixture(self, *, source=SHA, extra=None):
        names = {"prolink.exe": f"prolink {VER}", "prolink-offline.exe": f"prolink-offline {VER}"}
        with zipfile.ZipFile(self.cli, "w") as archive:
            archive.writestr("BUILD.json", json.dumps({
                "source_commit": source, "target": self.target, "mode": "wired", "binaries": names,
            }))
            archive.writestr("source/VERSION", VER + "\n")
            archive.writestr("LICENSE", b"license")
            for name in names:
                archive.writestr("bin/" + name, name.encode())
            if extra:
                archive.writestr(extra, "unexpected")
        (self.directory / "SHA256SUMS").write_bytes(f"{digest(self.cli)}  {self.cli.name}\n".encode())
        return names

    def test_source_and_two_native_helper_hashes(self):
        names = self.fixture()
        output = self.base / "helpers"
        license_file = self.base / "LICENSE"
        result = get_helpers(self.directory, license_file, self.target, VER, SHA, output)
        self.assertEqual(result, {name: digest(output / name) for name in names})
        self.assertEqual(license_file.read_bytes(), b"license")

    def test_reject_wrong_checksum_source_and_extra_executable(self):
        self.fixture()
        sums = self.directory / "SHA256SUMS"
        sums.write_bytes(sums.read_bytes().replace(sums.read_bytes()[:64], b"0" * 64))
        for change in ["checksum", "source", "paths"]:
            with self.subTest(change):
                if change == "source":
                    self.fixture(source="b" * 40)
                elif change == "paths":
                    self.fixture(extra="bin/../extract-outside.exe")
                with self.assertRaisesRegex(ValueError, change):
                    get_helpers(self.directory, self.base / "LICENSE", self.target, VER, SHA, self.base / "helpers")

    def test_setup_uninstalls_exact_files_not_directory_trees(self):
        payload = self.base / "payload"
        runtime = payload / "_internal" / "nested space"
        runtime.mkdir(parents=True)
        (runtime / "bundled.txt").touch()
        (payload / "ProlinkDesktop.exe").touch()
        write_windows_includes(payload, self.base)
        install = (self.base / "install-files.nsh").read_text()
        uninstall = (self.base / "uninstall-files.nsh").read_text()
        self.assertIn(r'File "payload\_internal\nested space\bundled.txt"', install)
        self.assertIn(r'Delete "$INSTDIR\_internal\nested space\bundled.txt"', uninstall)
        self.assertLess(uninstall.index(r'RMDir "$INSTDIR\_internal\nested space"'),
                        uninstall.index('RMDir "$INSTDIR\\_internal"'))
        self.assertNotIn("/r", uninstall.lower())
        self.assertNotIn("*", uninstall)

    def test_reject_unsafe_setup_filename(self):
        payload = self.base / "payload"
        payload.mkdir()
        (payload / "a$R0").touch()
        with self.assertRaisesRegex(ValueError, "installer member"):
            write_windows_includes(payload, self.base)

    def test_native_payload_machine_signature(self):
        target = self.base / "sample.exe"
        image = bytearray(100)
        image[:2] = b"MZ"
        struct.pack_into("<I", image, 0x3C, 80)
        image[80:84] = b"PE\0\0"
        struct.pack_into("<H", image, 84, 0xAA64)
        target.write_bytes(image)
        self.assertEqual(windows_machine(target), 0xAA64)
        image[80:84] = b"BOG!"
        target.write_bytes(image)
        with self.assertRaisesRegex(ValueError, "PE signature"):
            windows_machine(target)

    def test_asset_names_are_platform_specific(self):
        self.assertEqual(asset_name(VER, WIN), f"Prolink-Desktop-{VER}-{WIN}-setup.exe")
        self.assertEqual(asset_name(VER, MAC), f"Prolink-Desktop-{VER}-{MAC}.zip")
        self.assertEqual(asset_name(VER, LINUX), f"Prolink-Desktop-{VER}-{LINUX}.tar.gz")


if __name__ == "__main__":
    unittest.main()
