//! What the router writes to the relay store (M5a §5.4, "Written: what has changed"). `Whole` is the
//! comparison of everything held with everything written, as the router did it at each step before it
//! kept a list. It runs beside the list here and must find the same rows, in the same order.

use super::*;
use hp_crypto::postage_mint;
use hp_crypto::test_rng::TestRng;
use hp_wire::{BundleFields, Payload};
use rand_core::Rng;

const T0: u64 = 1_764_000_000_000;
const MIN: u64 = 60_000;
const DAY: u64 = 86_400_000;

type Rows = BTreeMap<([u8; 16], Option<[u8; 32]>), (u8, u32)>;
type OwnRows = BTreeMap<[u8; 16], OwnKept>;

/// The rows as last written, and as they were before the last transaction.
#[derive(Default)]
struct Whole {
    relay: Rows,
    own: OwnRows,
    before: Option<(Rows, OwnRows)>,
}

impl Whole {
    /// What the relay store should hold now: every held bundle is looked at, and every bucket's copy of one
    /// that goes on as a relay's too.
    fn wanted(r: &Router) -> (Rows, OwnRows) {
        let open: BTreeSet<[u8; 16]> = r.handed.iter().filter(|h| h.comes_back(&r.p)).map(|h| h.id).collect();
        let copies = |id: &[u8; 16], h: &Held| match h.copies {
            _ if !h.had.is_empty() => 0,
            0 if open.contains(id) => 1,
            n => n,
        };
        let mut relay = Rows::new();
        for (id, h) in r.stores.held.iter().chain(&r.stores.beside) {
            let owners: Vec<Option<[u8; 32]>> = match h.store {
                StoreKind::Own => vec![],
                StoreKind::Relay | StoreKind::Anchor(_) | StoreKind::Reserved(_) => vec![None],
                StoreKind::Mailbox(_) => r.stores.mailbox_owners(id).map(Some).collect(),
            };
            relay.extend(owners.into_iter().map(|m| ((*id, m), (copies(id, h), h.stored_expiry_min))));
        }
        let mut own = OwnRows::new();
        let held = r.stores.held.iter().filter(|(_, h)| h.store == StoreKind::Own).map(|(id, h)| (id, h, OwnPlace::Held));
        for (id, h, place) in held.chain(r.stores.aside.iter().map(|(id, h)| (id, h, OwnPlace::Aside))) {
            match h.given_ms {
                Some(given_ms) => drop(own.insert(*id, OwnKept { given_ms, copies: copies(id, h), handed_on: h.handed_on, place })),
                None if r.unseen.contains(id) || r.direct.contains_key(id) => {}
                None => drop(own.insert(*id, OwnKept { given_ms: 0, copies: 0, handed_on: false, place: OwnPlace::Shown })),
            }
        }
        for (id, (_, given_ms, _)) in &r.stores.dropped {
            own.insert(*id, OwnKept { given_ms: *given_ms, copies: 0, handed_on: true, place: OwnPlace::Dropped });
        }
        (relay, own)
    }

    fn pending(&self, r: &Router) -> bool {
        let (relay, own) = Self::wanted(r);
        relay != self.relay || own != self.own
    }

    fn changes(&mut self, r: &Router) -> Vec<PersistChange> {
        let (relay, own) = Self::wanted(r);
        let mut v = Vec::new();
        for ((id, m), p) in &self.relay {
            if relay.get(&(*id, *m)) != Some(p) {
                v.push(PersistChange::Remove { id: *id, mailbox: *m });
            }
        }
        for ((id, m), p) in &relay {
            if self.relay.get(&(*id, *m)) != Some(p) {
                let h = if m.is_some() { r.stores.in_buckets(id).unwrap() } else { &r.stores.held[id] };
                let mut blob = vec![1, p.0, u8::from(h.from == From::Internet) + 2 * u8::from(h.beside)];
                blob.extend_from_slice(&h.stored_expiry_min.to_be_bytes());
                blob.extend_from_slice(&h.bundle.encode()[..]);
                v.push(PersistChange::Put { id: *id, mailbox: *m, expires_ms: u64::from(h.stored_expiry_min) * 60_000, blob });
            }
        }
        for id in self.own.keys().filter(|id| !own.contains_key(*id)) {
            v.push(PersistChange::Own { id: *id, kept: None });
        }
        for (id, k) in &own {
            if self.own.get(id) != Some(k) {
                v.push(PersistChange::Own { id: *id, kept: Some(*k) });
            }
        }
        self.before = Some((std::mem::replace(&mut self.relay, relay), std::mem::replace(&mut self.own, own)));
        v
    }

    fn failed(&mut self) {
        if let Some((relay, own)) = self.before.take() {
            (self.relay, self.own) = (relay, own);
        }
    }
}

/// A row: when it was written, and its blob.
type Row = (u64, Vec<u8>);

/// `relay.db`.
#[derive(Clone, Default)]
struct Disk {
    rows: BTreeMap<([u8; 16], Option<[u8; 32]>), Row>,
    own: BTreeMap<[u8; 16], (u64, OwnKept)>,
}

