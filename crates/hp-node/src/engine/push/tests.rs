//! A restored device R and its contact M as two engines with real stores; the test plays the links, the
//! DHT and the anchors. E is the device that was lost: M still knows it, and it may still run.

use super::*;
use crate::engine::backup_tests::{posting, Node, Pair};
use crate::engine::beacon::tests::{anchor, manifest, restore, Net, E, M, R};
use hp_crypto::test_rng::TestRng;
use hp_link::LinkKind;
use hp_platform::NoAuth;
use hp_wire::Manifest;
use std::sync::atomic::Ordering;

const HOUR: u64 = 3_600_000;
const M_NODE: [u8; 32] = [0xA1; 32];
const R_NODE: [u8; 32] = [0xC1; 32];
const SECRET: [u8; 32] = [0x5E; 32];

/// R is restored and has read M's beacon; M has heard nothing of it.
struct World {
    p: Pair,
    r: Node,
    net: Net,
    t: u64,
}

fn give_secret(n: &mut Node, to: &[u8; 32], secret: &[u8; 32]) {
    let live = n.live();
    let sealed = live.store.sealer().seal(&mut TestRng::seeded(5), "contact", "reintro_secret_sealed", to, secret).unwrap();
    live.store.conn().execute("UPDATE contact SET reintro_secret_sealed = ?1 WHERE account_id = ?2", params![sealed, &to[..]]).unwrap();
    live.push.contacts_changed();
}

fn world(name: &str, seed: u64) -> World {
    let (mut p, keys, t) = posting(name, seed);
    let mut net = Net::default();
    let (ek, mk) = (p.e.key(), p.m.key());
    net.join(E, &mut p.e, t);
    net.join(M, &mut p.m, t);
    p.unlink(7);
    let t = net.at(&p.clock, t + HOUR);
    let mut r = restore(name, &mut p, &keys, t, seed + 1);
    give_secret(&mut p.m, &ek.0, &SECRET);
    give_secret(&mut r, &mk.0, &SECRET);
    assert_eq!(restore::restored_accounts(&r.live().store).unwrap(), [mk.0], "to be told");
    net.join(R, &mut r, t);
    assert!(manifest(&mut r, &mk.0).is_some(), "the pull");
    // M's own beacon is due again after that hour
    net.step(M, &mut p.m, t);
    net.reads.clear();
    net.asked.clear();
    let mut w = World { p, r, net, t };
    assert_eq!(w.known_at_m(), [ek.1], "M knows the lost device alone");
    assert_eq!(w.said(), 0);
    w
}

/// The bodies on `CHANNEL_REINTRO` among `frames`, with their type.
fn reintro(frames: &[(u64, Vec<u8>)]) -> Vec<(u64, u8)> {
    let ty = |f: &[u8]| if let Ok(Frame::Control(b)) = Frame::decode(FrameSize::M, f) { (b[0] == CHANNEL_REINTRO).then(|| b[1]) } else { None };
    frames.iter().filter_map(|(l, f)| Some((*l, ty(f)?))).collect()
}

fn devices(m: &Manifest) -> Vec<[u8; 16]> {
    m.devices.iter().map(|d| d.device_id).collect()
}

/// What was released to the links since the last call.
fn tap(n: &mut Node) -> Vec<(u64, Vec<u8>)> {
    std::mem::take(&mut n.live().tap)
}

