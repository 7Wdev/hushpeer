//! The message rules of HLD §6.5 (M3 spec §6): applied in graph order to the `message` rows inside
//! the engine's transaction, and the rendering of a row for the UI.

use hp_store::sql::{params, OptionalExtension, Transaction};
use hp_store::StoreError;
use hp_wire::consts::EDIT_WINDOW;
use hp_wire::session::{ctype, Content, ContentObject};

use crate::api::{Delivery, MessageId, MessageItem, Preview, Quote, ReplyTo, QUOTE_MAX};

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
        Ok(Content::Reply { target: rt, .. }) => [&rt[..], text.as_bytes()].concat(),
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
            if let Content::Reply { target, .. } = &c {
                tx.execute("UPDATE message SET reply_to = ?1 WHERE conv_id = ?2 AND message_id = ?3", params![&target[..], &a.conv[..], &a.id[..]])?;
            }
            // disappearing timer of the conversation: the sender counts from sending, a receiver
            // from reading (HLD §6.5)
            let timer: Option<i64> = tx.query_row("SELECT disappearing_s FROM conversation WHERE conv_id = ?1", [&a.conv[..]], |r| r.get(0)).optional()?.flatten();
            if own && let Some(s) = timer.filter(|s| *s > 0) {
                tx.execute("UPDATE message SET expires_ms = ?1 WHERE conv_id = ?2 AND message_id = ?3", params![(obj.sent_ms + s as u64 * 1000) as i64, &a.conv[..], &a.id[..]])?;
            }
            fx.push(Effect::New { conv: a.conv, id: a.id, own });
            fx.extend(apply_held(tx, &a.conv, &a.id)?);
            fx.extend(apply_kept_receipts(tx, &a.conv, &a.own_account, &a.id, a.read_receipts, a.now_ms)?);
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
            for id in &ids {
                keep_receipt(tx, &a.conv, id, if read { KEPT_READ } else { KEPT_DELIVERED }, a.now_ms)?;
            }
        }
        // §4.1: an own device read them, with receipts on; applied also when they are off here
        Content::Read(ids) => fx.extend(read_elsewhere(tx, &a.conv, &a.own_account, &ids, obj.sent_ms, a.now_ms)?),
        Content::Disappearing { seconds } => {
            tx.execute("UPDATE conversation SET disappearing_s = ?1 WHERE conv_id = ?2", params![if seconds == 0 { None } else { Some(i64::from(seconds)) }, &a.conv[..]])?;
        }
        _ => {}
    }
    Ok(fx)
}

/// `pending_receipt.kind`: the contact's receipts, and what an own other device read.
const KEPT_DELIVERED: i64 = 2;
const KEPT_READ: i64 = 3;
const KEPT_OWN_READ: i64 = 4;

/// Keeps a receipt whose message `id` is not here yet (`pending_receipt`), at most
/// `PENDING_EDITS_MAX` per conversation, the contact's and own devices' counted apart: a contact can
/// fill its own share with ids that never come, not theirs. Nothing is kept for a message that is
/// here.
fn keep_receipt(tx: &Transaction<'_>, conv: &[u8; 16], id: &[u8; 8], kind: i64, at_ms: u64) -> Result<(), StoreError> {
    if row(tx, conv, id)?.is_some() {
        return Ok(());
    }
    let n: i64 = tx.query_row("SELECT count(*) FROM pending_receipt WHERE conv_id = ?1 AND (kind = 4) = (?2 = 4)", params![&conv[..], kind], |r| r.get(0))?;
    if n < i64::from(hp_wire::consts::PENDING_EDITS_MAX) {
        tx.execute("INSERT OR IGNORE INTO pending_receipt (conv_id, target, kind, at_ms) VALUES (?1, ?2, ?3, ?4)", params![&conv[..], &id[..], kind, at_ms as i64])?;
    }
    Ok(())
}

