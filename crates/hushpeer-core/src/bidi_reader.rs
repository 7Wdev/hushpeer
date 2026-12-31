//! The reader: a very small network that looks for the word that carries a sentence
//! (`docs/ui/bidi-intent.md`, section 1, round 18).
//!
//! A message that mixes languages is written in the language of its main verb, or of its subject
//! when it has none. The evidence of [`crate::bidi_intent`] counts words and knows lists of them;
//! the reader learns from the words themselves, from their spelling and from what stands beside
//! them. It gives every word a score for being the one that carries the sentence, and the message
//! leans to the side whose words score higher.

use crate::bidi_intent::{
    Token, TokenKind, bracketed_words, grammar_of, is_saying, normalize_rtl, quoted_words, reporting, set_phrase_words,
};
use crate::bidi_phrases::{another_word, loose_words, title_words};

/// Rows of the table of spelling pieces.
pub const BUCKETS: usize = 16384;
/// Spelling pieces of one word: the whole word, and its first and last one to three letters.
pub const PIECES: usize = 7;
/// What is known of a word besides its spelling ([`Word::facts`]).
pub const FACTS: usize = 32;
/// Words read. Of a longer text the first [`OPENING`] and the last ones: an order or a question
/// about a long passage stands before or after it ("... ترجم").
pub const MOST_WORDS: usize = 28;
const OPENING: usize = 18;

/// Columns of the table, and width of the two layers behind it.
const TABLE: usize = 16;
const WIDTH: usize = 40;

/// One word as the reader sees it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Word {
    pub rtl: bool,
    /// Rows of the table, `u16::MAX` for a piece the word is too short for.
    pub pieces: [u16; PIECES],
    /// One bit for each of [`FACTS`].
    pub facts: u32,
}

/// The rows of the spelling pieces of `word`.
pub(crate) fn pieces(word: &str, rtl: bool) -> [u16; PIECES] {
    let word = if rtl { normalize_rtl(word) } else { word.to_lowercase().replace('’', "'") };
    // Without the marks that direct a line and show nothing.
    let shown = |c: &char| !matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    let letters: Vec<char> = word.chars().filter(shown).collect();
    let row = |kind: u32, piece: &[char]| {
        // FNV-1a
        let mut h = (0x811c_9dc5_u32 ^ kind).wrapping_mul(0x0100_0193);
        for c in piece {
            for b in (*c as u32).to_le_bytes() {
                h = (h ^ u32::from(b)).wrapping_mul(0x0100_0193);
            }
        }
        ((h ^ (h >> 15)) as usize % BUCKETS) as u16
    };
    let mut out = [u16::MAX; PIECES];
    out[0] = row(0, &letters);
    for n in 1..=3 {
        if letters.len() > n {
            out[n] = row(n as u32, &letters[..n]);
            out[3 + n] = row(3 + n as u32, &letters[letters.len() - n..]);
        }
    }
    out
}

/// What stands between two words, or in front of the first.
#[derive(Clone, Copy, Default)]
struct Gap {
    pause: bool,
    stop: bool,
    number: bool,
}

