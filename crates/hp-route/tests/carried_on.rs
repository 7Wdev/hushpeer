//! M5a §5.4: a mailbox that has V's mailbox key from somebody else. What slot 0 doesn't say to be its
//! owner's is kept in the owner's bucket and goes on as well, as at a device that serves nobody.

use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_mint, tag, CoverKey, SecretBytes, TagKind};
use hp_route::store::{StoreKind, ITEM_SIZE};
use hp_route::{commit_of, Case, Contribution, Input, MailboxDuty, Output, PersistChange, RouteEvent, RouteParams, Router, TagSource};
use hp_wire::consts::{MAILBOX_QUOTA_PER_OWNER, MAILBOX_UNCHECKED_QUOTA};
use hp_wire::route::{msg_type, RoutePart, Reassembly};
use hp_wire::{Bundle, BundleFields, BundleKind, Frame, FrameSize, Payload};
use rand_core::Rng;
use std::collections::{BTreeMap, BTreeSet};

const T0: u64 = 1_764_000_000_000;
const MIN: u64 = 60_000;
const H: u64 = 60 * MIN;
const DAY: u64 = 24 * H;
/// A: tag key 30, devices 30 and 31. It gave the mailbox V's mailbox key, 55, as its own.
const A: [u8; 32] = [0x0A; 32];
/// The mailbox, or the device that serves nobody in its place.
const M: u8 = 7;
/// V: tag key 5, device 5.
const V: u8 = 5;

type Rows = BTreeMap<([u8; 16], Option<[u8; 32]>), Vec<u8>>;

fn key(i: u8) -> SecretBytes<32> {
    SecretBytes::from_array([i; 32])
}
fn params() -> RouteParams {
    RouteParams::production().with_min_postage(4, 4)
}
fn node_at(i: u8, p: RouteParams, duties: Vec<MailboxDuty>, now: u64) -> Router {
    let mut r = Router::new(p, now);
    r.step(Input::SetSources { own: TagSource { tag_key: key(i), device_id: [i; 16] }, duties }, now, &mut TestRng::seeded(u64::from(i)));
    r
}
/// A's duty, with V's mailbox key.
fn duty(quota: u64) -> MailboxDuty {
    MailboxDuty { owner: A, quota, owner_tag_key: key(30), prev_tag_keys: vec![], mbox_key: key(55), owner_devices: vec![[30; 16], [31; 16]], serving: true }
}
fn mailbox() -> Router {
    node_at(M, params(), vec![duty(MAILBOX_QUOTA_PER_OWNER)], T0)
}
fn dev_tag(i: u8, now: u64) -> [u8; 8] {
    tag(&key(i), TagKind::Device(&[i; 16]), now / DAY)
}
fn mbox_tag(now: u64) -> [u8; 8] {
    tag(&key(55), TagKind::Mailbox, now / DAY)
}
fn rand_tag(rng: &mut TestRng) -> [u8; 8] {
    let mut t = [0u8; 8];
    rng.fill_bytes(&mut t);
    t
}
fn secret(n: u64) -> [u8; 16] {
    let mut s = [3u8; 16];
    s[..8].copy_from_slice(&n.to_le_bytes());
    s
}

/// A bundle to device `to` (tag key and id `to`) under its cover, with the mailbox tag `mbox` in slot 1.
fn sent(to: u8, mbox: Option<[u8; 8]>, commit: [u8; 8], life_min: u32, rng: &mut TestRng, now: u64) -> Bundle {
    let tags = [dev_tag(to, now), mbox.unwrap_or_else(|| rand_tag(rng)), rand_tag(rng), rand_tag(rng), commit];
    let mut text = [0u8; 400];
    rng.fill_bytes(&mut text);
    let sealed = CoverKey::device(&key(to), &[to; 16], now / DAY).cover(&tags, &text);
    let fields = BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: (now / MIN) as u32 + life_min, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new(sealed)) };
    let mut b = Bundle::new(BundleKind::Msg, fields).unwrap();
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    b
}
/// One for V by way of its mailboxes: 30 days.
fn for_v(rng: &mut TestRng, now: u64) -> Bundle {
    let c = rand_tag(rng);
    sent(V, Some(mbox_tag(now)), c, 30 * 24 * 60, rng, now)
}

fn give(r: &mut Router, b: &Bundle, now: u64, rng: &mut TestRng) {
    r.step(Input::OracleBundle { bundle: b.clone() }, now, rng);
}

