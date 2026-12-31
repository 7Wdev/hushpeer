//! Context-aware writing direction for mixed-direction text ("intent").
//!
//! Unicode's bidi algorithm takes a paragraph's direction from its first strong letter (UAX #9
//! P2-P3). That is wrong for most real mixed messages: "Hey حبيبي كيف حالك؟" is an Arabic
//! sentence that starts with an English greeting; "Zoom ב-10, אל תאחרו" is Hebrew that starts
//! with a brand; "محمد said he'll be late" is English that starts with a name. And inside a
//! paragraph, phone numbers, times, links, hashtags and multi-word embedded phrases get
//! scrambled by the neutral-resolution rules.
//!
//! This module works out what the writer meant:
//!
//! 1. **Matrix language.** In code-switched text one language supplies the grammar (function
//!    words, prefixes, punctuation) and the other only inserts words or phrases (the "matrix
//!    language frame" of code-switching research). The paragraph direction is the matrix
//!    language's direction. The evidence ([`Features`]) is combined by a small logistic model
//!    ([`MODEL`]) trained by `train_intent_model` (an ignored test) on generated messages
//!    (`intent_training.rs`), and measured against UAX #9 and the word-ratio heuristic on
//!    hand-written ones it never saw (`intent_corpus.rs`, `intent_blind.rs`).
//! 2. **Context.** A conversation prior (the direction of recent messages) breaks ties. While a
//!    paragraph is being written it keeps the direction it is shown in until the model is sure
//!    of the other one ([`settled_direction`]).
//! 3. **Isolation.** Embedded phrases of the other direction, numbers with separators, links,
//!    e-mail addresses, mentions, hashtags and code are wrapped in Unicode isolates
//!    (LRI/RLI/FSI ... PDI) for display, so each stays in one piece and in its own order.
//!
//! Stored text never changes: isolates are added at display time only ([`isolate_line`]).

use crate::bidi_phrases::{PhraseWord, another_word, gives_order, loose_words, phrase_word, title_words};
use crate::bidi_reader::read_text;
use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::sync::OnceLock;
use unicode_bidi::{BidiInfo, Level};

/// Direction of a strong character: `Some(true)` right to left, `Some(false)` left to right,
/// `None` for weak and neutral characters (digits, punctuation, marks, spaces, emoji).
#[inline]
pub fn strong_direction(c: char) -> Option<bool> {
    use unicode_bidi::{BidiClass, bidi_class};
    use unicode_properties::{GeneralCategoryGroup, UnicodeGeneralCategory};

    match c {
        // Explicit directional controls also participate in layout.
        '\u{061c}' | '\u{200f}' | '\u{202b}' | '\u{202e}' | '\u{2067}' => Some(true),
        '\u{200e}' | '\u{202a}' | '\u{202d}' | '\u{2066}' => Some(false),
        _ if c.is_ascii_alphabetic() => Some(false),
        _ if c.is_ascii() || c.general_category_group() != GeneralCategoryGroup::Letter => None,
        _ => match bidi_class(c) {
            BidiClass::R | BidiClass::AL => Some(true),
            BidiClass::L => Some(false),
            _ => None,
        },
    }
}

/// Combining marks: every Arabic and Hebrew diacritic (harakat, tanwin, shadda, sukun,
/// superscript alef, Quranic marks, niqqud, dagesh, shin/sin dots, cantillation), Syriac, Thaana
/// and N'Ko vowels, generic combining diacritics, joiners and variation selectors. They belong
/// to the letter before them and never split a word.
#[inline]
pub fn is_combining_mark(c: char) -> bool {
    matches!(
        c as u32,
        0x0300..=0x036F
            | 0x0483..=0x0489
            | 0x0591..=0x05BD
            | 0x05BF
            | 0x05C1..=0x05C2
            | 0x05C4..=0x05C5
            | 0x05C7
            | 0x0610..=0x061A
            | 0x064B..=0x065F
            | 0x0670
            | 0x06D6..=0x06DC
            | 0x06DF..=0x06E4
            | 0x06E7..=0x06E8
            | 0x06EA..=0x06ED
            | 0x0711
            | 0x0730..=0x074A
            | 0x07A6..=0x07B0
            | 0x07EB..=0x07F3
            | 0x07FD
            | 0x0816..=0x0819
            | 0x081B..=0x0823
            | 0x0825..=0x0827
            | 0x0829..=0x082D
            | 0x0859..=0x085B
            | 0x0898..=0x089F
            | 0x08CA..=0x08E1
            | 0x08E3..=0x08FF
            | 0x1AB0..=0x1AFF
            | 0x1DC0..=0x1DFF
            | 0x200C..=0x200D
            | 0x20D0..=0x20FF
            | 0xFB1E
            | 0xFE00..=0xFE0F
            | 0xFE20..=0xFE2F
            | 0x1F3FB..=0x1F3FF
            | 0xE0020..=0xE007F
            | 0xE0100..=0xE01EF
    )
}

/// Script of a word whose diacritics most fonts lack, so it needs a font that has every mark
/// of its script: Hebrew cantillation (te'amim), meteg, rafe, upper and lower dots, qamats
/// qatan; Arabic Quranic annotation marks, honorific signs and the extended marks. Ordinary
/// harakat, shadda, sukun, tanwin, superscript alef and the niqqud vowels, dagesh and shin/sin
/// dots are in every bundled font and do not count.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompleteMarks {
    Hebrew,
    Arabic,
}

/// See [`CompleteMarks`].
pub fn needs_complete_marks(word: &str) -> Option<CompleteMarks> {
    for c in word.chars() {
        match c as u32 {
            0x0591..=0x05AF | 0x05BD | 0x05BF | 0x05C4 | 0x05C5 | 0x05C7 => {
                return Some(CompleteMarks::Hebrew);
            }
            0x0610..=0x061A | 0x0656..=0x065F | 0x06D6..=0x06ED | 0x08CA..=0x08FF => {
                return Some(CompleteMarks::Arabic);
            }
            _ => {}
        }
    }
    None
}

#[inline]
pub(crate) fn is_decimal_digit(c: char) -> bool {
    use unicode_properties::{GeneralCategory, UnicodeGeneralCategory};
    c.general_category() == GeneralCategory::DecimalNumber
}

fn is_any_digit(c: char) -> bool {
    c.is_ascii_digit() || matches!(c as u32, 0x0660..=0x0669 | 0x06F0..=0x06F9) || c.is_numeric()
}

#[inline]
fn is_rtl_digit(c: char) -> bool {
    matches!(c as u32, 0x0660..=0x0669 | 0x06F0..=0x06F9)
}

#[inline]
fn is_emoji_char(c: char) -> bool {
    matches!(
        c as u32,
        0x1F000..=0x1FAFF | 0x2600..=0x27BF | 0x2B00..=0x2BFF | 0x2190..=0x21FF | 0x2300..=0x23FF
            | 0x25A0..=0x25FF | 0xF0001..=0xF0028
    )
}

/// Kind of a token.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TokenKind {
    /// A word of right-to-left letters (with its marks).
    RtlWord,
    /// A word of left-to-right letters (with its marks and inner apostrophes or hyphens).
    LtrWord,
    /// A number, possibly with separators and units: `10:30`, `+972-50-123`, `5%`, `٢٠٢٦`.
    Number,
    /// A link, e-mail address, mention, hashtag, path or piece of code.
    Technical,
    /// An emoji sequence.
    Emoji,
    /// White space.
    Space,
    /// Punctuation and symbols.
    Punct,
}

/// A token: a byte range of the text and its kind.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token {
    pub range: Range<usize>,
    pub kind: TokenKind,
}

fn is_opening(c: char) -> bool {
    matches!(c, '(' | '[' | '{' | '"' | '\'' | '«' | '“' | '‘' | '„' | '<' | '‹')
}

fn is_closing_or_final(c: char) -> bool {
    matches!(
        c,
        ')' | ']' | '}' | '"' | '\'' | '»' | '”' | '’' | '>' | '›' | '.' | ',' | ';' | ':' | '!'
            | '?' | '؟' | '،' | '؛' | '…' | '۔'
    )
}

/// True for a chunk that is a link, e-mail address, mention, hashtag, path or code.
fn is_technical(core: &str) -> bool {
    let lower = core.to_ascii_lowercase();
    if lower.contains("://") || lower.starts_with("www.") {
        return true;
    }
    let chars: Vec<char> = core.chars().collect();
    if chars.len() < 2 {
        return false;
    }
    if let Some(at) = core.find('@') {
        // e-mail (x@y.z) or mention (@name)
        if at == 0 || core[at + 1..].contains('.') {
            return chars.iter().skip(1).any(|c| c.is_alphanumeric());
        }
    }
    if core.starts_with('#') && chars[1].is_alphanumeric() {
        // A numbered reference stays with its label ("item #42").
        return !chars[1..].iter().copied().all(is_decimal_digit);
    }
    if core.contains("::") || core.contains("()") || core.contains("=>") || core.contains("->")
        || core.starts_with('`')
    {
        return true;
    }
    let has_letter = chars.iter().any(|c| c.is_alphabetic());
    // Codes mixing Latin letters and digits: v2.0, COVID-19, 4K, iPhone15, mp3, A4.
    if chars.iter().any(|c| c.is_ascii_digit())
        && chars.iter().any(|c| c.is_ascii_alphabetic())
        && chars.iter().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
    {
        return true;
    }
    // snake_case identifiers and file paths
    if has_letter && core.contains('_') {
        return true;
    }
    if has_letter && (core.contains('/') || core.contains('\\')) && !core.ends_with('/') {
        return true;
    }
    // file names and domains: "report.pdf", "hushpeer.app"
    if let Some(dot) = core.rfind('.') {
        let (stem, ext) = (&core[..dot], &core[dot + 1..]);
        if !stem.is_empty()
            && (2..=5).contains(&ext.len())
            && ext.chars().all(|c| c.is_ascii_alphanumeric())
            && stem.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '.')
            && ext.chars().any(|c| c.is_ascii_alphabetic())
        {
            return true;
        }
    }
    false
}

/// True for a chunk that is a number with separators or units.
fn is_number_like(core: &str) -> bool {
    let mut digits = 0;
    let mut chars = core.chars().peekable();
    let mut last = ' ';
    while let Some(c) = chars.next() {
        // "2+2=4" is one thing, written left to right (in Arabic-Indic digits, right to left).
        let relation = matches!(c, '=' | '≈' | '≠' | '÷')
            && last.is_ascii_digit()
            && chars.peek().is_none_or(|c| c.is_ascii_digit() || matches!(c, '-' | '+'));
        last = c;
        if is_any_digit(c) {
            digits += 1;
        } else if !relation && !matches!(
            c,
            '.' | ',' | ':' | '/' | '-' | '+' | '%' | '٪' | '×' | '$' | '€' | '£' | '₪' | '¥' | '#'
                | '(' | ')' | '٫' | '٬' | '–' | '°' | '*'
        ) {
            return false;
        }
    }
    digits > 0
}

/// Splits `text` into tokens.
pub fn tokenize(text: &str) -> Vec<Token> {
    let mut out = Vec::new();
    let mut i = 0;
    let bytes = text.len();
    while i < bytes {
        let c = text[i..].chars().next().unwrap_or(' ');
        if c.is_whitespace() {
            let start = i;
            while i < bytes {
                let d = text[i..].chars().next().unwrap_or('x');
                if !d.is_whitespace() {
                    break;
                }
                i += d.len_utf8();
            }
            out.push(Token { range: start..i, kind: TokenKind::Space });
            continue;
        }
        // A whitespace-delimited chunk.
        let start = i;
        while i < bytes {
            let d = text[i..].chars().next().unwrap_or(' ');
            if d.is_whitespace() {
                break;
            }
            i += d.len_utf8();
        }
        tokenize_chunk(text, start..i, &mut out);
    }
    out
}

fn tokenize_chunk(text: &str, chunk: Range<usize>, out: &mut Vec<Token>) {
    let s = &text[chunk.clone()];
    // Peel opening and closing punctuation, then classify the core as a whole.
    let lead: usize = s.chars().take_while(|&c| is_opening(c)).map(char::len_utf8).sum();
    let rest = &s[lead..];
    let trail: usize = rest
        .chars()
        .rev()
        .take_while(|&c| is_closing_or_final(c))
        .map(char::len_utf8)
        .sum();
    let core_range = (chunk.start + lead)..(chunk.end - trail);
    let core = &text[core_range.clone()];
    if !core.is_empty() && (is_technical(core) || is_number_like(core)) {
        if lead > 0 {
            out.push(Token { range: chunk.start..chunk.start + lead, kind: TokenKind::Punct });
        }
        let kind = if is_technical(core) { TokenKind::Technical } else { TokenKind::Number };
        out.push(Token { range: core_range.clone(), kind });
        if trail > 0 {
            out.push(Token { range: core_range.end..chunk.end, kind: TokenKind::Punct });
        }
        return;
    }

    // Scan characters: letters by direction, digits, emoji, punctuation.
    let chars: Vec<(usize, char)> = s.char_indices().map(|(b, c)| (chunk.start + b, c)).collect();
    let end_of = |j: usize| chars.get(j).map_or(chunk.end, |&(b, _)| b);
    let mut j = 0;
    while j < chars.len() {
        let (b, c) = chars[j];
        let kind = if let Some(rtl) = strong_direction(c) {
            if rtl { TokenKind::RtlWord } else { TokenKind::LtrWord }
        } else if is_any_digit(c) {
            TokenKind::Number
        } else if is_emoji_char(c) {
            TokenKind::Emoji
        } else if is_combining_mark(c) {
            // A stray mark (no base letter): punctuation-like.
            TokenKind::Punct
        } else {
            TokenKind::Punct
        };
        let mut k = j + 1;
        while k < chars.len() {
            let n = chars[k].1;
            let continues = match kind {
                TokenKind::RtlWord => {
                    strong_direction(n) == Some(true)
                        || is_combining_mark(n)
                        || n == '\u{0640}'
                        // Hebrew geresh and gershayim inside a word: צה״ל, ג׳ירפה
                        || (matches!(n, '\u{05F3}' | '\u{05F4}' | '"' | '\'')
                            && chars.get(k + 1).is_some_and(|&(_, m)| strong_direction(m) == Some(true)))
                }
                TokenKind::LtrWord => {
                    strong_direction(n) == Some(false)
                        || is_combining_mark(n)
                        // don't, e-mail, rock'n'roll
                        || (matches!(n, '\'' | '’' | '-')
                            && chars.get(k + 1).is_some_and(|&(_, m)| strong_direction(m) == Some(false)))
                }
                TokenKind::Number => {
                    is_any_digit(n)
                        || (matches!(n, '.' | ',' | ':' | '/' | '-' | '٫' | '٬')
                            && chars.get(k + 1).is_some_and(|&(_, m)| is_any_digit(m)))
                        || matches!(n, '%' | '٪')
                }
                TokenKind::Emoji => is_emoji_char(n) || is_combining_mark(n),
                _ => false,
            };
            if !continues {
                break;
            }
            k += 1;
        }
        out.push(Token { range: b..end_of(k), kind });
        j = k;
    }
}

// ---------------------------------------------------------------------------------------------
// Matrix-language evidence.
// ---------------------------------------------------------------------------------------------

/// Function words of left-to-right languages (English and the main Latin-script languages).
const LTR_FUNCTION: &[&str] = &[
    "the", "a", "an", "is", "are", "was", "were", "be", "been", "am", "to", "of", "and", "or",
    "in", "on", "at", "for", "with", "from", "by", "this", "that", "these", "those", "it", "its",
    "it's", "i", "i'm", "im", "you", "we", "they", "he", "she", "my", "your", "our", "their",
    "his", "her", "not", "don't", "dont", "do", "does", "did", "have", "has", "had", "will",
    "would", "can", "could", "should", "just", "so", "but", "if", "then", "what", "how", "why",
    "where", "when", "who", "me", "him", "them", "us", "about", "as", "all", "there", "here",
    "very", "too", "also", "no", "yes", "let's", "lets", "gonna", "wanna", "u", "ur", "pls",
    "he'll", "i'll", "we'll", "you'll", "she'll", "they'll", "we're", "you're", "they're",
    "i've", "we've", "can't", "won't", "didn't", "isn't",
    "please", "thanks", "see", "said", "says", "tell", "told", "going", "got", "get",
    // Spanish, French, Portuguese, Italian, German, Dutch, Turkish
    "el", "la", "los", "las", "de", "del", "que", "y", "en", "un", "una", "es", "por", "para",
    "con", "le", "les", "et", "est", "des", "du", "je", "tu", "il", "elle", "nous", "vous", "pas",
    "der", "die", "das", "und", "ist", "nicht", "ich", "du", "wir", "ein", "eine", "mit", "het",
    "een", "en", "ve", "bir", "bu", "ne", "da", "di", "che", "il", "non", "per", "o", "e",
];

/// Function words of right-to-left languages, normalised by [`normalize_rtl`] (Arabic, Persian,
/// Urdu, Hebrew, Yiddish).
const RTL_FUNCTION: &[&str] = &[
    // Arabic (standard and colloquial)
    "في", "من", "علي", "الي", "عن", "مع", "هذا", "هذه", "ذلك", "تلك", "هو", "هي", "انا", "انت",
    "انتي", "نحن", "احنا", "هم", "لا", "ما", "لم", "لن", "ان", "كان", "كانت", "يا", "و", "ثم",
    "او", "بس", "مش", "مو", "لي", "لك", "له", "لها", "عندي", "عندك", "ايش", "شو", "وين", "كيف",
    "ليش", "اللي", "الي", "هاد", "هيك", "بدي", "حتي", "قد", "كل", "بعد", "قبل", "لما", "عشان",
    "علشان", "يعني", "طيب", "ال", "الـ", "بالـ", "للـ", "والـ", "بـ", "لـ", "هل", "اذا", "لو",
    "ولا", "وانا", "وانت", "فيه", "فيها", "عليه", "عليك", "منه", "منك", "معك", "معي", "اي",
    "اليوم", "الحين", "هلق", "دلوقتي", "بكره", "بكرة",
    "لكن", "ولكن", "بل", "الا", "لان", "عند", "عندما", "بين", "بدون", "ضد", "منذ", "تحت", "فوق", "حول", "هنا", "هناك", "كما", "مثل", "جدا",
    "دائما", "دايما", "فيك", "فيكم", "فيهم", "فينا", "عليكم", "عليها", "عليهم", "علينا", "لنا", "لكم", "لهم", "منها", "منهم", "منكم", "بيك",
    "بيه", "بيها", "ليك", "وهو", "وهي", "وهذا", "وان", "ولو", "وما", "ومن", "وفي", "وعلي", "ومع", "اما",
    // ... of North Africa
    "تاع", "تع", "نتاع", "ديال", "بزاف", "باش", "بصح", "كي", "كيما", "برك", "كاش", "هادا", "هادي", "هذي", "هاذا", "هاذي", "هاذ", "هادو", "هذو",
    "درك", "دوك", "دابا", "ديما", "قاع", "والو", "بلي", "باه",
    // Persian
    "در", "به", "از", "که", "این", "آن", "را", "با", "است", "هست", "نیست", "من", "تو", "ما",
    "شما", "برای", "هم", "یک", "اما", "ولی", "چی", "چه", "کجا", "چرا", "می", "رو", "تا",
    // Urdu
    "کا", "کی", "کے", "میں", "ہے", "ہیں", "نہیں", "اور", "کو", "سے", "پر", "یہ", "وہ", "ہم",
    "آپ", "تم", "بھی",
    // Hebrew and Yiddish
    "של", "את", "זה", "זאת", "זו", "הוא", "היא", "אני", "אתה", "אנחנו", "הם", "הן", "לא", "כן",
    "גם", "אבל", "או", "עם", "על", "אל", "מה", "למה", "איך", "איפה", "מתי", "יש", "אין", "כי",
    "אם", "רק", "עוד", "כל", "כמו", "אז", "היה", "הייתה", "אותו", "אותה", "לי", "לך", "לו",
    "לה", "שלי", "שלך", "שלו", "ממש", "פה", "שם", "בוא", "תגיד", "אחרי", "לפני", "היום",
    "מחר", "עכשיו", "זהו", "ב", "ל", "ה", "ו", "מ", "ש", "כ", "איז", "און", "ניט", "דאס",
];

