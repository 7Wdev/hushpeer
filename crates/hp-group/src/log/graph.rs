//! The operations of a group and what each has seen (§6.3, "Words used").

use std::collections::{BTreeMap, BTreeSet};

use super::mask::Seen;
use super::op::{AccountId, Body, DeviceId, Op, OpHash};

/// Operations that wait for a parent, in one group (layouts §6, `grp_waiting`).
pub const WAITING_MAX: usize = 256;
/// Their bytes together.
pub const WAITING_BYTES_MAX: usize = 1 << 20;
/// Parents of an operation (layouts §4.1).
const PARENTS_MAX: usize = 8;

/// What became of an operation that the log was given.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Inserted {
    /// It's in, and with it those that had waited for it, in this order.
    Joined(Vec<OpHash>),
    /// These parents of it aren't here. It waits.
    Waits(Vec<OpHash>),
    /// It was here already, in the log or waiting.
    Known,
}

/// Why an operation can't be in this log at all.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Refused {
    /// A `Create` with parents, another operation without any, more than 8, or one named twice.
    Parents,
    /// A second `Create`, or a log that begins with something else.
    Create,
    /// Alone more bytes than all that wait may have.
    TooLong,
}

pub(super) struct Node {
    pub op: Op,
    /// The author's number in `accounts`.
    pub author: usize,
    pub depth: u32,
    pub seen: Seen,
}

struct Waiting {
    op: Op,
    bytes: usize,
}

/// The operations of one group. Each has a number, and its parents have smaller ones.
pub struct Log {
    pub(super) nodes: Vec<Node>,
    numbers: BTreeMap<OpHash, usize>,
    pub(super) accounts: Vec<AccountId>,
    pub(super) account_numbers: BTreeMap<AccountId, usize>,
    /// For each account, the operations about it, its own `Leave`s among them, ascending.
    pub(super) about: Vec<Vec<usize>>,
    /// The `Devices` that revoke a device.
    pub(super) revokes: BTreeMap<(usize, DeviceId), Vec<usize>>,
    /// The `Devices` of each account, ascending.
    pub(super) devices: Vec<Vec<usize>>,
    heads: BTreeSet<OpHash>,
    /// The first `Accept` of each reign, as another device handed them on, and then the `Devices`.
    handed: Vec<OpHash>,
    waiting: Vec<Waiting>,
}

impl Log {
    pub fn new(create: Op) -> Result<Log, Refused> {
        if !matches!(create.body, Body::Create { .. }) {
            return Err(Refused::Create);
        }
        if !create.parents.is_empty() {
            return Err(Refused::Parents);
        }
        let mut log = Log {
            nodes: Vec::new(),
            numbers: BTreeMap::new(),
            accounts: Vec::new(),
            account_numbers: BTreeMap::new(),
            about: Vec::new(),
            revokes: BTreeMap::new(),
            devices: Vec::new(),
            heads: BTreeSet::new(),
            handed: Vec::new(),
            waiting: Vec::new(),
        };
        log.join(create, &[]);
        Ok(log)
    }

    /// The hash of its `Create`.
    pub fn group_id(&self) -> OpHash {
        self.nodes[0].op.hash
    }

    /// How many operations are in it, without those that wait.
    #[allow(clippy::len_without_is_empty)] // it has its `Create`, always
    pub fn len(&self) -> usize {
        self.nodes.len()
    }

    /// The operations in the order in which they joined. Inserted in this order again, they give
    /// the same log.
    pub fn ops(&self) -> impl Iterator<Item = &Op> {
        self.nodes.iter().map(|n| &n.op)
    }

    /// The operations that no other one has seen, ascending.
    pub fn heads(&self) -> impl Iterator<Item = &OpHash> {
        self.heads.iter()
    }

    /// 1 for `Create`, else 1 more than the deepest parent.
    pub fn depth(&self, op: &OpHash) -> Option<u32> {
        self.numbers.get(op).map(|&i| self.nodes[i].depth)
    }

    /// Whether `op` has seen `other`. Both are in the log.
    pub fn has_seen(&self, op: &OpHash, other: &OpHash) -> bool {
        matches!((self.numbers.get(op), self.numbers.get(other)), (Some(&a), Some(&b)) if self.sees(a, b))
    }

    /// The parents that operations wait for, and that don't wait themselves.
    pub fn missing(&self) -> BTreeSet<OpHash> {
        let here: BTreeSet<&OpHash> = self.waiting.iter().map(|w| &w.op.hash).collect();
        let all = self.waiting.iter().flat_map(|w| &w.op.parents);
        all.filter(|p| !self.numbers.contains_key(*p) && !here.contains(p)).copied().collect()
    }

    /// Which `Accept` came first in each reign, and the order in which the `Devices` came, as
    /// another device tells it: an own device, or whoever sent the state to somebody who comes to
    /// the group. These count as having come before all others of their kind, in this order.
    pub fn take_over(&mut self, first_accepts: Vec<OpHash>, devices: Vec<OpHash>) {
        self.handed = first_accepts;
        self.handed.extend(devices);
    }

