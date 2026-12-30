//! The link manager (M3 spec §2.6–§2.7): identities and their endpoints, mDNS, the dial rule,
//! duplicate resolution, reconnect with backoff, and rotation every 15 minutes. It runs as one tokio
//! task; each link has a reader and a writer task. The node sees links only as [`LinkEvent`]s and
//! sends frame plaintexts through [`ManagerHandle`].

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_platform::LanIf;
use hp_wire::consts::{FRAME_M_PLAIN, LINK_DIAL_BACKOFF, LINK_RECONNECT_MAX, NODE_KEY_ROTATION_LAN};
use rand_core::CryptoRng;
use tokio::sync::mpsc;

use crate::gate::{Gate, Place};
use crate::identity::{instance_name, NodeId, NodeIdentity};
use crate::mdns::{Mdns, MdnsEvent};
use crate::quic::{CloseReason, LinkError, QuicLink, QuicNode};
use crate::LinkKind;

/// The generation recorded for links attached from outside (M4 internet links): they belong to
/// no LAN identity, so LAN rotation neither re-homes nor retires them.
const ATTACHED: u32 = u32::MAX;

/// The runtime's clock: real time in use, the paused clock in the simulation tests. The M4
/// crossing hold and duplicate age run on it, so the tests see what a device sees; the M3 timers
/// keep `std::time::Instant`.
type RtInstant = tokio::time::Instant;

pub type LinkId = u64;

/// A device: its account and its device id.
pub type DeviceKey = ([u8; 32], [u8; 16]);

/// What the node receives.
#[derive(Debug)]
pub enum LinkEvent {
    /// `dialed`: this end opened the link (its other end accepted it). Both ends agree on which of
    /// them did, so it names their two roles on the link. (M5a: a new
    /// device shows its proof only on a link it dialed.)
    /// `whose`: the devices that `ManagerHandle::name_node` has given `peer` as their node key; none
    /// on a LAN, where an identity changes. It is in this event, and not in one of its own, so that
    /// whoever reads it knows them as soon as it knows the link (M4 §15.15, the exchange).
    Up { id: LinkId, peer: NodeId, link_secret: [u8; 32], rtt_ms: u32, metered: bool, kind: LinkKind, dialed: bool, whose: Vec<DeviceKey> },
    Frame { id: LinkId, plain: Box<[u8; FRAME_M_PLAIN]> },
    Down { id: LinkId, reason: Option<CloseReason> },
    /// The LAN interfaces chosen at start (K2); names and families only are logged by callers.
    Interfaces(Vec<LanIf>),
    /// A new identity took over (generation).
    Rotated { generation: u32 },
    /// The last frame queued on link `id` with `ManagerHandle::send_low` has gone to QUIC: the
    /// next ones can be made (M5a §6.1).
    LowSent { id: LinkId },
    /// `ManagerHandle::start_discovery` could not start mDNS.
    DiscoveryFailed(String),
    /// M4 tier 5: the peer opened an extra stream on link `id` (a relayed circuit).
    Stream { id: LinkId, send: quinn::SendStream, recv: quinn::RecvStream },
}

pub struct ManagerConfig {
    /// Address to bind (unspecified IPv4 by default; tests use 127.0.0.1).
    pub bind: IpAddr,
    pub lan: Vec<LanIf>,
    /// mDNS on (production) or off (tests that add peers by hand).
    pub discovery: bool,
    pub rotation: Duration,
    /// The node's own network is metered (`Hello`, ALGORITHMS §8).
    pub metered: bool,
    /// Port of the first identity's endpoint (0: random). Tests only; rotated identities always
    /// take a random port.
    pub port: u16,
    /// M5a §2.7: the first identity is this seed's ([`NodeIdentity::from_seed`]), at this port if
    /// it is free: the one the device had before it restarted during a history copy.
    pub again: Option<(hp_crypto::SecretBytes<32>, u16)>,
}

impl ManagerConfig {
    pub fn lan(lan: Vec<LanIf>) -> Self {
        Self { bind: IpAddr::V4(Ipv4Addr::UNSPECIFIED), lan, discovery: true, rotation: NODE_KEY_ROTATION_LAN, metered: false, port: 0, again: None }
    }
}

/// Frames for a link's writer, by which go first.
enum ToWriter {
    /// `ManagerHandle::send_urgent`.
    Urgent(Box<[u8; FRAME_M_PLAIN]>),
    Normal(Box<[u8; FRAME_M_PLAIN]>),
    /// `ManagerHandle::send_low`.
    Low(Vec<[u8; FRAME_M_PLAIN]>),
}

enum Cmd {
    #[cfg(feature = "tap")]
    Announced(String, Vec<SocketAddr>),
    Send(LinkId, ToWriter),
    Close(LinkId),
    AddPeer(SocketAddr),
    Attach(Box<QuicLink>, LinkKind, NodeId),
    NameNode(DeviceKey, NodeId),
    KeepNames(Vec<DeviceKey>),
    OpenStream(LinkId, tokio::sync::oneshot::Sender<Option<(quinn::SendStream, quinn::RecvStream)>>),
    RotateNow,
    /// `true`: hold the LAN identity; `false`: release it (see `ManagerHandle::hold_rotation`).
    Hold(bool),
    Addrs(std::sync::mpsc::Sender<Vec<SocketAddr>>),
    Discover,
    Shutdown,
}

/// How many frames of each link were given to `ManagerHandle::send_urgent` and to `send`, and are
/// not written yet. A link that has none, or is gone, has no entry.
#[derive(Clone, Default)]
struct Waiting(Arc<std::sync::Mutex<HashMap<LinkId, [usize; 2]>>>);

const URGENT: usize = 0;
const NORMAL: usize = 1;

impl Waiting {
    fn map(&self) -> std::sync::MutexGuard<'_, HashMap<LinkId, [usize; 2]>> {
        self.0.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    fn add(&self, id: LinkId, kind: usize) {
        self.map().entry(id).or_default()[kind] += 1;
    }

