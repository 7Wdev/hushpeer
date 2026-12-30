//! The exchange that proves a link (M4 §15.15; orch, issue #1, 8028724370), on every link, LAN and
//! internet.
//!
//! **What goes.** Each end sends one offer, `EXCHANGE_OFFER` after the link came up, and one answer,
//! `EXCHANGE_ANSWER` after the other's offer came, or `EXCHANGE_ANSWER_LATEST` after the link came up
//! if none did. Both are `Flow` frames. A **real** one is this end's binding value of the link, sealed
//! in the session with the device at the other end. A **made-up** one has the same form and holds
//! random bytes (`cover::made_up_frame`). Only who has the session can tell them apart, so a frame
//! says neither whom this device knows nor that it knows anybody.
//!
//! **Nothing here may show which one it was.** A made-up frame is made for each one, real or not, at
//! the same tick. A real one goes only if the commit of the session's step was done before its time;
//! else the made-up one goes at that time, and the real one is dropped, since a late one would say
//! that it was real. A commit shows too, by the time it takes, so a made-up frame has one as well, and
//! so has each of the other end's two, whether a session opened it or not, and if it wasn't read too.
//!
//! **Which offer is real.** On a LAN an identity changes, so there it goes by the link's interest
//! filter, and that is a claim that every contact of the claimed device can make. So a claim costs
//! this end one message key and nothing more, and each device's next one waits longer
//! ([`Wait`]). On the internet a link proves its node key, so there it goes by the key that the
//! contact's device itself has published. Never by the filter there: an anchor's holds the tags of all
//! that it serves. Whose key it is stands in the link's own event (`LinkEvent::Up`), since a busy
//! engine may read any later one only after the offer was made, and there is no second offer.
//!
//! **A link is bound here once the other end's value has come and this end's has gone,** whatever
//! came first. Since both go before anything else that needs the binding, the other end has bound the
//! link too when such a thing arrives.
//!
//! **An end that takes a binding away can't say so.** So the other one pays postage by itself when what
//! goes on the link without it isn't acknowledged (`Live::silent_links`), and leaves a link on which
//! nothing comes at all (`Exchange::fall_quiet`). It goes on taking what comes there without postage: a
//! peer that was only paused has the link bound and knows nothing of all this. And a device that lost
//! the binding for asking too much gets no other for a while (`Live::flooded_on`).

use hp_wire::consts::{EXCHANGE_ANSWER, EXCHANGE_ANSWER_LATEST, EXCHANGE_COMMIT, EXCHANGE_MAKE, EXCHANGE_OFFER, LINK_QUIET, OFFER_CROSSING, OFFER_WAIT_MAX, OFFER_WAIT_MIN, TOKEN_FLOOD_BAR};

use super::*;

const fn ms(d: std::time::Duration) -> u64 {
    d.as_millis() as u64
}

/// The exchange's state on every link, and the waits.
#[derive(Default)]
pub(super) struct Exchange {
    links: BTreeMap<u64, OnLink>,
    /// By device, and whether on a LAN: whoever claims a device's tag on a LAN must not hold back the
    /// offer to that device's own node. In memory only: a claim can't make this device start again.
    waits: BTreeMap<(DevKey, bool), Wait>,
    /// The devices that asked for too much on a link, and when: none of their links is bound for
    /// `TOKEN_FLOOD_BAR`. In memory only.
    flooders: BTreeMap<DevKey, u64>,
    /// Frames whose time has come, for the next flush: ahead of all that waits for tokens there.
    pub(super) out: Vec<(u64, Vec<u8>)>,
    /// The last tick.
    at_ms: u64,
}

