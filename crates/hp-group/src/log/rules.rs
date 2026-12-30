//! Which operations count (docs/spec/M5b-groups.md §6.3). The numbers in the comments are those of
//! its rules.
//!
//! The order of work is the spec's: the reigns first, which hang on no verdict; then level 1, 2
//! and 3, and within each those first that others have seen. An operation has a greater number
//! than all that it has seen, so "in the order of the numbers" is such an order.

use std::collections::{BTreeMap, BTreeSet};

use hp_wire::consts::GROUP_MAX_MEMBERS;

use super::graph::Log;
use super::mask::Mask;
use super::op::{AccountId, Body, Op, OpHash, Role, Who};

/// With what right an operation was made (rule 3).
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Level {
    /// 1: by the owner of its reign.
    Owner,
    /// 2
    Admin,
    /// 3
    Member,
}

/// Whose key signed an operation (layouts §4.3).
pub trait Keys {
    /// Whether the key that signed `op` is known to be its author's, for an operation of this
    /// level. A key may be good for what a member does and not for what an admin or an owner does.
    ///
    /// Asked with [`Level::Owner`] for `TransferOwner` and `Accept`, with [`Level::Member`] for
    /// `Devices` and `Leave`, and otherwise with the level that rule 3 gives. Never asked for
    /// `Create`, whose key is right by definition.
    fn known(&self, op: &Op, level: Level) -> bool;
}

/// Every key is known, as if there were a session with every device.
pub struct AllKnown;

impl Keys for AllKnown {
    fn known(&self, _: &Op, _: Level) -> bool {
        true
    }
}

/// What became of an operation.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verdict {
    /// By rule 2, whoever its author is. That it stands doesn't mean that it does anything: an
    /// offer that nobody took, an `Accept` that wasn't the first, the owner's own `Leave`.
    Always,
    /// Its author had the right to it, and nothing makes it void.
    Stands(Level),
    /// Rule 4: its author had no right to it.
    NoRight,
    /// Rule 5.
    Void(Reason),
    /// Nobody can tell yet whose key signed it. It's in the log, and has no effect.
    KeyUnknown,
    /// `RotateSecret`: §4 says which counts.
    NotJudged,
}

/// Why an operation is void (rule 5).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Reason {
    /// (a) Its device was revoked.
    Revoked,
    /// (b) Its author has left.
    Left,
    /// (c) The author's reign was over.
    ReignOver,
    /// (d) Its author was removed or muted, or has lost the admin role, at the same moment.
    ActedAgainst,
    /// (e) Members may no longer add, decided at the same moment.
    AddingClosed,
}

/// Somebody who is in the group.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Person {
    pub role: Role,
    pub muted: bool,
}

/// The group as it is (rule 8).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct State {
    /// The owner of each reign, the present one last.
    pub owners: Vec<AccountId>,
    /// Who is in, the owner among them.
    pub people: BTreeMap<AccountId, Person>,
    /// Who would be in if the group weren't full (6g). They wait as a join request.
    pub no_room: BTreeSet<AccountId>,
    pub write: Who,
    pub add: Who,
    /// 0 is off.
    pub timer_s: u32,
    /// The operations that give the name, the description and the picture.
    pub name: OpHash,
    pub description: OpHash,
    pub picture: Option<OpHash>,
}

struct Reign {
    /// The owner's number.
    owner: usize,
    /// The `Accept`s that start it; empty for the first reign, whose start everybody has seen.
    starts: Vec<usize>,
    /// The one that came first.
    first: usize,
    /// The offers that ended it; empty while it lasts.
    ending: Vec<usize>,
}

/// The operations about one account, by their places in `Log::about`.
struct About {
    ops: Vec<usize>,
    /// For each, those that have seen it, and those that it has seen.
    after: Vec<Mask>,
    before: Vec<Mask>,
    adds: Mask,
    promotions: Mask,
    demotions: Mask,
    removes: Mask,
    leaves: Mask,
    mutes: Mask,
    unmutes: Mask,
    // filled as the work goes on
    stand: Mask,
    level1: Mask,
    level2: Mask,
}

impl About {
    /// Whether one of `others` is beside the one at `p`.
    fn beside_any(&self, p: usize, others: &Mask) -> bool {
        others.iter().any(|q| q != p && !self.after[p].has(q) && !self.before[p].has(q))
    }
}

