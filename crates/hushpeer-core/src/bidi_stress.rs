//! A stress test of mixed-direction display: thousands of generated lines (Arabic, Hebrew,
//! Persian and Urdu sentences with English and French words, brands with numbers, quantities,
//! dates, times, phone numbers, money, percentages, ranges, negative numbers, sums, ordinals,
//! links, mentions, emoji, Arabic-Indic and Persian digits, and the reverse; insertions inside
//! words and inside phrases), each checked for what a reader would notice:
//!
//! 1. no word, number or link is ever scrambled or split on screen: its characters stay together,
//!    left to right for Latin words and digit groups, right to left for Arabic and Hebrew words;
//!    a number's sign stays before its digits;
//! 2. words of an embedded phrase read in the phrase's direction, and a number stays with the
//!    word it belongs to ("iPhone 15", "5 GB");
//! 3. an island (a phrase with an insertion typed inside it) reads in its own direction;
//! 4. the line looks the same on engines that follow isolates and on those that do not, and
//!    every offset maps there and back.

use crate::bidi_intent::{Token, TokenKind, display_line, isolate_line, strong_direction, tokenize};
use crate::bidi_islands::{
    Island, adjust_islands, appears_at, caret_spot, display_line_with, insertion_island, isolate_with_islands,
    islands_after_typing, line_islands, screen_order,
};
use std::collections::HashMap;
use unicode_bidi::{BidiInfo, Level};

#[test]
fn words_inserted_into_numbers_keep_both_halves_at_the_caret() {
    use crate::bidi_islands::{extract, serialize};
    let mut checked = 0;
    let mut failures = Vec::new();
    for (template, rtl) in [
        ("تجربة الكتابة fgfg7عربي{}ffgfg", true), ("تجربة الكتابة عربي{}", true),
        ("תומר כתב לפני{}אחרי", true), ("این نسخه v{}عربی", true),
        ("ٹیسٹ ({}) 🙂", true), ("номер {} готов", false), ("αξία {} €", false),
        ("राशि {} रुपये", false), ("รหัส {} วันนี้", false), ("版本 {} 完成", false),
        ("تجربة الكتابة v{}عربي", true), ("التوقيت 09:{}:30", true),
        ("المبلغ −12,{}.50 €", true),
    ] {
        for digits in ["123456", "٨٨٨٨٨٨", "۱۲۳۴۵۶", "१२३४५६", "১২৩৪৫৬", "๑๒๓๔๕๖", "１２３４５６", "߁߂߃߄߅߆", "𞥑𞥒𞥓𞥔𞥕𞥖"] {
            let before = template.replace("{}", digits);
            let start = before.find(digits).unwrap();
            let old = screen_order(&before, rtl, &[], None);
            for index in [1, 3, 5] {
                let at = start + digits.char_indices().nth(index).unwrap().0;
                let prev = before[..at].char_indices().next_back().unwrap().0;
                let gap = old[&prev].max(old[&at]);
                assert_eq!(old[&prev].abs_diff(old[&at]), 1);
                for word in ["test", "عَرَبي", "שלום", "فارسی", "اردو", "тест", "λέξη", "हिन्दी", "বাংলা", "ไทย", "日本語", "한국어"] {
                    for whole in [true, false] {
                        let mut text = before.clone();
                        let mut islands = Vec::new();
                        let mut typed_bytes = 0;
                        let mut typing_rtl = false; // Start on an English keyboard.
                        for (i, c) in word.char_indices() {
                            let chunk = if whole { word } else { &word[i..i + c.len_utf8()] };
                            // Alternate first-click affinity. Subsequent keystrokes belong to the preceding character.
                            typing_rtl = chunk.chars().rev().find_map(strong_direction).unwrap_or(typing_rtl);
                            type_at(&mut text, &mut islands, at + typed_bytes, chunk, rtl, typing_rtl, typed_bytes > 0 || index == 3);
                            typed_bytes += chunk.len();
                            let order = screen_order(&text, rtl, &islands, None);
                            let added = word[..typed_bytes].chars().count();
                            let preserved = old.iter().all(|(&b, &rank)| {
                                let mapped = if b < at { b } else { b + typed_bytes };
                                order[&mapped] == if rank < gap { rank } else { rank + added }
                            });
                            if !preserved {
                                if failures.len() < 10 {
                                    failures.push(format!("{before} at {index}, typed {:?}, {whole}, {islands:?}", &word[..typed_bytes]));
                                }
                                break;
                            }
                            checked += 1;
                            if whole { break; }
                        }
                        let wire = serialize(&text, &islands);
                        let (bare, reloaded) = extract(&wire);
                        assert_eq!(bare, text);
                        assert_eq!(screen_order(&bare, rtl, &reloaded, None), screen_order(&text, rtl, &islands, None));
                        if !islands.is_empty() {
                            let visible = |s: &str, spans: &[Island]| {
                                let ranks = screen_order(s, rtl, spans, None);
                                let mut chars: Vec<_> = s.char_indices().filter(|(_, c)| !matches!(c, '\u{2066}'..='\u{2069}')).collect();
                                chars.sort_by_key(|(i, _)| ranks[i]);
                                chars.into_iter().map(|(_, c)| c).collect::<String>()
                            };
                            assert_eq!(visible(&text, &islands), visible(&wire, &[]), "{text}, {islands:?}");
                        }
                    }
                }
            }
        }
    }
    println!("{checked} word insertion states preserve both numeric halves and all surrounding characters");
    assert!(failures.is_empty(), "{failures:#?}");
}

