//! From the Stand-in's review of the cover (2026-12-26, issue #1, 8093602026): what a contact M of this device,
//! who has its tags and carries bundles for it, can find out about its other contacts or take away
//! from them. M sees every envelope that it carries for this device, since it can take the cover off.

use super::*;
use hp_session::{Bringer, Device, Known, Under};
use hp_wire::{BundleFields, BundleKind, Payload};
use rand_core::Rng as _;

/// M, and its device, on this device's bound link 9.
const M: [u8; 32] = [0x71; 32];
const LINK: u64 = 9;
/// Another contact, and an account that isn't known here.
const C: [u8; 32] = [0x81; 32];
const UNKNOWN: [u8; 32] = [0x83; 32];

type Env = [u8; ENVELOPE_LEN];

fn key(i: u8) -> SecretBytes<32> {
    SecretBytes::from_array([i; 32])
}

fn device(acc: [u8; 32], i: u8) -> Device {
    Device::new(acc, [i; 16], hp_crypto::XWingSecretKey::from_seed(key(i)), 1, hp_crypto::XwhSecretKey::from_seed(key(i ^ 0x80)))
}

fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}

fn envs(evs: &[SEv]) -> Vec<Env> {
    evs.iter().filter_map(|e| if let SEv::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect()
}

/// This device, with M and C as contacts; how a peer knows it.
fn here(name: &str, seed: u64) -> (Eng, Known) {
    let mut m = engine(name, seed);
    let live = m.e.live.as_mut().unwrap();
    live.dev.known.push(known(&device(M, 0x72)));
    live.dev.known.push(known(&device(C, 1)));
    let me = known(&live.dev);
    (m, me)
}

/// A bundle with `env` under this device's tag and `slots` in the other places, with postage, over
/// M's link. How many bundles M would be told of as its mailbox, for this one.
fn bring(m: &mut Eng, env: &Env, slots: [[u8; 8]; 4]) -> usize {
    let live = m.e.live.as_mut().unwrap();
    live.bound.insert(LINK, (M, [0x72; 16]));
    live.own_mbox_tags.insert([1; 8], M);
    let (tags, payload) = live.cover_own(env, slots, T0);
    let fields = BundleFields { priority: 2, hops_left: 32, copies: 4, expiry: ((T0 + 86_400_000) / 60_000) as u32, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new(payload)) };
    let mut b = Bundle::new(BundleKind::Msg, fields).unwrap();
    b.set_postage_nonce(hp_crypto::postage_mint(b.bundle_id(), POSTAGE_BITS_MSG).unwrap());
    live.recv_link.insert(*b.bundle_id(), LINK);
    let outs = live.router.step(RIn::OracleBundle { bundle: b }, T0, &mut TestRng::seeded(1));
    live.handle_router(outs, T0, &mut TestRng::seeded(2));
    let told = live.fetched_now.len();
    m.e.commit_and_release();
    told
}

fn text(s: &str) -> ContentObject {
    ContentObject { ctype: ctype::TEXT, sent_ms: T0, parents: vec![], payload: s.as_bytes().to_vec() }
}

/// M sends a setup in the name of an account, and then most of the same pieces again. Whether the
/// account is a contact here must not show: not in the places that the pieces take the second time
/// (M has 16 for its own objects, and sees which of those complete), and not in what this device
/// tells M as its mailbox.
#[test]
fn the_same_setup_again_does_not_show_whose_name_it_had() {
    let (mut m, me) = here("rev-again", 181);
    let mut rng = TestRng::seeded(182);
    let mut ask = |m: &mut Eng, acc: [u8; 32], i: u8| {
        let mut a = Device::new(acc, [i; 16], hp_crypto::XWingSecretKey::from_seed(key(i)), 1, hp_crypto::XwhSecretKey::from_seed(key(i ^ 0x80)));
        a.known = vec![me.clone()];
        let pieces = envs(&a.setup(&me, None, T0, &mut rng).unwrap());
        for e in &pieces {
            bring(m, e, [[1; 8], [2; 8], [3; 8], [i; 8]]);
        }
        let told: usize = pieces[..pieces.len() - 1].iter().map(|e| bring(m, e, [[1; 8], [2; 8], [3; 8], [i ^ 0xFF; 8]])).sum();
        (m.e.live.as_ref().unwrap().dev.pending_objects().len(), told)
    };
    let unknown = ask(&mut m, UNKNOWN, 21);
    let before = m.e.live.as_ref().unwrap().dev.pending_objects().len();
    let mut contact = ask(&mut m, C, 22);
    contact.0 -= before;
    assert_eq!(contact, unknown, "(pending objects, bundles that M is told of): a contact's name, an unknown one's");
}