/// What the operations about somebody come to.
struct Found {
    role: Role,
    muted: bool,
    /// 6(g): the smallest (level, depth, hash) of their remaining `Add`s and promotions, or
    /// nothing, which comes first. After it the account, so that no two are equal.
    rank: (Option<(Level, u32, OpHash)>, AccountId),
}

/// The log with a verdict on each operation.
pub struct Judged<'a> {
    pub(super) log: &'a Log,
    reigns: Vec<Reign>,
    /// The reign of each operation.
    reign_of: Vec<usize>,
    about: Vec<About>,
    pub(super) stands: Vec<bool>,
    verdicts: Vec<Verdict>,
    levels: Vec<Option<Level>>,
    /// The `SetPolicy`s, `SetTimer`s and `SetProfile`s that stand; ascending once level 2 is done.
    settings: Vec<usize>,
    /// `Add`s and promotions that stand, by (level, depth, hash).
    gives: BTreeSet<(Level, u32, OpHash, usize)>,
    cap: usize,
    state: State,
}

impl Log {
    /// Applies the rules to everything in the log.
    pub fn judge(&self, keys: &impl Keys) -> Judged<'_> {
        self.judge_with_room(keys, GROUP_MAX_MEMBERS as usize)
    }

    /// As [`Log::judge`], for a group of at most `cap` people. For tests: every app has to use the
    /// same number.
    pub fn judge_with_room(&self, keys: &impl Keys, cap: usize) -> Judged<'_> {
        let n = self.nodes.len();
        let create = self.nodes[0].op.hash;
        let mut j = Judged {
            log: self,
            reigns: Vec::new(),
            reign_of: vec![0; n],
            about: Vec::new(),
            stands: vec![false; n],
            verdicts: vec![Verdict::NoRight; n],
            levels: vec![None; n],
            settings: Vec::new(),
            gives: BTreeSet::new(),
            cap,
            state: State {
                owners: Vec::new(),
                people: BTreeMap::new(),
                no_room: BTreeSet::new(),
                write: Who::All,
                add: Who::Admins,
                timer_s: 0,
                name: create,
                description: create,
                picture: None,
            },
        };
        j.always(keys);
        j.find_reigns();
        j.sort_by_person();
        j.level_one(keys);
        j.level_two(keys);
        j.level_three(keys);
        j.sum_up();
        j
    }
}

impl<'a> Judged<'a> {
    pub fn state(&self) -> &State {
        &self.state
    }

    pub fn verdict(&self, op: &OpHash) -> Option<Verdict> {
        self.log.number(op).map(|o| self.verdicts[o])
    }

    /// The first `Accept` of each reign but the first one, which had none. With the operations
    /// it's all that another device needs for the same state ([`Log::take_over`]).
    pub fn first_accepts(&self) -> Vec<OpHash> {
        self.reigns[1..].iter().map(|r| self.log.nodes[r.first].op.hash).collect()
    }

    /// The number of the reign that an operation belongs to, from 0.
    pub fn reign(&self, op: &OpHash) -> Option<usize> {
        self.log.number(op).map(|o| self.reign_of[o])
    }