struct OnLink {
    /// The peer's node key (on a LAN: the identity it has now).
    peer: [u8; 32],
    lan: bool,
    /// The devices that the link's own event named (`LinkEvent::Up`): the contacts' that have
    /// published `peer`, as far as the internet node knew them then. None on a LAN.
    whose: Vec<DevKey>,
    up_ms: u64,
    offer: Turn,
    answer: Turn,
    /// How many `Flow` frames have come, two at most: the peer's offer and its answer.
    came: u8,
    offer_came_ms: Option<u64>,
    /// The peer's value of this link, and whose session brought it.
    theirs: Option<(DevKey, bool, [u8; 16])>,
    /// Whom this end's value went to.
    ours: Option<DevKey>,
    /// The contact at the other end lost its binding for this link's life (`Live::unbind`).
    barred: bool,
    /// When the device that this link is bound to last showed that it has the link bound too
    /// (`Exchange::shown`), at first when it was bound here.
    shown_ms: u64,
    /// This end's value went once more, to a device that had lost its binding (`say_again`).
    again: bool,
    /// Since when something that has to be answered waits here without any frame having come.
    asked_ms: Option<u64>,
    /// Nothing came for `LINK_QUIET` after that: until the next frame, no bundle without postage
    /// goes here, and what went looks for another way.
    quiet: bool,
    /// How many of those bundles got their postage since the link is quiet (`quiet_batches`).
    stamped: usize,
    /// When the last frame came, at first when the link came up.
    heard_ms: u64,
    /// The other end seems to have the link bound no more (`Live::give_up_silent`): what goes to its
    /// device needs postage, until the link shows otherwise. What comes from there is taken as ever,
    /// since this end can't know.
    postage: bool,
}

/// One of this end's two frames.
#[derive(Default)]
struct Turn {
    made: Option<Made>,
    gone: bool,
}

struct Made {
    at_ms: u64,
    made_up: Vec<u8>,
    /// The real one, for whom, and whether the commit of its session's step is done.
    real: Option<(Vec<u8>, DevKey, bool)>,
}

/// How long a device gets no other real offer.
struct Wait {
    /// When the last one went that was not on a second link to the same node.
    at_ms: u64,
    peer: [u8; 32],
    /// A second link to that node had one too.
    twice: bool,
    now: u64,
    next: u64,
}

impl Exchange {
    pub(super) fn up(&mut self, link: u64, peer: [u8; 32], lan: bool, whose: Vec<DevKey>, now: u64) {
        self.links.insert(link, OnLink { peer, lan, whose, up_ms: now, offer: Turn::default(), answer: Turn::default(), came: 0, offer_came_ms: None, theirs: None, ours: None, barred: false, shown_ms: now, again: false, asked_ms: None, quiet: false, stamped: 0, heard_ms: now, postage: false });
    }

    pub(super) fn down(&mut self, link: u64) {
        self.links.remove(&link);
        self.out.retain(|(l, _)| *l != link);
    }

    /// A `Flow` frame came on `link`. Whether it is one of the two that are tried on a link that is
    /// not bound: the peer's offer and its answer. No honest device sends another one on such a link,
    /// so a neighbour gets two tries with the sessions' keys out of a link.
    pub(super) fn came(&mut self, link: u64, now: u64) -> bool {
        let Some(l) = self.links.get_mut(&link) else { return false };
        if l.offer_came_ms.is_none() {
            l.offer_came_ms = Some(now);
            // the answer goes by this frame's time now, whatever is in it
            if !l.answer.gone {
                l.answer.made = None;
            }
        }
        l.came = l.came.saturating_add(1);
        l.came <= 2
    }

    /// Something came from device `key`, on whatever way.
    pub(super) fn heard(&mut self, key: &DevKey) {
        for lan in [true, false] {
            if let Some(w) = self.waits.get_mut(&(*key, lan)) {
                (w.now, w.next) = (ms(OFFER_WAIT_MIN), ms(OFFER_WAIT_MIN));
            }
        }
    }

    /// The step of an iteration is written: with it, the steps of the sessions in which its frames
    /// were sealed. One whose commit fails waits whole (M3 §5.2), and no tick makes or sends a frame
    /// until it is written, so the real ones and the made-up ones are late alike.
    pub(super) fn committed(&mut self) {
        for l in self.links.values_mut() {
            for m in [&mut l.offer.made, &mut l.answer.made].into_iter().flatten() {
                m.real.iter_mut().for_each(|r| r.2 = true);
            }
        }
    }

    /// Whether both ends' values have gone between this device and `peer` on `link`: a stamped
    /// `LINK_BINDING` for it would say nothing new.
    pub(super) fn done(&self, link: u64, peer: &[u8; 32]) -> bool {
        self.links.get(&link).is_some_and(|l| l.ours.is_some_and(|k| &k.0 == peer && l.theirs.is_some_and(|t| t.0 == k)))
    }

