//! M5a §9.2 M10: a restore's speed with many contacts.
//!
//! 1 300 engines are too many for one machine, so most contacts here are **data**: real accounts with
//! real manifests of one or two devices, prekey records, address key sets, signed beacons in the DHT, and
//! manifest objects at nodes that the beacons name as anchors. The restored device can't tell them from
//! others by what it reads, and does all of its own work for them. They answer nothing, so what goes
//! both ways is measured with whole engines, spread over the backup's order.

use super::*;
use hp_crypto::SecretBytes;
use hp_identity::account;
use hp_identity::beacon::{beacon_epoch, beacon_signer, object_tag, seal_beacon, seal_object, SealedObject};
use hp_identity::keys::{AccountKeys, DeviceKeys};
use hp_net::node::{NetCmd, NetConfig, NetEvent};
use hp_net::tagdir::{Sealed, Tags};
use hp_netsim::harness::{node_key_at, SimNode, NODE_PORT};
use hp_wire::beacon::{AccountBeacon, ManifestObject, ObjectRef};
use hp_wire::identity::OwnAddressKeySet;
use hp_wire::{Anchor, DeviceEntry, Endpoint, Manifest, PrekeyRecord};

/// How many contacts one holder stands for. Real contacts have many anchors, and each costs the restored
/// device a link. A relay keeps `ANCHOR_HOLD_QUOTA` for a client: the setups for about 13 contacts. And it
/// takes `ANCHOR_CLIENT_TAGS_MAX` (64) tags of one. 8 contacts have 60 at most: 24 of their devices, today's
/// and tomorrow's, and 36 pieces of objects. With 10 there were 75, and a holder that is refused one tag goes
/// from relay to relay and fills them all, since what a relay took of it stays there.
const EACH_HOLDER: usize = 8;

/// What the setup has to have reached before the clock starts.
#[derive(Default)]
struct Checks(Vec<bool>);

impl Checks {
    fn add(&mut self, what: &str, met: bool, how: String) {
        eprintln!("[m10] setup, {}: {what}: {how}", if met { "ok" } else { "NOT MET" });
        self.0.push(met);
    }
    /// Whether it ends here; no run goes on with a check that isn't met.
    fn done(&self, setup_only: bool) -> bool {
        let not = self.0.iter().filter(|x| !**x).count();
        eprintln!("[m10] setup: {} checks, {not} not met", self.0.len());
        assert!(not == 0, "the setup is not what it should be, so the clock doesn't start");
        setup_only
    }
}

/// As [`App::until_store`], and `None` when the time is up.
fn until<T>(n: &mut App, secs: u64, mut f: impl FnMut(&mut Store) -> Option<T>) -> Option<T> {
    let end = Instant::now() + Duration::from_secs(secs);
    loop {
        let t = n.peek(&mut f);
        if t.is_some() || Instant::now() > end {
            return t;
        }
        while let Some(e) = n.rx.recv_timeout(Duration::from_millis(100)) {
            n.log.push(e);
        }
        std::thread::sleep(Duration::from_secs(2));
    }
}

/// Two relays serve every tag of the contacts' devices; every holder gives every piece of its contacts' objects to a node
/// that asks; every contact's beacon is in the DHT.
async fn check_holders(checks: &mut Checks, world: &World, store: &SimDhtStore, holders: &[(SimNode, Anchor)], contacts: &[DataContact], now_ms: u64) {
    // what somebody who writes to a contact's device looks for: a relay that serves its tag
    let tags: Vec<[u8; 8]> = contacts.iter().flat_map(|c| c.tags(now_ms)).collect();
    let relays = |t: &[u8; 8]| store.announced(&hp_net::tagdir::tag_infohash(t));
    let end = Instant::now() + Duration::from_secs(120);
    while tags.iter().any(|t| relays(t) < 2) && Instant::now() < end {
        tokio::time::sleep(Duration::from_secs(1)).await;
    }
    let by: Vec<usize> = (0..4).map(|n| tags.iter().filter(|t| relays(t).min(3) == n).count()).collect();
    checks.add("every tag of the contacts' devices is served by two relays", by[0] + by[1] == 0, format!("of {} tags, {} are at none, {} at one, {} at two, {} at more", tags.len(), by[0], by[1], by[2], by[3]));
    let mut cfg = NetConfig::new(false);
    cfg.pow_bits = 4;
    let mut asks = SimNode::start(world, store, world.add_host(Ipv4Addr::new(198, 51, 100, 251), None), cfg, 0);
    let (mut all, mut got) = (0, 0);
    for ((_, at), group) in holders.iter().zip(contacts.chunks(EACH_HOLDER)) {
        let tags: Vec<[u8; 8]> = group.iter().flat_map(DataContact::pieces).map(|(t, _)| t).collect();
        all += tags.len();
        let (mut left, end) = (tags.len(), tokio::time::Instant::now() + Duration::from_secs(10));
        asks.net.send(NetCmd::AskObject { from: hp_net::node::Holder::Anchor(*at), tags: Tags(tags) });
        while left > 0 {
            match tokio::time::timeout_at(end, asks.events.recv()).await {
                Ok(Some(NetEvent::ObjectPiece { piece, .. })) => (left, got) = (left - 1, got + usize::from(piece.is_some())),
                Ok(Some(_)) => {}
                _ => break,
            }
        }
    }
    checks.add("the holders give the objects' pieces", got == all, format!("{got} of {all}"));
    let there = contacts.iter().filter(|c| c.beacons(now_ms).iter().all(|k| store.has_item(k))).count();
    checks.add("the contacts' beacons are in the DHT, for two epochs", there == contacts.len(), format!("{there} of {}", contacts.len()));
}

/// A contact that is data only.
struct DataContact {
    id: [u8; 32],
    set: OwnAddressKeySet,
    manifest: Vec<u8>,
    version: u64,
    object: SealedObject,
    secret: [u8; 32],
}

impl DataContact {
    /// Contact `n`; every second one has two devices.
    fn new(n: usize, now_ms: u64) -> Self {
        let mut rng = TestRng::seeded(900_000 + n as u64);
        let now_s = now_ms / 1000;
        let keys = AccountKeys::derive(&SecretBytes::random(&mut rng));
        let devices: Vec<DeviceKeys> = (0..1 + n % 2).map(|_| DeviceKeys::generate(&mut rng, &[])).collect();
        let entries = devices.iter().map(|d| DeviceEntry { device_id: d.device_id, dsk_pub: Box::new(*d.dsk.verifying_key().as_bytes()), dik_pub: Box::new(*d.dik.public_key().as_bytes()), added_at: now_s }).collect();
        let manifest = hp_identity::manifest::build_manifest(&keys.aik, entries, vec![], 0, now_s, &mut rng).unwrap();
        let m = Manifest::decode(&manifest).unwrap();
        let prekeys = m
            .devices
            .iter()
            .map(|e| {
                let d = devices.iter().find(|d| d.device_id == e.device_id).unwrap();
                PrekeyRecord::decode(&hp_identity::prekey::create_spk(&d.dsk, d.device_id, 1, now_s, &mut rng).unwrap().0).unwrap()
            })
            .collect();
        let version = m.version;
        let object = seal_object(&ManifestObject { manifest: m, prekeys }, &keys.account_id, &mut rng).unwrap();
        let set = hp_identity::aks::generate(1, version, hp_identity::aks::tag_epoch(now_ms), true, 0, &mut rng);
        let mut secret = [0; 32];
        rand_core::Rng::fill_bytes(&mut rng, &mut secret);
        Self { id: keys.account_id, set, manifest, version, object, secret }
    }

