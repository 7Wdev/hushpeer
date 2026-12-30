//! M1a §6.9 through the engine (orch, issue #1, 8005696475): a request in the name of a contact.
//! Real accounts, real requests, real sessions; the links and the router's network are not here.

mod cover;
mod reply;

use super::*;
use hp_wire::consts;
use hp_crypto::test_rng::TestRng;
use hp_crypto::{XWingPublicKey, XwhPublicKey, XwhSecretKey};
use hp_identity::invite::{build_request, InviteSecrets};
use hp_identity::keys::DeviceKeys;
use hp_identity::manifest::build_manifest;
use hp_identity::prekey::create_spk;
use crate::power::{Clock, SimulatedPower};
use hp_platform::{InMemoryVault, NoAuth};
use hp_session::setup::{self, SetupTo};
use hp_session::NoTrace;
use hp_wire::session::SetupMode;
use hp_wire::RequestBody;

const T0: u64 = 1_800_000_000_000;
const REPLY: [u8; 32] = [0x77; 32];
/// The link that brings the requests: E holds its binding values.
const LINK: u64 = 7;

struct At(u64);
impl Clock for At {
    fn now_ms(&self) -> u64 {
        self.0
    }
}

type Events = mpsc::UnboundedReceiver<Event>;

fn start(dir: &std::path::Path, vault: Box<dyn KeyVault + Send>, now: u64) -> (Engine, tokio::runtime::Runtime, Events) {
    let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
    let (me, _) = mpsc::unbounded_channel();
    let (ev, evr) = mpsc::unbounded_channel();
    let mut cfg = Config::new(dir.to_path_buf());
    cfg.discovery = false;
    let plat = Platform {
        vault,
        auth: Box::new(NoAuth),
        power: Arc::new(SimulatedPower::full()),
        lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
        clock: Arc::new(At(now)),
        rng: Box::new(TestRng::seeded(8)),
        net: Arc::new(crate::preview::OsNet),
        internet: Arc::new(hp_net::node::ProductionNet),
    };
    let mut e = Engine::new(cfg, plat, rt.handle().clone(), me, ev);
    e.open_existing().unwrap();
    (e, rt, evr)
}

/// An account with one device, and its session layer.
struct Peer {
    dir: std::path::PathBuf,
    store: Store,
    vault: InMemoryVault,
    acc: Account,
}

