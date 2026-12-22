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

use crate::bidi_intent::strong_direction;
use crate::bidi_islands::{Island, PhraseMemory, caret_spot, display_line_with, islands_after_typing, screen_order};
use std::collections::HashMap;
use std::ops::Range;
use std::rc::Rc;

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

/// Where inserted text appeared: the gap it went to in the layout before it (`before`, by offset
/// in the text without `inserted`), when it stands together there and no other character changed
/// places. Of the insertion only `core` counts: the spaces around the words of an insertion go
/// where the sentence puts them.
fn appeared(before: &HashMap<usize, usize>, after: &Line, inserted: &Range<usize>, core: &Range<usize>) -> Option<usize> {
    let mut now: Vec<(usize, usize)> = after.order().into_iter().map(|(offset, rank)| (rank, offset)).collect();
    now.sort_unstable();
    now.retain(|(_, offset)| !inserted.contains(offset) || core.contains(offset));
    let start = now.iter().position(|(_, offset)| core.contains(offset))?;
    let length = now.iter().filter(|(_, offset)| core.contains(offset)).count();
    let together = now[start..start + length].iter().all(|(_, offset)| core.contains(offset));
    let kept = still(before, now.iter().map(|x| x.1).filter(|offset| !core.contains(offset)), inserted);
    (together && kept).then_some(start)
}

/// Whether the characters that were there before `inserted`, from the left (`now`, offsets in the
/// text with it), stand in the order they had.
fn still(before: &HashMap<usize, usize>, now: impl Iterator<Item = usize>, inserted: &Range<usize>) -> bool {
    let mut count = 0;
    now.enumerate().all(|(rank, offset)| {
        count += 1;
        let offset = if offset < inserted.start { offset } else { offset - inserted.len() };
        before.get(&offset) == Some(&rank)
    }) && count == before.len()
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

/// A gap between two characters on screen that the person pointed at, and the line as it was
/// before anything was typed there.
///
/// Everything typed into the gap until the caret moves is one insertion, placed again as a whole
/// with every key ([`Gap::place`]): a space alone does not say which of the gap's places in the
/// text it is for, the word after it does, and an input method revises its word several times.
/// Nothing that was written before moves.
#[derive(Clone, Debug)]
pub struct Gap {
    text: String,
    range: Range<usize>,
    rtl: bool,
    islands: Vec<Island>,
    order: HashMap<usize, usize>,
    /// How many characters of the line are left of the gap.
    rank: usize,
    /// The caret's place in the text, and whether it belonged to the character before it.
    at: usize,
    before: bool,
}

/// How an insertion is tried at a place in the text.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum By {
    /// The phrase rules of [`islands_after_typing`], the caret against the character before the
    /// place or the one after it.
    Rules { before: bool },
    /// Structure that says what is on screen ([`Gap::arrangements`]).
    Structure,
}

/// The shape of an insertion, which says where it should go when several places would do.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Shape {
    Words,
    /// Punctuation that follows a word ("hello!").
    Closing,
    /// Punctuation that a word follows ("(hello").
    Opening,
}

fn shape(run: &str) -> Shape {
    if run.chars().any(|c| c.is_alphanumeric()) {
        return Shape::Words;
    }
    match run.trim().chars().next() {
        Some('(' | '[' | '{' | '«' | '“' | '‘' | '#' | '@' | '¿' | '¡') => Shape::Opening,
        Some(c) if c.is_ascii_punctuation() || matches!(c, '؟' | '،' | '؛' | '۔' | '»' | '”' | '’' | '…' | '־' | '״' | '׳') => {
            Shape::Closing
        }
        _ => Shape::Words,
    }
}

impl Gap {
    /// The gap the caret at `at` stands in, drawn against the character before it (`before`) or
    /// after it.
    pub fn at_caret(line: &Line, at: usize, before: bool) -> Option<Gap> {
        if at < line.range.start || at > line.range.end {
            return None;
        }
        let order = line.order();
        let rank = line.gap(&order, at, before)?;
        Some(Gap {
            text: line.text.to_string(),
            range: line.range.clone(),
            rtl: line.rtl,
            islands: line.islands.to_vec(),
            order,
            rank,
            at,
            before,
        })
    }