fn notices(n: &mut Node) -> Vec<Vec<u8>> {
    let live = n.live();
    let mut st = live.store.conn().prepare("SELECT envelope FROM outbox WHERE kind = ?1 AND to_device IS NULL ORDER BY out_id").unwrap();
    st.query_map([KIND_NOTICE], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
}

fn waiting(n: &mut Node) -> i64 {
    n.live().store.conn().query_row("SELECT count(*) FROM identity_pending WHERE op = 6", [], |r| r.get(0)).unwrap()
}

fn restart(n: &mut Node) {
    n.e.live = None;
    n.e.open_existing().unwrap();
}

/// One tick of `n` and its commit.
fn tick(n: &mut Node, now: u64) {
    n.e.tick(now);
    n.e.commit_and_release();
}

fn frame(n: &mut Node, id: u64, pt: Vec<u8>) {
    let now = n.e.now();
    n.e.link(LinkEvent::Frame { id, plain: Box::new(pt.try_into().unwrap()) }, now);
    n.e.commit_and_release();
}

/// `m` in one frame for the link.
fn one(m: Outgoing) -> Vec<u8> {
    let p = split(m.0, &m.1, 0).unwrap().remove(0);
    Frame::Control(p.encode().unwrap().to_vec()).encode(FrameSize::M).unwrap()
}

impl World {
    fn known_at_m(&mut self) -> Vec<[u8; 16]> {
        let e = self.p.e.key().0;
        devices(&manifest(&mut self.p.m, &e).unwrap())
    }
    /// How many handshakes R has under way.
    fn said(&mut self) -> usize {
        self.r.live().push.links.values().filter(|l| l.said.is_some()).count()
    }
    fn later(&mut self, ms: u64) {
        self.t = self.net.at(&self.p.clock, self.t + ms);
    }
    /// Internet link `id` between R and M, bound by nobody.
    fn link(&mut self, id: u64) {
        self.net.links.insert(id, (R, M));
        self.r.up(id, M_NODE, LinkKind::Internet);
        self.p.m.up(id, R_NODE, LinkKind::Internet);
        let mk = self.p.m.key();
        self.r.live().contact_node.insert(mk, M_NODE);
    }
    fn unlink(&mut self, id: u64) {
        self.net.links.remove(&id);
        self.r.down(id);
        self.p.m.down(id);
    }
    /// A quarter of a second on: each side's ticks, then what each released, for the other. Gives the
    /// handshake's messages, `true` from R.
    fn round(&mut self) -> Vec<(bool, u8)> {
        self.later(250);
        self.net.step(R, &mut self.r, self.t);
        self.net.step(M, &mut self.p.m, self.t);
        let mut seen = Vec::new();
        for from_r in [true, false] {
            let (from, to) = if from_r { (&mut self.r, &mut self.p.m) } else { (&mut self.p.m, &mut self.r) };
            for (l, f) in tap(from) {
                if !self.net.links.contains_key(&l) {
                    continue;
                }
                seen.extend(reintro(&[(l, f.clone())]).into_iter().map(|(_, t)| (from_r, t)));
                frame(to, l, f);
            }
        }
        seen
    }
    fn rounds(&mut self, n: usize) -> Vec<(bool, u8)> {
        (0..n).flat_map(|_| self.round()).collect()
    }
    fn told(&mut self) {
        let (rk, mk) = (self.r.key(), self.p.m.key());
        assert_eq!(self.known_at_m(), [rk.1], "M has R's manifest, and the lost device is out");
        assert!(self.r.live().dev.heard_from(&mk.0, &mk.1), "R opened M's setup");
        assert_eq!(self.p.m.live().dev.sessions.iter().filter(|s| (s.peer_account, s.peer_device) == rk).count(), 1, "one session");
        assert!(restore::restored_accounts(&self.r.live().store).unwrap().is_empty(), "nobody is left");
        assert!(notices(&mut self.r).is_empty(), "no stamp for a contact that was reached");
    }
}

/// Step 6 over a link: M drops the lost device and gives R a session, though it never looked for R, no
/// link is bound and the lost device still runs. Then each can write to the other.
#[test]
fn a_restored_device_tells_its_contact_over_their_link() {
    let mut w = world("push-live", 701);
    w.link(8);
    let seen = w.rounds(16);
    // an answer with a setup has 8 parts
    let steps: Vec<(bool, u8)> = [(true, 1), (false, 2), (true, 3)].into_iter().chain([(false, 4); 8]).collect();
    assert_eq!(seen, steps, "one handshake, and no more");
    w.told();
    assert_eq!(w.net.reads.get(&M), None, "M read no beacon");
    assert!(w.r.live().bound.is_empty() && w.p.m.live().bound.is_empty());
    let (rk, mk) = (w.r.key(), w.p.m.key());
    // the backup's set is rotated: M gets the new one in this session (step 3)
    let to_m: i64 = w.r.live().store.conn().query_row("SELECT count(*) FROM outbox WHERE to_account = ?1 AND to_device = ?2", params![&mk.0[..], &mk.1[..]], |r| r.get(0)).unwrap();
    assert!(to_m > 0);
    // both ways, in that session
    let c = |t: &[u8]| ContentObject { ctype: ctype::TEXT, sent_ms: 1, parents: Vec::new(), payload: t.to_vec() };
    for (text, from_r) in [(&b"from R"[..], true), (b"from M", false)] {
        let (from, to, peer) = if from_r { (&mut w.r, &mut w.p.m, mk) } else { (&mut w.p.m, &mut w.r, rk) };
        let now = from.e.now();
        let evs = from.e.live.as_mut().unwrap().dev.send_content(&peer.0, &c(text), now, &mut TestRng::seeded(9)).unwrap();
        let env = evs.iter().find_map(|e| if let SEv::Emit { envelope, to: Some(t) } = e { (t.device == peer.1 && !is_fragment(envelope)).then_some(*envelope) } else { None }).unwrap();
        let live = to.live();
        live.next_tag += 1;
        let got = live.dev.deliver(live.next_tag, &env, now, &mut TestRng::seeded(10));
        assert!(got.iter().any(|e| matches!(e, SEv::Msg { .. })), "{got:?}");
    }
}

/// M has the manifest already, by the beacon, and a session with R: R hears that in one frame.
#[test]
fn a_contact_that_found_the_restored_device_itself_says_so() {
    let mut w = world("push-found", 711);
    let (ek, rk) = (w.p.e.key(), w.r.key());
    w.p.m.e.command(1, Command::SendText { conv: ConvId(conv_of(&ek.0)), text: "are you there?".into(), reply_to: None, preview: None });
    w.net.step(M, &mut w.p.m, w.t);
    assert_eq!(w.known_at_m(), [rk.1]);
    let asked = w.net.asked.get(&M).copied();
    w.link(8);
    let seen = w.rounds(12);
    // the session is one that R has not answered: its setup may never have come, so it goes along
    assert_eq!((seen[..3].to_vec(), seen.len()), (vec![(true, 1), (false, 2), (true, 3)], 11));
    assert_eq!(w.net.asked.get(&M).copied(), asked, "nothing is fetched twice");
    w.told();
    // once R has spoken there is nothing to give
    let k = known_from_manifest(&w.p.m.live().store, &ek.0).remove(0);
    let env = {
        let mk = w.p.m.key();
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: 1, parents: Vec::new(), payload: b"yes".to_vec() };
        let evs = w.r.live().dev.send_content(&mk.0, &c, w.t, &mut TestRng::seeded(9)).unwrap();
        evs.iter().find_map(|e| if let SEv::Emit { envelope, .. } = e { Some(*envelope) } else { None }).unwrap()
    };
    let live = w.p.m.live();
    live.dev.deliver(1 << 40, &env, w.t, &mut TestRng::seeded(10));
    assert!(live.dev.heard_from(&rk.0, &rk.1));
    assert_eq!(live.dev.setup_for_link(&k, w.t, &mut TestRng::seeded(11)).unwrap(), None);
}

