//! Mailbox duty and the owner's mailbox choice over the store (M5a §5.1, §5.2, §5.4, §5.6, step
//! 6d): the rules `mailbox_store` keeps for the engine's duty driver, with M4 (the choice matches
//! ALGORITHMS §10 and replaces an unreachable mailbox) and M5 (a blocked owner's duty ends and its
//! bucket is deleted).

mod common;

use std::collections::BTreeSet;

use common::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::account;
use hp_identity::mailbox_store::{self, AnswerOutcome, AskOutcome, ChoiceMemory};
use hp_identity::syncrepair::{RepairMemory, SyncHashKey};
use hp_identity::syncstore::{self, Effect, OwnDevices};
use hp_store::sql::params;
use hp_store::{BucketKind, PutPolicy};
use hp_wire::consts::{MAILBOXES_MAX, MAILBOX_QUOTA_PER_OWNER};
use hp_wire::sync::{MailboxAnswer, MailboxAsk, MailboxRelease, OpId, SyncBody, SyncOp};
use hp_wire::devrecord::MailboxDuty;
use hp_wire::SecretKey32;

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;
type Acc = [u8; 32];
/// `(hour, account, unmetered)`.
type Seen = (u64, Acc, bool);

/// One device of one account, with its sync hash key and own devices.
struct Me {
    n: Node,
    hk: SyncHashKey,
    own: OwnDevices,
}

fn me(name: &str, seed: u64) -> Me {
    let n = Node::new(name, seed);
    let hk = syncstore::hash_key(&n.store).unwrap().unwrap();
    let own = OwnDevices::load(&n.store, &n.account).unwrap();
    Me { n, hk, own }
}

/// Adds final contacts `ids`, all with one address key set (the store does not check it against
/// the account id).
fn add_contacts(m: &mut Me, ids: &[Acc]) {
    let name = m.n.dir.file_name().unwrap().to_string_lossy().into_owned();
    let other = Node::new(&format!("{name}-other"), 7);
    let set = account::own_aks(&other.store, &other.account).unwrap();
    for id in ids {
        account::add_contact(&mut m.n.store, id, "C", &set, T0, &mut m.n.rng).unwrap();
    }
}

fn acc(b: u8) -> Acc {
    [b; 32]
}

fn key(b: u8) -> SecretKey32 {
    SecretKey32::from_bytes([b; 32])
}

fn ask(slot: u8, k: u8, quota: u64) -> MailboxAsk {
    MailboxAsk { slot, key: key(k), quota }
}

fn on_ask(m: &mut Me, owner: &Acc, a: &MailboxAsk, sent: u64, cap: u64, now: u64) -> AskOutcome {
    mailbox_store::on_ask(&mut m.n.store, &m.hk, &m.own, owner, a, sent, cap, now, &mut m.n.rng).unwrap()
}

fn accept(slot: u8) -> AskOutcome {
    AskOutcome::Answer(MailboxAnswer { slot, accept: true })
}

fn full(slot: u8) -> AskOutcome {
    AskOutcome::Answer(MailboxAnswer { slot, accept: false })
}

fn lww_rows(m: &Me) -> i64 {
    m.n.store.conn().query_row("SELECT count(*) FROM sync_lww", [], |r| r.get(0)).unwrap()
}

fn clock(m: &Me) -> u64 {
    syncstore::clock(m.n.store.conn()).unwrap().counter()
}

/// Puts one item of `len` bytes, expiring at `expires`, in `owner`'s mailbox bucket.
fn put_item(m: &mut Me, owner: &Acc, id: u8, len: usize, now: u64, expires: u64) {
    let r = m.n.store.relay();
    let b = r.ensure_bucket(BucketKind::Mailbox, owner, MAILBOX_QUOTA_PER_OWNER).unwrap();
    r.put(b, &[id; 16], 0, now, expires, &vec![0u8; len], PutPolicy::Reject).unwrap();
}

// ===================================================================================== mailbox side

#[test]
fn the_total_cap_is_the_platform_cap_and_never_more_than_a_tenth_of_free_disk() {
    assert_eq!(mailbox_store::total_cap(1000, 50_000), 1000);
    assert_eq!(mailbox_store::total_cap(1000, 5_000), 500);
    assert_eq!(mailbox_store::total_cap(1000, 0), 0);
    assert_eq!(mailbox_store::total_cap(u64::MAX, u64::MAX), u64::MAX / 10, "no overflow");
}

#[test]
fn only_a_final_contact_that_is_not_blocked_is_served() {
    let mut m = me("mbs-who", 100);
    let (c, p, b, stranger) = (acc(0xC1), acc(0xC2), acc(0xC3), acc(0xC4));
    add_contacts(&mut m, &[c, p, b]);
    m.n.store.conn().execute("UPDATE contact SET provisional = 1 WHERE account_id = ?1", [&p[..]]).unwrap();
    account::block(&mut m.n.store, &b, 1, T0).unwrap();
    let own = m.own.account;
    let cap = u64::MAX;
    for who in [p, b, stranger, own] {
        assert_eq!(on_ask(&mut m, &who, &ask(0, 1, 1), T0, cap, T0 + 1), AskOutcome::Ignored);
    }
    assert!(mailbox_store::duties(&m.n.store).unwrap().is_empty());
    assert_eq!(on_ask(&mut m, &c, &ask(0, 1, 1), T0, cap, T0 + 1), accept(0));
    assert_eq!(mailbox_store::duties(&m.n.store).unwrap().len(), 1);
}

#[test]
fn an_ask_is_accepted_with_the_quota_clamped_and_stored_as_a_duty_op() {
    let mut m = me("mbs-accept", 110);
    let c = acc(0xC1);
    add_contacts(&mut m, &[c]);
    let rows = lww_rows(&m);
    assert_eq!(on_ask(&mut m, &c, &ask(3, 9, 10 * MAILBOX_QUOTA_PER_OWNER), T0 + 5 * DAY, u64::MAX, T0 + DAY), accept(3));
    let d = mailbox_store::duties(&m.n.store).unwrap();
    assert_eq!(d.len(), 1);
    assert_eq!((d[0].owner, d[0].slot, d[0].serving, d[0].quota), (c, 3, true, MAILBOX_QUOTA_PER_OWNER));
    assert_eq!(d[0].key.expose_secret(), &[9; 32]);
    assert_eq!(d[0].last_owner_seen_ms, T0 + DAY);
    assert_eq!(lww_rows(&m), rows + 1, "a MailboxDuty row in sync_lww");
    let row = mailbox_store::duty_row(m.n.store.conn(), m.n.store.sealer(), &c).unwrap().unwrap();
    assert_eq!(row.accepted_ms, T0 + DAY, "a sent time ahead of the clock counts as now");
    // the key is sealed in the column
    let sealed: Vec<u8> = m.n.store.conn().query_row("SELECT key_sealed FROM mailbox_duty WHERE owner = ?1", [&c[..]], |r| r.get(0)).unwrap();
    assert!(!sealed.windows(32).any(|w| w == [9; 32]));
}

/// Orch Q-6d-2: the duty row keeps the quota the owner asked for, clamped to
/// `MAILBOX_QUOTA_PER_OWNER`, so each serving device keeps `min(asked, MAILBOX_QUOTA_PER_OWNER)`;
/// a newer ask from the same owner changes it.
#[test]
fn the_duty_keeps_the_asked_quota_clamped_and_a_newer_ask_changes_it() {
    let mut m = me("mbs-quota", 115);
    let (c, d) = (acc(0xC1), acc(0xC2));
    add_contacts(&mut m, &[c, d]);
    assert_eq!(on_ask(&mut m, &c, &ask(0, 1, 10 << 20), T0, u64::MAX, T0), accept(0));
    assert_eq!(on_ask(&mut m, &d, &ask(1, 2, 10 * MAILBOX_QUOTA_PER_OWNER), T0, u64::MAX, T0), accept(1));
    let q = |m: &Me, o: &Acc| mailbox_store::duties(&m.n.store).unwrap().into_iter().find(|x| x.owner == *o).unwrap().quota;
    assert_eq!(q(&m, &c), 10 << 20, "a smaller ask is kept");
    assert_eq!(q(&m, &d), MAILBOX_QUOTA_PER_OWNER, "a larger ask is clamped");
    assert_eq!(on_ask(&mut m, &c, &ask(0, 1, 20 << 20), T0 + HOUR, u64::MAX, T0 + HOUR), accept(0));
    assert_eq!(q(&m, &c), 20 << 20, "a newer ask with the same slot and key changes the quota");
    assert_eq!(on_ask(&mut m, &c, &ask(0, 1, 5 << 20), T0, u64::MAX, T0 + 2 * HOUR), AskOutcome::Ignored);
    assert_eq!(q(&m, &c), 20 << 20, "an older ask does not");
}

#[test]
fn at_the_cap_a_new_owner_is_refused_and_a_served_one_keeps_its_place() {
    let mut m = me("mbs-cap", 120);
    let (c, d) = (acc(0xC1), acc(0xD1));
    add_contacts(&mut m, &[c, d]);
    assert_eq!(on_ask(&mut m, &c, &ask(0, 1, 1), T0, u64::MAX, T0), accept(0));
    put_item(&mut m, &c, 1, 1000, T0, T0 + 30 * DAY);
    let used = m.n.store.relay().kind_used(BucketKind::Mailbox).unwrap();
    // 10 % of the free disk is the cap
    let cap = mailbox_store::total_cap(u64::MAX, used * 10);
    assert_eq!(cap, used);
    assert_eq!(on_ask(&mut m, &d, &ask(1, 2, 1), T0 + 1, cap, T0 + 1), full(1));
    assert_eq!(mailbox_store::duties(&m.n.store).unwrap().len(), 1);
    // c asks again with a new key: accepted, at the cap all the same
    assert_eq!(on_ask(&mut m, &c, &ask(4, 3, 1), T0 + 2, cap, T0 + 2), accept(4));
    let ds = mailbox_store::duties(&m.n.store).unwrap();
    assert_eq!((ds[0].slot, *ds[0].key.expose_secret()), (4, [3; 32]));
    // below the cap again, d is taken
    let cap = mailbox_store::total_cap(u64::MAX, used * 10 + 10);
    assert_eq!(on_ask(&mut m, &d, &ask(1, 2, 1), T0 + 3, cap, T0 + 3), accept(1));
}

#[test]
fn an_older_ask_changes_nothing_and_the_same_ask_again_makes_no_op() {
    let mut m = me("mbs-order", 130);
    let c = acc(0xC1);
    add_contacts(&mut m, &[c]);
    assert_eq!(on_ask(&mut m, &c, &ask(0, 1, 1), T0 + 100, u64::MAX, T0 + 200), accept(0));
    let at = clock(&m);
    assert_eq!(on_ask(&mut m, &c, &ask(2, 2, 1), T0 + 50, u64::MAX, T0 + 300), AskOutcome::Ignored);
    assert_eq!(on_ask(&mut m, &c, &ask(0, 1, 1), T0 + 150, u64::MAX, T0 + 300), accept(0));
    assert_eq!(clock(&m), at, "no op made");
    let d = mailbox_store::duties(&m.n.store).unwrap();
    assert_eq!((d[0].slot, *d[0].key.expose_secret()), (0, [1; 32]));
    // a newer ask moves the slot and the key
    assert_eq!(on_ask(&mut m, &c, &ask(2, 2, 1), T0 + 250, u64::MAX, T0 + 300), accept(2));
    let d = mailbox_store::duties(&m.n.store).unwrap();
    assert_eq!((d[0].slot, *d[0].key.expose_secret()), (2, [2; 32]));
}

