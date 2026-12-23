//! The caret in mixed-direction text: what is typed appears where the caret is, and the caret
//! stands where the next letter will appear.
//!
//! A gap between two characters on screen is not one place in the text. Between "hello" and the
//! Arabic word on its left there are two: after the last letter of "hello", and before its first
//! (the Arabic sentence goes on to the left of "hello", and "hello" itself starts there). Which
//! one a letter must go to in order to appear in that gap depends on its language. So there are
//! two kinds of caret:
//!
//! - **A gap** the person pointed at (a click, an arrow key). [`Gap::place`] finds the place in
//!   the text where what is typed appears in that gap, with everything else staying where it is,
//!   and [`erase`] what Backspace and Delete remove there: the characters on either side of it.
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
    /// The gap is a word's that was selected: what is typed takes its place in the sentence.
    replaces: bool,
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
            replaces: false,
        })
    }

    /// The gap that `selected`, a stretch of the line that stands together on screen, leaves when
    /// it is typed over: the rest stays as it stood around it. `islands` are those of the text
    /// without it.
    pub fn over(line: &Line, selected: &Range<usize>, islands: Vec<Island>) -> Option<Gap> {
        if selected.is_empty() || selected.start < line.range.start || selected.end > line.range.end || *selected == line.range {
            return None;
        }
        let order = line.order();
        let ranks: Vec<usize> = selected.clone().filter_map(|o| order.get(&o).copied()).collect();
        let (rank, last) = (*ranks.iter().min()?, *ranks.iter().max()?);
        if last + 1 - rank != ranks.len() {
            return None;
        }
        let rest = order.iter().filter(|(o, _)| !selected.contains(o)).map(|(&o, &r)| {
            (if o < selected.start { o } else { o - selected.len() }, if r < rank { r } else { r - ranks.len() })
        });
        Some(Gap {
            order: rest.collect(),
            text: format!("{}{}", &line.text[..selected.start], &line.text[selected.end..]),
            range: line.range.start..line.range.end - selected.len(),
            rtl: line.rtl,
            islands,
            rank,
            at: selected.start,
            before: true,
            replaces: true,
        })
    }

    /// [`Gap::place`] for what is typed over a selection: at its place in the text, wherever the
    /// sentence puts that on screen ("Turbo" of "GPT-4 Turbo" replaced by an Arabic word reads
    /// after "GPT-4"), as long as nothing else moves; else, by structure, where the selection was.
    fn replace(&self, run: &str, typing_rtl: Option<bool>, memory: Option<&PhraseMemory>, direction: impl Fn(&str) -> bool) -> Option<Placed> {
        let core = 0..run.len();
        [By::Rules { before: true }, By::Rules { before: false }, By::Structure]
            .into_iter()
            .filter_map(|by| self.attempt(run, &core, self.at, by, false, typing_rtl, memory))
            .find(|(_, after, _)| direction(after) == self.rtl)
            .map(|(_, _, placed)| placed)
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
        // One space away counts: the word typed there may be what the phrase's last mark hangs on
        // ("سلام! |How was your trip?").
        let space = |k: usize| slice.as_bytes().get(k) == Some(&b' ');
        let left = phrase(&|r| r.end == at).or_else(|| phrase(&|r| r.end + 1 == at && space(r.end)));
        let right = phrase(&|r| r.start == at).or_else(|| phrase(&|r| r.start == at + 1 && space(at)));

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
        if self.replaces {
            return self.replace(run, typing_rtl, memory, direction);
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
    /// What was selected when the first key was pressed, in the text with it.
    over: Option<Range<usize>>,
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
        Some(Session { gap: Rc::new(Gap::at_caret(line, at, before)?), run: at..at, over: None })
    }

    /// Typing starts over the selection `selected` ([`Gap::over`]); the first edit is one of the
    /// empty run at its start.
    pub fn over_selection(line: &Line, selected: &Range<usize>, islands: Vec<Island>) -> Option<Session> {
        let run = selected.start..selected.start;
        Some(Session { gap: Rc::new(Gap::over(line, selected, islands)?), run, over: Some(selected.clone()) })
    }

    /// Whether this is typing over the selection `selected` that has not begun.
    pub fn starts_over(&self, selected: &Range<usize>) -> bool {
        self.over.as_ref() == Some(selected) && self.run.is_empty()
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
            .then(|| Session { gap: self.gap.clone(), run: self.run.start..self.run.end - range.len() + length, over: None })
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
                session: Session { gap: self.gap.clone(), run: at..at, over: None },
            });
        }
        let placed = self.gap.place(&run, typing_rtl, memory, direction)?;
        Some(Edited {
            text: with_inserted(&self.gap.text, placed.at, &run),
            islands: placed.islands,
            caret: placed.at + range.start - self.run.start + typed.len(),
            session: Session { gap: self.gap.clone(), run: placed.at..placed.at + run.len(), over: None },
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

/// What Backspace or Delete removes at a caret in a gap ([`erase`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Erase {
    /// The place in the text the key removes from: back from there (`back`), or on from there.
    pub from: usize,
    pub back: bool,
    /// The caret afterwards, in the text as it was: against the character on the other side of
    /// the gap, which stays, or at the end of the line against the one next to what goes. The
    /// offset, and whether it is the character before it. `None` when there is neither: the caret
    /// is where the text was removed.
    pub stays: Option<(usize, bool)>,
    /// The side of the gap Backspace removes from (`true`: the right), for the next press.
    pub side: bool,
}

/// What Backspace (`backspace`) or Delete removes with the caret at `at` in a gap the person
/// pointed at: a character next to the caret on screen, never one at the other end of a word.
///
/// Backspace removes what ends at the gap, Delete what is on the other side. In a run of one
/// direction that is what every editor does. Where two directions meet it is not:
///
/// - "hello|" with an Arabic word ending on the other side: both end there, and Backspace takes
///   the one the caret belongs to, the one clicked (or `last`, just typed);
/// - "|hello" with an Arabic word beginning on the other side: neither does, and what stands
///   before "hello" in the text is on its far side. Backspace goes the way it goes in the
///   language being typed: to the left in English, to the right in Arabic.
///
/// A key pressed again goes on the same way (`side`, from [`Erase::side`]) while it could go
/// either way. At the end of the line, past an embedded word, Backspace removes the last
/// character of the text, as after End: the caret looks the same.
pub fn erase(
    line: &Line, at: usize, before: bool, backspace: bool, typing_rtl: Option<bool>, side: Option<bool>, last: Option<usize>,
) -> Option<Erase> {
    let slice = line.slice();
    let islands = line.local_islands();
    let start = line.range.start;
    let spot = caret_spot(slice, line.rtl, &islands, line.memory, at.checked_sub(start)?, before)?;
    let order = screen_order(slice, line.rtl, &islands, line.memory);
    let ranks = slice[spot.anchor.clone()].char_indices().filter_map(|(i, _)| order.get(&(spot.anchor.start + i)).copied());
    let gap = if spot.right { ranks.max()? + 1 } else { ranks.min()? };
    let display = display_line_with(slice, line.rtl, &islands, line.memory);
    // The character with a rank, whole, and whether it reads right to left.
    let character = |rank: usize| {
        let offset = order.iter().find(|(_, r)| **r == rank).map(|(&o, _)| o)?;
        let (from, cluster) = crate::edit_units::graphemes(slice).take_while(|(i, _)| *i <= offset).last()?;
        let rtl = display.level_at(from).map_or(line.rtl, |l| l % 2 == 1);
        Some((start + from..start + from + cluster.len(), rtl))
    };
    let left = gap.checked_sub(1).and_then(character);
    let right = character(gap);
    // Past the ends of the line the paragraph goes on, in its direction.
    let left_ends = left.as_ref().map_or(!line.rtl, |c| !c.1);
    let right_ends = right.as_ref().map_or(line.rtl, |c| c.1);
    let at_end = if line.rtl { left.is_none() } else { right.is_none() };
    let holds = |c: &Option<(Range<usize>, bool)>, offset: usize| c.as_ref().is_some_and(|c| c.0.contains(&offset));
    let typed_side = last.and_then(|o| if holds(&right, o) { Some(true) } else { holds(&left, o).then_some(false) });
    let (side, end) = match (typed_side, left_ends, right_ends) {
        (Some(side), ..) => (side, false),
        (None, true, false) => (false, false),
        (None, false, true) => (true, false),
        // The caret belongs to the character on the left when it is on that one's right edge.
        (None, true, true) => (side.unwrap_or(!spot.right), false),
        (None, false, false) if at_end => (line.rtl, true),
        (None, false, false) => (side.or(typing_rtl).unwrap_or(line.rtl), false),
    };
    let (gone, other, gone_right) = if side == backspace { (&right, &left, true) } else { (&left, &right, false) };
    let (from, back) = match gone {
        _ if backspace && end => (line.range.end, true),
        Some((c, rtl)) if *rtl == gone_right => (c.end, true),
        Some((c, _)) => (c.start, false),
        // Nothing on that side: the end of the line, or its beginning.
        None if gone_right == line.rtl => (line.range.start, backspace),
        None => (line.range.end, backspace),
    };
    // The edge of `c` at the gap, when it is on the right of it or on the left.
    let edge = |c: &(Range<usize>, bool), right: bool| if c.1 == right { (c.0.end, true) } else { (c.0.start, false) };
    let removes = |c: &(Range<usize>, bool)| if back { c.0.end == from } else { c.0.start == from };
    let stays = match (other, gone) {
        (Some(c), _) if !removes(c) => Some(edge(c, !gone_right)),
        (_, Some(c)) if !removes(c) => Some(edge(c, gone_right)),
        // A vowel or an accent goes before its letter: the letter is still there.
        (_, Some(c)) if back && backspace && crate::edit_units::backspace_start(line.text, from) > c.0.start => None,
        (_, Some(c)) => {
            let ranks = c.0.clone().filter_map(|o| order.get(&(o.checked_sub(start)?)).copied());
            let beyond = if gone_right { ranks.max().map(|r| r + 1) } else { ranks.min().and_then(|r| r.checked_sub(1)) };
            beyond.and_then(character).map(|c| edge(&c, gone_right))
        }
        _ => None,
    };
    Some(Erase { from, back, stays, side })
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

    /// The text after a key, its caret, what the key did and what it removed.
    type Pressed = (String, (usize, bool), Erase, Range<usize>);

    /// One press of a deleting key at a gap: the text and the caret after it, and what it did.
    fn press(text: &str, rtl: bool, (at, before): (usize, bool), backspace: bool, language: bool, side: Option<bool>) -> Option<Pressed> {
        use crate::edit_units::{next_cluster, previous_cluster};
        let e = erase(&line(text, rtl, &[]), at, before, backspace, Some(language), side, None)?;
        let range = if e.back { previous_cluster(text, e.from)..e.from } else { e.from..next_cluster(text, e.from) };
        let (offset, before) = e.stays.unwrap_or((range.start, e.back));
        let offset = if offset >= range.end { offset - range.len() } else { offset };
        Some((format!("{}{}", &text[..range.start], &text[range.end..]), (offset, before && offset > 0), e, range))
    }

    #[test]
    fn deleting_at_a_gap_removes_what_touches_the_caret() {
        // Every gap of the messages, from both sides, in both languages: each key removes a
        // character next to the caret, the two keys not the same one, and the caret stays
        // against what is on its other side.
        let step = if cfg!(debug_assertions) { 20 } else { 1 };
        let (mut presses, mut at_the_end) = (0, 0);
        for &(text, rtl) in DEVELOPMENT.iter().chain(LABELLED).step_by(step) {
            let places: Vec<usize> = crate::edit_units::graphemes(text).map(|(i, _)| i).chain([text.len()]).collect();
            for (at, before, language) in places.iter().flat_map(|&at| [(at, true, true), (at, true, false), (at, false, true), (at, false, false)]) {
                let shown = line(text, rtl, &[]);
                let order = shown.order();
                let Some(gap) = shown.gap(&order, at, before) else { continue };
                // The gap in front of the paragraph's end: nothing on that side.
                let end = if rtl { gap == 0 } else { gap == order.len() };
                let start = if rtl { gap == order.len() } else { gap == 0 };
                let ranks = |r: &Range<usize>| {
                    let v: Vec<usize> = r.clone().filter_map(|o| order.get(&o).copied()).collect();
                    (v.iter().min().copied().unwrap_or(0), v.iter().max().map_or(0, |m| m + 1))
                };
                let mut gone = Vec::new();
                for backspace in [true, false] {
                    let (after, caret, _, range) = press(text, rtl, (at, before), backspace, language, None).unwrap();
                    if range.is_empty() {
                        assert!(if backspace { start } else { end }, "{text:?} {at} {before}: nothing removed");
                        continue;
                    }
                    presses += 1;
                    let (from, to) = ranks(&range);
                    let touches = from == gap || to == gap;
                    let by_the_text = (backspace && end && range.end == text.len()) || (!backspace && start && range.start == 0);
                    assert!(touches || by_the_text, "{text:?} {at} {before} backspace {backspace}: removed {:?}", &text[range.clone()]);
                    at_the_end += usize::from(!touches);
                    gone.push(range.clone());
                    // What was on the other side is there still, unless the line reads otherwise
                    // without the character (a number that joins another phrase).
                    let now = line(&after, rtl, &[]);
                    let after_order = now.order();
                    let kept = |o: usize| if o < range.start { o } else { o + range.len() };
                    let mut old: Vec<(usize, usize)> = order.iter().filter(|(o, _)| !range.contains(o)).map(|(&o, &r)| (r, o)).collect();
                    let mut new: Vec<(usize, usize)> = after_order.iter().map(|(&o, &r)| (r, kept(o))).collect();
                    old.sort_unstable();
                    new.sort_unstable();
                    if old.iter().map(|x| x.1).eq(new.iter().map(|x| x.1)) && !after.is_empty() {
                        let expected = if touches { from } else if end == rtl { 0 } else { after_order.len() };
                        let drawn = now.gap(&after_order, caret.0, caret.1);
                        assert_eq!(drawn, Some(expected), "{text:?} {at} {before} backspace {backspace}: the caret moved");
                    }
                }
                assert!(gone.len() < 2 || gone[0] != gone[1] || text[gone[0].clone()].len() == text.len(), "{text:?} {at} {before}");
            }
        }
        println!("{presses} presses, {at_the_end} at the end of the line");
        assert!(at_the_end * 50 < presses, "{at_the_end} of {presses}");
    }

    #[test]
    fn deleting_goes_on_the_way_it_began() {
        let hold = |text: &str, rtl: bool, caret: (usize, bool), backspace: bool, language: bool, times: usize| {
            let mut now = (text.to_string(), caret, None);
            for _ in 0..times {
                let (after, caret, e, _) = press(&now.0, rtl, now.1, backspace, language, now.2).unwrap();
                now = (after, caret, Some(e.side));
            }
            now.0
        };
        let text = "عندي meeting بكرة";
        let meeting = "عندي ".len();
        // On the left edge of "meeting": Backspace goes right in Arabic, left in English.
        assert_eq!(hold(text, true, (meeting, false), true, true, 7), "عندي  بكرة");
        assert_eq!(hold(text, true, (meeting, false), true, false, 5), "عندي meeting");
        // From inside the word it goes on to the left past its beginning, also in Arabic.
        assert_eq!(hold(text, true, (meeting + 2, true), true, true, 7), "عندي eting");
        // On its right edge: the side that was clicked.
        assert_eq!(hold(text, true, (meeting + 7, true), true, true, 3), "عندي meet بكرة");
        assert_eq!(hold(text, true, (meeting, true), true, false, 3), "عنmeeting بكرة");
        // Delete is the other way around.
        assert_eq!(hold(text, true, (meeting, false), false, false, 7), "عندي  بكرة");
        assert_eq!(hold(text, true, (meeting, false), false, true, 5), "عندي meeting");
        // The end of the line is the end of the text.
        let text = "عندي اليوم meeting";
        assert_eq!(hold(text, true, ("عندي اليوم ".len(), false), true, true, 3), "عندي اليوم meet");
    }

    /// Every word of the messages selected and typed over, letter by letter: the new one takes its
    /// place in the sentence, and nothing else changes places on screen.
    #[test]
    fn typing_over_a_selection_takes_its_place() {
        let step = if cfg!(debug_assertions) { 40 } else { 1 };
        let (mut all, mut apart, mut elsewhere) = (0, 0, 0);
        for &(text, rtl) in DEVELOPMENT.iter().chain(LABELLED).step_by(step) {
            let mut start = 0;
            for word in text.split(' ') {
                let selected = start..start + word.len();
                start = selected.end + 1;
                if selected.is_empty() || selected.len() == text.len() {
                    continue;
                }
                for typed in ["نعم", "yes", "25"] {
                    all += 1;
                    let Some(over) = Session::over_selection(&line(text, rtl, &[]), &selected, Vec::new()) else {
                        apart += 1;
                        continue;
                    };
                    assert!(over.starts_over(&selected));
                    let rest = over.gap.order.clone();
                    let language = typed.chars().find_map(strong_direction).or(Some(rtl));
                    let (mut now, mut islands, mut session) = (over.gap.text.clone(), Vec::new(), over);
                    for c in typed.chars() {
                        let end = session.run().end;
                        let e = session.edit(&now, end..end, &c.to_string(), language, None, |_| rtl);
                        let e = e.unwrap_or_else(|| panic!("no place for {typed:?} over {word:?} in {text:?}"));
                        (now, islands, session) = (e.text, e.islands, e.session);
                    }
                    let run = session.run();
                    elsewhere += usize::from(run.start != selected.start);
                    let order = screen_order(&now, rtl, &islands, None);
                    let screen = |ranks: Vec<(usize, usize)>| {
                        let mut ranks: Vec<_> = ranks.into_iter().filter(|(_, o)| !text_at(&session.gap.text, *o).is_whitespace()).collect();
                        ranks.sort_unstable();
                        ranks.into_iter().map(|(_, o)| o).collect::<Vec<_>>()
                    };
                    let stays = screen(rest.iter().map(|(&o, &r)| (r, o)).collect());
                    let after = order.iter().filter(|(o, _)| !run.contains(o));
                    let after = screen(after.map(|(&o, &r)| (r, if o < run.start { o } else { o - run.len() })).collect());
                    assert_eq!(after, stays, "{typed:?} over {word:?} in {text:?}: {now:?}");
                }
            }
        }
        println!("{all} words typed over, {apart} in pieces on screen, {elsewhere} written elsewhere");
        assert!(all > 0 && apart * 50 < all && elsewhere * 50 < all, "{apart}, {elsewhere} of {all}");
    }

    /// A word typed between two sentences leaves the second one its question mark.
    #[test]
    fn a_word_typed_before_a_sentence_leaves_its_mark() {
        let text = "سلام! How was your trip to Dubai?";
        let was = seen(text, true, &[]);
        assert!(was.starts_with("How was your trip to Dubai? "), "{was}");
        for (at, before) in [(9, true), (9, false), (10, true)] {
            for (word, shown, rtl) in [("نعم", "معن", true), ("yes", "yes", false)] {
                let gap = Gap::at_caret(&line(text, true, &[]), at, before).unwrap();
                let placed = gap.place(word, Some(rtl), None, |_| true).unwrap();
                let now = with_inserted(text, placed.at, word);
                let mut expected: Vec<char> = was.chars().collect();
                expected.splice(gap.rank..gap.rank, shown.chars());
                let expected: String = expected.into_iter().collect();
                assert_eq!(seen(&now, true, &placed.islands).replace(' ', ""), expected.replace(' ', ""), "{word} at {at}");
            }
        }
    }

    /// A bare number typed over a word stands where the word stood, also next to other numbers,
    /// whichever language is being typed.
    #[test]
    fn a_number_typed_over_a_word_does_not_join_its_neighbour() {
        let messages = [
            ("الساعة 3 العصر", true), ("رقم 12 شارع 7", true), ("room 12 floor 3", false), ("شفت iPhone 15 جديد", true),
            ("بين 10 و 20 شخص", true), ("عندي meeting 5 بكرة", true), ("الرقم 055 1234 صحيح", true), ("בין 10 ל 20 איש", true),
            ("I need 3 تفاح 5", false), ("اشتري 2 كيلو 3 علب", true), ("GPT 4 احسن من GPT 3", true),
        ];
        for (text, rtl) in messages {
            let mut start = 0;
            for word in text.split(' ') {
                let selected = start..start + word.len();
                start = selected.end + 1;
                if word.starts_with(|c: char| c.is_ascii_digit()) {
                    continue;
                }
                let rank = line(text, rtl, &[]).order().iter().filter(|(o, _)| selected.contains(o)).map(|(_, r)| *r).min().unwrap();
                let mut expected: Vec<char> = seen(text, rtl, &[]).chars().collect();
                expected.splice(rank..rank + word.chars().count(), "88".chars());
                for language in [true, false] {
                    let mut session = Session::over_selection(&line(text, rtl, &[]), &selected, Vec::new()).unwrap();
                    let (mut now, mut islands) = (session.gap.text.clone(), Vec::new());
                    for digit in ["8", "8"] {
                        let end = session.run().end;
                        let e = session.edit(&now, end..end, digit, Some(language), None, |_| rtl).unwrap();
                        (now, islands, session) = (e.text, e.islands, e.session);
                    }
                    assert_eq!(seen(&now, rtl, &islands), expected.iter().collect::<String>(), "over {word:?} in {text:?}");
                }
            }
        }
    }

    fn text_at(text: &str, offset: usize) -> char {
        text[offset..].chars().next().unwrap()
    }
}
