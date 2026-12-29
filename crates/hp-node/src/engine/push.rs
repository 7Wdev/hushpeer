//! M5a §6.3 step 6: the push to the contacts after a restore, on both sides.
//!
//! An old device that still runs takes the contacts' links as before, so they would never look at
//! the restored account's beacon. So the restored device R goes to them:
//! - **The live handshake** (`CHANNEL_REINTRO`), with every contact device it has an internet link to.
//!   The contact's device C fetches R's object over that link, takes the manifest, and gives R a
//!   setup. Both can write then, without a stamp.
//! - **A `ReintroNotice`** to each contact that has a device R did not reach: one stamped bundle.
//!
//! The handshake is `hp_identity::reintro`, the object's way `engine::beacon`. Here is who is next, and
//! what waits for what.
//!
//! **What nobody learns** (§6.3). C answers nothing to a hello that fits no contact: a stranger, a
//! contact that is blocked and one that is not proven get the same silence, and so does one that
//! comes too often. R says hello only on a link whose node key is the one that the contact's own
//! device has published: anybody else sees no hello at all. Not on a LAN: there a device is known by its
//! tag alone, and every contact of that device can claim it. A hello there would tell the claimer
//! whom R knows. A contact in the same network gets the notice, which goes over the LAN too.
//!
//! **The link is bound afterwards** (orch, 2026-12-29). No link has to be bound for the handshake, and the
//! handshake can't bind one: the pair's secret is on every device of the account, the lost one too, so it
//! proves the account and not the device. Only a session does. The exchange (`engine::exchange`) makes its one
//! offer when a link comes up, and the session is there a second or two later, so nearly every link of a push
//! stayed unbound: 8 bundles a second, and a stamp for each. So once C's answer was valid and R has the
//! session, R sends its value of the link in that session in a stamped bundle, as at a first contact, and C
//! answers with its own. It hides nothing from C, who has just proven the pair's secret on this very link; for
//! anybody else it is one more bundle.
//!
//! **What a peer can make this device keep:** one handshake for each link, for `SHAKE_MS` after its
//! last step; the parts of one `Answer`, and those only after an `Offer`; one notice for each contact.
//! A link gets `LINK_HELLO_RATE` hellos a second looked at.
//!
//! **A stop** loses nothing. Which contacts are left is in the store (`restored_device`), and a contact
//! goes from there only after the commit of its session or its notice; a stop in between costs
//! another handshake or notice. C's setup leaves after the commit that stores its session, and goes
//! again with later messages if it got lost. A notice waits in `identity_pending` until its object
//! is here.

use hp_identity::beacon::{open_notice, seal_notice, worth_a_fetch};
use hp_identity::beacon_store;
use hp_identity::reintro::{link_binding, HelloRate, Outgoing, PairKey, Reintroducer, Responder};
use hp_identity::restore;
use hp_wire::beacon::{ObjectRef, ReintroNotice, ReintroNoticePlain};
use hp_wire::consts::{ANCHORS_MAX, BEACON_ACK_WAIT, LINK_OFFER_TIMEOUT, REINTRO_PARALLEL, RESTORE_BEACON_HOLD};
use hp_wire::reintro::{msg_type, split, ReintroPart, ReintroReassembly, CHANNEL_REINTRO};
use hp_wire::session::{SetupMessage, ETYPE_REINTRO};
use hp_wire::SecretKey32;

use super::beacon::{copy_ref, RACE_MS};
use super::*;