/// A whole contact; what side 0 gave, with its case.
fn contact(a: &mut Router, b: &mut Router, l: u64, now: u64, rng: &mut TestRng) -> Vec<([u8; 16], Case)> {
    let mut seen = Vec::new();
    let mut rs = [a, b];
    for r in rs.iter_mut() {
        r.step(Input::LinkUp { link: l, frame: FrameSize::S, link_secret: [7; 32], uplink: false, metered: false }, now, rng);
    }
    loop {
        let mut any = false;
        for side in 0..2 {
            for o in rs[side].step(Input::Pull { link: l, max_frames: 1000 }, now, rng) {
                match o {
                    Output::Frame { plaintext, .. } => {
                        any = true;
                        for x in rs[1 - side].step(Input::Frame { link: l, plaintext }, now, rng) {
                            if let Output::ToSession { bundle_id, .. } = x {
                                rs[1 - side].step(Input::AckProduced { bundle_id, ack_secret: None }, now, rng);
                            }
                        }
                    }
                    Output::Event(RouteEvent::Transfer { bundle_id, case, .. }) if side == 0 => seen.push((bundle_id, case)),
                    _ => {}
                }
            }
        }
        if !any {
            break;
        }
    }
    for r in rs.iter_mut() {
        r.step(Input::LinkDown { link: l }, now, rng);
    }
    seen
}

/// Device `to` has `b`, and gives its ack to `n`.
fn acked(to: u8, b: &Bundle, s: [u8; 16], n: &mut Router, now: u64, rng: &mut TestRng) {
    let mut d = node_at(to, params(), vec![], now);
    for o in d.step(Input::OracleBundle { bundle: b.clone() }, now, rng) {
        if let Output::ToSession { bundle_id, .. } = o {
            d.step(Input::AckProduced { bundle_id, ack_secret: Some(s) }, now, rng);
        }
    }
    contact(&mut d, n, 99, now, rng);
}

fn in_box(m: &Router, id: &[u8; 16]) -> bool {
    m.stores().mailbox_ids(&A).contains(id)
}
/// The copies that go on, if any do.
fn carried(m: &Router, id: &[u8; 16]) -> Option<u8> {
    m.stores().held.get(id).filter(|h| h.store == StoreKind::Relay).map(|h| h.copies)
}

fn write(r: &mut Router, rows: &mut Rows) {
    for c in r.persist_changes() {
        match c {
            PersistChange::Remove { id, mailbox } => drop(rows.remove(&(id, mailbox))),
            PersistChange::Put { id, mailbox, blob, .. } => drop(rows.insert((id, mailbox), blob)),
            PersistChange::Own { .. } => {}
        }
    }
}
/// A start with these rows, as the engine makes it: the relay's rows, the buckets', then the duties.
fn started(p: RouteParams, rows: &Rows, duties: Vec<MailboxDuty>, now: u64) -> Router {
    let mut r = Router::new(p, now);
    let mut rng = TestRng::seeded(1);
    let (relay, boxes): (Vec<_>, Vec<_>) = rows.iter().partition(|((_, o), _)| o.is_none());
    for ((_, mailbox), blob) in relay.into_iter().chain(boxes) {
        r.step(Input::Restore { blob: blob.clone(), mailbox: *mailbox }, now, &mut rng);
    }
    r.step(Input::SetSources { own: TagSource { tag_key: key(M), device_id: [M; 16] }, duties }, now, &mut rng);
    r
}

/// The gap: A gives M V's mailbox key, and M serves V not. V's bundle reaches V past M, from M
/// itself and by a stranger that M met, and A's bucket has its copy as before.
#[test]
fn a_bundle_for_v_reaches_v_past_a_mailbox_that_somebody_gave_vs_key() {
    let mut rng = TestRng::seeded(1);
    let mut m = mailbox();
    let x = for_v(&mut rng, T0);
    let id = *x.bundle_id();
    give(&mut m, &x, T0, &mut rng);
    assert_eq!((in_box(&m, &id), carried(&m, &id)), (true, Some(8)));
    let mut c = node_at(3, params(), vec![], T0);
    assert_eq!(contact(&mut m, &mut c, 2, T0 + H, &mut rng), [(id, Case::R)], "to a stranger, half of the copies");
    let mut v = node_at(V, params(), vec![], T0);
    assert_eq!(contact(&mut c, &mut v, 3, T0 + 2 * H, &mut rng), [(id, Case::D)], "and from there to V");
    let mut v2 = node_at(V, params(), vec![], T0);
    assert_eq!(contact(&mut m, &mut v2, 4, T0 + 2 * H, &mut rng), [(id, Case::D)], "and from M itself");
    assert!(in_box(&m, &id));
}

