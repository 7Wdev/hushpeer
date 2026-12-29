//! What is dropped since there is no room to hold it does not count as seen (M1b §6.3): it is
//! taken when it comes again and there is room.

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::testkit::Drbg;
use hp_session::{Bringer, Device, Event, Known};
use hp_wire::consts::{BUNDLE_MAX_LIFETIME, BUNDLE_MAX_LIFETIME_MAILBOX, FRAGMENT_OBJECTS_ACCOUNTS, FRAGMENT_OBJECTS_MAX, FRAGMENT_OBJECTS_PER_LINK, HELD_CHUNKS_PER_INDEX, HELD_ENVELOPES_MAX, PENDING_CONTENT_MAX, UNPROVEN_HELD_MAX};
use hp_wire::session::{ctype, ContentObject, Envelope};

const B: [u8; 32] = [0xB; 32];
/// Later than every hold's end.
const LATER: u64 = BUNDLE_MAX_LIFETIME.as_millis() as u64 + 10;
type Env = [u8; 400];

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
    /// As many objects as there are places, brought by contacts' devices over bound links, whose
    /// objects give way to nobody else's (M1b §6.4).
    fn fill_pending(&mut self, like: &Env) {
        for i in 0..FRAGMENT_OBJECTS_MAX {
            let mut e = *like;
            // the second fragment of an object of its own
            e[1..5].copy_from_slice(&(i + 1).to_be_bytes());
            self.tag += 1;
            let from = Bringer::Account([0xC0 + (i / FRAGMENT_OBJECTS_PER_LINK) as u8; 32]);
            let ev = self.b.deliver_on(self.tag, &e, 1, &mut self.rb, from, hp_session::Under::of_type(&e));
            assert!(matches!(ev[..], [Event::Recv { result: "held", .. }]), "{i}");
        }
    }
}

