//! M5a §6.3 steps 2 to 5 and §3.6: the engine's side of the account beacon.
//! [`crate::beacon::Reader`] reads and fetches, `hp_identity::beacon_store` keeps what has to
//! outlast a stop, the internet node (`hp_net::node`) talks to the DHT and to the anchors; here it
//! is decided whose beacon is read and when, and what came is taken.
//!
//! - **The own beacon** is read, and right after that published one number above what was found:
//!   at the start, every `PRESENCE_REPUBLISH`, in each new epoch, and when an own set, the object or
//!   the anchors change. That read is also the watch of §3.6. A beacon that names a newer own
//!   manifest is never written over: an old phone that comes on again must not hide the restored one.
//! - **Contacts are read on demand**, never by a sweep ([`Live::beacon_wanted`]): cases (a) to (d) of
//!   §6.3. Case (e), a notice or an offer that names the object itself, is [`Live::fetch_from`], for
//!   the push of step 6 (`engine::push`).
//! - **The pull after a restore** ([`Live::pull_contacts`]) reads every contact once, in the backup's
//!   order.
//!
//! **Nothing is written where it is heard.** What the node brings is kept in memory; the tick takes
//! it ([`Engine::beacon_step`]), and no tick runs so far while a commit waits (M3 §5.2). A contact's
//! manifest and records then go the way of received ones (`IdOp::Control`), so that every rule of
//! M1a §5.3 and §5.4 holds for them, and a stop loses none.

use std::collections::VecDeque;

use super::*;
use crate::beacon::{End, Key, Object, Out, Reader, Request};
use hp_identity::beacon::{beacon_epoch, beacon_lookup_key, beacon_signer, object_tag, seal_beacon};
use hp_identity::beacon_store::{self, OwnSet};
use hp_net::node::{NetCmd, NetEvent};
use hp_net::tagdir::{Sealed, Tags};
use hp_wire::beacon::{AccountBeacon, ObjectRef};
use hp_wire::consts::{ANCHORS_MAX, BEACON_ACK_WAIT, BEACON_ALERT_WAIT, PRESENCE_EPOCH, PRESENCE_REPUBLISH, REINTRO_PARALLEL};
use hp_wire::presence::Anchor;
use hp_wire::Manifest;

/// How often it is looked whether something is due.
const LOOK_MS: u64 = 5_000;
/// And so often for the own beacon, whose state takes more reading. New anchors are looked at at once.
const OWN_LOOK_MS: u64 = 30_000;
/// Case (a): a race that has brought no link by then has failed (ALGORITHMS §9: a direct dial, the
/// punch and the relayed circuit are all under way after 10 s).
pub(super) const RACE_MS: u64 = 15_000;
/// The pieces of the object before this one stay at the anchors for so long after the beacon names
/// the new one: somebody may be fetching them, or read the old item yet.
const OLD_OBJECT_MS: u64 = 10 * 60_000;

const fn ms(d: core::time::Duration) -> u64 {
    d.as_millis() as u64
}

type Pieces = Vec<([u8; 8], Vec<u8>)>;

#[derive(Default)]
pub(super) struct State {
    reader: Reader,
    /// Whose beacon is to be read, the most urgent first.
    queue: VecDeque<[u8; 32]>,
    /// The contacts of a restore that a metered network keeps from being pulled now.
    later: VecDeque<[u8; 32]>,
    /// For the internet node, in order.
    asks: Vec<NetCmd>,
    /// Reads that are over and not taken in yet.
    ended: Vec<End>,
    /// Contacts whose reads were taken in: written down once the ops of the object are.
    noted: Vec<Noted>,
    /// When the user last sent something to a contact (case a, b).
    sent: BTreeMap<[u8; 32], u64>,
    looked_ms: u64,
    own_looked_ms: u64,
    /// The contacts that a restore brought, to be pulled.
    restored: Vec<[u8; 32]>,
    /// The pull that a stop cut short was taken up again.
    resumed: bool,
    anchors: Vec<Anchor>,
    own: Own,
}

struct Noted {
    account: [u8; 32],
    object: Option<[u8; 32]>,
    /// Its first manifest here: what was written to it before goes now.
    first: bool,
}