    /// Whether both ends' values of `link` have gone, and the link has not lost its binding since: the
    /// commit of this step binds it, if it is not bound yet.
    pub(super) fn agreed(&self, link: u64) -> bool {
        self.links.get(&link).is_some_and(|l| !l.barred && l.agreed().is_some_and(|b| !self.flooder(&(b.0, b.1))))
    }

    /// The devices whose value of a link has come, or that have this end's.
    pub(super) fn told(&self) -> impl Iterator<Item = DevKey> + '_ {
        self.links.values().flat_map(|l| [l.ours, l.theirs.map(|t| t.0)]).flatten()
    }

    /// These devices lost their bindings: what went and came with them on links that stay up counts
    /// no more, so that a later first contact sends it again.
    pub(super) fn forget(&mut self, gone: &BTreeSet<DevKey>) {
        for l in self.links.values_mut() {
            l.ours = l.ours.filter(|k| !gone.contains(k));
            l.theirs = l.theirs.filter(|t| !gone.contains(&t.0));
        }
    }

    /// The device that `link` is bound to here asks for this end's value again. It gets it once in the
    /// link's life, or two ends could go on asking each other.
    pub(super) fn say_again(&mut self, link: u64) -> bool {
        let Some(l) = self.links.get_mut(&link).filter(|l| !l.again) else { return false };
        l.again = true;
        l.ours = None;
        true
    }

    pub(super) fn bar(&mut self, link: u64) {
        if let Some(l) = self.links.get_mut(&link) {
            l.barred = true;
        }
    }

    pub(super) fn barred(&self, link: u64) -> bool {
        self.links.get(&link).is_some_and(|l| l.barred)
    }

    /// Whether device `key` is one whose links are not bound now, since it asked for too much.
    pub(super) fn flooder(&self, key: &DevKey) -> bool {
        self.flooders.contains_key(key)
    }

    /// The device that `link` is bound to showed that it has the link bound too: what went to it
    /// there without postage has come, or something of its own came so. Its bundles with postage show
    /// nothing, and neither does the router's own talk: a device that took the binding away sends
    /// both.
    ///
    /// Whether bundles needed postage there until now.
    fn shown(&mut self, link: u64, now: u64) -> bool {
        self.links.get_mut(&link).is_some_and(|l| {
            l.shown_ms = now;
            std::mem::take(&mut l.postage)
        })
    }

    /// Whether what goes on `link` needs postage though the link is bound here.
    pub(super) fn postage(&self, link: u64) -> bool {
        self.links.get(&link).is_some_and(|l| l.postage)
    }

    /// A bundle without postage that is to be acknowledged went on `link`.
    pub(super) fn asked(&mut self, link: u64, now: u64) {
        if let Some(l) = self.links.get_mut(&link) {
            l.asked_ms.get_or_insert(now);
        }
    }

    /// A frame came on `link`, whatever it is. Whether the link was quiet until now.
    pub(super) fn spoke(&mut self, link: u64, now: u64) -> bool {
        self.links.get_mut(&link).is_some_and(|l| {
            (l.asked_ms, l.stamped, l.heard_ms) = (None, 0, now);
            std::mem::take(&mut l.quiet)
        })
    }

    pub(super) fn quiet(&self, link: u64) -> bool {
        self.links.get(&link).is_some_and(|l| l.quiet)
    }

    /// How many bundles of each quiet link get their postage next: one, and twice as many each time while
    /// the link stays quiet. So one that was only slow costs little, and the many pieces of a long
    /// message don't wait for one another on one that is dead.
    pub(super) fn quiet_batches(&self) -> BTreeMap<u64, usize> {
        self.links.iter().filter(|(_, l)| l.quiet).map(|(id, l)| (*id, l.stamped.saturating_add(1))).collect()
    }

    /// `n` more bundles of a quiet link get their postage.
    pub(super) fn quiet_stamped(&mut self, link: u64, n: usize) {
        if let Some(l) = self.links.get_mut(&link) {
            l.stamped = l.stamped.saturating_add(n);
        }
    }

    /// Whether a frame came on `link` after `at_ms`: what went before may well have arrived.
    pub(super) fn heard_since(&self, link: u64, at_ms: u64) -> bool {
        self.links.get(&link).is_some_and(|l| l.heard_ms > at_ms)
    }

    /// The links that count as quiet from now on. Not for a time in which this device itself slept:
    /// what came then is still to be read.
    fn fall_quiet(&mut self, now: u64) -> Vec<u64> {
        if now.saturating_sub(self.at_ms) >= ms(LINK_QUIET) {
            self.links.values_mut().filter_map(|l| l.asked_ms.as_mut()).for_each(|t| *t = now);
        }
        let due = |l: &OnLink| !l.quiet && l.asked_ms.is_some_and(|t| now >= t.saturating_add(ms(LINK_QUIET)));
        self.links.iter_mut().filter(|(_, l)| due(l)).map(|(id, l)| { l.quiet = true; *id }).collect()
    }

    /// Whether nothing on `link` has shown since `at_ms` that the other end has it bound.
    fn silent_since(&self, link: u64, at_ms: u64) -> bool {
        self.links.get(&link).is_some_and(|l| l.shown_ms <= at_ms)
    }

    /// Whether `key` may get a real offer on a new link to `peer` now.
    fn may_offer(&self, key: &DevKey, lan: bool, peer: &[u8; 32], now: u64) -> bool {
        self.waits.get(&(*key, lan)).is_none_or(|w| now >= w.at_ms.saturating_add(w.now) || w.crossing(peer, now))
    }

    fn offered(&mut self, key: DevKey, lan: bool, peer: [u8; 32], now: u64) {
        let (first, max) = (ms(OFFER_WAIT_MIN), ms(OFFER_WAIT_MAX));
        let w = self.waits.entry((key, lan)).or_insert(Wait { at_ms: now, peer, twice: true, now: 0, next: first });
        if w.crossing(&peer, now) {
            w.twice = true;
            return;
        }
        *w = Wait { at_ms: now, peer, twice: false, now: w.next, next: (w.next * 2).min(max) };
    }

    /// A clock that was set back: every time goes back with it, so that no frame waits for the time
    /// up to where the clock was. Returns by how much.
    fn follow(&mut self, now: u64) -> u64 {
        let back = self.at_ms.saturating_sub(now);
        self.at_ms = now;
        self.flooders.retain(|_, at| {
            *at = at.saturating_sub(back);
            now < at.saturating_add(ms(TOKEN_FLOOD_BAR))
        });
        if back == 0 {
            return 0;
        }
        for l in self.links.values_mut() {
            l.up_ms = l.up_ms.saturating_sub(back);
            l.shown_ms = l.shown_ms.saturating_sub(back);
            l.heard_ms = l.heard_ms.saturating_sub(back);
            l.asked_ms = l.asked_ms.map(|t| t.saturating_sub(back));
            for t in [l.offer_came_ms.as_mut(), l.offer.made.as_mut().map(|m| &mut m.at_ms), l.answer.made.as_mut().map(|m| &mut m.at_ms)].into_iter().flatten() {
                *t = t.saturating_sub(back);
            }
        }
        for w in self.waits.values_mut() {
            w.at_ms = w.at_ms.saturating_sub(back);
        }
        back
    }
}

