//! What this device knows of the backup's posts to the mailboxes (M5a §6.1; orch, 2026-12-22):
//! what the last one held, whose changes since then no post covers yet, and the names of new posts.
//! When to post, and sending, are the node's.
//!
//! **No "changed" mark.** The contents now are compared, as digests, with those of the last post.
//! That survives a stop at any point and misses no kind of change. There are two digests, over
//! everything before anything is left out for its size, in a canonical order:
//! - **user:** what the user decides, and what follows from it: contacts with their nickname,
//!   verified flag and `reintro_secret`, blocks, the own address key set, mailboxes, reusable
//!   invites, settings, the manifest floor, "Open now";
//! - **drift:** what moves by itself: a contact's name, address key set, devices and whether the user
//!   has answered, an invite's work level and prekeys, who came by which way, marks, the list behind
//!   the link, who has blocked the user. Alone it is posted at most once a day.
//!
//! Neither holds the post's order or week, nor the contacts' order by activity, so a chat never
//! shows in them. How many contacts cannot be backed up yet is left out too.
//!
//! **Whose change it is.** `backup_state.seen_user` is the user digest that posts and other own
//! devices' changes explain. Contents that differ from it are this device's own change, which only
//! its own post covers; anything unexplained counts as own, so an error here can only post once
//! too often. Other devices' changes wait in `backup_heard`, one row per maker, until a full post
//! covers them. A retag covers nothing: it moves the old contents.
//!
//! Nothing here logs.

use hp_crypto::hash;
use hp_store::sql::{params, Connection, OptionalExtension, Transaction};
use hp_store::Store;
use hp_wire::backup::AccountBackupV2;
use hp_wire::consts::{BACKUP_PIECE_DATA_MAX, BACKUP_V2_MAX, BACKUP_V2_SEAL_OVERHEAD};
use hp_wire::sync::{sync_kind, OpId, SyncBody};
use zeroize::Zeroizing;

use crate::account::{arr, txn, Account};
use crate::backup::{contents_v2, week_of, LastPost};
use crate::error::{IdentityError, Result};
use crate::syncstore::{self, backup_posts, BackupPost, Dev, OwnDevices};

/// The contents of the backup as the store holds them, as digests (module docs).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Digests {
    pub user: [u8; 32],
    pub drift: [u8; 32],
    /// How many pieces a full post of it has.
    pub pieces: u8,
}

/// Whether an op of `kind` can change what the user decides of the backup's contents (§6.1, §6.2).
/// An invite's new prekey only moves by itself: no device waits for a post of it.
pub fn changes_backup(kind: u8) -> bool {
    use sync_kind::*;
    matches!(
        kind,
        CONTACT_ADDED | CONTACT_UPDATE | CONTACT_REMOVED | BLOCK | UNBLOCK | AKS_UPDATE | INVITE_CREATED | INVITE_CHANGED | INVITE_REVOKED | SETTING | MAILBOX_CHOICE | DOOR_OPENED
    )
}

/// Whether an op of `kind` is about an invite.
pub(crate) fn about_invite(kind: u8) -> bool {
    matches!(kind, sync_kind::INVITE_CREATED | sync_kind::INVITE_CHANGED | sync_kind::INVITE_REVOKED)
}

/// A reusable invite's state, label and expiry.
type InviteDecided = (i64, Option<String>, i64);

