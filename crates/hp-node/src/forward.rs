//! M5a §4.5 (step 6b): messages that reach only one own device.
//!
//! **Rule A** (the existing device E, while a new own device N is linked): from E's commit point
//! (the manifest with N published) until a contact device acknowledges that manifest, E forwards
//! to N each message it gets from that device, as a `forward` device message naming the contact
//! and its device, so N holds it under the contact's own id. The acknowledgement is the device's
//! routing ack of the `MANIFEST` object, or a message of it that descends from that object (the
//! device held the manifest when it wrote, so it wrote to N as well). For
//! `BUNDLE_MAX_LIFETIME_MAILBOX` after the ack, E keeps the ids it gets from that contact's
//! devices and offers them to N (`HAVE_IDS`, all of them in one round a day per conversation); N
//! asks back for what it lacks (`GAP_REQUEST`), and E forwards those. A device that never
//! acknowledges is forwarded for `SYNC_TOMBSTONE` (orch, 2026-12-16).
//! Both windows count upkeep days, not the time since a stored date: at most one a day, so
//! neither a clock that runs fast for a while nor a link made under a slow clock ends them early
//! (B7, 7801677280).
//!
//! **Rule B** (a contact): when a contact's newer manifest drops a device, this device sends its
//! own messages in that conversation that no device of that account acknowledged again, unchanged
//! (same ids), to the devices of the new manifest.
//!
//! **A send to a device with no session** (the stand-in, 7945506131): a device that a manifest
//! lists but that this one has no session with yet (an own device just linked, a contact's new
//! device, one whose prekey record is not here) gets what this device writes meanwhile once the
//! session is there: [`waiting`], [`queue`].
//!
//! Everything waits in `forward_out` until the session to its device exists, and leaves with the
//! commit that writes its outbox rows (as `sync_pending` does, §4.4), so a stop loses nothing. On
//! the new device, the contact devices of the manifests it got with its link that a newer
//! manifest drops are kept for `BUNDLE_MAX_LIFETIME_MAILBOX`, so a forward may still name them.
//!
//! Nothing here logs: ids and devices stay out of every trace.

use std::collections::BTreeSet;

use hp_identity::account::DEVICES_UNKNOWN;
use hp_session::graph::message_id;
use hp_session::{peer_may_send, Device};
use hp_store::sql::{params, Connection, OptionalExtension, Transaction};
use hp_store::{Store, StoreError};
use hp_wire::consts::{BUNDLE_MAX_LIFETIME_MAILBOX, HAVE_IDS_EVERY, HAVE_IDS_MAX, MBOX_EXPIRY_JITTER, RULE_B_RESEND_MAX, SYNC_TOMBSTONE};
use hp_wire::Bundle;
use hp_wire::session::{ctype, ContentObject};

fn ms(d: std::time::Duration) -> u64 {
    d.as_millis() as u64
}

/// One day, in ms: the upkeep counts at most one a day (B7).
const DAY_MS: u64 = 86_400_000;

fn days(d: std::time::Duration) -> i64 {
    (ms(d) / DAY_MS) as i64
}

/// A purge of an own bundle counts as its routing ack only if it comes this long before the row's
/// expiry: a bundle with mailbox tags may expire up to `MBOX_EXPIRY_JITTER` early, and the
/// router reports an expiry and an ack alike (node-local reading). An ack read as an expiry only
/// makes this device forward or re-send once more, which the receiver drops by id.
fn ack_margin_ms() -> u64 {
    ms(MBOX_EXPIRY_JITTER) + 60_000
}

/// How far back the ancestry of a contact's message is searched for the manifest object.
const ANCESTRY_MAX: usize = 512;

/// How long after the ack a contact device's messages are still forwarded at once (and not only
/// offered). A contact's device names the manifest as a parent as soon as it holds the object, and
/// applies it a moment later (it checks the signatures first): what it writes in between shows
/// that it knew the new device, and still goes to the old ones only.
const ACK_GRACE_MS: u64 = 60_000;

pub(crate) const KIND_FORWARD: u8 = 1;
/// An own message to a contact's device: a re-send of rule B, or a send that had no session.
pub(crate) const KIND_RESEND: u8 = 2;
/// An own message to an own device that had no session when it was sent.
pub(crate) const KIND_OWN: u8 = 3;

/// One `forward_out` row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Out {
    pub kind: u8,
    pub to_account: [u8; 32],
    pub to_device: [u8; 16],
    pub conv: [u8; 32],
    pub id: [u8; 8],
}

fn arr<const N: usize>(v: &[u8]) -> Option<[u8; N]> {
    <[u8; N]>::try_from(v).ok()
}

/// Rule A, at the publish of an own manifest: its own other devices added within
/// `BUNDLE_MAX_LIFETIME_MAILBOX` whose forwarding never started (a link's new device; a
/// revocation's or a restore's publish lists none).
pub(crate) fn new_own_devices(conn: &Connection, own_device: &[u8; 16], manifest: &[u8], now: u64) -> Vec<[u8; 16]> {
    let Ok(m) = hp_wire::manifest::Manifest::decode(manifest) else { return Vec::new() };
    m.devices
        .iter()
        .filter(|d| &d.device_id != own_device && d.added_at.saturating_mul(1000).saturating_add(ms(BUNDLE_MAX_LIFETIME_MAILBOX)) >= now)
        .filter(|d| conn.query_row("SELECT 1 FROM forward_device WHERE device_id = ?1", [&d.device_id[..]], |_| Ok(())).optional().ok().flatten().is_none())
        .map(|d| d.device_id)
        .collect()
}