/// How often R looks who is next, and C at its notices.
const LOOK_MS: u64 = 1_000;
/// A handshake ends so long after its last step.
const SHAKE_MS: u64 = LINK_OFFER_TIMEOUT.as_millis() as u64;
/// R's hellos on one link: a second one, `HELLO_AGAIN_MS` after the first came to nothing. C drops one
/// while its storage is blocked.
const HELLOS: u8 = 2;
const HELLO_AGAIN_MS: u64 = 10_000;
/// Notices that wait for their stamp at a time, and when more are added. The user's own messages are
/// stamped beside them (`build_pending`: each burst has its own task).
const NOTICES_MAX: usize = REINTRO_PARALLEL;
const NOTICES_LOW: usize = NOTICES_MAX / 2;
/// C asks for a notice's object again after this long, twice as long each time, up to
/// `NOTICE_AGAIN_MAX_MS`.
const NOTICE_AGAIN_MS: u64 = BEACON_ACK_WAIT.as_millis() as u64;
const NOTICE_AGAIN_MAX_MS: u64 = 3_600_000;
/// The outbox kind of a notice (0 to 3: `main_v2.sql`; 4: `KIND_AKS_UPDATE`).
pub(super) const KIND_NOTICE: u8 = 5;

/// The secrets shared with the contacts, and the keys made of them, in the same order.
struct Keys {
    accounts: Vec<[u8; 32]>,
    secrets: Vec<SecretKey32>,
    pairs: Vec<PairKey>,
}

#[derive(Default)]
pub(super) struct Push {
    /// The internet links that are up.
    links: BTreeMap<u64, OnLink>,
    /// `None`: to be read again. The contacts have changed, or nothing needed them yet.
    keys: Option<Keys>,
    /// C: the newest notice of each contact whose object is not here yet.
    notices: BTreeMap<[u8; 32], Noticed>,
    /// R: the contacts that are left, the most active first. `None`: to be read from the store.
    left: Option<Vec<[u8; 32]>>,
    /// R: since when a contact's devices can be raced.
    since: BTreeMap<[u8; 32], u64>,
    /// R: the contact devices that said they have this device's manifest.
    answered: BTreeSet<DevKey>,
    /// R: the contacts whose notice or last session is in this step's commit. They go from the store
    /// at the next look, which comes after it.
    ended: Vec<[u8; 32]>,
    looked_ms: u64,
    /// R: the links on which the object was offered in this step ([`Engine::show_offered`]).
    offered: Vec<u64>,
}

struct OnLink {
    lb: [u8; 16],
    /// The next message's number.
    seq: u16,
    rate: HelloRate,
    /// C's side of a handshake.
    asked: Option<Answering>,
    /// R's side of one.
    said: Option<Saying>,
    hellos: u8,
    next_ms: u64,
}

struct Answering {
    account: [u8; 32],
    c: Responder,
    until: u64,
    /// What R offered, and whether it was asked for.
    object: Option<ObjectRef>,
    fetched: bool,
}

struct Saying {
    to: DevKey,
    r: Reintroducer,
    until: u64,
    offered: bool,
    parts: ReintroReassembly,
}

struct Noticed {
    /// Its `identity_pending` row.
    row: Option<i64>,
    plain: ReintroNoticePlain,
    /// When it came.
    at_ms: u64,
    next_ms: u64,
    wait_ms: u64,
}

impl Push {
    /// A contact came or went, was blocked, or was proven.
    pub(super) fn contacts_changed(&mut self) {
        self.keys = None;
    }

    /// A restore put a blob in: its contacts are to be told.
    pub(super) fn restored(&mut self) {
        (self.left, self.looked_ms) = (None, 0);
        self.since.clear();
        self.answered.clear();
    }

    fn keys(&mut self, store: &Store) -> &Keys {
        self.keys.get_or_insert_with(|| {
            let v = beacon_store::reintro_secrets(store).unwrap_or_else(|e| {
                trace(format_args!("push: the contacts' secrets: {e:?}"));
                Vec::new()
            });
            let pairs = v.iter().map(|(_, s)| PairKey::new(s)).collect();
            let (accounts, secrets) = v.into_iter().unzip();
            Keys { accounts, secrets, pairs }
        })
    }

    /// C has a handshake with `account` under way.
    fn answers(&self, account: &[u8; 32]) -> bool {
        self.links.values().any(|l| l.asked.as_ref().is_some_and(|a| a.account == *account))
    }
}

