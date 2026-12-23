//! What is dropped since there is no room to hold it does not count as seen (M1b §6.3): it is
//! taken when it comes again and there is room.

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::testkit::Drbg;
use hp_session::{Device, Event, Known};
use hp_wire::consts::{BUNDLE_MAX_LIFETIME, FRAGMENT_OBJECTS_MAX, HELD_ENVELOPES_MAX};
use hp_wire::session::{ctype, ContentObject, Envelope};

const B: [u8; 32] = [0xB; 32];
/// Later than every hold's end.
const LATER: u64 = BUNDLE_MAX_LIFETIME.as_millis() as u64 + 10;
type Env = [u8; 408];

fn dev(i: u8, account: u8) -> Device {
    Device::new([account; 32], [i; 16], XWingSecretKey::from_seed(SecretBytes::from_array([i ^ 0x55; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([i ^ 0xAA; 32])))
}
fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}
fn emits(ev: &[Event]) -> Vec<Env> {
    ev.iter().filter_map(|e| if let Event::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect()
}

struct W {
    a: Device,
    b: Device,
    ra: Drbg,
    rb: Drbg,
    tag: u64,
}

impl W {
    fn new(seed: u8) -> Self {
        let (mut a, mut b) = (dev(1, 0xA), dev(2, 0xB));
        a.known = vec![known(&b)];
        b.known = vec![known(&a)];
        Self { a, b, ra: Drbg::new(seed.into(), "A"), rb: Drbg::new(seed.into(), "B"), tag: 0 }
    }
    /// A's setup, and a text of `len` bytes in the new session.
    fn setup(&mut self) -> Vec<Env> {
        let to = known(&self.b);
        emits(&self.a.setup(&to, None, 0, &mut self.ra).unwrap())
    }
    fn text(&mut self, len: usize) -> Vec<Env> {
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: 1, parents: vec![], payload: vec![b'x'; len] };
        emits(&self.a.send_content(&B, &c, 1, &mut self.ra).unwrap())
    }
    /// B's result for each envelope, and the messages that opened.
    fn hears(&mut self, envs: &[Env], now: u64) -> (Vec<&'static str>, usize) {
        let (mut res, mut msgs) = (Vec::new(), 0);
        for e in envs {
            self.tag += 1;
            let ev = self.b.deliver(self.tag, e, now, &mut self.rb);
            res.extend(ev.iter().filter_map(|x| if let Event::Recv { tag, result } = x { (*tag == self.tag).then_some(*result) } else { None }));
            msgs += ev.iter().filter(|x| matches!(x, Event::Msg { .. })).count();
        }
        (res, msgs)
    }
    /// `n` envelopes like `like`, each of an object of its own that nobody can open.
    fn fill(&mut self, like: &Env, n: u32) {
        for i in 1..=n {
            let mut e = *like;
            // the object id of a fragment, the hint of a ratchet envelope, the content id of a chunk
            e[3..7].copy_from_slice(&i.to_be_bytes());
            assert!(Envelope::decode(&e).is_ok());
            assert_eq!(self.hears(&[e], 1).0, ["held"], "{i}");
        }
    }
}

fn all(n: usize, r: &'static str) -> Vec<&'static str> {
    vec![r; n]
}

#[test]
fn a_setup_that_found_no_room_opens_when_it_comes_again() {
    let mut w = W::new(1);
    let setup = w.setup();
    w.fill(&setup[0], FRAGMENT_OBJECTS_MAX);
    let seen = w.b.seen_envelopes();
    assert_eq!(w.hears(&setup, 2).0, all(setup.len(), "HoldFull"));
    assert_eq!(w.b.seen_envelopes(), seen);
    w.b.tick(LATER);
    let (mut r, _) = w.hears(&setup, LATER);
    assert_eq!((r.pop(), r), (Some("ok"), all(setup.len() - 1, "held")));
    assert_eq!(w.b.sessions.len(), 1);
}

#[test]
fn a_message_that_found_no_room_opens_when_it_comes_again() {
    let mut w = W::new(2);
    let setup = w.setup();
    let msg = w.text(5);
    w.fill(&msg[0], HELD_ENVELOPES_MAX);
    assert_eq!(w.hears(&msg, 2), (vec!["HoldFull"], 0));
    w.hears(&setup, 3);
    assert_eq!(w.hears(&msg, 4), (vec!["ok"], 1));
}

#[test]
fn content_that_found_no_room_opens_when_it_comes_again() {
    let mut w = W::new(3);
    let setup = w.setup();
    w.hears(&setup, 1);
    let msg = w.text(2_000);
    let (chunks, pointer): (Vec<Env>, Vec<Env>) = msg.iter().partition(|e| matches!(Envelope::decode(*e), Ok(Envelope::Chunk(_))));
    w.fill(&chunks[0], HELD_ENVELOPES_MAX);
    assert_eq!(w.hears(&chunks, 2), (all(chunks.len(), "HoldFull"), 0), "their pointer is not here");
    assert_eq!(w.hears(&pointer, 2), (vec!["ok"], 0));
    w.b.tick(LATER - 5);
    assert_eq!(w.hears(&chunks, LATER - 5), (all(chunks.len(), "held"), 1));
}

/// A chunk whose pointer is here finds room though the hold is full, but only one that the pointer
/// asks for: its content id travels in the clear, so anybody could send others for it.
#[test]
fn a_chunk_of_a_pointer_that_is_here_finds_room() {
    let mut w = W::new(4);
    let setup = w.setup();
    w.hears(&setup, 1);
    let msg = w.text(2_000);
    let (chunks, pointer): (Vec<Env>, Vec<Env>) = msg.iter().partition(|e| matches!(Envelope::decode(*e), Ok(Envelope::Chunk(_))));
    w.fill(&chunks[0], HELD_ENVELOPES_MAX);
    assert_eq!(w.hears(&pointer, 2), (vec!["ok"], 0));
    let mut forged = chunks[0];
    // index and count (M1b §6.6): the first index that the pointer does not have
    forged[18..22].copy_from_slice(&[0, chunks.len() as u8, 0xFF, 0xFF]);
    assert!(Envelope::decode(&forged).is_ok());
    assert_eq!(w.hears(&[forged], 2), (vec!["HoldFull"], 0));
    assert_eq!(w.hears(&chunks, 2), (all(chunks.len(), "held"), 1));
}

/// The chunks and the pointer of A's next text of `len` bytes (the pointer goes last; copies of the
/// setup may come before it).
fn long_text(w: &mut W, len: usize) -> (Vec<Env>, Env) {
    let msg = w.text(len);
    (msg.iter().filter(|e| matches!(Envelope::decode(*e), Ok(Envelope::Chunk(_)))).copied().collect(), *msg.last().unwrap())
}

/// The limit on what is held stands also for the chunks of pointers that are here: a contact that
/// sends pointers and all their chunks but one can't fill this device's memory and store.
#[test]
fn chunks_that_wait_for_one_that_never_comes_stay_within_a_limit() {
    let mut w = W::new(5);
    let setup = w.setup();
    w.hears(&setup, 1);
    let mut held = 0;
    for _ in 0..100 {
        let (chunks, pointer) = long_text(&mut w, 30_000);
        assert_eq!(w.hears(&[pointer], 2).0, vec!["ok"]);
        held += w.hears(&chunks[1..], 2).0.iter().filter(|r| **r == "held").count();
    }
    eprintln!("[hold] {held} chunks of 100 unfinished messages held, {} kB", held * 408 / 1000);
    assert!(held <= 2 * HELD_ENVELOPES_MAX as usize, "{held}");
}

/// A chunk's content id travels in the clear. Somebody who saw one go by sends another in its
/// place, which comes first: the message opens all the same when its own chunks are here, whether
/// its pointer came first or last.
#[test]
fn a_made_up_chunk_does_not_cost_the_message() {
    let mut lost = Vec::new();
    for pointer_first in [true, false] {
        for made_up in 0..2 {
            let mut w = W::new(6);
            let setup = w.setup();
            w.hears(&setup, 1);
            let (chunks, pointer) = long_text(&mut w, 2_000);
            let mut opened = 0;
            if pointer_first {
                opened += w.hears(&[pointer], 2).1;
            }
            if made_up == 1 {
                let mut e = chunks[0];
                e[100] ^= 1;
                w.hears(&[e], 2);
            }
            opened += w.hears(&chunks, 3).1;
            if !pointer_first {
                opened += w.hears(&[pointer], 3).1;
            }
            // and once more, as another relay would bring them
            opened += w.hears(&chunks, 4).1;
            if opened != 1 {
                lost.push((if pointer_first { "pointer first" } else { "pointer last" }, if made_up == 1 { "one made-up chunk" } else { "none made up" }, opened));
            }
        }
    }
    assert!(lost.is_empty(), "{lost:?}");
}