    fn of(&self, id: LinkId, kind: usize) -> usize {
        self.map().get(&id).map_or(0, |n| n[kind])
    }

    /// One frame was written, or found no link.
    fn done(&self, id: LinkId, kind: usize) {
        let mut m = self.map();
        if let Some(n) = m.get_mut(&id) {
            n[kind] = n[kind].saturating_sub(1);
            if *n == [0, 0] {
                m.remove(&id);
            }
        }
    }

    /// The link's writer ended, and what it had is dropped.
    fn forget(&self, id: LinkId) {
        self.map().remove(&id);
    }
}

/// Cheap to clone; dropping every handle does not stop the manager (use `shutdown`).
#[derive(Clone)]
pub struct ManagerHandle {
    cmd: mpsc::UnboundedSender<Cmd>,
    waiting: Waiting,
    pub local: Arc<std::sync::Mutex<Vec<SocketAddr>>>,
}

impl ManagerHandle {
    pub fn send(&self, id: LinkId, plain: Box<[u8; FRAME_M_PLAIN]>) {
        self.waiting.add(id, NORMAL);
        if self.cmd.send(Cmd::Send(id, ToWriter::Normal(plain))).is_err() {
            self.waiting.done(id, NORMAL);
        }
    }
    /// As `send`, ahead of the link's queued non-urgent frames (M4 latency pass, stand-in
    /// 2026-12-03; provisional for orch): for small control messages whose delay costs latency,
    /// such as a relayed circuit's set-up. Frames of one kind keep their order.
    pub fn send_urgent(&self, id: LinkId, plain: Box<[u8; FRAME_M_PLAIN]>) {
        self.waiting.add(id, URGENT);
        if self.cmd.send(Cmd::Send(id, ToWriter::Urgent(plain))).is_err() {
            self.waiting.done(id, URGENT);
        }
    }
    /// How many frames given to `send_urgent` wait for link `id`: 0 when there is no such link. The
    /// queue has no bound of its own, and a peer that reads nothing never empties it, so whoever
    /// answers a peer's questions looks here first (the Stand-in, issue #1, 8129323754).
    pub fn urgent_waiting(&self, id: LinkId) -> usize {
        self.waiting.of(id, URGENT)
    }
    /// The same for the frames given to `send`: whoever has more to send holds it back meanwhile
    /// (M4 §5).
    pub fn waiting(&self, id: LinkId) -> usize {
        self.waiting.of(id, NORMAL)
    }
    /// Sends `plains` in order, behind every other frame queued on the link, also those queued
    /// later (M5a §6.1: backup pieces never hold up a message). When the last one has gone,
    /// `LinkEvent::LowSent` says so, once: the sender keeps the bulk to itself and queues a little
    /// at a time.
    pub fn send_low(&self, id: LinkId, plains: Vec<[u8; FRAME_M_PLAIN]>) {
        let _ = self.cmd.send(Cmd::Send(id, ToWriter::Low(plains)));
    }
    pub fn close(&self, id: LinkId) {
        let _ = self.cmd.send(Cmd::Close(id));
    }
    /// Tests only: an announcement, as mDNS brings one.
    #[cfg(feature = "tap")]
    pub fn announced(&self, instance: String, a: SocketAddr) {
        let _ = self.cmd.send(Cmd::Announced(instance, vec![a]));
    }
    /// Tests only (M3 spec §3.2): dial this address as if discovered.
    pub fn add_peer(&self, a: SocketAddr) {
        let _ = self.cmd.send(Cmd::AddPeer(a));
    }
    /// M4 (spec §2.3): hands a connection made by `hp-net` (already checked against the expected
    /// `node_key`) to the manager, which gives it the M3 lifecycle and reports it as `Up`.
    /// `own` is the local `node_key` of the endpoint the link belongs to: duplicates between the
    /// same two keys are resolved by the M3 rule (the link whose client has the lower instance
    /// name survives), the same way on both sides.
    pub fn attach(&self, link: QuicLink, kind: LinkKind, own: NodeId) {
        let _ = self.cmd.send(Cmd::Attach(Box::new(link), kind, own));
    }
    /// `node` is the node key that `device` has published, in place of the one it had: every internet
    /// link to that node which comes up from now on says so in `LinkEvent::Up`, whichever end dialed
    /// it and for what. Whoever names a node before it dials it can rely on that. The device's claim
    /// is all there is to it: what proves a link is the exchange on it (M4 §15.15).
    pub fn name_node(&self, device: DeviceKey, node: NodeId) {
        let _ = self.cmd.send(Cmd::NameNode(device, node));
    }
    /// Forgets the node keys of all devices but these.
    pub fn keep_names(&self, devices: Vec<DeviceKey>) {
        let _ = self.cmd.send(Cmd::KeepNames(devices));
    }
    /// M4 tier 5: opens an extra stream on link `id` (`None` if the link is gone or refuses).
    pub async fn open_stream(&self, id: LinkId) -> Option<(quinn::SendStream, quinn::RecvStream)> {
        let (tx, rx) = tokio::sync::oneshot::channel();
        self.cmd.send(Cmd::OpenStream(id, tx)).ok()?;
        rx.await.ok().flatten()
    }

