//! Zero-allocation full-text scanner over [`TextArena`]-backed conversations.

use crate::arena::TextArena;
use crate::model::CompactMessage;

/// Characters with no shape of their own that say how mixed text reads: direction marks,
/// embeddings, isolates (Hushpeer writes marks and isolates into messages) and the word joiner.
fn is_direction_control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}' | '\u{2066}'..='\u{2069}')
}

/// `text` as searching reads it, so that a search finds a word however it was spelled:
///
/// - lower case;
/// - without vowel points and other marks, the tatweel and direction controls ("שָׁלוֹם", "حُبّ",
///   "مـــرحبا");
/// - Arabic letters that people type for one another as one: "أحمد" and "احمد", "مدرسة" and
///   "مدرسه", "على" and "علي", "مسؤول" and "مسوول", and the Persian and Urdu forms of ك and ي;
/// - Arabic, Persian and Urdu digits as European ones ("٨" and "8").
pub fn search_key(text: &str) -> String {
    let mut key = String::with_capacity(text.len());
    write_key(text, &mut key);
    key
}

fn write_key(text: &str, key: &mut String) {
    for c in text.chars() {
        match c {
            _ if c.is_ascii() => key.push(c.to_ascii_lowercase()),
            // Letters without case, most of a message in these languages.
            'א'..='ת' => key.push(c),
            '\u{0621}'..='\u{064A}' => key.extend(fold(c)),
            _ => key.extend(c.to_lowercase().filter_map(fold)),
        }
    }
}

fn fold(c: char) -> Option<char> {
    let digit = |zero: char| char::from_digit(c as u32 - zero as u32, 10);
    Some(match c {
        'أ' | 'إ' | 'آ' | 'ٱ' => 'ا',
        'ى' | 'ی' | 'ئ' | 'ې' => 'ي',
        'ؤ' => 'و',
        'ة' | 'ۀ' | 'ہ' | 'ھ' | 'ۃ' | 'ە' => 'ه',
        'ک' => 'ك',
        'ς' => 'σ',
        '٠'..='٩' => return digit('٠'),
        '۰'..='۹' => return digit('۰'),
        '\u{0640}' => return None,
        _ if c.is_ascii() || matches!(c, '\u{0621}'..='\u{064A}') => c,
        _ if is_direction_control(c) || crate::bidi_intent::is_combining_mark(c) => return None,
        _ => c,
    })
}

/// Find indices into `messages` whose text contains `query`, both read by [`search_key`]. No heap
/// allocations per message.
pub fn search_conversation(
    arena: &TextArena,
    messages: &[CompactMessage],
    query: &str,
    max_results: usize,
) -> Vec<usize> {
    let key = search_key(query);
    let q = key.trim();
    if q.is_empty() || max_results == 0 {
        return Vec::new();
    }
    let is_ascii = q.is_ascii();
    let has_digit = q.bytes().any(|b| b.is_ascii_digit());
    // Only these can hide an ASCII query from its bytes: marks (U+0300 to U+036F) and direction
    // controls between its letters, and digits written in another script.
    let may_hide = |raw: &str| {
        raw.bytes().any(|b| matches!(b, 0xCC | 0xCD | 0xE2) || (has_digit && matches!(b, 0xD9 | 0xDB))) || raw.contains('\u{061C}')
    };
    let mut matches = Vec::new();
    let mut text = String::new();

    for (idx, msg) in messages.iter().enumerate() {
        let raw = arena.get(msg.text_span());
        let found = if is_ascii && (contains_ascii_ci(raw.as_bytes(), q.as_bytes()) || raw.is_ascii() || !may_hide(raw)) {
            contains_ascii_ci(raw.as_bytes(), q.as_bytes())
        } else if raw.is_ascii() {
            false
        } else {
            text.clear();
            write_key(raw, &mut text);
            text.contains(q)
        };
        if found {
            matches.push(idx);
            if matches.len() >= max_results {
                break;
            }
        }
    }
    matches
}