/// A real bundle of the owner's stays: under a device's tag or the account's, also one of its
/// previous set, it goes to nobody but the owner's devices.
#[test]
fn a_bundle_of_the_owners_is_not_carried_on() {
    let mut rng = TestRng::seeded(2);
    let mut m = node_at(M, params(), vec![MailboxDuty { prev_tag_keys: vec![(key(20), T0 / DAY)], owner_devices: vec![[30; 16], [31; 16], [20; 16]], ..duty(MAILBOX_QUOTA_PER_OWNER) }], T0);
    let mut ids = BTreeSet::new();
    // under the set of now, and one under the previous one (its key is 20)
    for to in [30, 20] {
        let b = sent(to, Some(mbox_tag(T0)), rand_tag(&mut rng), 30 * 24 * 60, &mut rng, T0);
        ids.insert(*b.bundle_id());
        give(&mut m, &b, T0, &mut rng);
    }
    // and one under the previous one, of a day after its end: a name the mailbox knows, unchecked
    let b = sent(20, Some(mbox_tag(T0)), rand_tag(&mut rng), 30 * 24 * 60, &mut rng, T0 + DAY);
    ids.insert(*b.bundle_id());
    give(&mut m, &b, T0, &mut rng);
    assert!(ids.iter().all(|id| in_box(&m, id) && carried(&m, id).is_none()));
    assert!(m.stores().beside.is_empty() && m.stores().used_relay == 0);
    assert_eq!(contact(&mut m, &mut node_at(3, params(), vec![], T0), 2, T0 + H, &mut rng), []);
    assert_eq!(contact(&mut m, &mut node_at(V, params(), vec![], T0), 3, T0 + H, &mut rng), []);
    let mut a = node_at(30, params(), vec![], T0);
    assert!(contact(&mut m, &mut a, 4, T0 + H, &mut rng).iter().all(|(_, c)| *c == Case::Dp));
}

/// A gets no more than before: its bucket has the same bundles in the same small part, its quota
/// holds, and its devices are given nothing of V's. What a full bucket gives up goes on all the same.
#[test]
fn the_owner_who_gave_the_key_gets_no_more() {
    let mut rng = TestRng::seeded(3);
    let most = (MAILBOX_UNCHECKED_QUOTA / ITEM_SIZE) as usize;
    for (quota, room) in [(5 * ITEM_SIZE, 5), (MAILBOX_QUOTA_PER_OWNER, most)] {
        let mut m = node_at(M, params(), vec![duty(quota)], T0);
        for _ in 0..room + 40 {
            give(&mut m, &for_v(&mut rng, T0), T0, &mut rng);
        }
        assert_eq!((m.stores().mailbox_ids(&A).len(), m.stores().unchecked_ids(&A).len()), (room, room));
        assert_eq!(m.stores().used_mailbox.get(&A), Some(&(room as u64 * ITEM_SIZE)));
        assert_eq!(m.stores().used_relay, (room + 40) as u64 * ITEM_SIZE, "and all of them go on");
        assert!(m.stores().within(&m.quotas()));
    }
    let mut m = mailbox();
    give(&mut m, &for_v(&mut rng, T0), T0, &mut rng);
    let got = contact(&mut m, &mut node_at(30, params(), vec![], T0), 2, T0 + H, &mut rng);
    assert!(got.iter().all(|(_, c)| *c == Case::R), "as any stranger: {got:?}");
}