fn peer(name: &str, seed: u64) -> Peer {
    let dir = std::env::temp_dir().join(format!("hp-node-claim-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut rng = TestRng::seeded(seed);
    let mut vault = InMemoryVault::new(&mut rng);
    let (store, acc) = Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, name).unwrap();
    Peer { dir, store, vault, acc }
}

/// The engine E, with contact C (final: manifest, prekey record, address key set) if `contact`,
/// one message of C's in their conversation.
struct World {
    dir: std::path::PathBuf,
    c: Peer,
    eng: Option<Engine>,
    rt: Option<tokio::runtime::Runtime>,
    ev: Events,
    rng: TestRng,
    /// Envelopes that found no room: the router would keep their bundles and give them again
    /// (M1b §6.3), also over a restart.
    no_room: Vec<[u8; consts::ENVELOPE_LEN]>,
    tag: u64,
    now: u64,
    /// Bundles acknowledged.
    acks: usize,
}

impl Drop for World {
    fn drop(&mut self) {
        self.eng = None;
        self.rt = None;
        let _ = std::fs::remove_dir_all(&self.dir);
        let _ = std::fs::remove_dir_all(&self.c.dir);
    }
}

fn manifest_of(p: &Peer) -> Vec<u8> {
    account::load_manifest(&p.store, &p.acc.account_id).unwrap().unwrap().1
}

fn world(name: &str, contact: bool) -> World {
    let mut e = peer(&format!("{name}-e"), 1);
    let c = peer(&format!("{name}-c"), 2);
    let ca = c.acc.account_id;
    let mut rng = TestRng::seeded(3);
    if contact {
        account::accept_manifest(&mut e.store, &manifest_of(&c), Some(&ca), T0).unwrap();
        account::accept_prekey(&mut e.store, &ca, &account::own_prekey_record(&c.store).unwrap(), T0).unwrap();
        account::add_contact(&mut e.store, &ca, "Cee", &account::own_aks(&c.store, &c.acc).unwrap(), T0, &mut rng).unwrap();
    }
    let Peer { dir, store, vault, .. } = e;
    drop(store);
    let (eng, rt, ev) = start(&dir, Box::new(vault), T0 + 1000);
    let mut w = World { dir, c, eng: Some(eng), rt: Some(rt), ev, rng, no_room: Vec::new(), tag: 0, now: T0 + 1000, acks: 0 };
    let l = w.live();
    l.link_bind.insert(LINK, BindValues::of(&[LINK as u8; 32], true));
    l.link_node.insert(LINK, [9; 32]);
    w
}

impl World {
    fn live(&mut self) -> &mut Live {
        self.eng.as_mut().unwrap().live.as_mut().unwrap()
    }

    fn run(&mut self) {
        for _ in 0..3 {
            self.live().dirty = true;
            self.eng.as_mut().unwrap().commit_and_release();
            // as `commit_and_release` does with the router's
            if self.live().dev.take_made_room() {
                for e in std::mem::take(&mut self.no_room) {
                    self.envelope(&e);
                }
            }
        }
    }

    fn events(&mut self) -> Vec<Event> {
        std::iter::from_fn(|| self.ev.try_recv().ok()).collect()
    }

    /// The engine stops where it is and starts again.
    fn restart(&mut self) {
        let Engine { plat, live, .. } = self.eng.take().unwrap();
        drop(live);
        self.rt = None;
        let (eng, rt, ev) = start(&self.dir, plat.vault, self.now);
        (self.eng, self.rt, self.ev) = (Some(eng), Some(rt), ev);
    }

    fn count(&mut self, q: &str, p: &[u8]) -> i64 {
        self.live().store.conn().query_row(q, [p], |r| r.get(0)).unwrap()
    }

    /// The texts shown since the last call, and whether a claim was proven or refused.
    fn told(&mut self) -> (Vec<String>, Vec<bool>) {
        let (mut texts, mut claims) = (Vec::new(), Vec::new());
        for e in self.events() {
            match e {
                Event::MessageReceived { item, .. } => texts.push(item.text),
                Event::ClaimSettled { proven, .. } => claims.push(proven),
                _ => {}
            }
        }
        (texts, claims)
    }

    /// Envelopes for E come in on the link.
    fn deliver(&mut self, evs: &[SEv]) {
        for e in evs {
            if let SEv::Emit { envelope, .. } = e {
                self.envelope(envelope);
            }
        }
    }

    fn envelope(&mut self, envelope: &[u8; consts::ENVELOPE_LEN]) {
        let (tx, _rx) = mpsc::unbounded_channel();
        let now = self.now;
        self.tag += 1;
        let (tag, mut rng) = (self.tag, TestRng::seeded(self.tag));
        let l = self.live();
        l.deliver_link = Some(LINK);
        let got = l.dev.deliver(tag, envelope, now, &mut rng);
        let acks = got.iter().filter(|e| matches!(e, SEv::Ack { .. })).count();
        let full = got.iter().any(|e| matches!(e, SEv::Recv { tag: t, result: "HoldFull" } if *t == tag));
        l.session_events(got, &tx, now);
        l.deliver_link = None;
        self.acks += acks;
        if full {
            self.no_room.push(*envelope);
        }
    }

    /// What waits to go out, as an onlooker could tell it apart: for every row its size, whether
    /// it has a tag of its own and which, whom it is for (an account by whether it is one, a
    /// device as it is), its kind and its times.
    fn goes_out(&mut self) -> Vec<String> {
        let l = self.live();
        let mut st = l.store.conn().prepare("SELECT length(envelope), tag0, to_account IS NOT NULL, hex(to_device), kind, expiry_ms, created_ms, ack_secret_sealed IS NOT NULL FROM outbox ORDER BY out_id").unwrap();
        let n = st.column_count();
        let mut out: Vec<String> = st.query_map([], |r| Ok((0..n).map(|i| format!("{:?}", r.get_ref(i).unwrap())).collect::<Vec<_>>().join("|"))).unwrap().map(|r| r.unwrap()).collect();
        // the tags it is addressed by when it is built
        let mut st = l.store.conn().prepare("SELECT to_account, to_device FROM outbox WHERE tag0 IS NULL AND to_account IS NOT NULL ORDER BY out_id").unwrap();
        let to: Vec<(Vec<u8>, Option<Vec<u8>>)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|r| r.unwrap()).collect();
        for (a, d) in to {
            let d = d.map(|d| d.try_into().unwrap());
            out.push(format!("tag {:?}", l.address(&a.try_into().unwrap(), d, T0 + 1000)));
        }
        out
    }
}

/// A device that asks E to be its contact in the name of an account.
struct Asks {
    name: [u8; 32],
    keys: DeviceKeys,
    dev: Device,
    e: [u8; 32],
    /// Reaches E before the request does.
    early: Option<Vec<u8>>,
}

fn asks(w: &mut World, name: [u8; 32], keys: DeviceKeys, seed: u8) -> Asks {
    let spk = XwhSecretKey::from_seed(SecretBytes::from_array([seed; 32]));
    let dev = Device::new(name, keys.device_id, XWingSecretKey::from_seed(SecretBytes::from_array(*keys.dik.expose_seed())), 1, spk);
    let e = w.live().account.account_id;
    Asks { name, keys, dev, e, early: None }
}

impl Asks {
    /// The ids it has itself, which its binding values are made with.
    fn ids(&self) -> DevKey {
        (self.name, self.keys.device_id)
    }