    fn line<'a>(&self, after: &'a str, inserted: usize, islands: &'a [Island], memory: Option<&'a PhraseMemory>) -> Line<'a> {
        Line { text: after, range: self.range.start..self.range.end + inserted, rtl: self.rtl, islands, memory }
    }

    /// Whether the gap is next to white space on screen, on the side of rank `rank`.
    fn is_space(&self, rank: usize) -> bool {
        self.order
            .iter()
            .find(|(_, r)| **r == rank)
            .and_then(|(&offset, _)| self.text[offset..].chars().next())
            .is_some_and(char::is_whitespace)
    }

    /// Whether the words of an insertion (`core`, in the text `after` it) have white space or the
    /// end of the line on both sides on screen.
    fn stands_apart(&self, after: &str, run: usize, core: &Range<usize>, islands: &[Island], memory: Option<&PhraseMemory>) -> bool {
        let order = self.line(after, run, islands, memory).order();
        let ranks = || core.clone().filter_map(|offset| order.get(&offset).copied());
        let (Some(first), Some(last)) = (ranks().min(), ranks().max()) else {
            return false;
        };
        !order.iter().any(|(&offset, &rank)| {
            (rank + 1 == first || rank == last + 1) && !after[offset..].starts_with(char::is_whitespace)
        })
    }

    /// Whether the white space `run` starts or ends with is there to separate it from a word at
    /// the gap: typed at the end of that word, or, after what was typed, at its beginning.
    fn separates(&self, run: &str) -> bool {
        let space = |c: Option<char>| c.is_none_or(char::is_whitespace);
        let line = &self.text[self.range.clone()];
        let touched = |ends: bool| {
            self.order.keys().filter(|&&offset| self.touches(offset)).any(|&offset| {
                let mut from = line[offset - self.range.start..].chars();
                let own = from.next();
                !space(own) && space(if ends { from.next() } else { line[..offset - self.range.start].chars().next_back() })
            })
        };
        (run.starts_with(char::is_whitespace) && touched(true)) || (run.ends_with(char::is_whitespace) && touched(false))
    }

    /// Whether the character at `offset` touches the gap.
    fn touches(&self, offset: usize) -> bool {
        self.order.get(&offset).is_some_and(|&r| r == self.rank || r + 1 == self.rank)
    }

    /// Places next to a character that touches the gap (or the one beyond it), and the ends of
    /// the line, where the paragraph goes on; nearest to the caret first.
    fn places(&self) -> Vec<usize> {
        let line = &self.text[self.range.clone()];
        let near = |offset: Option<usize>| {
            offset.and_then(|o| self.order.get(&o)).is_some_and(|&r| r.abs_diff(self.rank) <= 1 || (r + 1).abs_diff(self.rank) <= 1)
        };
        let mut places: Vec<usize> = crate::edit_units::graphemes(line)
            .map(|(i, _)| i)
            .chain([line.len()])
            .filter(|&i| {
                let previous = line[..i].char_indices().next_back().map(|(p, _)| p + self.range.start);
                let next = (i < line.len()).then_some(i + self.range.start);
                i == 0 || i == line.len() || near(previous) || near(next)
            })
            .map(|i| i + self.range.start)
            .collect();
        places.sort_by_key(|p| p.abs_diff(self.at));
        places
    }

    /// Whether `place` is where punctuation of `shape` belongs: right after a character that
    /// touches the gap, or right before one.
    fn attaches(&self, place: usize, shape: Shape) -> bool {
        let attached = |offset: Option<usize>| {
            offset.is_some_and(|o| self.touches(o) && !self.text[o..].starts_with(char::is_whitespace))
        };
        let previous = || self.text[self.range.start..place].char_indices().next_back().map(|(i, _)| i + self.range.start);
        match shape {
            Shape::Words => true,
            Shape::Closing => attached(previous()),
            Shape::Opening => attached((place < self.range.end).then_some(place)),
        }
    }

    /// The islands of the line's text with an insertion of `length` at `place`.
    fn moved_islands(&self, place: usize, length: usize) -> Vec<Island> {
        let start = |x: usize| if x >= place { x + length } else { x };
        let end = |x: usize| if x > place { x + length } else { x };
        self.islands.iter().map(|i| Island { range: start(i.range.start)..end(i.range.end), rtl: i.rtl }).collect()
    }

    /// Sets of islands that keep the phrases around `place` as they are drawn, with an insertion
    /// of `length` bytes there: in the phrase it touches, between two, or standing alone as a
    /// word of the sentence or of the other direction. The least structure first.
    fn arrangements(&self, place: usize, length: usize, run_rtl: bool, memory: Option<&PhraseMemory>) -> Vec<Vec<Island>> {
        let run = place..place + length;
        let line = self.line(&self.text, 0, &self.islands, memory);
        let slice = line.slice();
        let local = line.local_islands();
        let display = display_line_with(slice, self.rtl, &local, memory);
        // The innermost island the insertion goes in, or the line.
        let at = place - self.range.start;
        let (context, rtl) = local
            .iter()
            .filter(|i| i.range.start < at && at < i.range.end)
            .min_by_key(|i| i.range.len())
            .map_or((0..slice.len(), self.rtl), |i| (i.range.clone(), i.rtl));
        let levels: Vec<(usize, u8)> =
            slice[context.clone()].char_indices().map(|(i, _)| (context.start + i, display.level_at(context.start + i).unwrap_or(0))).collect();
        let lowest = levels.iter().map(|x| x.1).min().unwrap_or(0);
        let base = if (lowest % 2 == 1) == rtl { lowest } else { lowest.saturating_sub(1) };
        // The phrase of the other direction that ends at the place, starts there, or holds it.
        let phrase = |holds: &dyn Fn(&Range<usize>) -> bool| {
            let mut start = None;
            let mut found = None;
            for (offset, level) in levels.iter().copied().chain([(context.end, 0)]) {
                match (start, level > base && offset < context.end) {
                    (None, true) => start = Some(offset),
                    (Some(s), false) => {
                        if holds(&(s..offset)) {
                            found = Some(s + self.range.start..offset + self.range.start);
                        }
                        start = None;
                    }
                    _ => {}
                }
            }
            found
        };
        let around = phrase(&|r| r.start < at && at < r.end);
        let left = phrase(&|r| r.end == at);
        let right = phrase(&|r| r.start == at);

        let moved = self.moved_islands(place, length);
        let mut sets: Vec<Vec<Island>> = Vec::new();
        let mut kept: Vec<Vec<Island>> = vec![Vec::new()];
        let other = |range: Range<usize>| Island { range, rtl: !rtl };
        if let Some(a) = &around {
            kept.push(vec![other(a.start..a.end + length)]);
            // The phrase as a word of the sentence, so what follows it stays where it is.
            kept.push(vec![Island { range: a.start..a.end + length, rtl }]);
        }
        let after = |r: &Range<usize>| r.start + length..r.end + length;
        match (&left, &right) {
            (Some(l), Some(r)) => {
                kept.push(vec![other(l.clone()), other(after(r))]);
                kept.push(vec![other(l.start..run.end), other(after(r))]);
                kept.push(vec![other(l.clone()), other(run.start..r.end + length)]);
                kept.push(vec![other(l.start..r.end + length)]);
            }
            (Some(l), None) => kept.extend([vec![other(l.clone())], vec![other(l.start..run.end)]]),
            (None, Some(r)) => kept.extend([vec![other(after(r))], vec![other(run.start..r.end + length)]]),
            (None, None) => {}
        }
        // An island there is that the insertion goes on, before or after.
        let mut bases = vec![moved.clone()];
        for (k, island) in moved.iter().enumerate() {
            let grown = if island.range.end == run.start {
                island.range.start..run.end
            } else if island.range.start == run.end {
                run.start..island.range.end
            } else {
                continue;
            };
            let mut set = moved.clone();
            set[k].range = grown;
            bases.push(set);
        }
        for base in &bases {
            for keep in &kept {
                for alone in [None, Some(run_rtl), Some(!run_rtl)] {
                    let mut set = base.clone();
                    let added = keep.iter().cloned().chain(alone.map(|rtl| Island { range: run.clone(), rtl }));
                    for island in added {
                        if !set.iter().any(|i| i.range == island.range) {
                            set.push(island);
                        }
                    }
                    if !sets.contains(&set) {
                        sets.push(set);
                    }
                }
            }
        }
        sets.sort_by_key(|set| (set.len(), set.iter().map(|i| i.range.len()).sum::<usize>()));
        sets
    }

    /// Tries `run` at `place`: the gap where its `core` appears, and the islands that put it there.
    /// With [`By::Structure`] only in the gap itself. `apart`: only standing apart from the words
    /// there ([`Gap::stands_apart`]).
    #[allow(clippy::too_many_arguments)]
    fn attempt(
        &self, run: &str, core: &Range<usize>, place: usize, by: By, apart: bool, typing_rtl: Option<bool>,
        memory: Option<&PhraseMemory>,
    ) -> Option<(usize, String, Placed)> {
        let after = with_inserted(&self.text, place, run);
        let inserted = place..place + run.len();
        let core = place + core.start..place + core.end;
        let landed = |islands: &[Island]| {
            appeared(&self.order, &self.line(&after, run.len(), islands, memory), &inserted, &core)
                .filter(|_| !apart || self.stands_apart(&after, run.len(), &core, islands, memory))
        };
        match by {
            By::Rules { before } => {
                let islands =
                    islands_after_typing(&self.text, &after, &self.islands, place, run, (self.rtl, self.rtl), typing_rtl, before, memory);
                let landed = landed(&islands)?;
                Some((landed, after, Placed { at: place, islands }))
            }
            By::Structure => {
                let run_rtl = run.chars().find_map(strong_direction).or(typing_rtl).unwrap_or(self.rtl);
                let islands = self
                    .arrangements(place, run.len(), run_rtl, memory)
                    .into_iter()
                    .find(|set| sound(&after, set) && landed(set) == Some(self.rank))?;
                Some((self.rank, after, Placed { at: place, islands }))
            }
        }
    }

    /// The first way of putting `run` in the gap that `accept` takes, the most natural first:
    /// by the phrase rules at the caret's own place, by them at the nearest other place of the
    /// gap, by them on the other side of a space next to the gap when that looks the same (a word
    /// typed with its space next to the space between two words), and last by structure of its
    /// own. Punctuation goes to the word it belongs to first, and a space typed to separate two
    /// words is between them if any place allows it ([`Gap::separates`]).
    fn search(
        &self, run: &str, core: Range<usize>, typing_rtl: Option<bool>, memory: Option<&PhraseMemory>,
        accept: &dyn Fn(&str, &Placed) -> bool,
    ) -> Option<Placed> {
        let shape = shape(&run[core.clone()]);
        let mut places = self.places();
        places.retain(|&p| p != self.at);
        places.insert(0, self.at);
        let ways = [(true, true), (true, false), (false, true), (false, false)];
        let mut beside = None;
        for (apart, attached) in ways.into_iter().filter(|way| !way.0 || self.separates(run)) {
            let here = || places.iter().copied().filter(|&p| self.attaches(p, shape) == attached);
            for place in here() {
                let first = if place == self.at { self.before } else { true };
                for before in [first, !first] {
                    let Some((landed, after, placed)) = self.attempt(run, &core, place, By::Rules { before }, apart, typing_rtl, memory) else {
                        continue;
                    };
                    if landed == self.rank {
                        if accept(&after, &placed) {
                            return Some(placed);
                        }
                    } else if beside.is_none()
                        && landed.abs_diff(self.rank) == 1
                        && self.is_space(landed.min(self.rank))
                        && self.stands_apart(&after, run.len(), &(place + core.start..place + core.end), &placed.islands, memory)
                        && accept(&after, &placed)
                    {
                        beside = Some(placed);
                    }
                }
            }
            if shape == Shape::Words && beside.is_some() {
                return beside;
            }
            for place in here() {
                if let Some((_, after, placed)) = self.attempt(run, &core, place, By::Structure, apart, typing_rtl, memory)
                    && accept(&after, &placed)
                {
                    return Some(placed);
                }
            }
        }
        beside
    }

    /// Places `run`, everything typed into the gap so far, so that its words appear in the gap
    /// and nothing that was there moves. `typing_rtl` is the language being typed, and
    /// `direction` gives the direction the line's paragraph is shown in with a new text. `None`
    /// when there is no such place, or the paragraph turns around: then what is typed goes on in
    /// the text, by the phrase rules.
    pub fn place(
        &self, run: &str, typing_rtl: Option<bool>, memory: Option<&PhraseMemory>, direction: impl Fn(&str) -> bool,
    ) -> Option<Placed> {
        /// Longer text is not a phrase for a gap: it goes on in the text (which looks the same, once
        /// its first words stand where they should).
        const LONGEST: usize = 256;
        if run.is_empty() || run.len() > LONGEST || run.contains('\n') {
            return None;
        }
        let core = run.len() - run.trim_start().len()..run.trim_end().len();
        if !run.trim().is_empty() {
            return self.search(run, core, typing_rtl, memory, &|after, _| direction(after) == self.rtl);
        }
        // Only white space: it goes where the next word will be in the gap, and moves nothing.
        let letter = if typing_rtl.unwrap_or(self.rtl) { "ب" } else { "x" };
        let ahead = format!("{run}{letter}");
        let found = std::cell::RefCell::new(None);
        let stays = |place: usize, islands: &[Island]| {
            let after = with_inserted(&self.text, place, run);
            let inserted = place..place + run.len();
            let mut now: Vec<(usize, usize)> =
                self.line(&after, run.len(), islands, memory).order().into_iter().map(|(o, r)| (r, o)).collect();
            now.sort_unstable();
            still(&self.order, now.iter().map(|x| x.1).filter(|o| !inserted.contains(o)), &inserted) && direction(&after) == self.rtl
        };
        let looked = self.search(&ahead, run.len()..ahead.len(), typing_rtl, memory, &|_, ahead| {
            let after = with_inserted(&self.text, ahead.at, run);
            let rules = islands_after_typing(
                &self.text, &after, &self.islands, ahead.at, run, (self.rtl, self.rtl), typing_rtl, true, memory,
            );
            let sets = std::iter::once(rules).chain(self.arrangements(ahead.at, run.len(), !self.rtl, memory));
            for islands in sets {
                if sound(&after, &islands) && stays(ahead.at, &islands) {
                    found.replace(Some(Placed { at: ahead.at, islands }));
                    return true;
                }
            }
            false
        });
        looked.and(found.into_inner())
    }

    /// Where the next letter typed after `run` (placed at `placed`) in the language `typing_rtl`
    /// will appear: against a character of the text with `run` (its offset), on its right edge
    /// or its left one.
    pub fn landing(&self, run: &str, placed: usize, typing_rtl: bool, memory: Option<&PhraseMemory>) -> Option<(usize, bool)> {
        let letter = if typing_rtl { "ب" } else { "x" };
        let ahead = format!("{run}{letter}");
        let next = self.place(&ahead, Some(typing_rtl), memory, |_| self.rtl)?;
        let after = with_inserted(&self.text, next.at, &ahead);
        let order = self.line(&after, ahead.len(), &next.islands, memory).order();
        let typed = next.at + run.len();
        let rank = *order.get(&typed)?;
        // The character there, in the text with `run` alone.
        let neighbour = |rank: usize| {
            let offset = order.iter().find(|(_, r)| **r == rank).map(|(&o, _)| o)?;
            Some(if (next.at..typed).contains(&offset) {
                placed + offset - next.at
            } else {
                let old = if offset < next.at { offset } else { offset - ahead.len() };
                if old < placed { old } else { old + run.len() }
            })
        };
        match rank.checked_sub(1).and_then(neighbour) {
            Some(left) => Some((left, true)),
            None => neighbour(rank + 1).map(|right| (right, false)),
        }
    }
}

