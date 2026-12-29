//! What a history copy keeps in the store, so that it goes on after a restart of either end (M5a
//! §2.7; orch, issue #1, 8005789664): the rows of `history_out`, `history_out_conv` and
//! `history_in`, and nothing else. The drivers ([`crate::devlink`]) call it.
//!
//! **E** writes its row in the transaction of the commit point, the list of conversations once the
//! snapshot is taken, and with every ack how far each conversation is with N. That place is the
//! message's place in the copy's order (when it was received, when sent, its id) and not a number,
//! so a message deleted meanwhile moves nothing. If E stops between N's commit and its own write,
//! its place is behind N's: N gets those messages a second time and leaves them out.
//!
//! **N** writes its row before it sends `Stored`, into the store that is not in place yet, and the
//! position with every commit of the copy, in that commit. So what N says in `Resume` is exactly
//! what its store has.
//!
//! **The end.** The final ack deletes both rows. When `HISTORY_RESUME` passes, or the copy breaks,
//! or the other device is removed, the secret goes at once. E's row then stays only as long as N
//! hasn't confirmed (§2.5 step 7), and N's stays for good: it says that the history isn't whole.

use hp_identity::devhistory::{ConvLeft, ConvPlan, Unit};
use hp_identity::devlink::{ResumeKeeper, Resumable};
use hp_store::sql::{params, OptionalExtension, Transaction};
use hp_store::{Store, StoreError};
use hp_wire::consts::HISTORY_RESUME;
use hp_wire::devlink::LinkHint;
use rand_core::CryptoRng;

use crate::linkhistory::Snapshot;

type R<T> = Result<T, StoreError>;
type Dev = [u8; 16];

const OUT: &str = "history_out";
const IN: &str = "history_in";
/// `history_in`'s only row.
const IN_KEY: [u8; 1] = [1];

/// `history_out.what`.
const NO_HISTORY: i64 = 0;
const NOT_LISTED: i64 = 1;
const LISTED: i64 = 2;
const FAILED: i64 = 3;

fn arr<const N: usize>(v: &[u8], what: &'static str) -> R<[u8; N]> {
    <[u8; N]>::try_from(v).map_err(|_| StoreError::Corrupt(what))
}

/// Whether the window of a copy last heard of at `last_ms` has passed, and until when it goes on.
fn window(last_ms: i64, now: u64) -> (bool, u64) {
    let until = u64::try_from(last_ms).unwrap_or(0).min(now).saturating_add(HISTORY_RESUME.as_millis() as u64);
    (now >= until, until)
}

// ------------------------------------------------------------------------------------- E

/// E's row, in the transaction of its commit point. `secret`: [`Resumable::seal`].
pub(crate) fn out_begin(tx: &Transaction<'_>, device: &Dev, secret: &[u8], th_hs: &[u8; 32], port: u16, history: bool, now: u64) -> R<()> {
    tx.execute(
        "INSERT OR REPLACE INTO history_out (device_id, secret_sealed, th_hs, port, what, last_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        params![&device[..], secret, &th_hs[..], port, if history { NOT_LISTED } else { NO_HISTORY }, now as i64],
    )?;
    tx.execute("DELETE FROM history_out_conv WHERE device_id = ?1", [&device[..]])?;
    Ok(())
}

/// `resume_secret` as the row keeps it.
pub(crate) fn out_seal(store: &Store, of: &Resumable, device: &Dev, rng: &mut dyn CryptoRng) -> Option<Vec<u8>> {
    of.seal(store.sealer(), rng, OUT, device).ok()
}

/// The snapshot is taken: its conversations, in the copy's order. `None`: it could not be taken.
pub(crate) fn out_listed(store: &mut Store, device: &Dev, snap: Option<&Snapshot>) -> R<()> {
    store.transaction(|tx, _| {
        tx.execute("DELETE FROM history_out_conv WHERE device_id = ?1", [&device[..]])?;
        if let Some(s) = snap {
            let mut st = tx.prepare_cached("INSERT INTO history_out_conv (device_id, rank, conv_id) SELECT ?1, ?2, ?3 WHERE EXISTS (SELECT 1 FROM history_out WHERE device_id = ?1)")?;
            for (i, p) in s.plan.iter().enumerate() {
                st.execute(params![&device[..], i as i64, &p.conv_id[..]])?;
            }
        }
        tx.execute("UPDATE history_out SET what = ?2, max_rowid = ?3 WHERE device_id = ?1", params![&device[..], if snap.is_some() { LISTED } else { FAILED }, snap.map_or(0, |s| s.max_rowid)])?;
        Ok(())
    })
}

