//! Islands: a phrase of one direction that reads as one unit, with what was put inside it.
//!
//! "hello عربي world" inside an Arabic sentence can be two English words with an Arabic word
//! between them (read right to left, as the sentence: "world", "عربي", "hello" from the left) or
//! the English phrase "hello world" with an Arabic word inside it (read "hello عربي world" from
//! the left). The characters are the same; what differs is how the text was made, or what it
//! means. Three sources of that knowledge, strongest first:
//!
//! 1. **How it was written.** The composer sees edits: typing the paragraph's language inside a
//!    phrase of the other language makes that phrase an island (`SmartInput`). The island goes
//!    out with the message as Unicode isolates ([`serialize`]), so every receiver reads what
//!    the writer saw, and an edit gets it back ([`extract`]).
//! 2. **Grammar** ([`inferred_islands`]). A phrase of the other language embedded in a sentence
//!    is a whole phrase of that language (the matrix-language frame model of code-switching:
//!    embedded-language islands are well-formed constituents). An English stretch cannot end on
//!    "the", "my", "of", "and", "is" ...: when it does and an English word follows a short run
//!    of the paragraph's language, that run is inside the English phrase ("the عربي version").
//! 3. **The conversation** ([`PhraseMemory`]). Words seen next to each other in the conversation
//!    ("hello world") that come back with a short run of the other language between them are
//!    that phrase with an insertion.
//!
//! [`display_line_with`] lays a line out with its islands: each island is one opaque word for
//! the phrase rules of `isolate_line` outside it, and is laid out inside in its own direction,
//! as a paragraph of its own (recursively, so islands nest).

use crate::bidi_intent::{is_combining_mark, 
    Isolated, MAX_PINNED_LEVEL, TokenKind, is_decimal_digit, is_ltr_function, is_rtl_function, isolate_line_framed, normalize_rtl, pin_levels,
    strong_direction, word_tokens,
};
use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::ops::Range;
use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

const LRI: char = '\u{2066}';
const RLI: char = '\u{2067}';
const FSI: char = '\u{2068}';
const PDI: char = '\u{2069}';

/// A phrase that reads as one unit in its own direction, whatever is inside it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Island {
    /// Byte range of the phrase in the text (in the text without isolate controls, for the
    /// composer; between its controls, for text that carries them).
    pub range: Range<usize>,
    pub rtl: bool,
}

// ---------------------------------------------------------------------------------------------
// Islands carried by the text: Unicode isolates.
// ---------------------------------------------------------------------------------------------

/// The isolates `text` itself carries (LRI, RLI or FSI ... PDI, nested ones too), as islands
/// between their controls. An FSI takes its first letter's direction; an isolate left open runs
/// to the end of the text.
pub fn content_islands(text: &str) -> Vec<Island> {
    let mut out = Vec::new();
    let mut open: Vec<(usize, char)> = Vec::new();
    for (i, c) in text.char_indices() {
        match c {
            LRI | RLI | FSI => open.push((i + c.len_utf8(), c)),
            PDI => {
                if let Some((start, opener)) = open.pop() {
                    out.push(Island { range: start..i, rtl: isolate_direction(opener, &text[start..i]) });
                }
            }
            _ => {}
        }
    }
    while let Some((start, opener)) = open.pop() {
        out.push(Island { range: start..text.len(), rtl: isolate_direction(opener, &text[start..]) });
    }
    out.sort_by_key(|i| (i.range.start, std::cmp::Reverse(i.range.end)));
    out
}

fn isolate_direction(opener: char, inside: &str) -> bool {
    match opener {
        RLI => true,
        LRI => false,
        _ => inside.chars().find_map(strong_direction).unwrap_or(false),
    }
}

/// `text` with each island wrapped in an isolate of its direction (RLI or LRI ... PDI), for
/// sending: every reader then sees the structure the writer saw. Islands that cross, or fall
/// outside the text or inside a character, are left out.
pub fn serialize(text: &str, islands: &[Island]) -> String {
    let valid = well_formed(text, islands);
    if valid.is_empty() {
        return text.to_string();
    }
    let mut events: Vec<(usize, u8, char)> = Vec::new();
    for island in &valid {
        // At one offset: closers first, then openers of longer islands before shorter ones.
        events.push((island.range.end, 0, PDI));
        events.push((island.range.start, 1, if island.rtl { RLI } else { LRI }));
    }
    events.sort_by_key(|&(at, order, _)| (at, order));
    // Openers at one offset must open the outer island first: sort them by decreasing end.
    let mut out = String::with_capacity(text.len() + events.len() * 3);
    let mut cursor = 0;
    let mut k = 0;
    while k < events.len() {
        let at = events[k].0;
        out.push_str(&text[cursor..at]);
        cursor = at;
        let closers = events[k..].iter().take_while(|e| e.0 == at && e.1 == 0).count();
        for _ in 0..closers {
            out.push(PDI);
        }
        k += closers;
        let mut openers: Vec<&Island> = valid.iter().filter(|i| i.range.start == at).collect();
        openers.sort_by_key(|i| std::cmp::Reverse(i.range.end));
        for island in &openers {
            out.push(if island.rtl { RLI } else { LRI });
        }
        k += events[k..].iter().take_while(|e| e.0 == at && e.1 == 1).count();
    }
    out.push_str(&text[cursor..]);
    out
}

/// `text` without its isolate controls, and the islands they marked (in the bare text), for
/// editing a message in the composer: the inverse of [`serialize`].
pub fn extract(text: &str) -> (String, Vec<Island>) {
    let mut bare = String::with_capacity(text.len());
    let mut open: Vec<(usize, char)> = Vec::new();
    let mut islands = Vec::new();
    for c in text.chars() {
        match c {
            LRI | RLI | FSI => open.push((bare.len(), c)),
            PDI => {
                if let Some((start, opener)) = open.pop() {
                    let rtl = isolate_direction(opener, &bare[start..]);
                    if start < bare.len() {
                        islands.push(Island { range: start..bare.len(), rtl });
                    }
                }
            }
            c => bare.push(c),
        }
    }
    while let Some((start, opener)) = open.pop() {
        if start < bare.len() {
            islands.push(Island { range: start..bare.len(), rtl: isolate_direction(opener, &bare[start..]) });
        }
    }
    islands.sort_by_key(|i| (i.range.start, std::cmp::Reverse(i.range.end)));
    (bare, islands)
}

/// The islands that fit `text` (inside it, on character boundaries, not empty) and nest: an
/// island crossing an earlier one is dropped. Sorted outer first.
fn well_formed(text: &str, islands: &[Island]) -> Vec<Island> {
    let mut sorted: Vec<Island> = islands
        .iter()
        .filter(|i| {
            i.range.start < i.range.end
                && i.range.end <= text.len()
                && text.is_char_boundary(i.range.start)
                && text.is_char_boundary(i.range.end)
        })
        .cloned()
        .collect();
    sorted.sort_by_key(|i| (i.range.start, std::cmp::Reverse(i.range.end)));
    sorted.dedup_by(|a, b| a.range == b.range);
    let mut kept: Vec<Island> = Vec::new();
    for island in sorted {
        let crosses = kept.iter().any(|k| {
            let (a, b) = (&k.range, &island.range);
            a.start < b.start && b.start < a.end && a.end < b.end
        });
        if !crosses {
            kept.push(island);
        }
    }
    kept
}

// ---------------------------------------------------------------------------------------------
// Islands from editing.
// ---------------------------------------------------------------------------------------------

/// The island that typing `inserted` at `at` in `text` makes, if any: text of the direction
/// around the caret (its paragraph's, `paragraph_rtl`, or the innermost island's it is typed
/// inside) put between letters of the other direction is inside a phrase of that other
/// direction. The island is that phrase (from the letter after the nearest letter of the
/// caret's direction to the letter before the next one, within the paragraph), in `text`
/// before the insertion. `None` when the inserted text has no letter, has the other
/// direction, or is not inside such a phrase, or when the island exists already.
pub fn insertion_island(text: &str, at: usize, inserted: &str, paragraph_rtl: bool, islands: &[Island]) -> Option<Island> {
    let typed = inserted.chars().find_map(strong_direction)?;
    if at > text.len() || !text.is_char_boundary(at) {
        return None;
    }
    // The bounds the phrase may not cross: the paragraph, and the innermost island around the
    // caret, whose direction is the context.
    let mut lo = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let mut hi = text[at..].find('\n').map_or(text.len(), |i| at + i);
    let mut context = paragraph_rtl;
    if let Some(inner) = islands
        .iter()
        .filter(|i| i.range.start < at && at < i.range.end)
        .min_by_key(|i| i.range.len())
    {
        lo = lo.max(inner.range.start);
        hi = hi.min(inner.range.end);
        context = inner.rtl;
    }
    if typed != context {
        return None;
    }
    // Inside a phrase of the other direction: the nearest letters on both sides are of the
    // other direction, or the caret is inside one token (a word, number, code or tag) of it
    // ("#4|2" at the end of a line, with no letter after it).
    let left = text[lo..at].char_indices().rev().find_map(|(i, c)| strong_direction(c).map(|d| (lo + i, d)));
    let right = text[at..hi].char_indices().find_map(|(i, c)| strong_direction(c).map(|d| (at + i, d)));
    let token = crate::bidi_intent::tokenize(&text[lo..hi]).into_iter().find(|t| {
        lo + t.range.start < at && at < lo + t.range.end && !matches!(t.kind, TokenKind::Space | TokenKind::Punct)
    });
    let token_other = token.as_ref().is_some_and(|t| {
        let s = &text[lo + t.range.start..lo + t.range.end];
        let direction = match t.kind {
            TokenKind::RtlWord => true,
            TokenKind::Technical if s.starts_with('@') || s.starts_with('#') => s.chars().find_map(strong_direction).unwrap_or(false),
            _ => s.chars().any(|c| strong_direction(c) == Some(true)) && !s.chars().any(|c| strong_direction(c) == Some(false)),
        };
        direction != context
    });
    let around = left.is_some_and(|l| l.1 != context) && right.is_some_and(|r| r.1 != context);
    if !around && !token_other {
        return None;
    }
    let (left_at, right_at) = match (&token, around) {
        (_, true) => (left.map_or(at, |l| l.0), right.map_or(at, |r| r.0)),
        (Some(t), false) => {
            // The token's last character (a whole character, not its last byte).
            let last = text[..lo + t.range.end].char_indices().next_back().map_or(lo + t.range.start, |(i, _)| i);
            (lo + t.range.start, last)
        }
        (None, false) => return None,
    };
    // The phrase: out to the nearest letters of the context's direction, trimmed to letters,
    // digits and their marks.
    let start = text[lo..left_at]
        .char_indices()
        .rev()
        .find(|&(_, c)| strong_direction(c) == Some(context))
        .map_or(lo, |(i, c)| lo + i + c.len_utf8());
    let end = text[right_at..hi]
        .char_indices()
        .find(|&(_, c)| strong_direction(c) == Some(context))
        .map_or(hi, |(i, _)| right_at + i);
    let word_char = |c: char| c.is_alphanumeric() || crate::bidi_intent::is_combining_mark(c);
    let start = text[start..end].char_indices().find(|&(_, c)| word_char(c)).map_or(start, |(i, _)| start + i);
    let end = text[start..end].char_indices().rev().find(|&(_, c)| word_char(c)).map_or(end, |(i, c)| start + i + c.len_utf8());
    // Never through a word, number or link: out to the whole tokens at both ends ("-٥", not
    // "٥").
    let (mut start, mut end) = (start, end);
    for t in crate::bidi_intent::tokenize(&text[lo..hi]) {
        let (ts, te) = (lo + t.range.start, lo + t.range.end);
        if matches!(t.kind, TokenKind::Space | TokenKind::Punct) {
            continue;
        }
        if ts < start && start < te {
            start = ts;
        }
        if ts < end && end < te {
            end = te;
        }
    }
    if !(start < at && at < end) {
        return None;
    }
    let island = Island { range: start..end, rtl: !context };
    (!islands.contains(&island)).then_some(island)
}