/// How often each thing came, so that a run which misses one shows it.
type Seen = BTreeMap<String, usize>;

fn count(seen: &mut Seen, what: impl Into<String>) {
    *seen.entry(what.into()).or_default() += 1;
}

/// A router with the comparison, its relay store and its outbox.
struct Node {
    r: Router,
    whole: Whole,
    disk: Disk,
    outbox: BTreeMap<[u8; 16], (Bundle, [u8; 16])>,
    rng: TestRng,
    /// Given to the session, and not answered yet.
    session: Vec<[u8; 16]>,
}

impl Node {
    fn new(r: Router, seed: u64) -> Self {
        Self { r, whole: Whole::default(), disk: Disk::default(), outbox: BTreeMap::new(), rng: TestRng::seeded(seed), session: vec![] }
    }

    fn step(&mut self, input: Input, now: u64, seen: &mut Seen) -> Vec<Output> {
        let mut restored = None;
        match &input {
            Input::Restore { blob, mailbox } => {
                let written = u32::from_be_bytes(blob[3..7].try_into().unwrap());
                let id = *Bundle::decode(&blob[7..]).unwrap().bundle_id();
                restored = Some((id, *mailbox, written));
            }
            Input::OwnAgain { bundle, kept: Some(k), .. } => drop(self.whole.own.insert(*bundle.bundle_id(), *k)),
            _ => {}
        }
        let kept = matches!(input, Input::Tick).then(|| self.r.stores.kept_all().map(|(id, _)| *id).collect::<BTreeSet<_>>());
        // each bucket below its owner's quota, as it was
        let buckets: Vec<([u8; 32], BTreeSet<[u8; 16]>)> = OWNERS
            .iter()
            .map(|o| ([*o; 32], self.r.stores.held.keys().chain(self.r.stores.beside.keys()).filter(|id| self.r.stores.in_mailbox(id, &[*o; 32])).copied().collect::<BTreeSet<_>>()))
            .filter(|(o, b)| (b.len() as u64) * ITEM_SIZE < self.r.mailbox_quota(o).unwrap_or(0))
            .collect();
        let out = self.r.step(input, now, &mut self.rng);
        // a row that found its place again is there already
        if let Some((id, mailbox, written)) = restored
            && let Some(h) = if mailbox.is_some() { self.r.stores.in_buckets(&id) } else { self.r.stores.held.get(&id) }
            && mailbox.map_or(h.store == StoreKind::Relay, |o| self.r.stores.in_mailbox(&id, &o))
        {
            self.whole.relay.insert((id, mailbox), (h.copies, written));
        }
        for o in &out {
            match o {
                Output::ToSession { bundle_id, .. } => self.session.push(*bundle_id),
                Output::Event(RouteEvent::Purged { bundle_id }) => drop(self.outbox.remove(bundle_id)),
                Output::Event(RouteEvent::Transfer { case, .. }) => count(seen, format!("case {case:?}")),
                Output::Event(RouteEvent::Evicted { bundle_id }) => {
                    count(seen, "evicted");
                    // not for its owner's quota: the mailbox was full
                    if buckets.iter().any(|(o, b)| b.contains(bundle_id) && !self.r.stores.in_mailbox(bundle_id, o)) {
                        count(seen, "evicted for another owner");
                    }
                }
                _ => {}
            }
        }
        if let Some(kept) = kept {
            self.ticked(&kept, now);
        }
        self.check();
        out
    }

    /// The list says that there is something to write when the whole comparison does.
    fn check(&self) {
        assert_eq!(self.r.persist_pending(), self.whole.pending(&self.r));
    }

    /// What a tick clears is gone, though it no longer goes through everything each time. `kept`: what
    /// there was before it; the marks of what this very tick took go at the next.
    fn ticked(&self, kept: &BTreeSet<[u8; 16]>, now: u64) {
        let (s, min) = (&self.r.stores, min_of(now));
        assert!(s.held.values().chain(s.aside.values()).chain(s.beside.values()).all(|h| h.stored_expiry_min > min), "expired");
        assert!(s.dropped.values().all(|d| d.2 > min), "ended");
        assert!(self.r.unseen.iter().all(|id| s.held.contains_key(id)), "unseen, and gone");
        assert!(self.r.direct.keys().chain(self.r.waited.keys()).all(|id| kept.contains(id)), "marks of bundles that are gone");
        let mut seek: Vec<[u8; 8]> = s.held.values().filter(|h| h.acts_own()).map(|h| h.bundle.tags()[0]).filter(|t| self.r.links_for_tags(&[*t]).is_empty()).collect();
        seek.sort_unstable();
        seek.dedup();
        assert_eq!(self.r.own_unlinked_tags(), seek);
    }

    /// Takes the changes, which are those of the whole comparison.
    fn changes(&mut self) -> Vec<PersistChange> {
        let v = self.r.persist_changes();
        assert_eq!(v, self.whole.changes(&self.r));
        self.marks();
        assert!(!self.r.persist_pending(), "all of it was given");
        v
    }

