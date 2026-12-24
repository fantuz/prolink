<!-- SPDX-License-Identifier: GPL-3.0-only -->

# Prolink engineering practices

This agreement applies to contributors, maintainers and coding agents. Use it for
planning and review. Record any exception, its reason, the risk and how to verify
the alternative in the PR.

## Project profile

Prolink decodes and serves DJ LINK traffic, inspects exports and supplies
CLI and desktop tooling. A passive observer, an announcing monitor, a
virtual player and a browsable source have different network effects.
Show the mode, interface, address and applicable device number before sending.

- Follow [the protocol conventions](../CONVENTIONS.md). Keep pure wire types
  in `prolink-proto`, file interpretation in `prolink-rekordbox`, and clocks,
  sockets and state in `prolink`. Parse once at the boundary. Preserve
  unknown bytes and distinguish absent fields from zero. Cite the observation
  or finding behind each constant and changed offset.
- Require byte-level expectations independent of our encoder. Keep a
  committed fixture even when a private corpus is available. Test truncated
  and extended packets, non-ASCII metadata and round trips. Keep raw PQTZ
  milliseconds distinct from signed edits and sub-millisecond playback timing.
- Track players independently when two decks share an address. Exercise
  duplicate numbers, reordered status, expiry and restart. Follow the
  [numbering rules](LINK-RELIABILITY.md). Recognize players 5 and 6 where
  supported. In the virtual player role, `serve` claims a free browsable
  number from 1 through 4. In the RX3 computer role, `link-export` negotiates
  computer number 17 or 18. Passive observation must stay silent.
- Check a stable, disposable [export](EXPORT-INTEGRITY.md) read-only.
  Refuse paths escaping its root. Keep [RX3 USB Link Export](RX3-USB-LINK-EXPORT.md)
  on the selected USB network interface with the expected peer. On adapter
  loss stop serving. Never fall back to another network or change host
  routing, firewall or privileged-port settings as a side effect.

## Checks for this project

Use the pinned Rust toolchain and [CI prerequisites](../.github/workflows/ci.yml).
Start with in-memory tests from the root. Offline Cargo needs cached
dependencies. Check the number of tests run before claiming coverage.

```sh
cargo test --locked --offline -p prolink-proto -p prolink --lib -- xdj_ nothing_is_sent_without_the_matching_usb_peer
cargo test --locked --offline -p prolink --lib -- a_late_announcement_cannot_revive computer_port_query_requires
cargo test --locked --offline -p prolink-proto -p prolink --lib -- cdj_2000_ cdj_3000_ cdj_3000x_
cargo test --locked -p prolink-proto -p prolink --lib -- long_uptimes_saturate edited_grids_keep_the_raw_records
cargo fmt --all --check
cargo clippy --workspace --all-targets --all-features --locked
```

Follow [testing procedures](TESTING.md) and [fuzzing guidance](FUZZING.md)
for the affected parser. Check Linux x64 and ARM64, portability builds,
the offline CLI and applicable [Windows wired checks](WINDOWS-LINK-EXPERIMENT.md).
Exercise queue saturation, late disconnects and eject during a read. Measure
first browse, seek latency, dropped events, queue depth and shutdown time
under a named player count and export size.

## Evidence and delivery

Report discovery, status, browse, load, seek and sustained playback separately.
Distinguish synthetic packets, redacted captures, loopback and
[physical deck tests](DECK-QUALIFICATION.md). Use a dedicated wired test
segment without an uplink and verify isolation from a second adapter.
Record exact model, firmware, host, interface and duration. Never extrapolate
from a family name. Stock CDJ-1000 variants lack native LINK.

Check CLI options, exit codes and output consumed by Recordbox and Library
Workbench. Coordinate incompatible changes and companion pins through linked
PRs. For a release align `VERSION`, [changelog](../CHANGELOG.md) and
`releases/vX.Y.Z.md`. The [publisher](../.github/workflows/publish-cli.yml)
uses successful main packages. Verify the CLI and Desktop manifest, stable
aliases, checksums, provenance, installer checks and separate Homebrew PR.

## From a request to a review

1. Check the existing issue, open PRs, local changes and current `main`.
   Name the affected boundary, expected result and recovery plan. Protect
   unfinished edits. Reproduce a defect with the smallest shareable fixture
   and keep a regression that fails on the previous behavior.
2. Use one focused branch and PR per requested change in this repository.
   Keep an integrated request in reviewable commits. Reuse an existing PR
   when asked. Preserve history and never push directly to `main`.
3. Run the focused tests, relevant lint and `git diff --check`. When remote
   work is authorized, commit and push the first coherent tested change
   and open a draft PR. Save the branch, URL and exact head SHA. If blocked,
   retain a local patch or bundle and explain what prevented the push.
4. Keep related issues current within the agreed scope. Record what is fixed,
   outstanding criteria and a follow-up owner or issue. Close only after
   merge and verified acceptance, with authorization. Keep a partial fix open
   or link the explicitly agreed narrower follow-up.

## Safe changes and useful measurements

- Arrange private reporting with the maintainer. Keep unresolved exploit details,
  reproductions, credentials, private inputs and identifying logs out of
  public reports. Use synthetic or approved fixtures, record provenance
   and review license terms before redistribution. Add a boundary regression
   for security fixes and keep sensitive reproductions private.
- Bound individual inputs and total queued or concurrent work. Reserve
  capacity before allocating. Test the limit and one over, a timeout,
  cancellation and failure. Confirm resources return to baseline, including
  workers, file handles, temporary files and reservations.
- Compare a retained release or commit on the same fixture, toolchain and
  hardware. Record workload, duration, warm-up, median and tail or range,
  failures and correctness alongside speed. Use small local probes and
  reproducible CI runs for broad comparisons. Retain sanitized raw results.
- Keep user-facing defaults, examples, errors, recovery and support claims
  aligned with the behavior. For interface changes check keyboard access,
  narrow layouts and unavailable or stale state.

## Review and release gates

- Use GitHub Actions for the broader matrix. Check that each required job
  covers the current head or its current proposed merge with the target.
  After a branch update, recheck the revision, results and review threads.
  Require passing results before merge. Explain missing, skipped or blocked
  checks. Diagnose failures before retrying only affected jobs. Keep the
  original failure and the retest. Batch related changes before expensive
  platform builds, especially on scarce macOS runners.
- For guidance-only edits, check links, examples, entry points and the PR
  template. The [guidance check](../.github/workflows/practice-links.yml)
  checks those files for structure and local references. Reviewers verify
  the substance. An editorial change grants no new product qualification.
- Review the complete diff against the current base. Resolve unexpected
  deletions, dependency changes and conflicts. Preserve both histories
  when supported. After an authorized merge compare the landed tree and
  intended changes against the reviewed revision and any intervening work.
- Merge, version, tag and publish only within the request and after the
  applicable gates pass. Check automatic release triggers first. Use
  least-privilege jobs and immutable action revisions. Tie verified artifacts
  to the tag commit, check published hashes and install or upgrade on the
  claimed targets. Preserve existing published bytes and report gaps.

## Evidence to leave behind

Record the tested SHA, environment, command or fixture, expected result,
actual result and remaining limits. Distinguish review, automated tests,
replay, packaged execution and real operation. A sustained-load claim
needs a duration, workload and failure criteria. Mark unrun checks
**NOT RUN** with a reason. Link the issue, CI result or sanitized record.

### Example acceptance test

Replay two decks on one address. Record player numbers, the count of independent
state transitions and whether one deck expiring affected the other.
