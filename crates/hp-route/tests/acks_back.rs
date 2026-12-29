//! M4 §6.1, M2 §4.4: a sender hears of the delivery over a relay and over an anchor, however long the
//! links last, when it comes back on another link, and whatever others send. From the lead's review
//! (issue #1, 7988105625).

use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_mint, tag, SecretBytes, TagKind};
use hp_route::{commit_of, Input, Output, RouteParams, Router, Served, TagSource};
use hp_wire::{Bundle, BundleFields, BundleKind, FrameSize, Payload};
use std::collections::BTreeMap;

const T0: u64 = 1_764_000_000_000;
fn key(i: u8) -> SecretBytes<32> {
    SecretBytes::from_array([i; 32])
}
fn node(i: u8) -> Router {
    let mut r = Router::new(RouteParams::production().with_min_postage(4, 4), T0);
    r.step(Input::SetSources { own: TagSource { tag_key: key(i), device_id: [i; 16] }, duties: vec![] }, T0, &mut TestRng::seeded(u64::from(i)));
    r
}
fn dev_tag(i: u8) -> [u8; 8] {
    tag(&key(i), TagKind::Device(&[i; 16]), T0 / 86_400_000)
}
fn rand_tag(rng: &mut TestRng) -> [u8; 8] {
    let mut t = [0u8; 8];
    rand_core::Rng::fill_bytes(rng, &mut t);
    t
}
fn bundle(to: [u8; 8], commit: [u8; 8], seed: u8, minutes: u32, rng: &mut TestRng) -> Bundle {
    let tags = [to, rand_tag(rng), rand_tag(rng), rand_tag(rng), commit];
    let mut b = Bundle::new(BundleKind::Msg, BundleFields { priority: 2, hops_left: 32, copies: 1, expiry: (T0 / 60_000) as u32 + minutes, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new([seed; 408])) }).unwrap();
    b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    b
}
fn up(link: u64) -> Input {
    Input::LinkUp { link, frame: FrameSize::M, link_secret: [link as u8; 32], uplink: false, metered: false }
}
fn secret(n: u64) -> [u8; 16] {
    let mut s = [3u8; 16];
    s[..8].copy_from_slice(&n.to_le_bytes());
    s
}
/// Frames both ways until quiet; `acks`: bundle id -> secret.
fn exchange(a: &mut Router, b: &mut Router, l: u64, now: u64, rng: &mut TestRng, acks: &BTreeMap<[u8; 16], [u8; 16]>) {
    for _ in 0..200 {
        let mut any = false;
        for side in 0..2 {
            let (x, y): (&mut Router, &mut Router) = if side == 0 { (&mut *a, &mut *b) } else { (&mut *b, &mut *a) };
            for o in x.step(Input::Pull { link: l, max_frames: 1000 }, now, rng) {
                let Output::Frame { plaintext, .. } = o else { continue };
                any = true;
                for z in y.step(Input::Frame { link: l, plaintext }, now, rng) {
                    if let Output::ToSession { bundle_id, .. } = z {
                        y.step(Input::AckProduced { bundle_id, ack_secret: acks.get(&bundle_id).copied() }, now, rng);
                    }
                }
            }
        }
        if !any {
            return;
        }
    }
}

/// S -> R -> C on standing links, `n` messages, one a second: how many acks S knows 2 min after.
fn many(anchored: bool, n: u64) -> usize {
    let mut rng = TestRng::seeded(5);
    let (mut s, mut r, mut c) = (node(1), node(2), node(3));
    if anchored {
        r.step(Input::SetServedTags(vec![Served { tag: dev_tag(3), client: 1 }]), T0, &mut rng);
        r.step(Input::SetLinkClient { link: 1, client: Some(4) }, T0, &mut rng);
        r.step(Input::SetLinkClient { link: 2, client: Some(1) }, T0, &mut rng);
    }
    s.step(up(1), T0, &mut rng);
    r.step(up(1), T0, &mut rng);
    r.step(up(2), T0, &mut rng);
    c.step(up(2), T0, &mut rng);
    let mut acks = BTreeMap::new();
    let start = T0 + 45_000;
    for now in (T0..start + n * 1000 + 120_000).step_by(500) {
        if now >= start && (now - start).is_multiple_of(1000) && (now - start) / 1000 < n {
            let k = (now - start) / 1000;
            let b = bundle(dev_tag(3), commit_of(&secret(k)), k as u8, 72 * 60, &mut rng);
            acks.insert(*b.bundle_id(), secret(k));
            s.step(Input::Own { bundle: b, ack_secret: Some(secret(k)) }, now, &mut rng);
        }
        for x in [&mut s, &mut r, &mut c] {
            x.step(Input::Tick, now, &mut rng);
        }
        exchange(&mut s, &mut r, 1, now, &mut rng, &acks);
        exchange(&mut r, &mut c, 2, now, &mut rng, &acks);
    }
    (0..n).filter(|k| s.knows_ack(&commit_of(&secret(*k)))).count()
}

