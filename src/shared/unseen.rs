//! The characters no text of ours is made of: the one list of what a
//! reader does not see, or that shows a text in another order than it is
//! in. An exact fix that holds one is not offered (`check_fix`); in a
//! model's prose they are taken out (`cleared`). The page's list
//! is a copy, which a test of the code reviewer compares with this one.

/// Whether a character is not allowed: controls (a tab is fine), every
/// space that is not the space, the ideographic one (U+3000) included,
/// format and bidirectional marks, fillers, variation selectors and tags.
/// A line break is a control: ask line by line.
pub fn unseen(c: char) -> bool {
    (c.is_control() && c != '\t')
        || (c.is_whitespace() && c != ' ' && c != '\t')
        || matches!(c as u32,
            0xAD | 0x34F | 0x61C | 0x115F | 0x1160 | 0x17B4 | 0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F
            | 0x2800 | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF0..=0xFFFB | 0x1BCA0..=0x1BCA3 | 0x1D173..=0x1D17A | 0xE0000..=0xE0FFF)
}

/// Prose without them: every other kind of space becomes a space, the
/// control characters that are one (a lone carriage return, a form feed,
/// U+0085) included, so no two words are joined; the rest go, an escape
/// character among them. Line breaks and tabs stay, a Windows line break
/// is a line break.
pub fn cleared(text: &str) -> String {
    text.replace("\r\n", "\n")
        .chars()
        .filter_map(|c| match c {
            '\n' => Some(c),
            _ if !unseen(c) => Some(c),
            _ if c.is_whitespace() => Some(' '),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_is_not_seen_is_known_and_taken_out_of_prose() {
        for c in ['\u{0}', '\r', '\u{85}', '\u{A0}', '\u{AD}', '\u{200B}', '\u{200D}', '\u{2028}', '\u{202E}', '\u{202F}', '\u{2066}', '\u{3000}', '\u{FE0F}', '\u{FEFF}', '\u{E0041}'] {
            assert!(unseen(c), "{c:?}");
        }
        assert!("a b\té、日本 — \u{1F600}\"".chars().all(|c| !unseen(c)));
        assert_eq!(cleared("a\u{3000}b\u{A0}c\n\td\r\n\u{202E}e\u{200B}f\u{7}"), "a b c\n\td\nef");
        assert_eq!(cleared("a\u{85}b\rc\u{b}d\u{c}e\r\nf"), "a b c d e\nf");
        assert_eq!(cleared("\u{1b}[31mred\u{0}\u{7}\u{9b}"), "[31mred");
    }
}