/// The short time in which the owner's new set hasn't come: what is under it goes on too. When the set
/// is here, the bucket's copy counts as any other and goes to the owner's device, on day 20 too; one
/// that doesn't fit leaves the bucket, and goes on as before.
#[test]
fn what_came_before_the_owners_new_set_goes_on_and_is_the_owners_after_it() {
    let mut rng = TestRng::seeded(4);
    let mut m = mailbox();
    // A's new tag key is 40, and its devices' ids are the same: here device 40 for short
    let new = MailboxDuty { owner_tag_key: key(40), prev_tag_keys: vec![(key(30), T0 / DAY + 4)], owner_devices: vec![[40; 16], [30; 16]], ..duty(MAILBOX_QUOTA_PER_OWNER) };
    let x = sent(40, Some(mbox_tag(T0)), rand_tag(&mut rng), 30 * 24 * 60, &mut rng, T0);
    // the same tags with something else behind them
    let mut wrong = Bundle::new(BundleKind::Msg, BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: x.expiry(), postage_nonce: [0; 8], tags: *x.tags(), payload: Payload::Sealed(Box::new([9; 408])) }).unwrap();
    wrong.set_postage_nonce(postage_mint(wrong.bundle_id(), 4).unwrap());
    let (id, w) = (*x.bundle_id(), *wrong.bundle_id());
    for b in [&x, &wrong] {
        give(&mut m, b, T0, &mut rng);
        assert_eq!((in_box(&m, b.bundle_id()), carried(&m, b.bundle_id())), (true, Some(8)));
    }
    m.step(Input::SetDuties(vec![new]), T0 + H, &mut rng);
    assert!(in_box(&m, &id) && !m.stores().is_unchecked(&A, &id), "checked now");
    assert!(!in_box(&m, &w), "what doesn't fit goes");
    assert_eq!((carried(&m, &id), carried(&m, &w)), (Some(8), Some(8)), "nothing shows when the set came");
    m.step(Input::Tick, T0 + 20 * DAY, &mut rng);
    assert_eq!((carried(&m, &id), carried(&m, &w)), (None, None), "a relay's for 72 h");
    let got = contact(&mut m, &mut node_at(40, params(), vec![], T0 + 20 * DAY), 2, T0 + 20 * DAY, &mut rng);
    assert_eq!(got, [(id, Case::Dp)]);
}

/// Both copies are there after a restart, each with its own time, and the owner's set may come after
/// it. The ack ends both.
#[test]
fn a_restart_keeps_both_copies_and_the_ack_ends_both() {
    let mut rng = TestRng::seeded(5);
    let mut m = mailbox();
    let s = secret(9);
    let x = sent(40, Some(mbox_tag(T0)), commit_of(&s), 30 * 24 * 60, &mut rng, T0);
    let id = *x.bundle_id();
    give(&mut m, &x, T0, &mut rng);
    contact(&mut m, &mut node_at(3, params(), vec![], T0), 2, T0 + H, &mut rng);
    let mut rows = Rows::new();
    write(&mut m, &mut rows);
    assert_eq!(rows.keys().copied().collect::<Vec<_>>(), [(id, None), (id, Some(A))]);
    let left = carried(&m, &id);
    assert_eq!(left, Some(4));
    for (k, at) in [T0 + 40 * H, T0 + 73 * H, T0 + 12 * DAY].into_iter().enumerate() {
        m = started(params(), &rows, vec![duty(MAILBOX_QUOTA_PER_OWNER)], at);
        assert!(in_box(&m, &id) && m.stores().is_unchecked(&A, &id));
        assert_eq!(carried(&m, &id), left.filter(|_| k == 0), "a relay's for 72 h in all");
        write(&mut m, &mut rows);
        // `relay.db` drops what has ended by itself
        rows.retain(|(_, o), _| o.is_some() || k == 0);
        assert!(!m.persist_pending());
        assert!(m.stores().within(&m.quotas()) && m.stores().used_mailbox_total == ITEM_SIZE);
        if k == 0 {
            // the ack, at a copy of this one
            let mut m = started(params(), &rows, vec![duty(MAILBOX_QUOTA_PER_OWNER)], at);
            acked(40, &x, s, &mut m, at, &mut rng);
            assert!(m.stores().held.is_empty() && m.stores().beside.is_empty() && m.stores().mailbox_ids(&A).is_empty());
            assert_eq!(m.stores().used_mailbox_total, 0);
            write(&mut m, &mut rows.clone());
        }
    }
    // the row may also be there alone: the set comes, and A's device gets it
    assert_eq!(rows.keys().copied().collect::<Vec<_>>(), [(id, Some(A))]);
    m.step(Input::SetDuties(vec![MailboxDuty { owner_tag_key: key(40), owner_devices: vec![[40; 16]], ..duty(MAILBOX_QUOTA_PER_OWNER) }]), T0 + 12 * DAY, &mut rng);
    let got = contact(&mut m, &mut node_at(40, params(), vec![], T0 + 12 * DAY), 2, T0 + 12 * DAY, &mut rng);
    assert_eq!(got, [(id, Case::Dp)]);
}