/// An ack: `units` are all with N ([`hp_identity::devhistory::HistorySender::progress`]).
pub(crate) fn out_progress(store: &mut Store, device: &Dev, snap: Option<&Snapshot>, units: &[Unit], now: u64) -> R<()> {
    store.transaction(|tx, _| {
        tx.execute("UPDATE history_out SET last_ms = ?2 WHERE device_id = ?1", params![&device[..], now as i64])?;
        let Some(s) = snap else { return Ok(()) };
        for u in units {
            match *u {
                Unit::Row { conv } => {
                    if let Some(rank) = s.rank(conv) {
                        tx.prepare_cached("UPDATE history_out_conv SET sent = ifnull(sent, 0) WHERE device_id = ?1 AND rank = ?2")?.execute(params![&device[..], rank])?;
                    }
                }
                Unit::Message { conv, index } => {
                    let (Some(rank), Some(p), Some((id, before))) = (s.rank(conv), s.plan.get(conv), s.message(conv, index)) else { continue };
                    // one that is gone gives no place: the last one stands
                    tx.prepare_cached(
                        "UPDATE history_out_conv SET sent = ?4, last_received_ms = m.received_ms, last_sent_ms = m.sent_ms, last_id = m.message_id \
                         FROM message m WHERE history_out_conv.device_id = ?1 AND history_out_conv.rank = ?2 AND m.conv_id = ?3 AND m.message_id = ?5",
                    )?
                    .execute(params![&device[..], rank, &p.conv_id[..], i64::from(before) + 1, &id[..]])?;
                }
            }
        }
        Ok(())
    })
}

/// A `ResumeHello` was answered: its nonce never is again, also after a restart.
pub(crate) fn out_seen(store: &mut Store, device: &Dev, keeper: &ResumeKeeper, now: u64) -> R<()> {
    store.transaction(|tx, _| {
        tx.execute("UPDATE history_out SET seen = ?2, last_ms = ?3 WHERE device_id = ?1", params![&device[..], keeper.seen().concat(), now as i64])?;
        Ok(())
    })
}

/// N confirmed (§2.5 step 7): the row goes with the copy's end.
pub(crate) fn out_confirmed(store: &mut Store, device: &Dev) -> R<()> {
    store.transaction(|tx, _| {
        tx.execute("UPDATE history_out SET confirmed = 1 WHERE device_id = ?1", [&device[..]])?;
        tx.execute("DELETE FROM history_out WHERE device_id = ?1 AND secret_sealed IS NULL", [&device[..]])?;
        Ok(())
    })
}

/// The copy is over: the secret goes, and the row too if N has confirmed.
pub(crate) fn out_over(store: &mut Store, device: &Dev) -> R<()> {
    store.transaction(|tx, _| {
        tx.execute("DELETE FROM history_out_conv WHERE device_id = ?1", [&device[..]])?;
        tx.execute("UPDATE history_out SET secret_sealed = NULL WHERE device_id = ?1", [&device[..]])?;
        tx.execute("DELETE FROM history_out WHERE device_id = ?1 AND confirmed = 1", [&device[..]])?;
        Ok(())
    })?;
    store.note_key_deletion();
    Ok(())
}

/// One of E's copies as a start finds it.
pub(crate) struct OutCopy {
    pub device: Dev,
    /// `None`: over, and N never confirmed.
    pub keeper: Option<ResumeKeeper>,
    /// The seed of the LAN identity that N looks for, and the port that the code named.
    pub node: Option<(hp_crypto::SecretBytes<32>, u16)>,
    /// What is left of the history, and the snapshot it is read from. `None`: there is none.
    pub left: Option<(Snapshot, Vec<ConvLeft>)>,
    pub conversations: u32,
    /// The copy ended before this start.
    pub over: bool,
    pub failed: bool,
    pub confirmed: bool,
    pub until_ms: u64,
    pub last_ms: u64,
}

