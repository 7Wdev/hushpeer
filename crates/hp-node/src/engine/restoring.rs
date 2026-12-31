//! M5a §6.3 step 1 (step 6e): the engine's side of a restored device's search for its backups.
//! [`crate::backup_restore::Search`] says what to ask of whom, `hp_identity::restore` puts what is
//! found into the store; here it is kept until it can be written, applied in memory, told to the
//! app, and the search is ended.
//!
//! **The search is the store's** (`restore_state`): it begins with the restored account, a start
//! takes it up again, and it is over only when that row is gone. While the row stands this device
//! posts no backup and links no device. So the row must go in every case:
//! - at its deadline, with nothing found too, and without the account's keys;
//! - the deadline is never further away than a whole search, whatever the clock did;
//! - a blob that waits for the account slot keeps it until the next unlock. `LinkDevice` asks for
//!   one, so a user who can unlock is never kept from linking. A blob that can't be applied
//!   although the slot is open is dropped.
//!
//! **Nothing is written where it is heard.** An answer is only kept in memory; the tick applies it
//! ([`Engine::search_step`]). No tick runs so far while a commit waits, so the search follows "a
//! failed commit has taken nothing" (M3 §5.2) by itself; a storage that refuses is tried again.

use super::*;
use crate::backup_restore::{Found, Search};
use hp_identity::backup::{RecoveryKeys, V2Restore};
use hp_identity::keys::AccountKeys;
use hp_identity::{restore, IdentityError};
use hp_wire::backup::AccountBackupV2;

/// How long after a storage that refused what was found it is tried again.
const AGAIN_MS: u64 = 5_000;

/// What accounts have on their way before a step of the restore that may block them: the joins under
/// way, and the outbox rows that wait.
type Before = (Vec<([u8; 32], account::JoinOut)>, BTreeMap<[u8; 32], hp_identity::own_again::Dropped>);

/// The search under way.
pub(super) struct Searching {
    /// `None` without the account's keys (the user refused the unlock at the start), and after the
    /// deadline while a blob waits.
    search: Option<Search>,
    deadline_ms: u64,
    /// Found and not applied yet: the version 1 copies with their weeks, and the newest blob.
    copies: Vec<(u32, Vec<[u8; 32]>)>,
    blob: Option<Box<V2Restore>>,
    /// Not before this.
    apply_ms: u64,
    /// A blob in the store waits for the account slot. The user isn't asked again for another one.
    waits: bool,
    /// Anything of the account was found, also before a stop.
    found: bool,
}

fn storage(e: &IdentityError) -> bool {
    matches!(e, IdentityError::Store(e) if e.is_storage())
}

fn order(b: &V2Restore) -> Option<(u64, [u8; 16])> {
    b.best().map(|b| (b.seq, b.seq_device))
}

impl Searching {
    /// `holder`'s answer to `tag`. Only kept: the tick applies it.
    fn answer(&mut self, keys: &RecoveryKeys, account: &[u8; 32], holder: u64, tag: &[u8; 8], bytes: Option<&[u8]>, now: u64) {
        let found = self.search.as_mut().and_then(|s| s.answer(keys, account, holder, tag, bytes, now));
        self.keep(found);
    }

    fn keep(&mut self, found: Option<Found>) {
        match found {
            Some(Found::V1 { week, blocked }) => self.copies.push((week, blocked)),
            Some(Found::V2(b)) if self.blob.as_ref().is_none_or(|h| order(h) < order(&b)) => self.blob = Some(b),
            _ => {}
        }
    }
}

impl Live {
    /// The search that the store says is under way, if any: after a `RestoreAccount`, and at every
    /// start until it has ended.
    fn take_up_search(&mut self, now: u64) {
        let Ok(Some(deadline_ms)) = restore::deadline(&mut self.store, now) else { return };
        let st = restore::state(&self.store).ok().flatten();
        let search = self.recovery.as_ref().map(|k| Search::new(k, now));
        let (waits, found) = st.map_or((false, false), |s| (s.newer.is_some(), s.found()));
        self.search = Some(Box::new(Searching { search, deadline_ms, copies: Vec::new(), blob: None, apply_ms: 0, waits, found }));
    }