    pub fn rotate_now(&self) {
        let _ = self.cmd.send(Cmd::RotateNow);
    }
    /// M5a §2.2: the LAN identity is not changed until `release_rotation`, whatever its age. A
    /// device link names this endpoint in its code, and its session runs on a link that a
    /// rotation would close after `ROTATE_OVERLAP`.
    pub fn hold_rotation(&self) {
        let _ = self.cmd.send(Cmd::Hold(true));
    }
    /// Ends `hold_rotation`: the LAN identity changes at once. Nothing happens without a hold.
    pub fn release_rotation(&self) {
        let _ = self.cmd.send(Cmd::Hold(false));
    }
    /// The current endpoint's local address(es) once every command sent before this one is done
    /// (`local_addrs` may still give the endpoint from before a release). It blocks the calling
    /// thread, so never call it on a runtime worker. `None`: the manager stopped, or did not
    /// answer within `ADDRS_WAIT`.
    pub fn current_addrs(&self) -> Option<Vec<SocketAddr>> {
        let (tx, rx) = std::sync::mpsc::channel();
        self.cmd.send(Cmd::Addrs(tx)).ok()?;
        rx.recv_timeout(ADDRS_WAIT).ok()
    }
    /// Starts mDNS on a manager that was started without it (`ManagerConfig::discovery`): the
    /// current identity is announced and others are looked for, as from the start. Nothing
    /// happens when it runs already. A device being linked has no account and announces
    /// nothing until its account is open (M5a §2.2).
    pub fn start_discovery(&self) {
        let _ = self.cmd.send(Cmd::Discover);
    }
    pub fn shutdown(&self) {
        let _ = self.cmd.send(Cmd::Shutdown);
    }
    /// The current endpoint's local address(es).
    pub fn local_addrs(&self) -> Vec<SocketAddr> {
        self.local.lock().map(|v| v.clone()).unwrap_or_default()
    }
}

enum Internal {
    Accepted(u32, Result<QuicLink, LinkError>),
    Dialed { generation: u32, expect: Option<String>, rotation_of: Option<LinkId>, instance: Option<String>, result: Result<QuicLink, LinkError> },
    Gone(LinkId, Option<CloseReason>),
}

struct Entry {
    link: Arc<QuicLink>,
    generation: u32,
    peer_instance: String,
    tx: Option<mpsc::UnboundedSender<ToWriter>>,
    /// A replacement is up: close gracefully at this time (rotation overlap).
    retire_at: Option<Instant>,
    /// A re-homing dial from the current identity is under way.
    rehoming: bool,
    kind: LinkKind,
    /// When the link came up (M4 latency pass: duplicate resolution prefers a fresh link over
    /// one that has been up longer than `DUPLICATE_FRESH`).
    since: RtInstant,
}

/// M4 §15.16 (stand-in 2026-12-04; provisional for orch): how long the accepting side holds a
/// second link that the same peer dialed while the first is fresh. The dialer decides which of
/// its connections stays: it keeps its first and closes the others. The accepting side cannot
/// tell which that is (a knock dial starts a connection every 500 ms, several can complete at
/// once, and the two ends see them in different orders), so it holds the later ones unreported:
/// if the link it reported goes down within the hold, a held one takes its place; a held link
/// that the dialer closes, or whose hold runs out, is dropped. Before, each end kept the first
/// it saw and closed the other; when those differed, neither end had a link.
const DUP_HOLD: Duration = Duration::from_secs(3);
/// Held duplicates in all (a peer cannot make this side keep more connections open).
const DUP_HELD_MAX: usize = 8;

/// Announced instances that are remembered (node-local; the Stand-in, issue #1, 8106368005).
const DISC_MAX: usize = 256;
/// When an announced peer is considered again whose address has no place for another dial.
const DIAL_WAIT: Duration = Duration::from_secs(1);

/// An inbound duplicate held back (see `DUP_HOLD`); `old`: the link it would replace.
struct DupHeld {
    link: QuicLink,
    kind: LinkKind,
    own_inst: String,
    generation: u32,
    old: LinkId,
    until: RtInstant,
}

/// A link writer's queue: urgent frames before the others, low ones after them, each kind in
/// order.
#[derive(Default)]
struct WriteQueue {
    urgent: std::collections::VecDeque<Box<[u8; FRAME_M_PLAIN]>>,
    normal: std::collections::VecDeque<Box<[u8; FRAME_M_PLAIN]>>,
    low: std::collections::VecDeque<Box<[u8; FRAME_M_PLAIN]>>,
}

impl WriteQueue {
    fn push(&mut self, f: ToWriter) {
        match f {
            ToWriter::Urgent(p) => self.urgent.push_back(p),
            ToWriter::Normal(p) => self.normal.push_back(p),
            ToWriter::Low(ps) => self.low.extend(ps.into_iter().map(Box::new)),
        }
    }

    /// The next frame, and whether it is the last low one.
    fn pop(&mut self) -> Option<(Box<[u8; FRAME_M_PLAIN]>, bool)> {
        if let Some(p) = self.urgent.pop_front().or_else(|| self.normal.pop_front()) {
            return Some((p, false));
        }
        self.low.pop_front().map(|p| (p, self.low.is_empty()))
    }
}

/// Old and new links both carry frames this long after a rotation, then the old one is flushed and
/// closed (no frame queued on it is lost).
const ROTATE_OVERLAP: Duration = Duration::from_secs(5);

/// How long `ManagerHandle::current_addrs` waits for the manager's answer (it normally takes well
/// under a millisecond).
const ADDRS_WAIT: Duration = Duration::from_secs(2);

/// Two links of one identity pair that both came up within this time are simultaneous dials,
/// resolved by the instance tie-break. A new link to a peer whose existing link is older than this
/// replaces it: the peer dialed again with the same identity because it lost the old link (its
/// network changed), and the old link is dead or about to be; the tie-break could keep the dead
/// link and close every new one until its idle timeout (M4 latency pass, stand-in 2026-12-02;
/// provisional for orch). A restarted device has a new internet node key, so it is not a
/// duplicate at all.
const DUPLICATE_FRESH: Duration = Duration::from_secs(10);

/// How long an outbound internet link that would lose a crossing dial is held before it is
/// reported (M4 latency pass, owner-approved design, stand-in 2026-12-02; provisional for orch).
const CROSS_HOLD: Duration = Duration::from_millis(250);

/// An outbound internet link held back (see `add_link_kind`).
struct HeldLink {
    link: QuicLink,
    kind: LinkKind,
    own_inst: String,
    until: RtInstant,
}

struct Disc {
    addrs: Vec<SocketAddr>,
    attempts: u32,
    next_try: Option<Instant>,
    dialing: bool,
}

struct Gen {
    node: Arc<QuicNode>,
    instance: String,
    retire_at: Option<Instant>,
}

pub struct LinkManager;

