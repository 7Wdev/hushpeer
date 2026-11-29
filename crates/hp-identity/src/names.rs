//! Display names (HLD §5.3 item 7; M1a spec §9).

use unicode_normalization::UnicodeNormalization;
use unicode_security::confusable_detection::skeleton as uts39_skeleton;

use hp_wire::consts::DISPLAY_NAME_MAX;

const ZWJ: char = '\u{200D}';

fn is_removed(c: char) -> bool {
    c.is_control() // Cc: controls, including TAB, CR, LF, NEL
        || matches!(c,
            '\u{2028}' | '\u{2029}'                                   // line and paragraph separators
            | '\u{061C}' | '\u{200E}' | '\u{200F}'                    // bidi marks
            | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'       // bidi embeddings, overrides, isolates
            | '\u{200B}' | '\u{200C}' | '\u{2060}' | '\u{FEFF}' | '\u{180E}') // zero-width (ZWJ handled apart)
}

/// `Extended_Pictographic` (Unicode 15 emoji data, the ranges in common use). Only used to decide
/// whether a U+200D joins two emoji (Q2).
fn is_pictographic(c: char) -> bool {
    matches!(c as u32,
        0x00A9 | 0x00AE | 0x203C | 0x2049 | 0x2122 | 0x2139 | 0x2194..=0x2199 | 0x21A9..=0x21AA
        | 0x231A..=0x231B | 0x2328 | 0x23CF | 0x23E9..=0x23F3 | 0x23F8..=0x23FA | 0x24C2
        | 0x25AA..=0x25AB | 0x25B6 | 0x25C0 | 0x25FB..=0x25FE | 0x2600..=0x27BF | 0x2934..=0x2935
        | 0x2B05..=0x2B07 | 0x2B1B..=0x2B1C | 0x2B50 | 0x2B55 | 0x3030 | 0x303D | 0x3297 | 0x3299
        | 0x1F000..=0x1FAFF | 0x1FC00..=0x1FFFD)
}

/// Variation selectors and skin-tone modifiers sit between an emoji and a following ZWJ.
fn is_emoji_modifier(c: char) -> bool {
    matches!(c as u32, 0xFE0E | 0xFE0F | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F)
}

/// The normalisation of M1a spec §9.1: lossy UTF-8, NFKC, removals, U+200D only between two
/// emoji, white space collapsed and trimmed, at most 64 bytes. Idempotent: one pass can bring
/// combining marks together (a removed control character between them) in an order NFKC would
/// change, so the pass is repeated until its output is stable (found by the fuzzer; two passes in
/// practice, at most eight).
pub fn normalize_name(raw: &[u8]) -> String {
    let mut s = normalize_pass(&String::from_utf8_lossy(raw));
    for _ in 0..7 {
        let next = normalize_pass(&s);
        if next == s {
            break;
        }
        s = next;
    }
    s
}

fn normalize_pass(s: &str) -> String {
    let nfkc: Vec<char> = s.nfkc().collect();
    // Removals; a ZWJ is kept only when the nearest kept non-modifier before it and the next
    // character after it are both pictographic.
    let mut kept: Vec<char> = Vec::with_capacity(nfkc.len());
    for (i, &c) in nfkc.iter().enumerate() {
        if c == ZWJ {
            let prev = kept.iter().rev().find(|&&p| !is_emoji_modifier(p)).copied();
            let next = nfkc.get(i + 1).copied();
            if prev.is_some_and(is_pictographic) && next.is_some_and(is_pictographic) {
                kept.push(c);
            }
            continue;
        }
        if !is_removed(c) {
            kept.push(c);
        }
    }
    // White space runs to one space, trimmed.
    let mut out = String::with_capacity(kept.len());
    let mut in_space = false;
    for c in kept {
        if c.is_whitespace() {
            in_space = true;
        } else {
            if in_space && !out.is_empty() {
                out.push(' ');
            }
            in_space = false;
            out.push(c);
        }
    }
    // Truncate to 64 bytes at a code-point boundary, then trim again; a ZWJ left dangling at the
    // end by the cut is dropped so the result normalises to itself.
    if out.len() > DISPLAY_NAME_MAX {
        let mut cut = DISPLAY_NAME_MAX;
        while !out.is_char_boundary(cut) {
            cut -= 1;
        }
        out.truncate(cut);
    }
    while out.ends_with(ZWJ) || out.ends_with(' ') {
        out.pop();
    }
    out
}

/// The UTS #39 skeleton of a normalised name (M1a spec §9.2).
pub fn skeleton(normalised: &str) -> String {
    uts39_skeleton(normalised).collect()
}

/// Crockford base32 alphabet (M1a spec §9.4).
const CROCKFORD: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// The 4 characters from the first 20 bits of `account_id` (M1a spec §9.4).
pub fn short_code(account_id: &[u8; 32]) -> String {
    let bits = (u32::from(account_id[0]) << 12) | (u32::from(account_id[1]) << 4) | (u32::from(account_id[2]) >> 4);
    (0..4).rev().map(|i| char::from(CROCKFORD[((bits >> (5 * i)) & 31) as usize])).collect()
}

