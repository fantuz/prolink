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
EJECT_TIMEOUT = re.compile(
    rb"sharing stopped; waiting for deck eject timed out \(pending mounts: ([1-9][0-9]{0,4})\)"
)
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
    return parse_decks(raw)


def parse_decks(raw):
    rows = []
    seen = set()
    entries = envelope(raw, "devices")
    if len(entries) > 512:
        raise ValueError("Too many LINK device rows.")
    for row in entries:
        if (not isinstance(row, dict) or type(row.get("number")) is not int
                or not 1 <= row["number"] <= 255 or not isinstance(row.get("name"), str)
                or not isinstance(row.get("mac"), str)):
            raise ValueError("Unexpected device entry.")
        mac = row["mac"].lower()
        if not re.fullmatch(r"(?:[0-9a-f]{2}:){5}[0-9a-f]{2}", mac) or mac in seen:
            raise ValueError("Invalid or duplicate LINK device identity.")
        seen.add(mac)
        rows.append((row["number"], clean(row["name"], 120), str(ipaddress.IPv4Address(row["address"])), mac))
    return sorted(rows)


class DeckMonitor:
    """Bounded passive snapshots from one persistent helper/socket."""
    def __init__(self, helpers, selected):
        self.proc = spawn((helpers.live, "--interface", selected.name,
                           "devices", "--watch", "--json", "--stop-on-stdin-eof"), owner=True)
        self.error_log = deque(maxlen=4)
        self.snapshot = None
        self.invalid = False
        self.requested = False
        self.stopping = False
        self.stale = False
        self.started = time.monotonic()
        self.deadline = self.started + 8
        self.readers = [
            threading.Thread(target=self.read_rows, daemon=True),
            threading.Thread(target=self.read_errors, daemon=True),
        ]
        for reader in self.readers:
            reader.start()

    def read_rows(self):
        with self.proc.stdout as pipe:
            while line := pipe.readline(128 * 1024):
                try:
                    if not line.endswith(b"\n"):
                        raise ValueError("Incomplete LINK snapshot.")
                    rows = parse_decks(line)
                except (ValueError, KeyError, TypeError, RecursionError):
                    self.invalid = True
                    break
                self.snapshot = (time.monotonic(), rows)

    def read_errors(self):
        with self.proc.stderr as pipe:
            while line := pipe.readline(2048):
                self.error_log.append(clean(line.decode("utf-8", "replace").strip()))

    def stop(self, requested=True):
        if self.stopping:
            return
        self.requested = requested
        self.stopping = True
        self.deadline = time.monotonic() + 3
        self.proc.stdin.close()

    def tick(self):
        if self.proc.poll() is None:
            now = time.monotonic()
            if self.stopping and now > self.deadline:
                self.proc.kill()
            elif not self.stopping:
                last = self.snapshot[0] if self.snapshot else self.started
                if self.invalid or now - last > 8:
                    self.stale = not self.invalid
                    self.stop(requested=False)
        if self.proc.poll() is not None and not any(reader.is_alive() for reader in self.readers):
            self.proc.stdin.close()
            return True
        return False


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


def share_args(helpers, selected, root, preferred=None, cdj3000=False):
    argv = [helpers.live, "--interface", selected.name, "serve", "--usb", root, "--stop-on-stdin-eof"]
    if preferred is not None:
        if preferred not in ("1", "2", "3", "4"):
            raise ValueError("Use Auto or a preferred player number from 1 to 4.")
        argv.extend(("--number", preferred))
    if cdj3000:
        argv.extend(("--generation", "0x64"))
    return argv


