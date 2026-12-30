//! Convergence fuzz of the lost-op repair (M5a §4.4), a port of the Stand-in's
//! `reference/session/sync_fuzz.py` onto `syncsm::SyncDevice`: three own devices make random ops
//! over links that lose and reorder, then get quiet days with no loss. All must end with equal
//! digests, blocks, contacts and own address key set. With gaps of up to 95 days, only the known
//! residue may remain (§4.4: a kind 4 or 11 digest that differs for good, nothing else).
//!
//! The random draws are this file's own (a fixed SplitMix64 per seed), so the runs differ from the
//! Python ones; the rules and the shape of each run are the same. Seeds are few in a debug build;
//! `HP_SYNC_FUZZ_SEEDS` raises the count.

use std::collections::{BTreeMap, BTreeSet};

use hp_identity::syncsm::{Item, SyncDevice, Val};
use hp_wire::sync::{OpId, DIGEST_KINDS};

type Dev = [u8; 16];

const H: u64 = 3_600_000;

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
    fn pick<T: Clone>(&mut self, v: &[T]) -> T {
        v[self.below(v.len())].clone()
    }
    fn chance(&mut self, p: f64) -> bool {
        ((self.next() >> 11) as f64 / (1u64 << 53) as f64) < p
    }
    fn bytes(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.next() as u8).collect()
    }
}

const OWN: [u8; 32] = [0x99; 32];

fn acc() -> [Vec<u8>; 3] {
    [vec![0x10; 32], vec![0x11; 32], vec![0x12; 32]]
}

fn inv() -> [Vec<u8>; 3] {
    [vec![0x40; 8], vec![0x41; 8], vec![0x42; 8]]
}

struct Opts {
    days: u64,
    gaps: &'static [u64],
}

const NORMAL: Opts = Opts { days: 6, gaps: &[60_000, H / 2, 2 * H, 30 * H] };
const LONG: Opts = Opts { days: 8, gaps: &[60_000, 2 * H, 30 * H, 95 * 24 * H] };

