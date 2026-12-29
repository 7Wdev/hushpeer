//! Committing the session layer to `hp-store` (M1 persistence; M1-review D8, D9, D10). Feature
//! `store`.
//!
//! - **Rows** (D9): graph messages go to `conversation`, `message` and `message_parent`;
//!   `seen_envelope` entries to `seen_envelope`. They are written from [`Device::take_rows`], so a
//!   commit writes only what changed.
//! - **Blob**: the bounded rest (sessions with their skipped keys, held envelopes, fragments,
//!   chunks, pointers, the blocklist) is one sealed `engine_state` row, rewritten per commit.
//! - Both, and the step's outgoing envelopes (`outbox`), are one transaction; envelopes are released
//!   only after the commit (M1a §2.8).
//! - **Checkpoint** (D8, D10): replacing `engine_state` deletes key material, so every commit
//!   records a key deletion and runs the store's checkpoint policy (M1a §2.7, at most once per
//!   second). A deletion held back by that limit is checkpointed by the next [`tick`] at least
//!   1 s later; [`background`] and `Store::close` checkpoint at once.

use hp_crypto::{hash, XWingSecretKey, XwhSecretKey};
use hp_store::sql::params;
use hp_store::{Store, StoreError};
use hp_wire::consts::ENVELOPE_LEN;
use hp_wire::session::ContentObject;
use rand_core::CryptoRng;

use crate::device::{Device, RowChange};
use crate::graph::Node;

const TABLE: &str = "engine_state";
const COLUMN: &str = "blob_sealed";
const ROW: [u8; 1] = [1];
/// `message.state` for a message held in the graph (M1; the delivery states come with `hp-node`).
const STATE_IN_GRAPH: i64 = 1;

/// `conv_id` of the one-to-one conversation with `peer`: `BLAKE3(peer)[0..16]` (local only).
pub fn conv_id(peer: &[u8; 32]) -> [u8; 16] {
    let h = hash(peer);
    let mut c = [0u8; 16];
    c.copy_from_slice(&h[..16]);
    c
}

/// One outgoing envelope for the outbox (M3 §5.3, V9): its destination, what it belongs to and,
/// for ratchet messages and fragments, its routing ack secret.
#[derive(Clone)]
pub struct OutRow {
    pub envelope: [u8; ENVELOPE_LEN],
    pub to_account: Option<[u8; 32]>,
    pub to_device: Option<[u8; 16]>,
    /// 0 ratchet message, 1 setup fragment, 2 request fragment, 3 invite bundle.
    pub kind: u8,
    pub conv_id: Option<[u8; 16]>,
    pub message_id: Option<[u8; 8]>,
    pub ack_secret: Option<[u8; 16]>,
    /// The tag to address when it is not the destination device's (invites, requests).
    pub tag0: Option<[u8; 8]>,
    pub expiry_ms: u64,
    /// For an own other device: what the send carries, so that it can be sealed anew
    /// (`hp_identity::own_again::OwnRef`; M5a §4.3).
    pub own_ref: Option<Vec<u8>>,
}

impl OutRow {
    pub fn bare(envelope: [u8; ENVELOPE_LEN]) -> Self {
        Self { envelope, to_account: None, to_device: None, kind: 0, conv_id: None, message_id: None, ack_secret: None, tag0: None, expiry_ms: 0, own_ref: None }
    }
}

/// What one commit wrote.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct CommitStats {
    /// Bytes of the unsealed `engine_state` (the bounded rest).
    pub rest_len: usize,
    pub sessions_written: usize,
    pub sessions_deleted: usize,
    pub items_written: usize,
}

fn h16(b: &[u8]) -> [u8; 16] {
    let h = hash(b);
    let mut o = [0u8; 16];
    o.copy_from_slice(&h[..16]);
    o
}

/// The row key of a `held_content` row: `session_id ‖ u64_be(n)`.
fn kept_key(sid: &[u8; 16], n: u64) -> [u8; 24] {
    let mut k = [0u8; 24];
    k[..16].copy_from_slice(sid);
    k[16..].copy_from_slice(&n.to_be_bytes());
    k
}

/// The session row's fields that change with the session.
type SessionRow = ([u8; 16], [u8; 16], [u8; 32], [u8; 16], i64, Vec<u8>, u64, Option<u32>);