/// Moves `islands` through an edit that replaced `replaced` (in the text before it) with
/// `inserted_len` bytes; `text` is the text after it. An insertion strictly inside an island
/// grows it, one at either end stays outside it; a deletion shrinks it. Islands left with
/// nothing inside that reads another way (letters of the other direction, or digits) or empty
/// are dropped. ([`follow_edit`] keeps those that still hold the picture together.)
pub fn adjust_islands(islands: &mut Vec<Island>, text: &str, replaced: Range<usize>, inserted_len: usize) {
    move_islands(islands, text, replaced, inserted_len);
    islands.retain(|i| reads_another_way(text, i));
}

/// Whether something in the island reads another way: letters of the other direction, or digits
/// (a number typed in the island's language), a word between the digits of a number, a symbol.
fn reads_another_way(text: &str, island: &Island) -> bool {
    let inside = &text[island.range.clone()];
    inside.chars().any(|c| strong_direction(c) == Some(!island.rtl) || c.is_numeric())
        || (numeric_gap(&text[..island.range.start], &text[island.range.end..]) && inside.chars().all(word_part))
        || crate::edit_units::graphemes(inside).any(|(_, g)| crate::edit_units::is_symbol_gesture(g))
}

/// [`adjust_islands`] for an edit in a paragraph of direction `rtl`: of the islands in it with
/// nothing inside that reads another way, those the paragraph would look different without stay.
/// (Text put in a gap can need its neighbours to stay the phrases they were.) Islands of other
/// paragraphs stay as they are.
pub fn follow_edit(
    islands: &mut Vec<Island>, text: &str, replaced: Range<usize>, inserted_len: usize, rtl: bool, memory: Option<&PhraseMemory>,
) {
    let at = replaced.start;
    move_islands(islands, text, replaced, inserted_len);
    let (lo, hi) = paragraph_bounds(text, at);
    let mut k = 0;
    while k < islands.len() {
        let here = lo <= islands[k].range.start && islands[k].range.end <= hi;
        if here && !reads_another_way(text, &islands[k]) {
            let picture = |islands: &[Island]| screen_order(&text[lo..hi], rtl, &local_islands(islands, lo, hi), memory);
            let with = picture(islands);
            let island = islands.remove(k);
            if picture(islands) == with {
                continue;
            }
            islands.insert(k, island);
        }
        k += 1;
    }
}

/// Moves `islands` through an edit (see [`adjust_islands`]); those left empty are dropped.
fn move_islands(islands: &mut Vec<Island>, text: &str, replaced: Range<usize>, inserted_len: usize) {
    let removed = replaced.len();
    let at = replaced.start;
    for island in islands.iter_mut() {
        let map = |x: usize, end: bool| {
            // Through the deletion.
            let x = if x <= replaced.start {
                x
            } else if x >= replaced.end {
                x - removed
            } else {
                replaced.start
            };
            // Through the insertion: it goes before a start at its offset (outside the island)
            // and before an end only when it is strictly inside.
            let moves = if end { at < x } else { at <= x };
            if moves { x + inserted_len } else { x }
        };
        let (s, e) = (map(island.range.start, false), map(island.range.end, true));
        island.range = s..e;
    }
    islands.retain(|i| {
        i.range.start < i.range.end
            && i.range.end <= text.len()
            && text.is_char_boundary(i.range.start)
            && text.is_char_boundary(i.range.end)
    });
}

// ---------------------------------------------------------------------------------------------
// Numbers in the language being typed.
// ---------------------------------------------------------------------------------------------

/// Where each character of `text` (one line, by byte offset) lands on screen, counted from the
/// left, when it is shown with `islands` in a paragraph of direction `rtl`.
pub fn screen_order(text: &str, rtl: bool, islands: &[Island], memory: Option<&PhraseMemory>) -> HashMap<usize, usize> {
    let display = display_line_with(text, rtl, islands, memory);
    let info = unicode_bidi::BidiInfo::new(
        &display.text,
        Some(if rtl { unicode_bidi::Level::rtl() } else { unicode_bidi::Level::ltr() }),
    );
    let Some(para) = info.paragraphs.first() else {
        return HashMap::new();
    };
    let levels = info.reordered_levels_per_char(para, para.range.clone());
    let order = unicode_bidi::BidiInfo::reorder_visual(&levels);
    let starts: Vec<usize> = display.text.char_indices().map(|(i, _)| i).collect();
    let content: HashMap<usize, usize> = text.char_indices().map(|(i, _)| (display.to_display(i), i)).collect();
    let mut out = HashMap::new();
    for &k in &order {
        if let Some(offset) = starts.get(k).and_then(|d| content.get(d)) {
            out.insert(*offset, out.len());
        }
    }
    out
}

/// A digit, or a sign or separator of a number.
fn is_number_char(c: char) -> bool {
    c.is_numeric() || matches!(c, '.' | ',' | ':' | '/' | '-' | '+' | '%' | '٪' | '٫' | '٬')
}

/// The island that makes a number just typed (`typed`, in `text`) read on from the word before
/// it in the language being typed (`typing_rtl`: the keyboard's, or that of the last letter
/// typed), when it would not otherwise.
///
/// "7" typed with an Arabic keyboard right after "عربي" inside "df5عربي6df" belongs to the
/// Arabic word, on its left; by Unicode alone it joins "6df" on its right. The word (from its
/// first letter, or from the island it already ends) and the number become an island of the
/// typing direction. `None` when the number already lands on the word's reading side, when it
/// does not follow a word of the typing direction directly, or when an island would not help.
pub fn typed_number_island(
    text: &str,
    paragraph_rtl: bool,
    islands: &[Island],
    memory: Option<&PhraseMemory>,
    typed: Range<usize>,
    typing_rtl: bool,
) -> Option<Island> {
    let typed_text = text.get(typed.clone())?;
    if typed_text.is_empty() || !typed_text.chars().all(is_number_char) {
        return None;
    }
    let lo = text[..typed.start].rfind('\n').map_or(0, |i| i + 1);
    let hi = text[typed.end..].find('\n').map_or(text.len(), |i| typed.end + i);
    // The number so far (digits typed before this one included), then the word it follows.
    let number_start = text[lo..typed.start]
        .char_indices()
        .rev()
        .take_while(|&(_, c)| is_number_char(c))
        .last()
        .map_or(typed.start, |(i, _)| lo + i);
    // ... and on after what was typed, over digits typed in this language before ("8" typed
    // before the "7" of the island "عربي7" makes "87"), not over a number that was there ("75"
    // typed into "#2|026" leaves "026" to the tag).
    let typed_before_end = islands
        .iter()
        .filter(|i| i.rtl == typing_rtl && i.range.start < typed.start && i.range.end > typed.end)
        .map(|i| i.range.end)
        .min()
        .unwrap_or(typed.end);
    let number_end = text[typed.end..typed_before_end.min(hi)]
        .char_indices()
        .find(|&(_, c)| !is_number_char(c))
        .map_or(typed_before_end.min(hi), |(i, _)| typed.end + i);
    if !text[number_start..number_end].chars().any(char::is_numeric) {
        return None;
    }
    let anchor_end = number_start;
    let (a, letter) = text[lo..anchor_end]
        .char_indices()
        .rev()
        .find(|&(_, c)| !crate::bidi_intent::is_combining_mark(c))
        .map(|(i, c)| (lo + i, c))?;
    if strong_direction(letter) != Some(typing_rtl) {
        return None;
    }
    let para = &text[lo..hi];
    let local = |i: &Island| Island { range: i.range.start - lo..i.range.end - lo, rtl: i.rtl };
    let in_para: Vec<Island> =
        islands.iter().filter(|i| lo <= i.range.start && i.range.end <= hi).map(local).collect();
    // Whether the number sits right next to the word, on its reading side.
    let attached = |islands: &[Island]| -> bool {
        let order = screen_order(para, paragraph_rtl, islands, memory);
        let ranks = |r: Range<usize>| -> Option<Vec<usize>> {
            para[r.clone()].char_indices().map(|(i, _)| order.get(&(r.start + i)).copied()).collect()
        };
        let (Some(word), Some(mut number)) = (ranks(a - lo..anchor_end - lo), ranks(number_start - lo..number_end - lo)) else {
            return false;
        };
        number.sort_unstable();
        let contiguous = number.windows(2).all(|w| w[1] == w[0] + 1);
        let (lo_w, hi_w) = (word.iter().min().copied().unwrap_or(0), word.iter().max().copied().unwrap_or(0));
        contiguous
            && if typing_rtl {
                number.last().is_some_and(|&n| n + 1 == lo_w)
            } else {
                number.first().is_some_and(|&n| n == hi_w + 1)
            }
    };
    if attached(&in_para) {
        return None;
    }
    // The word: back over letters of the typing direction and their marks, or the island of
    // that direction it already ends.
    let existing = islands
        .iter()
        .filter(|i| i.rtl == typing_rtl && i.range.start <= a && i.range.end >= anchor_end && i.range.end <= number_end)
        .min_by_key(|i| i.range.start);
    // A mark is part of a number only once a digit follows: the comma typed after "COVID-19" or the
    // colon after "ב-10" is the line's until then.
    if existing.is_none() && !typed_text.chars().any(char::is_numeric) {
        return None;
    }
    let start = match existing {
        Some(i) => i.range.start,
        None => text[lo..a]
            .char_indices()
            .rev()
            .take_while(|&(_, c)| strong_direction(c) == Some(typing_rtl) || crate::bidi_intent::is_combining_mark(c))
            .last()
            .map_or(a, |(i, _)| lo + i),
    };
    let island = Island { range: start..number_end, rtl: typing_rtl };
    let mut trial: Vec<Island> = in_para.into_iter().filter(|i| !(i.rtl == typing_rtl && i.range.start == start - lo)).collect();
    trial.push(local(&island));
    attached(&trial).then_some(island)
}