/// The on-screen rank (left to right) of every character of `text` (by byte offset), as an
/// engine following the Unicode Bidirectional Algorithm draws `display` (its display form).
fn ranks(text: &str, display: &crate::bidi_intent::Isolated, rtl: bool, isolates: bool) -> HashMap<usize, usize> {
    let shown: String = if isolates {
        display.text.clone()
    } else {
        display.text.chars().map(|c| if matches!(c, '\u{2066}'..='\u{2069}') { '\u{2060}' } else { c }).collect()
    };
    let info = BidiInfo::new(&shown, Some(if rtl { Level::rtl() } else { Level::ltr() }));
    let Some(para) = info.paragraphs.first() else {
        return HashMap::new();
    };
    let levels = info.reordered_levels_per_char(para, para.range.clone());
    let order = BidiInfo::reorder_visual(&levels);
    let starts: Vec<usize> = shown.char_indices().map(|(i, _)| i).collect();
    // Display offsets of the text's own characters.
    let content: HashMap<usize, usize> =
        text.char_indices().map(|(i, _)| (display.to_display(i), i)).collect();
    let mut out = HashMap::new();
    let mut rank = 0;
    for &logical_char in &order {
        if let Some(&d) = starts.get(logical_char)
            && let Some(&offset) = content.get(&d)
        {
            out.insert(offset, rank);
            rank += 1;
        }
    }
    out
}

#[test]
fn edit_either_side_of_a_number_separator_then_delete_the_word() {
    for number in ["12:34", "12/34", "12.34", "12,34", "12-34", "١٢٫٣٤", "۱۲٬۳۴", "12\u{202f}34"] {
        let original = format!("السعر {number} اليوم");
        let separator = original.find(|c| matches!(c, ':' | '/' | '.' | ',' | '-' | '٫' | '٬' | '\u{202f}')).unwrap();
        let old = screen_order(&original, true, &[], None);
        for at in [separator, separator + original[separator..].chars().next().unwrap().len_utf8()] {
            for word in ["x", "ب", "code42", "ب٧٥", "aב"] {
                let mut text = original.clone();
                let mut spans = Vec::new();
                type_at(&mut text, &mut spans, at, word, true, word.chars().rev().find_map(strong_direction).unwrap(), true);
                let ranks = screen_order(&text, true, &spans, None);
                let prev = original[..at].char_indices().next_back().unwrap().0;
                let gap = old[&prev].max(old[&at]);
                assert_eq!(old[&prev].abs_diff(old[&at]), 1);
                for (&offset, &rank) in &old {
                    let new = if offset < at { offset } else { offset + word.len() };
                    let displaced = if rank >= gap { word.chars().count() } else { 0 };
                    assert_eq!(ranks[&new], rank + displaced, "{number} {word} at {at}");
                }
                text.replace_range(at..at + word.len(), "");
                adjust_islands(&mut spans, &text, at..at + word.len(), 0);
                assert_eq!(screen_order(&text, true, &spans, None), old);
            }
        }
    }
}

fn token_dir(text: &str, t: &Token) -> Option<bool> {
    match t.kind {
        TokenKind::RtlWord => Some(true),
        TokenKind::LtrWord | TokenKind::Number => Some(false),
        // Links, addresses and codes read left to right; mentions and tags by their first letter.
        TokenKind::Technical => {
            let s = &text[t.range.clone()];
            Some((s.starts_with('@') || s.starts_with('#')) && s.chars().find_map(strong_direction).unwrap_or(false))
        }
        _ => None,
    }
}

/// The runs of `s` by direction: right-to-left letters (with their marks), and everything
/// between them (left to right).
fn direction_runs(s: &str) -> Vec<(std::ops::Range<usize>, bool)> {
    let mut out: Vec<(std::ops::Range<usize>, bool)> = Vec::new();
    for (i, c) in s.char_indices() {
        let rtl = match strong_direction(c) {
            Some(d) => d,
            None if crate::bidi_intent::is_combining_mark(c) => out.last().is_some_and(|r| r.1),
            None => false,
        };
        match out.last_mut() {
            Some((r, d)) if *d == rtl => r.end = i + c.len_utf8(),
            _ => out.push((i..i + c.len_utf8(), rtl)),
        }
    }
    out
}

fn is_digit(c: char) -> bool {
    c.is_ascii_digit() || ('\u{0660}'..='\u{0669}').contains(&c) || ('\u{06F0}'..='\u{06F9}').contains(&c)
}