/// The words of `text` as the reader sees them. With `writing`, more may come: the last word may
/// be the beginning of another one.
pub(crate) fn describe(text: &str, tokens: &[Token], writing: bool) -> Vec<Word> {
    let is_word = |t: &Token| matches!(t.kind, TokenKind::RtlWord | TokenKind::LtrWord);
    let all = tokens.iter().filter(|t| is_word(t)).count();
    // The words left out, by their place in the text.
    let skipped = if all > MOST_WORDS { OPENING..all - (MOST_WORDS - OPENING) } else { 0..0 };
    let mut words: Vec<(&str, bool)> = Vec::with_capacity(all.min(MOST_WORDS));
    let mut gaps: Vec<Gap> = Vec::with_capacity(all.min(MOST_WORDS));
    let mut gap = Gap::default();
    let mut place = 0;
    for t in tokens {
        if is_word(t) {
            place += 1;
            if skipped.contains(&(place - 1)) {
                gap = Gap::default();
                continue;
            }
        } else if skipped.contains(&place) {
            continue;
        }
        let piece = &text[t.range.clone()];
        match t.kind {
            TokenKind::RtlWord | TokenKind::LtrWord => {
                words.push((piece, t.kind == TokenKind::RtlWord));
                gaps.push(std::mem::take(&mut gap));
            }
            TokenKind::Number => gap.number = true,
            TokenKind::Space => {}
            _ => {
                gap.pause |= piece.contains([',', '،', ';', '؛', ':', '-', '–', '—', '(', ')', '=', '>', '→', '|']);
                gap.stop |= piece.contains(['.', '!', '?', '؟', '…', '۔']);
            }
        }
    }
    let asks = text.trim_end().ends_with(['?', '؟']);
    let growing = writing && text.ends_with(|c: char| c.is_alphanumeric() || crate::bidi_intent::is_combining_mark(c));
    let set = set_phrase_words(&words);
    let loose = loose_words(&words, writing.then_some(usize::from(growing)));
    let titles = title_words(&words);
    let (aside, quoted) = (bracketed_words(text, tokens), quoted_words(text, tokens));
    let place = |i: usize| if i < OPENING { i } else { i + skipped.len() };
    let reported = reporting(&words).1;
    let is = |of: &[bool], i: usize| of.get(i).copied().unwrap_or(false);
    let count = words.len();
    let mut out = Vec::with_capacity(count);
    let mut start = 0;
    for (r, run) in words.chunk_by(|a, b| a.1 == b.1).enumerate() {
        for (k, &(word, rtl)) in run.iter().enumerate() {
            let i = start + k;
            let unfinished = growing && i + 1 == count;
            let g = grammar_of(word, rtl);
            let letters = word.chars().count();
            let facts = [
                g.clause && !unfinished,
                g.function && !unfinished,
                g.phrase.orders() && !unfinished,
                g.phrase.orders_or_is_a_noun() && !unfinished,
                set[i],
                loose[i],
                g.phrase.is_time(),
                g.phrase.is_number(),
                g.phrase.is_link(),
                titles[i],
                another_word(&words, i),
                reported.contains(&i),
                is(&aside, place(i)),
                is(&quoted, place(i)),
                word.starts_with(char::is_uppercase),
                letters > 1 && word.chars().all(char::is_uppercase),
                letters <= 2,
                unfinished,
                i == 0,
                i == 1,
                i + 1 == count,
                k == 0,
                k + 1 == run.len(),
                run.len() == 1,
                run.len() >= 4,
                gaps[i].pause,
                gaps[i].stop,
                is_saying(word),
                writing,
                asks,
                gaps[i].number,
                r == 0,
            ];
            let facts: [bool; FACTS] = facts;
            let facts = facts.iter().enumerate().fold(0, |all, (bit, is)| all | u32::from(*is) << bit);
            out.push(Word { rtl, pieces: pieces(word, rtl), facts });
        }
        start += run.len();
    }
    out
}

/// The trained weights (`tools/bidi-reader`): a scale for each matrix and the score of a word's
/// direction (`f32`), the table (`i8`) and the other matrices (`i16`), little endian.
static WEIGHTS: &[u8; WEIGHTS_LEN] = include_bytes!("bidi_reader.bin");

/// Rows and columns of the matrices behind the table, as they are stored.
const SHAPES: [(usize, usize); 12] = [
    (TABLE, WIDTH),     // a word's own spelling,
    (TABLE, WIDTH),     // that of the word before it,
    (TABLE, WIDTH),     // that of the word after it,
    (FACTS, WIDTH),     // and the same for what is known of them
    (FACTS, WIDTH),
    (FACTS, WIDTH),
    (1, WIDTH),         // its direction
    (1, WIDTH),         // bias
    (WIDTH, WIDTH),     // second layer: the word,
    (4 * WIDTH, WIDTH), // the mean and the most of the words of each direction
    (1, WIDTH),         // bias
    (WIDTH, 1),         // the score
];
const SCALES: usize = SHAPES.len() + 2;
const WEIGHTS_LEN: usize = {
    let (mut n, mut i) = (4 * SCALES + BUCKETS * TABLE, 0);
    while i < SHAPES.len() {
        n += 2 * SHAPES[i].0 * SHAPES[i].1;
        i += 1;
    }
    n
};

struct Reader {
    table_scale: f32,
    table: &'static [u8],
    layers: [Vec<f32>; 12],
    direction: f32,
}

impl Reader {
    fn load() -> Self {
        let scale = |i: usize| f32::from_le_bytes(std::array::from_fn(|k| WEIGHTS[4 * i + k]));
        let (table, mut rest) = WEIGHTS[4 * SCALES..].split_at(BUCKETS * TABLE);
        let layers = std::array::from_fn(|i| {
            let (own, more) = rest.split_at(2 * SHAPES[i].0 * SHAPES[i].1);
            rest = more;
            own.as_chunks::<2>().0.iter().map(|b| f32::from(i16::from_le_bytes(*b)) * scale(1 + i)).collect()
        });
        Self { table_scale: scale(0), table, layers, direction: scale(SCALES - 1) }
    }
}