// ---------------------------------------------------------------------------------------------
// Typing appears where the caret is.
// ---------------------------------------------------------------------------------------------

/// Where a caret is drawn: against a character, on one of its sides.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CaretSpot {
    /// The character the caret belongs to, with its combining marks.
    pub anchor: Range<usize>,
    /// The caret is on the anchor's right edge (else on its left edge).
    pub right: bool,
}

/// The paragraph (between newlines) around offset `at`.
fn paragraph_bounds(text: &str, at: usize) -> (usize, usize) {
    let at = at.min(text.len());
    let lo = text[..at].rfind('\n').map_or(0, |i| i + 1);
    let hi = text[at..].find('\n').map_or(text.len(), |i| at + i);
    (lo, hi)
}

/// `islands` inside the paragraph `lo..hi`, in its coordinates.
fn local_islands(islands: &[Island], lo: usize, hi: usize) -> Vec<Island> {
    islands
        .iter()
        .filter(|i| lo <= i.range.start && i.range.end <= hi)
        .map(|i| Island { range: i.range.start - lo..i.range.end - lo, rtl: i.rtl })
        .collect()
}

/// Where the caret at `at` is drawn, as the composer draws it: against the character before
/// `at` (`before`: after typing, Backspace, or a click on that character's trailing side) on
/// that character's trailing edge, else against the character after it on its leading edge;
/// trailing and leading by the character's resolved direction (odd level: right to left).
pub fn caret_spot(text: &str, paragraph_rtl: bool, islands: &[Island], memory: Option<&PhraseMemory>, at: usize, before: bool) -> Option<CaretSpot> {
    if at > text.len() || !text.is_char_boundary(at) {
        return None;
    }
    let (lo, hi) = paragraph_bounds(text, at);
    let paragraph = &text[lo..hi];
    let local = at - lo;
    // An IME can supply a scalar boundary inside an extended grapheme. Such an
    // offset has no independently drawable edge for the predictor to attach to.
    let anchor = if before {
        let start = crate::edit_units::previous_cluster(paragraph, local);
        if start == local || crate::edit_units::next_cluster(paragraph, start) != local { return None; }
        lo + start..at
    } else {
        let end = crate::edit_units::next_cluster(paragraph, local);
        if end == local || crate::edit_units::previous_cluster(paragraph, end) != local { return None; }
        at..lo + end
    };
    let display = display_line_with(paragraph, paragraph_rtl, &local_islands(islands, lo, hi), memory);
    let rtl = display.level_at(anchor.start - lo).map_or(paragraph_rtl, |l| l % 2 == 1);
    Some(CaretSpot { anchor, right: if before { !rtl } else { rtl } })
}

/// Whether typing `typed` (in the language `typing_rtl`) against the caret's anchor `anchor`
/// continues it: a letter in the anchor letter's own language, or a digit next to a digit or
/// to a letter of the language being typed. Text that continues what the caret touches must
/// appear at the caret; text that starts a run of the other language (an English letter typed
/// against an Arabic word, anything typed against a space) is placed by the phrase rules.
pub fn continues_at_caret(anchor: &str, typed: &str, typing_rtl: Option<bool>) -> bool {
    let Some(a) = anchor.chars().next() else {
        return false;
    };
    let digit = |c: char| c.is_numeric();
    let typed_digit = typed.chars().any(digit) && !typed.chars().any(|c| strong_direction(c).is_some());
    match (strong_direction(a), typed.chars().find_map(strong_direction)) {
        // A number continues a number.
        (None, _) if digit(a) => typed_digit,
        // A letter continues a word of its own language.
        (Some(dir), Some(t)) => dir == t,
        // A number continues a word of the language being typed.
        (Some(dir), None) => typed_digit && typing_rtl == Some(dir),
        _ => false,
    }
}

/// Whether `inserted` (in `text`, after the insertion) is drawn right next to `spot` (in `text`
/// too), on the spot's side.
pub fn appears_at(text: &str, paragraph_rtl: bool, islands: &[Island], memory: Option<&PhraseMemory>, inserted: &Range<usize>, spot: &CaretSpot) -> bool {
    let (lo, hi) = paragraph_bounds(text, inserted.start);
    if spot.anchor.start < lo || spot.anchor.end > hi || inserted.end > hi {
        return false;
    }
    let order = screen_order(&text[lo..hi], paragraph_rtl, &local_islands(islands, lo, hi), memory);
    let ranks = |r: &Range<usize>| -> Vec<usize> {
        text[r.clone()].char_indices().filter_map(|(i, _)| order.get(&(r.start + i - lo)).copied()).collect()
    };
    let (anchor, mut typed) = (ranks(&spot.anchor), ranks(inserted));
    typed.sort_unstable();
    let (Some(&a_lo), Some(&a_hi)) = (anchor.iter().min(), anchor.iter().max()) else {
        return false;
    };
    let contiguous = typed.windows(2).all(|w| w[1] == w[0] + 1);
    contiguous
        && if spot.right {
            typed.first().is_some_and(|&t| t == a_hi + 1)
        } else {
            typed.last().is_some_and(|&t| t + 1 == a_lo)
        }
}

/// Required (post-edit logical byte, post-edit visual rank) for each old scalar.
/// Offsets are local to the paragraph. Equal digits still have distinct identities.
fn survivor_ranks(
    old: &str, rtl: bool, islands: &[Island], memory: Option<&PhraseMemory>,
    anchor: Range<usize>, right: bool, offset: usize, typed: &str,
) -> Option<Vec<(usize, usize)>> {
    let order = screen_order(old, rtl, islands, memory);
    if order.len() != old.chars().count() { return None; }
    let ranks = old[anchor.clone()].char_indices().map(|(i, _)| order[&(anchor.start + i)]);
    let gap = if right { ranks.max()? + 1 } else { ranks.min()? };
    let added = typed.chars().count();
    Some(order.into_iter().map(|(byte, rank)| {
        (if byte < offset { byte } else { byte + typed.len() },
         if rank < gap { rank } else { rank + added })
    }).collect())
}

fn matches_ranks(order: &HashMap<usize, usize>, expected: &[(usize, usize)], added: usize) -> bool {
    order.len() == expected.len() + added && expected.iter().all(|(byte, rank)| order.get(byte) == Some(rank))
}

/// Insert a symbol at the visual gap indicated by the old caret. Only accept a
/// repair if erasing the inserted ranks from its layout recovers the entire old
/// visual permutation. This rejects repairs that move a different word or number.
#[allow(clippy::too_many_arguments)]
fn place_symbol(
    before: &str,
    after: &str,
    at: usize,
    typed: &str,
    rtl: (bool, bool),
    original: &[Island],
    adjusted: &[Island],
    spot: &CaretSpot,
    trailing: bool,
    memory: Option<&PhraseMemory>,
) -> Option<Vec<Island>> {
    let (lo, hi) = paragraph_bounds(before, at);
    let old = &before[lo..hi];
    let line = &after[lo..hi + typed.len()];
    let offset = at - lo;
    if crate::edit_units::next_cluster(line, offset) != offset + typed.len()
        || crate::edit_units::previous_cluster(line, offset + typed.len()) != offset
    {
        return None; // The gesture joined an existing cluster.
    }
    let anchor = &before[spot.anchor.clone()];
    let dir = if trailing { !spot.right } else { spot.right };
    let base = anchor.chars().next()?;
    if strong_direction(base).is_none() && !base.is_numeric() && !crate::edit_units::is_symbol_gesture(anchor)
    {
        return None;
    }
    let expected = survivor_ranks(old, rtl.0, &local_islands(original, lo, hi), memory,
        spot.anchor.start - lo..spot.anchor.end - lo, spot.right, offset, typed)?;
    let added = typed.chars().count();
    let fits = |set: &[Island]| {
        let order = screen_order(line, rtl.1, &local_islands(set, lo, hi + typed.len()), memory);
        matches_ranks(&order, &expected, added)
    };
    if fits(adjusted) {
        return None;
    }

    // Extend the innermost adjoining phrase, or bind the symbol to the word it
    // touched. Try the shortest span first and never displace a crossing island.
    let mut candidates: Vec<(Range<usize>, Option<usize>)> = adjusted
        .iter()
        .enumerate()
        .filter(|(_, i)| i.rtl == dir)
        .filter_map(|(k, i)| {
            if trailing && i.range.end == at {
                Some((i.range.start..at + typed.len(), Some(k)))
            } else if !trailing && i.range.start == at + typed.len() {
                Some((at..i.range.end, Some(k)))
            } else {
                None
            }
        })
        .collect();
    let word = |c: char| {
        strong_direction(c) == Some(dir) || c.is_numeric() || crate::bidi_intent::is_combining_mark(c)
    };
    if !crate::edit_units::is_symbol_gesture(anchor) {
        let scope = if trailing {
            let start = before[lo..at].trim_end_matches(word).len() + lo;
            start..at + typed.len()
        } else {
            let end = hi - before[at..hi].trim_start_matches(word).len();
            at..end + typed.len()
        };
        candidates.push((scope, None));
    }
    candidates.sort_by_key(|(range, _)| range.len());
    for (range, extend) in candidates {
        let mut trial = adjusted.to_vec();
        if let Some(k) = extend {
            trial[k].range = range;
        } else {
            trial.push(Island { range, rtl: dir });
        }
        if well_formed(after, &trial).len() == trial.len() && fits(&trial) {
            return Some(trial);
        }
    }
    None
}

