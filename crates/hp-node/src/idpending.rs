//! M5a §7.7 `identity_pending` (the PC agent's review point B1, orch's rulings): a received
//! identity object between the main commit and the identity op that applies it, and the sends
//! an applied op made until the main commit that writes them.
//!
//! The main commit stores a bundle's envelope as seen; a received `MANIFEST`, `PREKEY` or
//! `ADDRESS_KEY_SET` (a contact's, or an own other device's), a contact request or a peer's
//! acknowledgement was applied only afterwards, in the identity op's own transaction. A stop in
//! between lost it for good: the bundle comes again but is a duplicate. Now the same main commit
//! writes the object here, and the op deletes its row in the transaction that applies it.
//! Rows left at a start are applied before anything else. Applying a row twice changes nothing:
//! the versions decide (a manifest not newer is a duplicate, a record not newer is not stored, a
//! set repeated from the same device is ignored, a request seen is answered by its stored
//! acknowledgement, an acknowledged join is past state 2).
//!
//! An op that sends something (orch's ruling 7812318125) does not delete its row: the transaction
//! that applies it sets `sends` instead, and the next main commit, which writes those sends to
//! the outbox, deletes the row. A stop in between leaves the row, and the next start makes the
//! sends again: once in effect, since none of them left before that commit.
//!
//! The user's own acceptance of a request on a reusable link (`AnswerRequest`; orch's ruling
//! 7985128225) waits here too: the transaction that accepts it writes its row with the sends
//! already marked, since nothing is left to apply.
//!
//! A contact's mailbox object (`MAILBOX_ASK`, `MAILBOX_ANSWER`, `MAILBOX_RELEASE`; orch, issue #1,
//! 8005355588, point 3) waits here like the others. What it makes this account send (an answer, a
//! new choice's asks and releases) cannot be read again from what the store then holds, so the
//! transaction that applies it deletes its row and writes one for each such object
//! (`OP_MAILBOX_SEND`), which goes in the main commit that writes the send. A start makes such a
//! send again only while it still says what the store holds (`duty::still_said`).
//!
//! An op that stops the process would do so at every start (the stand-in, issue #1, 8116426101): a start
//! counts the try in the op's row before it runs it, and gives a row up that has had its
//! `IDENTITY_OP_STARTS`. What the storage refuses is no try.
//!
//! The object is sealed under the column key, as key rows are: an address key set carries keys.
//! The row key binds the cleartext columns, so a payload cannot be moved to another op, peer,
//! type or sender. Nothing here logs.

use hp_store::sql::{params, Connection, OptionalExtension, Transaction};
use hp_store::{ColumnSealer, Store};
use hp_wire::session::ctype;
use rand_core::CryptoRng;
use zeroize::Zeroizing;

const TABLE: &str = "identity_pending";
const COLUMN: &str = "payload_sealed";

/// The `op` column: what a row holds.
pub(crate) const OP_CONTROL: u8 = 0;
/// A contact request (its peer is zeros: the requester is a claim inside it).
pub(crate) const OP_REQUEST: u8 = 1;
/// A peer's acknowledgement of this device's request (no payload).
pub(crate) const OP_PEER_ACK: u8 = 2;
/// A request on a reusable link that the user accepted (its peer is zeros, as for `OP_REQUEST`);
/// the payload is the `session_id` (16). Written by the acceptance itself, with its sends marked.
pub(crate) const OP_ANSWER: u8 = 3;

/// A contact's mailbox object; the payload is `u64_be(sent_ms) ‖ object`, the send time never later
/// than when it came here.
pub(crate) const OP_MAILBOX: u8 = 4;
/// A mailbox object that this account owes the peer, made by an `OP_MAILBOX`; always with
/// `SEND_OBJECT`.
pub(crate) const OP_MAILBOX_SEND: u8 = 5;

/// A contact's `ReintroNotice` (M5a §6.3 case e): `u64_be(came_ms) ‖ ReintroNoticePlain`. Its row
/// stays while its object is still to be fetched, over any number of starts.
pub(crate) const OP_NOTICE: u8 = 6;

/// The `sends` column, set by the transaction that applies the op: the own identity to the peer.
pub(crate) const SEND_IDENTITY: u8 = 1;
/// The first messages queued for the peer (the joiner's `join_queue`).
pub(crate) const SEND_JOIN_QUEUE: u8 = 2;
/// The acknowledgement of an accepted request (with the request's route and session).
pub(crate) const SEND_ACK: u8 = 4;
/// The row's own object (`OP_MAILBOX_SEND`).
pub(crate) const SEND_OBJECT: u8 = 8;

/// Whether a received control object of type `ct` waits here: the types an identity op applies.
pub(crate) fn waits(ct: u8) -> bool {
    matches!(ct, ctype::MANIFEST | ctype::PREKEY | ctype::ADDRESS_KEY_SET)
}