    /// Opens an invite of E's of this kind and sends the request. On a reusable one E's user
    /// accepts it. Returns what the app was told of the claim.
    fn knock(&mut self, w: &mut World, kind: InviteKind) -> api::RequestClaim {
        let (now, mut rng) = (w.now, TestRng::seeded(500 + w.tag));
        w.tag += 1;
        let l = w.live();
        let (id, link) = account::create_invite(&mut l.store, &l.account, kind, InviteOptions::default(), now, &mut rng).unwrap();
        let ob = account::open_link_bundle(&link, &account::invite_bundle_sealed(&l.store, id).unwrap(), now).unwrap();
        let sec = InviteSecrets::derive(&SecretBytes::from_array(*link.seed.expose_secret()));
        let reusable = kind == InviteKind::Reusable;
        let body = RequestBody {
            requester_id: self.name,
            name: b"Cee".to_vec(),
            reply_key: REPLY,
            access_mac: None,
            tokens: if reusable { hp_identity::lanes::make_tokens(&[], &self.name, &link.account_id, &mut rng) } else { vec![] },
            word: link.word.map(|w| w.word),
        };
        let body: [u8; hp_wire::consts::REQUEST_BODY_LEN] = body.encode(link.kind).unwrap().try_into().unwrap();
        let spk = XwhPublicKey::from_bytes(&ob.bundle.prekey_pub).unwrap();
        let dik_b = XWingPublicKey::from_bytes(&ob.bundle.dik_pub).unwrap();
        let to = SetupTo { mode: SetupMode::Invite, peer_account: link.account_id, peer_device: ob.bundle.device_id, spk_id: ob.bundle.prekey_id, spk: &spk, dik_b: &dik_b, psk: Some(&sec.psk), body: Some(&body), number: 1, known: 0 };
        let (sess, bytes) = setup::initiate(&self.name, &self.keys.device_id, &self.keys.dik, &to, None, now, &mut rng, &mut NoTrace).unwrap();
        let (req, _) = build_request(link.kind, sec.invite_tag, if reusable { ob.bundle.min_work } else { 0 }, bytes).unwrap();
        self.dev.insert_session(sess);
        self.dev.known = vec![hp_session::Known { account: self.e, device_id: ob.bundle.device_id, dik_pub: dik_b, spk_id: ob.bundle.prekey_id, spk_pub: spk }];
        if let Some(text) = self.early.take() {
            let evs = self.says(w, ctype::TEXT, text);
            w.deliver(&evs);
            w.run();
        }
        w.live().identity.push(IdOp::Request(req, Some(LINK)));
        w.run();
        let mut told = api::RequestClaim::New;
        for e in w.events() {
            match e {
                Event::ContactRequest { id, claim, .. } => {
                    told = claim;
                    w.eng.as_mut().unwrap().command(1, Command::AnswerRequest { id, accept: true });
                }
                Event::UnprovenContact { claim, .. } => told = claim,
                _ => {}
            }
        }
        w.run();
        told
    }

    fn says(&mut self, w: &mut World, ct: u8, payload: Vec<u8>) -> Vec<SEv> {
        let e = self.e;
        let parents = self.dev.graphs.get(&e).map(|g| g.parents_for_new()).unwrap_or_default();
        let c = ContentObject { ctype: ct, sent_ms: w.now, parents, payload };
        self.dev.send_content(&e, &c, w.now, &mut w.rng).unwrap()
    }
}

/// Keys of a device that claims to be C's one, whose id every contact of C has.
fn impostor(w: &World, seed: u64) -> DeviceKeys {
    DeviceKeys { device_id: w.c.acc.device.device_id, ..DeviceKeys::generate(&mut TestRng::seeded(seed), &[]) }
}

/// The gap on `main`: what the requester wrote was shown as the contact's, its address key set took
/// the place of the contact's, and what the user wrote to the contact was sealed for it.
#[test]
fn who_asks_in_a_contacts_name_neither_writes_nor_reads_as_the_contact() {
    for kind in [InviteKind::SingleUse, InviteKind::Reusable] {
        let mut w = world("name", true);
        let (ca, cd) = (w.c.acc.account_id, w.c.acc.device.device_id);
        w.run();
        w.events();
        let set = account::current_aks(&w.live().store, &ca).unwrap().unwrap().tag_key;
        let k = impostor(&w, 40);
        let mut m = asks(&mut w, ca, k, 41);
        assert_eq!(m.knock(&mut w, kind), api::RequestClaim::Contradicted, "{kind:?}: the user is told");
        // all it can say: a text, an address key set of its own, typing, a prekey record
        let mut theirs = account::own_aks(&w.c.store, &w.c.acc).unwrap();
        theirs.aks_version += 5;
        theirs.tag_key = hp_wire::SecretKey32::from_bytes([0x66; 32]);
        for (ct, p) in [(ctype::TEXT, b"from Cee, honestly".to_vec()), (ctype::ADDRESS_KEY_SET, theirs.encode().unwrap().to_vec()), (ctype::PREKEY, vec![1; 40])] {
            let evs = m.says(&mut w, ct, p);
            w.deliver(&evs);
            assert!(w.live().sightings.is_empty(), "{kind:?}: nobody was seen here, for the mailbox score or an own device");
            w.run();
        }
        let typing = ContentObject { ctype: ctype::TYPING, sent_ms: w.now, parents: vec![], payload: vec![1] };
        // (a device waits for the first answer before it does; nothing makes an impostor wait)
        m.dev.sessions[0].status = hp_session::session::Status::Established;
        let evs = m.dev.send_ephemeral(&m.e, &typing, w.now, &mut w.rng).unwrap();
        assert!(!evs.is_empty(), "control: its typing goes out");
        w.deliver(&evs);
        assert!(w.live().typing_rx.is_empty(), "{kind:?}: nor that it types");
        assert_eq!(w.told(), (vec![], vec![]), "{kind:?}: nothing is shown");
        // nor after a stop
        w.restart();
        let evs = m.says(&mut w, ctype::TEXT, b"still Cee".to_vec());
        w.deliver(&evs);
        w.run();
        assert_eq!(w.told(), (vec![], vec![]), "{kind:?}: nothing is shown after a restart");
        assert_eq!(w.live().dev.held_contents(), 4, "{kind:?}: control: it came, and is kept");
        assert_eq!(w.count("SELECT count(*) FROM message WHERE sender_account_id = ?1", &ca), 0);
        assert_eq!(account::current_aks(&w.live().store, &ca).unwrap().unwrap().tag_key.expose_secret(), set.expose_secret(), "C's keys stay C's");
        assert!(w.live().dev.active_session(&ca, &cd).is_none(), "and no session with C is the impostor's");
        assert!(!w.live().bound.values().any(|k| k.0 == ca), "nor a link");
        // it shows C's real manifest, the only valid one it can have: refused, and all it said gone
        let real = manifest_of(&w.c);
        let evs = m.says(&mut w, ctype::MANIFEST, real);
        w.deliver(&evs);
        w.run();
        assert_eq!(w.live().dev.sessions.len(), 0, "{kind:?}");
        assert_eq!((w.live().dev.held_contents(), w.live().dev.unproven().len()), (0, 0));
        for t in ["session", "held_content", "pending_content"] {
            assert_eq!(w.count(&format!("SELECT count(*) FROM {t} WHERE length(?1) > 0"), &[1]), 0, "{t}");
        }
        assert_eq!(w.count("SELECT count(*) FROM contact WHERE length(?1) > 0", &[1]), 1, "C alone");
        assert_eq!(w.told(), (vec![], vec![false]), "{kind:?}: the user is told that the claim was false");
        w.restart();
        w.run();
        assert_eq!(w.live().dev.sessions.len(), 0, "nor after a restart");
    }
}