/// The places for held setups: M fills its 16 in the name of an account, by devices that it doesn't have
/// or by the one that it has, and then a setup of an accomplice's new device comes over M's link, which
/// that one's next manifest lists. Whether it is held must not depend on whose name filled the places.
#[test]
fn the_places_of_held_setups_do_not_show_whose_name_filled_them() {
    let held = |acc: [u8; 32], first: u8, seed: u64| {
        let (mut m, me) = here(&format!("rev-hold-{seed}"), seed);
        let mut rng = TestRng::seeded(seed + 1);
        let live = m.e.live.as_mut().unwrap();
        let mut tag = 1_000;
        // `dik`: another key than the device's own
        let mut send = |live: &mut Live, acc: [u8; 32], i: u8, by: [u8; 32]| {
            let mut a = Device::new(acc, [i; 16], hp_crypto::XWingSecretKey::from_seed(key(0xE0)), 1, hp_crypto::XwhSecretKey::from_seed(key(i ^ 0x80)));
            a.known = vec![me.clone()];
            for e in envs(&a.setup(&me, None, T0, &mut rng).unwrap()) {
                tag += 1;
                live.dev.deliver_on(tag, &e[..], T0, &mut TestRng::seeded(3), Bringer::Account(by), Under::of_type(&e[..]));
            }
        };
        // C's own device is number 1: it is listed, and the setup in its name fails there
        for i in 0..15 {
            send(live, acc, 0x20 + i, M);
        }
        send(live, acc, first, M);
        let before = live.dev.held_setups();
        send(live, M, 0x50, M);
        let over_ms = live.dev.held_setups() - before;
        send(live, M, 0x51, C);
        (over_ms, live.dev.held_setups() - before - over_ms)
    };
    for (n, first) in [0x40, 1].into_iter().enumerate() {
        let n = 10 * n as u64;
        assert_eq!(held(UNKNOWN, first, 191 + n), (0, 1), "M's share is full, others' isn't");
        assert_eq!(held(C, first, 194 + n), (0, 1), "the same with a contact's name, first {first}");
    }
}

/// C writes to this device, and M carries the message. M puts the envelope into a bundle of its own,
/// which comes first, with something else where the ack's commitment is. The message is shown, and
/// C's own bundle, when it comes, still has to be acknowledged: otherwise it goes on from store to
/// store until it expires.
#[test]
fn who_carries_a_message_does_not_take_its_ack_away() {
    let acked = |first: bool, seed: u64| {
        let (mut m, me) = here(&format!("rev-ack-{seed}"), seed);
        let mut rng = TestRng::seeded(seed + 1);
        let mut c = device(C, 1);
        c.known = vec![me.clone()];
        for (i, e) in envs(&c.setup(&me, None, T0, &mut rng).unwrap()).iter().enumerate() {
            bring(&mut m, e, [[4; 8], [5; 8], [6; 8], [i as u8; 8]]);
        }
        let evs = c.send_content(&me.account, &text("hello"), T0, &mut rng).unwrap();
        let env = *envs(&evs).last().unwrap();
        let ack = evs.iter().rev().find_map(|e| if let SEv::Ack { tag: None, ack, .. } = e { Some(*ack) } else { None }).unwrap();
        let shown = |m: &Eng| m.e.live.as_ref().unwrap().dev.graphs.get(&C).map_or(0, |g| g.nodes.len());
        let before = shown(&m);
        if first {
            bring(&mut m, &env, [[4; 8], [5; 8], [6; 8], [0xEE; 8]]);
            assert_eq!(shown(&m), before + 1, "control: M's copy brings the message");
        }
        let slot0 = m.e.live.as_ref().unwrap().cover_own(&env, [[0; 8]; 4], T0).0[0];
        let commit = hp_route::commit_of(&hp_crypto::ack_tag(&ack, &slot0));
        bring(&mut m, &env, [[4; 8], [5; 8], [7; 8], commit]);
        assert_eq!(shown(&m), before + 1, "shown once");
        m.e.live.as_ref().unwrap().router.knows_ack(&commit)
    };
    assert!(acked(false, 201), "control: C's bundle alone is acknowledged");
    assert!(acked(true, 204), "C's bundle after M's copy");
}