/// Typing in a gap ([`Gap`]) as the composer does it, from the click until the caret moves: what
/// was typed there so far (the run) is one insertion, placed again with every edit of it. Typing,
/// Backspace, an autocorrection and every revision of an input method are all such edits.
#[derive(Clone, Debug)]
pub struct Session {
    gap: Rc<Gap>,
    /// Where the run is in the text (empty before the first key).
    run: Range<usize>,
}

/// The text after an edit in a [`Session`].
#[derive(Clone, Debug)]
pub struct Edited {
    pub text: String,
    pub islands: Vec<Island>,
    /// The end of what was typed, in `text`.
    pub caret: usize,
    pub session: Session,
}

impl Session {
    /// Typing starts where the caret at `at` stands, drawn against the character before it
    /// (`before`) or after it.
    pub fn at_caret(line: &Line, at: usize, before: bool) -> Option<Session> {
        Some(Session { gap: Rc::new(Gap::at_caret(line, at, before)?), run: at..at })
    }

    /// Where the run is in the text.
    pub fn run(&self) -> Range<usize> {
        self.run.clone()
    }

    /// The caret of an empty run: its place in the text, and whether it is drawn against the
    /// character before it.
    pub fn caret(&self) -> (usize, bool) {
        (self.gap.at, self.gap.before)
    }

