//! The store side of a device link's history copy (M5a §2.7): E's snapshot and loads, the check
//! of kept messages at a resume, and N's import. The order, the positions, the window and the
//! acknowledgements are `hp_identity::devhistory`'s.
//!
//! **E.** [`Snapshot::take`] reads, in one transaction at the commit point, the conversations by
//! last activity (newest first) and each conversation's message ids, newest first. A conversation
//! with no contact row (removed, or blocked: `account::block` removes the contact) is left out.
//! A `Unit::Message { index }` is a position in that fixed id list (never an `OFFSET` into a later
//! query, which new messages would shift). Each message is read when its turn comes:
//! - a message that is gone, or expired (by `expires_ms` at this load, or already replaced by the
//!   expiry pass, `deleted = 2`), is not sent, nor its reactions or edges;
//! - a message whose body does not decode is not sent either: N would refuse the whole copy for
//!   it, and N's store could not load it (the stand-in's a3);
//! - an edit expires with the message it edited: it goes with the earlier of the two expiries, and
//!   not at all once that message has expired here (its row holds the text that was to disappear);
//! - a deleted message (`deleted = 1`) is sent as the store's marker (a Delete content object that
//!   keeps the parents) with the deleted flag, and its edges; it has no reactions any more;
//! - every other message goes with its reactions and its parent edges.
//!
//! **N.** [`Importer::import`] writes one commit's items in the caller's transaction, so a commit
//! is one transaction, and repeating it changes nothing (E resends a commit that N stored but did
//! not report before a drop):
//! - rows are inserted, never overwritten: a message or conversation N already has (from a
//!   contact, since the commit point) wins;
//! - a copied reaction is written with `graph_pos = -1`, below every position of N's own graph:
//!   positions of E's graph and N's cannot be compared, so any reaction N gets live wins (a4);
//! - a conversation whose contact N does not have, or has blocked, is not brought back, and
//!   neither are its messages. This is checked again in every commit, since the user can block or
//!   remove a contact while the copy runs (a1, a1b);
//! - edits and deletes held in `pending_edit` for a copied message are applied to it;
//! - every message written is returned as a graph node, for the session layer's graph in memory
//!   (`Device::restore_message`), as `hp_session::store::load` would build it.
//!
//! **N's last commit** (`last` given) also, in the same transaction:
//! - holds the copied edits and deletes whose target was not copied (E held them in its own
//!   `pending_edit`, which is not copied), and applies them at once if the target reached N live
//!   (a2). Copied ones whose target was copied are left alone: E has applied or refused them, and
//!   applying them again could bring back an older edit. If N has no target yet, the edit E shows
//!   in its place (`message.stand_in_for`, B8) is shown on N too (`view::show_held`);
//! - writes the copied reactions whose target was not copied, newest first, below N's own;
//! - runs again the delivery and read receipts N got live: one that came before the copy brought
//!   its message found no row (a5). Copied receipts are not run again: E has applied them, or
//!   ignored them under its read-receipt setting.
//!
//! What was copied is known from the rows themselves (`message.copied`), so the last commit is the
//! same when N restarted in between ([`crate::linkresume`]). Which conversations were left out is
//! asked again then; one that was left out has no row, so nothing of it is written.

use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use hp_identity::devhistory::{ConvLeft, ConvPlan, Fresh, HistorySender, Unit};
use hp_session::graph::Node;
use hp_store::sql::{params, params_from_iter, OptionalExtension, Transaction};
use hp_store::StoreError;
use hp_wire::consts::PENDING_EDITS_MAX;
use hp_wire::devrecord::{HistoryItem, MessageHead, UserText};
use hp_wire::session::{ctype, Content, ContentObject};

use crate::view::{self, Effect};

type R<T> = Result<T, StoreError>;

fn arr<const N: usize>(v: &[u8]) -> Option<[u8; N]> {
    <[u8; N]>::try_from(v).ok()
}

/// E's history at the commit point.
pub struct Snapshot {
    pub plan: Vec<ConvPlan>,
    rows: Vec<HistoryItem>,
    ids: Vec<Vec<[u8; 8]>>,
    /// The place of each conversation in the copy's order, and how many of its messages went
    /// before the first of `ids`: both differ from 0, 1, 2 … and 0 only after a restart.
    ranks: Vec<(i64, u32)>,
    /// The newest row of `message` when it was taken.
    pub(crate) max_rowid: i64,
}

impl core::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Snapshot(conversations {})", self.plan.len())
    }
}