/// Rule A: forwarding to `new_device` starts, for every device of every contact in `contacts`
/// (account, its devices), once.
pub(crate) fn start(store: &mut Store, new_device: &[u8; 16], contacts: &[([u8; 32], Vec<[u8; 16]>)], now: u64) -> Result<(), StoreError> {
    store.transaction(|tx, _| {
        if tx.execute("INSERT OR IGNORE INTO forward_device (device_id, since_ms) VALUES (?1, ?2)", params![&new_device[..], now as i64])? == 0 {
            return Ok(());
        }
        for (acc, devs) in contacts {
            for d in devs {
                tx.execute("INSERT OR IGNORE INTO forward_watch (new_device, account_id, device_id, since_ms) VALUES (?1, ?2, ?3, ?4)", params![&new_device[..], &acc[..], &d[..], now as i64])?;
            }
        }
        Ok(())
    })
}

/// Rule A: the `MANIFEST` object naming the new devices went to `peer` as message `id`; each of
/// its devices acknowledges that one (a publish sent again after a stop names the newer copy).
pub(crate) fn manifest_sent(store: &mut Store, peer: &[u8; 32], id: &[u8; 8]) -> Result<(), StoreError> {
    store.transaction(|tx, _| {
        tx.execute("UPDATE forward_watch SET manifest_msg = ?1 WHERE account_id = ?2 AND acked_ms IS NULL", params![&id[..], &peer[..]])?;
        Ok(())
    })
}

/// Whether the purge of own bundle `bundle_id`, of a row with these columns, is its routing ack: it
/// came well before the expiry the bundle was built with.
fn by_ack(bundle_id: &[u8; 16], expiry: Option<i64>, created: Option<i64>, bundle: Option<Vec<u8>>, now: u64) -> bool {
    // expiry_ms 0 is the usual lifetime from created_ms (`row_expiry`). A bundle that carried
    // mailbox tags was built with the mailbox lifetime (`build_pending`), which its stored copy
    // carries (whole minutes, rounded down): the later of the two is the lifetime it was built
    // with (orch's ruling, issue #1 7951587530: late acks of mailbox bundles count)
    let (row, _) = crate::engine::row_expiry(expiry.unwrap_or(0), created.unwrap_or(0).max(0) as u64);
    let built = bundle.and_then(|b| Bundle::decode(&b).ok()).filter(|b| b.bundle_id() == bundle_id).map_or(0, |b| u64::from(b.expiry()) * 60_000);
    row.max(built) >= now.saturating_add(ack_margin_ms())
}

