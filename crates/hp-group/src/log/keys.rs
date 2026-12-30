//! Whose key signed an operation (layouts §4.3).
//!
//! Whoever gives power says whose keys it goes to, so for each operation some earlier one has the
//! list that counts for its author: which one that is, [`super::rules`] says. What follows from a
//! list, with the author's own `Devices` and with what devices have said of themselves in
//! sessions, is worked out here. It hangs on no verdict.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

use super::graph::Log;
use super::op::{AccountId, Body, DeviceId, KeyHash, OpHash};

/// What this device knows of somebody's devices beside the log.
pub trait Keys {
    /// The key for operations that a device has told in a session, in its `Hello`. It has the last
    /// word on that device, whatever the log says.
    fn said(&self, account: &AccountId, device: &DeviceId) -> Option<KeyHash>;

    /// Whether the account's manifest names the device, among its devices or its revoked ones. If
    /// there's no manifest that does yet, no key counts for the device.
    fn in_manifest(&self, account: &AccountId, device: &DeviceId) -> bool;

    /// Whether the manifest that a `Devices` goes with is here, signed by the account's key, and
    /// names the same devices and the same revoked ones. Until then the `Devices` has no effect:
    /// a key of the group alone can't add or revoke a device.
    fn manifest_agrees(&self, devices: &OpHash) -> bool;
}

/// A list of keys for one account.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub(super) struct List {
    /// Two keys for one device, if two promotions beside each other name them.
    pub keys: BTreeSet<(DeviceId, KeyHash)>,
    /// It's from a `Devices` signed with a join key: nothing of it counts once a session
    /// contradicts any of it.
    pub joined: bool,
}

impl List {
    pub fn of<'k>(keys: impl IntoIterator<Item = &'k (DeviceId, KeyHash)>) -> List {
        List { keys: keys.into_iter().copied().collect(), joined: false }
    }
}

/// What follows from a list.
pub(super) struct Follows {
    list: BTreeMap<DeviceId, Vec<KeyHash>>,
    /// The account's `Devices` that count: their key does by what each itself has seen, and it
    /// hasn't seen its own device revoked. Ascending.
    count: Vec<usize>,
    /// For each device the `Devices` that name a key for it, in the order in which they came.
    named: BTreeMap<DeviceId, Vec<(usize, KeyHash)>>,
    /// The devices of the list as it is, also where a session has contradicted it.
    listed: BTreeSet<DeviceId>,
}

/// The keys of one log, for as long as it's judged.
pub(super) struct Whose<'a, K> {
    log: &'a Log,
    keys: &'a K,
    /// For each operation, if it's a `Devices` with a manifest, its place in the order in which they
    /// came.
    came: Vec<Option<usize>>,
    /// The first `Devices` that came of those signed with a join key that somebody made for its
    /// author, and that have seen that `Add`. A join key signs this one and no other.
    joined: BTreeMap<(usize, KeyHash), usize>,
    known: RefCell<BTreeMap<(usize, List), Rc<Follows>>>,
}

impl<'a, K: Keys> Whose<'a, K> {
    pub fn new(log: &'a Log, keys: &'a K) -> Self {
        let mut order = log.came(|b| matches!(b, Body::Devices { .. }));
        order.retain(|&d| keys.manifest_agrees(&log.nodes[d].op.hash));
        let mut joined = BTreeMap::new();
        for &d in &order {
            let (x, Body::Devices { join_key: Some(j), .. }) = (log.nodes[d].author, &log.nodes[d].op.body) else { continue };
            if !joined.contains_key(&(x, *j)) && log.about[x].iter().any(|&a| log.sees(d, a) && join_key(log, a, x) == Some(*j)) {
                joined.insert((x, *j), d);
            }
        }
        let mut came = vec![None; log.nodes.len()];
        for (i, d) in order.into_iter().enumerate() {
            came[d] = Some(i);
        }
        Whose { log, keys, came, joined, known: RefCell::default() }
    }

    /// The list of the first `Devices` that came with the join key of one of these `Add`s of `x`.
    pub fn list_of_newcomer(&self, x: usize, adds: impl Iterator<Item = usize>) -> List {
        let first = adds
            .filter_map(|a| self.joined.get(&(x, join_key(self.log, a, x)?)).filter(|&&d| self.log.sees(d, a)).copied())
            .min_by_key(|&d| self.came[d]);
        match first.map(|d| &self.log.nodes[d].op.body) {
            Some(Body::Devices { keys, .. }) => List { joined: true, ..List::of(keys) },
            _ => List { joined: true, ..List::default() },
        }
    }

