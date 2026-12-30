//! Who comes in by a link (M5c §3.4, §3.6): what a user's own devices know and this one's clock, in,
//! and "in", "wait" or "needs a new key" for each way, out. Pure, without a state of its own, so all
//! own devices have the same door whatever order they hear of things in.
//!
//! **What it promises** (`docs/reports/blocking-models/rule.py` is the same rule, with all its laws):
//! a way that nobody blocked has used is always open; nothing that a newcomer does opens anything; one
//! more block never opens anything. The last two hold for any number of people: each `w` is the
//! largest of some terms, each term grows with the `w` before it, a further word only adds terms, and
//! coming later only makes a 1 into [`DOOR_FACTOR`]. Every step below is monotone, the rounding too.
//!
//! **A clock may be wrong,** so the time in an op isn't all that counts (orch and the reference, 8231174653):
//! 1. A time that lies ahead of this device's clock counts as now, until the clock gets there.
//! 2. "Open now" ends exactly the words whose op id is below its own, whatever the times are.
//! 3. An account came after an earlier word if one of its ways in has a time at or after that word's,
//!    **or a counter that isn't below that word's**: a way in has the highest one that its device knew then.
//! 4. While a word about an account stands, **every way in that is known of it counts, whenever that was**
//!    (orch, 8237161753). By a device that is ahead he came "tomorrow", and one that hadn't heard of the
//!    word may have let him in after it.
//!
//! So nothing has to find out which clock is right. A device that is ahead shuts for as much longer, and
//! one tap of the user's ends that.
//!
//! Whole milliseconds, no floating point: an iPhone and a PC must not differ. In one and the same
//! millisecond everything goes against the one who comes back.
//!
//! `Debug` never shows an account, a group or the number of a copy.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use hp_wire::consts::{ACCOUNT_ID_LEN, DOOR_FACTOR, DOOR_FIRST, DOOR_HALF, DOOR_MAX, INTRO_REST};
use hp_wire::sync::OpId;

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
    pub id: OpId,
    pub at_ms: u64,
    pub who: [u8; ACCOUNT_ID_LEN],
    pub way: Way,
}

/// A block that stands. If several own devices blocked the same account, **each of them belongs here**:
/// with the newest one alone, a second word would open the door sooner.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Blocked {
    pub id: OpId,
    pub at_ms: u64,
    pub who: [u8; ACCOUNT_ID_LEN],
    /// "This one keeps coming back."
    pub again: bool,
}

/// "Open now". It ends the words that the device had heard when the user tapped it, so its id says
/// which, and no time.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Opened {
    pub id: OpId,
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
        write!(f, "Opened({})", if self.group.is_some() { "a group" } else { "public" })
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

/// The door as it follows from everything that is known, at one moment by this device's clock.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Door {
    now: u64,
    closed: BTreeSet<Way>,
    /// Until when a friend's introductions don't count.
    rests: BTreeMap<Way, u64>,
    /// Public copies that a pest has used.
    used: BTreeSet<Way>,
    /// Until when it's shut; not after `now`: it's open.
    shut_until: u64,
    remembers: bool,
}

/// One time that an account came in, by the clock of the door.
#[derive(Clone, Copy)]
struct Entry {
    at: u64,
    counter: u64,
}

/// One word about an account: when, and every time that it came in.
struct Word {
    at: u64,
    counter: u64,
    /// The user has opened the door since.
    open: bool,
    came: Vec<Entry>,
}

