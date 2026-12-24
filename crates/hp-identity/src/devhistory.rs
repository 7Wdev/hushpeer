//! The history copy of a device link (M5a §2.7), pure: E's [`HistorySender`] and N's
//! [`HistoryReceiver`]. Reading conversations and messages out of E's store, writing them into
//! N's and the link itself are the driver's (`hp-node`); this layer fixes the order, the
//! positions, the window, the acknowledgements, the resume and the end.
//!
//! **E.** The order is fixed at the commit point from a snapshot: the conversations by last
//! activity, newest first, and in each its messages newest first ([`ConvPlan`]).
//! - Tails first: for each conversation in order, its row, then its newest [`HISTORY_TAIL`]
//!   messages ([`Unit`]). Then the rest, round-robin across the conversations in batches of
//!   `HISTORY_TAIL`.
//! - `HistorySeek { conv_id }` sends the rest of that conversation next, after the records
//!   already queued. One seek at a time; a new one replaces it; one for a conversation that is
//!   done or not in the copy is ignored.
//! - Each record gets the next position, counted from 1; `HistoryAck.upto` and `Resume.upto`
//!   count in this order, seeks included.
//! - **Window:** a `HistoryRecords` message goes only if the encodings (`kind ‖ ver ‖ len ‖
//!   body`) of every record sent past the last acknowledged one, and of its own, fit within
//!   `HISTORY_AHEAD_MAX`. A message is never split to fit; one message always fits once N has
//!   acknowledged everything.
//! - Records are packed greedily: in order, into as few messages as fit `DEVLINK_SEALED_PLAIN_MAX`.
//! - A message body longer than one record holds goes as one `Message` record and its
//!   `MessageMore` pieces, in order.
//! - After the last record: `HistoryEnd { count }`, `count` the last position (0 with no history).
//! - **Two acks at the last position** (the stand-in's review of `3f48b51`, x1 and x2): when N's
//!   ack rule puts an ordinary ack exactly at the last position, N acknowledges it twice, the
//!   ordinary ack and then the final one after `HistoryEnd`. E counts records and encodings by
//!   N's rule (both counts start again at every ack point and after a resume), so it knows to
//!   wait for the second; only that one ends the copy.
//! - **Resume:** `Resume { upto }` sends again every record after `upto`, and `HistoryEnd` after
//!   them; the window counts again from `upto`. First each kept message is checked against the
//!   store again ([`Fresh`], the stand-in's point, issue #1, 19:34Z): one that expired since is left
//!   out with its reactions and edges; one deleted since goes as its deletion marker (the store's
//!   marker body, a Delete content object that keeps the parents, with the deleted flag; no
//!   pieces and no reactions, as the store dropped them), because other messages may name it as
//!   a parent and N's row must still decode as a graph node. Positions after
//!   `upto` are then given again, in order. An `upto` inside a message is `BadRecord`,
//!   in an ack too: N never acknowledges one (below).
//! - **After a restart of E** ([`HistorySender::restored`]) the kept records are gone. The driver
//!   stored, with each ack, up to where each conversation is with N ([`HistorySender::progress`]),
//!   and the copy goes on behind that. N may have stored more than the last ack that E got to
//!   store: those messages come again and N, which has them, leaves them out. Positions go on from
//!   `Resume.upto`, whatever E had.
//!
//! **N.** Records are checked as they come (each body by `HistoryItem::from_record`; a message's
//! `MessageMore` pieces follow it in order, with no gap, ending at `body_len`, and nothing comes
//! between them).
//! - **Acknowledgement:** N commits and acknowledges at `txn_records` records past the last ack
//!   (`HISTORY_TXN_RECORDS`, 500 by default), or right after the record that brings their
//!   encodings to `HISTORY_AHEAD_MAX / 2` (2 MiB) or more, whichever comes first, **but never
//!   inside a message:** one that is due before a message's last piece comes right after that
//!   piece. The counts start again at every ack and after a resume (Q-M5a-29).
//! - So a commit holds whole items only and `upto` stands between two of them: a device that
//!   restarts goes on from there with nothing but its store ([`HistoryReceiver::restored`]).
//! - A `Message` whose whole body does not decode as a content object is refused: every stored
//!   message must load as a graph node (`hp-session::store::load`), or the account would not open.
//! - **Resume:** everything after the last commit is forgotten; `Resume.upto` is the committed
//!   position.
//! - **End:** `HistoryEnd.count` must be the last position received, with no message pending,
//!   else `BadRecord`; N then commits the rest and sends the final `HistoryAck { upto = count }`.
//!
//! Every failure is `LinkAborted(BadRecord)`; the driver sends the sealed `Abort`.