/// Hebrew one-letter prefixes written before a Latin word or a number with a hyphen or maqaf:
/// "ב-Zoom", "ל-iPhone", "ה-API", "ב-10". A strong sign that Hebrew is the matrix language.
const HEBREW_PREFIXES: &[char] = &['ב', 'ל', 'ה', 'ו', 'מ', 'ש', 'כ'];

/// Arabic and Hebrew punctuation and signs that only a right-to-left writer types.
const RTL_PUNCT: &[char] = &['؟', '،', '؛', '۔', '٪', '٫', '٬', '״', '׳', '־'];

/// Normalises a right-to-left word for lookup: removes marks and tatweel, unifies alef forms,
/// final yeh and teh marbuta variants.
pub fn normalize_rtl(word: &str) -> String {
    // Never longer than the word: every letter put for another one is as long.
    let mut out = String::with_capacity(word.len());
    for c in word.chars() {
        match c {
            'أ' | 'إ' | 'آ' | 'ٱ' => out.push('ا'),
            'ى' => out.push('ي'),
            '\u{0640}' => {}
            c if c.is_ascii() || !is_combining_mark(c) => out.push(c),
            _ => {}
        }
    }
    out
}

/// What a word is by itself: one that makes a clause (or a verb by its form), a function word,
/// and what it can be in a phrase.
#[derive(Clone, Copy)]
pub(crate) struct Grammar {
    pub(crate) clause: bool,
    pub(crate) function: bool,
    pub(crate) phrase: PhraseWord,
}

/// The [`Grammar`] of `word` in its own language. A line being written is read again with every
/// letter, and its words are the same but for one: they are remembered, in memory only.
pub(crate) fn grammar_of(word: &str, rtl: bool) -> Grammar {
    const REMEMBERED: usize = 4096;
    thread_local! {
        static WORDS: std::cell::RefCell<[HashMap<String, Grammar>; 2]> = std::cell::RefCell::default();
    }
    WORDS.with_borrow_mut(|words| {
        let words = &mut words[usize::from(rtl)];
        if let Some(known) = words.get(word) {
            return *known;
        }
        let grammar = if rtl {
            Grammar { clause: is_rtl_clause(word), function: is_rtl_function(word), phrase: phrase_word(word, true) }
        } else {
            Grammar { clause: is_ltr_clause(word), function: is_ltr_function(word), phrase: phrase_word(word, false) }
        };
        if words.len() >= REMEMBERED {
            words.clear();
        }
        words.insert(word.to_string(), grammar);
        grammar
    })
}

/// Words that make a clause: pronouns, copulas, auxiliaries, negations, question words, the verbs
/// of saying and going. In a message that mixes languages they come from the language it is
/// written in, while nouns, names, adjectives and articles come along with any foreign phrase
/// ("the new phone خربان": the clause is Arabic).
const LTR_CLAUSE: &[&str] = &[
    "is", "are", "was", "were", "be", "been", "am", "it's", "that's", "what's", "i", "i'm", "im", "you", "we", "they",
    "he", "she", "it", "me", "him", "them", "us", "not", "don't", "dont", "do", "does", "did", "have", "has", "had",
    "will", "would", "can", "could", "should", "must", "let's", "lets", "gonna", "wanna", "he'll", "i'll", "we'll",
    "you'll", "she'll", "they'll", "we're", "you're", "they're", "he's", "she's", "there's", "i've", "we've", "i'd",
    "can't", "won't", "didn't", "doesn't", "isn't", "wasn't", "aren't", "said", "says", "tell", "told", "going", "got",
    "get", "how", "why", "where", "who", "what", "because", "which", "there", "may", "might", "having", "being",
    "wouldn't", "couldn't", "shouldn't", "haven't", "hasn't", "i'll", "you've", "they've", "what're", "who's", "where's", "how's",
    // Verbs, most of them as they open a request or go with a pronoun.
    "want", "need", "give", "show", "find", "make", "made", "send", "sent", "take", "took", "put", "let", "keep", "know",
    "knew", "think", "thought", "come", "came", "coming", "go", "went", "bring", "brought", "buy", "bought", "say", "saw",
    "seen", "ask", "asked", "tried", "try", "wait", "open", "close", "play", "start", "stop", "turn", "add", "remove", "remind", "wake", "read",
    "write", "listen", "watch", "look", "meet", "met", "left", "feel", "hope", "wish", "looks", "seems", "wants", "needs", "makes",
    "gets", "goes", "comes", "loves", "likes", "loved", "liked", "live", "lives", "work", "works", "worked", "using", "getting",
    "doing", "making", "looking", "trying", "waiting", "talking",
    // As they are written in a chat.
    "doesnt", "didnt", "cant", "wont", "isnt", "arent", "wasnt", "werent", "havent", "hasnt", "couldnt", "wouldnt", "shouldnt",
    "ive", "youre", "theyre", "whats", "wheres", "heres", "theres", "whos", "hows", "thats", "idk", "dunno", "gotta", "gimme",
    "lemme", "imma", "tryna",
    "veux", "veut", "peux", "peut", "faut", "fais", "fait", "vais", "vas", "avez", "êtes", "était", "sais", "sait", "pourquoi", "comment",
    // Arabic in Latin letters.
    "ana", "enta", "inta", "enti", "nta", "nti", "howa", "heya", "rani", "raki", "wach", "wesh", "chkon", "chkoun", "kifach", "3lach", "3andi", "3ndi",
    "endi", "bghit", "msh", "mesh", "mch", "hada", "hadi", "shu", "shou", "ezay", "bdi", "kont",
    "je", "j'ai", "tu", "il", "elle", "nous", "vous", "suis", "est", "sont", "c'est", "ai", "avons", "va",
    "ich", "wir", "ist", "sind", "nicht", "es", "soy", "estoy", "está", "yo", "ben", "sen", "değil", "var", "yok",
];

/// [`LTR_CLAUSE`] for right-to-left languages, normalised by [`normalize_rtl`].
const RTL_CLAUSE: &[&str] = &[
    // Arabic
    "هو", "هي", "انا", "انت", "انتي", "انتم", "انتو", "نحن", "احنا", "حنا", "لا", "ما", "لم", "لن", "ليس", "كان", "كانت",
    "كنت", "كنا", "مش", "مو", "ماكو", "اكو", "عندي", "عندك", "عندنا", "ايش", "وش", "شو", "شنو", "واش", "وين", "فين", "كيف",
    "ليش", "ليه", "مين", "متي", "امتي", "كم", "اللي", "بدي", "بدنا", "بدك", "ابي", "ابغي", "عايز", "عايزين", "بغيت",
    "لازم", "رح", "راح", "هل", "لو", "اذا", "عشان", "علشان", "لان", "صار", "قال", "قالت", "قلت", "خلي", "خلينا", "في",
    "هذا", "هذه", "هاد", "هاي", "بس", "انه", "انو",
    "ماذا", "اين", "الذي", "التي", "يكون", "تكون", "بيكون", "يمكن", "ممكن", "يمكنك", "يمكنني", "تقدر", "اقدر", "بقدر", "كانو",
    "كانوا", "صارت", "صاير", "لسه", "لسا", "لدي", "لديك", "يوجد", "اعرف", "تعرف", "بعرف",
    // North African: I am, you are, there is, how, why, who, how much, not, I know, I have to, wanting.
    "راني", "راك", "راكي", "راه", "راهي", "راهو", "رانا", "راكم", "راهم", "كاين", "كاينه", "كاينين", "مكاش", "كيفاش", "علاش", "علاه", "وقتاش",
    "شكون", "شحال", "ماشي", "علابالي", "معلاباليش", "خاصني", "غادي", "حاب", "حابه", "حابين", "نتا", "نتي", "نتوما", "هوما", "عندو", "عندكم",
    "كيفاه", "لوكان", "مازال", "مزال", "مانيش", "لماذا", "يجب", "ليست", "لست", "اني", "انك", "انها", "انهم", "لانه", "لانها", "لانو",
    // Verbs, most of them as they open a request.
    "اريد", "احتاج", "محتاج", "محتاجه", "بحتاج", "حط", "حطي", "ضع", "قل", "قول", "قولي", "افتح", "افتحي", "سكر", "اغلق", "شغل",
    "شغلي", "طفي", "اطفي", "ارسل", "ارسلي", "ابعت", "ابعتلي", "ابعث", "اتصل", "اتصلي", "سوي", "اعمل", "شوف", "شوفي", "جيب", "جيبي",
    "هات", "خذ", "خد", "خذي", "اعطني", "اعطيني", "عطني", "وريني", "ورني", "ارني", "خبرني", "اخبرني", "احجز", "ابحث", "دور",
    "اضف", "احذف", "امسح", "ذكرني", "علمني", "اسمع", "اسمعني", "اشوف", "اروح", "تعال", "تعالي", "روح", "شفت", "شفنا", "رحت",
    "رحنا", "اشتريت", "نزل", "نزلت", "وصل", "وصلت", "طلع", "طلعت", "طلعوا", "جاي", "جايه", "جايين", "رايح", "رايحين", "حبيت",
    "احب", "بحب", "يحب", "جربت", "خلصت", "نسيت", "بعثت", "بعت", "شغال", "يشتغل", "تشتغل",
    // What someone is doing, has or is called, in the dialects.
    "شايف", "شايفه", "شايفين", "سامع", "سامعه", "عارف", "عارفه", "فاهم", "فاهمه", "قاعد", "قاعده", "ناوي", "ناويه", "مسوي",
    "مسويه", "عامل", "عامله", "فاتح", "فاتحه", "حاطط", "جايب", "جايبه", "متابع", "ماسك", "عنده", "عندها", "عندهم", "معاك",
    "معايا", "معي", "معك", "اسمه", "اسمها", "اسمي", "اسمك", "بتاع", "بتاعي", "بتاعت", "تبع", "قصدي", "اقصد",
    // Persian and Urdu
    "است", "هست", "نیست", "شد", "شده", "کردم", "کرد", "دارم", "داره", "که", "رو", "را", "چرا", "کجا",
    "کن", "کنید", "کنم", "کنی", "کنه", "بده", "بگو", "بزن", "بفرست", "برو", "بیا", "باز", "پیدا", "نشان", "بگیر", "بذار", "بگذار",
    "ببین", "می‌خوام", "میخوام", "خواهم", "دارد", "داری", "داریم", "بود", "بودم", "باشه", "باشد", "شود", "میشه", "میتونی", "چیست",
    "چیه", "کجاست", "چطور", "چطوره", "آیا", "چند", "رفتم", "اومد", "دیدم", "خریدم", "گرفتم", "میاد", "میرم", "هستم", "هستند",
    "ہے", "ہیں", "نہیں", "ہوں", "ہو", "تھا", "گیا", "کیا", "کہاں", "ہم", "تم", "آپ",
    "میں", "مجھے", "نے", "تھی", "تھے", "گی", "گا", "گے", "کر", "کرو", "کریں", "کرنا", "کرتا", "کرتے", "دو", "دیں", "دے", "دیا",
    "بتاؤ", "بتائیں", "دکھاؤ", "دکھائیں", "چلاؤ", "کھولو", "کھولیں", "بھیجو", "بھیجیں", "لگاؤ", "چاہتا", "چاہتی", "چاہیے", "رہا",
    "رہی", "رہے", "سکتا", "سکتے", "سکتی", "کیسے", "کیسا", "کتنا", "کتنے", "کب", "کون", "آیا", "آئے", "گئی", "گئے", "جاؤ", "آؤ",
    // Hebrew
    "הוא", "היא", "אני", "אתה", "את", "אנחנו", "אתם", "הם", "הן", "לא", "יש", "אין", "היה", "הייתה", "היו", "מה", "למה",
    "איך", "איפה", "מתי", "מי", "כבר", "צריך", "רוצה", "אמר", "אמרה", "כתב", "כתבה", "בוא", "זה", "כי", "אם", "של",
    "האם", "אפשר", "יכול", "יכולה", "תוכל", "תוכלי", "צריכה", "יהיה", "תהיה", "להיות", "אתן", "שיש", "כמה",
    "תן", "תני", "תגיד", "תגידי", "תראה", "תראי", "תשלח", "תשלחי", "שלח", "שלחי", "תפתח", "תפתחי", "פתח", "תסגור", "תפעיל",
    "תדליק", "תכבה", "תשים", "תשימי", "שים", "שימי", "תביא", "תביאי", "הבא", "קח", "קחי", "תבדוק", "תבדקי", "בדוק", "חפש",
    "חפשי", "מצא", "הוסף", "הסר", "מחק", "הצג", "הראה", "נגן", "תנגן", "התחל", "הזמן", "תזמין", "תזמיני", "תזכיר", "תזכירי",
    "תעשה", "תעשי", "תבוא", "תבואי", "בואי", "בואו", "הלך", "הלכתי", "ראיתי", "קניתי", "שלחתי", "הגיע", "הגעתי", "בא", "באה",
    "אוהב", "אוהבת", "עובד", "עובדת", "נראה", "ראית", "שמעת",
];

/// Verbs of saying and writing, which introduce what someone said, in whatever language they said
/// it ("قال لي we need to talk"). Right-to-left entries are normalised by [`normalize_rtl`] when
/// compared; left-to-right ones are lower case.
const SAYING: &[&str] = &[
    // Arabic
    "قال", "قالت", "قالوا", "قلت", "قلنا", "قالي", "قالتلي", "قالولي", "قلتله", "قلتلها", "قلتلهم", "يقول", "تقول", "بيقول",
    "بتقول", "بيقولوا", "بيقلي", "بتقلي", "احكي", "حكي", "حكالي", "حكتلي", "كتب", "كتبت", "كتبلي", "كتبتلي", "يكتب",
    "رد", "ردت", "رديت", "سال", "سالت", "سالني", "سالتني", "جاوب", "جاوبني", "ارسل", "ارسلت", "ارسلي", "بعت", "بعتلي",
    "بعتتلي", "صرخ", "همس",
    // Persian and Urdu
    "گفت", "گفتم", "گفتن", "میگه", "میگفت", "نوشت", "نوشتم", "پرسید", "کہا", "بولا", "بولی", "لکھا", "پوچھا",
    // Hebrew
    "אמר", "אמרה", "אמרתי", "אמרו", "אומר", "אומרת", "כתב", "כתבה", "כתבתי", "כתבו", "שאל", "שאלה", "שאלו", "ענה",
    "ענתה", "עניתי", "שלח", "שלחה", "צעק", "צעקה",
    // Left to right
    "said", "says", "say", "saying", "told", "tells", "wrote", "writes", "texted", "asked", "asks", "replied",
    "answered", "shouted", "yelled", "yelling", "whispered", "quoting", "dit", "disait", "écrit", "répondu", "dijo",
    "dice", "escribió", "sagt", "sagte", "schrieb",
];

/// The direction (1 right to left, -1 left to right) of a sentence that reports, without
/// quotation marks, what was said in a language of the other direction, and which words those are:
/// words of its own direction with a verb of [`SAYING`] among the last three ("قال لي"), then at
/// least two of the other; or a sentence of the other joined on with "that". 0 when there is none.
pub(crate) fn reporting(words: &[(&str, bool)]) -> (f32, Range<usize>) {
    let mut runs = words.chunk_by(|a, b| a.1 == b.1).peekable();
    let mut said = 0;
    while let Some(run) = runs.next() {
        said += run.len();
        let what = said..said + runs.peek().map_or(0, |next| next.len());
        let speech = runs.peek().is_some_and(|next| next.len() >= 2);
        if speech && run.iter().rev().take(3).any(|(w, _)| is_saying(w)) {
            return (if run[0].1 { 1.0 } else { -1.0 }, what);
        }
        // "المشكلة انه my boss is away": the clause belongs to the word that joins it on.
        const JOINING: &[&str] = &[
            "انه", "انو", "ان", "انها", "انك", "بانه", "لانه", "لان", "لانو", "عشان", "علشان", "כי", "ש", "שה", "که", "چون",
            "کہ", "کیونکہ", "that", "because", "cuz", "since",
        ];
        static JOIN: OnceLock<HashSet<String>> = OnceLock::new();
        let joins = JOIN.get_or_init(|| JOINING.iter().map(|w| normalize_rtl(w)).collect());
        let clause = run.len() >= 2 && runs.peek().is_some_and(|next| next.len() >= 3);
        if clause && run.last().is_some_and(|(w, _)| joins.contains(&normalize_rtl(&w.to_lowercase()))) {
            return (if run[0].1 { 1.0 } else { -1.0 }, what);
        }
    }
    (0.0, 0..0)
}

/// True for a verb of [`SAYING`].
pub(crate) fn is_saying(word: &str) -> bool {
    static NORMALISED: OnceLock<HashSet<String>> = OnceLock::new();
    let n = normalize_rtl(&word.to_lowercase());
    NORMALISED.get_or_init(|| SAYING.iter().map(|w| normalize_rtl(w)).collect()).contains(&n)
        || crate::bidi_verbs::is_arabic_saying(&n)
}

fn is_rtl_clause(word: &str) -> bool {
    static NORMALISED: OnceLock<HashSet<String>> = OnceLock::new();
    let n = normalize_rtl(word);
    NORMALISED.get_or_init(|| RTL_CLAUSE.iter().map(|f| normalize_rtl(f)).collect()).contains(&n) || crate::bidi_verbs::is_verb(&n)
}

fn is_ltr_clause(word: &str) -> bool {
    let lower = word.to_lowercase().replace('’', "'");
    static WORDS: OnceLock<HashSet<&str>> = OnceLock::new();
    WORDS.get_or_init(|| LTR_CLAUSE.iter().copied().collect()).contains(lower.as_str()) || is_short_form(&lower)
}

