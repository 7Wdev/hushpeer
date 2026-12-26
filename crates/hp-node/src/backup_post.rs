//! M5a §6.1 (step 6e): when this device posts the account's backup to the mailboxes, what it
//! hands over to each, and what each has confirmed. What a post held and which changes no post
//! covers yet are `hp_identity::posting`'s; the sending is the mailbox driver's (6d), behind
//! [`Mailboxes`].
//!
//! **When.** A check compares the contents with the last post's: soon after the start, when a
//! change is reported ([`Poster::look`]), and once per `KEY_ROTATION_BATCH`. A full post is due
//! - for this device's own change: at once;
//! - for another own device's change that no post covers: after one `KEY_ROTATION_BATCH` if this
//!   device made the highest post, else after k + 1 of them (k: its rank by `device_id`, from 1);
//! - for what moves by itself: once a day at most, after k more;
//! - `BACKUP_FULL_REPOST` after the last one, after k more;
//!
//! and never within `KEY_ROTATION_BATCH` of the last one. With nothing due and a new week, the
//! pieces are retagged, after k batches. A device with no other own device waits for no rank.
//!
//! **Only to a mailbox in reach.** With no active mailbox that has a route now, nothing is made:
//! the change stays, and what is posted later is the newest contents.
//!
//! **A post under way** is one sealed blob in `backup_out`, so a stop loses nothing, and every
//! mailbox gets the same one. It goes to each mailbox once per route, until that mailbox confirms
//! it. `BackupPosted` is made in the transaction that stores the **first** confirmation: before
//! that no mailbox may hold the post, and the other own devices must not stand down for it.
//! A newer post, made here or known by its op, ends it.
//!
//! **Never while a restore's search is under way** (§6.3): it would overwrite a newer blob that
//! this device has not found yet.
//!
//! Nothing here logs.

use std::collections::BTreeMap;

use hp_identity::account::OwnMailbox;
use hp_identity::backup::{build_post, contents_v2, week_of, RecoveryKeys};
use hp_identity::posting::{self, Digests};
use hp_identity::syncstore::{backup_posts, OwnDevices};
use hp_identity::{account, due, restore, Account, IdentityError};
use hp_store::sql::{params, Connection, OptionalExtension};
use hp_store::Store;
use hp_wire::backup::BackupPiece;
use hp_wire::consts::{BACKUP_FULL_REPOST, KEY_ROTATION_BATCH};
use hp_wire::session::ctype;
use hp_wire::sync::{MailboxBackup, MailboxBackupRetag, OpId};
use rand_core::CryptoRng;

type Result<T> = core::result::Result<T, IdentityError>;

/// The first check after a start waits this long, so that the app is usable first (orch): the
/// digests read every contact (node-local).
const START_DELAY_MS: u64 = 60_000;
/// What moves by itself is posted at most this often (orch; node-local).
const DRIFT_EVERY_MS: u64 = 24 * 3_600_000;
/// The week's length (`week_of`).
const WEEK_MS: u64 = 7 * 86_400_000;

fn ms(d: std::time::Duration) -> u64 {
    d.as_millis() as u64
}

/// The first millisecond of `week` (`week_of`: weeks start on Mondays, the epoch was a Thursday).
fn week_start(week: u32) -> u64 {
    (u64::from(week) * WEEK_MS).saturating_sub(3 * 86_400_000)
}

/// What one mailbox is to be sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum HandOver {
    /// A whole post: its name is this device and `sent_ms`, which all its pieces share.
    Post { week: u32, sent_ms: u64, pieces: Vec<([u8; 8], BackupPiece)> },
    /// The pieces of the post made at `sent_ms` move to a new week's tags.
    Retag { sent_ms: u64, retag: MailboxBackupRetag },
}

impl HandOver {
    /// When the post was made, which every object of it carries as its send time.
    pub fn sent_ms(&self) -> u64 {
        match self {
            HandOver::Post { sent_ms, .. } | HandOver::Retag { sent_ms, .. } => *sent_ms,
        }
    }
}

/// The content objects of `h`, for a sender that sends one at a time (§7.4): a `MailboxBackup` per
/// piece, or the one `MailboxBackupRetag`.
pub(crate) fn payloads(h: &HandOver) -> Vec<(u8, Vec<u8>)> {
    match h {
        HandOver::Post { week, pieces, .. } => pieces
            .iter()
            .filter_map(|(tag, piece)| Some((ctype::MAILBOX_BACKUP, MailboxBackup { week: *week, piece_tag: *tag, piece: piece.clone() }.encode().ok()?)))
            .collect(),
        HandOver::Retag { retag, .. } => retag.encode().ok().map(|b| (ctype::MAILBOX_BACKUP_RETAG, b)).into_iter().collect(),
    }
}