    /// Once all is given, the marks alone say what is written (`Held::written`), of both copies of a bundle
    /// that a mailbox carries on.
    fn marks(&self) {
        for (id, h) in self.r.stores.held.iter().chain(&self.r.stores.beside) {
            let row = self.whole.relay.iter().find(|((x, m), _)| x == id && m.is_some() == matches!(h.store, StoreKind::Mailbox(_)));
            if h.store != StoreKind::Own {
                assert_eq!(h.written, row.map(|(_, (copies, min))| Written::new(*copies, *min)));
            }
        }
    }

    fn failed(&mut self) {
        self.r.persist_failed();
        self.whole.failed();
        self.check();
    }

    /// The transaction. `refuse`: the store's backstop refuses every so many rows.
    fn commit(&mut self, v: Vec<PersistChange>, now: u64, refuse: Option<u64>, seen: &mut Seen) {
        for c in v {
            match c {
                PersistChange::Put { id, mailbox, blob, .. } => {
                    count(seen, if mailbox.is_some() { "put in a bucket" } else { "put" });
                    if blob[2] & 2 != 0 {
                        count(seen, if self.r.stores.held.contains_key(&id) { "put beside a relay's" } else { "put beside, alone" });
                    }
                    if refuse.is_some_and(|n| self.rng.next_u64().is_multiple_of(n)) {
                        count(seen, "refused by the store");
                    } else {
                        self.disk.rows.insert((id, mailbox), (now, blob));
                    }
                }
                PersistChange::Remove { id, mailbox } => {
                    count(seen, "removed");
                    self.disk.rows.remove(&(id, mailbox));
                }
                PersistChange::Own { id, kept: Some(k) } => {
                    count(seen, format!("own {:?}", k.place));
                    self.disk.own.insert(id, (now, k));
                }
                PersistChange::Own { id, kept: None } => {
                    count(seen, "own ended");
                    self.disk.own.remove(&id);
                }
            }
        }
    }

    /// Starts again from the disk, as the driver does: the relay rows and the own bundles in the order in
    /// which they were written, the other own ones, the buckets, then the duties.
    fn start_again(&mut self, r: Router, i: usize, now: u64, seen: &mut Seen) {
        (self.r, self.whole, self.session) = (r, Whole::default(), vec![]);
        let mut rows: Vec<(u64, [u8; 16], Input)> = vec![];
        let mut buckets = vec![];
        for ((id, mailbox), (at, blob)) in &self.disk.rows {
            let row = Input::Restore { blob: blob.clone(), mailbox: *mailbox };
            if mailbox.is_some() { buckets.push(row) } else { rows.push((*at, *id, row)) }
        }
        for (id, (b, s)) in &self.outbox {
            let kept = self.disk.own.get(id);
            rows.push((kept.map_or(u64::MAX, |k| k.0), *id, Input::OwnAgain { bundle: b.clone(), ack_secret: Some(*s), kept: kept.map(|k| k.1) }));
        }
        rows.sort_by_key(|r| (r.0, r.1));
        for input in rows.into_iter().map(|r| r.2).chain(buckets) {
            self.step(input, now, seen);
        }
        self.step(Input::SetDuties(duties(i, 8)), now, seen);
    }
}

fn key(i: u8) -> SecretBytes<32> {
    SecretBytes::from_array([i; 32])
}

/// The owners, account and tag key alike; node 3 is the first one's device.
const OWNERS: [u8; 2] = [3, 40];
const SERVED: [u8; 8] = [0xA1; 8];
const RESERVED: [u8; 8] = [0xA2; 8];
const EXTRA: [u8; 8] = [0xA3; 8];
const PRIVATE: [u8; 8] = [0xA4; 8];
const NODES: usize = 4;

/// Nodes 0 and 1 are mailboxes of both owners.
fn duties(i: usize, items: u64) -> Vec<MailboxDuty> {
    let duty = |o: u8| MailboxDuty { owner: [o; 32], quota: items * ITEM_SIZE, owner_tag_key: key(o), prev_tag_keys: vec![], mbox_key: key(o + 50), owner_devices: vec![[o; 16], [o + 1; 16]], serving: true };
    if i < 2 { OWNERS.into_iter().map(duty).collect() } else { vec![] }
}

fn router(i: usize, p: RouteParams, now: u64) -> Router {
    let mut r = Router::new(p, now);
    r.step(Input::SetSources { own: TagSource { tag_key: key(i as u8), device_id: [i as u8; 16] }, duties: vec![] }, now, &mut TestRng::seeded(i as u64));
    r
}

fn one<T: Copy>(rng: &mut TestRng, v: &[T]) -> Option<T> {
    if v.is_empty() { None } else { v.get((rng.next_u64() % v.len() as u64) as usize).copied() }
}

