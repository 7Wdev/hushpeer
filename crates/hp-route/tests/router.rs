//! `hp-route` behaviour (spec §4, §6–§10): two or three routers connected directly, frames
//! exchanged round by round as the simulator does.

use std::collections::BTreeMap;

use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_mint, tag, SecretBytes, TagKind};
use hp_route::{commit_of, Case, Input, MailboxDuty, Output, PersistChange, RouteEvent, RouteParams, Router, Served, TagSource};
use hp_route::store::ITEM_SIZE;
use hp_route::filter::{bloom_build, bloom_test, link_salt};
use hp_wire::consts::MAILBOX_QUOTA_PER_OWNER;
use hp_wire::{Bundle, BundleFields, BundleKind, Frame, FrameSize, Payload, SymbolPayload};

const T0: u64 = 1_764_000_000_000;

fn params() -> RouteParams {
    RouteParams::production().with_min_postage(4, 4)
}

fn key(i: u8) -> SecretBytes<32> {
    SecretBytes::from_array([i; 32])
}

fn node(i: u8, duties: Vec<MailboxDuty>) -> Router {
    let mut r = Router::new(params(), T0);
    let mut rng = TestRng::seeded(u64::from(i));
    r.step(Input::SetSources { own: TagSource { tag_key: key(i), device_id: [i; 16] }, duties }, T0, &mut rng);
    r
}

/// M4 §6.1: `tags` served for one client (key 1).
fn served(tags: &[[u8; 8]]) -> Vec<Served> {
    tags.iter().map(|t| Served { tag: *t, client: 1 }).collect()
}

fn dev_tag(i: u8, now: u64) -> [u8; 8] {
    tag(&key(i), TagKind::Device(&[i; 16]), now / 86_400_000)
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

fn symbol(seed: u8, priority: u8, now: u64) -> Bundle {
    let p = SymbolPayload { object_id: [seed; 16], symbol_index: 0, symbol: [seed; 320], mac: [seed; 12] };
    let mut b = Bundle::new(
        BundleKind::Symbol,
        BundleFields { priority, hops_left: 32, copies: 1, expiry: (now / 60_000) as u32 + 72 * 60, postage_nonce: [0; 8], tags: [[seed; 8]; 5], payload: Payload::Symbol(Box::new(p)) },
    )
    .unwrap();
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    b
}

/// What a contact produced.
#[derive(Default)]
struct Seen {
    to_session: Vec<(usize, [u8; 16])>,
    transfers: Vec<(usize, [u8; 16], Case)>,
    frames: usize,
}

/// Runs a contact between routers `a` and `b` on link `l` until neither sends.
/// `decrypt(node, bundle_id)` answers a `ToSession`.
type Decrypt<'a> = dyn Fn(usize, &[u8; 16]) -> Option<[u8; 16]> + 'a;

fn contact(rs: &mut [&mut Router; 2], l: u64, now: u64, rng: &mut TestRng, decrypt: &Decrypt<'_>) -> Seen {
    let mut seen = Seen::default();
    for (k, r) in rs.iter_mut().enumerate() {
        r.step(Input::LinkUp { link: l, frame: FrameSize::S, link_secret: [7; 32], uplink: false, metered: false }, now, rng);
        let _ = k;
    }
    for _round in 0..200 {
        let mut any = false;
        for side in 0..2 {
            let outs = rs[side].step(Input::Pull { link: l, max_frames: 1000 }, now, rng);
            for o in outs {
                match o {
                    Output::Frame { plaintext, .. } => {
                        any = true;
                        seen.frames += 1;
                        let back = rs[1 - side].step(Input::Frame { link: l, plaintext }, now, rng);
                        for b in back {
                            if let Output::ToSession { bundle_id, .. } = b {
                                seen.to_session.push((1 - side, bundle_id));
                                let ack = decrypt(1 - side, &bundle_id);
                                let r2 = if ack.is_some() { Input::AckProduced { bundle_id, ack_secret: ack } } else { Input::DecryptFailed { bundle_id } };
                                rs[1 - side].step(r2, now, rng);
                            }
                        }
                    }
                    Output::Event(RouteEvent::Transfer { bundle_id, case, .. }) => seen.transfers.push((side, bundle_id, case)),
                    // the sender's own session (M4 §6.2: a cloaked bundle released on hand-over)
                    Output::ToSession { bundle_id, .. } => {
                        seen.to_session.push((side, bundle_id));
                        let ack = decrypt(side, &bundle_id);
                        let r2 = if ack.is_some() { Input::AckProduced { bundle_id, ack_secret: ack } } else { Input::DecryptFailed { bundle_id } };
                        rs[side].step(r2, now, rng);
                    }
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

fn rand_tag(rng: &mut TestRng) -> [u8; 8] {
    let mut t = [0u8; 8];
    rand_core::Rng::fill_bytes(rng, &mut t);
    t
}

#[test]
fn delivery_by_case_d_and_ack_back() {
    let mut rng = TestRng::seeded(1);
    let mut a = node(1, vec![]);
    let mut b = node(2, vec![]);
    let secret = [9u8; 16];
    let x = bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), commit_of(&secret)], 1, 8, 2, T0);
    let id = *x.bundle_id();
    a.step(Input::Own { bundle: x, ack_secret: Some(secret) }, T0, &mut rng);
    let s = contact(&mut [&mut a, &mut b], 1, T0, &mut rng, &|_, _| Some(secret));
    assert_eq!(s.to_session, vec![(1, id)], "B's session gets the envelope");
    assert!(s.transfers.iter().any(|t| t.2 == Case::D));
    // B holds the ack; on the next contact A asks for it and purges its 7 remaining copies
    assert!(b.knows_ack(&commit_of(&secret)));
    assert!(a.holds(&id), "A kept copies − 1");
    let _ = contact(&mut [&mut a, &mut b], 2, T0 + 20_000, &mut rng, &|_, _| None);
    assert!(!a.holds(&id), "A purged by the verified ack");
    assert!(a.knows_ack(&commit_of(&secret)));
}

#[test]
fn spray_halves_copies_and_mix_delay_holds_forwarding() {
    let mut rng = TestRng::seeded(2);
    let (mut a, mut b, mut c) = (node(1, vec![]), node(2, vec![]), node(3, vec![]));
    let x = bundle([dev_tag(9, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 2, 8, 2, T0);
    let id = *x.bundle_id();
    a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    let s = contact(&mut [&mut a, &mut b], 1, T0, &mut rng, &|_, _| None);
    assert_eq!(s.transfers.iter().filter(|t| t.1 == id && t.2 == Case::R).count(), 1);
    assert_eq!(a.stores().held[&id].copies, 4);
    assert_eq!(b.stores().held[&id].copies, 4);
    // B received it at T0: not eligible to forward before T0 + 200 ms
    let s = contact(&mut [&mut b, &mut c], 2, T0 + 100, &mut rng, &|_, _| None);
    assert!(s.transfers.iter().all(|t| t.1 != id), "inside the mix delay");
    let s = contact(&mut [&mut b, &mut c], 3, T0 + 2_100, &mut rng, &|_, _| None);
    assert!(s.transfers.iter().any(|t| t.1 == id && t.2 == Case::R), "after the mix delay");
}

#[test]
fn junk_acks_are_never_stored_and_requests_are_capped() {
    let mut rng = TestRng::seeded(3);
    let mut a = node(1, vec![]);
    for i in 0..100u8 {
        let x = bundle([rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], i, 8, 2, T0);
        a.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
    }
    let before = a.stores().held.len();
    // an AckReply of random secrets matches nothing: nothing stored, nothing purged
    let mut outs = Vec::new();
    for _ in 0..50 {
        let mut s = [0u8; 16];
        rand_core::Rng::fill_bytes(&mut rng, &mut s);
        outs.extend(a.step(Input::OracleAck { ack_secret: s }, T0, &mut rng));
    }
    assert_eq!(a.acks().len(), 0);
    assert_eq!(a.stores().held.len(), before);
}

#[test]
fn eviction_never_drops_a_message_for_a_lower_symbol() {
    let mut rng = TestRng::seeded(4);
    // a relay store of 20 items
    let p = params().with_quotas(50 << 20, 20 * (480 + 64), 100 << 20, 1 << 30);
    let mut a = Router::new(p, T0);
    a.step(Input::SetSources { own: TagSource { tag_key: key(1), device_id: [1; 16] }, duties: vec![] }, T0, &mut rng);
    let mut msgs = Vec::new();
    for i in 0..200u8 {
        let b = if i % 3 == 0 {
            let m = bundle([rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], i, 8, i % 8, T0);
            msgs.push(*m.bundle_id());
            m
        } else {
            symbol(i, i % 8, T0)
        };
        a.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
        // invariant: no message bundle is missing while a symbol bundle is held
        let held = &a.stores().held;
        let symbols = held.values().filter(|h| h.bundle.kind() == BundleKind::Symbol).count();
        let lost_msgs = msgs.iter().filter(|id| !held.contains_key(*id)).count();
        assert!(symbols == 0 || lost_msgs == 0, "step {i}: {lost_msgs} message bundles lost while {symbols} symbols held");
        assert!(a.stores().within(&a.quotas()), "quota");
    }
}

/// M4 latency pass: setting the same extra tags again changes nothing on the links (it used to
/// re-send the interest filter, and each peer then offered all its case-D bundles again); a
/// changed set still sends a new interest.
#[test]
fn unchanged_extra_tags_send_nothing_and_changed_ones_send_a_new_interest() {
    let mut rng = TestRng::seeded(12);
    let mut a = node(1, vec![]);
    let extra = vec![[0x51; 8], [0x52; 8]];
    a.step(Input::SetExtraTags(extra.clone()), T0, &mut rng);
    a.step(Input::LinkUp { link: 1, frame: FrameSize::M, link_secret: [7; 32], uplink: false, metered: false }, T0, &mut rng);
    let frames = |r: &mut Router, rng: &mut TestRng, now: u64| r.step(Input::Pull { link: 1, max_frames: 100 }, now, rng).iter().filter(|o| matches!(o, Output::Frame { .. })).count();
    assert!(frames(&mut a, &mut rng, T0) > 0, "hello, offer and interest at link up");
    assert_eq!(frames(&mut a, &mut rng, T0), 0);
    a.step(Input::SetExtraTags(extra.clone()), T0 + 100, &mut rng);
    assert_eq!(frames(&mut a, &mut rng, T0 + 100), 0, "the same set again: nothing to send");
    a.step(Input::SetExtraTags(vec![[0x51; 8], [0x53; 8]]), T0 + 200, &mut rng);
    assert!(frames(&mut a, &mut rng, T0 + 200) > 0, "a changed set: a new interest");
}

#[test]
fn own_and_relay_alternate_starting_with_own() {
    let mut rng = TestRng::seeded(5);
    let (mut a, mut b) = (node(1, vec![]), node(2, vec![]));
    let mut own = Vec::new();
    for i in 0..10u8 {
        let x = bundle([rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], i, 8, 2, T0);
        own.push(*x.bundle_id());
        a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    }
    for i in 0..30u8 {
        let x = bundle([rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 100 + i, 8, 2, T0);
        a.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
    }
    let s = contact(&mut [&mut a, &mut b], 1, T0 + 5_000, &mut rng, &|_, _| None);
    let order: Vec<bool> = s.transfers.iter().filter(|t| t.0 == 0).map(|t| own.contains(&t.1)).collect();
    assert_eq!(order.len(), 40);
    assert_eq!(&order[..20], &[true, false].repeat(10)[..], "strict alternation, own first");
    assert!(order[20..].iter().all(|o| !o), "then the others alone");
}

#[test]
fn mailbox_hands_per_device_bundles_only_to_the_addressed_device() {
    let mut rng = TestRng::seeded(6);
    // owner account 5 with devices 5 and 6 (same tag_key 5); mailbox node 7 serves it
    let duty = MailboxDuty { owner: [5; 32], quota: MAILBOX_QUOTA_PER_OWNER, owner_tag_key: key(5), prev_tag_keys: vec![], mbox_key: SecretBytes::from_array([55; 32]), owner_devices: vec![[5; 16], [6; 16]], serving: true };
    let mut mbox = node(7, vec![duty]);
    let mbox_tag = tag(&SecretBytes::from_array([55; 32]), TagKind::Mailbox, T0 / 86_400_000);
    let to5 = tag(&key(5), TagKind::Device(&[5; 16]), T0 / 86_400_000);
    // under the cover for device 5's tag: a mailbox stores nothing else
    let tags = [to5, mbox_tag, rand_tag(&mut rng), rand_tag(&mut rng), commit_of(&[1; 16])];
    let payload = hp_crypto::CoverKey::device(&key(5), &[5; 16], T0 / 86_400_000).cover(&tags, &[1; 400]);
    let mut x = Bundle::new(BundleKind::Msg, BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: (T0 / 60_000) as u32 + 72 * 60, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new(payload)) }).unwrap();
    x.set_postage_nonce(postage_mint(x.bundle_id(), 4).unwrap());
    let id = *x.bundle_id();
    mbox.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
    assert!(mbox.holds(&id), "stored as mailbox duty");
    // device 6 of the same account: not handed over
    let mut d6 = Router::new(params(), T0);
    d6.step(Input::SetSources { own: TagSource { tag_key: key(5), device_id: [6; 16] }, duties: vec![] }, T0, &mut rng);
    let s = contact(&mut [&mut mbox, &mut d6], 1, T0 + 5_000, &mut rng, &|_, _| None);
    assert!(s.to_session.is_empty(), "not to another device of the owner");
    // device 5: handed over by D', and the mailbox keeps it until the ack
    let mut d5 = Router::new(params(), T0);
    d5.step(Input::SetSources { own: TagSource { tag_key: key(5), device_id: [5; 16] }, duties: vec![] }, T0, &mut rng);
    let s = contact(&mut [&mut mbox, &mut d5], 2, T0 + 10_000, &mut rng, &|_, _| Some([1; 16]));
    assert_eq!(s.to_session, vec![(1, id)]);
    assert!(s.transfers.iter().any(|t| t.2 == Case::Dp));
}

#[test]
fn interest_filter_size() {
    let mut rng = TestRng::seeded(7);
    let duties: Vec<MailboxDuty> = (0..10u8).map(|i| MailboxDuty { owner: [100 + i; 32], quota: MAILBOX_QUOTA_PER_OWNER, owner_tag_key: key(100 + i), prev_tag_keys: vec![], mbox_key: key(200 + i), owner_devices: vec![[100 + i; 16]], serving: true }).collect();
    let r = {
        let mut r = Router::new(params(), T0);
        r.step(Input::SetSources { own: TagSource { tag_key: key(1), device_id: [1; 16] }, duties }, T0, &mut rng);
        r
    };
    // own device + account tag and 10 mailbox tags, 4 epochs each: 48 tags → about 190 positions
    let n = r.interest().count();
    assert!((170..=192).contains(&n), "{n} set positions for 48 tags");
    assert_eq!(r.listen_tags().len(), 48);
}

/// Sends route messages to `r` on `link` as link-control frames.
/// Frames back and forth on an open link `l` until neither side sends; returns the transfers.
fn exchange(rs: &mut [&mut Router; 2], l: u64, now: u64, rng: &mut TestRng, secrets: &[([u8; 16], [u8; 16])]) -> Vec<(usize, [u8; 16], Case)> {
    let mut transfers = Vec::new();
    for _round in 0..200 {
        let mut any = false;
        for side in 0..2 {
            for o in rs[side].step(Input::Pull { link: l, max_frames: 1000 }, now, rng) {
                match o {
                    Output::Frame { plaintext, .. } => {
                        any = true;
                        for b in rs[1 - side].step(Input::Frame { link: l, plaintext }, now, rng) {
                            if let Output::ToSession { bundle_id, .. } = b {
                                let ack = secrets.iter().find(|(id, _)| *id == bundle_id).map(|(_, s)| *s);
                                rs[1 - side].step(Input::AckProduced { bundle_id, ack_secret: ack }, now, rng);
                            }
                        }
                    }
                    Output::Event(RouteEvent::Transfer { bundle_id, case, .. }) => transfers.push((side, bundle_id, case)),
                    _ => {}
                }
            }
        }
        if !any {
            break;
        }
    }
    transfers
}

/// M4 latency pass (stand-in 2026-12-03, provisional for orch): contact step 4, run on every new
/// interest, does not offer again what the peer's summary lists. In a first contact both sides
/// change their interest several times; each change made the other side offer every case-D
/// bundle it held again (sent-since is cleared by the summary), each one a duplicate that costs
/// the receiver a token (M2 §10.4).
#[test]
fn a_new_interest_does_not_bring_back_what_the_peers_summary_lists() {
    let mut rng = TestRng::seeded(13);
    let mut a = node(1, vec![]);
    let mut b = node(2, vec![]);
    let mut secrets = Vec::new();
    for s in 0..3u8 {
        let secret = [0x30 + s; 16];
        let x = bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), commit_of(&secret)], 40 + s, 8, 2, T0);
        secrets.push((*x.bundle_id(), secret));
        a.step(Input::Own { bundle: x, ack_secret: Some(secret) }, T0, &mut rng);
    }
    for r in [&mut a, &mut b] {
        r.step(Input::LinkUp { link: 1, frame: FrameSize::M, link_secret: [7; 32], uplink: false, metered: false }, T0, &mut rng);
    }
    let t = exchange(&mut [&mut a, &mut b], 1, T0, &mut rng, &secrets);
    let to_b = |t: &[(usize, [u8; 16], Case)]| t.iter().filter(|(side, id, case)| *side == 0 && *case == Case::D && secrets.iter().any(|(s, _)| s == id)).count();
    assert_eq!(to_b(&t), 3, "the three bundles reach B by case D");
    // A's interest changes: B answers with its summary, which lists the three
    a.step(Input::SetExtraTags(vec![[0x61; 8]]), T0 + 1_000, &mut rng);
    let _ = exchange(&mut [&mut a, &mut b], 1, T0 + 1_000, &mut rng, &secrets);
    // B's interest changes: A's contact step 4 runs again
    b.step(Input::SetExtraTags(vec![[0x62; 8]]), T0 + 2_000, &mut rng);
    let t = exchange(&mut [&mut a, &mut b], 1, T0 + 2_000, &mut rng, &secrets);
    assert_eq!(to_b(&t), 0, "nothing B's summary lists is offered again: {t:?}");
}

fn feed(r: &mut Router, link: u64, msgs: Vec<hp_wire::route::RouteMsg>, seq0: u16, now: u64, rng: &mut TestRng) {
    for (k, m) in msgs.into_iter().enumerate() {
        for p in hp_wire::route::split(&m, seq0 + k as u16, FrameSize::S.cap()).unwrap() {
            let pt = hp_wire::Frame::Control(p.encode().unwrap()).encode(FrameSize::S).unwrap();
            r.step(Input::Frame { link, plaintext: pt }, now, rng);
        }
    }
}

#[test]
fn junk_pushes_only_evict_gossip_entries() {
    use hp_wire::route::{Hello, RouteMsg};
    let mut rng = TestRng::seeded(8);
    let mut a = node(1, vec![]);
    // three real acks in the main table: own bundles acked by a verified secret
    let secrets: Vec<[u8; 16]> = (0..3u8).map(|i| [100 + i; 16]).collect();
    for (i, s) in secrets.iter().enumerate() {
        let x = bundle([rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), commit_of(s)], i as u8, 8, 2, T0);
        a.step(Input::Own { bundle: x, ack_secret: Some(*s) }, T0, &mut rng);
        a.step(Input::OracleAck { ack_secret: *s }, T0, &mut rng);
    }
    assert_eq!(a.acks().len(), 3);
    // one genuine gossip entry, then 25 000 junk secrets in pushes of 64
    a.step(Input::LinkUp { link: 9, frame: FrameSize::S, link_secret: [9; 32], uplink: false, metered: false }, T0, &mut rng);
    feed(&mut a, 9, vec![RouteMsg::Hello(Hello { period: T0 / 3_600_000, frame_m: false, uplink: false, metered: false, battery: 3, store_free_kib: 0 })], 0, T0, &mut rng);
    let genuine = [7u8; 16];
    feed(&mut a, 9, vec![RouteMsg::AckPush(vec![genuine])], 1, T0, &mut rng);
    assert!(a.knows_ack(&commit_of(&genuine)), "a pushed secret enters the gossip table");
    let mut seq = 2u16;
    let mut x = 0u64;
    for _ in 0..(25_000 / 64) {
        let push: Vec<[u8; 16]> = (0..64).map(|_| {
            x += 1;
            let mut s = [0u8; 16];
            s[..8].copy_from_slice(&x.to_be_bytes());
            s
        }).collect();
        feed(&mut a, 9, vec![RouteMsg::AckPush(push)], seq, T0 + 1_000, &mut rng);
        seq += 1;
    }
    assert_eq!(a.acks().len(), 3, "junk never touches the main table");
    assert!(secrets.iter().all(|s| a.knows_ack(&commit_of(s))));
    assert_eq!(a.gossip_len(), 20_000, "gossip table capped");
    assert!(!a.knows_ack(&commit_of(&genuine)), "the oldest gossip entry was pushed out: the worst case of E1");
    // a pushed secret that matches a held bundle purges it and goes to the main table
    let s = [55u8; 16];
    let y = bundle([rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), commit_of(&s)], 77, 8, 2, T0);
    let yid = *y.bundle_id();
    a.step(Input::OracleBundle { bundle: y }, T0, &mut rng);
    assert!(a.holds(&yid));
    feed(&mut a, 9, vec![RouteMsg::AckPush(vec![s])], seq, T0 + 2_000, &mut rng);
    assert!(!a.holds(&yid), "purged");
    assert_eq!(a.acks().len(), 4, "promoted to the main table");
}

