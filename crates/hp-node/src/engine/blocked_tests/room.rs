//! M1a §2.9: on a full disk, what strangers left here makes room first.

use super::*;
use hp_route::store::ITEM_SIZE;
use hp_wire::consts::{RELAY_CAP_RISE_EVERY, STORE_RESERVE};
use hp_wire::{BundleFields, BundleKind, Payload};

const MIB: u64 = 1 << 20;
const RISE: u64 = RELAY_CAP_RISE_EVERY.as_millis() as u64;

/// A stranger's bundle, `n` of its kind, that ends `hours` from `now`.
fn bundle(n: u32, now: u64, hours: u32) -> Bundle {
    let mut tags = [[0x5A; 8]; 5];
    for (i, t) in tags.iter_mut().enumerate() {
        t[..4].copy_from_slice(&n.to_be_bytes());
        t[4] = i as u8;
    }
    let expiry = (now / 60_000) as u32 + hours * 60;
    Bundle::new(BundleKind::Msg, BundleFields { priority: 2, hops_left: 32, copies: 8, expiry, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new([7; 408])) }).unwrap()
}

/// The row of `b` in `relay.db` (`Router::persist_changes`).
fn row(b: &Bundle) -> Vec<u8> {
    [&[1, 8, 0][..], &b.expiry().to_be_bytes(), &b.encode()[..]].concat()
}

impl Node {
    /// The node starts again with `mib` MiB of strangers' bundles, some for the contact whose mailbox
    /// it is, and a piece of a backup.
    fn left_by_strangers(&mut self, owner: &[u8; 32], mib: u64, now: u64) {
        let n = (mib * MIB / ITEM_SIZE) as u32;
        let many: Vec<Bundle> = (0..n).map(|i| bundle(i, now, 2 + i % 60)).collect();
        let waiting: Vec<Bundle> = (0..500).map(|i| bundle(n + i, now, 70)).collect();
        let r = self.live().store.relay();
        let carried = r.ensure_bucket(BucketKind::Carried, b"", 512 * MIB).unwrap();
        let mailbox = r.ensure_bucket(BucketKind::Mailbox, owner, 100 * MIB).unwrap();
        for (k, bucket, part) in many.chunks(5000).map(|p| (0, carried, p)).chain([(1, mailbox, &waiting[..])]) {
            let rows: Vec<Vec<u8>> = part.iter().map(row).collect();
            let ops: Vec<RelayOp> = part
                .iter()
                .zip(&rows)
                .map(|(b, bytes)| RelayOp::Put { bucket, item_id: b.bundle_id(), rank: 0, arrival_ms: now + k, expires_ms: u64::from(b.expiry()) * 60_000, bytes })
                .collect();
            assert_eq!(r.apply(&ops).unwrap(), 0);
        }
        assert!(r.store_set(owner, MIB, hp_identity::backup::week_of(now) as u32, now, &[1; 16], &[([4; 8], vec![5; 3000])], now, now + 90 * 86_400_000).unwrap().0);
        self.restart();
        assert_eq!(self.live().router.stores().relay_bytes(), u64::from(n) * ITEM_SIZE);
        self.live().store.checkpoint(0).unwrap();
        self.events();
    }
    /// `n` new bundles that strangers bring now; the router takes them, `relay.db` not yet.
    fn brought(&mut self, n: u32, now: u64) -> Vec<[u8; 16]> {
        let live = self.e.live.as_mut().unwrap();
        (0..n)
            .map(|i| {
                let mut b = bundle(0xFFFF_0000 + i, now, 71);
                b.set_postage_nonce(hp_crypto::postage_mint(b.bundle_id(), POSTAGE_BITS_MSG).unwrap());
                let id = *b.bundle_id();
                live.router.step(RIn::OracleBundle { bundle: b }, now, &mut *self.e.plat.rng);
                id
            })
            .collect()
    }
    fn relay_len(&self) -> u64 {
        std::fs::metadata(self.e.cfg.dir.join("relay.db")).unwrap().len()
    }
    /// What the router and `relay.db` hold for strangers; the same.
    fn carried(&mut self) -> BTreeSet<[u8; 16]> {
        let live = self.live();
        let rows: BTreeSet<[u8; 16]> = live.store.relay().carried().unwrap().into_iter().map(|c| c.1).collect();
        assert!(rows.iter().all(|id| live.router.stores().held.contains_key(id)));
        assert_eq!(rows.len() as u64 * ITEM_SIZE, live.router.stores().relay_bytes(), "the router and relay.db agree");
        live.store.relay().check_invariant().unwrap();
        rows
    }
    fn kept(&mut self, now: u64) -> (usize, bool, usize) {
        let live = self.live();
        let r = live.store.relay();
        (r.items(BucketKind::Mailbox).unwrap().len(), r.piece_by_tag(&[4; 8], now).unwrap().is_some(), live.router.stores().used_mailbox_total as usize / ITEM_SIZE as usize)
    }
}