    /// The direction of the line the gap is in.
    pub fn rtl(&self) -> bool {
        self.gap.rtl
    }

    /// Whether replacing `range` is an edit of the run.
    pub fn holds(&self, range: &Range<usize>) -> bool {
        self.run.start <= range.start && range.start <= range.end && range.end <= self.run.end
    }

    /// The session after `range` of the run was replaced with `length` bytes where it stood,
    /// without being placed again: the line turned around, which half a word can do and the
    /// rest of it undo. Once it is back in the direction it had, [`Session::edit`] goes on.
    pub fn follow(&self, range: &Range<usize>, length: usize) -> Option<Session> {
        self.holds(range)
            .then(|| Session { gap: self.gap.clone(), run: self.run.start..self.run.end - range.len() + length })
    }

    /// Replaces `range` of `text` (the text with the run) with `typed`. `None` when that is not
    /// an edit of the run, or [`Gap::place`] finds no place for it.
    pub fn edit(
        &self, text: &str, range: Range<usize>, typed: &str, typing_rtl: Option<bool>, memory: Option<&PhraseMemory>,
        direction: impl Fn(&str) -> bool,
    ) -> Option<Edited> {
        if !self.holds(&range) {
            return None;
        }
        let run = format!("{}{typed}{}", text.get(self.run.start..range.start)?, text.get(range.end..self.run.end)?);
        if run.is_empty() {
            let at = self.gap.at;
            return Some(Edited {
                text: self.gap.text.clone(),
                islands: self.gap.islands.clone(),
                caret: at,
                session: Session { gap: self.gap.clone(), run: at..at },
            });
        }
        let placed = self.gap.place(&run, typing_rtl, memory, direction)?;
        Some(Edited {
            text: with_inserted(&self.gap.text, placed.at, &run),
            islands: placed.islands,
            caret: placed.at + range.start - self.run.start + typed.len(),
            session: Session { gap: self.gap.clone(), run: placed.at..placed.at + run.len() },
        })
    }

