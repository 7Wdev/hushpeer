//! The caret in mixed-direction text: what is typed appears where the caret is, and the caret
//! stands where the next letter will appear.
//!
//! A gap between two characters on screen is not one place in the text. Between "hello" and the
//! Arabic word on its left there are two: after the last letter of "hello", and before its first
//! (the Arabic sentence goes on to the left of "hello", and "hello" itself starts there). Which
//! one a letter must go to in order to appear in that gap depends on its language. So there are
//! two kinds of caret:
//!
//! - **A gap** the person pointed at (a click, an arrow key). [`type_in_gap`] finds the place in
//!   the text where what is typed appears in that gap, with everything else staying where it is.
//! - **A place in the text** the person is writing on from (after typing, End, switching the
//!   keyboard's language). [`landing`] says where the next letter of a language will appear, and
//!   the caret is drawn there.
//!
//! Both are measured on the layout itself ([`screen_order`]), never derived from rules about it,
//! and on one displayed line at a time, since a soft wrap reorders each line on its own.

use crate::bidi_islands::{Island, PhraseMemory, caret_spot, islands_after_typing, screen_order};
use std::collections::HashMap;
use std::ops::Range;

/// A displayed line of the text being written.
#[derive(Clone, Debug)]
pub struct Line<'a> {
    /// The whole text.
    pub text: &'a str,
    /// The line, inside one paragraph of `text`.
    pub range: Range<usize>,
    /// The direction of the line's paragraph.
    pub rtl: bool,
    /// Islands of the whole text.
    pub islands: &'a [Island],
    pub memory: Option<&'a PhraseMemory>,
}

impl Line<'_> {
    fn slice(&self) -> &str {
        self.text.get(self.range.clone()).unwrap_or("")
    }

    /// The islands cut to the line, in its coordinates, as the composer displays them.
    fn local_islands(&self) -> Vec<Island> {
        self.islands
            .iter()
            .filter_map(|i| {
                let (s, e) = (i.range.start.max(self.range.start), i.range.end.min(self.range.end));
                (s < e).then(|| Island { range: s - self.range.start..e - self.range.start, rtl: i.rtl })
            })
            .collect()
    }

    /// The rank on screen, from the left, of every character (by offset in the text).
    fn order(&self) -> HashMap<usize, usize> {
        screen_order(self.slice(), self.rtl, &self.local_islands(), self.memory)
            .into_iter()
            .map(|(offset, rank)| (offset + self.range.start, rank))
            .collect()
    }

    /// The gap (how many characters are to its left) of a caret at `at` drawn against the
    /// character before it (`before`) or after it.
    fn gap(&self, order: &HashMap<usize, usize>, at: usize, before: bool) -> Option<usize> {
        let local = at.checked_sub(self.range.start)?;
        let spot = caret_spot(self.slice(), self.rtl, &self.local_islands(), self.memory, local, before)?;
        let anchor = spot.anchor.start + self.range.start..spot.anchor.end + self.range.start;
        let ranks = self.text.get(anchor.clone())?.char_indices().filter_map(|(i, _)| order.get(&(anchor.start + i)));
        if spot.right { ranks.max().map(|r| r + 1) } else { ranks.min().copied() }
    }
}

/// Where inserted text appeared: the gap it went to in the layout before it, when it stands
/// together there and no other character changed places.
fn appeared(before: &HashMap<usize, usize>, after: &Line, inserted: &Range<usize>) -> Option<usize> {
    let now = after.order();
    let mut ranks: Vec<usize> =
        after.text.get(inserted.clone())?.char_indices().filter_map(|(i, _)| now.get(&(inserted.start + i)).copied()).collect();
    ranks.sort_unstable();
    let gap = *ranks.first()?;
    let together = ranks.windows(2).all(|w| w[1] == w[0] + 1);
    let kept = before.iter().all(|(&offset, &rank)| {
        let offset = if offset < inserted.start { offset } else { offset + inserted.len() };
        now.get(&offset) == Some(&if rank < gap { rank } else { rank + ranks.len() })
    });
    (together && kept).then_some(gap)
}

/// The text after `typed` is put in at `at`.
fn with_inserted(text: &str, at: usize, typed: &str) -> String {
    let mut out = String::with_capacity(text.len() + typed.len());
    out.push_str(&text[..at]);
    out.push_str(typed);
    out.push_str(&text[at..]);
    out
}

/// Typed text, placed: where in the text it goes, and the islands after it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub at: usize,
    pub islands: Vec<Island>,
}