/// The fingerprint of a session's row: its state and the days counted on it (M1b §3.7 rule 2).
fn session_mark(enc: &[u8], quiet: Option<u32>) -> [u8; 32] {
    let mut b = zeroize::Zeroizing::new(Vec::with_capacity(enc.len() + 4));
    b.extend_from_slice(enc);
    if let Some(d) = quiet {
        b.extend_from_slice(&d.to_be_bytes());
    }
    hash(&b)
}
/// A pending pointer row: content id, sealed pointer, length, count, conversation, sender account, sender device,
/// time of the last new chunk.
type PointerRow = ([u8; 16], Vec<u8>, u32, u16, [u8; 32], [u8; 32], [u8; 16], u64);

/// Commits the device's state, its row changes and `out` in one transaction, then checkpoints
/// per M1a §2.7. Returns the size of the unsealed `engine_state`. An error means that nothing was
/// written ([`commit_rows`]). M1 entry point; [`commit_rows`] is the node's.
pub fn commit(store: &mut Store, dev: &mut Device, out: &[[u8; ENVELOPE_LEN]], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<usize, StoreError> {
    let rows: Vec<OutRow> = out.iter().map(|e| OutRow::bare(*e)).collect();
    Ok(commit_rows(store, dev, &rows, now_ms, rng, |_| Ok(()))?.rest_len)
}

/// The commit of M3 decision 7: the bounded rest as `engine_state`; sessions, held envelopes,
/// fragments, held chunks, pending pointers, `seen_setup` and held setups (M5a §2.5) as rows, written only where they
/// changed since the last commit; graph rows; the outbox rows; and whatever `extra` writes (the
/// node's own tables), all in one transaction.
///
/// An error means that nothing was written, and then nothing was taken either: `dev` has its row
/// changes back, and the next call with the same `out` and an equal `extra` writes what this one
/// would have. A checkpoint that fails after the transaction is no error (M1a §2.7): it stays owed.
pub fn commit_rows(
    store: &mut Store,
    dev: &mut Device,
    out: &[OutRow],
    now_ms: u64,
    rng: &mut dyn CryptoRng,
    extra: impl FnOnce(&hp_store::sql::Transaction<'_>) -> Result<(), StoreError>,
) -> Result<CommitStats, StoreError> {
    let rows = dev.take_rows();
    let r = write_rows(store, dev, &rows, out, now_ms, rng, extra);
    if r.is_err() {
        dev.give_rows_back(rows);
    }
    r
}

/// [`commit_rows`] with the device's row changes taken.
fn write_rows(
    store: &mut Store,
    dev: &mut Device,
    rows: &[RowChange],
    out: &[OutRow],
    now_ms: u64,
    rng: &mut dyn CryptoRng,
    extra: impl FnOnce(&hp_store::sql::Transaction<'_>) -> Result<(), StoreError>,
) -> Result<CommitStats, StoreError> {
    let mut stats = CommitStats::default();
    dev.prune_setups();
    let rest = zeroize::Zeroizing::new(dev.save_rest());
    stats.rest_len = rest.len();
    let sealer = store.sealer();
    let sealed_rest = sealer.seal(rng, TABLE, COLUMN, &ROW, &rest)?;
    // sessions that changed since the last commit
    let mut sess_put: Vec<SessionRow> = Vec::new();
    let mut sess_now = std::collections::HashMap::new();
    for s in &dev.sessions {
        let enc = zeroize::Zeroizing::new(crate::state::encode(s));
        let quiet = dev.quiet.get(&s.id).copied();
        let h = session_mark(&enc, quiet);
        sess_now.insert(s.id, h);
        if dev.committed.sessions.get(&s.id) != Some(&h) {
            let sealed = sealer.seal(rng, "session", "state_sealed", &s.id, &enc)?;
            sess_put.push((s.id, s.setup_id, s.peer_account, s.peer_device, s.status as i64, sealed, s.last_recv_ms, quiet));
        }
    }
    let sess_del: Vec<[u8; 16]> = dev.committed.sessions.keys().filter(|k| !sess_now.contains_key(*k)).copied().collect();
    let held_now: std::collections::BTreeMap<[u8; 16], crate::device::HeldEnvelope> = dev.held.iter().map(|h| (h16(&h.env[..]), h.clone())).collect();
    // of a fragment only the tags its bundles came under change
    let frag_now: std::collections::HashMap<[u8; 16], crate::pending::StoredPart> = dev.pending.stored().map(|p| (p.hash, p)).collect();
    // chunks are immutable: presence only; of a pointer only the time of its last new chunk changes
    let chunk_now: std::collections::BTreeSet<[u8; 16]> = dev.chunks.values().flat_map(|h| h.parts.values().flatten()).map(|c| c.hash).collect();
    let mut ptr_put: Vec<PointerRow> = Vec::new();
    let mut ptr_fresh: Vec<([u8; 16], u64)> = Vec::new();
    for (cid, p) in &dev.pointers {
        if let Some(at) = dev.committed.pointers.get(cid) {
            if *at != p.fresh_ms {
                ptr_fresh.push((*cid, p.fresh_ms));
            }
        } else {
            let enc = crate::persist::item::pointer(p);
            ptr_put.push((*cid, sealer.seal(rng, "pending_content", "ck_sealed", cid, &enc)?, p.content_len, p.count, p.conv, p.sender_account, p.sender_device, p.fresh_ms));
        }
    }
    let mut out_sealed = Vec::with_capacity(out.len());
    for o in out {
        out_sealed.push(match &o.ack_secret {
            Some(a) => Some(sealer.seal(rng, "outbox", "ack_secret_sealed", &h16(&o.envelope), a)?),
            None => None,
        });
    }
    // M1b §6.7: the acks still to be given, as those of the outbox
    let mut late_sealed: std::collections::BTreeMap<[u8; 16], Vec<u8>> = std::collections::BTreeMap::new();
    for r in rows {
        if let RowChange::LateAck { hash, ack: Some(a) } = r {
            late_sealed.insert(*hash, sealer.seal(rng, "seen_envelope", "late_ack_sealed", hash, a.expose_secret())?);
        }
    }
    // M5a §2.5: held setups, sealed like key rows; immutable once held, so presence only
    let mut hold_put: Vec<([u8; 16], Vec<u8>, u64)> = Vec::new();
    for h in &dev.held_setups {
        if !dev.committed.held_setups.contains(&h.setup_id) {
            let enc = zeroize::Zeroizing::new(crate::persist::item::held_setup(h));
            hold_put.push((h.setup_id, sealer.seal(rng, "held_setup", "setup_sealed", &h.setup_id, &enc)?, h.arrived_ms));
        }
    }
    let hold_now: std::collections::BTreeSet<[u8; 16]> = dev.held_setups.iter().map(|h| h.setup_id).collect();
    // M1a §6.9: contents kept of unproven sessions, sealed; immutable once kept, so presence only
    let mut kept_put: Vec<([u8; 16], u64, Vec<u8>, u64)> = Vec::new();
    for h in &dev.held_content {
        if !dev.committed.held_content.contains(&(h.session, h.n)) {
            let enc = crate::persist::item::held_content(h);
            kept_put.push((h.session, h.n, sealer.seal(rng, "held_content", "content_sealed", &kept_key(&h.session, h.n), &enc)?, h.arrived_ms));
        }
    }
    let kept_now: std::collections::BTreeSet<([u8; 16], u64)> = dev.held_content.iter().map(|h| (h.session, h.n)).collect();
    let committed = &dev.committed;
    let quiet_day = dev.quiet_day_ms;
    let numbers = &dev.numbers;
    let (chunks, pointers, seen_setup) = (&dev.chunks, &dev.pointers, &dev.seen_setup);
    store.transaction(|tx, _| {
        tx.execute("INSERT OR REPLACE INTO engine_state (id, blob_sealed, saved_ms) VALUES (1, ?1, ?2)", params![sealed_rest, now_ms as i64])?;
        for (id, setup, pa, pd, st, sealed, lr, quiet) in &sess_put {
            tx.execute(
                "INSERT OR REPLACE INTO session (session_id, setup_id, peer_account_id, peer_device_id, status, state_version, state_sealed, last_recv_ms, updated_ms, quiet_days) VALUES (?1, ?2, ?3, ?4, ?5, 3, ?6, ?7, ?8, ?9)",
                params![&id[..], &setup[..], &pa[..], &pd[..], st, sealed, *lr as i64, now_ms as i64, quiet.map(i64::from)],
            )?;
        }
        if let Some(day) = quiet_day
            && committed.quiet_day_ms != quiet_day
        {
            tx.execute("INSERT OR REPLACE INTO session_day (id, last_ms) VALUES (1, ?1)", [day as i64])?;
        }
        // M1b §3.7 rules 1 and 7
        for ((acc, d), n) in numbers {
            if committed.numbers.get(&(*acc, *d)) != Some(n) {
                tx.execute("INSERT OR REPLACE INTO session_number (account_id, device_id, highest, renew) VALUES (?1, ?2, ?3, ?4)", params![&acc[..], &d[..], n.highest as i64, n.renew])?;
            }
        }
        for (acc, d) in committed.numbers.keys().filter(|k| !numbers.contains_key(*k)) {
            tx.execute("DELETE FROM session_number WHERE account_id = ?1 AND device_id = ?2", params![&acc[..], &d[..]])?;
        }
        for id in &sess_del {
            tx.execute("DELETE FROM session WHERE session_id = ?1", params![&id[..]])?;
        }
        for (k, h) in &held_now {
            if !committed.held.contains(k) {
                tx.execute("INSERT OR REPLACE INTO held_envelope (hash, envelope, arrived_ms, tag, slot0, invite) VALUES (?1, ?2, ?3, ?4, ?5, ?6)", params![&k[..], &h.env[..], h.at_ms as i64, h.tag as i64, h.slot0.as_ref().map(|t| &t[..]), h.invite])?;
            }
        }
        for k in committed.held.iter().filter(|k| !held_now.contains_key(*k)) {
            tx.execute("DELETE FROM held_envelope WHERE hash = ?1", params![&k[..]])?;
        }
        for (k, p) in &frag_now {
            if committed.fragments.get(k) != Some(&p.tags) {
                tx.execute("INSERT OR REPLACE INTO fragment (hash, envelope, n, arrived_ms, tags) VALUES (?1, ?2, ?3, ?4, ?5)", params![&k[..], &p.env[..], p.n as i64, p.at_ms as i64, p.tags])?;
            }
        }
        for k in committed.fragments.keys().filter(|k| !frag_now.contains_key(*k)) {
            tx.execute("DELETE FROM fragment WHERE hash = ?1", params![&k[..]])?;
        }
        for h in chunks.values() {
            for c in h.parts.values().flatten().filter(|c| !committed.chunks.contains(&c.hash)) {
                let e = crate::persist::chunk_envelope(&c.chunk);
                tx.execute("INSERT OR REPLACE INTO held_chunk (hash, content_id, envelope, arrived_ms, invite) VALUES (?1, ?2, ?3, ?4, ?5)", params![&c.hash[..], &c.chunk.content_id[..], &e[..], h.arrived_ms as i64, c.invite])?;
            }
        }
        for k in committed.chunks.iter().filter(|k| !chunk_now.contains(*k)) {
            tx.execute("DELETE FROM held_chunk WHERE hash = ?1", params![&k[..]])?;
        }
        for (cid, at) in &ptr_fresh {
            tx.execute("UPDATE pending_content SET arrived_ms = ?2 WHERE content_id = ?1", params![&cid[..], *at as i64])?;
        }
        for (cid, sealed, len, count, conv, sa, sd, fresh) in &ptr_put {
            tx.execute(
                "INSERT OR REPLACE INTO pending_content (content_id, ck_sealed, content_hash, content_len, count, conv_id, sender_account, sender_device, flags, arrived_ms) VALUES (?1, ?2, NULL, ?3, ?4, ?5, ?6, ?7, 0, ?8)",
                params![&cid[..], sealed, i64::from(*len), i64::from(*count), &conv[..], &sa[..], &sd[..], *fresh as i64],
            )?;
        }
        for k in committed.pointers.keys().filter(|k| !pointers.contains_key(*k)) {
            tx.execute("DELETE FROM pending_content WHERE content_id = ?1", params![&k[..]])?;
        }
        for k in seen_setup {
            if !committed.seen_setup.contains(k) {
                tx.execute("INSERT OR IGNORE INTO seen_setup (setup_id, until_ms) VALUES (?1, 0)", params![&k[..]])?;
            }
        }
        for k in committed.seen_setup.iter().filter(|k| !seen_setup.contains(*k)) {
            tx.execute("DELETE FROM seen_setup WHERE setup_id = ?1", params![&k[..]])?;
        }
        for (id, sealed, at) in &hold_put {
            tx.execute("INSERT OR REPLACE INTO held_setup (setup_id, setup_sealed, arrived_ms) VALUES (?1, ?2, ?3)", params![&id[..], sealed, *at as i64])?;
        }
        for k in committed.held_setups.iter().filter(|k| !hold_now.contains(*k)) {
            tx.execute("DELETE FROM held_setup WHERE setup_id = ?1", params![&k[..]])?;
        }
        for (sid, n, sealed, at) in &kept_put {
            tx.execute("INSERT OR REPLACE INTO held_content (session_id, n, content_sealed, arrived_ms) VALUES (?1, ?2, ?3, ?4)", params![&sid[..], *n as i64, sealed, *at as i64])?;
        }
        for (sid, n) in committed.held_content.iter().filter(|k| !kept_now.contains(*k)) {
            tx.execute("DELETE FROM held_content WHERE session_id = ?1 AND n = ?2", params![&sid[..], *n as i64])?;
        }
        for r in rows {
            match r {
                RowChange::Message { conv, id, node } => {
                    let cid = conv_id(conv);
                    tx.execute("INSERT OR IGNORE INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&cid[..], &conv[..]])?;
                    let ctype = node.content.get(1).copied().unwrap_or(0);
                    let n = tx.execute(
                        "INSERT OR IGNORE INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
                        params![&cid[..], &id[..], &node.sender_account[..], &node.sender_device[..], node.sent_ms as i64, now_ms as i64, i64::from(ctype), &node.content, STATE_IN_GRAPH],
                    )?;
                    if n > 0 {
                        for p in &node.parents {
                            tx.execute("INSERT OR IGNORE INTO message_parent (conv_id, message_id, parent_id) VALUES (?1, ?2, ?3)", params![&cid[..], &id[..], &p[..]])?;
                        }
                    }
                }
                RowChange::Seen { hash, at_ms } => {
                    tx.execute("INSERT OR IGNORE INTO seen_envelope (hash, seen_ms) VALUES (?1, ?2)", params![&hash[..], *at_ms as i64])?;
                }
                RowChange::SeenGone { hash } => {
                    tx.execute("DELETE FROM seen_envelope WHERE hash = ?1", params![&hash[..]])?;
                }
                RowChange::LateAck { hash, ack } => {
                    tx.execute("UPDATE seen_envelope SET late_ack_sealed = ?2 WHERE hash = ?1", params![&hash[..], ack.as_ref().and_then(|_| late_sealed.get(hash))])?;
                }
            }
        }
        for (o, sealed) in out.iter().zip(&out_sealed) {
            tx.execute(
                "INSERT INTO outbox (envelope, to_account, to_device, created_ms, kind, conv_id, message_id, ack_secret_sealed, tag0, expiry_ms, own_ref) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                params![
                    &o.envelope[..],
                    o.to_account.as_ref().map(|a| a.to_vec()),
                    o.to_device.as_ref().map(|a| a.to_vec()),
                    now_ms as i64,
                    i64::from(o.kind),
                    o.conv_id.as_ref().map(|a| a.to_vec()),
                    o.message_id.as_ref().map(|a| a.to_vec()),
                    sealed,
                    o.tag0.as_ref().map(|a| a.to_vec()),
                    o.expiry_ms as i64,
                    o.own_ref.as_deref()
                ],
            )?;
        }
        extra(tx)?;
        Ok(())
    })?;
    // the commit succeeded: record what is now stored
    stats.sessions_written = sess_put.len();
    stats.sessions_deleted = sess_del.len();
    stats.items_written = ptr_put.len();
    dev.committed.sessions = sess_now;
    dev.committed.quiet_day_ms = quiet_day;
    dev.committed.numbers = dev.numbers.clone();
    dev.committed.held = held_now.keys().copied().collect();
    dev.committed.fragments = frag_now.into_iter().map(|(k, p)| (k, p.tags)).collect();
    dev.committed.chunks = chunk_now;
    dev.committed.pointers = dev.pointers.iter().map(|(k, p)| (*k, p.fresh_ms)).collect();
    dev.committed.seen_setup = dev.seen_setup.clone();
    dev.committed.held_setups = hold_now;
    dev.committed.held_content = kept_now;
    store.note_key_deletion();
    store.maybe_checkpoint(now_ms);
    Ok(stats)
}

/// The driver's tick (D10): runs `Device::tick`, commits what it purged, and so also runs a
/// checkpoint that the 1 s limit held back, now that at least 1 s has passed. Returns what
/// `Device::tick` does.
pub fn tick(store: &mut Store, dev: &mut Device, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<crate::Event>, StoreError> {
    let evs = dev.tick(now_ms, rng);
    commit(store, dev, &[], now_ms, rng)?;
    Ok(evs)
}

/// The app goes to the background (D10): checkpoint at once, whatever the limit.
pub fn background(store: &mut Store, now_ms: u64) -> Result<(), StoreError> {
    store.checkpoint(now_ms)
}

/// Takes every committed outgoing envelope, oldest first, and deletes them from the outbox.
pub fn release(store: &mut Store) -> Result<Vec<[u8; ENVELOPE_LEN]>, StoreError> {
    let rows: Vec<Vec<u8>> = {
        let mut st = store.conn().prepare("SELECT envelope FROM outbox ORDER BY out_id")?;
        st.query_map([], |r| r.get(0))?.collect::<Result<Vec<Vec<u8>>, _>>()?
    };
    if rows.is_empty() {
        // nothing to release: no transaction, so no extra commit on the receive path
        return Ok(Vec::new());
    }
    store.transaction(|tx, _| Ok(tx.execute("DELETE FROM outbox", [])?))?;
    let mut out = Vec::with_capacity(rows.len());
    for r in rows {
        out.push(<[u8; ENVELOPE_LEN]>::try_from(r.as_slice()).map_err(|_| StoreError::Corrupt("outbox envelope"))?);
    }
    Ok(out)
}

/// Reads the row-stored parts of the session layer (M3 decision 7) into `d`.
fn load_rows(store: &Store, d: &mut Device) -> Result<(), StoreError> {
    let sealer = store.sealer();
    {
        let mut st = store.conn().prepare("SELECT session_id, state_sealed, quiet_days, peer_account_id FROM session ORDER BY session_id")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, Vec<u8>>(3)?)))?;
        for row in rows {
            let (id, sealed, quiet, peer) = row?;
            let id: [u8; 16] = arr(&id, "session_id")?;
            let quiet = quiet.map(u32::try_from).transpose().map_err(|_| StoreError::Corrupt("session quiet_days"))?;
            let enc = sealer.open("session", "state_sealed", &id, &sealed)?;
            let mut s = crate::state::decode(enc.expose_secret()).map_err(|_| StoreError::Corrupt("session state"))?;
            d.committed.sessions.insert(id, session_mark(enc.expose_secret(), quiet));
            if let Some(q) = quiet {
                d.quiet.insert(id, q);
            }
            // the row says under which account it stands (M1a §6.9): a claim may have been proven,
            // or a request accepted, right before a stop
            s.peer_account = arr(&peer, "session peer_account_id")?;
            d.sessions.push(s);
        }
        // M1b §3.7 rule 2: days go on counting after a restart
        d.quiet_day_ms = match store.conn().query_row("SELECT last_ms FROM session_day WHERE id = 1", [], |r| r.get::<_, i64>(0)) {
            Ok(t) => Some(t as u64),
            Err(hp_store::sql::Error::QueryReturnedNoRows) => None,
            Err(e) => return Err(e.into()),
        };
        d.committed.quiet_day_ms = d.quiet_day_ms;
        // M1b §3.7 rules 1 and 7
        let mut st = store.conn().prepare("SELECT account_id, device_id, highest, renew FROM session_number")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?, r.get::<_, bool>(3)?)))?;
        for row in rows {
            let (acc, dev, highest, renew) = row?;
            let highest = u64::try_from(highest).map_err(|_| StoreError::Corrupt("session_number highest"))?;
            d.numbers.insert((arr(&acc, "session_number account")?, arr(&dev, "session_number device")?), crate::device::Numbers { highest, renew });
        }
        d.committed.numbers = d.numbers.clone();
        // a session that `hp-identity` stored with an accepted request brought its number with it
        for s in &d.sessions {
            let n = d.numbers.entry((s.peer_account, s.peer_device)).or_default();
            n.highest = n.highest.max(s.number);
        }
    }
    {
        let mut st = store.conn().prepare("SELECT hash, envelope, arrived_ms, tag, slot0, invite FROM held_envelope ORDER BY arrived_ms, rowid")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, Option<Vec<u8>>>(4)?, r.get::<_, bool>(5)?)))?;
        for row in rows {
            let (h, e, at, tag, slot0, invite) = row?;
            let slot0 = slot0.map(|t| arr(&t, "held envelope tag")).transpose()?;
            d.held.push(crate::device::HeldEnvelope { tag: tag as u64, env: Box::new(arr(&e, "held envelope")?), at_ms: at as u64, slot0, invite, by: Default::default() });
            d.committed.held.insert(arr(&h, "held hash")?);
        }
    }
    {
        let mut st = store.conn().prepare("SELECT hash, envelope, n, arrived_ms, tags FROM fragment")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?, r.get::<_, i64>(3)?, r.get::<_, Vec<u8>>(4)?)))?;
        let mut parts = Vec::new();
        for row in rows {
            let (h, env, n, at, tags) = row?;
            let h = arr(&h, "fragment hash")?;
            d.committed.fragments.insert(h, tags.clone());
            parts.push(crate::pending::StoredPart { hash: h, env: Box::new(arr(&env, "fragment")?), n: n as u64, at_ms: at as u64, tags });
        }
        d.pending = crate::pending::Pending::from_stored(parts).map_err(|_| StoreError::Corrupt("fragment"))?;
    }
    {
        let mut st = store.conn().prepare("SELECT hash, envelope, arrived_ms, invite FROM held_chunk ORDER BY rowid")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, i64>(2)?, r.get::<_, bool>(3)?)))?;
        for row in rows {
            let (h, env, at, invite) = row?;
            d.put_chunk(&arr(&env, "held chunk")?, at as u64, invite).ok_or(StoreError::Corrupt("held chunk"))?;
            d.committed.chunks.insert(arr(&h, "held chunk hash")?);
        }
    }
    {
        let mut st = store.conn().prepare("SELECT content_id, ck_sealed, arrived_ms, conv_id, sender_account FROM pending_content")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, Option<i64>>(2)?, r.get::<_, Vec<u8>>(3)?, r.get::<_, Vec<u8>>(4)?)))?;
        for row in rows {
            let (cid, sealed, at, conv, sender) = row?;
            let cid: [u8; 16] = arr(&cid, "pending content_id")?;
            let enc = sealer.open("pending_content", "ck_sealed", &cid, &sealed)?;
            let mut p = crate::persist::item::pointer_from(enc.expose_secret()).map_err(|_| StoreError::Corrupt("pending pointer"))?;
            // as for its session: the row's columns are what a proven claim moves
            (p.conv, p.sender_account) = (arr(&conv, "pending conversation")?, arr(&sender, "pending sender")?);
            p.fresh_ms = at.unwrap_or(0) as u64;
            d.committed.pointers.insert(cid, p.fresh_ms);
            d.pointers.insert(cid, p);
        }
    }
    {
        let mut st = store.conn().prepare("SELECT setup_id FROM seen_setup")?;
        let rows = st.query_map([], |r| r.get::<_, Vec<u8>>(0))?;
        for row in rows {
            let k: [u8; 16] = arr(&row?, "seen_setup")?;
            d.seen_setup.insert(k);
            d.committed.seen_setup.insert(k);
        }
    }
    {
        // M5a §2.5: the hold survives a restart; `HISTORY_RESUME` still counts from arrival
        let mut st = store.conn().prepare("SELECT setup_id, setup_sealed FROM held_setup ORDER BY arrived_ms, setup_id")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)))?;
        for row in rows {
            let (id, sealed) = row?;
            let id: [u8; 16] = arr(&id, "held_setup id")?;
            let enc = sealer.open("held_setup", "setup_sealed", &id, &sealed)?;
            let h = crate::persist::item::held_setup_from(enc.expose_secret()).map_err(|_| StoreError::Corrupt("held setup"))?;
            if h.setup_id != id {
                return Err(StoreError::Corrupt("held setup id"));
            }
            d.held_setups.push(h);
            d.committed.held_setups.insert(id);
        }
    }
    {
        let mut st = store.conn().prepare("SELECT session_id, n, content_sealed, arrived_ms FROM held_content ORDER BY session_id, n")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?, r.get::<_, Vec<u8>>(2)?, r.get::<_, i64>(3)?)))?;
        for row in rows {
            let (sid, n, sealed, at) = row?;
            let (sid, n): ([u8; 16], u64) = (arr(&sid, "held_content session")?, n as u64);
            let enc = sealer.open("held_content", "content_sealed", &kept_key(&sid, n), &sealed)?;
            d.held_content.push(crate::persist::item::held_content_from(sid, n, at as u64, enc.expose_secret()).map_err(|_| StoreError::Corrupt("held content"))?);
            d.committed.held_content.insert((sid, n));
        }
    }
    d.rebuild_hints();
    Ok(())
}

