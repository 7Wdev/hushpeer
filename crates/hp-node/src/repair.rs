//! M5a §4.4 (step 6b): the node's part of the lost-op repair, beside the rules in
//! `hp_identity::syncstore`. What it keeps in memory per own device (the links up to it, the
//! digests wanted, the round memory), when it sends (the triggers, the pending ops first, the
//! pace), the `sync_pending` drain whose rows the commit that writes their outbox rows deletes,
//! and the answers to an own device's `SYNC`.
//!
//! Everything here goes to one own device at a time (`Device::send_sync_to`) and comes from the
//! own account only: a `SYNC` from anyone else never reaches [`Repair::heard`]. A list on a live
//! link goes on that link only ([`Step::link`]), never as a bundle.
//!
//! Nothing here logs: device ids, keys and key hashes stay out of every trace.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use hp_identity::own_again::OwnRef;
use hp_identity::aks_lag::{self, Lag};
use hp_identity::{due, posting};
use hp_identity::syncrepair::{digest_after_pending, list_route, ListRoute, RepairMemory, SyncHashKey};
use hp_identity::account::ContactNews;
use hp_identity::mailbox_store::MailboxNews;
use hp_identity::syncstore::{self, Dev, Effect, OwnDevices};
use hp_identity::Account;
use hp_session::{Device, Event as SEv};
use hp_store::sql::Transaction;
use hp_store::Store;
use hp_wire::consts::{BUNDLE_MAX_LIFETIME, SYNC_DIGEST_EVERY};
use hp_wire::session::{ctype, ContentObject};
use hp_wire::sync::{sync_kind, OpId, SyncBody, SyncOp};
use hp_wire::SecretKey32;
use rand_core::CryptoRng;

/// How often the time this device was last running is written (`sync_alive_ms`), so that a start
/// after more than `BUNDLE_MAX_LIFETIME` offline is seen as one (node-local, not a protocol value).
const ALIVE_EVERY_MS: u64 = 10 * 60_000;
/// How often removals past their horizon are shrunk to `sync_gone` (node-local).
const SHRINK_EVERY_MS: u64 = 60 * 60_000;
/// Settings rows (`settings` table): when this device was last running, and when the daily
/// digest is next due. Both survive a restart; the rest of the repair's memory does not.
const SETTING_ALIVE: &str = "sync_alive_ms";
/// The longest wait of a digest after a pair-key proof (M5a §4.6).
pub(crate) const PROOF_WAIT_MAX_MS: u64 = 30_000;
const SETTING_DAILY: &str = "sync_daily_ms";
/// How often the newest `AksUpdate` goes again to an own device that has not confirmed it, when no
/// link to it comes up (node-local). Daily (orch, 7973979922): someone near who knows the old tag
/// can swallow a bundle, and until one arrives the device knows of no block and no revocation.
const AKS_AGAIN_EVERY_MS: u64 = 24 * 60 * 60_000;

fn ms(d: std::time::Duration) -> u64 {
    d.as_millis() as u64
}

/// A waiting op that went (or a row that went without a send) in this iteration: the commit that
/// writes its outbox rows deletes its `sync_pending` row (`syncstore::clear_waiting`).
#[derive(Clone, Debug)]
pub(crate) struct Sent {
    pub peer: Dev,
    pub kind: u8,
    pub key: Vec<u8>,
    pub seen: Option<OpId>,
}

