//! Stand-in's probes for `claude/upkeep`: a clock that ran slow, and a link that expires while
//! someone is still joining through it.
mod common;
use common::*;
use hp_identity::account;

const DAY: u64 = 86_400_000;

#[test]
fn v1_a_slow_clock_does_not_delete_the_prekey_contacts_use() {
    let mut a = Node::new("v1", 501);
    let first: u32 = a.store.conn().query_row("SELECT max(spk_id) FROM own_spk", [], |r| r.get(0)).unwrap();
    // the device starts with an empty battery: its clock is a year behind. The prekey made now is
    // dated before `first`, so every contact ignores its record (M1a §5.4, step 6)
    account::spk_tick(&mut a.store, &a.account, T0 - 365 * DAY, &mut a.rng).unwrap();
    // a minute later the clock is right
    account::spk_tick(&mut a.store, &a.account, T0 + DAY, &mut a.rng).unwrap();
    assert!(account::own_spk_secret(&a.store, first).unwrap().is_some(), "the prekey every contact still uses is gone after a minute");
}
