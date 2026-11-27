//! Zero-allocation full-text scanner over [`TextArena`]-backed conversations.

use crate::arena::TextArena;
use crate::model::CompactMessage;

/// Find indices into `messages` whose UTF-8 body contains `query` (ASCII case-insensitive
/// fast path, zero heap allocations per message).
pub fn search_conversation(
    arena: &TextArena,
    messages: &[CompactMessage],
    query: &str,
    max_results: usize,
) -> Vec<usize> {
    let q = query.trim();
    if q.is_empty() || max_results == 0 {
        return Vec::new();
    }
    let q_bytes = q.as_bytes();
    let is_ascii = q_bytes.is_ascii();
    let mut matches = Vec::new();

    for (idx, msg) in messages.iter().enumerate() {
        let text = arena.get(msg.text_span());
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