impl Wait {
    /// `ms(OFFER_CROSSING)` after the last one, a second link to the same node: one of the two is
    /// closed soon, and the binding must not go with it.
    fn crossing(&self, peer: &[u8; 32], now: u64) -> bool {
        !self.twice && self.peer == *peer && now < self.at_ms.saturating_add(ms(OFFER_CROSSING))
    }
}

impl OnLink {
    fn answer_due(&self) -> u64 {
        match self.offer_came_ms {
            Some(t) => t.saturating_add(ms(EXCHANGE_ANSWER)),
            None => self.up_ms.saturating_add(ms(EXCHANGE_ANSWER_LATEST)),
        }
    }

    /// The device to bind this link to: its value has come, and this end's has gone to it.
    fn agreed(&self) -> Option<BindingIn> {
        let ((acc, dev), accepted, value) = self.theirs?;
        (self.ours == Some((acc, dev))).then_some((acc, dev, accepted, value, None))
    }
}

impl Turn {
    /// The frame that goes now, if its time has come, and whom it is for if it is the real one.
    fn take(&mut self, due: u64, now: u64) -> Option<(Vec<u8>, Option<DevKey>)> {
        if now < due || self.made.as_ref().is_none_or(|m| now < m.at_ms.saturating_add(ms(EXCHANGE_COMMIT))) {
            return None;
        }
        self.gone = true;
        let m = self.made.take()?;
        Some(match m.real {
            Some((frame, key, true)) => (frame, Some(key)),
            _ => (m.made_up, None),
        })
    }

