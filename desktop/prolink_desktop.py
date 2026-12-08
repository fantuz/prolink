# SPDX-License-Identifier: GPL-3.0-only
"""Optional desktop front end. All LINK traffic belongs to the Prolink CLI."""

import argparse
from collections import deque
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
import ipaddress
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import threading
import time
import tkinter as tk
from tkinter import filedialog, messagebox, ttk

READY = b"press LINK on a CDJ; we should be listed as a source"
EJECTED = b"media ejected; stopped"
WINDOWS = sys.platform == "win32"
OUTPUT_LIMIT = 2 * 1024 * 1024
SCAN_SECONDS = 12
MAX_LOG_LINES = 80


def clean(value, limit=512):
    """Keep control characters from attached media and peer names out of UI labels."""
    return "".join(c if c.isprintable() else " " for c in str(value))[:limit]


def spawn(argv, *, owner=False):
    return subprocess.Popen(
        [str(arg) for arg in argv], shell=False, close_fds=True,
        stdin=subprocess.PIPE if owner else subprocess.DEVNULL,
        stdout=subprocess.PIPE, stderr=subprocess.PIPE,
        creationflags=subprocess.CREATE_NO_WINDOW if WINDOWS else 0,
    )


def capture(argv, timeout=15, *, doctor_report=False):
    """Drain both pipes without retaining unbounded output; reap on all exits."""
    with spawn(argv) as proc:
        large = threading.Event()
        data = [bytearray(), bytearray()]

        def drain(stream, output):
            while chunk := stream.read1(16384):
                if len(output) + len(chunk) > OUTPUT_LIMIT:
                    large.set()
                    return
                output.extend(chunk)

        threads = [threading.Thread(target=drain, args=(pipe, buf), daemon=True)
                   for pipe, buf in zip((proc.stdout, proc.stderr), data)]
        for thread in threads:
            thread.start()
        try:
            deadline = time.monotonic() + timeout
            for thread in threads:
                while thread.is_alive():
                    if large.is_set():
                        raise ValueError("The helper output exceeded its safety limit.")
                    left = deadline - time.monotonic()
                    if left <= 0:
                        raise TimeoutError("The helper did not finish in time.")
                    thread.join(min(0.05, left))
            if large.is_set():
                raise ValueError("The helper output exceeded its safety limit.")
            rc = proc.wait(timeout=max(0.05, deadline - time.monotonic()))
            reported_errors = (doctor_report and rc == 1
                               and b"error: USB export check did not pass; see the report" in data[1].splitlines())
            if rc and not reported_errors:
                raise ValueError(clean(data[1].decode("utf-8", "replace").strip())
                                 or f"The helper exited with status {proc.returncode}.")
            return bytes(data[0])
        finally:
            if proc.poll() is None:
                proc.kill()
                proc.wait()
            for thread in threads:
                thread.join()


def envelope(raw, key):
    document = json.loads(raw)
    if (not isinstance(document, dict) or type(document.get("schema_version")) is not int
            or document["schema_version"] != 1 or not isinstance(document.get(key), list)):
        raise ValueError("Unexpected Prolink report format.")
    return document[key]


def executable_path(directory, name):
    path = directory / (name + (".exe" if WINDOWS else ""))
    if not path.is_file():
        raise ValueError(f"Missing {path.name}. Use the complete Desktop package.")
    return path.resolve(strict=True)