/// The same over a restart, and for a message that came before its setup: it opens when its own bundle is
/// long gone, so the ack goes to the next copy. One that nobody asks for again is given to nobody.
#[test]
fn an_ack_that_no_bundle_had_a_use_for_is_kept_for_the_next_copy() {
    let (mut m, me) = here("rev-late", 221);
    let mut rng = TestRng::seeded(222);
    let mut c = device(C, 1);
    c.known = vec![me.clone()];
    let setup = envs(&c.setup(&me, None, T0, &mut rng).unwrap());
    let evs = c.send_content(&me.account, &text("hello"), T0, &mut rng).unwrap();
    let env = *envs(&evs).last().unwrap();
    let ack = evs.iter().rev().find_map(|e| if let SEv::Ack { tag: None, ack, .. } = e { Some(*ack) } else { None }).unwrap();
    let slot0 = m.e.live.as_ref().unwrap().cover_own(&env, [[0; 8]; 4], T0).0[0];
    let commit = hp_route::commit_of(&hp_crypto::ack_tag(&ack, &slot0));
    let owed = |m: &Eng| -> i64 { m.e.live.as_ref().unwrap().store.conn().query_row("SELECT count(*) FROM seen_envelope WHERE late_ack_sealed IS NOT NULL", [], |r| r.get(0)).unwrap() };
    bring(&mut m, &env, [[4; 8], [5; 8], [6; 8], commit]);
    for (i, e) in setup.iter().enumerate() {
        bring(&mut m, e, [[4; 8], [5; 8], [6; 8], [i as u8; 8]]);
    }
    assert!(m.e.live.as_ref().unwrap().dev.graphs.get(&C).is_some_and(|g| !g.nodes.is_empty()), "control: it opened with its setup");
    assert!(!m.e.live.as_ref().unwrap().router.knows_ack(&commit) && owed(&m) == 1);
    // what was loaded again has it
    let live = m.e.live.as_mut().unwrap();
    live.dev = loaded_again(live);
    bring(&mut m, &env, [[4; 8], [5; 8], [7; 8], [0xEE; 8]]);
    assert_eq!(owed(&m), 1, "a copy that has no use for it leaves it");
    bring(&mut m, &env, [[4; 8], [5; 8], [8; 8], commit]);
    assert!(m.e.live.as_ref().unwrap().router.knows_ack(&commit));
    assert_eq!(owed(&m), 0, "given once");
}

/// The device as a start loads it.
fn loaded_again(live: &mut Live) -> Device {
    let known = std::mem::take(&mut live.dev.known);
    let d = &live.account.device;
    let dik = hp_crypto::XWingSecretKey::from_seed(SecretBytes::from_array(*d.dik.expose_seed()));
    let spk_id: u32 = live.store.conn().query_row("SELECT max(spk_id) FROM own_spk", [], |r| r.get(0)).unwrap();
    let spk = account::own_spk_secret(&live.store, spk_id).unwrap().unwrap();
    let mut dev = hp_session::store::load(&live.store, dik, spk_id, spk).unwrap().unwrap();
    dev.known = known;
    dev
}