/// E's copies at a start, the last linked last. `dik`: this device's key. One whose window has passed comes without its keeper.
pub(crate) fn out_load(store: &mut Store, dik: &hp_crypto::XWingSecretKey, now: u64) -> R<Vec<OutCopy>> {
    type Row = (Vec<u8>, Option<Vec<u8>>, Vec<u8>, Vec<u8>, i64, i64, i64, i64, i64);
    let (copies, relist): (Vec<OutCopy>, Vec<Dev>) = store.transaction(|tx, sealer| {
        let rows: Vec<Row> = tx
            .prepare("SELECT device_id, secret_sealed, th_hs, seen, port, what, max_rowid, confirmed, last_ms FROM history_out ORDER BY rowid")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?)))?
            .collect::<Result<_, _>>()?;
        let mut copies = Vec::new();
        let mut relist = Vec::new();
        for (d, secret, th, seen, port, what, max_rowid, confirmed, last) in rows {
            let device: Dev = arr(&d, "history_out.device_id")?;
            let (over, until_ms) = window(last, now);
            let mut c = OutCopy {
                device,
                keeper: None,
                node: None,
                left: None,
                conversations: tx.query_row("SELECT count(*) FROM history_out_conv WHERE device_id = ?1", [&d], |r| r.get(0))?,
                over: secret.is_none(),
                failed: what == FAILED,
                confirmed: confirmed == 1,
                until_ms,
                last_ms: u64::try_from(last).unwrap_or(0).min(now),
            };
            if let Some(sealed) = secret.filter(|_| !over) {
                let of = Resumable::open(sealer, OUT, &device, &sealed, arr(&th, "history_out.th_hs")?).map_err(|_| StoreError::Corrupt("history_out.secret_sealed"))?;
                c.node = Some((of.node_seed(dik), u16::try_from(port).unwrap_or(0)));
                c.keeper = Some(of.keeper(seen.as_chunks::<16>().0.to_vec()));
                c.left = match what {
                    LISTED => Some(Snapshot::left(tx, &device, max_rowid)?),
                    // E stopped before it had listed them: nothing has gone yet
                    NOT_LISTED => {
                        relist.push(device);
                        let s = Snapshot::take(tx)?;
                        c.conversations = s.plan.len() as u32;
                        let left = s.plan.iter().map(|&plan: &ConvPlan| ConvLeft { plan, sent: None }).collect();
                        Some((s, left))
                    }
                    _ => None,
                };
            }
            copies.push(c);
        }
        Ok((copies, relist))
    })?;
    for d in relist {
        let snap = copies.iter().find(|c| c.device == d).and_then(|c| c.left.as_ref()).map(|(s, _)| s);
        out_listed(store, &d, snap)?;
    }
    Ok(copies)
}

// ------------------------------------------------------------------------------------- N

/// N's row, in the store that is not in place yet, before `Stored`. `e_nodes`: E's LAN node id at
/// the link, and the one after a restart of its app.
pub(crate) fn in_begin(store: &mut Store, of: &Resumable, from: &Dev, e_nodes: &[[u8; 32]; 2], hints: &[LinkHint], now: u64, rng: &mut dyn CryptoRng) -> R<()> {
    let sealed = of.seal(store.sealer(), rng, IN, &IN_KEY).map_err(|_| StoreError::Corrupt("history_in.secret_sealed"))?;
    let hints = hints.iter().flat_map(hint_bytes).collect::<Vec<u8>>();
    store.transaction(|tx, _| {
        tx.execute(
            "INSERT INTO history_in (id, secret_sealed, th_hs, from_device, e_node, e_node_again, hints, last_ms) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![sealed, &of.th_hs()[..], &from[..], &e_nodes[0][..], &e_nodes[1][..], hints, now as i64],
        )?;
        Ok(())
    })
}

/// In a commit of the copy: everything up to `upto` is in the store with it. `last`: that was all.
pub(crate) fn in_commit(tx: &Transaction<'_>, upto: u64, conversations: u32, last: bool, now: u64) -> R<()> {
    if last {
        tx.execute("DELETE FROM history_in", [])?;
    } else {
        tx.execute("UPDATE history_in SET upto = ?1, conversations = ?2, last_ms = ?3", params![upto as i64, conversations, now as i64])?;
    }
    Ok(())
}