#[inline]
fn contains_ascii_ci(haystack: &[u8], needle: &[u8]) -> bool {
    let n = needle.len();
    if n == 0 {
        return true;
    }
    if haystack.len() < n {
        return false;
    }
    let first_lower = needle[0].to_ascii_lowercase();
    let last = haystack.len() - n;
    let mut i = 0;
    while i <= last {
        if haystack[i].to_ascii_lowercase() == first_lower
            && haystack[i..i + n].eq_ignore_ascii_case(needle)
        {
            return true;
        }
        i += 1;
    }
    false
}

#[cfg(test)]
mod tests {
    use super::search_key;
    use crate::bidi_islands::{Island, serialize};

    #[test]
    fn a_search_finds_every_spelling() {
        for (typed, written) in [
            ("احمد", "أحمد خالد"),
            ("أحمد", "احمد خالد"),
            ("مدرسه", "المدرسة الجديدة"),
            ("علي", "نلتقي على العشاء"),
            ("مسوول", "هو المسؤول"),
            ("حب", "حُبّ كبير"),
            ("مرحبا", "مـــرحبا"),
            ("8", "الساعة ٨"),
            ("٨:٣٠", "meet at 8:30"),
            ("۱۲", "12"),
            ("שלום", "שָׁלוֹם לכולם"),
            ("كيف", "کیف حالك"),
            ("CAFÉ milano", "عند café Milano"),
            ("ΟΔΟΣ", "οδος"),
        ] {
            assert!(search_key(written).contains(&search_key(typed)), "{typed} in {written}");
        }
        // Different words stay different.
        assert!(!search_key("كلب").contains(&search_key("قلب")));
        assert!(!search_key("بيت").contains(&search_key("بنت")));
        // Through the search itself, where some messages are never folded.
        let mut mixed = crate::seed::create_seeded_store(520.0);
        let conv = mixed.create_group_chat("Spelling", "", Vec::new());
        for text in ["الساعة ٨:٣٠", "\u{2066}hello\u{2069} world", "cafe\u{301}s", "نلتقي\u{61C} at noon", "PLAIN words"] {
            mixed.append_message(conv, mixed.me, text, crate::MsgKind::Regular, None, crate::DeliveryState::Sent, true, 520.0);
        }
        let count = |query: &str| crate::search_conversation(&mixed.arena, &mixed.conv(conv).unwrap().messages, query, 500).len();
        for query in ["8:30", "٨:٣٠", "hello world", "cafes", "نلتقي at", "plain", "at noon"] {
            assert_eq!(count(query), 1, "{query}");
        }
        assert_eq!(count("9:30"), 0);
        // Nothing to look for: nothing found.
        let store = crate::seed::create_seeded_store(520.0);
        assert!(crate::search_conversation(&store.arena, &store.convs[0].messages, "\u{0650}\u{200F}", 5).is_empty());
    }

    #[test]
    fn invisible_direction_controls_do_not_hide_a_message() {
        // "eعربيb" typed as one word is sent with isolates around it, and a line whose
        // direction the writer set starts with a mark.
        let word = "eعربيb";
        let sent = serialize("كتابة eعربيb سهل", &[Island { range: 11..11 + word.len(), rtl: false }]);
        assert!(!sent.contains("eعربيb سهل"));
        let mut store = crate::seed::create_seeded_store(520.0);
        let conv = store.create_group_chat("Mixed", "", Vec::new());
        let text = format!("\u{200F}{sent}");
        store.append_message(conv, store.me, &text, crate::MsgKind::Regular, None, crate::DeliveryState::Sent, true, 520.0);
        let last = store.conv(conv).unwrap().messages.len() - 1;
        for query in ["eعربيb سهل", "كتابة eعربيb", "\u{2066}eعربيb\u{2069}"] {
            let conv = store.conv(conv).unwrap();
            assert!(crate::search_conversation(&store.arena, &conv.messages, query, 500).contains(&last), "{query}");
        }
    }
}