impl Engine {
    /// A link event, before the net channel and the router see it. `true`: a frame of this channel,
    /// which nobody else sees.
    pub(super) fn push_link_event(&mut self, e: &LinkEvent, now: u64) -> bool {
        let Some(live) = self.live.as_mut() else { return false };
        match e {
            LinkEvent::Up { id, link_secret, kind, .. } => {
                if *kind != hp_link::LinkKind::Lan {
                    let l = OnLink { lb: link_binding(link_secret), seq: 0, rate: HelloRate::default(), asked: None, said: None, hellos: 0, next_ms: 0 };
                    live.push.links.insert(*id, l);
                }
                false
            }
            LinkEvent::Down { id, .. } => {
                live.push.links.remove(id);
                false
            }
            LinkEvent::Frame { id, plain } => {
                let Ok(Frame::Control(body)) = Frame::decode(FrameSize::M, &plain[..]) else { return false };
                if body.first() != Some(&CHANNEL_REINTRO) {
                    return false;
                }
                // while nothing can be written nothing is begun: R says hello again. A leaving device
                // begins nothing either (M5a §3.4), and says no word
                if live.blocked.is_none() && live.leave.is_none() {
                    live.reintro_heard(*id, &body, now, &mut *self.plat.rng, &self.ev);
                }
                true
            }
            _ => false,
        }
    }

    /// The internet node gives the object to whoever asks on a link where it was offered, also when it is
    /// a relay and can't tell whose link that is. It hears of it before the offer leaves, and before
    /// whatever comes on that link afterwards.
    pub(super) fn show_offered(&mut self) {
        let (Some(live), Some(n)) = (self.live.as_mut(), &self.net) else { return };
        for l in std::mem::take(&mut live.push.offered) {
            n.send(hp_net::node::NetCmd::ShowObject(l));
        }
    }

    /// Once per tick, so never while a commit waits.
    pub(super) fn push_step(&mut self, now: u64) {
        if let Some(live) = self.live.as_mut() {
            live.push_work(now, &mut *self.plat.rng);
        }
    }
}

impl Live {
    /// A part of a message on link `id`. What is wrong ends the handshake there, without an answer,
    /// and the link stays up. Nothing on a LAN link is looked at.
    fn reintro_heard(&mut self, id: u64, body: &[u8], now: u64, rng: &mut dyn CryptoRng, ev: &mpsc::UnboundedSender<Event>) {
        let Some(l) = self.push.links.get_mut(&id) else { return };
        let Ok(p) = ReintroPart::decode(body) else {
            (l.asked, l.said) = (None, None);
            return;
        };
        match p.msg_type {
            msg_type::HELLO => self.hello_heard(id, &p.data, now, rng),
            msg_type::OFFER => self.offer_heard(id, &p.data, now),
            msg_type::PROOF => self.proof_heard(id, &p.data, now, rng),
            _ => self.answer_part(id, p, now, rng, ev),
        }
    }

    /// `commit`: the message says something that this step's commit writes, and leaves after it.
    fn reintro_send(&mut self, id: u64, (ty, body): Outgoing, commit: bool) {
        let Some(l) = self.push.links.get_mut(&id) else { return };
        let Ok(parts) = split(ty, &body, l.seq) else { return };
        l.seq = l.seq.wrapping_add(1);
        let frames = parts.iter().filter_map(|p| Frame::Control(p.encode().ok()?.to_vec()).encode(FrameSize::M).ok()).map(|f| (id, f));
        if commit {
            self.sync_frames.extend(frames);
            self.dirty = true;
        } else {
            self.frames.extend(frames);
        }
    }

    // --------------------------------------------------------------------------- C, the contact