fn word_part(c: char) -> bool {
    matches!(c.general_category_group(), GeneralCategoryGroup::Letter | GeneralCategoryGroup::Mark)
        || matches!(c, '\u{200c}' | '\u{200d}')
}

fn numeric_insertion_word(text: &str) -> bool {
    let stem = text.trim_end_matches(is_decimal_digit);
    !stem.is_empty() && stem.chars().all(word_part)
}

/// A separator belongs to the number only when a digit touches its other side.
fn numeric_gap(left: &str, right: &str) -> bool {
    let separator = |c| matches!(c, '.' | ',' | ':' | '/' | '-' | '\'' | '’' | '٫' | '٬' | '\u{a0}' | '\u{202f}');
    let mut before = left.chars().rev();
    let mut after = right.chars();
    let (Some(a), Some(b)) = (before.next(), after.next()) else { return false; };
    (is_decimal_digit(a) && (is_decimal_digit(b) || (separator(b) && after.next().is_some_and(is_decimal_digit))))
        || (is_decimal_digit(b) && separator(a) && before.next().is_some_and(is_decimal_digit))
}

/// The word being inserted or extended between the parts of a number. The
/// range is empty when a new word is started. Offsets are logical UTF-8 bytes.
fn split_number_word(text: &str, at: usize) -> Option<Range<usize>> {
    let left = text[..at].trim_end_matches(word_part);
    let right = text[at..].trim_start_matches(word_part);
    numeric_gap(left, right).then_some(left.len()..text.len() - right.len())
}

/// A selection wholly inside a number can be replaced by a word at the same gap.
pub fn replaces_inner_digits(text: &str, range: &Range<usize>, replacement: &str) -> bool {
    !range.is_empty() && numeric_insertion_word(replacement)
        && text.get(range.clone()).is_some_and(|s| s.chars().all(is_decimal_digit))
        && numeric_gap(&text[..range.start], &text[range.end..])
}

/// Preserve the old visual gap even when a letter changes a weak number into
/// several directional runs. Record an attachment only when projecting a
/// proposed layout onto the old scalars reproduces their entire visual order.
#[allow(clippy::too_many_arguments)]
fn place_in_number(
    before: &str, after: &str, at: usize, typed: &str, rtl: (bool, bool),
    original: &[Island], proposed: &[Island], trailing: bool, memory: Option<&PhraseMemory>,
    word: Range<usize>,
) -> Option<Vec<Island>> {
    let spot = caret_spot(before, rtl.0, original, memory, at, trailing)?;
    let (lo, hi) = paragraph_bounds(before, at);
    let expected = survivor_ranks(&before[lo..hi], rtl.0, &local_islands(original, lo, hi), memory,
        spot.anchor.start - lo..spot.anchor.end - lo, spot.right, at - lo, typed)?;
    let end = hi + typed.len();
    let added = typed.chars().count();
    let fits = |set: &[Island]| matches_ranks(
        &screen_order(&after[lo..end], rtl.1, &local_islands(set, lo, end), memory), &expected, added,
    );
    if fits(proposed) { return None; }
    let mut base = original.to_vec();
    follow_edit(&mut base, after, at..at, typed.len(), rtl.1, memory);
    if base != proposed && fits(&base) { return Some(base); }
    let inner = word.start..word.end + typed.len();
    let word_rtl = after[inner.clone()].chars().find_map(strong_direction)?;
    // Record just the edited word. Its two untouched numeric neighbours supply
    // its original embedding level when the paragraph is next drawn.
    let mut anchored = base.clone();
    anchored.retain(|i| !(inner.start <= i.range.start && i.range.end <= inner.end));
    anchored.push(Island { range: inner.clone(), rtl: word_rtl });
    (well_formed(after, &anchored).len() == anchored.len() && fits(&anchored)).then_some(anchored)
}

/// The part of a long text around `at` that decides where something typed there goes: whole
/// words and islands, about 400 bytes each way, inside the paragraph. `None` when that is
/// (nearly) all of the text.
fn surroundings(text: &str, islands: &[Island], at: usize) -> Option<Range<usize>> {
    const REACH: usize = 400;
    let (start, end) = paragraph_bounds(text, at);
    if text.len() <= 3 * REACH {
        return None;
    }
    let back = |from: usize| text[start..from].rfind(' ').map_or(start, |i| start + i + 1);
    let on = |from: usize| text[from..end].find(' ').map_or(end, |i| from + i);
    let boundary = |mut i: usize| {
        while !text.is_char_boundary(i) {
            i -= 1;
        }
        i
    };
    let mut lo = back(boundary(at.saturating_sub(REACH).max(start)));
    let mut hi = on(boundary((at + REACH).min(end)));
    // Out to the ends of the islands it cuts.
    while let Some(cut) = islands.iter().find(|i| {
        i.range.start < hi && lo < i.range.end && !(lo <= i.range.start && i.range.end <= hi)
    }) {
        (lo, hi) = (lo.min(cut.range.start), hi.max(cut.range.end));
        if lo < start || hi > end {
            return None;
        }
    }
    (hi - lo < text.len()).then_some(lo..hi)
}

/// The islands after `typed` is typed at `at`, as the composer types it.
///
/// 1. Typing inside a phrase of the other direction makes it an island
///    ([`insertion_island`]); islands follow the edit ([`adjust_islands`]).
/// 2. A number follows the language being typed (`typing_rtl`; [`typed_number_island`]).
/// 3. **What is typed appears where the caret is drawn** (`caret_before`: the caret belonged to
///    the character before `at`). When letters or digits typed would land elsewhere, the
///    smallest change of structure that puts them at the caret is taken: an island that begins
///    or ends at `at` takes them in. Changes that keep the language being typed with its own
///    kind come first.
#[allow(clippy::too_many_arguments)]
pub fn islands_after_typing(
    before: &str,
    after: &str,
    islands: &[Island],
    at: usize,
    typed: &str,
    paragraph_rtl: (bool, bool),
    typing_rtl: Option<bool>,
    caret_before: bool,
    memory: Option<&PhraseMemory>,
) -> Vec<Island> {
    if let Some(near) = surroundings(before, islands, at) {
        // The rest of a long text has no say in where this goes: only what is near is laid out.
        let (lo, hi) = (near.start, near.end);
        let (inside, mut outside): (Vec<Island>, Vec<Island>) =
            islands.iter().cloned().partition(|i| lo <= i.range.start && i.range.end <= hi);
        let placed = islands_after_typing(
            &before[near], &after[lo..hi + typed.len()], &local_islands(&inside, lo, hi), at - lo, typed, paragraph_rtl,
            typing_rtl, caret_before, memory,
        );
        move_islands(&mut outside, after, at..at, typed.len());
        outside.extend(placed.into_iter().map(|i| Island { range: i.range.start + lo..i.range.end + lo, rtl: i.rtl }));
        return outside;
    }
    let proposed = typing_layout(before, after, islands, at, typed, paragraph_rtl, typing_rtl, caret_before, memory);
    if numeric_insertion_word(typed)
        && let Some(word) = split_number_word(before, at)
        && let Some(repaired) = place_in_number(before, after, at, typed, paragraph_rtl, islands, &proposed,
            caret_before, memory, word)
    {
        return repaired;
    }
    proposed
}