#[test]
fn a_copy_received_by_an_online_device_is_terminal_on_radio() {
    let mut rng = TestRng::seeded(9);
    let (mut a, mut b, mut c) = (node(1, vec![]), node(2, vec![]), node(3, vec![]));
    let x = bundle([dev_tag(9, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 3, 8, 2, T0);
    let id = *x.bundle_id();
    a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    // B is online: its link-up announces uplink, so A's G (or R) hands it a copy
    for (r, up) in [(&mut a, false), (&mut b, true)] {
        r.step(Input::LinkUp { link: 1, frame: FrameSize::S, link_secret: [7; 32], uplink: up, metered: false }, T0, &mut rng);
    }
    for _ in 0..50 {
        let mut any = false;
        for side in 0..2 {
            let (x, y) = if side == 0 { (&mut a, &mut b) } else { (&mut b, &mut a) };
            for o in x.step(Input::Pull { link: 1, max_frames: 100 }, T0, &mut rng) {
                if let Output::Frame { plaintext, .. } = o {
                    any = true;
                    y.step(Input::Frame { link: 1, plaintext }, T0, &mut rng);
                }
            }
        }
        if !any {
            break;
        }
    }
    assert!(b.holds(&id), "the online neighbour got a copy");
    // B (online) meets C later: the copy never leaves B by radio (no spray, focus, L or G)
    for (r, up) in [(&mut b, true), (&mut c, false)] {
        r.step(Input::LinkDown { link: 1 }, T0 + 5_000, &mut rng);
        r.step(Input::LinkUp { link: 2, frame: FrameSize::S, link_secret: [8; 32], uplink: up, metered: false }, T0 + 5_000, &mut rng);
    }
    let mut moved = false;
    for _ in 0..50 {
        let mut any = false;
        for side in 0..2 {
            let (x, y) = if side == 0 { (&mut b, &mut c) } else { (&mut c, &mut b) };
            for o in x.step(Input::Pull { link: 2, max_frames: 100 }, T0 + 5_000, &mut rng) {
                match o {
                    Output::Frame { plaintext, .. } => {
                        any = true;
                        y.step(Input::Frame { link: 2, plaintext }, T0 + 5_000, &mut rng);
                    }
                    Output::Event(RouteEvent::Transfer { bundle_id, .. }) if bundle_id == id && side == 0 => moved = true,
                    _ => {}
                }
            }
        }
        if !any {
            break;
        }
    }
    assert!(!moved, "a via-gateway copy is terminal on radio");
}

/// M4 §7.1: a receiver out of tokens names the refused bundles (`Refused`), and the sender
/// re-offers exactly those as tokens return, well before the 30 s re-evaluation would.
/// Returns how many of 100 bundles reached B within 25 s.
fn refusal_run(signal: bool) -> usize {
    let mut rng = TestRng::seeded(7);
    // pulls not limited (M5a), so that B refuses: its bucket and A's estimate can still differ
    let p = || RouteParams::production().with_min_postage(4, 4).with_refusal_signal(signal).with_pull_paced(false);
    let mut a = Router::new(p(), T0);
    let mut b = Router::new(p(), T0);
    a.step(Input::SetSources { own: TagSource { tag_key: key(1), device_id: [1; 16] }, duties: vec![] }, T0, &mut rng);
    b.step(Input::SetSources { own: TagSource { tag_key: key(2), device_id: [2; 16] }, duties: vec![] }, T0, &mut rng);
    for i in 0..100u8 {
        let x = bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], i, 8, 2, T0);
        a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    }
    let l = 1;
    for r in [&mut a, &mut b] {
        r.step(Input::LinkUp { link: l, frame: FrameSize::S, link_secret: [7; 32], uplink: false, metered: false }, T0, &mut rng);
    }
    let mut delivered = std::collections::BTreeSet::new();
    // 25 s in 250 ms steps; both sides tick and exchange whatever they have
    let mut now = T0;
    while now <= T0 + 25_000 {
        for r in [&mut a, &mut b] {
            r.step(Input::Tick, now, &mut rng);
        }
        for _round in 0..20 {
            let mut any = false;
            for side in 0..2 {
                let (src, dst) = if side == 0 { (&mut a, &mut b) } else { (&mut b, &mut a) };
                for o in src.step(Input::Pull { link: l, max_frames: 1000 }, now, &mut rng) {
                    if let Output::Frame { plaintext, .. } = o {
                        any = true;
                        for back in dst.step(Input::Frame { link: l, plaintext }, now, &mut rng) {
                            if let Output::ToSession { bundle_id, .. } = back {
                                delivered.insert(bundle_id);
                                dst.step(Input::DecryptFailed { bundle_id }, now, &mut rng);
                            }
                        }
                    }
                }
            }
            if !any {
                break;
            }
        }
        now += 250;
    }
    delivered.len()
}

#[test]
fn refused_bundles_are_named_and_re_offered() {
    let with = refusal_run(true);
    let without = refusal_run(false);
    eprintln!("delivered within 25 s: with the refusal signal {with}/100, without {without}/100");
    assert_eq!(with, 100, "every refused bundle is re-offered once tokens return");
    assert!(without < 100, "without the signal the refused ones wait for the re-evaluation");
}