impl LinkManager {
    /// Starts the manager on the current tokio runtime.
    pub fn start(mut cfg: ManagerConfig, mut rng: Box<dyn CryptoRng + Send>, now_ms: u64) -> Result<(ManagerHandle, mpsc::UnboundedReceiver<LinkEvent>), LinkError> {
        let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();
        let (ev_tx, ev_rx) = mpsc::unbounded_channel();
        let local = Arc::new(std::sync::Mutex::new(Vec::new()));
        let first = match cfg.again.take() {
            Some((seed, port)) => {
                let mut id = || NodeIdentity::from_seed(0, now_ms, &crate::tls::provider(), &seed, &mut *rng).map_err(|_| LinkError::Tls("identity".into()));
                let port = if cfg.port == 0 { port } else { cfg.port };
                // the port of before may be taken by now: the new device then finds this one by mDNS
                bind_gen(id()?, SocketAddr::new(cfg.bind, port)).or_else(|_| bind_gen(id()?, SocketAddr::new(cfg.bind, 0)))?
            }
            None => new_gen(0, now_ms, SocketAddr::new(cfg.bind, cfg.port), &mut *rng)?,
        };
        if let (Ok(mut l), Ok(a)) = (local.lock(), first.node.local_addr()) {
            *l = vec![a];
        }
        let (mdns, mdns_rx) = if cfg.discovery {
            let (m, rx) = discover(&cfg.lan, &first)?;
            (Some(m), Some(rx))
        } else {
            (None, None)
        };
        let _ = ev_tx.send(LinkEvent::Interfaces(cfg.lan.clone()));
        let waiting = Waiting::default();
        let st = State {
            cfg,
            waiting: waiting.clone(),
            rng,
            gens: vec![first],
            links: HashMap::new(),
            held: Vec::new(),
            dup_held: Vec::new(),
            names: BTreeMap::new(),
            disc: BTreeMap::new(),
            gate: Gate::new(Instant::now()),
            dials: Gate::new(Instant::now()),
            next_id: 1,
            ev: ev_tx,
            mdns,
            internal_tx: None,
            rotated_at: Instant::now(),
            hold: false,
            local: local.clone(),
            created_ms: now_ms,
            started: Instant::now(),
        };
        tokio::spawn(st.run(cmd_rx, mdns_rx));
        Ok((ManagerHandle { cmd: cmd_tx, waiting, local }, ev_rx))
    }
}

/// Starts mDNS on `lan` with `cur` announced.
fn discover(lan: &[LanIf], cur: &Gen) -> Result<(Mdns, mpsc::UnboundedReceiver<MdnsEvent>), LinkError> {
    let port = cur.node.local_addr()?.port();
    let (mut m, rx) = Mdns::start(lan).map_err(|e| LinkError::Io(e.0))?;
    m.announce(&cur.instance, port).map_err(|e| LinkError::Io(e.0))?;
    Ok((m, rx))
}

fn new_gen(generation: u32, now_ms: u64, bind: SocketAddr, rng: &mut (dyn CryptoRng + Send)) -> Result<Gen, LinkError> {
    let id = NodeIdentity::generate(generation, now_ms, &crate::tls::provider(), rng).map_err(|_| LinkError::Tls("identity".into()))?;
    bind_gen(id, bind)
}

fn bind_gen(id: NodeIdentity, bind: SocketAddr) -> Result<Gen, LinkError> {
    let instance = id.instance();
    let node = Arc::new(QuicNode::bind(id, bind)?);
    Ok(Gen { node, instance, retire_at: None })
}

struct State {
    /// Shared with every handle.
    waiting: Waiting,
    cfg: ManagerConfig,
    rng: Box<dyn CryptoRng + Send>,
    gens: Vec<Gen>,
    links: HashMap<LinkId, Entry>,
    /// Outbound internet links held for `CROSS_HOLD` (crossing dials).
    held: Vec<HeldLink>,
    /// Inbound duplicates held for `DUP_HOLD`.
    dup_held: Vec<DupHeld>,
    /// `ManagerHandle::name_node`.
    names: BTreeMap<DeviceKey, NodeId>,
    disc: BTreeMap<String, Disc>,
    /// How many incoming links are taken, over all generations of the identity.
    gate: Arc<std::sync::Mutex<Gate>>,
    /// The same for this device's own dials to what is announced.
    dials: Arc<std::sync::Mutex<Gate>>,
    next_id: LinkId,
    ev: mpsc::UnboundedSender<LinkEvent>,
    mdns: Option<Mdns>,
    internal_tx: Option<mpsc::UnboundedSender<Internal>>,
    rotated_at: Instant,
    /// The LAN identity is held (`ManagerHandle::hold_rotation`).
    hold: bool,
    local: Arc<std::sync::Mutex<Vec<SocketAddr>>>,
    created_ms: u64,
    started: Instant,
}

fn backoff(attempts: u32) -> Duration {
    let s = 1u64 << attempts.min(5);
    Duration::from_secs(s).min(LINK_RECONNECT_MAX)
}

impl State {
    fn current(&self) -> &Gen {
        &self.gens[self.gens.len() - 1]
    }

    fn own_instance(&self, generation: u32) -> Option<&str> {
        self.gens.iter().find(|g| g.node.identity.generation == generation).map(|g| g.instance.as_str())
    }

    fn is_own(&self, inst: &str) -> bool {
        self.gens.iter().any(|g| g.instance == inst)
    }

    fn linked(&self, inst: &str) -> bool {
        self.links.values().any(|e| e.peer_instance == inst)
    }