impl Snapshot {
    /// One read transaction: the conversations with a contact, by last activity (newest first): the
    /// last message that the user sees, else when the contact was added. Each with its message ids newest first. It
    /// reads every message id, so the driver runs it off the engine thread.
    pub fn take(tx: &Transaction<'_>) -> R<Self> {
        type ConvRow = (Vec<u8>, i64, Option<Vec<u8>>, Option<i64>);
        let convs: Vec<ConvRow> = {
            let mut st = tx.prepare(&format!(
                "SELECT c.conv_id, c.kind, c.peer_account_id, c.disappearing_s FROM conversation c \
                 JOIN contact k ON k.account_id = c.peer_account_id AND k.claimed_account_id IS NULL \
                 ORDER BY coalesce((SELECT max(m.received_ms) FROM message m WHERE m.conv_id = c.conv_id AND {}), k.added_ms) DESC, c.conv_id",
                hp_identity::backup::SHOWN_ROW
            ))?;
            let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            it.collect::<Result<_, _>>()?
        };
        let max_rowid = tx.query_row("SELECT ifnull(max(rowid), 0) FROM message", [], |r| r.get(0))?;
        let mut plan = Vec::new();
        let mut rows = Vec::new();
        let mut ids = Vec::new();
        let mut ranks = Vec::new();
        let mut st = tx.prepare_cached("SELECT message_id FROM message WHERE conv_id = ?1 ORDER BY received_ms DESC, sent_ms DESC, message_id")?;
        for (c, kind, peer, dis) in convs {
            let (Some(conv_id), Some(peer)) = (arr::<16>(&c), peer.as_deref().and_then(arr::<32>)) else { continue };
            if kind != 1 {
                continue; // groups come with M5b
            }
            let list: Vec<[u8; 8]> = {
                let it = st.query_map([&c[..]], |r| r.get::<_, Vec<u8>>(0))?;
                it.filter_map(|x| x.ok().and_then(|v| arr::<8>(&v))).collect()
            };
            plan.push(ConvPlan { conv_id, messages: list.len() as u32 });
            rows.push(HistoryItem::Conversation { conv_id, kind: 1, peer, disappearing_s: dis.unwrap_or(0).max(0) as u32 });
            ids.push(list);
            ranks.push((ranks.len() as i64, 0));
        }
        Ok(Self { plan, rows, ids, ranks, max_rowid })
    }

    /// After a restart of E: what `device` hasn't got yet of the copy listed in `history_out_conv`,
    /// and how much it has of each conversation. A conversation whose contact is gone since is left
    /// out, as at the start.
    pub(crate) fn left(tx: &Transaction<'_>, device: &[u8; 16], max_rowid: i64) -> R<(Self, Vec<ConvLeft>)> {
        type Row = (i64, Vec<u8>, Option<u32>, Option<i64>, Option<i64>, Option<Vec<u8>>, Vec<u8>, Option<i64>);
        let convs: Vec<Row> = tx
            .prepare(
                "SELECT h.rank, h.conv_id, h.sent, h.last_received_ms, h.last_sent_ms, h.last_id, c.peer_account_id, c.disappearing_s \
                 FROM history_out_conv h JOIN conversation c ON c.conv_id = h.conv_id JOIN contact k ON k.account_id = c.peer_account_id \
                 WHERE h.device_id = ?1 ORDER BY h.rank",
            )?
            .query_map([&device[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)))?
            .collect::<Result<_, _>>()?;
        let mut s = Self { plan: Vec::new(), rows: Vec::new(), ids: Vec::new(), ranks: Vec::new(), max_rowid };
        let mut left = Vec::new();
        // the order of `take`, behind the last one that is with N (none: from the start)
        let mut st = tx.prepare(
            "SELECT message_id FROM message WHERE conv_id = ?1 AND rowid <= ?2 \
             AND (?3 IS NULL OR received_ms < ?3 OR (received_ms = ?3 AND (sent_ms < ?4 OR (sent_ms = ?4 AND message_id > ?5)))) \
             ORDER BY received_ms DESC, sent_ms DESC, message_id",
        )?;
        for (rank, c, sent, received, at, id, peer, dis) in convs {
            let (Some(conv_id), Some(peer)) = (arr::<16>(&c), arr::<32>(&peer)) else { continue };
            // without a place, from the start: only its row, and messages that are gone, are with N
            let before = if received.is_some() { sent.unwrap_or(0) } else { 0 };
            let list: Vec<[u8; 8]> = st.query_map(params![&c, max_rowid, received, at, id], |r| r.get::<_, Vec<u8>>(0))?.filter_map(|x| x.ok().and_then(|v| arr::<8>(&v))).collect();
            let plan = ConvPlan { conv_id, messages: list.len() as u32 };
            s.plan.push(plan);
            s.rows.push(HistoryItem::Conversation { conv_id, kind: 1, peer, disappearing_s: dis.unwrap_or(0).max(0) as u32 });
            s.ids.push(list);
            s.ranks.push((rank, before));
            left.push(ConvLeft { plan, sent: sent.map(|_| before) });
        }
        Ok((s, left))
    }

    /// The place of conversation `conv` in the copy's order.
    pub(crate) fn rank(&self, conv: usize) -> Option<i64> {
        self.ranks.get(conv).map(|r| r.0)
    }

    /// Message `index` of conversation `conv`: its id, and how many of the conversation's go before it.
    pub(crate) fn message(&self, conv: usize, index: u32) -> Option<([u8; 8], u32)> {
        let id = self.ids.get(conv)?.get(index as usize)?;
        Some((*id, self.ranks.get(conv)?.1 + index))
    }