class Share:
    """One owned helper. EOF requests graceful eject, even if the GUI dies."""
    def __init__(self, helpers, selected, root, preferred=None, cdj3000=False):
        self.proc = spawn(share_args(helpers, selected, root, preferred, cdj3000), owner=True)
        self.number = None
        self.log = deque(maxlen=MAX_LOG_LINES)
        self.ready = False
        self.ejected = False
        self.mounts_pending = None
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
                if trusted and (number := re.fullmatch(rb"announcing as device ([1-4])", line)):
                    self.number = number[1].decode("ascii")
                if trusted and line == READY:
                    self.ready = True
                if trusted and line == EJECTED:
                    self.ejected = True
                if trusted and (timeout := EJECT_TIMEOUT.fullmatch(line)):
                    self.mounts_pending = int(timeout[1])
                self.log.append(clean(line.decode("utf-8", "replace")))

    def finished_status(self):
        if self.mounts_pending is not None and not self.forced:
            return "Sharing stopped before all decks released the export. Check the decks before unplugging."
        if self.ejected and self.proc.returncode == 0 and not self.forced:
            return "Media ejected. Sharing is off."
        if not self.ready and not self.forced:
            return "The helper stopped before sharing became ready. Check its log."
        return "Sharing stopped without a clean eject. Check the helper log."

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
        self.job = self.share = self.monitor = self.last_report = None
        self.closing = False
        self.last_log = None
        self.cancel_start = threading.Event()
        self.rows = []
        self.deck_rows = []
        self.preferred = tk.StringVar(value="Auto")
        self.cdj3000 = tk.BooleanVar()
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
        discover_buttons = ttk.Frame(lan)
        discover_buttons.pack(anchor="w")
        self.scan_button = ttk.Button(discover_buttons, text="Scan once", command=self.scan)
        self.scan_button.pack(side="left")
        self.monitor_button = ttk.Button(discover_buttons, text="Monitor decks", command=self.start_monitor)
        self.monitor_button.pack(side="left", padx=6)
        self.stop_monitor_button = ttk.Button(discover_buttons, text="Stop listening", command=self.stop_monitor)
        self.stop_monitor_button.pack(side="left")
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
        options = ttk.Frame(share)
        options.pack(anchor="w", pady=(8, 0))
        ttk.Label(options, text="Preferred player:").pack(side="left")
        self.number_picker = ttk.Combobox(options, textvariable=self.preferred, values=("Auto", "1", "2", "3", "4"),
                                          width=6, state="readonly")
        self.number_picker.pack(side="left", padx=8)
        self.generation_toggle = ttk.Checkbutton(
            options, text="CDJ-3000 players numbered 5 or 6", variable=self.cdj3000)
        self.generation_toggle.pack(side="left")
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
        network_free = free and self.share is None and self.monitor is None
        self.selector.configure(state="readonly" if network_free and self.rows else "disabled")
        self.refresh_button.configure(state="normal" if network_free else "disabled")
        self.scan_button.configure(state="normal" if network_free and self.selected() else "disabled")
        self.monitor_button.configure(state="normal" if network_free and self.selected() else "disabled")
        self.stop_monitor_button.configure(state="normal" if self.monitor and not self.monitor.stopping else "disabled")
        self.number_picker.configure(state="readonly" if network_free else "disabled")
        self.generation_toggle.configure(state="normal" if network_free else "disabled")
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
        self.display_decks([])
        self.lan_status.set("Ready to listen. Prolink will send no discovery packets.")
        self.sync_controls()

    def refresh(self):
        self.rows = []
        self.adapter.set("")
        self.display_decks([])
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
        self.display_decks([])
        self.lan_status.set(f"Listening on {selected.label} for {SCAN_SECONDS} seconds. Nothing is sent.")

        def done(rows):
            self.display_decks(rows)
            self.lan_status.set(f"Found {len(rows)} LINK device(s)." if rows else
                                "No decks seen. Check deck power, cable and switch, then try again.")
        self.submit(self.lan_status, lambda: discover(self.helpers, selected), done)

    def display_decks(self, rows):
        if rows == self.deck_rows:
            return
        selected = set(self.deck_list.selection())
        self.deck_rows = rows
        self.deck_list.delete(*self.deck_list.get_children())
        for row in rows:
            self.deck_list.insert("", "end", iid=row[3], values=row)
        self.deck_list.selection_set([row[3] for row in rows if row[3] in selected])

    def start_monitor(self):
        selected = self.selected()
        if not selected:
            return
        self.display_decks([])
        self.cancel_start.clear()
        self.lan_status.set(f"Starting a listen-only monitor on {selected.label}…")

        def start_checked():
            check_selected(self.helpers, selected)
            if self.cancel_start.is_set():
                raise ValueError("Listening was cancelled.")
            return DeckMonitor(self.helpers, selected)

        def done(monitor):
            self.monitor = monitor
            if self.closing:
                self.stop_monitor()

        self.submit(self.lan_status, start_checked, done)

    def stop_monitor(self):
        if self.monitor:
            self.monitor.stop()
            self.lan_status.set("Stopping listen-only monitor…")
            self.sync_controls()

    def poll_monitor(self):
        monitor = self.monitor
        if monitor is None:
            return
        if monitor.tick():
            self.display_decks([])
            if monitor.invalid or monitor.stale:
                self.lan_status.set("Device updates ended or were invalid. Refresh adapters and try again.")
            elif monitor.requested:
                self.lan_status.set("Not listening. Previous device results cleared.")
            else:
                diagnostics = next((line for line in reversed(monitor.error_log)
                                    if line.startswith("error:")), "")
                self.lan_status.set(diagnostics or "The monitor exited. Check the cable and refresh adapters.")
            self.monitor = None
            self.sync_controls()
        elif not monitor.stopping and monitor.snapshot:
            _, rows = monitor.snapshot
            self.display_decks(rows)
            status = (f"Listening only · {len(rows)} LINK device(s) online." if rows else
                      "Listening only · no decks seen yet. Check deck power, cable and switch.")
            if self.lan_status.get() != status:
                self.lan_status.set(status)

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
        preferred = None if self.preferred.get() == "Auto" else self.preferred.get()
        cdj3000 = self.cdj3000.get()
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
            return Share(self.helpers, selected, path, preferred, cdj3000)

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
        if self.monitor is not None:
            self.stop_monitor()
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
        self.poll_monitor()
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
                self.share_status.set(share.finished_status())
                self.share = None
                self.sync_controls()
            elif not share.stopping:
                identity = f" as player {share.number}" if share.number else ""
                self.share_status.set(f"Sharing{identity}. Press LINK on your deck and choose this source." if share.ready
                                      else "Waiting for Prolink to start sharing…")
        if self.closing and self.job is None and self.share is None and self.monitor is None:
            self.pool.shutdown(wait=False)
            self.root.destroy()
        else:
            self.root.after(80, self.poll)



