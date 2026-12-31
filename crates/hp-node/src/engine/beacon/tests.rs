//! Devices as engines with real stores; the test plays the DHT and the anchors.

use super::*;
use crate::engine::backup_tests::{posting, queue, start, At, Node, Pair};
use hp_crypto::test_rng::TestRng;
use hp_identity::backup::RecoveryKeys;
use hp_net::node::{Anchors, By, Holder};
use hp_net::tagdir::Tag;
use hp_platform::{InMemoryVault, NoAuth};
use hp_wire::Endpoint;
use std::sync::atomic::Ordering;

const MIN: u64 = 60_000;
const HOUR: u64 = 60 * MIN;

/// The DHT's items, and what the anchor of each device holds for it.
#[derive(Default)]
pub(in crate::engine) struct Net {
    items: BTreeMap<[u8; 32], (i64, Vec<u8>)>,
    parked: BTreeMap<u8, Pieces>,
    /// The anchors that don't answer.
    pub(in crate::engine) down: Vec<u8>,
    /// The internet links that the test plays, with their two ends: what is asked on one, the other
    /// end's node answers.
    pub(in crate::engine) links: BTreeMap<u64, (u8, u8)>,
    /// How many keys each device has read, items put, and pieces asked.
    pub(in crate::engine) reads: BTreeMap<u8, usize>,
    puts: BTreeMap<u8, usize>,
    pub(in crate::engine) asked: BTreeMap<u8, usize>,
    /// The first key of each read, in order.
    looked: Vec<[u8; 32]>,
    /// Lookups under these keys find nothing, though the item is there.
    lost: BTreeSet<[u8; 32]>,
}

pub(in crate::engine) fn anchor(who: u8) -> Anchor {
    Anchor { endpoint: Endpoint::ipv4([192, 0, 2, who], 7), node_key: [who; 32] }
}

impl Net {
    fn answer(&mut self, who: u8, c: NetCmd) -> Vec<NetEvent> {
        match c {
            NetCmd::ReadBeacon { ask, keys } => {
                *self.reads.entry(who).or_default() += keys.len();
                self.looked.extend(keys.first());
                let found = keys.iter().enumerate().filter(|(_, k)| !self.lost.contains(*k)).filter_map(|(at, k)| self.items.get(k).map(|(seq, v)| NetEvent::BeaconItem { ask, at, seq: *seq, value: Sealed(v.clone()) }));
                found.chain([NetEvent::BeaconEnd { ask }]).collect()
            }
            NetCmd::PutBeacon(i) => {
                *self.puts.entry(who).or_default() += 1;
                // as a DHT node does: a signed item only over one with a lower number
                let key = hp_crypto::Ed25519PublicKey::from_bytes(*i.key());
                assert!(key.verify_strict(&hp_net::presence::signable(i.seq(), i.value()), &hp_crypto::Ed25519Signature::from_bytes(*i.signature())).is_ok());
                let ok = self.items.get(i.key()).is_none_or(|(seq, _)| i.seq() > *seq);
                assert!(ok, "the number is above the one that stands");
                self.items.insert(*i.key(), (i.seq(), i.value().to_vec()));
                vec![NetEvent::BeaconPut { ok }]
            }
            NetCmd::SetObject(v) => {
                self.parked.insert(who, v.into_iter().map(|(t, b)| (t, b.0)).collect());
                vec![]
            }
            NetCmd::AskObject { from: Holder::Anchor(a), tags } => {
                *self.asked.entry(who).or_default() += tags.0.len();
                let of = a.node_key[0];
                if self.down.contains(&of) {
                    return vec![];
                }
                let held = self.parked.get(&of);
                tags.0.iter().map(|t| NetEvent::ObjectPiece { by: By(a.node_key), tag: Tag(*t), piece: held.and_then(|h| h.iter().find(|(u, _)| u == t)).map(|(_, b)| Sealed(b.clone())) }).collect()
            }
            NetCmd::AskObject { from: Holder::Link(l), tags } if self.links.contains_key(&l) => {
                *self.asked.entry(who).or_default() += tags.0.len();
                let of = self.links.get(&l).map(|(a, b)| if *a == who { *b } else { *a });
                let held = of.and_then(|o| self.parked.get(&o));
                tags.0.iter().map(|t| NetEvent::ObjectPiece { by: By([of.unwrap_or(0); 32]), tag: Tag(*t), piece: held.and_then(|h| h.iter().find(|(u, _)| u == t)).map(|(_, b)| Sealed(b.clone())) }).collect()
            }
            // links are in the local network here: the node has no channel there
            NetCmd::AskObject { tags, .. } => tags.0.into_iter().map(|t| NetEvent::ObjectPiece { by: By([0; 32]), tag: Tag(t), piece: None }).collect(),
            _ => vec![],
        }
    }

    /// Device `who` at `now`: all that its beacon work asks for is answered at once, then a tick and
    /// its commit.
    pub(in crate::engine) fn step(&mut self, who: u8, n: &mut Node, now: u64) {
        for _ in 0..50 {
            let asks = n.e.beacon_work(true, now);
            let answers: Vec<NetEvent> = asks.into_iter().flat_map(|c| self.answer(who, c)).collect();
            let more = !answers.is_empty();
            for e in answers {
                n.e.input(EngineInput::Net(e));
            }
            n.e.tick(now);
            n.e.commit_and_release();
            if !more && n.live().beacon.ended.is_empty() && n.live().beacon.noted.is_empty() {
                // what waited for a session that this step set up
                n.e.tick(now);
                n.e.commit_and_release();
                return;
            }
        }
        panic!("never ends");
    }

