use std::collections::{BTreeMap, BTreeSet, HashSet};

use hp_crypto::group as crypto;
use hp_crypto::sig::Ed25519SigningKey;
use hp_crypto::test_rng::TestRng;
use hp_wire::consts::{GROUP_KEEP, GROUP_PLAIN_LEN, GROUP_SKIP_MAX, SENDER_KEY_ROTATION, SENDER_KEY_ROTATION_MSGS};
use hp_wire::group::{group_message_ad, Arc, GroupEnvelope, GroupPart, GroupPlain, PartRoom, SenderKey};
use hp_wire::SecretKey32;
use rand_core::Rng;

use super::*;

const GROUP: [u8; 32] = [7; 32];
const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;

fn dev(i: u16) -> MemberDevice {
    let (mut account, mut device) = ([0u8; 32], [0u8; 16]);
    account[..2].copy_from_slice(&i.to_be_bytes());
    device[..2].copy_from_slice(&i.to_be_bytes());
    MemberDevice { account, device }
}

fn devs(l: impl IntoIterator<Item = u16>) -> BTreeSet<MemberDevice> {
    l.into_iter().map(dev).collect()
}

/// A writer (0) and `n` readers, who have all its chain once `keys` ran.
struct Net {
    own: Own,
    readers: BTreeMap<MemberDevice, Theirs>,
    rng: TestRng,
    now: u64,
}

impl Net {
    fn new(n: u16) -> Self {
        let mut own = Own::new(GROUP, dev(0), 1);
        own.members(&devs(0..=n), &BTreeSet::new());
        Self { own, readers: devs(1..=n).into_iter().map(|d| (d, Theirs::new(GROUP))).collect(), rng: TestRng::seeded(5), now: 1_000 * DAY }
    }

    /// Everybody who lacks a key gets it. How many that were.
    fn keys(&mut self) -> usize {
        let owed = self.own.owed();
        for d in &owed {
            self.keys_for(d);
        }
        owed.len()
    }

    fn keys_for(&mut self, d: &MemberDevice) -> Vec<Learned> {
        let keys = self.own.give(d);
        let r = self.readers.get_mut(d).unwrap();
        keys.iter().map(|k| r.learn(dev(0), k, self.now)).collect()
    }

    fn write(&mut self, content: &[u8]) -> Vec<GroupEnvelope> {
        self.own.write(content, [1; 8], [2; 4], self.now, &mut self.rng).unwrap().envelopes
    }

    /// Makes a chain if one is due, tells it, writes.
    fn say(&mut self, content: &[u8]) -> Vec<GroupEnvelope> {
        self.own.ready(1, self.now, &mut self.rng).unwrap();
        self.keys();
        self.write(content)
    }

    fn read(&mut self, d: u16, e: &GroupEnvelope) -> Opens {
        self.readers.get_mut(&dev(d)).unwrap().open(e, self.now)
    }

    fn reads(&mut self, d: u16, e: &GroupEnvelope) -> bool {
        matches!(self.read(d, e), Opens::Opened { writer, .. } if writer == dev(0))
    }
}

fn data(o: Opens) -> Vec<u8> {
    match o {
        Opens::Opened { part, .. } => part.data.to_vec(),
        o => panic!("{o:?}"),
    }
}

fn row(t: &Theirs, d: u16) -> Vec<u8> {
    t.save(&dev(d)).unwrap().to_vec()
}

/// What a member that has the writer's `SenderKey` can make of it: everything but the signature.
fn forge(k: &SenderKey, writer: &MemberDevice, n: u32, sign: &Ed25519SigningKey, content: &[u8]) -> GroupEnvelope {
    let ck = onward(&Key::from_array(*k.chain_key.expose_secret()), n - k.n);
    let hint = crypto::hint(&Key::from_array(*k.hint_key.expose_secret()), n);
    let ad = group_message_ad(&hint, &GROUP, &writer.account, &writer.device, k.generation, n);
    let part = GroupPart::cut(content, 9, [1; 8], [2; 4], PartRoom::BIG).unwrap().remove(0);
    let rest = GroupPlain::rest(&part).unwrap();
    raw(&ck, hint, &ad, &rest, sign)
}

fn raw(ck: &Key, hint: [u8; 8], ad: &[u8], rest: &[u8], sign: &Ed25519SigningKey) -> GroupEnvelope {
    let mut plain = crypto::sign_message(sign, ad, rest).as_bytes().to_vec();
    plain.extend_from_slice(rest);
    let (mk, nonce) = crypto::message_key(ck);
    let mut sealed = Box::new([0u8; GROUP_PLAIN_LEN + 16]);
    crypto::seal_message(&mk, &nonce, ad, &plain, &mut sealed[..]).unwrap();
    GroupEnvelope { arc: Arc::default(), hint, sealed }
}

fn wire(k: [u8; 32]) -> SecretKey32 {
    SecretKey32::from_bytes(k)
}

// ----------------------------------------------------------------------------------- forged ones