#[derive(Default)]
struct Own {
    /// What the last read was made for ([`Live::own_state`]), and when it ended.
    done: Option<[u8; 32]>,
    done_ms: u64,
    /// What the read under way was made for, its sets in the order of its keys, and their epoch.
    asked: Option<([u8; 32], Vec<OwnSet>, u64)>,
    /// The object the anchors were given, its pieces, and the ones before it with their end (none
    /// while no beacon names the new ones).
    object: Option<[u8; 32]>,
    pieces: Pieces,
    old: Pieces,
    old_until: Option<u64>,
    /// The last own object fetched that is not the one published here.
    fetched: Option<[u8; 32]>,
    /// §3.6: an own manifest from elsewhere, since when.
    unknown: Option<(Manifest, u64)>,
}

impl State {
    /// The internet node is a new one: it knows nothing, and nothing asked before is answered.
    pub(super) fn new_node(&mut self) {
        self.reader.clear();
        self.asks.clear();
        self.anchors.clear();
        self.own.asked = None;
        self.own.done = None;
        self.own.object = None;
        self.own_looked_ms = 0;
    }

    fn took(&mut self, out: Vec<Out>) {
        for o in out {
            match o {
                Out::Read { ask, keys } => self.asks.push(NetCmd::ReadBeacon { ask, keys }),
                Out::Ask { from, tags } => self.asks.push(NetCmd::AskObject { from, tags: Tags(tags) }),
                Out::End(e) => self.ended.push(*e),
            }
        }
    }

    /// Whether `e` is the beacon's; it is kept then.
    pub(super) fn heard(&mut self, e: &NetEvent, now: u64) -> bool {
        let out = match e {
            NetEvent::BeaconItem { ask, at, seq, value } => self.reader.item(*ask, *at, *seq, &value.0, now),
            NetEvent::BeaconEnd { ask } => self.reader.end(*ask, now),
            NetEvent::ObjectPiece { by, tag, piece } => self.reader.piece(&by.0, &tag.0, piece.as_ref().map(|p| &p.0[..]), now),
            NetEvent::Anchors(a) => {
                self.anchors.clone_from(&a.0);
                self.own_looked_ms = 0;
                Vec::new()
            }
            NetEvent::BeaconPut { ok } => {
                trace(format_args!("beacon: published: {ok}"));
                // tried again at the next look, as a new state would be
                if !ok {
                    self.own.done = None;
                }
                Vec::new()
            }
            _ => return false,
        };
        self.took(out);
        true
    }

    pub(super) fn link_down(&mut self, link: u64) {
        self.reader.gone(link);
    }

    /// The user wrote to contact `peer`.
    pub(super) fn wrote(&mut self, peer: &[u8; 32], now: u64) {
        self.sent.insert(*peer, now);
        self.looked_ms = 0;
    }

    /// A chat was opened. After a restore on a metered network that is what pulls its contact.
    pub(super) fn opened(&mut self, account: &[u8; 32]) {
        if self.later.contains(account) {
            self.want(*account, true);
        }
    }

    /// §6.3 steps 4 and 5: a restore brought `contacts`, in the backup's order.
    pub(super) fn restored(&mut self, contacts: impl Iterator<Item = [u8; 32]>) {
        self.restored = contacts.collect();
        self.own_looked_ms = 0;
    }

    /// A read or a fetch for `account` goes on, or what it brought is not applied and written yet.
    pub(super) fn at_work(&self, account: &[u8; 32]) -> bool {
        self.reader.busy(account) || self.ended.iter().any(|e| e.account == *account) || self.noted.iter().any(|n| n.account == *account)
    }

    /// The pull after a restore is not over for one of `accounts`. Those that a metered network keeps
    /// from being pulled don't count.
    pub(super) fn pulling(&self, accounts: &[[u8; 32]]) -> bool {
        let queued: BTreeSet<&[u8; 32]> = self.queue.iter().collect();
        !self.resumed || !self.restored.is_empty() || accounts.iter().any(|a| queued.contains(a) || self.at_work(a))
    }

    /// The internet node has the own object, for whoever asks.
    pub(super) fn object_given(&self) -> bool {
        self.own.object.is_some()
    }

    /// The anchors that hold the own object, once the beacon names it; none before.
    pub(super) fn published(&self) -> &[Anchor] {
        if self.own.done.is_some() && self.own.object.is_some() { &self.anchors } else { &[] }
    }