use std::collections::{BTreeMap, VecDeque};

use hp_wire::consts::{DEVLINK_RECORD_HEADER_LEN, DEVLINK_SEALED_PLAIN_MAX, HISTORY_AHEAD_MAX, HISTORY_TXN_RECORDS};
use hp_wire::devlink::{AbortReason, Record, SealedInner};
use hp_wire::devrecord::{HistoryItem, MessageHead, UserText, MESSAGE_HEAD_LEN};
use zeroize::Zeroizing;

use crate::error::{IdentityError, Result};

/// Messages per conversation per round (M5a §2.7, §7.5). *Belongs in `hp-wire` `consts.rs`*
/// (spec §7.5), where it is not yet; moved there when it is.
pub const HISTORY_TAIL: u32 = 50;

/// `inner_type (1) ‖ count (2)` in front of the records of a `HistoryRecords` message.
const MSG_HEAD: usize = 1 + 2;
/// The largest record body that fits a `HistoryRecords` message on its own.
pub const RECORD_BODY_MAX: usize = DEVLINK_SEALED_PLAIN_MAX - MSG_HEAD - DEVLINK_RECORD_HEADER_LEN;
/// `conv_id ‖ message_id ‖ offset` in front of a `MessageMore` piece's data.
const MORE_HEAD: usize = 16 + 8 + 4;

fn bad() -> IdentityError {
    IdentityError::LinkAborted(AbortReason::BadRecord)
}

/// A record's encoding on the wire, `kind ‖ ver ‖ len ‖ body`: what the window and the ack
/// rule count.
pub fn encoded_len(r: &Record) -> usize {
    DEVLINK_RECORD_HEADER_LEN + r.body.len()
}

fn copy(r: &Record) -> Record {
    Record { kind: r.kind, body: Zeroizing::new(r.body.to_vec()) }
}

// ------------------------------------------------------------------------------------ E: plan

/// One conversation of the snapshot: its id and how many messages it has (indexed from 0,
/// newest first).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConvPlan {
    pub conv_id: [u8; 16],
    pub messages: u32,
}

/// What is left of a conversation after a restart of E ([`HistorySender::restored`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ConvLeft {
    /// Its id and how many messages are left, indexed from 0 again.
    pub plan: ConvPlan,
    /// `None`: not even its row is with N. Else how many of its messages are.
    pub sent: Option<u32>,
}

/// What E loads next from its store and hands to [`HistorySender::push_row`] or
/// [`HistorySender::push_message`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    /// The row of conversation `conv` (an index into the plan).
    Row { conv: usize },
    /// Message `index` (0 = newest) of conversation `conv`.
    Message { conv: usize, index: u32 },
}

struct Conv {
    plan: ConvPlan,
    row_sent: bool,
    /// The next message index to send.
    next: u32,
    /// Its messages that go in the tails phase.
    tail: u32,
}

impl Conv {
    fn done(&self) -> bool {
        self.row_sent && self.next >= self.plan.messages
    }
}

/// The order of the copy: tails first, then round-robin, with one seek at a time.
struct Order {
    convs: Vec<Conv>,
    /// Tails phase: the conversation being sent; `convs.len()` once every tail is out.
    tail_at: usize,
    /// Round-robin phase: the conversation being sent and how many of its batch are out.
    rr_at: usize,
    rr_sent: u32,
    seek: Option<usize>,
}

impl Order {
    fn new(plan: &[ConvLeft]) -> Self {
        let conv = |l: &ConvLeft| Conv { plan: l.plan, row_sent: l.sent.is_some(), next: 0, tail: HISTORY_TAIL.saturating_sub(l.sent.unwrap_or(0)) };
        Self { convs: plan.iter().map(conv).collect(), tail_at: 0, rr_at: 0, rr_sent: 0, seek: None }
    }