/// orch, 8217539445: a member has every writer's chain key. What it makes of it must not use up the
/// key of the real one.
#[test]
fn a_forged_envelope_changes_nothing_and_the_real_one_opens_after_it() {
    let mut net = Net::new(2);
    net.own.ready(1, net.now, &mut net.rng).unwrap();
    let stolen = net.own.give(&dev(2)).remove(0);
    net.keys();
    let evil = Ed25519SigningKey::from_seed(&Key::from_array([66; 32]));
    let real: Vec<GroupEnvelope> = (0..4).map(|i| net.write(&[i])[0].clone()).collect();
    let before = row(&net.readers[&dev(1)], 0);
    for n in [0, 3, 500] {
        assert_eq!(net.read(1, &forge(&stolen, &dev(0), n, &evil, b"no")), Opens::Forged, "{n}");
        assert_eq!(row(&net.readers[&dev(1)], 0), before, "{n}");
    }
    // and a number that was passed over keeps its key as well
    assert_eq!(data(net.read(1, &real[3])), [3]);
    let before = row(&net.readers[&dev(1)], 0);
    assert_eq!(net.read(1, &forge(&stolen, &dev(0), 1, &evil, b"no")), Opens::Forged);
    assert_eq!(row(&net.readers[&dev(1)], 0), before);
    for i in 0..3u8 {
        assert_eq!(data(net.read(1, &real[usize::from(i)])), [i]);
    }
}

#[test]
fn an_envelope_that_was_changed_on_its_way_opens_nowhere_and_changes_nothing() {
    let mut net = Net::new(1);
    let e = net.say(b"hello").remove(0);
    let before = row(&net.readers[&dev(1)], 0);
    for at in 0..GROUP_PLAIN_LEN + 16 {
        let mut bad = e.clone();
        bad.sealed[at] ^= 1;
        assert_eq!(net.read(1, &bad), Opens::Unknown, "{at}");
    }
    let mut bad = e.clone();
    bad.hint[0] ^= 1;
    assert_eq!(net.read(1, &bad), Opens::Unknown);
    // another group with the same members
    let mut other = Theirs::new([8; 32]);
    other.load(dev(0), &before).unwrap();
    assert_eq!(other.open(&e, net.now), Opens::Unknown);
    assert_eq!(row(&net.readers[&dev(1)], 0), before);
    // the arc isn't covered: each helper sets it
    let mut e = e;
    e.arc = Arc { from: 3, to: 9 };
    assert!(net.reads(1, &e));
    assert_eq!(net.read(1, &e), Opens::Unknown, "a second time");
}

/// A member tells the writer's chain as its own, whole or with the hint key alone. The writer's
/// messages stay the writer's.
#[test]
fn a_member_with_anothers_hint_key_takes_nothing_from_it() {
    let mut net = Net::new(2);
    net.own.ready(1, net.now, &mut net.rng).unwrap();
    let k = net.own.give(&dev(2)).remove(0);
    let evil = Ed25519SigningKey::from_seed(&Key::from_array([66; 32]));
    let sign_pub = *evil.public_key().as_bytes();
    let r = net.readers.get_mut(&dev(1)).unwrap();
    let hint_key = || wire(*k.hint_key.expose_secret());
    // told before the writer's own, so it's asked first
    let copies = [
        SenderKey { generation: 1, n: 0, chain_key: wire([9; 32]), hint_key: hint_key(), sign_pub, next_seq: 1 },
        SenderKey { generation: 2, n: 0, chain_key: wire(*k.chain_key.expose_secret()), hint_key: hint_key(), sign_pub, next_seq: 1 },
        SenderKey { generation: 3, n: 0, chain_key: wire(*k.chain_key.expose_secret()), hint_key: hint_key(), sign_pub: k.sign_pub, next_seq: 1 },
    ];
    for c in &copies {
        assert_eq!(r.learn(dev(2), c, net.now), Learned::New);
    }
    net.keys();
    for i in 0..5u8 {
        let e = net.write(&[i]).remove(0);
        assert_eq!(net.read(1, &e), Opens::Opened { writer: dev(0), part: GroupPart::cut(&[i], u64::from(i) + 1, [1; 8], [2; 4], PartRoom::BIG).unwrap().remove(0) });
    }
    // and its own under the copied hint key are its own
    let e = forge(&copies[0], &dev(2), 7, &evil, b"mine");
    assert!(matches!(net.read(1, &e), Opens::Opened { writer, .. } if writer == dev(2)));
}

#[test]
fn what_is_signed_and_cannot_be_read_uses_up_its_number() {
    let mut net = Net::new(1);
    let sign = Ed25519SigningKey::from_seed(&Key::from_array([66; 32]));
    let k = SenderKey { generation: 1, n: 0, chain_key: wire([9; 32]), hint_key: wire([8; 32]), sign_pub: *sign.public_key().as_bytes(), next_seq: 1 };
    let r = net.readers.get_mut(&dev(1)).unwrap();
    assert_eq!(r.learn(dev(3), &k, net.now), Learned::New);
    let hint = crypto::hint(&Key::from_array([8; 32]), 0);
    let ad = group_message_ad(&hint, &GROUP, &dev(3).account, &dev(3).device, 1, 0);
    let bad = raw(&Key::from_array([9; 32]), hint, &ad, &[0xFF; GROUP_PLAIN_LEN - 64], &sign);
    assert_eq!(net.read(1, &bad), Opens::Broken { writer: dev(3) });
    assert_eq!(net.read(1, &bad), Opens::Unknown);
    assert!(matches!(net.read(1, &forge(&k, &dev(3), 1, &sign, b"good")), Opens::Opened { .. }));
}

