//! Reads messages the ways that have been published, and Hushpeer's.
//!
//! ```text
//! ways TEXTS.tsv
//! ```
//!
//! Each line of TEXTS is a kind, 1 for right to left, and a message. Prints the names of the ways,
//! then for each line its kind and a 1 or 0 for each way: right or wrong.

use hushpeer_core::bidi_intent::paragraph_intent;
use unicode_bidi::{BidiClass, bidi_class};

/// `Some(true)` for a letter written from right to left, `None` for what is no letter.
fn direction(c: char) -> Option<bool> {
    match bidi_class(c) {
        BidiClass::L => Some(false),
        BidiClass::R | BidiClass::AL => Some(true),
        _ => None,
    }
}

/// The first letter: UAX #9 (P2 and P3), `dir="auto"` of HTML, `FIRSTSTRONG_LTR` of Android.
fn first(text: &str) -> bool {
    text.chars().find_map(direction).unwrap_or(false)
}

/// `goog.i18n.bidi.estimateDirection` of Google's Closure Library:
/// more than 40 % of the words begin right to left.
fn closure(text: &str) -> bool {
    let (mut rtl, mut all) = (0, 0);
    for word in text.split_whitespace() {
        if first(word) {
            rtl += 1;
            all += 1;
        } else if !word.starts_with("http://") && !word.starts_with("https://") {
            all += i32::from(word.chars().any(|c| direction(c) == Some(false)));
        }
    }
    all > 0 && f64::from(rtl) / f64::from(all) > 0.4
}

/// More than `share` of the letters, names, hashtags and links aside.
fn letters(text: &str, share: f64) -> bool {
    let words = text
        .split_whitespace()
        .filter(|w| !w.starts_with(['@', '#']) && !w.contains("://"));
    let (mut rtl, mut all) = (0.0, 0.0);
    for d in words.flat_map(str::chars).filter_map(direction) {
        all += 1.0;
        rtl += f64::from(u8::from(d));
    }
    all > 0.0 && rtl / all > share
}

/// Most words, by their first letter; the first letter of all when there are as many of each.
fn words(text: &str) -> bool {
    let of = |rtl| {
        text.split_whitespace()
            .filter(|w| w.chars().find_map(direction) == Some(rtl))
            .count()
    };
    let (rtl, ltr) = (of(true), of(false));
    if rtl == ltr { first(text) } else { rtl > ltr }
}

type Way = (&'static str, fn(&str) -> bool);

const WAYS: [Way; 8] = [
    ("Hushpeer", |t| paragraph_intent(t, 0.0).rtl),
    ("first letter (Unicode, HTML, Android)", first),
    ("40 % of the words (Closure)", closure),
    ("most words", words),
    ("most letters", |t| letters(t, 0.5)),
    ("30 % of the letters (Twitter)", |t| letters(t, 0.3)),
    ("any right-to-left letter (Android ANYRTL)", |t| {
        t.chars().any(|c| direction(c) == Some(true))
    }),
    ("last letter", |t| {
        t.chars().rev().find_map(direction).unwrap_or(false)
    }),
];

fn main() {
    let path = std::env::args().nth(1).expect("ways TEXTS.tsv");
    println!("{}", WAYS.map(|w| w.0).join("\t"));
    for line in std::fs::read_to_string(path).expect("TEXTS.tsv").lines() {
        let mut part = line.splitn(3, '\t');
        let (Some(kind), Some(rtl), Some(text)) = (part.next(), part.next(), part.next()) else {
            continue;
        };
        println!(
            "{kind}\t{}",
            WAYS.map(|w| if w.1(text) == (rtl == "1") { "1" } else { "0" })
                .concat()
        );
    }
}