    /// A link brought `bytes` as what it holds under `tag`, or nothing.
    pub(super) fn recovery_answer(&mut self, link: u64, tag: &[u8; 8], bytes: Option<&[u8]>, now: u64) {
        if let (Some(s), Some(k)) = (self.search.as_mut(), self.recovery.as_ref()) {
            s.answer(k, &self.account.account_id, link, tag, bytes, now);
        }
    }

    /// Link `link` is down.
    pub(super) fn recovery_link_down(&mut self, link: u64) {
        if let Some(s) = self.search.as_mut().and_then(|s| s.search.as_mut()) {
            s.gone(link);
        }
    }

    /// The tags whose holders the internet node looks for.
    pub(super) fn recovery_tags(&mut self, now: u64) -> Vec<[u8; 8]> {
        match (self.search.as_mut().and_then(|s| s.search.as_mut()), self.recovery.as_ref()) {
            (Some(s), Some(k)) => s.tags(k, now),
            _ => Vec::new(),
        }
    }

    /// The round of questions for these tags, which the internet node spaces out.
    pub(super) fn recovery_round(&mut self, now: u64) -> hp_net::node::NetCmd {
        let tags = hp_net::tagdir::Tags(self.recovery_tags(now));
        let (first, busy) = self.search.as_ref().and_then(|s| s.search.as_ref()).map(|s| (s.firsts(), s.busy(now))).unwrap_or_default();
        hp_net::node::NetCmd::FetchRecovery { tags, first: hp_net::tagdir::Tags(first), busy }
    }

    /// The pieces to ask of the links now.
    pub(super) fn recovery_asks(&mut self, now: u64) -> Vec<(u64, Vec<[u8; 8]>)> {
        match (self.search.as_mut().and_then(|s| s.search.as_mut()), self.recovery.as_ref()) {
            (Some(s), Some(k)) => s.asks(k, now),
            _ => Vec::new(),
        }
    }

    /// Has the internet node ask for them.
    pub(super) fn ask_pieces(&mut self, n: &hp_net::node::NetHandle, now: u64) {
        for (link, tags) in self.recovery_asks(now) {
            let first = match (self.search.as_ref().and_then(|s| s.search.as_ref()), self.recovery.as_ref()) {
                (Some(s), Some(k)) => s.first_of(k, link, &tags),
                _ => None,
            };
            n.send(hp_net::node::NetCmd::AskPieces { link, first: first.map(hp_net::tagdir::Tag), tags: hp_net::tagdir::Tags(tags) });
        }
    }

    /// What a step of the restore did to the store, in memory: whoever is blocked now or isn't any
    /// more, and the contacts that `gone` names. As for an own device's op ([`Self::sync_effect`]).
    fn follow_restore(&mut self, gone: &[[u8; 32]], before: Before, now: u64, rng: &mut dyn CryptoRng, ev: &mpsc::UnboundedSender<Event>) {
        let (joins, mut waiting) = before;
        let stored = stored_blocks(&self.store);
        let blocked: Vec<[u8; 32]> = stored.difference(&self.dev.blocked.iter().copied().collect()).copied().collect();
        self.dev.blocked.retain(|a| stored.contains(a));
        for a in &blocked {
            self.dev.block(*a);
            self.end_join(a, &joins, now, rng);
            // M5a §5.3
            self.stop_sending(a, waiting.remove(a).unwrap_or_default(), now, rng);
            self.dev.link_devices.retain(|(x, _)| x != a);
        }
        for a in gone.iter().filter(|a| !stored.contains(*a)) {
            forget_account(&self.store, &mut self.dev, a);
        }
        for a in blocked.iter().chain(gone) {
            // M5a §5.6: its duty and bucket go from the router too
            let outs = self.router.step(RIn::DropDuty(*a), now, rng);
            self.handle_router(outs, now, rng);
            // what this step has queued for it
            self.out.retain(|r| r.to_account.as_ref() != Some(a));
            if let Some(c) = self.contacts.remove(a) {
                let _ = ev.send(Event::RestoreRemoved { conv: ConvId(conv_of(a)), display_name: c.name, blocked: stored.contains(a) });
            }
        }
        self.backup_changed();
        self.dirty = true;
    }

