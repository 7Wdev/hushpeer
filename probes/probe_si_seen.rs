
// ---- Stand-in's probe, step 6a
/// A battery runs flat and the clock starts a year back: SPK 2 is made under it, dated before
/// SPK 1, so contacts keep using SPK 1, which gets its full grace once the clock is right. Every
/// setup that named SPK 1 must stay known as long as SPK 1 opens setups (M1b C3).
#[test]
fn si_a_seen_setup_stays_while_its_prekey_still_opens_after_a_slow_clock() {
    let mut a = Node::new("si-seen-slow", 451);
    a.store.conn().execute("INSERT INTO seen_setup (setup_id, until_ms) VALUES (?1, 0)", [&[1u8; 16][..]]).unwrap();
    assert!(account::spk_tick(&mut a.store, &a.account, T0 - 365 * DAY, &mut a.rng).unwrap().is_some(), "rotated under the slow clock");
    let now = T0 + DAY;
    account::spk_tick(&mut a.store, &a.account, now, &mut a.rng).unwrap();
    assert!(account::own_spk_secret(&a.store, 1).unwrap().is_some(), "SPK 1 still opens setups");
    assert_eq!(seen(&a), vec![1], "but the setup that named it is forgotten: a replay would open again");
}