/// The way to the mailboxes (6d's driver, `Live::send_to_mailbox`). It fits both transports under
/// discussion: over a live link only, or by bundles where there is none.
pub(crate) trait Mailboxes {
    /// Whether `mbox` can be sent something now, and over what: a number that changes when what
    /// was handed over before may be lost (the link's id; for bundles, one that changes when they
    /// expire). `None`: not now.
    fn route(&self, mbox: &OwnMailbox) -> Option<u64>;
    /// Hands `h` over whole. `false` if it could not; it is offered again.
    fn hand_over(&mut self, mbox: &OwnMailbox, h: HandOver) -> bool;
}

/// `backup_out`: the post this device is handing over.
struct Out {
    id: OpId,
    post_ms: u64,
    week: u32,
    digests: Digests,
    /// Its `BackupPosted` op is made: a mailbox confirmed it.
    announced: bool,
}

/// `backup_retag`: this device's retag of the post made at `post_ms`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Retagging {
    post_ms: u64,
    from_week: u32,
    to_week: u32,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Plan {
    Nothing,
    Full,
    Retag { from_week: u32, to_week: u32, post_ms: u64 },
}

/// The posting's memory between two steps; all else is in the store.
pub(crate) struct Poster {
    /// The end of the start's delay; 0 before the first step.
    start_ms: u64,
    look: bool,
    /// When the next check is due.
    next_ms: u64,
    plan: Plan,
    /// Something may be left to hand over.
    serving: bool,
    /// What was handed to each mailbox: over which route, and the post's time and week.
    handed: BTreeMap<[u8; 32], (u64, u64, u32)>,
    /// Tests only: how many checks read the contents.
    #[cfg(test)]
    pub checks: u32,
}

impl Default for Poster {
    fn default() -> Self {
        Self::new()
    }
}

fn arr<const N: usize>(v: &[u8]) -> Result<[u8; N]> {
    v.try_into().map_err(|_| IdentityError::Corrupt("backup_out"))
}

fn out_row(c: &Connection) -> Result<Option<Out>> {
    type Row = (i64, Vec<u8>, i64, u32, Vec<u8>, Vec<u8>, u8, bool);
    let r: Option<Row> = c
        .query_row("SELECT counter, device_id, post_ms, week, user_digest, drift_digest, pieces, announced FROM backup_out WHERE id = 1", [], |r| {
            Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?))
        })
        .optional()?;
    let Some((c, d, ms, week, user, drift, pieces, announced)) = r else { return Ok(None) };
    let id = OpId { counter: c.max(0) as u64, device_id: arr(&d)? };
    Ok(Some(Out { id, post_ms: ms.max(0) as u64, week, digests: Digests { user: arr(&user)?, drift: arr(&drift)?, pieces }, announced }))
}

