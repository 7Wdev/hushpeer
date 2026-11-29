//! Pure-Rust Unicode BiDi visual reorderer + Arabic/Persian/Urdu contextual Presentation Forms
//! shaper for GPUI's LTR DirectWrite renderer on Windows.
//!
//! - Zero-allocation fast-path (`Cow::Borrowed`) for pure LTR strings (Latin, Cyrillic, Greek,
//!   CJK, Hangul, Indic, Thai, Georgian, Armenian, Ethiopic, etc.).
//! - Full Arabic/Persian/Urdu contextual joining (Initial / Medial / Final + mandatory Lam-Alef
//!   ligatures `لا` `لأ` `لإ` `لآ`, transparent harakat/diacritics).
//! - Emits standard `U+06xx` for isolated Arabic forms so fonts like `Cairo` and `Dubai` (which
//!   contain all 89 non-isolated Presentation Forms-B glyphs) render 100% natively without fallback.
//! - Preserves Hebrew niqqud, Arabic harakat, emoji ZWJ sequences, and embedded LTR runs (numbers,
//!   English words) cleanly in visual display order while keeping logical Unicode in storage.

use std::borrow::Cow;

#[inline]
pub fn contains_rtl(s: &str) -> bool {
    s.chars().any(is_rtl_char)
}

#[inline]
fn is_rtl_char(c: char) -> bool {
    matches!(
        c as u32,
        0x0590..=0x05FF // Hebrew
            | 0x0600..=0x06FF // Arabic
            | 0x0750..=0x077F // Arabic Supplement
            | 0x08A0..=0x08FF // Arabic Extended-A
            | 0xFB1D..=0xFDFF // Hebrew/Arabic Presentation Forms-A
            | 0xFE70..=0xFEFF // Arabic Presentation Forms-B
    )
}

#[inline]
fn is_arabic_transparent(c: char) -> bool {
    matches!(
        c as u32,
        0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x06DF..=0x06E4
            | 0x06E7..=0x06E8
            | 0x06EA..=0x06ED
    )
}

#[inline]
fn is_combining_mark(c: char) -> bool {
    matches!(
        c as u32,
        0x0300..=0x036F // Combining Diacritical Marks
            | 0x0591..=0x05C7 // Hebrew niqqud & cantillation
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06ED
            | 0xFE00..=0xFE0F // Variation selectors
            | 0x20E3 // Keycap combiner
            | 0x1F3FB..=0x1F3FF // Emoji skin tone modifiers
    )
}

