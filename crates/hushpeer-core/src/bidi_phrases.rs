//! Phrases that say nothing about the language of the sentence they stand in, and the one that
//! says it best (`docs/ui/bidi-intent.md`, section 1, round 18).
//!
//! The matrix language of a message ([`crate::bidi_intent`]) is told by its grammatical words.
//! Some come along with a phrase of the other language, though: "العرس on the 25th of May" is an
//! Arabic sentence with an English date in it, "اغنية Someone Like You" has the title of a song.
//! And some words only look like grammar: "am" in "six am", "may" in "of May".
//!
//! An order says most: whoever begins with "delete" writes English, whatever is to be deleted.

use crate::bidi_intent::{grammar_of, normalize_rtl};
use std::collections::HashMap;
use std::sync::OnceLock;

/// What a word can be in a phrase of its own language.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct PhraseWord {
    /// Of a time, a date or an amount ("tonight", "May", "dollars"); a number is one too.
    time: bool,
    number: bool,
    /// Stands between such words, or before a time ("at", "of", "next").
    link: bool,
    /// Before a time of day, so that the number after it needs nothing more ("at nine").
    clock: bool,
    /// Gives an order.
    order: Order,
}

impl PhraseWord {
    pub(crate) fn is_time(self) -> bool {
        self.time
    }
    pub(crate) fn is_number(self) -> bool {
        self.number
    }
    pub(crate) fn is_link(self) -> bool {
        self.link
    }
    pub(crate) fn orders(self) -> bool {
        self.order == Order::Yes
    }
    pub(crate) fn orders_or_is_a_noun(self) -> bool {
        self.order == Order::Noun
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Order {
    #[default]
    No,
    /// "delete": no everyday noun.
    Yes,
    /// "call": a noun as well.
    Noun,
}

const LTR_TIME: &[&str] = &[
    "am", "pm", "a.m", "p.m", "o'clock", "oclock", "today", "tonight", "tomorrow", "tmrw", "yesterday", "morning",
    "evening", "afternoon", "noon", "midnight", "night", "weekend", "week", "weeks", "month", "months", "year", "years",
    "day", "days", "hour", "hours", "hrs", "minute", "minutes", "min", "mins", "second", "seconds", "sec", "monday",
    "tuesday", "wednesday", "thursday", "friday", "saturday", "sunday", "mon", "tue", "wed", "thu", "fri", "sat", "sun",
    "january", "february", "march", "april", "may", "june", "july", "august", "september", "october", "november",
    "december", "jan", "feb", "mar", "apr", "jun", "jul", "aug", "sep", "sept", "oct", "nov", "dec", "dollar", "dollars",
    "usd", "euro", "euros", "eur", "pound", "pounds", "gbp", "jod", "aed", "sar", "egp", "ils", "nis", "percent", "km",
    "kg", "kilo", "kilos", "meter", "meters",
];

const LTR_NUMBERS: &[&str] = &[
    "half", "quarter", "one", "two", "three", "four", "five", "six", "seven", "eight", "nine", "ten", "eleven", "twelve",
    "thirteen", "fourteen", "fifteen", "sixteen", "seventeen", "eighteen", "nineteen", "twenty", "thirty", "forty",
    "fifty", "sixty", "seventy", "eighty", "ninety", "hundred", "thousand", "million", "first", "third", "fourth",
    "fifth", "sixth", "seventh", "eighth", "ninth", "tenth", "eleventh", "twelfth", "thirteenth", "fourteenth",
    "fifteenth", "sixteenth", "seventeenth", "eighteenth", "nineteenth", "twentieth", "thirtieth", "st", "nd", "rd", "th",
];

const LTR_LINKS: &[&str] = &[
    "at", "on", "in", "of", "the", "and", "from", "to", "till", "until", "by", "around", "about", "for", "next", "last",
    "this", "every", "each", "before", "after", "between", "us", "or", "past", "early", "late", "per", "a", "an", "m", "p",
    "less", "than", "more", "only", "almost", "exactly", "within", "since", "now", "ago", "later",
];

const RTL_TIME: &[&str] = &[
    // Arabic
    "اليوم", "بكرا", "بكره", "غدا", "امبارح", "مبارح", "امس", "البارحه", "النهارده", "الليله", "الصبح", "الظهر", "العصر",
    "المغرب", "المسا", "المساء", "العشا", "الساعه", "ساعه", "ساعتين", "ساعات", "دقيقه", "دقايق", "دقائق", "يوم", "يومين",
    "ايام", "اسبوع", "الاسبوع", "اسبوعين", "شهر", "شهرين", "الشهر", "سنه", "سنتين", "السنه", "الاحد", "الاثنين",
    "الثلاثاء", "التلاتا", "الاربعاء", "الاربعا", "الخميس", "الجمعه", "السبت", "يناير", "فبراير", "مارس", "ابريل",
    "مايو", "يونيو", "يوليو", "اغسطس", "سبتمبر", "اكتوبر", "نوفمبر", "ديسمبر", "القادم", "القادمه", "الجاي", "الجايه",
    "الماضي", "صباحا", "مساء", "ليلا", "ظهرا", "دينار", "ليره", "ريال", "درهم", "جنيه", "دولار", "شيكل",
    // Hebrew
    "היום", "מחר", "אתמול", "הלילה", "הערב", "הבוקר", "בבוקר", "בערב", "בצהריים", "בלילה", "יום", "ימים", "שבוע",
    "שבועיים", "חודש", "שנה", "שעה", "שעתיים", "דקות", "דקה", "ראשון", "שני", "שלישי", "רביעי", "חמישי", "שישי", "שבת",
    "ינואר", "פברואר", "מרץ", "אפריל", "מאי", "יוני", "יולי", "אוגוסט", "ספטמבר", "אוקטובר", "נובמבר", "דצמבר", "הבא",
    "הבאה", "שעבר", "שקל", "שקלים", "דולר",
    // Persian and Urdu
    "امروز", "فردا", "دیروز", "امشب", "صبح", "ظهر", "عصر", "شب", "ساعت", "دقیقه", "روز", "هفته", "شنبه", "پنجشنبه", "دیگه",
    "تومن", "آج", "کل", "پرسوں", "رات", "دوپہر", "بجے", "گھنٹے", "منٹ", "دن", "ہفتہ", "ہفتے", "مہینہ", "روپے", "منگل", "بدھ",
    "جمعرات", "اتوار",
];

const RTL_NUMBERS: &[&str] = &[
    "واحد", "اثنين", "تنين", "ثلاثه", "تلاته", "اربعه", "خمسه", "سته", "سبعه", "ثمانيه", "تمانيه", "تسعه", "عشره", "אחת",
    "שתיים", "שלוש", "ארבע", "חמש", "שש", "שבע", "שמונה", "תשע", "עשר", "עשרה", "עשרים", "שלושים",
];

const RTL_LINKS: &[&str] = &[
    "في", "على", "ع", "من", "الى", "ل", "لل", "ب", "بعد", "قبل", "كل", "تقريبا", "حوالي", "و", "عند", "ב", "עד", "מ", "כל",
    "בעוד", "אחרי", "לפני", "ו", "در", "تا", "از", "هر", "کو", "تک", "سے", "پہلے", "ہر",
];

const CLOCK: &[&str] = &["at", "till", "until", "by", "before", "after", "around", "from", "الساعه", "ساعت", "בשעה", "ב", "ع"];

/// Small words joined to the front of an Arabic or Hebrew word.
const JOINED: &[&str] = &["وال", "بال", "لل", "ال", "و", "ب", "ل", "וה", "ה", "ב", "ל", "ו", "מ"];

/// Verbs in the form that gives an order (and "let's", "don't"), which are no everyday nouns.
const ORDERS: &[&str] = &[
    "send", "give", "tell", "bring", "buy", "get", "ask", "delete", "remove", "open", "close", "show", "remind", "add",
    "make", "take", "put", "find", "wake", "check", "cancel", "confirm", "define", "activate", "load", "contact", "skip",
    "continue", "resume", "repeat", "explain", "describe", "translate", "pronounce", "spell", "say", "write", "read", "sing",
    "listen", "watch", "enjoy", "remember", "forget", "imagine", "help", "pass", "hold", "carry", "throw", "keep", "lock",
    "unlock", "lower", "raise", "increase", "decrease", "reduce", "mute", "unmute", "pick", "grab", "drop", "leave", "stay",
    "visit", "join", "invite", "follow", "reply", "forward", "copy", "paste", "install", "uninstall", "restart", "fix",
    "clean", "wash", "cook", "eat", "drink", "try", "taste", "pay", "lend", "borrow", "sell", "choose", "select", "click",
    "press", "tap", "type", "submit", "attach", "fill", "sign", "finish", "complete", "schedule", "postpone", "search",
    "play", "stop", "start", "turn", "set", "save", "share", "let's", "lets", "let", "don't", "dont", "do", "go", "come",
    "meet", "wait", "look", "see", "use", "be", "please", "shuffle", "convert", "calculate", "compare", "donne", "envoie",
    "appelle", "manda", "dame", "gib",
];

/// Those that are nouns as well: an order only before a person or a thing with an article
/// ("call المدير", but "call مهم").
const NOUN_ORDERS: &[&str] = &[
    "call", "text", "email", "mail", "message", "order", "book", "post", "update", "download", "upload", "print", "charge",
    "block", "pin", "change", "return", "list", "report", "review", "test", "record", "plan", "drive", "ride", "walk", "run",
    "sleep", "cut", "mix", "act", "light", "flag", "alter", "refresh",
];

const KIN: &[&str] = &[
    "ابو", "ام", "ابوي", "امي", "ماما", "بابا", "اخوي", "اختي", "اخي", "جدو", "تيتا", "ستي", "سيدو", "سيدي", "عمو", "عمي",
    "عمتي", "خالتو", "خالتي", "خالي", "مرتي", "زوجتي", "جوزي", "زوجي", "ابني", "بنتي", "אמא", "אבא", "סבא", "סבתא", "אחי",
    "אחותי", "مامان", "داداش", "آبجی", "امی", "بھائی", "باجی",
];

/// Words of a title that need no capital.
const SMALL: &[&str] = &[
    "of", "the", "and", "in", "a", "an", "to", "on", "for", "at", "by", "from", "with", "or", "vs", "de", "la", "le", "les",
    "et", "du", "del", "el", "y", "von", "und", "der",
];

/// What `word` can be in a phrase, by the lists above.
pub(crate) fn phrase_word(word: &str, rtl: bool) -> PhraseWord {
    static KNOWN: OnceLock<HashMap<String, PhraseWord>> = OnceLock::new();
    let known = KNOWN.get_or_init(|| {
        let mut all: HashMap<String, PhraseWord> = HashMap::new();
        let mut put = |list: &[&str], set: fn(&mut PhraseWord)| {
            for w in list {
                set(all.entry(normalize_rtl(w)).or_default());
            }
        };
        put(LTR_TIME, |w| w.time = true);
        put(RTL_TIME, |w| w.time = true);
        put(LTR_NUMBERS, |w| (w.time, w.number) = (true, true));
        put(RTL_NUMBERS, |w| (w.time, w.number) = (true, true));
        put(LTR_LINKS, |w| w.link = true);
        put(RTL_LINKS, |w| w.link = true);
        put(CLOCK, |w| w.clock = true);
        put(NOUN_ORDERS, |w| w.order = Order::Noun);
        put(ORDERS, |w| w.order = Order::Yes);
        all
    });
    if !rtl {
        let w = word.to_lowercase().replace('’', "'");
        // "25th"
        let number = w.starts_with(|c: char| c.is_ascii_digit());
        return known.get(&w).copied().unwrap_or(PhraseWord { time: number, number, ..PhraseWord::default() });
    }
    let w = normalize_rtl(word);
    known.get(&w).copied().unwrap_or_else(|| {
        // "والخميس", "לחמש"
        JOINED
            .iter()
            .filter_map(|joined| w.strip_prefix(joined).filter(|rest| rest.chars().count() > 2))
            .find_map(|rest| known.get(rest).copied().filter(|w| w.time))
            .unwrap_or_default()
    })
}

/// Which of `words` (with their directions, in order) stand in a stretch of one direction that is
/// a time, a date, a number or an amount and nothing else: "at nine", "يوم الجمعة",
/// "20 us dollar". One that asks for the word after it is not: "two kilos of تفاح".
///
/// While the text is being written (`unfinished`: how many words at its end may still grow) a
/// phrase at the end that may become one is taken for one: "العرس on the ".
pub(crate) fn loose_words(words: &[(&str, bool)], unfinished: Option<usize>) -> Vec<bool> {
    let mut out = Vec::with_capacity(words.len());
    for run in words.chunk_by(|a, b| a.1 == b.1) {
        let last = out.len() + run.len() == words.len();
        let known = if last { run.len() - unfinished.unwrap_or(0).min(run.len()) } else { run.len() };
        let kinds = run[..known].iter().map(|&(w, rtl)| grammar_of(w, rtl).phrase);
        let (mut time, mut all, mut clock, mut end) = (false, known > 0, false, PhraseWord::default());
        for k in kinds {
            (time, all, clock, end) = (time || k.time, all && (k.time || k.link), clock || k.clock, k);
        }
        let hangs = !last && ((end.link && !end.time) || (end.number && !clock));
        let growing = last && unfinished.is_some();
        out.extend(std::iter::repeat_n(all && (time || growing) && !hangs, run.len()));
    }
    out
}

/// Which of `words` stand in a title: a stretch of left-to-right words, at least two of them with
/// a capital and all others small ones ("Someone Like You", "Game of Thrones").
pub(crate) fn title_words(words: &[(&str, bool)]) -> Vec<bool> {
    let capital = |w: &str| w.starts_with(|c: char| c.is_uppercase() || c.is_ascii_digit());
    let mut out = Vec::with_capacity(words.len());
    for run in words.chunk_by(|a, b| a.1 == b.1) {
        let title = !run[0].1
            && run.iter().filter(|w| capital(w.0) && w.0 != "I" && !w.0.starts_with("I'")).count() >= 2
            && run.iter().all(|w| capital(w.0) || SMALL.contains(&w.0));
        out.extend(std::iter::repeat_n(title, run.len()));
    }
    out
}

/// True when word `i` is spelled like a grammatical word and is another one: "am" in "six am",
/// "may" in "of May", "US" and "IT" in capitals.
pub(crate) fn another_word(words: &[(&str, bool)], i: usize) -> bool {
    let (word, rtl) = words[i];
    if rtl || !["am", "may", "us", "it", "who", "or", "is"].iter().any(|w| w.eq_ignore_ascii_case(word)) {
        return false;
    }
    let near = |k: Option<usize>| k.and_then(|k| words.get(k)).filter(|w| !w.1).map_or("", |w| w.0);
    let (before, after) = (near(i.checked_sub(1)), near(Some(i + 1)));
    let any = |w: &str, of: &[&str]| of.iter().any(|o| o.eq_ignore_ascii_case(w));
    let someone = ["i", "you", "he", "she", "it", "we", "they"];
    match word.to_ascii_lowercase().as_str() {
        "am" => !any(before, &["i"]) && !any(after, &["i"]),
        "may" => !any(before, &someone) && !any(before, &["this", "that", "there"]) && !any(after, &someone) && !any(after, &["be"]),
        "us" if any(after, &["dollar", "dollars"]) => true,
        _ => {
            // In capitals, where the words around it are not.
            let others = || words.iter().filter(|w| !w.1 && w.0.chars().count() > 1 && w.0 != word);
            word.chars().all(|c| c.is_uppercase())
                && (others().next().is_none() || others().any(|w| w.0.chars().all(|c| !c.is_uppercase())))
        }
    }
}

/// True when `words` (a message after its greeting, as far as it is known) begin with an order in
/// a left-to-right language: "delete الصورة", "call ابو محمد".
pub(crate) fn gives_order(words: &[(&str, bool)]) -> bool {
    let Some(&(first, false)) = words.first() else { return false };
    let next = words.get(1).copied();
    let capital = |w: &str| w.starts_with(char::is_uppercase);
    if capital(first) && next.is_some_and(|(w, rtl)| !rtl && capital(w)) {
        // "Play It Loud"
        return false;
    }
    match grammar_of(first, false).phrase.order {
        Order::No => false,
        Order::Yes => true,
        Order::Noun => next.is_some_and(|(w, rtl)| {
            static KNOWN: OnceLock<Vec<String>> = OnceLock::new();
            let n = normalize_rtl(w);
            !rtl || n.starts_with("ال") || w.starts_with('ה') || KNOWN.get_or_init(|| KIN.iter().map(|k| normalize_rtl(k)).collect()).contains(&n)
        }),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bidi_intent::paragraph_intent;

    fn words(text: &str) -> Vec<(&str, bool)> {
        let rtl = |w: &str| w.chars().find_map(crate::bidi_intent::strong_direction) == Some(true);
        text.split(' ').map(|w| (w, rtl(w))).collect()
    }

    fn marked(text: &str, marks: Vec<bool>) -> String {
        words(text).iter().zip(marks).filter(|(_, m)| *m).map(|(w, _)| w.0).collect::<Vec<_>>().join(" ")
    }

    #[test]
    fn times_dates_and_amounts_are_loose() {
        for (text, loose) in [
            ("العرس on the 25th of May", "on the 25th of May"),
            ("صحيني at seven am لو سمحت", "at seven am"),
            ("see you غدا", "غدا"),
            ("الاجرة twenty us dollars", "twenty us dollars"),
            ("meeting يوم الخميس", "يوم الخميس"),
            ("dinner at nine والخميس", "والخميس"),
            // Nothing but a preposition, or something else beside the time.
            ("حط the كتاب", ""),
            ("العرس on the beach tomorrow", ""),
            // These ask for the word after them.
            ("two kilos of تفاح", ""),
            ("بدي two قهوة", ""),
            ("كل the people", ""),
        ] {
            assert_eq!(marked(text, loose_words(&words(text), None)), loose, "{text}");
        }
        // Half a date, while it is written; not half a sentence, nor the first letters of a word.
        for (text, unfinished, loose) in [
            ("العرس on the", 0, "on the"),
            ("العرس on the tw", 1, "on the tw"),
            ("العرس on the beach", 0, ""),
            ("العرس h", 1, ""),
        ] {
            assert_eq!(marked(text, loose_words(&words(text), Some(unfinished))), loose, "{text}");
        }
    }

    #[test]
    fn titles_and_words_that_only_look_like_grammar() {
        assert_eq!(marked("اغنية Someone Like You", title_words(&words("اغنية Someone Like You"))), "Someone Like You");
        assert_eq!(marked("مسلسل Game of Thrones", title_words(&words("مسلسل Game of Thrones"))), "Game of Thrones");
        for text in ["قال I Know", "قال Let me go", "شو the plan", "بحب Pizza"] {
            assert!(!title_words(&words(text)).contains(&true), "{text}");
        }
        let another = |text: &str, i: usize| another_word(&words(text), i);
        assert!(another("طيارتي six am", 2) && another("عرسي in may", 2) && another("سعره us dollar", 1) && another("قسم IT", 1));
        assert!(!another("I am تعبان", 1) && !another("you may تروح", 1) && !another("tell us شو", 1) && !another("IT IS حلو", 0));
    }

    #[test]
    fn an_order_opens_an_english_sentence() {
        for text in ["delete الصورة", "call ابو محمد", "email المدير", "Send me الموقع", "let's go to وسط البلد"] {
            assert!(gives_order(&words(text)), "{text}");
        }
        for text in ["call مهم", "meeting المدير", "Play It Loud", "احذف the file", ""] {
            assert!(!gives_order(&words(text)), "{text}");
        }
    }

    #[test]
    fn short_messages_read_as_people_mean_them() {
        for (text, rtl) in [
            ("العرس on the 25th of May", true),
            ("הטיסה at 9 am", true),
            ("الغرفة رقم two hundred and five", true),
            ("اغنية Someone Like You", true),
            ("الاجرة 20 us dollar", true),
            ("المشكلة انه my boss is on vacation", true),
            ("كتبلي sorry I can't make it", true),
            ("delete الصورة please", false),
            ("call ابو محمد", false),
            // A time word beside a foreign thing is the sentence; beside a sentence it is not.
            ("meeting بكرا", true),
            ("lunch اليوم؟", true),
            ("party הערב", true),
            ("pick me up الساعة ٨", false),
            // "there" at the end is a place, before other words it begins a sentence.
            ("مرحبا يا صديقي there", true),
            ("مرحبا يا صديقي there is a party", false),
            ("two kilos of تفاح and some برتقال", false),
        ] {
            assert_eq!(paragraph_intent(text, 0.0).rtl, rtl, "{text}");
        }
    }
}
