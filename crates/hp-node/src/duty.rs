//! M5a §5 (step 6d, chunk E): the engine's mailbox duty driver. The rules and the rows are
//! `hp_identity::mailbox_store`'s; this module decides when they run and turns what they decide
//! into the sends, the sync ops and the router's duties that the engine (`Live`) carries out.
//!
//! **Owner side.** The choice runs on the own device that `mailbox::chooser` names, when
//! `choice_due` says so; its `MailboxAsk`s and `MailboxRelease`s go to every device of each contact
//! (the session layer sends a mailbox object to every device of the peer account). An answer goes
//! to `on_answer`; an accepted key reaches the address key set by `account::mailbox_update_tick`,
//! whose new set gets its `AksUpdate` op (kind 7). A rotation or a revocation makes new mailbox
//! keys: their `AksUpdate`, a `MailboxChoice` op (kind 15) per asked slot, and the asks. All of
//! these are owed by marks in the store until they are made or sent (`account::SetOwed`).
//! Contacts are seen (`record_seen`, at most once an hour each) when one of their devices answers or
//! a link binds to it, and met (`record_met`) when that link is a LAN link (V8); the rings go to the
//! own other devices once a day (`presence_ops`, kind 20, not stored).
//!
//! **Mailbox side.** An ask goes to `on_ask` with the total cap (the platform's, at most 10 % of the
//! free disk read every `MAILBOX_FREE_DISK_EVERY`); the answer goes back to every device of the
//! owner. `on_release`, `owner_seen` and `duty_tick` keep the duties. The router always gets the
//! whole duty set ([`router_duties`], orch Q-6d-5), a released duty included (`serving = false`:
//! it takes nothing new and still hands over what it holds).
//!
//! **Sender side.** [`mailbox_tags`]: slots 1 to 3 of a bundle for an account with mailboxes hold
//! the tags of up to 3 of its mailboxes, each of build epoch + 3, and are random otherwise; never of a
//! mailbox key that this account itself serves ([`not_served`]).
//!
//! Nothing here logs: account ids, keys and tags stay out of every trace.

use std::collections::BTreeMap;

use hp_crypto::{tag, SecretBytes, TagKind};
use hp_identity::due::due;
use hp_identity::mailbox_store::{self, AnswerOutcome, AskOutcome, ChoiceMemory, ChoiceOutcome, InMailbox, MailboxNews, MailboxSends};
use hp_identity::syncrepair::SyncHashKey;
use hp_identity::syncstore::{self, OwnDevices};
use hp_identity::{account, mailbox, Account};
use hp_store::Store;
use hp_wire::consts::{MAILBOX_CHOICE_EVERY, MAILBOX_FREE_DISK_EVERY, MAILBOX_QUOTA_PER_OWNER, MAILBOX_TOTAL_CAP_DESKTOP, MAILBOX_TOTAL_CAP_PHONE, RELAY_STORE_DEFAULT, TAG_LISTEN_EPOCHS};
use hp_wire::session::ctype;
use hp_wire::sync::{sync_kind, MailboxAnswer, MailboxAsk, MailboxRelease, SyncOp};
use hp_wire::SecretKey32;
use rand_core::CryptoRng;
use subtle::ConstantTimeEq;
use zeroize::Zeroizing;

type Acc = [u8; 32];

const HOUR_MS: u64 = 3_600_000;
/// `settings` key: when the presence rings last went to the own other devices (u64 BE, ms).
const SETTING_PRESENCE: &str = "mailbox_presence_ms";

fn ms(d: core::time::Duration) -> u64 {
    d.as_millis() as u64
}

/// One mailbox object to send to every device of `to` (`Live::send_obj`).
pub(crate) struct Send {
    pub to: Acc,
    pub ctype: u8,
    pub payload: Zeroizing<Vec<u8>>,
}

