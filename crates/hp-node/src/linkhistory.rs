//! The store side of a device link's history copy (M5a §2.7): E's snapshot and loads, the check
//! of kept messages at a resume, and N's import. The order, the positions, the window and the
//! acknowledgements are `hp_identity::devhistory`'s.
//!
//! **E.** [`Snapshot::take`] reads, in one transaction at the commit point, the conversations by
//! last activity (newest first) and each conversation's message ids, newest first. A
//! `Unit::Message { index }` is a position in that fixed id list (never an `OFFSET` into a later
//! query, which new messages would shift). Each message is read when its turn comes:
//! - a message that is gone, or expired (by `expires_ms` at this load, or already replaced by the
//!   expiry pass, `deleted = 2`), is not sent, nor its reactions or edges;
//! - a deleted message (`deleted = 1`) is sent as the store's marker (a Delete content object that
//!   keeps the parents) with the deleted flag, and its edges; it has no reactions any more;
//! - every other message goes with its reactions and its parent edges.
//!
//! **N.** [`import`] writes one commit's items in the caller's transaction, so a commit is one
//! transaction, and repeating it changes nothing (E resends a commit that N stored but did not
//! report before a drop):
//! - rows are inserted, never overwritten: a message or conversation N already has (from a
//!   contact, since the commit point) wins; a reaction is written only if its `graph_pos` is newer;
//! - a conversation whose contact N does not have, or has blocked (removed or blocked during the
//!   copy), is not brought back, and neither are its messages;
//! - edits and deletes held in `pending_edit` for a copied message are applied to it (the
//!   stand-in's point 1);
//! - every message written is returned as a graph node, for the session layer's graph in memory
//!   (`Device::restore_message`), as `hp_session::store::load` would build it.

use std::collections::HashSet;

use hp_identity::devhistory::{ConvPlan, Fresh, HistorySender, Unit};
use hp_session::graph::Node;
use hp_store::sql::{params, OptionalExtension, Transaction};
use hp_store::StoreError;
use hp_wire::devrecord::{HistoryItem, MessageHead, UserText};
use hp_wire::session::ContentObject;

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
}

impl core::fmt::Debug for Snapshot {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Snapshot(conversations {})", self.plan.len())
    }
}