/// Arabic joining forms: `(isolated, final, initial, medial)`.
/// `None` means the letter does not join on that side (right-joining only).
/// Isolated deliberately returns the base `U+06xx` codepoint so both full-125 PFB fonts
/// (`Andalus`, `Sakkal Majalla`, `Traditional Arabic`, `Segoe UI`) and 89-form display fonts
/// (`Cairo`, `Dubai`) render every letter natively with zero fallback!
fn arabic_forms(c: char) -> Option<(char, char, Option<char>, Option<char>)> {
    Some(match c {
        // Right-joining letters (connect to previous, never to next)
        '\u{0622}' => ('\u{0622}', '\u{FE82}', None, None), // آ
        '\u{0623}' => ('\u{0623}', '\u{FE84}', None, None), // أ
        '\u{0624}' => ('\u{0624}', '\u{FE86}', None, None), // ؤ
        '\u{0625}' => ('\u{0625}', '\u{FE88}', None, None), // إ
        '\u{0627}' => ('\u{0627}', '\u{FE8E}', None, None), // ا
        '\u{0629}' => ('\u{0629}', '\u{FE94}', None, None), // ة
        '\u{062F}' => ('\u{062F}', '\u{FEAA}', None, None), // د
        '\u{0630}' => ('\u{0630}', '\u{FEAC}', None, None), // ذ
        '\u{0631}' => ('\u{0631}', '\u{FEAE}', None, None), // ر
        '\u{0632}' => ('\u{0632}', '\u{FEB0}', None, None), // ز
        '\u{0648}' => ('\u{0648}', '\u{FEEE}', None, None), // و
        '\u{0649}' => ('\u{0649}', '\u{FEF0}', None, None), // ى
        '\u{0698}' => ('\u{0698}', '\u{FB8B}', None, None), // ژ (Persian/Kurdish)
        '\u{06D2}' => ('\u{06D2}', '\u{FBAF}', None, None), // ے (Urdu)

        // Dual-joining letters (connect to both previous and next)
        '\u{0626}' => ('\u{0626}', '\u{FE8A}', Some('\u{FE8B}'), Some('\u{FE8C}')), // ئ
        '\u{0628}' => ('\u{0628}', '\u{FE90}', Some('\u{FE91}'), Some('\u{FE92}')), // ب
        '\u{062A}' => ('\u{062A}', '\u{FE96}', Some('\u{FE97}'), Some('\u{FE98}')), // ت
        '\u{062B}' => ('\u{062B}', '\u{FE9A}', Some('\u{FE9B}'), Some('\u{FE9C}')), // ث
        '\u{062C}' => ('\u{062C}', '\u{FE9E}', Some('\u{FE9F}'), Some('\u{FEA0}')), // ج
        '\u{062D}' => ('\u{062D}', '\u{FEA2}', Some('\u{FEA3}'), Some('\u{FEA4}')), // ح
        '\u{062E}' => ('\u{062E}', '\u{FEA6}', Some('\u{FEA7}'), Some('\u{FEA8}')), // خ
        '\u{0633}' => ('\u{0633}', '\u{FEB2}', Some('\u{FEB3}'), Some('\u{FEB4}')), // س
        '\u{0634}' => ('\u{0634}', '\u{FEB6}', Some('\u{FEB7}'), Some('\u{FEB8}')), // ش
        '\u{0635}' => ('\u{0635}', '\u{FEBA}', Some('\u{FEBB}'), Some('\u{FEBC}')), // ص
        '\u{0636}' => ('\u{0636}', '\u{FEBE}', Some('\u{FEBF}'), Some('\u{FEC0}')), // ض
        '\u{0637}' => ('\u{0637}', '\u{FEC2}', Some('\u{FEC3}'), Some('\u{FEC4}')), // ط
        '\u{0638}' => ('\u{0638}', '\u{FEC6}', Some('\u{FEC7}'), Some('\u{FEC8}')), // ظ
        '\u{0639}' => ('\u{0639}', '\u{FECA}', Some('\u{FECB}'), Some('\u{FECC}')), // ع
        '\u{063A}' => ('\u{063A}', '\u{FECE}', Some('\u{FECF}'), Some('\u{FED0}')), // غ
        '\u{0641}' => ('\u{0641}', '\u{FED2}', Some('\u{FED3}'), Some('\u{FED4}')), // ف
        '\u{0642}' => ('\u{0642}', '\u{FED6}', Some('\u{FED7}'), Some('\u{FED8}')), // ق
        '\u{0643}' => ('\u{0643}', '\u{FEDA}', Some('\u{FEDB}'), Some('\u{FEDC}')), // ك
        '\u{0644}' => ('\u{0644}', '\u{FEDE}', Some('\u{FEDF}'), Some('\u{FEE0}')), // ل
        '\u{0645}' => ('\u{0645}', '\u{FEE2}', Some('\u{FEE3}'), Some('\u{FEE4}')), // م
        '\u{0646}' => ('\u{0646}', '\u{FEE6}', Some('\u{FEE7}'), Some('\u{FEE8}')), // ن
        '\u{0647}' => ('\u{0647}', '\u{FEEA}', Some('\u{FEEB}'), Some('\u{FEEC}')), // ه
        '\u{064A}' => ('\u{064A}', '\u{FEF2}', Some('\u{FEF3}'), Some('\u{FEF4}')), // ي
        // Tatweel (kashida) joins on both sides
        '\u{0640}' => ('\u{0640}', '\u{0640}', Some('\u{0640}'), Some('\u{0640}')), // ـ
        // Persian / Urdu / Kurdish dual-joining extensions
        '\u{067E}' => ('\u{067E}', '\u{FB57}', Some('\u{FB58}'), Some('\u{FB59}')), // پ
        '\u{0686}' => ('\u{0686}', '\u{FB7B}', Some('\u{FB7C}'), Some('\u{FB7D}')), // چ
        '\u{06A9}' => ('\u{06A9}', '\u{FB8F}', Some('\u{FB90}'), Some('\u{FB91}')), // ک
        '\u{06AF}' => ('\u{06AF}', '\u{FB93}', Some('\u{FB94}'), Some('\u{FB95}')), // گ
        '\u{06CC}' => ('\u{06CC}', '\u{FBFD}', Some('\u{FBFE}'), Some('\u{FBFF}')), // ی
        _ => return None,
    })
}