def test_deck(helpers, path, selection=()):
    if path is not None and not (path / "PIONEER" / "rekordbox" / "export.pdb").is_file():
        raise ValueError("Choose the folder containing PIONEER/rekordbox/export.pdb.")
    source = ("--demo",) if path is None else ("--", path)
    raw = capture((helpers.live, "test-deck", *selection, *source), 32)
    report = json.loads(raw)
    for key in ("menus", "rows"):
        rows = envelope(raw, key)
        if len(rows) > 500 or any(
            not isinstance(row, dict) or type(row.get("id")) is not int
            or not 0 <= row["id"] < 2**32 or not isinstance(row.get("title"), str)
            or row.get("kind") not in ("menu", "folder", "playlist", "track")
            for row in rows
        ):
            raise ValueError("Unexpected test deck menu.")
    total = report.get("entries_returned_by_server")
    if report.get("demo", False) is not (path is None):
        raise ValueError("The test deck reported a different source.")
    if report.get("mode") != "loopback" or type(total) is not int or total < len(report["rows"]):
        raise ValueError("Unexpected test deck report.")
    loaded = report.get("load")
    if loaded is not None:
        if (not isinstance(loaded, dict)
                or any(not isinstance(loaded.get(key), str) for key in ("title", "artist"))
                or any(type(loaded.get(key)) is not int or loaded[key] < 0
                       for key in ("size", "cue_response_bytes", "beat_grid_response_bytes"))
                or not isinstance(loaded.get("reads"), list) or not 1 <= len(loaded["reads"]) <= 3
                or any(not isinstance(row, dict)
                       or type(row.get("offset")) is not int or row["offset"] < 0
                       or type(row.get("bytes")) is not int or not 1 <= row["bytes"] <= 4096
                       or row["offset"] + row["bytes"] > loaded["size"]
                       for row in loaded["reads"])):
            raise ValueError("Unexpected test deck audio report.")
    if (loaded is not None) != (bool(selection) and selection[0] == "--track"):
        raise ValueError("The test deck did not report the requested operation.")
    return report


