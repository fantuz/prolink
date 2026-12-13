// SPDX-License-Identifier: GPL-3.0-only

//! The status lines `prolink serve` prints that supervisors (the desktop
//! applications) act on. The CLI prints these constants and the desktop
//! classifies with [`classify`], so the two cannot drift apart.

/// Printed once the source is announced and a deck can browse it.
pub const READY: &str = "press LINK on a CDJ; we should be listed as a source";

/// Printed after every mounted deck released the media.
pub const EJECTED: &str = "media ejected; stopped";

/// Start of the line printed when a deck missed the eject deadline; the
/// pending mount count and a closing `)` follow.
pub const EJECT_TIMEOUT_PREFIX: &str =
    "sharing stopped; waiting for deck eject timed out (pending mounts: ";

/// What a line of `prolink serve` output means to a supervisor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShareLine {
    /// [`READY`].
    Ready,
    /// [`EJECTED`].
    Ejected,
    /// [`EJECT_TIMEOUT_PREFIX`] with a count of 1 to 99999.
    EjectTimedOut {
        /// Mounts still held by decks.
        pending: u32,
    },
    /// Any other line.
    Other,
}

/// The line printed when shutdown timed out with `pending` mounts left.
#[must_use]
pub fn eject_timeout_line(pending: impl std::fmt::Display) -> String {
    format!("{EJECT_TIMEOUT_PREFIX}{pending})")
}

/// Classify one line of output; a trailing line break is ignored.
#[must_use]
pub fn classify(line: &str) -> ShareLine {
    let line = line.trim_end_matches(['\r', '\n']);
    if line == READY {
        return ShareLine::Ready;
    }
    if line == EJECTED {
        return ShareLine::Ejected;
    }
    let pending = line
        .strip_prefix(EJECT_TIMEOUT_PREFIX)
        .and_then(|rest| rest.strip_suffix(')'))
        .filter(|digits| !digits.is_empty() && digits.bytes().all(|byte| byte.is_ascii_digit()))
        .and_then(|digits| digits.parse::<u32>().ok())
        .filter(|count| (1..=99_999).contains(count));
    pending.map_or(ShareLine::Other, |pending| ShareLine::EjectTimedOut {
        pending,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classify_recognises_the_three_contract_lines() {
        assert_eq!(classify(READY), ShareLine::Ready);
        assert_eq!(classify("media ejected; stopped\r\n"), ShareLine::Ejected);
        assert_eq!(
            classify("sharing stopped; waiting for deck eject timed out (pending mounts: 3)"),
            ShareLine::EjectTimedOut { pending: 3 }
        );
        assert_eq!(
            classify(&eject_timeout_line(7)),
            ShareLine::EjectTimedOut { pending: 7 }
        );
    }

    #[test]
    fn classify_rejects_everything_else() {
        for line in [
            "",
            "announcing as device 5",
            "sharing stopped; waiting for deck eject timed out (pending mounts: 0)",
            "sharing stopped; waiting for deck eject timed out (pending mounts: 100000)",
            "sharing stopped; waiting for deck eject timed out (pending mounts: -1)",
            "sharing stopped; waiting for deck eject timed out (pending mounts: 3",
            "sharing stopped; waiting for deck eject timed out (pending mounts: )",
            "press LINK on a CDJ; we should be listed as a source!",
        ] {
            assert_eq!(classify(line), ShareLine::Other, "{line:?}");
        }
    }
}