    fn exhausted(&self) -> bool {
        self.convs.iter().all(Conv::done)
    }

    /// The next unit of conversation `i`, if it has one: its row first.
    fn take(&mut self, i: usize) -> Option<Unit> {
        let c = self.convs.get_mut(i)?;
        if !c.row_sent {
            c.row_sent = true;
            return Some(Unit::Row { conv: i });
        }
        if c.next < c.plan.messages {
            let index = c.next;
            c.next += 1;
            return Some(Unit::Message { conv: i, index });
        }
        None
    }

    fn next(&mut self) -> Option<Unit> {
        if let Some(i) = self.seek {
            if let Some(u) = self.take(i) {
                return Some(u);
            }
            self.seek = None;
        }
        // tails: the row and the newest HISTORY_TAIL of each conversation, in order
        while self.tail_at < self.convs.len() {
            let i = self.tail_at;
            let c = &self.convs[i];
            if !c.row_sent || c.next < c.plan.messages.min(c.tail) {
                return self.take(i);
            }
            self.tail_at += 1;
        }
        // the rest: round-robin, HISTORY_TAIL at a time
        if self.exhausted() {
            return None;
        }
        loop {
            let i = self.rr_at % self.convs.len();
            if self.rr_sent < HISTORY_TAIL
                && let Some(u) = self.take(i)
            {
                self.rr_sent += 1;
                return Some(u);
            }
            self.rr_at = (self.rr_at + 1) % self.convs.len();
            self.rr_sent = 0;
        }
    }

    /// `HistorySeek`: ignored for a conversation not in the copy or already done.
    fn seek(&mut self, conv_id: &[u8; 16]) {
        if let Some(i) = self.convs.iter().position(|c| &c.plan.conv_id == conv_id)
            && !self.convs[i].done()
        {
            self.seek = Some(i);
        }
    }
}

// ---------------------------------------------------------------------------------- E: sender

/// What [`HistorySender::on_ack`] concluded.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Acked {
    /// More to come.
    Continue,
    /// The final ack: every record and `HistoryEnd` are acknowledged; the copy is done.
    Done,
}

/// A message as the store has it at a resume ([`HistorySender::on_resume`]).
#[derive(Clone, PartialEq, Eq)]
pub enum Fresh {
    /// Unchanged: send the kept records again.
    Keep,
    /// Its `expires_ms` has passed, or it is gone: leave it out, with its reactions and edges.
    Expired,
    /// Deleted: the store's marker body (a Delete content object naming the message, with its
    /// parents) replaces the kept body; its reactions go, its parent edges stay.
    Deleted(Vec<u8>),
}

impl core::fmt::Debug for Fresh {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Keep => f.write_str("Keep"),
            Self::Expired => f.write_str("Expired"),
            Self::Deleted(m) => write!(f, "Deleted(marker len {})", m.len()),
        }
    }
}

/// A message's key: `(conv_id, message_id)`.
type MsgKey = ([u8; 16], [u8; 8]);

/// What a kept record belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Role {
    Row,
    Head,
    More,
    Reaction,
    Edge,
}

/// One queued record: its position, the record, and the message it belongs to.
struct Queued {
    pos: u64,
    rec: Record,
    msg: Option<MsgKey>,
    role: Role,
}

impl Queued {
    /// Whether an item ends with this record, `next` being the one behind it: the only places
    /// where N acknowledges.
    fn ends_item(&self, next: Option<&Queued>) -> bool {
        !matches!((self.role, next), (Role::Head | Role::More, Some(n)) if n.role == Role::More)
    }
}