class TestDeck:
    def __init__(self, root, helpers):
        self.root, self.helpers = root, helpers
        self.path = tk.StringVar(root)
        self.search = tk.StringVar(root)
        self.demo = False
        self.status = tk.StringVar(root, "Choose a classic USB export folder or try the built-in demo.")
        self.pool = ThreadPoolExecutor(max_workers=1, thread_name_prefix="prolink-test-deck")
        self.future = None
        self.rows = []
        self.closing = False
        root.title(f"Prolink Desktop {helpers.version} | Test Deck")
        root.minsize(610, 510)
        root.geometry("820x680")
        root.protocol("WM_DELETE_WINDOW", self.close)
        panel = ttk.Frame(root, padding=18)
        panel.pack(fill="both", expand=True)
        ttk.Label(panel, text="Test Deck", font=("TkDefaultFont", 16, "bold")).pack(anchor="w")
        ttk.Label(
            panel, wraplength=560,
            text="Browse a read-only USB share using Prolink's real server and client. "
                 "This runs only on this PC. Nothing is announced to physical decks.",
        ).pack(anchor="w", pady=(5, 10))
        picker = ttk.Frame(panel)
        picker.pack(fill="x")
        self.path_entry = ttk.Entry(picker, textvariable=self.path)
        self.path_entry.pack(side="left", fill="x", expand=True)
        self.choose_button = ttk.Button(picker, text="Choose export…", command=self.choose)
        self.choose_button.pack(side="left", padx=(8, 0))
        self.demo_button = ttk.Button(picker, text="Try demo", command=self.try_demo)
        self.demo_button.pack(side="left", padx=(8, 0))
        actions = ttk.Frame(panel)
        actions.pack(fill="x", pady=8)
        self.tracks_button = ttk.Button(actions, text="Tracks", command=self.submit)
        self.tracks_button.pack(side="left")
        self.playlists_button = ttk.Button(actions, text="Playlists", command=lambda: self.submit("--folder", "0"))
        self.playlists_button.pack(side="left", padx=6)
        self.search_entry = ttk.Entry(actions, textvariable=self.search, width=21)
        self.search_entry.pack(side="left", padx=(12, 4))
        self.search_entry.bind("<Return>", lambda _event: self.find())
        self.find_button = ttk.Button(actions, text="Find track titles", command=self.find)
        self.find_button.pack(side="left")
        self.open_button = ttk.Button(actions, text="Open / test load", command=self.open_selected)
        self.open_button.pack(side="right")
        body = ttk.Frame(panel)
        body.pack(fill="both", expand=True)
        self.listing = ttk.Treeview(body, columns=("kind", "name", "id"), show="headings", selectmode="browse",
                                    height=10)
        for col, title, width in (("kind", "Type", 80), ("name", "Title", 380), ("id", "ID", 70)):
            self.listing.heading(col, text=title)
            self.listing.column(col, width=width, stretch=col == "name")
        bar = ttk.Scrollbar(body, orient="vertical", command=self.listing.yview)
        self.listing.configure(yscrollcommand=bar.set)
        bar.pack(side="right", fill="y")
        self.listing.pack(side="left", fill="both", expand=True)
        self.listing.bind("<<TreeviewSelect>>", lambda _event: self.sync())
        self.listing.bind("<Double-1>", lambda _event: self.open_selected())
        self.listing.bind("<Return>", lambda _event: self.open_selected())
        ttk.Label(panel, textvariable=self.status, wraplength=595).pack(anchor="w", pady=(8, 0))
        self.output = Desktop.text_area(panel)
        self.output.configure(height=6)
        self.path.trace_add("write", self.path_changed)
        self.sync()
        root.after(80, self.poll)

    def path_changed(self, *_):
        self.demo = False
        self.rows = []
        self.listing.delete(*self.listing.get_children())
        Desktop.display(self.output, "")
        self.status.set("Choose Tracks or Playlists to open this export." if self.path.get().strip()
                        else "Choose a classic USB export folder or try the built-in demo.")
        self.sync()

    def try_demo(self):
        if self.closing or self.future is not None:
            return
        self.path.set("")
        self.search.set("")
        self.demo = True
        self.submit()

    def choose(self):
        path = filedialog.askdirectory(parent=self.root, title="Choose the folder containing PIONEER")
        if path:
            self.path.set(path)
            self.submit()

    def find(self):
        query = self.search.get().strip()
        if query:
            self.submit("--search=" + query[:256])

    def selected(self):
        selection = self.listing.selection()
        if selection:
            return self.rows[int(selection[0])]
        return None

    def open_selected(self):
        row = self.selected()
        if row:
            self.submit({"folder": "--folder", "playlist": "--playlist", "track": "--track"}[row["kind"]],
                        str(row["id"]))

    def sync(self):
        idle = not self.closing and self.future is None
        loaded = idle and (self.demo or bool(self.path.get().strip()))
        for control in (self.path_entry, self.choose_button, self.demo_button):
            control.configure(state="normal" if idle else "disabled")
        for control in (self.tracks_button, self.playlists_button, self.search_entry, self.find_button):
            control.configure(state="normal" if loaded else "disabled")
        self.open_button.configure(state="normal" if loaded and self.selected() else "disabled")

    def submit(self, *args):
        path = self.path.get().strip()
        if (not self.demo and not path) or self.future is not None or self.closing:
            return
        self.status.set("Running a private loopback request…")
        Desktop.display(self.output, "")
        self.future = self.pool.submit(test_deck, self.helpers, None if self.demo else Path(path), args)
        self.sync()

    def show_report(self, report):
        loaded = report["load"]
        prefix = "Demo · synthetic tracks · " if self.demo else ""
        if loaded is None:
            self.listing.delete(*self.listing.get_children())
            self.rows = report["rows"]
            for i, row in enumerate(self.rows):
                self.listing.insert("", "end", iid=str(i), values=(row["kind"].title(), clean(row["title"]), row["id"]))
            total = report["entries_returned_by_server"]
            self.status.set(f"{prefix}Server returned {total:,} entries; showing {len(self.rows):,}.")
            Desktop.display(self.output, "Deck menus: " + ", ".join(clean(row["title"]) for row in report["menus"]))
        else:
            self.status.set(prefix + "Audio ranges received. Playback and hardware still need testing.")
            samples = ", ".join(f'{row["bytes"]:,} bytes at {row["offset"]:,}' for row in loaded["reads"])
            Desktop.display(
                self.output, f'{clean(loaded["title"])} · {clean(loaded["artist"])}\n'
                f'Audio file: {loaded["size"]:,} bytes\nNFS reads: {samples}\n'
                f'DB responses: {loaded["cue_response_bytes"]:,} cue bytes, '
                f'{loaded["beat_grid_response_bytes"]:,} beat-grid bytes (not decoded)',
            )

    def poll(self):
        if self.future is not None and self.future.done():
            future, self.future = self.future, None
            if not self.closing:
                try:
                    self.show_report(future.result())
                except (OSError, ValueError, TimeoutError, subprocess.TimeoutExpired) as error:
                    self.status.set(clean(error) or type(error).__name__)
                self.sync()
        if self.closing and self.future is None:
            self.pool.shutdown(wait=False)
            self.root.destroy()
        else:
            self.root.after(80, self.poll)

    def close(self):
        self.closing = True
        self.status.set("Closing after the current helper exits…")
        self.sync()


