# SPDX-License-Identifier: GPL-3.0-only
"""Exercise both Homebrew CLI versions against the same disposable export."""

import json
import subprocess
import wave
from binascii import crc_hqx
from pathlib import Path
from struct import pack, pack_into

EXPORT = "USB café"
TITLES = ("Amber", "Indigo 日本")


def _text(value):
    # DeviceSQL string selectors in crates/prolink-rekordbox/src/string.rs.
    if value.isascii():
        return bytes([2 * len(value) + 3]) + value.encode("ascii")
    data = value.encode("utf-16-le")
    return pack("<BHB", 0x90, len(data) + 4, 0) + data


def _track(export, identity, title):
    audio = f"Contents/{identity}.wav"
    analysis = f"PIONEER/USBANLZ/P001/{identity}/ANLZ0000.DAT"
    with wave.open(str(export / audio), "wb") as wav:
        wav.setparams((1, 2, 44100, 0, "NONE", ""))
        wav.writeframes(bytes(2 * 44100 * 2))

    # PMAI and three 120 BPM beats as in crates/prolink-cli/tests/test_deck_analysis.rs.
    grid = pack(">4sIIIHhI", b"PQTZ", 24, 48, 0, 8, 0, 3)
    grid += b"".join(pack(">HHI", i + 1, 12000, 100 + i * 500) for i in range(3))
    (export / analysis).parent.mkdir(parents=True)
    (export / analysis).write_bytes(pack(">4sII16x", b"PMAI", 28, 28 + len(grid)) + grid)

    # TrackRow in crates/prolink-rekordbox/src/pdb/row.rs. The 21 offsets
    # are relative to the beginning of this row, including the fixed portion.
    row = bytearray(0x5E + 21 * 2)
    pack_into("<H", row, 0, 0x24)
    pack_into("<I", row, 8, 44100)
    pack_into("<I", row, 0x10, (export / audio).stat().st_size)
    pack_into("<I", row, 0x38, 12000)
    pack_into("<I", row, 0x48, identity)
    pack_into("<HH", row, 0x52, 16, 2)
    pack_into("<H", row, 0x5A, 11)  # WAV
    for slot, value in ((14, "/" + analysis), (17, title), (19, f"{identity}.wav"), (20, "/" + audio)):
        pack_into("<H", row, 0x5E + slot * 2, len(row))
        row.extend(_text(value))
    return row


def _catalog(tracks):
    # One chain head and one data page per table, following PdbBuilder in
    # crates/prolink-rekordbox/tests/pdb.rs. All rows fit a single index group.
    playlist = pack("<5I", 0, 0, 0, 11, 0) + _text("Evening set")
    entries = [pack("<3I", 1, 102, 11), pack("<3I", 2, 101, 11)]
    tables = [(0, tracks), (7, [playlist]), (8, entries)]
    pages = 1 + 2 * len(tables)
    data = bytearray(4096 * pages)
    pack_into("<II", data, 4, 4096, len(tables))
    for slot, (kind, rows) in enumerate(tables):
        head = 1 + 2 * slot
        pack_into("<4I", data, 0x1C + slot * 16, kind, 0, head, head + 1)
        pack_into("<3I", data, head * 4096 + 4, head, kind, head + 1)
        data[head * 4096 + 0x1B] = 0x40
        start, end = (head + 1) * 4096, (head + 2) * 4096
        pack_into("<3I", data, start + 4, head + 1, kind, pages)
        data[start + 0x18] = len(rows)
        pack_into("<H", data, end - 4, (1 << len(rows)) - 1)
        cursor = start + 0x28
        for i, row in enumerate(rows):
            pack_into("<H", data, end - 6 - i * 2, cursor - start - 0x28)
            data[cursor:cursor + len(row)] = row
            cursor += len(row)
    return data


def _settings():
    # Synthetic player settings and CRC-16/XMODEM from the fixture in
    # crates/prolink-rekordbox/src/settings.rs. The CLI does not apply them.
    payload = pack("<II", 0x12345678, 1) + bytes(range(0x80, 0xA0))
    header = pack("<I32s32s32sI", 96, b"PIONEER", b"rekordbox", b"0.001", len(payload))
    return header + payload + pack("<Hxx", crc_hqx(payload, 0))


def _inspect(binary, root):
    export = root / EXPORT
    catalog = export / "PIONEER/rekordbox/export.pdb"

    def read(*args):
        return subprocess.check_output([binary, *args], cwd=root, timeout=30)

    report = read("doctor", "--json", "--check-analysis", "--", export)
    status = json.loads(report)
    if not (status["schema_version"] == 1 and status["format"] == "classic"
            and status["classic_inspected"] and status["analysis_validation_requested"]
            and not status["analysis_validation_budget_exhausted"] and not status["findings"]
            and status["tracks"] == 2 and status["playlists"] == 1):
        raise RuntimeError("Unexpected Prolink catalog or analysis findings")
    tracks = read("tracks", "--", catalog)
    rows = tracks.decode().splitlines()
    if len(rows) != 2 or any(
        row.split()[0] != str(i) or "120.0" not in row or not row.endswith(title)
        for i, (row, title) in enumerate(zip(rows, TITLES), 101)
    ):
        raise RuntimeError("Unexpected track IDs, tempos or titles")
    playlists = read("tracks", "--playlists", "--", catalog)
    if playlists.split() != b"Evening set (2 tracks) #11".split():
        raise RuntimeError("Playlist or membership count changed")
    if (export / "PIONEER/MYSETTING.DAT").read_bytes() != _settings():
        raise RuntimeError("Player settings file changed")
    return {"doctor.json": report, "tracks.txt": tracks, "playlists.txt": playlists}


def seed(binary: Path, root: Path):
    """Create a synthetic USB export and save real offline outputs beside it."""
    export = root / EXPORT
    export.mkdir()
    (export / "Contents").mkdir()
    (export / "PIONEER/rekordbox").mkdir(parents=True)
    tracks = [_track(export, i, title) for i, title in enumerate(TITLES, 101)]
    (export / "PIONEER/rekordbox/export.pdb").write_bytes(_catalog(tracks))
    (export / "PIONEER/MYSETTING.DAT").write_bytes(_settings())
    for name, data in _inspect(binary, root).items():
        with (root / name).open("xb") as output:
            output.write(data)
    print("Saved Prolink doctor JSON, track and playlist listings for a two-track export")


def reopen(binary: Path, root: Path):
    """Re-read the original export with the upgraded CLI without rewriting it."""
    for name, data in _inspect(binary, root).items():
        if (root / name).read_bytes() != data:
            raise RuntimeError(f"New CLI output differs from the original {name}")
    print("Verified 2 tracks, 1 playlist, ANLZ framing, saved reports and player settings bytes")