// ------------------------------------------------------------------------- lost and out of order

#[test]
fn a_long_message_opens_whichever_way_its_parts_come() {
    let mut net = Net::new(2);
    let text: Vec<u8> = (0..2_000u32).map(|i| i as u8).collect();
    let mut parts = net.say(&text);
    assert_eq!(parts.len(), 8);
    let whole: Vec<u8> = parts.clone().iter().flat_map(|e| data(net.read(1, e))).collect();
    assert_eq!(whole, text);
    parts.reverse();
    let mut back: Vec<Vec<u8>> = parts.iter().map(|e| data(net.read(2, e))).collect();
    back.reverse();
    assert_eq!(back.concat(), text);
    // too long: nothing is used up
    let seq = net.own.next_seq();
    assert_eq!(net.own.write(&[0; 2_265], [0; 8], [0; 4], net.now, &mut net.rng).unwrap_err(), ChainError::TooLong);
    assert_eq!(net.own.next_seq(), seq);
}

#[test]
fn any_order_opens_all_of_a_chain() {
    let mut net = Net::new(1);
    let mut all: Vec<GroupEnvelope> = (0..300u32).map(|i| net.say(&i.to_be_bytes()).remove(0)).collect();
    for i in (1..all.len()).rev() {
        let j = net.rng.next_u32() as usize % (i + 1);
        all.swap(i, j);
    }
    let got: BTreeSet<Vec<u8>> = all.iter().map(|e| data(net.read(1, e))).collect();
    assert_eq!(got.len(), 300);
    // nothing is left of any key but the next
    let t = net.readers.get_mut(&dev(1)).unwrap();
    assert!(t.chains.values().all(|c| c.skipped.is_empty() && c.n == 300));
    assert_eq!(t.index.len(), 64);
    assert!(all.iter().all(|e| !t.fits(&e.hint)));
}

/// Somebody who was off for a day, and rubbish that makes everybody look for it.
#[test]
fn a_long_gap_is_searched_for_and_rubbish_cannot_have_that_done_again_and_again() {
    let mut net = Net::new(1);
    let mut all: Vec<GroupEnvelope> = (0..900u32).map(|i| net.say(&i.to_be_bytes()).remove(0)).collect();
    let last = all.pop().unwrap();
    let rubbish = |net: &mut Net, i: u8| net.read(1, &GroupEnvelope { arc: Arc::default(), hint: [i; 8], sealed: Box::new([i; GROUP_PLAIN_LEN + 16]) });
    for i in 0..9 {
        assert_eq!(rubbish(&mut net, i), Opens::Unknown);
    }
    // the ninth is the last that found nothing. One that finds something isn't counted.
    assert_eq!(data(net.read(1, &all[200])), 200u32.to_be_bytes());
    assert_eq!(data(net.read(1, &all[400])), 400u32.to_be_bytes());
    assert_eq!(rubbish(&mut net, 10), Opens::Unknown);
    assert_eq!(net.read(1, &last), Opens::Unknown, "no search any more");
    // what's near, and what was passed over, needs none
    assert_eq!(data(net.read(1, &all[464])), 464u32.to_be_bytes());
    assert_eq!(data(net.read(1, &all[0])), 0u32.to_be_bytes());
    net.now += 600_000;
    assert_eq!(data(net.read(1, &last)), 899u32.to_be_bytes());
    assert_eq!(data(net.read(1, &all[700])), 700u32.to_be_bytes());
}

#[test]
fn keys_that_were_passed_over_are_kept_for_thirty_days() {
    let mut net = Net::new(1);
    let all: Vec<GroupEnvelope> = (0..5u8).map(|i| net.say(&[i]).remove(0)).collect();
    assert!(net.reads(1, &all[3]));
    net.now += ms(GROUP_KEEP) - 1;
    assert!(net.readers.get_mut(&dev(1)).unwrap().tidy(net.now).is_empty());
    assert!(net.reads(1, &all[0]));
    net.now += 1;
    assert_eq!(net.readers.get_mut(&dev(1)).unwrap().tidy(net.now), devs([0]));
    assert_eq!(net.read(1, &all[1]), Opens::Unknown);
    assert!(net.reads(1, &all[4]), "the chain itself is there still");
    net.now += ms(SENDER_KEY_ROTATION);
    assert_eq!(net.readers.get_mut(&dev(1)).unwrap().tidy(net.now), devs([0]));
    let t = &net.readers[&dev(1)];
    assert!(t.save(&dev(0)).is_none() && t.index.is_empty());
}