    /// The blocks of a version 1 copy from `week`. Whether anything changed.
    fn copy_found(&mut self, week: u32, blocks: &[[u8; 32]], now: u64, rng: &mut dyn CryptoRng, ev: &mpsc::UnboundedSender<Event>) -> Result<bool, IdentityError> {
        let before = (self.joins_under_way(), account::all_waiting_rows(self.store.conn())?);
        let added = restore::add_v1_blocks(&mut self.store, &self.account, blocks, week, now)?;
        // beside a version 2 blob that knows better it is no news
        if !added.is_empty() || restore::state(&self.store)?.is_some_and(|s| s.chosen.is_none()) {
            let _ = ev.send(Event::BackupRestored { blocked: blocks.len() as u32 });
        }
        trace(format_args!("restore: a version 1 copy, {} blocks ({} new)", blocks.len(), added.len()));
        if added.is_empty() {
            return Ok(false);
        }
        self.follow_restore(&added, before, now, rng, ev);
        // whoever is blocked knows the own set
        self.rotate_keys(now, rng);
        Ok(true)
    }

    /// Puts blob `b` in, over the one the restore stands on.
    fn blob_found(&mut self, keys: Option<&AccountKeys>, b: &AccountBackupV2, now: u64, rng: &mut dyn CryptoRng, ev: &mpsc::UnboundedSender<Event>) -> Result<(), IdentityError> {
        let before = (self.joins_under_way(), account::all_waiting_rows(self.store.conn())?);
        let newer = restore::state(&self.store)?.is_some_and(|s| s.chosen.is_some());
        let r = account::replace_restore_v2(&mut self.store, &self.account, keys, b, now, rng)?;
        trace(format_args!("restore: a version 2 blob, {} contacts, {} gone, a newer one: {newer}", r.contacts.len(), r.dropped.len()));
        self.follow_restore(&r.dropped, before, now, rng, ev);
        // a setting that the blob doesn't name is the app's again
        (self.read_receipts, self.link_previews) = (true, true);
        self.reload_settings();
        self.own_source(&r.aks.tag_key, now, rng);
        // the manifest, the set and the asks to the mailboxes, to whom has a session, by their marks
        self.rotate_keys(now, rng);
        // no session comes about without this manifest and its records, so they are due to nobody
        self.id_missed.retain(|(_, d, what, _)| *d != DEVICES_UNKNOWN || !matches!(*what, ctype::MANIFEST | ctype::PREKEY));
        for (slot, acc) in &r.mailbox_releases {
            self.send_quiet(acc, ctype::MAILBOX_RELEASE, hp_wire::sync::MailboxRelease { slot: *slot }.encode().map(|p| p.to_vec()).unwrap_or_default(), now, rng);
        }
        let blocked = stored_blocks(&self.store).len() as u32;
        let _ = ev.send(Event::RestoreApplied { contacts: r.contacts.len() as u32, left_out: r.left_out, newer });
        let _ = ev.send(Event::BackupRestored { blocked });
        self.on_restored(&r);
        Ok(())
    }

    /// For step 6d: a blob is in the store and in memory. §6.3 steps 4 to 6 start here: the beacon
    /// and the pull in `r.contacts`' order (`engine::beacon`), and the push (`engine::push`).
    fn on_restored(&mut self, r: &account::RestoredV2) {
        self.beacon.restored(r.contacts.iter().map(|(a, _)| *a));
        self.push.restored();
    }
}