/// A stranger, a contact without a secret, a blocked one and one that is not proven: a hello of each
/// gets the same silence, and changes nothing here. So does one that comes over a LAN, whoever sent it,
/// and any that a leaving device gets (M5a §3.4).
#[test]
fn whoever_is_no_contact_hears_nothing() {
    for (case, what) in ["contact", "stranger", "no secret", "blocked", "unproven", "lan", "storage", "leaving"].into_iter().enumerate() {
        let (mut p, _, t) = posting(&format!("push-none-{case}"), 720 + case as u64);
        let ek = p.e.key().0;
        p.m.e.commit_and_release();
        if what != "no secret" {
            give_secret(&mut p.m, &ek, &SECRET);
        }
        let live = p.m.live();
        match what {
            "blocked" => {
                account::block(&mut live.store, &ek, 0, t).unwrap();
                live.dev.blocked.insert(ek);
                live.push.contacts_changed();
            }
            "unproven" => {
                live.store.conn().execute("UPDATE contact SET provisional = 1", []).unwrap();
            }
            "storage" => live.blocked = Some(Default::default()),
            "leaving" => live.leave = Some(Leave::new(None, false)),
            _ => {}
        }
        p.m.up(9, [0xEE; 32], if what == "lan" { LinkKind::Lan } else { LinkKind::Internet });
        p.m.e.commit_and_release();
        tap(&mut p.m);
        p.m.live().dirty = false;
        let secret = SecretKey32::from_bytes(if what == "stranger" { [0x66; 32] } else { SECRET });
        let (_, hello) = Reintroducer::start(&secret, link_binding(&[9; 32]), &mut TestRng::seeded(3)).unwrap();
        let now = p.m.e.now();
        p.m.e.link(LinkEvent::Frame { id: 9, plain: Box::new(one(hello).try_into().unwrap()) }, now);
        assert!(!p.m.live().dirty, "{what}: nothing to write");
        p.m.live().blocked = None;
        p.m.e.commit_and_release();
        let want: &[(u64, u8)] = if what == "contact" { &[(9, 2)] } else { &[] };
        assert_eq!(reintro(&tap(&mut p.m)), want, "{what}");
        let kept = p.m.live().push.links.values().any(|l| l.asked.is_some());
        assert_eq!(kept, what == "contact", "{what}");
    }
}

/// A restored device that leaves its account (M5a §3.4) tells nobody of it any more, neither over a link
/// nor by a notice: the contacts would hold on to a device that is about to erase itself.
#[test]
fn a_leaving_device_tells_nobody() {
    let mut w = world("push-leaves", 731);
    w.link(8);
    w.r.live().leave = Some(Leave::new(None, false));
    // past the race, after which a notice would go
    for _ in 0..12 {
        w.later(3_000);
        w.r.e.tick(w.t);
        w.r.e.commit_and_release();
        assert_eq!(reintro(&tap(&mut w.r)), []);
    }
    assert!(notices(&mut w.r).is_empty());
    assert_eq!(restore::restored_accounts(&w.r.live().store).unwrap().len(), 1);
    // the same world without the leave: the hello goes at once
    w.r.live().leave = None;
    assert_eq!(w.rounds(8).first(), Some(&(true, 1)));
}

