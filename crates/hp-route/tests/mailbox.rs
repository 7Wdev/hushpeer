//! M5a §5 (step 6d, the router side): mailbox duty by owner and quota (§5.4, test M3), own
//! listen tags apart from the duties' tags (§5.4, §6.4), and the Q5 rules for a sender's own
//! bundle handed to a mailbox (§5.3 items 1–6, test M8).

use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_mint, tag, CoverKey, SecretBytes, TagKind};
use hp_route::router::tag_positions;
use hp_route::store::{StoreKind, ITEM_SIZE};
use hp_route::{drawn_expiry_ms, Case, Input, MailboxAnswer, MailboxDuty, Output, PersistChange, RouteEvent, RouteParams, Router, TagSource};
use hp_wire::consts::{BUNDLE_MAX_LIFETIME_MAILBOX, MAILBOX_QUOTA_PER_OWNER, MBOX_EXPIRY_JITTER, MBOX_HANDOVER_SKIP};
use hp_wire::{Bundle, BundleFields, BundleKind, FrameSize, Payload};

const T0: u64 = 1_764_000_000_000;
/// The owner account O: devices 5 and 6 under tag key 5, mailbox key 55.
const O: [u8; 32] = [0x0A; 32];

fn params() -> RouteParams {
    RouteParams::production().with_min_postage(4, 4)
}

fn key(i: u8) -> SecretBytes<32> {
    SecretBytes::from_array([i; 32])
}

fn duty(owner: [u8; 32], i: u8, quota: u64) -> MailboxDuty {
    MailboxDuty { owner, quota, owner_tag_key: key(i), prev_tag_keys: vec![], mbox_key: key(i.wrapping_add(50)), owner_devices: vec![[i; 16], [i.wrapping_add(1); 16]], serving: true }
}

fn node_with(i: u8, p: RouteParams, duties: Vec<MailboxDuty>) -> Router {
    let mut r = Router::new(p, T0);
    let mut rng = TestRng::seeded(u64::from(i));
    r.step(Input::SetSources { own: TagSource { tag_key: key(i), device_id: [i; 16] }, duties }, T0, &mut rng);
    r
}

fn node(i: u8, duties: Vec<MailboxDuty>) -> Router {
    node_with(i, params(), duties)
}

/// O's mailbox node M (device 7).
fn mailbox() -> Router {
    node(7, vec![duty(O, 5, MAILBOX_QUOTA_PER_OWNER)])
}

fn dev_tag(i: u8, now: u64) -> [u8; 8] {
    tag(&key(i), TagKind::Device(&[i; 16]), now / 86_400_000)
}

fn mbox_tag(i: u8, now: u64) -> [u8; 8] {
    tag(&key(i.wrapping_add(50)), TagKind::Mailbox, now / 86_400_000)
}

fn rand_tag(rng: &mut TestRng) -> [u8; 8] {
    let mut t = [0u8; 8];
    rand_core::Rng::fill_bytes(rng, &mut t);
    t
}

/// The payload of a bundle with these tags: for slot 0 = a tag of an account with key `key(i)`, on a
/// day around `now`, an envelope under the cover for it; for any other tag just bytes.
fn payload(tags: &[[u8; 8]; 5], seed: u8, now: u64) -> [u8; 408] {
    let e = now / 86_400_000;
    for i in 0..=u8::MAX {
        for ep in e - 34..=e + 4 {
            if tag(&key(i), TagKind::Account, ep) == tags[0] {
                return CoverKey::account(&key(i), ep).cover(tags, &[seed; 400]);
            }
            for d in [i, i.wrapping_add(1), i.wrapping_add(2), i.wrapping_add(3), i.wrapping_sub(1)] {
                if tag(&key(i), TagKind::Device(&[d; 16]), ep) == tags[0] {
                    return CoverKey::device(&key(i), &[d; 16], ep).cover(tags, &[seed; 400]);
                }
            }
        }
    }
    [seed; 408]
}

fn bundle(tags: [[u8; 8]; 5], seed: u8, copies: u8, priority: u8, now: u64) -> Bundle {
    let mut b = Bundle::new(
        BundleKind::Msg,
        BundleFields { priority, hops_left: 32, copies, expiry: (now / 60_000) as u32 + 72 * 60, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new(payload(&tags, seed, now))) },
    )
    .unwrap();
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    b
}

/// A bundle from the sender to O's device 5, with O's mailbox tag in slot 1.
fn to_owner(seed: u8, rng: &mut TestRng, now: u64) -> Bundle {
    bundle([dev_tag(5, now), mbox_tag(5, now), rand_tag(rng), rand_tag(rng), rand_tag(rng)], seed, 8, 2, now)
}

/// A bundle for nobody on these links (carried by case R).
fn stray(seed: u8, rng: &mut TestRng, now: u64) -> Bundle {
    bundle([rand_tag(rng), rand_tag(rng), rand_tag(rng), rand_tag(rng), rand_tag(rng)], seed, 8, 2, now)
}

fn up(rs: &mut [&mut Router; 2], l: u64, now: u64, rng: &mut TestRng) {
    for r in rs.iter_mut() {
        r.step(Input::LinkUp { link: l, frame: FrameSize::S, link_secret: [7; 32], uplink: false, metered: false }, now, rng);
    }
}

/// One round on link `l`: each side pulls up to `max[side]` frames and the other takes them.
/// Transfers go to `seen` as (side, id, case). Returns whether any frame went.
fn round(rs: &mut [&mut Router; 2], l: u64, now: u64, rng: &mut TestRng, max: [usize; 2], seen: &mut Vec<(usize, [u8; 16], Case)>) -> bool {
    let mut any = false;
    for side in 0..2 {
        for o in rs[side].step(Input::Pull { link: l, max_frames: max[side] }, now, rng) {
            match o {
                Output::Frame { plaintext, .. } => {
                    any = true;
                    for b in rs[1 - side].step(Input::Frame { link: l, plaintext }, now, rng) {
                        if let Output::ToSession { bundle_id, .. } = b {
                            rs[1 - side].step(Input::DecryptFailed { bundle_id }, now, rng);
                        }
                    }
                }
                Output::Event(RouteEvent::Transfer { bundle_id, case, .. }) => seen.push((side, bundle_id, case)),
                _ => {}
            }
        }
    }
    any
}

/// Rounds until neither side sends.
fn settle(rs: &mut [&mut Router; 2], l: u64, now: u64, rng: &mut TestRng) -> Vec<(usize, [u8; 16], Case)> {
    let mut seen = Vec::new();
    for _ in 0..300 {
        if !round(rs, l, now, rng, [1000, 1000], &mut seen) {
            break;
        }
    }
    seen
}

/// A whole contact: link up, settle, link down.
fn contact(rs: &mut [&mut Router; 2], l: u64, now: u64, rng: &mut TestRng) -> Vec<(usize, [u8; 16], Case)> {
    up(rs, l, now, rng);
    let seen = settle(rs, l, now, rng);
    for r in rs.iter_mut() {
        r.step(Input::LinkDown { link: l }, now, rng);
    }
    seen
}

/// The ids side 0 sent, in order.
fn sent_by_0(seen: &[(usize, [u8; 16], Case)]) -> Vec<([u8; 16], Case)> {
    seen.iter().filter(|t| t.0 == 0).map(|t| (t.1, t.2)).collect()
}

// ------------------------------------------------------------------------------------------ M8

/// M8, rule 1 and 6: an own bundle that matches the neighbour only in a mailbox slot is case
/// `Dm`; alone on the link it is handed over at once (the same instant: no hold, no delay) and
/// the mailbox keeps it in O's bucket.
#[test]
fn m8_alone_on_a_link_an_own_bundle_for_a_mailbox_goes_at_once_by_dm() {
    let mut rng = TestRng::seeded(1);
    let (mut s, mut m) = (node(1, vec![]), mailbox());
    let x = to_owner(1, &mut rng, T0);
    let id = *x.bundle_id();
    s.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    let seen = contact(&mut [&mut s, &mut m], 1, T0, &mut rng);
    assert_eq!(sent_by_0(&seen), vec![(id, Case::Dm)], "the first and only bundle sent, by Dm");
    assert_eq!(m.stores().held.get(&id).map(|h| h.store), Some(StoreKind::Mailbox(O)), "held in O's bucket");
}

/// M8, rule 2: in case `Dm` the bundle is not placed by `place_own`: a bundle made while a plan
/// is queued joins the carried half, not the own half.
#[test]
fn m8_dm_is_queued_as_carried_not_placed_by_place_own() {
    let mut rng = TestRng::seeded(2);
    let (mut s, mut m) = (node(1, vec![]), mailbox());
    for i in 0..12u8 {
        let b = stray(10 + i, &mut rng, T0);
        s.step(Input::Own { bundle: b, ack_secret: None }, T0, &mut rng);
        let b = stray(40 + i, &mut rng, T0);
        s.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
    }
    let now = T0 + 5_000;
    up(&mut [&mut s, &mut m], 1, now, &mut rng);
    let mut seen = Vec::new();
    for _ in 0..500 {
        round(&mut [&mut s, &mut m], 1, now, &mut rng, [1, 1000], &mut seen);
        if sent_by_0(&seen).len() >= 6 {
            break;
        }
    }
    let (d, own, oth) = s.queued(1);
    assert!(own > 0 && oth > 0, "a plan is still queued: {d} {own} {oth}");
    let x = to_owner(1, &mut rng, now);
    let id = *x.bundle_id();
    s.step(Input::Own { bundle: x, ack_secret: None }, now, &mut rng);
    assert_eq!(s.queued(1), (d, own, oth + 1), "queued with the carried bundles");
    let seen = settle(&mut [&mut s, &mut m], 1, now, &mut rng);
    assert!(sent_by_0(&seen).contains(&(id, Case::Dm)), "sent by Dm: {:?}", sent_by_0(&seen));
}