    fn want(&mut self, account: [u8; 32], first: bool) {
        if self.reader.busy(&account) {
            return;
        }
        if first {
            self.queue.retain(|a| *a != account);
            self.later.retain(|a| *a != account);
            self.queue.push_front(account);
        } else if !self.queue.contains(&account) {
            self.queue.push_back(account);
        }
    }
}

pub(super) fn copy_ref(r: &ObjectRef) -> ObjectRef {
    ObjectRef { object_key: hp_wire::SecretKey32::from_bytes(*r.object_key.expose_secret()), object_hash: r.object_hash, piece_count: r.piece_count }
}

fn key_of(set: &hp_wire::AddressKeySet, epoch: u64) -> Option<Key> {
    let lookup = beacon_lookup_key(&set.beacon_pub, &set.addr_key, epoch).ok()?;
    Some(Key { lookup: *lookup.as_bytes(), addr_key: hp_wire::SecretKey32::from_bytes(*set.addr_key.expose_secret()), epoch })
}

/// `now` in seconds, or one above the highest number seen.
fn next_seq(seen: Option<i64>, now: u64) -> Option<i64> {
    let clock = i64::try_from(now / 1000).ok()?;
    match seen {
        Some(s) => Some(s.checked_add(1)?.max(clock)),
        None => Some(clock),
    }
}

impl Live {
    /// Whether `account` is a contact whose beacon may be read: its key set came from itself or a
    /// backup, and the user did not block it.
    pub(super) fn is_contact(&self, account: &[u8; 32]) -> bool {
        !self.dev.blocked.contains(account)
            && self.store.conn().query_row("SELECT count(*) FROM contact WHERE account_id = ?1 AND provisional = 0", [&account[..]], |r| r.get::<_, i64>(0)).is_ok_and(|n| n > 0)
    }

    pub(super) fn links_to(&self, account: &[u8; 32]) -> Vec<u64> {
        self.bound.iter().filter(|(_, d)| d.0 == *account).map(|(l, _)| *l).collect()
    }

    /// §6.3, case (e): fetches the object that a `ReintroNotice` or `ReintroOffer` of contact
    /// `account` names, from `links` first and then from `anchors`. What comes is taken as from a
    /// beacon.
    pub(super) fn fetch_from(&mut self, account: &[u8; 32], manifest_version: u64, object: &ObjectRef, anchors: &[Anchor], links: Vec<u64>, now: u64) {
        if self.beacon.reader.busy(account) || !self.is_contact(account) {
            return;
        }
        let r = Request { account: *account, keys: Vec::new(), stored: self.object_held(account), skip: Vec::new(), links };
        let out = self.beacon.reader.fetch(r, manifest_version, copy_ref(object), anchors.to_vec(), now);
        self.beacon.took(out);
    }

    /// §6.3 step 5: every contact in `order` that has no manifest here is read.
    fn pull_contacts(&mut self, order: impl Iterator<Item = [u8; 32]>, metered: bool) {
        for a in order {
            let have = account::load_manifest(&self.store, &a).is_ok_and(|m| m.is_some());
            if have || self.beacon.queue.contains(&a) || self.beacon.later.contains(&a) {
                continue;
            }
            if metered && self.beacon.queue.len() >= REINTRO_PARALLEL {
                self.beacon.later.push_back(a);
            } else {
                self.beacon.want(a, false);
            }
        }
    }

    /// The contacts that a stop kept from being pulled: no manifest, and never looked up.
    fn resume_pull(&mut self, metered: bool) {
        let rows: Vec<Vec<u8>> = self
            .store
            .conn()
            .prepare(
                "SELECT account_id FROM contact c WHERE provisional = 0 AND NOT EXISTS (SELECT 1 FROM manifest m WHERE m.account_id = c.account_id) \
                 AND NOT EXISTS (SELECT 1 FROM beacon_read b WHERE b.account_id = c.account_id) ORDER BY rowid",
            )
            .and_then(|mut st| st.query_map([], |r| r.get(0)).map(|it| it.flatten().collect()))
            .unwrap_or_default();
        self.pull_contacts(rows.iter().filter_map(|a| a.as_slice().try_into().ok()), metered);
    }

    /// The manifest version and the last object held of `account`.
    pub(super) fn object_held(&self, account: &[u8; 32]) -> Option<(u64, [u8; 32])> {
        let (m, _) = account::load_manifest(&self.store, account).ok()??;
        let read = beacon_store::read_state(&self.store, account).unwrap_or_default();
        Some((m.version, read.object_hash.unwrap_or_default()))
    }