/// What goes out, the tags listened on, the links bound, the bundles acknowledged.
type Seen = (Vec<String>, Vec<[u8; 8]>, usize, usize);

/// Nobody can find out with an invite who is a contact of E (orch, 8005696475, point 1): a claim
/// that the manifest here contradicts, one it knows nothing of, and one to an account that is no
/// contact get the same rows out, of the same sizes, for the same tags and times, and the same is
/// listened on, until the manifest.
#[test]
fn what_goes_out_does_not_tell_whether_the_claimed_account_is_a_contact() {
    for (kind, stops) in [(InviteKind::SingleUse, false), (InviteKind::Reusable, false), (InviteKind::SingleUse, true), (InviteKind::Reusable, true)] {
        let mut seen: Vec<Seen> = Vec::new();
        for (contact, same_device) in [(false, true), (true, true), (true, false)] {
            let mut w = world("same", contact);
            w.run();
            let before = w.goes_out();
            assert!(before.is_empty(), "{before:?}");
            let mut keys = impostor(&w, 40);
            if !same_device {
                keys.device_id = [0x3C; 16];
            }
            let ca = w.c.acc.account_id;
            let mut m = asks(&mut w, ca, keys, 41);
            m.knock(&mut w, kind);
            if stops {
                // a start settles what the manifests here prove; it tells nothing of the rest
                w.restart();
                let l = w.live();
                l.link_bind.insert(LINK, BindValues::of(&[LINK as u8; 32], true));
                l.link_node.insert(LINK, [9; 32]);
            }
            // its answer to E's binding, a text, a long one, typing, its keys
            let bind = BindValues::of(&[LINK as u8; 32], false).payload(&m.ids());
            for (ct, p) in [(ctype::LINK_BINDING, bind), (ctype::TEXT, b"hello".to_vec()), (ctype::TEXT, vec![b'x'; 3000]), (ctype::PREKEY, vec![1; 40])] {
                let evs = m.says(&mut w, ct, p);
                w.deliver(&evs);
                assert!(w.live().sightings.is_empty(), "a link or a message of an unproven contact is no sighting");
                w.run();
            }
            let mut out = w.goes_out();
            for r in &mut out {
                // the claimed device's id is the claim's own, known to who made it
                let id = format!("{:?}", m.keys.device_id.iter().flat_map(|b| format!("{b:02X}").into_bytes()).collect::<Vec<u8>>());
                *r = r.replace(&id, "device");
            }
            assert!(out.len() >= 2, "the acknowledgement and the binding: {out:?}");
            let l = w.live();
            let mut tags = l.router.own_listen_tags();
            tags.sort();
            let bound = l.bound.len();
            seen.push((out, tags, bound, w.acks));
            // the manifest it claims to have, read but not yet judged, and then refused: no receipt
            // says which of the three it was (M1a §5.4)
            let manifest = manifest_of(&w.c);
            let evs = m.says(&mut w, ctype::MANIFEST, manifest);
            w.deliver(&evs);
            let later = w.now + 60_000;
            assert_eq!(w.live().receipts.len(), 1, "control: read");
            assert!(w.live().due_receipts(later).is_empty(), "none before the claim is settled");
            w.run();
            assert!(w.live().receipts.is_empty(), "nor for a refused one");
        }
        assert_eq!(seen[0].2, 1, "control: the link is bound to the unproven device, as in any first contact");
        assert!(seen[0].3 >= 4, "control: what it sent is acknowledged ({})", seen[0].3);
        assert_eq!(seen[1], seen[0], "{kind:?}, stops {stops}: a claim that is contradicted here");
        assert_eq!(seen[2], seen[0], "{kind:?}, stops {stops}: one to a contact's unknown device");
    }
}