class Helpers:
    def __init__(self, location=None):
        frozen = getattr(sys, "_MEIPASS", None)
        # Released apps only ever execute the helpers shipped beside their runtime.
        if frozen and location is not None:
            raise ValueError("A packaged app uses only its bundled helpers.")
        root = Path(frozen) if frozen else Path(__file__).resolve().parent.parent
        directory = (root / "helpers" if frozen else
                     Path(location).resolve(strict=True) if location else root / "target" / "release")
        self.live = executable_path(directory, "prolink")
        self.offline = executable_path(directory, "prolink-offline") if WINDOWS else self.live
        version_path = root / "VERSION"
        self.version = version_path.read_text(encoding="ascii").strip()
        if not re.fullmatch(r"[0-9]+\.[0-9]+\.[0-9]+", self.version):
            raise ValueError("Invalid Prolink VERSION in the application.")

    def validate(self):
        expected = {self.live: "prolink"}
        if WINDOWS:
            expected[self.offline] = "prolink-offline"
        for helper, name in expected.items():
            if capture((helper, "--version"), 5).decode("ascii").strip() != f"{name} {self.version}":
                raise ValueError(f"{helper.name} does not match Prolink Desktop {self.version}.")


@dataclass(frozen=True)
class Adapter:
    name: str
    index: int
    address: str
    netmask: str

    @property
    def label(self):
        ip = ipaddress.IPv4Address(self.address)
        scope = "link-local" if ip.is_link_local else "configured IPv4"
        return f"{clean(self.name, 120)} · {ip} ({scope})"


def parse_adapters(raw):
    rows = envelope(raw, "interfaces")
    adapters = []
    for row in rows:
        if not isinstance(row, dict):
            raise ValueError("Unexpected adapter entry.")
        name, index = row.get("name"), row.get("index")
        if (not isinstance(name, str) or not name or len(name) > 256
                or any(not c.isprintable() for c in name)
                or type(index) is not int or not 0 < index < 2**32):
            raise ValueError("Unexpected adapter identity.")
        ip = ipaddress.IPv4Address(row["address"])
        mask = ipaddress.IPv4Address(row["netmask"])
        if not (ip.is_loopback or ip.is_unspecified or ip.is_multicast):
            adapters.append(Adapter(name, index, str(ip), str(mask)))
    return adapters


def wired_names():
    """Return physical Ethernet device names on Unix, or None on Windows."""
    if WINDOWS:
        # Windows helper enforces its Win32 Ethernet/strong-host checks itself.
        return None
    if sys.platform.startswith("linux"):
        names = set()
        for entry in Path("/sys/class/net").iterdir():
            if not (entry / "device").exists() or (entry / "wireless").exists() or (entry / "phy80211").exists():
                continue
            try:
                if ((entry / "type").read_text().strip() == "1"
                        and (entry / "carrier").read_text().strip() == "1"):
                    names.add(entry.name)
            except OSError:
                # Unplugged or removed while enumerating; never guess a route.
                continue
        return names
    if sys.platform == "darwin":
        result = capture(("/sbin/ifconfig", "-a"), 5).decode("utf-8", "replace")
        names = set()
        for block in re.split(r"(?m)(?=^[A-Za-z0-9]+: flags=)", result):
            name = re.match(r"(en[0-9]+): flags=", block)
            # Media reports such as 1000baseT/10Gbase-T identify an active
            # Ethernet link; Wi-Fi media reports IEEE 802.11 instead.
            if (name and re.search(r"(?mi)^\s*media:.*\b[0-9][0-9a-z-]*base[0-9a-z-]*\b", block)
                    and re.search(r"(?m)^\s*status: active\s*$", block)):
                names.add(name[1])
        return names
    raise ValueError("This platform has no supported wired adapter selector.")


def windows_wired_present():
    system = Path(os.environ.get("SystemRoot", r"C:\Windows"))
    powershell = system / "System32/WindowsPowerShell/v1.0/powershell.exe"
    command = ("$ErrorActionPreference='Stop'; "
               "$a=@(Get-NetAdapter -Physical | Where-Object "
               "{ $_.ifType -eq 6 -and $_.Status -eq 'Up' }); "
               "[Console]::Write($a.Count)")
    try:
        return int(capture((powershell, "-NoProfile", "-NonInteractive", "-Command", command), 5)) > 0
    except (ValueError, OSError, TimeoutError, subprocess.TimeoutExpired):
        return None