    /// The read of contact `account`'s beacon: the set that stands, this epoch and the one before
    /// (its device may have been off since). `None` without a set.
    fn contact_request(&self, account: &[u8; 32], now: u64) -> Option<Request> {
        let set = account::current_aks(&self.store, account).ok()??;
        let epoch = beacon_epoch(now / 1000);
        let keys: Vec<Key> = [epoch, epoch.saturating_sub(1)].iter().filter_map(|e| key_of(&set, *e)).collect();
        (!keys.is_empty()).then(|| Request { account: *account, keys, stored: self.object_held(account), skip: Vec::new(), links: self.links_to(account) })
    }

    /// §6.3, cases (a) to (d): the contacts whose beacon is due now.
    ///
    /// A contact is read again only `BEACON_ACK_WAIT` after its last read, whatever the user sends.
    fn beacon_wanted(&mut self, now: u64) -> Vec<[u8; 32]> {
        let me = self.account.account_id;
        // the user's messages that nobody acknowledged: their rows are in the outbox until somebody
        // does. (What this device sends by itself, as a new address key set, goes to everybody.)
        let kinds: Vec<String> = (0..=u8::MAX).filter(|c| hp_session::device::peer_may_send(*c)).map(|c| c.to_string()).collect();
        let waiting: Vec<(Vec<u8>, i64)> = self
            .store
            .conn()
            .prepare(&format!(
                "SELECT o.to_account, max(o.created_ms) FROM outbox o JOIN message m ON m.conv_id = o.conv_id AND m.message_id = o.message_id \
                 WHERE o.to_account <> ?1 AND m.sender_account_id = ?1 AND m.acked = 0 AND m.delivery < 2 AND m.deleted = 0 AND o.created_ms <= ?2 AND m.content_type IN ({}) GROUP BY o.to_account",
                kinds.join(", ")
            ))
            .and_then(|mut st| st.query_map(hp_store::sql::params![&me[..], now.saturating_sub(ms(BEACON_ACK_WAIT)) as i64], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect()))
            .unwrap_or_default();
        let mut due: BTreeMap<[u8; 32], u64> = BTreeMap::new();
        for (a, last) in waiting {
            if let (Ok(a), Ok(last)) = (<[u8; 32]>::try_from(a.as_slice()), u64::try_from(last)) {
                // (c), and once an epoch as long as the message waits
                due.insert(a, last.saturating_add(ms(BEACON_ACK_WAIT)));
            }
        }
        let mut out = Vec::new();
        let read = |store: &Store, a: &[u8; 32]| beacon_store::read_state(store, a).unwrap_or_default().read_ms;
        let old = |r: Option<u64>| r.is_none_or(|r| now.saturating_sub(r) >= ms(PRESENCE_EPOCH) || r > now);
        for (a, at) in due {
            let r = read(&self.store, &a);
            if old(r) || r.is_some_and(|r| r < at) {
                out.push(a);
            }
        }
        // (d): a device that the stored manifest doesn't list
        for (a, arrived) in self.dev.held_senders() {
            let r = read(&self.store, &a);
            if a != me && r.is_none_or(|r| r < arrived) {
                out.push(a);
            }
        }
        let mut wrote = std::mem::take(&mut self.beacon.sent);
        wrote.retain(|a, at| {
            if self.bound.values().any(|d| d.0 == *a) {
                return false;
            }
            let r = read(&self.store, a);
            // (b): it goes by bundles; (a): its race has failed too, and it was not read since
            let failed = now >= at.saturating_add(RACE_MS);
            if old(r) || (failed && r.is_some_and(|r| r < *at)) {
                out.push(*a);
            }
            !failed
        });
        self.beacon.sent = wrote;
        out.retain(|a| {
            let r = read(&self.store, a);
            self.is_contact(a) && r.is_none_or(|r| r > now || now - r >= ms(BEACON_ACK_WAIT))
        });
        out
    }

