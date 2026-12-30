//! Passing a message on from member to member (docs/spec/M5b-groups.md §1.5): piece 3 of §12.
//!
//! [`Pass`] is one device's part in one group of more than `GROUP_PAIRWISE_MAX` devices. It holds
//! no envelope, key or tag: the engine keeps those and hands in what it knows of an envelope, and
//! the outputs name envelopes by `E`. In rough order:
//!
//! 1. Whoever has a new message gives it to every member device that it has a bound link to.
//! 2. The writer has the whole ring to serve. Whoever has an arc shares it among its links if its
//!    stamps would take long; what it keeps goes by way of relays, in arcs to those believed to be
//!    on, or, when few are left, in a copy for each.
//! 3. Who seems to be off comes after everybody else.
//! 4. An arc whose helper doesn't say in time that it took it, or that it served it, is given again,
//!    but for the parts that it has said "served" for.
//! 5. For others a device does so much and no more: `GROUP_HELP_COPIES` copies of one message, and
//!    `GROUP_HELP_RATE` stamps in a minute.
//!
//! **Not here:** stamps, tags, mailboxes and anchors (rule 7). An [`Output::Copy`] is stamped and
//! brought to the device's *own anchor*, and waits as long as there is none; nothing here ever asks
//! for a link to anybody. **Nor is a member believed:** whom a "took" or "served" comes from is
//! checked, and whether it is true shows only when somebody asks for what is missing (§5.5).

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing))]

mod arc;
pub mod params;
mod rate;
#[cfg(test)]
mod tests;

use std::collections::{BTreeMap, BTreeSet, VecDeque};

use rand_core::CryptoRng;

pub use arc::{place, Arc, MemberDevice, EnvelopeId};
use params::*;
use rate::Rates;

/// By which way an envelope came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Came {
    /// As a `Flow` frame over a link that is bound to this member device.
    Link(MemberDevice),
    /// In a bundle, from an anchor or a mailbox. The number is the engine's own name for this copy:
    /// [`Output::Ack`] says it again.
    Relay(u64),
}

/// What a linked device answers to an arc, or to a message without one (layouts §5.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Answer {
    /// 1: it serves the arc.
    Took,
    /// 2: it has the message and serves nobody: it's paused, the arc came late, or the writer or
    /// itself is over a limit. Which of them it doesn't say.
    ServesNobody,
    /// 3: it can't open the message, so it still lacks it.
    CantOpen,
}

/// What an envelope says once it is open and its message is taken (spec §5.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Opened {
    pub writer: MemberDevice,
    /// The counter of `GroupPart`; 0 for a control object.
    pub seq: u64,
    pub sent_ms: u64,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    /// All devices of all members, by this device's log. Its own id may be among them.
    Members(Vec<MemberDevice>),
    /// A direct link is bound to this device.
    LinkUp(MemberDevice),
    /// With whom this device has a session: all of them, each time. *Only they can ack* (rule 4), so
    /// nobody else is ever asked to serve an arc by way of relays.
    Sessions(Vec<MemberDevice>),
    LinkDown(MemberDevice),
    /// HLD §7.4: battery low, or the system saves it. Such a device passes nothing on for others.
    Paused(bool),
    /// How long a stamp takes this device.
    StampTime(u64),
    /// An own message, just sealed.
    Write { e: EnvelopeId, seq: u64, sent_ms: u64 },
    /// `opened` is `None` if no chain opens it. `old_secret`: it came under a tag of a group secret
    /// that has been replaced. `new`: `seen_envelope` hadn't it. One that isn't new comes here as
    /// well, since it can bring another arc.
    Envelope { e: EnvelopeId, arc: Arc, came: Came, opened: Option<Opened>, old_secret: bool, new: bool },
    /// One that came in the last minutes and didn't open does now.
    OpensNow { e: EnvelopeId, opened: Opened },
    /// The copy is stamped and with the own anchor.
    Left { copy: u64 },
    /// The own anchor has looked for the last time and found nobody who announces the tag.
    Nobody { copy: u64 },
    /// A valid ack from this device: of `e`, or of anything else that this device sent it.
    Acked { device: MemberDevice, e: Option<EnvelopeId> },
    /// Layouts §5.4, over the link bound to `device`.
    Took { device: MemberDevice, e: EnvelopeId, arc: Arc, answer: Answer },
    Served { device: MemberDevice, e: EnvelopeId, arc: Arc, acks: u16 },
    /// The time of [`Pass::next_at`] has come.
    Tick,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Output {
    /// Give the envelope with this arc over the link bound to `to`.
    Flow { to: MemberDevice, e: EnvelopeId, arc: Arc },
    /// Stamp a bundle with the envelope and this arc for `to`, and hand it to the own anchor. Say
    /// [`Input::Left`] then: the next one comes only after it. Without `seems_on` the bundle has the
    /// tags of `to`'s mailboxes in its slots.
    Copy { copy: u64, to: MemberDevice, e: EnvelopeId, arc: Arc, seems_on: bool },
    /// The ordinary ack of the copy that came as `Came::Relay(came)` may go.
    Ack { came: u64 },
    Took { to: MemberDevice, e: EnvelopeId, arc: Arc, answer: Answer },
    /// `arc` is the one that `to` gave, or a part of it that is done before the rest.
    Served { to: MemberDevice, e: EnvelopeId, arc: Arc, acks: u16 },
}

