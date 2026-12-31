//! Types messages letter by letter and counts how often the line turns over for nothing.
//!
//! ```text
//! turns TEXTS.tsv...
//! ```
//!
//! Each line of TEXTS is a kind, 1 for right to left, and a message; those with letters of one
//! direction only are left out. It prints how many messages there are, how many end in the right
//! direction, how many are right when read as a whole, the needless turns, the messages with one,
//! and the share of the letters shown while the line stood the wrong way, for five chats: all in
//! the message's own language, all in it but the writer has not written there yet, none, and the
//! same two in the other language.

use hushpeer_core::bidi_intent::{
    MODEL, message_intents, mixed_features, prior_of_messages, settled_directions, strong_direction,
};

/// One message, typed: ends right, reads right, needless turns, any, share shown the wrong way.
fn typed(rtl: bool, text: &str, prior: f32) -> [f64; 5] {
    let first = text.chars().find_map(strong_direction);
    let mut shown: Option<bool> = None;
    let (mut turns, mut wrong, mut states) = (0usize, 0.0, 0.0);
    let (mut seen, mut letters) = ([false; 2], false);
    for (i, c) in text.char_indices() {
        // The first letter may turn an empty line: nothing is there yet to be moved.
        let begins = !letters && strong_direction(c).is_some();
        if let Some(d) = strong_direction(c) {
            seen[usize::from(d)] = true;
            letters = true;
        }
        let now = settled_directions(&MODEL, &text[..i + c.len_utf8()], prior, &[shown], None)[0];
        turns += usize::from(letters && !begins && shown.is_some_and(|s| s != now));
        if seen == [true; 2] {
            states += 1.0;
            wrong += f64::from(u8::from(now != rtl));
        }
        shown = Some(now);
    }
    // One turn is needed when the message begins in the other language.
    let needless = turns.saturating_sub(usize::from(first != Some(rtl)));
    let yes = |b: bool| f64::from(u8::from(b));
    let reads = message_intents(text, prior)[0].rtl == rtl;
    [
        yes(shown == Some(rtl)),
        yes(reads),
        needless as f64,
        yes(needless > 0),
        wrong / f64::max(states, 1.0),
    ]
}

fn main() {
    let texts: Vec<String> = std::env::args()
        .skip(1)
        .map(|f| std::fs::read_to_string(f).expect("TEXTS.tsv"))
        .collect();
    let mut lines = vec![];
    for line in texts.iter().flat_map(|t| t.lines()) {
        let mut part = line.splitn(3, '\t');
        let (Some(_), Some(rtl), Some(text)) = (part.next(), part.next(), part.next()) else {
            continue;
        };
        if mixed_features(text, 0.0).is_some() {
            lines.push((rtl == "1", text));
        }
    }
    println!(
        "{:<12}{:>8}{:>8}{:>8}{:>8}{:>8}{:>9}",
        "chat", "texts", "end ok", "read ok", "turns", "in", "wrong"
    );
    let chat = |mine: bool| prior_of_messages((0..24).map(|i| (mine && i % 2 == 0, true)));
    for (name, chat) in [
        ("own", chat(true)),
        ("own, new", chat(false)),
        ("none", 0.0),
        ("other, new", -chat(false)),
        ("other", -chat(true)),
    ] {
        let mut sum = [0.0; 5];
        std::thread::scope(|scope| {
            let parts: Vec<_> = lines
                .chunks(lines.len().div_ceil(4).max(1))
                .map(|part| {
                    scope.spawn(move || {
                        part.iter().fold([0.0; 5], |sum: [f64; 5], &(rtl, text)| {
                            let one = typed(rtl, text, if rtl { chat } else { -chat });
                            std::array::from_fn(|i| sum[i] + one[i])
                        })
                    })
                })
                .collect();
            for part in parts {
                let part = part.join().expect("a message that cannot be read");
                sum = std::array::from_fn(|i| sum[i] + part[i]);
            }
        });
        let [end, read, turns, with, wrong] = sum;
        let share = 100.0 * wrong / lines.len().max(1) as f64;
        println!(
            "{name:<12}{:>8}{end:>8}{read:>8}{turns:>8}{with:>8}{share:>7.2} %",
            lines.len()
        );
    }
}