/// M fills its half of the places for envelopes that wait for their session, which costs it nothing over
/// its link, and an accomplice the other one. C's message comes before C's setup is whole, and finds no room. Once the setup is here, the
/// message can be opened, so it needs no such place any more.
#[test]
fn a_full_hold_does_not_keep_a_message_whose_session_is_here() {
    let shown = |fill: usize, seed: u64| {
        let (mut m, me) = here(&format!("rev-room-{seed}"), seed);
        let mut rng = TestRng::seeded(seed + 1);
        let live = m.e.live.as_mut().unwrap();
        let mut held = 0;
        for i in 0..fill {
            let mut e = [0u8; ENVELOPE_LEN];
            rng.fill_bytes(&mut e);
            e[0] = 0x11;
            // M's half first, with one too many
            let by = if i <= fill / 2 { M } else { UNKNOWN };
            let evs = live.dev.deliver_on(10_000 + i as u64, &e[..], T0, &mut TestRng::seeded(3), Bringer::Account(by), Under::of_type(&e[..]));
            held += evs.iter().filter(|e| matches!(e, SEv::Recv { result: "held", .. })).count();
            assert_eq!(held, (i + 1).min(fill / 2) + (i + 1).saturating_sub(fill / 2 + 1), "one contact has no more than half");
        }
        if fill > 0 {
            let mut e = [1u8; ENVELOPE_LEN];
            e[0] = 0x11;
            let evs = live.dev.deliver_on(9_999, &e[..], T0, &mut TestRng::seeded(3), Bringer::Account(UNKNOWN), Under::of_type(&e[..]));
            held += evs.iter().filter(|e| matches!(e, SEv::Recv { result: "held", .. })).count();
        }
        assert_eq!(held, fill, "control: all of M's are held");
        let mut c = device(C, 1);
        c.known = vec![me.clone()];
        let setup = envs(&c.setup(&me, None, T0, &mut rng).unwrap());
        let env = *envs(&c.send_content(&me.account, &text("hello"), T0, &mut rng).unwrap()).last().unwrap();
        bring(&mut m, &env, [[4; 8], [5; 8], [6; 8], [0xEE; 8]]);
        for (i, e) in setup.iter().enumerate() {
            bring(&mut m, e, [[4; 8], [5; 8], [6; 8], [i as u8; 8]]);
        }
        for _ in 0..5 {
            m.e.tick(T0);
            m.e.commit_and_release();
        }
        let live = m.e.live.as_mut().unwrap();
        (live.dev.sessions.iter().any(|s| s.peer_account == C), live.dev.graphs.get(&C).map_or(0, |g| g.nodes.len()), live.router.no_room().len())
    };
    let free = shown(0, 211);
    assert!(free.0 && free.1 > 0, "control: {free:?}");
    assert_eq!(shown(hp_wire::consts::HELD_ENVELOPES_MAX as usize, 214), free, "(session, messages, bundles that wait) with a full hold, and without");
}

/// A ratchet envelope that no session opens.
fn junk(rng: &mut TestRng) -> Env {
    let mut e = [0u8; ENVELOPE_LEN];
    rng.fill_bytes(&mut e);
    e[0] = 0x11;
    e
}

/// `n` such envelopes from `by`, all of them held.
fn fill(m: &mut Eng, by: [u8; 32], n: usize, rng: &mut TestRng) {
    let live = m.e.live.as_mut().unwrap();
    for i in 0..n {
        let e = junk(rng);
        let evs = live.dev.deliver_on(500_000 + i as u64, &e[..], T0, &mut TestRng::seeded(3), Bringer::Account(by), Under::of_type(&e[..]));
        assert!(evs.iter().any(|e| matches!(e, SEv::Recv { result: "held", .. })), "control: held");
    }
}

/// M has its half of the places for envelopes that wait. What it brings beyond that, with postage, finds
/// no room and stays in the store. It is given again when something makes room, and still is M's then.
#[test]
fn what_is_given_again_counts_for_who_brought_it() {
    let half = hp_wire::consts::HELD_ENVELOPES_MAX as usize / 2;
    let (mut m, me) = here("rev-again-share", 231);
    let mut rng = TestRng::seeded(232);
    fill(&mut m, M, half, &mut rng);
    for i in 0..10 {
        bring(&mut m, &junk(&mut rng), [[4; 8], [5; 8], [6; 8], [i; 8]]);
    }
    assert!(m.e.live.as_mut().unwrap().router.no_room().len() >= 9, "control: M's share is full");
    let mut c = device(C, 1);
    c.known = vec![me.clone()];
    for (i, e) in envs(&c.setup(&me, None, T0, &mut rng).unwrap()).iter().enumerate() {
        bring(&mut m, e, [[4; 8], [5; 8], [7; 8], [i as u8; 8]]);
    }
    for _ in 0..3 {
        m.e.tick(T0);
        m.e.live.as_mut().unwrap().dirty = true;
        m.e.commit_and_release();
    }
    let held: i64 = m.e.live.as_ref().unwrap().store.conn().query_row("SELECT count(*) FROM held_envelope", [], |r| r.get(0)).unwrap();
    assert_eq!(held as usize, half, "M's envelopes that are held");
}

