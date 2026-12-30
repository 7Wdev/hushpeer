//! M5b, piece S: the simulator of groups (`docs/reports/M5b-sim.md`). These tests hold the model to what
//! it stands for: the library's lookups, the router's hold, the ring of layouts §2.2 and the rules of
//! spec §1.5. The numbers of the report come from `hp-sim groups`.

use hp_crypto::test_rng::TestRng;
use hp_crypto::{postage_mint, tag, SecretBytes, TagKind};
use hp_route::{Input, Output, RouteEvent, RouteParams, Router, TagSource};
use hp_sim::groups::dht::{Net, Timing};
use hp_sim::groups::load::{places, until_found, Config as Load, Queue};
use hp_sim::groups::pass::{cut, in_arc, Again, Belief, Config, Outcome, Seen, World, S24, SLOW_2018};
use hp_sim::groups::quiet::{self, Pattern};
use hp_sim::groups::see;
use hp_sim::model::Rng as SimRng;
use hp_wire::consts::{MIX_DELAY_MAX, MIX_DELAY_MIN};
use hp_wire::{Bundle, BundleFields, BundleKind, FrameSize, Payload};
use rand_core::Rng;

/// Counted at the kernel with the real library (`spikes/dht-cost`): nodes; bytes of an announce, the
/// least with answers that come at once and the most with answers that come late; the same of a lookup.
const COUNTED: [(usize, [f64; 2], [f64; 2]); 4] = [(200, [30_473.0, 45_663.0], [24_814.0, 35_923.0]), (500, [36_495.0, 56_078.0], [32_422.0, 50_344.0]), (1_000, [42_039.0, 61_970.0], [36_245.0, 58_893.0]), (2_000, [47_656.0, 71_524.0], [44_042.0, 59_558.0])];

#[test]
fn a_lookup_costs_what_the_library_spends() {
    for (n, announce, lookup) in COUNTED {
        let net = Net::library(1, n);
        for (what, [least, most], model) in [("announce", announce, net.mean(true, false, 200, 3)[1]), ("lookup", lookup, net.mean(false, false, 200, 4)[1])] {
            println!("{n} nodes, {what}: {model:.0} B in the model, {least:.0} to {most:.0} counted");
            assert!(least * 0.95 < model && model < most, "{n} nodes, {what}: {model:.0}");
        }
    }
}

#[test]
fn an_announce_from_the_nodes_of_last_time_costs_less() {
    let net = Net::new(1, 100_000, 8, 8, 0.2);
    let (whole, again) = (net.mean(true, false, 100, 3), net.mean(true, true, 100, 3));
    assert!(again[1] * 3.0 < whole[1], "{again:?} against {whole:?}");
}

/// An anchor's hold in the model is drawn between `MIX_DELAY_MIN` and `MIX_DELAY_MAX`, all alike. The
/// router itself: a bundle comes from the internet for a neighbour, and goes on after that long.
#[test]
fn the_hold_is_the_routers() {
    const T0: u64 = 1_764_000_000_000;
    let mut rng = TestRng::seeded(7);
    let p = RouteParams::production().with_min_postage(4, 4);
    let (mut a, mut b) = (Router::new(p.clone(), T0), Router::new(p, T0));
    for (r, k) in [(&mut a, 1u8), (&mut b, 2)] {
        r.step(Input::SetSources { own: TagSource { tag_key: SecretBytes::from_array([k; 32]), device_id: [k; 16] }, duties: vec![] }, T0, &mut rng);
        r.step(Input::LinkUp { link: 1, frame: FrameSize::M, link_secret: [5; 32], uplink: false, metered: false }, T0, &mut rng);
    }
    let to_b = tag(&SecretBytes::from_array([2; 32]), TagKind::Device(&[2; 16]), T0 / 86_400_000);
    let (mut sent, mut held) = (std::collections::BTreeMap::new(), Vec::new());
    for step in 0..12_000u64 {
        let now = T0 + step * 10;
        // after 10 s, a bundle every half second: slower than the link's bucket fills
        if step >= 1_000 && step.is_multiple_of(50) && sent.len() + held.len() < 200 {
            let mut tags = [[0u8; 8]; 5];
            tags.iter_mut().skip(1).for_each(|t| rng.fill_bytes(t));
            tags[0] = to_b;
            let mut payload = [0u8; 408];
            rng.fill_bytes(&mut payload);
            let mut x = Bundle::new(BundleKind::Msg, BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: (T0 / 60_000) as u32 + 4_320, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new(payload)) }).unwrap();
            x.set_postage_nonce(postage_mint(x.bundle_id(), 4).unwrap());
            sent.insert(*x.bundle_id(), now);
            a.step(Input::OracleBundle { bundle: x }, now, &mut rng);
        }
        for a_sends in [true, false] {
            let (x, y) = if a_sends { (&mut a, &mut b) } else { (&mut b, &mut a) };
            x.step(Input::Tick, now, &mut rng);
            for o in x.step(Input::Pull { link: 1, max_frames: 64 }, now, &mut rng) {
                match o {
                    Output::Frame { plaintext, .. } => {
                        y.step(Input::Frame { link: 1, plaintext }, now, &mut rng);
                    }
                    Output::Event(RouteEvent::Transfer { bundle_id, .. }) if a_sends => held.extend(sent.remove(&bundle_id).map(|t| (now - t) as f64 / 1000.0)),
                    _ => {}
                }
            }
        }
    }
    let (lo, hi) = (MIX_DELAY_MIN.as_secs_f64(), MIX_DELAY_MAX.as_secs_f64());
    let mean = held.iter().sum::<f64>() / held.len() as f64;
    println!("the router held {} bundles {mean:.2} s on average, {:.2} to {:.2}", held.len(), held.iter().copied().fold(9.0, f64::min), held.iter().copied().fold(0.0, f64::max));
    assert!(held.len() >= 190, "{} went on", held.len());
    assert!(held.iter().all(|h| (lo - 0.02..hi + 0.05).contains(h)));
    assert!((mean - (lo + hi) / 2.0).abs() < 0.12, "{mean}");
}

