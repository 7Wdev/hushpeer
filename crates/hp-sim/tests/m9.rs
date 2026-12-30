//! M5a §9.2 M9 (a measurement, not a gate): the counters of a short run are consistent. The
//! measurement itself is `hp-sim m9` (see `docs/reports/M5a-step8-mailbox.md`).

use hp_sim::sim::{Config, Sim};

#[test]
fn m9_counters_are_consistent_on_a_short_run() {
    let mut c = Config::m9(1, 50, 2, 300);
    c.steps = 540;
    c.gen_until = 270;
    let m = Sim::new(c).run().m9;
    for l in m.lines() {
        println!("{l}");
    }
    assert!(m.receipts > 0, "mailboxes received bundles of their owners");
    assert_eq!(m.every, (m.receipts, m.first_hand), "the every-bundle guesser guesses each receipt");
    for (n, ok) in [m.first_four, m.first_one, m.within_30s, m.fresh_expiry] {
        assert!(ok <= n && n <= m.receipts && ok <= m.first_hand);
    }
    assert!(m.first_one.0 <= m.first_four.0, "the first bundle is among the first four");
    assert!(m.first_hand_dm <= m.first_hand);
    // within two hours every bundle is at most 2 h old: the expiry guesser names it unless its
    // jitter (up to `MBOX_EXPIRY_JITTER`, 6 h) took it past the 6 h window
    assert!(m.fresh_expiry.0 > m.receipts / 2, "most young bundles look fresh: {:?} of {}", m.fresh_expiry, m.receipts);
    assert!(m.q_pairs_got_later <= m.q_pairs && m.q_pairs_undelivered <= m.q_pairs);
    // HLD §9.1: the header's hop count doesn't name the author. It always sends the start value, and most
    // of what a relay hands on shows the same
    let start = hp_wire::consts::BUNDLE_HOPS_INITIAL;
    let top = |cells: &std::collections::BTreeMap<(u8, u8), (u64, u64)>| cells.iter().filter(|(k, _)| k.0 == start).fold((0, 0), |a, (_, c)| (a.0 + c.0, a.1 + c.1));
    for cells in [&m.head_mailbox, &m.head_any] {
        let (n, ok) = cells.values().fold((0, 0), |a, c| (a.0 + c.0, a.1 + c.1));
        let t = top(cells);
        assert!(ok > 0 && t.1 == ok, "the author sent another value: {} of {ok}", t.1);
        assert!(t.0 * 10 > n * 7, "{} of {n} show the start", t.0);
    }
    // worked out beside the run, counting each time would name it for certain
    let old: Vec<_> = m.rules_any.iter().filter(|(k, _)| **k == (0, start - 1)).map(|(_, c)| *c).collect();
    assert!(old.len() == 1 && old[0].0 == old[0].1, "control: {old:?}");
    assert!(m.rules_used.iter().all(|u| *u < 32), "no rule stops a copy, so none changes the run: {:?}", m.rules_used);
}

#[test]
fn without_m5a_the_m9_counters_stay_zero() {
    let mut c = Config::m9(1, 40, 2, 100);
    c.m5a = false;
    c.steps = 180;
    c.gen_until = 90;
    let m = Sim::new(c).run().m9;
    assert_eq!(m.receipts, 0);
    assert_eq!(m.q_advertised + m.q_accepted_only + m.q_neither, 0);
}
