//! The owner's mailbox choice (M5a §5.2, ALGORITHMS §10).

use hp_identity::mailbox::{choose, chooser, plan, score, Candidate, Presence, SlotPlan, RING_HOURS};

const NOW: u64 = 500_000;

fn seen_hours(hours: impl IntoIterator<Item = u64>, unmetered: bool) -> Presence {
    let mut p = Presence::new(NOW - RING_HOURS);
    for h in hours {
        p.seen(h, unmetered);
    }
    p.advance(NOW);
    p
}

fn id(b: u8) -> [u8; 32] {
    [b; 32]
}

#[test]
fn rings_shift_and_forget_after_fourteen_days() {
    let mut p = Presence::new(NOW);
    p.seen(NOW, true);
    p.met(NOW);
    assert_eq!(p.uptime(), 1000 / RING_HOURS as i64);
    assert_eq!(p.internet(), 1000);
    p.advance(NOW + 12 * 24);
    assert!(p.meet() > 0, "12 days later the encounter is still counted");
    p.advance(NOW + RING_HOURS - 1);
    assert!(p.uptime() > 0, "13 days 23 h later the hour is still in the ring");
    p.advance(NOW + RING_HOURS);
    assert_eq!((p.uptime(), p.meet(), p.internet()), (0, 0, 0), "14 days later it is gone");
    p.seen(NOW, false);
    assert_eq!(p.uptime(), 0, "an hour older than the ring is ignored");
}

#[test]
fn the_terms_match_algorithms_10() {
    // Seen every hour, half of them unmetered; met 20 times.
    let mut p = Presence::new(NOW);
    for h in NOW - RING_HOURS + 1..=NOW {
        p.seen(h, h % 2 == 0);
    }
    for _ in 0..20 {
        p.met(NOW);
    }
    assert_eq!(p.uptime(), 1000);
    assert_eq!(p.internet(), 500);
    assert_eq!(p.meet(), 1000, "min(1, encounters / 14)");
    assert_eq!(score(&p, &[]), 500 * 1000 + 300 * 1000 + 200 * 500);
    assert_eq!(score(&p, &[&p]), 500 * 1000 + 300 * 1000 + 200 * 500 - 300 * 1000, "same cluster as a chosen one");
}

#[test]
fn merge_is_order_free_and_idempotent() {
    let mut a = seen_hours([NOW - 5, NOW - 100], true);
    a.met(NOW - 30);
    let mut b = Presence::new(NOW - 40);
    b.seen(NOW - 41, false);
    b.met(NOW - 60);
    b.met(NOW - 60);
    let mut c = Presence::new(NOW - 10);
    c.seen(NOW - 10, false);

    let mut x = a.clone();
    x.merge(&b);
    x.merge(&c);
    let mut y = c.clone();
    y.merge(&a);
    y.merge(&b);
    let mut z = b.clone();
    z.merge(&c);
    z.merge(&a);
    assert_eq!(x, y);
    assert_eq!(x, z);
    let mut again = x.clone();
    again.merge(&a);
    again.merge(&x);
    assert_eq!(again, x);
    assert_eq!(x.ring_hour, NOW);
    assert_eq!(x.uptime(), 4 * 1000 / RING_HOURS as i64);
}

#[test]
fn the_pick_spreads_over_clusters_and_is_capped() {
    // Five contacts seen in the same evening hours (one circle), two in morning hours.
    let evening: Vec<u64> = (0..14).flat_map(|d| (18..23).map(move |h| NOW - RING_HOURS + d * 24 + h)).collect();
    let morning: Vec<u64> = (0..14).flat_map(|d| (7..10).map(move |h| NOW - RING_HOURS + d * 24 + h)).collect();
    let mut cands: Vec<Candidate> = (1..=5).map(|i| Candidate { account_id: id(i), presence: seen_hours(evening.clone(), false) }).collect();
    cands.push(Candidate { account_id: id(9), presence: seen_hours(morning.clone(), false) });
    cands.push(Candidate { account_id: id(8), presence: seen_hours(morning.iter().copied().step_by(2), false) });
    let picked = choose(&cands);
    assert_eq!(picked.len(), 5);
    assert_eq!(picked[0], id(1), "best uptime, lowest account_id on the tie");
    assert_eq!(picked[1], id(9), "the other circle comes before a second evening contact");
    assert_eq!(picked, vec![id(1), id(9), id(8), id(2), id(3)], "a contact seen in half the morning hours is not in that cluster");

    // Same input, same pick, whatever the input order.
    let mut rev = cands.clone();
    rev.reverse();
    assert_eq!(choose(&rev), picked);
    assert!(choose(&[]).is_empty());
}

#[test]
fn kept_mailboxes_keep_their_slots() {
    let current = [(0, id(1)), (1, id(2)), (3, id(4))];
    let p = plan(&current, &[id(4), id(5), id(1), id(6)]);
    // the released slot 1 is free at once (its key is held and listened on elsewhere, §5.2)
    assert_eq!(p, SlotPlan { ask: vec![(1, id(5)), (2, id(6))], release: vec![(1, id(2))] });
    assert_eq!(plan(&current, &[id(1), id(2), id(4)]), SlotPlan::default(), "no change sends nothing");
    let p = plan(&[], &[id(1), id(2), id(3), id(4), id(5)]);
    assert_eq!(p.ask.iter().map(|a| a.0).collect::<Vec<_>>(), vec![0, 1, 2, 3, 4]);
}

