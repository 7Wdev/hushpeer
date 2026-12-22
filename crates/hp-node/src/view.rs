//! The message rules of HLD §6.5 (M3 spec §6): applied in graph order to the `message` rows inside
//! the engine's transaction, and the rendering of a row for the UI.

use hp_store::sql::{params, OptionalExtension, Transaction};
use hp_store::StoreError;
use hp_wire::consts::EDIT_WINDOW;
use hp_wire::session::{ctype, Content, ContentObject};

use crate::api::{Delivery, MessageId, MessageItem, Preview};

/// Content types shown as messages in a conversation; the others act on messages or the contact.
pub fn is_shown(ct: u8) -> bool {
    matches!(ct, ctype::TEXT | ctype::REPLY | ctype::TEXT_PREVIEW)
}

/// What changed, for the API events after the commit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Effect {
    /// A shown message arrived (`own = false`) or was stored (own).
    New { conv: [u8; 16], id: [u8; 8], own: bool },
    Changed { conv: [u8; 16], id: [u8; 8] },
    State { conv: [u8; 16], id: [u8; 8], state: Delivery },
    /// B8: a row shown in place of a message this device lacked is no longer shown.
    Removed { conv: [u8; 16], id: [u8; 8] },
    /// The row's stored content object was replaced (an edit applied, or the marker of a deleted,
    /// expired or replaced text): the graph in memory takes it too. No API event of its own.
    Body { conv: [u8; 16], id: [u8; 8] },
}

/// The marker body of a deleted or expired message: a Delete content object naming the message
/// itself, so that the row still decodes as a graph node (M1b §8) and the text is gone.
pub fn deleted_body(orig: &ContentObject, id: &[u8; 8]) -> Option<Vec<u8>> {
    ContentObject { ctype: ctype::DELETE, sent_ms: orig.sent_ms, parents: orig.parents.clone(), payload: id.to_vec() }.encode().ok()
}

/// Replaces the text of edit `id` (its content object `body`) by the marker: its row keeps the id
/// and the parents, as a deleted message's does, is shown nowhere, and is held no more.
/// `deleted`: 1 deleted or replaced, 2 expired with its message.
fn strip_edit(tx: &Transaction<'_>, conv: &[u8; 16], id: &[u8; 8], body: &[u8], deleted: i64, fx: &mut Vec<Effect>) -> Result<(), StoreError> {
    let Ok(o) = ContentObject::decode(body) else { return Ok(()) };
    let Some(marker) = deleted_body(&o, id) else { return Ok(()) };
    tx.prepare_cached("UPDATE message SET body = ?1, deleted = ?2, stand_in_for = NULL WHERE conv_id = ?3 AND message_id = ?4")?.execute(params![marker, deleted, &conv[..], &id[..]])?;
    tx.prepare_cached("DELETE FROM pending_edit WHERE conv_id = ?1 AND message_id = ?2")?.execute(params![&conv[..], &id[..]])?;
    fx.push(Effect::Body { conv: *conv, id: *id });
    Ok(())
}

/// An edit's id and its content object.
type EditRow = ([u8; 8], Vec<u8>);

/// The edits of `target`, whoever sent them, that still have their text.
fn edits_of(tx: &Transaction<'_>, conv: &[u8; 16], target: &[u8; 8]) -> Result<Vec<EditRow>, StoreError> {
    let mut st = tx.prepare_cached("SELECT message_id, body FROM message WHERE conv_id = ?1 AND edit_of = ?2 AND deleted = 0")?;
    let it = st.query_map(params![&conv[..], &target[..]], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
    let rows: Vec<(Vec<u8>, Vec<u8>)> = it.collect::<Result<_, _>>()?;
    Ok(rows.into_iter().filter_map(|(i, b)| Some((i.as_slice().try_into().ok()?, b))).collect())
}

/// No text of a message outlives it, and a replaced text is not kept (HLD §6.5): the edits of
/// `target` lose theirs, all but `keep`, the one in force. An own device or a contact's new one
/// that lacks the message may still need that one.
fn strip_edits(tx: &Transaction<'_>, conv: &[u8; 16], target: &[u8; 8], keep: Option<&[u8; 8]>, deleted: i64, fx: &mut Vec<Effect>) -> Result<(), StoreError> {
    for (id, body) in edits_of(tx, conv, target)? {
        if Some(&id) != keep {
            strip_edit(tx, conv, &id, &body, deleted, fx)?;
        }
    }
    Ok(())
}

/// The same after a history copy brought edits of `target`, which is here: all of them if it is
/// deleted or has expired; else, if there are several, those whose text is not the one it shows.
pub fn settle_edits(tx: &Transaction<'_>, conv: &[u8; 16], target: &[u8; 8], fx: &mut Vec<Effect>) -> Result<(), StoreError> {
    let Some(t) = row(tx, conv, target)? else { return Ok(()) };
    if t.deleted != 0 {
        return strip_edits(tx, conv, target, None, t.deleted, fx);
    }
    let edits = edits_of(tx, conv, target)?;
    if edits.len() < 2 {
        return Ok(());
    }
    let shows = match ContentObject::decode(&t.body).ok().as_ref().map(Content::parse) {
        Some(Ok(Content::Text(s) | Content::Reply { text: s, .. } | Content::TextPreview { text: s, .. })) => s,
        _ => return Ok(()),
    };
    for (id, body) in edits {
        let same = ContentObject::decode(&body).is_ok_and(|o| matches!(Content::parse(&o), Ok(Content::Edit { text, .. }) if text == shows));
        if !same {
            strip_edit(tx, conv, &id, &body, 1, fx)?;
        }
    }
    Ok(())
}

struct Row {
    sender: Vec<u8>,
    sent_ms: u64,
    body: Vec<u8>,
    deleted: i64,
}

fn row(tx: &Transaction<'_>, conv: &[u8; 16], id: &[u8; 8]) -> Result<Option<Row>, StoreError> {
    Ok(tx
        .query_row(
            "SELECT sender_account_id, sent_ms, body, deleted FROM message WHERE conv_id = ?1 AND message_id = ?2",
            params![&conv[..], &id[..]],
            |r| Ok(Row { sender: r.get(0)?, sent_ms: r.get::<_, i64>(1)? as u64, body: r.get(2)?, deleted: r.get(3)? }),
        )
        .optional()?)
}

/// Applies an edit to `target` if the rules allow (same sender account, within 24 h). Returns
/// whether it applied; `None` when the target is not held (the caller holds the edit).
fn apply_edit(tx: &Transaction<'_>, conv: &[u8; 16], target: &[u8; 8], editor: &[u8; 32], edit_sent_ms: u64, text: &str, fx: &mut Vec<Effect>) -> Result<Option<bool>, StoreError> {
    let Some(t) = row(tx, conv, target)? else { return Ok(None) };
    if t.sender != editor[..] || t.deleted != 0 || edit_sent_ms.saturating_sub(t.sent_ms) > EDIT_WINDOW.as_millis() as u64 {
        return Ok(Some(false));
    }
    let Ok(orig) = ContentObject::decode(&t.body) else { return Ok(Some(false)) };
    let payload = match Content::parse(&orig) {
        Ok(Content::Text(_)) => text.as_bytes().to_vec(),
        Ok(Content::Reply { target: rt, excerpt, .. }) => {
            let mut p = rt.to_vec();
            p.push(excerpt.len() as u8);
            p.extend_from_slice(excerpt.as_bytes());
            p.extend_from_slice(text.as_bytes());
            p
        }
        Ok(Content::TextPreview { url, title, description, .. }) => encode_preview(text, &Preview { url, title, description }),
        _ => return Ok(Some(false)),
    };
    // the previous body is not kept (HLD §6.5): the row holds the new text, same id and parents
    let new = ContentObject { ctype: orig.ctype, sent_ms: orig.sent_ms, parents: orig.parents.clone(), payload };
    let Ok(bytes) = new.encode() else { return Ok(Some(false)) };
    tx.execute("UPDATE message SET body = ?1, edited = 1 WHERE conv_id = ?2 AND message_id = ?3", params![bytes, &conv[..], &target[..]])?;
    fx.push(Effect::Body { conv: *conv, id: *target });
    Ok(Some(true))
}

/// Applies a delete for everyone: only the original sender (group admins: M5).
fn apply_delete(tx: &Transaction<'_>, conv: &[u8; 16], target: &[u8; 8], deleter: &[u8; 32], fx: &mut Vec<Effect>) -> Result<Option<bool>, StoreError> {
    let Some(t) = row(tx, conv, target)? else { return Ok(None) };
    if t.sender != deleter[..] || t.deleted != 0 {
        return Ok(Some(false));
    }
    let Ok(orig) = ContentObject::decode(&t.body) else { return Ok(Some(false)) };
    let Some(body) = deleted_body(&orig, target) else { return Ok(Some(false)) };
    tx.execute("UPDATE message SET body = ?1, deleted = 1 WHERE conv_id = ?2 AND message_id = ?3", params![body, &conv[..], &target[..]])?;
    tx.execute("DELETE FROM reaction WHERE conv_id = ?1 AND target = ?2", params![&conv[..], &target[..]])?;
    fx.push(Effect::Body { conv: *conv, id: *target });
    strip_edits(tx, conv, target, None, 1, fx)?;
    Ok(Some(true))
}

/// The payload of a `TEXT_PREVIEW` of `text` with `p`, or `None` if `Content::parse` would refuse
/// it (an address that is not `https://`, a field too long, no title and no description): such a
/// preview is not sent (z1, Stand-in, 2026-12-16).
pub fn preview_payload(text: &str, p: &Preview) -> Option<Vec<u8>> {
    let payload = encode_preview(text, p);
    let c = ContentObject { ctype: ctype::TEXT_PREVIEW, sent_ms: 0, parents: Vec::new(), payload };
    Content::parse(&c).ok()?;
    Some(c.payload.clone())
}

pub fn encode_preview(text: &str, p: &Preview) -> Vec<u8> {
    let mut v = (text.len() as u16).to_be_bytes().to_vec();
    v.extend_from_slice(text.as_bytes());
    v.extend_from_slice(&(p.url.len() as u16).to_be_bytes());
    v.extend_from_slice(p.url.as_bytes());
    v.push(p.title.len() as u8);
    v.extend_from_slice(p.title.as_bytes());
    v.extend_from_slice(&(p.description.len() as u16).to_be_bytes());
    v.extend_from_slice(p.description.as_bytes());
    v
}

/// The context of one message entering the graph.
pub struct Arrival<'a> {
    pub conv: [u8; 16],
    pub id: [u8; 8],
    pub sender: [u8; 32],
    pub own_account: [u8; 32],
    pub content: &'a [u8],
    /// Position in graph order (reactions: the latest wins).
    pub graph_pos: i64,
    pub now_ms: u64,
    /// The own setting: read receipts on (reciprocal; HLD §6.5).
    pub read_receipts: bool,
}