/// M writes until the disk is full and what strangers left has made room.
fn write_until_emptied(p: &mut Pair) {
    let (e, _) = p.ids();
    for n in 1..4000 {
        p.m.says(&e, &format!("text {n}"));
        let texts = p.m.texts().len();
        p.m.e.commit_and_release();
        if p.m.live().relay_room.low.is_some() {
            assert_eq!(p.m.texts().len(), texts + 1, "the text that found the disk full is stored");
            return;
        }
    }
    panic!("never full");
}

/// The stand-in, 8116574800, point 3: strangers' bundles took a phone's last room, and then the
/// user's own messages stopped.
fn strangers_make_room(p: &mut Pair, mib: u64, fill: impl Fn(&mut Pair, bool)) {
    let (e, _) = p.ids();
    let now = p.clock.now_ms();
    p.unlink(7);
    p.m.left_by_strangers(&e, mib, now);
    let all = p.m.carried();
    let order: BTreeMap<_, _> = p.m.live().router.stores().held.iter().map(|(id, h)| (*id, h.key())).collect();
    let kept = p.m.kept(now);
    assert_eq!(kept, (500, true, 500));
    assert!(p.m.live().store.has_reserve());
    let before = p.m.relay_len();
    fill(p, true);
    write_until_emptied(p);
    // nobody notices
    assert!(p.m.events().iter().all(|e| !matches!(e, Event::StorageBlocked { .. } | Event::Error { .. })));
    assert!(p.m.live().blocked.is_none() && p.m.live().store.has_reserve());
    let (left, after) = (p.m.carried(), p.m.relay_len());
    let cap = p.m.live().relay_room.cap();
    assert!(cap >= STORE_RESERVE && cap <= (mib * MIB / 9).max(STORE_RESERVE), "{cap}");
    assert_eq!(left.len() as u64, cap / ITEM_SIZE, "down to the lower cap, no further");
    assert!(before - after > (all.len() - left.len()) as u64 * 520, "the file itself is smaller: {before}, {after}");
    let lowest = left.iter().map(|id| order[id]).min().unwrap();
    assert!(all.difference(&left).all(|id| order[id] < lowest), "the lowest go, as in every full store");
    assert!(left.is_subset(&all) && p.m.kept(now) == kept, "mailbox buckets and pieces stay");
    // over a restart, and strangers don't fill it again
    p.m.restart();
    assert_eq!(p.m.carried(), left);
    assert_eq!((p.m.live().relay_room.cap(), p.m.live().router.quotas().relay), (cap, cap));
    assert_eq!(p.m.kept(now), kept);
    fill(p, false);
    p.up(8);
    p.until("M's texts at E", |p| own_arrived(&mut p.m));
}

#[test]
fn what_strangers_left_makes_room_on_a_full_disk() {
    let mut p = linked_pair("b-strangers", 641);
    strangers_make_room(&mut p, 44, |p, on| p.m.live().store.fill_disk_for_test(on));
}

/// The same on a disk that is really full (`a_disk_that_is_really_full`), some 150 MiB.
#[test]
#[ignore = "needs a small file system of its own (HP_SMALL_DISK, and TMPDIR on it)"]
fn what_strangers_left_makes_room_on_a_disk_that_is_really_full() {
    let dir = std::path::PathBuf::from(std::env::var_os("HP_SMALL_DISK").expect("HP_SMALL_DISK"));
    assert!(std::env::temp_dir().starts_with(&dir), "TMPDIR must lie on it");
    let mut p = linked_pair("b-strangers-real", 651);
    strangers_make_room(&mut p, 44, |_, on| fill_disk(&dir, on));
}