    /// Loads `unit` from the store into `sender` (its turn has come). `now_ms`: the time of
    /// this load, for expiry.
    pub fn load(&self, tx: &Transaction<'_>, unit: Unit, sender: &mut HistorySender, now_ms: u64) -> R<()> {
        match unit {
            Unit::Row { conv } => {
                if let Some(row) = self.rows.get(conv) {
                    sender.push_row(row).map_err(|_| StoreError::Corrupt("history row"))?;
                }
            }
            Unit::Message { conv, index } => {
                let (Some(p), Some(id)) = (self.plan.get(conv), self.ids.get(conv).and_then(|l| l.get(index as usize))) else { return Ok(()) };
                if let Some((head, reactions, edges)) = load_message(tx, &p.conv_id, id, now_ms)? {
                    sender.push_message(&head, &reactions, &edges, now_ms).map_err(|_| StoreError::Corrupt("history message"))?;
                }
            }
        }
        Ok(())
    }
}

type Loaded = (MessageHead, Vec<HistoryItem>, Vec<HistoryItem>);

/// Messages read ahead by one query, in [`Snapshot::load_wanted`]: the next ones of the fixed list
/// of the same conversation (the order sends a conversation's messages in runs).
const READ_AHEAD: usize = 64;

/// The messages read and not yet given to the sender, for **one pump** (one engine step, one
/// `now`): the pump makes it, gives it to each of its [`Snapshot::load_wanted`] calls and drops it.
/// One call stops at a full 60 KiB message, long before it has used the run it read, so a map of
/// its own would read most rows again in the next call. Nothing is kept between pumps: expiry and
/// deletions are judged at the pump that sends the message. It holds one run at most
/// (`READ_AHEAD` messages): a new read drops what is left of the last. The key names the conversation (its
/// place in the plan) too, since two conversations can hold the same message id.
#[derive(Default)]
pub struct ReadAhead {
    rows: HashMap<(usize, [u8; 8]), Option<Loaded>>,
    /// Ids read from the store (tests).
    #[cfg(test)]
    read: usize,
}

impl core::fmt::Debug for ReadAhead {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "ReadAhead({})", self.rows.len())
    }
}

impl Snapshot {
    /// Loads every unit `sender` wants now, in one transaction (the history copy's pump). A message
    /// unit that is not in `ahead` reads it and the next `READ_AHEAD - 1` of its conversation's
    /// list with one query each for the rows, their reactions and their edges, instead of three
    /// queries a message. Every call with the same `ahead` has the same `now_ms`.
    pub fn load_wanted(&self, tx: &Transaction<'_>, sender: &mut HistorySender, ahead: &mut ReadAhead, now_ms: u64) -> R<()> {
        while sender.wants_units() {
            let Some(u) = sender.next_unit() else { break };
            let Unit::Message { conv, index } = u else {
                self.load(tx, u, sender, now_ms)?;
                continue;
            };
            let (Some(p), Some(list)) = (self.plan.get(conv), self.ids.get(conv)) else { continue };
            let i = index as usize;
            let Some(id) = list.get(i) else { continue };
            if !ahead.rows.contains_key(&(conv, *id)) {
                let run = list.get(i..(i + READ_AHEAD).min(list.len())).unwrap_or(&[]);
                // what is left is another conversation's (its tail took fewer than were read), so
                // no more than one run is ever held
                ahead.rows.clear();
                #[cfg(test)]
                {
                    ahead.read += run.len();
                }
                for (k, v) in load_batch(tx, &p.conv_id, run, now_ms)? {
                    ahead.rows.insert((conv, k), v);
                }
            }
            if let Some(Some((head, reactions, edges))) = ahead.rows.remove(&(conv, *id)) {
                sender.push_message(&head, &reactions, &edges, now_ms).map_err(|_| StoreError::Corrupt("history message"))?;
            }
        }
        Ok(())
    }
}

/// `n` placeholders after `?1`: `?2, ?3, …`.
fn marks(n: usize) -> String {
    (2..n + 2).map(|i| format!("?{i}")).collect::<Vec<_>>().join(", ")
}

