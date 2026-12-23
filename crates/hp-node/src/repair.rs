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

use hp_identity::due;
use hp_identity::syncrepair::{digest_after_pending, list_route, ListRoute, RepairMemory, SyncHashKey};
use hp_identity::mailbox_store::MailboxNews;
use hp_identity::syncstore::{self, Dev, Effect, OwnDevices};
use hp_identity::Account;
use hp_session::{Device, Event as SEv};
use hp_store::sql::Transaction;
use hp_store::Store;
use hp_wire::consts::{BUNDLE_MAX_LIFETIME, SYNC_DIGEST_EVERY};
use hp_wire::session::{ctype, ContentObject};
use hp_wire::sync::{OpId, SyncBody, SyncOp};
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
    /// §4.4: the `SyncList`s on a live link, each send's events with that link. They go as `Flow`
    /// frames on that link only, after the commit, and are dropped if it goes down first: never
    /// an outbox row, so never offered to a carrier nor held for a mailbox. The next round sends
    /// the list again.
    pub link: Vec<(u64, Vec<SEv>)>,
    pub effects: Vec<Effect>,
    /// What own devices' mailbox ops changed here (kinds 15 and 17, `Answer::mailbox`), for the
    /// duty driver: releases and asks to send, the duties and the mailboxes changed.
    pub mailbox: Vec<MailboxNews>,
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
    /// Links just proven to be to an own device (M5a §4.6): the own key set goes on each first.
    key_first: Vec<(Dev, u64)>,
    alive_ms: u64,
    daily_ms: u64,
    shrink_ms: u64,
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
            key_first: Vec::new(),
            alive_ms: alive.unwrap_or(0),
            daily_ms: daily,
            shrink_ms: 0,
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
    /// link to that device, but its digest waits until `digest_ms`; the own key set goes on it at
    /// once ([`Self::step`]).
    pub fn own_link(&mut self, d: Dev, link: u64, now: u64, digest_ms: u64) {
        let had = self.wanted.contains_key(&d);
        self.up(d, link, now);
        if !had && let Some(t) = self.wanted.get_mut(&d) {
            *t = digest_ms;
        }
        self.key_first.push((d, link));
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
        self.key_first.retain(|(_, l)| *l != link);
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

    /// The lists of [`Step::link`] so far: released after a commit (`sent`), or dropped with it
    /// when it failed (their stops are lifted).
    pub fn lists_released(&mut self, sent: bool) {
        for (_, d, k) in std::mem::take(&mut self.held) {
            if !sent {
                self.mem.list_not_sent(d, k);
            }
        }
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

    /// A revoked own device is forgotten.
    pub fn forget(&mut self, d: &Dev) {
        self.mem.forget(d);
        self.links.remove(d);
        self.link_gone.remove(d);
        self.wanted.remove(d);
        self.held.retain(|(_, x, _)| x != d);
        self.key_first.retain(|(x, _)| x != d);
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

    /// In the commit's transaction.
    pub fn clear(tx: &Transaction<'_>, sent: &[Sent]) -> Result<(), hp_store::sql::Error> {
        for s in sent {
            syncstore::clear_waiting(tx, &s.peer, s.kind, &s.key, s.seen)?;
        }
        Ok(())
    }

    /// After the commit (whether or not it went through): the next drain reads the rows again.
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
    /// that may go.
    pub fn step(&mut self, store: &mut Store, account: &Account, dev: &mut Device, now: u64, rng: &mut dyn CryptoRng) -> Step {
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
        // what own devices sent
        for (peer, payload) in std::mem::take(&mut self.inbox) {
            let route = self.route(&peer, now);
            let Ok(a) = syncstore::receive(store, hk, &own, &mut self.mem, peer, &payload, route, now, rng) else { continue };
            out.effects.extend(a.effects);
            out.mailbox.push(a.mailbox);
            for op in &a.send {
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
                    (Some(evs), None) => out.evs.extend(evs),
                    // not sent: its stop is lifted, as for one dropped with its link
                    (None, Some((_, kind))) => self.mem.list_not_sent(peer, kind),
                    (None, None) => {}
                }
            }
        }
        // M5a §4.6: the own key set that stands, first and on the proven link alone: with both
        // ends' sets changed while they were apart, neither has a tag that the other listens on.
        // A session not established would send its setup again, as a bundle: that way is slower
        for (d, link) in std::mem::take(&mut self.key_first) {
            if dev.session_established(&own.account, &d)
                && let Ok(Some(op)) = syncstore::rebuild(store, hp_wire::sync::sync_kind::AKS_UPDATE, &own.account)
                && let Some(evs) = Self::send(dev, &d, &op, now, rng)
            {
                out.link.push((link, evs));
            }
        }
        // the waiting ops, to each own device a session can reach
        for d in &others {
            if self.draining.contains(d) || dev.active_session(&own.account, d).is_none() {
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
                        Some(evs) => out.evs.extend(evs),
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
            if dev.active_session(&own.account, &d).is_none() {
                continue;
            }
            let queued = self.sent.iter().filter(|s| s.peer == d).count();
            let left = syncstore::pending_count(store.conn(), &d).unwrap_or(0).saturating_sub(queued);
            if !digest_after_pending(left, self.up_since(&d).unwrap_or(since).max(since), now) {
                continue;
            }
            self.wanted.remove(&d);
            if self.mem.start_digest(d, now) {
                out.evs.extend(Self::digest(store, hk, &own, dev, &d, now, rng));
            }
        }
        // a digest held back by the pace, or due after a cut, when the hour ends (with a link up)
        let links = &self.links;
        for d in self.mem.take_due(now, |p| links.get(p).is_some_and(|l| !l.is_empty())) {
            if others.contains(&d) && dev.active_session(&own.account, &d).is_some() && self.mem.start_digest(d, now) {
                out.evs.extend(Self::digest(store, hk, &own, dev, &d, now, rng));
            }
        }
        out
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