#[test]
fn a_release_for_the_held_slot_stops_the_duty_and_a_new_ask_takes_it_up() {
    let mut m = me("mbs-release", 140);
    let c = acc(0xC1);
    add_contacts(&mut m, &[c]);
    on_ask(&mut m, &c, &ask(1, 1, 1), T0, u64::MAX, T0);
    assert!(!mailbox_store::on_release(&mut m.n.store, &m.hk, &m.own, &c, &MailboxRelease { slot: 2 }, T0 + 1, T0 + 1, &mut m.n.rng).unwrap());
    assert!(mailbox_store::duties(&m.n.store).unwrap()[0].serving);
    assert!(mailbox_store::on_release(&mut m.n.store, &m.hk, &m.own, &c, &MailboxRelease { slot: 1 }, T0 + 2, T0 + 2, &mut m.n.rng).unwrap());
    assert!(!mailbox_store::duties(&m.n.store).unwrap()[0].serving, "released, kept until its bucket is empty");
    assert!(!mailbox_store::on_release(&mut m.n.store, &m.hk, &m.own, &c, &MailboxRelease { slot: 1 }, T0 + 3, T0 + 3, &mut m.n.rng).unwrap());
    // even at the cap: a released owner is a new one
    assert_eq!(on_ask(&mut m, &c, &ask(1, 2, 1), T0 + 4, 0, T0 + 4), full(1));
    assert_eq!(on_ask(&mut m, &c, &ask(1, 2, 1), T0 + 4, u64::MAX, T0 + 4), accept(1));
    assert!(mailbox_store::duties(&m.n.store).unwrap()[0].serving);
}

/// A release that arrives after a newer ask (sent before it: a bundle that waited in a mailbox)
/// leaves the newer duty alone, and so does one of the same ms: a duty kept for nothing costs a
/// little space, one ended by mistake loses the owner's bundles. One sent after the ask ends it.
#[test]
fn a_late_release_does_not_end_a_newer_duty() {
    let c = acc(0xC1);
    // (the release's sent_ms, whether it ends the duty of the ask sent at T0 + 200)
    for (i, (sent, ends)) in [(T0 + 100, false), (T0 + 199, false), (T0 + 200, false), (T0 + 201, true), (T0 + 9 * DAY, true)].into_iter().enumerate() {
        let mut m = me(&format!("mbs-late-{i}"), 170 + i as u64);
        add_contacts(&mut m, &[c]);
        assert_eq!(on_ask(&mut m, &c, &ask(1, 1, 1), T0, u64::MAX, T0), accept(1));
        assert_eq!(on_ask(&mut m, &c, &ask(1, 2, 1), T0 + 200, u64::MAX, T0 + 300), accept(1));
        let at = clock(&m);
        assert_eq!(mailbox_store::on_release(&mut m.n.store, &m.hk, &m.own, &c, &MailboxRelease { slot: 1 }, sent, T0 + 400, &mut m.n.rng).unwrap(), ends, "sent at {sent}");
        assert_eq!(mailbox_store::duties(&m.n.store).unwrap()[0].serving, !ends);
        assert_eq!(clock(&m) != at, ends, "an op only for a release that counts");
    }
}

/// The owner's clock ahead of the mailbox's: the ask counts as sent when it arrived, and so does
/// a release sent after it, which still ends the duty.
#[test]
fn a_release_from_an_owner_whose_clock_is_ahead_still_counts() {
    let mut m = me("mbs-ahead", 180);
    let c = acc(0xC1);
    add_contacts(&mut m, &[c]);
    on_ask(&mut m, &c, &ask(1, 1, 1), T0 + DAY, u64::MAX, T0);
    assert!(mailbox_store::on_release(&mut m.n.store, &m.hk, &m.own, &c, &MailboxRelease { slot: 1 }, T0 + DAY + 5, T0 + 10, &mut m.n.rng).unwrap());
}

/// §5.4, "Clocks", one own device of the owner ahead by an hour, the mailbox's clock right. Its ask
/// counts from its arrival, so a release that another own device made after the ask, but before the
/// ask arrived, is ignored: the duty goes on while the owner is seen, and ends when it is idle. Its
/// release counts from its arrival too, so one that comes after a newer ask ends that duty; the
/// owner's next ask takes it up again.
#[test]
fn one_own_device_with_a_fast_clock_can_only_lose_a_release_or_a_duty_until_the_next_ask() {
    let c = acc(0xC1);
    let release = |m: &mut Me, sent: u64, at: u64| mailbox_store::on_release(&mut m.n.store, &m.hk, &m.own, &c, &MailboxRelease { slot: 1 }, sent, at, &mut m.n.rng).unwrap();
    // the fast device asks at T0; the ask comes at T0 + 10 s, the other device's release of T0 + 5 s after it
    let mut m = me("mbs-fast-ask", 181);
    add_contacts(&mut m, &[c]);
    assert_eq!(on_ask(&mut m, &c, &ask(1, 1, 1), T0 + HOUR, u64::MAX, T0 + 10_000), accept(1));
    assert!(!release(&mut m, T0 + 5_000, T0 + 20_000), "ignored");
    // seen now and then, the owner is served for as long as that goes on
    for d in 1..=7 {
        let t = T0 + d * 20 * DAY;
        mailbox_store::owner_seen(&mut m.n.store, &m.hk, &m.own, &c, t, &mut m.n.rng).unwrap();
        mailbox_store::duty_tick(&mut m.n.store, &m.hk, &m.own, t + 1, &mut m.n.rng).unwrap();
        assert!(mailbox_store::duties(&m.n.store).unwrap()[0].serving, "day {}", 20 * d);
    }
    // and released once it is idle; a release made after the ask came ends it at once
    mailbox_store::duty_tick(&mut m.n.store, &m.hk, &m.own, T0 + 200 * DAY, &mut m.n.rng).unwrap();
    assert!(!mailbox_store::duties(&m.n.store).unwrap()[0].serving);
    let mut m = me("mbs-fast-ask-2", 182);
    add_contacts(&mut m, &[c]);
    on_ask(&mut m, &c, &ask(1, 1, 1), T0 + HOUR, u64::MAX, T0 + 10_000);
    assert!(release(&mut m, T0 + 10_001, T0 + 20_000));

    // the fast device releases at T0, and the other asks again at T0 + 60 s: the release comes last
    let mut m = me("mbs-fast-release", 183);
    add_contacts(&mut m, &[c]);
    on_ask(&mut m, &c, &ask(1, 1, 1), T0 - DAY, u64::MAX, T0 - DAY);
    assert_eq!(on_ask(&mut m, &c, &ask(1, 2, 1), T0 + 60_000, u64::MAX, T0 + 70_000), accept(1));
    assert!(release(&mut m, T0 + HOUR, T0 + 80_000), "within the clock difference it ends the newer duty");
    assert_eq!(on_ask(&mut m, &c, &ask(1, 3, 1), T0 + 90_000, u64::MAX, T0 + 95_000), accept(1));
    assert!(mailbox_store::duties(&m.n.store).unwrap()[0].serving, "taken up again by the next ask");
}

#[test]
fn an_owner_unseen_for_sixty_days_is_released_and_a_sighting_is_synced_once_a_day() {
    let mut m = me("mbs-idle", 150);
    let c = acc(0xC1);
    add_contacts(&mut m, &[c]);
    on_ask(&mut m, &c, &ask(0, 1, 1), T0, u64::MAX, T0);
    let at = clock(&m);
    assert!(!mailbox_store::owner_seen(&mut m.n.store, &m.hk, &m.own, &c, T0 + HOUR, &mut m.n.rng).unwrap());
    assert_eq!(clock(&m), at, "within a day: no op");
    assert!(mailbox_store::owner_seen(&mut m.n.store, &m.hk, &m.own, &c, T0 + DAY, &mut m.n.rng).unwrap());
    assert_eq!(mailbox_store::duties(&m.n.store).unwrap()[0].last_owner_seen_ms, T0 + DAY);
    assert!(!mailbox_store::duty_tick(&mut m.n.store, &m.hk, &m.own, T0 + 60 * DAY, &mut m.n.rng).unwrap());
    assert!(mailbox_store::duties(&m.n.store).unwrap()[0].serving);
    assert!(mailbox_store::duty_tick(&mut m.n.store, &m.hk, &m.own, T0 + 61 * DAY, &mut m.n.rng).unwrap());
    assert!(!mailbox_store::duties(&m.n.store).unwrap()[0].serving, "idle: released");
    assert!(!mailbox_store::owner_seen(&mut m.n.store, &m.hk, &m.own, &c, T0 + 62 * DAY, &mut m.n.rng).unwrap(), "a released duty stays released");
}

#[test]
fn a_released_duty_is_forgotten_once_its_bucket_holds_nothing() {
    let mut m = me("mbs-forget", 160);
    let c = acc(0xC1);
    add_contacts(&mut m, &[c]);
    on_ask(&mut m, &c, &ask(0, 1, 1), T0, u64::MAX, T0);
    put_item(&mut m, &c, 1, 100, T0, T0 + 10 * DAY);
    assert!(!mailbox_store::duty_tick(&mut m.n.store, &m.hk, &m.own, T0 + 20 * DAY, &mut m.n.rng).unwrap(), "serving: kept");
    mailbox_store::on_release(&mut m.n.store, &m.hk, &m.own, &c, &MailboxRelease { slot: 0 }, T0 + DAY, T0 + DAY, &mut m.n.rng).unwrap();
    assert!(!mailbox_store::duty_tick(&mut m.n.store, &m.hk, &m.own, T0 + 2 * DAY, &mut m.n.rng).unwrap(), "its bundle is still held");
    assert_eq!(mailbox_store::duties(&m.n.store).unwrap().len(), 1);
    assert!(mailbox_store::duty_tick(&mut m.n.store, &m.hk, &m.own, T0 + 10 * DAY, &mut m.n.rng).unwrap());
    assert!(mailbox_store::duties(&m.n.store).unwrap().is_empty());
    assert_eq!(m.n.store.relay().kind_used(BucketKind::Mailbox).unwrap(), 0);
    assert!(m.n.store.relay().items(BucketKind::Mailbox).unwrap().is_empty());
}

/// M5 (M5a §5.4): a blocked owner's duty ends and its bucket is deleted.
#[test]
fn m5_a_blocked_owners_duty_ends_and_its_bucket_is_deleted() {
    let mut m = me("mbs-m5", 170);
    let (c, d) = (acc(0xC1), acc(0xD1));
    add_contacts(&mut m, &[c, d]);
    assert_eq!(on_ask(&mut m, &c, &ask(2, 1, MAILBOX_QUOTA_PER_OWNER), T0, u64::MAX, T0), accept(2));
    assert_eq!(on_ask(&mut m, &d, &ask(0, 2, MAILBOX_QUOTA_PER_OWNER), T0, u64::MAX, T0), accept(0));
    put_item(&mut m, &c, 1, 500, T0, T0 + 30 * DAY);
    put_item(&mut m, &c, 2, 700, T0, T0 + 30 * DAY);
    put_item(&mut m, &d, 3, 300, T0, T0 + 30 * DAY);
    let before = m.n.store.relay().kind_used(BucketKind::Mailbox).unwrap();
    account::block(&mut m.n.store, &c, 1, T0 + HOUR).unwrap();
    let ds = mailbox_store::duties(&m.n.store).unwrap();
    assert_eq!(ds.iter().map(|x| x.owner).collect::<Vec<_>>(), vec![d], "c's duty ended");
    assert!(mailbox_store::duty_row(m.n.store.conn(), m.n.store.sealer(), &c).unwrap().is_none());
    let items = m.n.store.relay().items(BucketKind::Mailbox).unwrap();
    assert_eq!(items.len(), 1, "c's bucket is deleted, d's is kept");
    assert!(m.n.store.relay().kind_used(BucketKind::Mailbox).unwrap() < before);
    m.n.store.relay().check_invariant().unwrap();
    // a later ask from c is not answered
    assert_eq!(on_ask(&mut m, &c, &ask(2, 1, 1), T0 + 2 * HOUR, u64::MAX, T0 + 2 * HOUR), AskOutcome::Ignored);
}