/// [`load_message`] for a run of ids of one conversation, by three queries. An id that is gone,
/// expired, or whose body does not decode maps to `None`, as `load_message` gives.
fn load_batch(tx: &Transaction<'_>, conv: &[u8; 16], ids: &[[u8; 8]], now_ms: u64) -> R<Vec<([u8; 8], Option<Loaded>)>> {
    if ids.is_empty() {
        return Ok(Vec::new());
    }
    // a fixed number of placeholders, so the cached statement is prepared once: the run padded
    // with its last id
    let mut keys: Vec<Vec<u8>> = vec![conv.to_vec()];
    keys.extend((0..READ_AHEAD).map(|k| ids.get(k).or(ids.last()).map(|x| x.to_vec()).unwrap_or_default()));
    let m = marks(READ_AHEAD);
    type Row = (Vec<u8>, MessageRow);
    let rows: Vec<Row> = {
        let sql = format!(
            "SELECT message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, expires_ms, edited, deleted, read_ms, delivery, graph_pos FROM message WHERE conv_id = ?1 AND message_id IN ({m})"
        );
        let mut st = tx.prepare_cached(&sql)?;
        let it = st.query_map(params_from_iter(keys.iter()), |r| {
            Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?, r.get(12)?, r.get(13)?)))
        })?;
        it.collect::<Result<_, _>>()?
    };
    let mut reactions: BTreeMap<[u8; 8], Vec<HistoryItem>> = BTreeMap::new();
    {
        let sql = format!("SELECT target, account, op, graph_pos, emoji FROM reaction WHERE conv_id = ?1 AND target IN ({m}) ORDER BY target, account, emoji");
        // not `prepare_cached`, here and for the edges below: measured in the history copy, the
        // cached form took twice as long a call (1.2 against 0.6 ms, 1.1 against 0.4 ms), with and
        // without reactions in the store; the query of the messages above is faster cached
        // (2026-12-22; `view::apply_held` met the same)
        let mut st = tx.prepare(&sql)?;
        let it = st.query_map(params_from_iter(keys.iter()), |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, String>(4)?)))?;
        for x in it {
            let (t, acc, op, gpos, emoji) = x?;
            let (Some(target), Some(account)) = (arr::<8>(&t), arr::<32>(&acc)) else { continue };
            if emoji.is_empty() {
                continue;
            }
            reactions.entry(target).or_default().push(HistoryItem::Reaction { conv_id: *conv, target, account, add: op == 1, graph_pos: gpos.max(0) as u64, emoji: UserText(emoji.into_bytes()) });
        }
    }
    let mut edges: BTreeMap<[u8; 8], Vec<HistoryItem>> = BTreeMap::new();
    {
        let sql = format!("SELECT message_id, parent_id FROM message_parent WHERE conv_id = ?1 AND message_id IN ({m}) ORDER BY message_id, parent_id");
        let mut st = tx.prepare(&sql)?;
        let it = st.query_map(params_from_iter(keys.iter()), |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
        for x in it {
            let (mid, pid) = x?;
            let (Some(message_id), Some(parent_id)) = (arr::<8>(&mid), arr::<8>(&pid)) else { continue };
            edges.entry(message_id).or_default().push(HistoryItem::ParentEdge { conv_id: *conv, message_id, parent_id });
        }
    }
    let mut by_id: HashMap<[u8; 8], Loaded> = HashMap::new();
    for (mid, row) in rows {
        let Some(id) = arr::<8>(&mid) else { continue };
        let Some(head) = head_of(tx, conv, &id, row, now_ms)? else { continue };
        let r = if head.deleted { Vec::new() } else { reactions.remove(&id).unwrap_or_default() };
        let e = edges.remove(&id).unwrap_or_default();
        by_id.insert(id, (head, r, e));
    }
    Ok(ids.iter().map(|id| (*id, by_id.remove(id))).collect())
}

type MessageRow = (Vec<u8>, Vec<u8>, i64, i64, i64, Vec<u8>, i64, Option<i64>, i64, i64, Option<i64>, i64, i64);

/// When the message that edit `body` edits expires, if `body` is an edit and that message is here
/// and expires: 0 if the expiry pass has already replaced it.
fn target_expiry(tx: &Transaction<'_>, conv: &[u8; 16], content_type: i64, body: &[u8]) -> R<Option<i64>> {
    if content_type != i64::from(ctype::EDIT) {
        return Ok(None);
    }
    let Ok(o) = ContentObject::decode(body) else { return Ok(None) };
    let Ok(Content::Edit { target, .. }) = Content::parse(&o) else { return Ok(None) };
    let t: Option<(i64, Option<i64>)> = tx
        .prepare_cached("SELECT deleted, expires_ms FROM message WHERE conv_id = ?1 AND message_id = ?2")?
        .query_row(params![&conv[..], &target[..]], |r| Ok((r.get(0)?, r.get(1)?)))
        .optional()?;
    Ok(t.and_then(|(deleted, expires)| if deleted == 2 { Some(0) } else { expires }))
}

/// The earlier of two expiries, where `None` never expires.
fn earlier(a: Option<i64>, b: Option<i64>) -> Option<i64> {
    a.into_iter().chain(b).min()
}

/// A stored row as the history copy sends its head, or `None` when it is not sent (expired by the
/// expiry pass or by `now_ms`, an edit whose message has, or a body that does not decode).
fn head_of(tx: &Transaction<'_>, conv: &[u8; 16], id: &[u8; 8], row: MessageRow, now_ms: u64) -> R<Option<MessageHead>> {
    let (sa, sd, sent, recv, ct, body, state, expires, edited, deleted, read, delivery, gpos) = row;
    let expires = earlier(expires, target_expiry(tx, conv, ct, &body)?);
    if deleted == 2 || expires.is_some_and(|t| t as u64 <= now_ms) {
        return Ok(None);
    }
    if ContentObject::decode(&body).is_err() {
        return Ok(None);
    }
    let (Some(sender_account), Some(sender_device)) = (arr::<32>(&sa), arr::<16>(&sd)) else { return Err(StoreError::Corrupt("message sender")) };
    Ok(Some(MessageHead {
        conv_id: *conv,
        message_id: *id,
        sender_account,
        sender_device,
        sent_ms: sent.max(0) as u64,
        received_ms: recv.max(0) as u64,
        content_type: u8::try_from(ct).unwrap_or(0),
        state: u8::try_from(state).unwrap_or(0),
        delivery: u8::try_from(delivery).unwrap_or(0).min(3),
        edited: edited != 0,
        deleted: deleted == 1,
        read_ms: read.filter(|t| *t > 0).map(|t| t as u64),
        expires_ms: expires.filter(|t| *t > 0).map(|t| t as u64),
        graph_pos: gpos.max(0) as u64,
        body_len: body.len() as u32,
        body: UserText(body),
    }))
}