#[allow(clippy::too_many_arguments)]
fn typing_layout(
    before: &str, after: &str, islands: &[Island], at: usize, typed: &str, paragraph_rtl: (bool, bool),
    typing_rtl: Option<bool>, caret_before: bool, memory: Option<&PhraseMemory>,
) -> Vec<Island> {
    let inserted = at..at + typed.len();
    let mut adjusted: Vec<Island> = islands.to_vec();
    adjusted.extend(insertion_island(before, at, typed, paragraph_rtl.0, islands));
    follow_edit(&mut adjusted, after, at..at, typed.len(), paragraph_rtl.1, memory);
    if typed.is_empty() || typed.contains('\n') {
        return adjusted;
    }
    if crate::edit_units::is_symbol_gesture(typed) {
        let repair = caret_spot(before, paragraph_rtl.0, islands, memory, at, caret_before)
            .and_then(|spot| place_symbol(before, after, at, typed, paragraph_rtl, islands, &adjusted, &spot, caret_before, memory));
        return repair.unwrap_or(adjusted);
    }
    let mut proposed = adjusted.clone();
    if !typed.chars().any(|c| strong_direction(c).is_some())
        && let Some(rtl) = typing_rtl
        && let Some(island) = typed_number_island(after, paragraph_rtl.1, &adjusted, memory, inserted.clone(), rtl)
    {
        proposed.retain(|i| !(i.rtl == island.rtl && i.range.start == island.range.start));
        proposed.push(island);
    }
    // Only text that continues what the caret touches is placed at the caret
    // ([`continues_at_caret`]); spaces, punctuation and the start of a run of the other language
    // keep their rules.
    let Some(spot) = caret_spot(before, paragraph_rtl.0, islands, memory, at, caret_before) else {
        return proposed;
    };
    if typed.starts_with(char::is_whitespace) || !continues_at_caret(&before[spot.anchor.clone()], typed, typing_rtl) {
        return proposed;
    }
    let shift = |x: usize| if x >= at && !caret_before { x + typed.len() } else { x };
    let spot = CaretSpot { anchor: shift(spot.anchor.start)..shift(spot.anchor.end), right: spot.right };
    let fits = |set: &[Island]| appears_at(after, paragraph_rtl.1, set, memory, &inserted, &spot);
    if fits(&proposed) {
        return proposed;
    }
    // Islands that begin or end where the text was typed, taking it in.
    let mut candidates: Vec<(bool, Vec<Island>)> = Vec::new();
    for base in [&proposed, &adjusted] {
        for (k, island) in base.iter().enumerate() {
            let grown = if island.range.start == inserted.end {
                Some(inserted.start..island.range.end)
            } else if island.range.end == inserted.start {
                Some(island.range.start..inserted.end)
            } else {
                None
            };
            if let Some(range) = grown {
                let mut set = base.clone();
                if let Some(i) = set.get_mut(k) {
                    i.range = range;
                }
                let own_kind = typing_rtl.is_none_or(|t| t == island.rtl);
                candidates.push((own_kind, set));
            }
        }
    }
    // A new island: the word the caret is against, with what was typed, in the language being
    // typed (a number typed before an Arabic word belongs to it as one after it does).
    if let Some(dir) = typing_rtl.or_else(|| typed.chars().find_map(strong_direction)) {
        let (lo, hi) = paragraph_bounds(after, inserted.start);
        // The word: the number being typed, then the letters of that language next to it
        // (never digits of a word beyond them).
        let letter = |c: char| strong_direction(c) == Some(dir) || crate::bidi_intent::is_combining_mark(c);
        let back = |from: usize, keep: &dyn Fn(char) -> bool| {
            after[lo..from].char_indices().rev().take_while(|&(_, c)| keep(c)).last().map_or(from, |(i, _)| lo + i)
        };
        let forward = |from: usize, keep: &dyn Fn(char) -> bool| {
            after[from..hi].char_indices().find(|&(_, c)| !keep(c)).map_or(hi, |(i, _)| from + i)
        };
        let (start, end) = if caret_before {
            (back(back(inserted.start, &|c| is_number_char(c)), &letter), inserted.end)
        } else {
            (inserted.start, forward(forward(inserted.end, &|c| is_number_char(c)), &letter))
        };
        if start < inserted.start || end > inserted.end {
            for base in [&proposed, &adjusted] {
                let mut set = base.clone();
                set.push(Island { range: start..end, rtl: dir });
                candidates.push((true, set));
            }
        }
    }
    candidates.sort_by_key(|(own, _)| !own);
    candidates.into_iter().map(|(_, set)| set).find(|set| fits(set)).unwrap_or(proposed)
}

// ---------------------------------------------------------------------------------------------
// Layout with islands.
// ---------------------------------------------------------------------------------------------

/// [`crate::bidi_intent::display_line`] with islands: `islands` (from the composer, in `text`),
/// the isolates `text` carries, and the islands grammar and the conversation's `memory` infer
/// where nothing else says. Every run's level is pinned, for every text engine.
///
/// Embeddings and overrides the text carries (U+202A to U+202E) have no effect: nothing in
/// Hushpeer writes them, and in a message they serve to make text read as something else
/// ("photo_" + RLO + "gpj.exe" as "photo_exe.jpg").
pub fn display_line_with(text: &str, rtl: bool, islands: &[Island], memory: Option<&PhraseMemory>) -> Isolated {
    if text.contains(is_override) {
        // Same length, invisible, no direction: every offset stays.
        let inert = text.replace(is_override, "\u{2060}");
        return display_line_with(&inert, rtl, islands, memory);
    }
    let all = line_islands(text, rtl, islands, memory);
    numeric_word_layout(text, rtl, &all)
        .unwrap_or_else(|| pin_levels(text, rtl, isolate_islands(text, rtl, &all, false)))
}

/// An embedding or override control, or the one that ends them.
fn is_override(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}')
}

/// `text` without embeddings and overrides: for names and other labels that are drawn as they
/// are, where such a control could make a file look like another kind of file.
pub fn without_overrides(text: &str) -> String {
    text.replace(is_override, "")
}

/// Every island of a line: `islands`, the isolates the text carries, and those inferred where
/// they overlap none of these.
pub fn line_islands(text: &str, rtl: bool, islands: &[Island], memory: Option<&PhraseMemory>) -> Vec<Island> {
    let mut all: Vec<Island> = islands.to_vec();
    all.extend(content_islands(text));
    for inferred in inferred_islands(text, rtl, memory) {
        let overlaps = all.iter().any(|i| i.range.start < inferred.range.end && inferred.range.start < i.range.end);
        if !overlaps {
            all.push(inferred);
        }
    }
    all
}

/// `isolate_line` with islands: outside the islands, the phrase rules treat each as one word of
/// its direction; inside, each is laid out as a paragraph of its own direction, in an isolate.
/// Islands that carry their own controls in `text` get no second isolate.
pub fn isolate_with_islands(text: &str, rtl: bool, islands: &[Island]) -> Isolated {
    numeric_word_layout(text, rtl, islands).unwrap_or_else(|| isolate_islands(text, rtl, islands, false))
}

/// Resolve the pre-existing numbers and their surrounding text first, then
/// put each explicitly attached word into the digit run at its logical gap.
/// UAX #9 reorders a deeper run as a unit inside its parent. Keeping the old
/// levels therefore keeps both numeric halves in their original visual order,
/// even for RTL digits (N'Ko/Adlam) or an Arabic-Indic number inside Latin text.
fn numeric_word_layout(text: &str, rtl: bool, islands: &[Island]) -> Option<Isolated> {
    use crate::bidi_intent::{Unit, pin_units, resolved_units};
    struct Word {
        original: Range<usize>,
        content: Range<usize>,
        gap: usize,
        rtl: bool,
    }
    let mut words: Vec<Word> = Vec::new();
    for island in islands {
        let inside = text.get(island.range.clone())?;
        let mut original = island.range.clone();
        if island_has_controls(text, &original) {
            if !text[original.end..].starts_with(PDI) { continue; }
            original.start -= LRI.len_utf8();
            original.end += PDI.len_utf8();
        }
        if !numeric_gap(&text[..original.start], &text[original.end..])
            || !numeric_insertion_word(inside) || inside.chars().find_map(strong_direction) != Some(island.rtl)
        {
            continue;
        }
        words.push(Word { original, content: island.range.clone(), gap: 0, rtl: island.rtl });
    }
    if words.is_empty() { return None; }
    words.sort_by_key(|w| w.original.start);
    words.dedup_by(|a,b| a.original == b.original);
    let mut skeleton = String::with_capacity(text.len());
    let mut cursor = 0;
    for word in &mut words {
        skeleton.push_str(text.get(cursor..word.original.start)?);
        word.gap = skeleton.len();
        cursor = word.original.end;
    }
    skeleton.push_str(&text[cursor..]);
    let project = |offset: usize| {
        let n = words.partition_point(|w| w.original.start <= offset);
        if n == 0 { offset } else {
            let w = &words[n - 1];
            w.gap + offset.saturating_sub(w.original.end)
        }
    };
    let others: Vec<_> = islands.iter().filter_map(|i| {
        let range = project(i.range.start)..project(i.range.end);
        (!range.is_empty()).then_some(Island { range, rtl: i.rtl })
    }).collect();
    let isolated = isolate_islands(&skeleton, rtl, &others, false);
    let original_units = resolved_units(&isolated, rtl)?;
    let mut units = Vec::with_capacity(original_units.len());
    let mut words = words.iter().peekable();
    let mut shift = 0;
    let mut preceding_level = None;
    for mut unit in original_units {
        if unit.content.is_some() && let Some(w) = words.next_if(|w| w.gap == unit.logical) {
            // Use the next higher level of the word's parity. The digit's own
            // level determines which way the two halves flank the insertion.
            let parent = unit.level.min(preceding_level.unwrap_or(unit.level));
            let level = parent + if (parent % 2 == 1) == w.rtl { 2 } else { 1 };
            if level > MAX_PINNED_LEVEL { return None; }
            // A separator may resolve deeper than its digits. Bound the new
            // run at their common level so it cannot merge with the separator.
            units.push(Unit { logical: w.original.start, content: None, level: parent });
            let base = unicode_bidi::Level::new(u8::from(w.rtl)).ok()?;
            let inner = unicode_bidi::BidiInfo::new(&text[w.content.clone()], Some(base));
            for (i, c) in text[w.original.clone()].char_indices() {
                let logical = w.original.start + i;
                // Digits subsequently typed as part of the word follow its
                // reading direction, while keeping their own internal order.
                let depth = if w.content.contains(&logical) {
                    inner.levels.get(logical - w.content.start)?.number() - base.number()
                } else { 0 };
                let level = level.checked_add(depth).filter(|n| *n <= MAX_PINNED_LEVEL)?;
                units.push(Unit { logical, content: Some(c), level });
            }
            units.push(Unit { logical: w.original.end, content: None, level: parent });
            shift += w.original.len();
        }
        if unit.content.is_some() { preceding_level = Some(unit.level); }
        unit.logical += shift;
        units.push(unit);
    }
    if words.peek().is_some() { return None; }
    Some(pin_units(text, rtl, &units))
}