/// The events to send (all in the own conversation) and what changed here.
#[derive(Default)]
pub(crate) struct Step {
    /// Sends that become outbox rows (bundles: carried, or held for a mailbox, like any).
    pub evs: Vec<SEv>,
    /// What each of them carries, with the end of its events in `evs`.
    pub refs: Vec<(usize, OwnRef)>,
    /// §4.4: the `SyncList`s on a live link, each send's events with that link. They go as `Flow`
    /// frames on that link only, after the commit, and are dropped if it goes down first: never
    /// an outbox row, so never offered to a carrier nor held for a mailbox. The next round sends
    /// the list again.
    pub link: Vec<(u64, Vec<SEv>)>,
    pub effects: Vec<Effect>,
    /// What own devices' mailbox ops changed here (kinds 15 and 17, `Answer::mailbox`), for the
    /// duty driver: releases and asks to send, the duties and the mailboxes changed.
    pub mailbox: Vec<MailboxNews>,
    /// What an own device's `ContactAdded` took from what this device had of a contact
    /// (`Answer::contact`): the sessions, rows and bundles this run holds of it go too.
    pub contacts: Vec<ContactNews>,
    /// The outbox rows that own devices' `Block`s took (`Answer::waiting`, M5a §5.3).
    pub waiting: hp_identity::own_again::Dropped,
    /// M5a §6.1: an own device's `SYNC` was heard that can matter to the backup's posting (a
    /// change of its contents, or a post).
    pub backup: bool,
    /// The newest `AksUpdate`, to each own device that is behind and due for it (`aks_lag`).
    pub aks: Vec<AksOut>,
    /// An own device confirmed the own set: the rows that waited for it can be built.
    pub caught_up: bool,
}

impl Step {
    fn bundle(&mut self, what: OwnRef, evs: Vec<SEv>) {
        if !evs.is_empty() {
            self.evs.extend(evs);
            self.refs.push((self.evs.len(), what));
        }
    }

    /// `evs`, one send at a time, each with what it carries.
    pub fn sends(&mut self) -> Vec<(OwnRef, Vec<SEv>)> {
        let mut evs = std::mem::take(&mut self.evs).into_iter();
        let mut at = 0;
        let refs = std::mem::take(&mut self.refs);
        refs.into_iter()
            .map(|(end, what)| {
                let n = end - at;
                at = end;
                (what, evs.by_ref().take(n).collect())
            })
            .collect()
    }
}

/// What a send of `op` carries: the op at its key, or a digest or list of the repair, which has
/// none (a new round takes its place).
pub(crate) fn op_ref(op: &SyncOp, own: &[u8; 32]) -> OwnRef {
    match syncstore::key_of(op, own) {
        Some(key) => OwnRef::Op { kind: op.body.kind(), key },
        None => OwnRef::Round,
    }
}

/// A `Block` as another own device makes it, for the tests.
#[cfg(test)]
pub(crate) fn a_block(account_id: [u8; 32], blocked_ms: u64) -> hp_wire::sync::SyncBody {
    hp_wire::sync::SyncBody::Block(hp_wire::sync::BlockOp { account_id, blocked_ms, source: 1, again: false, secret: hp_wire::SecretKey32::from_bytes([0x5e; 32]), told: vec![] })
}

/// `accounts` as blocked, all at once: their `Block`s as they are stored, and their rows in the blocklist.
#[cfg(test)]
pub(crate) fn store_blocks(store: &mut hp_store::Store, accounts: impl IntoIterator<Item = [u8; 32]>, rng: &mut dyn rand_core::CryptoRng) {
    let id = hp_wire::sync::OpId { counter: 1, device_id: [3; 16] };
    let rows: Vec<([u8; 32], Vec<u8>, Vec<u8>)> = accounts
        .into_iter()
        .map(|a| {
            let key = hp_wire::sync::block_key(&a, &id).to_vec();
            let op = SyncOp { id, body: a_block(a, 1) }.encode().unwrap();
            let sealed = store.sealer().seal(rng, "sync_lww", "body_sealed", &[&[hp_wire::sync::sync_kind::BLOCK][..], &key].concat(), &op).unwrap();
            (a, key, sealed)
        })
        .collect();
    let put = store.transaction(|tx, _| {
        for (a, key, sealed) in &rows {
            tx.execute("INSERT INTO sync_lww (kind, key, counter, device_id, blocked_ms, source, body_sealed) VALUES (5, ?1, 1, ?2, 1, 1, ?3)", hp_store::sql::params![key, &id.device_id[..], sealed])?;
            tx.execute("INSERT INTO blocklist (account_id, blocked_ms, source) VALUES (?1, 1, 1)", [&a[..]])?;
        }
        Ok(())
    });
    put.unwrap();
}

/// The same in a backup.
#[cfg(test)]
pub(crate) fn a_kept_block(account_id: [u8; 32], blocked_ms: u64) -> hp_wire::backup::BackupBlock {
    let id = hp_wire::sync::OpId { counter: 1, device_id: [3; 16] };
    hp_wire::backup::BackupBlock { account_id, blocked_ms, source: 1, id, again: false, secret: hp_wire::SecretKey32::from_bytes([0x5e; 32]) }
}

