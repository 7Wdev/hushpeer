//! Review tests (Stand-in, 2026-12-26), not for `main` as they are: what a contact M of this device,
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

/// The places for held setups: M fills its 16 in the name of an account, and then its own new device
/// writes, which its next manifest lists. Whether that one is held must not depend on the account.
#[test]
fn the_places_of_held_setups_do_not_show_whose_name_filled_them() {
    let held = |acc: [u8; 32], seed: u64| {
        let (mut m, me) = here(&format!("rev-hold-{seed}"), seed);
        let mut rng = TestRng::seeded(seed + 1);
        let live = m.e.live.as_mut().unwrap();
        let mut tag = 1_000;
        let mut send = |live: &mut Live, acc: [u8; 32], i: u8| {
            let mut a = Device::new(acc, [i; 16], hp_crypto::XWingSecretKey::from_seed(key(i)), 1, hp_crypto::XwhSecretKey::from_seed(key(i ^ 0x80)));
            a.known = vec![me.clone()];
            for e in envs(&a.setup(&me, None, T0, &mut rng).unwrap()) {
                tag += 1;
                live.dev.deliver_on(tag, &e[..], T0, &mut TestRng::seeded(3), Bringer::Account(M), Under::of_type(&e[..]));
            }
        };
        for i in 0..16 {
            send(live, acc, 0x20 + i);
        }
        let before = live.dev.held_setups();
        send(live, M, 0x50);
        live.dev.held_setups() - before
    };
    assert_eq!(held(UNKNOWN, 191), 1, "control: M's new device waits for M's manifest");
    assert_eq!(held(C, 194), 1, "the same with a contact's name");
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

/// M fills the places for envelopes that wait for their session, which costs it nothing over its
/// link. C's message comes before C's setup is whole, and finds no room. Once the setup is here, the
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
            let evs = live.dev.deliver_on(10_000 + i as u64, &e[..], T0, &mut TestRng::seeded(3), Bringer::Account(M), Under::of_type(&e[..]));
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
