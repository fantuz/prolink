# SPDX-License-Identifier: GPL-3.0-only
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import time
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import prolink_desktop as desktop


def output(key, entries, version=1):
    return json.dumps({"schema_version": version, key: entries}).encode()


def adapter(name="Wired USB NIC", address="169.254.1.3"):
    return {"name": name, "index": 4, "address": address, "netmask": "255.255.0.0"}


class ProcessTests(unittest.TestCase):
    def test_capture_preserves_spaces_and_no_shell(self):
        path = "a file & another.mp3"
        self.assertEqual(path.encode(), desktop.capture((
            sys.executable, "-c", "import sys; sys.stdout.write(sys.argv[1])", path)))

    def test_capture_reaps_stall(self):
        with self.assertRaises(TimeoutError):
            desktop.capture((sys.executable, "-c", "import time; time.sleep(30)"), 0.1)

    def test_output_cap_rejects_partial_success(self):
        with patch.object(desktop, "OUTPUT_LIMIT", 1024), self.assertRaisesRegex(ValueError, "limit"):
            desktop.capture((sys.executable, "-c", "print('x' * 41000)"))

    def test_doctor_nonzero_report_is_not_an_execution_failure(self):
        helper = SimpleNamespace(offline="offline")
        report = {
            "schema_version": 1, "classic_inspected": False, "format": "none",
            "counts": {"errors": 1, "warnings": 0, "information": 0, "omitted_findings": 0},
            "findings": [{"severity": "error", "message": "No catalog"}],
        }
        fixture = repr(json.dumps(report))
        code = ("import sys; print(" + fixture + "); "
                "sys.stderr.write('error: USB export check did not pass; see the report\\n'); sys.exit(1)")
        real_capture = desktop.capture
        with patch.object(desktop, "capture", side_effect=lambda _, **kw: None) as mock:
            # Exercise the live capture code with a deterministic helper fixture.
            mock.side_effect = lambda *args, **kw: real_capture((sys.executable, "-c", code), **kw)
            result, raw = desktop.doctor(helper, Path("/export"))
        self.assertEqual(result, report)
        self.assertEqual(json.loads(raw), report)
        self.assertEqual(mock.call_args.args[0][-2:], ["--", Path("/export")])

    def test_plain_helper_failure_does_not_pass_doctor(self):
        with self.assertRaisesRegex(ValueError, "could not open"), tempfile.TemporaryDirectory() as tmp:
            desktop.capture((sys.executable, "-c",
                             "import sys; sys.stderr.write('could not open'); sys.exit(1)"),
                            doctor_report=True)


class TestDeckTests(unittest.TestCase):
    def test_demo_is_explicit_and_rejects_an_unmarked_report(self):
        report = dict(schema_version=1, mode="loopback", demo=True, rows=[], menus=[],
                      entries_returned_by_server=0, load=None)
        helper = SimpleNamespace(live="helper")
        with patch.object(desktop, "capture", return_value=json.dumps(report)) as capture:
            self.assertEqual(desktop.test_deck(helper, None, ("--folder", "0")), report)
            capture.assert_called_once_with(("helper", "test-deck", "--folder", "0", "--demo"), 32)
            del report["demo"]
            capture.return_value = json.dumps(report)
            with self.assertRaisesRegex(ValueError, "different source"):
                desktop.test_deck(helper, None)

    def test_test_deck_preserves_path_and_does_not_select_a_lan_adapter(self):
        with tempfile.TemporaryDirectory(prefix="Unicode café ") as tmp:
            root = Path(tmp)
            catalog = root / "PIONEER" / "rekordbox"
            catalog.mkdir(parents=True)
            (catalog / "export.pdb").write_bytes(b"fixture")
            report = {
                "schema_version": 1, "mode": "loopback", "menus": [], "rows": [
                    {"id": 7, "title": "São Paulo", "kind": "track"},
                ], "entries_returned_by_server": 1, "load": None,
            }
            helper = SimpleNamespace(live=Path("pinned-helper"))
            with patch.object(desktop, "capture", return_value=json.dumps(report)) as capture:
                self.assertEqual(desktop.test_deck(helper, root, ("--search=São Paulo",)), report)
                capture.assert_called_once_with(
                    (helper.live, "test-deck", "--search=São Paulo", "--", root), 32,
                )
            report["mode"] = "live"
            with patch.object(desktop, "capture", return_value=json.dumps(report)):
                with self.assertRaisesRegex(ValueError, "Unexpected test deck report"):
                    desktop.test_deck(helper, root)

    def test_one_library_only_does_not_start_helper(self):
        with tempfile.TemporaryDirectory() as tmp, patch.object(desktop, "capture") as capture:
            catalog = Path(tmp) / "PIONEER" / "rekordbox"
            catalog.mkdir(parents=True)
            (catalog / "exportLibrary.db").write_bytes(b"fixture")
            with self.assertRaisesRegex(ValueError, "export.pdb"):
                desktop.test_deck(SimpleNamespace(live="helper"), Path(tmp))
            capture.assert_not_called()