/// One writer that jumps ahead in chain after chain fills its own room and nobody else's.
#[test]
fn one_writer_cannot_push_out_what_another_one_wrote() {
    let mut net = Net::new(1);
    let honest: Vec<GroupEnvelope> = (0..50u8).map(|i| net.say(&[i]).remove(0)).collect();
    assert!(net.reads(1, &honest[49]));
    let sign = Ed25519SigningKey::from_seed(&Key::from_array([66; 32]));
    let first = |g: u32| SenderKey { generation: g, n: 0, chain_key: wire([g as u8; 32]), hint_key: wire([g as u8 + 100; 32]), sign_pub: *sign.public_key().as_bytes(), next_seq: 1 };
    for g in 1..=20 {
        net.now += 1;
        assert_eq!(net.readers.get_mut(&dev(1)).unwrap().learn(dev(3), &first(g), net.now), Learned::New);
        let jump = forge(&first(g), &dev(3), SENDER_KEY_ROTATION_MSGS - 1, &sign, b"x");
        assert!(matches!(net.read(1, &jump), Opens::Opened { .. }));
    }
    let t = &net.readers[&dev(1)];
    assert_eq!(t.of(&dev(3)).count(), CHAINS_MAX);
    assert_eq!(t.of(&dev(3)).map(|(_, c)| c.skipped.len()).sum::<usize>(), GROUP_SKIP_MAX as usize);
    for e in &honest[..49] {
        assert!(net.reads(1, e));
    }
    // the last of its chains are those that are left
    assert!(matches!(net.read(1, &forge(&first(20), &dev(3), 5, &sign, b"x")), Opens::Opened { .. }));
    assert_eq!(net.read(1, &forge(&first(5), &dev(3), 5, &sign, b"x")), Opens::Unknown);
}

// ------------------------------------------------------------------------------- who has a chain

#[test]
fn a_newcomer_reads_from_its_joining_on_and_nothing_before() {
    let mut net = Net::new(1);
    let old: Vec<GroupEnvelope> = (0..3u8).map(|i| net.say(&[i]).remove(0)).collect();
    net.own.members(&devs(0..=2), &BTreeSet::new());
    net.readers.insert(dev(2), Theirs::new(GROUP));
    assert!(!net.own.due(1, net.now), "nobody has to have a new key because somebody came");
    // it asks later: it gets the chain as it was when it joined
    let new: Vec<GroupEnvelope> = (3..6u8).map(|i| net.write(&[i]).remove(0)).collect();
    assert_eq!(net.read(2, &new[0]), Opens::Unknown);
    assert_eq!(net.own.owed(), devs([2]));
    let keys = net.own.give(&dev(2));
    assert_eq!((keys.len(), keys[0].n, keys[0].next_seq), (1, 3, 4));
    assert!(net.own.owed().is_empty());
    let t = net.readers.get_mut(&dev(2)).unwrap();
    assert_eq!(t.learn(dev(0), &keys[0], net.now), Learned::New);
    assert!(t.fits(&new[0].hint) && !t.fits(&old[2].hint));
    for e in &old {
        assert_eq!(net.read(2, e), Opens::Unknown);
    }
    for (e, i) in new.iter().zip(3u8..) {
        assert_eq!(data(net.read(2, e)), [i]);
    }
}

#[test]
fn a_new_chain_comes_after_every_way_out() {
    for left in [false, true] {
        let mut net = Net::new(3);
        net.say(b"1");
        let gone = if left { devs([3]) } else { BTreeSet::new() };
        net.own.members(&devs(0..=2), &gone);
        assert!(net.own.due(1, net.now));
        let e = net.say(b"2").remove(0);
        assert!(net.reads(1, &e) && net.reads(2, &e));
        assert_eq!(net.read(3, &e), Opens::Unknown, "left: {left}");
        assert!(net.own.give(&dev(3)).is_empty(), "nothing for somebody who is no member");
        assert!(!net.own.due(1, net.now));
    }
    // somebody who never had the chain costs nobody a key
    let mut net = Net::new(3);
    net.own.ready(1, net.now, &mut net.rng).unwrap();
    net.keys_for(&dev(1));
    net.write(b"1");
    net.own.members(&devs(0..=2), &BTreeSet::new());
    assert!(!net.own.due(1, net.now));
    assert_eq!(net.own.owed(), devs([2]));
}

/// Joining and leaving in turn has a writer make one chain an hour. A removal beside it doesn't wait.
#[test]
fn after_a_leave_alone_a_new_chain_comes_once_an_hour() {
    let mut net = Net::new(2);
    let turn = |net: &mut Net, left: bool| {
        net.own.members(&devs(0..=3), &BTreeSet::new());
        net.readers.entry(dev(3)).or_insert_with(|| Theirs::new(GROUP));
        net.say(b"x");
        net.own.members(&devs(0..=2), &if left { devs([3]) } else { BTreeSet::new() });
        net.own.ready(1, net.now, &mut net.rng).unwrap()
    };
    assert!(turn(&mut net, true));
    for _ in 0..5 {
        net.now += HOUR / 6;
        assert!(!turn(&mut net, true));
    }
    assert!(turn(&mut net, false), "removed");
    net.now += HOUR / 6 - 1;
    assert!(!turn(&mut net, true));
    net.now += 1;
    assert!(net.own.ready(1, net.now, &mut net.rng).unwrap(), "it was only put off");
    // left, back within the hour, and removed before it asked for a key: it has the old one still
    net.own.members(&devs(0..=3), &BTreeSet::new());
    net.say(b"x");
    net.own.members(&devs(0..=2), &devs([3]));
    assert!(!net.own.due(1, net.now));
    net.own.members(&devs(0..=3), &BTreeSet::new());
    net.own.members(&devs(0..=2), &BTreeSet::new());
    assert!(net.own.due(1, net.now));
    net.say(b"x");
    // once somebody is out who had it, a leave after that changes nothing of it
    net.own.members(&devs(0..=3), &BTreeSet::new());
    net.say(b"x");
    net.own.members(&devs([0, 1, 3]), &BTreeSet::new());
    net.own.members(&devs([0, 1]), &devs([3]));
    assert!(net.own.due(1, net.now));
}