/// R says hello only to the node that M's own device has published. Whoever else has a link to R, a relay
/// or a stranger, sees none, and nobody on a LAN does, whatever tags they claim.
#[test]
fn hello_goes_to_the_contacts_own_node_alone() {
    let mut w = world("push-whom", 731);
    let mk = w.p.m.key();
    w.r.live().contact_node.insert(mk, M_NODE);
    w.r.up(20, [0xEE; 32], LinkKind::Internet);
    w.r.up(21, M_NODE, LinkKind::Lan);
    let now = w.t;
    tick(&mut w.r, now + 1_000);
    assert_eq!(reintro(&tap(&mut w.r)), []);
    w.r.up(22, M_NODE, LinkKind::Internet);
    tick(&mut w.r, now + 2_000);
    assert_eq!(reintro(&tap(&mut w.r)), [(22, 1)], "control");
    // a second link to the same device while that one is under way: not again
    w.r.up(23, M_NODE, LinkKind::Internet);
    tick(&mut w.r, now + 3_000);
    assert_eq!(reintro(&tap(&mut w.r)), []);
}

/// Hellos without end: `LINK_HELLO_RATE` a second are looked at, and what a link can make this device
/// keep is one handshake that ends by itself. No parts of anything are kept that nobody asked for.
#[test]
fn a_flood_of_hellos_costs_little_and_leaves_nothing() {
    let (mut p, _, t) = posting("push-flood", 741);
    let ek = p.e.key().0;
    give_secret(&mut p.m, &ek, &SECRET);
    for id in 100..200 {
        p.m.up(id, [id as u8; 32], LinkKind::Internet);
    }
    p.m.e.commit_and_release();
    tap(&mut p.m);
    let mut rng = TestRng::seeded(3);
    let mut hello = |id: u64, secret: [u8; 32]| one(Reintroducer::start(&SecretKey32::from_bytes(secret), link_binding(&[id as u8; 32]), &mut rng).unwrap().1);
    // from strangers
    for id in 100..200 {
        for _ in 0..20 {
            let f = hello(id, [0x66; 32]);
            frame(&mut p.m, id, f);
        }
    }
    assert_eq!(reintro(&tap(&mut p.m)), []);
    // that second is used up on their links alone: a contact on another one is heard
    p.m.up(200, R_NODE, LinkKind::Internet);
    for _ in 0..20 {
        let f = hello(200, SECRET);
        frame(&mut p.m, 200, f);
    }
    let rate = hp_wire::consts::LINK_HELLO_RATE as usize;
    assert_eq!(reintro(&tap(&mut p.m)), vec![(200, 2); rate], "so many a second, also from a contact");
    p.clock.0.store(t + 1_000, Ordering::Relaxed);
    let f = hello(200, SECRET);
    frame(&mut p.m, 200, f);
    assert_eq!(reintro(&tap(&mut p.m)), [(200, 2)]);
    assert_eq!(p.m.live().push.links.values().filter(|l| l.asked.is_some()).count(), 1);
    // the rest of an answer to nothing, a proof and an offer to nobody, and what is no message
    let part = |ty: u8, part: u16, parts: u16| Frame::Control(ReintroPart { msg_type: ty, msg_seq: 0, part, parts, data: vec![1; 40].into() }.encode().unwrap().to_vec()).encode(FrameSize::M).unwrap();
    for f in [part(4, 0, 8), part(4, 1, 8), part(2, 0, 1), part(3, 0, 1), Frame::Control(vec![CHANNEL_REINTRO, 9, 9]).encode(FrameSize::M).unwrap()] {
        frame(&mut p.m, 150, f);
    }
    assert!(p.m.live().push.links[&150].said.is_none() && p.m.live().push.links[&150].asked.is_none());
    assert_eq!(reintro(&tap(&mut p.m)), []);
    // R never goes on: it is over
    tick(&mut p.m, t + 1_000 + SHAKE_MS);
    assert!(p.m.live().push.links.values().all(|l| l.asked.is_none()));
    p.m.down(200);
    assert_eq!(p.m.live().push.links.len(), 100 + 1, "and a link takes what it had along (7 is up yet)");
}

/// Parts of an answer before R's offer: R keeps none, and the handshake goes on.
#[test]
fn parts_that_come_too_early_are_not_kept() {
    let mut w = world("push-early", 746);
    w.link(8);
    let hello = loop {
        w.later(250);
        w.net.step(R, &mut w.r, w.t);
        if w.said() == 1 {
            break tap(&mut w.r);
        }
    };
    let early = ReintroPart { msg_type: msg_type::ANSWER, msg_seq: 0, part: 0, parts: 8, data: vec![1; 40].into() };
    frame(&mut w.r, 8, Frame::Control(early.encode().unwrap().to_vec()).encode(FrameSize::M).unwrap());
    for (l, f) in hello {
        frame(&mut w.p.m, l, f);
    }
    w.rounds(16);
    w.told();
}