/// What the user digest holds of the invite that `body` is about, as the store has it now: `None`
/// for a single-use one, which is never in the backup, and for an op about something else.
pub(crate) fn invite_decided(conn: &Connection, body: &SyncBody) -> Result<Option<InviteDecided>> {
    let tag = match body {
        SyncBody::InviteCreated(r) | SyncBody::InviteChanged(r) => &r.invite_tag,
        SyncBody::InviteRevoked { invite_tag } => invite_tag,
        _ => return Ok(None),
    };
    Ok(conn.query_row("SELECT state, label, expiry_min FROM invite WHERE invite_tag = ?1 AND kind = 2", [&tag[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?)
}

/// The digests of the contents now.
pub fn digests(store: &Store, account: &Account) -> Result<Digests> {
    // the order and the time are not in the digests: any will do
    digests_of(&contents_v2(store, account, 1, account.device.device_id, 0)?)
}

/// Bytes with their length in front, so that no two contents run together.
fn put(v: &mut Vec<u8>, b: &[u8]) {
    v.extend_from_slice(&(b.len() as u32).to_be_bytes());
    v.extend_from_slice(b);
}

/// The digests of `b`, before [`crate::backup::fit_v2`].
pub fn digests_of(b: &AccountBackupV2) -> Result<Digests> {
    let (mut user, mut drift) = (Zeroizing::new(Vec::with_capacity(b.body_len())), Zeroizing::new(Vec::with_capacity(b.body_len())));
    put(&mut user, &b.own_aks.encode()?);
    let mut contacts: Vec<_> = b.contacts.iter().collect();
    contacts.sort_by_key(|c| c.account_id);
    put(&mut user, b"contacts");
    for c in contacts {
        put(&mut user, &c.account_id);
        put(&mut user, &c.nickname.0);
        put(&mut user, &[u8::from(c.verified)]);
        put(&mut user, c.reintro_secret.as_ref().map_or(&[][..], |k| &k.expose_secret()[..]));
        put(&mut drift, &c.account_id);
        put(&mut drift, &c.name.0);
        put(&mut drift, &[u8::from(c.unanswered)]);
        put(&mut drift, &Zeroizing::new(c.aks.encode()?));
        let mut devices = c.device_ids.clone();
        devices.sort_unstable();
        put(&mut drift, &devices.concat());
    }
    let mut blocks: Vec<_> = b.blocks.iter().collect();
    blocks.sort_by_key(|x| x.order());
    put(&mut user, b"blocks");
    for x in blocks {
        put(&mut user, &x.order());
        put(&mut user, &x.blocked_ms.to_be_bytes());
        put(&mut user, &[x.source, u8::from(x.again)]);
        put(&mut user, x.secret.expose_secret());
    }
    let mut mailboxes: Vec<_> = b.mailboxes.iter().collect();
    mailboxes.sort_by_key(|m| m.slot);
    put(&mut user, b"mailboxes");
    for m in mailboxes {
        put(&mut user, &[m.slot, m.state]);
        put(&mut user, &m.account_id);
        put(&mut user, m.key.expose_secret());
    }
    let mut invites: Vec<_> = b.invites.iter().collect();
    invites.sort_by_key(|i| i.invite_tag);
    put(&mut user, b"invites");
    put(&mut drift, b"invites");
    for i in invites {
        put(&mut user, &i.invite_tag);
        put(&mut user, i.seed.expose_secret());
        put(&mut user, i.access_key.as_ref().map_or(&[][..], |k| &k.expose_secret()[..]));
        put(&mut user, i.key_secret.as_ref().map_or(&[][..], |k| &k.expose_secret()[..]));
        put(&mut user, &i.label.0);
        put(&mut user, &i.created_ms.to_be_bytes());
        put(&mut user, &i.expiry_min.to_be_bytes());
        put(&mut user, &[i.state]);
        put(&mut drift, &i.invite_tag);
        put(&mut drift, &[i.min_work]);
    }
    let mut prekeys: Vec<_> = b.invite_prekeys.iter().collect();
    prekeys.sort_by_key(|p| (p.invite_tag, p.prekey_id));
    put(&mut drift, b"prekeys");
    for p in prekeys {
        put(&mut drift, &p.invite_tag);
        put(&mut drift, &p.prekey_id.to_be_bytes());
        put(&mut drift, &p.created_s.to_be_bytes());
        put(&mut drift, p.seed.expose_secret());
        for t in [p.superseded_ms, p.delete_after_ms] {
            put(&mut drift, &t.unwrap_or(0).to_be_bytes());
        }
    }
    put(&mut user, b"settings");
    for s in &b.settings {
        let (k, v) = crate::restore::setting_row(s)?;
        put(&mut user, k.as_bytes());
        put(&mut user, &v);
    }
    put(&mut user, &b.manifest_floor.to_be_bytes());
    put(&mut user, b"ops");
    put(&mut drift, b"ops");
    for o in &b.ops {
        put(if o.body.kind() == sync_kind::DOOR_OPENED { &mut user } else { &mut drift }, &o.encode()?);
    }
    // the sealed size after the least active contacts made room (`fit_v2`)
    let sealed = b.padded_len().min(BACKUP_V2_MAX) + BACKUP_V2_SEAL_OVERHEAD;
    let pieces = u8::try_from(sealed.div_ceil(BACKUP_PIECE_DATA_MAX)).map_err(|_| IdentityError::InvalidInput("backup piece count"))?;
    Ok(Digests { user: hash(&user), drift: hash(&drift), pieces })
}

// ------------------------------------------------------------------------------- the state

/// `backup_state` (§7.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PostState {
    /// What the last post known here held, as far as this device can tell. `None`: this device
    /// was linked and knows of no post yet.
    pub posted: Option<Digests>,
    /// The user digest that posts and other own devices' changes explain (module docs).
    pub seen_user: [u8; 32],
    /// The counter of this device's last full post.
    pub full_counter: Option<u64>,
    /// Since when the drift digest is known to differ from the last post's.
    pub drift_since_ms: Option<u64>,
}

/// The state, `None` when this account's backup was never posted as far as this device knows.
pub fn state(conn: &Connection) -> Result<Option<PostState>> {
    type Row = (Option<Vec<u8>>, Option<Vec<u8>>, Option<u8>, Vec<u8>, Option<i64>, Option<i64>);
    let r: Option<Row> = conn
        .query_row("SELECT user_digest, drift_digest, pieces, seen_user, full_counter, drift_since_ms FROM backup_state WHERE id = 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
        })
        .optional()?;
    let Some((user, drift, pieces, seen, full, since)) = r else { return Ok(None) };
    let posted = match (user, drift, pieces) {
        (Some(u), Some(d), Some(pieces)) => Some(Digests { user: arr(&u, "backup_state")?, drift: arr(&d, "backup_state")?, pieces }),
        _ => None,
    };
    let pos = |v: Option<i64>| v.map(|v| v.max(0) as u64);
    Ok(Some(PostState { posted, seen_user: arr(&seen, "backup_state")?, full_counter: pos(full), drift_since_ms: pos(since) }))
}

fn set_posted(tx: &Transaction<'_>, d: &Digests) -> Result<()> {
    tx.execute(
        "INSERT INTO backup_state (id, user_digest, drift_digest, pieces, seen_user) VALUES (1, ?1, ?2, ?3, ?1) \
         ON CONFLICT (id) DO UPDATE SET user_digest = excluded.user_digest, drift_digest = excluded.drift_digest, pieces = excluded.pieces, seen_user = excluded.seen_user, drift_since_ms = NULL",
        params![&d.user[..], &d.drift[..], d.pieces],
    )?;
    Ok(())
}

/// Notes at the periodic check since when the drift differs from the last post's, or that it does
/// not any more.
pub fn note_drift(store: &mut Store, now: &Digests, now_ms: u64) -> Result<()> {
    let Some(PostState { posted: Some(p), drift_since_ms, .. }) = state(store.conn())? else { return Ok(()) };
    let since = if now.drift == p.drift { None } else { Some(drift_since_ms.filter(|t| !crate::due::ahead(*t, now_ms)).unwrap_or(now_ms)) };
    if since != drift_since_ms {
        txn(store, |tx, _| Ok(tx.execute("UPDATE backup_state SET drift_since_ms = ?1 WHERE id = 1", [since.map(|t| t as i64)])?))?;
    }
    Ok(())
}

// ------------------------------------------------------------------- other devices' changes

/// The highest full post known, by its op.
fn highest_full(conn: &Connection) -> Result<Option<OpId>> {
    Ok(backup_posts(conn)?.iter().filter_map(|p| p.full.map(|(counter, _)| OpId { counter, device_id: p.id.device_id })).max())
}

/// Another own device's change was applied here, in the same transaction: it waits for a post.
/// `counter` is its op's, or `None` for a change that came without one (the own manifest).
pub fn heard(tx: &Transaction<'_>, maker: &Dev, counter: Option<u64>, now_ms: u64) -> Result<()> {
    let known = highest_full(tx)?;
    let (kc, kd) = (known.map(|k| k.counter as i64), known.map(|k| k.device_id.to_vec()));
    // the wait runs from the first change of it that no post covers, so that further ones do not
    // put it off; what covers it is judged from the last
    tx.execute(
        "INSERT INTO backup_heard (maker, counter, heard_ms, known_counter, known_device) VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT (maker) DO UPDATE SET counter = CASE WHEN excluded.counter IS NULL OR counter IS NULL THEN NULL ELSE max(counter, excluded.counter) END, \
         known_counter = excluded.known_counter, known_device = excluded.known_device",
        params![&maker[..], counter.map(|c| c as i64), now_ms as i64, kc, kd],
    )?;
    Ok(())
}

/// A change of another own device that waits for a post.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Heard {
    pub maker: Dev,
    pub counter: Option<u64>,
    /// When the first of it was applied here.
    pub heard_ms: u64,
    /// The highest full post known when the last of it was applied.
    pub known: Option<OpId>,
}

