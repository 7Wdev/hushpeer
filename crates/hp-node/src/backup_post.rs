//! M5a §6.1 (step 6e): when this device posts the account's backup to the mailboxes, what it
//! hands over to each, and what each says that it holds. What a post held and which changes no
//! post covers yet are `hp_identity::posting`'s; the sending is the engine's, behind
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
//! A newer post, made here or known by its op, ends it. Until then the blob stays, also when every
//! mailbox has it (orch, 7969634348): one that loses it gets it again.
//!
//! **A mailbox that says it holds another set, or none** ([`Poster::answered`]), does not hold the
//! post. A refused retag is followed by the whole post at once, if its blob is here; a refused post
//! goes again one `KEY_ROTATION_BATCH` later, not with every new link. At most one try per post and
//! week follows an answer at once, so no answer can drive a loop.
//!
//! **"None" to a retag of another own device's post** (the stand-in, 8116426101): its blob is not here, so
//! this device makes a new full post, at most one for each mailbox and week (`backup_none`). A
//! mailbox that says "none" to that one too gets no post again before the next week, unless the
//! contents change.
//!
//! **Behind a set from the future** (orch, 8023138057). A mailbox takes a post up to a week ahead
//! of its clock, and refuses all lower ones after it: the account's devices with a right clock
//! would be shut out until then. So to a mailbox whose set is not below the post, and at most a
//! week ahead of this device's clock, the same blob goes under a later name ([`Name`]):
//! `max(now, held post_ms + 1)`. To that mailbox alone: its word moves neither the op nor what the
//! others get.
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

/// What a mailbox knows a post by: the time all its pieces carry, and the week of their tags.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Name {
    sent_ms: u64,
    week: u32,
}

impl Name {
    /// Whether a set called `held` keeps a post of this name out. The posting device, which would
    /// decide between two of one time, is not known here: the later name is taken then.
    fn kept_out_by(&self, held: &Name) -> bool {
        (held.week, held.sent_ms) >= (self.week, self.sent_ms)
    }
}

/// What a mailbox confirmed (`backup_mailbox`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Has {
    /// The post: the time it was made.
    post_ms: u64,
    /// What it is called there.
    name: Name,
}

/// What was handed to one mailbox, and what it said to that.
#[derive(Clone, Copy, Debug, Default)]
struct Offer {
    /// What was handed over last, and over which route.
    handed: Option<Handed>,
    /// The name the post of this time goes to it under.
    named: Option<(u64, Name)>,
    /// The set it said it holds in place of what it was given.
    holds: Option<Name>,
    /// The post it refused, and until when that waits.
    wait: Option<(u64, u64)>,
    /// The post and week for which a try has followed its answer at once.
    again: Option<(u64, u32)>,
}

/// One handing over; the same one goes once per route.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Handed {
    route: u64,
    post_ms: u64,
    name: Name,
    /// A retag: the week it starts from.
    from_week: Option<u32>,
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
    /// When this device last made a post, by its own clock: the post's name can lie ahead of it
    /// (behind one of a fast clock), and then says nothing of the pace. 0: not since the start.
    made_ms: u64,
    plan: Plan,
    /// Something may be left to hand over.
    serving: bool,
    offers: BTreeMap<[u8; 32], Offer>,
    /// The mailboxes that said "none" to a retag of this post, whose blob is not here: a full post
    /// is due. A stop loses only that the retag has to be refused once more.
    none: BTreeMap<[u8; 32], u64>,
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

/// What each mailbox last confirmed.
fn confirmed_rows(c: &Connection) -> Result<BTreeMap<[u8; 32], Has>> {
    let mut st = c.prepare("SELECT account_id, post_ms, sent_ms, week FROM backup_mailbox")?;
    let rows: Vec<(Vec<u8>, i64, i64, u32)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<core::result::Result<_, _>>()?;
    rows.into_iter().map(|(a, p, s, week)| Ok((arr(&a)?, Has { post_ms: p.max(0) as u64, name: Name { sent_ms: s.max(0) as u64, week } }))).collect()
}

/// The post the mailboxes are to hold now.
struct Present {
    post_ms: u64,
    week: u32,
    pieces: u8,
    /// Its blob is here.
    blob: bool,
    /// The op it still needs, once a mailbox has it.
    first: Option<Out>,
}