fn all(n: usize, r: &'static str) -> Vec<&'static str> {
    vec![r; n]
}

/// Contacts used to be able to take all the places together, and a setup then found none for as long
/// as they liked. Now a setup always finds one.
#[test]
fn a_setup_opens_with_every_contact_bringing_what_it_can() {
    let mut w = W::new(1);
    let setup = w.setup();
    w.fill_pending(&setup[1]);
    assert_eq!(w.b.pending_objects().len(), FRAGMENT_OBJECTS_ACCOUNTS as usize);
    let (mut r, _) = w.hears(&setup, 2);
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
    w.b.tick(LATER - 5, &mut w.rb);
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
    assert_eq!(w.hears(&[forged], 2), (vec!["undecryptable"], 0));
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
    let (_, here, pointers) = w.b.held_chunks();
    eprintln!("[hold] {held} chunks of 100 unfinished messages taken, {here} here, {} kB", here * 400 / 1000);
    assert!(here <= 2 * HELD_ENVELOPES_MAX as usize && (here + pointers) * 400 <= PENDING_CONTENT_MAX, "{here}");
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

/// `chunk` with one byte of its sealed part changed, a different one for each `n`.
fn made_up(chunk: &Env, n: u8) -> Env {
    let mut e = *chunk;
    e[100] ^= n + 1;
    e
}

/// While the pointer is not here, `HELD_CHUNKS_PER_INDEX` made-up chunks for one index keep the real
/// one out. It isn't seen, it isn't worth another try before the pointer is here, and then it is,
/// and opens.
#[test]
fn five_made_up_chunks_only_delay_a_message_until_its_pointer_comes() {
    let mut w = W::new(7);
    let setup = w.setup();
    w.hears(&setup, 1);
    let (chunks, pointer) = long_text(&mut w, 2_000);
    let five: Vec<Env> = (0..5).map(|n| made_up(&chunks[2], n)).collect();
    let mut want = all(HELD_CHUNKS_PER_INDEX, "held");
    want.push("HoldFull");
    assert_eq!(w.hears(&five, 2).0, want);
    let seen = w.b.seen_envelopes();
    let (res, _) = w.hears(&chunks, 2);
    assert_eq!(res.iter().map(|r| *r == "HoldFull").collect::<Vec<_>>(), (0..chunks.len()).map(|i| i == 2).collect::<Vec<_>>());
    assert_eq!(w.b.seen_envelopes(), seen + chunks.len() - 1, "the real one isn't seen");
    w.b.take_made_room();
    assert!(!w.b.room_for(&chunks[2], hp_crypto::CoverKind::Account, hp_session::Bringer::Unknown));
    assert_eq!(w.hears(&[pointer], 3), (vec!["ok"], 0));
    assert!(w.b.take_made_room() && w.b.room_for(&chunks[2], hp_crypto::CoverKind::Account, hp_session::Bringer::Unknown) && !w.b.take_made_room());
    // no made-up one stays, and none finds a way in any more
    assert_eq!(w.b.held_chunks(), (0, chunks.len() - 1, 1));
    assert_eq!(w.hears(&five, 3), (all(5, "undecryptable"), 0));
    assert_eq!(w.hears(&[chunks[2]], 3), (vec!["held"], 1));
    assert_eq!(w.b.held_chunks(), (0, 0, 0));
    assert_eq!(w.hears(&[chunks[2]], 4), (vec!["dup"], 0));
}

/// The same chunk under another index or another count isn't the author's either.
#[test]
fn a_chunk_moved_to_another_place_does_not_cost_the_message() {
    for pointer_first in [true, false] {
        let mut w = W::new(8);
        let setup = w.setup();
        w.hears(&setup, 1);
        let (chunks, pointer) = long_text(&mut w, 2_000);
        if pointer_first {
            assert_eq!(w.hears(&[pointer], 2), (vec!["ok"], 0));
        }
        let (mut place, mut count) = (chunks[0], chunks[1]);
        place[19] = 3;
        count[21] += 1;
        assert_eq!(w.hears(&[place, count], 2), (all(2, if pointer_first { "undecryptable" } else { "held" }), 0));
        let (_, mut opened) = w.hears(&chunks, 3);
        if !pointer_first {
            assert_eq!(opened, 0);
            opened += w.hears(&[pointer], 3).1;
        }
        assert_eq!(opened, 1);
    }
}

/// M1b §6.6: what a contact announces and never completes takes the room of its own contents only.
/// The one goes that got nothing new for the longest time; two of the longest always fit.
#[test]
fn unfinished_contents_cost_only_their_authors_oldest() {
    let mut w = W::new(9);
    let c_acc = [0xC; 32];
    // C, another contact of B, with a content of which one chunk is missing
    let mut c = dev(3, 0xC);
    c.known = vec![known(&w.b)];
    w.b.known.push(known(&c));
    let mut rc = Drbg::new(99, "C");
    let to = known(&w.b);
    let cs = emits(&c.setup(&to, None, 0, &mut rc).unwrap());
    let text = ContentObject { ctype: ctype::TEXT, sent_ms: 1, parents: vec![], payload: vec![b'c'; 2_000] };
    let cm = emits(&c.send_content(&B, &text, 1, &mut rc).unwrap());
    let c_chunks: Vec<Env> = cm.iter().filter(|e| matches!(Envelope::decode(*e), Ok(Envelope::Chunk(_)))).copied().collect();
    w.hears(&cs, 1);
    w.hears(&[*cm.last().unwrap()], 1);
    w.hears(&c_chunks[1..], 1);

    let setup = w.setup();
    w.hears(&setup, 1);
    // two of the longest that are possible, all but one chunk each
    let long: Vec<(Vec<Env>, Env)> = (0..2).map(|_| long_text(&mut w, u16::MAX as usize)).collect();
    for (chunks, pointer) in &long {
        w.hears(&[*pointer], 2);
        w.hears(&chunks[1..], 2);
    }
    let both = 2 * (long[0].0.len() - 1);
    assert_eq!(w.b.held_chunks(), (0, both + c_chunks.len() - 1, 3));
    // more, until the limit is reached; nothing new comes for the first long one
    let mut more = Vec::new();
    for i in 0..12u64 {
        let (chunks, pointer) = long_text(&mut w, 60_000);
        w.hears(&[pointer], 10 + i);
        w.hears(&chunks[1..], 10 + i);
        more.push(chunks);
        if i == 5 {
            assert_eq!(w.b.held_chunks().2, 9, "nothing went yet");
        }
        let (_, with, pointers) = w.b.held_chunks();
        assert!((with + pointers) * 400 <= PENDING_CONTENT_MAX + (c_chunks.len()) * 400, "{i}");
    }
    // the oldest is gone, and none of its bytes count as seen; the others of A are here but for as
    // many as had to go, and C's is untouched
    let seen = w.b.seen_envelopes();
    assert_eq!(w.hears(&long[0].0[..1], 30), (vec!["held"], 0), "without its pointer");
    assert_eq!(w.b.seen_envelopes(), seen + 1);
    assert_eq!(w.hears(&[more[11][0]], 30), (vec!["held"], 1));
    assert_eq!(w.hears(&c_chunks[..1], 30), (vec!["held"], 1));
    assert!(w.b.graphs.contains_key(&c_acc));
}

/// A pointer has an end: `BUNDLE_MAX_LIFETIME_MAILBOX` after the last new chunk of its content.
#[test]
fn a_pointer_goes_when_nothing_of_its_content_can_come_any_more() {
    let life = BUNDLE_MAX_LIFETIME_MAILBOX.as_millis() as u64;
    let mut w = W::new(10);
    let setup = w.setup();
    w.hears(&setup, 1);
    let (chunks, pointer) = long_text(&mut w, 2_000);
    w.hears(&[pointer], 10);
    // past the hold of chunks without a pointer
    w.hears(&chunks[..1], 20);
    w.b.tick(LATER + 20, &mut w.rb);
    assert_eq!(w.b.held_chunks(), (0, 1, 1), "a chunk stays as long as its pointer");
    w.hears(&chunks[1..2], LATER + 20);
    w.b.tick(LATER + 20 + life, &mut w.rb);
    assert_eq!(w.b.held_chunks(), (0, 2, 1));
    w.b.tick(LATER + 21 + life, &mut w.rb);
    assert_eq!(w.b.held_chunks(), (0, 0, 0));
}

/// What a blocked contact left unfinished doesn't open later.
#[test]
fn a_block_ends_the_contacts_unfinished_contents() {
    let mut w = W::new(11);
    let setup = w.setup();
    w.hears(&setup, 1);
    let (chunks, pointer) = long_text(&mut w, 2_000);
    w.hears(&[pointer], 2);
    w.hears(&chunks[1..], 2);
    w.b.block([0xA; 32]);
    assert_eq!(w.b.held_chunks(), (0, 0, 0));
    assert_eq!(w.hears(&chunks[..1], 3), (vec!["held"], 0));
}

/// M1a §6.9 with M1b §3.7, §6.3 to §6.5: what an unproven session has no room for is refused
/// (`HoldFull`) and takes none of the places for held envelopes, which every session shares. Once its
/// claim is proven, what was kept comes out, the rest opens when it comes again, and the session's
/// number and its bringer's share count for the account it proved to be.
#[test]
fn an_unproven_session_that_is_full_takes_no_place_from_others() {
    const C: [u8; 32] = [0xC; 32];
    let mut w = W::new(9);
    let setup = w.setup();
    assert_eq!(w.hears(&setup, 1).0.last(), Some(&"ok"));
    let (own_id, dev) = (w.a.account, w.a.device_id);
    let number = w.b.highest_number(&own_id, &dev);
    assert!(number > 0, "control");
    w.b.set_unproven([(own_id, C)].into());
    let texts: Vec<Env> = (0..UNPROVEN_HELD_MAX as usize + 5)
        .flat_map(|i| {
            let c = ContentObject { ctype: ctype::TEXT, sent_ms: 2, parents: vec![], payload: i.to_be_bytes().to_vec() };
            emits(&w.a.send_content(&B, &c, 2, &mut w.ra).unwrap())
        })
        .filter(|e| matches!(Envelope::decode(e), Ok(Envelope::Ratchet(_))))
        .collect();
    let (fit, more) = texts.split_at(UNPROVEN_HELD_MAX as usize);
    assert_eq!(w.hears(fit, 2), (all(fit.len(), "ok"), 0), "kept, and not shown");
    assert_eq!(w.hears(more, 2), (all(more.len(), "HoldFull"), 0));
    // every place for envelopes that no session here opens is still free for others
    w.fill(&more[0], HELD_ENVELOPES_MAX);

    // a piece of an object that its bound link brought
    let mut piece = setup[1];
    piece[1..5].copy_from_slice(&[7; 4]);
    w.tag += 1;
    w.b.deliver_on(w.tag, &piece, 2, &mut w.rb, Bringer::Account(own_id), hp_session::Under::of_type(&piece));
    w.b.take_made_room();
    w.b.prove(&own_id, &C);
    assert!(w.b.take_made_room(), "the caller tries what found no room again");
    assert_eq!((w.b.highest_number(&C, &dev), w.b.highest_number(&own_id, &dev)), (number, 0));
    let shown = w.b.release_proven(3).iter().filter(|e| matches!(e, Event::Msg { .. })).count();
    assert_eq!(shown, fit.len());
    assert_eq!(w.hears(more, 3), (all(more.len(), "ok"), more.len()));
}