    fn spawn_accept(&self, g: &Gen) {
        let Some(itx) = self.internal_tx.clone() else { return };
        let node = g.node.clone();
        let generation = node.identity.generation;
        let gate = self.gate.clone();
        tokio::spawn(async move {
            while let Some(inc) = node.incoming().await {
                let (itx, table) = (itx.clone(), node.table());
                if !inc.remote_address_validated() && Gate::busy(&gate) {
                    let _ = inc.retry();
                    continue;
                }
                // refused at once, so that an honest peer knows it and comes back later
                let Some(mut place) = Gate::enter(&gate, inc.remote_address().ip(), Instant::now()) else {
                    inc.refuse();
                    continue;
                };
                tokio::spawn(async move {
                    let mut r = tokio::select! {
                        r = QuicNode::complete(table, inc) => r,
                        () = place.ended() => Err(LinkError::Timeout),
                    };
                    place.up();
                    if let Ok(link) = &mut r {
                        link.keep(place);
                    }
                    let _ = itx.send(Internal::Accepted(generation, r));
                });
            }
        });
    }

    /// An instance is announced at `addrs`.
    fn announced(&mut self, instance: String, addrs: Vec<SocketAddr>) {
        if !self.disc.contains_key(&instance) && self.disc.len() >= DISC_MAX {
            // anybody can announce as many as it likes: one drawn at random goes, so no order of
            // announcing keeps the real ones out for long. A linked one stays
            let idle: Vec<String> = self.disc.iter().filter(|(i, d)| !d.dialing && !self.linked(i)).map(|(i, _)| i.clone()).collect();
            if idle.is_empty() {
                return;
            }
            let mut b = [0u8; 8];
            self.rng.fill_bytes(&mut b);
            self.disc.remove(&idle[(u64::from_le_bytes(b) % idle.len() as u64) as usize]);
        }
        let d = self.disc.entry(instance.clone()).or_insert(Disc { addrs: Vec::new(), attempts: 0, next_try: None, dialing: false });
        d.addrs = addrs;
        // a fresh announcement of a peer whose dials failed (it came back, e.g. after
        // Wi-Fi off and on): the redial backoff restarts, so it is dialed at once
        // (orchestrator, M3). Without failures nothing changes: resetting `next_try`
        // on every announcement would keep postponing the higher instance's dial.
        if d.attempts > 0 {
            d.attempts = 0;
            d.next_try = None;
        }
        self.consider(&instance);
    }

    fn dial(&mut self, addr: SocketAddr, expect: Option<String>, rotation_of: Option<LinkId>, place: Option<Place>) {
        let Some(itx) = self.internal_tx.clone() else { return };
        let node = self.current().node.clone();
        let generation = node.identity.generation;
        if let Some(inst) = &expect
            && let Some(d) = self.disc.get_mut(inst)
        {
            d.dialing = true;
        }
        let instance = expect.clone();
        tokio::spawn(async move {
            let result = match place {
                None => node.connect(addr).await,
                Some(mut place) => {
                    let mut r = tokio::select! {
                        r = node.connect(addr) => r,
                        () = place.ended() => Err(LinkError::Timeout),
                    };
                    place.up();
                    if let Ok(link) = &mut r {
                        link.keep(place);
                    }
                    r
                }
            };
            let _ = itx.send(Internal::Dialed { generation, expect, rotation_of, instance, result });
        });
    }

    /// The dial rule (§2.7): the lower instance dials at once; the higher after `LINK_DIAL_BACKOFF`
    /// if no link to that instance has appeared.
    fn consider(&mut self, inst: &str) {
        if self.is_own(inst) || self.linked(inst) {
            return;
        }
        let own = self.current().instance.clone();
        let now = Instant::now();
        let Some(d) = self.disc.get_mut(inst) else { return };
        if d.dialing {
            return;
        }
        let due = match d.next_try {
            Some(t) => t <= now,
            None => {
                if own.as_str() < inst {
                    true
                } else {
                    d.next_try = Some(now + LINK_DIAL_BACKOFF);
                    false
                }
            }
        };
        if due && let Some(a) = d.addrs.first().copied() {
            // whoever announces many instances at one address gets no more links that way than by dialing
            // here itself
            match Gate::enter(&self.dials, a.ip(), now) {
                Some(place) => self.dial(a, Some(inst.to_string()), None, Some(place)),
                None => d.next_try = Some(now + DIAL_WAIT),
            }
        }
    }

    fn add_link(&mut self, generation: u32, link: QuicLink, rotation_of: Option<LinkId>) {
        let own_inst = self.own_instance(generation).unwrap_or_default().to_string();
        self.add_link_kind(generation, link, rotation_of, LinkKind::Lan, own_inst);
    }

    fn add_link_kind(&mut self, generation: u32, link: QuicLink, rotation_of: Option<LinkId>, kind: LinkKind, own_inst: String) {
        // Crossing internet dials (M4 latency pass, owner-approved design; provisional for orch).
        // Both ends keep the link whose client has the lower instance (the rule in `admit`). A
        // link that would lose such a crossing (its client is the higher instance of the pair),
        // whichever way it came, is held for CROSS_HOLD before it is reported; if the other
        // direction's link arrives meanwhile, that one is kept and the held one closed. Both ends
        // hold the same link (they agree on its client), so the app sees one link on each end and
        // no replacement (M3's invariant, `race_local`). A link dialed by the lower instance is
        // reported at once.
        if generation == ATTACHED && kind == LinkKind::Internet {
            let peer = *link.peer();
            let peer_instance = instance_name(&peer);
            let (client, other) = if link.is_client { (&own_inst, &peer_instance) } else { (&peer_instance, &own_inst) };
            let linked = self.links.values().any(|e| e.generation == generation && *e.link.peer() == peer);
            if client > other {
                if !linked && !self.held.iter().any(|h| *h.link.peer() == peer) {
                    self.held.push(HeldLink { link, kind, own_inst, until: RtInstant::now() + CROSS_HOLD });
                    return;
                }
            } else if let Some(i) = self.held.iter().position(|h| *h.link.peer() == peer) {
                self.held.remove(i).link.close(CloseReason::Duplicate);
            }
        }
        self.admit(generation, link, rotation_of, kind, own_inst);
    }