/// C restored its account on a new device, which E's manifest of C does not list, and comes with a
/// new invite. Its text overtakes its manifest, and E's app may stop at any point. C stays one
/// contact, and gets E's identity under the reply tag its request named, since the new device may
/// not have C's former address keys.
#[test]
fn a_contact_that_comes_with_a_new_device_is_the_same_contact() {
    for kind in [InviteKind::SingleUse, InviteKind::Reusable] {
        // where the app stops: nowhere, after each step, or right after the transaction that proves
        // the claim, before anything of it is given out or sent
        for (stop, set_first) in [(0, true), (1, true), (2, true), (0, false), (1, false), (2, false)] {
            let restarts = stop > 0;
            let mut w = world("new", true);
            let ca = w.c.acc.account_id;
            let mut rng = TestRng::seeded(60);
            let aik = w.c.acc.aik(&w.c.store, &mut w.c.vault, &mut NoAuth).unwrap();
            let fresh = || DeviceKeys::generate(&mut TestRng::seeded(61), &[]);
            let (rec, _) = create_spk(&fresh().dsk, fresh().device_id, 1, w.now / 1000, &mut rng).unwrap();
            let entry = Account { account_id: ca, aik_pub: aik.aik_pub.clone(), device: fresh(), display_name: String::new() }.device_entry(2);
            let old = account::load_manifest(&w.c.store, &ca).unwrap().unwrap().0;
            let m2 = build_manifest(&aik.aik, vec![w.c.acc.device_entry(1), entry], vec![], old.version, 2, &mut rng).unwrap();
            w.run();
            w.events();
            let nd = fresh().device_id;
            let mut n = asks(&mut w, ca, fresh(), 62);
            assert_eq!(n.knock(&mut w, kind), api::RequestClaim::Contact);
            let mut set = account::own_aks(&w.c.store, &w.c.acc).unwrap();
            set.aks_version += 1;
            set.tag_key = hp_wire::SecretKey32::from_bytes([0x44; 32]);
            let value = BindValues::of(&[LINK as u8; 32], false).payload(&n.ids());
            let bind = n.says(&mut w, ctype::LINK_BINDING, value);
            let manifest = n.says(&mut w, ctype::MANIFEST, m2.clone());
            let prekey = n.says(&mut w, ctype::PREKEY, rec.to_vec());
            let aks = n.says(&mut w, ctype::ADDRESS_KEY_SET, set.encode().unwrap().to_vec());
            let first = n.says(&mut w, ctype::TEXT, b"it's me".to_vec());
            let long = n.says(&mut w, ctype::TEXT, vec![b'y'; 3000]);
            let (early, late) = if set_first { (vec![bind, long, first, aks, prekey], vec![]) } else { (vec![bind, long, first, prekey], vec![aks]) };
            for evs in early {
                w.deliver(&evs);
                w.run();
                if stop == 1 {
                    w.restart();
                }
            }
            assert_eq!(w.told(), (vec![], vec![]), "nothing before the manifest");
            assert_eq!(w.live().dev.held_contents(), 3 + usize::from(set_first), "kept, restarts: {restarts}");
            w.deliver(&manifest);
            if stop == 2 {
                w.live().dirty = true;
                w.eng.as_mut().unwrap().commit_and_release();
                assert_eq!(w.count("SELECT count(*) FROM session WHERE peer_account_id = ?1", &ca), 1, "proven");
                assert_eq!(w.count("SELECT count(*) FROM message WHERE sender_account_id = ?1", &ca), 0, "and nothing given out");
                assert_eq!(w.count("SELECT count(*) FROM outbox WHERE to_account = ?1", &ca), 1, "but the binding");
            } else {
                w.run();
            }
            if restarts {
                w.restart();
                w.run();
            }
            let ctx = format!("{kind:?}, stop {stop}, key set first {set_first}");
            let texts = w.count("SELECT count(*) FROM message WHERE content_type = 1 AND sender_account_id = ?1", &ca);
            assert_eq!(texts, 2, "{ctx}: both texts are C's");
            if !restarts {
                let (texts, claims) = w.told();
                assert_eq!((texts.len(), claims), (2, vec![true]), "{ctx}");
                assert_eq!(w.live().bound.get(&LINK), Some(&(ca, nd)), "{ctx}: the link is its device's");
                // its manifest too, which came before the claim was proven, has its receipt (M1a §5.4)
                let (l, later) = (w.live(), T0 + 60_000);
                assert_eq!(l.due_receipts(later).iter().map(|r| (r.0, r.1.len())).collect::<Vec<_>>(), vec![(ca, 4 + usize::from(set_first))], "{ctx}");
            }
            assert_eq!(w.count("SELECT count(*) FROM contact WHERE length(?1) > 0", &[1]), 1, "{ctx}: one contact");
            assert_eq!(account::load_manifest(&w.live().store, &ca).unwrap().unwrap().1, m2);
            assert_eq!(w.count("SELECT count(*) FROM prekey WHERE account_id = ?1", &ca), 2, "{ctx}: its record too");
            assert!(w.live().dev.active_session(&ca, &nd).is_some());
            // E's identity went to the new device, under the tag its request named, since it may not
            // have C's former keys
            if restarts {
                // by the marks, at the engine's next upkeep
                let (now, mut rng) = (w.now, TestRng::seeded(9));
                w.live().forward_step(now, &mut rng);
                w.run();
            }
            let reply = w.count("SELECT count(*) FROM outbox WHERE to_account = ?1 AND to_device IS NOT NULL AND tag0 IS NOT NULL", &ca);
            assert!(reply >= 3 || (set_first && stop == 2), "{ctx}: {reply}");
            for evs in late {
                w.deliver(&evs);
                w.run();
            }
            assert_eq!(account::current_aks(&w.live().store, &ca).unwrap().unwrap().tag_key.expose_secret(), &[0x44; 32], "{ctx}: and its set, the newer one");
            let rows: Vec<Vec<u8>> = {
                let l = w.live();
                let mut st = l.store.conn().prepare("SELECT envelope FROM outbox WHERE to_account IS NULL OR to_account = ?1 ORDER BY out_id").unwrap();
                st.query_map([&ca[..]], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
            };
            let mut got = BTreeSet::new();
            for r in rows {
                w.tag += 1;
                for e in n.dev.deliver(w.tag, &r, w.now, &mut rng) {
                    if let SEv::Msg { content, .. } = e {
                        got.insert(ContentObject::decode(&content).unwrap().ctype);
                    }
                }
            }
            for ct in [ctype::MANIFEST, ctype::PREKEY, ctype::ADDRESS_KEY_SET] {
                assert!(got.contains(&ct), "{ctx}: type {ct:#04x} of {got:?}");
            }
            // and they write to each other
            let e = n.e;
            let to_c = ContentObject { ctype: ctype::TEXT, sent_ms: w.now, parents: vec![], payload: b"welcome back".to_vec() };
            let evs = { let (now, l) = (w.now, w.eng.as_mut().unwrap().live.as_mut().unwrap()); l.dev.send_content(&ca, &to_c, now, &mut rng).unwrap() };
            let mut read = false;
            for ev in &evs {
                if let SEv::Emit { envelope, to: Some(t) } = ev
                    && t.device == nd
                {
                    w.tag += 1;
                    read |= n.dev.deliver(w.tag, envelope, w.now, &mut rng).iter().any(|x| matches!(x, SEv::Msg { conv, content, .. } if *conv == e && content.ends_with(b"welcome back")));
                }
            }
            assert!(read, "{ctx}");
        }
    }
}

/// What finds no room to be kept is not acknowledged, and nothing of it is lost: it is there after
/// the proof, in number and in bytes, also over a restart.
#[test]
fn what_finds_no_room_waits_and_is_there_after_the_proof() {
    for (n, len) in [(consts::UNPROVEN_HELD_MAX as usize + 6, 20), (6, 60_000)] {
        for restarts in [false, true] {
            let ctx = format!("{n} of {len} bytes, restarts {restarts}");
            let mut w = world("room", false);
            let ca = w.c.acc.account_id;
            w.run();
            let keys = copy_keys(&w.c.acc.device);
            let mut c = asks(&mut w, ca, keys, 41);
            c.knock(&mut w, InviteKind::SingleUse);
            for i in 0..n {
                let evs = c.says(&mut w, ctype::TEXT, vec![b'a' + (i % 26) as u8; len]);
                w.deliver(&evs);
                w.run();
            }
            let held = w.live().dev.held_contents();
            let most = if len == 20 { consts::UNPROVEN_HELD_MAX as usize } else { consts::UNPROVEN_HELD_BYTES as usize / len };
            assert_eq!(held, most, "{ctx}");
            assert_eq!(w.told().0.len(), 0);
            if restarts {
                w.restart();
            }
            let real = manifest_of(&w.c);
            let evs = c.says(&mut w, ctype::MANIFEST, real);
            w.deliver(&evs);
            w.run();
            assert_eq!(w.told().0.len(), n, "{ctx}: all of it, once");
            assert_eq!(w.live().dev.held_contents(), 0);
            assert_eq!(w.count("SELECT count(*) FROM held_content WHERE length(?1) > 0", &[1]), 0);
        }
    }
}

/// A first message that overtakes its request (M4 §15.21) opens with the session that the request
/// makes: it is kept until the proof as the later ones are, also when a stop cut the acceptance
/// off from its acknowledgement and the next start gives the session its contact (M5a §7.7).
#[test]
fn a_message_that_overtakes_its_request_waits_for_the_proof_too() {
    for (kind, stops) in [(InviteKind::SingleUse, false), (InviteKind::Reusable, false), (InviteKind::SingleUse, true)] {
        let mut w = world("early", false);
        let ca = w.c.acc.account_id;
        w.run();
        let keys = copy_keys(&w.c.acc.device);
        let mut c = asks(&mut w, ca, keys, 41);
        c.early = Some(b"first".to_vec());
        c.knock(&mut w, kind);
        if stops {
            w.restart();
            w.run();
        }
        assert_eq!((w.told().0, w.live().dev.held_contents()), (vec![], 1), "{kind:?}, stops {stops}");
        let real = manifest_of(&w.c);
        let evs = c.says(&mut w, ctype::MANIFEST, real);
        w.deliver(&evs);
        w.run();
        assert_eq!(w.told().0, vec!["first".to_string()], "{kind:?}, stops {stops}");
    }
}

/// Orch, 8005889815, points 5 and 6: the block of the claimed account ends every claim to it, and
/// of two claims a manifest proves its own only, while the other goes on to its own end. What isn't
/// kept content does nothing meanwhile.
#[test]
fn claims_to_one_account_end_one_by_one_or_all_with_its_block() {
    for blocks in [false, true] {
        let mut w = world("two", true);
        let ca = w.c.acc.account_id;
        w.run();
        w.events();
        let keys = impostor(&w, 40);
        let mut m = asks(&mut w, ca, keys, 41);
        assert_eq!(m.knock(&mut w, InviteKind::Reusable), api::RequestClaim::Contradicted);
        let keys = copy_keys(&w.c.acc.device);
        let mut c = asks(&mut w, ca, keys, 42);
        assert_eq!(c.knock(&mut w, InviteKind::SingleUse), api::RequestClaim::Contact);
        for a in [&mut m, &mut c] {
            let evs = a.says(&mut w, ctype::TEXT, b"hi".to_vec());
            w.deliver(&evs);
            let e = a.e;
            let evs = a.dev.send_ephemeral(&e, &typing(w.now), w.now, &mut w.rng).unwrap();
            w.deliver(&evs);
            w.run();
        }
        assert!(w.events().is_empty(), "nothing shows, no text and no typing");
        assert_eq!((w.live().dev.unproven().len(), w.live().dev.held_contents()), (2, 2));
        if blocks {
            w.eng.as_mut().unwrap().command(1, Command::Block { conv: ConvId(conv_of(&ca)) });
            w.eng.as_mut().unwrap().refresh_contacts();
            w.run();
            assert_eq!(w.told(), (vec![], vec![false, false]));
            assert_eq!((w.live().dev.unproven().len(), w.live().dev.held_contents(), w.live().dev.sessions.len()), (0, 0, 0));
            assert_eq!(w.count("SELECT count(*) FROM contact WHERE length(?1) > 0", &[1]), 0);
            w.restart();
            assert_eq!((w.live().dev.unproven().len(), w.live().dev.sessions.len()), (0, 0));
        } else {
            let real = manifest_of(&w.c);
            let evs = c.says(&mut w, ctype::MANIFEST, real);
            w.deliver(&evs);
            w.run();
            assert_eq!(w.told(), (vec!["hi".to_string()], vec![true]));
            assert_eq!((w.live().dev.unproven().len(), w.live().dev.held_contents(), w.live().dev.sessions.len()), (1, 1, 2));
            // the other one ends with the manifest it brings itself
            let real = manifest_of(&w.c);
            let evs = m.says(&mut w, ctype::MANIFEST, real);
            w.deliver(&evs);
            w.run();
            assert_eq!(w.told(), (vec![], vec![false]));
            assert_eq!((w.live().dev.unproven().len(), w.live().dev.held_contents(), w.live().dev.sessions.len()), (0, 0, 1));
        }
    }
}

fn typing(now: u64) -> ContentObject {
    ContentObject { ctype: ctype::TYPING, sent_ms: now, parents: vec![], payload: vec![1] }
}

/// A stop between the manifest and the claims it settles (each has its own transaction): the claim
/// is settled at the start, and what waited is given out then.
#[test]
fn a_claim_is_settled_after_a_stop_too() {
    let mut w = world("stop", true);
    let ca = w.c.acc.account_id;
    w.run();
    let mut n = {
        let k = copy_keys(&w.c.acc.device);
        asks(&mut w, ca, k, 62)
    };
    // C's one device, listed here already: only its own manifest, or any, is awaited
    assert_eq!(n.knock(&mut w, InviteKind::SingleUse), api::RequestClaim::Contact);
    let evs = n.says(&mut w, ctype::TEXT, b"hi".to_vec());
    w.deliver(&evs);
    w.run();
    assert_eq!((w.told(), w.live().dev.held_contents()), ((vec![], vec![]), 1));
    w.restart();
    w.run();
    let (texts, claims) = w.told();
    assert_eq!((texts.len(), claims), (1, vec![true]));
    assert_eq!(w.live().dev.held_contents(), 0);
    assert_eq!(w.count("SELECT count(*) FROM message WHERE content_type = 1 AND sender_account_id = ?1", &ca), 1);
    assert_eq!(w.count("SELECT count(*) FROM held_content WHERE length(?1) > 0", &[1]), 0);
    assert!(w.live().dev.unproven().is_empty());
}

/// C lost its phone and restored its account on a new one: the manifest that proves the claim also
/// revokes the lost device. That device is gone here as by any manifest of C's: its session, what
/// it writes, and what is queued for it; and what no device of C's acknowledged goes to the new one.
#[test]
fn a_manifest_that_proves_a_claim_revokes_as_any_other() {
    // the manifest comes in the claim's session alone, or another way before it: after the request,
    // or before that
    for (elsewhere, restart) in [(0, false), (0, true), (1, false), (1, true), (2, false), (2, true)] {
        let mut w = world("lost", true);
        let (ca, cd) = (w.c.acc.account_id, w.c.acc.device.device_id);
        let mut rng = TestRng::seeded(60);
        let aik = w.c.acc.aik(&w.c.store, &mut w.c.vault, &mut NoAuth).unwrap();
        let fresh = || DeviceKeys::generate(&mut TestRng::seeded(61), &[]);
        let entry = Account { account_id: ca, aik_pub: aik.aik_pub.clone(), device: fresh(), display_name: String::new() }.device_entry(2);
        let old = account::load_manifest(&w.c.store, &ca).unwrap().unwrap().0;
        let m2 = build_manifest(&aik.aik, vec![entry], vec![cd], old.version, 2, &mut rng).unwrap();
        w.run();
        let e = w.live().account.account_id;
        let mut to_e = w.live().dev.known.iter().find(|k| k.account == e).cloned().unwrap();
        let rec = hp_wire::PrekeyRecord::decode(&account::own_prekey_record(&w.live().store).unwrap()).unwrap();
        (to_e.spk_id, to_e.spk_pub) = (rec.spk_id, XwhPublicKey::from_bytes(&rec.spk_pub).unwrap());
        // C's lost phone and E have a session, and E wrote to it: no answer
        let keys = copy_keys(&w.c.acc.device);
        let mut lost = asks(&mut w, ca, keys, 70);
        let evs = lost.dev.setup(&to_e, None, w.now, &mut rng).unwrap();
        lost.dev.known = vec![to_e];
        w.deliver(&evs);
        let evs = lost.says(&mut w, ctype::TEXT, b"before".to_vec());
        w.deliver(&evs);
        w.run();
        assert_eq!(w.told().0, ["before"]);
        let (now, l) = (w.now, w.live());
        let asked = l.send_obj(&ca, ctype::TEXT, b"are you there?".to_vec(), now, &mut rng).unwrap();
        w.run();
        assert!(w.count("SELECT count(*) FROM outbox WHERE to_account = ?1", &ca) > 0, "control: queued for the lost phone");
        let nd = fresh().device_id;
        let mut n = asks(&mut w, ca, fresh(), 62);
        let other_way = |w: &mut World| {
            w.live().identity.push(IdOp::Control(ca, ctype::MANIFEST, m2.clone().into(), None));
            w.run();
        };
        if elsewhere == 2 {
            other_way(&mut w);
        }
        n.knock(&mut w, InviteKind::SingleUse);
        if elsewhere == 1 {
            other_way(&mut w);
            assert!(w.live().dev.unproven().is_empty(), "proven by it");
        }
        let evs = n.says(&mut w, ctype::MANIFEST, m2.clone());
        w.deliver(&evs);
        w.run();
        assert_eq!(account::load_manifest(&w.live().store, &ca).unwrap().unwrap().1, m2, "control: taken");
        assert!(w.live().dev.unproven().is_empty() && w.live().dev.active_session(&ca, &nd).is_some(), "{elsewhere}: proven");
        w.told();
        if restart {
            w.restart();
            w.run();
        }
        let mut wrong = Vec::new();
        if w.live().dev.active_session(&ca, &cd).is_some() {
            wrong.push("the lost phone's session is still in memory".to_string());
        }
        if w.count("SELECT count(*) FROM session WHERE peer_device_id = ?1", &cd) != 0 {
            wrong.push("its session is in the store again".into());
        }
        let evs = lost.says(&mut w, ctype::TEXT, b"from the thief".to_vec());
        w.deliver(&evs);
        w.run();
        let told = w.told().0;
        if !told.is_empty() {
            wrong.push(format!("the lost phone still writes as C: {told:?}"));
        }
        let to_new = [&nd[..], &asked[..]].concat();
        let due = w.count("SELECT (SELECT count(*) FROM forward_out WHERE to_device = substr(?1, 1, 16) AND message_id = substr(?1, 17)) + (SELECT count(*) FROM outbox WHERE to_device = substr(?1, 1, 16) AND message_id = substr(?1, 17))", &to_new);
        if due == 0 {
            wrong.push("what E wrote to the lost phone doesn't go to the new one".into());
        }
        assert!(wrong.is_empty(), "elsewhere {elsewhere}, restart {restart}: {wrong:#?}");
    }
}

/// `P` is of this device only (M1a §6.9): what goes out names what the requester sent by the ids it
/// has there, which are the claimed account's.
#[test]
fn what_goes_to_an_unproven_device_names_its_messages_as_it_does() {
    let mut w = world("ids", false);
    let ca = w.c.acc.account_id;
    let k = impostor(&w, 40);
    let mut m = asks(&mut w, ca, k, 41);
    m.knock(&mut w, InviteKind::SingleUse);
    let e = m.e;
    let value = BindValues::of(&[LINK as u8; 32], false).payload(&m.ids());
    let bind = m.says(&mut w, ctype::LINK_BINDING, value);
    w.deliver(&bind);
    w.run();
    let p = *w.live().dev.unproven().keys().next().unwrap();
    let (now, mut rng) = (w.now, TestRng::seeded(5));
    w.live().link_bind.insert(LINK + 1, BindValues::of(&[LINK as u8 + 1; 32], true));
    w.live().send_link_binding(&p, None, LINK + 1, now, &mut rng);
    w.run();
    let rows: Vec<Vec<u8>> = {
        let l = w.live();
        let mut st = l.store.conn().prepare("SELECT envelope FROM outbox ORDER BY out_id").unwrap();
        st.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
    };
    for r in rows {
        w.tag += 1;
        m.dev.deliver(w.tag, &r, w.now, &mut rng);
    }
    let g = &m.dev.graphs[&e];
    assert!(g.nodes.len() >= 3, "control: its binding and two of E's: {}", g.nodes.len());
    assert!(g.gaps().is_empty(), "E names a message that the requester doesn't know: {:?}", g.gaps());
}

fn copy_keys(k: &DeviceKeys) -> DeviceKeys {
    DeviceKeys { device_id: k.device_id, dik: XWingSecretKey::from_seed(SecretBytes::from_array(*k.dik.expose_seed())), ..DeviceKeys::generate(&mut TestRng::seeded(1), &[]) }
}