/// This device's post under way, or else the last one known.
fn present(store: &Store, now: u64) -> Result<Option<Present>> {
    let last = posting::last_post(store.conn(), now)?;
    let out = out_row(store.conn())?.filter(|o| !o.announced || last.is_some_and(|l| l.full_ms == o.post_ms));
    if let Some(o) = out {
        // the post goes under the week its last op names, so a mailbox reached late gets it where
        // the others already hold it
        let week = if o.announced { last.map_or(o.week, |l| l.week.max(o.week)) } else { o.week };
        return Ok(Some(Present { post_ms: o.post_ms, week, pieces: o.digests.pieces, blob: true, first: Some(o).filter(|o| !o.announced) }));
    }
    let posted = posting::state(store.conn())?.and_then(|s| s.posted);
    Ok(last.zip(posted).map(|(l, d)| Present { post_ms: l.full_ms, week: l.week, pieces: d.pieces, blob: false, first: None }))
}

/// The name `p` goes to a mailbox under that holds `held`: its own, unless that set keeps it out
/// and is at most a week ahead of `now`, by its time and its week. A mailbox takes nothing further
/// ahead, so there is no name for such a one, and it gets the post under its own (module docs).
fn name_above(p: Name, held: Option<Name>, now: u64) -> Name {
    let last = week_of(now).saturating_add(1);
    let Some(h) = held.filter(|h| p.kept_out_by(h) && h.sent_ms <= now.saturating_add(WEEK_MS)) else { return p };
    let sent_ms = now.max(h.sent_ms.saturating_add(1));
    let week = p.week.max(h.week).max(week_of(sent_ms));
    if week <= last { Name { sent_ms, week } } else { p }
}

/// `backup_none`: the last full post made because a mailbox said that it holds nothing.
struct Remade {
    /// This device's week when it was made, or when the mailbox last refused one.
    week: u32,
    /// The post the mailbox said "none" to as well.
    refused: Option<u64>,
}

impl Remade {
    /// Whether the mailbox's one post of this week is used up. A clock set back over the turn of a
    /// week gives it no second one; a row from a clock that ran further ahead counts for nothing.
    fn spent(&self, now: u64) -> bool {
        let w = week_of(now);
        (w..=w.saturating_add(1)).contains(&self.week)
    }
}