    fn to_make(&self, due: u64, now: u64) -> bool {
        !self.gone && self.made.is_none() && now >= due.saturating_sub(ms(EXCHANGE_MAKE))
    }
}

impl Live {
    /// The frames whose time has come, and those to be made now for later.
    pub(super) fn exchange_tick(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let back = self.exchange.follow(now);
        if back != 0 {
            // so do the waits for an ack and for a lost link's replacement
            let times = self.direct_rows.values_mut().map(|(_, at)| at).chain(self.lost_bound.values_mut().map(|(_, at)| at));
            times.for_each(|at| *at = at.saturating_sub(back).min(now));
        }
        let links: Vec<u64> = self.exchange.links.keys().copied().collect();
        for id in links {
            let Some(l) = self.exchange.links.get_mut(&id) else { continue };
            let offer_due = l.up_ms.saturating_add(ms(EXCHANGE_OFFER));
            let mut went = Vec::new();
            went.extend(l.offer.take(offer_due, now));
            // never ahead of the offer: the peer takes the first frame for that
            if l.offer.gone {
                let due = l.answer_due();
                went.extend(l.answer.take(due, now));
            }
            for (frame, to) in went {
                self.exchange.out.push((id, frame));
                if let Some(key) = to {
                    l.ours = Some(key);
                    if let Some(b) = l.agreed() {
                        self.bindings_in.push(b);
                        self.dirty = true;
                    }
                }
            }
            let (offer, answer) = (l.offer.to_make(offer_due, now), l.answer.to_make(l.answer_due(), now));
            if offer {
                let made = self.make(id, Self::offer_to, now, rng);
                if let Some(l) = self.exchange.links.get_mut(&id) {
                    if let Some((_, key, _)) = &made.real {
                        let (key, lan, peer) = (*key, l.lan, l.peer);
                        l.offer.made = Some(made);
                        self.exchange.offered(key, lan, peer, now);
                    } else {
                        l.offer.made = Some(made);
                    }
                }
            }
            if answer {
                let made = self.make(id, |live, id, _, _| live.answer_to(id), now, rng);
                if let Some(l) = self.exchange.links.get_mut(&id) {
                    l.answer.made = Some(made);
                }
            }
        }
    }

    /// One frame for link `id`: a made-up one always, and this end's value of the link for the device
    /// that `to` names, if it names one.
    fn make(&mut self, id: u64, to: impl Fn(&Self, u64, u64, &mut dyn CryptoRng) -> Option<DevKey>, now: u64, rng: &mut dyn CryptoRng) -> Made {
        let made_up = crate::cover::made_up_frame(rng);
        let me = (self.account.account_id, self.account.device.device_id);
        let real = to(self, id, now, rng).and_then(|key| {
            let payload = self.link_bind.get(&id)?.payload(&me);
            let evs = self.dev.send_binding_to(&key.0, &key.1, payload, now, rng).ok()?;
            Some((flow_frames(evs).0.pop()?, key, false))
        });
        // a made-up one takes a commit too: how long the engine is busy with one shows on other links
        self.dirty = true;
        Made { at_ms: now, made_up, real }
    }

    /// Whether device `key` may get this end's value of link `id`.
    fn may_be_told(&self, id: u64, key: &DevKey) -> bool {
        !self.bound.contains_key(&id) && !self.exchange.barred(id) && !self.exchange.flooder(key) && self.may_be_bound(key) && self.dev.sends_on_link(&key.0, &key.1)
    }

    /// Whom the offer on link `id` is for: on a LAN a contact's device whose tag the link's filter has,
    /// on an internet link the one that published the link's node key. If several are, one is drawn.
    fn offer_to(&self, id: u64, now: u64, rng: &mut dyn CryptoRng) -> Option<DevKey> {
        let l = self.exchange.links.get(&id)?;
        let to: Vec<DevKey> = if l.lan {
            let by_tag: BTreeMap<[u8; 8], DevKey> = self.dev.known.iter().filter_map(|k| {
                let tag_key = self.contacts.get(&k.account)?.tag_key.as_ref()?;
                Some((outbound::device_tag(tag_key, &k.device_id, now), (k.account, k.device_id)))
            }).collect();
            let tags: Vec<[u8; 8]> = by_tag.keys().copied().collect();
            self.router.tags_on_link(id, &tags).iter().filter_map(|t| by_tag.get(t).copied()).collect()
        } else {
            // those that the link's event named, and those that were found since
            let found = self.contact_node.iter().filter(|(_, n)| **n == l.peer).map(|(k, _)| *k);
            l.whose.iter().copied().filter(|k| k.0 != self.account.account_id).chain(found).collect::<BTreeSet<DevKey>>().into_iter().collect()
        };
        let to: Vec<DevKey> = to.into_iter().filter(|k| self.exchange.may_offer(k, l.lan, &l.peer, now) && self.may_be_told(id, k)).collect();
        // drawn also from none or one, so that nothing after it depends on it
        let n = rng.next_u64();
        to.get(usize::try_from(n % to.len().max(1) as u64).ok()?).copied()
    }