    /// The tags under which its devices are written to, today, and tomorrow if that begins within
    /// six hours.
    fn tags(&self, now_ms: u64) -> Vec<[u8; 8]> {
        let key = SecretBytes::from_array(*self.set.set.tag_key.expose_secret());
        let m = Manifest::decode(&self.manifest).unwrap();
        let mut v: Vec<_> = m.devices.iter().flat_map(|d| [now_ms, now_ms + 6 * 3_600_000].map(|t| hp_node::outbound::device_tag(&key, &d.device_id, t))).collect();
        v.sort();
        v.dedup();
        v
    }

    /// Its object's pieces, as an anchor holds them.
    fn pieces(&self) -> Vec<([u8; 8], Sealed)> {
        let key = &self.object.object.object_key;
        (0u8..).zip(self.object.pieces().unwrap()).map(|(i, p)| (object_tag(key, i), Sealed(p.encode().unwrap()))).collect()
    }

    /// Its beacon, which names `at`, for this epoch and the next: a run may go over the change.
    fn publish(&self, store: &SimDhtStore, at: Anchor, now_ms: u64) {
        let mut rng = TestRng::seeded(5);
        let e = beacon_epoch(now_ms / 1000);
        for epoch in [e, e + 1] {
            let o = &self.object.object;
            let object = ObjectRef { object_key: hp_wire::SecretKey32::from_bytes(*o.object_key.expose_secret()), object_hash: o.object_hash, piece_count: o.piece_count };
            let b = AccountBeacon { manifest_version: self.version, object, anchors: vec![at] };
            let value = seal_beacon(&b, &self.set.set.addr_key, epoch, &mut rng).unwrap();
            let signer = beacon_signer(&self.set.beacon_seed, &self.set.set.addr_key, epoch);
            store.put(hp_net::presence::blinded_item(&signer, (now_ms / 1000) as i64, &value));
        }
    }

    /// The keys of its beacon's items ([`Self::publish`]).
    fn beacons(&self, now_ms: u64) -> Vec<[u8; 32]> {
        let e = beacon_epoch(now_ms / 1000);
        [e, e + 1].map(|epoch| beacon_signer(&self.set.beacon_seed, &self.set.set.addr_key, epoch)).iter().map(|s| *hp_net::presence::blinded_item(s, 1, &[]).key()).collect()
    }

    /// As a contact in `s` since `added`, with its manifest, as after a join.
    fn add_to(&self, s: &mut Store, added: u64) {
        let mut rng = TestRng::seeded(6);
        account::add_contact(s, &self.id, &format!("C{:02x}{:02x}", self.id[0], self.id[1]), &self.set.set, added, &mut rng).unwrap();
        account::accept_manifest(s, &self.manifest, Some(&self.id), added).unwrap();
        let sealed = s.sealer().seal(&mut rng, "contact", "reintro_secret_sealed", &self.id, &self.secret).unwrap();
        s.conn().execute("UPDATE contact SET reintro_secret_sealed = ?1 WHERE account_id = ?2", hp_store::sql::params![sealed, &self.id[..]]).unwrap();
    }
}

/// `n` data contacts, made on all cores: a manifest's signature is slow.
fn data_contacts(n: usize, now_ms: u64) -> Vec<DataContact> {
    let threads = 4;
    let mut all: Vec<(usize, DataContact)> = std::thread::scope(|s| {
        let made: Vec<_> = (0..threads).map(|t| s.spawn(move || (t..n).step_by(threads).map(|i| (i, DataContact::new(i, now_ms))).collect::<Vec<_>>())).collect();
        made.into_iter().flat_map(|h| h.join().unwrap()).collect()
    });
    all.sort_by_key(|(i, _)| *i);
    all.into_iter().map(|(_, c)| c).collect()
}

/// Nodes that stand for the devices of `contacts`: each gives their objects, as the beacons say, and has
/// their tags at a relay, which so takes what is written to them. None of them answers anything.
async fn holders(world: &World, store: &SimDhtStore, contacts: &[DataContact], now_ms: u64) -> Vec<(SimNode, Anchor)> {
    let scout = world.add_host(Ipv4Addr::new(198, 51, 100, 250), None);
    let mut out = Vec::new();
    for (i, group) in contacts.chunks(EACH_HOLDER).enumerate() {
        let ip = Ipv4Addr::new(198, 51, 100, 1 + u8::try_from(i).expect("a free address"));
        let mut cfg = NetConfig::new(false);
        cfg.pow_bits = 4;
        let n = SimNode::start(world, store, world.add_host(ip, None), cfg, 0);
        n.net.send(NetCmd::SetMyTags { tags: Tags(group.iter().flat_map(|c| c.tags(now_ms)).collect()), held: Default::default() });
        n.net.send(NetCmd::SetObject(group.iter().flat_map(DataContact::pieces).collect()));
        let node_key = node_key_at(world, scout, std::net::SocketAddrV4::new(ip, NODE_PORT)).await.expect("the holder answers");
        let at = Anchor { endpoint: Endpoint::ipv4(ip.octets(), NODE_PORT), node_key };
        group.iter().for_each(|c| c.publish(store, at, now_ms));
        out.push((n, at));
    }
    out
}

/// One restore to measure.
struct Run {
    tag: String,
    /// Contacts that are data only.
    data: usize,
    /// The places of the whole engines in the backup's order, and whether each is on from the start. One
    /// that is off comes back when all else is done.
    whole: Vec<(usize, bool)>,
    /// Which of them has a second device, on from the start.
    second: Option<usize>,
    /// Relays beside the mailbox. One takes `LISTEN_TAGS_MAX` tags, and each contact has its at two or three.
    relays: usize,
    /// A2 writes to so many contacts, the most active first, each as soon as it has its keys.
    send: usize,
    /// Instead: as a user does, A2 writes to one contact after another (`Said`), and nobody writes before.
    paced: bool,
    /// Or: A2 writes to the contacts at these places, which have no session with it, one after another from so
    /// many seconds on. How long until the last bundle of each is made is measured, and the run ends then,
    /// with the notices.
    late: Option<(Vec<usize>, f64)>,
    cpu: Option<SimCpu>,
    /// Only the setup and its checks: the clock doesn't start.
    setup_only: bool,
    /// It ends after so long whatever is missing, and says what.
    most: Duration,
}

/// A2 writes to one of the whole engines among the 32 most active each time this has passed, from the first
/// contact's keys on, and to so many.
const WRITES_EVERY: f64 = 30.0;
const WRITES: usize = 5;
/// Which whole engine writes to the account by itself, and when.
const WRITE_FIRST: [(usize, f64); 2] = [(5, 60.0), (7, 300.0)];

/// One message of a paced run.
struct Said {
    by_a2: bool,
    /// The whole engine that it goes to or comes from.
    whole: usize,
    at: f64,
    /// Whether its writer had the other one's keys then: A2 the contact's, or the contact A2's.
    knew: bool,
    /// When the last of its bundles was made (the setup's with it), as far as it was seen while they waited
    /// for their acknowledgement; how many they were, and how many of them have a stamp.
    made: Option<(f64, usize, usize)>,
}

