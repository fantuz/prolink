// SPDX-License-Identifier: GPL-3.0-only

//! Synthetic Pro DJ Link file-serving data-plane benchmark, without sockets.

use prolink::serve::{ServedSlot, Vfs};
use std::fs;
use std::io::{self, Error, ErrorKind};
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// The NFS server's per-request data cap: one normal CDJ-sized read.
const READ_BYTES: usize = 8192;
const BENCH_BLOCKS: usize = 1024;
const BENCH_READS: usize = BENCH_BLOCKS * 4;
const BENCH_ROUNDS: usize = 7;

struct TestDir(PathBuf);

impl TestDir {
    fn new() -> io::Result<Self> {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(Error::other)?
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("prolink-vfs-parity-{}-{nonce}", std::process::id()));
        fs::create_dir(&dir)?;
        Ok(Self(dir))
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

fn fixture(blocks: usize) -> Vec<u8> {
    let mut state = 0x759a_abcdu32;
    (0..(READ_BYTES * blocks))
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            let [byte, ..] = state.to_le_bytes();
            byte
        })
        .collect()
}

#[derive(Clone, Copy)]
enum Pattern {
    Sequential,
    Seek,
}

impl Pattern {
    fn label(self) -> &'static str {
        match self {
            Self::Sequential => "sequential",
            Self::Seek => "seek",
        }
    }

    fn block(self, read: usize, blocks: usize) -> usize {
        // BENCH_BLOCKS is a power of two; 4051 is odd, so the seek stride
        // visits each block once per pass instead of hitting a few hot blocks.
        match self {
            Self::Sequential => read % blocks,
            Self::Seek => (read * 4051 + 11) % blocks,
        }
    }
}

fn run_round(
    vfs: &Vfs,
    path: &str,
    original: &[u8],
    pattern: Pattern,
    reads: usize,
) -> io::Result<Vec<Duration>> {
    let blocks = original.len() / READ_BYTES;
    let handle = Vfs::handle_for(path);
    let mut samples = Vec::with_capacity(reads);
    for read in 0..reads {
        let block = pattern.block(read, blocks);
        let start = block * READ_BYTES;
        let offset = u64::try_from(start).map_err(Error::other)?;
        let clock = Instant::now();
        let data = vfs.read(handle, offset, READ_BYTES);
        samples.push(clock.elapsed());
        // Verify every returned range without including validation in latency.
        let expected = original.get(start..start + READ_BYTES);
        if data.as_deref().is_none() || data.as_deref() != expected {
            return Err(Error::new(
                ErrorKind::InvalidData,
                format!("incorrect data returned at offset {offset}"),
            ));
        }
    }
    Ok(samples)
}

fn percentile(samples: &[Duration], percent: usize) -> Duration {
    let nearest_rank = (samples.len() * percent).div_ceil(100);
    samples
        .get(nearest_rank.saturating_sub(1))
        .copied()
        .unwrap_or_default()
}

fn micros(value: Duration) -> f64 {
    value.as_secs_f64() * 1_000_000.0
}

fn exercise(blocks: usize, reads: usize, rounds: usize, report: bool) -> io::Result<()> {
    let dir = TestDir::new()?;
    fs::create_dir(dir.0.join("Contents"))?;
    let original = fixture(blocks);
    fs::write(dir.0.join("Contents/sample.bin"), &original)?;
    let prefix = ServedSlot::USB.vfs_prefix();
    let path = format!("/{prefix}/Contents/sample.bin");
    let mut vfs = Vfs::new();
    let mount = Instant::now();
    vfs.mount(prefix, &dir.0)?;
    let mount_time = mount.elapsed();
    if report {
        println!(
            "# prolink-vfs-parity-v1 os={} arch={} profile={} fixture_bytes={} read_bytes={READ_BYTES} mount_us={:.3}",
            std::env::consts::OS,
            std::env::consts::ARCH,
            if cfg!(debug_assertions) {
                "debug"
            } else {
                "release"
            },
            original.len(),
            micros(mount_time),
        );
        println!("pattern,round,reads,p50_us,p95_us,p99_us,service_mib_per_s");
    }
    for pattern in [Pattern::Sequential, Pattern::Seek] {
        // Warm all blocks before sampling, without trying to flush host caches.
        run_round(&vfs, &path, &original, pattern, blocks)?;
        for round in 1..=rounds {
            let mut values = run_round(&vfs, &path, &original, pattern, reads)?;
            if report {
                let total: Duration = values.iter().copied().sum();
                if total.is_zero() {
                    return Err(Error::other(
                        "timer resolution cannot measure this workload",
                    ));
                }
                let bytes = u32::try_from(reads * READ_BYTES).map_err(Error::other)?;
                values.sort_unstable();
                println!(
                    "{},{round},{reads},{:.3},{:.3},{:.3},{:.2}",
                    pattern.label(),
                    micros(percentile(&values, 50)),
                    micros(percentile(&values, 95)),
                    micros(percentile(&values, 99)),
                    f64::from(bytes) / 1_048_576.0 / total.as_secs_f64(),
                );
            }
        }
    }
    Ok(())
}

#[test]
fn synthetic_vfs_reads_match_in_both_patterns() -> io::Result<()> {
    exercise(8, 24, 1, false)
}

#[test]
#[ignore = "performance measurement; use the documented release-mode command"]
fn nfs_vfs_parity() -> io::Result<()> {
    exercise(BENCH_BLOCKS, BENCH_READS, BENCH_ROUNDS, true)
}