/// M8, rule 2: the place among the carried bundles of its class is a draw from the router's
/// `Rng`, so it changes from run to run.
#[test]
fn m8_dm_takes_a_random_place_among_the_carried_bundles_of_its_class() {
    let mut places = std::collections::BTreeSet::new();
    for seed in 0..16u64 {
        let mut rng = TestRng::seeded(100 + seed);
        let (mut s, mut m) = (node(1, vec![]), mailbox());
        // five carried bundles first, so that the link is past its first MBOX_HANDOVER_SKIP
        for i in 0..5u8 {
            let b = stray(10 + i, &mut rng, T0);
            s.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
        }
        let t1 = T0 + 5_000;
        up(&mut [&mut s, &mut m], 1, t1, &mut rng);
        let first = settle(&mut [&mut s, &mut m], 1, t1, &mut rng);
        assert!(sent_by_0(&first).len() >= MBOX_HANDOVER_SKIP as usize);
        // six carried bundles for M's own device, queued once their mix delay ends
        let mut ds = Vec::new();
        for i in 0..6u8 {
            let b = bundle([dev_tag(7, t1), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 60 + i, 1, 2, t1);
            ds.push(*b.bundle_id());
            s.step(Input::OracleBundle { bundle: b }, t1, &mut rng);
        }
        let t2 = t1 + 2_100;
        s.step(Input::Tick, t2, &mut rng);
        let x = to_owner(1, &mut rng, t2);
        let id = *x.bundle_id();
        s.step(Input::Own { bundle: x, ack_secret: None }, t2, &mut rng);
        let seen = sent_by_0(&settle(&mut [&mut s, &mut m], 1, t2, &mut rng));
        let at = seen.iter().position(|t| *t == (id, Case::Dm)).unwrap_or_else(|| panic!("x sent by Dm: {seen:?}"));
        places.insert(seen[..at].iter().filter(|t| ds.contains(&t.0)).count());
    }
    assert!(places.len() >= 3, "a random place among the six: {places:?}");
}

/// M8, rule 3: while other bundles are queued for the link, the `Dm` bundle is not among the
/// first `MBOX_HANDOVER_SKIP` (4) bundles sent on it.
#[test]
fn m8_on_a_busy_link_dm_is_not_among_the_first_four() {
    for seed in 0..8u64 {
        let mut rng = TestRng::seeded(200 + seed);
        let (mut s, mut m) = (node(1, vec![]), mailbox());
        for i in 0..10u8 {
            let b = stray(10 + i, &mut rng, T0);
            s.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
        }
        let x = to_owner(1, &mut rng, T0);
        let id = *x.bundle_id();
        s.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
        let seen = sent_by_0(&contact(&mut [&mut s, &mut m], 1, T0 + 5_000, &mut rng));
        let at = seen.iter().position(|t| *t == (id, Case::Dm)).unwrap_or_else(|| panic!("x sent by Dm: {seen:?}"));
        assert!(at >= MBOX_HANDOVER_SKIP as usize, "seed {seed}: sent {at}th of {}", seen.len());
        assert_eq!(seen.len(), 11, "everything still goes");
    }
}

/// M8, rule 4: once the mailbox device holds the bundle through another carrier (its summary
/// lists it: orch's "an ack from the mailbox device"), the sender does not hand it over directly.
/// The carrier's own handover to the mailbox is plain case D.
#[test]
fn m8_after_another_carrier_took_a_copy_it_is_not_sent_directly() {
    let mut rng = TestRng::seeded(4);
    let (mut s, mut c, mut m) = (node(1, vec![]), node(3, vec![]), mailbox());
    let x = to_owner(1, &mut rng, T0);
    let id = *x.bundle_id();
    s.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    let seen = contact(&mut [&mut s, &mut c], 1, T0, &mut rng);
    assert!(sent_by_0(&seen).contains(&(id, Case::R)), "carrier C takes a copy");
    let seen = contact(&mut [&mut c, &mut m], 2, T0 + 5_000, &mut rng);
    assert!(sent_by_0(&seen).contains(&(id, Case::D)), "C hands its copy to the mailbox by D: {seen:?}");
    assert!(m.holds(&id));
    let seen = contact(&mut [&mut s, &mut m], 3, T0 + 10_000, &mut rng);
    assert!(!sent_by_0(&seen).iter().any(|t| t.0 == id), "no extra direct copy: {seen:?}");
}

/// M8, rule 5: a bundle's expiry is its lifetime minus a jitter drawn uniformly from 0 to
/// `MBOX_EXPIRY_JITTER`; never later than without it, never more than 6 h earlier. With and
/// without mailbox tags alike; a shorter lifetime loses a twelfth of itself at most.
#[test]
fn m8_a_bundles_expiry_has_the_jitter() {
    let (day, jitter) = (86_400_000, MBOX_EXPIRY_JITTER.as_millis() as u64);
    for (life, j) in [(BUNDLE_MAX_LIFETIME_MAILBOX.as_millis() as u64, jitter), (3 * day, jitter), (day, jitter / 3)] {
        the_jitter_of(life, j);
    }
}

fn the_jitter_of(life: u64, j: u64) {
    let mut rng = TestRng::seeded(5);
    let base = T0 + life;
    let v: Vec<u64> = (0..4000).map(|_| drawn_expiry_ms(base, life, &mut rng)).collect();
    assert!(v.iter().all(|e| (base - j..=base).contains(e)), "within [lifetime − 6 h, lifetime]");
    let (lo, hi) = (*v.iter().min().unwrap(), *v.iter().max().unwrap());
    assert!(lo < base - j + j / 50 && hi > base - j / 50, "spread over the whole range: {} {}", base - lo, base - hi);
    let mean = v.iter().map(|e| base - e).sum::<u64>() / v.len() as u64;
    assert!(mean.abs_diff(j / 2) < j / 20, "uniform: mean {mean}");
    let mins: std::collections::BTreeSet<u64> = v.iter().map(|e| e / 60_000).collect();
    assert!(mins.len() as u64 > j / 72_000, "the minute differs from bundle to bundle");
    let mut again = TestRng::seeded(5);
    assert_eq!(drawn_expiry_ms(base, life, &mut again), v[0], "a draw from the injected Rng");
}

/// M8: a match on the owner's device tag is case D as before, delivered at once, own first.
#[test]
fn m8_a_match_on_the_owners_device_tag_is_still_delivered_at_once() {
    let mut rng = TestRng::seeded(6);
    let mut s = node(1, vec![]);
    let mut d5 = Router::new(params(), T0);
    d5.step(Input::SetSources { own: TagSource { tag_key: key(5), device_id: [5; 16] }, duties: vec![] }, T0, &mut rng);
    for i in 0..10u8 {
        let b = stray(10 + i, &mut rng, T0);
        s.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
    }
    let y = to_owner(1, &mut rng, T0);
    let id = *y.bundle_id();
    s.step(Input::Own { bundle: y, ack_secret: None }, T0, &mut rng);
    let seen = sent_by_0(&contact(&mut [&mut s, &mut d5], 1, T0 + 5_000, &mut rng));
    assert_eq!(seen.first(), Some(&(id, Case::D)), "{seen:?}");
}

// ------------------------------------------------------------------------- owner and quota

/// §5.4: the owner's bucket has `min(asked, MAILBOX_QUOTA_PER_OWNER)`: a larger ask is clamped,
/// never honoured; a smaller one is kept; a duty set again with a smaller quota trims the bucket.
#[test]
fn a_larger_ask_is_clamped_and_a_lower_quota_trims_the_bucket() {
    let mut rng = TestRng::seeded(7);
    let per_owner = 5 * ITEM_SIZE;
    let p = params().with_quotas(50 << 20, 200 << 20, per_owner, 1000 * ITEM_SIZE);
    let mut m = node_with(7, p, vec![duty(O, 5, 50 * ITEM_SIZE)]);
    assert_eq!(m.mailbox_quota(&O), Some(per_owner), "clamped");
    assert_eq!(m.mailbox_ask(&[0x0B; 32], 50 * ITEM_SIZE), MailboxAnswer::Accept { quota: per_owner });
    assert_eq!(m.mailbox_ask(&[0x0B; 32], 3 * ITEM_SIZE), MailboxAnswer::Accept { quota: 3 * ITEM_SIZE });
    for i in 0..20u8 {
        let b = to_owner(i, &mut rng, T0);
        m.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
    }
    let held = |m: &Router| m.stores().held.values().filter(|h| h.store == StoreKind::Mailbox(O)).count() as u64;
    assert_eq!(held(&m), 5);
    assert_eq!(m.stores().used_mailbox.get(&O), Some(&per_owner));
    assert!(m.stores().within(&m.quotas()));
    m.step(Input::SetDuties(vec![duty(O, 5, 3 * ITEM_SIZE)]), T0, &mut rng);
    assert_eq!(m.mailbox_quota(&O), Some(3 * ITEM_SIZE));
    assert_eq!(held(&m), 3, "trimmed to the new quota");
    assert!(m.stores().within(&m.quotas()));
}

/// Test M3: 100 000 random bundles over 8 owners on a mailbox with a small total cap keep the
/// relay-store invariant of M1a §3.3 (per bucket `used = Σ charged`, `used ≤ quota`; in total
/// `used = Σ used ≤ cap`); a ninth owner past the cap is answered `full`, an owner already served
/// keeps its quota.
#[test]
fn m3_quotas_hold_over_100000_random_bundles_and_a_ninth_owner_is_full() {
    let mut rng = TestRng::seeded(8);
    let (per_owner, cap) = (40 * ITEM_SIZE, 200 * ITEM_SIZE);
    // slot 0 names nobody: they go on as well, and a small relay store is enough for that
    let p = params().with_quotas(50 << 20, cap, per_owner, cap);
    let owners: Vec<[u8; 32]> = (0..8u8).map(|i| [0x10 + i; 32]).collect();
    let asks = [10, 25, 40, 60, 100, 30, 15, 45];
    let duties: Vec<MailboxDuty> = owners.iter().enumerate().map(|(i, o)| duty(*o, 100 + 2 * i as u8, asks[i] * ITEM_SIZE)).collect();
    let mut m = node_with(7, p, duties);
    let ninth = [0x99; 32];
    assert!(matches!(m.mailbox_ask(&ninth, per_owner), MailboxAnswer::Accept { .. }), "room before the cap");
    let mut now = T0;
    for n in 0..100_000u32 {
        let o = (rand_core::Rng::next_u32(&mut rng) % 8) as u8;
        let mut tags = [[0u8; 8]; 5];
        for t in tags.iter_mut() {
            *t = rand_tag(&mut rng);
        }
        tags[(n % 4) as usize] = tag(&key(100 + 2 * o + 50), TagKind::Mailbox, now / 86_400_000);
        let mut seed = [0u8; 408];
        seed[..4].copy_from_slice(&n.to_be_bytes());
        let prio = (rand_core::Rng::next_u32(&mut rng) % 8) as u8;
        let mut b = Bundle::new(BundleKind::Msg, BundleFields { priority: prio, hops_left: 32, copies: 1, expiry: (now / 60_000) as u32 + 72 * 60, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new(seed)) }).unwrap();
        b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
        m.step(Input::OracleBundle { bundle: b }, now, &mut rng);
        if n % 1000 == 999 {
            now += 60_000;
            m.step(Input::Tick, now, &mut rng);
        }
        let st = m.stores();
        let mut total = 0;
        for ow in &owners {
            let count = st.held.values().chain(st.beside.values()).filter(|h| h.store == StoreKind::Mailbox(*ow)).count() as u64;
            let used = st.used_mailbox.get(ow).copied().unwrap_or(0);
            assert_eq!(used, count * ITEM_SIZE, "bundle {n}: used = Σ charged");
            assert!(used <= m.mailbox_quota(ow).unwrap(), "bundle {n}: used ≤ quota");
            total += used;
        }
        assert_eq!(st.used_mailbox_total, total, "bundle {n}: total = Σ used");
        assert!(total <= cap, "bundle {n}: total ≤ cap");
    }
    assert!(m.stores().used_mailbox_total + ITEM_SIZE > cap, "the cap is reached");
    assert_eq!(m.mailbox_ask(&ninth, per_owner), MailboxAnswer::Full);
    assert_eq!(m.mailbox_ask(&owners[2], per_owner), MailboxAnswer::Accept { quota: per_owner }, "an existing owner keeps its quota");
}

/// M5a §5.4 (orch, 8005355588): the cap the device sets replaces the one of the parameters (a
/// desktop's is larger than a phone's). One that has shrunk below what is held drops none of it: a
/// new bundle takes the place of the lowest one, or is refused, and the total never grows.
#[test]
fn a_cap_set_later_lets_more_in_and_a_shrunk_one_drops_nothing() {
    let mut rng = TestRng::seeded(77);
    let p = params().with_quotas(50 << 20, 200 << 20, 100 * ITEM_SIZE, 4 * ITEM_SIZE);
    let mut m = node_with(7, p, vec![duty(O, 5, 100 * ITEM_SIZE)]);
    let total = |m: &Router| m.stores().used_mailbox_total / ITEM_SIZE;
    let mut held = std::collections::BTreeSet::new();
    let give = |m: &mut Router, i: u8| {
        let b = to_owner(i, &mut TestRng::seeded(1000 + u64::from(i)), T0);
        let id = *b.bundle_id();
        m.step(Input::OracleBundle { bundle: b }, T0, &mut TestRng::seeded(1));
        id
    };
    for i in 0..10 {
        give(&mut m, i);
    }
    assert_eq!(total(&m), 4, "control: the parameters' cap");
    m.step(Input::SetMailboxCap(10 * ITEM_SIZE), T0, &mut rng);
    for i in 10..30 {
        give(&mut m, i);
    }
    assert_eq!(total(&m), 10, "the new cap");
    assert!(m.stores().within(&m.quotas()));
    held.extend(m.stores().held.keys().copied());
    // less than one bundle fits now
    m.step(Input::SetMailboxCap(ITEM_SIZE - 1), T0, &mut rng);
    m.step(Input::Tick, T0 + 60_000, &mut rng);
    assert_eq!(m.stores().held.keys().copied().collect::<std::collections::BTreeSet<_>>(), held, "nothing is thrown away");
    assert_eq!(m.mailbox_ask(&[0x99; 32], ITEM_SIZE), MailboxAnswer::Full);
    let mut took = 0;
    for i in 30..60 {
        let id = give(&mut m, i);
        took += u32::from(m.holds(&id));
        assert_eq!(total(&m), 10, "one in, one out, or refused");
    }
    assert!(took > 0, "a higher one takes the place of a lower one");
    // an empty store under that cap takes nothing
    let mut e = node_with(8, params().with_quotas(50 << 20, 200 << 20, 100 * ITEM_SIZE, 4 * ITEM_SIZE), vec![duty(O, 5, 100 * ITEM_SIZE)]);
    e.step(Input::SetMailboxCap(ITEM_SIZE - 1), T0, &mut rng);
    give(&mut e, 1);
    assert_eq!(total(&e), 0);
}

/// The relay store is restored before the duties are set (the engine's order): a mailbox copy
/// stays in its owner's bucket, persisted under the owner's account id, and is handed over by D′
/// once the duty is back.
#[test]
fn a_restored_mailbox_bundle_stays_in_its_owners_bucket() {
    let mut rng = TestRng::seeded(9);
    let mut m = mailbox();
    let x = to_owner(1, &mut rng, T0);
    let id = *x.bundle_id();
    m.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
    let puts: Vec<(Option<[u8; 32]>, Vec<u8>)> = m.persist_changes().into_iter().filter_map(|c| if let PersistChange::Put { mailbox, blob, .. } = c { Some((mailbox, blob)) } else { None }).collect();
    assert_eq!(puts.len(), 1);
    assert_eq!(puts[0].0, Some(O), "persisted under O's account id");
    let mut m2 = node(7, vec![]);
    m2.step(Input::Restore { blob: puts[0].1.clone(), mailbox: Some(O) }, T0 + 1_000, &mut rng);
    assert_eq!(m2.stores().held.get(&id).map(|h| h.store), Some(StoreKind::Mailbox(O)));
    m2.step(Input::SetDuties(vec![duty(O, 5, MAILBOX_QUOTA_PER_OWNER)]), T0 + 1_000, &mut rng);
    let mut d5 = Router::new(params(), T0);
    d5.step(Input::SetSources { own: TagSource { tag_key: key(5), device_id: [5; 16] }, duties: vec![] }, T0, &mut rng);
    let seen = contact(&mut [&mut m2, &mut d5], 1, T0 + 5_000, &mut rng);
    assert!(sent_by_0(&seen).contains(&(id, Case::Dp)), "{seen:?}");
}