/// E's side of the history copy.
pub struct HistorySender {
    order: Order,
    /// N's ack rule: records per transaction (`HISTORY_TXN_RECORDS`).
    txn_records: u32,
    /// N's ack rule replayed over the records since the start or the last resume: records and
    /// encodings since the last ack point, and whether the last record was one.
    since_recs: u32,
    since_bytes: usize,
    last_is_ack_point: bool,
    /// Acks seen at the current last position, to tell N's ordinary ack there from its final
    /// one; back to 0 whenever a new position is given.
    acks_at_last: u32,
    /// Records made and not yet sent, with their positions.
    unsent: VecDeque<Queued>,
    /// Records sent and not yet acknowledged, kept for a resume.
    inflight: VecDeque<Queued>,
    /// Encodings sent past the last ack.
    outstanding: usize,
    /// Positions given so far (the last one).
    last_pos: u64,
    acked: u64,
    /// Each unit loaded and not yet all with N, with its last record's position (the one before
    /// it for a unit that gave no record), in order.
    units: VecDeque<(u64, Unit)>,
    /// The unit being loaded ([`Self::next_unit`]).
    loading: Option<Unit>,
    /// The newest unit of each conversation that is all with N, since [`Self::progress`] was asked.
    progress: BTreeMap<usize, Unit>,
    /// Restarted: nothing goes, and no ack is taken, before `Resume`.
    waits: bool,
    end_sent: bool,
    done: bool,
}

impl core::fmt::Debug for HistorySender {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "HistorySender(last {}, acked {}, inflight {})", self.last_pos, self.acked, self.inflight.len())
    }
}

impl HistorySender {
    /// The copy of `plan` (conversations by last activity, newest first), for an N with the
    /// default ack rule. An empty plan copies nothing and ends at once with `HistoryEnd { count: 0 }`.
    pub fn new(plan: &[ConvPlan]) -> Self {
        Self::with_txn(plan, HISTORY_TXN_RECORDS)
    }

    /// As [`Self::new`], for an N whose transactions hold `txn_records` records (measurement only).
    pub fn with_txn(plan: &[ConvPlan], txn_records: u32) -> Self {
        let left: Vec<ConvLeft> = plan.iter().map(|&plan| ConvLeft { plan, sent: None }).collect();
        Self { waits: false, ..Self::restored(&left, txn_records) }
    }

    /// The rest of a copy after a restart of E, in the first copy's order of conversations. It
    /// sends nothing until N's `Resume` ([`Self::on_resume`]), which says where the positions go on.
    pub fn restored(plan: &[ConvLeft], txn_records: u32) -> Self {
        Self {
            order: Order::new(plan),
            txn_records: txn_records.max(1),
            since_recs: 0,
            since_bytes: 0,
            last_is_ack_point: false,
            acks_at_last: 0,
            unsent: VecDeque::new(),
            inflight: VecDeque::new(),
            outstanding: 0,
            last_pos: 0,
            acked: 0,
            units: VecDeque::new(),
            loading: None,
            progress: BTreeMap::new(),
            waits: true,
            end_sent: false,
            done: false,
        }
    }

    /// N's ack rule, one more record of encoding `len`: whether it is an ack point. `ends`: an
    /// item ends with it.
    fn count(&mut self, len: usize, ends: bool) {
        self.since_recs += 1;
        self.since_bytes += len;
        self.last_is_ack_point = ends && (self.since_recs >= self.txn_records || self.since_bytes >= HISTORY_AHEAD_MAX / 2);
        if self.last_is_ack_point {
            self.since_recs = 0;
            self.since_bytes = 0;
        }
    }

    /// The conversation id of plan index `conv`.
    pub fn conv_id(&self, conv: usize) -> Option<[u8; 16]> {
        self.order.convs.get(conv).map(|c| c.plan.conv_id)
    }

    /// Whether E should load more units now: the plan has more, and less than one full message
    /// is queued unsent.
    pub fn wants_units(&self) -> bool {
        !self.done && !self.waits && !self.order.exhausted() && self.unsent.iter().map(|q| encoded_len(&q.rec)).sum::<usize>() < DEVLINK_SEALED_PLAIN_MAX
    }

    /// The next unit to load, in the copy's order. What is pushed until the next call is its; one
    /// that gives no record (a message that is gone or expired) is not pushed at all.
    pub fn next_unit(&mut self) -> Option<Unit> {
        self.loaded();
        if self.done || self.waits {
            return None;
        }
        self.loading = self.order.next();
        self.loading
    }