    /// Device `who` has an anchor now.
    pub(in crate::engine) fn join(&mut self, who: u8, n: &mut Node, now: u64) {
        n.e.input(EngineInput::Net(NetEvent::Anchors(Anchors(vec![anchor(who)]))));
        self.step(who, n, now);
    }

    pub(in crate::engine) fn at(&mut self, clock: &At, now: u64) -> u64 {
        clock.0.store(now, Ordering::Relaxed);
        now
    }

    fn take(m: &mut BTreeMap<u8, usize>, who: u8) -> usize {
        m.remove(&who).unwrap_or_default()
    }
}

pub(in crate::engine) const E: u8 = 0xE1;
pub(in crate::engine) const M: u8 = 0xA1;
pub(in crate::engine) const R: u8 = 0xC1;

pub(in crate::engine) fn manifest(n: &mut Node, of: &[u8; 32]) -> Option<Manifest> {
    account::load_manifest(&n.live().store, of).unwrap().map(|(m, _)| m)
}

fn devices(m: &Manifest) -> Vec<[u8; 16]> {
    m.devices.iter().map(|d| d.device_id).collect()
}

/// The devices added and removed, of each alert.
type Alert = (Vec<[u8; 16]>, Vec<[u8; 16]>);

fn alerts(n: &mut Node) -> Vec<Alert> {
    let ids = |v: Vec<api::DeviceId>| v.into_iter().map(|d| d.0).collect();
    std::iter::from_fn(|| n.evr.try_recv().ok()).filter_map(|e| if let Event::AccountChangedElsewhere { added, removed } = e { Some((ids(added), ids(removed))) } else { None }).collect()
}

/// The conversation with `peer`: a text is sent to it.
fn write(n: &mut Node, peer: &[u8; 32], text: &str) {
    n.e.command(1, Command::SendText { conv: ConvId(conv_of(peer)), text: text.into(), reply_to: None, preview: None });
}

/// For whom the outbox holds something, by device.
fn addressed(n: &mut Node, to: &[u8; 32]) -> BTreeSet<[u8; 16]> {
    let live = n.live();
    let mut st = live.store.conn().prepare("SELECT DISTINCT to_device FROM outbox WHERE to_account = ?1 AND to_device IS NOT NULL").unwrap();
    st.query_map([&to[..]], |r| r.get::<_, Vec<u8>>(0)).unwrap().map(|d| d.unwrap().try_into().unwrap()).collect()
}