#[test]
fn the_lowest_recent_device_chooses() {
    let h = 3_600_000;
    let seen = [([3; 16], 30 * h), ([1; 16], 5 * h), ([2; 16], 29 * h)];
    assert_eq!(chooser(&seen, 30 * h), Some([2; 16]), "device 1 has not seen the newest op in 24 h");
    assert_eq!(chooser(&[], 30 * h), None);
}

/// A small fixed generator, so the test needs no RNG crate and runs the same everywhere.
struct Lcg(u64);
impl Lcg {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
        self.0 >> 33
    }
    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
    fn shuffle<T>(&mut self, v: &mut [T]) {
        for i in (1..v.len()).rev() {
            let j = self.below(i as u64 + 1) as usize;
            v.swap(i, j);
        }
    }
}

#[derive(Clone, Copy)]
enum Ev {
    Seen(u64, bool),
    Met(u64),
}

fn apply(p: &mut Presence, e: Ev) {
    match e {
        Ev::Seen(h, u) => p.seen(h, u),
        Ev::Met(h) => p.met(h),
    }
}

/// Orch (2026-12-16): two devices of one account, fed the same presence data in different orders,
/// choose the same mailboxes. That is what makes the chooser rule (§5.2) safe: whichever device
/// chooses, the pick is the same.
#[test]
fn two_own_devices_fed_the_same_presence_in_any_order_choose_the_same_mailboxes() {
    const CONTACTS: u8 = 9;
    for seed in 1..=20u64 {
        let mut g = Lcg(seed);
        // what each own device saw of each contact; some hours are seen by both
        let mut seen_by: [Vec<Vec<Ev>>; 2] = [Vec::new(), Vec::new()];
        for _ in 0..CONTACTS {
            let mut evs = Vec::new();
            let n = 20 + g.below(200);
            let base = NOW - g.below(RING_HOURS);
            for _ in 0..n {
                let h = base.saturating_sub(g.below(RING_HOURS)).max(NOW - RING_HOURS - 50);
                evs.push(if g.below(4) == 0 { Ev::Met(h) } else { Ev::Seen(h, g.below(3) == 0) });
            }
            let mut a = Vec::new();
            let mut b = Vec::new();
            for e in evs {
                match g.below(3) {
                    0 => a.push(e),
                    1 => b.push(e),
                    _ => {
                        a.push(e);
                        b.push(e);
                    }
                }
            }
            seen_by[0].push(a);
            seen_by[1].push(b);
        }
        // each device builds its own rings in its own order, and sends snapshots as sync ops
        let mut own: [Vec<Presence>; 2] = [Vec::new(), Vec::new()];
        let mut snaps: [Vec<Vec<Presence>>; 2] = [Vec::new(), Vec::new()];
        for (d, lists) in seen_by.iter().enumerate() {
            for list in lists {
                let mut evs = list.clone();
                g.shuffle(&mut evs);
                let mut p = Presence::new(NOW - RING_HOURS);
                let mut s = Vec::new();
                for (i, e) in evs.into_iter().enumerate() {
                    apply(&mut p, e);
                    if i % 37 == 0 {
                        s.push(p.clone());
                    }
                }
                p.advance(NOW);
                s.push(p.clone());
                own[d].push(p);
                snaps[d].push(s);
            }
        }
        // each device merges the other's snapshots, out of order and some twice
        let mut picks = Vec::new();
        for (d, mine) in own.iter().enumerate() {
            let theirs = &snaps[1 - d];
            let mut cands = Vec::new();
            for (c, base) in mine.iter().enumerate() {
                let mut p = base.clone();
                let mut s = theirs[c].clone();
                g.shuffle(&mut s);
                let dup = s[g.below(s.len() as u64) as usize].clone();
                s.push(dup);
                for x in &s {
                    p.merge(x);
                }
                p.advance(NOW);
                cands.push(Candidate { account_id: id(c as u8 + 1), presence: p });
            }
            g.shuffle(&mut cands);
            picks.push((choose(&cands), cands));
        }
        let (pa, ca) = &picks[0];
        let (pb, cb) = &picks[1];
        assert_eq!(pa.len(), 5, "seed {seed}");
        assert_eq!(pa, pb, "seed {seed}: both devices pick the same mailboxes, in the same order");
        for c in ca {
            let other = cb.iter().find(|x| x.account_id == c.account_id).unwrap();
            assert_eq!(c.presence, other.presence, "seed {seed}: the merged rings are equal");
        }
    }
}

/// Stand-in's review of step 5: a ring from another own device whose clock ran fast is ignored,
/// and one stored under such a clock starts again empty.
#[test]
fn a_ring_ahead_of_the_clock_is_ignored_or_starts_again() {
    use hp_identity::mailbox::Presence;
    let h = 500_000;
    let mut mine = Presence::new(h);
    mine.seen(h, true);
    let mut fast = Presence::new(h + 24 * 365);
    fast.seen(h + 24 * 365, true);
    assert!(!mine.merge_received(&fast, h), "a ring a year ahead is not merged");
    assert_eq!(mine.uptime(), 1000 / 336, "mine is unchanged");
    let mut near = Presence::new(h + 1);
    near.seen(h + 1, false);
    assert!(mine.merge_received(&near, h), "one hour ahead is within the skew");
    let mut stale = fast.clone();
    stale.at(h + 2);
    stale.seen(h + 2, true);
    assert_eq!(stale.uptime(), 1000 / 336, "a ring ahead of the clock starts again with only this hour");
}