    fn body(&self, o: usize) -> &'a Body {
        &self.log.nodes[o].op.body
    }

    // ---- rule 2 ----

    fn always(&mut self, keys: &impl Keys) {
        for (o, node) in self.log.nodes.iter().enumerate() {
            let level = match node.op.body {
                Body::Create { .. } => None,
                Body::TransferOwner { .. } | Body::Accept { .. } => Some(Level::Owner),
                Body::Devices { .. } | Body::Leave { .. } => Some(Level::Member),
                Body::RotateSecret => {
                    self.verdicts[o] = Verdict::NotJudged;
                    continue;
                }
                _ => continue,
            };
            self.stands[o] = level.is_none_or(|l| keys.known(&node.op, l));
            self.verdicts[o] = if self.stands[o] { Verdict::Always } else { Verdict::KeyUnknown };
        }
    }

    // ---- rule 1 ----

    /// Whether an operation has seen a `Devices` that revokes its own device.
    fn knew_it_was_revoked(&self, o: usize) -> bool {
        self.revocations(o).iter().any(|&d| self.stands[d] && self.log.sees(o, d))
    }

    /// The `Devices` of the author's account that revoke the author's device.
    fn revocations(&self, o: usize) -> &'a [usize] {
        let node = &self.log.nodes[o];
        self.log.revokes.get(&(node.author, node.op.device)).map_or(&[], Vec::as_slice)
    }

    fn find_reigns(&mut self) {
        // (the `Accept`, its offer), of those that can be good for any reign
        let mut accepts: Vec<(usize, usize)> = Vec::new();
        for a in self.log.accepts() {
            let Body::Accept { offer } = self.body(a) else { continue };
            let Some(t) = self.log.number(offer) else { continue };
            let Body::TransferOwner { to } = self.body(t) else { continue };
            if self.stands[a]
                && self.stands[t]
                && *to == self.log.nodes[a].op.account
                && self.log.sees(a, t)
                && !self.knew_it_was_revoked(t)
                && !self.knew_it_was_revoked(a)
            {
                accepts.push((a, t));
            }
        }
        self.reigns.push(Reign { owner: self.log.nodes[0].author, starts: Vec::new(), first: 0, ending: Vec::new() });
        // Each turn takes an `Accept` that came later than the one before it: the first good one
        // of a reign has seen a start of that reign, and no reign that follows has an earlier one.
        while self.reigns.len() <= accepts.len() {
            let i = self.reigns.len() - 1;
            let owner = self.reigns[i].owner;
            let good: Vec<(usize, usize)> =
                accepts.iter().copied().filter(|&(_, t)| self.log.nodes[t].author == owner && self.sees_start(t, i)).collect();
            let Some(&(first, offer)) = good.first() else { break };
            let next = self.log.nodes[first].author;
            // whoever takes an offer to themself starts a reign with that one offer alone
            let ours = |&(a, t): &(usize, usize)| self.log.nodes[a].author == next && (next != owner || t == offer);
            let starts = good.iter().filter(|g| ours(g)).map(|&(a, _)| a).collect();
            self.reigns.push(Reign { owner: next, starts, first, ending: Vec::new() });
        }
        // Of a reign that has ended only those starts are left that one of its ending offers has
        // seen, and its ending offers are those of the starts of the next one *that are left*. So
        // this goes from the last reign to the first. From the first to the last, a second
        // transfer between the same two people, much later, would count as a start of the first.
        let offer_of = |a: usize| accepts.iter().find(|&&(b, _)| b == a).map(|&(_, t)| t);
        for i in (0..self.reigns.len() - 1).rev() {
            let ending: Vec<usize> = self.reigns[i + 1].starts.iter().filter_map(|&a| offer_of(a)).collect();
            self.reigns[i].starts.retain(|&a| ending.iter().any(|&t| self.log.sees(t, a)));
            self.reigns[i].ending = ending;
        }
        for o in 0..self.log.nodes.len() {
            self.reign_of[o] = (0..self.reigns.len()).rev().find(|&i| self.sees_start(o, i)).unwrap_or(0);
        }
    }

    /// Whether an operation has seen a start of reign `i`, or is one.
    fn sees_start(&self, o: usize, i: usize) -> bool {
        i == 0 || self.reigns[i].starts.iter().any(|&a| a == o || self.log.sees(o, a))
    }

    fn by_owner(&self, o: usize) -> bool {
        self.log.nodes[o].author == self.reigns[self.reign_of[o]].owner
    }

    // ---- rule 6 ----

    fn sort_by_person(&mut self) {
        for all in &self.log.about {
            // rule 2: a `Leave` by the owner of its reign has no effect anywhere
            let ops: Vec<usize> = all
                .iter()
                .copied()
                .filter(|&o| !matches!(self.body(o), Body::Leave { .. }) || (self.stands[o] && !self.by_owner(o)))
                .collect();
            let m = ops.len();
            let new = || Mask::new(m);
            let mut a = About {
                after: vec![new(); m],
                before: vec![new(); m],
                adds: new(),
                promotions: new(),
                demotions: new(),
                removes: new(),
                leaves: new(),
                mutes: new(),
                unmutes: new(),
                stand: new(),
                level1: new(),
                level2: new(),
                ops,
            };
            for p in 0..m {
                for q in 0..p {
                    if self.log.sees(a.ops[p], a.ops[q]) {
                        a.after[q].set(p);
                        a.before[p].set(q);
                    }
                }
                match self.body(a.ops[p]) {
                    Body::Add { .. } => a.adds.set(p),
                    Body::Promote { .. } => a.promotions.set(p),
                    Body::Demote { .. } => a.demotions.set(p),
                    Body::Remove { .. } => a.removes.set(p),
                    Body::Mute { .. } => a.mutes.set(p),
                    Body::Unmute { .. } => a.unmutes.set(p),
                    // rule 2: it stands; one whose key isn't known was left out above
                    Body::Leave { .. } => {
                        a.leaves.set(p);
                        a.stand.set(p);
                    }
                    _ => {}
                }
            }
            self.about.push(a);
        }
    }

    /// Whether `x` had a reign before reign `k`, and the last such one.
    fn reign_before(&self, x: usize, k: usize) -> Option<usize> {
        (0..k).rev().find(|&i| self.reigns[i].owner == x)
    }

    /// 6(b) and (c): the operations about `x` that remain, of those that stand and that `by` has
    /// seen (or all), in reign `k`.
    fn remaining(&self, x: usize, by: Option<usize>, k: usize) -> Mask {
        let a = &self.about[x];
        let end = self.reign_before(x, k).map(|j| j + 1);
        let mut set = a.stand.clone();
        if by.is_some() || end.is_some() {
            set.drop_if(|p| {
                by.is_some_and(|o| !self.log.sees(o, a.ops[p])) || end.is_some_and(|i| !self.sees_start(a.ops[p], i))
            });
        }
        let own = set.and(&a.level1);
        if !own.is_empty() {
            set.drop_if(|p| a.level2.has(p) && a.beside_any(p, &own));
        }
        let promotions = set.and(&a.promotions);
        if !promotions.is_empty() {
            set.drop_if(|p| {
                a.level2.has(p) && (a.removes.has(p) || a.mutes.has(p)) && a.beside_any(p, &promotions)
            });
        }
        set
    }

    /// Rule 6 without (g). `None` is out.
    fn person(&self, x: usize, by: Option<usize>, k: usize) -> Option<Found> {
        let id = self.log.accounts[x];
        if self.reigns[k].owner == x {
            return Some(Found { role: Role::Owner, muted: false, rank: (None, id) }); // (a)
        }
        let a = &self.about[x];
        let was_owner = self.reign_before(x, k).is_some();
        let set = self.remaining(x, by, k);
        let ends = set.and(&a.removes.or(&a.leaves));
        // (d)
        let gives = set.and(&a.adds.or(&a.promotions));
        let membership = gives.or(&ends);
        if ends.iter().any(|p| !a.after[p].meets(&membership)) || (membership.is_empty() && !was_owner) {
            return None;
        }
        // (e)
        let mut roles = set.and(&a.promotions.or(&a.demotions));
        if !ends.is_empty() {
            roles.drop_if(|p| !ends.within(&a.before[p]));
        }
        let last_role = roles.iter().filter(|&p| !a.after[p].meets(&roles)).fold(None, |all, p| Some(all.unwrap_or(true) && a.promotions.has(p)));
        let admin = last_role.unwrap_or(was_owner && ends.is_empty());
        // (f)
        let mut mutes = set.and(&a.mutes.or(&a.unmutes));
        if !ends.is_empty() {
            mutes.drop_if(|p| a.after[p].meets(&ends));
        }
        let muted = mutes.iter().any(|p| a.mutes.has(p) && !a.after[p].meets(&mutes));
        let rank = gives.iter().filter_map(|p| self.give_key(a.ops[p])).min();
        Some(Found { role: if admin { Role::Admin } else { Role::Member }, muted, rank: (rank, id) })
    }

    fn give_key(&self, o: usize) -> Option<(Level, u32, OpHash)> {
        self.levels[o].map(|l| (l, self.log.nodes[o].depth, self.log.nodes[o].op.hash))
    }

    /// 6(g): whether there's no room for `x`, a member with this rank, by what `by` has seen.
    fn no_room_for(&self, x: usize, rank: &(Option<(Level, u32, OpHash)>, AccountId), by: usize, k: usize) -> bool {
        if self.log.accounts.len() <= self.cap {
            return false;
        }
        // Counted is who comes before `x`: whoever was an owner, or got in or a role by an
        // operation that comes before; and admins, whose promotion can come later.
        let mut asked = vec![false; self.log.accounts.len()];
        asked[x] = true;
        let mut before = 0;
        let owners = self.reigns[..=k].iter().map(|r| r.owner);
        let given = self.gives.iter().filter(|g| rank.0.is_some_and(|r| (g.0, g.1, g.2) <= r) || matches!(self.body(g.3), Body::Promote { .. }));
        let given = given.filter(|g| self.log.sees(by, g.3)).flat_map(|g| self.body(g.3).targets()).filter_map(|t| self.log.account_numbers.get(t).copied());
        for y in owners.chain(given) {
            if core::mem::replace(&mut asked[y], true) {
                continue;
            }
            before += usize::from(self.person(y, Some(by), k).is_some_and(|f| f.role >= Role::Admin || f.rank < *rank));
            if before >= self.cap {
                return true;
            }
        }
        false
    }

    // ---- rules 3 to 5 ----

    fn level_one(&mut self, keys: &impl Keys) {
        for o in 0..self.log.nodes.len() {
            if !self.asks_for_right(o) || !self.by_owner(o) {
                continue;
            }
            self.levels[o] = Some(Level::Owner);
            let verdict = self.decide(o, Level::Owner, keys);
            self.settle(o, verdict);
        }
    }

    fn level_two(&mut self, keys: &impl Keys) {
        for o in 0..self.log.nodes.len() {
            if !self.asks_for_right(o) || self.levels[o].is_some() {
                continue;
            }
            let author = self.log.nodes[o].author;
            if self.person(author, Some(o), self.reign_of[o]).is_some_and(|f| f.role == Role::Admin) {
                self.levels[o] = Some(Level::Admin);
                let verdict = self.decide(o, Level::Admin, keys);
                self.settle(o, verdict);
            }
        }
    }

    fn level_three(&mut self, keys: &impl Keys) {
        self.settings.sort_unstable(); // level 1's and level 2's; a member's `Add` is none
        for o in 0..self.log.nodes.len() {
            // of what a member does only an `Add` can stand, so nothing else needs an answer
            if self.levels[o].is_some() || !matches!(self.body(o), Body::Add { .. }) {
                continue;
            }
            let (author, k) = (self.log.nodes[o].author, self.reign_of[o]);
            let Some(found) = self.person(author, Some(o), k) else { continue };
            if self.no_room_for(author, &found.rank, o, k) {
                continue;
            }
            self.levels[o] = Some(Level::Member);
            let verdict = self.decide(o, Level::Member, keys);
            self.settle(o, verdict);
        }
    }

    fn asks_for_right(&self, o: usize) -> bool {
        !self.body(o).always() && !matches!(self.body(o), Body::RotateSecret)
    }

    fn decide(&self, o: usize, level: Level, keys: &impl Keys) -> Verdict {
        if !keys.known(&self.log.nodes[o].op, level) {
            Verdict::KeyUnknown
        } else if !self.right(o, level) {
            Verdict::NoRight
        } else {
            self.void(o, level).map_or(Verdict::Stands(level), Verdict::Void)
        }
    }

    /// Rule 4.
    fn right(&self, o: usize, level: Level) -> bool {
        let node = &self.log.nodes[o];
        let targets = node.op.body.targets();
        if targets.contains(&node.op.account) {
            return false;
        }
        match level {
            Level::Owner => true,
            Level::Admin => match node.op.body {
                Body::Add { .. } | Body::SetPolicy { .. } | Body::SetProfile { .. } | Body::SetTimer { .. } => true,
                Body::Promote { .. } | Body::Remove { .. } | Body::Mute { .. } | Body::Unmute { .. } => targets.iter().all(|t| {
                    let x = self.log.account_numbers.get(t);
                    x.and_then(|&x| self.person(x, Some(o), self.reign_of[o])).is_none_or(|f| f.role < Role::Admin)
                }),
                _ => false,
            },
            Level::Member => matches!(node.op.body, Body::Add { .. }) && self.who_may(Some(o), named_add) == Who::All,
        }
    }

    /// Rule 5.
    fn void(&self, o: usize, level: Level) -> Option<Reason> {
        let author = self.log.nodes[o].author;
        let ending = &self.reigns[self.reign_of[o]].ending;
        if self.revocations(o).iter().any(|&d| self.stands[d] && !self.log.sees(d, o) && !self.settled(o, level, d)) {
            return Some(Reason::Revoked);
        }
        if level == Level::Owner {
            let over = !ending.is_empty() && !ending.iter().any(|&t| self.log.sees(t, o));
            return over.then_some(Reason::ReignOver);
        }
        if self.body(o).gives() {
            let a = &self.about[author];
            if a.leaves.iter().map(|p| a.ops[p]).any(|l| self.log.beside(l, o) && !self.settled(o, level, l)) {
                return Some(Reason::Left);
            }
        }
        if self.acts_against(author, level).any(|r| self.log.beside(r, o)) {
            return Some(Reason::ActedAgainst);
        }
        let closes = |&&p: &&usize| named_add(self.body(p)) == Some(Who::Admins) && self.log.beside(p, o);
        (level == Level::Member && self.settings.iter().any(|p| closes(&p))).then_some(Reason::AddingClosed)
    }

    /// Whether somebody higher has drawn a line after `o`: has seen it, and not `v`, a `Devices` or
    /// `Leave` of its author.
    fn settled(&self, o: usize, level: Level, v: usize) -> bool {
        let line = |r: usize| self.log.sees(r, o) && !self.log.sees(r, v);
        match level {
            Level::Owner => self.reigns[self.reign_of[o]].ending.iter().any(|&t| line(t)),
            _ => self.acts_against(self.log.nodes[o].author, level).any(line),
        }
    }

    /// The acts against `x` that stand, come from a higher level than this one, and count.
    fn acts_against(&self, x: usize, level: Level) -> impl Iterator<Item = usize> + '_ {
        let a = &self.about[x];
        let acts = a.stand.and(&a.removes.or(&a.mutes).or(&a.demotions));
        let higher: Vec<usize> = acts.iter().filter(|&p| self.levels[a.ops[p]].is_some_and(|l| l < level)).collect();
        higher.into_iter().filter(move |&p| self.counts(x, p)).map(move |p| a.ops[p])
    }

    /// Whether the act at place `p` among those about `x` counts.
    fn counts(&self, x: usize, p: usize) -> bool {
        let a = &self.about[x];
        let r = a.ops[p];
        if a.level1.has(p) {
            return true;
        }
        let own = a.stand.and(&a.level1);
        if a.beside_any(p, &own) {
            return false;
        }
        let promotions = a.stand.and(&a.promotions);
        if promotions.iter().any(|q| q != p && !a.after[p].has(q) && !a.before[p].has(q) && !(a.level2.has(q) && a.beside_any(q, &own))) {
            return false;
        }
        // a reign that x began, beside it
        !(1..self.reigns.len()).any(|i| {
            self.reigns[i].owner == x && !self.reigns[i - 1].ending.iter().any(|&t| self.log.sees(t, r)) && !self.sees_start(r, i)
        })
    }

    fn settle(&mut self, o: usize, verdict: Verdict) {
        self.verdicts[o] = verdict;
        let Verdict::Stands(level) = verdict else { return };
        self.stands[o] = true;
        let body = self.body(o);
        for t in body.targets() {
            let Some(&x) = self.log.account_numbers.get(t) else { continue };
            let a = &mut self.about[x];
            if let Ok(p) = a.ops.binary_search(&o) {
                a.stand.set(p);
                match level {
                    Level::Owner => a.level1.set(p),
                    Level::Admin => a.level2.set(p),
                    Level::Member => {}
                }
            }
        }
        if body.gives() {
            let node = &self.log.nodes[o];
            self.gives.insert((level, node.depth, node.op.hash, o));
        }
        if matches!(body, Body::SetPolicy { .. } | Body::SetProfile { .. } | Body::SetTimer { .. }) {
            self.settings.push(o);
        }
    }

    // ---- rules 7 and 8 ----

    /// Of the settings for which `named` gives something, those that `by` has seen (or all) and
    /// that none of the others has seen. `Create` names everything, so it's never one of them.
    fn last<T>(&self, by: Option<usize>, named: impl Fn(&Body) -> Option<T>) -> Vec<(usize, T)> {
        let mut out: Vec<(usize, T)> = Vec::new();
        for &o in self.settings.iter().rev() {
            if by.is_some_and(|b| !self.log.sees(b, o)) {
                continue;
            }
            // whoever has seen it is seen by a last one, or is one
            if let Some(v) = named(self.body(o)).filter(|_| !out.iter().any(|(q, _)| self.log.sees(*q, o))) {
                out.push((o, v));
            }
        }
        out
    }

    fn who_may(&self, by: Option<usize>, named: impl Fn(&Body) -> Option<Who>) -> Who {
        let last = self.last(by, &named);
        let strict = last.iter().any(|(_, w)| *w == Who::Admins);
        match (last.is_empty(), strict) {
            (true, _) => named(self.body(0)).unwrap_or(Who::Admins),
            (_, true) => Who::Admins,
            _ => Who::All,
        }
    }

    fn sum_up(&mut self) {
        let k = self.reigns.len() - 1;
        self.state.owners = self.reigns.iter().map(|r| self.log.accounts[r.owner]).collect();
        let mut found: Vec<Found> = (0..self.log.accounts.len()).filter_map(|x| self.person(x, None, k)).collect();
        if found.len() > self.cap {
            // the owner and the admins, then the members by their rank
            found.sort_by_key(|f| (core::cmp::Reverse(f.role), f.rank));
            for (i, f) in found.iter().enumerate() {
                if i >= self.cap && f.role < Role::Admin {
                    self.state.no_room.insert(f.rank.1);
                }
            }
        }
        for f in &found {
            if !self.state.no_room.contains(&f.rank.1) {
                self.state.people.insert(f.rank.1, Person { role: f.role, muted: f.muted });
            }
        }
        self.state.write = self.who_may(None, named_write);
        self.state.add = self.who_may(None, named_add);
        // off is the longest
        let timer = |b: &Body| match b {
            Body::Create { timer_s, .. } | Body::SetTimer { timer_s } => Some(*timer_s),
            _ => None,
        };
        let shortest = self.last(None, timer).into_iter().map(|(_, t)| t).min_by_key(|t| t.wrapping_sub(1));
        self.state.timer_s = shortest.or(timer(self.body(0))).unwrap_or(0);
        let create = self.log.nodes[0].op.hash;
        let profile = |field: fn(&Body) -> bool| {
            let last = self.last(None, |b| field(b).then_some(()));
            last.into_iter().map(|(o, ())| (self.log.nodes[o].depth, self.log.nodes[o].op.hash)).max().map(|(_, h)| h)
        };
        let name = profile(|b| matches!(b, Body::SetProfile { name: true, .. }));
        let description = profile(|b| matches!(b, Body::SetProfile { description: true, .. }));
        let picture = profile(|b| matches!(b, Body::SetProfile { picture: true, .. }));
        self.state.name = name.unwrap_or(create);
        self.state.description = description.unwrap_or(create);
        self.state.picture = picture.or(matches!(self.body(0), Body::Create { picture: true, .. }).then_some(create));
    }

    // ---- for the cut-offs ----

    /// The operations about `x` that remain for the state as it is.
    pub(super) fn remaining_about(&self, x: usize) -> Vec<usize> {
        let set = self.remaining(x, None, self.reigns.len() - 1);
        set.iter().map(|p| self.about[x].ops[p]).collect()
    }

    /// What `x` was by what an operation has seen.
    pub(super) fn role_seen_by(&self, x: usize, o: usize) -> Option<Role> {
        self.person(x, Some(o), self.reign_of[o]).map(|f| f.role)
    }

    /// `Create`, and the `SetPolicy`s that stand.
    pub(super) fn policies(&self) -> impl Iterator<Item = usize> + '_ {
        core::iter::once(0).chain(self.settings.iter().copied())
    }
}

fn named_add(b: &Body) -> Option<Who> {
    match b {
        Body::Create { add, .. } => Some(*add),
        Body::SetPolicy { add, .. } => *add,
        _ => None,
    }
}

fn named_write(b: &Body) -> Option<Who> {
    match b {
        Body::Create { write, .. } => Some(*write),
        Body::SetPolicy { write, .. } => *write,
        _ => None,
    }
}