/// Before the commit that deletes the rows of the purged own bundles `ids`: the setups to other own
/// devices (rows of kind `kind`) that one of them acknowledges, by object id. A fragment's ack secret
/// comes from the setup's own secret, so one ack shows that the setup was opened.
pub(crate) fn setups_acked(store: &Store, own: &[u8; 32], kind: u8, ids: &[[u8; 16]], now: u64) -> Vec<[u8; 8]> {
    type Row = (Vec<u8>, Option<i64>, Option<i64>, Option<Vec<u8>>);
    let mut out = Vec::new();
    let Ok(mut st) = store.conn().prepare_cached("SELECT envelope, expiry_ms, created_ms, bundle FROM outbox WHERE bundle_id = ?1 AND kind = ?2 AND to_account = ?3 AND ack_secret_sealed IS NOT NULL") else { return out };
    for id in ids {
        let rows: Vec<Row> = st.query_map(params![&id[..], kind, &own[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).map(|it| it.flatten().collect()).unwrap_or_default();
        for (env, expiry, created, bundle) in rows {
            if let Ok(hp_wire::session::Envelope::Fragment(f)) = hp_wire::session::Envelope::decode(&env)
                && by_ack(id, expiry, created, bundle, now)
            {
                out.push(f.object_id);
            }
        }
    }
    out
}

/// In the commit, before the outbox rows of a purged own bundle are deleted: a purge well before
/// the expiry the bundle was built with is its routing ack. It marks the message acknowledged by the conversation's
/// account (rule B) and, for a `MANIFEST` that a watch waits on, that device's ack (rule A).
pub(crate) fn purged(tx: &Transaction<'_>, bundle_id: &[u8; 16], now: u64) -> Result<(), StoreError> {
    // (to_account, to_device, conv_id, message_id, expiry_ms, created_ms, bundle)
    type Row = (Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>, Option<i64>, Option<i64>, Option<Vec<u8>>);
    let rows: Vec<Row> = {
        let mut st = tx.prepare("SELECT to_account, to_device, conv_id, message_id, expiry_ms, created_ms, bundle FROM outbox WHERE bundle_id = ?1")?;
        st.query_map([&bundle_id[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)))?.flatten().collect()
    };
    for (acc, dev, conv, mid, expiry, created, bundle) in rows {
        let (Some(acc), Some(conv), Some(mid)) = (acc, conv, mid) else { continue };
        if !by_ack(bundle_id, expiry, created, bundle, now) {
            continue;
        }
        tx.execute("UPDATE message SET acked = 1 WHERE conv_id = ?1 AND message_id = ?2", params![&conv, &mid])?;
        if let Some(dev) = dev {
            // a manifest too long for one bundle goes as pieces for every device, which nobody
            // acknowledges, and a pointer to them for each: the pointer's ack says nothing of the
            // pieces, so such a manifest is acknowledged by a message only (`knew`)
            tx.execute(
                "UPDATE forward_watch SET acked_ms = ?1, days = 0 WHERE account_id = ?2 AND device_id = ?3 AND manifest_msg = ?4 AND acked_ms IS NULL \
                 AND NOT EXISTS (SELECT 1 FROM outbox WHERE to_account = ?2 AND message_id = ?4 AND (to_device IS NULL OR to_device = ?3) AND bundle_id IS NOT ?5)",
                params![now as i64, &acc, &dev, &mid, &bundle_id[..]],
            )?;
            crate::idsent::acked(tx, &acc, &dev, &mid, bundle_id)?;
        }
    }
    Ok(())
}

/// On a device that leaves the account and still waits (M5a §3.4), in the commit, before the outbox rows
/// of a purged own bundle are deleted: what expired on its way to an own device goes again, so the
/// leave goes on waiting for that device. An ack ends the wait.
pub(crate) fn expired_while_leaving(tx: &Transaction<'_>, own: &[u8; 32], bundle_id: &[u8; 16], now: u64) -> Result<(), StoreError> {
    type Row = (Vec<u8>, Vec<u8>, Option<i64>, Option<i64>, Option<Vec<u8>>);
    let rows: Vec<Row> = {
        let mut st = tx.prepare("SELECT to_device, own_ref, expiry_ms, created_ms, bundle FROM outbox WHERE bundle_id = ?1 AND to_account = ?2 AND to_device IS NOT NULL AND own_ref IS NOT NULL")?;
        st.query_map(params![&bundle_id[..], &own[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<Result<_, _>>()?
    };
    for (dev, carried, expiry, created, bundle) in rows {
        if let Ok(dev) = <[u8; 16]>::try_from(dev.as_slice())
            && !by_ack(bundle_id, expiry, created, bundle, now)
        {
            hp_identity::own_again::again(tx, &dev, &carried, now)?;
        }
    }
    Ok(())
}

/// Whether message `id` of conversation `conv` shows that its author's device `device` knew the own
/// device `new` when it wrote: it, or an earlier message of that device it descends from, names
/// as a parent the manifest object `anc` that lists `new`, or a message `new` wrote (bounded). A
/// device names only messages it holds, and it reads one of `new` only over a session with it.
/// Descent through a message of somebody else shows nothing: a manifest of many bundles arrives
/// after this device's next message, which names it, and the contact's answer to that one
/// descends from a manifest the contact does not have yet.
fn knew(dev: &Device, conv: &[u8; 32], device: &[u8; 16], id: &[u8; 8], anc: &[u8; 8], new: &[u8; 16]) -> bool {
    let Some(g) = dev.graphs.get(conv) else { return false };
    let mut seen = BTreeSet::new();
    let mut todo = vec![*id];
    while let Some(p) = todo.pop() {
        if seen.len() > ANCESTRY_MAX || !seen.insert(p) {
            continue;
        }
        if let Some(n) = g.nodes.get(&p) {
            let shows = |q: &[u8; 8]| q == anc || g.nodes.get(q).is_some_and(|m| m.sender_account == dev.account && &m.sender_device == new);
            if &n.sender_account == conv && &n.sender_device == device && n.parents.iter().any(shows) {
                return true;
            }
            todo.extend(n.parents.iter().copied());
        }
    }
    false
}

/// Rule A, on E: message `id` of contact `peer` arrived from its device `device` (the session's
/// own peer device, not a re-send). For each new own device watched for this contact: the ack
/// if the message shows that the device knew the new one ([`knew`]); then a forward at once (before
/// the ack, and for `ACK_GRACE_MS` after it), or the id kept for the next offer (later, within the
/// window). A contact device that joined the contact's manifest after the start is watched from now.
pub(crate) fn on_contact_message(store: &mut Store, dev: &Device, peer: &[u8; 32], device: &[u8; 16], id: &[u8; 8], now: u64) -> Result<(), StoreError> {
    if dev.blocked.contains(peer) {
        return Ok(());
    }
    let ct = dev.graphs.get(peer).and_then(|g| g.nodes.get(id)).and_then(|n| ContentObject::decode(&n.content).ok()).map(|c| c.ctype);
    if !ct.is_some_and(peer_may_send) {
        return Ok(());
    }
    let news: Vec<Vec<u8>> = {
        let mut st = store.conn().prepare("SELECT DISTINCT new_device FROM forward_watch WHERE account_id = ?1")?;
        st.query_map([&peer[..]], |r| r.get(0))?.flatten().collect()
    };
    if news.is_empty() {
        return Ok(());
    }
    let mut rows = Vec::new();
    for n in news {
        let Some(n) = arr::<16>(&n) else { continue };
        let row: Option<(i64, Option<Vec<u8>>, Option<i64>)> = store
            .conn()
            .query_row("SELECT days, manifest_msg, acked_ms FROM forward_watch WHERE new_device = ?1 AND account_id = ?2 AND device_id = ?3", params![&n[..], &peer[..], &device[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .optional()?;
        rows.push((n, row));
    }
    store.transaction(|tx, _| {
        for (n, row) in &rows {
            // (acked, upkeep days since the ack, the manifest object)
            let (mut acked, mut seen, mmsg) = match row {
                Some((d, m, a)) => (*a, *d, m.as_deref().and_then(arr::<8>)),
                None => {
                    // a device the contact added since the start: watched from now
                    let mmsg: Option<Vec<u8>> = tx.query_row("SELECT manifest_msg FROM forward_watch WHERE new_device = ?1 AND account_id = ?2 LIMIT 1", params![&n[..], &peer[..]], |r| r.get(0)).optional()?.flatten();
                    tx.execute("INSERT OR IGNORE INTO forward_watch (new_device, account_id, device_id, since_ms, manifest_msg) VALUES (?1, ?2, ?3, ?4, ?5)", params![&n[..], &peer[..], &device[..], now as i64, mmsg])?;
                    (None, 0, mmsg.as_deref().and_then(arr::<8>))
                }
            };
            if acked.is_none() && mmsg.is_some_and(|m| knew(dev, peer, device, id, &m, n)) {
                tx.execute("UPDATE forward_watch SET acked_ms = ?1, days = 0 WHERE new_device = ?2 AND account_id = ?3 AND device_id = ?4", params![now as i64, &n[..], &peer[..], &device[..]])?;
                (acked, seen) = (Some(now as i64), 0);
            }
            // before the ack and just after it: at once
            match acked.is_some_and(|a| now >= (a.max(0) as u64).saturating_add(ACK_GRACE_MS)) {
                false => {
                    tx.execute(
                        "INSERT OR IGNORE INTO forward_out (kind, to_account, to_device, conv_account, message_id, until_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                        params![KIND_FORWARD, &dev.account[..], &n[..], &peer[..], &id[..], now.saturating_add(ms(BUNDLE_MAX_LIFETIME_MAILBOX)) as i64],
                    )?;
                }
                true if seen < days(BUNDLE_MAX_LIFETIME_MAILBOX) => {
                    tx.execute("INSERT OR IGNORE INTO forward_offer (new_device, account_id, message_id, received_ms) VALUES (?1, ?2, ?3, ?4)", params![&n[..], &peer[..], &id[..], now as i64])?;
                }
                true => {}
            }
        }
        Ok(())
    })
}

/// One offer: (new device, contact, ids).
pub(crate) type Offer = ([u8; 16], [u8; 32], Vec<[u8; 8]>);

/// Rule A, on E: the offers due now, one round per (new device, contact) per `HAVE_IDS_EVERY`:
/// every id kept, oldest first, in as many offers of up to `HAVE_IDS_MAX` ids as it takes, so a
/// busy conversation loses none to the window's end (B5, 7801677280). Only for new devices
/// `reachable` says have a session. The caller sends each and passes the ones that went to
/// [`offered`] in the commit that writes their outbox rows.
pub(crate) fn due_offers(conn: &Connection, now: u64, reachable: &dyn Fn(&[u8; 16]) -> bool) -> Result<Vec<Offer>, StoreError> {
    let pairs: Vec<(Vec<u8>, Vec<u8>, i64)> = {
        let mut st = conn.prepare("SELECT DISTINCT o.new_device, o.account_id, (SELECT max(offered_ms) FROM forward_watch w WHERE w.new_device = o.new_device AND w.account_id = o.account_id) FROM forward_offer o")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, Option<i64>>(2)?.unwrap_or(0))))?.flatten().collect()
    };
    let mut out = Vec::new();
    for (n, acc, last) in pairs {
        let (Some(n), Some(acc)) = (arr::<16>(&n), arr::<32>(&acc)) else { continue };
        // a last offer later than now (made while the clock ran fast) holds nothing back (B7)
        let last = last.max(0) as u64;
        if !reachable(&n) || (last <= now && now < last.saturating_add(ms(HAVE_IDS_EVERY))) {
            continue;
        }
        let ids: Vec<[u8; 8]> = {
            let mut st = conn.prepare("SELECT message_id FROM forward_offer WHERE new_device = ?1 AND account_id = ?2 ORDER BY received_ms, message_id")?;
            st.query_map(params![&n[..], &acc[..]], |r| r.get::<_, Vec<u8>>(0))?.flatten().filter_map(|v| arr::<8>(&v)).collect()
        };
        out.extend(ids.chunks(HAVE_IDS_MAX).map(|c| (n, acc, c.to_vec())));
    }
    Ok(out)
}

/// Rule A, on E, once per upkeep tick: the offers due now ([`due_offers`]), then the windows that
/// ended ([`expire`]). In this order, the ids kept before a stop longer than the window are
/// offered once before they go (B6, 7801677280); the caller sends the offers returned (their rows
/// are gone already, and [`offered`] finds none).
pub(crate) fn round(store: &mut Store, now: u64, reachable: &dyn Fn(&[u8; 16]) -> bool) -> Result<Vec<Offer>, StoreError> {
    let due = due_offers(store.conn(), now, reachable)?;
    expire(store, now)?;
    Ok(due)
}

/// In the commit that writes their outbox rows: the offered ids leave, and the offer time is kept.
pub(crate) fn offered(tx: &Transaction<'_>, sent: &[Offer], now: u64) -> Result<(), StoreError> {
    for (n, acc, ids) in sent {
        for id in ids {
            tx.execute("DELETE FROM forward_offer WHERE new_device = ?1 AND account_id = ?2 AND message_id = ?3", params![&n[..], &acc[..], &id[..]])?;
        }
        tx.execute("UPDATE forward_watch SET offered_ms = ?1 WHERE new_device = ?2 AND account_id = ?3", params![now as i64, &n[..], &acc[..]])?;
    }
    Ok(())
}

/// Rule A, on E: a `GAP_REQUEST` from own device `from` about contact `peer`'s conversation.
/// Answered only for a current own device (`from_current`) still watched for this contact, and
/// only with messages held from that contact; each becomes a forward. A contact's `GAP_REQUEST`
/// never comes here (M5a V12: no gap requests towards contacts).
pub(crate) fn answer_gap(store: &mut Store, dev: &Device, from: &[u8; 16], from_current: bool, peer: &[u8; 32], ids: &[[u8; 8]], now: u64) -> Result<usize, StoreError> {
    if !from_current || from == &dev.device_id || dev.blocked.contains(peer) {
        return Ok(0);
    }
    let watched = store.conn().query_row("SELECT 1 FROM forward_watch WHERE new_device = ?1 AND account_id = ?2 LIMIT 1", params![&from[..], &peer[..]], |_| Ok(())).optional()?.is_some();
    if !watched {
        return Ok(0);
    }
    let Some(g) = dev.graphs.get(peer) else { return Ok(0) };
    let held: Vec<[u8; 8]> = ids.iter().take(HAVE_IDS_MAX).filter(|id| g.nodes.get(*id).is_some_and(|n| &n.sender_account == peer && ContentObject::decode(&n.content).is_ok_and(|c| peer_may_send(c.ctype)))).copied().collect();
    store.transaction(|tx, _| {
        for id in &held {
            tx.execute(
                "INSERT OR IGNORE INTO forward_out (kind, to_account, to_device, conv_account, message_id, until_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                params![KIND_FORWARD, &dev.account[..], &from[..], &peer[..], &id[..], now.saturating_add(ms(BUNDLE_MAX_LIFETIME_MAILBOX)) as i64],
            )?;
        }
        Ok(())
    })?;
    Ok(held.len())
}

/// Rule A, on N: the ids of an offer that this device does not hold.
pub(crate) fn lacking(dev: &Device, peer: &[u8; 32], ids: &[[u8; 8]]) -> Vec<[u8; 8]> {
    let g = dev.graphs.get(peer);
    let mut v: Vec<[u8; 8]> = ids.iter().filter(|id| !g.is_some_and(|g| g.nodes.contains_key(*id))).copied().collect();
    v.sort();
    v.dedup();
    v.truncate(HAVE_IDS_MAX);
    v
}

/// A mark of `identity_due`: (account, device, content type), and for `READ` since when.
pub(crate) type Due = ([u8; 32], [u8; 16], u8, u64);

/// The devices of `peer` that had no session for an identity object of type `ct` (`evs`, the
/// send's events). They are marked and get the object that is current once there is a session,
/// not this one: so nothing old goes out, and there are at most three marks for a device. An own
/// device's copy of a contact's send needs no mark: it gets the own objects in the own
/// conversation, and applies nothing else of such a copy but a prekey record.
pub(crate) fn identity_missed(evs: &[hp_session::Event], ct: u8, peer: &[u8; 32]) -> Vec<Due> {
    if !matches!(ct, ctype::MANIFEST | ctype::PREKEY | ctype::ADDRESS_KEY_SET) {
        return Vec::new();
    }
    evs.iter().filter_map(|e| if let hp_session::Event::NoSession { to } = e { (to.account == *peer).then_some((to.account, to.device, ct, 0)) } else { None }).collect()
}

/// §4.1: the own other `devices` are to learn what is read here at `now`, with receipts off. Each
/// gets the read state since then ([`read_since`]) over a direct link to it, once there is one.
pub(crate) fn read_due(own: &[u8; 32], devices: &[[u8; 16]], now: u64) -> Vec<Due> {
    devices.iter().map(|d| (*own, *d, ctype::READ, now)).collect()
}

/// What an own device was sent of the read state, on which link (`Live::read_step`).
pub(crate) struct ReadSent {
    pub link: u64,
    /// When the last of it went.
    pub at_ms: u64,
    pub ids: std::collections::BTreeSet<[u8; 8]>,
    /// Something may be left to send, or have been read since.
    pub look: bool,
}

/// Messages read at one time: (contact, time of reading, ids).
pub(crate) type Reads = ([u8; 32], u64, Vec<[u8; 8]>);

/// What was read on this device or an own other one since `since`, but not `sent`: by contact and
/// time of reading, the ids of the contact's messages, the earliest first. At most
/// `RULE_B_RESEND_MAX` of them, and whether there are more. Expired and deleted ones too: a
/// disappearing message starts its timer on the other device by this.
pub(crate) fn read_since(conn: &Connection, own: &[u8; 32], since: u64, sent: &std::collections::BTreeSet<[u8; 8]>) -> Result<(Vec<Reads>, bool), StoreError> {
    let mut by: std::collections::BTreeMap<(u64, [u8; 32]), Vec<[u8; 8]>> = std::collections::BTreeMap::new();
    let mut st = conn.prepare(
        "SELECT c.peer_account_id, m.read_ms, m.message_id FROM message m JOIN conversation c ON c.conv_id = m.conv_id \
         WHERE m.read_ms >= ?1 AND m.sender_account_id != ?2 AND c.peer_account_id IS NOT NULL ORDER BY m.read_ms, m.rowid",
    )?;
    let mut rows = st.query(params![since as i64, &own[..]])?;
    let (mut n, mut more) = (0, false);
    while let Some(r) = rows.next()? {
        let (Some(p), at, Some(id)) = (arr::<32>(&r.get::<_, Vec<u8>>(0)?), r.get::<_, i64>(1)?, arr::<8>(&r.get::<_, Vec<u8>>(2)?)) else { continue };
        if sent.contains(&id) {
            continue;
        }
        if n == RULE_B_RESEND_MAX {
            more = true;
            break;
        }
        n += 1;
        by.entry((at.max(0) as u64, p)).or_default().push(id);
    }
    Ok((by.into_iter().map(|((at, p), ids)| (p, at, ids)).collect(), more))
}

/// The marks whose device `reachable` says has a session: for each device the manifest, then the
/// prekey records, then the key set, then the mailbox ask or the read state.
pub(crate) fn identity_due(conn: &Connection, reachable: &dyn Fn(&[u8; 32], &[u8; 16]) -> bool) -> Result<Vec<Due>, StoreError> {
    let rows: Vec<(Vec<u8>, Vec<u8>, i64, i64)> = {
        let mut st = conn.prepare("SELECT to_account, to_device, what, since_ms FROM identity_due ORDER BY to_account, to_device, what = 7, what")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.flatten().collect()
    };
    Ok(rows.into_iter().filter_map(|(a, d, w, s)| Some((arr(&a)?, arr(&d)?, u8::try_from(w).ok()?, s.max(0) as u64))).filter(|(a, d, ..)| reachable(a, d)).collect())
}

/// In the commit: the marks served (`sent`) go, then the new ones (`missed`) are set.
pub(crate) fn mark_identity(tx: &Transaction<'_>, sent: &[Due], missed: &[Due]) -> Result<(), StoreError> {
    for (a, d, w, _) in sent {
        tx.execute("DELETE FROM identity_due WHERE to_account = ?1 AND to_device = ?2 AND what = ?3", params![&a[..], &d[..], w])?;
    }
    // the earliest stays: `READ` counts from it, and after a clock was set back that is not the first
    for (a, d, w, since) in missed {
        if *d == DEVICES_UNKNOWN {
            hp_identity::account::owe_contact_in(tx, a, *w)?;
            continue;
        }
        tx.execute("INSERT INTO identity_due (to_account, to_device, what, since_ms) VALUES (?1, ?2, ?3, ?4) ON CONFLICT DO UPDATE SET since_ms = min(since_ms, excluded.since_ms)", params![&a[..], &d[..], w, *since as i64])?;
    }
    Ok(())
}

/// Rule A: device `device` of `peer` got the `MANIFEST` naming the new devices later than the
/// others, as message `id`: that is the one it acknowledges.
pub(crate) fn manifest_sent_to(store: &mut Store, peer: &[u8; 32], device: &[u8; 16], id: &[u8; 8]) -> Result<(), StoreError> {
    store.transaction(|tx, _| {
        tx.execute("UPDATE forward_watch SET manifest_msg = ?1 WHERE account_id = ?2 AND device_id = ?3 AND acked_ms IS NULL", params![&id[..], &peer[..], &device[..]])?;
        Ok(())
    })
}

/// What of a send to `peer` waits: its message, for each device that had no session (`evs`, the
/// send's events). The messages of a conversation and its receipts wait; the identity objects
/// leave a mark ([`identity_missed`]), and a link binding is good for one link only.
pub(crate) fn waiting(evs: &[hp_session::Event], own: &[u8; 32], peer: &[u8; 32]) -> Vec<Out> {
    let sent = evs.iter().find_map(|e| match e {
        hp_session::Event::Msg { conv, id, content, .. } if conv == peer => Some((*id, ContentObject::decode(content).ok()?.ctype)),
        _ => None,
    });
    let Some((id, ct)) = sent else { return Vec::new() };
    if !peer_may_send(ct) && !matches!(ct, ctype::DELIVERED | ctype::READ) {
        return Vec::new();
    }
    evs.iter()
        .filter_map(|e| match e {
            hp_session::Event::NoSession { to } => Some(Out { kind: if to.account == *own { KIND_OWN } else { KIND_RESEND }, to_account: to.account, to_device: to.device, conv: *peer, id }),
            _ => None,
        })
        .collect()
}

/// In the commit that stores the messages themselves: they wait for the sessions, the newest
/// `RULE_B_RESEND_MAX` for each device and at most `BUNDLE_MAX_LIFETIME_MAILBOX`, as rule B's.
pub(crate) fn queue(tx: &Transaction<'_>, waits: &[Out], now: u64) -> Result<(), StoreError> {
    let until = now.saturating_add(ms(BUNDLE_MAX_LIFETIME_MAILBOX)) as i64;
    let mut devices = BTreeSet::new();
    for o in waits {
        tx.execute(
            "INSERT OR IGNORE INTO forward_out (kind, to_account, to_device, conv_account, message_id, until_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            params![o.kind, &o.to_account[..], &o.to_device[..], &o.conv[..], &o.id[..], until],
        )?;
        devices.insert((o.kind, o.to_account, o.to_device));
    }
    for (kind, acc, dev) in devices {
        tx.execute(
            "DELETE FROM forward_out WHERE kind = ?1 AND to_account = ?2 AND to_device = ?3 AND rowid NOT IN \
             (SELECT rowid FROM forward_out WHERE kind = ?1 AND to_account = ?2 AND to_device = ?3 ORDER BY rowid DESC LIMIT ?4)",
            params![kind, &acc[..], &dev[..], RULE_B_RESEND_MAX as i64],
        )?;
    }
    Ok(())
}

/// A contact's newer manifest dropped `devices` of `account`: nothing waits for them any more.
pub(crate) fn dropped(store: &mut Store, account: &[u8; 32], devices: &[[u8; 16]]) -> Result<(), StoreError> {
    store.transaction(|tx, _| {
        for d in devices {
            tx.execute("DELETE FROM forward_out WHERE to_account = ?1 AND to_device = ?2", params![&account[..], &d[..]])?;
            tx.execute("DELETE FROM identity_due WHERE to_account = ?1 AND to_device = ?2", params![&account[..], &d[..]])?;
        }
        Ok(())
    })
}

/// Rule B, at a contact `peer`'s newer manifest that drops devices: this device's own messages in
/// that conversation within `BUNDLE_MAX_LIFETIME_MAILBOX` that no device of `peer` acknowledged
/// (routing ack or Delivered receipt), the newest `RULE_B_RESEND_MAX`, go again to each device of
/// the new manifest that has no outbox row for it still waiting.
pub(crate) fn queue_resends(store: &mut Store, own: &[u8; 32], own_device: &[u8; 16], peer: &[u8; 32], conv_id: &[u8; 16], remaining: &[[u8; 16]], now: u64) -> Result<usize, StoreError> {
    let since = now.saturating_sub(ms(BUNDLE_MAX_LIFETIME_MAILBOX)) as i64;
    let msgs: Vec<(Vec<u8>, i64, Vec<u8>)> = {
        let mut st = store.conn().prepare(
            "SELECT message_id, content_type, body FROM message WHERE conv_id = ?1 AND sender_account_id = ?2 AND sender_device_id = ?3 AND acked = 0 AND delivery < 2 AND deleted = 0 AND received_ms >= ?4 ORDER BY received_ms DESC LIMIT ?5",
        )?;
        st.query_map(params![&conv_id[..], &own[..], &own_device[..], since, RULE_B_RESEND_MAX as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.flatten().collect()
    };
    let mut n = 0;
    store.transaction(|tx, _| {
        // oldest first: they leave in the order they were queued in
        for (mid, ct, body) in msgs.iter().rev() {
            let Some(id) = arr::<8>(mid) else { continue };
            // an edited body is no longer the object sent: its id would not match
            if !u8::try_from(*ct).is_ok_and(peer_may_send) || message_id(own, own_device, body) != id {
                continue;
            }
            for d in remaining {
                let waiting = tx.query_row("SELECT 1 FROM outbox WHERE to_account = ?1 AND to_device = ?2 AND message_id = ?3 LIMIT 1", params![&peer[..], &d[..], &id[..]], |_| Ok(())).optional()?.is_some();
                if waiting {
                    continue;
                }
                n += tx.execute(
                    "INSERT OR IGNORE INTO forward_out (kind, to_account, to_device, conv_account, message_id, until_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![KIND_RESEND, &peer[..], &d[..], &peer[..], &id[..], now.saturating_add(ms(BUNDLE_MAX_LIFETIME_MAILBOX)) as i64],
                )?;
            }
        }
        Ok(())
    })?;
    Ok(n)
}

/// The rows of `forward_out` that can go now (in their time, and a session to their device
/// exists, `reachable`), in the order they were queued in, so an edit or a delete comes after its
/// message. The caller sends each and passes the ones that went to [`clear`] in the
/// commit that writes their outbox rows; [`expire`] drops those past their time.
pub(crate) fn ready(conn: &Connection, now: u64, reachable: &dyn Fn(&[u8; 32], &[u8; 16]) -> bool) -> Result<Vec<Out>, StoreError> {
    // (kind, to_account, to_device, conv_account, message_id)
    type Row = (i64, Vec<u8>, Vec<u8>, Vec<u8>, Vec<u8>);
    let rows: Vec<Row> = {
        let mut st = conn.prepare("SELECT kind, to_account, to_device, conv_account, message_id FROM forward_out WHERE until_ms >= ?1 ORDER BY rowid")?;
        st.query_map([now as i64], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.flatten().collect()
    };
    Ok(rows
        .into_iter()
        .filter_map(|(k, a, d, c, m)| Some(Out { kind: u8::try_from(k).ok()?, to_account: arr(&a)?, to_device: arr(&d)?, conv: arr(&c)?, id: arr(&m)? }))
        .filter(|o| reachable(&o.to_account, &o.to_device))
        .collect())
}

/// Whether the store still holds the content object of message `id` as it was sent. Not when it was
/// deleted, has expired, or was edited or replaced since: its text must not go out again (HLD
/// §6.5), and the object that stands in for it does not have its id. The store is asked, not the
/// graph in memory, which takes the change only after the commit. A message not committed yet has
/// no row and is as it was sent.
fn as_sent(conn: &Connection, conv: &[u8; 32], id: &[u8; 8], sender: &[u8; 32], device: &[u8; 16]) -> bool {
    let row = conn
        .query_row("SELECT deleted, body FROM message WHERE conv_id = ?1 AND message_id = ?2", params![&hp_session::store::conv_id(conv)[..], &id[..]], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)))
        .optional();
    match row {
        Ok(Some((deleted, body))) => deleted == 0 && message_id(sender, device, &body) == *id,
        Ok(None) => true,
        Err(_) => false,
    }
}

/// The rows of [`ready`] (but those in `skip`, sent and not yet committed) sent through the
/// session layer: each with its events, or `None` when it can never go (its message is no longer
/// held or no longer as it was sent, or the session layer refuses it); both leave with the next
/// commit ([`clear`]). A row whose session is not active yet is left out and waits.
pub(crate) fn send_ready(conn: &Connection, dev: &mut Device, skip: &[Out], now: u64, rng: &mut dyn rand_core::CryptoRng) -> Vec<(Out, Option<Vec<hp_session::Event>>)> {
    let own = dev.account;
    let with_session: BTreeSet<([u8; 32], [u8; 16])> = dev.sessions.iter().map(|s| (s.peer_account, s.peer_device)).collect();
    let Ok(rows) = ready(conn, now, &|a, d| with_session.contains(&(*a, *d))) else { return Vec::new() };
    let mut out = Vec::new();
    for o in rows {
        if skip.contains(&o) {
            continue;
        }
        let node = dev.graphs.get(&o.conv).and_then(|g| g.nodes.get(&o.id)).filter(|n| as_sent(conn, &o.conv, &o.id, &n.sender_account, &n.sender_device)).map(|n| (n.sender_account, n.sender_device, n.content.clone()));
        let r = match node {
            Some((sa, sd, content)) if o.kind == KIND_FORWARD && sa == o.conv && o.to_account == own => dev.forward_to(&o.to_device, &o.conv, &sd, &content, now, rng),
            Some((sa, _, content)) if o.kind == KIND_RESEND && sa == own && o.to_account == o.conv => dev.resend_to(&o.to_account, &content, &[o.to_device], now, rng),
            Some((sa, _, content)) if o.kind == KIND_OWN && sa == own && o.to_account == own => dev.copy_to_own(&o.to_device, &o.conv, &content, now, rng),
            _ => Err(hp_session::SessionError::WrongConversation),
        };
        match r {
            Ok(evs) if evs.iter().any(|e| matches!(e, hp_session::Event::Emit { to: Some(_), .. })) => out.push((o, Some(evs))),
            // no active session yet: it waits
            Ok(_) => {}
            Err(_) => out.push((o, None)),
        }
    }
    out
}

/// The content object of an offer of ids or a gap request (`n ‖ ids`).
pub(crate) fn offer_object(ct: u8, ids: &[[u8; 8]], now: u64) -> ContentObject {
    let mut payload = vec![ids.len() as u8];
    for i in ids {
        payload.extend_from_slice(i);
    }
    ContentObject { ctype: ct, sent_ms: now, parents: Vec::new(), payload }
}

/// In the commit that writes their outbox rows: the rows that went (or can never go) leave.
pub(crate) fn clear(tx: &Transaction<'_>, sent: &[Out]) -> Result<(), StoreError> {
    for o in sent {
        tx.execute("DELETE FROM forward_out WHERE kind = ?1 AND to_account = ?2 AND to_device = ?3 AND message_id = ?4", params![o.kind, &o.to_account[..], &o.to_device[..], &o.id[..]])?;
    }
    Ok(())
}

/// Upkeep (with the offers): a day counted on every watch, at most one a day (B7): the first tick
/// a day after the one that last counted; a clock read earlier than that tick moves it back and
/// counts nothing. Then the watches past their window, their offers, and rows past their time go.
pub(crate) fn expire(store: &mut Store, now: u64) -> Result<(), StoreError> {
    let now = now as i64;
    store.transaction(|tx, _| {
        let last: Option<i64> = tx.query_row("SELECT last_ms FROM forward_day WHERE id = 1", [], |r| r.get(0)).optional()?;
        match last {
            None => {
                tx.execute("INSERT INTO forward_day (id, last_ms) VALUES (1, ?1)", [now])?;
            }
            Some(l) if now < l => {
                tx.execute("UPDATE forward_day SET last_ms = ?1 WHERE id = 1", [now])?;
            }
            Some(l) if now >= l.saturating_add(DAY_MS as i64) => {
                tx.execute("UPDATE forward_day SET last_ms = ?1 WHERE id = 1", [now])?;
                tx.execute("UPDATE forward_watch SET days = days + 1", [])?;
            }
            Some(_) => {}
        }
        tx.execute(
            "DELETE FROM forward_watch WHERE (acked_ms IS NOT NULL AND days >= ?1) OR (acked_ms IS NULL AND days >= ?2)",
            params![days(BUNDLE_MAX_LIFETIME_MAILBOX), days(SYNC_TOMBSTONE)],
        )?;
        tx.execute("DELETE FROM forward_offer WHERE NOT EXISTS (SELECT 1 FROM forward_watch w WHERE w.new_device = forward_offer.new_device AND w.account_id = forward_offer.account_id)", [])?;
        tx.execute("DELETE FROM link_contact_device WHERE until_ms < ?1", [now])?;
        tx.execute("DELETE FROM forward_out WHERE until_ms < ?1", [now])?;
        hp_identity::own_again::expire(tx, now.max(0) as u64)?;
        Ok(())
    })
}

/// An own device left the manifest (revoked): nothing more is forwarded or offered to it.
pub(crate) fn forget(store: &mut Store, own: &[u8; 32], device: &[u8; 16]) -> Result<(), StoreError> {
    store.transaction(|tx, _| {
        tx.execute("DELETE FROM forward_watch WHERE new_device = ?1", [&device[..]])?;
        tx.execute("DELETE FROM forward_offer WHERE new_device = ?1", [&device[..]])?;
        tx.execute("DELETE FROM forward_out WHERE to_account = ?1 AND to_device = ?2", params![&own[..], &device[..]])?;
        tx.execute("DELETE FROM identity_due WHERE to_account = ?1 AND to_device = ?2", params![&own[..], &device[..]])?;
        Ok(())
    })
}

/// On a new device: contact `peer`'s newer manifest dropped `removed`. Within
/// `BUNDLE_MAX_LIFETIME_MAILBOX` of this device's own `added_at` (the manifests it holds then
/// came with its link, or soon after), a forward may still name them until that window ends.
pub(crate) fn note_dropped(store: &mut Store, own_added_ms: Option<u64>, peer: &[u8; 32], removed: &[[u8; 16]], now: u64) -> Result<(), StoreError> {
    let Some(added) = own_added_ms else { return Ok(()) };
    let until = added.saturating_add(ms(BUNDLE_MAX_LIFETIME_MAILBOX));
    if removed.is_empty() || now > until {
        return Ok(());
    }
    store.transaction(|tx, _| {
        for d in removed {
            tx.execute("INSERT OR REPLACE INTO link_contact_device (account_id, device_id, until_ms) VALUES (?1, ?2, ?3)", params![&peer[..], &d[..], until as i64])?;
        }
        Ok(())
    })
}

/// Rule A on a device that leaves the account (M5a §3.4): the ids it would offer day by day are
/// forwarded at once, since it will not be there to answer. The new device drops what it holds.
pub(crate) fn forward_now(store: &mut Store, own: &[u8; 32], now: u64) -> Result<(), StoreError> {
    if store.conn().query_row("SELECT 1 FROM forward_offer LIMIT 1", [], |_| Ok(())).optional()?.is_none() {
        return Ok(());
    }
    store.transaction(|tx, _| {
        tx.execute(
            "INSERT OR IGNORE INTO forward_out (kind, to_account, to_device, conv_account, message_id, until_ms) SELECT ?1, ?2, new_device, account_id, message_id, ?3 FROM forward_offer",
            params![KIND_FORWARD, &own[..], now.saturating_add(ms(BUNDLE_MAX_LIFETIME_MAILBOX)) as i64],
        )?;
        tx.execute("DELETE FROM forward_offer", [])?;
        Ok(())
    })
}

/// The contact devices a forward may name besides the current manifests' (`Device::link_devices`).
pub(crate) fn link_devices(conn: &Connection, now: u64) -> BTreeSet<([u8; 32], [u8; 16])> {
    let Ok(mut st) = conn.prepare("SELECT account_id, device_id FROM link_contact_device WHERE until_ms >= ?1") else { return BTreeSet::new() };
    st.query_map([now as i64], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)))
        .map(|it| it.flatten().filter_map(|(a, d)| Some((arr::<32>(&a)?, arr::<16>(&d)?))).collect())
        .unwrap_or_default()
}

/// This device's `added_at` in the own manifest, in ms.
pub(crate) fn own_added_ms(store: &Store, own: &[u8; 32], own_device: &[u8; 16]) -> Option<u64> {
    let (m, _) = hp_identity::account::load_manifest(store, own).ok().flatten()?;
    m.devices.iter().find(|d| &d.device_id == own_device).map(|d| d.added_at.saturating_mul(1000))
}

/// The watches of one new device, for tests: (contact, device) → acked.
#[cfg(test)]
pub(crate) fn watches(conn: &Connection, new_device: &[u8; 16]) -> std::collections::BTreeMap<([u8; 32], [u8; 16]), Option<u64>> {
    let mut st = conn.prepare("SELECT account_id, device_id, acked_ms FROM forward_watch WHERE new_device = ?1").unwrap();
    st.query_map([&new_device[..]], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, Option<i64>>(2)?)))
        .unwrap()
        .flatten()
        .filter_map(|(a, d, k)| Some(((arr::<32>(&a)?, arr::<16>(&d)?), k.map(|k| k as u64))))
        .collect()
}