    fn hello_heard(&mut self, id: u64, body: &[u8], now: u64, rng: &mut dyn CryptoRng) {
        let Some(l) = self.push.links.get_mut(&id) else { return };
        if !l.rate.allow(now) {
            return;
        }
        let lb = l.lb;
        let keys = self.push.keys(&self.store);
        let Some((i, c, proof)) = Responder::on_hello(&keys.pairs, lb, msg_type::HELLO, body, rng) else { return };
        let Some(account) = keys.accounts.get(i).copied() else { return };
        // blocked in this very step
        if !self.is_contact(&account) {
            return;
        }
        if let Some(l) = self.push.links.get_mut(&id) {
            l.asked = Some(Answering { account, c, until: now.saturating_add(SHAKE_MS), object: None, fetched: false });
        }
        trace(format_args!("push: a contact's hello on link {id}"));
        self.reintro_send(id, proof, false);
    }

    fn offer_heard(&mut self, id: u64, body: &[u8], now: u64) {
        let Some(l) = self.push.links.get_mut(&id) else { return };
        let Some(a) = l.asked.as_mut() else { return };
        match a.c.on_offer(msg_type::OFFER, body) {
            Ok(object) => (a.object, a.until) = (Some(object), now.saturating_add(SHAKE_MS)),
            Err(_) => l.asked = None,
        }
    }

    /// The handshakes that have an offer: the object is fetched over the very link, and once it is
    /// here and its manifest taken, R gets its answer.
    fn answer_offers(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let offered: Vec<([u8; 32], u64)> = self.push.links.iter().filter_map(|(id, l)| l.asked.as_ref().filter(|a| a.object.is_some()).map(|a| (a.account, *id))).collect();
        for (account, id) in offered {
            let held = self.object_held(&account);
            let working = self.beacon.at_work(&account);
            let contact = self.is_contact(&account);
            let Some(l) = self.push.links.get_mut(&id) else { continue };
            let Some(a) = l.asked.as_mut() else { continue };
            let Some(object) = a.object.as_ref().map(copy_ref) else { continue };
            // the hash is written once the manifest is
            if contact && held.is_some_and(|(_, h)| h == object.object_hash) {
                if let Some(a) = l.asked.take() {
                    self.answer(id, a, now, rng);
                }
            } else if !contact || (a.fetched && !working) {
                // it did not come, or it is older than what is here
                trace(format_args!("push: an offer on link {id} came to nothing"));
                l.asked = None;
            } else if !working {
                a.fetched = true;
                // the offer names no version: the object says it, and one that is older is not taken
                let version = held.map_or(1, |(v, _)| v.saturating_add(1));
                self.fetch_from(&account, version, &object, &[], vec![id], now);
            }
        }
    }

    /// Step 5: the manifest is here, so R gets a setup for its device, or hears that there is a
    /// session already.
    ///
    /// *Provisional, for orch:* the handshake does not say which device R is. If the account has
    /// several, it is the first one without a session, or else whose session it has not answered. The
    /// others without one get theirs in bundles: a message to a device without a session waits, and
    /// nothing else would make one before the next start.
    fn answer(&mut self, id: u64, mut a: Answering, now: u64, rng: &mut dyn CryptoRng) {
        let devices = known_from_manifest(&self.store, &a.account);
        let new = devices.iter().find(|k| self.dev.active_session(&k.account, &k.device_id).is_none());
        let to = new.or_else(|| devices.iter().find(|k| !self.dev.heard_from(&k.account, &k.device_id)));
        let setup = match to {
            None if devices.is_empty() => return,
            None => None,
            Some(k) if k.spk_id == 0 || record_run_out(&self.store, &a.account, &k.device_id, now) => return,
            Some(k) => match self.dev.setup_for_link(k, now, rng) {
                Ok(s) => s,
                Err(e) => return trace(format_args!("push: no setup: {e:?}")),
            },
        };
        let setup = match setup.map(|b| SetupMessage::decode(&b)).transpose() {
            Ok(s) => s.map(Box::new),
            Err(_) => return,
        };
        trace(format_args!("push: a contact's manifest is here, the answer on link {id} with a setup: {}", setup.is_some()));
        if let Ok(o) = a.c.answer(setup) {
            self.reintro_send(id, o, true);
            self.set_up_contacts(&[a.account], now, rng);
        }
    }