/// One send of the newest `AksUpdate` to an own device that is behind the own set.
pub(crate) struct AksOut {
    pub device: Dev,
    pub evs: Vec<SEv>,
    /// The live link to it: the send goes there as `Flow` frames, under no tag at all.
    pub link: Option<u64>,
    /// What it knows: with no link, the send's rows go under this key's device tag.
    pub tag_key: SecretKey32,
    /// The first send of this set to it: rows of an older one are not needed any more.
    pub first: bool,
}

/// The newest `AksUpdate` to the own devices behind the own set (`aks_lag`), in this run.
#[derive(Default)]
struct AksSends {
    /// The link it went on. A link that goes down may have taken it along.
    link: BTreeMap<Dev, u64>,
    /// Those it went to as bundles: these stay in the outbox, so a lost link needs none again.
    bundled: BTreeSet<Dev>,
    /// Those it went to in this iteration, and whether on a link alone: the commit notes both.
    sent: Vec<(Dev, u64, bool)>,
}

impl AksSends {
    /// The newest `AksUpdate` to each device of `behind` that is due for it (`up`: the live
    /// link to it, if any): this set never went to
    /// it, it showed that it lacks it, a link to it is up that has not carried it, the link that
    /// did went down before any bundle was sent, or `AKS_AGAIN_EVERY_MS` has passed. What went on a
    /// link alone in an earlier run counts as gone with it: that run may have stopped before it saw
    /// that the link was dead.
    #[allow(clippy::too_many_arguments)]
    fn send(&mut self, store: &Store, account: &Account, dev: &mut Device, (behind, asked, up): (&BTreeMap<Dev, Lag>, &BTreeSet<Dev>, &BTreeMap<Dev, u64>), now: u64, rng: &mut dyn CryptoRng, sent: &mut Vec<Sent>, out: &mut Step) {
        self.link.retain(|d, _| behind.contains_key(d));
        self.bundled.retain(|d| behind.contains_key(d));
        for (d, lag) in behind {
            let first = lag.sent_ms.is_none();
            if first {
                self.link.remove(d);
                self.bundled.remove(d);
            }
            let link = up.get(d).copied();
            let due = first
                || asked.contains(d)
                || lag.sent_ms.is_some_and(|t| due::due(t, AKS_AGAIN_EVERY_MS, now))
                || match link {
                    Some(l) => self.link.get(d) != Some(&l),
                    None => lag.on_link || self.link.contains_key(d) && !self.bundled.contains(d),
                };
            if !due || dev.active_session(&account.account_id, d).is_none() {
                continue;
            }
            let Ok(Some((op, names))) = syncstore::aks_op(store, account) else { continue };
            // a set made with a revocation stands there only beside the manifest it names, which
            // the device may not have: that goes first
            let mut evs = Vec::new();
            if names > lag.manifest_version {
                // not the one by which this device leaves, if it does: that one goes last (§3.4)
                let Ok(bytes) = hp_identity::leave::shown_manifest(store, account) else { continue };
                let Ok(m) = dev.send_identity_to(&account.account_id, d, &ContentObject { ctype: ctype::MANIFEST, sent_ms: now, parents: Vec::new(), payload: bytes }, now, rng) else { continue };
                evs = m;
            }
            let Some(update) = Repair::send(dev, d, &op, now, rng) else { continue };
            evs.extend(update);
            match link {
                Some(l) => {
                    self.link.insert(*d, l);
                }
                None => {
                    self.link.remove(d);
                    self.bundled.insert(*d);
                }
            }
            // the op that waited for it, if any, has gone with this
            sent.push(Sent { peer: *d, kind: sync_kind::AKS_UPDATE, key: account.account_id.to_vec(), seen: Some(op.id) });
            self.sent.push((*d, now, link.is_some() && !self.bundled.contains(d)));
            out.aks.push(AksOut { device: *d, evs, link, tag_key: SecretKey32::from_bytes(*lag.tag_key.expose_secret()), first });
        }
    }
}