/// Applies one message that entered the graph (own or received); returns the effects.
pub fn arrive(tx: &Transaction<'_>, a: &Arrival<'_>) -> Result<Vec<Effect>, StoreError> {
    let mut fx = Vec::new();
    let own = a.sender == a.own_account;
    let Ok(obj) = ContentObject::decode(a.content) else { return Ok(fx) };
    let Ok(c) = Content::parse(&obj) else { return Ok(fx) };
    tx.execute("UPDATE message SET graph_pos = ?1 WHERE conv_id = ?2 AND message_id = ?3", params![a.graph_pos, &a.conv[..], &a.id[..]])?;
    match c {
        Content::Text(_) | Content::Reply { .. } | Content::TextPreview { .. } => {
            // disappearing timer of the conversation: the sender counts from sending, a receiver
            // from reading (HLD §6.5)
            let timer: Option<i64> = tx.query_row("SELECT disappearing_s FROM conversation WHERE conv_id = ?1", [&a.conv[..]], |r| r.get(0)).optional()?.flatten();
            if own && let Some(s) = timer.filter(|s| *s > 0) {
                tx.execute("UPDATE message SET expires_ms = ?1 WHERE conv_id = ?2 AND message_id = ?3", params![(obj.sent_ms + s as u64 * 1000) as i64, &a.conv[..], &a.id[..]])?;
            }
            fx.push(Effect::New { conv: a.conv, id: a.id, own });
            fx.extend(apply_held(tx, &a.conv, &a.id)?);
        }
        Content::Edit { target, text } => {
            tx.execute("UPDATE message SET edit_of = ?1 WHERE conv_id = ?2 AND message_id = ?3", params![&target[..], &a.conv[..], &a.id[..]])?;
            match apply_edit(tx, &a.conv, &target, &a.sender, obj.sent_ms, &text, &mut fx)? {
                Some(true) => {
                    strip_edits(tx, &a.conv, &target, Some(&a.id), 1, &mut fx)?;
                    fx.push(Effect::Changed { conv: a.conv, id: target });
                }
                // never to be shown: its message is deleted or expired, not its sender's, or too old
                Some(false) => strip_edit(tx, &a.conv, &a.id, a.content, 1, &mut fx)?,
                None if hold(tx, a, &target)? => {
                    // B8: shown in the target's place, unless its sender already deleted the target
                    if held_delete(tx, &a.conv, &target, &a.sender)? {
                        fx.extend(drop_edits(tx, &a.conv, &target, &a.sender)?);
                    } else {
                        fx.extend(stand_in(tx, a, &obj, &target)?);
                    }
                }
                None => {}
            }
        }
        Content::Delete { target } => match apply_delete(tx, &a.conv, &target, &a.sender, &mut fx)? {
            Some(true) => fx.push(Effect::Changed { conv: a.conv, id: target }),
            Some(false) => {}
            // B8: its sender's edits waiting for the target can never show: they go, text and all
            None if hold(tx, a, &target)? => fx.extend(drop_edits(tx, &a.conv, &target, &a.sender)?),
            None => {}
        },
        Content::Reaction { target, add, emoji } => {
            let cur: Option<i64> = tx
                .query_row(
                    "SELECT graph_pos FROM reaction WHERE conv_id = ?1 AND target = ?2 AND account = ?3 AND emoji = ?4",
                    params![&a.conv[..], &target[..], &a.sender[..], emoji],
                    |r| r.get(0),
                )
                .optional()?;
            if cur.is_none_or(|p| p < a.graph_pos) {
                tx.execute(
                    "INSERT OR REPLACE INTO reaction (conv_id, target, account, emoji, op, graph_pos) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![&a.conv[..], &target[..], &a.sender[..], emoji, if add { 1 } else { 2 }, a.graph_pos],
                )?;
                fx.push(Effect::Changed { conv: a.conv, id: target });
                fx.extend(shown_for(tx, &a.conv, &target)?.into_iter().map(|id| Effect::Changed { conv: a.conv, id }));
            }
        }
        Content::Delivered(ids) | Content::Read(ids) if !own => {
            let read = matches!(Content::parse(&obj), Ok(Content::Read(_)));
            // reciprocal: with own read receipts off, received ones are ignored (HLD §6.5)
            if read && !a.read_receipts {
                return Ok(fx);
            }
            fx.extend(apply_receipts(tx, &a.conv, &a.own_account, &ids, read)?);
        }
        Content::Disappearing { seconds } => {
            tx.execute("UPDATE conversation SET disappearing_s = ?1 WHERE conv_id = ?2", params![if seconds == 0 { None } else { Some(i64::from(seconds)) }, &a.conv[..]])?;
        }
        _ => {}
    }
    Ok(fx)
}

/// A `DISAPPEARING` that arrives after a message that an own other device sent under it: that
/// message has no expiry here yet and would never go, so it gets the one it has on its device
/// (counted from sending, HLD §6.5). A message this device sent keeps what it had when it was sent.
pub fn late_timer(tx: &Transaction<'_>, a: &Arrival<'_>, own_device: &[u8; 16]) -> Result<(), StoreError> {
    let Ok(obj) = ContentObject::decode(a.content) else { return Ok(()) };
    if let Ok(Content::Disappearing { seconds }) = Content::parse(&obj)
        && seconds > 0
    {
        tx.execute(
            "UPDATE message SET expires_ms = sent_ms + ?1 WHERE conv_id = ?2 AND sender_account_id = ?3 AND sender_device_id != ?4 AND sent_ms >= ?5 AND expires_ms IS NULL AND deleted = 0 AND content_type IN (1, 2, 11)",
            params![i64::from(seconds) * 1000, &a.conv[..], &a.own_account[..], &own_device[..], obj.sent_ms as i64],
        )?;
    }
    Ok(())
}