    pub fn follows(&self, x: usize, list: &List) -> Rc<Follows> {
        let at = (x, list.clone());
        if let Some(f) = self.known.borrow().get(&at) {
            return f.clone();
        }
        let f = Rc::new(self.work_out(x, list));
        self.known.borrow_mut().insert(at, f.clone());
        f
    }

    fn work_out(&self, x: usize, list: &List) -> Follows {
        let id = &self.log.accounts[x];
        let mut f = Follows {
            list: BTreeMap::new(),
            count: Vec::new(),
            named: BTreeMap::new(),
            listed: list.keys.iter().map(|(d, _)| *d).collect(),
        };
        let contradicted = |(d, k): &(DeviceId, KeyHash)| self.keys.said(id, d).is_some_and(|s| s != *k);
        if !(list.joined && list.keys.iter().any(contradicted)) {
            for (d, k) in &list.keys {
                f.list.entry(*d).or_default().push(*k);
            }
        }
        // those that one has seen have smaller numbers
        for &d in &self.log.devices[x] {
            let own = &self.log.nodes[d].op.device;
            if self.came[d].is_none() || !self.signed(&f, x, d) || self.revoked(&f, x, own, |r| self.log.sees(d, r)) {
                continue;
            }
            f.count.push(d);
            let Body::Devices { keys, .. } = &self.log.nodes[d].op.body else { continue };
            for (device, k) in keys {
                let all = f.named.entry(*device).or_default();
                let place = if all.last().is_none_or(|(e, _)| self.came[*e] < self.came[d]) {
                    all.len()
                } else {
                    all.partition_point(|(e, _)| self.came[*e] < self.came[d])
                };
                all.insert(place, (d, *k));
            }
        }
        f
    }

    /// Whether the key of `o`, an operation by `x`, follows, by what `o` has seen.
    pub fn signed(&self, f: &Follows, x: usize, o: usize) -> bool {
        let op = &self.log.nodes[o].op;
        self.of(f, x, &op.device, |d| self.log.sees(o, d)).contains(&op.key)
    }

    /// The keys that count for a device, from the `Devices` that were seen.
    fn of(&self, f: &Follows, x: usize, device: &DeviceId, seen: impl Fn(usize) -> bool) -> Vec<KeyHash> {
        let id = &self.log.accounts[x];
        if !self.keys.in_manifest(id, device) {
            return Vec::new();
        }
        if let Some(k) = self.keys.said(id, device) {
            return vec![k];
        }
        if let Some(k) = f.list.get(device) {
            return k.clone();
        }
        let first = f.named.get(device).and_then(|all| all.iter().find(|(d, _)| seen(*d)));
        first.map(|(_, k)| *k).into_iter().collect()
    }

    /// Whether a `Devices` that counts and was seen revokes the device.
    pub fn revoked(&self, f: &Follows, x: usize, device: &DeviceId, seen: impl Fn(usize) -> bool) -> bool {
        self.revocations(f, x, device).any(seen)
    }

    /// Whether a `Devices` counts by this list.
    pub fn counts(&self, f: &Follows, d: usize) -> bool {
        f.count.binary_search(&d).is_ok()
    }

    /// The `Devices` that revoke a device and count.
    pub fn revocations<'f>(&'f self, f: &'f Follows, x: usize, device: &DeviceId) -> impl Iterator<Item = usize> + 'f {
        let all = self.log.revokes.get(&(x, *device)).map_or(&[][..], Vec::as_slice);
        all.iter().copied().filter(|&d| self.counts(f, d))
    }

    /// The keys that count for an operation written now, ascending, without revoked devices, and
    /// without those that no operation names, also if a session has told their key.
    pub fn now(&self, f: &Follows, x: usize) -> Vec<(DeviceId, KeyHash)> {
        let devices: BTreeSet<&DeviceId> = f.listed.iter().chain(f.named.keys()).collect();
        let left = devices.into_iter().filter(|d| !self.revoked(f, x, d, |_| true));
        left.flat_map(|d| self.of(f, x, d, |_| true).into_iter().map(move |k| (*d, k))).collect()
    }
}

/// The join key that operation `a` has for `x`, if it's an `Add` of `x`.
fn join_key(log: &Log, a: usize, x: usize) -> Option<KeyHash> {
    match &log.nodes[a].op.body {
        Body::Add { people } => people.iter().find(|p| p.account == log.accounts[x]).map(|p| p.join_key),
        _ => None,
    }
}
