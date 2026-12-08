# SPDX-License-Identifier: GPL-3.0-only
import copy
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

SCRIPT = Path(__file__).with_name("deck_qualification.py").resolve()


class QualificationTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name)
        result = self.run_cli(
            "init", "--os", "linux", "--os-version", "test-1", "--arch", "x86_64",
            "--deck-model", "Fixture deck", "--deck-firmware", "1.00", "--scenario",
            "warm", "--source-commit", "a" * 40, "--fixture-sha256", "b" * 64,
            "--kind", "synthetic",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.template = json.loads(result.stdout)
        self.assertFalse(any(self.template["prerequisites"].values()))
        self.assertTrue(all(samples == [] for samples in self.template["operations"].values()))

    def run_cli(self, *args):
        return subprocess.run(
            [sys.executable, str(SCRIPT), *map(str, args)],
            capture_output=True, text=True, timeout=15,
        )

    def sample(self, os="linux", base_ms=200):
        run = copy.deepcopy(self.template)
        run["os"] = os
        for key in run["prerequisites"]:
            run["prerequisites"][key] = True
        for operation in run["operations"]:
            run["operations"][operation] = [
                {"outcome": "ok", "ms": base_ms + i * 10} for i in range(5)
            ]
        return run

    def compare(self, *runs):
        paths = []
        for index, run in enumerate(runs):
            path = self.path / f"measurement with spaces {index}.json"
            path.write_text(json.dumps(run), encoding="utf-8")
            paths.append(path)
        return self.run_cli("compare", *paths)

    def test_three_platform_comparison_remains_synthetic(self):
        result = self.compare(self.sample(), self.sample("macos", 210), self.sample("windows", 240))
        self.assertEqual(result.returncode, 0, result.stderr)
        summary = json.loads(result.stdout)
        self.assertEqual(summary["status"], "synthetic_only")
        self.assertEqual(summary["missing_platforms"], [])
        seek = summary["platforms"][2]["operations"]["seek"]
        self.assertEqual((seek["median_ms"], seek["worst_ok_ms"], seek["median_delta_ms"]),
                         (260, 280, 40))

    def test_missing_platform_is_explicit(self):
        result = self.compare(self.sample(), self.sample("windows"))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertEqual(json.loads(result.stdout)["missing_platforms"], ["macos"])

    def test_prerequisite_and_errors_gate_comparison(self):
        linux, windows = self.sample(), self.sample("windows")
        linux["kind"] = windows["kind"] = "hardware"
        windows["prerequisites"]["other_adapter_unreachable"] = False
        windows["operations"]["reconnect"][0] = {"outcome": "timeout", "ms": 30_000}
        windows["operations"]["eject"][0] = {"outcome": "failed", "ms": 780}
        result = self.compare(linux, windows)
        self.assertEqual(result.returncode, 2)
        report = json.loads(result.stdout)
        self.assertEqual(report["status"], "incomplete_or_failed")
        platform = report["platforms"][1]
        self.assertEqual(platform["unconfirmed_prerequisites"], ["other_adapter_unreachable"])
        self.assertEqual(platform["operations"]["reconnect"]["timeouts"], 1)
        self.assertEqual(platform["operations"]["eject"]["failed"], 1)
        self.assertIsNone(platform["operations"]["browse"]["median_delta_ms"])

    def test_short_run_is_incomplete(self):
        windows = self.sample("windows")
        windows["operations"]["browse"].pop()
        result = self.compare(self.sample(), windows)
        self.assertEqual(result.returncode, 2)
        self.assertEqual(json.loads(result.stdout)["platforms"][1]["incomplete_or_failed_operations"],
                         ["browse"])

    def test_mixed_context_refused(self):
        for key, different in {
            "kind": "hardware", "source_commit": "c" * 40, "fixture_sha256": "d" * 64,
            "deck_model": "Other deck", "deck_firmware": "1.01", "arch": "aarch64",
            "scenario": "cold",
        }.items():
            with self.subTest(key=key):
                windows = self.sample("windows")
                windows[key] = different
                result = self.compare(self.sample(), windows)
                self.assertEqual(result.returncode, 2)
                self.assertIn(f"different {key}", result.stderr)

    def test_duplicate_platform_refused(self):
        result = self.compare(self.sample(), self.sample())
        self.assertEqual(result.returncode, 2)
        self.assertIn("Duplicate OS", result.stderr)

    def test_inconsistent_timeout_refused(self):
        windows = self.sample("windows")
        windows["operations"]["browse"][0] = {"outcome": "timeout", "ms": 30}
        result = self.compare(self.sample(), windows)
        self.assertEqual(result.returncode, 2)
        self.assertIn("only for timeout", result.stderr)

    def test_invalid_measurement_type_refused(self):
        windows = self.sample("windows")
        windows["operations"]["browse"][0]["ms"] = True
        result = self.compare(self.sample(), windows)
        self.assertEqual(result.returncode, 2)
        self.assertIn("expected elapsed ms", result.stderr)


if __name__ == "__main__":
    unittest.main()