/// §5.6: the duty ends in one file and the bucket is deleted in another. A stop between the two
/// leaves the bucket behind, and the next start deletes it.
#[test]
fn a_bucket_that_a_stop_left_behind_after_a_block_goes_at_the_next_start() {
    let mut m = me("mbox-ownerless", 77);
    let (served, released, blocked) = (acc(1), acc(2), acc(3));
    add_contacts(&mut m, &[served, released, blocked]);
    for (o, k) in [(served, 1), (released, 2), (blocked, 3)] {
        assert_eq!(on_ask(&mut m, &o, &ask(0, k, MAILBOX_QUOTA_PER_OWNER), T0, u64::MAX, T0), accept(0));
        put_item(&mut m, &o, k, 100, T0, T0 + 20 * DAY);
    }
    assert!(mailbox_store::on_release(&mut m.n.store, &m.hk, &m.own, &released, &MailboxRelease { slot: 0 }, T0 + 1, T0 + 1, &mut m.n.rng).unwrap());
    account::block(&mut m.n.store, &blocked, 1, T0 + 2).unwrap();
    // as a stop between the block's commit and the bucket's deletion leaves it
    put_item(&mut m, &blocked, 3, 100, T0, T0 + 20 * DAY);
    let before = m.n.store.relay().kind_used(BucketKind::Mailbox).unwrap();

    assert_eq!(mailbox_store::drop_ownerless_buckets(&mut m.n.store).unwrap(), 1);
    assert_eq!(m.n.store.relay().owners(BucketKind::Mailbox).unwrap(), [served.to_vec(), released.to_vec()], "the served owner's stays, and the released one's until it holds nothing");
    assert_eq!(m.n.store.relay().kind_used(BucketKind::Mailbox).unwrap(), before / 3 * 2);
    m.n.store.relay().check_invariant().unwrap();
    assert_eq!(mailbox_store::drop_ownerless_buckets(&mut m.n.store).unwrap(), 0, "once");
}

/// The same (§5.6) for a removed contact (an op of an own device) and for every other way a block
/// gets here: the lists of a version 1 and a version 2 backup. The duty ends in the commit, the
/// bucket is deleted, and another owner keeps both.
#[test]
fn m5_a_removal_and_a_restored_block_end_the_duty_and_delete_the_bucket() {
    let mut m = me("mbs-m5-rest", 171);
    let (c, d, e) = (acc(0xC2), acc(0xD2), acc(0xE2));
    add_contacts(&mut m, &[c, d, e]);
    let other = [0x5E; 16];
    m.own.current.push(other);
    for (i, x) in [c, d, e].iter().enumerate() {
        assert_eq!(on_ask(&mut m, x, &ask(i as u8, i as u8 + 1, MAILBOX_QUOTA_PER_OWNER), T0, u64::MAX, T0), accept(i as u8));
        put_item(&mut m, x, i as u8 + 1, 500, T0, T0 + 30 * DAY);
    }
    let left = |m: &mut Me| -> (Vec<Acc>, usize) {
        m.n.store.relay().check_invariant().unwrap();
        (mailbox_store::duties(&m.n.store).unwrap().iter().map(|x| x.owner).collect(), m.n.store.relay().items(BucketKind::Mailbox).unwrap().len())
    };
    let hear = |m: &mut Me, n: u64, body: SyncBody| {
        let op = SyncOp { id: OpId { counter: n, device_id: other }, body };
        syncstore::receive(&mut m.n.store, &m.hk, &m.own, &mut RepairMemory::default(), other, &op.encode().unwrap(), None, T0 + HOUR, &mut m.n.rng).unwrap()
    };
    let a = hear(&mut m, 90, SyncBody::ContactRemoved { account_id: c });
    assert_eq!(a.effects, vec![Effect::ContactRemoved(c)]);
    assert!(a.mailbox.duties_changed);
    assert_eq!(left(&mut m), (vec![d, e], 2), "the removed contact's");
    // an own device that had not heard of the removal still made a duty op
    let late = MailboxDuty { owner: c, key: key(1), slot: 0, accepted_ms: T0, last_owner_seen_ms: T0 + HOUR, state: 1 };
    assert!(!hear(&mut m, 91, SyncBody::MailboxDuty(late)).mailbox.duties_changed);
    assert_eq!(left(&mut m), (vec![d, e], 2), "a removed contact is not served again");
    let b = hp_identity::backup::Backup { blocked: vec![d], own_aks: vec![], contacts: vec![] };
    hp_identity::backup::restore_blocklist(&mut m.n.store, &b, T0 + 2 * HOUR).unwrap();
    assert_eq!(left(&mut m), (vec![e], 1), "blocked by a restored list");
    // a contact again: served again
    add_contacts(&mut m, &[c]);
    assert_eq!(on_ask(&mut m, &c, &ask(0, 1, MAILBOX_QUOTA_PER_OWNER), T0 + 3 * HOUR, u64::MAX, T0 + 3 * HOUR), accept(0));
    assert_eq!(left(&mut m).0, vec![c, e]);
}

// ======================================================================================= owner side

/// Feeds `seen` events `(hour, account, unmetered)` and `met` events `(hour, account)` in hour
/// order.
fn feed(m: &mut Me, seen: &[Seen], met: &[(u64, Acc)], from: u64, to: u64) {
    for h in from..=to {
        for (_, a, u) in seen.iter().filter(|e| e.0 == h) {
            assert!(mailbox_store::record_seen(&mut m.n.store, a, h * HOUR + 60_000, *u).unwrap());
        }
        for (_, a) in met.iter().filter(|e| e.0 == h) {
            assert!(mailbox_store::record_met(&mut m.n.store, a, h * HOUR + 120_000).unwrap());
        }
    }
}

/// ALGORITHMS §10, computed here from the events alone: `score(c) = 0.5·uptime + 0.3·meet +
/// 0.2·internet − 0.3·overlap` (in millionths, as the thousandths terms), greedily, up to
/// `MAILBOXES_MAX`, ties to the lower account id, over the contacts not left out and not silent
/// for 72 h.
fn expected_pick(seen: &[Seen], met: &[(u64, Acc)], ids: &[Acc], left_out: &[Acc], now_h: u64) -> Vec<Acc> {
    let in_ring = |h: u64| h <= now_h && h + 336 > now_h;
    struct C {
        id: Acc,
        hours: BTreeSet<u64>,
        score: i64,
    }
    let mut cs: Vec<C> = Vec::new();
    for id in ids {
        if left_out.contains(id) {
            continue;
        }
        let hours: BTreeSet<u64> = seen.iter().filter(|e| e.1 == *id && in_ring(e.0)).map(|e| e.0).collect();
        if !hours.iter().any(|&h| h + 72 > now_h) {
            continue; // silent for 72 h
        }
        let unmetered: BTreeSet<u64> = seen.iter().filter(|e| e.1 == *id && e.2 && in_ring(e.0)).map(|e| e.0).collect();
        let meets = met.iter().filter(|e| e.1 == *id && e.0 / 24 + 14 > now_h / 24 && e.0 <= now_h).count() as i64;
        let n = hours.len() as i64;
        let uptime = n * 1000 / 336;
        let meet = (meets * 1000 / 14).min(1000);
        let internet = if n == 0 { 0 } else { unmetered.len() as i64 * 1000 / n };
        cs.push(C { id: *id, hours, score: 500 * uptime + 300 * meet + 200 * internet });
    }
    cs.sort_by_key(|c| c.id);
    let mut chosen: Vec<C> = Vec::new();
    while chosen.len() < MAILBOXES_MAX as usize && !cs.is_empty() {
        let mut best = (0, i64::MIN);
        for (i, c) in cs.iter().enumerate() {
            let overlap = chosen.iter().any(|o| {
                let and = c.hours.intersection(&o.hours).count();
                let or = c.hours.union(&o.hours).count();
                or > 0 && 2 * and > or
            });
            let s = c.score - if overlap { 300 * 1000 } else { 0 };
            if s > best.1 {
                best = (i, s);
            }
        }
        chosen.push(cs.remove(best.0));
    }
    chosen.into_iter().map(|c| c.id).collect()
}

/// The scripted 14 days of 30 contacts: each is online in a daily window (five clusters by the
/// window's start, of several lengths), skipping some days, partly unmetered, met a few times.
/// Contact 7 is the best and excluded, contact 13 is strong and blocked, contact 11 was online a
/// lot but not in the last 80 hours.
fn script(ids: &[Acc], from_h: u64, to_h: u64, silent_from: &[(Acc, u64)]) -> (Vec<Seen>, Vec<(u64, Acc)>) {
    let mut seen = Vec::new();
    let mut met = Vec::new();
    for (i, id) in ids.iter().enumerate() {
        let i = i as u64;
        let start = (i % 5) * 5;
        let len = match i {
            7 | 13 => 20,
            11 => 22,
            _ => 2 + (i * 7) % 9,
        };
        let skip = 2 + i % 3;
        for h in from_h..=to_h {
            let day = h / 24;
            if silent_from.iter().any(|(a, s)| a == id && h >= *s) {
                continue;
            }
            if (h % 24 + 24 - start) % 24 >= len || (i != 7 && i != 13 && (day + i).is_multiple_of(skip)) {
                continue;
            }
            let unmetered = match i % 3 {
                0 => true,
                1 => h % 2 == 0,
                _ => false,
            } || i == 7;
            seen.push((h, *id, unmetered));
        }
        let meets = if i == 7 || i == 13 { 14 } else { (i % 4) * 4 };
        for k in 0..meets {
            met.push((to_h - 24 * (k % 10) - 2, *id));
        }
    }
    (seen, met)
}