/// What the driver decided, for the engine.
#[derive(Default)]
pub(crate) struct Out {
    pub sends: Vec<Send>,
    /// `ContactPresence` ops: a `SYNC` to the own other devices each, not stored here.
    pub own_sync: Vec<SyncOp>,
    /// The served owners changed: the router gets the whole duty set again.
    pub duties: bool,
    /// The own mailboxes changed (`Live::on_mailboxes_changed`).
    pub mailboxes: bool,
    /// The free disk was read: the router's total cap from now on.
    pub cap: Option<u64>,
    /// The storage refused what a received object changes: it is still to be applied.
    pub refused: bool,
}

/// Whether the storage refused it (`StoreError::is_storage`).
pub(crate) fn refused<T>(r: &Result<T, hp_identity::IdentityError>) -> bool {
    matches!(r, Err(hp_identity::IdentityError::Store(e)) if e.is_storage())
}

impl Out {
    fn ask(&mut self, to: Acc, a: &MailboxAsk) {
        if let Ok(p) = a.encode() {
            self.sends.push(Send { to, ctype: ctype::MAILBOX_ASK, payload: p });
        }
    }

    fn release(&mut self, to: Acc, slot: u8) {
        if let Ok(p) = (MailboxRelease { slot }).encode() {
            self.sends.push(Send { to, ctype: ctype::MAILBOX_RELEASE, payload: Zeroizing::new(p.to_vec()) });
        }
    }

    fn answer(&mut self, to: Acc, a: MailboxAnswer) {
        if let Ok(p) = a.encode() {
            self.sends.push(Send { to, ctype: ctype::MAILBOX_ANSWER, payload: Zeroizing::new(p.to_vec()) });
        }
    }

    fn choice(&mut self, c: &ChoiceOutcome) {
        for (acc, slot) in &c.releases {
            self.release(*acc, *slot);
            self.mailboxes = true;
        }
        for (acc, a) in &c.asks {
            self.ask(*acc, a);
            self.mailboxes = true;
        }
    }

    /// What another own device's mailbox op changed here (`Answer::mailbox`).
    pub fn news(&mut self, n: MailboxNews) {
        for (acc, slot) in n.release {
            self.release(acc, slot);
        }
        for (acc, a) in n.ask {
            self.ask(acc, &a);
        }
        self.duties |= n.duties_changed;
        self.mailboxes |= n.mailboxes_changed;
    }
}

/// At most what this device holds for mailbox owners while the router keeps every bundle it holds in
/// memory (node-local; orch, issue #1, 8028580938): with `MAILBOX_TOTAL_CAP_DESKTOP` (4 GiB) forty
/// contacts that fill their 100 MB would take a computer down. It goes once the router reads the
/// bundles from `relay.db` when they are sent.
///
/// A bundle takes about 1.5 KB in memory and counts as 544 bytes here, so 256 MiB on a phone and 1 GiB on a
/// desktop were 0.75 and 3 GB (measured by the Cloud helper, docs/reports/M5a-relay-payloads-proposal.md).
/// These are 0.29 and 0.87 GB, until the router's indexes are smaller (orch, 8105419355).
const HELD_IN_MEMORY_PHONE: u64 = MAILBOX_QUOTA_PER_OWNER;
const HELD_IN_MEMORY_DESKTOP: u64 = 3 * MAILBOX_QUOTA_PER_OWNER;

/// The same for what a phone carries for strangers and others: about 0.15 GB instead of the 0.48 that
/// `RELAY_STORE_DEFAULT` (200 MiB) would take. A desktop keeps all of that.
const RELAY_IN_MEMORY_PHONE: u64 = 64 << 20;

/// The relay store's quota on this platform.
pub(crate) fn relay_quota(mobile: bool) -> u64 {
    if mobile { RELAY_IN_MEMORY_PHONE.min(RELAY_STORE_DEFAULT) } else { RELAY_STORE_DEFAULT }
}