    /// A notice that came in a bundle. Every contact's key is tried, whichever fits.
    pub(super) fn notice_heard(&mut self, sealed: &[u8], now: u64) {
        let Ok(n) = ReintroNotice::decode(sealed) else { return };
        let me = self.account.account_id;
        let keys = self.push.keys(&self.store);
        let mut found = None;
        for (account, secret) in keys.accounts.iter().zip(&keys.secrets) {
            if let Ok(p) = open_notice(&n, secret, account, &me) {
                found = Some((*account, p));
            }
        }
        let Some((account, plain)) = found.filter(|(a, _)| self.is_contact(a)) else { return };
        let held = self.object_held(&account);
        if !worth_a_fetch(plain.manifest_version, &plain.object.object_hash, held.as_ref().map(|(v, h)| (*v, h))) {
            return;
        }
        let Ok(p) = plain.encode() else { return };
        self.identity.push(IdOp::Notice(account, zeroize::Zeroizing::new([&now.to_be_bytes()[..], &p[..]].concat())));
        self.dirty = true;
    }

    /// Notice `payload` of `account` is written (`row`), or was left by a stop. Its object is fetched
    /// by [`Self::take_notices`]; the row stays until then.
    pub(super) fn notice_in(&mut self, account: &[u8; 32], row: Option<i64>, payload: &[u8], now: u64) {
        let parts = payload.split_first_chunk::<8>().and_then(|(at, p)| Some((u64::from_be_bytes(*at), ReintroNoticePlain::decode(p).ok()?)));
        let Some((at_ms, plain)) = parts else { return self.end_row(row) };
        // the op itself ended: a start that finds the row has not failed at it
        if let Some(id) = row {
            let _ = crate::idpending::uncount_try(&mut self.store, id);
        }
        let new = Noticed { row, plain, at_ms: at_ms.min(now), next_ms: 0, wait_ms: NOTICE_AGAIN_MS };
        let old = match self.push.notices.remove(account) {
            Some(old) if old.plain.manifest_version > new.plain.manifest_version => {
                let row = new.row;
                self.push.notices.insert(*account, old);
                row
            }
            old => {
                self.push.notices.insert(*account, new);
                old.and_then(|o| o.row)
            }
        };
        self.push.looked_ms = 0;
        self.end_row(old);
    }

    fn end_row(&mut self, row: Option<i64>) {
        let Some(id) = row else { return };
        // refused by the storage: the next start finds it, and that it is worth nothing
        let _ = self.store.transaction(|tx, _| Ok(crate::idpending::delete(tx, id)?));
        self.store.note_key_deletion();
    }

    /// §6.3, case (e): the objects that notices name. A notice ends when its object is here, or a
    /// newer manifest, or once no anchor holds the object any more.
    fn take_notices(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let accounts: Vec<[u8; 32]> = self.push.notices.keys().copied().collect();
        for a in accounts {
            // over a link that R has come on it is quicker, and costs R's anchors nothing
            if self.beacon.at_work(&a) || self.push.answers(&a) {
                continue;
            }
            let held = self.object_held(&a);
            let contact = self.is_contact(&a);
            let links = self.links_to(&a);
            let Some(n) = self.push.notices.get_mut(&a) else { continue };
            let hash = n.plain.object.object_hash;
            let here = held.is_some_and(|(_, h)| h == hash);
            let old = now.saturating_sub(n.at_ms) >= RESTORE_BEACON_HOLD.as_millis() as u64;
            if here || old || !contact || !worth_a_fetch(n.plain.manifest_version, &hash, held.as_ref().map(|(v, h)| (*v, h))) {
                let row = self.push.notices.remove(&a).and_then(|n| n.row);
                self.end_row(row);
                if here && contact {
                    // this device's work, not R's
                    self.set_up_contacts(&[a], now, rng);
                }
                continue;
            }
            // a clock that was set back does not hold it
            if now < n.next_ms && n.next_ms - now <= n.wait_ms {
                continue;
            }
            n.next_ms = now.saturating_add(n.wait_ms);
            n.wait_ms = (n.wait_ms * 2).min(NOTICE_AGAIN_MAX_MS);
            let (version, object, anchors) = (n.plain.manifest_version, copy_ref(&n.plain.object), n.plain.anchors.clone());
            self.fetch_from(&a, version, &object, &anchors, links, now);
        }
    }