/// The problems a reader would see in `text` shown in a paragraph of direction `rtl` with
/// `islands`.
fn problems(text: &str, rtl: bool, islands: &[Island]) -> Vec<String> {
    let mut out = Vec::new();
    let display = display_line_with(text, rtl, islands, None);
    let r = ranks(text, &display, rtl, true);
    let rank = |o: usize| r.get(&o).copied();
    let span = |range: &std::ops::Range<usize>| -> Vec<usize> {
        text[range.clone()].char_indices().filter_map(|(i, _)| rank(range.start + i)).collect()
    };
    let in_order = |v: &[usize], ltr: bool| v.windows(2).all(|w| if ltr { w[1] == w[0] + 1 } else { w[0] == w[1] + 1 });
    // Tokens, cut where an island begins or ends inside one: the island says the parts belong
    // to different runs ("76" typed as 7 after an Arabic word, then 6 of "6df").
    let bounds: Vec<usize> = islands.iter().flat_map(|i| [i.range.start, i.range.end]).collect();
    // The direction a piece of a cut token reads in: its innermost island's.
    let mut piece_dir: HashMap<usize, bool> = HashMap::new();
    let tokens: Vec<Token> = tokenize(text)
        .into_iter()
        .flat_map(|t| {
            let mut cuts: Vec<usize> = bounds.iter().copied().filter(|&b| t.range.start < b && b < t.range.end).collect();
            cuts.sort_unstable();
            cuts.dedup();
            let mut parts = Vec::new();
            let mut from = t.range.start;
            for c in cuts.into_iter().chain(std::iter::once(t.range.end)) {
                let piece = &text[from..c];
                let cut = from != t.range.start || c != t.range.end;
                let kind = match t.kind {
                    _ if !cut => t.kind,
                    TokenKind::Number | TokenKind::Technical | TokenKind::LtrWord | TokenKind::RtlWord => {
                        if piece.chars().all(|ch| is_digit(ch) || !ch.is_alphanumeric()) && piece.chars().any(is_digit) {
                            TokenKind::Number
                        } else {
                            if let Some(island) = islands
                                .iter()
                                .filter(|i| i.range.start <= from && c <= i.range.end)
                                .min_by_key(|i| i.range.len())
                            {
                                piece_dir.insert(from, island.rtl);
                            }
                            TokenKind::Technical
                        }
                    }
                    k => k,
                };
                parts.push(Token { range: from..c, kind });
                from = c;
            }
            parts
        })
        .collect();

    // 1. Tokens stay whole and in their own order.
    for t in &tokens {
        let s = &text[t.range.clone()];
        match t.kind {
            TokenKind::RtlWord | TokenKind::LtrWord | TokenKind::Technical => {
                let Some(dir_rtl) = piece_dir.get(&t.range.start).copied().or_else(|| token_dir(text, t)) else { continue };
                // A token with letters of both directions (a link with an Arabic segment, an
                // insertion in a code): each run of one direction stays whole in its own
                // order, and the runs follow one another in the token's order.
                let segments = direction_runs(s);
                if segments.len() <= 1 {
                    // One direction: its own order (Arabic letters right to left, whatever is
                    // around them).
                    let own_rtl = s.chars().find_map(strong_direction).unwrap_or(dir_rtl);
                    if !in_order(&span(&t.range), !own_rtl) {
                        out.push(format!("word {s:?} scrambled"));
                    }
                    continue;
                }
                let mut blocks: Vec<(usize, usize)> = Vec::new();
                for (seg, seg_rtl) in &segments {
                    let range = t.range.start + seg.start..t.range.start + seg.end;
                    let v: Vec<usize> = text[range.clone()]
                        .char_indices()
                        .filter(|&(_, c)| c.is_alphanumeric())
                        .filter_map(|(i, _)| rank(range.start + i))
                        .collect();
                    let sorted_ok = v.windows(2).all(|w| if *seg_rtl { w[0] > w[1] } else { w[0] < w[1] });
                    if !sorted_ok {
                        out.push(format!("segment {:?} of {s:?} scrambled", &text[range.clone()]));
                    }
                    if let (Some(lo), Some(hi)) = (v.iter().min(), v.iter().max()) {
                        blocks.push((*lo, *hi));
                    }
                }
                let ordered = blocks.windows(2).all(|w| if dir_rtl { w[1].1 < w[0].0 } else { w[0].1 < w[1].0 });
                if !ordered {
                    out.push(format!("segments of {s:?} out of order"));
                }
            }
            TokenKind::Number => {
                // Every group of digits (with the separators inside it) left to right, the
                // token in one piece; a leading sign before its digits.
                let v = span(&t.range);
                let (lo, hi) = (v.iter().min().copied().unwrap_or(0), v.iter().max().copied().unwrap_or(0));
                if hi - lo + 1 != v.len() {
                    out.push(format!("number {s:?} split"));
                }
                let mut group: Vec<usize> = Vec::new();
                let chars: Vec<(usize, char)> = s.char_indices().collect();
                for (k, &(i, c)) in chars.iter().enumerate() {
                    let inner_sep = matches!(c, '.' | ',' | ':' | '/' | '-' | '٫' | '٬')
                        && k > 0
                        && chars.get(k + 1).is_some_and(|n| is_digit(n.1))
                        && is_digit(chars[k - 1].1);
                    if is_digit(c) || inner_sep {
                        group.extend(rank(t.range.start + i));
                    } else {
                        if !in_order(&group, true) {
                            out.push(format!("digits of {s:?} reversed"));
                        }
                        group.clear();
                    }
                }
                if !in_order(&group, true) {
                    out.push(format!("digits of {s:?} reversed"));
                }
                if let Some(&(_, sign)) = chars.first()
                    && matches!(sign, '-' | '+' | '−')
                    && chars.get(1).is_some_and(|c| is_digit(c.1))
                    && let (Some(a), Some(b)) = (rank(t.range.start), rank(t.range.start + sign.len_utf8()))
                    && a > b
                {
                    out.push(format!("sign of {s:?} after its digits"));
                }
            }
            _ => {}
        }
    }

    // Words and numbers with what lies between them.
    let items: Vec<(&Token, bool)> =
        tokens.iter().filter_map(|t| token_dir(text, t).map(|d| (t, d))).collect();
    let only_spaces = |a: &Token, b: &Token| text[a.range.end..b.range.start].chars().all(|c| c == ' ');
    let single_space = |a: &Token, b: &Token| &text[a.range.end..b.range.start] == " ";
    let inside_island = |t: &Token| islands.iter().any(|i| i.range.start <= t.range.start && t.range.end <= i.range.end);
    let before = |a: &Token, b: &Token, ltr: bool| -> bool {
        // `a` comes before `b` in reading order `ltr`.
        let (va, vb) = (span(&a.range), span(&b.range));
        let (amax, amin) = (va.iter().max().copied().unwrap_or(0), va.iter().min().copied().unwrap_or(0));
        let (bmin, bmax) = (vb.iter().min().copied().unwrap_or(0), vb.iter().max().copied().unwrap_or(0));
        if ltr { amax < bmin } else { bmax < amin }
    };
    for w in items.windows(2) {
        let ((a, da), (b, db)) = (w[0], w[1]);
        if inside_island(a) || inside_island(b) {
            continue;
        }
        // Links, file names and codes next to a word are words of its phrase ("4K TV").
        let words = |t: &Token| match t.kind {
            TokenKind::RtlWord | TokenKind::LtrWord => true,
            TokenKind::Technical => !text[t.range.clone()].starts_with(['@', '#']),
            _ => false,
        };
        let spelled = |t: &Token| t.kind != TokenKind::Technical;
        // 2. Two words of the other direction in a row read in that direction.
        if words(a) && words(b) && (spelled(a) || spelled(b)) && da == db && da != rtl && only_spaces(a, b) && !before(a, b, !da) {
            out.push(format!("phrase {:?} {:?} out of order", &text[a.range.clone()], &text[b.range.clone()]));
        }
        // A number after a word of the other direction stays with it ("iPhone 15"), unless
        // it is one of a run of numbers.
        let lone = |t: &Token| {
            let k = items.iter().position(|(x, _)| std::ptr::eq(*x, t)).unwrap_or(0);
            let num = |j: usize| items.get(j).is_some_and(|(x, _)| x.kind == TokenKind::Number);
            !(num(k + 1) && single_space(t, items[k + 1].0)) && !(k > 0 && num(k - 1) && single_space(items[k - 1].0, t))
        };
        if words(a) && spelled(a) && da != rtl && b.kind == TokenKind::Number && single_space(a, b) && lone(b) && !before(a, b, !da) {
            out.push(format!("number {:?} left its word {:?}", &text[b.range.clone()], &text[a.range.clone()]));
        }
        // Inside Arabic or Hebrew, a number before an English word is its quantity ("5 GB"); a time is
        // not, and stays with the words before it ("בשעה 10:30 Zoom"), but for "10:30 PM".
        if rtl && a.kind == TokenKind::Number && words(b) && spelled(b) && !db && single_space(a, b) && lone(a) {
            let half_of_day = ["am", "pm"].contains(&text[b.range.clone()].to_lowercase().as_str());
            let quantity = !text[a.range.clone()].contains(':') || half_of_day;
            if !before(a, b, quantity) {
                out.push(format!("quantity or time {:?} {:?} out of order", &text[a.range.clone()], &text[b.range.clone()]));
            }
        }
        // A number joined to a word of the other direction by a hyphen is drawn with it ("ב-10").
        let between = &text[a.range.end..b.range.start];
        let free = text[..a.range.start].chars().next_back().is_none_or(char::is_whitespace);
        if words(a) && spelled(a) && da != rtl && free && b.kind == TokenKind::Number && between == "-" && !before(a, b, !da) {
            out.push(format!("number {:?} left its word {:?}", &text[b.range.clone()], &text[a.range.clone()]));
        }
        // Where the line goes on in its own direction, its commas and closing quotes are on the
        // far side of what they follow.
        if db == rtl {
            for (k, c) in between.char_indices().take_while(|c| !c.1.is_whitespace()) {
                let beyond = |m: usize| span(&a.range).iter().all(|&w| if rtl { m < w } else { m > w });
                if matches!(c, ',' | ';' | '"' | '»' | '،') && !rank(a.range.end + k).is_some_and(beyond) {
                    out.push(format!("{c:?} after {:?} is on its other side", &text[a.range.clone()]));
                }
            }
        }
    }

    // 3. Islands read in their own direction, word after word.
    for island in islands {
        let inner: Vec<&Token> = tokens
            .iter()
            .filter(|t| matches!(t.kind, TokenKind::RtlWord | TokenKind::LtrWord) && island.range.start <= t.range.start && t.range.end <= island.range.end)
            .collect();
        for w in inner.windows(2) {
            if only_spaces(w[0], w[1]) && !before(w[0], w[1], !island.rtl) {
                out.push(format!("island {:?}: {:?} {:?} out of order", &text[island.range.clone()], &text[w[0].range.clone()], &text[w[1].range.clone()]));
            }
        }
    }

    // 4. The same on engines without isolates; offsets map there and back.
    let all = line_islands(text, rtl, islands, None);
    let intended = ranks(text, &isolate_with_islands(text, rtl, &all), rtl, true);
    if ranks(text, &display, rtl, false) != intended || r != intended {
        out.push("differs from the isolated layout".to_string());
    }
    for (i, _) in text.char_indices() {
        if display.to_logical(display.to_display(i)) != i {
            out.push(format!("offset {i} does not map back"));
            break;
        }
    }
    out
}