/// "here's", "u're", "ain't", "n'est", "j'aime": a pronoun or a verb is in it, whatever the rest is.
/// `word` is lower case. "John's" and "l'amour" are not.
fn is_short_form(word: &str) -> bool {
    let Some((before, after)) = word.split_once('\'') else { return false };
    match after {
        "re" | "ll" | "ve" | "d" | "m" => !before.is_empty(),
        "t" => before.len() > 1 && before.ends_with('n'),
        "s" => matches!(before, "it" | "he" | "she" | "that" | "this" | "what" | "who" | "where" | "when" | "why" | "how" | "here" | "there" | "let" | "everything" | "everyone" | "nothing" | "something" | "someone"),
        "" => false,
        _ => matches!(before, "j" | "n" | "c" | "m" | "t" | "qu"),
    }
}

pub(crate) fn is_rtl_function(word: &str) -> bool {
    static NORMALISED: OnceLock<HashSet<String>> = OnceLock::new();
    let n = normalize_rtl(word);
    NORMALISED.get_or_init(|| RTL_FUNCTION.iter().map(|f| normalize_rtl(f)).collect()).contains(&n)
}

pub(crate) fn is_ltr_function(word: &str) -> bool {
    let lower = word.to_lowercase().replace('’', "'");
    static WORDS: OnceLock<HashSet<&str>> = OnceLock::new();
    WORDS.get_or_init(|| LTR_FUNCTION.iter().copied().collect()).contains(lower.as_str())
}

/// The evidence the model weighs. Every feature is in [-1, 1], positive for right to left.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Features {
    /// (RTL words - LTR words) / all words. Technical tokens and numbers are not words.
    pub word_balance: f32,
    /// (RTL function words - LTR function words) / all function words.
    pub function_balance: f32,
    /// Difference in function words, clamped to ±3 and scaled to ±1.
    pub function_margin: f32,
    /// Direction of the first word, an opener that is set aside too: a person may want what
    /// opens in English left to right, and teach it.
    pub first: f32,
    /// Direction of the last word.
    pub last: f32,
    /// Arabic or Hebrew punctuation present (1) or not (0).
    pub rtl_punct: f32,
    /// A Hebrew prefix before a Latin word or number, or Arabic "الـ" before a Latin word.
    pub rtl_prefix: f32,
    /// Arabic-Indic digits present.
    pub rtl_digits: f32,
    /// Share of the LTR words that look embedded (capitalised names, acronyms, brands).
    pub ltr_embedded: f32,
    /// Conversation prior, from recent messages.
    pub prior: f32,
    /// Share of the RTL words that belong to a set phrase (a greeting, blessing, vocative:
    /// [`OPENING_FORMULAS`]), which people drop into any language.
    pub rtl_set_phrases: f32,
    /// ln((RTL words + 1) / (LTR words + 1)), clamped to ±2 and scaled to ±1.
    pub log_ratio: f32,
    /// (longest run of RTL words - longest run of LTR words) / the longer of the two.
    pub run_balance: f32,
    /// Direction balance of the surrounding sentence when it contains quoted words, or its
    /// direction when it reports speech without quotation marks ([`reporting`]).
    pub quote_frame: f32,
    /// Words of the first run after any set phrase, up to three (of 3), when it is right to
    /// left; a sentence that starts in Arabic or Hebrew is nearly always written in it.
    pub rtl_opening: f32,
    /// The same when that run is left to right; much weaker evidence, because English openings
    /// ("by the way", "good luck") are common in Arabic and Hebrew messages.
    pub ltr_opening: f32,
    /// (RTL clause words - LTR clause words) / all clause words ([`LTR_CLAUSE`]).
    pub clause_balance: f32,
    /// ln((RTL words + 1) / (LTR words + 1)), clamped to ±2 and scaled to ±1, with every run of
    /// LTR words that has no clause word counted as one: a foreign noun phrase, a list of names
    /// or an exclamation is one thing in the sentence, however many words it has.
    pub phrase_ratio: f32,
    /// Where one language gives way to the other, the direction of the word in front of it when
    /// that is a grammatical word, balanced over the message ("my صندوق", "في san francisco"):
    /// what is brought in from another language is a thing with a name, and the preposition,
    /// article or verb it hangs on belongs to the sentence.
    pub governed: f32,
    /// 1 when no word tells whose sentence it is (no clause word, [`Features::governed`] 0) and
    /// the first word after any set phrase is right to left: "افتح angry birds" opens with its verb.
    pub rtl_first_of_quiet: f32,
    /// The same for a left-to-right first word ("play فيروز").
    pub ltr_first_of_quiet: f32,
    /// The conversation prior again, for a message no word of which tells whose sentence it is
    /// (0 for others): there the conversation counts for more.
    pub quiet_prior: f32,
    /// 1 when the first word after any set phrase is a left-to-right verb that gives an order and
    /// no right-to-left word makes a clause: "delete الصورة", "call ابو محمد".
    pub ltr_order: f32,
    /// What the reader makes of the words ([`crate::bidi_reader`]): its score, ±[`READER_SURE`]
    /// at most, scaled to ±1.
    pub reader: f32,
}

/// A score of the reader beyond which it cannot be surer.
pub const READER_SURE: f32 = 8.0;

/// How many features the model weighs.
pub const FEATURES: usize = 24;

impl Features {
    pub fn as_array(&self) -> [f32; FEATURES] {
        [
            self.word_balance,
            self.function_balance,
            self.function_margin,
            self.first,
            self.last,
            self.rtl_punct,
            self.rtl_prefix,
            self.rtl_digits,
            self.ltr_embedded,
            self.prior,
            self.rtl_set_phrases,
            self.log_ratio,
            self.run_balance,
            self.quote_frame,
            self.rtl_opening,
            self.ltr_opening,
            self.clause_balance,
            self.phrase_ratio,
            self.governed,
            self.rtl_first_of_quiet,
            self.ltr_first_of_quiet,
            self.quiet_prior,
            self.ltr_order,
            self.reader,
        ]
    }
}

/// Word counts and features of a paragraph.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Evidence {
    pub rtl_words: usize,
    pub ltr_words: usize,
    pub features: Features,
    /// The same for a text still being written: a word that ends with the text may be the
    /// beginning of another one ("he" of "hello"), so it is not taken for a grammatical word.
    pub so_far: Features,
}

/// Collects the evidence for `text` (one paragraph) with the given conversation prior.
pub fn evidence(text: &str, tokens: &[Token], prior: f32) -> Evidence {
    let words: Vec<(&str, bool)> = tokens
        .iter()
        .filter_map(|t| match t.kind {
            TokenKind::RtlWord => Some((&text[t.range.clone()], true)),
            TokenKind::LtrWord => Some((&text[t.range.clone()], false)),
            _ => None,
        })
        .collect();
    let rtl_words = words.iter().filter(|w| w.1).count();
    let ltr_words = words.len() - rtl_words;
    let aside = bracketed_words(text, tokens);
    let quoted = quoted_words(text, tokens);
    let read = if rtl_words == 0 || ltr_words == 0 { [0.0; 2] } else { read_text(text, tokens) };
    // The counts beside the reader grow with a passage that is quoted or asked about, however short
    // the question is. So in a long message the reader has up to twice the say (from 12 to 24 words).
    // Not while it is being written: the line would turn over more often.
    let say = 1.0 + ((words.len() as f32 - 12.0) / 12.0).clamp(0.0, 1.0);
    let [reader, reader_so_far] = [read[0] * say, read[1]].map(|score| (score / READER_SURE).clamp(-1.0, 1.0));
    let features = weigh(text, tokens, &words, &[], &quoted, prior, words.len(), false);
    // The word being written may be the beginning of another one.
    let last = words.last().filter(|_| text.ends_with(|c: char| c.is_alphanumeric() || is_combining_mark(c)));
    let known = words.len() - usize::from(last.is_some());
    // Nor may the phrase it stands in be finished.
    let unfinished = words.len() - known;
    let growing = loose_words(&words, Some(unfinished)).last() != loose_words(&words, None).last();
    let so_far = if unfinished == 0 && aside.is_empty() && !growing {
        features
    } else {
        weigh(text, tokens, &words, &aside, &quoted, prior, known, true)
    };
    let features = Features { reader, ..features };
    let so_far = Features { reader: reader_so_far, ..so_far };
    Evidence { rtl_words, ltr_words, features, so_far }
}

#[doc(hidden)]
pub fn reader_words(text: &str, writing: bool) -> Vec<crate::bidi_reader::Word> {
    crate::bidi_reader::describe(text, &tokenize(text), writing)
}

/// The features of `words`, the first `known` of which are taken for what they are; more may come
/// while the text is being written (`writing`).
#[allow(clippy::too_many_arguments)]
fn weigh(
    text: &str,
    tokens: &[Token],
    words: &[(&str, bool)],
    aside: &[bool],
    quoted: &[bool],
    prior: f32,
    known: usize,
    writing: bool,
) -> Features {
    // The words of a quotation say nothing about the language of the sentence around it, nor do
    // those in brackets.
    let is = |of: &[bool], i: usize| of.get(i).copied().unwrap_or(false);
    let counts = Vec::from_iter((0..words.len()).filter(|&i| !is(aside, i) && !is(quoted, i)));
    let unknown = counts.iter().filter(|&&i| i >= known).count();
    let mut words = Vec::from_iter(counts.iter().map(|&i| words[i]));
    // Nor do the openers people drop into any language ("على فكرة your package arrived", "you know
    // what خلينا نلغيها"), when a sentence is left without them.
    let opens = words.first().map(|w| w.1);
    let set = set_phrase_words(&words);
    let said = set.iter().filter(|set| !**set).count();
    if said >= 2 && said < words.len() {
        let mut opener = set.iter();
        words.retain(|_| !opener.next().copied().unwrap_or(false));
    }
    // Nor do times, dates and amounts ("العرس on the 25th of May"), when anything else is left.
    let mut loose = loose_words(&words, writing.then_some(unknown));
    // A right-to-left one is all there is of a sentence when what is left is a foreign thing and
    // no sentence of its own: "meeting بكرا", "lunch اليوم؟", beside "pick me up الساعة ٨".
    let left = Vec::from_iter(words.iter().zip(&loose).filter(|(_, loose)| !**loose).map(|(w, _)| *w));
    if !left.iter().any(|&(w, rtl)| rtl || grammar_of(w, false).clause) && !gives_order(&left) {
        loose.iter_mut().zip(&words).for_each(|(loose, w)| *loose &= !w.1);
    }
    if loose.contains(&false) {
        let mut loose = loose.iter();
        words.retain(|_| !loose.next().copied().unwrap_or(false));
    }
    let rtl_words = words.iter().filter(|w| w.1).count();
    let ltr_words = words.len() - rtl_words;
    let known = words.len().saturating_sub(unknown);
    // Function words are grammar only where their language has more than one word: a lone
    // foreign word ("e" typed into an Arabic sentence, Italian "and" by spelling) is an
    // embedded word, not the matrix language.
    // Nor are those of a set phrase ("إن شاء الله", "يا جماعة"): it comes whole into any language.
    let set = set_phrase_words(&words);
    let rtl_set = words.iter().zip(&set).filter(|((_, r), set)| *r && **set).count();
    let (mut longest_rtl, mut longest_ltr) = (0usize, 0usize);
    for run in words.chunk_by(|a, b| a.1 == b.1) {
        let longest = if run[0].1 { &mut longest_rtl } else { &mut longest_ltr };
        *longest = run.len().max(*longest);
    }
    let total_words = (rtl_words + ltr_words).max(1) as f32;
    let dir = |rtl: bool| if rtl { 1.0 } else { -1.0 };

    let rtl_prefix = tokens.windows(3).any(|w| {
        let (a, b, c) = (&w[0], &w[1], &w[2]);
        let a_text = &text[a.range.clone()];
        let hebrew_prefix = a.kind == TokenKind::RtlWord
            && a_text.chars().count() == 1
            && a_text.chars().next().is_some_and(|ch| HEBREW_PREFIXES.contains(&ch));
        let arabic_article = a.kind == TokenKind::RtlWord
            && matches!(normalize_rtl(a_text).as_str(), "ال" | "بال" | "لل" | "وال");
        let joiner = b.kind == TokenKind::Punct && matches!(&text[b.range.clone()], "-" | "־" | "ـ");
        (hebrew_prefix || arabic_article)
            && joiner
            && matches!(c.kind, TokenKind::LtrWord | TokenKind::Number | TokenKind::Technical)
    }) || text.contains("الـ");

    let titles = title_words(&words);
    let ltr_embedded = if ltr_words == 0 {
        0.0
    } else {
        let embedded = words
            .iter()
            .zip(&titles)
            .filter(|((w, r), title)| {
                **title || !*r && {
                    let mut cs = w.chars();
                    let first_upper = cs.next().is_some_and(|c| c.is_uppercase());
                    first_upper && !grammar_of(w, false).function
                }
            })
            .count();
        embedded as f32 / ltr_words as f32
    };

    // The first run of words of one direction, after any set phrases.
    let first = set.iter().position(|set| !set).unwrap_or(words.len());
    let opening_rtl = words.get(first).is_some_and(|w| w.1);
    let opening = words[first..].iter().zip(&set[first..]).take_while(|((_, r), set)| *r == opening_rtl && !**set).count();
    let opening = opening.min(3) as f32 / 3.0;

    let (reports, reported) = if quoted.is_empty() { reporting(&words) } else { (0.0, 0..0) };
    let features = Features {
        word_balance: (rtl_words as f32 - ltr_words as f32) / total_words,
        first: opens.map_or(0.0, dir),
        last: words.last().map_or(0.0, |w| dir(w.1)),
        rtl_punct: f32::from(u8::from(text.chars().any(|c| RTL_PUNCT.contains(&c)))),
        rtl_prefix: f32::from(u8::from(rtl_prefix)),
        rtl_digits: f32::from(u8::from(text.chars().any(is_rtl_digit))),
        ltr_embedded,
        prior: prior.clamp(-1.0, 1.0),
        rtl_set_phrases: rtl_set as f32 / rtl_words.max(1) as f32,
        log_ratio: ((rtl_words as f32 + 1.0) / (ltr_words as f32 + 1.0)).ln().clamp(-2.0, 2.0) / 2.0,
        run_balance: (longest_rtl as f32 - longest_ltr as f32) / longest_rtl.max(longest_ltr).max(1) as f32,
        quote_frame: if quoted.is_empty() { reports } else { (rtl_words as f32 - ltr_words as f32) / total_words },
        rtl_opening: if opening_rtl { opening } else { 0.0 },
        ltr_opening: if opening_rtl { 0.0 } else { opening },
        ..Features::default()
    };
    // The evidence of grammatical words, taking the first `known` words for what they are.
    let known_as = Vec::from_iter(words.iter().enumerate().map(|(i, &(w, rtl))| {
        let g = grammar_of(w, rtl);
        // What is reported has a grammar of its own.
        // "there" begins a sentence before other words ("there is", "there are"); at the end it is a place.
        let place = !rtl && w.eq_ignore_ascii_case("there") && words.get(i + 1).is_none_or(|next| next.1);
        if titles[i] || reported.contains(&i) || another_word(&words, i) || place {
            Grammar { clause: false, function: false, ..g }
        } else {
            g
        }
    }));
    let mut clause = Vec::from_iter(words.iter().zip(&set).zip(&known_as).map(|(((_, rtl), set), g)| g.clause && !(*rtl && *set)));
    // An order at the beginning is the verb of its sentence, unless there is another.
    let speaks_rtl = words.iter().zip(&clause).take(known).any(|(w, is)| w.1 && *is);
    let order = !speaks_rtl && gives_order(&words[first..known.max(first).min(words.len())]);
    if order {
        clause[first] = true;
    }
    let function = Vec::from_iter(words.iter().zip(&set).zip(&known_as).map(|(((_, rtl), set), g)| {
        g.function && if *rtl { rtl_words >= 2 && !set } else { ltr_words >= 2 }
    }));
    {
        let count = |which: &[bool], rtl: bool| {
            words.iter().zip(which).take(known).filter(|((_, r), is)| *r == rtl && **is).count() as f32
        };
        let (rtl_function, ltr_function) = (count(&function, true), count(&function, false));
        let (rtl_clause, ltr_clause) = (count(&clause, true), count(&clause, false));
        let (mut ltr_things, mut start) = (0, 0);
        for run in words.chunk_by(|a, b| a.1 == b.1) {
            let end = start + run.len();
            if !run[0].1 {
                let speaks = clause.iter().enumerate().take(end.min(known)).skip(start).any(|(_, is)| *is);
                ltr_things += if speaks { run.len() } else { 1 };
            }
            start = end;
        }
        // Words in front of a change of language, as far as they are known.
        let governs = |rtl: bool| {
            let grammar = |i: usize| function[i] || clause[i] || (!set[i] && !rtl && known_as[i].function);
            (1..words.len()).filter(|&i| words[i].1 != rtl && words[i - 1].1 == rtl && i <= known && grammar(i - 1)).count() as f32
        };
        let (rtl_governs, ltr_governs) = (governs(true), governs(false));
        let governed = (rtl_governs - ltr_governs) / (rtl_governs + ltr_governs).max(1.0);
        let silent = rtl_clause + ltr_clause == 0.0 && governed == 0.0;
        let quiet = silent && first < known.min(words.len());
        Features {
            governed,
            rtl_first_of_quiet: f32::from(u8::from(quiet && opening_rtl)),
            ltr_first_of_quiet: f32::from(u8::from(quiet && !opening_rtl)),
            quiet_prior: if silent { features.prior } else { 0.0 },
            ltr_order: f32::from(u8::from(order)),
            function_balance: (rtl_function - ltr_function) / (rtl_function + ltr_function).max(1.0),
            function_margin: (rtl_function - ltr_function).clamp(-3.0, 3.0) / 3.0,
            clause_balance: (rtl_clause - ltr_clause) / (rtl_clause + ltr_clause).max(1.0),
            phrase_ratio: ((rtl_words as f32 + 1.0) / (ltr_things as f32 + 1.0)).ln().clamp(-2.0, 2.0) / 2.0,
            ..features
        }
    }
}

/// Which words (in order) stand in brackets, when a sentence stands around them; empty when there
/// are none: "Eitan (Hebrew: איתן הבר) is here", "شفته (the new one) امبارح". An open bracket
/// needs two words before it, and one after a colon or the like is a face ":(".
pub(crate) fn bracketed_words(text: &str, tokens: &[Token]) -> Vec<bool> {
    if !text.contains(['(', '[']) {
        return Vec::new();
    }
    let mut open = Vec::new();
    let mut inside = Vec::new();
    for t in tokens {
        match t.kind {
            TokenKind::Punct => {
                for (i, c) in text[t.range.clone()].char_indices() {
                    match c {
                        '(' | '[' if !text[..t.range.start + i].ends_with([':', ';', '=', '-', '\'']) => open.push(c),
                        ')' if open.last() == Some(&'(') => drop(open.pop()),
                        ']' if open.last() == Some(&'[') => drop(open.pop()),
                        _ => {}
                    }
                }
            }
            TokenKind::RtlWord | TokenKind::LtrWord => inside.push(!open.is_empty()),
            _ => {}
        }
    }
    let outer = inside.iter().filter(|inside| !**inside).count();
    if outer == inside.len() || outer == 0 || (!open.is_empty() && outer < 2) { Vec::new() } else { inside }
}