    // ------------------------------------------------------------------- R, the restored device

    fn proof_heard(&mut self, id: u64, body: &[u8], now: u64, rng: &mut dyn CryptoRng) {
        // nothing is done for a proof that nobody asked for
        if !self.push.links.get(&id).is_some_and(|l| l.said.as_ref().is_some_and(|s| !s.offered)) {
            return;
        }
        let own = beacon_store::own_object(&mut self.store, &self.account, rng);
        let Some(l) = self.push.links.get_mut(&id) else { return };
        let Some(s) = l.said.as_mut() else { return };
        let offer = match own {
            Ok(Some(o)) => s.r.on_proof(msg_type::PROOF, body, &o.sealed.object).ok(),
            _ => None,
        };
        match offer {
            Some(o) => {
                (s.offered, s.until) = (true, now.saturating_add(SHAKE_MS));
                self.push.offered.push(id);
                self.reintro_send(id, o, false);
            }
            None => l.said = None,
        }
    }

    /// Step 6: C has the manifest, and gives a setup.
    fn answer_part(&mut self, id: u64, p: ReintroPart, now: u64, rng: &mut dyn CryptoRng, ev: &mpsc::UnboundedSender<Event>) {
        let Some(l) = self.push.links.get_mut(&id) else { return };
        // nothing is kept of an answer to no offer
        let Some(s) = l.said.as_mut().filter(|s| s.offered) else { return };
        let whole = match s.parts.push(p) {
            Ok(None) => return,
            Ok(Some((ty, body))) => s.r.on_answer(ty, &body).ok(),
            Err(_) => None,
        };
        let to = s.to;
        l.said = None;
        let Some(setup) = whole else { return trace(format_args!("push: a wrong answer on link {id}")) };
        self.push.answered.insert(to);
        self.push.looked_ms = 0;
        let Some(setup) = setup else {
            // C has a session with this device already
            if let Some(sid) = self.dev.active_session(&to.0, &to.1) {
                self.bind_pushed(id, &to, sid, now, rng);
            }
            return;
        };
        let Ok(setup) = setup.encode() else { return };
        let had: BTreeSet<[u8; 16]> = self.dev.sessions.iter().map(|s| s.id).collect();
        let tag = self.next_tag;
        self.next_tag += 1;
        let evs = self.dev.open_setup(tag, &setup, now, rng);
        let became = evs.iter().find_map(|e| if let SEv::Recv { tag: t, result } = e { (*t == tag).then_some(*result) } else { None }).unwrap_or("nothing");
        trace(format_args!("push: a contact answered on link {id}, with a setup: {became}"));
        self.dirty = true;
        self.session_events(evs, ev, now);
        // none for a setup that this device could not open, or that is another device's. One that is a copy
        // was opened when it came in bundles, which are quicker at times
        let sid = match became {
            "dup" if self.dev.heard_from(&to.0, &to.1) => self.dev.active_session(&to.0, &to.1),
            _ => self.dev.sessions.iter().find(|s| !had.contains(&s.id) && (s.peer_account, s.peer_device) == to).map(|s| s.id),
        };
        if let Some(sid) = sid {
            self.bind_pushed(id, &to, sid, now, rng);
        }
    }

    /// The push has succeeded on link `id` with device `to`, in session `sid`: this end's value of the link
    /// goes to it there, once in the link's life, unless the link is bound or may not be.
    fn bind_pushed(&mut self, id: u64, to: &DevKey, sid: [u8; 16], now: u64, rng: &mut dyn CryptoRng) {
        if self.may_bind(id, to) {
            self.send_link_binding(&to.0, Some(sid), id, now, rng);
            self.dirty = true;
        }
    }

