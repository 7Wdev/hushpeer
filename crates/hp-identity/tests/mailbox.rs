//! The owner's mailbox choice (M5a §5.2, ALGORITHMS §10).

use hp_identity::mailbox::{choose, chooser, plan, plan_held, score, Candidate, Presence, SlotPlan, RING_HOURS};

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
    // the released slot 1 keeps its row and key for listening, so it is not handed out
    assert_eq!(p, SlotPlan { ask: vec![(2, id(5)), (4, id(6))], release: vec![(1, id(2))] });
    // a slot released earlier and still listened on is not handed out either
    let p = plan_held(&current, &[2], &[id(4), id(5), id(1), id(6)]);
    assert_eq!(p, SlotPlan { ask: vec![(4, id(5))], release: vec![(1, id(2))] }, "no free slot left for the second");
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