impl Snapshot {
    /// One read transaction: the conversations by last activity (newest first; a conversation
    /// with no message last, by id), each with its message ids newest first.
    pub fn take(tx: &Transaction<'_>) -> R<Self> {
        type ConvRow = (Vec<u8>, i64, Option<Vec<u8>>, Option<i64>);
        let convs: Vec<ConvRow> = {
            let mut st = tx.prepare(
                "SELECT c.conv_id, c.kind, c.peer_account_id, c.disappearing_s FROM conversation c \
                 ORDER BY (SELECT max(m.received_ms) FROM message m WHERE m.conv_id = c.conv_id) DESC NULLS LAST, c.conv_id",
            )?;
            let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
            it.collect::<Result<_, _>>()?
        };
        let mut plan = Vec::new();
        let mut rows = Vec::new();
        let mut ids = Vec::new();
        for (c, kind, peer, dis) in convs {
            let (Some(conv_id), Some(peer)) = (arr::<16>(&c), peer.as_deref().and_then(arr::<32>)) else { continue };
            if kind != 1 {
                continue; // groups come with M5b
            }
            let list: Vec<[u8; 8]> = {
                let mut st = tx.prepare("SELECT message_id FROM message WHERE conv_id = ?1 ORDER BY received_ms DESC, sent_ms DESC, message_id")?;
                let it = st.query_map([&c[..]], |r| r.get::<_, Vec<u8>>(0))?;
                it.filter_map(|x| x.ok().and_then(|v| arr::<8>(&v))).collect()
            };
            plan.push(ConvPlan { conv_id, messages: list.len() as u32 });
            rows.push(HistoryItem::Conversation { conv_id, kind: 1, peer, disappearing_s: dis.unwrap_or(0).max(0) as u32 });
            ids.push(list);
        }
        Ok(Self { plan, rows, ids })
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

/// One message as the history copy sends it, or `None` when it is not sent (gone or expired).
fn load_message(tx: &Transaction<'_>, conv: &[u8; 16], id: &[u8; 8], now_ms: u64) -> R<Option<Loaded>> {
    type Row = (Vec<u8>, Vec<u8>, i64, i64, i64, Vec<u8>, i64, Option<i64>, i64, i64, Option<i64>, i64, i64);
    let row: Option<Row> = tx
        .query_row(
            "SELECT sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, expires_ms, edited, deleted, read_ms, delivery, graph_pos \
             FROM message WHERE conv_id = ?1 AND message_id = ?2",
            params![&conv[..], &id[..]],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?, r.get(11)?, r.get(12)?)),
        )
        .optional()?;
    let Some((sa, sd, sent, recv, ct, body, state, expires, edited, deleted, read, delivery, gpos)) = row else { return Ok(None) };
    // the expiry pass has run (deleted = 2), or the time has passed: not sent
    if deleted == 2 || expires.is_some_and(|t| t as u64 <= now_ms) {
        return Ok(None);
    }
    let (Some(sender_account), Some(sender_device)) = (arr::<32>(&sa), arr::<16>(&sd)) else { return Err(StoreError::Corrupt("message sender")) };
    let head = MessageHead {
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
    };
    // a deleted message has no reactions (apply_delete removed them); its edges stay
    let reactions = if deleted == 1 { Vec::new() } else { load_reactions(tx, conv, id)? };
    let edges: Vec<HistoryItem> = {
        let mut st = tx.prepare("SELECT parent_id FROM message_parent WHERE conv_id = ?1 AND message_id = ?2 ORDER BY parent_id")?;
        let it = st.query_map(params![&conv[..], &id[..]], |r| r.get::<_, Vec<u8>>(0))?;
        it.filter_map(|x| x.ok().and_then(|v| arr::<8>(&v))).map(|parent_id| HistoryItem::ParentEdge { conv_id: *conv, message_id: *id, parent_id }).collect()
    };
    Ok(Some((head, reactions, edges)))
}