    /// The `Devices` in the order in which they came, for [`Log::take_over`] on another device.
    pub fn devices_in_order(&self) -> Vec<OpHash> {
        self.came(|b| matches!(b, Body::Devices { .. })).into_iter().map(|n| self.nodes[n].op.hash).collect()
    }

    /// Takes an operation whose signature holds. `bytes` is its length on the wire.
    ///
    /// An `Accept` or a `Devices` counts as having come when it joins, also if nobody knew its key
    /// then (8205223848 on issue #1), so a log is always given everything that comes.
    pub fn insert(&mut self, op: Op, bytes: usize) -> Result<Inserted, Refused> {
        if self.numbers.contains_key(&op.hash) || self.waiting.iter().any(|w| w.op.hash == op.hash) {
            return Ok(Inserted::Known);
        }
        if matches!(op.body, Body::Create { .. }) {
            return Err(Refused::Create);
        }
        let named: BTreeSet<&OpHash> = op.parents.iter().collect();
        if named.is_empty() || named.len() > PARENTS_MAX || named.len() != op.parents.len() {
            return Err(Refused::Parents);
        }
        let missing: Vec<OpHash> = named.into_iter().filter(|p| !self.numbers.contains_key(*p)).copied().collect();
        if !missing.is_empty() {
            if bytes > WAITING_BYTES_MAX {
                return Err(Refused::TooLong);
            }
            self.wait(op, bytes);
            return Ok(Inserted::Waits(missing));
        }
        let mut joined = vec![op.hash];
        self.join_known(op);
        while let Some(i) = self.waiting.iter().position(|w| w.op.parents.iter().all(|p| self.numbers.contains_key(p))) {
            let next = self.waiting.remove(i).op;
            joined.push(next.hash);
            self.join_known(next);
        }
        Ok(Inserted::Joined(joined))
    }

    /// Makes room by dropping the oldest of the account in whose name most wait. Nobody knows yet
    /// who wrote them, so whoever floods has to make up many accounts to push out one honest one.
    fn wait(&mut self, op: Op, bytes: usize) {
        self.waiting.push(Waiting { op, bytes });
        while self.waiting.len() > WAITING_MAX || self.waiting.iter().map(|w| w.bytes).sum::<usize>() > WAITING_BYTES_MAX {
            let mut names: BTreeMap<AccountId, usize> = BTreeMap::new();
            for w in &self.waiting {
                *names.entry(w.op.account).or_default() += w.bytes.max(1);
            }
            let most = names.values().copied().max().unwrap_or(0);
            match self.waiting.iter().position(|w| names.get(&w.op.account) == Some(&most)) {
                Some(i) => self.waiting.remove(i),
                None => return,
            };
        }
    }

    fn join_known(&mut self, op: Op) {
        let parents: Vec<usize> = op.parents.iter().filter_map(|p| self.numbers.get(p).copied()).collect();
        self.join(op, &parents);
    }

    fn join(&mut self, op: Op, parents: &[usize]) {
        let n = self.nodes.len();
        let rows: Vec<(usize, &Seen)> = parents.iter().map(|&p| (p, &self.nodes[p].seen)).collect();
        let seen = Seen::after(&rows);
        let depth = 1 + parents.iter().map(|&p| self.nodes[p].depth).max().unwrap_or(0);
        for p in &op.parents {
            self.heads.remove(p);
        }
        self.heads.insert(op.hash);
        self.numbers.insert(op.hash, n);
        let author = self.account(op.account);
        for t in op.body.targets() {
            let x = self.account(*t);
            if self.about[x].last() != Some(&n) {
                self.about[x].push(n);
            }
        }
        match &op.body {
            Body::Leave { .. } => self.about[author].push(n),
            Body::Devices { revoked, .. } => {
                self.devices[author].push(n);
                for d in revoked {
                    self.revokes.entry((author, *d)).or_default().push(n);
                }
            }
            Body::TransferOwner { to, .. } => {
                self.account(*to);
            }
            _ => {}
        }
        self.nodes.push(Node { op, author, depth, seen });
    }

    fn account(&mut self, id: AccountId) -> usize {
        if let Some(&n) = self.account_numbers.get(&id) {
            return n;
        }
        self.accounts.push(id);
        self.about.push(Vec::new());
        self.devices.push(Vec::new());
        self.account_numbers.insert(id, self.accounts.len() - 1);
        self.accounts.len() - 1
    }

    pub(super) fn number(&self, op: &OpHash) -> Option<usize> {
        self.numbers.get(op).copied()
    }

    /// Whether `a` has seen `b`.
    pub(super) fn sees(&self, a: usize, b: usize) -> bool {
        b < a && self.nodes[a].seen.has(b)
    }

    pub(super) fn beside(&self, a: usize, b: usize) -> bool {
        a != b && !self.sees(a, b) && !self.sees(b, a)
    }

    /// The operations of one kind in the order in which they came, those that were handed on first.
    pub(super) fn came(&self, kind: impl Fn(&Body) -> bool) -> Vec<usize> {
        let mut taken = vec![false; self.nodes.len()];
        let handed = self.handed.iter().filter_map(|h| self.number(h));
        handed.chain(0..self.nodes.len()).filter(|&n| kind(&self.nodes[n].op.body) && !core::mem::replace(&mut taken[n], true)).collect()
    }
}