/// [`isolate_with_islands`]; `inside` an island, only letters frame a word: the island's
/// direction decides that of its digits ("8عربي7" typed in Arabic is not "123عدي456").
fn isolate_islands(text: &str, rtl: bool, islands: &[Island], inside: bool) -> Isolated {
    let all = well_formed(text, islands);
    // The outermost islands; the others are laid out inside them.
    let mut top: Vec<Island> = Vec::new();
    for island in &all {
        if !top.iter().any(|t| t.range.start <= island.range.start && island.range.end <= t.range.end) {
            top.push(island.clone());
        }
    }
    if top.is_empty() {
        return isolate_line_framed(text, rtl, !inside);
    }
    // Each island becomes a word of its direction of the same length, so offsets stay put. (No
    // right-to-left letter has one byte: a one-byte island of that direction gets two, and the
    // offsets after it are put back below.)
    let mut stand_in = String::with_capacity(text.len() + top.len());
    let mut cursor = 0;
    let mut longer: Vec<usize> = Vec::new();
    for island in &top {
        stand_in.push_str(&text[cursor..island.range.start]);
        let word = placeholder(island.range.len(), island.rtl);
        if word.len() > island.range.len() {
            longer.push(stand_in.len());
        }
        stand_in.push_str(&word);
        cursor = island.range.end;
    }
    stand_in.push_str(&text[cursor..]);
    let mut outer = isolate_line_framed(&stand_in, rtl, !inside);
    if !longer.is_empty() {
        for insert in &mut outer.inserts {
            insert.0 -= longer.iter().filter(|&&start| start < insert.0).count();
        }
    }

    let mut out = String::with_capacity(outer.text.len() + top.len() * 6);
    let mut inserts: Vec<(usize, usize, usize)> = Vec::new();
    let mut next = 0;
    let mut cursor = 0;
    for island in &top {
        emit_until(text, &outer, &mut next, &mut out, &mut inserts, &mut cursor, island.range.start);
        let carried = island_has_controls(text, &island.range);
        let inner_islands: Vec<Island> = all
            .iter()
            .filter(|i| *i != island && island.range.start <= i.range.start && i.range.end <= island.range.end)
            .map(|i| Island { range: i.range.start - island.range.start..i.range.end - island.range.start, rtl: i.rtl })
            .collect();
        let inner = isolate_islands(&text[island.range.clone()], island.rtl, &inner_islands, true);
        if !carried {
            inserts.push((island.range.start, out.len(), 3));
            out.push(if island.rtl { RLI } else { LRI });
        }
        let base = out.len();
        for &(l, d, len) in &inner.inserts {
            inserts.push((island.range.start + l, base + d, len));
        }
        out.push_str(&inner.text);
        cursor = island.range.end;
        if !carried {
            inserts.push((island.range.end, out.len(), 3));
            out.push(PDI);
        }
        // Outer controls that fell inside the island (none should) close after it.
        while let Some(&(l, d, len)) = outer.inserts.get(next) {
            if l >= island.range.end {
                break;
            }
            inserts.push((island.range.end, out.len(), len));
            out.push_str(&outer.text[d..d + len]);
            next += 1;
        }
    }
    emit_until(text, &outer, &mut next, &mut out, &mut inserts, &mut cursor, text.len());
    Isolated { text: out, inserts, ..Isolated::default() }
}

/// Copies `text` from `cursor` up to `upto` into `out`, with the controls of `outer` (the
/// stand-in line's isolation) at their offsets up to and including `upto`.
fn emit_until(
    text: &str,
    outer: &Isolated,
    next: &mut usize,
    out: &mut String,
    inserts: &mut Vec<(usize, usize, usize)>,
    cursor: &mut usize,
    upto: usize,
) {
    while let Some(&(l, d, len)) = outer.inserts.get(*next) {
        if l > upto {
            break;
        }
        let at = l.max(*cursor);
        out.push_str(&text[*cursor..at]);
        *cursor = at;
        inserts.push((at, out.len(), len));
        out.push_str(&outer.text[d..d + len]);
        *next += 1;
    }
    out.push_str(&text[*cursor..upto]);
    *cursor = upto;
}

/// Whether the island at `range` sits between isolate controls the text carries.
fn island_has_controls(text: &str, range: &Range<usize>) -> bool {
    let before = text[..range.start].chars().next_back();
    matches!(before, Some(LRI | RLI | FSI))
}

/// A word of `len` bytes in direction `rtl` (Arabic letters of 2 and 3 bytes, so at least two,
/// or Latin letters).
fn placeholder(len: usize, rtl: bool) -> String {
    if !rtl || len == 0 {
        return "x".repeat(len);
    }
    let len = len.max(2);
    let threes = len % 2;
    let mut s = "\u{FE8F}".repeat(threes);
    s.push_str(&"ب".repeat((len - 3 * threes) / 2));
    s
}

// ---------------------------------------------------------------------------------------------
// Inference: grammar and the conversation.
// ---------------------------------------------------------------------------------------------

/// Words a phrase of a left-to-right language cannot end on: articles, possessives,
/// demonstratives, prepositions, conjunctions, auxiliaries, subject pronouns and degree words
/// (English, then the main Latin-script languages).
const LTR_CONTINUING: &[&str] = &[
    "the", "a", "an", "my", "your", "his", "her", "its", "our", "their", "this", "these", "those",
    "of", "to", "in", "on", "at", "for", "with", "from", "by", "about", "into", "onto", "over",
    "under", "between", "and", "or", "but", "nor", "is", "are", "was", "were", "be", "been", "am",
    "will", "would", "can", "could", "should", "shall", "may", "might", "must", "do", "does",
    "did", "have", "has", "had", "very", "so", "too", "more", "most", "less", "some", "any",
    "every", "each", "no", "such", "than", "if", "because", "while", "which", "whose", "i'm",
    "you're", "we're", "they're", "it's", "le", "la", "les", "un", "une", "des", "du", "de", "el",
    "los", "las", "del", "der", "die", "das", "dem", "den", "ein", "eine", "il", "lo", "gli",
    "di", "et", "und", "y",
];

/// Words a phrase of a right-to-left language cannot end on (normalised by `normalize_rtl`):
/// prepositions, conjunctions, demonstratives, relatives and particles of Arabic, Persian and
/// Hebrew.
const RTL_CONTINUING: &[&str] = &[
    "في", "من", "على", "الى", "إلى", "عن", "مع", "و", "يا", "هذا", "هذه", "ذلك", "تلك", "كل",
    "بعض", "عند", "حتى", "لكن", "او", "أو", "ثم", "أن", "ان", "إن", "لا", "لم", "لن", "قد", "هل",
    "التي", "الذي", "اللي", "بين", "مثل", "غير", "بدون", "لأن", "عشان", "علشان", "به", "از", "به",
    "که", "با", "برای", "این", "آن", "של", "את", "עם", "על", "אל", "מן", "כמו", "גם", "אבל", "או",
    "כי", "אם", "זה", "זאת", "הזה", "הזאת", "יש", "אין", "לא", "כל", "בין", "אחרי", "לפני", "עד",
];

fn continues(word: &str, rtl: bool) -> bool {
    if rtl {
        static NORMALISED: std::sync::OnceLock<Vec<String>> = std::sync::OnceLock::new();
        let n = normalize_rtl(word);
        NORMALISED.get_or_init(|| RTL_CONTINUING.iter().map(|w| normalize_rtl(w)).collect()).contains(&n)
    } else {
        let lower = word.to_lowercase().replace('’', "'");
        LTR_CONTINUING.contains(&lower.as_str())
    }
}

fn is_function(word: &str, rtl: bool) -> bool {
    if rtl { is_rtl_function(word) } else { is_ltr_function(word) }
}

fn normalized(word: &str, rtl: bool) -> String {
    if rtl { normalize_rtl(word) } else { word.to_lowercase().replace('’', "'") }
}

/// Word pairs (adjacent words of one direction) seen in the conversation, and how often each word
/// was: hashed, in memory only, never stored.
#[derive(Clone, Debug, Default)]
pub struct PhraseMemory {
    pairs: HashMap<u64, u32>,
    words: HashMap<u64, u32>,
}

impl PhraseMemory {
    pub fn new() -> Self {
        Self::default()
    }

    /// Remembers the words of `text` and its adjacent word pairs (words of one direction separated by
    /// one run of spaces).
    pub fn remember(&mut self, text: &str) {
        for paragraph in text.split('\n') {
            let words = words_of(paragraph);
            for word in &words {
                *self.words.entry(word_key(&word.norm)).or_default() += 1;
            }
            for pair in words.windows(2) {
                if pair[0].rtl == pair[1].rtl && pair[0].space_after_only {
                    *self.pairs.entry(pair_key(&pair[0].norm, &pair[1].norm)).or_default() += 1;
                }
            }
        }
    }

    /// Whether `a` and `b` are a phrase here: seen side by side at least half of the times that either
    /// of them was seen. Two words that met once and are common apart ("DM", "HA") are not. (Half: the
    /// message with the insertion may itself be among those remembered.)
    pub fn knows(&self, a: &str, b: &str, rtl: bool) -> bool {
        let (a, b) = (normalized(a, rtl), normalized(b, rtl));
        let together = self.pairs.get(&pair_key(&a, &b)).copied().unwrap_or(0);
        let alone = |word: &str| self.words.get(&word_key(word)).copied().unwrap_or(0);
        together > 0 && a != b && 2 * together >= alone(&a).max(alone(&b))
    }

    pub fn len(&self) -> usize {
        self.pairs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.pairs.is_empty()
    }

    /// A number that changes whenever the memory does (for layout caches).
    pub fn fingerprint(&self) -> u64 {
        let one = |(k, n): (&u64, &u32)| (k ^ u64::from(*n)).wrapping_mul(0x9e37_79b9_7f4a_7c15).rotate_left(29);
        self.pairs.iter().chain(&self.words).map(one).fold(0, u64::wrapping_add)
    }
}

fn word_key(word: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    word.hash(&mut h);
    h.finish()
}

fn pair_key(a: &str, b: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    (a, b).hash(&mut h);
    h.finish()
}

struct Word {
    range: Range<usize>,
    rtl: bool,
    norm: String,
    /// Only spaces between it and the next token that is a word.
    space_after_only: bool,
}