struct Message {
    writer: Option<MemberDevice>,
    seq: u64,
    /// Until when an arc of it is good (rule 5).
    until_ms: u64,
    /// Until when it is remembered here.
    kept_ms: u64,
    /// `GROUP_RATE` or `GROUP_BLIND` has let it through.
    counted: bool,
    /// Over `GROUP_RATE`, and our own: we serve all by ourselves.
    alone: bool,
    /// Rule 1 is done.
    told: bool,
    /// Who has it for certain: the writer, who gave it to us, who acked it.
    have: BTreeSet<MemberDevice>,
    /// Who got it from us over a link.
    given: BTreeSet<MemberDevice>,
    /// Whoever of these answered that it didn't take it.
    lacks: BTreeSet<MemberDevice>,
    /// Who has a bundle from us, made or in the queue.
    sent: BTreeSet<MemberDevice>,
    /// Linked devices that didn't take or serve an arc of it: they get no other one.
    idle: BTreeSet<MemberDevice>,
    /// All members by their places for this message, as of `members_no`. Empty until an arc comes.
    ring: Vec<(u16, MemberDevice)>,
    ring_no: u64,
    /// What we serve ourselves, with a copy for each.
    alone_in: Vec<Arc>,
    /// Whether few seemed to be on when its first arc was cut here. That holds for all of it: the
    /// acks that come in meanwhile would else soon make a quiet group look like a lively one, and
    /// the rest would be left to us.
    few_on: Option<bool>,
    /// Copies made of it, arcs included.
    made: usize,
    /// We have done for it what one does for others: no more copies and no more arcs.
    stopped: bool,
}

/// For whom a duty is.
#[derive(Clone, Copy)]
enum Over {
    /// It came by way of relays or is the writer's own: nobody hears "served".
    Nobody,
    Link(MemberDevice, Arc),
    /// It is a part of another duty, this arc of it.
    Part(u64, Arc),
}

/// An arc that is ours to serve, until all of it is done.
struct Duty {
    e: EnvelopeId,
    over: Over,
    /// Pieces and parts that aren't done. Copies of the second round don't count.
    open: usize,
    acks: u16,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Way {
    Queued,
    Leaving,
    /// By way of relays, and it left: until its ack.
    Acking { until_ms: u64 },
    /// Over a link: until "took", then until "served".
    Taking { given_ms: u64 },
    Serving { given_ms: u64 },
}

impl Way {
    fn until_ms(&self) -> Option<u64> {
        match self {
            Way::Queued | Way::Leaving => None,
            Way::Acking { until_ms } => Some(*until_ms),
            Way::Taking { given_ms } => Some(given_ms.saturating_add(GROUP_SHARE_WAIT_MS)),
            Way::Serving { given_ms } => Some(given_ms.saturating_add(GROUP_SERVED_WAIT_MS)),
        }
    }
}

/// One copy or one shared arc.
struct Piece {
    /// `None` for a copy of the second round.
    duty: Option<u64>,
    e: EnvelopeId,
    to: MemberDevice,
    /// Empty for a copy that is `to`'s alone.
    arc: Arc,
    seems_on: bool,
    /// Who has had this arc by way of relays and didn't answer, `to` included.
    tried: BTreeSet<MemberDevice>,
    /// What `to` has said "served" for, and with how many acks.
    covered: Vec<Arc>,
    acks: u16,
    way: Way,
}

/// An arc that came by way of relays and isn't served, or not now, so its ack waits (rule 4): the
/// giver then takes another helper. In the end it goes all the same, since the message did come.
struct Held {
    e: EnvelopeId,
    arc: Arc,
    came: u64,
    /// It waits for the end of a pause, and isn't refused for good.
    paused: bool,
    until_ms: u64,
}

/// One device's part in passing on one group's messages.
pub struct Pass {
    me: MemberDevice,
    members: BTreeSet<MemberDevice>,
    /// Goes up with each change of `members`.
    members_no: u64,
    links: BTreeSet<MemberDevice>,
    /// The last ack of each device.
    acked_ms: BTreeMap<MemberDevice, u64>,
    sessions: BTreeSet<MemberDevice>,
    paused: bool,
    stamp_ms: u64,
    messages: BTreeMap<EnvelopeId, Message>,
    duties: BTreeMap<u64, Duty>,
    pieces: BTreeMap<u64, Piece>,
    held: Vec<Held>,
    /// Copies to make of own messages: for those believed to be on, then for the rest (rule 3).
    own: VecDeque<u64>,
    own_then: VecDeque<u64>,
    /// Copies to make for others, of both rounds.
    others: Vec<u64>,
    /// The one that is being stamped.
    leaving: Option<u64>,
    rates: Rates,
    /// `GROUP_HELP_COPIES`, and what is tried in its place.
    help_copies: usize,
    next_id: u64,
    /// When what is over is looked for next: not at each step.
    tidy_ms: u64,
}

/// A device that an arc's holder has to serve.
#[derive(Clone, Copy)]
struct Lacking {
    device: MemberDevice,
    place: u16,
    on: bool,
    /// It can ack.
    asks: bool,
}

fn below(n: usize, rng: &mut dyn CryptoRng) -> usize {
    match u64::try_from(n) {
        Ok(m) if m > 0 => usize::try_from(rng.next_u64() % m).unwrap_or(0),
        _ => 0,
    }
}

/// `n` of them at most, drawn, in a drawn order.
fn draw<T>(v: &mut Vec<T>, n: usize, rng: &mut dyn CryptoRng) {
    for i in 0..n.min(v.len()) {
        let j = i.saturating_add(below(v.len().saturating_sub(i), rng));
        v.swap(i, j);
    }
    v.truncate(n);
}

impl Pass {
    pub fn new(me: MemberDevice, stamp_ms: u64) -> Self {
        Self {
            me,
            members: BTreeSet::new(),
            members_no: 1,
            links: BTreeSet::new(),
            acked_ms: BTreeMap::new(),
            sessions: BTreeSet::new(),
            paused: false,
            stamp_ms,
            messages: BTreeMap::new(),
            duties: BTreeMap::new(),
            pieces: BTreeMap::new(),
            held: Vec::new(),
            own: VecDeque::new(),
            own_then: VecDeque::new(),
            others: Vec::new(),
            leaving: None,
            rates: Rates::new(),
            help_copies: GROUP_HELP_COPIES,
            next_id: 1,
            tidy_ms: 0,
        }
    }