/// `"Unknown · AB12"` (HLD §5.3 item 7).
pub fn unknown_label(account_id: &[u8; 32]) -> String {
    format!("Unknown \u{00B7} {}", short_code(account_id))
}

/// Colour index for disambiguating equal names in groups (M1a spec §9.4; used in M8).
pub fn colour_index(account_id: &[u8; 32]) -> u8 {
    account_id[3] % 16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_and_normalises() {
        assert_eq!(normalize_name("  Ａｌｉｃｅ\u{200B}\t\n Smith  ".as_bytes()), "Alice Smith");
        assert_eq!(normalize_name("a\u{202E}b\u{2066}c\u{200F}".as_bytes()), "abc");
        assert_eq!(normalize_name("line\u{2028}two".as_bytes()), "linetwo");
        assert_eq!(normalize_name(b"\xFFok"), "\u{FFFD}ok");
        assert_eq!(normalize_name("\u{200B}\u{200C} \u{FEFF}".as_bytes()), "");
        // family emoji keeps its joiners; a joiner between letters goes
        let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467}";
        assert_eq!(normalize_name(family.as_bytes()), family);
        let skin = "\u{1F44D}\u{1F3FD}\u{200D}\u{2642}\u{FE0F}";
        assert_eq!(normalize_name(skin.as_bytes()), skin);
        assert_eq!(normalize_name("a\u{200D}b".as_bytes()), "ab");
        // 64-byte bound at a code-point boundary
        let long = "é".repeat(40);
        let n = normalize_name(long.as_bytes());
        assert!(n.len() <= 64 && n.chars().all(|c| c == 'é'));
        assert_eq!(n.len(), 64);
    }

    #[test]
    fn fuzz_crash_combining_marks_around_a_control() {
        // libFuzzer artifact crash-7de3cb63…: U+0001 between combining marks of classes 230 / 220
        let raw: &[u8] = &[
            0x40, 0xff, 0xaa, 0xff, 0xa9, 0xc3, 0xf0, 0x9f, 0x91, 0xa8, 0xe2, 0x80, 0x8d, 0xa9, 0xc3, 0xad, 0xcd, 0xad, 0x01, 0x00, 0xcd,
            0xad, 0x01, 0x00, 0x0c, 0x14, 0xcc, 0xa9, 0xc3, 0xc3, 0x01, 0x74, 0xa9, 0xa9, 0x0c, 0x14, 0xcd, 0xa9, 0xc3, 0xc3, 0xc3, 0xa9,
            0xc3, 0xec, 0xa9, 0xa9, 0xc3, 0xa9, 0xa9,
        ];
        let once = normalize_name(raw);
        assert_eq!(normalize_name(once.as_bytes()), once);
    }

    #[test]
    fn idempotent_on_random_strings() {
        let mut x: u64 = 0xDEAD_BEEF_1234_5678;
        let pool = ['a', 'Z', ' ', '\t', '\u{200D}', '\u{200B}', '\u{1F468}', '\u{1F3FD}', '\u{FE0F}', 'é', 'ﬁ', '\u{202E}', 'Ａ', '\u{0301}', '\u{2028}', '\u{3000}', '\u{0001}', '\u{0329}', '\u{036D}'];
        for _ in 0..10_000 {
            let n = (x % 40) as usize;
            let s: String = (0..n)
                .map(|_| {
                    x ^= x << 13;
                    x ^= x >> 7;
                    x ^= x << 17;
                    pool[(x % pool.len() as u64) as usize]
                })
                .collect();
            let once = normalize_name(s.as_bytes());
            assert_eq!(normalize_name(once.as_bytes()), once, "not idempotent for {s:?}");
            assert!(once.len() <= 64);
        }
    }

    #[test]
    fn confusable_skeletons() {
        let sk = |s: &str| skeleton(&normalize_name(s.as_bytes()));
        assert_eq!(sk("PayPal"), sk("PayPaI")); // capital i for small l
        // UTS #39 skeletons do not fold case: a name differing only in case is not flagged
        assert_ne!(sk("paypal"), sk("PayPal"));
        assert_eq!(sk("anna"), sk("\u{0430}nna")); // Cyrillic a
        assert_eq!(sk("Bob"), sk("B\u{200B}ob")); // zero-width removed
        assert_ne!(sk("Anna"), sk("Anne"));
    }

    #[test]
    fn unknown_labels() {
        let mut id = [0u8; 32];
        assert_eq!(unknown_label(&id), "Unknown \u{00B7} 0000");
        id[0] = 0xFF;
        id[1] = 0xFF;
        id[2] = 0xF0;
        assert_eq!(short_code(&id), "ZZZZ");
        id = [0x12, 0x34, 0x56, 0x78, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        // 0x12345 = 00010 01000 11010 00101 → 2 8 T 5
        assert_eq!(short_code(&id), "28T5");
    }
}