/// Test M5 (router part): dropping a duty (a blocked owner) deletes its bucket; the other
/// owners' buckets stay.
#[test]
fn dropping_a_duty_deletes_its_bucket() {
    let mut rng = TestRng::seeded(10);
    let p = [0x0B; 32];
    let mut m = node(7, vec![duty(O, 5, MAILBOX_QUOTA_PER_OWNER), duty(p, 20, MAILBOX_QUOTA_PER_OWNER)]);
    let x = to_owner(1, &mut rng, T0);
    let y = bundle([dev_tag(20, T0), mbox_tag(20, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 2, 8, 2, T0);
    let (ix, iy) = (*x.bundle_id(), *y.bundle_id());
    m.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
    m.step(Input::OracleBundle { bundle: y }, T0, &mut rng);
    let _ = m.persist_changes();
    m.step(Input::DropDuty(O), T0, &mut rng);
    assert!(!m.holds(&ix) && m.holds(&iy));
    assert_eq!(m.mailbox_quota(&O), None);
    assert_eq!(m.stores().used_mailbox.get(&O).copied().unwrap_or(0), 0);
    assert!(m.persist_changes().contains(&PersistChange::Remove { id: ix, mailbox: Some(O) }), "removed from relay.db too");
    assert!(!m.duty_tags().contains(&mbox_tag(5, T0)), "no longer listened for");
}

// ------------------------------------------------------------------- own tags and duty tags

/// §5.4, §6.4 (orch): the tags registered at anchors are this device's own; the duties' mailbox
/// tags are in the interest filter on links only.
#[test]
fn own_listen_tags_leave_out_the_duties_tags_and_the_interest_filter_has_both() {
    let mut rng = TestRng::seeded(11);
    let mut m = mailbox();
    m.step(Input::SetExtraTags(vec![[0x51; 8]]), T0, &mut rng);
    let own = m.own_listen_tags();
    let duty = m.duty_tags();
    assert!(own.contains(&dev_tag(7, T0)) && own.contains(&[0x51; 8]));
    // M4 §6.1: whose holders the device asks for. An extra tag (an invite's, a join's, an old set's)
    // is known to others, who could announce themselves there
    let set = m.own_set_tags();
    assert!(set.contains(&dev_tag(7, T0)) && own.starts_with(&set));
    assert_eq!(own[set.len()..], [[0x51; 8]], "only the own set's tags");
    assert!(duty.contains(&mbox_tag(5, T0)));
    assert!(own.iter().all(|t| !duty.contains(t)), "no duty tag among the own tags");
    for t in own.iter().chain(duty.iter()) {
        assert!(m.interest().contains(&tag_positions(t, T0)), "every tag in the interest filter");
    }
    let mut all = own.clone();
    all.extend(&duty);
    assert_eq!(m.listen_tags(), all, "listen_tags is still both");
    // a neighbour sees the mailbox tag in M's interest filter
    let mut s = node(1, vec![]);
    up(&mut [&mut s, &mut m], 1, T0, &mut rng);
    let _ = settle(&mut [&mut s, &mut m], 1, T0, &mut rng);
    assert_eq!(s.links_for_tags(&[mbox_tag(5, T0)]), vec![1]);
}

// ------------------------------------------------- duty tags over time (step 6d, chunk E)

const DAY: u64 = 86_400_000;

/// A bundle for O handed to M over link 1 as a frame from a carrier (not offered by case D: its
/// tags need not be in M's interest filter).
fn hand_over(m: &mut Router, b: Bundle, now: u64, rng: &mut TestRng) {
    m.step(Input::LinkUp { link: 1, frame: FrameSize::S, link_secret: [7; 32], uplink: false, metered: false }, now, rng);
    let pt = hp_wire::Frame::Bundles(Box::new(b), None).encode(FrameSize::S).unwrap();
    m.step(Input::Frame { link: 1, plaintext: pt }, now, rng);
}

fn in_bucket(m: &Router, id: &[u8; 16], owner: [u8; 32]) -> bool {
    m.stores().held.get(id).is_some_and(|h| h.store == StoreKind::Mailbox(owner))
}

/// Orch Q-6d-1: the interest filter keeps 4 epochs of each duty's mailbox tag, the current and
/// the next 3 (a sender's first tag of each mailbox is of the last of them).
#[test]
fn the_duty_tags_are_the_current_and_the_next_three_epochs() {
    let m = mailbox();
    let duty = m.duty_tags();
    assert_eq!(duty.len(), 4);
    for k in 0..4 {
        assert!(duty.contains(&mbox_tag(5, T0 + k * DAY)), "epoch +{k}");
    }
    assert!(!duty.contains(&mbox_tag(5, T0 - DAY)), "not the previous epoch");
}

/// Orch's concern on Q-6d-1: the filter only advertises. A carrier that offers a bundle under one
/// of O's mailbox tags of an old epoch, days later, outside the filter, still has it accepted
/// into O's bucket while within `MAILBOX_HOLD_EPOCHS`; a tag of a later epoch (a fresh bundle's)
/// is accepted too. One older than the hold is not O's.
#[test]
fn a_bundle_under_an_old_epochs_mailbox_tag_is_accepted_days_later() {
    let mut rng = TestRng::seeded(12);
    let mut m = mailbox();
    let later = T0 + 10 * DAY;
    m.step(Input::Tick, later, &mut rng);
    assert!(!m.duty_tags().contains(&mbox_tag(5, T0)), "the old tag is not advertised");
    let old = bundle([dev_tag(5, T0), mbox_tag(5, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 1, 8, 2, later);
    let next = bundle([dev_tag(5, later), rand_tag(&mut rng), rand_tag(&mut rng), mbox_tag(5, later + 2 * DAY), rand_tag(&mut rng)], 2, 8, 2, later);
    let stale = bundle([rand_tag(&mut rng), mbox_tag(5, later - 31 * DAY), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 3, 8, 2, later);
    let (io, inx, is) = (*old.bundle_id(), *next.bundle_id(), *stale.bundle_id());
    hand_over(&mut m, old, later, &mut rng);
    hand_over(&mut m, next, later, &mut rng);
    hand_over(&mut m, stale, later, &mut rng);
    assert!(in_bucket(&m, &io, O), "a 10-day-old epoch's tag is O's");
    assert!(in_bucket(&m, &inx, O), "the epoch after next is O's");
    assert!(!in_bucket(&m, &is, O), "past the hold it is not O's");
}

/// §5.4 "Release": a released duty takes no new bundle for O, and still hands over what it holds.
#[test]
fn a_released_duty_takes_nothing_new_and_still_hands_over() {
    let mut rng = TestRng::seeded(13);
    let mut m = mailbox();
    let x = to_owner(1, &mut rng, T0);
    let ix = *x.bundle_id();
    m.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
    assert!(in_bucket(&m, &ix, O));
    let mut d = duty(O, 5, MAILBOX_QUOTA_PER_OWNER);
    d.serving = false;
    m.step(Input::SetDuties(vec![d]), T0, &mut rng);
    assert!(m.duty_tags().is_empty(), "not advertised");
    let y = to_owner(2, &mut rng, T0);
    let iy = *y.bundle_id();
    hand_over(&mut m, y, T0, &mut rng);
    assert!(!in_bucket(&m, &iy, O), "nothing new for a released owner");
    assert!(in_bucket(&m, &ix, O), "what it holds stays");
    let mut d5 = Router::new(params(), T0);
    d5.step(Input::SetSources { own: TagSource { tag_key: key(5), device_id: [5; 16] }, duties: vec![] }, T0, &mut rng);
    let seen = contact(&mut [&mut m, &mut d5], 2, T0 + 5_000, &mut rng);
    assert!(sent_by_0(&seen).iter().any(|(id, _)| *id == ix), "handed over: {seen:?}");
}

// ------------------------------------------- owners with the same keys (review of 6d, bug 1)

/// The attacker A, also served by M. Its id sorts before or after O's.
const A_IDS: [[u8; 32]; 2] = [[0x01; 32], [0xF1; 32]];

/// A duty of A with O's mailbox key (55): every contact of O knows it. Its own tag key and devices.
fn copied_mbox(a: [u8; 32], quota: u64) -> MailboxDuty {
    MailboxDuty { mbox_key: key(55), ..duty(a, 30, quota) }
}

/// As `copied_mbox`, with O's tag key and device ids too.
fn copied_all(a: [u8; 32], quota: u64) -> MailboxDuty {
    duty(a, 5, quota)
}

fn in_box(m: &Router, id: &[u8; 16], owner: &[u8; 32]) -> bool {
    m.stores().mailbox_ids(owner).contains(id)
}

fn device(tag_key: u8, dev: u8) -> Router {
    let mut r = Router::new(params(), T0);
    r.step(Input::SetSources { own: TagSource { tag_key: key(tag_key), device_id: [dev; 16] }, duties: vec![] }, T0, &mut TestRng::seeded(90 + u64::from(dev)));
    r
}

/// The ids M hands to `d` in one contact.
fn handed_to(m: &mut Router, d: &mut Router, l: u64, now: u64, rng: &mut TestRng) -> Vec<[u8; 16]> {
    sent_by_0(&contact(&mut [m, d], l, now, rng)).into_iter().filter(|(_, c)| *c == Case::Dp).map(|(id, _)| id).collect()
}

fn account_bundle(seed: u8, rng: &mut TestRng, now: u64) -> Bundle {
    let acct = tag(&key(5), TagKind::Account, now / 86_400_000);
    bundle([acct, mbox_tag(5, now), rand_tag(rng), rand_tag(rng), rand_tag(rng)], seed, 1, 2, now)
}

/// A gives M O's mailbox key with quota 0, or a quota it fills: O's bundles still reach O's
/// bucket, whatever the order of the ids and of the duties, and go to O's device.
#[test]
fn a_contact_with_the_owners_mailbox_key_does_not_take_its_bundles() {
    for a in A_IDS {
        for (quota, first) in [(0, true), (0, false), (2 * ITEM_SIZE, true), (2 * ITEM_SIZE, false)] {
            let mut rng = TestRng::seeded(20);
            let (da, dv) = (copied_mbox(a, quota), duty(O, 5, MAILBOX_QUOTA_PER_OWNER));
            let mut m = node(7, if first { vec![da, dv] } else { vec![dv, da] });
            let mut ids = Vec::new();
            for i in 0..5u8 {
                let b = to_owner(i, &mut rng, T0);
                ids.push(*b.bundle_id());
                m.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
            }
            assert!(ids.iter().all(|id| in_box(&m, id, &O)), "all in O's bucket: {quota} {first}");
            assert_eq!(m.stores().mailbox_ids(&a).len() as u64, quota / ITEM_SIZE, "A's bucket within A's quota");
            assert!(m.stores().within(&m.quotas()));
            let got = handed_to(&mut m, &mut device(5, 5), 1, T0 + 5_000, &mut rng);
            assert!(ids.iter().all(|id| got.contains(id)), "handed to O's device: {quota} {first}");
        }
    }
}

/// A sender puts tags of up to 3 of O's mailboxes in slots 1 to 3. A gives M the key O gave
/// another mailbox: a bundle that lists that tag first is still O's.
#[test]
fn the_key_of_another_mailbox_of_the_owner_does_not_take_its_bundles() {
    for a in A_IDS {
        let mut rng = TestRng::seeded(21);
        let other = MailboxDuty { mbox_key: key(77), ..duty(a, 30, 0) };
        let mut m = node(7, vec![other, duty(O, 5, MAILBOX_QUOTA_PER_OWNER)]);
        let first = tag(&key(77), TagKind::Mailbox, T0 / DAY);
        let b = bundle([dev_tag(5, T0), first, mbox_tag(5, T0 + DAY), rand_tag(&mut rng), rand_tag(&mut rng)], 1, 8, 2, T0);
        let id = *b.bundle_id();
        m.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
        assert!(in_box(&m, &id, &O));
        assert_eq!(handed_to(&mut m, &mut device(5, 5), 1, T0 + 5_000, &mut rng), vec![id]);
    }
}

/// A copies O's tag key and device ids too: O's bundles still go to O's devices.
#[test]
fn a_contact_with_the_owners_tag_key_and_devices_does_not_take_its_bundles() {
    for a in A_IDS {
        for quota in [0, MAILBOX_QUOTA_PER_OWNER] {
            let mut rng = TestRng::seeded(22);
            let mut m = node(7, vec![copied_all(a, quota), duty(O, 5, MAILBOX_QUOTA_PER_OWNER)]);
            let (x, y) = (to_owner(1, &mut rng, T0), account_bundle(2, &mut rng, T0));
            let (ix, iy) = (*x.bundle_id(), *y.bundle_id());
            m.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
            m.step(Input::OracleBundle { bundle: y }, T0, &mut rng);
            let got = handed_to(&mut m, &mut device(5, 5), 1, T0 + 5_000, &mut rng);
            assert!(got.contains(&ix) && got.contains(&iy), "both to O's device: {quota}");
        }
        // only the tag key and the device ids, with a mailbox key of its own
        let mut rng = TestRng::seeded(23);
        let own_key = MailboxDuty { mbox_key: key(77), ..duty(a, 5, 0) };
        let mut m = node(7, vec![duty(O, 5, MAILBOX_QUOTA_PER_OWNER), own_key]);
        let x = to_owner(1, &mut rng, T0);
        let ix = *x.bundle_id();
        m.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
        assert_eq!(handed_to(&mut m, &mut device(5, 5), 1, T0 + 5_000, &mut rng), vec![ix]);
    }
}

/// A's device takes O's bundles first (it lists O's tags, and holds none of O's sessions): M
/// keeps them, counts nothing as handed to O, and O's devices still get them.
#[test]
fn a_hand_over_to_the_copying_contact_counts_for_nothing() {
    for a in A_IDS {
        let mut rng = TestRng::seeded(24);
        let mut m = node(7, vec![copied_all(a, MAILBOX_QUOTA_PER_OWNER), duty(O, 5, MAILBOX_QUOTA_PER_OWNER)]);
        let (x, y) = (to_owner(1, &mut rng, T0), account_bundle(2, &mut rng, T0));
        let (ix, iy) = (*x.bundle_id(), *y.bundle_id());
        m.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
        m.step(Input::OracleBundle { bundle: y }, T0, &mut rng);
        for (l, dev) in [(1, 5), (2, 6)] {
            handed_to(&mut m, &mut device(5, dev), l, T0 + 5_000 * l, &mut rng);
        }
        assert!(in_box(&m, &ix, &O) && in_box(&m, &iy, &O), "still in O's bucket");
        let got = handed_to(&mut m, &mut device(5, 5), 3, T0 + 20_000, &mut rng);
        assert!(got.contains(&ix) && got.contains(&iy), "O's device 5 still gets both: {got:?}");
        let got = handed_to(&mut m, &mut device(5, 6), 4, T0 + 25_000, &mut rng);
        assert!(got.contains(&iy), "and device 6 the account's: {got:?}");
    }
}

/// A lowers its quota, releases its duty, leaves the set or is blocked: O's bucket keeps every
/// bundle, in the router and among the persisted rows; and the other way round.
#[test]
fn the_end_of_one_duty_leaves_the_bundles_of_the_other_owner() {
    for a in A_IDS {
        let mut rng = TestRng::seeded(25);
        let full = || copied_all(a, MAILBOX_QUOTA_PER_OWNER);
        let dv = || duty(O, 5, MAILBOX_QUOTA_PER_OWNER);
        let mut m = node(7, vec![full(), dv()]);
        let mut ids = Vec::new();
        for i in 0..4u8 {
            let b = to_owner(i, &mut rng, T0);
            ids.push(*b.bundle_id());
            m.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
        }
        assert!(ids.iter().all(|id| in_box(&m, id, &O) && in_box(&m, id, &a)), "in both buckets");
        assert_eq!(m.stores().held.len(), 4, "each held once");
        assert_eq!(m.stores().used_mailbox_total, 4 * ITEM_SIZE, "and counted once in the total");
        let puts = m.persist_changes();
        assert_eq!(puts.len(), 8, "a row for each owner");
        m.step(Input::SetDuties(vec![copied_all(a, ITEM_SIZE), dv()]), T0, &mut rng);
        assert_eq!(m.stores().mailbox_ids(&a).len(), 1, "trimmed to A's quota");
        assert!(ids.iter().all(|id| in_box(&m, id, &O)), "a lower quota of A");
        m.step(Input::SetDuties(vec![MailboxDuty { serving: false, ..full() }, dv()]), T0, &mut rng);
        assert!(ids.iter().all(|id| in_box(&m, id, &O)), "a release by A");
        m.persist_changes();
        m.step(Input::DropDuty(a), T0, &mut rng);
        assert!(ids.iter().all(|id| in_box(&m, id, &O)), "a block of A");
        assert!(m.stores().mailbox_ids(&a).is_empty());
        let gone = m.persist_changes();
        assert!(gone.iter().all(|c| matches!(c, PersistChange::Remove { mailbox: Some(o), .. } if *o == a)), "only A's rows go: {}", gone.len());
        assert!(!m.persist_pending());
        let got = handed_to(&mut m, &mut device(5, 5), 1, T0 + 5_000, &mut rng);
        assert!(ids.iter().all(|id| got.contains(id)));
        // restored from the rows of both owners: in both buckets again, held once
        let mut m2 = node(7, vec![]);
        for c in puts {
            if let PersistChange::Put { mailbox, blob, .. } = c {
                m2.step(Input::Restore { blob, mailbox }, T0 + 1_000, &mut rng);
            }
        }
        assert!(!m2.persist_pending(), "nothing to write after a restore");
        m2.step(Input::SetDuties(vec![full(), dv()]), T0 + 1_000, &mut rng);
        assert!(ids.iter().all(|id| in_box(&m2, id, &O) && in_box(&m2, id, &a)));
        assert_eq!((m2.stores().held.len(), m2.stores().used_mailbox_total), (4, 4 * ITEM_SIZE));
        // O itself blocked: its rows go, A's stay
        m2.step(Input::DropDuty(O), T0 + 1_000, &mut rng);
        assert!(m2.stores().mailbox_ids(&O).is_empty());
        m2.step(Input::DropDuty(a), T0 + 1_000, &mut rng);
        assert_eq!((m2.stores().held.len(), m2.stores().used_mailbox_total), (0, 0));
    }
}

/// O's bucket holds exactly what it would hold were A not served, through floods past both
/// quotas and the total cap, acks aside: the same bundles, never more than O's quota.
#[test]
fn the_owners_bucket_is_what_it_would_be_without_the_copying_contact() {
    let item = |n: u64| n * ITEM_SIZE;
    for a in A_IDS {
        for (aq, cap) in [(3, 1000), (40, 1000), (40, 8)] {
            let mut rng = TestRng::seeded(26);
            let p = || params().with_quotas(50 << 20, 200 << 20, item(40), item(cap));
            let mut m = node_with(7, p(), vec![copied_all(a, item(aq)), duty(O, 5, item(10))]);
            let mut alone = node_with(7, p(), vec![duty(O, 5, item(10))]);
            for i in 0..60u8 {
                let b = bundle([dev_tag(5, T0), mbox_tag(5, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], i, 1, i % 7, T0);
                m.step(Input::OracleBundle { bundle: b.clone() }, T0, &mut rng);
                alone.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
                assert!(m.stores().within(&m.quotas()), "bundle {i}");
                assert_eq!(m.stores().mailbox_ids(&O), alone.stores().mailbox_ids(&O), "bundle {i}");
            }
            let n = m.stores().mailbox_ids(&O).len() as u64;
            assert_eq!(n, 10.min(cap), "O's quota, or the total cap");
        }
    }
}

/// A device's own bundle for O goes to O's device although the sender is O's mailbox too, or
/// serves a contact that gave it O's mailbox key: only a copy in an owner's bucket is one of the
/// mailbox's. The same for a copy carried since before the duty.
#[test]
fn a_mailbox_sends_its_own_and_its_carried_bundles_for_the_owner() {
    for d in [|| duty(O, 5, MAILBOX_QUOTA_PER_OWNER), || copied_mbox(A_IDS[0], 0)] {
        let mut rng = TestRng::seeded(27);
        let mut m = node(7, vec![]);
        let (x, y) = (to_owner(1, &mut rng, T0), to_owner(2, &mut rng, T0));
        let (ix, iy) = (*x.bundle_id(), *y.bundle_id());
        m.step(Input::OracleBundle { bundle: y }, T0, &mut rng);
        m.step(Input::SetDuties(vec![d()]), T0, &mut rng);
        m.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
        let seen = sent_by_0(&contact(&mut [&mut m, &mut device(5, 5)], 1, T0 + 5_000, &mut rng));
        assert!(seen.contains(&(ix, Case::D)), "its own bundle: {seen:?}");
        assert!(seen.contains(&(iy, Case::D)), "the carried one: {seen:?}");
    }
}

/// An account-tag bundle handed to one of O's devices, on a link proven to be to it, is recorded for
/// that device, whichever comes first: each device gets it once.
#[test]
fn an_account_bundle_goes_once_to_each_device_in_any_order() {
    for order in [[5u8, 6], [6, 5]] {
        let mut rng = TestRng::seeded(28);
        let mut m = mailbox();
        let y = account_bundle(2, &mut rng, T0);
        let id = *y.bundle_id();
        m.step(Input::OracleBundle { bundle: y }, T0, &mut rng);
        proven(&mut m, &[(1, O, order[0]), (2, O, order[1]), (3, O, order[0]), (4, O, order[1])], T0, &mut rng);
        for (k, dev) in order.into_iter().enumerate() {
            let got = handed_to(&mut m, &mut device(5, dev), 1 + k as u64, T0 + 5_000 * (1 + k as u64), &mut rng);
            assert_eq!(got, vec![id], "device {dev} of {order:?}");
        }
        for (k, dev) in order.into_iter().enumerate() {
            let got = handed_to(&mut m, &mut device(5, dev), 3 + k as u64, T0 + 5_000 * (3 + k as u64), &mut rng);
            assert!(got.is_empty(), "not again to device {dev} of {order:?}");
        }
    }
}

// ------------------------------- a claim of a device's tag is no hand-over to it (orch, 6d)

/// A contact X of O has O's tag key and device ids, so it can put the tags of O's device in its
/// interest filter. It gets a copy of an account-tag bundle, as before, but that counts for nothing:
/// the device itself still gets the bundle later, and so does O's other device.
#[test]
fn a_claim_of_a_devices_tag_does_not_count_as_a_hand_over_to_it() {
    let mut rng = TestRng::seeded(70);
    let mut m = mailbox();
    let y = account_bundle(2, &mut rng, T0);
    let id = *y.bundle_id();
    m.step(Input::OracleBundle { bundle: y }, T0, &mut rng);
    for (k, dev) in [5u8, 6].into_iter().enumerate() {
        let k = k as u64;
        assert_eq!(handed_to(&mut m, &mut device(5, dev), 1 + k, T0 + 5_000 * (1 + k), &mut rng), vec![id], "X as device {dev}");
    }
    for (k, dev) in [5u8, 6].into_iter().enumerate() {
        let k = k as u64;
        assert_eq!(handed_to(&mut m, &mut device(5, dev), 3 + k, T0 + 5_000 * (3 + k), &mut rng), vec![id], "the real device {dev}, later");
    }
}

/// The links M has proven to be to a contact's device: (link, account, device id).
fn proven(m: &mut Router, links: &[(u64, [u8; 32], u8)], now: u64, rng: &mut TestRng) {
    m.step(Input::SetLinkDevices(links.iter().map(|(l, a, d)| (*l, *a, [*d; 16])).collect()), now, rng);
}

/// On a link proven to be to one of O's devices the hand-over is recorded for that device and no
/// other. Proven to be to another account's device, or to a device that is not O's, it is only a
/// claim: nothing is recorded. And a link proven to be to device 6 takes nothing by claiming the
/// tags of device 5.
#[test]
fn a_hand_over_counts_only_on_a_link_proven_to_be_that_devices() {
    let mut rng = TestRng::seeded(71);
    let mut m = mailbox();
    let y = account_bundle(2, &mut rng, T0);
    let id = *y.bundle_id();
    m.step(Input::OracleBundle { bundle: y }, T0, &mut rng);
    let mut l = 0;
    let mut meet = |m: &mut Router, claims: u8, is: Option<([u8; 32], u8)>, rng: &mut TestRng| {
        l += 1;
        let now = T0 + 5_000 * l;
        proven(m, &is.map(|(a, d)| (l, a, d)).into_iter().collect::<Vec<_>>(), now, rng);
        handed_to(m, &mut device(5, claims), l, now, rng)
    };
    assert_eq!(meet(&mut m, 5, Some(([9; 32], 9)), &mut rng), vec![id], "X, known as X, claims device 5");
    assert_eq!(meet(&mut m, 5, Some(([9; 32], 5)), &mut rng), vec![id], "X with device 5's id");
    assert_eq!(meet(&mut m, 5, Some((O, 8)), &mut rng), vec![id], "a device O's manifest does not list");
    assert!(meet(&mut m, 5, Some((O, 6)), &mut rng).is_empty(), "device 6 is not device 5");
    assert_eq!(meet(&mut m, 5, Some((O, 5)), &mut rng), vec![id], "device 5 itself");
    assert!(meet(&mut m, 5, Some((O, 5)), &mut rng).is_empty(), "once");
    assert!(meet(&mut m, 5, None, &mut rng).is_empty(), "nor to a later claim: it has the bundle");
    assert_eq!(meet(&mut m, 6, None, &mut rng), vec![id], "device 6, not known yet");
    assert_eq!(meet(&mut m, 6, Some((O, 6)), &mut rng), vec![id], "device 6, known");
    assert!(meet(&mut m, 6, Some((O, 6)), &mut rng).is_empty(), "once");
}

/// A link is proven only after both ends have talked, when the bundle has gone already: the
/// hand-over on that link then counts for the device it proves to be. One that the peer refused
/// does not.
#[test]
fn a_link_proven_after_the_hand_over_records_it() {
    let mut rng = TestRng::seeded(72);
    let mut m = mailbox();
    let y = account_bundle(2, &mut rng, T0);
    let id = *y.bundle_id();
    m.step(Input::OracleBundle { bundle: y }, T0, &mut rng);
    let mut d = device(5, 5);
    up(&mut [&mut m, &mut d], 1, T0 + 5_000, &mut rng);
    let seen = settle(&mut [&mut m, &mut d], 1, T0 + 5_000, &mut rng);
    assert_eq!(sent_by_0(&seen), vec![(id, Case::Dp)]);
    proven(&mut m, &[(1, O, 5)], T0 + 5_000, &mut rng);
    for r in [&mut m, &mut d] {
        r.step(Input::LinkDown { link: 1 }, T0 + 6_000, &mut rng);
    }
    assert!(handed_to(&mut m, &mut device(5, 5), 2, T0 + 10_000, &mut rng).is_empty(), "recorded for device 5");
    assert_eq!(handed_to(&mut m, &mut device(5, 6), 3, T0 + 15_000, &mut rng), vec![id], "not for device 6");
}

/// A peer that claims a device's tag on one link and never lists the bundle in its summaries gets
/// it once on that link; one that refuses it each time gets it a few times, not for ever. A new link
/// starts again.
#[test]
fn an_account_bundle_is_not_offered_again_and_again_on_one_link() {
    use hp_wire::route::RouteMsg;
    for refuses in [false, true] {
        let mut rng = TestRng::seeded(73);
        let mut m = mailbox();
        let y = account_bundle(2, &mut rng, T0);
        let id = *y.bundle_id();
        m.step(Input::OracleBundle { bundle: y }, T0, &mut rng);
        for link in [1u64, 2] {
            let t = T0 + link * 1_000_000;
            let mut d = device(5, 5);
            d.step(Input::Tick, t, &mut rng);
            let nothing = || RouteMsg::Summary(hp_route::filter::bloom_build(&hp_route::filter::link_salt(&[7; 32]), std::iter::empty::<&[u8]>()));
            m.step(Input::LinkUp { link, frame: FrameSize::S, link_secret: [7; 32], uplink: false, metered: false }, t, &mut rng);
            let (mut seq, mut n) = (0, 0);
            for i in 0..12u64 {
                let now = t + i * 20_000;
                let mut msgs = if i == 0 { vec![RouteMsg::Interest { period: t / 3_600_000, set: d.interest().to_set() }] } else { vec![] };
                if refuses && i > 0 {
                    msgs.push(RouteMsg::Refused(vec![id]));
                }
                msgs.push(nothing());
                for msg in msgs {
                    for p in hp_wire::route::split(&msg, seq, FrameSize::S.cap()).unwrap() {
                        let pt = hp_wire::Frame::Control(p.encode().unwrap()).encode(FrameSize::S).unwrap();
                        m.step(Input::Frame { link, plaintext: pt }, now, &mut rng);
                    }
                    seq += 1;
                }
                m.step(Input::Tick, now, &mut rng);
                let out = m.step(Input::Pull { link, max_frames: 100 }, now, &mut rng);
                n += out.iter().filter(|o| matches!(o, Output::Event(RouteEvent::Transfer { bundle_id, case: Case::Dp, .. }) if *bundle_id == id)).count();
            }
            assert_eq!(n, if refuses { 4 } else { 1 }, "link {link}, refuses {refuses}");
            m.step(Input::LinkDown { link }, t + 500_000, &mut rng);
        }
    }
}

/// The record names the device, not its place in O's manifest: when O drops the device listed
/// first, one that moves up into the place of a device that has the bundle still gets it.
#[test]
fn a_hand_over_stays_with_its_device_when_the_owners_manifest_changes() {
    let mut rng = TestRng::seeded(74);
    let with = |ds: &[u8]| MailboxDuty { owner_devices: ds.iter().map(|d| [*d; 16]).collect(), ..duty(O, 5, MAILBOX_QUOTA_PER_OWNER) };
    let mut m = node(7, vec![with(&[5, 6, 8])]);
    let y = account_bundle(2, &mut rng, T0);
    let id = *y.bundle_id();
    m.step(Input::OracleBundle { bundle: y }, T0, &mut rng);
    proven(&mut m, &[(1, O, 6)], T0, &mut rng);
    assert_eq!(handed_to(&mut m, &mut device(5, 6), 1, T0 + 5_000, &mut rng), vec![id]);
    m.step(Input::SetDuties(vec![with(&[6, 8])]), T0 + 6_000, &mut rng);
    proven(&mut m, &[(2, O, 8), (3, O, 6)], T0 + 6_000, &mut rng);
    assert_eq!(handed_to(&mut m, &mut device(5, 8), 2, T0 + 10_000, &mut rng), vec![id], "device 8 still gets it");
    assert!(handed_to(&mut m, &mut device(5, 6), 3, T0 + 15_000, &mut rng).is_empty(), "device 6 has it");
}

// ------------------------------------------- what a bucket holds goes by D' only (review of 6d)

/// The duty of O once its keys changed: a new mailbox key (its next ask), the same devices.
fn new_mbox() -> MailboxDuty {
    MailboxDuty { mbox_key: key(56), ..duty(O, 5, MAILBOX_QUOTA_PER_OWNER) }
}

/// What O's bucket holds under a mailbox key that is no longer taken (O's next ask, a release) is
/// still O's: a neighbour gets no spray copies of it, and one that claims O's tags on a link takes
/// nothing out of the bucket. The bucket copy once went on as any relay's (R halved its copies, D
/// and L deleted it), so any contact of O could empty O's share.
#[test]
fn a_bucket_copy_under_an_old_mailbox_key_is_not_carried_away() {
    let released = MailboxDuty { serving: false, ..duty(O, 5, MAILBOX_QUOTA_PER_OWNER) };
    for (i, later) in [new_mbox(), released].into_iter().enumerate() {
        let mut rng = TestRng::seeded(30 + i as u64);
        let mut m = mailbox();
        let (x, y) = (to_owner(1, &mut rng, T0), bundle([dev_tag(5, T0), mbox_tag(5, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 2, 1, 2, T0));
        let ids = [*x.bundle_id(), *y.bundle_id()];
        for b in [x, y] {
            m.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
        }
        m.step(Input::SetDuties(vec![later]), T0, &mut rng);
        let seen = contact(&mut [&mut m, &mut node(9, vec![])], 1, T0 + 5_000, &mut rng);
        assert!(sent_by_0(&seen).is_empty(), "nothing to a stranger: {seen:?}");
        // A claims O's mailbox tags (another mailbox of O would, too), then O's device tags
        let mut claims = node(9, vec![]);
        claims.step(Input::SetExtraTags(vec![mbox_tag(5, T0)]), T0, &mut rng);
        let seen = contact(&mut [&mut m, &mut claims], 2, T0 + 10_000, &mut rng);
        assert!(sent_by_0(&seen).is_empty(), "nothing by the mailbox tag alone: {seen:?}");
        let _ = contact(&mut [&mut m, &mut device(5, 5)], 3, T0 + 15_000, &mut rng);
        for id in &ids {
            assert!(in_box(&m, id, &O), "still in O's bucket after A took a copy");
            assert_eq!(m.stores().held[id].copies, if *id == ids[0] { 8 } else { 1 });
        }
        let got = handed_to(&mut m, &mut device(5, 5), 4, T0 + 20_000, &mut rng);
        assert!(ids.iter().all(|id| got.contains(id)), "and O's device gets both: {got:?}");
    }
}

// ------------------------------------------------------------- an owner with quota 0

/// Orch's condition: a serving duty whose quota holds nothing matches nothing. Its tags are not
/// advertised, and a bundle with them is carried on as any relay's. What the bucket holds is kept
/// and handed over, as for a released duty.
#[test]
fn an_owner_with_quota_0_matches_nothing() {
    for quota in [0, ITEM_SIZE - 1] {
        let mut rng = TestRng::seeded(33);
        let mut m = node(7, vec![duty(O, 5, quota)]);
        assert!(m.duty_tags().is_empty(), "not advertised");
        assert!(m.interest() == node(7, vec![]).interest(), "nor in the interest filter");
        let x = to_owner(1, &mut rng, T0);
        let ix = *x.bundle_id();
        m.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
        assert_eq!(m.stores().held.get(&ix).map(|h| h.store), Some(StoreKind::Relay), "carried as any relay's");
        let seen = contact(&mut [&mut m, &mut node(9, vec![])], 1, T0 + 5_000, &mut rng);
        assert_eq!(sent_by_0(&seen), vec![(ix, Case::R)], "and sprayed on");

        // it held something before the quota went to 0: kept and handed over
        let mut m = mailbox();
        let y = to_owner(2, &mut rng, T0);
        let iy = *y.bundle_id();
        m.step(Input::OracleBundle { bundle: y }, T0, &mut rng);
        m.step(Input::SetDuties(vec![duty(O, 5, quota)]), T0, &mut rng);
        assert!(in_box(&m, &iy, &O) && m.stores().within(&m.quotas()), "kept");
        assert_eq!(m.mailbox_quota(&O), Some(MAILBOX_QUOTA_PER_OWNER), "the bucket's rows stay in relay.db");
        assert_eq!(handed_to(&mut m, &mut device(5, 5), 1, T0 + 5_000, &mut rng), vec![iy]);
        // and restored after a start, before and after the duties
        let put = m.persist_changes().into_iter().find_map(|c| if let PersistChange::Put { blob, mailbox, .. } = c { Some((blob, mailbox)) } else { None }).expect("its row");
        let mut m = node(7, vec![]);
        m.step(Input::Restore { blob: put.0, mailbox: put.1 }, T0, &mut rng);
        m.step(Input::SetDuties(vec![duty(O, 5, quota)]), T0, &mut rng);
        assert_eq!(handed_to(&mut m, &mut device(5, 5), 2, T0 + 10_000, &mut rng), vec![iy], "after a start too");
    }
}

// ------------------------------------------------- A can neither fill nor empty V's share

/// A and O gave M the same keys. The ids in O's bucket after `act`, and what O's device gets.
fn shared_run(a: Option<([u8; 32], u64)>, items: u64, act: &dyn Fn(&mut Router, &mut TestRng)) -> (Vec<[u8; 16]>, Vec<[u8; 16]>) {
    let mut rng = TestRng::seeded(40);
    let dv = duty(O, 5, items * ITEM_SIZE);
    let mut m = node(7, a.map(|(a, q)| copied_all(a, q)).into_iter().chain([dv]).collect());
    act(&mut m, &mut rng);
    let mut held = m.stores().mailbox_ids(&O);
    held.sort_unstable();
    let mut got = handed_to(&mut m, &mut device(5, 5), 50, T0 + 100_000, &mut TestRng::seeded(41));
    got.sort_unstable();
    (held, got)
}

/// O's share is the same with and without A, whatever A does with its own duty: its quota full
/// (or 0), its release, its block, its devices collecting everything, its flood evicting from
/// both buckets under each owner's own quota.
#[test]
fn a_copying_contact_neither_fills_nor_empties_the_owners_share() {
    let fill = |m: &mut Router, rng: &mut TestRng, n: u8| {
        for i in 0..n {
            let b = to_owner(i, rng, T0);
            m.step(Input::OracleBundle { bundle: b }, T0, rng);
        }
    };
    let set = |d: Vec<MailboxDuty>| Input::SetDuties(d);
    for a in A_IDS {
        for quota in [0, ITEM_SIZE, 3 * ITEM_SIZE, MAILBOX_QUOTA_PER_OWNER] {
            let da = || copied_all(a, quota);
            let dv = || duty(O, 5, 6 * ITEM_SIZE);
            // (what A does after 4 or 9 bundles came: O's quota is 6)
            type Act<'a> = Box<dyn Fn(&mut Router, &mut TestRng) + 'a>;
            let acts: Vec<(&str, u8, Act<'_>)> = vec![
                ("nothing", 4, Box::new(|_, _| {})),
                ("an eviction", 9, Box::new(|_, _| {})),
                ("a release", 4, Box::new(|m, r| drop(m.step(set(vec![MailboxDuty { serving: false, ..da() }, dv()]), T0, r)))),
                ("its duty forgotten", 4, Box::new(|m, r| drop(m.step(set(vec![dv()]), T0, r)))),
                ("a block", 4, Box::new(|m, r| drop(m.step(Input::DropDuty(a), T0, r)))),
                ("a quota of nothing", 4, Box::new(|m, r| drop(m.step(set(vec![MailboxDuty { quota: 0, ..da() }, dv()]), T0, r)))),
                ("a new key", 4, Box::new(|m, r| drop(m.step(set(vec![MailboxDuty { mbox_key: key(77), ..da() }, dv()]), T0, r)))),
                ("its devices collect", 4, Box::new(|m, r| {
                    for l in 1..4 {
                        let _ = contact(&mut [&mut *m, &mut device(5, 5)], l, T0 + 5_000 * l, r);
                        let _ = contact(&mut [&mut *m, &mut device(5, 6)], 10 + l, T0 + 5_000 * l + 2_000, r);
                    }
                })),
            ];
            for (what, n, act) in &acts {
                let alone = shared_run(None, 6, &|m, r| fill(m, r, *n));
                let with = shared_run(Some((a, quota)), 6, &|m, r| {
                    fill(m, r, *n);
                    act(m, r);
                    assert!(m.stores().within(&m.quotas()), "{what}");
                });
                assert_eq!(alone.0.len(), usize::from(*n).min(6), "control");
                assert_eq!(alone.0, alone.1, "control: all handed over");
                assert_eq!(with.0, alone.0, "{what}, A's quota {quota}");
                // a bundle O's quota evicts can still be in A's bucket: O's device gets it too
                let more = if *what == "an eviction" { 3 } else { 0 };
                assert!(alone.1.iter().all(|id| with.1.contains(id)) && with.1.len() <= alone.1.len() + more, "{what}, A's quota {quota}");
            }
        }
    }
}

/// §5.4, what A learns: with O's tag key and device ids in its own set, A's duty gives A's
/// devices nothing more than a device that lists O's device tags in its interest filter gets from
/// O's duty alone, without any duty of A. A device that lists only tags of its own (its account id's
/// key, another device id) gets nothing.
#[test]
fn a_copying_contact_gets_no_more_than_by_claiming_the_owners_tags() {
    for a in A_IDS {
        let run = |duties: Vec<MailboxDuty>, dev: u8| -> Vec<[u8; 16]> {
            let mut rng = TestRng::seeded(42);
            let mut m = node(7, duties);
            for i in 0..3u8 {
                let (x, y) = (to_owner(i, &mut rng, T0), account_bundle(100 + i, &mut rng, T0));
                m.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
                m.step(Input::OracleBundle { bundle: y }, T0, &mut rng);
            }
            let mut got = handed_to(&mut m, &mut device(5, dev), 1, T0 + 5_000, &mut rng);
            got.sort_unstable();
            got
        };
        let dv = || duty(O, 5, MAILBOX_QUOTA_PER_OWNER);
        for dev in [5, 6] {
            let claimed = run(vec![dv()], dev);
            assert_eq!(claimed.len(), if dev == 5 { 6 } else { 3 }, "control: slot 0's device, or the account's");
            assert_eq!(run(vec![copied_all(a, MAILBOX_QUOTA_PER_OWNER), dv()], dev), claimed, "the same by A's duty");
        }
        assert!(run(vec![dv()], 9).is_empty(), "a device id that is not O's");
        // A's own device 9 in A's manifest, with O's tag key: the account's bundles come to it by
        // A's duty under its own tag, the ones that a claim of O's device tag gets
        let own_dev = || MailboxDuty { owner_devices: vec![[9; 16]], ..copied_all(a, MAILBOX_QUOTA_PER_OWNER) };
        let by_claim = run(vec![dv()], 6);
        assert_eq!(run(vec![own_dev(), dv()], 9), by_claim, "the account's bundles, no device's");
    }
}

// ------------------------------------------- the owner's previous tag key (review of 6d, held keys)

/// O after a rotation: tag key 6 (its previous one 5), a new mailbox key, the same devices.
fn rotated_duty() -> MailboxDuty {
    MailboxDuty { owner_tag_key: key(6), prev_tag_keys: vec![(key(5), u64::MAX)], mbox_key: key(56), ..duty(O, 5, MAILBOX_QUOTA_PER_OWNER) }
}

/// A bundle for O's device 5 or its account, built under O's set `k` (tag key 5 or 6), with that
/// set's mailbox tag.
fn under(k: u8, account: bool, seed: u8, rng: &mut TestRng, now: u64) -> Bundle {
    let e = now / DAY;
    let slot0 = if account { tag(&key(k), TagKind::Account, e) } else { tag(&key(k), TagKind::Device(&[5; 16]), e) };
    let m = tag(&key(if k == 5 { 55 } else { 56 }), TagKind::Mailbox, e);
    bundle([slot0, m, rand_tag(rng), rand_tag(rng), rand_tag(rng)], seed, 4, 2, now)
}

/// O's keys rotate while its mailbox M holds bundles under the old ones. A device of O that has the
/// new set collects them, however long after (its old set is no longer listened on), and so does
/// one that missed the rotation and still lists the old set's tags. A device that only knows the
/// old set (a contact blocked since could claim it) gets nothing under the new one.
#[test]
fn what_a_mailbox_holds_under_the_owners_previous_tag_key_is_handed_over() {
    let mut rng = TestRng::seeded(50);
    let mut m = mailbox();
    let old = [under(5, false, 1, &mut rng, T0), under(5, true, 2, &mut rng, T0)];
    let old_ids: Vec<[u8; 16]> = old.iter().map(|b| *b.bundle_id()).collect();
    for b in old {
        m.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
    }
    // two days later O rotated, and new bundles came under the new set
    let t = T0 + 2 * DAY;
    m.step(Input::SetDuties(vec![rotated_duty()]), t, &mut rng);
    let new = [under(6, false, 3, &mut rng, t), under(6, true, 4, &mut rng, t)];
    let new_ids: Vec<[u8; 16]> = new.iter().map(|b| *b.bundle_id()).collect();
    for b in new {
        m.step(Input::OracleBundle { bundle: b }, t, &mut rng);
    }
    // old keys are for what is held: nothing new is taken under them
    let late = under(5, false, 5, &mut rng, t);
    let il = *late.bundle_id();
    m.step(Input::OracleBundle { bundle: late }, t, &mut rng);
    assert!(!in_box(&m, &il, &O), "nothing new under the old mailbox key");

    // ten days after: the old set's listening (4 epochs) is long over
    let t = T0 + 12 * DAY;
    m.step(Input::Tick, t, &mut rng);
    let at = |k: u8, dev: u8| {
        let mut r = Router::new(params(), t);
        r.step(Input::SetSources { own: TagSource { tag_key: key(k), device_id: [dev; 16] }, duties: vec![] }, t, &mut TestRng::seeded(60 + u64::from(k + dev)));
        r
    };
    let missed = handed_to(&mut m, &mut at(5, 5), 1, t + 5_000, &mut rng);
    assert!(old_ids.iter().all(|id| missed.contains(id)), "to a device that missed the rotation: {missed:?}");
    assert!(new_ids.iter().all(|id| !missed.contains(id)), "nothing of the new set for a claim of the old one");
    // the account's bundle was handed to device 5 (recorded); the other goes until it is acked
    let has_new = handed_to(&mut m, &mut at(6, 5), 2, t + 10_000, &mut rng);
    assert!(has_new.contains(&old_ids[0]) && new_ids.iter().all(|id| has_new.contains(id)), "to a device with the new set: {has_new:?}");
    let other = handed_to(&mut m, &mut at(6, 6), 3, t + 15_000, &mut rng);
    let mut want = vec![old_ids[1], new_ids[1]];
    want.sort_unstable();
    let mut other = other;
    other.sort_unstable();
    assert_eq!(other, want, "the account's bundles to its other device");
    assert!(old_ids.iter().chain(&new_ids).all(|id| in_box(&m, id, &O)), "kept until acked");
}

/// The other end: a device of O whose old set is gone (its listening ended) still has the old
/// set's mailbox keys, and takes a bundle under one to the session. They are not in its interest
/// filter nor among its tags at the anchors, and a bundle the session cannot open (another device's
/// of O) is carried on like any other.
#[test]
fn a_held_mailbox_key_recognises_what_a_mailbox_hands_over() {
    let mut rng = TestRng::seeded(51);
    let t = T0 + 12 * DAY;
    let dev = |held: Vec<SecretBytes<32>>| {
        let mut r = Router::new(params(), t);
        let mut rng = TestRng::seeded(61);
        r.step(Input::SetSources { own: TagSource { tag_key: key(6), device_id: [5; 16] }, duties: vec![] }, t, &mut rng);
        r.step(Input::SetHeldMailboxKeys(held), t, &mut rng);
        r
    };
    let mut d5 = dev(vec![key(77), key(55)]);
    let plain = dev(vec![]);
    assert!(d5.interest() == plain.interest() && d5.listen_tags() == plain.listen_tags(), "never advertised");
    let session = |r: &mut Router, b: &Bundle, rng: &mut TestRng| r.step(Input::OracleBundle { bundle: b.clone() }, t, rng).iter().any(|o| matches!(o, Output::ToSession { .. }));
    // built up to 30 epochs ago, or a later slot's tag of the epoch after next
    for (seed, at) in [(1, t - 30 * DAY), (2, T0), (3, t + 2 * DAY)] {
        let b = under(5, false, seed, &mut rng, at);
        assert!(session(&mut d5, &b, &mut rng), "to the session: {seed}");
    }
    let b = under(5, false, 4, &mut rng, T0 + 10 * DAY);
    let id = *b.bundle_id();
    assert!(!session(&mut dev(vec![]), &b, &mut rng), "control: not without the key");
    assert!(session(&mut d5, &b, &mut rng));
    d5.step(Input::DecryptFailed { bundle_id: id }, t, &mut rng);
    assert_eq!(d5.stores().held.get(&id).map(|h| h.store), Some(StoreKind::Relay), "another device's: carried");
    let mut stranger = Router::new(params(), t);
    stranger.step(Input::SetSources { own: TagSource { tag_key: key(9), device_id: [9; 16] }, duties: vec![] }, t, &mut rng);
    d5.step(Input::Tick, t + 5_000, &mut rng);
    let seen = contact(&mut [&mut d5, &mut stranger], 1, t + 5_000, &mut rng);
    assert_eq!(sent_by_0(&seen), vec![(id, Case::R)], "and goes on");
    // under none of the keys once they are gone (their hold ended)
    d5.step(Input::SetHeldMailboxKeys(vec![]), t, &mut rng);
    assert!(!session(&mut d5, &under(5, false, 6, &mut rng, T0), &mut rng));
    // paused, it still takes its own
    let mut d5 = dev(vec![key(55)]);
    d5.step(Input::SetContribution(hp_route::Contribution::Paused), t, &mut rng);
    assert!(session(&mut d5, &under(5, false, 7, &mut rng, T0), &mut rng));
}

// ----------------------------------- tags that are not valid yet when the bundle comes (Q-6d-1)

/// A sender's bundle for O's device 5 with the mailbox tags `slots` in slots 1 to 3 (random where
/// `None`) and the mailbox lifetime.
fn sent_with(slots: [Option<[u8; 8]>; 3], seed: u8, priority: u8, rng: &mut TestRng, now: u64) -> Bundle {
    let s = slots.map(|t| t.unwrap_or_else(|| rand_tag(rng)));
    let fields = BundleFields {
        priority,
        hops_left: 32,
        copies: 8,
        expiry: (now / 60_000) as u32 + 30 * 24 * 60,
        postage_nonce: [0; 8],
        tags: [dev_tag(5, now), s[0], s[1], s[2], rand_tag(rng)],
        payload: Payload::Sealed(Box::new([seed; 408])),
    };
    let fields = BundleFields { payload: Payload::Sealed(Box::new(payload(&fields.tags, seed, now))), ..fields };
    let mut b = Bundle::new(BundleKind::Msg, fields).unwrap();
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    b
}

/// Ten minutes before a midnight, and the first tick after it.
const EVE: u64 = (T0 / DAY + 1) * DAY - 600_000;
const NEXT: u64 = EVE + 601_000;

fn mailbox_on(now: u64, duties: Vec<MailboxDuty>, rng: &mut TestRng) -> Router {
    let mut m = Router::new(params(), now);
    m.step(Input::SetSources { own: TagSource { tag_key: key(7), device_id: [7; 16] }, duties }, now, rng);
    m
}

fn kind(m: &Router, id: &[u8; 16]) -> Option<StoreKind> {
    m.stores().held.get(id).map(|h| h.store)
}

/// The first tag is of the last day a mailbox lists, so a sender whose clock is minutes ahead just
/// before midnight makes one that is valid only tomorrow. The mailbox carries the bundle as any
/// relay until then, and from midnight it is in O's bucket: 30 days, by D′ only.
#[test]
fn a_bundle_that_came_a_day_early_goes_into_the_bucket_when_its_tag_is_valid() {
    let mut rng = TestRng::seeded(60);
    let mut m = mailbox_on(EVE, vec![duty(O, 5, MAILBOX_QUOTA_PER_OWNER)], &mut rng);
    let tag4 = mbox_tag(5, EVE + 4 * DAY);
    let x = sent_with([Some(tag4), None, None], 1, 2, &mut rng, EVE);
    let id = *x.bundle_id();
    hand_over(&mut m, x, EVE, &mut rng);
    assert_eq!(kind(&m, &id), Some(StoreKind::Relay), "not O's yet: carried");
    m.persist_changes();
    m.step(Input::Tick, NEXT, &mut rng);
    assert_eq!(kind(&m, &id), Some(StoreKind::Mailbox(O)), "O's from midnight");
    assert_eq!(m.stores().used_mailbox.get(&O), Some(&ITEM_SIZE));
    assert_eq!(m.stores().used_relay, 0);
    let rows: Vec<Option<[u8; 32]>> = m.persist_changes().into_iter().filter_map(|c| match c { PersistChange::Put { mailbox, .. } | PersistChange::Remove { mailbox, .. } => Some(mailbox), PersistChange::Own { .. } => None }).collect();
    assert_eq!(rows, vec![None, Some(O)], "its row moves with it");
    // no carrier takes it, and O's device gets it long after a relay's 72 h
    let seen = contact(&mut [&mut m, &mut node_on(3, NEXT)], 2, NEXT + 5_000, &mut rng);
    assert!(sent_by_0(&seen).is_empty(), "not carried: {seen:?}");
    let late = NEXT + 20 * DAY;
    m.step(Input::Tick, late, &mut rng);
    let got = sent_by_0(&contact(&mut [&mut m, &mut node_on(5, late)], 3, late, &mut rng));
    assert_eq!(got, vec![(id, Case::Dp)], "handed to O's device on day 20");
}

/// A bundle can be the first thing that comes in a new day, before the first tick: in the second
/// after midnight, or when a PC wakes from sleep. The day's tags count from there on, for a duty's
/// owner and for this device itself.
#[test]
fn what_comes_first_in_a_new_day_is_known_by_that_days_tags() {
    let mut rng = TestRng::seeded(64);
    for (seed, day) in [(1u8, 1u64), (2, 5)] {
        let now = NEXT + (day - 1) * DAY;
        let mut m = mailbox_on(EVE, vec![duty(O, 5, MAILBOX_QUOTA_PER_OWNER)], &mut rng);
        let x = sent_with([Some(mbox_tag(5, now + 3 * DAY)), None, None], seed, 2, &mut rng, now);
        let id = *x.bundle_id();
        hand_over(&mut m, x, now, &mut rng);
        assert_eq!(kind(&m, &id), Some(StoreKind::Mailbox(O)), "O's at once, day {day}");
        m.step(Input::Tick, now + 1_000, &mut rng);
        assert_eq!(kind(&m, &id), Some(StoreKind::Mailbox(O)));
    }
}

fn node_on(i: u8, now: u64) -> Router {
    let mut r = Router::new(params(), now);
    r.step(Input::SetSources { own: TagSource { tag_key: key(i), device_id: [i; 16] }, duties: vec![] }, now, &mut TestRng::seeded(u64::from(i)));
    r
}

/// What was here before for another reason stays as it is: a copy carried since before the duty,
/// and this device's own bundles; and a duty that takes nothing takes nothing at midnight.
#[test]
fn only_what_came_early_goes_into_a_bucket_at_midnight() {
    let mut rng = TestRng::seeded(61);
    let full = || duty(O, 5, MAILBOX_QUOTA_PER_OWNER);
    let mut m = mailbox_on(EVE, vec![], &mut rng);
    let carried = sent_with([Some(mbox_tag(5, EVE + 3 * DAY)), None, None], 1, 2, &mut rng, EVE);
    let ic = *carried.bundle_id();
    hand_over(&mut m, carried, EVE, &mut rng);
    m.step(Input::SetDuties(vec![full()]), EVE, &mut rng);
    let own = sent_with([Some(mbox_tag(5, EVE + 4 * DAY)), None, None], 2, 2, &mut rng, EVE);
    let io = *own.bundle_id();
    m.step(Input::Own { bundle: own, ack_secret: None }, EVE, &mut rng);
    m.step(Input::Tick, NEXT, &mut rng);
    assert_eq!(kind(&m, &ic), Some(StoreKind::Relay), "carried since before the duty");
    assert_eq!(kind(&m, &io), Some(StoreKind::Own), "its own");
    for d in [MailboxDuty { serving: false, ..full() }, duty(O, 5, 0)] {
        let mut m = mailbox_on(EVE, vec![d], &mut rng);
        let x = sent_with([Some(mbox_tag(5, EVE + 4 * DAY)), None, None], 3, 2, &mut rng, EVE);
        let id = *x.bundle_id();
        hand_over(&mut m, x, EVE, &mut rng);
        m.step(Input::Tick, NEXT, &mut rng);
        assert_eq!(kind(&m, &id), Some(StoreKind::Relay), "released, or quota 0");
    }
}

/// The bucket takes them by the owner's quota and eviction order, as if they came now. One that it
/// refuses stays a relay's copy, with a relay's time.
#[test]
fn what_came_early_is_within_the_owners_quota() {
    // the bundles' ids, and with them the order in the store, differ from seed to seed
    for seed in 0..40 {
        let mut rng = TestRng::seeded(6200 + seed);
        let mut m = mailbox_on(EVE, vec![duty(O, 5, 3 * ITEM_SIZE)], &mut rng);
        let mut ids = Vec::new();
        for i in 0..6u8 {
            // two of the lowest priority arrived in time, then four early ones; the last ranks lowest
            let (days, prio) = if i < 2 { (3, 5) } else if i < 5 { (4, 1) } else { (4, 7) };
            let b = sent_with([Some(mbox_tag(5, EVE + days * DAY)), None, None], i, prio, &mut rng, EVE);
            ids.push(*b.bundle_id());
            hand_over(&mut m, b, EVE, &mut rng);
        }
        let until: Vec<u32> = ids.iter().map(|id| m.stores().held[id].stored_expiry_min).collect();
        let mut seen = Vec::new();
        for o in m.step(Input::Tick, NEXT, &mut rng) {
            if let Output::Event(RouteEvent::Evicted { bundle_id }) = o {
                seen.push(bundle_id);
            }
        }
        assert!(m.stores().within(&m.quotas()));
        let mut bucket = m.stores().mailbox_ids(&O);
        bucket.sort();
        let mut want = ids[2..5].to_vec();
        want.sort();
        assert_eq!(bucket, want, "the three of the highest priority");
        assert!(seen.contains(&ids[0]) && seen.contains(&ids[1]), "the two in time are evicted, and said so");
        assert_eq!((kind(&m, &ids[5]), m.stores().held[&ids[5]].stored_expiry_min), (Some(StoreKind::Relay), until[5]), "refused: still a relay's");
    }
}

/// §5.4 "Owners with the same keys": also for a tag that is valid later, each owner's bucket gets
/// what it would without the other. A gives M the key O gave another mailbox, whose tag is valid
/// today, O's own a day later: O's bucket has it from then, and A's release takes nothing from it.
#[test]
fn an_early_tag_brings_a_bundle_into_the_owners_bucket_beside_anothers() {
    for a in A_IDS {
        let mut rng = TestRng::seeded(63);
        let other = |serving| MailboxDuty { mbox_key: key(77), serving, ..duty(a, 30, MAILBOX_QUOTA_PER_OWNER) };
        let dv = || duty(O, 5, MAILBOX_QUOTA_PER_OWNER);
        let mut m = mailbox_on(EVE, vec![other(true), dv()], &mut rng);
        let today = tag(&key(77), TagKind::Mailbox, EVE / DAY + 3);
        let x = sent_with([Some(mbox_tag(5, EVE + 4 * DAY)), Some(today), None], 1, 2, &mut rng, EVE);
        let id = *x.bundle_id();
        hand_over(&mut m, x, EVE, &mut rng);
        assert!(in_box(&m, &id, &a) && !in_box(&m, &id, &O), "today it is A's alone");
        m.step(Input::Tick, NEXT, &mut rng);
        assert!(in_box(&m, &id, &a) && in_box(&m, &id, &O), "and O's from midnight");
        assert_eq!(m.stores().used_mailbox_total, ITEM_SIZE, "counted once");
        m.step(Input::DropDuty(a), NEXT, &mut rng);
        assert!(in_box(&m, &id, &O));
        // both valid from the same midnight
        let mut m = mailbox_on(EVE, vec![copied_mbox(a, MAILBOX_QUOTA_PER_OWNER), dv()], &mut rng);
        let y = sent_with([Some(mbox_tag(5, EVE + 4 * DAY)), None, None], 2, 2, &mut rng, EVE);
        let id = *y.bundle_id();
        hand_over(&mut m, y, EVE, &mut rng);
        m.step(Input::Tick, NEXT, &mut rng);
        assert!(in_box(&m, &id, &a) && in_box(&m, &id, &O), "in both buckets");
    }
}

/// The device is off over midnight: a relay copy, and one in another owner's bucket, restored from
/// their rows before the duties are set, go into O's bucket at the start.
#[test]
fn what_came_early_goes_into_the_bucket_after_a_restart_too() {
    let mut rng = TestRng::seeded(64);
    let a = A_IDS[0];
    let duties = || vec![MailboxDuty { mbox_key: key(77), ..duty(a, 30, MAILBOX_QUOTA_PER_OWNER) }, duty(O, 5, MAILBOX_QUOTA_PER_OWNER)];
    let mut m = mailbox_on(EVE, duties(), &mut rng);
    let tag4 = Some(mbox_tag(5, EVE + 4 * DAY));
    let x = sent_with([tag4, None, None], 1, 2, &mut rng, EVE);
    let y = sent_with([tag4, Some(tag(&key(77), TagKind::Mailbox, EVE / DAY + 3)), None], 2, 2, &mut rng, EVE);
    let ids = [*x.bundle_id(), *y.bundle_id()];
    hand_over(&mut m, x, EVE, &mut rng);
    hand_over(&mut m, y, EVE, &mut rng);
    let rows = m.persist_changes();
    let mut m = Router::new(params(), NEXT + 3_600_000);
    for c in rows {
        if let PersistChange::Put { mailbox, blob, .. } = c {
            m.step(Input::Restore { blob, mailbox }, NEXT + 3_600_000, &mut rng);
        }
    }
    m.step(Input::SetSources { own: TagSource { tag_key: key(7), device_id: [7; 16] }, duties: duties() }, NEXT + 3_600_000, &mut rng);
    assert!(ids.iter().all(|id| in_box(&m, id, &O)));
    assert!(in_box(&m, &ids[1], &a) && !in_box(&m, &ids[0], &a));
}

/// A relay copy that was handed over whole (0 copies left, listed as given away) is held for its
/// owners from midnight, and the end of the link that the hand-over was open on gives nothing back
/// and takes it out of no bucket.
#[test]
fn a_copy_handed_over_whole_is_held_for_the_owners_from_midnight() {
    let a = A_IDS[0];
    let mut rng = TestRng::seeded(65);
    let mut m = mailbox_on(EVE, vec![copied_mbox(a, MAILBOX_QUOTA_PER_OWNER), duty(O, 5, MAILBOX_QUOTA_PER_OWNER)], &mut rng);
    let (mut c, mut z) = (node_on(3, EVE), node_on(9, EVE));
    // slot 3 is the tag of device 9, a neighbour of C: M gives C every copy (case L)
    let x = sent_with([Some(mbox_tag(5, EVE + 4 * DAY)), None, Some(dev_tag(9, EVE))], 1, 2, &mut rng, EVE);
    let id = *x.bundle_id();
    m.step(Input::OracleBundle { bundle: x }, EVE, &mut rng);
    let now = NEXT - 10_000;
    up(&mut [&mut c, &mut z], 9, now, &mut rng);
    settle(&mut [&mut c, &mut z], 9, now, &mut rng);
    up(&mut [&mut m, &mut c], 4, now, &mut rng);
    let seen = settle(&mut [&mut m, &mut c], 4, now, &mut rng);
    assert!(sent_by_0(&seen).contains(&(id, Case::L)), "{seen:?}");
    assert_eq!(m.stores().held.get(&id).map(|h| h.copies), Some(0));
    m.step(Input::Tick, NEXT, &mut rng);
    assert!(in_box(&m, &id, &O) && in_box(&m, &id, &a));
    m.step(Input::LinkDown { link: 4 }, NEXT + 1_000, &mut rng);
    assert!(in_box(&m, &id, &O) && in_box(&m, &id, &a), "still in both buckets");
    assert_eq!(m.stores().held.get(&id).map(|h| h.copies), Some(1));
    assert!(m.stores().within(&m.quotas()));
    assert_eq!(handed_to(&mut m, &mut node_on(5, NEXT), 5, NEXT + 5_000, &mut rng), vec![id]);
}

// --------------------------------------------- the cover is checked before a bucket takes it (M1b §6.7)

/// `b` with the same tags and another payload, or under another header.
fn like(b: &Bundle, seed: Option<u8>, expiry: u32, bits: u8) -> Bundle {
    let payload = match (seed, b.payload()) {
        (Some(s), _) => Payload::Sealed(Box::new([s; 408])),
        (None, p) => p.clone(),
    };
    let mut x = Bundle::new(BundleKind::Msg, BundleFields { priority: 2, hops_left: 32, copies: 8, expiry, postage_nonce: [0; 8], tags: *b.tags(), payload }).unwrap();
    x.set_postage_nonce(postage_mint(x.bundle_id(), bits).unwrap());
    x
}

/// Whoever sees a bundle for O go by can copy its tags and put anything behind them. That is taken
/// and carried on as a stranger's, but never into O's bucket.
#[test]
fn a_bundle_whose_cover_does_not_fit_never_comes_into_the_bucket() {
    let mut rng = TestRng::seeded(80);
    let mut m = mailbox();
    let b = to_owner(1, &mut rng, T0);
    let (id, end) = (*b.bundle_id(), b.expiry());
    for seed in 2..200 {
        let x = like(&b, Some(seed), end, 4);
        let out = m.step(Input::OracleBundle { bundle: x.clone() }, T0, &mut rng);
        assert!(!out.iter().any(|o| matches!(o, Output::Event(RouteEvent::Refused { .. }))), "its sender learns nothing");
        assert_eq!(kind(&m, x.bundle_id()), Some(StoreKind::Relay));
    }
    m.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
    assert!(in_box(&m, &id, &O));
    assert_eq!(m.stores().mailbox_ids(&O), [id]);
}

/// What goes under a tag that the mailbox doesn't know (a request, or a set of O's that isn't here
/// yet) can't be checked. It has a small part of the bucket, and takes nothing from the rest. Once
/// the set comes, what fits it counts as the rest does, and what has its tag and doesn't fit goes.
#[test]
fn what_cannot_be_checked_takes_a_small_part_only() {
    let mut rng = TestRng::seeded(81);
    let mut m = mailbox();
    let most = (hp_wire::consts::MAILBOX_UNCHECKED_QUOTA / ITEM_SIZE) as usize;
    let genuine = to_owner(1, &mut rng, T0);
    let g = *genuine.bundle_id();
    m.step(Input::OracleBundle { bundle: genuine }, T0, &mut rng);
    // under O's next set, with the mailbox tag of the one that stands
    let e = T0 / DAY;
    let next = |rng: &mut TestRng, seed: u8, wrong: bool| {
        let tags = [tag(&key(6), TagKind::Device(&[5; 16]), e), mbox_tag(5, T0), rand_tag(rng), rand_tag(rng), rand_tag(rng)];
        let b = bundle(tags, seed, 8, 2, T0);
        // more postage than the flood below, so that none of it goes for that
        like(&b, wrong.then_some(seed), b.expiry(), 14)
    };
    let (fits, wrong) = (next(&mut rng, 2, false), next(&mut rng, 3, true));
    let (f, w) = (*fits.bundle_id(), *wrong.bundle_id());
    for b in [fits, wrong] {
        m.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
    }
    for i in 0..most + 300 {
        let b = bundle([rand_tag(&mut rng), mbox_tag(5, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], (i % 200) as u8, 8, 2, T0);
        m.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
    }
    assert_eq!((m.stores().unchecked_ids(&O).len(), m.stores().mailbox_ids(&O).len()), (most, most + 1));
    assert!([g, f, w].iter().all(|x| in_box(&m, x, &O)));
    assert!(!m.stores().is_unchecked(&O, &g) && m.stores().is_unchecked(&O, &f) && m.stores().is_unchecked(&O, &w));
    m.step(Input::SetDuties(vec![MailboxDuty { owner_tag_key: key(6), prev_tag_keys: vec![(key(5), e + 4)], ..duty(O, 5, MAILBOX_QUOTA_PER_OWNER) }]), T0 + 1_000, &mut rng);
    assert!(in_box(&m, &f, &O) && !m.stores().is_unchecked(&O, &f), "what fits the new set is checked now");
    assert!(!in_box(&m, &w, &O), "what doesn't goes");
    assert!(in_box(&m, &g, &O));
    // and the same after a restart: what was in the bucket is checked again
    let mut m2 = Router::new(params(), T0 + 2_000);
    for c in m.persist_changes() {
        if let PersistChange::Put { blob, mailbox: Some(o), .. } = c {
            m2.step(Input::Restore { blob, mailbox: Some(o) }, T0 + 2_000, &mut rng);
        }
    }
    m2.step(Input::SetSources { own: TagSource { tag_key: key(7), device_id: [7; 16] }, duties: vec![rotated_duty()] }, T0 + 2_000, &mut rng);
    assert_eq!(m2.stores().mailbox_ids(&O).len(), m.stores().mailbox_ids(&O).len());
    assert!(!m2.stores().is_unchecked(&O, &g) && !m2.stores().is_unchecked(&O, &f));
    assert_eq!(m2.stores().unchecked_ids(&O).len(), most - 2);
}

/// Whoever carries a genuine bundle can put its tags and payload under new headers. A copy that ends
/// in five minutes, with more postage, doesn't end the genuine one, in whatever order they come, and
/// a hundred that each last longer leave two in the bucket.
#[test]
fn copies_under_other_headers_neither_end_the_genuine_one_nor_fill_the_bucket() {
    let mut rng = TestRng::seeded(82);
    let minutes = |d: u64| ((T0 + d) / 60_000) as u32;
    for genuine_first in [true, false] {
        let mut m = mailbox();
        let base = to_owner(1, &mut rng, T0);
        let genuine = like(&base, None, minutes(30 * DAY), 6);
        let quick = like(&base, None, minutes(300_000), 12);
        let (g, q) = (*genuine.bundle_id(), *quick.bundle_id());
        let both = if genuine_first { [genuine, quick] } else { [quick, genuine] };
        for b in both {
            m.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
        }
        assert!(in_box(&m, &g, &O) && in_box(&m, &q, &O), "first: {genuine_first}");
        let t = T0 + 3_600_000;
        m.step(Input::Tick, t, &mut rng);
        let mut d5 = node(5, vec![]);
        let got = handed_to(&mut m, &mut d5, 1, t, &mut rng);
        assert!(got.contains(&g), "O's device gets the envelope an hour later");
        // each lasts longer than the one before, with less postage than the best
        for k in 0..100 {
            let x = like(&base, None, minutes(30 * DAY) - 200 + k, 4);
            m.step(Input::OracleBundle { bundle: x }, t, &mut rng);
        }
        assert_eq!(m.stores().mailbox_ids(&O).len(), 2);
        assert!(in_box(&m, &g, &O), "none of them lasted longer");
        for k in 1..100 {
            let x = like(&base, None, minutes(30 * DAY) + k, 4);
            m.step(Input::OracleBundle { bundle: x }, t, &mut rng);
        }
        assert_eq!(m.stores().mailbox_ids(&O).len(), 2);
        // one more that is as good as what is there is carried on as a stranger's
        let x = like(&base, None, minutes(DAY), 5);
        m.step(Input::OracleBundle { bundle: x.clone() }, t, &mut rng);
        assert_eq!(kind(&m, x.bundle_id()), Some(StoreKind::Relay));
    }
}

/// `MAILBOX_FETCHED`: a device of O takes out of the bucket what names it alone, and nothing else.
#[test]
fn a_device_takes_out_only_what_is_for_itself() {
    let mut rng = TestRng::seeded(83);
    let mut m = mailbox();
    let e = T0 / DAY;
    let give = |m: &mut Router, slot0: [u8; 8], rng: &mut TestRng| {
        let b = bundle([slot0, mbox_tag(5, T0), rand_tag(rng), rand_tag(rng), rand_tag(rng)], 9, 8, 2, T0);
        let id = *b.bundle_id();
        m.step(Input::OracleBundle { bundle: b }, T0, rng);
        assert!(in_box(m, &id, &O));
        id
    };
    let own = give(&mut m, tag(&key(5), TagKind::Device(&[5; 16]), e), &mut rng);
    let other = give(&mut m, tag(&key(5), TagKind::Device(&[6; 16]), e), &mut rng);
    let account = give(&mut m, tag(&key(5), TagKind::Account, e), &mut rng);
    let unknown = give(&mut m, rand_tag(&mut rng), &mut rng);
    let all = vec![own, other, account, unknown];
    // somebody else, or another account's device with the same id, takes nothing
    m.step(Input::MailboxFetched { owner: [0x66; 32], device: [5; 16], bundles: all.clone() }, T0, &mut rng);
    m.step(Input::MailboxFetched { owner: O, device: [9; 16], bundles: all.clone() }, T0, &mut rng);
    assert!(all.iter().all(|id| in_box(&m, id, &O)));
    m.step(Input::MailboxFetched { owner: O, device: [5; 16], bundles: all }, T0, &mut rng);
    assert!(!in_box(&m, &own, &O) && !m.holds(&own));
    assert!([other, account, unknown].iter().all(|id| in_box(&m, id, &O)));
}

/// A phone's cap is as large as one owner's quota for now (`orch/memory-caps`). O has 20 bundles
/// here. A second owner, a contact as well, fills the rest and goes on, a minute later each: are O's
/// messages still here, though O has far less than its share?
#[test]
fn an_owner_who_fills_the_mailbox_pushes_out_nobody_who_has_less() {
    let mut rng = TestRng::seeded(78);
    let p = params().with_quotas(50 << 20, 200 << 20, 100 * ITEM_SIZE, 100 * ITEM_SIZE);
    let mut m = node_with(7, p, vec![duty(O, 5, 100 * ITEM_SIZE), duty([0x0B; 32], 20, 100 * ITEM_SIZE)]);
    let mut mine = Vec::new();
    for i in 0..20 {
        let b = to_owner(i, &mut rng, T0);
        mine.push(*b.bundle_id());
        m.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
    }
    assert!(mine.iter().all(|id| m.holds(id)), "control");
    let mut left = Vec::new();
    for i in 0..200u8 {
        let now = T0 + (u64::from(i) + 1) * 60_000;
        let b = bundle([dev_tag(20, now), mbox_tag(20, now), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], i, 8, 2, now);
        m.step(Input::OracleBundle { bundle: b }, now, &mut rng);
        if i % 40 == 39 {
            left.push(mine.iter().filter(|id| m.holds(id)).count());
        }
    }
    assert_eq!(left, vec![20; 5], "O's, after 40, 80, .. 200 of the other owner");
    assert!(m.stores().used_mailbox_total <= 100 * ITEM_SIZE);
}

/// A bundle in the buckets of both leaves only the one that is fullest: O still has it.
#[test]
fn a_shared_bundle_leaves_the_fullest_mailbox_only() {
    let mut rng = TestRng::seeded(79);
    const P: [u8; 32] = [0x0B; 32];
    let p = params().with_quotas(50 << 20, 200 << 20, 40 * ITEM_SIZE, 40 * ITEM_SIZE);
    let mut m = node_with(7, p, vec![duty(O, 5, 40 * ITEM_SIZE), duty(P, 20, 40 * ITEM_SIZE)]);
    let both: Vec<[u8; 16]> = (0..10u8)
        .map(|i| {
            let b = bundle([rand_tag(&mut rng), mbox_tag(5, T0), mbox_tag(20, T0), rand_tag(&mut rng), rand_tag(&mut rng)], i, 8, 2, T0);
            let id = *b.bundle_id();
            m.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
            id
        })
        .collect();
    assert!(both.iter().all(|id| in_bucket_of(&m, id, O) && in_bucket_of(&m, id, P)), "control: in both");
    for i in 0..100u8 {
        let now = T0 + (u64::from(i) + 1) * 60_000;
        let b = bundle([dev_tag(20, now), mbox_tag(20, now), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], i, 8, 2, now);
        m.step(Input::OracleBundle { bundle: b }, now, &mut rng);
    }
    assert!(both.iter().all(|id| in_bucket_of(&m, id, O)), "O has them all");
    // the bucket keeps the most postage, so how many of these go is up to that; some do
    let gone = both.iter().filter(|id| !in_bucket_of(&m, id, P)).count();
    assert!(gone > 0, "P's went for its own newer ones");
    assert!(m.stores().used_mailbox_total <= 40 * ITEM_SIZE);
}

fn in_bucket_of(m: &Router, id: &[u8; 16], owner: [u8; 32]) -> bool {
    m.stores().in_mailbox(id, &owner)
}