    /// The unit being loaded is all in the queue.
    fn loaded(&mut self) {
        if let Some(u) = self.loading.take() {
            self.units.push_back((self.last_pos, u));
            self.settle();
        }
    }

    /// The units that are all with N, into `progress`.
    fn settle(&mut self) {
        while let Some((_, u)) = self.units.pop_front_if(|(p, _)| *p <= self.acked) {
            let conv = match u {
                Unit::Row { conv } | Unit::Message { conv, .. } => conv,
            };
            // a conversation's units go in its own order, seeks or not
            self.progress.insert(conv, u);
        }
    }

    /// The newest unit of each conversation that N has all of, for those where it moved since the
    /// last call: what E stores, to go on behind it after a restart.
    pub fn progress(&mut self) -> Vec<Unit> {
        self.loaded();
        core::mem::take(&mut self.progress).into_values().collect()
    }

    /// `HistorySeek` from N.
    pub fn seek(&mut self, conv_id: &[u8; 16]) {
        self.order.seek(conv_id);
    }

    fn queue(&mut self, item: &HistoryItem, msg: Option<MsgKey>, role: Role, ends: bool) -> Result<()> {
        let rec = item.to_record().map_err(|_| IdentityError::InvalidInput("history record"))?;
        self.last_pos += 1;
        self.count(encoded_len(&rec), ends);
        self.acks_at_last = 0;
        self.unsent.push_back(Queued { pos: self.last_pos, rec, msg, role });
        Ok(())
    }

    /// A [`Unit::Row`]: the conversation's row (`HistoryItem::Conversation`).
    pub fn push_row(&mut self, row: &HistoryItem) -> Result<()> {
        if !matches!(row, HistoryItem::Conversation { .. }) {
            return Err(IdentityError::InvalidInput("a conversation row"));
        }
        self.queue(row, None, Role::Row, true)
    }

    /// A [`Unit::Message`]: the message with its whole body in `head.body` (`body_len` its
    /// length), then its reactions and its parent edges. A message whose `expires_ms` has passed
    /// by `now_ms` (the time of this load, not of the commit point) is skipped, with its
    /// reactions and edges. A body longer than one record goes as `Message` and `MessageMore`
    /// pieces.
    pub fn push_message(&mut self, head: &MessageHead, reactions: &[HistoryItem], parents: &[HistoryItem], now_ms: u64) -> Result<()> {
        if head.expires_ms.is_some_and(|t| t <= now_ms) {
            return Ok(());
        }
        if head.body.len() != head.body_len as usize {
            return Err(IdentityError::InvalidInput("the whole body"));
        }
        let key = Some((head.conv_id, head.message_id));
        let first = head.body.len().min(RECORD_BODY_MAX - MESSAGE_HEAD_LEN);
        let mut h = head.clone();
        h.body = UserText(head.body.0[..first].to_vec());
        self.queue(&HistoryItem::Message(h), key, Role::Head, first == head.body.len())?;
        let mut off = first;
        while off < head.body.len() {
            let n = (head.body.len() - off).min(RECORD_BODY_MAX - MORE_HEAD);
            let more = HistoryItem::MessageMore {
                conv_id: head.conv_id,
                message_id: head.message_id,
                offset: u32::try_from(off).map_err(|_| IdentityError::InvalidInput("body offset"))?,
                data: UserText(head.body.0[off..off + n].to_vec()),
            };
            off += n;
            self.queue(&more, key, Role::More, off == head.body.len())?;
        }
        for r in reactions {
            if !matches!(r, HistoryItem::Reaction { .. }) {
                return Err(IdentityError::InvalidInput("a reaction"));
            }
            self.queue(r, key, Role::Reaction, true)?;
        }
        for p in parents {
            if !matches!(p, HistoryItem::ParentEdge { .. }) {
                return Err(IdentityError::InvalidInput("a parent edge"));
            }
            self.queue(p, key, Role::Edge, true)?;
        }
        Ok(())
    }