const RTL_FRAMES: &[&str] = &[
    "אכלתי {}, והלכתי", "השיר \"{}\" יפה", "קראתי את \"{}\", ואז הלכתי", "شفت {}. وبعدين رحت",
    "اشتريت {} أمس", "{} هو الأفضل", "قال لي إن {} وصل اليوم", "عندي {}", "دفعت 50$ مقابل {} يا جماعة",
    "الاجتماع {} في المكتب", "קניתי {} אתמול", "{} זה הכי טוב", "יש לי {} בבית", "من {} را خریدم",
    "میں نے {} خریدا", "شو رأيك ب {}؟", "الموعد {} إن شاء الله", "سعر {} صار ٢٠٠ ريال",
    "صار عمري ٢٥ سنة و {}", "ב-2026 {} יהיה מוכן", "({}) مهم جداً", "قال «{}» وضحك", "😂 {} 😂",
    "{} 🔥🔥 يا شباب", "الرقم {}، تمام؟", "اكتب {} هنا: ١٠ مرات", "בשעה 10:30 {} נפגשים",
];

const LTR_FRAMES: &[&str] =
    &[
        "I saw {}, then left", "He wrote \"{}\" and left",
        "I bought {} yesterday", "{} is the best", "Meet me at {} tomorrow", "J'ai acheté {} hier", "The word {} means hello",
        "Total: {} only", "Ich habe {} gekauft", "Compré {} en 2026", "Bugün {} aldım", "({}) is important", "He said «{}» and left",
        "🔥 {} 🔥", "Room 12, {}, floor 3",
    ];