/// M4 (M5a §5.2, ALGORITHMS §10): 30 contacts with scripted uptime and encounters; the 5 chosen
/// match the formula, an excluded contact is never chosen, and a mailbox unreachable for 72 h is
/// replaced.
#[test]
fn m4_the_five_chosen_match_the_formula_and_an_unreachable_mailbox_is_replaced() {
    let mut m = me("mbs-m4", 200);
    let ids: Vec<Acc> = (0..30u8).map(|i| acc(0x20 + i)).collect();
    add_contacts(&mut m, &ids);
    let now_h = T0 / HOUR + 400;
    let start_h = now_h - 335;
    let (excluded, blocked, silent) = (ids[7], ids[13], ids[11]);
    let (seen, met) = script(&ids, start_h, now_h, &[(silent, now_h - 80)]);
    feed(&mut m, &seen, &met, start_h, now_h);
    let now = now_h * HOUR + HOUR / 2;
    mailbox_store::set_excluded(&mut m.n.store, &m.hk, &m.own, &excluded, true, now, &mut m.n.rng).unwrap();
    account::block(&mut m.n.store, &blocked, 1, now).unwrap();

    let want = expected_pick(&seen, &met, &ids, &[excluded, blocked], now_h);
    assert_eq!(want.len(), 5);
    assert!(!want.contains(&silent) && !want.contains(&excluded) && !want.contains(&blocked));
    // left out, contact 7 would have been chosen: the exclusion is what keeps it out
    assert!(expected_pick(&seen, &met, &ids, &[blocked], now_h).contains(&excluded));

    assert!(mailbox_store::choice_due(&m.n.store, now).unwrap());
    let mut mem = ChoiceMemory::default();
    let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, now, &mut m.n.rng).unwrap();
    assert!(out.releases.is_empty());
    let asked: BTreeSet<Acc> = out.asks.iter().map(|(a, _)| *a).collect();
    assert_eq!(asked, want.iter().copied().collect::<BTreeSet<_>>(), "the five chosen match ALGORITHMS §10");
    let slots: BTreeSet<u8> = out.asks.iter().map(|(_, a)| a.slot).collect();
    assert_eq!(slots, (0..5).collect::<BTreeSet<u8>>());
    assert!(out.asks.iter().all(|(_, a)| a.quota == MAILBOX_QUOTA_PER_OWNER));
    assert!(!mailbox_store::choice_due(&m.n.store, now + HOUR).unwrap(), "not again within the day");
    // all five accept
    for (a, k) in &out.asks {
        let r = mailbox_store::on_answer(&mut m.n.store, &m.hk, &m.own, &mut mem, a, &MailboxAnswer { slot: k.slot, accept: true }, now + 1000, now + 1000, &mut m.n.rng).unwrap();
        assert!(matches!(r, AnswerOutcome::Accepted));
    }
    assert!(account::current_mailboxes(&m.n.store).unwrap().iter().all(|x| x.active));

    // the best chosen goes silent; 80 hours on, it is replaced
    let gone = want[0];
    let later_h = now_h + 80;
    let (seen2, met2) = script(&ids, start_h, later_h, &[(silent, now_h - 80), (gone, now_h + 1)]);
    let new_seen: Vec<_> = seen2.iter().filter(|e| e.0 > now_h && e.1 != blocked).copied().collect();
    feed(&mut m, &new_seen, &[], now_h + 1, later_h);
    let later = later_h * HOUR + HOUR / 2;
    assert!(mailbox_store::choice_due(&m.n.store, later).unwrap());
    let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, later, &mut m.n.rng).unwrap();
    let want2: BTreeSet<Acc> = expected_pick(&seen2, &met2, &ids, &[excluded, blocked], later_h).into_iter().collect();
    let cur: BTreeSet<Acc> = want.iter().copied().collect();
    let released: BTreeSet<Acc> = out.releases.iter().map(|(a, _)| *a).collect();
    let asked: BTreeSet<Acc> = out.asks.iter().map(|(a, _)| *a).collect();
    assert!(released.contains(&gone), "the unreachable mailbox is released");
    assert_eq!(released, cur.difference(&want2).copied().collect());
    assert_eq!(asked, want2.difference(&cur).copied().collect());
    assert!(!asked.is_empty(), "another contact takes its place");
    let gone_slot = out.releases.iter().find(|(a, _)| *a == gone).unwrap().1;
    assert!(out.asks.iter().any(|(_, a)| a.slot == gone_slot), "in its slot");
}

/// Six contacts seen every hour of the last day, `ids[i]` with `i` unmetered hours fewer, so the
/// pick is `ids[0..5]` and `ids[5]` is next.
fn six(m: &mut Me, now_h: u64) -> Vec<Acc> {
    let ids: Vec<Acc> = (0..6u8).map(|i| acc(0x60 + i)).collect();
    add_contacts(m, &ids);
    for h in now_h - 23..=now_h {
        for (i, id) in ids.iter().enumerate() {
            mailbox_store::record_seen(&mut m.n.store, id, h * HOUR, (h % 24) >= i as u64 * 3).unwrap();
        }
    }
    ids
}

#[test]
fn a_full_answer_hands_the_slot_to_another_contact_for_the_day() {
    let mut m = me("mbs-full", 210);
    let now_h = T0 / HOUR + 100;
    let ids = six(&mut m, now_h);
    let now = now_h * HOUR;
    let mut mem = ChoiceMemory::default();
    let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, now, &mut m.n.rng).unwrap();
    let asked: BTreeSet<Acc> = out.asks.iter().map(|(a, _)| *a).collect();
    assert_eq!(asked, ids[..5].iter().copied().collect());
    let (a, k) = &out.asks[0];
    // an answer from another account for that slot is not ours
    let r = mailbox_store::on_answer(&mut m.n.store, &m.hk, &m.own, &mut mem, &ids[5], &MailboxAnswer { slot: k.slot, accept: true }, now, now, &mut m.n.rng).unwrap();
    assert!(matches!(r, AnswerOutcome::Ignored));
    let r = mailbox_store::on_answer(&mut m.n.store, &m.hk, &m.own, &mut mem, a, &MailboxAnswer { slot: k.slot, accept: false }, now + 1, now + 1, &mut m.n.rng).unwrap();
    let AnswerOutcome::Replaced(o) = r else { panic!("full: chosen again") };
    assert_eq!(o.releases, vec![(*a, k.slot)]);
    assert_eq!(o.asks.len(), 1);
    assert_eq!((o.asks[0].0, o.asks[0].1.slot), (ids[5], k.slot));
    assert!(mem.is_full(a, now + 1));
    assert!(!mem.is_full(a, now + 1 + DAY), "for the day");
}

/// The contact that takes a released slot serves it: its `accept` counts, its key reaches the set,
/// and the released mailbox's key alone is held. The release's op, made after the slot had its new
/// row, had emptied it: the new key was held as one that is gone, its `accept` was ignored, and the
/// slot had no mailbox until the next rotation.
#[test]
fn a_mailbox_that_takes_a_released_slot_serves_once_it_accepts() {
    for unanswered in [false, true] {
        let mut m = me("mbs-taken", 211);
        let now_h = T0 / HOUR + 100;
        let ids = six(&mut m, now_h);
        let mut now = now_h * HOUR;
        let mut mem = ChoiceMemory::default();
        let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, now, &mut m.n.rng).unwrap();
        let (a, k) = &out.asks[0];
        let o = if unanswered {
            now += 72 * HOUR;
            for (b, x) in &out.asks[1..] {
                assert!(matches!(answer(&mut m, &mut mem, b, x.slot, true, now), AnswerOutcome::Accepted));
            }
            for id in &ids {
                mailbox_store::record_seen(&mut m.n.store, id, now, true).unwrap();
            }
            mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, now, &mut m.n.rng).unwrap()
        } else {
            let AnswerOutcome::Replaced(o) = answer(&mut m, &mut mem, a, k.slot, false, now) else { panic!("full: chosen again") };
            o
        };
        assert_eq!((o.releases.clone(), o.asks[0].0, o.asks[0].1.slot), (vec![(*a, k.slot)], ids[5], k.slot));
        let r = answer(&mut m, &mut mem, &ids[5], k.slot, true, now + 1);
        assert!(matches!(r, AnswerOutcome::Accepted), "unanswered {unanswered}: {r:?}");
        let set = account::mailbox_update_tick(&mut m.n.store, &m.n.account, now + 1, &mut m.n.rng).unwrap().expect("its key is published").aks;
        assert!(set.mbox_keys.iter().any(|x| x.expose_secret() == o.asks[0].1.key.expose_secret()));
        let held: i64 = m.n.store.conn().query_row("SELECT count(*) FROM mailbox_key_held", [], |r| r.get(0)).unwrap();
        assert_eq!(held, 1, "the released mailbox's key");
    }
}

#[test]
fn an_ask_unanswered_for_seventy_two_hours_counts_as_full() {
    let mut m = me("mbs-wait", 220);
    let now_h = T0 / HOUR + 100;
    let ids = six(&mut m, now_h);
    let now = now_h * HOUR;
    let mut mem = ChoiceMemory::default();
    let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, now, &mut m.n.rng).unwrap();
    // all but ids[0] accept; all stay seen
    for (a, k) in out.asks.iter().filter(|(a, _)| *a != ids[0]) {
        mailbox_store::on_answer(&mut m.n.store, &m.hk, &m.own, &mut mem, a, &MailboxAnswer { slot: k.slot, accept: true }, now + 1, now + 1, &mut m.n.rng).unwrap();
    }
    for h in now_h + 1..=now_h + 72 {
        for id in &ids {
            mailbox_store::record_seen(&mut m.n.store, id, h * HOUR, true).unwrap();
        }
    }
    let later = (now_h + 72) * HOUR;
    let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, later, &mut m.n.rng).unwrap();
    assert_eq!(out.releases.iter().map(|(a, _)| *a).collect::<Vec<_>>(), vec![ids[0]]);
    assert_eq!(out.asks.iter().map(|(a, _)| *a).collect::<Vec<_>>(), vec![ids[5]]);
}

#[test]
fn a_silent_active_mailbox_makes_the_choice_due_within_the_day() {
    let mut m = me("mbs-due", 230);
    let now_h = T0 / HOUR + 100;
    let ids = six(&mut m, now_h);
    let now = now_h * HOUR;
    let mut mem = ChoiceMemory::default();
    // five candidates: the choice 60 h on keeps all five
    mailbox_store::set_excluded(&mut m.n.store, &m.hk, &m.own, &ids[5], true, now, &mut m.n.rng).unwrap();
    let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, now, &mut m.n.rng).unwrap();
    for (a, k) in &out.asks {
        mailbox_store::on_answer(&mut m.n.store, &m.hk, &m.own, &mut mem, a, &MailboxAnswer { slot: k.slot, accept: true }, now + 1, now + 1, &mut m.n.rng).unwrap();
    }
    // ids[1] is not seen again; the others are; the choice runs again 60 h on
    let feed_others = |m: &mut Me, from: u64, to: u64| {
        for h in from..=to {
            for id in ids.iter().filter(|x| **x != ids[1]) {
                mailbox_store::record_seen(&mut m.n.store, id, h * HOUR, true).unwrap();
            }
        }
    };
    feed_others(&mut m, now_h + 1, now_h + 60);
    let mid = (now_h + 60) * HOUR;
    let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, mid, &mut m.n.rng).unwrap();
    assert!(out.releases.is_empty() && out.asks.is_empty(), "silent for 60 h is not yet unreachable");
    feed_others(&mut m, now_h + 61, now_h + 71);
    assert!(!mailbox_store::choice_due(&m.n.store, (now_h + 71) * HOUR).unwrap());
    feed_others(&mut m, now_h + 72, now_h + 73);
    assert!(mailbox_store::choice_due(&m.n.store, (now_h + 73) * HOUR).unwrap(), "silent for 72 h: due before the day is out");
}

#[test]
fn an_excluded_contact_is_never_chosen_and_an_excluded_mailbox_is_released() {
    let mut m = me("mbs-excl", 240);
    let now_h = T0 / HOUR + 100;
    let ids = six(&mut m, now_h);
    let now = now_h * HOUR;
    let mut mem = ChoiceMemory::default();
    mailbox_store::set_excluded(&mut m.n.store, &m.hk, &m.own, &ids[0], true, now, &mut m.n.rng).unwrap();
    assert!(!mailbox_store::candidates(&m.n.store, &mem, now).unwrap().iter().any(|c| c.account_id == ids[0]));
    let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, now, &mut m.n.rng).unwrap();
    assert_eq!(out.asks.iter().map(|(a, _)| *a).collect::<BTreeSet<_>>(), ids[1..].iter().copied().collect());
    // excluding a current mailbox: the next choice releases it
    mailbox_store::set_excluded(&mut m.n.store, &m.hk, &m.own, &ids[0], false, now + 1, &mut m.n.rng).unwrap();
    mailbox_store::set_excluded(&mut m.n.store, &m.hk, &m.own, &ids[3], true, now + 2, &mut m.n.rng).unwrap();
    let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, now + 3, &mut m.n.rng).unwrap();
    assert_eq!(out.releases.iter().map(|(a, _)| *a).collect::<Vec<_>>(), vec![ids[3]]);
    assert_eq!(out.asks.iter().map(|(a, _)| *a).collect::<Vec<_>>(), vec![ids[0]]);
}

