//! Brief item 2: forward secrecy and post-compromise recovery, as property tests on two sessions.
//!
//! The attacker holds a full copy of Bob's session state taken at step `i` and runs Bob's state
//! machine on every envelope sent to Bob afterwards, with its own randomness (it cannot read Bob's
//! generator). To measure each ratchet's healing on its own, the attacker is additionally handed
//! the *real* state of the other ratchet before every attempt (as if that other ratchet were
//! broken). The healing point is the first message the attacker can no longer decrypt; the tests
//! also check that it never decrypts a later one.

use hp_crypto::{SecretBytes, XWingSecretKey};
use hp_session::session::Session;
use hp_session::setup::{self, SetupKeysB, SetupTo};
use hp_session::testkit::Drbg;
use hp_session::NoTrace;
use hp_wire::session::{DeviceMessage, DmBody, Envelope, RatchetEnvelope, SetupMode};
use hp_crypto::XWingPublicKey;

struct Bob {
    dik: XWingSecretKey,
    spk: XWingSecretKey,
    a_dik: XWingPublicKey,
}
impl SetupKeysB for Bob {
    fn prekey(&self, id: u32) -> Option<(XWingSecretKey, XWingPublicKey)> {
        (id == 1).then(|| (XWingSecretKey::from_seed(SecretBytes::from_array(*self.spk.expose_seed())), self.spk.public_key()))
    }
    fn dik(&self) -> &XWingSecretKey {
        &self.dik
    }
    fn initiator_dik(&self, _a: &[u8; 32], _d: &[u8; 16]) -> Option<XWingPublicKey> {
        Some(self.a_dik.clone())
    }
    fn own_account(&self) -> [u8; 32] {
        [2; 32]
    }
    fn own_device(&self) -> [u8; 16] {
        [2; 16]
    }
}

fn pair(seed: u64) -> (Session, Session, Drbg, Drbg) {
    let mut ra = Drbg::new(seed, "A");
    let mut rb = Drbg::new(seed, "B");
    let a_dik = XWingSecretKey::from_seed(SecretBytes::from_array([1; 32]));
    let bob = Bob { dik: XWingSecretKey::from_seed(SecretBytes::from_array([2; 32])), spk: XWingSecretKey::from_seed(SecretBytes::from_array([3; 32])), a_dik: a_dik.public_key() };
    let to = SetupTo { mode: SetupMode::Contact, peer_account: [2; 32], peer_device: [2; 16], spk_id: 1, spk: &bob.spk.public_key(), dik_b: &bob.dik.public_key(), psk: None, body: None };
    let (a, bytes) = setup::initiate(&[1; 32], &[1; 16], &a_dik, &to, None, 0, &mut ra, &mut NoTrace).unwrap();
    let b = setup::respond(&bytes, &bob, None, 0, &mut rb, &mut NoTrace).unwrap().session;
    (a, b, ra, rb)
}

fn dm(i: u32) -> Vec<u8> {
    DeviceMessage { conv_peer: None, orig_device: None, body: DmBody::Ack }.encode().map(|mut v| {
        v.extend_from_slice(&[]);
        let _ = i;
        v
    }).unwrap()
}

fn ratchet(e: &[u8; 408]) -> RatchetEnvelope {
    match Envelope::decode(e).unwrap() {
        Envelope::Ratchet(r) => r,
        _ => unreachable!(),
    }
}

/// Bob-side decryption with a given state; returns the new state on success.
fn try_decrypt(s: &Session, e: &[u8; 408], rng: &mut Drbg) -> Option<Session> {
    let r = ratchet(e);
    let (k, h, hk) = s.open_header(&r)?;
    s.decrypt(&r, k, &h, &hk, 1, rng, &mut NoTrace).ok().map(|(s, _)| s)
}