/// A stop of either side after each round, with the link that goes with it: the next link brings it to
/// its end, with one session.
#[test]
fn a_stop_at_any_step_goes_on_afterwards() {
    for at in 0..10usize {
        for side in [R, M] {
            let mut w = world(&format!("push-stop-{at}-{side:x}"), 750 + at as u64 * 2 + u64::from(side == R));
            w.link(8);
            w.rounds(at);
            // what was released is lost with the link
            w.unlink(8);
            if side == R {
                restart(&mut w.r);
                w.net.join(R, &mut w.r, w.t);
            } else {
                restart(&mut w.p.m);
                w.net.join(M, &mut w.p.m, w.t);
            }
            tap(&mut w.r);
            tap(&mut w.p.m);
            w.link(9);
            w.rounds(16);
            w.told();
        }
    }
}

/// M's setup leaves only after the commit that stores its session, and that one failed.
#[test]
fn the_answer_waits_for_its_commit() {
    let mut w = world("push-commit", 771);
    let rk = w.r.key();
    w.p.m.live().store.conn().execute_batch("CREATE TRIGGER no_session BEFORE INSERT ON session BEGIN SELECT RAISE(ABORT, 'no'); END").unwrap();
    w.link(8);
    assert_eq!(w.rounds(16), [(true, 1), (false, 2), (true, 3)], "no answer");
    let live = w.p.m.live();
    assert!(live.dev.active_session(&rk.0, &rk.1).is_some() && live.blocked.is_some(), "it is made, and not written");
    live.store.conn().execute_batch("DROP TRIGGER no_session").unwrap();
    assert_eq!(w.rounds(40), [(false, 4); 8], "the same answer, once");
    w.told();
}

