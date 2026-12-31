//! What a person's own direction model (`bidi_learn`) becomes while they write.
//!
//!     habits SENT PEOPLE TEXTS...
//!
//! Each line of TEXTS is a kind, 1 for right to left, and a message; those with letters of one
//! direction only and those of 160 letters or more are left out. A made-up person types and sends SENT
//! messages of their kind and never touches the direction, then types 100 others of that kind. Then
//! they start again with the same messages, and turn every line that ends the wrong way with the
//! button. It prints, for all PEOPLE together, how many of the 100 end in the right direction: with the
//! shared model, with their own if they never touched it, and if they did; how often each turned a
//! line; and how many of the turned ones came out right when typed once more, in a hundred.

use hushpeer_core::bidi_intent::{MODEL, Model, mixed_features, settled_directions, strong_direction};
use hushpeer_core::bidi_learn::Personal;

type Text = (bool, String);

/// Whose messages: their direction and that of their first letter, what the chat says (0.5: right to
/// left, -0.5: left to right; without either, one person after the other), and whether they want every
/// line to go by its first letter.
type Kind = (&'static str, Option<f32>, fn(bool, bool) -> bool, bool);

const KINDS: [Kind; 6] = [
    ("everything", None, |_, _| true, false),
    ("begins left, writes right to left", Some(0.5), |rtl, first| rtl && !first, false),
    ("begins right, writes left to right", Some(-0.5), |rtl, first| !rtl && first, false),
    ("writes right to left", Some(0.5), |rtl, _| rtl, false),
    ("writes left to right", Some(-0.5), |rtl, _| !rtl, false),
    ("everything, wants the first letter's", None, |_, _| true, true),
];

const TYPED: usize = 100;

/// `text` typed letter by letter: the direction it ends in.
fn typed(model: &Model, text: &str, chat: f32) -> bool {
    let mut shown = None;
    for (i, c) in text.char_indices() {
        shown = settled_directions(model, &text[..i + c.len_utf8()], chat, &[shown], None).first().copied();
    }
    shown.unwrap_or(false)
}

fn begins(text: &str) -> bool {
    text.chars().find_map(strong_direction) == Some(true)
}

/// What came of one person: right endings with the shared model, with their own if they never touched
/// the direction and if they did; lines they turned, and those right when typed again.
fn person(number: usize, sent: usize, own: &[&Text], chat: f32, by_first: bool) -> [usize; 5] {
    let mut seed = 0x9e37_79b9_7f4a_7c15u64.wrapping_mul(number as u64 + 1);
    // Drawn with replacement, what is sent from one half of the texts and what is typed from the other.
    let mut pick = |odd: usize| {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        own[(seed % (own.len() as u64 / 2)) as usize * 2 + odd]
    };
    let wanted = |(rtl, text): &Text| if by_first { begins(text) } else { *rtl };
    let sent: Vec<&Text> = (0..sent).map(|_| pick(0)).collect();
    let others: Vec<&Text> = (0..TYPED).map(|_| pick(1)).collect();
    let right = |model: &Model| others.iter().filter(|text| typed(model, &text.1, chat) == wanted(text)).count();

    let (mut left_alone, mut turned) = (Personal::new(), Personal::new());
    let (mut presses, mut again) = (0, 0);
    for text in sent {
        left_alone.learn_sent(&text.1, chat, typed(&left_alone.model(), &text.1, chat));
        if typed(&turned.model(), &text.1, chat) == wanted(text) {
            turned.learn_sent(&text.1, chat, wanted(text));
        } else {
            turned.learn_correction(&text.1, chat, wanted(text));
            presses += 1;
            again += usize::from(typed(&turned.model(), &text.1, chat) == wanted(text));
        }
    }
    [right(&MODEL), right(&left_alone.model()), right(&turned.model()), presses, again]
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut number = || args.next().and_then(|n| n.parse::<usize>().ok()).expect("habits SENT PEOPLE TEXTS...");
    let (sent, people) = (number(), number());
    let mut texts: Vec<Text> = Vec::new();
    for file in args {
        for line in std::fs::read_to_string(file).expect("a file of texts").lines() {
            let mut cells = line.splitn(3, '\t').skip(1);
            let (Some(rtl), Some(text)) = (cells.next(), cells.next()) else { continue };
            if mixed_features(text, 0.0).is_some() && text.chars().count() < 160 {
                texts.push((rtl == "1", text.to_string()));
            }
        }
    }
    println!("Lines that end right, after {sent} messages sent");
    println!(
        "{:<38}{:>6}{:>8}{:>12}{:>9}{:>9}{:>9}",
        "messages", "of", "shared", "left alone", "turned", "presses", "again %"
    );
    for (name, chat, kind, by_first) in KINDS {
        let own: Vec<&Text> = texts.iter().filter(|(rtl, text)| kind(*rtl, begins(text))).collect();
        if own.len() < 2 {
            continue;
        }
        let one = |n: usize| person(n, sent, &own, chat.unwrap_or(if n % 2 == 0 { 0.5 } else { -0.5 }), by_first);
        let workers = std::thread::available_parallelism().map_or(1, |n| n.get());
        let all: Vec<[usize; 5]> = std::thread::scope(|scope| {
            let handles: Vec<_> = (0..workers)
                .map(|w| scope.spawn(move || (w..people).step_by(workers).map(one).collect::<Vec<_>>()))
                .collect();
            handles.into_iter().flat_map(|h| h.join().expect("a person's messages")).collect()
        });
        let sum = |what: usize| all.iter().map(|p| p[what]).sum::<usize>();
        println!(
            "{name:<38}{:>6}{:>8}{:>12}{:>9}{:>9.1}{:>9}   ({} different messages)",
            people * TYPED,
            sum(0),
            sum(1),
            sum(2),
            sum(3) as f64 / people as f64,
            (100 * sum(4)).checked_div(sum(3)).unwrap_or(0),
            own.len()
        );
    }
}