/// Which words (in order) stand inside a quotation, when a sentence stands around it; empty when
/// there is none. What someone else said is one thing in the sentence that reports it, in
/// whatever language it was said.
///
/// Quotation delimiters in punctuation tokens count; apostrophes, Hebrew
/// abbreviations and quotes inside technical tokens do not. A half-written quote
/// needs two preceding words before it is evidence about the outer sentence.
pub(crate) fn quoted_words(text: &str, tokens: &[Token]) -> Vec<bool> {
    if !text.contains(['"', '«', '“', '‹']) {
        return Vec::new();
    }
    let mut closing = Vec::new();
    let mut quoted = Vec::new();
    for t in tokens {
        match t.kind {
            TokenKind::Punct => {
                for (i, c) in text[t.range.clone()].char_indices() {
                    if closing.last() == Some(&c) {
                        closing.pop();
                    } else if c == '"' && text[..t.range.start + i].ends_with(char::is_alphanumeric) {
                        // Inch marks and abbreviated words do not open a quotation.
                        continue;
                    } else if let Some(end) = match c {
                        '"' => Some('"'),
                        '«' => Some('»'),
                        '“' => Some('”'),
                        '‹' => Some('›'),
                        _ => None,
                    } {
                        closing.push(end);
                    }
                }
            }
            TokenKind::RtlWord | TokenKind::LtrWord => quoted.push(!closing.is_empty()),
            _ => {}
        }
    }
    let outer = quoted.iter().filter(|q| !**q).count();
    if outer == quoted.len() || outer == 0 || (!closing.is_empty() && outer < 2) {
        return Vec::new();
    }
    quoted
}

/// Logistic model over [`Features`]: `p(rtl) = sigmoid(bias + weights · features)`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Model {
    pub bias: f32,
    pub weights: [f32; FEATURES],
}

impl Model {
    pub fn probability_rtl(&self, f: &Features) -> f32 {
        let x = f.as_array();
        let z = self.bias + self.weights.iter().zip(x).map(|(w, v)| w * v).sum::<f32>();
        1.0 / (1.0 + (-z).exp())
    }
}

/// Trained weights: `cargo test -p hushpeer-core --release --lib train_intent_model -- --ignored
/// --nocapture` prints them, with their accuracy (`intent_corpus.rs`, `intent_training.rs`).
///
/// Order: word balance, function balance, function margin, first word, last word, RTL
/// punctuation, RTL prefix, Arabic-Indic digits, embedded-looking LTR words, prior, RTL set
/// phrases, log word ratio, run balance, quotation frame, RTL opening, LTR opening, clause
/// words, log phrase ratio, governed switches, RTL and LTR first word of a quiet message, prior of a quiet message.
pub const MODEL: Model = Model {
    bias: 0.293,
    weights: [
        0.269, 0.147, -0.000, 0.271, 0.518, -0.091, 0.050, -0.083, -0.127, 0.450, -0.009, 0.186, 0.238, 0.231,
        -0.181, -0.477, 0.560, -0.254, 0.475, 0.476, 0.141, -0.003, -0.189, 4.320,
    ],
};

/// The same features weighed for a message that is still being written: learnt from the beginnings
/// of messages (cut at and inside every word), each labelled with the direction of the whole. The
/// conversation counts as in [`MODEL`]. Printed by the same trainer.
pub const WRITING: Model = Model {
    bias: 0.998,
    weights: [
        -0.866, 0.446, 0.159, 0.215, 1.697, 0.272, 0.849, -0.162, -0.265, 0.450, -0.997, 1.954, 0.093, 1.335,
        0.413, -2.926, 2.034, -0.887, 1.428, 1.392, 0.852, -0.003, -0.904, 7.200,
    ],
};

/// Where a paragraph's direction came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DirectionSource {
    /// Letters of only one direction.
    Uniform,
    /// Letters of both directions: the matrix-language model decided.
    Model,
    /// No letters at all: the conversation prior (or left to right) decided.
    Prior,
    /// The paragraph starts with an explicit direction mark (RLM, ALM or LRM), as the composer
    /// adds when it kept a direction the text alone would not give.
    Explicit,
}

/// A paragraph's resolved direction.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParagraphIntent {
    pub rtl: bool,
    /// Probability that the paragraph is right to left.
    pub p_rtl: f32,
    /// Probability that it will be, if it is still being written ([`WRITING`]).
    pub p_rtl_so_far: f32,
    pub source: DirectionSource,
}

impl ParagraphIntent {
    fn certain(rtl: bool, source: DirectionSource) -> Self {
        let p = if rtl { 1.0 } else { 0.0 };
        Self { rtl, p_rtl: p, p_rtl_so_far: p, source }
    }
}

/// Resolves the direction of one paragraph (no newlines) with the given conversation prior
/// (-1 left to right ... +1 right to left).
pub fn paragraph_intent(text: &str, prior: f32) -> ParagraphIntent {
    paragraph_intent_with(&MODEL, text, prior)
}

/// [`paragraph_intent`] with the given model. What a personal model learnt on top of [`MODEL`]
/// applies to messages being written too.
pub fn paragraph_intent_with(model: &Model, text: &str, prior: f32) -> ParagraphIntent {
    let writing = Model {
        bias: WRITING.bias + model.bias - MODEL.bias,
        weights: std::array::from_fn(|i| WRITING.weights[i] + model.weights[i] - MODEL.weights[i]),
    };
    paragraph_intent_by(model, &writing, text, prior)
}

pub(crate) fn paragraph_intent_by(model: &Model, writing: &Model, text: &str, prior: f32) -> ParagraphIntent {
    if let Some(rtl) = explicit_direction(text) {
        return ParagraphIntent::certain(rtl, DirectionSource::Explicit);
    }
    let tokens = word_tokens(text);
    let ev = evidence(text, &tokens, prior);
    match (ev.rtl_words, ev.ltr_words) {
        (0, 0) => {
            // A link, address or mention is an embedded object even when it is
            // the entire message. Align it with the chat when context exists.
            let rtl = if prior != 0.0 { prior > 0.0 } else { text.chars().find_map(strong_direction).unwrap_or(false) };
            ParagraphIntent::certain(rtl, DirectionSource::Prior)
        }
        (_, 0) => ParagraphIntent::certain(true, DirectionSource::Uniform),
        (0, _) => ParagraphIntent::certain(false, DirectionSource::Uniform),
        _ => {
            let p = model.probability_rtl(&ev.features);
            let p_rtl_so_far = writing.probability_rtl(&ev.so_far);
            let p_rtl_so_far = if only_greetings_yet(text, &tokens) { 0.5 } else { p_rtl_so_far };
            ParagraphIntent { rtl: p >= 0.5, p_rtl: p, p_rtl_so_far, source: DirectionSource::Model }
        }
    }
}

/// True while a text that is being written says nothing of its direction yet, so that the line stays
/// as it began:
///
/// - after a left-to-right beginning, while all that is written from right to left is set phrases,
///   or may become one: "Good night حبيبتي" goes on "... sleep well" as often as "... نامي منيح";
/// - after a right-to-left greeting, while there is one left-to-right word that is no word of
///   grammar, or may still become one: "مرحبا meeting" goes on "... بكرا" or "... is tomorrow".
fn only_greetings_yet(text: &str, tokens: &[Token]) -> bool {
    let words = Vec::from_iter(tokens.iter().filter_map(|t| match t.kind {
        TokenKind::RtlWord => Some((&text[t.range.clone()], true)),
        TokenKind::LtrWord => Some((&text[t.range.clone()], false)),
        _ => None,
    }));
    let Some(&(_, begins_rtl)) = words.first() else { return false };
    let set = set_phrase_words(&words);
    let growing = text.ends_with(|c: char| c.is_alphanumeric() || is_combining_mark(c));
    if begins_rtl {
        let mut left = words.iter().zip(&set).filter(|(_, set)| !**set).map(|(w, _)| *w);
        let (true, Some((word, false)), None) = (set[0], left.next(), left.next()) else { return false };
        let grammar = grammar_of(word, false);
        return growing || !(grammar.clause || grammar.function);
    }
    // The words at the end that are no set phrase as they stand.
    let from = set.iter().zip(&words).rposition(|(set, w)| *set || !w.1).map_or(0, |i| i + 1);
    let mut end = words[from..].iter().map(|w| normalize_rtl(w.0)).collect::<Vec<_>>().join(" ");
    if !growing {
        end.push(' ');
    }
    (from == words.len() || begins_opening_formula(&end))
        && words[..from].iter().zip(&set).all(|(w, set)| !w.1 || *set)
}

/// True when a set phrase of [`OPENING_FORMULAS`] begins with `letters` ([`normalize_rtl`]ised).
fn begins_opening_formula(letters: &str) -> bool {
    static FORMULAS: OnceLock<Vec<String>> = OnceLock::new();
    let formulas = FORMULAS.get_or_init(|| {
        let mut all = Vec::from_iter(OPENING_FORMULAS.iter().map(|f| normalize_rtl(f)));
        all.sort_unstable();
        all
    });
    let at = formulas.partition_point(|f| f.as_str() < letters);
    formulas.get(at).is_some_and(|f| f.starts_with(letters))
}

/// How sure the two readings must be of the other direction before a line being written turns
/// around: that of the finished message ([`MODEL`]), which the trainer makes less sure of
/// itself (`SURE`), and that of the unfinished one ([`WRITING`]).
const TURN_CONFIDENCE: (f32, f32) = (0.7, 0.6);

/// How sure both must be for the first letters of a word to turn a line by themselves.
const SURE_IN_A_WORD: f32 = 0.8;

/// From how many letters on a word that is being written counts as one: "he" may become "hello".
const LETTERS_OF_A_WORD: usize = 3;

/// The direction to show a paragraph in while it is being written, given the direction it was
/// shown in before this change (`shown`; `None` for a new paragraph). `intent` is what `read`
/// makes of `text`.
///
/// [`paragraph_intent`] reads what is written as if it were finished. Halfway through a sentence
/// that is a guess which the next word may take back, and a line that turns around and back
/// while it is typed is worse than one that turns a word late. So a mixed paragraph keeps its
/// direction until the model is clearly sure of the other one ([`TURN_CONFIDENCE`]), both if this
/// is all of it and if more is coming ([`WRITING`]). The first letters of a word say least and
/// change most: they turn a line only if the words before them leaned that way already, or if
/// both readings are very sure.
pub fn settled_direction(
    shown: Option<bool>,
    text: &str,
    intent: &ParagraphIntent,
    read: impl Fn(&str) -> ParagraphIntent,
) -> bool {
    let (Some(shown), DirectionSource::Model) = (shown, intent.source) else { return intent.rtl };
    // How sure both readings are of the other direction.
    let other = |intent: &ParagraphIntent| {
        let of = |p_rtl: f32| if shown { 1.0 - p_rtl } else { p_rtl };
        (of(intent.p_rtl), of(intent.p_rtl_so_far))
    };
    let ((finished, so_far), turn) = (other(intent), TURN_CONFIDENCE);
    if finished < turn.0 || so_far < turn.1 {
        return shown;
    }
    let (before, begun) = without_begun_word(text);
    let begun = begun && finished.min(so_far) < SURE_IN_A_WORD;
    let leaned = || {
        let intent = read(before);
        let (finished, so_far) = other(&intent);
        intent.source == DirectionSource::Model && finished.min(so_far) > 0.5
    };
    if !begun || leaned() { !shown } else { shown }
}

/// `text` without the word it ends in, and whether that word has too few letters to be one yet
/// ([`LETTERS_OF_A_WORD`]).
fn without_begun_word(text: &str) -> (&str, bool) {
    let before = text.trim_end_matches(|c: char| c.is_alphanumeric() || is_combining_mark(c));
    let letters = text[before.len()..].chars().filter(|&c| c.is_alphanumeric() && !is_combining_mark(c)).count();
    (before, (1..LETTERS_OF_A_WORD).contains(&letters))
}

/// The lines of both directions the person sent in a conversation. Those that can be read either way,
/// and those they turned by hand, were sent with a direction mark, and are shown so when they are written
/// again. (The model learns a habit from many lessons, not a line from one; [`crate::bidi_learn`].)
/// Made from the conversation's own messages and kept in memory only.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SentLines {
    /// Newest first, as [`SentLines::plain`] gives them, with the direction of their mark. One without
    /// a mark is read the same in every chat; it is kept because it may have been turned back.
    lines: Vec<(String, Option<bool>)>,
}

impl SentLines {
    /// So many are kept.
    const MOST: usize = 64;

    /// Remembers the lines of a message the person sent. The newest message comes first.
    pub fn remember(&mut self, message: &str) {
        for line in message.split('\n') {
            if self.lines.len() < Self::MOST && has_both_directions(line) {
                self.lines.push((Self::plain(line), explicit_direction(line)));
            }
        }
    }

    /// The direction the newest line that is, or begins with, what is written was marked with; `None` until
    /// that has letters of both directions, more than the first one or two of a word.
    pub fn direction(&self, written: &str) -> Option<bool> {
        if self.lines.is_empty() || !has_both_directions(written) {
            return None;
        }
        let (before, begun) = without_begun_word(written);
        let begun = begun && !has_both_directions(before);
        let written = Self::plain(written);
        let known = |line: &str| if begun { line == written } else { line.starts_with(&written) };
        self.lines.iter().find(|(line, _)| known(line)).and_then(|(_, rtl)| *rtl)
    }

    /// `line` as it is compared: without marks and isolates, in lower case, one space between words.
    fn plain(line: &str) -> String {
        let mut plain = String::with_capacity(line.len());
        for c in line.chars().filter(|&c| !is_direction_control(c)).flat_map(char::to_lowercase) {
            if !c.is_whitespace() {
                plain.push(c);
            } else if !plain.is_empty() && !plain.ends_with(' ') {
                plain.push(' ');
            }
        }
        plain
    }
}

/// The invisible characters that only direct text: marks, embeddings, overrides and isolates.
fn is_direction_control(c: char) -> bool {
    matches!(c, '\u{061c}' | '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
}

/// True when `text` has letters of both directions.
fn has_both_directions(text: &str) -> bool {
    let has = |rtl: bool| text.chars().any(|c| c.is_alphanumeric() && strong_direction(c) == Some(rtl));
    !text.is_ascii() && has(true) && has(false)
}

/// Greetings, vocatives, blessings and thanks: set phrases that open a paragraph in any language
/// ("يا جماعة the food is ready", "מזל טוב on your wedding", "Good morning يا جماعة، كيف الحال؟")
/// and say nothing about the language the rest is written in. Right-to-left entries are
/// normalised by [`normalize_rtl`] when compared; left-to-right ones are lower case.
const OPENING_FORMULAS: &[&str] = &[
    // Arabic
    "ان شاء الله", "انشالله", "انشاءالله", "ان شاءالله", "الحمد لله", "الحمدلله", "ما شاء الله",
    "ماشاء الله", "ماشالله", "السلام عليكم", "سلام عليكم", "وعليكم السلام", "صباح الخير",
    "صباح النور", "مساء الخير", "مساء النور", "تصبح علي خير", "مرحبا", "مرحبتين", "اهلا",
    "اهلين", "اهلا وسهلا", "هلا", "هلا والله", "يلا", "يالله", "والله", "بسم الله",
    "سبحان الله", "الله يعطيك العافيه", "يعطيك العافيه", "مبروك", "الف مبروك", "شكرا",
    "شكرا جزيلا", "تسلم", "تسلمي", "حبيبي", "حبيبتي", "عيد مبارك", "رمضان كريم", "جمعه مباركه",
    "سلام",
    // Hebrew
    "מזל טוב", "שבת שלום", "שלום", "בוקר טוב", "ערב טוב", "לילה טוב", "צהריים טובים", "תודה",
    "תודה רבה", "בהצלחה", "חג שמח", "שנה טובה", "אחי", "יאללה", "סבבה", "אהלן", "היי",
    // Persian and Urdu
    "سلام علیکم", "خداحافظ", "مرسی", "ممنون", "شکریہ",
    // Left to right
    "good morning", "good evening", "good afternoon", "good night", "hi", "hello", "hey",
    "hey guys", "hi guys", "hello guys", "hi all", "hello everyone", "hi everyone", "guys",
    "thanks", "thank you", "thx", "ok", "okay", "yes", "no", "lol", "omg", "bro", "dear",
    "congrats", "congratulations", "happy birthday", "welcome", "sorry", "bonjour", "salut",
    "hola", "ciao", "merci", "gracias", "danke", "hallo",
    // What people say before they say something, in any language: Arabic ...
    "علي فكره", "علي فكرة", "ع فكره", "ع فكرة", "عفكره", "عفكرة", "بالمناسبه", "بالمناسبة", "بصراحه", "بصراحة", "صراحه", "صراحة",
    "بجد", "عن جد", "عنجد", "طيب", "خلاص", "المهم", "للاسف", "بالعكس", "اكيد", "تمام", "ايوه", "ايوا", "نعم", "اوكي", "اوك", "ماشي",
    "عادي", "لا والله", "اه والله", "اي والله", "والله العظيم", "ما في مشكله", "ما في مشكلة", "مافي مشكله", "مافي مشكلة", "ولا يهمك",
    "من فضلك", "لو سمحت", "لو سمحتي", "الله يخليك", "رجاء", "عفوا", "اسف", "اسفه", "اسفة", "يا ريت", "ياريت", "بحبك", "بحبك كتير",
    // ... Hebrew ...
    "דרך אגב", "אגב", "בקיצור", "טוב", "נו", "וואלה", "תכלס", "בעצם", "האמת", "למען האמת", "לצערי", "כן", "אוקיי", "אוקי", "בסדר",
    "יופי", "מעולה", "בבקשה", "סליחה", "אין בעיה", "ברור", "בטח", "וואו", "אוהב אותך", "אוהבת אותך", "תודה לאל", "בעזרת השם",
    // ... Persian and Urdu ...
    "راستی", "خب", "باشه", "آره", "ببخشید", "متاسفانه", "دستت درد نکنه", "لطفا", "ویسے", "اچھا", "ہاں", "جی", "یار", "براہ کرم", "پلیز",
    // ... and left to right.
    "by the way", "btw", "honestly", "to be honest", "tbh", "anyway", "anyways", "actually", "basically", "seriously", "literally",
    "you know", "you know what", "guess what", "i mean", "i swear", "i don't know", "i dont know", "idk", "i think", "i guess",
    "it's okay", "its okay", "it's ok", "its ok", "no problem", "no worries", "don't worry", "dont worry", "never mind", "nevermind",
    "of course", "for sure", "fyi", "oh", "oh my god", "wow", "haha", "hahaha", "well", "please", "pls", "plz", "thanks a lot",
    "thank you so much", "thank you very much", "thanks so much", "a big thank you", "big thanks", "good luck", "good job", "well done",
    "i love you", "love you", "love u", "i miss you", "miss you", "see you", "see u", "see you later", "take care", "excuse me",
    "yeah", "yep", "yup", "nope", "nah", "sure", "cool", "nice", "perfect", "great", "exactly", "wait", "listen", "look", "habibi",
    "wallah", "wallahi", "yalla", "inshallah", "inchallah", "hamdulillah", "alhamdulillah", "mashallah", "je t'aime", "s'il te plaît",
    "d'accord", "bien sûr", "ça va", "on y va", "c'est bon", "allez", "te quiero", "te amo", "por favor", "vale", "bitte", "genau", "tamam", "canım",
];

/// [`OPENING_FORMULAS`] split into words, normalised once, by their first word.
fn opening_formulas() -> &'static HashMap<String, Vec<Vec<String>>> {
    static FORMULAS: OnceLock<HashMap<String, Vec<Vec<String>>>> = OnceLock::new();
    FORMULAS.get_or_init(|| {
        let mut by_first: HashMap<String, Vec<Vec<String>>> = HashMap::new();
        for formula in OPENING_FORMULAS {
            let words: Vec<String> = formula.split(' ').map(|w| normalize_rtl(&w.to_lowercase())).collect();
            by_first.entry(words[0].clone()).or_default().push(words);
        }
        by_first
    })
}