    /// Held outbound links whose hold has passed are reported now.
    fn release_held(&mut self) {
        let now = RtInstant::now();
        let mut i = 0;
        while i < self.held.len() {
            if self.held[i].until <= now {
                let h = self.held.remove(i);
                self.admit(ATTACHED, h.link, None, h.kind, h.own_inst);
            } else {
                i += 1;
            }
        }
        // held duplicates whose hold ran out: the dialer kept the link already reported
        let mut i = 0;
        while i < self.dup_held.len() {
            if self.dup_held[i].until <= now {
                self.dup_held.remove(i).link.close(CloseReason::Duplicate);
            } else {
                i += 1;
            }
        }
    }

    fn admit(&mut self, generation: u32, link: QuicLink, rotation_of: Option<LinkId>, kind: LinkKind, own_inst: String) {
        let peer = *link.peer();
        let peer_instance = instance_name(&peer);
        // duplicates: same identity pair already linked
        let client_inst = |client: bool| if client { own_inst.clone() } else { peer_instance.clone() };
        let new_client = client_inst(link.is_client);
        // (a link already being retired is not compared against: its replacement is)
        if let Some((&old_id, old)) = self.links.iter().find(|(_, e)| e.generation == generation && *e.link.peer() == peer && e.retire_at.is_none()) {
            let old_client = client_inst(old.link.is_client);
            let old_is_stale = old.since.elapsed() > DUPLICATE_FRESH && rotation_of.is_none();
            // a direct link is kept over a relayed one (tier 5 may start before a punch succeeds)
            let (new_relayed, old_relayed) = (kind == LinkKind::PeerRelay, old.kind == LinkKind::PeerRelay);
            let keep_old = if new_relayed != old_relayed {
                new_relayed
            } else if new_client == old_client && !old_is_stale && rotation_of.is_none() {
                // both dialed by the same side: the dialer keeps its first; the accepting side
                // holds the later one until it knows which the dialer kept (`DUP_HOLD`)
                if !link.is_client && self.dup_held.len() < DUP_HELD_MAX {
                    self.dup_held.push(DupHeld { link, kind, own_inst: own_inst.clone(), generation, old: old_id, until: RtInstant::now() + DUP_HOLD });
                    return;
                }
                true
            } else {
                !old_is_stale && new_client >= old_client
            };
            if keep_old {
                link.close(CloseReason::Duplicate);
                // the link this one was to replace (a rotation or a re-homing) is still retired: the
                // surviving duplicate already joins the same pair from the current identity.
                // Without this, a simultaneous rotation leaked the replaced link (M3 acceptance,
                // `simultaneous_rotation`, intermittent on Linux)
                if let Some(r) = rotation_of
                    && let Some(e) = self.links.get_mut(&r)
                {
                    e.retire_at.get_or_insert(Instant::now() + ROTATE_OVERLAP);
                }
                return;
            }
            if old_is_stale {
                // most likely dead (the peer dialed again because it lost it): closed at once
                old.link.close(CloseReason::Duplicate);
            } else if let Some(e) = self.links.get_mut(&old_id) {
                // a live link is retired like a rotated one: both ends keep it for
                // ROTATE_OVERLAP and the writer flushes what is queued, so frames in flight on it
                // are delivered (M4 latency pass, stand-in 2026-12-03, provisional for orch: a
                // crossing dial that came up after the hold replaced a working link at once and
                // lost a fragment of a contact request; it came again only at the next summary)
                e.retire_at.get_or_insert(Instant::now() + ROTATE_OVERLAP);
            }
        }
        let id = self.next_id;
        self.next_id += 1;
        let link = Arc::new(link);
        // `Up` before the reader and the stream acceptor start (M4 §15.16, stand-in 2026-12-04;
        // provisional for orch): they send on the same channel, and a frame the peer had already
        // sent could reach the engine ahead of `Up`. The router dropped it (no such link), took
        // the next part of the route message for a gap (M2 §6.1) and dropped the link, while the
        // engine kept it: a first contact stalled with its link up and nothing moving on it.
        link.prefer_mask();
        let whose = if kind == LinkKind::Lan { Vec::new() } else { self.names.iter().filter(|(_, n)| **n == peer).map(|(d, _)| *d).collect() };
        let _ = self.ev.send(LinkEvent::Up { id, peer, link_secret: link.link_secret(), rtt_ms: link.rtt_ms(), metered: self.cfg.metered, kind, dialed: link.is_client, whose });
        let (tx, mut wrx) = mpsc::unbounded_channel::<ToWriter>();
        // writer: urgent frames first (`WriteQueue`); QUIC buffers about one congestion window,
        // so the rest waits here. When its channel closes (graceful retire), it flushes, finishes
        // the stream and closes the link with ROTATED
        let w = link.clone();
        let wev = self.ev.clone();
        let waiting = self.waiting.clone();
        tokio::spawn(async move {
            let mut ok = true;
            let mut q = WriteQueue::default();
            let mut open = true;
            loop {
                while open {
                    match wrx.try_recv() {
                        Ok(f) => q.push(f),
                        Err(mpsc::error::TryRecvError::Empty) => break,
                        Err(mpsc::error::TryRecvError::Disconnected) => open = false,
                    }
                }
                // as `pop` takes them; the low ones have their own `LowSent`
                let kind = if !q.urgent.is_empty() { Some(URGENT) } else { (!q.normal.is_empty()).then_some(NORMAL) };
                let Some((p, last_low)) = q.pop() else {
                    if !open {
                        break;
                    }
                    match wrx.recv().await {
                        Some(f) => q.push(f),
                        None => open = false,
                    }
                    continue;
                };
                w.fit_send_window();
                if w.send_plain(&p[..]).await.is_err() {
                    ok = false;
                    break;
                }
                if let Some(kind) = kind {
                    waiting.done(id, kind);
                }
                if last_low {
                    let _ = wev.send(LinkEvent::LowSent { id });
                }
            }
            drop((wrx, q));
            waiting.forget(id);
            if ok {
                w.finish_and_close(CloseReason::Rotated).await;
            }
        });
        // M4 tier 5: extra streams the peer opens on an internet link
        if kind != LinkKind::Lan {
            let x = link.clone();
            let ev = self.ev.clone();
            tokio::spawn(async move {
                while let Some((send, recv)) = x.accept_extra().await {
                    if ev.send(LinkEvent::Stream { id, send, recv }).is_err() {
                        break;
                    }
                }
            });
        }
        // reader
        let r = link.clone();
        let ev = self.ev.clone();
        let itx = self.internal_tx.clone();
        tokio::spawn(async move {
            loop {
                match r.recv_plain().await {
                    Ok(plain) => {
                        if ev.send(LinkEvent::Frame { id, plain }).is_err() {
                            break;
                        }
                    }
                    Err(e) => {
                        let reason = match e {
                            LinkError::Closed(r) => r,
                            LinkError::Frame => Some(CloseReason::FrameError),
                            _ => None,
                        };
                        if let Some(itx) = itx {
                            let _ = itx.send(Internal::Gone(id, reason));
                        }
                        break;
                    }
                }
            }
        });
        if let Some(d) = self.disc.get_mut(&peer_instance) {
            d.attempts = 0;
            d.next_try = None;
            d.dialing = false;
        }
        let current = self.current().node.identity.generation;
        let remote = link.remote();
        self.links.insert(id, Entry { link, generation, peer_instance, tx: Some(tx), retire_at: None, rehoming: false, kind, since: RtInstant::now() });
        if let Some(old) = rotation_of
            && let Some(e) = self.links.get_mut(&old)
        {
            e.retire_at.get_or_insert(Instant::now() + ROTATE_OVERLAP);
        }
        // a link on an old identity (the peer rotated and dialed our old endpoint): re-home it at
        // once from the current identity to the address it came from (the peer's new endpoint)
        if generation != current
            && generation != ATTACHED
            && let Some(e) = self.links.get_mut(&id)
        {
            e.rehoming = true;
            self.dial(remote, None, Some(id), None);
        }
    }