class VirtualCdjTests(unittest.TestCase):
    started = json.dumps({"schema_version": 1, "event": "started"})
    linked = json.dumps({"schema_version": 1, "event": "linked", "server": 17, "categories": 8})

    def fake_session(self, code, root_count=False):
        real_spawn = desktop.spawn
        with patch.object(desktop, "spawn", side_effect=lambda argv, **opts: real_spawn(
                (sys.executable, "-u", "-c", "import sys; " + code), **opts)) as spawn:
            session = desktop.VirtualCdjSession(SimpleNamespace(live="live"), root_count)
        self.addCleanup(self.finalize, session)
        expected = ("live", "virtual-cdj", "--seconds", "45", "--stop-on-stdin-eof")
        spawn.assert_called_once_with(expected + (("--root-count",) if root_count else ()), owner=True)
        return session

    @staticmethod
    def finalize(session):
        session.stop()
        if session.proc.poll() is None:
            session.proc.kill()
        session.proc.wait()
        for thread in session.readers:
            thread.join(timeout=1)

    def wait(self, predicate):
        until = time.monotonic() + 5
        while time.monotonic() < until:
            if predicate():
                return
            time.sleep(0.01)
        self.fail("Virtual CDJ helper did not reach the expected state")

    def test_idle_announcement_ignores_results_on_stderr_and_stops_on_eof(self):
        session = self.fake_session(f"print({self.started!r}); print({self.linked!r}, file=sys.stderr); "
                                    "sys.stdin.read()")
        self.wait(lambda: session.started)
        self.assertIn("No library requests", session.status(False))
        session.stop()
        self.wait(session.tick)
        self.assertEqual(session.proc.returncode, 0)
        self.assertIsNone(session.result)
        self.assertFalse(session.invalid)

    def test_only_the_requested_result_is_shown_and_close_waits_for_exit(self):
        session = self.fake_session(f"print({self.started!r}); print({self.linked!r}); sys.stdin.read()", True)
        self.wait(lambda: session.result is not None)
        self.assertIn("Server 17 returned 8", session.status(False))
        role = desktop.VirtualCdj.__new__(desktop.VirtualCdj)
        role.session, role.root, role.stop_button, role.status = session, Mock(), Mock(), Mock()
        role.close()
        role.root.destroy.assert_not_called()
        self.wait(session.tick)
        role.poll()
        role.root.destroy.assert_called_once()
        self.assertEqual(session.proc.returncode, 0)
        self.assertIsNone(role.session)

    def test_invalid_unrequested_or_out_of_order_events_stop_the_helper(self):
        for rows, request in [
            ([self.linked], True), ([self.started, self.linked], False),
            ([self.started, self.linked, self.linked], True),
            ([self.started, self.linked.replace("17", "false")], True),
            ([self.started, self.linked.replace("8", "-1")], True),
            ([self.started, self.linked.replace("1,", "2,")], True),
            ([self.started, self.linked[:-1] + ', "label": "untrusted"}'], True),
            (["x" * 512], True),
        ]:
            with self.subTest(rows=rows, request=request):
                stdout = "\n".join(rows)
                session = self.fake_session(f"print({stdout!r}); sys.stdin.read()", request)
                self.wait(session.tick)
                self.assertTrue(session.invalid)
                self.assertIn("Unexpected", session.status(True))

    def test_exit_without_linked_event_does_not_claim_a_count(self):
        session = self.fake_session(f"print({self.started!r})", True)
        self.wait(session.tick)
        self.assertIn("without a category count", session.status(True))

    def test_failed_exit_overrides_an_earlier_result(self):
        session = self.fake_session(f"print({self.started!r}); print({self.linked!r}); sys.exit(1)", True)
        self.wait(session.tick)
        self.assertIn("failed", session.status(True))

    def test_unresponsive_helper_is_reaped_after_the_grace_period(self):
        session = self.fake_session(f"import time; print({self.started!r}); time.sleep(30)")
        self.wait(lambda: session.started)
        session.deadline = 0
        self.assertFalse(session.tick())
        self.assertTrue(session.stopping)
        self.assertTrue(session.proc.stdin.closed)
        session.deadline = 0
        self.wait(session.tick)
        self.assertIsNotNone(session.proc.returncode)
        self.assertIn("did not stop", session.status(True))