/// A bundle to one of the nodes, owners, clients or to nobody, and its ack secret.
fn any_bundle(rng: &mut TestRng, now: u64, stamped: bool) -> (Bundle, [u8; 16]) {
    let day = (now / DAY + rng.next_u64() % 4).saturating_sub(1);
    let mut tags = [[0u8; 8]; 5];
    for t in &mut tags {
        rng.fill_bytes(t);
    }
    let mut secret = [0u8; 16];
    rng.fill_bytes(&mut secret);
    tags[4] = commit_of(&secret);
    let mut cover = None;
    match rng.next_u64() % 12 {
        0..=3 => {
            let i = (rng.next_u64() % NODES as u64) as u8;
            tags[0] = if rng.next_u64().is_multiple_of(3) { tag(&key(i), TagKind::Account, day) } else { tag(&key(i), TagKind::Device(&[i; 16]), day) };
        }
        n @ 4..=7 => {
            let o = OWNERS[(n % 2) as usize];
            let account = rng.next_u64().is_multiple_of(3);
            tags[0] = if account { tag(&key(o), TagKind::Account, day) } else { tag(&key(o), TagKind::Device(&[o; 16]), day) };
            // now and then a cover that is wrong, or a first tag that no mailbox knows
            match rng.next_u64() % 6 {
                0 => {}
                1 => rng.fill_bytes(&mut tags[0]),
                _ => cover = Some(if account { CoverKey::account(&key(o), day) } else { CoverKey::device(&key(o), &[o; 16], day) }),
            }
            tags[1] = tag(&key(o + 50), TagKind::Mailbox, day + rng.next_u64() % 3);
            if rng.next_u64().is_multiple_of(3) {
                tags[2] = tag(&key(OWNERS[((n + 1) % 2) as usize] + 50), TagKind::Mailbox, day);
            }
        }
        8 => tags[0] = SERVED,
        9 => tags[0] = RESERVED,
        10 => tags[0] = if rng.next_u64().is_multiple_of(2) { EXTRA } else { PRIVATE },
        _ => {}
    }
    let fill = rng.next_u64() as u8;
    let payload = cover.map_or([fill; 408], |c| c.cover(&tags, &[fill; 400]));
    let life = [60, 6 * 60, 3 * 24 * 60, 20 * 24 * 60][(rng.next_u64() % 4) as usize] + (rng.next_u64() % 60) as u32;
    let fields = BundleFields { priority: (rng.next_u64() % 4) as u8, hops_left: 20, copies: 1 + (rng.next_u64() % 8) as u8, expiry: min_of(now) + life, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new(payload)) };
    let mut b = Bundle::new(BundleKind::Msg, fields).unwrap();
    if stamped {
        b.set_postage_nonce(postage_mint(b.bundle_id(), 4).unwrap());
    }
    (b, secret)
}