    /// What this account's beacon says and stands under now: another digest means another read and
    /// publication. With the object, when there is one.
    fn own_state(&mut self, now: u64, rng: &mut dyn CryptoRng) -> Option<([u8; 32], Vec<OwnSet>, u64)> {
        let epoch = beacon_epoch(now / 1000);
        let sets = beacon_store::own_sets(&self.store, &self.account, now / 86_400_000).ok()?;
        let object = match beacon_store::own_object(&mut self.store, &self.account, rng) {
            Ok(o) => o,
            Err(e) => {
                trace(format_args!("beacon: the own object: {e:?}"));
                return None;
            }
        };
        let mut d = epoch.to_be_bytes().to_vec();
        for s in &sets {
            d.extend_from_slice(&s.set.set.beacon_pub);
            d.push(u8::from(s.publish));
        }
        for a in &self.beacon.anchors {
            d.extend_from_slice(&a.node_key);
            d.extend_from_slice(&a.endpoint.addr);
            d.extend_from_slice(&a.endpoint.port.to_be_bytes());
        }
        if let Some(o) = &object {
            d.extend_from_slice(&o.sealed.object.object_hash);
            self.give_object(o);
        }
        Some((hp_crypto::hash(&d), sets, epoch))
    }

    /// The anchors get the object, before any beacon names it.
    fn give_object(&mut self, o: &beacon_store::OwnObject) {
        let own = &mut self.beacon.own;
        let r = &o.sealed.object;
        if own.object == Some(r.object_hash) {
            return;
        }
        let Ok(pieces) = o.sealed.pieces() else { return };
        let pieces: Pieces = (0u8..).zip(&pieces).filter_map(|(i, p)| Some((object_tag(&r.object_key, i), p.encode().ok()?))).collect();
        own.old = std::mem::replace(&mut own.pieces, pieces);
        own.old_until = None;
        own.object = Some(r.object_hash);
        self.send_object();
    }

    fn send_object(&mut self) {
        let own = &self.beacon.own;
        let mut all: Vec<([u8; 8], Sealed)> = own.pieces.iter().map(|(t, b)| (*t, Sealed(b.clone()))).collect();
        all.extend(own.old.iter().filter(|(t, _)| !own.pieces.iter().any(|(u, _)| u == t)).map(|(t, b)| (*t, Sealed(b.clone()))));
        self.beacon.asks.push(NetCmd::SetObject(all));
    }

    /// The own beacon is read when what it says has changed or its time has come.
    fn own_beacon(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        if self.beacon.own.asked.is_some() || self.aks_held || self.revoking.is_some() {
            return;
        }
        let Some((state, sets, epoch)) = self.own_state(now, rng) else { return };
        let own = &self.beacon.own;
        if own.done == Some(state) && now >= own.done_ms && now - own.done_ms < ms(PRESENCE_REPUBLISH) {
            return;
        }
        let me = self.account.account_id;
        let (mut keys, mut with) = (Vec::new(), Vec::new());
        for s in sets {
            if let Some(k) = key_of(&s.set.set, epoch) {
                keys.push(k);
                with.push(s);
            }
        }
        let Ok(Some((m, _))) = account::load_manifest(&self.store, &me) else { return };
        let stored = Some((m.version, self.beacon.own.object.unwrap_or_default()));
        let r = Request { account: me, keys, stored, skip: self.beacon.own.fetched.into_iter().collect(), links: self.links_to(&me) };
        self.beacon.own.asked = Some((state, with, epoch));
        let out = self.beacon.reader.read(r, now);
        self.beacon.took(out);
    }