/// Of M's two devices R reaches one: one notice, to the account, so that both get it. The one that was
/// reached has no use for it.
#[test]
fn a_contact_with_a_device_not_reached_gets_one_notice() {
    let mut w = world("push-two", 781);
    let mk = w.p.m.key();
    // M's account has another device, which is off
    let live = w.p.m.e.live.as_mut().unwrap();
    let keys = live.account.aik(&live.store, &mut *w.p.m.e.plat.vault, &mut NoAuth).unwrap();
    let (m, _) = account::load_manifest(&live.store, &mk.0).unwrap().unwrap();
    let mut two = m.devices.clone();
    two.push(hp_wire::DeviceEntry { device_id: [0xB2; 16], ..m.devices[0].clone() });
    let next = hp_identity::manifest::build_manifest(&keys.aik, two, vec![], m.version, w.t / 1000, &mut TestRng::seeded(3)).unwrap();
    account::accept_manifest(&mut w.r.live().store, &next, Some(&mk.0), w.t).unwrap();
    w.r.e.refresh_contacts();
    w.link(8);
    w.rounds(16);
    assert!(w.r.live().dev.heard_from(&mk.0, &mk.1), "one is reached");
    assert_eq!(restore::restored_accounts(&w.r.live().store).unwrap(), [mk.0]);
    assert!(notices(&mut w.r).is_empty(), "the other's race goes on");
    w.later(RACE_MS);
    w.rounds(6);
    let n = notices(&mut w.r);
    assert_eq!(n.len(), 1);
    assert!(restore::restored_accounts(&w.r.live().store).unwrap().is_empty());
    let (asked, sessions) = (w.net.asked.clone(), w.p.m.live().dev.sessions.len());
    w.p.m.bundle(&n[0]);
    w.p.m.e.commit_and_release();
    assert_eq!(waiting(&mut w.p.m), 0);
    w.net.step(M, &mut w.p.m, w.t);
    assert_eq!((w.net.asked.clone(), w.p.m.live().dev.sessions.len()), (asked, sessions));
    // it goes as a chunk does: to the account's tag, stamped, and with nothing to acknowledge
    let row: (Option<Vec<u8>>, i64, i64) = w.r.live().store.conn().query_row("SELECT tag0, ack_secret_sealed IS NULL, expiry_ms FROM outbox WHERE kind = 5", [], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap();
    assert_eq!(row, (None, 1, 0));
    assert!(is_fragment(&n[0]));
}

/// Case (e), a notice alone: M fetches the object from R's anchor, takes the manifest and sets a session
/// up. A stop in between loses it not, nor an anchor that is away for a while. The same notice again, or
/// an older one, does nothing.
#[test]
fn a_notice_brings_the_manifest_from_the_anchors() {
    let mut w = world("push-notice", 791);
    let (rk, ek) = (w.r.key(), w.p.e.key());
    w.later(LOOK_MS);
    w.net.step(R, &mut w.r, w.t);
    w.later(RACE_MS);
    w.net.step(R, &mut w.r, w.t);
    let n = notices(&mut w.r);
    assert_eq!(n.len(), 1, "no link came up in time");
    w.later(LOOK_MS);
    w.net.step(R, &mut w.r, w.t);
    assert!(restore::restored_accounts(&w.r.live().store).unwrap().is_empty());
    w.later(HOUR);
    w.net.step(R, &mut w.r, w.t);
    assert_eq!(notices(&mut w.r).len(), 1, "once");

    w.net.down.push(R);
    w.p.m.bundle(&n[0]);
    w.p.m.e.commit_and_release();
    assert_eq!(waiting(&mut w.p.m), 1, "written with the envelope that brought it");
    for _ in 0..5 {
        restart(&mut w.p.m);
        w.net.join(M, &mut w.p.m, w.t);
        w.later(20_000);
        w.net.step(M, &mut w.p.m, w.t);
        assert_eq!((waiting(&mut w.p.m), w.known_at_m()), (1, vec![ek.1]), "over any number of starts");
    }
    // nobody answered the last start's question
    w.net.down.clear();
    let asked = w.net.asked.clone();
    for _ in 0..4 {
        w.later(NOTICE_AGAIN_MS / 6);
        w.net.step(M, &mut w.p.m, w.t);
    }
    assert_eq!(w.net.asked, asked, "not yet again");
    // asked for, taken, and the notice ended: a look for each
    w.later(NOTICE_AGAIN_MS);
    for _ in 0..3 {
        w.net.step(M, &mut w.p.m, w.t);
        w.later(LOOK_MS);
    }
    assert_eq!((waiting(&mut w.p.m), w.known_at_m()), (0, vec![rk.1]));
    assert!(w.p.m.live().dev.active_session(&rk.0, &rk.1).is_some(), "M's work, not R's");
    // again, in another envelope: R made one before a stop and one after
    let asked = w.net.asked.clone();
    let live = w.r.live();
    let own = beacon_store::own_object(&mut live.store, &live.account, &mut TestRng::seeded(4)).unwrap().unwrap();
    for version in [own.manifest_version, own.manifest_version - 1] {
        let plain = ReintroNoticePlain { manifest_version: version, object: copy_ref(&own.sealed.object), anchors: vec![anchor(R)] };
        let mk = w.p.m.key().0;
        let s = seal_notice(&plain, &SecretKey32::from_bytes(SECRET), &rk.0, &mk, &mut TestRng::seeded(version)).unwrap();
        let env = hp_session::device::fragment(ETYPE_REINTRO, &s.encode()).unwrap()[0];
        w.p.m.bundle(&env);
        w.p.m.e.commit_and_release();
        w.net.step(M, &mut w.p.m, w.t);
        assert_eq!((waiting(&mut w.p.m), &w.net.asked), (0, &asked));
    }
}

/// When a notice may go: not before the pull is over, which costs no stamp and brings the user more;
/// not before the beacon stands, or C would not find the object; not before the race has ended. And
/// a contact from before there were secrets gets none: it is off the list at once.
#[test]
fn a_notice_waits_for_the_pull_the_beacon_and_the_race() {
    let mut w = world("push-when", 801);
    let mk = w.p.m.key().0;
    let live = w.r.live();
    let anchors = live.beacon.published().to_vec();
    assert_eq!(anchors, [anchor(R)]);
    let mut rng = TestRng::seeded(6);
    let t = w.t;
    let live = w.r.live();
    live.push.looked_ms = 0;
    live.push_work(t, &mut rng);
    live.push_work(t + RACE_MS - 1, &mut rng);
    assert_eq!(live.out.iter().filter(|r| r.kind == KIND_NOTICE).count(), 0, "the race goes on");
    // another contact's beacon is still to be read
    live.beacon.restored([[9; 32]].into_iter());
    live.push_work(t + RACE_MS + LOOK_MS, &mut rng);
    assert_eq!(live.out.iter().filter(|r| r.kind == KIND_NOTICE).count(), 0, "the pull goes on");
    live.beacon.restored(std::iter::empty());
    live.beacon.heard(&hp_net::node::NetEvent::Anchors(hp_net::node::Anchors(vec![])), t);
    live.push_work(t + RACE_MS + 2 * LOOK_MS, &mut rng);
    assert_eq!(live.out.iter().filter(|r| r.kind == KIND_NOTICE).count(), 0, "no anchor");
    live.beacon.heard(&hp_net::node::NetEvent::Anchors(hp_net::node::Anchors(anchors)), t);
    live.push_work(t + RACE_MS + 3 * LOOK_MS, &mut rng);
    assert_eq!(live.out.iter().filter(|r| r.kind == KIND_NOTICE).count(), 1);
    assert_eq!(restore::restored_accounts(&live.store).unwrap(), [mk], "until that is written");
    live.out.clear();
    // a stop before the commit: once more
    restart(&mut w.r);
    w.net.join(R, &mut w.r, w.t);
    w.r.live().store.conn().execute("UPDATE contact SET reintro_secret_sealed = NULL", []).unwrap();
    w.r.live().push.contacts_changed();
    w.later(RACE_MS + LOOK_MS);
    w.net.step(R, &mut w.r, w.t);
    w.later(LOOK_MS);
    w.net.step(R, &mut w.r, w.t);
    assert!(notices(&mut w.r).is_empty() && restore::restored_accounts(&w.r.live().store).unwrap().is_empty());
}

/// Many contacts at once: the most active first, and no more than `NOTICES_MAX` wait for a stamp.
#[test]
fn notices_go_in_the_backups_order_some_at_a_time() {
    let mut w = world("push-many", 811);
    let t = w.t;
    let mut rng = TestRng::seeded(7);
    let live = w.r.live();
    let order: Vec<[u8; 32]> = (0..70u8).map(|i| [200 - i; 32]).collect();
    for a in &order {
        let set = hp_identity::aks::generate(3, 1, 1, false, 0, &mut rng).set;
        account::add_contact(&mut live.store, a, "C", &set, 1, &mut rng).unwrap();
        live.store.conn().execute("INSERT INTO restored_device (account_id, device_id, until_epoch) VALUES (?1, ?2, 1000000)", params![&a[..], &[1u8; 16][..]]).unwrap();
        // looked for, and not found
        beacon_store::note_read(&mut live.store, a, None, t).unwrap();
    }
    for a in &order {
        give_secret(&mut w.r, a, &[a[0]; 32]);
    }
    w.r.e.refresh_contacts();
    w.r.live().push.restored();
    let mut to = Vec::new();
    for i in 1..=6 {
        let now = t + i * LOOK_MS;
        let live = w.r.live();
        live.push_work(now, &mut rng);
        let n: Vec<[u8; 32]> = live.out.iter().filter(|r| r.kind == KIND_NOTICE).filter_map(|r| r.to_account).collect();
        assert!(n.len() <= NOTICES_MAX);
        to.extend(n);
        w.r.e.commit_and_release();
        // stamped, two thirds of them each time
        w.r.live().store.conn().execute("UPDATE outbox SET bundle = zeroblob(480) WHERE out_id IN (SELECT out_id FROM outbox WHERE kind = 5 AND bundle IS NULL ORDER BY out_id LIMIT 22)", []).unwrap();
    }
    assert_eq!(to, order, "M's race goes on");
}

/// The device that was left behind has the secret too. What it offers is older than what M has: M's
/// manifest stays, and it gets no answer.
#[test]
fn an_older_device_offers_nothing_new() {
    let mut w = world("push-old", 821);
    let mk = w.p.m.key();
    give_secret(&mut w.p.e, &mk.0, &SECRET);
    w.link(8);
    w.rounds(16);
    w.told();
    w.unlink(8);
    // E says hello as R did
    w.p.e.live().store.conn().execute("INSERT INTO restored_device (account_id, device_id, until_epoch) VALUES (?1, ?2, 1000000)", params![&mk.0[..], &mk.1[..]]).unwrap();
    let e = w.p.e.live();
    e.dev.sessions.retain(|s| s.peer_account != mk.0);
    e.contact_node.insert(mk, M_NODE);
    e.push.restored();
    std::mem::swap(&mut w.r, &mut w.p.e);
    w.net.links.insert(30, (E, M));
    w.r.up(30, M_NODE, LinkKind::Internet);
    w.p.m.up(30, [0xE1; 32], LinkKind::Internet);
    let mut seen = Vec::new();
    for _ in 0..16 {
        w.later(250);
        w.net.step(E, &mut w.r, w.t);
        w.net.step(M, &mut w.p.m, w.t);
        for (l, f) in tap(&mut w.r) {
            seen.extend(reintro(&[(l, f.clone())]).iter().map(|x| x.1));
            frame(&mut w.p.m, l, f);
        }
        for (l, f) in tap(&mut w.p.m) {
            seen.extend(reintro(&[(l, f.clone())]).iter().map(|x| x.1));
            frame(&mut w.r, l, f);
        }
    }
    assert_eq!(seen, [1, 2, 3], "no answer");
    let rk = w.p.e.key();
    let ek = w.r.key();
    assert_ne!(rk.1, ek.1);
    assert_eq!(devices(&manifest(&mut w.p.m, &rk.0).unwrap()), [rk.1]);
}

/// Another device of the restored account, first in its manifest.
fn another() -> hp_identity::keys::DeviceKeys {
    hp_identity::keys::DeviceKeys::from_parts([1; 16], SecretBytes::from_array([0x21; 64]), SecretBytes::from_array([0x22; 32]))
}

/// The manifest of R's account with `devices` and [`another`], above version `floor`.
fn with_another(w: &mut World, devices: Vec<hp_wire::DeviceEntry>, floor: u64) -> Vec<u8> {
    let d = another();
    let live = w.r.e.live.as_mut().unwrap();
    let keys = live.account.aik(&live.store, &mut *w.r.e.plat.vault, &mut NoAuth).unwrap();
    let entry = hp_wire::DeviceEntry { device_id: d.device_id, dsk_pub: Box::new(*d.dsk.verifying_key().as_bytes()), dik_pub: Box::new(*d.dik.public_key().as_bytes()), added_at: w.t / 1000 };
    let all = devices.into_iter().chain([entry]).collect();
    hp_identity::manifest::build_manifest(&keys.aik, all, vec![], floor, w.t / 1000, &mut TestRng::seeded(3)).unwrap()
}

/// R's account has two devices, and the handshake does not say which of them R is.
/// - `known`: M has a session with the other one. So the setup is for R.
/// - Else it goes to the first one, and R can't open it. M has the manifest all the same, so R sends no
///   notice, and M sets up a session with R in bundles, so that its next message reaches R too.
#[test]
fn of_two_restored_devices_the_one_without_a_session_gets_the_setup() {
    for known in [true, false] {
        let mut w = world(&format!("push-own2-{known}"), 831 + u64::from(known));
        let (rk, ek, mk) = (w.r.key(), w.p.e.key(), w.p.m.key());
        let (t, d) = (w.t, another().device_id);
        let mut rng = TestRng::seeded(4);
        let at_m = manifest(&mut w.p.m, &ek.0).unwrap();
        let mut floor = manifest(&mut w.r, &ek.0).unwrap().version;
        if known {
            // the other one was there before the loss
            let old = with_another(&mut w, at_m.devices.clone(), at_m.version);
            account::accept_manifest(&mut w.p.m.live().store, &old, Some(&ek.0), t).unwrap();
            w.p.m.e.refresh_contacts();
            let spk = hp_crypto::XwhSecretKey::from_seed(SecretBytes::from_array([0x23; 32]));
            let mut dev = Device::new(ek.0, d, another().dik, 1, spk);
            let m = known_from_manifest(&w.r.live().store, &mk.0).remove(0);
            for e in dev.setup(&m, None, t, &mut rng).unwrap() {
                if let SEv::Emit { envelope, .. } = e {
                    w.p.m.bundle(&envelope);
                }
            }
            w.p.m.e.commit_and_release();
            assert!(w.p.m.live().dev.heard_from(&ek.0, &d), "control");
            floor = floor.max(hp_wire::Manifest::decode(&old).unwrap().version);
        }
        let devices = manifest(&mut w.r, &ek.0).unwrap().devices;
        let next = with_another(&mut w, devices, floor);
        let (record, _) = hp_identity::prekey::create_spk(&another().dsk, d, 1, t / 1000, &mut rng).unwrap();
        let store = &mut w.r.live().store;
        account::accept_manifest(store, &next, Some(&ek.0), t).unwrap();
        account::accept_prekey(store, &ek.0, &record, t).unwrap();
        w.r.e.refresh_contacts();
        // the object of both, at R's node
        w.later(31_000);
        w.net.step(R, &mut w.r, w.t);
        w.link(8);
        w.rounds(16);
        assert_eq!(w.known_at_m(), [d, rk.1], "{known}: M has the manifest");
        assert!(w.p.m.live().dev.active_session(&rk.0, &rk.1).is_some());
        assert!(w.p.m.live().dev.active_session(&rk.0, &d).is_some());
        assert_eq!(w.r.live().dev.heard_from(&mk.0, &mk.1), known, "{known}: whether R could open it");
        w.later(2 * RACE_MS);
        w.rounds(6);
        assert!(restore::restored_accounts(&w.r.live().store).unwrap().is_empty() && notices(&mut w.r).is_empty(), "{known}");
        if !known {
            w.p.m.e.command(1, Command::SendText { conv: ConvId(conv_of(&ek.0)), text: "to both".into(), reply_to: None, preview: None });
            w.p.m.e.commit_and_release();
            // what waited for a session goes with a later tick
            w.rounds(6);
            let live = w.p.m.live();
            let rows: Vec<Vec<u8>> = {
                let mut st = live.store.conn().prepare("SELECT envelope FROM outbox WHERE to_account = ?1 AND to_device = ?2 ORDER BY out_id").unwrap();
                st.query_map(params![&rk.0[..], &rk.1[..]], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
            };
            rows.iter().for_each(|e| w.r.bundle(e));
            assert!(w.r.live().dev.heard_from(&mk.0, &mk.1), "M's next message has a session with R");
            let live = w.r.live();
            let has = |g: &hp_session::graph::Graph| g.nodes.values().any(|n| ContentObject::decode(&n.content).is_ok_and(|o| o.payload == b"to both"));
            assert!(live.dev.graphs.get(&mk.0).is_some_and(has), "and R has it");
        }
    }
}