const LTR_THINGS: &[&str] = &[
    "iPhone 15 Pro", "Windows 11", "PS5", "COVID-19", "GPT-4o", "Python 3.12", "5 GB", "100 km",
    "3.5 kg", "10:30 PM", "2026-12-01", "01/12/2026", "+972-50-123-4567", "050 123 4567", "$50",
    "50%", "€1,200.50", "10-20", "-5", "2+2=4", "1st place", "v2.0", "#2026", "@ali_99",
    "https://example.com/a/1", "the new MacBook Air", "hello world", "e-mail", "don't", "😀 2 times",
    "Google Meet", "AirPods Pro 2", "3 iPhones", "Chapter 7", "item #42", "x2", "4K TV", "Room 101B",
    "1,000,000", "0.5", "5°C", "\u{2212}5", "≈5", "½ kg", "5k", "10am", "+1 (555) 123-4567", "12:00–14:00",
    "Straße 5", "año 2026", "İstanbul 34", "ext. 123", "№5", "Level 3 of 10", "e.g. 2 or 3", "A/B testing",
    "GPT-4 Turbo", "send report.pdf please", "node.js server v2.0", "iPhone15 Pro Max", "the R2-D2 toy",
    "C++ 20", "user@mail.com", "R2-D2", "Mac OS X 10.15", "Model 3 vs Model Y", "3-2-1 go",
];

const RTL_THINGS: &[&str] = &[
    "ל-20 איש", "الفصل 3-5", "الساعة-10:30",
    "مرحبا بالعالم", "الساعة ٨ مساءً", "١٠٠ ريال", "٣:٤٥", "٢٠٢٦/١٢/٠١", "שלום עולם", "ב-10:30",
    "۱۲۳ تومان", "٥٠٪", "@محمد", "#يلا", "سورة 5", "الفصل ٣", "شارع 15", "-٥ درجات",
    "١٢٫٥ كيلو", "۱۴۰۲/۰۸/۱۵", "٣:٤٥ م", "ال 5 الأوائل", "طابق ٣ من ١٠", "ج.م 500", "عمارة ١٢ شقة ٤",
    "שעה 10:30 בערב", "מחיר ₪50", "פרק 3",
];

/// Every line of the corpus, with its paragraph direction.
fn corpus() -> Vec<(String, bool)> {
    let mut out = Vec::new();
    for frame in RTL_FRAMES {
        for thing in LTR_THINGS {
            out.push((frame.replace("{}", thing), true));
        }
    }
    for frame in LTR_FRAMES {
        for thing in RTL_THINGS {
            out.push((frame.replace("{}", thing), false));
        }
    }
    // Two things in one line, and things next to each other.
    for (k, a) in LTR_THINGS.iter().enumerate() {
        let b = LTR_THINGS[(k * 7 + 3) % LTR_THINGS.len()];
        out.push((format!("قارنت {a} مع {b} اليوم"), true));
        out.push((format!("עדיף {a} או {b}?"), true));
    }
    for (k, a) in RTL_THINGS.iter().enumerate() {
        let b = RTL_THINGS[(k * 5 + 2) % RTL_THINGS.len()];
        out.push((format!("Compare {a} and {b} please"), false));
    }
    // Every typing state of each line (word by word).
    let mut states = Vec::new();
    for (line, rtl) in &out {
        let words: Vec<&str> = line.split(' ').collect();
        for n in 1..words.len() {
            states.push((words[..n].join(" "), *rtl));
        }
    }
    out.extend(states);
    out
}

#[test]
fn mixed_lines_read_right_in_every_combination() {
    let corpus = corpus();
    let mut failures: Vec<String> = Vec::new();
    for (text, rtl) in &corpus {
        for p in problems(text, *rtl, &[]) {
            failures.push(format!("[{}] {text}: {p}", if *rtl { "R" } else { "L" }));
        }
    }
    failures.sort();
    failures.dedup();
    for f in failures.iter() {
        println!("{f}");
    }
    println!("{} lines, {} problems", corpus.len(), failures.len());
    assert!(failures.is_empty());
}

