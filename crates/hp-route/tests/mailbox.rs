//! M5a §5 (step 6d, the router side): mailbox duty by owner and quota (§5.4, test M3), and own
//! listen tags apart from the duties' tags (§5.4, §6.4).

use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_mint, tag, SecretBytes, TagKind};
use hp_route::router::tag_positions;
use hp_route::store::{StoreKind, ITEM_SIZE};
use hp_route::{Case, Input, MailboxAnswer, MailboxDuty, Output, PersistChange, RouteEvent, RouteParams, Router, TagSource};
use hp_wire::consts::MAILBOX_QUOTA_PER_OWNER;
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
    MailboxDuty { owner, quota, owner_tag_key: key(i), mbox_key: key(i.wrapping_add(50)), owner_devices: vec![[i; 16], [i.wrapping_add(1); 16]] }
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

fn bundle(tags: [[u8; 8]; 5], seed: u8, copies: u8, priority: u8, now: u64) -> Bundle {
    let mut b = Bundle::new(
        BundleKind::Msg,
        BundleFields { priority, hops_left: 32, copies, expiry: (now / 60_000) as u32 + 72 * 60, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new([seed; 408])) },
    )
    .unwrap();
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    b
}

/// A bundle from the sender to O's device 5, with O's mailbox tag in slot 1.
fn to_owner(seed: u8, rng: &mut TestRng, now: u64) -> Bundle {
    bundle([dev_tag(5, now), mbox_tag(5, now), rand_tag(rng), rand_tag(rng), rand_tag(rng)], seed, 8, 2, now)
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
    let p = params().with_quotas(50 << 20, 200 << 20, per_owner, cap);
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
            let count = st.held.values().filter(|h| h.store == StoreKind::Mailbox(*ow)).count() as u64;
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