    /// Whom the answer on link `id` is for: the device whose value of this link has come, unless this
    /// end's offer was for it.
    fn answer_to(&self, id: u64) -> Option<DevKey> {
        let l = self.exchange.links.get(&id)?;
        let key = l.theirs?.0;
        let offered = l.offer.made.as_ref().and_then(|m| m.real.as_ref()).map(|r| r.1).or(l.ours);
        (offered != Some(key) && self.may_be_told(id, &key)).then_some(key)
    }

    /// Device `key`'s value of link `id`, in a frame that came on that very link. One of another link,
    /// passed on by whoever is at the other end here, fits nothing and gets the answer that everybody
    /// gets.
    pub(super) fn exchange_value(&mut self, id: u64, key: DevKey, accepted: bool, value: [u8; 16]) {
        // an unproven contact made it with the ids it has itself (M1a §6.9)
        let named = (self.dev.unproven().get(&key.0).copied().unwrap_or(key.0), key.1);
        if key.0 == self.account.account_id || !self.may_be_bound(&key) || !self.link_bind.get(&id).is_some_and(|v| v.fits(accepted, &value, &named)) {
            return;
        }
        let Some(l) = self.exchange.links.get_mut(&id).filter(|l| l.theirs.is_none()) else { return };
        l.theirs = Some((key, accepted, value));
        let (lan, agreed) = (l.lan, l.agreed());
        // it is there: its offers have an answer
        self.exchange.waits.remove(&(key, lan));
        self.bindings_in.extend(agreed);
        self.dirty = true;
    }

    /// The router says that the contact on link `id` keeps asking for more than the token bucket gives
    /// (`RouteEvent::Flooded`): its links are a stranger's again, each for as long as it is up, and no
    /// new one of that device is bound for `TOKEN_FLOOD_BAR`. An own device's proof is its own
    /// (M5a §4.6).
    pub(super) fn flooded_on(&mut self, id: u64, now: u64, rng: &mut dyn CryptoRng) {
        let Some(key) = self.bound.get(&id).copied().filter(|k| k.0 != self.account.account_id) else { return };
        self.exchange.flooders.insert(key, now);
        let links: Vec<u64> = self.bound.iter().filter(|(_, k)| **k == key).map(|(l, _)| *l).collect();
        for l in links {
            self.unbind(l, now, rng);
        }
        trace(format_args!("a contact asks for too much on its link: no link of its device is bound for a while"));
    }

    /// The bound links whose other end seems to have the binding no more (orch, issue #1, 8105419355):
    /// a message to that one device went there without postage, had no ack for `STAMP_LATER_MS`, and
    /// nothing on the link has shown otherwise since. The other end can't say that it took the binding
    /// away, and with it every later message would wait as long.
    fn silent_links(&self, now: u64) -> BTreeSet<u64> {
        // not what goes to several devices, or is never acked: a content chunk
        let waits_for_ack = |row: &i64| {
            let r: Option<Vec<u8>> = self.store.conn().query_row("SELECT bundle_id FROM outbox WHERE out_id = ?1 AND to_device IS NOT NULL AND ack_secret_sealed IS NOT NULL AND bundle_id IS NOT NULL", [row], |r| r.get(0)).ok();
            r.and_then(|id| <[u8; 16]>::try_from(id).ok()).is_some_and(|id| self.router.is_direct(&id))
        };
        let mut silent = BTreeSet::new();
        for (row, (links, at)) in &self.direct_rows {
            // one that was moved here from a lost link went before this one was bound (`silent_since`)
            if let [l] = links[..]
                && now >= at.saturating_add(STAMP_LATER_MS)
                && !silent.contains(&l)
                && self.bound.get(&l).is_some_and(|k| k.0 != self.account.account_id)
                && !self.exchange.postage(l)
                && self.exchange.silent_since(l, *at)
                && waits_for_ack(row)
            {
                silent.insert(l);
            }
        }
        silent
    }