/// The changes no post is known to cover, the oldest first.
pub fn waiting(conn: &Connection) -> Result<Vec<Heard>> {
    type Row = (Vec<u8>, Option<i64>, i64, Option<i64>, Option<Vec<u8>>);
    let mut st = conn.prepare("SELECT maker, counter, heard_ms, known_counter, known_device FROM backup_heard ORDER BY heard_ms, maker")?;
    let rows: Vec<Row> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)))?.collect::<core::result::Result<_, _>>()?;
    rows.into_iter()
        .map(|(m, c, ms, kc, kd)| {
            let known = match (kc, kd) {
                (Some(c), Some(d)) => Some(OpId { counter: c.max(0) as u64, device_id: arr(&d, "backup_heard")? }),
                _ => None,
            };
            Ok(Heard { maker: arr(&m, "backup_heard")?, counter: c.map(|c| c.max(0) as u64), heard_ms: ms.max(0) as u64, known })
        })
        .collect()
}

/// Whether a full post covers `h` (orch): one higher than any known when the change was applied;
/// or, when the maker's post arrived before its change, that post, if it was the highest one known
/// then. A lower one does not count: a restore picks the higher, which may lack the change (two
/// devices that post at the same time).
fn covers(p: &BackupPost, h: &Heard) -> bool {
    let Some((counter, _)) = p.full else { return false };
    let id = OpId { counter, device_id: p.id.device_id };
    h.known.is_none_or(|k| id > k) || (h.known == Some(id) && id.device_id == h.maker && h.counter.is_some_and(|c| counter > c))
}