def adapters(helpers, *, diagnose=False):
    rows = parse_adapters(capture((helpers.live, "interfaces", "--json")))
    wired = wired_names()
    prefiltered = rows if wired is None else [row for row in rows if row.name in wired]
    # A name passed to the helper must resolve to only one IPv4 identity.
    # Windows lists only eligible rows and revalidates on startup.
    allowed = [row for row in prefiltered if sum(other.name == row.name for other in rows) == 1]
    if allowed or not diagnose:
        return allowed, ""
    if prefiltered:
        return [], "Wired adapter has several IPv4 addresses. Choose an unambiguous adapter."
    present = windows_wired_present() if wired is None else bool(wired)
    if present is False:
        return [], "No active wired Ethernet adapter. Connect to the dedicated DJ switch and refresh."
    if WINDOWS:
        return [], ("No eligible Windows LINK address. Check for an active physical adapter with a "
                    "169.254.x.x/16 address and strong-host networking.")
    return [], "Wired Ethernet found, but it has no usable IPv4 address."


def check_selected(helper, selected):
    current, _ = adapters(helper)
    if selected not in current:
        raise ValueError("The selected adapter or IPv4 address changed. Refresh adapters before continuing.")


def discover(helpers, selected):
    check_selected(helpers, selected)
    raw = capture((helpers.live, "--interface", selected.name, "devices",
                   "--seconds", str(SCAN_SECONDS), "--json"), SCAN_SECONDS + 8)
    check_selected(helpers, selected)
    rows = []
    for row in envelope(raw, "devices"):
        if not isinstance(row, dict) or type(row.get("number")) is not int:
            raise ValueError("Unexpected device entry.")
        rows.append((row["number"], clean(row["name"], 120), str(ipaddress.IPv4Address(row["address"])),
                     clean(row["mac"], 18)))
    return sorted(rows)


def doctor(helpers, root, analysis=False):
    cmd = [helpers.offline, "doctor", "--json"]
    if analysis:
        cmd.append("--check-analysis")
    cmd.extend(("--", root))
    raw = capture(cmd, 90, doctor_report=True)
    findings = envelope(raw, "findings")
    report = json.loads(raw)
    counts = report.get("counts")
    if (type(report.get("classic_inspected")) is not bool or not isinstance(counts, dict)
            or any(type(counts.get(key)) is not int or counts[key] < 0
                   for key in ("errors", "warnings", "information", "omitted_findings"))):
        raise ValueError("Invalid USB diagnostic counts.")
    visible = {key: 0 for key in ("error", "warning", "info")}
    for finding in findings:
        if not isinstance(finding, dict) or finding.get("severity") not in visible:
            raise ValueError("Unexpected USB diagnostic severity.")
        visible[finding["severity"]] += 1
    totals = dict(zip(visible, (counts["errors"], counts["warnings"], counts["information"])))
    if (len(findings) > 500 or any(visible[key] > totals[key] for key in visible)
            or sum(totals.values()) != len(findings) + counts["omitted_findings"]):
        raise ValueError("The USB diagnostic counts do not match their report.")
    return report, raw


class Share:
    """One owned helper. EOF requests graceful eject, even if the GUI dies."""
    def __init__(self, helpers, selected, root):
        self.proc = spawn((helpers.live, "--interface", selected.name, "serve", "--usb", root,
                           "--stop-on-stdin-eof"), owner=True)
        self.log = deque(maxlen=MAX_LOG_LINES)
        self.ready = False
        self.ejected = False
        self.deadline = time.monotonic() + 35
        self.stopping = False
        self.forced = False
        self.readers = [threading.Thread(target=self.read_output, args=(pipe, trusted), daemon=True)
                        for pipe, trusted in ((self.proc.stdout, True), (self.proc.stderr, False))]
        for reader in self.readers:
            reader.start()

    def read_output(self, pipe, trusted):
        with pipe:
            while line := pipe.readline(4096):
                line = line.rstrip(b"\r\n")
                if trusted and line == READY:
                    self.ready = True
                if trusted and line == EJECTED:
                    self.ejected = True
                self.log.append(clean(line.decode("utf-8", "replace")))

    def stop(self):
        if not self.stopping:
            self.stopping = True
            self.deadline = time.monotonic() + 8
            self.proc.stdin.close()

    def tick(self):
        if self.proc.poll() is None and time.monotonic() > self.deadline:
            if self.stopping:
                self.forced = True
                self.proc.kill()
            elif not self.ready:
                self.stop()
        if self.proc.poll() is not None and not any(reader.is_alive() for reader in self.readers):
            self.proc.stdin.close()
            return True
        return False