#[test]
fn a_chain_ends_after_a_thousand_messages_or_seven_days() {
    let mut net = Net::new(1);
    let mut hints = HashSet::new();
    let mut made = 0;
    for i in 0..2_500u32 {
        made += u32::from(net.own.ready(1, net.now, &mut net.rng).unwrap());
        net.keys();
        let e = net.write(&i.to_be_bytes()).remove(0);
        assert!(hints.insert(e.hint));
        assert!(net.reads(1, &e), "{i}");
    }
    assert_eq!(made, 3);
    // a message in parts isn't cut by the end of a chain
    for _ in 0..495 {
        net.say(b"x");
    }
    assert!(!net.own.due(5, net.now) && net.own.due(6, net.now));
    assert_eq!(net.write(&[1; 1_600]).len(), 6);
    assert_eq!(net.own.chain.as_ref().unwrap().n, 6);
    net.now += ms(SENDER_KEY_ROTATION) - 1;
    assert!(!net.own.due(1, net.now));
    assert!(net.own.due(1, net.now + 1));
    // and a clock that went back can't keep one for ever
    assert!(net.own.due(1, net.now - 30 * DAY));
}

/// Whoever has no session with the writer yet reads all from the day on when the chain was made, and
/// from those before it what it was to have.
#[test]
fn who_asks_late_gets_every_chain_from_its_place_on() {
    let mut net = Net::new(2);
    let mut all = Vec::new();
    for week in 0..3u8 {
        net.own.ready(1, net.now, &mut net.rng).unwrap();
        net.keys_for(&dev(1));
        all.extend((0..5).map(|i| net.write(&[week, i]).remove(0)));
        net.now += 7 * DAY;
    }
    assert_eq!(net.own.owed(), devs([2]));
    assert_eq!(net.keys_for(&dev(2)), [Learned::New; 3]);
    assert!(net.own.owed().is_empty() && net.own.over.is_empty());
    for e in &all {
        assert!(net.reads(1, e) && net.reads(2, e));
    }
    // it asks once more, as after a new session: the present one, as it stands
    let again = net.own.give(&dev(2));
    assert_eq!((again.len(), again[0].generation, again[0].n, again[0].next_seq), (1, 3, 5, 16));
    assert_eq!(net.readers.get_mut(&dev(2)).unwrap().learn(dev(0), &again[0], net.now), Learned::Known);
}

#[test]
fn chains_that_nobody_comes_for_go() {
    let mut net = Net::new(2);
    for i in 0..40u32 {
        // somebody is removed again and again
        net.own.members(&devs([0, 1, 2, 3]), &BTreeSet::new());
        net.readers.insert(dev(3), Theirs::new(GROUP));
        net.own.ready(1, net.now, &mut net.rng).unwrap();
        net.keys_for(&dev(1));
        net.keys_for(&dev(3));
        net.write(&i.to_be_bytes());
        net.own.members(&devs([0, 1, 2]), &BTreeSet::new());
    }
    assert_eq!(net.own.over.len(), CHAINS_MAX - 1);
    let told = net.own.give(&dev(2));
    assert_eq!(told.len(), CHAINS_MAX);
    assert!(told.windows(2).all(|w| w[0].generation < w[1].generation));
    // or after the time that anybody keeps an envelope
    let mut net = Net::new(2);
    net.own.ready(1, net.now, &mut net.rng).unwrap();
    net.keys_for(&dev(1));
    net.write(b"x");
    net.now += 7 * DAY;
    net.own.ready(1, net.now, &mut net.rng).unwrap();
    assert_eq!(net.own.over.len(), 1);
    net.now += 30 * DAY - 1;
    net.own.tidy(net.now);
    assert_eq!(net.own.over.len(), 1);
    net.now += 1;
    net.own.tidy(net.now);
    assert!(net.own.over.is_empty());
    // the second one was never written with, so it has nothing for anybody, and a third comes first
    assert_eq!(net.own.owed(), devs([1, 2]));
    net.now += 7 * DAY;
    net.own.tidy(net.now);
    assert!(net.own.owed().is_empty() && net.own.due(1, net.now));
}

