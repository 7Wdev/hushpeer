//! Who comes in by a link (M5c §3.4, §3.6): what a user's own devices know, in, and "in", "wait" or
//! "needs a new key" for each way, out. Pure, without a state of its own, so all own devices have the
//! same door whatever order they hear of things in.
//!
//! **What it promises** (`docs/reports/blocking-models/rule.py` is the same rule, with all its laws):
//! a way that nobody blocked has used is always open; nothing that a newcomer does opens anything; one
//! more block never opens anything. The last two hold for any number of people: each `w` is the
//! largest of some terms, each term grows with the `w` before it, a further word only adds terms, and
//! coming later only makes a 1 into [`DOOR_FACTOR`]. Every step below is monotone, the rounding too.
//!
//! Whole milliseconds, no floating point: an iPhone and a PC must not differ. In one and the same
//! millisecond everything goes against the one who comes back.
//!
//! `Debug` never shows an account, a group or the number of a copy.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use hp_wire::consts::{ACCOUNT_ID_LEN, DOOR_FACTOR, DOOR_FIRST, DOOR_HALF, DOOR_MAX, INTRO_REST};

const DAY_MS: u64 = 86_400_000;
const FIRST_MS: u64 = DOOR_FIRST.as_millis() as u64;
const MAX_MS: u64 = DOOR_MAX.as_millis() as u64;
const HALF_MS: u64 = DOOR_HALF.as_millis() as u64;
const REST_MS: [u64; 2] = [INTRO_REST[0].as_millis() as u64, INTRO_REST[1].as_millis() as u64];

/// `2^(30 - d/30)`, rounded, for `d` = 0 to 30 days.
const FADE: [u64; 31] = [
    1_073_741_824, 1_049_217_527, 1_025_253_365, 1_001_836_546, 978_954_568, 956_595_215, 934_746_550, 913_396_909,
    892_534_895, 872_149_370, 852_229_450, 832_764_503, 813_744_135, 795_158_194, 776_996_755, 759_250_125,
    741_908_828, 724_963_607, 708_405_415, 692_225_413, 676_414_963, 660_965_624, 645_869_148, 631_117_477,
    616_702_733, 602_617_224, 588_853_427, 575_403_996, 562_261_751, 549_419_675, 536_870_912,
];
/// After this long a word has no part in the next one any more, not even times [`DOOR_FACTOR`].
const FORGOTTEN_HALVES: u64 = 14;

const _: () = assert!(HALF_MS == 30 * DAY_MS, "FADE has one step for each day of DOOR_HALF");
const _: () = assert!(MAX_MS < 1 << 33, "halved: w * FADE fits 64 bits");
const _: () = assert!((DOOR_FACTOR * MAX_MS) >> FORGOTTEN_HALVES < FIRST_MS);

/// How somebody came in. The numbers of `Given` and `Public` are those of the link's keys
/// ([`crate::invitekey`]).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Way {
    /// A copy of the link that the user gave to somebody.
    Given(u32),
    /// A copy that stands in public.
    Public(u32),
    /// A common group, by its id.
    Group([u8; 32]),
    /// Introduced by this contact. Void as long as they are blocked themselves.
    Friend([u8; ACCOUNT_ID_LEN]),
}

/// An account that came in. One that comes by two ways, or again after an unblock, stands here for
/// each time. **Those of a blocked account have to outlive the contact** and to come back with a
/// backup: a block without them closes nothing.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Came {
    pub at_ms: u64,
    pub who: [u8; ACCOUNT_ID_LEN],
    pub way: Way,
}

/// A block that stands. If several own devices blocked the same account, **each of them belongs here**:
/// with the newest one alone, a second word would open the door sooner.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Blocked {
    pub at_ms: u64,
    pub who: [u8; ACCOUNT_ID_LEN],
    /// "This one keeps coming back."
    pub again: bool,
}

/// "Open now".
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Opened {
    pub at_ms: u64,
    /// "Let members write to me again" for this group; `None` for the public copies.
    pub group: Option<[u8; 32]>,
}

impl fmt::Debug for Way {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Way::Given(_) => "Given",
            Way::Public(_) => "Public",
            Way::Group(_) => "Group",
            Way::Friend(_) => "Friend",
        })
    }
}

impl fmt::Debug for Came {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Came({:?} at {})", self.way, self.at_ms)
    }
}

impl fmt::Debug for Blocked {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Blocked(again: {} at {})", self.again, self.at_ms)
    }
}

impl fmt::Debug for Opened {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Opened({} at {})", if self.group.is_some() { "a group" } else { "public" }, self.at_ms)
    }
}

/// What a newcomer gets.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    In,
    /// The door is shut: they come in by themselves later.
    Wait,
    /// This way is closed. They get the same answer as for a key that somebody made up.
    NewKey,
}

/// The door as it follows from everything that is known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Door {
    closed: BTreeSet<Way>,
    /// From when to when a friend's introductions don't count.
    rests: BTreeMap<Way, Vec<(u64, u64)>>,
    /// Public copies that a pest has used, and since when that is known.
    used: BTreeMap<Way, u64>,
    /// Each word: when, how long it shuts, and when that ends. Sorted.
    words: Vec<Word>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Word {
    at: u64,
    w: u64,
    until: u64,
}