/// Places `typed` in the gap on screen where the caret stands: at `at`, drawn against the
/// character before it (`before`) or after it. `typing_rtl` is the language being typed, and
/// `direction` gives the direction the line's paragraph is shown in with a new text.
///
/// The place is `at` itself whenever `typed` appears in the gap from there. Otherwise it is the
/// nearest place in the line from which it does; failing that, one from which it appears on the
/// other side of a space next to the gap (a letter typed at the space between two words belongs
/// to the word of its own language). No place moves anything that was already written. `None`
/// when there is no such place: then it goes in at `at`, by the phrase rules.
pub fn type_in_gap(
    line: &Line, at: usize, before: bool, typed: &str, typing_rtl: Option<bool>, direction: impl Fn(&str) -> bool,
) -> Option<Placed> {
    if typed.is_empty() || typed.contains('\n') || at < line.range.start || at > line.range.end {
        return None;
    }
    let order = line.order();
    let gap = line.gap(&order, at, before)?;
    let mut at_rank: Vec<(usize, usize)> = order.iter().map(|(&offset, &rank)| (rank, offset)).collect();
    at_rank.sort_unstable();
    let space_at = |rank: usize| {
        at_rank.get(rank).and_then(|&(_, o)| line.text[o..].chars().next()).is_some_and(char::is_whitespace)
    };

    let is_space = typed.starts_with(char::is_whitespace);
    let beside_space = |landed: usize| !is_space && landed.abs_diff(gap) == 1 && space_at(landed.min(gap));

    let attempt = |at: usize, before: bool| -> Option<(usize, Placed)> {
        let after = with_inserted(line.text, at, typed);
        let islands = islands_after_typing(
            line.text, &after, line.islands, at, typed, (line.rtl, line.rtl), typing_rtl, before, line.memory,
        );
        let shown = Line {
            text: &after,
            range: line.range.start..line.range.end + typed.len(),
            rtl: line.rtl,
            islands: &islands,
            memory: line.memory,
        };
        let landed = appeared(&order, &shown, &(at..at + typed.len()))?;
        // Last, and only for a place that fits: it reads the whole text.
        let fits = landed == gap || beside_space(landed);
        (fits && direction(&after) == line.rtl).then_some((landed, Placed { at, islands }))
    };
    let here = attempt(at, before);
    if let Some((_, placed)) = here.clone().filter(|(landed, _)| *landed == gap) {
        return Some(placed);
    }

    // Places next to a character that touches the gap (or the space beside it), and the ends of
    // the line, where the paragraph goes on; nearest to the caret first.
    let line_text = line.slice();
    let ends_near = |offset: Option<usize>| {
        offset.and_then(|o| order.get(&o)).is_some_and(|&r| r.abs_diff(gap) <= 1 || (r + 1).abs_diff(gap) <= 1)
    };
    let mut places: Vec<usize> = crate::edit_units::graphemes(line_text)
        .map(|(i, _)| i)
        .chain([line_text.len()])
        .filter(|&i| {
            let previous = line_text[..i].char_indices().next_back().map(|(p, _)| p + line.range.start);
            let next = (i < line_text.len()).then_some(i + line.range.start);
            i == 0 || i == line_text.len() || ends_near(previous) || ends_near(next)
        })
        .map(|i| i + line.range.start)
        .collect();
    places.sort_by_key(|p| p.abs_diff(at));

    // The nearest place beside the space next to the gap, in case none is in the gap itself.
    let mut second = here.map(|(_, placed)| placed);
    for place in places {
        for against_previous in [true, false] {
            match attempt(place, against_previous) {
                Some((landed, placed)) if landed == gap => return Some(placed),
                Some((_, placed)) if second.is_none() => second = Some(placed),
                _ => {}
            }
        }
    }
    second
}

