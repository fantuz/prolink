// SPDX-License-Identifier: GPL-3.0-only

//! Cleaning of text that comes from peers, exports or the operating system.
//!
//! A deck can announce any 16 bytes as its name, and an export can hold any
//! title. Before such a label reaches the screen it is reduced to printable
//! characters and capped, so a control byte, a right-to-left override or a
//! 10 000 character name cannot disturb the layout or spoof its neighbours.

/// The cap for a label from a peer or an export.
pub(crate) const LABEL_LIMIT: usize = 512;

/// The cap for an adapter name.
pub(crate) const ADAPTER_LIMIT: usize = 120;

/// Whether `c` must not be shown: a control character, or an invisible
/// formatting character that reorders or hides text (bidi marks, overrides,
/// isolates, zero-width characters, the byte order mark).
fn is_unprintable(c: char) -> bool {
    c.is_control()
        || matches!(
            c,
            '\u{061C}'
                | '\u{200B}'..='\u{200F}'
                | '\u{2028}'..='\u{202E}'
                | '\u{2060}'..='\u{2064}'
                | '\u{2066}'..='\u{206F}'
                | '\u{FEFF}'
        )
}

/// `value` with every unprintable character replaced by a space, trimmed,
/// and cut to at most `limit` characters.
pub(crate) fn clean(value: &str, limit: usize) -> String {
    let replaced: String = value
        .chars()
        .map(|c| if is_unprintable(c) { ' ' } else { c })
        .take(limit)
        .collect();
    replaced.trim().to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clean_strips_controls_and_caps() {
        assert_eq!(clean("A\u{7}B\u{202e}C", 512), "A B C");
        assert_eq!(clean(&"x".repeat(600), 512).chars().count(), 512);
    }

    #[test]
    fn clean_caps_by_characters_not_bytes() {
        assert_eq!(clean(&"é".repeat(300), ADAPTER_LIMIT).chars().count(), 120);
    }

    #[test]
    fn clean_of_only_unprintable_text_is_empty() {
        assert_eq!(clean("\u{7}\u{200b}\u{202e}\u{feff}\n\t", 512), "");
        assert_eq!(clean("", 512), "");
    }

    #[test]
    fn clean_replaces_bidi_isolates_and_marks() {
        // U+2066 to U+2069 are the isolates; U+200E/U+200F and U+061C are marks.
        assert_eq!(
            clean("a\u{2066}b\u{2067}c\u{2068}d\u{2069}e", 512),
            "a b c d e"
        );
        assert_eq!(clean("x\u{200e}y\u{200f}z\u{061c}w", 512), "x y z w");
    }
}