/// The copy ended before its end: the secret goes, and the row says so from here on.
pub(crate) fn in_incomplete(store: &mut Store) -> R<()> {
    store.transaction(|tx, _| Ok(tx.execute("UPDATE history_in SET secret_sealed = NULL", [])?))?;
    store.note_key_deletion();
    Ok(())
}

/// N's copy as a start finds it.
pub(crate) struct InCopy {
    /// `None`: it ended before its end, or its window has passed.
    pub of: Option<Resumable>,
    pub from: Dev,
    pub e_node: [u8; 32],
    pub e_node_again: [u8; 32],
    pub hints: Vec<LinkHint>,
    pub upto: u64,
    pub conversations: u32,
    pub until_ms: u64,
    pub last_ms: u64,
}

/// N's copy at a start, if it isn't whole.
pub(crate) fn in_load(store: &Store, now: u64) -> R<Option<InCopy>> {
    type Row = (Option<Vec<u8>>, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>, i64, u32, i64);
    let row: Option<Row> = store
        .conn()
        .query_row("SELECT secret_sealed, th_hs, from_device, e_node, e_node_again, hints, upto, conversations, last_ms FROM history_in", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?))
        })
        .optional()?;
    let Some((secret, th, from, e_node, e_node_again, hints, upto, conversations, last)) = row else { return Ok(None) };
    let (over, until_ms) = window(last, now);
    let of = match secret.filter(|_| !over) {
        Some(s) => Some(Resumable::open(store.sealer(), IN, &IN_KEY, &s, arr(&th, "history_in.th_hs")?).map_err(|_| StoreError::Corrupt("history_in.secret_sealed"))?),
        None => None,
    };
    Ok(Some(InCopy {
        of,
        from: arr(&from, "history_in.from_device")?,
        e_node: arr(&e_node, "history_in.e_node")?,
        e_node_again: arr(&e_node_again, "history_in.e_node_again")?,
        hints: hints_from(&hints),
        upto: u64::try_from(upto).map_err(|_| StoreError::Corrupt("history_in.upto"))?,
        conversations,
        until_ms,
        last_ms: u64::try_from(last).unwrap_or(0).min(now),
    }))
}

/// The contacts whose conversations a copy has written to.
pub(crate) fn in_copied(store: &Store) -> R<Vec<[u8; 32]>> {
    let mut st = store.conn().prepare("SELECT c.peer_account_id FROM conversation c WHERE EXISTS (SELECT 1 FROM message m WHERE m.conv_id = c.conv_id AND m.copied > 0)")?;
    let v = st.query_map([], |r| r.get::<_, Option<Vec<u8>>>(0))?.collect::<Result<Vec<_>, _>>()?;
    Ok(v.iter().flatten().filter_map(|a| <[u8; 32]>::try_from(a.as_slice()).ok()).collect())
}

/// `family (4 or 6) ‖ address ‖ port`.
fn hint_bytes(h: &LinkHint) -> Vec<u8> {
    match h {
        LinkHint::V4 { addr, port } => [&[4], &addr[..], &port.to_be_bytes()].concat(),
        LinkHint::V6 { addr, port } => [&[6], &addr[..], &port.to_be_bytes()].concat(),
    }
}

fn hints_from(mut b: &[u8]) -> Vec<LinkHint> {
    let mut v = Vec::new();
    while let Some((family, rest)) = b.split_first() {
        let h = match family {
            4 => rest.split_first_chunk::<4>().and_then(|(addr, r)| r.split_first_chunk::<2>().map(|(p, r)| (LinkHint::V4 { addr: *addr, port: u16::from_be_bytes(*p) }, r))),
            6 => rest.split_first_chunk::<16>().and_then(|(addr, r)| r.split_first_chunk::<2>().map(|(p, r)| (LinkHint::V6 { addr: *addr, port: u16::from_be_bytes(*p) }, r))),
            _ => None,
        };
        let Some((h, r)) = h else { break };
        v.push(h);
        b = r;
    }
    v
}