    /// The next message to seal, or `None` while the window is full or nothing is queued yet.
    /// When the plan is done and every record has been sent, it is `HistoryEnd`, once (again
    /// after a resume).
    pub fn next_message(&mut self) -> Option<SealedInner> {
        if self.done || self.waits {
            return None;
        }
        if self.unsent.is_empty() {
            if self.order.exhausted() && !self.end_sent {
                self.end_sent = true;
                return Some(SealedInner::HistoryEnd(self.last_pos));
            }
            return None;
        }
        let mut take = 0usize;
        let mut plain = MSG_HEAD;
        let mut enc = 0usize;
        for q in &self.unsent {
            let e = encoded_len(&q.rec);
            if plain + e > DEVLINK_SEALED_PLAIN_MAX {
                break;
            }
            plain += e;
            enc += e;
            take += 1;
        }
        if take == 0 || self.outstanding + enc > HISTORY_AHEAD_MAX {
            return None;
        }
        let mut recs = Vec::with_capacity(take);
        for _ in 0..take {
            let Some(q) = self.unsent.pop_front() else { break };
            recs.push(copy(&q.rec));
            self.inflight.push_back(q);
        }
        self.outstanding += enc;
        Some(SealedInner::HistoryRecords(recs))
    }

    /// The last position sent.
    fn sent_upto(&self) -> u64 {
        self.inflight.back().map(|q| q.pos).unwrap_or(self.acked)
    }

    /// `HistoryAck { upto }`: never backwards, never past what was sent.
    pub fn on_ack(&mut self, upto: u64) -> Result<Acked> {
        if self.done || self.waits || upto < self.acked || upto > self.sent_upto() {
            return Err(bad());
        }
        self.loaded();
        while self.inflight.front().is_some_and(|q| q.pos <= upto) {
            if let Some(q) = self.inflight.pop_front() {
                self.outstanding -= encoded_len(&q.rec);
            }
        }
        if self.inflight.front().or(self.unsent.front()).is_some_and(|q| q.role == Role::More) {
            return Err(bad()); // inside a message: N's rule waits for its last piece
        }
        self.acked = upto;
        self.settle();
        // every ack at the current last position counts, also one that comes before every unit is
        // loaded (the stand-in's y1: the units left may all have expired, so no record follows)
        if upto == self.last_pos {
            self.acks_at_last += 1;
        }
        // N acknowledges the last position twice when its rule puts an ordinary ack there
        let need = if self.last_is_ack_point { 2 } else { 1 };
        if self.end_sent && upto == self.last_pos && self.order.exhausted() && self.unsent.is_empty() && self.inflight.is_empty() && self.acks_at_last >= need {
            self.done = true;
            return Ok(Acked::Done);
        }
        Ok(Acked::Continue)
    }

