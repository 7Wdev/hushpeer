//! Zero-allocation full-text scanner over [`TextArena`]-backed conversations.

use crate::arena::TextArena;
use crate::model::CompactMessage;

/// Characters with no shape of their own that say how mixed text reads: direction marks,
/// embeddings, isolates (Hushpeer writes marks and isolates into messages) and the word joiner.
fn is_direction_control(c: char) -> bool {
    matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}' | '\u{2066}'..='\u{2069}')
}

/// Find indices into `messages` whose UTF-8 body contains `query` (ASCII case-insensitive
/// fast path, zero heap allocations per message without direction controls, which are invisible
/// and never keep a message from being found).
pub fn search_conversation(
    arena: &TextArena,
    messages: &[CompactMessage],
    query: &str,
    max_results: usize,
) -> Vec<usize> {
    let query = query.replace(is_direction_control, "");
    let q = query.trim();
    if q.is_empty() || max_results == 0 {
        return Vec::new();
    }
    let q_bytes = q.as_bytes();
    let is_ascii = q_bytes.is_ascii();
    let mut matches = Vec::new();

    for (idx, msg) in messages.iter().enumerate() {
        let raw = arena.get(msg.text_span());
        // Every direction control starts with one of these two bytes (U+061C, U+20xx).
        let visible = (raw.bytes().any(|b| b == 0xE2 || b == 0xD8) && raw.contains(is_direction_control))
            .then(|| raw.replace(is_direction_control, ""));
        let text = visible.as_deref().unwrap_or(raw);
        let found = if is_ascii {
            contains_ascii_ci(text.as_bytes(), q_bytes)
        } else {
            text.to_lowercase().contains(&q.to_lowercase())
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
    use crate::bidi_islands::{Island, serialize};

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