fn remade_row(c: &Connection, mbox: &[u8; 32]) -> Result<Option<Remade>> {
    let r: Option<(u32, i64, bool)> = c.query_row("SELECT week, post_ms, refused FROM backup_none WHERE account_id = ?1", [&mbox[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
    Ok(r.map(|(week, post, refused)| Remade { week, refused: refused.then_some(post.max(0) as u64) }))
}

/// Whether the post made at `post_ms` was made because a mailbox said "none".
fn remade(c: &Connection, post_ms: u64) -> Result<bool> {
    Ok(c.query_row("SELECT EXISTS (SELECT 1 FROM backup_none WHERE post_ms = ?1)", [post_ms as i64], |r| r.get(0))?)
}

fn set_remade(c: &Connection, mbox: &[u8; 32], now: u64, post_ms: u64, refused: bool) -> Result<()> {
    c.execute("INSERT OR REPLACE INTO backup_none (account_id, week, post_ms, refused) VALUES (?1, ?2, ?3, ?4)", params![&mbox[..], week_of(now), post_ms as i64, refused])?;
    Ok(())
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
            made_ms: 0,
            plan: Plan::Nothing,
            serving: true,
            offers: BTreeMap::new(),
            none: BTreeMap::new(),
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
        if let Some(o) = self.offers.get_mut(mbox) {
            o.handed = None;
        }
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
            self.none.retain(|a, _| mailboxes.iter().any(|b| b.account_id == *a));
            // with no mailbox there is nothing to compare for: the first one asks for a look
            self.plan = if mailboxes.is_empty() || restore::state(store)?.is_some() { Plan::Nothing } else { self.check(store, account, now)? };
        }
        let Some(keys) = keys else { return Ok(()) };
        if self.plan != Plan::Nothing && mailboxes.iter().any(|b| m.route(b).is_some()) {
            // one that fails is due again at the next check, not at every step
            match std::mem::replace(&mut self.plan, Plan::Nothing) {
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
        // week, need another one, also when they moved back to what the last post held; and one
        // more than a week ahead, made while this clock ran fast, is taken by no mailbox
        let open = out.as_ref().filter(|o| !o.announced);
        if open.is_some_and(|o| o.digests == d && (week_of(now)..=week_of(now).saturating_add(1)).contains(&o.week)) {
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
        // a mailbox holds nothing of the last post, and no other device's newer one is known
        if last.is_some_and(|l| self.none.values().any(|t| *t == l.full_ms)) {
            at(0);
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
        let made = last.as_ref().map(|l| l.full_ms).into_iter().chain(out.as_ref().map(|o| o.post_ms)).chain([self.made_ms]).filter(|t| !due::ahead(*t, now)).max();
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
            for m in self.none.keys() {
                set_remade(tx, m, now, sent, false)?;
            }
            Ok::<_, IdentityError>(())
        })?;
        self.none.clear();
        self.made_ms = now;
        Ok(())
    }

    /// Hands every mailbox in reach what it has not confirmed, once per route.
    fn serve(&mut self, store: &mut Store, keys: &RecoveryKeys, mailboxes: &[OwnMailbox], now: u64, m: &mut dyn Mailboxes) -> Result<()> {
        // another device's post, or a later one of this device, may have taken the place of what
        // this one was handing over
        let p = present(store, now)?;
        let retag = retag_row(store.conn())?.filter(|r| p.as_ref().is_some_and(|p| p.first.is_none() && p.post_ms == r.post_ms && p.week == r.to_week));
        let confirmed = confirmed_rows(store.conn())?;
        let mut left = false;
        let mut sealed: Option<Vec<u8>> = None;
        for b in mailboxes {
            let Some(p) = &p else { break };
            let has = confirmed.get(&b.account_id).copied();
            let holds = has.filter(|h| h.post_ms == p.post_ms);
            // `from_week`: the week this mailbox confirmed, if it is behind the others
            let from_week = match (&holds, &retag) {
                (Some(h), _) if h.name.week >= p.week => continue,
                (None, _) if p.blob => None,
                (_, Some(r)) => Some(holds.map_or(r.from_week, |h| h.name.week)),
                _ => continue,
            };
            left = true;
            let Some(route) = m.route(b) else { continue };
            // once in the new week, and only when its tags are the post's: until then a new post can
            // still take its place
            if from_week.is_none() && remade_row(store.conn(), &b.account_id)?.is_some_and(|r| r.refused == Some(p.post_ms) && (r.spent(now) || p.week < week_of(now))) {
                continue;
            }
            let o = self.offers.entry(b.account_id).or_default();
            if o.wait.is_some_and(|(post, until)| post == p.post_ms && now < until && !due::ahead(until, now.saturating_add(ms(KEY_ROTATION_BATCH)))) {
                continue;
            }
            let own = Name { sent_ms: p.post_ms, week: p.week };
            let name = if from_week.is_some() {
                Name { sent_ms: holds.map_or(p.post_ms, |h| h.name.sent_ms), week: p.week }
            } else {
                // it said so, or it confirmed an earlier post under a name from the future
                let above = [o.holds, has.map(|h| h.name)].into_iter().flatten().max_by_key(|h| (h.week, h.sent_ms));
                // one name for all its links
                let same = o.named.filter(|(post, n)| *post == p.post_ms && n.week >= p.week && above.is_none_or(|h| !n.kept_out_by(&h)));
                same.map_or_else(|| name_above(own, above, now), |n| n.1)
            };
            let h = Handed { route, post_ms: p.post_ms, name, from_week };
            if o.handed == Some(h) {
                continue;
            }
            let tags = keys.piece_tags(name.week, usize::from(p.pieces))?;
            let over = if let Some(from_week) = from_week {
                HandOver::Retag { sent_ms: name.sent_ms, retag: MailboxBackupRetag { from_week, to_week: name.week, piece_tags: tags } }
            } else {
                if sealed.is_none() {
                    sealed = Some(store.conn().query_row("SELECT sealed FROM backup_out WHERE id = 1", [], |r| r.get(0))?);
                }
                let pieces = BackupPiece::split(sealed.as_deref().unwrap_or_default())?;
                HandOver::Post { week: name.week, sent_ms: name.sent_ms, pieces: tags.into_iter().zip(pieces).collect() }
            };
            if m.hand_over(b, over) {
                o.handed = Some(h);
                o.named = Some((p.post_ms, name));
            }
        }
        if !left {
            self.serving = false;
            self.offers.clear();
            // the blob of the present post stays, for a mailbox that loses it; one that was
            // overtaken goes
            let blob = p.is_some_and(|p| p.blob);
            store.transaction_with(|tx, _| {
                if !blob {
                    tx.execute("DELETE FROM backup_out", [])?;
                }
                tx.execute("DELETE FROM backup_retag", [])?;
                // what an account that is no mailbox any more once confirmed
                tx.execute("DELETE FROM backup_mailbox WHERE account_id NOT IN (SELECT account_id FROM mailbox_own WHERE state = 2)", [])?;
                tx.execute("DELETE FROM backup_none WHERE account_id NOT IN (SELECT account_id FROM mailbox_own WHERE state = 2)", [])?;
                Ok::<_, IdentityError>(())
            })?;
        }
        Ok(())
    }

    /// Mailbox `from` says that it holds `count` pieces of the post called `sent_ms`, under `week`;
    /// all zero for none. Only an active mailbox's word counts, and only about the post under way,
    /// or the last one known (`Present`). If that is what it holds, this is its confirmation; the
    /// first one of a post makes its `BackupPosted` op, in the same transaction. Else it does not
    /// hold it (module docs). Returns whether it holds it under the week the others have.
    pub fn answered(&mut self, store: &mut Store, account: &Account, from: &[u8; 32], (week, sent_ms, count): (u32, u64, u8), now: u64) -> Result<bool> {
        if !active(store)?.iter().any(|b| &b.account_id == from) {
            return Ok(false);
        }
        let Some(p) = present(store, now)? else { return Ok(false) };
        let has = confirmed_rows(store.conn())?.get(from).filter(|h| h.post_ms == p.post_ms).copied();
        let o = self.offers.entry(*from).or_default();
        let named = o.named.filter(|(post, _)| *post == p.post_ms).map(|(_, n)| n);
        let said = Name { sent_ms, week };
        let known = sent_ms == p.post_ms || [named, has.map(|h| h.name)].into_iter().flatten().any(|n| n.sent_ms == sent_ms);
        let fits = match p.first {
            // nothing but this device's own hand-over can have brought it there
            Some(_) => said == Name { sent_ms: p.post_ms, week: p.week } || named == Some(said),
            None => week <= week_of(now).saturating_add(1),
        };
        // one more try at once for this post and week, or the next one a batch later
        let try_again = |o: &mut Offer, at_once: bool| {
            let this = Some((p.post_ms, p.week));
            if at_once && o.again != this {
                o.again = this;
                o.wait = None;
            } else {
                o.wait = Some((p.post_ms, now.saturating_add(ms(KEY_ROTATION_BATCH))));
            }
        };
        if known && fits && count == p.pieces {
            let own = OwnDevices::load(store, account)?;
            store.transaction_with(|tx, _| {
                tx.execute(
                    "INSERT OR REPLACE INTO backup_mailbox (account_id, post_ms, sent_ms, week) VALUES (?1, ?2, ?3, ?4)",
                    params![&from[..], p.post_ms as i64, sent_ms as i64, week],
                )?;
                tx.execute("UPDATE backup_none SET refused = 0 WHERE account_id = ?1", [&from[..]])?;
                if let Some(o) = &p.first {
                    posting::record_full(tx, &own, o.id, (o.post_ms, o.week), &o.digests, now)?;
                    tx.execute("UPDATE backup_out SET announced = 1 WHERE id = 1", [])?;
                }
                Ok::<_, IdentityError>(())
            })?;
            self.none.remove(from);
            o.holds = None;
            if week < p.week {
                // behind the others: the retag starts from the week it names
                try_again(o, true);
            }
            self.serving = true;
            return Ok(week >= p.week);
        }
        // a word about nothing it was given, or, from a second device of the mailbox, about what
        // the first one holds already
        if (named.is_none() && has.is_none()) || has.is_some_and(|h| h.name.week >= p.week) {
            return Ok(false);
        }
        let retagged = o.handed.is_some_and(|h| h.from_week.is_some());
        let r = remade_row(store.conn(), from)?;
        // "none" to a post, by a mailbox that has had one for that reason: not before next week
        let still_none = count == 0 && p.blob && !retagged && (r.as_ref().is_some_and(|r| r.refused.is_some()) || remade(store.conn(), p.post_ms)?);
        store.transaction_with(|tx, _| {
            tx.execute("DELETE FROM backup_mailbox WHERE account_id = ?1 AND post_ms = ?2", params![&from[..], p.post_ms as i64])?;
            if still_none {
                set_remade(tx, from, now, p.post_ms, true)?;
            }
            Ok::<_, IdentityError>(())
        })?;
        if count == 0 && retagged && !p.blob && !r.is_some_and(|r| r.spent(now)) {
            self.none.insert(*from, p.post_ms);
            self.look = true;
        }
        o.handed = None;
        o.holds = (count > 0).then_some(said);
        // another device's post, whose op is still on its way, gets the time to be heard of: only a
        // set from the future is passed at once
        let later = o.holds.filter(|h| h.sent_ms > now).is_some_and(|h| {
            let own = Name { sent_ms: p.post_ms, week: p.week };
            name_above(own, Some(h), now) != own
        });
        try_again(o, p.blob && (retagged || later));
        self.serving = true;
        Ok(false)
    }
}

#[cfg(test)]
mod tests;