/// M5a §5.1, §5.2: the user excludes a mailbox, and it is released now, not at the choice a day later.
/// The exclusion of a contact that is none makes nothing due.
#[test]
fn a_mailbox_that_is_excluded_makes_the_choice_due_until_it_is_released() {
    let mut m = me("mbs-excl-due", 245);
    let now_h = T0 / HOUR + 100;
    let ids = six(&mut m, now_h);
    let now = now_h * HOUR;
    let mut mem = ChoiceMemory::default();
    let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, now, &mut m.n.rng).unwrap();
    let chosen: BTreeSet<Acc> = out.asks.iter().map(|(a, _)| *a).collect();
    let none = *ids.iter().find(|a| !chosen.contains(*a)).unwrap();
    mailbox_store::set_excluded(&mut m.n.store, &m.hk, &m.own, &none, true, now + 1, &mut m.n.rng).unwrap();
    assert!(!mailbox_store::choice_due(&m.n.store, now + 1).unwrap(), "it is no mailbox");
    // one that has only been asked, and one that has accepted
    let asked = &out.asks[0].0;
    let active = out.asks[1].0;
    let accept = MailboxAnswer { slot: out.asks[1].1.slot, accept: true };
    mailbox_store::on_answer(&mut m.n.store, &m.hk, &m.own, &mut mem, &active, &accept, now + 1, now + 1, &mut m.n.rng).unwrap();
    for (i, gone) in [*asked, active].into_iter().enumerate() {
        let at = now + 2 + i as u64 * 2;
        mailbox_store::set_excluded(&mut m.n.store, &m.hk, &m.own, &gone, true, at, &mut m.n.rng).unwrap();
        assert!(mailbox_store::is_excluded(&m.n.store, &gone).unwrap());
        assert!(mailbox_store::choice_due(&m.n.store, at).unwrap(), "due at once");
        let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, at + 1, &mut m.n.rng).unwrap();
        assert_eq!(out.releases.iter().map(|(a, _)| *a).collect::<Vec<_>>(), vec![gone]);
        assert!(!mailbox_store::choice_due(&m.n.store, at + 1).unwrap(), "and then no more");
    }
}

#[test]
fn an_accepted_mailbox_reaches_the_address_key_set_by_a_mailbox_update() {
    let mut m = me("mbs-update", 250);
    let now_h = T0 / HOUR + 100;
    let ids = six(&mut m, now_h);
    let now = now_h * HOUR;
    let mut mem = ChoiceMemory::default();
    let before = account::own_aks(&m.n.store, &m.n.account).unwrap();
    let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, now, &mut m.n.rng).unwrap();
    assert!(account::mailbox_update_tick(&mut m.n.store, &m.n.account, now, &mut m.n.rng).unwrap().is_none(), "asked is not active");
    let (a, k) = &out.asks[0];
    let r = mailbox_store::on_answer(&mut m.n.store, &m.hk, &m.own, &mut mem, a, &MailboxAnswer { slot: k.slot, accept: true }, now + 10, now + 10, &mut m.n.rng).unwrap();
    assert!(matches!(r, AnswerOutcome::Accepted));
    let r = mailbox_store::on_answer(&mut m.n.store, &m.hk, &m.own, &mut mem, a, &MailboxAnswer { slot: k.slot, accept: true }, now + 20, now + 20, &mut m.n.rng).unwrap();
    assert!(matches!(r, AnswerOutcome::Unchanged));
    let cur = account::current_mailboxes(&m.n.store).unwrap();
    let row = cur.iter().find(|x| x.account_id == *a).unwrap();
    assert!(row.active);
    assert_eq!(row.since_ms, now + 10, "active since the accept");
    let rot = account::mailbox_update_tick(&mut m.n.store, &m.n.account, now + 30, &mut m.n.rng).unwrap().expect("a mailbox update");
    assert!(rot.aks.aks_version > before.aks_version);
    assert_eq!(rot.aks.mbox_keys.len(), 1);
    assert_eq!(rot.aks.mbox_keys[0].expose_secret(), k.key.expose_secret());
    assert_eq!(rot.aks.tag_key.expose_secret(), before.tag_key.expose_secret(), "only the mailbox keys change");
    assert_eq!(rot.aks.addr_key.expose_secret(), before.addr_key.expose_secret());
    assert_eq!(account::own_aks(&m.n.store, &m.n.account).unwrap().aks_version, rot.aks.aks_version);
    assert!(account::mailbox_update_tick(&mut m.n.store, &m.n.account, now + 40, &mut m.n.rng).unwrap().is_none(), "nothing new");
    let _ = ids;
}

#[test]
fn presence_is_kept_only_for_contacts() {
    let mut m = me("mbs-pres", 260);
    let c = acc(0xC1);
    add_contacts(&mut m, &[c]);
    assert!(!mailbox_store::record_seen(&mut m.n.store, &acc(0xEE), T0, true).unwrap());
    assert!(mailbox_store::presence(m.n.store.conn(), &acc(0xEE)).unwrap().is_none());
    assert!(mailbox_store::record_seen(&mut m.n.store, &c, T0, true).unwrap());
    assert!(mailbox_store::record_met(&mut m.n.store, &c, T0).unwrap());
    let p = mailbox_store::presence(m.n.store.conn(), &c).unwrap().unwrap();
    assert!(p.uptime() > 0 && p.meet() > 0 && p.internet() == 1000);
    let _ = TestRng::seeded(0);
}

fn answer(m: &mut Me, mem: &mut ChoiceMemory, from: &Acc, slot: u8, accept: bool, now: u64) -> AnswerOutcome {
    answer_sent(m, mem, from, slot, accept, now, now)
}

/// An answer sent at `sent` and read at `now`.
fn answer_sent(m: &mut Me, mem: &mut ChoiceMemory, from: &Acc, slot: u8, accept: bool, sent: u64, now: u64) -> AnswerOutcome {
    mailbox_store::on_answer(&mut m.n.store, &m.hk, &m.own, mem, from, &MailboxAnswer { slot, accept }, sent, now, &mut m.n.rng).unwrap()
}

/// M5a §5.2: an ask goes to every device of the contact, and the first to answer settles it. A
/// `full` from its other device once undid the accept: the mailbox was released and the contact
/// left out for a day.
#[test]
fn a_full_answer_after_an_accept_of_the_same_ask_changes_nothing() {
    let mut m = me("mbs-second", 290);
    let now_h = T0 / HOUR + 100;
    six(&mut m, now_h);
    let now = now_h * HOUR;
    let mut mem = ChoiceMemory::default();
    let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, now, &mut m.n.rng).unwrap();
    let (a, slot) = (out.asks[0].0, out.asks[0].1.slot);
    assert!(matches!(answer(&mut m, &mut mem, &a, slot, true, now + 1), AnswerOutcome::Accepted));
    assert!(matches!(answer(&mut m, &mut mem, &a, slot, false, now + 2), AnswerOutcome::Unchanged));
    assert!(!mem.is_full(&a, now + 2));
    assert!(account::current_mailboxes(&m.n.store).unwrap().iter().any(|r| r.account_id == a && r.slot == slot && r.active));
}

/// Orch (8005355588): a rotation asks an active mailbox again, with a new key. If it says `full`
/// then (it had released the owner meanwhile), nobody would serve the new key: that counts, and
/// another contact takes the slot. Once it has accepted the new key, a later `full` changes nothing.
#[test]
fn a_full_answer_counts_again_after_a_rotation_asked_with_a_new_key() {
    let mut m = me("mbs-reask", 300);
    let now_h = T0 / HOUR + 100;
    six(&mut m, now_h);
    let now = now_h * HOUR;
    let mut mem = ChoiceMemory::default();
    let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, now, &mut m.n.rng).unwrap();
    let (a, slot_a) = (out.asks[0].0, out.asks[0].1.slot);
    let (b, slot_b) = (out.asks[1].0, out.asks[1].1.slot);
    for (acc, k) in &out.asks {
        assert!(matches!(answer(&mut m, &mut mem, acc, k.slot, true, now + 1), AnswerOutcome::Accepted));
    }
    m.n.store.conn().execute("UPDATE rotation_state SET last_rotation_ms = NULL, pending_since_ms = 1 WHERE id = 1", []).unwrap();
    let r = account::rotation_tick(&mut m.n.store, &m.n.account, now + 2, &mut m.n.rng).unwrap().expect("rotates");
    assert!(r.mailbox_asks.iter().any(|(acc, k)| *acc == a && k.slot == slot_a), "asked again");
    assert!(matches!(answer(&mut m, &mut mem, &b, slot_b, true, now + 3), AnswerOutcome::Unchanged), "still active");
    assert!(matches!(answer(&mut m, &mut mem, &b, slot_b, false, now + 4), AnswerOutcome::Unchanged), "settled by the accept");
    let AnswerOutcome::Replaced(o) = answer(&mut m, &mut mem, &a, slot_a, false, now + 5) else { panic!("nobody serves the new key") };
    assert_eq!(o.releases, vec![(a, slot_a)]);
}

/// The same when another own device heard the accept: its op makes the asked row active here, and
/// the contact's second answer, `full`, comes to this device first. An op with another key is a
/// newer ask, which that `full` may answer.
#[test]
fn an_accept_heard_by_another_own_device_settles_the_ask_here_too() {
    for same_key in [true, false] {
        let mut m = me("mbs-peer-accept", 310);
        let now_h = T0 / HOUR + 100;
        six(&mut m, now_h);
        let now = now_h * HOUR;
        let other = [0x5E; 16];
        m.own.current.push(other);
        let mut mem = ChoiceMemory::default();
        let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, now, &mut m.n.rng).unwrap();
        let (a, ask) = &out.asks[0];
        let k = if same_key { SecretKey32::from_bytes(*ask.key.expose_secret()) } else { key(9) };
        let row = hp_wire::devrecord::MailboxOwn { slot: ask.slot, account_id: *a, key: k, state: 2, asked_ms: now + 1, listen_until_epoch: None };
        let op = SyncOp { id: OpId { counter: 90, device_id: other }, body: SyncBody::MailboxChoice(row) };
        syncstore::receive(&mut m.n.store, &m.hk, &m.own, &mut RepairMemory::default(), other, &op.encode().unwrap(), None, now + 2, &mut m.n.rng).unwrap();
        let r = answer(&mut m, &mut mem, a, ask.slot, false, now + 3);
        assert_eq!(matches!(r, AnswerOutcome::Unchanged), same_key, "{r:?}");
        assert_eq!(matches!(r, AnswerOutcome::Replaced(_)), !same_key);
    }
}

// ------------------------------------------------- a duty that the owner no longer counts on (§5.4)

/// The owner's next set, `version` with the mailbox keys `keys`, reaches the mailbox. Whether the
/// duties changed.
fn owner_set(m: &mut Me, c: &Acc, version: u64, keys: &[u8], now: u64) -> bool {
    let mut set = account::current_aks(&m.n.store, c).unwrap().unwrap();
    set.aks_version = version;
    set.mbox_keys = keys.iter().map(|k| key(*k)).collect();
    account::accept_contact_aks(&mut m.n.store, c, "C", &set, Some([0xD1; 16]), now, &mut m.n.rng).unwrap();
    mailbox_store::owner_set(&mut m.n.store, &m.hk, &m.own, c, 1 << 20, now, &mut m.n.rng).unwrap()
}

fn unnamed(m: &Me, now: u64) -> Vec<(Acc, u8)> {
    mailbox_store::unnamed_owners(&m.n.store, now).unwrap()
}

fn end(m: &mut Me, c: &Acc, now: u64) -> bool {
    mailbox_store::end_unnamed(&mut m.n.store, &m.hk, &m.own, c, now, &mut m.n.rng).unwrap()
}

fn serving(m: &Me) -> bool {
    mailbox_store::duties(&m.n.store).unwrap()[0].serving
}