    fn gone(&mut self, id: LinkId, reason: Option<CloseReason>) {
        let Some(e) = self.links.remove(&id) else { return };
        let _ = self.ev.send(LinkEvent::Down { id, reason });
        // duplicates held against this link: the dialer kept one of them (the first is admitted;
        // any other is then held against that one)
        let mut i = 0;
        let mut waiting = Vec::new();
        while i < self.dup_held.len() {
            if self.dup_held[i].old == id {
                waiting.push(self.dup_held.remove(i));
            } else {
                i += 1;
            }
        }
        for h in waiting {
            self.admit(h.generation, h.link, None, h.kind, h.own_inst);
        }
        let reconnect = !matches!(reason, Some(CloseReason::Duplicate | CloseReason::Rotated | CloseReason::Shutdown));
        if reconnect && let Some(d) = self.disc.get_mut(&e.peer_instance) {
            d.attempts += 1;
            d.next_try = Some(Instant::now() + backoff(d.attempts));
            d.dialing = false;
        }
    }

    fn rotate(&mut self) {
        let generation = self.current().node.identity.generation + 1;
        let now_ms = self.created_ms + self.started.elapsed().as_millis() as u64;
        let Ok(g) = new_gen(generation, now_ms, SocketAddr::new(self.cfg.bind, 0), &mut *self.rng) else { return };
        if let Some(m) = &mut self.mdns
            && let Ok(a) = g.node.local_addr()
        {
            let _ = m.announce(&g.instance, a.port());
        }
        if let (Ok(mut l), Ok(a)) = (self.local.lock(), g.node.local_addr()) {
            *l = vec![a];
        }
        self.spawn_accept(&g);
        let retire = Instant::now() + Duration::from_secs(30);
        for old in &mut self.gens {
            old.retire_at.get_or_insert(retire);
        }
        self.gens.push(g);
        let live: Vec<(LinkId, SocketAddr)> = self.links.iter().filter(|(_, e)| e.retire_at.is_none() && e.kind == LinkKind::Lan).map(|(id, e)| (*id, e.link.remote())).collect();
        for (id, a) in live {
            if let Some(e) = self.links.get_mut(&id) {
                e.rehoming = true;
            }
            self.dial(a, None, Some(id), None);
        }
        self.rotated_at = Instant::now();
        let _ = self.ev.send(LinkEvent::Rotated { generation });
    }

    fn retire_old(&mut self) {
        let now = Instant::now();
        let cur = self.current().node.identity.generation;
        let mut keep = Vec::new();
        for g in std::mem::take(&mut self.gens) {
            let generation = g.node.identity.generation;
            let has_links = self.links.values().any(|e| e.generation == generation);
            let expired = g.retire_at.is_some_and(|t| t <= now);
            if generation != cur && (expired || (!has_links && g.retire_at.is_some())) {
                if let Some(m) = &mut self.mdns {
                    m.withdraw(&g.instance);
                }
                g.node.close(CloseReason::Rotated);
            } else {
                keep.push(g);
            }
        }
        self.gens = keep;
    }

