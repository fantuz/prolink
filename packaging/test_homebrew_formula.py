# SPDX-License-Identifier: GPL-3.0-only
import json
from pathlib import Path
import tempfile
import unittest

from homebrew_formula import PLATFORMS, load, render


class FormulaTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name)
        self.packages = []
        lines = []
        for index, (_, _, target) in enumerate(PLATFORMS):
            asset = f"prolink-{target}-live-aaaaaaaaaaaa.zip"
            digest = f"{index:x}" * 64
            self.packages.append({
                "target": target, "asset": asset, "sha256": digest,
                "url": f"https://github.com/fantuz/prolink/releases/download/v0.6.0/{asset}",
            })
            lines.append(f"{digest}  {asset}\n")
        self.write(lines)

    def write(self, lines, tag="v0.6.0"):
        (self.root / "m.json").write_text(json.dumps({"version": "0.6.0", "tag": tag, "packages": self.packages}))
        (self.root / "SHA256SUMS").write_text("".join(lines))

    def test_renders_every_platform_with_its_digest(self):
        version, packages = load(self.root / "m.json", self.root / "SHA256SUMS")
        formula = render(version, packages)
        self.assertIn('version "0.6.0"', formula)
        for package in self.packages:
            self.assertIn(package["url"], formula)
            self.assertIn(package["sha256"], formula)
        self.assertEqual(2, formula.count("on_intel do"))
        self.assertEqual(2, formula.count("on_arm do"))

    def test_refuses_a_digest_that_disagrees_with_sha256sums(self):
        self.packages[0]["sha256"] = "f" * 64
        (self.root / "m.json").write_text(json.dumps({"version": "0.6.0", "tag": "v0.6.0", "packages": self.packages}))
        with self.assertRaisesRegex(ValueError, "disagrees"):
            load(self.root / "m.json", self.root / "SHA256SUMS")

    def test_refuses_a_missing_platform(self):
        self.packages.pop()
        (self.root / "m.json").write_text(json.dumps({"version": "0.6.0", "tag": "v0.6.0", "packages": self.packages}))
        with self.assertRaisesRegex(ValueError, "no package"):
            load(self.root / "m.json", self.root / "SHA256SUMS")

    def test_refuses_a_foreign_url(self):
        self.packages[1]["url"] = "https://example.invalid/prolink.zip"
        (self.root / "m.json").write_text(json.dumps({"version": "0.6.0", "tag": "v0.6.0", "packages": self.packages}))
        with self.assertRaisesRegex(ValueError, "URL"):
            load(self.root / "m.json", self.root / "SHA256SUMS")


if __name__ == "__main__":
    unittest.main()