class VirtualCdjSession:
    """Own a bounded local helper. Only its versioned stdout events carry results."""

    SECONDS = 45

    def __init__(self, helpers, root_count):
        self.root_count = root_count
        self.started = self.invalid = self.stopping = self.timed_out = False
        self.result = None
        argv = (helpers.live, "virtual-cdj", "--seconds", str(self.SECONDS), "--stop-on-stdin-eof")
        if root_count:
            argv += ("--root-count",)
        self.proc = spawn(argv, owner=True)
        self.deadline = time.monotonic() + self.SECONDS + 3
        self.readers = [threading.Thread(target=self.read_events, daemon=True),
                        threading.Thread(target=self.drain_errors, daemon=True)]
        for reader in self.readers:
            reader.start()

    def read_events(self):
        with self.proc.stdout as pipe:
            try:
                while line := pipe.readline(512):
                    if not line.endswith(b"\n"):
                        raise ValueError
                    row = json.loads(line)
                    if (not isinstance(row, dict) or type(row.get("schema_version")) is not int
                            or row["schema_version"] != 1):
                        raise ValueError
                    if not self.started and row == {"schema_version": 1, "event": "started"}:
                        self.started = True
                    elif (self.started and self.root_count and self.result is None
                          and set(row) == {"schema_version", "event", "server", "categories"}
                          and row["event"] == "linked" and type(row["server"]) is int
                          and 1 <= row["server"] <= 255 and type(row["categories"]) is int
                          and 0 <= row["categories"] <= 1_000_000):
                        self.result = row["server"], row["categories"]
                    else:
                        raise ValueError
            except (OSError, ValueError, RecursionError):
                self.invalid = True

    def drain_errors(self):
        # The helper repeats the network warning here. Never interpret stderr as a result.
        with self.proc.stderr as pipe:
            while pipe.read1(4096):
                pass

    def stop(self):
        if not self.stopping:
            self.stopping = True
            self.deadline = time.monotonic() + 3
            self.proc.stdin.close()

    def tick(self):
        if self.proc.poll() is None:
            if time.monotonic() > self.deadline:
                self.timed_out = True
                if self.stopping:
                    self.proc.kill()
                else:
                    self.stop()
            elif self.invalid:
                self.stop()
        if self.proc.poll() is not None and not any(reader.is_alive() for reader in self.readers):
            self.proc.stdin.close()
            return True
        return False

    def status(self, finished):
        if self.invalid:
            return "Unexpected helper output. Check that your Desktop package is complete."
        if self.timed_out:
            return "The helper did not stop in time. Check LINK in rekordbox."
        if self.stopping and not finished:
            return "Stopping Virtual CDJ…"
        if finished and (self.proc.returncode or (not self.started and not self.stopping)):
            return "The check failed. Verify that rekordbox is in EXPORT mode and try again."
        if self.result is not None:
            server, count = self.result
            prefix = "Stopped. " if finished else "Player 2 active. "
            return f"{prefix}Server {server} returned {count} top-level categories."
        if finished:
            return ("Stopped without a category count." if self.root_count else
                    "Virtual CDJ stopped. No library requests were made.")
        if not self.started:
            return "Starting Virtual CDJ…"
        return ("Player 2 active. Waiting for LINK in rekordbox…" if self.root_count else
                "Player 2 active. Look for LINK in rekordbox. No library requests.")