/// The same for what comes under an invite's tag, which anybody with a public link can make: the engine
/// asks `room_for`, and gives the envelope again with nobody as its bringer.
#[test]
fn under_an_invites_tag_one_bringer_has_no_more_than_half_either() {
    let (mut m, _) = here("rev-invite-share", 241);
    let mut rng = TestRng::seeded(242);
    let live = m.e.live.as_mut().unwrap();
    let under = Under { kind: CoverKind::Invite, slot0: Some([0; 8]) };
    let mut held = 0;
    for i in 0..u64::from(hp_wire::consts::HELD_ENVELOPES_INVITES) {
        let e = junk(&mut rng);
        // what found no room is given again when there may be some
        for _ in 0..2 {
            if live.dev.room_for(&e, CoverKind::Invite, Bringer::Link(7)) {
                let evs = live.dev.deliver_on(i, &e[..], T0, &mut TestRng::seeded(3), Bringer::Link(7), under);
                held += u32::from(evs.iter().any(|e| matches!(e, SEv::Recv { result: "held", .. })));
                break;
            }
        }
    }
    assert_eq!(held, hp_wire::consts::HELD_ENVELOPES_INVITES / 2, "envelopes of one link that are held");
}

/// C writes more messages than the hints of a session reach ahead (32) before its setup is here, while
/// the hold is full. All of them open once the setup is.
#[test]
fn a_full_hold_keeps_none_of_many_messages_whose_session_is_here() {
    let shown = |full: bool, seed: u64| {
        let (mut m, me) = here(&format!("rev-many-{seed}"), seed);
        let mut rng = TestRng::seeded(seed + 1);
        if full {
            for by in [M, UNKNOWN] {
                fill(&mut m, by, hp_wire::consts::HELD_ENVELOPES_MAX as usize / 2, &mut rng);
            }
        }
        let mut c = device(C, 1);
        c.known = vec![me.clone()];
        let setup = envs(&c.setup(&me, None, T0, &mut rng).unwrap());
        for i in 0..40u8 {
            let env = *envs(&c.send_content(&me.account, &text(&format!("message {i}")), T0, &mut rng).unwrap()).last().unwrap();
            bring(&mut m, &env, [[4; 8], [5; 8], [6; 8], [i; 8]]);
        }
        for (i, e) in setup.iter().enumerate() {
            bring(&mut m, e, [[4; 8], [5; 8], [7; 8], [i as u8; 8]]);
        }
        for _ in 0..5 {
            m.e.tick(T0);
            m.e.commit_and_release();
        }
        let live = m.e.live.as_mut().unwrap();
        (live.dev.graphs.get(&C).map_or(0, |g| g.nodes.len()), live.router.no_room().len())
    };
    let free = shown(false, 251);
    assert_eq!(free, (40, 0), "control");
    assert_eq!(shown(true, 254), free, "(messages, bundles that wait) with a full hold, and without");
}

/// C's message comes before C's setup, this device restarts, and then the setup comes. The message opens,
/// its bundle is long gone, and its ack is still to be given.
#[test]
fn an_ack_is_kept_for_a_message_that_waited_over_a_restart() {
    let owed = |restart: bool, seed: u64| -> i64 {
        let (mut m, me) = here(&format!("rev-wait-{seed}"), seed);
        let mut rng = TestRng::seeded(seed + 1);
        let mut c = device(C, 1);
        c.known = vec![me.clone()];
        let setup = envs(&c.setup(&me, None, T0, &mut rng).unwrap());
        let env = *envs(&c.send_content(&me.account, &text("hello"), T0, &mut rng).unwrap()).last().unwrap();
        // this device has run for a while
        m.e.live.as_mut().unwrap().next_tag = 1_000;
        bring(&mut m, &env, [[4; 8], [5; 8], [6; 8], [0xEE; 8]]);
        if restart {
            let live = m.e.live.as_mut().unwrap();
            live.dev = loaded_again(live);
            // as `load` does
            live.first_tag = live.dev.highest_held_tag() + 1;
            live.next_tag = live.first_tag;
            live.tag_bundle.clear();
        }
        for (i, e) in setup.iter().enumerate() {
            bring(&mut m, e, [[4; 8], [5; 8], [7; 8], [i as u8; 8]]);
        }
        let live = m.e.live.as_ref().unwrap();
        assert!(live.dev.graphs.get(&C).is_some_and(|g| !g.nodes.is_empty()), "control: it opened with its setup");
        live.store.conn().query_row("SELECT count(*) FROM seen_envelope WHERE late_ack_sealed IS NOT NULL", [], |r| r.get(0)).unwrap()
    };
    assert_eq!(owed(false, 261), 1, "control");
    assert_eq!(owed(true, 264), 1, "with a restart before the setup");
}