/// Whether `ct` is a mailbox object (`OP_MAILBOX`, `OP_MAILBOX_SEND`).
fn mailbox(ct: u8) -> bool {
    matches!(ct, ctype::MAILBOX_ASK | ctype::MAILBOX_ANSWER | ctype::MAILBOX_RELEASE)
}

/// `u64_be(id) ‖ u8(op) ‖ peer ‖ u8(ctype) ‖ from_device` (if set).
fn row_key(id: i64, op: u8, peer: &[u8; 32], ct: u8, from: Option<&[u8; 16]>) -> Vec<u8> {
    let mut k = Vec::with_capacity(8 + 1 + 32 + 1 + 16);
    k.extend_from_slice(&(id as u64).to_be_bytes());
    k.push(op);
    k.extend_from_slice(peer);
    k.push(ct);
    if let Some(d) = from {
        k.extend_from_slice(d);
    }
    k
}

/// A row for the next main commit, sealed before it: the commit's closure has no randomness.
pub(crate) struct NewRow {
    id: i64,
    op: u8,
    peer: [u8; 32],
    ct: u8,
    from: Option<[u8; 16]>,
    sealed: Vec<u8>,
}

impl NewRow {
    pub(crate) fn id(&self) -> i64 {
        self.id
    }
}

/// The id after the highest one held (ids keep the order in which the objects arrived).
pub(crate) fn next_id(store: &Store) -> hp_store::Result<i64> {
    next_id_conn(store.conn())
}

fn next_id_conn(conn: &Connection) -> hp_store::Result<i64> {
    let max: Option<i64> = conn.query_row("SELECT max(id) FROM identity_pending", [], |r| r.get(0)).optional()?.flatten();
    Ok(max.unwrap_or(0).saturating_add(1))
}

/// `ct` is 0 and `from` none for a request or an acknowledgement; `from` is none for a mailbox object.
#[allow(clippy::too_many_arguments)]
pub(crate) fn seal(store: &Store, rng: &mut dyn CryptoRng, id: i64, op: u8, peer: &[u8; 32], ct: u8, from: Option<[u8; 16]>, payload: &[u8]) -> hp_store::Result<NewRow> {
    seal_with(store.sealer(), rng, id, op, peer, ct, from, payload)
}

#[allow(clippy::too_many_arguments)]
fn seal_with(sealer: &ColumnSealer, rng: &mut dyn CryptoRng, id: i64, op: u8, peer: &[u8; 32], ct: u8, from: Option<[u8; 16]>, payload: &[u8]) -> hp_store::Result<NewRow> {
    let sealed = sealer.seal(rng, TABLE, COLUMN, &row_key(id, op, peer, ct, from.as_ref()), payload)?;
    Ok(NewRow { id, op, peer: *peer, ct, from, sealed })
}

/// Written by the main commit, with the session state that marks the object's envelope seen.
pub(crate) fn insert(tx: &Transaction<'_>, r: &NewRow) -> Result<(), hp_store::sql::Error> {
    tx.execute(
        "INSERT INTO identity_pending (id, op, peer, ctype, from_device, payload_sealed) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![r.id, i64::from(r.op), &r.peer[..], i64::from(r.ct), r.from.as_ref().map(|d| &d[..]), &r.sealed],
    )?;
    Ok(())
}

/// Set in the transaction that applies an op that sends something: the row stays until the
/// main commit that writes the sends (`delete`, there).
pub(crate) fn mark(tx: &Transaction<'_>, id: i64, sends: u8) -> Result<(), hp_store::sql::Error> {
    tx.execute("UPDATE identity_pending SET sends = sends | ?1 WHERE id = ?2", params![i64::from(sends), id])?;
    Ok(())
}

/// Deleted in the transaction that applies the object (or, when it changes nothing, in one of
/// its own).
pub(crate) fn delete(tx: &Transaction<'_>, id: i64) -> Result<(), hp_store::sql::Error> {
    tx.execute("DELETE FROM identity_pending WHERE id = ?1", [id])?;
    Ok(())
}

/// Before a start runs the op of row `id`: the try counts, also if the op stops the process.
pub(crate) fn count_try(store: &mut Store, id: i64) -> hp_store::Result<()> {
    store.transaction(|tx, _| Ok(tx.execute("UPDATE identity_pending SET tries = tries + 1 WHERE id = ?1", [id]).map(|_| ())?))
}

/// The storage refused the op, so that was no try.
pub(crate) fn uncount_try(store: &mut Store, id: i64) -> hp_store::Result<()> {
    store.transaction(|tx, _| Ok(tx.execute("UPDATE identity_pending SET tries = max(tries, 1) - 1 WHERE id = ?1", [id]).map(|_| ())?))
}

/// The payload of an `OP_MAILBOX` row.
pub(crate) fn mailbox_payload(sent_ms: u64, object: &[u8]) -> Zeroizing<Vec<u8>> {
    let mut p = Zeroizing::new(Vec::with_capacity(8 + object.len()));
    p.extend_from_slice(&sent_ms.to_be_bytes());
    p.extend_from_slice(object);
    p
}