/// One long run: four nodes that meet, send, forget, start again and fail to write.
fn run(seed: u64, ops: usize, seen: &mut Seen) {
    let mut rng = TestRng::seeded(seed);
    let back = [CopyBack::L, CopyBack::Both, CopyBack::Never, CopyBack::L][(seed % 4) as usize];
    // the switch that the simulator has, where a bundle handed over whole is gone and comes back
    let stays = seed % 8 != 6;
    let items = |n: u64| n * ITEM_SIZE;
    let params = || {
        // so that buckets' copies end by their time too: before the relay's, with it or long after
        let hold = [30, 2, 5, 1][(seed / 4 % 4) as usize] * DAY;
        RouteParams { mailbox_hold_ms: hold, ..RouteParams::production() }
            .with_min_postage(4, 4)
            .with_stays(stays, back)
            .with_dd_restore_on_down(seed % 8 == 5)
            .with_quotas(items(14), items(16), items(8), items(12))
            .with_anchor_hold_quota(items(4))
            .with_invite_tag_quota(items(3))
    };
    let mut now = T0;
    let mut nodes: Vec<Node> = (0..NODES).map(|i| Node::new(router(i, params(), now), seed * 10 + i as u64)).collect();
    for (i, n) in nodes.iter_mut().enumerate() {
        n.step(Input::SetDuties(duties(i, 8)), now, seen);
    }
    let mut links: BTreeMap<LinkId, (usize, usize)> = BTreeMap::new();
    let mut next_link = 0;
    let mut secrets: BTreeMap<[u8; 16], [u8; 16]> = BTreeMap::new();
    // a disk that is full: so many transactions fail, one after the other
    let mut full = [0u64; NODES];
    // a link that a router has given up is down
    fn failed(out: &[Output]) -> Option<LinkId> {
        out.iter().find_map(|o| if let Output::Event(RouteEvent::LinkFailed { link }) = o { Some(*link) } else { None })
    }
    for _ in 0..ops {
        let i = (rng.next_u64() % NODES as u64) as usize;
        let ends: Vec<(LinkId, (usize, usize))> = links.iter().map(|(l, e)| (*l, *e)).collect();
        let mine: Vec<LinkId> = ends.iter().filter(|(_, (a, b))| *a == i || *b == i).map(|(l, _)| *l).collect();
        let mut down = None;
        match rng.next_u64() % 100 {
            // time goes on, mostly by a step of the engine
            0..=19 => {
                now += match rng.next_u64() % 60 {
                    0 => DAY + rng.next_u64() % DAY,
                    1..=3 => 60 * MIN,
                    4..=9 => 5 * MIN,
                    10..=25 => 6_000,
                    _ => 250,
                };
                for n in &mut nodes {
                    n.step(Input::Tick, now, seen);
                }
            }
            20..=54 => {
                if let Some((l, (a, b))) = one(&mut rng, &ends) {
                    for (from, to) in [(a, b), (b, a)] {
                        let max_frames = 1 + (rng.next_u64() % 40) as usize;
                        for o in nodes[from].step(Input::Pull { link: l, max_frames }, now, seen) {
                            // some are lost with the link
                            if let Output::Frame { plaintext, .. } = o
                                && down.is_none()
                            {
                                if rng.next_u64().is_multiple_of(150) {
                                    down = Some(l);
                                    continue;
                                }
                                let out = nodes[to].step(Input::Frame { link: l, plaintext }, now, seen);
                                down = down.or(failed(&out));
                            }
                        }
                    }
                }
            }
            55..=58 if links.len() < 5 => {
                let j = (i + 1 + (rng.next_u64() % (NODES as u64 - 1)) as usize) % NODES;
                next_link += 1;
                for n in [i, j] {
                    let uplink = rng.next_u64().is_multiple_of(4);
                    nodes[n].step(Input::LinkUp { link: next_link, frame: if next_link % 2 == 0 { FrameSize::M } else { FrameSize::S }, link_secret: [next_link as u8; 32], uplink, metered: false }, now, seen);
                }
                links.insert(next_link, (i, j));
                // what the engine tells of its links
                for (n, other) in [(i, j), (j, i)] {
                    let of = |x: usize| links.iter().filter(move |(_, (a, b))| *a == x || *b == x).map(|(l, _)| *l);
                    if rng.next_u64().is_multiple_of(2) {
                        let bound: Vec<LinkId> = of(n).collect();
                        nodes[n].step(Input::SetBoundLinks(bound), now, seen);
                    }
                    if other == 3 && rng.next_u64().is_multiple_of(2) {
                        nodes[n].step(Input::SetLinkDevices(vec![(next_link, [3; 32], [3; 16])]), now, seen);
                    }
                    if rng.next_u64().is_multiple_of(2) {
                        nodes[n].step(Input::SetLinkClient { link: next_link, client: Some(other as u64) }, now, seen);
                    }
                }
            }
            59..=60 => down = one(&mut rng, &mine),
            61..=66 => {
                let (bundle, s) = any_bundle(&mut rng, now, true);
                secrets.insert(*bundle.bundle_id(), s);
                nodes[i].outbox.insert(*bundle.bundle_id(), (bundle.clone(), s));
                nodes[i].step(Input::Own { bundle, ack_secret: Some(s) }, now, seen);
            }
            67..=68 => {
                if let Some(link) = one(&mut rng, &mine) {
                    let (bundle, s) = any_bundle(&mut rng, now, false);
                    let id = *bundle.bundle_id();
                    secrets.insert(id, s);
                    nodes[i].outbox.insert(id, (bundle.clone(), s));
                    nodes[i].step(Input::OwnDirect { bundle, ack_secret: Some(s), link }, now, seen);
                }
            }
            69..=70 => {
                let direct: Vec<[u8; 16]> = nodes[i].r.direct.keys().copied().collect();
                let mut direct = direct;
                direct.sort_unstable();
                if let Some(bundle_id) = one(&mut rng, &direct) {
                    match one(&mut rng, &mine) {
                        Some(to) if rng.next_u64().is_multiple_of(4) => {
                            let from = nodes[i].r.direct[&bundle_id].first().copied().unwrap_or(0);
                            nodes[i].step(Input::Repoint { from, to }, now, seen);
                        }
                        _ => drop(nodes[i].step(Input::Stamp { bundle_id, nonce: postage_mint(&bundle_id, 4).unwrap() }, now, seen)),
                    }
                }
            }
            71..=77 => {
                let (bundle, s) = any_bundle(&mut rng, now, true);
                secrets.insert(*bundle.bundle_id(), s);
                nodes[i].step(Input::OracleBundle { bundle }, now, seen);
            }
            78..=79 => {
                let ids: Vec<[u8; 16]> = nodes[i].r.stores.kept_all().map(|(id, _)| *id).collect();
                if let Some(s) = one(&mut rng, &ids).and_then(|id| secrets.get(&id)) {
                    nodes[i].step(Input::OracleAck { ack_secret: *s }, now, seen);
                }
            }
            80..=86 => {
                for bundle_id in std::mem::take(&mut nodes[i].session) {
                    let answer = match rng.next_u64() % 6 {
                        0 | 1 => Input::AckProduced { bundle_id, ack_secret: secrets.get(&bundle_id).copied() },
                        2 => Input::AckProduced { bundle_id, ack_secret: None },
                        3 => Input::NoRoom { bundle_id },
                        _ => Input::DecryptFailed { bundle_id },
                    };
                    nodes[i].step(answer, now, seen);
                }
                let waiting: Vec<[u8; 16]> = nodes[i].r.no_room().into_iter().map(|w| w.0).collect();
                if let Some(bundle_id) = one(&mut rng, &waiting) {
                    nodes[i].step(Input::GiveAgain { bundle_id }, now, seen);
                }
            }
            87..=89 => {
                let ids: Vec<[u8; 16]> = nodes[i].r.stores.kept_all().map(|(id, _)| *id).collect();
                let own: Vec<[u8; 16]> = nodes[i].outbox.keys().copied().collect();
                let odd = rng.next_u64().is_multiple_of(2);
                let input = match rng.next_u64() % 16 {
                    0 => Input::SetDuties(if odd { duties(i, 3) } else { vec![] }),
                    1 | 2 => Input::SetDuties(duties(i, 8)),
                    3 => Input::DropDuty([OWNERS[usize::from(odd)]; 32]),
                    4 => Input::MailboxFetched { owner: [OWNERS[usize::from(odd)]; 32], device: [OWNERS[usize::from(odd)]; 16], bundles: ids },
                    5 => Input::SetMailboxCap(items(if odd { 6 } else { 12 })),
                    6 | 7 => Input::SetServedTags(if odd { vec![Served { tag: SERVED, client: 1 }, Served { tag: SERVED, client: 2 }, Served { tag: RESERVED, client: 1 }] } else { vec![] }),
                    8 => Input::SetReservedTags(if odd { vec![RESERVED] } else { vec![] }),
                    9 | 10 => Input::SetExtraTags(if odd { vec![EXTRA, PRIVATE] } else { vec![] }),
                    11 => Input::SetPrivateTags { tags: if odd { vec![PRIVATE] } else { vec![] }, links: mine.first().copied().into_iter().collect() },
                    12 => Input::SetSharedTags(if odd { vec![EXTRA] } else { vec![] }),
                    13 => Input::DropTags(vec![if odd { SERVED } else { RESERVED }]),
                    14 => Input::DropOwn(one(&mut rng, &own).into_iter().collect()),
                    _ => Input::SetContribution(if odd { Contribution::Paused } else { Contribution::Full }),
                };
                nodes[i].step(input, now, seen);
            }
            90 => {
                let unseen = nodes[i].r.unseen_own();
                if let Some(id) = one(&mut rng, &unseen) {
                    assert!(nodes[i].r.take_back(&id));
                    nodes[i].outbox.remove(&id);
                    nodes[i].check();
                }
            }
            91 => {
                // the simulator's hand-overs
                let hit = rng.next_u64() % 3;
                nodes[i].r.oracle_round(now, &mut |t, _| if u64::from(t[0]) % 3 == hit { vec![1] } else { vec![] });
                nodes[i].check();
            }
            92 if rng.next_u64().is_multiple_of(3) => {
                // a stop, with a transaction that is through or is not
                count(seen, "started again");
                let v = nodes[i].changes();
                if full[i] == 0 && rng.next_u64().is_multiple_of(2) {
                    nodes[i].commit(v, now, None, seen);
                }
                for l in &mine {
                    if let Some((a, b)) = links.remove(l) {
                        nodes[if a == i { b } else { a }].step(Input::LinkDown { link: *l }, now, seen);
                    }
                }
                nodes[i].start_again(router(i, params(), now), i, now, seen);
            }
            93 | 94 => {
                // a full disk: what is carried for strangers makes room, and the cap comes up again (M1a §2.9)
                let r = &mut nodes[i].r;
                let cap = items(2 + rng.next_u64() % 15);
                // what the relay quota counts, lowest first
                let counted = |s: &Stores| {
                    let mut v: Vec<_> = s.held.iter().filter(|(_, h)| h.store == StoreKind::Relay || h.store == StoreKind::Own && h.handed_on).map(|(id, h)| (h.key(), *id)).collect();
                    v.sort_unstable();
                    v
                };
                // a bucket's copy of a bundle that a relay carries too is one of its own
                let copies = |s: &Stores| s.held.len() + s.beside.len() + s.aside.len();
                let (was, all) = (counted(&r.stores), copies(&r.stores));
                assert_eq!(was.len() as u64 * ITEM_SIZE, r.stores.relay_bytes());
                r.set_relay_cap(cap);
                assert_eq!((counted(&r.stores), copies(&r.stores)), (was.clone(), all), "a cap alone drops nothing");
                if rng.next_u64().is_multiple_of(2) {
                    let own = r.stores.dropped.len();
                    r.trim_relay(cap);
                    let gone = was.len() - was.len().min((cap / ITEM_SIZE) as usize);
                    assert_eq!(counted(&r.stores), was[gone..], "the lowest go, and no more");
                    assert_eq!(copies(&r.stores), all - gone, "nothing else goes");
                    for what in std::iter::repeat_n("made room", gone).chain(std::iter::repeat_n("an own one made room", r.stores.dropped.len() - own)) {
                        count(seen, what);
                    }
                }
                nodes[i].check();
            }
            _ => {}
        }
        if let Some(l) = down
            && let Some((a, b)) = links.remove(&l)
        {
            for n in [a, b] {
                nodes[n].step(Input::LinkDown { link: l }, now, seen);
            }
        }
        // the driver writes when there is something; here not after each step, so that more comes together
        match rng.next_u64() % 12 {
            _ if full[i] > 0 => {
                full[i] -= 1;
                if !nodes[i].changes().is_empty() {
                    count(seen, "failed on a full disk");
                }
                nodes[i].failed();
            }
            8 if rng.next_u64().is_multiple_of(8) => full[i] = 1 + rng.next_u64() % 30,
            0..=4 => {
                let v = nodes[i].changes();
                nodes[i].commit(v, now, None, seen);
            }
            5 => {
                let v = nodes[i].changes();
                nodes[i].commit(v, now, Some(3), seen);
            }
            6 | 7 => {
                if !nodes[i].changes().is_empty() {
                    count(seen, "failed");
                }
                // no step comes between the two in the driver, but nothing here depends on it
                if rng.next_u64().is_multiple_of(4) {
                    let (bundle, s) = any_bundle(&mut rng, now, true);
                    nodes[i].outbox.insert(*bundle.bundle_id(), (bundle.clone(), s));
                    nodes[i].step(Input::Own { bundle, ack_secret: Some(s) }, now, seen);
                    nodes[i].step(Input::Tick, now, seen);
                }
                nodes[i].failed();
            }
            _ => {}
        }
    }
}