class Desktop:
    def __init__(self, root, helpers):
        self.root, self.helpers = root, helpers
        self.pool = ThreadPoolExecutor(max_workers=1, thread_name_prefix="prolink-desktop")
        self.job = self.share = self.last_report = None
        self.closing = False
        self.last_log = None
        self.cancel_start = threading.Event()
        self.rows = []
        self.adapter = tk.StringVar()
        self.path = tk.StringVar()
        self.analysis = tk.BooleanVar()
        self.lan_status = tk.StringVar(value="Not listening. Select a wired adapter to begin.")
        self.usb_status = tk.StringVar(value="Select the folder containing PIONEER.")
        self.share_status = tk.StringVar(value="Sharing is off.")
        self.path.trace_add("write", self.path_changed)
        self.analysis.trace_add("write", self.path_changed)
        root.title(f"Prolink Desktop {helpers.version}")
        root.minsize(590, 470)
        root.geometry("790x620")
        root.protocol("WM_DELETE_WINDOW", self.close)
        tabs = ttk.Notebook(root)
        tabs.pack(fill="both", expand=True, padx=12, pady=12)
        lan, usb, share = (ttk.Frame(tabs, padding=14) for _ in range(3))
        tabs.add(lan, text="Find decks")
        tabs.add(usb, text="Check USB export")
        tabs.add(share, text="Share export")

        ttk.Label(lan, text="1. Select the Ethernet adapter connected to your DJ switch.").pack(anchor="w")
        controls = ttk.Frame(lan)
        controls.pack(fill="x", pady=(8, 14))
        self.selector = ttk.Combobox(controls, textvariable=self.adapter, state="readonly")
        self.selector.pack(side="left", fill="x", expand=True)
        self.selector.bind("<<ComboboxSelected>>", self.adapter_changed)
        self.refresh_button = ttk.Button(controls, text="Refresh adapters", command=self.refresh)
        self.refresh_button.pack(side="left", padx=(8, 0))
        self.scan_button = ttk.Button(lan, text="Find decks (listen only)", command=self.scan)
        self.scan_button.pack(anchor="w")
        ttk.Label(lan, textvariable=self.lan_status, wraplength=520).pack(anchor="w", pady=8)
        body = ttk.Frame(lan)
        body.pack(fill="both", expand=True)
        self.deck_list = ttk.Treeview(body, columns=("number", "name", "address", "mac"), show="headings")
        scrollbar = ttk.Scrollbar(body, orient="vertical", command=self.deck_list.yview)
        self.deck_list.configure(yscrollcommand=scrollbar.set)
        for key, label, width in (("number", "Player", 55), ("name", "Device", 170),
                                  ("address", "IPv4 address", 125), ("mac", "MAC", 135)):
            self.deck_list.heading(key, text=label)
            self.deck_list.column(key, width=width, stretch=key == "name")
        scrollbar.pack(side="right", fill="y")
        self.deck_list.pack(side="left", fill="both", expand=True)

        ttk.Label(usb, text="Inspect an export without editing it or contacting decks.").pack(anchor="w")
        picker = ttk.Frame(usb)
        picker.pack(fill="x", pady=8)
        self.path_entry = ttk.Entry(picker, textvariable=self.path)
        self.path_entry.pack(side="left", fill="x", expand=True)
        self.choose_button = ttk.Button(picker, text="Choose folder…", command=self.choose)
        self.choose_button.pack(side="left", padx=(8, 0))
        self.analysis_button = ttk.Checkbutton(usb, text="Also check analysis file structure",
                                              variable=self.analysis)
        self.analysis_button.pack(anchor="w")
        actions = ttk.Frame(usb)
        actions.pack(fill="x", pady=8)
        self.check_button = ttk.Button(actions, text="Check export", command=self.check)
        self.check_button.pack(side="left")
        self.save_button = ttk.Button(actions, text="Save JSON…", command=self.save)
        self.save_button.pack(side="left", padx=8)
        ttk.Label(usb, textvariable=self.usb_status, wraplength=520).pack(anchor="w")
        self.report_output = self.text_area(usb)

        ttk.Label(share, text="Serve the selected classic USB export over Ethernet. This sends LINK traffic.",
                  wraplength=520).pack(anchor="w")
        ttk.Label(share, text="Use a dedicated wired switch and a disposable local export. "
                  "This is not rekordbox computer LINK Export.", wraplength=520).pack(anchor="w", pady=8)
        ttk.Label(share, textvariable=self.adapter, wraplength=520).pack(anchor="w")
        ttk.Label(share, textvariable=self.path, wraplength=520).pack(anchor="w")
        actions = ttk.Frame(share)
        actions.pack(fill="x", pady=8)
        self.start_button = ttk.Button(actions, text="Start sharing…", command=self.start)
        self.start_button.pack(side="left")
        self.stop_button = ttk.Button(actions, text="Stop sharing", command=self.stop)
        self.stop_button.pack(side="left", padx=8)
        ttk.Label(share, textvariable=self.share_status, wraplength=520).pack(anchor="w")
        self.share_output = self.text_area(share)
        self.sync_controls()
        root.after(80, self.poll)

    @staticmethod
    def text_area(parent):
        body = ttk.Frame(parent)
        body.pack(fill="both", expand=True, pady=8)
        area = tk.Text(body, wrap="word", state="disabled", height=8)
        bar = ttk.Scrollbar(body, orient="vertical", command=area.yview)
        area.configure(yscrollcommand=bar.set)
        bar.pack(side="right", fill="y")
        area.pack(side="left", fill="both", expand=True)
        return area

    @staticmethod
    def display(area, text):
        area.configure(state="normal")
        if area.get("1.0", "end-1c") != text:
            area.delete("1.0", "end")
            area.insert("1.0", text)
        area.configure(state="disabled")

    def selected(self):
        index = self.selector.current()
        return self.rows[index] if 0 <= index < len(self.rows) else None

    def sync_controls(self):
        free = self.job is None and not self.closing
        network_free = free and self.share is None
        self.selector.configure(state="readonly" if network_free and self.rows else "disabled")
        self.refresh_button.configure(state="normal" if network_free else "disabled")
        self.scan_button.configure(state="normal" if network_free and self.selected() else "disabled")
        self.start_button.configure(state="normal" if network_free and self.selected() and self.path.get() else "disabled")
        self.stop_button.configure(state="normal" if self.share and not self.share.stopping else "disabled")
        folder_free = free and self.share is None
        for widget in (self.path_entry, self.choose_button, self.analysis_button):
            widget.configure(state="normal" if folder_free else "disabled")
        self.check_button.configure(state="normal" if folder_free and self.path.get() else "disabled")
        self.save_button.configure(state="normal" if free and self.last_report else "disabled")

    def submit(self, status, action, success):
        self.job = (self.pool.submit(action), status, success)
        self.sync_controls()

    def path_changed(self, *_):
        self.last_report = None
        self.usb_status.set("Ready to check." if self.path.get() else "Select the folder containing PIONEER.")
        if hasattr(self, "report_output"):
            self.display(self.report_output, "")
            self.sync_controls()

    def adapter_changed(self, _event=None):
        self.deck_list.delete(*self.deck_list.get_children())
        self.lan_status.set("Ready to listen. Prolink will send no discovery packets.")
        self.sync_controls()

    def refresh(self):
        self.rows = []
        self.adapter.set("")
        self.deck_list.delete(*self.deck_list.get_children())
        self.lan_status.set("Checking local Ethernet adapters…")

        def done(result):
            self.rows, explanation = result
            self.selector.configure(values=[row.label for row in self.rows])
            self.lan_status.set(explanation or "Choose the adapter connected to the DJ switch.")
        self.submit(self.lan_status, lambda: adapters(self.helpers, diagnose=True), done)

    def scan(self):
        selected = self.selected()
        if selected is None:
            return
        self.deck_list.delete(*self.deck_list.get_children())
        self.lan_status.set(f"Listening on {selected.label} for {SCAN_SECONDS} seconds. Nothing is sent.")

        def done(rows):
            for row in rows:
                self.deck_list.insert("", "end", values=row)
            self.lan_status.set(f"Found {len(rows)} LINK device(s)." if rows else
                                "No decks seen. Check deck power, cable and switch, then try again.")
        self.submit(self.lan_status, lambda: discover(self.helpers, selected), done)

    def choose(self):
        path = filedialog.askdirectory(parent=self.root, title="Choose the folder containing PIONEER",
                                       mustexist=True)
        if path:
            self.path.set(path)

    def root_path(self):
        path = Path(self.path.get())
        if not path.is_absolute() or not path.is_dir():
            raise ValueError("Choose an existing export folder using an absolute path.")
        return path

    def check(self):
        try:
            path = self.root_path()
        except ValueError as error:
            self.usb_status.set(str(error))
            return
        analysis = self.analysis.get()
        self.last_report = None
        self.display(self.report_output, "")
        self.usb_status.set("Checking the export locally…")

        def done(result):
            report, self.last_report = result
            counts = report["counts"]
            self.usb_status.set(
                f"{clean(report['format'])}: {counts['errors']} error(s), {counts['warnings']} warning(s).")
            lines = [f"{clean(f['severity']).upper()}: {clean(f.get('message', ''))} "
                     f"{clean(f.get('relative_path', ''))}".rstrip() for f in report["findings"]]
            if counts["omitted_findings"]:
                lines.append(f"{counts['omitted_findings']} additional findings omitted.")
            if report.get("analysis_validation_budget_exhausted"):
                lines.append("Analysis budget exhausted. Some files were not inspected.")
            if report.get("one_library_detected"):
                lines.append("OneLibrary detected by filename only; it was not inspected.")
            if not report["classic_inspected"]:
                lines.append("Classic Device Library was not inspected.")
            self.display(self.report_output, "\n".join(lines) or "No findings in the checks performed.")
        self.submit(self.usb_status, lambda: doctor(self.helpers, path, analysis), done)

    def save(self):
        if not self.last_report:
            return
        filename = filedialog.asksaveasfilename(parent=self.root, defaultextension=".json",
                                               initialfile="prolink-export-report.json",
                                               filetypes=[("JSON report", "*.json")])
        if filename:
            try:
                # Never overwrite audio or a catalog via a mislabeled save path.
                with Path(filename).open("xb") as output:
                    output.write(self.last_report)
                self.usb_status.set("Report saved. Review any track paths before sharing it.")
            except FileExistsError:
                self.usb_status.set("Choose a new filename. Existing files are never overwritten.")
            except OSError as error:
                self.usb_status.set(clean(error))

    def start(self):
        selected = self.selected()
        if selected is None:
            return
        try:
            path = self.root_path()
        except ValueError as error:
            self.share_status.set(str(error))
            return
        if not messagebox.askyesno(
            "Share this export?", f"Publish the classic library in:\n{path}\n\n"
            f"Over {selected.label}. Decks on the wired network can browse and load the export. "
            "Proceed only on a dedicated DJ network.", parent=self.root
        ):
            return

        self.cancel_start.clear()

        def start_checked():
            report, _ = doctor(self.helpers, path)
            if not report["classic_inspected"] or report["counts"]["errors"]:
                raise ValueError("The classic export has blocking findings. Open Check USB export for details.")
            check_selected(self.helpers, selected)
            if self.cancel_start.is_set():
                raise ValueError("Sharing was cancelled.")
            return Share(self.helpers, selected, path)

        def done(share):
            self.share = share
            if self.closing:
                self.stop()
        self.last_log = None
        self.display(self.share_output, "")
        self.share_status.set("Checking the classic export before starting…")
        self.submit(self.share_status, start_checked, done)

    def stop(self):
        if self.share is not None:
            self.share.stop()
            self.share_status.set("Stopping: waiting for the helper to eject the media…")
            self.sync_controls()

    def close(self):
        self.closing = True
        self.cancel_start.set()
        if self.share is not None:
            self.stop()
        if self.job is not None:
            self.job[1].set("Finishing the current operation before closing…")
        self.sync_controls()

    def poll(self):
        if self.job is not None:
            future, status, done = self.job
            if future.done():
                self.job = None
                try:
                    done(future.result())
                except Exception as error:
                    status.set(clean(error) or type(error).__name__)
                self.sync_controls()
        if self.share is not None:
            share = self.share
            finished = share.tick()
            # Snapshot the bounded deque rather than iterating it while a
            # background reader may be changing it.
            log = tuple(share.log.copy())
            if log != self.last_log:
                self.display(self.share_output, "\n".join(log))
                self.last_log = log
            if finished:
                if share.ejected and share.proc.returncode == 0 and not share.forced:
                    self.share_status.set("Media ejected. Sharing is off.")
                elif not share.ready and not share.forced:
                    self.share_status.set("The helper stopped before sharing became ready. Check its log.")
                else:
                    self.share_status.set("Sharing stopped without a clean eject. Check the helper log.")
                self.share = None
                self.sync_controls()
            elif not share.stopping:
                self.share_status.set("Sharing. Press LINK on your deck and choose this source." if share.ready
                                      else "Waiting for Prolink to start sharing…")
        if self.closing and self.job is None and self.share is None:
            self.pool.shutdown(wait=False)
            self.root.destroy()
        else:
            self.root.after(80, self.poll)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--helper-dir", type=Path, help="Source checkout only: directory with built CLI helpers")
    tests = parser.add_mutually_exclusive_group()
    tests.add_argument("--self-test", action="store_true", help="Verify bundled helper identities without display")
    tests.add_argument("--smoke-test", action="store_true", help="Check helper and launch the UI without LINK traffic")
    args = parser.parse_args()
    try:
        helpers = Helpers(args.helper_dir)
        helpers.validate()
        if args.self_test:
            return 0
        root = tk.Tk()
        if args.smoke_test:
            root.withdraw()
        app = Desktop(root, helpers)
        if args.smoke_test:
            parse_adapters(capture((helpers.live, "interfaces", "--json")))
            with tempfile.TemporaryDirectory(prefix="prolink desktop smoke ") as fixture:
                report, _ = doctor(helpers, Path(fixture))
                if report["classic_inspected"] or report["counts"]["errors"] != 1:
                    raise ValueError("The offline helper did not report the missing test catalog.")
            root.update_idletasks()
            assert app.share is None and app.job is None
            app.close()
        root.mainloop()
        return 0
    except (OSError, ValueError, tk.TclError, TimeoutError, subprocess.TimeoutExpired) as error:
        if args.self_test or args.smoke_test or sys.stderr is not None:
            if sys.stderr is not None:
                print(clean(error), file=sys.stderr)
        else:
            messagebox.showerror("Prolink could not start", clean(error))
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
