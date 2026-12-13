// SPDX-License-Identifier: GPL-3.0-only

//! The reusable parts of the `prolink` command line tools: the USB export
//! health check, the Test Deck loopback probe and the sharing status-line
//! contract. The desktop application links this instead of re-implementing it.

#![cfg_attr(test, allow(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod doctor;
pub mod share_lines;
#[cfg(feature = "live")]
pub mod test_deck;

/// The error type shared by the command line tools.
pub type BoxedError = Box<dyn std::error::Error + Send + Sync>;