#[test]
fn the_list_of_changes_is_what_the_whole_comparison_finds() {
    let mut seen = Seen::new();
    for seed in 0..16 {
        run(seed, 3_000, &mut seen);
    }
    println!("{seen:?}");
    for what in [
        "made room", "an own one made room", "put", "put in a bucket", "put beside a relay's", "put beside, alone", "evicted for another owner", "failed on a full disk", "removed", "refused by the store", "failed", "started again", "evicted", "own Held", "own Aside", "own Dropped", "own Shown", "own ended", "case D", "case Dm", "case Dp", "case L", "case G", "case R",
        "case F",
    ] {
        assert!(seen.get(what).copied().unwrap_or(0) >= 20, "too few: {what}");
    }
}

/// Four times a second, on a phone too: a step in which nothing happens costs the same with much held as
/// with little.
#[test]
fn an_idle_step_does_not_go_through_what_is_held() {
    let best = |held: usize| {
        let (mut rng, mut now, mut seen) = (TestRng::seeded(5), T0, Seen::new());
        let mut n = Node::new(router(0, RouteParams::production().with_min_postage(0, 0), now), 5);
        for _ in 0..held {
            n.r.step(Input::OracleBundle { bundle: strange(&mut rng, now, 24 * 60) }, now, &mut rng);
        }
        assert_eq!(n.r.stores.held.len(), held);
        now += MIN;
        n.r.step(Input::Tick, now, &mut rng);
        let v = n.r.persist_changes();
        n.commit(v, now, None, &mut seen);
        let times = (0..200).map(|_| {
            now += 250;
            let t = std::time::Instant::now();
            n.r.step(Input::Tick, now, &mut rng);
            assert!(!n.r.persist_pending() && n.r.own_unlinked_tags().is_empty());
            t.elapsed()
        });
        times.min().unwrap()
    };
    let (few, many) = (best(200), best(20_000));
    println!("200 held: {few:?}, 20,000: {many:?}");
    assert!(many < 10 * few.max(std::time::Duration::from_micros(5)), "200 held: {few:?}, 20,000: {many:?}");
}

