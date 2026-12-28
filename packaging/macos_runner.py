# SPDX-License-Identifier: GPL-3.0-only
"""Record the actual Mac used, independent of matrix names and retry order."""

import ctypes
import errno
import os
from pathlib import Path
import platform
import re
import subprocess
import sys


def is_translated():
    """Ask the kernel about this process. The key is absent on Intel."""
    query = ctypes.CDLL(None, use_errno=True).sysctlbyname
    query.argtypes = [ctypes.c_char_p, ctypes.c_void_p, ctypes.POINTER(ctypes.c_size_t),
                      ctypes.c_void_p, ctypes.c_size_t]
    flag = ctypes.c_int()
    size = ctypes.c_size_t(ctypes.sizeof(flag))
    if query(b"sysctl.proc_translated", ctypes.byref(flag), ctypes.byref(size), None, 0):
        error = ctypes.get_errno()
        if error == errno.ENOENT:
            return False
        raise OSError(error, os.strerror(error))
    return bool(flag.value)


def describe(expected, version, cpu, translated):
    names = {"x86_64": "Intel", "arm64": "Apple Silicon"}
    if cpu != expected or cpu not in names or translated:
        raise ValueError(f"Expected native {expected}, got {cpu} (translated={translated!r})")
    if not re.fullmatch(r"(15|26)(?:\.\d+){0,2}", version):
        raise ValueError(f"Unexpected macOS version {version!r}")
    return f"macOS {version} on {names[cpu]} ({cpu}), native execution"


def main():
    version = subprocess.check_output(["/usr/bin/sw_vers", "-productVersion"], text=True).strip()
    report = describe(sys.argv[1], version, platform.machine(), is_translated())
    print(report)
    if summary := os.environ.get("GITHUB_STEP_SUMMARY"):
        with Path(summary).open("a", encoding="utf-8") as stream:
            print(f"**{report}** (workflow attempt {os.environ['GITHUB_RUN_ATTEMPT']})", file=stream)


if __name__ == "__main__":
    main()