    /// When [`Input::Tick`] is due next.
    pub fn next_at(&self) -> Option<u64> {
        let pieces = self.pieces.values().filter_map(|p| p.way.until_ms());
        // what waits for others until there's room for it again
        let waits = self.leaving.is_none() && !self.others.is_empty();
        let room = if waits { self.rates.help_again_ms() } else { None };
        pieces.chain(self.held.iter().map(|h| h.until_ms)).chain(room).min()
    }

    /// `now_ms` is **when the input came, not when the engine gets to it,** and inputs come here in
    /// that order. Otherwise a busy engine takes its own delay for somebody's silence, and gives an
    /// arc away again whose "took" already waits in its queue. A [`Input::Tick`] has the time up to
    /// which everything else has been handed in.
    ///
    /// Nothing here wants a regular tick: without an arc under way [`Self::next_at`] is `None`.
    pub fn step(&mut self, input: Input, now_ms: u64, rng: &mut dyn CryptoRng) -> Vec<Output> {
        let mut out = Vec::new();
        match input {
            Input::Members(m) => {
                self.members = m.into_iter().filter(|d| *d != self.me).collect();
                self.members_no = self.members_no.wrapping_add(1);
                self.acked_ms.retain(|d, _| self.members.contains(d));
                self.links.retain(|d| self.members.contains(d));
                // nothing more for whoever is no member; an arc of theirs goes to another one
                let gone = self.pieces_where(|p| !self.members.contains(&p.to));
                self.give_again(gone, now_ms, rng, &mut out);
            }
            Input::LinkUp(d) => {
                if self.members.contains(&d) {
                    self.links.insert(d);
                }
            }
            Input::LinkDown(d) => {
                self.links.remove(&d);
                let gone = self.pieces_where(|p| p.to == d && matches!(p.way, Way::Taking { .. } | Way::Serving { .. }));
                self.give_again(gone, now_ms, rng, &mut out);
            }
            Input::Sessions(d) => self.sessions = d.into_iter().collect(),
            Input::Paused(p) => {
                self.paused = p;
                if !p {
                    self.after_a_pause(now_ms, rng, &mut out);
                }
            }
            Input::StampTime(ms) => self.stamp_ms = ms,
            Input::Write { e, seq, sent_ms } => self.write(e, seq, sent_ms, now_ms, rng, &mut out),
            Input::Envelope { e, arc, came, opened, old_secret, new } => self.envelope(e, arc, came, opened, old_secret, new, now_ms, rng, &mut out),
            Input::OpensNow { e, opened } => {
                if let Some(m) = self.messages.get_mut(&e) {
                    m.writer = Some(opened.writer);
                    m.seq = opened.seq;
                    m.have.insert(opened.writer);
                    let plain = self.tell(&e);
                    give_plain(e, plain, &mut out);
                }
            }
            Input::Left { copy } => self.left(copy, now_ms, &mut out),
            Input::Nobody { copy } => {
                if self.pieces.get(&copy).is_some_and(|p| matches!(p.way, Way::Acking { .. } | Way::Leaving)) {
                    self.leaving = self.leaving.filter(|l| *l != copy);
                    self.give_again(vec![copy], now_ms, rng, &mut out);
                }
            }
            Input::Acked { device, e } => self.acked(device, e, now_ms, &mut out),
            Input::Took { device, e, arc, answer } => self.took(device, e, arc, answer, now_ms, rng, &mut out),
            Input::Served { device, e, arc, acks } => self.served(device, e, arc, acks, &mut out),
            Input::Tick => {}
        }
        self.time(now_ms, rng, &mut out);
        self.next_copy(now_ms, rng, &mut out);
        out
    }

    fn id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        id
    }

    fn pieces_where(&self, f: impl Fn(&Piece) -> bool) -> Vec<u64> {
        self.pieces.iter().filter(|(_, p)| f(p)).map(|(id, _)| *id).collect()
    }

    fn believed_on(&self, d: &MemberDevice, now_ms: u64) -> bool {
        self.links.contains(d) || self.acked_ms.get(d).is_some_and(|t| now_ms < t.saturating_add(GROUP_ON_FOR_MS))
    }

    /// Whether this device has a session with fewer than 1 in `GROUP_ASK_SHARE` of the others. In a
    /// group where few write that's so for all but these, and if everybody asked them for help, they
    /// would carry the whole group.
    fn knows_few(&self) -> bool {
        self.members.iter().filter(|d| self.asks(d)).count().saturating_mul(GROUP_ASK_SHARE) < self.members.len()
    }

    /// Whether an ack of it can come.
    fn asks(&self, d: &MemberDevice) -> bool {
        self.sessions.contains(d) || self.acked_ms.contains_key(d)
    }

    // --- what comes in --------------------------------------------------------------------------

    fn write(&mut self, e: EnvelopeId, seq: u64, sent_ms: u64, now_ms: u64, rng: &mut dyn CryptoRng, out: &mut Vec<Output>) {
        if self.messages.contains_key(&e) {
            return;
        }
        // beyond the rate nobody would take an arc of ours: we serve all of them (§3.3)
        let alone = !self.rates.writer(self.me, seq, now_ms);
        let mut m = Message::new(Some(self.me), sent_ms.min(now_ms), now_ms, false);
        m.counted = true;
        m.alone = alone;
        self.messages.insert(e, m);
        let plain = self.tell(&e);
        // our own place is the only one that this arc hasn't. Another device there is served first.
        let mine = place(&e, &self.me);
        let duty = self.duty(e, Over::Nobody);
        let beside: Vec<Lacking> = self.lacking(&e, None, now_ms).into_iter().filter(|l| l.place == mine).collect();
        self.copies(duty, &e, &beside);
        self.hand(duty, Arc::all_but(mine), now_ms, rng, out);
        self.close(duty, 0, out);
        give_plain(e, plain, out);
    }