/// A bundle for nobody here, for so many minutes.
fn strange(rng: &mut TestRng, now: u64, life: u32) -> Bundle {
    let mut tags = [[0u8; 8]; 5];
    for t in &mut tags {
        rng.fill_bytes(t);
    }
    Bundle::new(BundleKind::Msg, BundleFields { priority: 2, hops_left: 20, copies: 4, expiry: min_of(now) + life, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new([1; 408])) }).unwrap()
}

/// A node with one bundle carried for nobody here, and nothing written yet.
fn carrier(now: u64) -> (Node, [u8; 16]) {
    let mut n = Node::new(router(0, RouteParams::production().with_min_postage(0, 0), now), 9);
    let b = strange(&mut TestRng::seeded(9), now, 60);
    let id = *b.bundle_id();
    n.step(Input::OracleBundle { bundle: b }, now, &mut Seen::new());
    (n, id)
}

#[test]
fn a_bundle_that_came_and_went_between_two_transactions_leaves_nothing_to_write() {
    let (mut n, id) = carrier(T0);
    assert!(n.r.persist_pending());
    n.step(Input::Tick, T0 + 2 * 60 * MIN, &mut Seen::new());
    assert!(!n.r.holds(&id) && !n.r.persist_pending(), "expired, and never written");
    assert_eq!(n.changes(), []);
}