/// C's first 33 messages come after its later ones, which came before C's setup was whole and found no
/// room. The setup alone brings a session whose hints don't reach those yet; the first ones move the
/// hints on when they open, over which nothing leaves a hold. The later ones open then too.
#[test]
fn what_waits_is_given_again_when_other_messages_move_the_hints_on() {
    let shown = |full: bool, seed: u64| {
        let (mut m, me) = here(&format!("rev-hints-{seed}"), seed);
        let mut rng = TestRng::seeded(seed + 1);
        if full {
            for by in [M, UNKNOWN] {
                fill(&mut m, by, hp_wire::consts::HELD_ENVELOPES_MAX as usize / 2, &mut rng);
            }
        }
        let mut c = device(C, 1);
        c.known = vec![me.clone()];
        let setup = envs(&c.setup(&me, None, T0, &mut rng).unwrap());
        let sent: Vec<Env> = (0..40u8).map(|i| *envs(&c.send_content(&me.account, &text(&format!("message {i}")), T0, &mut rng).unwrap()).last().unwrap()).collect();
        for (i, e) in sent.iter().enumerate().skip(33) {
            bring(&mut m, e, [[4; 8], [5; 8], [6; 8], [i as u8; 8]]);
        }
        for (i, e) in setup.iter().enumerate() {
            bring(&mut m, e, [[4; 8], [5; 8], [7; 8], [i as u8; 8]]);
        }
        for (i, e) in sent.iter().enumerate().take(33) {
            bring(&mut m, e, [[4; 8], [5; 8], [6; 8], [i as u8; 8]]);
        }
        for _ in 0..5 {
            m.e.tick(T0);
            m.e.commit_and_release();
        }
        let live = m.e.live.as_mut().unwrap();
        (live.dev.graphs.get(&C).map_or(0, |g| g.nodes.len()), live.router.no_room().len())
    };
    assert_eq!(shown(false, 271), (40, 0), "control");
    assert_eq!(shown(true, 274), (40, 0), "(messages, bundles that wait) with a full hold");
}

/// M asked to be a contact, and what came over its link counts for the name it has here until a
/// manifest proves who it is. What found no room then and waits is the proven account's too, as what
/// is held already.
#[test]
fn what_waits_counts_for_the_account_that_its_bringer_proved_to_be() {
    let half = hp_wire::consts::HELD_ENVELOPES_MAX as usize / 2;
    let (mut m, _) = here("rev-proven", 281);
    let mut rng = TestRng::seeded(282);
    fill(&mut m, M, half, &mut rng);
    for i in 0..3 {
        bring(&mut m, &junk(&mut rng), [[4; 8], [5; 8], [6; 8], [i; 8]]);
    }
    let live = m.e.live.as_mut().unwrap();
    assert!(live.router.no_room().len() >= 2, "control: M's share is full");
    let proven = vec![account::Proven { from: M, to: C, device: [0x72; 16], held: true }];
    live.claims_settled(account::Settled { proven, event: None }, T0, &mut TestRng::seeded(4));
    for _ in 0..3 {
        m.e.tick(T0);
        m.e.live.as_mut().unwrap().dirty = true;
        m.e.commit_and_release();
    }
    let held: i64 = m.e.live.as_ref().unwrap().store.conn().query_row("SELECT count(*) FROM held_envelope", [], |r| r.get(0)).unwrap();
    assert_eq!(held as usize, half, "envelopes of the proven account that are held");
}
