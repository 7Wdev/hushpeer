use super::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account::{self, Account};
use hp_identity::beacon::{seal_beacon, seal_object, SealedObject};
use hp_identity::manifest::build_manifest;
use hp_platform::{InMemoryVault, NoAuth};
use hp_wire::beacon::ManifestObject;
use hp_wire::{Endpoint, Manifest, PrekeyRecord};

const T0: u64 = 1_764_000_000_000;

/// An account, its manifests at rising versions, and the objects made of them.
struct World {
    account: [u8; 32],
    rng: TestRng,
    manifests: Vec<Manifest>,
    record: PrekeyRecord,
}

fn world(name: &str) -> World {
    let mut rng = TestRng::seeded(5);
    let dir = std::env::temp_dir().join(format!("hp-node-reader-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut vault = InMemoryVault::new(&mut rng);
    let (store, a) = Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, "W").unwrap();
    let aik = a.aik(&store, &mut vault, &mut NoAuth).unwrap().aik;
    let mut manifests = vec![account::load_manifest(&store, &a.account_id).unwrap().unwrap().0];
    for i in 0..2 {
        let b = build_manifest(&aik, manifests[0].devices.clone(), vec![], manifests[i].version, T0 / 1000, &mut rng).unwrap();
        manifests.push(Manifest::decode(&b).unwrap());
    }
    let record = PrekeyRecord::decode(&account::own_prekey_record(&store).unwrap()).unwrap();
    drop(store);
    let _ = std::fs::remove_dir_all(&dir);
    World { account: a.account_id, rng, manifests, record }
}

fn addr_key(i: u8) -> SecretKey32 {
    SecretKey32::from_bytes([i + 1; 32])
}

fn anchor(i: u8) -> Anchor {
    Anchor { endpoint: Endpoint::ipv4([192, 0, 2, i], 7), node_key: [i; 32] }
}

impl World {
    fn object(&mut self, i: usize) -> SealedObject {
        seal_object(&ManifestObject { manifest: self.manifests[i].clone(), prekeys: vec![self.record.clone()] }, &self.account, &mut self.rng).unwrap()
    }

    /// The beacon under key `k` that names `o`, the object of manifest `i`.
    fn beacon(&mut self, k: u8, i: usize, o: &SealedObject, anchors: &[u8]) -> Vec<u8> {
        let r = &o.object;
        let object = ObjectRef { object_key: SecretKey32::from_bytes(*r.object_key.expose_secret()), object_hash: r.object_hash, piece_count: r.piece_count };
        let b = AccountBeacon { manifest_version: self.manifests[i].version, object, anchors: anchors.iter().map(|a| anchor(*a)).collect() };
        seal_beacon(&b, &addr_key(k), 100 - u64::from(k), &mut self.rng).unwrap().to_vec()
    }

    fn request(&self, stored: Option<usize>, links: &[u64]) -> Request {
        let keys = (0..2).map(|k| Key { lookup: [k; 32], addr_key: addr_key(k), epoch: 100 - u64::from(k) }).collect();
        Request { account: self.account, keys, stored: stored.map(|i| (self.manifests[i].version, [0; 32])), skip: Vec::new(), links: links.to_vec(), early: false }
    }
}

fn pieces(o: &SealedObject) -> Vec<([u8; 8], Vec<u8>)> {
    (0u8..).zip(o.pieces().unwrap()).map(|(i, p)| (object_tag(&o.object.object_key, i), p.encode().unwrap())).collect()
}

/// Whom `out` asks, and for how many pieces.
fn asked(out: &[Out]) -> Vec<(Holder, usize)> {
    out.iter().filter_map(|o| if let Out::Ask { from, tags } = o { Some((*from, tags.len())) } else { None }).collect()
}

fn ended(out: Vec<Out>) -> Option<End> {
    out.into_iter().find_map(|o| if let Out::End(e) = o { Some(*e) } else { None })
}

/// `by` gives the whole of `o`.
fn give(r: &mut Reader, by: u8, o: &SealedObject, now: u64) -> Vec<Out> {
    let mut out = Vec::new();
    for (t, p) in pieces(o) {
        out.extend(r.piece(&[by; 32], &t, Some(&p), now));
    }
    out
}

fn start(r: &mut Reader, q: Request) -> u64 {
    match &r.read(q, T0)[..] {
        [Out::Read { ask, keys }] => {
            assert_eq!(keys.len(), 2);
            *ask
        }
        _ => panic!("a read"),
    }
}

/// The first answer is acted on, links before anchors; the read ends once the lookups have too, and
/// says what number each key had.
#[test]
fn the_first_beacon_is_fetched_at_once() {
    let mut w = world("first");
    let o = w.object(1);
    let (b, other) = (w.beacon(1, 1, &o, &[8, 9]), w.beacon(0, 1, &o, &[8]));
    let mut r = Reader::default();
    let q = w.request(Some(0), &[70]);
    let ask = start(&mut r, q);
    assert!(r.busy(&w.account));
    let out = r.item(ask, 1, 5, &b, T0 + 250);
    assert_eq!(asked(&out), [(Holder::Link(70), usize::from(o.object.piece_count))]);
    // the same object again, a value nobody can open, an answer to nothing
    assert!(r.item(ask, 0, 9, &other, T0 + 260).is_empty());
    assert!(r.item(ask, 0, 11, &[7; 552], T0 + 260).is_empty());
    assert!(r.item(ask + 1, 0, 99, &other, T0 + 260).is_empty());
    assert!(ended(give(&mut r, 1, &o, T0 + 300)).is_none(), "the lookups go on");
    let e = ended(r.end(ask, T0 + 900)).unwrap();
    assert_eq!((e.seqs, e.claims), (vec![Some(11), Some(5)], vec![Some(w.manifests[1].version); 2]));
    let got = e.object.unwrap();
    assert_eq!(got.checked.manifest.version, w.manifests[1].version);
    assert_eq!(got.object.object_hash, o.object.object_hash);
    assert!(!r.busy(&w.account));
}

/// A stale or a known beacon costs no fetch, and one that is not there none either.
#[test]
fn a_beacon_with_nothing_new_is_only_read() {
    let mut w = world("known");
    let (old, new) = (w.object(0), w.object(1));
    let (b_old, b_new) = (w.beacon(0, 0, &old, &[8]), w.beacon(1, 1, &new, &[8]));
    let mut r = Reader::default();
    let mut q = w.request(Some(1), &[70]);
    q.stored = Some((w.manifests[1].version, new.object.object_hash));
    let ask = start(&mut r, q);
    assert!(r.item(ask, 0, 1, &b_old, T0).is_empty());
    assert!(r.item(ask, 1, 1, &b_new, T0).is_empty());
    assert!(ended(r.end(ask, T0 + 1)).unwrap().object.is_none());
    // the same manifest in another object is one fetch: a record in it may be new
    let mut q = w.request(Some(1), &[70]);
    q.skip = vec![old.object.object_hash];
    let ask = start(&mut r, q);
    assert!(r.item(ask, 0, 1, &b_old, T0).is_empty());
    assert_eq!(asked(&r.item(ask, 1, 1, &b_new, T0)).len(), 1);
    // no end is heard: it has one all the same
    r.gone(70);
    assert_eq!(asked(&r.tick(T0 + 1, T0 + 1)).len(), 1, "the anchor's turn");
    assert!(ended(r.tick(T0 + READ_WAIT_MS, T0 + READ_WAIT_MS)).unwrap().object.is_none());
    assert_eq!(r.room(), REINTRO_PARALLEL);
}

/// Whoever has nothing, lies or is silent is followed by the next holder. All pieces come of one.
#[test]
fn a_holder_that_is_no_use_is_followed_by_the_next() {
    let mut w = world("holders");
    let (o, other) = (w.object(1), w.object(1));
    let b = w.beacon(0, 1, &o, &[8, 9, 10]);
    let mut r = Reader::default();
    let q = w.request(None, &[70]);
    let ask = start(&mut r, q);
    assert_eq!(asked(&r.item(ask, 0, 1, &b, T0)), [(Holder::Link(70), usize::from(o.object.piece_count))]);
    r.end(ask, T0);
    let (t, p) = pieces(&o).swap_remove(0);
    // the link has nothing
    assert_eq!(asked(&r.piece(&[1; 32], &t, None, T0 + 1))[0].0, Holder::Anchor(anchor(8)));
    // somebody else's answer doesn't count for the anchor
    assert!(r.piece(&[9; 32], &t, None, T0 + 2).is_empty());
    // the anchor gives pieces of the right shape and another object
    let lie: Vec<_> = pieces(&o).into_iter().zip(pieces(&other)).map(|((t, _), (_, p))| (t, p)).collect();
    let mut next = Vec::new();
    for (t, p) in lie {
        next.extend(asked(&r.piece(&[8; 32], &t, Some(&p), T0 + 3)));
    }
    assert_eq!(next.iter().map(|n| n.0).collect::<Vec<_>>(), [Holder::Anchor(anchor(9))]);
    // that one gives one piece and falls silent
    if o.object.piece_count > 1 {
        assert!(r.piece(&[9; 32], &t, Some(&p), T0 + 4).is_empty());
    }
    assert!(r.tick(T0 + 3 + HOLDER_WAIT_MS - 1, T0 + 3 + HOLDER_WAIT_MS - 1).is_empty());
    assert_eq!(asked(&r.tick(T0 + 3 + HOLDER_WAIT_MS, T0 + 3 + HOLDER_WAIT_MS))[0].0, Holder::Anchor(anchor(10)));
    let e = ended(give(&mut r, 10, &o, T0 + 20_000)).unwrap();
    assert!(e.object.is_some());
}

/// Nobody has it: the read ends without.
#[test]
fn a_read_ends_when_nobody_has_the_object() {
    let mut w = world("nobody");
    let o = w.object(1);
    let b = w.beacon(0, 1, &o, &[8]);
    let mut r = Reader::default();
    let q = w.request(None, &[]);
    let ask = start(&mut r, q);
    r.item(ask, 0, 1, &b, T0);
    r.end(ask, T0);
    let e = ended(r.piece(&[8; 32], &pieces(&o)[0].0, None, T0)).unwrap();
    assert!(e.object.is_none() && e.claims[0].is_some());
}

/// A newer manifest that a later answer names is fetched in place of the older one. Should nobody
/// have it, the older one is still better than none.
#[test]
fn the_newest_manifest_goes_first() {
    let mut w = world("newest");
    let (a, b) = (w.object(1), w.object(2));
    let (ba, bb) = (w.beacon(1, 1, &a, &[8]), w.beacon(0, 2, &b, &[9]));
    for lost in [false, true] {
        let mut r = Reader::default();
        let q = w.request(Some(0), &[]);
        let ask = start(&mut r, q);
        assert_eq!(asked(&r.item(ask, 1, 1, &ba, T0))[0].0, Holder::Anchor(anchor(8)));
        assert_eq!(asked(&r.item(ask, 0, 1, &bb, T0))[0].0, Holder::Anchor(anchor(9)));
        r.end(ask, T0);
        let out = if lost {
            assert_eq!(asked(&r.piece(&[9; 32], &pieces(&b)[0].0, None, T0))[0].0, Holder::Anchor(anchor(8)));
            give(&mut r, 8, &a, T0)
        } else {
            give(&mut r, 9, &b, T0)
        };
        // the older one is not fetched after the newer
        assert!(asked(&out).is_empty());
        assert_eq!(ended(out).unwrap().object.unwrap().checked.manifest.version, w.manifests[if lost { 1 } else { 2 }].version);
    }
}

/// An object that is the account's own fault (here a record with a broken signature) is given up at once: every
/// holder has the same.
#[test]
fn an_object_that_does_not_check_is_not_asked_of_others() {
    let mut w = world("bad");
    let mut late = w.record.clone();
    late.sig_dsk[10] ^= 1;
    let o = seal_object(&ManifestObject { manifest: w.manifests[1].clone(), prekeys: vec![late] }, &w.account, &mut w.rng).unwrap();
    let b = w.beacon(0, 1, &o, &[8, 9]);
    let mut r = Reader::default();
    let q = w.request(None, &[]);
    let ask = start(&mut r, q);
    r.item(ask, 0, 1, &b, T0);
    r.end(ask, T0);
    let out = give(&mut r, 8, &o, T0);
    assert!(asked(&out).is_empty());
    assert!(ended(out).unwrap().object.is_none());
}

/// A notice names the object itself: nothing is looked up.
#[test]
fn a_named_object_is_fetched_without_a_read() {
    let mut w = world("named");
    let o = w.object(1);
    let copy = |o: &SealedObject| ObjectRef { object_key: SecretKey32::from_bytes(*o.object.object_key.expose_secret()), object_hash: o.object.object_hash, piece_count: o.object.piece_count };
    let mut r = Reader::default();
    let mut q = w.request(Some(0), &[]);
    q.keys.clear();
    let out = r.fetch(q, w.manifests[1].version, copy(&o), vec![anchor(8)], T0);
    assert_eq!(asked(&out).len(), 1);
    assert!(ended(give(&mut r, 8, &o, T0)).unwrap().object.is_some());
    // an old one
    let mut q = w.request(Some(2), &[]);
    q.keys.clear();
    assert!(ended(r.fetch(q, w.manifests[1].version, copy(&o), vec![anchor(8)], T0)).unwrap().object.is_none());
}

/// An object that is wanted early is given out while the lookups go on, and its read makes room for
/// another one. A newer one that comes 3 s later is fetched and given out too; an older one is not.
#[test]
fn an_early_object_is_not_the_last_word() {
    let mut w = world("early");
    let (a, b) = (w.object(1), w.object(2));
    let (ba, bb, again) = (w.beacon(1, 1, &a, &[8]), w.beacon(0, 2, &b, &[9]), w.beacon(1, 1, &a, &[8]));
    let mut r = Reader::default();
    let mut q = w.request(None, &[]);
    q.early = true;
    let ask = start(&mut r, q);
    assert_eq!(r.room(), REINTRO_PARALLEL - 1);
    assert_eq!(asked(&r.item(ask, 1, 1, &ba, T0 + 250))[0].0, Holder::Anchor(anchor(8)));
    assert!(r.waits(&w.account));
    let e = ended(give(&mut r, 8, &a, T0 + 400)).expect("at once");
    assert_eq!((e.brought, e.object.unwrap().checked.manifest.version), (true, w.manifests[1].version));
    assert!(r.busy(&w.account) && !r.waits(&w.account));
    assert_eq!(r.room(), REINTRO_PARALLEL);
    assert!(r.item(ask, 1, 2, &again, T0 + 500).is_empty(), "the same object");
    assert_eq!(asked(&r.item(ask, 0, 1, &bb, T0 + 3_250))[0].0, Holder::Anchor(anchor(9)));
    let e = ended(give(&mut r, 9, &b, T0 + 3_400)).expect("the newer one");
    assert_eq!((e.object.unwrap().checked.manifest.version, r.busy(&w.account)), (w.manifests[2].version, true));
    let e = ended(r.end(ask, T0 + 5_000)).unwrap();
    assert!(e.brought && e.object.is_none(), "nothing new at its end");
    assert_eq!((e.seqs, r.busy(&w.account)), (vec![Some(1), Some(2)], false));
}

/// Reads that have given their object make room, but only so far.
#[test]
fn the_lookups_that_go_on_are_bounded() {
    let mut w = world("bounded");
    let o = w.object(1);
    let b = w.beacon(0, 1, &o, &[8]);
    let mut r = Reader::default();
    let mut started = 0;
    while r.room() > 0 {
        let mut q = w.request(None, &[]);
        q.early = true;
        let ask = start(&mut r, q);
        started += 1;
        assert!(started <= READS_MAX);
        r.item(ask, 0, 1, &b, T0);
        assert!(ended(give(&mut r, 8, &o, T0)).is_some());
    }
    assert_eq!(started, READS_MAX);
    let out = r.clear();
    assert_eq!(out, [[0; 32]; 0], "none of them has to be read anew");
}

/// An answer that lies in the engine's queue is no fault of who gave it: a holder's time, and that of the
/// lookups, is over only by what has been told here.
#[test]
fn a_busy_engine_blames_no_holder() {
    let mut w = world("busy");
    let o = w.object(1);
    let b = w.beacon(0, 1, &o, &[8, 9]);
    let mut r = Reader::default();
    let q = w.request(None, &[]);
    let ask = start(&mut r, q);
    assert_eq!(asked(&r.item(ask, 0, 1, &b, T0)).len(), 1);
    // half a minute of other work, and what came since its first second waits
    let now = T0 + 30_000;
    assert!(r.tick(now, T0 + 1_000).is_empty());
    assert!(ended(give(&mut r, 8, &o, now)).is_none(), "the lookups go on");
    assert!(ended(r.end(ask, now)).unwrap().object.is_some());
    // control: all has been told, and nothing came of the first holder
    let q = w.request(None, &[]);
    let ask = start(&mut r, q);
    r.item(ask, 0, 1, &b, T0);
    assert_eq!(asked(&r.tick(T0 + HOLDER_WAIT_MS, T0 + HOLDER_WAIT_MS))[0].0, Holder::Anchor(anchor(9)));
}