/// The words of `text` (a framed word counts once), with what lies between them.
fn words_of(text: &str) -> Vec<Word> {
    let tokens = word_tokens(text);
    let mut words: Vec<Word> = Vec::new();
    let mut only_space = true;
    for t in &tokens {
        match t.kind {
            TokenKind::RtlWord | TokenKind::LtrWord => {
                if let Some(prev) = words.last_mut() {
                    prev.space_after_only = only_space;
                }
                let rtl = t.kind == TokenKind::RtlWord;
                let w = &text[t.range.clone()];
                words.push(Word { range: t.range.clone(), rtl, norm: normalized(w, rtl), space_after_only: false });
                only_space = true;
            }
            TokenKind::Space => {}
            _ => only_space = false,
        }
    }
    words
}

/// Whether what stands between two words parts them: an island never reaches across punctuation, a
/// bracket, a symbol or an emoji. Spaces, numbers and what is written inside names do not part.
fn is_barrier(between: &str) -> bool {
    between.chars().any(|c| {
        !(c.is_whitespace() && c != '\n'
            || c.is_alphanumeric()
            || is_combining_mark(c)
            || matches!(c, '-' | '–' | '&' | '+' | '%' | '\'' | '’' | '#' | '@' | '_' | '\u{200b}'..='\u{200f}' | '\u{061c}' | '\u{2060}'..='\u{2069}'))
    })
}

/// The one word of a stretch that is a name or a link by itself, whatever it means inside a phrase: in
/// capitals ("A", "TO"), or "and", "or", "but".
fn stands_alone(word: &str) -> bool {
    let capitals = word.chars().any(char::is_uppercase) && !word.chars().any(char::is_lowercase);
    capitals || matches!(normalize_rtl(&word.to_lowercase()).as_str(), "and" | "or" | "but" | "و" | "او" | "یا")
}

/// Islands the grammar and the conversation's `memory` find in a line of a paragraph of
/// direction `rtl`: a phrase of the other direction ending on a word that cannot end it, then at
/// most three words of the paragraph's direction, then a word of the other direction again, are one
/// phrase of the other direction with an insertion; so is a pair of words the conversation knows
/// ([`PhraseMemory::knows`]) around one word. Nothing but a link between them ("if و else") makes them
/// two things. Chains of such stretches make one island.
pub fn inferred_islands(text: &str, rtl: bool, memory: Option<&PhraseMemory>) -> Vec<Island> {
    let words = words_of(text);
    if words.len() < 3 {
        return Vec::new();
    }
    // Runs of words of one direction; a run after punctuation starts behind a barrier.
    struct Run {
        first: usize,
        last: usize,
        rtl: bool,
        barrier_before: bool,
    }
    let mut runs: Vec<Run> = Vec::new();
    for (k, w) in words.iter().enumerate() {
        let barrier = k > 0 && is_barrier(&text[words[k - 1].range.end..w.range.start]);
        match runs.last_mut() {
            Some(run) if run.rtl == w.rtl && !barrier => run.last = k,
            _ => runs.push(Run { first: k, last: k, rtl: w.rtl, barrier_before: barrier }),
        }
    }
    let foreign = !rtl;
    let mut spans: Vec<Range<usize>> = Vec::new();
    for r in 0..runs.len().saturating_sub(2) {
        let (a, x, b) = (&runs[r], &runs[r + 1], &runs[r + 2]);
        if a.rtl != foreign || x.rtl != rtl || b.rtl != foreign || x.barrier_before || b.barrier_before {
            continue;
        }
        let x_words = x.last - x.first + 1;
        if x_words > 3 {
            continue;
        }
        let last_a = &words[a.last];
        let first_b = &words[b.first];
        let a_text = &text[last_a.range.clone()];
        let b_text = &text[first_b.range.clone()];
        // A one-letter word ("a", "e") ending the stretch, with a one-letter word after the
        // insertion, is a label ("a أو b"), not a phrase.
        let letters = |s: &str| s.chars().filter(|c| c.is_alphabetic()).count();
        let label = letters(a_text) == 1 && letters(b_text) == 1;
        let cont = continues(a_text, foreign) && !label && !(a.first == a.last && stands_alone(a_text));
        let known = x_words == 1 && memory.is_some_and(|m| m.knows(a_text, b_text, foreign));
        // The Arabic and the Hebrew "and" are written as a part of the word after them.
        let link = |word: &str| {
            is_function(word, rtl) || continues(word, rtl) || rtl && word.starts_with(['و', 'ו']) || word == "یا"
        };
        let links = (x.first..=x.last).filter(|&k| link(&text[words[k].range.clone()])).count();
        // Nothing but "and", "or", "for" between two of them ("if و else") names two things.
        if links == x_words {
            continue;
        }
        let score = -2.5 + 3.5 * f32::from(u8::from(cont)) + 3.0 * f32::from(u8::from(known))
            + if x_words == 1 { 0.6 } else { 0.0 }
            - 1.2 * f32::from(u8::from(links > 0));
        if score > 0.0 {
            spans.push(words[a.first].range.start..words[b.last].range.end);
        }
    }
    // Chains: stretches that share a phrase make one island.
    spans.sort_by_key(|s| s.start);
    let mut merged: Vec<Range<usize>> = Vec::new();
    for s in spans {
        match merged.last_mut() {
            Some(m) if s.start < m.end => m.end = m.end.max(s.end),
            _ => merged.push(s),
        }
    }
    merged.into_iter().map(|range| Island { range, rtl: foreign }).collect()
}

#[cfg(test)]
mod tests {
    #[test]
    fn overrides_in_a_message_cannot_disguise_it() {
        for (text, rtl) in [
            ("see \u{202E}gpj.exe", false),
            ("photo_\u{202E}gpj.exe", false),
            ("open \u{202E}moc.live//:sptth\u{202C} now", false),
            ("ملف \u{202E}gpj.exe\u{202C} جديد", true),
            ("\u{202B}hello, world\u{202C}", false),
        ] {
            let bare: String = text.chars().filter(|&c| !is_override(c)).collect();
            let visible = |t: &str| {
                let order = screen_order(t, rtl, &[], None);
                let mut v: Vec<(usize, char)> =
                    t.char_indices().filter(|&(_, c)| !is_override(c)).map(|(i, c)| (order[&i], c)).collect();
                v.sort_unstable();
                v.into_iter().map(|x| x.1).collect::<String>()
            };
            assert_eq!(visible(text), visible(&bare), "{text:?}");
            // Nothing the sender wrote reaches the text engine, and offsets map back.
            let shown = display_line_with(text, rtl, &[], None);
            assert_eq!(shown.text.matches("gpj.exe").count(), text.matches("gpj.exe").count());
            assert!(!shown.is_plain() || !shown.text.contains(is_override));
            for (i, _) in text.char_indices() {
                assert_eq!(shown.to_logical(shown.to_display(i)), i);
            }
        }
        assert_eq!(without_overrides("photo_\u{202E}gpj.exe"), "photo_gpj.exe");
    }

    #[test]
    fn symbols_follow_the_chosen_word_edge_without_reordering_survivors() {
        let mut fixed = 0;
        let mut total = 0;
        for (text, word, rtl) in [
            ("כתבו כאן hello עכשיו", "hello", true),
            ("اكتب هنا hello الآن", "hello", true),
            ("please type שָׁלוֹם here", "שָׁלוֹם", false),
            ("please type عَرَبِيّ here", "عَرَبِيّ", false),
        ] {
            let start = text.find(word).unwrap();
            for trailing in [false, true] {
                let at = if trailing { start + word.len() } else { start };
                for symbol in ["🙂", "👩🏽‍💻", "🇮🇱", "1️⃣", "∞", "⚙️", "€"] {
                    let mut after = text.to_owned();
                    after.insert_str(at, symbol);
                    let old = screen_order(text, rtl, &[], None);
                    let spot = caret_spot(text, rtl, &[], None, at, trailing).unwrap();
                    let ranks = text[spot.anchor.clone()]
                        .char_indices()
                        .map(|(i, _)| old[&(spot.anchor.start + i)]);
                    let gap = if spot.right {
                        ranks.max().unwrap() + 1
                    } else {
                        ranks.min().unwrap()
                    };
                    let count = symbol.chars().count();
                    let expected = |set: &[Island]| {
                        let order = screen_order(&after, rtl, set, None);
                        old.iter().all(|(&i, &rank)| {
                            let key = if i >= at { i + symbol.len() } else { i };
                            order[&key] == if rank >= gap { rank + count } else { rank }
                        })
                    };
                    fixed += usize::from(!expected(&[]));
                    let islands = islands_after_typing(
                        text,
                        &after,
                        &[],
                        at,
                        symbol,
                        (rtl, rtl),
                        Some(rtl),
                        trailing,
                        None,
                    );
                    assert!(expected(&islands), "{text:?} {trailing} {symbol} {islands:?}");
                    let (bare, restored) = extract(&serialize(&after, &islands));
                    assert_eq!(bare, after);
                    assert!(expected(&restored));
                    // A later unrelated edit keeps the newly attached symbol in its phrase.
                    let mut updated = islands.clone();
                    adjust_islands(&mut updated, &format!("{after}."), after.len()..after.len(), 1);
                    assert_eq!(updated, islands);
                    total += 1;
                }
            }
        }
        println!("{total} symbol gestures, {fixed} corrections to the default layout");
        assert!(fixed > 0);
    }
    use super::*;
    use unicode_bidi::{BidiInfo, Level};

    /// What a reader sees, left to right (bidi controls and marks removed).
    fn seen(display: &str, rtl: bool) -> String {
        let info = BidiInfo::new(display, Some(if rtl { Level::rtl() } else { Level::ltr() }));
        let Some(para) = info.paragraphs.first() else {
            return String::new();
        };
        info.reorder_line(para, para.range.clone())
            .chars()
            .filter(|c| !matches!(c, '\u{200E}' | '\u{200F}' | '\u{2060}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}'))
            .collect()
    }