#[test]
fn more_than_64_acks_on_one_standing_link() {
    let (relay, anchor) = (many(false, 200), many(true, 200));
    eprintln!("200 messages on standing links: acks known over a relay {relay}, over an anchor {anchor}");
    assert_eq!((relay, anchor), (200, 200));
}

/// C is away when S writes; S's link to the anchor is replaced before C is back.
fn sender_relinks(relink: bool) -> Option<u64> {
    let mut rng = TestRng::seeded(6);
    let (mut s, mut r, mut c) = (node(1), node(2), node(3));
    r.step(Input::SetServedTags(vec![Served { tag: dev_tag(3), client: 1 }]), T0, &mut rng);
    s.step(up(1), T0, &mut rng);
    r.step(up(1), T0, &mut rng);
    r.step(Input::SetLinkClient { link: 1, client: Some(4) }, T0, &mut rng);
    let mut acks = BTreeMap::new();
    let b = bundle(dev_tag(3), commit_of(&secret(1)), 1, 72 * 60, &mut rng);
    acks.insert(*b.bundle_id(), secret(1));
    let mut b = Some(b);
    let mut l = 1;
    for now in (T0..T0 + 3_600_000).step_by(500) {
        if now == T0 + 40_000 {
            s.step(Input::Own { bundle: b.take().unwrap(), ack_secret: Some(secret(1)) }, now, &mut rng);
        }
        if relink && now == T0 + 100_000 {
            for x in [&mut s, &mut r] {
                x.step(Input::LinkDown { link: 1 }, now, &mut rng);
                x.step(up(3), now, &mut rng);
            }
            r.step(Input::SetLinkClient { link: 3, client: Some(4) }, now, &mut rng);
            l = 3;
        }
        if now == T0 + 200_000 {
            for x in [&mut c, &mut r] {
                x.step(up(2), now, &mut rng);
            }
            r.step(Input::SetLinkClient { link: 2, client: Some(1) }, now, &mut rng);
        }
        for x in [&mut s, &mut r, &mut c] {
            x.step(Input::Tick, now, &mut rng);
        }
        exchange(&mut s, &mut r, l, now, &mut rng, &acks);
        if now >= T0 + 200_000 {
            exchange(&mut r, &mut c, 2, now, &mut rng, &acks);
        }
        if s.knows_ack(&commit_of(&secret(1))) {
            return Some((now - T0 - 200_000) / 1000);
        }
    }
    None
}

#[test]
fn the_ack_finds_the_sender_on_its_new_link() {
    let (same, new) = (sender_relinks(false), sender_relinks(true));
    eprintln!("ack at the sender after the client is back: same link {same:?} s, a new link of the same device {new:?} s");
    assert!(same.is_some() && new.is_some());
}