/// Orch (8005549779, point 4): the owner's release was lost. Its next set no longer names the key.
#[test]
fn a_duty_whose_release_was_lost_ends_seven_days_after_the_set_that_drops_it() {
    let mut m = me("mbs-un-release", 190);
    let c = acc(0xC1);
    add_contacts(&mut m, &[c]);
    on_ask(&mut m, &c, &ask(2, 1, 1), T0, u64::MAX, T0);
    assert!(!owner_set(&mut m, &c, 2, &[1, 5], T0 + DAY), "the owner publishes the key");
    assert!(!owner_set(&mut m, &c, 3, &[5], T0 + 20 * DAY), "and drops it");
    assert!(unnamed(&m, T0 + 27 * DAY - 1).is_empty(), "7 days");
    assert!(!end(&mut m, &c, T0 + 27 * DAY - 1) && serving(&m));
    // the older sets again, and another one without the key, change nothing about the days
    assert!(!owner_set(&mut m, &c, 2, &[1, 5], T0 + 21 * DAY));
    assert!(!owner_set(&mut m, &c, 4, &[6], T0 + 22 * DAY));
    assert_eq!(unnamed(&m, T0 + 27 * DAY), vec![(c, 2)]);
    let at = clock(&m);
    assert!(end(&mut m, &c, T0 + 27 * DAY));
    assert!(clock(&m) > at, "the own other devices hear of it by the op");
    assert!(!serving(&m));
    assert!(unnamed(&m, T0 + 40 * DAY).is_empty() && !end(&mut m, &c, T0 + 40 * DAY), "once");
}

/// The owner was offline from its ask on: it hasn't published the key, and no set of its says so.
#[test]
fn an_owner_away_for_ten_days_after_the_answer_keeps_its_mailbox() {
    let mut m = me("mbs-un-away", 191);
    let c = acc(0xC1);
    add_contacts(&mut m, &[c]);
    on_ask(&mut m, &c, &ask(0, 1, 1), T0, u64::MAX, T0);
    // the set held at the ask comes again (another session, another device): it is no newer
    let v = account::current_aks(&m.n.store, &c).unwrap().unwrap().aks_version;
    assert!(!owner_set(&mut m, &c, v, &[5], T0 + HOUR));
    assert!(unnamed(&m, T0 + 10 * DAY).is_empty() && serving(&m));
    assert!(!owner_set(&mut m, &c, v + 1, &[1], T0 + 10 * DAY), "back: the key is published");
    assert!(unnamed(&m, T0 + 50 * DAY).is_empty() && serving(&m));
}

/// The owner rotated and its ask with the new key was lost: the set names a key that this mailbox
/// doesn't serve. The duty ends, and so the owner hears that nobody does.
#[test]
fn a_lost_ask_after_a_rotation_ends_the_old_keys_duty_and_the_new_ask_does_not() {
    for lost in [true, false] {
        let mut m = me("mbs-un-rotation", 192);
        let c = acc(0xC1);
        add_contacts(&mut m, &[c]);
        on_ask(&mut m, &c, &ask(0, 1, 1), T0, u64::MAX, T0);
        owner_set(&mut m, &c, 2, &[1], T0 + HOUR);
        owner_set(&mut m, &c, 3, &[2], T0 + 7 * DAY);
        if !lost {
            // it comes after the set, which it needn't wait for
            assert_eq!(on_ask(&mut m, &c, &ask(0, 2, 1), T0 + 7 * DAY, u64::MAX, T0 + 8 * DAY), accept(0));
        }
        assert_eq!(unnamed(&m, T0 + 14 * DAY).len(), usize::from(lost), "lost {lost}");
        // the owner's own word is asked for again: the days begin anew with a set after it
        if lost {
            assert_eq!(on_ask(&mut m, &c, &ask(0, 1, 1), T0 + 14 * DAY, u64::MAX, T0 + 14 * DAY), accept(0));
            assert!(unnamed(&m, T0 + 30 * DAY).is_empty(), "the same ask again counts too");
        }
    }
}

/// A higher set that names the key ends the days, and takes up again a duty that ended by them, but
/// none that the owner itself released.
#[test]
fn a_set_that_names_the_key_again_keeps_the_duty_or_takes_it_up_again() {
    let mut m = me("mbs-un-again", 193);
    let c = acc(0xC1);
    add_contacts(&mut m, &[c]);
    on_ask(&mut m, &c, &ask(0, 1, 1), T0, u64::MAX, T0);
    owner_set(&mut m, &c, 2, &[5], T0 + DAY);
    assert!(!owner_set(&mut m, &c, 3, &[5, 1], T0 + 3 * DAY));
    assert!(unnamed(&m, T0 + 30 * DAY).is_empty() && serving(&m), "the days ended");
    owner_set(&mut m, &c, 4, &[5], T0 + 31 * DAY);
    put_item(&mut m, &c, 1, 100, T0 + 31 * DAY, T0 + 60 * DAY);
    assert!(end(&mut m, &c, T0 + 38 * DAY));
    // no room under the cap: the answer stands
    let none = mailbox_store::duties(&m.n.store).unwrap().len();
    let mut set = account::current_aks(&m.n.store, &c).unwrap().unwrap();
    (set.aks_version, set.mbox_keys) = (5, vec![key(1)]);
    account::accept_contact_aks(&mut m.n.store, &c, "C", &set, Some([0xD1; 16]), T0 + 39 * DAY, &mut m.n.rng).unwrap();
    assert!(!mailbox_store::owner_set(&mut m.n.store, &m.hk, &m.own, &c, 1, T0 + 39 * DAY, &mut m.n.rng).unwrap());
    assert!(!serving(&m) && none == 1);
    let at = clock(&m);
    assert!(owner_set(&mut m, &c, 5, &[1], T0 + 39 * DAY), "taken up again");
    assert!(clock(&m) > at, "with an op, so that the own other devices serve too");
    assert!(serving(&m) && unnamed(&m, T0 + 80 * DAY).is_empty());
    assert!(!mailbox_store::duty_tick(&mut m.n.store, &m.hk, &m.own, T0 + 39 * DAY, &mut m.n.rng).unwrap());
    // released by the owner while the days ran: a late set changes nothing
    owner_set(&mut m, &c, 6, &[5], T0 + 40 * DAY);
    assert!(mailbox_store::on_release(&mut m.n.store, &m.hk, &m.own, &c, &MailboxRelease { slot: 0 }, T0 + 41 * DAY, T0 + 41 * DAY, &mut m.n.rng).unwrap());
    assert!(!owner_set(&mut m, &c, 7, &[1], T0 + 42 * DAY) && !serving(&m));
}

/// The owner's release comes late, when the days have ended the duty already: a set that was under
/// way when the owner released it doesn't bring it back.
#[test]
fn a_release_that_comes_after_the_end_keeps_a_late_set_from_bringing_the_duty_back() {
    for released in [true, false] {
        let mut m = me("mbs-un-late", 194);
        let c = acc(0xC1);
        add_contacts(&mut m, &[c]);
        on_ask(&mut m, &c, &ask(0, 1, 1), T0, u64::MAX, T0);
        put_item(&mut m, &c, 1, 100, T0, T0 + 30 * DAY);
        owner_set(&mut m, &c, 2, &[5], T0 + DAY);
        assert!(end(&mut m, &c, T0 + 8 * DAY));
        if released {
            assert!(!mailbox_store::on_release(&mut m.n.store, &m.hk, &m.own, &c, &MailboxRelease { slot: 0 }, T0 + 2 * DAY, T0 + 9 * DAY, &mut m.n.rng).unwrap());
        }
        assert_eq!(owner_set(&mut m, &c, 3, &[1], T0 + 10 * DAY), !released);
        assert_eq!(serving(&m), !released);
    }
}

/// Orch (8022094850): the owner reads the answer to its ask on day 5 and publishes the key; the set
/// reaches the mailbox on day 8, a day after the end. A new mailbox's bucket is empty, and the row is
/// still there for `MAILBOX_HOLD_EPOCHS`, over a restart too, unless the owner released it.
#[test]
fn a_duty_ended_by_the_owners_sets_waits_for_a_late_set_with_nothing_in_its_bucket() {
    const HOLD: u64 = hp_wire::consts::MAILBOX_HOLD_EPOCHS as u64 * DAY;
    let tick = |m: &mut Me, now: u64| mailbox_store::duty_tick(&mut m.n.store, &m.hk, &m.own, now, &mut m.n.rng).unwrap();
    let count = |m: &Me| mailbox_store::duties(&m.n.store).unwrap().len();
    let ended = |name: &str| {
        let mut m = me(name, 195);
        let c = acc(0xC1);
        add_contacts(&mut m, &[c]);
        on_ask(&mut m, &c, &ask(0, 1, 1), T0, u64::MAX, T0);
        owner_set(&mut m, &c, 2, &[5], T0 + HOUR);
        assert!(end(&mut m, &c, T0 + 7 * DAY + HOUR));
        (m, c)
    };
    let (mut m, c) = ended("mbs-un-row");
    assert!(!tick(&mut m, T0 + 7 * DAY + 2 * HOUR), "not forgotten");
    let dir = m.n.dir.clone();
    m.n.store = hp_store::Store::open(&dir, &mut m.n.vault, &mut hp_platform::NoAuth).unwrap();
    assert!(!tick(&mut m, T0 + 8 * DAY) && count(&m) == 1, "nor after a restart");
    assert!(owner_set(&mut m, &c, 3, &[1], T0 + 8 * DAY) && serving(&m), "the late set");

    let (mut m, _) = ended("mbs-un-row-end");
    assert!(!tick(&mut m, T0 + 7 * DAY + HOUR + HOLD - 1) && count(&m) == 1);
    assert!(tick(&mut m, T0 + 7 * DAY + HOUR + HOLD) && count(&m) == 0, "no such set can come any more");

    let (mut m, c) = ended("mbs-un-row-rel");
    mailbox_store::on_release(&mut m.n.store, &m.hk, &m.own, &c, &MailboxRelease { slot: 0 }, T0 + DAY, T0 + 8 * DAY, &mut m.n.rng).unwrap();
    assert!(tick(&mut m, T0 + 8 * DAY) && count(&m) == 0, "the owner released it: gone as before");
}

/// Orch (8022627281): the own device that ended the duty is lost, and then the late set comes to
/// another one. That one has had the owner's sets too, so its own days ran: the release that came as
/// an op leaves them, and so its row, and the set takes the duty up again there. One that never had
/// the set without the key forgets the row as after any release.
#[test]
fn an_own_device_whose_days_ran_keeps_the_row_when_another_one_ends_the_duty() {
    for heard in [true, false] {
        let mut m = me("mbs-un-other", 196);
        let c = acc(0xC1);
        let other = [0x5E; 16];
        m.own.current.push(other);
        add_contacts(&mut m, &[c]);
        on_ask(&mut m, &c, &ask(0, 1, 1), T0, u64::MAX, T0);
        if heard {
            owner_set(&mut m, &c, 2, &[5], T0 + HOUR);
        }
        let row = hp_wire::devrecord::MailboxDuty { owner: c, key: key(1), slot: 0, accepted_ms: accepted_ms(&m, &c), last_owner_seen_ms: T0, state: 2 };
        let op = SyncOp { id: OpId { counter: 90, device_id: other }, body: SyncBody::MailboxDuty(row) };
        let end = T0 + 7 * DAY + HOUR;
        syncstore::receive(&mut m.n.store, &m.hk, &m.own, &mut RepairMemory::default(), other, &op.encode().unwrap(), None, end, &mut m.n.rng).unwrap();
        assert!(!serving(&m), "control: the op ends it here");
        assert_eq!(mailbox_store::duty_tick(&mut m.n.store, &m.hk, &m.own, end + HOUR, &mut m.n.rng).unwrap(), !heard);
        assert_eq!(mailbox_store::duties(&m.n.store).unwrap().len(), usize::from(heard));
        if heard {
            assert!(owner_set(&mut m, &c, 3, &[1], end + DAY) && serving(&m), "the late set");
        }
    }
}