    async fn run(mut self, mut cmd: mpsc::UnboundedReceiver<Cmd>, mut mdns_rx: Option<mpsc::UnboundedReceiver<MdnsEvent>>) {
        let (itx, mut irx) = mpsc::unbounded_channel();
        self.internal_tx = Some(itx);
        let g0 = Gen { node: self.gens[0].node.clone(), instance: self.gens[0].instance.clone(), retire_at: None };
        self.spawn_accept(&g0);
        let mut tick = tokio::time::interval(Duration::from_millis(250));
        loop {
            // a held link is reported as soon as its hold ends, not at the next tick
            let hold_end = self.held.iter().map(|h| h.until).chain(self.dup_held.iter().map(|h| h.until)).min();
            tokio::select! {
                _ = tokio::time::sleep_until(hold_end.unwrap_or_else(RtInstant::now)), if hold_end.is_some() => self.release_held(),
                c = cmd.recv() => match c {
                    None | Some(Cmd::Shutdown) => break,
                    Some(Cmd::Send(id, f)) => {
                        let kind = match f {
                            ToWriter::Urgent(_) => Some(URGENT),
                            ToWriter::Normal(_) => Some(NORMAL),
                            ToWriter::Low(_) => None,
                        };
                        let taken = self.links.get(&id).and_then(|e| e.tx.as_ref()).is_some_and(|tx| tx.send(f).is_ok());
                        if let Some(kind) = kind.filter(|_| !taken) {
                            self.waiting.done(id, kind);
                        }
                    }
                    Some(Cmd::Close(id)) => {
                        if let Some(e) = self.links.get(&id) {
                            e.link.close(CloseReason::Done);
                        }
                    }
                    Some(Cmd::AddPeer(a)) => self.dial(a, None, None, None),
                    #[cfg(feature = "tap")]
                    Some(Cmd::Announced(instance, addrs)) => self.announced(instance, addrs),
                    Some(Cmd::Attach(link, kind, own)) => self.add_link_kind(ATTACHED, *link, None, kind, instance_name(&own)),
                    Some(Cmd::NameNode(device, node)) => {
                        self.names.insert(device, node);
                    }
                    Some(Cmd::KeepNames(devices)) => {
                        let keep: BTreeSet<DeviceKey> = devices.into_iter().collect();
                        self.names.retain(|d, _| keep.contains(d));
                    }
                    Some(Cmd::OpenStream(id, reply)) => {
                        match self.links.get(&id) {
                            Some(e) => {
                                let l = e.link.clone();
                                tokio::spawn(async move {
                                    let _ = reply.send(l.open_extra().await.ok());
                                });
                            }
                            None => {
                                let _ = reply.send(None);
                            }
                        }
                    }
                    Some(Cmd::RotateNow) => self.rotate(),
                    Some(Cmd::Hold(true)) => self.hold = true,
                    Some(Cmd::Hold(false)) => {
                        if std::mem::take(&mut self.hold) {
                            self.rotate();
                        }
                    }
                    Some(Cmd::Discover) => {
                        if self.mdns.is_none() {
                            match discover(&self.cfg.lan, self.current()) {
                                Ok((m, rx)) => {
                                    self.mdns = Some(m);
                                    mdns_rx = Some(rx);
                                }
                                Err(e) => {
                                    let _ = self.ev.send(LinkEvent::DiscoveryFailed(e.to_string()));
                                }
                            }
                        }
                    }
                    Some(Cmd::Addrs(reply)) => {
                        let _ = reply.send(self.local.lock().map(|v| v.clone()).unwrap_or_default());
                    }
                },
                Some(m) = async { match &mut mdns_rx { Some(r) => r.recv().await, None => std::future::pending().await } } => match m {
                    MdnsEvent::Resolved { instance, addrs } => self.announced(instance, addrs),
                    MdnsEvent::Removed { instance } => {
                        self.disc.remove(&instance);
                    }
                },
                Some(i) = irx.recv() => match i {
                    Internal::Accepted(generation, Ok(link)) => self.add_link(generation, link, None),
                    Internal::Accepted(_, Err(_)) => {}
                    Internal::Dialed { generation, expect, rotation_of, instance, result } => {
                        if let Some(inst) = &instance && let Some(d) = self.disc.get_mut(inst) {
                            d.dialing = false;
                        }
                        match result {
                            Ok(link) => {
                                if let Some(n) = &expect && instance_name(link.peer()) != *n {
                                    link.close(CloseReason::NameMismatch);
                                    continue;
                                }
                                self.add_link(generation, link, rotation_of);
                            }
                            Err(_) => {
                                if let Some(inst) = &instance && let Some(d) = self.disc.get_mut(inst) {
                                    d.attempts += 1;
                                    d.next_try = Some(Instant::now() + backoff(d.attempts));
                                }
                            }
                        }
                    }
                    Internal::Gone(id, reason) => self.gone(id, reason),
                },
                _ = tick.tick() => {
                    self.release_held();
                    if !self.hold && self.rotated_at.elapsed() >= self.cfg.rotation {
                        self.rotate();
                    }
                    // graceful retire of replaced links: dropping the writer's sender makes it
                    // flush, finish and close
                    let now = Instant::now();
                    for e in self.links.values_mut() {
                        if e.retire_at.is_some_and(|t| t <= now) {
                            e.tx = None;
                        }
                    }
                    self.retire_old();
                    let insts: Vec<String> = self.disc.keys().cloned().collect();
                    for i in insts {
                        self.consider(&i);
                    }
                }
            }
        }
        for e in self.links.values() {
            e.link.close(CloseReason::Shutdown);
        }
        for g in &self.gens {
            g.node.close(CloseReason::Shutdown);
        }
        if let Some(m) = self.mdns.take() {
            m.shutdown();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(n: u8) -> Box<[u8; FRAME_M_PLAIN]> {
        Box::new([n; FRAME_M_PLAIN])
    }

    #[test]
    fn urgent_frames_go_first_low_ones_last_and_each_kind_keeps_its_order() {
        let mut q = WriteQueue::default();
        for f in [ToWriter::Low(vec![*frame(20), *frame(21)]), ToWriter::Normal(frame(1)), ToWriter::Normal(frame(2)), ToWriter::Urgent(frame(10)), ToWriter::Normal(frame(3)), ToWriter::Urgent(frame(11))] {
            q.push(f);
        }
        let order: Vec<(u8, bool)> = std::iter::from_fn(|| q.pop()).map(|(p, l)| (p[0], l)).collect();
        assert_eq!(order, vec![(10, false), (11, false), (1, false), (2, false), (3, false), (20, false), (21, true)]);
        // a frame queued while low ones wait still goes before them
        q.push(ToWriter::Low(vec![*frame(22), *frame(23)]));
        assert_eq!(q.pop().map(|(p, l)| (p[0], l)), Some((22, false)));
        q.push(ToWriter::Normal(frame(4)));
        assert_eq!(q.pop().map(|(p, l)| (p[0], l)), Some((4, false)));
        assert_eq!(q.pop().map(|(p, l)| (p[0], l)), Some((23, true)));
    }
}