#[test]
fn forward_secrecy_old_messages_cannot_be_decrypted_from_a_later_snapshot() {
    let (mut a, mut b, mut ra, mut rb) = pair(1);
    let mut old: Vec<[u8; 408]> = Vec::new();
    for i in 0..300 {
        // A → B (received), B → A every third message so both ratchets advance
        let e = a.encrypt(&dm(i), 1, &mut ra, &mut NoTrace).unwrap();
        b = try_decrypt(&b, &e, &mut rb).expect("B decrypts");
        old.push(e);
        if i % 3 == 0 {
            let r = b.encrypt(&dm(i), 1, &mut rb, &mut NoTrace).unwrap();
            a = try_decrypt(&a, &r, &mut ra).expect("A decrypts");
        }
    }
    // snapshot after all 300 were received: none of them decrypts again
    let snap = b.snapshot();
    let mut attacker = Drbg::new(99, "attacker");
    let opened = old.iter().filter(|e| try_decrypt(&snap, e, &mut attacker).is_some()).count();
    assert_eq!(opened, 0, "forward secrecy: {opened} old messages decrypted from the snapshot");
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Broken {
    /// The attacker also gets the real post-quantum state: measures classical healing.
    PostQuantum,
    /// The attacker also gets the real classical state: measures post-quantum healing.
    Classical,
}

/// Returns (messages to Bob after the compromise until the first one the attacker fails on,
/// round trips until then).
fn healing(broken: Broken, compromise_after: usize, seed: u64) -> (usize, usize) {
    let (mut a, mut b, mut ra, mut rb) = pair(seed);
    let mut atk_rng = Drbg::new(seed, "attacker");
    // warm up
    for i in 0..compromise_after {
        let e = a.encrypt(&dm(i as u32), 1, &mut ra, &mut NoTrace).unwrap();
        b = try_decrypt(&b, &e, &mut rb).unwrap();
        let r = b.encrypt(&dm(i as u32), 1, &mut rb, &mut NoTrace).unwrap();
        a = try_decrypt(&a, &r, &mut ra).unwrap();
    }
    let mut atk = b.snapshot();
    let mut healed_at = None;
    let mut to_bob = 0;
    // round trips completed before message i to Bob = i
    for (round_trips, i) in (0..2000u32).enumerate() {
        // A → B
        let e = a.encrypt(&dm(i), 1, &mut ra, &mut NoTrace).unwrap();
        let real_before = b.snapshot();
        b = try_decrypt(&b, &e, &mut rb).unwrap();
        to_bob += 1;
        match broken {
            Broken::PostQuantum => atk.spqr = real_before.spqr,
            Broken::Classical => atk.ec = real_before.ec,
        }
        match try_decrypt(&atk, &e, &mut atk_rng) {
            Some(s) => {
                assert!(healed_at.is_none(), "{broken:?}: the attacker decrypted message {to_bob} after failing at {healed_at:?}");
                atk = s;
            }
            None => {
                if healed_at.is_none() {
                    healed_at = Some((to_bob, round_trips));
                }
            }
        }
        // B → A; the attacker mirrors Bob's send with its own randomness
        let r = b.encrypt(&dm(i), 1, &mut rb, &mut NoTrace).unwrap();
        a = try_decrypt(&a, &r, &mut ra).unwrap();
        let _ = atk.encrypt(&dm(i), 1, &mut atk_rng, &mut NoTrace);
        if healed_at.is_some() && to_bob > healed_at.map(|h| h.0).unwrap_or(0) + 200 {
            break;
        }
    }
    healed_at.unwrap_or((usize::MAX, usize::MAX))
}

#[test]
fn post_compromise_recovery_windows() {
    let mut classical = Vec::new();
    let mut pq = Vec::new();
    for (seed, at) in [(1u64, 0usize), (2, 7), (3, 40), (4, 101), (5, 250)] {
        classical.push(healing(Broken::PostQuantum, at, seed));
        pq.push(healing(Broken::Classical, at, seed));
    }
    println!("classical healing (messages to Bob, round trips): {classical:?}");
    println!("post-quantum healing (messages to Bob, round trips): {pq:?}");
    // classical, M1b §15 as amended by M1-review D6: one round trip after the compromise; two if
    // the compromise is before the responder's first reply (Bob's first sending chain starts from
    // his signed prekey). The first point is right after setup; the others are later.
    let (at_setup, later) = classical.split_first().unwrap();
    assert!(at_setup.0 <= 3 && at_setup.1 <= 2, "classical window at setup: {at_setup:?}, at most (3, 2)");
    assert!(later.iter().all(|&w| w == (2, 1)), "classical window after the first reply: {later:?}, expected (2, 1)");
    // post-quantum: within the Braid epochs it takes to replace both of Bob's KEM secrets
    // (at most two epochs of 2 + 36 + 30 + 4 pieces, at 9 pieces per message both ways)
    assert!(pq.iter().all(|&(m, _)| m <= 40), "{pq:?}");
}