    /// Where the next letter typed at the end of the run in the language `typing_rtl` will
    /// appear: against a character of `text` (its offset), on its right edge or its left one.
    pub fn landing(&self, text: &str, typing_rtl: bool, memory: Option<&PhraseMemory>) -> Option<(usize, bool)> {
        self.gap.landing(text.get(self.run.clone())?, self.run.start, typing_rtl, memory)
    }
}

/// Whether `islands` nest in `text`, none empty and no two alike.
fn sound(text: &str, islands: &[Island]) -> bool {
    islands.iter().enumerate().all(|(k, i)| {
        let crosses = |j: &Island| i.range.start < j.range.start && j.range.start < i.range.end && i.range.end < j.range.end;
        text.get(i.range.clone()).is_some_and(|inside| !inside.is_empty())
            && !islands[k + 1..].iter().any(|j| crosses(j) || j.range == i.range)
            && !islands[..k].iter().any(crosses)
    })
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
    let gap = appeared(&order, &shown, &(at..at + typed.len()), &(at..at + typed.len()))?;
    let character = |rank: usize| order.iter().find(|(_, r)| **r == rank).map(|(&offset, _)| offset);
    match gap.checked_sub(1).and_then(character) {
        Some(left) => Some((left, true)),
        None => character(gap).map(|right| (right, false)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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

    /// `typed` in the gap where the caret at `at` stands.
    fn type_in_gap(line: &Line, at: usize, before: bool, typed: &str, typing_rtl: bool, direction: impl Fn(&str) -> bool) -> Option<Placed> {
        Gap::at_caret(line, at, before)?.place(typed, Some(typing_rtl), line.memory, direction)
    }

    /// Types `letters` one by one with the caret in the gap given by `at` and `before`, as the
    /// composer does.
    fn type_word(text: &str, rtl: bool, at: usize, before: bool, letters: &str) -> (String, String) {
        let language = letters.chars().find_map(strong_direction);
        let mut session = Session::at_caret(&line(text, rtl, &[]), at, before).unwrap();
        let mut shown = (text.to_string(), Vec::new());
        for c in letters.chars() {
            let end = if session.run().is_empty() { session.run().start } else { session.run().end };
            let e = session.edit(&shown.0, end..end, &c.to_string(), language, None, |_| rtl).unwrap();
            (shown, session) = ((e.text, e.islands), e.session);
        }
        let screen = seen(&shown.0, rtl, &shown.1);
        (shown.0, screen)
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
        let placed = type_in_gap(&line(text, true, &[]), 0, false, " ", true, |_| true).unwrap();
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
                        let landed = type_in_gap(&shown, at, before, typed, language, |_| *rtl).and_then(|p| {
                            let after = with_inserted(text, p.at, typed);
                            let l = Line { text: &after, range: 0..after.len(), rtl: *rtl, islands: &p.islands, memory: None };
                            appeared(&order, &l, &(p.at..p.at + typed.len()), &(p.at..p.at + typed.len()))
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
            for typed in ["ب", "x", " ", "نعم يا", " yes please", "7", "."] {
                let rtl = typed.chars().any(|c| strong_direction(c) == Some(true));
                let (median, worst) = time(&|at| {
                    std::hint::black_box(type_in_gap(&line, at, false, typed, rtl, direction));
                });
                println!("{length} bytes, {typed:?} in a gap: median {median:.2} ms, worst {worst:.2} ms");
            }
            let (median, worst) = time(&|at| {
                std::hint::black_box(landing(&line, at, true, true));
            });
            println!("{length} bytes, drawing the caret: median {median:.2} ms, worst {worst:.2} ms");
        }
    }

    /// Every gap of some of the evaluation messages, clicked from both sides: the message, its
    /// direction, and a session there. One message in `step`, and one in ten of those in a debug
    /// build.
    fn sessions(step: usize) -> impl Iterator<Item = (&'static str, bool, Session)> {
        let step = if cfg!(debug_assertions) { step * 10 } else { step };
        DEVELOPMENT.iter().chain(LABELLED).step_by(step).flat_map(|&(text, rtl)| {
            let places: Vec<usize> = crate::edit_units::graphemes(text).map(|(i, _)| i).chain([text.len()]).collect();
            places.into_iter().flat_map(move |at| {
                [true, false].into_iter().filter_map(move |before| {
                    Some((text, rtl, Session::at_caret(&line(text, rtl, &[]), at, before)?))
                })
            })
        })
    }

    /// Whole words, with and without a space, typed letter by letter: they stand in the gap that
    /// was clicked (or beside a space at it, where that looks the same), nothing that was there
    /// moves, letters appear where the caret was drawn, and Backspace gives the line back.
    #[test]
    fn words_typed_letter_by_letter_stand_in_the_gap_that_was_clicked() {
        type_words_in_gaps(sessions(12));
    }

    /// The same in every gap of every message (optimised, about 40 seconds on four cores).
    #[test]
    #[ignore]
    fn words_typed_letter_by_letter_stand_in_every_gap() {
        let all = Vec::from_iter(sessions(1));
        std::thread::scope(|scope| {
            let parts = (0..4).map(|part| {
                let words = all.iter().skip(part).step_by(4).map(|(text, rtl, s)| (*text, *rtl, s.gap.at, s.gap.before)).collect::<Vec<_>>();
                scope.spawn(move || {
                    type_words_in_gaps(words.into_iter().filter_map(|(text, rtl, at, before)| {
                        Some((text, rtl, Session::at_caret(&line(text, rtl, &[]), at, before)?))
                    }));
                })
            });
            for part in Vec::from_iter(parts) {
                part.join().unwrap();
            }
        });
    }

    fn type_words_in_gaps(gaps: impl Iterator<Item = (&'static str, bool, Session)>) {
        let (mut words, mut beside, mut letters, mut elsewhere) = (0usize, 0usize, 0usize, 0usize);
        for (text, rtl, start) in gaps {
            for word in ["نعم", "yes", "25", "نعم ", " yes", "ok نعم", "نعم ok", "7 نعم"] {
                let context = |now: &str| format!("{word:?} in {text:?} at {:?}: {now:?}", start.caret());
                let mut language = word.chars().find_map(strong_direction).unwrap_or(rtl);
                let (mut now, mut islands, mut session) = (text.to_string(), Vec::new(), start.clone());
                for c in word.chars() {
                    language = strong_direction(c).unwrap_or(language);
                    let drawn = (!session.run().is_empty()).then(|| session.landing(&now, language, None).unwrap());
                    let run = session.run();
                    let e = session
                        .edit(&now, run.end..run.end, &c.to_string(), Some(language), None, |_| rtl)
                        .unwrap_or_else(|| panic!("no place: {}", context(&now)));
                    if let Some((offset, right)) = drawn.filter(|_| c.is_alphabetic()) {
                        // Against the character the caret stood against ...
                        let moved = e.session.run();
                        let same = if run.contains(&offset) {
                            moved.start + offset - run.start
                        } else {
                            let plain = if offset < run.start { offset } else { offset - run.len() };
                            if plain < moved.start { plain } else { plain + moved.len() }
                        };
                        let order = screen_order(&e.text, rtl, &e.islands, None);
                        let (letter, against) = (order[&(e.caret - c.len_utf8())], order[&same]);
                        let beside_it = if right { letter == against + 1 } else { letter + 1 == against };
                        // ... or against another that looks the same (one of two spaces).
                        let mut expected: Vec<char> = seen(&now, rtl, &islands).chars().collect();
                        expected.insert(screen_order(&now, rtl, &islands, None)[&offset] + usize::from(right), c);
                        let at_caret = beside_it || seen(&e.text, rtl, &e.islands).chars().eq(expected);
                        // "y" and "a" are words too, and a phrase around the gap may take them in
                        // on the other side of the space there; the caret cannot know the letter.
                        letters += 1;
                        elsewhere += usize::from(!at_caret);
                        assert!(at_caret || matches!(c, 'y' | 'a'), "not at the caret: {}", context(&e.text));
                    }
                    (now, islands, session) = (e.text, e.islands, e.session);
                }
                let run = session.run();
                let core = run.start + word.len() - word.trim_start().len()..run.start + word.trim_end().len();
                let landed = appeared(&start.gap.order, &line(&now, rtl, &islands), &run, &core);
                let rank = start.gap.rank;
                words += 1;
                if landed != Some(rank) {
                    beside += 1;
                    let same = landed.is_some_and(|l| l.abs_diff(rank) == 1 && start.gap.is_space(l.min(rank)));
                    assert!(same, "{landed:?}, not {rank}: {}", context(&now));
                }
                while !session.run().is_empty() {
                    let run = session.run();
                    let last = run.start + now[run.clone()].char_indices().next_back().unwrap().0;
                    let e = session.edit(&now, last..run.end, "", Some(language), None, |_| rtl).unwrap();
                    (now, islands, session) = (e.text, e.islands, e.session);
                }
                assert!(now == text && islands.is_empty(), "not given back: {}", context(&now));
            }
        }
        println!("{words} words, {beside} beside a space at the gap; {elsewhere} of {letters} letters not at the caret");
        assert!(words > 0 && beside * 50 < words && elsewhere * 500 < letters);
    }

    /// Punctuation appears in the gap too, and is written next to the word it touches there: the
    /// line still reads right for a receiver, a search or a copy.
    #[test]
    fn punctuation_belongs_to_the_word_it_is_typed_against() {
        // Clicked at the right edge of "hello" in an Arabic line, a full stop ends "hello".
        assert_eq!(type_word("مرحبا hello", true, "مرحبا hello".len(), true, "."), ("مرحبا hello.".into(), "hello. ابحرم".into()));
        // At the left edge of the Arabic word in an English one, it ends that word.
        let text = "hello مرحبا";
        assert_eq!(type_word(text, false, text.len(), true, "؟"), ("hello مرحبا؟".into(), "hello ؟ابحرم".into()));
        let (mut all, mut apart) = (0usize, 0usize);
        for (text, rtl, start) in sessions(3) {
            for (symbol, language) in [(".", false), ("!", true), ("؟", true), ("(", false)] {
                let gap = &start.gap;
                let placed = gap
                    .place(symbol, Some(language), None, |_| rtl)
                    .unwrap_or_else(|| panic!("no place for {symbol:?} in {text:?} at {:?}", start.caret()));
                let after = with_inserted(text, placed.at, symbol);
                let run = placed.at..placed.at + symbol.len();
                let landed = appeared(&gap.order, &line(&after, rtl, &placed.islands), &run, &run);
                assert_eq!(landed, Some(gap.rank), "{symbol:?} in {text:?} at {:?}", start.caret());
                let shape = shape(symbol);
                // Next to the word, not in the middle of it.
                let letter = |c: Option<char>| c.is_some_and(char::is_alphanumeric);
                let splits = |p: usize| letter(text[..p].chars().next_back()) && letter(text[p..].chars().next());
                let could = gap.places().iter().any(|&p| gap.attaches(p, shape) && !splits(p));
                all += 1;
                apart += usize::from(could && !gap.attaches(placed.at, shape));
            }
        }
        println!("{all} symbols, {apart} written apart from the word they touch");
        assert!(all > 0 && apart * 50 < all);
    }

    #[test]
    fn a_space_typed_with_a_word_separates_it_from_the_word_there() {
        // At the end of "meeting", which begins an Arabic line: a space, then an Arabic word.
        let text = "meeting الساعة 3";
        assert_eq!(seen(text, true, &[]), "3 ةعاسلا meeting");
        assert_eq!(type_word(text, true, "meeting".len(), true, " نعم").1, "3 ةعاسلا meeting معن");
        // And an English word in front of a word, with the space after it.
        let text = "خلاص I'm done";
        assert_eq!(seen(text, false, &[]), "صالخ I'm done");
        assert_eq!(type_word(text, false, "خلاص ".len(), false, "yes ").1, "صالخ yes I'm done");
        // Clicked before a word, a space comes first when it is typed first.
        assert_eq!(type_word("I will go", false, "I ".len(), false, " do").1, "I  dowill go");
    }

    #[test]
    fn a_session_goes_on_after_half_a_word_turned_the_line() {
        // The first letter turns the line, so the composer types it by its ordinary rules; the
        // second turns it back, and the whole word is placed in the gap again.
        let (text, at) = ("مرحبا hello", "مرحبا ".len());
        let session = Session::at_caret(&line(text, true, &[]), at, false).unwrap();
        assert!(session.edit(text, at..at, "m", Some(false), None, |_| false).is_none());
        let after = with_inserted(text, at, "m");
        let session = session.follow(&(at..at), 1).unwrap();
        let e = session.edit(&after, at + 1..at + 1, "y", Some(false), None, |_| true).unwrap();
        assert_eq!(e.text, "مرحبا myhello");
        assert_eq!((e.caret, e.session.run()), (at + 2, at..at + 2));
        // An edit outside the run is not one of the session.
        assert!(!session.holds(&(0..2)));
        assert!(session.follow(&(0..2), 0).is_none() && session.edit(&after, 0..2, "", None, None, |_| true).is_none());
    }

    #[test]
    fn a_revised_composition_is_placed_as_a_whole() {
        // An input method replaces its word on every key, and may cancel it.
        let (text, at) = ("مرحبا hello", "مرحبا ".len());
        let start = Session::at_caret(&line(text, true, &[]), at, false).unwrap();
        let mut now = (text.to_string(), start.clone());
        for word in ["ي", "يا", "يارب", "يا"] {
            let run = now.1.run();
            let e = now.1.edit(&now.0, run, word, Some(true), None, |_| true).unwrap();
            assert_eq!(seen(&e.text, true, &e.islands), format!("{}hello ابحرم", word.chars().rev().collect::<String>()));
            now = (e.text, e.session);
        }
        let e = now.1.edit(&now.0, now.1.run(), "", Some(true), None, |_| true).unwrap();
        assert_eq!((e.text.as_str(), e.caret, e.session.caret()), (text, at, start.caret()));
    }
}