/// Applies the edits and deletes that arrived before their target `id` (held in `pending_edit`),
/// in arrival order, and drops them. Called when the target enters: received, or copied by a
/// device link's history (M5a §2.7, the stand-in's point 1).
pub fn apply_held(tx: &Transaction<'_>, conv: &[u8; 16], id: &[u8; 8]) -> Result<Vec<Effect>, StoreError> {
    let mut fx = Vec::new();
    let held: Vec<(Vec<u8>, Vec<u8>)> = {
        // not `prepare_cached`: measured in the history copy, the cached form of this query took
        // 0.22 ms a call against 0.004 ms, on an empty table (2026-12-22)
        let mut st = tx.prepare("SELECT message_id, body FROM pending_edit WHERE conv_id = ?1 AND target = ?2 ORDER BY arrived_ms, rowid")?;
        let it = st.query_map(params![&conv[..], &id[..]], |r| Ok((r.get(0)?, r.get(1)?)))?;
        it.collect::<Result<_, _>>()?
    };
    // the edit in force after the loop, and those that did not apply: the rest lose their text
    // only then, since an edit still to be applied here must keep its own
    let (mut in_force, mut refused): (Option<[u8; 8]>, Vec<EditRow>) = (None, Vec::new());
    for (hid, body) in held {
        tx.execute("DELETE FROM pending_edit WHERE conv_id = ?1 AND message_id = ?2", params![&conv[..], &hid])?;
        let sender: Option<Vec<u8>> = tx.query_row("SELECT sender_account_id FROM message WHERE conv_id = ?1 AND message_id = ?2", params![&conv[..], &hid], |r| r.get(0)).optional()?;
        let Some(sender) = sender.and_then(|s| <[u8; 32]>::try_from(s.as_slice()).ok()) else { continue };
        let Ok(o) = ContentObject::decode(&body) else { continue };
        match Content::parse(&o) {
            Ok(Content::Edit { text, .. }) => {
                let Ok(hid) = <[u8; 8]>::try_from(hid.as_slice()) else { continue };
                if apply_edit(tx, conv, id, &sender, o.sent_ms, &text, &mut fx)? == Some(true) {
                    in_force = Some(hid);
                    fx.push(Effect::Changed { conv: *conv, id: *id });
                } else {
                    refused.push((hid, body));
                }
            }
            Ok(Content::Delete { .. }) if apply_delete(tx, conv, id, &sender, &mut fx)? == Some(true) => {
                fx.push(Effect::Changed { conv: *conv, id: *id });
            }
            _ => {}
        }
    }
    if in_force.is_some() {
        strip_edits(tx, conv, id, in_force.as_ref(), 1, &mut fx)?;
    }
    for (hid, body) in refused {
        strip_edit(tx, conv, &hid, &body, 1, &mut fx)?;
    }
    // B8: the edits shown in its place go; the edited message, if one applied, replaces them
    fx.extend(unshow(tx, conv, id, None)?);
    Ok(fx)
}

/// A delivery or read receipt from the contact for `ids`: the own messages among them move on
/// to that state, never back. The caller has checked the read-receipt setting.
pub fn apply_receipts(tx: &Transaction<'_>, conv: &[u8; 16], own_account: &[u8; 32], ids: &[[u8; 8]], read: bool) -> Result<Vec<Effect>, StoreError> {
    let mut fx = Vec::new();
    let st = if read { Delivery::Read } else { Delivery::Delivered };
    for id in ids {
        let n = tx.execute(
            "UPDATE message SET delivery = ?1 WHERE conv_id = ?2 AND message_id = ?3 AND sender_account_id = ?4 AND delivery < ?1",
            params![st as i64, &conv[..], &id[..], &own_account[..]],
        )?;
        if n > 0 {
            fx.push(Effect::State { conv: *conv, id: *id, state: st });
        }
    }
    Ok(fx)
}

/// Holds an edit or delete whose target is not here yet; `true` if it is held.
fn hold(tx: &Transaction<'_>, a: &Arrival<'_>, target: &[u8; 8]) -> Result<bool, StoreError> {
    hold_body(tx, &a.conv, &a.id, target, a.content, a.now_ms)
}

/// Holds edit or delete `id` (its content object `body`) until its target arrives, at most
/// `PENDING_EDITS_MAX` per conversation (`apply_held` applies it); `true` if it is held.
pub fn hold_body(tx: &Transaction<'_>, conv: &[u8; 16], id: &[u8; 8], target: &[u8; 8], body: &[u8], arrived_ms: u64) -> Result<bool, StoreError> {
    let n: i64 = tx.query_row("SELECT count(*) FROM pending_edit WHERE conv_id = ?1", [&conv[..]], |r| r.get(0))?;
    if n < i64::from(hp_wire::consts::PENDING_EDITS_MAX) {
        tx.execute(
            "INSERT OR IGNORE INTO pending_edit (conv_id, message_id, target, body, arrived_ms) VALUES (?1, ?2, ?3, ?4, ?5)",
            params![&conv[..], &id[..], &target[..], body, arrived_ms as i64],
        )?;
    }
    Ok(tx.query_row("SELECT 1 FROM pending_edit WHERE conv_id = ?1 AND message_id = ?2", params![&conv[..], &id[..]], |_| Ok(())).optional()?.is_some())
}

/// A held edit or delete: (id, body, standing in).
type Held = (Vec<u8>, Vec<u8>, bool);