/// Types `typed` at `at`, as the composer does.
fn type_into(text: &mut String, islands: &mut Vec<Island>, at: usize, typed: &str, rtl: bool) {
    let new = insertion_island(text, at, typed, rtl, islands);
    text.insert_str(at, typed);
    islands.extend(new);
    adjust_islands(islands, text, at..at, typed.len());
}

#[test]
fn insertions_read_right_in_every_combination() {
    let mut failures: Vec<String> = Vec::new();
    let mut lines = 0;
    // An Arabic word typed between the words, or inside a word, of every multi-part thing in
    // an Arabic sentence; an English word typed inside every Arabic thing in an English one.
    for (frames, things, rtl, word) in
        [(RTL_FRAMES, LTR_THINGS, true, "عربي"), (LTR_FRAMES, RTL_THINGS, false, "big")]
    {
        for frame in frames.iter().take(6) {
            for thing in things.iter() {
                let line = frame.replace("{}", thing);
                let start = line.find(thing).unwrap_or(0);
                // Every offset strictly inside the thing that is a word boundary or inside a
                // word.
                let offsets: Vec<usize> = thing.char_indices().map(|(i, _)| start + i).filter(|&o| o > start).collect();
                for at in offsets {
                    let mut text = line.clone();
                    let mut islands = Vec::new();
                    let typed = if text[..at].ends_with(' ') { format!("{word} ") } else { word.to_string() };
                    type_into(&mut text, &mut islands, at, &typed, rtl);
                    lines += 1;
                    for p in problems(&text, rtl, &islands) {
                        failures.push(format!("[{}] {text} (island {:?}): {p}", if rtl { "R" } else { "L" }, islands.iter().map(|i| &text[i.range.clone()]).collect::<Vec<_>>()));
                    }
                }
            }
        }
    }
    failures.sort();
    failures.dedup();
    for f in failures.iter() {
        println!("{f}");
    }
    println!("{lines} insertions, {} problems", failures.len());
    assert!(failures.is_empty());
}

#[test]
fn the_display_corpus_checks_its_own_checks() {
    // The checks catch what they are meant to: a line shown without its isolates on an
    // engine that ignores them scrambles the inserted word's order.
    let text = "كتابة عربي وانجليزي eعديb";
    let plain = isolate_line(text, true);
    let without = ranks(text, &plain, true, false);
    let e = text.find('e').unwrap_or(0);
    let b = text.find('b').unwrap_or(0);
    assert!(without[&e] > without[&b], "an engine without isolates puts b left of e");
    assert!(problems(text, true, &[]).is_empty());
    let pinned = display_line(text, true);
    let shown = ranks(text, &pinned, true, false);
    assert!(shown[&e] < shown[&b]);
}

/// Time per line of the display pipeline (run in release: `cargo test --release -p
/// hushpeer-core --lib display_timing -- --ignored --nocapture`).
#[test]
#[ignore]
fn display_timing() {
    let corpus = corpus();
    let time = |f: &dyn Fn(&str, bool)| {
        let start = std::time::Instant::now();
        for (text, rtl) in &corpus {
            f(text, *rtl);
        }
        start.elapsed().as_secs_f64() * 1e6 / corpus.len() as f64
    };
    let iso = time(&|t, r| {
        std::hint::black_box(isolate_line(t, r));
    });
    let full = time(&|t, r| {
        std::hint::black_box(display_line(t, r));
    });
    println!("TIMING {} lines: isolate_line {iso:.1} µs/line, display_line (islands, inference, pinning) {full:.1} µs/line", corpus.len());
}

/// Types `typed` at `at` as the composer does, with a keyboard of direction `typing_rtl`: an
/// insertion inside a phrase makes an island, a number follows the language being typed.
fn type_with(text: &mut String, islands: &mut Vec<Island>, at: usize, typed: &str, para_rtl: bool, typing_rtl: bool) {
    type_at(text, islands, at, typed, para_rtl, typing_rtl, true);
}

/// Types `typed` at `at` with the caret against the character before it (`caret_before`) or
/// after it, as the composer does (`islands_after_typing`).
fn type_at(text: &mut String, islands: &mut Vec<Island>, at: usize, typed: &str, para_rtl: bool, typing_rtl: bool, caret_before: bool) {
    let before = text.clone();
    text.insert_str(at, typed);
    *islands = islands_after_typing(&before, text, islands, at, typed, (para_rtl, para_rtl), Some(typing_rtl), caret_before, None);
}

/// Whether the characters at `number` sit right next to those at `word`, on the side the
/// word's language reads on to.
fn reads_on(text: &str, rtl: bool, islands: &[Island], word: std::ops::Range<usize>, number: std::ops::Range<usize>, word_rtl: bool) -> bool {
    let order = screen_order(text, rtl, islands, None);
    let ranks = |r: std::ops::Range<usize>| -> Vec<usize> {
        text[r.clone()].char_indices().filter_map(|(i, _)| order.get(&(r.start + i)).copied()).collect()
    };
    let (w, mut n) = (ranks(word), ranks(number));
    n.sort_unstable();
    let contiguous = n.windows(2).all(|x| x[1] == x[0] + 1);
    let (lo, hi) = (w.iter().min().copied().unwrap_or(0), w.iter().max().copied().unwrap_or(0));
    contiguous && if word_rtl { n.last().is_some_and(|&x| x + 1 == lo) } else { n.first().is_some_and(|&x| x == hi + 1) }
}