/// The bundles that take a message of the user's, and its setup, to `account` (to `device` alone, if given):
/// how many there are, how many of them are made, and how many of those have a stamp.
fn message_bundles(s: &Store, account: &[u8; 32], device: Option<[u8; 16]>) -> (usize, usize, usize) {
    let sql = "SELECT o.bundle FROM outbox o LEFT JOIN message m ON m.message_id = o.message_id AND m.conv_id = o.conv_id WHERE o.to_account = ?1 AND (?2 IS NULL OR o.to_device = ?2) AND (o.kind = 1 OR (o.kind = 0 AND m.content_type < 16))";
    let mut st = s.conn().prepare(sql).unwrap();
    let all: Vec<Option<Vec<u8>>> = st.query_map(hp_store::sql::params![&account[..], device.as_ref().map(|d| &d[..])], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect();
    let made: Vec<_> = all.iter().flatten().filter_map(|b| hp_wire::Bundle::decode(b).ok()).collect();
    (all.len(), made.len(), made.iter().filter(|b| b.postage_nonce().iter().any(|x| *x != 0)).count())
}

/// One message of `Run::late`.
struct Late {
    place: usize,
    at: f64,
    /// Whether A2 had the contact's keys then.
    knew: bool,
    /// When the last of its bundles was made, how many there were, and how many have a stamp.
    made: Option<(f64, usize, usize)>,
    /// How many notices were stamped meanwhile (until it is made: how many before it).
    notices: usize,
}

/// What came of it, in seconds since the phrase was entered.
#[derive(Default)]
struct Measured {
    backup: f64,
    /// When A2 was registered at its first relay, as far as it was seen: looked for once a round.
    relay: Option<f64>,
    /// When A2 had the devices and keys of the contact at each place.
    keys: Vec<Option<f64>>,
    /// When a relay had the last bundle of A2's first message to the contact at each place, with how
    /// many bundles (stamps) it took.
    left: Vec<Option<(f64, usize)>>,
    /// For each whole engine: when its message was at A2, and A2's at it.
    heard: Vec<(Option<f64>, Option<f64>)>,
    /// When each whole engine that was off came back.
    back: Vec<Option<f64>>,
    /// The same for the second device of `Run::second`.
    heard_second: (Option<f64>, Option<f64>),
    /// The notices stamped, and when the last one was.
    notices: (usize, f64),
    /// When the first notice was stamped, and the longest time after it in which none was.
    pause: Option<(f64, f64)>,
    /// The pull was over then. The places of the contacts whose beacon it didn't find: a lookup finds
    /// nothing now and then (`DhtTiming::miss_pct`), and each is read once only.
    pulled: Option<(f64, Vec<usize>)>,
    /// Of those, the ones A2 then wrote to, which has their beacon read again: their places, and when.
    asked: Vec<(usize, f64)>,
    /// The messages of a paced run.
    said: Vec<Said>,
    /// Those of `Run::late`.
    late: Vec<Late>,
}

impl Measured {
    /// When the first `n` places of `v` all had their time.
    fn by(v: &[Option<f64>], n: usize) -> Option<f64> {
        v.iter().take(n).copied().try_fold(0.0f64, |m, x| Some(m.max(x?)))
    }
    /// How many of the first `n` contacts had their keys after `secs`.
    fn with_keys(&self, n: usize, secs: f64) -> usize {
        self.keys.iter().take(n).flatten().filter(|t| **t <= secs).count()
    }
    fn print(&self, run: &Run) {
        let s = |x: Option<f64>| x.map_or("never".into(), |x| format!("{x:.1} s"));
        let n = self.keys.len();
        eprintln!("[m10] {}: {n} contacts, {} whole; cpu {:?}", run.tag, run.whole.len(), run.cpu);
        eprintln!("[m10]   its first relay {}", s(self.relay));
        eprintln!("[m10]   the backup {:.1} s; the keys of the first 32 {}, of all {}", self.backup, s(Self::by(&self.keys, 32)), s(Self::by(&self.keys, n)));
        let came: Vec<f64> = self.keys.iter().flatten().copied().collect();
        if came.len() < n {
            eprintln!("[m10]   WITHOUT KEYS: {} of {n}, {} of the first 32; the last of the others came after {:.1} s", n - came.len(), self.keys.iter().take(32).filter(|k| k.is_none()).count(), came.iter().copied().fold(0.0, f64::max));
        }
        for min in [2, 5, 10, 20, 40] {
            let t = f64::from(min) * 60.0;
            eprintln!("[m10]   keys after {min} min: {} of {n}, {} of the first 32", self.with_keys(n, t), self.with_keys(32, t));
        }
        if let Some((at, missed)) = &self.pulled {
            eprintln!("[m10]   the pull was over after {at:.1} s; without keys then: {} contacts, {} of the first 32: {missed:?}", missed.len(), missed.iter().filter(|p| **p < 32).count());
        }
        for (p, at) in &self.asked {
            eprintln!("[m10]   place {p}, not found, written to at {at:.1} s: its keys {} later", s(self.keys[*p].map(|k| k - at)));
        }
        for (((at, _), (to_a2, from_a2)), back) in run.whole.iter().zip(&self.heard).zip(&self.back) {
            let since = |x: &Option<f64>| s(x.map(|x| x - back.unwrap_or(0.0)));
            let how = back.map_or("on".into(), |b| format!("off, back at {b:.1} s; since then"));
            eprintln!("[m10]   whole at place {at}, {how}: its message at A2 {}, A2's at it {}", since(to_a2), since(from_a2));
        }
        if let Some(i) = run.second {
            eprintln!("[m10]   the second device of whole {i}: its message at A2 {}, A2's at it {}", s(self.heard_second.0), s(self.heard_second.1));
        }
        if run.send > 0 {
            let left: Vec<_> = self.left.iter().map(|x| x.map(|x| x.0)).collect();
            let stamps: usize = self.left.iter().flatten().map(|x| x.1).sum();
            eprintln!("[m10]   A2's first message left for a relay: the first 32 {}, the first {} {}; {stamps} stamps", s(Self::by(&left, 32)), run.send, s(Self::by(&left, run.send)));
        }
        for x in &self.said {
            let place = run.whole[x.whole].0;
            let (who, there) = if x.by_a2 { ("A2 to the contact", self.heard[x.whole].1) } else { ("the contact to A2", self.heard[x.whole].0) };
            let since = |t: Option<f64>| s(t.map(|t| t - x.at));
            let made = x.made.map_or("not seen".into(), |(t, n, stamps)| format!("{} later, {n} bundles, {stamps} stamps", s(Some(t - x.at))));
            eprintln!("[m10]   place {place}, {who}: written at {:.1} s, the other one's keys were there: {}; made {made}; there {} later", x.at, x.knew, since(there));
            if x.by_a2 && run.second == Some(x.whole) {
                eprintln!("[m10]     on the contact's second device {} later", since(self.heard_second.1));
            }
        }
        for Late { place, at, knew, made, notices } in &self.late {
            let made = made.map_or("never made".into(), |(t, n, stamps)| format!("all made {} later, {n} bundles, {stamps} stamps, {notices} notices meanwhile", s(Some(t - at))));
            eprintln!("[m10]   A2 to place {place}, no session: written at {at:.1} s, its keys were there: {knew}; {made}");
        }
        for (i, x) in self.left.iter().enumerate() {
            let at = run.whole.iter().position(|(p, _)| *p == i);
            let how = at.map_or("data, at a relay", |w| if run.whole[w].1 { "on, it has the message" } else { "off" });
            eprintln!("[m10]   to place {i} ({how}): its keys {}, A2's first message {}, {} stamps", s(self.keys[i]), s(x.map(|x| x.0)), x.map_or(0, |x| x.1));
        }
        eprintln!("[m10]   {} notices stamped, the last after {:.1} s", self.notices.0, self.notices.1);
        if let Some((first, longest)) = self.pause {
            eprintln!("[m10]   the first of them after {first:.1} s; the longest pause between two {longest:.1} s");
        }
    }
}

fn registered(e: &Event) -> bool {
    matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:"))
}

/// The texts that came at `n` since the last call.
fn came(n: &mut App) -> Vec<String> {
    std::iter::from_fn(|| n.rx.recv_timeout(Duration::from_millis(1))).filter_map(|e| if let Event::MessageReceived { item, .. } = e { Some(item.text) } else { None }).collect()
}

fn say(n: &App, conv: ConvId, text: String) {
    n.tx.send(Command::SendText { conv, text, reply_to: None, preview: None });
}

fn conv_with(id: &[u8; 32]) -> ConvId {
    let mut c = [0; 16];
    c.copy_from_slice(&hp_crypto::hash(id)[..16]);
    ConvId(c)
}

/// The ids of all bundles that relay `r` holds.
fn bundles_at(r: &App) -> std::collections::HashSet<Vec<u8>> {
    use hp_store::BucketKind::{Carried, Hold, Mailbox};
    r.peek(|s| [Hold, Mailbox, Carried].into_iter().flat_map(|k| s.relay().items(k).unwrap_or_default()).filter_map(|(_, _, b)| Some(hp_wire::Bundle::decode(b.get(7..)?).ok()?.bundle_id().to_vec())).collect())
}

/// A2's bundles that carry messages and setups, by contact: how many there are, and the ids of those that
/// have their stamp.
fn bundles_by_contact(s: &Store) -> std::collections::HashMap<Vec<u8>, (usize, Vec<Vec<u8>>)> {
    let mut out: std::collections::HashMap<Vec<u8>, (usize, Vec<Vec<u8>>)> = Default::default();
    let mut st = s.conn().prepare("SELECT to_account, bundle_id FROM outbox WHERE to_account IS NOT NULL AND kind IN (0, 1)").unwrap();
    for x in st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Option<Vec<u8>>>(1)?))).unwrap() {
        let (to, id) = x.unwrap();
        let e = out.entry(to).or_default();
        e.0 += 1;
        e.1.extend(id);
    }
    out
}

