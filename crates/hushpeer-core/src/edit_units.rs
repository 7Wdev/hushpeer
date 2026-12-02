//! Shared boundaries for text layout, hit testing, and edit intent (UTF-8 byte offsets).
use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};
use unicode_segmentation::{GraphemeCursor, UnicodeSegmentation};

pub fn graphemes(text: &str) -> impl DoubleEndedIterator<Item = (usize, &str)> {
    text.grapheme_indices(true)
}

pub fn next_cluster(text: &str, at: usize) -> usize {
    GraphemeCursor::new(at, text.len(), true)
        .next_boundary(text, 0)
        .unwrap_or(None)
        .unwrap_or(text.len())
}

pub fn previous_cluster(text: &str, at: usize) -> usize {
    GraphemeCursor::new(at, text.len(), true)
        .prev_boundary(text, 0)
        .unwrap_or(None)
        .unwrap_or(0)
}

/// A single symbol or keycap gesture. Pasted prose and sentence punctuation keep
/// the paragraph's existing layout rules. Flags, modifiers and ZWJ sequences qualify.
pub fn is_symbol_gesture(text: &str) -> bool {
    let Some(first) = text.chars().next() else {
        return false;
    };
    let keycap = matches!(first, '0'..='9' | '#' | '*') && text.ends_with('\u{20e3}');
    (first.general_category_group() == GeneralCategoryGroup::Symbol || keycap)
        && next_cluster(text, 0) == text.len()
}

/// A trailing vowel or accent can be corrected alone. Preserve sequences whose
/// apparent final "mark" is actually a variation selector, keycap or emoji tag.
pub fn backspace_start(text: &str, at: usize) -> usize {
    let start = previous_cluster(text, at);
    let cluster = &text[start..at];
    if let Some((i, c)) = cluster.char_indices().next_back()
        && crate::bidi_intent::is_combining_mark(c)
        && c.general_category_group() == GeneralCategoryGroup::Mark
        && !matches!(c, '\u{fe00}'..='\u{fe0f}' | '\u{e0100}'..='\u{e01ef}' | '\u{20e3}')
        && !is_symbol_gesture(cluster)
    {
        return start + i;
    }
    start
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editable_boundaries_are_extended_graphemes() {
        for unit in ["👨‍👩‍👧", "🇵🇸", "1️⃣", "🏳️‍🌈", "क्ष", "한", "한", "कु", "❤️"]
        {
            let line = format!("ש{unit}ب");
            let start = 'ש'.len_utf8();
            let end = start + unit.len();
            assert_eq!(next_cluster(&line, start), end, "{unit}");
            assert_eq!(previous_cluster(&line, end), start, "{unit}");
            assert_eq!(backspace_start(&line, end), start, "{unit}");
        }
        for marked in ["שָׁ", "بَّ", "e\u{301}"] {
            assert_eq!(
                backspace_start(marked, marked.len()),
                marked.char_indices().next_back().unwrap().0
            );
        }
    }
}