/// Whoever joined after the last message of a chain has nothing to get from it.
#[test]
fn a_chain_goes_that_a_newcomer_would_read_nothing_with() {
    let mut net = Net::new(1);
    net.say(b"x");
    net.own.members(&devs([0, 1, 2]), &BTreeSet::new());
    net.own.members(&devs([0, 2]), &BTreeSet::new());
    net.own.ready(1, net.now, &mut net.rng).unwrap();
    assert!(net.own.over.is_empty());
    assert_eq!(net.own.give(&dev(2)).len(), 1);
}

// ---------------------------------------------------------------------------------- what is told

#[test]
fn a_chain_told_twice_is_the_same_or_refused() {
    let mut net = Net::new(1);
    net.own.ready(1, net.now, &mut net.rng).unwrap();
    let k0 = net.own.give(&dev(1)).remove(0);
    let all: Vec<GroupEnvelope> = (0..6u8).map(|i| net.write(&[i]).remove(0)).collect();
    let k6 = net.own.give(&dev(1)).remove(0);
    assert_eq!((k0.n, k6.n), (0, 6));
    let mut t = Theirs::new(GROUP);
    assert_eq!(t.learn(dev(0), &k6, net.now), Learned::New);
    assert_eq!(t.open(&all[2], net.now), Opens::Unknown);
    // from earlier on: now those before open too, and none twice
    assert_eq!(t.learn(dev(0), &k0, net.now), Learned::New);
    assert!(t.fits(&all[2].hint));
    assert!(matches!(t.open(&all[2], net.now), Opens::Opened { .. }));
    let before = row(&t, 0);
    assert_eq!(t.learn(dev(0), &k0, net.now), Learned::Known);
    assert_eq!(t.learn(dev(0), &k6, net.now), Learned::Known);
    assert_eq!(t.open(&all[2], net.now), Opens::Unknown);
    // the same generation and signing key with other keys, on either side of the place we're at
    for n in [0, 6, 9] {
        let bad = SenderKey { generation: 1, n, chain_key: wire([9; 32]), hint_key: wire(*k0.hint_key.expose_secret()), sign_pub: k0.sign_pub, next_seq: 1 };
        assert_eq!(t.learn(dev(0), &bad, net.now), Learned::Refused);
    }
    let bad = SenderKey { generation: 1, n: 0, chain_key: wire(*k0.chain_key.expose_secret()), hint_key: wire([9; 32]), sign_pub: k0.sign_pub, next_seq: 1 };
    assert_eq!(t.learn(dev(0), &bad, net.now), Learned::Refused);
    let far = SenderKey { generation: 2, n: SENDER_KEY_ROTATION_MSGS, chain_key: wire([9; 32]), hint_key: wire([9; 32]), sign_pub: [1; 32], next_seq: 1 };
    assert_eq!(t.learn(dev(0), &far, net.now), Learned::Refused);
    assert_eq!(row(&t, 0), before);
}

/// A device that left, and comes back without its old state, counts its chains from 1 again.
#[test]
fn a_device_that_comes_back_with_a_new_store_is_read() {
    let mut net = Net::new(1);
    let old = net.say(b"old").remove(0);
    let late = net.say(b"late").remove(0);
    assert!(net.reads(1, &old));
    net.own = Own::new(GROUP, dev(0), 100);
    net.own.members(&devs(0..=1), &BTreeSet::new());
    let new = net.say(b"new").remove(0);
    assert_eq!(net.own.generation, 1);
    assert!(net.reads(1, &new) && net.reads(1, &late));
}

/// Our own new device gets what we have (`GroupChain`), and reads on from there.
#[test]
fn a_new_device_of_our_own_reads_on() {
    let mut net = Net::new(1);
    let all: Vec<GroupEnvelope> = (0..4u8).map(|i| net.say(&[i]).remove(0)).collect();
    assert!(net.reads(1, &all[0]) && net.reads(1, &all[2]));
    let mut t = Theirs::new(GROUP);
    for (d, k) in net.readers[&dev(1)].tell() {
        assert_eq!((d, k.n), (dev(0), 3));
        assert_eq!(t.learn(d, &k, net.now), Learned::New);
    }
    assert!(matches!(t.open(&all[3], net.now), Opens::Opened { .. }));
    assert_eq!(t.open(&all[1], net.now), Opens::Unknown);
}

// -------------------------------------------------------------------------------------- as stored

