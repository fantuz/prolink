<!-- SPDX-License-Identifier: GPL-3.0-only -->

# PRO DJ LINK file-serving parity: warm VFS baseline

From the repository root, on each OS where the live library builds:

```sh
cargo test --locked --release -p prolink --test vfs_parity nfs_vfs_parity -- --exact --ignored --nocapture
```

The benchmark mounts a temporary directory in the real file-serving VFS, reads
an 8 MiB deterministic synthetic file in 8 KiB requests, and checks every returned
range against the fixture. It exercises sequential reads and a repeatable seek
pattern, both after one untimed warmup. No sockets, hardware, external fixtures
or elevated privileges are involved. The normal test run also checks a small
version of both patterns without applying time thresholds.

The versioned report starts with OS, architecture, profile, fixture size and VFS
mount time. For each of seven rounds per pattern it prints per-read nearest-rank
p50/p95/p99 in microseconds and effective MiB/s over the sum of measured read
durations (not network throughput). The file-content check is outside the
per-read timer. The measurements include open, seek, read, allocation and VFS
lookup as performed for a disk-backed read. The fixture will normally be cached:
this is not a drive-speed or cold-cache test. CPU utilization is not measured by
this harness.

Compare the median result over the seven rounds per pattern. Record the exact
commit, rustc version, CPU, RAM, OS build and temporary-directory filesystem for
each run. Use the same hardware where possible and run on AC power without other
heavy work. Repeat an unexpected outlier before diagnosing it; hosted-runner
numbers are evidence of execution, not fixed performance gates.

This measures only the file-serving data plane. It does not measure discovery,
socket routing, packet encoding, operating-system firewalls, Ethernet jitter,
setup, ejection, or playback. Compare those separately on an explicitly
loopback-bound synthetic protocol rig and then on an isolated Ethernet link
with an actual CDJ. Do not treat similar VFS measurements as Windows/macOS/Linux
network or hardware parity. The file-only Windows CLI cannot run this benchmark.