/// The repair's state for one loaded account.
pub(crate) struct Repair {
    hk: Option<SyncHashKey>,
    mem: RepairMemory,
    /// Own devices with a live link: device → link → when it came up.
    links: BTreeMap<Dev, BTreeMap<u64, u64>>,
    /// Each live link's peer node key, and the own devices' node keys learnt this run.
    link_node: HashMap<u64, [u8; 32]>,
    node_dev: HashMap<[u8; 32], Dev>,
    /// Own device → when the last link to it went down. With none, the start of this run: the
    /// seven days before a list may go through a mailbox start again at each start (§4.4).
    link_gone: BTreeMap<Dev, u64>,
    started_ms: u64,
    /// Own devices a digest is wanted for → since when (its pending ops go first, §4.4).
    wanted: BTreeMap<Dev, u64>,
    /// The daily trigger, offline past `BUNDLE_MAX_LIFETIME` or a restore: at the next step.
    all: bool,
    /// `SYNC` payloads from own devices, this iteration.
    inbox: Vec<(Dev, Vec<u8>)>,
    sent: Vec<Sent>,
    /// Own devices whose waiting ops are in this iteration's outbox rows: not drained again until
    /// the commit that writes them.
    draining: BTreeSet<Dev>,
    /// The lists in [`Step::link`] not released yet: (link, own device, kind). A list whose link
    /// goes down first never leaves, so its stop is lifted ([`RepairMemory::list_not_sent`]).
    held: Vec<(u64, Dev, u8)>,
    aks: AksSends,
    /// Own devices that sent the own set held here and wait for a digest that shows it.
    confirm: BTreeSet<Dev>,
    alive_ms: u64,
    daily_ms: u64,
    shrink_ms: u64,
    /// Tests only: how often the backup's contents were read around a batch of ops.
    #[cfg(test)]
    pub digest_pairs: u32,
}

pub(crate) fn setting_u64(store: &Store, key: &str) -> Option<u64> {
    let v: Vec<u8> = store.conn().query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get(0)).ok()?;
    Some(u64::from_be_bytes(v.as_slice().try_into().ok()?))
}