/// Stored after each step and read again, everything goes on as if it had stayed. *And with the state
/// that is stored before an envelope leaves, no key seals twice after a crash.*
#[test]
fn a_restart_at_any_place_changes_nothing() {
    let mut net = Net::new(3);
    let mut hints = HashSet::new();
    let mut held = Vec::new();
    for i in 0..60u8 {
        if i % 20 == 7 {
            let l = net.own.members.clone();
            net.own.members(&l.into_iter().chain([dev(0), dev(4)]).collect(), &BTreeSet::new());
        }
        if i % 20 == 11 {
            net.own.members(&devs(0..=3), &if i > 30 { devs([4]) } else { BTreeSet::new() });
        }
        net.own.ready(1, net.now, &mut net.rng).unwrap();
        net.keys_for(&dev(1));
        net.keys_for(&dev(2));
        let e = net.write(&[i]).remove(0);
        let saved = net.own.save();
        net.own = Own::load(&saved).unwrap();
        assert_eq!(net.own.save(), saved);
        assert!(hints.insert(e.hint));
        if i % 3 == 0 {
            held.push(e);
        } else {
            assert!(net.reads(1, &e));
        }
        for t in net.readers.values_mut() {
            let Some(saved) = t.save(&dev(0)) else { continue };
            let mut new = Theirs::new(GROUP);
            new.load(dev(0), &saved).unwrap();
            assert_eq!(row(&new, 0), *saved);
            assert_eq!(new.index.iter().map(|(h, _, n)| (*h, *n)).collect::<Vec<_>>(), t.index.iter().map(|(h, _, n)| (*h, *n)).collect::<Vec<_>>());
            // a second time on top of what is there
            new.load(dev(0), &saved).unwrap();
            assert_eq!(row(&new, 0), *saved);
            *t = new;
        }
        net.now += HOUR;
    }
    net.keys();
    for e in &held {
        assert!(net.reads(1, e) && net.reads(2, e) && net.reads(3, e));
    }
}

#[test]
fn a_state_that_was_cut_or_is_of_another_version_is_refused() {
    let mut net = Net::new(3);
    net.say(b"1");
    let late = net.say(b"2").remove(0);
    assert!(net.reads(1, &late));
    net.own.members(&devs(0..=2), &BTreeSet::new());
    net.own.ready(1, net.now, &mut net.rng).unwrap();
    let own = net.own.save();
    let theirs = net.readers[&dev(1)].save(&dev(0)).unwrap();
    let mut t = Theirs::new(GROUP);
    for n in 0..own.len() {
        assert!(Own::load(&own[..n]).is_err(), "{n}");
    }
    for n in 0..theirs.len() {
        assert_eq!(t.load(dev(0), &theirs[..n]), Err(Unreadable), "{n}");
    }
    let more = |v: &[u8]| [v, &[0]].concat();
    let other = |v: &[u8]| [&[SAVED + 1], &v[1..]].concat();
    for f in [&more as &dyn Fn(&[u8]) -> Vec<u8>, &other] {
        assert!(Own::load(&f(&own)).is_err() && t.load(dev(0), &f(&theirs)).is_err());
    }
    assert!(t.chains.is_empty() && t.index.is_empty());
    // no count makes room for more than there is
    let mut huge = theirs.to_vec();
    huge[1..5].fill(0xFF);
    assert!(t.load(dev(0), &huge).is_err());
}

// ------------------------------------------------------------------------------------ all at once

/// Members come and go, keys and envelopes are late, lost for a while or mixed up. *Each message opens
/// for exactly those who were members when it was written.*
#[test]
fn who_was_a_member_reads_it_and_nobody_else() {
    for seed in 0..if cfg!(debug_assertions) { 3 } else { 30 } {
        let mut net = Net::new(12);
        net.rng = TestRng::seeded(seed);
        let mut members = devs(0..=12);
        let mut sent: Vec<(GroupEnvelope, BTreeSet<MemberDevice>)> = Vec::new();
        // each reader's envelopes that haven't come yet
        let mut due: Vec<(MemberDevice, usize)> = Vec::new();
        let mut opened: BTreeSet<(MemberDevice, usize)> = BTreeSet::new();
        // nobody who is out comes back here: what it reads then is what the test above says
        let mut fresh = 13u16;
        for _ in 0..400 {
            match net.rng.next_u32() % 10 {
                0 => {
                    members.insert(dev(fresh));
                    net.readers.insert(dev(fresh), Theirs::new(GROUP));
                    fresh += 1;
                    net.own.members(&members, &BTreeSet::new());
                }
                1 if members.len() > 4 => {
                    let out = *members.iter().nth(1 + net.rng.next_u32() as usize % (members.len() - 1)).unwrap();
                    members.remove(&out);
                    net.own.members(&members, &BTreeSet::new());
                }
                2..=4 => {
                    let to: Vec<MemberDevice> = net.own.owed().into_iter().collect();
                    if !to.is_empty() {
                        let d = to[net.rng.next_u32() as usize % to.len()];
                        net.keys_for(&d);
                    }
                }
                5..=6 => {
                    let mut to = members.clone();
                    to.remove(&dev(0));
                    let e = net.write(b"text").remove(0);
                    due.extend(net.readers.keys().map(|d| (*d, sent.len())));
                    sent.push((e, to));
                }
                _ if !due.is_empty() => {
                    let i = net.rng.next_u32() as usize % due.len();
                    let (d, at) = due[i];
                    let r = net.readers.get_mut(&d).unwrap();
                    if matches!(r.open(&sent[at].0, net.now), Opens::Opened { .. }) {
                        due.swap_remove(i);
                        assert!(opened.insert((d, at)));
                    }
                }
                _ => {}
            }
            net.now += 20 * 60_000;
        }
        net.keys();
        net.now += HOUR;
        for (d, at) in due {
            let r = net.readers.get_mut(&d).unwrap();
            if matches!(r.open(&sent[at].0, net.now), Opens::Opened { .. }) {
                assert!(opened.insert((d, at)));
            }
        }
        assert!(sent.len() > 50 && opened.len() > 300, "{seed}: {} and {}", sent.len(), opened.len());
        for (at, (_, to)) in sent.iter().enumerate() {
            for d in net.readers.keys() {
                let has = opened.contains(&(*d, at));
                // whoever was removed before it asked for its key has none, and needs none
                assert!(has <= to.contains(d), "{seed}: {at} opened by somebody who was no member");
                assert!(has || !to.contains(d) || !members.contains(d), "{seed}: {at} missed");
            }
        }
    }
}