fn arr<const N: usize>(v: &[u8], what: &'static str) -> Result<[u8; N], StoreError> {
    <[u8; N]>::try_from(v).map_err(|_| StoreError::Corrupt(what))
}

/// Loads the committed state with its rows, or `None` if nothing was committed yet.
pub fn load(store: &Store, dik: XWingSecretKey, spk_id: u32, spk: XwhSecretKey) -> Result<Option<Device>, StoreError> {
    let sealed: Vec<u8> = match store.conn().query_row("SELECT blob_sealed FROM engine_state WHERE id = 1", [], |r| r.get(0)) {
        Ok(v) => v,
        Err(hp_store::sql::Error::QueryReturnedNoRows) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let blob = store.sealer().open(TABLE, COLUMN, &ROW, &sealed)?;
    let rest = blob.expose_secret();
    let mut d = if rest.first() == Some(&0x04) {
        let mut d = Device::load_rest(rest, dik, spk_id, spk).map_err(|_| StoreError::Corrupt("engine_state"))?;
        load_rows(store, &mut d)?;
        d
    } else {
        // everything in the blob (`Device::save`): load it; the next commit writes rows
        Device::load(rest, dik, spk_id, spk).map_err(|_| StoreError::Corrupt("engine_state"))?
    };
    {
        let mut st = store.conn().prepare("SELECT hash, seen_ms, late_ack_sealed FROM seen_envelope")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?, r.get::<_, Option<Vec<u8>>>(2)?)))?;
        for row in rows {
            let (h, at, late) = row?;
            let h = arr::<16>(&h, "seen_envelope hash")?;
            d.restore_seen(h, at as u64);
            if let Some(a) = late {
                let a = store.sealer().open("seen_envelope", "late_ack_sealed", &h, &a)?;
                d.restore_late_ack(h, hp_crypto::SecretBytes::from_array(arr::<16>(a.expose_secret(), "late ack")?));
            }
        }
    }
    {
        let mut st = store.conn().prepare(
            "SELECT c.peer_account_id, m.message_id, m.sender_account_id, m.sender_device_id, m.body, m.sent_ms FROM message m JOIN conversation c ON c.conv_id = m.conv_id",
        )?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, Vec<u8>>(2)?, r.get::<_, Vec<u8>>(3)?, r.get::<_, Vec<u8>>(4)?, r.get::<_, i64>(5)?)))?;
        for row in rows {
            let (peer, id, sa, sd, body, sent_ms) = row?;
            // z1 (orch's ruling, 2026-12-16): one row whose content does not decode (an own object
            // stored before `send_content` checked it) must not cost the whole account. It loads
            // without parents, with `sent_ms` from its column, and is counted; the driver traces
            // the count, never the content. The database is sealed and authenticated, so such a
            // row can only come from our own code: this hides no tampering.
            let (sent_ms, parents) = match ContentObject::decode(&body) {
                Ok(obj) => (obj.sent_ms, obj.parents.clone()),
                Err(_) => {
                    d.unreadable_rows += 1;
                    (sent_ms as u64, Vec::new())
                }
            };
            let node = Node { sent_ms, parents, sender_account: arr(&sa, "sender_account_id")?, sender_device: arr(&sd, "sender_device_id")?, content: body };
            d.restore_message(arr(&peer, "peer_account_id")?, arr(&id, "message_id")?, node);
        }
    }
    Ok(Some(d))
}