/// `out += scale * row` of matrix `m`.
fn add(out: &mut [f32; WIDTH], m: &[f32], row: usize, scale: f32) {
    if let Some(weights) = m.get(row * WIDTH..(row + 1) * WIDTH) {
        out.iter_mut().zip(weights).for_each(|(o, w)| *o += scale * w);
    }
}

/// [`read`] for a text as it stands and for one still being written. The last few texts are
/// remembered: one is read again for every guess of what the chat is written in.
pub(crate) fn read_text(text: &str, tokens: &[Token]) -> [f32; 2] {
    const REMEMBERED: usize = 8;
    thread_local! {
        static LAST: std::cell::RefCell<std::collections::VecDeque<(String, [f32; 2])>> = std::cell::RefCell::default();
    }
    LAST.with_borrow_mut(|last| {
        if let Some((_, scores)) = last.iter().find(|(known, _)| known == text) {
            return *scores;
        }
        let scores = [false, true].map(|writing| read(&describe(text, tokens, writing)));
        last.truncate(REMEMBERED - 1);
        last.push_front((text.to_string(), scores));
        scores
    })
}

/// How much more likely it is, as a logit, that a right-to-left word carries the sentence than a
/// left-to-right one. 0 unless there are words of both directions.
fn read(words: &[Word]) -> f32 {
    if words.iter().all(|w| w.rtl) || words.iter().all(|w| !w.rtl) {
        return 0.0;
    }
    static READER: std::sync::OnceLock<Reader> = std::sync::OnceLock::new();
    let reader = READER.get_or_init(Reader::load);
    let [own, before, after, known, known_before, known_after, side, bias, second, summary, second_bias, score] = &reader.layers;
    let spelled: Vec<[f32; TABLE]> = words
        .iter()
        .map(|w| {
            let mut sum = [0.0; TABLE];
            for &row in &w.pieces {
                let at = usize::from(row) * TABLE;
                if let Some(row) = reader.table.get(at..at + TABLE).filter(|_| row != u16::MAX) {
                    sum.iter_mut().zip(row).for_each(|(s, b)| *s += f32::from(*b as i8));
                }
            }
            sum.map(|s| s * reader.table_scale)
        })
        .collect();
    let first: Vec<[f32; WIDTH]> = (0..words.len())
        .map(|i| {
            let mut h: [f32; WIDTH] = std::array::from_fn(|k| bias[k]);
            for (at, spelling, facts) in [(Some(i), own, known), (i.checked_sub(1), before, known_before), (Some(i + 1), after, known_after)] {
                let Some((word, row)) = at.and_then(|at| words.get(at).zip(spelled.get(at))) else { continue };
                row.iter().enumerate().for_each(|(k, v)| add(&mut h, spelling, k, *v));
                let mut left = word.facts;
                while left != 0 {
                    add(&mut h, facts, left.trailing_zeros() as usize, 1.0);
                    left &= left - 1;
                }
            }
            add(&mut h, side, 0, if words[i].rtl { 1.0 } else { -1.0 });
            h.map(|v| v.max(0.0))
        })
        .collect();
    // What the words of each direction have in common: mean and most.
    let mut common: [f32; WIDTH] = std::array::from_fn(|k| second_bias[k]);
    for (d, rtl) in [true, false].into_iter().enumerate() {
        let of = || words.iter().zip(&first).filter(|(w, _)| w.rtl == rtl).map(|(_, h)| h);
        let count = of().count().max(1) as f32;
        let (mut sum, mut most) = ([0.0f32; WIDTH], [0.0f32; WIDTH]);
        for h in of() {
            sum.iter_mut().zip(h).for_each(|(s, v)| *s += v);
            most.iter_mut().zip(h).for_each(|(m, v)| *m = if *v > *m { *v } else { *m });
        }
        for k in 0..WIDTH {
            add(&mut common, summary, d * WIDTH + k, sum[k] / count);
            add(&mut common, summary, (2 + d) * WIDTH + k, most[k]);
        }
    }
    let mut sides = [0.0f32; 2];
    for (word, h) in words.iter().zip(&first) {
        let mut out = common;
        h.iter().enumerate().for_each(|(k, v)| add(&mut out, second, k, *v));
        let points: f32 = out.iter().zip(score).map(|(v, w)| v.max(0.0) * w).sum();
        let points = points + if word.rtl { reader.direction } else { -reader.direction };
        sides[usize::from(word.rtl)] += points.clamp(-30.0, 30.0).exp();
    }
    sides[1].ln() - sides[0].ln()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bidi_intent::{paragraph_intent, tokenize};

    fn score(text: &str) -> f32 {
        read(&describe(text, &tokenize(text), false))
    }

    #[test]
    fn it_points_at_the_word_that_carries_the_sentence() {
        for text in ["بكرا عندي meeting مع the new manager", "שכחתי את the charger בבית", "فردا میریم shopping با دوستام"] {
            assert!(score(text) > 1.0, "{text}: {}", score(text));
        }
        for text in ["my grandmother always makes كنافة for the neighbours", "can you bring the كتاب tomorrow", "je vais acheter du خبز ce soir"] {
            assert!(score(text) < -1.0, "{text}: {}", score(text));
        }
    }

    #[test]
    fn it_says_nothing_of_one_language_and_takes_any_text() {
        for text in ["", "hello there", "مرحبا يا صديقي", "123 !؟ 🎉"] {
            assert_eq!(score(text), 0.0, "{text}");
        }
        // Far more words than are read, words without an end, marks alone.
        let long = "كلمة word ".repeat(400);
        let word = format!("{} {}", "ا".repeat(5000), "x".repeat(5000));
        for text in [long.as_str(), word.as_str(), "\u{064e}\u{064e} a ب", "I ا", "\u{200f}\u{2066}"] {
            assert!(score(text).is_finite(), "{}", text.len());
        }
        assert_eq!(describe(&long, &tokenize(&long), true).len(), MOST_WORDS);
    }

    #[test]
    fn an_order_at_either_end_of_a_long_passage_is_read() {
        let english = "The museum opened a new wing last spring and the visitors who came on the first day \
            waited for almost an hour because only one of the three doors was open and nobody had told them \
            about the other entrance behind the garden";
        let arabic = "افتتح المتحف جناحا جديدا في الربيع الماضي والزوار الذين جاؤوا في اليوم الاول انتظروا ساعة \
            كاملة لان بابا واحدا فقط من الابواب الثلاثة كان مفتوحا ولم يخبرهم احد عن المدخل الاخر خلف الحديقة";
        for passage in [english, arabic] {
            assert!(passage.split_whitespace().count() > MOST_WORDS);
        }
        let last = describe(&format!("{english} ترجم"), &tokenize(&format!("{english} ترجم")), false);
        assert_eq!((last.len(), last[MOST_WORDS - 1].rtl), (MOST_WORDS, true));
        for text in [format!("{english} ترجم لي هذا"), format!("ترجم لي هذا {english}")] {
            assert!(paragraph_intent(&text, 0.0).rtl, "{text}");
        }
        for text in [format!("{arabic} translate this please"), format!("translate this please {arabic}")] {
            assert!(!paragraph_intent(&text, 0.0).rtl, "{text}");
        }
    }

    #[test]
    fn a_text_read_again_reads_the_same() {
        let texts: Vec<String> = (0..20).map(|n| format!("بدي {n} coffee من the shop {n}")).collect();
        let first: Vec<_> = texts.iter().map(|t| read_text(t, &tokenize(t))).collect();
        let again: Vec<_> = texts.iter().map(|t| read_text(t, &tokenize(t))).collect();
        assert_eq!(first, again);
        assert_eq!(first[3][0], score(&texts[3]));
    }

    #[test]
    fn pieces_of_a_word_are_its_beginning_and_end() {
        let of = |w: &str, rtl| pieces(w, rtl);
        // The same word with a hamza or a capital more or less.
        assert_eq!(of("أكتب", true), of("اكتب", true));
        assert_eq!(of("Hello", false), of("hello", false));
        assert_eq!(of("\u{200f}اكتب", true), of("اكتب", true));
        // "سافرت" and "سافرنا" begin alike and end differently.
        let (a, b) = (of("سافرت", true), of("سافرنا", true));
        assert!(a[1..4] == b[1..4] && a[0] != b[0] && a[4..] != b[4..]);
        // A letter has no beginning and end of its own.
        assert_eq!(of("a", false)[1..], [u16::MAX; PIECES - 1]);
        assert!(a.iter().all(|row| usize::from(*row) < BUCKETS));
    }
}
