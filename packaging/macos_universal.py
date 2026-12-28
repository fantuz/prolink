# SPDX-License-Identifier: GPL-3.0-only
"""Join tested native executables on macOS. Read and verify the result on any host."""

import hashlib
import json
import plistlib
import shutil
import struct
import subprocess
import zipfile

TARGET = "universal-apple-darwin"
ARCHES = {"x86_64": "x86_64-apple-darwin", "arm64": "aarch64-apple-darwin"}
CPUS = {0x01000007: "x86_64", 0x0100000C: "arm64"}
APP = "Prolink Desktop.app/"
LAUNCHER = "Contents/MacOS/ProlinkDesktop"
HELPER = "Contents/Resources/helpers/prolink"
BUILD = "Contents/Resources/provenance/BUILD.json"
PLIST = "Contents/Info.plist"
SEALS = {"Contents/_CodeSignature/CodeResources", "Contents/CodeResources"}
BIN = "bin/prolink"


def require(condition, message):
    if not condition:
        raise ValueError(message)


def hash_bytes(data):
    return hashlib.sha256(data).hexdigest()


def thin(data):
    require(len(data) >= 32, "Truncated native Mach-O")
    magic, cpu, subtype, kind = struct.unpack_from("<IIII", data)
    require(magic == 0xFEEDFACF and cpu in CPUS and kind == 2, "Not an Intel or arm64 Mach-O executable")
    return CPUS[cpu], subtype


def slices(data):
    """Hash exactly two disjoint slices. Check both the outer and inner CPU type."""
    require(len(data) >= 8, "Truncated universal executable")
    magic, count = struct.unpack_from(">II", data)
    require(magic in (0xCAFEBABE, 0xCAFEBABF) and count == 2, "Expected exactly two universal slices")
    row = struct.Struct(">IIIII" if magic == 0xCAFEBABE else ">IIQQII")
    start = 8 + count * row.size
    require(start <= len(data), "Truncated universal index")
    hashes = {}
    regions = []
    for offset in range(8, start, row.size):
        cpu, subtype, pos, size, align, *reserved = row.unpack_from(data, offset)
        require(cpu in CPUS and CPUS[cpu] not in hashes and not any(reserved)
                and pos >= start and pos + size <= len(data) and align <= 30 and not pos % (1 << align)
                and not any(pos < b and a < pos + size for a, b in regions), "Invalid universal slice layout")
        part = memoryview(data)[pos:pos + size]
        require(thin(part) == (CPUS[cpu], subtype), "Universal index and Mach-O CPU disagree")
        hashes[CPUS[cpu]] = hash_bytes(part)
        regions.append((pos, pos + size))
    return hashes


def join(paths, dest):
    """Compare each byte range before codesign replaces the native signatures."""
    expected = {}
    for arch in ARCHES:
        data = paths[arch].read_bytes()
        require(thin(data)[0] == arch, "Wrong native slice")
        expected[arch] = hash_bytes(data)
    subprocess.run(["/usr/bin/lipo", "-create", *[paths[a] for a in ARCHES], "-output", dest],
                   check=True, timeout=90)
    require(slices(dest.read_bytes()) == expected, "Joined executable differs from the tested inputs")
    dest.chmod(0o755)


def resources(z):
    result = {}
    for item in z.infolist():
        if item.is_dir():
            continue
        name = item.filename.removeprefix(APP)
        if name in {LAUNCHER, HELPER, BUILD} | SEALS:
            continue
        require(name not in result, "Duplicate app resource")
        value = z.read(item)
        # plutil is allowed to use a different plist encoding on each OS.
        result[name] = plistlib.loads(value) if name == PLIST else hash_bytes(value)
    require(PLIST in result and "Contents/Resources/VERSION" in result, "Missing app identity")
    return result


def sources(z):
    require(len(set(z.namelist())) == len(z.infolist()), "Duplicate CLI archive entry")
    result = {}
    for item in z.infolist():
        if item.filename not in {BIN, "BUILD.json"}:
            with z.open(item) as src:
                result[item.filename] = (item.external_attr, hashlib.file_digest(src, "sha256").hexdigest())
    return result


def inspect_inputs(originals, sha, version):
    """The signing job and the publisher independently run these checks."""
    tested, builds = {}, {}
    reference = None
    for arch, (cli, app) in zip(ARCHES, originals, strict=True):
        with zipfile.ZipFile(cli) as c, zipfile.ZipFile(app) as a:
            build = json.loads(c.read("BUILD.json"))
            require((build["source_commit"], build["version"], build["target"], build["mode"]) ==
                    (sha, "prolink " + version, ARCHES[arch], "live"), "Native CLI revision mismatch")
            builds[arch] = build
            current = (sources(c), resources(a))
            require(reference is None or reference == current, "CLI sources or app resources differ across CPUs")
            reference = current
            launcher, helper = a.read(APP + LAUNCHER), c.read(BIN)
            require(thin(launcher)[0] == thin(helper)[0] == arch and a.read(APP + HELPER) == helper,
                    "Incorrect native launcher or bundled helper")
            tested[arch] = {"launcher": hash_bytes(launcher), "prolink": hash_bytes(helper)}
            require(json.loads(a.read(APP + BUILD)) == {
                "schema_version": 1, "source_commit": sha, "version": version,
                "target": ARCHES[arch], "helpers": {"prolink": tested[arch]["prolink"]}},
                "Native app provenance mismatch")
    record = {"source_commit": sha, "version": "prolink " + version, "target": TARGET,
              "mode": "live", "binaries": {"prolink": "prolink " + version},
              "native_builds": builds, "tested_slices": tested}
    return record, reference


def join_app(native, destination):
    """Input apps were validated against the exact package run, including ad-hoc signatures."""
    app = destination / APP.rstrip("/")
    helper = destination / "prolink"
    shutil.copytree(native["x86_64"], app, ignore=shutil.ignore_patterns("_CodeSignature"))
    join({cpu: path / LAUNCHER for cpu, path in native.items()}, app / LAUNCHER)
    join({cpu: path / HELPER for cpu, path in native.items()}, helper)
    shutil.copy2(helper, app / HELPER)
    return app, helper


def verify_products(cli, app, originals, sha, version):
    with zipfile.ZipFile(cli) as c, zipfile.ZipFile(app) as a:
        signed = {"launcher": slices(a.read(APP + LAUNCHER)), "prolink": slices(c.read(BIN))}
        require(a.read(APP + HELPER) == c.read(BIN), "Wrong universal helper")
        record = json.loads(c.read("BUILD.json"))
        if originals is not None:
            expected, reference = inspect_inputs(originals, sha, version)
            require(record == expected and (sources(c), resources(a)) == reference,
                    "Signed universal sources, resources or build records changed")
        return {"tested": record["tested_slices"], "signed": signed}
