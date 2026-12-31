//! M5a §4.3 (step 8; orch's rulings on issue #1, 7973979922 and 7976020374): what was sealed for an
//! own other device and can't go as it is any more is **sent again, sealed anew**.
//!
//! No bytes that a carrier can read ever go under two different tags: equal bytes under an old and
//! a new tag would show a carrier that both belong to one device, and whoever knows the old key (a
//! blocked contact) would know the new tag by it. So the envelopes that were built under an own
//! set the device has left are never built again under the new one. Each `outbox` row for an own
//! device says what its send carries ([`OwnRef`], column `own_ref`: a reference, never content).
//! [`reseal`] drops the rows and, in the same transaction, notes what they carried: a sync op back in
//! `sync_pending`, anything else in `own_again`. The node sends those once the device is up to
//! date, and the commit that writes the new rows clears them. A message keeps its id, so a device
//! that also got the old envelopes takes no second one.

use hp_store::sql::{params, Connection, Transaction};
use hp_wire::consts::{ACCOUNT_ID_LEN, BUNDLE_MAX_LIFETIME_MAILBOX, DEVICE_ID_LEN, MAX_SKIPPED_KEYS};
use hp_wire::session::Envelope;

use crate::error::Result;

type Dev = [u8; DEVICE_ID_LEN];
type SqlResult<T> = core::result::Result<T, hp_store::sql::Error>;

/// What a send to one own other device carries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OwnRef {
    /// A new session, before anything else goes to the device.
    Setup,
    /// This device's own message `id` in the conversation with contact `conv`.
    Message { conv: [u8; 32], id: [u8; 8] },
    /// Message `id` that contact `conv` sent, forwarded (rule A, §4.5).
    Forward { conv: [u8; 32], id: [u8; 8] },
    /// The sync op at `key` (`syncstore::key_of`): the newest one there goes, as with any waiting op.
    Op { kind: u8, key: Vec<u8> },
    /// An offer of ids or a gap request (`ctype`) about contact `conv`'s conversation.
    Ids { ctype: u8, conv: [u8; 32], ids: Vec<[u8; 8]> },
    /// The own manifest and the prekey records of its devices, as they stand when they go.
    Records,
    /// A digest or a list of the repair (§4.4): a new round takes its place.
    Round,
    /// A pair key, or its confirmation (§4.6): the maker sends what isn't confirmed again.
    PairKey,
}

impl OwnRef {
    pub fn encode(&self) -> Vec<u8> {
        match self {
            OwnRef::Setup => vec![1],
            OwnRef::Message { conv, id } => [&[2][..], conv, id].concat(),
            OwnRef::Forward { conv, id } => [&[3][..], conv, id].concat(),
            OwnRef::Op { kind, key } => [&[4, *kind][..], key].concat(),
            OwnRef::Ids { ctype, conv, ids } => [&[5, *ctype][..], conv, &ids.concat()].concat(),
            OwnRef::Records => vec![6],
            OwnRef::Round => vec![7],
            OwnRef::PairKey => vec![8],
        }
    }

    pub fn decode(b: &[u8]) -> Option<OwnRef> {
        let (t, rest) = b.split_first()?;
        let message = || Some((rest.get(..32)?.try_into().ok()?, rest.get(32..)?.try_into().ok()?));
        Some(match t {
            1 if rest.is_empty() => OwnRef::Setup,
            2 => message().map(|(conv, id)| OwnRef::Message { conv, id })?,
            3 => message().map(|(conv, id)| OwnRef::Forward { conv, id })?,
            4 => rest.split_first().map(|(k, key)| OwnRef::Op { kind: *k, key: key.to_vec() })?,
            5 => {
                let (ctype, rest) = rest.split_first()?;
                let ids = rest.get(32..)?.chunks(8).map(|c| c.try_into().ok()).collect::<Option<Vec<[u8; 8]>>>()?;
                OwnRef::Ids { ctype: *ctype, conv: rest.get(..32)?.try_into().ok()?, ids }
            }
            6 if rest.is_empty() => OwnRef::Records,
            7 if rest.is_empty() => OwnRef::Round,
            8 if rest.is_empty() => OwnRef::PairKey,
            _ => return None,
        })
    }
}

/// Outbox rows that were dropped: by [`reseal`], or for an account that was blocked.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dropped {
    /// The outbox rows, those not built yet included (one may be building now).
    pub rows: Vec<i64>,
    /// Their bundles.
    pub bundles: Vec<[u8; 16]>,
}

/// How many session messages a receiver may miss before a new session is set up: half of what it
/// can skip (`MAX_SKIPPED_KEYS`), so that others lost on their way leave room.
const NEW_SESSION_AFTER: usize = MAX_SKIPPED_KEYS as usize / 2;

