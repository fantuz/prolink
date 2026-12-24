<!-- SPDX-License-Identifier: GPL-3.0-only -->

# Contributing to Prolink

Start with the [engineering agreement](docs/development-practices.md) for packet
fidelity, device identity and isolated media sharing. Coding agents also read
[AGENTS.md](AGENTS.md).

Read [CONVENTIONS.md](CONVENTIONS.md) before editing a codec. Preserve unknown
bytes, the committed fixture floor and the boundary between protocol, media,
network and CLI layers.

Begin with in-memory replay or loopback. Require explicit scope for live traffic
and a dedicated test segment. Keep discovery, announcing, sharing and playback
claims separate.

Use a branch targeting `main`. Run the focused [project
checks](docs/development-practices.md#checks-for-this-project) and fill in the
[pull request template](.github/pull_request_template.md). Give the exact
revision, relevant tests, results and unverified cases. Keep sensitive material
private.