class VirtualCdj:
    def __init__(self, root, helpers):
        self.root, self.helpers = root, helpers
        self.session = None
        self.closing = False
        self.root_count = tk.BooleanVar(root, False)
        self.status = tk.StringVar(root, "Idle. Nothing is being sent.")
        root.title(f"Prolink Desktop {helpers.version} | Virtual CDJ")
        root.minsize(585, 430)
        root.geometry("640x465")
        root.protocol("WM_DELETE_WINDOW", self.close)
        panel = ttk.Frame(root, padding=22)
        panel.pack(fill="both", expand=True)
        ttk.Label(panel, text="Virtual CDJ · Experimental", font=("TkDefaultFont", 16, "bold")).pack(anchor="w")
        ttk.Label(panel, wraplength=515, text=(
            "Open rekordbox in EXPORT mode on this computer. Start the simulator, then look for LINK. "
            "Prolink sends idle player 2 packets to 127.0.0.1 for up to 45 seconds."
        )).pack(anchor="w", pady=(8, 14))
        warning = ttk.LabelFrame(panel, text="Before you start", padding=12)
        warning.pack(fill="x")
        ttk.Label(warning, wraplength=490, text=(
            "rekordbox can share your collection on all network interfaces. Use an isolated network "
            "and a disposable library. Disconnect LINK manually in rekordbox when finished, "
            "even if the simulator has stopped."
        )).pack(anchor="w")
        self.toggle = ttk.Checkbutton(panel, text="Count top-level categories once after I enable LINK",
                                      variable=self.root_count)
        self.toggle.pack(anchor="w", pady=(16, 4))
        ttk.Label(panel, wraplength=515, text=(
            "Leave unchecked to skip library requests. The count opens no playlists or tracks."
        )).pack(anchor="w")
        buttons = ttk.Frame(panel)
        buttons.pack(anchor="w", pady=14)
        self.start_button = ttk.Button(buttons, text="Start Virtual CDJ", command=self.start)
        self.start_button.pack(side="left")
        self.stop_button = ttk.Button(buttons, text="Stop", command=self.stop, state="disabled")
        self.stop_button.pack(side="left", padx=8)
        ttk.Label(panel, textvariable=self.status, wraplength=515).pack(anchor="w")

    def start(self):
        if self.closing or self.session is not None:
            return
        try:
            self.session = VirtualCdjSession(self.helpers, self.root_count.get())
        except OSError as error:
            self.status.set(clean(error))
            return
        self.start_button.configure(state="disabled")
        self.toggle.configure(state="disabled")
        self.stop_button.configure(state="normal")
        self.poll()

    def stop(self):
        if self.session is not None:
            self.session.stop()
            self.stop_button.configure(state="disabled")

    def close(self):
        self.closing = True
        if self.session is None:
            self.root.destroy()
        else:
            self.stop()

    def poll(self):
        finished = self.session.tick()
        self.status.set(self.session.status(finished))
        if not finished:
            self.root.after(80, self.poll)
            return
        self.session = None
        if self.closing:
            self.root.destroy()
            return
        self.root_count.set(False)
        self.stop_button.configure(state="disabled")
        self.start_button.configure(state="normal")
        self.toggle.configure(state="normal")