/// `(sent_ms, object)` of an `OP_MAILBOX` row.
pub(crate) fn mailbox_parts(payload: &[u8]) -> Option<(u64, Zeroizing<Vec<u8>>)> {
    let (sent, object) = payload.split_first_chunk::<8>()?;
    Some((u64::from_be_bytes(*sent), Zeroizing::new(object.to_vec())))
}

/// In the transaction that applies mailbox object `id` of `peer`: its row goes, and one is written
/// for each object it makes this account send, `(to, type, object)`. Returns their ids. An older
/// mailbox object of `peer` that still waits had its turn before this one and could not even be
/// ended (a storage error); it goes too, or a later start would undo this one with it.
pub(crate) fn end_mailbox<'a>(tx: &Transaction<'_>, sealer: &ColumnSealer, rng: &mut dyn CryptoRng, id: i64, peer: &[u8; 32], owed: impl Iterator<Item = (&'a [u8; 32], u8, &'a [u8])>) -> hp_store::Result<Vec<i64>> {
    tx.execute("DELETE FROM identity_pending WHERE id = ?1 OR (op = ?2 AND peer = ?3 AND id < ?1)", params![id, i64::from(OP_MAILBOX), &peer[..]])?;
    let mut ids = Vec::new();
    for (to, ct, object) in owed {
        let next = next_id_conn(tx)?;
        insert(tx, &seal_with(sealer, rng, next, OP_MAILBOX_SEND, to, ct, None, object)?)?;
        mark(tx, next, SEND_OBJECT)?;
        ids.push(next);
    }
    Ok(ids)
}

/// One waiting object, opened.
pub(crate) struct Waiting {
    pub id: i64,
    pub op: u8,
    pub peer: [u8; 32],
    pub ct: u8,
    pub from: Option<[u8; 16]>,
    pub payload: Zeroizing<Vec<u8>>,
    /// 0: the op waits; otherwise it was applied and these sends wait.
    pub sends: u8,
    /// How often a start has run the op, and a stop came before its end.
    pub tries: u32,
}

/// The rows left by a stop, in the order their objects arrived. A row that does not open, or
/// does not parse, can never be applied: it is deleted.
pub(crate) fn load(store: &mut Store) -> Vec<Waiting> {
    type Raw = (i64, i64, Vec<u8>, i64, Option<Vec<u8>>, Vec<u8>, i64, i64);
    let raw: Vec<Raw> = store
        .conn()
        .prepare("SELECT id, op, peer, ctype, from_device, payload_sealed, sends, tries FROM identity_pending ORDER BY id")
        .and_then(|mut st| st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))).map(|it| it.flatten().collect()))
        .unwrap_or_default();
    let mut out = Vec::with_capacity(raw.len());
    let mut bad = Vec::new();
    for (id, op, peer, ct, from, sealed, sends, tries) in raw {
        let op = u8::try_from(op).ok().filter(|o| matches!(*o, OP_CONTROL | OP_REQUEST | OP_PEER_ACK | OP_ANSWER | OP_MAILBOX | OP_MAILBOX_SEND | OP_NOTICE));
        let peer = <[u8; 32]>::try_from(peer.as_slice()).ok();
        let ct = u8::try_from(ct).ok().filter(|c| match op {
            Some(OP_CONTROL) => waits(*c),
            Some(OP_MAILBOX | OP_MAILBOX_SEND) => mailbox(*c),
            _ => *c == 0,
        });
        let from = match from {
            None => Some(None),
            Some(d) => <[u8; 16]>::try_from(d.as_slice()).ok().map(Some),
        };
        let sends = u8::try_from(sends).ok().filter(|s| match op {
            Some(OP_MAILBOX_SEND) => *s == SEND_OBJECT,
            Some(OP_MAILBOX | OP_NOTICE) => *s == 0,
            _ => *s <= SEND_IDENTITY | SEND_JOIN_QUEUE | SEND_ACK && (op != Some(OP_ANSWER) || *s != 0),
        });
        let (Some(op), Some(peer), Some(ct), Some(from), Some(sends)) = (op, peer, ct, from, sends) else {
            bad.push(id);
            continue;
        };
        match store.sealer().open(TABLE, COLUMN, &row_key(id, op, &peer, ct, from.as_ref()), &sealed) {
            Ok(v) => out.push(Waiting { id, op, peer, ct, from, payload: Zeroizing::new(v.expose_secret().to_vec()), sends, tries: u32::try_from(tries).unwrap_or(u32::MAX) }),
            Err(_) => bad.push(id),
        }
    }
    if !bad.is_empty() {
        let _ = store.transaction(|tx, _| {
            for id in &bad {
                delete(tx, *id)?;
            }
            Ok(())
        });
        store.note_key_deletion();
    }
    out
}