/// E's account restored from its words on a new device at `now`, with the backup that M holds.
pub(in crate::engine) fn restore(name: &str, p: &mut Pair, keys: &RecoveryKeys, now: u64, seed: u64) -> Node {
    let live = p.e.e.live.as_mut().unwrap();
    let words = live.account.phrase(&live.store, &mut *p.e.e.plat.vault, &mut NoAuth).unwrap();
    let ek = live.account.account_id;
    let mut rng = TestRng::seeded(seed);
    let dir = std::env::temp_dir().join(format!("hp-node-beacon-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut vault = InMemoryVault::new(&mut rng);
    drop(Account::restore(&dir, words.expose_secret(), &mut vault, &mut NoAuth, &mut rng, now, "R").unwrap());
    let mut r = start(name, &dir, Box::new(vault), &p.clock, seed + 1, R);
    let live = r.e.live.as_mut().unwrap();
    let seed = live.account.root_seed(&live.store, &mut *r.e.plat.vault, &mut NoAuth).unwrap();
    r.live().recovery = Some(RecoveryKeys::derive(&seed));
    r.e.resume_search(Some(&seed), now);
    // M's pieces
    let store = &mut p.m.live().store;
    let h = store.relay().held_set(&ek, now).unwrap().unwrap();
    let held: Vec<_> = keys.piece_tags(h.week, usize::from(h.count)).unwrap().iter().map(|t| (*t, store.relay().piece_by_tag(t, now).unwrap().unwrap())).collect();
    let live = r.live();
    let mut asks = live.recovery_tags(now);
    while let Some(t) = asks.pop() {
        live.recovery_answer(7, &t, held.iter().find(|(u, _)| *u == t).map(|(_, b)| &b[..]), now);
        asks.extend(live.recovery_asks(now).into_iter().flat_map(|(_, v)| v));
    }
    r.e.search_step(now);
    assert_eq!(r.live().contacts.len(), 1, "the backup is in");
    r
}

/// What a device publishes and how often: one item, again after `PRESENCE_REPUBLISH`, in each new
/// epoch and when what it says changes. Without an anchor nothing is published.
#[test]
fn the_own_beacon_is_published_when_due() {
    let (mut p, _, t) = posting("bc-due", 601);
    let mut net = Net::default();
    // the start of an epoch
    let t = t.next_multiple_of(ms(PRESENCE_EPOCH));
    net.at(&p.clock, t);
    net.step(E, &mut p.e, t);
    assert_eq!((Net::take(&mut net.reads, E), Net::take(&mut net.puts, E)), (1, 0), "read for the watch, and no anchor yet");
    net.join(E, &mut p.e, t);
    assert_eq!((Net::take(&mut net.reads, E), Net::take(&mut net.puts, E), net.items.len()), (1, 1, 1));
    let object = net.parked[&E].clone();
    assert!(!object.is_empty());
    // the anchors have it, and nobody else hears of its tags from this device
    let router = &p.e.live().router;
    let seen = |x: &[u8; 8]| anchor_tags(router).contains(x) || router.interest().contains(&hp_route::router::tag_positions(x, t));
    assert!(anchor_tags(router).iter().all(seen), "control: the device's own tags are shown");
    assert!(!object.iter().any(|(x, _)| seen(x)));
    let at = net.at(&p.clock, t + 45 * MIN - 1);
    net.step(E, &mut p.e, at);
    assert_eq!(net.puts.len(), 0, "not due");
    let at = net.at(&p.clock, t + 46 * MIN);
    net.step(E, &mut p.e, at);
    assert_eq!((Net::take(&mut net.puts, E), net.items.len()), (1, 1), "the same item, one number on");
    let t = t + ms(PRESENCE_EPOCH);
    let at = net.at(&p.clock, t);
    net.step(E, &mut p.e, at);
    assert_eq!((Net::take(&mut net.puts, E), net.items.len()), (1, 2), "the next epoch's");
    assert_eq!(net.parked[&E], object, "the object stays the same all the time");
    // a new manifest: another object, and the old one's pieces stay for a while
    let live = p.e.e.live.as_mut().unwrap();
    let keys = live.account.aik(&live.store, &mut *p.e.e.plat.vault, &mut NoAuth).unwrap();
    let (m, _) = account::load_manifest(&live.store, &live.account.account_id).unwrap().unwrap();
    let next = hp_identity::manifest::build_manifest(&keys.aik, m.devices.clone(), vec![], m.version, t / 1000, &mut TestRng::seeded(3)).unwrap();
    account::accept_manifest(&mut live.store, &next, Some(&m.account_id), t).unwrap();
    let t = t + MIN;
    let at = net.at(&p.clock, t);
    net.step(E, &mut p.e, at);
    assert_eq!(Net::take(&mut net.puts, E), 1);
    let both = net.parked[&E].clone();
    assert!(both.len() > object.len() && object.iter().all(|x| both.contains(x)));
    let at = net.at(&p.clock, t + 11 * MIN);
    net.step(E, &mut p.e, at);
    assert_eq!(net.parked[&E].len(), both.len() - object.len());
    assert!(!net.parked[&E].iter().any(|x| object.contains(x)));
}

/// **R4, the store's half.** E's phone is lost and R restored from its words, while M, the contact,
/// knows nothing of it: M finds R by the set that it has, R finds M by the backup's, and each can
/// write to the other's device. No link is ever up between them.
#[test]
fn a_restored_device_and_its_contact_find_each_other_by_their_beacons() {
    let (mut p, keys, t) = posting("bc-r4", 611);
    let mut net = Net::default();
    let (ek, mk) = (p.e.key(), p.m.key());
    net.join(E, &mut p.e, t);
    net.join(M, &mut p.m, t);
    p.unlink(7);
    // E is gone for good, an hour later
    let t = net.at(&p.clock, t + HOUR);
    let mut r = restore("bc-r4", &mut p, &keys, t, 612);
    let rk = r.key();
    assert_eq!(rk.0, ek.0);
    assert!(manifest(&mut r, &mk.0).is_none(), "the backup has no manifests");
    // the user writes before anything was read
    write(&mut r, &mk.0, "I have a new phone");
    net.join(R, &mut r, t);
    // steps 2 to 4: under the backup's set, that every contact has, and under the new one
    assert_eq!(Net::take(&mut net.puts, R), 2);
    // step 5
    assert_eq!(devices(&manifest(&mut r, &mk.0).unwrap()), [mk.1]);
    assert_eq!(addressed(&mut r, &mk.0), BTreeSet::from([mk.1]), "and what was written goes to it");
    assert!(beacon_store::read_state(&r.live().store, &mk.0).unwrap().object_hash.is_some());

    // case (b): M writes, has no link, and last read long ago
    assert_eq!(net.reads.get(&M), Some(&1), "its own only");
    write(&mut p.m, &ek.0, "are you there?");
    net.step(M, &mut p.m, t);
    let m = manifest(&mut p.m, &ek.0).unwrap();
    assert_eq!(devices(&m), [rk.1], "the lost phone is out");
    assert_eq!(addressed(&mut p.m, &ek.0), BTreeSet::from([rk.1]), "what M wrote goes to R alone");
    // the next message costs no read: the last one is a moment ago
    let reads = net.reads[&M];
    write(&mut p.m, &ek.0, "hello?");
    let at = net.at(&p.clock, t + 1_000);
    net.step(M, &mut p.m, at);
    assert_eq!(net.reads[&M], reads);
}

/// §3.6: the old phone still runs. It neither hides R's beacon nor stays silent: after
/// `BEACON_ALERT_WAIT` its user hears of R, once, over a restart too.
#[test]
fn an_old_device_does_not_hide_the_restored_one_and_warns_its_user() {
    let (mut p, keys, t) = posting("bc-old", 621);
    let mut net = Net::default();
    net.join(E, &mut p.e, t);
    p.unlink(7);
    let t = net.at(&p.clock, t + HOUR);
    let mut r = restore("bc-old", &mut p, &keys, t, 622);
    net.join(R, &mut r, t);
    let (ek, rk) = (p.e.key(), r.key());
    let items = net.items.clone();
    net.puts.clear();
    net.step(E, &mut p.e, t);
    assert_eq!((net.puts.len(), &net.items), (0, &items), "R's item stands");
    assert_eq!(alerts(&mut p.e), []);
    let at = net.at(&p.clock, t + ms(BEACON_ALERT_WAIT) - 1);
    net.step(E, &mut p.e, at);
    assert_eq!(alerts(&mut p.e), [], "sync may still bring it");
    let at = net.at(&p.clock, t + ms(BEACON_ALERT_WAIT));
    net.step(E, &mut p.e, at);
    assert_eq!(alerts(&mut p.e), [(vec![rk.1], vec![ek.1])]);
    assert_eq!(devices(&manifest(&mut p.e, &ek.0).unwrap()), [ek.1], "it changes nothing by itself");
    // R's own watch has nothing to tell
    net.step(R, &mut r, t + ms(BEACON_ALERT_WAIT));
    net.step(R, &mut r, t + 2 * ms(BEACON_ALERT_WAIT));
    assert_eq!(alerts(&mut r), []);
    // once per version, whatever happens
    let t = net.at(&p.clock, t + ms(PRESENCE_EPOCH));
    net.step(R, &mut r, t);
    net.step(E, &mut p.e, t);
    p.e.e.live = None;
    p.e.e.open_existing().unwrap();
    net.join(E, &mut p.e, t);
    let at = net.at(&p.clock, t + ms(BEACON_ALERT_WAIT));
    net.step(E, &mut p.e, at);
    assert_eq!(alerts(&mut p.e), []);
    // and the user can end it there: R is revoked from the alert, above its manifest
    let live = p.e.live();
    assert!(account::revocation_base(&live.store, &live.account, &rk.1).is_ok());
}

/// Case (c): nobody acknowledges. The contact is read `BEACON_ACK_WAIT` after the message, not
/// before, and then once an epoch while it waits. An ack ends that. Without a message no contact is
/// ever read.
#[test]
fn a_contact_that_acknowledges_nothing_is_read_again() {
    let (mut p, _, t) = posting("bc-ack", 631);
    let mk = p.m.key();
    let mut net = Net::default();
    net.join(E, &mut p.e, t);
    net.reads.clear();
    let at = net.at(&p.clock, t + 5 * MIN);
    net.step(E, &mut p.e, at);
    assert_eq!(net.reads.len(), 0, "never a sweep");
    // over a link that is up nothing says that M has changed
    let t = net.at(&p.clock, t + 6 * MIN);
    write(&mut p.e, &mk.0, "hi");
    net.step(E, &mut p.e, t);
    let at = net.at(&p.clock, t + 2 * MIN - 1_000);
    net.step(E, &mut p.e, at);
    assert_eq!(net.reads.len(), 0);
    let t = net.at(&p.clock, t + 2 * MIN + LOOK_MS);
    net.step(E, &mut p.e, t);
    assert_eq!(Net::take(&mut net.reads, E), 2, "this epoch's key and the last one's");
    let at = net.at(&p.clock, t + 30 * MIN);
    net.step(E, &mut p.e, at);
    assert_eq!(net.reads.len(), 0, "once for one message");
    let wanted = |p: &mut Pair, now: u64| p.e.live().beacon_wanted(now);
    assert_eq!(wanted(&mut p, t + ms(PRESENCE_EPOCH) - 1), Vec::<[u8; 32]>::new());
    assert_eq!(wanted(&mut p, t + ms(PRESENCE_EPOCH)), [mk.0], "it still waits");
    p.e.live().store.conn().execute("UPDATE message SET acked = 1", []).unwrap();
    assert_eq!(wanted(&mut p, t + ms(PRESENCE_EPOCH)), Vec::<[u8; 32]>::new());
}

/// Cases (a) and (b), by their times: at once if the last read is an epoch old, else once the race
/// has failed.
#[test]
fn a_message_without_a_link_has_the_contact_read() {
    let (mut p, _, t) = posting("bc-race", 641);
    let mk = p.m.key();
    p.unlink(7);
    let none = Vec::<[u8; 32]>::new();
    let live = p.e.live();
    assert_eq!(live.beacon_wanted(t), none);
    live.beacon.wrote(&mk.0, t);
    assert_eq!(live.beacon_wanted(t), [mk.0], "never read");
    beacon_store::note_read(&mut live.store, &mk.0, None, t).unwrap();
    assert_eq!(live.beacon_wanted(t + RACE_MS), none, "read since");
    let t = t + HOUR;
    live.beacon.wrote(&mk.0, t);
    assert_eq!(live.beacon_wanted(t + RACE_MS - 1), none, "its race is under way");
    assert_eq!(live.beacon_wanted(t + RACE_MS), [mk.0]);
    assert_eq!(live.beacon_wanted(t + RACE_MS), none, "asked for once");
    // a link that came up in time
    live.beacon.wrote(&mk.0, t);
    live.bound.insert(8, mk);
    assert_eq!(live.beacon_wanted(t + RACE_MS), none);
    // a blocked contact is never read
    live.bound.clear();
    live.beacon.wrote(&mk.0, t);
    live.dev.blocked.insert(mk.0);
    assert_eq!(live.beacon_wanted(t + RACE_MS), none);
}

/// `n` contacts of E without a manifest, in the backup's order.
fn strangers(live: &mut Live, n: u8) -> Vec<[u8; 32]> {
    let mut rng = TestRng::seeded(9);
    let order: Vec<[u8; 32]> = (0..n).map(|i| [200 - i; 32]).collect();
    for a in &order {
        let set = hp_identity::aks::generate(3, 1, 1, false, 0, &mut rng).set;
        account::add_contact(&mut live.store, a, "C", &set, 1, &mut rng).unwrap();
    }
    order
}

/// The pull after a restore: in the backup's order, `REINTRO_PARALLEL` at a time. On a metered
/// network the others wait until their chat is opened or the network is free. A start goes on with
/// what was never read.
#[test]
fn the_pull_goes_in_order_and_waits_on_a_metered_network() {
    let (mut p, _, _) = posting("bc-pull", 651);
    let now = p.clock.now_ms();
    let live = p.e.live();
    let order = strangers(live, 50);
    live.pull_contacts(order.iter().copied(), true, now);
    let b = &mut live.beacon;
    assert_eq!((b.queue.iter().copied().collect::<Vec<_>>(), b.later.iter().copied().collect::<Vec<_>>()), (order[..32].to_vec(), order[32..].to_vec()));
    b.opened(&order[35]);
    b.opened(&order[3]);
    assert_eq!((b.queue.front(), b.queue.len(), b.later.len()), (Some(&order[35]), 33, 17));
    // a start: what was never read goes on, and what was read before it and not found has its time
    *b = State::default();
    let live = p.e.live();
    for a in &order[..10] {
        beacon_store::note_read(&mut live.store, a, None, now).unwrap();
    }
    live.resume_pull(false, now);
    assert_eq!(live.beacon.queue.iter().copied().collect::<Vec<_>>(), order[10..]);
    let again: BTreeSet<_> = live.beacon.again.iter().map(|(a, x)| (x.place, *a, x.due)).collect();
    assert_eq!(again.into_iter().collect::<Vec<_>>(), (0..10).map(|i| (i, order[i], now + AGAIN_MS)).collect::<Vec<_>>());
    // 32 at a time
    let asks = p.e.e.beacon_work(true, now);
    let mk = p.m.key().0;
    let reads = asks.iter().filter(|c| matches!(c, NetCmd::ReadBeacon { .. })).count();
    assert_eq!((reads, p.e.live().beacon.queue.len()), (REINTRO_PARALLEL, 40 - (REINTRO_PARALLEL - 1)), "the own one is among them");
    assert!(!p.e.live().beacon.reader.busy(&mk), "M has a manifest here");
}

/// What a notice names is taken as what a beacon names (case e).
#[test]
fn an_object_that_a_notice_names_is_taken() {
    let (mut p, _, t) = posting("bc-named", 661);
    let mut net = Net::default();
    let ek = p.e.key();
    // E has a new manifest, and M knows nothing of it
    let live = p.e.e.live.as_mut().unwrap();
    let keys = live.account.aik(&live.store, &mut *p.e.e.plat.vault, &mut NoAuth).unwrap();
    let (m, _) = account::load_manifest(&live.store, &ek.0).unwrap().unwrap();
    let next = hp_identity::manifest::build_manifest(&keys.aik, m.devices.clone(), vec![], m.version, t / 1000, &mut TestRng::seeded(3)).unwrap();
    account::accept_manifest(&mut live.store, &next, Some(&ek.0), t).unwrap();
    net.join(E, &mut p.e, t);
    let live = p.e.e.live.as_mut().unwrap();
    let o = beacon_store::own_object(&mut live.store, &live.account, &mut TestRng::seeded(4)).unwrap().unwrap();
    let live = p.m.live();
    live.fetch_from(&ek.0, o.manifest_version, &o.sealed.object, &[anchor(E)], vec![], t);
    live.fetch_from(&[9; 32], o.manifest_version, &o.sealed.object, &[anchor(E)], vec![], t);
    net.step(M, &mut p.m, t);
    assert_eq!(manifest(&mut p.m, &ek.0).unwrap().version, o.manifest_version);
    assert_eq!(net.asked[&M], usize::from(o.sealed.object.piece_count), "nobody else is asked of");
}

/// Whom E read in `net` since the last call, in order: of `all`, by this epoch's key.
fn whom(net: &mut Net, live: &Live, all: &[[u8; 32]], now: u64) -> Vec<[u8; 32]> {
    let by: BTreeMap<[u8; 32], [u8; 32]> = all.iter().map(|a| (live.contact_request(a, now).unwrap().keys[0].lookup, *a)).collect();
    std::mem::take(&mut net.looked).iter().filter_map(|k| by.get(k).copied()).collect()
}

/// A contact that was not found is read again until it is: after 10 s, then every 30 s while the pull goes
/// on, then after 5 min and more and more rarely, down to once a day. After a restart the next read is an
/// hour after the last one at the earliest. One whose beacon the DHT gives only later
/// is found so, and not looked for after that. Nobody writes anything here.
#[test]
fn a_contact_that_was_not_found_is_read_again_until_it_is() {
    let (mut p, _, t) = posting("bc-again", 671);
    let mk = p.m.key().0;
    let mut net = Net::default();
    let t = net.at(&p.clock, t.next_multiple_of(ms(PRESENCE_EPOCH)));
    net.join(M, &mut p.m, t);
    net.join(E, &mut p.e, t);
    p.unlink(7);
    let live = p.e.live();
    let mut order = strangers(live, 40);
    order.insert(35, mk);
    live.store.conn().execute("DELETE FROM manifest WHERE account_id = ?1", [&mk[..]]).unwrap();
    p.e.e.refresh_contacts();
    let live = p.e.live();
    net.lost = live.contact_request(&mk, t).unwrap().keys.iter().map(|k| k.lookup).collect();
    live.beacon.restored(order.iter().copied());
    net.looked.clear();
    let step = |net: &mut Net, p: &mut Pair, t: u64| {
        net.at(&p.clock, t);
        net.step(E, &mut p.e, t);
        whom(net, p.e.live(), &order, t)
    };
    let t = t + LOOK_MS;
    assert_eq!(step(&mut net, &mut p, t), order, "each once, in the backup's order");
    assert!(!p.e.live().beacon.pulling(&order), "so the notices go, to those that are off");
    let mut at = t + AGAIN_FIRST_MS;
    assert_eq!(step(&mut net, &mut p, at - 1), [[0; 32]; 0]);
    assert_eq!(step(&mut net, &mut p, at), order, "and again, in that order");
    assert!(manifest(&mut p.e, &mk).is_none(), "control: M was lost twice");
    // now the DHT has it
    net.lost.clear();
    assert_eq!(step(&mut net, &mut p, at + AGAIN_MS - 1), [[0; 32]; 0]);
    at += AGAIN_MS;
    assert_eq!(step(&mut net, &mut p, at), order);
    assert!(manifest(&mut p.e, &mk).is_some());
    let rest: Vec<_> = order.iter().copied().filter(|a| *a != mk).collect();
    // to the end of the pull, and from then on more and more rarely
    while at + AGAIN_MS < t + RESTORE_SEARCH_MS {
        at += AGAIN_MS;
        assert_eq!(step(&mut net, &mut p, at), rest);
    }
    at += AGAIN_MS;
    assert_eq!(step(&mut net, &mut p, at), rest, "the last one that was due in the pull");
    for wait in [5 * MIN, 15 * MIN, HOUR, 2 * HOUR, 4 * HOUR, 8 * HOUR, 24 * HOUR, 24 * HOUR] {
        assert_eq!(step(&mut net, &mut p, at + wait - 1), [[0; 32]; 0], "before {wait} ms");
        at += wait;
        assert_eq!(step(&mut net, &mut p, at), rest, "after {wait} ms");
    }
    // a restart soon after
    p.e.e.live = None;
    p.e.e.open_existing().unwrap();
    at += MIN;
    net.join(E, &mut p.e, at);
    at -= MIN;
    for wait in [HOUR, 2 * HOUR] {
        assert_eq!(step(&mut net, &mut p, at + wait - 1), [[0; 32]; 0], "before {wait} ms");
        at += wait;
        assert_eq!(step(&mut net, &mut p, at), rest, "after {wait} ms");
    }
}

/// Who goes first: of those that were not found and are due, the most active before those that were not
/// read yet, the others after them. On a metered network only the most active, and whose chat is opened.
#[test]
fn the_most_active_contacts_are_read_again_before_the_others() {
    let mut b = State::default();
    let id = |i: usize| [i as u8; 32];
    b.pull_ms = Some(1_000);
    for i in 0..60 {
        b.places.insert(id(i), i);
    }
    b.queue = (50..53).map(id).collect();
    for i in [40, 3, 33, 31, 7] {
        b.missed(id(i), 1_000);
    }
    b.missed(id(1), 2_000);
    let mut take = |now: u64, metered: bool| {
        let mut c = Vec::new();
        while let Some((a, _)) = b.next_read(now, metered) {
            c.push(usize::from(a[0]));
            b.again.remove(&a);
        }
        c
    };
    assert_eq!(take(1_000 + AGAIN_FIRST_MS - 1, true), [50, 51, 52], "nobody is due");
    assert_eq!(take(1_000 + AGAIN_FIRST_MS, true), [3, 7, 31], "the others only without a meter");
    let mut b = State { pull_ms: Some(1_000), places: (0..60).map(|i| (id(i), i)).collect(), queue: (50..53).map(id).collect(), ..State::default() };
    for i in [40, 3, 33, 31, 7] {
        b.missed(id(i), 1_000);
    }
    b.opened(&id(40));
    let mut go = Vec::new();
    while let Some((a, missed)) = b.next_read(1_000 + AGAIN_FIRST_MS, true) {
        go.push((usize::from(a[0]), missed));
        b.again.remove(&a);
    }
    assert_eq!(go, [(3, true), (7, true), (31, true), (50, false), (51, false), (52, false), (40, true)]);
    assert_eq!(b.next_read(1_000 + AGAIN_FIRST_MS, false), Some((id(33), true)));
}

/// A read that something asked for, as a claim to be the contact, does not put off the one that is due.
#[test]
fn a_read_that_was_asked_for_leaves_the_next_one_its_time() {
    let mut b = State::default();
    let a = [7; 32];
    b.missed(a, 1_000);
    let due = 1_000 + AGAIN_LATER_MS[0];
    assert_eq!((b.again[&a].due, b.next_read(due - 1, false)), (due, None));
    for t in [60_000, 180_000, due - 1] {
        b.want(a, true);
        assert_eq!(b.next_read(t, false), Some((a, false)));
        b.missed(a, t);
        assert_eq!((b.again[&a].read_ms, b.again[&a].due), (t, due));
    }
    assert_eq!(b.next_read(due, false), Some((a, true)));
    b.missed(a, due);
    assert_eq!(b.again[&a].due, due + AGAIN_LATER_MS[1], "and the one after it, as if nobody had asked");
}

/// The internet node starts anew while contacts are read: their reads are over without an answer, and they
/// are read again at once.
#[test]
fn a_new_internet_node_loses_no_read() {
    let (mut p, _, _) = posting("bc-new-node", 681);
    let now = p.clock.now_ms();
    let live = p.e.live();
    let order = strangers(live, 40);
    live.pull_contacts(order.iter().copied(), false, now);
    live.beacon.resumed = true;
    let asks = p.e.e.beacon_work(true, now);
    assert!(asks.iter().any(|c| matches!(c, NetCmd::ReadBeacon { .. })));
    let b = &mut p.e.live().beacon;
    assert!(b.reader.busy(&order[0]) && b.queue.len() < 40);
    b.new_node();
    let own = p.e.key().0;
    let queue: Vec<_> = p.e.live().beacon.queue.iter().copied().filter(|a| *a != own).collect();
    assert_eq!(queue, order);
}

/// The first answer of a read is an old beacon, and the newer one comes 3 s later: the old manifest is used
/// in between, and the newer one takes its place.
#[test]
fn a_newer_manifest_that_comes_later_in_a_read_replaces_the_first() {
    let (mut p, _, t) = posting("bc-later", 691);
    let mut net = Net::default();
    let ek = p.e.key().0;
    p.unlink(7);
    let mut seen = Vec::new();
    for i in 1..=2u8 {
        let live = p.e.e.live.as_mut().unwrap();
        let keys = live.account.aik(&live.store, &mut *p.e.e.plat.vault, &mut NoAuth).unwrap();
        let (m, _) = account::load_manifest(&live.store, &ek).unwrap().unwrap();
        let next = hp_identity::manifest::build_manifest(&keys.aik, m.devices.clone(), vec![], m.version, t / 1000, &mut TestRng::seeded(u64::from(i))).unwrap();
        account::accept_manifest(&mut live.store, &next, Some(&ek), t).unwrap();
        let at = net.at(&p.clock, t + u64::from(i) * MIN);
        net.join(E, &mut p.e, at);
        seen.push((manifest(&mut p.e, &ek).unwrap().version, net.items.clone()));
    }
    let t = net.at(&p.clock, t + 3 * MIN);
    net.step(M, &mut p.m, t);
    p.m.live().beacon.want(ek, true);
    let asks = p.m.e.beacon_work(true, t);
    let (ask, keys) = asks.into_iter().find_map(|c| if let NetCmd::ReadBeacon { ask, keys } = c { Some((ask, keys)) } else { None }).expect("the read");
    let mut last = 0;
    for (i, (version, items)) in seen.into_iter().enumerate() {
        let now = net.at(&p.clock, t + 250 + 3_000 * i as u64);
        let (at, (seq, v)) = keys.iter().enumerate().find_map(|(at, k)| Some((at, items.get(k)?))).expect("E's item");
        p.m.e.input(EngineInput::Net(NetEvent::BeaconItem { ask, at, seq: *seq, value: Sealed(v.clone()) }));
        net.step(M, &mut p.m, now);
        assert_eq!(manifest(&mut p.m, &ek).unwrap().version, version);
        assert!(version > last && p.m.live().beacon.reader.busy(&ek), "its lookups go on");
        last = version;
    }
    p.m.e.input(EngineInput::Net(NetEvent::BeaconEnd { ask }));
    net.step(M, &mut p.m, t + 5_000);
    assert!(!p.m.live().beacon.reader.busy(&ek) && p.m.live().beacon.again.is_empty());
    assert_eq!(manifest(&mut p.m, &ek).unwrap().version, last);
}

/// A contact's manifest that comes in a restore's pull has the engine look at that contact alone: what it knows
/// of another one stays as it was, which a look at all of them would have put right.
#[test]
fn a_new_manifest_has_the_engine_look_at_its_contact_alone() {
    let (mut p, keys, t) = posting("bc-alone", 711);
    let mut net = Net::default();
    let mk = p.m.key();
    net.join(E, &mut p.e, t);
    net.join(M, &mut p.m, t);
    p.unlink(7);
    let t = net.at(&p.clock, t + HOUR);
    let mut r = restore("bc-alone", &mut p, &keys, t, 712);
    let other = strangers(r.live(), 1)[0];
    r.e.refresh_contacts();
    let live = r.live();
    assert!(live.dev.no_manifest.contains(&mk.0) && live.contacts[&mk.0].devices.is_empty());
    let wrong = Some([7; 8]);
    live.contacts.get_mut(&other).unwrap().route_tag = wrong;
    net.join(R, &mut r, t);
    assert_eq!(devices(&manifest(&mut r, &mk.0).expect("its beacon was read")), [mk.1]);
    let live = r.live();
    assert_eq!(live.contacts[&mk.0].devices.iter().map(|(d, _)| *d).collect::<Vec<_>>(), [mk.1], "the internet node is told of it");
    assert_eq!(live.dev.known.iter().filter(|k| k.account == mk.0).map(|k| k.device_id).collect::<Vec<_>>(), [mk.1], "a session with it can be set up");
    assert!(!live.dev.no_manifest.contains(&mk.0) && live.dev.no_manifest.contains(&other));
    assert_eq!(live.contacts[&other].route_tag, wrong, "nobody looked at the other one");
    r.e.refresh_contacts();
    assert_ne!(r.live().contacts[&other].route_tag, wrong, "control: a look at all of them does");
}

/// On a slow device the answer of a lookup lies behind 300 other inputs, for longer than the lookup may take.
/// The read waits for it, since it is this device that hasn't looked, and the object that it names is asked for.
#[test]
fn an_answer_that_lies_in_the_engines_queue_is_waited_for() {
    let (mut p, _, t) = posting("bc-queue", 721);
    let mut net = Net::default();
    let ek = p.e.key().0;
    net.join(E, &mut p.e, t);
    p.unlink(7);
    let t = net.at(&p.clock, t + MIN);
    net.step(M, &mut p.m, t);
    // M never read E's beacon, and has its manifest by their first contact
    p.m.live().store.conn().execute("DELETE FROM manifest WHERE account_id = ?1", [&ek[..]]).unwrap();
    p.m.live().beacon.want(ek, true);
    let asks = p.m.e.beacon_work(true, t);
    let (ask, keys) = asks.into_iter().find_map(|c| if let NetCmd::ReadBeacon { ask, keys } = c { Some((ask, keys)) } else { None }).expect("the read");
    let (at, (seq, v)) = keys.iter().enumerate().find_map(|(at, k)| Some((at, net.items.get(k)?))).expect("E's item");
    // the queue is empty now, and then it fills
    p.m.e.take_round(Some(EngineInput::Tick), &mut mpsc::unbounded_channel().1);
    let mut rx = queue(EngineInput::Net(NetEvent::BeaconItem { ask, at, seq: *seq, value: Sealed(v.clone()) }));
    let now = net.at(&p.clock, t + crate::beacon::READ_WAIT_MS + 1_000);
    p.m.round(&mut rx);
    assert!(p.m.waits(&rx), "the answer still waits");
    p.m.e.beacon_work(true, now);
    assert!(p.m.live().beacon.reader.busy(&ek), "and so does its read");
    p.m.round(&mut rx);
    assert!(!p.m.waits(&rx));
    let asks = p.m.e.beacon_work(true, now);
    assert!(asks.iter().any(|c| matches!(c, NetCmd::AskObject { from: Holder::Anchor(a), .. } if a.node_key == [E; 32])), "the object is asked for");
}

/// The user writes to a contact right after the restore's read has missed it: it is read at once, and again
/// after 10 s and 30 s, before all others, over a restart too. Once it is found it gets the message.
#[test]
fn a_message_to_a_contact_that_was_not_found_has_it_looked_for_at_once() {
    let (mut p, _, t) = posting("bc-needed", 701);
    let mk = p.m.key();
    let mut net = Net::default();
    let t = net.at(&p.clock, t.next_multiple_of(ms(PRESENCE_EPOCH)));
    net.join(M, &mut p.m, t);
    net.join(E, &mut p.e, t);
    p.unlink(7);
    let live = p.e.live();
    // as after a restore: M is a contact, and no manifest and no session is here
    let mut order = strangers(live, 40);
    order.push(mk.0);
    live.store.conn().execute("DELETE FROM manifest WHERE account_id = ?1", [&mk.0[..]]).unwrap();
    live.store.conn().execute("DELETE FROM prekey WHERE account_id = ?1", [&mk.0[..]]).unwrap();
    crate::engine::forget_account(&live.store, &mut live.dev, &mk.0);
    p.e.e.refresh_contacts();
    let live = p.e.live();
    assert!(!live.dev.known.iter().any(|k| k.account == mk.0));
    net.lost = live.contact_request(&mk.0, t).unwrap().keys.iter().map(|k| k.lookup).collect();
    live.beacon.restored(order.iter().copied());
    net.looked.clear();
    let step = |net: &mut Net, p: &mut Pair, t: u64| {
        net.at(&p.clock, t);
        net.step(E, &mut p.e, t);
        whom(net, p.e.live(), &order, t)
    };
    let t = t + LOOK_MS;
    assert_eq!(step(&mut net, &mut p, t).len(), 41, "each once, and nobody is found");
    // a second later
    let t = net.at(&p.clock, t + 1_000);
    write(&mut p.e, &mk.0, "are you there?");
    assert_eq!(step(&mut net, &mut p, t), [mk.0], "at once");
    assert_eq!(step(&mut net, &mut p, t + 10_000).first(), Some(&mk.0), "after 10 s, the first of all");
    assert!(manifest(&mut p.e, &mk.0).is_none(), "control: lost each time");
    // a restart
    p.e.e.live = None;
    p.e.e.open_existing().unwrap();
    let at = net.at(&p.clock, t + 11_000);
    net.join(E, &mut p.e, at);
    assert!(whom(&mut net, p.e.live(), &order, at).contains(&mk.0), "the message still waits");
    net.lost.clear();
    assert!(step(&mut net, &mut p, at + 10_000).contains(&mk.0));
    assert_eq!(devices(&manifest(&mut p.e, &mk.0).unwrap()), [mk.1]);
    assert_eq!(addressed(&mut p.e, &mk.0), BTreeSet::from([mk.1]), "and what was written goes to it");
    assert!(!p.e.live().beacon.again.contains_key(&mk.0));
}

/// A message that waits has its contact read ever more rarely, down to once a day, also on a metered
/// network, and never more rarely than one for whom nothing waits.
#[test]
fn a_message_that_waits_long_has_its_contact_read_now_and_then() {
    let mut b = State::default();
    let a = [7; 32];
    let mut now = 1_000;
    b.needed(&a, now);
    let mut gaps = Vec::new();
    for _ in 0..12 {
        let at = (now..).step_by(10_000).find(|t| b.next_read(*t, true).is_some()).unwrap();
        gaps.push((at - now) / 1_000);
        now = at;
        b.missed(a, now);
    }
    assert_eq!(gaps, [0, 10, 30, 120, 300, 900, 3_600, 7_200, 14_400, 28_800, 86_400, 86_400]);
    // the user writes again
    b.needed(&a, now + 1);
    assert_eq!(b.next_read(now + 1, true), Some((a, true)));
}