/// What strangers bring finds the disk full, not the user: they make the room themselves.
#[test]
fn a_strangers_bundle_that_finds_the_disk_full_makes_the_room() {
    let mut p = linked_pair("b-strangers2", 661);
    let (e, _) = p.ids();
    let now = p.clock.now_ms();
    p.unlink(7);
    p.m.left_by_strangers(&e, 12, now);
    p.m.live().store.relay().fill_for_test(true).unwrap();
    // the reserve was used before: it is made again from what comes back
    assert!(p.m.live().store.free_reserve());
    let new = p.m.brought(12, now);
    p.m.e.store_and_flush(now);
    assert!(!p.m.live().relay_behind && p.m.live().blocked.is_none() && p.m.events().is_empty());
    assert!(p.m.live().store.has_reserve());
    let left = p.m.carried();
    assert!(left.len() as u64 == STORE_RESERVE / ITEM_SIZE && new.iter().all(|id| left.contains(id)), "{}", left.len());
    assert_eq!(p.m.kept(now), (500, true, 500));
}

/// The end of a process waits as long as the engine gets something done (`EventReceiver`'s drop). An
/// emptying is one step of the engine and can take longer than that patience, on an old phone say, but
/// none of its parts does (orch, issue #1, 8196200267).
#[test]
fn the_end_waits_for_an_emptying_that_takes_longer_than_its_patience() {
    const PATIENCE: Duration = Duration::from_secs(3);
    let mut p = linked_pair("b-strangers7", 711);
    let (e, _) = p.ids();
    let now = p.clock.now_ms();
    p.unlink(7);
    p.m.left_by_strangers(&e, 12, now);
    p.m.live().store.relay().fill_for_test(true).unwrap();
    assert!(p.m.live().store.free_reserve());
    p.m.live().relay_room.part_takes = Duration::from_millis(700);
    p.m.brought(12, now);
    // the engine's thread, as whoever drops the receiver sees it
    let (end, ended) = std::sync::mpsc::channel::<()>();
    let engine = std::thread::spawn(move || {
        let _ = ended.recv();
    });
    let steps = p.m.e.steps();
    let waits = std::thread::spawn(move || crate::wait_for_end(engine, &steps, PATIENCE));
    let t0 = std::time::Instant::now();
    p.m.e.store_and_flush(now);
    let took = t0.elapsed();
    drop(end);
    assert!(took > PATIENCE, "{took:?}");
    assert!(waits.join().unwrap(), "given up in the middle of the emptying");
    assert!(p.m.live().relay_room.low.is_some() && p.m.live().blocked.is_none());
}

/// The node stopped in the middle of the emptying, so it holds more than its cap: all of it is there
/// again, and it takes one for one, in the router as in `relay.db`.
#[test]
fn a_stop_in_the_middle_leaves_more_than_the_cap_and_no_growth() {
    let mut p = linked_pair("b-strangers6", 701);
    let (e, _) = p.ids();
    let now = p.clock.now_ms();
    p.unlink(7);
    p.m.left_by_strangers(&e, 8, now);
    p.m.live().store.relay().set_low_cap(Some((4 * MIB, now))).unwrap();
    let all = p.m.carried();
    p.m.restart();
    assert_eq!((p.m.carried(), p.m.live().relay_room.cap()), (all.clone(), 4 * MIB));
    let mut b = bundle(u32::MAX, now, 71);
    b.set_postage_nonce(hp_crypto::postage_mint(b.bundle_id(), POSTAGE_BITS_MSG).unwrap());
    let live = p.m.e.live.as_mut().unwrap();
    live.router.step(RIn::OracleBundle { bundle: b.clone() }, now, &mut *p.m.e.plat.rng);
    p.m.e.store_and_flush(now);
    let new = p.m.carried();
    assert!(new.len() == all.len() && new.contains(b.bundle_id()));
}