/// `w`, halved for every [`DOOR_HALF`] of the gap; between two days on a straight line, so a little
/// above the curve and, but for rounding (under 3 ms), never below it.
fn halved(w: u64, gap: u64) -> u64 {
    let (halves, rest) = (gap / HALF_MS, gap % HALF_MS);
    // `rest` is less than 30 days, so `d` is at most 29
    let (d, part) = ((rest / DAY_MS) as usize, rest % DAY_MS);
    let (Some(&a), Some(&b)) = (FADE.get(d), FADE.get(d + 1)) else { return 0 };
    let w = w.min(MAX_MS).checked_shr(u32::try_from(halves).unwrap_or(u32::MAX)).unwrap_or(0);
    (w * (a - (a - b) * part / DAY_MS)) >> 30
}

impl Door {
    pub fn work_out(came: &[Came], blocked: &[Blocked], opened: &[Opened]) -> Self {
        let mut by: BTreeMap<&[u8; ACCOUNT_ID_LEN], Vec<(u64, Way)>> = BTreeMap::new();
        for c in came {
            by.entry(&c.who).or_default().push((c.at_ms, c.way));
        }
        // an op that is heard twice is one word
        let said: BTreeSet<(u64, &[u8; ACCOUNT_ID_LEN], bool)> = blocked.iter().map(|b| (b.at_ms, &b.who, b.again)).collect();
        let mut door = Self::default();
        let mut friends: BTreeMap<Way, Vec<(u64, Option<u64>)>> = BTreeMap::new();
        let mut groups: BTreeMap<[u8; 32], u64> = BTreeMap::new();
        let mut words: Vec<(u64, u64)> = Vec::new();
        for (at, who, again) in said {
            // whoever is blocked introduces nobody, by whatever way they came
            door.closed.insert(Way::Friend(*who));
            let Some(times) = by.get(who) else { continue };
            // every way this account has ever come by, not only the last one
            for way in times.iter().map(|(_, w)| *w).collect::<BTreeSet<_>>() {
                let last = times.iter().filter(|(t, w)| *w == way && *t <= at).map(|(t, _)| *t).max();
                match way {
                    Way::Given(_) => {
                        door.closed.insert(way);
                    }
                    _ if !again => {}
                    Way::Friend(_) => friends.entry(way).or_default().push((at, last)),
                    Way::Group(id) => {
                        let newest = groups.entry(id).or_default();
                        *newest = at.max(*newest);
                    }
                    Way::Public(_) => {
                        door.used.entry(way).or_insert(at); // `said` is in the order of time
                    }
                }
            }
            let public = times.iter().filter(|(t, w)| matches!(w, Way::Public(_)) && *t <= at).map(|(t, _)| *t).max();
            if let (true, Some(c)) = (again, public) {
                words.push((at, c));
            }
        }
        for (id, at) in groups {
            if !opened.iter().any(|o| o.group == Some(id) && o.at_ms > at) {
                door.closed.insert(Way::Group(id));
            }
        }
        for (way, said) in friends {
            let rest = |n: usize, at: u64, last: Option<u64>| {
                let fooled_again = said.iter().take(n).any(|(earlier, _)| last.is_some_and(|c| c >= *earlier));
                (at, at.saturating_add(REST_MS[usize::from(fooled_again)]))
            };
            let all = said.iter().enumerate().map(|(n, (at, last))| rest(n, *at, *last)).collect();
            door.rests.insert(way, all);
        }
        for (at, came) in words {
            let mut w = FIRST_MS;
            for before in door.words.iter().rev() {
                let gap = at.saturating_sub(before.at);
                if gap >= FORGOTTEN_HALVES * HALF_MS {
                    break;
                }
                let times = if came >= before.at { DOOR_FACTOR } else { 1 };
                w = w.max(times * halved(before.w, gap));
            }
            let w = w.min(MAX_MS);
            let end = at.saturating_add(w);
            let by_hand = opened.iter().filter(|o| o.group.is_none() && o.at_ms > at).map(|o| o.at_ms).min();
            door.words.push(Word { at, w, until: by_hand.map_or(end, |o| o.min(end)) });
        }
        door
    }

    /// What somebody who comes by this way gets.
    pub fn answer(&self, way: Way, now_ms: u64) -> Answer {
        if self.closed.contains(&way) || self.rests.get(&way).is_some_and(|r| r.iter().any(|(a, b)| *a <= now_ms && now_ms < *b)) {
            return Answer::NewKey;
        }
        let leads_to_the_door = self.used.get(&way).is_some_and(|since| *since <= now_ms);
        if leads_to_the_door && self.shut_at(now_ms) { Answer::Wait } else { Answer::In }
    }

    fn shut_at(&self, now_ms: u64) -> bool {
        self.words.iter().any(|w| w.at <= now_ms && now_ms < w.until)
    }

    /// When the door for used public copies opens by itself, if it's shut now. **For the user's eyes
    /// only:** a stranger is told that it's shut, never until when (§3.4).
    pub fn opens_at(&self, now_ms: u64) -> Option<u64> {
        let mut t = now_ms;
        for w in &self.words {
            if w.at <= t && t < w.until {
                t = w.until;
            }
        }
        (t > now_ms).then_some(t)
    }

    /// Whether the door still remembers a comeback, shut or open: the longest `w`, as it has faded by
    /// now, is [`DOOR_FIRST`] or more. Whoever came in as a stranger at such a time introduces nobody
    /// (§3.3).
    pub fn remembers(&self, now_ms: u64) -> bool {
        self.words.iter().any(|w| w.at <= now_ms && halved(w.w, now_ms - w.at) >= FIRST_MS)
    }
}

#[cfg(test)]
mod tests;