fn load_reactions(tx: &Transaction<'_>, conv: &[u8; 16], target: &[u8; 8]) -> R<Vec<HistoryItem>> {
    let mut st = tx.prepare("SELECT account, op, graph_pos, emoji FROM reaction WHERE conv_id = ?1 AND target = ?2 ORDER BY account, emoji")?;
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
    let row: Option<(Vec<u8>, i64, Option<i64>)> = tx
        .query_row("SELECT body, deleted, expires_ms FROM message WHERE conv_id = ?1 AND message_id = ?2", params![&conv[..], &id[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
        .optional()?;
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

/// N's import state across commits: the conversations left out (their contact is gone or
/// blocked), so their messages are left out too.
#[derive(Default, Debug)]
pub struct Importer {
    skipped: HashSet<[u8; 16]>,
    peers: std::collections::HashMap<[u8; 16], [u8; 32]>,
}

impl Importer {
    pub fn new() -> Self {
        Self::default()
    }

    fn peer(&mut self, tx: &Transaction<'_>, conv: &[u8; 16]) -> R<Option<[u8; 32]>> {
        if self.skipped.contains(conv) {
            return Ok(None);
        }
        if let Some(p) = self.peers.get(conv) {
            return Ok(Some(*p));
        }
        let p: Option<Option<Vec<u8>>> = tx.query_row("SELECT peer_account_id FROM conversation WHERE conv_id = ?1", [&conv[..]], |r| r.get(0)).optional()?;
        let p = p.flatten().as_deref().and_then(arr::<32>);
        if let Some(p) = p {
            self.peers.insert(*conv, p);
        }
        Ok(p)
    }

    /// Writes one commit's items in `tx` (see the module docs). Repeating it changes nothing.
    pub fn import(&mut self, tx: &Transaction<'_>, items: &[HistoryItem]) -> R<Imported> {
        let mut out = Imported::default();
        for item in items {
            match item {
                HistoryItem::Conversation { conv_id, kind: _, peer, disappearing_s } => {
                    // not brought back: a contact N does not have (removed) or has blocked
                    let contact: bool = tx.query_row("SELECT count(*) FROM contact WHERE account_id = ?1", [&peer[..]], |r| r.get::<_, i64>(0))? > 0;
                    let blocked: bool = tx.query_row("SELECT count(*) FROM blocklist WHERE account_id = ?1", [&peer[..]], |r| r.get::<_, i64>(0))? > 0;
                    if !contact || blocked {
                        self.skipped.insert(*conv_id);
                        continue;
                    }
                    let dis = (*disappearing_s > 0).then_some(i64::from(*disappearing_s));
                    let n = tx.execute("INSERT OR IGNORE INTO conversation (conv_id, kind, peer_account_id, disappearing_s) VALUES (?1, 1, ?2, ?3)", params![&conv_id[..], &peer[..], dis])?;
                    out.conversations += n as u32;
                    self.peers.insert(*conv_id, *peer);
                }
                HistoryItem::Message(h) => {
                    let Some(peer) = self.peer(tx, &h.conv_id)? else { continue };
                    let Ok(obj) = ContentObject::decode(&h.body.0) else { return Err(StoreError::Corrupt("history message body")) };
                    let deleted = i64::from(h.deleted);
                    let n = tx.execute(
                        "INSERT OR IGNORE INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, expires_ms, edited, deleted, read_ms, delivery, graph_pos) \
                         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15)",
                        params![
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
                            deleted,
                            h.read_ms.map(|t| t as i64),
                            i64::from(h.delivery),
                            h.graph_pos as i64,
                        ],
                    )?;
                    if n == 0 {
                        continue; // N has it already: its own state wins
                    }
                    out.nodes.push(NewNode {
                        peer,
                        id: h.message_id,
                        node: Node { sent_ms: obj.sent_ms, parents: obj.parents.clone(), sender_account: h.sender_account, sender_device: h.sender_device, content: h.body.0.clone() },
                    });
                    out.effects.extend(view::apply_held(tx, &h.conv_id, &h.message_id)?);
                }
                HistoryItem::Reaction { conv_id, target, account, add, graph_pos, emoji } => {
                    if self.peer(tx, conv_id)?.is_none() {
                        continue;
                    }
                    // only on a message N holds and that is not deleted, and only if newer
                    let live: Option<i64> = tx.query_row("SELECT deleted FROM message WHERE conv_id = ?1 AND message_id = ?2", params![&conv_id[..], &target[..]], |r| r.get(0)).optional()?;
                    if live != Some(0) {
                        continue;
                    }
                    let Ok(emoji) = core::str::from_utf8(&emoji.0) else { continue };
                    let cur: Option<i64> = tx
                        .query_row("SELECT graph_pos FROM reaction WHERE conv_id = ?1 AND target = ?2 AND account = ?3 AND emoji = ?4", params![&conv_id[..], &target[..], &account[..], emoji], |r| r.get(0))
                        .optional()?;
                    if cur.is_none_or(|p| p < *graph_pos as i64) {
                        tx.execute(
                            "INSERT OR REPLACE INTO reaction (conv_id, target, account, emoji, op, graph_pos) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                            params![&conv_id[..], &target[..], &account[..], emoji, if *add { 1 } else { 2 }, *graph_pos as i64],
                        )?;
                    }
                }
                HistoryItem::ParentEdge { conv_id, message_id, parent_id } => {
                    if self.peer(tx, conv_id)?.is_none() {
                        continue;
                    }
                    let has: bool = tx.query_row("SELECT count(*) FROM message WHERE conv_id = ?1 AND message_id = ?2", params![&conv_id[..], &message_id[..]], |r| r.get::<_, i64>(0))? > 0;
                    if has {
                        tx.execute("INSERT OR IGNORE INTO message_parent (conv_id, message_id, parent_id) VALUES (?1, ?2, ?3)", params![&conv_id[..], &message_id[..], &parent_id[..]])?;
                    }
                }
                HistoryItem::MessageMore { .. } => return Err(StoreError::Corrupt("pieces are joined before the import")),
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests;