/// The total cap of the mailbox storage on this platform, before the free disk is looked at.
pub(crate) fn platform_cap(mobile: bool) -> u64 {
    if mobile { HELD_IN_MEMORY_PHONE.min(MAILBOX_TOTAL_CAP_PHONE) } else { HELD_IN_MEMORY_DESKTOP.min(MAILBOX_TOTAL_CAP_DESKTOP) }
}

/// The driver's memory for one loaded account. Only the presence time is kept across a restart
/// (`settings`); the rest starts again empty (a contact full today may be asked once more, as
/// `ChoiceMemory` says).
pub(crate) struct Driver {
    mem: ChoiceMemory,
    /// Own other devices → when a `SYNC` was last heard from one (the choice's "saw the newest
    /// sync op in the last 24 h", as this device can tell it).
    heard: BTreeMap<[u8; 16], u64>,
    platform_cap: u64,
    cap: u64,
    disk_ms: Option<u64>,
    presence_ms: u64,
    /// Owners who are told that this mailbox has ended their duty (`unnamed_owners`): it ends at the
    /// next check, when the answer has been stored. A stop in between tells them once more.
    ending: std::collections::BTreeSet<Acc>,
    /// Contacts → the hour they were last recorded as seen, and whether unmetered (one write an
    /// hour each).
    seen_hour: BTreeMap<Acc, (u64, bool)>,
}

impl Driver {
    /// `platform_cap`: [`platform_cap`].
    pub fn new(store: &Store, platform_cap: u64) -> Driver {
        let presence_ms = store
            .conn()
            .query_row("SELECT value FROM settings WHERE key = ?1", [SETTING_PRESENCE], |r| r.get::<_, Vec<u8>>(0))
            .ok()
            .and_then(|v| <[u8; 8]>::try_from(v.as_slice()).ok())
            .map_or(0, u64::from_be_bytes);
        Driver { mem: ChoiceMemory::default(), heard: BTreeMap::new(), platform_cap, cap: platform_cap, disk_ms: None, presence_ms, ending: Default::default(), seen_hour: BTreeMap::new() }
    }

    /// The mailbox storage's total cap now (`mailbox_store::total_cap`).
    #[cfg(test)]
    pub fn cap(&self) -> u64 {
        self.cap
    }

    /// The total cap by the free disk read now (`None`: unknown, the platform cap alone). The router
    /// gets the same one: what is asked for and what is kept go by one cap (M5a §5.4).
    pub fn read_disk(&mut self, free_disk: Option<u64>, now: u64) -> u64 {
        self.disk_ms = Some(now);
        self.cap = free_disk.map_or(self.platform_cap, |f| mailbox_store::total_cap(self.platform_cap, f));
        self.cap
    }

    /// A `SYNC` was heard from own device `d`.
    pub fn heard_from(&mut self, d: [u8; 16], now: u64) {
        self.heard.insert(d, now);
    }

    /// When own device `d` was last heard since this start.
    pub fn heard_ms(&self, d: &[u8; 16]) -> Option<u64> {
        self.heard.get(d).copied()
    }

    /// Whether this device runs the choice (§5.2): the lowest device id among this one and the own
    /// devices of the current manifest heard from in the last 24 h.
    fn chooser(&self, own: &OwnDevices, now: u64) -> bool {
        let mut seen: Vec<([u8; 16], u64)> = self.heard.iter().filter(|(d, _)| own.current.contains(d)).map(|(d, t)| (*d, *t)).collect();
        seen.push((own.device, now));
        mailbox::chooser(&seen, now) == Some(own.device)
    }