    /// `Resume { upto }` under fresh keys: every record after `upto` goes again, then
    /// `HistoryEnd`; the window counts from `upto`. `fresh(conv_id, message_id)` says what the
    /// store holds now for each kept message whose `Message` record is after `upto` (see the
    /// module docs); positions after `upto` are given again.
    pub fn on_resume(&mut self, upto: u64, mut fresh: impl FnMut(&[u8; 16], &[u8; 8]) -> Fresh) -> Result<()> {
        if self.waits {
            // after a restart: nothing was kept, and the units behind what N had go next
            self.waits = false;
            self.acked = upto;
            self.last_pos = upto;
            return Ok(());
        }
        if self.done || upto < self.acked || upto > self.sent_upto() {
            return Err(bad());
        }
        self.loaded();
        let mut kept: Vec<Queued> = Vec::new();
        while let Some(q) = self.inflight.pop_front() {
            if q.pos > upto {
                kept.push(q);
            }
        }
        kept.extend(self.unsent.drain(..));
        if kept.first().is_some_and(|q| q.role == Role::More) {
            return Err(bad()); // inside a message: N never acknowledged that
        }
        // what N has all of, by the positions of before; then the others' new ones, below
        self.acked = upto;
        self.settle();
        // a message's records come together (head, pieces, reactions, edges); its head decides
        let mut out: VecDeque<Queued> = VecDeque::new();
        let mut verdict: Option<(MsgKey, Fresh)> = None;
        for mut q in kept {
            if q.role == Role::Head
                && let Some(key) = q.msg
            {
                let f = fresh(&key.0, &key.1);
                if let Fresh::Deleted(marker) = &f {
                    let HistoryItem::Message(mut h) = HistoryItem::from_record(&q.rec).map_err(|_| IdentityError::InvalidInput("a kept record"))? else {
                        return Err(IdentityError::InvalidInput("a kept record"));
                    };
                    if marker.is_empty() || marker.len() > RECORD_BODY_MAX - MESSAGE_HEAD_LEN {
                        return Err(IdentityError::InvalidInput("a deletion marker"));
                    }
                    // the deleted flag; `edited` stays as it was, as in E's store
                    h.deleted = true;
                    h.body = UserText(marker.clone());
                    h.body_len = u32::try_from(marker.len()).map_err(|_| IdentityError::InvalidInput("a deletion marker"))?;
                    q.rec = HistoryItem::Message(h).to_record().map_err(|_| IdentityError::InvalidInput("a deletion marker"))?;
                }
                verdict = Some((key, f));
            }
            let mine = matches!((&verdict, q.msg), (Some((k, _)), Some(m)) if *k == m) && q.role != Role::Row;
            let keep = !matches!(
                (mine.then(|| verdict.as_ref().map(|(_, f)| f)).flatten(), q.role),
                (Some(Fresh::Expired), _) | (Some(Fresh::Deleted(_)), Role::More | Role::Reaction)
            );
            if keep {
                out.push_back(q);
            }
        }
        // a unit ends with its last record that is still sent
        for (p, _) in self.units.iter_mut() {
            *p = upto + out.partition_point(|q| q.pos <= *p) as u64;
        }
        let mut pos = upto;
        for q in out.iter_mut() {
            pos += 1;
            q.pos = pos;
        }
        self.last_pos = pos;
        // N's counts start again after a resume
        self.since_recs = 0;
        self.since_bytes = 0;
        self.last_is_ack_point = false;
        for (i, q) in out.iter().enumerate() {
            self.count(encoded_len(&q.rec), q.ends_item(out.get(i + 1)));
        }
        self.acks_at_last = 0;
        self.unsent = out;
        self.outstanding = 0;
        self.end_sent = false;
        self.settle();
        Ok(())
    }

    /// Whether the final ack has come.
    pub fn done(&self) -> bool {
        self.done
    }

    /// Encodings sent past the last ack (the window's use).
    pub fn outstanding(&self) -> usize {
        self.outstanding
    }
}

// -------------------------------------------------------------------------------- N: receiver

/// A whole message's body must decode as a content object, as every stored message must load as a
/// graph node (`hp-session::store::load`; the stand-in's x3).
fn whole(head: &MessageHead) -> Result<()> {
    hp_wire::session::ContentObject::decode(&head.body.0).map(|_| ()).map_err(|_| bad())
}

/// A message whose `MessageMore` pieces are still coming.
struct Pending {
    head: MessageHead,
}

/// Something N must commit, then acknowledge with `HistoryAck { upto }` and report with
/// [`HistoryReceiver::committed`].
pub struct Commit {
    /// Whole items to store, in the order received.
    pub items: Vec<HistoryItem>,
    pub upto: u64,
    /// The `HistoryEnd`'s commit: after it, the final ack ends the copy.
    pub last: bool,
}

impl core::fmt::Debug for Commit {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Commit(items {}, upto {}, last {})", self.items.len(), self.upto, self.last)
    }
}

/// N's side of the history copy.
pub struct HistoryReceiver {
    txn_records: u32,
    /// The last position received.
    pos: u64,
    /// Records and encodings since the last ack point.
    since_records: u32,
    since_bytes: usize,
    pending: Option<Pending>,
    batch: Vec<HistoryItem>,
    /// The ack points made and not yet reported committed.
    marks: VecDeque<u64>,
    committed_pos: u64,
    ended: bool,
}

impl core::fmt::Debug for HistoryReceiver {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "HistoryReceiver(pos {}, committed {})", self.pos, self.committed_pos)
    }
}

impl Default for HistoryReceiver {
    fn default() -> Self {
        Self::new(HISTORY_TXN_RECORDS)
    }
}