class AdapterTests(unittest.TestCase):
    def test_explicit_single_adapter_even_with_spaces(self):
        fake = SimpleNamespace(live="live")
        with patch.object(desktop, "capture", return_value=output(
            "interfaces", [adapter(), adapter("Wi-Fi", "192.168.1.5")]
        )), patch.object(desktop, "wired_names", return_value={"Wired USB NIC"}):
            rows, _ = desktop.adapters(fake, diagnose=True)
        self.assertEqual([row.name for row in rows], ["Wired USB NIC"])

    def test_duplicate_adapter_name_is_never_selectable(self):
        fake = SimpleNamespace(live="live")
        with patch.object(desktop, "capture", return_value=output(
            "interfaces", [adapter(), adapter(address="169.254.1.4")]
        )), patch.object(desktop, "wired_names", return_value={"Wired USB NIC"}):
            rows, message = desktop.adapters(fake, diagnose=True)
        self.assertFalse(rows)
        self.assertIn("several IPv4", message)

    def test_changed_address_refuses_live_operation(self):
        selected = desktop.parse_adapters(output("interfaces", [adapter()]))[0]
        with patch.object(desktop, "adapters", return_value=([], "")),                 self.assertRaisesRegex(ValueError, "changed"):
            desktop.check_selected("helper", selected)

    def test_listen_for_decks_uses_passive_exact_adapter(self):
        selected = desktop.parse_adapters(output("interfaces", [adapter()]))[0]
        devices = [{"number": 2, "name": "CDJ-3000", "address": "169.254.1.20", "mac": "aa:bb:cc:dd:ee:ff"}]
        with patch.object(desktop, "adapters", return_value=([selected], "")),                 patch.object(desktop, "capture", return_value=output("devices", devices)) as capture:
            result = desktop.discover(SimpleNamespace(live="live"), selected)
        self.assertEqual(result[0][:2], (2, "CDJ-3000"))
        self.assertEqual(capture.call_args.args[0],
                         ("live", "--interface", selected.name, "devices", "--seconds", "12", "--json"))

    def test_bad_schema_and_control_characters(self):
        with self.assertRaises(ValueError):
            desktop.parse_adapters(output("interfaces", [], version=True))
        with self.assertRaises(ValueError):
            desktop.parse_adapters(output("interfaces", [adapter("wired\nmalformed")]))