    /// The driver's timers, with the engine's rotation check (once a minute): the free disk (every
    /// `MAILBOX_FREE_DISK_EVERY`, `free_disk` is called only then; `None`: unknown, the platform
    /// cap alone), the duties' timers, the choice, the mailbox update and the daily presence ops.
    /// Runs before the rotation, so a mailbox update's set goes out with the same check.
    pub fn tick(&mut self, store: &mut Store, account: &Account, hk: Option<&SyncHashKey>, free_disk: impl FnOnce() -> Option<u64>, now: u64, rng: &mut dyn CryptoRng) -> Out {
        let mut out = Out::default();
        if self.disk_ms.is_none_or(|t| due(t, ms(MAILBOX_FREE_DISK_EVERY), now)) {
            out.cap = Some(self.read_disk(free_disk(), now));
        }
        let Some(hk) = hk else { return out };
        let Ok(own) = OwnDevices::load(store, account) else { return out };
        // mailbox side: idle owners released, empty released duties forgotten
        out.duties |= mailbox_store::duty_tick(store, hk, &own, now, rng).unwrap_or(false);
        // owners whose sets no longer name this account's key: told once, by one own device
        let told = std::mem::take(&mut self.ending);
        if self.chooser(&own, now) {
            for (owner, slot) in mailbox_store::unnamed_owners(store, now).unwrap_or_default() {
                if told.contains(&owner) {
                    out.duties |= mailbox_store::end_unnamed(store, hk, &own, &owner, now, rng).unwrap_or(false);
                } else {
                    out.answer(owner, MailboxAnswer { slot, accept: false });
                    self.ending.insert(owner);
                }
            }
        }
        // owner side: the choice
        if self.chooser(&own, now)
            && mailbox_store::choice_due(store, now).unwrap_or(false)
            && let Ok(c) = mailbox_store::choose_now(store, hk, &own, &mut self.mem, now, rng)
        {
            out.choice(&c);
        }
        // an accepted or released mailbox reaches the address key set (V6, batched)
        // its `AksUpdate` op is owed by the set's mark (`Live::after_own_set`, in the same check)
        let chooser = self.chooser(&own, now);
        if let Ok(Some(_)) = account::mailbox_update(store, account, chooser, now, rng) {
            out.mailboxes = true;
        }
        // the presence rings, once a day, to the own other devices
        if !own.others().is_empty() && due(self.presence_ms, ms(MAILBOX_CHOICE_EVERY), now) {
            if let Ok(ops) = mailbox_store::presence_ops(store, &own, now) {
                out.own_sync.extend(ops);
            }
            self.presence_ms = now;
            let _ = store.transaction(|tx, _| Ok(tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", hp_store::sql::params![SETTING_PRESENCE, &now.to_be_bytes()[..]])?));
        }
        out
    }

    /// The `MailboxAsk`s that a set with new mailbox keys owes ([`account::SetOwed`]): one for each
    /// mailbox asked or active now, with the key its row holds now. `None` when they cannot be read.
    pub fn owed_asks(&self, store: &Store) -> Option<Out> {
        let mut out = Out::default();
        for (acc, a) in &account::mailbox_asks_now(store).ok()? {
            out.ask(*acc, a);
            out.mailboxes = true;
        }
        Some(out)
    }

    /// Makes the sync ops that an own set made here still owes ([`account::SetOwed`]): its
    /// `AksUpdate` (kind 7), and with new mailbox keys a `MailboxChoice` (kind 15) for each slot
    /// asked or active. Each is stored by its own transaction and waits for every own other device
    /// from then on; a stop before the marks are cleared makes them again, saying the same. An op
    /// that cannot be made now (no sync hash key yet) stays owed. Whether any was made.
    pub fn owed_ops(&self, store: &mut Store, account: &Account, hk: Option<&SyncHashKey>, now: u64, rng: &mut dyn CryptoRng) -> bool {
        let Ok(owed) = account::set_owed(store) else { return false };
        if owed.aks_op.is_none() && owed.mailbox_ops.is_none() {
            return false;
        }
        let (Some(hk), Ok(own)) = (hk, OwnDevices::load(store, account)) else { return false };
        let mut op = |store: &mut Store, kind: u8, key: &[u8]| -> bool {
            syncstore::body_now(store, kind, key).ok().flatten().is_some_and(|body| syncstore::make_op(store, hk, &own, body, now, rng).is_ok())
        };
        let mut done = account::SetOwed::default();
        if owed.aks_op.is_some() && op(store, sync_kind::AKS_UPDATE, &account.account_id) {
            done.aks_op = owed.aks_op;
        }
        if owed.mailbox_ops.is_some()
            && let Ok(slots) = account::mailbox_op_slots(store)
            && slots.iter().all(|slot| op(store, sync_kind::MAILBOX_CHOICE, &[*slot]))
        {
            done.mailbox_ops = owed.mailbox_ops;
        }
        let _ = store.transaction(|tx, _| Ok(account::clear_owed(tx, &done)?));
        done != account::SetOwed::default()
    }

    /// A mailbox object (`MailboxAsk`, `MailboxAnswer`, `MailboxRelease`) from contact `from`, sent
    /// at `sent_ms`. The session layer took it only from a contact, in its own conversation, and
    /// parsed it; `mailbox_store` decides whether `from` may ask (a final contact, not blocked).
    /// `then` goes in the transaction that applies it (M5a §7.7).
    #[allow(clippy::too_many_arguments)]
    pub fn on_control(&mut self, store: &mut Store, account: &Account, hk: Option<&SyncHashKey>, from: &Acc, ct: u8, sent_ms: u64, payload: &[u8], now: u64, rng: &mut dyn CryptoRng, then: InMailbox<'_>) -> Out {
        let mut out = Out::default();
        let (Some(hk), Ok(own)) = (hk, OwnDevices::load(store, account)) else { return out };
        match ct {
            ctype::MAILBOX_ASK => {
                let Ok(a) = MailboxAsk::decode(payload) else { return out };
                let r = mailbox_store::on_ask_in(store, hk, &own, from, &a, sent_ms, self.cap, now, rng, then);
                out.refused = refused(&r);
                if let Ok(AskOutcome::Answer(ans)) = r {
                    out.duties |= ans.accept;
                    out.answer(*from, ans);
                }
            }
            ctype::MAILBOX_ANSWER => {
                let Ok(a) = MailboxAnswer::decode(payload) else { return out };
                let r = mailbox_store::on_answer_in(store, hk, &own, &mut self.mem, from, &a, sent_ms, now, rng, then);
                out.refused = refused(&r);
                match r {
                    Ok(AnswerOutcome::Accepted) => out.mailboxes = true,
                    Ok(AnswerOutcome::AskedAgain(k)) => out.ask(*from, &k),
                    Ok(AnswerOutcome::Replaced(c)) => out.choice(&c),
                    _ => {}
                }
            }
            ctype::MAILBOX_RELEASE => {
                let Ok(r) = MailboxRelease::decode(payload) else { return out };
                let r = mailbox_store::on_release_in(store, hk, &own, from, &r, sent_ms, now, rng, then);
                out.refused = refused(&r);
                out.duties |= r.unwrap_or(false);
            }
            _ => {}
        }
        out
    }

    /// A set or manifest of `owner` was taken (`mailbox_store::owner_set`). Whether the duties
    /// changed.
    pub fn owner_set(&mut self, store: &mut Store, account: &Account, hk: Option<&SyncHashKey>, owner: &Acc, now: u64, rng: &mut dyn CryptoRng) -> bool {
        let (Some(hk), Ok(own)) = (hk, OwnDevices::load(store, account)) else { return false };
        mailbox_store::owner_set(store, hk, &own, owner, self.cap, now, rng).unwrap_or(false)
    }

    /// A device of contact `acc` answered or was seen (`unmetered`: over an unmetered internet
    /// link), or met on a LAN link (`met`, V8: once per link that binds to it). Its presence ring
    /// takes the hour once; if this account serves `acc`, the duty's sighting moves on.
    #[allow(clippy::too_many_arguments)]
    pub fn seen(&mut self, store: &mut Store, account: &Account, hk: Option<&SyncHashKey>, acc: &Acc, unmetered: bool, met: bool, now: u64, rng: &mut dyn CryptoRng) {
        if *acc == account.account_id {
            return;
        }
        if met {
            let _ = mailbox_store::record_met(store, acc, now);
        }
        let hour = now / HOUR_MS;
        // one write an hour, and one more if the hour's first sighting was not unmetered
        if self.seen_hour.get(acc).is_some_and(|&(h, u)| h == hour && (u || !unmetered)) {
            return;
        }
        self.seen_hour.insert(*acc, (hour, unmetered));
        let _ = mailbox_store::record_seen(store, acc, now, unmetered);
        if let Some(hk) = hk
            && let Ok(own) = OwnDevices::load(store, account)
        {
            let _ = mailbox_store::owner_seen(store, hk, &own, acc, now, rng);
        }
    }
}

/// The objects that applying a mailbox object of `from` makes this account send, as
/// [`Driver::on_control`] returns them.
pub(crate) fn sends_of(from: &Acc, s: MailboxSends<'_>) -> Vec<Send> {
    let mut out = Out::default();
    if let Some(a) = s.answer {
        out.answer(*from, MailboxAnswer { slot: a.slot, accept: a.accept });
    }
    if let Some(k) = s.again {
        out.ask(*from, k);
    }
    if let Some(c) = s.choice {
        out.choice(c);
    }
    out.sends
}

/// Whether a mailbox object that a stop kept from going to `to` (M5a §7.7) still says what stands
/// here, so that sent late it undoes nothing newer. `to` is a final contact and
/// - an ask: `to` still has that slot, with that key;
/// - a release: that slot is not (again) `to`'s;
/// - an answer: `accept` while this account serves `to` in that slot, `full` while it does not
///   serve it.
pub(crate) fn still_said(store: &Store, to: &Acc, ct: u8, object: &[u8]) -> bool {
    if account::contact_state(store, to).ok().flatten() != Some(false) || account::blocked(store, to).unwrap_or(true) {
        return false;
    }
    match ct {
        ctype::MAILBOX_ASK => {
            let (Ok(a), Ok(now)) = (MailboxAsk::decode(object), account::mailbox_asks_now(store)) else { return false };
            now.iter().any(|(acc, n)| acc == to && n.slot == a.slot && bool::from(n.key.expose_secret().ct_eq(a.key.expose_secret())))
        }
        ctype::MAILBOX_RELEASE => {
            let (Ok(r), Ok(now)) = (MailboxRelease::decode(object), account::current_mailboxes(store)) else { return false };
            !now.iter().any(|m| m.account_id == *to && m.slot == r.slot)
        }
        ctype::MAILBOX_ANSWER => {
            let (Ok(a), Ok(d)) = (MailboxAnswer::decode(object), mailbox_store::duty_row(store.conn(), store.sealer(), to)) else { return false };
            let serving = d.filter(|d| d.state == mailbox_store::SERVING);
            if a.accept { serving.is_some_and(|d| d.slot == a.slot) } else { serving.is_none() }
        }
        _ => false,
    }
}

/// Whether this account serves `owner`, or still holds what it stored for it (a released duty): a
/// new address key set or manifest of such an owner changes the router's duty for it (§5.4).
pub(crate) fn serves(store: &Store, owner: &Acc) -> bool {
    mailbox_store::duty_row(store.conn(), store.sealer(), owner).ok().flatten().is_some()
}

/// The router's duties (orch Q-6d-5: always the whole set): every served owner, serving or
/// released, with its bucket's quota, its current tag key and the devices of its manifest, and the
/// tag key of its previous set while that is stored (the newest two are, M1a §8.3): only to hand
/// over what its bucket holds under it. An owner whose address key set is not known here is left
/// out (it cannot be handed over to).
pub(crate) fn router_duties(store: &Store) -> Vec<hp_route::MailboxDuty> {
    let Ok(duties) = mailbox_store::duties(store) else { return Vec::new() };
    let mut out = Vec::with_capacity(duties.len());
    for d in duties {
        let Ok(sets) = account::usable_aks(store, &d.owner, 2) else { continue };
        let Some((set, older)) = sets.split_first() else { continue };
        // a mailbox update keeps the tag key (V6)
        let prev = older.iter().filter(|s| !bool::from(s.tag_key.expose_secret()[..].ct_eq(&set.tag_key.expose_secret()[..])));
        let devices = account::load_manifest(store, &d.owner).ok().flatten().map(|(m, _)| m.devices.iter().map(|x| x.device_id).collect()).unwrap_or_default();
        out.push(hp_route::MailboxDuty {
            owner: d.owner,
            quota: d.quota,
            owner_tag_key: SecretBytes::from_array(*set.tag_key.expose_secret()),
            // the owner has kept that set's tags to the day after it stopped listening on them
            prev_tag_keys: prev.map(|s| (SecretBytes::from_array(*s.tag_key.expose_secret()), set.effective_epoch.saturating_add(u64::from(hp_wire::consts::AKS_OLD_LISTEN)))).collect(),
            mbox_key: SecretBytes::from_array(*d.key.expose_secret()),
            owner_devices: devices,
            serving: d.serving,
        });
    }
    out
}

/// The mailbox keys of a recipient's set that an own bundle may carry tags of (M5a §5.3, orch's
/// condition): `keys` less every key this account serves an owner under. This device's interest
/// filter lists those owners' mailbox tags, so whoever holds one of its own bundles under such a tag
/// (the owner's devices apart) could tell that this device wrote it.
///
/// Every duty row counts, whoever its owner is: a contact may give this mailbox the key of another
/// one as its own. So does a released duty, and one whose quota holds nothing. The filter no longer
/// lists them, but a neighbour may have kept a filter that did, an own other device may still list
/// them, and no copy is lost: this account takes nothing more under such a key. Duties that cannot be read
/// leave no key at all. The keys are compared in constant time.
pub(crate) fn not_served(store: &Store, keys: Vec<SecretKey32>) -> Vec<SecretKey32> {
    if keys.is_empty() {
        return keys;
    }
    let Ok(duties) = mailbox_store::duties(store) else { return Vec::new() };
    let served = |k: &SecretKey32| bool::from(duties.iter().fold(subtle::Choice::from(0), |hit, d| hit | d.key.expose_secret()[..].ct_eq(&k.expose_secret()[..])));
    keys.into_iter().filter(|k| !served(k)).collect()
}

/// M5a §5.3 (HLD §8.4, D5): the mailbox tags for slots 1 to 3 of a bundle built now for an account
/// whose current set has the mailbox keys `keys`: one tag for each of up to 3 of its mailboxes,
/// drawn per bundle. It is of build epoch + 3, the last day that a mailbox lists now (it lists the
/// current epoch and the next 3, and accepts back to `MAILBOX_HOLD_EPOCHS`): so each of them can
/// be found on the build day and the 3 days after it, and the tag is recognisable for no more than
/// the 4 days of HLD §14 (Q-6d-1).
///
/// With fewer than 3 mailboxes the slots left over stay random, as for an account without any, so
/// nobody who carries the bundle sees how many there are. They held the same mailboxes' tags of
/// build epoch + 2 and + 1: those are there again in the next days' bundles, so they tied each
/// day's slot 0 to the next one's, without an end (orch, issue #1, 8021316714).
pub(crate) fn mailbox_tags(keys: &[SecretKey32], now: u64, rng: &mut dyn CryptoRng) -> Vec<[u8; 8]> {
    if keys.is_empty() {
        return Vec::new();
    }
    let mut idx: Vec<usize> = (0..keys.len()).collect();
    // a partial Fisher-Yates draw of up to 3 distinct mailboxes
    let n = idx.len().min(3);
    for i in 0..n {
        let j = i + (rng.next_u64() % (idx.len() - i) as u64) as usize;
        idx.swap(i, j);
    }
    let last = crate::outbound::epoch_of(now) + u64::from(TAG_LISTEN_EPOCHS) - 1;
    idx.iter().take(n).filter_map(|i| keys.get(*i)).map(|key| tag(&SecretBytes::from_array(*key.expose_secret()), TagKind::Mailbox, last)).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::test_rng::TestRng;

    const T0: u64 = 1_800_000_000_000;
    const DAY: u64 = 86_400_000;

    fn keys(n: u8) -> Vec<SecretKey32> {
        (0..n).map(|i| SecretKey32::from_bytes([i + 1; 32])).collect()
    }

    fn mtag(i: u8, epoch: u64) -> [u8; 8] {
        tag(&SecretBytes::from_array([i + 1; 32]), TagKind::Mailbox, epoch)
    }

    /// Which mailbox and which epoch each tag is of (0 to 5 days after the build).
    fn slots(n: u8, seed: u64) -> Vec<(u8, u64)> {
        let t = mailbox_tags(&keys(n), T0, &mut TestRng::seeded(seed));
        assert_eq!(t.len(), usize::from(n.min(3)), "{n} mailboxes: one tag of each that is drawn");
        t.iter().map(|x| (0..n).flat_map(|i| (0..6).map(move |d| (i, d))).find(|(i, d)| mtag(*i, T0 / DAY + d) == *x).expect("a mailbox tag")).collect()
    }

    /// §5.3 (Q-6d-1): the tag of each mailbox is of build epoch + 3, the last day that a mailbox lists.
    #[test]
    fn each_mailboxs_tag_is_of_the_last_day_it_lists() {
        for n in [1, 2, 3, 5] {
            let mut picked = std::collections::BTreeSet::new();
            for seed in 0..50 {
                let s = slots(n, seed);
                assert!(s.iter().all(|x| x.1 == 3), "{n} mailboxes: {s:?}");
                let who: std::collections::BTreeSet<u8> = s.iter().map(|x| x.0).collect();
                assert_eq!(who.len(), usize::from(n.min(3)), "{n} mailboxes: as many as there are slots for");
                picked.extend(who);
            }
            assert_eq!(picked.len(), usize::from(n), "every mailbox is drawn over 50 bundles");
        }
        assert!(mailbox_tags(&[], T0, &mut TestRng::seeded(2)).is_empty(), "none has none");
    }

    /// §5.3: nothing in slots 1 to 3 comes back on another day, however many mailboxes there are. A
    /// tag that did would tie the two days' tags in slot 0 to each other, and each day to the next.
    #[test]
    fn no_slot_ties_one_day_to_another() {
        let mut rng = TestRng::seeded(11);
        for n in 0..=5 {
            let mut seen: std::collections::BTreeMap<[u8; 8], u64> = std::collections::BTreeMap::new();
            for day in 0..8 {
                for _ in 0..20 {
                    let now = T0 + day * DAY;
                    let m = mailbox_tags(&keys(n), now, &mut rng);
                    let b = crate::outbound::unstamped_with(&[7; hp_wire::consts::ENVELOPE_LEN], [day as u8; 8], &crate::outbound::any_cover(), &m, None, now + DAY, &mut rng).unwrap();
                    let t = &b.tags()[1..4];
                    assert!(t[0] != t[1] && t[1] != t[2] && t[0] != t[2], "{n} mailboxes: no two slots are equal");
                    for t in t {
                        assert_eq!(*seen.entry(*t).or_insert(day), day, "{n} mailboxes: a tag of day {day} was there before");
                    }
                }
            }
        }
    }

    /// §5.3: with a right clock, every tag is one that a mailbox lists on the day of the build,
    /// the last days of `TAG_LISTEN_EPOCHS`.
    #[test]
    fn every_tag_is_listed_on_the_day_of_the_build() {
        for n in 1..=5 {
            assert!(slots(n, 7).iter().all(|(_, d)| *d < u64::from(TAG_LISTEN_EPOCHS)));
        }
    }
}