    #[allow(clippy::too_many_arguments)]
    fn envelope(&mut self, e: EnvelopeId, arc: Arc, came: Came, opened: Option<Opened>, old_secret: bool, new: bool, now_ms: u64, rng: &mut dyn CryptoRng, out: &mut Vec<Output>) {
        if let Came::Link(d) = came {
            if !self.members.contains(&d) {
                return;
            }
            // over a link only what opens at once (M3 §6.7), and nothing of it is kept
            if opened.is_none() {
                out.push(Output::Took { to: d, e, arc, answer: Answer::CantOpen });
                return;
            }
        }
        // a clock that is ahead doesn't make an arc good for longer
        let m = self.messages.entry(e).or_insert_with(|| Message::new(None, opened.map_or(now_ms, |o| o.sent_ms.min(now_ms)), now_ms, !new));
        if let Some(o) = opened {
            m.writer = Some(o.writer);
            m.seq = o.seq;
            m.have.insert(o.writer);
        }
        if let Came::Link(d) = came {
            m.have.insert(d);
        }
        let until_ms = m.until_ms;
        let late = now_ms > until_ms;
        let stopped = m.stopped;
        let paused = self.paused;
        let serve = !arc.is_empty() && !late && !paused && !stopped && self.may_pass_on(&e, opened, old_secret, now_ms) && self.rates.may_help(now_ms);
        let arc = match came {
            Came::Link(d) if serve => self.able(&e, arc, d, now_ms),
            _ => arc,
        };
        // Rule 1. What we can't open goes to our links only together with an arc that we serve.
        let plain = if !paused && (opened.is_some() || serve) { self.tell(&e) } else { Vec::new() };
        match came {
            Came::Relay(c) if arc.is_empty() || serve => out.push(Output::Ack { came: c }),
            // Also if it came late: a writer whose clock is behind sends nothing but late arcs, and
            // an ack would tell it that they are served.
            Came::Relay(c) => {
                let given_up = now_ms.saturating_add(GROUP_HAND_WAIT_MS.saturating_mul(2));
                let waits = paused && !late && !stopped;
                self.held.push(Held { e, arc, came: c, paused: waits, until_ms: if waits { given_up.max(until_ms.saturating_add(1)) } else { given_up } });
            }
            Came::Link(d) if !arc.is_empty() => out.push(Output::Took { to: d, e, arc, answer: if serve { Answer::Took } else { Answer::ServesNobody } }),
            Came::Link(_) => {}
        }
        if serve {
            let over = if let Came::Link(d) = came { Over::Link(d, arc) } else { Over::Nobody };
            self.serve(e, over, arc, now_ms, rng, out);
        }
        give_plain(e, plain, out);
    }

    /// As much of an arc that came over a link as this device gets served without doing most of it by
    /// itself: `GROUP_ARC_DEVICES` devices for itself, and as many for each one that it can ask. In a
    /// group where few write a reader has sessions with these alone, and with an arc of 250 devices
    /// it would hit its limits. The giver gives the rest to others at once.
    fn able(&mut self, e: &EnvelopeId, arc: Arc, giver: MemberDevice, now_ms: u64) -> Arc {
        let few = self.few_on(e, now_ms);
        let mut lacking = self.lacking(e, Some(arc), now_ms);
        let links = self.links.iter().filter(|l| **l != giver).count();
        let ask = if self.knows_few() { 0 } else { lacking.iter().filter(|l| l.asks && (l.on || few)).count() };
        let able = links.saturating_add(ask).saturating_add(1).saturating_mul(GROUP_ARC_DEVICES);
        lacking.sort_unstable_by_key(|l| l.place.wrapping_sub(arc.from));
        match lacking.get(able).map(|l| Arc { from: arc.from, to: l.place }) {
            Some(part) if !part.is_empty() => part,
            _ => arc,
        }
    }

    /// The two limits on whose messages are passed on, `GROUP_RATE` and `GROUP_BLIND`, counted once for each envelope.
    fn may_pass_on(&mut self, e: &EnvelopeId, opened: Option<Opened>, old_secret: bool, now_ms: u64) -> bool {
        let Some(m) = self.messages.get_mut(e) else { return false };
        let ok = match opened {
            _ if m.counted => true,
            Some(o) => self.rates.writer(o.writer, o.seq, now_ms),
            None => !old_secret && self.rates.blind(now_ms),
        };
        if ok && !m.counted {
            self.rates.came(now_ms);
        }
        m.counted = ok;
        // what doesn't open and came under an old secret is never served, whatever came before
        ok && (opened.is_some() || !old_secret)
    }

    fn serve(&mut self, e: EnvelopeId, over: Over, arc: Arc, now_ms: u64, rng: &mut dyn CryptoRng, out: &mut Vec<Output>) {
        let duty = self.duty(e, over);
        self.hand(duty, arc, now_ms, rng, out);
        self.close(duty, 0, out);
    }

    fn after_a_pause(&mut self, now_ms: u64, rng: &mut dyn CryptoRng, out: &mut Vec<Output>) {
        let (waiting, held) = std::mem::take(&mut self.held).into_iter().partition(|h: &Held| h.paused && self.messages.get(&h.e).is_some_and(|m| now_ms <= m.until_ms));
        self.held = held;
        for h in waiting {
            // the limits were not asked when it came
            let Some(m) = self.messages.get(&h.e) else { continue };
            let counted = m.counted || match m.writer {
                Some(w) => self.rates.writer(w, m.seq, now_ms),
                None => self.rates.blind(now_ms),
            };
            if !counted {
                self.held.push(Held { paused: false, ..h });
                continue;
            }
            if let Some(m) = self.messages.get_mut(&h.e) {
                if !m.counted {
                    self.rates.came(now_ms);
                }
                m.counted = true;
            }
            let plain = self.tell(&h.e);
            self.serve(h.e, Over::Nobody, h.arc, now_ms, rng, out);
            give_plain(h.e, plain, out);
            out.push(Output::Ack { came: h.came });
        }
    }

