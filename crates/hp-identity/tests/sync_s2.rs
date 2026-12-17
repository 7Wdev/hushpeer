//! M5a §9.1 **S2**, the `hp-identity` half: concurrent changes on own devices that are offline
//! from each other (block against unblock, a nickname, an invite revoked against an invite
//! changed, a setting), then every op reaches every device in a random order, each one up to
//! three times. Pass: every device ends in the same state, and a concurrent block always wins.
//!
//! On `syncsm::SyncDevice`, the model the node's SQL follows (`syncstore`). `sync_fuzz.rs` covers
//! loss, reordering and the repair over many random ops; this file covers S2's own shape: a
//! shared start, one offline round of the four kinds of change on each device, then delivery with
//! duplicates and no loss (no repair needed). The draws are a fixed SplitMix64 per seed;
//! `HP_SYNC_FUZZ_SEEDS` raises the count.

use std::collections::BTreeSet;

use hp_identity::syncsm::{Item, Op, SyncDevice, Val};
use hp_wire::sync::{sync_kind, OpId};

type Dev = [u8; 16];

const OWN: [u8; 32] = [0x99; 32];
const X: [u8; 32] = [0x10; 32];
const Y: [u8; 32] = [0x11; 32];
const INVITE: [u8; 8] = [0x40; 8];
const SETTING: [u8; 1] = [1];
const T0: u64 = 1_800_000_000_000;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn chance(&mut self, pct: u64) -> bool {
        self.next() % 100 < pct
    }
}

/// Delivers `wire` (to, from, item) in a random order until it is empty; each answer goes back on
/// the wire at a random place.
fn deliver(ds: &mut [SyncDevice], ids: &[Dev], wire: &mut Vec<(usize, usize, Item)>, r: &mut Rng, now: u64) {
    let mut n = 0;
    while !wire.is_empty() {
        n += 1;
        assert!(n < 50_000, "message storm");
        let (to, from, it) = wire.remove(r.below(wire.len()));
        for (peer, out) in ds[to].recv(ids[from], &it, now).unwrap() {
            let at = r.below(wire.len() + 1);
            wire.insert(at, (ids.iter().position(|d| *d == peer).unwrap(), to, out));
        }
    }
}

/// What one run made offline, for the checks.
struct Made {
    blocks: Vec<(Vec<u8>, OpId)>,
    /// Each unblock's account and the block it names.
    unblocks: Vec<(Vec<u8>, OpId)>,
}