    /// The read of the own beacon is over: the watch, then the publication.
    fn own_read_ended(&mut self, e: End, now: u64, rng: &mut dyn CryptoRng) {
        let Some((state, sets, epoch)) = self.beacon.own.asked.take() else { return };
        let me = self.account.account_id;
        let Ok(Some((held, bytes))) = account::load_manifest(&self.store, &me) else { return };
        if let Some(o) = e.object {
            self.beacon.own.fetched = Some(o.object.object_hash);
            if o.checked.manifest_bytes == bytes {
                // another own device's object of the same contents: of the two, all take one
                match beacon_store::adopt(&mut self.store, &self.account, &o.object, &o.sealed, &o.checked, rng) {
                    Ok(true) => self.beacon.own.fetched = None,
                    Ok(false) => {}
                    Err(e) => trace(format_args!("beacon: another own device's object: {e:?}")),
                }
            } else if o.checked.manifest.version >= held.version && self.beacon.own.unknown.as_ref().is_none_or(|(m, _)| m.version < o.checked.manifest.version) {
                trace(format_args!("beacon: an own manifest that sync has not brought"));
                self.beacon.own.unknown = Some((o.checked.manifest, now));
            }
        }
        let own = &mut self.beacon.own;
        (own.done, own.done_ms) = (Some(state), now);
        // an own set that is on its way out, or an object without a place, is no beacon
        if self.aks_held || self.beacon.anchors.is_empty() {
            return;
        }
        let object = match beacon_store::own_object(&mut self.store, &self.account, rng) {
            Ok(Some(o)) => o,
            _ => return,
        };
        self.give_object(&object);
        let anchors: Vec<Anchor> = self.beacon.anchors.iter().take(usize::from(ANCHORS_MAX)).copied().collect();
        let mut put = 0;
        for (i, s) in sets.iter().enumerate().filter(|(_, s)| s.publish) {
            if e.claims.get(i).copied().flatten().is_some_and(|v| v > object.manifest_version) {
                trace(format_args!("beacon: a newer one stands, not published"));
                continue;
            }
            let Some(seq) = next_seq(e.seqs.get(i).copied().flatten(), now) else { continue };
            let b = AccountBeacon { manifest_version: object.manifest_version, object: copy_ref(&object.sealed.object), anchors: anchors.clone() };
            let set = &s.set;
            let Ok(value) = seal_beacon(&b, &set.set.addr_key, epoch, rng) else { continue };
            let signer = beacon_signer(&set.beacon_seed, &set.set.addr_key, epoch);
            self.beacon.asks.push(NetCmd::PutBeacon(hp_net::presence::blinded_item(&signer, seq, &value)));
            put += 1;
        }
        trace(format_args!("beacon: {put} published, {} anchors, {} pieces", anchors.len(), self.beacon.own.pieces.len()));
        if put > 0 && !self.beacon.own.old.is_empty() && self.beacon.own.old_until.is_none() {
            self.beacon.own.old_until = Some(now.saturating_add(OLD_OBJECT_MS));
        }
    }

    /// The read of a contact's beacon is over: its object goes the way of received records.
    fn contact_read_ended(&mut self, e: End) {
        if !self.is_contact(&e.account) {
            return;
        }
        let mut noted = Noted { account: e.account, object: None, first: false };
        if let Some(o) = e.object {
            let Object { object, checked, .. } = *o;
            let stored = account::load_manifest(&self.store, &e.account).ok().flatten();
            // an offer names no version, so this can be the object of a device that was left behind
            if stored.as_ref().is_some_and(|(m, _)| m.version > checked.manifest.version) {
                self.beacon.noted.push(noted);
                return;
            }
            trace(format_args!("beacon: a contact's object, {} devices, new manifest: {}", checked.manifest.devices.len(), stored.as_ref().is_none_or(|(_, b)| *b != checked.manifest_bytes)));
            if stored.as_ref().is_none_or(|(_, b)| *b != checked.manifest_bytes) {
                self.identity.push(IdOp::Control(e.account, ctype::MANIFEST, zeroize::Zeroizing::new(checked.manifest_bytes), None));
            }
            for (_, record) in checked.prekeys {
                self.identity.push(IdOp::Control(e.account, ctype::PREKEY, zeroize::Zeroizing::new(record), None));
            }
            self.dirty = true;
            noted.object = Some(object.object_hash);
            noted.first = stored.is_none();
        }
        self.beacon.noted.push(noted);
    }

    /// What the last step took in is in the store: the reads are written down, and what the user
    /// wrote to a contact that had no known device goes.
    ///
    /// What waits for a new device (`forward_out`) goes once there is a session, so one is set up
    /// with it then. With the others one is set up at the user's next message, as always: a pull
    /// after a restore must not send a setup to every contact at once.
    fn note_reads(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        for n in std::mem::take(&mut self.beacon.noted) {
            if let Err(e) = beacon_store::note_read(&mut self.store, &n.account, n.object.as_ref(), now) {
                trace(format_args!("beacon: a read: {e:?}"));
            }
            if n.first {
                let devices: Vec<[u8; 16]> = known_from_manifest(&self.store, &n.account).iter().map(|k| k.device_id).collect();
                let (own, device) = (self.account.account_id, self.account.device.device_id);
                let _ = crate::forward::queue_resends(&mut self.store, &own, &device, &n.account, &conv_of(&n.account), &devices, now);
                self.dirty = true;
            }
            let waits = n.object.is_some() && self.store.conn().query_row("SELECT EXISTS (SELECT 1 FROM forward_out WHERE to_account = ?1)", [&n.account[..]], |r| r.get(0)).unwrap_or(false);
            if waits {
                self.set_up_contacts(&[n.account], now, rng);
            }
        }
    }