/// Drops every outbox row for own device `device` (but those of kind `keep`: the `AksUpdate`s
/// under an old key, replaced by their own rule) and notes what they carried, to go again until the
/// mailbox lifetime from now ends. `setup`: in a new session. So also when more session messages
/// were dropped than the receiver could safely skip.
pub fn reseal(tx: &Transaction<'_>, own: &[u8; ACCOUNT_ID_LEN], device: &Dev, keep: u8, setup: bool, now_ms: u64) -> Result<Dropped> {
    type Row = (i64, Option<Vec<u8>>, Option<Vec<u8>>, Vec<u8>);
    let rows: Vec<Row> = {
        let mut st = tx.prepare("SELECT out_id, bundle_id, own_ref, envelope FROM outbox WHERE to_account = ?1 AND to_device = ?2 AND kind != ?3 ORDER BY out_id")?;
        let it = st.query_map(params![&own[..], &device[..], keep], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let until = now_ms.saturating_add(BUNDLE_MAX_LIFETIME_MAILBOX.as_millis() as u64).min(i64::MAX as u64) as i64;
    let note = |r: &OwnRef| tx.execute("INSERT OR IGNORE INTO own_again (to_device, own_ref, until_ms) VALUES (?1, ?2, ?3)", params![&device[..], r.encode(), until]);
    let missed = rows.iter().filter(|r| matches!(Envelope::decode(&r.3), Ok(Envelope::Ratchet(_)))).count();
    if setup || missed > NEW_SESSION_AFTER {
        note(&OwnRef::Setup)?;
    }
    let mut out = Dropped::default();
    for (row, bundle, carried, _) in rows {
        match carried.as_deref().and_then(OwnRef::decode) {
            Some(OwnRef::Op { kind, key }) => {
                tx.execute("INSERT OR IGNORE INTO sync_pending (to_device, kind, key) VALUES (?1, ?2, ?3)", params![&device[..], kind, key])?;
            }
            Some(r) => {
                note(&r)?;
            }
            // a session's setup: the session the rest goes in has an answer, or is a new one
            None => {}
        }
        tx.execute("DELETE FROM outbox WHERE out_id = ?1", [row])?;
        out.rows.push(row);
        out.bundles.extend(bundle.and_then(|b| <[u8; 16]>::try_from(b.as_slice()).ok()));
    }
    Ok(out)
}

/// What a send to own device `device` carried goes to it again, sealed anew: its rows went with no ack.
/// For a device that leaves the account (M5a §3.4), which no repair can ask later; so only what a
/// repair would bring: an op, a message, a forward.
pub fn again(tx: &Transaction<'_>, device: &Dev, carried: &[u8], now_ms: u64) -> SqlResult<()> {
    let until = now_ms.saturating_add(BUNDLE_MAX_LIFETIME_MAILBOX.as_millis() as u64).min(i64::MAX as u64) as i64;
    match OwnRef::decode(carried) {
        Some(OwnRef::Op { kind, key }) => tx.execute("INSERT OR IGNORE INTO sync_pending (to_device, kind, key) VALUES (?1, ?2, ?3)", params![&device[..], kind, key])?,
        Some(OwnRef::Message { .. } | OwnRef::Forward { .. }) => tx.execute("INSERT OR IGNORE INTO own_again (to_device, own_ref, until_ms) VALUES (?1, ?2, ?3)", params![&device[..], carried, until])?,
        _ => 0,
    };
    Ok(())
}

/// One thing to send again.
#[derive(Clone, Debug)]
pub struct Again {
    pub id: i64,
    pub device: Dev,
    pub what: OwnRef,
}

/// What goes again now, each device's in the order it was sent, at most `limit`: nothing but a new
/// session to a device that is behind the own set (`aks_lag`), since nothing else reaches it, nor to
/// one that `session` says there is none with. So a device whose rows wait takes no other's place.
pub fn due(conn: &Connection, now_ms: u64, session: impl Fn(&Dev) -> bool, limit: usize) -> Result<Vec<Again>> {
    let now = now_ms.min(i64::MAX as u64) as i64;
    let devices: Vec<(Vec<u8>, bool)> = {
        let mut st = conn.prepare_cached("SELECT DISTINCT to_device, to_device IN (SELECT device_id FROM own_aks_lag) FROM own_again ORDER BY to_device")?;
        let it = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let mut st = conn.prepare_cached("SELECT id, own_ref FROM own_again WHERE to_device = ?1 AND until_ms >= ?2 AND (?3 OR own_ref = ?4) ORDER BY id LIMIT ?5")?;
    let mut out = Vec::new();
    for (d, behind) in devices {
        let Ok(device) = Dev::try_from(d.as_slice()) else { continue };
        let all = !behind && session(&device);
        let rows: Vec<(i64, Vec<u8>)> = st.query_map(params![d, now, all, OwnRef::Setup.encode(), (limit - out.len()) as i64], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<core::result::Result<_, _>>()?;
        out.extend(rows.into_iter().filter_map(|(id, r)| Some(Again { id, device, what: OwnRef::decode(&r)? })));
    }
    Ok(out)
}

/// In the commit that writes their outbox rows: what went (or can never go) leaves.
pub fn clear(tx: &Transaction<'_>, sent: &[i64]) -> SqlResult<()> {
    for id in sent {
        tx.execute("DELETE FROM own_again WHERE id = ?1", [id])?;
    }
    Ok(())
}

/// Upkeep: what never went in its time.
pub fn expire(tx: &Transaction<'_>, now_ms: u64) -> SqlResult<()> {
    tx.execute("DELETE FROM own_again WHERE until_ms < ?1", [now_ms.min(i64::MAX as u64) as i64])?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reference_reads_back_and_nothing_else_does() {
        let all = [
            OwnRef::Setup,
            OwnRef::Message { conv: [1; 32], id: [2; 8] },
            OwnRef::Forward { conv: [3; 32], id: [4; 8] },
            OwnRef::Op { kind: 7, key: vec![5; 32] },
            OwnRef::Op { kind: 15, key: vec![0] },
            OwnRef::Ids { ctype: 0x1B, conv: [6; 32], ids: vec![[7; 8], [8; 8]] },
            OwnRef::Records,
            OwnRef::Round,
            OwnRef::PairKey,
        ];
        for r in &all {
            assert_eq!(OwnRef::decode(&r.encode()).as_ref(), Some(r));
        }
        for bad in [&[][..], &[0], &[1, 0], &[2, 1, 1], &[4], &[5, 1, 2], &[6, 6], &[8, 0], &[9]] {
            assert_eq!(OwnRef::decode(bad), None, "{bad:?}");
        }
        assert_eq!(OwnRef::decode(&[&[5, 0x1B][..], &[6; 32], &[7; 9]].concat()), None, "an id cut short");
    }
}