#[test]
fn arcs_cover_the_ring_once() {
    let mut g = SimRng(3);
    for _ in 0..300 {
        let mut marks: Vec<u16> = (0..1 + g.below(60)).map(|_| g.next_u64() as u16).collect();
        let whole = g.f() < 0.5;
        let arc = (g.next_u64() as u16, g.next_u64() as u16);
        if !whole {
            marks.retain(|m| in_arc(arc, *m));
        }
        if marks.is_empty() {
            continue;
        }
        let start = if whole { 0 } else { arc.0 };
        marks.sort_by_key(|m| m.wrapping_sub(start));
        let n = 2 + g.below(24);
        let arcs = cut((!whole).then_some(arc), &marks, n);
        assert!(arcs.len() <= n);
        for p in 0..=u16::MAX {
            let times = arcs.iter().filter(|a| in_arc(**a, p)).count();
            assert_eq!(times, usize::from(whole || in_arc(arc, p)), "place {p} of {arc:?} (whole: {whole}) in {arcs:?}");
        }
    }
}

fn run(c: &Config, seeds: std::ops::Range<u64>) -> Vec<Outcome> {
    seeds.map(|s| World::new(c.clone(), s).measure()).collect()
}

/// Devices that disagree on who is on, and 1 in 10 wrong: nobody who is on is left out while every
/// lookup finds what it looks for.
#[test]
fn everybody_who_is_on_gets_it() {
    for (members, contacts, stamp) in [(5, 0.0, S24), (30, 0.0, SLOW_2018), (30, 2.0, S24), (250, 0.0, S24), (250, 4.0, SLOW_2018)] {
        let mut c = Config::new(members, contacts, stamp);
        c.dht.miss = 0.0;
        for (s, o) in run(&c, 0..12).iter().enumerate() {
            assert_eq!(o.missed(), 0, "{members} members, {contacts} contacts, seed {s}");
            assert!(o.got.iter().zip(&o.on).all(|(g, on)| *on || g.is_none()), "somebody who is off has it");
        }
    }
}

/// Rule 7: a device's bundles go to its one anchor for the group and nowhere else, and what is for a
/// member comes to that member's relays only.
#[test]
fn a_device_goes_to_its_own_anchor_only() {
    let mut w = World::new(Config::new(250, 4.0, S24), 5);
    let o = w.message(0);
    let mut out = 0;
    for (_, relay, s) in &o.seen {
        match *s {
            Seen::Out { client, .. } => {
                out += 1;
                assert_eq!(*relay, w.anchors[client][0]);
            }
            Seen::In { tag } => assert!(w.anchors[tag].contains(relay)),
            Seen::Lookup { .. } => {}
        }
    }
    assert_eq!(out as u32, o.stamps.iter().sum::<u32>(), "one stamp for each bundle");
}

/// Up to 24 devices the writer serves everybody, and nobody else makes a stamp.
#[test]
fn a_small_group_is_served_by_the_writer() {
    for o in run(&Config::new(12, 0.0, S24), 0..10) {
        assert_eq!(o.stamps[0], 23);
        assert!(o.stamps[1..].iter().all(|s| *s == 0));
    }
}