class RolePicker:
    def __init__(self, root, helpers):
        self.root, self.helpers = root, helpers
        self.app = None
        root.title(f"Prolink Desktop {helpers.version}")
        root.geometry("570x370")
        root.minsize(485, 355)
        self.panel = ttk.Frame(root, padding=24)
        self.panel.pack(fill="both", expand=True)
        ttk.Label(self.panel, text="Choose a Prolink role", font=("TkDefaultFont", 16, "bold")).pack(anchor="w")
        for label, info, mode in (
            ("Share / Monitor", "Find decks, check an export, or share to a dedicated wired DJ network.", "share"),
            ("Test Deck", "Test an export with a simulated client on this computer only.", "test-deck"),
            ("Virtual CDJ", "Try LINK with rekordbox on this computer. Experimental.", "virtual-cdj"),
        ):
            ttk.Button(self.panel, text=label, command=lambda role=mode: self.select(role)).pack(anchor="w", pady=(12, 2))
            ttk.Label(self.panel, text=info, wraplength=430).pack(anchor="w")

    def select(self, role):
        self.panel.destroy()
        roles = {"share": Desktop, "test-deck": TestDeck, "virtual-cdj": VirtualCdj}
        self.app = roles[role](self.root, self.helpers)
        return self.app


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--helper-dir", type=Path, help="Source checkout only: directory with built CLI helpers")
    parser.add_argument("--role", choices=("share", "test-deck", "virtual-cdj"),
                        help="Open a role without the startup chooser")
    tests = parser.add_mutually_exclusive_group()
    tests.add_argument("--self-test", action="store_true", help="Verify bundled helper identities without display")
    tests.add_argument("--smoke-test", action="store_true", help="Check helper and launch the UI without LINK traffic")
    parser.add_argument("--smoke-result", type=Path, help="Exclusive result file for the packaged smoke test")
    args = parser.parse_args()
    if args.smoke_result and not args.smoke_test:
        parser.error("--smoke-result requires --smoke-test")
    try:
        helpers = Helpers(args.helper_dir)
        helpers.validate()
        if args.self_test:
            return 0
        root = tk.Tk()
        if args.smoke_test:
            root.withdraw()
        picker = RolePicker(root, helpers)
        if args.smoke_test:
            # Test both the normal startup step and the pre-existing Share / Monitor mode.
            if picker.app is not None or not picker.panel.winfo_exists():
                raise ValueError("The startup role chooser did not load.")
            app = picker.select("share")
            virtual = VirtualCdj(tk.Toplevel(root), helpers)
            if (virtual.session is not None or virtual.root_count.get()
                    or not virtual.stop_button.instate(["disabled"])
                    or virtual.start_button.instate(["disabled"])):
                raise ValueError("Virtual CDJ did not launch in its idle state.")
            virtual.close()
            preview = tk.Toplevel(root)
            test_role = TestDeck(preview, helpers)
            if test_role.future is not None or test_role.rows or not test_role.open_button.instate(["disabled"]):
                raise ValueError("Test Deck did not launch in its idle state.")

            def wait_for_probe():
                deadline = time.monotonic() + 12
                while test_role.future is not None and time.monotonic() < deadline:
                    root.update()
                    time.sleep(0.02)
                if test_role.future is not None:
                    raise ValueError("Test Deck did not finish its loopback request.")

            test_role.demo_button.invoke()
            wait_for_probe()
            if not test_role.demo or len(test_role.rows) != 3:
                raise ValueError("The built-in demo did not load: " + test_role.status.get())
            test_role.listing.selection_set("0")
            root.update()
            test_role.open_button.invoke()
            wait_for_probe()
            if "NFS reads" not in test_role.output.get("1.0", "end"):
                raise ValueError("The demo track did not load: " + test_role.status.get())
            with tempfile.TemporaryDirectory(prefix="prolink test deck ") as fixture:
                fixture_root = Path(fixture)
                catalog = fixture_root / "PIONEER" / "rekordbox"
                catalog.mkdir(parents=True)
                # A classic export with an empty table directory, no music needed.
                (catalog / "export.pdb").write_bytes(bytes.fromhex("00 00 00 00 00 10 00 00 01 00 00 00")
                                                     + bytes(4096 - 12))
                test_role.path.set(str(fixture_root))
                if test_role.demo or test_role.rows or test_role.selected():
                    raise ValueError("The export retained demo data.")
                test_role.tracks_button.invoke()
                wait_for_probe()
                if test_role.status.get() != "Server returned 0 entries; showing 0.":
                    raise ValueError("Test Deck could not browse the synthetic export: " + test_role.status.get())
            test_role.close()
        elif args.role:
            picker.select(args.role)
        if args.smoke_test:
            parse_adapters(capture((helpers.live, "interfaces", "--json")))
            with tempfile.TemporaryDirectory(prefix="prolink desktop smoke ") as fixture:
                report, _ = doctor(helpers, Path(fixture))
                if report["classic_inspected"] or report["counts"]["errors"] != 1:
                    raise ValueError("The offline helper did not report the missing test catalog.")
            root.deiconify()
            deadline = time.monotonic() + 2
            while not root.winfo_viewable() and time.monotonic() < deadline:
                root.update()
                time.sleep(0.02)
            if not root.winfo_viewable() or app.share or app.monitor or app.job:
                raise ValueError("Desktop window or offline-at-launch invariant failed.")
            app.close()
        root.mainloop()
        if args.smoke_result:
            with args.smoke_result.open("x", encoding="utf-8", newline="\n") as result:
                result.write("PROLINK DESKTOP SMOKE OK\n")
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