#[inline]
fn joins_left(c: char) -> bool {
    arabic_forms(c).is_some_and(|(_, _, init, _)| init.is_some())
}

#[inline]
fn joins_right(c: char) -> bool {
    arabic_forms(c).is_some()
}

fn lam_alef_ligature(alef: char, prev_joins: bool) -> Option<char> {
    Some(match (alef, prev_joins) {
        ('\u{0622}', false) => '\u{FEF5}', // لآ isolated
        ('\u{0622}', true) => '\u{FEF6}',  // لآ final
        ('\u{0623}', false) => '\u{FEF7}', // لأ isolated
        ('\u{0623}', true) => '\u{FEF8}',  // لأ final
        ('\u{0625}', false) => '\u{FEF9}', // لإ isolated
        ('\u{0625}', true) => '\u{FEFA}',  // لإ final
        ('\u{0627}', false) => '\u{FEFB}', // لا isolated
        ('\u{0627}', true) => '\u{FEFC}',  // لا final
        _ => return None,
    })
}

/// Applies contextual Arabic joining + mandatory Lam-Alef ligatures in logical order.
fn shape_arabic_logical(s: &str) -> String {
    let chars: Vec<char> = s.chars().collect();
    let mut out = String::with_capacity(s.len() + 16);
    let len = chars.len();
    let mut i = 0usize;

    while i < len {
        let c = chars[i];
        if arabic_forms(c).is_none() {
            out.push(c);
            i += 1;
            continue;
        }

        // Find previous non-transparent char
        let mut p = i;
        let prev_ch = loop {
            if p == 0 {
                break None;
            }
            p -= 1;
            if !is_arabic_transparent(chars[p]) {
                break Some(chars[p]);
            }
        };
        let prev_joins = prev_ch.is_some_and(joins_left);

        // Find next non-transparent char
        let mut n = i + 1;
        while n < len && is_arabic_transparent(chars[n]) {
            n += 1;
        }
        let next_ch = (n < len).then(|| chars[n]);

        // Mandatory Lam-Alef ligature (ل + ا/أ/إ/آ)
        if c == '\u{0644}' {
            if let Some(alef) = next_ch {
                if let Some(lig) = lam_alef_ligature(alef, prev_joins) {
                    out.push(lig);
                    // Preserve any harakat that sat between Lam and Alef
                    for &mark in &chars[(i + 1)..n] {
                        out.push(mark);
                    }
                    i = n + 1;
                    continue;
                }
            }
        }

        let next_joins = next_ch.is_some_and(joins_right);
        let (iso, fin, init, med) = arabic_forms(c).unwrap();
        let shaped = match (prev_joins, next_joins, init, med) {
            (true, true, _, Some(m)) => m,
            (false, true, Some(ini), _) => ini,
            (true, false, _, _) => fin,
            (true, true, _, None) => fin,
            _ => iso,
        };
        out.push(shaped);
        i += 1;
    }

    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BidiClass {
    Ltr,
    Rtl,
    Digit,
    Neutral,
}

fn mirror_bracket(c: char) -> char {
    match c {
        '(' => ')',
        ')' => '(',
        '[' => ']',
        ']' => '[',
        '{' => '}',
        '}' => '{',
        '<' => '>',
        '>' => '<',
        '«' => '»',
        '»' => '«',
        _ => c,
    }
}

/// Splits a shaped line into grapheme-like clusters so combining marks (Hebrew niqqud,
/// Arabic harakat, emoji VS16/ZWJ/skin-tones) stay attached to their base character.
fn split_clusters(line: &str) -> Vec<(String, BidiClass)> {
    let chars: Vec<char> = line.chars().collect();
    let mut clusters: Vec<(String, BidiClass)> = Vec::with_capacity(chars.len());
    let mut i = 0usize;
    while i < chars.len() {
        let ch = chars[i];
        let mut buf = String::new();
        buf.push(ch);
        i += 1;
        // Keep ZWJ emoji sequences, regional-indicator pairs, and combining marks fused
        while i < chars.len() {
            let next = chars[i];
            if is_combining_mark(next) {
                buf.push(next);
                i += 1;
            } else if next == '\u{200D}' && i + 1 < chars.len() {
                buf.push(next);
                buf.push(chars[i + 1]);
                i += 2;
            } else if ('\u{1F1E6}'..='\u{1F1FF}').contains(&ch)
                && buf.chars().count() == 1
                && ('\u{1F1E6}'..='\u{1F1FF}').contains(&next)
            {
                buf.push(next);
                i += 1;
            } else {
                break;
            }
        }
        let class = if is_rtl_char(ch) {
            BidiClass::Rtl
        } else if ch.is_ascii_digit() || ('\u{0660}'..='\u{0669}').contains(&ch) {
            BidiClass::Digit
        } else if ch.is_alphabetic() {
            BidiClass::Ltr
        } else {
            BidiClass::Neutral
        };
        clusters.push((buf, class));
    }
    clusters
}

/// Reorders a single shaped line from logical Unicode order into visual Left-to-Right order
/// for GPUI's LTR DirectWrite text engine.
fn reorder_line_visual(shaped_line: &str) -> String {
    let clusters = split_clusters(shaped_line);
    if clusters.is_empty() {
        return String::new();
    }

    // Paragraph base direction from first strong character
    let base_rtl = clusters
        .iter()
        .find_map(|(_, cls)| match cls {
            BidiClass::Rtl => Some(true),
            BidiClass::Ltr => Some(false),
            _ => None,
        })
        .unwrap_or(false);

    // Resolve each cluster to an embedding direction (true = RTL, false = LTR).
    // Digits always stay LTR internally even inside an RTL paragraph.
    let n = clusters.len();
    let mut is_rtl_slot = vec![base_rtl; n];
    for i in 0..n {
        match clusters[i].1 {
            BidiClass::Rtl => is_rtl_slot[i] = true,
            BidiClass::Ltr | BidiClass::Digit => is_rtl_slot[i] = false,
            BidiClass::Neutral => {
                // Look at nearest strong neighbor on left & right
                let prev_strong = (0..i).rev().find_map(|j| match clusters[j].1 {
                    BidiClass::Rtl => Some(true),
                    BidiClass::Ltr => Some(false),
                    BidiClass::Digit => Some(false),
                    BidiClass::Neutral => None,
                });
                let next_strong = ((i + 1)..n).find_map(|j| match clusters[j].1 {
                    BidiClass::Rtl => Some(true),
                    BidiClass::Ltr => Some(false),
                    BidiClass::Digit => Some(false),
                    BidiClass::Neutral => None,
                });
                is_rtl_slot[i] = match (prev_strong, next_strong) {
                    (Some(a), Some(b)) if a == b => a,
                    (Some(true), None) => true,
                    (None, Some(true)) => true,
                    _ => base_rtl,
                };
            }
        }
    }

    // Group contiguous runs of identical direction
    let mut runs: Vec<(bool, Vec<String>)> = Vec::new();
    for (idx, (text, _)) in clusters.into_iter().enumerate() {
        let dir = is_rtl_slot[idx];
        let final_text = if dir && text.chars().count() == 1 {
            let ch = text.chars().next().unwrap();
            let m = mirror_bracket(ch);
            if m != ch {
                m.to_string()
            } else {
                text
            }
        } else {
            text
        };
        if let Some((last_dir, last_vec)) = runs.last_mut() {
            if *last_dir == dir {
                last_vec.push(final_text);
                continue;
            }
        }
        runs.push((dir, vec![final_text]));
    }

    // Reverse clusters inside every RTL run
    for (dir, vec) in &mut runs {
        if *dir {
            vec.reverse();
        }
    }
    // If paragraph base is RTL, reverse the visual order of the runs themselves
    if base_rtl {
        runs.reverse();
    }

    let mut out = String::with_capacity(shaped_line.len() + 8);
    let mut prev_base_joins_left = false;
    for (_, vec) in runs {
        for piece in vec {
            let first_ch = piece.chars().next();
            let cur_base_joins_right = first_ch.is_some_and(joins_right);
            // Prevent DirectWrite's OpenType Arabic shaper from falsely joining or
            // ligating two adjacent isolated base U+06xx letters once reversed into
            // visual LTR order (e.g., "مبروك" reverses و+ك -> ك+و which DirectWrite
            // would otherwise shape into initial كـ + final ـو; "دال" -> ل+ا -> لا!).
            if prev_base_joins_left && cur_base_joins_right {
                out.push('\u{200C}');
            }
            out.push_str(&piece);
            prev_base_joins_left = first_ch.is_some_and(joins_left);
        }
    }
    out
}

/// Shapes Arabic contextual forms and reorders Hebrew/Arabic RTL runs into visual LTR order
/// for GPUI display rendering. Pure LTR strings return `Cow::Borrowed` with zero allocations.
pub fn shape_rtl_for_display<'a>(s: &'a str) -> Cow<'a, str> {
    if !contains_rtl(s) {
        return Cow::Borrowed(s);
    }
    let has_arabic = s.chars().any(|c| {
        matches!(
            c as u32,
            0x0600..=0x06FF | 0x0750..=0x077F | 0x08A0..=0x08FF
        )
    });

    let mut out = String::with_capacity(s.len() + 16);
    for (li, line) in s.split('\n').enumerate() {
        if li > 0 {
            out.push('\n');
        }
        if !contains_rtl(line) {
            out.push_str(line);
        } else {
            let shaped = if has_arabic {
                Cow::Owned(shape_arabic_logical(line))
            } else {
                Cow::Borrowed(line)
            };
            out.push_str(&reorder_line_visual(&shaped));
        }
    }
    Cow::Owned(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ascii_and_ltr_strings_are_borrowed_unchanged() {
        assert!(matches!(shape_rtl_for_display("Hello World!"), Cow::Borrowed("Hello World!")));
        assert!(matches!(shape_rtl_for_display("УРА! すごい!"), Cow::Borrowed(_)));
    }

    #[test]
    fn hebrew_reorders_cleanly_to_visual_rtl() {
        let vis = shape_rtl_for_display("מזל טוב");
        assert_eq!(vis.as_ref(), "בוט לזמ");

        let ex = shape_rtl_for_display("מדהים!");
        assert_eq!(ex.as_ref(), "!םיהדמ");

        // Embedded LTR number stays LTR internally inside RTL Hebrew sentence
        let mixed = shape_rtl_for_display("שלום 2026");
        assert_eq!(mixed.as_ref(), "2026 םולש");
    }

    #[test]
    fn arabic_shapes_connected_forms_lam_alef_and_visual_rtl() {
        // كفو -> Initial Kaf (FEDB) + Medial Feh (FED4) + Final Waw (FEEE), visually reversed: FEEE FED4 FEDB
        let kfu = shape_rtl_for_display("كفو");
        assert_eq!(kfu.as_ref(), "\u{FEEE}\u{FED4}\u{FEDB}");

        // يلا -> Initial Yeh (FEF3) + Final Lam-Alef ligature (FEFC), visually reversed: FEFC FEF3
        let yalla = shape_rtl_for_display("يلا");
        assert_eq!(yalla.as_ref(), "\u{FEFC}\u{FEF3}");

        // Isolated Arabic letter keeps base U+06xx so Cairo/Dubai render natively
        let nar = shape_rtl_for_display("نار");
        assert_eq!(nar.as_ref(), "\u{0631}\u{FE8E}\u{FEE7}");

        // Two adjacent isolated base Arabic letters reversed into visual order ("مبروك": و+ك -> ك+و)
        // must be separated by ZWNJ so DirectWrite never falsely shapes ك+و into initial كـ + final ـو!
        let mabrouk = shape_rtl_for_display("مبروك");
        assert_eq!(mabrouk.as_ref(), "\u{0643}\u{200C}\u{0648}\u{FEAE}\u{FE92}\u{FEE3}");

        // Prevent accidental reversed Lam-Alef ligature ("دال": د+ا+ل -> ل+ا+د)
        let dal = shape_rtl_for_display("دال");
        assert_eq!(dal.as_ref(), "\u{0644}\u{200C}\u{0627}\u{062F}");
    }
}