pub(crate) fn set_setting_u64(store: &mut Store, key: &str, v: u64) {
    let _ = store.transaction(|tx, _| Ok(tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", hp_store::sql::params![key, &v.to_be_bytes()[..]])?));
}

impl Repair {
    /// At a start: the hash key (`None`: the repair is off until it is made), and the triggers a
    /// start can bring: offline past `BUNDLE_MAX_LIFETIME`, or a daily digest that came due.
    pub fn new(store: &Store, now: u64) -> Repair {
        let hk = syncstore::hash_key(store).ok().flatten();
        let alive = setting_u64(store, SETTING_ALIVE);
        let daily = setting_u64(store, SETTING_DAILY).unwrap_or(now.saturating_add(ms(SYNC_DIGEST_EVERY)));
        let offline = alive.is_some_and(|a| now.saturating_sub(a) > ms(BUNDLE_MAX_LIFETIME));
        Repair {
            hk,
            mem: RepairMemory::default(),
            links: BTreeMap::new(),
            link_node: HashMap::new(),
            node_dev: HashMap::new(),
            link_gone: BTreeMap::new(),
            started_ms: now,
            wanted: BTreeMap::new(),
            all: offline,
            inbox: Vec::new(),
            sent: Vec::new(),
            draining: BTreeSet::new(),
            held: Vec::new(),
            aks: AksSends::default(),
            confirm: BTreeSet::new(),
            alive_ms: alive.unwrap_or(0),
            daily_ms: daily,
            shrink_ms: 0,
            #[cfg(test)]
            digest_pairs: 0,
        }
    }

    pub fn has_key(&self) -> bool {
        self.hk.is_some()
    }

    /// The sync hash key, for the ops the mailbox duty driver makes (M5a step 6d).
    pub fn hash_key(&self) -> Option<&SyncHashKey> {
        self.hk.as_ref()
    }

    pub fn set_key(&mut self, hk: SyncHashKey) {
        self.hk = Some(hk);
    }

    /// The hash key, `None` while it is not made (a block's op is made without it).
    pub fn key(&self) -> Option<&SyncHashKey> {
        self.hk.as_ref()
    }

    /// A `SYNC` from own device `device` (the session layer gives one only from an own device
    /// of the current manifest; anything else is not passed here).
    pub fn heard(&mut self, device: Dev, payload: Vec<u8>) {
        self.inbox.push((device, payload));
    }

    /// After a restore (§4.4): the stops clear and a digest goes to every own device.
    pub fn restored(&mut self) {
        self.all = true;
    }

    /// A link came up to node `node`. It counts for the repair once that node is known as an own
    /// device's ([`Self::own_node`]).
    pub fn link_up(&mut self, link: u64, node: [u8; 32], now: u64) {
        self.link_node.insert(link, node);
        if let Some(d) = self.node_dev.get(&node).copied() {
            self.up(d, link, now);
        }
    }

    /// The internet node found own device `device` at node `node` (its link is up): every live
    /// link to that node is a link to that device.
    pub fn own_node(&mut self, device: Dev, node: [u8; 32], now: u64) {
        self.node_dev.insert(node, device);
        let links: Vec<u64> = self.link_node.iter().filter(|(_, n)| **n == node).map(|(l, _)| *l).collect();
        for l in links {
            self.up(device, l, now);
        }
    }

    /// M5a §4.6: live link `link` is proven to be to own device `d`, on a LAN too. It counts as any
    /// link to that device, but its digest waits until `digest_ms`. The own key set goes on it
    /// at once if that device is behind it ([`AksSends`]).
    pub fn own_link(&mut self, d: Dev, link: u64, now: u64, digest_ms: u64) {
        let had = self.wanted.contains_key(&d);
        self.up(d, link, now);
        if !had && let Some(t) = self.wanted.get_mut(&d) {
            *t = digest_ms;
        }
    }

    /// The proof of `link`, which stays up, ended. A link to a node known as that device's by its
    /// presence ([`Self::own_node`]) still counts.
    pub fn own_link_ended(&mut self, link: u64, now: u64) {
        if !self.link_node.get(&link).is_some_and(|n| self.node_dev.contains_key(n)) {
            self.drop_link(link, now);
        }
    }

    /// "A link to that device comes up" (§4.4): the first live link to it is the trigger, a
    /// second one beside it is not. The digest goes once its pending ops have gone.
    fn up(&mut self, d: Dev, link: u64, now: u64) {
        let l = self.links.entry(d).or_default();
        if l.contains_key(&link) {
            return;
        }
        let first = l.is_empty();
        l.insert(link, now);
        if first {
            self.wanted.insert(d, now);
        }
    }

    pub fn link_down(&mut self, link: u64, now: u64) {
        self.link_node.remove(&link);
        self.drop_link(link, now);
    }

    fn drop_link(&mut self, link: u64, now: u64) {
        let mut gone = None;
        for (d, l) in self.links.iter_mut() {
            if l.remove(&link).is_some() && l.is_empty() {
                gone = Some(*d);
            }
        }
        if let Some(d) = gone {
            self.links.remove(&d);
            self.link_gone.insert(d, now);
        }
        // the lists held for this link are dropped with it (the engine drops their frames)
        let mem = &mut self.mem;
        self.held.retain(|(l, d, k)| {
            if *l == link {
                mem.list_not_sent(*d, *k);
            }
            *l != link
        });
    }

    /// The lists of [`Step::link`] so far were released, after a commit.
    pub fn lists_released(&mut self) {
        self.held.clear();
    }

    fn linked(&self, d: &Dev) -> bool {
        self.links.get(d).is_some_and(|l| !l.is_empty())
    }

    /// Whether `link` goes to an own device.
    pub fn is_own_link(&self, link: u64) -> bool {
        self.links.values().any(|l| l.contains_key(&link))
    }

    /// When the live link to `d` came up (the earliest still up).
    fn up_since(&self, d: &Dev) -> Option<u64> {
        self.links.get(d).and_then(|l| l.values().min().copied())
    }

    /// The live link to `d` a list goes on, and what was read with receipts off (§4.1): the newest
    /// (two links to one device are crossing dials, and the older is the one retired). Only a link
    /// whose node is known as that device's by its signed presence ([`Self::own_node`]).
    pub fn list_link(&self, d: &Dev) -> Option<u64> {
        self.links.get(d).and_then(|l| l.iter().max_by_key(|(id, at)| (**at, **id)).map(|(id, _)| *id))
    }

    /// A time that the last link went down (or this run started) more than `PREKEY_FUTURE_SKEW`
    /// ahead of the clock was set under a clock that ran fast: it becomes now.
    fn clamp_link_gone(&mut self, now: u64) {
        for t in self.link_gone.values_mut().chain(std::iter::once(&mut self.started_ms)) {
            if due::ahead(*t, now) {
                *t = now;
            }
        }
    }

    fn route(&self, d: &Dev, now: u64) -> syncstore::Route {
        list_route(self.linked(d), self.link_gone.get(d).copied().unwrap_or(self.started_ms), now)
    }

    /// A digest or list to own device `d` was dropped before it got there: the round starts anew.
    pub fn round_again(&mut self, d: &Dev, now: u64) {
        self.mem.forget(d);
        self.wanted.entry(*d).or_insert(now);
    }

    /// A revoked own device is forgotten.
    pub fn forget(&mut self, d: &Dev) {
        self.mem.forget(d);
        self.links.remove(d);
        self.link_gone.remove(d);
        self.wanted.remove(d);
        self.held.retain(|(_, x, _)| x != d);
        self.confirm.remove(d);
        self.aks.link.remove(d);
        self.aks.bundled.remove(d);
        self.aks.sent.retain(|(x, ..)| x != d);
        self.node_dev.retain(|_, v| v != d);
    }

    /// Tests only: an op made here (§4.2), applied and waiting for every own other device. The
    /// engine makes a command's op in the command's own transaction (`syncstore::block_with_op`).
    #[cfg(test)]
    pub fn made(&mut self, store: &mut Store, account: &Account, body: SyncBody, now: u64, rng: &mut dyn CryptoRng) {
        let own = OwnDevices::load(store, account).unwrap();
        syncstore::make_op(store, self.hk.as_ref().unwrap(), &own, body, now, rng).unwrap();
    }

    /// The waiting ops that left in this iteration: the commit that writes their outbox rows
    /// deletes their rows (`clear`).
    pub fn take_sent(&mut self) -> Vec<Sent> {
        std::mem::take(&mut self.sent)
    }

    /// The devices the newest `AksUpdate` went to in this iteration, when, and whether on a link
    /// alone: the commit of its rows notes it (`aks_lag::mark_sent`).
    pub fn take_aks_sent(&mut self) -> Vec<(Dev, u64, bool)> {
        std::mem::take(&mut self.aks.sent)
    }

    /// In the commit's transaction.
    pub fn clear(tx: &Transaction<'_>, sent: &[Sent]) -> Result<(), hp_store::sql::Error> {
        for s in sent {
            syncstore::clear_waiting(tx, &s.peer, s.kind, &s.key, s.seen)?;
        }
        Ok(())
    }

    /// After the commit: the next drain reads the rows again.
    pub fn committed(&mut self) {
        self.draining.clear();
    }

    /// One `SYNC` to own device `peer`.
    fn send(dev: &mut Device, peer: &Dev, op: &SyncOp, now: u64, rng: &mut dyn CryptoRng) -> Option<Vec<SEv>> {
        let payload = op.encode().ok()?.to_vec();
        dev.send_sync_to(peer, &ContentObject { ctype: ctype::SYNC, sent_ms: now, parents: Vec::new(), payload }, now, rng).ok()
    }

    /// The repair's work for this iteration, after the commit: the triggers that came due, the
    /// `SYNC`s heard, the waiting ops of each own device a session can reach, then the digests
    /// that may go. An own device that is behind the own address key set gets nothing but the
    /// newest `AksUpdate` until it confirms the set (`aks_lag`): its waiting ops and digests stay,
    /// and what does go to it as a row waits in the outbox (`address_of`). With `aks_wait` not
    /// even that: a revocation's manifest is not committed yet, or its op not made (R1).
    pub fn step(&mut self, store: &mut Store, account: &Account, dev: &mut Device, aks_wait: bool, now: u64, rng: &mut dyn CryptoRng) -> Step {
        let mut out = Step::default();
        // a time set under a clock that ran fast (Stand-in's review of 6b, point 2): a "next"
        // time past its period and the skew ahead is due now; a link that went down "ahead"
        // went down now, so the seven days before a list may reach a mailbox start again
        self.clamp_link_gone(now);
        let Some(hk) = self.hk.as_ref() else {
            self.inbox.clear();
            return out;
        };
        let Ok(own) = OwnDevices::load(store, account) else {
            self.inbox.clear();
            return out;
        };
        let others = own.others();
        // the triggers of time: the daily digest, and having been offline past BUNDLE_MAX_LIFETIME
        if due::reached(self.daily_ms, ms(SYNC_DIGEST_EVERY), now) {
            self.all = true;
            self.daily_ms = now.saturating_add(ms(SYNC_DIGEST_EVERY));
            set_setting_u64(store, SETTING_DAILY, self.daily_ms);
        }
        if self.alive_ms != 0 && now.saturating_sub(self.alive_ms) > ms(BUNDLE_MAX_LIFETIME) {
            self.all = true;
        }
        if self.alive_ms == 0 || now >= self.alive_ms.saturating_add(ALIVE_EVERY_MS) || now < self.alive_ms {
            self.alive_ms = now;
            set_setting_u64(store, SETTING_ALIVE, now);
        }
        if std::mem::take(&mut self.all) {
            self.mem.clear_stops();
            for d in &others {
                self.wanted.entry(*d).or_insert(now);
            }
        }
        if due::reached(self.shrink_ms, SHRINK_EVERY_MS, now) {
            self.shrink_ms = now.saturating_add(SHRINK_EVERY_MS);
            let _ = syncstore::shrink(store, hk, now);
        }
        // the own devices behind the own set, and those that asked for it by what they sent
        let mut behind = Self::behind(store, &others);
        let mut asked: BTreeSet<Dev> = BTreeSet::new();
        // what own devices sent. Around the whole batch, the backup's contents are looked at once
        // (M5a §6.1; orch): what the ops changed is another device's to post
        let inbox = std::mem::take(&mut self.inbox);
        // a `SyncOp` starts `ver ‖ kind`
        let kinds = || inbox.iter().filter_map(|(_, p)| p.get(1).copied());
        out.backup = kinds().any(|k| posting::changes_backup(k) || k == sync_kind::BACKUP_POSTED);
        let before = if kinds().any(posting::changes_backup) && matches!(posting::state(store.conn()), Ok(Some(_))) { posting::digests(store, account).ok() } else { None };
        for (peer, payload) in inbox {
            let route = self.route(&peer, now);
            let Ok(a) = syncstore::receive(store, hk, &own, &mut self.mem, peer, &payload, route, now, rng) else { continue };
            if a.confirm || a.caught_up {
                behind = Self::behind(store, &others);
                out.caught_up |= a.caught_up;
            }
            out.effects.extend(a.effects);
            out.mailbox.push(a.mailbox);
            out.contacts.extend(a.contact);
            out.waiting.rows.extend(a.waiting.rows);
            out.waiting.bundles.extend(a.waiting.bundles);
            if a.confirm {
                self.confirm.insert(peer);
            }
            for op in &a.send {
                if op.body.kind() == sync_kind::AKS_UPDATE && behind.contains_key(&peer) {
                    asked.insert(peer);
                    continue;
                }
                // a list on the live-link route goes on that link only, never as a bundle (orch:
                // the seven-day path is the only way a list reaches a mailbox); with no link to
                // name, it is not sent
                let link = match &op.body {
                    SyncBody::SyncList(list) if route == Some(ListRoute::Link) => match self.list_link(&peer) {
                        Some(l) => Some((l, list.kind)),
                        None => {
                            self.mem.list_not_sent(peer, list.kind);
                            continue;
                        }
                    },
                    _ => None,
                };
                match (Self::send(dev, &peer, op, now, rng), link) {
                    (Some(evs), Some((l, kind))) => {
                        self.held.push((l, peer, kind));
                        out.link.push((l, evs));
                    }
                    (Some(evs), None) => out.bundle(op_ref(op, &own.account), evs),
                    // not sent: its stop is lifted, as for one dropped with its link
                    (None, Some((_, kind))) => self.mem.list_not_sent(peer, kind),
                    (None, None) => {}
                }
            }
        }
        if let Some(before) = before {
            #[cfg(test)]
            {
                self.digest_pairs += 1;
            }
            if let Ok(after) = posting::digests(store, account) {
                let _ = posting::explained(store, &before, &after);
            }
        }
        // the own devices that wait to see that this one holds the set they sent: a digest at once,
        // outside the pace, unless the set still waits here for its manifest
        if !self.confirm.is_empty() && !syncstore::aks_waits(store.conn(), &own.account).unwrap_or(true) {
            for d in std::mem::take(&mut self.confirm) {
                if others.contains(&d) {
                    out.bundle(OwnRef::Round, Self::digest(store, hk, &own, dev, &d, now, rng));
                }
            }
        }
        // the newest own set, to each device that is behind it
        if !aks_wait {
            let up: BTreeMap<Dev, u64> = behind.keys().filter_map(|d| Some((*d, self.list_link(d)?))).collect();
            self.aks.send(store, account, dev, (&behind, &asked, &up), now, rng, &mut self.sent, &mut out);
        }
        // the waiting ops, to each own device a session can reach
        for d in &others {
            if behind.contains_key(d) || self.draining.contains(d) || dev.active_session(&own.account, d).is_none() {
                continue;
            }
            let Ok(w) = syncstore::waiting(store, d) else { continue };
            if w.is_empty() {
                continue;
            }
            self.draining.insert(*d);
            for x in w {
                if let Some(op) = &x.op {
                    match Self::send(dev, d, op, now, rng) {
                        Some(evs) => out.bundle(op_ref(op, &own.account), evs),
                        // not sent: its row stays for the next drain
                        None => continue,
                    }
                }
                self.sent.push(Sent { peer: *d, kind: x.kind, key: x.key, seen: x.id });
            }
        }
        // the digests wanted, once the pending ops have gone (or an hour after the link came up)
        let wanted: Vec<(Dev, u64)> = self.wanted.iter().map(|(d, t)| (*d, *t)).collect();
        for (d, since) in wanted {
            if !others.contains(&d) {
                self.wanted.remove(&d);
                continue;
            }
            // the wait after a proof (§4.6), bounded in case the clock is set back meanwhile
            if since > now && since - now <= PROOF_WAIT_MAX_MS {
                continue;
            }
            if behind.contains_key(&d) || dev.active_session(&own.account, &d).is_none() {
                continue;
            }
            let queued = self.sent.iter().filter(|s| s.peer == d).count();
            let left = syncstore::pending_count(store.conn(), &d).unwrap_or(0).saturating_sub(queued);
            if !digest_after_pending(left, self.up_since(&d).unwrap_or(since).max(since), now) {
                continue;
            }
            self.wanted.remove(&d);
            if self.mem.start_digest(d, now) {
                out.bundle(OwnRef::Round, Self::digest(store, hk, &own, dev, &d, now, rng));
            }
        }
        // a digest held back by the pace, or due after a cut, when the hour ends (with a link up)
        let links = &self.links;
        for d in self.mem.take_due(now, |p| links.get(p).is_some_and(|l| !l.is_empty())) {
            if behind.contains_key(&d) {
                self.wanted.entry(d).or_insert(now);
            } else if others.contains(&d) && dev.active_session(&own.account, &d).is_some() && self.mem.start_digest(d, now) {
                out.bundle(OwnRef::Round, Self::digest(store, hk, &own, dev, &d, now, rng));
            }
        }
        out
    }

    /// The own devices behind the own set, of those the manifest lists.
    fn behind(store: &Store, others: &[Dev]) -> BTreeMap<Dev, Lag> {
        aks_lag::lagging(store).unwrap_or_default().into_iter().filter(|l| others.contains(&l.device)).map(|l| (l.device, l)).collect()
    }

    fn digest(store: &Store, hk: &SyncHashKey, own: &OwnDevices, dev: &mut Device, d: &Dev, now: u64, rng: &mut dyn CryptoRng) -> Vec<SEv> {
        match syncstore::digest_op(store, hk, own) {
            Ok(Some(op)) => Self::send(dev, d, &op, now, rng).unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// Tests only: the own devices a digest is wanted for.
    #[cfg(test)]
    pub fn wanted(&self) -> Vec<Dev> {
        self.wanted.keys().copied().collect()
    }
}