/// The receipts kept for message `id`, which has just come (live, or with a history copy), are
/// applied and dropped. A contact's `READ` counts only with read receipts on, as a live one.
pub fn apply_kept_receipts(tx: &Transaction<'_>, conv: &[u8; 16], own: &[u8; 32], id: &[u8; 8], read_receipts: bool, now_ms: u64) -> Result<Vec<Effect>, StoreError> {
    let kept: Vec<(i64, i64)> = {
        let mut st = tx.prepare("SELECT kind, at_ms FROM pending_receipt WHERE conv_id = ?1 AND target = ?2 ORDER BY kind")?;
        st.query_map(params![&conv[..], &id[..]], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<Result<_, _>>()?
    };
    let mut fx = Vec::new();
    if kept.is_empty() {
        return Ok(fx);
    }
    tx.execute("DELETE FROM pending_receipt WHERE conv_id = ?1 AND target = ?2", params![&conv[..], &id[..]])?;
    for (kind, at) in kept {
        match kind {
            KEPT_OWN_READ => fx.extend(read_elsewhere(tx, conv, own, &[*id], at.max(0) as u64, now_ms)?),
            KEPT_READ if !read_receipts => {}
            _ => fx.extend(apply_receipts(tx, conv, own, &[*id], kind == KEPT_READ)?),
        }
    }
    Ok(fx)
}

/// The contact's message `id` is read at `at`, here or on an own other device: whether it was
/// unread until now. If it was sent under a timer, it expires that long after the reading (HLD §6.5).
/// The timer is the one it was sent under, whatever the conversation's is by now.
pub fn read_message(tx: &Transaction<'_>, conv: &[u8; 16], own: &[u8; 32], id: &[u8; 8], at: i64) -> Result<bool, StoreError> {
    let n = tx.execute(
        "UPDATE message SET read_ms = ?1 WHERE conv_id = ?2 AND message_id = ?3 AND sender_account_id != ?4 AND read_ms IS NULL AND content_type IN (1, 2, 11)",
        params![at, &conv[..], &id[..], &own[..]],
    )?;
    if n == 0 {
        return Ok(false);
    }
    let seconds = seconds_for(tx, conv, id)?;
    if seconds > 0 {
        tx.execute("UPDATE message SET expires_ms = ?1 + ?2 * 1000 WHERE conv_id = ?3 AND message_id = ?4 AND expires_ms IS NULL", params![at, seconds, &conv[..], &id[..]])?;
    }
    Ok(true)
}

/// §4.1: an own other device read the contact's messages `ids` at `at_ms`. They are read here too, at
/// that time (never later than now), so this device reports none of them, and one that disappears
/// counts from then. One that is not here yet is kept for (`pending_receipt`).
pub fn read_elsewhere(tx: &Transaction<'_>, conv: &[u8; 16], own: &[u8; 32], ids: &[[u8; 8]], at_ms: u64, now_ms: u64) -> Result<Vec<Effect>, StoreError> {
    let at = at_ms.min(now_ms) as i64;
    let mut fx = Vec::new();
    for id in ids {
        if read_message(tx, conv, own, id, at)? {
            fx.push(Effect::Changed { conv: *conv, id: *id });
        } else {
            keep_receipt(tx, conv, id, KEPT_OWN_READ, at as u64)?;
        }
    }
    Ok(fx)
}

/// The timer that message `id` was sent under: the last one before it in the graph's order that is
/// an ancestor of it, or that is not later by `sent_ms` when the graph does not say. Its id and
/// seconds (0: turned off). `None`: no timer here covers it.
fn timer_of(tx: &Transaction<'_>, conv: &[u8; 16], id: &[u8; 8]) -> Result<Option<([u8; 8], i64)>, StoreError> {
    let (pos, sent): (i64, i64) = tx.query_row("SELECT graph_pos, sent_ms FROM message WHERE conv_id = ?1 AND message_id = ?2", params![&conv[..], &id[..]], |r| Ok((r.get(0)?, r.get(1)?)))?;
    // `message_timer`, the index of these rows alone
    let mut st = tx.prepare("SELECT message_id, sent_ms, body FROM message WHERE conv_id = ?1 AND content_type = 8 AND graph_pos < ?2 ORDER BY graph_pos DESC")?;
    let mut rows = st.query(params![&conv[..], pos])?;
    while let Some(r) = rows.next()? {
        let (t, tsent, body): (Vec<u8>, i64, Vec<u8>) = (r.get(0)?, r.get(1)?, r.get(2)?);
        let Ok(t) = <[u8; 8]>::try_from(t.as_slice()) else { continue };
        let Some(Ok(Content::Disappearing { seconds })) = ContentObject::decode(&body).ok().map(|o| Content::parse(&o)) else { continue };
        if sent >= tsent || descends(tx, conv, id, &t)? {
            return Ok(Some((t, i64::from(seconds))));
        }
    }
    Ok(None)
}

/// After how many seconds message `id` disappears (0: never): by the timer it was sent under. When
/// no timer's message here covers it, by the one the conversation had when this store was linked
/// or restored (`conversation.timer_base_s`), whose message may not have come with it.
fn seconds_for(tx: &Transaction<'_>, conv: &[u8; 16], id: &[u8; 8]) -> Result<i64, StoreError> {
    if let Some((_, s)) = timer_of(tx, conv, id)? {
        return Ok(s);
    }
    Ok(tx.query_row("SELECT timer_base_s FROM conversation WHERE conv_id = ?1", [&conv[..]], |r| r.get::<_, Option<i64>>(0)).optional()?.flatten().unwrap_or(0))
}

/// How far back a message's ancestry is searched for a timer.
const TIMER_ANCESTRY_MAX: usize = 512;

/// Whether message `id` descends from message `anc` in the stored graph.
fn descends(tx: &Transaction<'_>, conv: &[u8; 16], id: &[u8; 8], anc: &[u8; 8]) -> Result<bool, StoreError> {
    let mut st = tx.prepare("SELECT parent_id FROM message_parent WHERE conv_id = ?1 AND message_id = ?2")?;
    let mut seen = std::collections::BTreeSet::new();
    let mut todo = vec![id.to_vec()];
    while let Some(m) = todo.pop() {
        for p in st.query_map(params![&conv[..], &m], |r| r.get::<_, Vec<u8>>(0))?.collect::<Result<Vec<_>, _>>()? {
            if p[..] == anc[..] {
                return Ok(true);
            }
            if seen.len() < TIMER_ANCESTRY_MAX && seen.insert(p.clone()) {
                todo.push(p);
            }
        }
    }
    Ok(false)
}

/// After the arrivals of a commit are in and the graph's positions are written: what depends on the
/// order that messages were sent in, not the one they came in (HLD §6.5, M5a §4.1).
/// - **A message that an own other device wrote** has left that device, or it would not be here: it
///   starts as Carried, not Queued, and the contact's receipts move it on. Its expiry is that of
///   the timer it was sent under, as on the device that wrote it.
/// - **A `DISAPPEARING` that comes late:** the conversation's timer is that of the last one in the
///   order, so an older one does not undo a newer. Each message that was sent under the late one
///   and has no expiry gets it: a contact's that was read, here or on an own other device, from the
///   reading; an own other device's, from sending. If that is over, the next expiry pass takes
///   it. An expiry that is set is never moved.
pub fn settle(tx: &Transaction<'_>, a: &Arrival<'_>, own_device: &[u8; 16]) -> Result<Vec<Effect>, StoreError> {
    let mut fx = Vec::new();
    let Ok(obj) = ContentObject::decode(a.content) else { return Ok(fx) };
    if a.sender == a.own_account {
        let elsewhere = tx.execute(
            "UPDATE message SET delivery = max(delivery, 1) WHERE conv_id = ?1 AND message_id = ?2 AND sender_device_id != ?3",
            params![&a.conv[..], &a.id[..], &own_device[..]],
        )? > 0;
        if elsewhere && is_shown(obj.ctype) {
            let s = seconds_for(tx, &a.conv, &a.id)?;
            tx.execute(
                "UPDATE message SET expires_ms = CASE WHEN ?1 > 0 THEN sent_ms + ?1 * 1000 END WHERE conv_id = ?2 AND message_id = ?3 AND deleted = 0",
                params![s, &a.conv[..], &a.id[..]],
            )?;
        }
    }
    let Ok(Content::Disappearing { seconds }) = Content::parse(&obj) else { return Ok(fx) };
    let last: Option<Vec<u8>> = tx.query_row("SELECT body FROM message WHERE conv_id = ?1 AND content_type = 8 ORDER BY graph_pos DESC LIMIT 1", [&a.conv[..]], |r| r.get(0)).optional()?;
    if let Some(Ok(Content::Disappearing { seconds })) = last.and_then(|b| ContentObject::decode(&b).ok()).map(|o| Content::parse(&o)) {
        tx.execute("UPDATE conversation SET disappearing_s = ?1 WHERE conv_id = ?2", params![(seconds > 0).then_some(i64::from(seconds)), &a.conv[..]])?;
    }
    if seconds == 0 {
        return Ok(fx);
    }
    // what comes after it in the order and has no expiry
    let after: Vec<Vec<u8>> = {
        let mut st = tx.prepare(
            "SELECT m.message_id FROM message m JOIN message t ON t.conv_id = m.conv_id AND t.message_id = ?2              WHERE m.conv_id = ?1 AND m.graph_pos > t.graph_pos AND m.expires_ms IS NULL AND m.deleted = 0 AND m.content_type IN (1, 2, 11)              AND CASE WHEN m.sender_account_id = ?3 THEN m.sender_device_id != ?4 ELSE m.read_ms IS NOT NULL END",
        )?;
        st.query_map(params![&a.conv[..], &a.id[..], &a.own_account[..], &own_device[..]], |r| r.get(0))?.collect::<Result<_, _>>()?
    };
    for id in after {
        let Ok(id) = <[u8; 8]>::try_from(id.as_slice()) else { continue };
        if timer_of(tx, &a.conv, &id)?.is_some_and(|(t, _)| t == a.id) {
            tx.execute(
                "UPDATE message SET expires_ms = CASE WHEN sender_account_id = ?1 THEN sent_ms ELSE read_ms END + ?2 WHERE conv_id = ?3 AND message_id = ?4",
                params![&a.own_account[..], i64::from(seconds) * 1000, &a.conv[..], &id[..]],
            )?;
            fx.push(Effect::Changed { conv: a.conv, id });
        }
    }
    Ok(fx)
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

/// The quote of message `id` as this device has it now. Its text is read here and nowhere else, so
/// none is left in a quote once it is gone from the message.
fn quote(conn: &hp_store::sql::Connection, conv: &[u8; 16], id: &[u8; 8], own: &[u8; 32]) -> Result<Quote, StoreError> {
    type R = (Vec<u8>, Vec<u8>, bool, i64, bool);
    let r: Option<R> = conn
        .query_row("SELECT sender_account_id, body, edited != 0, deleted, stand_in_for IS NOT NULL FROM message WHERE conv_id = ?1 AND message_id = ?2", params![&conv[..], &id[..]], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .optional()?;
    let Some((sender, body, edited, deleted, stand_in)) = r else { return Ok(Quote::Unavailable) };
    if deleted != 0 {
        return Ok(Quote::Deleted);
    }
    let text = match ContentObject::decode(&body).ok().map(|o| Content::parse(&o)) {
        Some(Ok(Content::Text(text) | Content::Reply { text, .. } | Content::TextPreview { text, .. })) => text,
        Some(Ok(Content::Edit { text, .. })) if stand_in => text,
        // no message that is shown
        _ => return Ok(Quote::Unavailable),
    };
    let end = text.char_indices().map(|(i, c)| i + c.len_utf8()).take_while(|e| *e <= QUOTE_MAX).last().unwrap_or(0);
    Ok(Quote::Text { from_me: sender == own[..], text: text[..end].to_string(), edited: edited || stand_in })
}

/// The replies whose quote may be another one after the changes `fx`: the app gets their items again,
/// so a deleted, expired or edited text leaves the quotes it shows as well.
pub fn quotes_of(tx: &Transaction<'_>, fx: &[Effect]) -> Result<Vec<Effect>, StoreError> {
    let mut told: std::collections::BTreeSet<([u8; 16], [u8; 8])> = std::collections::BTreeSet::new();
    let mut changed = std::collections::BTreeSet::new();
    for f in fx {
        if let Effect::New { conv, id, .. } | Effect::Changed { conv, id } | Effect::Removed { conv, id } = f {
            told.insert((*conv, *id));
            changed.insert((*conv, *id));
        }
    }
    let mut out = Vec::new();
    for (conv, id) in changed {
        // a reply names the message itself, not an edit shown in its place
        let mut st = tx.prepare_cached(
            "SELECT message_id FROM message WHERE conv_id = ?1 AND deleted = 0 AND reply_to IN (?2, (SELECT edit_of FROM message WHERE conv_id = ?1 AND message_id = ?2))",
        )?;
        for r in st.query_map(params![&conv[..], &id[..]], |r| r.get::<_, Vec<u8>>(0))?.collect::<Result<Vec<_>, _>>()? {
            if let Ok(r) = <[u8; 8]>::try_from(r.as_slice())
                && told.insert((conv, r))
            {
                out.push(Effect::Changed { conv, id: r });
            }
        }
    }
    Ok(out)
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
            Ok(Content::Reply { target, text }) => {
                item.text = text;
                // of a message this device lacks: to the edit shown in its place, if there is one
                let id = shown_for(conn, conv, &target)?.pop().unwrap_or(target);
                item.reply_to = Some(ReplyTo { id: MessageId(id), quote: quote(conn, conv, &id, own)? });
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

    fn timer(at: u64, seconds: u32) -> Vec<u8> {
        obj(ctype::DISAPPEARING, at, seconds.to_be_bytes().to_vec())
    }

    /// Message `id` arrives at position `pos`, a descendant of `parents`, and the commit settles
    /// it, on the device `this` (`insert` writes the sender's device as zeros).
    fn arrive_in_graph(d: &mut Db, id: u8, sender: [u8; 32], body: Vec<u8>, pos: i64, parents: &[u8], this: &[u8; 16]) -> Vec<Effect> {
        let mut fx = arrive_msg(d, id, sender, body.clone(), pos);
        for p in parents {
            d.store.conn().execute("INSERT INTO message_parent (conv_id, message_id, parent_id) VALUES (?1, ?2, ?3)", params![&CONV[..], &[id; 8][..], &[*p; 8][..]]).unwrap();
        }
        let a = Arrival { conv: CONV, id: [id; 8], sender, own_account: ALICE, content: &body, graph_pos: pos, now_ms: T0, read_receipts: true };
        d.store.transaction(|tx, _| { fx.extend(settle(tx, &a, this)?); Ok(()) }).unwrap();
        fx
    }

    fn read_at(d: &mut Db, id: u8, at: u64) {
        d.store.transaction(|tx, _| read_elsewhere(tx, &CONV, &ALICE, &[[id; 8]], at, at).map(|_| ())).unwrap();
    }

    fn set_timer(d: &Db) -> Option<i64> {
        d.store.conn().query_row("SELECT disappearing_s FROM conversation", [], |r| r.get(0)).unwrap()
    }

    const THIS: [u8; 16] = [7; 16];
    const HOUR: i64 = 3_600_000;

    /// A timer, the contact's or an own device's, that comes after messages it covers. Those sent
    /// under it and read get their expiry from the reading, an own other device's from sending; not
    /// one written before the timer, one not read yet, one that has an expiry, or one that this
    /// device sent.
    #[test]
    fn a_late_timer_covers_what_was_sent_under_it() {
        for sender in [BOB, ALICE] {
            let mut d = db(if sender == BOB { "late-theirs" } else { "late-ours" });
            arrive_in_graph(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"before".to_vec()), 10, &[], &THIS);
            arrive_in_graph(&mut d, 2, BOB, obj(ctype::TEXT, T0 + 2_000, b"read".to_vec()), 20, &[], &THIS);
            arrive_in_graph(&mut d, 3, BOB, obj(ctype::TEXT, T0 + 3_000, b"unread".to_vec()), 30, &[], &THIS);
            arrive_in_graph(&mut d, 4, BOB, obj(ctype::TEXT, T0 + 4_000, b"has one".to_vec()), 40, &[], &THIS);
            arrive_in_graph(&mut d, 5, ALICE, obj(ctype::TEXT, T0 + 5_000, b"the other device's".to_vec()), 50, &[], &THIS);
            arrive_in_graph(&mut d, 6, ALICE, obj(ctype::TEXT, T0 + 6_000, b"this device's".to_vec()), 60, &[], &THIS);
            d.store.conn().execute("UPDATE message SET sender_device_id = ?1 WHERE message_id = ?2", params![&THIS[..], &[6u8; 8][..]]).unwrap();
            for id in [1, 2, 4] {
                read_at(&mut d, id, T0 + 10_000);
            }
            d.store.conn().execute("UPDATE message SET expires_ms = 5 WHERE message_id = ?1", [&[4u8; 8][..]]).unwrap();
            let fx = arrive_in_graph(&mut d, 9, sender, timer(T0 + 1_000, 3_600), 15, &[1], &THIS);
            let got: Vec<Option<i64>> = (1..=6).map(|id| times(&d, id).1).collect();
            let t0 = T0 as i64;
            assert_eq!(got, vec![None, Some(t0 + 10_000 + HOUR), None, Some(5), Some(t0 + 5_000 + HOUR), None]);
            let told: Vec<u8> = fx.iter().filter_map(|f| if let Effect::Changed { id, .. } = f { Some(id[0]) } else { None }).collect();
            assert_eq!(told, vec![2, 5], "the app is told of those two only");
            assert_eq!(set_timer(&d), Some(3_600));
        }
    }

    /// Which timer covers a contact's message does not depend on the order things arrive in, nor on
    /// when it is read: every order of a message, a timer turned on, a message, the timer turned off
    /// and a message, read as each comes or at the end. One exception, since an expiry that is set
    /// is never moved: a message read while the "off" before it has not come keeps the expiry of the
    /// "on", and goes sooner than it had to.
    #[test]
    fn the_timer_a_message_was_sent_under_decides_in_every_order() {
        // (id, body, position, parents): 1 before, 8 on, 2 under it, 9 off, 3 after it
        let all = || -> Vec<(u8, Vec<u8>, i64, Vec<u8>)> {
            vec![
                (1, obj(ctype::TEXT, T0, b"before".to_vec()), 10, vec![]),
                (8, timer(T0 + 1_000, 3_600), 20, vec![1]),
                (2, obj(ctype::TEXT, T0 + 2_000, b"under it".to_vec()), 30, vec![8]),
                (9, timer(T0 + 3_000, 0), 40, vec![2]),
                (3, obj(ctype::TEXT, T0 + 4_000, b"after".to_vec()), 50, vec![9]),
            ]
        };
        let mut orders: Vec<Vec<usize>> = vec![vec![]];
        for k in 0..5 {
            orders = orders.into_iter().flat_map(|o| (0..=k).map(move |at| { let mut o = o.clone(); o.insert(at, k); o })).collect();
        }
        assert_eq!(orders.len(), 120);
        let read = T0 + 10_000;
        for (n, order) in orders.iter().enumerate() {
            // read as soon as each is there, or all at the end
            for at_once in [true, false] {
                let mut d = db(&format!("orders-{n}-{at_once}"));
                for k in order {
                    let (id, body, pos, parents) = all().swap_remove(*k);
                    arrive_in_graph(&mut d, id, BOB, body, pos, &parents, &THIS);
                    if at_once && id < 8 {
                        read_at(&mut d, id, read);
                    }
                }
                for id in [1, 2, 3] {
                    read_at(&mut d, id, read);
                }
                let at = |id: u8| order.iter().position(|k| all()[*k].0 == id).unwrap();
                let off_was_missing = at_once && at(9) > at(3).max(at(8));
                let hour = Some(read as i64 + HOUR);
                assert_eq!([1, 2, 3].map(|id| times(&d, id).1), [None, hour, hour.filter(|_| off_was_missing)], "{order:?}, read at once: {at_once}");
            }
        }
    }

    /// A conversation whose timer is known, but not the message that set it (a store that was
    /// linked without the history, or restored): the timer it had then covers what is read, not the
    /// one it has now. Without either, nothing expires.
    #[test]
    fn a_timer_without_its_message_covers_what_is_read() {
        let mut d = db("timer-bare");
        d.store.conn().execute("UPDATE conversation SET disappearing_s = 60, timer_base_s = 3600", []).unwrap();
        arrive_in_graph(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"a".to_vec()), 10, &[], &THIS);
        arrive_in_graph(&mut d, 3, ALICE, obj(ctype::TEXT, T0 + 5, b"ours".to_vec()), 11, &[], &THIS);
        assert_eq!(times(&d, 3).1, Some(T0 as i64 + 5 + HOUR), "an own message from another own device, from sending");
        read_at(&mut d, 1, T0 + 100);
        assert_eq!(times(&d, 1).1, Some(T0 as i64 + 100 + HOUR));
        // one that has an expiry before it is read keeps it
        arrive_in_graph(&mut d, 2, BOB, obj(ctype::TEXT, T0 + 1, b"b".to_vec()), 20, &[], &THIS);
        d.store.conn().execute("UPDATE message SET expires_ms = 5 WHERE message_id = ?1", [&[2u8; 8][..]]).unwrap();
        read_at(&mut d, 2, T0 + 100);
        assert_eq!(times(&d, 2), (Some(T0 as i64 + 100), Some(5)));
        d.store.conn().execute("UPDATE conversation SET timer_base_s = NULL", []).unwrap();
        arrive_in_graph(&mut d, 4, BOB, obj(ctype::TEXT, T0 + 6, b"c".to_vec()), 30, &[], &THIS);
        read_at(&mut d, 4, T0 + 100);
        assert_eq!(times(&d, 4), (Some(T0 as i64 + 100), None));
    }

    /// The graph decides, not the clocks: a message that descends from the timer was sent under it
    /// though its sender's clock is behind, and one that comes before it in the graph was not though
    /// its clock is ahead. A reading long ago: the message goes at the next pass.
    #[test]
    fn the_graph_says_what_was_sent_under_a_late_timer() {
        let mut d = db("late-graph");
        arrive_in_graph(&mut d, 1, BOB, obj(ctype::TEXT, T0 + 90_000, b"ahead, before it".to_vec()), 10, &[], &THIS);
        arrive_in_graph(&mut d, 2, BOB, obj(ctype::TEXT, T0 - 90_000, b"between".to_vec()), 20, &[9], &THIS);
        arrive_in_graph(&mut d, 3, BOB, obj(ctype::TEXT, T0 - 80_000, b"behind, after it".to_vec()), 30, &[2], &THIS);
        arrive_in_graph(&mut d, 4, BOB, obj(ctype::TEXT, T0 - 70_000, b"beside it, earlier".to_vec()), 40, &[1], &THIS);
        for id in [1, 2, 3, 4] {
            read_at(&mut d, id, T0 + 100);
        }
        arrive_in_graph(&mut d, 9, BOB, timer(T0, 3_600), 15, &[1], &THIS);
        assert_eq!((1..=4).map(|id| times(&d, id).1.is_some()).collect::<Vec<_>>(), vec![false, true, true, false]);
        d.store.transaction(|tx, _| expire(tx, T0 + 100 + HOUR as u64).map(|_| ())).unwrap();
        assert!(!body_has(&d, b"behind, after it") && !body_has(&d, b"between") && body_has(&d, b"beside it"));
    }

    /// Turned on, and off again; the first of the two comes last. The conversation stays without a
    /// timer. What was sent between them goes, what was sent after both stays.
    #[test]
    fn an_older_timer_does_not_undo_a_newer_one() {
        for sender in [BOB, ALICE] {
            let mut d = db(if sender == BOB { "off-theirs" } else { "off-ours" });
            arrive_in_graph(&mut d, 1, BOB, obj(ctype::TEXT, T0 + 2_000, b"between".to_vec()), 20, &[8], &THIS);
            arrive_in_graph(&mut d, 9, sender, timer(T0 + 3_000, 0), 30, &[1], &THIS);
            arrive_in_graph(&mut d, 2, BOB, obj(ctype::TEXT, T0 + 4_000, b"after both".to_vec()), 40, &[9], &THIS);
            arrive_in_graph(&mut d, 3, ALICE, obj(ctype::TEXT, T0 + 5_000, b"ours, after both".to_vec()), 50, &[2], &THIS);
            read_at(&mut d, 1, T0 + 10_000);
            read_at(&mut d, 2, T0 + 10_000);
            arrive_in_graph(&mut d, 8, sender, timer(T0 + 1_000, 3_600), 10, &[], &THIS);
            assert_eq!(set_timer(&d), None);
            assert_eq!((times(&d, 1).1, times(&d, 2).1, times(&d, 3).1), (Some(T0 as i64 + 10_000 + HOUR), None, None));
            // an own message that comes late: by the timer it was sent under, not by the one now
            arrive_in_graph(&mut d, 4, ALICE, obj(ctype::TEXT, T0 + 2_500, b"ours, between".to_vec()), 25, &[1], &THIS);
            assert_eq!(times(&d, 4).1, Some(T0 as i64 + 2_500 + HOUR));
        }
    }

    /// And the other way round: on now, but the own message was sent before that.
    #[test]
    fn an_own_message_sent_before_the_timer_has_none_here_either() {
        let mut d = db("before-ours");
        arrive_in_graph(&mut d, 8, BOB, timer(T0 + 1_000, 0), 10, &[], &THIS);
        arrive_in_graph(&mut d, 9, BOB, timer(T0 + 5_000, 3_600), 30, &[8], &THIS);
        arrive_in_graph(&mut d, 1, ALICE, obj(ctype::TEXT, T0 + 2_000, b"ours".to_vec()), 20, &[8], &THIS);
        assert_eq!((times(&d, 1).1, set_timer(&d)), (None, Some(3_600)));
    }

    fn react(target: u8, add: bool, emoji: &str) -> Vec<u8> {
        [&[target; 8][..], &[if add { 1 } else { 2 }, emoji.len() as u8], emoji.as_bytes()].concat()
    }

    fn reply(target: u8, text: &str) -> Vec<u8> {
        [&[target; 8][..], text.as_bytes()].concat()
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
        assert_eq!(rendered(&d, 12).reply_to.map(|r| r.id.0), Some([2; 8]), "a reply leads to what is shown");
        // taken back
        arrive_msg(&mut d, 13, BOB, obj(ctype::REACTION, T0 + 4_000, react(1, false, "+")), 5);
        assert_eq!(rendered(&d, 2).reactions, vec![("+".to_string(), 1, true)]);
        // a later edit is shown instead
        arrive_msg(&mut d, 3, BOB, obj(ctype::EDIT, T0 + 5_000, edit(1, "edited again")), 6);
        assert_eq!(rendered(&d, 3).reactions, vec![("+".to_string(), 1, true)]);
        assert_eq!(rendered(&d, 12).reply_to.map(|r| r.id.0), Some([3; 8]));
        assert_eq!((real_target(d.store.conn(), &CONV, &[3; 8]).unwrap(), real_target(d.store.conn(), &CONV, &[12; 8]).unwrap()), ([1; 8], [12; 8]), "what a command on it names");
        // the message itself
        arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"old".to_vec()), 0);
        let i = rendered(&d, 1);
        assert_eq!((i.text.as_str(), i.reactions), ("edited again", vec![("+".to_string(), 1, true)]));
        assert_eq!(rendered(&d, 12).reply_to.map(|r| r.id.0), Some([1; 8]));
        assert_eq!(real_target(d.store.conn(), &CONV, &[1; 8]).unwrap(), [1; 8]);
    }

    fn quoted(d: &Db, id: u8) -> Quote {
        rendered(d, id).reply_to.expect("a reply").quote
    }

    fn says(from_me: bool, text: &str, edited: bool) -> Quote {
        Quote::Text { from_me, text: text.into(), edited }
    }

    /// A quote is this device's own copy of the message as it is now: absent, there, edited, deleted.
    /// The app gets the reply again at each change, so the quote it shows changes too.
    #[test]
    fn a_quote_is_what_this_device_has_of_the_message_now() {
        let mut d = db("quote");
        // the reply comes first
        arrive_msg(&mut d, 5, BOB, obj(ctype::REPLY, T0 + 5_000, reply(1, "an answer")), 5);
        assert_eq!(rendered(&d, 5).reply_to, Some(ReplyTo { id: MessageId([1; 8]), quote: Quote::Unavailable }));
        let after = |d: &mut Db, fx: Vec<Effect>| -> Vec<u8> {
            let mut out = Vec::new();
            d.store.transaction(|tx, _| { out = quotes_of(tx, &fx)?; Ok(()) }).unwrap();
            out.iter().map(|f| if let Effect::Changed { conv: CONV, id } = f { id[0] } else { panic!("{f:?}") }).collect()
        };
        let fx = arrive_msg(&mut d, 1, ALICE, obj(ctype::TEXT, T0, b"the question".to_vec()), 1);
        assert_eq!((after(&mut d, fx), quoted(&d, 5)), (vec![5], says(true, "the question", false)), "it came");
        let fx = arrive_msg(&mut d, 2, ALICE, obj(ctype::EDIT, T0 + 1_000, edit(1, "another one")), 2);
        assert_eq!((after(&mut d, fx), quoted(&d, 5)), (vec![5], says(true, "another one", true)), "edited");
        // a reply to the reply, and one to it all
        arrive_msg(&mut d, 6, ALICE, obj(ctype::REPLY, T0 + 6_000, reply(5, "and so on")), 6);
        assert_eq!(quoted(&d, 6), says(false, "an answer", false), "its text, not what it quotes");
        let fx = arrive_msg(&mut d, 3, ALICE, obj(ctype::DELETE, T0 + 7_000, vec![1; 8]), 7);
        assert_eq!((after(&mut d, fx), quoted(&d, 5)), (vec![5], Quote::Deleted), "deleted");
        assert!(after(&mut d, vec![Effect::Changed { conv: CONV, id: [9; 8] }, Effect::Changed { conv: [1; 16], id: [1; 8] }]).is_empty(), "nothing answers that one, nor in another chat");
        // expired
        d.store.conn().execute("UPDATE message SET expires_ms = 1 WHERE message_id = ?1", [&[5u8; 8][..]]).unwrap();
        let mut fx = Vec::new();
        d.store.transaction(|tx, _| { fx = expire(tx, T0)?; Ok(()) }).unwrap();
        assert_eq!((after(&mut d, fx), quoted(&d, 6)), (vec![6], Quote::Deleted), "expired");
        // an edit shown in the place of a message that is not here
        arrive_msg(&mut d, 21, BOB, obj(ctype::REPLY, T0 + 8_000, reply(20, "to a missing one")), 21);
        let fx = arrive_msg(&mut d, 22, ALICE, obj(ctype::EDIT, T0 + 9_000, edit(20, "its edit")), 22);
        assert_eq!((after(&mut d, fx), quoted(&d, 21)), (vec![21], says(true, "its edit", true)));
        // what is not shown is not quoted
        arrive_msg(&mut d, 24, ALICE, obj(ctype::REACTION, T0 + 9_500, react(5, true, "+")), 23);
        arrive_msg(&mut d, 23, BOB, obj(ctype::REPLY, T0 + 10_000, reply(24, "to a reaction")), 24);
        assert_eq!(quoted(&d, 23), Quote::Unavailable);
    }

    /// A quote is cut at a character's end.
    #[test]
    fn a_long_quote_is_cut_between_characters() {
        for (text, want) in [("x".repeat(64), 64), ("x".repeat(65), 64), ("é".repeat(40), 64), (format!("x{}", "é".repeat(40)), 63), ("€".repeat(30), 63)] {
            let mut d = db(&format!("quote-cut-{want}-{}", text.len()));
            arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, text.clone().into_bytes()), 1);
            arrive_msg(&mut d, 2, ALICE, obj(ctype::REPLY, T0 + 1, reply(1, "r")), 2);
            assert_eq!(quoted(&d, 2), says(false, &text[..want], false));
        }
    }

    /// The owner's rule: a deleted message leaves nothing in a reply, on any device. Alice's two
    /// devices and Bob's take the same messages, in two orders; both answer Alice's message. After an
    /// edit the first text is in no store, and after the delete, or the expiry, neither text is.
    #[test]
    fn a_deleted_message_leaves_nothing_in_a_reply_on_any_device() {
        let msgs = || -> Vec<(u8, [u8; 32], Vec<u8>)> {
            vec![
                (1, ALICE, obj(ctype::TEXT, T0, b"first secret".to_vec())),
                (2, BOB, obj(ctype::REPLY, T0 + 1, reply(1, "Bob answers"))),
                (3, ALICE, obj(ctype::REPLY, T0 + 2, reply(1, "Alice answers"))),
                (4, ALICE, obj(ctype::EDIT, T0 + 3, edit(1, "second secret"))),
                (5, BOB, obj(ctype::REPLY, T0 + 4, reply(1, "Bob again"))),
            ]
        };
        for (_, _, b) in msgs().iter().filter(|m| ContentObject::decode(&m.2).unwrap().ctype == ctype::REPLY) {
            assert!(!b.windows(6).any(|w| w == b"secret"), "a reply on the wire");
        }
        for (device, order) in [("e", [0usize, 1, 2, 3, 4]), ("n", [4, 3, 2, 1, 0]), ("b", [1, 0, 4, 2, 3])] {
            for expires in [false, true] {
                let mut d = db(&format!("quote-gone-{device}-{expires}"));
                for k in order {
                    let (id, s, body) = msgs().swap_remove(k);
                    arrive_msg(&mut d, id, s, body, k as i64);
                }
                assert!(found_in(d.store.conn(), "first secret").is_empty(), "{device}: the text before the edit");
                assert!(!found_in(d.store.conn(), "second secret").is_empty(), "control");
                assert_eq!((quoted(&d, 2), quoted(&d, 5)), (says(true, "second secret", true), says(true, "second secret", true)));
                if expires {
                    d.store.conn().execute("UPDATE message SET expires_ms = 1 WHERE message_id = ?1", [&[1u8; 8][..]]).unwrap();
                    d.store.transaction(|tx, _| expire(tx, T0).map(|_| ())).unwrap();
                } else {
                    arrive_msg(&mut d, 6, ALICE, obj(ctype::DELETE, T0 + 5, vec![1; 8]), 6);
                }
                assert_eq!(found_in(d.store.conn(), "secret"), Vec::<String>::new(), "{device}, expired: {expires}");
                for r in [2, 3, 5] {
                    assert_eq!(quoted(&d, r), Quote::Deleted);
                    assert!(rendered(&d, r).text.contains("answers") || rendered(&d, r).text.contains("again"), "the reply itself stays");
                }
            }
        }
    }

    /// An edited reply still answers the same message, and has no text of it either.
    #[test]
    fn an_edited_reply_answers_the_same_message() {
        let mut d = db("quote-edit-reply");
        arrive_msg(&mut d, 1, ALICE, obj(ctype::TEXT, T0, b"question".to_vec()), 1);
        arrive_msg(&mut d, 2, BOB, obj(ctype::REPLY, T0 + 1, reply(1, "yes")), 2);
        arrive_msg(&mut d, 3, BOB, obj(ctype::EDIT, T0 + 2, edit(2, "no")), 3);
        let i = rendered(&d, 2);
        assert_eq!((i.text.as_str(), i.edited, i.reply_to), ("no", true, Some(ReplyTo { id: MessageId([1; 8]), quote: says(true, "question", false) })));
        let body: Vec<u8> = d.store.conn().query_row("SELECT body FROM message WHERE message_id = ?1", [&[2u8; 8][..]], |r| r.get(0)).unwrap();
        assert_eq!(ContentObject::decode(&body).unwrap().payload, reply(1, "no"));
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

    fn receipt(ids: &[u8]) -> Vec<u8> {
        let mut p = vec![ids.len() as u8];
        for i in ids {
            p.extend_from_slice(&[*i; 8]);
        }
        p
    }

    fn kept(d: &Db) -> Vec<(Vec<u8>, i64)> {
        let mut st = d.store.conn().prepare("SELECT target, kind FROM pending_receipt ORDER BY target, kind").unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|x| x.unwrap()).collect()
    }

    fn times(d: &Db, id: u8) -> (Option<i64>, Option<i64>) {
        d.store.conn().query_row("SELECT read_ms, expires_ms FROM message WHERE message_id = ?1", [&[id; 8][..]], |r| Ok((r.get(0)?, r.get(1)?))).unwrap()
    }

    /// The contact's receipts for own messages that are not here yet are kept until they are, and
    /// then used once. With read receipts off a `READ` is not kept, nor used if they went off since.
    #[test]
    fn a_receipt_that_comes_before_its_message_is_kept() {
        let mut d = db("early-receipt");
        arrive_msg(&mut d, 20, BOB, obj(ctype::DELIVERED, T0 + 5, receipt(&[1, 2, 3])), 5);
        arrive_msg(&mut d, 21, BOB, obj(ctype::READ, T0 + 6, receipt(&[1, 3])), 6);
        arrive_rr(&mut d, 22, BOB, obj(ctype::READ, T0 + 7, receipt(&[2])), 7, false);
        assert_eq!(kept(&d), vec![(vec![1; 8], 2), (vec![1; 8], 3), (vec![2; 8], 2), (vec![3; 8], 2), (vec![3; 8], 3)]);
        let state = |d: &Db, id: u8| item(d.store.conn(), &CONV, &[id; 8], &ALICE).unwrap().unwrap().state;
        let fx = arrive_msg(&mut d, 1, ALICE, obj(ctype::TEXT, T0, b"a".to_vec()), 1);
        assert_eq!(state(&d, 1), Some(Delivery::Read));
        assert!(fx.contains(&Effect::State { conv: CONV, id: [1; 8], state: Delivery::Read }), "{fx:?}");
        arrive_msg(&mut d, 2, ALICE, obj(ctype::TEXT, T0 + 1, b"b".to_vec()), 2);
        assert_eq!(state(&d, 2), Some(Delivery::Delivered));
        arrive_rr(&mut d, 3, ALICE, obj(ctype::TEXT, T0 + 2, b"c".to_vec()), 3, false);
        assert_eq!(state(&d, 3), Some(Delivery::Delivered), "receipts went off meanwhile");
        assert!(kept(&d).is_empty());
        // one for a message that is here is not kept, whoever wrote it
        arrive_msg(&mut d, 4, BOB, obj(ctype::TEXT, T0 + 3, b"d".to_vec()), 4);
        arrive_msg(&mut d, 23, BOB, obj(ctype::DELIVERED, T0 + 8, receipt(&[1, 4])), 8);
        assert!(kept(&d).is_empty());
        // a contact cannot say that a message of its own was read here
        arrive_msg(&mut d, 24, BOB, obj(ctype::READ, T0 + 9, receipt(&[4, 5])), 9);
        arrive_msg(&mut d, 5, BOB, obj(ctype::TEXT, T0 + 4, b"e".to_vec()), 10);
        assert_eq!((times(&d, 4).0, times(&d, 5).0), (None, None));
    }

    /// The contact fills its share of the kept receipts, and an own device's still has its own.
    #[test]
    fn a_contact_cannot_push_out_what_an_own_device_read() {
        let mut d = db("receipt-bound");
        let max = hp_wire::consts::PENDING_EDITS_MAX as usize;
        d.store
            .transaction(|tx, _| {
                for k in 0..max as u64 + 20 {
                    keep_receipt(tx, &CONV, &(k + 1_000).to_be_bytes(), KEPT_DELIVERED, 1)?;
                }
                read_elsewhere(tx, &CONV, &ALICE, &[[7; 8]], T0, T0).map(|_| ())
            })
            .unwrap();
        let n = |k: &str| -> i64 { d.store.conn().query_row(&format!("SELECT count(*) FROM pending_receipt WHERE kind {k}"), [], |r| r.get(0)).unwrap() };
        assert_eq!((n("< 4"), n("= 4")), (max as i64, 1));
    }

    /// What an own other device read is read here, at that time and with receipts off too: a
    /// disappearing message counts from then. Before its message, or its timer, came as well.
    #[test]
    fn what_an_own_device_read_is_read_here() {
        let hour = 3_600_000i64;
        let mut d = db("own-read");
        arrive_msg(&mut d, 1, BOB, obj(ctype::TEXT, T0, b"before the timer".to_vec()), 1);
        arrive_msg(&mut d, 2, ALICE, obj(ctype::TEXT, T0 + 1, b"own".to_vec()), 2);
        let mut fx = Vec::new();
        d.store.transaction(|tx, _| { fx = read_elsewhere(tx, &CONV, &ALICE, &[[1; 8], [2; 8]], T0 + 100, T0 + 200)?; Ok(()) }).unwrap();
        assert_eq!(fx, vec![Effect::Changed { conv: CONV, id: [1; 8] }], "the contact's only");
        assert_eq!((times(&d, 1), times(&d, 2).0), ((Some(T0 as i64 + 100), None), None));
        assert!(kept(&d).is_empty());
        arrive_msg(&mut d, 3, BOB, timer(T0 + 1_000, 3_600), 3);
        arrive_msg(&mut d, 4, BOB, obj(ctype::TEXT, T0 + 2_000, b"timed".to_vec()), 4);
        // by the `READ` that everyone gets, receipts off here; its clock runs ahead
        arrive_rr(&mut d, 5, ALICE, obj(ctype::READ, T0 + 3_000, receipt(&[4, 6])), 5, false);
        assert_eq!(times(&d, 4), (Some(T0 as i64 + 3_000), Some(T0 as i64 + 3_000 + hour)));
        assert_eq!(kept(&d), vec![(vec![6; 8], 4)]);
        // (the helper's clock is the message's `sent_ms`, and a reading is never later than now)
        arrive_msg(&mut d, 6, BOB, obj(ctype::TEXT, T0 + 3_000, b"late".to_vec()), 6);
        assert_eq!(times(&d, 6), (Some(T0 as i64 + 3_000), Some(T0 as i64 + 3_000 + hour)), "read before it came");
        assert!(kept(&d).is_empty());
        // read again, later: the first time stands
        d.store.transaction(|tx, _| read_elsewhere(tx, &CONV, &ALICE, &[[4; 8]], T0 + 9_000, T0 + 9_000).map(|_| ())).unwrap();
        assert_eq!(times(&d, 4).0, Some(T0 as i64 + 3_000));
        // a clock that runs ahead does not put the reading in the future
        arrive_msg(&mut d, 7, BOB, obj(ctype::TEXT, T0 + 4_000, b"x".to_vec()), 7);
        d.store.transaction(|tx, _| read_elsewhere(tx, &CONV, &ALICE, &[[7; 8]], T0 + 99_000, T0 + 5_000).map(|_| ())).unwrap();
        assert_eq!(times(&d, 7).0, Some(T0 as i64 + 5_000));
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
