//! Mailbox duty and the owner's mailbox choice over the store (M5a §5.1, §5.2, §5.4, §5.6;
//! ALGORITHMS §10): the rows, the rules and the sync ops that the engine's duty driver calls. SQL
//! and rules only: no networking, no clock, no logging (account ids and keys stay out of traces).
//!
//! **Mailbox side.** [`on_ask`] answers a contact's `MailboxAsk` and stores the duty through a
//! `MailboxDuty` op (kind 17), so the account's other devices serve too; [`on_release`],
//! [`owner_seen`] and [`duty_tick`] (idle release after `MAILBOX_OWNER_IDLE`, and forgetting a
//! released duty once its bucket holds nothing) keep it; [`duties`] lists what the router serves.
//! A block ends the duty and deletes its bucket (`account::block`, and a synced `Block`).
//!
//! **Owner side.** [`record_seen`] and [`record_met`] keep the presence rings of ALGORITHMS §10
//! (`contact_presence`); [`presence_ops`] sends them to the own devices (kind 20), where
//! [`merge_presence`] merges them. [`choice_due`] and [`choose_now`] run the choice
//! ([`crate::mailbox`]) and [`crate::account::apply_mailbox_plan`], and make a `MailboxChoice` op
//! (kind 15) for each slot that changed; [`on_answer`] takes a mailbox's answer; an accepted
//! mailbox's key reaches the address key set by [`crate::account::mailbox_update_tick`].
//!
//! **Decisions the spec left open** (recorded in M5a §5.2 and §5.4):
//! - A duty's `accepted_ms` is the `sent_ms` of the ask it accepted, never later than the
//!   mailbox's clock. An ask from an owner already served replaces the key and the slot only if
//!   its `sent_ms` (so bounded) is not older, so a late copy of an older ask changes nothing. A
//!   release ends the duty only if its `sent_ms` (so bounded) is later than `accepted_ms`.
//! - The mailbox storage is at its cap when the bytes of every owner bucket reach
//!   [`total_cap`]: the platform's cap, and never more than 10 % of the free disk the platform
//!   reports (read every `MAILBOX_FREE_DISK_EVERY` by the caller).
//! - Two own devices' `MailboxChoice` rows for one slot naming different accounts: the row with
//!   the newer `asked_ms` stands, a tie to the lower account id (orch's ruling). An op that loses
//!   is not stored and the slot's row is made again here with a new id, so last writer wins
//!   brings every own device to the same row. Rows naming the same account: last writer wins
//!   (orch's ruling), and the mailbox is asked again when the key differs, so it holds the key
//!   the owner keeps. One account in two slots: the row with the older `asked_ms` goes (a tie:
//!   the higher slot).

use std::collections::BTreeMap;

use hp_store::sql::{params, Connection, OptionalExtension, Transaction};
use hp_store::{BucketKind, ColumnSealer, Store};
use hp_wire::consts::{
    ACCOUNT_ID_LEN, MAILBOX_ACCEPT_WITHIN, MAILBOX_ANSWER_SKEW, MAILBOX_ANSWER_WAIT, MAILBOX_CHOICE_EVERY, MAILBOX_FULL_FOR, MAILBOX_OWNER_IDLE, MAILBOX_QUOTA_PER_OWNER, MAILBOX_SEEN_SYNC_EVERY, MAILBOX_UNNAMED_FOR, MAILBOX_HOLD_EPOCHS, TAG_EPOCH,
    MAILBOX_TOTAL_CAP_FREE_DISK_PERCENT, MAILBOX_UNREACHABLE,
};
use hp_wire::devrecord::{MailboxDuty, MailboxOwn};
use hp_wire::sync::{ContactPresence, MailboxAnswer, MailboxAsk, MailboxRelease, SyncBody, SyncOp};
use hp_wire::SecretKey32;
use rand_core::CryptoRng;
use subtle::ConstantTimeEq;

use crate::account::{self, arr, txn};
use crate::aks;
use crate::due::due;
use crate::error::{IdentityError, Result};
use crate::mailbox::{self, Candidate, Presence};
use crate::syncrepair::{released_mailbox_choice, SyncHashKey};
use crate::syncstore::{self, OwnDevices, Sealing};

type Acc = [u8; ACCOUNT_ID_LEN];

const HOUR_MS: u64 = 3_600_000;
/// `mailbox_duty.state`.
pub const SERVING: u8 = 1;
const RELEASED: u8 = 2;
/// `mailbox_own.state`.
const ASKED: u8 = 1;
const ACTIVE: u8 = 2;
/// `settings` key: when the choice last ran here (u64 BE, ms).
const SETTING_CHOICE: &str = "mailbox_choice_ms";

fn ms(d: core::time::Duration) -> u64 {
    d.as_millis() as u64
}

fn copy_key(k: &SecretKey32) -> SecretKey32 {
    SecretKey32::from_bytes(*k.expose_secret())
}

fn same_key(a: &SecretKey32, b: &SecretKey32) -> bool {
    bool::from(a.expose_secret()[..].ct_eq(&b.expose_secret()[..]))
}

fn blocked(conn: &Connection, acc: &Acc) -> Result<bool> {
    Ok(conn.query_row("SELECT 1 FROM blocklist WHERE account_id = ?1", [&acc[..]], |_| Ok(())).optional()?.is_some())
}

/// A final contact (not provisional) that is not blocked: who may ask, and who may be chosen.
/// Whether a `ContactRemoved` for `acc` stands here and it has not become a contact again.
fn removed(conn: &Connection, acc: &Acc) -> Result<bool> {
    let q = "SELECT 1 FROM sync_lww WHERE kind = ?1 AND key = ?2 AND NOT EXISTS (SELECT 1 FROM contact WHERE account_id = ?2)";
    Ok(conn.query_row(q, params![hp_wire::sync::sync_kind::CONTACT_REMOVED, &acc[..]], |_| Ok(())).optional()?.is_some())
}

fn final_contact(conn: &Connection, acc: &Acc) -> Result<bool> {
    let p: Option<i64> = conn.query_row("SELECT provisional FROM contact WHERE account_id = ?1", [&acc[..]], |r| r.get(0)).optional()?;
    Ok(p == Some(0) && !blocked(conn, acc)?)
}

/// What a mailbox op, an ask or an answer changed, for the node.
#[derive(Debug, Default)]
pub struct MailboxNews {
    /// `MailboxRelease { slot }` to send to every device of each account: an own mailbox row
    /// that another own device's op released or displaced here.
    pub release: Vec<(Acc, u8)>,
    /// `MailboxAsk`s to send again, to every device of each account: a row whose key another own
    /// device's op changed, so that the mailbox holds the key the owner keeps.
    pub ask: Vec<(Acc, MailboxAsk)>,
    /// The served owners changed: the router's duties are set again from [`duties`].
    pub duties_changed: bool,
    /// The own mailboxes changed: a mailbox update may be due
    /// ([`crate::account::mailbox_update_tick`]) and the backup is to be posted again.
    pub mailboxes_changed: bool,
    /// Slots whose row this device makes again ([`crate::syncstore::apply_op`] does it).
    pub(crate) reassert: Vec<u8>,
}

// =================================================================================== mailbox side