/// One run with `n` devices; the failures found, by name.
fn run(seed: u64, n: usize) -> Vec<String> {
    let mut r = Rng(seed.wrapping_mul(0x2545_F491_4F6C_DD1D).wrapping_add(n as u64));
    let ids: Vec<Dev> = (0..n as u8).map(|i| [0xA0 + i; 16]).collect();
    let mut ds: Vec<SyncDevice> = ids.iter().map(|&i| SyncDevice::new(i, OWN, [7; 32], &ids, &[])).collect();
    let mut now = T0;
    let mut wire = Vec::new();
    // the shared start: contacts X and Y, an invite, a setting, X blocked; everyone has it all
    let start = [
        (sync_kind::CONTACT_ADDED, X.to_vec(), Val::Opaque(vec![1])),
        (sync_kind::CONTACT_ADDED, Y.to_vec(), Val::Opaque(vec![2])),
        (sync_kind::INVITE_CREATED, INVITE.to_vec(), Val::Opaque(vec![3])),
        (sync_kind::SETTING, SETTING.to_vec(), Val::Opaque(vec![0])),
        (sync_kind::BLOCK, X.to_vec(), Val::Opaque(vec![4])),
    ];
    for (k, key, v) in start {
        now += 1_000;
        let op = ds[0].make(k, &key, v, now).unwrap();
        for to in 1..n {
            wire.push((to, 0, Item::Op(op.clone())));
        }
        deliver(&mut ds, &ids, &mut wire, &mut r, now);
    }
    // the offline round: each device makes its changes without hearing the others
    let mut made = Made { blocks: Vec::new(), unblocks: Vec::new() };
    let mut ops: Vec<(usize, Op)> = Vec::new();
    for (i, d) in ds.iter_mut().enumerate() {
        let mut mk = |d: &mut SyncDevice, k: u8, key: &[u8], v: Val, now: &mut u64| {
            *now += 1_000;
            if k == sync_kind::UNBLOCK {
                // the user's unblock: one Unblock for each Block that stands here
                for op in d.unblock(key, *now).unwrap() {
                    if let Val::Undoes(b) = op.val {
                        made.unblocks.push((key.to_vec(), b));
                    }
                    ops.push((i, op));
                }
                return;
            }
            let op = d.make(k, key, v, *now).unwrap();
            if k == sync_kind::BLOCK {
                made.blocks.push((key.to_vec(), op.id));
            }
            ops.push((i, op));
        };
        for acc in [X, Y] {
            // block against unblock: unblock what this device sees blocked, block what it sees
            // unblocked, sometimes both in turn
            for _ in 0..1 + r.below(2) {
                if !r.chance(60) {
                    continue;
                }
                if d.blocked(&acc) {
                    mk(d, sync_kind::UNBLOCK, &acc, Val::Opaque(Vec::new()), &mut now);
                } else {
                    mk(d, sync_kind::BLOCK, &acc, Val::Opaque(vec![i as u8]), &mut now);
                }
            }
            if r.chance(50) {
                mk(d, sync_kind::CONTACT_UPDATE, &acc, Val::Opaque(vec![0x60 + i as u8, r.below(9) as u8]), &mut now);
            }
        }
        match r.below(3) {
            0 => mk(d, sync_kind::INVITE_REVOKED, &INVITE, Val::Opaque(vec![i as u8]), &mut now),
            1 => mk(d, sync_kind::INVITE_CHANGED, &INVITE, Val::Opaque(vec![0x70 + i as u8]), &mut now),
            _ => {}
        }
        if r.chance(60) {
            mk(d, sync_kind::SETTING, &SETTING, Val::Opaque(vec![0x80 + i as u8]), &mut now);
        }
    }
    // back online: every op to every other device, each one to three times, in a random order
    for (from, op) in &ops {
        for to in 0..n {
            if to != *from {
                for _ in 0..1 + r.below(3) {
                    let at = r.below(wire.len() + 1);
                    wire.insert(at, (to, *from, Item::Op(op.clone())));
                }
            }
        }
    }
    now += 60_000;
    deliver(&mut ds, &ids, &mut wire, &mut r, now);

    let mut bad = Vec::new();
    // every device in the same state: the same rows and the same digests
    // (a row's `tombstone_until_ms` follows each device's own clock, so it is left out)
    let rows: BTreeSet<String> = ds.iter().map(|d| format!("{:?}", d.lww.iter().map(|(k, r)| (k, r.id, &r.val)).collect::<Vec<_>>())).collect();
    if rows.len() > 1 {
        bad.push("the sync_lww rows differ".to_string());
    }
    let dg: BTreeSet<String> = ds.iter().map(|d| format!("{:?}", d.digests().unwrap())).collect();
    if dg.len() > 1 {
        bad.push("the digests differ".to_string());
    }
    for acc in [X, Y] {
        let b: BTreeSet<bool> = ds.iter().map(|d| d.blocked(&acc)).collect();
        if b.len() > 1 {
            bad.push(format!("block state of {:02x} differs", acc[0]));
        }
        // a concurrent block always wins: a block made offline that no unblock names stands,
        // since every unblock made offline was made without knowing it
        let standing = made.blocks.iter().any(|(k, id)| k[..] == acc[..] && !made.unblocks.iter().any(|(a, b)| a[..] == acc[..] && b == id));
        if standing && !ds[0].blocked(&acc) {
            let ours = |v: &Vec<(Vec<u8>, OpId)>| v.iter().filter(|(k, _)| k[..] == acc[..]).map(|(_, id)| format!("({}, {:02x})", id.counter, id.device_id[0])).collect::<Vec<_>>().join(" ");
            bad.push(format!("a concurrent block of {:02x} lost: blocks made offline {}, unblocks naming {}", acc[0], ours(&made.blocks), ours(&made.unblocks)));
        }
    }
    bad
}

fn seeds(default: u64) -> u64 {
    std::env::var("HP_SYNC_FUZZ_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(default)
}

#[test]
fn s2_concurrent_changes_on_offline_devices_converge_and_a_concurrent_block_wins() {
    let mut fails = Vec::new();
    let n = seeds(400);
    for seed in 0..n {
        for devices in [2, 3] {
            for b in run(seed, devices) {
                fails.push(format!("seed {seed}, {devices} devices: {b}"));
            }
        }
    }
    // Found at step 8 (for orch): the devices converge, but a concurrent block can lose. §4.3's
    // rule keeps a contact blocked unless the newest `Unblock` names the newest `Block`, the
    // newest by `(counter, device_id)`. Device 1 blocks Y and unblocks it (naming its own block)
    // while device 0, offline, blocks Y with a smaller `(counter, device_id)`: the unblock names
    // the newest block, so Y ends unblocked everywhere and device 0's block is lost. §9.1 S2 asks
    // that a concurrent block always win. Not fixed here: it needs a rule change (orch).
    assert!(fails.is_empty(), "S2: {} failures in {} runs (a concurrent block lost under §4.3's newest-block rule, see above): {fails:#?}", fails.len(), n * 2);
}