/// One run; the failures found, by name.
fn run(seed: u64, steps: usize, o: &Opts) -> Vec<String> {
    let mut r = Rng(seed.wrapping_mul(0x1000_0001).wrapping_add(steps as u64));
    let ids: Vec<Dev> = (0..3u8).map(|i| [0xA0 + i; 16]).collect();
    let mut ds: Vec<SyncDevice> = ids.iter().map(|&i| SyncDevice::new(i, OWN, [7; 32], &ids, &[])).collect();
    let mut now: u64 = 1_800_000_000_000;
    let mut wire: Vec<(usize, usize, Item)> = Vec::new();
    let ix = |d: &Dev| ids.iter().position(|x| x == d).unwrap();

    fn post(wire: &mut Vec<(usize, usize, Item)>, from: usize, outs: Vec<(Dev, Item)>, ix: &dyn Fn(&Dev) -> usize) {
        for (to, it) in outs {
            wire.push((ix(&to), from, it));
        }
    }
    let deliver = |ds: &mut Vec<SyncDevice>, wire: &mut Vec<(usize, usize, Item)>, r: &mut Rng, lossy: bool, now: u64| {
        let mut n = 0;
        while !wire.is_empty() {
            n += 1;
            assert!(n < 20_000, "message storm");
            let k = if lossy { r.below(wire.len()) } else { 0 };
            let (to, from, it) = wire.remove(k);
            if lossy && r.chance(0.3) {
                continue;
            }
            let outs = ds[to].recv(ids[from], &it, now).unwrap();
            post(wire, to, outs, &ix);
        }
    };

    // the newest Block that the user made of each account
    let mut newest: BTreeMap<Vec<u8>, OpId> = BTreeMap::new();
    for _ in 0..steps {
        now += r.pick(o.gaps);
        let di = r.below(3);
        let a = r.pick(&acc());
        let k = r.pick(&[1u8, 1, 2, 3, 4, 5, 6, 7, 8, 8, 9, 10, 11, 13]);
        let d = &mut ds[di];
        let have = d.lww.contains_key(&(1, a.clone()));
        let v = Val::Opaque(vec![r.below(99) as u8]);
        match k {
            1 if !have && !d.blocked(&a) => drop(d.make(1, &a, v, now).unwrap()),
            3 if have => drop(d.make(3, &a, v, now).unwrap()),
            4 if have => drop(d.make(4, &a, v, now).unwrap()),
            5 if !d.blocked(&a) => {
                let id = d.make(5, &a, v, now).unwrap().id;
                let e = newest.entry(a.clone()).or_insert(id);
                *e = (*e).max(id);
            }
            6 if d.blocked(&a) => {
                drop(d.unblock(&a, now).unwrap());
            }
            2 if have => {
                let mut key = a.clone();
                key.extend_from_slice(&r.pick(&ids));
                drop(d.make(2, &key, v, now).unwrap());
            }
            7 => {
                let (mv, av) = match d.lww.get(&(7, OWN.to_vec())).map(|row| row.val.clone()) {
                    Some(Val::Aks { manifest_version, aks_version, .. }) => (manifest_version, aks_version),
                    _ => (1, 0),
                };
                let set = r.bytes(318);
                drop(d.make(7, &OWN, Val::Aks { manifest_version: mv, aks_version: av + 1, set }, now).unwrap());
            }
            8..=11 => {
                let t = r.pick(&inv());
                let hi = d.lww.contains_key(&(8, t.clone()));
                if (k == 8) != hi && !(k == 8 && d.lww.contains_key(&(11, t.clone()))) {
                    let mut key = t.clone();
                    if k == 10 {
                        key.extend_from_slice(&[0, 0, 0, r.below(3) as u8]);
                    }
                    drop(d.make(k, &key, v, now).unwrap());
                }
            }
            13 => drop(d.make(13, &[1], v, now).unwrap()),
            _ => {}
        }
        // a link between two devices comes up, then goes
        let x = r.below(3);
        let y = (x + 1 + r.below(2)) % 3;
        let o = ds[x].link_up(ids[y], now).unwrap();
        post(&mut wire, x, o, &ix);
        let o = ds[y].link_up(ids[x], now).unwrap();
        post(&mut wire, y, o, &ix);
        deliver(&mut ds, &mut wire, &mut r, true, now);
        ds[x].link_down(&ids[y]);
        ds[y].link_down(&ids[x]);
    }
    // all links up, nothing lost
    for (x, d) in ds.iter_mut().enumerate() {
        for (y, peer) in ids.iter().enumerate() {
            if x != y {
                let o = d.link_up(*peer, now).unwrap();
                post(&mut wire, x, o, &ix);
            }
        }
    }
    deliver(&mut ds, &mut wire, &mut r, false, now);
    for h in 0..24 * o.days {
        now += H;
        for (x, d) in ds.iter_mut().enumerate() {
            let o = d.tick(now).unwrap();
            post(&mut wire, x, o, &ix);
            if h % 24 == 0 {
                let o = d.trigger(now).unwrap();
                post(&mut wire, x, o, &ix);
            }
        }
        deliver(&mut ds, &mut wire, &mut r, false, now);
    }
    let mut bad = Vec::new();
    let sets: Vec<Option<Val>> = ds.iter().map(|d| d.lww.get(&(7, OWN.to_vec())).map(|row| row.val.clone())).collect();
    if sets.iter().any(|x| *x != sets[0]) {
        bad.push("own key set differs".to_string());
    }
    let dg: Vec<_> = ds.iter().map(|d| d.digests().unwrap()).collect();
    for (i, k) in DIGEST_KINDS.iter().enumerate() {
        if dg.iter().any(|d| d.digests[i] != dg[0].digests[i]) {
            bad.push(format!("digest of kind {k} differs"));
        }
    }
    let blocks: BTreeSet<Vec<bool>> = ds.iter().map(|d| acc().iter().map(|a| d.blocked(a)).collect()).collect();
    if blocks.len() > 1 {
        bad.push("blocks differ".to_string());
    }
    let contacts: BTreeSet<Vec<bool>> = ds.iter().map(|d| acc().iter().map(|a| d.lww.contains_key(&(1, a.clone()))).collect()).collect();
    if contacts.len() > 1 {
        bad.push("contacts differ".to_string());
    }
    for d in &ds {
        for a in acc() {
            // a contact is who has a row and isn't blocked: equal digests are equal contacts
            let row = d.lww.get(&(1, a.clone()));
            if d.contacts.contains(&a) != (row.is_some() && !d.blocked(&a)) {
                bad.push("a contact without its row, or a row without its contact".to_string());
            }
            // and the user added them after the last block, also once that is undone
            if let (true, Some(row), Some(b)) = (d.contacts.contains(&a), row, newest.get(&a))
                && row.id < *b
            {
                bad.push("a contact from before a block".to_string());
            }
        }
    }
    bad
}

fn seeds(default: u64) -> u64 {
    std::env::var("HP_SYNC_FUZZ_SEEDS").ok().and_then(|s| s.parse().ok()).unwrap_or(default)
}

#[test]
fn own_devices_converge_after_loss_and_reordering() {
    let mut fails = Vec::new();
    let n = seeds(150);
    for seed in 0..n {
        for steps in [6, 12, 40] {
            for b in run(seed, steps, &NORMAL) {
                fails.push(format!("seed {seed} steps {steps}: {b}"));
            }
        }
    }
    assert!(fails.is_empty(), "{} of {} runs failed: {fails:#?}", fails.len(), n * 3);
}

/// Gaps of up to 95 days: removals shrink to `sync_gone`, and the only thing allowed to differ is
/// the known residue, a kind 4 or 11 digest (§4.4).
#[test]
fn after_long_gaps_only_the_known_residue_remains() {
    let mut fails = Vec::new();
    let mut residue = 0;
    let n = seeds(60);
    for seed in 0..n {
        for steps in [6, 12, 40] {
            for b in run(seed, steps, &LONG) {
                if b == "digest of kind 4 differs" || b == "digest of kind 11 differs" {
                    residue += 1;
                } else {
                    fails.push(format!("seed {seed} steps {steps}: {b}"));
                }
            }
        }
    }
    assert!(fails.is_empty(), "{fails:#?}");
    eprintln!("long gaps: {} runs, {residue} with the kind 4 or 11 residue", n * 3);
}