/// Which of `words` (word, right to left?) are part of a set phrase of [`OPENING_FORMULAS`], or
/// of a vocative ("يا" and the one it calls).
pub(crate) fn set_phrase_words(words: &[(&str, bool)]) -> Vec<bool> {
    let normal: Vec<String> = words.iter().map(|(w, rtl)| if *rtl { normalize_rtl(w) } else { normalize_rtl(&w.to_lowercase()) }).collect();
    let mut set = vec![false; words.len()];
    let mut i = 0;
    while i < normal.len() {
        let vocative = if normal[i] == "يا" { 2 } else { 0 };
        let formula = opening_formulas()
            .get(&normal[i])
            .into_iter()
            .flatten()
            .filter(|parts| normal[i..].len() >= parts.len() && parts.iter().zip(&normal[i..]).all(|(p, w)| p == w))
            .map(Vec::len)
            .max()
            .unwrap_or(0);
        let n = vocative.max(formula).min(words.len() - i);
        set[i..i + n].fill(true);
        i += n.max(1);
    }
    set
}

/// `text`'s tokens as the direction model reads them: a word with an insertion of the other
/// direction ("eعديb") is one word of its outer direction, as it is displayed; its fragments are
/// not words of their own.
pub(crate) fn word_tokens(text: &str) -> Vec<Token> {
    let raw = tokenize(text);
    let frames = framed_words(&raw);
    collapse_framed(raw, &frames)
}

/// The model's features for a paragraph whose direction the model decides (letters of both
/// directions, no leading direction mark); `None` for any other paragraph.
pub fn mixed_features(text: &str, prior: f32) -> Option<Features> {
    mixed_evidence(text, prior).map(|ev| ev.features)
}

pub(crate) fn mixed_evidence(text: &str, prior: f32) -> Option<Evidence> {
    if explicit_direction(text).is_some() {
        return None;
    }
    let ev = evidence(text, &word_tokens(text), prior);
    (ev.rtl_words > 0 && ev.ltr_words > 0).then_some(ev)
}

/// The direction a paragraph's leading mark gives it: RLM or ALM right to left, LRM left to
/// right (after any leading spaces).
pub fn explicit_direction(text: &str) -> Option<bool> {
    match text.trim_start_matches([' ', '\t']).chars().next() {
        Some('\u{200F}' | '\u{061C}') => Some(true),
        Some('\u{200E}') => Some(false),
        _ => None,
    }
}

/// The mark that pins a paragraph to a direction (see [`explicit_direction`]).
pub fn direction_mark(rtl: bool) -> char {
    if rtl { '\u{200F}' } else { '\u{200E}' }
}

/// Direction of a whole message: each paragraph is resolved on its own, with the message's
/// overall evidence as the prior of short paragraphs. Returns one intent per paragraph
/// (split at `\n`).
pub fn message_intents(text: &str, prior: f32) -> Vec<ParagraphIntent> {
    message_intents_with(&MODEL, text, prior)
}

/// [`message_intents`] with the given model.
pub fn message_intents_with(model: &Model, text: &str, prior: f32) -> Vec<ParagraphIntent> {
    let prior = paragraph_prior(model, text, prior);
    text.split('\n').map(|p| paragraph_intent_with(model, p, prior)).collect()
}

/// The prior each paragraph of `text` is read with: that of the conversation, and in a message of
/// several lines also the direction of all of it ([`message_prior`]). A single line is the whole
/// message itself; its own direction says nothing more about it.
fn paragraph_prior(model: &Model, text: &str, prior: f32) -> f32 {
    if !text.contains('\n') {
        return prior;
    }
    message_prior(prior, paragraph_intent_with(model, &text.replace('\n', " "), prior).rtl)
}

/// What is known of the next letter while a text is being written.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct NextLetter {
    /// The paragraph the caret is in.
    pub paragraph: usize,
    /// The direction of the language being typed.
    pub rtl: bool,
    /// The keyboard says so, not only the last letter typed.
    pub sure: bool,
}

/// The direction to show each paragraph of `text` in while it is being written, given the one
/// each was shown in before (`shown`, `None` for new paragraphs): [`message_intents_with`] made
/// steady by [`settled_direction`].
///
/// A paragraph without a word yet (empty, "7", "(", a link) says nothing itself. The one with the
/// caret takes the side its first word will begin on (`next`), so that the caret does not jump
/// across the box with that word. The others stay as they were when the keyboard is known.
pub fn settled_directions(
    model: &Model,
    text: &str,
    prior: f32,
    shown: &[Option<bool>],
    next: Option<NextLetter>,
) -> Vec<bool> {
    let prior = paragraph_prior(model, text, prior);
    let read = |paragraph: &str| paragraph_intent_with(model, paragraph, prior);
    text.split('\n')
        .enumerate()
        .map(|(i, paragraph)| {
            let (intent, shown) = (read(paragraph), shown.get(i).copied().flatten());
            match next {
                Some(next) if intent.source == DirectionSource::Prior => {
                    if next.paragraph == i { next.rtl } else { shown.filter(|_| next.sure).unwrap_or(intent.rtl) }
                }
                _ => settled_direction(shown, paragraph, &intent, read),
            }
        })
        .collect()
}

/// True when `text` is seen in another order in a right-to-left paragraph than in a
/// left-to-right one ("12:30 - 14:00", but not a phone number).
pub fn reads_two_ways(text: &str) -> bool {
    let seen = |rtl| {
        let order = crate::bidi_islands::screen_order(text, rtl, &[], None);
        let mut units: Vec<(usize, &str)> =
            crate::edit_units::graphemes(text).filter_map(|(i, g)| Some((*order.get(&i)?, g))).collect();
        units.sort_unstable();
        units.into_iter().map(|u| u.1).collect::<Vec<_>>()
    };
    seen(true) != seen(false)
}

/// Carries the directions paragraphs were shown in through an edit that starts in paragraph
/// `edited` and leaves `count` paragraphs: those before and after the edit keep theirs, and so
/// does the edited one; paragraphs the edit adds have none yet.
pub fn directions_after_edit(shown: &[bool], edited: usize, count: usize) -> Vec<Option<bool>> {
    let old = shown.len();
    (0..count)
        .map(|i| {
            if i <= edited {
                shown.get(i).copied()
            } else {
                // From the end, unless that is the edited paragraph or one before it.
                (old + i).checked_sub(count).filter(|&o| o > edited).and_then(|o| shown.get(o)).copied()
            }
        })
        .collect()
}

/// What a conversation says about the direction of the person's next message (-1 left to right ...
/// +1 right to left), from its last messages with words, the newest first: whether the person
/// wrote it themselves, and whether it is right to left.
///
/// What the person wrote lately counts four times as much as what the others did: in a chat of
/// two languages everyone keeps to their own. Older messages fade, and a few messages say little:
/// others alone never bring more than 0.38, everyone together 0.76.
pub fn prior_of_messages(messages: impl IntoIterator<Item = (bool, bool)>) -> f32 {
    const FADE: f32 = 0.8;
    const OWN: f32 = 4.0;
    const CAREFUL: f32 = 8.0;
    let (mut own, mut others, mut sum, mut all) = (OWN, 1.0f32, 0.0f32, 0.0f32);
    for (mine, rtl) in messages {
        let weight = if mine { &mut own } else { &mut others };
        sum += if rtl { *weight } else { -*weight };
        all += *weight;
        *weight *= FADE;
    }
    sum / (all + CAREFUL)
}

/// The prior each paragraph of a message of several is resolved with: the conversation's, moved
/// towards the direction of the message as a whole.
pub fn message_prior(prior: f32, message_rtl: bool) -> f32 {
    (prior + if message_rtl { 0.6 } else { -0.6 }).clamp(-1.0, 1.0)
}

// ---------------------------------------------------------------------------------------------
// Isolation for display.
// ---------------------------------------------------------------------------------------------

const LRI: &str = "\u{2066}";
const RLI: &str = "\u{2067}";
const FSI: &str = "\u{2068}";
const PDI: &str = "\u{2069}";

/// A line prepared for display: `text` is the line with isolates inserted. Glyph indices in the
/// shaped `text` map back to the stored text with [`Isolated::to_logical`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Isolated {
    pub text: String,
    /// (logical offset, display offset, length) of every inserted control character, in order.
    pub(crate) inserts: Vec<(usize, usize, usize)>,
    /// The resolved bidi level of each of the line's own characters (logical offset, level),
    /// in order, when the line was resolved ([`display_line`]); a line all at its paragraph's
    /// level keeps only that level in `base`.
    pub(crate) levels: Vec<(usize, u8)>,
    pub(crate) base: Option<u8>,
}

impl Isolated {
    /// The logical (stored) offset of display offset `display`.
    pub fn to_logical(&self, display: usize) -> usize {
        let mut shift = 0;
        for &(_, d, len) in &self.inserts {
            if d < display {
                shift += len.min(display - d);
            } else {
                break;
            }
        }
        display - shift
    }

    /// The display offset of logical offset `logical` (after any controls inserted there).
    pub fn to_display(&self, logical: usize) -> usize {
        let mut shift = 0;
        for &(l, _, len) in &self.inserts {
            if l <= logical {
                shift += len;
            } else {
                break;
            }
        }
        logical + shift
    }

    /// True when nothing was inserted.
    pub fn is_plain(&self) -> bool {
        self.inserts.is_empty()
    }

    /// The resolved bidi level of the character at logical offset `logical` (odd: right to
    /// left), when the line was resolved.
    pub fn level_at(&self, logical: usize) -> Option<u8> {
        match self.levels.binary_search_by_key(&logical, |&(o, _)| o) {
            Ok(k) => self.levels.get(k).map(|&(_, l)| l),
            Err(_) if self.levels.is_empty() => self.base,
            Err(_) => None,
        }
    }
}

/// Prepares one line (no newlines) for display in a paragraph of direction `rtl`:
///
/// - links, e-mail addresses, code and paths are isolated left to right; mentions and hashtags
///   are isolated by their own first letter (FSI);
/// - in a right-to-left paragraph, numbers with separators (times, dates, phone numbers, ranges,
///   versions) are isolated left to right, a run of numbers separated by single spaces as one;
/// - phrases of the other direction (from the first to the last word of a run without a word of
///   the paragraph's direction) are isolated in their own direction, with their inner spaces and
///   punctuation, so "Hello, how are you" inside Arabic keeps its order. Punctuation after the
///   phrase's last word is the line's, but for what belongs to the phrase itself ([`phrase_end`]).
pub fn isolate_line(text: &str, rtl: bool) -> Isolated {
    isolate_line_framed(text, rtl, true)
}