    fn island(text: &str, phrase: &str, rtl: bool) -> Island {
        let start = text.find(phrase).unwrap_or(0);
        Island { range: start..start + phrase.len(), rtl }
    }

    /// The order of three pieces on screen, left to right.
    fn order(seen: &str, pieces: [&str; 3]) -> [usize; 3] {
        pieces.map(|p| seen.find(p).unwrap_or(usize::MAX))
    }

    // "عربي" is drawn as its letters reversed in the visual string.
    const ARABI: &str = "يبرع";

    #[test]
    fn an_island_reads_as_one_phrase_with_its_insertion() {
        let text = "قلت له hello عربي world اليوم";
        // Without an island: three separate pieces in an Arabic sentence (world, عربي, hello
        // from the left).
        let plain = seen(&display_line_with(text, true, &[], None).text, true);
        let [h, a, w] = order(&plain, ["hello", ARABI, "world"]);
        assert!(w < a && a < h, "{plain}");
        // As the English phrase "hello world" with an Arabic word inside it.
        let phrase = island(text, "hello عربي world", false);
        let shown = seen(&display_line_with(text, true, std::slice::from_ref(&phrase), None).text, true);
        let [h, a, w] = order(&shown, ["hello", ARABI, "world"]);
        assert!(h < a && a < w, "{shown}");
        // The rest of the sentence stays right to left around it.
        assert!(shown.find("world").unwrap_or(0) < shown.find("هل").unwrap_or(usize::MAX), "{shown}");
    }

    #[test]
    fn islands_travel_as_isolates_and_come_back() {
        let text = "قلت له hello عربي world اليوم";
        let islands = vec![island(text, "hello عربي world", false)];
        let sent = serialize(text, &islands);
        assert_eq!(sent, "قلت له \u{2066}hello عربي world\u{2069} اليوم");
        // The receiver sees what the writer saw, with no composer and no inference.
        let writer = seen(&display_line_with(text, true, &islands, None).text, true);
        let reader = seen(&display_line_with(&sent, true, &[], None).text, true);
        assert_eq!(writer, reader);
        // Editing gets the bare text and the island back.
        assert_eq!(extract(&sent), (text.to_string(), islands.clone()));
        // Nested islands too.
        let nested = vec![island(text, "hello عربي world", false), island(text, "عربي", true)];
        let (bare, back) = extract(&serialize(text, &nested));
        assert_eq!(bare, text);
        assert_eq!(back, nested);
    }

    #[test]
    fn grammar_finds_a_phrase_with_an_insertion() {
        // (paragraph text, paragraph rtl, the island expected, or "" for none)
        let cases: &[(&str, bool, &str)] = &[
            // An English stretch cannot end on "the", "my", "of", "and", "is" ...
            ("شفت the عربي version امبارح", true, "the عربي version"),
            ("أرسل لي my جديد laptop بكرة", true, "my جديد laptop"),
            ("send me the عربي file", false, ""),
            ("هذا part of الخطة الجديدة plan تبعنا", true, "part of الخطة الجديدة plan"),
            ("حطيته in the ملف الثاني folder", true, "in the ملف الثاني folder"),
            ("I love قهوة and شاي", false, ""),
            // Two words with only a link between them are two things, not one phrase.
            ("The word في between كل words", false, ""),
            ("الفرق بين if و else بسيط", true, ""),
            ("آخذ سایز A یا AA را", true, ""),
            ("استعمل your وليس yours هنا", true, ""),
            // A word in capitals is a name, and a symbol parts.
            ("اربط A بعناوين IP أولا", true, ""),
            ("الظهور الأول the🤩 جاهزين show اليوم", true, ""),
            ("לך עם the חדש car שלך", true, "the חדש car"),
            // ... but words that can end a phrase leave the default order.
            ("قلت له hello عربي world اليوم", true, ""),
            ("ذهبت إلى Zoom ثم Teams", true, ""),
            ("رتبت meeting بعدها call", true, ""),
            // Not across punctuation, not around a long clause, not for one-letter labels.
            ("اكتب the. عربي world", true, ""),
            ("خذ the كتاب اللي على الطاولة book", true, ""),
            ("الخيار a أو b أفضل", true, ""),
        ];
        for &(text, rtl, expected) in cases {
            let found: Vec<&str> = inferred_islands(text, rtl, None).iter().map(|i| &text[i.range.clone()]).collect();
            let expected: Vec<&str> = if expected.is_empty() { vec![] } else { vec![expected] };
            assert_eq!(found, expected, "{text}");
        }
    }

    #[test]
    fn the_conversation_remembers_phrases() {
        let mut memory = PhraseMemory::new();
        memory.remember("hello world, how are you?");
        let text = "قلت له hello عربي world اليوم";
        let found: Vec<&str> =
            inferred_islands(text, true, Some(&memory)).iter().map(|i| &text[i.range.clone()]).collect();
        assert_eq!(found, vec!["hello عربي world"]);
        let shown = seen(&display_line_with(text, true, &[], Some(&memory)).text, true);
        let [h, a, w] = order(&shown, ["hello", ARABI, "world"]);
        assert!(h < a && a < w, "{shown}");
        // Words never seen together stay apart.
        assert!(inferred_islands("قلت له good عربي night", true, Some(&memory)).is_empty());
        assert!(memory.knows("Hello", "World", false));
        // The message itself is remembered once it is sent, and nothing moves.
        memory.remember(text);
        assert_eq!(inferred_islands(text, true, Some(&memory)).len(), 1);
        // Two words that met once and are mostly seen apart are no phrase.
        let mut memory = PhraseMemory::new();
        memory.remember("ابعت على DM HA");
        memory.remember("تابعنا على DM للمساعدة");
        memory.remember("شكرا لك HA");
        memory.remember("ابعت لنا DM");
        assert!(inferred_islands("ابعت على DM للمساعدة HA", true, Some(&memory)).is_empty());
    }

    /// Types `typed` at `at` in `text` (with `islands`), as the composer does.
    fn type_into(text: &mut String, islands: &mut Vec<Island>, at: usize, typed: &str, paragraph_rtl: bool) {
        let new = insertion_island(text, at, typed, paragraph_rtl, islands);
        text.insert_str(at, typed);
        if let Some(i) = new {
            islands.push(i);
        }
        adjust_islands(islands, text, at..at, typed.len());
    }

    #[test]
    fn typing_inside_a_phrase_makes_it_an_island() {
        // The owner's case: "hello world" typed in an Arabic sentence, then an Arabic word put
        // between "hello" and "world", letter by letter.
        let mut text = "قلت له hello world اليوم".to_string();
        let mut islands = Vec::new();
        let mut at = text.find("world").unwrap_or(0);
        for c in ["ع", "ر", "ب", "ي", " "] {
            type_into(&mut text, &mut islands, at, c, true);
            at += c.len();
        }
        assert_eq!(text, "قلت له hello عربي world اليوم");
        assert_eq!(islands.len(), 1);
        assert_eq!(&text[islands[0].range.clone()], "hello عربي world");
        assert!(!islands[0].rtl);
        // Typed in order instead, the same text has no island: the sentence decides.
        let mut text = "قلت له ".to_string();
        let mut islands = Vec::new();
        for w in ["hello ", "عربي ", "world ", "اليوم"] {
            let at = text.len();
            type_into(&mut text, &mut islands, at, w, true);
        }
        assert!(islands.is_empty());
        // English typed into an Arabic phrase inside English text: the phrase is an island.
        let mut text = "I said مرحبا بالعالم today".to_string();
        let mut islands = Vec::new();
        let at = text.find("بالعالم").unwrap_or(0);
        type_into(&mut text, &mut islands, at, "big ", false);
        assert_eq!(islands.iter().map(|i| &text[i.range.clone()]).collect::<Vec<_>>(), ["مرحبا big بالعالم"]);
        // Typing the other direction inside, at the ends, or outside any phrase: no island.
        let mut text = "قلت له hello world".to_string();
        let mut islands = Vec::new();
        let at = text.find("world").unwrap_or(0);
        type_into(&mut text, &mut islands, at, "big ", true);
        assert!(islands.is_empty());
        let end = text.len();
        type_into(&mut text, &mut islands, end, " عربي", true);
        assert!(islands.is_empty());
    }

    #[test]
    fn islands_follow_edits() {
        let mut text = "قلت hello عربي world اليوم".to_string();
        let start = text.find("hello").unwrap_or(0);
        let end = text.find(" اليوم").unwrap_or(0);
        let mut islands = vec![Island { range: start..end, rtl: false }];
        // Typing before the island moves it; at its end does not grow it.
        type_into(&mut text, &mut islands, 0, "و", true);
        assert_eq!(&text[islands[0].range.clone()], "hello عربي world");
        let at = islands[0].range.end;
        type_into(&mut text, &mut islands, at, "!", true);
        assert_eq!(&text[islands[0].range.clone()], "hello عربي world");
        // Deleting part of it shrinks it; deleting the insertion drops it.
        let w = text.find("world").unwrap_or(0);
        text.replace_range(w..w + 5, "");
        adjust_islands(&mut islands, &text, w..w + 5, 0);
        assert_eq!(&text[islands[0].range.clone()], "hello عربي ");
        let a = text.find("عربي").unwrap_or(0);
        let len = "عربي".len();
        text.replace_range(a..a + len, "");
        adjust_islands(&mut islands, &text, a..a + len, 0);
        assert!(islands.is_empty());
    }

    #[test]
    fn display_with_islands_maps_every_offset() {
        let text = "قلت له the عربي version و hello عربي world";
        let islands = vec![island(text, "hello عربي world", false)];
        let shown = display_line_with(text, true, &islands, None);
        for (i, c) in text.char_indices() {
            let d = shown.to_display(i);
            assert_eq!(shown.to_logical(d), i);
            assert_eq!(shown.text[d..].chars().next(), Some(c));
        }
        assert!(!shown.text.contains(|c| matches!(c, '\u{2066}'..='\u{2069}')));
    }
}