/// One message as the history copy sends it, or `None` when it is not sent (gone, expired, or a
/// body that does not decode).
fn load_message(tx: &Transaction<'_>, conv: &[u8; 16], id: &[u8; 8], now_ms: u64) -> R<Option<Loaded>> {
    let row: Option<MessageRow> = tx
        .prepare_cached(
            "SELECT sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, expires_ms, edited, deleted, read_ms, delivery, graph_pos \
             FROM message WHERE conv_id = ?1 AND message_id = ?2",
        )?
        .query_row(params![&conv[..], &id[..]], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?, r.get(12)?))
        })
        .optional()?;
    let Some(row) = row else { return Ok(None) };
    let Some(head) = head_of(tx, conv, id, row, now_ms)? else { return Ok(None) };
    // a deleted message has no reactions (apply_delete removed them); its edges stay
    let reactions = if head.deleted { Vec::new() } else { load_reactions(tx, conv, id)? };
    let edges: Vec<HistoryItem> = {
        let mut st = tx.prepare_cached("SELECT parent_id FROM message_parent WHERE conv_id = ?1 AND message_id = ?2 ORDER BY parent_id")?;
        let it = st.query_map(params![&conv[..], &id[..]], |r| r.get::<_, Vec<u8>>(0))?;
        it.filter_map(|x| x.ok().and_then(|v| arr::<8>(&v))).map(|parent_id| HistoryItem::ParentEdge { conv_id: *conv, message_id: *id, parent_id }).collect()
    };
    Ok(Some((head, reactions, edges)))
}

fn load_reactions(tx: &Transaction<'_>, conv: &[u8; 16], target: &[u8; 8]) -> R<Vec<HistoryItem>> {
    let mut st = tx.prepare_cached("SELECT account, op, graph_pos, emoji FROM reaction WHERE conv_id = ?1 AND target = ?2 ORDER BY account, emoji")?;
    let it = st.query_map(params![&conv[..], &target[..]], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?, r.get::<_, String>(3)?)))?;
    let mut v = Vec::new();
    for x in it {
        let (acc, op, gpos, emoji) = x?;
        let Some(account) = arr::<32>(&acc) else { continue };
        if emoji.is_empty() {
            continue;
        }
        v.push(HistoryItem::Reaction { conv_id: *conv, target: *target, account, add: op == 1, graph_pos: gpos.max(0) as u64, emoji: UserText(emoji.into_bytes()) });
    }
    Ok(v)
}

/// At a resume: what the store holds now for a kept message (`HistorySender::on_resume`).
pub fn fresh(tx: &Transaction<'_>, conv: &[u8; 16], id: &[u8; 8], now_ms: u64) -> R<Fresh> {
    let row: Option<(Vec<u8>, i64, Option<i64>, i64)> = tx
        .prepare_cached("SELECT body, deleted, expires_ms, content_type FROM message WHERE conv_id = ?1 AND message_id = ?2")?
        .query_row(params![&conv[..], &id[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .optional()?;
    let row = match row {
        Some((body, deleted, expires, ct)) => {
            let t = target_expiry(tx, conv, ct, &body)?;
            Some((body, deleted, earlier(expires, t)))
        }
        None => None,
    };
    Ok(match row {
        None => Fresh::Expired,
        Some((_, 2, _)) => Fresh::Expired,
        Some((_, _, Some(t))) if t as u64 <= now_ms => Fresh::Expired,
        Some((body, 1, _)) => Fresh::Deleted(body),
        Some(_) => Fresh::Keep,
    })
}

// ---------------------------------------------------------------------------------- N: import

/// A message the import wrote, for the session layer's graph in memory.
pub struct NewNode {
    pub peer: [u8; 32],
    pub id: [u8; 8],
    pub node: Node,
}

impl core::fmt::Debug for NewNode {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "NewNode(len {})", self.node.content.len())
    }
}

/// What one import did.
#[derive(Debug, Default)]
pub struct Imported {
    pub nodes: Vec<NewNode>,
    pub effects: Vec<Effect>,
    /// Conversations written (new ones only).
    pub conversations: u32,
}

/// What N's last commit needs: receipts concern the own account's messages, and received read
/// receipts count only with the own read receipts on (reciprocal; HLD §6.5).
#[derive(Debug, Clone, Copy)]
pub struct Finish {
    pub own_account: [u8; 32],
    pub read_receipts: bool,
}

/// A copied edit or delete to hold: conversation, id, target, body, when E received it.
type Held = ([u8; 16], [u8; 8], [u8; 8], Vec<u8>, u64);

/// N's import state for one copy.
#[derive(Default)]
pub struct Importer {
    /// Conversations left out for good: their contact was gone or blocked.
    skipped: HashSet<[u8; 16]>,
    /// The conversations checked in this commit (a contact can be blocked or removed between two).
    peers: HashMap<[u8; 16], [u8; 32]>,
}

impl core::fmt::Debug for Importer {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Importer(skipped {})", self.skipped.len())
    }
}