/// The emptying fails: the reserve is used as before, and nothing is lost by it. It is tried again
/// while the disk is full.
#[test]
fn an_emptying_that_fails_leaves_the_reserve() {
    let mut p = linked_pair("b-strangers3", 671);
    let (e, _) = p.ids();
    let now = p.clock.now_ms();
    p.unlink(7);
    p.m.left_by_strangers(&e, 12, now);
    let (all, before) = (p.m.live().store.relay().carried().unwrap().len(), p.m.relay_len());
    p.m.live().store.relay().fail_writes_for_test(true).unwrap();
    p.m.live().store.fill_disk_for_test(true);
    write_until_emptied(&mut p);
    assert!(p.m.live().disk_full() && !p.m.live().store.has_reserve() && p.m.live().unwritten.is_none());
    assert_eq!(blocked_events(&p.m.events()), [true]);
    assert_eq!(p.m.live().store.relay().carried().unwrap().len(), all);
    // writable again: at the next try for a reserve
    p.m.live().store.relay().fail_writes_for_test(false).unwrap();
    p.clock.0.fetch_add(31_000, Ordering::Relaxed);
    p.m.turn(Vec::new());
    assert_eq!(p.m.carried().len() as u64, STORE_RESERVE / ITEM_SIZE);
    assert!(before - p.m.relay_len() > (all as u64 - STORE_RESERVE / ITEM_SIZE) * 520);
    p.m.live().store.fill_disk_for_test(false);
    p.clock.0.fetch_add(31_000, Ordering::Relaxed);
    p.up(8);
    p.until("M's texts at E", |p| own_arrived(&mut p.m));
    assert_eq!(blocked_events(&p.m.events()), [false]);
}

/// A little that could be given back is left where it is: the disk would be full again at once, and
/// a stranger who brings it back would make this device write without end.
#[test]
fn a_small_store_is_not_emptied() {
    let mut p = linked_pair("b-strangers4", 681);
    let (e, _) = p.ids();
    let now = p.clock.now_ms();
    p.unlink(7);
    p.m.left_by_strangers(&e, 7, now);
    let all = p.m.carried();
    p.m.live().store.fill_disk_for_test(true);
    for n in 0..4000 {
        p.m.says(&e, &format!("text {n}"));
        p.m.e.commit_and_release();
        if p.m.live().disk_full() {
            break;
        }
    }
    assert!(p.m.live().disk_full() && p.m.live().relay_room.low.is_none());
    assert_eq!(p.m.carried(), all);
}

/// The lower cap comes up by itself, over a restart too: to twice as much a day, and where the
/// platform tells the free disk, not over a tenth of it. Lowered, it drops nothing.
#[test]
fn the_lower_cap_comes_up_again() {
    let mut p = linked_pair("b-strangers5", 691);
    let platform = crate::duty::relay_quota(false);
    let mut t = p.clock.now_ms() + 1000;
    let live = p.m.live();
    let low = Some((4 * MIB, t + 9 * RISE));
    live.store.relay().set_low_cap(low).unwrap();
    p.m.restart();
    let live = p.m.live();
    let caps = |live: &mut Live| (live.relay_room.cap(), live.router.quotas().relay, live.store.relay().low_cap().unwrap().map(|l| l.0));
    assert_eq!(caps(live), (4 * MIB, 4 * MIB, Some(4 * MIB)));
    // it was set by a clock that ran ahead: the day begins now
    live.raise_relay_cap(|| None, t);
    live.raise_relay_cap(|| None, t + RISE - 1);
    assert_eq!(caps(live).0, 4 * MIB, "not within a day");
    t += RISE;
    live.raise_relay_cap(|| None, t);
    assert_eq!(caps(live), (8 * MIB, 8 * MIB, Some(8 * MIB)));
    // 100 MiB free
    t += RISE;
    live.raise_relay_cap(|| Some(100 * MIB), t);
    let cap = caps(live).0;
    assert!((10 * MIB..11 * MIB).contains(&cap), "a tenth: {cap}");
    t += RISE;
    live.raise_relay_cap(|| Some(0), t);
    assert_eq!(caps(live).0, cap, "never lower");
    for want in [2 * cap, 4 * cap, 8 * cap, 16 * cap] {
        t += RISE;
        live.raise_relay_cap(|| Some(u64::MAX), t);
        assert_eq!(caps(live).0, want);
    }
    t += RISE;
    live.raise_relay_cap(|| None, t);
    assert_eq!(caps(live), (platform, platform, None), "the platform's again");
}