class ShareTests(unittest.TestCase):
    def fake_share(self, code):
        selected = desktop.parse_adapters(output("interfaces", [adapter()]))[0]
        real_spawn = desktop.spawn
        with patch.object(desktop, "spawn", side_effect=lambda argv, **opts: real_spawn(
            (sys.executable, "-u", "-c", code), **opts)) as spawn:
            share = desktop.Share(SimpleNamespace(live="live"), selected, Path("/a test export"))
        self.assertIn("--stop-on-stdin-eof", spawn.call_args.args[0])
        self.addCleanup(self.finalize, share.proc)
        return share

    @staticmethod
    def finalize(proc):
        if proc.poll() is None:
            proc.kill()
            proc.wait()
        proc.stdin.close()

    def wait(self, predicate):
        until = time.monotonic() + 3
        while time.monotonic() < until:
            if predicate():
                return
            time.sleep(0.01)
        self.fail("helper did not reach expected state")

    def test_announcement_settings_do_not_change_the_default_protocol(self):
        selected = desktop.parse_adapters(output("interfaces", [adapter()]))[0]
        helper = SimpleNamespace(live="live")
        root = Path("/local export")
        ordinary = desktop.share_args(helper, selected, root)
        self.assertNotIn("--generation", ordinary)
        self.assertNotIn("--number", ordinary)
        special = desktop.share_args(helper, selected, root, "3", True)
        self.assertEqual(special[-4:], ["--number", "3", "--generation", "0x64"])
        with self.assertRaises(ValueError):
            desktop.share_args(helper, selected, root, "5")

    def test_announcement_status_waits_for_full_readiness(self):
        share = self.fake_share("import sys; print('announcing as device 3'); sys.stdin.read()")
        self.wait(lambda: share.number == "3")
        self.assertFalse(share.ready)
        share.stop()
        self.wait(share.tick)

    def test_passive_monitor_replaces_snapshot_and_stops_on_eof(self):
        name = "Wired USB NIC"
        selected = desktop.parse_adapters(output("interfaces", [adapter(name)]))[0]
        row = {"number":2, "name":"CDJ", "address":"169.254.1.2", "mac":"aa:bb:cc:dd:ee:ff"}
        first, second = output("devices", [row]), output("devices", [])
        code = ("import sys,time; "
                f"sys.stdout.buffer.write({first!r}+b'\\n'); sys.stdout.flush(); time.sleep(.2); "
                f"sys.stdout.buffer.write({second!r}+b'\\n'); sys.stdout.flush(); sys.stdin.read()")
        real_spawn = desktop.spawn
        with patch.object(desktop, "spawn", side_effect=lambda argv, **opts: real_spawn(
            (sys.executable, "-u", "-c", code), **opts)) as spawn:
            monitor = desktop.DeckMonitor(SimpleNamespace(live="live"), selected)
        self.addCleanup(self.finalize, monitor.proc)
        self.assertEqual(spawn.call_args.args[0],
                         ("live", "--interface", name, "devices", "--watch", "--json", "--stop-on-stdin-eof"))
        self.wait(lambda: monitor.snapshot is not None and bool(monitor.snapshot[1]))
        self.assertEqual(monitor.snapshot[1][0][:2], (2, "CDJ"))
        self.wait(lambda: monitor.snapshot is not None and not monitor.snapshot[1])
        monitor.stop()
        self.wait(monitor.tick)
        self.assertTrue(monitor.requested)
        self.assertFalse(monitor.invalid)

    def test_invalid_monitor_rows_cannot_persist_as_live_devices(self):
        with self.assertRaisesRegex(ValueError, "duplicate"):
            device = {"number":2, "name":"CDJ", "address":"169.254.1.2", "mac":"aa:bb:cc:dd:ee:ff"}
            desktop.parse_decks(output("devices", [device, device]))

    def test_stdin_eof_requests_graceful_eject(self):
        share = self.fake_share(f"import sys; print({desktop.READY.decode()!r}); "
                                f"sys.stdin.read(); print({desktop.EJECTED.decode()!r})")
        self.wait(lambda: share.ready)
        share.stop()
        self.wait(share.tick)
        self.assertTrue(share.ejected)
        self.assertFalse(share.forced)
        self.assertEqual(share.finished_status(), "Media ejected. Sharing is off.")

    def test_timeout_does_not_report_ejected_even_with_successful_exit(self):
        timeout = "sharing stopped; waiting for deck eject timed out (pending mounts: 2)"
        share = self.fake_share(f"import sys; print({desktop.READY.decode()!r}); "
                                f"sys.stdin.read(); print({timeout!r})")
        self.wait(lambda: share.ready)
        share.stop()
        self.wait(share.tick)
        self.assertEqual(share.proc.returncode, 0)
        self.assertEqual(share.mounts_pending, 2)
        self.assertFalse(share.ejected)
        self.assertIn("Check the decks before unplugging", share.finished_status())

    def test_stderr_never_claims_readiness_or_clean_eject(self):
        share = self.fake_share(f"import sys; print({desktop.READY.decode()!r}, file=sys.stderr); "
                                f"print({desktop.EJECTED.decode()!r}, file=sys.stderr); "
                                "print('sharing stopped; waiting for deck eject timed out "
                                "(pending mounts: 2)', file=sys.stderr)")
        self.wait(share.tick)
        self.assertFalse(share.ready)
        self.assertFalse(share.ejected)
        self.assertIsNone(share.mounts_pending)


if __name__ == "__main__":
    unittest.main()