/// A restores its account on A2, while its contacts write to it and it writes to them.
fn restore(run: &Run) -> Measured {
    let world = World::new();
    let store = SimDhtStore::new(&world);
    // the setup is not measured; with the real times one relay would take minutes for its tags alone
    store.at_once(true);
    let hr = world.add_host(Ipv4Addr::new(203, 0, 113, 228), None);
    let nat = |last: u8| behind(&world, Mapping::EndpointIndependent, Filtering::AddressPortDependent, Ipv4Addr::new(192, 0, 2, last));
    let (ha, ha2) = (nat(81), nat(82));
    let rt = tokio::runtime::Runtime::new().unwrap();
    let _g = rt.enter();
    let (now, made) = (SystemClock.now_ms(), Instant::now());
    let contacts = data_contacts(run.data, now);
    let holders = rt.block_on(holders(&world, &store, &contacts, now));
    eprintln!("[m10] {} data contacts made in {:.1} s", run.data, made.elapsed().as_secs_f64());

    let mut r = App::start(&format!("{}-r", run.tag), &world, &store, hr, true, 9);
    let mut a = App::start(&format!("{}-a", run.tag), &world, &store, ha, false, 1);
    // a relay needs another one for its beacon (§6.3)
    let mut others: Vec<App> = (0..run.relays).map(|i| App::start(&format!("{}-r{i}", run.tag), &world, &store, world.add_host(Ipv4Addr::new(203, 0, 113, 200 + i as u8), None), true, 100 + i as u64)).collect();
    others.iter_mut().for_each(|o| accounts(&mut [o], &["R2"]));
    accounts(&mut [&mut r, &mut a], &["R", "A"]);
    a.wait(120, "A registered at an anchor", |e| matches!(e, Event::NetStage { stage } if stage.starts_with("Registered { ok:")).then_some(()));
    let join = |a: &mut App, peer: &mut App, name: &str| {
        a.log.clear();
        a.tx.send(Command::CreateInvite { reusable: false });
        let link = a.wait(30, "invite", |e| if let Event::InviteCreated { link, .. } = e { Some(link.clone()) } else { None });
        peer.tx.send(Command::OpenInvite { link });
        a.conv_named(120, name);
        peer.conv_named(60, "A")
    };
    join(&mut a, &mut r, "R");
    let mut whole = Vec::new();
    for i in 0..run.whole.len() {
        let mut w = App::start(&format!("{}-w{i}", run.tag), &world, &store, nat(90 + i as u8), false, 20 + i as u64);
        let name = format!("W{i}");
        accounts(&mut [&mut w], &[&name]);
        let conv = join(&mut a, &mut w, &name);
        whole.push((w, conv));
    }
    // linked by code, as a user does; A hears of it by the new manifest
    let mut second = run.second.map(|i| {
        let (e, conv) = &mut whole[i];
        let mut n = App::start(&format!("{}-w{i}n", run.tag), &world, &store, world.add_host(Ipv4Addr::new(203, 0, 113, 226), None), false, 60);
        n.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
        e.tx.send(Command::LinkDevice);
        let code = e.wait(30, "the code", |e| if let Event::LinkCode { code } = e { Some(code.clone()) } else { None });
        n.tx.send(Command::JoinWithCode { code, label: "second".into() });
        let digits = n.wait(60, "the digits", |e| if let Event::LinkDigits { digits } = e { Some(*digits) } else { None });
        e.tx.send(Command::ConfirmLink { digits, copy_history: false, auth: hp_node::api::Secret::new("any".into()) });
        n.wait(60, "the account offered", |e| matches!(e, Event::LinkAccount { .. }).then_some(()));
        n.tx.send(Command::ConfirmJoin { accept: true });
        n.wait(300, "the second device linked", |e| matches!(e, Event::LinkDone { device: None }).then_some(()));
        let w_id = n.peek(|s| hp_identity::Account::load(s).unwrap().account_id);
        a.until_store(180, "the second device at A", |s| (devices_of(s, &w_id).len() == 2).then_some(()));
        (n, *conv)
    });
    a.tx.send(Command::ShowPhrase { auth: hp_node::api::Secret::new("any".into()) });
    let words = a.wait(10, "the phrase", |e| if let Event::Phrase(p) = e { Some(p.clone()) } else { None });
    let keys = RecoveryKeys::derive(&words.with_words(hp_crypto::bip39::seed_from_mnemonic).expect("the phrase"));
    let id = |n: &App| n.peek(|s| hp_identity::Account::load(s).unwrap().account_id);
    let (a_id, r_id) = (id(&a), id(&r));
    // the backup's order: the whole engines at their places, the data contacts at the others, R last
    let mut data = contacts.iter();
    let mut order: Vec<[u8; 32]> = Vec::new();
    while order.len() < run.data + run.whole.len() {
        let at = order.len();
        order.push(match run.whole.iter().position(|(p, _)| *p == at) {
            Some(i) => id(&whole[i].0),
            None => data.next().expect("the whole engines' places are within the order").id,
        });
    }
    order.push(r_id);
    let saved = a.stop();
    saved.peek(|s| {
        contacts.iter().for_each(|c| c.add_to(s, now));
        for (i, id) in order.iter().enumerate() {
            s.conn().execute("UPDATE contact SET added_ms = ?1 WHERE account_id = ?2", hp_store::sql::params![(now - 1_000 * (1 + i as u64)) as i64, &id[..]]).unwrap();
        }
        // R is to be the mailbox: an account takes at most `MAILBOXES_MAX`, and among equals those with the
        // lower ids. So the user has excluded the others
        for (w, _) in &whole {
            s.conn().execute("INSERT OR IGNORE INTO mailbox_exclude (account_id) VALUES (?1)", [&id(w)[..]]).unwrap();
        }
        // the day to the next choice of mailboxes is over
        s.conn().execute("DELETE FROM settings WHERE key = 'mailbox_choice_ms'", []).unwrap();
    });
    let mut checks = Checks::default();
    rt.block_on(check_holders(&mut checks, &world, &store, &holders, &contacts, now));
    let mut a = App::reopen(saved);
    a.wait(60, "A started again", |e| matches!(e, Event::Started { .. }).then_some(()));
    let (n, manifests, secrets) = a.peek(|s| {
        let count = |q: &str| s.conn().query_row(q, [], |r| r.get::<_, i64>(0)).unwrap() as usize;
        (
            count("SELECT count(*) FROM contact WHERE provisional = 0"),
            count("SELECT count(*) FROM contact c JOIN manifest m USING (account_id)"),
            count("SELECT count(*) FROM contact WHERE reintro_secret_sealed IS NOT NULL"),
        )
    });
    checks.add("A's contacts, their manifests and secrets", [n, manifests, secrets] == [order.len(); 3], format!("{n}, {manifests} and {secrets} of {}", order.len()));
    // the only contact a stranger can reach is the one mailbox, whoever else is asked
    let mailboxes = |s: &mut Store| account::current_mailboxes(s).unwrap_or_default().iter().map(|m| (m.active, m.account_id == r_id)).collect::<Vec<_>>();
    let serves = until(&mut a, 300, |s| mailboxes(s).contains(&(true, true)).then_some(())).is_some();
    checks.add("R is A's mailbox", serves, format!("A's mailboxes as (active, R): {:?}", a.peek(mailboxes)));
    let week = || hp_identity::backup::week_of(SystemClock.now_ms());
    let mut last = None;
    let listed = until(&mut r, 300, |s| {
        let w = week();
        let (_, sealed) = held_backup(s, &keys, w, SystemClock.now_ms()).or_else(|| held_backup(s, &keys, w.saturating_sub(1), SystemClock.now_ms()))?;
        let blob = hp_wire::backup::AccountBackupV2::decode(&keys.open_v2(&a_id, &sealed)?).ok()?;
        last = Some((blob.contacts.len(), blob.left_out));
        (blob.contacts.len() == order.len()).then(|| blob.contacts.iter().map(|c| c.account_id).collect::<Vec<_>>())
    });
    checks.add("A's backup is at R, by the contacts' activity", listed.as_ref() == Some(&order), format!("the last one there has (contacts, left out) {last:?} of {}; all there, but in another order: {}", order.len(), listed.is_some_and(|l| l != order)));
    drop(a);
    let mut off: Vec<Option<Stopped>> = Vec::new();
    let mut on: Vec<Option<App>> = Vec::new();
    let convs: Vec<ConvId> = whole.iter().map(|(_, c)| *c).collect();
    // these are contacts of years: each is started again, so that none of them has A as somebody it has
    // just met (`Live::met`, for whom a message waits for A's own session)
    let again = |w: App| {
        let mut w = App::reopen(w.stop());
        w.wait(60, "a contact started again", |e| matches!(e, Event::Started { .. }).then_some(()));
        w
    };
    second = second.map(|(n, conv)| (again(n), conv));
    for ((w, _), (_, up)) in whole.into_iter().zip(&run.whole) {
        let (x, y) = if *up { (Some(again(w)), None) } else { (None, Some(w.stop())) };
        on.push(x);
        off.push(y);
    }

    let has_a = |s: &mut Store| -> bool {
        s.conn().query_row("SELECT count(*) FROM contact c JOIN manifest m USING (account_id) WHERE c.account_id = ?1 AND c.provisional = 0 AND c.reintro_secret_sealed IS NOT NULL", [&a_id[..]], |r| r.get::<_, i64>(0)).unwrap() == 1
    };
    let ready: Vec<bool> = on.iter().zip(&off).map(|(w, o)| w.as_ref().map(|w| w.peek(has_a)).or_else(|| o.as_ref().map(|o| o.peek(has_a))).unwrap_or(false)).collect();
    checks.add("each whole contact has A, its manifest and the secret", ready.iter().all(|x| *x), format!("{ready:?}"));
    if checks.done(run.setup_only) {
        return Measured::default();
    }

    // what each still holds for A goes again to A2, and its new message lies among it
    let holds = |s: &mut Store| -> Vec<(i64, i64, bool, i64)> {
        let mut st = s.conn().prepare("SELECT o.kind, coalesce(m.content_type, 0), o.to_device IS NOT NULL, count(*) FROM outbox o LEFT JOIN message m ON m.message_id = o.message_id AND m.conv_id = o.conv_id WHERE o.to_account = ?1 GROUP BY 1, 2, 3").unwrap();
        st.query_map([&a_id[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(|x| x.unwrap()).collect()
    };
    for (i, (w, o)) in on.iter().zip(&off).enumerate() {
        let v = w.as_ref().map(|w| w.peek(holds)).or_else(|| o.as_ref().map(|o| o.peek(holds)));
        eprintln!("[m10]   whole at place {} holds for A, before the restore, (kind, content type, to a device, bundles) {:?}", run.whole[i].0, v.unwrap_or_default());
    }

    // from here on as `HP_NETSIM_DHT` says
    store.at_once(false);
    let name = format!("{}-b", run.tag);
    let mut a2 = match run.cpu {
        Some(c) => App::start_on(&name, &world, &store, ha2, 4, c),
        None => App::start(&name, &world, &store, ha2, false, 4),
    };
    a2.wait(30, "started", |e| matches!(e, Event::Started { .. }).then_some(()));
    let t = Instant::now();
    let at = || Some(t.elapsed().as_secs_f64());
    a2.tx.send(Command::RestoreAccount { words, display_name: "A".into() });
    a2.wait(60, "account restored", |e| matches!(e, Event::AccountReady { .. }).then_some(()));
    a2.wait(300, "the backup", |e| matches!(e, Event::RestoreApplied { contacts, .. } if *contacts as usize == order.len()).then_some(()));
    let mut m = Measured { backup: t.elapsed().as_secs_f64(), keys: vec![None; order.len()], left: vec![None; run.send], heard: vec![(None, None); on.len()], back: vec![None; on.len()], ..Default::default() };
    m.relay = a2.log.iter().any(registered).then_some(m.backup);
    // the contacts that are on write at once: the pull is just beginning
    for (i, w) in on.iter().enumerate() {
        if let Some(w) = w.as_ref().filter(|_| !run.paced) {
            say(w, convs[i], format!("W{i} to A2"));
        }
    }
    if let Some((n, conv)) = second.as_ref().filter(|_| !run.paced) {
        say(n, *conv, "the second to A2".into());
    }
    let mut written = vec![false; order.len()];
    let mut end = Instant::now() + run.most;
    let mut minute = 0;
    let a2_device = a2.peek(|s| hp_identity::Account::load(s).unwrap().device.device_id);
    loop {
        // a run that is broken off has said how far it was
        let now_s = t.elapsed().as_secs();
        if now_s / 60 > minute {
            minute = now_s / 60;
            let n = m.keys.len();
            eprintln!("[m10] at {minute} min: keys of {} of {n} contacts, {} of the first 32; {} first messages gone; {} notices stamped", m.with_keys(n, f64::MAX), m.with_keys(32, f64::MAX), m.left.iter().flatten().count(), m.notices.0);
        }
        // whose devices and keys A2 has
        let ready: std::collections::HashSet<Vec<u8>> = a2.peek(|s| {
            let mut st = s.conn().prepare("SELECT DISTINCT m.account_id FROM manifest m JOIN prekey p USING (account_id)").unwrap();
            st.query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
        });
        for (i, id) in order.iter().enumerate() {
            if !ready.contains(&id[..]) {
                continue;
            }
            m.keys[i] = m.keys[i].or(at());
            let w = run.whole.iter().position(|(p, _)| *p == i);
            if !std::mem::replace(&mut written[i], true) && !run.paced && run.late.is_none() && (i < run.send || w.is_some()) {
                say(&a2, conv_with(id), w.map_or("A2 to all".into(), |w| format!("A2 to W{w}")));
            }
        }
        // the pull is over once each contact was read, whatever that brought. Those that weren't found are
        // read again when the user writes to them: four, and the whole ones, whose time is asked for
        if m.pulled.is_none() {
            let read: std::collections::HashSet<Vec<u8>> = a2.peek(|s| {
                let mut st = s.conn().prepare("SELECT account_id FROM beacon_read b WHERE NOT EXISTS (SELECT 1 FROM manifest m WHERE m.account_id = b.account_id)").unwrap();
                st.query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
            });
            if m.keys.iter().zip(&order).all(|(k, id)| k.is_some() || read.contains(&id[..])) {
                let t = t.elapsed().as_secs_f64();
                let missed: Vec<usize> = (0..order.len()).filter(|i| m.keys[*i].is_none()).collect();
                for (n, i) in missed.iter().enumerate() {
                    let w = run.whole.iter().position(|(p, _)| p == i);
                    if !run.paced && run.late.is_none() && (n < 4 || *i < run.send || w.is_some()) {
                        say(&a2, conv_with(&order[*i]), w.map_or("A2 to all".into(), |w| format!("A2 to W{w}")));
                        written[*i] = true;
                        eprintln!("[m10] at {t:.1} s A2 writes to place {i}, which wasn't found");
                        m.asked.push((*i, t));
                    }
                }
                m.pulled = Some((t, missed));
            }
        }
        if run.paced {
            let now = t.elapsed().as_secs_f64();
            let first = m.keys.iter().flatten().copied().fold(f64::INFINITY, f64::min);
            let mine = m.said.iter().filter(|x| x.by_a2).count();
            if mine < WRITES && now >= first + WRITES_EVERY * mine as f64 {
                let left = |w: &usize| run.whole[*w].0 < 32 && !m.said.iter().any(|x| x.by_a2 && x.whole == *w);
                let has = |w: &usize| m.keys[run.whole[*w].0].is_some();
                // one that can be written to, if there is one
                if let Some(w) = (0..on.len()).filter(left).find(has).or_else(|| (0..on.len()).find(left)) {
                    let knew = has(&w);
                    say(&a2, conv_with(&order[run.whole[w].0]), format!("A2 to W{w}"));
                    m.said.push(Said { by_a2: true, whole: w, at: now, knew, made: None });
                }
            }
            for (i, from) in WRITE_FIRST {
                if now >= from
                    && !m.said.iter().any(|x| !x.by_a2 && x.whole == i)
                    && let Some(w) = &on[i]
                {
                    let knew = w.peek(|s| devices_of(s, &a_id)).contains(&a2_device);
                    say(w, convs[i], format!("W{i} to A2"));
                    m.said.push(Said { by_a2: false, whole: i, at: now, knew, made: None });
                }
            }
            for x in m.said.iter_mut().filter(|x| x.made.is_none()) {
                let (all, made, stamps) = if x.by_a2 { a2.peek(|s| message_bundles(s, &order[run.whole[x.whole].0], None)) } else { on[x.whole].as_ref().map_or((0, 0, 0), |w| w.peek(|s| message_bundles(s, &a_id, Some(a2_device)))) };
                if all > 0 && made == all {
                    x.made = at().map(|t| (t, all, stamps));
                }
            }
        }
        if let Some((places, from)) = &run.late {
            let now = t.elapsed().as_secs_f64();
            if let Some(p) = places.get(m.late.len()).filter(|_| now >= from + WRITES_EVERY * m.late.len() as f64) {
                say(&a2, conv_with(&order[*p]), format!("A2 to place {p}"));
                m.late.push(Late { place: *p, at: now, knew: m.keys[*p].is_some(), made: None, notices: m.notices.0 });
            }
            for x in m.late.iter_mut().filter(|x| x.made.is_none()) {
                let (all, made, stamps) = a2.peek(|s| message_bundles(s, &order[x.place], None));
                if all > 0 && made == all {
                    x.made = at().map(|t| (t, all, stamps));
                    x.notices = m.notices.0 - x.notices;
                }
            }
        }
        let mut texts = Vec::new();
        while let Some(e) = a2.rx.recv_timeout(Duration::from_millis(1)) {
            if registered(&e) {
                m.relay = m.relay.or(at());
            }
            if let Event::MessageReceived { item, .. } = e {
                texts.push(item.text);
            }
        }
        for x in texts {
            if x == "the second to A2" {
                m.heard_second.0 = m.heard_second.0.or(at());
            }
            if let Some(i) = (0..on.len()).find(|i| x == format!("W{i} to A2")) {
                m.heard[i].0 = m.heard[i].0.or(at());
            }
        }
        for (i, w) in on.iter_mut().enumerate() {
            if let Some(w) = w && came(w).contains(&format!("A2 to W{i}")) {
                m.heard[i].1 = m.heard[i].1.or(at());
            }
        }
        if let (Some((n, _)), Some(i)) = (&mut second, run.second)
            && came(n).contains(&format!("A2 to W{i}"))
        {
            m.heard_second.1 = m.heard_second.1.or(at());
        }
        if m.left.iter().any(Option::is_none) {
            let held: std::collections::HashSet<_> = std::iter::once(&r).chain(&others).flat_map(bundles_at).collect();
            let now = at();
            a2.peek(|s| {
                let by = bundles_by_contact(s);
                for i in 0..run.send {
                    let (all, ids) = by.get(&order[i][..]).cloned().unwrap_or_default();
                    // a whole engine takes its bundles, and they go: its own numbers say when
                    let gone = run.whole.iter().position(|(p, _)| *p == i).and_then(|w| m.heard[w].1);
                    if m.left[i].is_none() && written[i] && (gone.is_some() || all > 0 && ids.len() == all && ids.iter().all(|b| held.contains(b))) {
                        m.left[i] = gone.or(now).map(|t| (t, all));
                    }
                }
            });
        }
        // the notices, and whether more come
        let (stamped, more): (i64, bool) = a2.peek(|s| {
            let left = !hp_identity::restore::restored_accounts(s).unwrap().is_empty();
            s.conn().query_row("SELECT count(bundle_id), count(*) > count(bundle_id) FROM outbox WHERE kind = 5", [], |r| Ok((r.get(0)?, r.get::<_, bool>(1)? || left))).unwrap()
        });
        if stamped as usize > m.notices.0 {
            let now = t.elapsed().as_secs_f64();
            m.pause = Some(m.pause.map_or((now, 0.0), |(first, longest)| (first, longest.max(now - m.notices.1))));
            m.notices = (stamped as usize, now);
        }
        let both = |h: &(Option<f64>, Option<f64>)| h.0.is_some() && h.1.is_some();
        let all_up = (second.is_none() || both(&m.heard_second)) && on.iter().zip(&m.heard).all(|(w, h)| w.is_none() || both(h));
        // one that wasn't found is read again until it is, written to or not
        let all_read = m.pulled.is_some() && m.keys.iter().all(Option::is_some);
        let all_up = if run.paced {
            let there = |x: &Said| if x.by_a2 { m.heard[x.whole].1.is_some() && (run.second != Some(x.whole) || m.heard_second.1.is_some()) } else { m.heard[x.whole].0.is_some() };
            m.said.len() == WRITES + WRITE_FIRST.len() && m.said.iter().all(there)
        } else {
            all_up
        };
        let late_made = run.late.as_ref().is_none_or(|(p, _)| m.late.len() == p.len() && m.late.iter().all(|x| x.made.is_some()));
        let done = late_made && all_read && m.left.iter().all(Option::is_some) && all_up && !more;
        if done || Instant::now() > end {
            // now the ones that were off, and once more round for them
            let Some(i) = off.iter().position(Option::is_some).filter(|_| done && run.late.is_none()) else {
                if !done {
                    let none = |v: Vec<bool>| v.into_iter().enumerate().filter(|(_, x)| !x).map(|(i, _)| i).collect::<Vec<_>>();
                    eprintln!("[m10] stopped; without keys {:?}, first message not at a relay {:?}, heard {:?} and {:?}, notices to come {more}", none(m.keys.iter().map(Option::is_some).collect()), none(m.left.iter().map(Option::is_some).collect()), m.heard, m.heard_second);
                }
                break;
            };
            let w = App::reopen(off[i].take().unwrap());
            say(&w, convs[i], format!("W{i} to A2"));
            on[i] = Some(w);
            m.back[i] = at();
            end = Instant::now() + run.most;
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    if run.send > 0 {
        a2.peek(|s| {
            for (i, id) in order.iter().take(run.send.min(4)).enumerate() {
                let mut st = s.conn().prepare("SELECT o.kind, coalesce(m.content_type, 0), count(*), count(DISTINCT o.to_device) FROM outbox o LEFT JOIN message m ON m.message_id = o.message_id AND m.conv_id = o.conv_id WHERE o.to_account = ?1 GROUP BY 1, 2").unwrap();
                let v: Vec<(i64, i64, i64, i64)> = st.query_map([&id[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(|x| x.unwrap()).collect();
                eprintln!("[m10]   place {i}: bundles by (kind, content type, number, devices) {v:?}");
            }
        });
    }
    m.print(run);
    // what came by the beacons is what each contact published
    a2.peek(|s| {
        for c in &contacts {
            assert!(account::load_manifest(s, &c.id).unwrap().is_none_or(|(x, _)| x.encode().unwrap() == c.manifest));
        }
    });
    m
}

/// The harness in small: the restored device takes every contact's devices and keys by its beacon, and
/// while it does, contacts write to it and it writes to them, the last one in the order too. One that was
/// off has its message when it is back, and both devices of one that has two have theirs.
#[test]
fn m10_the_restored_device_and_its_contacts_can_write_to_each_other() {
    let run = Run { tag: "m10-small".into(), data: 40, whole: vec![(1, true), (20, false), (42, true)], second: Some(0), relays: 1, send: 4, paced: false, late: None, cpu: None, setup_only: false, most: Duration::from_secs(180) };
    let m = restore(&run);
    assert!(m.keys.iter().all(Option::is_some), "the keys of every contact");
    assert!(m.heard.iter().all(|(a, b)| a.is_some() && b.is_some()), "every whole engine has written and been written to");
    assert!(m.heard_second.0.is_some() && m.heard_second.1.is_some(), "and so has the second device of one");
    assert!(m.left.iter().all(Option::is_some), "A2's first messages are at a relay");
}

/// What this machine mints on 4 threads, in tries per second: 60 stamps of 22 bits.
fn mint_rate() -> f64 {
    let (began, mut tries) = (Instant::now(), 0.0);
    for i in 0..60u8 {
        let nonce = hp_crypto::postage_mint_parallel(&[i; 16], hp_wire::consts::POSTAGE_BITS_MSG, 4).expect("a stamp");
        tries += u64::from_be_bytes(nonce) as f64 + 1.0;
    }
    tries / began.elapsed().as_secs_f64()
}

/// Whether a stamp takes as long after a pause as in one row with others. The model times each stamp here and
/// stretches that ([`SimCpu`]), and sleeps in between; [`mint_rate`] has no pauses.
#[test]
#[ignore = "a measurement, on a machine that does nothing else"]
fn m10_a_stamp_after_a_pause() {
    let mut nonces = 0u64;
    let mut run = |pause: f64, burst: bool| {
        let mut b = hp_crypto::PostageBurst::new(hp_wire::consts::POSTAGE_BITS_MSG, 4).expect("a burst");
        let (mut tries, mut spent, mut slept, mut asked) = (0.0, 0.0, 0.0, 0.0);
        for _ in 0..100 {
            nonces += 1;
            let id = hp_crypto::hash(&nonces.to_le_bytes());
            let id: [u8; 16] = std::array::from_fn(|i| id[i]);
            let t = Instant::now();
            let n = if burst { b.mint(&id, None) } else { hp_crypto::postage_mint_parallel(&id, hp_wire::consts::POSTAGE_BITS_MSG, 4).expect("a stamp") };
            let took = t.elapsed().as_secs_f64();
            (tries, spent) = (tries + u64::from_be_bytes(n) as f64 + 1.0, spent + took);
            let t = Instant::now();
            std::thread::sleep(Duration::from_secs_f64(took * pause));
            (slept, asked) = (slept + t.elapsed().as_secs_f64(), asked + took * pause);
        }
        (tries / spent / 1e6, tries / 100.0 / 1e6, slept / asked.max(1e-9))
    };
    for (what, burst) in [("one by one", false), ("a burst", true)] {
        for pause in [0.0, 15.0, 0.0, 15.0] {
            let (rate, tries, over) = run(pause, burst);
            eprintln!("[m10] {what}, a pause of {pause} times the stamp after each: {rate:.0} M tries/s, {tries:.2} M tries a stamp, slept {over:.3} times what was asked");
        }
    }
}

/// The rates of A2 (M10's row). The minting is that of the phone in tries per second, whatever machine
/// this runs on; the rest of the engine is slowed by a factor against the test PC.
///
/// Until 2026-12-31 the minting was slowed by a factor too, from what this machine mints when the test
/// begins. But it minted 175 M tries/s only for the first second or two, and 127 to 135 M from then on
/// (`m10_a_stamp_after_a_pause`), so each stamp took a third too long. Now it takes its tries by the rate: a
/// CPU that does nothing (`mint_slowdown` without end), and the whole rate as its helper's.
///
/// - `s24`, `s24-cpu`: 60.6 M tries/s on 4 threads, which §6.3's table counts with; the GPU at 705 M, the
///   lower end of what was measured on the S24 Ultra (`docs/spikes/gpu-mint.md`). The rest at 1.16 (M4
///   §15.14, the flagship's row).
/// - `2018-fast`, `2018-slow`: the row `sc9832e` of `old-phones-2018.tsv`, the slowest chip in the farm:
///   4 × 58.9 M tries/s by 10.52 and by 21.64. Estimates from published specs; no such phone was measured
///   (M4c report, A6).
fn profile(name: &str) -> Option<SimCpu> {
    let (slowdown, mints, gpu_mint_rate) = match name {
        "pc" => return None,
        "s24" => (1.16, 60.6e6, 705e6),
        "s24-cpu" => (1.16, 60.6e6, 0.0),
        "2018-fast" => (15.9, 22.4e6, 0.0),
        "2018-slow" => (15.9, 10.9e6, 0.0),
        _ => panic!("no such profile: {name}"),
    };
    eprintln!("[m10] this machine mints {:.0} M tries/s on 4 threads at first, {name} {:.1} M and {:.0} M on its GPU", mint_rate() / 1e6, mints / 1e6, gpu_mint_rate / 1e6);
    Some(SimCpu { mint_threads: 4, slowdown, mint_slowdown: 1e9, gpu_mint_rate: mints + gpu_mint_rate })
}

/// M5a §9.2 **M10**: the restore of an account with a full backup. Its 512 KiB (`BACKUP_V2_MAX`) don't hold
/// the 1 300 contacts of M10's row: one takes 415 B here (a name of 5 B, 1.5 devices), so about 1 260 fit,
/// and an account with more restores the most active of them. So it runs with 1 250 and the mailbox
/// (provisional, for orch). Clock 1 is asserted: within 10 min A2
/// has the keys of every contact and the messages of those that write to it, within 2 min the 32 most
/// active; the rest is reported. Set by `HP_M10_`:
/// - `PROFILE` (`pc`), see [`profile`]; `CONTACTS` (1250);
/// - `ONLINE`: `all`, `half` or `none` (the default) of the whole engines are on from the start. The data
///   contacts answer no handshake, so with `all` and `half` more notices are stamped than in reality;
/// - `SEND` (0): to how many contacts A2 writes at once, the most active first. With 0, the notices are by
///   themselves (clock 2);
/// - `PACED` (0): 1 for A2 writing as a user does, to the five whole engines among the 32 most active, one each
///   30 s from the first contact's keys on; two others write to the account by themselves after 60 s and
///   300 s, and nobody writes before. For `ONLINE=all` and `SEND=0`;
/// - `LATE` (0): from so many seconds on, A2 writes to five of the most active contacts, one each 30 s, with
///   whom it has no session: among the notices, if it is 330. For `ONLINE=none` and `SEND=0`;
/// - `MINUTES` (20): the longest it takes;
/// - and `HP_NETSIM_DHT=real`: from the phrase on, the DHT takes the times measured on the real one, and
///   7.5 % of its lookups find nothing (M4 §15.26). Without it, it answers at once. The setup always does;
/// - `SETUP_ONLY` (0): 1 for the setup and its checks alone, all of them reported. The clock starts only if
///   all are met.
///
/// `cargo test --release -p hp-netsim --test app -- --ignored --test-threads=1 --nocapture m10_restore_speed`
#[test]
#[ignore = "heavy: 1 250 contacts, on a machine that does nothing else; run as the comment above says"]
fn m10_restore_speed() {
    let var = |name: &str, or: &str| std::env::var(format!("HP_M10_{name}")).unwrap_or_else(|_| or.into());
    let num = |name: &str, or: usize| var(name, &or.to_string()).parse::<usize>().expect("a number");
    let (contacts, online) = (num("CONTACTS", 1_250), var("ONLINE", "none"));
    assert!(contacts >= 100, "the whole engines are spread over them");
    // five among the 32 most active, the others from there to the last
    let places = [1, 8, 16, 24, 31, contacts / 6, contacts / 3, contacts / 2, contacts * 4 / 5, contacts - 1];
    let on = |i: usize| match online.as_str() {
        "all" => true,
        "half" => i.is_multiple_of(2),
        "none" => false,
        o => panic!("HP_M10_ONLINE is {o}"),
    };
    let run = Run {
        tag: "m10".into(),
        data: contacts - places.len(),
        whole: places.iter().enumerate().map(|(i, p)| (*p, on(i))).collect(),
        second: (online != "none").then_some(0),
        // 155 holders have up to 60 tags each, at three relays, and a relay takes `LISTEN_TAGS_MAX`: 14 would
        // just do, if all were equally full
        relays: 2 + contacts / 80,
        send: num("SEND", 0).min(contacts),
        paced: num("PACED", 0) > 0,
        // data contacts among the most active, of one and of two devices
        late: Some(num("LATE", 0)).filter(|s| *s > 0).map(|s| (vec![0, 2, 3, 4, 5], s as f64)),
        cpu: profile(&var("PROFILE", "pc")),
        setup_only: num("SETUP_ONLY", 0) > 0,
        most: Duration::from_secs(60 * num("MINUTES", 20) as u64),
    };
    assert!(!run.paced || (online == "all" && run.send == 0), "a paced run has all whole engines on, and sends by itself");
    let dht = hp_netsim::dht::DhtTiming::from_env();
    eprintln!("[m10] profile {}, {online} online, the DHT {}", var("PROFILE", "pc"), dht.map_or("answers at once".into(), |t| format!("with {t:?}")));
    let m = restore(&run);
    if run.setup_only {
        return;
    }
    let within = |v: &[Option<f64>], n: usize, most: f64| Measured::by(v, n).is_some_and(|t| t <= most);
    assert!(within(&m.keys, 32, 120.0) && within(&m.keys, m.keys.len(), 600.0), "clock 1: the keys to write to every contact");
    // a paced run says for each message how long it took, and one with `LATE` ends before the others are back
    for ((at, up), (to_a2, _)) in run.whole.iter().zip(&m.heard).filter(|_| !run.paced && run.late.is_none()) {
        let most = if *at < 32 { 120.0 } else { 600.0 };
        assert!(to_a2.is_some_and(|t| !up || t <= most), "clock 1: the message of the contact at place {at}");
    }
}