/// 3 in 40 lookups find nothing. A copy without an arc isn't sent again by anybody, so somebody lacks the
/// message, unless the own anchor asks again.
#[test]
fn a_lookup_that_finds_nothing_costs_somebody_the_message() {
    let lacks = |again| {
        let mut c = Config::new(250, 0.0, S24);
        c.again = again;
        let r = run(&c, 0..10);
        r.iter().map(Outcome::missed).sum::<usize>() as f64 / r.iter().map(Outcome::live).sum::<usize>() as f64
    };
    let (never, again) = (lacks(Again::Never), lacks(Again::After(1.0)));
    assert!((0.03..0.10).contains(&never), "{never}");
    assert!(again < 0.005, "{again}");
}

/// By the rule for who is on, the writer of a quiet group knows nobody, and serves all by itself.
#[test]
fn in_a_quiet_group_nobody_is_believed_to_be_on() {
    let mut c = Config::new(250, 0.0, S24);
    c.belief = Belief::Signs(0);
    let o = World::new(c.clone(), 1).measure();
    assert_eq!(o.believed, 0);
    assert_eq!(o.stamps[0], 499);
    c.guess = true;
    assert!(World::new(c, 1).measure().stamps[0] < 200);
}

/// After one message everybody believes one device to be on. The ring can't be cut by it alone.
#[test]
fn with_one_believed_on_nobody_is_left_out() {
    let mut c = Config::new(250, 0.0, S24);
    c.belief = Belief::Signs(0);
    c.dht.miss = 0.0;
    let mut w = World::new(c, 1);
    let on = w.message(0).on;
    let second = (1..500).find(|&d| on[d]).expect("somebody is on");
    let o = w.message(second);
    assert_eq!((o.believed, o.missed()), (1, 0));
}

#[test]
fn the_same_seed_gives_the_same_run() {
    let c = Config::new(30, 2.0, S24);
    let (a, b, other) = (World::new(c.clone(), 4).measure(), World::new(c.clone(), 4).measure(), World::new(c, 5).measure());
    assert_eq!((&a.got, &a.stamps, &a.seen), (&b.got, &b.stamps, &b.seen));
    assert_ne!(a.got, other.got);
}

#[test]
fn members_who_do_nothing_are_noticed_only_if_they_dont_lie() {
    let mut c = Config::new(250, 4.0, S24);
    c.again = Again::After(1.0);
    c.bad_contact = true;
    let honest: usize = run(&c, 0..8).iter().map(Outcome::missed).sum();
    c.liar = true;
    let liar: usize = run(&c, 0..8).iter().map(Outcome::missed).sum();
    assert!(honest < 10 && liar > 100, "{honest} and {liar}");
}

/// Two members' tags at one relay stand out by the time after a day with 20 messages, and strangers' don't.
#[test]
fn the_time_ties_two_members_together() {
    let mut c = Config::new(30, 2.0, S24);
    c.again = Again::After(1.0);
    c.relays = 50;
    let t = see::by_time(&see::day(&c, 1, 20).1, 1);
    assert!(t.pairs > 50 && t.found * 10 > t.pairs * 9 && t.wrong == 0, "{t:?}");
}

#[test]
fn an_anchor_that_keeps_room_has_a_place_for_every_new_tag() {
    for (relay_of, groups) in [(10, 20), (20, 20), (10, 50)] {
        let p = places(Load { devices: 4_000, relay_of, groups, room: true }, 1);
        assert_eq!((p.no_place, p.unfound), (0.0, 0));
        assert_eq!(p.anchors[0], 0, "1 in {relay_of}, {groups} groups: somebody has no anchor");
    }
    let p = places(Load { devices: 4_000, relay_of: 20, groups: 20, room: false }, 1);
    assert!(p.no_place > 0.5, "{}", p.no_place);
}

#[test]
fn new_tags_are_found_sooner_with_16_at_once() {
    let (one, _) = until_found(Queue::OneByOne, 1_900, 64, 0.0, &Timing::REAL, 1);
    let (many, open) = until_found(Queue::AtOnce(16), 1_900, 64, 0.0, &Timing::REAL, 1);
    assert!(one > 150.0 && many < 40.0 && open == 16, "{one} s and {many} s");
}

#[test]
fn heads_that_both_sides_answer_close_the_gap_sooner() {
    let c = quiet::Config { devices: 500, pattern: Pattern::Always, lack: 0.05, bad: 0.0, both: false, every_h: 6.0, aim: 0.0 };
    let late = |c| {
        let v: Vec<f64> = (0..20).flat_map(|s| quiet::run(c, s)).collect();
        v.iter().filter(|h| **h > 6.0).count() as f64 / v.len() as f64
    };
    let (as_is, cured) = (late(c), late(quiet::Config { both: true, aim: 0.8, ..c }));
    assert!(as_is > 0.3 && cured < 0.03, "{as_is} and {cured}");
}