/// M4 §7.2 ("sendable but not queued"): a relay that held a foreign bundle while paused plans
/// a contact with nothing to send; when it resumes, the bundle must go out at once, not at the
/// next re-evaluation (30 s).
#[test]
fn a_relay_resuming_from_paused_sends_what_became_sendable() {
    let mut rng = TestRng::seeded(9);
    let mut a = node(1, vec![]);
    let mut b = node(2, vec![]);
    let mut c = node(3, vec![]);
    // B (full) receives A's bundle for C on link 1
    let x = bundle([dev_tag(3, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 1, 8, 2, T0);
    let id = *x.bundle_id();
    a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    let _ = contact(&mut [&mut a, &mut b], 1, T0, &mut rng, &|_, _| None);
    assert!(b.holds(&id), "B carries A's bundle");
    // B pauses; C connects (link 2): the plan has nothing B may send
    b.step(Input::SetContribution(hp_route::Contribution::Paused), T0 + 5_000, &mut rng);
    let now = T0 + 10_000;
    for r in [&mut b, &mut c] {
        r.step(Input::LinkUp { link: 2, frame: FrameSize::S, link_secret: [8; 32], uplink: false, metered: false }, now, &mut rng);
    }
    let mut delivered = false;
    let exchange = |b: &mut Router, c: &mut Router, now: u64, delivered: &mut bool, rng: &mut TestRng| {
        for _ in 0..20 {
            let mut any = false;
            for side in 0..2 {
                let (src, dst) = if side == 0 { (&mut *b, &mut *c) } else { (&mut *c, &mut *b) };
                for o in src.step(Input::Pull { link: 2, max_frames: 1000 }, now, rng) {
                    if let Output::Frame { plaintext, .. } = o {
                        any = true;
                        for back in dst.step(Input::Frame { link: 2, plaintext }, now, rng) {
                            if let Output::ToSession { bundle_id, .. } = back {
                                *delivered |= bundle_id == id;
                            }
                        }
                    }
                }
            }
            if !any {
                break;
            }
        }
    };
    exchange(&mut b, &mut c, now, &mut delivered, &mut rng);
    assert!(!delivered, "nothing carried while paused");
    // B resumes 2 s later, well before its 30 s re-evaluation
    let now = now + 2_000;
    b.step(Input::SetContribution(hp_route::Contribution::Full), now, &mut rng);
    for t in [now, now + 500, now + 1_000, now + 3_000] {
        b.step(Input::Tick, t, &mut rng);
        c.step(Input::Tick, t, &mut rng);
        exchange(&mut b, &mut c, t, &mut delivered, &mut rng);
    }
    assert!(delivered, "the bundle went out within 3 s of resuming");
}

/// Spray from A to a paused B over a standing link: the number of R transfers of the bundle,
/// and A's copies after the first contact and after B's next summary (30 s).
fn paused_peer_run(announce: bool) -> (u32, u8, u32, u8) {
    let mut rng = TestRng::seeded(10);
    let mk = |i: u8, rng: &mut TestRng| {
        let mut r = Router::new(params().with_announce_full(announce), T0);
        r.step(Input::SetSources { own: TagSource { tag_key: key(i), device_id: [i; 16] }, duties: vec![] }, T0, rng);
        r
    };
    let mut a = mk(1, &mut rng);
    let mut b = mk(2, &mut rng);
    b.step(Input::SetContribution(hp_route::Contribution::Paused), T0, &mut rng);
    let x = bundle([dev_tag(9, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 2, 8, 2, T0);
    let id = *x.bundle_id();
    a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    for r in [&mut a, &mut b] {
        r.step(Input::LinkUp { link: 1, frame: FrameSize::S, link_secret: [8; 32], uplink: false, metered: false }, T0, &mut rng);
    }
    let mut sprayed = 0;
    let run = |a: &mut Router, b: &mut Router, now: u64, rng: &mut TestRng, sprayed: &mut u32| {
        a.step(Input::Tick, now, rng);
        b.step(Input::Tick, now, rng);
        for _ in 0..20 {
            let mut any = false;
            for side in 0..2 {
                let (src, dst) = if side == 0 { (&mut *a, &mut *b) } else { (&mut *b, &mut *a) };
                for o in src.step(Input::Pull { link: 1, max_frames: 1000 }, now, rng) {
                    match o {
                        Output::Frame { plaintext, .. } => {
                            any = true;
                            dst.step(Input::Frame { link: 1, plaintext }, now, rng);
                        }
                        Output::Event(RouteEvent::Transfer { bundle_id, case: Case::R, .. }) if bundle_id == id => *sprayed += 1,
                        _ => {}
                    }
                }
            }
            if !any {
                break;
            }
        }
    };
    run(&mut a, &mut b, T0, &mut rng, &mut sprayed);
    assert!(!b.holds(&id), "paused B holds no foreign bundle");
    let (s1, c1) = (sprayed, a.stores().held[&id].copies);
    // the link stays up; B's re-evaluation summary (30 s) does not list the bundle
    for t in [T0 + 10_000, T0 + 20_000, T0 + 31_000] {
        run(&mut a, &mut b, t, &mut rng, &mut sprayed);
    }
    assert!(!b.holds(&id));
    (s1, c1, sprayed, a.stores().held[&id].copies)
}

/// M4 deferred delete (C2), without the announcement: copies handed to a paused peer, which
/// refuses foreign bundles, come back when its next summary does not list them. R: A gives 4 of
/// 8; B's summary does not list it, the 4 come back (8) and the re-decision sprays again (4).
/// Without deferred delete A is left with 2.
#[test]
fn copies_refused_by_a_paused_peer_come_back_at_its_next_summary() {
    assert_eq!(paused_peer_run(false), (1, 4, 2, 4));
}

/// M4 (C2): a paused peer announces no free store, so nothing foreign is offered to it.
#[test]
fn a_paused_peer_is_offered_nothing_foreign() {
    assert_eq!(paused_peer_run(true), (0, 8, 0, 8));
}

/// (d') for case D (spec §15.15): a foreign bundle that reached the anchor after its client's
/// summary is offered to the client even though that summary lists it (here truly: the client
/// has it from the sender too; a Bloom false positive looks the same). By the old bound it waited
/// for the next re-evaluation, as it arrived within the mix delay after the summary.
#[test]
fn a_bundle_that_arrived_after_the_peers_summary_is_offered_despite_a_summary_hit() {
    let mut rng = TestRng::seeded(46);
    let (mut a, mut r, mut b) = (node(1, vec![]), node(2, vec![]), node(3, vec![]));
    let t1 = dev_tag(1, T0);
    r.step(Input::SetServedTags(served(&[t1])), T0, &mut rng);
    let x = bundle([t1, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 46, 8, 2, T0);
    let id = *x.bundle_id();
    b.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    // A has it from B (still with its session, so its summary lists it)
    let got = swap_frames(&mut [&mut b, &mut a], 2, T0, &mut rng, true);
    assert_eq!(sessions_of(&got, 1), vec![id]);
    // A's summary reaches the anchor
    let _ = swap_frames(&mut [&mut r, &mut a], 1, T0 + 1_000, &mut rng, true);
    // then the anchor gets it from B, 1 ms after that summary
    let _ = swap_frames(&mut [&mut b, &mut r], 3, T0 + 1_001, &mut rng, true);
    assert!(r.holds(&id));
    // once its mix delay is over, it goes to A by case D at once
    r.step(Input::Tick, T0 + 3_100, &mut rng);
    let got = swap_frames(&mut [&mut r, &mut a], 1, T0 + 3_100, &mut rng, false);
    assert!(transfers_of(&got, &id).iter().any(|t| t.0 == 0 && t.1 == Case::D && t.2 == 1), "offered to A: {:?}", transfers_of(&got, &id));
}

/// (d') for case D (spec §15.15): the client's summary reaches the anchor while the bundle is still
/// in its mix delay there. The anchor could not have sent it before that summary, so a hit (true
/// here, a Bloom false positive in the case found) does not hold it back. By the arrival time it
/// would have, and by the old bound too.
#[test]
fn a_bundle_still_in_its_mix_delay_when_the_peers_summary_arrives_is_offered_despite_a_summary_hit() {
    let mut rng = TestRng::seeded(48);
    let (mut a, mut r, mut b) = (node(1, vec![]), node(2, vec![]), node(3, vec![]));
    let t1 = dev_tag(1, T0);
    r.step(Input::SetServedTags(served(&[t1])), T0, &mut rng);
    let x = bundle([t1, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 48, 8, 2, T0);
    let id = *x.bundle_id();
    b.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    // A has it from B (still with its session, so its summary lists it)
    let got = swap_frames(&mut [&mut b, &mut a], 2, T0, &mut rng, true);
    assert_eq!(sessions_of(&got, 1), vec![id]);
    // the anchor gets it from B, and A's summary reaches the anchor 1 ms later, in its mix delay
    let _ = swap_frames(&mut [&mut b, &mut r], 3, T0 + 1_000, &mut rng, true);
    assert!(r.holds(&id));
    let _ = swap_frames(&mut [&mut r, &mut a], 1, T0 + 1_001, &mut rng, true);
    // once its mix delay is over, it goes to A by case D at once
    r.step(Input::Tick, T0 + 3_100, &mut rng);
    let got = swap_frames(&mut [&mut r, &mut a], 1, T0 + 3_100, &mut rng, false);
    assert!(transfers_of(&got, &id).iter().any(|t| t.0 == 0 && t.1 == Case::D && t.2 == 1), "offered to A: {:?}", transfers_of(&got, &id));
}

/// M4 §15.21: an anchor's hold that it has not yet sent on its client's link is not held back by
/// the client's summary. The hit is a real Bloom false positive: the bundle is picked so that A's
/// summary of the seven bundles waiting in its session seems to list it. The link's salt is fixed,
/// so before this rule such a hold could wait as long as the link lasted (seen as 30 s and longer
/// stalls of first contact through an anchor).
#[test]
fn an_anchors_hold_is_not_held_back_by_a_summary_false_positive_before_it_was_sent() {
    let mut rng = TestRng::seeded(47);
    let (mut a, mut r, mut b, mut c) = (node(1, vec![]), node(2, vec![]), node(3, vec![]), node(4, vec![]));
    let t1 = dev_tag(1, T0);
    r.step(Input::SetServedTags(served(&[t1])), T0, &mut rng);
    let for_a = |seed: u8, rng: &mut TestRng| bundle([t1, rand_tag(rng), rand_tag(rng), rand_tag(rng), rand_tag(rng)], seed, 8, 2, T0);
    // C hands A seven bundles; A's session does not answer them, so A's summaries list them
    let ys: Vec<Bundle> = (60..67).map(|s| for_a(s, &mut rng)).collect();
    let mut ids: Vec<[u8; 16]> = ys.iter().map(|y| *y.bundle_id()).collect();
    for y in ys {
        c.step(Input::Own { bundle: y, ack_secret: None }, T0, &mut rng);
    }
    let got = swap_frames(&mut [&mut c, &mut a], 4, T0, &mut rng, true);
    assert_eq!(sessions_of(&got, 1).len(), 7);
    let z = for_a(70, &mut rng);
    // X: in the filter of those seven (link 1's salt), and not in the filter of the eight
    let salt = link_salt(&[7; 32]);
    let s7 = bloom_build(&salt, ids.iter().map(|i| &i[..]));
    ids.push(*z.bundle_id());
    let s8 = bloom_build(&salt, ids.iter().map(|i| &i[..]));
    let x = (0..20_000)
        .map(|_| for_a(47, &mut rng))
        .find(|x| bloom_test(&salt, &s7, &x.bundle_id()[..]) && !bloom_test(&salt, &s8, &x.bundle_id()[..]))
        .expect("a false positive of the seven-item filter");
    let id = *x.bundle_id();
    b.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    // the anchor links with A, then gets X from B, and its interest changes before X's mix delay ends
    let _ = swap_frames(&mut [&mut r, &mut a], 1, T0 + 1_000, &mut rng, true);
    let _ = swap_frames(&mut [&mut b, &mut r], 3, T0 + 1_000, &mut rng, true);
    assert!(r.holds(&id));
    r.step(Input::SetServedTags(served(&[t1, dev_tag(9, T0)])), T0 + 1_001, &mut rng);
    // A answers the new interest with a summary (of the seven), after X's mix delay ended
    let _ = swap_frames(&mut [&mut r, &mut a], 1, T0 + 3_050, &mut rng, false);
    r.step(Input::Tick, T0 + 3_100, &mut rng);
    let got = swap_frames(&mut [&mut r, &mut a], 1, T0 + 3_100, &mut rng, false);
    // M4 §15.21: the anchor has never sent X on this link, so the summary's false positive does
    // not hold it back (before, it waited for a summary that happened not to list it; with the
    // link's fixed salt that could be never)
    assert!(transfers_of(&got, &id).iter().any(|t| t.0 == 0 && t.1 == Case::D), "sent despite the false positive: {:?}", transfers_of(&got, &id));
    let _ = (z, &mut c, &mut b);
}

/// M4 §6.1: an anchor R serves its client C's device tag. A sender A hands a bundle for C to R
/// by case D (R's interest holds the served tag); R holds it for C (not delivered to R's own
/// session) and hands it to C by case D, where it reaches C's session.
#[test]
fn an_anchor_holds_bundles_for_its_clients_tags_and_delivers_them() {
    let mut rng = TestRng::seeded(21);
    let mut a = node(1, vec![]);
    let mut r = node(2, vec![]);
    let mut c = node(3, vec![]);
    let t3 = dev_tag(3, T0);
    r.step(Input::SetServedTags(served(&[t3])), T0, &mut rng);
    let x = bundle([t3, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 5, 8, 2, T0);
    let id = *x.bundle_id();
    a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    let s1 = contact(&mut [&mut a, &mut r], 1, T0, &mut rng, &|_, _| None);
    assert!(s1.transfers.iter().any(|t| t.0 == 0 && t.1 == id && t.2 == Case::D), "A hands it to the anchor by case D: {:?}", s1.transfers);
    assert!(s1.to_session.is_empty(), "the anchor does not take it for itself");
    assert!(r.holds(&id), "the anchor holds it");
    let s2 = contact(&mut [&mut r, &mut c], 2, T0 + 5_000, &mut rng, &|_, _| None);
    assert!(s2.transfers.iter().any(|t| t.0 == 0 && t.1 == id && t.2 == Case::D), "the anchor hands it to C by case D");
    assert!(s2.to_session.iter().any(|t| t.0 == 1 && t.1 == id), "C's session receives it");
}

#[test]
fn a_revoked_invite_tag_purges_the_requests_held_for_it() {
    let mut rng = TestRng::seeded(22);
    let mut a = node(1, vec![]);
    let mut r = node(2, vec![]);
    let t = dev_tag(3, T0);
    r.step(Input::SetServedTags(served(&[t])), T0, &mut rng);
    let x = bundle([t, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 5, 8, 2, T0);
    let id = *x.bundle_id();
    a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    contact(&mut [&mut a, &mut r], 1, T0, &mut rng, &|_, _| None);
    assert!(r.holds(&id), "the anchor holds it");
    let out = r.step(Input::DropTags(vec![t]), T0 + 1_000, &mut rng);
    assert!(!r.holds(&id), "purged at the anchor");
    assert!(out.iter().any(|o| matches!(o, Output::Event(RouteEvent::Purged { bundle_id }) if *bundle_id == id)));
    a.step(Input::DropTags(vec![t]), T0 + 1_000, &mut rng);
    assert!(a.holds(&id), "an own bundle is kept");
}

#[test]
fn an_anchor_keeps_each_reserved_invite_tag_within_its_quota_by_postage_then_age() {
    // M4 §6.3, N7: room for 5 requests' bundles on the reserved tag; 12 arrive
    let item = hp_wire::consts::BUNDLE_LEN as u64 + hp_wire::consts::STORE_ITEM_OVERHEAD;
    let mut rng = TestRng::seeded(31);
    let mut r = Router::new(params().with_invite_tag_quota(5 * item), T0);
    r.step(Input::SetSources { own: TagSource { tag_key: key(2), device_id: [2; 16] }, duties: vec![] }, T0, &mut rng);
    let t = rand_tag(&mut rng);
    let u = rand_tag(&mut rng);
    r.step(Input::SetServedTags(served(&[t, u])), T0, &mut rng);
    r.step(Input::SetReservedTags(vec![t]), T0, &mut rng);
    // (postage bits, arrival) of each bundle on t; some carry much more postage than others
    let mut keys = Vec::new();
    let mut refused = 0;
    let mut evicted = 0;
    for i in 0..12u8 {
        let mut b = bundle([t, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 40 + i, 8, 2, T0);
        let bits = if i % 4 == 1 { 9 } else { 4 };
        b.set_postage_nonce(postage_mint(b.bundle_id(), bits).unwrap());
        let pb = hp_crypto::postage_bits(b.bundle_id(), b.postage_nonce());
        keys.push((pb, i, *b.bundle_id()));
        let out = r.step(Input::OracleBundle { bundle: b }, T0 + u64::from(i) * 1_000, &mut rng);
        refused += out.iter().filter(|o| matches!(o, Output::Event(RouteEvent::Refused { reason: "invite tag quota", .. }))).count();
        evicted += out.iter().filter(|o| matches!(o, Output::Event(RouteEvent::Evicted { .. }))).count();
    }
    // a streaming top 5 by (postage bits, arrival) is the top 5 of all twelve
    keys.sort();
    let kept: Vec<[u8; 16]> = keys.iter().rev().take(5).map(|k| k.2).collect();
    let gone: Vec<[u8; 16]> = keys.iter().rev().skip(5).map(|k| k.2).collect();
    for id in &kept {
        assert!(r.holds(id), "a top-5 bundle is held: {keys:?}");
    }
    for id in &gone {
        assert!(!r.holds(id), "a lower bundle is not held: {keys:?}");
    }
    assert_eq!(r.stores().reserved_bytes_on_tag(&t), 5 * item);
    assert_eq!(refused + evicted, 7, "each of the 7 extra bundles was either refused or displaced one");
    // a served tag without a reserved hold is not limited by the invite quota, but by the
    // client's (M4 §6.1)
    for i in 0..8u8 {
        let b = bundle([u, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 80 + i, 8, 2, T0);
        r.step(Input::OracleBundle { bundle: b }, T0 + 20_000, &mut rng);
    }
    assert_eq!(r.stores().reserved_bytes_on_tag(&u), 0);
    assert_eq!(r.stores().anchor_bytes(1), 8 * item);
}

// ------------------------------------------------------------------------------------------------
// M4 §6.1, §6.3 (orch's review of 2026-12-08, finding 3): an anchor's holds for its clients, apart
// from the relay store, within `ANCHOR_HOLD_QUOTA` per client and `INVITE_TAG_QUOTA` per reserved
// tag, forwarded by case D only.

/// A bundle on `t` from the internet (no link, so no token bucket); returns its id.
fn arrive(r: &mut Router, t: [u8; 8], seed: u8, at: u64, rng: &mut TestRng) -> [u8; 16] {
    let b = bundle([t, rand_tag(rng), rand_tag(rng), rand_tag(rng), rand_tag(rng)], seed, 8, 2, T0);
    let id = *b.bundle_id();
    r.step(Input::OracleBundle { bundle: b }, at, rng);
    id
}

/// As `swap_frames`, with each session answering what it is handed (consumed, no ack: as request
/// fragments are), so that its summaries list it.
fn swap_answering(rs: &mut [&mut Router; 2], l: u64, now: u64, rng: &mut TestRng, up: bool) -> Vec<(usize, Output)> {
    let got = swap_frames(rs, l, now, rng, up);
    for (w, o) in &got {
        if let Output::ToSession { bundle_id, .. } = o {
            rs[*w].step(Input::AckProduced { bundle_id: *bundle_id, ack_secret: None }, now, rng);
        }
    }
    got
}

/// An anchor's holds survive a flood that overflows its relay store, each client's are kept
/// within its own quota (lowest first, by the relay store's key) whatever another client's do,
/// a carrier that takes relay copies gets none of them, and the client gets them by case D.
#[test]
fn an_anchors_holds_are_apart_from_the_relay_store_and_go_by_case_d_only() {
    let mut rng = TestRng::seeded(50);
    // the relay store has room for 10 bundles; each client's holds for 6
    let mut r = Router::new(params().with_quotas(1 << 20, 10 * ITEM_SIZE, 1 << 20, 1 << 20).with_anchor_hold_quota(6 * ITEM_SIZE), T0);
    r.step(Input::SetSources { own: TagSource { tag_key: key(2), device_id: [2; 16] }, duties: vec![] }, T0, &mut rng);
    let (c3, c4) = (dev_tag(3, T0), dev_tag(4, T0));
    r.step(Input::SetServedTags(vec![Served { tag: c3, client: 3 }, Served { tag: c4, client: 4 }]), T0, &mut rng);
    let for4: Vec<[u8; 16]> = (0..4).map(|i| arrive(&mut r, c4, 100 + i, T0, &mut rng)).collect();
    // client 3's 6 highest by (postage bits, arrival) are kept
    let mut keys: Vec<(u32, usize, [u8; 16])> = Vec::new();
    for i in 0..9u8 {
        let b = bundle([c3, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 110 + i, 8, 2, T0);
        keys.push((hp_crypto::postage_bits(b.bundle_id(), b.postage_nonce()), usize::from(i), *b.bundle_id()));
        r.step(Input::OracleBundle { bundle: b }, T0, &mut rng);
    }
    keys.sort();
    let kept3: Vec<[u8; 16]> = keys.iter().rev().take(6).map(|k| k.2).collect();
    assert!(kept3.iter().all(|id| r.holds(id)) && keys.iter().take(3).all(|k| !r.holds(&k.2)), "client 3 within its quota: {keys:?}");
    assert!(for4.iter().all(|id| r.holds(id)), "client 4's holds are its own");
    assert_eq!((r.stores().anchor_bytes(3), r.stores().anchor_bytes(4), r.stores().used_relay), (6 * ITEM_SIZE, 4 * ITEM_SIZE, 0));
    // a flood of foreign bundles fills the relay store and evicts none of the holds
    for i in 0..30u8 {
        let t = rand_tag(&mut rng);
        arrive(&mut r, t, 150 + i, T0, &mut rng);
    }
    assert_eq!(r.stores().used_relay, 10 * ITEM_SIZE);
    assert!(kept3.iter().chain(for4.iter()).all(|id| r.holds(id)), "the relay store's pressure evicts no hold");
    assert!(r.stores().within(&r.quotas()));
    // a carrier gets relay copies (case R: they have 8 copies) and no hold
    let mut p = node(5, vec![]);
    let s = contact(&mut [&mut r, &mut p], 1, T0 + 5_000, &mut rng, &|_, _| None);
    assert!(s.transfers.iter().any(|t| t.0 == 0 && t.2 == Case::R), "relay copies are carried: {:?}", s.transfers);
    assert!(!s.transfers.iter().any(|t| t.0 == 0 && (kept3.contains(&t.1) || for4.contains(&t.1))), "no hold is: {:?}", s.transfers);
    // client 3 gets its own by case D, and nothing of client 4's
    let mut c = node(3, vec![]);
    let s = contact(&mut [&mut r, &mut c], 2, T0 + 6_000, &mut rng, &|_, _| None);
    for id in &kept3 {
        assert!(s.transfers.iter().any(|t| t.0 == 0 && t.1 == *id && t.2 == Case::D), "to client 3 by D");
        assert!(s.to_session.iter().any(|t| t.0 == 1 && t.1 == *id), "client 3's session has it");
    }
    assert!(!s.transfers.iter().any(|t| t.0 == 0 && for4.contains(&t.1)));
}

/// Held bundles follow the served and reserved tags: a relay copy on a tag that becomes served
/// moves into the client's holds, onto the tag's own quota when the tag is reserved, back when it
/// is not, and into the relay store when the tag is no longer served. A move is not rewritten to
/// the persisted relay store (it is persisted as a relay copy, and restored as one until the
/// tags are served again).
#[test]
fn held_bundles_move_with_the_served_and_reserved_tags() {
    let mut rng = TestRng::seeded(51);
    let mut r = node(2, vec![]);
    let t = rand_tag(&mut rng);
    let id = arrive(&mut r, t, 9, T0, &mut rng);
    assert_eq!(r.persist_changes().len(), 1, "persisted once");
    let at = |r: &Router| (r.stores().used_relay, r.stores().anchor_bytes(1), r.stores().reserved_bytes_on_tag(&t));
    assert_eq!(at(&r), (ITEM_SIZE, 0, 0));
    r.step(Input::SetServedTags(served(&[t])), T0 + 1, &mut rng);
    assert_eq!(at(&r), (0, ITEM_SIZE, 0), "into the client's holds");
    r.step(Input::SetReservedTags(vec![t]), T0 + 2, &mut rng);
    assert_eq!(at(&r), (0, 0, ITEM_SIZE), "onto the reserved tag's quota");
    r.step(Input::SetReservedTags(vec![]), T0 + 3, &mut rng);
    assert_eq!(at(&r), (0, ITEM_SIZE, 0), "back to the client's holds");
    r.step(Input::SetServedTags(vec![]), T0 + 4, &mut rng);
    assert_eq!(at(&r), (ITEM_SIZE, 0, 0), "a relay copy again");
    assert!(r.holds(&id));
    assert!(r.persist_changes().is_empty(), "no move was written again");
}

/// Acceptance 5 (M4 §9 item 5; HLD §16), the anchor's part, with the real quotas: 10 000 junk
/// requests of 13 bundles each (a request's fragments) reach an offline inviter's anchor on the
/// inviter's reserved invite tag, from the internet. The tag holds at most `INVITE_TAG_QUOTA`; the
/// inviter's 100 held ordinary messages are all kept (a separate quota) and nothing enters the
/// relay store. When the inviter returns, everything held reaches it by case D, at the pace of its
/// token bucket, once. The holds stay until they expire (M5a: a tag can have several clients), but what
/// the inviter has had makes room first: a requester's re-send that comes while the inviter is online
/// is held whole and handed over at once.
#[test]
fn ten_thousand_junk_requests_leave_an_offline_inviters_held_messages_alone() {
    const REQUESTS: usize = 10_000;
    const FRAGMENTS: usize = 13;
    let mut rng = TestRng::seeded(52);
    let mut r = node(2, vec![]);
    let mut c = node(3, vec![]);
    let (dev, inv) = (dev_tag(3, T0), rand_tag(&mut rng));
    c.step(Input::SetExtraTags(vec![inv]), T0, &mut rng);
    r.step(Input::SetServedTags(vec![Served { tag: dev, client: 3 }, Served { tag: inv, client: 3 }]), T0, &mut rng);
    r.step(Input::SetReservedTags(vec![inv]), T0, &mut rng);
    // the inviter's contacts' messages, held for it while it is offline; then the flood
    let msgs: Vec<[u8; 16]> = (0..100u8).map(|i| arrive(&mut r, dev, i, T0 + 1, &mut rng)).collect();
    // the junk claims the highest priority (0; the messages have 2)
    for k in 0..REQUESTS * FRAGMENTS {
        let b = bundle([inv, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], (k % 251) as u8, 8, 0, T0);
        r.step(Input::OracleBundle { bundle: b }, T0 + 2 + (k / 1_000) as u64, &mut rng);
    }
    let fit = hp_wire::consts::INVITE_TAG_QUOTA / ITEM_SIZE;
    assert_eq!(r.stores().reserved_bytes_on_tag(&inv), fit * ITEM_SIZE, "the invite tag holds its quota");
    assert!(msgs.iter().all(|id| r.holds(id)), "every held message is kept");
    assert_eq!((r.stores().anchor_bytes(3), r.stores().used_relay), (100 * ITEM_SIZE, 0), "nothing in the relay store");
    assert!(r.stores().within(&r.quotas()));
    // the inviter returns: all of it by case D, 64 at once, then 2 a second (its token bucket, S
    // frames; the anchor sends no faster)
    let back = T0 + 600_000;
    let mut to_c: std::collections::BTreeSet<[u8; 16]> = Default::default();
    let mut refused = 0;
    let mut secs = 0;
    // seconds until every held message was delivered
    let mut msgs_by = 0;
    for k in 0..400u64 {
        let now = back + k * 1_000;
        r.step(Input::Tick, now, &mut rng);
        c.step(Input::Tick, now, &mut rng);
        let got = swap_answering(&mut [&mut r, &mut c], 1, now, &mut rng, k == 0);
        to_c.extend(sessions_of(&got, 1));
        if msgs_by == 0 && msgs.iter().all(|id| to_c.contains(id)) {
            msgs_by = k + 1;
        }
        refused += got.iter().filter(|(w, o)| *w == 1 && matches!(o, Output::Event(RouteEvent::Refused { reason: "token bucket", .. }))).count();
        // delivered, and the inviter's summaries have said so
        if to_c.len() as u64 == 100 + fit && r.stores().held.values().all(|h| !h.had.is_empty()) {
            secs = k;
            break;
        }
    }
    assert!(msgs.iter().all(|id| to_c.contains(id)), "every held message reached the inviter");
    assert_eq!(to_c.len() as u64, 100 + fit, "and every held request bundle");
    assert!(secs > 0, "the anchor knows from the inviter's summaries that it has them");
    assert_eq!(r.stores().held.len() as u64, 100 + fit, "all of them stay, within the quotas");
    assert_eq!(refused, 0, "the inviter's bucket refused none of them");
    // the 100 messages first: 64 at once, the other 36 at 2 a second
    assert!(msgs_by <= 20, "the held messages went before the held requests: all within {msgs_by} s");
    eprintln!("held: {} bundles; messages delivered within {msgs_by} s; all confirmed after {secs} s", 100 + fit);
    // a requester's re-send while the inviter is online: held whole, and handed over at the pace
    // of the inviter's bucket (13 bundles: within 9 s, after the mix delay)
    let now = back + (secs + 1) * 1_000;
    let req: Vec<[u8; 16]> = (0..FRAGMENTS as u8).map(|i| arrive(&mut r, inv, 200 + i, now, &mut rng)).collect();
    assert!(req.iter().all(|id| r.holds(id)), "held whole");
    let mut got = Vec::new();
    for k in 0..10u64 {
        let t = now + 2_100 + k * 1_000;
        r.step(Input::Tick, t, &mut rng);
        got.extend(swap_answering(&mut [&mut r, &mut c], 1, t, &mut rng, false));
    }
    let sent = got.iter().filter(|(w, o)| *w == 0 && matches!(o, Output::Event(RouteEvent::Transfer { .. }))).count();
    assert_eq!(sent, FRAGMENTS, "nothing goes twice");
    assert_eq!(r.stores().reserved_bytes_on_tag(&inv), fit * ITEM_SIZE);
    assert!(msgs.iter().all(|id| r.holds(id)));
    let to_c = sessions_of(&got, 1);
    assert!(req.iter().all(|id| to_c.contains(id)), "the re-sent request reached the inviter: {} of {FRAGMENTS}", req.iter().filter(|id| to_c.contains(id)).count());
    assert!(!got.iter().any(|(w, o)| *w == 1 && matches!(o, Output::Event(RouteEvent::Refused { reason: "token bucket", .. }))), "and refused none of it");
}

#[test]
fn private_tags_are_shown_only_on_their_links() {
    let mut rng = TestRng::seeded(23);
    let mut a = node(1, vec![]);
    let mut b = node(2, vec![]);
    let mut c = node(3, vec![]);
    let t = rand_tag(&mut rng);
    // R (b) is A's anchor: link 1 in the first contact; C is a stranger
    b.step(Input::SetExtraTags(vec![t]), T0, &mut rng);
    b.step(Input::SetPrivateTags { tags: vec![t], links: vec![1] }, T0, &mut rng);
    let x = bundle([t, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 5, 8, 2, T0);
    let id = *x.bundle_id();
    c.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    let s = contact(&mut [&mut c, &mut b], 2, T0, &mut rng, &|_, _| None);
    assert!(!s.transfers.iter().any(|tr| tr.1 == id && tr.2 == Case::D), "a stranger's link does not see the private tag: {:?}", s.transfers);
    let y = bundle([t, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 5, 8, 2, T0);
    let id2 = *y.bundle_id();
    a.step(Input::Own { bundle: y, ack_secret: None }, T0, &mut rng);
    let s = contact(&mut [&mut a, &mut b], 1, T0 + 1_000, &mut rng, &|_, _| None);
    assert!(s.transfers.iter().any(|tr| tr.1 == id2 && tr.2 == Case::D), "its own link does: {:?}", s.transfers);
}

#[test]
fn a_held_bundle_goes_to_the_session_when_its_tag_becomes_this_devices() {
    let mut rng = TestRng::seeded(31);
    let mut b = node(2, vec![]);
    let t = rand_tag(&mut rng);
    let id = arrive(&mut b, t, 9, T0, &mut rng);
    assert!(b.holds(&id), "held as any relay's copy");
    let out = b.step(Input::SetExtraTags(vec![t]), T0 + 1_000, &mut rng);
    assert!(out.iter().any(|o| matches!(o, Output::ToSession { bundle_id, .. } if *bundle_id == id)), "to the session once its tag is this device's: {out:?}");
}

#[test]
fn an_own_bundle_on_a_private_tag_from_another_link_is_carried_to_the_anchor_first() {
    let mut rng = TestRng::seeded(24);
    let mut b = node(2, vec![]); // the requester
    let mut a = node(1, vec![]); // the inviter (a relay); its anchor is r, on link 7
    let mut r = node(3, vec![]);
    let t = rand_tag(&mut rng);
    a.step(Input::SetExtraTags(vec![t]), T0, &mut rng);
    a.step(Input::SetPrivateTags { tags: vec![t], links: vec![7] }, T0, &mut rng);
    r.step(Input::SetServedTags(served(&[t])), T0, &mut rng);
    // B carries it to A by a carry case (B sees no interest for t on its link to A)
    let x = bundle([t, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 5, 8, 2, T0);
    let id = *x.bundle_id();
    b.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    let s1 = contact(&mut [&mut b, &mut a], 1, T0, &mut rng, &|_, _| None);
    if s1.transfers.iter().any(|tr| tr.1 == id) {
        assert!(s1.to_session.iter().all(|ts| ts.1 != id), "A does not take it over B's link: {:?}", s1.to_session);
        assert!(a.holds(&id), "A carries it like any relay");
        // A meets its anchor: hands it over by case D, and only then takes it itself
        let s2 = contact(&mut [&mut a, &mut r], 7, T0 + 5_000, &mut rng, &|_, _| None);
        assert!(s2.transfers.iter().any(|tr| tr.0 == 0 && tr.1 == id && tr.2 == Case::D), "A hands it to its anchor by D: {:?}", s2.transfers);
        assert!(s2.to_session.iter().any(|ts| ts.0 == 0 && ts.1 == id), "then A's session gets it");
    } else {
        panic!("B did not carry its bundle to A at all; the test needs a carry case: {:?}", s1.transfers);
    }
}


// ------------------------------------------------------------------------------------------------
// M4 §15.15, "send first, stamp later" (provisional for orch): a bundle without postage goes only to
// the contact device at the other end of a bound link, is taken only from such a link, and is never
// stored or carried.

/// `b` with a nonce whose postage is below the tests' minimum (4 bits).
#[test]
fn a_gap_in_a_route_message_drops_the_link_and_says_so() {
    let mut rng = TestRng::seeded(9);
    let mut a = node(1, vec![]);
    a.step(Input::LinkUp { link: 4, frame: FrameSize::S, link_secret: [7; 32], uplink: false, metered: false }, T0, &mut rng);
    // message 0 never arrived: message 1 is a gap (M2 §6.1)
    let m = hp_wire::route::RouteMsg::SketchRequest;
    let p = hp_wire::route::split(&m, 1, FrameSize::S.cap()).unwrap().remove(0);
    let pt = hp_wire::Frame::Control(p.encode().unwrap()).encode(FrameSize::S).unwrap();
    let outs = a.step(Input::Frame { link: 4, plaintext: pt.clone() }, T0, &mut rng);
    assert!(outs.iter().any(|o| matches!(o, Output::Event(RouteEvent::LinkFailed { link: 4 }))), "the failure is reported");
    // reported once; the link is gone
    let again = a.step(Input::Frame { link: 4, plaintext: pt }, T0, &mut rng);
    assert!(!again.iter().any(|o| matches!(o, Output::Event(RouteEvent::LinkFailed { .. }))));
    assert!(a.step(Input::Pull { link: 4, max_frames: 100 }, T0, &mut rng).is_empty(), "nothing is sent on it");
    // in order, the same message is taken
    let mut b = node(2, vec![]);
    b.step(Input::LinkUp { link: 4, frame: FrameSize::S, link_secret: [7; 32], uplink: false, metered: false }, T0, &mut rng);
    let p0 = hp_wire::route::split(&m, 0, FrameSize::S.cap()).unwrap().remove(0);
    let pt0 = hp_wire::Frame::Control(p0.encode().unwrap()).encode(FrameSize::S).unwrap();
    let outs = b.step(Input::Frame { link: 4, plaintext: pt0 }, T0, &mut rng);
    assert!(!outs.iter().any(|o| matches!(o, Output::Event(RouteEvent::LinkFailed { .. }))));
}

fn unstamp(mut b: Bundle) -> Bundle {
    for n in 0u64.. {
        let nonce = n.to_be_bytes();
        if hp_crypto::postage_bits(b.bundle_id(), &nonce) < 4 {
            b.set_postage_nonce(nonce);
            return b;
        }
    }
    unreachable!()
}

/// Brings link `l` up on both routers and exchanges frames until neither sends; returns each
/// receiver's outputs as `(receiver, output)`, without answering `ToSession` (the caller does).
fn swap_frames(rs: &mut [&mut Router; 2], l: u64, now: u64, rng: &mut TestRng, up: bool) -> Vec<(usize, Output)> {
    if up {
        for r in rs.iter_mut() {
            r.step(Input::LinkUp { link: l, frame: FrameSize::S, link_secret: [7; 32], uplink: false, metered: false }, now, rng);
        }
    }
    let mut got = Vec::new();
    for _round in 0..200 {
        let mut any = false;
        for side in 0..2 {
            for o in rs[side].step(Input::Pull { link: l, max_frames: 1000 }, now, rng) {
                match o {
                    Output::Frame { plaintext, .. } => {
                        any = true;
                        for b in rs[1 - side].step(Input::Frame { link: l, plaintext }, now, rng) {
                            got.push((1 - side, b));
                        }
                    }
                    other => got.push((side, other)),
                }
            }
        }
        if !any {
            break;
        }
    }
    got
}

fn sessions_of(got: &[(usize, Output)], who: usize) -> Vec<[u8; 16]> {
    got.iter().filter_map(|(w, o)| match o {
        Output::ToSession { bundle_id, .. } if *w == who => Some(*bundle_id),
        _ => None,
    }).collect()
}

fn transfers_of(got: &[(usize, Output)], id: &[u8; 16]) -> Vec<(usize, Case, u64)> {
    got.iter().filter_map(|(w, o)| match o {
        Output::Event(RouteEvent::Transfer { bundle_id, case, link, .. }) if bundle_id == id => Some((*w, *case, *link)),
        _ => None,
    }).collect()
}

#[test]
fn an_unstamped_bundle_goes_only_by_case_d_on_its_bound_link() {
    let mut rng = TestRng::seeded(40);
    let (mut a, mut b) = (node(1, vec![]), node(2, vec![]));
    // C serves B's tag (an anchor of B's) and is an uplink: D, G and spray would all apply to it
    let mut c = node(3, vec![]);
    c.step(Input::SetServedTags(served(&[dev_tag(2, T0)])), T0, &mut rng);
    let secret = [5u8; 16];
    let x = unstamp(bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), commit_of(&secret)], 40, 8, 2, T0));
    let id = *x.bundle_id();
    a.step(Input::SetBoundLinks(vec![1]), T0, &mut rng);
    a.step(Input::OwnDirect { bundle: x, ack_secret: Some(secret), link: 1 }, T0, &mut rng);
    assert!(a.is_direct(&id));
    c.step(Input::LinkUp { link: 2, frame: FrameSize::S, link_secret: [8; 32], uplink: true, metered: false }, T0, &mut rng);
    let got = swap_frames(&mut [&mut a, &mut c], 2, T0, &mut rng, false);
    let _ = a.step(Input::LinkUp { link: 2, frame: FrameSize::S, link_secret: [8; 32], uplink: false, metered: false }, T0, &mut rng);
    let got2 = swap_frames(&mut [&mut a, &mut c], 2, T0, &mut rng, false);
    assert!(transfers_of(&got, &id).is_empty() && transfers_of(&got2, &id).is_empty(), "never on another link");
    assert!(!c.holds(&id));
    a.step(Input::LinkDown { link: 2 }, T0, &mut rng);
    c.step(Input::LinkDown { link: 2 }, T0, &mut rng);
    // B's side of link 1 is bound too (it learned A's binding)
    b.step(Input::SetBoundLinks(vec![1]), T0, &mut rng);
    let got = swap_frames(&mut [&mut a, &mut b], 1, T0, &mut rng, true);
    assert_eq!(transfers_of(&got, &id).iter().map(|t| (t.0, t.1)).collect::<Vec<_>>(), vec![(0, Case::D)], "once, by D");
    assert_eq!(sessions_of(&got, 1), vec![id], "B's session gets it");
    b.step(Input::AckProduced { bundle_id: id, ack_secret: Some(secret) }, T0, &mut rng);
    assert!(!b.holds(&id), "B's own bundle: not stored");
}

/// M5a (orch, issue #1, 7808489675): a content chunk goes to the account tag, which every
/// device of the account listens on. Sent without postage, it goes on each bound link of the
/// account's devices (one `OwnDirect` per link), by D on each, and on no other link.
/// Merged with 6d: B and D are two devices of one account and the chunk's slot 0 is its account
/// tag, as the engine builds it; slots 1 to 3 are mailbox tags there (M5a §5.3), so a second
/// device's tag in slot 1 would make it a mailbox's bundle (rule 2: none without postage).
#[test]
fn an_unstamped_bundle_given_two_bound_links_goes_on_both_and_no_other() {
    let mut rng = TestRng::seeded(44);
    let (mut a, mut b) = (node(1, vec![]), node(2, vec![]));
    let mut d = Router::new(params(), T0);
    d.step(Input::SetSources { own: TagSource { tag_key: key(2), device_id: [3; 16] }, duties: vec![] }, T0, &mut TestRng::seeded(3));
    let acct = tag(&key(2), TagKind::Account, T0 / 86_400_000);
    let mut c = node(4, vec![]);
    c.step(Input::SetServedTags(served(&[acct])), T0, &mut rng);
    // one bundle that both B (link 1) and D (link 2) take as their own
    let x = unstamp(bundle([acct, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 44, 8, 2, T0));
    let id = *x.bundle_id();
    a.step(Input::SetBoundLinks(vec![1, 2]), T0, &mut rng);
    a.step(Input::OwnDirect { bundle: x.clone(), ack_secret: None, link: 1 }, T0, &mut rng);
    a.step(Input::OwnDirect { bundle: x, ack_secret: None, link: 2 }, T0, &mut rng);
    assert!(a.is_direct(&id));
    // never on a third link (an anchor serving both tags)
    let got = swap_frames(&mut [&mut a, &mut c], 3, T0, &mut rng, true);
    assert!(transfers_of(&got, &id).is_empty() && !c.holds(&id), "never on another link");
    for (r, l) in [(&mut b, 1u64), (&mut d, 2u64)] {
        r.step(Input::SetBoundLinks(vec![l]), T0, &mut rng);
        let got = swap_frames(&mut [&mut a, r], l, T0, &mut rng, true);
        assert_eq!(transfers_of(&got, &id).iter().map(|t| (t.0, t.1, t.2)).collect::<Vec<_>>(), vec![(0, Case::D, l)], "by D on link {l}");
        assert_eq!(sessions_of(&got, 1), vec![id], "the device on link {l} gets it");
    }
    // a replacement for link 1 takes link 1's part only
    a.step(Input::LinkDown { link: 1 }, T0, &mut rng);
    a.step(Input::SetBoundLinks(vec![2, 5]), T0, &mut rng);
    a.step(Input::Repoint { from: 1, to: 5 }, T0, &mut rng);
    assert!(a.is_direct(&id));
}

#[test]
fn a_relay_refuses_an_unstamped_bundle_even_from_a_bound_link() {
    let mut rng = TestRng::seeded(41);
    let mut a = node(1, vec![]);
    let mut c = node(3, vec![]);
    c.step(Input::SetServedTags(served(&[dev_tag(2, T0)])), T0, &mut rng);
    // a sender breaking the rule: the bundle without postage given as an ordinary own bundle
    let x = unstamp(bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 41, 8, 2, T0));
    let id = *x.bundle_id();
    a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    for r in [&mut a, &mut c] {
        r.step(Input::SetBoundLinks(vec![1]), T0, &mut rng);
    }
    let got = swap_frames(&mut [&mut a, &mut c], 1, T0, &mut rng, true);
    assert!(transfers_of(&got, &id).iter().any(|t| t.1 == Case::D), "offered to the anchor by D");
    assert!(got.iter().any(|(w, o)| *w == 1 && matches!(o, Output::Event(RouteEvent::Refused { bundle_id, reason: "postage" }) if *bundle_id == id)), "refused for postage");
    assert!(!c.holds(&id) && sessions_of(&got, 1).is_empty(), "not stored, not carried");
}

#[test]
fn an_unstamped_bundle_waits_for_its_links_binding_and_a_failure_drops_it() {
    let mut rng = TestRng::seeded(42);
    let (mut a, mut b) = (node(1, vec![]), node(2, vec![]));
    let x = unstamp(bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 42, 8, 2, T0));
    let y = unstamp(bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 43, 8, 2, T0));
    let (ix, iy) = (*x.bundle_id(), *y.bundle_id());
    a.step(Input::SetBoundLinks(vec![1]), T0, &mut rng);
    a.step(Input::OwnDirect { bundle: x, ack_secret: None, link: 1 }, T0, &mut rng);
    // B has not bound link 1 yet (its binding is still with the session): x waits
    let got = swap_frames(&mut [&mut a, &mut b], 1, T0, &mut rng, true);
    assert!(transfers_of(&got, &ix).iter().any(|t| t.1 == Case::D));
    assert!(sessions_of(&got, 1).is_empty() && !b.holds(&ix), "parked, not delivered or stored");
    let out = b.step(Input::SetBoundLinks(vec![1]), T0 + 100, &mut rng);
    assert!(out.iter().any(|o| matches!(o, Output::ToSession { bundle_id, .. } if *bundle_id == ix)), "delivered once bound");
    // the session cannot open it: dropped, never kept for carrying
    b.step(Input::DecryptFailed { bundle_id: ix }, T0 + 100, &mut rng);
    assert!(!b.holds(&ix));
    // a binding that comes too late: y is gone
    b.step(Input::SetBoundLinks(vec![]), T0 + 100, &mut rng);
    a.step(Input::OwnDirect { bundle: y, ack_secret: None, link: 1 }, T0 + 200, &mut rng);
    let _ = swap_frames(&mut [&mut a, &mut b], 1, T0 + 200, &mut rng, false);
    b.step(Input::Tick, T0 + 200 + 3_001, &mut rng);
    let out = b.step(Input::SetBoundLinks(vec![1]), T0 + 200 + 3_001, &mut rng);
    assert!(!out.iter().any(|o| matches!(o, Output::ToSession { bundle_id, .. } if *bundle_id == iy)), "dropped after the wait");
    assert!(!b.holds(&iy));
}

/// M4 §15.19 (orch's condition on Decision 2 of §15.15): a peer sends more bundles without
/// postage than may wait on a link this node has not bound. At most `PARK_MAX` (64) wait; none
/// reaches the session or the store before the binding; and none is kept after `PARK_MS` (3 s),
/// whether a tick comes first or the binding comes late with no tick in between.
#[test]
fn unstamped_bundles_on_an_unbound_link_wait_bounded_and_are_freed_after_3_s() {
    fn send(a: &mut Router, seeds: std::ops::Range<u8>, now: u64, rng: &mut TestRng) -> Vec<[u8; 16]> {
        seeds
            .map(|s| {
                let x = unstamp(bundle([dev_tag(2, T0), rand_tag(rng), rand_tag(rng), rand_tag(rng), rand_tag(rng)], s, 8, 2, T0));
                let id = *x.bundle_id();
                a.step(Input::OwnDirect { bundle: x, ack_secret: None, link: 1 }, now, rng);
                id
            })
            .collect()
    }
    // how the wait ends: 0 bound within it, 1 a tick at its end, 2 bound at its end with no tick
    for end in 0..3u64 {
        let mut rng = TestRng::seeded(45 + end);
        let (mut a, mut b) = (node(1, vec![]), node(2, vec![]));
        // A has bound link 1 and sends without postage; B has not bound it
        a.step(Input::SetBoundLinks(vec![1]), T0, &mut rng);
        let mut ids = send(&mut a, 100..180, T0, &mut rng);
        let got = swap_frames(&mut [&mut a, &mut b], 1, T0, &mut rng, true);
        assert_eq!(b.parked(1), 64, "end {end}: the first 64 wait");
        // more within the wait: the link's token bucket has refilled a little, and those that
        // pass it find the wait full
        ids.extend(send(&mut a, 180..220, T0 + 2_900, &mut rng));
        let got2 = swap_frames(&mut [&mut a, &mut b], 1, T0 + 2_900, &mut rng, false);
        let offered = got2.iter().filter(|(w, o)| *w == 0 && matches!(o, Output::Event(RouteEvent::Transfer { case: Case::D, .. }))).count();
        let bucket = got2.iter().filter(|(w, o)| *w == 1 && matches!(o, Output::Event(RouteEvent::Refused { reason: "token bucket", .. }))).count();
        assert!(offered > bucket, "end {end}: some passed the token bucket ({offered} offered, {bucket} refused by it)");
        assert_eq!(b.parked(1), 64, "end {end}: still 64");
        assert!(sessions_of(&got, 1).is_empty() && sessions_of(&got2, 1).is_empty(), "end {end}: nothing to the session");
        assert!(ids.iter().all(|i| !b.holds(i)), "end {end}: nothing stored");
        let out = match end {
            0 => b.step(Input::SetBoundLinks(vec![1]), T0 + 2_999, &mut rng),
            1 => {
                b.step(Input::Tick, T0 + 3_000, &mut rng);
                assert_eq!(b.parked(1), 0, "the tick at the end of the wait frees them all");
                b.step(Input::SetBoundLinks(vec![1]), T0 + 3_000, &mut rng)
            }
            _ => b.step(Input::SetBoundLinks(vec![1]), T0 + 3_000, &mut rng),
        };
        let delivered: Vec<[u8; 16]> = out.iter().filter_map(|o| match o {
            Output::ToSession { bundle_id, .. } => Some(*bundle_id),
            _ => None,
        }).collect();
        assert_eq!(b.parked(1), 0, "end {end}: none left waiting");
        if end == 0 {
            assert_eq!(delivered.len(), 64, "bound within the wait: the 64 that waited, no more");
            assert!(delivered.iter().all(|d| ids[..80].contains(d)), "only from the first sending");
        } else {
            assert!(delivered.is_empty(), "end {end}: after the wait, none");
        }
        // those handed to the session wait for its answer (as any bundle without postage); no other
        assert!(ids.iter().all(|i| delivered.contains(i) || !b.holds(i)), "end {end}: nothing else stored");
    }
}

/// M4c A6 (stand-in, 2026-12-11; the owner's decision while orch is away): a bundle without
/// postage that cannot wait for its link's binding is named to its sender in a `Refused`, and the
/// sender offers it again; once the link is bound, every one reaches the session. Before, it was
/// dropped silently, the sender took it as delivered, and only its stamp 20 s later brought it (a
/// budget joiner's first contact at suite 0x02: 25-29 s). The wait's bounds are those of
/// `unstamped_bundles_on_an_unbound_link_wait_bounded_and_are_freed_after_3_s`, unchanged, and
/// nothing is stored.
#[test]
fn bundles_that_cannot_wait_are_named_to_the_sender_and_offered_again() {
    fn send(a: &mut Router, seeds: std::ops::Range<u8>, now: u64, rng: &mut TestRng) -> Vec<[u8; 16]> {
        seeds
            .map(|s| {
                let x = unstamp(bundle([dev_tag(2, T0), rand_tag(rng), rand_tag(rng), rand_tag(rng), rand_tag(rng)], s, 8, 2, T0));
                let id = *x.bundle_id();
                a.step(Input::OwnDirect { bundle: x, ack_secret: None, link: 1 }, now, rng);
                id
            })
            .collect()
    }
    fn refused(got: &[(usize, Output)], reason: &str) -> usize {
        got.iter().filter(|(w, o)| *w == 1 && matches!(o, Output::Event(RouteEvent::Refused { reason: r, .. }) if *r == reason)).count()
    }
    // why they cannot wait: 0 the wait is full; 1 they waited `PARK_MS` (a tick ends it); 2 the
    // same, ended by a binding that comes after it with no tick in between
    for how in 0..3u64 {
        let mut rng = TestRng::seeded(60 + how);
        let (mut a, mut b) = (node(1, vec![]), node(2, vec![]));
        // A has bound link 1 and sends without postage; B has not bound it
        a.step(Input::SetBoundLinks(vec![1]), T0, &mut rng);
        let n = if how == 0 { 64 } else { 20 };
        let mut ids = send(&mut a, 100..100 + n, T0, &mut rng);
        let mut got = swap_frames(&mut [&mut a, &mut b], 1, T0, &mut rng, true);
        assert_eq!(b.parked(1), usize::from(n), "how {how}: all wait");
        let t = match how {
            0 => {
                // the bucket refills a little: those that pass it find the wait full
                ids.extend(send(&mut a, 200..210, T0 + 2_000, &mut rng));
                let g = swap_frames(&mut [&mut a, &mut b], 1, T0 + 2_000, &mut rng, false);
                assert!(refused(&g, "wait full") > 0, "how 0: some found the wait full");
                got.extend(g);
                got.extend(b.step(Input::Tick, T0 + 2_000, &mut rng).into_iter().map(|o| (1, o)));
                let out = b.step(Input::SetBoundLinks(vec![1]), T0 + 2_100, &mut rng);
                got.extend(out.into_iter().map(|o| (1, o)));
                T0 + 2_100
            }
            1 => {
                let out = b.step(Input::Tick, T0 + 3_000, &mut rng);
                assert_eq!(b.parked(1), 0, "how 1: the wait is over");
                assert_eq!(out.iter().filter(|o| matches!(o, Output::Event(RouteEvent::Refused { reason: "wait over", .. }))).count(), 20, "how 1: each named");
                got.extend(out.into_iter().map(|o| (1, o)));
                // still not bound: the copies offered again wait again
                got.extend(swap_frames(&mut [&mut a, &mut b], 1, T0 + 3_000, &mut rng, false));
                assert_eq!(b.parked(1), 20, "how 1: offered again, waiting again");
                let out = b.step(Input::SetBoundLinks(vec![1]), T0 + 3_500, &mut rng);
                got.extend(out.into_iter().map(|o| (1, o)));
                T0 + 3_500
            }
            _ => {
                let out = b.step(Input::SetBoundLinks(vec![1]), T0 + 3_000, &mut rng);
                assert!(!out.iter().any(|o| matches!(o, Output::ToSession { .. })), "how 2: too late to be delivered");
                assert_eq!(out.iter().filter(|o| matches!(o, Output::Event(RouteEvent::Refused { reason: "wait over", .. }))).count(), 20, "how 2: each named");
                got.extend(out.into_iter().map(|o| (1, o)));
                got.extend(b.step(Input::Tick, T0 + 3_000, &mut rng).into_iter().map(|o| (1, o)));
                T0 + 3_000
            }
        };
        // the names reach A, which offers those bundles again on the link B has now bound
        got.extend(swap_frames(&mut [&mut a, &mut b], 1, t, &mut rng, false));
        got.extend(swap_frames(&mut [&mut a, &mut b], 1, t + 10_000, &mut rng, false));
        let delivered = sessions_of(&got, 1);
        assert!(ids.iter().all(|i| delivered.contains(i)), "how {how}: every one reached the session ({} of {})", ids.iter().filter(|i| delivered.contains(i)).count(), ids.len());
        assert!(ids.iter().all(|i| delivered.iter().filter(|d| *d == i).count() == 1), "how {how}: each once, no copy delivered twice");
        // as any bundle without postage, each waits for the session's answer and is not kept
        for i in &ids {
            b.step(Input::AckProduced { bundle_id: *i, ack_secret: None }, t + 10_000, &mut rng);
        }
        assert!(ids.iter().all(|i| !b.holds(i)), "how {how}: none stored or carried");
    }
}

#[test]
fn a_stamp_makes_a_direct_bundle_an_ordinary_one() {
    let mut rng = TestRng::seeded(43);
    let mut a = node(1, vec![]);
    let mut c = node(3, vec![]);
    c.step(Input::SetServedTags(served(&[dev_tag(2, T0)])), T0, &mut rng);
    let x = unstamp(bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 44, 8, 2, T0));
    let id = *x.bundle_id();
    a.step(Input::SetBoundLinks(vec![1]), T0, &mut rng);
    a.step(Input::OwnDirect { bundle: x, ack_secret: None, link: 1 }, T0, &mut rng);
    // a nonce below the minimum changes nothing
    let still = (0u64..).map(|n| n.to_be_bytes()).find(|n| hp_crypto::postage_bits(&id, n) < 4).unwrap();
    a.step(Input::Stamp { bundle_id: id, nonce: still }, T0, &mut rng);
    assert!(a.is_direct(&id));
    a.step(Input::Stamp { bundle_id: id, nonce: postage_mint(&id, 4).unwrap() }, T0, &mut rng);
    assert!(!a.is_direct(&id));
    let got = swap_frames(&mut [&mut a, &mut c], 2, T0, &mut rng, true);
    assert!(transfers_of(&got, &id).iter().any(|t| t.1 == Case::D), "now to the anchor too");
    assert!(c.holds(&id), "and carried there");
}

#[test]
fn a_direct_bundle_moves_to_the_replacement_of_its_bound_link() {
    let mut rng = TestRng::seeded(44);
    let (mut a, mut b) = (node(1, vec![]), node(2, vec![]));
    let secret = [6u8; 16];
    let x = unstamp(bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), commit_of(&secret)], 45, 8, 2, T0));
    let id = *x.bundle_id();
    a.step(Input::SetBoundLinks(vec![1]), T0, &mut rng);
    a.step(Input::OwnDirect { bundle: x, ack_secret: Some(secret), link: 1 }, T0, &mut rng);
    // link 1 goes down before the bundle went out; link 2 to the same device is up, not yet bound
    a.step(Input::LinkDown { link: 1 }, T0, &mut rng);
    let got = swap_frames(&mut [&mut a, &mut b], 2, T0, &mut rng, true);
    assert!(transfers_of(&got, &id).is_empty(), "not on a link that is not bound");
    // a repoint to a link that is not bound changes nothing
    a.step(Input::Repoint { from: 1, to: 2 }, T0, &mut rng);
    assert!(transfers_of(&swap_frames(&mut [&mut a, &mut b], 2, T0, &mut rng, false), &id).is_empty());
    // both ends bind link 2: the bundle goes there, once, by D, still without postage
    for r in [&mut a, &mut b] {
        r.step(Input::SetBoundLinks(vec![2]), T0, &mut rng);
    }
    a.step(Input::Repoint { from: 1, to: 2 }, T0, &mut rng);
    assert!(a.is_direct(&id));
    let got = swap_frames(&mut [&mut a, &mut b], 2, T0, &mut rng, false);
    assert_eq!(transfers_of(&got, &id).iter().map(|t| (t.0, t.1)).collect::<Vec<_>>(), vec![(0, Case::D)]);
    assert_eq!(sessions_of(&got, 1), vec![id]);
}

/// M4 §6.1 (acceptance item 3, 2026-12-09): two anchors of the same client never hand that
/// client's hold to each other, though each one's interest covers the client's tags. Before,
/// with one copy, each gave its only copy to the other, which refused it as a duplicate, and the
/// client never got it. A link to the client itself does take it.
#[test]
fn two_anchors_of_one_client_do_not_pass_its_holds_to_each_other() {
    let mut rng = TestRng::seeded(31);
    let mut s = node(1, vec![]); // the sender
    let mut r1 = node(2, vec![]); // anchor 1 of client C (client key 3)
    let mut r2 = node(4, vec![]); // anchor 2 of client C
    let mut c = node(3, vec![]); // the client
    let t = dev_tag(3, T0);
    for r in [&mut r1, &mut r2] {
        r.step(Input::SetServedTags(served(&[t])), T0, &mut rng);
    }
    let x = bundle([t, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 5, 1, 2, T0);
    let id = *x.bundle_id();
    s.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    contact(&mut [&mut s, &mut r1], 1, T0, &mut rng, &|_, _| None);
    assert!(r1.holds(&id), "anchor 1 holds it for the client");
    // the anchors meet: each knows the other's device (not the client)
    r1.step(Input::SetLinkClient { link: 2, client: Some(4) }, T0 + 1_000, &mut rng);
    r2.step(Input::SetLinkClient { link: 2, client: Some(2) }, T0 + 1_000, &mut rng);
    let s2 = contact(&mut [&mut r1, &mut r2], 2, T0 + 1_000, &mut rng, &|_, _| None);
    assert!(!s2.transfers.iter().any(|tr| tr.1 == id), "an anchor did not pass the client's hold to the other anchor: {:?}", s2.transfers);
    assert!(r1.holds(&id), "anchor 1 still holds it");
    // the client comes: its link takes it
    r1.step(Input::SetLinkClient { link: 3, client: Some(1) }, T0 + 6_000, &mut rng);
    let s3 = contact(&mut [&mut r1, &mut c], 3, T0 + 6_000, &mut rng, &|_, _| None);
    assert!(s3.transfers.iter().any(|tr| tr.0 == 0 && tr.1 == id && tr.2 == Case::D), "the client got it by D: {:?}", s3.transfers);
    assert!(s3.to_session.iter().any(|ts| ts.0 == 1 && ts.1 == id), "the client's session has it");
}

/// The anchor R and a device `d` (client key `client`) on link `l` for `secs`: what R gave it, in
/// order. `d` takes everything to its session.
#[allow(clippy::too_many_arguments)]
fn at_anchor(r: &mut Router, d: &mut Router, client: u64, l: u64, from: u64, secs: u64, rng: &mut TestRng, ack: Option<[u8; 16]>) -> Vec<[u8; 16]> {
    let up = || Input::LinkUp { link: l, frame: FrameSize::M, link_secret: [l as u8; 32], uplink: false, metered: false };
    r.step(up(), from, rng);
    d.step(up(), from, rng);
    r.step(Input::SetLinkClient { link: l, client: Some(client) }, from, rng);
    let mut gave = Vec::new();
    for now in (from..from + secs * 1_000).step_by(500) {
        r.step(Input::Tick, now, rng);
        d.step(Input::Tick, now, rng);
        for _ in 0..4 {
            for (a_to_b, side) in [(true, 0), (false, 1)] {
                let outs = if a_to_b { r.step(Input::Pull { link: l, max_frames: 1000 }, now, rng) } else { d.step(Input::Pull { link: l, max_frames: 1000 }, now, rng) };
                for o in outs {
                    match o {
                        Output::Frame { plaintext, .. } => {
                            let to = if a_to_b { &mut *d } else { &mut *r };
                            for b in to.step(Input::Frame { link: l, plaintext }, now, rng) {
                                if let Output::ToSession { bundle_id, .. } = b {
                                    to.step(Input::AckProduced { bundle_id, ack_secret: ack }, now, rng);
                                }
                            }
                        }
                        Output::Event(RouteEvent::Transfer { bundle_id, .. }) if side == 0 => gave.push(bundle_id),
                        _ => {}
                    }
                }
            }
        }
    }
    let end = from + secs * 1_000;
    r.step(Input::LinkDown { link: l }, end, rng);
    d.step(Input::LinkDown { link: l }, end, rng);
    gave
}

/// A device that listens on `t` beside its own tags, as every own device does on its account's.
fn on_tag(k: u8, t: [u8; 8], rng: &mut TestRng) -> Router {
    let mut d = node(k, vec![]);
    d.step(Input::SetExtraTags(vec![t]), T0, rng);
    d
}

/// M5a, M4 §6.1: own devices share their account's tags, on which a contact's long message travels
/// once for all of them, and a `ReintroNotice` too (M5a §6.3: the same tags, no ack). An anchor that
/// serves both holds it for each: whoever is there gets it, once, and whoever comes later gets it
/// too. It stays until it expires, for a device with a new key.
#[test]
fn an_anchors_hold_goes_to_every_client_of_its_tag_once() {
    let mut rng = TestRng::seeded(61);
    let t = rand_tag(&mut rng);
    let mut r = node(9, vec![]);
    let (mut e, mut n, mut other) = (on_tag(1, t, &mut rng), on_tag(2, t, &mut rng), on_tag(3, t, &mut rng));
    r.step(Input::SetServedTags(vec![Served { tag: t, client: 1 }, Served { tag: t, client: 2 }]), T0, &mut rng);
    let ids: Vec<[u8; 16]> = (0..12).map(|i| arrive(&mut r, t, i, T0, &mut rng)).collect();
    let sorted = |mut v: Vec<[u8; 16]>| {
        v.sort();
        v
    };
    let (ids, none) = (sorted(ids), Vec::<[u8; 16]>::new());
    assert_eq!(r.stores().anchor_bytes(1) + r.stores().anchor_bytes(2), 12 * ITEM_SIZE, "each is held once");
    assert_eq!(sorted(at_anchor(&mut r, &mut e, 1, 1, T0 + 5_000, 60, &mut rng, None)), ids, "to E");
    assert_eq!(at_anchor(&mut r, &mut other, 7, 2, T0 + 70_000, 60, &mut rng, None), none, "not to a device that is no client of the tag, though it listens on it");
    assert_eq!(sorted(at_anchor(&mut r, &mut n, 2, 3, T0 + 3_600_000, 60, &mut rng, None)), ids, "to N, an hour later");
    assert_eq!(at_anchor(&mut r, &mut e, 1, 4, T0 + 8 * 3_600_000, 60, &mut rng, None), none, "to E no second time");
    // N starts again: a new key, a router that has forgotten what it had
    let mut n = on_tag(2, t, &mut rng);
    r.step(Input::SetServedTags(vec![Served { tag: t, client: 1 }, Served { tag: t, client: 2 }, Served { tag: t, client: 22 }]), T0 + 9 * 3_600_000, &mut rng);
    assert_eq!(sorted(at_anchor(&mut r, &mut n, 22, 5, T0 + 9 * 3_600_000, 60, &mut rng, None)), ids, "to N with its new key");
    // it ends with its header
    let end = r.stores().held.values().map(|h| u64::from(h.bundle.expiry())).max().unwrap() * 60_000;
    r.step(Input::Tick, end, &mut rng);
    assert!(ids.iter().all(|id| !r.holds(id)));
}

/// The ack of a message for one device ends its hold for every client of the tag.
#[test]
fn an_ack_ends_an_anchors_hold() {
    let mut rng = TestRng::seeded(62);
    let mut r = node(9, vec![]);
    let mut c = node(3, vec![]);
    let t = dev_tag(3, T0);
    r.step(Input::SetServedTags(vec![Served { tag: t, client: 1 }, Served { tag: t, client: 2 }]), T0, &mut rng);
    let secret = [9u8; 16];
    let x = bundle([t, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), commit_of(&secret)], 5, 8, 2, T0);
    let id = *x.bundle_id();
    r.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
    assert_eq!(at_anchor(&mut r, &mut c, 1, 1, T0 + 5_000, 60, &mut rng, Some(secret)), vec![id]);
    assert!(!r.holds(&id) && r.knows_ack(&commit_of(&secret)));
    // the same for one that is pushed: it goes on as gossip too, not into the main table, whose every
    // change is an offer on every link
    let secret = [8u8; 16];
    let x = bundle([t, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), commit_of(&secret)], 6, 8, 2, T0);
    let id = *x.bundle_id();
    r.step(Input::OracleBundle { bundle: x }, T0 + 70_000, &mut rng);
    let main = r.acks().len();
    r.step(Input::LinkUp { link: 9, frame: FrameSize::S, link_secret: [9; 32], uplink: false, metered: false }, T0 + 70_000, &mut rng);
    feed(&mut r, 9, vec![hp_wire::route::RouteMsg::AckPush(vec![secret])], 0, T0 + 70_000, &mut rng);
    assert!(!r.holds(&id) && r.knows_ack(&commit_of(&secret)));
    assert_eq!(r.acks().len(), main);
}

/// A client that is linked when it registers a tag gets what is held on it at once, not only at its
/// next interest.
#[test]
fn a_linked_client_gets_the_holds_of_a_tag_it_registers() {
    let mut rng = TestRng::seeded(63);
    let t = rand_tag(&mut rng);
    let mut r = node(9, vec![]);
    let mut n = on_tag(2, t, &mut rng);
    r.step(Input::SetServedTags(vec![Served { tag: t, client: 1 }]), T0, &mut rng);
    let id = arrive(&mut r, t, 1, T0, &mut rng);
    r.step(Input::SetLinkClient { link: 1, client: Some(2) }, T0 + 5_000, &mut rng);
    let got = swap_answering(&mut [&mut r, &mut n], 1, T0 + 5_000, &mut rng, true);
    assert!(sessions_of(&got, 1).is_empty(), "control: not its client yet");
    r.step(Input::SetServedTags(vec![Served { tag: t, client: 1 }, Served { tag: t, client: 2 }]), T0 + 6_000, &mut rng);
    let got = swap_answering(&mut [&mut r, &mut n], 1, T0 + 6_000, &mut rng, false);
    assert_eq!(sessions_of(&got, 1), vec![id]);
}

/// What a client has had makes room first, before anything that nobody had, whatever its rank; and a
/// hold is charged to the client of its tag with the most room, so another client that registers the
/// same tag (a contact knows it) takes none of the room of the tag's owner.
#[test]
fn an_anchor_drops_what_a_client_has_had_first_and_no_client_takes_anothers_room() {
    let mut rng = TestRng::seeded(64);
    let (t, own) = (rand_tag(&mut rng), rand_tag(&mut rng));
    let mut r = Router::new(params().with_anchor_hold_quota(6 * ITEM_SIZE), T0);
    r.step(Input::SetSources { own: TagSource { tag_key: key(9), device_id: [9; 16] }, duties: vec![] }, T0, &mut rng);
    let mut e = on_tag(1, t, &mut rng);
    r.step(Input::SetServedTags(vec![Served { tag: t, client: 1 }]), T0, &mut rng);
    let had: Vec<[u8; 16]> = (0..3).map(|i| arrive(&mut r, t, i, T0, &mut rng)).collect();
    assert_eq!(at_anchor(&mut r, &mut e, 1, 1, T0 + 5_000, 60, &mut rng, None).len(), 3);
    let now = T0 + 70_000;
    let new: Vec<[u8; 16]> = (10..16).map(|i| arrive(&mut r, t, i, now, &mut rng)).collect();
    assert!(new.iter().all(|id| r.holds(id)) && !had.iter().any(|id| r.holds(id)), "the three that E has had made room");
    // client 5 fills its own room, then registers E's tag too: E's holds stay, and nothing is lost
    r.step(Input::SetServedTags(vec![Served { tag: t, client: 1 }, Served { tag: own, client: 5 }]), now, &mut rng);
    for i in 20..26 {
        arrive(&mut r, own, i, now, &mut rng);
    }
    r.step(Input::SetServedTags(vec![Served { tag: t, client: 1 }, Served { tag: own, client: 5 }, Served { tag: t, client: 5 }]), now, &mut rng);
    assert!(new.iter().all(|id| r.holds(id)));
    assert_eq!((r.stores().anchor_bytes(1), r.stores().anchor_bytes(5)), (6 * ITEM_SIZE, 6 * ITEM_SIZE));
    // with room at both, the next one goes where there is more
    let u = rand_tag(&mut rng);
    r.step(Input::SetServedTags(vec![Served { tag: t, client: 1 }, Served { tag: u, client: 1 }, Served { tag: u, client: 6 }]), now, &mut rng);
    arrive(&mut r, u, 30, now, &mut rng);
    assert_eq!(r.stores().anchor_bytes(6), ITEM_SIZE, "client 1 is full, client 6 has room");
    assert!(new.iter().all(|id| r.holds(id)));
    // client 6 goes: its hold is client 1's now
    r.step(Input::SetServedTags(vec![Served { tag: t, client: 1 }, Served { tag: u, client: 1 }]), now, &mut rng);
    assert_eq!((r.stores().anchor_bytes(1), r.stores().anchor_bytes(6)), (6 * ITEM_SIZE, 0));
    assert!(r.stores().within(&r.quotas()));
}

/// A hold that its client has had is not carried on when its tag is served no more, nor after the
/// anchor started again: it is kept without a copy, for its recipient. One that nobody had is a relay
/// copy again.
#[test]
fn a_hold_that_was_given_is_not_spread_when_its_tag_is_served_no_more() {
    let mut rng = TestRng::seeded(65);
    let t = rand_tag(&mut rng);
    let mut r = node(9, vec![]);
    let mut e = on_tag(1, t, &mut rng);
    r.step(Input::SetServedTags(vec![Served { tag: t, client: 1 }]), T0, &mut rng);
    let had = arrive(&mut r, t, 1, T0, &mut rng);
    assert_eq!(at_anchor(&mut r, &mut e, 1, 1, T0 + 5_000, 60, &mut rng, None), vec![had]);
    let now = T0 + 70_000;
    let new = arrive(&mut r, t, 2, now, &mut rng);
    let blobs: Vec<Vec<u8>> = r.persist_changes().into_iter().filter_map(|c| if let hp_route::PersistChange::Put { blob, .. } = c { Some(blob) } else { None }).collect();
    r.step(Input::SetServedTags(vec![]), now, &mut rng);
    let mut again = node(9, vec![]);
    for blob in blobs {
        again.step(Input::Restore { blob, mailbox: None }, now, &mut rng);
    }
    for (what, r) in [("no longer served", &mut r), ("started again", &mut again)] {
        assert!(r.holds(&had) && r.holds(&new), "{what}");
        let s = contact(&mut [r, &mut node(5, vec![])], 7, now + 5_000, &mut rng, &|_, _| None);
        let gave: Vec<[u8; 16]> = s.transfers.iter().filter(|x| x.0 == 0).map(|x| x.1).collect();
        assert_eq!(gave, vec![new], "{what}");
    }
}

/// Sender S, anchor or relay R and client C on standing links: how long after S wrote to C it knows
/// that C has it, up to an hour. Nothing else is sent. `anchored`: R serves C's tag.
fn ack_over_standing_links(anchored: bool, seed: u64) -> Option<u64> {
    let mut rng = TestRng::seeded(seed);
    let (mut s, mut r, mut c) = (node(1, vec![]), node(2, vec![]), node(3, vec![]));
    let t = dev_tag(3, T0);
    if anchored {
        r.step(Input::SetServedTags(served(&[t])), T0, &mut rng);
        r.step(Input::SetLinkClient { link: 1, client: Some(4) }, T0, &mut rng);
        r.step(Input::SetLinkClient { link: 2, client: Some(1) }, T0, &mut rng);
    }
    let up = |link: u64| Input::LinkUp { link, frame: FrameSize::M, link_secret: [link as u8; 32], uplink: false, metered: false };
    s.step(up(1), T0, &mut rng);
    r.step(up(1), T0, &mut rng);
    r.step(up(2), T0, &mut rng);
    c.step(up(2), T0, &mut rng);
    let secret = [9u8; 16];
    let x = bundle([t, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), commit_of(&secret)], 5, 8, 2, T0);
    let id = *x.bundle_id();
    let mut own = Some(x);
    let sent = T0 + 45_000;
    for now in (T0..T0 + 3_645_000).step_by(500) {
        if now >= sent && let Some(bundle) = own.take() {
            s.step(Input::Own { bundle, ack_secret: Some(secret) }, now, &mut rng);
        }
        for x in [&mut s, &mut r, &mut c] {
            x.step(Input::Tick, now, &mut rng);
        }
        exchange(&mut [&mut s, &mut r], 1, now, &mut rng, &[(id, secret)]);
        exchange(&mut [&mut r, &mut c], 2, now, &mut rng, &[(id, secret)]);
        if own.is_none() && s.knows_ack(&commit_of(&secret)) {
            return Some((now - sent) / 1000);
        }
    }
    None
}

/// The sender hears of a delivery through an anchor while all links just stay up. The anchor's hold
/// goes over whole, so C's ack met no bundle at the anchor, went to the gossip table and started no
/// new offer: the sender heard of it only when something else changed.
#[test]
fn an_ack_comes_back_through_an_anchor_on_quiet_standing_links() {
    let (relay, anchor): (Vec<_>, Vec<_>) = (1..=5).map(|i| (ack_over_standing_links(false, i), ack_over_standing_links(true, i))).unzip();
    eprintln!("ack back after (s): over a relay {relay:?}, over an anchor {anchor:?}");
    assert!(relay.iter().all(|t| t.is_some_and(|t| t <= 60)), "control: over a relay {relay:?}");
    assert!(anchor.iter().all(|t| t.is_some_and(|t| t <= 60)), "over an anchor {anchor:?}");
}

/// A busy anchor: `clients` and `senders` on standing links, one message a second for `secs`, each
/// from a sender to a client. Returns the messages whose ack reached the sender, the median time it
/// took (s), and the control frames the anchor sent, by kind of message, with their bytes.
fn busy_anchor(clients: u8, senders: u8, secs: u64) -> (usize, usize, u64, BTreeMap<String, (usize, usize)>) {
    use hp_wire::route::{Reassembly, RoutePart};
    let mut rng = TestRng::seeded(77);
    let n = clients + senders;
    let mut r = node(200, vec![]);
    let tags: Vec<Served> = (0..clients).map(|i| Served { tag: dev_tag(i + 1, T0), client: u64::from(i) + 1 }).collect();
    r.step(Input::SetServedTags(tags), T0, &mut rng);
    let mut peers: Vec<Router> = (0..n).map(|i| node(i + 1, vec![])).collect();
    for i in 0..n {
        let link = u64::from(i) + 1;
        let up = || Input::LinkUp { link, frame: FrameSize::M, link_secret: [i + 1; 32], uplink: false, metered: false };
        r.step(Input::SetLinkClient { link, client: Some(link) }, T0, &mut rng);
        r.step(up(), T0, &mut rng);
        peers[usize::from(i)].step(up(), T0, &mut rng);
    }
    let mut reasm: Vec<Reassembly> = (0..n).map(|_| Reassembly::default()).collect();
    let mut secrets: BTreeMap<[u8; 16], [u8; 16]> = BTreeMap::new();
    let mut waiting: Vec<(usize, [u8; 16], u64)> = Vec::new();
    let (mut sent, mut times) = (0usize, Vec::new());
    let mut control: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    let start = T0 + 60_000;
    for now in (T0..start + (secs + 60) * 1_000).step_by(250) {
        if now >= start && now < start + secs * 1_000 && (now - start).is_multiple_of(1_000) {
            let k = sent as u64;
            let mut secret = [3u8; 16];
            secret[..8].copy_from_slice(&k.to_le_bytes());
            let to = (k * 7 % u64::from(clients)) as u8 + 1;
            let from = usize::from(clients) + (k * 3 % u64::from(senders)) as usize;
            let x = bundle([dev_tag(to, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), commit_of(&secret)], (k % 251) as u8, 1, 2, T0);
            secrets.insert(*x.bundle_id(), secret);
            waiting.push((from, secret, now));
            peers[from].step(Input::Own { bundle: x, ack_secret: Some(secret) }, now, &mut rng);
            sent += 1;
        }
        r.step(Input::Tick, now, &mut rng);
        for (i, p) in peers.iter_mut().enumerate() {
            let link = i as u64 + 1;
            p.step(Input::Tick, now, &mut rng);
            loop {
                let mut any = false;
                for o in r.step(Input::Pull { link, max_frames: 100 }, now, &mut rng) {
                    let Output::Frame { plaintext, .. } = o else { continue };
                    any = true;
                    if let hp_wire::Frame::Control(body) = hp_wire::Frame::decode(FrameSize::M, &plaintext).unwrap() {
                        let whole = reasm[i].push(RoutePart::decode(&body).unwrap()).unwrap();
                        if now >= start {
                            let kind = whole.map_or("part".into(), |m| format!("{m:?}").split(['(', ' ', '{']).next().unwrap().to_string());
                            let e = control.entry(kind).or_default();
                            e.0 += 1;
                            e.1 += plaintext.len();
                        }
                    }
                    for b in p.step(Input::Frame { link, plaintext }, now, &mut rng) {
                        if let Output::ToSession { bundle_id, .. } = b {
                            p.step(Input::AckProduced { bundle_id, ack_secret: secrets.get(&bundle_id).copied() }, now, &mut rng);
                        }
                    }
                }
                for o in p.step(Input::Pull { link, max_frames: 100 }, now, &mut rng) {
                    if let Output::Frame { plaintext, .. } = o {
                        any = true;
                        r.step(Input::Frame { link, plaintext }, now, &mut rng);
                    }
                }
                if !any {
                    break;
                }
            }
        }
        waiting.retain(|(from, s, at)| {
            let done = peers[*from].knows_ack(&commit_of(s));
            if done {
                times.push((now - at) / 1000);
            }
            !done
        });
    }
    times.sort_unstable();
    (sent, times.len(), times.get(times.len() / 2).copied().unwrap_or(u64::MAX), control)
}

/// The acks of the holds an anchor gave go back to where the bundles came from, not in an offer on
/// every link: with 80 links that was 75 frames for each message.
#[test]
fn acks_over_a_busy_anchor_cost_no_offer_on_every_link() {
    let (clients, senders, secs) = (30, 10, 120);
    let (sent, acked, median, control) = busy_anchor(clients, senders, secs);
    eprintln!("a busy anchor, {clients} clients, {senders} senders: {sent} messages, {acked} acked, median {median} s; its control frames: {control:?}");
    assert_eq!(acked, sent, "every sender hears of its delivery");
    let offers = control.get("AckOffer").map_or(0, |e| e.0);
    assert!(offers <= sent, "{offers} ack offers for {sent} messages");
}

/// M4 §6.2 (acceptance item 4; orch, 2026-12-09): a relay inviter's own bundles on a private tag
/// (its reusable invite's bundle fragments) go to its anchors only, by no case to another link,
/// where a requester could see that the inviter itself served the bundle.
#[test]
fn own_bundles_on_a_private_tag_go_to_the_anchors_only() {
    let mut rng = TestRng::seeded(32);
    let mut a = node(1, vec![]); // the inviter
    let mut b = node(2, vec![]); // a requester linked to it (link 1)
    let mut r = node(3, vec![]); // its anchor (link 2)
    let lan = rand_tag(&mut rng);
    a.step(Input::SetPrivateTags { tags: vec![lan], links: vec![2] }, T0, &mut rng);
    let ids: Vec<[u8; 16]> = (0..6u8)
        .map(|i| {
            let x = bundle([lan, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 10 + i, 8, 2, T0);
            let id = *x.bundle_id();
            a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
            id
        })
        .collect();
    let s1 = contact(&mut [&mut a, &mut b], 1, T0, &mut rng, &|_, _| None);
    assert!(!s1.transfers.iter().any(|t| ids.contains(&t.1)), "no fragment to the requester's link, by any case: {:?}", s1.transfers);
    let s2 = contact(&mut [&mut a, &mut r], 2, T0 + 1_000, &mut rng, &|_, _| None);
    assert!(s2.transfers.iter().any(|t| ids.contains(&t.1)), "the anchor's link takes them: {:?}", s2.transfers);
}

/// One frame of `a` in `frames_of`: its plaintext length, and the ids of its bundles or the route
/// message it completes.
type Sent = (usize, Result<Vec<[u8; 16]>, Option<hp_wire::route::RouteMsg>>);

/// What `a` sends on `l` to `b` over rounds of pulls until neither sends, and the bundles `b`
/// hands to its session.
fn frames_of(a: &mut Router, b: &mut Router, l: u64, size: FrameSize, now: u64, rng: &mut TestRng) -> (Vec<Sent>, Vec<[u8; 16]>) {
    let mut seen = Vec::new();
    let mut to_b = Vec::new();
    let mut reasm = hp_wire::route::Reassembly::default();
    for _ in 0..50 {
        let mut any = false;
        for side in 0..2 {
            let (x, y) = if side == 0 { (&mut *a, &mut *b) } else { (&mut *b, &mut *a) };
            for o in x.step(Input::Pull { link: l, max_frames: 100 }, now, rng) {
                if let Output::Frame { plaintext, .. } = o {
                    any = true;
                    if side == 0 {
                        let what = match hp_wire::Frame::decode(size, &plaintext).unwrap() {
                            hp_wire::Frame::Bundles(p, q) => Ok(std::iter::once(p).chain(q).map(|z| *z.bundle_id()).collect()),
                            hp_wire::Frame::Control(body) => Err(reasm.push(hp_wire::route::RoutePart::decode(&body).unwrap()).unwrap()),
                            _ => Err(None),
                        };
                        seen.push((plaintext.len(), what));
                    }
                    for back in y.step(Input::Frame { link: l, plaintext }, now, rng) {
                        if let (0, Output::ToSession { bundle_id, .. }) = (side, back) {
                            to_b.push(bundle_id);
                        }
                    }
                }
            }
        }
        if !any {
            break;
        }
    }
    (seen, to_b)
}

/// HLD §5: an M frame carries two bundles. Three bundles for B go in two M frames (a pair and
/// one alone: a bundle never waits for a partner beyond its pull) or in three S frames; B's
/// session gets all three; a frame with one bundle and a frame with two are the same size.
#[test]
fn an_m_frame_carries_two_bundles_and_a_lone_one_goes_alone() {
    for (size, want) in [(FrameSize::M, vec![1usize, 2]), (FrameSize::S, vec![1, 1, 1])] {
        let mut rng = TestRng::seeded(31);
        let mut a = node(1, vec![]);
        let mut b = node(2, vec![]);
        let mut ids = Vec::new();
        for i in 0..3u8 {
            let secret = [i + 1; 16];
            let x = bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), commit_of(&secret)], 40 + i, 1, 2, T0);
            ids.push(*x.bundle_id());
            a.step(Input::Own { bundle: x, ack_secret: Some(secret) }, T0, &mut rng);
        }
        for r in [&mut a, &mut b] {
            r.step(Input::LinkUp { link: 1, frame: size, link_secret: [7; 32], uplink: false, metered: false }, T0, &mut rng);
        }
        let (seen, mut to_b) = frames_of(&mut a, &mut b, 1, size, T0, &mut rng);
        let mut counts: Vec<usize> = seen.iter().filter_map(|(_, w)| w.as_ref().ok().map(Vec::len)).collect();
        counts.sort();
        assert_eq!(counts, want, "{size:?}");
        let mut sent: Vec<[u8; 16]> = seen.iter().filter_map(|(_, w)| w.as_ref().ok()).flatten().copied().collect();
        sent.sort();
        ids.sort();
        assert_eq!(sent, ids, "{size:?}: each bundle once");
        assert!(seen.iter().all(|(n, _)| *n == size.plain_len()), "{size:?}: every frame is padded to the same size");
        to_b.sort();
        assert_eq!(to_b, ids, "{size:?}: B's session gets all three");
    }
}

/// HLD §5 and M4 §7.1: a paired frame takes one of the receiver's tokens per bundle. 40 frames of
/// two bundles at once against a bucket of `TOKEN_BURST` (64): 16 refused.
#[test]
fn a_paired_frame_takes_a_token_per_bundle_at_the_receiver() {
    let mut rng = TestRng::seeded(32);
    let mut b = node(2, vec![]);
    b.step(Input::LinkUp { link: 1, frame: FrameSize::M, link_secret: [7; 32], uplink: false, metered: false }, T0, &mut rng);
    let mut refused = 0;
    for i in 0..40u8 {
        let p = bundle([rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], i, 1, 2, T0);
        let q = bundle([rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 100 + i, 1, 2, T0);
        let pt = hp_wire::Frame::Bundles(Box::new(p), Some(Box::new(q))).encode(FrameSize::M).unwrap();
        for o in b.step(Input::Frame { link: 1, plaintext: pt }, T0, &mut rng) {
            if matches!(o, Output::Event(RouteEvent::Refused { reason: "token bucket", .. })) {
                refused += 1;
            }
        }
    }
    assert_eq!(refused, 80 - hp_wire::consts::TOKEN_BURST as usize);
}

/// HLD §5: pairing never puts a route message behind a bundle. A gateway's announcement
/// (`GatewayIds`) goes before the frame of the bundle it names, and that bundle is never in an
/// earlier frame.
#[test]
fn pairing_keeps_each_announcement_before_its_bundle() {
    let mut rng = TestRng::seeded(33);
    let (mut a, mut b) = (node(1, vec![]), node(2, vec![]));
    for i in 0..5u8 {
        let x = bundle([dev_tag(9, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 60 + i, 8, 2, T0);
        a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    }
    // B is online (uplink): A hands it copies, announcing those that go by G
    for (r, up) in [(&mut a, false), (&mut b, true)] {
        r.step(Input::LinkUp { link: 1, frame: FrameSize::M, link_secret: [7; 32], uplink: up, metered: false }, T0, &mut rng);
    }
    let (seen, _) = frames_of(&mut a, &mut b, 1, FrameSize::M, T0, &mut rng);
    let mut announced = 0;
    for (i, (_, w)) in seen.iter().enumerate() {
        if let Err(Some(hp_wire::route::RouteMsg::GatewayIds(ids))) = w {
            for id in ids {
                announced += 1;
                let at = seen.iter().position(|(_, x)| x.as_ref().is_ok_and(|v| v.contains(id)));
                assert!(at.is_some_and(|p| p > i), "an announced bundle goes after its announcement");
            }
        }
    }
    assert!(announced > 0, "the scenario announces");
}

/// M4c decision 5: how long (ms) a new own message waits to be taken by carrier C, when A's 100
/// older own bundles were already sprayed to carrier B and C's token bucket is spent on their
/// copies first. With `same_tag`, the message goes to the tag of an older bundle that C refused
/// (as a message goes to the device its setup went to): it must not be taken before that one.
fn late_message_wait(late_first: bool, same_tag: bool) -> u64 {
    let mut rng = TestRng::seeded(61);
    // pulls not limited (M5a): the scenario needs copies that C refused
    let p = params().with_late_own_first(late_first).with_pull_paced(false);
    let mk = |i: u8, rng: &mut TestRng| {
        let mut r = Router::new(p.clone(), T0);
        r.step(Input::SetSources { own: TagSource { tag_key: key(i), device_id: [i; 16] }, duties: vec![] }, T0, rng);
        r
    };
    let (mut a, mut b, mut c) = (mk(1, &mut rng), mk(2, &mut rng), mk(3, &mut rng));
    let mut old = Vec::new();
    let mut old_to = Vec::new();
    for i in 0..100u8 {
        let x = bundle([rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], i, 8, 2, T0);
        old_to.push(x.tags()[0]);
        old.push(*x.bundle_id());
        a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    }
    // carrier B takes a copy of each (case R), on a link that then ends
    let s = contact(&mut [&mut a, &mut b], 1, T0, &mut rng, &|_, _| None);
    assert_eq!(s.transfers.iter().filter(|t| t.0 == 0 && t.2 == Case::R).count(), 100);
    // a link to carrier C: its 64 tokens go to the first copies, the rest are refused
    let t1 = T0 + 60_000;
    let _ = swap_frames(&mut [&mut a, &mut c], 2, t1, &mut rng, true);
    let taken = old.iter().filter(|id| c.holds(id)).count();
    assert!((60..100).contains(&taken), "C takes its burst only: {taken}");
    // a new message 0.3 s later, while the refused copies are being offered again
    let refused = (0..100).rev().find(|&i| !c.holds(&old[i])).unwrap();
    let to = if same_tag { old_to[refused] } else { rand_tag(&mut rng) };
    let x = bundle([to, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 200, 8, 2, t1);
    let new = *x.bundle_id();
    let same: Vec<[u8; 16]> = if same_tag { vec![old[refused]] } else { Vec::new() };
    let mut x = Some(x);
    for step in 0..600u64 {
        let now = t1 + step * 100;
        if step == 3
            && let Some(x) = x.take()
        {
            a.step(Input::Own { bundle: x, ack_secret: None }, now, &mut rng);
        }
        a.step(Input::Tick, now, &mut rng);
        c.step(Input::Tick, now, &mut rng);
        let _ = swap_frames(&mut [&mut a, &mut c], 2, now, &mut rng, false);
        if c.holds(&new) {
            assert!(old.iter().all(|id| a.holds(id)), "A still holds every older bundle (nothing dropped)");
            assert!(same.iter().all(|id| c.holds(id)), "an older bundle to the same tag went first");
            return step * 100 - 300;
        }
    }
    panic!("C never took the new message");
}

#[test]
fn a_new_own_message_goes_ahead_of_older_spray_copies_on_a_carrier_link() {
    let before = late_message_wait(false, false);
    let after = late_message_wait(true, false);
    // S links refill 2 tokens a second: offered again behind the 36 refused copies, it took 18.3 s;
    // ahead of them, it takes C's next token (0.3 s)
    assert!(before >= 10_000, "before: {before} ms");
    assert!(after <= 1_000, "after: {after} ms (before: {before} ms)");
}

#[test]
fn a_new_own_message_never_goes_ahead_of_an_older_bundle_to_the_same_tag() {
    // the older bundle to that tag, refused by C, moves up with the new one and goes just before it
    let after = late_message_wait(true, true);
    assert!(after <= 1_500, "after: {after} ms");
    let _ = late_message_wait(false, true);
}

/// M5a §3.2 (Stand-in's review of step 5, finding 2): own bundles for a device its account
/// dropped are removed and never offered; a relay copy with the same id is not touched.
#[test]
fn dropped_own_bundles_are_never_offered() {
    let mut rng = TestRng::seeded(41);
    let mut a = node(1, vec![]);
    let mut b = node(2, vec![]);
    let x = bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 41, 8, 2, T0);
    let keep = bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 42, 8, 2, T0);
    let (id, kid) = (*x.bundle_id(), *keep.bundle_id());
    let relay = bundle([rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 43, 8, 2, T0);
    let rid = *relay.bundle_id();
    a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    a.step(Input::Own { bundle: keep, ack_secret: None }, T0, &mut rng);
    a.step(Input::OracleBundle { bundle: relay }, T0, &mut rng);
    let out = a.step(Input::DropOwn(vec![id, rid]), T0, &mut rng);
    assert!(out.iter().any(|o| matches!(o, Output::Event(RouteEvent::Purged { bundle_id }) if *bundle_id == id)));
    assert!(!a.holds(&id), "the dropped own bundle is gone");
    assert!(a.holds(&rid), "a relay copy is not an own bundle");
    let s = contact(&mut [&mut a, &mut b], 1, T0, &mut rng, &|_, _| None);
    assert!(s.transfers.iter().all(|t| t.1 != id), "never offered");
    assert!(s.transfers.iter().any(|t| t.1 == kid), "the other own bundle still goes");
}

type Given = ([u8; 16], Case);

/// M5a: the frames of one pull on `link`, and the bundles sent with them.
fn pulled(r: &mut Router, link: u64, now: u64, rng: &mut TestRng) -> (Vec<Vec<u8>>, Vec<Given>) {
    let (mut f, mut t) = (Vec::new(), Vec::new());
    for o in r.step(Input::Pull { link, max_frames: 1000 }, now, rng) {
        match o {
            Output::Frame { plaintext, .. } => f.push(plaintext.to_vec()),
            Output::Event(RouteEvent::Transfer { bundle_id, case, .. }) => t.push((bundle_id, case)),
            _ => {}
        }
    }
    (f, t)
}

/// M5a: a pull takes only what the peer's token bucket has room for, then what its rate allows.
/// What a link did not take is still there when the link ends, and goes over the next one.
#[test]
fn a_pull_takes_no_more_than_the_peers_bucket_and_the_rest_outlives_the_link() {
    let mut rng = TestRng::seeded(81);
    let (mut a, mut b) = (node(1, vec![]), node(2, vec![]));
    let mut ids = std::collections::BTreeSet::new();
    for i in 0..100u8 {
        let x = bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], i, 8, 2, T0);
        ids.insert(*x.bundle_id());
        a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    }
    let up = |r: &mut Router, link: u64, now: u64, rng: &mut TestRng| {
        r.step(Input::LinkUp { link, frame: FrameSize::M, link_secret: [7; 32], uplink: false, metered: false }, now, rng);
    };
    up(&mut a, 1, T0, &mut rng);
    up(&mut b, 1, T0, &mut rng);
    for f in pulled(&mut b, 1, T0, &mut rng).0 {
        a.step(Input::Frame { link: 1, plaintext: f }, T0, &mut rng);
    }
    // the frames of link 1 never reach B
    let first = pulled(&mut a, 1, T0, &mut rng).1;
    assert_eq!(first.len(), 64, "B's burst");
    assert!(pulled(&mut a, 1, T0, &mut rng).1.is_empty(), "nothing until its bucket fills again");
    assert_eq!(pulled(&mut a, 1, T0 + 1_000, &mut rng).1.len(), 8, "B's rate");
    // B gets only what link 2 carries, and refuses none of it: its bucket is a new one there
    let t = T0 + 2_000;
    for r in [&mut a, &mut b] {
        r.step(Input::LinkDown { link: 1 }, t, &mut rng);
        up(r, 2, t, &mut rng);
    }
    let mut now = t;
    while now < t + 10_000 {
        for f in pulled(&mut b, 2, now, &mut rng).0 {
            a.step(Input::Frame { link: 2, plaintext: f }, now, &mut rng);
        }
        for f in pulled(&mut a, 2, now, &mut rng).0 {
            for o in b.step(Input::Frame { link: 2, plaintext: f }, now, &mut rng) {
                match o {
                    Output::ToSession { bundle_id, .. } => {
                        ids.remove(&bundle_id);
                    }
                    Output::Event(RouteEvent::Refused { reason, .. }) => panic!("refused: {reason}"),
                    _ => {}
                }
            }
        }
        now += 250;
    }
    assert!(ids.is_empty(), "{} never arrived", ids.len());
}

/// M5a: case L hands every copy of an own bundle to a neighbour of its recipient, but the bundle
/// stays. When the link ends before the neighbour confirmed the handover, one copy is there to hand
/// over again; once it is confirmed, the bundle goes only to its recipient.
#[test]
fn an_own_bundle_handed_over_whole_stays_until_its_recipient_has_it() {
    let mut rng = TestRng::seeded(82);
    let mut a = Router::new(params(), T0);
    a.step(Input::SetSources { own: TagSource { tag_key: key(1), device_id: [1; 16] }, duties: vec![] }, T0, &mut rng);
    let (mut c, mut d) = (node(3, vec![]), node(4, vec![]));
    let x = bundle([dev_tag(4, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 5, 8, 2, T0);
    let id = *x.bundle_id();
    a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
    let up = |r: &mut Router, link: u64, now: u64, rng: &mut TestRng| {
        r.step(Input::LinkUp { link, frame: FrameSize::M, link_secret: [7; 32], uplink: false, metered: false }, now, rng);
    };
    // a link to C, which tells A of its neighbour D: what A sends on it. The first frame that
    // carries a bundle ends the link and is lost, or `arrives`, and the link lasts two minutes
    let to_c = |a: &mut Router, c: &mut Router, link: u64, t: u64, arrives: bool, rng: &mut TestRng| {
        up(a, link, t, rng);
        up(c, link, t, rng);
        let mut all = Vec::new();
        for now in (t..t + 120_000).step_by(1_000) {
            a.step(Input::Tick, now, rng);
            c.step(Input::Tick, now, rng);
            for f in pulled(c, link, now, rng).0 {
                a.step(Input::Frame { link, plaintext: f }, now, rng);
            }
            // the reach filter of C comes with its first tick
            if now == t {
                continue;
            }
            let (frames, sent) = pulled(a, link, now, rng);
            for f in frames.into_iter().filter(|_| arrives || sent.is_empty()) {
                c.step(Input::Frame { link, plaintext: f }, now, rng);
            }
            all.extend(sent);
            if !arrives && !all.is_empty() {
                break;
            }
        }
        for r in [a, c] {
            r.step(Input::LinkDown { link }, t + 120_000, rng);
        }
        all
    };
    // C is linked to D
    up(&mut c, 5, T0, &mut rng);
    up(&mut d, 5, T0, &mut rng);
    for f in pulled(&mut d, 5, T0, &mut rng).0 {
        c.step(Input::Frame { link: 5, plaintext: f }, T0, &mut rng);
    }
    let min = 60_000;
    // lost with its link: it goes again over the next one, and then no more
    assert_eq!(to_c(&mut a, &mut c, 1, T0, false, &mut rng), vec![(id, Case::L)]);
    assert!(a.holds(&id) && !c.holds(&id), "its sender keeps it");
    assert_eq!(to_c(&mut a, &mut c, 2, T0 + 3 * min, true, &mut rng), vec![(id, Case::L)]);
    assert!(a.holds(&id) && c.holds(&id));
    assert_eq!(to_c(&mut a, &mut c, 3, T0 + 6 * min, true, &mut rng), vec![]);
    // no carrier gets one more, its recipient does
    let t = T0 + 9 * min;
    let mut e = node(9, vec![]);
    let s = contact(&mut [&mut a, &mut e], 4, t, &mut rng, &|_, _| None);
    assert!(s.transfers.is_empty(), "{:?}", s.transfers);
    let s = contact(&mut [&mut a, &mut d], 6, t + 1_000, &mut rng, &|_, _| Some([9; 16]));
    assert_eq!(s.transfers.iter().filter(|t| t.0 == 0).map(|t| (t.1, t.2)).collect::<Vec<_>>(), vec![(id, Case::D)]);
    assert!(s.to_session.contains(&(1, id)));
}

/// `bundle` with a header that expires `days` after `now` (30 for a bundle with mailbox tags).
fn long_bundle(t: [u8; 8], seed: u8, days: u32, now: u64) -> Bundle {
    let mut b = Bundle::new(
        BundleKind::Msg,
        BundleFields { priority: 2, hops_left: 32, copies: 1, expiry: (now / 60_000) as u32 + days * 24 * 60, postage_nonce: [0; 8], tags: [t, [seed; 8], [seed; 8], [seed; 8], [seed; 8]], payload: Payload::Sealed(Box::new([seed; 408])) },
    )
    .unwrap();
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    b
}

const H: u64 = 3_600_000;

/// The expiry this router stores for `id`, in hours after `T0`.
fn hold_h(r: &Router, id: &[u8; 16]) -> Option<u64> {
    r.stores().held.get(id).map(|h| (u64::from(h.stored_expiry_min) * 60_000 - T0) / H)
}

/// M5a §5.3 (HLD §8.4): a relay keeps a foreign bundle at most `BUNDLE_MAX_LIFETIME` (72 h) from
/// its arrival, also when its header says 30 days, and drops it then. The header is unchanged, so
/// what it passes on is the same bundle, and the next relay keeps it 72 h from its own arrival.
/// The author's copy, a mailbox's (30 days from its arrival) and an anchor's hold keep their times.
#[test]
fn only_a_relay_copy_is_held_72_h() {
    let mut rng = TestRng::seeded(72);
    let at = T0 + H;
    let t = rand_tag(&mut rng);
    let x = long_bundle(t, 1, 30, T0);
    let id = *x.bundle_id();
    let mut own = node(1, vec![]);
    own.step(Input::Own { bundle: x.clone(), ack_secret: None }, at, &mut rng);
    assert_eq!(hold_h(&own, &id), Some(30 * 24), "the author's");
    let mut anchor = node(3, vec![]);
    anchor.step(Input::SetServedTags(served(&[t])), at, &mut rng);
    anchor.step(Input::OracleBundle { bundle: x.clone() }, at, &mut rng);
    assert_eq!(hold_h(&anchor, &id), Some(30 * 24), "an anchor's hold");
    let mut mb = node(4, vec![MailboxDuty { owner: [9; 32], quota: 1 << 20, owner_tag_key: key(9), prev_tag_keys: vec![], mbox_key: key(0x70), owner_devices: vec![[9; 16]], serving: true }]);
    let mt = tag(&key(0x70), TagKind::Mailbox, T0 / 86_400_000);
    let y = long_bundle(mt, 2, 30, T0);
    mb.step(Input::OracleBundle { bundle: y.clone() }, at, &mut rng);
    let in_bucket = mb.stores().in_buckets(y.bundle_id()).map(|h| (u64::from(h.stored_expiry_min) * 60_000 - T0) / H);
    assert_eq!(in_bucket, Some(30 * 24 + 1), "a mailbox's copy, from its arrival");
    // its slot 0 names nobody whom the mailbox knows, so it goes on too (M5a §5.4)
    assert_eq!(hold_h(&mb, y.bundle_id()), Some(73), "and as a relay's");

    let mut r = node(2, vec![]);
    r.step(Input::OracleBundle { bundle: x.clone() }, at, &mut rng);
    assert_eq!(hold_h(&r, &id), Some(73), "a relay's");
    // a header that ends sooner stays the limit
    let z = long_bundle(rand_tag(&mut rng), 3, 2, T0);
    r.step(Input::OracleBundle { bundle: z.clone() }, at, &mut rng);
    assert_eq!(hold_h(&r, z.bundle_id()), Some(48));
    // handed on in its 71st hour, header and id as they came
    r.step(Input::Tick, at + 71 * H, &mut rng);
    let kept = r.stores().held.get(&id).unwrap().bundle.clone();
    assert_eq!((kept.expiry(), kept.bundle_id()), (x.expiry(), x.bundle_id()));
    let mut next = node(5, vec![]);
    next.step(Input::OracleBundle { bundle: kept }, at + 71 * H, &mut rng);
    assert_eq!(hold_h(&next, &id), Some(72 + 72), "72 h from the arrival there");
    let gone = r.step(Input::Tick, at + 72 * H, &mut rng);
    assert!(!r.holds(&id));
    assert!(gone.iter().any(|o| matches!(o, Output::Event(RouteEvent::Purged { bundle_id }) if *bundle_id == id)));
}

/// A restart does not extend a relay copy's time: the stored expiry is kept in the blob. A blob
/// whose time is longer (a hold's, or one written before relay copies were clamped) comes back as
/// a relay copy, 72 h from the start at most, and that is written, so the next start does not
/// extend it either.
#[test]
fn a_restart_does_not_extend_a_relay_copy() {
    let mut rng = TestRng::seeded(73);
    let blob_of = |c: &[PersistChange]| -> Vec<u8> { c.iter().find_map(|c| if let PersistChange::Put { blob, .. } = c { Some(blob.clone()) } else { None }).expect("written") };
    let t = rand_tag(&mut rng);
    let x = long_bundle(t, 1, 30, T0);
    let id = *x.bundle_id();
    let mut r = node(2, vec![]);
    r.step(Input::OracleBundle { bundle: x.clone() }, T0, &mut rng);
    let c = r.persist_changes();
    assert!(matches!(&c[..], [PersistChange::Put { expires_ms, .. }] if *expires_ms == T0 + 72 * H), "relay.db's own expiry too");
    let blob = blob_of(&c);
    for h in [1, 50, 71] {
        let mut r = node(2, vec![]);
        r.step(Input::Restore { blob: blob.clone(), mailbox: None }, T0 + h * H, &mut rng);
        assert_eq!(hold_h(&r, &id), Some(72), "restored at hour {h}");
        assert!(!r.persist_pending() && r.persist_changes().is_empty(), "nothing to write");
    }
    let mut r = node(2, vec![]);
    r.step(Input::Restore { blob, mailbox: None }, T0 + 72 * H, &mut rng);
    assert!(!r.holds(&id), "over");

    // an anchor's hold, persisted with its own time and restored as a relay copy
    let mut a = node(3, vec![]);
    a.step(Input::SetServedTags(served(&[t])), T0, &mut rng);
    a.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
    let blob = blob_of(&a.persist_changes());
    let mut a = node(3, vec![]);
    a.step(Input::Restore { blob, mailbox: None }, T0 + 24 * H, &mut rng);
    assert_eq!(hold_h(&a, &id), Some(24 + 72));
    assert!(a.persist_pending());
    let blob = blob_of(&a.persist_changes());
    let mut a = node(3, vec![]);
    a.step(Input::Restore { blob, mailbox: None }, T0 + 48 * H, &mut rng);
    assert_eq!(hold_h(&a, &id), Some(24 + 72), "not extended by the second start");
    // its client registers again: a hold, with a hold's time, and written so
    a.step(Input::SetServedTags(served(&[t])), T0 + 48 * H, &mut rng);
    assert_eq!(hold_h(&a, &id), Some(30 * 24));
    assert!(matches!(&a.persist_changes()[..], [PersistChange::Remove { .. }, PersistChange::Put { expires_ms, .. }] if *expires_ms == T0 + 30 * 24 * H));
}

/// A copy that changes its place takes that place's time, and a relay copy's is always counted
/// from the arrival: no move extends it.
#[test]
fn a_copy_that_changes_its_place_takes_that_places_time() {
    let mut rng = TestRng::seeded(74);
    let t = rand_tag(&mut rng);
    let x = long_bundle(t, 1, 30, T0);
    let id = *x.bundle_id();
    let mut r = node(2, vec![]);
    r.step(Input::OracleBundle { bundle: x.clone() }, T0, &mut rng);
    for d in 0..2 {
        r.step(Input::SetServedTags(served(&[t])), T0 + (d * 24 + 1) * H, &mut rng);
        assert_eq!(hold_h(&r, &id), Some(30 * 24), "a hold");
        r.step(Input::SetServedTags(vec![]), T0 + (d * 24 + 2) * H, &mut rng);
        assert_eq!(hold_h(&r, &id), Some(72), "a relay copy again, from its arrival");
    }
    // held for its client past the relay's time, then no longer served: gone at the next tick
    r.step(Input::SetServedTags(served(&[t])), T0 + 60 * H, &mut rng);
    r.step(Input::Tick, T0 + 100 * H, &mut rng);
    assert!(r.holds(&id));
    r.step(Input::SetServedTags(vec![]), T0 + 101 * H, &mut rng);
    r.step(Input::Tick, T0 + 101 * H, &mut rng);
    assert!(!r.holds(&id));

    // a bundle of this device's own tag goes to the session as it came; one that does not open is
    // carried like any relay's copy, 72 h from its arrival
    let y = long_bundle(dev_tag(2, T0), 5, 30, T0);
    let out = r.step(Input::OracleBundle { bundle: y.clone() }, T0, &mut rng);
    assert!(out.iter().any(|o| matches!(o, Output::ToSession { bundle_id, .. } if bundle_id == y.bundle_id())));
    r.step(Input::DecryptFailed { bundle_id: *y.bundle_id() }, T0 + H, &mut rng);
    assert_eq!(hold_h(&r, y.bundle_id()), Some(72));
}

/// M1b §6.3: a bundle for which the session has no room stays here, listed like any other that is
/// carried, so that nobody can tell that it was for this device. It goes to the session once more
/// when the driver says so. To forget it and wait for the next offer would also bring it, as long as
/// a holder is near, but the summary would then lack what this neighbour has just handed over.
#[test]
fn what_finds_no_room_with_the_session_stays_and_is_given_again() {
    let mut rng = TestRng::seeded(43);
    let (mut relay, mut b, mut c) = (node(3, vec![]), node(2, vec![]), node(4, vec![]));
    let x = bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 43, 8, 2, T0);
    let id = *x.bundle_id();
    for r in [&mut relay, &mut c] {
        r.step(Input::OracleBundle { bundle: x.clone() }, T0, &mut rng);
    }
    let now = T0 + 120_000;
    let got = swap_frames(&mut [&mut relay, &mut b], 1, now, &mut rng, true);
    assert_eq!(sessions_of(&got, 1), vec![id]);
    let again = |b: &mut Router, rng: &mut TestRng| b.step(Input::GiveAgain { bundle_id: id }, now, rng).iter().filter(|o| matches!(o, Output::ToSession { bundle_id, payload, tags, .. } if *bundle_id == id && payload[..] == [43; 408] && tags == x.tags())).count();
    assert_eq!(again(&mut b, &mut rng), 0, "still with the session");
    b.step(Input::NoRoom { bundle_id: id }, now, &mut rng);
    assert!(b.holds(&id));
    assert_eq!(b.no_room(), vec![(id, x.tags(), &[43; 408])]);
    // from another relay it is a duplicate, as any bundle that is carried
    let got = swap_frames(&mut [&mut c, &mut b], 2, now, &mut rng, true);
    assert!(sessions_of(&got, 1).is_empty());
    // over a restart
    let mut b2 = node(2, vec![]);
    for p in b.persist_changes() {
        if let PersistChange::Put { mailbox: None, blob, .. } = p {
            b2.step(Input::Restore { blob, mailbox: None }, now, &mut rng);
        }
    }
    for b in [&mut b, &mut b2] {
        assert_eq!(again(b, &mut rng), 1);
        assert!(b.no_room().is_empty() && again(b, &mut rng) == 0, "once");
        b.step(Input::NoRoom { bundle_id: id }, now, &mut rng);
        assert_eq!(again(b, &mut rng), 1);
    }
    // taken; and one that nothing opens is not given again
    b.step(Input::AckProduced { bundle_id: id, ack_secret: None }, now, &mut rng);
    assert!(!b.holds(&id) && b.no_room().is_empty());
    b2.step(Input::DecryptFailed { bundle_id: id }, now, &mut rng);
    assert!(b2.holds(&id) && b2.no_room().is_empty() && again(&mut b2, &mut rng) == 0);
}

/// M2 §7.4: what the session doesn't take is carried on like any relay copy, at the same times and
/// with the same copies. A neighbour that gave it without knowing whose it is used to see it in the
/// summary and nobody ever getting it, which only happened at the device that it was for. Over a
/// restart as well. One on a private tag (M4 §6.2) stays, as before: only this device's anchors can
/// have brought it, so whoever got it from here would know the inviter.
#[test]
fn what_the_session_does_not_take_is_carried_on() {
    let t = dev_tag(2, T0);
    // (who carries it, what becomes of it, private, a restart): what C gets and when
    let run = |i: u8, answer: Option<Input>, private: bool, restart: bool| {
        let mut rng = TestRng::seeded(45);
        let (mut b, mut c) = (node(i, vec![]), node(4, vec![]));
        if private {
            b.step(Input::SetPrivateTags { tags: vec![t], links: vec![1] }, T0, &mut rng);
        }
        let x = bundle([t, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 45, 8, 2, T0);
        let id = *x.bundle_id();
        // over the session or not, it gets here as a spray with 4 copies
        let mut x = x;
        x.set_copies(4).unwrap();
        let out = b.step(Input::OracleBundle { bundle: x }, T0, &mut rng);
        assert_eq!(out.iter().any(|o| matches!(o, Output::ToSession { .. })), answer.is_some(), "control");
        if let Some(r) = answer {
            b.step(r, T0, &mut rng);
        }
        if restart {
            let mut b2 = node(i, vec![]);
            for p in b.persist_changes() {
                if let PersistChange::Put { mailbox: None, blob, .. } = p {
                    b2.step(Input::Restore { blob, mailbox: None }, T0, &mut rng);
                }
            }
            b = b2;
        }
        let mut seen = Vec::new();
        for (l, at) in [(2, T0 + 100), (3, T0 + 2_100), (4, T0 + 40_000)] {
            let got = contact(&mut [&mut b, &mut c], l, at, &mut rng, &|_, _| None);
            seen.push((at - T0, got.transfers.iter().filter(|t| t.0 == 0 && t.1 == id).map(|t| t.2).collect::<Vec<_>>()));
            // C may offer it back once, by D, since B's filter has the tag: B has it already
            assert!(got.to_session.iter().all(|t| t.1 != id));
        }
        (seen, b.stores().held.get(&id).map(|h| h.copies), c.holds(&id))
    };
    let id = {
        let mut rng = TestRng::seeded(45);
        *bundle([t, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 45, 8, 2, T0).bundle_id()
    };
    for restart in [false, true] {
        let relay = run(3, None, false, restart);
        assert_eq!((relay.1, relay.2), (Some(2), true), "control: a relay's copies are halved");
        for (name, r) in [("no room", Input::NoRoom { bundle_id: id }), ("not opened", Input::DecryptFailed { bundle_id: id })] {
            assert_eq!(run(2, Some(r), false, restart), relay, "{name}, restart {restart}");
        }
    }
    let (seen, here, there) = run(2, Some(Input::NoRoom { bundle_id: id }), true, false);
    assert!(seen.iter().all(|(_, t)| t.is_empty()) && here == Some(4) && !there, "a private tag's: {seen:?}");
}

/// A bundle without postage is never kept (M4 §15.15). One that found no room is forgotten, so its
/// sender, which has it until it is acknowledged, can offer it again.
#[test]
fn an_unstamped_bundle_that_finds_no_room_is_forgotten() {
    let mut rng = TestRng::seeded(44);
    let (mut a, mut b) = (node(1, vec![]), node(2, vec![]));
    let x = unstamp(bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 44, 8, 2, T0));
    let id = *x.bundle_id();
    for r in [&mut a, &mut b] {
        r.step(Input::SetBoundLinks(vec![1]), T0, &mut rng);
    }
    a.step(Input::OwnDirect { bundle: x, ack_secret: None, link: 1 }, T0, &mut rng);
    let got = swap_frames(&mut [&mut a, &mut b], 1, T0, &mut rng, true);
    assert_eq!(sessions_of(&got, 1), vec![id]);
    b.step(Input::NoRoom { bundle_id: id }, T0, &mut rng);
    assert!(!b.holds(&id) && b.no_room().is_empty() && a.holds(&id));
}

/// M4 §15.15 (orch, issue #1, 8015927209, 8028724370): what the peer of a bound link asks for is
/// counted by the token bucket, whether the link is refused anything by it (a LAN one) or not.
/// `Flooded` comes once it has been too much for 10 s, by half a bucket, without the bucket being
/// half full in between. Returns when it came, and how many bundles were refused for want of a token.
fn floods(bucketed: bool, stamped: bool, at: impl Iterator<Item = u64>) -> (Option<u64>, usize) {
    let mut rng = TestRng::seeded(60);
    let mut b = node(2, vec![]);
    b.step(Input::LinkUp { link: 1, frame: FrameSize::M, link_secret: [7; 32], uplink: false, metered: false }, T0, &mut rng);
    b.step(Input::SetBucketed(if bucketed { vec![1] } else { vec![] }), T0, &mut rng);
    b.step(Input::SetBoundLinks(vec![1]), T0, &mut rng);
    let mut refused = 0;
    for ms in at {
        let x = bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 1, 8, 2, T0);
        let x = if stamped { x } else { unstamp(x) };
        let pt = Frame::Bundles(Box::new(x), None).encode(FrameSize::M).unwrap();
        for o in b.step(Input::Frame { link: 1, plaintext: pt }, T0 + ms, &mut rng) {
            match o {
                Output::Event(RouteEvent::Flooded { link: 1 }) => return (Some(ms), refused),
                Output::Event(RouteEvent::Refused { reason: "token bucket", .. }) => refused += 1,
                _ => {}
            }
        }
    }
    (None, refused)
}

/// M4 §15.15: this device's app is paused while a contact sends a backlog by the same bucket. All that
/// came meanwhile is read at once: no more than the link may bring in that time, so the contact is no
/// flooder, and a LAN link refuses none of that. What comes beside that is counted as ever.
#[test]
fn a_backlog_that_came_in_an_own_pause_is_no_flood() {
    for pause in (4_000..30_000).step_by(1_300) {
        for bucketed in [false, true] {
            // for two minutes; what it sends takes 300 ms, and from 12 s after the pause on nothing
            let paced = || (0..64 + 120 * 8).map(|i: u64| i.saturating_sub(63) * 125).map(|t| if t < pause + 12_000 { t + 300 } else { t.max(pause + 12_300) });
            let read = |t: u64| if (400..pause).contains(&t) { pause } else { t };
            let (at, refused) = floods(bucketed, false, paced().map(read));
            // a few come 300 ms early, pause or not
            assert!(at.is_none() && refused < 8, "{pause} {bucketed}: {at:?} {refused}");
            // twice as much is one, however long the pause was
            let twice = (0..200 * 16).map(|i| read(i * 62));
            let at = floods(bucketed, false, twice).0;
            assert!(at.is_some_and(|t| t < pause + 25_000), "{pause} {bucketed}: {at:?}");
        }
    }
}

/// M4 §15.15: bundles that came before their link's binding and waited for it have taken their tokens.
/// A full bucket of them is taken whole once the link is bound, and none is counted as too much.
#[test]
fn a_bundle_that_waited_for_the_binding_takes_one_token() {
    let mut rng = TestRng::seeded(61);
    let mut b = node(2, vec![]);
    b.step(Input::LinkUp { link: 1, frame: FrameSize::M, link_secret: [7; 32], uplink: false, metered: false }, T0, &mut rng);
    let refused = |out: Vec<Output>| out.iter().filter(|o| matches!(o, Output::Event(RouteEvent::Refused { reason: "token bucket", .. }))).count();
    let mut n = 0;
    for i in 0..64 {
        if i == 40 {
            b.step(Input::SetBucketed(vec![1]), T0, &mut rng);
            n += refused(b.step(Input::SetBoundLinks(vec![1]), T0, &mut rng));
        }
        let x = unstamp(bundle([dev_tag(2, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 1, 8, 2, T0));
        let pt = Frame::Bundles(Box::new(x), None).encode(FrameSize::M).unwrap();
        n += refused(b.step(Input::Frame { link: 1, plaintext: pt }, T0, &mut rng));
    }
    assert_eq!(n, 0);
}

#[test]
fn a_bound_links_peer_that_keeps_asking_for_too_much_is_named() {
    for bucketed in [true, false] {
        // 20 a second: the bucket is empty after 5 s, and 10 s later it is too much
        let (at, refused) = floods(bucketed, false, (0..2_000).map(|i| i * 50));
        assert!((15_000..15_500).contains(&at.unwrap()), "{bucketed}: {at:?}");
        assert_eq!(refused > 32, bucketed, "without a bucket nothing is refused");
        // a message of the greatest size, at once, and another one every 10 s: the bucket is half
        // full again in between
        assert_eq!(floods(bucketed, false, (0..20 * 180).map(|i| i / 180 * 10_000)).0, None, "{bucketed}");
        // a sender that counts by the same bucket, for two minutes; what it sends takes up to
        // 300 ms, now more and now less
        let paced = (0..64 + 120 * 8).map(|i: u64| i.saturating_sub(63) * 125 + [300, 0, 150][i as usize / 40 % 3]);
        assert_eq!(floods(bucketed, false, paced).0, None, "{bucketed}");
    }
    // what has postage has cost its sender something: counted only where the bucket stands
    assert_eq!(floods(false, true, (0..2_000).map(|i| i * 50)), (None, 0));
    assert!(floods(true, true, (0..2_000).map(|i| i * 50)).0.is_some());
}

/// M4 §6.1, *Senders*: a sender's anchor takes its bundles to the recipients'. A new one gets an own
/// bundle also when its copies are spent, once, and nobody else does; not while the recipient, or its
/// anchor, is on a link.
#[test]
fn a_spent_own_bundle_goes_to_the_senders_anchor_alone() {
    for (spent, recipient_there) in [(1, false), (1, true), (8, false)] {
        let mut rng = TestRng::seeded(90);
        let (mut a, mut n, mut r, mut b) = (node(1, vec![]), node(2, vec![]), node(3, vec![]), node(4, vec![]));
        let x = bundle([dev_tag(4, T0), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng)], 90, spent, 2, T0);
        let id = *x.bundle_id();
        a.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
        a.step(Input::SetCouriers(vec![2, 3]), T0, &mut rng);
        if recipient_there {
            let _ = swap_frames(&mut [&mut a, &mut b], 9, T0, &mut rng, true);
        }
        let sent = |s: &Seen| s.transfers.iter().filter(|t| t.0 == 0 && t.1 == id).map(|t| t.2).collect::<Vec<_>>();
        let first = sent(&contact(&mut [&mut a, &mut n], 1, T0, &mut rng, &|_, _| None));
        assert_eq!(first, if spent == 8 { vec![Case::R] } else { vec![] }, "a stranger");
        let second = sent(&contact(&mut [&mut a, &mut r], 2, T0, &mut rng, &|_, _| None));
        assert_eq!(second, if recipient_there { vec![] } else if spent == 8 { vec![Case::R] } else { vec![Case::T] }, "the anchor");
        assert_eq!(r.holds(&id), !recipient_there);
        // the next anchor gets it too, the same one no second time
        let again = sent(&contact(&mut [&mut a, &mut r], 3, T0 + 60_000, &mut rng, &|_, _| None));
        assert_eq!(again, vec![]);
        assert!(a.holds(&id), "it stays with its author until the ack");
    }
}

/// M4 §6.1, *Senders*: whoever is announced for a tag can be anybody. One that takes the bundle and
/// says nothing doesn't keep it from the recipient's anchor: a relay keeps its last copy at a
/// hand-over by case D, until the ack.
#[test]
fn what_an_anchor_takes_there_stays_until_the_ack() {
    let mut rng = TestRng::seeded(91);
    let (mut a, mut r, mut x, mut y) = (node(1, vec![]), node(2, vec![]), node(3, vec![]), node(4, vec![]));
    let t = dev_tag(9, T0);
    let secret = [7; 16];
    let b = bundle([t, rand_tag(&mut rng), rand_tag(&mut rng), rand_tag(&mut rng), commit_of(&secret)], 91, 2, 2, T0);
    let id = *b.bundle_id();
    a.step(Input::Own { bundle: b, ack_secret: Some(secret) }, T0, &mut rng);
    // one copy to the anchor
    let _ = contact(&mut [&mut a, &mut r], 1, T0, &mut rng, &|_, _| None);
    assert!(r.holds(&id));
    for n in [&mut x, &mut y] {
        n.step(Input::SetServedTags(served(&[t])), T0, &mut rng);
    }
    let now = T0 + 5_000;
    r.step(Input::Tick, now, &mut rng);
    let s = contact(&mut [&mut r, &mut x], 2, now, &mut rng, &|_, _| None);
    assert_eq!(s.transfers, vec![(0, id, Case::D)], "to the one that is there first");
    let s = contact(&mut [&mut r, &mut y], 3, now, &mut rng, &|_, _| None);
    assert_eq!(s.transfers, vec![(0, id, Case::D)], "and to the recipient's anchor");
    assert!(r.holds(&id));
    // and to nobody after the ack
    let mut z = node(5, vec![]);
    let _ = r.step(Input::OracleAck { ack_secret: secret }, now, &mut rng);
    z.step(Input::SetServedTags(served(&[t])), now, &mut rng);
    assert_eq!(contact(&mut [&mut r, &mut z], 5, now, &mut rng, &|_, _| None).transfers, vec![]);
}

// ------------------------------------------------------------------------------------------------
// M6 §7.4: tags that strangers know, on links to somebody nearby

/// A bundle under `t` that `r` makes itself, and its id.
fn own_under(r: &mut Router, t: [u8; 8], i: u8, now: u64, rng: &mut TestRng) -> [u8; 16] {
    let x = bundle([t, rand_tag(rng), rand_tag(rng), rand_tag(rng), rand_tag(rng)], i, 8, 2, now);
    let id = *x.bundle_id();
    r.step(Input::Own { bundle: x, ack_secret: None }, now, rng);
    id
}

/// The case by which node 0 gives `id` to node 1.
fn case_of(s: &Seen, id: [u8; 16]) -> Option<Case> {
    s.transfers.iter().find(|tr| tr.0 == 0 && tr.1 == id).map(|tr| tr.2)
}

#[test]
fn a_neighbour_cannot_tell_a_hidden_tag_by_the_filter_and_others_see_it() {
    let mut rng = TestRng::seeded(61);
    let (t, plain) = (rand_tag(&mut rng), rand_tag(&mut rng));
    // on link 1 somebody nearby, on link 2 somebody on the internet; both know the tag
    for (link, sees) in [(1, false), (2, true)] {
        let mut a = node(1, vec![]);
        a.step(Input::SetNearTags { hidden: vec![t], quiet: vec![] }, T0, &mut rng);
        a.step(Input::SetExtraTags(vec![t, plain]), T0, &mut rng);
        a.step(Input::NearLink(1), T0, &mut rng);
        let mut x = node(9, vec![]);
        let (id, other) = (own_under(&mut x, t, 1, T0, &mut rng), own_under(&mut x, plain, 2, T0, &mut rng));
        let s = contact(&mut [&mut x, &mut a], link, T0, &mut rng, &|_, _| None);
        assert_eq!(case_of(&s, id) == Some(Case::D), sees, "link {link}: {:?}", s.transfers);
        assert_eq!(case_of(&s, other), Some(Case::D), "link {link}: a tag that isn't hidden");
        // what comes by a carrier's case is taken as ever
        if s.transfers.iter().any(|tr| tr.1 == id) {
            assert!(s.to_session.iter().any(|ts| ts.0 == 1 && ts.1 == id), "link {link}: {:?}", s.to_session);
        }
    }
}

#[test]
fn a_tag_shown_again_reaches_a_neighbour_who_is_there_already() {
    let mut rng = TestRng::seeded(62);
    let t = rand_tag(&mut rng);
    let mut a = node(1, vec![]);
    a.step(Input::SetNearTags { hidden: vec![t], quiet: vec![t] }, T0, &mut rng);
    a.step(Input::SetExtraTags(vec![t]), T0, &mut rng);
    for l in [1, 2] {
        if l == 1 {
            a.step(Input::NearLink(l), T0, &mut rng);
        }
        a.step(Input::LinkUp { link: l, frame: FrameSize::M, link_secret: [7; 32], uplink: false, metered: false }, T0, &mut rng);
    }
    let at = |a: &Router, l| a.interest_on(l).contains(&hp_route::router::tag_positions(&t, T0));
    let frames = |r: &mut Router, l, rng: &mut TestRng| r.step(Input::Pull { link: l, max_frames: 100 }, T0, rng).iter().filter(|o| matches!(o, Output::Frame { .. })).count();
    assert!(!at(&a, 1) && at(&a, 2));
    assert!(frames(&mut a, 1, &mut rng) > 0 && frames(&mut a, 2, &mut rng) > 0);
    a.step(Input::SetNearTags { hidden: vec![], quiet: vec![] }, T0, &mut rng);
    assert!(at(&a, 1) && at(&a, 2));
    assert!(frames(&mut a, 1, &mut rng) > 0, "the neighbour gets the new filter at once");
    assert_eq!(frames(&mut a, 2, &mut rng), 0, "the others see nothing of it");
    a.step(Input::SetNearTags { hidden: vec![], quiet: vec![] }, T0, &mut rng);
    assert_eq!(frames(&mut a, 1, &mut rng), 0, "nothing has changed");
    // the number of a link that is down may be anybody's next time
    a.step(Input::SetNearTags { hidden: vec![t], quiet: vec![] }, T0, &mut rng);
    a.step(Input::LinkDown { link: 1 }, T0, &mut rng);
    a.step(Input::LinkUp { link: 1, frame: FrameSize::M, link_secret: [8; 32], uplink: false, metered: false }, T0, &mut rng);
    assert!(at(&a, 1));
}

/// Rule 2 of M6 §7.4: a writer who has the replaced key set of the one at the other end of a link knows
/// that device's tags itself. What it writes under them goes there by case D, on that link only.
#[test]
fn what_a_contact_writes_under_a_hidden_tag_goes_to_it_on_the_link_that_ends_there() {
    let mut rng = TestRng::seeded(64);
    let (t, other) = (rand_tag(&mut rng), rand_tag(&mut rng));
    let hides = |rng: &mut TestRng| {
        let mut a = node(1, vec![]);
        a.step(Input::NearLink(1), T0, rng);
        a.step(Input::SetNearTags { hidden: vec![t, other], quiet: vec![] }, T0, rng);
        a.step(Input::SetExtraTags(vec![t, other]), T0, rng);
        a
    };
    // (the link is near for the writer too, the link that is known to end there, case D)
    for (near, known, d) in [(true, Some(1), true), (true, Some(2), false), (true, None, false), (false, Some(1), false)] {
        let (mut a, mut x) = (hides(&mut rng), node(9, vec![]));
        let (id, no) = (own_under(&mut x, t, 1, T0, &mut rng), own_under(&mut x, other, 2, T0, &mut rng));
        if near {
            x.step(Input::NearLink(1), T0, &mut rng);
        }
        x.step(Input::SetNearKnown(known.map(|l| (l, vec![t])).into_iter().collect()), T0, &mut rng);
        let s = contact(&mut [&mut x, &mut a], 1, T0, &mut rng, &|_, _| None);
        assert_eq!(case_of(&s, id) == Some(Case::D), d, "near {near}, known {known:?}: {:?}", s.transfers);
        assert!(!d || s.to_session.iter().any(|ts| ts.0 == 1 && ts.1 == id), "and is taken: {:?}", s.to_session);
        assert_ne!(case_of(&s, no), Some(Case::D), "a tag that it doesn't know as that device's");
    }
    // the number of a link that is down may be anybody's next time
    let (mut a, mut x) = (hides(&mut rng), node(9, vec![]));
    let id = own_under(&mut x, t, 1, T0, &mut rng);
    x.step(Input::SetNearKnown([(1, vec![t])].into_iter().collect()), T0, &mut rng);
    x.step(Input::LinkDown { link: 1 }, T0, &mut rng);
    x.step(Input::NearLink(1), T0, &mut rng);
    let s = contact(&mut [&mut x, &mut a], 1, T0, &mut rng, &|_, _| None);
    assert_ne!(case_of(&s, id), Some(Case::D));
}

/// Whoever has a link knows the tag of its bundle's pieces. A neighbour who asks for them gets none from the
/// link's owner while it isn't shown, and doesn't see them listed; a carrier who has them gives them.
#[test]
fn a_links_own_pieces_go_to_no_neighbour_while_it_is_not_shown() {
    let mut rng = TestRng::seeded(63);
    let lan = rand_tag(&mut rng);
    let owner = |quiet: bool, rng: &mut TestRng| {
        let mut a = node(1, vec![]);
        a.step(Input::SetNearTags { hidden: vec![], quiet: if quiet { vec![lan] } else { vec![] } }, T0, rng);
        a.step(Input::NearLink(1), T0, rng);
        let id = own_under(&mut a, lan, 3, T0, rng);
        (a, id)
    };
    let asks = |rng: &mut TestRng| {
        let mut x = node(9, vec![]);
        x.step(Input::SetExtraTags(vec![lan]), T0, rng);
        x
    };
    for (quiet, link, gives) in [(true, 1, false), (true, 2, true), (false, 1, true)] {
        let (mut a, id) = owner(quiet, &mut rng);
        let mut x = asks(&mut rng);
        let s = contact(&mut [&mut a, &mut x], link, T0, &mut rng, &|_, _| None);
        assert_eq!(case_of(&s, id).is_some(), gives, "quiet {quiet}, link {link}: {:?}", s.transfers);
    }
    // once a neighbour has offered one here, this device has it as any carrier
    let (mut a, id) = owner(true, &mut rng);
    let again = {
        let (mut b, x) = (node(5, vec![]), bundle([lan, [1; 8], [2; 8], [3; 8], [4; 8]], 4, 8, 2, T0));
        let id = *x.bundle_id();
        a.step(Input::Own { bundle: x.clone(), ack_secret: None }, T0, &mut rng);
        b.step(Input::Own { bundle: x, ack_secret: None }, T0, &mut rng);
        a.step(Input::SetExtraTags(vec![lan]), T0, &mut rng);
        let s = contact(&mut [&mut b, &mut a], 1, T0, &mut rng, &|_, _| None);
        assert!(s.transfers.iter().any(|tr| tr.0 == 0 && tr.1 == id), "the pieces aren't listed, so it is offered: {:?}", s.transfers);
        a.step(Input::SetExtraTags(vec![]), T0, &mut rng);
        id
    };
    a.step(Input::NearLink(3), T0 + 10_000, &mut rng);
    let s = contact(&mut [&mut a, &mut asks(&mut rng)], 3, T0 + 10_000, &mut rng, &|_, _| None);
    assert!(case_of(&s, again).is_some() && case_of(&s, id).is_none(), "{:?}", s.transfers);
}