    /// §3.6: after `BEACON_ALERT_WAIT` the user hears of an own manifest that sync did not bring.
    fn own_watch(&mut self, now: u64, ev: &mpsc::UnboundedSender<Event>) {
        let Some((seen, since)) = self.beacon.own.unknown.take_if(|(_, since)| now >= since.saturating_add(ms(BEACON_ALERT_WAIT)) || now < *since) else { return };
        if now < since {
            // a clock set back: the wait begins again
            self.beacon.own.unknown = Some((seen, now));
            return;
        }
        let Ok(Some((held, _))) = account::load_manifest(&self.store, &self.account.account_id) else { return };
        let Some(d) = beacon_store::elsewhere(&held, &seen, &self.account.device.device_id) else { return };
        match beacon_store::note_alert(&mut self.store, &seen) {
            Ok(true) => {
                let ids = |v: Vec<[u8; 16]>| v.into_iter().map(api::DeviceId).collect();
                let _ = ev.send(Event::AccountChangedElsewhere { added: ids(d.added), removed: ids(d.removed) });
            }
            Ok(false) => {}
            // told at a later look
            Err(e) => {
                trace(format_args!("beacon: the alert: {e:?}"));
                self.beacon.own.unknown = Some((seen, since));
            }
        }
    }
}

impl Engine {
    /// Once per tick, so never while a commit waits.
    pub(super) fn beacon_step(&mut self, now: u64) {
        for c in self.beacon_work(self.net.is_some(), now) {
            if let Some(n) = &self.net {
                n.send(c);
            }
        }
    }

    /// What the step does; `node`: there is an internet node, for which this gives the commands.
    fn beacon_work(&mut self, node: bool, now: u64) -> Vec<NetCmd> {
        let Some(live) = self.live.as_mut() else { return Vec::new() };
        let rng = &mut *self.plat.rng;
        // the ops of the step before are applied: `identity` is empty after each commit
        if live.identity.is_empty() {
            live.note_reads(now, rng);
        }
        for e in std::mem::take(&mut live.beacon.ended) {
            if e.account == live.account.account_id {
                live.own_read_ended(e, now, rng);
            } else {
                live.contact_read_ended(e);
            }
        }
        live.own_watch(now, &self.ev);
        if !node {
            return Vec::new();
        }
        if now < live.beacon.looked_ms || now - live.beacon.looked_ms >= LOOK_MS {
            live.beacon.looked_ms = now;
            for a in live.beacon_wanted(now) {
                live.beacon.want(a, true);
            }
            let metered = self.plat.power.snapshot().metered;
            if !std::mem::replace(&mut live.beacon.resumed, true) {
                live.resume_pull(metered);
            }
            let restored = std::mem::take(&mut live.beacon.restored);
            live.pull_contacts(restored.into_iter(), metered);
            if !metered {
                for a in std::mem::take(&mut live.beacon.later) {
                    live.beacon.want(a, false);
                }
            }
            if live.beacon.own.old_until.is_some_and(|t| now >= t || t > now.saturating_add(OLD_OBJECT_MS)) {
                live.beacon.own.old.clear();
                live.beacon.own.old_until = None;
                live.send_object();
            }
        }
        if now < live.beacon.own_looked_ms || now - live.beacon.own_looked_ms >= OWN_LOOK_MS {
            live.beacon.own_looked_ms = now;
            live.own_beacon(now, rng);
        }
        while live.beacon.reader.room() > 0
            && let Some(a) = live.beacon.queue.pop_front()
        {
            if live.beacon.reader.busy(&a) || !live.is_contact(&a) {
                continue;
            }
            if let Some(r) = live.contact_request(&a, now) {
                let out = live.beacon.reader.read(r, now);
                live.beacon.took(out);
            }
        }
        let out = live.beacon.reader.tick(now);
        live.beacon.took(out);
        std::mem::take(&mut live.beacon.asks)
    }
}

#[cfg(test)]
pub(super) mod tests;