/// Each line of the corpus typed letter by letter at its end, as the composer does it, reads as it
/// does when it arrives finished: typing in order says nothing the line does not say itself.
#[test]
fn a_line_typed_in_order_reads_as_the_finished_line() {
    let mut failures = Vec::new();
    let mut lines = 0;
    for (frames, things, rtl) in [(RTL_FRAMES, LTR_THINGS, true), (LTR_FRAMES, RTL_THINGS, false)] {
        for line in frames.iter().flat_map(|f| things.iter().map(|t| f.replace("{}", t))) {
            lines += 1;
            let (mut text, mut islands, mut language) = (String::new(), Vec::new(), rtl);
            for c in line.chars() {
                language = strong_direction(c).unwrap_or(language);
                let at = text.len();
                type_with(&mut text, &mut islands, at, c.encode_utf8(&mut [0; 4]), rtl, language);
            }
            // As it is drawn in the box, and as the receiver gets it, with its islands in the text.
            let sent = crate::bidi_islands::serialize(&text, &islands);
            let received = screen_order(&sent, rtl, &[], None);
            let mut letters: Vec<usize> =
                sent.char_indices().filter(|c| !matches!(c.1, '\u{2066}'..='\u{2069}')).filter_map(|c| received.get(&c.0).copied()).collect();
            let finished = screen_order(&text, rtl, &[], None);
            let mut expected: Vec<usize> = text.char_indices().filter_map(|c| finished.get(&c.0).copied()).collect();
            for ranks in [&mut letters, &mut expected] {
                let mut sorted = ranks.clone();
                sorted.sort_unstable();
                ranks.iter_mut().for_each(|r| *r = sorted.partition_point(|x| x < r));
            }
            if screen_order(&text, rtl, &islands, None) != finished || letters != expected {
                let islands: Vec<_> = islands.iter().map(|i| (i.rtl, &text[i.range.clone()])).collect();
                failures.push(format!("[{}] {text}: {islands:?}", if rtl { "R" } else { "L" }));
            }
        }
    }
    for f in failures.iter().take(60) {
        println!("{f}");
    }
    println!("{lines} lines typed in order, {} read another way", failures.len());
    assert!(failures.is_empty());
}

#[test]
fn numbers_typed_follow_the_language_being_typed() {
    // The owner's case: "df56df" in an Arabic sentence, "عربي" typed between 5 and 6, then 7
    // with the Arabic keyboard: the 7 goes on the Arabic word's left, not into "6df".
    let mut text = "تجربة الكتابة df56df عربي".to_string();
    let mut islands = Vec::new();
    let mut at = text.find("6df").unwrap_or(0);
    for c in ["ع", "ر", "ب", "ي"] {
        type_with(&mut text, &mut islands, at, c, true, true);
        at += c.len();
    }
    let word = at - "عربي".len()..at;
    for d in ["7", "8"] {
        type_with(&mut text, &mut islands, at, d, true, true);
        at += d.len();
        assert!(reads_on(&text, true, &islands, word.clone(), word.end..at, true), "{text}: {islands:?}");
        assert!(problems(&text, true, &islands).is_empty(), "{text}: {:?}", problems(&text, true, &islands));
    }
    assert!(text.contains("df5عربي786df"));
    // It stays when the sentence goes on.
    let end = text.len();
    type_with(&mut text, &mut islands, end, " عربي", true, true);
    assert!(reads_on(&text, true, &islands, word.clone(), word.end..at, true), "{text}: {islands:?}");

    // Every word of every thing, with the other language typed inside it and then a number in
    // that language, in both directions.
    let mut failures = Vec::new();
    let mut cases = 0;
    for (frames, things, rtl, word) in [(RTL_FRAMES, LTR_THINGS, true, "عربي"), (LTR_FRAMES, RTL_THINGS, false, "big")] {
        for frame in frames.iter().take(5) {
            for thing in things.iter() {
                let line = frame.replace("{}", thing);
                let start = line.find(thing).unwrap_or(0);
                // Offsets strictly inside a word of the thing.
                let inner: Vec<usize> = thing
                    .char_indices()
                    .filter(|&(i, c)| i > 0 && c.is_alphanumeric() && thing[..i].chars().next_back().is_some_and(char::is_alphanumeric))
                    .map(|(i, _)| start + i)
                    .collect();
                for at0 in inner {
                    let mut text = line.clone();
                    let mut islands = Vec::new();
                    let mut at = at0;
                    for c in word.chars() {
                        let s = c.to_string();
                        type_with(&mut text, &mut islands, at, &s, rtl, rtl);
                        at += s.len();
                    }
                    let w = at0..at;
                    let n0 = at;
                    for d in ["7", "5"] {
                        type_with(&mut text, &mut islands, at, d, rtl, rtl);
                        at += d.len();
                    }
                    // The sentence goes on after the number.
                    let end = text.len();
                    type_with(&mut text, &mut islands, end, if rtl { " تمام" } else { " ok" }, rtl, rtl);
                    cases += 1;
                    if !reads_on(&text, rtl, &islands, w.clone(), n0..at, rtl) {
                        failures.push(format!("[{}] {text}: the number does not follow {:?}", if rtl { "R" } else { "L" }, &text[w.clone()]));
                    }
                    for p in problems(&text, rtl, &islands) {
                        failures.push(format!("[{}] {text}: {p}", if rtl { "R" } else { "L" }));
                    }
                }
            }
        }
    }
    failures.sort();
    failures.dedup();
    for f in &failures {
        println!("{f}");
    }
    println!("{cases} numbers typed after an insertion, {} problems", failures.len());
    assert!(failures.is_empty());

    // Where the number already lands on the word's reading side, nothing is added.
    for (text, rtl, typing_rtl) in [("عندي", true, true), ("hello", false, false), ("قلت hello", true, false), ("I have عربي", false, false)] {
        let mut t = text.to_string();
        let mut islands = Vec::new();
        let at = t.len();
        type_with(&mut t, &mut islands, at, "5", rtl, typing_rtl);
        assert!(islands.is_empty(), "{t}: {islands:?}");
    }
    // In an English sentence, "5" typed with the Arabic keyboard after an Arabic word goes on
    // its left; with the English keyboard (above), on the right, as before.
    let mut t = "I have عربي".to_string();
    let mut islands = Vec::new();
    let at = t.len();
    type_with(&mut t, &mut islands, at, "5", false, true);
    let word = t.find('ع').unwrap_or(0)..at;
    assert!(reads_on(&t, false, &islands, word, at..t.len(), true), "{t}: {islands:?}");
}

