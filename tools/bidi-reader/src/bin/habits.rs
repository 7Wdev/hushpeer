//! What sending messages does to a person's own direction model (`bidi_learn`).
//!
//!     habits SENT PEOPLE TEXTS...
//!
//! Each line of TEXTS is a kind, 1 for right to left, and a message; those with letters of one
//! direction only and those of 160 letters or more are left out. A made-up person types and sends SENT
//! messages of their kind and never touches the direction, then types 100 others of that kind. It
//! prints, for all PEOPLE together, how many of those end in the right direction, how often their lines
//! turned (also when they had to), and how many are right when read as a whole: with the shared model, and with their own.

use hushpeer_core::bidi_intent::{
    MODEL, Model, mixed_features, paragraph_intent_with, settled_directions, strong_direction,
};
use hushpeer_core::bidi_learn::Personal;

type Text = (bool, String);

/// Whose messages: the direction they are in and that of their first letter, and what the chat says
/// (0.5: one of the first direction, -0.5: of the second; without either, one after the other).
type Kind = (&'static str, Option<f32>, fn(bool, bool) -> bool);

const KINDS: [Kind; 5] = [
    ("everything", None, |_, _| true),
    (
        "begins left, writes right to left",
        Some(0.5),
        |rtl, first| rtl && !first,
    ),
    (
        "begins right, writes left to right",
        Some(-0.5),
        |rtl, first| !rtl && first,
    ),
    ("writes right to left", Some(0.5), |rtl, _| rtl),
    ("writes left to right", Some(-0.5), |rtl, _| !rtl),
];

const TYPED: usize = 100;

/// `text` typed letter by letter: the direction it ends in, and how often the line turned.
fn typed(model: &Model, text: &str, chat: f32) -> (bool, usize) {
    let (mut shown, mut turns) = (None, 0);
    for (i, c) in text.char_indices() {
        let now = settled_directions(model, &text[..i + c.len_utf8()], chat, &[shown], None)[0];
        turns += usize::from(shown.is_some_and(|s| s != now));
        shown = Some(now);
    }
    (shown.unwrap_or(false), turns)
}

fn score(model: &Model, texts: &[&Text], chat: f32) -> [usize; 3] {
    texts
        .iter()
        .fold([0; 3], |[ends, turned, read], (rtl, text)| {
            let (end, turns) = typed(model, text, chat);
            let whole = paragraph_intent_with(model, text, chat).rtl;
            [
                ends + usize::from(end == *rtl),
                turned + turns,
                read + usize::from(whole == *rtl),
            ]
        })
}

/// One person: their messages are drawn with replacement, those sent from one half of the texts and
/// those typed afterwards from the other.
fn person(number: usize, sent: usize, own: &[&Text], chat: f32) -> [[usize; 3]; 2] {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64.wrapping_mul(number as u64 + 1);
    let mut pick = |odd: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        own[(seed % (own.len() as u64 / 2)) as usize * 2 + odd]
    };
    let mut personal = Personal::new();
    for _ in 0..sent {
        let (_, text) = pick(0);
        let (shown, _) = typed(&personal.model(), text, chat);
        personal.learn_sent(text, chat, shown);
    }
    let others: Vec<&Text> = (0..TYPED).map(|_| pick(1)).collect();
    [
        score(&MODEL, &others, chat),
        score(&personal.model(), &others, chat),
    ]
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut number = || {
        args.next()
            .and_then(|n| n.parse::<usize>().ok())
            .expect("habits SENT PEOPLE TEXTS...")
    };
    let (sent, people) = (number(), number());
    let mut texts: Vec<Text> = Vec::new();
    for file in args {
        for line in std::fs::read_to_string(file)
            .expect("a file of texts")
            .lines()
        {
            let mut cells = line.splitn(3, '\t').skip(1);
            let (Some(rtl), Some(text)) = (cells.next(), cells.next()) else {
                continue;
            };
            if mixed_features(text, 0.0).is_some() && text.chars().count() < 160 {
                texts.push((rtl == "1", text.to_string()));
            }
        }
    }
    println!(
        "{:<36}{:>7}{:>8}{:>8}{:>8}{:>8}{:>8}{:>8}",
        "", "", "shared", "", "", "after", sent, "sent"
    );
    println!(
        "{:<36}{:>7}{:>8}{:>8}{:>8}{:>8}{:>8}{:>8}",
        "messages", "of", "end ok", "turns", "read ok", "end ok", "turns", "read ok"
    );
    for (name, chat, kind) in KINDS {
        let begins = |text: &str| text.chars().find_map(strong_direction) == Some(true);
        let own: Vec<&Text> = texts
            .iter()
            .filter(|(rtl, text)| kind(*rtl, begins(text)))
            .collect();
        if own.len() < 2 {
            continue;
        }
        let one = |n: usize| {
            person(
                n,
                sent,
                &own,
                chat.unwrap_or(if n % 2 == 0 { 0.5 } else { -0.5 }),
            )
        };
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
        let all: Vec<[[usize; 3]; 2]> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..workers)
                .map(|w| {
                    scope.spawn(move || (w..people).step_by(workers).map(one).collect::<Vec<_>>())
                })
                .collect();
            handles
                .into_iter()
                .flat_map(|h| h.join().expect("a person's messages"))
                .collect()
        });
        let sum = |model: usize, what: usize| all.iter().map(|p| p[model][what]).sum::<usize>();
        print!("{name:<36}{:>7}", people * TYPED);
        for model in 0..2 {
            print!(
                "{:>8}{:>8}{:>8}",
                sum(model, 0),
                sum(model, 1),
                sum(model, 2)
            );
        }
        println!("   ({} different ones)", own.len());
    }
}