/// Where the next letter typed at `at` in the language `typing_rtl` will appear: against a
/// character of the line (its offset), on its right edge or its left one. `None` when that
/// letter would move something else, or the line is empty.
pub fn landing(line: &Line, at: usize, before: bool, typing_rtl: bool) -> Option<(usize, bool)> {
    if at < line.range.start || at > line.range.end {
        return None;
    }
    let order = line.order();
    let typed = if typing_rtl { "ب" } else { "x" };
    let after = with_inserted(line.text, at, typed);
    let islands = islands_after_typing(
        line.text, &after, line.islands, at, typed, (line.rtl, line.rtl), Some(typing_rtl), before, line.memory,
    );
    let shown = Line {
        text: &after,
        range: line.range.start..line.range.end + typed.len(),
        rtl: line.rtl,
        islands: &islands,
        memory: line.memory,
    };
    let gap = appeared(&order, &shown, &(at..at + typed.len()))?;
    let character = |rank: usize| order.iter().find(|(_, r)| **r == rank).map(|(&offset, _)| offset);
    match gap.checked_sub(1).and_then(character) {
        Some(left) => Some((left, true)),
        None => character(gap).map(|right| (right, false)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bidi_intent::strong_direction;
    use crate::intent_blind::DEVELOPMENT;
    use crate::intent_corpus::LABELLED;

    /// `text` on screen, from the left.
    fn seen(text: &str, rtl: bool, islands: &[Island]) -> String {
        let order = screen_order(text, rtl, islands, None);
        let mut v: Vec<(usize, char)> = text.char_indices().map(|(i, c)| (order[&i], c)).collect();
        v.sort_unstable();
        v.into_iter().map(|x| x.1).collect()
    }

    fn line<'a>(text: &'a str, rtl: bool, islands: &'a [Island]) -> Line<'a> {
        Line { text, range: 0..text.len(), rtl, islands, memory: None }
    }

    /// Types `letters` one by one with the caret in the gap given by `at` and `before`, as the
    /// composer does (the first letter goes in the gap, the others after it).
    fn type_word(text: &str, rtl: bool, at: usize, before: bool, letters: &str) -> (String, String) {
        let language = letters.chars().find_map(strong_direction);
        let (mut text, mut islands) = (text.to_string(), Vec::new());
        let mut caret = at;
        for (k, c) in letters.chars().enumerate() {
            let typed = c.to_string();
            let placed = if k == 0 { type_in_gap(&line(&text, rtl, &islands), caret, before, &typed, language, |_| rtl) } else { None };
            let placed = placed.unwrap_or_else(|| Placed {
                at: caret,
                islands: islands_after_typing(
                    &text, &with_inserted(&text, caret, &typed), &islands, caret, &typed, (rtl, rtl), language, true, None,
                ),
            });
            text = with_inserted(&text, placed.at, &typed);
            islands = placed.islands;
            caret = placed.at + typed.len();
        }
        let shown = seen(&text, rtl, &islands);
        (text, shown)
    }

    #[test]
    fn a_word_goes_to_the_gap_that_was_clicked_in_either_language() {
        // "مرحبا hello" in an Arabic line is drawn "hello ابحرم".
        let text = "مرحبا hello";
        let h = text.find('h').unwrap();
        assert_eq!(seen(text, true, &[]), "hello ابحرم");
        // The left edge of "hello", clicked on its "h". English goes before the "h", Arabic goes
        // on after the whole line: both appear at the click.
        assert_eq!(type_word(text, true, h, false, "my").0, "مرحبا myhello");
        assert_eq!(type_word(text, true, h, false, "يا"), ("مرحبا helloيا".into(), "ايhello ابحرم".into()));
        // The right edge of "hello", clicked on its "o". English goes on after it; Arabic
        // appears there from before the word.
        assert_eq!(type_word(text, true, text.len(), true, "s").0, "مرحبا hellos");
        assert_eq!(type_word(text, true, text.len(), true, "يا"), ("مرحبا ياhello".into(), "helloاي ابحرم".into()));
        // The same in an English line: "hello مرحبا" is drawn "hello ابحرم".
        let text = "hello مرحبا";
        let m = text.find('م').unwrap();
        // The right edge of the Arabic word, clicked on its first letter.
        assert_eq!(type_word(text, false, m, false, "x"), ("hello مرحباx".into(), "hello ابحرمx".into()));
        assert_eq!(type_word(text, false, m, false, "ب").0, "hello بمرحبا");
    }

    #[test]
    fn a_space_separates_the_two_words_it_is_typed_between() {
        // "abcعربي" in an Arabic line: clicked between the two on the "a", the space must go
        // between them, not to the start of the line.
        let text = "abcعربي";
        assert_eq!(seen(text, true, &[]), "يبرعabc");
        let placed = type_in_gap(&line(text, true, &[]), 0, false, " ", Some(true), |_| true).unwrap();
        assert_eq!(placed.at, 3);
    }

    #[test]
    fn the_caret_stands_where_the_next_letter_appears() {
        // After "hello" at the end of an Arabic line: the next English letter goes on after its
        // "o", the next Arabic one on the left of the "h".
        let text = "مرحبا hello";
        let (h, o) = (text.find('h').unwrap(), text.len() - 1);
        assert_eq!(landing(&line(text, true, &[]), text.len(), true, false), Some((o, true)));
        assert_eq!(landing(&line(text, true, &[]), text.len(), true, true), Some((h, false)));
        // A wrapped line is measured on its own.
        let long = "مرحبا hello كيف الحال";
        let first = Line { text: long, range: 0..text.len(), rtl: true, islands: &[], memory: None };
        assert_eq!(landing(&first, text.len(), true, true), Some((h, false)));
        assert_eq!(landing(&line("", true, &[]), 0, true, true), None);
    }

    /// Every gap of every evaluation message, clicked from both sides, with a letter, a digit or
    /// a space typed in either language: nothing left out.
    #[test]
    fn whatever_is_typed_appears_in_the_gap_that_was_clicked() {
        let (mut all, mut in_gap, mut beside) = (0usize, 0usize, 0usize);
        // Every message in an optimised build, one in five in a debug one.
        let step = if cfg!(debug_assertions) { 5 } else { 1 };
        for (text, rtl) in DEVELOPMENT.iter().chain(LABELLED).step_by(step) {
            let shown = line(text, *rtl, &[]);
            let order = shown.order();
            for at in crate::edit_units::graphemes(text).map(|(i, _)| i).chain([text.len()]) {
                for before in [true, false] {
                    let Some(gap) = shown.gap(&order, at, before) else { continue };
                    for (typed, language) in [("ب", true), ("x", false), ("7", true), ("7", false), (" ", true)] {
                        all += 1;
                        let landed = type_in_gap(&shown, at, before, typed, Some(language), |_| *rtl).and_then(|p| {
                            let after = with_inserted(text, p.at, typed);
                            let l = Line { text: &after, range: 0..after.len(), rtl: *rtl, islands: &p.islands, memory: None };
                            appeared(&order, &l, &(p.at..p.at + typed.len()))
                        });
                        in_gap += usize::from(landed == Some(gap));
                        beside += usize::from(landed.is_some_and(|g| g != gap));
                    }
                }
            }
        }
        let share = |n: usize| 100.0 * n as f64 / all as f64;
        println!(
            "{all} keystrokes: {:.2} % in the gap, {:.2} % beside the space at the gap, {:.2} % elsewhere",
            share(in_gap),
            share(beside),
            share(all - in_gap - beside)
        );
        assert!(share(in_gap) > 97.0 && share(in_gap + beside) > 99.0);
    }

    /// Backspace at every place of every message: the characters that stay keep their order on
    /// screen, but for the rare deletion that joins two phrases or takes the last word away that
    /// held one together.
    #[test]
    fn deleting_a_character_moves_nothing_else() {
        let (mut all, mut moved) = (0usize, 0usize);
        for (text, rtl) in DEVELOPMENT {
            for (at, c) in text.char_indices() {
                let end = at + c.len_utf8();
                let after = format!("{}{}", &text[..at], &text[end..]);
                let (old, new) = (screen_order(text, *rtl, &[], None), screen_order(&after, *rtl, &[], None));
                let mut stay: Vec<(usize, usize)> = old.iter().filter(|(b, _)| **b != at).map(|(&b, &r)| (r, b)).collect();
                stay.sort_unstable();
                let ranks: Vec<usize> =
                    stay.iter().map(|&(_, b)| new[&(if b < at { b } else { b - c.len_utf8() })]).collect();
                all += 1;
                moved += usize::from(!ranks.windows(2).all(|w| w[0] < w[1]));
            }
        }
        println!("{all} deletions, {moved} moved other text");
        assert!(moved * 200 < all);
    }

    /// The cost of a keystroke in a gap and of drawing the caret, in long text (run with
    /// `cargo test --release -p hushpeer-core --lib caret_timing -- --ignored --nocapture`).
    #[test]
    #[ignore]
    fn caret_timing() {
        let paragraph = DEVELOPMENT.iter().map(|x| x.0).collect::<Vec<_>>().join(" ");
        let boundary = |mut i: usize| {
            while !paragraph.is_char_boundary(i) {
                i -= 1;
            }
            i
        };
        for length in [200usize, 1000, 4000] {
            let text = &paragraph[..boundary(length.min(paragraph.len()))];
            // A displayed line of about 60 characters in the middle, and every gap of it.
            let range = boundary(text.len() / 2 - 50)..boundary(text.len() / 2 + 50);
            let line = Line { text, range: range.clone(), rtl: true, islands: &[], memory: None };
            let gaps: Vec<usize> = text[range.clone()].char_indices().map(|(i, _)| i + range.start).collect();
            let time = |f: &dyn Fn(usize)| {
                let mut each: Vec<f64> = gaps
                    .iter()
                    .map(|&at| {
                        let start = std::time::Instant::now();
                        f(at);
                        start.elapsed().as_secs_f64() * 1000.0
                    })
                    .collect();
                each.sort_by(f64::total_cmp);
                (each[each.len() / 2], each[each.len() - 1])
            };
            let direction = |t: &str| crate::bidi_intent::paragraph_intent(t, 0.0).p_rtl >= 0.0;
            for typed in ["ب", "x"] {
                let (median, worst) = time(&|at| {
                    std::hint::black_box(type_in_gap(&line, at, false, typed, Some(typed == "ب"), direction));
                });
                println!("{length} bytes, {typed} in a gap: median {median:.2} ms, worst {worst:.2} ms");
            }
            let (median, worst) = time(&|at| {
                std::hint::black_box(landing(&line, at, true, true));
            });
            println!("{length} bytes, drawing the caret: median {median:.2} ms, worst {worst:.2} ms");
        }
    }
}
