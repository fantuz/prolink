# SPDX-License-Identifier: GPL-3.0-only
import json
import plistlib
from pathlib import Path
import struct
import subprocess
import tempfile
import unittest
from unittest.mock import patch
import zipfile

from package_desktop import (
    MAC_APP, MAC_SMOKE_RESULT, asset_name, build_macos_bundle, bundle_tree, digest, finder_smoke, get_helpers,
    normal_launch, windows_machine, windows_setup_step, write_windows_includes,
)


SHA = "a" * 40
VER = "0.5.2"
WIN = "aarch64-pc-windows-msvc"
LINUX = "x86_64-unknown-linux-gnu"
MAC = "aarch64-apple-darwin"


class PackageDesktopTest(unittest.TestCase):
    def test_normal_open_uses_an_independent_observer_and_propagates_failure(self):
        stage = Path("Relocated Folder")
        app = stage / MAC_APP
        with patch("package_desktop.run", side_effect=[None, subprocess.TimeoutExpired("open", 55)]) as run:
            with self.assertRaises(subprocess.TimeoutExpired):
                normal_launch(app, stage)
        compiler, probe = run.call_args_list
        self.assertIn("swiftc", compiler.args)
        self.assertEqual(probe.args, (stage / "ProlinkLaunchCheck", app))
        self.assertEqual(probe.kwargs["timeout"], 55)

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

    def test_swiftui_build_uses_native_target_and_unchanged_cli_bytes(self):
        metadata = self.base / "metadata"
        metadata.mkdir()
        (metadata / "VERSION").write_bytes(b"0.8.5\n")
        helpers = self.base / "helpers"
        helpers.mkdir()
        (helpers / "prolink").write_bytes(b"rust")
        for arch in ("x86_64", "arm64"):
            app = self.base / arch / MAC_APP
            with self.subTest(arch=arch), patch("package_desktop.run") as run:
                build_macos_bundle(app, arch, "0.8.5", helpers, metadata)
                compile_command, sign = run.call_args_list
                self.assertIn(f"{arch}-apple-macosx15.0", compile_command.args)
                swift = {x.name for x in compile_command.args if isinstance(x, Path) and x.suffix == ".swift"}
                self.assertTrue({"Views.swift", "Entry.swift", "Helper.swift"}.issubset(swift))
                self.assertNotIn("Checks.swift", swift)
                self.assertEqual(sign.args[-1], app)
                contents = app / "Contents"
                info = plistlib.loads((contents / "Info.plist").read_bytes())
                self.assertEqual(info["CFBundleShortVersionString"], "0.8.5")
                self.assertEqual(info["LSMinimumSystemVersion"], "15.0")
                self.assertIn("NSLocalNetworkUsageDescription", info)
                self.assertFalse((contents / "Frameworks").exists())
                self.assertEqual((contents / "Resources/helpers/prolink").read_bytes(), b"rust")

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

    def test_silent_native_failure_names_the_installer_guard(self):
        with patch("package_desktop.subprocess.run") as setup:
            setup.return_value.returncode = 21
            with self.assertRaisesRegex(RuntimeError, "clean install.*got 21.*inspect"):
                windows_setup_step(["fixture.exe", "/S"], "clean install")
            setup.return_value.returncode = 22
            windows_setup_step(["fixture.exe", "/S"], "junction refusal", expected_code=22)
            setup.return_value.returncode = 0
            with self.assertRaisesRegex(RuntimeError, "junction refusal.*expected exit 22, got 0"):
                windows_setup_step(["fixture.exe", "/S"], "junction refusal", expected_code=22)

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

    def test_clean_launchservices_exit_without_app_evidence_fails(self):
        result = self.base / "Private Test" / "completion.txt"
        app = self.base / "Relocated Apps" / "Prolink Desktop.app"
        with patch("package_desktop.subprocess.run") as launch:
            with self.assertRaisesRegex(RuntimeError, "did not complete"):
                finder_smoke(app, result)
        arguments = launch.call_args.args[0]
        self.assertEqual(arguments[:3], ["/usr/bin/open", "-n", "-W"])
        self.assertIn(str(app), arguments)
        self.assertEqual(arguments[-4:], ["--args", "--smoke-test", "--smoke-result", str(result)])

    def test_finder_timeout_includes_last_step_and_never_accepts_a_hung_process(self):
        app = self.base / "Prolink Desktop.app"
        result = self.base / "Evidence" / "completion.txt"

        def timeout(command, **kwargs):
            (result.parent / "finder.stderr").write_text("Prolink smoke: helper validated")
            result.write_bytes(MAC_SMOKE_RESULT)
            raise subprocess.TimeoutExpired(command, kwargs["timeout"])

        with patch("package_desktop.subprocess.run", side_effect=timeout):
            with self.assertRaisesRegex(RuntimeError, "TimeoutExpired.*helper validated"):
                finder_smoke(app, result)

    def test_launchservices_accepts_only_exact_app_evidence(self):
        app = self.base / "Prolink Desktop.app"
        result = self.base / "Good Evidence" / "completion.txt"
        with patch("package_desktop.subprocess.run", side_effect=lambda *a, **kw: result.write_bytes(MAC_SMOKE_RESULT)):
            finder_smoke(app, result)
        bad = self.base / "Bad Evidence" / "completion.txt"
        with patch("package_desktop.subprocess.run", side_effect=lambda *a, **kw: bad.write_bytes(b"not completed")):
            with self.assertRaisesRegex(RuntimeError, "did not complete"):
                finder_smoke(app, bad)

    def test_bundle_inventory_detects_a_changed_sealed_file(self):
        app = self.base / "Prolink Desktop.app"
        app.mkdir()
        child = app / "VERSION"
        child.write_text("0.5.2", encoding="ascii")
        before = bundle_tree(app)
        child.write_text("0.5.3", encoding="ascii")
        self.assertNotEqual(bundle_tree(app), before)

    def test_asset_names_are_platform_specific(self):
        self.assertEqual(asset_name(VER, WIN), f"Prolink-Desktop-{VER}-{WIN}-setup.exe")
        self.assertEqual(asset_name(VER, MAC), f"Prolink-Desktop-{VER}-{MAC}.zip")
        self.assertEqual(asset_name(VER, LINUX), f"Prolink-Desktop-{VER}-{LINUX}.tar.gz")


if __name__ == "__main__":
    unittest.main()
