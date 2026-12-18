<!-- SPDX-License-Identifier: GPL-3.0-only -->

# Prolink instructions for coding agents

Before editing, read [the engineering agreement](docs/development-practices.md),
[CONTRIBUTING.md](CONTRIBUTING.md) and the specific guide for the code being
changed. Check for local instructions in the affected directory.

- Read [CONVENTIONS.md](CONVENTIONS.md) before editing a codec. Preserve unknown
  bytes, the committed fixture floor and the boundary between protocol, media,
  network and CLI layers.
- Begin with in-memory replay or loopback. Require explicit scope for live traffic
  and a dedicated test segment. Keep discovery, announcing, sharing and playback
  claims separate.

## Working branch and verification

- Preserve user edits and data. Branch from the current `main` for new work. Reuse
  the requested PR and keep unrelated changes out.
- Once focused checks pass, checkpoint authorized repository work in a draft PR.
  Report branch, PR, head SHA and checks. Keep local-only or review-only work
  within the requested scope.
- Prove the failure case and recovery. Run focused tests and lint locally, follow
  CI for the current revision and distinguish blocked, skipped and verified
  results.
- Update documentation with behavior changes. Merge, publish, tag, bump versions,
  close issues or change repository settings only when authorized by the current
  request.