impl HistoryReceiver {
    /// `txn_records`: records per transaction (`HISTORY_TXN_RECORDS`; another value only to
    /// measure, M5a step 6).
    pub fn new(txn_records: u32) -> Self {
        Self {
            txn_records: txn_records.max(1),
            pos: 0,
            since_records: 0,
            since_bytes: 0,
            pending: None,
            batch: Vec::new(),
            marks: VecDeque::new(),
            committed_pos: 0,
            ended: false,
        }
    }

    /// After a restart of N, whose store has everything up to `upto` ([`Commit::upto`]).
    pub fn restored(upto: u64, txn_records: u32) -> Self {
        Self { pos: upto, committed_pos: upto, ..Self::new(txn_records) }
    }

    fn one(&mut self, rec: &Record) -> Result<()> {
        let item = HistoryItem::from_record(rec).map_err(|_| bad())?;
        match (&mut self.pending, item) {
            (Some(p), HistoryItem::MessageMore { conv_id, message_id, offset, data }) => {
                if conv_id != p.head.conv_id || message_id != p.head.message_id || offset as usize != p.head.body.len() {
                    return Err(bad());
                }
                if p.head.body.len() + data.len() > p.head.body_len as usize {
                    return Err(bad());
                }
                p.head.body.0.extend_from_slice(&data.0);
                if p.head.body.len() == p.head.body_len as usize
                    && let Some(p) = self.pending.take()
                {
                    whole(&p.head)?;
                    self.batch.push(HistoryItem::Message(p.head));
                }
            }
            (Some(_), _) | (None, HistoryItem::MessageMore { .. }) => return Err(bad()),
            (None, HistoryItem::Message(head)) => {
                if head.body.len() > head.body_len as usize {
                    return Err(bad());
                }
                if head.body.len() == head.body_len as usize {
                    whole(&head)?;
                    self.batch.push(HistoryItem::Message(head));
                } else {
                    self.pending = Some(Pending { head });
                }
            }
            (None, item) => self.batch.push(item),
        }
        Ok(())
    }

    /// The records of one `HistoryRecords` message. Returns the commits it completes (often none;
    /// a message of many small records may complete several), each to store, acknowledge and
    /// report with [`Self::committed`], in order.
    pub fn on_records(&mut self, recs: &[Record]) -> Result<Vec<Commit>> {
        if self.ended {
            return Err(bad());
        }
        let mut out = Vec::new();
        for r in recs {
            self.one(r)?;
            self.pos += 1;
            self.since_records += 1;
            self.since_bytes += encoded_len(r);
            if self.pending.is_none() && (self.since_records >= self.txn_records || self.since_bytes >= HISTORY_AHEAD_MAX / 2) {
                out.push(Commit { items: core::mem::take(&mut self.batch), upto: self.pos, last: false });
                self.marks.push_back(self.pos);
                self.since_records = 0;
                self.since_bytes = 0;
            }
        }
        Ok(out)
    }

    /// `HistoryEnd { count }`: `count` must be the last position received, with no message
    /// pending. Returns the last commit, whose ack (`upto = count`) is the final one.
    pub fn on_end(&mut self, count: u64) -> Result<Commit> {
        if self.ended || count != self.pos || self.pending.is_some() {
            return Err(bad());
        }
        self.ended = true;
        self.marks.push_back(count);
        Ok(Commit { items: core::mem::take(&mut self.batch), upto: count, last: true })
    }

    /// The commit of `upto` is in the store: a resume will start from it.
    pub fn committed(&mut self, upto: u64) -> Result<()> {
        let Some(u) = self.marks.pop_front() else { return Err(IdentityError::InvalidInput("no commit pending")) };
        if u != upto {
            return Err(IdentityError::InvalidInput("commits reported out of order"));
        }
        self.committed_pos = u;
        Ok(())
    }

    /// After a drop: forgets everything past the last commit and returns `Resume.upto`.
    pub fn resume_upto(&mut self) -> u64 {
        self.pos = self.committed_pos;
        self.pending = None;
        self.batch.clear();
        self.marks.clear();
        self.since_records = 0;
        self.since_bytes = 0;
        self.ended = false;
        self.committed_pos
    }

    /// The last committed position.
    pub fn committed_upto(&self) -> u64 {
        self.committed_pos
    }
}

#[cfg(test)]
mod tests;