/// The mailbox storage's total cap (M5a §5.4): `platform_cap` (`MAILBOX_TOTAL_CAP_PHONE` or
/// `MAILBOX_TOTAL_CAP_DESKTOP`), and never more than `MAILBOX_TOTAL_CAP_FREE_DISK_PERCENT` of
/// `free_disk`, the free bytes the platform reports (read every `MAILBOX_FREE_DISK_EVERY`).
pub fn total_cap(platform_cap: u64, free_disk: u64) -> u64 {
    let share = u128::from(free_disk) * u128::from(MAILBOX_TOTAL_CAP_FREE_DISK_PERCENT) / 100;
    platform_cap.min(u64::try_from(share).unwrap_or(u64::MAX))
}

/// An owner this account serves, for the router (`mailbox_duty`).
#[derive(Debug)]
pub struct ServedDuty {
    pub owner: Acc,
    pub key: SecretKey32,
    pub slot: u8,
    /// `false` once released: the bucket keeps what it holds until expiry and takes nothing new.
    pub serving: bool,
    /// The bucket's quota: `min(asked, MAILBOX_QUOTA_PER_OWNER)` from the ask this device
    /// accepted (orch Q-6d-2). The quota is not in the `MailboxDuty` body (kind 17, 82 bytes), so a
    /// duty that reached this device only by sync has `MAILBOX_QUOTA_PER_OWNER` until the owner's
    /// ask reaches it (an ask goes to every device of the mailbox account).
    pub quota: u64,
    pub last_owner_seen_ms: u64,
}

/// The owner's `mailbox_duty` row as its sync body.
pub fn duty_row(conn: &Connection, sealer: &ColumnSealer, owner: &Acc) -> Result<Option<MailboxDuty>> {
    let row: Option<(Vec<u8>, u8, i64, i64, u8)> = conn
        .query_row("SELECT key_sealed, slot, accepted_ms, last_owner_seen_ms, state FROM mailbox_duty WHERE owner = ?1", [&owner[..]], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))
        })
        .optional()?;
    let Some((sealed, slot, accepted, seen, state)) = row else { return Ok(None) };
    let key = sealer.open_array::<32>("mailbox_duty", "key_sealed", owner, &sealed)?;
    Ok(Some(MailboxDuty {
        owner: *owner,
        key: SecretKey32::from_bytes(*key.expose_secret()),
        slot,
        accepted_ms: accepted.max(0) as u64,
        last_owner_seen_ms: seen.max(0) as u64,
        state,
    }))
}