impl Word {
    fn came_after(&self, before: &Word) -> bool {
        self.came.iter().any(|c| c.at >= before.at || c.counter >= before.counter)
    }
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
    /// The door on a device whose clock shows `now_ms`, from all that it knows.
    pub fn work_out(came: &[Came], blocked: &[Blocked], opened: &[Opened], now_ms: u64) -> Self {
        // a time that lies ahead counts as now: such a word shuts for its whole time, and it changes no other
        let shown = |at_ms: u64| at_ms.min(now_ms);
        let mut by: BTreeMap<&[u8; ACCOUNT_ID_LEN], Vec<(Way, Entry)>> = BTreeMap::new();
        for c in came {
            by.entry(&c.who).or_default().push((c.way, Entry { at: shown(c.at_ms), counter: c.id.counter }));
        }
        // an op that is heard twice is one word
        let said: BTreeSet<(u64, OpId, &[u8; ACCOUNT_ID_LEN], bool)> = blocked.iter().map(|b| (shown(b.at_ms), b.id, &b.who, b.again)).collect();
        let ended = |id: OpId, group: Option<[u8; 32]>| opened.iter().any(|o| o.group == group && o.id > id);
        let (mut closed, mut used) = (BTreeSet::new(), BTreeSet::new());
        let mut friends: BTreeMap<Way, Vec<Word>> = BTreeMap::new();
        let mut words: Vec<Word> = Vec::new();
        for (at, id, who, again) in said {
            // whoever is blocked introduces nobody, by whatever way they came
            closed.insert(Way::Friend(*who));
            let Some(entries) = by.get(who) else { continue };
            let word = |by_this: &dyn Fn(&Way) -> bool| Word { at, counter: id.counter, open: false, came: entries.iter().filter(|(w, _)| by_this(w)).map(|(_, e)| *e).collect() };
            // every way this account has ever come by, not only the last one
            for way in entries.iter().map(|(w, _)| *w).collect::<BTreeSet<_>>() {
                match way {
                    Way::Given(_) => {
                        closed.insert(way);
                    }
                    _ if !again => {}
                    Way::Friend(_) => friends.entry(way).or_default().push(word(&|w| *w == way)),
                    Way::Group(group) => {
                        if !ended(id, Some(group)) {
                            closed.insert(way);
                        }
                    }
                    Way::Public(_) => {
                        used.insert(way);
                    }
                }
            }
            let public = word(&|w| matches!(w, Way::Public(_)));
            if again && !public.came.is_empty() {
                words.push(Word { open: ended(id, None), ..public });
            }
        }
        let rests = friends
            .into_iter()
            .map(|(way, said)| {
                let rest = |(n, w): (usize, &Word)| w.at.saturating_add(REST_MS[usize::from(said.iter().take(n).any(|before| w.came_after(before)))]);
                (way, said.iter().enumerate().map(rest).max().unwrap_or(0))
            })
            .collect();
        let mut door = Self { now: now_ms, closed, rests, used, shut_until: 0, remembers: false };
        let mut shut: Vec<u64> = Vec::with_capacity(words.len());
        for (n, word) in words.iter().enumerate() {
            let mut w = FIRST_MS;
            for (before, long) in words.iter().zip(&shut).take(n).rev() {
                let gap = word.at.saturating_sub(before.at);
                if gap >= FORGOTTEN_HALVES * HALF_MS {
                    break;
                }
                let times = if word.came_after(before) { DOOR_FACTOR } else { 1 };
                w = w.max(times * halved(*long, gap));
            }
            let w = w.min(MAX_MS);
            shut.push(w);
            if !word.open {
                door.shut_until = door.shut_until.max(word.at.saturating_add(w));
            }
            door.remembers |= halved(w, now_ms - word.at) >= FIRST_MS;
        }
        door
    }

    /// What somebody who comes by this way gets.
    pub fn answer(&self, way: Way) -> Answer {
        if self.closed.contains(&way) || self.rests.get(&way).is_some_and(|until| self.now < *until) {
            return Answer::NewKey;
        }
        if self.used.contains(&way) && self.opens_at().is_some() { Answer::Wait } else { Answer::In }
    }

    /// When the door for used public copies opens by itself, if it's shut. **For the user's eyes only:**
    /// a stranger is told that it's shut, never until when (§3.4). For a word that lies ahead of this
    /// clock it moves on with it.
    pub fn opens_at(&self) -> Option<u64> {
        (self.now < self.shut_until).then_some(self.shut_until)
    }

    /// Whether the door still remembers a comeback, shut or open: the longest `w`, as it has faded by
    /// now, is [`DOOR_FIRST`] or more. Whoever came in as a stranger at such a time introduces nobody
    /// (§3.3).
    pub fn remembers(&self) -> bool {
        self.remembers
    }
}

#[cfg(test)]
mod tests;