/// After another own device's change was applied: `before` and `after` are the contents' digests
/// around it. What was explained before is explained with it; an own change not yet posted keeps
/// showing.
pub fn explained(store: &mut Store, before: &Digests, after: &Digests) -> Result<()> {
    let Some(st) = state(store.conn())? else { return Ok(()) };
    if st.seen_user != before.user || before.user == after.user {
        return Ok(());
    }
    txn(store, |tx, _| Ok(tx.execute("UPDATE backup_state SET seen_user = ?1 WHERE id = 1", [&after.user[..]])?))?;
    Ok(())
}

/// Whether the contents hold a change of this device's own that it has not posted.
pub fn own_change(st: Option<&PostState>, now: &Digests) -> bool {
    st.is_none_or(|s| s.seen_user != now.user)
}

/// Takes note of the posts known: once every waiting change is covered, the last post held what
/// this device holds, but for its own changes (orch: or its next check would post for nothing).
/// The drift is taken as posted only if it was seen to move before the post was made, or has not
/// moved: a contact's new set may have come after it. Returns the changes still waiting.
pub fn settle(store: &mut Store, now: &Digests) -> Result<Vec<Heard>> {
    let posts = backup_posts(store.conn())?;
    let all = waiting(store.conn())?;
    let left: Vec<Heard> = all.iter().filter(|h| !posts.iter().any(|p| covers(p, h))).copied().collect();
    let Some(st) = state(store.conn())? else { return Ok(left) };
    // this device's own posts are written with their digests
    let own: Option<Vec<u8>> = store.conn().query_row("SELECT device_id FROM device_self WHERE id = 1", [], |r| r.get(0)).optional()?;
    let last = posts.iter().filter(|p| own.as_deref() != Some(&p.id.device_id[..])).filter_map(|p| p.full.map(|f| f.1)).max();
    let taken = match (last, left.is_empty() && !own_change(Some(&st), now)) {
        (Some(ms), true) => {
            let drift = match st.posted {
                Some(p) if p.drift != now.drift && st.drift_since_ms.is_none_or(|t| ms <= t) => p.drift,
                _ => now.drift,
            };
            Some(Digests { drift, ..*now }).filter(|d| st.posted != Some(*d))
        }
        _ => None,
    };
    if taken.is_none() && left.len() == all.len() {
        return Ok(left);
    }
    txn(store, |tx, _| {
        for h in all.iter().filter(|h| !left.contains(h)) {
            tx.execute("DELETE FROM backup_heard WHERE maker = ?1", [&h.maker[..]])?;
        }
        if let Some(d) = &taken {
            let since = st.drift_since_ms.filter(|_| d.drift != now.drift);
            set_posted(tx, d)?;
            tx.execute("UPDATE backup_state SET drift_since_ms = ?1 WHERE id = 1", [since.map(|t| t as i64)])?;
        }
        Ok(())
    })?;
    Ok(left)
}