fn allowed(tx: &Transaction<'_>, peer: &[u8; 32]) -> R<bool> {
    let contact: i64 = tx.prepare_cached("SELECT count(*) FROM contact WHERE account_id = ?1")?.query_row([&peer[..]], |r| r.get(0))?;
    let blocked: i64 = tx.prepare_cached("SELECT count(*) FROM blocklist WHERE account_id = ?1")?.query_row([&peer[..]], |r| r.get(0))?;
    Ok(contact > 0 && blocked == 0)
}

impl Importer {
    pub fn new() -> Self {
        Self::default()
    }

    /// The conversation's peer if its messages are written: N has the conversation, has the
    /// contact and has not blocked it. Checked once per commit.
    fn peer(&mut self, tx: &Transaction<'_>, conv: &[u8; 16]) -> R<Option<[u8; 32]>> {
        if self.skipped.contains(conv) {
            return Ok(None);
        }
        if let Some(p) = self.peers.get(conv) {
            return Ok(Some(*p));
        }
        let p: Option<Option<Vec<u8>>> = tx.prepare_cached("SELECT peer_account_id FROM conversation WHERE conv_id = ?1")?.query_row([&conv[..]], |r| r.get(0)).optional()?;
        // no conversation (deleted on N, a1b): nothing of it is written
        let Some(p) = p.flatten().as_deref().and_then(arr::<32>) else { return Ok(None) };
        if !allowed(tx, &p)? {
            self.skipped.insert(*conv);
            return Ok(None);
        }
        self.peers.insert(*conv, p);
        Ok(Some(p))
    }

    /// Writes one commit's items in `tx` (see the module docs); `last` for N's last commit, which
    /// also runs the last pass. Repeating it changes nothing.
    pub fn import(&mut self, tx: &Transaction<'_>, items: &[HistoryItem], last: Option<&Finish>) -> R<Imported> {
        self.peers.clear();
        let mut out = Imported::default();
        for item in items {
            match item {
                HistoryItem::Conversation { conv_id, kind: _, peer, disappearing_s } => {
                    if self.skipped.contains(conv_id) {
                        continue;
                    }
                    // not brought back: a contact N does not have (removed) or has blocked
                    if !allowed(tx, peer)? {
                        self.skipped.insert(*conv_id);
                        continue;
                    }
                    let dis = (*disappearing_s > 0).then_some(i64::from(*disappearing_s));
                    let n = tx
                        .prepare_cached("INSERT OR IGNORE INTO conversation (conv_id, kind, peer_account_id, disappearing_s) VALUES (?1, 1, ?2, ?3)")?
                        .execute(params![&conv_id[..], &peer[..], dis])?;
                    out.conversations += n as u32;
                }
                HistoryItem::Message(h) => {
                    let Some(peer) = self.peer(tx, &h.conv_id)? else { continue };
                    let Ok(obj) = ContentObject::decode(&h.body.0) else { return Err(StoreError::Corrupt("history message body")) };
                    let (edits, replies): (Option<[u8; 8]>, Option<[u8; 8]>) = match matches!(obj.ctype, ctype::EDIT | ctype::REPLY).then(|| Content::parse(&obj)) {
                        Some(Ok(Content::Edit { target, .. })) => (Some(target), None),
                        Some(Ok(Content::Reply { target, .. })) => (None, Some(target)),
                        _ => (None, None),
                    };
                    let n = tx
                        .prepare_cached(
                            "INSERT OR IGNORE INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, expires_ms, edited, deleted, read_ms, delivery, graph_pos, edit_of, copied, reply_to) \
                             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?15 + 1, ?17)",
                        )?
                        .execute(params![
                            &h.conv_id[..],
                            &h.message_id[..],
                            &h.sender_account[..],
                            &h.sender_device[..],
                            h.sent_ms as i64,
                            h.received_ms as i64,
                            i64::from(h.content_type),
                            &h.body.0,
                            i64::from(h.state),
                            h.expires_ms.map(|t| t as i64),
                            i64::from(h.edited),
                            i64::from(h.deleted),
                            h.read_ms.map(|t| t as i64),
                            i64::from(h.delivery),
                            h.graph_pos as i64,
                            edits.as_ref().map(|t| &t[..]),
                            replies.as_ref().map(|t| &t[..]),
                        ])?;
                    if n == 0 {
                        continue; // N has it already: its own state wins
                    }
                    // deleted or expired on N meanwhile: at once, as the copy may never end
                    if let Some(t) = edits
                        && live(tx, &h.conv_id, &t)? == Some(false)
                    {
                        view::settle_edits(tx, &h.conv_id, &t, &mut out.effects)?;
                    }
                    out.nodes.push(NewNode {
                        peer,
                        id: h.message_id,
                        node: Node { sent_ms: obj.sent_ms, parents: obj.parents.clone(), sender_account: h.sender_account, sender_device: h.sender_device, content: h.body.0.clone() },
                    });
                    out.effects.extend(view::apply_held(tx, &h.conv_id, &h.message_id)?);
                }
                HistoryItem::Reaction { conv_id, target, account, add, graph_pos: _, emoji } => {
                    if self.peer(tx, conv_id)?.is_none() {
                        continue;
                    }
                    let Ok(emoji) = core::str::from_utf8(&emoji.0) else { continue };
                    // only on a message N holds and that is not deleted; below N's own (a4)
                    if live(tx, conv_id, target)? == Some(true) {
                        insert_reaction(tx, conv_id, target, account, *add, emoji)?;
                    }
                }
                HistoryItem::ParentEdge { conv_id, message_id, parent_id } => {
                    if self.peer(tx, conv_id)?.is_none() {
                        continue;
                    }
                    if live(tx, conv_id, message_id)?.is_some() {
                        tx.prepare_cached("INSERT OR IGNORE INTO message_parent (conv_id, message_id, parent_id) VALUES (?1, ?2, ?3)")?
                            .execute(params![&conv_id[..], &message_id[..], &parent_id[..]])?;
                    }
                }
                HistoryItem::MessageMore { .. } => return Err(StoreError::Corrupt("pieces are joined before the import")),
            }
        }
        if let Some(f) = last {
            out.effects.extend(self.finish(tx, f)?);
        }
        Ok(out)
    }