/// Every duty, serving or released, by owner: what the router serves (`SetDuties`).
pub fn duties(store: &Store) -> Result<Vec<ServedDuty>> {
    let owners: Vec<Vec<u8>> = {
        let mut st = store.conn().prepare("SELECT owner FROM mailbox_duty ORDER BY owner")?;
        let it = st.query_map([], |r| r.get(0))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let mut out = Vec::with_capacity(owners.len());
    for o in owners {
        let o: Acc = arr(&o, "mailbox_duty.owner")?;
        if let Some(d) = duty_row(store.conn(), store.sealer(), &o)? {
            let quota = duty_quota(store.conn(), &o)?;
            out.push(ServedDuty { owner: o, key: d.key, slot: d.slot, serving: d.state == SERVING, quota, last_owner_seen_ms: d.last_owner_seen_ms });
        }
    }
    Ok(out)
}

/// The quota kept for `owner`'s bucket (`mailbox_duty.quota`), at most `MAILBOX_QUOTA_PER_OWNER`.
fn duty_quota(conn: &Connection, owner: &Acc) -> Result<u64> {
    let q: Option<i64> = conn.query_row("SELECT quota FROM mailbox_duty WHERE owner = ?1", [&owner[..]], |r| r.get(0)).optional()?;
    Ok(q.map_or(MAILBOX_QUOTA_PER_OWNER, |q| (q.max(0) as u64).min(MAILBOX_QUOTA_PER_OWNER)))
}

/// The bucket quota of an owner this device serves now; `None` for a released duty or none (M5a
/// §6.1: whether its backup is taken).
pub fn serving_quota(conn: &Connection, owner: &Acc) -> Result<Option<u64>> {
    let state: Option<u8> = conn.query_row("SELECT state FROM mailbox_duty WHERE owner = ?1", [&owner[..]], |r| r.get(0)).optional()?;
    if state != Some(SERVING) {
        return Ok(None);
    }
    duty_quota(conn, owner).map(Some)
}

/// Ends the duty for `owner`, blocked or no longer a contact (§5.6). The caller deletes its bucket
/// after the commit. Returns whether there was one.
pub(crate) fn end_duty(tx: &Transaction<'_>, owner: &Acc) -> Result<bool> {
    Ok(tx.execute("DELETE FROM mailbox_duty WHERE owner = ?1", [&owner[..]])? > 0)
}

/// At a start, before the relay store goes back into the router: deletes every mailbox bucket whose
/// owner has no duty row. The bucket is in another file than the rows, so a stop between the
/// commit that ends a duty ([`end_duty`]: a block, a removed contact, a block that a backup brings)
/// and the bucket's deletion leaves it behind, with what it held for somebody blocked (§5.6). A
/// released duty keeps its row until its bucket holds nothing, so no bucket still in use goes.
/// Returns how many buckets went.
pub fn drop_ownerless_buckets(store: &mut Store) -> Result<u32> {
    let mut gone = 0;
    for owner in store.relay().owners(BucketKind::Mailbox)? {
        if store.conn().query_row("SELECT 1 FROM mailbox_duty WHERE owner = ?1", [&owner[..]], |_| Ok(())).optional()?.is_none() {
            store.relay().drop_bucket(BucketKind::Mailbox, &owner)?;
            gone += 1;
        }
    }
    Ok(gone)
}

/// Deletes every backup still kept for a blocked account, or for one that is neither a contact nor
/// served here (one that was removed): a deletion that failed, or a stop between the commit of the
/// block or the removal and [`drop_owner_bucket`] (§5.6). For the first upkeep after a start, and
/// once a day. Returns how many went.
pub fn drop_ownerless_backups(store: &mut Store) -> Result<usize> {
    let mut n = 0;
    for owner in store.relay().owners(BucketKind::Recovery)? {
        let kept: bool = store.conn().query_row(
            "SELECT NOT EXISTS (SELECT 1 FROM blocklist WHERE account_id = ?1) \
             AND (EXISTS (SELECT 1 FROM contact WHERE account_id = ?1) OR EXISTS (SELECT 1 FROM mailbox_duty WHERE owner = ?1))",
            [&owner[..]],
            |r| r.get(0),
        )?;
        if !kept {
            store.relay().drop_bucket(BucketKind::Recovery, &owner)?;
            n += 1;
        }
    }
    Ok(n)
}

/// A `MailboxDuty` op (§4.2): the row by last writer wins, except that the owner's last sighting
/// is the later of the two, so that no own device releases an owner another one still sees. A
/// blocked owner is never served, nor one that was removed: an own device that had not heard of
/// the removal yet can still make such an op. An owner that is no contact here *yet* is.
pub(crate) fn apply_duty(tx: &Transaction<'_>, s: &mut Sealing<'_>, d: &MailboxDuty) -> Result<MailboxNews> {
    let mut news = MailboxNews::default();
    if blocked(tx, &d.owner)? || removed(tx, &d.owner)? {
        return Ok(news);
    }
    let old = duty_row(tx, s.sealer, &d.owner)?;
    let seen: Option<i64> = tx.query_row("SELECT last_owner_seen_ms FROM mailbox_duty WHERE owner = ?1", [&d.owner[..]], |r| r.get(0)).optional()?;
    let seen = seen.map_or(d.last_owner_seen_ms, |v| (v.max(0) as u64).max(d.last_owner_seen_ms));
    let sealed = s.sealer.seal(&mut *s.rng, "mailbox_duty", "key_sealed", &d.owner, d.key.expose_secret())?;
    tx.execute(
        "INSERT INTO mailbox_duty (owner, key_sealed, slot, accepted_ms, last_owner_seen_ms, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6) \
         ON CONFLICT (owner) DO UPDATE SET key_sealed = excluded.key_sealed, slot = excluded.slot, accepted_ms = excluded.accepted_ms, \
         last_owner_seen_ms = excluded.last_owner_seen_ms, state = excluded.state",
        params![&d.owner[..], sealed, d.slot, d.accepted_ms as i64, seen as i64, d.state],
    )?;
    // another ask than the one held: the owner's sets count from here
    if old.is_none_or(|o| o.accepted_ms != d.accepted_ms || o.slot != d.slot || !same_key(&o.key, &d.key)) {
        named_from_here(tx, s.sealer, &d.owner)?;
    }
    news.duties_changed = true;
    Ok(news)
}

fn put_duty(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, d: MailboxDuty, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<()> {
    syncstore::make_op(store, hk, own, SyncBody::MailboxDuty(d), now_ms, rng)?;
    Ok(())
}

/// Deletes what this device keeps for `owner`, after the commit of a block or a removal: its
/// mailbox bucket, and the backup kept for it (M5a §6.1; orch). An error is not the caller's: what was decided stands in the main store, and a
/// block that reported one would not be carried out. The router's own changes take the bundles out
/// of `relay.db` too, and a start deletes a bucket whose owner has no duty (§5.6); a backup that
/// stayed goes with the upkeep ([`drop_ownerless_backups`]).
pub(crate) fn drop_owner_bucket(store: &mut Store, owner: &Acc) {
    for kind in [BucketKind::Mailbox, BucketKind::Recovery] {
        let _ = store.relay().drop_bucket(kind, owner);
    }
}

/// What a received mailbox object makes this account send: the answer to its sender, the ask that
/// goes to it again, or a new choice's asks and releases.
#[derive(Clone, Copy, Default)]
pub struct MailboxSends<'a> {
    pub answer: Option<&'a MailboxAnswer>,
    pub again: Option<&'a MailboxAsk>,
    pub choice: Option<&'a ChoiceOutcome>,
}

/// A statement that the caller adds to the transaction that applies a received mailbox object (M5a
/// §7.7, `identity_pending`), with what the object makes this account send. When the object changes
/// nothing in the store (one that is ignored, or a `full` answered to an ask) it does not run, and
/// the caller ends the op in a transaction of its own.
pub type InMailbox<'a> = Option<&'a dyn Fn(&Transaction<'_>, &ColumnSealer, &mut dyn CryptoRng, MailboxSends<'_>) -> Result<()>>;

fn in_mailbox(tx: &Transaction<'_>, sealer: &ColumnSealer, rng: &mut dyn CryptoRng, then: InMailbox<'_>, sends: MailboxSends<'_>) -> Result<()> {
    if let Some(f) = then {
        f(tx, sealer, rng, sends)?;
    }
    Ok(())
}

/// What [`on_ask`] decided.
#[derive(Debug, PartialEq, Eq)]
pub enum AskOutcome {
    /// No answer: not a final contact (provisional, blocked or unknown), the own account, or an
    /// ask older than the one this account holds for that owner.
    Ignored,
    /// The answer to send to every device of the owner. On `accept` the duty is stored, and its
    /// `MailboxDuty` op waits for the own other devices.
    Answer(MailboxAnswer),
}

/// A `MailboxAsk` from `owner`, sent at `sent_ms` (§5.4). Accepted unless the mailbox storage is
/// at `cap` ([`total_cap`]); an owner already served keeps its place and is never refused. The
/// granted quota, `min(ask.quota, MAILBOX_QUOTA_PER_OWNER)`, is kept in the duty row (orch Q-6d-2).
/// An ask from a served owner that is not older than the held one replaces its key, slot and
/// quota (module docs); the same key, slot and quota again is answered without a new op. A released duty is taken up again like a new one.
#[allow(clippy::too_many_arguments)]
pub fn on_ask(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, owner: &Acc, ask: &MailboxAsk, sent_ms: u64, cap: u64, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<AskOutcome> {
    on_ask_in(store, hk, own, owner, ask, sent_ms, cap, now_ms, rng, None)
}

/// As [`on_ask`], with `then` in the transaction that accepts the ask.
#[allow(clippy::too_many_arguments)]
pub fn on_ask_in(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, owner: &Acc, ask: &MailboxAsk, sent_ms: u64, cap: u64, now_ms: u64, rng: &mut dyn CryptoRng, then: InMailbox<'_>) -> Result<AskOutcome> {
    if *owner == own.account || !final_contact(store.conn(), owner)? {
        return Ok(AskOutcome::Ignored);
    }
    let sent = sent_ms.min(now_ms);
    let quota = ask.quota.min(MAILBOX_QUOTA_PER_OWNER);
    let accept = AskOutcome::Answer(MailboxAnswer { slot: ask.slot, accept: true });
    let accepts = MailboxSends { answer: Some(&MailboxAnswer { slot: ask.slot, accept: true }), ..Default::default() };
    match duty_row(store.conn(), store.sealer(), owner)? {
        Some(d) if d.state == SERVING => {
            if sent < d.accepted_ms {
                return Ok(AskOutcome::Ignored);
            }
            if d.slot == ask.slot && same_key(&d.key, &ask.key) && duty_quota(store.conn(), owner)? == quota {
                // the owner asks again, so it counts on this mailbox: its sets count from here
                txn(store, |tx, sealer| {
                    named_from_here(tx, sealer, owner)?;
                    in_mailbox(tx, sealer, rng, then, accepts)
                })?;
                return Ok(accept);
            }
        }
        _ => {
            if store.relay().kind_used(BucketKind::Mailbox)? >= cap {
                return Ok(AskOutcome::Answer(MailboxAnswer { slot: ask.slot, accept: false }));
            }
        }
    }
    let d = MailboxDuty { owner: *owner, key: copy_key(&ask.key), slot: ask.slot, accepted_ms: sent, last_owner_seen_ms: now_ms, state: SERVING };
    txn(store, |tx, sealer| {
        syncstore::make_op_in(tx, sealer, rng, Some(hk), own, SyncBody::MailboxDuty(d), now_ms)?;
        // orch Q-6d-2: the asked quota, clamped, kept here only (the kind 17 body has no room for it)
        tx.execute("UPDATE mailbox_duty SET quota = ?2 WHERE owner = ?1", params![&owner[..], quota as i64])?;
        in_mailbox(tx, sealer, rng, then, accepts)
    })?;
    Ok(accept)
}

/// A `MailboxRelease` from `owner` (§5.4): the duty for that slot stops taking new bundles and
/// keeps what it holds until expiry. A release naming another slot changes nothing (the owner
/// asked this account again for a new slot since), and so does one not sent after the ask held
/// (`sent_ms`, never later than `now_ms`, against `accepted_ms`): bundles do not arrive in order.
/// One of the same ms as the ask loses to it: a duty kept for nothing costs a little space (until
/// the owner is idle, or its next release), one ended by mistake loses the owner's bundles, and the
/// owner still counts on it. Returns whether the duty was released.
#[allow(clippy::too_many_arguments)]
pub fn on_release(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, owner: &Acc, rel: &MailboxRelease, sent_ms: u64, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<bool> {
    on_release_in(store, hk, own, owner, rel, sent_ms, now_ms, rng, None)
}

/// As [`on_release`], with `then` in its last transaction: a stop before that leaves a release that
/// changes nothing more when it is applied again.
#[allow(clippy::too_many_arguments)]
pub fn on_release_in(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, owner: &Acc, rel: &MailboxRelease, sent_ms: u64, now_ms: u64, rng: &mut dyn CryptoRng, then: InMailbox<'_>) -> Result<bool> {
    let Some(mut d) = duty_row(store.conn(), store.sealer(), owner)? else { return Ok(false) };
    if d.slot != rel.slot || sent_ms.min(now_ms) <= d.accepted_ms {
        return Ok(false);
    }
    let serving = d.state == SERVING;
    if serving {
        d.state = RELEASED;
        put_duty(store, hk, own, d, now_ms, rng)?;
    }
    // the owner's own word, also for a duty that ended already: no set takes it up again
    // ([`owner_set`])
    txn(store, |tx, sealer| {
        tx.execute("UPDATE mailbox_duty SET unnamed_ms = NULL WHERE owner = ?1", [&owner[..]])?;
        in_mailbox(tx, sealer, rng, then, MailboxSends::default())
    })?;
    Ok(serving)
}

/// Notes the owner's highest set held now: only a higher one says anything about the duty held
/// ([`owner_set`]). A set carries no time, only its pair, and one sent again is no higher.
fn named_from_here(tx: &Transaction<'_>, sealer: &ColumnSealer, owner: &Acc) -> Result<()> {
    let pair = account::usable_aks_conn(tx, sealer, owner, 1)?.first().map_or((0, 0), |s| (s.manifest_version, s.aks_version));
    tx.execute("UPDATE mailbox_duty SET set_manifest = ?2, set_version = ?3, unnamed_ms = NULL WHERE owner = ?1", params![&owner[..], pair.0 as i64, pair.1 as i64])?;
    Ok(())
}

/// A set of `owner`'s was taken (§5.4, "A duty that the owner no longer counts on"; orch, issue #1,
/// 8005549779, point 4). If its highest set is higher than the one held when the ask was accepted
/// and doesn't name the duty's key, the owner no longer counts on this mailbox, or its release or
/// its ask with a new key was lost: the days of `MAILBOX_UNNAMED_FOR` begin. A higher set that names
/// the key ends them, and takes a duty up again that ended by them, if there is room under `cap` as
/// for an ask. With no higher set nothing begins: an owner that was away since the answer has not published the key yet. Returns whether
/// the duties changed.
#[allow(clippy::too_many_arguments)]
pub fn owner_set(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, owner: &Acc, cap: u64, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<bool> {
    let Some(d) = duty_row(store.conn(), store.sealer(), owner)? else { return Ok(false) };
    let Some(set) = account::current_aks(store, owner)? else { return Ok(false) };
    let (mv, v, unnamed): (i64, i64, Option<i64>) =
        store.conn().query_row("SELECT set_manifest, set_version, unnamed_ms FROM mailbox_duty WHERE owner = ?1", [&owner[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
    if (set.manifest_version, set.aks_version) <= (mv.max(0) as u64, v.max(0) as u64) {
        return Ok(false);
    }
    let named = set.mbox_keys.iter().any(|k| same_key(k, &d.key));
    let serving = d.state == SERVING;
    match (named, unnamed) {
        (true, Some(_)) => {
            if !serving {
                if !final_contact(store.conn(), owner)? || store.relay().kind_used(BucketKind::Mailbox)? >= cap {
                    return Ok(false);
                }
                put_duty(store, hk, own, MailboxDuty { state: SERVING, last_owner_seen_ms: now_ms, ..d }, now_ms, rng)?;
            }
            txn(store, |tx, _| Ok(tx.execute("UPDATE mailbox_duty SET unnamed_ms = NULL WHERE owner = ?1", [&owner[..]])?))?;
            Ok(!serving)
        }
        (false, None) if serving => {
            // from now on only a set higher than this one says anything else
            txn(store, |tx, sealer| {
                named_from_here(tx, sealer, owner)?;
                Ok(tx.execute("UPDATE mailbox_duty SET unnamed_ms = ?2 WHERE owner = ?1", params![&owner[..], now_ms as i64])?)
            })?;
            Ok(false)
        }
        _ => Ok(false),
    }
}

/// The owners, with their slots, whose sets have not named the duty's key for
/// `MAILBOX_UNNAMED_FOR` ([`owner_set`]): each hears once that this mailbox has ended it, and
/// [`end_unnamed`] ends it once that is on its way.
pub fn unnamed_owners(store: &Store, now_ms: u64) -> Result<Vec<(Acc, u8)>> {
    let mut st = store.conn().prepare("SELECT owner, slot, unnamed_ms FROM mailbox_duty WHERE state = ?1 AND unnamed_ms IS NOT NULL ORDER BY owner")?;
    let rows: Vec<(Vec<u8>, u8, i64)> = st.query_map([SERVING], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<core::result::Result<_, _>>()?;
    rows.into_iter().filter(|(_, _, at)| due((*at).max(0) as u64, ms(MAILBOX_UNNAMED_FOR), now_ms)).map(|(o, slot, _)| Ok((arr(&o, "mailbox_duty.owner")?, slot))).collect()
}

/// Whether `owner`'s duty ended by its sets ([`owner_set`]) and one that names the key may still be
/// on its way (`MAILBOX_HOLD_EPOCHS` after the end): the row stays until then, also with nothing in
/// its bucket, which a new mailbox's never has. The owner may count on it, having read the answer
/// to its ask late (orch, 8022094850).
fn late_set_may_come(conn: &Connection, owner: &Acc, now_ms: u64) -> Result<bool> {
    let at: Option<i64> = conn.query_row("SELECT unnamed_ms FROM mailbox_duty WHERE owner = ?1", [&owner[..]], |r| r.get(0)).optional()?.flatten();
    Ok(at.is_some_and(|at| !due(at.max(0) as u64, ms(MAILBOX_UNNAMED_FOR) + u64::from(MAILBOX_HOLD_EPOCHS) * ms(TAG_EPOCH), now_ms)))
}

/// Ends the duty of one of [`unnamed_owners`] as for an idle owner (a `MailboxDuty` op): the bucket
/// keeps what it holds until expiry. Returns whether it was one.
pub fn end_unnamed(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, owner: &Acc, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<bool> {
    if !unnamed_owners(store, now_ms)?.iter().any(|(o, _)| o == owner) {
        return Ok(false);
    }
    let Some(d) = duty_row(store.conn(), store.sealer(), owner)? else { return Ok(false) };
    put_duty(store, hk, own, MailboxDuty { state: RELEASED, ..d }, now_ms, rng)?;
    Ok(true)
}

/// A device of `owner` was seen (a link up, a hand-over): the duty's last sighting moves on, and
/// at most once per `MAILBOX_SEEN_SYNC_EVERY` a `MailboxDuty` op tells the own other devices, so
/// that none of them releases the owner as idle. Returns whether an op was made.
pub fn owner_seen(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, owner: &Acc, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<bool> {
    let Some(mut d) = duty_row(store.conn(), store.sealer(), owner)? else { return Ok(false) };
    if d.state != SERVING || !due(d.last_owner_seen_ms, ms(MAILBOX_SEEN_SYNC_EVERY), now_ms) {
        return Ok(false);
    }
    d.last_owner_seen_ms = now_ms;
    put_duty(store, hk, own, d, now_ms, rng)?;
    Ok(true)
}

/// The duties' timers (§5.4): an owner not seen for `MAILBOX_OWNER_IDLE` is released by the
/// mailbox itself (a `MailboxDuty` op); a released duty whose bucket holds nothing unexpired is
/// forgotten here, with its empty bucket (each own device by its own bucket), one that ended by the
/// owner's sets only after [`late_set_may_come`]. Returns whether the
/// duties changed.
pub fn duty_tick(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<bool> {
    let mut changed = false;
    for d in duties(store)? {
        if d.serving {
            if due(d.last_owner_seen_ms, ms(MAILBOX_OWNER_IDLE), now_ms) {
                let row = duty_row(store.conn(), store.sealer(), &d.owner)?.ok_or(IdentityError::Corrupt("mailbox_duty"))?;
                put_duty(store, hk, own, MailboxDuty { state: RELEASED, ..row }, now_ms, rng)?;
                changed = true;
            }
        } else if store.relay().bucket_empty(BucketKind::Mailbox, &d.owner, now_ms)? && !late_set_may_come(store.conn(), &d.owner, now_ms)? {
            txn(store, |tx, _| Ok(tx.execute("DELETE FROM mailbox_duty WHERE owner = ?1 AND state = ?2", params![&d.owner[..], RELEASED])?))?;
            // not the backup kept for it (§6.1): nobody is blocked or gone, and the owner may need it
            let _ = store.relay().drop_bucket(BucketKind::Mailbox, &d.owner);
            changed = true;
        }
    }
    Ok(changed)
}

// ===================================================================================== owner side

/// `hours, meets, unmetered, ring_hour` of a `contact_presence` row.
type RingsRow = (Vec<u8>, Vec<u8>, Vec<u8>, i64);

/// A contact's presence rings (`contact_presence`), as stored.
pub fn presence(conn: &Connection, acc: &Acc) -> Result<Option<Presence>> {
    let row: Option<RingsRow> = conn
        .query_row("SELECT hours, meets, unmetered, ring_hour FROM contact_presence WHERE account_id = ?1", [&acc[..]], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
        })
        .optional()?;
    let Some((h, m, u, ring)) = row else { return Ok(None) };
    Ok(Some(Presence { hours: arr(&h, "contact_presence.hours")?, meets: arr(&m, "contact_presence.meets")?, unmetered: arr(&u, "contact_presence.unmetered")?, ring_hour: ring.max(0) as u64 }))
}

fn put_presence(conn: &Connection, acc: &Acc, p: &Presence) -> Result<()> {
    conn.execute(
        "INSERT INTO contact_presence (account_id, hours, meets, unmetered, ring_hour) VALUES (?1, ?2, ?3, ?4, ?5) \
         ON CONFLICT (account_id) DO UPDATE SET hours = excluded.hours, meets = excluded.meets, unmetered = excluded.unmetered, ring_hour = excluded.ring_hour",
        params![&acc[..], &p.hours[..], &p.meets[..], &p.unmetered[..], p.ring_hour as i64],
    )?;
    Ok(())
}

fn contact_exists(conn: &Connection, acc: &Acc) -> Result<bool> {
    Ok(conn.query_row("SELECT 1 FROM contact WHERE account_id = ?1", [&acc[..]], |_| Ok(())).optional()?.is_some())
}

/// Loads `acc`'s rings brought to `now_ms` (empty if none), lets `f` change them and stores them.
/// Only for a contact; returns whether it is one.
fn with_presence(store: &mut Store, acc: &Acc, now_ms: u64, f: impl FnOnce(&mut Presence)) -> Result<bool> {
    let hour = now_ms / HOUR_MS;
    txn(store, |tx, _| {
        if !contact_exists(tx, acc)? {
            return Ok(false);
        }
        let mut p = presence(tx, acc)?.unwrap_or_else(|| Presence::new(hour));
        p.at(hour);
        f(&mut p);
        put_presence(tx, acc, &p)?;
        Ok(true)
    })
}

/// A device of contact `acc` answered or was seen now; `unmetered` when over an unmetered internet
/// link (ALGORITHMS §10, `hours` and `unmetered`). Returns whether `acc` is a contact.
pub fn record_seen(store: &mut Store, acc: &Acc, now_ms: u64, unmetered: bool) -> Result<bool> {
    with_presence(store, acc, now_ms, |p| p.seen(now_ms / HOUR_MS, unmetered))
}

/// One encounter with contact `acc` now: a radio link, and until radio exists a LAN link (V8).
pub fn record_met(store: &mut Store, acc: &Acc, now_ms: u64) -> Result<bool> {
    with_presence(store, acc, now_ms, |p| p.met(now_ms / HOUR_MS))
}

/// The mailboxes that a restore brings (§6.3) keep their places as if they had been heard from now: this
/// device has heard from nobody yet, and its first choice would release them all, before one could be
/// asked. The next choice is a day off, and one that stays silent goes after `MAILBOX_UNREACHABLE`.
pub(crate) fn restored_in(tx: &Transaction<'_>, now_ms: u64) -> Result<()> {
    let hour = now_ms / HOUR_MS;
    let ids: Vec<Vec<u8>> = tx.prepare("SELECT account_id FROM mailbox_own")?.query_map([], |r| r.get(0))?.collect::<core::result::Result<_, _>>()?;
    // an account without any gets its first ones at once
    if ids.is_empty() {
        return Ok(());
    }
    for id in ids {
        let acc: Acc = arr(&id, "account_id")?;
        if contact_exists(tx, &acc)? {
            let mut p = presence(tx, &acc)?.unwrap_or_else(|| Presence::new(hour));
            p.at(hour);
            p.seen(hour, false);
            put_presence(tx, &acc, &p)?;
        }
    }
    tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", params![SETTING_CHOICE, &now_ms.to_be_bytes()[..]])?;
    Ok(())
}

/// A `ContactPresence` from an own device (§5.2): merged into the contact's rings unless it is
/// ahead of the clock ([`Presence::merge_received`]). Only for a contact.
pub(crate) fn merge_presence(tx: &Transaction<'_>, c: &ContactPresence, now_ms: u64) -> Result<()> {
    if !contact_exists(tx, &c.account_id)? {
        return Ok(());
    }
    let hour = now_ms / HOUR_MS;
    let mut p = presence(tx, &c.account_id)?.unwrap_or_else(|| Presence::new(hour));
    p.merge_received(&Presence::from_wire(c), hour);
    put_presence(tx, &c.account_id, &p)
}

/// The daily `ContactPresence` ops (§5.2): one per contact with rings, brought to `now_ms`, each
/// with a new id from the sync clock. They are sent to the own other devices and not stored.
pub fn presence_ops(store: &mut Store, own: &OwnDevices, now_ms: u64) -> Result<Vec<SyncOp>> {
    let hour = now_ms / HOUR_MS;
    let ids: Vec<Vec<u8>> = {
        let mut st = store.conn().prepare("SELECT p.account_id FROM contact_presence p JOIN contact c ON c.account_id = p.account_id ORDER BY p.account_id")?;
        let it = st.query_map([], |r| r.get(0))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let mut out = Vec::with_capacity(ids.len());
    for id in ids {
        let acc: Acc = arr(&id, "contact_presence.account_id")?;
        let Some(mut p) = presence(store.conn(), &acc)? else { continue };
        p.at(hour);
        let op_id = syncstore::next_id(store, own)?;
        out.push(SyncOp { id: op_id, body: SyncBody::ContactPresence(p.to_wire(acc)) });
    }
    Ok(out)
}

/// Whether `p` has no hour seen in the last `MAILBOX_UNREACHABLE` (ALGORITHMS §10: "silent for
/// 72 h").
fn silent(p: Option<&Presence>, now_ms: u64) -> bool {
    let Some(p) = p else { return true };
    let mut p = p.clone();
    p.at(now_ms / HOUR_MS);
    let hours = MAILBOX_UNREACHABLE.as_secs().div_ceil(3600);
    !(0..hours).any(|i| p.hours.get((i / 8) as usize).is_some_and(|b| b >> (i % 8) & 1 == 1))
}

/// What the owner's choice remembers between runs, in memory: contacts that answered `full`, or
/// did not answer in `MAILBOX_ANSWER_WAIT`, are not chosen for `MAILBOX_FULL_FOR` (§5.2: "for
/// that day"). Lost at a restart: such a contact may be asked once more.
#[derive(Debug, Default)]
pub struct ChoiceMemory {
    full_until: BTreeMap<Acc, u64>,
}

impl ChoiceMemory {
    /// `acc` counts as full until `MAILBOX_FULL_FOR` from now.
    pub fn full(&mut self, acc: &Acc, now_ms: u64) {
        self.full_until.insert(*acc, now_ms.saturating_add(ms(MAILBOX_FULL_FOR)));
    }

    pub fn is_full(&self, acc: &Acc, now_ms: u64) -> bool {
        self.full_until.get(acc).is_some_and(|&u| now_ms < u && !crate::due::ahead(u, now_ms.saturating_add(ms(MAILBOX_FULL_FOR))))
    }

    fn prune(&mut self, now_ms: u64) {
        self.full_until.retain(|_, u| now_ms < *u);
    }
}

fn setting_u64(conn: &Connection, key: &str) -> Result<Option<u64>> {
    let v: Option<Vec<u8>> = conn.query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).optional()?;
    Ok(v.and_then(|b| <[u8; 8]>::try_from(b.as_slice()).ok()).map(u64::from_be_bytes))
}

/// Whether the choice is due (§5.2): a day after the last one here (`MAILBOX_CHOICE_EVERY`), an
/// ask unanswered for `MAILBOX_ANSWER_WAIT`, an active mailbox silent for
/// `MAILBOX_UNREACHABLE`, or a mailbox that the user has excluded since. The driver runs it on the own device [`mailbox::chooser`] names.
pub fn choice_due(store: &Store, now_ms: u64) -> Result<bool> {
    if setting_u64(store.conn(), SETTING_CHOICE)?.is_none_or(|last| due(last, ms(MAILBOX_CHOICE_EVERY), now_ms)) {
        return Ok(true);
    }
    for m in account::current_mailboxes(store)? {
        if !m.active && due(m.since_ms, ms(MAILBOX_ANSWER_WAIT), now_ms) {
            return Ok(true);
        }
        if is_excluded(store, &m.account_id)? {
            return Ok(true);
        }
        if m.active && silent(presence(store.conn(), &m.account_id)?.as_ref(), now_ms) {
            return Ok(true);
        }
    }
    Ok(false)
}

/// The contacts that may be chosen now (ALGORITHMS §10): final contacts, not blocked, not
/// excluded, not full today ([`ChoiceMemory`]) and not silent for `MAILBOX_UNREACHABLE`, with
/// their rings.
pub fn candidates(store: &Store, mem: &ChoiceMemory, now_ms: u64) -> Result<Vec<Candidate>> {
    let ids: Vec<Vec<u8>> = {
        let mut st = store.conn().prepare(
            "SELECT account_id FROM contact WHERE provisional = 0 AND account_id NOT IN (SELECT account_id FROM blocklist) \
             AND account_id NOT IN (SELECT account_id FROM mailbox_exclude) ORDER BY account_id",
        )?;
        let it = st.query_map([], |r| r.get(0))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let hour = now_ms / HOUR_MS;
    let mut out = Vec::new();
    for id in ids {
        let acc: Acc = arr(&id, "account_id")?;
        let p = presence(store.conn(), &acc)?;
        if mem.is_full(&acc, now_ms) || silent(p.as_ref(), now_ms) {
            continue;
        }
        let Some(mut p) = p else { continue };
        p.at(hour);
        out.push(Candidate { account_id: acc, presence: p });
    }
    Ok(out)
}

/// What a choice did: the asks to send (every device of each contact), the releases to send
/// (`MailboxRelease { slot }` to every device of each), and the `MailboxChoice` ops made.
#[derive(Debug, Default)]
pub struct ChoiceOutcome {
    pub asks: Vec<(Acc, MailboxAsk)>,
    pub releases: Vec<(Acc, u8)>,
}

/// Runs the choice now (§5.2, ALGORITHMS §10): asks unanswered for `MAILBOX_ANSWER_WAIT` count as
/// full; the candidates are scored and picked ([`mailbox::choose`]); the plan
/// ([`mailbox::plan`]) is applied ([`account::apply_mailbox_plan`]: a released key is held and
/// listened on, a new mailbox gets a fresh key); each changed slot gets a `MailboxChoice` op for
/// the own other devices, in one transaction with the rows: a row without its op would show in no
/// digest, and the own devices would disagree for good. The new keys reach the address key set only after `accept`
/// ([`on_answer`], [`account::mailbox_update_tick`]).
pub fn choose_now(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, mem: &mut ChoiceMemory, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<ChoiceOutcome> {
    choose_now_in(store, hk, own, mem, now_ms, rng, None)
}

/// As [`choose_now`], with `then` in the transaction that stores the choice.
fn choose_now_in(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, mem: &mut ChoiceMemory, now_ms: u64, rng: &mut dyn CryptoRng, then: InMailbox<'_>) -> Result<ChoiceOutcome> {
    mem.prune(now_ms);
    let current = account::current_mailboxes(store)?;
    for m in &current {
        if !m.active && due(m.since_ms, ms(MAILBOX_ANSWER_WAIT), now_ms) {
            mem.full(&m.account_id, now_ms);
        }
    }
    let picked = mailbox::choose(&candidates(store, mem, now_ms)?);
    let cur: Vec<(u8, Acc)> = current.iter().map(|m| (m.slot, m.account_id)).collect();
    let plan = mailbox::plan(&cur, &picked);
    txn(store, |tx, sealer| {
        // the releases first: such an op empties its slot here too (its key is held and listened on),
        // and would take the row and the key of the mailbox that is asked for the slot
        for (slot, _) in &plan.release {
            syncstore::make_op_in(tx, sealer, rng, Some(hk), own, SyncBody::MailboxChoice(released_mailbox_choice(*slot)?), now_ms)?;
        }
        let ask = mailbox::SlotPlan { ask: plan.ask.clone(), release: Vec::new() };
        let asks = account::apply_mailbox_plan_tx(tx, sealer, &ask, now_ms, rng)?;
        for (acc, ask) in &asks {
            let row = MailboxOwn { slot: ask.slot, account_id: *acc, key: copy_key(&ask.key), state: ASKED, asked_ms: now_ms, listen_until_epoch: None };
            syncstore::make_op_in(tx, sealer, rng, Some(hk), own, SyncBody::MailboxChoice(row), now_ms)?;
        }
        tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", params![SETTING_CHOICE, &now_ms.to_be_bytes()[..]])?;
        let out = ChoiceOutcome { asks, releases: plan.release.iter().map(|(slot, acc)| (*acc, *slot)).collect() };
        in_mailbox(tx, sealer, rng, then, MailboxSends { choice: Some(&out), ..Default::default() })?;
        Ok(out)
    })
}

/// What [`on_answer`] did.
#[derive(Debug)]
pub enum AnswerOutcome {
    /// Not an answer to one of our asks (another account in that slot, or none; an `accept` of an
    /// older ask).
    Ignored,
    /// Already active: nothing changed.
    Unchanged,
    /// The mailbox accepted: active from now (its `MailboxChoice` op made). Run
    /// [`account::mailbox_update_tick`] for its key to reach the address key set.
    Accepted,
    /// An `accept` for an ask that is too old to count (`MAILBOX_ACCEPT_WITHIN`): the same mailbox
    /// is asked again, with this ask, and its key goes into no set until it accepts that.
    AskedAgain(MailboxAsk),
    /// The mailbox is full: it is not chosen today, and the choice ran again.
    Replaced(ChoiceOutcome),
}

/// A `MailboxAnswer` from contact `from` (§5.2). `accept` makes an asked row active, with
/// `asked_ms` set to now (the 6d/6e seam, §6.4: `OwnMailbox::since_ms`); `full` marks the contact
/// full for today and chooses again, so another contact takes the slot. An `accept` for an ask that
/// is `MAILBOX_ACCEPT_WITHIN` old or more doesn't count: the mailbox is asked again, with the same key.
/// Nor does one that was sent (`sent_ms`, the mailbox's clock) more than `MAILBOX_ANSWER_SKEW` before
/// the newest ask: it was given to an older one. A `full` always counts.
#[allow(clippy::too_many_arguments)]
pub fn on_answer(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, mem: &mut ChoiceMemory, from: &Acc, answer: &MailboxAnswer, sent_ms: u64, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<AnswerOutcome> {
    on_answer_in(store, hk, own, mem, from, answer, sent_ms, now_ms, rng, None)
}

/// As [`on_answer`], with `then` in the transaction that makes the mailbox active, that asks it
/// again, or that stores the new choice.
#[allow(clippy::too_many_arguments)]
pub fn on_answer_in(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, mem: &mut ChoiceMemory, from: &Acc, answer: &MailboxAnswer, sent_ms: u64, now_ms: u64, rng: &mut dyn CryptoRng, then: InMailbox<'_>) -> Result<AnswerOutcome> {
    let Some(row) = slot_row(store.conn(), store.sealer(), answer.slot)? else { return Ok(AnswerOutcome::Ignored) };
    if row.account_id != *from {
        return Ok(AnswerOutcome::Ignored);
    }
    if !answer.accept {
        // §5.2: the first device of the contact to answer settles the ask
        if account::mailbox_accepted(store.conn(), answer.slot)? {
            return Ok(AnswerOutcome::Unchanged);
        }
        mem.full(from, now_ms);
        return Ok(AnswerOutcome::Replaced(choose_now_in(store, hk, own, mem, now_ms, rng, then)?));
    }
    // sent for an older ask. An ask of a clock that ran ahead says nothing about that: see below
    let asked_ms = row.asked_ms.max(account::mailbox_rekeyed_ms(store.conn(), answer.slot)?);
    if asked_ms <= now_ms && sent_ms.saturating_add(ms(MAILBOX_ANSWER_SKEW)) < asked_ms {
        return Ok(AnswerOutcome::Ignored);
    }
    if row.state == ACTIVE {
        // asked again with a new key, and that is accepted
        if !account::mailbox_dropped(store.conn(), answer.slot)? {
            txn(store, |tx, sealer| {
                tx.execute("UPDATE mailbox_own SET accepted = 1 WHERE slot = ?1", [answer.slot])?;
                in_mailbox(tx, sealer, rng, then, MailboxSends::default())
            })?;
        }
        return Ok(AnswerOutcome::Unchanged);
    }
    // an answer to an ask whose key a newer own set dropped (§4.3): the slot's new key comes by op
    if account::mailbox_dropped(store.conn(), answer.slot)? {
        return Ok(AnswerOutcome::Ignored);
    }
    // too old to count, or an ask of a clock that ran ahead: the mailbox may have ended the duty
    if due(row.asked_ms, ms(MAILBOX_ACCEPT_WITHIN), now_ms) {
        let ask = ask_of(&row);
        let asked = MailboxOwn { asked_ms: now_ms, ..row };
        txn(store, |tx, sealer| {
            syncstore::make_op_in(tx, sealer, rng, Some(hk), own, SyncBody::MailboxChoice(asked), now_ms)?;
            // the same key: the op alone would keep the mark of an earlier `accept`
            tx.execute("UPDATE mailbox_own SET accepted = 0 WHERE slot = ?1", [answer.slot])?;
            in_mailbox(tx, sealer, rng, then, MailboxSends { again: Some(&ask), ..Default::default() })
        })?;
        return Ok(AnswerOutcome::AskedAgain(ask));
    }
    let active = MailboxOwn { state: ACTIVE, asked_ms: now_ms, ..row };
    txn(store, |tx, sealer| {
        syncstore::make_op_in(tx, sealer, rng, Some(hk), own, SyncBody::MailboxChoice(active), now_ms)?;
        in_mailbox(tx, sealer, rng, then, MailboxSends::default())
    })?;
    Ok(AnswerOutcome::Accepted)
}

/// The user's exclusion of `acc` from being a mailbox (`Command::ExcludeMailbox`, §5.1), synced as
/// `MailboxExclude` (kind 16). An excluded contact is never chosen; one that is a mailbox now is
/// released by the next choice, which the caller may run at once ([`choose_now`]).
pub fn set_excluded(store: &mut Store, hk: &SyncHashKey, own: &OwnDevices, acc: &Acc, excluded: bool, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<()> {
    syncstore::make_op(store, hk, own, SyncBody::MailboxExclude { account_id: *acc, excluded }, now_ms, rng)?;
    Ok(())
}

/// Whether the user excluded `acc` from being a mailbox ([`set_excluded`]).
pub fn is_excluded(store: &Store, acc: &Acc) -> Result<bool> {
    Ok(store.conn().query_row("SELECT 1 FROM mailbox_exclude WHERE account_id = ?1", [&acc[..]], |_| Ok(())).optional()?.is_some())
}

/// The `mailbox_own` row of `slot` as its sync body, `None` for an empty slot.
fn slot_row(conn: &Connection, sealer: &ColumnSealer, slot: u8) -> Result<Option<MailboxOwn>> {
    let row: Option<(Vec<u8>, Vec<u8>, u8, i64)> = conn
        .query_row("SELECT account_id, key_sealed, state, asked_ms FROM mailbox_own WHERE slot = ?1", [slot], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
        .optional()?;
    let Some((acc, sealed, state, asked)) = row else { return Ok(None) };
    let key = sealer.open_array::<32>("mailbox_own", "key_sealed", &[slot], &sealed)?;
    Ok(Some(MailboxOwn {
        slot,
        account_id: arr(&acc, "mailbox_own.account_id")?,
        key: SecretKey32::from_bytes(*key.expose_secret()),
        state,
        asked_ms: asked.max(0) as u64,
        listen_until_epoch: None,
    }))
}

/// The `MailboxChoice` body of `slot` (§4.4): its row, or a released slot's body when it has none.
pub fn choice_row(conn: &Connection, sealer: &ColumnSealer, slot: u8) -> Result<MailboxOwn> {
    match slot_row(conn, sealer, slot)? {
        Some(m) => Ok(m),
        None => released_mailbox_choice(slot),
    }
}

/// Whether the row `(a_ms, a)` stands against `(b_ms, b)` in one slot: the newer ask, a tie to the
/// lower account id (orch's ruling).
fn stands(a_ms: u64, a: &Acc, b_ms: u64, b: &Acc) -> bool {
    a_ms > b_ms || (a_ms == b_ms && a < b)
}

fn write_choice(tx: &Transaction<'_>, s: &mut Sealing<'_>, m: &MailboxOwn, dropped: bool, accepted: bool, op_ms: Option<u64>) -> Result<()> {
    let sealed = s.sealer.seal(&mut *s.rng, "mailbox_own", "key_sealed", &[m.slot], m.key.expose_secret())?;
    tx.execute(
        "INSERT OR REPLACE INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms, dropped, accepted, op_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![m.slot, &m.account_id[..], sealed, m.state, m.asked_ms as i64, i64::from(dropped), i64::from(accepted), op_ms.map(|t| t as i64)],
    )?;
    Ok(())
}

fn ask_of(m: &MailboxOwn) -> MailboxAsk {
    MailboxAsk { slot: m.slot, key: copy_key(&m.key), quota: MAILBOX_QUOTA_PER_OWNER }
}

/// A `MailboxChoice` op that won by last writer wins (§4.4, §5.2; module docs for the rules). A
/// released slot's body moves the slot's key to a held listen row. A row for a blocked account is
/// not stored. A key that a newer own set dropped (an op that came late, §4.3) is stored with that
/// mark, and its mailbox is not asked to serve under it. `by_peer`: another own device made the op,
/// and publishes what it changes ([`account::mailbox_update`]).
pub(crate) fn apply_choice(tx: &Transaction<'_>, s: &mut Sealing<'_>, m: &MailboxOwn, by_peer: bool, now_ms: u64) -> Result<MailboxNews> {
    let epoch = aks::tag_epoch(now_ms);
    let mut news = MailboxNews::default();
    if m.state == 3 {
        if let Some(acc) = account::release_slot(tx, s.sealer, &mut *s.rng, m.slot, epoch)? {
            news.release.push((acc, m.slot));
            news.mailboxes_changed = true;
        }
        return Ok(news);
    }
    if m.state != ASKED && m.state != ACTIVE {
        return Ok(news);
    }
    if blocked(tx, &m.account_id)? {
        return Ok(news);
    }
    let prior = slot_row(tx, s.sealer, m.slot)?;
    let was_dropped = account::mailbox_dropped(tx, m.slot)?;
    let dropped = (was_dropped && prior.as_ref().is_some_and(|r| same_key(&r.key, &m.key))) || account::is_held(tx, s.sealer, m.key.expose_secret())?;
    // the ask of this row, accepted before or by this op; one with another key is a newer ask
    let same = prior.as_ref().is_some_and(|r| r.account_id == m.account_id && same_key(&r.key, &m.key));
    let accepted = match &prior {
        Some(r) if same => (r.state == ASKED && m.state == ACTIVE) || account::mailbox_accepted(tx, m.slot)?,
        _ => false,
    };
    match prior {
        Some(r) if r.account_id != m.account_id => {
            // a row with a dropped key is made again nowhere
            if !was_dropped && !stands(m.asked_ms, &m.account_id, r.asked_ms, &r.account_id) {
                news.reassert.push(m.slot);
                return Ok(news);
            }
            account::release_slot(tx, s.sealer, &mut *s.rng, m.slot, epoch)?;
            news.release.push((r.account_id, m.slot));
        }
        Some(r) if !dropped && !same_key(&r.key, &m.key) => news.ask.push((m.account_id, ask_of(m))),
        _ => {}
    }
    write_choice(tx, s, m, dropped, accepted, by_peer.then_some(now_ms))?;
    if !same {
        account::asked_anew(tx, m.slot)?;
    }
    news.mailboxes_changed = true;
    // one account in two slots: the older ask's row goes
    let other: Option<u8> = tx
        .query_row("SELECT slot FROM mailbox_own WHERE account_id = ?1 AND slot != ?2", params![&m.account_id[..], m.slot], |r| r.get(0))
        .optional()?;
    if let Some(o) = other
        && let Some(r) = slot_row(tx, s.sealer, o)?
    {
        let keep_other = r.asked_ms > m.asked_ms || (r.asked_ms == m.asked_ms && r.slot < m.slot);
        let (gone, kept) = if keep_other { (m.slot, &r) } else { (o, m) };
        account::release_slot(tx, s.sealer, &mut *s.rng, gone, epoch)?;
        if keep_other {
            news.reassert.push(m.slot);
        }
        news.ask.retain(|(a, _)| a != &kept.account_id);
        if !account::mailbox_dropped(tx, kept.slot)? {
            tx.execute("UPDATE mailbox_own SET accepted = 0 WHERE slot = ?1", [kept.slot])?;
            account::asked_anew(tx, kept.slot)?;
            news.ask.push((kept.account_id, ask_of(kept)));
        }
    }
    Ok(news)
}