    fn acked(&mut self, device: MemberDevice, e: Option<EnvelopeId>, now_ms: u64, out: &mut Vec<Output>) {
        if !self.members.contains(&device) {
            return;
        }
        self.acked_ms.insert(device, now_ms);
        let Some(e) = e else { return };
        let Some(m) = self.messages.get_mut(&e) else { return };
        m.have.insert(device);
        let of = |p: &Piece| p.to == device && p.e == e && matches!(p.way, Way::Acking { .. } | Way::Leaving);
        for id in self.pieces_where(of) {
            if self.leaving != Some(id) {
                self.done(id, 1, out);
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn took(&mut self, device: MemberDevice, e: EnvelopeId, arc: Arc, answer: Answer, now_ms: u64, rng: &mut dyn CryptoRng, out: &mut Vec<Output>) {
        if answer == Answer::Took {
            // all of it, or the first part
            let ids = self.pieces_where(|p| p.to == device && p.e == e && p.arc.from == arc.from && p.arc.holds(&arc) && matches!(p.way, Way::Taking { .. }));
            for id in ids {
                let Some(p) = self.pieces.get_mut(&id) else { continue };
                let (Way::Taking { given_ms }, Some(duty)) = (p.way, p.duty) else { continue };
                let all = std::mem::replace(&mut p.arc, arc);
                p.way = Way::Serving { given_ms };
                if all != arc
                    && let Some(m) = self.messages.get_mut(&e)
                {
                    m.idle.insert(device);
                    self.hand(duty, Arc { from: arc.to, to: all.to }, now_ms, rng, out);
                }
            }
            return;
        }
        let ids = self.pieces_where(|p| p.to == device && p.e == e && p.arc == arc && matches!(p.way, Way::Taking { .. }));
        let Some(m) = self.messages.get_mut(&e) else { return };
        let lacks = answer == Answer::CantOpen && m.given.contains(&device) && !m.have.contains(&device) && m.lacks.insert(device);
        self.give_again(ids, now_ms, rng, out);
        if !lacks {
            return;
        }
        let at = place(&e, &device);
        let ours = self.messages.get(&e).is_some_and(|m| !m.stopped && !m.sent.contains(&device) && m.alone_in.iter().any(|a| a.contains(at)));
        if ours && self.members.contains(&device) {
            let on = self.believed_on(&device, now_ms);
            let duty = self.duty(e, Over::Nobody);
            self.copies(duty, &e, &[Lacking { device, place: at, on, asks: true }]);
            self.close(duty, 0, out);
        }
    }

    /// "Served", for all that `device` has of us or for a part of it. The part is told on at once:
    /// if something further on takes long, only what is really open is given again.
    fn served(&mut self, device: MemberDevice, e: EnvelopeId, arc: Arc, acks: u16, out: &mut Vec<Output>) {
        let of = |p: &Piece| p.to == device && p.e == e && matches!(p.way, Way::Taking { .. } | Way::Serving { .. });
        let all = self.pieces_where(|p| of(p) && p.arc == arc);
        if !all.is_empty() {
            for id in all {
                self.done(id, acks, out);
            }
            return;
        }
        let Some(m) = self.messages.get(&e) else { return };
        for id in self.pieces_where(|p| of(p) && p.arc.holds(&arc)) {
            let Some(p) = self.pieces.get_mut(&id) else { continue };
            // one that says nothing new isn't kept or told on, however many come
            if !m.ring.iter().any(|(at, _)| arc.contains(*at) && !p.covered.iter().any(|c| c.contains(*at))) {
                continue;
            }
            p.covered.push(arc);
            p.acks = p.acks.saturating_add(acks);
            let duty = p.duty;
            self.tell_up(duty, arc, acks, out);
        }
    }

    fn left(&mut self, copy: u64, now_ms: u64, out: &mut Vec<Output>) {
        if self.leaving != Some(copy) {
            return;
        }
        self.leaving = None;
        let Some(p) = self.pieces.get_mut(&copy) else { return };
        // an ack that overtook this one
        let acked = self.messages.get(&p.e).is_some_and(|m| m.have.contains(&p.to));
        if acked {
            self.done(copy, 1, out);
        } else if p.seems_on || !p.arc.is_empty() {
            p.way = Way::Acking { until_ms: now_ms.saturating_add(GROUP_HAND_WAIT_MS) };
        } else {
            self.done(copy, 0, out);
        }
    }

    // --- serving an arc -------------------------------------------------------------------------

    /// Rule 1: marks the links that get the message now, and says which.
    fn tell(&mut self, e: &EnvelopeId) -> Vec<MemberDevice> {
        let Some(m) = self.messages.get_mut(e) else { return Vec::new() };
        if m.told {
            return Vec::new();
        }
        m.told = true;
        let to: Vec<MemberDevice> = self.links.iter().filter(|d| !m.have.contains(*d)).copied().collect();
        m.given.extend(to.iter().copied());
        to
    }

    /// A new duty, open until [`Self::close`].
    fn duty(&mut self, e: EnvelopeId, over: Over) -> u64 {
        let id = self.id();
        self.duties.insert(id, Duty { e, over, open: 1, acks: 0 });
        id
    }

    /// Who in the arc (or anywhere) may lack the message: not whom we gave it, sent it or know to
    /// have it. *An arc that we gave away before counts like any other:* a part of it can come back
    /// to us over other links, and then it is ours.
    fn lacking(&mut self, e: &EnvelopeId, arc: Option<Arc>, now_ms: u64) -> Vec<Lacking> {
        let Some(m) = self.messages.get_mut(e) else { return Vec::new() };
        if m.ring_no != self.members_no {
            m.ring_no = self.members_no;
            m.ring = self.members.iter().map(|d| (place(e, d), *d)).collect();
            m.ring.sort_unstable();
        }
        let Some(m) = self.messages.get(e) else { return Vec::new() };
        let has = |d: &MemberDevice| m.have.contains(d) || m.sent.contains(d) || (m.given.contains(d) && !m.lacks.contains(d));
        m.ring
            .iter()
            .filter(|(place, d)| arc.is_none_or(|a| a.contains(*place)) && !has(d))
            .map(|(place, d)| Lacking { device: *d, place: *place, on: self.believed_on(d, now_ms), asks: self.asks(d) })
            .collect()
    }

    /// Rule 2, for an arc that is this duty's: over the links, and what is left by way of relays.
    fn hand(&mut self, duty: u64, mut arc: Arc, now_ms: u64, rng: &mut dyn CryptoRng, out: &mut Vec<Output>) {
        let Some(d) = self.duties.get(&duty) else { return };
        let e = d.e;
        let giver = if let Over::Link(g, _) = d.over { Some(g) } else { None };
        let mut lacking = self.lacking(&e, Some(arc), now_ms);
        let Some(m) = self.messages.get(&e) else { return };
        let (alone, until_ms) = (m.alone, m.until_ms);
        let cost_ms = u64::try_from(lacking.len()).unwrap_or(u64::MAX).saturating_mul(self.stamp_ms);
        if !alone && cost_ms > GROUP_SHARE_OVER_MS && now_ms.saturating_add(GROUP_SHARE_WAIT_MS) <= until_ms {
            let mut helpers: Vec<MemberDevice> =
                self.links.iter().filter(|h| Some(**h) != giver && !m.idle.contains(*h) && !m.lacks.contains(*h)).copied().collect();
            let most = cost_ms.saturating_add(GROUP_SHARE_OVER_MS / 2) / GROUP_SHARE_OVER_MS;
            draw(&mut helpers, usize::try_from(most).unwrap_or(usize::MAX).max(1), rng);
            let places: Vec<u16> = lacking.iter().map(|l| l.place).collect();
            if !helpers.is_empty() {
                let mut parts = arc.cut(&places, helpers.len().saturating_add(1));
                arc = parts.swap_remove(below(parts.len(), rng));
                for (to, part) in helpers.into_iter().zip(parts) {
                    self.piece(Some(duty), e, to, part, true, BTreeSet::new(), Way::Taking { given_ms: now_ms });
                    out.push(Output::Flow { to, e, arc: part });
                }
                lacking.retain(|l| arc.contains(l.place));
            }
        }
        // with a bigger arc a helper who knows nobody to ask could hit its limit before its end
        let parts = parts(self.stamp_ms).max(lacking.len().div_ceil(GROUP_ARC_DEVICES));
        let mut ask: Vec<u16> = lacking.iter().filter(|l| l.on && l.asks).map(|l| l.place).collect();
        // Too few in the group that are on, as far as we know: the arcs go by all who can answer
        // (rule 2). Not too few in this arc, or a lively group would guess as well.
        if self.knows_few() && !self.mine(&e) {
            ask.clear();
        } else if self.few_on(&e, now_ms) {
            ask = lacking.iter().filter(|l| l.asks).map(|l| l.place).collect();
        }
        if lacking.len() <= parts || ask.is_empty() || alone || !in_time(now_ms, until_ms) {
            self.copies_in(duty, &e, arc, &lacking, out);
            return;
        }
        for part in arc.cut(&ask, parts) {
            self.give(duty, &e, part, BTreeSet::new(), now_ms, rng, out);
        }
    }

    /// Whether fewer devices than one cuts parts for are believed to be on, in the whole group.
    fn few_on(&mut self, e: &EnvelopeId, now_ms: u64) -> bool {
        if let Some(few) = self.messages.get(e).and_then(|m| m.few_on) {
            return few;
        }
        let parts = parts(self.stamp_ms);
        let few = self.members.iter().filter(|d| self.believed_on(d, now_ms) && self.asks(d)).take(parts).count() < parts;
        if let Some(m) = self.messages.get_mut(e) {
            m.few_on = Some(few);
        }
        few
    }

    /// An arc for one of the devices in it, by way of relays: for one that is believed to be on, or
    /// else, if that's few in the whole group, for any that can ack. If there is none to ask, we
    /// serve it.
    #[allow(clippy::too_many_arguments)]
    fn give(&mut self, duty: u64, e: &EnvelopeId, arc: Arc, mut tried: BTreeSet<MemberDevice>, now_ms: u64, rng: &mut dyn CryptoRng, out: &mut Vec<Output>) {
        let lacking = self.lacking(e, Some(arc), now_ms);
        let ask: Vec<Lacking> = lacking.iter().filter(|l| l.asks && !tried.contains(&l.device)).copied().collect();
        let on: Vec<Lacking> = ask.iter().filter(|l| l.on).copied().collect();
        let of = if on.is_empty() && self.few_on(e, now_ms) { &ask } else { &on };
        let until_ms = self.messages.get(e).map_or(0, |m| m.until_ms);
        match of.get(below(of.len(), rng)) {
            Some(l) if lacking.len() > 1 && in_time(now_ms, until_ms) => {
                tried.insert(l.device);
                if let Some(m) = self.messages.get_mut(e) {
                    m.sent.insert(l.device);
                }
                let id = self.piece(Some(duty), *e, l.device, arc, l.on, tried, Way::Queued);
                self.queue(id, true);
            }
            _ => self.copies_in(duty, e, arc, &lacking, out),
        }
    }

    /// We serve this arc of the duty's ourselves, in small parts: "served" goes for each, so what
    /// is done stays done if we come to a limit.
    fn copies_in(&mut self, duty: u64, e: &EnvelopeId, arc: Arc, to: &[Lacking], out: &mut Vec<Output>) {
        if let Some(m) = self.messages.get_mut(e) {
            m.alone_in.push(arc);
        }
        let places: Vec<u16> = to.iter().map(|l| l.place).collect();
        for a in arc.cut(&places, to.len().div_ceil(GROUP_PARTS_SLOW)) {
            let part = self.duty(*e, Over::Part(duty, a));
            if let Some(d) = self.duties.get_mut(&duty) {
                d.open = d.open.saturating_add(1);
            }
            let to: Vec<Lacking> = to.iter().filter(|l| a.contains(l.place)).copied().collect();
            self.copies(part, e, &to);
            self.close(part, 0, out);
        }
    }

    /// A copy for each. "Served" waits for the acks of those who seem to be on. It doesn't wait for
    /// those who seem to be off, who come last. *Of somebody without a session with us we can't
    /// tell,* so there it waits until the copy has left.
    fn copies(&mut self, duty: u64, e: &EnvelopeId, to: &[Lacking]) {
        for l in to {
            self.copy((l.on || !l.asks).then_some(duty), e, l.device, l.on);
        }
    }

    /// One in the first round, or, if the device doesn't seem to be on, in the second.
    fn copy(&mut self, duty: Option<u64>, e: &EnvelopeId, to: MemberDevice, on: bool) {
        if let Some(m) = self.messages.get_mut(e) {
            m.sent.insert(to);
        }
        let id = self.piece(duty, *e, to, Arc::EMPTY, on, BTreeSet::new(), Way::Queued);
        self.queue(id, on);
    }

    fn mine(&self, e: &EnvelopeId) -> bool {
        self.messages.get(e).is_some_and(|m| m.writer == Some(self.me))
    }

    fn queue(&mut self, id: u64, first: bool) {
        let mine = self.pieces.get(&id).is_some_and(|p| self.mine(&p.e));
        match (mine, first) {
            (true, true) => self.own.push_back(id),
            (true, false) => self.own_then.push_back(id),
            (false, _) => self.others.push(id),
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn piece(&mut self, duty: Option<u64>, e: EnvelopeId, to: MemberDevice, arc: Arc, seems_on: bool, tried: BTreeSet<MemberDevice>, way: Way) -> u64 {
        let id = self.id();
        self.pieces.insert(id, Piece { duty, e, to, arc, seems_on, tried, covered: Vec::new(), acks: 0, way });
        if let Some(d) = duty.and_then(|d| self.duties.get_mut(&d)) {
            d.open = d.open.saturating_add(1);
        }
        id
    }

    /// One piece less to wait for.
    fn done(&mut self, id: u64, acks: u16, out: &mut Vec<Output>) {
        let Some(p) = self.pieces.remove(&id) else { return };
        let Some(duty) = p.duty else { return };
        if !p.arc.is_empty() {
            self.tell_up(p.duty, p.arc, acks, out);
        }
        self.close(duty, acks, out);
    }

    /// This part of a duty's arc is done: whoever gave us the arc hears it now. The whole arc it
    /// hears of when the duty closes.
    fn tell_up(&self, duty: Option<u64>, arc: Arc, acks: u16, out: &mut Vec<Output>) {
        let Some(d) = duty.and_then(|d| self.duties.get(&d)) else { return };
        if let Over::Link(to, whole) = d.over
            && whole != arc
        {
            out.push(Output::Served { to, e: d.e, arc, acks });
        }
    }

    fn close(&mut self, duty: u64, acks: u16, out: &mut Vec<Output>) {
        let Some(d) = self.duties.get_mut(&duty) else { return };
        d.acks = d.acks.saturating_add(acks);
        d.open = d.open.saturating_sub(1);
        if d.open > 0 {
            return;
        }
        let (e, over, acks) = (d.e, d.over, d.acks);
        self.duties.remove(&duty);
        match over {
            Over::Nobody => {}
            Over::Link(to, arc) => out.push(Output::Served { to, e, arc, acks }),
            Over::Part(of, arc) => {
                self.tell_up(Some(of), arc, acks, out);
                self.close(of, acks, out);
            }
        }
    }

    /// These pieces came to nothing. Their arcs go to others, but for what is served already.
    /// Whoever was asked by way of relays and didn't ack counts as off (rule 3).
    fn give_again(&mut self, ids: Vec<u64>, now_ms: u64, rng: &mut dyn CryptoRng, out: &mut Vec<Output>) {
        for id in ids {
            // The one that is being stamped is on its way whatever happens.
            if self.leaving == Some(id) {
                continue;
            }
            let Some(p) = self.pieces.get_mut(&id) else { continue };
            let (duty, e, to, arc, acks, way) = (p.duty, p.e, p.to, p.arc, p.acks, p.way);
            let (tried, covered) = (std::mem::take(&mut p.tried), std::mem::take(&mut p.covered));
            if matches!(way, Way::Acking { .. } | Way::Leaving) {
                self.acked_ms.remove(&to);
                if p.seems_on
                    && let Some(m) = self.messages.get_mut(&e)
                {
                    // Its copy had no mailbox tags. Another one goes with the arc, by whoever serves
                    // that, or by us in the second round.
                    m.sent.remove(&to);
                    if arc.is_empty() && self.members.contains(&to) {
                        self.copy(None, &e, to, false);
                    }
                }
            }
            if let (Some(duty), false) = (duty, arc.is_empty()) {
                if matches!(way, Way::Taking { .. } | Way::Serving { .. }) {
                    if let Some(m) = self.messages.get_mut(&e) {
                        m.idle.insert(to);
                    }
                    for rest in arc.without(&covered) {
                        self.hand(duty, rest, now_ms, rng, out);
                    }
                } else {
                    self.give(duty, &e, arc, tried, now_ms, rng, out);
                }
            }
            // not `done`: nothing of it is served by this
            self.pieces.remove(&id);
            if let Some(duty) = duty {
                self.close(duty, acks, out);
            }
        }
    }

    // --- time and the queue ---------------------------------------------------------------------

    fn time(&mut self, now_ms: u64, rng: &mut dyn CryptoRng, out: &mut Vec<Output>) {
        let over = self.pieces_where(|p| p.way.until_ms().is_some_and(|t| t <= now_ms));
        self.give_again(over, now_ms, rng, out);
        self.held.retain(|h| {
            let over = h.until_ms <= now_ms;
            if over {
                out.push(Output::Ack { came: h.came });
            }
            !over
        });
        if now_ms < self.tidy_ms {
            return;
        }
        self.tidy_ms = now_ms.saturating_add(TIDY_MS);
        let busy: BTreeSet<EnvelopeId> = self.duties.values().map(|d| d.e).chain(self.pieces.values().map(|p| p.e)).collect();
        self.messages.retain(|e, m| {
            let at_work = busy.contains(e);
            if !at_work {
                // 25 KB for 499 devices, and quickly made again
                (m.ring, m.ring_no) = (Vec::new(), 0);
            }
            at_work || now_ms <= m.kept_ms
        });
        self.rates.tidy(now_ms);
    }

    /// The first round of what is ours, what is for others, the second round of what is ours.
    ///
    /// For others, the message that we have made the fewest copies of comes first. So one that a
    /// cheat sends to all with big arcs waits for the rest, and not the other way round.
    fn next_piece(&mut self, now_ms: u64) -> Option<u64> {
        if let Some(id) = self.own.pop_front() {
            return Some(id);
        }
        let mut best: Option<((usize, bool), usize)> = None;
        if self.rates.may_help(now_ms) {
            self.others.retain(|id| self.pieces.contains_key(id));
            for (i, p) in self.others.iter().enumerate().filter_map(|(i, id)| Some((i, self.pieces.get(id)?))) {
                let made = self.messages.get(&p.e).map_or(0, |m| m.made);
                // an arc counts to the first round also if it goes to somebody by guess
                let key = (made, p.arc.is_empty() && !p.seems_on);
                if best.is_none_or(|(k, _)| key < k) {
                    best = Some((key, i));
                }
            }
        }
        match best {
            Some(((_, second), i)) if !second || self.own_then.is_empty() => Some(self.others.remove(i)),
            _ => self.own_then.pop_front(),
        }
    }

    /// One copy at a time: what comes to be known meanwhile can still save a stamp.
    fn next_copy(&mut self, now_ms: u64, rng: &mut dyn CryptoRng, out: &mut Vec<Output>) {
        while self.leaving.is_none() {
            let Some(id) = self.next_piece(now_ms) else { return };
            let Some(p) = self.pieces.get_mut(&id) else { continue };
            let (e, to, arc, seems_on) = (p.e, p.to, p.arc, p.seems_on);
            let Some(m) = self.messages.get_mut(&e) else { continue };
            let mine = m.writer == Some(self.me);
            if arc.is_empty() && m.have.contains(&to) {
                self.done(id, 0, out);
                continue;
            }
            if !mine && (m.made >= self.help_copies || now_ms > m.until_ms) {
                self.stop(&e);
                continue;
            }
            if !arc.is_empty() && !in_time(now_ms, m.until_ms) {
                // it would come too late to be served
                self.unsent(id);
                self.give_again(vec![id], now_ms, rng, out);
                continue;
            }
            m.made = m.made.saturating_add(1);
            if !mine {
                self.rates.helped(now_ms);
            }
            p.way = Way::Leaving;
            self.leaving = Some(id);
            out.push(Output::Copy { copy: id, to, e, arc, seems_on });
        }
    }

    /// Nothing more for this message of somebody else, and no word of it to anybody: whoever gave us
    /// an arc over a link hears no "served", and what nobody serves shows by §5.5.
    fn stop(&mut self, e: &EnvelopeId) {
        if let Some(m) = self.messages.get_mut(e) {
            m.stopped = true;
        }
        self.pieces.retain(|_, p| p.e != *e);
        self.duties.retain(|_, d| d.e != *e);
    }

    /// The device of a piece that never left still needs a copy.
    fn unsent(&mut self, id: u64) {
        if let Some(p) = self.pieces.get_mut(&id) {
            p.tried.remove(&p.to);
            if let Some(m) = self.messages.get_mut(&p.e) {
                m.sent.remove(&p.to);
            }
        }
    }
}

impl Message {
    fn new(writer: Option<MemberDevice>, from_ms: u64, now_ms: u64, told: bool) -> Self {
        Self {
            writer,
            seq: 0,
            until_ms: from_ms.saturating_add(GROUP_ARC_LIFE_MS),
            kept_ms: now_ms.saturating_add(GROUP_ARC_LIFE_MS.saturating_mul(2)),
            counted: false,
            alone: false,
            told,
            have: writer.into_iter().collect(),
            given: BTreeSet::new(),
            lacks: BTreeSet::new(),
            sent: BTreeSet::new(),
            idle: BTreeSet::new(),
            ring: Vec::new(),
            ring_no: 0,
            alone_in: Vec::new(),
            few_on: None,
            made: 0,
            stopped: false,
        }
    }
}

/// Whether an arc that leaves now by way of relays comes while it is good.
fn in_time(now_ms: u64, until_ms: u64) -> bool {
    now_ms.saturating_add(GROUP_HAND_WAIT_MS) <= until_ms
}

/// The message alone, for those of `plain` that got no arc with it.
fn give_plain(e: EnvelopeId, plain: Vec<MemberDevice>, out: &mut Vec<Output>) {
    let with_arc: BTreeSet<MemberDevice> = out.iter().filter_map(|o| if let Output::Flow { to, e: x, .. } = o { (*x == e).then_some(*to) } else { None }).collect();
    out.extend(plain.into_iter().filter(|d| !with_arc.contains(d)).map(|to| Output::Flow { to, e, arc: Arc::EMPTY }));
}
