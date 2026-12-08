#!/usr/bin/env python3
# SPDX-License-Identifier: GPL-3.0-only
"""Validate and compare manually recorded CDJ observations. No network I/O."""

import argparse
import json
from pathlib import Path
import re
import statistics
import sys

OPERATIONS = ("browse", "load", "seek", "reconnect", "eject")
PREREQUISITES = ("isolated_wired_lan", "disposable_export", "other_adapter_unreachable")
SYSTEMS = ("linux", "macos", "windows")
MIN_SAMPLES = 5
MAX_SAMPLES = 1000
MAX_DOCUMENT_BYTES = 2 * 1024 * 1024
TIMEOUT_MS = 30_000
SCHEMA_VERSION = 1


def require(condition, message):
    if not condition:
        raise ValueError(message)


def nonblank(value):
    return isinstance(value, str) and bool(value.strip())


def object_with(value, keys, label):
    require(isinstance(value, dict) and set(value) == set(keys), f"Invalid {label}")
    return value


def validate(data):
    object_with(
        data,
        (
            "schema_version", "kind", "source_commit", "fixture_sha256",
            "deck_model", "deck_firmware", "scenario", "os", "os_version",
            "arch", "prerequisites", "operations",
        ),
        "run fields",
    )
    require(type(data["schema_version"]) is int and data["schema_version"] == SCHEMA_VERSION,
            "Unsupported schema version")
    require(data["kind"] in ("hardware", "synthetic"), "Invalid measurement kind")
    require(data["os"] in SYSTEMS, "Invalid OS")
    for name in ("deck_model", "deck_firmware", "scenario", "os_version", "arch"):
        require(nonblank(data[name]), f"Missing {name}")
    for name, length in (("source_commit", 40), ("fixture_sha256", 64)):
        require(isinstance(data[name], str)
                and re.fullmatch(rf"[0-9a-f]{{{length}}}", data[name]) is not None,
                f"Invalid {name}")
    prereqs = object_with(data["prerequisites"], PREREQUISITES, "prerequisites")
    for key, value in prereqs.items():
        require(type(value) is bool, f"{key}: expected a boolean")
    operations = object_with(data["operations"], OPERATIONS, "operations")
    for operation, samples in operations.items():
        require(isinstance(samples, list) and len(samples) <= MAX_SAMPLES,
                f"{operation}: expected an array (at most {MAX_SAMPLES} samples)")
        for index, sample in enumerate(samples, 1):
            name = f"{operation} sample #{index}"
            object_with(sample, ("outcome", "ms"), name)
            ms = sample["ms"]
            require(type(ms) is int and 0 < ms <= TIMEOUT_MS,
                    f"{name}: expected elapsed ms in 1..{TIMEOUT_MS}")
            require(sample["outcome"] in ("ok", "timeout", "failed"), f"{name}: invalid outcome")
            require((sample["outcome"] == "timeout") == (ms == TIMEOUT_MS),
                    f"{name}: use {TIMEOUT_MS} ms only for timeout")
    return data


def read_run(path):
    with path.open("rb") as file:
        document = file.read(MAX_DOCUMENT_BYTES + 1)
    require(len(document) <= MAX_DOCUMENT_BYTES, f"{path}: run record too large")
    return validate(json.loads(document))


def summarize(run):
    results = {}
    for operation, samples in run["operations"].items():
        times = [sample["ms"] for sample in samples if sample["outcome"] == "ok"]
        results[operation] = {
            "attempts": len(samples),
            "ok": len(times),
            "failed": sum(sample["outcome"] == "failed" for sample in samples),
            "timeouts": sum(sample["outcome"] == "timeout" for sample in samples),
            "median_ms": statistics.median(times) if times else None,
            "worst_ok_ms": max(times) if times else None,
        }
    return results


def compare(runs):
    first = runs[0]
    matched = ("kind", "source_commit", "fixture_sha256", "deck_model", "deck_firmware",
               "scenario", "arch")
    for run in runs[1:]:
        for key in matched:
            require(run[key] == first[key], f"Incomparable runs: different {key}")
    require(len({run["os"] for run in runs}) == len(runs), "Duplicate OS in comparison")
    reference = summarize(first)
    ready = True
    platforms = []
    for run in runs:
        summary = summarize(run)
        incomplete = [key for key, confirmed in run["prerequisites"].items() if not confirmed]
        failed = [name for name, stat in summary.items()
                  if stat["ok"] < MIN_SAMPLES or stat["ok"] != stat["attempts"]]
        eligible = not incomplete and not failed
        ready &= eligible
        for name, stat in summary.items():
            baseline = reference[name]
            evidence_ok = (
                eligible and all(first["prerequisites"].values())
                and baseline["ok"] >= MIN_SAMPLES
                and baseline["ok"] == baseline["attempts"]
            )
            stat["median_delta_ms"] = (
                stat["median_ms"] - baseline["median_ms"] if evidence_ok else None
            )
        platforms.append({
            "os": run["os"],
            "os_version": run["os_version"],
            "unconfirmed_prerequisites": incomplete,
            "incomplete_or_failed_operations": failed,
            "operations": summary,
        })
    return {
        "schema_version": SCHEMA_VERSION,
        "kind": first["kind"],
        "context": {key: first[key] for key in matched if key != "kind"},
        "baseline": first["os"],
        "status": ("synthetic_only" if first["kind"] == "synthetic"
                   else "observations_complete" if ready else "incomplete_or_failed"),
        "missing_platforms": sorted(set(SYSTEMS) - {run["os"] for run in runs}),
        "platforms": platforms,
    }, ready


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)
    init = sub.add_parser("init", help="emit an empty run template to stdout")
    init.add_argument("--kind", choices=("hardware", "synthetic"), default="hardware")
    init.add_argument("--os", choices=SYSTEMS, required=True)
    for field in ("source-commit", "fixture-sha256", "deck-model", "deck-firmware",
                  "scenario", "os-version", "arch"):
        init.add_argument("--" + field, required=True)
    comp = sub.add_parser("compare", help="compare 2–3 matching local run records")
    comp.add_argument("runs", nargs="+", type=Path)
    args = parser.parse_args(argv)
    try:
        if args.command == "init":
            data = vars(args).copy()
            del data["command"]
            data.update(
                schema_version=SCHEMA_VERSION,
                prerequisites=dict.fromkeys(PREREQUISITES, False),
                operations={name: [] for name in OPERATIONS},
            )
            result, ready = validate(data), True
        else:
            require(2 <= len(args.runs) <= 3, "Compare two or three distinct OS records")
            result, ready = compare([read_run(path) for path in args.runs])
        print(json.dumps(result, indent=2))
        return 0 if ready else 2
    except (OSError, ValueError) as error:
        print(f"deck qualification: {error}", file=sys.stderr)
        return 2


if __name__ == "__main__":
    sys.exit(main())