/// States to type into: lines with an insertion inside a word and a number typed in the
/// inserted language (islands of both kinds), and plain lines. `step` thins them out.
fn typing_states(step: usize) -> Vec<(String, Vec<Island>, bool)> {
    let mut out = Vec::new();
    for (frames, things, rtl, word) in [(RTL_FRAMES, LTR_THINGS, true, "عربي"), (LTR_FRAMES, RTL_THINGS, false, "big")] {
        for frame in frames.iter().take(3) {
            for (k, thing) in things.iter().enumerate() {
                if k % step != 0 {
                    continue;
                }
                let line = frame.replace("{}", thing);
                out.push((line.clone(), Vec::new(), rtl));
                let start = line.find(thing).unwrap_or(0);
                let Some(at0) = thing
                    .char_indices()
                    .find(|&(i, c)| i > 0 && c.is_alphanumeric() && thing[..i].chars().next_back().is_some_and(char::is_alphanumeric))
                    .map(|(i, _)| start + i)
                else {
                    continue;
                };
                let mut text = line.clone();
                let mut islands = Vec::new();
                let mut at = at0;
                for c in word.chars().map(String::from).chain(["7".to_string()]) {
                    type_with(&mut text, &mut islands, at, &c, rtl, rtl);
                    at += c.len();
                }
                out.push((text, islands, rtl));
            }
        }
    }
    // The owner's lines.
    let mut text = "تجربة كتابة العربي مع english".to_string();
    let mut islands = Vec::new();
    let mut at = text.find("lish").unwrap_or(0);
    for c in ["ا", "ش", "غ", "ا", "ل", "7"] {
        type_with(&mut text, &mut islands, at, c, true, true);
        at += c.len();
    }
    out.push((text, islands, true));
    out
}

/// Types a digit (in either language), an Arabic letter and a Latin letter at every caret
/// position of every state, with the caret on either side, and returns what did not appear
/// at the caret.
fn typing_at_every_caret(step: usize) -> (usize, Vec<String>) {
    let mut failures = Vec::new();
    let mut cases = 0;
    for (text, islands, rtl) in typing_states(step) {
        let offsets: Vec<usize> = text.char_indices().map(|(i, _)| i).chain(std::iter::once(text.len())).collect();
        for &at in &offsets {
            for caret_before in [true, false] {
                if caret_spot(&text, rtl, &islands, None, at, caret_before).is_none() {
                    continue;
                }
                for (typed, typing_rtl) in [("8", true), ("8", false), ("ب", true), ("x", false)] {
                    let spot = caret_spot(&text, rtl, &islands, None, at, caret_before);
                    let mut t = text.clone();
                    let mut isl = islands.clone();
                    type_at(&mut t, &mut isl, at, typed, rtl, typing_rtl, caret_before);
                    let Some(spot) = spot else { continue };
                    if !crate::bidi_islands::continues_at_caret(&text[spot.anchor.clone()], typed, Some(typing_rtl)) {
                        continue;
                    }
                    let shift = |x: usize| if x >= at && !caret_before { x + typed.len() } else { x };
                    let spot = crate::bidi_islands::CaretSpot { anchor: shift(spot.anchor.start)..shift(spot.anchor.end), right: spot.right };
                    cases += 1;
                    if !appears_at(&t, rtl, &isl, None, &(at..at + typed.len()), &spot) {
                        failures.push(format!(
                            "[{}] {:?} at {at} ({}, {} keyboard), after {:?} on its {} side -> {t}",
                            if rtl { "R" } else { "L" },
                            typed,
                            if caret_before { "after" } else { "before" },
                            if typing_rtl { "RTL" } else { "LTR" },
                            t.get(spot.anchor.clone()).unwrap_or("?"),
                            if spot.right { "right" } else { "left" },
                        ));
                    }
                }
            }
        }
    }
    (cases, failures)
}

#[test]
fn typing_appears_where_the_caret_is() {
    let (cases, failures) = typing_at_every_caret(9);
    for f in failures.iter().take(40) {
        println!("{f}");
    }
    println!("{cases} keystrokes at every caret position, {} not at the caret", failures.len());
    assert!(failures.is_empty());
}

/// The full run (`cargo test --release -p hushpeer-core --lib typing_everywhere_full -- --ignored --nocapture`).
#[test]
#[ignore]
fn typing_everywhere_full() {
    println!("{} states", typing_states(1).len());
    let (cases, failures) = typing_at_every_caret(1);
    for f in failures.iter().take(80) {
        println!("{f}");
    }
    println!("{cases} keystrokes at every caret position, {} not at the caret", failures.len());
    assert!(failures.is_empty());
}