    /// The bound links on which a bundle may go without postage now: not the quiet ones, nor those whose
    /// other end seems to have the binding no more.
    pub(super) fn talking(&self) -> BTreeMap<u64, DevKey> {
        self.bound.iter().filter(|(l, _)| !self.exchange.quiet(**l) && !self.exchange.postage(**l)).map(|(l, k)| (*l, *k)).collect()
    }

    /// Links that nothing comes on any more, or whose other end doesn't take what has no postage: what
    /// waits there goes on another bound link of that device, if there is one. If not, it gets its
    /// postage (`Engine::stamp_later`).
    pub(super) fn leave_silent(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let quiet = self.exchange.fall_quiet(now);
        for l in &quiet {
            trace(format_args!("link {l} is quiet: nothing came for {} ms after a bundle without postage", ms(LINK_QUIET)));
        }
        let silent = self.silent_links(now);
        for l in &silent {
            if let Some(l) = self.exchange.links.get_mut(l) {
                l.postage = true;
            }
            trace(format_args!("link {l}: what goes there without postage isn't acknowledged, so it gets postage from now on"));
        }
        if quiet.is_empty() && silent.is_empty() {
            return;
        }
        self.share_bound();
        let talking = self.talking();
        for from in silent.into_iter().chain(quiet) {
            let Some(key) = self.bound.get(&from).copied() else { continue };
            let Some(to) = talking.iter().find(|(_, k)| **k == key).map(|(l, _)| *l) else { continue };
            for (ls, _) in self.direct_rows.values_mut() {
                ls.iter_mut().filter(|l| **l == from).for_each(|l| *l = to);
            }
            self.exchange.asked(to, now);
            let outs = self.router.step(RIn::Repoint { from, to }, now, rng);
            self.handle_router(outs, now, rng);
        }
    }

    /// Whether outbox row `row` is a piece of a message of the user's, or of a setup, without which the
    /// other device can't open one: not of a manifest, a prekey record or a control object.
    pub(super) fn users_own(&self, row: i64) -> bool {
        let sql = "SELECT o.kind = ?2 OR EXISTS (SELECT 1 FROM message m WHERE m.conv_id = o.conv_id AND m.message_id = o.message_id AND m.content_type < ?3) FROM outbox o WHERE o.out_id = ?1";
        self.store.conn().prepare_cached(sql).and_then(|mut st| st.query_row(params![row, KIND_SETUP, ctype::MANIFEST], |r| r.get(0))).unwrap_or(false)
    }

    /// `link` showed that its other end has it bound (`Exchange::shown`).
    pub(super) fn link_shown(&mut self, link: u64, now: u64) {
        if self.exchange.shown(link, now) {
            self.share_bound();
        }
    }

    /// Own bundle `id` is acknowledged, or gone in another way. If it still had no postage, its device
    /// took it so, on the link it went on.
    pub(super) fn direct_acked(&mut self, id: &[u8; 16], now: u64) {
        if !self.router.is_direct(id) {
            return;
        }
        let row: Option<i64> = self.store.conn().query_row("SELECT out_id FROM outbox WHERE bundle_id = ?1", [&id[..]], |r| r.get(0)).ok();
        if let Some([l]) = row.and_then(|r| self.direct_rows.get(&r)).map(|(l, _)| &l[..]) {
            let l = *l;
            self.link_shown(l, now);
        }
    }

    /// Link `id` is a stranger's again, for as long as it is up.
    fn unbind(&mut self, id: u64, now: u64, rng: &mut dyn CryptoRng) {
        let Some(key) = self.bound.remove(&id) else { return };
        self.exchange.bar(id);
        self.sync_frames.retain(|(l, _)| *l != id);
        self.backups.link_down(id);
        self.share_bound();
        self.router_bound(now, rng);
        self.lost_bound.insert(id, (key, now));
        self.rebind(&key, now, rng);
        self.dirty = true;
    }
}

#[cfg(test)]
mod tests;