fn accepted_ms(m: &Me, c: &Acc) -> u64 {
    m.n.store.conn().query_row("SELECT accepted_ms FROM mailbox_duty WHERE owner = ?1", [&c[..]], |r| r.get::<_, i64>(0)).unwrap() as u64
}

/// Rows of `identity_pending` (M5a §7.7) as the node writes them, of `peer`.
fn put_waiting(m: &Me, id: i64, op: i64, peer: &Acc, ct: u8, sends: i64) {
    m.n.store
        .conn()
        .execute("INSERT INTO identity_pending (id, op, peer, ctype, payload_sealed, sends) VALUES (?1, ?2, ?3, ?4, x'01', ?5)", params![id, op, &peer[..], ct, sends])
        .unwrap();
}

fn waiting(m: &Me) -> Vec<i64> {
    let mut st = m.n.store.conn().prepare("SELECT id FROM identity_pending ORDER BY id").unwrap();
    st.query_map([], |r| r.get(0)).unwrap().map(|r| r.unwrap()).collect()
}

/// M5a §7.7: an answer that still waits for its op answers the ask that was out when it came. A
/// newer ask, with another key, ends it: by a rotation, by a revocation, by a choice, or by another
/// own device's. The same ask heard again from an own device leaves it.
#[test]
fn a_waiting_answer_goes_with_a_newer_ask_and_not_with_the_same_one() {
    use hp_wire::session::ctype::{MAILBOX_ANSWER, MAILBOX_ASK};
    let mut m = me("mbs-newer", 320);
    let now_h = T0 / HOUR + 100;
    six(&mut m, now_h);
    let now = now_h * HOUR;
    let mut mem = ChoiceMemory::default();
    let out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, now, &mut m.n.rng).unwrap();
    let (a, slot) = (out.asks[0].0, out.asks[0].1.slot);
    let b = out.asks[1].0;
    let other = [0x5E; 16];
    m.own.current.push(other);
    let op = |m: &mut Me, key: SecretKey32, counter: u64| {
        let row = hp_wire::devrecord::MailboxOwn { slot, account_id: a, key, state: 1, asked_ms: now, listen_until_epoch: None };
        let op = SyncOp { id: OpId { counter, device_id: other }, body: SyncBody::MailboxChoice(row) };
        syncstore::receive(&mut m.n.store, &m.hk, &m.own, &mut RepairMemory::default(), other, &op.encode().unwrap(), None, now + 1, &mut m.n.rng).unwrap();
    };
    put_waiting(&m, 1, 4, &a, MAILBOX_ANSWER, 0);
    put_waiting(&m, 2, 4, &b, MAILBOX_ANSWER, 0);
    put_waiting(&m, 3, 4, &a, MAILBOX_ASK, 0);
    let same = SecretKey32::from_bytes(*out.asks[0].1.key.expose_secret());
    op(&mut m, same, 1_000);
    assert_eq!(waiting(&m), [1, 2, 3], "the same ask");
    op(&mut m, key(0x77), 1_001);
    assert_eq!(waiting(&m), [2, 3], "asked anew by another own device: a's answer alone");
    // a rotation asks all of them with new keys
    m.n.store.conn().execute("UPDATE rotation_state SET last_rotation_ms = NULL, pending_since_ms = 1 WHERE id = 1", []).unwrap();
    account::rotation_tick(&mut m.n.store, &m.n.account, now + 2, &mut m.n.rng).unwrap().expect("rotates");
    assert_eq!(waiting(&m), [3]);
    // a choice that gives b's slot away and takes b again
    put_waiting(&m, 4, 4, &b, MAILBOX_ANSWER, 0);
    syncstore::remove_contact_with_op(&mut m.n.store, &m.n.account, &a, now + 3, &mut m.n.rng).unwrap();
    assert_eq!(waiting(&m), [4], "what waits of a removed contact goes with it");
    m.n.store.conn().execute("DELETE FROM mailbox_own", []).unwrap();
    let again = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, now + 4, &mut m.n.rng).unwrap();
    assert!(again.asks.iter().any(|(c, _)| *c == b), "control");
    assert_eq!(waiting(&m), Vec::<i64>::new());
}

/// M5a §7.7: a block ends all that waits of the account. A removal does too, but while a join by a
/// new invite of it goes on, what the join waits for stays.
#[test]
fn what_waits_of_an_account_goes_with_its_block_or_removal() {
    use hp_wire::session::ctype::{ADDRESS_KEY_SET, MAILBOX_ASK, MAILBOX_RELEASE};
    for (blocks, joins) in [(true, true), (true, false), (false, true), (false, false)] {
        let mut m = me(&format!("mbs-gone-{blocks}-{joins}"), 330);
        let (a, b) = (acc(0x71), acc(0x72));
        add_contacts(&mut m, &[a, b]);
        if joins {
            m.n.store.conn().execute("INSERT INTO joining (inviter_account, link_sealed, reply_tag, state, created_ms) VALUES (?1, x'00', zeroblob(8), 2, 1)", params![&a[..]]).unwrap();
        }
        put_waiting(&m, 1, 0, &a, ADDRESS_KEY_SET, 0);
        put_waiting(&m, 2, 2, &a, 0, 0);
        put_waiting(&m, 3, 4, &a, MAILBOX_ASK, 0);
        put_waiting(&m, 4, 5, &a, MAILBOX_RELEASE, 8);
        put_waiting(&m, 5, 0, &b, ADDRESS_KEY_SET, 0);
        put_waiting(&m, 6, 1, &[0; 32], 0, 0);
        if blocks {
            syncstore::block_with_op(&mut m.n.store, Some(&m.hk), &m.n.account, &a, 1, T0, &mut m.n.rng).unwrap();
        } else {
            syncstore::remove_contact_with_op(&mut m.n.store, &m.n.account, &a, T0, &mut m.n.rng).unwrap();
        }
        let left: &[i64] = if !blocks && joins { &[1, 2, 5, 6] } else { &[5, 6] };
        assert_eq!(waiting(&m), left, "blocks {blocks}, joins {joins}");
    }
}

// ------------------------------------------------------- an `accept` that is read late (§5.2)

/// Orch (8022094850, point 2): the mailbox ends a duty whose key the owner's sets don't name 7 days
/// after its answer at the earliest, so an `accept` counts for less than 6 days after the ask.
const LATE: u64 = 6 * DAY;

/// V asked its five mailboxes at the returned time. Four accepted at once and their keys are
/// published; the fifth's answer didn't come: its account and the ask.
fn asked(name: &str, seed: u64) -> (Me, Vec<Acc>, Acc, MailboxAsk, u64) {
    let mut m = me(name, seed);
    let now_h = T0 / HOUR + 100;
    let ids = six(&mut m, now_h);
    let now = now_h * HOUR;
    let mut mem = ChoiceMemory::default();
    let mut out = mailbox_store::choose_now(&mut m.n.store, &m.hk, &m.own, &mut mem, now, &mut m.n.rng).unwrap();
    let (a, k) = out.asks.remove(0);
    for (b, k) in &out.asks {
        assert!(matches!(answer(&mut m, &mut mem, b, k.slot, true, now), AnswerOutcome::Accepted));
    }
    assert_eq!(update(&mut m, now).expect("their keys").len(), 4);
    (m, ids, a, k, now)
}

/// V was off, and is back at `now`: its contacts are seen again, and the choice hasn't run yet.
fn back(m: &mut Me, ids: &[Acc], now: u64) -> ChoiceMemory {
    for id in ids {
        mailbox_store::record_seen(&mut m.n.store, id, now, true).unwrap();
    }
    ChoiceMemory::default()
}

/// The mailbox keys of the set that a mailbox update makes at `now`, if it makes one.
fn update(m: &mut Me, now: u64) -> Option<Vec<[u8; 32]>> {
    let r = account::mailbox_update_tick(&mut m.n.store, &m.n.account, now, &mut m.n.rng).unwrap()?;
    Some(r.aks.mbox_keys.iter().map(|k| *k.expose_secret()).collect())
}

/// `(account, active, since)` of `slot`.
fn slot_of(m: &Me, slot: u8) -> Option<(Acc, bool, u64)> {
    account::current_mailboxes(&m.n.store).unwrap().iter().find(|x| x.slot == slot).map(|x| (x.account_id, x.active, x.since_ms))
}

/// V was off for ten days. The mailbox accepted on the first and ended the duty on the eighth, so
/// its `accept` and its `false` wait for V, in either order: another contact takes the slot, and the
/// key that nobody serves reaches no set.
#[test]
fn a_late_accept_and_the_false_after_it_leave_the_slot_to_another_contact() {
    for accept_first in [true, false] {
        let (mut m, ids, a, k, asked) = asked("mbs-late-both", 320);
        let now = asked + 10 * DAY;
        let mut mem = back(&mut m, &ids, now);
        let first = answer(&mut m, &mut mem, &a, k.slot, accept_first, now);
        let old = if accept_first {
            let AnswerOutcome::AskedAgain(again) = first else { panic!("too old to count: {first:?}") };
            assert_eq!((again.slot, again.key.expose_secret(), again.quota), (k.slot, k.key.expose_secret(), k.quota));
            assert_eq!(update(&mut m, now), None, "the key is not published");
            answer(&mut m, &mut mem, &a, k.slot, false, now + 1)
        } else {
            first
        };
        let AnswerOutcome::Replaced(o) = old else { panic!("it counts for the new ask: {old:?}") };
        assert_eq!(o.releases, vec![(a, k.slot)]);
        assert_eq!(o.asks.iter().map(|(b, x)| (*b, x.slot)).collect::<Vec<_>>(), vec![(ids[5], k.slot)]);
        if !accept_first {
            assert!(matches!(answer(&mut m, &mut mem, &a, k.slot, true, now + 1), AnswerOutcome::Ignored));
        }
        assert_eq!(update(&mut m, now + 2), None);
        let r = answer(&mut m, &mut mem, &ids[5], k.slot, true, now + HOUR);
        assert!(matches!(r, AnswerOutcome::Accepted), "accept first {accept_first}: {r:?}, {:?}", slot_of(&m, k.slot));
        let keys = update(&mut m, now + HOUR).expect("the other contact's key");
        assert!(keys.len() == 5 && keys.contains(o.asks[0].1.key.expose_secret()) && !keys.contains(k.key.expose_secret()));
        assert_eq!(slot_of(&m, k.slot), Some((ids[5], true, now + HOUR)));
    }
}

/// The same with the `false` lost. V would have counted on a mailbox that serves it no more.
#[test]
fn a_late_accept_whose_false_was_lost_asks_the_same_mailbox_again() {
    let (mut m, ids, a, k, asked) = asked("mbs-late-lost", 321);
    let now = asked + 10 * DAY;
    let mut mem = back(&mut m, &ids, now);
    let at = clock(&m);
    let r = answer(&mut m, &mut mem, &a, k.slot, true, now);
    let AnswerOutcome::AskedAgain(again) = r else { panic!("too old to count: {r:?}") };
    assert_eq!((again.slot, again.key.expose_secret()), (k.slot, k.key.expose_secret()));
    assert!(clock(&m) > at, "the own other devices hear of the new ask by an op");
    assert_eq!(slot_of(&m, k.slot), Some((a, false, now)), "asked from now");
    assert_eq!(update(&mut m, now), None, "the key is not published");
    // the mailbox answers the new ask
    assert!(matches!(answer(&mut m, &mut mem, &a, k.slot, true, now + HOUR), AnswerOutcome::Accepted));
    assert!(update(&mut m, now + HOUR).expect("published now").contains(k.key.expose_secret()));
    assert_eq!(slot_of(&m, k.slot), Some((a, true, now + HOUR)));
}