    /// Whether contact device `k` knows this device.
    fn reached(&self, k: &DevKey) -> bool {
        self.push.answered.contains(k) || self.dev.heard_from(&k.0, &k.1)
    }

    /// Who of those a restore brought is still to be told, and how.
    fn push_out(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        // the commit that they waited for is done
        let ended = std::mem::take(&mut self.push.ended);
        if !ended.is_empty()
            && let Err(e) = restore::end_push(&mut self.store, &ended)
        {
            trace(format_args!("push: not ended: {e:?}"));
            self.push.ended = ended;
        }
        let mut left = match self.push.left.take() {
            Some(v) => v,
            None => restore::restored_accounts(&self.store).unwrap_or_default().into_iter().filter(|a| !self.push.ended.contains(a)).collect(),
        };
        if left.is_empty() {
            self.push.left = Some(left);
            return;
        }
        // contacts' devices by the manifests that are here
        let mut devices: BTreeMap<[u8; 32], Vec<[u8; 16]>> = BTreeMap::new();
        for k in &self.dev.known {
            devices.entry(k.account).or_default().push(k.device_id);
        }
        let with_secret: BTreeSet<[u8; 32]> = self.push.keys(&self.store).accounts.iter().copied().collect();
        // told by now, gone, or without a secret (a contact from before there was one: it finds R by
        // the beacon)
        left.retain(|a| {
            let told = devices.get(a).is_some_and(|d| d.iter().all(|d| self.reached(&(*a, *d))));
            let stays = !told && with_secret.contains(a) && self.contacts.contains_key(a);
            if !stays {
                self.push.ended.push(*a);
            }
            stays
        });
        // the own manifest is not to be told of before its commit, and not without its object
        if !self.aks_held && self.revoking.is_none() && self.beacon.object_given() {
            self.say_hello(&left, &devices, now, rng);
            self.send_notices(&mut left, &devices, now, rng);
        }
        self.push.left = Some(left);
    }

    /// The live handshake, on each internet link to a device of `left` that has not been reached.
    fn say_hello(&mut self, left: &[[u8; 32]], devices: &BTreeMap<[u8; 32], Vec<[u8; 16]>>, now: u64, rng: &mut dyn CryptoRng) {
        let left: BTreeSet<&[u8; 32]> = left.iter().collect();
        let by_node: BTreeMap<[u8; 32], DevKey> = self
            .contact_node
            .iter()
            .filter(|(k, _)| left.contains(&k.0) && devices.get(&k.0).is_some_and(|d| d.contains(&k.1)) && !self.reached(k))
            .map(|(k, n)| (*n, *k))
            .collect();
        let mut busy: BTreeSet<DevKey> = self.push.links.values().filter_map(|l| l.said.as_ref().map(|s| s.to)).collect();
        let mut go = Vec::new();
        for (id, l) in &self.push.links {
            let due = l.said.is_none() && l.hellos < HELLOS && (now >= l.next_ms || l.next_ms - now > SHAKE_MS + HELLO_AGAIN_MS);
            let Some(to) = self.link_node.get(id).and_then(|n| by_node.get(n)).filter(|_| due) else { continue };
            if busy.len() < REINTRO_PARALLEL && busy.insert(*to) {
                go.push((*id, *to));
            }
        }
        for (id, to) in go {
            let keys = self.push.keys(&self.store);
            let secret = keys.accounts.iter().position(|a| *a == to.0).and_then(|i| keys.secrets.get(i)).map(|s| SecretKey32::from_bytes(*s.expose_secret()));
            let (Some(secret), Some(l)) = (secret, self.push.links.get_mut(&id)) else { continue };
            let Ok((r, hello)) = Reintroducer::start(&secret, l.lb, rng) else { continue };
            l.hellos += 1;
            l.next_ms = now.saturating_add(SHAKE_MS + HELLO_AGAIN_MS);
            l.said = Some(Saying { to, r, until: now.saturating_add(SHAKE_MS), offered: false, parts: ReintroReassembly::default() });
            trace(format_args!("push: hello on link {id}"));
            self.reintro_send(id, hello, false);
        }
    }