/// The held edits and deletes of `target` from `sender`.
fn held_from(tx: &Transaction<'_>, conv: &[u8; 16], target: &[u8; 8], sender: &[u8; 32]) -> Result<Vec<Held>, StoreError> {
    let mut st = tx.prepare(
        "SELECT p.message_id, p.body, m.stand_in_for IS NOT NULL FROM pending_edit p JOIN message m ON m.conv_id = p.conv_id AND m.message_id = p.message_id \
         WHERE p.conv_id = ?1 AND p.target = ?2 AND m.sender_account_id = ?3 ORDER BY p.arrived_ms, p.rowid",
    )?;
    let it = st.query_map(params![&conv[..], &target[..], &sender[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    Ok(it.collect::<Result<_, _>>()?)
}

fn held_delete(tx: &Transaction<'_>, conv: &[u8; 16], target: &[u8; 8], sender: &[u8; 32]) -> Result<bool, StoreError> {
    Ok(held_from(tx, conv, target, sender)?.iter().any(|(_, b, _)| ContentObject::decode(b).is_ok_and(|o| o.ctype == ctype::DELETE)))
}

/// B8 (orch, 7804437732): an edit whose target this device does not hold (held for it) is shown
/// in the target's place as a message: its own row, so its text, its sender, its place in the
/// order, marked edited. No text is copied anywhere. Of several from one sender the last to arrive
/// is shown: held edits apply in arrival order, so it is the one the target shows when every one
/// may change it. The conversation's timer counts from the edit's `sent_ms`.
fn stand_in(tx: &Transaction<'_>, a: &Arrival<'_>, obj: &ContentObject, target: &[u8; 8]) -> Result<Vec<Effect>, StoreError> {
    let mut fx = unshow(tx, &a.conv, target, Some(&a.sender))?;
    let timer: Option<i64> = tx.query_row("SELECT disappearing_s FROM conversation WHERE conv_id = ?1", [&a.conv[..]], |r| r.get(0)).optional()?.flatten();
    let expires = timer.filter(|s| *s > 0).map(|s| obj.sent_ms.saturating_add(s as u64 * 1000) as i64);
    tx.execute(
        "UPDATE message SET stand_in_for = ?1, expires_ms = coalesce(?2, expires_ms) WHERE conv_id = ?3 AND message_id = ?4",
        params![&target[..], expires, &a.conv[..], &a.id[..]],
    )?;
    fx.push(Effect::New { conv: a.conv, id: a.id, own: a.sender == a.own_account });
    Ok(fx)
}

/// B8 after a history copy (M5a §2.7), for a `target` this device still does not hold and the
/// edits and deletes now held for it, copied or not: what is shown in its place becomes what
/// `arrive` would have left, had they all come live. Each sender's last edit is shown, or none if
/// that sender deleted the target. A copied row keeps the expiry it came with. The effects are
/// `Changed`, not `New`: an old message is not announced.
pub fn show_held(tx: &Transaction<'_>, conv: &[u8; 16], target: &[u8; 8]) -> Result<Vec<Effect>, StoreError> {
    let senders: Vec<Vec<u8>> = {
        let mut st = tx.prepare(
            "SELECT DISTINCT m.sender_account_id FROM pending_edit p JOIN message m ON m.conv_id = p.conv_id AND m.message_id = p.message_id WHERE p.conv_id = ?1 AND p.target = ?2",
        )?;
        let it = st.query_map(params![&conv[..], &target[..]], |r| r.get(0))?;
        it.collect::<Result<_, _>>()?
    };
    let mut fx = Vec::new();
    for s in senders {
        let Ok(sender) = <[u8; 32]>::try_from(s.as_slice()) else { continue };
        if held_delete(tx, conv, target, &sender)? {
            fx.extend(drop_edits(tx, conv, target, &sender)?);
            continue;
        }
        let Some((i, _, shown)) = held_from(tx, conv, target, &sender)?.into_iter().rfind(|(_, b, _)| ContentObject::decode(b).is_ok_and(|o| o.ctype == ctype::EDIT)) else { continue };
        if shown {
            continue;
        }
        fx.extend(unshow(tx, conv, target, Some(&sender))?);
        tx.execute("UPDATE message SET stand_in_for = ?1 WHERE conv_id = ?2 AND message_id = ?3", params![&target[..], &conv[..], &i])?;
        if let Ok(id) = <[u8; 8]>::try_from(i.as_slice()) {
            fx.push(Effect::Changed { conv: *conv, id });
        }
    }
    Ok(fx)
}

/// B8: the rows shown in place of `target` (only `sender`'s, if given) are shown no more.
fn unshow(tx: &Transaction<'_>, conv: &[u8; 16], target: &[u8; 8], sender: Option<&[u8; 32]>) -> Result<Vec<Effect>, StoreError> {
    let ids: Vec<Vec<u8>> = {
        let mut st = tx.prepare_cached("SELECT message_id FROM message WHERE conv_id = ?1 AND stand_in_for = ?2 AND (?3 IS NULL OR sender_account_id = ?3)")?;
        let it = st.query_map(params![&conv[..], &target[..], sender.map(|s| &s[..])], |r| r.get(0))?;
        it.collect::<Result<_, _>>()?
    };
    let mut fx = Vec::new();
    for i in ids {
        tx.execute("UPDATE message SET stand_in_for = NULL WHERE conv_id = ?1 AND message_id = ?2", params![&conv[..], &i])?;
        if let Ok(id) = <[u8; 8]>::try_from(i.as_slice()) {
            fx.push(Effect::Removed { conv: *conv, id });
        }
    }
    Ok(fx)
}

/// B8: `sender` deleted `target`, which is not here: its edits of it held here can never show
/// (the delete wins if the target is its own, and neither applies if not). They go from the
/// view and from the hold, and their rows keep a marker in place of their text.
fn drop_edits(tx: &Transaction<'_>, conv: &[u8; 16], target: &[u8; 8], sender: &[u8; 32]) -> Result<Vec<Effect>, StoreError> {
    let mut fx = Vec::new();
    for (i, body, shown) in held_from(tx, conv, target, sender)? {
        let (Ok(o), Ok(id)) = (ContentObject::decode(&body), <[u8; 8]>::try_from(i.as_slice())) else { continue };
        if o.ctype != ctype::EDIT {
            continue;
        }
        strip_edit(tx, conv, &id, &body, 1, &mut fx)?;
        if shown {
            fx.push(Effect::Removed { conv: *conv, id });
        }
    }
    Ok(fx)
}

/// Expiry pass (M3 spec §6.3): bodies of expired messages are replaced by the marker, and so are
/// their edits'.
pub fn expire(tx: &Transaction<'_>, now_ms: u64) -> Result<Vec<Effect>, StoreError> {
    let rows: Vec<(Vec<u8>, Vec<u8>, Vec<u8>)> = {
        let mut st = tx.prepare("SELECT conv_id, message_id, body FROM message WHERE expires_ms IS NOT NULL AND expires_ms <= ?1 AND deleted = 0")?;
        let it = st.query_map([now_ms as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        it.collect::<Result<_, _>>()?
    };
    let mut fx = Vec::new();
    for (c, i, body) in rows {
        let (Ok(conv), Ok(id)) = (<[u8; 16]>::try_from(c.as_slice()), <[u8; 8]>::try_from(i.as_slice())) else { continue };
        let Ok(orig) = ContentObject::decode(&body) else { continue };
        let Some(marker) = deleted_body(&orig, &id) else { continue };
        tx.execute("UPDATE message SET body = ?1, deleted = 2 WHERE conv_id = ?2 AND message_id = ?3", params![marker, &c, &i])?;
        // (of an edit shown in a message's place: those of the message)
        tx.execute("DELETE FROM reaction WHERE conv_id = ?1 AND target IN (?2, (SELECT stand_in_for FROM message WHERE conv_id = ?1 AND message_id = ?2))", params![&c, &i])?;
        // B8: an edit shown in its target's place keeps its text nowhere once it expires
        tx.execute("DELETE FROM pending_edit WHERE conv_id = ?1 AND message_id = ?2", params![&c, &i])?;
        fx.push(Effect::Body { conv, id });
        strip_edits(tx, &conv, &id, None, 2, &mut fx)?;
        fx.push(Effect::Changed { conv, id });
    }
    Ok(fx)
}

/// The message that a command on the shown message `id` is about: `id` itself, or, for an edit
/// shown in the place of a message this device lacks, that message. The other devices hold the
/// message, and show nothing under the edit's id.
pub fn real_target(conn: &hp_store::sql::Connection, conv: &[u8; 16], id: &[u8; 8]) -> Result<[u8; 8], StoreError> {
    let t: Option<Option<Vec<u8>>> = conn.query_row("SELECT stand_in_for FROM message WHERE conv_id = ?1 AND message_id = ?2", params![&conv[..], &id[..]], |r| r.get(0)).optional()?;
    Ok(t.flatten().and_then(|v| v.as_slice().try_into().ok()).unwrap_or(*id))
}

/// The edits shown in the place of message `target`, which this device lacks, the last one last.
pub fn shown_for(conn: &hp_store::sql::Connection, conv: &[u8; 16], target: &[u8; 8]) -> Result<Vec<[u8; 8]>, StoreError> {
    let mut st = conn.prepare("SELECT message_id FROM message WHERE conv_id = ?1 AND stand_in_for = ?2 ORDER BY graph_pos, rowid")?;
    let it = st.query_map(params![&conv[..], &target[..]], |r| r.get::<_, Vec<u8>>(0))?;
    Ok(it.collect::<Result<Vec<_>, _>>()?.into_iter().filter_map(|v| v.as_slice().try_into().ok()).collect())
}

/// Renders one row (`None` if it is not a shown message).
pub fn item(conn: &hp_store::sql::Connection, conv: &[u8; 16], id: &[u8; 8], own: &[u8; 32]) -> Result<Option<MessageItem>, StoreError> {
    type R = (Vec<u8>, i64, i64, Vec<u8>, i64, i64, Option<i64>, Option<Vec<u8>>);
    let r: Option<R> = conn
        .query_row(
            "SELECT sender_account_id, sent_ms, content_type, body, edited, deleted, expires_ms, stand_in_for FROM message WHERE conv_id = ?1 AND message_id = ?2",
            params![&conv[..], &id[..]],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
        )
        .optional()?;
    let Some((sender, sent_ms, ct, body, edited, deleted, expires, in_place_of)) = r else { return Ok(None) };
    let stand_in = in_place_of.is_some();
    // B8: an edit shown in place of a message this device lacks is shown as that message, edited
    if !is_shown(ct as u8) && !stand_in {
        return Ok(None);
    }
    let delivery: i64 = conn.query_row("SELECT delivery FROM message WHERE conv_id = ?1 AND message_id = ?2", params![&conv[..], &id[..]], |r| r.get(0))?;
    let from_me = sender == own[..];
    let mut item = MessageItem {
        id: MessageId(*id),
        from_me,
        sent_ms: sent_ms as u64,
        text: String::new(),
        reply_to: None,
        preview: None,
        edited: edited != 0 || stand_in,
        deleted: deleted != 0,
        state: from_me.then_some(match delivery {
            3 => Delivery::Read,
            2 => Delivery::Delivered,
            1 => Delivery::Carried,
            _ => Delivery::Queued,
        }),
        reactions: Vec::new(),
        expires_ms: expires.map(|e| e as u64),
    };
    if deleted == 0
        && let Ok(o) = ContentObject::decode(&body)
    {
        match Content::parse(&o) {
            Ok(Content::Text(t)) => item.text = t,
            Ok(Content::Reply { target, excerpt, text }) => {
                item.text = text;
                // of a message this device lacks: to the edit shown in its place, if there is one
                let to = shown_for(conn, conv, &target)?.pop();
                item.reply_to = Some((MessageId(to.unwrap_or(target)), excerpt));
            }
            Ok(Content::TextPreview { text, url, title, description }) => {
                item.text = text;
                item.preview = Some(Preview { url, title, description });
            }
            Ok(Content::Edit { text, .. }) if stand_in => item.text = text,
            _ => {}
        }
    }
    let mut st = conn.prepare("SELECT emoji, account FROM reaction WHERE conv_id = ?1 AND target = ?2 AND op = 1 ORDER BY emoji")?;
    // B8: those of the message, for an edit shown in its place
    let of = in_place_of.unwrap_or_else(|| id.to_vec());
    let it = st.query_map(params![&conv[..], &of], |r| Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
    for x in it {
        let (e, acc) = x?;
        let mine = acc == own[..];
        match item.reactions.iter_mut().find(|(k, _, _)| *k == e) {
            Some(r) => {
                r.1 += 1;
                r.2 |= mine;
            }
            None => item.reactions.push((e, 1, mine)),
        }
    }
    Ok(Some(item))
}

/// The table columns of the store that hold `needle`, whatever their type (tests).
#[cfg(test)]
pub(crate) fn found_in(c: &hp_store::sql::Connection, needle: &str) -> Vec<String> {
    let names = |sql: &str| -> Vec<String> { c.prepare(sql).unwrap().query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect() };
    let mut v = Vec::new();
    for t in names("SELECT name FROM sqlite_master WHERE type = 'table'") {
        for col in names(&format!("SELECT name FROM pragma_table_info('{t}')")) {
            let n: i64 = c.query_row(&format!("SELECT count(*) FROM \"{t}\" WHERE instr(CAST(\"{col}\" AS BLOB), ?1) > 0"), [needle.as_bytes()], |r| r.get(0)).unwrap();
            if n > 0 {
                v.push(format!("{t}.{col} x{n}"));
            }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::test_rng::TestRng;
    use hp_store::Store;

    const ALICE: [u8; 32] = [1; 32];
    const BOB: [u8; 32] = [2; 32];
    const CONV: [u8; 16] = [9; 16];
    const T0: u64 = 1_764_000_000_000;

    struct Db {
        store: Store,
        dir: std::path::PathBuf,
    }
    impl Drop for Db {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    fn db(name: &str) -> Db {
        let dir = std::env::temp_dir().join(format!("hp-node-view-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut rng = TestRng::seeded(1);
        let store = Store::create_plain_for_test(&dir, &mut rng).unwrap();
        store.conn().execute("INSERT INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&CONV[..], &BOB[..]]).unwrap();
        Db { store, dir }
    }

    fn obj(ct: u8, sent: u64, payload: Vec<u8>) -> Vec<u8> {
        ContentObject { ctype: ct, sent_ms: sent, parents: vec![], payload }.encode().unwrap()
    }

    fn insert(d: &Db, id: u8, sender: [u8; 32], body: &[u8]) {
        let o = ContentObject::decode(body).unwrap();
        d.store
            .conn()
            .execute(
                "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, 1)",
                params![&CONV[..], &[id; 8][..], &sender[..], &[0u8; 16][..], o.sent_ms as i64, i64::from(o.ctype), body],
            )
            .unwrap();
    }

    fn bodies(d: &Db) -> std::collections::BTreeMap<Vec<u8>, Vec<u8>> {
        let mut st = d.store.conn().prepare("SELECT message_id, body FROM message").unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|x| x.unwrap()).collect()
    }

    /// Every row whose body changed since `before` is named by a `Body` effect, and no other.
    fn bodies_named(d: &Db, before: &std::collections::BTreeMap<Vec<u8>, Vec<u8>>, fx: &[Effect]) {
        let changed: std::collections::BTreeSet<Vec<u8>> = bodies(d).into_iter().filter(|(i, b)| before.get(i) != Some(b)).map(|(i, _)| i).collect();
        let named: std::collections::BTreeSet<Vec<u8>> = fx.iter().filter_map(|f| if let Effect::Body { id, .. } = f { Some(id.to_vec()) } else { None }).collect();
        assert_eq!(changed, named, "the rows whose body changed, and those the graph is told of");
    }

    /// Inserts the message row (as the session commit does), then runs the view rule.
    fn arrive_rr(d: &mut Db, id: u8, sender: [u8; 32], body: Vec<u8>, pos: i64, rr: bool) -> Vec<Effect> {
        insert(d, id, sender, &body);
        let sent = ContentObject::decode(&body).unwrap().sent_ms;
        let before = bodies(d);
        let mut fx = Vec::new();
        d.store
            .transaction(|tx, _| {
                fx = arrive(tx, &Arrival { conv: CONV, id: [id; 8], sender, own_account: ALICE, content: &body, graph_pos: pos, now_ms: sent, read_receipts: rr })?;
                Ok(())
            })
            .unwrap();
        bodies_named(d, &before, &fx);
        fx
    }

    fn arrive_msg(d: &mut Db, id: u8, sender: [u8; 32], body: Vec<u8>, pos: i64) -> Vec<Effect> {
        arrive_rr(d, id, sender, body, pos, true)
    }

    fn text_of(d: &Db, id: u8) -> (String, bool, bool) {
        let i = item(d.store.conn(), &CONV, &[id; 8], &ALICE).unwrap().unwrap();
        (i.text, i.edited, i.deleted)
    }

    fn body_has(d: &Db, needle: &[u8]) -> bool {
        let mut st = d.store.conn().prepare("SELECT body FROM message").unwrap();
        let bodies: Vec<Vec<u8>> = st.query_map([], |r| r.get(0)).unwrap().flatten().collect();
        bodies.iter().any(|b| b.windows(needle.len()).any(|w| w == needle))
    }

    fn edit(target: u8, text: &str) -> Vec<u8> {
        let mut p = [target; 8].to_vec();
        p.extend_from_slice(text.as_bytes());
        p
    }

    /// A timer that comes after messages it applies to: only what an own other device sent under
    /// it and has no expiry yet gets one, counted from sending.
    #[test]
    fn a_late_timer_reaches_an_own_other_devices_messages() {
        let hour = 3_600_000i64;
        // `insert` writes the sender's device as zeros: another own device, then this one
        for (this, other_device) in [([7u8; 16], true), ([0u8; 16], false)] {
            let mut d = db(if other_device { "late-other" } else { "late-own" });
            for (id, sender, ct, t) in [(1, ALICE, ctype::TEXT, 0), (2, ALICE, ctype::TEXT, 2_000), (3, BOB, ctype::TEXT, 3_000), (4, ALICE, ctype::TEXT, 4_000), (5, ALICE, ctype::EDIT, 5_000), (6, ALICE, ctype::TEXT, 6_000)] {
                let p = if ct == ctype::EDIT { edit(2, "two") } else { b"text".to_vec() };
                arrive_msg(&mut d, id, sender, obj(ct, T0 + t, p), i64::from(id));
            }
            d.store.conn().execute("UPDATE message SET expires_ms = 5 WHERE message_id = ?1", [&[4u8; 8][..]]).unwrap();
            d.store.conn().execute("UPDATE message SET deleted = 1 WHERE message_id = ?1", [&[6u8; 8][..]]).unwrap();
            let timer = |s: u32| obj(ctype::DISAPPEARING, T0 + 1_000, s.to_be_bytes().to_vec());
            for (body, want2) in [(timer(0), None), (timer(3_600), other_device.then_some(T0 as i64 + 2_000 + hour))] {
                d.store.transaction(|tx, _| late_timer(tx, &Arrival { conv: CONV, id: [9; 8], sender: ALICE, own_account: ALICE, content: &body, graph_pos: 0, now_ms: T0, read_receipts: true }, &this)).unwrap();
                let got: Vec<Option<i64>> = {
                    let mut st = d.store.conn().prepare("SELECT expires_ms FROM message ORDER BY message_id").unwrap();
                    st.query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
                };
                assert_eq!(got, vec![None, want2, None, Some(5), None, None], "sent before it; under it; the contact's; one that has an expiry; an edit; a deleted one");
            }
        }
    }

    fn react(target: u8, add: bool, emoji: &str) -> Vec<u8> {
        [&[target; 8][..], &[if add { 1 } else { 2 }, emoji.len() as u8], emoji.as_bytes()].concat()
    }

    fn reply(target: u8, text: &str) -> Vec<u8> {
        [&[target; 8][..], &[3], b"old", text.as_bytes()].concat()
    }

    fn rendered(d: &Db, id: u8) -> MessageItem {
        item(d.store.conn(), &CONV, &[id; 8], &ALICE).unwrap().expect("shown")
    }

    /// Message 1 of Bob's is not here; his edit 2 is shown in its place. What others say about
    /// message 1 is about what is shown: reactions, before and after the edit came, and replies.
    /// When a later edit takes its place, or the message itself comes, they stay with it.
    #[test]
    fn what_names_a_missing_message_shows_on_the_edit_in_its_place() {
        let mut d = db("stand-react");
        arrive_msg(&mut d, 10, ALICE, obj(ctype::REACTION, T0 + 1, react(1, true, "+")), 1);
        arrive_msg(&mut d, 2, BOB, obj(ctype::EDIT, T0 + 1_000, edit(1, "edited")), 2);
        assert_eq!(rendered(&d, 2).reactions, vec![("+".to_string(), 1, true)], "the one that came first");
        let fx = arrive_msg(&mut d, 11, BOB, obj(ctype::REACTION, T0 + 2_000, react(1, true, "+")), 3);
        assert!(fx.contains(&Effect::Changed { conv: CONV, id: [2; 8] }), "the app is told of what it shows: {fx:?}");
        assert_eq!(rendered(&d, 2).reactions, vec![("+".to_string(), 2, true)]);
        arrive_msg(&mut d, 12, BOB, obj(ctype::REPLY, T0 + 3_000, reply(1, "a reply")), 4);
        assert_eq!(rendered(&d, 12).reply_to.map(|r| r.0 .0), Some([2; 8]), "a reply leads to what is shown");
        // taken back
        arrive_msg(&mut d, 13, BOB, obj(ctype::REACTION, T0 + 4_000, react(1, false, "+")), 5);
        assert_eq!(rendered(&d, 2).reactions, vec![("+".to_string(), 1, true)]);
        // a later edit is shown instead
        arrive_msg(&mut d, 3, BOB, obj(ctype::EDIT, T0 + 5_000, edit(1, "edited again")), 6);
        assert_eq!(rendered(&d, 3).reactions, vec![("+".to_string(), 1, true)]);
        assert_eq!(rendered(&d, 12).reply_to.map(|r| r.0 .0), Some([3; 8]));
        assert_eq!((real_target(d.store.conn(), &CONV, &[3; 8]).unwrap(), real_target(d.store.conn(), &CONV, &[12; 8]).unwrap()), ([1; 8], [12; 8]), "what a command on it names");
        // the message itself
        arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"old".to_vec()), 0);
        let i = rendered(&d, 1);
        assert_eq!((i.text.as_str(), i.reactions), ("edited again", vec![("+".to_string(), 1, true)]));
        assert_eq!(rendered(&d, 12).reply_to.map(|r| r.0 .0), Some([1; 8]));
        assert_eq!(real_target(d.store.conn(), &CONV, &[1; 8]).unwrap(), [1; 8]);
    }

    /// An edit shown in a message's place that expires takes the message's reactions with it.
    #[test]
    fn an_expired_edit_in_a_messages_place_leaves_no_reactions() {
        let mut d = db("stand-expire");
        d.store.conn().execute("UPDATE conversation SET disappearing_s = 60", []).unwrap();
        arrive_msg(&mut d, 2, BOB, obj(ctype::EDIT, T0, edit(1, "edited")), 1);
        arrive_msg(&mut d, 11, ALICE, obj(ctype::REACTION, T0 + 1, react(1, true, "+")), 2);
        arrive_msg(&mut d, 12, ALICE, obj(ctype::REACTION, T0 + 1, react(9, true, "+")), 3);
        d.store.transaction(|tx, _| expire(tx, T0 + 60_000).map(|_| ())).unwrap();
        assert!(rendered(&d, 2).deleted, "control: expired");
        let left: Vec<Vec<u8>> = {
            let mut st = d.store.conn().prepare("SELECT target FROM reaction").unwrap();
            st.query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
        };
        assert_eq!(left, vec![vec![9u8; 8]], "only the other message's");
    }

    #[test]
    fn edit_applies_and_keeps_no_old_body() {
        let mut d = db("edit");
        arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"original words".to_vec()), 1);
        let fx = arrive_msg(&mut d, 2, BOB, obj(ctype::EDIT, T0 + 1000, edit(1, "new words")), 2);
        assert!(fx.contains(&Effect::Changed { conv: CONV, id: [1; 8] }));
        assert_eq!(text_of(&d, 1), ("new words".into(), true, false));
        assert!(!body_has(&d, b"original words"), "the previous body is not kept");
    }

    #[test]
    fn edit_arriving_before_its_target_is_held_then_applied() {
        let mut d = db("early");
        let fx = arrive_msg(&mut d, 2, BOB, obj(ctype::EDIT, T0 + 1000, edit(1, "fixed")), 2);
        // B8 (orch, 7804437732): held, and shown in its target's place until the target comes
        assert_eq!(fx, vec![Effect::New { conv: CONV, id: [2; 8], own: false }]);
        let held: i64 = d.store.conn().query_row("SELECT count(*) FROM pending_edit", [], |r| r.get(0)).unwrap();
        assert_eq!(held, 1);
        let fx = arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"typo".to_vec()), 1);
        assert!(fx.contains(&Effect::Changed { conv: CONV, id: [1; 8] }));
        assert_eq!(text_of(&d, 1), ("fixed".into(), true, false));
        let held: i64 = d.store.conn().query_row("SELECT count(*) FROM pending_edit", [], |r| r.get(0)).unwrap();
        assert_eq!(held, 0);
    }

    #[test]
    fn edit_after_24_hours_is_rejected() {
        let mut d = db("late");
        arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"old".to_vec()), 1);
        let fx = arrive_msg(&mut d, 2, BOB, obj(ctype::EDIT, T0 + 24 * 3_600_000 + 1, edit(1, "too late")), 2);
        assert_eq!(fx, vec![Effect::Body { conv: CONV, id: [2; 8] }], "nothing shown changes: only the refused edit's own text goes");
        assert_eq!(text_of(&d, 1), ("old".into(), false, false));
    }

    #[test]
    fn edit_by_the_other_account_is_rejected() {
        let mut d = db("other-edit");
        arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"from Bob".to_vec()), 1);
        arrive_msg(&mut d, 2, ALICE, obj(ctype::EDIT, T0 + 1, edit(1, "Alice rewrites")), 2);
        assert_eq!(text_of(&d, 1), ("from Bob".into(), false, false));
    }

    #[test]
    fn delete_by_a_non_sender_non_admin_is_rejected() {
        let mut d = db("del-other");
        arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"Bob says".to_vec()), 1);
        let fx = arrive_msg(&mut d, 2, ALICE, obj(ctype::DELETE, T0 + 1, [1u8; 8].to_vec()), 2);
        assert!(fx.is_empty());
        assert_eq!(text_of(&d, 1), ("Bob says".into(), false, false));
    }

    #[test]
    fn delete_by_the_sender_before_its_target_removes_the_body() {
        let mut d = db("del");
        arrive_msg(&mut d, 2, BOB, obj(ctype::DELETE, T0 + 1, [1u8; 8].to_vec()), 2);
        arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"secret plan".to_vec()), 1);
        assert_eq!(text_of(&d, 1), (String::new(), false, true));
        assert!(!body_has(&d, b"secret plan"));
    }

    #[test]
    fn reactions_latest_in_graph_order_wins() {
        let mut d = db("react");
        arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"hi".to_vec()), 1);
        let r = |add: bool| {
            let mut p = [1u8; 8].to_vec();
            p.push(if add { 1 } else { 2 });
            let e = "+1".as_bytes();
            p.push(e.len() as u8);
            p.extend_from_slice(e);
            p
        };
        // an add at position 3, then a remove EARLIER in graph order (2) that arrives later: ignored
        arrive_msg(&mut d, 3, ALICE, obj(ctype::REACTION, T0 + 3, r(true)), 3);
        arrive_msg(&mut d, 2, ALICE, obj(ctype::REACTION, T0 + 2, r(false)), 2);
        let i = item(d.store.conn(), &CONV, &[1; 8], &ALICE).unwrap().unwrap();
        assert_eq!(i.reactions, vec![("+1".to_string(), 1, true)]);
        arrive_msg(&mut d, 4, ALICE, obj(ctype::REACTION, T0 + 4, r(false)), 4);
        let i = item(d.store.conn(), &CONV, &[1; 8], &ALICE).unwrap().unwrap();
        assert!(i.reactions.is_empty());
    }

    #[test]
    fn read_receipts_are_reciprocal() {
        let mut d = db("read");
        arrive_msg(&mut d, 1, ALICE, obj(ctype::TEXT, T0, b"mine".to_vec()), 1);
        let mut p = vec![1u8];
        p.extend_from_slice(&[1u8; 8]);
        // Alice has her own read receipts off: Bob's Read receipt is ignored
        let fx = arrive_rr(&mut d, 2, BOB, obj(ctype::READ, T0 + 1, p.clone()), 2, false);
        assert!(fx.is_empty());
        assert_eq!(item(d.store.conn(), &CONV, &[1; 8], &ALICE).unwrap().unwrap().state, Some(Delivery::Queued));
        // a Delivered receipt still applies
        arrive_msg(&mut d, 3, BOB, obj(ctype::DELIVERED, T0 + 2, p.clone()), 3);
        assert_eq!(item(d.store.conn(), &CONV, &[1; 8], &ALICE).unwrap().unwrap().state, Some(Delivery::Delivered));
        // with her receipts on, a Read receipt applies
        arrive_rr(&mut d, 4, BOB, obj(ctype::READ, T0 + 3, p), 4, true);
        assert_eq!(item(d.store.conn(), &CONV, &[1; 8], &ALICE).unwrap().unwrap().state, Some(Delivery::Read));
    }

    /// z1 part 2: a preview the receiver (and our own store) would refuse is not built.
    #[test]
    fn a_preview_content_parse_refuses_is_not_built() {
        let p = |url: &str, title: &str| Preview { url: url.into(), title: title.into(), description: String::new() };
        assert!(preview_payload("x", &p("https://example.com", "t")).is_some());
        assert!(preview_payload("x", &p("http://example.com", "t")).is_none());
        assert!(preview_payload("x", &p("https://example.com", "")).is_none(), "no title and no description");
        assert!(preview_payload("x", &p("https://example.com", &"t".repeat(300))).is_none(), "a title too long");
        assert!(preview_payload("", &p("https://example.com", "t")).is_none(), "no text");
    }

    #[test]
    fn disappearing_timer_expires_bodies() {
        let mut d = db("timer");
        arrive_msg(&mut d, 1, ALICE, obj(ctype::DISAPPEARING, T0, 3600u32.to_be_bytes().to_vec()), 1);
        arrive_msg(&mut d, 2, ALICE, obj(ctype::TEXT, T0 + 10, b"vanishing".to_vec()), 2);
        let e: Option<i64> = d.store.conn().query_row("SELECT expires_ms FROM message WHERE message_id = ?1", [&[2u8; 8][..]], |r| r.get(0)).unwrap();
        assert_eq!(e, Some((T0 + 10 + 3_600_000) as i64), "the sender counts from sending");
        let mut fx = Vec::new();
        d.store.transaction(|tx, _| {
            fx = expire(tx, T0 + 3_600_000)?;
            Ok(())
        })
        .unwrap();
        assert!(fx.is_empty(), "not yet");
        d.store.transaction(|tx, _| {
            fx = expire(tx, T0 + 10 + 3_600_000)?;
            Ok(())
        })
        .unwrap();
        assert_eq!(fx, vec![Effect::Body { conv: CONV, id: [2; 8] }, Effect::Changed { conv: CONV, id: [2; 8] }]);
        assert!(text_of(&d, 2).2);
        assert!(!body_has(&d, b"vanishing"));
    }

    /// B8: (text, edited, deleted, sent_ms, from_me) of a shown row, `None` if it is not shown.
    fn shown(d: &Db, id: u8) -> Option<(String, bool, bool, u64, bool)> {
        item(d.store.conn(), &CONV, &[id; 8], &ALICE).unwrap().map(|i| (i.text, i.edited, i.deleted, i.sent_ms, i.from_me))
    }

    fn held(d: &Db) -> i64 {
        d.store.conn().query_row("SELECT count(*) FROM pending_edit", [], |r| r.get(0)).unwrap()
    }

    /// B8 (orch, 7804437732): an edit of a message this device never got is shown as a message:
    /// the edit's text, from its sender, marked edited, in the edit's place; the conversation's
    /// timer counts from the edit's `sent_ms`, and at its end the text goes from every row.
    #[test]
    fn an_edit_whose_target_is_missing_is_shown_in_its_place() {
        let mut d = db("stand-in");
        arrive_msg(&mut d, 5, BOB, obj(ctype::DISAPPEARING, T0, 3600u32.to_be_bytes().to_vec()), 1);
        arrive_msg(&mut d, 2, BOB, obj(ctype::EDIT, T0 + 1000, edit(1, "fixed")), 2);
        assert_eq!(shown(&d, 2), Some(("fixed".into(), true, false, T0 + 1000, false)));
        assert_eq!(held(&d), 1, "still held for its target");
        let e: Option<i64> = d.store.conn().query_row("SELECT expires_ms FROM message WHERE message_id = ?1", [&[2u8; 8][..]], |r| r.get(0)).unwrap();
        assert_eq!(e, Some((T0 + 1000 + 3_600_000) as i64), "the timer counts from the edit's sent_ms");
        d.store.transaction(|tx, _| expire(tx, T0 + 1000 + 3_600_000).map(|_| ())).unwrap();
        assert_eq!(shown(&d, 2), Some((String::new(), true, true, T0 + 1000, false)));
        assert!(!body_has(&d, b"fixed"));
        assert_eq!(held(&d), 0, "nor held");
    }

    /// B8: the target arrives and the edit may change it: the edited message replaces the shown row.
    #[test]
    fn the_target_arriving_replaces_the_shown_edit() {
        let mut d = db("stand-in-ok");
        arrive_msg(&mut d, 2, BOB, obj(ctype::EDIT, T0 + 1000, edit(1, "fixed")), 2);
        assert!(shown(&d, 2).is_some());
        let fx = arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"typo".to_vec()), 1);
        assert!(fx.contains(&Effect::Changed { conv: CONV, id: [1; 8] }) && fx.contains(&Effect::Removed { conv: CONV, id: [2; 8] }));
        assert_eq!(text_of(&d, 1), ("fixed".into(), true, false));
        assert_eq!(shown(&d, 2), None, "the shown edit goes");
    }

    /// B8: the target arrives and the edit may not change it (too late, or another account's): the
    /// target shows unchanged and the shown row goes.
    #[test]
    fn a_target_the_edit_may_not_change_removes_the_shown_edit() {
        let mut d = db("stand-in-no");
        arrive_msg(&mut d, 2, BOB, obj(ctype::EDIT, T0 + 24 * 3_600_000 + 1, edit(1, "too late")), 2);
        assert!(shown(&d, 2).is_some());
        arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"old".to_vec()), 1);
        assert_eq!(text_of(&d, 1), ("old".into(), false, false));
        assert_eq!(shown(&d, 2), None);
        arrive_msg(&mut d, 4, ALICE, obj(ctype::EDIT, T0 + 5, edit(3, "not mine")), 4);
        assert_eq!(shown(&d, 4), Some(("not mine".into(), true, false, T0 + 5, true)));
        arrive_msg(&mut d, 3, BOB, obj(ctype::TEXT, T0 + 1, b"Bob's".to_vec()), 3);
        assert_eq!(text_of(&d, 3), ("Bob's".into(), false, false));
        assert_eq!(shown(&d, 4), None);
    }

    /// B8: of several edits waiting for one target, the newest (the one applied last when the
    /// target comes) is shown.
    #[test]
    fn of_several_edits_waiting_for_one_target_the_newest_is_shown() {
        let mut d = db("stand-in-two");
        arrive_msg(&mut d, 2, BOB, obj(ctype::EDIT, T0 + 1000, edit(1, "first fix")), 2);
        let fx = arrive_msg(&mut d, 3, BOB, obj(ctype::EDIT, T0 + 2000, edit(1, "second fix")), 3);
        assert_eq!(fx, vec![Effect::Removed { conv: CONV, id: [2; 8] }, Effect::New { conv: CONV, id: [3; 8], own: false }]);
        assert_eq!(shown(&d, 2), None);
        assert_eq!(shown(&d, 3), Some(("second fix".into(), true, false, T0 + 2000, false)));
        arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"typo".to_vec()), 1);
        assert_eq!(text_of(&d, 1), ("second fix".into(), true, false));
        assert_eq!(shown(&d, 3), None);
    }

    /// B8: a delete of the missing target removes the shown edit, keeps no text of it, and a later
    /// edit of it is not shown; the target, when it comes, is deleted.
    #[test]
    fn a_delete_of_the_missing_target_removes_the_shown_edit() {
        let mut d = db("stand-in-del");
        arrive_msg(&mut d, 2, BOB, obj(ctype::EDIT, T0 + 1000, edit(1, "fixed")), 2);
        let fx = arrive_msg(&mut d, 3, BOB, obj(ctype::DELETE, T0 + 2000, [1u8; 8].to_vec()), 3);
        assert_eq!(fx, vec![Effect::Body { conv: CONV, id: [2; 8] }, Effect::Removed { conv: CONV, id: [2; 8] }]);
        assert_eq!(shown(&d, 2), None);
        assert!(!body_has(&d, b"fixed"));
        assert_eq!(held(&d), 1, "only the delete waits");
        arrive_msg(&mut d, 4, BOB, obj(ctype::EDIT, T0 + 3000, edit(1, "again")), 4);
        assert_eq!(shown(&d, 4), None, "an edit of a deleted message");
        arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"typo".to_vec()), 1);
        assert_eq!(text_of(&d, 1), (String::new(), false, true));
        assert!(!body_has(&d, b"typo"));
    }
    /// What the store holds of `needle`: in its columns, and as bytes in its files after a checkpoint.
    fn left(d: &mut Db, needle: &str) -> Vec<String> {
        let mut v = found_in(d.store.conn(), needle);
        d.store.checkpoint(T0 + 10 * 86_400_000).unwrap();
        for f in std::fs::read_dir(&d.dir).unwrap().flatten() {
            let b = std::fs::read(f.path()).unwrap_or_default();
            if b.windows(needle.len()).any(|w| w == needle.as_bytes()) {
                v.push(f.file_name().to_string_lossy().into_owned());
            }
        }
        v
    }

    fn row_of(d: &Db, id: u8) -> (ContentObject, i64) {
        let (b, del): (Vec<u8>, i64) = d.store.conn().query_row("SELECT body, deleted FROM message WHERE message_id = ?1", [&[id; 8][..]], |r| Ok((r.get(0)?, r.get(1)?))).unwrap();
        (ContentObject::decode(&b).unwrap(), del)
    }

    fn expire_at(d: &mut Db, id: u8, at: u64) {
        d.store.conn().execute("UPDATE message SET expires_ms = ?1 WHERE message_id = ?2", params![at as i64, &[id; 8][..]]).unwrap();
        let before = bodies(d);
        let mut fx = Vec::new();
        d.store
            .transaction(|tx, _| {
                fx = expire(tx, at)?;
                Ok(())
            })
            .unwrap();
        bodies_named(d, &before, &fx);
    }

    const NONE: Vec<String> = Vec::new();

    /// Only the edit in force keeps its text; the message's delete or expiry takes that too, and
    /// the text of an edit its sender was not allowed to make. The rows keep their id and parents.
    #[test]
    fn no_text_of_an_edit_outlives_its_message() {
        for how in ["deleted", "expired"] {
            let mut d = db(&format!("edit-text-{how}"));
            arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"text zero".to_vec()), 1);
            let with_parent = ContentObject { ctype: ctype::EDIT, sent_ms: T0 + 1000, parents: vec![[1; 8]], payload: edit(1, "text one") }.encode().unwrap();
            arrive_msg(&mut d, 2, BOB, with_parent, 2);
            assert!(!left(&mut d, "text one").is_empty(), "control: in force, so kept");
            arrive_msg(&mut d, 3, BOB, obj(ctype::EDIT, T0 + 2000, edit(1, "text two")), 3);
            assert_eq!(left(&mut d, "text one"), NONE, "replaced by a later edit");
            assert!(matches!(Content::parse(&row_of(&d, 3).0), Ok(Content::Edit { .. })), "the edit in force can still be sent again");
            arrive_msg(&mut d, 4, ALICE, obj(ctype::EDIT, T0 + 3000, edit(1, "text three")), 4);
            assert_eq!(text_of(&d, 1), ("text two".into(), true, false), "control: Alice may not edit it");
            if how == "deleted" {
                arrive_msg(&mut d, 5, BOB, obj(ctype::DELETE, T0 + 4000, [1u8; 8].to_vec()), 5);
            } else {
                expire_at(&mut d, 1, T0 + 5000);
            }
            for t in ["text zero", "text one", "text two", "text three"] {
                assert_eq!(left(&mut d, t), NONE, "{how}: {t}");
            }
            assert_eq!(item(d.store.conn(), &CONV, &[2; 8], &ALICE).unwrap().map(|i| i.id), None, "an edit is not shown");
            let (o, del) = row_of(&d, 2);
            assert_eq!((o.sent_ms, o.parents.clone(), del != 0), (T0 + 1000, vec![[1; 8]], true));
        }
    }

    /// An edit that comes after its message was deleted, or has expired, leaves no text either.
    #[test]
    fn an_edit_that_comes_too_late_leaves_no_text() {
        for how in ["deleted", "expired"] {
            let mut d = db(&format!("edit-late-{how}"));
            arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"text zero".to_vec()), 1);
            if how == "deleted" {
                arrive_msg(&mut d, 5, BOB, obj(ctype::DELETE, T0 + 4000, [1u8; 8].to_vec()), 5);
            } else {
                expire_at(&mut d, 1, T0 + 5000);
            }
            for (id, who) in [(2, BOB), (3, ALICE)] {
                arrive_msg(&mut d, id, who, obj(ctype::EDIT, T0 + 1000, edit(1, "text late")), 6);
                assert_eq!(left(&mut d, "text late"), NONE, "{how}");
            }
        }
    }

    /// Edits held for a message: when it comes, the last one applies and keeps its text, the one
    /// before does not; the message's delete takes the rest.
    #[test]
    fn held_edits_keep_only_the_text_in_force() {
        let mut d = db("edit-held");
        arrive_msg(&mut d, 2, BOB, obj(ctype::EDIT, T0 + 1000, edit(1, "text one")), 2);
        arrive_msg(&mut d, 3, BOB, obj(ctype::EDIT, T0 + 2000, edit(1, "text two")), 3);
        arrive_msg(&mut d, 4, ALICE, obj(ctype::EDIT, T0 + 2500, edit(1, "text three")), 4);
        arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"text zero".to_vec()), 1);
        assert_eq!(text_of(&d, 1), ("text two".into(), true, false));
        for t in ["text zero", "text one", "text three"] {
            assert_eq!(left(&mut d, t), NONE, "{t}");
        }
        let Ok(Content::Edit { text, .. }) = Content::parse(&row_of(&d, 3).0) else { panic!("the edit in force lost its text") };
        assert_eq!(text, "text two");
        arrive_msg(&mut d, 5, BOB, obj(ctype::DELETE, T0 + 4000, [1u8; 8].to_vec()), 5);
        assert_eq!(left(&mut d, "text two"), NONE);
    }

    /// The only edit held for a message is not its sender's: it is refused when the message comes.
    #[test]
    fn a_held_edit_that_is_refused_leaves_no_text() {
        let mut d = db("edit-held-refused");
        arrive_msg(&mut d, 4, ALICE, obj(ctype::EDIT, T0 + 1000, edit(1, "text three")), 4);
        assert!(!left(&mut d, "text three").is_empty(), "control: held");
        arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"text zero".to_vec()), 1);
        assert_eq!(text_of(&d, 1), ("text zero".into(), false, false));
        assert_eq!(left(&mut d, "text three"), NONE);
    }

    /// The time of one expiry pass over 10 000 messages: none edited, and each edited once.
    #[test]
    #[ignore = "a measurement"]
    fn measure_expiry_of_10000() {
        for edits in [0u64, 10_000] {
            let mut d = db(&format!("expiry-speed-{edits}"));
            let mut fill = |k: u64, body: &[u8]| {
                let o = ContentObject::decode(body).unwrap();
                d.store
                    .transaction(|tx, _| {
                        tx.execute(
                            "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (?1, ?2, ?3, ?4, ?5, ?5, ?6, ?7, 1)",
                            params![&CONV[..], &k.to_be_bytes()[..], &BOB[..], &[0u8; 16][..], o.sent_ms as i64, i64::from(o.ctype), body],
                        )?;
                        arrive(tx, &Arrival { conv: CONV, id: k.to_be_bytes(), sender: BOB, own_account: ALICE, content: body, graph_pos: k as i64, now_ms: o.sent_ms, read_receipts: true })?;
                        Ok(())
                    })
                    .unwrap();
            };
            for k in 1..=10_000u64 {
                fill(k, &obj(ctype::TEXT, T0 + k, vec![b'm'; 200]));
            }
            for k in 1..=edits {
                fill(1_000_000 + k, &obj(ctype::EDIT, T0 + 20_000 + k, [&k.to_be_bytes()[..], &[b'e'; 200][..]].concat()));
            }
            d.store.conn().execute("UPDATE message SET expires_ms = ?1 WHERE content_type = 1", [(T0 + 50_000) as i64]).unwrap();
            for (what, at) in [("nothing expired", T0 + 40_000), ("all 10000 expired", T0 + 50_000), ("nothing left", T0 + 50_001)] {
                let t = std::time::Instant::now();
                d.store.transaction(|tx, _| expire(tx, at).map(|_| ())).unwrap();
                println!("expiry pass, {edits} edits, {what}: {:.1} ms", t.elapsed().as_secs_f64() * 1000.0);
            }
        }
    }
}