/// M5a §7.7: the new ask of a late `accept` and what its caller does with it are one commit. If the
/// caller's statement fails, nothing is asked, and the answer can be applied again.
#[test]
fn a_late_accept_asks_again_in_one_commit_with_its_caller() {
    let (mut m, ids, a, k, asked) = asked("mbs-late-then", 325);
    let now = asked + LATE;
    let mut mem = back(&mut m, &ids, now);
    let at = clock(&m);
    let accept = MailboxAnswer { slot: k.slot, accept: true };
    let fails = mailbox_store::on_answer_in(&mut m.n.store, &m.hk, &m.own, &mut mem, &a, &accept, now, now, &mut m.n.rng, Some(&|_, _, _, sends| {
        assert!(sends.again.is_some_and(|x| x.slot == k.slot && x.key.expose_secret() == k.key.expose_secret()), "the caller is told of the ask");
        Err(hp_identity::IdentityError::InviteNotOpen)
    }));
    assert!(fails.is_err());
    assert_eq!((clock(&m), slot_of(&m, k.slot)), (at, Some((a, false, asked))), "nothing of it is stored");
    assert!(matches!(answer(&mut m, &mut mem, &a, k.slot, true, now + 1), AnswerOutcome::AskedAgain(_)));
    assert_eq!(slot_of(&m, k.slot), Some((a, false, now + 1)));
}

/// To the millisecond, and each ask has its own six days.
#[test]
fn an_accept_counts_until_just_before_six_days_after_the_ask() {
    for (after, counts) in [(LATE - 1, true), (LATE, false), (LATE + 1, false)] {
        let (mut m, ids, a, k, asked) = asked("mbs-late-edge", 322);
        let now = asked + after;
        let mut mem = back(&mut m, &ids, now);
        let r = answer(&mut m, &mut mem, &a, k.slot, true, now);
        assert_eq!(matches!(r, AnswerOutcome::Accepted), counts, "{after}: {r:?}");
        assert_eq!(matches!(r, AnswerOutcome::AskedAgain(_)), !counts, "{after}: {r:?}");
        if !counts {
            assert!(matches!(answer(&mut m, &mut mem, &a, k.slot, true, now + LATE), AnswerOutcome::AskedAgain(_)));
            assert!(matches!(answer(&mut m, &mut mem, &a, k.slot, true, now + 2 * LATE - 1), AnswerOutcome::Accepted));
        }
    }
}

/// V's clock went back since the ask: nobody can say how old it is, so it doesn't count, and the new
/// ask has a time of the clock as it is now. Within the skew allowed anywhere it is a new ask's.
#[test]
fn an_accept_for_an_ask_from_the_future_does_not_count() {
    let skew = hp_wire::consts::PREKEY_FUTURE_SKEW.as_millis() as u64;
    for (before, counts) in [(skew, true), (skew + 1, false), (30 * DAY, false)] {
        let (mut m, _, a, k, asked) = asked("mbs-late-clock", 323);
        let mut mem = ChoiceMemory::default();
        let now = asked - before;
        let r = answer(&mut m, &mut mem, &a, k.slot, true, now);
        assert_eq!(matches!(r, AnswerOutcome::Accepted), counts, "{before}: {r:?}");
        if !counts {
            assert_eq!(slot_of(&m, k.slot), Some((a, false, now)));
            assert!(matches!(answer(&mut m, &mut mem, &a, k.slot, true, now + HOUR), AnswerOutcome::Accepted), "and that one counts");
        }
    }
}

/// The new ask is unanswered (M5a §5.2, "the first answer settles the ask"), also where an own
/// device's op had left the mark of an earlier `accept` in the row: a `false` to it counts.
#[test]
fn asking_again_clears_the_mark_of_an_earlier_accept() {
    let (mut m, ids, a, k, asked) = asked("mbs-late-mark", 324);
    m.n.store.conn().execute("UPDATE mailbox_own SET accepted = 1 WHERE slot = ?1", [k.slot]).unwrap();
    let now = asked + LATE;
    let mut mem = back(&mut m, &ids, now);
    assert!(matches!(answer(&mut m, &mut mem, &a, k.slot, true, now), AnswerOutcome::AskedAgain(_)));
    assert!(matches!(answer(&mut m, &mut mem, &a, k.slot, false, now + 1), AnswerOutcome::Replaced(_)));
}

/// Orch (8105419355, section 2): both devices of the contact answered the first ask, and V reads both
/// answers late. The first makes it ask again. The second was given to the old ask, too, by its own
/// time: it had settled the new one, and the contact's `false` to that no longer counted.
#[test]
fn a_second_late_accept_is_not_the_answer_to_the_new_ask() {
    let (mut m, ids, a, k, asked) = asked("mbs-sent-second", 326);
    let now = asked + 10 * DAY;
    let mut mem = back(&mut m, &ids, now);
    assert!(matches!(answer_sent(&mut m, &mut mem, &a, k.slot, true, asked + HOUR, now), AnswerOutcome::AskedAgain(_)));
    let r = answer_sent(&mut m, &mut mem, &a, k.slot, true, asked + 2 * HOUR, now + 1);
    assert!(matches!(r, AnswerOutcome::Ignored), "given to the first ask: {r:?}");
    assert_eq!(slot_of(&m, k.slot), Some((a, false, now)), "still asked, and nothing else changed");
    assert_eq!(update(&mut m, now + 1), None, "the key is not published");
    // the contact is at its cap by now
    let r = answer(&mut m, &mut mem, &a, k.slot, false, now + HOUR);
    let AnswerOutcome::Replaced(o) = r else { panic!("the false counts: {r:?}") };
    assert_eq!((o.releases[0], o.asks[0].0), ((a, k.slot), ids[5]));
}

/// Two own devices, both off: the other one read the old `accept` first and asked again, and its op
/// is here before this one reads its own copy of that `accept`.
#[test]
fn an_old_accept_read_after_an_own_devices_new_ask_does_not_count() {
    let (mut m, ids, a, k, asked) = asked("mbs-sent-peer", 327);
    let other = [0x5E; 16];
    m.own.current.push(other);
    let now = asked + 10 * DAY;
    let mut mem = back(&mut m, &ids, now);
    let row = hp_wire::devrecord::MailboxOwn { slot: k.slot, account_id: a, key: SecretKey32::from_bytes(*k.key.expose_secret()), state: 1, asked_ms: now, listen_until_epoch: None };
    let op = SyncOp { id: OpId { counter: 900, device_id: other }, body: SyncBody::MailboxChoice(row) };
    syncstore::receive(&mut m.n.store, &m.hk, &m.own, &mut RepairMemory::default(), other, &op.encode().unwrap(), None, now, &mut m.n.rng).unwrap();
    let r = answer_sent(&mut m, &mut mem, &a, k.slot, true, asked + HOUR, now + 1);
    assert!(matches!(r, AnswerOutcome::Ignored), "given to the first ask: {r:?}");
    assert_eq!(slot_of(&m, k.slot), Some((a, false, now)));
    assert!(matches!(answer(&mut m, &mut mem, &a, k.slot, true, now + HOUR), AnswerOutcome::Accepted), "the answer to the new one does");
}

/// To the millisecond. The mailbox's clock may be a day slow, and a `full` counts whatever its time.
#[test]
fn an_accept_counts_if_it_was_sent_at_most_a_day_before_the_ask() {
    for (before, counts) in [(0, true), (DAY, true), (DAY + 1, false), (30 * DAY, false)] {
        let (mut m, _, a, k, asked) = asked("mbs-sent-edge", 328);
        let mut mem = ChoiceMemory::default();
        let r = answer_sent(&mut m, &mut mem, &a, k.slot, true, asked - before, asked + HOUR);
        assert_eq!(matches!(r, AnswerOutcome::Accepted), counts, "{before}: {r:?}");
        assert_eq!(matches!(r, AnswerOutcome::Ignored), !counts, "{before}: {r:?}");
        if !counts {
            let r = answer_sent(&mut m, &mut mem, &a, k.slot, false, asked - before, asked + HOUR);
            assert!(matches!(r, AnswerOutcome::Replaced(_)), "{before}: {r:?}");
        }
    }
}

/// An active mailbox that a rotation asked again with a new key: an `accept` from long before that is
/// not the answer to it, also when it was sent after the first `accept` had been read (the contact's
/// other device answers the first ask late), and a `full` still counts.
#[test]
fn an_old_accept_does_not_settle_what_a_rotation_asked() {
    // days after the first accept was read: when the late one was sent; the rotation is on day 5
    for (sent_day, settles) in [(0, false), (2, false), (4, true), (5, true)] {
        let (mut m, _, a, k, asked) = asked("mbs-sent-rotation", 329);
        let mut mem = ChoiceMemory::default();
        let on = asked + HOUR;
        assert!(matches!(answer(&mut m, &mut mem, &a, k.slot, true, on), AnswerOutcome::Accepted));
        let turn = on + 5 * DAY;
        m.n.store.conn().execute("UPDATE rotation_state SET last_rotation_ms = NULL, pending_since_ms = 1 WHERE id = 1", []).unwrap();
        account::rotation_tick(&mut m.n.store, &m.n.account, turn, &mut m.n.rng).unwrap().expect("rotates");
        answer_sent(&mut m, &mut mem, &a, k.slot, true, on + sent_day * DAY, turn + 2);
        let r = answer(&mut m, &mut mem, &a, k.slot, false, turn + 3);
        assert_eq!(matches!(r, AnswerOutcome::Replaced(_)), !settles, "day {sent_day}: {r:?}");
        assert_eq!(matches!(r, AnswerOutcome::Unchanged), settles, "day {sent_day}: {r:?}");
    }
}

/// An own other device took the `accept` in time and published the key; this one was off, and reads
/// its copy late, before that device's op. Its op for the new ask makes the row an asked one there
/// too, but the key stays in the set that names it, so the mailbox goes on serving, and its next
/// `accept` makes the row active again.
#[test]
fn a_late_ask_again_by_an_own_other_device_takes_no_published_key_away() {
    let (mut m, ids, a, k, asked) = asked("mbs-late-peer", 325);
    let other = [0x5E; 16];
    m.own.current.push(other);
    let mut mem = ChoiceMemory::default();
    assert!(matches!(answer(&mut m, &mut mem, &a, k.slot, true, asked + HOUR), AnswerOutcome::Accepted));
    assert!(update(&mut m, asked + 5 * DAY).expect("published in time").contains(k.key.expose_secret()));

    let now = asked + 10 * DAY;
    let mut mem = back(&mut m, &ids, now);
    let row = hp_wire::devrecord::MailboxOwn { slot: k.slot, account_id: a, key: SecretKey32::from_bytes(*k.key.expose_secret()), state: 1, asked_ms: now, listen_until_epoch: None };
    let op = SyncOp { id: OpId { counter: 900, device_id: other }, body: SyncBody::MailboxChoice(row) };
    syncstore::receive(&mut m.n.store, &m.hk, &m.own, &mut RepairMemory::default(), other, &op.encode().unwrap(), None, now, &mut m.n.rng).unwrap();
    assert_eq!(slot_of(&m, k.slot), Some((a, false, now)), "control: asked again here too");
    assert_eq!(update(&mut m, now + DAY), None, "no set without the key");
    let set = account::own_aks(&m.n.store, &m.n.account).unwrap();
    assert!(set.mbox_keys.iter().any(|x| x.expose_secret() == k.key.expose_secret()));
    assert!(matches!(answer(&mut m, &mut mem, &a, k.slot, true, now + DAY), AnswerOutcome::Accepted));
    assert_eq!(update(&mut m, now + 2 * DAY), None, "published already");
}