#[test]
fn a_bundle_that_went_while_its_transaction_failed_leaves_no_deletion_of_a_row_that_never_was() {
    let (mut n, id) = carrier(T0);
    assert!(matches!(&n.changes()[..], [PersistChange::Put { .. }]));
    n.failed();
    assert!(n.r.persist_pending(), "due again");
    n.step(Input::Tick, T0 + 2 * 60 * MIN, &mut Seen::new());
    assert!(!n.r.persist_pending());
    assert_eq!(n.changes(), []);
    // and one that is written has its deletion, again after a transaction that failed
    let (mut n, _) = carrier(T0);
    n.changes();
    n.step(Input::Tick, T0 + 2 * 60 * MIN, &mut Seen::new());
    let gone = vec![PersistChange::Remove { id, mailbox: None }];
    assert_eq!(n.changes(), gone);
    n.failed();
    assert_eq!(n.changes(), gone);
    assert_eq!(n.changes(), []);
}

#[test]
fn copies_that_changed_and_changed_back_are_not_written_again() {
    let (mut n, id) = carrier(T0);
    n.changes();
    let mut copies = |c: u8| {
        n.r.stores.change(&id, |h| h.copies = c);
        // any step takes note of it
        n.step(Input::SetSharedTags(vec![]), T0, &mut Seen::new());
        n.r.persist_pending()
    };
    assert!(copies(2));
    assert!(!copies(4), "as it is written");
    assert!(copies(3));
    assert!(matches!(&n.changes()[..], [PersistChange::Remove { .. }, PersistChange::Put { .. }]));
}

/// What is noted of an own bundle ends with it, also when the bundle is in no store: a full one dropped it,
/// or there is no room for it at a start.
#[test]
fn the_row_of_an_own_bundle_goes_when_its_header_ends_or_no_store_takes_it() {
    let start = |own: u64, place: OwnPlace| {
        let mut n = Node::new(router(0, RouteParams::production().with_min_postage(0, 0).with_quotas(own, 0, 0, 0), T0), 9);
        let bundle = strange(&mut TestRng::seeded(9), T0, 60);
        let id = *bundle.bundle_id();
        n.step(Input::OwnAgain { bundle, ack_secret: None, kept: Some(OwnKept { given_ms: if place == OwnPlace::Shown { 0 } else { T0 }, copies: 0, handed_on: place == OwnPlace::Dropped, place }) }, T0, &mut Seen::new());
        (n, id)
    };
    for place in [OwnPlace::Dropped, OwnPlace::Aside] {
        let (mut n, id) = start(ITEM_SIZE, place);
        n.changes();
        n.step(Input::Tick, T0 + MIN, &mut Seen::new());
        assert!(!n.r.persist_pending(), "written already");
        n.step(Input::Tick, T0 + 61 * MIN, &mut Seen::new());
        assert_eq!(n.changes(), [PersistChange::Own { id, kept: None }]);
    }
    let (mut n, id) = start(0, OwnPlace::Shown);
    assert_eq!(n.changes(), [PersistChange::Own { id, kept: None }]);
}

/// A row of a relay's copy, read back for a bundle that is here as an own one, changes nothing: it must
/// not take the own one's place and leave it in the counts and the indexes. One transaction writes a
/// bundle's rows of both kinds, so `relay.db` never has the two; and the outbox's own ones without a row
/// come last, and take the relay copy's place in order (`own_bundle`).
#[test]
fn a_relay_row_for_a_bundle_that_is_held_as_an_own_one_changes_nothing() {
    let (now, mut seen) = (T0, Seen::new());
    let b = strange(&mut TestRng::seeded(9), now, 60);
    let id = *b.bundle_id();
    let Some(PersistChange::Put { blob, mailbox: None, .. }) = carrier(now).0.changes().into_iter().next() else { panic!("a relay's row") };
    let row = || Input::Restore { blob: blob.clone(), mailbox: None };
    let own = |kept| Input::OwnAgain { bundle: b.clone(), ack_secret: Some([1; 16]), kept };
    let kept = OwnKept { given_ms: now, copies: 2, handed_on: true, place: OwnPlace::Held };
    for relay_first in [true, false] {
        let mut n = Node::new(router(0, RouteParams::production().with_min_postage(0, 0), now), 9);
        for input in if relay_first { [row(), own(Some(kept))] } else { [own(Some(kept)), row()] } {
            n.step(input, now, &mut seen);
        }
        let used = |n: &Node| (n.r.stores.used_own, n.r.stores.used_relay, n.r.stores.relay_has_room(ITEM_SIZE), n.r.stores.own_acting().count());
        assert!(n.r.stores.held.get(&id).is_some_and(|h| h.store == StoreKind::Own && h.copies == 2), "relay first: {relay_first}");
        assert_eq!(used(&n), (ITEM_SIZE, 0, false, 0));
        n.step(Input::DropOwn(vec![id]), now, &mut seen);
        assert_eq!((used(&n), n.r.stores.ids_with_commit(&b.tags()[4])), ((0, 0, true, 0), vec![]), "nothing is left of it");
    }
}