/// What it costs, for the report: `cargo test --release -p hp-group chain::tests::cost -- --ignored --nocapture`.
#[test]
#[ignore = "a measurement"]
fn cost() {
    use std::time::Instant;
    let mut net = Net::new(1);
    let mut all = Vec::new();
    let t = Instant::now();
    for i in 0..900u32 {
        all.push(net.say(&i.to_be_bytes()).remove(0));
    }
    println!("write: {:?} each", t.elapsed() / 900);
    let r = net.readers.get_mut(&dev(1)).unwrap();
    // all others write as well
    let t = Instant::now();
    for i in 2..500u16 {
        let k = SenderKey { generation: 1, n: 0, chain_key: wire([i as u8; 32]), hint_key: SecretKey32::from_bytes([(i >> 8) as u8 ^ 0x55; 32]), sign_pub: [i as u8; 32], next_seq: 1 };
        r.learn(dev(i), &k, 0);
    }
    println!("498 chains taken in: {:?}", t.elapsed());
    let t = Instant::now();
    for e in &all[..500] {
        assert!(matches!(r.open(e, net.now), Opens::Opened { .. }));
    }
    println!("open: {:?} each", t.elapsed() / 500);
    let t = Instant::now();
    assert!(matches!(r.open(&all[899], net.now), Opens::Opened { .. }));
    println!("open after a gap of 400, with a search in 498 chains: {:?}", t.elapsed());
    let t = Instant::now();
    r.open(&GroupEnvelope { arc: Arc::default(), hint: [1; 8], sealed: Box::new([0; GROUP_PLAIN_LEN + 16]) }, net.now);
    println!("rubbish: {:?}", t.elapsed());
    println!("rows: {} B with 399 kept keys, own {} B", r.save(&dev(0)).unwrap().len(), net.own.save().len());
}

/// The envelope that the reference made from the text of the layouts alone (`orch/ref-sessions`
/// 5b174fbf, `m5b-layouts.txt`, row 2.2): ours is the same to the last byte, and opens.
#[test]
fn an_envelope_is_the_references() {
    // its made-up inputs are ascending bytes
    fn up<const N: usize>(first: u8) -> [u8; N] {
        core::array::from_fn(|i| first.wrapping_add(i as u8))
    }
    fn hex(s: &str) -> Vec<u8> {
        (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap()).collect()
    }
    let (group, writer) = (up::<32>(0x70), MemberDevice { account: up(0xB0), device: up(0xD0) });
    let mut own = Own::new(group, writer, 7);
    own.members(&devs([1]), &BTreeSet::new());
    let saved = own.save();
    // the same state with the reference's chain in it, at generation 3 and number 5
    let at = saved.len() - 5;
    let mut v = saved[..at].to_vec();
    let generation = 1 + 32 + 48 + 8;
    v[generation..generation + 4].copy_from_slice(&3u32.to_be_bytes());
    v.push(1);
    v.extend_from_slice(&0u32.to_be_bytes());
    v.extend_from_slice(&3u32.to_be_bytes());
    v.extend_from_slice(&5u32.to_be_bytes());
    v.extend_from_slice(&0u64.to_be_bytes());
    v.extend_from_slice(&up::<32>(0x11));
    v.extend_from_slice(&up::<32>(0x22));
    v.push(1);
    v.extend_from_slice(&up::<32>(0x33));
    v.extend_from_slice(&0u32.to_be_bytes());
    let mut own = Own::load(&v).unwrap();
    let key = own.give(&dev(1)).remove(0);
    assert_eq!(key.sign_pub[..], hex("4e30e537da0d74adc0642b2c330da7732994c460585e39a70a1dd511a608c47b"));
    let e = own.write(&hex("0168656c6c6f2067726f7570"), up(5), hex("ac6e8181").try_into().unwrap(), 0, &mut TestRng::seeded(1)).unwrap().envelopes.remove(0);
    assert_eq!(e.hint[..], hex("75ed0e2a6dd0ffd9"));
    // `E` is a hash of all of it but the arc
    assert_eq!(crypto::envelope_name(&e.without_arc())[..], hex("bc58d1899d1cc8bd1f687f8523c7f222"));
    let next = own.give(&dev(1)).remove(0);
    assert_eq!((next.n, &next.chain_key.expose_secret()[..]), (6, &hex("16e4e3c3d0f877f33d8958a71d1aa4089b3d54395f9d7ccbf39085f8b03a958d")[..]));
    let mut t = Theirs::new(group);
    assert_eq!(t.learn(writer, &key, 0), Learned::New);
    assert_eq!(data(t.open(&e, 0)), hex("0168656c6c6f2067726f7570"));
}