/// M serves V too, and V's tag in the bundle is of tomorrow, while the key that A gave is one whose tag
/// is valid today. The copy in A's bucket keeps nothing from V: tomorrow it is in V's bucket, also when
/// the relay's copy is gone by then (here its header has ended).
#[test]
fn what_only_as_bucket_has_comes_into_vs_bucket_when_its_tag_is_valid() {
    const W: [u8; 32] = [0x0B; 32];
    let eve = (T0 / DAY + 1) * DAY - 10 * MIN;
    for gone in [false, true] {
        let mut rng = TestRng::seeded(6);
        let v = MailboxDuty { owner: W, owner_tag_key: key(V), mbox_key: key(77), owner_devices: vec![[V; 16]], ..duty(MAILBOX_QUOTA_PER_OWNER) };
        let mut m = node_at(M, params(), vec![duty(MAILBOX_QUOTA_PER_OWNER), v], eve);
        let mut tags = *for_v(&mut rng, eve).tags();
        tags[2] = tag(&key(77), TagKind::Mailbox, eve / DAY + 4);
        let sealed = CoverKey::device(&key(V), &[V; 16], eve / DAY).cover(&tags, &[1; 400]);
        let mut x = Bundle::new(BundleKind::Msg, BundleFields { priority: 2, hops_left: 32, copies: 1, expiry: (eve / MIN) as u32 + if gone { 5 } else { 30 * 24 * 60 }, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new(sealed)) }).unwrap();
        x.set_postage_nonce(postage_mint(x.bundle_id(), 4).unwrap());
        let id = *x.bundle_id();
        give(&mut m, &x, eve, &mut rng);
        assert_eq!((in_box(&m, &id), carried(&m, &id)), (true, Some(1)));
        m.step(Input::Tick, eve + 6 * MIN, &mut rng);
        assert_eq!((in_box(&m, &id), carried(&m, &id)), (true, (!gone).then_some(1)));
        m.step(Input::Tick, eve + 11 * MIN, &mut rng);
        assert!(in_box(&m, &id) && m.stores().mailbox_ids(&W).contains(&id), "gone: {gone}");
        assert!(!m.stores().is_unchecked(&W, &id));
        assert_eq!(carried(&m, &id), (!gone).then_some(1));
        assert_eq!(m.stores().used_mailbox_total, ITEM_SIZE);
    }
}

// ---------------------------------------------------------------- what a neighbour can tell

/// The mailbox and a device that serves nobody, each given the same.
struct Both {
    of: [Router; 2],
    rng: [TestRng; 2],
    rows: [Rows; 2],
    re: [BTreeMap<u64, Reassembly>; 2],
    compared: usize,
    in_bucket: usize,
}

impl Both {
    fn step(&mut self, i: &dyn Fn() -> Input, now: u64) {
        for k in 0..2 {
            let out = self.of[k].step(i(), now, &mut self.rng[k]);
            assert!(!out.iter().any(|o| matches!(o, Output::Frame { .. })), "frames only at a pull");
        }
    }

    /// The frames for `link`, compared: the same in number, order and every byte, but for the
    /// interest filter. The device's own go to the peer.
    fn pull(&mut self, link: u64, now: u64, what: &str) -> Vec<Vec<u8>> {
        let mut seen: [Vec<Vec<u8>>; 2] = Default::default();
        let mut frames: [Vec<Vec<u8>>; 2] = Default::default();
        for k in 0..2 {
            for o in self.of[k].step(Input::Pull { link, max_frames: 1000 }, now, &mut self.rng[k]) {
                let Output::Frame { plaintext, .. } = o else { continue };
                let filter = match Frame::decode(FrameSize::M, &plaintext).unwrap() {
                    Frame::Control(body) => {
                        let part = RoutePart::decode(&body).unwrap();
                        let kind = part.msg_type;
                        // it stays well formed, whichever of the two it is
                        self.re[k].entry(link).or_default().push(part).unwrap();
                        kind == msg_type::INTEREST
                    }
                    _ => false,
                };
                if !filter {
                    seen[k].push(plaintext.to_vec());
                }
                frames[k].push(plaintext.to_vec());
            }
        }
        assert!(seen[0] == seen[1], "{what}, link {link}: {} frames of the mailbox, {} of the other", seen[0].len(), seen[1].len());
        self.compared += seen[1].len();
        std::mem::take(&mut frames[1])
    }