/// Every account blocked in the store.
fn stored_blocks(store: &Store) -> BTreeSet<[u8; 32]> {
    let rows: Vec<Vec<u8>> = store.conn().prepare("SELECT account_id FROM blocklist").and_then(|mut st| st.query_map([], |r| r.get(0)).map(|it| it.flatten().collect())).unwrap_or_default();
    rows.iter().filter_map(|a| a.as_slice().try_into().ok()).collect()
}

impl Engine {
    /// After an account exists: a search that the store says is under way goes on. `seed`: the
    /// account slot was unlocked for this start.
    pub(super) fn resume_search(&mut self, seed: Option<&SecretBytes<32>>, now: u64) {
        let Some(live) = self.live.as_mut() else { return };
        live.take_up_search(now);
        if let Some(seed) = seed {
            self.unlocked(seed, now);
        }
    }

    /// Whether a restore's search is under way, so that no device may be linked (§6.3 step 1): the
    /// new one would know nothing of it, and could post over a backup that isn't found yet.
    pub(super) fn searching(&self) -> bool {
        self.live.as_ref().is_some_and(|l| l.search.is_some())
    }

    /// A blob waits for the account slot, and could go in now.
    pub(super) fn blob_waits(&self) -> bool {
        self.live.as_ref().is_some_and(|l| l.search.as_ref().is_some_and(|s| s.waits) && l.may_restore())
    }

    /// For `LinkDevice`: the user is asked to unlock for a blob that waits, and a search that has
    /// nothing else to wait for ends.
    pub(super) fn unlock_for_blob(&mut self, now: u64) {
        if self.blob_waits()
            && let Some(live) = self.live.as_ref()
            && let Ok(seed) = live.account.root_seed(&live.store, &mut *self.plat.vault, &mut *self.plat.auth)
        {
            self.unlocked(&seed, now);
            self.search_step(now);
        }
    }

    /// The account slot was unlocked, by whatever the user did: a blob that waited goes in, and a
    /// search that had no keys gets them.
    pub(super) fn unlocked(&mut self, seed: &SecretBytes<32>, now: u64) {
        let Some(live) = self.live.as_mut() else { return };
        if live.recovery.is_none() {
            live.recovery = Some(RecoveryKeys::derive(seed));
        }
        if let (Some(s), Some(k)) = (live.search.as_mut(), live.recovery.as_ref())
            && s.search.is_none()
            && now < s.deadline_ms
        {
            s.search = Some(Search::new(k, now));
        }
        if !self.blob_waits() {
            return;
        }
        let Some(live) = self.live.as_mut() else { return };
        let rng = &mut *self.plat.rng;
        let r = match restore::state(&live.store) {
            Ok(Some(st)) => match &st.newer {
                Some(b) => live.blob_found(Some(&AccountKeys::derive(seed)), b, now, rng, &self.ev),
                None => Ok(()),
            },
            Ok(None) => Ok(()),
            Err(e) => Err(e),
        };
        if let Err(e) = &r {
            trace(format_args!("restore: the blob that waited: {e:?}"));
        }
        // one that can't go in although the slot is open would keep the search for good
        let over = match &r {
            Ok(()) => true,
            Err(e) => !storage(e) && restore::drop_newer(&mut live.store).is_ok(),
        };
        if let Some(s) = live.search.as_mut().filter(|_| over) {
            s.waits = false;
            s.found |= r.is_ok();
        }
        if r.is_ok() {
            self.after_key_rotation();
        }
    }