fn retag_row(c: &Connection) -> Result<Option<Retagging>> {
    let r: Option<(i64, u32, u32)> = c.query_row("SELECT post_ms, from_week, to_week FROM backup_retag WHERE id = 1", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
    Ok(r.map(|(p, from_week, to_week)| Retagging { post_ms: p.max(0) as u64, from_week, to_week }))
}

/// What each mailbox last confirmed: the post's time and the week it is under.
fn confirmed_rows(c: &Connection) -> Result<BTreeMap<[u8; 32], (u64, u32)>> {
    let mut st = c.prepare("SELECT account_id, post_ms, week FROM backup_mailbox")?;
    let rows: Vec<(Vec<u8>, i64, u32)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?.collect::<core::result::Result<_, _>>()?;
    rows.into_iter().map(|(a, p, w)| Ok((arr(&a)?, (p.max(0) as u64, w)))).collect()
}

fn active(store: &Store) -> Result<Vec<OwnMailbox>> {
    Ok(account::current_mailboxes(store)?.into_iter().filter(|m| m.active).collect())
}

impl Poster {
    pub fn new() -> Self {
        Self {
            start_ms: 0,
            look: true,
            next_ms: 0,
            plan: Plan::Nothing,
            serving: true,
            handed: BTreeMap::new(),
            #[cfg(test)]
            checks: 0,
        }
    }

    /// The contents may have changed: the next step checks.
    pub fn look(&mut self) {
        self.look = true;
    }

    /// Tests only: whether a look was asked for.
    #[cfg(test)]
    pub fn looks(&mut self) -> &mut bool {
        &mut self.look
    }

    /// What was handed over for `mbox` could not be sent after all: it is offered again.
    pub fn not_sent(&mut self, mbox: &[u8; 32]) {
        self.handed.remove(mbox);
    }

    /// The work of this moment (once a second is enough): the check if one is due, a post or a
    /// retag if one is due and a mailbox is in reach, then what each mailbox in reach still
    /// lacks. `keys` is `None` while the account slot was not unlocked yet: nothing is sealed.
    pub fn step(&mut self, store: &mut Store, account: &Account, keys: Option<&RecoveryKeys>, now: u64, rng: &mut dyn CryptoRng, m: &mut dyn Mailboxes) -> Result<()> {
        if self.start_ms == 0 || due::ahead(self.start_ms, now.saturating_add(START_DELAY_MS)) {
            self.start_ms = now.saturating_add(START_DELAY_MS);
        }
        if now < self.start_ms {
            return Ok(());
        }
        let checking = self.look || due::reached(self.next_ms, ms(KEY_ROTATION_BATCH), now);
        if !checking && self.plan == Plan::Nothing && !self.serving {
            return Ok(());
        }
        let mailboxes = active(store)?;
        if checking {
            self.look = false;
            self.next_ms = now.saturating_add(ms(KEY_ROTATION_BATCH));
            // with no mailbox there is nothing to compare for: the first one asks for a look
            self.plan = if mailboxes.is_empty() || restore::state(store)?.is_some() { Plan::Nothing } else { self.check(store, account, now)? };
        }
        let Some(keys) = keys else { return Ok(()) };
        if self.plan != Plan::Nothing && mailboxes.iter().any(|b| m.route(b).is_some()) {
            match self.plan {
                Plan::Full => self.make(store, account, keys, now, rng)?,
                Plan::Retag { from_week, to_week, post_ms } => {
                    let own = OwnDevices::load(store, account)?;
                    store.transaction_with(|tx, _| {
                        posting::record_retag(tx, &own, to_week, post_ms, now)?;
                        tx.execute("INSERT OR REPLACE INTO backup_retag (id, post_ms, from_week, to_week) VALUES (1, ?1, ?2, ?3)", params![post_ms as i64, from_week, to_week])?;
                        Ok::<_, IdentityError>(())
                    })?;
                }
                Plan::Nothing => {}
            }
            self.plan = Plan::Nothing;
            self.serving = true;
        }
        if self.serving {
            self.serve(store, keys, &mailboxes, now, m)?;
        }
        Ok(())
    }

    /// Compares the contents with the last post's and says what is due now; `next_ms` moves to
    /// what is due before the next periodic check.
    fn check(&mut self, store: &mut Store, account: &Account, now: u64) -> Result<Plan> {
        #[cfg(test)]
        {
            self.checks += 1;
        }
        let batch = ms(KEY_ROTATION_BATCH);
        let d = posting::digests(store, account)?;
        posting::note_drift(store, &d, now)?;
        let waiting = posting::settle(store, &d)?;
        let st = posting::state(store.conn())?;
        let last = posting::last_post(store.conn(), now)?;
        let out = out_row(store.conn())?;
        let own = OwnDevices::load(store, account)?;
        // k, or no rank to wait for
        let rank = match own.others() {
            o if o.is_empty() => 0,
            o => 1 + o.iter().filter(|d| **d < own.device).count() as u64,
        };
        // a post not announced yet may be at a mailbox already: contents that moved on, or a new
        // week, need another one, also when they moved back to what the last post held
        let open = out.as_ref().filter(|o| !o.announced);
        if open.is_some_and(|o| o.digests == d && o.week >= week_of(now)) {
            return Ok(Plan::Nothing);
        }
        let mut full: Option<u64> = None;
        let mut at = |t: u64| full = Some(full.map_or(t, |f| f.min(t)));
        if posting::own_change(st.as_ref(), &d) || open.is_some() {
            at(0);
        }
        if let Some(h) = waiting.first() {
            let highest = backup_posts(store.conn())?.iter().filter_map(|p| p.full.map(|f| (f.0, p.id.device_id))).max();
            let turns = if highest.is_some_and(|h| h.1 == own.device) { 1 } else { rank + 1 };
            // a time from a clock that ran fast counts as now
            at(h.heard_ms.min(now).saturating_add(turns * batch));
        }
        match &last {
            Some(l) => {
                if let Some(since) = st.as_ref().and_then(|s| s.drift_since_ms) {
                    at(l.full_ms.saturating_add(DRIFT_EVERY_MS).max(since).saturating_add(rank * batch));
                }
                at(l.full_ms.saturating_add(ms(BACKUP_FULL_REPOST)).saturating_add(rank * batch));
            }
            // the post this device knew was a revoked device's
            None if st.as_ref().is_some_and(|s| s.posted.is_some()) => at(self.start_ms.saturating_add(rank * batch)),
            None => {}
        }
        // at most one per batch, this device's own under way included
        let made = last.as_ref().map(|l| l.full_ms).into_iter().chain(out.as_ref().map(|o| o.post_ms)).filter(|t| !due::ahead(*t, now)).max();
        let limit = made.map_or(0, |t| t.saturating_add(batch));
        let soon = full.map(|t| t.max(limit));
        if soon.is_some_and(|t| t <= now) {
            return Ok(Plan::Full);
        }
        if let Some(t) = soon {
            self.next_ms = self.next_ms.min(t);
        }
        // a new week: the pieces move to its tags, unless this device is about to post anyway
        let own_due = posting::own_change(st.as_ref(), &d) || open.is_some();
        if let (Some(l), false, Some(_)) = (&last, own_due, st.as_ref().and_then(|s| s.posted)) {
            let week = week_of(now);
            if week > l.week {
                let t = week_start(week).max(self.start_ms.saturating_sub(START_DELAY_MS)).saturating_add(rank * batch);
                if t <= now {
                    return Ok(Plan::Retag { from_week: l.week, to_week: week, post_ms: l.full_ms });
                }
                self.next_ms = self.next_ms.min(t);
            }
        }
        Ok(Plan::Nothing)
    }

    /// Makes a full post of the contents now, sealed into `backup_out` in one transaction. Its op
    /// id is taken first, since the blob holds it.
    fn make(&mut self, store: &mut Store, account: &Account, keys: &RecoveryKeys, now: u64, rng: &mut dyn CryptoRng) -> Result<()> {
        let id = posting::reserve(store, account)?;
        let (mut sent, _) = posting::name_post(store.conn(), now)?;
        // also above a post of this device that no op names yet
        if let Some(o) = out_row(store.conn())?.filter(|o| !due::ahead(o.post_ms, now.saturating_add(WEEK_MS))) {
            sent = sent.max(o.post_ms.saturating_add(1));
        }
        let b = contents_v2(store, account, id.counter, id.device_id, sent)?;
        let d = posting::digests_of(&b)?;
        let post = build_post(keys, &account.account_id, b, rng)?;
        let pieces: Vec<BackupPiece> = post.pieces.into_iter().map(|p| p.1).collect();
        let sealed = BackupPiece::join(&pieces)?;
        store.transaction_with(|tx, _| {
            tx.execute(
                "INSERT OR REPLACE INTO backup_out (id, counter, device_id, post_ms, week, user_digest, drift_digest, pieces, sealed, announced) VALUES (1, ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 0)",
                params![id.counter as i64, &id.device_id[..], sent as i64, post.week, &d.user[..], &d.drift[..], d.pieces, sealed],
            )?;
            tx.execute("DELETE FROM backup_retag", [])?;
            Ok::<_, IdentityError>(())
        })
    }

    /// Hands every mailbox in reach what it has not confirmed, once per route.
    fn serve(&mut self, store: &mut Store, keys: &RecoveryKeys, mailboxes: &[OwnMailbox], now: u64, m: &mut dyn Mailboxes) -> Result<()> {
        let last = posting::last_post(store.conn(), now)?;
        // another device's post, or a later one of this device, took its place
        let current = |post_ms: u64| last.is_some_and(|l| l.full_ms == post_ms);
        let out = out_row(store.conn())?.filter(|o| !o.announced || current(o.post_ms));
        let retag = retag_row(store.conn())?.filter(|r| current(r.post_ms) && last.is_some_and(|l| l.week == r.to_week));
        let confirmed = confirmed_rows(store.conn())?;
        let mut left = false;
        let mut sealed: Option<Vec<u8>> = None;
        for b in mailboxes {
            let has = confirmed.get(&b.account_id).copied();
            // the post goes under the week its last op names, so a mailbox reached late gets it
            // where the others already hold it
            let post = out.as_ref().map(|o| (o, if o.announced { last.map_or(o.week, |l| l.week.max(o.week)) } else { o.week }));
            let (target, whole) = match (&post, &retag) {
                (Some((o, w)), _) if has.is_none_or(|(p, _)| p != o.post_ms) => ((o.post_ms, *w), true),
                (_, Some(r)) => ((r.post_ms, r.to_week), false),
                _ => continue,
            };
            if has == Some(target) {
                continue;
            }
            left = true;
            let Some(route) = m.route(b) else { continue };
            let key = (route, target.0, target.1);
            if self.handed.get(&b.account_id) == Some(&key) {
                continue;
            }
            let h = if whole {
                if sealed.is_none() {
                    sealed = Some(store.conn().query_row("SELECT sealed FROM backup_out WHERE id = 1", [], |r| r.get(0))?);
                }
                let pieces = BackupPiece::split(sealed.as_deref().unwrap_or_default())?;
                let tags = keys.piece_tags(target.1, pieces.len())?;
                HandOver::Post { week: target.1, sent_ms: target.0, pieces: tags.into_iter().zip(pieces).collect() }
            } else {
                let Some(r) = &retag else { continue };
                // from the week this mailbox confirmed, if it was behind the others
                let from_week = has.filter(|(p, w)| *p == r.post_ms && *w < r.to_week).map_or(r.from_week, |h| h.1);
                let Some(count) = posting::state(store.conn())?.and_then(|s| s.posted).map(|d| usize::from(d.pieces)) else { continue };
                HandOver::Retag { sent_ms: r.post_ms, retag: MailboxBackupRetag { from_week, to_week: r.to_week, piece_tags: keys.piece_tags(r.to_week, count)? } }
            };
            if m.hand_over(b, h) {
                self.handed.insert(b.account_id, key);
            }
        }
        if !left {
            // done, or overtaken: nothing of it is kept
            self.serving = false;
            self.handed.clear();
            store.transaction_with(|tx, _| {
                tx.execute("DELETE FROM backup_out", [])?;
                tx.execute("DELETE FROM backup_retag", [])?;
                // what an account that is no mailbox any more once confirmed
                tx.execute("DELETE FROM backup_mailbox WHERE account_id NOT IN (SELECT account_id FROM mailbox_own WHERE state = 2)", [])?;
                Ok::<_, IdentityError>(())
            })?;
        }
        Ok(())
    }

    /// Mailbox `from` confirmed that it holds the whole post made at `post_ms`, `count` pieces
    /// under `week`. Only an active mailbox's word about the post under way, or the last one
    /// known, counts. The first word about a post makes its `BackupPosted` op, in the same
    /// transaction. Returns whether it was taken.
    pub fn confirmed(&mut self, store: &mut Store, account: &Account, from: &[u8; 32], (week, post_ms, count): (u32, u64, u8), now: u64) -> Result<bool> {
        if !active(store)?.iter().any(|b| &b.account_id == from) {
            return Ok(false);
        }
        let out = out_row(store.conn())?.filter(|o| o.post_ms == post_ms);
        let last = posting::last_post(store.conn(), now)?.filter(|l| l.full_ms == post_ms);
        let pieces = match (&out, posting::state(store.conn())?.and_then(|s| s.posted)) {
            (Some(o), _) => o.digests.pieces,
            (None, Some(p)) if last.is_some() => p.pieces,
            _ => return Ok(false),
        };
        let first = out.filter(|o| !o.announced);
        let fits = match (&first, &last) {
            (Some(o), _) => week == o.week,
            (None, Some(l)) => week <= l.week,
            _ => false,
        };
        if !fits || count != pieces {
            return Ok(false);
        }
        let own = OwnDevices::load(store, account)?;
        store.transaction_with(|tx, _| {
            tx.execute("INSERT OR REPLACE INTO backup_mailbox (account_id, post_ms, week) VALUES (?1, ?2, ?3)", params![&from[..], post_ms as i64, week])?;
            if let Some(o) = &first {
                posting::record_full(tx, &own, o.id, (o.post_ms, o.week), &o.digests, now)?;
                tx.execute("UPDATE backup_out SET announced = 1 WHERE id = 1", [])?;
            }
            Ok::<_, IdentityError>(())
        })?;
        self.serving = true;
        Ok(true)
    }
}

#[cfg(test)]
mod tests;