    fn write(&mut self) {
        for k in 0..2 {
            write(&mut self.of[k], &mut self.rows[k]);
        }
    }

    fn restart(&mut self, p: &RouteParams, duty: Option<&MailboxDuty>, now: u64) {
        self.write();
        for k in 0..2 {
            let d = duty.filter(|_| k == 0).map(copy).into_iter().collect();
            self.of[k] = started(p.clone(), &self.rows[k], d, now);
            self.re[k].clear();
        }
    }
}

fn copy(d: &MailboxDuty) -> MailboxDuty {
    let k = |s: &SecretBytes<32>| SecretBytes::from_array(*s.expose_secret());
    MailboxDuty { owner: d.owner, quota: d.quota, owner_tag_key: k(&d.owner_tag_key), prev_tag_keys: d.prev_tag_keys.iter().map(|(x, e)| (k(x), *e)).collect(), mbox_key: k(&d.mbox_key), owner_devices: d.owner_devices.clone(), serving: d.serving }
}

/// A neighbour can't tell from what the mailbox passes on that it serves somebody: beside a device
/// that serves nobody, given the same for five days, it sends the same frames in the same order, all
/// but its interest filter. With strangers and V as neighbours, on short and long links; bundles for V
/// and others, old ones that come again, ones whose header has ended, acks, a store too small for all,
/// pauses, restarts, the owner's new set, its `MAILBOX_FETCHED`, and the end of the duty.
#[test]
fn a_neighbour_sees_what_a_device_that_serves_nobody_would_send() {
    for seed in 0..4u64 {
        let mut rng = TestRng::seeded(100 + seed);
        let p = params().with_quotas(50 << 20, 60 * ITEM_SIZE, 100 * ITEM_SIZE, 1000 * ITEM_SIZE);
        // A's set, and the next one, which knows no more of V
        let duties = [duty(MAILBOX_QUOTA_PER_OWNER), MailboxDuty { owner_tag_key: key(40), prev_tag_keys: vec![(key(30), T0 / DAY + 3)], ..duty(MAILBOX_QUOTA_PER_OWNER) }];
        let mut both = Both {
            of: [node_at(M, p.clone(), vec![copy(&duties[0])], T0), node_at(M, p.clone(), vec![], T0)],
            rng: [TestRng::seeded(seed), TestRng::seeded(seed)],
            rows: Default::default(),
            re: Default::default(),
            compared: 0,
            in_bucket: 0,
        };
        // 1 and 2: strangers; 3: V; 4: one whose uplink takes case G
        let mut peers: Vec<Router> = [1, 2, V, 4].into_iter().map(|i| node_at(i, params(), vec![], T0)).collect();
        let mut up = [false; 4];
        let mut old: Vec<(Bundle, [u8; 16], u8)> = Vec::new();
        let mut n = 0u64;
        let mut set = 0usize;
        for t in 1..=5 * 24 * 6u64 {
            let now = T0 + t * 10 * MIN;
            for x in peers.iter_mut() {
                x.step(Input::Tick, now, &mut rng);
            }
            both.step(&|| Input::Tick, now);
            let draw = |rng: &mut TestRng, of: u32| rng.next_u32() % of;
            match draw(&mut rng, 160) {
                0..=3 => {
                    up = [false; 4];
                    for (i, x) in peers.iter_mut().enumerate() {
                        x.step(Input::LinkDown { link: 1 + i as u64 }, now, &mut rng);
                    }
                    both.restart(&p, duties.get(set), now);
                    both.rng = [TestRng::seeded(t), TestRng::seeded(t)];
                }
                4..=9 => both.step(&|| Input::SetContribution(Contribution::Paused), now),
                10..=30 => both.step(&|| Input::SetContribution(Contribution::Full), now),
                31..=33 if set == 0 => {
                    set = 1;
                    for (k, d) in [vec![copy(&duties[1])], vec![]].into_iter().enumerate() {
                        both.of[k].step(Input::SetDuties(d), now, &mut both.rng[k]);
                    }
                }
                34..=40 => {
                    let all: Vec<[u8; 16]> = both.of[0].stores().mailbox_ids(&A);
                    both.step(&|| Input::MailboxFetched { owner: A, device: [30; 16], bundles: all.clone() }, now);
                }
                _ => {}
            }
            // the peers get what is new, or have a link of their own to M: those that nobody forwards
            for _ in 0..draw(&mut rng, 4) {
                n += 1;
                let s = secret(n);
                let (to, mbox) = match draw(&mut rng, 4) {
                    0 | 1 => (V, Some(mbox_tag(now + u64::from(draw(&mut rng, 5)) * DAY))),
                    2 => (90, Some(mbox_tag(now))),
                    _ => (91, None),
                };
                let b = sent(to, mbox, commit_of(&s), [30, 72 * 60, 30 * 24 * 60][draw(&mut rng, 3) as usize], &mut rng, now);
                peers[draw(&mut rng, 4) as usize].step(Input::OracleBundle { bundle: b.clone() }, now, &mut rng);
                old.push((b, s, to));
            }
            // one of before straight on a link, whatever its header says, and some acks
            let on = (0..4).find(|i| up[*i]);
            if let Some(i) = on
                && !old.is_empty()
            {
                for _ in 0..2 {
                    let (b, s, to) = &old[draw(&mut rng, old.len() as u32) as usize];
                    let pt = Frame::Bundles(Box::new(b.clone()), None).encode(FrameSize::M).unwrap();
                    both.step(&|| Input::Frame { link: 1 + i as u64, plaintext: pt.clone() }, now);
                    if draw(&mut rng, 3) == 0 {
                        let who = draw(&mut rng, 4) as usize;
                        acked(*to, b, *s, &mut peers[who], now, &mut rng);
                    }
                }
            }
            for i in 0..4 {
                let link = 1 + i as u64;
                if draw(&mut rng, 3) == 0 {
                    up[i] = !up[i];
                    let (u, secret, uplink) = (up[i], [link as u8; 32], i == 3);
                    let input = |uplink: bool| if u { Input::LinkUp { link, frame: FrameSize::M, link_secret: secret, uplink, metered: false } } else { Input::LinkDown { link } };
                    peers[i].step(input(uplink), now, &mut rng);
                    both.step(&|| input(false), now);
                    for re in &mut both.re {
                        re.remove(&link);
                    }
                }
            }
            for ms in [0u64, 3_000, 31_000] {
                let now = now + ms;
                if ms > 0 {
                    both.step(&|| Input::Tick, now);
                }
                for _ in 0..60 {
                    let mut any = false;
                    for i in (0..4).filter(|i| up[*i]) {
                        let link = 1 + i as u64;
                        for plaintext in both.pull(link, now, &format!("seed {seed}, step {t}")) {
                            any = true;
                            for o in peers[i].step(Input::Frame { link, plaintext }, now, &mut rng) {
                                if let Output::ToSession { bundle_id, .. } = o {
                                    let ack = old.iter().find(|(b, ..)| b.bundle_id() == &bundle_id).map(|(_, s, _)| *s).filter(|_| draw(&mut rng, 2) == 0);
                                    peers[i].step(Input::AckProduced { bundle_id, ack_secret: ack }, now, &mut rng);
                                }
                            }
                        }
                        for o in peers[i].step(Input::Pull { link, max_frames: 1000 }, now, &mut rng) {
                            let Output::Frame { plaintext, .. } = o else { continue };
                            any = true;
                            both.step(&|| Input::Frame { link, plaintext: plaintext.clone() }, now);
                        }
                    }
                    if !any {
                        break;
                    }
                }
            }
            both.write();
            assert!(both.of.iter().all(|r| r.stores().within(&r.quotas())));
            assert_eq!(both.of[0].stores().held.keys().collect::<Vec<_>>(), both.of[1].stores().held.keys().collect::<Vec<_>>(), "seed {seed}, step {t}");
            both.in_bucket = both.in_bucket.max(both.of[0].stores().mailbox_ids(&A).len());
            if t == 4 * 24 * 6 {
                both.step(&|| Input::DropDuty(A), now);
                set = 2;
            }
        }
        println!("seed {seed}: {} frames compared, at most {} in the bucket, {} bundles", both.compared, both.in_bucket, old.len());
        assert!(both.compared > 1000 && both.in_bucket > 50, "{} {}", both.compared, both.in_bucket);
    }
}