/// Somebody who saw the bundle on its way sends its own one with the same commit to the same tag.
#[test]
fn a_copied_commit_does_not_take_the_ack_from_the_sender() {
    for copied in [false, true] {
        let mut rng = TestRng::seeded(8);
        let (mut s, mut m, mut r, mut c) = (node(1), node(4), node(2), node(3));
        r.step(Input::SetServedTags(vec![Served { tag: dev_tag(3), client: 1 }]), T0, &mut rng);
        for (l, x) in [(1, &mut s), (3, &mut m)] {
            x.step(up(l), T0, &mut rng);
            r.step(up(l), T0, &mut rng);
            r.step(Input::SetLinkClient { link: l, client: Some(l + 10) }, T0, &mut rng);
        }
        let mut acks = BTreeMap::new();
        let b = bundle(dev_tag(3), commit_of(&secret(1)), 1, 72 * 60, &mut rng);
        acks.insert(*b.bundle_id(), secret(1));
        s.step(Input::Own { bundle: b, ack_secret: Some(secret(1)) }, T0, &mut rng);
        let fake = bundle(dev_tag(3), commit_of(&secret(1)), 2, 72 * 60, &mut rng);
        if copied {
            m.step(Input::Own { bundle: fake, ack_secret: None }, T0 + 5_000, &mut rng);
        }
        let mut knows = None;
        for now in (T0..T0 + 600_000).step_by(500) {
            if now == T0 + 60_000 {
                c.step(up(2), now, &mut rng);
                r.step(up(2), now, &mut rng);
                r.step(Input::SetLinkClient { link: 2, client: Some(1) }, now, &mut rng);
            }
            for x in [&mut s, &mut m, &mut r, &mut c] {
                x.step(Input::Tick, now, &mut rng);
            }
            exchange(&mut s, &mut r, 1, now, &mut rng, &acks);
            exchange(&mut m, &mut r, 3, now, &mut rng, &acks);
            if now >= T0 + 60_000 {
                exchange(&mut r, &mut c, 2, now, &mut rng, &acks);
            }
            if knows.is_none() && s.knows_ack(&commit_of(&secret(1))) {
                knows = Some((now - T0 - 60_000) / 1000);
            }
        }
        eprintln!("commit copied {copied}: the sender knows after {knows:?} s, the copier {}", m.knows_ack(&commit_of(&secret(1))));
        assert!(knows.is_some());
    }
}

/// 20 000 given holds that expire later push out the honest ones.
#[test]
fn long_lived_holds_do_not_push_out_the_others_acks() {
    let mut rng = TestRng::seeded(9);
    let (mut s, mut m, mut mc, mut r, mut c) = (node(1), node(4), node(5), node(2), node(3));
    r.step(Input::SetServedTags(vec![Served { tag: dev_tag(3), client: 1 }, Served { tag: dev_tag(5), client: 5 }]), T0, &mut rng);
    for (l, client, x) in [(1, 11, &mut s), (2, 1, &mut c), (3, 13, &mut m), (4, 5, &mut mc)] {
        x.step(up(l), T0, &mut rng);
        r.step(up(l), T0, &mut rng);
        r.step(Input::SetLinkClient { link: l, client: Some(client) }, T0, &mut rng);
    }
    let mut acks = BTreeMap::new();
    let mut now = T0;
    let mut given = 0u64;
    while given < 20_400 {
        now += 500;
        for _ in 0..4 {
            let to = bundle(dev_tag(5), rand_tag(&mut rng), given as u8, 14 * 1440, &mut rng);
            r.step(Input::OracleBundle { bundle: to }, now, &mut rng);
            given += 1;
        }
        r.step(Input::Tick, now, &mut rng);
        mc.step(Input::Tick, now, &mut rng);
        exchange(&mut r, &mut mc, 4, now, &mut rng, &acks);
    }
    let took = (now - T0) / 60_000;
    let b = bundle(dev_tag(3), commit_of(&secret(1)), 1, ((now - T0) / 60_000) as u32 + 72 * 60, &mut rng);
    acks.insert(*b.bundle_id(), secret(1));
    s.step(Input::Own { bundle: b, ack_secret: Some(secret(1)) }, now, &mut rng);
    let sent = now;
    let mut knows = None;
    while knows.is_none() && now < sent + 600_000 {
        now += 500;
        for x in [&mut s, &mut r, &mut c] {
            x.step(Input::Tick, now, &mut rng);
        }
        exchange(&mut s, &mut r, 1, now, &mut rng, &acks);
        exchange(&mut r, &mut c, 2, now, &mut rng, &acks);
        if s.knows_ack(&commit_of(&secret(1))) {
            knows = Some((now - sent) / 1000);
        }
    }
    eprintln!("after {given} holds of 14 days in {took} min: the sender knows after {knows:?} s");
    assert!(knows.is_some());
}