    /// The last commit's pass (see the module docs).
    fn finish(&mut self, tx: &Transaction<'_>, f: &Finish) -> R<Vec<Effect>> {
        let mut fx = Vec::new();
        // E's graph order, newest first: a reaction newer in E's graph wins over an older one
        let ops: Vec<(Vec<u8>, Vec<u8>)> = {
            let mut st = tx.prepare("SELECT conv_id, message_id FROM message WHERE content_type IN (?1, ?2, ?3) AND copied > 0 AND deleted = 0 ORDER BY copied DESC, rowid")?;
            let it = st.query_map(params![i64::from(ctype::EDIT), i64::from(ctype::DELETE), i64::from(ctype::REACTION)], |r| Ok((r.get(0)?, r.get(1)?)))?;
            it.collect::<Result<_, _>>()?
        };
        // the copied edits and deletes to hold, newest first; per conversation at most what fits
        let mut held: Vec<Held> = Vec::new();
        let mut room: HashMap<[u8; 16], u32> = HashMap::new();
        for (conv, id) in ops {
            let (Some(conv), Some(id)) = (arr::<16>(&conv), arr::<8>(&id)) else { continue };
            // blocked or removed on N since
            if self.peer(tx, &conv)?.is_none() {
                continue;
            }
            let row: Option<(Vec<u8>, Vec<u8>, i64)> = tx
                .prepare_cached("SELECT sender_account_id, body, received_ms FROM message WHERE conv_id = ?1 AND message_id = ?2")?
                .query_row(params![&conv[..], &id[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()?;
            let Some((sender, body, received)) = row else { continue };
            let Some(sender) = arr::<32>(&sender) else { continue };
            let Ok(obj) = ContentObject::decode(&body) else { continue };
            match Content::parse(&obj) {
                Ok(Content::Edit { target, .. } | Content::Delete { target }) => {
                    // E has applied or refused it: its target came with the copy. N may have
                    // applied a later one, which it got live
                    if copied(tx, &conv, &target)? {
                        view::settle_edits(tx, &conv, &target, &mut fx)?;
                        continue;
                    }
                    let left = match room.entry(conv) {
                        Entry::Occupied(e) => e.into_mut(),
                        Entry::Vacant(v) => {
                            let n: u32 = tx.query_row("SELECT count(*) FROM pending_edit WHERE conv_id = ?1", [&conv[..]], |r| r.get(0))?;
                            v.insert(PENDING_EDITS_MAX.saturating_sub(n))
                        }
                    };
                    if *left > 0 {
                        *left -= 1;
                        held.push((conv, id, target, body, received.max(0) as u64));
                    }
                }
                Ok(Content::Reaction { target, add, emoji }) => {
                    if copied(tx, &conv, &target)? {
                        continue;
                    }
                    // on a target N got live, or none yet (as a live reaction is kept); not on a
                    // deleted one
                    let l = live(tx, &conv, &target)?;
                    if l != Some(false) && insert_reaction(tx, &conv, &target, &sender, add, &emoji)? {
                        // the target, or an edit N already shows in its place
                        let shown = if l.is_some() { vec![target] } else { view::shown_for(tx, &conv, &target)? };
                        fx.extend(shown.into_iter().map(|id| Effect::Changed { conv, id }));
                    }
                }
                _ => {}
            }
        }
        // held as E held them, oldest first: of two that came in the same millisecond, the one held
        // last applies last (`apply_held`)
        let mut targets: BTreeSet<([u8; 16], [u8; 8])> = BTreeSet::new();
        for (conv, id, target, body, received) in held.iter().rev() {
            view::hold_body(tx, conv, id, target, body, *received)?;
            targets.insert((*conv, *target));
        }
        for (conv, target) in targets {
            // applied if the target reached N live; else shown in its place, as E shows it
            fx.extend(if live(tx, &conv, &target)?.is_some() { view::apply_held(tx, &conv, &target)? } else { view::show_held(tx, &conv, &target)? });
        }
        // §4.1: the timer the chat had at the link stands in for a timer's message that is not here;
        // where the copy brought one, that one decides, and what was written before it has none
        let timers: Vec<(Vec<u8>, Vec<u8>)> = {
            let mut st = tx.prepare("SELECT c.conv_id, m.message_id FROM conversation c JOIN message m ON m.conv_id = c.conv_id AND m.content_type = 8 WHERE c.timer_base_s IS NOT NULL")?;
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
        };
        for (conv, id) in timers {
            if let (Some(c), Some(id)) = (arr::<16>(&conv), arr::<8>(&id))
                && copied(tx, &c, &id)?
            {
                tx.execute("UPDATE conversation SET timer_base_s = NULL WHERE conv_id = ?1", [&conv])?;
            }
        }
        // what own devices read, and the contact's receipts, kept for messages that the copy brought
        // (§4.1): the ones kept outside any row, so not among those below
        let kept: Vec<(Vec<u8>, Vec<u8>)> = {
            let mut st = tx.prepare("SELECT DISTINCT p.conv_id, p.target FROM pending_receipt p JOIN message m ON m.conv_id = p.conv_id AND m.message_id = p.target")?;
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
        };
        for (conv, id) in kept {
            if let (Some(conv), Some(id)) = (arr::<16>(&conv), arr::<8>(&id)) {
                fx.extend(view::apply_kept_receipts(tx, &conv, &f.own_account, &id, f.read_receipts, u64::MAX)?);
            }
        }
        // receipts N got live (not copied), which may have come before their message (a5)
        // conversation, id, sender, body
        type Receipt = (Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>);
        let receipts: Vec<Receipt> = {
            let mut st = tx.prepare_cached("SELECT conv_id, message_id, sender_account_id, body FROM message WHERE content_type IN (?1, ?2)")?;
            let it = st.query_map(params![i64::from(ctype::DELIVERED), i64::from(ctype::READ)], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            it.collect::<Result<_, _>>()?
        };
        for (conv, id, sender, body) in receipts {
            let (Some(conv), Some(id)) = (arr::<16>(&conv), arr::<8>(&id)) else { continue };
            if copied(tx, &conv, &id)? || sender == f.own_account[..] {
                continue;
            }
            let Ok(obj) = ContentObject::decode(&body) else { continue };
            match Content::parse(&obj) {
                Ok(Content::Delivered(ids)) => fx.extend(view::apply_receipts(tx, &conv, &f.own_account, &ids, false)?),
                Ok(Content::Read(ids)) if f.read_receipts => fx.extend(view::apply_receipts(tx, &conv, &f.own_account, &ids, true)?),
                _ => {}
            }
        }
        Ok(fx)
    }
}

/// Whether the copy wrote the message.
fn copied(tx: &Transaction<'_>, conv: &[u8; 16], id: &[u8; 8]) -> R<bool> {
    let c: Option<i64> = tx.prepare_cached("SELECT copied FROM message WHERE conv_id = ?1 AND message_id = ?2")?.query_row(params![&conv[..], &id[..]], |r| r.get(0)).optional()?;
    Ok(c.is_some_and(|c| c > 0))
}

/// Whether N holds the message and it is not deleted: `None` when N does not hold it.
fn live(tx: &Transaction<'_>, conv: &[u8; 16], id: &[u8; 8]) -> R<Option<bool>> {
    let d: Option<i64> = tx.prepare_cached("SELECT deleted FROM message WHERE conv_id = ?1 AND message_id = ?2")?.query_row(params![&conv[..], &id[..]], |r| r.get(0)).optional()?;
    Ok(d.map(|d| d == 0))
}

/// A copied reaction: below every position of N's own graph, so a live one wins (a4). Returns
/// whether it was written.
fn insert_reaction(tx: &Transaction<'_>, conv: &[u8; 16], target: &[u8; 8], account: &[u8; 32], add: bool, emoji: &str) -> R<bool> {
    let n = tx
        .prepare_cached("INSERT OR IGNORE INTO reaction (conv_id, target, account, emoji, op, graph_pos) VALUES (?1, ?2, ?3, ?4, ?5, -1)")?
        .execute(params![&conv[..], &target[..], &account[..], emoji, if add { 1 } else { 2 }])?;
    Ok(n > 0)
}

#[cfg(test)]
mod tests;