    /// Once per tick, so never while a commit waits: what was found is applied, and the search
    /// ends when its time is over.
    pub(super) fn search_step(&mut self, now: u64) {
        let heard = self.heard(now);
        let Some(live) = self.live.as_mut() else { return };
        let Some(s) = live.search.as_mut() else { return };
        if let Some(s) = s.search.as_mut() {
            s.heard(heard);
        }
        // a clock set back must not make the search longer
        if s.deadline_ms > now.saturating_add(restore::RESTORE_SEARCH_MS)
            && let Ok(Some(d)) = restore::deadline(&mut live.store, now)
        {
            s.deadline_ms = d;
        }
        s.apply_ms = s.apply_ms.min(now.saturating_add(AGAIN_MS));
        if now >= s.apply_ms && (!s.copies.is_empty() || s.blob.is_some()) && live.may_restore() {
            self.apply_found(now);
        }
        let Some(live) = self.live.as_mut() else { return };
        let Some(s) = live.search.as_mut() else { return };
        if now < s.deadline_ms {
            return;
        }
        s.search = None;
        // a blob that waits is the account's newest state: neither a post nor a new device before it
        if s.waits || !s.copies.is_empty() || s.blob.is_some() {
            return;
        }
        let found = s.found;
        match restore::end_search(&mut live.store, now, &mut *self.plat.rng) {
            Ok(()) => {
                live.search = None;
                // from now on this device posts
                live.backup_changed();
                live.dirty = true;
                trace(format_args!("restore: the search has ended, found: {found}"));
                let _ = self.ev.send(Event::RestoreSearchEnded { found });
            }
            Err(e) => trace(format_args!("restore: the search's end: {e:?}")),
        }
    }

    /// Applies what was found. What the storage refuses is kept and tried again.
    fn apply_found(&mut self, now: u64) {
        let Some(live) = self.live.as_mut() else { return };
        let Some(s) = live.search.as_mut() else { return };
        let rng = &mut *self.plat.rng;
        let (waits, copies, blob) = (s.waits, std::mem::take(&mut s.copies), s.blob.take());
        let mut refused = false;
        let (mut left, mut changed, mut found) = (Vec::new(), false, false);
        for (week, blocks) in copies {
            match live.copy_found(week, &blocks, now, rng, &self.ev) {
                Ok(c) => (changed, found) = (changed | c, true),
                Err(e) => {
                    trace(format_args!("restore: a version 1 copy: {e:?}"));
                    if storage(&e) {
                        left.push((week, blocks));
                    }
                }
            }
        }
        refused |= !left.is_empty();
        let mut back = None;
        let mut now_waits = false;
        if let Some(v) = blob
            && let Some(b) = v.best()
        {
            let r = match restore::needs_manifest(&live.store, &live.account, b) {
                Ok(false) => live.blob_found(None, b, now, rng, &self.ev).map(|()| true),
                // asked once: while one waits, a newer one takes its place
                Ok(true) if waits => restore::keep_newer(&mut live.store, b, rng).map(|_| false),
                Ok(true) => match live.account.aik(&live.store, &mut *self.plat.vault, &mut *self.plat.auth) {
                    Ok(k) => live.blob_found(Some(&k), b, now, rng, &self.ev).map(|()| true),
                    Err(_) => restore::keep_newer(&mut live.store, b, rng).map(|_| {
                        now_waits = true;
                        let _ = self.ev.send(Event::RestoreWaitsForUnlock);
                        false
                    }),
                },
                Err(e) => Err(e),
            };
            match r {
                Ok(applied) => (changed, found) = (changed | applied, true),
                Err(e) => {
                    trace(format_args!("restore: a version 2 blob: {e:?}"));
                    if storage(&e) {
                        refused = true;
                        back = Some(v);
                    }
                }
            }
        }
        if let Some(s) = live.search.as_mut() {
            s.copies = left;
            s.keep(back.map(Found::V2));
            s.waits |= now_waits;
            s.found |= found;
            if refused {
                s.apply_ms = now.saturating_add(AGAIN_MS);
            }
        }
        if changed {
            self.after_key_rotation();
        }
    }
}

impl Live {
    /// Whether what a restore found may be written now: no commit waits, the disk has room, and no
    /// own manifest is being made or waits for its commit (M5a §3.2, R1).
    fn may_restore(&self) -> bool {
        self.unwritten.is_none() && self.blocked.is_none() && !self.aks_held && self.revoking.is_none()
    }
}

#[cfg(test)]
mod tests;