/// A device just linked by `by` (§2.5) knows of no post: its contents are explained, and it waits
/// for one as after a change of `by`'s, instead of posting in full at once (orch).
pub(crate) fn linked(store: &mut Store, account: &Account, by: &Dev, now_ms: u64) -> Result<()> {
    let d = digests(store, account)?;
    txn(store, |tx, _| {
        tx.execute("INSERT OR REPLACE INTO backup_state (id, seen_user) VALUES (1, ?1)", [&d.user[..]])?;
        heard(tx, by, None, now_ms)
    })
}

// ---------------------------------------------------------------------------------- posting

/// The account's last post as the ops tell it: the highest one's week and full post time.
pub fn last_post(conn: &Connection, now_ms: u64) -> Result<Option<LastPost>> {
    Ok(in_reach(conn, now_ms)?.first().map(|p| LastPost { full_ms: p.posted_ms, week: p.week }))
}

/// The posts not further ahead of the clock than any device takes ([`syncstore`]): one stored
/// under a clock that ran fast counts for nothing once it is right.
fn in_reach(conn: &Connection, now_ms: u64) -> Result<Vec<BackupPost>> {
    let last = week_of(now_ms).saturating_add(1);
    Ok(backup_posts(conn)?.into_iter().filter(|p| p.week <= last).collect())
}

/// The name of a full post made now (§6.1): its `sent_ms`, above every `posted_ms` known, and the
/// week that `sent_ms` lies in. At the turn of a week the raised time can be in the next one
/// already, and a post dated after its own week is ignored by every other device (orch).
pub fn name_post(conn: &Connection, now_ms: u64) -> Result<(u64, u32)> {
    let known = in_reach(conn, now_ms)?.iter().map(|p| p.posted_ms.max(p.full.map_or(0, |f| f.1))).max();
    let sent = now_ms.max(known.map_or(0, |k| k.saturating_add(1)));
    Ok((sent, week_of(sent)))
}

/// Takes the op id of a post before it is sealed: the blob holds it (§6.1). A stop after it
/// leaves a gap in the counters, which harms nothing.
pub fn reserve(store: &mut Store, account: &Account) -> Result<OpId> {
    txn(store, |tx, _| syncstore::next_id_in(tx, account.device.device_id))
}

/// A full post under the reserved `id`, named by [`name_post`]: its `BackupPosted` op, waiting for
/// the other own devices, and what it held. In the transaction that hands its pieces over, so a
/// stop leaves either no trace of the post or all of it.
pub fn record_full(tx: &Transaction<'_>, own: &OwnDevices, id: OpId, name: (u64, u32), d: &Digests, now_ms: u64) -> Result<()> {
    let (sent_ms, week) = name;
    syncstore::put_backup_posted(tx, own, id, week, sent_ms, now_ms)?;
    set_posted(tx, d)?;
    tx.execute("UPDATE backup_state SET full_counter = ?1 WHERE id = 1", [id.counter as i64])?;
    // a change applied since the contents were read still differs from them, and is posted next
    tx.execute("DELETE FROM backup_heard", [])?;
    Ok(())
}

/// A retag to `to_week` of the full post made at `full_ms` (§6.1). Its op repeats that time, so
/// that nobody takes it for a post of new contents.
pub fn record_retag(tx: &Transaction<'_>, own: &OwnDevices, to_week: u32, full_ms: u64, now_ms: u64) -> Result<OpId> {
    let id = syncstore::next_id_in(tx, own.device)?;
    syncstore::put_backup_posted(tx, own, id, to_week, full_ms, now_ms)?;
    Ok(id)
}