/// [`isolate_line`]; with `digit_frames` false, only letters frame a word ([`framed_words_with`]).
pub(crate) fn isolate_line_framed(text: &str, rtl: bool, digit_frames: bool) -> Isolated {
    let raw = tokenize(text);
    // Words with an insertion of the other direction keep their own direction, and the
    // phrase rules below see each as one word of that direction.
    let frames = framed_words_with(&raw, digit_frames);
    let tokens = collapse_framed(raw, &frames);
    // (start, end, opener)
    let mut spans: Vec<(usize, usize, &'static str)> = Vec::new();
    let opposite = if rtl { TokenKind::LtrWord } else { TokenKind::RtlWord };
    let same = if rtl { TokenKind::RtlWord } else { TokenKind::LtrWord };
    let phrase_open = if rtl { LRI } else { RLI };
    // A single number: not one of a run of numbers separated by single spaces (a phone number).
    let single_space = |k: usize| tokens.get(k).is_some_and(|t| t.kind == TokenKind::Space && text[t.range.clone()] == *" ");
    let is_number = |k: usize| tokens.get(k).is_some_and(|t| t.kind == TokenKind::Number);
    let lone_number = |k: usize| {
        is_number(k)
            && !(single_space(k + 1) && is_number(k + 2))
            && !(k >= 2 && single_space(k - 1) && is_number(k - 2))
    };
    // A number that starts the next phrase ("5 GB" inside Arabic: a quantity and its unit).
    let mut phrase_start: Option<usize> = None;
    let words_of_phrase = phrase_words(text, &tokens, opposite);
    // A time belongs to the words before it ("ב-10:30 Zoom"), unless it says which half of the day.
    let is_quantity = |k: usize, unit: usize| {
        !text[tokens[k].range.clone()].contains(':')
            || tokens.get(unit).is_some_and(|t| {
                let unit = text[t.range.clone()].to_ascii_lowercase();
                matches!(unit.trim_end_matches('.'), "a" | "p" | "am" | "pm" | "a.m" | "p.m" | "gmt" | "utc")
            })
    };

    let mut i = 0;
    while i < tokens.len() {
        let t = &tokens[i];
        match t.kind {
            _ if words_of_phrase[i] => {
                // Extend the phrase to the last opposite word before a word of the paragraph's
                // direction.
                let mut last_word = i;
                let mut j = i + 1;
                while j < tokens.len() && tokens[j].kind != same {
                    if words_of_phrase[j] {
                        last_word = j;
                    }
                    j += 1;
                }
                // A number right after the phrase belongs to it ("iPhone 15", "Windows 11",
                // "Python 3.12"), as the Unicode algorithm itself would show it.
                if single_space(last_word + 1) && lone_number(last_word + 2) {
                    last_word += 2;
                }
                // So does one joined to its last word: "ב-10:30" inside English, "CO₂" inside Arabic.
                else if let Some(k) = joined_number(text, &tokens, last_word).filter(|&k| lone_number(k)) {
                    last_word = k;
                }
                let start = phrase_start.take().unwrap_or(t.range.start);
                let word_end = tokens[last_word].range.end;
                let after = tokens[last_word + 1..].iter().take_while(|t| t.kind == TokenKind::Punct).count();
                let stop = tokens[last_word + after].range.end;
                let continues = tokens[last_word + after + 1..]
                    .iter()
                    .find(|t| t.kind != TokenKind::Space)
                    .is_some_and(|t| t.kind == same);
                let own_sentence = is_own_sentence(text, &tokens[..i], &words_of_phrase[i..=last_word], continues);
                let end = phrase_end(text, start..word_end, stop, rtl, own_sentence);
                spans.push((start, end, phrase_open));
                // Numbers with separators keep their order inside a right-to-left phrase too:
                // "الفصل 3-5" would read "5-3".
                if !rtl {
                    number_runs(text, &tokens[i..], end, &mut spans);
                }
                // Skip everything inside the phrase.
                while i < tokens.len() && tokens[i].range.start < end {
                    i += 1;
                }
                continue;
            }
            TokenKind::Technical => {
                let s = &text[t.range.clone()];
                let tag = s.starts_with('@') || s.starts_with('#');
                spans.push((t.range.start, t.range.end, if tag { FSI } else { LRI }));
                // Letters of the other direction inside a link, address, code or tag ("/عربي/"
                // in a path, an English word typed into an Arabic hashtag) are isolated in
                // their own direction, so they neither reorder the token around them nor turn
                // the digits after them into Arabic-number runs ("…/عربي/1" keeps "/1" last).
                let own_rtl = tag && s.chars().find_map(strong_direction).unwrap_or(false);
                let opener = if own_rtl { LRI } else { RLI };
                let mut run: Option<(usize, usize)> = None;
                let chars: Vec<(usize, char)> = s.char_indices().collect();
                for (n, &(k, c)) in chars.iter().enumerate() {
                    let at = t.range.start + k;
                    // A left-to-right run inside a right-to-left tag keeps the digits and
                    // joiners that continue it ("@عربيali_99": "ali_99").
                    let continues_ltr = own_rtl
                        && run.is_some_and(|r| r.1 == at)
                        && (c.is_ascii_digit() || (matches!(c, '_' | '-' | '.') && chars.get(n + 1).is_some_and(|x| x.1.is_ascii_alphanumeric())));
                    match strong_direction(c) {
                        Some(d) if d != own_rtl => {
                            run = Some((run.map_or(at, |r| r.0), at + c.len_utf8()));
                        }
                        None if continues_ltr || (is_combining_mark(c) && run.is_some_and(|r| r.1 == at)) => {
                            run = run.map(|r| (r.0, at + c.len_utf8()));
                        }
                        _ => {
                            if let Some((a, b)) = run.take() {
                                spans.push((a, b, opener));
                            }
                        }
                    }
                }
                if let Some((a, b)) = run {
                    spans.push((a, b, opener));
                }
            }
            TokenKind::Number if rtl && lone_number(i) && single_space(i + 1)
                && words_of_phrase.get(i + 2) == Some(&true)
                && is_quantity(i, i + 2) =>
            {
                // "5 GB", "3 iPhones": the number opens the phrase that follows it.
                phrase_start = Some(t.range.start);
            }
            TokenKind::Number if rtl => {
                let j = i + number_run(text, &tokens[i..], &mut spans);
                i = j;
                continue;
            }
            _ => {}
        }
        i += 1;
    }

    // Inside each framed word, every run of the other direction is isolated in its own
    // direction, so it can neither reorder the word around it nor turn the digits after it into
    // Arabic-number runs ("123عدي456" keeps 123, then عدي, then 456).
    for frame in &frames {
        let opener = if frame.rtl { LRI } else { RLI };
        for inner in &frame.inner {
            spans.push((inner.start, inner.end, opener));
        }
    }

    if spans.is_empty() {
        return Isolated { text: text.to_string(), ..Isolated::default() };
    }
    // Spans nest (an inner run inside a framed word, a framed word inside a phrase): insert
    // every opener and closer in text order, closers first where one span ends and another
    // starts.
    let mut events: Vec<(usize, u8, &'static str)> = Vec::with_capacity(spans.len() * 2);
    for &(start, end, opener) in &spans {
        events.push((start, 1, opener));
        events.push((end, 0, PDI));
    }
    events.sort_by_key(|&(at, order, _)| (at, order));
    let mut out = String::with_capacity(text.len() + events.len() * 3);
    let mut inserts = Vec::with_capacity(events.len());
    let mut cursor = 0;
    for (at, _, mark) in events {
        out.push_str(&text[cursor..at]);
        inserts.push((at, out.len(), mark.len()));
        out.push_str(mark);
        cursor = at;
    }
    out.push_str(&text[cursor..]);
    Isolated { text: out, inserts, ..Isolated::default() }
}

/// Isolates the number `tokens` begin with, together with those after it that are separated by
/// single spaces ("+972 50 123 4567"), when its parts could change places. Returns how many tokens
/// it takes.
fn number_run(text: &str, tokens: &[Token], spans: &mut Vec<(usize, usize, &'static str)>) -> usize {
    let mut last = 0;
    while last + 2 < tokens.len()
        && tokens[last + 1].kind == TokenKind::Space
        && text[tokens[last + 1].range.clone()] == *" "
        && tokens[last + 2].kind == TokenKind::Number
    {
        last += 2;
    }
    let run = tokens[0].range.start..tokens[last].range.end;
    if last > 0 || text[run.clone()].chars().any(|c| !is_any_digit(c)) {
        spans.push((run.start, run.end, LRI));
    }
    last + 1
}

/// [`number_run`] for every number of a phrase, which ends at `end`.
fn number_runs(text: &str, tokens: &[Token], end: usize, spans: &mut Vec<(usize, usize, &'static str)>) {
    let tokens = &tokens[..tokens.iter().take_while(|t| t.range.end <= end).count()];
    let mut k = 0;
    while k < tokens.len() {
        k += if tokens[k].kind == TokenKind::Number { number_run(text, &tokens[k..], spans) } else { 1 };
    }
}

/// The number written against the word `tokens[word]`, with nothing between them or a hyphen and a
/// currency sign: "ב8", "ל-20", "כ-₪20", "CO₂".
///
/// Not after a word that is itself written against something: an Arabic word typed into a phone
/// number divides it ("12عربي3-4567"), and does not take the rest.
fn joined_number(text: &str, tokens: &[Token], word: usize) -> Option<usize> {
    if text[..tokens[word].range.start].chars().next_back().is_some_and(|c| !c.is_whitespace() && !is_opening(c)) {
        return None;
    }
    let between = tokens[word + 1..].iter().take_while(|t| t.kind == TokenKind::Punct).count();
    let number = word + 1 + between;
    let joins = |c: char| matches!(c, '-' | '\u{2010}' | '\u{2011}' | '–' | '־' | '₪' | '$' | '€' | '£');
    (tokens.get(number)?.kind == TokenKind::Number
        && text[tokens[word].range.end..tokens[number].range.start].chars().all(joins))
    .then_some(number)
}

/// Whether an embedded phrase (`words`: which of its tokens are words) is a sentence of its own: two
/// words or more, right after the end of the sentence `before` it or a colon, or at the start of a
/// line that goes on after it (`continues`).
fn is_own_sentence(text: &str, before: &[Token], words: &[bool], continues: bool) -> bool {
    let starts = match before.iter().rev().find(|t| !matches!(t.kind, TokenKind::Space | TokenKind::Emoji)) {
        Some(t) => t.kind == TokenKind::Punct && text[t.range.clone()].ends_with(['.', '!', '?', '…', '؟', '۔', ':']),
        None => continues,
    };
    starts && words.iter().filter(|word| **word).count() >= 2
}

/// Where the embedded phrase `text[phrase]` ends, with those of the marks written against it (up to
/// `stop`) that are its own and not the line's: the line's commas and full stops stay on the far
/// side of a foreign word, where the line goes on ("אכלתי pizza, והלכתי").
fn phrase_end(text: &str, phrase: Range<usize>, stop: usize, rtl: bool, own_sentence: bool) -> usize {
    let ends_sentence = |c: char| matches!(c, '.' | '!' | '?' | '…');
    // A phrase that fills its quotes or brackets has the marks before the closing one.
    let holder = text[..phrase.start].chars().next_back().and_then(closing_of);
    let fills = holder.is_some_and(|closing| {
        text[phrase.end..stop].trim_start_matches(|c| ends_sentence(c) || c == ',').starts_with(closing)
    });
    let mut end = phrase.end;
    for c in text[phrase.end..stop].chars() {
        let inside = &text[phrase.start..end];
        let its_own = match c {
            ')' | ']' | '}' | '"' | '”' | '»' | '\'' | '’' => closes(inside, c),
            // "C++", "C#", "Disney+".
            '+' | '#' | '™' | '®' | '©' => true,
            '.' if is_abbreviated(inside) => true,
            ',' => fills,
            c if ends_sentence(c) => own_sentence || fills,
            // "كيفك؟" inside English; in a right-to-left line they are the line's.
            c => !rtl && RTL_PUNCT.contains(&c),
        };
        if !its_own {
            break;
        }
        end += c.len_utf8();
    }
    end
}

fn closing_of(opening: char) -> Option<char> {
    Some(match opening {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '"' => '"',
        '\'' => '\'',
        '“' | '„' => '”',
        '‘' => '’',
        '«' => '»',
        _ => return None,
    })
}

/// Whether `mark` closes one that was opened in `inside`.
fn closes(inside: &str, mark: char) -> bool {
    let count = |wanted: char| inside.chars().filter(|&c| c == wanted).count();
    let opened: usize = "([{“„‘«".chars().filter(|&c| closing_of(c) == Some(mark)).map(count).sum();
    // Straight quotes open and close alike; an apostrophe stands between letters.
    match mark {
        '"' => count('"') % 2 == 1,
        '\'' => inside.starts_with('\'') || inside.contains(" '"),
        _ => opened > count(mark),
    }
}

/// Whether a dot after `inside` is that of an abbreviation: "Dr.", "p.m.", "etc."
fn is_abbreviated(inside: &str) -> bool {
    let word = inside.rsplit(|c: char| !c.is_alphabetic()).next().unwrap_or("");
    if word.chars().count() == 1 {
        // "p. m", "U.S": a letter after a letter with a dot.
        return inside[..inside.len() - word.len()].trim_end().ends_with('.');
    }
    ["dr", "mr", "mrs", "ms", "prof", "inc", "ltd", "corp", "jr", "sr", "vs", "etc"]
        .iter()
        .any(|known| word.eq_ignore_ascii_case(known))
}

/// Which tokens are words of a phrase of direction `opposite` (embedded in a paragraph of the
/// other one): its words, and the links, file names and codes written next to them, separated by
/// one space ("GPT-4 Turbo", "Room 101B", "send report.pdf please"). Without this, a code at
/// either end of a phrase would be laid out as a phrase of its own, on the wrong side of the
/// words it belongs to. Mentions and hashtags stand on their own.
fn phrase_words(text: &str, tokens: &[Token], opposite: TokenKind) -> Vec<bool> {
    let mut words: Vec<bool> = tokens.iter().map(|t| t.kind == opposite).collect();
    if opposite != TokenKind::LtrWord {
        return words;
    }
    let joins = |k: usize| {
        let s = &text[tokens[k].range.clone()];
        tokens[k].kind == TokenKind::Technical
            && !s.starts_with(['@', '#'])
            && !s.chars().any(|c| strong_direction(c) == Some(true))
    };
    let space = |k: usize| tokens[k].kind == TokenKind::Space && text[tokens[k].range.clone()] == *" ";
    let number = |k: usize| tokens[k].kind == TokenKind::Number;
    // Out from the words, forwards and then backwards, through any number of codes and over
    // single numbers ("R2-D2 5 inch").
    for k in 2..tokens.len() {
        let near = words[k - 2] || (k >= 4 && number(k - 2) && space(k - 3) && words[k - 4]);
        if !words[k] && near && space(k - 1) && joins(k) {
            words[k] = true;
        }
    }
    for k in (0..tokens.len().saturating_sub(2)).rev() {
        let near = words[k + 2] || (k + 4 < words.len() && number(k + 2) && space(k + 3) && words[k + 4]);
        if !words[k] && near && space(k + 1) && joins(k) {
            words[k] = true;
        }
    }
    words
}

// ---------------------------------------------------------------------------------------------
// Pinned levels: the same order on every text engine.
// ---------------------------------------------------------------------------------------------

const LRM: char = '\u{200E}';
const RLM: char = '\u{200F}';
const LRO: char = '\u{202D}';
const RLO: char = '\u{202E}';
const PDF: char = '\u{202C}';
/// Stands in for an explicit formatting character of the text itself in [`display_line`]'s
/// output: the same length, invisible, and ignored by the bidi algorithm.
const WORD_JOINER: char = '\u{2060}';

fn is_explicit_formatting(c: char) -> bool {
    matches!(c, '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
}

/// The deepest level [`display_line`] pins; deeper lines (which the isolates never produce) keep
/// their isolates.
pub(crate) const MAX_PINNED_LEVEL: u8 = 60;

/// One line (no newlines) for display in a paragraph of direction `rtl`, drawn in the same order
/// by every text engine.
///
/// [`isolate_line`] says how the line should read, with isolates; not every engine follows
/// isolates (Windows' DirectWrite draws "eعديb" as "b, the Arabic word, e" with them, as if they
/// were not there). So the line is resolved here with the Unicode Bidirectional Algorithm
/// (`unicode-bidi`, UAX #9 with isolates and the line rules), and each run of one level is
/// handed over with that level pinned: inside directional overrides (LRO/RLO ... PDF) up to its
/// level, or, at the paragraph's own level, between marks of the paragraph's direction. Engines
/// have followed overrides and marks since the first version of the algorithm, and with every
/// character's direction and level fixed they have nothing left to decide. The line starts with
/// the paragraph's mark, so its direction does not depend on its first letter either.
///
/// A line all of the paragraph's direction comes back unchanged (with the mark only when its
/// first letter would give the other direction).
pub fn display_line(text: &str, rtl: bool) -> Isolated {
    crate::bidi_islands::display_line_with(text, rtl, &[], None)
}

/// [`display_line`]'s second half: resolves `isolated` (the isolated form of `text`) and pins
/// every run's level.
pub(crate) fn pin_levels(text: &str, rtl: bool, isolated: Isolated) -> Isolated {
    match resolved_units(&isolated, rtl) {
        Some(units) => pin_units(text, rtl, &units),
        None => isolated,
    }
}

pub(crate) struct Unit {
    pub logical: usize,
    pub content: Option<char>,
    pub level: u8,
}

pub(crate) fn resolved_units(isolated: &Isolated, rtl: bool) -> Option<Vec<Unit>> {
    let info = BidiInfo::new(&isolated.text, Some(if rtl { Level::rtl() } else { Level::ltr() }));
    let levels: Vec<u8> = match info.paragraphs.as_slice() {
        [p] => info.reordered_levels(p, p.range.clone()).iter().map(Level::number).collect(),
        _ => return None,
    };
    // Every character of the isolated line in order, with its level: the text's own
    // characters, and the isolates, which are kept as zero-width marks at their level so that
    // runs they separate stay separate.
    let mut units: Vec<Unit> = Vec::with_capacity(isolated.text.len());
    let mut ins = isolated.inserts.iter().peekable();
    for (d, c) in isolated.text.char_indices() {
        while ins.peek().is_some_and(|&&(_, start, len)| start + len <= d) {
            ins.next();
        }
        let level = levels.get(d).copied()?;
        match ins.peek() {
            Some(&&(logical, start, _)) if start <= d => units.push(Unit { logical, content: None, level }),
            _ => units.push(Unit { logical: isolated.to_logical(d), content: Some(c), level }),
        }
    }
    if units.iter().any(|u| u.level > MAX_PINNED_LEVEL) {
        return None;
    }
    Some(units)
}

pub(crate) fn pin_units(text: &str, rtl: bool, units: &[Unit]) -> Isolated {
    let para = u8::from(rtl);
    let para_mark = if rtl { RLM } else { LRM };
    if units.iter().all(|u| u.level == para) {
        // One direction: only the paragraph direction may need saying.
        let first = text.chars().find_map(strong_direction);
        let needs_mark = first.map_or(rtl, |f| f != rtl);
        if !needs_mark {
            return Isolated { text: text.to_string(), base: Some(para), ..Isolated::default() };
        }
        let mut out = String::with_capacity(text.len() + 3);
        out.push(para_mark);
        out.push_str(text);
        return Isolated { text: out, inserts: vec![(0, 0, para_mark.len_utf8())], base: Some(para), ..Isolated::default() };
    }

    let levels: Vec<(usize, u8)> = units.iter().filter(|u| u.content.is_some()).map(|u| (u.logical, u.level)).collect();
    let mut out = String::with_capacity(text.len() + 24);
    let mut inserts = Vec::new();
    let mut insert = |out: &mut String, logical: usize, controls: &str| {
        if !controls.is_empty() {
            inserts.push((logical, out.len(), controls.len()));
            out.push_str(controls);
        }
    };
    insert(&mut out, 0, para_mark.encode_utf8(&mut [0; 4]));
    let mut k = 0;
    while k < units.len() {
        let level = units[k].level;
        let start = units[k].logical;
        let mut m = k;
        while m < units.len() && units[m].level == level {
            m += 1;
        }
        let end = units.get(m).map_or(text.len(), |u| u.logical);
        // Up to the run's level, one level at a time: RLO opens the next odd level, LRO the next
        // even one; the innermost decides the direction of every character in the run.
        let (open, close): (String, String) = if level == para {
            (para_mark.to_string(), para_mark.to_string())
        } else {
            ((para..level).map(|l| if l % 2 == 0 { RLO } else { LRO }).collect(), std::iter::repeat_n(PDF, usize::from(level - para)).collect())
        };
        insert(&mut out, start, &open);
        for unit in &units[k..m] {
            match unit.content {
                Some(c) => out.push(if is_explicit_formatting(c) { WORD_JOINER } else { c }),
                None => insert(&mut out, unit.logical, para_mark.encode_utf8(&mut [0; 4])),
            }
        }
        insert(&mut out, end, &close);
        k = m;
    }
    Isolated { text: out, inserts, levels, base: Some(para) }
}

/// A word (no spaces) whose first and last letters or digits share a direction, with letters
/// of the other direction between them: "eعربيb" (an Arabic word typed into "eb"),
/// "123عدي456", "عرebبي". It is shown in its outer direction, with the inner runs in theirs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FramedWord {
    /// From the word's first to its last letter or digit.
    pub range: Range<usize>,
    /// The outer direction (digits count as left to right).
    pub rtl: bool,
    /// The runs of the other direction inside it.
    pub inner: Vec<Range<usize>>,
}

/// The framed words among `tokens` (see [`FramedWord`]).
pub fn framed_words(tokens: &[Token]) -> Vec<FramedWord> {
    framed_words_with(tokens, true)
}

/// [`framed_words`]; with `digit_ends` false only letters frame a word (digits have no direction
/// of their own: inside an island, its direction decides theirs).
pub fn framed_words_with(tokens: &[Token], digit_ends: bool) -> Vec<FramedWord> {
    let dir = |t: &Token| match t.kind {
        TokenKind::RtlWord => Some(true),
        TokenKind::LtrWord => Some(false),
        TokenKind::Number if digit_ends => Some(false),
        _ => None,
    };
    let mut out = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        // A word: tokens up to the next space (links and codes are handled on their own).
        let mut j = i;
        while j < tokens.len() && tokens[j].kind != TokenKind::Space {
            j += 1;
        }
        let word = &tokens[i..j];
        i = j + 1;
        if word.iter().any(|t| t.kind == TokenKind::Technical) {
            continue;
        }
        let ends: Vec<usize> = (0..word.len()).filter(|&k| dir(&word[k]).is_some()).collect();
        let (Some(&first), Some(&last)) = (ends.first(), ends.last()) else {
            continue;
        };
        let outer = dir(&word[first]);
        if first == last || outer != dir(&word[last]) {
            continue;
        }
        let rtl = outer == Some(true);
        // Inner runs of the other direction's letters (digits inside a word read as part of it).
        let other = if rtl { TokenKind::LtrWord } else { TokenKind::RtlWord };
        let mut inner: Vec<Range<usize>> = Vec::new();
        let mut k = first + 1;
        while k < last {
            if word[k].kind == other {
                let start = word[k].range.start;
                let mut end = word[k].range.end;
                let mut m = k + 1;
                // One run across punctuation between letters of that direction ("e-عر-بي-b").
                while m < last && (word[m].kind == other || word[m].kind == TokenKind::Punct) {
                    if word[m].kind == other {
                        end = word[m].range.end;
                    }
                    m += 1;
                }
                inner.push(start..end);
                k = m;
            } else {
                k += 1;
            }
        }
        if !inner.is_empty() {
            out.push(FramedWord { range: word[first].range.start..word[last].range.end, rtl, inner });
        }
    }
    out
}

/// `tokens` with each framed word replaced by one word token of its outer direction.
fn collapse_framed(tokens: Vec<Token>, frames: &[FramedWord]) -> Vec<Token> {
    if frames.is_empty() {
        return tokens;
    }
    let mut out = Vec::with_capacity(tokens.len());
    let mut f = 0;
    for t in tokens {
        while f < frames.len() && frames[f].range.end <= t.range.start {
            f += 1;
        }
        match frames.get(f) {
            Some(frame) if frame.range.start <= t.range.start && t.range.end <= frame.range.end => {
                if t.range.start == frame.range.start {
                    out.push(Token {
                        range: frame.range.clone(),
                        kind: if frame.rtl { TokenKind::RtlWord } else { TokenKind::LtrWord },
                    });
                }
            }
            _ => out.push(t),
        }
    }
    out
}

/// UAX #9 baseline: the first strong letter's direction (left to right when none).
pub fn first_strong_baseline(text: &str) -> bool {
    text.chars().find_map(strong_direction).unwrap_or(false)
}

/// Word-ratio baseline (as in Closure's and Android's direction estimators): right to left when
/// at least 40 % of the words are right to left.
pub fn word_ratio_baseline(text: &str) -> bool {
    let tokens = tokenize(text);
    let rtl = tokens.iter().filter(|t| t.kind == TokenKind::RtlWord).count();
    let ltr = tokens.iter().filter(|t| t.kind == TokenKind::LtrWord).count();
    rtl + ltr > 0 && rtl as f32 / (rtl + ltr) as f32 >= 0.4
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(text: &str) -> Vec<(&str, TokenKind)> {
        tokenize(text).into_iter().map(|t| (&text[t.range], t.kind)).collect()
    }

    #[test]
    fn a_short_form_is_a_clause_word_whatever_it_is_short_for() {
        for word in ["here's", "u're", "ain't", "somebody'll", "J'aime", "n'est", "couldn’t", "doesnt"] {
            assert!(is_ltr_clause(word), "{word}");
        }
        for word in ["John's", "l'amour", "o'clock", "rock'n'roll", "d'accord", "t", "'t", "can'", "Qur'an"] {
            assert!(!is_ltr_clause(word), "{word}");
        }
    }

    #[test]
    fn tokenizer_keeps_marks_links_numbers_and_prefixes() {
        use TokenKind::*;
        assert_eq!(
            kinds("بِسْمِ ٱللَّهِ"),
            vec![("بِسْمِ", RtlWord), (" ", Space), ("ٱللَّهِ", RtlWord)]
        );
        assert_eq!(kinds("בְּרֵאשִׁ֖ית"), vec![("בְּרֵאשִׁ֖ית", RtlWord)]);
        assert_eq!(kinds("צה״ל"), vec![("צה״ל", RtlWord)]);
        assert_eq!(
            kinds("ב-Zoom"),
            vec![("ב", RtlWord), ("-", Punct), ("Zoom", LtrWord)]
        );
        assert_eq!(
            kinds("(see https://hushpeer.app/x!)"),
            vec![("(", Punct), ("see", LtrWord), (" ", Space), ("https://hushpeer.app/x", Technical), ("!)", Punct)]
        );
        assert_eq!(kinds("10:30"), vec![("10:30", Number)]);
        assert_eq!(kinds("+972-50-123"), vec![("+972-50-123", Number)]);
        assert_eq!(kinds("@נועה"), vec![("@נועה", Technical)]);
        assert_eq!(kinds("don't"), vec![("don't", LtrWord)]);
        assert_eq!(kinds("report.pdf"), vec![("report.pdf", Technical)]);
        assert_eq!(kinds("٢٠٢٦"), vec![("٢٠٢٦", Number)]);
        assert_eq!(kinds("v2.0"), vec![("v2.0", Technical)]);
        assert_eq!(kinds("COVID-19"), vec![("COVID-19", Technical)]);
    }

    #[test]
    fn uniform_paragraphs_take_their_letters_direction() {
        assert!(paragraph_intent("שלום לכולם", 0.0).rtl);
        assert!(!paragraph_intent("hello all", 0.0).rtl);
        assert_eq!(paragraph_intent("hello all", 0.0).source, DirectionSource::Uniform);
        // No letters: the prior decides.
        assert!(paragraph_intent("😂😂 10:30", 0.7).rtl);
        assert!(!paragraph_intent("😂😂 10:30", -0.7).rtl);
    }

    #[test]
    fn neutral_objects_do_not_vote_as_sentence_words() {
        for text in ["ހ", "א", "ب", "𞤀"] {
            assert_eq!(text.chars().find_map(strong_direction), Some(true));
        }
        for text in ["𞥑", "߁", "؛", "؟", "١", "€", "🇮🇱", "👩🏽‍💻"] {
            assert!(text.chars().all(|c| strong_direction(c).is_none()), "{text}");
        }
        for text in ["https://example.com", "@נועה", "𞥑 ١ ₪ 👩🏽‍💻", "؟"] {
            assert!(paragraph_intent(text, 0.8).rtl, "{text}");
            assert!(!paragraph_intent(text, -0.8).rtl, "{text}");
        }
        assert!(paragraph_intent("@נועה", 0.0).rtl);
    }

    #[test]
    fn greetings_do_not_turn_the_line_being_written() {
        let typed = |text: &str| {
            let mut shown = None;
            let ends = text.char_indices().map(|(i, _)| i).skip(1).chain([text.len()]);
            Vec::from_iter(ends.map(|end| {
                let read = |text: &str| paragraph_intent(text, 0.0);
                shown = Some(settled_direction(shown, &text[..end], &read(&text[..end]), read));
                shown == Some(true)
            }))
        };
        for text in ["مرحبا meeting بكرا", "שלום meeting מחר בעשר", "يا جماعة meeting بكرا الساعة تسعة"] {
            assert!(typed(text).into_iter().all(|rtl| rtl), "{text}");
        }
        for text in [
            "Good night حبيبتي, sleep well and see you tomorrow",
            "Happy birthday يا قمر! See you tonight",
            "Happy Eid! عيد مبارك to all of you",
            "Dün babam ما شاء الله dedi",
        ] {
            assert!(!typed(text).into_iter().any(|rtl| rtl), "{text}");
        }
        for (text, turns_at) in [("hello اليوم عندي شغل", "hello الي"), ("ok يلا نروح", "ok يلا نر"), ("hey حبيبي كيف حالك", "hey حبيبي ك")] {
            let shown = typed(text);
            assert_eq!(shown.iter().position(|rtl| *rtl), Some(turns_at.chars().count() - 1), "{text}");
            assert!(shown.iter().skip(turns_at.chars().count()).all(|rtl| *rtl), "{text}");
        }
        // It turns with the first word that says more, and only then.
        for (text, turns_at) in [("مرحبا meeting is tomorrow", "مرحبا meeting i"), ("مرحبا how are you", "مرحبا how ")] {
            let shown = typed(text);
            let first = shown.iter().position(|rtl| !rtl).expect(text);
            assert_eq!(first, turns_at.chars().count() - 1, "{text}");
            assert!(shown[first..].iter().all(|rtl| !rtl), "{text}");
        }
    }

    #[test]
    fn quotations_need_a_surrounding_sentence() {
        for s in [
            "6\" מסך with HDMI",
            "הוא צה\"ל officer",
            "«the train just left»",
            "note “הוא בדרך",
        ] {
            assert_eq!(evidence(s, &word_tokens(s), 0.0).features.quote_frame, 0.0, "{s}");
        }
        let nested = "היא כתבה «please say “good luck” today»";
        assert_eq!(
            evidence(nested, &word_tokens(nested), 0.0).features.quote_frame,
            1.0
        );
    }

    #[test]
    fn matrix_language_beats_the_first_word() {
        for (text, rtl) in [
            ("Hey حبيبي كيف حالك؟", true),
            ("OK يلا نروح", true),
            ("Zoom ב-10, אל תאחרו", true),
            ("iPhone שלי נפל לי במים", true),
            ("محمد said he'll be late", false),
            ("שלום everyone, the meeting is at 10", false),
            ("I love the movie حبيبي", false),
            ("شغل الـ API على Windows ما اشتغل", true),
        ] {
            let p = paragraph_intent(text, 0.0);
            assert_eq!(p.rtl, rtl, "{text}: p_rtl={}", p.p_rtl);
        }
    }

    #[test]
    fn isolation_keeps_phrases_numbers_and_links_whole() {
        // An English phrase with inner punctuation inside Arabic is one LTR isolate; the final
        // "؟" stays outside.
        let iso = isolate_line("قلت له Hello, how are you ثم ذهب", true);
        assert_eq!(iso.text, "قلت له \u{2066}Hello, how are you\u{2069} ثم ذهب");
        // Sentence-final punctuation at the end stays the sentence's own.
        let iso = isolate_line("شفت فيلم Avengers!", true);
        assert_eq!(iso.text, "شفت فيلم \u{2066}Avengers\u{2069}!");
        // Phone numbers and times inside Hebrew.
        let iso = isolate_line("תתקשר ל +972 50 123 4567 ב 10:30", true);
        assert_eq!(
            iso.text,
            "תתקשר ל \u{2066}+972 50 123 4567\u{2069} ב \u{2066}10:30\u{2069}"
        );
        // A link inside Arabic; a hashtag isolated by its own letters.
        let iso = isolate_line("شوف https://hushpeer.app و #مرحبا", true);
        assert_eq!(
            iso.text,
            "شوف \u{2066}https://hushpeer.app\u{2069} و \u{2068}#مرحبا\u{2069}"
        );
        // An Arabic phrase inside English.
        let iso = isolate_line("He said مرحبا بكم to everyone", false);
        assert_eq!(iso.text, "He said \u{2067}مرحبا بكم\u{2069} to everyone");
        // Index mapping round-trips.
        for logical in 0..="He said مرحبا بكم to everyone".len() {
            if "He said مرحبا بكم to everyone".is_char_boundary(logical) {
                let d = iso.to_display(logical);
                assert_eq!(iso.to_logical(d), logical);
            }
        }
        // An Arabic comma after an English word stays with the Arabic sentence.
        let iso = isolate_line("على Zoom، والرابط", true);
        assert_eq!(iso.text, "على \u{2066}Zoom\u{2069}، والرابط");
        // A version number inside Arabic stays "v2.0".
        let iso = isolate_line("جرب v2.0 الحين", true);
        assert_eq!(iso.text, "جرب \u{2066}v2.0\u{2069} الحين");
        // Plain text is untouched.
        assert!(isolate_line("plain words only", false).is_plain());
    }

    #[test]
    fn a_sentence_of_its_own_keeps_its_last_mark() {
        let phrase = |text: &str, rtl: bool| {
            let shown = isolate_line(text, rtl).text;
            let from = shown.rfind(['\u{2066}', '\u{2067}']).unwrap() + 3;
            shown[from..shown.rfind('\u{2069}').unwrap()].to_string()
        };
        assert_eq!(phrase("سلام! How was your trip to Dubai?", true), "How was your trip to Dubai?");
        assert_eq!(phrase("تمام 👍 شكرا. See you at 8pm!! 😂", true), "See you at 8pm!!");
        assert_eq!(phrase("Hi John. كيف حالك؟", false), "كيف حالك؟");
        // The mark of an Arabic sentence that ends in English words, or one Arabic typed.
        assert_eq!(phrase("شفت ال new update?", true), "new update");
        assert_eq!(phrase("سلام! وصل ال new update?", true), "new update");
        assert_eq!(phrase("سلام! How was your trip؟", true), "How was your trip");
        assert_eq!(phrase("تمام. Ok!", true), "Ok");
    }

    #[test]
    fn rare_marks_need_a_complete_font() {
        // Genesis 1:1 with cantillation; plain niqqud does not need one.
        assert_eq!(needs_complete_marks("בְּרֵאשִׁ֖ית"), Some(CompleteMarks::Hebrew));
        assert_eq!(needs_complete_marks("שָׁלוֹם"), None);
        // Quranic small high marks; ordinary harakat and shadda do not need one.
        assert_eq!(needs_complete_marks("ٱلْعَٰلَمِينَ"), None);
        assert_eq!(needs_complete_marks("ۖ"), Some(CompleteMarks::Arabic));
        assert_eq!(needs_complete_marks("مَٰلِكِ\u{06DA}"), Some(CompleteMarks::Arabic));
        assert_eq!(needs_complete_marks("بِسْمِ ٱللَّهِ"), None);
    }

    #[test]
    fn normalisation_ignores_diacritics_and_alef_forms() {
        assert_eq!(normalize_rtl("إِلَى"), normalize_rtl("الي"));
        assert!(is_rtl_function("فِي"));
        assert!(is_rtl_function("אֶת") || is_rtl_function("את"));
    }

    /// Display text with the controls spelled out.
    fn shown(text: &str, rtl: bool) -> String {
        isolate_line(text, rtl)
            .text
            .replace(LRI, "<L>")
            .replace(RLI, "<R>")
            .replace(FSI, "<F>")
            .replace(PDI, "</>")
    }

    #[test]
    fn a_word_keeps_its_direction_around_an_insertion_of_the_other() {
        // "eb" with an Arabic word typed between its letters, in an Arabic sentence: the word
        // stays left to right (e, then the Arabic word, then b), the Arabic inside it right to
        // left.
        assert_eq!(shown("كتابة eعربيb سهل", true), "كتابة <L>e<R>عربي</>b</> سهل");
        // Digits: 123, then عدي, then 456 (the inner isolate keeps 456 an ordinary number).
        assert_eq!(shown("رقم 123عدي456 هنا", true), "رقم <L>123<R>عدي</>456</> هنا");
        assert_eq!(shown("23عدي456", true), "<L>23<R>عدي</>456</>");
        // An Arabic word with English typed into it, in an English sentence.
        assert_eq!(shown("the word عرebبي here", false), "the word <R>عر<L>eb</>بي</> here");
        // In a sentence of the word's own direction only the inner run is isolated.
        assert_eq!(shown("type eعربيb now", false), "type e<R>عربي</>b now");
        // Punctuation between the inserted letters stays with them; edge punctuation outside.
        assert_eq!(shown("(eعر-بيb)", true), "(<L>e<R>عر-بي</>b</>)");
    }

    #[test]
    fn a_framed_word_is_one_word_of_an_english_phrase() {
        // The phrase is not cut at the Arabic letters inside "eعربيb".
        assert_eq!(
            shown("قال hello eعربيb world ثم", true),
            "قال <L>hello e<R>عربي</>b world</> ثم"
        );
    }

    #[test]
    fn mixed_words_that_are_not_framed_are_unchanged() {
        // Different directions at the two ends: a prefix or suffix, not an insertion.
        for (text, rtl) in [("هذا عربيeb جيد", true), ("اشتريت الiPhone", true), ("Zoom ב-Zoom", true), ("عربي123", true)] {
            let frames = framed_words(&tokenize(text));
            assert!(frames.is_empty(), "{text}: {frames:?}");
            let _ = shown(text, rtl);
        }
    }

    #[test]
    fn offsets_map_through_nested_isolates() {
        for (text, rtl) in [("كتابة eعربيb سهل", true), ("رقم 123عدي456 هنا", true), ("قال hello eعربيb world ثم", true)] {
            let iso = isolate_line(text, rtl);
            let mut last = 0;
            for (i, _) in text.char_indices().chain(std::iter::once((text.len(), ' '))) {
                let d = iso.to_display(i);
                assert!(d >= last, "{text}: display offsets go backwards at {i}");
                assert!(iso.text.is_char_boundary(d));
                assert_eq!(iso.to_logical(d), i, "{text}: round trip at {i}");
                last = d;
            }
        }
    }

    #[test]
    fn numbers_stay_with_the_english_words_they_belong_to() {
        // Versions after a name, as the Unicode algorithm itself would join them.
        assert_eq!(shown("اشتريت iPhone 15 امس", true), "اشتريت <L>iPhone 15</> امس");
        assert_eq!(shown("على Windows 11 ما اشتغل", true), "على <L>Windows 11</> ما اشتغل");
        assert_eq!(shown("نسخة Python 3.12 جديدة", true), "نسخة <L>Python 3.12</> جديدة");
        assert_eq!(shown("קניתי iPhone 15 אתמול", true), "קניתי <L>iPhone 15</> אתמול");
        // A quantity before its unit.
        assert_eq!(shown("ارسل لي 5 GB بسرعة", true), "ارسل لي <L>5 GB</> بسرعة");
        assert_eq!(shown("المسافة 100 km تقريبا", true), "المسافة <L>100 km</> تقريبا");
        // Phone numbers are never split to join a word.
        assert_eq!(
            shown("رقمي +972 50 123 4567 الان", true),
            "رقمي <L>+972 50 123 4567</> الان"
        );
        assert_eq!(
            shown("WhatsApp +972 50 123 4567 الان", true),
            "<L>WhatsApp</> <L>+972 50 123 4567</> الان"
        );
        // In an English sentence, a number after an Arabic phrase reads with it.
        assert_eq!(shown("the verse سورة 5 says", false), "the verse <R>سورة 5</> says");
    }

    #[test]
    fn punctuation_after_a_foreign_phrase_belongs_to_the_line() {
        // What divides the sentence around the phrase stays the sentence's, as in plain Unicode.
        assert_eq!(shown("אכלתי pizza, והלכתי", true), "אכלתי <L>pizza</>, והלכתי");
        assert_eq!(shown("كلت pizza. وبعدين رحت", true), "كلت <L>pizza</>. وبعدين رحت");
        assert_eq!(shown("I ate فلافل, then left", false), "I ate <R>فلافل</>, then left");
        assert_eq!(shown("Thanks! תודה רבה", true), "<L>Thanks</>! תודה רבה");
        // The mark that ends a sentence of its own is that sentence's.
        assert_eq!(shown("How are you? أنا بخير", true), "<L>How are you?</> أنا بخير");
        assert_eq!(shown("قال: see you there! وراح", true), "قال: <L>see you there!</> وراح");
        assert_eq!(shown("he asked كيفك؟ and left", false), "he asked <R>كيفك؟</> and left");
        // So is the dot of an abbreviation, and the signs of a name.
        assert_eq!(shown("بكرا 3 p.m. عند سامي", true), "بكرا <L>3 p.m.</> عند سامي");
        assert_eq!(shown("شفت Dr. محمد", true), "شفت <L>Dr.</> محمد");
        assert_eq!(shown("بتعلم C++", true), "بتعلم <L>C++</>");
    }

    #[test]
    fn quotes_and_brackets_stay_around_what_they_hold() {
        assert_eq!(shown("השיר \"Hello\" יפה", true), "השיר \"<L>Hello</>\" יפה");
        assert_eq!(shown("הסרט \"Night Court\", ואז", true), "הסרט \"<L>Night Court</>\", ואז");
        assert_eq!(shown("سألني \"How are you?\" ورحت", true), "سألني \"<L>How are you?</>\" ورحت");
        assert_eq!(shown("(see you soon!) قال", true), "(<L>see you soon!</>) قال");
        // One that opens inside the phrase closes inside it.
        assert_eq!(shown("خدمة Service Platform (SDP) جديدة", true), "خدمة <L>Service Platform (SDP)</> جديدة");
        assert_eq!(shown("שמעתי What More (Remix)", true), "שמעתי <L>What More (Remix)</>");
        assert_eq!(shown("قال the \"new\" one", true), "قال <L>the \"new\" one</>");
        assert_eq!(shown("he said كلمة (سر) ok", false), "he said <R>كلمة (سر)</> ok");
    }

    #[test]
    fn a_number_joined_to_a_word_is_drawn_with_it() {
        for word in ["ב-10:30", "ל-20", "ב־10:30", "כ-₪20", "ב8", "الساعة-10:30"] {
            let drawn = shown(&format!("meet {word} ok"), false).replace("<L>", "").replacen("</> ok", " ok", 1);
            assert_eq!(drawn.replace("</>", ""), format!("meet <R>{word} ok"));
        }
        assert_eq!(shown("read الفصل 3-5 today", false), "read <R>الفصل <L>3-5</></> today");
        assert_eq!(shown("فيه CO₂ كثير", true), "فيه <L>CO₂</> كثير");
        assert_eq!(shown("from חיפה - 5 ok", false), "from <R>חיפה</> - 5 ok");
        // A time is no quantity: it belongs to the words before it.
        assert_eq!(shown("הפגישה ב-10:30 Zoom", true), "הפגישה ב-<L>10:30</> <L>Zoom</>");
        assert_eq!(shown("الاجتماع الساعة 10:30 Zoom meeting", true), "الاجتماع الساعة <L>10:30</> <L>Zoom meeting</>");
        assert_eq!(shown("نلتقي 10:30 PM على Zoom", true), "نلتقي <L>10:30 PM</> على <L>Zoom</>");
    }

    #[test]
    fn a_conjugated_verb_tells_whose_sentence_it_is() {
        for text in ["the wifi password غيرته", "my boss and my neighbour طلعوا قرايب", "George and Tony سكرتهم بتعقد", "the last episode נרדמתי באמצע"] {
            assert!(paragraph_intent(text, 0.0).rtl, "{text}");
        }
        // A noun does not, though it has the root of one.
        for text in ["I like صورتي in this one", "what a good فكرة that was", "my فندق has no pool"] {
            assert!(!paragraph_intent(text, 0.0).rtl, "{text}");
        }
    }

    #[test]
    fn a_lone_foreign_word_never_flips_a_paragraph() {
        // Typing "eb" (and an Arabic word inside it) into an Arabic sentence, letter by letter.
        for text in ["كتابة انجليزي e", "كتابة انجليزي eb", "كتابة انجليزي eع", "كتابة انجليزي eعديb"] {
            assert!(paragraph_intent(text, 0.0).rtl, "{text}");
        }
        // "e", "a", "I" are function words only next to other words of their language.
        assert!(!paragraph_intent("I think e la vita", 0.0).rtl);
    }

    /// The direction each paragraph is shown in while `sentence` is typed letter by letter, as
    /// the turns it takes: the direction, and what was written when it turned to it.
    fn typed(sentence: &str) -> Vec<(bool, &str)> {
        let mut turns: Vec<(bool, &str)> = Vec::new();
        for (i, c) in sentence.char_indices() {
            let state = &sentence[..i + c.len_utf8()];
            let read = |text: &str| paragraph_intent(text, 0.0);
            let shown = settled_direction(turns.last().map(|t| t.0), state, &read(state), read);
            if turns.last().is_none_or(|t| t.0 != shown) {
                turns.push((shown, state));
            }
        }
        turns
    }

    #[test]
    fn the_chat_decides_what_the_words_leave_open() {
        // As much as a chat ever says.
        let read = |text: &str| [0.76, -0.76].map(|chat| paragraph_intent(text, chat).rtl);
        // Two names of things side by side: either side is fair, and some follow the chat. (With the
        // weight of round 20 more did, and with them weakly worded sentences of the other language.)
        let open = ["صور old pictures", "old photos الجامعة", "ملف new project", "new project ملف", "عربي English",
            "Yasmin خليل", "good night تصبح على خير", "movie night فيلم", "اليوم local events", "happy birthday عيد ميلاد سعيد"];
        assert!(open.iter().filter(|text| read(text) == [true, false]).count() >= 3);
        // Whoever's sentence it plainly is, no chat turns it.
        for (text, rtl) in [
            ("I will send you the ملف tomorrow morning", false),
            ("can you call محمد when you arrive", false),
            ("بعتلك ال file على ال email امبارح", true),
            ("انا رايح عال meeting هلق", true),
        ] {
            assert_eq!(read(text), [rtl; 2], "{text}");
        }
        // What the person wrote here counts most, then what the others did; a little says little.
        let (mine, theirs) = (true, false);
        let chat = |messages: &[(bool, bool, usize)]| {
            prior_of_messages(messages.iter().flat_map(|&(mine, rtl, n)| std::iter::repeat_n((mine, rtl), n)))
        };
        assert_eq!(chat(&[]), 0.0);
        let (others, everyone) = (chat(&[(theirs, true, 30)]), chat(&[(mine, true, 15), (theirs, true, 15)]));
        assert!((0.3..0.4).contains(&others) && (0.7..0.8).contains(&everyone), "{others} {everyone}");
        assert!((0.0..0.15).contains(&chat(&[(theirs, true, 1)])));
        // Each keeps to their own language, whoever wrote last.
        assert!(chat(&[(mine, true, 15), (theirs, false, 15)]) > 0.4);
        assert!(chat(&[(theirs, false, 15), (mine, true, 15)]) > 0.4);
        // Every message in the other language counts at once: after three the chat says nothing, after
        // four it has turned.
        let after = [0, 1, 2, 3, 4].map(|n| chat(&[(mine, false, n), (mine, true, 15)]));
        assert!(after.is_sorted_by(|a, b| a > b) && after[3].abs() < 0.05 && after[4] < 0.0, "{after:?}");
        // One line is the whole message: it is read once, not again with itself for company.
        let text = "صور old pictures";
        assert_eq!(message_intents(text, 0.0), vec![paragraph_intent(text, 0.0)]);
    }

    #[test]
    fn a_line_that_was_sent_before_is_written_the_same_way() {
        let mut sent = SentLines::default();
        // The newest first.
        sent.remember("\u{200f}movie night فيلم");
        sent.remember("\u{200e}Movie night فيلم\nplain English\n\u{200e}the \u{2067}ملف\u{2069}  is here\n\u{200f}كلمات فقط");
        sent.remember("this carries no mark الجامعة");
        for (written, direction) in [
            ("movie night", None),            // one direction only: its letters say
            ("movie night في", None),         // two letters may become anything
            ("movie night فيل", Some(true)),  // the newest line that begins so
            ("Movie  night فيلم", Some(true)),
            ("movie night فيلم ", None),      // it goes on: another line
            ("movie night فيلم tomorrow", None),
            ("the ملف", Some(false)),
            ("the ملف is", Some(false)),
            ("this carries no mark الجامعة", None),
        ] {
            assert_eq!(sent.direction(written), direction, "{written}");
        }
        // A line that ends in a short word is known when it is all there.
        sent = SentLines::default();
        sent.remember("\u{200f}see you يا");
        assert_eq!((sent.direction("see you ي"), sent.direction("see you يا")), (None, Some(true)));
        assert_eq!(SentLines::default().direction("movie night فيلم"), None);
        // Turned back since: the newest counts, though it needed no mark.
        sent = SentLines::default();
        sent.remember("send me the ملف");
        sent.remember("\u{200f}send me the ملف");
        assert_eq!(sent.direction("send me the ملف"), None);
    }

    #[test]
    fn the_first_letters_of_a_word_do_not_turn_a_line() {
        let read = |rtl: bool, sure: f32| {
            let p = if rtl { sure } else { 1.0 - sure };
            ParagraphIntent { rtl, p_rtl: p, p_rtl_so_far: p, source: DirectionSource::Model }
        };
        // A line shown left to right; the text reads right to left, and so sure; before its last word
        // it read so.
        let turns = |text: &str, sure: f32, before: ParagraphIntent| settled_direction(Some(false), text, &read(true, sure), |_| before);
        let (against, leaning) = (read(false, 0.9), read(true, 0.55));
        assert!(!turns("the report ال", 0.75, against), "two letters may become anything");
        assert!(turns("the report الم", 0.75, against), "three are a word");
        assert!(turns("the report ال ", 0.75, against), "a space ends the word");
        assert!(turns("the report ال", 0.75, leaning), "the words before leaned there already");
        assert!(turns("the report ال", 0.85, against), "nothing else can come of it");
        assert!(!turns("the report اَلَ", 0.75, against), "marks on letters are no letters");
        assert!(!turns("the report الم", 0.65, leaning), "not sure enough");
        // Before the last word there were letters of one direction only: that is no reading.
        assert!(!turns("the report ال", 0.75, ParagraphIntent::certain(true, DirectionSource::Uniform)));
    }

    #[test]
    fn a_line_does_not_turn_back_and_forth_while_it_is_typed() {
        // Written in the language it opens with: words of the other language never turn it.
        for (sentence, rtl) in [
            ("كتابة انجليزي eعديb hello world", true),
            ("قال لي hello how are you ثم ذهب", true),
            ("أنا رايح the meeting بكرة", true),
            ("אני בדרך to the airport עכשיו", true),
            ("I wrote كتابة عربي today in class", false),
            ("Please send me الملف الجديد", false),
            // What stands in brackets is not the sentence, closed or not.
            ("Our neighbour (Arabic: أمل سعد غريب) is a writer", false),
            ("رحنا على المطعم (the new one next to the bank) وكان حلو", true),
        ] {
            let turns = typed(sentence);
            assert!(turns.len() == 1 && turns[0].0 == rtl, "{sentence}: {turns:?}");
        }
        // Opened with a word of the other language: it turns once.
        for (sentence, rtl) in [
            ("Hey حبيبي كيف حالك اليوم", true),
            ("the weather اليوم مرة حلو", true),
            ("يا جماعة the food is ready", false),
            ("שלום everyone, the meeting is at 10", false),
        ] {
            let turns = typed(sentence);
            assert!(turns.len() == 2 && turns[1].0 == rtl, "{sentence}: {turns:?}");
        }
        // What someone said stays part of the sentence that reports it, however long it is.
        assert!(typed("قال لي hello how are you doing tonight my friend").last().unwrap().0);
        // A chat in the other language does not hold a sentence that opens with its words.
        for (sentence, rtl) in [
            ("Sara and Omar جايين معنا الليلة", true),
            ("my new phone خربان من امبارح", true),
            ("سلام! How was your trip to Dubai?", false),
            ("خالي sent us tickets for the concert", false),
        ] {
            let mut shown = vec![None];
            for (i, c) in sentence.char_indices() {
                let state = &sentence[..i + c.len_utf8()];
                shown = settled_directions(&MODEL, state, if rtl { -1.0 } else { 1.0 }, &shown, None).into_iter().map(Some).collect();
            }
            assert_eq!(shown, [Some(rtl)], "{sentence}");
        }
        // Most of it in the other language after all: it has become English.
        assert!(!typed("يعني بصراحة I really think we should leave early tonight").last().unwrap().0);
    }

    #[test]
    fn paragraphs_keep_the_direction_they_were_shown_in_through_edits() {
        let shown = [true, false, true];
        let some = |v: &[bool]| v.iter().map(|&d| Some(d)).collect::<Vec<_>>();
        assert_eq!(directions_after_edit(&shown, 1, 3), some(&shown));
        // A line break typed in the second paragraph: its second half is new.
        assert_eq!(directions_after_edit(&shown, 1, 4), vec![Some(true), Some(false), None, Some(true)]);
        // The last two joined, and everything replaced by one paragraph.
        assert_eq!(directions_after_edit(&shown, 1, 2), some(&[true, false]));
        assert_eq!(directions_after_edit(&shown, 0, 1), some(&[true]));
        assert_eq!(directions_after_edit(&[], 0, 2), vec![None, None]);
        assert_eq!(settled_directions(&MODEL, "hello again\nمرحبا", 0.0, &[None, None], None), vec![false, true]);
    }

    /// What a reader sees, left to right, when an engine that follows the Unicode Bidirectional
    /// Algorithm (here `unicode-bidi`) draws `display` in a paragraph of direction `rtl`; with
    /// `isolates: false`, as drawn by an engine that ignores isolates (DirectWrite).
    fn seen(display: &str, rtl: bool, isolates: bool) -> String {
        let shown: String = if isolates {
            display.to_string()
        } else {
            display.chars().filter(|c| !matches!(c, '\u{2066}'..='\u{2069}')).collect()
        };
        let info = BidiInfo::new(&shown, Some(if rtl { Level::rtl() } else { Level::ltr() }));
        let Some(para) = info.paragraphs.first() else {
            return String::new();
        };
        info.reorder_line(para, para.range.clone())
            .chars()
            .filter(|&c| !is_explicit_formatting(c) && !matches!(c, LRM | RLM | WORD_JOINER))
            .collect()
    }

    /// Lines of every kind the display handles, each with every typing state (word prefix).
    fn display_corpus() -> Vec<String> {
        let mut texts: Vec<String> = crate::intent_corpus::LABELLED.iter().map(|(t, _)| t.to_string()).collect();
        texts.extend(
            [
                "كتابة عربي وانجليزي eعديb", "كتابة انجليزي eعديb hello world", "123عدي456",
                "عندي iPhone 15 جديد", "اشتريت Windows 11 و 5 GB", "the verse سورة 5 says", "e-عر-بي-b",
                "عرebبي", "שלום ב-Zoom מחר ב-10:30", "رابط https://example.com/a?b=1 هنا", "@محمد قال hi",
                "#يلا go", "hello عربي world", "مرحبا (hello) 😀 كيف", "price: 5,000 ريال", "eعديb",
                "test 1-2-3 تجربة", "👨‍👩‍👧 عائلتي and me 🇸🇦", "مَرْحَبًا Hello, world! كيف حالك؟",
                "\u{200F}محمد said he'll be late", "a\u{2067}b\u{2069}c عربي",
            ]
            .iter()
            .map(|s| s.to_string()),
        );
        let mut out = Vec::new();
        for t in texts {
            let words: Vec<&str> = t.split(' ').collect();
            for n in 1..=words.len() {
                out.push(words[..n].join(" "));
            }
        }
        out
    }

    #[test]
    fn pinned_lines_read_the_same_as_isolated_ones_on_any_engine() {
        let mut lines = 0;
        for text in display_corpus() {
            for rtl in [true, false] {
                // The islands grammar infers are part of how the line should read.
                let islands = crate::bidi_islands::line_islands(&text, rtl, &[], None);
                let isolated = crate::bidi_islands::isolate_with_islands(&text, rtl, &islands);
                let pinned = display_line(&text, rtl);
                // No isolate is left for an engine to ignore ...
                assert!(!pinned.text.contains(|c| matches!(c, '\u{2066}'..='\u{2069}')), "{text:?}");
                // ... and the line reads as the isolates say, whether or not isolates are followed.
                let intended = seen(&isolated.text, rtl, true);
                assert_eq!(seen(&pinned.text, rtl, true), intended, "{text:?} rtl={rtl}");
                assert_eq!(seen(&pinned.text, rtl, false), intended, "{text:?} rtl={rtl}");
                // Every offset of the text maps there and back.
                for (i, _) in text.char_indices() {
                    let d = pinned.to_display(i);
                    assert_eq!(pinned.to_logical(d), i, "{text:?} at {i}");
                    assert_eq!(pinned.text[d..].chars().next(), text[i..].chars().next().map(|c| if is_explicit_formatting(c) { WORD_JOINER } else { c }));
                }
                lines += 1;
            }
        }
        println!("{lines} lines read the same pinned and isolated");
        assert!(lines > 900, "{lines}");
    }

    #[test]
    fn a_paragraph_without_a_word_takes_the_side_of_the_language_being_typed() {
        let at = |paragraph, rtl, sure| Some(NextLetter { paragraph, rtl, sure });
        for text in ["", "7", "(", "12:30 ", "1. ", "@", "👍 "] {
            for rtl in [true, false] {
                for prior in [-1.0, 0.0, 1.0] {
                    assert_eq!(settled_directions(&MODEL, text, prior, &[Some(!rtl)], at(0, rtl, true)), [rtl], "{text:?}");
                }
            }
        }
        // A word says it itself, whatever the keyboard.
        assert_eq!(settled_directions(&MODEL, "مرحبا", 0.0, &[None], at(0, false, true)), [true]);
        assert_eq!(settled_directions(&MODEL, "hello", 0.0, &[None], at(0, true, true)), [false]);
        // A new line of an English message, begun with the Arabic keyboard; the lines the caret
        // left stay where they were.
        assert_eq!(settled_directions(&MODEL, "hello there\n", 0.0, &[Some(false), None], at(1, true, true)), [false, true]);
        assert_eq!(settled_directions(&MODEL, "7\n", 0.0, &[Some(true), None], at(1, true, true)), [true, true]);
        // Without a keyboard that says its language they go with the message, as before.
        assert_eq!(settled_directions(&MODEL, "1)\nمرحبا", 0.0, &[Some(false), None], at(1, true, false)), [true, true]);
        assert_eq!(settled_directions(&MODEL, "7", 1.0, &[None], None), [true]);
    }

    #[test]
    fn a_phone_number_reads_one_way_and_a_span_of_time_two() {
        for text in ["", "7", "+962 79 555 1234", "555-1234", "1/2/2026", "2+2=4", "10-20", "🎉🎉", "👨‍👩‍👧"] {
            assert!(!reads_two_ways(text), "{text:?}");
        }
        for text in ["12:30 - 14:00", "(3) 7", "@sam @lee", "👍🎉"] {
            assert!(reads_two_ways(text), "{text:?}");
        }
    }

    #[test]
    fn an_insertion_inside_a_word_reads_in_order_on_every_engine() {
        // The owner's line on Windows: "b عدي e" because DirectWrite ignores isolates.
        let text = "كتابة عربي وانجليزي eعديb";
        let order = |seen: &str| {
            let at = |c: char| seen.find(c).unwrap_or(usize::MAX);
            (at('e'), at('ع'), at('b'))
        };
        let (e, ain, b) = order(&seen(&isolate_line(text, true).text, true, false));
        assert!(b < ain && ain < e, "the isolates alone, without isolate support: b, the word, e");
        let pinned = display_line(text, true);
        for isolates in [true, false] {
            let (e, ain, b) = order(&seen(&pinned.text, true, isolates));
            assert!(e < ain && ain < b, "pinned: e, the word, b (isolates followed: {isolates})");
        }
        // Numbers and names likewise.
        let seen_line = seen(&display_line("عندي iPhone 15 جديد", true).text, true, false);
        assert!(seen_line.contains("iPhone 15"), "{seen_line}");
        let seen_line = seen(&display_line("123عدي456", false).text, false, false);
        assert!(seen_line.starts_with("123") && seen_line.ends_with("456"), "{seen_line}");
    }

    #[test]
    fn a_line_of_one_direction_is_left_alone() {
        assert!(display_line("مرحبا بكم", true).is_plain());
        assert!(display_line("hello there", false).is_plain());
        // Its first letter would give the other direction: only the paragraph's mark.
        let marked = display_line("😀 😂", true);
        assert_eq!(marked.text, "\u{200F}😀 😂");
        assert_eq!(marked.to_logical(marked.to_display(0)), 0);
    }

    #[test]
    fn greetings_vocatives_and_names_do_not_decide() {
        // The opening says nothing about the language the rest is in.
        for (text, rtl) in [
            ("يا جماعة the food is ready", false),
            ("إن شاء الله we will win the game", false),
            ("מזל טוב on your wedding!", false),
            ("שבת שלום to all my friends", false),
            ("Good morning يا جماعة، كيف الحال؟", true),
            ("Google Drive مليان، لازم أمسح ملفات", true),
            ("Hello everyone الحفلة الليلة الساعة ثمانية", true),
        ] {
            assert_eq!(paragraph_intent(text, 0.0).rtl, rtl, "{text}");
        }
    }

    #[test]
    fn a_leading_direction_mark_decides() {
        assert!(paragraph_intent("\u{200F}hello world مرحبا", 0.0).rtl);
        assert!(!paragraph_intent("\u{200E}مرحبا بكم hello", 0.0).rtl);
        assert_eq!(paragraph_intent("\u{200F}hello", 0.0).source, DirectionSource::Explicit);
        let intents = message_intents("\u{200F}hello world\nhow are you", 0.0);
        assert!(intents[0].rtl && !intents[1].rtl);
    }
}