    /// One notice for each contact whose race has ended with a device not reached. None is stamped
    /// before the pull is over, which brings the user more.
    ///
    /// *Provisional, for orch:* a race ends `RACE_MS` after R could begin it, as in case (a) of §6.3,
    /// and one without a manifest has none. No notice goes before the beacon stands: C needs the
    /// anchors for the object. So a device without anchors sends none.
    fn send_notices(&mut self, left: &mut Vec<[u8; 32]>, devices: &BTreeMap<[u8; 32], Vec<[u8; 16]>>, now: u64, rng: &mut dyn CryptoRng) {
        let anchors: Vec<_> = self.beacon.published().iter().take(usize::from(ANCHORS_MAX)).copied().collect();
        if anchors.is_empty() {
            return;
        }
        for a in left.iter().filter(|a| devices.contains_key(*a)) {
            let t = self.push.since.entry(*a).or_insert(now);
            // a clock that was set back
            *t = (*t).min(now);
        }
        if self.beacon.pulling(left) {
            return;
        }
        let waiting: i64 = self.store.conn().query_row("SELECT count(*) FROM outbox WHERE kind = ?1 AND bundle IS NULL", [KIND_NOTICE], |r| r.get(0)).unwrap_or(i64::MAX);
        let waiting = usize::try_from(waiting).unwrap_or(usize::MAX);
        if waiting > NOTICES_LOW {
            return;
        }
        let talking: BTreeSet<[u8; 32]> = self.push.links.values().filter_map(|l| l.said.as_ref().map(|s| s.to.0)).collect();
        let raced = |a: &[u8; 32]| !devices.contains_key(a) || self.push.since.get(a).is_some_and(|t| now >= t.saturating_add(RACE_MS));
        let due: Vec<[u8; 32]> = left.iter().filter(|a| raced(a) && !talking.contains(*a)).take(NOTICES_MAX - waiting).copied().collect();
        if due.is_empty() {
            return;
        }
        let Ok(Some(own)) = beacon_store::own_object(&mut self.store, &self.account, rng) else { return };
        let me = self.account.account_id;
        let mut sent = BTreeSet::new();
        for a in due {
            let plain = ReintroNoticePlain { manifest_version: own.manifest_version, object: copy_ref(&own.sealed.object), anchors: anchors.clone() };
            let keys = self.push.keys(&self.store);
            let secret = keys.accounts.iter().position(|x| *x == a).and_then(|i| keys.secrets.get(i));
            let sealed = secret.and_then(|s| seal_notice(&plain, s, &me, &a, rng).ok());
            let Some(envelope) = sealed.and_then(|n| hp_session::device::fragment(ETYPE_REINTRO, &n.encode()).ok()?.into_iter().next()) else { continue };
            // to the account's tag and its mailboxes', as a content chunk, and nobody acknowledges it
            let mut row = OutRow::bare(envelope);
            (row.to_account, row.kind) = (Some(a), KIND_NOTICE);
            self.out.push(row);
            sent.insert(a);
        }
        trace(format_args!("push: {} notices", sent.len()));
        left.retain(|a| !sent.contains(a));
        self.push.ended.extend(sent);
        self.dirty = true;
    }

    /// What the tick does, for both sides.
    fn push_work(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let over = |until: u64| now >= until || until - now > SHAKE_MS;
        for l in self.push.links.values_mut() {
            l.asked.take_if(|a| over(a.until));
            l.said.take_if(|s| over(s.until));
        }
        self.answer_offers(now, rng);
        if now >= self.push.looked_ms && now - self.push.looked_ms < LOOK_MS {
            return;
        }
        self.push.looked_ms = now;
        self.take_notices(now, rng);
        self.push_out(now, rng);
    }
}

#[cfg(test)]
mod tests;
