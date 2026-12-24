//! The engine (M3 spec §5.1–§5.7): one thread owns the store, the account, the session device and
//! the router; it steps them in input order and commits each iteration in one main-database
//! transaction. I/O (links, timers, minting) runs on the tokio runtime and talks to it through one
//! channel.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use hp_crypto::{SecretBytes, XWingPublicKey, XWingSecretKey};
use hp_identity::own_again::OwnRef;
use hp_identity::account::{self, InviteOptions, RequestClaim, RequestOutcome};
use hp_identity::invite::{build_request_on, InviteSecrets};
use hp_identity::manifest::ManifestDecision;
use hp_identity::Account;
use hp_link::{LinkEvent, LinkManager, ManagerConfig, ManagerHandle};
use hp_platform::{KeyVault, LanIf, UserAuth};
use hp_route::{Input as RIn, Output as ROut, OwnKept, OwnPlace, PersistChange, RouteEvent, Router, RouteParams, TagSource};
use hp_session::opener::InviteOpener;
use hp_session::setup::{self, SetupTo};
use hp_session::store::{self as sstore, OutRow};
use hp_session::{Bringer, Device, Event as SEv, Known, NoTrace, SessionError};
use hp_store::sql::{params, OptionalExtension};
use hp_store::{BucketKind, OwnRow, RelayOp, Store};
use hp_wire::consts::{BUNDLE_MAX_LIFETIME_MAILBOX, ENVELOPE_LEN, FRAME_M_PLAIN, LINK_IDLE_TIMEOUT, LINK_KEEPALIVE, POSTAGE_BITS_MSG, RECEIPT_BATCH, TYPING_RESEND, TYPING_TIMEOUT};
use hp_wire::session::{ctype, ContentObject, Envelope, SetupMode};
use hp_wire::{AddressKeySet, Bundle, Frame, FrameSize, Invite, InviteKind, RequestBody};
use rand_core::CryptoRng;
use subtle::ConstantTimeEq;
use tokio::sync::mpsc;

use crate::api::{self, Command, CommandId, ConvId, ConversationItem, ErrorKind, Event, MessageId};
use crate::late::LateStamps;
use crate::outbound;
use crate::power::{contribution, router_level, Clock, PowerState};
use crate::view::{self, Effect};

#[cfg(test)]
mod claims;
mod linking;
mod pairing;

/// Node configuration.
pub struct Config {
    pub dir: PathBuf,
    /// Mobile runtime: 2 worker threads (HLD §15).
    pub mobile: bool,
    /// mDNS discovery (off in tests that add peers by hand).
    pub discovery: bool,
    pub bind: std::net::IpAddr,
    /// Peers to dial at start (tests only, M3 spec §3.2).
    pub peers: Vec<std::net::SocketAddr>,
    pub rotation: Duration,
    /// LAN interfaces (K2); `None` = the platform default.
    pub lan: Option<Vec<LanIf>>,
    /// Fixed port of the first link identity (tests only; 0 = random).
    pub port: u16,
    /// A label for the engine thread's name (traces, tests).
    pub label: String,
    /// M4: the internet overlay (`hp-net`); `None` = LAN only.
    pub internet: Option<InternetConfig>,
    /// Tests only: run like a slower device (see `SimCpu`).
    pub sim_cpu: Option<SimCpu>,
    /// Simulator and tests only (feature `sim`, M4 §15.24): the router's minimum postage bits for
    /// message bundles, below `POSTAGE_BITS_MSG`, so a test world can take cheap junk bundles.
    #[cfg(feature = "sim")]
    pub sim_min_postage: Option<u8>,
    /// M4 §15.16: mint postage with the GPU beside the CPU, where the build has `hp-mint-gpu`
    /// (feature `gpu-mint`) and the device has a GPU that passes its check. `hp-api` sets it from
    /// `NodeOptions::gpu_mint`; tests leave it off, so that they do not depend on the machine's
    /// GPU. §15.19: a probe that did not finish turns it off for the install (`gpu_gate`).
    pub gpu_mint: bool,
    /// Tests only (M3 spec §10.7): stop dead at this persist point, as if the process were killed.
    #[cfg(feature = "crash-points")]
    pub crash: Option<CrashAt>,
}

/// A slower device for the latency tests (M4 latency pass, stand-in 2026-12-03; spec §15.14):
/// postage is minted on at most `mint_threads` threads and takes `mint_slowdown` times as long as
/// on the machine running the test, and the rest of the engine thread's work takes `slowdown`
/// times as long. The difference is slept, so the wall time of that work scales without taking
/// more of the machine. Work on the runtime's tasks (QUIC, the DHT) is not slowed.
///
/// Minting has its own factor because the vectorized minter (spec §15.16) gains more on this
/// machine than on a phone: one factor for both would make a phone's minting too fast.
///
/// `gpu_mint_rate` models the GPU helper (§15.16) of that device: tries per second it adds to
/// the CPU's search, 0 for none. The test machine still mints on its CPU alone; a stamp that
/// took `t` here after `n` tries takes `n / (n / (t × mint_slowdown) + gpu_mint_rate)` there,
/// the two rates added, and never less than `t`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SimCpu {
    pub mint_threads: usize,
    pub slowdown: f64,
    pub mint_slowdown: f64,
    pub gpu_mint_rate: f64,
}

impl SimCpu {
    /// How much longer than `t` a minting of `tries` tries that took `t` here takes on the
    /// modelled device.
    fn mint_extra(&self, t: std::time::Duration, tries: u64) -> std::time::Duration {
        let cpu = t.mul_f64(self.mint_slowdown.max(1.0));
        if self.gpu_mint_rate <= 0.0 || tries == 0 || cpu.is_zero() {
            return cpu.saturating_sub(t);
        }
        let n = tries as f64;
        std::time::Duration::from_secs_f64(n / (n / cpu.as_secs_f64() + self.gpu_mint_rate)).saturating_sub(t)
    }
}

/// Where a crash-point test stops the engine (feature `crash-points`; M3 spec §10.7).
#[cfg(feature = "crash-points")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CrashAt {
    /// Right after the n-th main-DB commit (1-based), before anything else.
    MainCommit(u32),
    /// After the n-th main commit that has relay changes, before the relay commit.
    BeforeRelayCommit(u32),
    /// On the n-th `BundlesBuilt` input, before it is applied (rows stay with no bundle).
    BeforeBuilt(u32),
    /// M5a step 6d: before the n-th main commit whose step sends an own address key set: the
    /// transaction that made the set (a rotation's, a revocation's, a mailbox update's) is durable,
    /// the rows of its sends are not.
    BeforeSetCommit(u32),
}

impl Config {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir, mobile: false, discovery: true, bind: std::net::IpAddr::V4(std::net::Ipv4Addr::UNSPECIFIED), peers: Vec::new(), rotation: hp_wire::consts::NODE_KEY_ROTATION_LAN, lan: None, port: 0, label: String::new(), internet: None, sim_cpu: None, gpu_mint: false, #[cfg(feature = "sim")] sim_min_postage: None, #[cfg(feature = "crash-points")] crash: None }
    }
}

/// M4 internet overlay settings (`hp_net::node::NetConfig`).
#[derive(Clone, Debug, Default)]
pub struct InternetConfig {
    /// Try a UPnP port mapping (spec N9).
    pub portmap: bool,
    /// DHT bootstrap nodes; `None` = the public ones.
    pub bootstrap: Option<Vec<String>>,
    /// The DHT socket's port (0 = random).
    pub port: u16,
    /// Tests only: the address to publish as reflexive and mapped (no UPnP).
    pub advertise: Option<std::net::SocketAddrV4>,
    /// Tests only: take the relay role (the probe protocol of M4 §3.4 is not built).
    pub relay: bool,
    /// Tests only: the relay proof of work's bits (`None`: `RELAY_POW_BITS`).
    pub pow_bits: Option<u32>,
    /// Tests only: do not look for anchors.
    pub no_anchors: bool,
}

/// Platform services (HLD §15), injected.
pub struct Platform {
    pub vault: Box<dyn KeyVault + Send>,
    pub auth: Box<dyn UserAuth + Send>,
    pub power: Arc<dyn PowerState>,
    pub lan_interfaces: Box<dyn hp_platform::LanInterfaces + Send>,
    pub clock: Arc<dyn Clock>,
    pub rng: Box<dyn CryptoRng + Send>,
    /// The socket hook (M3 spec §5.10): the preview fetcher's every resolution and connection.
    pub net: Arc<dyn crate::preview::Net>,
    /// M4: how the internet node starts (production: `hp_net::node::ProductionNet`).
    pub internet: Arc<dyn hp_net::node::NetFactory>,
}

pub(crate) enum EngineInput {
    Command(CommandId, Command),
    Link(LinkEvent),
    Tick,
    /// Built outbox rows: (row, bundle, the bound links of a bundle sent without postage; none
    /// for a stamped one).
    Built(Vec<(i64, Bundle, Vec<u64>)>),
    /// M4 §15.15: the postage nonce minted later for a row sent without it: (row, bundle id, nonce).
    Stamped(i64, [u8; 16], [u8; 8]),
    Preview(Result<(String, String, String), (String, String)>),
    /// M4: the internet node started.
    NetReady(hp_net::node::NetHandle),
    /// M4 §6.3: a request rebuilt off the engine thread for its re-send (inviter, request, work).
    RequestBuilt([u8; 32], Vec<u8>, u8),
    /// M4 §6.3: a first request built off the engine thread (inviter, build number, request;
    /// `None` when the build failed).
    FirstRequestBuilt([u8; 32], u64, Option<Vec<u8>>, crate::late::FirstPostage),
    Net(hp_net::node::NetEvent),
    /// M5a §3.2, R1: a revoking manifest signed off the engine thread, for the command that asked.
    RevocationSigned(CommandId, RevokeSigned),
}

/// M5a §3.2, R1: the AIK's signature of a revoking manifest, made off the engine thread
/// (`sign_revocation`); the commit (`Live::commit_revocation`) checks it again.
pub(crate) struct RevokeSigned {
    device: [u8; 16],
    /// The hash of the stored own manifest it was signed from (`account::revocation_base`).
    base: [u8; 32],
    result: Result<Vec<u8>, RevokeSignError>,
}

pub(crate) enum RevokeSignError {
    /// The command's passphrase opened a root seed of another account.
    Auth,
    Identity(hp_identity::IdentityError),
}

/// M5a §3.2, R1: the randomness of an AIK signature made off the engine thread, drawn from the
/// engine's own generator before the job starts (randomness is injected, HLD §15), and wiped on
/// drop. A signature draws 48 B (`AikSigningKey::sign`); a draw past the buffer aborts, as `OsRng`
/// does when the system generator fails: continuing without randomness is never acceptable.
struct Drawn {
    buf: zeroize::Zeroizing<[u8; Drawn::LEN]>,
    at: usize,
}

impl Drawn {
    const LEN: usize = 96;

    fn from(rng: &mut dyn CryptoRng) -> Self {
        let mut buf = zeroize::Zeroizing::new([0u8; Self::LEN]);
        rng.fill_bytes(&mut buf[..]);
        Self { buf, at: 0 }
    }
}

impl rand_core::TryRng for Drawn {
    type Error = core::convert::Infallible;
    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        let mut b = [0u8; 4];
        self.try_fill_bytes(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }
    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        let mut b = [0u8; 8];
        self.try_fill_bytes(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }
    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
        let Some(src) = self.at.checked_add(dst.len()).and_then(|end| self.buf.get(self.at..end)) else { std::process::abort() };
        dst.copy_from_slice(src);
        self.at += dst.len();
        Ok(())
    }
}

impl rand_core::TryCryptoRng for Drawn {}

/// M4 §6.3: a sent request due for a re-send (`Live::due_resends`).
struct Resend {
    inviter: [u8; 32],
    kind: InviteKind,
    invite_tag: [u8; 8],
    work: u8,
    setup: Vec<u8>,
}

/// M4 §6.3: a first request whose work and postage are minted off the engine thread. What it
/// keeps of the join (session, setup secret) stays here on the engine thread, in memory only,
/// until the request is built; dropping it wipes them (both zeroize on drop).
struct PendingRequest {
    /// The build's number (`REQUEST_BUILD`): a result is used only by the build that asked for it.
    build: u64,
    /// The join as it was when the build started: a join opened again since (a new sealed link,
    /// a new reply tag) does not take this request.
    link_sealed: Vec<u8>,
    reply: [u8; 8],
    /// The inviter's opened bundle, encoded (stored with the join once the request goes).
    bundle: Vec<u8>,
    sess: hp_session::session::Session,
    setup_bytes: Vec<u8>,
    setup_secret: SecretBytes<128>,
    invite_tag: [u8; 8],
    work: u8,
}

/// What the build thread gets: the inputs of `build_request_on` only. The setup message is the
/// request's own public part; no secret leaves the engine thread.
struct RequestJob {
    inviter: [u8; 32],
    build: u64,
    kind: InviteKind,
    invite_tag: [u8; 8],
    work: u8,
    setup: Vec<u8>,
}

/// The number of the next first-request build (unique within the process, across restarts of
/// the account's state).
static REQUEST_BUILD: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// A `joining` row of a sent request: inviter, sealed link, last send, work level, setup message.
type JoiningSent = (Vec<u8>, Vec<u8>, i64, i64, Vec<u8>);

/// The contact layer's view of a peer.
struct Contact {
    name: String,
    tag_key: Option<SecretBytes<32>>,
    route_tag: Option<[u8; 8]>,
    announced: bool,
}

/// Why [`Live::send_to_mailbox`] sent nothing.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[cfg_attr(not(test), allow(dead_code, reason = "returned by the 6d/6e seam"))]
enum MailboxSendError {
    /// Not one of this account's active mailboxes (`account::current_mailboxes`), or an object
    /// that is not a valid `MAILBOX_BACKUP` or `MAILBOX_BACKUP_RETAG`, or none at all.
    NotAllowed,
    /// No device of the mailbox has a live bound link ([`Live::backup_route`]) and a session.
    NoLink,
}

/// M5a §6.1: a backup object that came on live link `link`, in the session of `from`'s device.
struct BackupIn {
    from: DevKey,
    link: u64,
    ctype: u8,
    sent_ms: u64,
    payload: zeroize::Zeroizing<Vec<u8>>,
}

/// What the session layer did with a bundle that the router gave it, for one without an ack secret.
#[derive(Clone, Copy)]
enum Taken {
    Yes,
    /// Nothing opens it: carried on as any relay's.
    No,
    /// As `No`, but it is given again once there may be room (M1b §6.3).
    NoRoom,
}

/// A loaded account.
struct Live {
    store: Store,
    account: Account,
    dev: Device,
    router: Router,
    contacts: BTreeMap<[u8; 32], Contact>,
    // per iteration
    out: Vec<OutRow>,
    arrivals: Vec<Arrived>,
    /// Content objects the session layer refused to send (content type, error); nothing of them
    /// was stored or sent. `Engine::input` reports them as `Event::Error` (z1).
    refused: Vec<(u8, SessionError)>,
    extra_fx: Vec<Effect>,
    /// M5a §2.5 step 7: own devices a normal-session message came from this iteration (E's
    /// verdict on a new device).
    own_seen: Vec<[u8; 16]>,
    frames: Vec<(u64, Vec<u8>)>,
    /// Sender-side pacing per link (M3): bundle frames wait for the tokens the receiver's bucket
    /// grants (TOKEN_BURST, TOKEN_RATE_M), so none is refused; control frames pass at once.
    pace: HashMap<u64, Pace>,
    acks_after: Vec<([u8; 16], [u8; 16])>,
    /// Delivered bundles without an ack secret: (bundle, consumed?).
    no_ack_after: Vec<([u8; 16], Taken)>,
    /// Own bundles of an earlier run that no stranger had, as far as `relay.db` knows.
    own_after: Vec<OwnUnseen>,
    /// The last relay commit failed: the frames that go with it wait (`Engine::store_and_flush`).
    relay_behind: bool,
    /// Own bundles that have ended in the router. The row of each in `relay.db` goes once the outbox
    /// row has gone (`write_relay`).
    own_ended: BTreeSet<[u8; 16]>,
    built_rows: Vec<(i64, Bundle, Vec<u64>)>,
    purged: Vec<[u8; 16]>,
    carried: Vec<[u8; 16]>,
    identity: Vec<IdOp>,
    dirty: bool,
    // routing and session bookkeeping
    next_tag: u64,
    tag_bundle: HashMap<u64, [u8; 16]>,
    frag_bundle: HashMap<([u8; 8], u8), [u8; 16]>,
    building: BTreeSet<i64>,
    receipts: BTreeMap<[u8; 32], (u64, Vec<[u8; 8]>)>,
    typing_sent: HashMap<[u8; 32], u64>,
    typing_rx: HashMap<[u8; 32], u64>,
    read_receipts: bool,
    link_previews: bool,
    stats_built: u64,
    stats_flow: u64,
    level: Option<api::Contribution>,
    last_policy_ms: u64,
    last_diag_ms: u64,
    /// M4 §6.1: when the tags were last given to the internet node, and which.
    last_net_tags_ms: u64,
    /// M4 §15.16: give them at the next tick, not at the next 2-s round (an invite was opened).
    net_tags_now: bool,
    net_tags: Vec<[u8; 8]>,
    /// M4 §6.2: links to this device's anchors (private tags are shown on them only).
    anchor_links: Vec<u64>,
    /// M4 §6.2 tap: the link each received bundle came on (or the anchor it was handed to, for a
    /// cloaked one), until it reaches the session; and the count of own bundles that reached the
    /// session from a non-anchor link without passing an anchor, while there were anchors.
    recv_link: BTreeMap<[u8; 16], u64>,
    own_off_anchor: u64,
    /// M4 §6.4: the tag epoch the router's extra tags were last computed for (previous own
    /// address key sets are listened to per epoch), and the last rotation check.
    extra_epoch: u64,
    rotation_checked_ms: u64,
    /// The own prekey and address key set whose notice to contacts is in `out` (reviewer, upkeep
    /// B4): the commit that writes those rows clears their `rotation_unsent` marks, and until then
    /// they are not queued a second time.
    queued_spk: Option<u32>,
    queued_aks: Option<u64>,
    /// 6d: the set version whose `MailboxAsk`s are in `out` (`rotation_unsent.mailbox_asks`), as
    /// the two above.
    queued_asks: Option<i64>,
    /// 6d: sync ops of an own set wait for an own manifest not yet published (`own_set_ops`):
    /// tried again at each tick.
    set_ops_wait: bool,
    /// The own manifest version whose publish is in `out` or `manifest_rows` (M5a §2.6): the
    /// commit that writes those rows clears its `manifest_publish_pending` mark, and until then it
    /// is not queued a second time.
    queued_manifest: Option<u64>,
    /// M5a §2.5 step 6: this device was linked and its session set-ups are still to be made
    /// (`link_setup_pending`, read at start); and whether they are in `link_rows`, so that the
    /// commit of their rows clears the mark.
    link_setup: bool,
    queued_link_setup: bool,
    /// The set-ups' outbox rows, apart from `out` until a commit has written them: the sessions
    /// stay in memory when a commit fails, and the next one stores them, so it must have these
    /// rows too. A session stored without its set-up would be skipped at the next start, and its
    /// device would never hear from this one.
    link_rows: Vec<OutRow>,
    /// M5a §3.2, R1: the own device whose revoking manifest is being signed off the engine thread
    /// (one revocation at a time).
    revoking: Option<[u8; 16]>,
    /// M5a §3.2, R1: a revocation committed in this iteration: its new address key set is sent
    /// only after the commit of the manifest's sends succeeded (`aks_held`, kept while that commit
    /// fails: each tick retries the commit), at the next tick (`aks_after_revoke`), so the
    /// manifest leaves in an engine step of its own. Its `rotation_unsent` mark sends it after a
    /// stop in between.
    aks_held: bool,
    /// R1 (Stand-in, orch): while `aks_held`, the manifest's outbox rows (those of
    /// `queued_manifest`), apart from `out` until a commit has written them. A failed commit keeps
    /// them, sealed once: sealing them again at each retry moved the sessions on with every tick,
    /// and past `MAX_SKIPPED_KEYS` lost messages a contact refused the manifest. A newer own
    /// manifest replaces them, rows for a device forgotten meanwhile go, and a stop drops them
    /// (the mark publishes again from the stored sessions).
    manifest_rows: Vec<OutRow>,
    aks_after_revoke: bool,
    /// M5a §2.5 step 6 (the session rule): the contacts the start check has still to look at, a
    /// batch per tick (`start_setups`).
    setup_check: VecDeque<[u8; 32]>,
    /// The session rule's setups (orch, 7972740741): their outbox rows, apart from `out` until a
    /// commit has written them. A failed commit keeps them, since its sessions stay in memory and
    /// a later commit would store them with no setup ever sent, and a stored session is what tells
    /// the next start that there is nothing to do. Rows for a device forgotten meanwhile go. A stop
    /// drops them with their sessions, neither stored, and the next start sets up again.
    setup_rows: Vec<OutRow>,
    /// R1: the revoked device, answered with `DeviceRevoked` by the commit that queues the
    /// manifest; the command (until told that a failed commit left the revocation pending).
    revoke_answer: Option<(Option<CommandId>, [u8; 16])>,
    /// M4 §6.3: inviters whose request is being rebuilt for a re-send.
    resending: BTreeSet<[u8; 32]>,
    /// M4 §6.3: first requests being built off the engine thread, by inviter (one at a time per
    /// inviter), and the builds to start after the identity work.
    pending_requests: BTreeMap<[u8; 32], PendingRequest>,
    request_jobs: Vec<RequestJob>,
    /// M4 §6.6: the backup's keys (from the root seed, once per start), the week last posted,
    /// whether the contents changed since, and the recovery tags a restored account looks up
    /// until `restore_until_ms`.
    recovery: Option<hp_identity::backup::RecoveryKeys>,
    backup_week: u32,
    backup_dirty: bool,
    restoring: Vec<[u8; 8]>,
    restore_until_ms: u64,
    /// Conversations whose graph gained messages since the last commit (graph positions are
    /// rewritten from the first one that moved).
    reorder: BTreeMap<[u8; 32], Vec<[u8; 8]>>,
    /// The graph order last written per conversation (graph positions are rewritten from the
    /// first index where it changed).
    last_order: HashMap<[u8; 32], Vec<[u8; 8]>>,
    /// M4 §15.15 ("send first, stamp later"; provisional for orch): each internet link's binding
    /// values, this end's and the other end's.
    link_bind: HashMap<u64, BindValues>,
    /// Links authenticated as a contact's device: the contact named, inside the end-to-end
    /// session, a binding value of this link. Link → (contact account, device), the device of the
    /// session the binding came in (issue #1, 7808489675: kept per device, so a row to one device
    /// of a contact never goes without postage on another device's link).
    bound: BTreeMap<u64, DevKey>,
    /// Link bindings this device sent: (contact, link), this end's value of that link.
    hinted: BTreeSet<([u8; 32], u64)>,
    /// Envelopes (`h16`) whose bundles are always stamped: the link bindings themselves.
    must_stamp: BTreeSet<[u8; 16]>,
    /// Own bundles sent without postage: outbox row → (bound links, when built). One link for a
    /// row to a device; a content chunk to an account tag goes on each bound link of the account.
    direct_rows: BTreeMap<i64, (Vec<u64>, u64)>,
    /// Rows in `building` whose bundle is not wanted: it is built under a tag of a set that the
    /// own device it goes to may not listen on any more (`rebuild_own`).
    building_old: BTreeSet<i64>,
    /// Bundles being built without postage: outbox row → each (link bound when the job started,
    /// its contact device). A link can go down before the bundle is built (`direct_link_now`).
    building_direct: BTreeMap<i64, Vec<(u64, DevKey)>>,
    /// The device key at the other end of each internet link.
    link_node: HashMap<u64, [u8; 32]>,
    /// A contact device's node key, from the link last bound to it (to recognise a replacement
    /// link).
    node_of: HashMap<DevKey, [u8; 32]>,
    /// Bound links that went down: link → (contact device, when). Their direct rows wait up to
    /// `REBIND_MS` for another link to the same device to be bound, then are stamped.
    lost_bound: HashMap<u64, (DevKey, u64)>,
    /// `bound` by contact device (device → one bound link), shared with the build jobs: a bundle
    /// whose device gets a bound link while its job is minting the bundles before it goes
    /// without postage (`share_bound`).
    bound_share: BoundShare,
    /// M4 §15.15 (provisional for orch): the tier-5 hint, contact devices whose last link was
    /// relayed → until when the hint holds. Kept in the settings table (`relay_hint`).
    relay_hint: RelayHints,
    /// Rows whose postage is being minted later.
    stamping: BTreeSet<i64>,
    /// Their queue, which gives way to bundles that were never sent (`late`).
    late: Arc<LateStamps>,
    /// First requests whose own proof is done and whose fragments aren't being minted yet: the late
    /// stamps wait over that gap too (`build_pending` lets them go).
    request_first: Vec<crate::late::FirstPostage>,
    /// Link bindings received this iteration.
    bindings_in: Vec<BindingIn>,
    /// §15.34: links newly bound to a contact device this iteration, for the internet node.
    contact_bound: Vec<(u64, [u8; 32], [u8; 16])>,
    /// M1a §6.9: a claim was proven since the contacts were last refreshed.
    claims_proven: bool,
    /// The claims open here, by the unproven contact's id: the account claimed (`follow_claims`).
    claims: BTreeMap<[u8; 32], [u8; 32]>,
    /// Claims settled and not yet told to the app: the account claimed, proven or not.
    claims_told: Vec<([u8; 32], bool)>,
    /// The link of the bundle the session is opening now.
    deliver_link: Option<u64>,
    /// Postage threads (all cores; the old-phone model's in tests), for requests.
    mint_threads: usize,
    /// M5a §4.4 (step 6b): the lost-op repair between own devices.
    repair: crate::repair::Repair,
    /// When the repair last ran from the tick (once a second).
    last_repair_ms: u64,
    /// M5a §4.5 (step 6b): the `forward_out` rows sent this iteration; the commit that writes
    /// their outbox rows clears them.
    fwd_sent: Vec<crate::forward::Out>,
    /// M1a §5.4 (`idsent`), for the next commit: the objects of this account that contact devices
    /// say they have, and the contact devices that showed they are there.
    id_got: Vec<(DevKey, [u8; 8])>,
    id_shown: BTreeSet<DevKey>,
    /// What went to an own device again in this iteration (`own_again`), cleared by its commit.
    again_sent: Vec<i64>,
    /// M5a §4.5: messages sent in this iteration that a listed device had no session for; the
    /// commit that stores them puts them in `forward_out`.
    waits: Vec<crate::forward::Out>,
    /// The same for this account's identity objects: marks (`identity_due`) set in this iteration,
    /// and those served in it and not yet committed.
    id_missed: Vec<crate::forward::Due>,
    /// §4.1: what each own device was sent of what was read here with receipts off, on the link that
    /// is up; its mark goes once that link has proven itself.
    read_sent: BTreeMap<[u8; 16], crate::forward::ReadSent>,
    /// What the user read here: conversation, messages, when. Written by the commit that has the
    /// `READ`'s rows, or the own devices' marks.
    read_here: Vec<([u8; 16], Vec<[u8; 8]>, u64)>,
    id_sent: Vec<crate::forward::Due>,
    /// §4.1: what own other devices read, told to own devices only. Applied by the next commit.
    own_reads: Vec<crate::forward::Reads>,
    /// The offers of ids sent this iteration (M5a §4.5); the commit records them.
    offers_sent: Vec<crate::forward::Offer>,
    /// Gap requests to own devices that answer an offer, sent at the next step with a CSPRNG.
    gaps_out: Vec<crate::forward::Offer>,
    /// M5a §4.4: the `Flow` frames of `SyncList`s on a live link (`repair::Step::link`), held
    /// until the commit that stores the session state they were sealed with, then sent on their
    /// link only. A link that goes down first takes its frames with it: they never become outbox
    /// rows, so no carrier or mailbox ever gets them.
    sync_frames: Vec<(u64, Vec<u8>)>,
    /// M5a §6.1 (6e A): what still goes to this account's mailboxes on live bound links.
    backups: crate::backup_send::Transfers,
    /// Its frames after their commit, sent behind every other frame of their link.
    low_frames: Vec<(u64, Vec<u8>)>,
    /// M5a §6.1 (6e B), as a mailbox: the owners' posts being put together.
    keeper: crate::backup_keep::Keeper,
    /// What each mailbox last said that it holds (until 6e's posting keeps it).
    backup_held: BTreeMap<[u8; 32], hp_wire::sync::MailboxBackupHeld>,
    /// The link of the `Flow` frame the session is opening now.
    flow_link: Option<u64>,
    /// The node keys of contact devices with a direct internet link (`NetEvent::ContactEndpoint`).
    contact_node: BTreeMap<DevKey, [u8; 32]>,
    /// M5a §4.6: the `PAIR_KEY`s own devices sent, for `Engine::pair_step`.
    pair_in: Vec<([u8; 16], hp_session::ControlPayload)>,
    /// The own other devices that something came from in this step.
    pair_from: BTreeSet<[u8; 16]>,
    /// What changes in `own_pair_key` with this step's commit. A failed commit drops it with the
    /// message it goes with; the repeat brings both again.
    pair_changes: Vec<hp_identity::pair::Change>,
    /// `own_pair_key` changed: the ring is loaded again before the next step's commit.
    pair_reload: bool,
    /// A key's message was dropped with the old envelopes: those not confirmed go again now.
    pair_again: bool,
    /// Tests only: the frames that would have gone to the links, of an engine without links.
    #[cfg(test)]
    tap: Vec<(u64, Vec<u8>)>,
    /// M5a §5 (step 6d): the mailbox duty driver.
    duty: crate::duty::Driver,
    /// Contacts seen this iteration (a device answered, or a link bound to one): (account, met on
    /// a LAN link, over an internet link). Recorded after the commit (`Driver::seen`).
    sightings: Vec<([u8; 32], bool, bool)>,
    /// M3 §6.7: how many `Flow` frames that no session opens each link may still bring.
    flow_limit: crate::flow::FlowLimit,
}

/// The `outbox.kind` of the newest `AksUpdate` to an own device that is behind the own address key
/// set (`Live::aks_update`): the rows a newer set's first send replaces. (0 to 3: `main_v2.sql`.)
const KIND_AKS_UPDATE: u8 = 4;
/// The outbox kind of a setup's pieces (M1b §12). For own other devices `own_setups` looks where the
/// last one stands.
const KIND_SETUP: u8 = 1;

/// Where a setup to an own device stands whose copy is due (`Live::setup_place`).
enum SetupPlace {
    /// On its way under the tag that the device listens on now: the same bytes may go again.
    SameTag,
    /// It went under another tag, or nothing of it is left in the outbox: these bytes never go again.
    /// (A setup that arrived isn't kept, and so isn't asked about: `setups_acked`.)
    OtherTag,
}
/// How many things go again to own devices in one iteration (`send_again`): sealing a month of
/// messages at once would hold the engine.
const AGAIN_PER_STEP: usize = 64;

/// M4 §15.15: an own bundle sent without postage on a bound link is stamped (and then routed as
/// any own bundle) when that link goes down or when it is not acknowledged within this time.
/// Content chunks are never acknowledged, so they are always stamped after it: the same work as
/// before, done after the contact instead of before it.
const STAMP_LATER_MS: u64 = 20_000;

/// The session messages and content chunks of one send as `Flow` frames, and what is neither. The
/// message goes before the chunks it names: a receiver takes a chunk in a `Flow` frame only when
/// it knows the message (`Device::deliver_flow`).
fn flow_frames(evs: Vec<SEv>) -> (Vec<Vec<u8>>, Vec<SEv>) {
    let (mut frames, mut chunks, mut rest) = (Vec::new(), Vec::new(), Vec::new());
    for e in evs {
        let SEv::Emit { envelope, .. } = &e else {
            // a setup's fragment is followed by its routing ack (`out_rows`)
            if matches!(e, SEv::FragmentAck { .. }) {
                rest.push(e);
            }
            continue;
        };
        let to = match Envelope::decode(&envelope[..]) {
            Ok(Envelope::Ratchet(_)) => &mut frames,
            Ok(Envelope::Chunk(_)) => &mut chunks,
            _ => {
                rest.push(e);
                continue;
            }
        };
        to.extend(Frame::Flow(envelope.to_vec()).encode(FrameSize::M).ok());
    }
    frames.append(&mut chunks);
    (frames, rest)
}

/// M4 §15.16: the link for a bundle built without postage for `link`, which was bound to `acc`
/// when its build job started. If that link has gone down since and `acc` has another bound link
/// (the rows already built were moved to it, `repoint`), the bundle goes there too. Otherwise it
/// stays on `link`: it then waits `REBIND_MS` from the loss for a replacement, as the rows built
/// before the loss do, and is stamped after that.
fn direct_link_now(bound: &BTreeMap<u64, DevKey>, key: &DevKey, link: u64) -> u64 {
    if bound.contains_key(&link) {
        return link;
    }
    bound.iter().find(|(_, k)| *k == key).map_or(link, |(l, _)| *l)
}

/// A contact's (or the own account's) device: (account, device).
type DevKey = ([u8; 32], [u8; 16]);

/// M4: the contact devices the internet node keeps reachable: announced (non-provisional)
/// contacts with an address key set and a manifest, one entry per manifest device. Sent with
/// `SetContacts`, and in `NetConfig::contacts` at start (§15.35).
fn contact_devices(live: &Live) -> Vec<hp_net::node::ContactDevice> {
    let latest_aks = |acc: &[u8; 32]| {
        // step 6a: the current set ranks by (manifest_version, aks_version)
        account::current_aks(&live.store, acc).ok().flatten()
    };
    let mut devs = Vec::new();
    let (mut n_ann, mut n_aks, mut n_man) = (0, 0, 0);
    for (acc, c) in &live.contacts {
        if !c.announced {
            continue;
        }
        n_ann += 1;
        let aks = latest_aks(acc);
        let man = account::load_manifest(&live.store, acc);
        n_aks += usize::from(aks.is_some());
        n_man += usize::from(matches!(man, Ok(Some(_))));
        let (Some(aks), Ok(Some((m, _)))) = (aks, man) else { continue };
        for d in &m.devices {
            let Ok(vk) = hp_crypto::HybridVerifyingKey::from_bytes(&d.dsk_pub) else { continue };
            devs.push(hp_net::node::ContactDevice { account: *acc, device_id: d.device_id, a: vk.ed25519(), addr_key: SecretBytes::from_array(*aks.addr_key.expose_secret()) });
        }
    }
    // M5a 6c (orch, for 6b's repair trigger): the own other devices too, from the own manifest
    // with the own address key set, so a link to one of them counts as a link coming up
    let own = live.account.account_id;
    let mut n_own = 0;
    if let (Ok(aks), Ok(Some((m, _)))) = (account::own_aks(&live.store, &live.account), account::load_manifest(&live.store, &own)) {
        for d in m.devices.iter().filter(|d| d.device_id != live.account.device.device_id) {
            let Ok(vk) = hp_crypto::HybridVerifyingKey::from_bytes(&d.dsk_pub) else { continue };
            devs.push(hp_net::node::ContactDevice { account: own, device_id: d.device_id, a: vk.ed25519(), addr_key: SecretBytes::from_array(*aks.addr_key.expose_secret()) });
            n_own += 1;
        }
    }
    trace(format_args!("net: contacts announced {n_ann}, with address keys {n_aks}, with manifest {n_man}; devices {} ({n_own} own)", devs.len()));
    devs
}

/// M4 §3.1: the DHT node cache (`net_nodes`), as the last session left it; a damaged row is
/// skipped.
fn load_node_cache(store: &Store) -> (hp_net::dht::NodeCache, u64) {
    let Ok(mut st) = store.conn().prepare("SELECT addr, seen_ms FROM net_nodes ORDER BY seen_ms DESC, addr LIMIT ?1") else { return Default::default() };
    let rows: Vec<(Vec<u8>, i64)> = st.query_map([hp_net::dht::NODE_CACHE_MAX as i64], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect()).unwrap_or_default();
    let newest = rows.iter().map(|(_, t)| *t).max().unwrap_or(0).max(0) as u64;
    (hp_net::dht::NodeCache(rows.iter().filter_map(|(b, _)| hp_net::dht::NodeCache::decode(b)).collect()), newest)
}

/// M4 §3.1: replaces the node cache with `n` (at most `NODE_CACHE_MAX` rows), in one transaction.
fn save_node_cache(store: &mut Store, n: &hp_net::dht::NodeCache, now: u64) {
    let r = store.transaction(|tx, _| {
        tx.execute("DELETE FROM net_nodes", [])?;
        for a in n.0.iter().take(hp_net::dht::NODE_CACHE_MAX) {
            tx.execute("INSERT OR IGNORE INTO net_nodes (addr, seen_ms) VALUES (?1, ?2)", params![&hp_net::dht::NodeCache::encode(a)[..], now as i64])?;
        }
        Ok(())
    });
    if let Err(e) = r {
        trace(format_args!("node cache: not saved: {e:?}"));
    }
}

/// Contact device → one of its bound links, as the build jobs see it.
type BoundShare = Arc<std::sync::Mutex<BTreeMap<DevKey, u64>>>;

/// M4 §15.16: the link a bundle to contact `acc` is built for without postage, if any: a bound
/// link of `acc`; else, while a bound link of `acc` that went down waits for its replacement
/// (`REBIND_MS` from the loss), that lost link: the built bundle then goes to the replacement
/// (`direct_link_now`) or is stamped when the wait ends (`stamp_later`). Before, rows built in that
/// wait were minted at once: crossing dials retired the inviter's bound link just before its 41
/// identity bundles were built, and they took 10 s to mint on a slow phone while the replacement
/// was bound within a second.
fn direct_link_for(bound: &BTreeMap<u64, DevKey>, lost_bound: &HashMap<u64, (DevKey, u64)>, key: &DevKey, now: u64) -> Option<u64> {
    if let Some((l, _)) = bound.iter().find(|(_, k)| *k == key) {
        return Some(*l);
    }
    lost_bound.iter().filter(|(_, (k, t))| k == key && now < t.saturating_add(REBIND_MS)).max_by_key(|(l, (_, t))| (*t, **l)).map(|(l, _)| *l)
}

/// The links an outbox row to `acc` goes on without postage; none: it is stamped at once
/// (issue #1, 7808478619 point 3, orch's ruling 7808489675). A row to device `to_device` goes
/// only on a link bound to that very device (`direct_link_for`): on another device's link that
/// device would refuse it, and the right device's copy waited `STAMP_LATER_MS`. A content chunk
/// (no `to_device`) goes to the account tag, which every listed device of the account listens
/// on: on each one's bound link, or stamped at once if a listed device has none, so one stamped
/// bundle reaches them all. `listed`: the account's devices in `known`, this device left out.
/// The same for own devices (orch's ruling 3, 7808337845).
fn direct_links_for(bound: &BTreeMap<u64, DevKey>, lost_bound: &HashMap<u64, (DevKey, u64)>, acc: &[u8; 32], to_device: Option<[u8; 16]>, listed: &[[u8; 16]], now: u64) -> Vec<u64> {
    if let Some(d) = to_device {
        return direct_link_for(bound, lost_bound, &(*acc, d), now).into_iter().collect();
    }
    let mut links = Vec::new();
    for d in listed {
        match direct_link_for(bound, lost_bound, &(*acc, *d), now) {
            Some(l) => links.push(l),
            None => return Vec::new(),
        }
    }
    links.sort_unstable();
    links.dedup();
    links
}

/// M4 §15.16 (the stall fix): the links a bundle still waiting for its postage goes on without it,
/// once each of `devs` has a bound link: the one device of its row, or, for a content chunk, every
/// listed device of the account (the rule of [`direct_links_for`], asked again before the minting;
/// issue #1, 7972878992, cause B, and orch's ruling 7972913017). None while one has no bound link.
fn links_to_all(bound: &BTreeMap<DevKey, u64>, devs: &[DevKey]) -> Vec<u64> {
    let mut links: Vec<u64> = devs.iter().map_while(|d| bound.get(d).copied()).collect();
    if links.len() != devs.len() {
        return Vec::new();
    }
    links.sort_unstable();
    links.dedup();
    links
}

/// M4 §15.15: whether `env` is a fragment (of a setup, a contact request or an invite bundle). The
/// receiver takes no fragment without postage, on a bound link neither, so it is always stamped.
fn is_fragment(env: &[u8]) -> bool {
    matches!(Envelope::decode(env), Ok(Envelope::Fragment(_)))
}

/// M4 §15.15: whether an own bundle sent without postage on `links` at `at` is stamped now: when
/// `STAMP_LATER_MS` has passed, or when one of its links went down and its wait for a replacement
/// (`REBIND_MS`) is over (that link's device then needs the stamped copy).
fn direct_row_due(links: &[u64], at: u64, bound: &BTreeMap<u64, DevKey>, lost_bound: &HashMap<u64, (DevKey, u64)>, now: u64) -> bool {
    let waiting = |l: &u64| lost_bound.get(l).is_some_and(|(_, t)| now < t + REBIND_MS);
    now >= at + STAMP_LATER_MS || links.iter().any(|l| !bound.contains_key(l) && !waiting(l))
}

/// An outbox row's expiry from its `expiry_ms` column (0: the usual lifetime from its
/// `created_ms`, the commit's time), and whether the row is of the usual lifetime (M5a §5.3: a
/// bundle to an account then carries mailbox tags).
pub(crate) fn row_expiry(expiry_ms: i64, created_ms: u64) -> (u64, bool) {
    let expiry = if expiry_ms > 0 { expiry_ms as u64 } else { created_ms + outbound::LIFETIME_MS };
    (expiry, expiry >= created_ms.saturating_add(outbound::LIFETIME_MS))
}

/// M4 §15.15: how long the direct rows of a bound link that went down wait for a replacement link
/// to the same device to be bound (crossing dials retire the older of two links 5 s after the
/// newer came up, `hp-link` `ROTATE_OVERLAP`) before they are stamped instead.
const REBIND_MS: u64 = 3_000;

/// M4 §15.15: how long the tier-5 hint holds after the last relayed link to a contact device (a
/// direct link clears it at once).
const RELAY_HINT_MS: u64 = 7 * 86_400_000;

/// A message that entered the graph this iteration, for the view rules in the commit.
struct Arrived {
    conv: [u8; 16],
    id: [u8; 8],
    sender: [u8; 32],
    graph_pos: i64,
    content: Vec<u8>,
}

struct Pace {
    tokens: f64,
    at_ms: u64,
    queue: std::collections::VecDeque<Vec<u8>>,
}

enum IdOp {
    /// A contact request, and the link its last fragment came on.
    Request(Vec<u8>, Option<u64>),
    Bundle(Vec<u8>),
    PeerAck([u8; 32]),
    /// A control payload; wiped on drop, because the M5a sync and mailbox types carry keys. The
    /// last field is the sender device, set only when the content came from the session's own
    /// peer device, inline or by a pointer (step 6a, A1: an address key set that waits on a
    /// newer manifest needs a sender it can be dropped by; a re-sent object names a device by
    /// claim only).
    Control([u8; 32], u8, zeroize::Zeroizing<Vec<u8>>, Option<[u8; 16]>),
    /// M4 §6.3: a first request built off the engine thread (`EngineInput::FirstRequestBuilt`).
    RequestBuilt([u8; 32], u64, Option<Vec<u8>>),
    /// M5a §5 (step 6d): a mailbox object (ask, answer, release) from a contact, its send time and
    /// payload; wiped on drop (an ask carries a mailbox key).
    Mailbox([u8; 32], u8, u64, zeroize::Zeroizing<Vec<u8>>),
    /// M5a §6.1 (step 6e): a backup piece, a retag, or a mailbox's answer.
    Backup(BackupIn),
}

pub(crate) struct Engine {
    cfg: Config,
    plat: Platform,
    rt: tokio::runtime::Handle,
    me: mpsc::UnboundedSender<EngineInput>,
    ev: mpsc::UnboundedSender<Event>,
    links: Option<ManagerHandle>,
    lan_links: BTreeSet<u64>,
    /// Tests only (`Command::SimLan`): the links among them that are LAN links (`lan_links` holds
    /// every kind).
    #[cfg(feature = "sim")]
    sim_lan: BTreeSet<u64>,
    /// M4: the internet node, once started.
    net: Option<hp_net::node::NetHandle>,
    /// §15.35: the internet node was restarted once with the public hosts (a stale node cache).
    net_restarted: bool,
    /// M4: the app is in the foreground (`Command::Foreground`).
    foreground: bool,
    live: Option<Live>,
    /// Crash-point counters (main commits, relay commits, BundlesBuilt) and the stop flag.
    crash_n: [u32; 4],
    crashed: bool,
    /// Engine time spent in iterations, µs (benchmarks).
    busy_us: u64,
    /// Tests only (`SimCpu`): the current iteration's start, the part of its work already
    /// stretched, and the time slept for it (`sim_catch_up`).
    sim_t0: Option<std::time::Instant>,
    sim_done: std::time::Duration,
    sim_slept: std::time::Duration,
    /// M5a step 6c: device linking (`engine/linking.rs`).
    linking: linking::Linking,
    pairing: pairing::Pairing,
}

/// Stage trace for debugging (`HP_NODE_TRACE=1`): stages and counts only, never keys, tags,
/// addresses or content.
fn tracing() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("HP_NODE_TRACE").is_some())
}

fn trace(msg: std::fmt::Arguments<'_>) {
    static T0: std::sync::OnceLock<std::time::Instant> = std::sync::OnceLock::new();
    if tracing() {
        let t = T0.get_or_init(std::time::Instant::now).elapsed().as_secs_f64();
        let th = std::thread::current();
        let who = th.name().unwrap_or("?");
        eprintln!("[hp-node {t:8.3} {who}] {msg}");
    }
}

fn h16(b: &[u8]) -> [u8; 16] {
    let h = hp_crypto::hash(b);
    let mut o = [0u8; 16];
    o.copy_from_slice(&h[..16]);
    o
}

/// The first index where `new` differs from `prev` (graph positions are rewritten from there);
/// 0 when there is no previous order (after a start, a conversation is rewritten once).
pub(crate) fn first_changed(prev: Option<&[[u8; 8]]>, new: &[[u8; 8]]) -> usize {
    match prev {
        Some(p) => p.iter().zip(new.iter()).position(|(a, b)| a != b).unwrap_or(p.len().min(new.len())),
        None => 0,
    }
}

/// `blocklist.source` of a block made on a contact (M1a schema: 1 contact, 2 group member, 3 request).
const BLOCK_SOURCE_CONTACT: u8 = 1;

/// M4 §6.3: fragment indexes whose ack commitments are looked up for a sent request (a request
/// is 24 fragments since M4c, 13 before; an index beyond the last finds nothing).
const REQUEST_FRAGMENTS_CHECKED: u8 = 32;

/// M4 §6.6: how long a restored account looks for its backup before giving up.
const RESTORE_SEARCH_MS: u64 = 10 * 60_000;

/// M4 §6.4: how often a pending (batched) address-key-set rotation is checked.
const ROTATION_CHECK_MS: u64 = 60_000;

fn conv_of(peer: &[u8; 32]) -> [u8; 16] {
    sstore::conv_id(peer)
}

/// M5a §3.2, R1: a revocation's signature, to be made off the engine thread.
struct RevokeJob {
    id: CommandId,
    device: [u8; 16],
    base: [u8; 32],
    /// The own manifest it is made from (public).
    cur: hp_wire::Manifest,
    own: [u8; 32],
    now_s: u64,
    rng: Drawn,
}

/// M5a §3.2, R1: the AIK from `root` (the account slot opened with the command's own passphrase
/// on the engine thread) and its signature of the manifest that revokes `job.device`, made on a
/// blocking thread: the SLH-DSA signature and key are most of a revocation's time (about 66 s of
/// the engine's 67 s in a debug build, R1 on `main`). The root seed and the AIK are wiped on drop
/// on that thread; only the signed manifest (public) comes back. Under the old-phone model the
/// thread takes the modelled time too.
fn sign_revocation(rt: &tokio::runtime::Handle, me: mpsc::UnboundedSender<EngineInput>, sim: Option<SimCpu>, root: SecretBytes<32>, job: RevokeJob) {
    let RevokeJob { id, device, base, cur, own, now_s, mut rng } = job;
    rt.spawn_blocking(move || {
        let t = std::time::Instant::now();
        let keys = hp_identity::keys::AccountKeys::derive(&root);
        drop(root);
        let result = if keys.account_id != own {
            Err(RevokeSignError::Auth)
        } else {
            hp_identity::manifest::revoke_device(&keys.aik, &cur, &device, now_s, &mut rng).map_err(RevokeSignError::Identity)
        };
        drop((keys, rng));
        if let Some(c) = sim {
            std::thread::sleep(t.elapsed().mul_f64((c.slowdown - 1.0).max(0.0)));
        }
        let _ = me.send(EngineInput::RevocationSigned(id, RevokeSigned { device, base, result }));
    });
}

/// M5a §3.2: a revocation's error, answering its command.
fn revoke_error(ev: &mpsc::UnboundedSender<Event>, id: CommandId, e: hp_identity::IdentityError) {
    match e {
        hp_identity::IdentityError::InvalidInput(_) => err(ev, Some(id), ErrorKind::NotFound, "not a device of this account"),
        hp_identity::IdentityError::TooManyRevoked => err(ev, Some(id), ErrorKind::Invalid, "the manifest's revoked list is full"),
        hp_identity::IdentityError::StaleVersion { .. } => err(ev, Some(id), ErrorKind::Busy, "the own manifest changed during the revocation: revoke again"),
        e => err(ev, Some(id), ErrorKind::Storage, &format!("{e:?}")),
    }
}

fn err(ev: &mpsc::UnboundedSender<Event>, id: Option<CommandId>, kind: ErrorKind, detail: &str) {
    let _ = ev.send(Event::Error { command: id, kind, detail: detail.to_string() });
}

impl Engine {
    pub(crate) fn new(cfg: Config, plat: Platform, rt: tokio::runtime::Handle, me: mpsc::UnboundedSender<EngineInput>, ev: mpsc::UnboundedSender<Event>) -> Self {
        Self { cfg, plat, rt, me, ev, links: None, lan_links: BTreeSet::new(), #[cfg(feature = "sim")] sim_lan: BTreeSet::new(), net: None, net_restarted: false, foreground: false, live: None, crash_n: [0; 4], crashed: false, busy_us: 0, sim_t0: None, sim_done: std::time::Duration::ZERO, sim_slept: std::time::Duration::ZERO, linking: linking::Linking::default(), pairing: pairing::Pairing::default() }
    }

    /// Counts persist point `kind` (0 main commit, 1 before relay commit, 2 BundlesBuilt, 3 before
    /// the main commit of an own set's sends) and says whether the test asked to die here. Always false without `crash-points`.
    fn crash_here(&mut self, kind: usize) -> bool {
        self.crash_n[kind] += 1;
        #[cfg(feature = "crash-points")]
        {
            let n = self.crash_n[kind];
            let hit = match self.cfg.crash {
                Some(CrashAt::MainCommit(k)) => kind == 0 && n == k,
                Some(CrashAt::BeforeRelayCommit(k)) => kind == 1 && n == k,
                Some(CrashAt::BeforeBuilt(k)) => kind == 2 && n == k,
                Some(CrashAt::BeforeSetCommit(k)) => kind == 3 && n == k,
                None => false,
            };
            if hit {
                self.crashed = true;
                err(&self.ev, None, ErrorKind::Storage, &format!("crash point {:?}", self.cfg.crash));
            }
            hit
        }
        #[cfg(not(feature = "crash-points"))]
        {
            false
        }
    }

    fn now(&self) -> u64 {
        self.plat.clock.now_ms()
    }

    /// The engine thread: start, then process inputs until `Shutdown`.
    pub(crate) fn run(mut self, mut rx: mpsc::UnboundedReceiver<EngineInput>) {
        let has = self.cfg.dir.join(hp_store::MAIN_DB).exists();
        // M5a 6c, the stand-in's point 1: a link's temporary directory left by a stop
        if !has && let Err(e) = Store::remove_leftovers_at(&self.cfg.dir) {
            trace(format_args!("leftovers not removed: {e:?}"));
        }
        if has && let Err(e) = self.open_existing() {
            err(&self.ev, None, ErrorKind::Storage, &e);
        }
        let _ = self.ev.send(Event::Started { api_version: api::API_VERSION, node_version: env!("CARGO_PKG_VERSION"), has_account: self.live.is_some() });
        if self.live.is_some() {
            self.after_account();
        }
        // M4 §15.16: the GPU beside the CPU for postage, if there is one that passes its check
        // (off the engine thread: the shader is compiled there). §15.19: behind the crash gate.
        #[cfg(feature = "gpu-mint")]
        if self.cfg.gpu_mint {
            let dir = self.cfg.dir.clone();
            std::thread::spawn(move || match crate::gpu_gate::before_probe(&dir, env!("CARGO_PKG_VERSION")) {
                crate::gpu_gate::Gate::Probe => {
                    let r = hp_mint_gpu::install();
                    crate::gpu_gate::probe_done(&dir);
                    match r {
                        Some((name, rate)) => trace(format_args!("postage: GPU {name} beside the CPU, {:.0} M tries/s", rate / 1e6)),
                        None => trace(format_args!("postage: no usable GPU, CPU only")),
                    }
                }
                g => trace(format_args!("postage: GPU minting off by the crash gate ({g:?}), CPU only")),
            });
        }
        while let Some(first) = rx.blocking_recv() {
            let mut batch = vec![first];
            while batch.len() < 256 {
                match rx.try_recv() {
                    Ok(i) => batch.push(i),
                    Err(_) => break,
                }
            }
            let mut stop = false;
            let t0 = std::time::Instant::now();
            self.sim_t0 = Some(t0);
            self.sim_done = std::time::Duration::ZERO;
            self.sim_slept = std::time::Duration::ZERO;
            for i in batch {
                if matches!(i, EngineInput::Command(_, Command::Shutdown)) {
                    stop = true;
                    continue;
                }
                if matches!(i, EngineInput::Built(_)) && self.crash_here(2) {
                    break;
                }
                self.input(i);
            }
            if !self.crashed {
                self.commit_and_release();
                self.report_refused(None);
            }
            self.sim_catch_up();
            self.busy_us += t0.elapsed().saturating_sub(self.sim_slept).as_micros() as u64;
            if self.crashed {
                // a kill: no further writes, no clean shutdown (the runtime drops the sockets)
                return;
            }
            if stop {
                break;
            }
        }
        if let Some(n) = &self.net {
            // the port mapping is removed before the node reports Stopped
            let (tx, rx) = std::sync::mpsc::channel();
            n.send(hp_net::node::NetCmd::Shutdown(Some(tx)));
            match rx.recv_timeout(Duration::from_secs(5)) {
                Ok(Some(ok)) => trace(format_args!("net: unmapped {}", if ok { "ok" } else { "FAILED" })),
                Ok(None) => {}
                Err(_) => trace(format_args!("net: shutdown not acknowledged in 5 s")),
            }
        }
        if let Some(l) = &self.links {
            l.shutdown();
        }
        // the account goes here, not with the engine after `Stopped`: its databases are closed (and
        // its keys wiped) when the node reports that it stopped
        if let Some(mut live) = self.live.take() {
            let now = self.plat.clock.now_ms();
            let _ = sstore::background(&mut live.store, now);
        }
        // and a device link under way: its session keys, and the store a new device is making
        self.linking.stop();
        let _ = self.ev.send(Event::Stopped);
    }

    // ---------------------------------------------------------------------------- account

    fn open_existing(&mut self) -> Result<(), String> {
        let store = Store::open(&self.cfg.dir, &mut *self.plat.vault, &mut *self.plat.auth).map_err(|e| format!("open: {e:?}"))?;
        self.load(store)
    }

    fn load(&mut self, mut store: Store) -> Result<(), String> {
        let account = Account::load(&store).map_err(|e| format!("account: {e:?}"))?;
        let keys = Account::load(&store).map_err(|e| format!("account: {e:?}"))?.device;
        let spk_id: u32 = store.conn().query_row("SELECT spk_id FROM own_spk ORDER BY spk_id DESC LIMIT 1", [], |r| r.get(0)).map_err(|e| format!("spk: {e}"))?;
        let spk = account::own_spk_secret(&store, spk_id).map_err(|e| format!("spk: {e:?}"))?.ok_or("no spk")?;
        // M1a §6.9: a manifest may have been accepted right before a stop, its claims not settled yet
        let settled_claims = account::settle_claims(&mut store, None, self.now()).map_err(|e| format!("claims: {e:?}"))?.proven.iter().map(|p| (p.to, true)).collect();
        let mut dev = match sstore::load(&store, XWingSecretKey::from_seed(SecretBytes::from_array(*keys.dik.expose_seed())), spk_id, spk).map_err(|e| format!("device: {e:?}"))? {
            Some(d) => d,
            None => {
                let spk = account::own_spk_secret(&store, spk_id).map_err(|e| format!("spk: {e:?}"))?.ok_or("no spk")?;
                Device::new(account.account_id, account.device.device_id, XWingSecretKey::from_seed(SecretBytes::from_array(*keys.dik.expose_seed())), spk_id, spk)
            }
        };
        if dev.unreadable_rows > 0 {
            // z1: counted in `Stats`; the count only, never the content
            trace(format_args!("{} message rows unreadable: loaded without parents", dev.unreadable_rows));
        }
        // the previous signed prekey while it is in its grace (M1a §5.4)
        set_held_prekeys(&store, &mut dev);
        let aks = account::own_aks(&store, &account).map_err(|e| format!("aks: {e:?}"))?;
        let params = RouteParams::production();
        #[cfg(feature = "sim")]
        let params = match self.cfg.sim_min_postage {
            Some(b) => params.with_min_postage(b, b.min(hp_wire::consts::POSTAGE_BITS_SYMBOL)),
            None => params,
        };
        let mut router = Router::new(params, self.plat.clock.now_ms());
        router.step(RIn::SetSources { own: TagSource { tag_key: SecretBytes::from_array(*aks.tag_key.expose_secret()), device_id: account.device.device_id }, duties: Vec::new() }, self.plat.clock.now_ms(), &mut *self.plat.rng);
        // the persisted relay store back into the router (M3 spec §5.2)
        let now = self.plat.clock.now_ms();
        // what was built for an own device under a set it has left goes again, sealed anew (M5a §4.3):
        // before the own bundles are read, so that none of it reaches the router
        hp_identity::aks_lag::rebuild(&mut store, &account.account_id, KIND_AKS_UPDATE, &|d| dev.unanswered(d), now).map_err(|e| format!("own devices' rows: {e:?}"))?;
        // with the own bundles that a stranger had, in the order they were written: a restart must
        // not tell an author from a relay (HLD §9)
        let (again, own_after) = own_bundles(&mut store).map_err(|e| format!("own bundles: {e:?}"))?;
        // a stop right after a block may have left the bucket of an owner no longer served (M5a §5.6)
        hp_identity::mailbox_store::drop_ownerless_buckets(&mut store).map_err(|e| format!("mailbox buckets: {e:?}"))?;
        let carried = store.relay().carried().map_err(|e| format!("relay: {e:?}"))?;
        let mailbox = store.relay().items(BucketKind::Mailbox).map_err(|e| format!("relay: {e:?}"))?;
        let restored = carried.len() + mailbox.len() + again.len();
        let mut rows: Vec<RestoredRow> = carried.into_iter().map(|(at, id, blob)| (at, id, RIn::Restore { blob, mailbox: None })).collect();
        rows.extend(again);
        rows.sort_by_key(|r| (r.0, r.1));
        for (_, _, row) in rows {
            router.step(row, now, &mut *self.plat.rng);
        }
        for (owner, _, blob) in mailbox {
            // M5a §5.4: a mailbox bucket's owner is the served account's id
            let Ok(o) = <[u8; 32]>::try_from(owner.as_slice()) else { continue };
            router.step(RIn::Restore { blob, mailbox: Some(o) }, now, &mut *self.plat.rng);
        }
        if restored > 0 {
            trace(format_args!("{restored} bundles restored"));
        }
        // M5a §5.4: the duties after the restore (their buckets' bundles stay; the quotas trim them)
        router.step(RIn::SetDuties(crate::duty::router_duties(&store)), now, &mut *self.plat.rng);
        let duty = crate::duty::Driver::new(&store, if self.cfg.mobile { hp_wire::consts::MAILBOX_TOTAL_CAP_PHONE } else { hp_wire::consts::MAILBOX_TOTAL_CAP_DESKTOP });
        let read_receipts = setting_bool(&store, "read_receipts", true);
        let link_previews = setting_bool(&store, "link_previews", true);
        let relay_hint = load_relay_hint(&store);
        let repair = crate::repair::Repair::new(&store, now);
        // M5a §2.5 step 6 (the session rule): after a stop, every contact device this device can
        // set up with and has no session with (an op applied before the stop left no mark); looked
        // at from the first tick on, when the app is usable, a batch at a time (orch, 7969007365)
        let setup_check = setup_contacts(&store);
        // M1a §6.9: which sessions are unproven, before anything is delivered
        let claims = account::unproven(&store).map_err(|e| format!("claims: {e:?}"))?;
        let open_claims: BTreeMap<[u8; 32], [u8; 32]> = claims.into_iter().map(|c| (c.contact, c.account)).collect();
        dev.set_unproven(open_claims.clone());
        let link_setup = account::link_setup_pending(&store).map_err(|e| format!("link set-ups: {e:?}"))?;
        self.live = Some(Live {
            store,
            account,
            dev,
            router,
            contacts: BTreeMap::new(),
            last_diag_ms: 0,
            last_net_tags_ms: 0,
            net_tags_now: false,
            net_tags: Vec::new(),
            anchor_links: Vec::new(),
            recv_link: BTreeMap::new(),
            own_off_anchor: 0,
            extra_epoch: u64::MAX,
            rotation_checked_ms: 0,
            queued_spk: None,
            id_got: Vec::new(),
            id_shown: BTreeSet::new(),
            queued_aks: None,
            queued_asks: None,
            set_ops_wait: false,
            queued_manifest: None,
            link_setup,
            queued_link_setup: false,
            link_rows: Vec::new(),
            revoking: None,
            aks_held: false,
            manifest_rows: Vec::new(),
            aks_after_revoke: false,
            setup_check,
            setup_rows: Vec::new(),
            revoke_answer: None,
            resending: BTreeSet::new(),
            pending_requests: BTreeMap::new(),
            request_jobs: Vec::new(),
            recovery: None,
            backup_week: u32::MAX,
            backup_dirty: true,
            restoring: Vec::new(),
            restore_until_ms: 0,
            reorder: BTreeMap::new(),
            last_order: HashMap::new(),
            link_bind: HashMap::new(),
            bound: BTreeMap::new(),
            hinted: BTreeSet::new(),
            must_stamp: BTreeSet::new(),
            direct_rows: BTreeMap::new(),
            building_old: BTreeSet::new(),
            building_direct: BTreeMap::new(),
            link_node: HashMap::new(),
            node_of: HashMap::new(),
            lost_bound: HashMap::new(),
            bound_share: Arc::default(),
            relay_hint,
            stamping: BTreeSet::new(),
            late: Arc::default(),
            request_first: Vec::new(),
            bindings_in: Vec::new(),
            contact_bound: Vec::new(),
            claims_proven: false,
            claims: open_claims,
            claims_told: settled_claims,
            deliver_link: None,
            mint_threads: match self.cfg.sim_cpu {
                Some(c) => c.mint_threads.max(1),
                None => std::thread::available_parallelism().map_or(1, |n| n.get()),
            },
            out: Vec::new(),
            arrivals: Vec::new(),
            refused: Vec::new(),
            extra_fx: Vec::new(),
            own_seen: Vec::new(),
            frames: Vec::new(),
            pace: HashMap::new(),
            acks_after: Vec::new(),
            no_ack_after: Vec::new(),
            own_after,
            relay_behind: false,
            own_ended: BTreeSet::new(),
            built_rows: Vec::new(),
            purged: Vec::new(),
            carried: Vec::new(),
            identity: Vec::new(),
            dirty: false,
            next_tag: 1,
            tag_bundle: HashMap::new(),
            frag_bundle: HashMap::new(),
            building: BTreeSet::new(),
            receipts: BTreeMap::new(),
            typing_sent: HashMap::new(),
            typing_rx: HashMap::new(),
            read_receipts,
            link_previews,
            stats_built: 0,
            stats_flow: 0,
            level: None,
            last_policy_ms: 0,
            repair,
            last_repair_ms: 0,
            fwd_sent: Vec::new(),
            again_sent: Vec::new(),
            waits: Vec::new(),
            id_missed: Vec::new(),
            read_sent: BTreeMap::new(),
            read_here: Vec::new(),
            id_sent: Vec::new(),
            own_reads: Vec::new(),
            offers_sent: Vec::new(),
            gaps_out: Vec::new(),
            sync_frames: Vec::new(),
            backups: Default::default(),
            low_frames: Vec::new(),
            keeper: Default::default(),
            backup_held: BTreeMap::new(),
            flow_link: None,
            contact_node: BTreeMap::new(),
            pair_in: Vec::new(),
            pair_from: BTreeSet::new(),
            pair_changes: Vec::new(),
            pair_reload: false,
            pair_again: false,
            #[cfg(test)]
            tap: Vec::new(),
            duty,
            sightings: Vec::new(),
            flow_limit: Default::default(),
        });
        self.refresh_contacts();
        self.refresh_extra_tags();
        Ok(())
    }

    /// Starts the internet node on link manager `links` (M4). `hosts`: bootstrap from the public
    /// hosts even with a fresh node cache (§15.35: the one restart after a stale cache).
    fn start_net(&mut self, links: ManagerHandle, hosts: bool) {
        let Some(ic) = self.cfg.internet.clone() else { return };
        let now = self.now();
        // M4 §3.1: the DHT nodes cached by the last session; §15.35: alone (no DNS on the start
        // path) if fresh and large enough, unless this is the restart with the hosts
        let (cached, newest) = self.live.as_ref().map(|l| load_node_cache(&l.store)).unwrap_or_default();
        let cached_only = !hosts && cached.0.len() >= hp_net::dht::NODE_CACHE_ONLY_MIN && now < newest.saturating_add(hp_net::dht::NODE_CACHE_FRESH_MS);
        trace(format_args!("node cache: {} nodes, {}", cached.0.len(), if cached_only { "used alone" } else { "with the public hosts" }));
        // M4 §4.1 tier 1, §15.27 lever (d): the contact devices' last known endpoints (P3),
        // dialed before any DHT step
        let last: Vec<hp_net::node::KnownEndpoint> = self.live.as_ref().map(|l| crate::endpoints::load(&l.store, now)).unwrap_or_default().into_iter().map(|e| hp_net::node::KnownEndpoint { account: e.account, device_id: e.device_id, node_key: e.node_key, addr: e.addr }).collect();
        trace(format_args!("last known endpoints given to the internet node: {}", last.len()));
        // §15.35: the contact devices too, so a tier-1 link counts at once (they otherwise arrive
        // with `SetContacts` after `NetReady`)
        let contacts = self.live.as_ref().map(contact_devices).unwrap_or_default();
        // M4: the internet node attaches its links to the same manager
        let me = self.me.clone();
        let factory = self.plat.internet.clone();
        self.rt.spawn(async move {
            let (etx, mut erx) = tokio::sync::mpsc::unbounded_channel();
            let mut cfg = hp_net::node::NetConfig { portmap: ic.portmap, bootstrap: ic.bootstrap, port: ic.port, advertise: ic.advertise, ..hp_net::node::NetConfig::new(ic.portmap) };
            cfg.relay = ic.relay;
            cfg.anchors = !ic.no_anchors;
            cfg.cached_nodes = cached;
            cfg.cached_only = cached_only;
            cfg.last_endpoints = last;
            cfg.contacts = contacts;
            if let Some(b) = ic.pow_bits {
                cfg.pow_bits = b;
            }
            match factory.start(cfg, links, etx).await {
                Ok(n) => {
                    let _ = me.send(EngineInput::NetReady(n));
                    while let Some(e) = erx.recv().await {
                        if me.send(EngineInput::Net(e)).is_err() {
                            break;
                        }
                    }
                }
                Err(e) => trace(format_args!("net: start failed: {e}")),
            }
        });
    }

    /// After an account exists: links, timers, restore own bundles, policy.
    fn after_account(&mut self) {
        // M4 §6.6: the backup's keys, derived once from the root seed (needs authentication on a
        // real device)
        // M5a §4.4: an account made before `sync_hash_key` was kept gets it here, from the same seed
        if let Some(live) = self.live.as_mut()
            && (live.recovery.is_none() || !live.repair.has_key())
        {
            match live.account.root_seed(&live.store, &mut *self.plat.vault, &mut *self.plat.auth) {
                Ok(seed) => {
                    if live.recovery.is_none() {
                        live.recovery = Some(hp_identity::backup::RecoveryKeys::derive(&seed));
                    }
                    if !live.repair.has_key() {
                        match hp_identity::syncstore::ensure_hash_key(&mut live.store, &mut *self.plat.rng, &seed) {
                            Ok(k) => live.repair.set_key(k),
                            Err(e) => trace(format_args!("sync hash key: {e:?}")),
                        }
                    }
                }
                Err(e) => trace(format_args!("backup keys: {e:?}")),
            }
        }
        let Some(live) = self.live.as_ref() else { return };
        let _ = self.ev.send(Event::AccountReady { display_name: live.account.display_name.clone() });
        if self.links.is_none() {
            let lan = self.cfg.lan.clone().unwrap_or_else(|| self.plat.lan_interfaces.list());
            let mut mc = ManagerConfig::lan(lan);
            mc.bind = self.cfg.bind;
            mc.discovery = self.cfg.discovery;
            mc.rotation = self.cfg.rotation;
            mc.port = self.cfg.port;
            let now = self.now();
            let _guard = self.rt.enter();
            match LinkManager::start(mc, Box::new(hp_link::rng::OsRng), now) {
                Ok((h, mut rx)) => {
                    for p in &self.cfg.peers {
                        h.add_peer(*p);
                    }
                    let me = self.me.clone();
                    self.rt.spawn(async move {
                        while let Some(e) = rx.recv().await {
                            if me.send(EngineInput::Link(e)).is_err() {
                                break;
                            }
                        }
                    });
                    if self.cfg.internet.is_some() {
                        self.start_net(h.clone(), false);
                    }
                    self.links = Some(h);
                }
                Err(e) => err(&self.ev, None, ErrorKind::Storage, &format!("links: {e}")),
            }
            let me = self.me.clone();
            self.rt.spawn(async move {
                let mut t = tokio::time::interval(Duration::from_millis(250));
                loop {
                    t.tick().await;
                    if me.send(EngineInput::Tick).is_err() {
                        break;
                    }
                }
            });
        }
        // the own bundles of `own_after` go to the router with the first commit (§5.2)
        if let Some(live) = self.live.as_mut() {
            live.dirty = true;
        }
        self.policy(true);
    }

    fn refresh_contacts(&mut self) {
        let now = self.now();
        let Some(live) = self.live.as_mut() else { return };
        live.follow_claims();
        for (account, proven) in std::mem::take(&mut live.claims_told) {
            let _ = self.ev.send(Event::ClaimSettled { conv: ConvId(conv_of(&account)), proven });
        }
        let rows: Vec<(Vec<u8>, String, i64)> = {
            let Ok(mut st) = live.store.conn().prepare("SELECT account_id, display_name, provisional FROM contact") else { return };
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|it| it.flatten().collect()).unwrap_or_default()
        };
        for (acc, name, prov) in rows {
            let Ok(acc) = <[u8; 32]>::try_from(acc.as_slice()) else { continue };
            let tag_key = account::current_aks(&live.store, &acc).ok().flatten().map(|a| SecretBytes::from_array(*a.tag_key.expose_secret()));
            let route_tag: Option<[u8; 8]> = live.store.conn().query_row("SELECT tag FROM contact_route WHERE account_id = ?1", [&acc[..]], |r| r.get::<_, Vec<u8>>(0)).ok().and_then(|v| v.try_into().ok());
            let announced = live.contacts.get(&acc).is_some_and(|c| c.announced);
            let c = Contact { name: name.clone(), tag_key, route_tag, announced };
            if prov == 0 && c.tag_key.is_some() && !c.announced {
                let _ = self.ev.send(Event::ContactAdded { conv: ConvId(conv_of(&acc)), display_name: name });
            }
            let announced = announced || (prov == 0 && c.tag_key.is_some());
            live.contacts.insert(acc, Contact { announced, ..c });
        }
        // joiners: the inviter as known from its bundle until its manifest arrives
        let joins: Vec<Vec<u8>> = {
            let Ok(mut st) = live.store.conn().prepare("SELECT inviter_account FROM joining WHERE bundle IS NOT NULL") else { return };
            st.query_map([], |r| r.get(0)).map(|it| it.flatten().collect()).unwrap_or_default()
        };
        for acc in joins {
            let Ok(acc) = <[u8; 32]>::try_from(acc.as_slice()) else { continue };
            let route_tag: Option<[u8; 8]> = live.store.conn().query_row("SELECT tag FROM contact_route WHERE account_id = ?1", [&acc[..]], |r| r.get::<_, Vec<u8>>(0)).ok().and_then(|v| v.try_into().ok());
            let c = live.contacts.entry(acc).or_insert(Contact { name: String::new(), tag_key: None, route_tag: None, announced: false });
            if c.tag_key.is_none() {
                c.route_tag = route_tag;
            }
        }
        live.dev.known = known_devices(&live.store, &live.account.account_id, &live.dev);
        live.dev.link_devices = crate::forward::link_devices(live.store.conn(), now);
        // M1a §6.9: what sessions brought before their claim was proven, now that it is, and
        // envelopes that found no room to be kept then
        if live.dev.unproven().is_empty() && live.dev.held_contents() == 0 && !live.claims_proven {
            // the usual case
        } else {
            let mut evs = live.dev.release_proven(now);
            if std::mem::take(&mut live.claims_proven) {
                evs.extend(live.dev.retry_held_now(now, &mut *self.plat.rng));
            }
            if !evs.is_empty() {
                live.dirty = true;
                live.pending_session(evs, now);
            }
        }
        // M5a §2.5: a setup held because its account's manifest did not list the device yet
        // opens once an accepted manifest lists it (every manifest accepted comes through here)
        if live.dev.held_setups() > 0 {
            let now = self.plat.clock.now_ms();
            let before = live.dev.held_setups();
            let opened = live.dev.open_held_setups(now, &mut *self.plat.rng);
            // a setup that left the hold, opened or not, changes its row (and, if it did not
            // open, its fragments' seen_envelope rows): commit
            if !opened.is_empty() || live.dev.held_setups() != before {
                live.dirty = true;
            }
            if !opened.is_empty() {
                live.pending_session(opened, now);
            }
        }
        self.net_sync();
    }

    /// M4: gives the internet node this device's presence material and the contact devices to
    /// keep reachable (non-provisional contacts with an address key set and a manifest).
    fn net_sync(&mut self) {
        let (Some(n), Some(live)) = (&self.net, self.live.as_ref()) else { return };
        let latest_aks = |acc: &[u8; 32]| {
            account::current_aks(&live.store, acc).ok().flatten()
        };
        let me = live.account.account_id;
        if let Some(aks) = latest_aks(&me) {
            n.send(hp_net::node::NetCmd::SetOwn(hp_net::node::Own {
                dsk_seed: SecretBytes::from_array(*live.account.device.dsk_seed.expose_secret()),
                addr_key: SecretBytes::from_array(*aks.addr_key.expose_secret()),
                device_id: live.account.device.device_id,
            }));
        }
        let devs = contact_devices(live);
        n.send(hp_net::node::NetCmd::SetContacts(devs));
        // M4 §15.15: the tier-5 hint
        let now = self.plat.clock.now_ms();
        n.send(hp_net::node::NetCmd::SetRelayFirst(live.relay_hint.iter().filter(|(_, u)| **u > now).map(|(k, _)| *k).collect()));
        // M4 §6.2: invite knocks of open single-use invites and of single-use joins; M4 §15.28:
        // their invite punch keys too (never a reusable invite's)
        let mut knocks = Vec::new();
        let (mut punch_own, mut punch_joins) = (Vec::new(), Vec::new());
        let ids: Vec<i64> = live.store.conn().prepare("SELECT invite_id FROM invite WHERE state = 1 AND kind = 1 AND creator_device_id IS NULL").and_then(|mut st| st.query_map([], |r| r.get(0)).map(|it| it.flatten().collect())).unwrap_or_default();
        for id in ids {
            if let Ok(k) = account::invite_knock(&live.store, id) {
                knocks.push(k);
            }
            if let Ok(p) = account::invite_punch(&live.store, id) {
                punch_own.push(p);
            }
        }
        let joins: Vec<Vec<u8>> = live.store.conn().prepare("SELECT link_sealed FROM joining WHERE state < 4").and_then(|mut st| st.query_map([], |r| r.get(0)).map(|it| it.flatten().collect())).unwrap_or_default();
        for ls in joins {
            if let Some(link) = open_link(&live.store, &ls)
                && link.kind == hp_wire::InviteKind::SingleUse
            {
                let s = hp_identity::invite::InviteSecrets::derive(&SecretBytes::from_array(*link.seed.expose_secret()));
                knocks.push(s.knock);
                punch_joins.push((s.invite_tag, SecretBytes::from_array(*s.punch_key.expose_secret())));
            }
        }
        n.send(hp_net::node::NetCmd::SetInviteKnocks(knocks));
        n.send(hp_net::node::NetCmd::SetInvitePunch { own: punch_own, joins: punch_joins });
        // M4 §6.2 (inviter): the sealed bundles of open invites, cached on the anchors
        let cache = invite_cache(&live.store).into_iter().map(|(t, s, r)| (t, hp_net::tagdir::Sealed(s), r)).collect();
        n.send(hp_net::node::NetCmd::SetInviteCache(cache));
        // M4 §6.2 (inviter): single-use bundles also on the DHT, signed with `invite_dht_key`
        let mut items = Vec::new();
        let single: Vec<i64> = live.store.conn().prepare("SELECT invite_id FROM invite WHERE state = 1 AND kind = 1 AND creator_device_id IS NULL").and_then(|mut st| st.query_map([], |r| r.get(0)).map(|it| it.flatten().collect())).unwrap_or_default();
        for id in single {
            if let (Ok(signer), Ok(s)) = (account::invite_dht_signer(&live.store, id), account::invite_bundle_sealed(&live.store, id)) {
                items.extend(hp_net::invitedht::items(&signer, &s));
            }
        }
        n.send(hp_net::node::NetCmd::SetInviteDht(items));
        self.net_poll();
    }

    /// Router extra tags (M3 §5.6): own open invites' invite tags; joiners' LAN bundle and reply tags;
    /// M4 §6.4: the device and account tags of previous own address key sets still in their
    /// listening period (`AKS_OLD_LISTEN`), for contacts that have not yet switched.
    /// M5a §5.2: and the held own mailbox keys, apart from them: only to recognise what a mailbox
    /// hands over under them, never advertised.
    fn refresh_extra_tags(&mut self) {
        let Some(live) = self.live.as_mut() else { return };
        let mut tags = Vec::new();
        let now_ms = self.plat.clock.now_ms();
        live.extra_epoch = outbound::epoch_of(now_ms);
        tags.extend(live.old_own_tags(now_ms));
        if let Ok(held) = account::held_mailbox_keys(&live.store, live.extra_epoch) {
            let keys = held.recognise.iter().map(|k| SecretBytes::from_array(*k.expose_secret())).collect();
            let outs = live.router.step(RIn::SetHeldMailboxKeys(keys), now_ms, &mut *self.plat.rng);
            live.handle_router(outs, now_ms, &mut *self.plat.rng);
        }
        if let Ok(inv) = account::open_invites(&live.store) {
            for (_, t, _, _) in inv {
                tags.push(t);
            }
        }
        let Some(joins) = listened_joins(live.store.conn(), now_ms) else { return };
        let mut shared = Vec::new();
        for (ls, rt, state) in joins {
            if let Ok(t) = <[u8; 8]>::try_from(rt.as_slice()) {
                tags.push(t);
            }
            // a done join keeps only its reply tag (see `listened_joins`)
            if state >= 4 {
                continue;
            }
            if let Some(link) = open_link(&live.store, &ls) {
                let lt = account::lan_bundle_tag(&SecretBytes::from_array(*link.seed.expose_secret()));
                tags.push(lt);
                shared.push(lt);
            }
        }
        let now = self.plat.clock.now_ms();
        let outs = live.router.step(RIn::SetExtraTags(tags), now, &mut *self.plat.rng);
        live.handle_router(outs, now, &mut *self.plat.rng);
        // (g) invite bundles are for every opener: a consumed one is carried on for the others
        let outs = live.router.step(RIn::SetSharedTags(shared), now, &mut *self.plat.rng);
        live.handle_router(outs, now, &mut *self.plat.rng);
        self.set_private_tags();
        // M4: open invites and joins changed, so do their invite knocks
        self.net_sync();
    }

    /// M4 §6.2, address privacy: a publicly reachable (relay) inviter shows its reusable invite
    /// tags only to its own anchors, so a requester linked to it directly cannot tell it is the
    /// inviter; requests reach it through the anchor that holds them.
    fn set_private_tags(&mut self) {
        let relay = self.cfg.internet.as_ref().is_some_and(|i| i.relay);
        let Some(live) = self.live.as_mut() else { return };
        let tags: Vec<[u8; 8]> = if relay { private_invite_tags(&live.store) } else { Vec::new() };
        let now = self.plat.clock.now_ms();
        let outs = live.router.step(RIn::SetPrivateTags { tags, links: live.anchor_links.clone() }, now, &mut *self.plat.rng);
        live.handle_router(outs, now, &mut *self.plat.rng);
    }

    // ---------------------------------------------------------------------------- inputs

    fn input(&mut self, i: EngineInput) {
        let now = self.now();
        let command = if let EngineInput::Command(id, _) = &i { Some(*id) } else { None };
        match i {
            EngineInput::Command(id, c) => self.command(id, c),
            EngineInput::Link(e) => self.link(e, now),
            EngineInput::NetReady(h) => {
                self.net = Some(h);
                self.net_sync();
                self.net_poll();
            }
            // M4 §15.15: the tier-5 hint (not traced or shown: it names a contact)
            EngineInput::Net(hp_net::node::NetEvent::ContactPath { account, device_id, relayed }) => {
                if let Some(live) = self.live.as_mut()
                    && live.set_relay_hint((account, device_id), relayed, now)
                {
                    self.net_sync();
                }
            }
            EngineInput::Net(e) => {
                trace(format_args!("net: {e:?}"));
                // M4 §6.1 (anchor): the tags served for clients enter the router's interest
                if let hp_net::node::NetEvent::ServedTags(t) = &e
                    && let Some(live) = self.live.as_mut()
                {
                    let served = t.0.iter().map(|(tag, client)| hp_route::Served { tag: *tag, client: *client }).collect();
                    let outs = live.router.step(RIn::SetServedTags(served), now, &mut *self.plat.rng);
                    live.handle_router(outs, now, &mut *self.plat.rng);
                }
                // M4 §6.2: the anchor links changed; private tags follow them
                if let hp_net::node::NetEvent::AnchorLinks(v) = &e {
                    if let Some(live) = self.live.as_mut() {
                        live.anchor_links = v.clone();
                    }
                    self.set_private_tags();
                }
                // M4 §6.3 (anchor): cached invites' tags are kept within INVITE_TAG_QUOTA (N7)
                if let hp_net::node::NetEvent::ReservedTags(t) = &e
                    && let Some(live) = self.live.as_mut()
                {
                    let outs = live.router.step(RIn::SetReservedTags(t.0.clone()), now, &mut *self.plat.rng);
                    live.handle_router(outs, now, &mut *self.plat.rng);
                }
                // M4 §6.2 (anchor): a revoked invite's held requests are dropped
                if let hp_net::node::NetEvent::DroppedTags(t) = &e
                    && let Some(live) = self.live.as_mut()
                {
                    let outs = live.router.step(RIn::DropTags(t.0.clone()), now, &mut *self.plat.rng);
                    live.handle_router(outs, now, &mut *self.plat.rng);
                }
                // M4 §15.27 lever (d): a direct link to a contact device; its endpoint is kept
                // (P3: contacts only, 3 per device, 24 h; never traced)
                // M5a §4.4: an own device's node, for the repair's link trigger (not traced)
                if let hp_net::node::NetEvent::ContactEndpoint(c) = &e
                    && let Some(live) = self.live.as_mut()
                {
                    if c.account == live.account.account_id {
                        live.repair.own_node(c.device_id, c.node_key, now);
                    } else {
                        // M5a §6.1: for the binding of a mailbox's link (`bind_mailbox_links`)
                        live.contact_node.insert((c.account, c.device_id), c.node_key);
                    }
                }
                if let hp_net::node::NetEvent::ContactEndpoint(c) = &e
                    && let Some(live) = self.live.as_mut()
                {
                    let ep = crate::endpoints::LastEndpoint { account: c.account, device_id: c.device_id, node_key: c.node_key, addr: c.addr };
                    match crate::endpoints::record(&mut live.store, &ep, now) {
                        Ok(n) => trace(format_args!("last endpoint kept: {n} row(s)")),
                        Err(e) => trace(format_args!("last endpoint not kept: {e:?}")),
                    }
                }
                // §15.35: the cache alone did not bootstrap: it is aged (the next start uses the
                // hosts), and this node restarts once with the hosts; tier 1 dials again
                if matches!(e, hp_net::node::NetEvent::CacheStale) {
                    if let Some(live) = self.live.as_mut() {
                        let _ = live.store.transaction(|tx, _| Ok(tx.execute("UPDATE net_nodes SET seen_ms = 0", [])?));
                    }
                    if !self.net_restarted
                        && let Some(links) = self.links.clone()
                    {
                        self.net_restarted = true;
                        trace(format_args!("node cache stale: restarting the internet node with the public hosts"));
                        if let Some(n) = self.net.take() {
                            n.send(hp_net::node::NetCmd::Shutdown(None));
                        }
                        self.start_net(links, true);
                    }
                }
                // M4 §3.1: the node cache is replaced by the routing table's current nodes
                if let hp_net::node::NetEvent::NodesCached(n) = &e
                    && let Some(live) = self.live.as_mut()
                {
                    save_node_cache(&mut live.store, n, now);
                }
                // M4 §6.2 (joiner): a bundle fetched from an anchor opens like one from the router
                if let hp_net::node::NetEvent::InviteBundle(s) = &e
                    && let Some(live) = self.live.as_mut()
                {
                    // M4 §6.6: a restored account's backup, else an invite bundle
                    if let Some(n) = live.try_restore(&s.0, now, &mut *self.plat.rng) {
                        let _ = self.ev.send(Event::BackupRestored { blocked: n as u32 });
                    } else {
                        live.identity.push(IdOp::Bundle(s.0.clone()));
                        live.dirty = true;
                    }
                }
                let _ = self.ev.send(Event::NetStage { stage: format!("{e:?}") });
            }
            EngineInput::Tick => self.tick(now),
            EngineInput::RequestBuilt(inviter, req, w) => {
                if let Some(live) = self.live.as_mut() {
                    live.resend_request(inviter, &req, w, now);
                }
            }
            // finished with the identity work, where the request was started
            EngineInput::FirstRequestBuilt(inviter, build, req, first) => {
                if let Some(live) = self.live.as_mut() {
                    live.request_first.push(first);
                    live.identity.push(IdOp::RequestBuilt(inviter, build, req));
                    live.dirty = true;
                }
            }
            EngineInput::Built(v) => {
                if let Some(live) = self.live.as_mut() {
                    for (row, b, direct) in v {
                        live.stats_built += 1;
                        live.building.remove(&row);
                        // built under a set its own device doesn't hold any more: once more
                        // (`rebuild_own`)
                        if live.building_old.remove(&row) {
                            live.building_direct.remove(&row);
                            continue;
                        }
                        live.built_rows.push((row, b, direct));
                    }
                    live.dirty = true;
                }
            }
            EngineInput::Stamped(row, id, nonce) => {
                if let Some(live) = self.live.as_mut() {
                    live.stamped(row, id, nonce, now, &mut *self.plat.rng);
                }
            }
            EngineInput::RevocationSigned(id, s) => self.revocation_signed(id, s, now),
            EngineInput::Preview(r) => match r {
                Ok((url, title, description)) => {
                    let _ = self.ev.send(Event::PreviewReady { url, title, description });
                }
                Err((url, reason)) => {
                    let _ = self.ev.send(Event::PreviewFailed { url, reason });
                }
            },
        }
        self.report_refused(command);
    }

    /// z1: a send the session layer refused reaches the user, answering the command that caused
    /// it (`None` for the node's own sends).
    fn report_refused(&mut self, command: Option<CommandId>) {
        if let Some(live) = self.live.as_mut() {
            for (ct, e) in std::mem::take(&mut live.refused) {
                err(&self.ev, command, ErrorKind::Invalid, &format!("content type {ct:#04x} not sent: {e:?}"));
            }
        }
    }

    fn link(&mut self, e: LinkEvent, now: u64) {
        if self.pair_link_event(&e, now) {
            return;
        }
        if self.devlink_link_event(&e, now) {
            return;
        }
        let Some(live) = self.live.as_mut() else { return };
        match e {
            LinkEvent::Up { id, link_secret, metered, kind, peer, dialed, .. } => {
                if kind != hp_link::LinkKind::Lan
                    && let Some(n) = &self.net
                {
                    if kind == hp_link::LinkKind::PeerRelay {
                        n.send(hp_net::node::NetCmd::RelayedLink(id));
                    }
                    n.send(hp_net::node::NetCmd::LinkUp { id, peer });
                }
                self.lan_links.insert(id);
                #[cfg(feature = "sim")]
                if kind == hp_link::LinkKind::Lan {
                    self.sim_lan.insert(id);
                }
                // M4 §15.15: internet links only (contacts see each other's addresses through
                // presence anyway; a radio neighbour learns nothing new)
                if kind != hp_link::LinkKind::Lan {
                    live.link_bind.insert(id, BindValues::of(&link_secret, dialed));
                    live.link_node.insert(id, peer);
                }
                live.rebuild_unseen(now);
                let outs = live.router.step(RIn::LinkUp { link: id, frame: FrameSize::M, link_secret, uplink: false, metered }, now, &mut *self.plat.rng);
                live.handle_router(outs, now, &mut *self.plat.rng);
                // M4 §6.1: an anchor gives its holds for a client on that client's link only; the
                // client key is the one the internet node uses in `ServedTags` (its node key's
                // first 8 bytes)
                if kind != hp_link::LinkKind::Lan {
                    let mut c = [0u8; 8];
                    c.copy_from_slice(&peer[..8]);
                    let outs = live.router.step(RIn::SetLinkClient { link: id, client: Some(u64::from_be_bytes(c)) }, now, &mut *self.plat.rng);
                    live.handle_router(outs, now, &mut *self.plat.rng);
                }
                live.rebind_to(id, now, &mut *self.plat.rng);
                // M5a §4.4: a link to an own device is the repair's trigger
                live.repair.link_up(id, peer, now);
                let _ = self.ev.send(Event::LinkStateChanged { lan_links: self.lan_links.len() as u32 });
            }
            LinkEvent::Down { id, .. } => {
                if let Some(n) = &self.net {
                    n.send(hp_net::node::NetCmd::LinkDown { id });
                }
                live.pace.remove(&id);
                live.flow_limit.link_down(id);
                live.link_bind.remove(&id);
                live.hinted.retain(|(_, l)| *l != id);
                live.link_node.remove(&id);
                live.repair.link_down(id, now);
                // M5a §4.4: a list for this link not sent yet is dropped (the next round re-sends)
                live.sync_frames.retain(|(l, _)| *l != id);
                // M5a §6.1: so is what still went to a mailbox on it, and an owner's unfinished
                // post that came on it: the post starts again on the next link
                live.backups.link_down(id);
                live.keeper.link_down(id);
                live.identity.retain(|op| !matches!(op, IdOp::Backup(b) if b.link == id && b.ctype != ctype::MAILBOX_BACKUP_HELD));
                let lost = live.bound.remove(&id);
                if lost.is_some() {
                    live.share_bound();
                }
                #[cfg(feature = "sim")]
                self.sim_lan.remove(&id);
                if self.lan_links.remove(&id) {
                    let outs = live.router.step(RIn::LinkDown { link: id }, now, &mut *self.plat.rng);
                    live.handle_router(outs, now, &mut *self.plat.rng);
                    let _ = self.ev.send(Event::LinkStateChanged { lan_links: self.lan_links.len() as u32 });
                }
                if let Some(key) = lost {
                    live.lost_bound.insert(id, (key, now));
                    live.rebind(&key, now, &mut *self.plat.rng);
                }
            }
            LinkEvent::Stream { id, send, recv } => {
                // M4 §4.6: a relayed circuit's stream (this node may be a relay)
                if let Some(n) = &self.net {
                    n.send(hp_net::node::NetCmd::Stream { link: id, send, recv });
                }
            }
            // M5a §6.1: the last backup frames have left: the next pieces
            LinkEvent::LowSent { id } => {
                if live.backups.low_sent(id) {
                    live.pump_backups(now, &mut *self.plat.rng);
                }
            }
            LinkEvent::Frame { id, plain } => {
                // M4 §5: net-channel control frames go to the internet node, never to the router
                // (the router knows only the route channel and would close the link)
                if let Ok(Frame::Control(body)) = Frame::decode(FrameSize::M, &plain[..])
                    && body.first() == Some(&hp_wire::net::CHANNEL_NET)
                {
                    if let Some(n) = &self.net {
                        n.send(hp_net::node::NetCmd::NetFrame { link: id, body });
                    }
                    return;
                }
                // typing and the repair's lists travel in Flow frames on the link, outside the
                // router (V6, M5a §4.4). No postage and no token came with one, and any node can
                // send it: only what a session opens now is taken (`deliver_flow`), and frames
                // that none opens are limited
                if let Ok(Frame::Flow(body)) = Frame::decode(FrameSize::M, &plain[..]) {
                    let proven = live.bound.contains_key(&id) || live.repair.is_own_link(id);
                    if let Some(env) = body.get(..ENVELOPE_LEN)
                        && live.flow_limit.open(id, proven, now)
                    {
                        let tag = live.next_tag;
                        live.next_tag += 1;
                        let evs = live.dev.deliver_flow(tag, env, now, &mut *self.plat.rng);
                        match evs.iter().find_map(|e| if let SEv::Recv { result, .. } = e { Some(*result) } else { None }) {
                            Some("ok" | "held") => {
                                live.dirty = true;
                                live.flow_link = Some(id);
                                live.session_events(evs, &self.ev, now);
                                live.flow_link = None;
                            }
                            Some("undecryptable") => live.flow_limit.missed(id, proven, now),
                            // nothing changed: nothing to commit
                            _ => {}
                        }
                    }
                    return;
                }
                let outs = live.router.step(RIn::Frame { link: id, plaintext: plain.to_vec() }, now, &mut *self.plat.rng);
                // M2 §6.1: a broken route channel closes the link (its `Down` cleans up)
                if outs.iter().any(|o| matches!(o, ROut::Event(RouteEvent::LinkFailed { .. }))) {
                    trace(format_args!("link {id}: route channel broken, closing the link"));
                    if let Some(m) = &self.links {
                        m.close(id);
                    }
                }
                live.handle_router(outs, now, &mut *self.plat.rng);
            }
            _ => {}
        }
    }

    fn tick(&mut self, now: u64) {
        self.devlink_tick(now);
        self.pair_tick(now);
        if self.live.is_none() {
            return;
        }
        // M5a §2.5 step 6: a new device that stopped before its session set-ups were written
        // makes them at its first tick, before anything that needs a session
        if self.live.as_ref().is_some_and(|l| l.link_setup) {
            self.open_link_sessions(now);
        }
        self.policy(false);
        // M4 §6.4: a batched rotation that became due; a new tag epoch for the previous sets' tags
        let (mut rotated, mut new_epoch, mut flood_changed, mut contacts_dropped) = (false, false, false, false);
        if let Some(live) = self.live.as_mut() {
            // M5a §3.2, R1: a revocation's new address key set, in the step after its manifest's
            // R1 (orch, Stand-in): the commit of a revocation's manifest step failed: its rows wait
            // in `manifest_rows` and the commit is retried, nothing sealed again (a newer own
            // manifest marked meanwhile is published, replacing them); the set stays held until
            // the commit succeeds
            if live.aks_held {
                live.publish_manifest(now, &mut *self.plat.rng);
                live.dirty = true;
            }
            if live.aks_after_revoke && !live.aks_held {
                live.aks_after_revoke = false;
                rotated |= live.rotate_keys(now, &mut *self.plat.rng);
            }
            if live.set_ops_wait {
                live.own_set_ops(now, &mut *self.plat.rng);
            }
            // M4 §15.21: first messages still queued go as soon as they can
            live.flush_join_queues(now, &mut *self.plat.rng);
            if now >= live.rotation_checked_ms.saturating_add(ROTATION_CHECK_MS) {
                live.rotation_checked_ms = now;
                // M5a §2.6: a new own manifest stored but not published (a stop between a link's
                // commit point or a revocation and the commit of its sends) goes first, at the
                // first tick after start: the address key set and prekey records sent below name it
                live.publish_manifest(now, &mut *self.plat.rng);
                // M5a §5 (step 6d): the mailbox duties' timers, the choice and the mailbox update,
                // before the rotation so that an updated set goes out with this check. Not while
                // an own manifest waits for its commit (a revocation's set is held, or the start
                // after one): a failed commit would drop the asks and releases for good, and an op
                // of a new set would leave before the manifest. They run at a later check
                if !live.aks_held && !manifest_waits(&live.store, &live.account.account_id) {
                    let power = &self.plat.power;
                    live.duty_tick(|| power.free_disk_bytes(), now, &mut *self.plat.rng);
                }
                rotated |= live.rotate_keys(now, &mut *self.plat.rng);
                // M5a §4.5 rule A: the offers of ids that are due, and the windows that ended
                live.forward_offers(now, &mut *self.plat.rng);
                // M1a §5.4: what a contact's device never said it has goes to it again
                let _ = crate::idsent::due(&mut live.store, now);
                // M4 §6.3: the flood detectors' time (protected mode is entered on a burst and left
                // after 72 quiet hours); a changed min_work resealed a bundle, cached again below
                let works = |s: &hp_store::Store| -> Vec<(i64, i64)> { s.conn().prepare("SELECT invite_id, min_work FROM invite WHERE state IN (1, 2) ORDER BY invite_id").and_then(|mut st| st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect())).unwrap_or_default() };
                let before = works(&live.store);
                if let Ok(evs) = account::flood_tick(&mut live.store, &live.account, now, &mut *self.plat.rng) {
                    for e in evs {
                        if let account::IdentityEvent::InviteFlood { invite_id } = e {
                            let _ = self.ev.send(Event::InviteFlood { invite: invite_id });
                        }
                    }
                }
                flood_changed = works(&live.store) != before;
                // M1a §5.4, §6.2, §6.9: the prekey, invite and provisional-contact upkeep, at the
                // first tick after start and then with the rotation check (Stand-in, issue #1)
                let (invites, dropped) = live.upkeep(now, &mut *self.plat.rng);
                flood_changed |= invites;
                contacts_dropped = dropped;
                // M4 §6.3: requests to re-send are rebuilt off the engine thread (the work)
                let threads = live.mint_threads;
                for r in live.due_resends(now) {
                    live.resending.insert(r.inviter);
                    let me = self.me.clone();
                    self.rt.spawn_blocking(move || {
                        if let Ok((req, _)) = build_request_on(r.kind, r.invite_tag, r.work, r.setup, threads) {
                            let _ = me.send(EngineInput::RequestBuilt(r.inviter, req, r.work));
                        }
                    });
                }
            }
            // M5a §2.5 step 6: setups kept by a failed commit are written again, unchanged
            live.dirty |= !live.setup_rows.is_empty();
            // and the start check's next batch, after the first tick's own sends
            live.start_setups(now, &mut *self.plat.rng);
            new_epoch = outbound::epoch_of(now) != live.extra_epoch;
        }
        if contacts_dropped {
            self.refresh_contacts();
        }
        if rotated {
            self.after_key_rotation();
        } else if new_epoch || flood_changed || contacts_dropped {
            self.refresh_extra_tags();
        }
        let Some(live) = self.live.as_mut() else { return };
        let outs = live.router.step(RIn::Tick, now, &mut *self.plat.rng);
        live.handle_router(outs, now, &mut *self.plat.rng);
        self.stamp_later(now);
        let Some(live) = self.live.as_mut() else { return };
        // M4 §6.1: every 2 s, the internet node learns this device's tags (to register with its
        // anchors and collect from holders) and the tags of own bundles no link takes (to seek)
        if let Some(n) = &self.net
            && (live.net_tags_now || (now / 2000) != (live.last_net_tags_ms / 2000))
        {
            live.last_net_tags_ms = now;
            live.net_tags_now = false;
            let mine = anchor_tags(&live.router);
            if mine != live.net_tags {
                live.net_tags = mine.clone();
                n.send(hp_net::node::NetCmd::SetMyTags(hp_net::tagdir::Tags(mine)));
            }
            let seek = live.router.own_unlinked_tags();
            if !seek.is_empty() {
                n.send(hp_net::node::NetCmd::SeekTags(hp_net::tagdir::Tags(seek)));
            }
            // M4 §6.2 (joiner): invite tags of joins whose bundle is still missing
            let joins: Vec<Vec<u8>> = live.store.conn().prepare("SELECT link_sealed FROM joining WHERE state = 1").and_then(|mut st| st.query_map([], |r| r.get(0)).map(|it| it.flatten().collect())).unwrap_or_default();
            // a join whose request is being built has its bundle already
            let joins: Vec<Vec<u8>> = joins.into_iter().filter(|ls| !live.pending_requests.values().any(|p| p.link_sealed == *ls)).collect();
            let links: Vec<_> = joins.iter().filter_map(|ls| open_link(&live.store, ls)).collect();
            let secs: Vec<_> = links.iter().map(|l| (l.kind, hp_identity::invite::InviteSecrets::derive(&SecretBytes::from_array(*l.seed.expose_secret())))).collect();
            let want: Vec<[u8; 8]> = secs.iter().map(|(_, s)| s.invite_tag).collect();
            // M4 §6.6: a restored account looks up its backup on the recent weeks' tags
            if now >= live.restore_until_ms {
                live.restoring.clear();
            }
            n.send(hp_net::node::NetCmd::FetchInvites(hp_net::tagdir::Tags(want)));
            // review fix 5: the recovery tags only to anchors and relays, not to every link
            n.send(hp_net::node::NetCmd::FetchRecovery(hp_net::tagdir::Tags(live.restoring.clone())));
            // M4 §6.6: this week's backup, again when the week or its contents change (not while
            // a restored account is still looking for the previous one)
            let week = hp_identity::backup::week_of(now);
            if live.restoring.is_empty()
                && (week != live.backup_week || live.backup_dirty)
                && let Some(keys) = live.recovery.as_ref()
                && let Ok(b) = hp_identity::backup::contents(&live.store, &live.account)
            {
                let (mut plain, left_out) = b.encode();
                let tag = keys.tag(week);
                let sealed = keys.seal(&tag, &plain, &mut *self.plat.rng);
                zeroize::Zeroize::zeroize(&mut plain);
                if left_out > 0 {
                    trace(format_args!("backup: {left_out} entries left out (size)"));
                }
                n.send(hp_net::node::NetCmd::SetBackup(Some((tag, hp_net::tagdir::Sealed(sealed)))));
                live.backup_week = week;
                live.backup_dirty = false;
            }
            // single-use joins also look on the DHT
            let keys: Vec<[u8; 32]> = secs.iter().filter(|(k, _)| *k == hp_wire::InviteKind::SingleUse).map(|(_, s)| *s.dht_public.as_bytes()).collect();
            n.send(hp_net::node::NetCmd::FetchInviteDht(keys));
        }
        // diagnostics (HP_NODE_TRACE): every 5 s, per link, why held bundles are not sendable
        if tracing() && (now / 5000) != (live.last_diag_ms / 5000) {
            live.last_diag_ms = now;
            for l in &self.lan_links {
                let mut c: BTreeMap<&str, usize> = BTreeMap::new();
                for r in live.router.why_not_all(*l) {
                    *c.entry(r).or_default() += 1;
                }
                trace(format_args!("link {l}: queues {:?}, sendable {:?}, not sendable {c:?}", live.router.queued(*l), live.router.sendable(*l)));
            }
        }
        live.pull_links(&self.lan_links, now, &mut *self.plat.rng);
        // tests only: the work so far at the simulated device's speed, before frames go
        self.sim_catch_up();
        if !self.store_and_flush(now) {
            return;
        }
        let Some(live) = self.live.as_mut() else { return };
        // delivered receipts, batched (RECEIPT_BATCH)
        for (peer, ids) in live.due_receipts(now) {
            for chunk in ids.chunks(50) {
                let mut p = vec![chunk.len() as u8];
                for i in chunk {
                    p.extend_from_slice(i);
                }
                live.send_obj(&peer, ctype::DELIVERED, p, now, &mut *self.plat.rng);
            }
        }
        // typing shown at most TYPING_TIMEOUT
        let gone: Vec<[u8; 32]> = live.typing_rx.iter().filter(|(_, t)| now >= **t + TYPING_TIMEOUT.as_millis() as u64).map(|(k, _)| *k).collect();
        for p in gone {
            live.typing_rx.remove(&p);
            let _ = self.ev.send(Event::Typing { conv: ConvId(conv_of(&p)), on: false });
        }
        // M5a §4.4: the repair's triggers, waiting ops and digests, once a second
        if now / 1000 != live.last_repair_ms / 1000 {
            live.last_repair_ms = now;
            // M5a §4.5: forwards and re-sends whose session exists
            live.forward_step(now, &mut *self.plat.rng);
            // M5a §6.1: the links to the own mailboxes, for the backup
            live.bind_mailbox_links(now, &mut *self.plat.rng);
            // backup pieces that a failed commit put back
            live.pump_backups(now, &mut *self.plat.rng);
            if live.repair_step(now, &mut *self.plat.rng, &self.ev) {
                self.refresh_contacts();
                self.refresh_extra_tags();
            }
        }

        let Some(live) = self.live.as_mut() else { return };
        // the driver tick of M1 D10 (purges, held-back checkpoint), once per second
        if now / 1000 != live.last_policy_ms / 1000 {
            let copies = live.dev.tick(now);
            live.emit_copies(&copies);
            live.dirty = true;
        }
    }

    fn policy(&mut self, force: bool) {
        let now = self.now();
        let Some(live) = self.live.as_mut() else { return };
        let (level, reason) = contribution(&self.plat.power.snapshot());
        if force || live.level != Some(level) || now >= live.last_policy_ms + hp_wire::consts::POLICY_EVAL.as_millis() as u64 {
            if live.level != Some(level) || force {
                let outs = live.router.step(RIn::SetContribution(router_level(level)), now, &mut *self.plat.rng);
                live.handle_router(outs, now, &mut *self.plat.rng);
                let _ = self.ev.send(Event::ContributionChanged { level, reason: reason.to_string() });
            }
            live.level = Some(level);
            live.last_policy_ms = now;
        }
        self.net_poll();
    }

    /// M4 (owner decision): the knock is polled fast while an own invite is open or the app is
    /// in the foreground, unless the network is metered, the level is Paused, or battery saver
    /// is on.
    fn net_poll(&mut self) {
        let (Some(n), Some(live)) = (&self.net, self.live.as_ref()) else { return };
        let p = self.plat.power.snapshot();
        let open: i64 = live.store.conn().query_row("SELECT count(*) FROM invite WHERE state = 1", [], |r| r.get(0)).unwrap_or(0);
        let slow = p.metered || p.battery_saver || live.level == Some(api::Contribution::Paused);
        n.send(hp_net::node::NetCmd::SetPollFast((self.foreground || open > 0) && !slow));
    }

    // ---------------------------------------------------------------------------- commands

    fn command(&mut self, id: CommandId, c: Command) {
        let now = self.now();
        if let Command::Foreground(on) = c {
            self.foreground = on;
            self.net_poll();
            return;
        }
        if self.link_command(id, &c, now) {
            return;
        }
        if let Command::CreateAccount { display_name } = &c {
            if self.live.is_some() {
                return err(&self.ev, Some(id), ErrorKind::AlreadyExists, "an account exists");
            }
            match Account::create(&self.cfg.dir, &mut *self.plat.vault, &mut *self.plat.auth, &mut *self.plat.rng, now, display_name) {
                Ok((store, _)) => match self.load(store) {
                    Ok(()) => {
                        if let Some(live) = self.live.as_mut() {
                            live.dirty = true;
                        }
                        self.after_account();
                    }
                    Err(e) => err(&self.ev, Some(id), ErrorKind::Storage, &e),
                },
                Err(e) => err(&self.ev, Some(id), ErrorKind::Storage, &format!("{e:?}")),
            }
            return;
        }
        // M4 §6.6: restore from the 24 words, then look for the account-state backup
        if let Command::RestoreAccount { words, display_name } = &c {
            if self.live.is_some() {
                return err(&self.ev, Some(id), ErrorKind::AlreadyExists, "an account exists");
            }
            let (vault, auth, rng) = (&mut *self.plat.vault, &mut *self.plat.auth, &mut *self.plat.rng);
            let restored = words.with_words(|w| Account::restore(&self.cfg.dir, w, vault, auth, rng, now, display_name));
            match restored {
                Ok((store, _)) => match self.load(store) {
                    Ok(()) => {
                        if let Some(live) = self.live.as_mut() {
                            live.dirty = true;
                        }
                        self.after_account();
                        if let Some(live) = self.live.as_mut()
                            && let Some(k) = live.recovery.as_ref()
                        {
                            live.restoring = k.lookback_tags(now);
                            live.restore_until_ms = now + RESTORE_SEARCH_MS;
                        }
                        // M5a §4.4: a restore sends a digest to every own device
                        if let Some(live) = self.live.as_mut() {
                            live.repair.restored();
                        }
                    }
                    Err(e) => err(&self.ev, Some(id), ErrorKind::Storage, &e),
                },
                Err(e) => err(&self.ev, Some(id), ErrorKind::Invalid, &format!("{e:?}")),
            }
            return;
        }
        if let Command::FetchPreview { url } = &c {
            let on = self.live.as_ref().is_some_and(|l| l.link_previews);
            if !on {
                return err(&self.ev, Some(id), ErrorKind::NotAllowed, "link previews are off");
            }
            let me = self.me.clone();
            let url = url.clone();
            let net = self.plat.net.clone();
            self.rt.spawn(async move {
                let r = crate::preview::fetch(&url, net).await.map_err(|e| (url.clone(), e.to_string()));
                let _ = me.send(EngineInput::Preview(r.map(|p| (url, p.0, p.1))));
            });
            return;
        }
        let Some(live) = self.live.as_mut() else { return err(&self.ev, Some(id), ErrorKind::NoAccount, "no account") };
        let rng = &mut *self.plat.rng;
        live.dirty = true;
        let mut keys_changed = false;
        match c {
            Command::CreateInvite { reusable } => {
                let kind = if reusable { InviteKind::Reusable } else { InviteKind::SingleUse };
                match account::create_invite(&mut live.store, &live.account, kind, InviteOptions::default(), now, rng) {
                    Ok((iid, link)) => {
                        // the sealed bundle travels on the LAN as fragments on its LAN tag (V8)
                        if let (Ok(sealed), Ok((_, _, lan))) = (account::invite_bundle_sealed(&live.store, iid), account::invite_tags(&live.store, iid))
                            && let Ok(frags) = hp_session::device::fragment(0x03, &sealed)
                        {
                            for f in frags {
                                let mut r = OutRow::bare(f);
                                r.kind = 3;
                                r.tag0 = Some(lan);
                                r.expiry_ms = now + outbound::LIFETIME_MS;
                                live.out.push(r);
                            }
                        }
                        let text = link.to_link().unwrap_or_default();
                        let _ = self.ev.send(Event::InviteCreated { id: iid, link: text });
                        self.refresh_extra_tags();
                    }
                    Err(e) => err(&self.ev, Some(id), ErrorKind::Storage, &format!("{e:?}")),
                }
            }
            Command::RevokeInvite { id: iid } => {
                if let Err(e) = account::revoke_invite(&mut live.store, iid, now) {
                    err(&self.ev, Some(id), ErrorKind::NotFound, &format!("{e:?}"));
                }
                self.refresh_extra_tags();
            }
            Command::OpenInvite { link } => {
                let Ok(inv) = Invite::from_link(&link) else { return err(&self.ev, Some(id), ErrorKind::Invalid, "not an invite link") };
                if inv.account_id == live.account.account_id {
                    return err(&self.ev, Some(id), ErrorKind::Invalid, "own invite");
                }
                let sec = InviteSecrets::derive(&SecretBytes::from_array(*inv.seed.expose_secret()));
                let reply = if inv.kind == InviteKind::SingleUse {
                    sec.reply_tag
                } else {
                    let mut t = [0u8; 8];
                    while t == [0; 8] {
                        rng.fill_bytes(&mut t);
                    }
                    t
                };
                let Ok(sealed) = live.store.sealer().seal(rng, "joining", "link_sealed", &inv.account_id, link.as_bytes()) else { return };
                let r = live.store.transaction(|tx, _| {
                    tx.execute(
                        "INSERT OR REPLACE INTO joining (inviter_account, link_sealed, reply_tag, state, bundle, created_ms) VALUES (?1, ?2, ?3, 1, NULL, ?4)",
                        params![&inv.account_id[..], sealed, &reply[..], now as i64],
                    )?;
                    Ok(())
                });
                if r.is_err() {
                    return err(&self.ev, Some(id), ErrorKind::Storage, "joining");
                }
                let _ = self.ev.send(Event::JoinStarted { conv: ConvId(conv_of(&inv.account_id)) });
                // M4 §15.16: the invite's bundle is sought now (anchors, the inviter's knock link
                // and, for a single-use invite, the DHT), not at the next 2-s round of the tick
                live.net_tags_now = true;
                let _ = self.me.send(EngineInput::Tick);
                self.refresh_extra_tags();
            }
            Command::AnswerRequest { id: rid, accept } => {
                if !accept {
                    let _ = account::decline_request(&mut live.store, &rid.0, now);
                    return;
                }
                let reply = account::request_reply_tag(&live.store, &rid.0);
                match account::accept_request(&mut live.store, &rid.0, now, rng) {
                    Ok((_, sid, state)) => {
                        let (Ok(reply), Ok(Some(contact))) = (reply, account::unproven_contact(&live.store, &sid)) else { return err(&self.ev, Some(id), ErrorKind::NotFound, "request") };
                        live.adopt_session(&contact, &sid, &state, reply, now, rng);
                    }
                    Err(e) => err(&self.ev, Some(id), ErrorKind::NotFound, &format!("{e:?}")),
                }
                self.refresh_contacts();
            }
            // M4 §6.4: the blocklist and the dropped sessions (M1), then the own address key set
            // rotates (batched, at most one per KEY_ROTATION_BATCH) and goes to every remaining
            // contact; presence follows the new addr_key and the old tags lapse after AKS_OLD_LISTEN
            Command::Block { conv } => {
                // the inviter of a join under way too, known here by its join alone
                let Some(peer) = live.peer_of(&conv.0).or_else(|| live.joining_inviter(&conv.0).map(|(a, _)| a)) else {
                    return err(&self.ev, Some(id), ErrorKind::NotFound, "conversation");
                };
                if peer == live.account.account_id {
                    return err(&self.ev, Some(id), ErrorKind::Invalid, "own account");
                }
                let join = live.joins_under_way();
                // M5a §4.2: the own other devices block it too, by the op made in the block's own
                // transaction (Stand-in's review of 6b, point 3)
                if let Err(e) = hp_identity::syncstore::block_with_op(&mut live.store, live.repair.key(), &live.account, &peer, BLOCK_SOURCE_CONTACT, now, rng) {
                    return err(&self.ev, Some(id), ErrorKind::Storage, &format!("{e:?}"));
                }
                live.dev.block(peer);
                live.end_join(&peer, &join, now, rng);
                live.dev.link_devices.retain(|(a, _)| *a != peer);
                live.backup_dirty = true;
                live.contacts.remove(&peer);
                // M5a §5.6 (test M5): a blocked owner's duty and bucket go from the router too
                let outs = live.router.step(RIn::DropDuty(peer), now, rng);
                live.handle_router(outs, now, rng);
                live.rotate_keys(now, rng);
                // also when the keys do not rotate now (batched): the account leaves `known`, which
                // is rebuilt from the store, before it can be unblocked, and its join's reply tag
                // is no longer listened to
                keys_changed = true;
                let _ = self.ev.send(Event::Blocked { conv, blocked: true });
            }
            // M5a §3.2, §3.5: the command's own passphrase unlocks the account slot for it alone.
            // R1: the AIK and its signature of the revoking manifest are made off the engine
            // thread (`sign_revocation`), so the engine answers meanwhile; the commit and the
            // manifest's sends follow in the step that takes the signature (`revocation_signed`)
            Command::RevokeDevice { device, auth } => {
                if device.0 == live.account.device.device_id {
                    return err(&self.ev, Some(id), ErrorKind::NotYet, "revoking this device (leave) is not built yet");
                }
                if live.revoking.is_some() {
                    return err(&self.ev, Some(id), ErrorKind::Busy, "a revocation is under way");
                }
                let mut a = auth.with_secret(hp_platform::FixedAuth::new);
                let root = match live.account.root_seed(&live.store, &mut *self.plat.vault, &mut a) {
                    Ok(k) => k,
                    Err(_) => return err(&self.ev, Some(id), ErrorKind::NotAllowed, "user authentication failed"),
                };
                let (cur, base) = match account::revocation_base(&live.store, &live.account, &device.0) {
                    Ok(b) => b,
                    Err(e) => return revoke_error(&self.ev, id, e),
                };
                live.revoking = Some(device.0);
                let job = RevokeJob { id, device: device.0, base, cur, own: live.account.account_id, now_s: now / 1000, rng: Drawn::from(rng) };
                sign_revocation(&self.rt, self.me.clone(), self.cfg.sim_cpu, root, job);
                return;
            }
            Command::ShowPhrase => match live.account.phrase(&live.store, &mut *self.plat.vault, &mut *self.plat.auth) {
                Ok(m) => {
                    let _ = self.ev.send(Event::Phrase(crate::api::Phrase::new(m.expose_secret().to_string())));
                }
                Err(e) => err(&self.ev, Some(id), ErrorKind::NotAllowed, &format!("{e:?}")),
            },
            Command::Unblock { conv } => {
                // the inviter of a join that the block ended may have left nothing but the block
                let Some(peer) = live.peer_of(&conv.0).or_else(|| live.dev.blocked.iter().find(|a| conv_of(a) == conv.0).copied()) else {
                    return err(&self.ev, Some(id), ErrorKind::NotFound, "conversation");
                };
                // M5a §4.3: the Unblock names the Block stored here (with none, none goes), made
                // in the unblock's own transaction (Stand-in's review of 6b, point 3)
                if let Err(e) = hp_identity::syncstore::unblock_with_op(&mut live.store, live.repair.key(), &live.account, &peer, now, rng) {
                    return err(&self.ev, Some(id), ErrorKind::Storage, &format!("{e:?}"));
                }
                // the keys were rotated: talking again needs a new invite (HLD §5.6)
                live.dev.blocked.remove(&peer);
                live.backup_dirty = true;
                let _ = self.ev.send(Event::Blocked { conv, blocked: false });
            }
            Command::SendText { conv, text, reply_to, preview } => {
                // an inviter who was a contact before still has its conversation here: with the new
                // join waiting for its bundle and no session left, a first message like any other
                let waits = |p: &[u8; 32]| live.joining_inviter(&conv.0).is_some_and(|(_, state)| state == 1) && !live.dev.sessions.iter().any(|s| s.peer_account == *p);
                let Some(peer) = live.peer_of(&conv.0).filter(|p| !waits(p)) else {
                    // M4 §15.21: a first message to an inviter whose join is under way
                    if text.is_empty() {
                        return err(&self.ev, Some(id), ErrorKind::Invalid, "empty text");
                    }
                    // always queued, then flushed if the join is far enough (the race found by
                    // the friend's AI, 2026-12-09: the bundle can open through the router about
                    // 0.1 s after `OpenInvite`, so this may come just before or just after the
                    // join's state advances; a message sent directly was lost when it could not go)
                    match live.joining_inviter(&conv.0) {
                        Some((inviter, state)) => {
                            let r = live.store.transaction(|tx, _| Ok(tx.execute("INSERT INTO join_queue (inviter_account, content_type, payload, created_ms) VALUES (?1, ?2, ?3, ?4)", params![&inviter[..], i64::from(ctype::TEXT), text.as_bytes(), now as i64])?));
                            if r.is_err() {
                                return err(&self.ev, Some(id), ErrorKind::Storage, "join queue");
                            }
                            trace(format_args!("first message queued (join state {state})"));
                            if state >= 2 {
                                live.flush_join_queue(&inviter, now, rng);
                            }
                        }
                        None => err(&self.ev, Some(id), ErrorKind::NotFound, "conversation"),
                    }
                    return;
                };
                if text.is_empty() {
                    return err(&self.ev, Some(id), ErrorKind::Invalid, "empty text");
                }
                // z1: a preview the receiver would refuse is dropped; the text goes alone
                let previewed = preview.filter(|_| live.link_previews).and_then(|p| {
                    let v = view::preview_payload(&text, &p);
                    if v.is_none() {
                        trace(format_args!("link preview dropped: not a valid preview"));
                    }
                    v
                });
                let (ct, payload) = match (reply_to, previewed) {
                    (_, Some(p)) => (ctype::TEXT_PREVIEW, p),
                    (Some(t), None) => {
                        let ex = live.excerpt(&conv.0, &t.0);
                        let mut p = live.real_target(&conv.0, &t.0).to_vec();
                        p.push(ex.len() as u8);
                        p.extend_from_slice(ex.as_bytes());
                        p.extend_from_slice(text.as_bytes());
                        (ctype::REPLY, p)
                    }
                    _ => (ctype::TEXT, text.into_bytes()),
                };
                let _ = live.send_obj(&peer, ct, payload, now, rng);
            }
            Command::React { conv, target, emoji, add } => {
                let Some(peer) = live.peer_of(&conv.0) else { return err(&self.ev, Some(id), ErrorKind::NotFound, "conversation") };
                if emoji.is_empty() || emoji.len() > 32 {
                    return err(&self.ev, Some(id), ErrorKind::Invalid, "emoji");
                }
                let mut p = live.real_target(&conv.0, &target.0).to_vec();
                p.push(if add { 1 } else { 2 });
                p.push(emoji.len() as u8);
                p.extend_from_slice(emoji.as_bytes());
                live.send_obj(&peer, ctype::REACTION, p, now, rng);
            }
            Command::Edit { conv, target, text } => {
                let Some(peer) = live.peer_of(&conv.0) else { return err(&self.ev, Some(id), ErrorKind::NotFound, "conversation") };
                if !live.own_within(&conv.0, &target.0, now, true) {
                    return err(&self.ev, Some(id), ErrorKind::NotAllowed, "not own, or older than 24 h");
                }
                // z1: as `SendText`; to remove a message, `Delete`
                if text.is_empty() {
                    return err(&self.ev, Some(id), ErrorKind::Invalid, "empty text");
                }
                let mut p = live.real_target(&conv.0, &target.0).to_vec();
                p.extend_from_slice(text.as_bytes());
                live.send_obj(&peer, ctype::EDIT, p, now, rng);
            }
            Command::Delete { conv, target } => {
                let Some(peer) = live.peer_of(&conv.0) else { return err(&self.ev, Some(id), ErrorKind::NotFound, "conversation") };
                if !live.own_within(&conv.0, &target.0, now, false) {
                    return err(&self.ev, Some(id), ErrorKind::NotAllowed, "not own");
                }
                let t = live.real_target(&conv.0, &target.0).to_vec();
                live.send_obj(&peer, ctype::DELETE, t, now, rng);
            }
            Command::Forward { from_conv, message, to_conv } => {
                let Some(peer) = live.peer_of(&to_conv.0) else { return err(&self.ev, Some(id), ErrorKind::NotFound, "conversation") };
                let own = live.account.account_id;
                let Ok(Some(item)) = view::item(live.store.conn(), &from_conv.0, &message.0, &own) else { return err(&self.ev, Some(id), ErrorKind::NotFound, "message") };
                if item.deleted || item.text.is_empty() {
                    return err(&self.ev, Some(id), ErrorKind::NotAllowed, "nothing to forward");
                }
                // a new message: new sent_ms, parents of the target conversation, no reference
                let _ = match item.preview.and_then(|p| view::preview_payload(&item.text, &p)) {
                    Some(p) => live.send_obj(&peer, ctype::TEXT_PREVIEW, p, now, rng),
                    None => live.send_obj(&peer, ctype::TEXT, item.text.into_bytes(), now, rng),
                };
            }
            Command::MarkRead { conv, up_to } => {
                let Some(peer) = live.peer_of(&conv.0) else { return err(&self.ev, Some(id), ErrorKind::NotFound, "conversation") };
                let ids = live.unread_up_to(&conv.0, &up_to.0);
                if ids.is_empty() {
                    return;
                }
                live.read_here.push((conv.0, ids.clone(), now));
                // §4.1: to the own other devices always, to the contact only with receipts on
                if live.read_receipts {
                    for chunk in ids.chunks(50) {
                        live.send_obj(&peer, ctype::READ, ids_payload(chunk), now, rng);
                    }
                } else {
                    // over a direct link to each own device, once there is one: a bundle that leaves
                    // at the moment of reading is a hint to the neighbour who carries it, and that
                    // may be the contact (the stand-in, 7970252755)
                    live.own_read(now);
                }
                // the reading and what tells the others of it, in one transaction: a stop between
                // the two would lose the report for good. At once, so that the next command finds
                // the messages read
                self.commit_and_release();
            }
            Command::SetTyping { conv, on } => {
                let Some(peer) = live.peer_of(&conv.0) else { return };
                // follows the read-receipt setting; rate limited (Q6)
                if !live.read_receipts {
                    return;
                }
                if on && live.typing_sent.get(&peer).is_some_and(|t| now < t + TYPING_RESEND.as_millis() as u64) {
                    return;
                }
                if on {
                    live.typing_sent.insert(peer, now);
                } else {
                    live.typing_sent.remove(&peer);
                }
                live.send_typing(&peer, on, now, rng);
            }
            Command::SetDisappearing { conv, seconds } => {
                let Some(peer) = live.peer_of(&conv.0) else { return err(&self.ev, Some(id), ErrorKind::NotFound, "conversation") };
                if seconds != 0 && !(3600..=2_419_200).contains(&seconds) {
                    return err(&self.ev, Some(id), ErrorKind::Invalid, "timer");
                }
                live.send_obj(&peer, ctype::DISAPPEARING, seconds.to_be_bytes().to_vec(), now, rng);
                // M5a §4.1: the timer and its op for the other own devices, in one transaction
                if let Err(e) = hp_identity::syncstore::set_disappearing_with_op(&mut live.store, &conv.0, &peer, seconds, now) {
                    err(&self.ev, Some(id), ErrorKind::Storage, &format!("{e:?}"));
                }
            }
            // M5a §4.1: the setting and its op for the other own devices, in one transaction; the
            // account's name is the account row's (opkinds), and the `display_name` row is kept
            Command::SetSetting(s) => {
                use hp_wire::devrecord::{Setting as W, UserText};
                let w = match s {
                    api::Setting::ReadReceipts(b) => {
                        live.read_receipts = b;
                        W::ReadReceipts(b)
                    }
                    api::Setting::LinkPreviews(b) => {
                        live.link_previews = b;
                        W::LinkPreviews(b)
                    }
                    api::Setting::DisappearDefault(s) => W::DisappearDefault(s),
                    api::Setting::DisplayName(n) => {
                        let _ = live.store.transaction(|tx, _| Ok(tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('display_name', ?1)", [n.as_bytes()])?));
                        W::DisplayName(UserText(n.into_bytes()))
                    }
                };
                match hp_identity::syncstore::set_setting_with_op(&mut live.store, w, now) {
                    Ok(()) => live.reload_settings(),
                    Err(e) => err(&self.ev, Some(id), ErrorKind::Invalid, &format!("{e:?}")),
                }
            }
            Command::ListConversations => {
                let _ = self.ev.send(Event::Conversations(live.conversations()));
            }
            Command::Stats => {
                let outbox: i64 = live.store.conn().query_row("SELECT count(*) FROM outbox", [], |r| r.get(0)).unwrap_or(0);
                let _ = self.ev.send(Event::Stats { outbox: outbox as u32, built: live.stats_built, flow_sent: live.stats_flow, commits: self.crash_n[0], busy_us: self.busy_us, own_off_anchor: live.own_off_anchor, unreadable_rows: live.dev.unreadable_rows });
            }
            Command::LoadMessages { conv, limit } => {
                let items = live.messages(&conv.0, limit);
                let _ = self.ev.send(Event::Messages { conv, items });
            }
            _ => err(&self.ev, Some(id), ErrorKind::NotYet, "not in M3"),
        }
        if keys_changed {
            self.after_key_rotation();
        }
    }

    /// M4 §6.4: after the own address key set rotated, the contacts' view, the router's extra
    /// tags (the previous set's tags during `AKS_OLD_LISTEN`) and presence (the new `addr_key`)
    /// follow.
    fn after_key_rotation(&mut self) {
        self.refresh_contacts();
        self.refresh_extra_tags();
        self.net_sync();
    }

    // ---------------------------------------------------------------------------- commit

    /// One transaction for everything of this iteration (§5.2), then the release: frames to links,
    /// own bundles to the router, acks, API events; then identity work and bundle building.
    /// Tests only (`SimCpu`): the engine thread's work since the iteration started (or since the
    /// last call), stretched as on a slower device: it sleeps the difference. It is called before
    /// anything leaves the engine (frames, effects), so that they leave when they would on that
    /// device; before M4 §15.16 the whole iteration was stretched after its frames and events had
    /// gone. No minting runs on this thread any more (M4 §6.3: the first request is built off it
    /// too); the threads that mint stretch their own time by the minting factor.
    fn sim_catch_up(&mut self) {
        let (Some(c), Some(t0)) = (self.cfg.sim_cpu, self.sim_t0) else { return };
        let work = t0.elapsed().saturating_sub(self.sim_slept);
        let new = work.saturating_sub(self.sim_done);
        self.sim_done = work;
        let extra = new.mul_f64((c.slowdown - 1.0).max(0.0));
        if !extra.is_zero() {
            let t = std::time::Instant::now();
            std::thread::sleep(extra);
            self.sim_slept += t.elapsed();
        }
    }

    /// ONE transaction on the relay DB with the router's store changes (M3 spec §5.2), then the
    /// frames. In this order: what a neighbour has seen of a bundle, a stop must not make undone.
    /// Otherwise an author would come back with copies it gave away, or a relay would and the author
    /// not, and that tells them apart (HLD §9). If the transaction fails, the frames wait for the next
    /// one. `false`: the engine stopped here (a crash point).
    fn store_and_flush(&mut self, now: u64) -> bool {
        if self.live.as_ref().is_some_and(|l| l.router_has_changes()) {
            if self.crash_here(1) {
                return false;
            }
            if let Some(live) = self.live.as_mut() {
                let was_behind = live.relay_behind;
                if let Err(e) = live.persist_relay(now) {
                    // told once, not at each new try
                    if !was_behind {
                        err(&self.ev, None, ErrorKind::Storage, &format!("relay commit: {e:?}"));
                    }
                    return true;
                }
            }
        }
        if let Some(live) = self.live.as_mut() {
            // also when what could not be written is gone by itself (its ack came): nothing waits
            live.relay_behind = false;
            live.flush_frames(self.links.as_ref(), now);
        }
        true
    }

    fn commit_and_release(&mut self) {
        let now = self.now();
        self.pair_step(now);
        // M4 §15.15: a link bound to a device that a command, an op or the upkeep of this step
        // dropped is a stranger's from here on, before any frame of the step goes out
        if let Some(live) = self.live.as_mut() {
            live.drop_stale_bindings(now, &mut *self.plat.rng);
        }
        let idle = self.live.as_ref().is_some_and(|live| !live.dirty && live.out.is_empty() && live.arrivals.is_empty() && live.built_rows.is_empty() && live.purged.is_empty() && live.carried.is_empty());
        if idle {
            // M4 §15.18 (stand-in 2026-12-08; provisional for orch): what a router step queued in
            // this iteration goes out now, not at the engine's next 250 ms tick. The router emits
            // frames only when pulled, and an iteration that only fed it link events and frames
            // (a new link's `Hello` and `Interest`, a `Summary` answering the peer's, the bundles
            // they unblock) changed nothing to commit, so it was not pulled: each step of a new
            // link's opening exchange waited up to 250 ms. The router's store changes are
            // committed before the frames leave, as on the full path below.
            if let Some(live) = self.live.as_mut() {
                live.pull_links(&self.lan_links, now, &mut *self.plat.rng);
            }
            self.sim_catch_up();
            self.store_and_flush(now);
            return;
        }
        if self.live.as_ref().is_some_and(|l| l.queued_aks.is_some()) && self.crash_here(3) {
            return;
        }
        let Some(live) = self.live.as_mut() else { return };
        // a new device's session set-ups first (none for a device forgotten since)
        let mut out = std::mem::take(&mut live.link_rows);
        out.retain(|r| matches!((&r.to_account, &r.to_device), (Some(a), Some(d)) if live.dev.active_session(a, d).is_some()));
        let link_rows = out.len();
        let mut sent_manifest = live.queued_manifest.take();
        // R1: a revocation's manifest rows next, kept by a failed commit (none if a newer own
        // manifest replaced theirs meanwhile, none for a device forgotten since)
        let mut rows = std::mem::take(&mut live.manifest_rows);
        if live.aks_held && sent_manifest.is_some() && !manifest_unpublished(&live.store, &live.account.account_id, sent_manifest) {
            rows.clear();
            sent_manifest = None;
        }
        let to_session = |dev: &Device, r: &OutRow| match (&r.to_account, &r.to_device) {
            (Some(a), Some(d)) => dev.active_session(a, d).is_some(),
            _ => true,
        };
        rows.retain(|r| to_session(&live.dev, r));
        out.append(&mut rows);
        let manifest_end = out.len();
        // and the session rule's setups (M5a §2.5 step 6)
        let mut setup_rows = std::mem::take(&mut live.setup_rows);
        setup_rows.retain(|r| to_session(&live.dev, r));
        out.append(&mut setup_rows);
        // these come first in `out`: a commit that fails keeps them, each kind for its own reason
        let kept_rows = out.len();
        out.append(&mut live.out);
        live.address_setups(&mut out, now);
        let arrivals = std::mem::take(&mut live.arrivals);
        let built = std::mem::take(&mut live.built_rows);
        let purged = std::mem::take(&mut live.purged);
        // while their rows are here: which setups to own devices have arrived (`own_setups`)
        for object in crate::forward::setups_acked(&live.store, &live.account.account_id, KIND_SETUP, &purged, now) {
            live.dev.setup_arrived(&object);
        }
        let carried = std::mem::take(&mut live.carried);
        let (sent_spk, sent_aks) = (live.queued_spk.take(), live.queued_aks.take());
        let sent_asks = account::SetOwed { mailbox_asks: live.queued_asks.take(), ..Default::default() };
        let sent_link_setup = std::mem::take(&mut live.queued_link_setup);
        let sync_sent = live.repair.take_sent();
        let aks_sent = live.repair.take_aks_sent();
        let fwd_sent = std::mem::take(&mut live.fwd_sent);
        let (id_got, id_shown) = (std::mem::take(&mut live.id_got), std::mem::take(&mut live.id_shown));
        let again_sent = std::mem::take(&mut live.again_sent);
        // if this commit fails, its messages are stored and sent nowhere, so they do not wait either
        let waits = std::mem::take(&mut live.waits);
        let id_sent = std::mem::take(&mut live.id_sent);
        let mut id_missed = std::mem::take(&mut live.id_missed);
        id_missed.retain(|(a, d, ..)| live.identity_goes_to(a, d));
        let own_reads = std::mem::take(&mut live.own_reads);
        // if this commit fails, they stay unread: the `READ` that names them goes nowhere either
        let read_here = std::mem::take(&mut live.read_here);
        let offers_sent = std::mem::take(&mut live.offers_sent);
        // released only once the commit has stored the session state they were sealed with
        let sync_frames = std::mem::take(&mut live.sync_frames);
        let mut fx: Vec<Effect> = std::mem::take(&mut live.extra_fx);
        let own = live.account.account_id;
        let own_device = live.account.device.device_id;
        let rr = live.read_receipts;
        // graph positions: an arrival can land before messages stored earlier (out-of-order
        // delivery), so every position from the first arrival's on is rewritten
        type Repos = Vec<([u8; 16], Vec<(i64, [u8; 8])>)>;
        let mut repos: Repos = Vec::new();
        // where a message is here that comes after one that came: from which position on
        let mut late: BTreeMap<[u8; 16], i64> = BTreeMap::new();
        for (conv, ids) in std::mem::take(&mut live.reorder) {
            let Some(g) = live.dev.graphs.get(&conv) else { continue };
            let order = g.order();
            // from the first index where the order changed: an arrival can also move a message that
            // was placed early (its parent was missing), which shifts everything after its old slot
            let _ = &ids;
            let first = first_changed(live.last_order.get(&conv).map(|v| v.as_slice()), &order);
            live.last_order.insert(conv, order.clone());
            let c = conv_of(&conv);
            let came: BTreeSet<[u8; 8]> = arrivals.iter().filter(|a| a.conv == c).map(|a| a.id).collect();
            if !order.iter().rev().take(came.len()).all(|id| came.contains(id)) {
                late.insert(c, first as i64);
            }
            repos.push((c, order.into_iter().enumerate().skip(first).map(|(i, id)| (i as i64, id)).collect()));
        }
        let mut gone_rows: Vec<i64> = Vec::new();
        let pair_changes = std::mem::take(&mut live.pair_changes);
        let mut pair_gone = false;
        let r = sstore::commit_rows(&mut live.store, &mut live.dev, &out, now, &mut *self.plat.rng, |tx| {
            for (conv, ids, at) in &read_here {
                view::read_messages(tx, conv, &own, ids, *at as i64)?;
            }
            for a in &arrivals {
                let v = view::Arrival { conv: a.conv, id: a.id, sender: a.sender, own_account: own, content: &a.content, graph_pos: a.graph_pos, now_ms: now, read_receipts: rr };
                fx.extend(view::arrive(tx, &v)?);
            }
            for (c, ids) in &repos {
                let mut moved = 0;
                for (pos, id) in ids {
                    moved += tx.execute("UPDATE message SET graph_pos = ?1 WHERE conv_id = ?2 AND message_id = ?3 AND graph_pos != ?1", params![pos, &c[..], &id[..]])?;
                }
                if moved > 0 {
                    trace(format_args!("graph positions: {moved} of {} from index {} rewritten", ids.len(), ids.first().map(|x| x.0).unwrap_or(-1)));
                }
            }
            // by the graph's order, so after its positions are written
            let came: Vec<view::Arrival<'_>> =
                arrivals.iter().map(|a| view::Arrival { conv: a.conv, id: a.id, sender: a.sender, own_account: own, content: &a.content, graph_pos: a.graph_pos, now_ms: now, read_receipts: rr }).collect();
            fx.extend(view::settle(tx, &came, &own_device, &late)?);
            for (peer, at, ids) in &own_reads {
                fx.extend(view::read_elsewhere(tx, &conv_of(peer), &own, ids, *at, now)?);
            }
            for (row, b, _) in &built {
                // a row deleted while its bundle was built (its device was dropped) stays gone,
                // and its bundle is not released; nor is it another row's (a row's number is never
                // given twice, `main_v8.sql`; the envelope says so by itself)
                let stored = match b.payload() {
                    hp_wire::Payload::Sealed(env) => tx.execute("UPDATE outbox SET bundle = ?1, bundle_id = ?2 WHERE out_id = ?3 AND envelope = ?4", params![b.encode().to_vec(), &b.bundle_id()[..], row, &env[..]])?,
                    _ => 0,
                };
                if stored == 0 {
                    gone_rows.push(*row);
                }
            }
            for bid in &purged {
                // M5a §4.5: a routing ack, read before its rows go
                crate::forward::purged(tx, bid, now)?;
                tx.execute("DELETE FROM outbox WHERE bundle_id = ?1", [&bid[..]])?;
            }
            for bid in &carried {
                let m: Option<(Vec<u8>, Vec<u8>)> = tx
                    .query_row("SELECT conv_id, message_id FROM outbox WHERE bundle_id = ?1 AND message_id IS NOT NULL", [&bid[..]], |r| Ok((r.get(0)?, r.get(1)?)))
                    .optional()?;
                if let Some((c, i)) = m
                    && tx.execute("UPDATE message SET delivery = 1 WHERE conv_id = ?1 AND message_id = ?2 AND delivery < 1", params![&c, &i])? > 0
                    && let (Ok(conv), Ok(id)) = (c.as_slice().try_into(), i.as_slice().try_into())
                {
                    fx.push(Effect::State { conv, id, state: api::Delivery::Carried });
                }
            }
            fx.extend(view::expire(tx, now)?);
            // the rotated keys' notices are in the outbox now: the upkeep stops sending them
            account::clear_unsent(tx, sent_spk, sent_aks)?;
            account::clear_owed(tx, &sent_asks)?;
            // so is the publish of a new own manifest
            account::clear_published(tx, sent_manifest)?;
            // and a new device's session set-ups
            account::clear_link_setup(tx, sent_link_setup)?;
            // and the waiting sync ops that left (M5a §4.4)
            crate::repair::Repair::clear(tx, &sync_sent)?;
            for (d, at, on_link) in &aks_sent {
                hp_identity::aks_lag::mark_sent(tx, d, *at, *on_link)?;
            }
            // and the forwards and re-sends that left (M5a §4.5)
            crate::forward::clear(tx, &fwd_sent)?;
            // the own manifest, prekey record and address key set, until contacts have them
            // (M1a §5.4): what went now, what arrived, and who is there
            crate::idsent::sent(tx, &own, &out)?;
            crate::idsent::shown(tx, &id_shown)?;
            crate::idsent::received(tx, &id_got)?;
            hp_identity::own_again::clear(tx, &again_sent)?;
            // and what a device without a session is still to get
            crate::forward::queue(tx, &waits, now)?;
            crate::forward::mark_identity(tx, &id_sent, &id_missed)?;
            crate::forward::offered(tx, &offers_sent, now)?;
            // and the pair keys their messages carry (M5a §4.6)
            pair_gone = hp_identity::pair::commit(tx, &pair_changes)?;
            let _ = own;
            Ok(())
        });
        live.dirty = false;
        live.pair_reload |= !pair_changes.is_empty();
        if pair_gone && r.is_ok() {
            live.store.note_key_deletion();
        }
        live.repair.committed();
        // before anything can return: what the store now holds, whether or not the commit went
        live.take_bodies(&fx);
        if let Err(e) = r {
            // the lists on a live link go with the session state they were sealed with
            live.repair.lists_released(false);
            // backup pieces wait again (M5a §6.1): what they were sealed with is not stored
            live.backups.committed(false);
            // sent again or not, these devices missed them
            live.id_missed = id_missed;
            // what an own device read is not said twice: the next commit writes it
            live.own_reads = own_reads;
            // these bundles are over: the next commit deletes their rows
            live.purged = purged;
            // nor did any frame leave
            live.read_sent.clear();
            // the mark says whether they were written: a checkpoint can fail after the commit
            let keep_setups = sent_link_setup && account::link_setup_pending(&live.store).unwrap_or(true);
            // R1 (Stand-in, orch): the manifest's rows wait for the retry, sealed once
            let keep_manifest = live.aks_held && manifest_unpublished(&live.store, &own, sent_manifest);
            out.truncate(kept_rows);
            let setups = out.split_off(manifest_end.min(out.len()));
            if setups.first().is_some_and(|r| !in_outbox(&live.store, &r.envelope)) {
                live.setup_rows = setups;
            }
            let manifest_rows = out.split_off(link_rows.min(out.len()));
            if keep_setups {
                // the next commit (the next tick's, at the latest) writes the set-ups with their
                // sessions
                live.link_rows = out;
                live.queued_link_setup = true;
            }
            if keep_manifest {
                live.manifest_rows = manifest_rows;
                live.queued_manifest = sent_manifest;
            }
            err(&self.ev, None, ErrorKind::Storage, &format!("commit: {e:?}"));
            // R1 (orch): a revocation's manifest step not committed: its set stays held, nothing
            // of it is sent, the next tick retries; the command is told once that it is pending
            if live.aks_held
                && let Some((cmd @ Some(_), _)) = live.revoke_answer.as_mut()
            {
                err(&self.ev, cmd.take(), ErrorKind::Storage, "the revocation is stored, its manifest not yet queued: the commit is retried");
            }
            return;
        }
        // M5a §3.2, R1: a revocation's manifest has had its commit; its set may go now
        live.aks_held = false;
        if let Some((_, device)) = live.revoke_answer.take() {
            let _ = self.ev.send(Event::DeviceRevoked { device: api::DeviceId(device), root_exposed_if_unlocked: true });
        }
        if self.crash_here(0) {
            return;
        }
        let Some(live) = self.live.as_mut() else { return };
        // release
        live.repair.lists_released(true);
        live.stats_flow += sync_frames.len() as u64;
        live.frames.extend(sync_frames);
        let low = live.backups.committed(true);
        live.stats_flow += low.len() as u64;
        live.low_frames.extend(low);
        for (bundle, ack_secret) in std::mem::take(&mut live.own_after) {
            let outs = live.router.step(RIn::OwnAgain { bundle, ack_secret, kept: None }, now, &mut *self.plat.rng);
            live.handle_router(outs, now, &mut *self.plat.rng);
        }
        if !built.is_empty() {
            trace(format_args!("{} own bundles to the router", built.len()));
        }
        let built: Vec<_> = built.into_iter().filter(|(row, _, _)| !gone_rows.contains(row)).collect();
        for row in &gone_rows {
            live.building_direct.remove(row);
        }
        let nb = built.len();
        for (row, b, direct) in built {
            let ack = live.row_ack(row);
            let planned = live.building_direct.remove(&row);
            if direct.is_empty() {
                let outs = live.router.step(RIn::Own { bundle: b, ack_secret: ack }, now, &mut *self.plat.rng);
                live.handle_router(outs, now, &mut *self.plat.rng);
                continue;
            }
            // each link as planned, or its device's replacement if it went down meanwhile
            let mut links: Vec<u64> = match planned {
                Some(p) => p.iter().map(|(l, key)| direct_link_now(&live.bound, key, *l)).collect(),
                None => direct,
            };
            links.sort_unstable();
            links.dedup();
            live.direct_rows.insert(row, (links.clone(), now));
            for link in links {
                let outs = live.router.step(RIn::OwnDirect { bundle: b.clone(), ack_secret: ack, link }, now, &mut *self.plat.rng);
                live.handle_router(outs, now, &mut *self.plat.rng);
            }
        }
        // diagnostics only: each of these scans every held bundle, so not without tracing
        if nb > 0 && tracing() {
            for l in &self.lan_links {
                trace(format_args!("after own: link queues {:?}, sendable/own {:?}, not sendable: {:?}", live.router.queued(*l), live.router.sendable(*l), live.router.why_not(*l)));
            }
        }
        for (bid, ack) in std::mem::take(&mut live.acks_after) {
            let outs = live.router.step(RIn::AckProduced { bundle_id: bid, ack_secret: Some(ack) }, now, &mut *self.plat.rng);
            live.handle_router(outs, now, &mut *self.plat.rng);
        }
        for (bid, taken) in std::mem::take(&mut live.no_ack_after) {
            let input = match taken {
                Taken::Yes => RIn::AckProduced { bundle_id: bid, ack_secret: None },
                Taken::No => RIn::DecryptFailed { bundle_id: bid },
                Taken::NoRoom => RIn::NoRoom { bundle_id: bid },
            };
            let outs = live.router.step(input, now, &mut *self.plat.rng);
            live.handle_router(outs, now, &mut *self.plat.rng);
        }
        // M1b §6.3: what found no room before and may find some now (the pointer of a chunk has come)
        if live.dev.take_made_room() {
            let dev = &live.dev;
            let again: Vec<([u8; 16], [u8; hp_wire::consts::ENVELOPE_LEN])> = live.router.no_room().into_iter().filter(|(_, e)| dev.room_for(&e[..])).map(|(id, e)| (id, *e)).collect();
            for (bundle_id, envelope) in again {
                // one before it may have taken the place, or completed the content
                if !live.dev.room_for(&envelope) {
                    continue;
                }
                let outs = live.router.step(RIn::GiveAgain { bundle_id }, now, &mut *self.plat.rng);
                live.handle_router(outs, now, &mut *self.plat.rng);
            }
        }
        // tests only: the work so far at the simulated device's speed, before effects and frames go
        self.sim_catch_up();
        let Some(live) = self.live.as_mut() else { return };
        for f in fx {
            live.emit_effect(&f, &self.ev);
        }
        live.pull_links(&self.lan_links, now, &mut *self.plat.rng);
        if !self.store_and_flush(now) {
            return;
        }
        let Some(live) = self.live.as_mut() else { return };
        // identity work (its own transactions), then bundles to build
        live.apply_bindings(now, &mut *self.plat.rng);
        // §15.34: a link that a session-authenticated binding bound to a contact device is that
        // device's link for the internet node too (it no longer waits for a presence lookup)
        for (link, account, device_id) in std::mem::take(&mut live.contact_bound) {
            if let Some(n) = &self.net {
                n.send(hp_net::node::NetCmd::ContactBound { link, account, device_id });
            }
        }
        let ops = std::mem::take(&mut live.identity);
        let mut refresh = false;
        for op in ops {
            refresh |= live.identity_op(op, now, &mut *self.plat.rng, &self.ev);
        }
        // M5a §4.4: the own devices' `SYNC`s heard, the waiting ops, the digests
        refresh |= live.repair_step(now, &mut *self.plat.rng, &self.ev);
        // M5a §5.3: the contacts seen in this iteration (their presence rings, the served owners)
        live.record_sightings(self.plat.power.snapshot().metered, now, &mut *self.plat.rng);
        if refresh {
            self.refresh_contacts();
            self.refresh_extra_tags();
        }
        // M4 §15.15: the devices that the identity work of this step dropped (a manifest, a
        // contact that failed its check, an own other device's op), before anything is built
        if let Some(live) = self.live.as_mut() {
            live.drop_stale_bindings(now, &mut *self.plat.rng);
        }
        self.start_request_builds();
        self.build_pending(now);
        if let Some(live) = self.live.as_ref()
            && (!live.out.is_empty() || live.dirty)
        {
            let _ = self.me.send(EngineInput::Tick);
        }
    }

    /// M5a §3.2, R1: the revoking manifest signed off the engine thread: the revocation's one
    /// transaction (it checks the manifest again, and that the own manifest did not change
    /// meanwhile), then the manifest's sends, in this step; the new address key set's at the next
    /// tick. Nothing was stored before this: a stop while the signature was made leaves no
    /// revocation, and none was reported. A signature that comes back to an account closed or
    /// opened again meanwhile is dropped, its command answered.
    fn revocation_signed(&mut self, id: CommandId, s: RevokeSigned, now: u64) {
        let Some(live) = self.live.as_mut().filter(|l| l.revoking == Some(s.device)) else {
            return err(&self.ev, Some(id), ErrorKind::Busy, "the revocation was abandoned: revoke again");
        };
        live.revoking = None;
        let manifest = match s.result {
            Ok(m) => m,
            Err(RevokeSignError::Auth) => return err(&self.ev, Some(id), ErrorKind::NotAllowed, "user authentication failed"),
            Err(RevokeSignError::Identity(e)) => return revoke_error(&self.ev, id, e),
        };
        live.dirty = true;
        match live.commit_revocation(&s.device, &s.base, &manifest, now, &mut *self.plat.rng) {
            Ok(()) => {
                // answered by the commit that queues the manifest (R1)
                live.revoke_answer = Some((Some(id), s.device));
                // M5a 6c: a history copy to that device ends (`devlink_tick`)
                self.linking.removed.push(s.device);
                self.after_key_rotation();
                let _ = self.me.send(EngineInput::Tick);
            }
            Err(e) => revoke_error(&self.ev, id, e),
        }
    }

    /// M4 §6.3: a first request's work and postage are minted off the engine thread, as a
    /// re-sent one's are, so the engine answers commands while they run (up to 16 s on a slow
    /// phone). The result comes back as `EngineInput::FirstRequestBuilt` and is sent from the
    /// identity work (`IdOp::RequestBuilt`). Under the old-phone model the thread itself takes
    /// the modelled minting time, as `stamp_later` does.
    fn start_request_builds(&mut self) {
        let Some(live) = self.live.as_mut() else { return };
        if live.request_jobs.is_empty() {
            return;
        }
        let jobs = std::mem::take(&mut live.request_jobs);
        let threads = live.mint_threads;
        let sim = self.cfg.sim_cpu;
        for j in jobs {
            let me = self.me.clone();
            let first = live.late.first_postage(1);
            self.rt.spawn_blocking(move || {
                let t = std::time::Instant::now();
                let built = build_request_on(j.kind, j.invite_tag, j.work, j.setup, threads).ok().map(|(req, _)| req);
                if let (Some(c), Some(req)) = (sim, built.as_ref())
                    && let Ok(r) = hp_wire::ContactRequest::decode(req)
                {
                    std::thread::sleep(c.mint_extra(t.elapsed(), r.postage_nonce.saturating_add(1)));
                }
                let _ = me.send(EngineInput::FirstRequestBuilt(j.inviter, j.build, built, first));
            });
        }
    }

    /// M4 §15.15: own bundles sent without postage whose bound link went down, or that were not
    /// acknowledged within `STAMP_LATER_MS`: their postage is minted off the engine thread, in
    /// row order, and they are then routed as any own bundle. They give way to bundles that were
    /// never sent (`LateStamps`).
    fn stamp_later(&mut self, now: u64) {
        let Some(live) = self.live.as_mut() else { return };
        if live.direct_rows.is_empty() {
            return;
        }
        let due: Vec<i64> = live.direct_rows.iter().filter(|(_, (l, at))| direct_row_due(l, *at, &live.bound, &live.lost_bound, now)).map(|(r, _)| *r).collect();
        live.lost_bound.retain(|_, (_, t)| now < *t + REBIND_MS);
        let mut jobs = Vec::new();
        for row in due {
            // the postage of a deleted row's bundle whose number this row has got: after that
            if live.stamping.contains(&row) {
                continue;
            }
            live.direct_rows.remove(&row);
            let stored: Option<Vec<u8>> = live.store.conn().query_row("SELECT bundle FROM outbox WHERE out_id = ?1", [row], |r| r.get(0)).ok().flatten();
            // acknowledged (the row is gone) or stamped already: nothing to do
            let Some(b) = stored.and_then(|v| Bundle::decode(&v).ok()) else { continue };
            if !live.router.is_direct(b.bundle_id()) || !live.stamping.insert(row) {
                continue;
            }
            jobs.push((row, *b.bundle_id()));
        }
        if jobs.is_empty() {
            return;
        }
        trace(format_args!("stamping {} bundles sent without postage", jobs.len()));
        let sim = self.cfg.sim_cpu;
        let threads = sim.map_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()), |c| c.mint_threads.max(1));
        let me = self.me.clone();
        let Some(worker) = live.late.push(jobs, std::time::Instant::now()) else { return };
        self.rt.spawn_blocking(move || {
            for (row, id) in worker {
                let t = std::time::Instant::now();
                let Ok(nonce) = hp_crypto::postage_mint_parallel(&id, POSTAGE_BITS_MSG, threads) else { continue };
                if let Some(c) = sim {
                    std::thread::sleep(c.mint_extra(t.elapsed(), u64::from_be_bytes(nonce).saturating_add(1)));
                }
                if me.send(EngineInput::Stamped(row, id, nonce)).is_err() {
                    return;
                }
            }
        });
    }

    /// Outbox rows without a bundle: compute the address, mint postage off the engine thread.
    fn build_pending(&mut self, now: u64) {
        let Some(live) = self.live.as_mut() else { return };
        type R = (i64, Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>, i64, i64, bool);
        // M1a §5.4: the own identity that goes to a contact's device again (`again`) comes last
        let rows: Vec<R> = {
            // not the rows that wait for an own device behind the own set (`address_of` gives them no
            // tag): there can be a month of them, and this runs in every iteration
            let sql = "SELECT o.out_id, o.envelope, o.to_account, o.to_device, o.tag0, o.ack_secret_sealed, o.expiry_ms, o.created_ms, \
                       EXISTS (SELECT 1 FROM identity_sent s WHERE s.message_id = o.message_id AND s.account_id = o.to_account AND s.sends > 1) AS again \
                       FROM outbox o WHERE o.bundle IS NULL \
                       AND NOT (o.tag0 IS NULL AND o.to_account = ?1 AND o.to_device IN (SELECT device_id FROM own_aks_lag)) ORDER BY again, o.out_id";
            let Ok(mut st) = live.store.conn().prepare_cached(sql) else { return };
            st.query_map([&live.account.account_id[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?))).map(|it| it.flatten().collect()).unwrap_or_default()
        };
        // one bundle of it at a time, and only while nothing else is built or waits for postage. The
        // next one comes with the commit that stores this one
        let mut free = live.building.is_empty() && live.stamping.is_empty() && live.late.idle();
        let mut jobs = Vec::new();
        let mut bindings = std::collections::BTreeSet::new();
        for (row, env, to_acc, to_dev, tag0, ack, expiry, created, again) in rows {
            if live.building.contains(&row) {
                continue;
            }
            free &= jobs.is_empty();
            if again && !free {
                break;
            }
            let Ok(env) = <[u8; ENVELOPE_LEN]>::try_from(env.as_slice()) else { continue };
            let to_acc_id = to_acc.as_deref().and_then(|a| <[u8; 32]>::try_from(a).ok());
            let addressed = tag0.is_none();
            let tag0 = match tag0.and_then(|t| <[u8; 8]>::try_from(t.as_slice()).ok()) {
                Some(t) => Some(t),
                None => to_acc.as_deref().and_then(|a| <[u8; 32]>::try_from(a).ok()).and_then(|a| live.address(&a, to_dev.as_deref().and_then(|d| <[u8; 16]>::try_from(d).ok()), now)),
            };
            let Some(tag0) = tag0 else { continue };
            let ack = ack.and_then(|s| live.store.sealer().open("outbox", "ack_secret_sealed", &h16(&env), &s).ok()).and_then(|v| <[u8; 16]>::try_from(v.expose_secret()).ok());
            // M5a §5.3 (HLD §8.4): a bundle to an account, of the usual lifetime, carries up to 3
            // of its mailbox tags in slots 1 to 3 and the mailbox lifetime, less the expiry jitter
            // (rule 5). A row of a shorter lifetime, or addressed to a stored tag, carries none;
            // nor does any row carry a tag of a mailbox key that this account serves.
            let created_ms = created.max(0) as u64;
            let (expiry, usual) = row_expiry(expiry, created_ms);
            let mbox = match to_acc_id {
                Some(a) if addressed && usual => account::current_aks(&live.store, &a)
                    .ok()
                    .flatten()
                    .map(|set| crate::duty::mailbox_tags(&crate::duty::not_served(&live.store, set.mbox_keys), now, &mut *self.plat.rng))
                    .unwrap_or_default(),
                _ => Vec::new(),
            };
            // §5.3 rule 5: every bundle's, not only that of one with mailbox tags, so it doesn't show
            // when the bundle was made. Two copies of an envelope showed the time between them
            let end = if mbox.is_empty() { expiry } else { created_ms.saturating_add(BUNDLE_MAX_LIFETIME_MAILBOX.as_millis() as u64) };
            let expiry = hp_route::drawn_expiry_ms(end, end.saturating_sub(created_ms), &mut *self.plat.rng);
            // M4 §15.15: to a contact with a bound link, without postage, on that link only (the
            // link bindings themselves are always stamped)
            let stamp = live.must_stamp.remove(&h16(&env));
            if stamp {
                bindings.insert(row);
            }
            // the contact, for a row that may go without postage (link bindings and fragments
            // never do, also when the link gets bound while they wait for their mint), and the
            // links it goes on: its device's own bound link, or each listed device's for a chunk
            // to the account tag (issue #1, 7808489675)
            let acc = if stamp || is_fragment(&env) { None } else { to_acc.as_deref().and_then(|a| <[u8; 32]>::try_from(a).ok()) };
            let to_dev = to_dev.as_deref().and_then(|d| <[u8; 16]>::try_from(d).ok());
            let me = live.account.device.device_id;
            let direct: Vec<(u64, DevKey)> = match acc {
                Some(a) => {
                    let listed: Vec<[u8; 16]> = live.dev.known.iter().filter(|k| k.account == a && k.device_id != me).map(|k| k.device_id).collect();
                    direct_links_for(&live.bound, &live.lost_bound, &a, to_dev, &listed, now)
                        .into_iter()
                        .filter_map(|l| live.bound.get(&l).copied().or_else(|| live.lost_bound.get(&l).map(|(k, _)| *k)).map(|k| (l, k)))
                        .collect()
                }
                None => Vec::new(),
            };
            if !direct.is_empty() {
                live.building_direct.insert(row, direct.clone());
            }
            let direct: Vec<u64> = direct.into_iter().map(|(l, _)| l).collect();
            // the devices that each need a bound link for the row to still go without postage (the
            // stall fix): the row's own, or for a chunk every listed one of the account
            let keys: Vec<DevKey> = match (acc, to_dev) {
                (Some(a), Some(d)) => vec![(a, d)],
                (Some(a), None) => live.dev.known.iter().filter(|k| k.account == a && k.device_id != me).map(|k| (a, k.device_id)).collect(),
                (None, _) => Vec::new(),
            };
            live.building.insert(row);
            jobs.push((row, env, tag0, mbox, ack, expiry, direct, keys));
        }
        // a request's fragments are in `jobs` once the step that queued them has committed: until
        // then its own postage counts as still being minted
        let _request = (live.out.is_empty() && live.identity.is_empty()).then(|| std::mem::take(&mut live.request_first));
        if jobs.is_empty() {
            return;
        }
        trace(format_args!("building {} bundles", jobs.len()));
        // M4 §15.16: bundles without postage before the other stamped ones (they take no
        // minting), each class in outbox order. A joiner's identity (41 bundles on its bound link)
        // had waited behind the minting of its link-binding answer, built in the same burst.
        // M4c A6 (stand-in, 2026-12-11; the owner's decision while orch is away): the link
        // bindings go first of all. The peer takes bundles without postage on a link it has not
        // bound for a short wait only (`PARK_MAX`, `PARK_MS` in `hp-route`), and the binding is
        // what binds it. At suite 0x02 a joiner's identity is 69 bundles: sent ahead of the answer
        // they filled the inviter's token bucket and its wait, the answer arrived 3-4 s later, and
        // the bundles that could not wait came only with their stamp, 20 s on (25-29 s first
        // contacts). The cost is the binding's one mint before the identity goes. Only the order
        // changes: every bundle is checked, and stamped or not, as before.
        jobs.sort_by_key(|j| (!bindings.contains(&j.0), j.6.is_empty()));
        // postage is CPU-bound (about 0.3 s per bundle on one core at 22 bits, and random: a
        // geometric number of tries). M4 latency pass (stand-in 2026-12-03; provisional for orch):
        // the burst is minted in outbox order with every core on one bundle at a time, each bundle
        // going to the router as soon as it is done. One task per bundle (before) waited for the
        // unluckiest bundle of the burst: 13 request fragments took 1.1 s on 24 cores, the work of
        // 0.16 s. A later burst gets its own task, so an ack is not queued behind a long burst.
        let sim = self.cfg.sim_cpu;
        let threads = sim.map_or_else(|| std::thread::available_parallelism().map_or(1, |n| n.get()), |c| c.mint_threads.max(1));
        let me = self.me.clone();
        let share = live.bound_share.clone();
        let mut first = live.late.first_postage(jobs.len());
        self.rt.spawn_blocking(move || {
            let mut rng = hp_link::rng::OsRng;
            // M4c speed-up g+j (the stand-in's plan, 2026-12-12; the owner's acceptance): every
            // bundle of the burst is built first, without its postage (a bundle id does not cover
            // the nonce), so each mint knows the next bundle to be stamped and the mint helper
            // (the GPU) starts on it while the CPU finishes this one. A first contact's 24 request
            // fragments are one such burst. Each nonce is still `postage_mint`'s, checked with the
            // `blake3` crate; nothing is minted before the outbox row exists; the burst's helper
            // stream ends when the burst is dropped at the end of this task.
            let mut jobs: Vec<_> = jobs.into_iter().map(|(row, env, tag0, mbox, ack, expiry, direct, keys)| (row, outbound::unstamped_with(&env, tag0, &mbox, ack.as_ref(), expiry, &mut rng), direct, keys)).collect();
            let bound_now = |keys: &[DevKey]| share.lock().map(|m| links_to_all(&m, keys)).unwrap_or_default();
            let mut burst = hp_crypto::PostageBurst::new(POSTAGE_BITS_MSG, threads).ok();
            for k in 0..jobs.len() {
                let (row, b, mut direct) = (jobs[k].0, jobs[k].1.take(), std::mem::take(&mut jobs[k].2));
                // M4 §15.16 (the stall fix): a contact device that got a bound link while this job
                // minted the bundles before this one gets this one without postage, on that link;
                // a chunk goes so once every listed device of the account has a bound link
                if direct.is_empty() {
                    direct = bound_now(&jobs[k].3);
                    if !direct.is_empty() {
                        trace(format_args!("a bundle to be minted goes without postage: its contact has a bound link now"));
                    }
                }
                let t = std::time::Instant::now();
                let out: Vec<(i64, Bundle, Vec<u64>)> = b
                    .and_then(|mut b| {
                        let n = match (direct.is_empty(), burst.as_mut()) {
                            (true, Some(burst)) => {
                                // the next bundle to be stamped, as far as known now (one that
                                // goes without postage after all only costs the helper's start)
                                let next = jobs[k + 1..].iter().find(|j| j.1.is_some() && j.2.is_empty() && bound_now(&j.3).is_empty()).and_then(|j| j.1.as_ref()).map(|b| *b.bundle_id());
                                burst.mint(b.bundle_id(), next.as_ref())
                            }
                            (true, None) => hp_crypto::postage_mint_parallel(b.bundle_id(), POSTAGE_BITS_MSG, threads).ok()?,
                            (false, _) => hp_crypto::postage_mint_parallel(b.bundle_id(), 0, threads).ok()?,
                        };
                        b.set_postage_nonce(n);
                        Some(b)
                    })
                    .map(|b| (row, b, direct.clone()))
                    .into_iter()
                    .collect();
                // tests only: minting as on the modelled device, a bundle without postage at its
                // CPU's speed
                if let Some(c) = sim {
                    let spent = t.elapsed();
                    let extra = match (direct.is_empty(), out.first()) {
                        (true, Some((_, b, _))) => c.mint_extra(spent, u64::from_be_bytes(*b.postage_nonce()).saturating_add(1)),
                        _ => spent.mul_f64((c.slowdown - 1.0).max(0.0)),
                    };
                    std::thread::sleep(extra);
                }
                first.one_done();
                if me.send(EngineInput::Built(out)).is_err() {
                    return;
                }
            }
        });
    }
}

/// A link binding received in a session (M4 §15.15): the contact, its device (both from the
/// session that opened it), its kind (1: from a link's accepting end), the value, and the link the
/// bundle came on.
type BindingIn = ([u8; 32], [u8; 16], bool, [u8; 16], Option<u64>);

/// M4 §15.15: what binds an internet link, from its secret, which only its two ends have: for each
/// end a key, `derive_key(ROUTE_LINK_BINDING, link_secret ‖ kind)`, the kind being that end's role
/// (0 for the end that dialed, 1 for the end that accepted). A device's binding value is
/// `keyed_hash(key, account_id ‖ device_id)[..16]` with its own end's key and its own ids, and only
/// the other end's binds the link. So a value is worth something only from the device that made it:
/// one that comes back to the end that sent it proves nothing, nor does one that a contact of both
/// ends got from one and passes on to the other as its own.
struct BindValues {
    dialed: bool,
    own: SecretBytes<32>,
    other: SecretBytes<32>,
}

impl BindValues {
    fn of(link_secret: &[u8; 32], dialed: bool) -> Self {
        let key = |accepted: bool| {
            let mut m = zeroize::Zeroizing::new([0u8; 33]);
            m[..32].copy_from_slice(link_secret);
            m[32] = u8::from(accepted);
            hp_crypto::derive_key::<32>(&hp_crypto::labels::ROUTE_LINK_BINDING, &m[..])
        };
        Self { dialed, own: key(!dialed), other: key(dialed) }
    }

    fn value(key: &SecretBytes<32>, (account, device): &DevKey) -> [u8; 16] {
        let h = hp_crypto::keyed_hash(key, &[&account[..], &device[..]].concat());
        let mut v = [0u8; 16];
        v.copy_from_slice(&h[..16]);
        v
    }

    /// The payload of this end's `LINK_BINDING`, sent by device `me`: its kind and value.
    fn payload(&self, me: &DevKey) -> Vec<u8> {
        [&[u8::from(!self.dialed)][..], &Self::value(&self.own, me)[..]].concat()
    }
}

/// M4 §15.15, §15.34: the link whose other end's binding value `value` is, if that end is device
/// `from`, whose session brought it (`accepted`: its kind is 1), compared in constant time. Only the
/// link's two ends can compute that value, so a forged or unknown value matches none; nor does one
/// of this device's own that was sent back, nor another device's that `from` passes on.
fn binding_link(link_bind: &HashMap<u64, BindValues>, accepted: bool, value: &[u8; 16], from: &DevKey) -> Option<u64> {
    link_bind.iter().find(|(_, v)| v.dialed == accepted && bool::from(BindValues::value(&v.other, from).ct_eq(value))).map(|(l, _)| *l)
}

/// M4 §15.15: the tier-5 hint from the settings table: `account (32) ‖ device (16) ‖ until_ms
/// (8, big-endian)` per contact device.
fn load_relay_hint(store: &Store) -> RelayHints {
    let v: Vec<u8> = store.conn().query_row("SELECT value FROM settings WHERE key = 'relay_hint'", [], |r| r.get(0)).unwrap_or_default();
    decode_relay_hint(&v)
}

/// The tier-5 hints, one row per contact device.
type RelayHints = BTreeMap<([u8; 32], [u8; 16]), u64>;

/// M4 §15.15: one report of a link to a contact device. A relayed link sets its hint until
/// `now + RELAY_HINT_MS`, a direct one clears it, and lapsed hints are dropped. Returns whether the
/// set of hinted devices changed, and whether the rows changed (to be written back).
fn apply_relay_hint(h: &mut RelayHints, key: ([u8; 32], [u8; 16]), relayed: bool, now: u64) -> (bool, bool) {
    // every row counts, lapsed or not, so a lapse also updates `hp-net`'s set
    let before: BTreeSet<([u8; 32], [u8; 16])> = h.keys().copied().collect();
    let n = h.len();
    h.retain(|_, u| *u > now);
    let mut dirty = h.len() != n;
    if relayed {
        h.insert(key, now + RELAY_HINT_MS);
        dirty = true;
    } else if h.remove(&key).is_some() {
        dirty = true;
    }
    (before != h.keys().copied().collect::<BTreeSet<_>>(), dirty)
}

fn encode_relay_hint(h: &RelayHints) -> Vec<u8> {
    let mut v = Vec::with_capacity(h.len() * 56);
    for ((a, d), u) in h {
        v.extend_from_slice(a);
        v.extend_from_slice(d);
        v.extend_from_slice(&u.to_be_bytes());
    }
    v
}

/// Rows of 56 bytes; a partial last row (a damaged value) is ignored.
fn decode_relay_hint(v: &[u8]) -> RelayHints {
    let (rows, _) = v.as_chunks::<56>();
    rows.iter()
        .filter_map(|c| {
            let a = <[u8; 32]>::try_from(c.get(..32)?).ok()?;
            let d = <[u8; 16]>::try_from(c.get(32..48)?).ok()?;
            let u = u64::from_be_bytes(<[u8; 8]>::try_from(c.get(48..56)?).ok()?);
            Some(((a, d), u))
        })
        .collect()
}

fn setting_bool(store: &Store, key: &str, default: bool) -> bool {
    store.conn().query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| r.get::<_, Vec<u8>>(0)).ok().and_then(|v| v.first().copied()).map(|b| b != 0).unwrap_or(default)
}

/// M4 §6.2 (inviter): what the internet node caches on the anchors, `(invite_tag, sealed bundle,
/// reusable)`, for every invite listened on. An expired reusable link still drained (its tag
/// listened on while a join through it is under way, `account::invite_tick`) has no bundle
/// left: its entry is empty, so the node neither caches nor hands out a bundle for it, but keeps
/// its tag (a relay keeps it registered) and sends no `DropBundle` yet, which would make the
/// anchor purge what it holds on the tag, the joiner's identity included. That goes when the
/// entry leaves the list, at the end of the drain (reviewer, upkeep B3).
fn invite_cache(store: &Store) -> Vec<([u8; 8], Vec<u8>, bool)> {
    let mut cache = Vec::new();
    for (id, t, _, _) in account::open_invites(store).unwrap_or_default() {
        let kind: i64 = store.conn().query_row("SELECT kind FROM invite WHERE invite_id = ?1", [id], |r| r.get(0)).unwrap_or(1);
        if let Ok(s) = account::invite_bundle_sealed(store, id) {
            cache.push((t, s, kind != 1));
        }
    }
    cache
}

/// M4 §6.2, address privacy: the tags a publicly reachable inviter shows only to its own anchors:
/// every listened reusable invite's tag, a drained expired one's too, and the LAN tag its own
/// bundle fragments travel on (M3 V8; an expired link has none). A reusable invite's bundle never
/// leaves the inviter except to its anchors (acceptance item 4; orch, 2026-12-09).
fn private_invite_tags(store: &Store) -> Vec<[u8; 8]> {
    let mut v: Vec<[u8; 8]> = Vec::new();
    for (id, t, lan, _) in account::open_invites(store).unwrap_or_default() {
        let kind: i64 = store.conn().query_row("SELECT kind FROM invite WHERE invite_id = ?1", [id], |r| r.get(0)).unwrap_or(1);
        if kind == 2 {
            v.push(t);
            v.extend(lan);
        }
    }
    v
}

/// How long a done join keeps listening on its reply tag at most, from the join's start: the
/// inviter's `contact_route` to this device's reply tag lasts 7 days.
const REPLY_TAG_AFTER_JOIN_MS: u64 = 7 * 86_400_000;

/// A `joining` row as `listened_joins` returns it: `(link_sealed, reply_tag, state)`.
type JoinRow = (Vec<u8>, Vec<u8>, i64);

/// The joins whose tags this device listens for, as `JoinRow`s: every join
/// under way (state < 4), and a done one (state 4) whose inviter's manifest or prekey has not
/// arrived yet, for at most `REPLY_TAG_AFTER_JOIN_MS` after the join began. The inviter builds its
/// identity bundles (manifest, prekey, address key set) for the reply tag, before it knows this
/// device's address key set, and the address key set completes the join. A relay that mixes
/// delivers them in any order, so a joiner that stopped listening at state 4 lost the manifest
/// fragments still at the relay, and never had a device of its contact to reach (M4 latency
/// pass, stand-in 2026-12-03, spec §15.14; provisional for orch).
fn listened_joins(conn: &hp_store::sql::Connection, now_ms: u64) -> Option<Vec<JoinRow>> {
    let since = now_ms.saturating_sub(REPLY_TAG_AFTER_JOIN_MS) as i64;
    let mut st = conn
        .prepare(
            "SELECT link_sealed, reply_tag, state FROM joining j WHERE state < 4 OR (state = 4 AND created_ms >= ?1 AND (\
             NOT EXISTS (SELECT 1 FROM manifest m WHERE m.account_id = j.inviter_account) OR \
             NOT EXISTS (SELECT 1 FROM prekey p WHERE p.account_id = j.inviter_account)))",
        )
        .ok()?;
    Some(st.query_map([since], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|it| it.flatten().collect()).unwrap_or_default())
}

fn open_link(store: &Store, sealed: &[u8]) -> Option<Invite> {
    // the row key is the inviter account, which the caller does not pass: try the stored rows
    let rows: Vec<Vec<u8>> = {
        let mut st = store.conn().prepare("SELECT inviter_account FROM joining WHERE link_sealed = ?1").ok()?;
        st.query_map([sealed], |r| r.get(0)).ok()?.flatten().collect()
    };
    let acc = rows.first()?;
    let text = store.sealer().open("joining", "link_sealed", acc, sealed).ok()?;
    Invite::from_link(std::str::from_utf8(text.expose_secret()).ok()?).ok()
}

/// M5a §3.2: the devices a newer manifest of `account` dropped (a contact's or the own one) leave
/// the session layer as `accept_manifest` deletes their rows: sessions, hints, held setups,
/// pending pointers and `known`.
fn forget_removed(dev: &mut Device, account: &[u8; 32], removed: &[[u8; 16]]) {
    for d in removed {
        dev.forget_device(account, d);
    }
}

fn api_claim(c: RequestClaim) -> api::RequestClaim {
    match c {
        RequestClaim::New => api::RequestClaim::New,
        RequestClaim::Contact => api::RequestClaim::Contact,
        RequestClaim::Contradicted => api::RequestClaim::Contradicted,
    }
}

/// Drops the rows of `out` addressed to one of `account`'s `removed` devices.
fn drop_queued(out: &mut Vec<OutRow>, account: &[u8; 32], removed: &[[u8; 16]]) {
    out.retain(|r| !(r.to_account.as_ref() == Some(account) && r.to_device.is_some_and(|d| removed.contains(&d))));
}

/// The bundles built for `account`'s devices, with the device each is for.
fn queued_bundles(store: &Store, account: &[u8; 32]) -> Vec<([u8; 16], [u8; 16])> {
    let Ok(mut st) = store.conn().prepare("SELECT to_device, bundle_id FROM outbox WHERE to_account = ?1 AND to_device IS NOT NULL AND bundle_id IS NOT NULL") else { return Vec::new() };
    st.query_map([&account[..]], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)))
        .map(|it| it.flatten().filter_map(|(d, b)| Some((<[u8; 16]>::try_from(d.as_slice()).ok()?, <[u8; 16]>::try_from(b.as_slice()).ok()?))).collect())
        .unwrap_or_default()
}

/// Every session with `account`'s devices goes (its contact was dropped, M1a §6.9), but not that
/// of a join under way by a new invite of it, as in the store; and every setup of it in the hold,
/// whose devices have no session (M5a §2.5). It leaves `known` at once, and every caller rebuilds
/// `known` from the store in the same step (`refresh_contacts`), where the finished join went with
/// the contact.
fn forget_account(store: &Store, dev: &mut Device, account: &[u8; 32]) {
    let join = account::join_setup_id(store.conn(), account).ok().flatten();
    dev.forget_account(account, join.as_ref());
    // M5a §4.5 (B9): `link_contact_device` lost its rows with the contact's
    dev.link_devices.retain(|(a, _)| a != account);
}

/// The device's signed prekeys from the store (M1a §5.4): the newest, and every earlier one whose
/// seed is still held (in its grace; `spk_tick` deletes the seed when the grace ends). Setups
/// naming any of them open. After a clock that once ran fast the store can hold three: the one
/// contacts still use, one made under the fast clock that they refused, and the current one, so
/// taking only the newest two would lose the one in use (reviewer, upkeep 3).
fn set_held_prekeys(store: &Store, dev: &mut Device) {
    let ids: Vec<u32> = store.conn().prepare("SELECT spk_id FROM own_spk ORDER BY spk_id DESC").and_then(|mut st| st.query_map([], |r| r.get(0)).map(|it| it.flatten().collect())).unwrap_or_default();
    let held = |id: u32| account::own_spk_secret(store, id).ok().flatten().map(|k| (id, k));
    let Some(current) = ids.first().and_then(|id| held(*id)) else { return };
    dev.set_prekeys(current, ids.iter().skip(1).filter_map(|id| held(*id)).collect());
}

/// The final contacts (not provisional, not blocked): who gets a new own prekey record or address
/// key set.
fn final_contacts(store: &Store) -> Vec<[u8; 32]> {
    store
        .conn()
        .prepare("SELECT account_id FROM contact WHERE provisional = 0 AND account_id NOT IN (SELECT account_id FROM blocklist) ORDER BY account_id")
        .and_then(|mut st| st.query_map([], |r| r.get::<_, Vec<u8>>(0)).map(|it| it.flatten().filter_map(|v| <[u8; 32]>::try_from(v.as_slice()).ok()).collect()))
        .unwrap_or_default()
}

/// What one run of the address key set rotation did.
struct KeySetUpkeep {
    /// The new set, if a rotation ran now.
    rotated: Option<AddressKeySet>,
    /// The own set not yet sent (made now, or before a stop whose envelopes never reached the
    /// outbox), and the final contacts it goes to.
    unsent: Option<(AddressKeySet, Vec<[u8; 32]>)>,
}

/// M4 §6.4: a due address-key-set rotation (`rotation_tick`), and the set to send while its
/// `rotation_unsent` mark is set (reviewer, upkeep B4). Without the mark a stop between the
/// rotation and the commit of its envelopes would leave every contact on the old set, and after
/// `AKS_OLD_LISTEN` unable to reach the account.
fn run_rotation(store: &mut Store, account: &Account, now: u64, rng: &mut dyn CryptoRng) -> KeySetUpkeep {
    let rotated = match account::rotation_tick(store, account, now, rng) {
        // its `MailboxAsk`s are owed by its mark (`Live::after_own_set`)
        Ok(r) => r.map(|r| r.aks),
        Err(e) => {
            trace(format_args!("rotation: {e:?}"));
            None
        }
    };
    let unsent = match account::unsent_aks(store, account) {
        Ok(set) => set.map(|s| (s, final_contacts(store))),
        Err(e) => {
            trace(format_args!("rotation: unsent set: {e:?}"));
            None
        }
    };
    KeySetUpkeep { rotated, unsent }
}

/// The tag to address a contact's device (or its account, for chunks), or its interim route tag.
/// This account's own other devices are addressed under the own current address key set (M5a
/// §4.1): their device tag, for chunks too (`out_rows`). A contact's key never addresses an
/// own device, nor the own key a contact's, and this device is never addressed.
fn address_of(store: &Store, account: &Account, contacts: &BTreeMap<[u8; 32], Contact>, acc: &[u8; 32], dev: Option<[u8; 16]>, now: u64) -> Option<[u8; 8]> {
    if *acc == account.account_id {
        if dev == Some(account.device.device_id) {
            return None;
        }
        // a device behind the own set that stands hears none of its tags: its rows wait, unbuilt,
        // until it confirms the set (`aks_lag`); only the `AksUpdate` goes, under a tag of its own
        if let Some(d) = dev
            && store.conn().query_row("SELECT 1 FROM own_aks_lag WHERE device_id = ?1", [&d[..]], |_| Ok(())).optional().ok()?.is_some()
        {
            return None;
        }
        // *Provisional, for orch:* the device tag only. §4.1 also names up to 3 of the own
        // mailbox tags, which come with the mailboxes (6d); a bundle carries one recipient tag.
        let set = account::own_aks(store, account).ok()?;
        let k = SecretBytes::from_array(*set.tag_key.expose_secret());
        return Some(match dev {
            Some(d) => outbound::device_tag(&k, &d, now),
            None => hp_crypto::tag(&k, hp_crypto::TagKind::Account, outbound::epoch_of(now)),
        });
    }
    let c = contacts.get(acc)?;
    match (&c.tag_key, dev) {
        (Some(k), Some(d)) => Some(outbound::device_tag(k, &d, now)),
        (Some(k), None) => Some(hp_crypto::tag(k, hp_crypto::TagKind::Account, outbound::epoch_of(now))),
        (None, _) => c.route_tag,
    }
}

/// A row of `relay.db` at a start: when it was written, its bundle, the router's input.
type RestoredRow = (u64, [u8; 16], RIn);
/// An own bundle and its ack secret.
type OwnUnseen = (Bundle, Option<[u8; 16]>);

/// The own bundles of the runs before this one (crash recovery, §5.2): those a stranger had, each
/// with the time its row in `relay.db` was written and what goes to the router, and the rest. A
/// relay row whose bundle the outbox no longer has is deleted.
fn own_bundles(store: &mut Store) -> Result<(Vec<RestoredRow>, Vec<OwnUnseen>), hp_store::StoreError> {
    type Row = (i64, Vec<u8>, Vec<u8>, Option<Vec<u8>>);
    let rows: Vec<Row> = {
        let mut st = store.conn().prepare("SELECT out_id, envelope, bundle, ack_secret_sealed FROM outbox WHERE bundle IS NOT NULL ORDER BY out_id")?;
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<Result<_, _>>()?
    };
    let mut kept: BTreeMap<[u8; 16], OwnRow> = store.relay().own_rows()?.into_iter().map(|r| (r.item_id, r)).collect();
    let (mut again, mut new) = (Vec::new(), Vec::new());
    for (row, env, b, ack) in rows {
        let Ok(bundle) = Bundle::decode(&b) else { continue };
        // M4 §15.15: a bundle sent without postage on a link of the previous run is built
        // again (stamped: no link is bound at a start)
        if hp_crypto::postage_bits(bundle.bundle_id(), bundle.postage_nonce()) < u32::from(POSTAGE_BITS_MSG) {
            store.conn().execute("UPDATE outbox SET bundle = NULL, bundle_id = NULL WHERE out_id = ?1", [row])?;
            continue;
        }
        let ack_secret = ack.and_then(|s| store.sealer().open("outbox", "ack_secret_sealed", &h16(&env), &s).ok()).and_then(|v| <[u8; 16]>::try_from(v.expose_secret()).ok());
        match kept.remove(bundle.bundle_id()) {
            Some(k) => {
                let place = match k.place {
                    0 => OwnPlace::Held,
                    1 => OwnPlace::Aside,
                    3 => OwnPlace::Shown,
                    _ => OwnPlace::Dropped,
                };
                let kept = Some(OwnKept { given_ms: k.given_ms, copies: k.copies, handed_on: k.handed_on, place });
                again.push((k.written_ms, k.item_id, RIn::OwnAgain { bundle, ack_secret, kept }));
            }
            None => new.push((bundle, ack_secret)),
        }
    }
    let gone: Vec<RelayOp<'_>> = kept.keys().map(|item_id| RelayOp::RemoveOwn { item_id }).collect();
    if !gone.is_empty() {
        store.relay().apply(&gone)?;
    }
    Ok((again, new))
}

/// The outbox rows of a send to `peer` (its session events, `emit_rows`): one per envelope, to
/// the device the session names, and the id of the message sent, if any. A content chunk for every
/// device of the peer (`to = None`) goes on the peer's account tag. Those for an own other device
/// name it and go on its device tag (M5a §4.1), never on the own account tag: this device listens
/// on that one too, so its router would keep the bundle as its own mail, and a bundle on it that
/// comes from the account's own device would show a neighbour its author (issue #1, 7972878992,
/// cause D; rulings 7972913017 and 7975901764).
fn out_rows(peer: &[u8; 32], own: &[u8; 32], evs: &[SEv]) -> (Vec<OutRow>, Option<[u8; 8]>) {
    let conv = conv_of(peer);
    let mut mid = None;
    let mut rows = Vec::new();
    for (i, e) in evs.iter().enumerate() {
        match e {
            SEv::Msg { id, .. } => mid = Some(*id),
            SEv::Emit { envelope, to } => {
                let ack = match evs.get(i + 1) {
                    Some(SEv::Ack { tag: None, ack } | SEv::FragmentAck { ack, .. }) => Some(*ack),
                    _ => None,
                };
                // a setup that goes with the message (M1b §3.7 rules 4 to 7) is not a copy of it:
                // its fragments do not name it, so a relay carrying one, or a routing ack of one,
                // says nothing of the message
                let setup = matches!(Envelope::decode(&envelope[..]), Ok(Envelope::Fragment(_)));
                // the session names the account with the device: a device id alone could be
                // claimed by any contact's manifest (Stand-in's review of step 5, finding 1)
                let (to_acc, to_device) = match to {
                    Some(t) => (t.account, Some(t.device)),
                    None if peer != own => (*peer, None),
                    None => continue,
                };
                let own_copy = to_acc == *own;
                rows.push(OutRow {
                    envelope: *envelope,
                    to_account: Some(to_acc),
                    to_device,
                    kind: if setup { KIND_SETUP } else { 0 },
                    conv_id: Some(conv),
                    // a copy for an own device (`self_sync`) does not name the message: a
                    // relay carrying it says nothing of the contact's copy (`Carried`)
                    message_id: if setup || own_copy { None } else { mid },
                    ack_secret: ack,
                    tag0: None,
                    // 0: the usual lifetime from the row's `created_ms` (`row_expiry`).
                    // `now + LIFETIME_MS` here was earlier than `created_ms + LIFETIME_MS`
                    // whenever the commit came a millisecond after the send, and the row then
                    // counted as of a shorter lifetime: no mailbox tag (M5a step 8, M1, M2)
                    expiry_ms: 0,
                    // a copy of an own message; what else goes to an own device, its sender says
                    // (`emit_own`)
                    own_ref: mid.filter(|_| own_copy && !setup && peer != own).map(|id| OwnRef::Message { conv: *peer, id }.encode()),
                });
            }
            _ => {}
        }
    }
    (rows, mid)
}

/// A new own manifest to publish (M5a §2.5 step 5, §2.6, §3.2 step 6).
struct Publish {
    version: u64,
    manifest: Vec<u8>,
    /// The prekey record of each device the manifest lists, as stored here: this device's
    /// newest, and the stored one of every own other device (a new device's, at a link's commit
    /// point). A receiver ignores the one naming itself.
    prekeys: Vec<Vec<u8>>,
    /// The final contacts it goes to.
    to: Vec<[u8; 32]>,
}

/// R1: whether the own manifest `version` is still marked as not yet published and still the
/// current one (another own device's newer manifest replaces it).
fn manifest_unpublished(store: &Store, own: &[u8; 32], version: Option<u64>) -> bool {
    let Some(v) = version.and_then(|v| i64::try_from(v).ok()) else { return false };
    let mark: Option<i64> = store.conn().query_row("SELECT version FROM manifest_publish_pending WHERE id = 1", [], |r| r.get(0)).optional().ok().flatten();
    mark == Some(v) && account::load_manifest(store, own).ok().flatten().is_some_and(|(m, _)| i64::try_from(m.version).ok() == Some(v))
}

/// Whether the current own manifest is still marked as not yet published: no commit has written
/// its rows. Nothing of a set it goes before may leave by itself until then (M5a §3.2, R1).
fn manifest_waits(store: &Store, own: &[u8; 32]) -> bool {
    let mark: Option<i64> = store.conn().query_row("SELECT version FROM manifest_publish_pending WHERE id = 1", [], |r| r.get(0)).optional().ok().flatten();
    manifest_unpublished(store, own, mark.and_then(|v| u64::try_from(v).ok()))
}

/// The own manifest that a link, a revocation or a restore stored with its
/// `manifest_publish_pending` mark, while the mark names the current manifest (a stale mark is
/// cleared, never sent): what `Live::publish_manifest` sends, at the first tick after every
/// start and right after a revocation.
fn run_publish(store: &mut Store, account: &Account) -> Option<Publish> {
    let (version, manifest) = match account::unpublished_manifest(store, account) {
        Ok(Some(x)) => x,
        Ok(None) => return None,
        Err(e) => {
            trace(format_args!("publish: {e:?}"));
            return None;
        }
    };
    let prekeys = hp_wire::manifest::Manifest::decode(&manifest).map(|m| own_prekeys(store, account, &m).into_iter().map(|(_, r)| r).collect()).unwrap_or_default();
    Some(Publish { version, manifest, prekeys, to: final_contacts(store) })
}

/// The own manifest that stands, then its devices' prekey records: what goes again to an own device
/// for whose sake a publish or a new prekey record was dropped (`own_again`).
fn own_records(store: &Store, account: &Account) -> Option<Vec<(u8, Vec<u8>)>> {
    let (m, manifest) = account::load_manifest(store, &account.account_id).ok()??;
    let prekeys = own_prekeys(store, account, &m);
    Some(std::iter::once((ctype::MANIFEST, manifest)).chain(prekeys.into_iter().map(|(_, p)| (ctype::PREKEY, p))).collect())
}

/// M5a §5 (step 6d): a mailbox ask, answer or release from a contact (never the own account: the
/// own devices share the mailboxes by sync ops). The session layer took it only from a contact, in
/// its own conversation.
fn mailbox_op(own: &[u8; 32], account: &[u8; 32], ct: u8, sent_ms: u64, payload: &hp_session::ControlPayload) -> Option<IdOp> {
    (account != own && matches!(ct, ctype::MAILBOX_ASK | ctype::MAILBOX_ANSWER | ctype::MAILBOX_RELEASE)).then(|| IdOp::Mailbox(*account, ct, sent_ms, zeroize::Zeroizing::new(payload.0.to_vec())))
}

/// M5a §6.1: a backup piece, a retag, or a mailbox's answer to one, from a contact's device over a
/// live link. They are taken only from a link: a backup never travels as bundles (orch,
/// 7945543850), but an answer may, when the link it belongs to is gone (`link` is then 0).
fn backup_op(own: &[u8; 32], account: &[u8; 32], device: [u8; 16], ct: u8, sent_ms: u64, payload: &hp_session::ControlPayload, link: Option<u64>) -> Option<IdOp> {
    let link = match ct {
        ctype::MAILBOX_BACKUP | ctype::MAILBOX_BACKUP_RETAG => link?,
        ctype::MAILBOX_BACKUP_HELD => link.unwrap_or(0),
        _ => return None,
    };
    (account != own).then(|| IdOp::Backup(BackupIn { from: (*account, device), link, ctype: ct, sent_ms, payload: zeroize::Zeroizing::new(payload.0.to_vec()) }))
}

/// The current prekey records of the devices that the own manifest `m` lists, this one's included.
fn own_prekeys(store: &Store, account: &Account, m: &hp_wire::manifest::Manifest) -> Vec<([u8; 16], Vec<u8>)> {
    let mut v = Vec::new();
    for d in &m.devices {
        let rec: Option<Vec<u8>> = if d.device_id == account.device.device_id {
            account::own_prekey_record(store).ok()
        } else {
            store.conn().query_row("SELECT record FROM prekey WHERE account_id = ?1 AND device_id = ?2", params![&account.account_id[..], &d.device_id[..]], |r| r.get(0)).ok()
        };
        v.extend(rec.map(|r| (d.device_id, r)));
    }
    v
}

/// What `hp-session` passed up from the own conversation as a control object (step 6a): the own
/// manifest or a prekey record from an own other device, named with the session's peer device.
/// Sync and mailbox objects are not taken here.
fn own_direct_op(own: &[u8; 32], account: &[u8; 32], device: [u8; 16], ct: u8, payload: hp_session::ControlPayload) -> Option<IdOp> {
    (account == own && matches!(ct, ctype::MANIFEST | ctype::PREKEY)).then(|| IdOp::Control(*own, ct, payload.0, Some(device)))
}

/// M5a §4.1, §4.4: a `SYNC` the repair hears: from an own other device only. The session layer
/// already drops one from anyone else; this is the engine's own check.
fn own_sync(own: &[u8; 32], account: &[u8; 32], device: [u8; 16], payload: &hp_session::ControlPayload) -> Option<([u8; 16], Vec<u8>)> {
    (account == own).then(|| (device, payload.0.to_vec()))
}

/// Whether a prekey record may be applied as `peer`'s: a contact's always (its stored manifest
/// checks it, `apply_prekey`); an own device's sent straight to this device only from a device of
/// the current own manifest (step 6a). An own copy (`own_copy_op`, no sender) keeps its rule.
fn prekey_sender_ok(store: &Store, account: &Account, peer: &[u8; 32], from: Option<[u8; 16]>) -> bool {
    *peer != account.account_id || from.is_none() || own_sender_current(store, account, from)
}

/// Whether the session's peer device `from` is a device of the current own manifest: own
/// records sent straight to this device are taken only from one (as a `SyncOp`, M5a §4.2). A
/// revoked device's session can outlive its revocation here until the manifest that drops it
/// arrives.
fn own_sender_current(store: &Store, account: &Account, from: Option<[u8; 16]>) -> bool {
    let Some(d) = from else { return false };
    account::load_manifest(store, &account.account_id).ok().flatten().is_some_and(|(m, _)| m.devices.iter().any(|x| x.device_id == d))
}

/// The payload of a receipt: `n ‖ ids`.
fn ids_payload(ids: &[[u8; 8]]) -> Vec<u8> {
    let mut p = vec![ids.len() as u8];
    for i in ids {
        p.extend_from_slice(i);
    }
    p
}

/// Whether an own manifest sent straight to this device may be applied (M1a §5.3 still decides
/// whether it is newer): from a current own device, and still listing this device. A manifest
/// that drops this device is the account beacon watch's to report (§3.6), never applied here.
fn own_manifest_ok(store: &Store, account: &Account, from: Option<[u8; 16]>, bytes: &[u8]) -> bool {
    own_sender_current(store, account, from) && hp_wire::manifest::Manifest::decode(bytes).is_ok_and(|m| m.devices.iter().any(|d| d.device_id == account.device.device_id))
}

/// The identity work for a content object that an own other device sent to a contact (its
/// `self_sync` copy, M5a §4.1): only a prekey record, which an own device sends to every contact
/// when its signed prekey rotates (M1a §5.4) and so also to its own other devices, which need it
/// to set up new sessions with it. It is taken as an own device's record (`peer` = own account),
/// checked against the own manifest by `apply_prekey`. Nothing else in a copy is identity work
/// here: the contact's manifest and address key set are the contact's, not ours.
/// A contact's object of type `MANIFEST` or above as an identity op. Its sending device is named
/// only when the content came from the session's own peer device (`from_peer`): inline, or by a
/// pointer that itself arrived without `orig_device` (step 6a, A1: a contact's address key set is
/// larger than one ratchet body, so it always comes by a pointer and is never `direct`). A
/// re-sent object names a device by claim only, and gets none.
fn control_op(conv: [u8; 32], obj: &ContentObject, sender_dev: Option<[u8; 16]>, from_peer: bool) -> IdOp {
    IdOp::Control(conv, obj.ctype, zeroize::Zeroizing::new(obj.payload.clone()), if from_peer { sender_dev } else { None })
}

fn own_copy_op(own: &[u8; 32], sender: &[u8; 32], obj: &ContentObject) -> Option<IdOp> {
    (sender == own && obj.ctype == ctype::PREKEY).then(|| IdOp::Control(*own, ctype::PREKEY, zeroize::Zeroizing::new(obj.payload.clone()), None))
}

/// A prekey record from `peer`'s fan-out (M1a §5.4), checked against `peer`'s stored manifest: a
/// contact's, or the own one for an own other device's record (`own_copy_op`). A record naming
/// this device is not stored: this device's prekeys are its own (`own_spk`). A record that comes
/// before the manifest that lists its device waits for it (`account::receive_prekey`), and is
/// checked and stored when that manifest is accepted (`IdentityEvent::PrekeysAcceptedLate`).
fn apply_prekey(store: &mut Store, account: &Account, peer: &[u8; 32], bytes: &[u8], now: u64, rng: &mut dyn CryptoRng) {
    if *peer == account.account_id && hp_wire::PrekeyRecord::decode(bytes).is_ok_and(|r| r.device_id == account.device.device_id) {
        return;
    }
    let _ = account::receive_prekey(store, peer, bytes, now, rng);
}

/// What one run of the upkeep did.
struct Upkeep {
    /// A new own prekey record not yet sent, and the final contacts it goes to.
    prekey: Option<(Vec<u8>, Vec<[u8; 32]>)>,
    /// That record's prekey id (its `rotation_unsent` mark).
    prekey_id: Option<u32>,
    /// An invite expired or a bundle was resealed.
    invites_changed: bool,
    /// Provisional contacts past `INVITE_LIFETIME`, dropped with their sessions.
    dropped: Vec<[u8; 32]>,
}

/// The upkeep the app never ran before (Stand-in, issue #1): own signed prekey rotation and the
/// deletion of superseded ones (M1a §5.4), invite expiry and invite prekey rotation (§6.2, §6.7),
/// provisional contacts past their lifetime (§6.9). The session layer follows the store's
/// prekeys, and a dropped contact's sessions go too, or the next commit would write them back.
fn run_upkeep(store: &mut Store, account: &Account, dev: &mut Device, now: u64, rng: &mut dyn CryptoRng) -> Upkeep {
    let mut u = Upkeep { prekey: None, prekey_id: None, invites_changed: false, dropped: Vec::new() };
    match account::spk_tick(store, account, now, rng) {
        Ok(_) => set_held_prekeys(store, dev),
        Err(e) => trace(format_args!("upkeep: prekey: {e:?}")),
    }
    // a record made now, or one made before a stop whose envelopes never reached the outbox
    // (reviewer, upkeep B4): the rotation marked it, and the mark stays until that commit
    match account::unsent_prekey(store) {
        Ok(Some((id, rec))) => {
            u.prekey = Some((rec, final_contacts(store)));
            u.prekey_id = Some(id);
        }
        Ok(None) => {}
        Err(e) => trace(format_args!("upkeep: unsent prekey: {e:?}")),
    }
    match account::invite_tick(store, account, now, rng) {
        Ok(changed) => u.invites_changed = changed,
        Err(e) => trace(format_args!("upkeep: invites: {e:?}")),
    }
    match account::provisional_tick(store, now) {
        Ok(ids) => {
            for acc in &ids {
                forget_account(store, dev, acc);
            }
            u.dropped = ids;
        }
        Err(e) => trace(format_args!("upkeep: provisional contacts: {e:?}")),
    }
    u
}

/// The devices `send_content` fans out to and own-device content is accepted from (M5a §3.2):
/// every device of each contact's stored manifest and of the own manifest; a joiner's inviter
/// from its bundle until its manifest arrives; and, for a *provisional* contact only, the device
/// its session claims (keys from the session; only sessions matter for sending). A device a
/// contact's newer manifest dropped is in none of these, so a session left over for it is never
/// a reason to send to it again.
fn known_devices(store: &Store, own: &[u8; 32], dev: &Device) -> Vec<Known> {
    let rows: Vec<(Vec<u8>, i64)> = store.conn().prepare("SELECT account_id, provisional FROM contact").and_then(|mut st| st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect())).unwrap_or_default();
    let mut known: Vec<Known> = Vec::new();
    let mut provisional: BTreeSet<[u8; 32]> = BTreeSet::new();
    for (acc, prov) in rows {
        let Ok(acc) = <[u8; 32]>::try_from(acc.as_slice()) else { continue };
        if prov != 0 {
            provisional.insert(acc);
        }
        known.extend(known_from_manifest(store, &acc));
    }
    // own devices (M5a §4.1): the own manifest, this device included (`send_content` skips it)
    known.extend(known_from_manifest(store, own));
    let joins: Vec<(Vec<u8>, Option<Vec<u8>>)> = store.conn().prepare("SELECT inviter_account, bundle FROM joining WHERE bundle IS NOT NULL").and_then(|mut st| st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect())).unwrap_or_default();
    for (acc, b) in joins {
        let (Ok(acc), Some(b)) = (<[u8; 32]>::try_from(acc.as_slice()), b) else { continue };
        if known.iter().any(|k| k.account == acc) {
            continue;
        }
        if let Ok(ib) = hp_wire::InviteBundle::decode(&b)
            && let (Ok(dik), Ok(pk)) = (XWingPublicKey::from_bytes(&ib.dik_pub), hp_crypto::XwhPublicKey::from_bytes(&ib.prekey_pub))
        {
            known.push(Known { account: acc, device_id: ib.device_id, dik_pub: dik, spk_id: ib.prekey_id, spk_pub: pk });
        }
    }
    // provisional contacts the inviter has a session with: a Known entry with the claimed device.
    // Placeholder public keys: only used to start a *new* session, which needs the manifest.
    for s in &dev.sessions {
        if provisional.contains(&s.peer_account) && s.peer_account != *own && !known.iter().any(|k| k.account == s.peer_account && k.device_id == s.peer_device) {
            let (spk_id, spk_pub) = dev.spk_public();
            known.push(Known { account: s.peer_account, device_id: s.peer_device, dik_pub: dev.dik_public(), spk_id, spk_pub });
        }
    }
    known
}

/// M5a §2.5 step 6, the session rule (orch 7931981588, confirmed 7949035427 and 7951587530):
/// sets up a session with every device of the contacts `accounts` that this device can set up with
/// and has no session with: a device listed in the contact's stored manifest, with a stored prekey
/// record (verified when stored) that has not run out ([`record_run_out`]). Never for a
/// provisional or blocked contact, a removed one (no row), or an own device. Run when an own
/// device's op gave this device a contact or a contact's record (`repair_step`), when a contact's
/// manifest let in a prekey record that waited for it (`IdentityEvent::PrekeysAcceptedLate`), and
/// after each start over every contact ([`setup_contacts`]; no mark is kept: a session is the
/// mark). A setup that reaches the contact before the manifest listing this device is held there (the L1
/// hold). Returns each contact's setup events, for the outbox; a fragment's ack secret is passed as
/// the `Ack` that follows its envelope, so its outbox row is acknowledged as any setup's.
fn contact_setups(store: &Store, own: &[u8; 32], dev: &mut Device, accounts: &[[u8; 32]], now: u64, rng: &mut dyn CryptoRng) -> Vec<([u8; 32], Vec<SEv>)> {
    let mut out = Vec::new();
    for &acc in accounts {
        let set_up: bool = store
            .conn()
            .query_row("SELECT EXISTS (SELECT 1 FROM contact WHERE account_id = ?1 AND provisional = 0) AND NOT EXISTS (SELECT 1 FROM blocklist WHERE account_id = ?1)", [&acc[..]], |r| r.get(0))
            .unwrap_or(false);
        if acc == *own || !set_up {
            continue;
        }
        let mut evs = Vec::new();
        // `known_from_manifest` gives a device with no record spk_id 0, which no setup accepts
        for k in known_from_manifest(store, &acc).into_iter().filter(|k| k.spk_id != 0) {
            if dev.sessions.iter().any(|s| s.peer_account == acc && s.peer_device == k.device_id && s.status != hp_session::session::Status::Retired) {
                continue;
            }
            if record_run_out(store, &acc, &k.device_id, now) {
                trace(format_args!("contact setup: the device's prekey record ran out"));
                continue;
            }
            match dev.setup(&k, None, now, rng) {
                Ok(e) => evs.extend(e.into_iter().filter_map(|e| match e {
                    SEv::FragmentAck { ack, .. } => Some(SEv::Ack { tag: None, ack }),
                    e @ SEv::Emit { .. } => Some(e),
                    _ => None,
                })),
                Err(e) => trace(format_args!("contact setup: {e:?}")),
            }
        }
        if !evs.is_empty() {
            out.push((acc, evs));
        }
    }
    out
}

/// Whether `envelope` is in the outbox (a commit can report an error after it was written).
fn in_outbox(store: &Store, envelope: &[u8]) -> bool {
    store.conn().query_row("SELECT EXISTS (SELECT 1 FROM outbox WHERE envelope = ?1)", [envelope], |r| r.get(0)).unwrap_or(false)
}

/// The contacts the session rule's start check looks at: every final one that is not blocked.
fn setup_contacts(store: &Store) -> VecDeque<[u8; 32]> {
    let rows: Vec<Vec<u8>> = store
        .conn()
        .prepare("SELECT account_id FROM contact WHERE provisional = 0 AND account_id NOT IN (SELECT account_id FROM blocklist) ORDER BY account_id")
        .and_then(|mut st| st.query_map([], |r| r.get(0)).map(|it| it.flatten().collect()))
        .unwrap_or_default();
    rows.iter().filter_map(|a| <[u8; 32]>::try_from(a.as_slice()).ok()).collect()
}

/// Whether the stored prekey record of a contact's device ran out: made more than `SPK_ROTATION`
/// and `SPK_GRACE` ago, so a device that was on since has rotated it and deleted its secret (M1a
/// §5.4), and a setup under it opens nothing. The session rule sends nothing for one (orch,
/// 7969007365) and waits for the newer record, which comes by an own device's op or is found at
/// the next start.
fn record_run_out(store: &Store, acc: &[u8; 32], device: &[u8; 16], now: u64) -> bool {
    let life = hp_wire::consts::SPK_ROTATION + hp_wire::consts::SPK_GRACE;
    store
        .conn()
        .query_row("SELECT created_s FROM prekey WHERE account_id = ?1 AND device_id = ?2", params![&acc[..], &device[..]], |r| r.get::<_, i64>(0))
        .is_ok_and(|s| now / 1000 >= (s as u64).saturating_add(life.as_secs()))
}

fn known_from_manifest(store: &Store, acc: &[u8; 32]) -> Vec<Known> {
    let mut v = Vec::new();
    let Ok(Some((m, _))) = account::load_manifest(store, acc) else { return v };
    for d in &m.devices {
        let Ok(dik) = XWingPublicKey::from_bytes(&d.dik_pub) else { continue };
        let pk: Option<(u32, Vec<u8>)> = store
            .conn()
            .query_row("SELECT spk_id, record FROM prekey WHERE account_id = ?1 AND device_id = ?2", params![&acc[..], &d.device_id[..]], |r| Ok((r.get(0)?, r.get(1)?)))
            .ok();
        let (spk_id, spk_pub) = match pk.and_then(|(id, rec)| hp_wire::PrekeyRecord::decode(&rec).ok().and_then(|r| hp_crypto::XwhPublicKey::from_bytes(&r.spk_pub).ok().map(|k| (id, k)))) {
            Some(x) => x,
            None => {
                // no prekey record yet: a placeholder (the DIK with a zero HQC half) under spk_id 0,
                // which no setup accepts
                let mut b = [0u8; hp_wire::consts::XWH_PUBLIC_KEY_LEN];
                b[..hp_wire::consts::XWING_PUBLIC_KEY_LEN].copy_from_slice(&d.dik_pub[..]);
                let Ok(k) = hp_crypto::XwhPublicKey::from_bytes(&b) else { continue };
                (0, k)
            }
        };
        v.push(Known { account: *acc, device_id: d.device_id, dik_pub: dik, spk_id, spk_pub });
    }
    v
}

/// M4 §6.1, M5a §5.4 (orch, §6.4): the tags the internet node registers at this device's
/// anchors (`SetMyTags`). Only this device's own: registering the mailbox tags of an owner it
/// serves would tell its anchor whose mailbox it is, and the anchor would announce `IH_tag` or
/// `IH_held` for them (V10). Those tags are in the interest filter on links only.
fn anchor_tags(router: &Router) -> Vec<[u8; 8]> {
    router.own_listen_tags()
}

impl Live {
    /// Writes the router's relay-store changes in one relay transaction (M3 spec §5.2). Buckets:
    /// `Carried` for relay copies, `Mailbox` with the owner's account id for mailbox copies (M5a §5.4).
    fn router_has_changes(&self) -> bool {
        self.router.persist_pending() || self.own_ended.iter().any(|id| !self.in_outbox(id))
    }

    /// Whether the outbox has a row for this bundle. A store that cannot say counts as yes.
    fn in_outbox(&self, bundle_id: &[u8; 16]) -> bool {
        self.store.conn().query_row("SELECT EXISTS (SELECT 1 FROM outbox WHERE bundle_id = ?1)", [&bundle_id[..]], |r| r.get(0)).unwrap_or(true)
    }

    /// The router's store changes, in one relay transaction (M3 spec §5.2). If it fails they wait for
    /// the next one.
    fn persist_relay(&mut self, now: u64) -> Result<(), hp_store::StoreError> {
        let changes = self.router.persist_changes();
        // Of an own bundle that has ended, the row here goes after the one in the outbox: a stop
        // between the two would bring its author back as if no stranger had had it (M5a §5.3)
        for c in &changes {
            if let PersistChange::Own { id, kept } = c {
                if kept.is_none() { self.own_ended.insert(*id) } else { self.own_ended.remove(id) };
            }
        }
        let gone: Vec<[u8; 16]> = self.own_ended.iter().filter(|id| !self.in_outbox(id)).copied().collect();
        let r = self.write_relay(&changes, &gone, now);
        if r.is_ok() {
            self.own_ended.retain(|id| !gone.contains(id));
        }
        self.relay_behind = r.is_err();
        if self.relay_behind {
            self.router.persist_failed();
        }
        r
    }

    fn write_relay(&mut self, changes: &[PersistChange], gone: &[[u8; 16]], now: u64) -> Result<(), hp_store::StoreError> {
        let q = self.router.quotas();
        let item = 7 + 480 + hp_wire::consts::RELAY_ITEM_OVERHEAD;
        let relay = self.store.relay();
        let carried = relay.ensure_bucket(BucketKind::Carried, b"", (q.relay / 480 + 1) * item)?;
        let mut buckets: HashMap<Option<[u8; 32]>, i64> = HashMap::new();
        buckets.insert(None, carried);
        for c in changes {
            let m = match c {
                PersistChange::Put { mailbox, .. } | PersistChange::Remove { mailbox, .. } => *mailbox,
                PersistChange::Own { .. } => None,
            };
            if let Some(o) = m
                && !buckets.contains_key(&m)
            {
                // M5a §5.4: the owner's bucket, under its account id, with the owner's quota
                let quota = self.router.mailbox_quota(&o).unwrap_or(q.mailbox_owner);
                let b = relay.ensure_bucket(BucketKind::Mailbox, &o, (quota / 480 + 1) * item)?;
                buckets.insert(m, b);
            }
        }
        let ops: Vec<RelayOp<'_>> = changes
            .iter()
            .filter_map(|c| match c {
                PersistChange::Put { id, mailbox, expires_ms, blob } => {
                    Some(RelayOp::Put { bucket: *buckets.get(mailbox)?, item_id: id, rank: 0, arrival_ms: now, expires_ms: *expires_ms, bytes: blob })
                }
                PersistChange::Remove { id, mailbox } => Some(RelayOp::Remove { bucket: *buckets.get(mailbox)?, item_id: id }),
                PersistChange::Own { id, kept: Some(k) } => Some(RelayOp::PutOwn(OwnRow {
                    item_id: *id,
                    written_ms: now,
                    given_ms: k.given_ms,
                    copies: k.copies,
                    handed_on: k.handed_on,
                    place: match k.place {
                        OwnPlace::Held => 0,
                        OwnPlace::Aside => 1,
                        OwnPlace::Dropped => 2,
                        OwnPlace::Shown => 3,
                    },
                })),
                PersistChange::Own { kept: None, .. } => None,
            })
            .chain(gone.iter().map(|item_id| RelayOp::RemoveOwn { item_id }))
            .collect();
        let rejected = relay.apply(&ops)?;
        if rejected > 0 {
            trace(format_args!("relay store refused {rejected} bundles over its quota"));
        }
        Ok(())
    }

    fn peer_of(&self, conv: &[u8; 16]) -> Option<[u8; 32]> {
        self.contacts.keys().find(|a| conv_of(a) == *conv).copied().or_else(|| {
            self.store.conn().query_row("SELECT peer_account_id FROM conversation WHERE conv_id = ?1", [&conv[..]], |r| r.get::<_, Vec<u8>>(0)).ok().and_then(|v| v.try_into().ok())
        })
    }

    fn excerpt(&self, conv: &[u8; 16], target: &[u8; 8]) -> String {
        let own = self.account.account_id;
        let t = view::item(self.store.conn(), conv, target, &own).ok().flatten().map(|i| i.text).unwrap_or_default();
        let mut e = String::new();
        for ch in t.chars() {
            if e.len() + ch.len_utf8() > 64 {
                break;
            }
            e.push(ch);
        }
        e
    }

    /// What a command on the shown message `id` names (`view::real_target`).
    fn real_target(&self, conv: &[u8; 16], id: &[u8; 8]) -> [u8; 8] {
        view::real_target(self.store.conn(), conv, id).unwrap_or(*id)
    }

    fn own_within(&self, conv: &[u8; 16], target: &[u8; 8], now: u64, window: bool) -> bool {
        let r: Option<(Vec<u8>, i64, i64)> = self
            .store
            .conn()
            .query_row("SELECT sender_account_id, sent_ms, deleted FROM message WHERE conv_id = ?1 AND message_id = ?2", params![&conv[..], &target[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .ok();
        r.is_some_and(|(s, t, d)| s == self.account.account_id[..] && d == 0 && (!window || now.saturating_sub(t as u64) <= hp_wire::consts::EDIT_WINDOW.as_millis() as u64))
    }

    /// The tag to address a device (or its account, for chunks): `address_of`.
    fn address(&self, acc: &[u8; 32], dev: Option<[u8; 16]>, now: u64) -> Option<[u8; 8]> {
        address_of(&self.store, &self.account, &self.contacts, acc, dev, now)
    }

    /// M5a §5.3 (orch, issue #1, 7994988137): before a link comes up, each own bundle that nobody can
    /// have seen and whose day is over is taken back, and its row is built again as any new one: with
    /// the tags, the expiry and the postage of today. A mailbox lists a bundle's first tag on the
    /// bundle's first four days, so one written long before its author met anybody came to no
    /// mailbox. One that a frame has shown stays as it is, also after a stop and when the link ended
    /// at once (`Router::unseen_own`): the same envelope under two bundles would link their tags.
    ///
    /// Not one addressed by a stored tag, whose tags have no day. A row of a shorter lifetime keeps
    /// its own end.
    fn rebuild_unseen(&mut self, now: u64) {
        let today = outbound::epoch_of(now);
        let mut rows: Vec<([u8; 16], i64, i64)> = Vec::new();
        for id in self.router.unseen_own() {
            let r: Option<(i64, i64, i64)> = self
                .store
                .conn()
                .query_row("SELECT out_id, expiry_ms, created_ms FROM outbox WHERE bundle_id = ?1 AND bundle IS NOT NULL AND tag0 IS NULL AND to_account IS NOT NULL", [&id[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .ok();
            let Some((row, expiry, created)) = r else { continue };
            let created = created.max(0) as u64;
            if outbound::epoch_of(created) >= today {
                continue;
            }
            // 0: the usual lifetime from `created_ms`
            rows.push((id, row, if row_expiry(expiry, created).1 { 0 } else { expiry }));
        }
        if rows.is_empty() {
            return;
        }
        let r = self.store.transaction(|tx, _| {
            for (_, row, expiry) in &rows {
                tx.execute("UPDATE outbox SET bundle = NULL, bundle_id = NULL, created_ms = ?1, expiry_ms = ?2 WHERE out_id = ?3", params![now as i64, expiry, row])?;
            }
            Ok(())
        });
        // not written: they go as they are
        if let Err(e) = r {
            return trace(format_args!("bundles not built again: {e:?}"));
        }
        for (id, ..) in &rows {
            self.router.take_back(id);
        }
        self.dirty = true;
        trace(format_args!("{} bundles that nobody has seen are built again", rows.len()));
    }

    /// M4 §15.15: sends `peer` this end's value of link `l` (once per contact and link; internet
    /// links only), in session `sid` if given (an inviter's, before the requester's manifest is
    /// known), else to the contact's devices. Always stamped: the receiver has no bound link to
    /// take it on until it has read one.
    fn send_link_binding(&mut self, peer: &[u8; 32], sid: Option<[u8; 16]>, l: u64, now: u64, rng: &mut dyn CryptoRng) {
        let me = (self.account.account_id, self.account.device.device_id);
        let Some(payload) = self.link_bind.get(&l).map(|v| v.payload(&me)) else { return };
        // own devices prove a link by their pair key (M5a §4.6)
        if self.hinted.contains(&(*peer, l)) || *peer == self.account.account_id {
            return;
        }
        let parents = self.dev.graphs.get(peer).map(|g| g.parents_for_new()).unwrap_or_default();
        let c = ContentObject { ctype: ctype::LINK_BINDING, sent_ms: now, parents, payload };
        // an unproven contact's goes in its one session, so that no own device gets a copy under an
        // account id that means nothing there (M1a §6.9)
        let sid = sid.or_else(|| self.dev.unproven().contains_key(peer).then(|| self.dev.sessions.iter().find(|s| &s.peer_account == peer).map(|s| s.id)).flatten());
        let evs = match sid {
            Some(s) => self.dev.send_in_session(&s, &c, now, rng),
            None => self.dev.send_content(peer, &c, now, rng),
        };
        let evs = match evs {
            Ok(evs) => evs,
            // a refused object is reported; no session yet is not (the binding is sent later)
            Err(SessionError::Malformed) => return self.refused.push((ctype::LINK_BINDING, SessionError::Malformed)),
            Err(_) => return,
        };
        self.hinted.insert((*peer, l));
        let first = self.out.len();
        self.emit_rows(peer, evs);
        let n = self.out.len() - first;
        for r in &self.out[first..] {
            self.must_stamp.insert(h16(&r.envelope));
        }
        trace(format_args!("link binding sent ({n} envelopes)"));
    }

    /// Whether `peer` is in a first contact with this device: the inviter of a join not yet done,
    /// or a provisional contact (an accepted request whose manifest has not confirmed it).
    fn in_first_contact(&self, peer: &[u8; 32]) -> bool {
        let c = self.store.conn();
        c.query_row("SELECT 1 FROM joining WHERE inviter_account = ?1 AND state < 4", [&peer[..]], |_| Ok(())).is_ok()
            || c.query_row("SELECT 1 FROM contact WHERE account_id = ?1 AND provisional != 0", [&peer[..]], |_| Ok(())).is_ok()
    }

    /// M4 §15.15: the link bindings received this iteration. A contact that names the other end's
    /// value of one of this device's links has it from that link's other end, which holds the
    /// link's secret, so it is that end (the session authenticated the contact). It is answered
    /// with this end's value of the link, once, unless that went already (both ends may offer a
    /// link at once): the contact offered it because it wants the binding too (M4 §15.16: bundles
    /// it sent without postage wait on it). A value that matches no link (it came through a relay,
    /// that link closed, or it is this device's own, sent back) is met with this end's value of the
    /// link the contact's message came on, when this device wants a binding to the contact itself.
    fn apply_bindings(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let ins = std::mem::take(&mut self.bindings_in);
        if ins.is_empty() {
            return;
        }
        let mut changed = Vec::new();
        for (peer, dev, accepted, value, arrived) in ins {
            let key = (peer, dev);
            // an unproven contact made it with the ids it has itself: the account it claims (M1a §6.9)
            let named = (self.dev.unproven().get(&peer).copied().unwrap_or(peer), dev);
            let hit = binding_link(&self.link_bind, accepted, &value, &named);
            if peer == self.account.account_id || !self.may_be_bound(&key) {
                continue;
            }
            if let Some(l) = hit
                && self.bound.insert(l, key) != Some(key)
            {
                if let Some(n) = self.link_node.get(&l).copied() {
                    self.node_of.insert(key, n);
                }
                changed.push(key);
                // M5a §5.3 (V8): a LAN link bound to a contact device is a meeting
                let internet = self.link_node.contains_key(&l);
                if !self.dev.unproven().contains_key(&peer) {
                    self.sightings.push((peer, !internet, internet));
                }
                // §15.34: the internet node matches the link to this contact device at once
                self.contact_bound.push((l, peer, dev));
                self.id_shown.insert(key);
                trace(format_args!("link bound to a contact ({} the link)", if accepted { "it accepted" } else { "it dialed" }));
            }
            match (hit, arrived) {
                (Some(l), _) => self.send_link_binding(&peer, None, l, now, rng),
                (None, Some(a)) if self.wants_rebind(&key) => self.send_link_binding(&peer, None, a, now, rng),
                _ => {}
            }
        }
        if !changed.is_empty() {
            self.share_bound();
            self.router_bound(now, rng);
            let mut accs = BTreeSet::new();
            for key in changed {
                self.repoint(&key, now, rng);
                if !accs.insert(key.0) {
                    continue;
                }
                let acc = key.0;
                // M4 §15.16: a joiner whose inviter's binding bound a link has its answer to the
                // request: the inviter sends bindings only after accepting it, in that session.
                // The identity goes now, without postage on that link, rather than after the
                // separately minted acknowledgement (M1a §6.7 has a single-use requester send
                // its manifest right after the request; the binding is what lets it go unstamped).
                let joining: Option<i64> = self.store.conn().query_row("SELECT state FROM joining WHERE inviter_account = ?1", [&acc[..]], |r| r.get(0)).ok();
                if joining == Some(2) {
                    self.identity.push(IdOp::PeerAck(acc));
                }
            }
        }
    }

    /// M4 §15.15: whether device `key` may hold a bound link: its account is not blocked, and the
    /// device is one this device sends to (`known`: the account's manifest lists it, or it is the
    /// other device of a first contact).
    fn may_be_bound(&self, key: &DevKey) -> bool {
        if self.dev.blocked.contains(&key.0) {
            return false;
        }
        let mut listed = self.dev.known.iter().filter(|k| k.account == key.0).peekable();
        if listed.peek().is_some() { listed.any(|k| k.device_id == key.1) } else { self.in_first_contact(&key.0) }
    }

    /// M4 §15.15: a binding stands only while its device does. A device that its account's
    /// manifest dropped, and every device of an account that was blocked or removed or whose
    /// first contact lapsed, loses its bound link in the step that dropped it: the link stays up
    /// as a stranger's, so the token bucket applies to it, nothing goes on it without postage and
    /// nothing without postage is taken from it. No replacement is awaited or offered. What was
    /// sent without postage for that device alone is due as when its link is lost for good; a
    /// chunk that goes to other devices of the account too now waits for them alone. The values
    /// sent to such an account are forgotten, so that a later first contact sends them again.
    ///
    /// Called where a step's changes are complete (twice in `commit_and_release`), not at each
    /// place that drops a device, so none of them can be forgotten.
    fn drop_stale_bindings(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        if !self.hinted.is_empty() {
            let accs: BTreeSet<[u8; 32]> = self.hinted.iter().map(|(a, _)| *a).collect();
            let gone: BTreeSet<[u8; 32]> = accs.into_iter().filter(|a| self.dev.blocked.contains(a) || (!self.dev.known.iter().any(|k| k.account == *a) && !self.in_first_contact(a))).collect();
            self.hinted.retain(|(a, _)| !gone.contains(a));
        }
        let keys: BTreeSet<DevKey> = self.bound.values().chain(self.lost_bound.values().map(|(k, _)| k)).chain(self.node_of.keys()).chain(self.contact_node.keys()).copied().collect();
        let gone: BTreeSet<DevKey> = keys.into_iter().filter(|k| !self.may_be_bound(k)).collect();
        if gone.is_empty() {
            return;
        }
        let links: BTreeSet<u64> = self.bound.iter().filter(|(_, k)| gone.contains(*k)).map(|(l, _)| *l).chain(self.lost_bound.iter().filter(|(_, (k, _))| gone.contains(k)).map(|(l, _)| *l)).collect();
        self.bound.retain(|_, k| !gone.contains(k));
        self.lost_bound.retain(|_, (k, _)| !gone.contains(k));
        self.node_of.retain(|k, _| !gone.contains(k));
        self.contact_node.retain(|k, _| !gone.contains(k));
        self.hinted.retain(|(a, l)| !(links.contains(l) && gone.iter().any(|k| k.0 == *a)));
        for (ls, _) in self.direct_rows.values_mut() {
            if ls.iter().any(|l| !links.contains(l)) {
                ls.retain(|l| !links.contains(l));
            }
        }
        for ls in self.building_direct.values_mut() {
            if ls.iter().any(|(_, k)| !gone.contains(k)) {
                ls.retain(|(_, k)| !gone.contains(k));
            }
        }
        self.share_bound();
        self.router_bound(now, rng);
        trace(format_args!("{} contact devices are gone: their links are not bound any more", gone.len()));
    }

    /// M4 §15.15: a bound link of contact `acc` went down. Its direct rows go to another bound
    /// link of `acc` if there is one. Otherwise, in a first contact or while bundles sent without
    /// postage wait on the lost link (M4 §15.16), each other link to the same device (crossing
    /// dials leave a newer one) is offered for binding, and the rows wait up to `REBIND_MS`; with
    /// no such link they are stamped at once.
    fn rebind(&mut self, key: &DevKey, now: u64, rng: &mut dyn CryptoRng) {
        if self.bound.values().any(|k| k == key) {
            self.repoint(key, now, rng);
            return;
        }
        let node = self.node_of.get(key).copied();
        let cands: Vec<u64> = self.link_node.iter().filter(|(_, k)| Some(**k) == node).map(|(l, _)| *l).collect();
        if cands.is_empty() || !self.wants_rebind(key) {
            self.lost_bound.retain(|_, (k, _)| k != key);
            return;
        }
        for l in cands {
            self.send_link_binding(&key.0, None, l, now, rng);
        }
    }

    /// M4 §15.15: a new internet link `l`: if it goes to the device of a contact whose bound link
    /// was lost and that still wants one (`wants_rebind`), its binding is offered.
    fn rebind_to(&mut self, l: u64, now: u64, rng: &mut dyn CryptoRng) {
        let Some(n) = self.link_node.get(&l).copied() else { return };
        let keys: BTreeSet<DevKey> = self.lost_bound.values().map(|(k, _)| *k).filter(|k| self.node_of.get(k) == Some(&n) && !self.bound.values().any(|b| b == k)).collect();
        for k in keys {
            if self.wants_rebind(&k) {
                self.send_link_binding(&k.0, None, l, now, rng);
            }
        }
    }

    /// M4 §15.16: whether a lost bound link of `acc` is worth replacing: in a first contact, or
    /// while own bundles sent without postage wait on it. Crossing dials can retire the bound link
    /// just after the manifest confirmed the contact, when the identity bundles are still on it;
    /// with the first-contact test alone they were all stamped at once (seconds on a slow phone).
    ///
    /// Bundles still being built for the lost link count too. Before, a link that went down
    /// between the start of a build job and its bundles was not replaced outside a first contact,
    /// and those bundles were stamped as soon as they were built.
    ///
    /// Rows to `acc` not built yet count as well (M4 §15.16, the stall fix): they are built for the
    /// lost link while the replacement is awaited (`direct_link_for`). Before, a bound link lost
    /// after the contact was confirmed but before its identity bundles were built was not
    /// replaced from this side, and those bundles were all minted.
    fn wants_rebind(&self, key: &DevKey) -> bool {
        let lost = |l: &u64| self.lost_bound.get(l).is_some_and(|(k, _)| k == key);
        let acc = &key.0;
        self.direct_rows.values().any(|(ls, _)| ls.iter().any(lost)) || self.building_direct.values().any(|ls| ls.iter().any(|(l, _)| lost(l))) || self.in_first_contact(acc) || self.unbuilt_to(acc)
    }

    /// Whether the outbox has rows to `acc` without a bundle yet, other than link bindings and
    /// fragments (which are always stamped).
    fn unbuilt_to(&self, acc: &[u8; 32]) -> bool {
        let Ok(mut st) = self.store.conn().prepare("SELECT envelope FROM outbox WHERE bundle IS NULL AND to_account = ?1") else { return false };
        st.query_map([&acc[..]], |r| r.get::<_, Vec<u8>>(0)).map(|it| it.flatten().any(|e| !self.must_stamp.contains(&h16(&e)) && !is_fragment(&e))).unwrap_or(false)
    }

    /// Publishes `bound` to the build jobs (`bound_share`), by contact device.
    fn share_bound(&self) {
        let by_dev: BTreeMap<DevKey, u64> = self.bound.iter().map(|(l, k)| (*k, *l)).collect();
        if let Ok(mut m) = self.bound_share.lock() {
            *m = by_dev;
        }
    }

    /// The router's copy of the bound links, as [`Self::share_bound`] for the internet node: which
    /// device each one is to, for the mailbox hand-overs (M5a §5.4), and which take bundles without
    /// postage. Both change together, also when a binding ends: a hand-over to a device that is no
    /// contact's any more proves nothing.
    fn router_bound(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let own = self.account.account_id;
        let mut outs = self.router.step(RIn::SetLinkDevices(self.bound.iter().map(|(l, (a, d))| (*l, *a, *d)).collect()), now, rng);
        // M5a §4.6: a link proven to be to an own device keeps the token bucket
        outs.extend(self.router.step(RIn::SetBucketed(self.bound.iter().filter(|(_, k)| k.0 == own).map(|(l, _)| *l).collect()), now, rng));
        outs.extend(self.router.step(RIn::SetBoundLinks(self.bound.keys().copied().collect()), now, rng));
        self.handle_router(outs, now, rng);
    }

    /// M4 §15.15: the tier-5 hint. A relayed link to a contact device sets it for
    /// `RELAY_HINT_MS`; a direct one clears it. Returns whether the set of hinted devices changed.
    fn set_relay_hint(&mut self, key: ([u8; 32], [u8; 16]), relayed: bool, now: u64) -> bool {
        let (hinted_changed, dirty) = apply_relay_hint(&mut self.relay_hint, key, relayed, now);
        if dirty {
            let v = encode_relay_hint(&self.relay_hint);
            let _ = self.store.transaction(|tx, _| Ok(tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('relay_hint', ?1)", params![v])?));
        }
        hinted_changed
    }

    /// M4 §15.15: contact device `key` has a bound link: the direct rows of its lost links go on it.
    fn repoint(&mut self, key: &DevKey, now: u64, rng: &mut dyn CryptoRng) {
        let Some(to) = self.bound.iter().find(|(_, k)| *k == key).map(|(l, _)| *l) else { return };
        let lost: Vec<u64> = self.lost_bound.iter().filter(|(_, (k, _))| k == key).map(|(l, _)| *l).collect();
        for from in lost {
            self.lost_bound.remove(&from);
            let mut n = 0;
            for (ls, _) in self.direct_rows.values_mut() {
                if let Some(l) = ls.iter_mut().find(|l| **l == from) {
                    *l = to;
                    n += 1;
                }
            }
            let outs = self.router.step(RIn::Repoint { from, to }, now, rng);
            self.handle_router(outs, now, rng);
            trace(format_args!("{n} bundles sent without postage moved to a replacement link"));
        }
    }

    /// M4 §15.15: the postage minted later for outbox row `row`: the router routes the bundle as
    /// any own bundle from now on, and the stored bundle carries the nonce.
    fn stamped(&mut self, row: i64, id: [u8; 16], nonce: [u8; 8], now: u64, rng: &mut dyn CryptoRng) {
        self.stamping.remove(&row);
        let stored: Option<Vec<u8>> = self.store.conn().query_row("SELECT bundle FROM outbox WHERE out_id = ?1", [row], |r| r.get(0)).ok().flatten();
        let Some(mut b) = stored.and_then(|v| Bundle::decode(&v).ok()) else { return };
        if b.bundle_id() != &id {
            return;
        }
        b.set_postage_nonce(nonce);
        let _ = self.store.conn().execute("UPDATE outbox SET bundle = ?1 WHERE out_id = ?2", params![b.encode().to_vec(), row]);
        let outs = self.router.step(RIn::Stamp { bundle_id: id, nonce }, now, rng);
        self.handle_router(outs, now, rng);
        self.dirty = true;
    }

    fn row_ack(&self, row: i64) -> Option<[u8; 16]> {
        let (env, s): (Vec<u8>, Option<Vec<u8>>) = self.store.conn().query_row("SELECT envelope, ack_secret_sealed FROM outbox WHERE out_id = ?1", [row], |r| Ok((r.get(0)?, r.get(1)?))).ok()?;
        let s = s?;
        let v = self.store.sealer().open("outbox", "ack_secret_sealed", &h16(&env), &s).ok()?;
        <[u8; 16]>::try_from(v.expose_secret()).ok()
    }

    /// Sends a content object to `peer`; its envelopes become outbox rows of this iteration.
    fn send_obj(&mut self, peer: &[u8; 32], ct: u8, payload: Vec<u8>, now: u64, rng: &mut dyn CryptoRng) -> Option<[u8; 8]> {
        if ct != ctype::MANIFEST {
            self.manifest_ahead(peer, now, rng);
        }
        let parents = self.dev.graphs.get(peer).map(|g| g.parents_for_new()).unwrap_or_default();
        let c = ContentObject { ctype: ct, sent_ms: now, parents, payload };
        let evs = match self.dev.send_content(peer, &c, now, rng) {
            Ok(evs) => evs,
            Err(e) => {
                // nothing was stored or sent (z1: an object `Content::parse` refuses is refused)
                trace(format_args!("send refused: content type {ct:#04x}, {e:?}"));
                self.refused.push((ct, e));
                return None;
            }
        };
        self.waits.extend(crate::forward::waiting(&evs, &self.account.account_id, peer));
        self.id_missed.extend(crate::forward::identity_missed(&evs, ct, peer));
        self.emit_rows(peer, evs)
    }

    /// §4.1: something was read here at `now` with receipts off. Each own other device gets a mark
    /// for it, and what was read since goes to it over a direct link ([`Self::read_step`]).
    fn own_read(&mut self, now: u64) {
        let (own, me) = (self.account.account_id, self.account.device.device_id);
        let devices: Vec<[u8; 16]> =
            account::load_manifest(&self.store, &own).ok().flatten().map(|(m, _)| m.devices.iter().map(|d| d.device_id).filter(|d| d != &me).collect()).unwrap_or_default();
        self.id_missed.extend(crate::forward::read_due(&own, &devices, now));
        for s in self.read_sent.values_mut() {
            s.look = true;
        }
        self.dirty = true;
    }

    /// §4.1: an own device (its mark `x`) gets what was read here with receipts off since it first
    /// missed one, each at its own time: as `Flow` frames on a direct link that is known to be to
    /// that device, never as a bundle. Whoever carried one would see it leave at the moment of
    /// reading, and that can be the contact. With no such link the mark waits.
    ///
    /// Nobody confirms a frame, and one can be lost with its link. So the mark goes once the link has
    /// stood for as long as a dead one can (`LINK_IDLE_TIMEOUT`, and a `LINK_KEEPALIVE` more); on
    /// another link all of it goes again, which changes nothing at a device that has it.
    fn read_step(&mut self, x: crate::forward::Due, now: u64, rng: &mut dyn CryptoRng) {
        let (own, dev, _, since) = x;
        // a setup that goes along, a first one, a copy or that of a new session, would be a bundle
        let Some(link) = self.repair.list_link(&dev).filter(|_| self.dev.sends_no_setup(&own, &dev)) else { return };
        let mut s = match self.read_sent.remove(&dev) {
            Some(s) if s.link == link => s,
            _ => crate::forward::ReadSent { link, at_ms: now, ids: BTreeSet::new(), look: true },
        };
        if self.pace.get(&link).is_some_and(|p| !p.queue.is_empty()) {
            // what was sealed for this link waits for its turn: neither more of it, nor is any of
            // it proven to have gone
            s.at_ms = now;
        } else if s.look {
            // the earliest first, in parts, each once the last one has left
            if let Ok((reads, more)) = crate::forward::read_since(self.store.conn(), &own, since, &s.ids) {
                s.look = more;
                for (peer, at, ids) in reads {
                    for ids in ids.chunks(50) {
                        // the parts before may have used this session up (M1b §3.7 rule 5)
                        if !self.dev.sends_no_setup(&own, &dev) {
                            s.look = true;
                            continue;
                        }
                        let c = ContentObject { ctype: ctype::READ, sent_ms: at, parents: Vec::new(), payload: ids_payload(ids) };
                        let Ok(evs) = self.dev.send_own_read(&peer, &c, &dev, now, rng) else {
                            s.look = true;
                            continue;
                        };
                        self.link_only(link, evs);
                        s.ids.extend(ids);
                        s.at_ms = now;
                    }
                }
            }
        } else if now < s.at_ms {
            // the clock was set back
            s.at_ms = now;
        } else if now - s.at_ms >= (LINK_IDLE_TIMEOUT + LINK_KEEPALIVE).as_millis() as u64 {
            self.id_sent.push(x);
            self.dirty = true;
            return;
        }
        self.read_sent.insert(dev, s);
    }

    /// The session's events of a send to `peer`: its envelopes become outbox rows of this
    /// iteration, its message an arrival.
    fn emit_rows(&mut self, peer: &[u8; 32], evs: Vec<SEv>) -> Option<[u8; 8]> {
        // the own conversation: the own manifest or a prekey record of its devices, for all of
        // them (a `SYNC` goes through `emit_own` itself)
        if *peer == self.account.account_id {
            self.emit_own(evs, &OwnRef::Records);
            return None;
        }
        self.dirty = true;
        let conv = conv_of(peer);
        for e in &evs {
            if let SEv::Msg { id, content, .. } = e {
                let pos = self.dev.graphs.get(peer).map(|g| g.order().iter().position(|x| x == id).unwrap_or(0) as i64).unwrap_or(0);
                self.arrivals.push(Arrived { conv, id: *id, sender: self.account.account_id, graph_pos: pos, content: content.clone() });
            }
        }
        let (rows, mid) = out_rows(peer, &self.account.account_id, &evs);
        self.out.extend(rows);
        mid
    }

    /// M1b §3.7 rule 4: the copies of setups that a tick sends by themselves, to contacts' devices.
    /// Those to own devices, `own_setups` decides.
    fn emit_copies(&mut self, evs: &[SEv]) {
        let own = self.account.account_id;
        let account = |e: &SEv| if let SEv::Emit { to: Some(t), .. } = e { Some(t.account) } else { None };
        for evs in evs.chunk_by(|a, b| account(a) == account(b)) {
            if let Some(peer) = evs.first().and_then(account) {
                self.out.extend(out_rows(&peer, &own, evs).0);
            }
        }
    }

    /// A send in the own conversation, or of somebody else's message, to own other devices: its
    /// envelopes become outbox rows of this iteration that say what they carry, so that it can be
    /// sealed anew (`own_again`). A setup among them carries nothing.
    fn emit_own(&mut self, evs: Vec<SEv>, what: &OwnRef) {
        self.dirty = true;
        let own = self.account.account_id;
        let (mut rows, _) = out_rows(&own, &own, &evs);
        for r in rows.iter_mut().filter(|r| r.kind != KIND_SETUP) {
            r.own_ref = Some(what.encode());
        }
        self.out.extend(rows);
    }

    /// The frames go after the commit that stores the sessions' steps: one that went before it was
    /// lost to a stop or a failed commit, and the next message had its key again.
    fn send_typing(&mut self, peer: &[u8; 32], on: bool, now: u64, rng: &mut dyn CryptoRng) {
        let Some(k) = self.contacts.get(peer).and_then(|c| c.tag_key.as_ref()) else { return };
        let devs: Vec<[u8; 16]> = self.dev.known.iter().filter(|x| &x.account == peer).map(|x| x.device_id).collect();
        let tags: Vec<[u8; 8]> = devs.iter().map(|d| outbound::device_tag(k, d, now)).collect();
        let targets = self.router.links_for_tags(&tags);
        if targets.is_empty() {
            return; // no live flow: dropped, never a bundle (HLD §6.5)
        }
        let c = ContentObject { ctype: ctype::TYPING, sent_ms: now, parents: Vec::new(), payload: vec![u8::from(on)] };
        let Ok(evs) = self.dev.send_ephemeral(peer, &c, now, rng) else { return };
        self.dirty = true;
        for pt in flow_frames(evs).0 {
            self.sync_frames.extend(targets.iter().map(|l| (*l, pt.clone())));
        }
    }

    /// The contact's messages of a conversation that are unread, up to message `up_to` in its order.
    fn unread_up_to(&self, conv: &[u8; 16], up_to: &[u8; 8]) -> Vec<[u8; 8]> {
        let own = self.account.account_id;
        let read = || -> Result<Vec<Vec<u8>>, hp_store::sql::Error> {
            let c = self.store.conn();
            let pos: i64 = c.query_row("SELECT graph_pos FROM message WHERE conv_id = ?1 AND message_id = ?2", params![&conv[..], &up_to[..]], |r| r.get(0))?;
            let mut st = c.prepare("SELECT message_id FROM message WHERE conv_id = ?1 AND sender_account_id != ?2 AND read_ms IS NULL AND graph_pos <= ?3 AND content_type IN (1, 2, 11)")?;
            st.query_map(params![&conv[..], &own[..], pos], |r| r.get(0))?.collect()
        };
        read().unwrap_or_default().iter().filter_map(|i| i.as_slice().try_into().ok()).collect()
    }

    /// Router outputs: frames go out after the commit; bundles for us go to the session layer.
    fn handle_router(&mut self, outs: Vec<ROut>, now: u64, rng: &mut dyn CryptoRng) {
        for o in outs {
            match o {
                ROut::Frame { link, plaintext } => self.frames.push((link, plaintext)),
                ROut::ToSession { envelope, bundle_id, .. } => {
                    trace(format_args!("bundle to the session layer"));
                    let rl = self.recv_link.remove(&bundle_id);
                    if let Some(l) = rl
                        && !self.anchor_links.is_empty()
                        && !self.anchor_links.contains(&l)
                    {
                        self.own_off_anchor += 1;
                    }
                    // M4 §15.15: without postage, only a session's messages and content chunks;
                    // never a setup, a contact request or an invite bundle (those stay minted)
                    if self.router.is_unstamped(&bundle_id) && !matches!(Envelope::decode(&envelope[..]), Ok(Envelope::Ratchet(_)) | Ok(Envelope::Chunk(_))) {
                        trace(format_args!("unstamped bundle refused: not a session message"));
                        self.no_ack_after.push((bundle_id, Taken::No));
                        continue;
                    }
                    self.deliver_link = rl;
                    let tag = self.next_tag;
                    self.next_tag += 1;
                    self.tag_bundle.insert(tag, bundle_id);
                    if let Ok(Envelope::Fragment(f)) = Envelope::decode(&envelope[..]) {
                        self.frag_bundle.insert((f.object_id, f.index), bundle_id);
                    }
                    // M5a §2.5 (orch, 7808670964): a setup held from this bundle counts against the
                    // share of the account of the bound link it came on; none when no bound link
                    // brought it (another node's, a mailbox's). A setup's pieces take their share of
                    // the pending objects from that account, or from the link (M1b §6.4)
                    let from = rl.map_or(Bringer::Unknown, |l| self.bound.get(&l).map_or(Bringer::Link(l), |k| Bringer::Account(k.0)));
                    let evs = self.dev.deliver_on(tag, &envelope[..], now, rng, from);
                    self.dirty = true;
                    // answer the router for every delivered bundle (after the commit): consumed
                    // ones with their ack secret (or none: chunks, fragments), failed ones are kept
                    let got = |r: &[&str]| evs.iter().any(|e| matches!(e, SEv::Recv { tag: t, result } if *t == tag && r.contains(result)));
                    // a setup that opened was for this device, whatever became of it: how it is carried
                    // on must not say whether the account it claims is a contact here
                    let taken = if self.dev.setup_opened() || got(&["ok", "held", "dup"]) {
                        Taken::Yes
                    } else if got(&["HoldFull"]) {
                        Taken::NoRoom
                    } else {
                        Taken::No
                    };
                    let has_ack = evs.iter().any(|e| matches!(e, SEv::Ack { tag: Some(t), .. } if *t == tag));
                    if !has_ack {
                        self.no_ack_after.push((bundle_id, taken));
                    }
                    // events go to the API through the commit's effects; typing uses no channel
                    self.pending_session(evs, now);
                    self.send_gaps(now, rng);
                    self.deliver_link = None;
                }
                ROut::Event(RouteEvent::Transfer { bundle_id, link, .. }) => {
                    self.carried.push(bundle_id);
                    // M4 §6.2: a cloaked own bundle reaches the session right after its hand-over
                    // to an anchor; it counts as having come through that anchor
                    if self.anchor_links.contains(&link) && self.recv_link.contains_key(&bundle_id) {
                        self.recv_link.insert(bundle_id, link);
                    }
                }
                ROut::Event(RouteEvent::Purged { bundle_id }) => self.purged.push(bundle_id),
                ROut::Event(RouteEvent::Received { bundle_id, link: Some(l) }) => {
                    if self.recv_link.len() > 4096 {
                        self.recv_link.clear();
                    }
                    self.recv_link.insert(bundle_id, l);
                }
                ROut::Event(RouteEvent::Refused { reason, .. }) => trace(format_args!("router refused a bundle: {reason}")),
                ROut::Event(_) => {}
            }
        }
    }

    fn pending_session(&mut self, evs: Vec<SEv>, now: u64) {
        let (tx, _rx) = mpsc::unbounded_channel();
        self.session_events(evs, &tx, now);
    }

    /// The session layer's events.
    fn session_events(&mut self, evs: Vec<SEv>, api_ev: &mpsc::UnboundedSender<Event>, now: u64) {
        let own = self.account.account_id;
        for e in evs {
            // M5a §4.6: an own device that something came from (it acknowledges messages too)
            if let SEv::PeerAck { account, device } | SEv::Control { account, device, .. } | SEv::Ephemeral { account, device, .. } = &e
                && *account == own
            {
                self.pair_from.insert(*device);
            }
            match e {
                SEv::Msg { conv, id, content, direct, from_peer } => {
                    let Ok(obj) = ContentObject::decode(&content) else { continue };
                    let sender = self.dev.graphs.get(&conv).and_then(|g| g.nodes.get(&id)).map(|n| n.sender_account).unwrap_or(conv);
                    let sender_dev = self.dev.graphs.get(&conv).and_then(|g| g.nodes.get(&id)).map(|n| n.sender_device);
                    if sender != own {
                        self.sighting(sender);
                    }
                    if sender == own {
                        // an own other device's copy: only its prekey record is applied here
                        if let Some(op) = own_copy_op(&own, &sender, &obj) {
                            self.identity.push(op);
                        }
                        if let Some(d) = sender_dev
                            && d != self.account.device.device_id
                        {
                            self.own_seen.push(d);
                            // §4.1: a message of the conversation is applied here as on the device
                            // that wrote it (`view::arrive` knows the own account): shown, edited,
                            // deleted, timed. Only from a session with a current own device; no
                            // receipt, no forward, and never a binding or an identity object
                            if from_peer && obj.ctype < ctype::MANIFEST && own_sender_current(&self.store, &self.account, sender_dev) {
                                let pos = self.dev.graphs.get(&conv).map(|g| g.order().iter().position(|x| *x == id).unwrap_or(0) as i64).unwrap_or(0);
                                self.reorder.entry(conv).or_default().push(id);
                                self.arrivals.push(Arrived { conv: conv_of(&conv), id, sender, graph_pos: pos, content });
                            }
                        }
                        continue;
                    }
                    let c = conv_of(&conv);
                    let pos = self.dev.graphs.get(&conv).map(|g| g.order().iter().position(|x| *x == id).unwrap_or(0) as i64).unwrap_or(0);
                    self.reorder.entry(conv).or_default().push(id);
                    // M4 §15.15: a contact's link binding (applied after the commit)
                    if obj.ctype == ctype::LINK_BINDING {
                        // §15.34: only from the session's own peer device (`direct`); a re-sent
                        // binding names a device by claim only, and is dropped
                        if let Ok(hp_wire::session::Content::LinkBinding { answer, value }) = hp_wire::session::Content::parse(&obj)
                            && direct
                            && let Some(dev) = sender_dev
                        {
                            self.bindings_in.push((sender, dev, answer, value, self.deliver_link));
                        }
                        continue;
                    }
                    let direct_dev = sender_dev.filter(|_| from_peer && sender == conv);
                    if let Some(d) = direct_dev {
                        self.id_shown.insert((conv, d));
                    }
                    // a receipt also for the objects that the contact sends until it has one
                    // (M1a §5.4, `idsent`)
                    if crate::idsent::needs_receipt(obj.ctype) && direct_dev.is_some() {
                        let r = self.receipts.entry(conv).or_insert((now, Vec::new()));
                        r.1.push(id);
                    }
                    if let (Some(d), Ok(hp_wire::session::Content::Delivered(ids))) = (direct_dev, hp_wire::session::Content::parse(&obj)) {
                        self.id_got.extend(ids.into_iter().map(|i| ((conv, d), i)));
                    }
                    if obj.ctype >= ctype::MANIFEST {
                        self.identity.push(control_op(conv, &obj, sender_dev, from_peer));
                        continue;
                    }
                    if view::is_shown(obj.ctype) {
                        let r = self.receipts.entry(conv).or_insert((now, Vec::new()));
                        r.1.push(id);
                    }
                    // M5a §4.5 rule A: a contact's message from its own device (not a re-send or a
                    // forward), for a new own device that may not have it
                    if let Some(d) = direct_dev {
                        let _ = crate::forward::on_contact_message(&mut self.store, &self.dev, &conv, &d, &id, now);
                    }
                    self.arrivals.push(Arrived { conv: c, id, sender, graph_pos: pos, content });
                }
                SEv::Ack { tag: Some(t), ack } => {
                    if let Some(b) = self.tag_bundle.get(&t) {
                        self.acks_after.push((*b, ack));
                    }
                }
                SEv::FragmentAck { object_id, index, ack } => {
                    if let Some(b) = self.frag_bundle.get(&(object_id, index)) {
                        self.acks_after.push((*b, ack));
                    }
                }
                SEv::ContactRequest { request } => self.identity.push(IdOp::Request(request, self.deliver_link)),
                SEv::InviteBundle { sealed } => self.identity.push(IdOp::Bundle(sealed)),
                SEv::PeerAck { account, .. } => {
                    if account != own {
                        self.sighting(account);
                    }
                    self.identity.push(IdOp::PeerAck(account));
                }
                SEv::Control { account, device, ctype: ct, sent_ms, payload } => {
                    // M5a §4.1, §4.4: a `SYNC` from an own other device goes to the repair (applied
                    // after the commit); from anyone else it is dropped
                    // M5a §4.6: a pair key's message, from an own other device alone (the session
                    // layer takes no other): before this step's commit
                    if ct == ctype::PAIR_KEY {
                        if account == own {
                            self.pair_in.push((device, payload));
                            self.dirty = true;
                        }
                        continue;
                    }
                    if ct == ctype::SYNC {
                        if let Some((d, p)) = own_sync(&own, &account, device, &payload) {
                            // M5a §5.2: the choice's chooser counts the own devices heard from
                            self.duty.heard_from(d, now);
                            self.repair.heard(d, p);
                        }
                        continue;
                    }
                    if account != own {
                        self.sighting(account);
                    }
                    // M5a §5 (step 6d): a contact's mailbox object goes to the duty driver
                    if let Some(op) = mailbox_op(&own, &account, ct, sent_ms, &payload) {
                        self.identity.push(op);
                        continue;
                    }
                    // M5a §6.1 (step 6e): the backup's pieces and answers
                    if let Some(op) = backup_op(&own, &account, device, ct, sent_ms, &payload, self.flow_link) {
                        self.identity.push(op);
                        continue;
                    }
                    // the own manifest from an own other device (step 6a)
                    if let Some(op) = own_direct_op(&own, &account, device, ct, payload) {
                        self.identity.push(op);
                    }
                }
                SEv::OwnRead { device, conv, at_ms, ids } => {
                    if own_sender_current(&self.store, &self.account, Some(device)) {
                        self.own_reads.push((conv, at_ms, ids));
                        self.dirty = true;
                    }
                }
                SEv::Offer { device, conv, ctype: ct, ids } => self.offer(device, conv, ct, &ids, now),
                // M1a §5.4: it came again, so its sender has no receipt: the first one was lost
                SEv::Again { device, conv, ctype: ct, id } => {
                    self.id_shown.insert((conv, device));
                    if crate::idsent::needs_receipt(ct) {
                        let r = self.receipts.entry(conv).or_insert((now, Vec::new()));
                        if !r.1.contains(&id) {
                            r.1.push(id);
                        }
                    }
                }
                SEv::Ephemeral { account, content, .. } => {
                    if let Ok(o) = ContentObject::decode(&content)
                        && o.ctype == ctype::TYPING
                    {
                        let on = o.payload.first() == Some(&1);
                        if on {
                            self.typing_rx.insert(account, now);
                        } else {
                            self.typing_rx.remove(&account);
                        }
                        let _ = api_ev.send(Event::Typing { conv: ConvId(conv_of(&account)), on });
                    }
                }
                _ => {}
            }
        }
    }

    /// M5a §4.5 rule A: an offer of ids (`HAVE_IDS`, on the new device) or a gap request
    /// (`GAP_REQUEST`, on the device that forwards) from own device `device` about contact
    /// `conv`'s conversation. Taken only from a current own device; the session layer passes
    /// neither from a contact.
    fn offer(&mut self, device: [u8; 16], conv: [u8; 32], ct: u8, ids: &[[u8; 8]], now: u64) {
        let current = own_sender_current(&self.store, &self.account, Some(device));
        if !current || device == self.account.device.device_id || self.dev.blocked.contains(&conv) {
            return;
        }
        match ct {
            ctype::HAVE_IDS => {
                let lack = crate::forward::lacking(&self.dev, &conv, ids);
                if !lack.is_empty() {
                    self.gaps_out.push((device, conv, lack));
                }
            }
            ctype::GAP_REQUEST => {
                let n = crate::forward::answer_gap(&mut self.store, &self.dev, &device, current, &conv, ids, now).unwrap_or(0);
                self.dirty |= n > 0;
            }
            _ => {}
        }
    }

    /// The gap requests that answer offers (`offer`): to the own device that offered.
    fn send_gaps(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        for (device, conv, ids) in std::mem::take(&mut self.gaps_out) {
            let c = crate::forward::offer_object(ctype::GAP_REQUEST, &ids, now);
            if let Ok(evs) = self.dev.send_offer_to(&device, &conv, &c, now, rng) {
                self.emit_own(evs, &OwnRef::Ids { ctype: ctype::GAP_REQUEST, conv, ids });
            }
        }
    }

    /// M5a §4.5 rule A: the offers of ids that are due, to new own devices with a session, then
    /// the upkeep of the windows that ended (`forward::round`).
    fn forward_offers(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let own = self.account.account_id;
        let with_session: BTreeSet<[u8; 16]> = self.dev.sessions.iter().filter(|s| s.peer_account == own).map(|s| s.peer_device).collect();
        let Ok(due) = crate::forward::round(&mut self.store, now, &|d| with_session.contains(d)) else { return };
        for (n, peer, ids) in due {
            let c = crate::forward::offer_object(ctype::HAVE_IDS, &ids, now);
            if let Ok(evs) = self.dev.send_offer_to(&n, &peer, &c, now, rng)
                && evs.iter().any(|e| matches!(e, SEv::Emit { to: Some(_), .. }))
            {
                self.emit_own(evs, &OwnRef::Ids { ctype: ctype::HAVE_IDS, conv: peer, ids: ids.clone() });
                self.offers_sent.push((n, peer, ids));
            }
        }
    }

    /// M5a §4.5: the forwards (rule A) and re-sends (rule B) whose session exists. A row whose
    /// message is no longer held, or that the session layer refuses, can never go and leaves with
    /// the next commit, as the rows sent do.
    fn forward_step(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        // M5a §3.2, R1: a revocation's manifest leaves in an engine step of its own
        if self.aks_held {
            return;
        }
        self.send_gaps(now, rng);
        self.identity_step(now, rng);
        let own = self.account.account_id;
        for (o, evs) in crate::forward::send_ready(self.store.conn(), &mut self.dev, &self.fwd_sent, now, rng) {
            match evs {
                Some(evs) if o.kind == crate::forward::KIND_FORWARD => {
                    self.emit_own(evs, &OwnRef::Forward { conv: o.conv, id: o.id });
                }
                Some(evs) => {
                    // the re-sent message keeps its id: its routing ack marks it acknowledged
                    let (mut rows, _) = out_rows(&o.conv, &own, &evs);
                    for r in rows.iter_mut().filter(|r| r.kind != KIND_SETUP) {
                        if r.to_account == Some(o.conv) {
                            r.message_id = Some(o.id);
                        } else {
                            // an own device's (`KIND_OWN`): it can be sealed anew (`own_again`)
                            r.own_ref = Some(OwnRef::Message { conv: o.conv, id: o.id }.encode());
                        }
                    }
                    self.out.extend(rows);
                }
                // nor does it wait for a receipt any more (`idsent`)
                None => self.id_got.push(((o.to_account, o.to_device), o.id)),
            }
            self.fwd_sent.push(o);
            self.dirty = true;
        }
        self.own_setups(now, rng);
        self.send_again(now, rng);
    }

    /// M5a §4.1 (step 8; orch, 7976020374): the setups to own devices whose copy is due (M1b §3.7
    /// rule 4). The same bytes go only under the tag they went under, which their bundles show.
    /// Under a later tag: nothing while a setup's bundles are still on their way (they live as long
    /// as any), and then what still waits goes again, sealed anew: in a new session if the old one is
    /// the one in use, else in that one.
    fn own_setups(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let own = self.account.account_id;
        for d in std::mem::take(&mut self.dev.setup_due) {
            let sealed = |out: &[OutRow], setup: bool| out.iter().any(|r| r.to_account == Some(own) && r.to_device == Some(d) && (!setup || r.kind == KIND_SETUP));
            // a setup made in this iteration goes to the outbox first, where the rows below look
            if sealed(&self.out, true) {
                self.dev.setup_due.insert(d);
                self.dirty = true;
                continue;
            }
            let mut late = Vec::new();
            for s in self.dev.own_setups_due(&d, now) {
                match self.setup_place(&d, &s, now) {
                    SetupPlace::SameTag => {
                        if let Ok(evs) = self.dev.resend_setup(&s.session, now) {
                            self.emit_setup(&d, evs, now);
                        }
                    }
                    SetupPlace::OtherTag => late.push(s),
                }
            }
            if late.is_empty() {
                continue;
            }
            let there = |sql: &str| self.store.conn().query_row(sql, params![&own[..], &d[..], KIND_SETUP], |_| Ok(())).optional();
            if !matches!(there("SELECT 1 FROM outbox WHERE to_account = ?1 AND to_device = ?2 AND kind = ?3 AND bundle_id IS NOT NULL LIMIT 1"), Ok(None)) {
                continue;
            }
            // what this iteration sealed in the old session goes once it is stored: then the new
            // session starts
            if sealed(&self.out, false) {
                self.dev.setup_due.insert(d);
                self.dirty = true;
                continue;
            }
            // a session that isn't used any more: only what went in it can still need its setup
            let renew = late.iter().any(|s| s.in_use);
            if renew || !matches!(there("SELECT 1 FROM outbox WHERE to_account = ?1 AND to_device = ?2 AND kind != ?3 LIMIT 1"), Ok(None)) {
                let r = self.store.transaction_with(|tx, _| {
                    hp_identity::aks_lag::send_anew(tx, &d)?;
                    hp_identity::own_again::reseal(tx, &own, &d, KIND_AKS_UPDATE, renew, now)
                });
                let Ok(x) = r else { continue };
                self.dropped(x, now, rng);
            }
            for s in late {
                self.dev.drop_setup(&s.session);
            }
            self.dirty = true;
        }
    }

    /// A setup that goes with whatever is sent next (M1b §3.7 rules 5 to 7), to an own device behind
    /// the own set: it goes at once, under the tag the device listens on, as in `emit_setup`. With
    /// no tag it would wait for the device to confirm the set, which it can only do in a session
    /// that it has.
    fn address_setups(&self, out: &mut [OutRow], now: u64) {
        let own = self.account.account_id;
        for r in out.iter_mut().filter(|r| r.kind == KIND_SETUP && r.tag0.is_none() && r.to_account == Some(own)) {
            if let Some(d) = r.to_device
                && matches!(self.store.conn().query_row("SELECT 1 FROM own_aks_lag WHERE device_id = ?1", [&d[..]], |_| Ok(())).optional(), Ok(Some(())))
            {
                r.tag0 = self.own_tag(&d, now);
            }
        }
    }

    /// Where a setup to own device `d` stands: under which tag its first piece went, by the bundle.
    fn setup_place(&self, d: &[u8; 16], s: &hp_session::device::OwnSetupDue, now: u64) -> SetupPlace {
        let own = self.account.account_id;
        let same_day = outbound::epoch_of(s.made_ms) == outbound::epoch_of(now);
        type Row = (Option<Vec<u8>>, Option<Vec<u8>>);
        let rows: Vec<Row> = self
            .store
            .conn()
            .prepare("SELECT bundle, tag0 FROM outbox WHERE to_account = ?1 AND to_device = ?2 AND kind = ?3 AND envelope = ?4")
            .and_then(|mut st| st.query_map(params![&own[..], &d[..], KIND_SETUP, &s.piece[..]], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect()))
            .unwrap_or_default();
        let tag = self.own_tag(d, now).map(|t| t.to_vec());
        // a row that isn't built yet goes under its stored tag, or else under the one of today
        let same = |(bundle, stored): &Row| match bundle.as_deref().and_then(|b| Bundle::decode(b).ok()) {
            Some(b) => Some(b.tags()[0].to_vec()) == tag,
            None => stored.is_none() || *stored == tag,
        };
        if same_day && !rows.is_empty() && rows.iter().all(same) { SetupPlace::SameTag } else { SetupPlace::OtherTag }
    }

    /// The device tag that own device `d` listens on: by the key it last confirmed when it is behind
    /// the own set (`aks_lag`), else by the current one.
    fn own_tag(&self, d: &[u8; 16], now: u64) -> Option<[u8; 8]> {
        let lag = hp_identity::aks_lag::lagging(&self.store).ok()?.into_iter().find(|l| l.device == *d);
        match lag {
            Some(l) => Some(outbound::device_tag(&SecretBytes::from_array(*l.tag_key.expose_secret()), d, now)),
            None => self.address(&self.account.account_id, Some(*d), now),
        }
    }

    /// The pieces of a setup to own device `d`: under the tag it listens on, also when it is
    /// behind the own set (`aks_lag`): without the setup it could open no `AksUpdate`.
    fn emit_setup(&mut self, d: &[u8; 16], evs: Vec<SEv>, now: u64) {
        self.dirty = true;
        let own = self.account.account_id;
        let lag = hp_identity::aks_lag::lagging(&self.store).unwrap_or_default().into_iter().find(|l| l.device == *d);
        let tag = lag.map(|l| outbound::device_tag(&SecretBytes::from_array(*l.tag_key.expose_secret()), d, now));
        let (mut rows, _) = out_rows(&own, &own, &evs);
        for r in &mut rows {
            r.tag0 = tag;
        }
        self.out.extend(rows);
    }

    /// What was dropped for own devices (`own_again`), as far as it can go now: each thing sealed
    /// anew for its device, in the order it first went. What can never go (its message is held no
    /// more; a forward of a contact that is blocked now) leaves with the next commit, as what went does. What has no
    /// session yet waits.
    fn send_again(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let own = self.account.account_id;
        let session = |d: &[u8; 16]| self.dev.active_session(&own, d).is_some();
        let Ok(due) = hp_identity::own_again::due(self.store.conn(), now, session, self.again_sent.len() + AGAIN_PER_STEP) else { return };
        for a in due {
            if self.again_sent.contains(&a.id) {
                continue;
            }
            let node = |conv: &[u8; 32], id: &[u8; 8]| self.dev.graphs.get(conv).and_then(|g| g.nodes.get(id)).map(|n| (n.sender_account, n.sender_device, n.content.clone()));
            let evs = match &a.what {
                OwnRef::Setup => {
                    let known = self.dev.known.iter().find(|k| k.account == own && k.device_id == a.device).cloned();
                    self.dev.retire_sessions(&a.device);
                    if let Some(evs) = known.and_then(|k| self.dev.setup(&k, None, now, rng).ok()) {
                        self.emit_setup(&a.device, evs, now);
                    }
                    self.again_sent.push(a.id);
                    self.dirty = true;
                    continue;
                }
                // also of a contact blocked since: the own history is the same on every own device
                OwnRef::Message { conv, id } => node(conv, id).map(|(_, _, c)| self.dev.copy_to_own(&a.device, conv, &c, now, rng)),
                OwnRef::Forward { conv, id } => node(conv, id).filter(|(s, ..)| s == conv && !self.dev.blocked.contains(conv)).map(|(_, d, c)| self.dev.forward_to(&a.device, conv, &d, &c, now, rng)),
                OwnRef::Ids { ctype, conv, ids } => Some(self.dev.send_offer_to(&a.device, conv, &crate::forward::offer_object(*ctype, ids, now), now, rng)),
                OwnRef::Records => own_records(&self.store, &self.account).map(|recs| {
                    let mut evs = Vec::new();
                    for (ct, payload) in recs {
                        evs.extend(self.dev.send_identity_to(&own, &a.device, &ContentObject { ctype: ct, sent_ms: now, parents: Vec::new(), payload }, now, rng)?);
                    }
                    Ok(evs)
                }),
                OwnRef::Round => {
                    self.repair.round_again(&a.device, now);
                    None
                }
                OwnRef::PairKey => {
                    self.pair_again = true;
                    None
                }
                // these wait in `sync_pending`
                OwnRef::Op { .. } => None,
            };
            match evs {
                Some(Ok(evs)) if !evs.iter().any(|e| matches!(e, SEv::Emit { to: Some(_), .. })) => continue,
                Some(Ok(evs)) => self.emit_own(evs, &a.what),
                Some(Err(_)) | None => {}
            }
            self.again_sent.push(a.id);
            self.dirty = true;
        }
    }

    /// Whether device `d` of `acc` may get this account's identity objects: an own device, or one of
    /// a contact that is neither blocked nor provisional; listed in its account's stored manifest.
    fn identity_goes_to(&self, acc: &[u8; 32], d: &[u8; 16]) -> bool {
        let own = acc == &self.account.account_id;
        (own || (!self.dev.blocked.contains(acc) && matches!(account::contact_state(&self.store, acc), Ok(Some(false)))))
            && account::load_manifest(&self.store, acc).ok().flatten().is_some_and(|(m, _)| m.devices.iter().any(|x| &x.device_id == d))
    }

    /// M5a §4.5: a device that had no session when this account's manifest, prekey records or
    /// address key set were sent (its mark in `identity_due`) gets the current ones, now that it
    /// has one: before the messages that waited for it. The marks go with the commit.
    fn identity_step(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let Ok(due) = crate::forward::identity_due(self.store.conn(), &|a, d| self.dev.active_session(a, d).is_some()) else { return };
        for x in due {
            let (acc, dev, what, _) = x;
            if self.id_sent.contains(&x) || !self.identity_goes_to(&acc, &dev) {
                continue;
            }
            if what == ctype::READ {
                self.read_step(x, now, rng);
                continue;
            }
            let objects: Vec<Vec<u8>> = match what {
                ctype::ADDRESS_KEY_SET => account::own_aks(&self.store, &self.account).ok().and_then(|s| s.encode().ok()).map(|b| b.to_vec()).into_iter().collect(),
                _ => {
                    let Ok(Some((m, bytes))) = account::load_manifest(&self.store, &self.account.account_id) else { continue };
                    match what {
                        ctype::MANIFEST => vec![bytes],
                        _ => {
                            let v = own_prekeys(&self.store, &self.account, &m);
                            // this device's own is always there: if it cannot be read now, later
                            if !v.iter().any(|(d, _)| d == &self.account.device.device_id) {
                                continue;
                            }
                            v.into_iter().filter(|(d, _)| d != &dev).map(|(_, r)| r).collect()
                        }
                    }
                }
            };
            // nothing could be read, so nothing was sent: the mark stays
            if !objects.is_empty() && objects.into_iter().all(|o| self.identity_to_device(&acc, &dev, what, o, now, rng)) {
                self.id_sent.push(x);
                self.dirty = true;
            }
        }
    }

    /// Sends one identity object to one device of `acc`: the message the account's other devices
    /// got, when it was this device that sent them this very object (so the conversation's graph
    /// is the same on all of them), else a new one. `false`: nothing went.
    fn identity_to_device(&mut self, acc: &[u8; 32], dev: &[u8; 16], ct: u8, payload: Vec<u8>, now: u64, rng: &mut dyn CryptoRng) -> bool {
        let (own, me) = (self.account.account_id, self.account.device.device_id);
        let sent = self.dev.graphs.get(acc).and_then(|g| {
            g.nodes
                .iter()
                .filter(|(_, n)| n.sender_account == own && n.sender_device == me && ContentObject::decode(&n.content).is_ok_and(|o| o.ctype == ct && o.payload == payload))
                .max_by_key(|(_, n)| n.sent_ms)
                .map(|(id, n)| (*id, n.content.clone()))
        });
        let went = |evs: &[SEv]| evs.iter().any(|e| matches!(e, SEv::Emit { to: Some(_), .. }));
        let tag = self.new_device_tag(acc, dev);
        if let Some((id, content)) = sent {
            let Ok(evs) = self.dev.resend_to(acc, &content, &[*dev], now, rng) else { return false };
            let (mut rows, _) = out_rows(acc, &own, &evs);
            for r in rows.iter_mut() {
                r.message_id = Some(id);
                r.tag0 = tag;
            }
            self.out.extend(rows);
            return went(&evs);
        }
        let parents = if acc == &own { Vec::new() } else { self.dev.graphs.get(acc).map(|g| g.parents_for_new()).unwrap_or_default() };
        let c = ContentObject { ctype: ct, sent_ms: now, parents, payload };
        let Ok(evs) = self.dev.send_identity_to(acc, dev, &c, now, rng) else { return false };
        let ok = went(&evs);
        let first = self.out.len();
        let mid = self.emit_rows(acc, evs);
        if tag.is_some() {
            self.out[first..].iter_mut().for_each(|r| r.tag0 = tag);
        }
        if ct == ctype::MANIFEST
            && acc != &own
            && let Some(m) = mid
        {
            let _ = crate::forward::manifest_sent_to(&mut self.store, acc, dev, &m);
        }
        ok
    }

    /// M5a §4.4: the repair's work (`Repair::step`): its `SYNC`s become outbox rows, and what an
    /// own device's op changed here reaches the session layer and the app. `true` when the
    /// contacts changed.
    ///
    /// Not while an own manifest waits to be queued (`manifest_not_queued`): a revocation's new set
    /// must not reach an own device before the manifest (R1's order). What was heard waits too.
    fn repair_step(&mut self, now: u64, rng: &mut dyn CryptoRng, ev: &mpsc::UnboundedSender<Event>) -> bool {
        if self.manifest_not_queued() {
            return false;
        }
        let joins = self.joins_under_way();
        // nor before the set's own op is made (`own_set_ops`): the one stored is an older set's
        let aks_wait = self.aks_held || self.aks_after_revoke || account::set_owed(&self.store).map_or(true, |o| o.aks_op.is_some());
        let mut step = self.repair.step(&mut self.store, &self.account, &mut self.dev, aks_wait, now, rng);
        let sends = step.sends();
        for u in step.aks {
            self.aks_update(u, now, rng);
        }
        // the rows that waited for an own device to hold the own set are built after this commit
        self.dirty |= step.caught_up;
        for (what, evs) in sends {
            self.emit_own(evs, &what);
        }
        for (link, evs) in step.link {
            self.link_only(link, evs);
        }
        let mut refresh = false;
        let mut aks = false;
        // M5a §5 (step 6d): what own devices' mailbox ops changed here, for the duty driver
        let mut duty = crate::duty::Out::default();
        for n in step.mailbox {
            duty.news(n);
        }
        // what an own device's `ContactAdded` took from a contact this device had already: before
        // the session rule below, and before the next commit, which would write its sessions back
        for n in step.contacts {
            self.contact_news(n, now, rng);
        }
        // M5a §2.5 step 6 (the session rule): a contact or a contact's record an own device's op
        // gave here
        let mut set_up: Vec<[u8; 32]> = Vec::new();
        for f in step.effects {
            if let hp_identity::syncstore::Effect::ContactAdded(acc) | hp_identity::syncstore::Effect::ContactPrekey(acc) = f
                && !set_up.contains(&acc)
            {
                set_up.push(acc);
            }
            aks |= f == hp_identity::syncstore::Effect::AksChanged;
            duty.duties |= matches!(f, hp_identity::syncstore::Effect::DutyChanged(_));
            // M5a §5.6 (test M5): the duty and bucket of an owner that was blocked or removed go
            // from the router too (the store's went with the op)
            if let hp_identity::syncstore::Effect::Blocked(acc) | hp_identity::syncstore::Effect::ContactRemoved(acc) = &f {
                let outs = self.router.step(RIn::DropDuty(*acc), now, rng);
                self.handle_router(outs, now, rng);
            }
            if let hp_identity::syncstore::Effect::Blocked(acc) = &f {
                self.end_join(acc, &joins, now, rng);
            }
            refresh |= self.sync_effect(f, ev, rng);
        }
        if !set_up.is_empty() {
            self.set_up_contacts(&set_up, now, rng);
        }
        // the duties first: a received set below gives the router the same whole set
        self.duty_out(duty, now, rng);
        // another own device's address key set stands here now (M5a §4.3): the router listens on
        // it, as after a rotation made here; the old set's tags stay (the extra tags, refreshed)
        if aks && let Ok(set) = account::own_aks(&self.store, &self.account) {
            self.own_source(&set.tag_key, now, rng);
            self.dirty = true;
            refresh = true;
        }
        self.rebuild_own(now, rng);
        refresh
    }

    /// The contact's manifest came inside an own device's `ContactAdded` (M5a §4.2): what this run
    /// holds follows the store, as after the contact's own manifest ([`Self::identity_op`]).
    fn contact_news(&mut self, n: account::ContactNews, now: u64, rng: &mut dyn CryptoRng) {
        self.contact_devices_gone(&n.account, &n.removed, n.bundles, now, rng);
        self.owner_changed(&n.account, now, rng);
        // M1a §6.9: it may prove a request that claimed to be this account
        self.settle_claims(&n.account, now, rng);
    }

    /// A manifest of `account` that the store took dropped its devices `removed`: their sessions,
    /// rows not yet in the outbox and `bundles` (the own ones built for them) go here too.
    fn contact_devices_gone(&mut self, account: &[u8; 32], removed: &[[u8; 16]], bundles: Vec<[u8; 16]>, now: u64, rng: &mut dyn CryptoRng) {
        forget_removed(&mut self.dev, account, removed);
        let own = self.account.account_id;
        if *account == own {
            // M5a §4.4: a revoked own device is forgotten by the repair
            for d in removed {
                self.repair.forget(d);
                let _ = crate::forward::forget(&mut self.store, &own, d);
            }
        } else if !removed.is_empty() {
            // M5a §4.5 rule B: what no device of the contact acknowledged goes again to the
            // devices it keeps; on a new device, a forward may still name the dropped ones
            let own_device = self.account.device.device_id;
            let _ = crate::forward::dropped(&mut self.store, account, removed);
            let remaining: Vec<[u8; 16]> = known_from_manifest(&self.store, account).iter().map(|k| k.device_id).collect();
            let _ = crate::forward::queue_resends(&mut self.store, &own, &own_device, account, &conv_of(account), &remaining, now);
            let added = crate::forward::own_added_ms(&self.store, &own, &own_device);
            let _ = crate::forward::note_dropped(&mut self.store, added, account, removed, now);
            self.dev.link_devices = crate::forward::link_devices(self.store.conn(), now);
        }
        // rows an identity op earlier in this batch queued for them, not yet in the outbox
        // (Stand-in, issue #1, upkeep point 6)
        drop_queued(&mut self.out, account, removed);
        drop_queued(&mut self.setup_rows, account, removed);
        self.drop_bundles(bundles, now, rng);
    }

    fn drop_bundles(&mut self, bundles: Vec<[u8; 16]>, now: u64, rng: &mut dyn CryptoRng) {
        if !bundles.is_empty() {
            let outs = self.router.step(RIn::DropOwn(bundles), now, rng);
            self.handle_router(outs, now, rng);
        }
    }

    /// M5a §2.5 step 6 (the session rule): the setups of [`contact_setups`] become outbox rows of
    /// this iteration.
    fn set_up_contacts(&mut self, accounts: &[[u8; 32]], now: u64, rng: &mut dyn CryptoRng) {
        for (acc, evs) in contact_setups(&self.store, &self.account.account_id, &mut self.dev, accounts, now, rng) {
            self.dirty = true;
            let (rows, _) = out_rows(&acc, &self.account.account_id, &evs);
            self.setup_rows.extend(rows);
        }
    }

    /// The session rule's check after a start: `START_SETUP_CONTACTS_PER_TICK` contacts a tick,
    /// until each has been looked at once. Not while commits fail (`setup_rows`, `aks_held`), so
    /// that what waits in memory stays small.
    fn start_setups(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        if self.setup_check.is_empty() || self.aks_held || !self.setup_rows.is_empty() {
            return;
        }
        let n = self.setup_check.len().min(hp_wire::consts::START_SETUP_CONTACTS_PER_TICK);
        let batch: Vec<[u8; 32]> = self.setup_check.drain(..n).collect();
        self.set_up_contacts(&batch, now, rng);
    }

    /// Whether `ev`, from a contact's manifest just accepted, says that prekey records which
    /// waited for it are stored now: then the session rule runs for that contact (orch,
    /// 7949644726: such a record counts as one that comes late).
    fn late_prekeys(&mut self, ev: &Option<account::IdentityEvent>, now: u64, rng: &mut dyn CryptoRng) {
        if let Some(account::IdentityEvent::PrekeysAcceptedLate { account_id, devices }) = ev {
            trace(format_args!("{} prekey records accepted late", devices.len()));
            self.set_up_contacts(&[*account_id], now, rng);
        }
    }

    /// M5a §4.3 (step 8; orch, 7973979922, 7976020374): an own device is known to hold the set that
    /// stands. What it has not acknowledged and was built before goes again under that set, sealed
    /// anew (`send_again`): it may have stopped listening on the old one's tags. The old envelopes
    /// may still arrive, and a message it has it takes once.
    fn rebuild_own(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let Ok(r) = hp_identity::aks_lag::rebuild(&mut self.store, &self.account.account_id, KIND_AKS_UPDATE, &|d| self.dev.unanswered(d), now) else { return };
        self.dropped(r, now, rng);
    }

    /// Outbox rows for own devices were dropped, or are to be built once more: what this run holds
    /// of them goes too, in the router and of builds under way.
    fn dropped(&mut self, r: hp_identity::own_again::Dropped, now: u64, rng: &mut dyn CryptoRng) {
        if r.rows.is_empty() {
            return;
        }
        self.built_rows.retain(|(row, _, _)| {
            let old = r.rows.contains(row);
            if old {
                self.building_direct.remove(row);
            }
            !old
        });
        for row in &r.rows {
            self.direct_rows.remove(row);
            self.stamping.remove(row);
            if self.building.contains(row) {
                self.building_old.insert(*row);
            }
        }
        if !r.bundles.is_empty() {
            self.own_after.retain(|(b, _)| !r.bundles.contains(b.bundle_id()));
            let outs = self.router.step(RIn::DropOwn(r.bundles), now, rng);
            self.handle_router(outs, now, rng);
        }
        self.dirty = true;
    }

    /// M5a §4.3 (step 8; orch, 7972913017): the newest `AksUpdate` to an own device that is behind
    /// the own set. On a live link to it as `Flow` frames, like a `SyncList`. Otherwise as outbox
    /// rows under the device tag of the key it last confirmed, the only rows that ever name an old
    /// own key: this op's session message and chunks, and a setup of the session that goes with
    /// them. A newer set's first send takes the place of the older one's rows.
    fn aks_update(&mut self, u: crate::repair::AksOut, now: u64, rng: &mut dyn CryptoRng) {
        self.dirty = true;
        let own = self.account.account_id;
        if u.first {
            let old: Vec<(i64, Option<Vec<u8>>)> = self
                .store
                .conn()
                .prepare("SELECT out_id, bundle_id FROM outbox WHERE kind = ?1 AND to_account = ?2 AND to_device = ?3")
                .and_then(|mut st| st.query_map(params![KIND_AKS_UPDATE, &own[..], &u.device[..]], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect()))
                .unwrap_or_default();
            let ids: Vec<[u8; 16]> = old.iter().filter_map(|(_, b)| b.as_deref()?.try_into().ok()).collect();
            for (id, _) in &old {
                let _ = self.store.conn().execute("DELETE FROM outbox WHERE out_id = ?1", [id]);
                self.direct_rows.remove(id);
            }
            if !ids.is_empty() {
                let outs = self.router.step(RIn::DropOwn(ids), now, rng);
                self.handle_router(outs, now, rng);
            }
        }
        let evs = match u.link {
            Some(link) => self.flow_only(link, u.evs),
            None => u.evs,
        };
        let tag = outbound::device_tag(&SecretBytes::from_array(*u.tag_key.expose_secret()), &u.device, now);
        let (mut rows, _) = out_rows(&own, &own, &evs);
        rows.retain(|r| r.to_account == Some(own) && r.to_device == Some(u.device));
        for r in &mut rows {
            // a setup among them stays one: `own_setups` looks for it, and a newer set, whose
            // `AksUpdate` goes in the same session, doesn't take its place
            if r.kind != KIND_SETUP {
                r.kind = KIND_AKS_UPDATE;
            }
            r.tag0 = Some(tag);
        }
        self.out.extend(rows);
    }

    /// M5a §4.4: one send of a `SyncList` on a live link: its session messages and content chunks
    /// become `Flow` frames for that link alone (`sync_frames`, sent after the commit). Anything
    /// else of the send (a setup sent again with it) is an ordinary outbox row, as any setup.
    fn link_only(&mut self, link: u64, evs: Vec<SEv>) {
        let own = self.account.account_id;
        let frames = self.flow_frames(&own, evs);
        self.sync_frames.extend(frames.into_iter().map(|pt| (link, pt)));
    }

    /// One send to a device of `peer` that goes on a live link only: its session messages and
    /// content chunks as `Flow` frames. Anything else of it becomes an ordinary outbox row.
    fn flow_frames(&mut self, peer: &[u8; 32], evs: Vec<SEv>) -> Vec<Vec<u8>> {
        self.dirty = true;
        let (frames, rest) = flow_frames(evs);
        if !rest.is_empty() {
            self.emit_rows(peer, rest);
        }
        frames
    }

    /// The session messages and content chunks of `evs` as `Flow` frames for `link` alone; returns
    /// what else the send holds to go out.
    fn flow_only(&mut self, link: u64, evs: Vec<SEv>) -> Vec<SEv> {
        let (frames, rest) = flow_frames(evs);
        self.sync_frames.extend(frames.into_iter().map(|pt| (link, pt)));
        rest
    }

    /// The settings read again from the store (one changed here or on another own device): read
    /// receipts, link previews and the account's name.
    fn reload_settings(&mut self) {
        self.read_receipts = setting_bool(&self.store, "read_receipts", self.read_receipts);
        self.link_previews = setting_bool(&self.store, "link_previews", self.link_previews);
        if let Ok(n) = self.store.conn().query_row("SELECT display_name FROM account WHERE id = 1", [], |r| r.get::<_, String>(0)) {
            self.account.display_name = n;
        }
    }

    /// What an own device's op changed in the tables, in memory (as the matching command does
    /// here, but without rotating keys: the device that made the op rotates them, and the new set
    /// comes by its own op).
    fn sync_effect(&mut self, f: hp_identity::syncstore::Effect, ev: &mpsc::UnboundedSender<Event>, rng: &mut dyn CryptoRng) -> bool {
        use hp_identity::syncstore::Effect as S;
        match f {
            S::Blocked(acc) => {
                self.dev.block(acc);
                // M5a §4.5 (B9): its rows went with the op; the devices a forward may name too
                self.dev.link_devices.retain(|(a, _)| *a != acc);
                self.contacts.remove(&acc);
                self.backup_dirty = true;
                let _ = ev.send(Event::Blocked { conv: ConvId(conv_of(&acc)), blocked: true });
                true
            }
            S::Unblocked(acc) => {
                self.dev.blocked.remove(&acc);
                self.backup_dirty = true;
                let _ = ev.send(Event::Blocked { conv: ConvId(conv_of(&acc)), blocked: false });
                false
            }
            S::ContactRemoved(acc) => {
                forget_account(&self.store, &mut self.dev, &acc);
                // the held setups' rows go with the next commit
                self.dirty = true;
                self.contacts.remove(&acc);
                self.backup_dirty = true;
                true
            }
            S::ContactChanged(_) => {
                self.backup_dirty = true;
                true
            }
            // a contact added on another own device (opkinds): the contact list is read again
            S::ContactAdded(_) => {
                self.backup_dirty = true;
                true
            }
            // a contact's prekey record from another own device (opkinds): the devices known for
            // sending are read again (the setup itself is `repair_step`'s)
            S::ContactPrekey(_) => {
                self.backup_dirty = true;
                true
            }
            // an invite another own device made or changed (opkinds): a reusable one's bundle is
            // sealed here with this account, and the invite tags are refreshed
            S::InviteChanged(tag) => {
                if let Err(e) = account::reseal_invite(&mut self.store, &self.account, &tag, rng) {
                    trace(format_args!("sync: invite bundle: {e:?}"));
                }
                self.backup_dirty = true;
                true
            }
            S::InviteRevoked(_) => {
                self.store.note_key_deletion();
                self.backup_dirty = true;
                true
            }
            // a request answered on another own device left the lanes here
            S::RequestDone(_) => false,
            S::SettingChanged => {
                self.reload_settings();
                self.backup_dirty = true;
                false
            }
            S::ConversationChanged(_) => {
                self.backup_dirty = true;
                false
            }
            // the router's sources follow in `repair_step`
            S::AksChanged => {
                self.backup_dirty = true;
                false
            }
            S::MailboxesChanged => {
                self.on_mailboxes_changed();
                false
            }
            // serving an owner: the router gets the whole duty set again (`repair_step`)
            S::DutyChanged(_) => false,
            S::Other => false,
        }
    }

    /// The rows of `fx` whose stored content object was replaced: the graph in memory takes it, so
    /// a text that is gone from the store is gone from memory too, without a restart.
    fn take_bodies(&mut self, fx: &[Effect]) {
        if !fx.iter().any(|f| matches!(f, Effect::Body { .. })) {
            return;
        }
        // one statement in one read transaction for them all, since an expiry pass can name
        // thousands: 6 ms for 10 000 rows, against 1 420 ms with `prepare_cached` for each
        // (2026-12-22; `view::apply_held` met the same)
        let Ok(tx) = self.store.conn().unchecked_transaction() else { return };
        let Ok(mut st) = tx.prepare("SELECT c.peer_account_id, m.body FROM message m JOIN conversation c ON c.conv_id = m.conv_id WHERE m.conv_id = ?1 AND m.message_id = ?2") else { return };
        for f in fx {
            let Effect::Body { conv, id } = f else { continue };
            let row = st.query_row(params![&conv[..], &id[..]], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, Vec<u8>>(1)?)));
            if let Ok((peer, body)) = row
                && let Ok(peer) = <[u8; 32]>::try_from(peer.as_slice())
            {
                self.dev.replace_content(&peer, id, body);
            }
        }
    }

    fn emit_effect(&self, f: &Effect, ev: &mpsc::UnboundedSender<Event>) {
        let own = self.account.account_id;
        match f {
            Effect::New { conv, id, own: mine } => {
                if let Ok(Some(item)) = view::item(self.store.conn(), conv, id, &own) {
                    let _ = ev.send(if *mine { Event::MessageChanged { conv: ConvId(*conv), item } } else { Event::MessageReceived { conv: ConvId(*conv), item } });
                }
            }
            Effect::Changed { conv, id } => {
                if let Ok(Some(item)) = view::item(self.store.conn(), conv, id, &own) {
                    let _ = ev.send(Event::MessageChanged { conv: ConvId(*conv), item });
                }
            }
            Effect::State { conv, id, state } => {
                let _ = ev.send(Event::MessageStateChanged { conv: ConvId(*conv), id: MessageId(*id), state: *state });
            }
            Effect::Removed { conv, id } => {
                let _ = ev.send(Event::MessageRemoved { conv: ConvId(*conv), id: MessageId(*id) });
            }
            Effect::Body { .. } => {}
        }
    }

    /// The router's frames for these links. None while frames wait for a relay commit that failed:
    /// they must not pile up.
    fn pull_links(&mut self, links: &BTreeSet<u64>, now: u64, rng: &mut dyn CryptoRng) {
        if self.relay_behind {
            return;
        }
        for link in links {
            let outs = self.router.step(RIn::Pull { link: *link, max_frames: 64 }, now, rng);
            self.handle_router(outs, now, rng);
        }
    }

    /// Only from `Engine::store_and_flush`.
    fn flush_frames(&mut self, links: Option<&ManagerHandle>, now: u64) {
        let Some(l) = links else {
            #[cfg(test)]
            self.tap.append(&mut self.frames);
            self.frames.clear();
            self.low_frames.clear();
            return;
        };
        let burst = f64::from(hp_wire::consts::TOKEN_BURST);
        let rate = f64::from(hp_wire::consts::TOKEN_RATE_M);
        let mut n = 0;
        let own = self.account.account_id;
        for (link, pt) in std::mem::take(&mut self.frames) {
            let p = self.pace.entry(link).or_insert(Pace { tokens: burst, at_ms: now, queue: Default::default() });
            p.queue.push_back(pt);
        }
        for (link, p) in self.pace.iter_mut() {
            p.tokens = (p.tokens + now.saturating_sub(p.at_ms) as f64 * rate / 1000.0).min(burst);
            p.at_ms = now;
            // M4 §15.15: a bound link's receiver takes no tokens from it, but an own device's
            // does (M5a §4.6)
            let free = self.bound.get(link).is_some_and(|k| k.0 != own);
            while let Some(front) = p.queue.front() {
                let bundles = match Frame::decode(FrameSize::M, front) {
                    Ok(Frame::Bundles(_, b)) if !free => 1.0 + f64::from(u8::from(b.is_some())),
                    _ => 0.0,
                };
                if bundles > p.tokens {
                    break;
                }
                p.tokens -= bundles;
                let Some(pt) = p.queue.pop_front() else { break };
                if let Ok(x) = <[u8; FRAME_M_PLAIN]>::try_from(pt.as_slice()) {
                    l.send(*link, Box::new(x));
                    n += 1;
                }
            }
        }
        // M5a §6.1: backup frames, behind all of these
        let mut low: BTreeMap<u64, Vec<[u8; FRAME_M_PLAIN]>> = BTreeMap::new();
        for (link, pt) in std::mem::take(&mut self.low_frames) {
            if let Ok(x) = <[u8; FRAME_M_PLAIN]>::try_from(pt.as_slice()) {
                low.entry(link).or_default().push(x);
            }
        }
        for (link, plains) in low {
            n += plains.len();
            l.send_low(link, plains);
        }
        if n > 0 {
            trace(format_args!("{n} frames to links"));
        }
    }

    /// A session created by `hp-identity` (an accepted request): into the device, the contact's
    /// interim route (its reply tag), and the acknowledgement.
    fn adopt_session(&mut self, requester: &[u8; 32], sid: &[u8; 16], state: &[u8], reply: [u8; 8], now: u64, rng: &mut dyn CryptoRng) {
        let Ok(mut s) = hp_session::state::decode(state) else { return };
        s.peer_account = *requester;
        self.follow_claims();
        self.dev.insert_session(s);
        // M4 §15.21: the joiner's first messages that arrived before this session open now
        let held = self.dev.retry_held_now(now, rng);
        self.pending_session(held, now);
        let _ = self.store.transaction(|tx, _| {
            tx.execute("INSERT OR REPLACE INTO contact_route (account_id, tag, until_ms) VALUES (?1, ?2, ?3)", params![&requester[..], &reply[..], (now + 7 * 86_400_000) as i64])?;
            Ok(())
        });
        if let Ok(Some(env)) = self.dev.send_ack(sid, now, rng) {
            let mut r = OutRow::bare(env);
            r.tag0 = Some(reply);
            r.expiry_ms = now + outbound::LIFETIME_MS;
            self.out.push(r);
        }
        self.dirty = true;
    }

    /// M5a §3.2 in one step, the signature made here (tests: the engine signs off its thread).
    #[cfg(all(test, feature = "crash-points"))]
    fn revoke_device(&mut self, keys: &hp_identity::keys::AccountKeys, device: &[u8; 16], now: u64, rng: &mut dyn CryptoRng) -> Result<(), hp_identity::IdentityError> {
        let (cur, base) = account::revocation_base(&self.store, &self.account, device)?;
        let m = hp_identity::manifest::revoke_device(&keys.aik, &cur, device, now / 1000, rng)?;
        self.commit_revocation(device, &base, &m, now, rng)
    }

    /// M5a §3.2: revokes own device `device` in one transaction (`account::commit_revocation`,
    /// with `manifest` signed off the engine thread from the own manifest of hash `base`), then
    /// the sends of step 6. Its sessions, its rows not yet committed and its bundles already built
    /// go, as for a contact's manifest that drops a device, so it gets nothing more. The new
    /// manifest goes now, by its mark (`publish_manifest`), in an engine step of its own; the new
    /// address key set by its mark at the next tick, after this step's commit (R1: the manifest
    /// first). A stop before either commit still sends them at the next start.
    fn commit_revocation(&mut self, device: &[u8; 16], base: &[u8; 32], manifest: &[u8], now: u64, rng: &mut dyn CryptoRng) -> Result<(), hp_identity::IdentityError> {
        let own = self.account.account_id;
        let queued = queued_bundles(&self.store, &own);
        let r = account::commit_revocation(&mut self.store, &self.account, device, base, manifest, now, rng)?;
        self.dev.forget_device(&own, device);
        self.repair.forget(device);
        let _ = crate::forward::forget(&mut self.store, &own, device);
        self.read_sent.remove(device);
        drop_queued(&mut self.out, &own, &[*device]);
        let ids: Vec<[u8; 16]> = queued.iter().filter(|(d, _)| d == device).map(|(_, b)| *b).collect();
        if !ids.is_empty() {
            let outs = self.router.step(RIn::DropOwn(ids), now, rng);
            self.handle_router(outs, now, rng);
        }
        // the router listens on the new set at once; the old one's tags stay for `AKS_OLD_LISTEN`
        self.own_source(&r.aks.tag_key, now, rng);
        // §3.2: the backup is posted again
        self.backup_dirty = true;
        // held first: the manifest's rows wait apart until a commit has written them
        self.aks_held = true;
        self.publish_manifest(now, rng);
        // M5a §3.2 step 6, §4.3, §5.2: the new set's `AksUpdate` op and the asks with the
        // mailboxes' new keys go with the set, at the next tick after this step's commit (R1),
        // by the marks of the revocation's own transaction (`after_own_set`)
        self.aks_after_revoke = true;
        self.dirty = true;
        Ok(())
    }

    /// M5a §5.2, §6.1 (the 6d/6e seam, issue #1, 7797045695): this account's mailboxes changed
    /// (one accepted, released or replaced, or a new key after a rotation): the backup is posted
    /// again, as for any other change of its contents.
    fn on_mailboxes_changed(&mut self) {
        self.backup_dirty = true;
    }

    /// M5a §6.1 (the 6d/6e seam, issue #1, 7945099729): the live bound link a backup post for
    /// `mbox` goes on now: the newest to any of its devices. Another number than before: what was
    /// handed over may be lost with its link.
    #[cfg_attr(not(test), allow(dead_code, reason = "called by 6e's backup posting"))]
    fn backup_route(&self, mbox: &account::OwnMailbox) -> Option<u64> {
        self.bound.iter().rev().find(|(_, k)| k.0 == mbox.account_id).map(|(l, _)| *l)
    }

    /// M5a §6.1 (the 6d/6e seam): sends the mailbox `mbox` a whole post made at `sent_ms` (a
    /// `MailboxBackup` per piece) or a retag of it (one `MailboxBackupRetag`), in place of what it
    /// has not been sent yet of an earlier one. All of it goes as `Flow` frames on the live bound
    /// link of each of its devices that has one, below every message, and nowhere else: never an
    /// outbox row, so never a stamp nor a carrier. A link that goes down takes the rest with it:
    /// [`Self::backup_route`] then changes, and the post is handed over again. The mailbox holds
    /// it once it says so ([`Self::on_backup_confirmed`]).
    #[cfg_attr(not(test), allow(dead_code, reason = "called by 6e's backup posting"))]
    fn send_to_mailbox(&mut self, mbox: &account::OwnMailbox, sent_ms: u64, objects: &[crate::backup_send::Object], now: u64, rng: &mut dyn CryptoRng) -> Result<(), MailboxSendError> {
        use hp_wire::sync::{MailboxBackup, MailboxBackupRetag};
        let valid = |(ct, p): &crate::backup_send::Object| match *ct {
            ctype::MAILBOX_BACKUP => MailboxBackup::decode(p).is_ok(),
            ctype::MAILBOX_BACKUP_RETAG => MailboxBackupRetag::decode(p).is_ok(),
            _ => false,
        };
        if objects.is_empty() || !objects.iter().all(valid) || !self.is_active_mailbox(&mbox.account_id) {
            return Err(MailboxSendError::NotAllowed);
        }
        // each device's newest link (two to one device are crossing dials, the older is retired)
        let links: BTreeMap<DevKey, u64> = self.bound.iter().filter(|(_, k)| k.0 == mbox.account_id).map(|(l, k)| (*k, *l)).collect();
        if links.is_empty() {
            return Err(MailboxSendError::NoLink);
        }
        for (dev, link) in &links {
            self.backups.start(*dev, *link, sent_ms, objects);
        }
        self.pump_backups(now, rng);
        // given up at once: no session with any of these devices
        if links.keys().any(|d| self.backups.has(d)) { Ok(()) } else { Err(MailboxSendError::NoLink) }
    }

    fn is_active_mailbox(&self, acc: &[u8; 32]) -> bool {
        account::current_mailboxes(&self.store).is_ok_and(|v| v.iter().any(|m| m.active && m.account_id == *acc))
    }

    /// M5a §6.1: seals the next backup objects of every link that has room; the commit of this
    /// iteration releases their frames.
    fn pump_backups(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        while let Some((to, link, sent_ms, objects)) = self.backups.next() {
            for (ct, payload) in objects {
                let c = ContentObject { ctype: ct, sent_ms, parents: Vec::new(), payload };
                let frames = match self.dev.send_mailbox_to(&to.0, &to.1, &c, now, rng) {
                    Ok(evs) => self.flow_frames(&to.0, evs),
                    Err(_) => Vec::new(),
                };
                if frames.is_empty() {
                    // no session with that device: the post cannot be whole there
                    self.backups.give_up(&to);
                    break;
                }
                self.backups.frames.extend(frames.into_iter().map(|pt| (link, pt)));
            }
        }
    }

    /// M5a §6.1: a backup object from a contact's device. As a mailbox: a piece or a retag, and
    /// the answer once a post is whole. As an owner: a mailbox's answer.
    fn backup_in(&mut self, b: BackupIn, now: u64, rng: &mut dyn CryptoRng) {
        use hp_wire::sync::{MailboxBackup, MailboxBackupHeld, MailboxBackupRetag};
        let owner = b.from.0;
        let mut sets = crate::backup_keep::PieceSets(&mut self.store);
        let quota = hp_identity::mailbox_store::serving_quota(sets.0.conn(), &owner).unwrap_or(None);
        let answer = match b.ctype {
            ctype::MAILBOX_BACKUP => {
                let Ok(p) = MailboxBackup::decode(&b.payload) else { return };
                self.keeper.piece(&mut sets, b.link, (&owner, &b.from.1), b.sent_ms, p, quota, now)
            }
            ctype::MAILBOX_BACKUP_RETAG => {
                let Ok(r) = MailboxBackupRetag::decode(&b.payload) else { return };
                self.keeper.retag(&mut sets, &owner, b.sent_ms, &r, quota.is_some(), now).map(Some)
            }
            _ => {
                if let Ok(h) = MailboxBackupHeld::decode(&b.payload)
                    && self.is_active_mailbox(&owner)
                {
                    self.on_backup_confirmed(&owner, h.week, h.post_ms, h.count, now);
                }
                return;
            }
        };
        let h = match answer {
            Ok(Some(h)) => h,
            Ok(None) => return,
            // not known what is held now: no answer, and the post comes again on the next link
            Err(e) => return trace(format_args!("backup of an owner: {e:?}")),
        };
        let Ok(payload) = h.encode() else { return };
        let c = ContentObject { ctype: ctype::MAILBOX_BACKUP_HELD, sent_ms: now, parents: Vec::new(), payload };
        let Ok(evs) = self.dev.send_mailbox_to(&owner, &b.from.1, &c, now, rng) else { return };
        // on the link the post came on, while that is known to be the device's; else as a message
        if self.bound.get(&b.link) == Some(&b.from) {
            let frames = self.flow_frames(&owner, evs);
            self.sync_frames.extend(frames.into_iter().map(|pt| (b.link, pt)));
        } else {
            self.emit_rows(&owner, evs);
        }
    }

    /// M5a §6.1 (the 6d/6e seam): mailbox `from` says what it holds now: `count` pieces of the post
    /// made at `post_ms`, under `week`; all zero when it holds none. The answer to a whole post or
    /// a retag, a refused one too. (6e's posting takes it from here.)
    fn on_backup_confirmed(&mut self, from: &[u8; 32], week: u32, post_ms: u64, count: u8, _now: u64) {
        self.backup_held.insert(*from, hp_wire::sync::MailboxBackupHeld { week, post_ms, count });
    }

    /// M5a §6.1: a backup goes on a bound link only, and an existing contact's link is bound only
    /// when one of them offers it (M4 §15.15 does so in a first contact). So this device offers
    /// each direct internet link to a device of its mailboxes, once, in the session with that
    /// device (orch, 7797045695 (b), 7969634348 point 1). LAN links have no binding values.
    fn bind_mailbox_links(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let mut offers: Vec<(DevKey, u64)> = Vec::new();
        for (key, node) in &self.contact_node {
            if self.bound.values().any(|k| k == key) {
                continue;
            }
            let newest = self.link_node.iter().filter(|(_, n)| *n == node).map(|(l, _)| *l).max();
            if let Some(l) = newest.filter(|l| !self.hinted.contains(&(key.0, *l))) {
                offers.push((*key, l));
            }
        }
        for (key, l) in offers {
            // the one condition to widen for other contacts
            if self.is_active_mailbox(&key.0)
                && let Some(sid) = self.dev.active_session(&key.0, &key.1)
            {
                self.send_link_binding(&key.0, Some(sid), l, now, rng);
            }
        }
    }

    /// Sends a mailbox object to every device of `peer` (the session layer's rule for mailbox
    /// types), without reporting a refusal to the app: a contact with no device known is not the
    /// user's error. Whether any envelope was queued.
    fn send_quiet(&mut self, peer: &[u8; 32], ct: u8, payload: Vec<u8>, now: u64, rng: &mut dyn CryptoRng) -> bool {
        let c = ContentObject { ctype: ct, sent_ms: now, parents: Vec::new(), payload };
        match self.dev.send_content(peer, &c, now, rng) {
            Ok(evs) => {
                let any = evs.iter().any(|e| matches!(e, SEv::Emit { .. }));
                self.emit_rows(peer, evs);
                any
            }
            Err(e) => {
                trace(format_args!("mailbox send refused: content type {ct:#04x}, {e:?}"));
                false
            }
        }
    }

    /// A new own address key set stands here (made here or received, M5a §4.3): the router listens
    /// on its tag key. `SetSources` replaces the duties too, so it gets the whole duty set again
    /// (orch Q-6d-5): a set received from another own device once dropped every duty's tags.
    fn own_source(&mut self, tag_key: &hp_wire::SecretKey32, now: u64, rng: &mut dyn CryptoRng) {
        let own = TagSource { tag_key: SecretBytes::from_array(*tag_key.expose_secret()), device_id: self.account.device.device_id };
        let outs = self.router.step(RIn::SetSources { own, duties: crate::duty::router_duties(&self.store) }, now, rng);
        self.handle_router(outs, now, rng);
    }

    /// M5a §5.4 (orch Q-6d-5): the router gets the whole duty set, serving and released.
    fn set_duties(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let outs = self.router.step(RIn::SetDuties(crate::duty::router_duties(&self.store)), now, rng);
        self.handle_router(outs, now, rng);
        self.dirty = true;
    }

    /// Carries out what the duty driver decided: the mailbox objects to the contacts, the presence
    /// ops to the own other devices, the router's duties, the backup mark.
    fn duty_out(&mut self, out: crate::duty::Out, now: u64, rng: &mut dyn CryptoRng) {
        for snd in out.sends {
            self.send_quiet(&snd.to, snd.ctype, snd.payload.to_vec(), now, rng);
        }
        let own = self.account.account_id;
        for op in out.own_sync {
            if let Ok(p) = op.encode() {
                let c = ContentObject { ctype: ctype::SYNC, sent_ms: now, parents: Vec::new(), payload: p.to_vec() };
                match self.dev.send_content(&own, &c, now, rng) {
                    Ok(evs) => self.emit_own(evs, &crate::repair::op_ref(&op, &own)),
                    Err(e) => trace(format_args!("own op refused: {e:?}")),
                }
            }
        }
        if out.duties {
            self.set_duties(now, rng);
        }
        if out.mailboxes {
            self.on_mailboxes_changed();
        }
    }

    /// The duty driver's timers (with the rotation check).
    fn duty_tick(&mut self, free_disk: impl FnOnce() -> Option<u64>, now: u64, rng: &mut dyn CryptoRng) {
        let out = self.duty.tick(&mut self.store, &self.account, self.repair.hash_key(), free_disk, now, rng);
        self.duty_out(out, now, rng);
    }

    /// What an own set made here still owes (a rotation, a revocation, a mailbox update; M5a §3.2
    /// step 6, §5.2, §4.3), by the marks of its transaction (`account::SetOwed`): the asks to the
    /// mailboxes with their new keys, in the step that sends the set, whose commit clears their
    /// mark; and its sync ops. Built from the stored rows, so a stop or a failed commit before that
    /// loses none: the next check, or the first one after a start, makes them again.
    fn after_own_set(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let owed = account::set_owed(&self.store).unwrap_or_default();
        if owed.mailbox_asks.is_some()
            && self.queued_asks != owed.mailbox_asks
            && let Some(out) = self.duty.owed_asks(&self.store)
        {
            self.duty_out(out, now, rng);
            // the commit of these rows clears the mark
            self.queued_asks = owed.mailbox_asks;
            self.dirty = true;
        }
        self.own_set_ops(now, rng);
    }

    /// An own manifest is marked as not yet published and its rows are not in this step either
    /// (after a start before the first check, or after a failed commit of a step that had them).
    /// Until they are, no sync op leaves: what is queued after them is in their commit, behind them.
    fn manifest_not_queued(&self) -> bool {
        self.queued_manifest.is_none() && manifest_waits(&self.store, &self.account.account_id)
    }

    /// The sync ops an own set made here still owes. They are stored at once and leave by
    /// themselves (`repair_step`), so never before an own manifest that waits (R1's order): they
    /// are not made while a revocation's set is held, nor before the manifest is queued.
    fn own_set_ops(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        self.set_ops_wait = self.aks_held || self.manifest_not_queued();
        if !self.set_ops_wait && self.duty.owed_ops(&mut self.store, &self.account, self.repair.hash_key(), now, rng) {
            self.dirty = true;
        }
    }

    /// M5a §5.4: a new address key set or manifest of `acc` was taken: if this account serves it
    /// (or still holds what it stored for it), the router gets the duties with its new tag key and
    /// devices, or it would never hand over what comes under them. No router step for anyone else.
    fn owner_changed(&mut self, acc: &[u8; 32], now: u64, rng: &mut dyn CryptoRng) {
        if crate::duty::serves(&self.store, acc) {
            self.set_duties(now, rng);
        }
    }

    /// Contact `acc` was heard from in this iteration (over the link that delivered it, if any).
    fn sighting(&mut self, acc: [u8; 32]) {
        // an unproven session says nothing of the account it claims to be
        if self.dev.unproven().contains_key(&acc) {
            return;
        }
        let internet = self.deliver_link.is_some_and(|l| self.link_node.contains_key(&l));
        self.sightings.push((acc, false, internet));
    }

    /// The receipts that are due (`RECEIPT_BATCH`), taken. None for a session whose claim nothing has
    /// proven yet (M1a §6.9): it gets its answers alike whoever it claims to be. They wait for the
    /// proof, and go with a refusal.
    fn due_receipts(&mut self, now: u64) -> Vec<([u8; 32], Vec<[u8; 8]>)> {
        let due = |k: &[u8; 32], t: u64| now >= t + RECEIPT_BATCH.as_millis() as u64 && !self.dev.unproven().contains_key(k);
        let due: Vec<[u8; 32]> = self.receipts.iter().filter(|(k, (t, _))| due(k, *t)).map(|(k, _)| *k).collect();
        due.into_iter().filter_map(|k| self.receipts.remove(&k).map(|(_, ids)| (k, ids))).collect()
    }

    /// M1a §6.9: the unproven contacts as the store has them. One that is gone there (refused, 7
    /// days over, its account blocked, or a fifth claim to the same account) leaves the session
    /// layer in the same step, or the next commit would write its session back.
    fn follow_claims(&mut self) {
        let Ok(claims) = account::unproven(&self.store) else { return };
        let now: BTreeMap<[u8; 32], [u8; 32]> = claims.into_iter().map(|c| (c.contact, c.account)).collect();
        let gone: Vec<[u8; 32]> = self.dev.unproven().keys().filter(|c| !now.contains_key(*c)).copied().collect();
        for c in &gone {
            self.dev.forget_account(c, None);
            self.contacts.remove(c);
            self.receipts.remove(c);
            self.out.retain(|r| r.to_account.as_ref() != Some(c));
            self.dirty = true;
        }
        for (c, account) in &self.claims {
            if !now.contains_key(c) {
                self.claims_told.push((*account, false));
            }
        }
        self.claims = now.clone();
        self.dev.set_unproven(now);
    }

    /// M1a §6.9: a manifest of `account` was accepted, whatever brought it.
    fn settle_claims(&mut self, account: &[u8; 32], now: u64, rng: &mut dyn CryptoRng) {
        if !self.dev.unproven().values().any(|a| a == account) {
            return;
        }
        match account::settle_claims(&mut self.store, Some(account), now) {
            Ok(settled) => self.claims_settled(settled, now, rng),
            Err(e) => trace(format_args!("claims not settled now: {e:?}")),
        }
    }

    /// M1a §6.9: claims that a manifest just accepted settled. What stands under a proven one's own
    /// id here moves to the account it proved to be: the session, rows not yet in the outbox, links
    /// bound to its device. That device gets this account's identity at once, by the marks the store
    /// set, which stand until it is in the outbox (`identity_step`).
    fn claims_settled(&mut self, settled: account::Settled, now: u64, rng: &mut dyn CryptoRng) {
        for p in settled.proven {
            self.dev.prove(&p.from, &p.to);
            self.claims.remove(&p.from);
            self.claims_told.push((p.to, true));
            for r in self.out.iter_mut().filter(|r| r.to_account == Some(p.from)) {
                r.to_account = Some(p.to);
            }
            if p.from != p.to {
                if let Some((at, ids)) = self.receipts.remove(&p.from) {
                    self.receipts.entry(p.to).or_insert((at, Vec::new())).1.extend(ids);
                }
                if self.id_shown.remove(&(p.from, p.device)) {
                    self.id_shown.insert((p.to, p.device));
                }
                self.move_bindings(&p.from, &p.to, now, rng);
                if let Some(c) = self.contacts.remove(&p.from) {
                    self.contacts.entry(p.to).or_insert(c);
                }
            }
            self.dev.known = known_devices(&self.store, &self.account.account_id, &self.dev);
            self.claims_proven = true;
            self.backup_dirty = true;
            self.dirty = true;
            self.owner_changed(&p.to, now, rng);
        }
        self.late_prekeys(&settled.event, now, rng);
        // M5a §3.2, R1: not in the step of a revocation, whose manifest leaves in one of its own
        if self.claims_proven && !self.aks_held {
            self.identity_step(now, rng);
        }
        // one that was refused with it is gone from the store
        self.follow_claims();
    }

    /// The links bound to a device of `from`, the rows that wait for them, and what is known of its
    /// way are `to`'s.
    fn move_bindings(&mut self, from: &[u8; 32], to: &[u8; 32], now: u64, rng: &mut dyn CryptoRng) {
        let moved = |k: &mut DevKey| {
            if &k.0 == from {
                k.0 = *to;
            }
        };
        let mut links = Vec::new();
        for (l, k) in self.bound.iter_mut().filter(|(_, k)| &k.0 == from) {
            moved(k);
            links.push((*l, k.0, k.1));
        }
        self.lost_bound.values_mut().for_each(|(k, _)| moved(k));
        self.building_direct.values_mut().flatten().for_each(|(_, k)| moved(k));
        for d in self.node_of.keys().filter(|k| &k.0 == from).map(|k| k.1).collect::<Vec<_>>() {
            if let Some(n) = self.node_of.remove(&(*from, d)) {
                self.node_of.insert((*to, d), n);
            }
        }
        for d in self.relay_hint.keys().filter(|k| &k.0 == from).map(|k| k.1).collect::<Vec<_>>() {
            if let Some(u) = self.relay_hint.remove(&(*from, d)) {
                self.relay_hint.insert((*to, d), u);
            }
        }
        for l in self.hinted.iter().filter(|(a, _)| a == from).map(|(_, l)| *l).collect::<Vec<_>>() {
            self.hinted.remove(&(*from, l));
            self.hinted.insert((*to, l));
        }
        if !links.is_empty() {
            // seen on these links as the contact, and matched to it by the internet node
            for (l, ..) in &links {
                let internet = self.link_node.contains_key(l);
                self.sightings.push((*to, !internet, internet));
            }
            self.contact_bound.extend(links);
            self.share_bound();
            self.router_bound(now, rng);
        }
    }

    /// The tag for this account's identity objects to a contact's new device that came with a
    /// request of its own (M1a §6.9), while its address key set isn't here yet: the reply tag its
    /// request named. The contact's former keys, held here, it may not have.
    fn new_device_tag(&self, acc: &[u8; 32], dev: &[u8; 16]) -> Option<[u8; 8]> {
        self.store
            .conn()
            .query_row(
                "SELECT r.tag FROM contact c JOIN contact_route r ON r.account_id = c.account_id WHERE c.account_id = ?1 AND c.claimed_device_id = ?2 \
                 AND NOT EXISTS (SELECT 1 FROM address_key_set a WHERE a.account_id = c.account_id AND a.from_device = ?2)",
                params![&acc[..], &dev[..]],
                |r| r.get::<_, Vec<u8>>(0),
            )
            .ok()
            .and_then(|v| v.try_into().ok())
    }

    /// The contacts seen in this iteration (after the commit).
    fn record_sightings(&mut self, metered: bool, now: u64, rng: &mut dyn CryptoRng) {
        for (acc, met, internet) in std::mem::take(&mut self.sightings) {
            self.duty.seen(&mut self.store, &self.account, self.repair.hash_key(), &acc, internet && !metered, met, now, rng);
        }
    }

    /// M5a §2.5 step 5, §2.6, §3.2 step 6: publishes the own manifest marked as not yet published
    /// (`run_publish`): to every final contact in its session, with the prekey records of the
    /// devices it lists, and the same straight to the own other devices in the own conversation.
    /// The commit of these rows clears the mark; a stop before it publishes again at the next start.
    fn publish_manifest(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let Some(p) = run_publish(&mut self.store, &self.account) else { return };
        if self.queued_manifest == Some(p.version) {
            return;
        }
        let own = self.account.account_id;
        // M5a §4.5 rule A: a new own device in it (a link's commit point) gets the messages of
        // each contact device that has not yet acknowledged this manifest
        let news = crate::forward::new_own_devices(self.store.conn(), &self.account.device.device_id, &p.manifest, now);
        if !news.is_empty() {
            let contacts: Vec<([u8; 32], Vec<[u8; 16]>)> = p.to.iter().map(|a| (*a, self.dev.known.iter().filter(|k| &k.account == a).map(|k| k.device_id).collect())).collect();
            for n in &news {
                let _ = crate::forward::start(&mut self.store, n, &contacts, now);
            }
        }
        // R1: an older manifest's rows still waiting are replaced, never sent after this one
        self.manifest_rows.clear();
        let first = self.out.len();
        for acc in p.to.iter().chain(std::iter::once(&own)) {
            let mid = self.send_obj(acc, ctype::MANIFEST, p.manifest.clone(), now, rng);
            if acc != &own
                && let Some(m) = mid
            {
                let _ = crate::forward::manifest_sent(&mut self.store, acc, &m);
            }
            for rec in &p.prekeys {
                self.send_obj(acc, ctype::PREKEY, rec.clone(), now, rng);
            }
        }
        // R1: a revocation's manifest rows wait apart, so that a failed commit keeps them
        if self.aks_held {
            self.manifest_rows.extend(self.out.drain(first..));
        }
        // the commit of these rows clears the mark
        self.queued_manifest = Some(p.version);
        self.dirty = true;
        trace(format_args!("manifest v{} published to {} contacts and the own devices", p.version, p.to.len()));
    }

    /// The upkeep of M1a §5.4, §6.2 and §6.9 (`run_upkeep`): a new own prekey record goes to
    /// every final contact in its session, as a new address key set does, and straight to the own
    /// other devices (step 6a). Returns whether invites
    /// changed (their tags and cached bundles are refreshed) and whether contacts were dropped.
    fn upkeep(&mut self, now: u64, rng: &mut dyn CryptoRng) -> (bool, bool) {
        let u = run_upkeep(&mut self.store, &self.account, &mut self.dev, now, rng);
        if let (Some((rec, to)), Some(id)) = (&u.prekey, u.prekey_id)
            && self.queued_spk != Some(id)
        {
            for acc in to {
                self.send_obj(acc, ctype::PREKEY, rec.clone(), now, rng);
            }
            // and straight to the own other devices (step 6a), with or without a final contact;
            // a contact send's own copies (`self_sync`, `own_copy_op`) carry it there too
            let own = self.account.account_id;
            self.send_obj(&own, ctype::PREKEY, rec.clone(), now, rng);
            // the commit of these rows clears the mark
            self.queued_spk = Some(id);
            trace(format_args!("upkeep: new prekey record sent to {} contacts and the own devices", to.len()));
        }
        for acc in &u.dropped {
            self.contacts.remove(acc);
        }
        if u.prekey.is_some() || u.invites_changed || !u.dropped.is_empty() {
            self.dirty = true;
        }
        (u.invites_changed, !u.dropped.is_empty())
    }

    /// Sends this account's manifest, prekey record and address key set to `peer` (M1a §6.9).
    /// M4 §6.4: runs a due address-key-set rotation (M1a §8.2, batched to one per
    /// `KEY_ROTATION_BATCH`): the new set goes to every remaining final contact in its session,
    /// and the router listens on the new tags at once (the previous set's tags stay as extra tags
    /// until `AKS_OLD_LISTEN` has passed, `old_own_tags`). True if a rotation ran.
    fn rotate_keys(&mut self, now: u64, rng: &mut dyn CryptoRng) -> bool {
        // M5a §3.2, R1: not in the step whose commit writes a revocation's manifest sends
        if self.aks_held {
            return false;
        }
        // nor before an own manifest not yet published (after a start): its rows go first in the
        // same commit
        self.publish_manifest(now, rng);
        let k = run_rotation(&mut self.store, &self.account, now, rng);
        // a set made now, or one made before a stop and never sent (its mark is still set)
        if let Some((set, to)) = &k.unsent
            && self.queued_aks != Some(set.aks_version)
            // `b` is wiped on drop; each send takes its own copy into the session, as before
            && let Ok(b) = set.encode()
        {
            for acc in to {
                self.send_obj(acc, ctype::ADDRESS_KEY_SET, b.to_vec(), now, rng);
            }
            // the commit of these rows clears the mark
            self.queued_aks = Some(set.aks_version);
            self.dirty = true;
            trace(format_args!("rotation: address key set v{} sent to {} contacts", set.aks_version, to.len()));
        }
        if let Some(aks) = &k.rotated {
            self.own_source(&aks.tag_key, now, rng);
            self.dirty = true;
        }
        // M5a §4.3, §5.2: the new set's sync op, and the mailboxes asked again with their new keys
        // (also those of a set made before a stop or a failed commit)
        self.after_own_set(now, rng);
        k.rotated.is_some()
    }

    /// M4 §6.6: `sealed` opened as this account's backup on one of the tags being looked up:
    /// its blocklist is restored (and the sessions' blocklist follows). The number of blocked
    /// accounts in it, or `None` if it is not the backup.
    fn try_restore(&mut self, sealed: &[u8], now: u64, rng: &mut dyn CryptoRng) -> Option<usize> {
        if self.restoring.is_empty() {
            return None;
        }
        let keys = self.recovery.as_ref()?;
        let mut plain = self.restoring.iter().find_map(|t| keys.open(t, sealed))?;
        let b = hp_identity::backup::Backup::decode(&plain);
        zeroize::Zeroize::zeroize(&mut plain);
        let b = b.ok()?;
        let added = hp_identity::backup::restore_blocklist(&mut self.store, &b, now).ok()?;
        for a in &b.blocked {
            self.dev.block(*a);
            // M5a §5.6: a blocked owner's duty and bucket go from the router too
            let outs = self.router.step(RIn::DropDuty(*a), now, rng);
            self.handle_router(outs, now, rng);
        }
        trace(format_args!("backup restored: {} blocked ({added} new)", b.blocked.len()));
        self.restoring.clear();
        self.backup_dirty = true;
        self.dirty = true;
        Some(b.blocked.len())
    }

    /// M4 §6.4: device and account tags of previous own address key sets still in their
    /// listening period, for the epochs the router listens to.
    fn old_own_tags(&self, now: u64) -> Vec<[u8; 8]> {
        let e = outbound::epoch_of(now);
        let vers: Vec<i64> = self
            .store
            .conn()
            .prepare("SELECT aks_version FROM address_key_set WHERE account_id = ?1 AND listen_until_epoch IS NOT NULL AND listen_until_epoch >= ?2")
            .and_then(|mut st| st.query_map(params![&self.account.account_id[..], e as i64], |r| r.get(0)).map(|it| it.flatten().collect()))
            .unwrap_or_default();
        let mut v = Vec::new();
        for ver in vers {
            let Ok(Some(set)) = account::load_aks(&self.store, &self.account.account_id, ver as u64) else { continue };
            let k = SecretBytes::from_array(*set.tag_key.expose_secret());
            for back in 0..u64::from(hp_wire::consts::TAG_LISTEN_EPOCHS) {
                let ep = e.saturating_sub(back);
                v.push(hp_crypto::tag(&k, hp_crypto::TagKind::Device(&self.account.device.device_id), ep));
                v.push(hp_crypto::tag(&k, hp_crypto::TagKind::Account, ep));
            }
        }
        v
    }

    /// The inviter `acc` answered this device's request: it gets this account's identity, once.
    /// Whether that was still to do.
    fn request_answered(&mut self, acc: &[u8; 32], now: u64, rng: &mut dyn CryptoRng) -> bool {
        let sent: bool = self.store.conn().query_row("SELECT state = 2 FROM joining WHERE inviter_account = ?1", [&acc[..]], |r| r.get(0)).unwrap_or(false);
        if sent {
            let _ = self.store.transaction(|tx, _| Ok(tx.execute("UPDATE joining SET state = 3 WHERE inviter_account = ?1", [&acc[..]])?));
            self.send_identity(acc, now, rng);
        }
        sent
    }

    /// This account's identity to the inviter, whose answer to the request came.
    ///
    /// The manifest goes first, since nothing else is taken before it (M1a §6.9). If it went with a
    /// first message already ([`Self::send_first`]), it is there or still on its way, until its
    /// bundles expire; it goes again over a link bound to the inviter, since it needs no postage
    /// there and is quicker than what is still being stamped.
    fn send_identity(&mut self, peer: &[u8; 32], now: u64, rng: &mut dyn CryptoRng) {
        if let Ok(Some((_, bytes))) = account::load_manifest(&self.store, &self.account.account_id) {
            let on_its_way = self.manifest_went(peer, &bytes).is_some_and(|at| now < at.saturating_add(outbound::LIFETIME_MS));
            if !on_its_way || self.bound.values().any(|k| &k.0 == peer) {
                self.send_obj(peer, ctype::MANIFEST, bytes, now, rng);
            }
        }
        if let Ok(rec) = account::own_prekey_record(&self.store) {
            self.send_obj(peer, ctype::PREKEY, rec, now, rng);
        }
        if let Ok(aks) = account::own_aks(&self.store, &self.account)
            && let Ok(b) = aks.encode()
        {
            self.send_obj(peer, ctype::ADDRESS_KEY_SET, b.to_vec(), now, rng);
        }
    }

    /// The first thing this device writes to an inviter whose answer to the request hasn't come takes
    /// this account's manifest ahead of it (M1a §6.9: "right after the request"): the inviter shows
    /// nothing before it, and may come online, accept and read when this device is away (HLD §16, M4:
    /// "A returns and receives both"). Whatever it is, and however it is sent: from the queue
    /// ([`Self::send_first`]), or by a command after the request has gone.
    fn manifest_ahead(&mut self, inviter: &[u8; 32], now: u64, rng: &mut dyn CryptoRng) {
        let asked = self.store.conn().query_row("SELECT 1 FROM joining WHERE inviter_account = ?1 AND state = 2", [&inviter[..]], |_| Ok(())).is_ok();
        if asked
            && let Ok(Some((_, m))) = account::load_manifest(&self.store, &self.account.account_id)
            && self.manifest_went(inviter, &m).is_none()
        {
            self.send_obj(inviter, ctype::MANIFEST, m, now, rng);
        }
    }

    /// When this device last wrote `manifest` to `inviter`, since the request to it.
    fn manifest_went(&self, inviter: &[u8; 32], manifest: &[u8]) -> Option<u64> {
        let (own, me) = (self.account.account_id, self.account.device.device_id);
        let since: i64 = self.store.conn().query_row("SELECT request_ms FROM joining WHERE inviter_account = ?1", [&inviter[..]], |r| r.get(0)).ok()?;
        let nodes = &self.dev.graphs.get(inviter)?.nodes;
        nodes
            .values()
            .filter(|n| n.sender_account == own && n.sender_device == me && n.sent_ms >= since as u64)
            .filter(|n| ContentObject::decode(&n.content).is_ok_and(|o| o.ctype == ctype::MANIFEST && o.payload == manifest))
            .map(|n| n.sent_ms)
            .max()
    }

    /// Identity work after the commit (it uses its own transactions). Returns whether contacts or
    /// tags changed.
    fn identity_op(&mut self, op: IdOp, now: u64, rng: &mut dyn CryptoRng, ev: &mpsc::UnboundedSender<Event>) -> bool {
        trace(format_args!(
            "identity op {}",
            match &op {
                IdOp::Request(..) => "request".to_string(),
                IdOp::Bundle(_) => "invite bundle".to_string(),
                IdOp::PeerAck(_) => "peer ack".to_string(),
                IdOp::RequestBuilt(..) => "request built".to_string(),
                IdOp::Control(_, c, _, _) => format!("control {c:#04x}"),
                IdOp::Mailbox(_, c, _, _) => format!("mailbox {c:#04x}"),
                IdOp::Backup(b) => format!("backup {:#04x}", b.ctype),
            }
        ));
        match op {
            IdOp::Request(bytes, req_link) => {
                let mut orng = hp_link::rng::OsRng;
                let mut opener = InviteOpener { now_ms: now, rng: &mut orng };
                let r = account::process_request(&mut self.store, &self.account, &bytes, &mut opener, now, rng);
                trace(format_args!("request outcome {:?}", r.as_ref().map(|(o, _)| match o {
                    RequestOutcome::Dropped(w) => format!("dropped {w}"),
                    RequestOutcome::AcceptedProvisional { .. } => "accepted".into(),
                    other => format!("{other:?}").chars().take(40).collect(),
                }).map_err(|e| format!("{e:?}"))));
                match r {
                    Ok((RequestOutcome::AcceptedProvisional { requester_id: claimed, session_id, ack, claim }, _)) => {
                        // it stands under an id of its own until its manifest proves the claim
                        let Ok(Some(requester_id)) = account::unproven_contact(&self.store, &session_id) else { return true };
                        if claim != RequestClaim::New {
                            let _ = ev.send(Event::UnprovenContact { conv: ConvId(conv_of(&claimed)), claim: api_claim(claim) });
                        }
                        let state: Option<Vec<u8>> = self
                            .store
                            .conn()
                            .query_row("SELECT state_sealed FROM session WHERE session_id = ?1", [&session_id[..]], |r| r.get(0))
                            .ok()
                            .and_then(|s: Vec<u8>| self.store.sealer().open("session", "state_sealed", &session_id, &s).ok().map(|v| v.expose_secret().to_vec()));
                        let reply = account::origin_invite(&self.store, &requester_id).ok().flatten().and_then(|iid| account::invite_tags(&self.store, iid).ok()).map(|t| t.1);
                        if let (Some(state), Some(reply)) = (state, reply) {
                            if let Ok(mut s) = hp_session::state::decode(&state) {
                                s.peer_account = requester_id;
                                self.follow_claims();
                                self.dev.insert_session(s);
                                // M4 §15.21: first messages that came before the request open now
                                let held = self.dev.retry_held_now(now, rng);
                                self.pending_session(held, now);
                            }
                            let _ = self.store.transaction(|tx, _| {
                                tx.execute("INSERT OR REPLACE INTO contact_route (account_id, tag, until_ms) VALUES (?1, ?2, ?3)", params![&requester_id[..], &reply[..], (now + 7 * 86_400_000) as i64])?;
                                Ok(())
                            });
                            // M4 §15.15: the binding of the link the request came on, ahead of the
                            // ack, so the joiner knows it before it sends its identity
                            if let Some(l) = req_link {
                                self.send_link_binding(&requester_id, Some(session_id), l, now, rng);
                            }
                            if let Ok(env) = <[u8; ENVELOPE_LEN]>::try_from(ack.as_slice()) {
                                let mut r = OutRow::bare(env);
                                r.tag0 = Some(reply);
                                r.expiry_ms = now + outbound::LIFETIME_MS;
                                self.out.push(r);
                            }
                            self.dirty = true;
                        }
                        true
                    }
                    Ok((RequestOutcome::ResendAck(ack), _)) => {
                        let _ = ack;
                        false
                    }
                    Ok((RequestOutcome::Stored { request_id, claim, .. }, flood)) => {
                        let name: String = self.store.conn().query_row("SELECT display_name FROM request WHERE request_id = ?1", [&request_id[..]], |r| r.get(0)).unwrap_or_default();
                        let _ = ev.send(Event::ContactRequest { id: api::RequestId(request_id), display_name: name, claim: api_claim(claim) });
                        // M4 §6.3: this request tipped the invite into protected mode, which resealed
                        // its bundle (min_work + 3): tell the app, and cache the new bundle (refresh)
                        match flood {
                            Some(account::IdentityEvent::InviteFlood { invite_id }) => {
                                trace(format_args!("invite flood: protected mode"));
                                let _ = ev.send(Event::InviteFlood { invite: invite_id });
                                true
                            }
                            _ => false,
                        }
                    }
                    _ => false,
                }
            }
            IdOp::Bundle(sealed) => {
                let rows: Vec<(Vec<u8>, Vec<u8>, Vec<u8>)> = {
                    let Ok(mut st) = self.store.conn().prepare("SELECT inviter_account, link_sealed, reply_tag FROM joining WHERE state = 1") else { return false };
                    st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|it| it.flatten().collect()).unwrap_or_default()
                };
                for (acc, ls, reply) in rows {
                    let Ok(inviter) = <[u8; 32]>::try_from(acc.as_slice()) else { continue };
                    // one first request built at a time, as on the engine thread (a puzzle try holds
                    // 64 MiB a thread); another join's bundle comes again at the next 2-s round
                    if !self.pending_requests.is_empty() {
                        continue;
                    }
                    let Some(link) = open_link(&self.store, &ls) else { continue };
                    let ob = match account::open_link_bundle(&link, &sealed, now) {
                        Ok(o) => o,
                        Err(e) => {
                            trace(format_args!("bundle does not open: {e:?}"));
                            continue;
                        }
                    };
                    let Ok(reply) = <[u8; 8]>::try_from(reply.as_slice()) else { continue };
                    // the request goes once it is built (`IdOp::RequestBuilt`); the join stays at
                    // state 1 until then, so a restart meanwhile seeks the bundle again, as before
                    self.start_request(inviter, ls, &link, &ob.bundle, reply, now, rng);
                    return false;
                }
                false
            }
            IdOp::RequestBuilt(inviter, build, req) => self.finish_request(inviter, build, req, now, rng),
            IdOp::Mailbox(acc, ct, sent_ms, payload) => {
                let out = self.duty.on_control(&mut self.store, &self.account, self.repair.hash_key(), &acc, ct, sent_ms, &payload, now, rng);
                self.duty_out(out, now, rng);
                false
            }
            IdOp::Backup(b) => {
                self.backup_in(b, now, rng);
                false
            }
            IdOp::PeerAck(acc) => {
                if !self.request_answered(&acc, now, rng) {
                    return false;
                }
                // the first messages still queued go at every advance of the join
                self.flush_join_queue(&acc, now, rng);
                true
            }
            IdOp::Control(peer, ct, bytes, from) => {
                match ct {
                    ctype::MANIFEST => {
                        if peer == self.account.account_id && !own_manifest_ok(&self.store, &self.account, from, &bytes) {
                            trace(format_args!("own manifest not applied: its sender is not a current own device, or it drops this device"));
                            return false;
                        }
                        if let Some(claimed) = self.dev.unproven().get(&peer).copied() {
                            // a contact's newer manifest does here all it does from any of its
                            // devices: the ones it drops go, with their sessions and what waits
                            // for them. The claim is settled below, with the manifest held then
                            if account::contact_state(&self.store, &claimed).ok().flatten() == Some(false) {
                                self.identity_op(IdOp::Control(claimed, ctype::MANIFEST, bytes.clone(), None), now, rng, ev);
                                if !self.dev.unproven().contains_key(&peer) {
                                    return true;
                                }
                            }
                            match account::confirm_claim(&mut self.store, &peer, &bytes, now) {
                                Ok(Ok(settled)) => self.claims_settled(settled, now, rng),
                                // the contact and its session rows are gone: its sessions go too,
                                // or the next commit would write them back
                                Ok(Err(_)) => {
                                    forget_account(&self.store, &mut self.dev, &peer);
                                    self.receipts.remove(&peer);
                                    self.dirty = true;
                                }
                                Err(_) => {}
                            }
                        } else {
                            // the own bundles already built for each device: the store deletes the
                            // outbox rows of the devices that go, and the router drops their
                            // bundles (Stand-in's review of step 5, finding 2)
                            let queued = queued_bundles(&self.store, &peer);
                            let own_set = |live: &Live| (peer == live.account.account_id).then(|| account::own_aks(&live.store, &live.account).ok()).flatten();
                            let stood = own_set(self);
                            if let Ok((decision, ev)) = account::accept_manifest(&mut self.store, &bytes, Some(&peer), now) {
                                // M5a §3.2 step 4: an own manifest that removes a device closed the
                                // links it made and this device's own (each with its sync op);
                                // the invite tags are refreshed after this op, the backup goes
                                // again. No app event yet (step 7), as for the revoker's links.
                                if let Some(account::IdentityEvent::LinksClosed { revoked_invites, replaced_links, late_prekeys }) = &ev {
                                    trace(format_args!("own manifest: {} single-use and {} reusable links closed, {} prekey records accepted late", revoked_invites.len(), replaced_links.len(), late_prekeys.len()));
                                    self.backup_dirty = true;
                                }
                                if let ManifestDecision::Store { removed } = &decision {
                                    let ids: Vec<[u8; 16]> = queued.iter().filter(|(d, _)| removed.contains(d)).map(|(_, b)| *b).collect();
                                    self.contact_devices_gone(&peer, removed, ids, now, rng);
                                    // an own set that waited for this manifest stands now (step
                                    // 8): the router listens on it, as when one is received
                                    if let (Some(was), Some(set)) = (stood, own_set(self))
                                        && was.tag_key.expose_secret() != set.tag_key.expose_secret()
                                    {
                                        self.own_source(&set.tag_key, now, rng);
                                        self.dirty = true;
                                    }
                                    // a set that waited for this manifest is current now too
                                    self.owner_changed(&peer, now, rng);
                                }
                                // after the dropped devices' rows went: prekey records that came
                                // before this manifest are stored now (M1a §5.4)
                                self.late_prekeys(&ev, now, rng);
                                // M1a §6.9: requests that claimed to be this account
                                self.settle_claims(&peer, now, rng);
                            }
                        }
                    }
                    ctype::PREKEY => {
                        if prekey_sender_ok(&self.store, &self.account, &peer, from) {
                            apply_prekey(&mut self.store, &self.account, &peer, &bytes, now, rng);
                        }
                    }
                    ctype::ADDRESS_KEY_SET => {
                        if let Ok(aks) = AddressKeySet::decode(&bytes) {
                            let name = self.contacts.get(&peer).map(|c| c.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| {
                                let b: Option<Vec<u8>> = self.store.conn().query_row("SELECT bundle FROM joining WHERE inviter_account = ?1", [&peer[..]], |r| r.get(0)).ok().flatten();
                                b.and_then(|b| hp_wire::InviteBundle::decode(&b).ok()).map(|ib| String::from_utf8_lossy(&ib.name).into_owned()).unwrap_or_else(|| "contact".into())
                            });
                            // step 6a: a set naming a newer manifest than the one held waits, and
                            // only with a known sender (the session's peer device, A1); without
                            // one it is dropped, and the join is not done by it
                            let r = account::accept_contact_aks(&mut self.store, &peer, &name, &aks, from, now, rng);
                            if matches!(r, Ok(account::AksOutcome::Dropped)) {
                                trace(format_args!("address key set dropped: it waits on a newer manifest and its sender is not known"));
                                return true;
                            }
                            // (one that waits for its manifest counts once that comes)
                            if matches!(r, Ok(account::AksOutcome::Stored)) {
                                self.owner_changed(&peer, now, rng);
                            }
                            // the inviter's set may come ahead of its acknowledgement, when this
                            // account's manifest went with a first message: an answer as good
                            self.request_answered(&peer, now, rng);
                            let _ = self.store.transaction(|tx, _| {
                                tx.execute("UPDATE joining SET state = 4 WHERE inviter_account = ?1", [&peer[..]])?;
                                Ok(())
                            });
                            // the join is done: anything still queued goes now
                            self.flush_join_queue(&peer, now, rng);
                        }
                    }
                    _ => {}
                }
                true
            }
        }
    }

    /// The joiner's request (M1a §6.4–§6.6): a real setup in invite mode, sent as fragments to the
    /// invite tag.
    /// The joins under way and what each has on its way out, before a step that may block an
    /// inviter (`end_join`).
    fn joins_under_way(&self) -> Vec<([u8; 32], account::JoinOut)> {
        account::joins_under_way(self.store.conn()).unwrap_or_else(|e| {
            trace(format_args!("joins under way: {e:?}"));
            Vec::new()
        })
    }

    /// A block of `inviter`, whose rows are gone (`account::end_join`), ends its join here too
    /// (orch's ruling, 2026-12-23): the first request being built (the build's result finds nothing
    /// and is dropped) or re-built, its rows of this step that are not in the outbox yet, and its
    /// bundles in the router. `joins` is what `joins_under_way` said before the block.
    fn end_join(&mut self, inviter: &[u8; 32], joins: &[([u8; 32], account::JoinOut)], now: u64, rng: &mut dyn CryptoRng) {
        let Some((_, join)) = joins.iter().find(|(a, _)| a == inviter) else { return };
        self.pending_requests.remove(inviter);
        self.request_jobs.retain(|j| j.inviter != *inviter);
        self.resending.remove(inviter);
        self.out.retain(|r| r.to_account.as_ref() != Some(inviter) && !(r.kind == 2 && r.tag0.is_some() && r.tag0 == join.tag));
        if !join.bundles.is_empty() {
            let outs = self.router.step(RIn::DropOwn(join.bundles.clone()), now, rng);
            self.handle_router(outs, now, rng);
        }
        trace(format_args!("a join under way ended with a block of its inviter"));
    }

    /// M4 §15.21: the inviter of a join under way whose conversation is `conv`, with the join's
    /// state (1 waiting for the bundle, 2 request sent, 3 acknowledged).
    fn joining_inviter(&self, conv: &[u8; 16]) -> Option<([u8; 32], i64)> {
        let rows: Vec<(Vec<u8>, i64)> = self.store.conn().prepare("SELECT inviter_account, state FROM joining WHERE state < 4").and_then(|mut st| st.query_map([], |r| Ok((r.get(0)?, r.get(1)?))).map(|it| it.flatten().collect())).unwrap_or_default();
        rows.into_iter().find_map(|(a, s)| <[u8; 32]>::try_from(a.as_slice()).ok().filter(|a| conv_of(a) == *conv).map(|a| (a, s)))
    }

    /// M4 §15.21: sends the first messages queued for `inviter` in the session the request made,
    /// in order. A message leaves the queue only once it is sent; the first that cannot go yet
    /// stops the flush (the order is kept), and the next advance of the join, or the tick, tries
    /// again. Called at every advance of the join, after a `SendText` once the request is out, and
    /// on the tick.
    fn flush_join_queue(&mut self, inviter: &[u8; 32], now: u64, rng: &mut dyn CryptoRng) {
        let rows: Vec<(i64, i64, Vec<u8>)> = self.store.conn().prepare("SELECT seq, content_type, payload FROM join_queue WHERE inviter_account = ?1 ORDER BY seq").and_then(|mut st| st.query_map([&inviter[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).map(|it| it.flatten().collect())).unwrap_or_default();
        for (seq, ct, payload) in rows {
            let Ok(ct) = u8::try_from(ct) else { continue };
            if !self.send_first(inviter, ct, payload, now, rng) {
                trace(format_args!("first message kept queued: it cannot go yet"));
                return;
            }
            let _ = self.store.transaction(|tx, _| Ok(tx.execute("DELETE FROM join_queue WHERE seq = ?1", [seq])?));
            trace(format_args!("first message sent from the queue"));
        }
    }

    /// M4 §15.21: flushes the queue of every join whose request is out (state 2 or later, or a
    /// contact already), on the tick: a queued message never waits for an advance that already
    /// happened (or happened before a restart).
    fn flush_join_queues(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let accs: Vec<Vec<u8>> = self
            .store
            .conn()
            .prepare("SELECT DISTINCT q.inviter_account FROM join_queue q LEFT JOIN joining j ON j.inviter_account = q.inviter_account WHERE j.state IS NULL OR j.state >= 2")
            .and_then(|mut st| st.query_map([], |r| r.get(0)).map(|it| it.flatten().collect()))
            .unwrap_or_default();
        for a in accs {
            if let Ok(a) = <[u8; 32]>::try_from(a.as_slice()) {
                self.flush_join_queue(&a, now, rng);
            }
        }
    }

    /// M4 §15.21: a first message in the session the request made. Its rows are addressed to the
    /// inviter's `contact_route` tag (the invite tag, set when the request went), as the request's
    /// are: the inviter is not yet a contact here, so `address` knows no tag for it, and the rows
    /// would wait unbuilt until the identity exchange. Returns whether it was sent.
    ///
    /// It goes only when it can really leave: a route tag, and a session with the inviter's
    /// device known. Otherwise `send_content` would store the message as sent with no envelope
    /// (`NoSession`), and it would be lost.
    ///
    /// The first of them takes this account's manifest ahead of it ([`Self::manifest_ahead`]).
    fn send_first(&mut self, inviter: &[u8; 32], ct: u8, payload: Vec<u8>, now: u64, rng: &mut dyn CryptoRng) -> bool {
        let tag: Option<[u8; 8]> = self.store.conn().query_row("SELECT tag FROM contact_route WHERE account_id = ?1", [&inviter[..]], |r| r.get::<_, Vec<u8>>(0)).ok().and_then(|v| v.try_into().ok());
        let Some(tag) = tag else { return false };
        let known = self.dev.known.iter().any(|k| &k.account == inviter && self.dev.sessions.iter().any(|s| &s.peer_account == inviter && s.peer_device == k.device_id));
        if !known {
            return false;
        }
        let first = self.out.len();
        if self.send_obj(inviter, ct, payload, now, rng).is_none() {
            return false;
        }
        for r in &mut self.out[first..] {
            if r.tag0.is_none() {
                r.tag0 = Some(tag);
            }
        }
        true
    }

    /// M4 §6.3: a first request's body and session setup, here on the engine thread; its work
    /// and postage are queued for `Engine::start_request_builds`.
    #[allow(clippy::too_many_arguments)]
    fn start_request(&mut self, inviter: [u8; 32], link_sealed: Vec<u8>, link: &Invite, b: &hp_wire::InviteBundle, reply: [u8; 8], now: u64, rng: &mut dyn CryptoRng) {
        let sec = InviteSecrets::derive(&SecretBytes::from_array(*link.seed.expose_secret()));
        let reusable = link.kind == InviteKind::Reusable;
        let body = RequestBody {
            requester_id: self.account.account_id,
            name: self.account.display_name.as_bytes().to_vec(),
            reply_tag: if reusable { reply } else { [0; 8] },
            access_mac: None,
            tokens: if reusable { hp_identity::lanes::make_tokens(&[], &self.account.account_id, &link.account_id, rng) } else { Vec::new() },
        };
        let Ok(body) = body.encode(link.kind) else { return };
        let Ok(body_arr) = <[u8; hp_wire::consts::REQUEST_BODY_LEN]>::try_from(body.as_slice()) else { return };
        let (Ok(spk), Ok(dik_b)) = (hp_crypto::XwhPublicKey::from_bytes(&b.prekey_pub), XWingPublicKey::from_bytes(&b.dik_pub)) else { return };
        let Some((number, known)) = self.dev.next_number(&link.account_id, &b.device_id, now) else { return };
        let to = SetupTo { mode: SetupMode::Invite, peer_account: link.account_id, peer_device: b.device_id, spk_id: b.prekey_id, spk: &spk, dik_b: &dik_b, psk: Some(&sec.psk), body: Some(&body_arr), number, known };
        let Ok(keys) = Account::load(&self.store) else { return };
        let Ok((sess, setup_bytes, setup_secret)) = setup::initiate_full(&self.account.account_id, &self.account.device.device_id, &keys.device.dik, &to, None, now, rng, &mut NoTrace) else { return };
        let w = if reusable { b.min_work } else { 0 };
        let Ok(bundle) = b.encode() else { return };
        // M4 §15.15: its work and postage on every mint thread (the same nonce), off the engine
        // thread; the old-phone model stretches that thread's time by its minting factor
        let build = REQUEST_BUILD.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        self.request_jobs.push(RequestJob { inviter, build, kind: link.kind, invite_tag: sec.invite_tag, work: w, setup: setup_bytes.clone() });
        self.pending_requests.insert(inviter, PendingRequest { build, link_sealed, reply, bundle, sess, setup_bytes, setup_secret, invite_tag: sec.invite_tag, work: w });
    }

    /// M4 §6.3: a first request built off the engine thread goes out, with everything that went
    /// with it when it was built here: the join's state and bundle, the invite tag's route, the
    /// sealed setup secret for the re-send schedule, the fragments, the session, then the first
    /// messages. A failed build, or a join opened again or finished meanwhile, drops the request
    /// (its session and setup secret are wiped on drop); a join still at state 1 has its bundle
    /// sought again and a new request built. Returns whether contacts or tags changed.
    fn finish_request(&mut self, inviter: [u8; 32], build: u64, req: Option<Vec<u8>>, now: u64, rng: &mut dyn CryptoRng) -> bool {
        let Some(p) = self.pending_requests.remove(&inviter) else { return false };
        if p.build != build {
            self.pending_requests.insert(inviter, p);
            return false;
        }
        let Some(req) = req else {
            trace(format_args!("request build failed"));
            return false;
        };
        let row: Option<(i64, Vec<u8>, Vec<u8>)> = self.store.conn().query_row("SELECT state, link_sealed, reply_tag FROM joining WHERE inviter_account = ?1", [&inviter[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).ok();
        if row.as_ref().is_none_or(|(st, ls, rt)| *st != 1 || *ls != p.link_sealed || rt.as_slice() != p.reply) {
            trace(format_args!("request dropped: the join changed while it was built"));
            return false;
        }
        let PendingRequest { link_sealed, bundle, mut sess, setup_bytes, setup_secret, invite_tag, work: w, .. } = p;
        let Some(link) = open_link(&self.store, &link_sealed) else { return false };
        // M4 §6.3: kept for the re-send schedule (`due_resends`)
        let sealed = self.store.sealer().seal(rng, "joining", "setup_secret_sealed", &link.account_id, setup_secret.expose_secret());
        if let Ok(sealed) = sealed {
            let _ = self.store.transaction(|tx, _| {
                tx.execute(
                    "UPDATE joining SET request_ms = ?1, work_level = ?2, setup = ?3, setup_secret_sealed = ?4 WHERE inviter_account = ?5",
                    params![now as i64, i64::from(w), setup_bytes, sealed, &link.account_id[..]],
                )?;
                Ok(())
            });
        }
        self.push_request(invite_tag, &req, &setup_secret, now);
        // the setup goes now, with the request
        sess.setup_sent_ms = now;
        self.dev.insert_session(sess);
        self.dirty = true;
        let _ = self.store.transaction(|tx, _| {
            tx.execute("UPDATE joining SET state = 2, bundle = ?1 WHERE inviter_account = ?2", params![bundle, &inviter[..]])?;
            tx.execute("INSERT OR REPLACE INTO contact_route (account_id, tag, until_ms) VALUES (?1, ?2, ?3)", params![&inviter[..], &invite_tag[..], (now + 7 * 86_400_000) as i64])?;
            Ok(())
        });
        // M4 §15.21: the first messages go right after the request, in its session
        self.flush_join_queue(&inviter, now, rng);
        true
    }

    /// The request's fragments to the invite tag, each with its ack secret from the setup secret
    /// (M1a §6.6). A re-sent request carries the same ack secrets, so one ack clears every copy.
    fn push_request(&mut self, invite_tag: [u8; 8], req: &[u8], setup_secret: &SecretBytes<128>, now: u64) {
        let Ok(frags) = hp_session::device::fragment(0x02, req) else { return };
        for (i, f) in frags.into_iter().enumerate() {
            let mut r = OutRow::bare(f);
            r.kind = 2;
            r.tag0 = Some(invite_tag);
            r.ack_secret = Some(setup::fragment_ack(setup_secret, i as u8));
            r.expiry_ms = now + outbound::LIFETIME_MS;
            self.out.push(r);
        }
    }

    /// The setup secret kept for `inviter`'s request.
    fn request_secret(&self, inviter: &[u8; 32]) -> Option<SecretBytes<128>> {
        let sealed: Vec<u8> = self.store.conn().query_row("SELECT setup_secret_sealed FROM joining WHERE inviter_account = ?1", [&inviter[..]], |r| r.get(0)).ok()?;
        let v = self.store.sealer().open("joining", "setup_secret_sealed", inviter, &sealed).ok()?;
        <[u8; 128]>::try_from(v.expose_secret()).ok().map(SecretBytes::from_array)
    }

    /// M4 §6.3 (HLD §5.3 item 4): sent requests that no fragment ack has cleared within
    /// `REQUEST_RETRY_ESCALATE`, with the work level of the next send (reusable links escalate by
    /// `lanes::next_work_level`; single-use ones are sent again as they were, until the link
    /// expires). "Acknowledged" is read as the fragments' delivery ack: the router no longer holds
    /// an own bundle with any of their ack commitments (provisional, spec §15.5).
    fn due_resends(&self, now: u64) -> Vec<Resend> {
        let rows: Vec<JoiningSent> = self
            .store
            .conn()
            .prepare("SELECT inviter_account, link_sealed, request_ms, work_level, setup FROM joining WHERE state = 2 AND setup IS NOT NULL AND request_ms > 0")
            .and_then(|mut st| st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).map(|it| it.flatten().collect()))
            .unwrap_or_default();
        let mut v = Vec::new();
        for (acc, ls, sent, w, setup_bytes) in rows {
            let Ok(acc) = <[u8; 32]>::try_from(acc.as_slice()) else { continue };
            if self.resending.contains(&acc) || now < (sent as u64).saturating_add(hp_wire::consts::REQUEST_RETRY_ESCALATE.as_millis() as u64) {
                continue;
            }
            let Some(link) = open_link(&self.store, &ls) else { continue };
            if link.expiry != 0 && now / 60_000 > u64::from(link.expiry) {
                continue;
            }
            let Some(secret) = self.request_secret(&acc) else { continue };
            // held own fragments: none means every fragment was acknowledged (or never built)
            let held = (0..REQUEST_FRAGMENTS_CHECKED).any(|i| !self.router.stores().ids_with_commit(&hp_route::commit_of(&setup::fragment_ack(&secret, i))).is_empty());
            if !held {
                continue;
            }
            let w = w as u8;
            let next = if link.kind == InviteKind::Reusable { hp_identity::lanes::next_work_level(w, false, sent as u64, now).unwrap_or(w) } else { w };
            let sec = InviteSecrets::derive(&SecretBytes::from_array(*link.seed.expose_secret()));
            v.push(Resend { inviter: acc, kind: link.kind, invite_tag: sec.invite_tag, work: next, setup: setup_bytes });
        }
        v
    }

    /// M4 §6.3: a rebuilt request goes out again under the same ack secrets.
    fn resend_request(&mut self, inviter: [u8; 32], req: &[u8], w: u8, now: u64) {
        self.resending.remove(&inviter);
        let state: Option<i64> = self.store.conn().query_row("SELECT state FROM joining WHERE inviter_account = ?1", [&inviter[..]], |r| r.get(0)).ok();
        let Some(secret) = self.request_secret(&inviter) else { return };
        let ls: Option<Vec<u8>> = self.store.conn().query_row("SELECT link_sealed FROM joining WHERE inviter_account = ?1", [&inviter[..]], |r| r.get(0)).ok();
        let Some(link) = ls.and_then(|ls| open_link(&self.store, &ls)) else { return };
        // built for this join: one that ended (a block) can have been followed by a new one meanwhile
        let setup: Option<Vec<u8>> = self.store.conn().query_row("SELECT setup FROM joining WHERE inviter_account = ?1", [&inviter[..]], |r| r.get(0)).ok().flatten();
        let ours = hp_wire::ContactRequest::decode(req).is_ok_and(|r| setup.is_some_and(|s| s == r.setup));
        if state != Some(2) || !ours {
            return;
        }
        let sec = InviteSecrets::derive(&SecretBytes::from_array(*link.seed.expose_secret()));
        self.push_request(sec.invite_tag, req, &secret, now);
        let _ = self.store.transaction(|tx, _| {
            tx.execute("UPDATE joining SET request_ms = ?1, work_level = ?2 WHERE inviter_account = ?3", params![now as i64, i64::from(w), &inviter[..]])?;
            Ok(())
        });
        self.dirty = true;
        trace(format_args!("request re-sent with work {w}"));
    }

    fn conversations(&self) -> Vec<ConversationItem> {
        let mut v = Vec::new();
        for (acc, c) in &self.contacts {
            if !c.announced {
                continue;
            }
            let conv = conv_of(acc);
            let last: i64 = self.store.conn().query_row("SELECT coalesce(max(sent_ms), 0) FROM message WHERE conv_id = ?1", [&conv[..]], |r| r.get(0)).unwrap_or(0);
            let ds: Option<i64> = self.store.conn().query_row("SELECT disappearing_s FROM conversation WHERE conv_id = ?1", [&conv[..]], |r| r.get(0)).ok().flatten();
            v.push(ConversationItem { conv: ConvId(conv), display_name: c.name.clone(), disappear_s: ds.unwrap_or(0) as u32, last_ms: last as u64 });
        }
        v
    }

    fn messages(&self, conv: &[u8; 16], limit: u32) -> Vec<api::MessageItem> {
        let own = self.account.account_id;
        let ids: Vec<Vec<u8>> = {
            let Ok(mut st) = self.store.conn().prepare("SELECT message_id FROM message WHERE conv_id = ?1 AND (content_type IN (1, 2, 11) OR stand_in_for IS NOT NULL) ORDER BY graph_pos DESC, sent_ms DESC LIMIT ?2") else { return Vec::new() };
            st.query_map(params![&conv[..], i64::from(limit)], |r| r.get(0)).map(|it| it.flatten().collect()).unwrap_or_default()
        };
        let mut out: Vec<api::MessageItem> = ids.iter().filter_map(|i| <[u8; 8]>::try_from(i.as_slice()).ok()).filter_map(|i| view::item(self.store.conn(), conv, &i, &own).ok().flatten()).collect();
        out.reverse();
        out
    }
}

#[cfg(test)]
mod order_tests {
    use super::first_changed;

    #[test]
    fn rewrite_starts_where_the_order_changed() {
        let id = |n: u8| [n; 8];
        let prev = [id(1), id(2), id(9), id(3)];
        // appended at the end: only the new tail
        assert_eq!(first_changed(Some(&prev), &[id(1), id(2), id(9), id(3), id(4)]), 4);
        // the PC-phone failure: 9 had been placed early (its parent was missing); its parent 8
        // arrives at the end and 9 moves after it, so 3 shifts down from index 3 to index 2
        assert_eq!(first_changed(Some(&prev), &[id(1), id(2), id(3), id(8), id(9)]), 2);
        // nothing known: everything
        assert_eq!(first_changed(None, &[id(1)]), 0);
    }
}

#[cfg(test)]
mod binding_tests {
    use super::{binding_link, BindValues, DevKey};
    use std::collections::HashMap;

    const A: DevKey = ([1; 32], [1; 16]);
    const B: DevKey = ([2; 32], [2; 16]);
    /// A contact of both.
    const M: DevKey = ([3; 32], [3; 16]);

    fn sent(v: &BindValues, me: &DevKey) -> (bool, [u8; 16]) {
        let p = v.payload(me);
        (p[0] == 1, p[1..].try_into().unwrap())
    }

    /// The two ends of a link derive the same pair of keys with the roles swapped: what one sends is
    /// what the other takes, from that device alone.
    #[test]
    fn each_end_takes_what_the_other_sends() {
        for (a_dialed, kinds) in [(true, (false, true)), (false, (true, false))] {
            let (a, b) = (BindValues::of(&[5; 32], a_dialed), BindValues::of(&[5; 32], !a_dialed));
            let ((ka, va), (kb, vb)) = (sent(&a, &A), sent(&b, &B));
            assert_eq!((ka, kb), kinds);
            assert_ne!(va, vb);
            let at_a = HashMap::from([(1, a), (2, BindValues::of(&[6; 32], a_dialed))]);
            let at_b = HashMap::from([(1, b), (2, BindValues::of(&[7; 32], !a_dialed))]);
            assert_eq!(binding_link(&at_b, ka, &va, &A), Some(1));
            assert_eq!(binding_link(&at_a, kb, &vb, &B), Some(1));
            // sent back to the end that made it, or under the other kind
            assert_eq!(binding_link(&at_a, ka, &va, &B), None);
            assert_eq!(binding_link(&at_a, kb, &va, &B), None);
            assert_eq!(binding_link(&at_b, kb, &va, &A), None);
            // M got A's value inside its own session with A, and passes it to B as its own; and
            // another device of A's account does the same
            for x in [M, (A.0, [9; 16]), (M.0, A.1)] {
                assert_eq!(binding_link(&at_b, ka, &va, &x), None);
            }
        }
    }

    /// The values as the spec's vector has them (§15.15), computed apart from this code.
    #[test]
    fn the_value_is_as_written() {
        let secret: [u8; 32] = core::array::from_fn(|i| i as u8);
        let me: DevKey = ([0xA1; 32], [0xD1; 16]);
        for (dialed, want) in [
            (true, [0xC1, 0xA1, 0x4D, 0xCA, 0xC9, 0xC7, 0xA1, 0xBC, 0x00, 0x97, 0xE0, 0x46, 0x46, 0x94, 0xBE, 0xF9]),
            (false, [0xC1, 0xE9, 0x41, 0xC8, 0xC2, 0xDB, 0x9E, 0x33, 0xDD, 0x72, 0xB3, 0x9B, 0xD7, 0x8B, 0xFD, 0xBC]),
        ] {
            assert_eq!(sent(&BindValues::of(&secret, dialed), &me), (!dialed, want));
        }
    }

    /// §15.34: a forged or unknown value matches no link.
    #[test]
    fn a_forged_or_unknown_binding_matches_no_link() {
        let at_b = HashMap::from([(1, BindValues::of(&[5; 32], false))]);
        for v in [[0u8; 16], [9; 16]] {
            assert!([true, false].iter().all(|k| binding_link(&at_b, *k, &v, &A).is_none()));
        }
        assert_eq!(binding_link(&HashMap::new(), false, &[1; 16], &A), None, "no link at all");
    }
}

/// M4 §15.15: the link bindings as the engine takes and sends them, on the state of
/// `revoke_step_tests::world`: E's engine with a session to contact B.
#[cfg(test)]
mod binding_step_tests {
    use super::own_fixture::{B, BD, T0};
    use super::revoke_step_tests::{at_b_all, outbox, start, world, Inputs, World};
    use super::{conv_of, direct_row_due, DevKey, Engine, EngineInput, IdOp};
    use crate::api::{Command, ConvId};
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::SecretBytes;
    use hp_identity::keys::{AccountKeys, DeviceKeys};
    use hp_identity::manifest::build_manifest;
    use hp_identity::syncstore::Effect as SyncEffect;
    use hp_identity::{account, Account};
    use hp_link::{LinkEvent, LinkKind};
    use hp_session::store::OutRow;
    use hp_session::Event as SEv;
    use hp_store::sql::params;
    use hp_wire::consts::{POSTAGE_BITS_MSG, RATCHET_BODY_LEN, RATCHET_HEADER_LEN};
    use hp_wire::session::{ctype, ContentObject, Envelope, RatchetEnvelope};
    use hp_wire::Payload;

    const NODE: [u8; 32] = [0x77; 32];
    const NOW: u64 = T0 + 60_000;

    /// The value of `kind` for link `l` from device `who`, as the spec has it (`up` gives the link
    /// the secret `[l; 32]`).
    fn value_of(l: u64, kind: u8, who: &DevKey) -> Vec<u8> {
        let mut m = [l as u8; 33];
        m[32] = kind;
        let k = hp_crypto::derive_key::<32>(&hp_crypto::labels::ROUTE_LINK_BINDING, &m);
        let v = hp_crypto::keyed_hash(&k, &[&who.0[..], &who.1[..]].concat());
        [&[kind][..], &v[..16]].concat()
    }

    /// B's.
    fn value(l: u64, kind: u8) -> Vec<u8> {
        value_of(l, kind, &(B, BD))
    }

    /// E's.
    fn value_e(w: &World, l: u64, kind: u8) -> Vec<u8> {
        value_of(l, kind, &(w.o.e.account_id, w.o.e.device.device_id))
    }

    fn up(eng: &mut Engine, id: u64, dialed: bool) {
        eng.link(LinkEvent::Up { id, peer: NODE, link_secret: [id as u8; 32], rtt_ms: 1, metered: false, kind: LinkKind::Internet, dialed }, NOW);
    }

    /// E in a first contact with B (provisional), started, with internet link 7 up.
    fn first_contact(name: &str, seed: u64, dialed: bool) -> (World, Engine, tokio::runtime::Runtime, Inputs) {
        let mut w = world(name, seed);
        w.o.store_e.conn().execute("UPDATE contact SET provisional = 1, provisional_until_ms = ?2 WHERE account_id = ?1", params![&B[..], (NOW + 86_400_000) as i64]).unwrap();
        let vault = std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1)));
        let (mut eng, rt, mer, _) = start(&w.o.dirs[0], Box::new(vault), NOW, 3);
        up(&mut eng, 7, dialed);
        (w, eng, rt, mer)
    }

    /// B's device sends E a link binding `payload`; its bundle came on link `on`. One step.
    fn from_b(w: &mut World, eng: &mut Engine, payload: Vec<u8>, on: u64) {
        hear_b(w, eng, payload, on);
        eng.commit_and_release();
    }

    /// `from_b` without the end of the step.
    fn hear_b(w: &mut World, eng: &mut Engine, payload: Vec<u8>, on: u64) {
        let (own, ed) = (w.o.e.account_id, w.o.e.device.device_id);
        let c = ContentObject { ctype: ctype::LINK_BINDING, sent_ms: NOW, parents: vec![], payload };
        let evs = w.dev_b.send_content(&own, &c, NOW, &mut w.o.rng).unwrap();
        let ev = eng.ev.clone();
        let live = eng.live.as_mut().unwrap();
        for e in &evs {
            if let SEv::Emit { envelope, to } = e
                && to.is_none_or(|t| t.account == own && t.device == ed)
            {
                let tag = live.next_tag;
                live.next_tag += 1;
                let out = live.dev.deliver(tag, envelope, NOW, &mut *eng.plat.rng);
                live.deliver_link = Some(on);
                live.session_events(out, &ev, NOW);
                live.deliver_link = None;
            }
        }
        live.dirty = true;
    }

    /// The link bindings E sent that B had not read yet.
    fn at_b(w: &mut World, eng: &mut Engine) -> Vec<Vec<u8>> {
        // a second step commits what the first one's bindings queued
        eng.live.as_mut().unwrap().dirty = true;
        eng.commit_and_release();
        let rows = outbox(&eng.live.as_ref().unwrap().store);
        let (own, n) = (w.o.e.account_id, w.o.n.device.device_id);
        let (got, _) = at_b_all(&rows, &own, &n, &mut w.dev_b, &mut w.tag, &mut w.o.rng, NOW);
        got.into_iter().filter(|(c, _)| *c == ctype::LINK_BINDING).map(|(_, p)| p).collect()
    }

    fn bound(eng: &Engine) -> Vec<(u64, DevKey)> {
        eng.live.as_ref().unwrap().bound.iter().map(|(l, k)| (*l, *k)).collect()
    }

    fn end(w: World, eng: Engine, rt: tokio::runtime::Runtime) {
        drop(eng);
        drop(rt);
        w.o.cleanup();
    }

    /// A contact (or a requester) that is not at the other end of link 7 sends E's own value back:
    /// it binds nothing, however often it is sent, and E never gives away the value that would.
    /// The end that does hold the link's secret still binds it, whichever end dialed.
    #[test]
    fn a_binding_value_sent_back_binds_nothing() {
        for (seed, dialed) in [(61, true), (62, false)] {
            let (mut w, mut eng, rt, _mer) = first_contact(&format!("bd-echo-{dialed}"), seed, dialed);
            // B names a link E does not have: E offers the link that message came on
            from_b(&mut w, &mut eng, value(200, 0), 7);
            let sent = at_b(&mut w, &mut eng);
            assert_eq!(sent.len(), 1, "E sends its value of link 7");
            let kind = sent[0][0];
            assert_eq!(sent[0], value_e(&w, 7, kind));
            for _ in 0..2 {
                from_b(&mut w, &mut eng, sent[0].clone(), 7);
                assert_eq!(bound(&eng), vec![], "E's own value binds nothing (E dialed: {dialed})");
                assert!(!eng.live.as_ref().unwrap().router.is_bound(7), "and the link's token bucket stays");
            }
            for p in at_b(&mut w, &mut eng) {
                assert_eq!(p, sent[0], "E never sends the other end's value");
            }
            // the other value, which only the link's other end can compute
            from_b(&mut w, &mut eng, value(7, 1 - kind), 7);
            assert_eq!(bound(&eng), vec![(7, (B, BD))], "the honest other end binds it (E dialed: {dialed})");
            assert!(eng.live.as_ref().unwrap().router.is_bound(7));
            end(w, eng, rt);
        }
    }

    /// Link 7's other end is device X, a contact of E and of B, or another device of B's account. X
    /// sent B its value of that link (a device offers a contact the link its message came on), and B
    /// passes it to E in its own session: it binds nothing, since B isn't at that end. Before, E took
    /// the link for B's, and sent B's messages to X without postage.
    #[test]
    fn a_value_that_another_device_made_binds_nothing() {
        for (seed, dialed) in [(65, true), (66, false)] {
            let (mut w, mut eng, rt, _mer) = first_contact(&format!("bd-passed-{dialed}"), seed, dialed);
            for x in [([0x58; 32], [0x59; 16]), (B, [0x5A; 16]), ([0x58; 32], BD)] {
                from_b(&mut w, &mut eng, value_of(7, u8::from(dialed), &x), 7);
                assert_eq!(bound(&eng), vec![], "E dialed: {dialed}");
            }
            from_b(&mut w, &mut eng, value(7, u8::from(dialed)), 7);
            assert_eq!(bound(&eng), vec![(7, (B, BD))], "control: B's own");
            end(w, eng, rt);
        }
    }

    /// Both ends offer the same link at once: each has sent its value before the other's comes.
    /// The two values differ by the ends' roles, so both ends bind. Without a value of its own on
    /// the way, an end answers the other's once.
    #[test]
    fn both_ends_may_offer_a_link_at_once() {
        let mut kinds = Vec::new();
        for (seed, dialed) in [(63, true), (64, false)] {
            let (mut w, mut eng, rt, _mer) = first_contact(&format!("bd-both-{dialed}"), seed, dialed);
            eng.live.as_mut().unwrap().node_of.insert((B, BD), NODE);
            eng.live.as_mut().unwrap().rebind(&(B, BD), NOW, &mut TestRng::seeded(5));
            let sent = at_b(&mut w, &mut eng);
            assert_eq!(sent.len(), 1, "E offers link 7");
            kinds.push(sent[0][0]);
            // the other end offered it at the same time, not having read E's
            from_b(&mut w, &mut eng, value(7, u8::from(dialed)), 7);
            assert_eq!(bound(&eng), vec![(7, (B, BD))], "bound by the other end's own offer (E dialed: {dialed})");
            assert_eq!(at_b(&mut w, &mut eng), Vec::<Vec<u8>>::new(), "nothing more to send: E's value is out");
            // a replacement link that the other end offers first: E binds it and answers once
            up(&mut eng, 8, dialed);
            from_b(&mut w, &mut eng, value(8, u8::from(dialed)), 8);
            assert_eq!(bound(&eng), vec![(7, (B, BD)), (8, (B, BD))]);
            let own_kind = u8::from(!dialed);
            assert_eq!(at_b(&mut w, &mut eng), vec![value_e(&w, 8, own_kind)], "the answer is E's own value");
            from_b(&mut w, &mut eng, value(8, u8::from(dialed)), 8);
            assert_eq!(at_b(&mut w, &mut eng), Vec::<Vec<u8>>::new(), "once");
            end(w, eng, rt);
        }
        assert_eq!(kinds, vec![0, 1], "the two ends of a link offer different values");
    }

    /// The world, E's engine with its runtime and inputs, contact C with its two devices, and the
    /// manifest that drops the second.
    type TwoDevices = (World, Engine, tokio::runtime::Runtime, Inputs, [u8; 32], [[u8; 16]; 2], Vec<u8>);

    /// A final contact C with two devices, as E stores it, their manifest without the second one,
    /// and E's started engine with a bound link to each: 7 to the first, 8 to the second. A link
    /// of the second was lost (9), and C got E's value of link 10. Of three rows sent without
    /// postage one is a chunk for both devices, and one for each device alone.
    fn two_devices(name: &str, seed: u64) -> TwoDevices {
        let mut w = world(name, seed);
        let mut rng = TestRng::seeded(seed + 1);
        let keys = AccountKeys::derive(&SecretBytes::from_array([0xC; 32]));
        let c = keys.account_id;
        let devs = [1, 2].map(|k| {
            let device = DeviceKeys::generate(&mut TestRng::seeded(seed + 10 + k), &[]);
            Account { account_id: c, aik_pub: keys.aik_pub.clone(), device, display_name: String::new() }.device_entry(k)
        });
        let ids = [devs[0].device_id, devs[1].device_id];
        let m1 = build_manifest(&keys.aik, devs.to_vec(), vec![], 0, 1, &mut rng).unwrap();
        let v1 = hp_wire::manifest::Manifest::decode(&m1).unwrap().version;
        let m2 = build_manifest(&keys.aik, vec![devs[0].clone()], vec![ids[1]], v1, 2, &mut rng).unwrap();
        w.o.store_e.conn().execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'C', 'c', 0)", params![&c[..]]).unwrap();
        account::accept_manifest(&mut w.o.store_e, &m1, Some(&c), T0).unwrap();
        let vault = std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1)));
        let (mut eng, rt, mer, _) = start(&w.o.dirs[0], Box::new(vault), NOW, 3);
        eng.refresh_contacts();
        for l in [7, 8, 10] {
            up(&mut eng, l, true);
        }
        let live = eng.live.as_mut().unwrap();
        live.bound.insert(7, (c, ids[0]));
        live.bound.insert(8, (c, ids[1]));
        live.node_of.insert((c, ids[1]), NODE);
        live.lost_bound.insert(9, ((c, ids[1]), NOW));
        live.hinted.insert((c, 10));
        live.direct_rows.insert(-1, (vec![7, 8], NOW));
        live.direct_rows.insert(-2, (vec![7], NOW));
        live.direct_rows.insert(-3, (vec![8], NOW));
        live.share_bound();
        live.router.step(super::RIn::SetBoundLinks(vec![7, 8]), NOW, &mut rng);
        live.dirty = true;
        eng.commit_and_release();
        assert_eq!(bound(&eng), vec![(7, (c, ids[0])), (8, (c, ids[1]))], "both stand while the manifest lists both devices");
        (w, eng, rt, mer, c, ids, m2)
    }

    /// Everywhere a binding is kept: the engine, the build jobs' copy and the router.
    fn unbound(eng: &Engine, l: u64, key: DevKey) {
        let live = eng.live.as_ref().unwrap();
        assert!(!live.bound.contains_key(&l), "link {l} is not bound any more");
        assert!(!live.router.is_bound(l), "its token bucket applies again");
        assert!(!live.bound_share.lock().unwrap().contains_key(&key), "no build job sends on it without postage");
        assert!(!live.lost_bound.values().any(|(k, _)| *k == key), "no replacement is awaited");
        assert!(!live.node_of.contains_key(&key), "and none will be offered");
        assert!(live.link_bind.contains_key(&l), "the link itself stays up");
    }

    /// M5a §3.2: a contact's newer manifest drops a device: in that step its link is a stranger's
    /// again. The other device's link stays bound, and a chunk for both waits for the device kept
    /// alone; the row for the dropped device is due as when its link goes down for good.
    #[test]
    fn a_device_dropped_by_its_accounts_manifest_loses_its_bound_link() {
        let (w, mut eng, rt, _mer, c, ids, m2) = two_devices("bd-manifest", 65);
        let live = eng.live.as_mut().unwrap();
        live.identity.push(IdOp::Control(c, ctype::MANIFEST, zeroize::Zeroizing::new(m2), None));
        live.dirty = true;
        eng.commit_and_release();
        unbound(&eng, 8, (c, ids[1]));
        assert_eq!(bound(&eng), vec![(7, (c, ids[0]))], "the device it keeps stays bound");
        let live = eng.live.as_ref().unwrap();
        assert!(live.router.is_bound(7));
        assert_eq!(live.direct_rows[&-1].0, vec![7], "a chunk for both is now for the one");
        let due = |row: i64| direct_row_due(&live.direct_rows[&row].0, live.direct_rows[&row].1, &live.bound, &live.lost_bound, NOW);
        assert!(!due(-1) && !due(-2) && due(-3));
        end(w, eng, rt);
    }

    /// M5a §5.6: a block is carried out though the bucket of the blocked owner can't be deleted at
    /// that moment (`relay.db` takes no write). It is stored by then, and the app was told that it had
    /// failed: the contact stayed in memory, and its messages went on being opened until a restart.
    #[test]
    fn a_block_counts_though_the_owners_bucket_cannot_be_deleted_now() {
        use hp_identity::syncstore::{self, OwnDevices};
        let (w, mut eng, rt, _mer, c, _, _) = two_devices("bd-bucket", 68);
        let full = |s: &mut hp_store::Store, owner: &[u8; 32]| {
            s.relay().ensure_bucket(hp_store::BucketKind::Mailbox, owner, 1 << 20).unwrap();
            s.relay().fail_writes_for_test(true).unwrap();
        };
        full(&mut eng.live.as_mut().unwrap().store, &c);
        eng.input(EngineInput::Command(1, Command::Block { conv: ConvId(conv_of(&c)) }));
        let live = eng.live.as_mut().unwrap();
        assert!(account::blocked(&live.store, &c).unwrap(), "stored");
        assert!(live.dev.blocked.contains(&c) && !live.contacts.contains_key(&c), "and carried out");
        live.store.relay().fail_writes_for_test(false).unwrap();
        end(w, eng, rt);
        // the same at an own device that hears of the block
        let mut o = super::own_fixture::linked("bd-bucket-n", 69);
        syncstore::block_with_op(&mut o.store_e, None, &o.e, &B, 1, T0 + 10, &mut o.rng).unwrap();
        full(&mut o.store_n, &B);
        let hk = syncstore::hash_key(&o.store_n).unwrap().unwrap();
        let on = OwnDevices::load(&o.store_n, &o.n).unwrap();
        let mut fx = Vec::new();
        for w in syncstore::waiting(&o.store_e, &o.n.device.device_id).unwrap() {
            let op = w.op.expect("rebuilt").encode().unwrap();
            fx.extend(syncstore::receive(&mut o.store_n, &hk, &on, &mut hp_identity::syncrepair::RepairMemory::default(), o.e.device.device_id, &op, None, T0 + 20, &mut o.rng).unwrap().effects);
        }
        assert!(fx.contains(&SyncEffect::Blocked(B)), "the engine hears of it: {fx:?}");
        o.cleanup();
    }

    /// A block, and a contact's removal by an own other device's op: every link of the account
    /// loses its binding in that step, and the offers that went to it are forgotten, so a later
    /// first contact with it starts afresh.
    #[test]
    fn a_blocked_or_removed_contact_loses_its_bound_links() {
        for (k, name) in ["bd-block", "bd-removed"].into_iter().enumerate() {
            let (w, mut eng, rt, _mer, c, ids, _) = two_devices(name, 66 + k as u64);
            if k == 0 {
                eng.input(EngineInput::Command(1, Command::Block { conv: ConvId(conv_of(&c)) }));
            } else {
                let ev = eng.ev.clone();
                let live = eng.live.as_mut().unwrap();
                for t in ["contact", "manifest"] {
                    live.store.conn().execute(&format!("DELETE FROM {t} WHERE account_id = ?1"), params![&c[..]]).unwrap();
                }
                assert!(live.sync_effect(SyncEffect::ContactRemoved(c), &ev, &mut TestRng::seeded(5)));
                eng.refresh_contacts();
            }
            eng.commit_and_release();
            for (l, d) in [(7, ids[0]), (8, ids[1])] {
                unbound(&eng, l, (c, d));
            }
            assert!(eng.live.as_ref().unwrap().hinted.is_empty(), "the pending offers are forgotten");
            end(w, eng, rt);
        }
    }

    /// M1a §6.9: a provisional contact that lapses goes the same way, and a binding that came in
    /// the step in which its contact was blocked binds nothing and is not answered.
    #[test]
    fn a_lapsed_contact_and_a_late_binding_bind_nothing() {
        let (mut w, mut eng, rt, _mer) = first_contact("bd-lapsed", 68, true);
        from_b(&mut w, &mut eng, value(7, 1), 7);
        assert_eq!(bound(&eng), vec![(7, (B, BD))]);
        eng.live.as_ref().unwrap().store.conn().execute("UPDATE contact SET provisional_until_ms = ?1", params![NOW as i64]).unwrap();
        eng.tick(NOW);
        eng.commit_and_release();
        unbound(&eng, 7, (B, BD));
        assert!(eng.live.as_ref().unwrap().hinted.is_empty());
        end(w, eng, rt);

        let (mut w, mut eng, rt, _mer) = first_contact("bd-late", 69, true);
        hear_b(&mut w, &mut eng, value(7, 1), 7);
        eng.input(EngineInput::Command(1, Command::Block { conv: ConvId(conv_of(&B)) }));
        eng.commit_and_release();
        unbound(&eng, 7, (B, BD));
        assert!(eng.live.as_ref().unwrap().contact_bound.is_empty() && eng.live.as_ref().unwrap().hinted.is_empty());
        end(w, eng, rt);
    }


    /// A setup's fragments are stamped, whether the device's link was bound when their build job
    /// started or got bound while it ran: the receiver refuses a fragment without postage, so the
    /// setup waited `STAMP_LATER_MS`. A session message to the device still goes without postage.
    #[test]
    fn setup_fragments_are_stamped_on_a_bound_link() {
        for meanwhile in [false, true] {
            let (w, mut eng, rt, mut mer, c, ids, _) = two_devices(&format!("bd-frag-{meanwhile}"), 70 + u64::from(meanwhile));
            while mer.try_recv().is_ok() {}
            let live = eng.live.as_mut().unwrap();
            live.direct_rows.clear();
            if meanwhile {
                // the job sees a link that was bound after it started
                live.bound.clear();
            }
            assert_eq!(live.bound_share.lock().unwrap().get(&(c, ids[0])), Some(&7));
            let mut envs = hp_session::device::fragment(0x01, &[7; 400]).unwrap();
            let frags = envs.len();
            let ratchet = RatchetEnvelope { hint: [3; 8], c_h: [4; RATCHET_HEADER_LEN + 16], c_b: Box::new([5; RATCHET_BODY_LEN + 16]) };
            envs.push(Envelope::Ratchet(ratchet).encode().unwrap());
            for e in envs {
                let mut r = OutRow::bare(e);
                (r.to_account, r.to_device, r.tag0) = (Some(c), Some(ids[0]), Some([6; 8]));
                live.out.push(r);
            }
            eng.commit_and_release();
            let (mut stamped, mut direct) = (0, 0);
            while stamped + direct < frags + 1 {
                let Some(EngineInput::Built(v)) = rt.block_on(mer.recv()) else { continue };
                for (_, b, links) in v {
                    let Payload::Sealed(env) = b.payload() else { panic!("a sealed payload") };
                    if matches!(Envelope::decode(&env[..]), Ok(Envelope::Fragment(_))) {
                        assert_eq!(links, Vec::<u64>::new(), "a fragment goes as any own bundle (bound meanwhile: {meanwhile})");
                        assert!(hp_crypto::postage_bits(b.bundle_id(), b.postage_nonce()) >= u32::from(POSTAGE_BITS_MSG), "with its postage");
                        stamped += 1;
                    } else {
                        assert_eq!(links, vec![7], "a session message without postage, on the bound link");
                        direct += 1;
                    }
                }
            }
            assert_eq!((stamped, direct), (frags, 1));
            // rows still without a stored bundle: the message asks for a replacement of a lost
            // link, the fragments alone do not
            let live = eng.live.as_ref().unwrap();
            assert!(live.unbuilt_to(&c));
            live.store.conn().execute("DELETE FROM outbox WHERE out_id = (SELECT max(out_id) FROM outbox)", []).unwrap();
            assert!(!live.unbuilt_to(&c));
            end(w, eng, rt);
        }
    }
}

#[cfg(test)]
mod direct_link_tests {
    use super::{direct_link_for, direct_link_now, direct_links_for, direct_row_due, links_to_all, DevKey, REBIND_MS, STAMP_LATER_MS};
    use std::collections::{BTreeMap, HashMap};

    const E: [u8; 16] = [0xE; 16];
    const N: [u8; 16] = [0x4E; 16];

    /// The stall of the stand-in's IW comparison (2026-12-09): the inviter's bound link was lost
    /// just before its identity bundles were built. They are built for the lost link while the
    /// replacement is awaited, not minted; after the wait, or with no lost link, they are minted.
    #[test]
    fn rows_built_while_a_lost_bound_link_awaits_its_replacement_go_without_postage() {
        let (a, b) = (([1u8; 32], E), ([2u8; 32], E));
        let mut bound: BTreeMap<u64, DevKey> = BTreeMap::new();
        let mut lost: HashMap<u64, (DevKey, u64)> = HashMap::new();
        // nothing bound, nothing lost: minted
        assert_eq!(direct_link_for(&bound, &lost, &a, 1_000), None);
        // bound: on that link
        bound.insert(7, a);
        bound.insert(8, b);
        assert_eq!(direct_link_for(&bound, &lost, &a, 1_000), Some(7));
        // link 7 went down at 1 000: within the wait, built for it (the latest loss if several)
        bound.remove(&7);
        lost.insert(7, (a, 1_000));
        lost.insert(5, (a, 900));
        lost.insert(9, (b, 1_000));
        assert_eq!(direct_link_for(&bound, &lost, &a, 1_000 + REBIND_MS - 1), Some(7));
        // the wait is over: minted
        assert_eq!(direct_link_for(&bound, &lost, &a, 1_000 + REBIND_MS), None);
        // a replacement is bound: on it, whatever was lost
        bound.insert(11, a);
        assert_eq!(direct_link_for(&bound, &lost, &a, 1_000), Some(11));
        // another contact's links never count
        assert_eq!(direct_link_for(&bound, &lost, &([3u8; 32], E), 1_000), None);
    }

    #[test]
    fn a_bundle_built_for_a_lost_bound_link_goes_to_the_contacts_other_bound_link() {
        let (a, b) = (([1u8; 32], E), ([2u8; 32], E));
        let mut bound: BTreeMap<u64, DevKey> = BTreeMap::new();
        bound.insert(7, a);
        // still bound: unchanged
        assert_eq!(direct_link_now(&bound, &a, 7), 7);
        // lost, and no other link of the contact is bound: it stays (and waits for a replacement)
        bound.clear();
        bound.insert(9, b);
        assert_eq!(direct_link_now(&bound, &a, 7), 7);
        // lost, and a replacement is bound: there, not on another contact's link
        bound.insert(12, a);
        bound.insert(11, a);
        assert_eq!(direct_link_now(&bound, &a, 7), 11);
    }

    /// Issue #1, 7808478619 point 3 (orch, 7808489675): with a link bound to contact A's device E
    /// and another to A's device N, each device's rows go without postage on that device's own
    /// link. Before, the links were kept per account: N's row went on E's link, E refused it, and
    /// N's copy waited `STAMP_LATER_MS` (20 s) for its postage.
    #[test]
    fn a_two_device_contacts_rows_each_go_on_their_own_devices_bound_link() {
        let a = [1u8; 32];
        let mut bound: BTreeMap<u64, DevKey> = BTreeMap::new();
        let lost: HashMap<u64, (DevKey, u64)> = HashMap::new();
        bound.insert(7, (a, E));
        bound.insert(8, (a, N));
        assert_eq!(direct_links_for(&bound, &lost, &a, Some(E), &[E, N], 1_000), vec![7]);
        assert_eq!(direct_links_for(&bound, &lost, &a, Some(N), &[E, N], 1_000), vec![8]);
        // only E's link is up: N's row is stamped at once, never sent on E's link
        bound.remove(&8);
        assert_eq!(direct_links_for(&bound, &lost, &a, Some(N), &[E, N], 1_000), Vec::<u64>::new());
        assert_eq!(direct_links_for(&bound, &lost, &a, Some(E), &[E, N], 1_000), vec![7]);
        // N's replacement link takes N's rows only
        bound.insert(9, (a, N));
        assert_eq!(direct_link_now(&bound, &(a, N), 8), 9);
        assert_eq!(direct_link_now(&bound, &(a, E), 8), 7, "a lost link of N's never goes to E's");
    }

    /// Content chunks go to the account tag: on each bound link of the account's listed devices,
    /// or, when a listed device has no bound link, stamped at once (one bundle reaches them all).
    #[test]
    fn chunks_go_on_each_bound_link_of_the_account_or_are_stamped_at_once() {
        let a = [1u8; 32];
        let mut bound: BTreeMap<u64, DevKey> = BTreeMap::new();
        let mut lost: HashMap<u64, (DevKey, u64)> = HashMap::new();
        bound.insert(7, (a, E));
        bound.insert(8, (a, N));
        bound.insert(3, ([2u8; 32], E));
        assert_eq!(direct_links_for(&bound, &lost, &a, None, &[E, N], 1_000), vec![7, 8]);
        // a third listed device with no bound link: stamped at once
        assert_eq!(direct_links_for(&bound, &lost, &a, None, &[E, N, [0x33; 16]], 1_000), Vec::<u64>::new());
        // no listed device: stamped
        assert_eq!(direct_links_for(&bound, &lost, &a, None, &[], 1_000), Vec::<u64>::new());
        // N's link went down just now: built for it while its replacement is awaited
        bound.remove(&8);
        lost.insert(8, ((a, N), 1_000));
        assert_eq!(direct_links_for(&bound, &lost, &a, None, &[E, N], 1_500), vec![7, 8]);
        assert_eq!(direct_links_for(&bound, &lost, &a, None, &[E, N], 1_000 + REBIND_MS), Vec::<u64>::new());
    }

    /// M4 §15.16: a bundle that waits for its postage goes without it once its device has a bound
    /// link; a chunk once every listed device has one. Before, only the rows to one device did, so
    /// an identity queued just before its link was bound was minted chunk by chunk.
    #[test]
    fn a_waiting_chunk_goes_without_postage_once_every_listed_device_has_a_bound_link() {
        let (a, b) = ([1u8; 32], [2u8; 32]);
        let mut bound: BTreeMap<DevKey, u64> = BTreeMap::new();
        bound.insert((b, N), 3);
        assert_eq!(links_to_all(&bound, &[(a, E)]), Vec::<u64>::new());
        assert_eq!(links_to_all(&bound, &[(a, E), (a, N)]), Vec::<u64>::new());
        bound.insert((a, E), 9);
        assert_eq!(links_to_all(&bound, &[(a, E)]), vec![9]);
        assert_eq!(links_to_all(&bound, &[(a, E), (a, N)]), Vec::<u64>::new(), "N has none yet: minted, in either order");
        assert_eq!(links_to_all(&bound, &[(a, N), (a, E)]), Vec::<u64>::new());
        bound.insert((a, N), 8);
        assert_eq!(links_to_all(&bound, &[(a, E), (a, N)]), vec![8, 9]);
        assert_eq!(links_to_all(&bound, &[]), Vec::<u64>::new(), "no listed device: minted");
    }

    /// Orch's ruling 3 (7808337845; 7808489675): an own device's rows on a live link bound to
    /// that own device go without postage, as a contact's do; chunks to the own account tag too.
    #[test]
    fn an_own_devices_rows_go_without_postage_on_its_bound_link() {
        let own = [9u8; 32];
        let mut bound: BTreeMap<u64, DevKey> = BTreeMap::new();
        let lost: HashMap<u64, (DevKey, u64)> = HashMap::new();
        bound.insert(4, (own, N));
        assert_eq!(direct_links_for(&bound, &lost, &own, Some(N), &[N], 1_000), vec![4]);
        assert_eq!(direct_links_for(&bound, &lost, &own, None, &[N], 1_000), vec![4]);
        assert_eq!(direct_links_for(&bound, &lost, &own, Some(E), &[N, E], 1_000), Vec::<u64>::new());
    }

    /// A row sent without postage is stamped when one of its links is lost for good (its device
    /// then needs the stamped copy) or after `STAMP_LATER_MS`; not while a lost link waits.
    #[test]
    fn a_row_on_several_links_is_stamped_when_one_is_lost_for_good() {
        let a = [1u8; 32];
        let mut bound: BTreeMap<u64, DevKey> = BTreeMap::new();
        let mut lost: HashMap<u64, (DevKey, u64)> = HashMap::new();
        bound.insert(7, (a, E));
        bound.insert(8, (a, N));
        assert!(!direct_row_due(&[7, 8], 1_000, &bound, &lost, 2_000));
        assert!(direct_row_due(&[7, 8], 1_000, &bound, &lost, 1_000 + STAMP_LATER_MS));
        bound.remove(&8);
        lost.insert(8, ((a, N), 2_000));
        assert!(!direct_row_due(&[7, 8], 1_000, &bound, &lost, 2_000 + REBIND_MS - 1), "waits for N's replacement");
        assert!(direct_row_due(&[7, 8], 1_000, &bound, &lost, 2_000 + REBIND_MS));
    }
}

#[cfg(test)]
mod relay_hint_tests {
    use super::{apply_relay_hint, decode_relay_hint, encode_relay_hint, RelayHints, RELAY_HINT_MS};

    /// The tier-5 hint (spec §15.15 decision 7): set by a relayed link for 7 days, cleared by a
    /// direct one, dropped when it lapses, and kept across a restart as 56-byte rows.
    #[test]
    fn a_relayed_link_sets_the_hint_a_direct_one_clears_it_and_it_lapses() {
        let a = ([1u8; 32], [1u8; 16]);
        let b = ([2u8; 32], [2u8; 16]);
        let mut h = RelayHints::new();
        // a direct link to an unhinted device changes nothing and writes nothing
        assert_eq!(apply_relay_hint(&mut h, a, false, 1_000), (false, false));
        // a relayed link sets it
        assert_eq!(apply_relay_hint(&mut h, a, true, 1_000), (true, true));
        assert_eq!(h.get(&a), Some(&(1_000 + RELAY_HINT_MS)));
        // a second relayed link renews it without changing the hinted set
        assert_eq!(apply_relay_hint(&mut h, a, true, 2_000), (false, true));
        assert_eq!(h.get(&a), Some(&(2_000 + RELAY_HINT_MS)));
        assert_eq!(apply_relay_hint(&mut h, b, true, 3_000), (true, true));
        // round trip through the stored form; a partial row is ignored
        let mut v = encode_relay_hint(&h);
        assert_eq!(v.len(), 2 * 56);
        assert_eq!(decode_relay_hint(&v), h);
        v.extend_from_slice(&[9; 20]);
        assert_eq!(decode_relay_hint(&v), h);
        assert!(decode_relay_hint(&[]).is_empty());
        // a direct link clears it
        assert_eq!(apply_relay_hint(&mut h, b, false, 4_000), (true, true));
        assert!(!h.contains_key(&b));
        // after 7 days it lapses: the next report drops it
        assert_eq!(apply_relay_hint(&mut h, b, false, 2_000 + RELAY_HINT_MS), (true, true));
        assert!(h.is_empty());
    }
}

#[cfg(test)]
mod join_tag_tests {
    use super::{listened_joins, REPLY_TAG_AFTER_JOIN_MS};
    use hp_crypto::test_rng::TestRng;
    use hp_store::sql::params;
    use hp_store::Store;

    /// A done join keeps listening on its reply tag until the inviter's manifest and prekey have
    /// both arrived, for at most `REPLY_TAG_AFTER_JOIN_MS` (spec §15.14 fix 4).
    #[test]
    fn a_done_join_keeps_its_reply_tag_until_the_inviters_manifest_and_prekey_arrive() {
        let dir = std::env::temp_dir().join(format!("hp-node-join-tags-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::create_plain_for_test(&dir, &mut TestRng::seeded(1)).unwrap();
        let c = store.conn();
        let now: u64 = 10 * 86_400_000;
        let join = |acc: u8, state: i64, created: u64| {
            c.execute(
                "INSERT INTO joining (inviter_account, link_sealed, reply_tag, state, bundle, created_ms) VALUES (?1, ?2, ?3, ?4, NULL, ?5)",
                params![&[acc; 32][..], &[acc][..], &[acc; 8][..], state, created as i64],
            )
            .unwrap();
        };
        let manifest = |acc: u8| {
            c.execute("INSERT INTO manifest (account_id, version, bytes, hash, received_ms) VALUES (?1, 1, x'00', ?2, 0)", params![&[acc; 32][..], &[0u8; 32][..]]).unwrap();
        };
        let prekey = |acc: u8| {
            c.execute("INSERT INTO prekey (account_id, device_id, spk_id, created_s, record) VALUES (?1, ?2, 1, 0, x'00')", params![&[acc; 32][..], &[acc; 16][..]]).unwrap();
        };
        let tags = || -> Vec<u8> {
            let mut v: Vec<u8> = listened_joins(c, now).unwrap().into_iter().map(|(_, rt, _)| rt[0]).collect();
            v.sort_unstable();
            v
        };
        join(1, 2, now - 1000); // under way
        join(2, 4, now - 1000); // done, nothing of the inviter yet
        join(3, 4, now - 1000); // done, manifest only
        join(4, 4, now - 1000); // done, manifest and prekey
        join(5, 4, now - REPLY_TAG_AFTER_JOIN_MS - 1); // done, too long ago
        manifest(3);
        manifest(4);
        prekey(4);
        assert_eq!(tags(), vec![1, 2, 3]);
        // the prekey arrives: the reply tag goes
        prekey(3);
        assert_eq!(tags(), vec![1, 2]);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod revoked_device_tests {
    use super::{forget_removed, known_devices};
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
    use hp_identity::manifest::{decide, ManifestDecision};
    use hp_session::store as sstore;
    use hp_session::{Device, Event as SEv, Known};
    use hp_store::sql::params;
    use hp_store::Store;
    use hp_wire::manifest::{DeviceEntry, Manifest};
    use hp_wire::session::{ctype, ContentObject};

    const A: [u8; 32] = [0xA; 32];
    const B: [u8; 32] = [0xB; 32];
    const BD: [u8; 16] = [2; 16];
    const X: [u8; 16] = [9; 16];

    fn keys(i: u8) -> (XWingSecretKey, XwhSecretKey) {
        (XWingSecretKey::from_seed(SecretBytes::from_array([i.wrapping_mul(3).wrapping_add(1); 32])), XwhSecretKey::from_seed(SecretBytes::from_array([i.wrapping_mul(5).wrapping_add(2); 32])))
    }

    fn dev(i: u8, account: [u8; 32]) -> Device {
        let (dik, spk) = keys(i);
        Device::new(account, [i; 16], dik, 1, spk)
    }

    fn known(d: &Device) -> Known {
        let (spk_id, spk_pub) = d.spk_public();
        Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
    }

    fn manifest(version: u64, devs: &[&Device], revoked: Vec<[u8; 16]>) -> (Manifest, Vec<u8>) {
        let devices = devs.iter().map(|d| DeviceEntry { device_id: d.device_id, dsk_pub: Box::new([0; hp_wire::consts::HYBRID_PUBLIC_KEY_LEN]), dik_pub: Box::new(*d.dik_public().as_bytes()), added_at: 1 }).collect();
        let m = Manifest { account_id: B, aik_pub: Box::new([0; hp_wire::consts::AIK_PUBLIC_KEY_LEN]), version, devices, revoked, sig_aik: Box::new([0; hp_wire::consts::AIK_SIGNATURE_LEN]) };
        let b = m.encode().unwrap();
        (m, b)
    }

    /// The devices one message to B is encrypted for.
    fn recipients(a: &mut Device, rng: &mut TestRng) -> Vec<[u8; 16]> {
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: 5, parents: vec![], payload: b"hi".to_vec() };
        let ev = a.send_content(&B, &c, 10, rng).unwrap();
        let mut v: Vec<[u8; 16]> = ev.iter().filter_map(|e| if let SEv::Emit { to: Some(d), .. } = e { Some(d.device) } else { None }).collect();
        assert!(!ev.iter().any(|e| matches!(e, SEv::NoSession { to } if to.device == X)), "no session is even looked for with X");
        v.sort_unstable();
        v
    }

    /// Stand-in's change 2 (M5a §3.2): a contact's newer manifest drops device X. A forgets X's
    /// sessions, so nothing is encrypted to X, and X does not come back from a left-over session,
    /// also after A restarts from its store.
    #[test]
    fn a_device_a_contact_revoked_gets_nothing_also_after_a_restart() {
        let dir = std::env::temp_dir().join(format!("hp-node-revoked-dev-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut rng = TestRng::seeded(7);
        let mut store = Store::create_plain_for_test(&dir, &mut rng).unwrap();
        let (mut a, bd, x) = (dev(1, A), dev(2, B), dev(9, B));
        store
            .conn()
            .execute("INSERT INTO contact (account_id, display_name, name_skeleton, provisional, added_ms) VALUES (?1, 'b', 'b', 0, 0)", params![&B[..]])
            .unwrap();
        let (m1, b1) = manifest(1, &[&bd, &x], vec![]);
        store.conn().execute("INSERT INTO manifest (account_id, version, bytes, hash, received_ms) VALUES (?1, 1, ?2, ?3, 0)", params![&B[..], &b1, &[0u8; 32][..]]).unwrap();
        // A has sessions with both of B's devices
        for d in [&bd, &x] {
            a.setup(&known(d), None, 0, &mut rng).unwrap();
        }
        a.known = known_devices(&store, &A, &a);
        assert_eq!(recipients(&mut a, &mut rng), vec![BD, X]);

        // B's manifest 2 revokes X
        let (m2, b2) = manifest(2, &[&bd], vec![X]);
        let d = decide(Some((&m1, &b1)), &m2, &b2).unwrap();
        assert!(matches!(&d, ManifestDecision::Store { removed } if removed == &vec![X]));
        store.conn().execute("UPDATE manifest SET version = 2, bytes = ?2 WHERE account_id = ?1", params![&B[..], &b2]).unwrap();
        let ManifestDecision::Store { removed } = &d else { panic!("{d:?}") };
        forget_removed(&mut a, &B, removed);
        a.known = known_devices(&store, &A, &a);
        assert!(!a.sessions.iter().any(|s| s.peer_device == X), "X's sessions are deleted, not retired");
        assert_eq!(recipients(&mut a, &mut rng), vec![BD]);

        // restart: the committed state holds no session with X
        sstore::commit_rows(&mut store, &mut a, &[], 20, &mut rng, |_| Ok(())).unwrap();
        drop(a);
        let (dik, spk) = keys(1);
        let mut a = sstore::load(&store, dik, 1, spk).unwrap().unwrap();
        a.known = known_devices(&store, &A, &a);
        assert!(!a.sessions.iter().any(|s| s.peer_device == X));
        assert!(!a.known.iter().any(|k| k.device_id == X));
        assert_eq!(recipients(&mut a, &mut rng), vec![BD]);
        let rows: i64 = store.conn().query_row("SELECT count(*) FROM session WHERE peer_device_id = ?1", params![&X[..]], |r| r.get(0)).unwrap();
        assert_eq!(rows, 0);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The provisional-contact rule still holds: a provisional contact's session device is sent
    /// to, and stops being once the contact is no longer provisional and its manifest leaves the
    /// device out.
    #[test]
    fn only_a_provisional_contact_is_known_from_its_session() {
        let dir = std::env::temp_dir().join(format!("hp-node-prov-known-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut rng = TestRng::seeded(8);
        let store = Store::create_plain_for_test(&dir, &mut rng).unwrap();
        let (mut a, bd) = (dev(1, A), dev(2, B));
        a.setup(&known(&bd), None, 0, &mut rng).unwrap();
        store
            .conn()
            .execute("INSERT INTO contact (account_id, display_name, name_skeleton, provisional, added_ms) VALUES (?1, 'b', 'b', 1, 0)", params![&B[..]])
            .unwrap();
        assert!(known_devices(&store, &A, &a).iter().any(|k| k.account == B && k.device_id == BD));
        store.conn().execute("UPDATE contact SET provisional = 0 WHERE account_id = ?1", params![&B[..]]).unwrap();
        assert!(!known_devices(&store, &A, &a).iter().any(|k| k.device_id == BD), "a confirmed contact is known from its manifest only");
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
#[cfg(test)]
mod standin_probe {
    use super::known_devices;
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
    use hp_session::{Device, Event as SEv, Known};
    use hp_store::sql::params;
    use hp_store::Store;
    use hp_wire::manifest::{DeviceEntry, Manifest};
    use hp_wire::session::{ctype, ContentObject};

    fn dev(i: u8, account: [u8; 32]) -> Device {
        Device::new(account, [i; 16], XWingSecretKey::from_seed(SecretBytes::from_array([i + 1; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([i + 2; 32])))
    }

    /// Contact M lists the device id of our contact B in its own manifest. What we send to B must
    /// still be addressed to B (the expression is the one `emit_rows` uses).
    #[test]
    fn q4_a_contact_cannot_claim_another_contacts_device() {
        const A: [u8; 32] = [0xA; 32];
        const M: [u8; 32] = [0x1; 32];
        const B: [u8; 32] = [0xB; 32];
        let dir = std::env::temp_dir().join(format!("hp-node-standin-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut rng = TestRng::seeded(9);
        let store = Store::create_plain_for_test(&dir, &mut rng).unwrap();
        let (mut a, bd) = (dev(1, A), dev(2, B));
        for acc in [M, B] {
            let devices = vec![DeviceEntry { device_id: bd.device_id, dsk_pub: Box::new([0; hp_wire::consts::HYBRID_PUBLIC_KEY_LEN]), dik_pub: Box::new(*bd.dik_public().as_bytes()), added_at: 1 }];
            let b = Manifest { account_id: acc, aik_pub: Box::new([0; hp_wire::consts::AIK_PUBLIC_KEY_LEN]), version: 1, devices, revoked: vec![], sig_aik: Box::new([0; hp_wire::consts::AIK_SIGNATURE_LEN]) }.encode().unwrap();
            store.conn().execute("INSERT INTO contact (account_id, display_name, name_skeleton, provisional, added_ms) VALUES (?1, 'x', 'x', 0, 0)", params![&acc[..]]).unwrap();
            store.conn().execute("INSERT INTO manifest (account_id, version, bytes, hash, received_ms) VALUES (?1, 1, ?2, ?3, 0)", params![&acc[..], &b, &[0u8; 32][..]]).unwrap();
        }
        let (spk_id, spk_pub) = bd.spk_public();
        a.setup(&Known { account: B, device_id: bd.device_id, dik_pub: bd.dik_public(), spk_id, spk_pub }, None, 0, &mut rng).unwrap();
        a.known = known_devices(&store, &A, &a);
        println!("PROBE known: {:?}", a.known.iter().map(|k| (k.account[0], k.device_id[0])).collect::<Vec<_>>());
        let evs = a.send_content(&B, &ContentObject { ctype: ctype::TEXT, sent_ms: 5, parents: vec![], payload: b"hi".to_vec() }, 10, &mut rng).unwrap();
        for e in &evs {
            if let SEv::Emit { to, .. } = e {
                // the expression `emit_rows` uses
                let to_acc = to.map_or(B, |t| t.account);
                assert_eq!(to_acc, B, "an envelope for B is addressed to contact M");
            }
        }
        assert!(!evs.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod anchor_tag_tests {
    use super::anchor_tags;
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::{tag, SecretBytes, TagKind};
    use hp_route::router::tag_positions;
    use hp_route::{Input, MailboxDuty, RouteParams, Router, TagSource};
    use hp_wire::consts::MAILBOX_QUOTA_PER_OWNER;

    const T0: u64 = 1_800_000_000_000;

    /// M5a §5.4, V10 (orch's ruling, §6.4): a device serving an owner never gives the internet
    /// node that owner's mailbox tags to register at its anchors (so no anchor announces `IH_tag`
    /// or `IH_held` for them), while its interest filter on links has them.
    #[test]
    fn a_mailbox_registers_only_its_own_tags_at_its_anchors() {
        let mut rng = TestRng::seeded(3);
        let mut r = Router::new(RouteParams::production(), T0);
        let mbox_key = SecretBytes::from_array([0x55; 32]);
        let duty = MailboxDuty { owner: [0x0A; 32], quota: MAILBOX_QUOTA_PER_OWNER, owner_tag_key: SecretBytes::from_array([5; 32]), prev_tag_keys: vec![], mbox_key: SecretBytes::from_array([0x55; 32]), owner_devices: vec![[5; 16]], serving: true };
        r.step(Input::SetSources { own: TagSource { tag_key: SecretBytes::from_array([7; 32]), device_id: [7; 16] }, duties: vec![duty] }, T0, &mut rng);
        let e = T0 / 86_400_000;
        // orch Q-6d-1: the filter has the current epoch's mailbox tag and the next three's
        let mbox: Vec<[u8; 8]> = (0..4).map(|k| tag(&mbox_key, TagKind::Mailbox, e + k)).collect();
        let anchors = anchor_tags(&r);
        assert!(anchors.contains(&tag(&SecretBytes::from_array([7; 32]), TagKind::Device(&[7; 16]), e)), "its own tags are registered");
        assert!((e - 30..=e + 3).all(|k| !anchors.contains(&tag(&mbox_key, TagKind::Mailbox, k))), "no mailbox tag of the owner goes to the anchors");
        assert!(mbox.iter().all(|t| r.interest().contains(&tag_positions(t, T0))), "the link interest filter has them");
    }
}

#[cfg(test)]
mod upkeep_tests {
    use super::{drop_queued, run_upkeep, set_held_prekeys};
    use hp_session::store::OutRow;
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::{SecretBytes, XWingSecretKey};
    use hp_identity::account::{self, InviteOptions};
    use hp_identity::Account;
    use hp_platform::{InMemoryVault, NoAuth};
    use hp_session::Device;
    use hp_store::sql::params;
    use hp_wire::InviteKind;

    const DAY: u64 = 86_400_000;
    const T0: u64 = 1_800_000_000_000;

    /// The app runs the upkeep (Stand-in, issue #1): after 8 days the own prekey rotates and its
    /// record goes to the final contacts only, the session layer keeps the previous prekey, the
    /// single-use invite expires and the provisional contact goes with its sessions. A second run
    /// does nothing.
    #[test]
    fn the_upkeep_rotates_the_prekey_expires_invites_and_drops_provisional_contacts() {
        let dir = std::env::temp_dir().join(format!("hp-node-upkeep-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut rng = TestRng::seeded(9);
        let mut vault = InMemoryVault::new(&mut rng);
        let (mut store, acc) = Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, "A").unwrap();
        let spk = account::own_spk_secret(&store, 1).unwrap().unwrap();
        let mut dev = Device::new(acc.account_id, acc.device.device_id, XWingSecretKey::from_seed(SecretBytes::from_array(*acc.device.dik.expose_seed())), 1, spk);
        set_held_prekeys(&store, &mut dev);
        let (fin, prov) = ([0xB; 32], [0xC; 32]);
        store.conn().execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'B', 'b', 0)", params![&fin[..]]).unwrap();
        store
            .conn()
            .execute("INSERT INTO contact (account_id, display_name, name_skeleton, provisional, provisional_until_ms, added_ms) VALUES (?1, 'C', 'c', 1, ?2, 0)", params![&prov[..], (T0 + 7 * DAY) as i64])
            .unwrap();
        let (inv, _) = account::create_invite(&mut store, &acc, InviteKind::SingleUse, InviteOptions::default(), T0, &mut rng).unwrap();

        let u = run_upkeep(&mut store, &acc, &mut dev, T0 + DAY, &mut rng);
        assert!(u.prekey.is_none() && !u.invites_changed && u.dropped.is_empty(), "nothing is due after a day");

        let now = T0 + 8 * DAY;
        let u = run_upkeep(&mut store, &acc, &mut dev, now, &mut rng);
        let (rec, to) = u.prekey.expect("the prekey rotated");
        assert_eq!(hp_wire::PrekeyRecord::decode(&rec).unwrap().spk_id, 2);
        assert_eq!(to, vec![fin], "the record goes to final contacts");
        assert_eq!(dev.spk_public().0, 2, "the session layer uses the new prekey");
        assert!(account::own_spk_secret(&store, 1).unwrap().is_some(), "the previous one is in its grace");
        assert!(u.invites_changed);
        let state: i64 = store.conn().query_row("SELECT state FROM invite WHERE invite_id = ?1", [inv], |r| r.get(0)).unwrap();
        assert_eq!(state, 3, "the single-use invite expired");
        assert_eq!(u.dropped, vec![prov]);
        assert_eq!(account::contact_state(&store, &prov).unwrap(), None);
        assert_eq!(account::contact_state(&store, &fin).unwrap(), Some(false));

        // the commit that writes the record's outbox rows clears its mark (`commit_and_release`)
        store.transaction(|tx, _| Ok(account::clear_unsent(tx, Some(2), None)?)).unwrap();
        let u = run_upkeep(&mut store, &acc, &mut dev, now + 60_000, &mut rng);
        assert!(u.prekey.is_none() && !u.invites_changed && u.dropped.is_empty(), "a second run does nothing");
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A clock that once ran a year fast (reviewer, upkeep 3): the store then holds the prekey that
    /// contacts still use, the one made under the fast clock that they refused, and the current
    /// one. A setup naming the first must still open on the device, not only in the store.
    #[test]
    fn after_a_fast_clock_the_prekey_contacts_use_still_opens_setups() {
        use hp_crypto::XwhSecretKey;
        use hp_session::{Event, Known};
        let dir = std::env::temp_dir().join(format!("hp-node-upkeep-fast-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut rng = TestRng::seeded(11);
        let mut vault = InMemoryVault::new(&mut rng);
        let (mut store, acc) = Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, "A").unwrap();
        let spk = account::own_spk_secret(&store, 1).unwrap().unwrap();
        let spk1_pub = spk.public_key();
        let mut dev = Device::new(acc.account_id, acc.device.device_id, XWingSecretKey::from_seed(SecretBytes::from_array(*acc.device.dik.expose_seed())), 1, spk);
        set_held_prekeys(&store, &mut dev);
        assert!(run_upkeep(&mut store, &acc, &mut dev, T0 + 365 * DAY, &mut rng).prekey.is_some(), "the fast clock rotates");
        assert!(run_upkeep(&mut store, &acc, &mut dev, T0 + DAY, &mut rng).prekey.is_some(), "the right clock rotates again");
        assert_eq!(dev.spk_public().0, 3);
        assert!(account::own_spk_secret(&store, 1).unwrap().is_some(), "prekey 1 is in its grace");
        let mut a = Device::new([0xA; 32], [0xA; 16], XWingSecretKey::from_seed(SecretBytes::from_array([0x21; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([0x22; 32])));
        let (aid, apub) = a.spk_public();
        dev.known = vec![Known { account: a.account, device_id: a.device_id, dik_pub: a.dik_public(), spk_id: aid, spk_pub: apub }];
        let k = Known { account: acc.account_id, device_id: acc.device.device_id, dik_pub: dev.dik_public(), spk_id: 1, spk_pub: spk1_pub };
        a.known = vec![Known { account: acc.account_id, device_id: acc.device.device_id, dik_pub: dev.dik_public(), spk_id: 1, spk_pub: k.spk_pub.clone() }];
        let evs = a.setup(&k, None, 0, &mut rng).unwrap();
        let mut results = Vec::new();
        for (tag, e) in evs.iter().enumerate() {
            if let Event::Emit { envelope, .. } = e {
                for r in dev.deliver(tag as u64 + 1, envelope, 10, &mut rng) {
                    if let Event::Recv { result, .. } = r {
                        results.push(result);
                    }
                }
            }
        }
        assert_eq!(results.last(), Some(&"ok"), "a setup naming prekey 1 opens: {results:?}");
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A reusable link expires while a join through it is under way (reviewer, upkeep B3): its
    /// bundle is no longer cached, but its tag stays in the cache list with an empty bundle, so the
    /// internet node sends no `DropBundle` (which would purge the joiner's identity held on the
    /// tag) and a relay inviter keeps the tag private; at most `INVITE_LIFETIME` after the
    /// expiry the entry goes, and with it the `DropBundle`.
    #[test]
    fn an_expired_link_keeps_its_tag_without_its_bundle_while_a_join_drains() {
        use super::{invite_cache, private_invite_tags};
        let dir = std::env::temp_dir().join(format!("hp-node-drain-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut rng = TestRng::seeded(39);
        let mut vault = InMemoryVault::new(&mut rng);
        let (mut store, acc) = Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, "A").unwrap();
        let spk = account::own_spk_secret(&store, 1).unwrap().unwrap();
        let mut dev = Device::new(acc.account_id, acc.device.device_id, XWingSecretKey::from_seed(SecretBytes::from_array(*acc.device.dik.expose_seed())), 1, spk);
        set_held_prekeys(&store, &mut dev);
        let opts = InviteOptions { expiry_min: ((T0 + DAY) / 60_000) as u32, ..Default::default() };
        let (inv, _) = account::create_invite(&mut store, &acc, InviteKind::Reusable, opts, T0, &mut rng).unwrap();
        let (tag, _, lan) = account::invite_tags(&store, inv).unwrap();
        // a joiner accepted through the link, still provisional (it outlives the drain)
        store
            .conn()
            .execute(
                "INSERT INTO contact (account_id, display_name, name_skeleton, provisional, provisional_until_ms, origin_invite, added_ms) VALUES (?1, 'J', 'j', 1, ?2, ?3, ?4)",
                params![&[0xDu8; 32][..], (T0 + 30 * DAY) as i64, inv, T0 as i64],
            )
            .unwrap();
        let open = invite_cache(&store);
        assert!(open.len() == 1 && open[0].0 == tag && !open[0].1.is_empty() && open[0].2);
        assert_eq!(private_invite_tags(&store), vec![tag, lan]);

        assert!(run_upkeep(&mut store, &acc, &mut dev, T0 + DAY + 60_000, &mut rng).invites_changed, "the expiry");
        assert_eq!(invite_cache(&store), vec![(tag, Vec::new(), true)], "the tag stays, without a bundle");
        assert_eq!(private_invite_tags(&store), vec![tag], "still private; no LAN tag without a bundle");

        let life = hp_wire::consts::INVITE_LIFETIME.as_millis() as u64;
        assert!(!run_upkeep(&mut store, &acc, &mut dev, T0 + DAY + life - 60_000, &mut rng).invites_changed);
        assert_eq!(invite_cache(&store).len(), 1);
        assert!(run_upkeep(&mut store, &acc, &mut dev, T0 + DAY + life, &mut rng).invites_changed, "the end of the drain");
        assert!(invite_cache(&store).is_empty(), "the entry goes: the anchors drop the tag now");
        assert!(private_invite_tags(&store).is_empty());
        assert_eq!(account::contact_state(&store, &[0xD; 32]).unwrap(), Some(true), "the contact itself is left to its own deadline");
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Rows queued for a device that a manifest in the same batch dropped never reach the outbox
    /// (Stand-in, issue #1, upkeep point 6).
    #[test]
    fn rows_queued_for_a_dropped_device_are_dropped() {
        let row = |acc: u8, dev: Option<u8>| OutRow { to_account: Some([acc; 32]), to_device: dev.map(|d| [d; 16]), ..OutRow::bare([0; hp_wire::consts::ENVELOPE_LEN]) };
        let mut out = vec![row(0xB, Some(1)), row(0xB, Some(2)), row(0xC, Some(1)), row(0xB, None)];
        drop_queued(&mut out, &[0xB; 32], &[[1; 16]]);
        let left: Vec<(u8, Option<u8>)> = out.iter().map(|r| (r.to_account.unwrap()[0], r.to_device.map(|d| d[0]))).collect();
        assert_eq!(left, vec![(0xB, Some(2)), (0xC, Some(1)), (0xB, None)]);
    }
}

#[cfg(test)]
mod standin_probe2 {
    use super::{run_upkeep, set_held_prekeys};
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::{SecretBytes, XWingSecretKey};
    use hp_identity::{account, Account};
    use hp_platform::{InMemoryVault, NoAuth};
    use hp_session::Device;

    const DAY: u64 = 86_400_000;
    const T0: u64 = 1_800_000_000_000;

    fn own(name: &str, rng: &mut TestRng) -> (hp_store::Store, Account, Device, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!("hp-node-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut vault = InMemoryVault::new(rng);
        let (store, acc) = Account::create(&dir, &mut vault, &mut NoAuth, rng, T0, "A").unwrap();
        let spk = account::own_spk_secret(&store, 1).unwrap().unwrap();
        let mut dev = Device::new(acc.account_id, acc.device.device_id, XWingSecretKey::from_seed(SecretBytes::from_array(*acc.device.dik.expose_seed())), 1, spk);
        set_held_prekeys(&store, &mut dev);
        (store, acc, dev, dir)
    }

    /// The app stops between the rotation (committed) and the commit of what it sends: after the
    /// restart the new record must still go out.
    #[test]
    fn w2_a_new_record_goes_out_after_a_crash() {
        let mut rng = TestRng::seeded(29);
        let (mut store, acc, mut dev, dir) = own("w2", &mut rng);
        let now = T0 + 8 * DAY;
        assert!(run_upkeep(&mut store, &acc, &mut dev, now, &mut rng).prekey.is_some());
        // killed here: the envelopes were only in memory. The next start runs the upkeep again
        assert!(run_upkeep(&mut store, &acc, &mut dev, now + 60_000, &mut rng).prekey.is_some(), "no contact ever gets this record");
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The same stop after an address key set rotation (reviewer, upkeep B4): after the restart
    /// the new set still goes to every final contact, which would otherwise keep the old set and
    /// lose the account after `AKS_OLD_LISTEN`. Once the commit of its rows clears the mark, it
    /// is not sent again.
    #[test]
    fn w2_a_new_address_key_set_goes_out_after_a_crash() {
        use super::{run_rotation, BLOCK_SOURCE_CONTACT};
        use hp_store::sql::params;
        let mut rng = TestRng::seeded(31);
        let (mut store, acc, _dev, dir) = own("w2-aks", &mut rng);
        let fin = [0xB; 32];
        store.conn().execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'B', 'b', 0)", params![&fin[..]]).unwrap();
        assert!(run_rotation(&mut store, &acc, T0, &mut rng).unsent.is_none(), "nothing to send before a rotation");
        // a block asks for a rotation, which runs at once
        account::block(&mut store, &[0xD; 32], BLOCK_SOURCE_CONTACT, T0 + DAY).unwrap();
        let k = run_rotation(&mut store, &acc, T0 + DAY, &mut rng);
        let v = k.rotated.expect("the rotation runs").aks_version;
        assert_eq!(k.unsent.map(|(s, to)| (s.aks_version, to)), Some((v, vec![fin])));
        // killed here: the envelopes were only in memory. The next start checks the rotation again
        let k = run_rotation(&mut store, &acc, T0 + DAY + 60_000, &mut rng);
        assert!(k.rotated.is_none());
        assert_eq!(k.unsent.map(|(s, to)| (s.aks_version, to)), Some((v, vec![fin])), "no contact ever gets this set");
        // the commit that writes its outbox rows clears the mark
        store.transaction(|tx, _| Ok(account::clear_unsent(tx, None, Some(v))?)).unwrap();
        assert!(run_rotation(&mut store, &acc, T0 + DAY + 120_000, &mut rng).unsent.is_none(), "sent once");
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A mark never sends a stale record: after a second rotation before the first one's commit,
    /// only the newer record goes, and the late clear of the older mark leaves the newer one set.
    /// A mark naming a set that is no longer the own one (a revocation or a restore replaced it)
    /// sends nothing and is cleared.
    #[test]
    fn an_unsent_mark_never_sends_a_superseded_key() {
        let mut rng = TestRng::seeded(37);
        let (mut store, acc, mut dev, dir) = own("w2-stale", &mut rng);
        assert!(run_upkeep(&mut store, &acc, &mut dev, T0 + 8 * DAY, &mut rng).prekey_id == Some(2));
        let u = run_upkeep(&mut store, &acc, &mut dev, T0 + 16 * DAY, &mut rng);
        assert_eq!(u.prekey_id, Some(3));
        assert_eq!(hp_wire::PrekeyRecord::decode(&u.prekey.unwrap().0).unwrap().spk_id, 3);
        store.transaction(|tx, _| Ok(account::clear_unsent(tx, Some(2), None)?)).unwrap();
        assert_eq!(run_upkeep(&mut store, &acc, &mut dev, T0 + 16 * DAY + 60_000, &mut rng).prekey_id, Some(3), "prekey 3 is still unsent");
        // a mark for an older prekey (not made by a rotation now, but never sent either way)
        store.conn().execute("UPDATE rotation_unsent SET spk_id = 2", []).unwrap();
        assert!(run_upkeep(&mut store, &acc, &mut dev, T0 + 16 * DAY + 120_000, &mut rng).prekey.is_none());
        let left: Option<i64> = store.conn().query_row("SELECT spk_id FROM rotation_unsent", [], |r| r.get(0)).unwrap();
        assert_eq!(left, None, "the stale mark is cleared");
        let cur = account::own_aks(&store, &acc).unwrap().aks_version;
        store.conn().execute("UPDATE rotation_unsent SET aks_version = ?1", [cur as i64 + 1]).unwrap();
        assert!(account::unsent_aks(&mut store, &acc).unwrap().is_none());
        let left: Option<i64> = store.conn().query_row("SELECT aks_version FROM rotation_unsent", [], |r| r.get(0)).unwrap();
        assert_eq!(left, None, "the stale mark is cleared");
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod own_delivery_tests {
    use super::{address_of, apply_prekey, conv_of, known_devices, out_rows, outbound, own_copy_op, row_expiry, run_upkeep, set_held_prekeys, BTreeSet, Contact, Envelope, IdOp};
    use hp_identity::keys::DeviceKeys;
    use hp_identity::manifest::build_manifest;
    use hp_identity::prekey::create_spk;
    use hp_identity::transfer::export_state;
    use hp_store::sql::params;
    use hp_store::Store;
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
    use hp_identity::account;
    use hp_identity::Account;
    use hp_platform::{InMemoryVault, NoAuth};
    use hp_session::{Device, Event as SEv, Known};
    use hp_wire::session::{ctype, ContentObject};
    use std::collections::BTreeMap;

    const T0: u64 = 1_800_000_000_000;
    const A: [u8; 32] = [0xA; 32];
    const B: [u8; 32] = [0xB; 32];

    fn dev(i: u8, account: [u8; 32]) -> Device {
        Device::new(account, [i; 16], XWingSecretKey::from_seed(SecretBytes::from_array([i + 1; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([i + 2; 32])))
    }

    fn known(d: &Device, account: [u8; 32], i: u8) -> Known {
        let (spk_id, spk_pub) = d.spk_public();
        Known { account, device_id: [i; 16], dik_pub: d.dik_public(), spk_id, spk_pub }
    }

    /// A1 (account A) with sessions to its own other device A2 and to contact B's device B1, and
    /// the events of a send to B of a text of `len` bytes.
    fn send_to_b(len: usize) -> Vec<SEv> {
        let mut rng = TestRng::seeded(31);
        let (mut a1, a2, b1) = (dev(1, A), dev(2, A), dev(3, B));
        a1.known = vec![known(&b1, B, 3), known(&a2, A, 2)];
        for k in a1.known.clone() {
            a1.setup(&k, None, T0, &mut rng).unwrap();
        }
        a1.send_content(&B, &ContentObject { ctype: ctype::TEXT, sent_ms: T0, parents: vec![], payload: vec![b'x'; len] }, T0, &mut rng).unwrap()
    }

    /// Step 6 (Stand-in, issue #1): `address()` found tags only for contacts, so a row for an own
    /// device never left. An own other device is addressed under the account's own current
    /// address key set (its device tag, for chunks too: `out_rows`), this device never, and
    /// a contact still under its own set only.
    #[test]
    fn own_other_devices_are_addressed_under_the_own_current_set() {
        let dir = std::env::temp_dir().join(format!("hp-node-own-addr-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut rng = TestRng::seeded(32);
        let mut vault = InMemoryVault::new(&mut rng);
        let (store, acc) = Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, "A").unwrap();
        let own = acc.account_id;
        let k = SecretBytes::from_array(*account::own_aks(&store, &acc).unwrap().tag_key.expose_secret());
        let other = [0x0E; 16];
        let mut contacts = BTreeMap::new();
        let now = T0 + 5_000;
        assert_eq!(address_of(&store, &acc, &contacts, &own, Some(other), now), Some(crate::outbound::device_tag(&k, &other, now)));
        assert_eq!(address_of(&store, &acc, &contacts, &own, None, now), Some(hp_crypto::tag(&k, hp_crypto::TagKind::Account, crate::outbound::epoch_of(now))));
        assert_eq!(address_of(&store, &acc, &contacts, &own, Some(acc.device.device_id), now), None, "this device is never addressed");
        let kb = SecretBytes::from_array([7; 32]);
        contacts.insert(B, Contact { name: "B".into(), tag_key: Some(SecretBytes::from_array([7; 32])), route_tag: None, announced: true });
        assert_eq!(address_of(&store, &acc, &contacts, &B, Some(other), now), Some(crate::outbound::device_tag(&kb, &other, now)));
        assert_eq!(address_of(&store, &acc, &contacts, &[0xC; 32], Some(other), now), None, "an unknown account gets no tag");
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The rows of a short message to B: one to B1 and one to A2, each to its own account. Only
    /// B1's row names the message, so a relay carrying the copy for A2 does not mark the message
    /// as carried towards B.
    #[test]
    fn a_send_has_one_row_per_device_and_only_the_contacts_name_the_message() {
        let evs = send_to_b(10);
        let (rows, mid) = out_rows(&B, &A, &evs);
        let ratchet: Vec<_> = rows.iter().filter(|r| r.to_device.is_some()).map(|r| (r.to_account.unwrap()[0], r.to_device.unwrap()[0], r.message_id)).collect();
        assert!(ratchet.contains(&(0xB, 3, mid)), "{ratchet:?}");
        assert!(ratchet.contains(&(0xA, 2, None)), "{ratchet:?}");
        assert!(mid.is_some());
        assert!(rows.iter().all(|r| r.conv_id == Some(conv_of(&B))));
    }

    /// M5a step 8 (tests M1 and M2): a send's rows are of the usual lifetime, so `build_pending`
    /// puts the contact's mailbox tags in them, also when the commit (the rows' `created_ms`)
    /// comes a moment after the send. They carried none whenever it came a millisecond later.
    #[test]
    fn a_sends_rows_keep_the_usual_lifetime_when_committed_a_moment_later() {
        let evs = send_to_b(10);
        let (rows, _) = out_rows(&B, &A, &evs);
        assert!(!rows.is_empty());
        for r in &rows {
            assert!(row_expiry(r.expiry_ms as i64, T0).1, "committed at once");
            assert!(row_expiry(r.expiry_ms as i64, T0 + 5).1, "committed 5 ms later");
            assert_eq!(row_expiry(r.expiry_ms as i64, T0 + 5).0, T0 + 5 + outbound::LIFETIME_MS);
        }
        // a row of a shorter lifetime carries none
        assert!(!row_expiry((T0 + 3_600_000) as i64, T0).1);
    }

    /// Step 6 (Stand-in, issue #1): a long message's chunks went only to the contact's account
    /// tag, so an own device got the pointer but never the content. Now the contact's go once to
    /// its account tag, and the own device's, sealed for it alone, to its device tag (on the own
    /// account tag the router kept them as this device's mail). No envelope is in two rows, so no
    /// carrier sees one under two tags (orch, 7975901764); the own copy does not name the message.
    #[test]
    fn a_long_messages_chunks_go_to_the_contact_and_to_own_devices() {
        let evs = send_to_b(2_000);
        let (rows, mid) = out_rows(&B, &A, &evs);
        let is_chunk = |e: &[u8; hp_wire::consts::ENVELOPE_LEN]| matches!(Envelope::decode(e), Ok(Envelope::Chunk(_)));
        let sent = |dev: Option<[u8; 16]>| -> Vec<_> { evs.iter().filter_map(|e| if let SEv::Emit { envelope, to } = e { (is_chunk(envelope) && to.map(|t| t.device) == dev).then_some(*envelope) } else { None }).collect() };
        for (acc, device) in [(A, Some([2; 16])), (B, None)] {
            let mine: Vec<_> = rows.iter().filter(|r| is_chunk(&r.envelope) && r.to_account == Some(acc)).collect();
            assert!(mine.len() > 1, "the message goes by pointer and chunks");
            assert_eq!(mine.iter().map(|r| r.envelope).collect::<Vec<_>>(), sent(device), "every chunk once, in order, to account {:x}", acc[0]);
            assert!(mine.iter().all(|r| r.to_device == device && r.message_id == if acc == B { mid } else { None }));
        }
        let all: BTreeSet<_> = rows.iter().map(|r| r.envelope).collect();
        assert_eq!(all.len(), rows.len(), "no envelope goes under two tags");
    }

    /// A chunk that names an own device has one row, under that device's tag. One for every
    /// device of the peer has one row, under the peer's account tag. None is ever under the own
    /// account tag, also in the own conversation, where the peer is the own account.
    #[test]
    fn a_chunk_has_one_row_and_none_is_under_the_own_account_tag() {
        let emit = |to: Option<([u8; 32], u8)>| SEv::Emit { envelope: [0xEE; hp_wire::consts::ENVELOPE_LEN], to: to.map(|(account, i)| hp_session::To { account, device: [i; 16] }) };
        let to = |peer: &[u8; 32], v: &[SEv]| -> Vec<([u8; 32], Option<[u8; 16]>)> { out_rows(peer, &A, v).0.iter().map(|r| (r.to_account.unwrap(), r.to_device)).collect() };
        let evs = [emit(None), emit(Some((A, 2))), emit(Some((A, 4)))];
        assert_eq!(to(&B, &evs), vec![(B, None), (A, Some([2; 16])), (A, Some([4; 16]))]);
        assert_eq!(to(&A, &evs), vec![(A, Some([2; 16])), (A, Some([4; 16]))], "the own conversation");
    }

    /// Chunks go only to accounts that got a pointer: with no own other device in the fan-out,
    /// none goes to the own account.
    #[test]
    fn no_chunk_goes_to_the_own_account_without_an_own_device_in_the_send() {
        let mut rng = TestRng::seeded(33);
        let (mut a1, b1) = (dev(1, A), dev(3, B));
        a1.known = vec![known(&b1, B, 3)];
        a1.setup(&a1.known[0].clone(), None, T0, &mut rng).unwrap();
        let evs = a1.send_content(&B, &ContentObject { ctype: ctype::TEXT, sent_ms: T0, parents: vec![], payload: vec![b'x'; 2_000] }, T0, &mut rng).unwrap();
        let (rows, _) = out_rows(&B, &A, &evs);
        assert!(rows.iter().any(|r| r.to_device.is_none()));
        assert!(rows.iter().all(|r| r.to_account == Some(B)));
    }

    /// M1b §3.7 rule 5: a message that goes in a new session after a long silence takes the setup
    /// with it. The setup's fragments go to the device it is for, each with its own routing ack
    /// secret, and do not name the message: a relay carrying one, or its routing ack, is no copy of
    /// the message on its way. Sent again later (rule 4) they do not name it either.
    #[test]
    fn a_new_sessions_setup_goes_with_the_message_but_does_not_name_it() {
        let mut rng = TestRng::seeded(34);
        let (mut a1, a2, b1) = (dev(1, A), dev(2, A), dev(3, B));
        a1.known = vec![known(&b1, B, 3), known(&a2, A, 2)];
        for k in a1.known.clone() {
            a1.setup(&k, None, T0, &mut rng).unwrap();
        }
        let mut say = |a1: &mut Device, k: u64, now: u64| {
            let c = ContentObject { ctype: ctype::TEXT, sent_ms: T0, parents: vec![], payload: format!("message {k}").into_bytes() };
            out_rows(&B, &A, &a1.send_content(&B, &c, now, &mut rng).unwrap())
        };
        let is_setup = |r: &hp_session::store::OutRow| r.envelope[1] == 3;
        // the copies of an unanswered session's setup (rule 4) have no ack secret, a new one's has
        let (k, (rows, mid)) = (0..2_100).map(|k| (k, say(&mut a1, k, T0))).find(|(_, (rows, _))| rows.iter().any(|r| is_setup(r) && r.ack_secret.is_some())).expect("a new session");
        assert!(k > 1_900, "{k}");
        for (acc, d) in [(A, 2), (B, 3)] {
            let of: Vec<_> = rows.iter().filter(|r| r.to_account == Some(acc) && r.to_device == Some([d; 16])).collect();
            let (setup, text): (Vec<_>, Vec<_>) = of.into_iter().partition(|r| is_setup(r));
            assert!(setup.len() > 1 && text.len() == 1);
            assert!(setup.iter().all(|r| r.kind == 1 && r.ack_secret.is_some() && r.message_id.is_none()));
            assert_eq!((text[0].kind, text[0].message_id), (0, if acc == B { mid } else { None }));
        }
        assert_eq!(rows.iter().map(|r| r.ack_secret).collect::<std::collections::BTreeSet<_>>().len(), rows.len(), "every row its own");
        let (again, mid) = say(&mut a1, k + 1, T0 + 600_000);
        assert!(again.iter().filter(|r| is_setup(r)).count() > 1);
        assert!(again.iter().all(|r| r.message_id.is_none() || (!is_setup(r) && r.message_id == mid)));
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("hp-node-own-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    fn device_of(store: &Store, a: &Account) -> Device {
        let spk = account::own_spk_secret(store, 1).unwrap().unwrap();
        Device::new(a.account_id, a.device.device_id, XWingSecretKey::from_seed(SecretBytes::from_array(*a.device.dik.expose_seed())), 1, spk)
    }

    fn spk_of(store: &Store, acc: &[u8; 32], device: &[u8; 16]) -> Option<u32> {
        store.conn().query_row("SELECT spk_id FROM prekey WHERE account_id = ?1 AND device_id = ?2", params![&acc[..], &device[..]], |r| r.get(0)).ok()
    }

    /// Step 6 groundwork (the upkeep's "not done": own devices did not get the new prekey
    /// record). E rotates its signed prekey in the upkeep and sends the record to its contact B;
    /// the fan-out's copy for E's own other device N (`self_sync`) goes by pointer and chunks
    /// under N's device tag, and N stores E's new record, checked against the own manifest. A
    /// record naming N itself, and anything from a contact, is not taken this way.
    #[test]
    fn a_rotated_prekey_record_reaches_the_own_other_device() {
        const DAY: u64 = 86_400_000;
        let (dir_e, dir_n) = (tmp("pk-e"), tmp("pk-n"));
        let mut rng = TestRng::seeded(34);
        let mut vault = InMemoryVault::new(&mut rng);
        let (mut store_e, e) = Account::create(&dir_e, &mut vault, &mut NoAuth, &mut rng, T0, "E").unwrap();
        let own = e.account_id;
        // N is linked to E's account (M5a §2.5)
        let keys = e.aik(&store_e, &mut vault, &mut NoAuth).unwrap();
        let root = e.root_seed(&store_e, &mut vault, &mut NoAuth).unwrap();
        let n_keys = || DeviceKeys::generate(&mut TestRng::seeded(35), &[]);
        let nk = n_keys();
        let (n_rec, n_seed) = create_spk(&nk.dsk, nk.device_id, 1, T0 / 1000, &mut rng).unwrap();
        let (cur, _) = account::load_manifest(&store_e, &own).unwrap().unwrap();
        let n_entry = Account { account_id: own, aik_pub: keys.aik_pub.clone(), device: nk, display_name: String::new() }.device_entry(2);
        let manifest = build_manifest(&keys.aik, vec![e.device_entry(1), n_entry], vec![], cur.version, 1, &mut rng).unwrap();
        let items = export_state(&store_e, &e, &root, &manifest, &n_rec).unwrap();
        let mut vault_n = InMemoryVault::new(&mut rng);
        let (mut store_n, n) = Account::create_from_link(&dir_n, &mut vault_n, &mut NoAuth, &mut rng, T0, n_keys(), &n_rec, &n_seed, items).unwrap();
        assert_eq!(spk_of(&store_n, &own, &e.device.device_id), Some(1));

        let mut dev_e = device_of(&store_e, &e);
        set_held_prekeys(&store_e, &mut dev_e);
        let mut dev_n = device_of(&store_n, &n);
        dev_n.known = known_devices(&store_n, &own, &dev_n);
        let b1 = dev(3, B);
        store_e.conn().execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'B', 'b', 0)", params![&B[..]]).unwrap();
        let (spk_id, spk_pub) = dev_n.spk_public();
        let to_n = Known { account: own, device_id: n.device.device_id, dik_pub: dev_n.dik_public(), spk_id, spk_pub };
        dev_e.known = vec![known(&b1, B, 3), to_n.clone()];
        let mut tag = 0u64;
        for ev in dev_e.setup(&to_n, None, T0, &mut rng).unwrap() {
            if let SEv::Emit { envelope, .. } = ev {
                tag += 1;
                dev_n.deliver(tag, &envelope, T0, &mut rng);
            }
        }

        let now = T0 + 8 * DAY;
        let u = run_upkeep(&mut store_e, &e, &mut dev_e, now, &mut rng);
        let (rec, to) = u.prekey.expect("the prekey rotated");
        assert_eq!(to, vec![B]);
        // as `Live::upkeep` sends it (`send_obj`)
        let evs = dev_e.send_content(&B, &ContentObject { ctype: ctype::PREKEY, sent_ms: now, parents: vec![], payload: rec }, now, &mut rng).unwrap();
        let (rows, _) = out_rows(&B, &own, &evs);
        let mut got = Vec::new();
        for r in rows.iter().filter(|r| r.to_account == Some(own)) {
            assert_eq!(r.to_device, Some(n.device.device_id), "the pointer and every chunk under N's own tag");
            tag += 1;
            got.extend(dev_n.deliver(tag, &r.envelope, now, &mut rng));
        }
        let mut applied = 0;
        for ev in got {
            let SEv::Msg { conv, id, content, .. } = ev else { continue };
            assert_eq!(conv, B, "the copy is in B's conversation");
            let sender = dev_n.graphs.get(&conv).and_then(|g| g.nodes.get(&id)).map(|x| x.sender_account).unwrap();
            let obj = ContentObject::decode(&content).unwrap();
            if let Some(IdOp::Control(peer, ctype::PREKEY, bytes, _)) = own_copy_op(&own, &sender, &obj) {
                apply_prekey(&mut store_n, &n, &peer, &bytes, now, &mut rng);
                applied += 1;
            }
        }
        assert_eq!(applied, 1, "N took E's record from the copy");
        assert_eq!(spk_of(&store_n, &own, &e.device.device_id), Some(2), "N holds E's new prekey record");

        // a record that names N itself is not stored as an own device's record
        apply_prekey(&mut store_n, &n, &own, &n_rec, now, &mut rng);
        assert_eq!(spk_of(&store_n, &own, &n.device.device_id), None);
        // a contact's content and an own copy of anything else are no own prekey records
        let pk = ContentObject { ctype: ctype::PREKEY, sent_ms: now, parents: vec![], payload: n_rec.clone() };
        assert!(own_copy_op(&own, &B, &pk).is_none());
        assert!(own_copy_op(&own, &own, &ContentObject { ctype: ctype::MANIFEST, sent_ms: now, parents: vec![], payload: n_rec.clone() }).is_none());
        drop((store_e, store_n));
        let _ = std::fs::remove_dir_all(&dir_e);
        let _ = std::fs::remove_dir_all(&dir_n);
    }
}

#[cfg(test)]
mod aks_sender_tests {
    use super::{control_op, IdOp};
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
    use hp_identity::account::{self, AksOutcome};
    use hp_identity::aks;
    use hp_identity::Account;
    use hp_platform::{InMemoryVault, NoAuth};
    use hp_session::{Device, Event as SEv, Known, NoTrace};
    use hp_store::sql::params;
    use hp_store::Store;
    use hp_wire::consts::ADDRESS_KEY_SET_LEN;
    use hp_wire::manifest::{DeviceEntry, Manifest};
    use hp_wire::session::{ctype, ContentObject, DeviceMessage, DmBody, Envelope};
    use hp_wire::AddressKeySet;

    const T0: u64 = 1_800_000_000_000;
    const B: [u8; 32] = [0xB; 32];
    const B1: [u8; 16] = [3; 16];

    fn dev(i: u8, account: [u8; 32]) -> Device {
        Device::new(account, [i; 16], XWingSecretKey::from_seed(SecretBytes::from_array([i + 1; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([i + 2; 32])))
    }

    fn known(d: &Device) -> Known {
        let (spk_id, spk_pub) = d.spk_public();
        Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
    }

    fn tmp(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("hp-node-aks-sender-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    /// Contact A's store, holding B's manifest version 1 (device B1) and no set of B's yet; A's
    /// device `a1` and B's device `b1` with a session from B1 to A1.
    fn setup(name: &str, rng: &mut TestRng) -> (std::path::PathBuf, Store, Device, Device) {
        let dir = tmp(name);
        let mut vault = InMemoryVault::new(rng);
        let (store, acc) = Account::create(&dir, &mut vault, &mut NoAuth, rng, T0, "A").unwrap();
        let devices = vec![DeviceEntry { device_id: B1, dsk_pub: Box::new([0; hp_wire::consts::HYBRID_PUBLIC_KEY_LEN]), dik_pub: Box::new([0; hp_wire::consts::XWING_PUBLIC_KEY_LEN]), added_at: 1 }];
        let m = Manifest { account_id: B, aik_pub: Box::new([0; hp_wire::consts::AIK_PUBLIC_KEY_LEN]), version: 1, devices, revoked: vec![], sig_aik: Box::new([0; hp_wire::consts::AIK_SIGNATURE_LEN]) }.encode().unwrap();
        store.conn().execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'B', 'b', 0)", params![&B[..]]).unwrap();
        store.conn().execute("INSERT INTO manifest (account_id, version, bytes, hash, received_ms) VALUES (?1, 1, ?2, ?3, 0)", params![&B[..], &m, &[0u8; 32][..]]).unwrap();
        let (mut a1, mut b1) = (dev(1, acc.account_id), dev(3, B));
        a1.known = vec![known(&b1)];
        b1.known = vec![known(&a1)];
        let mut tag = 0;
        for ev in b1.setup(&known(&a1), None, T0, rng).unwrap() {
            if let SEv::Emit { envelope, .. } = ev {
                tag += 1;
                a1.deliver(tag, &envelope, T0, rng);
            }
        }
        (dir, store, a1, b1)
    }

    /// B's set naming manifest version 2, which A does not hold yet: it waits, and only with a
    /// known sending device.
    fn waiting_set(rng: &mut TestRng) -> (ContentObject, AddressKeySet) {
        let set = aks::generate(7, 2, 1, true, 0, rng).set;
        let payload = set.encode().unwrap();
        assert_eq!(payload.len(), ADDRESS_KEY_SET_LEN);
        (ContentObject { ctype: ctype::ADDRESS_KEY_SET, sent_ms: T0, parents: vec![], payload: payload.to_vec() }, set)
    }

    /// What A's engine does with B's events: the identity op of each address key set, taken.
    fn apply(store: &mut Store, a1: &Device, evs: Vec<SEv>, rng: &mut TestRng) -> Vec<(AksOutcome, Option<[u8; 16]>)> {
        let mut out = Vec::new();
        for ev in evs {
            let SEv::Msg { conv, id, content, from_peer, .. } = ev else { continue };
            let obj = ContentObject::decode(&content).unwrap();
            let sender_dev = a1.graphs.get(&conv).and_then(|g| g.nodes.get(&id)).map(|n| n.sender_device);
            let IdOp::Control(peer, ctype::ADDRESS_KEY_SET, bytes, from) = control_op(conv, &obj, sender_dev, from_peer) else { continue };
            let set = AddressKeySet::decode(&bytes).unwrap();
            out.push((account::accept_contact_aks(store, &peer, "B", &set, from, T0, rng).unwrap(), from));
        }
        out
    }

    fn stored_from(store: &Store) -> Vec<Option<Vec<u8>>> {
        let mut st = store.conn().prepare("SELECT from_device FROM address_key_set WHERE account_id = ?1").unwrap();
        st.query_map(params![&B[..]], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
    }

    /// Stand-in's A1 (7778249499): a 318 B set is larger than one ratchet body, so it always comes
    /// as a pointer and a chunk, and pointer content was never `direct`. Sent normally from B1, the
    /// contact's set that waits on a newer manifest was dropped; it is taken, with B1 recorded.
    #[test]
    fn a_set_sent_normally_by_pointer_is_taken_with_its_sender() {
        let mut rng = TestRng::seeded(61);
        let (dir, mut store, mut a1, mut b1) = setup("normal", &mut rng);
        let (obj, _) = waiting_set(&mut rng);
        let sent = b1.send_content(&a1.account, &obj, T0, &mut rng).unwrap();
        assert!(sent.iter().any(|e| matches!(e, SEv::Emit { to: None, .. })), "the set goes as a pointer and chunks");
        let mut got = Vec::new();
        for (i, e) in sent.iter().enumerate() {
            if let SEv::Emit { envelope, .. } = e {
                got.extend(a1.deliver(100 + i as u64, envelope, T0, &mut rng));
            }
        }
        assert_eq!(apply(&mut store, &a1, got, &mut rng), vec![(AksOutcome::Waiting, Some(B1))]);
        assert_eq!(stored_from(&store), vec![Some(B1.to_vec())]);
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The same set relayed under `orig_device` (a C6 re-send names its device by claim only): no
    /// sender, so the set that would wait is dropped.
    #[test]
    fn a_set_relayed_with_orig_device_gets_no_sender() {
        let mut rng = TestRng::seeded(62);
        let (dir, mut store, mut a1, mut b1) = setup("relayed", &mut rng);
        let (obj, _) = waiting_set(&mut rng);
        let bytes = obj.encode().unwrap();
        // the chunks and the content key of a normal send; the pointer is sent again by hand
        let sent = b1.send_content(&a1.account, &obj, T0, &mut rng).unwrap();
        let ck = sent.iter().find_map(|e| if let SEv::Key(k, v) = e { (k == "ck").then(|| <[u8; 32]>::try_from(v.as_slice()).unwrap()) } else { None }).unwrap();
        let chunks: Vec<_> = sent.iter().filter_map(|e| if let SEv::Emit { envelope, to: None } = e { Some(*envelope) } else { None }).collect();
        assert!(chunks.iter().all(|c| matches!(Envelope::decode(c), Ok(Envelope::Chunk(_)))));
        let count = chunks.len() as u16;
        let body = DmBody::Pointer { ck: hp_wire::SecretKey32::from_bytes(ck), content_hash: hp_crypto::hash(&bytes), content_len: bytes.len() as u32, count };
        let dm = DeviceMessage { conv_peer: None, orig_device: Some([0x77; 16]), forward: false, body }.encode().unwrap();
        let i = b1.sessions.iter().position(|s| s.peer_device == a1.device_id).unwrap();
        let env = b1.sessions[i].encrypt(&dm, T0, &mut rng, &mut NoTrace).unwrap();
        let mut got = Vec::new();
        for (k, c) in chunks.iter().chain([&env]).enumerate() {
            got.extend(a1.deliver(200 + k as u64, c, T0, &mut rng));
        }
        assert_eq!(apply(&mut store, &a1, got, &mut rng), vec![(AksOutcome::Dropped, None)]);
        assert!(stored_from(&store).is_empty());
        drop(store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// Two own devices of one account, linked (M5a §2.5): E with a session to N and to contact B's
/// device, both stores holding the manifest that lists E and N and each other's prekey record.
#[cfg(test)]
mod own_fixture {
    use super::{known_devices, set_held_prekeys};
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
    use hp_identity::keys::DeviceKeys;
    use hp_identity::manifest::build_manifest;
    use hp_identity::prekey::create_spk;
    use hp_identity::transfer::export_state;
    use hp_identity::{account, Account};
    use hp_platform::{InMemoryVault, NoAuth};
    use hp_session::{Device, Event as SEv, Known};
    use hp_store::sql::params;
    use hp_store::Store;

    pub(super) const T0: u64 = 1_800_000_000_000;
    pub(super) const B: [u8; 32] = [0xB; 32];
    pub(super) const BD: [u8; 16] = [3; 16];

    pub(super) struct Own {
        pub dirs: [std::path::PathBuf; 2],
        pub vault_e: InMemoryVault,
        pub vault_n: InMemoryVault,
        pub store_e: Store,
        pub e: Account,
        pub dev_e: Device,
        pub store_n: Store,
        pub n: Account,
        pub dev_n: Device,
        pub n_rec: Vec<u8>,
        pub rng: TestRng,
        pub tag: u64,
    }

    pub(super) fn device_of(store: &Store, a: &Account) -> Device {
        let spk = account::own_spk_secret(store, 1).unwrap().unwrap();
        let mut d = Device::new(a.account_id, a.device.device_id, XWingSecretKey::from_seed(SecretBytes::from_array(*a.device.dik.expose_seed())), 1, spk);
        set_held_prekeys(store, &mut d);
        d
    }

    /// Contact B's one device, as E knows it.
    pub(super) fn b_known() -> Known {
        let b = Device::new(B, BD, XWingSecretKey::from_seed(SecretBytes::from_array([4; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([5; 32])));
        let (spk_id, spk_pub) = b.spk_public();
        Known { account: B, device_id: BD, dik_pub: b.dik_public(), spk_id, spk_pub }
    }

    pub(super) fn linked(name: &str, seed: u64) -> Own {
        let dirs = ["e", "n"].map(|x| {
            let d = std::env::temp_dir().join(format!("hp-node-{name}-{x}-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            d
        });
        let mut rng = TestRng::seeded(seed);
        let mut vault_e = InMemoryVault::new(&mut rng);
        let (mut store_e, e) = Account::create(&dirs[0], &mut vault_e, &mut NoAuth, &mut rng, T0, "E").unwrap();
        let own = e.account_id;
        let keys = e.aik(&store_e, &mut vault_e, &mut NoAuth).unwrap();
        let root = e.root_seed(&store_e, &mut vault_e, &mut NoAuth).unwrap();
        let n_keys = || DeviceKeys::generate(&mut TestRng::seeded(seed + 1), &[]);
        let nk = n_keys();
        let (n_rec, n_seed) = create_spk(&nk.dsk, nk.device_id, 1, T0 / 1000, &mut rng).unwrap();
        let (cur, _) = account::load_manifest(&store_e, &own).unwrap().unwrap();
        let n_entry = Account { account_id: own, aik_pub: keys.aik_pub.clone(), device: nk, display_name: String::new() }.device_entry(2);
        let manifest = build_manifest(&keys.aik, vec![e.device_entry(1), n_entry], vec![], cur.version, 1, &mut rng).unwrap();
        let items = export_state(&store_e, &e, &root, &manifest, &n_rec).unwrap();
        let mut vault_n = InMemoryVault::new(&mut rng);
        let (store_n, n) = Account::create_from_link(&dirs[1], &mut vault_n, &mut NoAuth, &mut rng, T0, n_keys(), &n_rec, &n_seed, items).unwrap();
        account::accept_manifest(&mut store_e, &manifest, Some(&own), T0).unwrap();
        account::accept_prekey(&mut store_e, &own, &n_rec, T0).unwrap();
        store_e.conn().execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'B', 'b', 0)", params![&B[..]]).unwrap();
        let mut dev_e = device_of(&store_e, &e);
        dev_e.known = known_devices(&store_e, &own, &dev_e);
        dev_e.known.push(b_known());
        let mut dev_n = device_of(&store_n, &n);
        dev_n.known = known_devices(&store_n, &own, &dev_n);
        let mut o = Own { dirs, vault_e, vault_n, store_e, e, dev_e, store_n, n, dev_n, n_rec, rng, tag: 0 };
        for k in o.dev_e.known.clone() {
            if k.device_id == o.e.device.device_id {
                continue;
            }
            let evs = o.dev_e.setup(&k, None, T0, &mut o.rng).unwrap();
            if k.account == own {
                o.deliver_n(&evs, T0);
            }
        }
        o
    }

    impl Own {
        /// Delivers to N every envelope of `evs` addressed to N or to every reader.
        pub fn deliver_n(&mut self, evs: &[SEv], now: u64) -> Vec<SEv> {
            let (own, nd) = (self.e.account_id, self.n.device.device_id);
            let mut out = Vec::new();
            for e in evs {
                if let SEv::Emit { envelope, to } = e
                    && to.is_none_or(|t| t.account == own && t.device == nd)
                {
                    self.tag += 1;
                    out.extend(self.dev_n.deliver(self.tag, envelope, now, &mut self.rng));
                }
            }
            out
        }

        /// Delivers to E every envelope of `evs` addressed to E or to every reader.
        pub fn deliver_e(&mut self, evs: &[SEv], now: u64) -> Vec<SEv> {
            let (own, ed) = (self.e.account_id, self.e.device.device_id);
            let mut out = Vec::new();
            for e in evs {
                if let SEv::Emit { envelope, to } = e
                    && to.is_none_or(|t| t.account == own && t.device == ed)
                {
                    self.tag += 1;
                    out.extend(self.dev_e.deliver(self.tag, envelope, now, &mut self.rng));
                }
            }
            out
        }

        pub fn cleanup(self) {
            let dirs = self.dirs.clone();
            drop(self);
            for d in dirs {
                let _ = std::fs::remove_dir_all(&d);
            }
        }
    }

    /// The (account, device) of each envelope of `evs` sent to one device.
    pub(super) fn targets(evs: &[SEv]) -> Vec<([u8; 32], [u8; 16])> {
        evs.iter().filter_map(|e| if let SEv::Emit { to: Some(t), .. } = e { Some((t.account, t.device)) } else { None }).collect()
    }
}

/// M5a §4.4 (step 6b): the repair as the engine runs it, between two own devices with real
/// sessions: ops lost on the way are repaired once a link comes up, a waiting `Unblock` is rebuilt
/// naming the `Block` it undid, and a contact's `SYNC` is never heard.
#[cfg(test)]
mod repair_tests {
    use super::own_fixture::{linked, Own, B, BD, T0};
    use super::own_sync;
    use crate::repair::Repair;
    use hp_identity::account;
    use hp_identity::syncstore;
    use hp_session::{ControlPayload, Event as SEv};
    use hp_store::sql::{params, OptionalExtension};
    use hp_store::Store;
    use hp_wire::devrecord::UserText;
    use hp_wire::session::ctype;
    use hp_wire::sync::{sync_kind, OpId, SyncBody, SyncOp};

    const X: [u8; 32] = [0x58; 32];
    const NODE_E: [u8; 32] = [0x45; 32];
    const NODE_N: [u8; 32] = [0x4E; 32];

    /// The commit that writes a step's rows deletes the waiting rows that left, and releases its
    /// lists for a live link.
    fn commit(store: &mut Store, r: &mut Repair) {
        let sent = r.take_sent();
        store.transaction(|tx, _| Ok(Repair::clear(tx, &sent)?)).unwrap();
        r.committed();
        r.lists_released(true);
    }

    /// What `Live::session_events` passes to the repair.
    fn hear(r: &mut Repair, own: &[u8; 32], evs: Vec<SEv>) -> usize {
        let mut n = 0;
        for e in evs {
            if let SEv::Control { account, device, ctype: ct, payload, .. } = e
                && ct == ctype::SYNC
                && let Some((d, p)) = own_sync(own, &account, device, &payload)
            {
                r.heard(d, p);
                n += 1;
            }
        }
        n
    }

    /// The `SyncList`s among the own `SYNC`s of `got`.
    fn lists(own: &[u8; 32], got: &[SEv]) -> usize {
        got.iter()
            .filter(|e| matches!(e, SEv::Control { account, ctype: ct, payload, .. } if account == own && *ct == ctype::SYNC && matches!(SyncOp::decode(&payload.0).map(|o| o.body), Ok(SyncBody::SyncList(_)))))
            .count()
    }

    /// What the steps sent: `SYNC`s heard, lists that came as bundles, lists that came on a link,
    /// and of those, E's.
    #[derive(Default)]
    struct Got(usize, usize, usize, usize);

    /// One side's step delivered to the other: its bundles, and its sends on a live link (the
    /// test's links carry what they are given).
    fn both_ways(got: &mut Got, own: &[u8; 32], to: &mut Repair, bundles: Vec<SEv>, link: Vec<SEv>) {
        got.1 += lists(own, &bundles);
        got.2 += lists(own, &link);
        got.0 += hear(to, own, bundles) + hear(to, own, link);
    }

    /// Steps both devices, delivering what each sends, until neither sends.
    fn run_counting(o: &mut Own, re: &mut Repair, rn: &mut Repair, t: u64) -> Got {
        let own = o.e.account_id;
        let mut got = Got::default();
        for _ in 0..50 {
            let se = re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, t, &mut o.rng);
            commit(&mut o.store_e, re);
            let b = o.deliver_n(&se.evs, t);
            let l: Vec<SEv> = se.link.iter().flat_map(|(_, e)| o.deliver_n(e, t)).collect();
            got.3 += lists(&own, &l);
            both_ways(&mut got, &own, rn, b, l);
            let sn = rn.step(&mut o.store_n, &o.n, &mut o.dev_n, false, t, &mut o.rng);
            commit(&mut o.store_n, rn);
            let b = o.deliver_e(&sn.evs, t);
            let l: Vec<SEv> = sn.link.iter().flat_map(|(_, e)| o.deliver_e(e, t)).collect();
            both_ways(&mut got, &own, re, b, l);
            if se.evs.is_empty() && sn.evs.is_empty() && se.link.is_empty() && sn.link.is_empty() {
                return got;
            }
        }
        panic!("the rounds end");
    }

    /// As `run_counting`: the number of `SYNC`s that arrived.
    fn run(o: &mut Own, re: &mut Repair, rn: &mut Repair, t: u64) -> usize {
        run_counting(o, re, rn, t).0
    }

    /// B is a contact on both devices, added by E's op 1.
    fn both_know_b(o: &mut Own) {
        let ed = o.e.device.device_id;
        o.store_n.conn().execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'B', 'b', 0)", params![&B[..]]).unwrap();
        for s in [&o.store_e, &o.store_n] {
            s.conn().execute("INSERT INTO sync_clock (id, counter) VALUES (1, 1) ON CONFLICT (id) DO UPDATE SET counter = max(counter, 1)", []).unwrap();
            s.conn().execute("INSERT OR REPLACE INTO sync_lww (kind, key, counter, device_id) VALUES (?1, ?2, 1, ?3)", params![sync_kind::CONTACT_ADDED, &B[..], &ed[..]]).unwrap();
        }
    }

    fn nickname(s: &Store) -> Option<String> {
        s.conn().query_row("SELECT nickname FROM contact WHERE account_id = ?1", [&B[..]], |r| r.get(0)).optional().unwrap().flatten()
    }

    fn digest(s: &Store, own: &[u8; 32]) -> hp_wire::sync::SyncDigest {
        let hk = syncstore::hash_key(s).unwrap().unwrap();
        syncstore::digest(s, &hk, own).unwrap()
    }

    /// The row at `key`; for a `Block` or `Unblock`, the newest row of the account `key`.
    fn lww(s: &Store, kind: u8, key: &[u8]) -> Option<(OpId, Option<Vec<u8>>)> {
        s.conn()
            .query_row(
                "SELECT counter, device_id, undoes FROM sync_lww WHERE kind = ?1 AND (key = ?2 OR (kind IN (5, 6) AND substr(key, 1, 32) = ?2)) ORDER BY counter DESC, device_id DESC LIMIT 1",
                params![kind, key],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?, r.get(2)?)),
            )
            .optional()
            .unwrap()
            .map(|(c, d, u)| (OpId { counter: c as u64, device_id: d.try_into().unwrap() }, u))
    }

    fn pending(s: &Store, to: &[u8; 16]) -> usize {
        syncstore::pending_count(s.conn(), to).unwrap()
    }

    #[test]
    fn a_lost_contact_update_and_a_lost_block_converge_once_a_link_comes_up() {
        let mut o = linked("rp-lost", 71);
        let (own, ed, nd) = (o.e.account_id, o.e.device.device_id, o.n.device.device_id);
        both_know_b(&mut o);
        let (mut re, mut rn) = (Repair::new(&o.store_e, T0), Repair::new(&o.store_n, T0));
        assert!(re.has_key() && rn.has_key(), "linking gave N the hash key");
        re.made(&mut o.store_e, &o.e, SyncBody::ContactUpdate { account_id: B, nickname: UserText(b"Bee".to_vec()), verified: true }, T0 + 1, &mut o.rng);
        re.made(&mut o.store_e, &o.e, SyncBody::Block { account_id: X, blocked_ms: T0 + 2, source: 1 }, T0 + 2, &mut o.rng);
        assert_eq!((nickname(&o.store_e).as_deref(), account::blocked(&o.store_e, &X).unwrap()), (Some("Bee"), true));
        assert_eq!(pending(&o.store_e, &nd), 2);
        // both leave E with the next step, and are lost on the way
        let s = re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, T0 + 3, &mut o.rng);
        assert!(!s.evs.is_empty());
        commit(&mut o.store_e, &mut re);
        assert_eq!(pending(&o.store_e, &nd), 0, "the commit of their rows deletes the waiting rows");
        assert_ne!(digest(&o.store_e, &own), digest(&o.store_n, &own));
        // no trigger yet: nothing goes
        assert_eq!(run(&mut o, &mut re, &mut rn, T0 + 4), 0);
        assert_eq!((nickname(&o.store_n), account::blocked(&o.store_n, &X).unwrap()), (None, false));
        // a link between the two comes up (each learns the other's node, then the link)
        re.link_up(1, NODE_N, T0 + 10);
        re.own_node(nd, NODE_N, T0 + 10);
        rn.own_node(ed, NODE_E, T0 + 10);
        rn.link_up(1, NODE_E, T0 + 10);
        assert_eq!((re.wanted(), rn.wanted()), (vec![nd], vec![ed]));
        assert!(run(&mut o, &mut re, &mut rn, T0 + 10) > 0);
        assert_eq!(nickname(&o.store_n).as_deref(), Some("Bee"));
        assert!(account::blocked(&o.store_n, &X).unwrap());
        assert_eq!(digest(&o.store_e, &own), digest(&o.store_n, &own), "the two devices hold the same");
        assert_eq!(lww(&o.store_n, sync_kind::BLOCK, &X), lww(&o.store_e, sync_kind::BLOCK, &X), "the Block kept its id");
        // a second link to the same device is no new trigger
        re.link_up(2, NODE_N, T0 + 20);
        assert!(re.wanted().is_empty());
        assert_eq!(run(&mut o, &mut re, &mut rn, T0 + 20), 0);
        o.cleanup();
    }

    #[test]
    fn a_waiting_unblock_is_rebuilt_naming_the_block_it_undid() {
        let mut o = linked("rp-unblock", 72);
        let own = o.e.account_id;
        let (mut re, mut rn) = (Repair::new(&o.store_e, T0), Repair::new(&o.store_n, T0));
        re.made(&mut o.store_e, &o.e, SyncBody::Block { account_id: X, blocked_ms: T0 + 1, source: 1 }, T0 + 1, &mut o.rng);
        let (b1, _) = lww(&o.store_e, sync_kind::BLOCK, &X).unwrap();
        let body = syncstore::unblock_bodies(o.store_e.conn(), &X).unwrap().pop().unwrap();
        re.made(&mut o.store_e, &o.e, body, T0 + 2, &mut o.rng);
        let (u1, undoes) = lww(&o.store_e, sync_kind::UNBLOCK, &X).unwrap();
        assert_eq!(undoes.as_deref(), Some(&[&b1.counter.to_be_bytes()[..], &b1.device_id[..]].concat()[..]));
        assert!(!account::blocked(&o.store_e, &X).unwrap());
        // N blocks X again, and its op reaches E before E's waiting ops leave
        o.store_n.conn().execute("INSERT INTO sync_clock (id, counter) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET counter = excluded.counter", [u1.counter as i64]).unwrap();
        rn.made(&mut o.store_n, &o.n, SyncBody::Block { account_id: X, blocked_ms: T0 + 3, source: 1 }, T0 + 3, &mut o.rng);
        let (b2, _) = lww(&o.store_n, sync_kind::BLOCK, &X).unwrap();
        assert!(b2 > u1);
        let sn = rn.step(&mut o.store_n, &o.n, &mut o.dev_n, false, T0 + 4, &mut o.rng);
        commit(&mut o.store_n, &mut rn);
        let got = o.deliver_e(&sn.evs, T0 + 4);
        assert_eq!(hear(&mut re, &own, got), 1);
        // E applies N's block, then its waiting ops leave, the Unblock rebuilt from its row
        let se = re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, T0 + 5, &mut o.rng);
        commit(&mut o.store_e, &mut re);
        assert!(account::blocked(&o.store_e, &X).unwrap(), "N's newer block stands on E");
        let got = o.deliver_n(&se.evs, T0 + 5);
        assert_eq!(hear(&mut rn, &own, got), 2, "the Block (now N's) and the Unblock");
        rn.step(&mut o.store_n, &o.n, &mut o.dev_n, false, T0 + 6, &mut o.rng);
        commit(&mut o.store_n, &mut rn);
        let (id, undoes) = lww(&o.store_n, sync_kind::UNBLOCK, &X).expect("N stored E's Unblock");
        assert_eq!(id, u1, "with its original id");
        assert_eq!(undoes.as_deref(), Some(&[&b1.counter.to_be_bytes()[..], &b1.device_id[..]].concat()[..]), "naming b1, not the newer block");
        assert!(account::blocked(&o.store_n, &X).unwrap(), "an Unblock of b1 does not undo b2");
        o.cleanup();
    }

    const DAY: u64 = 86_400_000;

    /// With no live link, the daily digest goes and no list does (a list reaches a mailbox only
    /// after seven days without a link); seven days on, the lists go and the two converge.
    #[test]
    fn without_a_link_the_daily_digest_goes_and_lists_wait_seven_days() {
        let mut o = linked("rp-daily", 74);
        let own = o.e.account_id;
        both_know_b(&mut o);
        let (mut re, mut rn) = (Repair::new(&o.store_e, T0), Repair::new(&o.store_n, T0));
        re.made(&mut o.store_e, &o.e, SyncBody::ContactUpdate { account_id: B, nickname: UserText(b"Bee".to_vec()), verified: false }, T0 + 1, &mut o.rng);
        re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, T0 + 2, &mut o.rng);
        commit(&mut o.store_e, &mut re);
        // a day on: the two digests cross, and nothing else goes
        assert_eq!(run(&mut o, &mut re, &mut rn, T0 + DAY + 1), 2);
        assert_eq!(nickname(&o.store_n), None);
        // within the hour the daily trigger is not due again
        assert_eq!(run(&mut o, &mut re, &mut rn, T0 + DAY + 2), 0);
        // eight days on: the lists go (through a mailbox: as bundles) and the two converge
        let got = run_counting(&mut o, &mut re, &mut rn, T0 + 8 * DAY);
        assert!(got.0 > 2 && got.1 > 0 && got.2 == 0, "the lists went as bundles");
        assert_eq!(nickname(&o.store_n).as_deref(), Some("Bee"));
        assert_eq!(digest(&o.store_e, &own), digest(&o.store_n, &own));
        o.cleanup();
    }

    /// §4.4 (orch): a list on a live link goes on that link only, never as a bundle that a
    /// carrier or a mailbox could hold. One whose link drops before it is sent is lost, and
    /// nothing sends it any other way; the next round sends it again once a link is back.
    #[test]
    fn a_list_on_a_live_link_goes_on_that_link_only_and_the_next_round_sends_it_again() {
        let mut o = linked("rp-linkonly", 76);
        let (own, ed, nd) = (o.e.account_id, o.e.device.device_id, o.n.device.device_id);
        both_know_b(&mut o);
        let (mut re, mut rn) = (Repair::new(&o.store_e, T0), Repair::new(&o.store_n, T0));
        re.made(&mut o.store_e, &o.e, SyncBody::ContactUpdate { account_id: B, nickname: UserText(b"Bee".to_vec()), verified: true }, T0 + 1, &mut o.rng);
        // the op leaves and is lost on the way
        re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, T0 + 2, &mut o.rng);
        commit(&mut o.store_e, &mut re);
        // link 1 comes up; N's digest reaches E
        re.link_up(1, NODE_N, T0 + 10);
        re.own_node(nd, NODE_N, T0 + 10);
        rn.own_node(ed, NODE_E, T0 + 10);
        rn.link_up(1, NODE_E, T0 + 10);
        let sn = rn.step(&mut o.store_n, &o.n, &mut o.dev_n, false, T0 + 10, &mut o.rng);
        commit(&mut o.store_n, &mut rn);
        let got = o.deliver_e(&sn.evs, T0 + 10);
        assert_eq!(hear(&mut re, &own, got), 1, "N's digest");
        // E answers with its list: on link 1 only, none as a bundle
        let se = re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, T0 + 11, &mut o.rng);
        let bundles = o.deliver_n(&se.evs, T0 + 11);
        assert_eq!(lists(&own, &bundles), 0, "no list goes as a bundle while a link is up");
        assert!(!se.link.is_empty() && se.link.iter().all(|(l, _)| *l == 1), "the list goes on link 1");
        // link 1 drops before the commit releases the list: it is lost, and nothing sends it
        // another way
        re.link_down(1, T0 + 12);
        rn.link_down(1, T0 + 12);
        commit(&mut o.store_e, &mut re);
        for t in [T0 + 13, T0 + 60_000] {
            let se = re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, t, &mut o.rng);
            commit(&mut o.store_e, &mut re);
            assert!(se.link.is_empty());
            assert_eq!(lists(&own, &o.deliver_n(&se.evs, t)), 0, "never as a bundle");
        }
        assert_eq!(nickname(&o.store_n), None);
        // an hour on, a link is back: the next round sends the list again, on that link
        let t = T0 + 2 * 3_600_000;
        re.link_up(2, NODE_N, t);
        rn.link_up(2, NODE_E, t);
        let got = run_counting(&mut o, &mut re, &mut rn, t);
        assert!(got.3 > 0, "E's list went again, on the link");
        assert_eq!(got.1, 0, "and never as a bundle");
        assert_eq!(nickname(&o.store_n).as_deref(), Some("Bee"));
        assert_eq!(digest(&o.store_e, &own), digest(&o.store_n, &own), "the two devices hold the same");
        o.cleanup();
    }

    fn set_ms(s: &Store, k: &str, v: u64) {
        s.conn().execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", params![k, &v.to_be_bytes()[..]]).unwrap();
    }

    fn get_ms(s: &Store, k: &str) -> u64 {
        let v: Vec<u8> = s.conn().query_row("SELECT value FROM settings WHERE key = ?1", [k], |r| r.get(0)).unwrap();
        u64::from_be_bytes(v.try_into().unwrap())
    }

    /// Stand-in's review of 6b, point 2: a daily digest time stored under a clock a year fast
    /// does not stop the daily digest for a year, also across a restart: more than a day plus
    /// `PREKEY_FUTURE_SKEW` ahead, it is due now. Within that it waits.
    #[test]
    fn a_daily_digest_time_from_a_fast_clock_is_due_now() {
        let mut o = linked("rp-fastday", 78);
        let own = o.e.account_id;
        let skew = hp_wire::consts::PREKEY_FUTURE_SKEW.as_millis() as u64;
        both_know_b(&mut o);
        let now = T0 + DAY;
        set_ms(&o.store_e, "sync_daily_ms", now + DAY + skew);
        let mut re = Repair::new(&o.store_e, now);
        assert!(re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, now, &mut o.rng).evs.is_empty(), "a day plus the skew ahead: it waits");
        set_ms(&o.store_e, "sync_daily_ms", T0 + 365 * DAY);
        let mut re = Repair::new(&o.store_e, now);
        let s = re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, now, &mut o.rng);
        let got = o.deliver_n(&s.evs, now);
        let mut rn = Repair::new(&o.store_n, T0);
        assert_eq!(hear(&mut rn, &own, got), 1, "one digest to N");
        assert_eq!(get_ms(&o.store_e, "sync_daily_ms"), now + DAY, "the next a day from now");
        o.cleanup();
    }

    /// Stand-in's review of 6b, point 2: a link that went down under a clock a year fast does
    /// not keep the lists off a mailbox for a year. The seven days start again when the clock is
    /// right (the time is past the skew ahead), never sooner: a list reaches a mailbox only after
    /// seven days without a link as this device's clock counts them.
    #[test]
    fn a_link_gone_under_a_fast_clock_lets_the_lists_wait_seven_days_from_now() {
        let mut o = linked("rp-fastlink", 79);
        let (own, ed, nd) = (o.e.account_id, o.e.device.device_id, o.n.device.device_id);
        both_know_b(&mut o);
        let (mut re, mut rn) = (Repair::new(&o.store_e, T0), Repair::new(&o.store_n, T0));
        re.made(&mut o.store_e, &o.e, SyncBody::ContactUpdate { account_id: B, nickname: UserText(b"Bee".to_vec()), verified: false }, T0 + 1, &mut o.rng);
        re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, T0 + 2, &mut o.rng);
        commit(&mut o.store_e, &mut re);
        // a link to N comes up and goes down while E's clock runs a year fast
        let fast = T0 + 365 * DAY;
        re.own_node(nd, NODE_N, fast);
        re.link_up(1, NODE_N, fast);
        re.link_down(1, fast);
        // the clock is right again
        let now = T0 + DAY;
        re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, now, &mut o.rng);
        commit(&mut o.store_e, &mut re);
        // N's own lists wait: its link to E went down just after
        rn.own_node(ed, NODE_E, now + 1);
        rn.link_up(1, NODE_E, now + 1);
        rn.link_down(1, now + 1);
        // E's lists wait seven days from now: none goes a moment before
        let lists_of_e = |o: &mut Own, re: &mut Repair, rn: &mut Repair, t: u64| {
            let sn = rn.step(&mut o.store_n, &o.n, &mut o.dev_n, false, t, &mut o.rng);
            commit(&mut o.store_n, rn);
            let got = o.deliver_e(&sn.evs, t);
            assert_eq!(hear(re, &own, got), 1, "N's digest");
            let se = re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, t, &mut o.rng);
            commit(&mut o.store_e, re);
            assert!(se.link.is_empty());
            lists(&own, &o.deliver_n(&se.evs, t))
        };
        assert_eq!(lists_of_e(&mut o, &mut re, &mut rn, now + 7 * DAY - 1), 0, "within the seven days from now");
        assert!(lists_of_e(&mut o, &mut re, &mut rn, now + 8 * DAY) > 0, "past seven days from now, through a mailbox");
        o.cleanup();
    }

    /// Stand-in's review of 6b, point 2: a shrink time set under a clock a year fast does not
    /// keep old removals out of `sync_gone` for a year.
    #[test]
    fn a_shrink_time_from_a_fast_clock_is_due_now() {
        let mut o = linked("rp-fastshrink", 80);
        let ed = o.e.device.device_id;
        both_know_b(&mut o);
        let mut re = Repair::new(&o.store_e, T0);
        re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, T0 + 365 * DAY, &mut o.rng);
        commit(&mut o.store_e, &mut re);
        o.store_e
            .conn()
            .execute("INSERT INTO sync_lww (kind, key, counter, device_id, tombstone_until_ms) VALUES (?1, ?2, 1, ?3, ?4)", params![sync_kind::CONTACT_REMOVED, &X[..], &ed[..], (T0 + DAY) as i64])
            .unwrap();
        re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, T0 + 2 * DAY, &mut o.rng);
        commit(&mut o.store_e, &mut re);
        assert!(lww(&o.store_e, sync_kind::CONTACT_REMOVED, &X).is_none(), "the old removal shrank");
        let gone: i64 = o.store_e.conn().query_row("SELECT count(*) FROM sync_gone", [], |r| r.get(0)).unwrap();
        assert_eq!(gone, 1);
        o.cleanup();
    }

    /// A start after more than `BUNDLE_MAX_LIFETIME` offline sends a digest at once.
    #[test]
    fn a_start_after_three_days_offline_sends_a_digest() {
        let mut o = linked("rp-offline", 75);
        let nd = o.n.device.device_id;
        // a device whose clock is 0 sends no digest
        both_know_b(&mut o);
        let set = |s: &Store, k: &str, v: u64| s.conn().execute("INSERT OR REPLACE INTO settings (key, value) VALUES (?1, ?2)", params![k, &v.to_be_bytes()[..]]).unwrap();
        // the daily digest is not due (a time more than a day ahead would be: point 2)
        set(&o.store_e, "sync_daily_ms", T0 + 3 * DAY);
        set(&o.store_e, "sync_alive_ms", T0);
        let mut re = Repair::new(&o.store_e, T0 + 2 * DAY);
        assert!(re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, T0 + 2 * DAY, &mut o.rng).evs.is_empty(), "two days: no trigger");
        set(&o.store_e, "sync_daily_ms", T0 + 5 * DAY);
        set(&o.store_e, "sync_alive_ms", T0);
        let mut re = Repair::new(&o.store_e, T0 + 4 * DAY);
        let s = re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, T0 + 4 * DAY, &mut o.rng);
        let got = o.deliver_n(&s.evs, T0 + 4 * DAY);
        let mut rn = Repair::new(&o.store_n, T0);
        assert_eq!(hear(&mut rn, &o.e.account_id.clone(), got), 1, "one digest to N");
        assert!(!re.wanted().contains(&nd));
        o.cleanup();
    }

    #[test]
    fn a_contacts_sync_is_never_heard() {
        let mut o = linked("rp-contact", 73);
        let own = o.e.account_id;
        let op = SyncOp { id: OpId { counter: 5, device_id: BD }, body: SyncBody::Block { account_id: X, blocked_ms: T0, source: 1 } };
        let payload = ControlPayload(zeroize::Zeroizing::new(op.encode().unwrap().to_vec()));
        assert!(own_sync(&own, &B, BD, &payload).is_none(), "a SYNC from a contact goes nowhere");
        assert!(own_sync(&own, &own, o.n.device.device_id, &payload).is_some());
        // and one named as from a device outside the own manifest changes nothing either
        let clock = syncstore::clock(o.store_e.conn()).unwrap();
        let mut re = Repair::new(&o.store_e, T0);
        re.heard(BD, payload.0.to_vec());
        let s = re.step(&mut o.store_e, &o.e, &mut o.dev_e, false, T0 + 1, &mut o.rng);
        assert!(s.evs.is_empty() && s.effects.is_empty());
        assert!(!account::blocked(&o.store_e, &X).unwrap());
        assert_eq!(syncstore::clock(o.store_e.conn()).unwrap(), clock);
        assert!(lww(&o.store_e, sync_kind::BLOCK, &X).is_none());
        o.cleanup();
    }
}

/// M5a §4.4 (orch): a `SyncList` on a live link goes on that link only, through the engine: held
/// for the commit, then a `Flow` frame on that link; never an outbox row, so never carried nor
/// held for a mailbox. In process, with E's engine and N as a bare device, no sockets: the test
/// plays the links.
#[cfg(test)]
mod linkonly_tests {
    use super::own_fixture::{device_of, linked, Own, B, T0};
    use super::{known_devices, BTreeSet, Config, Engine, EngineInput, Envelope, Live, OwnRef, Platform, RIn};
    use crate::outbound::{build, device_tag, unstamped};
    use crate::power::{Clock, SimulatedPower};
    use crate::repair::Repair;
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::SecretBytes;
    use hp_identity::{account, syncstore};
    use hp_link::{LinkEvent, LinkKind};
    use hp_platform::{KeyVault, NoAuth};
    use hp_session::store::OutRow;
    use hp_session::{Device, Event as SEv};
    use hp_store::{OwnRow, RelayOp, Store};
    use hp_wire::session::{ctype, ContentObject};
    use hp_wire::sync::{sync_kind, SyncBody, SyncOp};
    use hp_wire::consts::POSTAGE_BITS_MSG;
    use hp_wire::{Frame, FrameSize};
    use std::sync::Arc;
    use tokio::sync::mpsc;

    const NODE_E: [u8; 32] = [0x45; 32];
    const NODE_N: [u8; 32] = [0x4E; 32];
    const HOUR: u64 = 3_600_000;
    const X: [u8; 32] = [0x58; 32];

    struct At(u64);
    impl Clock for At {
        fn now_ms(&self) -> u64 {
            self.0
        }
    }

    /// E's engine on its stored state at `now`, without links (as `publish_crash_tests`).
    fn start(dir: &std::path::Path, vault: Box<dyn KeyVault + Send>, now: u64) -> (Engine, tokio::runtime::Runtime) {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (me, _) = mpsc::unbounded_channel();
        let (ev, _) = mpsc::unbounded_channel();
        let mut cfg = Config::new(dir.to_path_buf());
        cfg.discovery = false;
        let plat = Platform {
            vault,
            auth: Box::new(NoAuth),
            power: Arc::new(SimulatedPower::full()),
            lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
            clock: Arc::new(At(now)),
            rng: Box::new(TestRng::seeded(7)),
            net: Arc::new(crate::preview::OsNet),
            internet: Arc::new(hp_net::node::ProductionNet),
        };
        let mut e = Engine::new(cfg, plat, rt.handle().clone(), me, ev);
        e.open_existing().unwrap();
        (e, rt)
    }

    fn up(eng: &mut Engine, id: u64, now: u64) {
        eng.link(LinkEvent::Up { id, peer: NODE_N, link_secret: [id as u8; 32], rtt_ms: 1, metered: false, kind: LinkKind::Lan, dialed: true }, now);
    }

    /// The `SyncList`s among the own `SYNC`s of `got`; the `SYNC`s go to N's repair.
    fn hear_n(rn: &mut Repair, own: &[u8; 32], got: Vec<SEv>) -> usize {
        let mut n = 0;
        for e in got {
            if let SEv::Control { account, device, ctype: ct, payload, .. } = e
                && ct == ctype::SYNC
                && let Some((d, p)) = super::own_sync(own, &account, device, &payload)
            {
                n += usize::from(matches!(SyncOp::decode(&p).map(|o| o.body), Ok(SyncBody::SyncList(_))));
                rn.heard(d, p);
            }
        }
        n
    }

    /// E's outbox rows of this iteration, delivered to N: the lists among them.
    fn rows_to_n(eng: &mut Engine, dev_n: &mut Device, rn: &mut Repair, rng: &mut TestRng, now: u64) -> usize {
        let live = eng.live.as_mut().unwrap();
        let (own, nd) = (live.account.account_id, dev_n.device_id);
        let rows: Vec<OutRow> = std::mem::take(&mut live.out);
        let mut got = Vec::new();
        for (i, r) in rows.iter().enumerate() {
            if r.to_account == Some(own) && r.to_device.is_none_or(|d| d == nd) {
                got.extend(dev_n.deliver(now * 1000 + i as u64, &r.envelope, now, rng));
            }
        }
        hear_n(rn, &own, got)
    }

    /// E's held `Flow` frames, sent on their link and delivered to N: the lists among them.
    fn frames_to_n(frames: &[(u64, Vec<u8>)], own: &[u8; 32], dev_n: &mut Device, rn: &mut Repair, rng: &mut TestRng, now: u64) -> usize {
        let mut got = Vec::new();
        for (i, (_, pt)) in frames.iter().enumerate() {
            let Ok(Frame::Flow(env)) = Frame::decode(FrameSize::M, pt) else { panic!("a Flow frame") };
            got.extend(dev_n.deliver_flow(now * 1000 + 500 + i as u64, &env[..hp_wire::consts::ENVELOPE_LEN], now, rng));
        }
        hear_n(rn, own, got)
    }

    /// N's sends delivered to E's engine, as its link or the router would.
    fn to_e(eng: &mut Engine, evs: &[SEv], now: u64) {
        let ev = eng.ev.clone();
        let live = eng.live.as_mut().unwrap();
        let (own, ed) = (live.account.account_id, live.account.device.device_id);
        for e in evs {
            if let SEv::Emit { envelope, to } = e
                && to.is_none_or(|t| t.account == own && t.device == ed)
            {
                let tag = live.next_tag;
                live.next_tag += 1;
                let out = live.dev.deliver(tag, envelope, now, &mut *eng.plat.rng);
                live.session_events(out, &ev, now);
            }
        }
    }

    fn digest(s: &Store, own: &[u8; 32]) -> hp_wire::sync::SyncDigest {
        let hk = syncstore::hash_key(s).unwrap().unwrap();
        syncstore::digest(s, &hk, own).unwrap()
    }

    /// What a carrier reads of an envelope that names what it belongs to: a chunk's `content_id`,
    /// a setup piece's `object_id`, and the envelope itself.
    fn shown(env: &[u8]) -> Vec<Vec<u8>> {
        let mut v = vec![env.to_vec()];
        match Envelope::decode(env) {
            Ok(Envelope::Chunk(c)) => v.push(c.content_id.to_vec()),
            Ok(Envelope::Fragment(f)) => v.push(f.object_id.to_vec()),
            _ => {}
        }
        v
    }

    /// The own rows for N of this iteration.
    fn rows_for(live: &Live, nd: &[u8; 16]) -> Vec<OutRow> {
        live.out.iter().filter(|r| r.to_account == Some(live.account.account_id) && r.to_device == Some(*nd)).cloned().collect()
    }

    /// M5a §4.3 (step 8; orch, 7973979922, 7976020374): E is away for longer than its old set is
    /// listened on, and writes under it. N has rotated, and listens on the old tags no more. Once
    /// E has N's set, everything that N has not acknowledged goes again under it, sealed anew: no
    /// envelope, content id or setup that was built under the old tag is under the new one. N has
    /// every message once, whichever copy comes first. With a stop in between, at the next start.
    fn written_while_away(name: &str, seed: u64, stop: bool) {
        const DAY: u64 = 86_400_000;
        let o = linked(name, seed);
        let Own { dirs, vault_e, mut store_e, e, mut dev_e, mut store_n, n, mut dev_n, mut rng, .. } = o;
        let (own, nd) = (e.account_id, n.device.device_id);
        let key = |s: &Store| account::own_aks(s, &e).unwrap().tag_key;
        let old = key(&store_e);
        // N blocks X, and its old set's time runs out
        syncstore::block_with_op(&mut store_n, None, &n, &X, 1, T0 + DAY, &mut rng).unwrap();
        assert!(super::run_rotation(&mut store_n, &n, T0 + DAY, &mut rng).rotated.is_some());
        let hk = syncstore::hash_key(&store_n).unwrap().unwrap();
        let body = syncstore::body_now(&store_n, sync_kind::AKS_UPDATE, &own).unwrap().unwrap();
        let own_n = syncstore::OwnDevices::load(&store_n, &n).unwrap();
        syncstore::make_op(&mut store_n, &hk, &own_n, body, T0 + DAY, &mut rng).unwrap();
        let now = T0 + 60 * DAY;
        account::rotation_tick(&mut store_n, &n, now, &mut rng).unwrap();
        // E, away, writes four messages to B, the last a long one; their copies for N wait in the
        // outbox. It also blocked Y, and the op has left `sync_pending` for the outbox
        const Y: [u8; 32] = [0x59; 32];
        for (i, text) in ["one".into(), "two".into(), "three".into(), "x".repeat(2_000)].into_iter().enumerate() {
            let t = now + i as u64;
            let c = ContentObject { ctype: ctype::TEXT, sent_ms: t, parents: vec![], payload: String::into_bytes(text) };
            let evs = dev_e.send_content(&B, &c, t, &mut rng).unwrap();
            let (rows, _) = super::out_rows(&B, &own, &evs);
            hp_session::store::commit_rows(&mut store_e, &mut dev_e, &rows, t, &mut rng, |_| Ok(())).unwrap();
        }
        syncstore::block_with_op(&mut store_e, None, &e, &Y, 1, now, &mut rng).unwrap();
        let w = syncstore::waiting(&store_e, &nd).unwrap().remove(0);
        let evs = dev_e.send_sync_to(&nd, &ContentObject { ctype: ctype::SYNC, sent_ms: now, parents: vec![], payload: w.op.as_ref().unwrap().encode().unwrap().to_vec() }, now, &mut rng).unwrap();
        let (mut rows, _) = super::out_rows(&own, &own, &evs);
        for r in &mut rows {
            r.own_ref = Some(crate::repair::op_ref(w.op.as_ref().unwrap(), &own).encode());
        }
        hp_session::store::commit_rows(&mut store_e, &mut dev_e, &rows, now, &mut rng, |tx| Ok(syncstore::clear_waiting(tx, &nd, w.kind, &w.key, w.id)?)).unwrap();
        assert_eq!(syncstore::pending_count(store_e.conn(), &nd).unwrap(), 0);
        drop((store_e, dev_e));
        let (mut eng, rt) = start(&dirs[0], Box::new(vault_e), now + 10);
        let ev = eng.ev.clone();
        let copies = |eng: &Engine| -> Vec<(i64, Vec<u8>, bool)> {
            let live = eng.live.as_ref().unwrap();
            let mut st = live.store.conn().prepare("SELECT out_id, envelope, bundle IS NOT NULL FROM outbox WHERE to_account = ?1 AND to_device = ?2 ORDER BY out_id").unwrap();
            st.query_map(super::params![&own[..], &nd[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        let rows = copies(&eng);
        assert!(rows.len() > 3 + 2, "three short messages, the long one's chunks and pointer, the op");
        // all but the last are built under the old tag and with the router, that one is being built
        let last = rows.len() - 1;
        let old_tag = device_tag(&SecretBytes::from_array(*old.expose_secret()), &nd, now);
        let live = eng.live.as_mut().unwrap();
        assert_eq!(live.address(&own, Some(nd), now), Some(old_tag));
        let mut built: Vec<hp_wire::Bundle> = rows.iter().map(|(_, env, _)| unstamped(env.as_slice().try_into().unwrap(), old_tag, None, now + 7 * DAY, &mut rng).unwrap()).collect();
        if stop {
            // with its postage, as a carried one: a start feeds only such a bundle to the router
            built[0] = build(rows[0].1.as_slice().try_into().unwrap(), old_tag, None, now + 7 * DAY, POSTAGE_BITS_MSG, 2, &mut rng).unwrap();
        }
        for ((row, _, _), b) in rows.iter().zip(&built).take(last) {
            live.store.conn().execute("UPDATE outbox SET bundle = ?1, bundle_id = ?2 WHERE out_id = ?3", super::params![b.encode().to_vec(), &b.bundle_id()[..], row]).unwrap();
            live.router.step(RIn::Own { bundle: b.clone(), ack_secret: None }, now, &mut *eng.plat.rng);
            assert!(live.router.holds(b.bundle_id()));
        }
        live.building.insert(rows[last].0);

        // N's set reaches E under the key E knows
        let mut rn = Repair::new(&store_n, now);
        let s = rn.step(&mut store_n, &n, &mut dev_n, false, now, &mut rng);
        assert_eq!(s.aks.len(), 1);
        to_e(&mut eng, &s.aks[0].evs, now);
        let mut eng = if stop {
            // the set is stored; E stops before anything else happens
            let live = eng.live.as_mut().unwrap();
            live.repair.step(&mut live.store, &live.account, &mut live.dev, false, now, &mut *eng.plat.rng);
            let live = eng.live.as_mut().unwrap();
            hp_session::store::commit_rows(&mut live.store, &mut live.dev, &[], now, &mut *eng.plat.rng, |_| Ok(())).unwrap();
            // a stranger had the first one, which `relay.db` knows
            let had = OwnRow { item_id: *built[0].bundle_id(), written_ms: now, given_ms: now, copies: 1, handed_on: true, place: 0 };
            live.store.relay().apply(&[RelayOp::PutOwn(had)]).unwrap();
            let Engine { plat, .. } = eng;
            drop(rt);
            let (mut eng2, rt2) = start(&dirs[0], plat.vault, now + 20);
            let live = eng2.live.as_mut().unwrap();
            assert!(live.own_after.is_empty() && built.iter().all(|b| !live.router.holds(b.bundle_id())), "nothing goes to the router under the old tag");
            assert!(live.store.relay().own_rows().unwrap().is_empty(), "nor is a row left for it");
            std::mem::forget(rt2);
            eng2
        } else {
            eng.live.as_mut().unwrap().repair_step(now, &mut *eng.plat.rng, &ev);
            // the last one's bundle comes back from the worker now: not taken
            eng.input(EngineInput::Built(vec![(rows[last].0, built[last].clone(), vec![])]));
            let live = eng.live.as_ref().unwrap();
            assert!(live.built_rows.is_empty() && live.building.is_empty() && live.building_old.is_empty());
            assert!(built.iter().all(|b| !live.router.holds(b.bundle_id())), "the router drops them");
            std::mem::forget(rt);
            eng
        };
        assert!(copies(&eng).is_empty(), "no old envelope is left to be built again");
        let ev = eng.ev.clone();
        let live = eng.live.as_mut().unwrap();
        assert_eq!(syncstore::pending_count(live.store.conn(), &nd).unwrap(), 1, "the block's op waits again");
        let new = SecretBytes::from_array(*key(&store_n).expose_secret());
        assert_eq!(live.address(&own, Some(nd), now), Some(device_tag(&new, &nd, now)), "a tag N listens on");

        // sealed anew, also when E has blocked B meanwhile: they are the account's own messages
        live.out.clear();
        if !stop {
            live.dev.block(B);
        }
        live.forward_step(now, &mut *eng.plat.rng);
        let msgs = rows_for(live, &nd);
        live.repair_step(now, &mut *eng.plat.rng, &ev);
        let all = rows_for(live, &nd);
        assert!(all.len() > msgs.len() && all.iter().all(|r| r.own_ref.is_some() && r.tag0.is_none()));
        let before: BTreeSet<Vec<u8>> = rows.iter().flat_map(|r| shown(&r.1)).collect();
        assert!(all.iter().flat_map(|r| shown(&r.envelope)).all(|x| !before.contains(&x)), "nothing a carrier saw under the old tag");
        live.forward_step(now, &mut *eng.plat.rng);
        assert_eq!(rows_for(live, &nd).len(), all.len(), "once in this run");
        eng.commit_and_release();
        let live = eng.live.as_mut().unwrap();
        live.forward_step(now, &mut *eng.plat.rng);
        assert!(rows_for(live, &nd).is_empty(), "and for good with the commit");

        // N gets "one" by its old envelope first, and the others by their new ones; then the rest
        // of the old ones, late
        let mut tag = 9_000;
        let mut hear = |env: &[u8]| -> usize {
            tag += 1;
            dev_n.deliver(tag, env, now, &mut rng).iter().filter(|e| matches!(e, SEv::Msg { .. })).count()
        };
        assert_eq!(hear(&rows[0].1), 1);
        assert_eq!(all.iter().map(|r| hear(&r.envelope)).sum::<usize>(), 3, "N has all four, and `one` once");
        assert_eq!(rows[1..].iter().map(|r| hear(&r.1)).sum::<usize>(), 0, "the old ones bring nothing new");
        drop(eng);
        drop(store_n);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// M3 §6.7: `Flow` frames that no session opens change nothing on the device, not even a
    /// commit, and past the limit the link's are not read any more; another link's are.
    #[test]
    fn frames_that_no_session_opens_change_nothing_and_are_limited() {
        let o = linked("lo-junk", 79);
        let Own { dirs, vault_e, mut store_e, e, mut dev_e, mut store_n, n, mut dev_n, mut rng, .. } = o;
        let (own, ed) = (e.account_id, e.device.device_id);
        store_n.conn().execute("INSERT INTO sync_clock (id, counter) VALUES (1, 1) ON CONFLICT (id) DO UPDATE SET counter = max(counter, 1)", []).unwrap();
        hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop((store_e, dev_e));
        let now = T0 + 60_000;
        let (mut eng, rt) = start(&dirs[0], Box::new(vault_e), now);
        up(&mut eng, 7, now);
        up(&mut eng, 8, now);
        eng.commit_and_release();
        // N's digest for E: one envelope that E's session opens
        let mut rn = Repair::new(&store_n, T0);
        rn.own_node(ed, NODE_E, now);
        rn.link_up(8, NODE_E, now);
        let good: Vec<Vec<u8>> = rn
            .step(&mut store_n, &n, &mut dev_n, false, now, &mut rng)
            .evs
            .into_iter()
            .filter_map(|x| if let SEv::Emit { envelope, to } = x { to.is_some_and(|t| t.account == own).then(|| envelope.to_vec()) } else { None })
            .filter(|x| matches!(hp_wire::session::Envelope::decode(x), Ok(hp_wire::session::Envelope::Ratchet(_))))
            .collect();
        let flow = |eng: &mut Engine, link: u64, env: &[u8], now: u64| {
            let pt = Frame::Flow(env.to_vec()).encode(FrameSize::M).unwrap();
            eng.link(LinkEvent::Frame { id: link, plain: Box::new(pt.try_into().unwrap()) }, now);
        };
        let before = eng.live.as_ref().unwrap().dev.save();
        let mut junk = good[0].clone();
        for i in 0..200u32 {
            junk[100..104].copy_from_slice(&i.to_be_bytes());
            flow(&mut eng, 7, &junk, now);
        }
        let live = eng.live.as_mut().unwrap();
        assert!(!live.dirty, "nothing to commit");
        assert_eq!(live.dev.save(), before);
        assert!(!live.flow_limit.open(7, false, now), "past the limit");
        // a good frame on link 7 is not read now, and is not used up: link 8 brings it
        flow(&mut eng, 7, &good[0], now);
        assert!(!eng.live.as_ref().unwrap().dirty);
        flow(&mut eng, 8, &good[0], now);
        let live = eng.live.as_mut().unwrap();
        assert!(live.dirty);
        assert_ne!(live.dev.save(), before);
        // link 7 is read again after a while, and it is still up
        assert!(live.flow_limit.open(7, false, now + 1_000) && eng.lan_links.contains(&7));
        drop(eng);
        drop(rt);
        drop((store_n, dev_n));
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// A setup to own device N that is due again (M1b §3.7 rule 4): the same bytes on the day it
    /// first went, nothing later while its bundles are on their way, and then a new session with
    /// what still waits sealed anew. N reads everything with either session's setup.
    #[test]
    fn a_setup_goes_again_under_its_tag_or_not_at_all() {
        const DAY: u64 = 86_400_000;
        let o = linked("lo-setup", 80);
        let Own { dirs, vault_e, mut store_e, e, mut dev_e, n, dev_n, mut rng, .. } = o;
        let (own, nd) = (e.account_id, n.device.device_id);
        // N never got the setup: a device of its own keys that has heard nothing yet
        drop(dev_n);
        let mut dev_n = device_of(&o.store_n, &n);
        dev_n.known = known_devices(&o.store_n, &own, &dev_n);
        let day0 = T0 - T0 % DAY + 60 * DAY + 3_600_000;
        dev_e.retire_sessions(&nd);
        let k = dev_e.known.iter().find(|k| k.device_id == nd).unwrap().clone();
        let first = dev_e.setup(&k, None, day0, &mut rng).unwrap();
        let (setup, _) = super::out_rows(&own, &own, &first);
        assert!(setup.len() > 10 && setup.iter().all(|r| r.kind == super::KIND_SETUP && r.own_ref.is_none()));
        hp_session::store::commit_rows(&mut store_e, &mut dev_e, &setup, day0, &mut rng, |_| Ok(())).unwrap();
        drop((store_e, dev_e));
        let (mut eng, _rt) = start(&dirs[0], Box::new(vault_e), day0 + 10);
        let say = |eng: &mut Engine, text: &str, t: u64| -> Vec<OutRow> {
            let live = eng.live.as_mut().unwrap();
            live.out.clear();
            live.send_obj(&B, ctype::TEXT, text.as_bytes().to_vec(), t, &mut *eng.plat.rng).unwrap();
            live.forward_step(t, &mut *eng.plat.rng);
            rows_for(live, &nd)
        };
        let store = |eng: &mut Engine, rows: &[OutRow], t: u64| {
            let live = eng.live.as_mut().unwrap();
            hp_session::store::commit_rows(&mut live.store, &mut live.dev, rows, t, &mut *eng.plat.rng, |_| Ok(())).unwrap();
        };
        let old: BTreeSet<Vec<u8>> = setup.iter().flat_map(|r| shown(&r.envelope)).collect();
        // the same day, eleven minutes on: the same pieces, under the same tag
        let t = day0 + 11 * 60_000;
        let rows = say(&mut eng, "same day", t);
        store(&mut eng, &rows, t);
        let again: Vec<_> = rows.iter().filter(|r| r.kind == super::KIND_SETUP).collect();
        assert_eq!(again.iter().map(|r| r.envelope).collect::<Vec<_>>(), setup.iter().map(|r| r.envelope).collect::<Vec<_>>());
        // the next day, with its bundles on their way: only the message
        let t = day0 + DAY;
        eng.live.as_ref().unwrap().store.conn().execute("UPDATE outbox SET bundle_id = randomblob(16) WHERE kind = 1", []).unwrap();
        let rows = say(&mut eng, "next day", t);
        store(&mut eng, &rows, t);
        assert!(rows.iter().all(|r| r.kind != super::KIND_SETUP) && rows.len() == 1, "nothing of the setup");
        // four days on they have expired: a new session, once this message is stored
        let t = day0 + 4 * DAY;
        eng.live.as_ref().unwrap().store.conn().execute("DELETE FROM outbox WHERE kind = 1", []).unwrap();
        let rows = say(&mut eng, "day four", t);
        assert_eq!(rows.len(), 1);
        store(&mut eng, &rows, t);
        let live = eng.live.as_mut().unwrap();
        live.out.clear();
        live.forward_step(t, &mut *eng.plat.rng);
        let rows = rows_for(live, &nd);
        let left: i64 = live.store.conn().query_row("SELECT count(*) FROM outbox WHERE to_device = ?1", [&nd[..]], |r| r.get(0)).unwrap();
        assert_eq!(left, 0, "what was sealed in the old session is dropped");
        assert!(rows.iter().filter(|r| r.kind == super::KIND_SETUP).count() > 10, "a new setup");
        assert!(rows.iter().flat_map(|r| shown(&r.envelope)).all(|x| !old.contains(&x)), "of other bytes");
        let mut got = 0;
        for (i, r) in rows.iter().enumerate() {
            got += dev_n.deliver(i as u64, &r.envelope, t, &mut rng).iter().filter(|e| matches!(e, SEv::Msg { .. })).count();
        }
        assert_eq!(got, 3, "N reads all three with the new setup alone");
        drop(eng);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// N can skip only `MAX_SKIPPED_KEYS` messages of a session. Where more than half as many
    /// are dropped for it, what they carried goes in a new session.
    #[test]
    fn so_many_dropped_messages_that_the_other_side_cannot_skip_them_start_a_new_session() {
        let o = linked("lo-many", 81);
        let Own { dirs, vault_e, mut store_e, e, mut dev_e, mut dev_n, n, mut rng, .. } = o;
        let (own, nd) = (e.account_id, n.device.device_id);
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: T0, parents: vec![], payload: b"one".to_vec() };
        let evs = dev_e.send_content(&B, &c, T0, &mut rng).unwrap();
        let (rows, _) = super::out_rows(&B, &own, &evs);
        hp_session::store::commit_rows(&mut store_e, &mut dev_e, &rows, T0, &mut rng, |_| Ok(())).unwrap();
        let more = |s: &Store, n: usize| {
            s.conn()
                .execute(
                    "WITH RECURSIVE c(i) AS (SELECT 1 UNION ALL SELECT i + 1 FROM c WHERE i < ?2) INSERT INTO outbox (envelope, to_account, to_device, created_ms, kind, expiry_ms, own_ref, bundle_id) \
                     SELECT envelope, to_account, to_device, created_ms, kind, expiry_ms, own_ref, randomblob(16) FROM outbox, c WHERE to_device = ?1 AND out_id = (SELECT max(out_id) FROM outbox WHERE to_device = ?1)",
                    super::params![&nd[..], n as i64],
                )
                .unwrap()
        };
        let reseal = |s: &mut Store| {
            s.transaction_with(|tx, _| hp_identity::own_again::reseal(tx, &own, &nd, super::KIND_AKS_UPDATE, false, T0)).unwrap();
            hp_identity::own_again::due(s.conn(), T0, |_| true, 10).unwrap().into_iter().map(|a| a.what).collect::<Vec<_>>()
        };
        let one = OwnRef::Message { conv: B, id: hp_session::graph::message_id(&own, &e.device.device_id, &c.encode().unwrap()) };
        more(&store_e, hp_wire::consts::MAX_SKIPPED_KEYS as usize / 2);
        assert_eq!(reseal(&mut store_e), vec![OwnRef::Setup, one.clone()], "the new session first, and the message once");
        drop((store_e, dev_e));
        let (mut eng, _rt) = start(&dirs[0], Box::new(vault_e), T0 + 10);
        let live = eng.live.as_mut().unwrap();
        live.forward_step(T0 + 10, &mut *eng.plat.rng);
        let rows = rows_for(live, &nd);
        assert!(rows.iter().any(|r| r.kind == super::KIND_SETUP));
        let mut got = 0;
        for (i, r) in rows.iter().enumerate() {
            got += dev_n.deliver(20_000 + i as u64, &r.envelope, T0 + 10, &mut rng).iter().filter(|e| matches!(e, SEv::Msg { .. })).count();
        }
        assert_eq!(got, 1);
        drop(eng);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn what_a_device_wrote_while_it_was_away_goes_again_under_the_new_set() {
        written_while_away("lo-away", 78, false);
    }

    #[test]
    fn what_a_device_wrote_while_it_was_away_goes_again_after_a_stop_too() {
        written_while_away("lo-away-stop", 79, true);
    }

    #[test]
    fn a_list_whose_link_drops_mid_send_is_never_carried_and_goes_again_on_the_next_link() {
        let o = linked("lo-drop", 77);
        let Own { dirs, vault_e, mut store_e, e, mut dev_e, mut store_n, n, mut dev_n, mut rng, .. } = o;
        let (own, ed, nd) = (e.account_id, e.device.device_id, n.device.device_id);
        // E blocked X and the op was lost on the way to N: their block digests differ
        Repair::new(&store_e, T0).made(&mut store_e, &e, SyncBody::Block { account_id: X, blocked_ms: T0, source: 1 }, T0, &mut rng);
        store_e.conn().execute("DELETE FROM sync_pending", []).unwrap();
        store_n.conn().execute("INSERT INTO sync_clock (id, counter) VALUES (1, 1) ON CONFLICT (id) DO UPDATE SET counter = max(counter, 1)", []).unwrap();
        hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop((store_e, dev_e));
        let mut rn = Repair::new(&store_n, T0);
        let now = T0 + 60_000;
        let (mut eng, rt) = start(&dirs[0], Box::new(vault_e), now);
        assert_ne!(digest(&eng.live.as_ref().unwrap().store, &own), digest(&store_n, &own));

        // link 7 comes up; N's digest reaches E, and E answers with its list
        up(&mut eng, 7, now);
        eng.live.as_mut().unwrap().repair.own_node(nd, NODE_N, now);
        rn.own_node(ed, NODE_E, now);
        rn.link_up(7, NODE_E, now);
        let sn = rn.step(&mut store_n, &n, &mut dev_n, false, now, &mut rng);
        to_e(&mut eng, &sn.evs, now);
        let ev = eng.ev.clone();
        eng.live.as_mut().unwrap().repair_step(now, &mut *eng.plat.rng, &ev);
        assert_eq!(rows_to_n(&mut eng, &mut dev_n, &mut rn, &mut rng, now), 0, "no list in the outbox: no carrier or mailbox can get it");
        let live = eng.live.as_ref().unwrap();
        assert!(!live.sync_frames.is_empty() && live.sync_frames.iter().all(|(l, _)| *l == 7), "the list is held for link 7");
        // link 7 drops before the commit releases it: dropped, nothing goes, nothing is stored
        eng.link(LinkEvent::Down { id: 7, reason: None }, now + 1);
        rn.link_down(7, now + 1);
        assert!(eng.live.as_ref().unwrap().sync_frames.is_empty(), "dropped with its link");
        let flow = eng.live.as_ref().unwrap().stats_flow;
        eng.commit_and_release();
        let live = eng.live.as_ref().unwrap();
        assert_eq!(live.stats_flow, flow, "no Flow frame left");
        let rows: i64 = live.store.conn().query_row("SELECT count(*) FROM outbox", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 0, "nothing in the outbox");
        assert_ne!(digest(&live.store, &own), digest(&store_n, &own));

        // two hours on, link 8 comes up: the next round sends the list again, on link 8 only
        let now = now + 2 * HOUR;
        up(&mut eng, 8, now);
        rn.link_up(8, NODE_E, now);
        let (mut by_link, mut by_bundle) = (0, 0);
        for _ in 0..8 {
            let sn = rn.step(&mut store_n, &n, &mut dev_n, false, now, &mut rng);
            to_e(&mut eng, &sn.evs, now);
            for (l, evs) in sn.link {
                let (frames, rest) = super::flow_frames(evs);
                to_e(&mut eng, &rest, now);
                for pt in frames {
                    eng.link(LinkEvent::Frame { id: l, plain: Box::new(pt.try_into().unwrap()) }, now);
                }
            }
            eng.live.as_mut().unwrap().repair_step(now, &mut *eng.plat.rng, &ev);
            by_bundle += rows_to_n(&mut eng, &mut dev_n, &mut rn, &mut rng, now);
            let frames = eng.live.as_ref().unwrap().sync_frames.clone();
            assert!(frames.iter().all(|(l, _)| *l == 8));
            // the commit releases them, and the link carries them to N
            let flow = eng.live.as_ref().unwrap().stats_flow;
            eng.commit_and_release();
            assert_eq!(eng.live.as_ref().unwrap().stats_flow, flow + frames.len() as u64, "released after the commit");
            by_link += frames_to_n(&frames, &own, &mut dev_n, &mut rn, &mut rng, now);
        }
        assert!(by_link > 0, "the list went again, on link 8");
        assert_eq!(by_bundle, 0, "never as a bundle");
        let live = eng.live.as_ref().unwrap();
        assert_eq!(digest(&live.store, &own), digest(&store_n, &own), "the two devices hold the same");
        assert!(hp_identity::account::blocked(&store_n, &X).unwrap());
        drop(eng);
        drop(rt);
        drop((store_n, dev_n));
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

/// HLD §6.5 in memory (orch, 2026-12-22): once a message's text is gone from the store, or was
/// replaced there, the message graph the engine keeps does not hold it either. In process, through
/// E's engine and its own commits, without links.
#[cfg(test)]
mod graph_text_tests {
    use super::own_fixture::{linked, Own, B, T0};
    use super::{conv_of, Config, Engine, Platform};
    use crate::devlink::DlOut;
    use crate::linkhistory::NewNode;
    use crate::power::{Clock, SimulatedPower};
    use hp_crypto::test_rng::TestRng;
    use hp_platform::{KeyVault, NoAuth};
    use hp_session::graph::Graph;
    use hp_store::sql::params;
    use hp_wire::session::ctype;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    struct At(u64);
    impl Clock for At {
        fn now_ms(&self) -> u64 {
            self.0
        }
    }

    fn start(dir: &std::path::Path, vault: Box<dyn KeyVault + Send>, now: u64) -> (Engine, tokio::runtime::Runtime) {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (me, _) = mpsc::unbounded_channel();
        let (ev, _) = mpsc::unbounded_channel();
        let mut cfg = Config::new(dir.to_path_buf());
        cfg.discovery = false;
        let plat = Platform {
            vault,
            auth: Box::new(NoAuth),
            power: Arc::new(SimulatedPower::full()),
            lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
            clock: Arc::new(At(now)),
            rng: Box::new(TestRng::seeded(7)),
            net: Arc::new(crate::preview::OsNet),
            internet: Arc::new(hp_net::node::ProductionNet),
        };
        let mut e = Engine::new(cfg, plat, rt.handle().clone(), me, ev);
        e.open_existing().unwrap();
        (e, rt)
    }

    fn graph(eng: &Engine) -> &Graph {
        &eng.live.as_ref().unwrap().dev.graphs[&B]
    }

    fn holds(g: &Graph, t: &str) -> bool {
        g.nodes.values().any(|n| n.content.windows(t.len()).any(|w| w == t.as_bytes()))
    }

    #[test]
    fn no_text_that_left_the_store_stays_in_the_graph() {
        let Own { dirs, vault_e, mut store_e, e, mut dev_e, store_n, n, dev_n, mut rng, .. } = linked("graph-text", 99);
        hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop((store_e, dev_e, e, store_n, n, dev_n));
        let now = T0 + 60_000;
        let (mut eng, rt) = start(&dirs[0], Box::new(vault_e), now);
        let mut t = T0;
        let mut say = |eng: &mut Engine, ct: u8, p: Vec<u8>| -> [u8; 8] {
            t += 1_000;
            eng.live.as_mut().unwrap().send_obj(&B, ct, p, t, &mut rng).unwrap()
        };
        let ed = |id: &[u8; 8], w: &str| [&id[..], w.as_bytes()].concat();
        // deleted, expired, edited twice; and one written and deleted within one commit
        let a = say(&mut eng, ctype::TEXT, b"text a".to_vec());
        eng.commit_and_release();
        say(&mut eng, ctype::EDIT, ed(&a, "text a one"));
        let x = say(&mut eng, ctype::TEXT, b"text x".to_vec());
        eng.commit_and_release();
        say(&mut eng, ctype::EDIT, ed(&x, "text x one"));
        let c = say(&mut eng, ctype::TEXT, b"text c".to_vec());
        eng.commit_and_release();
        say(&mut eng, ctype::EDIT, ed(&c, "text c one"));
        eng.commit_and_release();
        assert!(holds(graph(&eng), "text a one") && holds(graph(&eng), "text x one") && holds(graph(&eng), "text c one"), "control: in force");
        let (ids, order) = (graph(&eng).nodes.keys().copied().collect::<Vec<_>>(), graph(&eng).order());
        say(&mut eng, ctype::DELETE, a.to_vec());
        say(&mut eng, ctype::EDIT, ed(&c, "text two"));
        let d = say(&mut eng, ctype::TEXT, b"text d".to_vec());
        say(&mut eng, ctype::DELETE, d.to_vec());
        eng.live.as_mut().unwrap().store.conn().execute("UPDATE message SET expires_ms = ?1 WHERE conv_id = ?2 AND message_id = ?3", params![now as i64, &conv_of(&B)[..], &x[..]]).unwrap();
        eng.commit_and_release();
        let g = graph(&eng).clone();
        for w in ["text a", "text x", "text c", "text d"] {
            assert!(!holds(&g, w), "the graph still holds '{w}'");
        }
        assert!(holds(&g, "text two"), "the edit in force stays");
        // nothing moved: the messages from before are there, in the order they had
        assert!(ids.iter().all(|i| g.nodes.contains_key(i)));
        assert_eq!(g.order().into_iter().filter(|i| ids.contains(i)).collect::<Vec<_>>(), order);
        // and the graph is, node for node, the one the next start loads
        let Engine { plat, .. } = eng;
        drop(rt);
        let (eng, rt) = start(&dirs[0], plat.vault, now + 1);
        let r = graph(&eng);
        assert_eq!(r.order(), g.order());
        assert_eq!((r.gaps(), r.parents_for_new()), (g.gaps(), g.parents_for_new()));
        assert!(*r == g, "a node differs from the one loaded");
        // a history copy: its import hands the node as it came, then names the rows it changed
        // since (here the copied message was deleted on this device meanwhile)
        let mut eng = eng;
        let o = hp_wire::session::ContentObject { ctype: ctype::TEXT, sent_ms: T0, parents: vec![], payload: b"text copied".to_vec() };
        let id = [0x77; 8];
        eng.live.as_ref().unwrap().store.conn().execute(
            "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, deleted) VALUES (?1, ?2, ?3, zeroblob(16), ?4, ?4, 1, ?5, 1, 1)",
            params![&conv_of(&B)[..], &id[..], &B[..], T0 as i64, crate::view::deleted_body(&o, &id).unwrap()],
        ).unwrap();
        let node = hp_session::graph::Node { sent_ms: T0, parents: vec![], sender_account: B, sender_device: [0; 16], content: o.encode().unwrap() };
        eng.dl_outs(vec![DlOut::Nodes(vec![NewNode { peer: B, id, node }])], now + 2);
        assert!(holds(graph(&eng), "text copied"), "control: in the graph");
        eng.dl_outs(vec![DlOut::Effects(vec![crate::view::Effect::Body { conv: conv_of(&B), id }])], now + 2);
        assert!(!holds(graph(&eng), "text copied") && graph(&eng).nodes.contains_key(&id));
        drop((eng, rt));
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }
}

/// Stand-in's review of 6b, point 3: a block (or unblock) and its sync op are one transaction, so
/// no stop between them leaves a block the own other devices never learn of; a failure to make
/// the op is reported and changes nothing. An account whose hash key is not made yet still makes
/// the op: its rows wait until the repair has the key.
#[cfg(test)]
mod block_op_tests {
    use super::own_fixture::{linked, Own, T0};
    use super::{conv_of, Config, Engine, Platform};
    use crate::api::{Command, ConvId, ErrorKind, Event};
    use crate::power::{Clock, SimulatedPower};
    use hp_crypto::test_rng::TestRng;
    use hp_identity::account;
    use hp_platform::{KeyVault, NoAuth};
    use hp_store::sql::{params, OptionalExtension};
    use hp_store::Store;
    use hp_wire::consts::SYNC_COUNTER_MAX;
    use hp_wire::sync::sync_kind;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    const X: [u8; 32] = [0x58; 32];

    struct At(u64);
    impl Clock for At {
        fn now_ms(&self) -> u64 {
            self.0
        }
    }

    /// E's engine on its stored state at `now`, without links, and its events.
    pub(super) fn start(dir: &std::path::Path, vault: Box<dyn KeyVault + Send>, now: u64) -> (Engine, tokio::runtime::Runtime, mpsc::UnboundedReceiver<Event>) {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (me, _) = mpsc::unbounded_channel();
        let (ev, evr) = mpsc::unbounded_channel();
        let mut cfg = Config::new(dir.to_path_buf());
        cfg.discovery = false;
        let plat = Platform {
            vault,
            auth: Box::new(NoAuth),
            power: Arc::new(SimulatedPower::full()),
            lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
            clock: Arc::new(At(now)),
            rng: Box::new(TestRng::seeded(8)),
            net: Arc::new(crate::preview::OsNet),
            internet: Arc::new(hp_net::node::ProductionNet),
        };
        let mut e = Engine::new(cfg, plat, rt.handle().clone(), me, ev);
        e.open_existing().unwrap();
        (e, rt, evr)
    }

    /// E with a conversation with X (not a contact), stored, then its engine started.
    fn setup(name: &str, seed: u64, prep: impl FnOnce(&Store)) -> (Engine, tokio::runtime::Runtime, mpsc::UnboundedReceiver<Event>, [std::path::PathBuf; 2], [u8; 16]) {
        let o = linked(name, seed);
        let Own { dirs, vault_e, mut store_e, mut dev_e, n, mut rng, .. } = o;
        store_e.conn().execute("INSERT INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&conv_of(&X)[..], &X[..]]).unwrap();
        prep(&store_e);
        hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop((store_e, dev_e));
        let (eng, rt, evr) = start(&dirs[0], Box::new(vault_e), T0 + 10);
        (eng, rt, evr, dirs, n.device.device_id)
    }

    fn storage_errors(evr: &mut mpsc::UnboundedReceiver<Event>) -> usize {
        let mut n = 0;
        while let Ok(e) = evr.try_recv() {
            n += usize::from(matches!(e, Event::Error { kind: ErrorKind::Storage, .. }));
        }
        n
    }

    // a Block or Unblock row is keyed by its account and the Block's id (M5a §4.3)
    fn lww(s: &Store, kind: u8) -> bool {
        s.conn().query_row("SELECT 1 FROM sync_lww WHERE kind = ?1 AND substr(key, 1, 32) = ?2", params![kind, &X[..]], |_| Ok(())).optional().unwrap().is_some()
    }

    fn pending(s: &Store, to: &[u8; 16], kind: u8) -> bool {
        s.conn().query_row("SELECT 1 FROM sync_pending WHERE to_device = ?1 AND kind = ?2 AND substr(key, 1, 32) = ?3", params![&to[..], kind, &X[..]], |_| Ok(())).optional().unwrap().is_some()
    }

    fn set_clock(s: &Store, c: u64) {
        s.conn().execute("INSERT INTO sync_clock (id, counter) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET counter = excluded.counter", [c as i64]).unwrap();
    }

    fn cleanup(eng: Engine, rt: tokio::runtime::Runtime, dirs: [std::path::PathBuf; 2]) {
        drop(eng);
        drop(rt);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn a_block_whose_op_cannot_be_made_is_refused_and_changes_nothing() {
        // E's sync clock is at its end: no op can be made
        let (mut eng, rt, mut evr, dirs, _) = setup("bo-err", 81, |s| set_clock(s, SYNC_COUNTER_MAX - 1));
        let conv = ConvId(conv_of(&X));
        eng.command(1, Command::Block { conv });
        let live = eng.live.as_ref().unwrap();
        assert_eq!(account::blocked(&live.store, &X).unwrap(), lww(&live.store, sync_kind::BLOCK), "the block and its op go together");
        assert!(!account::blocked(&live.store, &X).unwrap(), "nothing changed");
        assert_eq!(storage_errors(&mut evr), 1, "and the failure was reported");
        // a block that goes; then the clock is at its end, and the unblock cannot make its op
        set_clock(&eng.live.as_ref().unwrap().store, 5);
        eng.command(2, Command::Block { conv });
        assert!(account::blocked(&eng.live.as_ref().unwrap().store, &X).unwrap());
        assert_eq!(storage_errors(&mut evr), 0);
        set_clock(&eng.live.as_ref().unwrap().store, SYNC_COUNTER_MAX - 1);
        eng.command(3, Command::Unblock { conv });
        let live = eng.live.as_ref().unwrap();
        assert!(account::blocked(&live.store, &X).unwrap(), "the unblock changed nothing");
        assert!(!lww(&live.store, sync_kind::UNBLOCK));
        assert_eq!(storage_errors(&mut evr), 1, "and its failure was reported");
        cleanup(eng, rt, dirs);
    }

    #[test]
    fn without_the_hash_key_a_block_and_an_unblock_still_make_their_ops() {
        let (mut eng, rt, mut evr, dirs, nd) = setup("bo-nokey", 82, |s| {
            s.conn().execute("UPDATE account SET sync_hash_key_sealed = NULL WHERE id = 1", []).unwrap();
        });
        assert!(!eng.live.as_ref().unwrap().repair.has_key(), "the repair is off until the key is made");
        let conv = ConvId(conv_of(&X));
        eng.command(1, Command::Block { conv });
        let live = eng.live.as_ref().unwrap();
        assert!(account::blocked(&live.store, &X).unwrap());
        assert!(lww(&live.store, sync_kind::BLOCK) && pending(&live.store, &nd, sync_kind::BLOCK), "the Block op waits for N");
        eng.command(2, Command::Unblock { conv });
        let live = eng.live.as_ref().unwrap();
        assert!(!account::blocked(&live.store, &X).unwrap());
        assert!(lww(&live.store, sync_kind::UNBLOCK) && pending(&live.store, &nd, sync_kind::UNBLOCK), "the Unblock op waits for N");
        assert_eq!(storage_errors(&mut evr), 0);
        cleanup(eng, rt, dirs);
    }
}

/// M5a §4.3 (step 8, cause C of issue #1, 7972878992; orch's ruling 7972913017): after a change of
/// the own address key set, an own device that knows only the old one gets the newest `AksUpdate`
/// under the tag key it knows, nothing else until it has confirmed the set, and then the rest.
#[cfg(test)]
mod own_lag_tests {
    use super::own_fixture::{linked, Own, T0};
    use super::{address_of, own_sync, run_rotation, BLOCK_SOURCE_CONTACT};
    use crate::outbound::device_tag;
    use crate::repair::{Repair, Step};
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::SecretBytes;
    use hp_identity::account;
    use hp_identity::keys::DeviceKeys;
    use hp_identity::manifest::build_manifest;
    use hp_identity::prekey::create_spk;
    use hp_identity::syncstore::{self, OwnDevices};
    use hp_identity::{aks_lag, Account};
    use hp_platform::NoAuth;
    use hp_session::Event as SEv;
    use hp_store::Store;
    use hp_wire::session::ctype;
    use hp_wire::sync::{sync_kind, SyncBody};
    use std::collections::BTreeMap;

    const X: [u8; 32] = [0x58; 32];
    const Y: [u8; 32] = [0x59; 32];
    const DAY: u64 = 86_400_000;
    const NODE_N: [u8; 32] = [0x4E; 32];

    type Key = [u8; 32];

    /// The tag key and version of the own set that stands in `s`.
    fn standing(s: &Store, a: &Account) -> (Key, u64) {
        let set = account::own_aks(s, a).unwrap();
        (*set.tag_key.expose_secret(), set.aks_version)
    }

    /// The devices behind in `s`, each with the tag key it knows.
    fn behind(s: &Store) -> Vec<([u8; 16], Key)> {
        aks_lag::lagging(s).unwrap().iter().map(|l| (l.device, *l.tag_key.expose_secret())).collect()
    }

    /// As the engine does for a block of `who`: the `Block` op, the rotation, the set's op.
    fn block(s: &mut Store, a: &Account, who: &Key, now: u64, rng: &mut TestRng) {
        syncstore::block_with_op(s, None, a, who, BLOCK_SOURCE_CONTACT, now, rng).unwrap();
        assert!(run_rotation(s, a, now, rng).rotated.is_some(), "the block rotates the keys");
        set_op(s, a, now, rng);
    }

    fn set_op(s: &mut Store, a: &Account, now: u64, rng: &mut TestRng) {
        let hk = syncstore::hash_key(s).unwrap().unwrap();
        let own = OwnDevices::load(s, a).unwrap();
        let body = syncstore::body_now(s, sync_kind::AKS_UPDATE, &a.account_id).unwrap().unwrap();
        syncstore::make_op(s, &hk, &own, body, now, rng).unwrap();
    }

    /// A step of one side and its commit.
    fn step(s: &mut Store, a: &Account, d: &mut hp_session::Device, r: &mut Repair, now: u64, rng: &mut TestRng) -> Step {
        let out = r.step(s, a, d, false, now, rng);
        let (sent, aks) = (r.take_sent(), r.take_aks_sent());
        s.transaction(|tx, _| {
            Repair::clear(tx, &sent)?;
            for (d, at, on_link) in &aks {
                aks_lag::mark_sent(tx, d, *at, *on_link)?;
            }
            Ok(())
        })
        .unwrap();
        r.committed();
        r.lists_released(true);
        out
    }

    fn hear(r: &mut Repair, own: &Key, got: Vec<SEv>) {
        for e in got {
            if let SEv::Control { account, device, ctype: ct, payload, .. } = e
                && ct == ctype::SYNC
                && let Some((d, p)) = own_sync(own, &account, device, &payload)
            {
                r.heard(d, p);
            }
        }
    }

    fn blocked(s: &Store, who: &Key) -> bool {
        account::blocked(s, who).unwrap()
    }

    /// Steps both devices until neither sends, and returns how often each sent its own set. What E and N send each other arrives only as their
    /// tags allow: a row under the standing set only if the other side holds that set, an update
    /// only if the other knows the key it goes under.
    fn settle(o: &mut Own, re: &mut Repair, rn: &mut Repair, now: u64) -> (usize, usize) {
        let own = o.e.account_id;
        let (mut by_e, mut by_n) = (0, 0);
        for _ in 0..50 {
            let a = step(&mut o.store_e, &o.e, &mut o.dev_e, re, now, &mut o.rng);
            let b = step(&mut o.store_n, &o.n, &mut o.dev_n, rn, now, &mut o.rng);
            let quiet = [&a, &b].iter().all(|s| s.evs.is_empty() && s.aks.is_empty() && s.link.is_empty());
            by_e += a.aks.len();
            by_n += b.aks.len();
            let (ke, kn) = (standing(&o.store_e, &o.e).0, standing(&o.store_n, &o.n).0);
            let known = |s: &Store, a: &Account, k: &Key| standing(s, a).0 == *k || own_keys(s, a).contains(k);
            if !a.evs.is_empty() {
                assert!(behind(&o.store_e).is_empty(), "E sends N nothing but the update while N is behind");
                assert!(known(&o.store_n, &o.n, &ke), "E's rows go under a key N knows");
            }
            if !b.evs.is_empty() {
                assert!(behind(&o.store_n).is_empty(), "N sends E nothing but the update while E is behind");
                assert!(known(&o.store_e, &o.e, &kn), "N's rows go under a key E knows");
            }
            let mut to_n = a.evs;
            for u in a.aks {
                assert!(known(&o.store_n, &o.n, u.tag_key.expose_secret()), "N knows the key the update goes under");
                to_n.extend(u.evs);
            }
            let mut to_e = b.evs;
            for u in b.aks {
                assert!(known(&o.store_e, &o.e, u.tag_key.expose_secret()), "E knows the key the update goes under");
                to_e.extend(u.evs);
            }
            let (gn, ge) = (o.deliver_n(&to_n, now), o.deliver_e(&to_e, now));
            hear(rn, &own, gn);
            hear(re, &own, ge);
            if quiet {
                return (by_e, by_n);
            }
        }
        panic!("the rounds end");
    }

    /// The tag keys of every own set in `s`.
    fn own_keys(s: &Store, a: &Account) -> Vec<Key> {
        let vs: Vec<i64> = {
            let mut st = s.conn().prepare("SELECT aks_version FROM address_key_set WHERE account_id = ?1").unwrap();
            st.query_map([&a.account_id[..]], |r| r.get(0)).unwrap().map(|v| v.unwrap()).collect()
        };
        vs.iter().filter_map(|v| account::load_aks(s, &a.account_id, *v as u64).unwrap()).map(|x| *x.tag_key.expose_secret()).collect()
    }

    /// N is away for longer than the old set is listened on, and E stops before N confirms. E still
    /// has the key N knows, and nothing but the update goes under it. After N's digest the rest
    /// follows and the key is gone.
    #[test]
    fn a_device_away_for_longer_than_the_old_sets_listening_still_gets_the_new_set() {
        let mut o = linked("lag-long", 401);
        let (nd, old) = (o.n.device.device_id, standing(&o.store_n, &o.n).0);
        let now = T0 + DAY;
        block(&mut o.store_e, &o.e, &X, now, &mut o.rng);
        let new = standing(&o.store_e, &o.e).0;
        assert_ne!(new, old);
        assert_eq!(behind(&o.store_e), vec![(nd, old)]);
        let contacts = BTreeMap::new();
        let own = o.e.account_id;
        assert_eq!(address_of(&o.store_e, &o.e, &contacts, &own, Some(nd), now), None, "every other row for N waits");
        let mut re = Repair::new(&o.store_e, now);
        let s = step(&mut o.store_e, &o.e, &mut o.dev_e, &mut re, now, &mut o.rng);
        assert!(s.evs.is_empty() && s.link.is_empty(), "the Block op waits");
        assert_eq!(s.aks.iter().map(|u| (u.device, *u.tag_key.expose_secret(), u.link, u.first)).collect::<Vec<_>>(), vec![(nd, old, None, true)]);
        assert!(step(&mut o.store_e, &o.e, &mut o.dev_e, &mut re, now + 1, &mut o.rng).aks.is_empty(), "once");
        // all of that is lost; E restarts, and the old set's own row goes
        let later = now + 60 * DAY;
        account::rotation_tick(&mut o.store_e, &o.e, later, &mut o.rng).unwrap();
        assert!(!own_keys(&o.store_e, &o.e).contains(&old), "E's old set is gone by now");
        assert_eq!(behind(&o.store_e), vec![(nd, old)], "but not what N knows");
        let (mut re, mut rn) = (Repair::new(&o.store_e, later), Repair::new(&o.store_n, later));
        assert_eq!(settle(&mut o, &mut re, &mut rn, later), (1, 0), "one send; N counts E, whose set it is, as up to date");
        assert_eq!(standing(&o.store_n, &o.n), standing(&o.store_e, &o.e), "N holds the new set");
        assert!(blocked(&o.store_n, &X), "and what waited followed");
        assert!(behind(&o.store_e).is_empty() && behind(&o.store_n).is_empty(), "no old key is kept");
        assert_eq!(address_of(&o.store_e, &o.e, &contacts, &own, Some(nd), later), Some(device_tag(&SecretBytes::from_array(new), &nd, later)));
        o.cleanup();
    }

    /// Two rotations before N returns: it still knows only the first key, and gets the newest set.
    #[test]
    fn two_rotations_before_a_device_returns_send_only_the_newest_set() {
        let mut o = linked("lag-two", 402);
        let old = standing(&o.store_n, &o.n).0;
        let mut re = Repair::new(&o.store_e, T0);
        for (i, who) in [X, Y].iter().enumerate() {
            let now = T0 + (i as u64 + 1) * DAY;
            block(&mut o.store_e, &o.e, who, now, &mut o.rng);
            let s = step(&mut o.store_e, &o.e, &mut o.dev_e, &mut re, now, &mut o.rng);
            assert_eq!(s.aks.len(), 1);
            assert_eq!((*s.aks[0].tag_key.expose_secret(), s.aks[0].first), (old, true), "the key N knows; a set that is new to it");
        }
        // lost, both; a link would come up, or a day passes
        let now = T0 + 12 * DAY;
        let mut rn = Repair::new(&o.store_n, now);
        settle(&mut o, &mut re, &mut rn, now);
        assert_eq!(standing(&o.store_n, &o.n), standing(&o.store_e, &o.e));
        assert!(blocked(&o.store_n, &X) && blocked(&o.store_n, &Y));
        assert!(behind(&o.store_e).is_empty());
        o.cleanup();
    }

    /// Both devices rotate while apart: each sends its set under the key both know, one set wins on
    /// both, and both blocks hold.
    #[test]
    fn two_devices_that_both_rotated_find_each_other_again() {
        let mut o = linked("lag-both", 403);
        let now = T0 + DAY;
        block(&mut o.store_e, &o.e, &X, now, &mut o.rng);
        block(&mut o.store_n, &o.n, &Y, now, &mut o.rng);
        assert_ne!(standing(&o.store_e, &o.e).0, standing(&o.store_n, &o.n).0);
        let (mut re, mut rn) = (Repair::new(&o.store_e, now), Repair::new(&o.store_n, now));
        let (by_e, by_n) = settle(&mut o, &mut re, &mut rn, now + 1);
        assert!(by_e + by_n <= 3, "each side once, and the winner's again under the key the other made: {by_e} and {by_n}");
        assert_eq!(standing(&o.store_e, &o.e), standing(&o.store_n, &o.n), "one set");
        assert!([&o.store_e, &o.store_n].iter().all(|s| blocked(s, &X) && blocked(s, &Y) && behind(s).is_empty()));
        o.cleanup();
    }

    /// With a live link that is known to go to N, the update goes on it and under no tag. The link
    /// goes down first: it goes as bundles, under the key N knows, once.
    #[test]
    fn on_a_live_link_to_the_device_no_old_tag_is_used() {
        let mut o = linked("lag-link", 404);
        let (nd, old) = (o.n.device.device_id, standing(&o.store_n, &o.n).0);
        let now = T0 + DAY;
        let mut re = Repair::new(&o.store_e, now);
        re.own_node(nd, NODE_N, now);
        re.link_up(7, NODE_N, now);
        block(&mut o.store_e, &o.e, &X, now, &mut o.rng);
        let mut go = |re: &mut Repair, t: u64| {
            let s = step(&mut o.store_e, &o.e, &mut o.dev_e, re, t, &mut o.rng);
            assert!(s.evs.is_empty(), "nothing else goes");
            s.aks.iter().map(|u| (u.link, *u.tag_key.expose_secret())).collect::<Vec<_>>()
        };
        assert_eq!(go(&mut re, now), vec![(Some(7), old)]);
        assert!(go(&mut re, now + 1).is_empty(), "once on each link");
        re.link_down(7, now + 2);
        assert_eq!(go(&mut re, now + 2), vec![(None, old)], "the link may have taken it along");
        re.link_up(8, NODE_N, now + 3);
        assert_eq!(go(&mut re, now + 3), vec![(Some(8), old)]);
        re.link_down(8, now + 4);
        assert!(go(&mut re, now + 4).is_empty(), "its bundles are still in the outbox");
        assert!(go(&mut re, now + DAY).is_empty());
        assert_eq!(go(&mut re, now + DAY + 4), vec![(None, old)], "and it goes again after a day");
        o.cleanup();
    }

    /// The update went on a live link, and E stops before it sees that the link was dead: N was off
    /// already. At its next start E knows of no link that carried it, so it goes as bundles, at once
    /// and not after a day: until then N knows of no block. Those stay in the outbox, so the start
    /// after that sends none again. (The simulator's `a_device_that_was_away_…`, once in ten runs.)
    #[test]
    fn what_went_on_a_link_only_goes_again_after_a_stop() {
        let mut o = linked("lag-stop", 408);
        let (nd, old) = (o.n.device.device_id, standing(&o.store_n, &o.n).0);
        let now = T0 + DAY;
        let mut re = Repair::new(&o.store_e, now);
        re.own_node(nd, NODE_N, now);
        re.link_up(7, NODE_N, now);
        block(&mut o.store_e, &o.e, &X, now, &mut o.rng);
        let mut go = |re: &mut Repair, t: u64| {
            let s = step(&mut o.store_e, &o.e, &mut o.dev_e, re, t, &mut o.rng);
            s.aks.iter().map(|u| (u.link, *u.tag_key.expose_secret())).collect::<Vec<_>>()
        };
        assert_eq!(go(&mut re, now), vec![(Some(7), old)], "control: on the link alone");
        let fresh = |now: u64, o: &hp_store::Store| Repair::new(o, now);
        drop(go);
        let mut re = fresh(now + 1_000, &o.store_e);
        let mut go = |re: &mut Repair, t: u64| {
            let s = step(&mut o.store_e, &o.e, &mut o.dev_e, re, t, &mut o.rng);
            s.aks.iter().map(|u| (u.link, *u.tag_key.expose_secret())).collect::<Vec<_>>()
        };
        assert_eq!(go(&mut re, now + 1_000), vec![(None, old)], "after the stop");
        assert!(go(&mut re, now + 1_001).is_empty(), "once");
        drop(go);
        let mut re = fresh(now + 2_000, &o.store_e);
        let s = step(&mut o.store_e, &o.e, &mut o.dev_e, &mut re, now + 2_000, &mut o.rng);
        assert!(s.aks.is_empty(), "its bundles are still in the outbox");
        o.cleanup();
    }

    /// N shows again and again that it holds another set, as a device that refuses the new one
    /// would: E sends it once more for that, not at every answer, and then once a day.
    #[test]
    fn a_device_that_never_takes_the_set_is_sent_it_once_a_day() {
        let mut o = linked("lag-never", 407);
        let (own, nd) = (o.e.account_id, o.n.device.device_id);
        let now = T0 + DAY;
        // N's own op for the set it knows, so that its digest names it
        set_op(&mut o.store_n, &o.n, now, &mut o.rng);
        block(&mut o.store_e, &o.e, &X, now, &mut o.rng);
        let hk = syncstore::hash_key(&o.store_n).unwrap().unwrap();
        let own_n = OwnDevices::load(&o.store_n, &o.n).unwrap();
        let digest = syncstore::digest_op(&o.store_n, &hk, &own_n).unwrap().unwrap().encode().unwrap().to_vec();
        let mut re = Repair::new(&o.store_e, now);
        let mut sends = Vec::new();
        for day in 0..3 {
            let mut n = 0;
            for i in 0..50 {
                n += step(&mut o.store_e, &o.e, &mut o.dev_e, &mut re, now + day * DAY + i, &mut o.rng).aks.len();
                re.heard(nd, digest.clone());
            }
            sends.push(n);
        }
        assert_eq!(sends[0], 2, "the first send, and one more for the answer");
        assert!(sends[1..].iter().all(|n| (1..=2).contains(n)), "{sends:?}");
        assert_eq!(behind(&o.store_e).len(), 1);
        let _ = own;
        o.cleanup();
    }

    /// A revocation while N is behind. R's old key goes with it. N gets the manifest that drops R
    /// with the new set, since the set can't stand without it. While N has only the set, it passes
    /// it on to nobody: its own manifest still lists R. Once it has both, R is no longer listed.
    #[test]
    fn a_revoked_device_never_gets_the_new_set_from_a_device_that_was_behind() {
        let mut o = linked("lag-revoke", 405);
        let own = o.e.account_id;
        let nd = o.n.device.device_id;
        let keys = o.e.aik(&o.store_e, &mut o.vault_e, &mut NoAuth).unwrap();
        let rk = DeviceKeys::generate(&mut TestRng::seeded(171), &[]);
        let rd = rk.device_id;
        let (r_rec, _) = create_spk(&rk.dsk, rd, 1, T0 / 1000, &mut o.rng).unwrap();
        let r_entry = Account { account_id: own, aik_pub: keys.aik_pub.clone(), device: rk, display_name: String::new() }.device_entry(3);
        let (cur, _) = account::load_manifest(&o.store_e, &own).unwrap().unwrap();
        let mut devs = cur.devices.clone();
        devs.push(r_entry);
        let m3 = build_manifest(&keys.aik, devs, vec![], cur.version, 1, &mut o.rng).unwrap();
        for s in [&mut o.store_e, &mut o.store_n] {
            account::accept_manifest(s, &m3, Some(&own), T0).unwrap();
            account::accept_prekey(s, &own, &r_rec, T0).unwrap();
        }
        o.dev_n.known = super::known_devices(&o.store_n, &own, &o.dev_n);
        let to_r = o.dev_n.known.iter().find(|k| k.device_id == rd).cloned().unwrap();
        o.dev_n.setup(&to_r, None, T0, &mut o.rng).unwrap();
        let old = standing(&o.store_n, &o.n).0;

        // a block: both are behind; then R is revoked
        let now = T0 + DAY;
        block(&mut o.store_e, &o.e, &X, now, &mut o.rng);
        let mut both = vec![(nd, old), (rd, old)];
        both.sort_unstable();
        assert_eq!(behind(&o.store_e), both);
        let r = account::revoke_device(&mut o.store_e, &o.e, &keys, &rd, now + 60_000, &mut o.rng).unwrap();
        assert_eq!(behind(&o.store_e), vec![(nd, old)], "nothing is kept for R");
        // R1: not before the manifest's commit
        let mut re = Repair::new(&o.store_e, now);
        let t = now + 60_001;
        let wait = re.step(&mut o.store_e, &o.e, &mut o.dev_e, true, t, &mut o.rng);
        assert!(wait.aks.is_empty() && wait.evs.is_empty());
        set_op(&mut o.store_e, &o.e, t, &mut o.rng);
        let s = step(&mut o.store_e, &o.e, &mut o.dev_e, &mut re, t, &mut o.rng);
        assert_eq!(s.aks.iter().map(|u| u.device).collect::<Vec<_>>(), vec![nd]);

        // the manifest that the set names comes first in the send; N hears both, and the set waits
        // for the manifest: N still stands on the old one, and shows E nothing yet
        let mut rn = Repair::new(&o.store_n, t);
        let got = o.deliver_n(&s.aks[0].evs, t);
        let kinds: Vec<u8> = got.iter().filter_map(|e| if let SEv::Control { ctype, .. } = e { Some(*ctype) } else { None }).collect();
        assert_eq!(kinds, vec![ctype::MANIFEST, ctype::SYNC]);
        hear(&mut rn, &own, got);
        let s = step(&mut o.store_n, &o.n, &mut o.dev_n, &mut rn, t, &mut o.rng);
        assert_eq!(standing(&o.store_n, &o.n).0, old);
        assert!(syncstore::aks_waits(o.store_n.conn(), &own).unwrap());
        // R is behind it now, by N's manifest, and N holds the set back
        assert_eq!(behind(&o.store_n), vec![(rd, old)]);
        assert!(s.aks.is_empty(), "the revoked device gets no new key");
        assert!(s.evs.is_empty(), "no digest before the set stands");
        assert!(step(&mut o.store_n, &o.n, &mut o.dev_n, &mut rn, t + 8 * DAY, &mut o.rng).aks.is_empty());
        // the manifest is taken: the set stands, R is gone, and N shows E that it holds the set
        account::accept_manifest(&mut o.store_n, &r.manifest, Some(&own), t).unwrap();
        o.dev_n.forget_device(&own, &rd);
        assert!(behind(&o.store_n).is_empty(), "the old key kept for R goes with it");
        assert_eq!(standing(&o.store_n, &o.n), standing(&o.store_e, &o.e));
        settle(&mut o, &mut re, &mut rn, t + 1);
        assert!(behind(&o.store_e).is_empty());
        assert!(blocked(&o.store_n, &X), "what waited followed");
        o.cleanup();
    }

    /// A copy of an older set that was under way for long changes nothing for a device that has
    /// confirmed: otherwise it would be addressed under a key it may not listen on any more.
    #[test]
    fn a_late_copy_of_an_older_set_does_not_put_a_device_behind_again() {
        let mut o = linked("lag-late", 406);
        let (own, nd) = (o.e.account_id, o.n.device.device_id);
        let now = T0 + DAY;
        block(&mut o.store_e, &o.e, &X, now, &mut o.rng);
        let older = syncstore::rebuild(&o.store_e, sync_kind::AKS_UPDATE, &own).unwrap().unwrap();
        block(&mut o.store_e, &o.e, &Y, now + DAY, &mut o.rng);
        let (mut re, mut rn) = (Repair::new(&o.store_e, now + DAY), Repair::new(&o.store_n, now + DAY));
        settle(&mut o, &mut re, &mut rn, now + DAY);
        assert!(behind(&o.store_e).is_empty());
        let SyncBody::AksUpdate(_) = &older.body else { panic!() };
        re.heard(nd, older.encode().unwrap().to_vec());
        step(&mut o.store_e, &o.e, &mut o.dev_e, &mut re, now + DAY + 1, &mut o.rng);
        assert!(behind(&o.store_e).is_empty());
        assert_eq!(standing(&o.store_e, &o.e), standing(&o.store_n, &o.n));
        o.cleanup();
    }
}

/// A forgotten account's held setups (M5a §2.5 step 6) go with its sessions, also those of
/// devices there is no session with: at every way a contact goes that does not block it. The
/// account may stay in `known` (the inviter of a join under way, from its bundle), so the next
/// `open_held_setups` alone does not drop them. A finished join by its invite goes too, also when
/// it is blocked, so its inviter's device is known no more; one under way goes on.
#[cfg(test)]
mod forget_hold_tests {
    use super::block_op_tests::start;
    use super::own_fixture::{linked, Own, B, BD, T0};
    use super::{ctype, run_upkeep, Engine, IdOp};
    use crate::api::{Command, ConvId};
    use crate::repair::Repair;
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
    use hp_identity::{account, Account};
    use hp_platform::{InMemoryVault, NoAuth};
    use hp_session::{Device, Event as SEv, Known};
    use hp_store::sql::params;
    use hp_store::Store;
    use hp_wire::sync::SyncBody;
    use hp_wire::{InviteBundle, InviteKind};

    const C: [u8; 32] = [0xC; 32];
    const HELD_B: u64 = 1_000;
    const HELD_C: u64 = 2_000;

    fn device(i: u8, account: [u8; 32]) -> Device {
        Device::new(account, [i; 16], XWingSecretKey::from_seed(SecretBytes::from_array([i + 1; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([i + 2; 32])))
    }

    fn known(d: &Device) -> Known {
        let (spk_id, spk_pub) = d.spk_public();
        Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
    }

    /// The finished join to `d`'s account by its invite: the bundle names `d`.
    fn joined(s: &Store, d: &Device) {
        let k = known(d);
        let b = InviteBundle {
            kind: InviteKind::SingleUse,
            account_id: d.account,
            aik_pub: Box::new([0; hp_wire::consts::AIK_PUBLIC_KEY_LEN]),
            device_id: d.device_id,
            dik_pub: Box::new(*k.dik_pub.as_bytes()),
            prekey_id: k.spk_id,
            prekey_created_at: T0 / 1000,
            prekey_pub: Box::new(*k.spk_pub.as_bytes()),
            min_work: 0,
            name: Vec::new(),
            mbox_count: 0,
            mbox_first_epoch: 0,
            mbox_tags: Box::new([[[0; 8]; 5]; 8]),
        };
        s.conn()
            .execute("INSERT INTO joining (inviter_account, link_sealed, reply_tag, state, bundle, created_ms) VALUES (?1, x'00', zeroblob(8), 4, ?2, ?3)", params![&d.account[..], b.encode().unwrap(), T0 as i64])
            .unwrap();
    }

    /// The setup envelopes of a new device `i` of `account`, which no manifest lists, to `to`.
    fn setup_of(i: u8, account: [u8; 32], to: &Known, rng: &mut TestRng) -> Vec<SEv> {
        let mut d = device(i, account);
        d.known = vec![to.clone()];
        d.setup(to, None, T0, rng).unwrap()
    }

    fn deliver(dev: &mut Device, tag0: u64, evs: &[SEv], now: u64, rng: &mut TestRng) -> Vec<&'static str> {
        let mut got = Vec::new();
        for (i, e) in evs.iter().enumerate() {
            if let SEv::Emit { envelope, .. } = e {
                got.extend(dev.deliver(tag0 + i as u64, envelope, now, rng));
            }
        }
        got.iter().filter_map(|e| if let SEv::Recv { result, .. } = e { Some(*result) } else { None }).collect()
    }

    fn held_rows(s: &Store) -> i64 {
        s.conn().query_row("SELECT count(*) FROM held_setup", [], |r| r.get(0)).unwrap()
    }

    fn cleanup(eng: Engine, rt: tokio::runtime::Runtime, dirs: [std::path::PathBuf; 2]) {
        drop(eng);
        drop(rt);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// Contact B, joined by its invite, is removed on own device N; E holds a setup of a device of
    /// B it has no session with, and one of a device of C. B's goes with the removal, memory and
    /// row, in the commit that follows; C's stays and opens once C's device is listed.
    #[test]
    fn a_contact_removed_on_an_own_device_takes_its_held_setups_and_no_other() {
        let o = linked("fh-sync", 91);
        let Own { dirs, vault_e, mut store_e, e, mut dev_e, mut store_n, n, mut dev_n, mut rng, .. } = o;
        store_e.conn().execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'C', 'c', 0)", params![&C[..]]).unwrap();
        joined(&store_e, &device(3, B));
        joined(&store_e, &device(5, C));
        let to_e = known(&dev_e);
        dev_e.known.push(known(&device(5, C)));
        let (from_b, from_c) = (setup_of(7, B, &to_e, &mut rng), setup_of(8, C, &to_e, &mut rng));
        assert_eq!(deliver(&mut dev_e, HELD_B, &from_b, T0, &mut rng).last(), Some(&"held"));
        assert_eq!(deliver(&mut dev_e, HELD_C, &from_c, T0, &mut rng).last(), Some(&"held"));
        hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
        let own = e.account_id;
        drop((store_e, dev_e));
        let now = T0 + 1_000;
        let (mut eng, rt, _evr) = start(&dirs[0], Box::new(vault_e), now);
        assert_eq!(eng.live.as_ref().unwrap().dev.held_setups(), 2, "both survive the start");
        assert_eq!(held_rows(&eng.live.as_ref().unwrap().store), 2);

        // N removes B; its op reaches E in their session
        let mut rn = Repair::new(&store_n, T0);
        rn.made(&mut store_n, &n, SyncBody::ContactRemoved { account_id: B }, now, &mut rng);
        let sn = rn.step(&mut store_n, &n, &mut dev_n, false, now, &mut rng);
        let ev = eng.ev.clone();
        let live = eng.live.as_mut().unwrap();
        for (i, x) in sn.evs.iter().enumerate() {
            if let SEv::Emit { envelope, to } = x
                && to.is_none_or(|t| t.account == own)
            {
                let out = live.dev.deliver(3_000 + i as u64, envelope, now, &mut rng);
                live.session_events(out, &ev, now);
            }
        }
        assert!(live.repair_step(now, &mut rng, &ev), "the contacts changed");
        assert_eq!(hp_identity::account::contact_state(&live.store, &B).unwrap(), None, "B is removed on E");
        eng.refresh_contacts();
        assert_eq!(eng.live.as_ref().unwrap().dev.held_setups(), 1, "B's held setup went with B");
        eng.commit_and_release();
        let live = eng.live.as_mut().unwrap();
        assert_eq!(held_rows(&live.store), 1, "its row too");

        live.dev.known.push(known(&device(8, C)));
        let evs = live.dev.open_held_setups(now, &mut rng);
        assert!(evs.iter().any(|e| matches!(e, SEv::Recv { result: "ok", .. })), "C's opens");
        assert!(live.dev.active_session(&C, &[8; 16]).is_some() && live.dev.held_setups() == 0);
        cleanup(eng, rt, dirs);
    }

    /// A provisional contact past its lifetime (M1a §6.9): the held setup of another device of it
    /// goes in the upkeep that drops it.
    #[test]
    fn a_provisional_contact_that_lapses_takes_its_held_setups() {
        let mut o = linked("fh-prov", 92);
        o.store_e.conn().execute("UPDATE contact SET provisional = 1, provisional_until_ms = ?1", [T0 as i64 + 1]).unwrap();
        let to_e = known(&o.dev_e);
        let (from_b, from_own) = (setup_of(7, B, &to_e, &mut o.rng), setup_of(9, o.e.account_id, &to_e, &mut o.rng));
        assert_eq!(deliver(&mut o.dev_e, HELD_B, &from_b, T0, &mut o.rng).last(), Some(&"held"));
        assert_eq!(deliver(&mut o.dev_e, HELD_C, &from_own, T0, &mut o.rng).last(), Some(&"held"));
        let u = run_upkeep(&mut o.store_e, &o.e, &mut o.dev_e, T0 + 2, &mut o.rng);
        assert_eq!(u.dropped, vec![B]);
        assert_eq!(o.dev_e.held_setups(), 1, "only the own account's is left");
        o.cleanup();
    }

    /// A provisional contact whose manifest does not fit its claim (M1a §6.9) is dropped, and its
    /// held setups with it.
    #[test]
    fn a_provisional_contact_that_is_refused_takes_its_held_setups() {
        let o = linked("fh-claim", 93);
        let Own { dirs, vault_e, mut store_e, mut dev_e, mut rng, .. } = o;
        store_e
            .conn()
            .execute("UPDATE contact SET provisional = 1, provisional_until_ms = ?1, claimed_device_id = ?2, claimed_dik_hash = zeroblob(16)", params![T0 as i64 + 600_000, &BD[..]])
            .unwrap();
        let from_b = setup_of(7, B, &known(&dev_e), &mut rng);
        assert_eq!(deliver(&mut dev_e, HELD_B, &from_b, T0, &mut rng).last(), Some(&"held"));
        hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop((store_e, dev_e));
        let now = T0 + 1_000;
        let (mut eng, rt, _evr) = start(&dirs[0], Box::new(vault_e), now);
        let ev = eng.ev.clone();
        let live = eng.live.as_mut().unwrap();
        assert_eq!(live.dev.held_setups(), 1);
        live.identity_op(IdOp::Control(B, ctype::MANIFEST, zeroize::Zeroizing::new(b"not a manifest".to_vec()), Some(BD)), now, &mut rng, &ev);
        assert_eq!(hp_identity::account::contact_state(&live.store, &B).unwrap(), None, "B is dropped");
        assert_eq!(live.dev.held_setups(), 0, "and its held setup");
        eng.commit_and_release();
        assert_eq!(held_rows(&eng.live.as_ref().unwrap().store), 0, "and the row");
        cleanup(eng, rt, dirs);
    }

    /// P's invite as E takes it: the link and the sealed bundle.
    fn invite_of(sp: &mut Store, p: &Account, rng: &mut TestRng) -> (hp_wire::Invite, Vec<u8>) {
        let (id, link) = account::create_invite(sp, p, InviteKind::SingleUse, account::InviteOptions::default(), T0, rng).unwrap();
        let sealed = account::invite_bundle_sealed(sp, id).unwrap();
        (link, sealed)
    }

    /// The setup envelopes of `p`'s own device to `to`, by its real identity key.
    fn setup_from(p: &Account, to: &Known, now: u64, rng: &mut TestRng) -> Vec<SEv> {
        let mut d = Device::new(p.account_id, p.device.device_id, XWingSecretKey::from_seed(SecretBytes::from_array(*p.device.dik.expose_seed())), 1, XwhSecretKey::from_seed(SecretBytes::from_array([9; 32])));
        d.known = vec![to.clone()];
        d.setup(to, None, now, rng).unwrap()
    }

    /// The state of the join by `acc`'s invite, if its row is there.
    fn join_state(s: &Store, acc: &[u8; 32]) -> Option<i64> {
        s.conn().query_row("SELECT state FROM joining WHERE inviter_account = ?1", [&acc[..]], |r| r.get(0)).ok()
    }

    /// Own device N.
    struct OnN {
        store: Store,
        account: Account,
        dev: Device,
        repair: Repair,
    }

    fn removed_on_n(eng: &mut Engine, n: &mut OnN, acc: [u8; 32], now: u64, rng: &mut TestRng) {
        op_on_n(eng, n, SyncBody::ContactRemoved { account_id: acc }, now, rng);
    }

    /// N's op `body` (a removal, a block, an unblock) reaches E's engine in their session, and E
    /// follows, as in a step.
    fn op_on_n(eng: &mut Engine, n: &mut OnN, body: SyncBody, now: u64, rng: &mut TestRng) {
        let changed = !matches!(body, SyncBody::Unblock { .. });
        n.repair.made(&mut n.store, &n.account, body, now, rng);
        let st = n.repair.step(&mut n.store, &n.account, &mut n.dev, false, now, rng);
        // as the commit does: the op left
        let sent = n.repair.take_sent();
        n.store.transaction(|tx, _| Ok(Repair::clear(tx, &sent)?)).unwrap();
        n.repair.committed();
        let ev = eng.ev.clone();
        let live = eng.live.as_mut().unwrap();
        let own = live.account.account_id;
        for x in &st.evs {
            if let SEv::Emit { envelope, to } = x
                && to.is_none_or(|t| t.account == own)
            {
                live.next_tag += 1;
                let out = live.dev.deliver(live.next_tag, envelope, now, rng);
                live.session_events(out, &ev, now);
            }
        }
        assert_eq!(live.repair_step(now, rng, &ev), changed, "whether the contacts changed");
        eng.refresh_contacts();
        eng.refresh_extra_tags();
        eng.commit_and_release();
    }

    fn lists(eng: &Engine, acc: &[u8; 32]) -> bool {
        eng.live.as_ref().unwrap().dev.known.iter().any(|k| &k.account == acc)
    }

    /// Contact P, joined by its invite, is removed: the finished join goes with it, so `known`
    /// loses P at once and after a restart, and a setup from P's device neither opens nor waits.
    /// A new invite of P is then joined as the first was. That join is under way when another
    /// removal of P arrives: it goes on, its session kept, and makes P a contact, whose device's
    /// setup opens.
    #[test]
    fn a_removed_inviter_opens_nothing_and_can_be_joined_again() {
        let o = linked("fh-again", 94);
        let Own { dirs, vault_e, mut store_e, mut dev_e, store_n, n, dev_n, mut rng, .. } = o;
        let dir_p = std::env::temp_dir().join(format!("hp-node-fh-again-p-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir_p);
        let mut vault_p = InMemoryVault::new(&mut rng);
        let (mut store_p, p) = Account::create(&dir_p, &mut vault_p, &mut NoAuth, &mut rng, T0, "P").unwrap();
        let (pa, pd) = (p.account_id, p.device.device_id);
        let to_e = known(&dev_e);

        // the finished join by P's first invite: the bundle, the contact, the manifest
        let (link, sealed) = invite_of(&mut store_p, &p, &mut rng);
        let bundle = account::open_link_bundle(&link, &sealed, T0).unwrap().bundle.encode().unwrap();
        let ls = store_e.sealer().seal(&mut rng, "joining", "link_sealed", &pa, link.to_link().unwrap().as_bytes()).unwrap();
        store_e
            .conn()
            .execute("INSERT INTO joining (inviter_account, link_sealed, reply_tag, state, bundle, created_ms) VALUES (?1, ?2, zeroblob(8), 4, ?3, ?4)", params![&pa[..], ls, bundle, T0 as i64])
            .unwrap();
        let aks = account::own_aks(&store_p, &p).unwrap();
        account::accept_contact_aks(&mut store_e, &pa, "P", &aks, Some(pd), T0, &mut rng).unwrap();
        let (_, m) = account::load_manifest(&store_p, &pa).unwrap().unwrap();
        account::accept_manifest(&mut store_e, &m, Some(&pa), T0).unwrap();
        hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop((store_e, dev_e));
        let now = T0 + 1_000;
        let (mut eng, rt, _evr) = start(&dirs[0], Box::new(vault_e), now);
        assert!(lists(&eng, &pa));

        let mut n = OnN { repair: Repair::new(&store_n, T0), store: store_n, account: n, dev: dev_n };
        // N knows of P: a removal by a device that has not heard of the adding deletes nothing
        {
            use hp_identity::syncstore;
            let e = eng.live.as_ref().unwrap();
            let hk = syncstore::hash_key(&n.store).unwrap().unwrap();
            let own = syncstore::OwnDevices::load(&n.store, &n.account).unwrap();
            for w in syncstore::waiting(&e.store, &n.account.device.device_id).unwrap() {
                let op = w.op.expect("rebuilt").encode().unwrap();
                syncstore::receive(&mut n.store, &hk, &own, &mut hp_identity::syncrepair::RepairMemory::default(), e.account.device.device_id, &op, None, now, &mut rng).unwrap();
            }
        }
        assert!(account::contact_state(&n.store, &pa).unwrap().is_some());
        removed_on_n(&mut eng, &mut n, pa, now, &mut rng);
        assert_eq!(join_state(&eng.live.as_ref().unwrap().store, &pa), None, "the finished join went with P");
        assert!(!lists(&eng, &pa), "and P is not known");
        assert!(!eng.live.as_ref().unwrap().contacts.contains_key(&pa));
        let evs = setup_from(&p, &to_e, now, &mut rng);
        assert_eq!(deliver(&mut eng.live.as_mut().unwrap().dev, 5_000, &evs, now, &mut rng).last(), Some(&"UnknownInitiator"));
        assert_eq!(eng.live.as_ref().unwrap().dev.held_setups(), 0);
        let vault = std::mem::replace(&mut eng.plat.vault, Box::new(InMemoryVault::new(&mut rng)));
        drop((eng, rt));

        let (mut eng, rt, _evr) = start(&dirs[0], vault, now + 1);
        assert!(!lists(&eng, &pa), "nor after a restart");
        let evs = setup_from(&p, &to_e, now, &mut rng);
        assert_eq!(deliver(&mut eng.live.as_mut().unwrap().dev, 5_100, &evs, now, &mut rng).last(), Some(&"UnknownInitiator"));

        // a new invite: a removal while the join waits for the bundle does not end it
        let (link, sealed) = invite_of(&mut store_p, &p, &mut rng);
        eng.command(1, Command::OpenInvite { link: link.to_link().unwrap() });
        removed_on_n(&mut eng, &mut n, pa, now + 2, &mut rng);
        assert_eq!(join_state(&eng.live.as_ref().unwrap().store, &pa), Some(1));
        // the request goes
        let ev = eng.ev.clone();
        let live = eng.live.as_mut().unwrap();
        live.identity_op(IdOp::Bundle(sealed), now + 3, &mut rng, &ev);
        let j = live.request_jobs.pop().unwrap();
        let (req, _) = hp_identity::invite::build_request_on(j.kind, j.invite_tag, j.work, j.setup, 1).unwrap();
        assert!(live.identity_op(IdOp::RequestBuilt(pa, j.build, Some(req)), now + 3, &mut rng, &ev));
        eng.refresh_contacts();
        eng.commit_and_release();
        let live = eng.live.as_ref().unwrap();
        assert_eq!(join_state(&live.store, &pa), Some(2));
        let sid = live.dev.active_session(&pa, &pd).expect("the request's session");
        let number = |live: &super::Live| {
            let row: i64 = live.store.conn().query_row("SELECT highest FROM session_number WHERE account_id = ?1", [&pa[..]], |r| r.get(0)).unwrap();
            (live.dev.highest_number(&pa, &pd), row as u64)
        };
        let kept = number(live);
        assert!(kept.0 > 0 && kept.0 == kept.1);
        // nor does one while the request is out: its session is the way P answers
        removed_on_n(&mut eng, &mut n, pa, now + 4, &mut rng);
        let live = eng.live.as_ref().unwrap();
        assert_eq!(join_state(&live.store, &pa), Some(2));
        assert_eq!(live.dev.active_session(&pa, &pd), Some(sid), "the join's session is kept");
        let rows: i64 = live.store.conn().query_row("SELECT count(*) FROM session WHERE peer_account_id = ?1", [&pa[..]], |r| r.get(0)).unwrap();
        assert_eq!(rows, 1, "and its row");
        assert_eq!(number(live), kept, "and its number (M1b §3.7 rule 1)");
        assert!(lists(&eng, &pa), "the inviter is known while the join lasts");
        // P's address key set ends the join: a contact again
        let live = eng.live.as_mut().unwrap();
        live.identity_op(IdOp::Control(pa, ctype::ADDRESS_KEY_SET, zeroize::Zeroizing::new(aks.encode().unwrap().to_vec()), Some(pd)), now + 5, &mut rng, &ev);
        assert_eq!(join_state(&live.store, &pa), Some(4));
        assert_eq!(account::contact_state(&live.store, &pa).unwrap(), Some(false));
        // it came ahead of P's acknowledgement: an answer too, so P gets this account's identity
        let own = live.account.account_id;
        let sent: std::collections::BTreeSet<u8> = live.dev.graphs[&pa].nodes.values().filter(|n| n.sender_account == own).map(|n| hp_wire::session::ContentObject::decode(&n.content).unwrap().ctype).collect();
        assert!([ctype::MANIFEST, ctype::PREKEY, ctype::ADDRESS_KEY_SET].iter().all(|c| sent.contains(c)), "{sent:?}");
        eng.refresh_contacts();
        let evs = setup_from(&p, &to_e, now + 5, &mut rng);
        assert_eq!(deliver(&mut eng.live.as_mut().unwrap().dev, 5_200, &evs, now + 5, &mut rng).last(), Some(&"ok"));
        drop((store_p, vault_p));
        let _ = std::fs::remove_dir_all(&dir_p);
        cleanup(eng, rt, dirs);
    }

    /// A first message to an inviter who was a contact before (its conversation is still here) waits
    /// for the join as any first message does. It used to be stored as sent with no session to
    /// send it in, and was lost.
    #[test]
    fn a_first_message_to_a_former_contact_waits_for_the_new_join() {
        let o = linked("fh-former", 98);
        let Own { dirs, vault_e, store_e, dev_e, mut rng, .. } = o;
        let dir_p = std::env::temp_dir().join(format!("hp-node-fh-former-p-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir_p);
        let mut vault_p = InMemoryVault::new(&mut rng);
        let (mut store_p, p) = Account::create(&dir_p, &mut vault_p, &mut NoAuth, &mut rng, T0, "P").unwrap();
        let conv = ConvId(super::conv_of(&p.account_id));
        store_e.conn().execute("INSERT INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&conv.0[..], &p.account_id[..]]).unwrap();
        drop((store_e, dev_e));
        let (mut eng, rt, _evr) = start(&dirs[0], Box::new(vault_e), T0 + 1_000);
        let (link, _) = invite_of(&mut store_p, &p, &mut rng);
        eng.command(1, Command::OpenInvite { link: link.to_link().unwrap() });
        eng.command(2, Command::SendText { conv, text: "hi again".into(), reply_to: None, preview: None });
        let live = eng.live.as_ref().unwrap();
        assert_eq!(live.store.conn().query_row("SELECT count(*) FROM join_queue", [], |r| r.get::<_, i64>(0)).unwrap(), 1, "it waits for the join");
        assert!(live.arrivals.is_empty(), "and is not stored as sent");
        drop((store_p, vault_p));
        let _ = std::fs::remove_dir_all(&dir_p);
        cleanup(eng, rt, dirs);
    }

    /// The late stamps wait for a first contact's whole request, from its own proof of work to its
    /// last fragment. Between the two the request goes through two steps of the engine (its rows are
    /// queued, then stored), and the late stamps' worker once got in there: eight stamps on a PC
    /// that makes one in 20 ms.
    #[test]
    fn late_stamps_wait_for_the_whole_of_a_request() {
        let o = linked("fh-latereq", 98);
        let Own { dirs, vault_e, mut store_e, mut dev_e, mut rng, .. } = o;
        hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop((store_e, dev_e));
        let dir_p = std::env::temp_dir().join(format!("hp-node-fh-latereq-p-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir_p);
        let mut vault_p = InMemoryVault::new(&mut rng);
        let (mut store_p, p) = Account::create(&dir_p, &mut vault_p, &mut NoAuth, &mut rng, T0, "P").unwrap();
        let (mut eng, rt, _evr) = start(&dirs[0], Box::new(vault_e), T0 + 1_000);
        let (tx, mut inputs) = tokio::sync::mpsc::unbounded_channel();
        eng.me = tx;
        let (link, sealed) = invite_of(&mut store_p, &p, &mut rng);
        eng.command(1, Command::OpenInvite { link: link.to_link().unwrap() });
        eng.live.as_mut().unwrap().identity.push(IdOp::Bundle(sealed));
        eng.live.as_mut().unwrap().dirty = true;
        let late = eng.live.as_ref().unwrap().late.clone();
        assert_eq!(late.open(), 0);
        eng.commit_and_release();
        assert!(late.open() > 0, "the request's own proof is being made");
        let fragments = |eng: &Engine| -> (i64, i64) { eng.live.as_ref().unwrap().store.conn().query_row("SELECT count(*), count(bundle) FROM outbox WHERE kind = 2", [], |r| Ok((r.get(0)?, r.get(1)?))).unwrap() };
        let end = std::time::Instant::now() + std::time::Duration::from_secs(900);
        // held back; or every fragment has its postage: it is stored, in the step under way (`built`),
        // in line for the engine, or the last one just about to be. (A fast PC mints all of them
        // before the engine has stored the first few.) What is open is read before what is in line
        let held = |inputs: &tokio::sync::mpsc::UnboundedReceiver<super::EngineInput>, last: (i64, i64), built: i64| late.open() > 0 || last.0 > 0 && last.1 + built + inputs.len() as i64 + 1 >= last.0;
        let (mut proof, mut last) = (false, (0, 0));
        while last.0 == 0 || last.0 > last.1 {
            assert!(std::time::Instant::now() < end, "proof {proof}, fragments {last:?}");
            let Ok(i) = inputs.try_recv() else {
                std::thread::sleep(std::time::Duration::from_millis(5));
                continue;
            };
            proof |= matches!(i, super::EngineInput::FirstRequestBuilt(..));
            // until the last fragment has its postage, the late stamps wait: before and after each
            // step of the engine
            let built = i64::from(matches!(&i, super::EngineInput::Built(_)));
            assert!(held(&inputs, last, built), "before a step: proof {proof}, fragments {last:?}");
            eng.input(i);
            assert!(held(&inputs, last, built), "in a step: proof {proof}, fragments {last:?}");
            eng.commit_and_release();
            last = fragments(&eng);
            assert!(held(&inputs, last, 0), "after a step: proof {proof}, fragments {last:?}, {} in line", inputs.len());
        }
        assert!(proof && last.0 > 1);
        // and no longer than that
        while let Ok(i) = inputs.try_recv() {
            eng.input(i);
            eng.commit_and_release();
        }
        assert!(eng.live.as_ref().unwrap().request_first.is_empty(), "nothing is held back for a request that is out");
        drop((store_p, vault_p));
        let _ = std::fs::remove_dir_all(&dir_p);
        cleanup(eng, rt, dirs);
    }

    /// M1a §6.9: whatever this device writes first to the inviter, its manifest goes ahead of it, also
    /// when it is written after the request has gone, as people do: the inviter shows nothing before the
    /// manifest, and this device may be away by then (HLD §16, M4). Once, and over a restart too. Only
    /// what was written before the request went had it (the simulator's
    /// `offline_first_contact_single_use`, once in a hundred runs).
    #[test]
    fn a_first_message_after_the_request_takes_the_manifest_ahead_too() {
        for (seed, restart) in [(98, false), (99, true)] {
            let o = linked(&format!("fh-firstlate-{restart}"), seed);
            let Own { dirs, vault_e, mut store_e, mut dev_e, mut rng, .. } = o;
            hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
            drop((store_e, dev_e));
            let dir_p = std::env::temp_dir().join(format!("hp-node-fh-firstlate-{restart}-p-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir_p);
            let mut vault_p = InMemoryVault::new(&mut rng);
            let (mut store_p, p) = Account::create(&dir_p, &mut vault_p, &mut NoAuth, &mut rng, T0, "P").unwrap();
            let pa = p.account_id;
            let conv = ConvId(super::conv_of(&pa));
            let now = T0 + 1_000;
            let (mut eng, mut rt, _evr) = start(&dirs[0], Box::new(vault_e), now);
            let ev = eng.ev.clone();
            let (link, sealed) = invite_of(&mut store_p, &p, &mut rng);
            eng.command(1, Command::OpenInvite { link: link.to_link().unwrap() });
            let live = eng.live.as_mut().unwrap();
            live.identity_op(IdOp::Bundle(sealed), now, &mut rng, &ev);
            let (build, req) = {
                let j = live.request_jobs.first().unwrap();
                (j.build, hp_identity::invite::build_request_on(j.kind, j.invite_tag, j.work, j.setup.clone(), 1).unwrap().0)
            };
            live.request_jobs.clear();
            assert!(live.identity_op(IdOp::RequestBuilt(pa, build, Some(req)), now, &mut rng, &ev));
            assert_eq!(join_state(&live.store, &pa), Some(2), "control: the request is out");
            live.dirty = true;
            eng.refresh_contacts();
            eng.commit_and_release();
            // what this device wrote to P, in the order of the conversation
            let wrote = |eng: &Engine| -> Vec<u8> {
                let g = &eng.live.as_ref().unwrap().dev.graphs;
                g.get(&pa).map(|g| g.order().iter().map(|id| hp_wire::session::ContentObject::decode(&g.nodes[id].content).unwrap().ctype).collect()).unwrap_or_default()
            };
            assert_eq!(wrote(&eng), Vec::<u8>::new(), "control: nothing written yet");
            eng.command(2, Command::SendText { conv, text: "hi".into(), reply_to: None, preview: None });
            eng.live.as_mut().unwrap().dirty = true;
            eng.commit_and_release();
            assert_eq!(wrote(&eng), [ctype::MANIFEST, ctype::TEXT], "restart {restart}");
            if restart {
                let Engine { plat, live, .. } = eng;
                drop(live);
                let (e, r, _) = start(&dirs[0], plat.vault, now + 1_000);
                drop(std::mem::replace(&mut rt, r));
                eng = e;
                eng.refresh_contacts();
            }
            eng.command(3, Command::SendText { conv, text: "are you there?".into(), reply_to: None, preview: None });
            eng.live.as_mut().unwrap().dirty = true;
            eng.commit_and_release();
            assert_eq!(wrote(&eng), [ctype::MANIFEST, ctype::TEXT, ctype::TEXT], "restart {restart}: the manifest once");
            // all of it can leave: each row has an address
            let n: i64 = eng.live.as_ref().unwrap().store.conn().query_row("SELECT count(*) FROM outbox WHERE to_account = ?1", [&pa[..]], |r| r.get(0)).unwrap();
            assert!(n > 40, "restart {restart}: {n} rows");
            drop((eng, rt));
            for d in dirs.iter().chain([&dir_p]) {
                let _ = std::fs::remove_dir_all(d);
            }
        }
    }

    /// A join under way ends with a block of the inviter (orch's ruling, 2026-12-23), made here or
    /// on own device N: at every stage nothing of it is left, in the store, in memory or in the
    /// router, so nothing more goes to the inviter, no result of its request's build brings it
    /// back, and the first messages queued for it are never sent. Once unblocked, a new invite is
    /// joined as any other.
    #[test]
    fn a_block_ends_a_join_under_way_and_a_new_invite_joins_again() {
        for (seed, by_op) in [(96, false), (97, true)] {
            let o = linked(&format!("fh-endjoin-{by_op}"), seed);
            let Own { dirs, vault_e, mut store_e, mut dev_e, store_n, n, dev_n, mut rng, .. } = o;
            hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
            drop((store_e, dev_e));
            let dir_p = std::env::temp_dir().join(format!("hp-node-fh-endjoin-{by_op}-p-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir_p);
            let mut vault_p = InMemoryVault::new(&mut rng);
            let (mut store_p, p) = Account::create(&dir_p, &mut vault_p, &mut NoAuth, &mut rng, T0, "P").unwrap();
            let (pa, pd) = (p.account_id, p.device.device_id);
            let conv = ConvId(super::conv_of(&pa));
            let now = T0 + 1_000;
            let (mut eng, rt, _evr) = start(&dirs[0], Box::new(vault_e), now);
            let mut n = OnN { repair: Repair::new(&store_n, T0), store: store_n, account: n, dev: dev_n };
            let ev = eng.ev.clone();

            // the invite is opened and a first message written; `stage` 1: its bundle opened, the
            // request being built; 2: the request queued in this step; 3: its bundles in the router
            for stage in 0..4u64 {
                let at = now + 10 * stage;
                let (link, sealed) = invite_of(&mut store_p, &p, &mut rng);
                eng.command(1, Command::OpenInvite { link: link.to_link().unwrap() });
                eng.command(2, Command::SendText { conv, text: "hi".into(), reply_to: None, preview: None });
                let live = eng.live.as_mut().unwrap();
                let queued: i64 = live.store.conn().query_row("SELECT count(*) FROM join_queue", [], |r| r.get(0)).unwrap();
                assert_eq!((join_state(&live.store, &pa), queued), (Some(1), 1), "stage {stage}");
                let mut job = None;
                if stage >= 1 {
                    live.identity_op(IdOp::Bundle(sealed), at, &mut rng, &ev);
                    assert_eq!((live.pending_requests.len(), live.request_jobs.len()), (1, 1));
                    job = live.request_jobs.first().map(|j| {
                        let (req, _) = hp_identity::invite::build_request_on(j.kind, j.invite_tag, j.work, j.setup.clone(), 1).unwrap();
                        (j.build, req)
                    });
                }
                if stage >= 2 {
                    let (build, req) = job.take().unwrap();
                    live.request_jobs.clear();
                    assert!(live.identity_op(IdOp::RequestBuilt(pa, build, Some(req)), at, &mut rng, &ev));
                    live.resending.insert(pa);
                    assert_eq!(join_state(&live.store, &pa), Some(2));
                    eng.refresh_contacts();
                    let live = eng.live.as_mut().unwrap();
                    live.flush_join_queues(at, &mut rng);
                    assert!(live.out.iter().any(|r| r.kind == 2) && live.out.iter().any(|r| r.to_account == Some(pa)), "the request and the first message");
                    // M1a §6.9: the manifest ahead of it, or P could not show it
                    let own = live.account.account_id;
                    let g = &live.dev.graphs[&pa];
                    // the newest: the join before this one wrote both as well
                    let wrote = |ct: u8| g.nodes.iter().filter(|(_, n)| n.sender_account == own && hp_wire::session::ContentObject::decode(&n.content).unwrap().ctype == ct).max_by_key(|(_, n)| n.sent_ms).map(|(id, n)| (*id, n.clone())).unwrap();
                    let (m, t) = (wrote(ctype::MANIFEST), wrote(ctype::TEXT));
                    assert!(hp_wire::session::ContentObject::decode(&t.1.content).unwrap().parents.contains(&m.0), "the manifest, then the message");
                }
                if stage == 3 {
                    eng.commit_and_release();
                    let rows: Vec<(i64, Vec<u8>, Option<Vec<u8>>)> = {
                        let c = eng.live.as_ref().unwrap().store.conn();
                        let mut st = c.prepare("SELECT out_id, envelope, tag0 FROM outbox WHERE kind = 2 OR to_account = ?1").unwrap();
                        st.query_map([&pa[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|x| x.unwrap()).collect()
                    };
                    let built: Vec<_> = rows
                        .into_iter()
                        .map(|(row, env, tag)| {
                            let tag = tag.and_then(|t| t.try_into().ok()).unwrap_or([1; 8]);
                            (row, crate::outbound::unstamped(&env.try_into().unwrap(), tag, None, at + 86_400_000, &mut rng).unwrap(), Vec::new())
                        })
                        .collect();
                    let k = built.len();
                    assert!(k > 1);
                    eng.input(super::EngineInput::Built(built));
                    eng.commit_and_release();
                    assert_eq!(eng.live.as_ref().unwrap().router.sendable(0).1, k, "the router holds them");
                }

                if by_op {
                    op_on_n(&mut eng, &mut n, SyncBody::Block { account_id: pa, blocked_ms: at, source: 1 }, at, &mut rng);
                } else {
                    eng.command(3, Command::Block { conv });
                    eng.commit_and_release();
                }
                let live = eng.live.as_mut().unwrap();
                assert!(account::blocked(&live.store, &pa).unwrap(), "stage {stage}, by an op: {by_op}");
                assert_eq!(join_state(&live.store, &pa), None, "stage {stage}: the join ended");
                for q in ["SELECT count(*) FROM join_queue", "SELECT count(*) FROM contact_route", "SELECT count(*) FROM outbox WHERE kind = 2"] {
                    assert_eq!(live.store.conn().query_row(q, [], |r| r.get::<_, i64>(0)).unwrap(), 0, "stage {stage}: {q}");
                }
                let to_p: i64 = live.store.conn().query_row("SELECT count(*) FROM outbox WHERE to_account = ?1", [&pa[..]], |r| r.get(0)).unwrap();
                assert_eq!(to_p, 0, "stage {stage}");
                assert!(live.pending_requests.is_empty() && live.request_jobs.is_empty() && live.resending.is_empty(), "stage {stage}");
                assert_eq!(live.router.sendable(0).1, 0, "stage {stage}: nothing for P in the router");
                assert!(live.dev.active_session(&pa, &pd).is_none() && !live.contacts.contains_key(&pa));
                // the request's build ends after the block
                if let Some((build, req)) = job {
                    assert!(!live.identity_op(IdOp::RequestBuilt(pa, build, Some(req)), at, &mut rng, &ev));
                }
                live.flush_join_queues(at, &mut rng);
                assert!(!live.out.iter().any(|r| r.to_account == Some(pa) || r.kind == 2), "stage {stage}: nothing more goes to P");
                assert!(!lists(&eng, &pa));

                if by_op {
                    let undo = hp_identity::syncstore::unblock_bodies(n.store.conn(), &pa).unwrap();
                    for body in undo {
                        op_on_n(&mut eng, &mut n, body, at + 1, &mut rng);
                    }
                } else {
                    eng.command(4, Command::Unblock { conv });
                }
                let live = eng.live.as_ref().unwrap();
                assert!(!account::blocked(&live.store, &pa).unwrap() && !live.dev.blocked.contains(&pa), "stage {stage}: unblocked");
                assert_eq!(join_state(&live.store, &pa), None, "an unblock does not bring the join back");
            }

            // a new invite is joined to its end
            let (link, sealed) = invite_of(&mut store_p, &p, &mut rng);
            eng.command(1, Command::OpenInvite { link: link.to_link().unwrap() });
            let live = eng.live.as_mut().unwrap();
            live.identity_op(IdOp::Bundle(sealed), now + 90, &mut rng, &ev);
            let j = live.request_jobs.pop().unwrap();
            let (req, _) = hp_identity::invite::build_request_on(j.kind, j.invite_tag, j.work, j.setup, 1).unwrap();
            assert!(live.identity_op(IdOp::RequestBuilt(pa, j.build, Some(req)), now + 90, &mut rng, &ev));
            assert!(live.dev.active_session(&pa, &pd).is_some());
            let aks = account::own_aks(&store_p, &p).unwrap().encode().unwrap().to_vec();
            live.identity_op(IdOp::Control(pa, ctype::ADDRESS_KEY_SET, zeroize::Zeroizing::new(aks), Some(pd)), now + 91, &mut rng, &ev);
            assert_eq!(join_state(&live.store, &pa), Some(4));
            assert_eq!(account::contact_state(&live.store, &pa).unwrap(), Some(false), "P is a contact");
            drop((store_p, vault_p));
            let _ = std::fs::remove_dir_all(&dir_p);
            cleanup(eng, rt, dirs);
        }
    }

    /// A blocked inviter's finished join goes too, so once unblocked a setup from its device
    /// opens nothing: talking again needs a new invite (HLD §5.6).
    #[test]
    fn a_blocked_inviter_opens_nothing_once_unblocked() {
        let o = linked("fh-block", 95);
        let Own { dirs, vault_e, mut store_e, mut dev_e, mut rng, .. } = o;
        let b = device(3, B);
        joined(&store_e, &b);
        let to_e = known(&dev_e);
        store_e.conn().execute("INSERT INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&super::conv_of(&B)[..], &B[..]]).unwrap();
        hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop((store_e, dev_e));
        let now = T0 + 1_000;
        let (mut eng, rt, _evr) = start(&dirs[0], Box::new(vault_e), now);
        assert!(lists(&eng, &B));
        let conv = ConvId(super::conv_of(&B));
        // two blocks: the second does not rotate the keys (batched), and `known` follows all the same
        for i in 0..2 {
            eng.command(1, Command::Block { conv });
            assert_eq!(join_state(&eng.live.as_ref().unwrap().store, &B), None);
            assert!(!lists(&eng, &B), "round {i}");
            eng.command(2, Command::Unblock { conv });
            let evs = setup_of(3, B, &to_e, &mut rng);
            assert_eq!(deliver(&mut eng.live.as_mut().unwrap().dev, 6_000 + 100 * i, &evs, now, &mut rng).last(), Some(&"UnknownInitiator"), "round {i}");
            // the finished join of a contact made again, for the second round
            joined(&eng.live.as_ref().unwrap().store, &b);
            eng.refresh_contacts();
            assert!(lists(&eng, &B));
        }
        cleanup(eng, rt, dirs);
    }
}

/// M5a §2.6 (6c's question 1): a new own manifest that a link's commit point, a revocation or a
/// restore stored with its `manifest_publish_pending` mark is published at the next start, to the
/// final contacts and straight to the own other devices, and the commit of its rows clears the
/// mark.
#[cfg(test)]
mod publish_tests {
    use super::own_fixture::{linked, targets, B, BD, T0};
    use super::{own_direct_op, own_manifest_ok, run_publish, IdOp};
    use hp_identity::account;
    use hp_identity::manifest::{build_manifest, ManifestDecision};
    use hp_platform::NoAuth;
    use hp_session::Event as SEv;
    use hp_wire::session::{ctype, ContentObject};

    fn pending(o: &super::own_fixture::Own) -> Option<i64> {
        o.store_e.conn().query_row("SELECT version FROM manifest_publish_pending WHERE id = 1", [], |r| r.get(0)).ok()
    }

    /// E stores a newer manifest (the same two devices) and marks it, as a link's commit point
    /// does, then stops before publishing it.
    fn newer_manifest(o: &mut super::own_fixture::Own) -> (u64, Vec<u8>) {
        let own = o.e.account_id;
        let keys = o.e.aik(&o.store_e, &mut o.vault_e, &mut NoAuth).unwrap();
        let (cur, _) = account::load_manifest(&o.store_e, &own).unwrap().unwrap();
        let m = build_manifest(&keys.aik, cur.devices.clone(), vec![], cur.version, 1, &mut o.rng).unwrap();
        account::accept_manifest(&mut o.store_e, &m, Some(&own), T0).unwrap();
        let v = cur.version + 1;
        o.store_e.conn().execute("INSERT INTO manifest_publish_pending (id, version) VALUES (1, ?1)", [v as i64]).unwrap();
        (v, m)
    }

    #[test]
    fn a_pending_manifest_is_published_at_start_and_the_commit_clears_it() {
        let mut o = linked("pub-start", 61);
        let own = o.e.account_id;
        assert!(run_publish(&mut o.store_e, &o.e).is_none(), "nothing to publish without a mark");
        let (v, m) = newer_manifest(&mut o);
        let p = run_publish(&mut o.store_e, &o.e).expect("the pending manifest is published");
        assert_eq!((p.version, &p.manifest, &p.to), (v, &m, &vec![B]));
        // with the prekey record of each device it lists: N's (stored at the link) and E's own
        assert!(p.prekeys.contains(&o.n_rec));
        assert!(p.prekeys.contains(&account::own_prekey_record(&o.store_e).unwrap()));
        assert_eq!(p.prekeys.len(), 2);
        // as `Live::publish_manifest` sends it: to B in B's session, to N in the own conversation
        let obj = |ct, payload| ContentObject { ctype: ct, sent_ms: T0, parents: vec![], payload };
        let to_b = o.dev_e.send_content(&B, &obj(ctype::MANIFEST, p.manifest.clone()), T0, &mut o.rng).unwrap();
        assert!(targets(&to_b).contains(&(B, BD)));
        let to_own = o.dev_e.send_content(&own, &obj(ctype::MANIFEST, p.manifest.clone()), T0, &mut o.rng).unwrap();
        // its chunks carry its name too
        assert!(!targets(&to_own).is_empty() && targets(&to_own).iter().all(|t| *t == (own, o.n.device.device_id)), "the own other device only, never this one");
        let mut applied = 0;
        for ev in o.deliver_n(&to_own, T0) {
            assert!(!matches!(ev, SEv::Msg { .. }), "nothing enters a graph");
            if let SEv::Control { account, device, ctype: ct, payload, .. } = ev
                && let Some(IdOp::Control(peer, ctype::MANIFEST, bytes, from)) = own_direct_op(&own, &account, device, ct, payload)
            {
                assert_eq!((peer, from), (own, Some(o.e.device.device_id)));
                assert!(own_manifest_ok(&o.store_n, &o.n, from, &bytes));
                let (d, _) = account::accept_manifest(&mut o.store_n, &bytes, Some(&own), T0).unwrap();
                assert!(matches!(d, ManifestDecision::Store { .. }));
                applied += 1;
            }
        }
        assert_eq!(applied, 1);
        assert_eq!(account::load_manifest(&o.store_n, &own).unwrap().unwrap().0.version, v, "N holds the new manifest");
        // the commit that writes the rows clears the mark
        o.store_e.transaction(|tx, _| Ok(account::clear_published(tx, Some(v))?)).unwrap();
        assert_eq!(pending(&o), None);
        assert!(run_publish(&mut o.store_e, &o.e).is_none(), "published once");
        o.cleanup();
    }

    /// The app stops after the manifest is stored and before the commit of its sends: the next
    /// start publishes it again, and the late clear of an older version leaves a newer mark.
    #[test]
    fn a_stop_before_the_commit_publishes_again() {
        let mut o = linked("pub-stop", 62);
        let (v, m) = newer_manifest(&mut o);
        assert_eq!(run_publish(&mut o.store_e, &o.e).map(|p| (p.version, p.manifest)), Some((v, m.clone())));
        // killed here: the envelopes were only in memory
        assert_eq!(run_publish(&mut o.store_e, &o.e).map(|p| (p.version, p.manifest)), Some((v, m)), "no contact ever gets this manifest");
        o.store_e.transaction(|tx, _| Ok(account::clear_published(tx, Some(v - 1))?)).unwrap();
        assert_eq!(pending(&o), Some(v as i64), "a clear of another version leaves the mark");
        o.cleanup();
    }

    /// A mark naming a version other than the current manifest's sends nothing and is cleared.
    #[test]
    fn a_stale_publish_mark_is_cleared_without_sending() {
        let mut o = linked("pub-stale", 63);
        let (v, _) = newer_manifest(&mut o);
        o.store_e.conn().execute("UPDATE manifest_publish_pending SET version = ?1", [v as i64 - 1]).unwrap();
        assert!(run_publish(&mut o.store_e, &o.e).is_none());
        assert_eq!(pending(&o), None, "the stale mark is cleared");
        o.cleanup();
    }

    /// N takes an own manifest sent straight to it only from a device of its current own
    /// manifest, and never one that drops N itself (the beacon watch's case, §3.6).
    #[test]
    fn an_own_manifest_is_taken_only_from_a_current_device_and_never_without_this_device() {
        let mut o = linked("pub-checks", 64);
        let own = o.e.account_id;
        let (_, m) = newer_manifest(&mut o);
        let (e_id, n_id) = (o.e.device.device_id, o.n.device.device_id);
        assert!(own_manifest_ok(&o.store_n, &o.n, Some(e_id), &m));
        assert!(!own_manifest_ok(&o.store_n, &o.n, None, &m), "no session's own peer device");
        assert!(!own_manifest_ok(&o.store_n, &o.n, Some([0x77; 16]), &m), "not a device of the own manifest");
        let keys = o.e.aik(&o.store_e, &mut o.vault_e, &mut NoAuth).unwrap();
        let (cur, _) = account::load_manifest(&o.store_e, &own).unwrap().unwrap();
        let without_n: Vec<_> = cur.devices.iter().filter(|d| d.device_id != n_id).cloned().collect();
        let drop_n = build_manifest(&keys.aik, without_n, vec![n_id], cur.version, 1, &mut o.rng).unwrap();
        assert!(!own_manifest_ok(&o.store_n, &o.n, Some(e_id), &drop_n), "a manifest that drops N");
        // a contact's control objects never become own manifests
        assert!(own_direct_op(&own, &B, BD, ctype::MANIFEST, hp_session::ControlPayload(zeroize::Zeroizing::new(m.clone()))).is_none());
        assert!(own_direct_op(&own, &own, e_id, ctype::SYNC, hp_session::ControlPayload(zeroize::Zeroizing::new(m))).is_none());
        o.cleanup();
    }
}

/// Step 6a crash points (orch, before 6a goes to main): a stop between the commit that stores a
/// new own manifest with its `manifest_publish_pending` mark and the commit of its sends publishes
/// it at the next start, exactly once. In process, through the engine's own iterations and
/// commits, with no links and no internet node: a "kill" drops the engine with what it held only
/// in memory; `CrashAt::MainCommit(1)` stops it dead right after its first main commit, before any
/// bundle is built (so nothing is minted). The outbox rows and the publish mark are written in one
/// transaction (`commit_and_release`), so the only stop after the rows is one after the mark too.
#[cfg(all(test, feature = "crash-points"))]
mod publish_crash_tests {
    use super::own_fixture::{b_known, linked, Own, B, BD, T0};
    use super::{Config, CrashAt, Engine, Platform, KIND_AKS_UPDATE};
    use crate::power::{Clock, SimulatedPower};
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
    use hp_identity::keys::DeviceKeys;
    use hp_identity::manifest::build_manifest;
    use hp_identity::prekey::create_spk;
    use hp_identity::{account, Account};
    use hp_platform::{KeyVault, NoAuth};
    use hp_session::{Device, Event as SEv, Known};
    use hp_store::Store;
    use hp_wire::session::{ctype, ContentObject};
    use std::path::Path;
    use std::sync::Arc;
    use tokio::sync::mpsc;

    struct At(u64);
    impl Clock for At {
        fn now_ms(&self) -> u64 {
            self.0
        }
    }

    /// A start of E's engine on its stored state at `now` (as `Engine::run` opens it, without
    /// links: `after_account` starts the network and is left out).
    fn start(dir: &Path, vault: Box<dyn KeyVault + Send>, now: u64, seed: u64) -> (Engine, tokio::runtime::Runtime) {
        start_with(dir, vault, now, seed, Some(CrashAt::MainCommit(1)))
    }

    fn start_with(dir: &Path, vault: Box<dyn KeyVault + Send>, now: u64, seed: u64, crash: Option<CrashAt>) -> (Engine, tokio::runtime::Runtime) {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (me, _) = mpsc::unbounded_channel();
        let (ev, _) = mpsc::unbounded_channel();
        let mut cfg = Config::new(dir.to_path_buf());
        cfg.discovery = false;
        cfg.crash = crash;
        let plat = Platform {
            vault,
            auth: Box::new(NoAuth),
            power: Arc::new(SimulatedPower::full()),
            lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
            clock: Arc::new(At(now)),
            rng: Box::new(TestRng::seeded(seed)),
            net: Arc::new(crate::preview::OsNet),
            internet: Arc::new(hp_net::node::ProductionNet),
        };
        let mut e = Engine::new(cfg, plat, rt.handle().clone(), me, ev);
        e.open_existing().unwrap();
        // contact B has no stored manifest in the fixture: its device as E knows it
        e.live.as_mut().unwrap().dev.known.push(b_known());
        (e, rt)
    }

    /// A kill: the engine goes with what it held only in memory. Returns the vault (the device
    /// keystore outlives the process).
    fn kill(e: Engine) -> Box<dyn KeyVault + Send> {
        let Engine { plat, .. } = e;
        plat.vault
    }

    fn pending(s: &Store) -> Option<i64> {
        s.conn().query_row("SELECT version FROM manifest_publish_pending WHERE id = 1", [], |r| r.get(0)).ok()
    }

    /// Envelope, account, device, kind, and whether it has a tag of its own (`tag0`).
    type Row = (Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>, u8, bool);

    fn outbox(s: &Store) -> Vec<Row> {
        let mut st = s.conn().prepare("SELECT envelope, to_account, to_device, kind, tag0 IS NOT NULL FROM outbox ORDER BY out_id").unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap().map(|x| x.unwrap()).collect()
    }

    /// The MANIFEST and PREKEY objects that reached each recipient: `b` (contact B's device) as
    /// messages of its conversation with E, `n` (own device N) as own-conversation control
    /// objects. A chunk row names the reader account only (`out_rows`: one row per account).
    /// `n_aks`: what reached N by the rows of an `AksUpdate`, its `SYNC` op included.
    #[derive(Default)]
    struct Got {
        b: Vec<(u8, Vec<u8>)>,
        n: Vec<(u8, Vec<u8>)>,
        n_aks: Vec<(u8, Vec<u8>)>,
        to_r: usize,
    }

    fn deliver(rows: &[Row], (own, n_id, r_id): ([u8; 32], [u8; 16], [u8; 16]), b: &mut Device, n: &mut Device, rng: &mut TestRng, now: u64) -> Got {
        let mut g = Got::default();
        for (i, (env, acc, dev, kind, _)) in rows.iter().enumerate() {
            let tag = i as u64 + 1;
            let (acc, dev) = (acc.as_deref(), dev.as_deref());
            if acc == Some(&own[..]) && dev == Some(&r_id[..]) {
                g.to_r += 1;
            }
            if acc == Some(&B[..]) && dev.is_none_or(|d| d == BD) {
                for ev in b.deliver(tag, env, now, rng) {
                    if let SEv::Msg { content, .. } = ev
                        && let Ok(o) = ContentObject::decode(&content)
                        && matches!(o.ctype, ctype::MANIFEST | ctype::PREKEY)
                    {
                        g.b.push((o.ctype, o.payload.clone()));
                    }
                }
            }
            if acc == Some(&own[..]) && dev.is_none_or(|d| d == n_id) {
                for ev in n.deliver(tag, env, now, rng) {
                    if let SEv::Control { account, ctype: ct, payload, .. } = ev
                        && account == own
                    {
                        if *kind == KIND_AKS_UPDATE {
                            g.n_aks.push((ct, payload.0.to_vec()));
                        } else if matches!(ct, ctype::MANIFEST | ctype::PREKEY) {
                            g.n.push((ct, payload.0.to_vec()));
                        }
                    }
                }
            }
        }
        g
    }

    /// One MANIFEST (version `v`, without R) and one PREKEY per device it lists (E's and N's).
    fn one_publish(got: &[(u8, Vec<u8>)], v: u64, e_id: [u8; 16], n_id: [u8; 16], r_id: [u8; 16], who: &str) {
        let manifests: Vec<_> = got.iter().filter(|(c, _)| *c == ctype::MANIFEST).collect();
        assert_eq!(manifests.len(), 1, "{who}: one MANIFEST");
        let m = hp_wire::manifest::Manifest::decode(&manifests[0].1).unwrap();
        assert_eq!(m.version, v, "{who}: the revoking manifest");
        assert!(!m.devices.iter().any(|d| d.device_id == r_id));
        let mut recs: Vec<[u8; 16]> = got.iter().filter(|(c, _)| *c == ctype::PREKEY).map(|(_, p)| hp_wire::PrekeyRecord::decode(p).unwrap().device_id).collect();
        recs.sort();
        let mut want = vec![e_id, n_id];
        want.sort();
        assert_eq!(recs, want, "{who}: the prekey record of each listed device, once");
    }

    #[test]
    fn a_crash_between_the_revocation_commit_and_its_sends_publishes_at_the_next_start_exactly_once() {
        let o = linked("pub-crash", 65);
        let Own { dirs, mut vault_e, mut store_e, e, mut dev_e, mut store_n, n, mut dev_n, mut rng, .. } = o;
        let own = e.account_id;
        let (e_id, n_id) = (e.device.device_id, n.device.device_id);
        // a third own device R, which E revokes (as in `revoke_tests`)
        let keys = e.aik(&store_e, &mut vault_e, &mut NoAuth).unwrap();
        let rk = DeviceKeys::generate(&mut TestRng::seeded(165), &[]);
        let r_id = rk.device_id;
        let (r_rec, _) = create_spk(&rk.dsk, r_id, 1, T0 / 1000, &mut rng).unwrap();
        let r_entry = Account { account_id: own, aik_pub: keys.aik_pub.clone(), device: rk, display_name: String::new() }.device_entry(3);
        let (cur, _) = account::load_manifest(&store_e, &own).unwrap().unwrap();
        let mut devs = cur.devices.clone();
        devs.push(r_entry);
        let m3 = build_manifest(&keys.aik, devs, vec![], cur.version, 1, &mut rng).unwrap();
        account::accept_manifest(&mut store_e, &m3, Some(&own), T0).unwrap();
        account::accept_manifest(&mut store_n, &m3, Some(&own), T0).unwrap();
        account::accept_prekey(&mut store_e, &own, &r_rec, T0).unwrap();
        // B's device, knowing E's, with a session from E (the fixture's setup to B was never
        // delivered)
        let (spk_id, spk_pub) = dev_e.spk_public();
        let mut dev_b = Device::new(B, BD, XWingSecretKey::from_seed(SecretBytes::from_array([4; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([5; 32])));
        dev_b.known = vec![Known { account: own, device_id: e_id, dik_pub: dev_e.dik_public(), spk_id, spk_pub }];
        dev_e.forget_device(&B, &BD);
        dev_e.known.push(b_known());
        let setup = dev_e.setup(&b_known(), None, T0, &mut rng).unwrap();
        for ev in &setup {
            if let SEv::Emit { envelope, .. } = ev {
                dev_b.deliver(1_000, envelope, T0, &mut rng);
            }
        }
        // E's sessions as a running engine keeps them (`engine_state`)
        hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop(store_e);
        let mut vault: Box<dyn KeyVault + Send> = Box::new(vault_e);
        let v;

        // start 1: the revocation's one transaction stores the manifest and its mark, the sends
        // are queued; killed before the iteration's commit
        let now1 = T0 + 60_000;
        let (mut eng, rt) = start(&dirs[0], vault, now1, 1);
        {
            let live = eng.live.as_mut().unwrap();
            live.revoke_device(&keys, &r_id, now1, &mut TestRng::seeded(2)).unwrap();
            v = account::load_manifest(&live.store, &own).unwrap().unwrap().0.version;
            // R1: a revocation's manifest rows wait apart from `out` until a commit writes them
            assert!(!live.manifest_rows.is_empty() && live.queued_manifest == Some(v), "the publish is queued");
            assert_eq!(pending(&live.store), Some(v as i64), "the mark is committed with the manifest");
            assert!(outbox(&live.store).is_empty(), "no send is committed");
        }
        vault = kill(eng);
        drop(rt);

        // start 2: the first tick publishes it; the commit writes its rows and clears the mark,
        // then the engine dies right after that commit
        let now2 = T0 + 120_000;
        let (mut eng, rt) = start(&dirs[0], vault, now2, 3);
        eng.tick(now2);
        {
            let live = eng.live.as_ref().unwrap();
            assert_eq!(live.queued_manifest, Some(v), "published at the first tick after start");
            assert_eq!(pending(&live.store), Some(v as i64), "the mark stays until the rows' commit");
            assert!(outbox(&live.store).is_empty());
        }
        eng.commit_and_release();
        assert!(eng.crashed, "stopped right after the commit");
        let rows = {
            let live = eng.live.as_ref().unwrap();
            assert_eq!(pending(&live.store), None, "the commit that writes the rows clears the mark");
            // N is behind the set that the revocation made (§4.3)
            let behind: Vec<[u8; 16]> = hp_identity::aks_lag::lagging(&live.store).unwrap().iter().map(|l| l.device).collect();
            assert_eq!(behind, [n_id]);
            outbox(&live.store)
        };
        vault = kill(eng);
        drop(rt);
        let got = deliver(&rows, (own, n_id, r_id), &mut dev_b, &mut dev_n, &mut rng, now2);
        one_publish(&got.b, v, e_id, n_id, r_id, "contact B");
        one_publish(&got.n, v, e_id, n_id, r_id, "own device N");
        // §4.3: the new set goes to N under the key N last confirmed, once, and the manifest it
        // names goes before it, since the set can't stand at N without that. The publish's own rows
        // for N have no tag, so `build_pending` leaves them out until N has confirmed the set
        assert_eq!(got.n_aks.iter().map(|(c, _)| *c).collect::<Vec<_>>(), [ctype::MANIFEST, ctype::SYNC], "own device N: the manifest, then the set");
        let m = hp_wire::manifest::Manifest::decode(&got.n_aks[0].1).unwrap();
        assert_eq!(m.version, v, "the revoking manifest");
        assert!(!m.devices.iter().any(|d| d.device_id == r_id));
        for (_, acc, dev, kind, tagged) in &rows {
            assert_eq!(*tagged, *kind == KIND_AKS_UPDATE, "only the set's rows have a tag of their own");
            if acc.as_deref() == Some(&own[..]) {
                assert_eq!(dev.as_deref(), Some(&n_id[..]), "each row for an own device names it: N's wait");
            }
        }
        assert_eq!(got.to_r, 0, "the revoked device gets nothing");

        // start 3, after a crash right after the commit of rows and mark (one transaction):
        // nothing more is published
        let now3 = T0 + 180_000;
        let (mut eng, rt) = start(&dirs[0], vault, now3, 4);
        eng.tick(now3);
        assert_eq!(eng.live.as_ref().unwrap().queued_manifest, None, "nothing to publish");
        eng.commit_and_release();
        let after = outbox(&eng.live.as_ref().unwrap().store);
        assert_eq!(after.len(), rows.len(), "no new rows");
        assert_eq!(after, rows);
        let _ = kill(eng);
        drop(rt);
        drop((store_n, dev_n));
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// M1b §6.6 (issue #1, 8006041028): the content id, the index and the tag of a chunk travel in
    /// the clear. Somebody who saw one of the chunks of a revoking manifest sends five others in its
    /// place, in bundles with postage, and they reach N first, while the manifest's pointer isn't
    /// there. The real one finds no room then. N keeps its bundle, and hands it to the session layer
    /// again once the pointer is there, also if N stopped in between, or right after the commit that
    /// has the pointer: N takes the revocation.
    #[test]
    fn made_up_chunks_that_come_first_do_not_keep_a_revocation_from_an_own_device() {
        use hp_route::{Input as RIn, Output as ROut};
        use hp_wire::consts::POSTAGE_BITS_MSG;
        use hp_wire::session::Envelope;
        use hp_wire::{Bundle, BundleFields, BundleKind, Payload};
        for stops in 0..3u8 {
            let Own { dirs, mut vault_e, mut store_e, e, mut dev_e, mut store_n, n, mut dev_n, mut rng, vault_n, .. } = linked("chunk-revoke", 66);
            let (own, n_id) = (e.account_id, n.device.device_id);
            // a third own device R, which E revokes
            let keys = e.aik(&store_e, &mut vault_e, &mut NoAuth).unwrap();
            let rk = DeviceKeys::generate(&mut TestRng::seeded(165), &[]);
            let r_id = rk.device_id;
            let (r_rec, _) = create_spk(&rk.dsk, r_id, 1, T0 / 1000, &mut rng).unwrap();
            let r_entry = Account { account_id: own, aik_pub: keys.aik_pub.clone(), device: rk, display_name: String::new() }.device_entry(3);
            let (cur, _) = account::load_manifest(&store_e, &own).unwrap().unwrap();
            let mut devs = cur.devices.clone();
            devs.push(r_entry);
            let m3 = build_manifest(&keys.aik, devs, vec![], cur.version, 1, &mut rng).unwrap();
            account::accept_manifest(&mut store_e, &m3, Some(&own), T0).unwrap();
            account::accept_manifest(&mut store_n, &m3, Some(&own), T0).unwrap();
            account::accept_prekey(&mut store_e, &own, &r_rec, T0).unwrap();
            let n_tag_key = account::own_aks(&store_n, &n).unwrap().tag_key;
            hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
            hp_session::store::commit_rows(&mut store_n, &mut dev_n, &[], T0, &mut rng, |_| Ok(())).unwrap();
            drop((store_e, dev_e, store_n, dev_n, n));

            // what E sends N
            let now = T0 + 60_000;
            let (mut eng, rt_e) = start_with(&dirs[0], Box::new(vault_e), now, 1, None);
            eng.live.as_mut().unwrap().revoke_device(&keys, &r_id, now, &mut TestRng::seeded(2)).unwrap();
            for _ in 0..2 {
                eng.commit_and_release();
                eng.tick(now);
            }
            eng.commit_and_release();
            let envs: Vec<[u8; 408]> = outbox(&eng.live.as_ref().unwrap().store).into_iter().filter(|r| r.1.as_deref() == Some(&own[..]) && r.2.as_deref() == Some(&n_id[..]) && r.3 == KIND_AKS_UPDATE).map(|r| r.0.try_into().unwrap()).collect();
            let _ = kill(eng);
            drop(rt_e);
            let (chunks, rest): (Vec<[u8; 408]>, Vec<[u8; 408]>) = envs.into_iter().partition(|e| matches!(Envelope::decode(e), Ok(Envelope::Chunk(_))));
            assert!(chunks.len() > 44 && !rest.is_empty(), "control: a manifest goes as chunks and a pointer");

            let revoked = |e: &Engine| account::load_manifest(&e.live.as_ref().unwrap().store, &own).unwrap().unwrap().0.revoked.contains(&r_id);
            // a bundle with postage for N, as another node brings it
            let brings = |e: &mut Engine, env: [u8; 408], k: u8, now: u64| {
                let tag0 = crate::outbound::device_tag(&SecretBytes::from_array(*n_tag_key.expose_secret()), &n_id, now);
                let tags = [tag0, [k; 8], [k ^ 0x55; 8], [k ^ 0xAA; 8], [k ^ 0x33; 8]];
                let mut b = Bundle::new(BundleKind::Msg, BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: ((now + 86_400_000) / 60_000) as u32, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new(env)) }).unwrap();
                b.set_postage_nonce(hp_crypto::postage_mint(b.bundle_id(), POSTAGE_BITS_MSG).unwrap());
                let mut rng = TestRng::seeded(k.into());
                let live = e.live.as_mut().unwrap();
                let outs = live.router.step(RIn::OracleBundle { bundle: b }, now, &mut rng);
                assert!(outs.iter().any(|o| matches!(o, ROut::ToSession { .. })), "control: for N");
                live.handle_router(outs, now, &mut rng);
            };
            // the others come some other way, which plays no part here
            let hears = |e: &mut Engine, envs: &[[u8; 408]], at: u8, now: u64| {
                let live = e.live.as_mut().unwrap();
                for (i, env) in envs.iter().enumerate() {
                    let mut bundle_id = [at; 16];
                    bundle_id[..8].copy_from_slice(&(i as u64).to_be_bytes());
                    live.handle_router(vec![ROut::ToSession { envelope: Box::new(*env), bundle_id, hops_left: 8 }], now, &mut TestRng::seeded(9));
                }
            };
            let mut now = now + 1_000;
            let (mut eng, mut rt) = start_with(&dirs[1], Box::new(vault_n), now, 3, None);
            for k in 1..=5 {
                let mut e = chunks[0];
                e[100] ^= k;
                brings(&mut eng, e, k, now);
            }
            brings(&mut eng, chunks[0], 6, now);
            hears(&mut eng, &chunks[1..], 7, now);
            eng.commit_and_release();
            assert_eq!(eng.live.as_mut().unwrap().router.no_room().len(), 2, "the fifth, and the real one");
            assert_eq!(eng.live.as_ref().unwrap().dev.held_chunks(), (chunks.len() - 1 + 4, 0, 0));
            let stop = |eng: Engine, rt: tokio::runtime::Runtime, now: &mut u64, crash: Option<CrashAt>| {
                let vault = kill(eng);
                drop(rt);
                *now += 60_000;
                start_with(&dirs[1], vault, *now, 4, crash)
            };
            if stops > 0 {
                eng.store_and_flush(now);
                (eng, rt) = stop(eng, rt, &mut now, (stops == 2).then_some(CrashAt::MainCommit(1)));
            }
            hears(&mut eng, &rest, 8, now);
            assert!(!revoked(&eng), "control: a chunk is missing");
            if stops == 2 {
                eng.commit_and_release();
                assert!(eng.crashed && !revoked(&eng), "control: right after the pointer's commit");
                (eng, rt) = stop(eng, rt, &mut now, None);
                assert_eq!(eng.live.as_ref().unwrap().dev.held_chunks(), (0, chunks.iter().filter(|c| c[2..18] == chunks[0][2..18]).count() - 1, 1));
                eng.live.as_mut().unwrap().dirty = true;
            }
            for _ in 0..4 {
                eng.commit_and_release();
            }
            assert!(revoked(&eng), "stops: {stops}");
            // the made-up one that found no room may have come once more too, with N's new own tags:
            // it is held as any chunk without a pointer
            let (alone, with, pointers) = eng.live.as_ref().unwrap().dev.held_chunks();
            assert!(alone <= 1 && (with, pointers) == (0, 0), "{alone} {with} {pointers}");
            drop((eng, rt));
            for d in dirs {
                let _ = std::fs::remove_dir_all(&d);
            }
        }
    }
}

/// M5a §3.2 in the engine (step 6a): a revocation marks the new manifest and the new address key
/// set as not yet sent, both go to the contacts and the remaining own devices by those marks, and
/// the revoked device gets nothing.
#[cfg(test)]
mod revoke_tests {
    use super::own_fixture::{linked, targets, B, BD, T0};
    use super::{known_devices, own_direct_op, own_manifest_ok, run_publish, run_rotation, IdOp};
    use hp_crypto::test_rng::TestRng;
    use hp_identity::keys::DeviceKeys;
    use hp_identity::manifest::{build_manifest, ManifestDecision};
    use hp_identity::prekey::create_spk;
    use hp_identity::{account, Account};
    use hp_platform::NoAuth;
    use hp_session::Event as SEv;
    use hp_wire::session::{ctype, ContentObject};

    #[test]
    fn a_revocation_goes_to_contacts_and_remaining_own_devices_and_never_to_the_revoked_one() {
        let mut o = linked("rv-engine", 71);
        let own = o.e.account_id;
        let n_id = o.n.device.device_id;
        // a third own device R, with a session from E, which E then revokes
        let keys = o.e.aik(&o.store_e, &mut o.vault_e, &mut NoAuth).unwrap();
        let rk = DeviceKeys::generate(&mut TestRng::seeded(171), &[]);
        let r_id = rk.device_id;
        let (r_rec, _) = create_spk(&rk.dsk, r_id, 1, T0 / 1000, &mut o.rng).unwrap();
        let r_entry = Account { account_id: own, aik_pub: keys.aik_pub.clone(), device: rk, display_name: String::new() }.device_entry(3);
        let (cur, _) = account::load_manifest(&o.store_e, &own).unwrap().unwrap();
        let mut devs = cur.devices.clone();
        devs.push(r_entry);
        let m3 = build_manifest(&keys.aik, devs, vec![], cur.version, 1, &mut o.rng).unwrap();
        account::accept_manifest(&mut o.store_e, &m3, Some(&own), T0).unwrap();
        account::accept_manifest(&mut o.store_n, &m3, Some(&own), T0).unwrap();
        account::accept_prekey(&mut o.store_e, &own, &r_rec, T0).unwrap();
        o.dev_e.known = known_devices(&o.store_e, &own, &o.dev_e);
        o.dev_e.known.push(super::own_fixture::b_known());
        let to_r = o.dev_e.known.iter().find(|k| k.device_id == r_id).cloned().unwrap();
        o.dev_e.setup(&to_r, None, T0, &mut o.rng).unwrap();
        assert!(o.dev_e.active_session(&own, &r_id).is_some());

        // `Live::revoke_device`: the one transaction, then R's sessions go
        let now = T0 + 60_000;
        let r = account::revoke_device(&mut o.store_e, &o.e, &keys, &r_id, now, &mut o.rng).unwrap();
        o.dev_e.forget_device(&own, &r_id);
        assert!(o.dev_e.active_session(&own, &r_id).is_none());
        assert!(!o.dev_e.known.iter().any(|k| k.device_id == r_id));

        // both are marked: the manifest to publish, the set not yet sent
        let p = run_publish(&mut o.store_e, &o.e).expect("the revoking manifest is published");
        assert_eq!((&p.manifest, &p.to), (&r.manifest, &vec![B]));
        assert!(!p.prekeys.iter().any(|rec| hp_wire::PrekeyRecord::decode(rec).unwrap().device_id == r_id), "no record of R");
        let k = run_rotation(&mut o.store_e, &o.e, now, &mut o.rng);
        assert!(k.rotated.is_none(), "the revocation was the rotation");
        let (set, to) = k.unsent.expect("the new set is sent by its mark");
        assert_eq!((set.aks_version, to), (r.aks.aks_version, vec![B]));

        // as `publish_manifest` and `rotate_keys` send them
        let obj = |ct, payload| ContentObject { ctype: ct, sent_ms: now, parents: vec![], payload };
        let to_b = o.dev_e.send_content(&B, &obj(ctype::MANIFEST, p.manifest.clone()), now, &mut o.rng).unwrap();
        let to_own = o.dev_e.send_content(&own, &obj(ctype::MANIFEST, p.manifest.clone()), now, &mut o.rng).unwrap();
        let set_b = o.dev_e.send_content(&B, &obj(ctype::ADDRESS_KEY_SET, set.encode().unwrap().to_vec()), now, &mut o.rng).unwrap();
        assert!(targets(&to_b).contains(&(B, BD)) && targets(&set_b).contains(&(B, BD)), "B gets both");
        assert!(!targets(&to_own).is_empty() && targets(&to_own).iter().all(|t| *t == (own, n_id)), "the remaining own device gets the manifest");
        for evs in [&to_b, &to_own, &set_b] {
            assert!(!targets(evs).iter().any(|(_, d)| *d == r_id), "R gets nothing");
        }
        // N applies the manifest that drops R
        let mut removed = Vec::new();
        for ev in o.deliver_n(&to_own, now) {
            if let SEv::Control { account, device, ctype: ct, payload, .. } = ev
                && let Some(IdOp::Control(_, _, bytes, from)) = own_direct_op(&own, &account, device, ct, payload)
                && own_manifest_ok(&o.store_n, &o.n, from, &bytes)
                && let (ManifestDecision::Store { removed: r }, _) = account::accept_manifest(&mut o.store_n, &bytes, Some(&own), now).unwrap()
            {
                removed = r;
            }
        }
        assert_eq!(removed, vec![r_id]);
        assert!(account::load_manifest(&o.store_n, &own).unwrap().unwrap().0.revoked.contains(&r_id));
        o.cleanup();
    }
}

/// Step 6a: an own device's prekey record sent straight to own devices in the own conversation
/// (the upkeep's, and a new device's at a link's commit point), applied as an own device's record.
/// This closes the gap that with no final contact a rotated record reached no own device.
#[cfg(test)]
mod own_prekey_tests {
    use super::own_fixture::{linked, targets, Own, B, BD, T0};
    use super::{apply_prekey, own_direct_op, prekey_sender_ok, run_upkeep, IdOp};
    use hp_session::Event as SEv;
    use hp_store::sql::params;
    use hp_wire::session::{ctype, ContentObject};

    const DAY: u64 = 86_400_000;

    fn spk_of(store: &hp_store::Store, acc: &[u8; 32], device: &[u8; 16]) -> Option<u32> {
        store.conn().query_row("SELECT spk_id FROM prekey WHERE account_id = ?1 AND device_id = ?2", params![&acc[..], &device[..]], |r| r.get(0)).ok()
    }

    /// E sends `rec` to its own devices as `Live` does; N takes what arrives as `identity_op`
    /// does. Returns how many records N applied.
    fn send_own_record(o: &mut Own, rec: Vec<u8>, now: u64) -> usize {
        let own = o.e.account_id;
        let evs = o.dev_e.send_content(&own, &ContentObject { ctype: ctype::PREKEY, sent_ms: now, parents: vec![], payload: rec }, now, &mut o.rng).unwrap();
        let t = targets(&evs);
        assert!(!t.is_empty() && t.iter().all(|x| *x == (own, o.n.device.device_id)), "the own other device only");
        let mut applied = 0;
        for ev in o.deliver_n(&evs, now) {
            assert!(!matches!(ev, SEv::Msg { .. }), "nothing enters a graph");
            if let SEv::Control { account, device, ctype: ct, payload, .. } = ev
                && let Some(IdOp::Control(peer, ctype::PREKEY, bytes, from)) = own_direct_op(&own, &account, device, ct, payload)
                && prekey_sender_ok(&o.store_n, &o.n, &peer, from)
            {
                apply_prekey(&mut o.store_n, &o.n, &peer, &bytes, now, &mut o.rng);
                applied += 1;
            }
        }
        applied
    }

    #[test]
    fn own_device_n_gets_es_rotated_record_with_no_contact() {
        let mut o = linked("opk-none", 81);
        let own = o.e.account_id;
        o.store_e.conn().execute("DELETE FROM contact", []).unwrap();
        o.dev_e.known.retain(|k| k.account == own);
        assert_eq!(spk_of(&o.store_n, &own, &o.e.device.device_id), Some(1));
        let now = T0 + 8 * DAY;
        let u = run_upkeep(&mut o.store_e, &o.e, &mut o.dev_e, now, &mut o.rng);
        let (rec, to) = u.prekey.expect("the prekey rotated");
        assert!(to.is_empty(), "no final contact");
        assert_eq!(send_own_record(&mut o, rec, now), 1);
        assert_eq!(spk_of(&o.store_n, &own, &o.e.device.device_id), Some(2), "N holds E's new record");
        o.cleanup();
    }

    #[test]
    fn a_contact_or_a_device_not_in_the_own_manifest_cannot_make_n_apply_an_own_record() {
        let mut o = linked("opk-contact", 82);
        let own = o.e.account_id;
        let now = T0 + 8 * DAY;
        let (rec, _) = run_upkeep(&mut o.store_e, &o.e, &mut o.dev_e, now, &mut o.rng).prekey.unwrap();
        // a contact's control object is never an own record
        let payload = || hp_session::ControlPayload(zeroize::Zeroizing::new(rec.clone()));
        assert!(own_direct_op(&own, &B, BD, ctype::PREKEY, payload()).is_none());
        // a contact's prekey content is checked against the contact's manifest, never the own one
        apply_prekey(&mut o.store_n, &o.n, &B, &rec, now, &mut o.rng);
        assert_eq!(spk_of(&o.store_n, &own, &o.e.device.device_id), Some(1));
        // an own session whose peer device is no longer in the own manifest
        let Some(IdOp::Control(peer, _, _, _)) = own_direct_op(&own, &own, [0x77; 16], ctype::PREKEY, payload()) else { panic!() };
        assert!(!prekey_sender_ok(&o.store_n, &o.n, &peer, Some([0x77; 16])));
        assert!(prekey_sender_ok(&o.store_n, &o.n, &peer, Some(o.e.device.device_id)));
        assert!(prekey_sender_ok(&o.store_n, &o.n, &B, Some(BD)), "a contact's own record keeps its rule");
        o.cleanup();
    }

    #[test]
    fn a_record_naming_n_itself_is_ignored() {
        let mut o = linked("opk-self", 83);
        let own = o.e.account_id;
        // E sends N's own record (as a publish does, with every listed device's record)
        let rec = o.n_rec.clone();
        assert_eq!(send_own_record(&mut o, rec, T0 + 1_000), 1);
        assert_eq!(spk_of(&o.store_n, &own, &o.n.device.device_id), None, "N's prekeys are its own (own_spk)");
        o.cleanup();
    }
}

/// The 6d/6e seam of `Live` (issue #1, 7797045695): a change of the mailboxes marks the backup to
/// post again; a send to a mailbox goes only to an active own mailbox, and only as a backup type.
#[cfg(test)]
mod mailbox_seam_tests {
    use super::*;
    use crate::power::SimulatedPower;
    use hp_crypto::test_rng::TestRng;
    use hp_platform::{InMemoryVault, NoAuth};

    const T0: u64 = 1_800_000_000_000;

    struct At(u64);
    impl Clock for At {
        fn now_ms(&self) -> u64 {
            self.0
        }
    }

    fn engine(name: &str) -> (Engine, tokio::runtime::Runtime, PathBuf) {
        let dir = std::env::temp_dir().join(format!("hp-node-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut rng = TestRng::seeded(91);
        let mut vault = InMemoryVault::new(&mut rng);
        drop(Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, "E").unwrap());
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (me, _) = mpsc::unbounded_channel();
        let (ev, _) = mpsc::unbounded_channel();
        let mut cfg = Config::new(dir.clone());
        cfg.discovery = false;
        let plat = Platform {
            vault: Box::new(vault),
            auth: Box::new(NoAuth),
            power: Arc::new(SimulatedPower::full()),
            lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
            clock: Arc::new(At(T0)),
            rng: Box::new(TestRng::seeded(92)),
            net: Arc::new(crate::preview::OsNet),
            internet: Arc::new(hp_net::node::ProductionNet),
        };
        let mut e = Engine::new(cfg, plat, rt.handle().clone(), me, ev);
        e.open_existing().unwrap();
        (e, rt, dir)
    }

    #[test]
    fn a_change_of_the_mailboxes_marks_the_backup_and_a_send_goes_only_to_an_active_own_mailbox() {
        let (mut eng, rt, dir) = engine("mbox-seam");
        let live = eng.live.as_mut().unwrap();
        live.backup_dirty = false;
        live.on_mailboxes_changed();
        assert!(live.backup_dirty, "the backup is posted again");
        let mbox = account::OwnMailbox { slot: 0, account_id: [0xB; 32], active: true, since_ms: T0 };
        let out = live.out.len();
        // not one of this account's mailboxes
        let retag = hp_wire::sync::MailboxBackupRetag { from_week: 1, to_week: 2, piece_tags: vec![[1; 8]] }.encode().unwrap();
        let got = live.send_to_mailbox(&mbox, T0, &[(ctype::MAILBOX_BACKUP_RETAG, retag)], T0, &mut *eng.plat.rng);
        assert_eq!(got, Err(MailboxSendError::NotAllowed));
        // and never another content type, whatever the mailbox
        let got = live.send_to_mailbox(&mbox, T0, &[(ctype::TEXT, b"hi".to_vec())], T0, &mut *eng.plat.rng);
        assert_eq!(got, Err(MailboxSendError::NotAllowed));
        let live = eng.live.as_ref().unwrap();
        assert_eq!(live.out.len(), out, "nothing queued");
        drop(eng);
        drop(rt);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

/// M5a §6.1 (step 6e, A and B): a backup post over a live link and the mailbox's answer, between
/// two real engines.
#[cfg(test)]
mod backup_tests;

/// M5a §5 (step 6d, chunk E): the engine's mailbox duty driver, over real engines' `Live`s.
#[cfg(test)]
mod duty_tests {
    use super::*;
    use crate::power::SimulatedPower;
    use hp_crypto::test_rng::TestRng;
    use hp_identity::mailbox_store;
    use hp_platform::{InMemoryVault, NoAuth};
    use hp_wire::sync::{MailboxAnswer, MailboxAsk};
    use hp_wire::SecretKey32;

    const T0: u64 = 1_800_000_000_000;
    const HOUR: u64 = 3_600_000;

    struct At(u64);
    impl Clock for At {
        fn now_ms(&self) -> u64 {
            self.0
        }
    }

    struct Eng {
        e: Engine,
        _rt: tokio::runtime::Runtime,
        dir: PathBuf,
        ev: mpsc::UnboundedSender<Event>,
        _evr: mpsc::UnboundedReceiver<Event>,
    }

    impl Drop for Eng {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Eng {
        fn id(&self) -> [u8; 32] {
            self.e.live.as_ref().unwrap().account.account_id
        }
        fn set(&self) -> AddressKeySet {
            let live = self.e.live.as_ref().unwrap();
            account::own_aks(&live.store, &live.account).unwrap()
        }
        fn add(&mut self, id: &[u8; 32], set: &AddressKeySet) {
            let live = self.e.live.as_mut().unwrap();
            account::add_contact(&mut live.store, id, "C", set, T0, &mut *self.e.plat.rng).unwrap();
        }
        /// A mailbox object from contact `from` through the engine's own path (`IdOp::Mailbox`).
        fn mailbox(&mut self, from: &[u8; 32], ct: u8, payload: Vec<u8>, now: u64) {
            let live = self.e.live.as_mut().unwrap();
            live.identity_op(IdOp::Mailbox(*from, ct, now, zeroize::Zeroizing::new(payload)), now, &mut *self.e.plat.rng, &self.ev);
        }
        /// The driver's decision for one mailbox object, as data.
        fn on_control(&mut self, from: &[u8; 32], ct: u8, payload: &[u8], now: u64) -> crate::duty::Out {
            let live = self.e.live.as_mut().unwrap();
            live.duty.on_control(&mut live.store, &live.account, live.repair.hash_key(), from, ct, now, payload, now, &mut *self.e.plat.rng)
        }
        fn duty_tags(&self) -> usize {
            self.e.live.as_ref().unwrap().router.duty_tags().len()
        }
    }

    fn engine(name: &str, seed: u64) -> Eng {
        let dir = std::env::temp_dir().join(format!("hp-node-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut rng = TestRng::seeded(seed);
        let mut vault = InMemoryVault::new(&mut rng);
        drop(Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, "E").unwrap());
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (me, _) = mpsc::unbounded_channel();
        let (ev, evr) = mpsc::unbounded_channel();
        let mut cfg = Config::new(dir.clone());
        cfg.discovery = false;
        let plat = Platform {
            vault: Box::new(vault),
            auth: Box::new(NoAuth),
            power: Arc::new(SimulatedPower::full()),
            lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
            clock: Arc::new(At(T0)),
            rng: Box::new(TestRng::seeded(seed + 1)),
            net: Arc::new(crate::preview::OsNet),
            internet: Arc::new(hp_net::node::ProductionNet),
        };
        let mut e = Engine::new(cfg, plat, rt.handle().clone(), me, ev.clone());
        e.open_existing().unwrap();
        Eng { e, _rt: rt, dir, ev, _evr: evr }
    }

    fn ask(slot: u8, k: u8, quota: u64) -> Vec<u8> {
        MailboxAsk { slot, key: SecretKey32::from_bytes([k; 32]), quota }.encode().unwrap().to_vec()
    }

    /// `m` serves owner `b` (a contact) under mailbox key `[5; 32]`.
    fn serving(name: &str, seed: u64) -> (Eng, [u8; 32]) {
        let mut m = engine(name, seed);
        let b = engine(&format!("{name}-b"), seed + 10);
        let (bid, bset) = (b.id(), b.set());
        m.add(&bid, &bset);
        m.mailbox(&bid, ctype::MAILBOX_ASK, ask(0, 5, 1 << 20), T0);
        (m, bid)
    }

    /// Orch Q-6d-5: a contact's ask is answered and its duty reaches the router (the current
    /// epoch's mailbox tag and the next three's, Q-6d-1); a new own address key set (received
    /// from another own device, or made here) gives the router its sources and the whole duty set
    /// again. `SetSources` once passed no duties, so a received set dropped every duty's tags.
    #[test]
    fn a_new_own_set_keeps_the_whole_duty_set_in_the_router() {
        let (mut m, _) = serving("duty-set", 101);
        assert_eq!(m.duty_tags(), 4, "the duty is in the router");
        let set = m.set();
        let live = m.e.live.as_mut().unwrap();
        live.own_source(&set.tag_key, T0 + 1_000, &mut *m.e.plat.rng);
        assert_eq!(m.duty_tags(), 4, "still served after a new own set");
    }

    /// Only a contact's ask, answer or release goes to the driver: never the own account's (the
    /// own devices share the mailboxes by sync ops), never another content type.
    #[test]
    fn only_a_contacts_mailbox_object_goes_to_the_driver() {
        let (own, b) = ([1u8; 32], [2u8; 32]);
        let p = hp_session::ControlPayload(zeroize::Zeroizing::new(ask(0, 5, 1)));
        assert!(mailbox_op(&own, &own, ctype::MAILBOX_ASK, T0, &p).is_none());
        assert!(mailbox_op(&own, &b, ctype::TEXT, T0, &p).is_none());
        assert!(mailbox_op(&own, &b, ctype::MAILBOX_BACKUP, T0, &p).is_none(), "a backup piece is 6e's");
        for ct in [ctype::MAILBOX_ASK, ctype::MAILBOX_ANSWER, ctype::MAILBOX_RELEASE] {
            assert!(matches!(mailbox_op(&own, &b, ct, T0, &p), Some(IdOp::Mailbox(a, c, T0, _)) if a == b && c == ct));
        }
    }

    /// M5a §5.6 (engine part): a contact that another own device removed is not served any more,
    /// nor is one that a restored list of blocked accounts names. The router lets go of it at once.
    #[test]
    fn a_removed_owner_and_one_blocked_by_a_restored_list_are_dropped_by_the_router() {
        use hp_wire::sync::{OpId, SyncBody, SyncOp};
        let (mut m, b) = serving("duty-removed", 109);
        assert_eq!(m.duty_tags(), 4);
        let live = m.e.live.as_mut().unwrap();
        // an own other device, in the own manifest
        let d2 = hp_identity::keys::DeviceKeys::generate(&mut TestRng::seeded(9), &[]);
        let id2 = d2.device_id;
        let keys = live.account.aik(&live.store, &mut *m.e.plat.vault, &mut NoAuth).unwrap();
        let (cur, _) = account::load_manifest(&live.store, &live.account.account_id).unwrap().unwrap();
        let mut devs = cur.devices.clone();
        devs.push(Account { account_id: live.account.account_id, aik_pub: keys.aik_pub.clone(), device: d2, display_name: String::new() }.device_entry(2));
        let m2 = hp_identity::manifest::build_manifest(&keys.aik, devs, vec![], cur.version, T0 / 1000, &mut TestRng::seeded(10)).unwrap();
        live.store.conn().execute("UPDATE manifest SET version = version + 1, bytes = ?1, hash = ?2 WHERE account_id = ?3", params![m2, &hp_crypto::hash(&m2)[..], &live.account.account_id[..]]).unwrap();
        let op = SyncOp { id: OpId { counter: 90, device_id: id2 }, body: SyncBody::ContactRemoved { account_id: b } };
        live.repair.heard(id2, op.encode().unwrap().to_vec());
        live.repair_step(T0 + 1, &mut TestRng::seeded(1), &m.e.ev);
        assert_eq!(m.duty_tags(), 0, "the removed contact's");

        let (mut m, b) = serving("duty-restored", 113);
        assert_eq!(m.duty_tags(), 4);
        let live = m.e.live.as_mut().unwrap();
        let keys = hp_identity::backup::RecoveryKeys::derive(&SecretBytes::from_array([7; 32]));
        let list = hp_identity::backup::Backup { blocked: vec![b], own_aks: vec![], contacts: vec![] }.encode().0;
        let tag = [3; 8];
        let sealed = keys.seal(&tag, &list, &mut TestRng::seeded(2));
        live.recovery = Some(keys);
        live.restoring = vec![tag];
        assert_eq!(live.try_restore(&sealed, T0 + 1, &mut TestRng::seeded(3)), Some(1));
        assert_eq!(m.duty_tags(), 0, "the blocked account's");
    }

    /// Test M5 (engine part): blocking a served owner drops its duty from the router.
    #[test]
    fn blocking_a_served_owner_drops_its_duty() {
        let (mut m, b) = serving("duty-block", 103);
        m.e.refresh_contacts();
        assert_eq!(m.duty_tags(), 4);
        m.e.command(1, Command::Block { conv: ConvId(conv_of(&b)) });
        assert_eq!(m.duty_tags(), 0, "no tag of the blocked owner is advertised");
        assert!(mailbox_store::duties(&m.e.live.as_ref().unwrap().store).unwrap().is_empty());
    }

    /// A content object of `peer`'s device `from` through the engine's own path (`IdOp::Control`).
    fn control(m: &mut Eng, peer: &[u8; 32], ct: u8, bytes: Vec<u8>, from: [u8; 16], now: u64) {
        let live = m.e.live.as_mut().unwrap();
        live.identity_op(IdOp::Control(*peer, ct, zeroize::Zeroizing::new(bytes), Some(from)), now, &mut *m.e.plat.rng, &m.ev);
    }

    /// Whether `m` hands a bundle for the owner's device `dev` (under tag key `k` and the mailbox
    /// key of [`serving`], built at `T0`) to that device when it comes six days later: past the
    /// epochs of its interest filter, so by the duty alone (case D').
    fn handed_over(m: &mut Eng, k: &SecretKey32, dev: [u8; 16], seed: u8) -> bool {
        handed_over_to(m, k, k, dev, seed)
    }

    /// [`handed_over`] to a device whose own set has the tag key `has`.
    fn handed_over_to(m: &mut Eng, k: &SecretKey32, has: &SecretKey32, dev: [u8; 16], seed: u8) -> bool {
        use hp_crypto::{postage_mint, tag, TagKind};
        use hp_wire::{BundleFields, BundleKind, Payload};
        const DAY: u64 = 86_400_000;
        let key = |b: &[u8; 32]| SecretBytes::from_array(*b);
        let e = T0 / DAY;
        let tags = [tag(&key(k.expose_secret()), TagKind::Device(&dev), e), tag(&key(&[5; 32]), TagKind::Mailbox, e), [seed; 8], [seed ^ 0x55; 8], [seed ^ 0xAA; 8]];
        let mut b = Bundle::new(
            BundleKind::Msg,
            BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: ((T0 + 20 * DAY) / 60_000) as u32, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new([seed; 408])) },
        )
        .unwrap();
        b.set_postage_nonce(postage_mint(b.bundle_id(), POSTAGE_BITS_MSG).unwrap());
        let id = *b.bundle_id();
        let mut rng = TestRng::seeded(u64::from(seed));
        let mbox = &mut m.e.live.as_mut().unwrap().router;
        mbox.step(RIn::OracleBundle { bundle: b }, T0, &mut rng);
        assert!(mbox.holds(&id), "control: stored for the owner");
        meets(m, id, has, dev, 900 + u64::from(seed), T0 + 6 * DAY)
    }

    /// Whether `m` hands bundle `id` on `link` to a peer that listens as device `dev` under the tag
    /// key `has`.
    fn meets(m: &mut Eng, id: [u8; 16], has: &SecretKey32, dev: [u8; 16], link: u64, now: u64) -> bool {
        let key = |b: &[u8; 32]| SecretBytes::from_array(*b);
        let mut rng = TestRng::seeded(link);
        let mbox = &mut m.e.live.as_mut().unwrap().router;
        let mut owner = Router::new(RouteParams::production(), now);
        owner.step(RIn::SetSources { own: TagSource { tag_key: key(has.expose_secret()), device_id: dev }, duties: vec![] }, now, &mut rng);
        mbox.step(RIn::Tick, now, &mut rng);
        for r in [&mut *mbox, &mut owner] {
            r.step(RIn::LinkUp { link, frame: FrameSize::S, link_secret: [7; 32], uplink: false, metered: false }, now, &mut rng);
        }
        let mut handed = false;
        for _ in 0..300 {
            let mut any = false;
            for side in [true, false] {
                let (a, b) = if side { (&mut *mbox, &mut owner) } else { (&mut owner, &mut *mbox) };
                for o in a.step(RIn::Pull { link, max_frames: 1000 }, now, &mut rng) {
                    match o {
                        ROut::Frame { plaintext, .. } => {
                            any = true;
                            b.step(RIn::Frame { link, plaintext }, now, &mut rng);
                        }
                        ROut::Event(RouteEvent::Transfer { bundle_id, .. }) => handed |= side && bundle_id == id,
                        _ => {}
                    }
                }
            }
            if !any {
                break;
            }
        }
        mbox.step(RIn::LinkDown { link }, now, &mut rng);
        handed
    }

    /// A mailbox engine and the owner engine it serves, whose manifest it holds.
    fn served_owner(name: &str, seed: u64) -> (Eng, Eng) {
        let mut m = engine(name, seed);
        let b = engine(&format!("{name}-o"), seed + 10);
        m.add(&b.id(), &b.set());
        let (dev, bytes) = (device_id(&b), manifest(&b));
        control(&mut m, &b.id(), ctype::MANIFEST, bytes, dev, T0);
        m.mailbox(&b.id(), ctype::MAILBOX_ASK, ask(0, 5, 1 << 20), T0);
        (m, b)
    }

    fn device_id(b: &Eng) -> [u8; 16] {
        b.e.live.as_ref().unwrap().account.device.device_id
    }

    fn manifest(b: &Eng) -> Vec<u8> {
        account::load_manifest(&b.e.live.as_ref().unwrap().store, &b.id()).unwrap().unwrap().1
    }

    /// `b`'s address key set after a rotation.
    fn rotated(b: &mut Eng) -> AddressKeySet {
        let live = b.e.live.as_mut().unwrap();
        live.store.conn().execute("UPDATE rotation_state SET last_rotation_ms = NULL, pending_since_ms = ?1 WHERE id = 1", [T0 as i64]).unwrap();
        account::rotation_tick(&mut live.store, &live.account, T0, &mut *b.e.plat.rng).unwrap().expect("rotated").aks
    }

    /// The bundles `m` builds for one row to each of `to`, minted as `build_pending` mints them.
    fn built(m: &mut Eng, to: &[[u8; 32]]) -> Vec<Bundle> {
        let (me, mut from_worker) = mpsc::unbounded_channel();
        m.e.me = me;
        m.e.refresh_contacts();
        let live = m.e.live.as_ref().unwrap();
        for (i, a) in to.iter().enumerate() {
            let env = vec![i as u8 + 1; ENVELOPE_LEN];
            live.store.conn().execute("INSERT INTO outbox (envelope, to_account, to_device, created_ms, kind, expiry_ms) VALUES (?1, ?2, ?3, ?4, 0, 0)", params![env, &a[..], &[7u8; 16][..], T0 as i64]).unwrap();
        }
        m.e.build_pending(T0);
        let mut out = Vec::new();
        while out.len() < to.len() {
            let Some(EngineInput::Built(v)) = from_worker.blocking_recv() else { panic!("the worker stopped") };
            out.extend(v);
        }
        out.sort_by_key(|(row, _, _)| *row);
        out.into_iter().map(|(_, b, _)| b).collect()
    }

    /// A contact M that has this device's tags can send it a setup in another account's name. Whether
    /// that account is a contact here, blocked, or not known, whether the hold is full or the device
    /// it claims is one of the contact's: the router does the same with every one of the bundles
    /// (orch, issue #1, 8015953990 point 2). Before, only those of a contact's name left the store,
    /// and the next summary said so. One that opens with nothing here is carried on.
    #[test]
    fn a_setup_in_anothers_name_does_not_show_whether_that_is_a_contact() {
        use hp_session::{Device, Known};
        use hp_wire::{BundleFields, BundleKind, Payload};
        let key = |i: u8| SecretBytes::<32>::from_array([i; 32]);
        let device = |acc: [u8; 32], i: u8| Device::new(acc, [i; 16], hp_crypto::XWingSecretKey::from_seed(key(i)), 1, hp_crypto::XwhSecretKey::from_seed(key(i ^ 0x80)));
        let known = |d: &Device| {
            let (spk_id, spk_pub) = d.spk_public();
            Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
        };
        let (contact, blocked, unknown) = ([0x81u8; 32], [0x82; 32], [0x83; 32]);
        let mut m = engine("others-name", 171);
        let live = m.e.live.as_mut().unwrap();
        live.dev.known.push(known(&device(contact, 1)));
        live.dev.known.push(known(&device(blocked, 2)));
        live.dev.block(blocked);
        let me = known(&live.dev);
        let tag0 = outbound::device_tag(&SecretBytes::from_array(*account::own_aks(&live.store, &live.account).unwrap().tag_key.expose_secret()), &me.device_id, T0);
        let mut rng = TestRng::seeded(172);
        let mut seed = 0;
        // what the router has of each bundle of the setup afterwards, and what the session said
        let mut run = |m: &mut Eng, acc: [u8; 32], dev: u8, to: &Known| {
            // M's own keys, whoever's device it claims to be
            seed += 1;
            let mut a = Device::new(acc, [dev; 16], hp_crypto::XWingSecretKey::from_seed(key(0x40 + seed)), 1, hp_crypto::XwhSecretKey::from_seed(key(0xC0 + seed)));
            a.known = vec![to.clone()];
            let mut left = Vec::new();
            for e in a.setup(to, None, T0, &mut rng).unwrap() {
                let SEv::Emit { envelope, .. } = e else { continue };
                let tags = [tag0, [1; 8], [2; 8], [3; 8], [seed; 8]];
                let mut b = Bundle::new(BundleKind::Msg, BundleFields { priority: 2, hops_left: 32, copies: 4, expiry: ((T0 + 86_400_000) / 60_000) as u32, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new(envelope)) }).unwrap();
                b.set_postage_nonce(hp_crypto::postage_mint(b.bundle_id(), POSTAGE_BITS_MSG).unwrap());
                let id = *b.bundle_id();
                let live = m.e.live.as_mut().unwrap();
                let outs = live.router.step(RIn::OracleBundle { bundle: b }, T0, &mut TestRng::seeded(1));
                live.handle_router(outs, T0, &mut TestRng::seeded(2));
                m.e.commit_and_release();
                let live = m.e.live.as_mut().unwrap();
                left.push((live.router.holds(&id), live.router.no_room().len()));
            }
            (left, m.e.live.as_ref().unwrap().dev.held_setups())
        };
        let (consumed, held) = run(&mut m, contact, 11, &me);
        assert_eq!(held, 1, "control: held for the contact's next manifest");
        assert!(consumed.iter().all(|x| *x == (false, 0)), "control: {consumed:?}");
        for (name, acc, dev) in [("a second one for the same device", contact, 11), ("the contact's own device", contact, 1), ("a blocked account's device", blocked, 2), ("a new device of a blocked account", blocked, 12), ("nobody known", unknown, 13)] {
            let (left, held) = run(&mut m, acc, dev, &me);
            assert_eq!(held, 1, "control: {name} is not held");
            assert_eq!(left, consumed, "{name}");
        }
        // one that is for another device's keys opens nothing here
        let (left, _) = run(&mut m, contact, 14, &known(&device([0x84; 32], 20)));
        assert_eq!(left.last(), Some(&(true, 0)), "carried on");
    }

    /// Orch's condition (M5a §5.3): a mailbox lists the mailbox tags of the owner it serves in its
    /// interest filter, so a bundle of its own under one of them shows whoever gets it that this
    /// device wrote it. No own bundle carries a tag that the filter lists now or lists in one of
    /// the next 3 epochs: not one to the served owner, and not one to a third contact whose set has
    /// that key (a contact may give this mailbox any key as its own). The owner's other mailbox
    /// takes one slot, and the others are random; a contact with no other mailbox gets a bundle as
    /// one without mailboxes has, with the usual lifetime. The same for a duty that is released or whose quota holds
    /// nothing, though the filter lists nothing for it.
    #[test]
    fn no_own_bundle_carries_a_mailbox_tag_that_this_device_serves() {
        const DAY: u64 = 86_400_000;
        let keys = |ks: &[u8]| ks.iter().map(|k| SecretKey32::from_bytes([*k; 32])).collect::<Vec<_>>();
        for (i, duty) in ["serving", "quota 0", "released"].into_iter().enumerate() {
            let i = i as u64;
            let mut m = engine(&format!("own-tags-{i}"), 161 + i);
            let (v, w, x) = ([0x71u8; 32], [0x72; 32], [0x73; 32]);
            for (c, ks) in [(&v, &[5u8, 6][..]), (&w, &[5]), (&x, &[8])] {
                let mut set = m.set();
                set.tag_key = SecretKey32::from_bytes([c[0] ^ 0xFF; 32]);
                set.mbox_keys = keys(ks);
                m.add(c, &set);
            }
            m.mailbox(&v, ctype::MAILBOX_ASK, ask(0, 5, if duty == "quota 0" { 0 } else { 1 << 20 }), T0);
            if duty == "released" {
                m.mailbox(&v, ctype::MAILBOX_RELEASE, hp_wire::sync::MailboxRelease { slot: 0 }.encode().unwrap().to_vec(), T0 + 1);
            }
            let duties = mailbox_store::duties(&m.e.live.as_ref().unwrap().store).unwrap();
            assert_eq!(duties.iter().map(|d| d.serving).collect::<Vec<_>>(), [duty != "released"], "control: {duty}");
            // what the filter lists today and in the next 3 epochs
            let of = |k: u8, n: u64| (0..n).map(|e| hp_crypto::tag(&SecretBytes::from_array([k; 32]), hp_crypto::TagKind::Mailbox, T0 / DAY + e)).collect::<BTreeSet<[u8; 8]>>();
            let served = of(5, 7);
            assert!(m.e.live.as_ref().unwrap().router.duty_tags().iter().all(|t| served.contains(t)));
            assert_eq!(m.duty_tags(), if duty == "serving" { 4 } else { 0 });
            let to: Vec<[u8; 32]> = [v, w, x].into_iter().cycle().take(12).collect();
            let mut lives = BTreeSet::new();
            for (b, a) in built(&mut m, &to).iter().zip(&to) {
                assert!(b.tags().iter().all(|t| !served.contains(t)), "{duty}: a tag this device's own filter lists");
                let life = u64::from(b.expiry()) * 60_000 - T0;
                if *a == w {
                    assert!(b.tags()[1..4].iter().all(|t| !of(6, 7).contains(t) && !of(8, 7).contains(t)), "random slots");
                    // less up to 6 h, to the minute (rule 5)
                    assert!((outbound::LIFETIME_MS - 6 * DAY / 24 - 60_000..=outbound::LIFETIME_MS).contains(&life), "{duty}: the usual lifetime, as without mailboxes");
                    lives.insert(life);
                } else {
                    // of the last day the mailbox lists (§5.3) and of no other
                    let k = if *a == v { 6 } else { 8 };
                    let last: BTreeSet<_> = of(k, 4).difference(&of(k, 3)).copied().collect();
                    let found: BTreeSet<_> = b.tags()[1..4].iter().copied().collect::<BTreeSet<_>>().intersection(&of(k, 7)).copied().collect();
                    assert_eq!(found, last, "{duty}: the other mailbox has one slot");
                    assert!(life > 20 * DAY, "{duty}: the mailbox lifetime");
                }
            }
            assert!(lives.len() > 1, "{duty}: made at the same time, but not with the same end");
        }
    }

    /// `who`'s value of a link that this device dialed and `who` accepted.
    fn theirs(link: u64, who: DevKey) -> [u8; 16] {
        BindValues::value(&BindValues::of(&[link as u8; 32], true).other, &who)
    }

    /// Orch's condition (M5a §5.4): a contact of the owner claims the tags of the owner's device on a
    /// link and takes an account-tag bundle: it stays on offer to the device itself. The device's
    /// link, bound to it in a session (`apply_bindings`), is what the router records a hand-over
    /// on; after that link went down and came back, the device is not given it again.
    #[test]
    fn a_hand_over_counts_only_on_the_owner_devices_bound_link() {
        use hp_crypto::{postage_mint, tag, TagKind};
        use hp_wire::{BundleFields, BundleKind, Payload};
        const DAY: u64 = 86_400_000;
        let (mut m, b) = served_owner("duty-proof", 131);
        m.e.refresh_contacts();
        let (dev, k, owner) = (device_id(&b), b.set().tag_key, b.id());
        let key = |b: &[u8; 32]| SecretBytes::from_array(*b);
        let tags = [tag(&key(k.expose_secret()), TagKind::Account, T0 / DAY), tag(&key(&[5; 32]), TagKind::Mailbox, T0 / DAY), [1; 8], [2; 8], [3; 8]];
        let mut x = Bundle::new(
            BundleKind::Msg,
            BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: ((T0 + 20 * DAY) / 60_000) as u32, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new([4; 408])) },
        )
        .unwrap();
        x.set_postage_nonce(postage_mint(x.bundle_id(), POSTAGE_BITS_MSG).unwrap());
        let id = *x.bundle_id();
        m.e.live.as_mut().unwrap().router.step(RIn::OracleBundle { bundle: x }, T0, &mut TestRng::seeded(1));
        assert!(meets(&mut m, id, &k, dev, 901, T0 + 6 * DAY + 1_000), "control: a claim gets a copy");
        assert!(meets(&mut m, id, &k, dev, 902, T0 + 6 * DAY + 10_000), "and leaves it on offer");
        let bind = |m: &mut Eng, link: u64, now: u64| {
            let live = m.e.live.as_mut().unwrap();
            live.link_bind.insert(link, BindValues::of(&[link as u8; 32], true));
            live.bindings_in.push((owner, dev, true, theirs(link, (owner, dev)), None));
            live.apply_bindings(now, &mut *m.e.plat.rng);
            assert_eq!(live.bound.get(&link), Some(&(owner, dev)), "control: bound");
        };
        bind(&mut m, 903, T0 + 6 * DAY + 20_000);
        assert!(meets(&mut m, id, &k, dev, 903, T0 + 6 * DAY + 20_000), "the device itself still gets it");
        m.e.live.as_mut().unwrap().bound.remove(&903);
        bind(&mut m, 904, T0 + 6 * DAY + 30_000);
        assert!(!meets(&mut m, id, &k, dev, 904, T0 + 6 * DAY + 30_000), "once");
    }

    /// A binding that ends (its device was revoked, or its contact is gone) ends for the mailbox
    /// hand-overs too: the router once kept the device as proven on that link (merge of 6d with the
    /// end of bindings).
    #[test]
    fn a_link_whose_binding_ended_is_no_proven_owners_link() {
        let (mut m, b) = served_owner("duty-unbound", 131);
        m.e.refresh_contacts();
        let (owner, dev) = (b.id(), device_id(&b));
        let live = m.e.live.as_mut().unwrap();
        live.link_bind.insert(905, BindValues::of(&[0x89; 32], true));
        live.bindings_in.push((owner, dev, true, theirs(905, (owner, dev)), None));
        live.apply_bindings(T0 + 1, &mut TestRng::seeded(1));
        assert_eq!(live.router.link_device(905), Some((owner, dev)), "control: proven");
        live.dev.known.retain(|k| k.account != owner);
        live.drop_stale_bindings(T0 + 2, &mut TestRng::seeded(2));
        assert_eq!((live.bound.get(&905), live.router.link_device(905), live.router.is_bound(905)), (None, None, false));
    }

    /// The review of 6d (bug A): a served owner's new address key set gives the router the duty
    /// with its new tag key at once, so what is stored for the owner under the new device tags is
    /// handed over. It once waited for another duty change or a restart.
    #[test]
    fn a_served_owners_new_set_reaches_the_router_and_its_bundles_are_handed_over() {
        let (mut m, mut b) = served_owner("duty-rotate", 121);
        let (dev, old) = (device_id(&b), b.set());
        assert!(handed_over(&mut m, &old.tag_key, dev, 1), "control: handed over under the set of the ask");
        let set = rotated(&mut b);
        control(&mut m, &b.id(), ctype::ADDRESS_KEY_SET, set.encode().unwrap().to_vec(), dev, T0 + 1);
        assert!(handed_over(&mut m, &set.tag_key, dev, 2), "handed over under the owner's new set");
    }

    /// What a mailbox holds under the owner's previous set goes to the owner's devices: to one with
    /// the new set (its old one no longer listened on), and to one that missed the rotation. One
    /// that claims the old set's tags gets nothing made under the new one.
    #[test]
    fn what_is_held_under_the_owners_previous_set_is_handed_over() {
        let (mut m, mut b) = served_owner("duty-prev", 127);
        let (dev, old) = (device_id(&b), b.set());
        let set = rotated(&mut b);
        control(&mut m, &b.id(), ctype::ADDRESS_KEY_SET, set.encode().unwrap().to_vec(), dev, T0 + 1);
        assert!(handed_over_to(&mut m, &old.tag_key, &set.tag_key, dev, 1), "to a device with the new set");
        assert!(handed_over_to(&mut m, &old.tag_key, &old.tag_key, dev, 2), "to one that missed the rotation");
        assert!(!handed_over_to(&mut m, &set.tag_key, &old.tag_key, dev, 3), "nothing of the new set for the old one's tags");
        // after a start too: the duties are built from the stored sets
        m.e.live.as_mut().unwrap().set_duties(T0 + 2, &mut TestRng::seeded(1));
        assert!(handed_over_to(&mut m, &old.tag_key, &set.tag_key, dev, 4));
    }

    /// The owner's end (M5a §5.2): after a rotation the account's old mailbox keys are held, and a
    /// bundle under one goes to the session, also once the old set itself is deleted (its
    /// listening ended) and the keys are only held; they are in no interest filter. When their
    /// hold ends they are gone from the router and the store.
    #[test]
    fn an_own_device_takes_what_a_mailbox_held_under_its_old_keys() {
        const DAY: u64 = 86_400_000;
        let mut b = engine("duty-held", 129);
        {
            // a set with a mailbox key, as after an accept
            let live = b.e.live.as_mut().unwrap();
            let k = live.store.sealer().seal(&mut TestRng::seeded(1), "mailbox_own", "key_sealed", &[0], &[9; 32]).unwrap();
            live.store.conn().execute("INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (0, ?1, ?2, 2, 5)", params![&[3u8; 32][..], k]).unwrap();
            account::mailbox_update_tick(&mut live.store, &live.account, T0, &mut TestRng::seeded(2)).unwrap().expect("the key is in the set");
        }
        assert_eq!(b.set().mbox_keys[0].expose_secret(), &[9; 32]);
        rotated(&mut b);
        let opens = |b: &mut Eng, seed: u8, now: u64| -> bool {
            use hp_crypto::{postage_mint, tag, TagKind};
            use hp_wire::{BundleFields, BundleKind, Payload};
            // to an own device, but under a set this device no longer has: slot 0 tells nothing
            let tags = [[seed; 8], tag(&SecretBytes::from_array([9; 32]), TagKind::Mailbox, T0 / DAY), [seed ^ 0x55; 8], [seed ^ 0xAA; 8], [seed ^ 0x33; 8]];
            let mut x = Bundle::new(
                BundleKind::Msg,
                BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: ((T0 + 60 * DAY) / 60_000) as u32, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new([seed; 408])) },
            )
            .unwrap();
            x.set_postage_nonce(postage_mint(x.bundle_id(), POSTAGE_BITS_MSG).unwrap());
            let live = b.e.live.as_mut().unwrap();
            live.router.step(RIn::OracleBundle { bundle: x }, now, &mut TestRng::seeded(3)).iter().any(|o| matches!(o, ROut::ToSession { .. }))
        };
        let at = |b: &mut Eng, now: u64| {
            b.e.plat.clock = Arc::new(At(now));
            let live = b.e.live.as_mut().unwrap();
            account::rotation_tick(&mut live.store, &live.account, now, &mut TestRng::seeded(4)).unwrap();
            b.e.refresh_extra_tags();
        };
        at(&mut b, T0);
        let mbox: Vec<[u8; 8]> = (0..4).map(|i| hp_crypto::tag(&SecretBytes::from_array([9; 32]), hp_crypto::TagKind::Mailbox, T0 / DAY + i)).collect();
        assert!(b.e.live.as_ref().unwrap().router.listen_tags().iter().all(|t| !mbox.contains(t)), "never advertised");
        assert!(opens(&mut b, 1, T0), "right after the rotation");
        at(&mut b, T0 + 20 * DAY);
        assert!(opens(&mut b, 2, T0 + 20 * DAY), "after its old set is gone");
        at(&mut b, T0 + 40 * DAY);
        let live = b.e.live.as_ref().unwrap();
        assert_eq!(live.store.conn().query_row("SELECT count(*) FROM mailbox_key_held", [], |r| r.get::<_, i64>(0)).unwrap(), 0, "deleted at the end of their hold");
        assert!(!opens(&mut b, 3, T0 + 40 * DAY));
    }

    /// The same for a manifest that adds a device of the served owner.
    #[test]
    fn a_served_owners_new_device_gets_what_its_mailbox_holds() {
        let (mut m, mut b) = served_owner("duty-link", 123);
        let set = b.set();
        let d2 = hp_identity::keys::DeviceKeys::generate(&mut TestRng::seeded(9), &[]);
        let id2 = d2.device_id;
        let live = b.e.live.as_ref().unwrap();
        let keys = live.account.aik(&live.store, &mut *b.e.plat.vault, &mut NoAuth).unwrap();
        let (cur, _) = account::load_manifest(&live.store, &live.account.account_id).unwrap().unwrap();
        let mut devs = cur.devices.clone();
        devs.push(Account { account_id: live.account.account_id, aik_pub: keys.aik_pub.clone(), device: d2, display_name: String::new() }.device_entry(2));
        let m2 = hp_identity::manifest::build_manifest(&keys.aik, devs, vec![], cur.version, T0 / 1000, &mut TestRng::seeded(10)).unwrap();
        control(&mut m, &b.id(), ctype::MANIFEST, m2, device_id(&b), T0 + 1);
        assert!(handed_over(&mut m, &set.tag_key, id2, 3), "handed over to the owner's new device");
    }

    /// Only a served owner's set or manifest sets the duties again: another contact's causes no
    /// router step (the router's duties, emptied by hand here, stay empty).
    #[test]
    fn a_contact_that_is_not_served_sets_no_duties() {
        let (mut m, mut b) = served_owner("duty-other", 125);
        let mut c = engine("duty-other-c", 145);
        m.add(&c.id(), &c.set());
        m.e.live.as_mut().unwrap().router.step(RIn::SetDuties(vec![]), T0, &mut TestRng::seeded(1));
        assert_eq!(m.duty_tags(), 0);
        let (cd, cm) = (device_id(&c), manifest(&c));
        control(&mut m, &c.id(), ctype::MANIFEST, cm, cd, T0 + 1);
        let set = rotated(&mut c);
        control(&mut m, &c.id(), ctype::ADDRESS_KEY_SET, set.encode().unwrap().to_vec(), cd, T0 + 2);
        assert_eq!(account::current_aks(&m.e.live.as_ref().unwrap().store, &c.id()).unwrap().unwrap().aks_version, set.aks_version, "control: the set is taken");
        assert_eq!(m.duty_tags(), 0, "no SetDuties for a contact that is not served");
        let (bd, set) = (device_id(&b), rotated(&mut b));
        control(&mut m, &b.id(), ctype::ADDRESS_KEY_SET, set.encode().unwrap().to_vec(), bd, T0 + 3);
        assert_eq!(m.duty_tags(), 4, "the served owner's set does");
    }

    /// Whether a command or a setting turns mailbox duty off. Every variant is listed (the match
    /// has no wildcard), so a new one cannot be added without being classed here (D17).
    fn turns_duty_off(c: &Command) -> bool {
        match c {
            Command::SetSetting(s) => match s {
                api::Setting::ReadReceipts(_) | api::Setting::LinkPreviews(_) | api::Setting::DisappearDefault(_) | api::Setting::DisplayName(_) => false,
            },
            // M5 ends the duty for the one blocked owner, never the duty itself
            Command::Block { .. } => false,
            Command::CreateAccount { .. }
            | Command::RestoreAccount { .. }
            | Command::ShowPhrase
            | Command::CreateInvite { .. }
            | Command::RevokeInvite { .. }
            | Command::OpenInvite { .. }
            | Command::AnswerRequest { .. }
            | Command::Unblock { .. }
            | Command::SendText { .. }
            | Command::React { .. }
            | Command::Edit { .. }
            | Command::Delete { .. }
            | Command::Forward { .. }
            | Command::MarkRead { .. }
            | Command::SetTyping { .. }
            | Command::SetDisappearing { .. }
            | Command::FetchPreview { .. }
            | Command::ListConversations
            | Command::LoadMessages { .. }
            | Command::RevokeDevice { .. }
            | Command::LinkDevice
            | Command::JoinWithCode { .. }
            | Command::ConfirmJoin { .. }
            | Command::ConfirmLink { .. }
            | Command::CancelLink
            | Command::Stats
            | Command::Foreground(_)
            | Command::Shutdown => false,
            #[cfg(feature = "sim")]
            Command::DropDevlinkLink | Command::SimLan(_) => false,
        }
    }

    /// Test M7 (D17): no setting or command turns duty off. Every `Setting` (and the foreground
    /// switch) is applied to a device serving an owner; its duty and tags stay.
    #[test]
    fn m7_no_setting_or_command_turns_duty_off() {
        let settings = vec![
            api::Setting::ReadReceipts(false),
            api::Setting::LinkPreviews(false),
            api::Setting::DisappearDefault(3_600),
            api::Setting::DisplayName("E2".into()),
        ];
        let mut cmds: Vec<Command> = settings.into_iter().map(Command::SetSetting).collect();
        cmds.extend([Command::Foreground(false), Command::Foreground(true), Command::Stats, Command::ListConversations]);
        assert!(cmds.iter().all(|c| !turns_duty_off(c)));
        let (mut m, b) = serving("duty-m7", 105);
        for (i, c) in cmds.into_iter().enumerate() {
            m.e.command(i as u64 + 1, c);
            assert_eq!(m.duty_tags(), 4, "command {i}");
        }
        let ds = mailbox_store::duties(&m.e.live.as_ref().unwrap().store).unwrap();
        assert_eq!((ds.len(), ds[0].owner, ds[0].serving), (1, b, true));
    }

    /// Test M3 (driver part; the 100 000 random bundles over 8 owners are `hp-route`'s
    /// `m3_quotas_hold_over_100000_random_bundles_and_a_ninth_owner_is_full`): a mailbox serving 8
    /// owners at its total cap keeps the relay-store invariant and answers a ninth owner `full`;
    /// that owner's own driver takes another contact for the slot. Each served owner's bucket has
    /// the quota it asked for, clamped (Q-6d-2).
    #[test]
    fn m3_a_ninth_owner_past_the_cap_is_answered_full_and_takes_another_contact() {
        let mut m = engine("duty-m3", 107);
        let mut o = engine("duty-m3-o", 117);
        let (mid, mset, oid, oset) = (m.id(), m.set(), o.id(), o.set());
        let owners: Vec<[u8; 32]> = (0..8u8).map(|i| [0x10 + i; 32]).collect();
        for w in &owners {
            m.add(w, &oset);
        }
        m.add(&oid, &oset);
        for (i, w) in owners.iter().enumerate() {
            let out = m.on_control(w, ctype::MAILBOX_ASK, &ask(i as u8 % 5, 0x40 + i as u8, (i as u64 + 1) << 20), T0);
            assert!(out.duties, "owner {i} taken");
            let a = MailboxAnswer::decode(&out.sends[0].payload).unwrap();
            assert!(a.accept);
        }
        // the owners' bundles fill the mailbox storage to its cap
        let live = m.e.live.as_mut().unwrap();
        let ds = mailbox_store::duties(&live.store).unwrap();
        assert_eq!(ds.len(), 8);
        let r = live.store.relay();
        for (i, d) in ds.iter().enumerate() {
            assert_eq!(d.quota, (owners.iter().position(|w| *w == d.owner).unwrap() as u64 + 1) << 20, "the asked quota");
            let b = r.ensure_bucket(BucketKind::Mailbox, &d.owner, d.quota).unwrap();
            r.put(b, &[i as u8; 16], 0, T0, T0 + 30 * 24 * HOUR, &vec![0u8; 4_000], hp_store::PutPolicy::Reject).unwrap();
        }
        r.check_invariant().unwrap();
        let used = r.kind_used(BucketKind::Mailbox).unwrap();
        // the total cap: 10 % of the free disk, read at the driver's first tick (`free_disk_bytes`)
        live.duty = crate::duty::Driver::new(&live.store, u64::MAX);
        live.duty.tick(&mut live.store, &live.account, live.repair.hash_key(), || Some(used * 10), T0, &mut *m.e.plat.rng);
        assert_eq!(live.duty.cap(), used);
        // the owner: six contacts seen over the last day, the mailbox the most
        let now_h = T0 / HOUR + 100;
        let now = now_h * HOUR;
        let others: Vec<[u8; 32]> = (1..6u8).map(|i| [0x60 + i; 32]).collect();
        o.add(&mid, &mset);
        for c in &others {
            o.add(c, &mset);
        }
        let ids: Vec<[u8; 32]> = std::iter::once(mid).chain(others.iter().copied()).collect();
        {
            let live = o.e.live.as_mut().unwrap();
            for h in now_h - 23..=now_h {
                for (i, id) in ids.iter().enumerate() {
                    mailbox_store::record_seen(&mut live.store, id, h * HOUR, (h % 24) >= i as u64 * 3).unwrap();
                }
            }
        }
        let live = o.e.live.as_mut().unwrap();
        let out = live.duty.tick(&mut live.store, &live.account, live.repair.hash_key(), || None, now, &mut *o.e.plat.rng);
        let asks: Vec<&crate::duty::Send> = out.sends.iter().filter(|s| s.ctype == ctype::MAILBOX_ASK).collect();
        assert_eq!(asks.len(), 5, "five mailboxes asked");
        assert!(!asks.iter().any(|s| s.to == others[4]), "the sixth contact is not asked");
        let to_m = asks.iter().find(|s| s.to == mid).expect("the mailbox is asked").payload.to_vec();
        let slot = MailboxAsk::decode(&to_m).unwrap().slot;
        // past its cap, the mailbox answers the ninth owner `full`
        let out = m.on_control(&oid, ctype::MAILBOX_ASK, &to_m, now);
        assert!(!out.duties);
        assert_eq!((out.sends.len(), out.sends[0].to, out.sends[0].ctype), (1, oid, ctype::MAILBOX_ANSWER));
        let full = out.sends[0].payload.to_vec();
        assert_eq!(MailboxAnswer::decode(&full).unwrap(), MailboxAnswer { slot, accept: false });
        assert_eq!(mailbox_store::duties(&m.e.live.as_ref().unwrap().store).unwrap().len(), 8);
        m.e.live.as_mut().unwrap().store.relay().check_invariant().unwrap();
        // the owner takes another contact for that slot
        let out = o.on_control(&mid, ctype::MAILBOX_ANSWER, &full, now + 1);
        let again: Vec<(&[u8; 32], u8)> = out.sends.iter().filter(|s| s.ctype == ctype::MAILBOX_ASK).map(|s| (&s.to, MailboxAsk::decode(&s.payload).unwrap().slot)).collect();
        assert_eq!(again, vec![(&others[4], slot)]);
    }
}

/// M5a R1 (orch and the Stand-in's ruling): `RevokeDevice` leaves the engine answering at once
/// (the AIK signature is made off its thread); the revoking manifest is committed and sent in an
/// engine step of its own, and the new address key set in the next one; a contact that takes the
/// manifest refuses the revoked device's messages; a stop between the two steps sends the set at
/// the next start, exactly once.
#[cfg(test)]
mod revoke_step_tests {
    use super::own_fixture::{b_known, linked, Own, B, BD, T0};
    use super::{conv_of, forget_removed, Config, Engine, EngineInput, Platform};
    use crate::api::{Command, ConvId, DeviceId, Event, Secret};
    use crate::power::{Clock, SimulatedPower};
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
    use hp_identity::account;
    use hp_platform::{KeyVault, NoAuth};
    use hp_session::{Device, Event as SEv, Known};
    use hp_store::Store;
    use hp_wire::session::{ctype, ContentObject};
    use std::sync::Arc;
    use std::time::{Duration, Instant};
    use tokio::sync::mpsc;

    pub(super) struct At(u64);
    impl Clock for At {
        fn now_ms(&self) -> u64 {
            self.0
        }
    }

    pub(super) type Inputs = mpsc::UnboundedReceiver<EngineInput>;
    pub(super) type Events = mpsc::UnboundedReceiver<Event>;

    /// E's engine on its stored state at `now`, without links (as `publish_crash_tests`), with
    /// its own inputs (the off-thread work's results) and its events.
    pub(super) fn start(dir: &std::path::Path, vault: Box<dyn KeyVault + Send>, now: u64, seed: u64) -> (Engine, tokio::runtime::Runtime, Inputs, Events) {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (me, mer) = mpsc::unbounded_channel();
        let (ev, evr) = mpsc::unbounded_channel();
        let mut cfg = Config::new(dir.to_path_buf());
        cfg.discovery = false;
        let plat = Platform {
            vault,
            auth: Box::new(NoAuth),
            power: Arc::new(SimulatedPower::full()),
            lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
            clock: Arc::new(At(now)),
            rng: Box::new(TestRng::seeded(seed)),
            net: Arc::new(crate::preview::OsNet),
            internet: Arc::new(hp_net::node::ProductionNet),
        };
        let mut e = Engine::new(cfg, plat, rt.handle().clone(), me, ev);
        e.open_existing().unwrap();
        // contact B has no stored manifest in the fixture: its device as E knows it
        e.live.as_mut().unwrap().dev.known.push(b_known());
        (e, rt, mer, evr)
    }

    pub(super) fn kill(e: Engine) -> Box<dyn KeyVault + Send> {
        let Engine { plat, .. } = e;
        plat.vault
    }

    pub(super) type Row = (Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>);

    pub(super) fn outbox(s: &Store) -> Vec<Row> {
        let mut st = s.conn().prepare("SELECT envelope, to_account, to_device FROM outbox ORDER BY out_id").unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().flatten().collect()
    }

    /// Whether nothing waits but the pair key for own device `n` (M5a §4.6), which a start makes
    /// while `n` is still listed. It goes with `n`, as every row for it.
    fn only_a_pair_key(s: &Store, n: &[u8; 16]) -> bool {
        let mut st = s.conn().prepare("SELECT to_device IS ?1 AND own_ref IS x'08' FROM outbox").unwrap();
        st.query_map([&n[..]], |r| r.get::<_, bool>(0)).unwrap().all(|x| x.unwrap())
    }

    /// The identity objects (and 6d's mailbox asks) of `rows` that reach contact B's device, by content type, and the
    /// rows addressed to own device `n`.
    fn at_b(rows: &[Row], own: &[u8; 32], n: &[u8; 16], b: &mut Device, tag: &mut u64, rng: &mut TestRng, now: u64) -> (Vec<(u8, Vec<u8>)>, usize) {
        let (got, to_n) = at_b_all(rows, own, n, b, tag, rng, now);
        (got.into_iter().filter(|(c, _)| matches!(*c, ctype::MANIFEST | ctype::ADDRESS_KEY_SET | ctype::MAILBOX_ASK)).collect(), to_n)
    }

    /// As `at_b`, with every content object B takes, of any type (and mailbox asks).
    pub(super) fn at_b_all(rows: &[Row], own: &[u8; 32], n: &[u8; 16], b: &mut Device, tag: &mut u64, rng: &mut TestRng, now: u64) -> (Vec<(u8, Vec<u8>)>, usize) {
        let (mut got, mut to_n) = (Vec::new(), 0);
        for (env, acc, dev) in rows {
            let (acc, dev) = (acc.as_deref(), dev.as_deref());
            if acc == Some(&own[..]) && dev == Some(&n[..]) {
                to_n += 1;
            }
            if acc == Some(&B[..]) && dev.is_none_or(|d| d == BD) {
                *tag += 1;
                for ev in b.deliver(*tag, env, now, rng) {
                    match ev {
                        SEv::Msg { content, .. } => {
                            if let Ok(o) = ContentObject::decode(&content) {
                                got.push((o.ctype, o.payload.clone()));
                            }
                        }
                        // 6d: a mailbox ask to B (B is one of E's mailboxes)
                        SEv::Control { ctype: ct @ ctype::MAILBOX_ASK, payload, .. } => got.push((ct, payload.0.to_vec())),
                        _ => {}
                    }
                }
            }
        }
        (got, to_n)
    }

    /// Feeds the engine's own inputs (the off-thread work's results) back to it, one iteration
    /// each, until `done` holds or `secs` pass; Ticks are left to the caller.
    fn run_until(eng: &mut Engine, mer: &mut Inputs, evr: &mut Events, secs: u64, mut done: impl FnMut(&Event) -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            while let Ok(e) = evr.try_recv() {
                if done(&e) {
                    return true;
                }
            }
            match mer.try_recv() {
                Ok(EngineInput::Tick) => {}
                Ok(i) => {
                    eng.input(i);
                    eng.commit_and_release();
                }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        false
    }

    /// E's engine with sessions to contact B and own device N; B with sessions to E and to N.
    pub(super) struct World {
        pub o: Own,
        pub dev_b: Device,
        pub tag: u64,
    }

    pub(super) fn world(name: &str, seed: u64) -> World {
        let mut o = linked(name, seed);
        let own = o.e.account_id;
        let (e_id, n_id) = (o.e.device.device_id, o.n.device.device_id);
        let mut dev_b = Device::new(B, BD, XWingSecretKey::from_seed(SecretBytes::from_array([4; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([5; 32])));
        let known = |d: &Device, id: [u8; 16]| {
            let (spk_id, spk_pub) = d.spk_public();
            Known { account: own, device_id: id, dik_pub: d.dik_public(), spk_id, spk_pub }
        };
        dev_b.known = vec![known(&o.dev_e, e_id), known(&o.dev_n, n_id)];
        // E's session to B (the fixture's setup was never delivered), then N's
        o.dev_e.forget_device(&B, &BD);
        o.dev_e.known.push(b_known());
        let mut tag = 0;
        for d in [&mut o.dev_e, &mut o.dev_n] {
            if !d.known.iter().any(|k| k.account == B) {
                d.known.push(b_known());
            }
            for ev in d.setup(&b_known(), None, T0, &mut o.rng).unwrap() {
                if let SEv::Emit { envelope, .. } = ev {
                    tag += 1;
                    dev_b.deliver(tag, &envelope, T0, &mut o.rng);
                }
            }
        }
        assert!(dev_b.active_session(&own, &e_id).is_some() && dev_b.active_session(&own, &n_id).is_some(), "B holds sessions with E and N");
        hp_session::store::commit_rows(&mut o.store_e, &mut o.dev_e, &[], T0, &mut o.rng, |_| Ok(())).unwrap();
        World { o, dev_b, tag }
    }

    /// N writes `text` to B; whether B reads it.
    fn n_writes(w: &mut World, text: &str, now: u64) -> bool {
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: now, parents: vec![], payload: text.as_bytes().to_vec() };
        let evs = w.o.dev_n.send_content(&B, &c, now, &mut w.o.rng).unwrap();
        let mut read = false;
        for ev in evs {
            if let SEv::Emit { envelope, to } = ev
                && to.is_none_or(|t| t.account == B)
            {
                w.tag += 1;
                read |= w.dev_b.deliver(w.tag, &envelope, now, &mut w.o.rng).iter().any(|e| matches!(e, SEv::Msg { .. }));
            }
        }
        read
    }

    #[test]
    fn revoke_answers_at_once_and_its_manifest_leaves_in_a_step_of_its_own_before_the_new_set() {
        let mut w = world("rv-step", 93);
        let own = w.o.e.account_id;
        let n_id = w.o.n.device.device_id;
        let now = T0 + 60_000;
        assert!(n_writes(&mut w, "before", now), "B reads N before the revocation");
        let (dirs, vault) = (w.o.dirs.clone(), std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1))));
        let (old, old_bytes) = account::load_manifest(&w.o.store_e, &own).unwrap().unwrap();
        let (mut eng, rt, mut mer, mut evr) = start(&dirs[0], Box::new(vault), now, 3);

        // the command and another one right after it are answered within a short bound, before
        // the revocation's signature is made
        let t = Instant::now();
        eng.input(EngineInput::Command(1, Command::RevokeDevice { device: DeviceId(n_id), auth: Secret::new("passphrase".into()) }));
        eng.input(EngineInput::Command(2, Command::LoadMessages { conv: ConvId(conv_of(&B)), limit: 10 }));
        eng.commit_and_release();
        let answered = t.elapsed();
        let mut msgs = false;
        while let Ok(e) = evr.try_recv() {
            msgs |= matches!(e, Event::Messages { .. });
            assert!(!matches!(e, Event::Error { .. }), "{e:?}");
        }
        assert!(msgs, "the next command is answered");
        eprintln!("[r1-node] RevokeDevice and the next command answered in {answered:?}");
        assert!(answered < Duration::from_secs(2), "the engine answers within 2 s of RevokeDevice: {answered:?}");
        let live = eng.live.as_ref().unwrap();
        assert_eq!(account::load_manifest(&live.store, &own).unwrap().unwrap().0.version, old.version, "nothing is stored before the signature");
        assert!(only_a_pair_key(&live.store, &n_id), "nothing of the revocation");

        // the signature comes back: one step commits the revocation and sends the manifest only
        let revoked = run_until(&mut eng, &mut mer, &mut evr, 900, |e| matches!(e, Event::DeviceRevoked { device, .. } if device.0 == n_id));
        assert!(revoked, "DeviceRevoked after the signature");
        eprintln!("[r1-node] DeviceRevoked after {:?}", t.elapsed());
        let rows_a = outbox(&eng.live.as_ref().unwrap().store);
        let (got, to_n) = at_b(&rows_a, &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now);
        assert_eq!(to_n, 0, "N gets nothing");
        let manifests: Vec<&Vec<u8>> = got.iter().filter(|(c, _)| *c == ctype::MANIFEST).map(|(_, p)| p).collect();
        assert_eq!(manifests.len(), 1, "the manifest reaches B in the first step");
        assert!(!got.iter().any(|(c, _)| *c == ctype::ADDRESS_KEY_SET), "the new set waits for the next step");
        // B takes it as the engine does (M1a §5.3, `forget_removed`) and refuses N from then on
        let new = hp_identity::manifest::verify_manifest(manifests[0], Some(&own)).unwrap();
        let d = hp_identity::manifest::decide(Some((&old, &old_bytes)), &new, manifests[0]).unwrap();
        let super::ManifestDecision::Store { removed } = &d else { panic!("{d:?}") };
        forget_removed(&mut w.dev_b, &own, removed);
        assert!(w.dev_b.active_session(&own, &n_id).is_none(), "B dropped N's session");
        assert!(!n_writes(&mut w, "after", now), "B refuses N's message after the manifest");

        // the next step (the tick the revocation asked for) sends the new set; B's device is put
        // back into `known` (the key rotation's refresh reloads it from the stored manifests, and
        // the fixture stores none for B)
        let live = eng.live.as_mut().unwrap();
        if !live.dev.known.iter().any(|k| k.account == B) {
            live.dev.known.push(b_known());
        }
        eng.tick(now);
        eng.commit_and_release();
        let rows_b = outbox(&eng.live.as_ref().unwrap().store);
        let (got, to_n) = at_b(&rows_b[rows_a.len()..], &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now);
        assert_eq!(to_n, 0);
        assert!(!got.iter().any(|(c, _)| *c == ctype::MANIFEST), "the manifest goes once");
        let sets: Vec<_> = got.iter().filter(|(c, _)| *c == ctype::ADDRESS_KEY_SET).collect();
        assert_eq!(sets.len(), 1, "the new set reaches B in the next step");
        let set = hp_wire::AddressKeySet::decode(&sets[0].1).unwrap();
        assert_eq!(set.manifest_version, new.version, "the set names the revoking manifest");
        let _ = kill(eng);
        drop(rt);
        drop(w);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// 6d with R1: a revocation makes new mailbox keys; the ask with the new key goes to the
    /// mailbox with the new set, in the step after the manifest's, never before the manifest.
    #[test]
    fn a_revocations_mailbox_asks_go_with_its_new_set_after_the_manifest() {
        let mut w = world("rv-mbox", 97);
        let own = w.o.e.account_id;
        let n_id = w.o.n.device.device_id;
        let now = T0 + 60_000;
        // B is E's active mailbox in slot 0
        let k = w.o.store_e.sealer().seal(&mut w.o.rng, "mailbox_own", "key_sealed", &[0], &[7; 32]).unwrap();
        w.o.store_e.conn().execute("INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (0, ?1, ?2, 2, 5)", hp_store::sql::params![&B[..], k]).unwrap();
        let (dirs, vault) = (w.o.dirs.clone(), std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1))));
        let (mut eng, rt, mut mer, mut evr) = start(&dirs[0], Box::new(vault), now, 11);
        eng.input(EngineInput::Command(1, Command::RevokeDevice { device: DeviceId(n_id), auth: Secret::new("passphrase".into()) }));
        eng.commit_and_release();
        assert!(run_until(&mut eng, &mut mer, &mut evr, 900, |e| matches!(e, Event::DeviceRevoked { .. })), "revoked");
        let rows_a = outbox(&eng.live.as_ref().unwrap().store);
        let (got, _) = at_b(&rows_a, &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now);
        assert_eq!(got.iter().filter(|(c, _)| *c == ctype::MANIFEST).count(), 1, "the manifest goes first");
        assert!(!got.iter().any(|(c, _)| matches!(*c, ctype::ADDRESS_KEY_SET | ctype::MAILBOX_ASK)), "nothing of the new set in the manifest's step");
        let live = eng.live.as_mut().unwrap();
        if !live.dev.known.iter().any(|kn| kn.account == B) {
            live.dev.known.push(b_known());
        }
        eng.tick(now);
        eng.commit_and_release();
        let rows_b = outbox(&eng.live.as_ref().unwrap().store);
        let (got, to_n) = at_b(&rows_b[rows_a.len()..], &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now);
        assert_eq!(to_n, 0, "N gets nothing");
        let asks: Vec<hp_wire::sync::MailboxAsk> = got.iter().filter(|(c, _)| *c == ctype::MAILBOX_ASK).map(|(_, p)| hp_wire::sync::MailboxAsk::decode(p).unwrap()).collect();
        assert_eq!(asks.len(), 1, "B is asked once, with the set");
        assert_eq!(asks[0].slot, 0);
        assert_ne!(asks[0].key.expose_secret(), &[7; 32], "a new mailbox key");
        let sets: Vec<_> = got.iter().filter(|(c, _)| *c == ctype::ADDRESS_KEY_SET).collect();
        assert_eq!(sets.len(), 1, "the new set in the same step");
        let set = hp_wire::AddressKeySet::decode(&sets[0].1).unwrap();
        assert_eq!(set.mbox_keys.len(), 1);
        assert_eq!(set.mbox_keys[0].expose_secret(), asks[0].key.expose_secret(), "the set names the asked key");
        let _ = kill(eng);
        drop(rt);
        drop(w);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    const FAIL: &str = "CREATE TEMP TRIGGER rv_fail BEFORE INSERT ON outbox BEGIN SELECT RAISE(ABORT, 'injected storage error'); END";

    /// B is E's active mailbox in slot 0 (key `[7; 32]`), and E has a third own device, whose id
    /// this returns. E has no prekey of it, so the sync ops made for it stay in `sync_pending`.
    fn mailbox_and_third_device(w: &mut World) -> [u8; 16] {
        let own = w.o.e.account_id;
        let k = w.o.store_e.sealer().seal(&mut w.o.rng, "mailbox_own", "key_sealed", &[0], &[7; 32]).unwrap();
        w.o.store_e.conn().execute("INSERT INTO mailbox_own (slot, account_id, key_sealed, state, asked_ms) VALUES (0, ?1, ?2, 2, 5)", hp_store::sql::params![&B[..], k]).unwrap();
        // B is seen all along, so the choice has no reason to release it
        for h in 0..24 {
            hp_identity::mailbox_store::record_seen(&mut w.o.store_e, &B, T0 - h * 3_600_000, true).unwrap();
        }
        w.o.store_e.conn().execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('mailbox_choice_ms', ?1)", [&T0.to_be_bytes()[..]]).unwrap();
        let keys = w.o.e.aik(&w.o.store_e, &mut w.o.vault_e, &mut NoAuth).unwrap();
        let dk = hp_identity::keys::DeviceKeys::generate(&mut TestRng::seeded(171), &[]);
        let id = dk.device_id;
        let entry = hp_identity::Account { account_id: own, aik_pub: keys.aik_pub.clone(), device: dk, display_name: String::new() }.device_entry(3);
        let (cur, _) = account::load_manifest(&w.o.store_e, &own).unwrap().unwrap();
        let mut devs = cur.devices.clone();
        devs.push(entry);
        let m = hp_identity::manifest::build_manifest(&keys.aik, devs, vec![], cur.version, 1, &mut w.o.rng).unwrap();
        account::accept_manifest(&mut w.o.store_e, &m, Some(&own), T0).unwrap();
        id
    }

    /// B's device back into `known` (a key rotation's refresh reloads it from the stored
    /// manifests, and the fixture stores none for B), so that what is sent to B reaches it.
    fn know_b(eng: &mut Engine) {
        let live = eng.live.as_mut().unwrap();
        if !live.dev.known.iter().any(|k| k.account == B) {
            live.dev.known.push(b_known());
        }
    }

    /// The waiting sync ops for own device `d` of the own set and the mailbox slots: (kind, the
    /// first mailbox key in it, the op id's counter).
    fn key_ops(s: &Store, d: &[u8; 16]) -> Vec<(u8, [u8; 32], u64)> {
        use hp_wire::sync::SyncBody;
        let mut v = Vec::new();
        for w in hp_identity::syncstore::waiting(s, d).unwrap() {
            let (Some(id), Some(op)) = (w.id, w.op) else { continue };
            match op.body {
                SyncBody::AksUpdate(a) => v.push((w.kind, *a.set.mbox_keys[0].expose_secret(), id.counter)),
                SyncBody::MailboxChoice(c) => v.push((w.kind, *c.key.expose_secret(), id.counter)),
                _ => {}
            }
        }
        v
    }

    /// `got` holds exactly the set and then one ask, for slot 0 with the set's own (new) key,
    /// which it returns.
    fn set_then_ask(got: &[(u8, Vec<u8>)]) -> [u8; 32] {
        let kinds: Vec<u8> = got.iter().map(|(c, _)| *c).collect();
        assert_eq!(kinds, vec![ctype::ADDRESS_KEY_SET, ctype::MAILBOX_ASK], "the new set, then its ask, each once");
        let set = hp_wire::AddressKeySet::decode(&got[0].1).unwrap();
        let ask = hp_wire::sync::MailboxAsk::decode(&got[1].1).unwrap();
        assert_eq!((set.mbox_keys.len(), ask.slot), (1, 0));
        let k = *ask.key.expose_secret();
        assert_ne!(k, [7; 32], "a new mailbox key");
        assert_eq!(set.mbox_keys[0].expose_secret(), &k, "the set names the asked key");
        k
    }

    /// The two kinds of op, with the new key, wait for the third own device.
    fn ops_with(s: &Store, d: &[u8; 16], key: &[u8; 32]) -> Vec<(u8, [u8; 32], u64)> {
        use hp_wire::sync::sync_kind::{AKS_UPDATE, MAILBOX_CHOICE};
        let ops = key_ops(s, d);
        let kinds: Vec<(u8, bool)> = ops.iter().map(|(k, x, _)| (*k, x == key)).collect();
        assert_eq!(kinds, vec![(AKS_UPDATE, true), (MAILBOX_CHOICE, true)], "the kind 7 op and the kind 15 op, with the new key");
        ops
    }

    fn end(w: World, eng: Engine, rt: tokio::runtime::Runtime) {
        let dirs = w.o.dirs.clone();
        let _ = kill(eng);
        drop(rt);
        drop(w);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// One tick at `now` and its commit; what of it reaches B, in order. Nothing goes to N once it
    /// is revoked.
    fn tick_at_b(w: &mut World, eng: &mut Engine, now: u64) -> Vec<(u8, Vec<u8>)> {
        let (own, n_id) = (w.o.e.account_id, w.o.n.device.device_id);
        let before = outbox(&eng.live.as_ref().unwrap().store).len();
        eng.tick(now);
        eng.commit_and_release();
        let s = &eng.live.as_ref().unwrap().store;
        let rows = outbox(s);
        let (got, to_n) = at_b(&rows[before..], &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now);
        let listed = account::load_manifest(s, &own).unwrap().unwrap().0.devices.iter().any(|d| d.device_id == n_id);
        assert!(listed || to_n == 0, "N gets nothing");
        got
    }

    /// N revoked from E, whose mailbox is B and whose third own device is returned: the manifest's
    /// step is committed (B has the manifest and nothing else) and nothing of the new set was made.
    fn revoked_with_a_mailbox(name: &str, seed: u64, now: u64) -> (World, Engine, tokio::runtime::Runtime, [u8; 16]) {
        let mut w = world(name, seed);
        let own = w.o.e.account_id;
        let n_id = w.o.n.device.device_id;
        let c_id = mailbox_and_third_device(&mut w);
        let vault = std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1)));
        let (mut eng, rt, mut mer, mut evr) = start(&w.o.dirs[0], Box::new(vault), now, seed);
        eng.input(EngineInput::Command(1, Command::RevokeDevice { device: DeviceId(n_id), auth: Secret::new("passphrase".into()) }));
        eng.commit_and_release();
        assert!(run_until(&mut eng, &mut mer, &mut evr, 900, |e| matches!(e, Event::DeviceRevoked { .. })), "revoked");
        let s = &eng.live.as_ref().unwrap().store;
        let (got, _) = at_b(&outbox(s), &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now);
        assert_eq!(got.iter().map(|(c, _)| *c).collect::<Vec<_>>(), vec![ctype::MANIFEST], "only the manifest");
        assert!(key_ops(s, &c_id).is_empty(), "no op of the new set before the manifest's commit");
        know_b(&mut eng);
        (w, eng, rt, c_id)
    }

    /// The review of 6d (bug B): a stop between the commit of a revocation's manifest and its set
    /// step. The next start sends the set, the ask with the new mailbox key and the ops for the own
    /// other devices, each once. The asks and the ops once lived only in memory: contacts then used
    /// mailbox keys that no mailbox got, and the other own devices kept the ones N knows.
    #[test]
    fn a_stop_before_the_set_step_still_sends_the_asks_and_the_ops_after_a_restart() {
        let now = T0 + 60_000;
        let (mut w, eng, rt, c_id) = revoked_with_a_mailbox("rv-ask-stop", 131, now);
        let vault = kill(eng);
        drop(rt);
        let now2 = now + 60_000;
        let (mut eng, rt, _mer, _evr) = start(&w.o.dirs[0], vault, now2, 132);
        let key = set_then_ask(&tick_at_b(&mut w, &mut eng, now2));
        let ops = ops_with(&eng.live.as_ref().unwrap().store, &c_id, &key);
        // and once only: at the next minute's check, and after another start
        know_b(&mut eng);
        assert!(tick_at_b(&mut w, &mut eng, now2 + 60_000).is_empty());
        let vault = kill(eng);
        drop(rt);
        let now3 = now2 + 120_000;
        let (mut eng, rt, _mer, _evr) = start(&w.o.dirs[0], vault, now3, 133);
        assert!(tick_at_b(&mut w, &mut eng, now3).is_empty(), "nothing more after another start");
        assert_eq!(key_ops(&eng.live.as_ref().unwrap().store, &c_id), ops, "no op made again");
        end(w, eng, rt);
    }

    /// The crash points around a new set's step: a revocation's (right after the commit of its
    /// manifest, and right before the commit of its set step) and an ordinary rotation's (right
    /// before the commit of its rows). The next start sends the set and the ask with the new
    /// mailbox key, once, and makes the kind 7 and kind 15 ops, once; the manifest's rows were
    /// committed before all of it, or, for the rotation, there is none.
    #[cfg(feature = "crash-points")]
    #[test]
    fn a_crash_around_the_set_step_loses_no_set_ask_or_op() {
        use super::CrashAt;
        for (i, point) in ["after the manifest", "before the set step's commit", "a rotation"].into_iter().enumerate() {
            let seed = 150 + 5 * i as u64;
            let now = T0 + 60_000;
            let mut w = world(&format!("rv-ask-crash-{i}"), seed);
            let (own, n_id) = (w.o.e.account_id, w.o.n.device.device_id);
            let c_id = mailbox_and_third_device(&mut w);
            if i == 2 {
                w.o.store_e.conn().execute("UPDATE rotation_state SET last_rotation_ms = NULL, pending_since_ms = ?1 WHERE id = 1", [now as i64]).unwrap();
            }
            let vault = std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1)));
            let (mut eng, rt, mut mer, mut evr) = start(&w.o.dirs[0], Box::new(vault), now, seed + 1);
            if i < 2 {
                eng.input(EngineInput::Command(1, Command::RevokeDevice { device: DeviceId(n_id), auth: Secret::new("passphrase".into()) }));
                eng.commit_and_release();
                if i == 0 {
                    eng.cfg.crash = Some(CrashAt::MainCommit(eng.crash_n[0] + 1));
                }
                assert!(run_until(&mut eng, &mut mer, &mut evr, 900, |e| matches!(e, Event::DeviceRevoked { .. })), "revoked");
                let deadline = Instant::now() + Duration::from_secs(5);
                while i == 0 && !eng.crashed && Instant::now() < deadline {
                    let _ = run_until(&mut eng, &mut mer, &mut evr, 1, |_| false);
                }
            }
            if i > 0 {
                know_b(&mut eng);
                assert_eq!(eng.crash_n[3], 0, "{point}: no set was sent before");
                eng.cfg.crash = Some(CrashAt::BeforeSetCommit(1));
                eng.tick(now);
                eng.commit_and_release();
            }
            assert!(eng.crashed, "{point}: stopped at the point");
            let rows = outbox(&eng.live.as_ref().unwrap().store);
            let (got, to_n) = at_b(&rows, &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now);
            assert_eq!(got.iter().map(|(c, _)| *c).collect::<Vec<_>>(), if i < 2 { vec![ctype::MANIFEST] } else { vec![] }, "{point}: committed before it");
            assert_eq!(to_n, 0, "{point}: N gets nothing");
            let vault = kill(eng);
            drop(rt);
            let now2 = now + 60_000;
            let (mut eng, rt, _mer, _evr) = start(&w.o.dirs[0], vault, now2, seed + 2);
            let key = set_then_ask(&tick_at_b(&mut w, &mut eng, now2));
            let ops = ops_with(&eng.live.as_ref().unwrap().store, &c_id, &key);
            assert_eq!(account::set_owed(&eng.live.as_ref().unwrap().store).unwrap(), account::SetOwed::default(), "{point}: nothing owed any more");
            // and nothing again at the next check, or after another start
            know_b(&mut eng);
            assert!(tick_at_b(&mut w, &mut eng, now2 + 60_000).is_empty(), "{point}: once");
            let vault = kill(eng);
            drop(rt);
            let now3 = now2 + 120_000;
            let (mut eng, rt, _mer, _evr) = start(&w.o.dirs[0], vault, now3, seed + 3);
            assert!(tick_at_b(&mut w, &mut eng, now3).is_empty(), "{point}: nothing after another start");
            assert_eq!(key_ops(&eng.live.as_ref().unwrap().store, &c_id), ops, "{point}: no op made again");
            end(w, eng, rt);
        }
    }

    /// Bug B without a stop: the commit of the set step fails once. The next minute's check sends
    /// the set and the ask again; the ops, stored in their own transactions, are not made twice.
    #[test]
    fn a_failed_commit_of_the_set_step_sends_the_asks_again() {
        let now = T0 + 60_000;
        let (mut w, mut eng, rt, c_id) = revoked_with_a_mailbox("rv-ask-fail", 134, now);
        eng.live.as_ref().unwrap().store.conn().execute_batch(FAIL).unwrap();
        assert!(tick_at_b(&mut w, &mut eng, now).is_empty(), "nothing goes with the failed commit");
        let before = key_ops(&eng.live.as_ref().unwrap().store, &c_id);
        eng.live.as_ref().unwrap().store.conn().execute_batch("DROP TRIGGER rv_fail").unwrap();
        know_b(&mut eng);
        let key = set_then_ask(&tick_at_b(&mut w, &mut eng, now + 60_000));
        let ops = ops_with(&eng.live.as_ref().unwrap().store, &c_id, &key);
        assert_eq!(ops, before, "the ops of the failed step stand, not made again");
        know_b(&mut eng);
        assert!(tick_at_b(&mut w, &mut eng, now + 120_000).is_empty(), "once");
        end(w, eng, rt);
    }

    /// Bug B for an ordinary rotation: a stop after the rotation and before the commit of its
    /// sends. The next start asks the mailbox with the new key.
    #[test]
    fn a_stop_before_an_ordinary_rotations_commit_still_sends_its_asks_after_a_restart() {
        let mut w = world("rot-ask-stop", 135);
        let c_id = mailbox_and_third_device(&mut w);
        let now = T0 + 60_000;
        w.o.store_e.conn().execute("UPDATE rotation_state SET last_rotation_ms = NULL, pending_since_ms = ?1 WHERE id = 1", [now as i64]).unwrap();
        let vault = std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1)));
        let (mut eng, rt, _mer, _evr) = start(&w.o.dirs[0], Box::new(vault), now, 136);
        eng.tick(now);
        let s = &eng.live.as_ref().unwrap().store;
        let pending: Option<i64> = s.conn().query_row("SELECT pending_since_ms FROM rotation_state WHERE id = 1", [], |r| r.get(0)).unwrap();
        assert!(pending.is_none(), "control: the rotation ran");
        assert!(outbox(s).is_empty(), "the stop comes before the commit");
        let vault = kill(eng);
        drop(rt);
        let now2 = now + 60_000;
        let (mut eng, rt, _mer, _evr) = start(&w.o.dirs[0], vault, now2, 137);
        let key = set_then_ask(&tick_at_b(&mut w, &mut eng, now2));
        let _ = ops_with(&eng.live.as_ref().unwrap().store, &c_id, &key);
        know_b(&mut eng);
        assert!(tick_at_b(&mut w, &mut eng, now2 + 60_000).is_empty(), "once");
        end(w, eng, rt);
    }

    /// A mailbox update (an accepted mailbox's key goes into the set) changes no mailbox key: its
    /// set goes with its kind 7 op, also after a stop before the commit, and asks no mailbox.
    #[test]
    fn a_mailbox_updates_op_goes_after_a_stop_and_it_asks_no_mailbox() {
        let mut w = world("upd-op-stop", 144);
        let c_id = mailbox_and_third_device(&mut w);
        let now = T0 + 60_000;
        let vault = std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1)));
        let (mut eng, rt, _mer, _evr) = start(&w.o.dirs[0], Box::new(vault), now, 145);
        // the update's own transaction, then the stop: before its op, before its sends
        let live = eng.live.as_mut().unwrap();
        account::mailbox_update_tick(&mut live.store, &live.account, now, &mut TestRng::seeded(2)).unwrap().expect("a mailbox update");
        assert!(key_ops(&live.store, &c_id).is_empty());
        let vault = kill(eng);
        drop(rt);
        let (mut eng, rt, _mer, _evr) = start(&w.o.dirs[0], vault, now + 60_000, 146);
        let got = tick_at_b(&mut w, &mut eng, now + 60_000);
        assert_eq!(got.iter().map(|(c, _)| *c).collect::<Vec<_>>(), vec![ctype::ADDRESS_KEY_SET], "the set, no ask");
        let ops = key_ops(&eng.live.as_ref().unwrap().store, &c_id);
        assert_eq!(ops.iter().map(|(k, x, _)| (*k, *x)).collect::<Vec<_>>(), vec![(hp_wire::sync::sync_kind::AKS_UPDATE, [7; 32])]);
        know_b(&mut eng);
        assert!(tick_at_b(&mut w, &mut eng, now + 120_000).is_empty(), "once");
        assert_eq!(key_ops(&eng.live.as_ref().unwrap().store, &c_id), ops, "no op made again");
        end(w, eng, rt);
    }

    /// The good case has no duplicates: after a revocation the set, one ask and one op of each
    /// kind, and nothing more at the next checks or after a start.
    #[test]
    fn a_revocation_that_goes_well_asks_once_and_makes_each_op_once() {
        let now = T0 + 60_000;
        let (mut w, mut eng, rt, c_id) = revoked_with_a_mailbox("rv-ask-good", 138, now);
        let key = set_then_ask(&tick_at_b(&mut w, &mut eng, now));
        let ops = ops_with(&eng.live.as_ref().unwrap().store, &c_id, &key);
        for i in 1..4 {
            know_b(&mut eng);
            assert!(tick_at_b(&mut w, &mut eng, now + i * 60_000).is_empty(), "check {i}");
        }
        let vault = kill(eng);
        drop(rt);
        let now2 = now + 300_000;
        let (mut eng, rt, _mer, _evr) = start(&w.o.dirs[0], vault, now2, 139);
        assert!(tick_at_b(&mut w, &mut eng, now2).is_empty(), "nothing more after a start");
        assert_eq!(key_ops(&eng.live.as_ref().unwrap().store, &c_id), ops, "no op made again");
        end(w, eng, rt);
    }

    /// The order rule after a stop with neither the manifest nor the set sent: both go in one
    /// commit, the manifest first, the ask last. The ops (stored at once, they leave by themselves)
    /// go to the third own device, reachable here, in that commit or later, never in one before it,
    /// however often it fails.
    #[test]
    fn after_a_stop_with_nothing_sent_no_op_leaves_before_the_manifest() {
        let mut w = world("rv-ask-both", 140);
        let c_id = mailbox_and_third_device(&mut w);
        let c_dsk = hp_identity::keys::DeviceKeys::generate(&mut TestRng::seeded(171), &[]).dsk;
        let (c_rec, _) = hp_identity::prekey::create_spk(&c_dsk, c_id, 1, T0 / 1000, &mut w.o.rng).unwrap();
        let own = w.o.e.account_id;
        account::accept_prekey(&mut w.o.store_e, &own, &c_rec, T0).unwrap();
        let to_c = super::known_from_manifest(&w.o.store_e, &own).into_iter().find(|k| k.device_id == c_id).expect("the third device is known");
        w.o.dev_e.setup(&to_c, None, T0, &mut w.o.rng).unwrap();
        hp_session::store::commit_rows(&mut w.o.store_e, &mut w.o.dev_e, &[], T0, &mut w.o.rng, |_| Ok(())).unwrap();
        let now = T0 + 60_000;
        let (_dirs, eng, rt, _evr) = manifest_step_failed(&mut w, 140, now);
        assert!(key_ops(&eng.live.as_ref().unwrap().store, &c_id).is_empty(), "nothing while the set is held");
        let vault = kill(eng);
        drop(rt);
        let now2 = now + 60_000;
        let (mut eng, rt, _mer, _evr) = start(&w.o.dirs[0], vault, now2, 141);
        eng.live.as_ref().unwrap().store.conn().execute_batch(FAIL).unwrap();
        assert!(tick_at_b(&mut w, &mut eng, now2).is_empty());
        assert!(tick_at_b(&mut w, &mut eng, now2 + 1_000).is_empty());
        assert!(outbox(&eng.live.as_ref().unwrap().store).is_empty());
        eng.live.as_ref().unwrap().store.conn().execute_batch("DROP TRIGGER rv_fail").unwrap();
        // storage works again: until the manifest goes, nothing of the set goes by itself
        know_b(&mut eng);
        for s in 2..5 {
            eng.live.as_mut().unwrap().dirty = true;
            assert!(tick_at_b(&mut w, &mut eng, now2 + s * 1_000).is_empty(), "the next minute's check sends both");
            assert!(outbox(&eng.live.as_ref().unwrap().store).is_empty(), "no op to the third device before the manifest");
        }
        let got = tick_at_b(&mut w, &mut eng, now2 + 60_000);
        assert_eq!(got[0].0, ctype::MANIFEST, "the manifest first");
        let _ = set_then_ask(&got[1..]);
        for s in 61..64 {
            assert!(tick_at_b(&mut w, &mut eng, now2 + s * 1_000).is_empty());
        }
        let s = &eng.live.as_ref().unwrap().store;
        assert_eq!(account::set_owed(s).unwrap(), account::SetOwed::default(), "nothing is owed any more");
        // the third device still listens on the old set: it is sent the new one, and its other ops
        // wait until it confirms (M5a §4.3)
        let sent: i64 = s.conn().query_row("SELECT count(*) FROM outbox WHERE kind = ?1 AND to_device = ?2", hp_store::sql::params![super::KIND_AKS_UPDATE, &c_id[..]], |r| r.get(0)).unwrap();
        assert!(sent > 0 && !key_ops(s, &c_id).is_empty(), "the new set goes to the third device first");
        s.conn().execute("DELETE FROM own_aks_lag WHERE device_id = ?1", [&c_id[..]]).unwrap();
        assert!(tick_at_b(&mut w, &mut eng, now2 + 64_000).is_empty());
        let s = &eng.live.as_ref().unwrap().store;
        assert!(key_ops(s, &c_id).is_empty(), "the ops have gone to the third device");
        let kinds: Vec<u8> = s.conn().prepare("SELECT DISTINCT kind FROM sync_lww WHERE kind IN (7, 15) ORDER BY kind").unwrap().query_map([], |r| r.get(0)).unwrap().flatten().collect();
        assert_eq!(kinds, vec![7, 15], "control: they were made");
        end(w, eng, rt);
    }

    /// While a revocation's set is held, the mailbox duty timers wait: the choice is due and its
    /// asks and releases would be lost with the failed commit. It runs at a later check.
    #[test]
    fn the_mailbox_choice_waits_while_a_revocations_set_is_held() {
        let mut w = world("rv-ask-held", 142);
        let _ = mailbox_and_third_device(&mut w);
        let now = T0 + 60_000;
        // the choice is due; B, seen all along, is the only contact: a run only writes its time
        w.o.store_e.conn().execute("DELETE FROM settings WHERE key = 'mailbox_choice_ms'", []).unwrap();
        let (_dirs, mut eng, rt, _evr) = manifest_step_failed(&mut w, 142, now);
        let ran = |eng: &Engine| -> bool { eng.live.as_ref().unwrap().store.conn().query_row("SELECT count(*) FROM settings WHERE key = 'mailbox_choice_ms'", [], |r| r.get::<_, i64>(0)).unwrap() > 0 };
        eng.live.as_mut().unwrap().rotation_checked_ms = 0;
        assert!(tick_at_b(&mut w, &mut eng, now).is_empty());
        assert!(!ran(&eng), "the choice waits while the set is held");
        eng.live.as_ref().unwrap().store.conn().execute_batch("DROP TRIGGER rv_fail").unwrap();
        know_b(&mut eng);
        assert_eq!(tick_at_b(&mut w, &mut eng, now + 1_000).iter().map(|(c, _)| *c).collect::<Vec<_>>(), vec![ctype::MANIFEST]);
        know_b(&mut eng);
        let _ = set_then_ask(&tick_at_b(&mut w, &mut eng, now + 2_000));
        let _ = tick_at_b(&mut w, &mut eng, now + 60_000);
        assert!(ran(&eng), "and runs at a later check");
        end(w, eng, rt);
    }

    /// N is revoked while three of its outbox rows are at work: the bundle of the highest is being
    /// built, one is being stamped, one went without postage on a link. Nothing that comes back
    /// for them touches the revoking manifest's rows, which come next, or reaches N. `again`: with
    /// the numbers given again, as SQLite does without `AUTOINCREMENT` (then the manifest's first
    /// piece was stored with N's late bundle and never sent: `revoke`'s lost manifest, 2026-12-23).
    fn revoked_with_rows_at_work(name: &str, seed: u64, again: bool) {
        let mut w = world(name, seed);
        let own = w.o.e.account_id;
        let n_id = w.o.n.device.device_id;
        let now = T0 + 60_000;
        let (dirs, vault) = (w.o.dirs.clone(), std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1))));
        let (mut eng, rt, mut mer, mut evr) = start(&dirs[0], Box::new(vault), now, seed);
        type R = (i64, Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>);
        let rows = |eng: &Engine| -> Vec<R> {
            let mut st = eng.live.as_ref().unwrap().store.conn().prepare("SELECT out_id, envelope, to_account, to_device, bundle FROM outbox ORDER BY out_id").unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?))).unwrap().map(|r| r.unwrap()).collect()
        };
        if again {
            let sql = "CREATE TEMP TRIGGER again AFTER DELETE ON outbox BEGIN UPDATE main.sqlite_sequence SET seq = (SELECT ifnull(max(out_id), 0) FROM main.outbox) WHERE name = 'outbox'; END";
            eng.live.as_ref().unwrap().store.conn().execute_batch(sql).unwrap();
        }

        // three messages to N alone are queued, and their bundles are being built
        let live = eng.live.as_mut().unwrap();
        hp_identity::syncstore::block_with_op(&mut live.store, None, &live.account, &[9; 32], 1, now, &mut TestRng::seeded(1)).unwrap();
        let op = hp_identity::syncstore::waiting(&live.store, &n_id).unwrap().remove(0).op.unwrap();
        for _ in 0..3 {
            let evs = live.dev.send_sync_to(&n_id, &ContentObject { ctype: ctype::SYNC, sent_ms: now, parents: vec![], payload: op.encode().unwrap().to_vec() }, now, &mut *eng.plat.rng).unwrap();
            live.out.extend(super::out_rows(&own, &own, &evs).0);
        }
        live.dirty = true;
        eng.commit_and_release();
        let queued = rows(&eng);
        assert!(queued.len() >= 3 && queued.iter().all(|r| r.3.as_deref() == Some(&n_id[..])));
        let ids: Vec<i64> = queued.iter().map(|r| r.0).collect();
        let last = *ids.last().unwrap();
        // the first is in the late stamps' queue, the second went on a link, the others are
        // still being built
        let live = eng.live.as_mut().unwrap();
        assert!(ids.iter().all(|r| live.building.contains(r)));
        live.stamping.insert(ids[0]);
        live.direct_rows.insert(ids[1], (vec![77], now));

        // N is revoked before the worker hands the bundles in
        eng.input(EngineInput::Command(1, Command::RevokeDevice { device: DeviceId(n_id), auth: Secret::new("passphrase".into()) }));
        eng.commit_and_release();
        let mut late = Vec::new();
        let end = Instant::now() + Duration::from_secs(900);
        let mut revoked = false;
        while !(revoked && ids.iter().all(|i| late.iter().any(|(r, _, _)| r == i))) {
            assert!(Instant::now() < end, "revoked: {revoked}");
            match mer.try_recv() {
                Ok(EngineInput::Tick) => {}
                Ok(EngineInput::Built(v)) => late.extend(v),
                Ok(i) => {
                    eng.input(i);
                    eng.commit_and_release();
                }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
            while let Ok(e) = evr.try_recv() {
                revoked |= matches!(e, Event::DeviceRevoked { .. });
            }
        }
        let after = rows(&eng);
        assert!(after.len() > ids.len() && after.iter().all(|r| r.2.as_deref() == Some(&B[..]) && r.4.is_none()), "N's rows went, the manifest's for B wait to be built");
        if again {
            assert!(ids.iter().all(|i| after.iter().any(|r| r.0 == *i)), "control: the numbers are given again");
        } else {
            assert!(after.iter().all(|r| r.0 > last), "no number is given again");
        }

        // the late bundles come in, and the late stamp (the fixture knows no address of B: a fixed
        // tag stands for it)
        eng.live.as_ref().unwrap().store.conn().execute("UPDATE outbox SET tag0 = ?1", [&[0xB; 8][..]]).unwrap();
        let old: Vec<[u8; 16]> = late.iter().map(|(_, b, _)| *b.bundle_id()).collect();
        eng.input(EngineInput::Built(late));
        eng.commit_and_release();
        let live = eng.live.as_ref().unwrap();
        assert!(old.iter().all(|id| !live.router.holds(id)), "nothing more goes to the revoked device");
        assert!(rows(&eng).iter().all(|r| r.4.is_none()), "every new row still waits for its own bundle");
        // a row that has got the number of one being stamped keeps its turn (a lost link makes
        // it due)
        let live = eng.live.as_mut().unwrap();
        live.direct_rows.insert(ids[0], (vec![77], 0));
        eng.stamp_later(now);
        assert!(eng.live.as_ref().unwrap().direct_rows.contains_key(&ids[0]), "its turn is not lost");
        eng.input(EngineInput::Stamped(ids[0], old[0], [1; 8]));
        eng.commit_and_release();
        assert!(eng.live.as_ref().unwrap().stamping.is_empty());

        // every piece of the manifest is built with its own envelope
        while rows(&eng).iter().any(|r| r.4.is_none()) {
            assert!(Instant::now() < end);
            match mer.try_recv() {
                Ok(EngineInput::Tick) => {}
                Ok(i) => {
                    eng.input(i);
                    eng.commit_and_release();
                }
                Err(_) => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        let built = rows(&eng);
        assert_eq!(built.iter().map(|r| (r.0, &r.1)).collect::<Vec<_>>(), after.iter().map(|r| (r.0, &r.1)).collect::<Vec<_>>());
        for (r, env, _, _, bundle) in built {
            let b = hp_wire::Bundle::decode(&bundle.unwrap()).unwrap();
            assert!(matches!(b.payload(), hp_wire::Payload::Sealed(p) if p[..] == env[..]), "row {r}");
            assert!(eng.live.as_ref().unwrap().router.holds(b.bundle_id()), "row {r} is with the router");
        }
        let live = eng.live.as_ref().unwrap();
        assert!(live.building.is_empty(), "nothing waits for a deleted row's build");
        // what was remembered of the deleted rows goes at the next look, and changes nothing
        eng.live.as_mut().unwrap().direct_rows.values_mut().for_each(|(_, at)| *at = 0);
        eng.stamp_later(now);
        let live = eng.live.as_ref().unwrap();
        assert!(live.direct_rows.is_empty() && live.stamping.is_empty());
        let _ = kill(eng);
        drop(rt);
        drop(w);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn a_revoked_devices_rows_at_work_leave_the_manifests_rows_alone() {
        revoked_with_rows_at_work("rv-row", 96, false);
    }

    #[test]
    fn a_late_bundle_is_not_stored_in_another_row_that_got_its_number() {
        revoked_with_rows_at_work("rv-row-again", 98, true);
    }

    /// The set step's tick also runs a rotation that became due meanwhile (a `Block` in the
    /// manifest step's batch, its rotation held) and the minute's rotation check: the rotation
    /// that ran is followed by the contacts' view, the old set's tags and presence, though the
    /// second call in the same tick has nothing to rotate.
    #[test]
    fn a_rotation_run_at_the_set_step_is_followed_up_when_the_rotation_check_is_due_in_the_same_tick() {
        let mut w = world("rv-follow", 95);
        let n_id = w.o.n.device.device_id;
        let now = T0 + 60_000;
        let (dirs, vault) = (w.o.dirs.clone(), std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1))));
        let (mut eng, rt, mut mer, mut evr) = start(&dirs[0], Box::new(vault), now, 7);
        eng.input(EngineInput::Command(1, Command::RevokeDevice { device: DeviceId(n_id), auth: Secret::new("passphrase".into()) }));
        eng.commit_and_release();
        assert!(run_until(&mut eng, &mut mer, &mut evr, 900, |e| matches!(e, Event::DeviceRevoked { .. })), "revoked");
        let live = eng.live.as_mut().unwrap();
        assert!(live.aks_after_revoke, "the set waits for the next tick");
        assert!(live.contacts.contains_key(&B), "B is a contact");
        // a rotation pending and due (as a `Block`'s, held in the manifest step), and the
        // minute's rotation check due in the same tick
        live.store.conn().execute("UPDATE rotation_state SET last_rotation_ms = NULL, pending_since_ms = ?1 WHERE id = 1", [now as i64]).unwrap();
        live.rotation_checked_ms = 0;
        // the contacts' view as it was before the rotation; the follow-up reloads it
        live.contacts.remove(&B);
        eng.tick(now);
        eng.commit_and_release();
        let live = eng.live.as_ref().unwrap();
        assert!(!live.aks_after_revoke);
        assert!(live.contacts.contains_key(&B), "the rotation that ran in this tick was followed up");
        let _ = kill(eng);
        drop(rt);
        drop(w);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn a_stop_between_the_manifest_step_and_the_set_step_sends_the_set_at_the_next_start_once() {
        let mut w = world("rv-stop", 94);
        let own = w.o.e.account_id;
        let n_id = w.o.n.device.device_id;
        let now = T0 + 60_000;
        let (dirs, vault) = (w.o.dirs.clone(), std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1))));
        let (mut eng, rt, mut mer, mut evr) = start(&dirs[0], Box::new(vault), now, 4);
        eng.input(EngineInput::Command(1, Command::RevokeDevice { device: DeviceId(n_id), auth: Secret::new("passphrase".into()) }));
        eng.commit_and_release();
        assert!(run_until(&mut eng, &mut mer, &mut evr, 900, |e| matches!(e, Event::DeviceRevoked { .. })), "revoked");
        let rows_a = outbox(&eng.live.as_ref().unwrap().store);
        // the stop: the set's step never ran
        let vault = kill(eng);
        drop(rt);
        let (got, _) = at_b(&rows_a, &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now);
        assert!(got.iter().any(|(c, _)| *c == ctype::MANIFEST) && !got.iter().any(|(c, _)| *c == ctype::ADDRESS_KEY_SET));

        // the next start: the first tick sends the set by its mark, and not the manifest again
        let now2 = now + 60_000;
        let (mut eng, rt, _mer, _evr) = start(&dirs[0], vault, now2, 5);
        eng.tick(now2);
        eng.commit_and_release();
        let rows_b = outbox(&eng.live.as_ref().unwrap().store);
        let (got, _) = at_b(&rows_b[rows_a.len()..], &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now2);
        assert!(!got.iter().any(|(c, _)| *c == ctype::MANIFEST), "the manifest is not sent again");
        assert_eq!(got.iter().filter(|(c, _)| *c == ctype::ADDRESS_KEY_SET).count(), 1, "the set goes at the first tick");
        let vault = kill(eng);
        drop(rt);
        // and once only
        let now3 = now2 + 60_000;
        let (mut eng, rt, _mer, _evr) = start(&dirs[0], vault, now3, 6);
        eng.tick(now3);
        eng.commit_and_release();
        assert_eq!(outbox(&eng.live.as_ref().unwrap().store).len(), rows_b.len(), "nothing more");
        let _ = kill(eng);
        drop(rt);
        drop(w);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// One revocation at a time: a second `RevokeDevice` while one is signed gets `Busy`. An own
    /// manifest that changes while the signature is made makes the revocation fail cleanly (the
    /// command answered, nothing stored, never the stale manifest committed), and a stop while
    /// the signature is made leaves no revocation: the next start revokes anew.
    #[test]
    fn a_second_revoke_while_signing_is_busy_and_a_manifest_change_or_a_stop_meanwhile_leaves_no_revocation() {
        use crate::api::ErrorKind;
        let mut w = world("rv-busy", 95);
        let own = w.o.e.account_id;
        let n_id = w.o.n.device.device_id;
        let now = T0 + 60_000;
        let keys = w.o.e.aik(&w.o.store_e, &mut w.o.vault_e, &mut NoAuth).unwrap();
        let (old, _) = account::load_manifest(&w.o.store_e, &own).unwrap().unwrap();
        let newer = hp_identity::manifest::build_manifest(&keys.aik, old.devices.clone(), old.revoked.clone(), old.version, now / 1000, &mut w.o.rng).unwrap();
        let (dirs, vault) = (w.o.dirs.clone(), std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1))));
        let (mut eng, rt, mut mer, mut evr) = start(&dirs[0], Box::new(vault), now, 7);
        let revoke = |eng: &mut Engine, id| {
            eng.input(EngineInput::Command(id, Command::RevokeDevice { device: DeviceId(n_id), auth: Secret::new("passphrase".into()) }));
            eng.commit_and_release();
        };
        let errors = |evr: &mut Events| {
            let mut v = Vec::new();
            while let Ok(e) = evr.try_recv() {
                assert!(!matches!(e, Event::DeviceRevoked { .. }), "{e:?}");
                if let Event::Error { command, kind, .. } = e {
                    v.push((command, kind));
                }
            }
            v
        };
        revoke(&mut eng, 1);
        revoke(&mut eng, 2);
        assert_eq!(errors(&mut evr), vec![(Some(2), ErrorKind::Busy)], "the second revocation is refused while the first is signed");

        // a newer own manifest (still listing N) is stored before the signature comes back
        account::accept_manifest(&mut eng.live.as_mut().unwrap().store, &newer, Some(&own), now).unwrap();
        let failed = run_until(&mut eng, &mut mer, &mut evr, 900, |e| {
            assert!(!matches!(e, Event::DeviceRevoked { .. }), "{e:?}");
            matches!(e, Event::Error { command: Some(1), kind: ErrorKind::Busy, .. })
        });
        assert!(failed, "the revocation signed from the older manifest fails, answering its command");
        let stored = |eng: &Engine| account::load_manifest(&eng.live.as_ref().unwrap().store, &own).unwrap().unwrap();
        let (m, bytes) = stored(&eng);
        assert_eq!(bytes, newer, "the stale revocation is not committed");
        assert!(m.devices.iter().any(|d| d.device_id == n_id));
        assert!(only_a_pair_key(&eng.live.as_ref().unwrap().store, &n_id), "nothing of it is sent");
        assert!(eng.live.as_ref().unwrap().revoking.is_none(), "the next revocation may start");

        // a stop while the next one is signed: nothing is stored, and the next start revokes anew
        revoke(&mut eng, 3);
        assert!(errors(&mut evr).is_empty());
        let vault = kill(eng);
        drop(rt);
        let now2 = now + 60_000;
        let (mut eng, rt, mut mer, mut evr) = start(&dirs[0], vault, now2, 8);
        let (m, _) = stored(&eng);
        assert!(m.version == newer_version(&newer) && m.devices.iter().any(|d| d.device_id == n_id), "no revocation after the stop");
        revoke(&mut eng, 4);
        assert!(run_until(&mut eng, &mut mer, &mut evr, 900, |e| matches!(e, Event::DeviceRevoked { device, .. } if device.0 == n_id)), "revoked at the next start");
        assert!(!stored(&eng).0.devices.iter().any(|d| d.device_id == n_id));
        let _ = kill(eng);
        drop(rt);
        drop(w);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// The crash point right after the commit of the revocation's manifest step
    /// (`CrashAt::MainCommit`, before anything of that step is released): the next start sends
    /// the committed manifest rows and, at its first tick, the new address key set, once; the
    /// manifest is not published again and the revoked device gets nothing.
    #[cfg(feature = "crash-points")]
    #[test]
    fn a_crash_right_after_the_revocation_manifests_commit_sends_the_set_at_the_next_start_once() {
        let mut w = world("rv-crash", 96);
        let own = w.o.e.account_id;
        let n_id = w.o.n.device.device_id;
        let now = T0 + 60_000;
        let (dirs, vault) = (w.o.dirs.clone(), std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1))));
        let (mut eng, rt, mut mer, mut evr) = start(&dirs[0], Box::new(vault), now, 9);
        eng.input(EngineInput::Command(1, Command::RevokeDevice { device: DeviceId(n_id), auth: Secret::new("passphrase".into()) }));
        eng.commit_and_release();
        assert!(only_a_pair_key(&eng.live.as_ref().unwrap().store, &n_id), "nothing is sent before the signature");
        // the crash point at the next main commit: the step that takes the signature
        eng.cfg.crash = Some(super::CrashAt::MainCommit(eng.crash_n[0] + 1));
        assert!(run_until(&mut eng, &mut mer, &mut evr, 900, |e| matches!(e, Event::DeviceRevoked { .. })), "revoked");
        // the step that took the signature: its commit ran, then the crash point
        let deadline = Instant::now() + Duration::from_secs(5);
        while !eng.crashed && Instant::now() < deadline {
            let _ = run_until(&mut eng, &mut mer, &mut evr, 1, |_| false);
        }
        assert!(eng.crashed, "stopped right after the manifest step's commit");
        let rows_a = outbox(&eng.live.as_ref().unwrap().store);
        let vault = kill(eng);
        drop(rt);
        let (got, to_n) = at_b(&rows_a, &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now);
        assert_eq!(to_n, 0, "N gets nothing");
        assert_eq!(got.iter().filter(|(c, _)| *c == ctype::MANIFEST).count(), 1, "the manifest's rows are committed");
        assert!(!got.iter().any(|(c, _)| *c == ctype::ADDRESS_KEY_SET), "the set is not");

        // the next start: the first tick sends the set, not the manifest again; then nothing more
        let now2 = now + 60_000;
        let (mut eng, rt, _mer, _evr) = start(&dirs[0], vault, now2, 10);
        eng.tick(now2);
        eng.commit_and_release();
        let rows_b = outbox(&eng.live.as_ref().unwrap().store);
        let (got, to_n) = at_b(&rows_b[rows_a.len()..], &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now2);
        assert_eq!(to_n, 0);
        assert!(!got.iter().any(|(c, _)| *c == ctype::MANIFEST), "the manifest is not sent again");
        assert_eq!(got.iter().filter(|(c, _)| *c == ctype::ADDRESS_KEY_SET).count(), 1, "the set goes at the first tick");
        let now3 = now2 + 60_000;
        eng.tick(now3);
        eng.commit_and_release();
        assert_eq!(outbox(&eng.live.as_ref().unwrap().store).len(), rows_b.len(), "once");
        let _ = kill(eng);
        drop(rt);
        drop(w);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// N revoked from E, with a storage error at the commit of the manifest step (a temporary
    /// trigger on the outbox, `rv_fail`, makes every insert fail; it stays until dropped). B's
    /// device is back in `known` (the key rotation's refresh reloads it from the stored manifests,
    /// and the fixture stores none for B), so that anything sent to B would reach it.
    fn manifest_step_failed(w: &mut World, seed: u64, now: u64) -> ([std::path::PathBuf; 2], Engine, tokio::runtime::Runtime, Events) {
        let n_id = w.o.n.device.device_id;
        let (dirs, vault) = (w.o.dirs.clone(), std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1))));
        let (mut eng, rt, mut mer, evr) = start(&dirs[0], Box::new(vault), now, seed);
        eng.input(EngineInput::Command(1, Command::RevokeDevice { device: DeviceId(n_id), auth: Secret::new("passphrase".into()) }));
        eng.commit_and_release();
        let end = Instant::now() + Duration::from_secs(900);
        let signed = loop {
            match mer.try_recv() {
                Ok(i @ EngineInput::RevocationSigned(..)) => break i,
                Ok(_) => {}
                Err(_) if Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
                Err(e) => panic!("no signature: {e:?}"),
            }
        };
        let fail = "CREATE TEMP TRIGGER rv_fail BEFORE INSERT ON outbox BEGIN SELECT RAISE(ABORT, 'injected storage error'); END";
        eng.live.as_ref().unwrap().store.conn().execute_batch(fail).unwrap();
        // the minute's rotation check stays off: the retry is the next tick's own
        eng.live.as_mut().unwrap().rotation_checked_ms = now;
        // the manifest step: the revocation's own transaction is stored, the commit of its sends fails
        eng.input(signed);
        eng.commit_and_release();
        assert!(outbox(&eng.live.as_ref().unwrap().store).is_empty(), "nothing committed");
        let live = eng.live.as_mut().unwrap();
        if !live.dev.known.iter().any(|k| k.account == B) {
            live.dev.known.push(b_known());
        }
        (dirs, eng, rt, evr)
    }

    /// Orch's ruling on R1: a storage error at the commit of the revocation's manifest step (a
    /// temporary trigger on the outbox makes every insert fail) keeps the new address key set
    /// held. The next ticks retry the commit and send nothing while it fails; the command is told
    /// once that the revocation is pending, and `DeviceRevoked` comes only with the commit that
    /// queues the manifest. No address key set leaves before the manifest, never in its step.
    /// Storage works again at the first tick after the failed step, or after `failing` more ticks.
    /// Stand-in (issue #1): the retries are only the commit; the manifest's rows are sealed once,
    /// so B's session does not move on while the error lasts, and B takes the manifest, the set
    /// and an ordinary message after them however long it lasted.
    fn failed_manifest_commit(name: &str, seed: u64, failing: usize) {
        use crate::api::ErrorKind;
        let mut w = world(name, seed);
        let own = w.o.e.account_id;
        let n_id = w.o.n.device.device_id;
        let now = T0 + 60_000;
        let (dirs, mut eng, rt, mut evr) = manifest_step_failed(&mut w, seed, now);
        let mut evs: Vec<Event> = Vec::new();
        fn drain(evr: &mut Events, evs: &mut Vec<Event>) {
            while let Ok(e) = evr.try_recv() {
                evs.push(e);
            }
        }
        // Stand-in (issue #1): nothing is sealed again while the commit fails; each seal moved B's
        // session on, and past `MAX_SKIPPED_KEYS` lost messages B refused the manifest
        let sent = |eng: &Engine| -> u32 { eng.live.as_ref().unwrap().dev.sessions.iter().filter(|s| s.peer_account == B).map(|s| s.ec.ns).sum() };
        let sent0 = sent(&eng);
        // the commit keeps failing for a few ticks: nothing goes, the set stays held
        for _ in 0..failing {
            eng.tick(now);
            eng.commit_and_release();
            assert!(outbox(&eng.live.as_ref().unwrap().store).is_empty(), "nothing committed while the commit fails");
        }
        assert_eq!(sent(&eng), sent0, "nothing is sealed again while the commit fails ({failing} ticks)");
        drain(&mut evr, &mut evs);
        // storage works again: the next tick's commit queues the manifest, and only the manifest
        eng.live.as_ref().unwrap().store.conn().execute_batch("DROP TRIGGER rv_fail").unwrap();
        eng.tick(now);
        eng.commit_and_release();
        let rows_a = outbox(&eng.live.as_ref().unwrap().store);
        let (got, to_n) = at_b(&rows_a, &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now);
        assert_eq!(to_n, 0, "N gets nothing");
        assert!(!got.iter().any(|(c, _)| *c == ctype::ADDRESS_KEY_SET), "no address key set before the manifest, nor in its step");
        assert_eq!(got.iter().filter(|(c, _)| *c == ctype::MANIFEST).count(), 1, "the manifest reaches B by the retried commit");
        // the command: told once that the revocation is pending, then `DeviceRevoked` with the commit
        let pending = evs.iter().filter(|e| matches!(e, Event::Error { command: Some(1), kind: ErrorKind::Storage, .. })).count();
        assert_eq!(pending, 1, "the command is told once that the revocation is pending: {evs:?}");
        assert!(!evs.iter().any(|e| matches!(e, Event::DeviceRevoked { .. })), "no DeviceRevoked while the manifest's commit fails");
        let mut after = Vec::new();
        drain(&mut evr, &mut after);
        assert!(after.iter().any(|e| matches!(e, Event::DeviceRevoked { device, .. } if device.0 == n_id)), "DeviceRevoked with the commit: {after:?}");
        // the next tick sends the set, naming the revoking manifest, and not the manifest again
        eng.tick(now);
        eng.commit_and_release();
        let rows_b = outbox(&eng.live.as_ref().unwrap().store);
        let (got, to_n) = at_b(&rows_b[rows_a.len()..], &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now);
        assert_eq!(to_n, 0);
        assert!(!got.iter().any(|(c, _)| *c == ctype::MANIFEST), "the manifest goes once");
        assert_eq!(got.iter().filter(|(c, _)| *c == ctype::ADDRESS_KEY_SET).count(), 1, "the set goes in the step after the manifest's");
        // and an ordinary message after them reaches B
        let live = eng.live.as_mut().unwrap();
        live.send_obj(&B, ctype::TEXT, b"after the revocation".to_vec(), now, &mut TestRng::seeded(seed));
        live.dirty = true;
        eng.commit_and_release();
        let rows_c = outbox(&eng.live.as_ref().unwrap().store);
        let (got, _) = at_b_all(&rows_c[rows_b.len()..], &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now);
        assert_eq!(got, vec![(ctype::TEXT, b"after the revocation".to_vec())], "an ordinary message reaches B after the set");
        let _ = kill(eng);
        drop(rt);
        drop(w);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// M5a §3.2 with §4.5 rule A (main's `Live::revoke_device` called `forward::forget`; R1 moved
    /// it to `commit_revocation`): after a revocation nothing waits to be forwarded to the revoked
    /// device: its watch, its ids to offer and its forwards go; a rule-B re-send to a contact stays.
    #[test]
    fn a_revocation_leaves_nothing_waiting_to_be_forwarded_to_the_revoked_device() {
        let mut w = world("rv-fwd", 99);
        let own = w.o.e.account_id;
        let n_id = w.o.n.device.device_id;
        let now = T0 + 60_000;
        // rule A to N, as a link's commit point starts it, with an id to offer and a forward
        // waiting; and a rule-B re-send to contact B
        crate::forward::start(&mut w.o.store_e, &n_id, &[(B, vec![BD])], T0).unwrap();
        let c = w.o.store_e.conn();
        c.execute("INSERT INTO forward_offer (new_device, account_id, message_id, received_ms) VALUES (?1, ?2, ?3, ?4)", hp_store::sql::params![&n_id[..], &B[..], &[7u8; 8][..], T0 as i64]).unwrap();
        let until = (now + 86_400_000) as i64;
        c.execute("INSERT INTO forward_out (kind, to_account, to_device, conv_account, message_id, until_ms) VALUES (1, ?1, ?2, ?3, ?4, ?5)", hp_store::sql::params![&own[..], &n_id[..], &B[..], &[7u8; 8][..], until]).unwrap();
        c.execute("INSERT INTO forward_out (kind, to_account, to_device, conv_account, message_id, until_ms) VALUES (2, ?1, ?2, ?1, ?3, ?4)", hp_store::sql::params![&B[..], &BD[..], &[8u8; 8][..], until]).unwrap();
        let count = |s: &Store, sql: &str| -> i64 { s.conn().query_row(sql, hp_store::sql::params![&n_id[..]], |r| r.get(0)).unwrap() };
        let (watch, offer, out) = ("SELECT count(*) FROM forward_watch WHERE new_device = ?1", "SELECT count(*) FROM forward_offer WHERE new_device = ?1", "SELECT count(*) FROM forward_out WHERE to_device = ?1");
        assert!(count(&w.o.store_e, watch) == 1 && count(&w.o.store_e, offer) == 1 && count(&w.o.store_e, out) == 1, "rule A waits for N");
        let keys = w.o.e.aik(&w.o.store_e, &mut w.o.vault_e, &mut NoAuth).unwrap();
        let (dirs, vault) = (w.o.dirs.clone(), std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1))));
        let (mut eng, rt, _mer, _evr) = start(&dirs[0], Box::new(vault), now, 3);
        {
            let live = eng.live.as_mut().unwrap();
            let (cur, base) = account::revocation_base(&live.store, &live.account, &n_id).unwrap();
            let m = hp_identity::manifest::revoke_device(&keys.aik, &cur, &n_id, now / 1000, &mut TestRng::seeded(2)).unwrap();
            live.commit_revocation(&n_id, &base, &m, now, &mut TestRng::seeded(3)).unwrap();
        }
        eng.commit_and_release();
        let s = &eng.live.as_ref().unwrap().store;
        assert_eq!((count(s, watch), count(s, offer), count(s, out)), (0, 0, 0), "nothing waits to be forwarded to the revoked device");
        let to_b: i64 = s.conn().query_row("SELECT count(*) FROM forward_out WHERE kind = 2 AND to_device = ?1", hp_store::sql::params![&BD[..]], |r| r.get(0)).unwrap();
        assert_eq!(to_b, 1, "a re-send to a contact stays");
        let _ = kill(eng);
        drop(rt);
        drop(w);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    #[test]
    fn a_failed_commit_of_the_revocations_manifest_step_holds_the_set_until_the_manifest_is_committed() {
        failed_manifest_commit("rv-fail", 97, 0);
    }

    #[test]
    fn a_revocations_manifest_commit_that_keeps_failing_sends_nothing_until_it_succeeds() {
        failed_manifest_commit("rv-fail3", 98, 3);
    }

    /// Stand-in (issue #1): 1 200 failing ticks (five minutes) sealed the manifest and the prekey
    /// records 1 200 times: past `MAX_SKIPPED_KEYS` lost messages B refused the manifest.
    #[test]
    fn a_revocations_manifest_commit_failing_for_1200_ticks_seals_the_manifest_once() {
        failed_manifest_commit("rv-fail1200", 103, 1200);
    }

    /// R1 (orch, Stand-in): the manifest step's commit fails and its rows wait; a newer own
    /// manifest stored meanwhile replaces them, so the older manifest never goes out after it.
    /// Another own device's (nothing to publish here) and one this device marks to publish.
    #[test]
    fn a_newer_own_manifest_while_the_manifest_commit_fails_replaces_the_waiting_rows() {
        for marked in [false, true] {
            let mut w = world(if marked { "rv-newer-m" } else { "rv-newer" }, 104);
            let own = w.o.e.account_id;
            let n_id = w.o.n.device.device_id;
            let now = T0 + 60_000;
            let keys = w.o.e.aik(&w.o.store_e, &mut w.o.vault_e, &mut NoAuth).unwrap();
            let (dirs, mut eng, rt, _evr) = manifest_step_failed(&mut w, 104, now);
            let (cur, _) = account::load_manifest(&eng.live.as_ref().unwrap().store, &own).unwrap().unwrap();
            assert!(!cur.devices.iter().any(|d| d.device_id == n_id), "control: the revoking manifest is stored");
            let newer = hp_identity::manifest::build_manifest(&keys.aik, cur.devices.clone(), cur.revoked.clone(), cur.version, now / 1000, &mut w.o.rng).unwrap();
            let s = &mut eng.live.as_mut().unwrap().store;
            account::accept_manifest(s, &newer, Some(&own), now).unwrap();
            if marked {
                s.conn().execute("INSERT INTO manifest_publish_pending (id, version) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET version = excluded.version", [newer_version(&newer) as i64]).unwrap();
            }
            s.conn().execute_batch("DROP TRIGGER rv_fail").unwrap();
            // another device's: a commit before any tick; the marked one: the retry's tick, which
            // publishes it
            if marked {
                eng.tick(now);
            } else {
                eng.live.as_mut().unwrap().dirty = true;
            }
            eng.commit_and_release();
            eng.tick(now);
            eng.commit_and_release();
            let rows = outbox(&eng.live.as_ref().unwrap().store);
            let (got, to_n) = at_b(&rows, &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now);
            assert_eq!(to_n, 0);
            let manifests: Vec<u64> = got.iter().filter(|(c, _)| *c == ctype::MANIFEST).map(|(_, p)| newer_version(p)).collect();
            assert!(!manifests.contains(&cur.version), "marked {marked}: the replaced manifest does not go: {manifests:?}");
            assert_eq!(manifests, if marked { vec![newer_version(&newer)] } else { vec![] }, "marked {marked}");
            let _ = kill(eng);
            drop(rt);
            drop(w);
            for d in dirs {
                let _ = std::fs::remove_dir_all(&d);
            }
        }
    }

    /// R1 (orch, Stand-in): rows that wait after the manifest step's failed commit go with a device
    /// forgotten meanwhile (those to that device; content chunks to the account's tag stay, as
    /// `drop_queued` leaves them).
    #[test]
    fn a_waiting_manifest_row_goes_with_its_device() {
        let mut w = world("rv-forgot", 105);
        let now = T0 + 60_000;
        let (dirs, mut eng, rt, _evr) = manifest_step_failed(&mut w, 105, now);
        let live = eng.live.as_mut().unwrap();
        assert!(live.manifest_rows.iter().any(|r| r.to_account == Some(B) && r.to_device == Some(BD)), "control: rows to B's device wait");
        live.dev.forget_device(&B, &BD);
        live.store.conn().execute_batch("DROP TRIGGER rv_fail").unwrap();
        live.dirty = true;
        eng.commit_and_release();
        let rows = outbox(&eng.live.as_ref().unwrap().store);
        assert!(!rows.iter().any(|(_, a, d)| a.as_deref() == Some(&B[..]) && d.as_deref() == Some(&BD[..])), "nothing to the forgotten device");
        let _ = kill(eng);
        drop(rt);
        drop(w);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// Orch (7966065250, point 1): a waiting manifest row sealed under a session that B replaced
    /// meanwhile (B set up again and wrote under the new one; the device is not forgotten) still
    /// goes, and B still opens it: a replaced session keeps receiving.
    #[test]
    fn a_waiting_manifest_row_under_a_replaced_session_is_sent_and_opened() {
        let mut w = world("rv-replaced", 107);
        let own = w.o.e.account_id;
        let (e_id, n_id) = (w.o.e.device.device_id, w.o.n.device.device_id);
        let now = T0 + 60_000;
        let (dirs, mut eng, rt, _evr) = manifest_step_failed(&mut w, 107, now);
        let live = eng.live.as_mut().unwrap();
        let sealed = live.manifest_rows.iter().filter(|r| r.to_account == Some(B)).map(|r| r.envelope).collect::<Vec<_>>();
        assert!(!sealed.is_empty(), "control: rows to B wait");
        let old = live.dev.active_session(&B, &BD).expect("the session the rows are sealed under");
        // B sets up again and writes under the new session; E takes both
        let to_e = w.dev_b.known.iter().find(|k| k.device_id == e_id).unwrap().clone();
        let mut evs = w.dev_b.setup(&to_e, None, now, &mut w.o.rng).unwrap();
        // as when the two setups cross: B wrote before anything of E's came under the old session
        w.dev_b.sessions.iter_mut().filter(|s| s.id == old).for_each(|s| s.received_any = false);
        let new = w.dev_b.active_session(&own, &e_id).unwrap();
        assert_ne!(new, old, "control: B writes under the new session");
        let text = ContentObject { ctype: ctype::TEXT, sent_ms: now, parents: vec![], payload: b"again".to_vec() };
        evs.extend(w.dev_b.send_content(&own, &text, now, &mut w.o.rng).unwrap());
        let mut read = false;
        for ev in evs {
            if let SEv::Emit { envelope, to } = ev
                && to.is_none_or(|t| t.account == own && t.device == e_id)
            {
                w.tag += 1;
                read |= live.dev.deliver(w.tag, &envelope, now, &mut w.o.rng).iter().any(|e| matches!(e, SEv::Msg { .. }));
            }
        }
        assert!(read, "E reads B's message under the new session");
        w.dev_b.sessions.iter_mut().filter(|s| s.id == old).for_each(|s| s.received_any = true);
        assert_eq!(live.dev.active_session(&B, &BD), Some(new), "E's session with B is the new one");
        // storage works again
        live.store.conn().execute_batch("DROP TRIGGER rv_fail").unwrap();
        eng.tick(now);
        eng.commit_and_release();
        let rows = outbox(&eng.live.as_ref().unwrap().store);
        assert!(sealed.iter().all(|e| rows.iter().any(|(r, _, _)| r[..] == e[..])), "the waiting rows go as they were sealed");
        let (got, to_n) = at_b(&rows, &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now);
        assert_eq!(to_n, 0, "N gets nothing");
        assert_eq!(got.iter().filter(|(c, _)| *c == ctype::MANIFEST).count(), 1, "B opens the manifest sealed under the replaced session");
        let _ = kill(eng);
        drop(rt);
        drop(w);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    /// Orch (issue #1, 7928421406): the commit of the revocation's manifest step fails, the node
    /// restarts, and the first commit after the start fails too. Nothing has left (neither the
    /// manifest nor the set) and both marks are still set. The next good commit sends both, in
    /// one commit (M5a §2.6, start-up order): the manifest's rows before the set's, each once,
    /// nothing to the revoked device; it clears both marks. Same storage error as above.
    #[test]
    fn a_failed_manifest_commit_then_a_failed_first_commit_after_a_restart_sends_both_at_the_next_good_commit_manifest_first() {
        let mut w = world("rv-fail-restart", 101);
        let own = w.o.e.account_id;
        let n_id = w.o.n.device.device_id;
        let now = T0 + 60_000;
        let fail = "CREATE TEMP TRIGGER rv_fail BEFORE INSERT ON outbox BEGIN SELECT RAISE(ABORT, 'injected storage error'); END";
        let marks = |s: &Store| -> (Option<i64>, Option<i64>) {
            let m = s.conn().query_row("SELECT version FROM manifest_publish_pending WHERE id = 1", [], |r| r.get(0)).ok();
            let a = s.conn().query_row("SELECT aks_version FROM rotation_unsent WHERE id = 1", [], |r| r.get(0)).ok().flatten();
            (m, a)
        };
        let (dirs, vault) = (w.o.dirs.clone(), std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1))));
        let (mut eng, rt, mut mer, _evr) = start(&dirs[0], Box::new(vault), now, 101);
        eng.input(EngineInput::Command(1, Command::RevokeDevice { device: DeviceId(n_id), auth: Secret::new("passphrase".into()) }));
        eng.commit_and_release();
        let end = Instant::now() + Duration::from_secs(900);
        let signed = loop {
            match mer.try_recv() {
                Ok(i @ EngineInput::RevocationSigned(..)) => break i,
                Ok(_) => {}
                Err(_) if Instant::now() < end => std::thread::sleep(Duration::from_millis(20)),
                Err(e) => panic!("no signature: {e:?}"),
            }
        };
        eng.live.as_ref().unwrap().store.conn().execute_batch(fail).unwrap();
        // the manifest step: the revocation's own transaction is stored, the commit of its sends fails
        eng.input(signed);
        eng.commit_and_release();
        let s = &eng.live.as_ref().unwrap().store;
        assert!(outbox(s).is_empty(), "nothing committed");
        let (m, a) = marks(s);
        assert!(m.is_some() && a.is_some(), "both marks are set: {m:?} {a:?}");
        let vault = kill(eng);
        drop(rt);

        // the restart: the first commit after the start fails too
        let now2 = now + 60_000;
        let (mut eng, rt, _mer, _evr) = start(&dirs[0], vault, now2, 102);
        eng.live.as_ref().unwrap().store.conn().execute_batch(fail).unwrap();
        eng.tick(now2);
        eng.commit_and_release();
        let s = &eng.live.as_ref().unwrap().store;
        assert!(outbox(s).is_empty(), "nothing has left: neither the manifest nor the set");
        assert_eq!(marks(s), (m, a), "both marks are still set");
        // B's device back into `known`, as above, so that anything sent to B would reach it
        let live = eng.live.as_mut().unwrap();
        if !live.dev.known.iter().any(|k| k.account == B) {
            live.dev.known.push(b_known());
        }

        // storage works again: the next good commit (the next minute's check) sends both
        eng.live.as_ref().unwrap().store.conn().execute_batch("DROP TRIGGER rv_fail").unwrap();
        let now3 = now2 + 60_000;
        eng.tick(now3);
        eng.commit_and_release();
        let s = &eng.live.as_ref().unwrap().store;
        let rows = outbox(s);
        let (got, to_n) = at_b(&rows, &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now3);
        assert_eq!(to_n, 0, "nothing to the revoked device");
        let kinds: Vec<u8> = got.iter().map(|(c, _)| *c).collect();
        assert_eq!(kinds, vec![ctype::MANIFEST, ctype::ADDRESS_KEY_SET], "the manifest's rows before the set's, each once");
        assert_eq!(marks(s), (None, None), "the commit clears both marks");
        // and nothing more
        let now4 = now3 + 60_000;
        eng.tick(now4);
        eng.commit_and_release();
        let rows_b = outbox(&eng.live.as_ref().unwrap().store);
        let (got, to_n) = at_b(&rows_b[rows.len()..], &own, &n_id, &mut w.dev_b, &mut w.tag, &mut w.o.rng, now4);
        assert_eq!(to_n, 0);
        assert!(got.is_empty(), "once: {got:?}");
        let _ = kill(eng);
        drop(rt);
        drop(w);
        for d in dirs {
            let _ = std::fs::remove_dir_all(&d);
        }
    }

    fn newer_version(m: &[u8]) -> u64 {
        hp_wire::Manifest::decode(m).unwrap().version
    }

    /// The randomness drawn for a revocation's signature off the engine thread covers it, with
    /// room to spare (`Drawn` aborts past its buffer rather than sign without randomness).
    #[test]
    fn the_randomness_drawn_for_a_revocations_signature_covers_it() {
        use hp_identity::keys::{AccountKeys, DeviceKeys};
        let keys = AccountKeys::derive(&SecretBytes::from_array([7; 32]));
        let mut rng = TestRng::seeded(1);
        let entry = |s: u64| {
            let d = DeviceKeys::generate(&mut TestRng::seeded(s), &[]);
            hp_wire::DeviceEntry { device_id: d.device_id, dsk_pub: Box::new(*d.dsk.verifying_key().as_bytes()), dik_pub: Box::new(*d.dik.public_key().as_bytes()), added_at: 1 }
        };
        let (a, b) = (entry(1), entry(2));
        let cur = hp_identity::manifest::build_manifest(&keys.aik, vec![a, b.clone()], vec![], 0, 1, &mut rng).unwrap();
        let cur = hp_wire::Manifest::decode(&cur).unwrap();
        let mut d = super::Drawn::from(&mut rng);
        let m = hp_identity::manifest::revoke_device(&keys.aik, &cur, &b.device_id, 2, &mut d).unwrap();
        assert!(hp_identity::manifest::verify_manifest(&m, None).is_ok());
        eprintln!("[r1-node] a revocation's signature drew {} of {} bytes", d.at, super::Drawn::LEN);
        assert!(d.at * 2 <= super::Drawn::LEN, "{} of {}", d.at, super::Drawn::LEN);
    }
}

/// M5a §4.5 (step 6b): rule A between an existing device E and a new own device N, and rule B on
/// a contact, as the engine runs them (`Live::session_events`, `offer`, `forward_step`,
/// `forward_offers`), with real sessions.
#[cfg(test)]
mod forward_tests {
    use super::own_fixture::{b_known, linked, targets, Own, B, BD, T0};
    use super::{conv_of, out_rows, outbound, own_sender_current};
    use crate::forward;
    use hp_wire::consts::{BUNDLE_MAX_LIFETIME_MAILBOX, ENVELOPE_LEN};
    use crate::view;
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
    use hp_identity::account;
    use hp_session::store as sstore;
    use hp_session::{Device, Event as SEv, Known};
    use hp_store::sql::params;
    use hp_store::Store;
    use hp_wire::session::{ctype, ContentObject};

    const DAY: u64 = 86_400_000;
    /// Contact B's new phone (rule B).
    const BN: [u8; 16] = [6; 16];

    /// Contact B's device `BD`, with the keys E knows it by (`b_known`).
    fn b_dev() -> Device {
        Device::new(B, BD, XWingSecretKey::from_seed(SecretBytes::from_array([4; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([5; 32])))
    }

    fn known_of(d: &Device) -> Known {
        let (spk_id, spk_pub) = d.spk_public();
        Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
    }

    /// A content object from `d` to `peer`, after everything `d` holds there.
    fn obj(d: &Device, peer: &[u8; 32], ct: u8, payload: Vec<u8>, t: u64) -> ContentObject {
        ContentObject { ctype: ct, sent_ms: t, parents: d.graphs.get(peer).map(|g| g.parents_for_new()).unwrap_or_default(), payload }
    }

    fn text(d: &Device, peer: &[u8; 32], w: &str, t: u64) -> ContentObject {
        obj(d, peer, ctype::TEXT, w.as_bytes().to_vec(), t)
    }

    /// Delivers to `d` every envelope of `evs` addressed to it or to every reader.
    fn to_dev(d: &mut Device, tag: &mut u64, evs: &[SEv], now: u64, rng: &mut TestRng) -> Vec<SEv> {
        let (acc, id) = (d.account, d.device_id);
        let mut out = Vec::new();
        for e in evs {
            if let SEv::Emit { envelope, to } = e
                && to.is_none_or(|t| t.account == acc && t.device == id)
            {
                *tag += 1;
                out.extend(d.deliver(*tag, envelope, now, rng));
            }
        }
        out
    }

    /// The ids of the messages of conversation `conv` among `evs`.
    fn msgs(evs: &[SEv], conv: &[u8; 32]) -> Vec<[u8; 8]> {
        evs.iter().filter_map(|e| if let SEv::Msg { conv: c, id, .. } = e { (c == conv).then_some(*id) } else { None }).collect()
    }

    /// What `Live::session_events` and `Live::offer` do on E with these events.
    fn e_hears(o: &mut Own, evs: &[SEv], now: u64) {
        for e in evs {
            match e {
                SEv::Msg { conv, id, from_peer: true, .. } => {
                    let sd = o.dev_e.graphs.get(conv).and_then(|g| g.nodes.get(id)).filter(|n| n.sender_account == *conv).map(|n| n.sender_device);
                    if let Some(d) = sd {
                        forward::on_contact_message(&mut o.store_e, &o.dev_e, conv, &d, id, now).unwrap();
                    }
                }
                SEv::Offer { device, conv, ctype: ct, ids } if *ct == ctype::GAP_REQUEST => {
                    let cur = own_sender_current(&o.store_e, &o.e, Some(*device));
                    forward::answer_gap(&mut o.store_e, &o.dev_e, device, cur, conv, ids, now).unwrap();
                }
                _ => {}
            }
        }
    }

    /// What `Live::offer` and `Live::send_gaps` do on N with these events: a gap request for each
    /// offer's ids that N lacks.
    fn n_answers(o: &mut Own, evs: &[SEv], now: u64) -> Vec<SEv> {
        let mut out = Vec::new();
        for e in evs {
            if let SEv::Offer { device, conv, ctype: ct, ids } = e
                && *ct == ctype::HAVE_IDS
                && own_sender_current(&o.store_n, &o.n, Some(*device))
            {
                let lack = forward::lacking(&o.dev_n, conv, ids);
                if !lack.is_empty() {
                    out.extend(o.dev_n.send_offer_to(device, conv, &forward::offer_object(ctype::GAP_REQUEST, &lack, now), now, &mut o.rng).unwrap());
                }
            }
        }
        out
    }

    /// What `Live::forward_step` and the commit do on E: the rows that can go, sent, their outbox
    /// rows written (a re-sent message names its id) and the rows cleared.
    fn drain_e(o: &mut Own, now: u64) -> Vec<SEv> {
        let own = o.e.account_id;
        let sent = forward::send_ready(o.store_e.conn(), &mut o.dev_e, &[], now, &mut o.rng);
        let outs: Vec<forward::Out> = sent.iter().map(|(x, _)| x.clone()).collect();
        let mut rows = Vec::new();
        let mut evs = Vec::new();
        for (x, e) in sent {
            let Some(e) = e else { continue };
            let peer = if x.kind == forward::KIND_FORWARD { own } else { x.conv };
            let (mut r, _) = out_rows(&peer, &own, &e);
            if x.kind == forward::KIND_RESEND {
                for r in r.iter_mut().filter(|r| r.kind == 0 && r.to_account == Some(x.conv)) {
                    r.message_id = Some(x.id);
                }
            }
            rows.extend(r);
            evs.extend(e);
        }
        sstore::commit_rows(&mut o.store_e, &mut o.dev_e, &rows, now, &mut o.rng, |tx| forward::clear(tx, &outs)).unwrap();
        evs
    }

    /// The devices the envelopes of `evs` go to, each once.
    fn devices(evs: &[SEv]) -> Vec<([u8; 32], [u8; 16])> {
        let mut v = targets(evs);
        v.sort();
        v.dedup();
        v
    }

    fn forward_rows(s: &Store) -> i64 {
        s.conn().query_row("SELECT count(*) FROM forward_out", [], |r| r.get(0)).unwrap()
    }

    /// E and B talk before the link; then E's commit point starts forwarding to N and E sends B
    /// the manifest naming N (delivered to B only if `b_gets_it`). Returns B and the delivery tag.
    fn start(o: &mut Own, b_gets_it: bool) -> (Device, u64) {
        let own = o.e.account_id;
        let nd = o.n.device.device_id;
        let mut b = b_dev();
        b.known = vec![known_of(&o.dev_e)];
        o.dev_n.known.push(b_known());
        let mut tag = 0;
        let setup = o.dev_e.setup(&b_known(), None, T0, &mut o.rng).unwrap();
        to_dev(&mut b, &mut tag, &setup, T0, &mut o.rng);
        let hello = o.dev_e.send_content(&B, &text(&o.dev_e, &B, "hello", T0), T0, &mut o.rng).unwrap();
        to_dev(&mut b, &mut tag, &hello, T0, &mut o.rng);
        o.deliver_n(&hello, T0);
        forward::start(&mut o.store_e, &nd, &[(B, vec![BD])], T0).unwrap();
        let (_, mb) = account::load_manifest(&o.store_e, &own).unwrap().unwrap();
        let m = o.dev_e.send_content(&B, &obj(&o.dev_e, &B, ctype::MANIFEST, mb, T0 + 1), T0 + 1, &mut o.rng).unwrap();
        let mid = msgs(&m, &B)[0];
        forward::manifest_sent(&mut o.store_e, &B, &mid).unwrap();
        o.deliver_n(&m, T0 + 1);
        if b_gets_it {
            to_dev(&mut b, &mut tag, &m, T0 + 1, &mut o.rng);
            assert!(b.graphs[&own].nodes.contains_key(&mid));
        }
        (b, tag)
    }

    /// Required test (rule A): a contact offline through the whole link writes to E days later,
    /// still holding the old manifest; E forwards it and N gets it once, under B's own id.
    #[test]
    fn a_contact_offline_through_the_link_writes_to_e_days_later_and_n_gets_it_once() {
        let mut o = linked("fwd-late", 71);
        let own = o.e.account_id;
        let nd = o.n.device.device_id;
        let (mut b, _) = start(&mut o, false);
        let t = T0 + 3 * DAY;
        let sent = b.send_content(&own, &text(&b, &own, "are you there", t), t, &mut o.rng).unwrap();
        assert_eq!(devices(&sent), vec![(own, o.e.device.device_id)], "B knows only E");
        let id = msgs(&sent, &own)[0];
        let got = o.deliver_e(&sent, t);
        assert_eq!(msgs(&got, &B), vec![id]);
        e_hears(&mut o, &got, t);
        assert_eq!(forward::watches(o.store_e.conn(), &nd).get(&(B, BD)), Some(&None), "B has not acknowledged the manifest");
        assert_eq!(forward_rows(&o.store_e), 1, "the forward waits in the store until it goes");
        let fwd = drain_e(&mut o, t);
        assert_eq!(devices(&fwd), vec![(own, nd)]);
        let at_n = o.deliver_n(&fwd, t);
        assert_eq!(msgs(&at_n, &B), vec![id]);
        let n = &o.dev_n.graphs[&B].nodes[&id];
        assert_eq!((n.sender_account, n.sender_device), (B, BD), "authored by the contact's device");
        let content = n.content.clone();
        // it goes once, and a second forward of it is a duplicate at N
        assert_eq!(forward_rows(&o.store_e), 0);
        assert!(drain_e(&mut o, t + 1).is_empty());
        let again = o.dev_e.forward_to(&nd, &B, &BD, &content, t + 2, &mut o.rng).unwrap();
        assert!(msgs(&o.deliver_n(&again, t + 2), &B).is_empty());
        o.cleanup();
    }

    /// B, which holds the manifest, writes to E only: the ack, at `t`. It is still forwarded to N,
    /// as B may have written it before it applied the manifest.
    fn ack_at(o: &mut Own, b: &mut Device, t: u64) {
        let own = o.e.account_id;
        let nd = o.n.device.device_id;
        let sent = b.send_content(&own, &text(b, &own, "the ack", t), t, &mut o.rng).unwrap();
        let got = o.deliver_e(&sent, t);
        e_hears(o, &got, t);
        assert_eq!(forward::watches(o.store_e.conn(), &nd).get(&(B, BD)), Some(&Some(t)), "acknowledged");
        let fwd = drain_e(o, t);
        assert_eq!(msgs(&o.deliver_n(&fwd, t), &B), msgs(&sent, &own), "N gets it at once");
    }

    /// Rule A: what B wrote after it got the manifest and before it applied it goes to E only. E
    /// forwards at once for a minute after the ack.
    #[test]
    fn messages_written_before_the_manifest_was_applied_are_forwarded_at_once() {
        let mut o = linked("fwd-grace", 85);
        let own = o.e.account_id;
        let (mut b, _) = start(&mut o, true);
        let t = T0 + 60_000;
        ack_at(&mut o, &mut b, t);
        for (dt, at_once) in [(500, true), (59_999, true), (60_000, false)] {
            let t = t + dt;
            let sent = b.send_content(&own, &text(&b, &own, &format!("after {dt}"), t), t, &mut o.rng).unwrap();
            let got = o.deliver_e(&sent, t);
            e_hears(&mut o, &got, t);
            let fwd = drain_e(&mut o, t);
            let want = if at_once { msgs(&sent, &own) } else { vec![] };
            assert_eq!(msgs(&o.deliver_n(&fwd, t), &B), want, "{dt} ms after the ack");
        }
        let kept: i64 = o.store_e.conn().query_row("SELECT count(*) FROM forward_offer", [], |r| r.get(0)).unwrap();
        assert_eq!(kept, 1, "the last one waits for the next offer");
        o.cleanup();
    }

    /// Rule A: a manifest of many bundles arrives after E's next message. B's answer to that
    /// message descends from a manifest B does not have, so it is no ack: it is forwarded at once.
    #[test]
    fn an_answer_to_a_message_that_overtook_the_manifest_is_no_ack() {
        let mut o = linked("fwd-overtaken", 80);
        let own = o.e.account_id;
        let nd = o.n.device.device_id;
        let (mut b, mut tag) = start(&mut o, false);
        let t = T0 + 1_000;
        let first = o.dev_e.send_content(&B, &text(&o.dev_e, &B, "did you see", t), t, &mut o.rng).unwrap();
        let first_id = msgs(&first, &B)[0];
        assert_eq!(msgs(&to_dev(&mut b, &mut tag, &first, t, &mut o.rng), &own), vec![first_id], "B reads it without the manifest");
        for (i, w) in ["see what", "hello?"].iter().enumerate() {
            let t = t + 1 + i as u64;
            let sent = b.send_content(&own, &text(&b, &own, w, t), t, &mut o.rng).unwrap();
            assert_eq!(devices(&sent), vec![(own, o.e.device.device_id)], "B knows only E");
            let id = msgs(&sent, &own)[0];
            let got = o.deliver_e(&sent, t);
            e_hears(&mut o, &got, t);
            assert_eq!(forward::watches(o.store_e.conn(), &nd).get(&(B, BD)), Some(&None), "B has not got the manifest");
            let fwd = drain_e(&mut o, t);
            assert_eq!(msgs(&o.deliver_n(&fwd, t), &B), vec![id]);
        }
        o.cleanup();
    }

    /// Rule A: once B read something N wrote, B knows N: its next message is the ack, also when E's
    /// next message overtook the manifest, which B's messages then never name.
    #[test]
    fn an_answer_to_the_new_device_is_the_ack() {
        let mut o = linked("fwd-knows-n", 81);
        let own = o.e.account_id;
        let nd = o.n.device.device_id;
        let (mut b, mut tag) = start(&mut o, false);
        // N writes to B (a session of its own), and E holds N's message as its copy
        b.known.push(known_of(&o.dev_n));
        let t = T0 + 1_000;
        let setup = o.dev_n.setup(&known_of(&b), None, t, &mut o.rng).unwrap();
        to_dev(&mut b, &mut tag, &setup, t, &mut o.rng);
        let sent = o.dev_n.send_content(&B, &text(&o.dev_n, &B, "from my phone", t), t, &mut o.rng).unwrap();
        let nid = msgs(&sent, &B)[0];
        assert_eq!(msgs(&to_dev(&mut b, &mut tag, &sent, t, &mut o.rng), &own), vec![nid]);
        o.deliver_e(&sent, t);
        assert!(o.dev_e.graphs[&B].nodes.contains_key(&nid), "E has N's message");
        let back = b.send_content(&own, &text(&b, &own, "new phone?", t + 1), t + 1, &mut o.rng).unwrap();
        let got = o.deliver_e(&back, t + 1);
        e_hears(&mut o, &got, t + 1);
        assert_eq!(forward::watches(o.store_e.conn(), &nd).get(&(B, BD)), Some(&Some(t + 1)));
        o.cleanup();
    }

    /// Rule A: the routing ack of a manifest that went in one bundle is its ack. When it went as
    /// pieces and a pointer, the pointer's ack is none.
    #[test]
    fn the_routing_ack_of_a_pointer_does_not_acknowledge_the_pieces() {
        for (k, pieces) in [0u8, 3].into_iter().enumerate() {
            let mut o = linked(&format!("fwd-pieces-{k}"), 79);
            let nd = o.n.device.device_id;
            start(&mut o, false);
            let mid = [0x4D; 8];
            forward::manifest_sent(&mut o.store_e, &B, &mid).unwrap();
            let t = T0 + 1_000;
            let far = (t + 7 * DAY) as i64;
            o.store_e
                .transaction(|tx, _| {
                    for i in 0..=pieces {
                        // the last one is the device's own row, a piece has no device
                        let dev = (i == pieces).then(|| BD.to_vec());
                        tx.execute(
                            "INSERT INTO outbox (envelope, to_account, to_device, created_ms, conv_id, message_id, bundle_id, expiry_ms) VALUES (zeroblob(408), ?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                            params![&B[..], dev, t as i64, &conv_of(&B)[..], &mid[..], vec![i; 16], far],
                        )?;
                    }
                    forward::purged(tx, &[pieces; 16], t)
                })
                .unwrap();
            assert_eq!(forward::watches(o.store_e.conn(), &nd)[&(B, BD)], (pieces == 0).then_some(t), "{pieces} pieces");
            o.cleanup();
        }
    }

    /// Required test (rule A): after B acknowledged the manifest (its message descends from it), a
    /// message that reaches only E is offered to N (`HAVE_IDS`, once a day), N asks for it
    /// (`GAP_REQUEST`) and gets it once.
    #[test]
    fn a_message_reaching_e_after_the_ack_reaches_n_once_by_offer_and_gap_request() {
        let mut o = linked("fwd-offer", 72);
        let own = o.e.account_id;
        let nd = o.n.device.device_id;
        let (mut b, _) = start(&mut o, true);
        ack_at(&mut o, &mut b, T0);
        let t = T0 + 60_000;
        // B holds the manifest but its copy to N is lost: here B writes to E only
        let sent = b.send_content(&own, &text(&b, &own, "seen it", t), t, &mut o.rng).unwrap();
        let id = msgs(&sent, &own)[0];
        let got = o.deliver_e(&sent, t);
        e_hears(&mut o, &got, t);
        assert!(drain_e(&mut o, t).is_empty(), "a minute after the ack nothing is forwarded at once");
        let with = |d: &[u8; 16]| *d == nd;
        let due = forward::due_offers(o.store_e.conn(), t, &with).unwrap();
        assert_eq!(due, vec![(nd, B, vec![id])]);
        let offer = o.dev_e.send_offer_to(&nd, &B, &forward::offer_object(ctype::HAVE_IDS, &due[0].2, t), t, &mut o.rng).unwrap();
        o.store_e.transaction(|tx, _| forward::offered(tx, &due, t)).unwrap();
        let at_n = o.deliver_n(&offer, t);
        assert!(msgs(&at_n, &B).is_empty(), "an offer never enters the graph");
        let gap = n_answers(&mut o, &at_n, t);
        let at_e = o.deliver_e(&gap, t);
        assert!(at_e.iter().any(|e| matches!(e, SEv::Offer { ctype: ctype::GAP_REQUEST, .. })));
        assert!(msgs(&at_e, &B).is_empty(), "a gap request between own devices never enters the graph");
        e_hears(&mut o, &at_e, t);
        let fwd = drain_e(&mut o, t);
        let at_n = o.deliver_n(&fwd, t);
        assert_eq!(msgs(&at_n, &B), vec![id]);
        assert!(drain_e(&mut o, t + 1).is_empty());
        // a later message the same day waits for the next day's offer
        let t2 = t + 3_600_000;
        let sent = b.send_content(&own, &text(&b, &own, "later", t2), t2, &mut o.rng).unwrap();
        let id2 = msgs(&sent, &own)[0];
        let got = o.deliver_e(&sent, t2);
        e_hears(&mut o, &got, t2);
        assert!(forward::due_offers(o.store_e.conn(), t2, &with).unwrap().is_empty(), "one offer a day");
        assert_eq!(forward::due_offers(o.store_e.conn(), t + DAY, &with).unwrap(), vec![(nd, B, vec![id2])]);
        // an offer of what N holds asks for nothing
        let offer = o.dev_e.send_offer_to(&nd, &B, &forward::offer_object(ctype::HAVE_IDS, &[id], t2), t2, &mut o.rng).unwrap();
        let at_n = o.deliver_n(&offer, t2);
        assert!(n_answers(&mut o, &at_n, t2).is_empty());
        o.cleanup();
    }

    /// Required test (rule A): a contact's `GAP_REQUEST` to E is ignored: nothing is forwarded or
    /// re-sent for it, whatever it lists.
    #[test]
    fn a_contacts_gap_request_to_e_is_ignored() {
        let mut o = linked("fwd-gap", 73);
        let own = o.e.account_id;
        let nd = o.n.device.device_id;
        let (mut b, _) = start(&mut o, false);
        let t = T0 + DAY;
        let sent = b.send_content(&own, &text(&b, &own, "one", t), t, &mut o.rng).unwrap();
        let id = msgs(&sent, &own)[0];
        let got = o.deliver_e(&sent, t);
        e_hears(&mut o, &got, t);
        assert_eq!(devices(&drain_e(&mut o, t)), vec![(own, nd)]);
        // B asks E for its message, as an own device would
        let gr = obj(&b, &own, ctype::GAP_REQUEST, [vec![1], id.to_vec()].concat(), t + 1);
        let sent = b.send_content(&own, &gr, t + 1, &mut o.rng).unwrap();
        let got = o.deliver_e(&sent, t + 1);
        assert!(!got.is_empty());
        assert!(!got.iter().any(|e| matches!(e, SEv::Offer { .. })), "a contact's gap request is no offer");
        e_hears(&mut o, &got, t + 1);
        assert_eq!(forward_rows(&o.store_e), 0);
        assert!(drain_e(&mut o, t + 1).is_empty());
        // and even passed on as one, from a device that is no current own device, or that no
        // forwarding watches, it is answered with nothing
        assert!(!own_sender_current(&o.store_e, &o.e, Some(BD)));
        assert_eq!(forward::answer_gap(&mut o.store_e, &o.dev_e, &BD, false, &B, &[id], t + 1).unwrap(), 0);
        assert_eq!(forward::answer_gap(&mut o.store_e, &o.dev_e, &BD, true, &B, &[id], t + 1).unwrap(), 0);
        assert_eq!(forward_rows(&o.store_e), 0);
        o.cleanup();
    }

    /// Required test (rule A, orch): a forwarded edit or delete of N's own message is never
    /// applied: the forward keeps the contact as the sender, and only a message's sender edits it.
    #[test]
    fn a_forwarded_edit_of_ns_own_message_is_never_applied() {
        let mut o = linked("fwd-edit", 74);
        let own = o.e.account_id;
        let (mut b, _) = start(&mut o, false);
        // N's own message to B, stored on N
        let mine = text(&o.dev_n, &B, "mine", T0 + 5);
        let ev = o.dev_n.send_content(&B, &mine, T0 + 5, &mut o.rng).unwrap();
        let nid = msgs(&ev, &B)[0];
        sstore::commit_rows(&mut o.store_n, &mut o.dev_n, &[], T0 + 5, &mut o.rng, |_| Ok(())).unwrap();
        let body = |s: &Store| -> (Vec<u8>, i64, i64) {
            s.conn().query_row("SELECT body, edited, deleted FROM message WHERE message_id = ?1", params![&nid[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap()
        };
        let before = body(&o.store_n);
        // B writes an edit and a delete naming N's message; E forwards both
        let t = T0 + 60_000;
        let mut fwd = Vec::new();
        for (ct, p) in [(ctype::EDIT, [nid.to_vec(), b"not yours".to_vec()].concat()), (ctype::DELETE, nid.to_vec())] {
            let sent = b.send_content(&own, &obj(&b, &own, ct, p, t), t, &mut o.rng).unwrap();
            let got = o.deliver_e(&sent, t);
            e_hears(&mut o, &got, t);
            fwd.extend(drain_e(&mut o, t));
        }
        let at_n = o.deliver_n(&fwd, t);
        let ids = msgs(&at_n, &B);
        assert_eq!(ids.len(), 2, "both arrive, as the contact's");
        // the commit applies arrivals as the engine does
        let arrivals: Vec<([u8; 8], [u8; 32], Vec<u8>)> = ids.iter().map(|i| { let n = &o.dev_n.graphs[&B].nodes[i]; (*i, n.sender_account, n.content.clone()) }).collect();
        assert!(arrivals.iter().all(|(_, s, _)| *s == B));
        sstore::commit_rows(&mut o.store_n, &mut o.dev_n, &[], t, &mut o.rng, |tx| {
            for (i, s, c) in &arrivals {
                view::arrive(tx, &view::Arrival { conv: conv_of(&B), id: *i, sender: *s, own_account: own, content: c, graph_pos: 0, now_ms: t, read_receipts: true })?;
            }
            Ok(())
        })
        .unwrap();
        assert_eq!(body(&o.store_n), before, "N's message is neither edited nor deleted");
        o.cleanup();
    }

    /// The own outbox rows to a device.
    fn queued_for(s: &Store, d: &[u8; 16]) -> i64 {
        s.conn().query_row("SELECT count(*) FROM outbox WHERE to_device = ?1", params![&d[..]], |r| r.get(0)).unwrap()
    }

    /// A routing ack of every row to `d` (its bundle purged well before its expiry).
    fn ack_all(s: &mut Store, d: &[u8; 16], now: u64) {
        let bid = [0xAC; 16];
        s.transaction(|tx, _| {
            tx.execute("UPDATE outbox SET bundle_id = ?1 WHERE to_device = ?2", params![&bid[..], &d[..]])?;
            forward::purged(tx, &bid, now)?;
            tx.execute("DELETE FROM outbox WHERE bundle_id = ?1", params![&bid[..]])?;
            Ok(())
        })
        .unwrap();
    }

    /// Required test (rule B): B moves to a new phone. E (here the contact) sent two messages
    /// while B had only its old phone, which never fetched them; a third went to both phones and
    /// the new one acknowledged it. When B's manifest drops the old phone, E sends the two again,
    /// unchanged, to the new phone, and each message reaches it exactly once.
    #[test]
    fn moving_to_a_new_phone_messages_queued_for_the_old_one_reach_the_new_one_exactly_once() {
        let mut o = linked("rule-b", 75);
        let own = o.e.account_id;
        let ed = o.e.device.device_id;
        let mut bn = Device::new(B, BN, XWingSecretKey::from_seed(SecretBytes::from_array([6; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([7; 32])));
        bn.known = vec![known_of(&o.dev_e)];
        let mut tag = 0;
        let mut ids = Vec::new();
        let mut rows = Vec::new();
        for (i, w) in ["one", "two"].iter().enumerate() {
            let t = T0 + i as u64;
            let evs = o.dev_e.send_content(&B, &text(&o.dev_e, &B, w, t), t, &mut o.rng).unwrap();
            ids.push(msgs(&evs, &B)[0]);
            rows.extend(out_rows(&B, &own, &evs).0);
        }
        sstore::commit_rows(&mut o.store_e, &mut o.dev_e, &rows, T0 + 2, &mut o.rng, |_| Ok(())).unwrap();
        assert_eq!(queued_for(&o.store_e, &BD), 2, "queued for the old phone");
        // B's newer manifest adds the new phone: E sets up with it, and the third goes to both
        o.dev_e.known.push(known_of(&bn));
        let setup = o.dev_e.setup(&known_of(&bn), None, T0 + 3, &mut o.rng).unwrap();
        let mut at_bn = to_dev(&mut bn, &mut tag, &setup, T0 + 3, &mut o.rng);
        let t = T0 + 10;
        let evs = o.dev_e.send_content(&B, &text(&o.dev_e, &B, "three", t), t, &mut o.rng).unwrap();
        ids.push(msgs(&evs, &B)[0]);
        assert!(targets(&evs).contains(&(B, BN)) && targets(&evs).contains(&(B, BD)));
        at_bn.extend(to_dev(&mut bn, &mut tag, &evs, t, &mut o.rng));
        sstore::commit_rows(&mut o.store_e, &mut o.dev_e, &out_rows(&B, &own, &evs).0, t, &mut o.rng, |_| Ok(())).unwrap();
        ack_all(&mut o.store_e, &BN, t + 1);
        // B's next manifest drops the old phone: its rows go (`accept_manifest`), its sessions too
        let t = T0 + DAY;
        o.store_e.conn().execute("DELETE FROM outbox WHERE to_account = ?1 AND to_device = ?2", params![&B[..], &BD[..]]).unwrap();
        o.dev_e.forget_device(&B, &BD);
        assert_eq!(forward::queue_resends(&mut o.store_e, &own, &ed, &B, &conv_of(&B), &[BN], t).unwrap(), 2, "the third was acknowledged");
        let re = drain_e(&mut o, t);
        assert_eq!(devices(&re), vec![(B, BN)]);
        at_bn.extend(to_dev(&mut bn, &mut tag, &re, t, &mut o.rng));
        for id in &ids {
            assert_eq!(msgs(&at_bn, &own).iter().filter(|x| *x == id).count(), 1, "each message once");
            assert_eq!(bn.graphs[&own].nodes[id].sender_device, ed, "unchanged: E's own message and id");
        }
        // while the re-sent rows wait, and once the new phone acknowledged them, nothing goes again
        assert_eq!(forward::queue_resends(&mut o.store_e, &own, &ed, &B, &conv_of(&B), &[BN], t + 1).unwrap(), 0);
        assert!(drain_e(&mut o, t + 1).is_empty());
        ack_all(&mut o.store_e, &BN, t + 2);
        assert_eq!(forward::queue_resends(&mut o.store_e, &own, &ed, &B, &conv_of(&B), &[BN], t + 3).unwrap(), 0);
        let acked: i64 = o.store_e.conn().query_row("SELECT count(*) FROM message WHERE acked = 1", [], |r| r.get(0)).unwrap();
        assert_eq!(acked, 3);
        o.cleanup();
    }

    /// Late acks of mailbox bundles (orch's ruling, issue #1 7951587530): a bundle that carried
    /// mailbox tags is built with the 30-day lifetime, so its purge on day 5 is still its routing
    /// ack; its natural end on day 30 is not.
    #[test]
    fn a_mailbox_bundle_acknowledged_on_day_5_counts_one_that_runs_out_on_day_30_does_not() {
        let mut o = linked("mbox-ack", 76);
        let own = o.e.account_id;
        let mut sent = Vec::new();
        for (i, w) in ["early", "late"].iter().enumerate() {
            let t = T0 + i as u64;
            let evs = o.dev_e.send_content(&B, &text(&o.dev_e, &B, w, t), t, &mut o.rng).unwrap();
            let id = msgs(&evs, &B)[0];
            sstore::commit_rows(&mut o.store_e, &mut o.dev_e, &out_rows(&B, &own, &evs).0, t, &mut o.rng, |_| Ok(())).unwrap();
            // the rows' bundle as `build_pending` builds it: mailbox tags and the mailbox lifetime
            let env: Vec<u8> = o.store_e.conn().query_row("SELECT envelope FROM outbox WHERE message_id = ?1 AND expiry_ms = 0 LIMIT 1", [&id[..]], |r| r.get(0)).unwrap();
            let env = <[u8; ENVELOPE_LEN]>::try_from(env.as_slice()).unwrap();
            let life = BUNDLE_MAX_LIFETIME_MAILBOX.as_millis() as u64;
            let expiry = hp_route::drawn_expiry_ms(t + life, life, &mut o.rng);
            let b = outbound::unstamped_with(&env, [0x7A; 8], &[[0x7B; 8]], None, expiry, &mut o.rng).unwrap();
            o.store_e.conn().execute("UPDATE outbox SET bundle = ?1, bundle_id = ?2 WHERE message_id = ?3", params![b.encode().to_vec(), &b.bundle_id()[..], &id[..]]).unwrap();
            sent.push((id, *b.bundle_id(), expiry));
        }
        let purge = |s: &mut Store, bid: &[u8; 16], now: u64| {
            s.transaction(|tx, _| {
                forward::purged(tx, bid, now)?;
                tx.execute("DELETE FROM outbox WHERE bundle_id = ?1", params![&bid[..]])?;
                Ok(())
            })
            .unwrap();
        };
        let acked = |s: &Store, id: &[u8; 8]| -> i64 { s.conn().query_row("SELECT acked FROM message WHERE message_id = ?1", [&id[..]], |r| r.get(0)).unwrap() };
        purge(&mut o.store_e, &sent[0].1, T0 + 5 * DAY);
        assert_eq!(acked(&o.store_e, &sent[0].0), 1, "acknowledged on day 5");
        purge(&mut o.store_e, &sent[1].1, sent[1].2);
        assert_eq!(acked(&o.store_e, &sent[1].0), 0, "ran out on day 30: no ack");
        o.cleanup();
    }

    /// f1: an active chat, 60 messages a day for 29 of the 30 days after the ack. Every id must have been
    /// offered to N before the window ends.
    #[test]
    fn si_f1_a_busy_chat_offers_every_id_before_the_window_ends() {
        let mut o = linked("si-f1", 91);
        let nd = o.n.device.device_id;
        let _ = start(&mut o, true);
        o.store_e.conn().execute("UPDATE forward_watch SET acked_ms = ?1", [T0 as i64]).unwrap();
        let (mut put, mut offered) = (0u32, 0usize);
        for h in 0..24 * 31u64 {
            let t = T0 + h * 3_600_000;
            if h < 24 * 29 {
                for _ in 0..2 + h % 2 {
                    put += 1;
                    let mut id = [0u8; 8];
                    id[..4].copy_from_slice(&put.to_be_bytes());
                    o.store_e.conn().execute("INSERT INTO forward_offer (new_device, account_id, message_id, received_ms) VALUES (?1, ?2, ?3, ?4)", params![&nd[..], &B[..], &id[..], t as i64]).unwrap();
                }
            }
            forward::expire(&mut o.store_e, t).unwrap();
            let due = forward::due_offers(o.store_e.conn(), t, &|d| *d == nd).unwrap();
            offered += due.iter().map(|d| d.2.len()).sum::<usize>();
            o.store_e.transaction(|tx, _| forward::offered(tx, &due, t)).unwrap();
        }
        assert_eq!(offered as u32, put, "ids offered, of those kept");
        o.cleanup();
    }

    /// f2: E gets a message after the day's offer, is switched off for 31 days, and starts again:
    /// the id must be offered before it expires.
    #[test]
    fn si_f2_ids_kept_before_a_long_stop_are_still_offered() {
        let mut o = linked("si-f2", 92);
        let (own, nd) = (o.e.account_id, o.n.device.device_id);
        let (mut b, _) = start(&mut o, true);
        ack_at(&mut o, &mut b, T0);
        let t = T0 + 60_000;
        let sent = b.send_content(&own, &text(&b, &own, "only E gets this", t), t, &mut o.rng).unwrap();
        let id = msgs(&sent, &own)[0];
        let got = o.deliver_e(&sent, t);
        e_hears(&mut o, &got, t);
        let n: i64 = o.store_e.conn().query_row("SELECT count(*) FROM forward_offer", [], |r| r.get(0)).unwrap();
        assert_eq!(n, 1, "kept for the next offer");
        // E is off for 31 days; then what `Live::forward_offers` does at its first tick
        let t = t + 31 * DAY;
        assert_eq!(forward::round(&mut o.store_e, t, &|d| *d == nd).unwrap(), vec![(nd, B, vec![id])], "offered once before it goes");
        o.cleanup();
    }

    /// f3: the clock runs a year fast for one tick, then is right again. B has not acknowledged
    /// the manifest: its messages must still be forwarded to N.
    #[test]
    fn si_f3_one_fast_tick_does_not_end_the_forwarding() {
        let mut o = linked("si-f3", 93);
        let own = o.e.account_id;
        let (mut b, _) = start(&mut o, false);
        forward::expire(&mut o.store_e, T0 + 365 * DAY).unwrap();
        let t = T0 + 3_600_000;
        let sent = b.send_content(&own, &text(&b, &own, "are you there", t), t, &mut o.rng).unwrap();
        let got = o.deliver_e(&sent, t);
        e_hears(&mut o, &got, t);
        assert_eq!(forward_rows(&o.store_e), 1, "B knows only E, so E must forward it");
        o.cleanup();
    }

    /// f4: the link is made under a clock a year slow; then the clock is right.
    #[test]
    fn si_f4_a_link_made_under_a_slow_clock_still_forwards() {
        let mut o = linked("si-f4", 94);
        let own = o.e.account_id;
        let (mut b, _) = start(&mut o, false);
        o.store_e.conn().execute("UPDATE forward_watch SET since_ms = ?1", [(T0 - 365 * DAY) as i64]).unwrap();
        forward::expire(&mut o.store_e, T0 + 60_000).unwrap();
        let t = T0 + 3_600_000;
        let sent = b.send_content(&own, &text(&b, &own, "are you there", t), t, &mut o.rng).unwrap();
        let got = o.deliver_e(&sent, t);
        e_hears(&mut o, &got, t);
        assert_eq!(forward_rows(&o.store_e), 1, "B knows only E, so E must forward it");
        o.cleanup();
    }

    /// B7 (7801677280): the windows count upkeep days, at most one a day. A tick a year fast
    /// counts one day and no more, and the day's offers go on once the clock is right again.
    #[test]
    fn a_fast_tick_counts_one_day_and_the_offers_go_on() {
        let mut o = linked("fwd-days", 97);
        let nd = o.n.device.device_id;
        let _ = start(&mut o, false);
        o.store_e.conn().execute("UPDATE forward_watch SET acked_ms = ?1", [T0 as i64]).unwrap();
        let with = |d: &[u8; 16]| *d == nd;
        let keep = |o: &mut Own, i: u8, t: u64| {
            o.store_e.conn().execute("INSERT INTO forward_offer (new_device, account_id, message_id, received_ms) VALUES (?1, ?2, ?3, ?4)", params![&nd[..], &B[..], &[i; 8][..], t as i64]).unwrap();
        };
        let round = |o: &mut Own, t: u64| -> Vec<[u8; 8]> {
            let due = forward::round(&mut o.store_e, t, &with).unwrap();
            o.store_e.transaction(|tx, _| forward::offered(tx, &due, t)).unwrap();
            due.into_iter().flat_map(|d| d.2).collect()
        };
        assert!(round(&mut o, T0).is_empty());
        keep(&mut o, 1, T0 + 3_600_000);
        assert_eq!(round(&mut o, T0 + DAY), vec![[1; 8]]);
        keep(&mut o, 2, T0 + DAY + 3_600_000);
        assert_eq!(round(&mut o, T0 + 365 * DAY), vec![[2; 8]], "a fast tick offers what is due");
        keep(&mut o, 3, T0 + DAY + 7_200_000);
        assert_eq!(round(&mut o, T0 + 2 * DAY), vec![[3; 8]], "the clock is right again: the day's offer goes");
        assert_eq!(forward::watches(o.store_e.conn(), &nd).len(), 1, "the window goes on");
        let days: i64 = o.store_e.conn().query_row("SELECT days FROM forward_watch", [], |r| r.get(0)).unwrap();
        assert_eq!(days, 2, "the day after the ack and the fast tick");
        o.cleanup();
    }

    /// f5: E blocks B while messages wait to be sent again to B's new phone: none may be left to
    /// go once B is a contact again.
    #[test]
    fn si_f5_a_block_drops_what_waits_for_the_blocked_contact() {
        let mut o = linked("si-f5", 95);
        let (own, ed) = (o.e.account_id, o.e.device.device_id);
        let evs = o.dev_e.send_content(&B, &text(&o.dev_e, &B, "one", T0), T0, &mut o.rng).unwrap();
        sstore::commit_rows(&mut o.store_e, &mut o.dev_e, &out_rows(&B, &own, &evs).0, T0, &mut o.rng, |_| Ok(())).unwrap();
        o.store_e.conn().execute("DELETE FROM outbox", []).unwrap();
        assert_eq!(forward::queue_resends(&mut o.store_e, &own, &ed, &B, &conv_of(&B), &[BN], T0 + 1).unwrap(), 1);
        account::block(&mut o.store_e, &B, 1, T0 + 2).unwrap();
        assert_eq!(forward_rows(&o.store_e), 0, "waits for a blocked contact");
        o.cleanup();
    }

    /// f6: E sends a message, edits it, and B's only phone never fetched either. B moves to a new
    /// phone: it must get the message (in some form), not only an edit of one it never had.
    #[test]
    fn si_f6_an_edited_message_still_reaches_the_new_phone() {
        let mut o = linked("si-f6", 96);
        let (own, ed) = (o.e.account_id, o.e.device.device_id);
        let mut bn = Device::new(B, BN, XWingSecretKey::from_seed(SecretBytes::from_array([6; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([7; 32])));
        bn.known = vec![known_of(&o.dev_e)];
        let mut tag = 0;
        let evs = o.dev_e.send_content(&B, &text(&o.dev_e, &B, "helo", T0), T0, &mut o.rng).unwrap();
        let id = msgs(&evs, &B)[0];
        sstore::commit_rows(&mut o.store_e, &mut o.dev_e, &out_rows(&B, &own, &evs).0, T0, &mut o.rng, |_| Ok(())).unwrap();
        let mut p = id.to_vec();
        p.extend_from_slice(b"hello");
        let ev2 = o.dev_e.send_content(&B, &obj(&o.dev_e, &B, ctype::EDIT, p, T0 + 1000), T0 + 1000, &mut o.rng).unwrap();
        let eid = msgs(&ev2, &B)[0];
        let content = o.dev_e.graphs[&B].nodes[&eid].content.clone();
        let a = view::Arrival { conv: conv_of(&B), id: eid, sender: own, own_account: own, content: &content, graph_pos: 1, now_ms: T0 + 1000, read_receipts: true };
        sstore::commit_rows(&mut o.store_e, &mut o.dev_e, &out_rows(&B, &own, &ev2).0, T0 + 1000, &mut o.rng, |tx| view::arrive(tx, &a).map(|_| ())).unwrap();
        // B's newer manifest: the old phone goes, the new one comes
        let t = T0 + DAY;
        o.store_e.conn().execute("DELETE FROM outbox WHERE to_account = ?1", params![&B[..]]).unwrap();
        o.dev_e.known.push(known_of(&bn));
        let setup = o.dev_e.setup(&known_of(&bn), None, t, &mut o.rng).unwrap();
        let mut at = to_dev(&mut bn, &mut tag, &setup, t, &mut o.rng);
        o.dev_e.forget_device(&B, &BD);
        forward::queue_resends(&mut o.store_e, &own, &ed, &B, &conv_of(&B), &[BN], t).unwrap();
        let re = drain_e(&mut o, t);
        at.extend(to_dev(&mut bn, &mut tag, &re, t, &mut o.rng));
        let got = msgs(&at, &own);
        assert!(got.contains(&eid), "control: the edit goes");
        // orch (7804437732): the original is not sent again (its id is its first content); the new
        // phone shows the edit as the message, as its commit applies the arrival
        let dir = std::env::temp_dir().join(format!("hp-node-si-f6-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut s = Store::create_plain_for_test(&dir, &mut o.rng).unwrap();
        let conv = conv_of(&own);
        s.conn().execute("INSERT INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&conv[..], &own[..]]).unwrap();
        let n = &bn.graphs[&own].nodes[&eid];
        let sent = ContentObject::decode(&n.content).unwrap().sent_ms as i64;
        s.conn()
            .execute(
                "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, 1)",
                params![&conv[..], &eid[..], &n.sender_account[..], &n.sender_device[..], sent, t as i64, i64::from(ctype::EDIT), &n.content],
            )
            .unwrap();
        let a = view::Arrival { conv, id: eid, sender: n.sender_account, own_account: B, content: &n.content, graph_pos: 1, now_ms: t, read_receipts: true };
        s.transaction(|tx, _| view::arrive(tx, &a).map(|_| ())).unwrap();
        let shown = view::item(s.conn(), &conv, &eid, &B).unwrap();
        assert!(shown.is_some_and(|i| i.text == "hello" && i.edited && !i.from_me), "the new phone has an edit of a message it never gets");
        drop(s);
        let _ = std::fs::remove_dir_all(&dir);
        o.cleanup();
    }
    /// The commit of the messages in `evs` on E, with the view's rules, as the engine does it.
    fn e_commits(o: &mut Own, evs: &[SEv], rows: &[hp_session::store::OutRow], t: u64) {
        let own = o.e.account_id;
        let arrivals: Vec<([u8; 8], [u8; 32], Vec<u8>)> = msgs(evs, &B).iter().map(|i| { let n = &o.dev_e.graphs[&B].nodes[i]; (*i, n.sender_account, n.content.clone()) }).collect();
        sstore::commit_rows(&mut o.store_e, &mut o.dev_e, rows, t, &mut o.rng, |tx| {
            for (i, s, c) in &arrivals {
                view::arrive(tx, &view::Arrival { conv: conv_of(&B), id: *i, sender: *s, own_account: own, content: c, graph_pos: 0, now_ms: t, read_receipts: true })?;
            }
            Ok(())
        })
        .unwrap();
    }

    /// Whether any message a device holds has `t` in its content.
    fn holds(d: &Device, t: &str) -> bool {
        d.graphs.values().flat_map(|g| g.nodes.values()).any(|n| n.content.windows(t.len()).any(|w| w == t.as_bytes()))
    }

    /// Rule A: B's messages wait on E to go to N (or N asks for them) when they are deleted, expire
    /// or are edited again. Nothing that goes to N carries the text that went; the edit in force
    /// still does.
    #[test]
    fn a_forward_carries_no_deleted_expired_or_replaced_text() {
        for by_gap in [false, true] {
            let mut o = linked(&format!("fwd-text-{by_gap}"), 97);
            let own = o.e.account_id;
            let nd = o.n.device.device_id;
            let (mut b, _) = start(&mut o, false);
            let mut t = T0 + 60_000;
            let mut ids = Vec::new();
            let mut say = |o: &mut Own, ct: u8, p: Vec<u8>, wait: bool| -> [u8; 8] {
                t += 1_000;
                let c = obj(&b, &own, ct, p, t);
                let sent = b.send_content(&own, &c, t, &mut o.rng).unwrap();
                let got = o.deliver_e(&sent, t);
                e_commits(o, &got, &[], t);
                if wait {
                    e_hears(o, &got, t);
                }
                let id = msgs(&got, &B)[0];
                ids.push(id);
                id
            };
            let ed = |id: &[u8; 8], w: &str| [&id[..], w.as_bytes()].concat();
            let a = say(&mut o, ctype::TEXT, b"text a".to_vec(), true);
            say(&mut o, ctype::EDIT, ed(&a, "text a edited"), true);
            let x = say(&mut o, ctype::TEXT, b"text x".to_vec(), true);
            say(&mut o, ctype::EDIT, ed(&x, "text x edited"), true);
            let c = say(&mut o, ctype::TEXT, b"text c".to_vec(), true);
            say(&mut o, ctype::EDIT, ed(&c, "text c one"), true);
            say(&mut o, ctype::EDIT, ed(&c, "text two"), true);
            say(&mut o, ctype::DELETE, a.to_vec(), true);
            let t = T0 + 120_000;
            o.store_e.conn().execute("UPDATE message SET expires_ms = ?1 WHERE message_id = ?2", params![t as i64, &x[..]]).unwrap();
            o.store_e.transaction(|tx, _| view::expire(tx, t).map(|_| ())).unwrap();
            if by_gap {
                o.store_e.conn().execute("DELETE FROM forward_out", []).unwrap();
                assert!(forward::answer_gap(&mut o.store_e, &o.dev_e, &nd, true, &B, &ids, t).unwrap() > 0);
            }
            assert!(forward_rows(&o.store_e) > 0, "control: something waits");
            let fwd = drain_e(&mut o, t);
            assert_eq!(forward_rows(&o.store_e), 0, "what can never go leaves too");
            o.deliver_n(&fwd, t);
            for w in ["text a", "text x", "text c"] {
                assert!(!holds(&o.dev_n, w), "gap {by_gap}: N got '{w}'");
                assert_eq!(view::found_in(o.store_e.conn(), w), Vec::<String>::new(), "on E");
            }
            assert!(holds(&o.dev_n, "text two"), "the edit in force goes");
            o.cleanup();
        }
    }

    /// Rule B: E's own message and its edit wait to go again to B's new phone when E deletes the
    /// message. Neither text goes. The outbox still has their first sends: ciphertext only.
    #[test]
    fn a_resend_carries_no_deleted_text() {
        let mut o = linked("resend-text", 98);
        let (own, ed) = (o.e.account_id, o.e.device.device_id);
        let mut b = b_dev();
        b.known = vec![known_of(&o.dev_e)];
        let mut tag = 0;
        // the fixture's session with B, whose setup B never got: E would send on it
        o.dev_e.sessions.retain(|s| s.peer_account != B);
        let setup = o.dev_e.setup(&b_known(), None, T0, &mut o.rng).unwrap();
        to_dev(&mut b, &mut tag, &setup, T0, &mut o.rng);
        let say = |o: &mut Own, ct: u8, p: Vec<u8>, t: u64| -> [u8; 8] {
            let c = obj(&o.dev_e, &B, ct, p, t);
            let evs = o.dev_e.send_content(&B, &c, t, &mut o.rng).unwrap();
            let rows = out_rows(&B, &own, &evs).0;
            e_commits(o, &evs, &rows, t);
            msgs(&evs, &B)[0]
        };
        let a = say(&mut o, ctype::TEXT, b"text a".to_vec(), T0 + 1);
        let e1 = say(&mut o, ctype::EDIT, [&a[..], b"text one"].concat(), T0 + 2);
        let c = say(&mut o, ctype::TEXT, b"text c".to_vec(), T0 + 3);
        // both wait for a session with the new phone
        for id in [a, e1, c] {
            o.store_e.conn().execute("INSERT INTO forward_out (kind, to_account, to_device, conv_account, message_id, until_ms) VALUES (2, ?1, ?2, ?1, ?3, ?4)", params![&B[..], &BD[..], &id[..], (T0 + DAY) as i64]).unwrap();
        }
        say(&mut o, ctype::DELETE, a.to_vec(), T0 + 4);
        let queued = queued_for(&o.store_e, &BD);
        assert_eq!(forward::queue_resends(&mut o.store_e, &own, &ed, &B, &conv_of(&B), &[BN], T0 + 5).unwrap(), 2, "the other message, and the delete");
        let re = drain_e(&mut o, T0 + 5);
        to_dev(&mut b, &mut tag, &re, T0 + 5, &mut o.rng);
        for w in ["text a", "text one"] {
            assert!(!holds(&b, w), "B got '{w}' again");
            assert_eq!(view::found_in(o.store_e.conn(), w), Vec::<String>::new(), "on E");
        }
        assert!(holds(&b, "text c"), "control: the other message goes");
        assert!(queued >= 4, "the first sends still wait in the outbox: {queued}");
        o.cleanup();
    }
}

/// A send to a device that a manifest lists but that this one has no session with (the
/// stand-in, 7945506131): it waits in `forward_out` and goes once the session is there.
#[cfg(test)]
mod no_session_tests {
    use super::own_fixture::{b_known, linked, Own, B, BD, T0};
    use super::{Config, Engine, Platform};
    use crate::api::Event;
    use crate::forward;
    use crate::power::{Clock, SimulatedPower};
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
    use hp_identity::account;
    use hp_platform::{KeyVault, NoAuth};
    use hp_session::{Device, Event as SEv, Known};
    use hp_store::sql::params;
    use hp_store::Store;
    use hp_wire::manifest::{DeviceEntry, Manifest};
    use hp_wire::consts::RULE_B_RESEND_MAX;
    use hp_wire::session::{ctype, ContentObject};
    use hp_wire::{Bundle, BundleFields, BundleKind, Payload};
    use std::sync::Arc;
    use tokio::sync::mpsc;

    struct At(u64);
    impl Clock for At {
        fn now_ms(&self) -> u64 {
            self.0
        }
    }

    /// E's engine on its stored state, without links; contact B's device as E knows it (the
    /// fixture stores no manifest of B's).
    fn start(dir: &std::path::Path, vault: Box<dyn KeyVault + Send>, now: u64) -> (Engine, tokio::runtime::Runtime, mpsc::UnboundedReceiver<Event>) {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (me, _) = mpsc::unbounded_channel();
        let (ev, evr) = mpsc::unbounded_channel();
        let mut cfg = Config::new(dir.to_path_buf());
        cfg.discovery = false;
        let plat = Platform {
            vault,
            auth: Box::new(NoAuth),
            power: Arc::new(SimulatedPower::full()),
            lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
            clock: Arc::new(At(now)),
            rng: Box::new(TestRng::seeded(8)),
            net: Arc::new(crate::preview::OsNet),
            internet: Arc::new(hp_net::node::ProductionNet),
        };
        let mut e = Engine::new(cfg, plat, rt.handle().clone(), me, ev);
        e.open_existing().unwrap();
        e.refresh_contacts();
        e.live.as_mut().unwrap().dev.known.push(b_known());
        (e, rt, evr)
    }

    struct W {
        eng: Engine,
        rt: tokio::runtime::Runtime,
        evr: mpsc::UnboundedReceiver<Event>,
        dirs: [std::path::PathBuf; 2],
        own: [u8; 32],
        nd: [u8; 16],
        dev_n: Device,
        dev_b: Device,
        rng: TestRng,
        tag: u64,
        t: u64,
        /// The own manifest and prekey records N read in the own conversation.
        controls: Vec<(u8, Vec<u8>)>,
    }

    /// A message a device read: (conversation, id, the sender's device, object).
    type Read = ([u8; 32], [u8; 8], [u8; 16], ContentObject);

    impl W {
        /// E knows its own device N and contact B's device, with a session with neither.
        fn new(name: &str, seed: u64) -> W {
            let Own { dirs, vault_e, mut store_e, e, mut dev_e, n, mut dev_n, mut rng, .. } = linked(name, seed);
            let (own, nd) = (e.account_id, n.device.device_id);
            dev_e.forget_device(&own, &nd);
            dev_e.forget_device(&B, &BD);
            let known = dev_n.known.clone();
            dev_n.forget_device(&own, &e.device.device_id);
            dev_n.known = known;
            hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
            store_e.conn().execute("DELETE FROM outbox", []).unwrap();
            drop((store_e, dev_e));
            let (eng, rt, evr) = start(&dirs[0], Box::new(vault_e), T0 + 10);
            let dev_b = Device::new(B, BD, XWingSecretKey::from_seed(SecretBytes::from_array([4; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([5; 32])));
            let mut w = W { eng, rt, evr, dirs, own, nd, dev_n, dev_b, rng, tag: 1_000, t: T0 + 1_000, controls: Vec::new() };
            let d = &w.live().dev;
            assert!(d.known.iter().any(|k| k.device_id == nd) && d.active_session(&own, &nd).is_none() && d.active_session(&B, &BD).is_none(), "control: listed, no session");
            // B knows E by its keys, as a contact does
            let (spk_id, spk_pub) = d.spk_public();
            let e = Known { account: own, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub };
            w.dev_b.known = vec![e];
            w
        }

        fn live(&mut self) -> &mut super::Live {
            self.eng.live.as_mut().unwrap()
        }

        fn say(&mut self, ct: u8, p: Vec<u8>) -> [u8; 8] {
            self.t += 1_000;
            let (t, W { eng, rng, .. }) = (self.t, self);
            eng.live.as_mut().unwrap().send_obj(&B, ct, p, t, rng).unwrap()
        }

        fn commit(&mut self) {
            self.eng.live.as_mut().unwrap().dirty = true;
            self.eng.commit_and_release();
        }

        fn restart(self) -> W {
            let W { eng, rt, evr, dirs, own, nd, dev_n, dev_b, rng, tag, t, controls } = self;
            let Engine { plat, .. } = eng;
            drop((rt, evr));
            let (eng, rt, evr) = start(&dirs[0], plat.vault, t);
            W { eng, rt, evr, dirs, own, nd, dev_n, dev_b, rng, tag, t, controls }
        }

        /// The ids waiting for `device`, in their order.
        fn waiting(&mut self, device: &[u8; 16]) -> Vec<[u8; 8]> {
            let mut st = self.eng.live.as_ref().unwrap().store.conn().prepare("SELECT message_id FROM forward_out WHERE to_device = ?1 ORDER BY rowid").unwrap();
            st.query_map([&device[..]], |r| r.get::<_, Vec<u8>>(0)).unwrap().map(|x| x.unwrap().try_into().unwrap()).collect()
        }

        /// E sets up a session with `k`, then the engine's step sends what waits. What `device`
        /// reads of it: (conversation, id, sender's device, object).
        fn session_then_step(&mut self, k: &Known) -> Vec<Read> {
            self.t += 1_000;
            let (t, W { eng, rng, dev_n, dev_b, tag, own, controls, .. }) = (self.t, &mut *self);
            let live = eng.live.as_mut().unwrap();
            let evs = live.dev.setup(k, None, t, rng).unwrap();
            live.emit_rows(&k.account, evs);
            live.forward_step(t, rng);
            eng.commit_and_release();
            let rows: Vec<(Vec<u8>, Option<Vec<u8>>)> = {
                let mut st = eng.live.as_ref().unwrap().store.conn().prepare("SELECT envelope, to_device FROM outbox WHERE to_account = ?1 ORDER BY out_id").unwrap();
                st.query_map([&k.account[..]], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|x| x.unwrap()).collect()
            };
            let d = if k.account == *own { dev_n } else { dev_b };
            let mut got = Vec::new();
            for (env, to) in rows {
                if to.is_some_and(|x| x[..] != k.device_id[..]) {
                    continue;
                }
                *tag += 1;
                for e in d.deliver(*tag, &env, t, rng) {
                    match e {
                        SEv::Msg { conv, id, content, .. } => got.push((conv, id, d.graphs[&conv].nodes[&id].sender_device, ContentObject::decode(&content).unwrap())),
                        SEv::Control { ctype, payload, .. } => controls.push((ctype, payload.0.to_vec())),
                        SEv::OwnRead { at_ms, ids, .. } => controls.push((ctype::READ, [&at_ms.to_be_bytes()[..], &ids.concat()].concat())),
                        _ => {}
                    }
                }
            }
            got
        }

        fn known_n(&mut self) -> Known {
            let (own, nd) = (self.own, self.nd);
            self.live().dev.known.iter().find(|k| k.account == own && k.device_id == nd).cloned().unwrap()
        }

        fn end(self) {
            let W { eng, rt, dirs, .. } = self;
            drop(eng);
            drop(rt);
            for d in dirs {
                let _ = std::fs::remove_dir_all(d);
            }
        }
    }

    fn ed(id: &[u8; 8], w: &str) -> Vec<u8> {
        [&id[..], w.as_bytes()].concat()
    }

    /// Messages, a reaction, a receipt, an edit and a delete, each with its message still
    /// waiting, and a restart in between. Both devices get them in the order they were written,
    /// with their ids; a text that was edited or deleted meanwhile does not go, its edit and its
    /// delete do.
    #[test]
    fn what_was_written_without_a_session_goes_in_order_once_there_is_one() {
        let mut w = W::new("nosess-order", 101);
        let (nd, me) = (w.nd, w.live().dev.device_id);
        let one = w.say(ctype::TEXT, b"one".to_vec());
        w.commit();
        let like = w.say(ctype::REACTION, [&one[..], &[1, 1, b'+']].concat());
        let two = w.say(ctype::TEXT, b"two".to_vec());
        w.commit();
        let edit = w.say(ctype::EDIT, ed(&two, "two, edited"));
        let three = w.say(ctype::TEXT, b"three".to_vec());
        w.commit();
        let del = w.say(ctype::DELETE, three.to_vec());
        let read = w.say(ctype::READ, [&[1u8][..], &one[..]].concat());
        w.commit();
        // more, so that no other order (the ids', say) is theirs by chance
        let more: Vec<[u8; 8]> = (0..12).map(|k| w.say(ctype::TEXT, format!("more {k}").into_bytes())).collect();
        w.commit();
        assert!(!more.is_sorted(), "control");
        let all: Vec<[u8; 8]> = [one, like, two, edit, three, del, read].into_iter().chain(more.iter().copied()).collect();
        assert_eq!(w.waiting(&nd), all);
        assert_eq!(w.waiting(&BD), all);
        let mut w = w.restart();
        assert_eq!(w.waiting(&nd), all, "a stop loses nothing");

        let kn = w.known_n();
        for (k, device) in [(kn, nd), (b_known(), BD)] {
            let got = w.session_then_step(&k);
            let ids: Vec<[u8; 8]> = got.iter().map(|g| g.1).collect();
            let want: Vec<[u8; 8]> = [one, like, edit, del, read].into_iter().chain(more.iter().copied()).collect();
            assert_eq!(ids, want, "{device:?}");
            let conv = if device == nd { B } else { w.own };
            assert!(got.iter().all(|g| g.0 == conv && g.2 == me), "in the conversation, from this device");
            assert!(!got.iter().any(|g| g.3.payload == b"two" || g.3.payload == b"three"), "a text that is gone went out");
            assert!(w.waiting(&device).is_empty(), "each once");
            if device == nd {
                assert_eq!(w.waiting(&BD), all, "B still waits");
            }
        }
        // the rows to the contact name the message, so its routing ack counts; the own copy's do not
        let named = |w: &mut W, acc: [u8; 32]| -> i64 { w.live().store.conn().query_row("SELECT count(DISTINCT message_id) FROM outbox WHERE to_account = ?1", [&acc[..]], |r| r.get(0)).unwrap() };
        let own = w.own;
        assert_eq!((named(&mut w, B), named(&mut w, own)), (17, 0));
        // and each own copy says what it carries, so that it goes again after a change of the own
        // address key set (§4.3)
        let refs: Vec<Option<hp_identity::own_again::OwnRef>> = {
            let mut st = w.eng.live.as_ref().unwrap().store.conn().prepare("SELECT own_ref FROM outbox WHERE to_account = ?1 AND kind != ?2 ORDER BY out_id").unwrap();
            st.query_map(params![&own[..], super::KIND_SETUP], |r| r.get::<_, Option<Vec<u8>>>(0)).unwrap().map(|x| x.unwrap().and_then(|b| hp_identity::own_again::OwnRef::decode(&b))).collect()
        };
        let want: Vec<_> = [one, like, edit, del, read].into_iter().chain(more.iter().copied()).map(|id| Some(hp_identity::own_again::OwnRef::Message { conv: B, id })).collect();
        assert_eq!(refs, want);
        // with a session nothing waits any more
        w.say(ctype::TEXT, b"four".to_vec());
        w.commit();
        assert!(w.waiting(&nd).is_empty() && w.waiting(&BD).is_empty());
        w.end();
    }

    /// The marks for `device`, in the order they are served in.
    fn marks(w: &mut W, device: &[u8; 16]) -> Vec<u8> {
        forward::identity_due(w.live().store.conn(), &|_, d| d == device).unwrap().into_iter().map(|x| x.2).collect()
    }

    /// The identity objects among what a device read, in order.
    fn objects(got: &[Read]) -> Vec<(u8, Vec<u8>)> {
        got.iter().filter(|g| g.3.ctype >= ctype::MANIFEST && g.3.ctype <= ctype::ADDRESS_KEY_SET).map(|g| (g.3.ctype, g.3.payload.clone())).collect()
    }

    /// Contact B's manifest, listing `BD`, in E's store (E took it when B became a contact).
    fn b_manifest(s: &Store) {
        let devices = vec![DeviceEntry { device_id: BD, dsk_pub: Box::new([0; hp_wire::consts::HYBRID_PUBLIC_KEY_LEN]), dik_pub: Box::new([0; hp_wire::consts::XWING_PUBLIC_KEY_LEN]), added_at: 1 }];
        let m = Manifest { account_id: B, aik_pub: Box::new([0; hp_wire::consts::AIK_PUBLIC_KEY_LEN]), version: 1, devices, revoked: vec![], sig_aik: Box::new([0; hp_wire::consts::AIK_SIGNATURE_LEN]) }.encode().unwrap();
        s.conn().execute("INSERT INTO manifest (account_id, version, bytes, hash, received_ms) VALUES (?1, 1, ?2, ?3, 0)", params![&B[..], &m, &[0u8; 32][..]]).unwrap();
    }

    /// A rotation of the own address key set now, as after a block; the new set.
    fn rotate(w: &mut W) -> Vec<u8> {
        w.live().store.conn().execute("UPDATE rotation_state SET last_rotation_ms = 0, pending_since_ms = 1", []).unwrap();
        let now = w.eng.now();
        let W { eng, rng, .. } = &mut *w;
        assert!(eng.live.as_mut().unwrap().rotate_keys(now, rng), "control: rotated");
        w.commit();
        let live = w.live();
        account::own_aks(&live.store, &live.account).unwrap().encode().unwrap().to_vec()
    }

    /// orch's case: E (a contact, from B's side) rotates its address keys, twice, while it has no
    /// session with B's new device, and stops in between. The device gets the set that is current
    /// once there is a session, and only that one, before the message that waited; with it, what
    /// the device sends is addressed to tags E listens to after `AKS_OLD_LISTEN`, and with the
    /// set it had before it is not.
    #[test]
    fn a_device_that_missed_a_rotation_gets_the_current_set_only() {
        let mut w = W::new("nosess-aks", 102);
        b_manifest(&w.live().store);
        let before = { let l = w.live(); account::own_aks(&l.store, &l.account).unwrap() };
        let first = rotate(&mut w);
        assert_eq!(marks(&mut w, &BD), vec![ctype::ADDRESS_KEY_SET]);
        assert!(w.waiting(&BD).is_empty(), "a mark, not a copy");
        let hello = w.say(ctype::TEXT, b"hello".to_vec());
        w.commit();
        let mut w = w.restart();
        let last = rotate(&mut w);
        assert_ne!(first, last);
        assert_eq!(marks(&mut w, &BD), vec![ctype::ADDRESS_KEY_SET], "one mark");
        let got = w.session_then_step(&b_known());
        assert_eq!(objects(&got), vec![(ctype::ADDRESS_KEY_SET, last.clone())], "the last set, once");
        assert_eq!(got.last().unwrap().1, hello, "the messages after it");
        assert!(marks(&mut w, &BD).is_empty());

        let later = w.eng.now() + u64::from(hp_wire::consts::AKS_OLD_LISTEN + 1) * hp_wire::consts::TAG_EPOCH.as_millis() as u64;
        let me = w.live().dev.device_id;
        let tag = |s: &hp_wire::AddressKeySet| crate::outbound::device_tag(&SecretBytes::from_array(*s.tag_key.expose_secret()), &me, later);
        let set = hp_wire::AddressKeySet::decode(&last).unwrap();
        let own_now = { let l = w.live(); account::own_aks(&l.store, &l.account).unwrap() };
        assert_eq!(tag(&set), tag(&own_now), "E listens to what the device addresses");
        assert!(tag(&before) != tag(&own_now) && !w.live().old_own_tags(later).contains(&tag(&before)), "with the old set nobody would");
        w.end();
    }

    /// E's account gets a device while E has no session with B's device nor with its own N: each
    /// gets the current manifest, then the prekey record of every device but its own, once.
    #[test]
    fn a_device_that_missed_a_manifest_gets_the_current_one_and_the_prekeys() {
        let mut w = W::new("nosess-man", 106);
        b_manifest(&w.live().store);
        let (own, nd, now) = (w.own, w.nd, w.eng.now());
        w.live().store.conn().execute("INSERT INTO manifest_publish_pending (id, version) SELECT 1, version FROM manifest WHERE account_id = ?1", [&own[..]]).unwrap();
        for k in 0..2 {
            // published twice (a stop before the first commit does that): still one mark each
            let W { eng, rng, .. } = &mut w;
            let live = eng.live.as_mut().unwrap();
            live.queued_manifest = None;
            live.publish_manifest(now + k, rng);
        }
        w.commit();
        let hello = w.say(ctype::TEXT, b"hello".to_vec());
        w.commit();
        let mut w = w.restart();
        for d in [nd, BD] {
            assert_eq!(marks(&mut w, &d), vec![ctype::MANIFEST, ctype::PREKEY]);
        }
        let live = w.live();
        let (m, bytes) = account::load_manifest(&live.store, &own).unwrap().unwrap();
        let recs = super::own_prekeys(&live.store, &live.account, &m);
        assert_eq!(recs.len(), 2, "control: two devices");
        let got = w.session_then_step(&b_known());
        let want: Vec<(u8, Vec<u8>)> = std::iter::once((ctype::MANIFEST, bytes.clone())).chain(recs.iter().map(|(_, r)| (ctype::PREKEY, r.clone()))).collect();
        assert_eq!(objects(&got), want, "the contact's device");
        assert_eq!(got.last().unwrap().1, hello, "the messages after them");
        // the own device gets them in the own conversation, without its own record
        let kn = w.known_n();
        w.controls.clear();
        w.session_then_step(&kn);
        let want: Vec<(u8, Vec<u8>)> = std::iter::once((ctype::MANIFEST, bytes)).chain(recs.iter().filter(|(d, _)| *d != nd).map(|(_, r)| (ctype::PREKEY, r.clone()))).collect();
        assert_eq!(w.controls, want, "the own device");
        assert!(marks(&mut w, &nd).is_empty() && marks(&mut w, &BD).is_empty());
        w.end();
    }

    fn graph_size(w: &mut W) -> usize {
        w.live().dev.graphs.get(&B).map_or(0, |g| g.nodes.len())
    }

    /// An object that this device sent to the others goes as the same message; one it did not
    /// send (another own device did) goes as a new one, which that device then acknowledges for
    /// rule A. Nothing goes while a revocation's manifest has not had its commit, and nothing goes
    /// twice before the commit that clears the marks.
    #[test]
    fn the_current_object_goes_as_the_message_the_others_got() {
        let mut w = W::new("nosess-same", 108);
        b_manifest(&w.live().store);
        let set = rotate(&mut w);
        let n = graph_size(&mut w);
        let t = w.t;
        w.live().aks_held = true;
        let W { eng, rng, .. } = &mut w;
        let live = eng.live.as_mut().unwrap();
        let evs = live.dev.setup(&b_known(), None, t, rng).unwrap();
        live.emit_rows(&B, evs);
        let rows = live.out.len();
        live.forward_step(t, rng);
        assert_eq!(live.out.len(), rows, "held");
        live.aks_held = false;
        live.forward_step(t, rng);
        let once = live.out.len();
        assert!(once > rows, "control");
        live.forward_step(t, rng);
        assert_eq!(live.out.len(), once, "twice");
        w.commit();
        assert!(marks(&mut w, &BD).is_empty());
        assert_eq!(graph_size(&mut w), n, "the same message: {} B", set.len());
        // the current manifest was never sent by this device: a new message, for BD alone
        let nd = w.nd;
        let watch = [0x11u8; 8];
        w.live().store.conn().execute("INSERT INTO forward_watch (new_device, account_id, device_id, since_ms, manifest_msg) VALUES (?1, ?2, ?3, 1, ?4)", params![&nd[..], &B[..], &BD[..], &watch[..]]).unwrap();
        w.live().id_missed.push((B, BD, ctype::MANIFEST, 0));
        w.commit();
        let W { eng, rng, .. } = &mut w;
        eng.live.as_mut().unwrap().forward_step(t, rng);
        w.commit();
        assert_eq!(graph_size(&mut w), n + 1);
        let m: Vec<u8> = w.live().store.conn().query_row("SELECT manifest_msg FROM forward_watch", [], |r| r.get(0)).unwrap();
        let id: [u8; 8] = m.try_into().unwrap();
        let node = w.live().dev.graphs[&B].nodes[&id].content.clone();
        assert_eq!(ContentObject::decode(&node).unwrap().ctype, ctype::MANIFEST, "its ack is waited for");
        let to: i64 = w.live().store.conn().query_row("SELECT count(DISTINCT to_device) FROM outbox WHERE message_id = ?1 AND to_device IS NOT NULL", [&id[..]], |r| r.get(0)).unwrap();
        assert_eq!(to, 1);
        w.end();
    }

    /// No mark for a blocked or a provisional contact, for a device its manifest does not list, or
    /// for one that has a session; and the marks go with the device, and with a block.
    #[test]
    fn who_gets_no_mark_and_when_marks_go() {
        let mut w = W::new("nosess-marks", 107);
        rotate(&mut w);
        assert!(marks(&mut w, &BD).is_empty(), "B's manifest is not here");
        b_manifest(&w.live().store);
        w.live().store.conn().execute("UPDATE contact SET provisional = 1", []).unwrap();
        let set = { let l = w.live(); account::own_aks(&l.store, &l.account).unwrap().encode().unwrap().to_vec() };
        w.say(ctype::ADDRESS_KEY_SET, set.clone());
        w.commit();
        assert!(marks(&mut w, &BD).is_empty(), "provisional");
        w.live().store.conn().execute("UPDATE contact SET provisional = 0", []).unwrap();
        w.say(ctype::ADDRESS_KEY_SET, set.clone());
        w.commit();
        assert_eq!(marks(&mut w, &BD).len(), 1, "control");
        forward::dropped(&mut w.live().store, &B, &[BD]).unwrap();
        assert!(marks(&mut w, &BD).is_empty(), "its device left");
        w.say(ctype::ADDRESS_KEY_SET, set.clone());
        w.commit();
        hp_identity::account::block(&mut w.live().store, &B, 1, T0 + 5_000).unwrap();
        assert!(marks(&mut w, &BD).is_empty(), "blocked");
        w.live().dev.block(B);
        w.live().id_missed.push((B, BD, ctype::ADDRESS_KEY_SET, 0));
        w.commit();
        assert!(marks(&mut w, &BD).is_empty(), "blocked meanwhile");
        // an own device that is revoked
        let (own, nd) = (w.own, w.nd);
        w.live().id_missed.push((own, nd, ctype::MANIFEST, 0));
        w.commit();
        assert_eq!(marks(&mut w, &nd).len(), 1, "control");
        forward::forget(&mut w.live().store, &own, &nd).unwrap();
        assert!(marks(&mut w, &nd).is_empty());
        let kb = b_known();
        w.live().dev.blocked.remove(&B);
        w.live().store.conn().execute("DELETE FROM blocklist", []).unwrap();
        w.live().store.conn().execute("INSERT OR IGNORE INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'B', 'b', 0)", params![&B[..]]).unwrap();
        w.session_then_step(&kb);
        w.say(ctype::ADDRESS_KEY_SET, set);
        w.commit();
        assert!(marks(&mut w, &BD).is_empty(), "it has a session");
        w.end();
    }

    /// The newest `RULE_B_RESEND_MAX` for each device, for `BUNDLE_MAX_LIFETIME_MAILBOX`.
    #[test]
    fn the_newest_ones_wait_and_not_for_ever() {
        let mut w = W::new("nosess-bound", 103);
        let nd = w.nd;
        let mut ids = Vec::new();
        for k in 0..RULE_B_RESEND_MAX + 7 {
            ids.push(w.say(ctype::TEXT, format!("m{k}").into_bytes()));
            if k % 100 == 0 {
                w.commit();
            }
        }
        w.commit();
        assert!(w.waiting(&nd) == ids[7..], "the newest");
        assert!(w.waiting(&BD) == ids[7..], "for each device");
        // the engine's clock stands still here
        let end = w.eng.now() + hp_wire::consts::BUNDLE_MAX_LIFETIME_MAILBOX.as_millis() as u64;
        forward::expire(&mut w.live().store, end).unwrap();
        assert!(!w.waiting(&nd).is_empty(), "within the time");
        forward::expire(&mut w.live().store, end + 1).unwrap();
        assert!(w.waiting(&nd).is_empty() && w.waiting(&BD).is_empty());
        w.end();
    }

    /// Nothing waits for a device that left its account's manifest, nor for a blocked contact.
    #[test]
    fn what_waits_goes_with_its_device() {
        let mut w = W::new("nosess-gone", 104);
        let (own, nd) = (w.own, w.nd);
        w.say(ctype::TEXT, b"one".to_vec());
        w.commit();
        forward::forget(&mut w.live().store, &own, &nd).unwrap();
        assert!(w.waiting(&nd).is_empty() && w.waiting(&BD).len() == 1);
        forward::dropped(&mut w.live().store, &B, &[[0x77; 16]]).unwrap();
        assert_eq!(w.waiting(&BD).len(), 1, "another device");
        forward::dropped(&mut w.live().store, &own, &[BD]).unwrap();
        assert_eq!(w.waiting(&BD).len(), 1, "another account's device with the same id");
        forward::dropped(&mut w.live().store, &B, &[BD]).unwrap();
        assert!(w.waiting(&BD).is_empty());
        w.say(ctype::TEXT, b"two".to_vec());
        w.commit();
        assert_eq!((w.waiting(&nd).len(), w.waiting(&BD).len()), (1, 1), "control");
        let now = w.t;
        hp_identity::account::block(&mut w.live().store, &B, 1, now).unwrap();
        assert!(w.waiting(&nd).is_empty() && w.waiting(&BD).is_empty(), "blocked");
        w.end();
    }

    /// Messages of B's in E's store, unread: their ids are `[k; 8]`.
    fn from_b(w: &mut W, ks: &[u8]) {
        let c = super::conv_of(&B);
        let s = &w.live().store;
        s.conn().execute("INSERT OR IGNORE INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&c[..], &B[..]]).unwrap();
        for k in ks {
            let body = ContentObject { ctype: ctype::TEXT, sent_ms: T0, parents: vec![], payload: vec![*k] }.encode().unwrap();
            s.conn()
                .execute(
                    "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, delivery, graph_pos) VALUES (?1, ?2, ?3, ?4, ?5, ?5, 1, ?6, 1, 0, 0)",
                    params![&c[..], &[*k; 8][..], &B[..], &BD[..], T0 as i64, body],
                )
                .unwrap();
        }
    }

    fn mark_read(w: &mut W, k: u8) {
        let conv = crate::api::ConvId(super::conv_of(&B));
        w.eng.input(super::EngineInput::Command(1, crate::api::Command::MarkRead { conv, up_to: crate::api::MessageId([k; 8]) }));
        w.eng.commit_and_release();
    }

    /// The outbox rows for `acc`: (row, device, length).
    fn rows_for(w: &mut W, acc: [u8; 32]) -> Vec<(i64, Option<Vec<u8>>, i64)> {
        let mut st = w.live().store.conn().prepare("SELECT out_id, to_device, length(envelope) FROM outbox WHERE to_account = ?1 ORDER BY out_id").unwrap();
        st.query_map([&acc[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|x| x.unwrap()).collect()
    }

    /// M1b §3.7 rule 4: E writes to B, whose device never answers, and then nothing more. A copy of
    /// the setup goes with a tick once its time has come, to B's device and to N, naming no message.
    #[test]
    fn a_setup_goes_again_by_itself() {
        let mut w = W::new("copy-alone", 151);
        let nd = w.nd;
        let kn = w.known_n();
        w.session_then_step(&kn);
        w.session_then_step(&b_known());
        w.say(ctype::TEXT, b"hello".to_vec());
        w.commit();
        // B's rows go; N's setup is still on its way: without a row N would have it
        w.live().store.conn().execute("DELETE FROM outbox WHERE to_device = ?1 OR kind = 0", [&BD[..]]).unwrap();
        w.built_for_n(None);
        let count = |w: &mut W| -> Vec<(Vec<u8>, i64, i64)> {
            let mut st = w.live().store.conn().prepare("SELECT to_device, kind, count(*) FROM outbox WHERE message_id IS NULL GROUP BY to_device, kind ORDER BY to_device = ?1").unwrap();
            st.query_map([&nd[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|x| x.unwrap()).collect()
        };
        let tick = |w: &mut W, ms: u64| {
            w.t += ms;
            let t = w.t;
            w.live().last_policy_ms = 0;
            w.eng.tick(t);
            let W { eng, rng, .. } = &mut *w;
            // to own devices the engine's step sends them
            eng.live.as_mut().unwrap().forward_step(t, rng);
            w.commit();
        };
        tick(&mut w, 1_000);
        assert_eq!(count(&mut w), vec![(nd.to_vec(), 1, 19)], "not yet");
        tick(&mut w, SETUP_RESEND_MS);
        assert_eq!(count(&mut w), vec![(BD.to_vec(), 1, 19), (nd.to_vec(), 1, 38)]);
        w.end();
    }

    const SETUP_RESEND_MS: u64 = hp_wire::consts::SETUP_RESEND.as_millis() as u64;
    const DAY_MS: u64 = 86_400_000;

    impl W {
        /// N's rows of setups without a bundle get one, under the tag of today or under `other`.
        fn built_for_n(&mut self, other: Option<[u8; 8]>) {
            let (own, nd, t) = (self.own, self.nd, self.t);
            let live = self.live();
            let today = live.address(&own, Some(nd), t).unwrap();
            let rows: Vec<(i64, Vec<u8>)> = {
                let mut st = live.store.conn().prepare("SELECT out_id, envelope FROM outbox WHERE to_device = ?1 AND kind = 1 AND bundle IS NULL").unwrap();
                st.query_map([&nd[..]], |r| Ok((r.get(0)?, r.get(1)?))).unwrap().map(|x| x.unwrap()).collect()
            };
            for (row, env) in rows {
                let f = BundleFields { priority: 1, hops_left: 8, copies: 8, expiry: 30_000_000, postage_nonce: [0; 8], tags: [other.unwrap_or(today), [1; 8], [2; 8], [3; 8], [4; 8]], payload: Payload::Sealed(Box::new(env.try_into().unwrap())) };
                let b = Bundle::new(BundleKind::Msg, f).unwrap();
                live.store.conn().execute("UPDATE outbox SET bundle = ?1, bundle_id = ?2 WHERE out_id = ?3", params![b.encode().to_vec(), &b.bundle_id()[..], row]).unwrap();
            }
        }

        /// The rows for N: (kind, envelope, stored tag).
        fn for_n(&mut self) -> Vec<(u8, Vec<u8>, Option<Vec<u8>>)> {
            let nd = self.nd;
            let mut st = self.live().store.conn().prepare("SELECT kind, envelope, tag0 FROM outbox WHERE to_device = ?1 ORDER BY out_id").unwrap();
            st.query_map([&nd[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap().map(|x| x.unwrap()).collect()
        }

        fn setups_for_n(&mut self) -> Vec<Vec<u8>> {
            self.for_n().into_iter().filter(|r| r.0 == super::KIND_SETUP).map(|r| r.1).collect()
        }

        /// A tick `ms` later, with the engine's step and its commit, twice: a new session starts once what
        /// was sealed before is stored.
        fn tick_and_step(&mut self, ms: u64) {
            self.t += ms;
            for _ in 0..2 {
                let t = self.t;
                self.live().last_policy_ms = 0;
                self.eng.tick(t);
                let W { eng, rng, .. } = &mut *self;
                eng.live.as_mut().unwrap().forward_step(t, rng);
                self.commit();
            }
        }

        /// One new setup goes to N, none of its pieces is one of the `old` one. Where the pair key's
        /// maker is E, that key goes again too: the second envelope brings a copy of the setup (M1b
        /// §3.7 rule 4), the same bytes on the same day.
        fn one_new_setup(&mut self, old: &[Vec<u8>]) {
            let (new, carried) = (self.setups_for_n(), self.for_n().iter().filter(|r| r.0 != super::KIND_SETUP).count());
            assert!(carried == 1 || carried == 2, "control: the message, and the pair key: {carried}");
            assert_eq!(new.len(), 19 * carried);
            assert!(new.iter().all(|x| !old.contains(x)) && new.chunks(19).all(|c| c == &new[..19]));
        }

        /// N reads what waits for it in the outbox; returns the texts.
        fn n_reads(&mut self) -> Vec<Vec<u8>> {
            let (rows, t) = (self.for_n(), self.t);
            let W { dev_n, rng, tag, .. } = self;
            let mut got = Vec::new();
            for (_, env, _) in rows {
                *tag += 1;
                for e in dev_n.deliver(*tag, &env, t, rng) {
                    if let SEv::Msg { content, .. } = e {
                        got.push(ContentObject::decode(&content).unwrap().payload.clone());
                    }
                }
            }
            got
        }
    }

    /// E with a session to N whose setup's bundles went, under today's tag or another one, and a
    /// message in it; N has got nothing.
    fn unanswered(name: &str, seed: u64, other: Option<[u8; 8]>) -> W {
        let mut w = W::new(name, seed);
        let (kn, t) = (w.known_n(), w.t);
        let W { eng, rng, own, .. } = &mut w;
        let live = eng.live.as_mut().unwrap();
        let evs = live.dev.setup(&kn, None, t, rng).unwrap();
        live.emit_rows(own, evs);
        w.say(ctype::TEXT, b"first".to_vec());
        w.commit();
        w.built_for_n(other);
        assert_eq!(w.setups_for_n().len(), 19, "control");
        w
    }

    /// M1b §6.4: the engine tells the session layer which link brought a setup's fragment, and which
    /// account a bound link belongs to. Whatever comes over one link, a setup over another one gets
    /// through, and what a contact's device brought stays.
    #[test]
    fn a_flood_of_fragments_over_one_link_keeps_no_setup_out() {
        use hp_wire::session::{Envelope, Fragment};
        let mut w = W::new("frag-shares", 157);
        let ke = w.dev_b.known[0].clone();
        let t = w.t;
        let s: Vec<_> = w.dev_b.setup(&ke, None, t, &mut w.rng).unwrap().into_iter().filter_map(|e| if let SEv::Emit { envelope, .. } = e { Some(envelope) } else { None }).collect();
        let brings = |w: &mut W, link: u64, envelope: [u8; hp_wire::consts::ENVELOPE_LEN]| {
            w.tag += 1;
            let mut bundle_id = [0u8; 16];
            bundle_id[..8].copy_from_slice(&w.tag.to_be_bytes());
            let W { eng, rng, .. } = &mut *w;
            let live = eng.live.as_mut().unwrap();
            live.recv_link.insert(bundle_id, link);
            live.handle_router(vec![super::ROut::ToSession { envelope: Box::new(envelope), bundle_id, hops_left: 8 }], t, rng);
        };
        let made_up = |n: u64| {
            let f = Fragment { obj: 1, object_id: n.to_be_bytes(), index: 0, count: 2, total_len: 500, data: Box::new([1; hp_wire::consts::FRAGMENT_DATA_LEN]) };
            Envelope::Fragment(f).encode().unwrap()
        };
        w.live().bound.insert(9, (B, BD));
        for e in &s[..3] {
            brings(&mut w, 9, *e);
        }
        for n in 1..=1_000 {
            brings(&mut w, 7, made_up(n));
        }
        assert_eq!(w.live().dev.pending_objects().len(), 1 + hp_wire::consts::FRAGMENT_OBJECTS_PER_LINK as usize);
        for n in 1_001..=2_000 {
            brings(&mut w, 100 + n % 10, made_up(n));
        }
        assert_eq!(w.live().dev.pending_objects().len(), hp_wire::consts::FRAGMENT_OBJECTS_MAX as usize);
        for e in &s[3..] {
            brings(&mut w, 8, *e);
        }
        assert!(w.live().dev.active_session(&B, &BD).is_some());
        w.end();
    }

    /// M5a §4.1: one routing ack of a setup's fragment shows that it was opened. It never goes again,
    /// even if N never writes in its session, and the session goes on.
    #[test]
    fn a_setup_that_an_own_device_has_does_not_go_again() {
        let mut w = unanswered("own-copy-acked", 152, None);
        let (own, nd) = (w.own, w.nd);
        let used = w.live().dev.active_session(&own, &nd);
        let one: Vec<u8> = w.live().store.conn().query_row("SELECT bundle_id FROM outbox WHERE kind = 1 ORDER BY out_id LIMIT 1 OFFSET 4", [], |r| r.get(0)).unwrap();
        w.live().purged = vec![one.try_into().unwrap()];
        w.commit();
        w.tick_and_step(SETUP_RESEND_MS);
        assert_eq!(w.setups_for_n().len(), 18);
        assert!(w.live().dev.own_setups_due(&nd, u64::MAX / 2).is_empty(), "nor later");
        assert!(w.live().dev.unanswered(&nd) && w.live().dev.active_session(&own, &nd) == used);
        w.end();
    }

    /// Rows go in other ways than by an ack too: an expiry, or a message that is sealed anew. That
    /// doesn't show that N has the setup, so what waits goes in a new session.
    #[test]
    fn a_setup_whose_rows_are_gone_without_an_ack_has_not_arrived() {
        for (seed, by_expiry) in [(158, false), (159, true)] {
            let mut w = unanswered("own-copy-gone", seed, None);
            let old = w.setups_for_n();
            if by_expiry {
                // purged at the end of its time: no ack
                w.live().store.conn().execute("UPDATE outbox SET created_ms = 1, expiry_ms = 2, bundle = NULL WHERE kind = 1", []).unwrap();
                let ids: Vec<Vec<u8>> = {
                    let mut st = w.live().store.conn().prepare("SELECT bundle_id FROM outbox WHERE kind = 1").unwrap();
                    st.query_map([], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
                };
                w.live().purged = ids.into_iter().map(|x| x.try_into().unwrap()).collect();
                w.commit();
            } else {
                w.live().store.conn().execute("DELETE FROM outbox WHERE kind = 1", []).unwrap();
            }
            assert!(w.setups_for_n().is_empty());
            w.tick_and_step(SETUP_RESEND_MS);
            w.one_new_setup(&old);
            assert_eq!(w.n_reads(), vec![b"first".to_vec()]);
            w.end();
        }
    }

    /// A setup that waits to be built for a device behind the own set has the tag that the device
    /// knows. Once it holds the set, the same bytes never go under the new one.
    #[test]
    fn a_setup_under_a_known_key_stays_with_it() {
        let mut w = unanswered("own-bound-tag", 160, None);
        let old = w.setups_for_n();
        w.live().store.conn().execute("UPDATE outbox SET bundle = NULL, bundle_id = NULL, tag0 = x'EEEEEEEEEEEEEEEE' WHERE kind = 1", []).unwrap();
        w.tick_and_step(SETUP_RESEND_MS);
        w.one_new_setup(&old);
        assert_eq!(w.n_reads(), vec![b"first".to_vec()]);
        w.end();
    }

    /// M5a §4.1: the same bytes never go under a second tag, on the day of the first one either. While
    /// the old bundles may still come nothing goes, and then a new session with other bytes.
    #[test]
    fn a_setup_never_goes_under_a_second_tag() {
        let mut w = unanswered("own-copy-tag", 153, Some([0xEE; 8]));
        let old = w.setups_for_n();
        w.tick_and_step(SETUP_RESEND_MS);
        assert_eq!(w.setups_for_n(), old, "the same day, another key");
        w.tick_and_step(DAY_MS);
        assert_eq!(w.setups_for_n(), old, "the next day");
        // the bundles have run out; the message waits
        w.live().store.conn().execute("DELETE FROM outbox WHERE kind = 1", []).unwrap();
        w.tick_and_step(DAY_MS);
        w.one_new_setup(&old);
        assert_eq!(w.n_reads(), vec![b"first".to_vec()]);
        w.end();
    }

    /// M1b §3.7 rule 4, M5a §4.1: a session of E that never got through, while N started a greater one
    /// that both use. What went in the first one goes again in the one in use, without another setup.
    #[test]
    fn what_waits_in_a_passed_session_goes_again_in_the_one_in_use() {
        let mut w = unanswered("own-copy-passed", 154, None);
        let (own, nd, ed) = (w.own, w.nd, w.live().dev.device_id);
        let old = w.setups_for_n();
        w.t += 60_000;
        let W { eng, rng, dev_n, tag, t, .. } = &mut w;
        let ke = dev_n.known.iter().find(|k| k.device_id == ed).cloned().unwrap();
        for e in dev_n.setup(&ke, None, *t, rng).unwrap() {
            if let SEv::Emit { envelope, .. } = e {
                *tag += 1;
                eng.live.as_mut().unwrap().dev.deliver(*tag, &envelope, *t, rng);
            }
        }
        let used = w.live().dev.active_session(&own, &nd);
        assert!(!w.live().dev.unanswered(&nd), "control: N's session is the one in use");
        w.commit();
        w.tick_and_step(SETUP_RESEND_MS);
        assert_eq!(w.setups_for_n(), [old.clone(), old].concat(), "the setup goes again on its day");
        w.live().store.conn().execute("DELETE FROM outbox WHERE kind = 1", []).unwrap();
        w.tick_and_step(DAY_MS + DAY_MS / 2);
        assert!(w.setups_for_n().is_empty(), "never again, and no new one");
        assert_eq!(w.live().dev.active_session(&own, &nd), used);
        assert_eq!(w.n_reads(), vec![b"first".to_vec()], "in the session both use");
        w.end();
    }

    /// M5a §4.1: N confirms the own set in another session than the one in use, which it hasn't
    /// answered. What goes again goes in a new session: the setup of that one went under the old key.
    #[test]
    fn what_goes_again_after_a_confirmation_brings_a_setup_when_the_session_has_no_answer() {
        let mut w = unanswered("own-rebuild", 155, Some([0xEE; 8]));
        let (nd, t, old) = (w.nd, w.t, w.setups_for_n());
        w.live().store.conn().execute("INSERT INTO own_rebuild (device_id) VALUES (?1)", [&nd[..]]).unwrap();
        let W { eng, rng, .. } = &mut w;
        eng.live.as_mut().unwrap().rebuild_own(t, rng);
        w.tick_and_step(1_000);
        let new = w.setups_for_n();
        assert!(new.len() == 19 && new.iter().all(|x| !old.contains(x)));
        assert_eq!(w.n_reads(), vec![b"first".to_vec()]);
        w.end();
    }

    /// M5a §4.1, §4.3: N is behind the own set, and a new session is due (M1b §3.7 rule 6). Its setup
    /// goes under the tag that N listens on, though what comes with it waits: N can only confirm the
    /// set in a session it has. Beside an `AksUpdate` it stays a setup, which the next set's first
    /// send leaves alone.
    #[test]
    fn a_new_sessions_setup_reaches_a_device_that_is_behind() {
        let mut w = unanswered("own-behind", 156, None);
        w.live().store.conn().execute("DELETE FROM outbox", []).unwrap();
        let (own, nd, key) = (w.own, w.nd, [0x77u8; 32]);
        let W { eng, rng, .. } = &mut w;
        let live = eng.live.as_mut().unwrap();
        let sealed = live.store.sealer().seal(rng, "own_aks_lag", "tag_key_sealed", &nd, &key).unwrap();
        live.store.conn().execute("INSERT INTO own_aks_lag (device_id, tag_key_sealed, manifest_version) VALUES (?1, ?2, 1)", params![&nd[..], sealed]).unwrap();
        for k in live.dev.known.iter_mut().filter(|k| k.device_id == nd) {
            k.spk_id += 1;
        }
        w.say(ctype::TEXT, b"second".to_vec());
        w.commit();
        let tag = |t: u64| crate::outbound::device_tag(&SecretBytes::from_array(key), &nd, t).to_vec();
        let (rows, t) = (w.for_n(), w.t);
        assert_eq!(rows.iter().filter(|r| r.0 == super::KIND_SETUP).count(), 19);
        for (kind, _, t0) in &rows {
            assert_eq!(t0.as_ref(), (*kind == super::KIND_SETUP).then_some(&tag(t)), "kind {kind}");
        }
        // an `AksUpdate` in a new session, and then a newer one's first send
        w.live().store.conn().execute("DELETE FROM outbox", []).unwrap();
        for k in w.live().dev.known.iter_mut().filter(|k| k.device_id == nd) {
            k.spk_id += 1;
        }
        for _ in 0..2 {
            let W { eng, rng, .. } = &mut w;
            let live = eng.live.as_mut().unwrap();
            let c = ContentObject { ctype: ctype::MANIFEST, sent_ms: t, parents: vec![], payload: account::load_manifest(&live.store, &own).unwrap().unwrap().0.encode().unwrap() };
            let evs = live.dev.send_identity_to(&own, &nd, &c, t, rng).unwrap();
            live.aks_update(crate::repair::AksOut { device: nd, tag_key: hp_wire::SecretKey32::from_bytes(key), first: true, link: None, evs }, t, rng);
            w.commit();
        }
        let rows = w.for_n();
        assert_eq!(rows.iter().filter(|r| r.0 == super::KIND_SETUP).count(), 19, "the setup is still there");
        assert!(rows.iter().any(|r| r.0 == super::KIND_AKS_UPDATE) && rows.iter().all(|r| r.2 == Some(tag(t))));
        w.end();
    }

    /// What B gets of a chat, step by step: the number and lengths of the envelopes each commit
    /// leaves for it, and in the end every object it reads. E writes, B's message is read there or
    /// not (`read`), and E writes again.
    fn chat(name: &str, read: bool, receipts: bool, n_session: bool) -> (Vec<Vec<i64>>, Vec<Vec<u8>>, W) {
        let mut w = W::new(name, 131);
        w.live().read_receipts = receipts;
        from_b(&mut w, &[0x51]);
        if n_session {
            let kn = w.known_n();
            w.session_then_step(&kn);
        }
        let mut objects: Vec<Vec<u8>> = w.session_then_step(&b_known()).into_iter().map(|g| g.3.encode().unwrap()).collect();
        w.live().store.conn().execute("DELETE FROM outbox", []).unwrap();
        let mut steps = Vec::new();
        let mut last = 0;
        let mut step = |w: &mut W| {
            let r = rows_for(w, B);
            steps.push(r.iter().filter(|x| x.0 > last).map(|x| x.2).collect());
            last = w.live().store.conn().query_row("SELECT max(out_id) FROM outbox", [], |r| r.get::<_, Option<i64>>(0)).unwrap().unwrap_or(last);
        };
        w.say(ctype::TEXT, b"one".to_vec());
        w.commit();
        step(&mut w);
        if read {
            mark_read(&mut w, 0x51);
        } else {
            w.commit();
        }
        step(&mut w);
        w.say(ctype::TEXT, b"two".to_vec());
        w.commit();
        step(&mut w);
        for _ in 0..3 {
            let t = w.t;
            w.eng.tick(t);
            w.eng.commit_and_release();
            step(&mut w);
        }
        let envs: Vec<Vec<u8>> = {
            let mut st = w.live().store.conn().prepare("SELECT envelope FROM outbox WHERE to_account = ?1 ORDER BY out_id").unwrap();
            st.query_map([&B[..]], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
        };
        for env in envs {
            w.tag += 1;
            let (tag, t) = (w.tag, w.t);
            for e in w.dev_b.deliver(tag, &env, t, &mut w.rng) {
                if let SEv::Msg { content, .. } = e {
                    objects.push(content);
                }
            }
        }
        (steps, objects, w)
    }

    /// orch's condition: with receipts off, a contact cannot tell whether a message was read, nor
    /// that something was kept from it. It gets the same number of envelopes, of the same lengths,
    /// after the same steps, and byte for byte the same objects (so the same parents), whether the
    /// user reads or not, and whether the own other device has a session or not.
    #[test]
    fn with_receipts_off_a_contact_gets_the_same_whether_its_message_is_read_or_not() {
        for n_session in [true, false] {
            let (s0, o0, w0) = chat("read-no", false, false, n_session);
            let (s1, o1, mut w1) = chat("read-yes", true, false, n_session);
            assert_eq!(s1, s0, "session with N: {n_session}: the envelopes after each step");
            assert_eq!(o1, o0, "session with N: {n_session}: the objects");
            assert!(o0.len() == 2 && s0[1].is_empty(), "control: two texts, and nothing at the step between");
            let read: i64 = w1.live().store.conn().query_row("SELECT count(*) FROM message WHERE read_ms IS NOT NULL", [], |r| r.get(0)).unwrap();
            assert_eq!(read, 1, "control: it was read");
            // and with receipts on it does get one more
            let (s2, o2, w2) = chat("read-on", true, true, n_session);
            assert!(!s2[1].is_empty() && o2.len() == 3, "control");
            for w in [w0, w1, w2] {
                w.end();
            }
        }
    }

    /// `MarkRead` goes by the timer each message was sent under, as a reading on an own other
    /// device does: turned on, a message, turned off, a message; and a message, turned on, a message.
    #[test]
    fn mark_read_goes_by_the_timer_a_message_was_sent_under() {
        let c = super::conv_of(&B);
        for (name, rows, now, want) in [
            ("off-again", vec![(0x61u8, 3_600u32), (0x51, 0), (0x62, 0), (0x52, 0)], None, [true, false]),
            ("on-later", vec![(0x51, 0), (0x61, 3_600), (0x52, 0)], Some(3_600), [false, true]),
            ("no-row", vec![(0x51, 0), (0x52, 0)], Some(60), [true, true]),
        ] {
            let mut w = W::new(&format!("read-timer-{name}"), 134);
            from_b(&mut w, &[0x51, 0x52]);
            let s = &w.live().store;
            // linked under a timer of an hour: it counts only where no timer's message covers one
            let base = (name == "no-row").then_some(3_600);
            s.conn().execute("UPDATE conversation SET disappearing_s = ?1, timer_base_s = ?2 WHERE conv_id = ?3", params![now, base, &c[..]]).unwrap();
            for (k, (id, secs)) in rows.iter().enumerate() {
                let (pos, sent) = (k as i64 + 1, T0 as i64 + k as i64 * 1_000);
                if *id >= 0x60 {
                    let body = ContentObject { ctype: ctype::DISAPPEARING, sent_ms: sent as u64, parents: vec![], payload: secs.to_be_bytes().to_vec() }.encode().unwrap();
                    s.conn()
                        .execute(
                            "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, delivery, graph_pos) VALUES (?1, ?2, ?3, ?4, ?5, ?5, 8, ?6, 1, 0, ?7)",
                            params![&c[..], &[*id; 8][..], &B[..], &BD[..], sent, body, pos],
                        )
                        .unwrap();
                } else {
                    s.conn().execute("UPDATE message SET graph_pos = ?1, sent_ms = ?2 WHERE message_id = ?3", params![pos, sent, &[*id; 8][..]]).unwrap();
                }
            }
            mark_read(&mut w, 0x52);
            let at = w.eng.now() as i64;
            let got = [0x51u8, 0x52].map(|id| -> (Option<i64>, Option<i64>) { w.live().store.conn().query_row("SELECT read_ms, expires_ms FROM message WHERE message_id = ?1", [&[id; 8][..]], |r| Ok((r.get(0)?, r.get(1)?))).unwrap() });
            assert_eq!(got, want.map(|e| (Some(at), e.then_some(at + 3_600_000))), "{name}");
            w.end();
        }
    }

    /// What was read while receipts were off is never reported, not after they are turned on again,
    /// and a `READ` with receipts on names only what was read since.
    #[test]
    fn what_was_read_with_receipts_off_is_never_reported() {
        let mut w = W::new("read-toggle", 132);
        from_b(&mut w, &[0x51, 0x52]);
        let kn = w.known_n();
        w.session_then_step(&kn);
        w.session_then_step(&b_known());
        w.live().store.conn().execute("UPDATE message SET graph_pos = 1 WHERE message_id = ?1", [&[0x52u8; 8][..]]).unwrap();
        w.live().read_receipts = false;
        mark_read(&mut w, 0x51);
        w.live().read_receipts = true;
        w.live().store.conn().execute("DELETE FROM outbox", []).unwrap();
        mark_read(&mut w, 0x51);
        assert!(rows_for(&mut w, B).is_empty(), "nothing new was read");
        mark_read(&mut w, 0x52);
        assert!(!rows_for(&mut w, B).is_empty(), "control");
        let reads: Vec<Vec<u8>> = w.live().dev.graphs[&B].nodes.values().filter_map(|n| ContentObject::decode(&n.content).ok()).filter(|o| o.ctype == ctype::READ).map(|o| o.payload.clone()).collect();
        assert_eq!(reads, vec![[&[1u8][..], &[0x52; 8]].concat()]);
        w.end();
    }

    /// An own device without a session gets, once there is one, what was read here since the first
    /// thing it missed, each at the time of its reading; over a restart too. Nothing if it missed
    /// nothing.
    #[test]
    fn an_own_device_without_a_session_gets_the_read_state_later() {
        let mut w = W::new("read-later", 133);
        let nd = w.nd;
        from_b(&mut w, &[0x51, 0x52, 0x53]);
        w.live().read_receipts = false;
        for (k, pos) in [(0x51u8, 1), (0x52, 2), (0x53, 3)] {
            w.live().store.conn().execute("UPDATE message SET graph_pos = ?1 WHERE message_id = ?2", params![pos, &[k; 8][..]]).unwrap();
        }
        // read before anything was missed (it came with the link)
        w.live().store.conn().execute("UPDATE message SET read_ms = 5 WHERE message_id = ?1", [&[0x51u8; 8][..]]).unwrap();
        mark_read(&mut w, 0x52);
        assert_eq!(marks(&mut w, &nd), vec![ctype::READ]);
        assert!(w.waiting(&nd).is_empty() && marks(&mut w, &BD).is_empty(), "nothing in `forward_out`, nothing for the contact");
        let first = w.eng.now();
        // the engine's clock is that of its start
        w.t += 60_000;
        let mut w = w.restart();
        w.live().read_receipts = false;
        mark_read(&mut w, 0x53);
        let second = w.eng.now();
        assert!(second > first, "control");
        let kn = w.known_n();
        w.controls.clear();
        w.session_then_step(&kn);
        link_to_n(&mut w, 6);
        assert!(reads_on_links(&mut w).is_empty() && w.controls.iter().all(|c| c.0 != ctype::READ), "N has not answered: it may have no session yet");
        n_answers(&mut w);
        assert_eq!(reads_on_links(&mut w), vec![(6, first, vec![[0x52; 8]]), (6, second, vec![[0x53; 8]])], "both, each at its time");
        w.end();
    }

    const NODE_N: [u8; 32] = [0x4E; 32];

    /// Link `id` comes up, to the node that N's presence names.
    fn link_to_n(w: &mut W, id: u64) {
        let (nd, t) = (w.nd, w.t);
        w.live().repair.link_up(id, NODE_N, t);
        w.live().repair.own_node(nd, NODE_N, t);
    }

    /// N sends E something in their session, so E knows that N has it.
    fn n_answers(w: &mut W) {
        let (t, W { eng, dev_n, rng, .. }) = (w.t, &mut *w);
        let ev = eng.ev.clone();
        let live = eng.live.as_mut().unwrap();
        let me = live.dev.device_id;
        let c = ContentObject { ctype: ctype::READ, sent_ms: t, parents: vec![], payload: [&[1u8][..], &[0x99; 8]].concat() };
        for e in dev_n.send_own_read(&B, &c, &me, t, rng).unwrap() {
            if let SEv::Emit { envelope, .. } = e {
                let tag = live.next_tag;
                live.next_tag += 1;
                let out = live.dev.deliver(tag, &envelope, t, rng);
                live.session_events(out, &ev, t);
            }
        }
        eng.commit_and_release();
    }

    /// The engine's step at `w.t`: what N reads of the `Flow` frames that the commit releases, as
    /// (link, time of the reading, ids). Nothing of it becomes a row of the outbox.
    fn reads_on_links(w: &mut W) -> Vec<(u64, u64, Vec<[u8; 8]>)> {
        let count = |w: &mut W| -> i64 { w.live().store.conn().query_row("SELECT count(*) FROM outbox", [], |r| r.get(0)).unwrap() };
        let before = count(w);
        let (t, W { eng, dev_n, rng, tag, .. }) = (w.t, &mut *w);
        let live = eng.live.as_mut().unwrap();
        live.forward_step(t, rng);
        let frames = live.sync_frames.clone();
        let flow = live.stats_flow;
        eng.commit_and_release();
        let released = eng.live.as_ref().unwrap().stats_flow - flow;
        let mut got = Vec::new();
        for (link, pt) in frames {
            let Ok(hp_wire::Frame::Flow(env)) = hp_wire::Frame::decode(hp_wire::FrameSize::M, &pt) else { panic!("a Flow frame") };
            *tag += 1;
            for e in dev_n.deliver_flow(*tag, &env[..hp_wire::consts::ENVELOPE_LEN], t, rng) {
                if let SEv::OwnRead { at_ms, ids, .. } = e {
                    got.push((link, at_ms, ids));
                }
            }
        }
        assert!(released as usize >= got.len(), "after the commit");
        assert_eq!(count(w), before, "no bundle, for whoever carries one");
        got
    }

    /// The stand-in's question (7970252755): with receipts off, whoever carries bundles for this
    /// device, the contact perhaps, sees none leave when a message is read. What was read goes over
    /// a link that is known to be to the own device, and to no other. Its mark goes once that link
    /// has stood long enough for the frames to be there; on another link all of it goes again.
    #[test]
    fn what_is_read_with_receipts_off_goes_over_a_direct_link_only() {
        let mut w = W::new("read-link", 141);
        let nd = w.nd;
        from_b(&mut w, &[0x51, 0x52, 0x53, 0x54]);
        for (k, pos) in [(0x53u8, 2), (0x54, 3)] {
            w.live().store.conn().execute("UPDATE message SET graph_pos = ?1 WHERE message_id = ?2", params![pos, &[k; 8][..]]).unwrap();
        }
        w.live().read_receipts = false;
        w.live().store.conn().execute("UPDATE message SET graph_pos = 1 WHERE message_id = ?1", [&[0x52u8; 8][..]]).unwrap();
        let kn = w.known_n();
        w.session_then_step(&kn);
        w.session_then_step(&b_known());
        let outbox = |w: &mut W| -> i64 { w.live().store.conn().query_row("SELECT count(*) FROM outbox", [], |r| r.get(0)).unwrap() };
        let rows = outbox(&mut w);
        mark_read(&mut w, 0x51);
        assert_eq!((outbox(&mut w), marks(&mut w, &nd)), (rows, vec![ctype::READ]), "a mark, and no bundle");
        assert!(reads_on_links(&mut w).is_empty(), "no link");
        let t = w.t;
        w.live().repair.link_up(5, [9; 32], t);
        assert!(reads_on_links(&mut w).is_empty(), "a link to nobody knows whom");
        // a link to N, which has not answered yet: a message now would bring its setup along
        w.t += 2 * hp_wire::consts::SETUP_RESEND.as_millis() as u64;
        link_to_n(&mut w, 6);
        assert!(reads_on_links(&mut w).is_empty() && marks(&mut w, &nd) == vec![ctype::READ]);
        n_answers(&mut w);
        let at = w.eng.now();
        assert_eq!(reads_on_links(&mut w), vec![(6, at, vec![[0x51; 8]])]);
        w.t += 1_000;
        assert!(reads_on_links(&mut w).is_empty(), "once on a link");
        mark_read(&mut w, 0x52);
        assert_eq!(reads_on_links(&mut w), vec![(6, at, vec![[0x52; 8]])], "only what is new");
        // the link goes before it has proven itself
        let proven = (hp_wire::consts::LINK_IDLE_TIMEOUT + hp_wire::consts::LINK_KEEPALIVE).as_millis() as u64;
        w.t += proven - 1;
        assert!(reads_on_links(&mut w).is_empty() && marks(&mut w, &nd) == vec![ctype::READ]);
        let t = w.t;
        w.live().repair.link_down(6, t);
        w.t += 1_000;
        assert!(reads_on_links(&mut w).is_empty());
        link_to_n(&mut w, 7);
        let again = reads_on_links(&mut w);
        assert_eq!(again.iter().map(|r| (r.0, r.2.len())).collect::<Vec<_>>(), vec![(7, 2)], "all of it, on the new link");
        // the clock is set back: the link's time starts again
        w.t -= 3_600_000;
        assert!(reads_on_links(&mut w).is_empty());
        w.t += proven - 1;
        assert!(reads_on_links(&mut w).is_empty() && marks(&mut w, &nd) == vec![ctype::READ]);
        w.t += 1;
        assert!(reads_on_links(&mut w).is_empty() && marks(&mut w, &nd).is_empty(), "it has stood long enough");
        // and once more; right when that is proven something else is read, before the commit
        mark_read(&mut w, 0x53);
        assert_eq!(reads_on_links(&mut w).iter().filter(|r| r.2.contains(&[0x53; 8])).count(), 1);
        w.t += proven;
        let t = w.t;
        w.live().forward_step(t, &mut TestRng::seeded(4));
        mark_read(&mut w, 0x54);
        assert_eq!(marks(&mut w, &nd), vec![ctype::READ], "the mark is there for it");
        assert!(reads_on_links(&mut w).iter().any(|r| r.2.contains(&[0x54; 8])));
        w.t += proven;
        assert!(reads_on_links(&mut w).is_empty() && marks(&mut w, &nd).is_empty(), "proven");
        mark_read(&mut w, 0x54);
        assert!(marks(&mut w, &nd).is_empty(), "nothing new was read");
        w.end();
    }

    fn read_ms(w: &mut W, k: u8) -> Option<i64> {
        w.live().store.conn().query_row("SELECT read_ms FROM message WHERE message_id = ?1", [&[k; 8][..]], |r| r.get(0)).unwrap()
    }

    /// The stand-in's point 3 (7970252755): the reading and what tells the others are written
    /// together. With receipts on that is the `READ`, for the contact and the own device; with
    /// receipts off the own device's mark. When that commit fails neither is there, so the next
    /// `MarkRead` does both; and right after the command, whatever stops the app, both are.
    #[test]
    fn a_reading_is_stored_together_with_what_reports_it() {
        for receipts in [true, false] {
            let mut w = W::new(&format!("read-one-{receipts}"), 143);
            let nd = w.nd;
            from_b(&mut w, &[0x51]);
            let kn = w.known_n();
            w.session_then_step(&kn);
            w.session_then_step(&b_known());
            w.live().read_receipts = receipts;
            let reported = |w: &mut W| -> bool {
                let rows = rows_for(w, B).len();
                if receipts { rows > 0 } else { rows == 0 && marks(w, &nd) == vec![ctype::READ] }
            };
            w.live().store.conn().execute("DELETE FROM outbox", []).unwrap();
            assert!(!reported(&mut w) && read_ms(&mut w, 0x51).is_none(), "control");
            let table = if receipts { "outbox" } else { "identity_due" };
            w.live().store.conn().execute_batch(&format!("CREATE TEMP TRIGGER injected BEFORE INSERT ON main.{table} BEGIN SELECT RAISE(ABORT, 'injected'); END")).unwrap();
            mark_read(&mut w, 0x51);
            assert!(!reported(&mut w) && read_ms(&mut w, 0x51).is_none(), "receipts {receipts}: a failed commit leaves it unread");
            w.live().store.conn().execute_batch("DROP TRIGGER injected").unwrap();
            w.commit();
            assert!(read_ms(&mut w, 0x51).is_none(), "receipts {receipts}: and so does the next, for its report went with that one");
            // the command alone, and then the app is gone
            let conv = crate::api::ConvId(super::conv_of(&B));
            w.eng.input(super::EngineInput::Command(1, crate::api::Command::MarkRead { conv, up_to: crate::api::MessageId([0x51; 8]) }));
            let mut w = w.restart();
            w.live().read_receipts = receipts;
            assert!(reported(&mut w) && read_ms(&mut w, 0x51).is_some(), "receipts {receipts}: both, over a stop right after it");
            w.end();
        }
    }

    /// A mark goes only when something was sent for it: when this account's key set, or this
    /// device's prekey record, cannot be read for a moment, the mark stays and is served later.
    #[test]
    fn a_mark_stays_while_what_it_stands_for_cannot_be_read() {
        for (what, table) in [(ctype::ADDRESS_KEY_SET, "address_key_set"), (ctype::PREKEY, "own_spk")] {
            let mut w = W::new(&format!("mark-empty-{what}"), 144);
            b_manifest(&w.live().store);
            w.live().id_missed.push((B, BD, what, 0));
            w.commit();
            assert_eq!(marks(&mut w, &BD), vec![what], "control");
            w.live().store.conn().execute_batch(&format!("CREATE TEMP TABLE aside AS SELECT * FROM {table}; DELETE FROM {table}")).unwrap();
            w.session_then_step(&b_known());
            assert_eq!(marks(&mut w, &BD), vec![what], "{table}: nothing was sent");
            w.live().store.conn().execute_batch(&format!("INSERT INTO {table} SELECT * FROM aside; DROP TABLE aside")).unwrap();
            let t = w.t;
            w.live().forward_step(t, &mut TestRng::seeded(5));
            assert!(!w.live().out.is_empty(), "sent now");
            w.commit();
            assert!(marks(&mut w, &BD).is_empty());
            w.end();
        }
    }

    /// Review (op kinds helper): two messages are read while N has no link, the second after the
    /// clock was set back an hour. Both are told to N, and only then does the mark go.
    #[test]
    fn what_is_read_after_the_clock_was_set_back_goes_too() {
        let mut w = W::new("read-back", 145);
        from_b(&mut w, &[0x51, 0x52]);
        w.live().store.conn().execute("UPDATE message SET graph_pos = 1 WHERE message_id = ?1", [&[0x52u8; 8][..]]).unwrap();
        w.live().read_receipts = false;
        let kn = w.known_n();
        w.session_then_step(&kn);
        n_answers(&mut w);
        mark_read(&mut w, 0x51);
        let back = w.eng.now() - 3_600_000;
        w.eng.plat.clock = std::sync::Arc::new(At(back));
        mark_read(&mut w, 0x52);
        assert!(read_ms(&mut w, 0x51) > read_ms(&mut w, 0x52) && read_ms(&mut w, 0x52).is_some(), "control: both are read here");
        link_to_n(&mut w, 6);
        let mut ids: Vec<[u8; 8]> = reads_on_links(&mut w).into_iter().flat_map(|r| r.2).collect();
        ids.sort_unstable();
        assert_eq!(ids, vec![[0x51; 8], [0x52; 8]]);
        w.end();
    }

    /// Two own devices that do not meet for weeks: there is more to tell than goes at once. It goes in
    /// parts, the earliest first, each once the last one has left this device, and the mark goes after
    /// the last. While frames wait in the link's queue nothing is proven, however long that takes.
    #[test]
    fn a_long_list_of_readings_goes_in_parts() {
        let mut w = W::new("read-many", 146);
        let (own, nd) = (w.own, w.nd);
        from_b(&mut w, &[]);
        let c = super::conv_of(&B);
        let id = |k: u64| (k + 1_000).to_be_bytes();
        w.live()
            .store
            .transaction(|tx, _| {
                for k in 0..1_200u64 {
                    // written to the store in another order than read
                    let k = (k * 7) % 1_200;
                    let body = ContentObject { ctype: ctype::TEXT, sent_ms: T0, parents: vec![], payload: b"x".to_vec() }.encode().unwrap();
                    tx.execute(
                        "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, delivery, graph_pos, read_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?5, 1, ?6, 1, 0, ?7, ?8)",
                        params![&c[..], &id(k)[..], &B[..], &BD[..], T0 as i64, body, k as i64, (T0 + k / 10) as i64],
                    )?;
                }
                Ok(())
            })
            .unwrap();
        w.live().read_receipts = false;
        w.live().id_missed.push((own, nd, ctype::READ, T0));
        w.commit();
        let kn = w.known_n();
        w.session_then_step(&kn);
        n_answers(&mut w);
        link_to_n(&mut w, 6);
        let proven = (hp_wire::consts::LINK_IDLE_TIMEOUT + hp_wire::consts::LINK_KEEPALIVE).as_millis() as u64;
        let full = |t: u64| super::Pace { tokens: 0.0, at_ms: t, queue: [vec![0u8]].into() };
        let mut told: Vec<(u64, [u8; 8])> = Vec::new();
        for want in [500, 500, 200] {
            let part: Vec<(u64, [u8; 8])> = reads_on_links(&mut w).into_iter().flat_map(|(_, at, ids)| ids.into_iter().map(move |i| (at, i))).collect();
            assert_eq!(part.len(), want);
            told.extend(part);
            // the link is slow: its frames still wait after longer than a dead link would stand
            let t = w.t;
            w.live().pace.insert(6, full(t));
            w.t += 3 * proven;
            assert!(reads_on_links(&mut w).is_empty() && marks(&mut w, &nd) == vec![ctype::READ], "after {} of them", told.len());
            w.live().pace.clear();
        }
        assert!(told.is_sorted_by_key(|x| x.0), "the earliest first");
        let mut ids: Vec<[u8; 8]> = told.iter().map(|x| x.1).collect();
        ids.sort_unstable();
        assert_eq!(ids, (0..1_200).map(id).collect::<Vec<_>>(), "each once");
        assert!(reads_on_links(&mut w).is_empty() && marks(&mut w, &nd) == vec![ctype::READ], "not proven yet");
        w.t += proven;
        assert!(reads_on_links(&mut w).is_empty() && marks(&mut w, &nd).is_empty());
        w.end();
    }

    /// A commit that fails releases no `Flow` frame, so what they said goes again.
    #[test]
    fn reads_whose_commit_failed_go_again() {
        let mut w = W::new("read-fail", 142);
        let nd = w.nd;
        from_b(&mut w, &[0x51]);
        w.live().read_receipts = false;
        let kn = w.known_n();
        w.session_then_step(&kn);
        n_answers(&mut w);
        mark_read(&mut w, 0x51);
        link_to_n(&mut w, 6);
        w.live().store.conn().execute_batch("CREATE TEMP TRIGGER injected BEFORE INSERT ON main.session BEGIN SELECT RAISE(ABORT, 'injected'); END; CREATE TEMP TRIGGER injected2 BEFORE UPDATE ON main.session BEGIN SELECT RAISE(ABORT, 'injected'); END").unwrap();
        let t = w.t;
        let mut r = TestRng::seeded(3);
        w.live().forward_step(t, &mut r);
        assert!(!w.live().sync_frames.is_empty(), "control: held for the commit");
        let flow = w.live().stats_flow;
        w.commit();
        assert_eq!(w.live().stats_flow, flow, "control: none left");
        w.live().store.conn().execute_batch("DROP TRIGGER injected; DROP TRIGGER injected2").unwrap();
        assert_eq!(reads_on_links(&mut w).len(), 1);
        assert_eq!(marks(&mut w, &nd), vec![ctype::READ]);
        w.end();
    }

    /// A message whose commit fails is stored and sent nowhere (the app is told), so it does not
    /// wait for a device either; the next one does.
    #[test]
    fn a_message_whose_commit_failed_does_not_wait() {
        let mut w = W::new("nosess-fail", 105);
        let nd = w.nd;
        w.live().store.conn().execute_batch("CREATE TEMP TRIGGER injected BEFORE INSERT ON main.forward_out BEGIN SELECT RAISE(ABORT, 'injected'); END").unwrap();
        let one = w.say(ctype::TEXT, b"one".to_vec());
        w.commit();
        assert!(w.waiting(&nd).is_empty(), "control: that commit stored nothing");
        w.live().store.conn().execute_batch("DROP TRIGGER injected").unwrap();
        let two = w.say(ctype::TEXT, b"two".to_vec());
        w.commit();
        assert_eq!(w.waiting(&nd), vec![two]);
        assert_eq!(w.waiting(&BD), vec![two]);
        let n: i64 = w.live().store.conn().query_row("SELECT count(*) FROM message WHERE message_id IN (?1, ?2)", params![&one[..], &two[..]], |r| r.get(0)).unwrap();
        assert_eq!(n, 1, "each with its message, or not at all");
        w.end();
    }
}

/// What an own other device sent, on this one (the stand-in, 7952089202): shown, edited,
/// deleted and expired here as there. E's engine receives; N writes.
#[cfg(test)]
mod own_copy_tests {
    use super::own_fixture::{linked, Own, B, BD, T0};
    use super::{conv_of, Config, Engine, Platform};
    use crate::api::{Event, MessageItem};
    use crate::power::{Clock, SimulatedPower};
    use crate::view;
    use hp_crypto::test_rng::TestRng;
    use hp_identity::Account;
    use hp_platform::NoAuth;
    use hp_session::{Device, Event as SEv};
    use hp_store::sql::params;
    use hp_store::Store;
    use hp_wire::session::{ctype, ContentObject};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::Arc;
    use tokio::sync::mpsc;

    struct At(AtomicU64);
    impl Clock for At {
        fn now_ms(&self) -> u64 {
            self.0.load(Ordering::Relaxed)
        }
    }

    struct W {
        eng: Engine,
        _rt: tokio::runtime::Runtime,
        evr: mpsc::UnboundedReceiver<Event>,
        clock: Arc<At>,
        dirs: [std::path::PathBuf; 2],
        n: Account,
        store_n: Store,
        dev_n: Device,
        rng: TestRng,
        tag: u64,
        t: u64,
    }

    /// Contact B's message in E's store: neither E nor N may change it.
    const BMSG: [u8; 8] = [0x42; 8];

    impl W {
        fn new(name: &str, seed: u64) -> W {
            let Own { dirs, vault_e, mut store_e, mut dev_e, n, store_n, dev_n, mut rng, .. } = linked(name, seed);
            let c = conv_of(&B);
            for s in [&store_e, &store_n] {
                s.conn().execute("INSERT OR IGNORE INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'B', 'b', 0)", params![&B[..]]).unwrap();
                s.conn().execute("INSERT OR IGNORE INTO conversation (conv_id, kind, peer_account_id) VALUES (?1, 1, ?2)", params![&c[..], &B[..]]).unwrap();
            }
            let body = ContentObject { ctype: ctype::TEXT, sent_ms: T0, parents: vec![], payload: b"from B".to_vec() }.encode().unwrap();
            store_e
                .conn()
                .execute(
                    "INSERT INTO message (conv_id, message_id, sender_account_id, sender_device_id, sent_ms, received_ms, content_type, body, state, delivery, graph_pos) VALUES (?1, ?2, ?3, ?4, ?5, ?5, 1, ?6, 1, 0, 0)",
                    params![&c[..], &BMSG[..], &B[..], &BD[..], T0 as i64, body],
                )
                .unwrap();
            hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
            drop((store_e, dev_e));
            let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
            let (me, _) = mpsc::unbounded_channel();
            let (ev, evr) = mpsc::unbounded_channel();
            let mut cfg = Config::new(dirs[0].clone());
            cfg.discovery = false;
            let clock = Arc::new(At(AtomicU64::new(T0 + 10)));
            let plat = Platform {
                vault: Box::new(vault_e),
                auth: Box::new(NoAuth),
                power: Arc::new(SimulatedPower::full()),
                lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
                clock: clock.clone(),
                rng: Box::new(TestRng::seeded(8)),
                net: Arc::new(crate::preview::OsNet),
                internet: Arc::new(hp_net::node::ProductionNet),
            };
            let mut eng = Engine::new(cfg, plat, rt.handle().clone(), me, ev);
            eng.open_existing().unwrap();
            eng.refresh_contacts();
            W { eng, _rt: rt, evr, clock, dirs, n, store_n, dev_n, rng, tag: 5_000, t: T0 + 1_000 }
        }

        fn at(&mut self, t: u64) {
            self.t = t;
            self.clock.0.store(t, Ordering::Relaxed);
        }

        /// N writes; it is in N's store as N's engine leaves it. Its id and envelopes for E.
        fn n_writes(&mut self, ct: u8, payload: Vec<u8>) -> ([u8; 8], Vec<[u8; 408]>) {
            let t = self.t + 1_000;
            self.at(t);
            let parents = self.dev_n.graphs.get(&B).map(|g| g.parents_for_new()).unwrap_or_default();
            let c = ContentObject { ctype: ct, sent_ms: t, parents, payload };
            let evs = self.dev_n.send_content(&B, &c, t, &mut self.rng).unwrap();
            let own = self.n.account_id;
            let id = evs.iter().find_map(|e| if let SEv::Msg { id, .. } = e { Some(*id) } else { None }).unwrap();
            let content = c.encode().unwrap();
            hp_session::store::commit_rows(&mut self.store_n, &mut self.dev_n, &[], t, &mut self.rng, |tx| {
                view::arrive(tx, &view::Arrival { conv: conv_of(&B), id, sender: own, own_account: own, content: &content, graph_pos: 0, now_ms: t, read_receipts: true }).map(|_| ())
            })
            .unwrap();
            (id, evs.iter().filter_map(|e| if let SEv::Emit { envelope, to } = e { to.is_none_or(|t| t.account == own).then_some(*envelope) } else { None }).collect())
        }

        /// E's engine takes them, as from the router, and commits.
        fn e_gets(&mut self, envs: &[[u8; 408]]) {
            let t = self.t;
            let live = self.eng.live.as_mut().unwrap();
            for e in envs {
                self.tag += 1;
                let evs = live.dev.deliver(self.tag, e, t, &mut self.rng);
                live.dirty = true;
                live.pending_session(evs, t);
            }
            self.eng.commit_and_release();
        }

        fn say(&mut self, ct: u8, payload: Vec<u8>) -> [u8; 8] {
            let (id, envs) = self.n_writes(ct, payload);
            assert!(!envs.is_empty(), "control: N has a session with E");
            self.e_gets(&envs);
            id
        }

        fn events(&mut self) -> Vec<Event> {
            let mut v = Vec::new();
            while let Ok(e) = self.evr.try_recv() {
                v.push(e);
            }
            v
        }

        /// The item the app was last told of for message `id`.
        fn told(&mut self, id: &[u8; 8]) -> Option<MessageItem> {
            self.events().into_iter().rev().find_map(|e| if let Event::MessageChanged { item, .. } = e { (item.id.0 == *id).then_some(item) } else { None })
        }

        fn item(&self, id: &[u8; 8]) -> MessageItem {
            let s = &self.eng.live.as_ref().unwrap().store;
            view::item(s.conn(), &conv_of(&B), id, &self.n.account_id).unwrap().expect("shown")
        }

        fn found(&self, t: &str) -> (Vec<String>, Vec<String>) {
            (view::found_in(self.eng.live.as_ref().unwrap().store.conn(), t), view::found_in(self.store_n.conn(), t))
        }

        fn end(self) {
            let W { eng, dirs, store_n, .. } = self;
            drop((eng, store_n));
            for d in dirs {
                let _ = std::fs::remove_dir_all(d);
            }
        }
    }

    fn on(id: &[u8; 8], rest: &[u8]) -> Vec<u8> {
        [&id[..], rest].concat()
    }

    /// Each content type once, from the own device N: the app on E is told, and shows what N
    /// shows. No receipt goes out for an own message, and nothing is forwarded.
    #[test]
    fn each_kind_of_own_message_is_shown_on_the_other_device() {
        let mut w = W::new("own-kinds", 121);
        w.events();
        let text = w.say(ctype::TEXT, b"hello".to_vec());
        let i = w.told(&text).expect("a text is announced");
        assert!(i.from_me && i.text == "hello" && !i.edited && !i.deleted);
        assert_eq!(i.state, Some(crate::api::Delivery::Carried), "it has left the device that wrote it");
        // longer than one envelope: by a pointer and chunks, as a message forwarded to a chat is
        let long = "x".repeat(3_000);
        let fwd = w.say(ctype::TEXT, long.clone().into_bytes());
        assert_eq!(w.told(&fwd).expect("a long text").text, long);
        let reply = w.say(ctype::REPLY, [&text[..], &[5], b"hello", b"and you"].concat());
        let i = w.told(&reply).expect("a reply");
        assert_eq!((i.text.as_str(), i.reply_to.map(|r| r.0 .0)), ("and you", Some(text)));
        let p = crate::api::Preview { url: "https://example.org/".into(), title: "T".into(), description: "D".into() };
        let prev = w.say(ctype::TEXT_PREVIEW, view::preview_payload("look", &p).unwrap());
        let i = w.told(&prev).expect("a preview");
        assert_eq!((i.text.as_str(), i.preview), ("look", Some(p)));
        w.say(ctype::REACTION, on(&BMSG, &[1, 1, b'+']));
        assert_eq!(w.told(&BMSG).expect("a reaction to B's message").reactions, vec![("+".to_string(), 1, true)]);
        w.say(ctype::EDIT, on(&text, b"hello, edited"));
        let i = w.told(&text).expect("an edit");
        assert!(i.text == "hello, edited" && i.edited);
        w.say(ctype::DELETE, reply.to_vec());
        assert!(w.told(&reply).expect("a delete").deleted);
        w.say(ctype::DISAPPEARING, 3_600u32.to_be_bytes().to_vec());
        let s: i64 = w.eng.live.as_ref().unwrap().store.conn().query_row("SELECT disappearing_s FROM conversation WHERE conv_id = ?1", [&conv_of(&B)[..]], |r| r.get(0)).unwrap();
        assert_eq!(s, 3_600, "the timer");
        let timed = w.say(ctype::TEXT, b"timed".to_vec());
        assert_eq!(w.told(&timed).expect("a timed text").expires_ms, Some(w.t + 3_600_000), "as on the device that sent it");

        let live = w.eng.live.as_ref().unwrap();
        assert!(live.receipts.is_empty(), "no receipt for an own message");
        for t in ["forward_out", "forward_offer", "outbox"] {
            let n: i64 = live.store.conn().query_row(&format!("SELECT count(*) FROM {t}"), [], |r| r.get(0)).unwrap();
            assert_eq!(n, 0, "{t}");
        }
        // the order on E is the order they were written in
        let pos: Vec<Vec<u8>> = {
            let mut st = live.store.conn().prepare("SELECT message_id FROM message WHERE conv_id = ?1 AND message_id != ?2 ORDER BY graph_pos").unwrap();
            st.query_map(params![&conv_of(&B)[..], &BMSG[..]], |r| r.get(0)).unwrap().map(|x| x.unwrap()).collect()
        };
        assert_eq!((pos.first(), pos.last()), (Some(&text.to_vec()), Some(&timed.to_vec())));
        // and also when they come the other way round
        let three: Vec<([u8; 8], Vec<[u8; 408]>)> = (0..3).map(|k| w.n_writes(ctype::TEXT, vec![b'a' + k])).collect();
        for (_, e) in three.iter().rev() {
            w.e_gets(e);
        }
        let s = &w.eng.live.as_ref().unwrap().store;
        let at: Vec<i64> = std::iter::once(&timed).chain(three.iter().map(|x| &x.0)).map(|i| s.conn().query_row("SELECT graph_pos FROM message WHERE message_id = ?1", [&i[..]], |r| r.get(0)).unwrap()).collect();
        assert!(at.is_sorted_by(|a, b| a < b), "{at:?}");
        w.end();
    }

    /// N reads B's message with receipts off: it is read on E too, at that time, so a disappearing
    /// one goes from E when it goes from N, and E never reports it to B, receipts on or not. Not
    /// from a device that has left the manifest.
    #[test]
    fn what_n_read_is_read_on_e_and_never_reported() {
        let mut w = W::new("own-reads", 126);
        w.eng.live.as_ref().unwrap().store.conn().execute("UPDATE conversation SET disappearing_s = 3600, timer_base_s = 3600", []).unwrap();
        w.eng.live.as_mut().unwrap().read_receipts = false;
        let at = w.t + 1_000;
        let c = ContentObject { ctype: ctype::READ, sent_ms: at, parents: vec![], payload: [&[1u8][..], &BMSG].concat() };
        let ed = w.eng.live.as_ref().unwrap().dev.device_id;
        let evs = w.dev_n.send_own_read(&B, &c, &ed, at, &mut w.rng).unwrap();
        let envs: Vec<[u8; 408]> = evs.iter().filter_map(|e| if let SEv::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect();
        w.at(at + 5_000);
        w.events();
        w.e_gets(&envs);
        assert_eq!(w.told(&BMSG).expect("the app is told").expires_ms, Some(at + 3_600_000), "from the reading on N");
        // the same once more, as N sends it again on its next link: nothing changes, nobody is told
        let state = |w: &W| -> (Option<i64>, Option<i64>, i64) {
            w.eng.live.as_ref().unwrap().store.conn().query_row("SELECT read_ms, expires_ms, (SELECT count(*) FROM pending_receipt) FROM message WHERE message_id = ?1", [&BMSG[..]], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).unwrap()
        };
        let once = state(&w);
        assert_eq!(once, (Some(at as i64), Some(at as i64 + 3_600_000), 0));
        let evs = w.dev_n.send_own_read(&B, &c, &ed, at + 6_000, &mut w.rng).unwrap();
        let envs: Vec<[u8; 408]> = evs.iter().filter_map(|e| if let SEv::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect();
        w.at(at + 7_000);
        w.e_gets(&envs);
        assert_eq!(state(&w), once);
        let told = w.events();
        assert!(!told.iter().any(|e| matches!(e, Event::MessageChanged { .. })), "{told:?}");
        let nodes = w.eng.live.as_ref().unwrap().dev.graphs.get(&B).map_or(0, |g| g.nodes.values().filter(|n| ContentObject::decode(&n.content).is_ok_and(|o| o.ctype == ctype::READ)).count());
        assert_eq!(nodes, 0, "no parent of a later message");
        // E's user opens the chat, with receipts on by now
        w.eng.live.as_mut().unwrap().read_receipts = true;
        w.eng.input(super::EngineInput::Command(1, crate::api::Command::MarkRead { conv: crate::api::ConvId(conv_of(&B)), up_to: crate::api::MessageId(BMSG) }));
        w.eng.commit_and_release();
        let rows: i64 = w.eng.live.as_ref().unwrap().store.conn().query_row("SELECT (SELECT count(*) FROM outbox) + (SELECT count(*) FROM forward_out)", [], |r| r.get(0)).unwrap();
        assert_eq!(rows, 0, "reported");
        w.at(at + 3_600_000);
        w.eng.live.as_mut().unwrap().dirty = true;
        w.eng.commit_and_release();
        assert!(w.found("from B").0.is_empty(), "gone from E when it goes from N");
        w.end();
    }

    /// What N read comes in a commit that fails. N does not say it again on this link, so the next
    /// commit writes it.
    #[test]
    fn what_n_read_is_not_lost_with_a_failed_commit() {
        let mut w = W::new("own-reads-fail", 128);
        let ed = w.eng.live.as_ref().unwrap().dev.device_id;
        let at = w.t + 1_000;
        let c = ContentObject { ctype: ctype::READ, sent_ms: at, parents: vec![], payload: [&[1u8][..], &BMSG].concat() };
        let evs = w.dev_n.send_own_read(&B, &c, &ed, at, &mut w.rng).unwrap();
        let envs: Vec<[u8; 408]> = evs.iter().filter_map(|e| if let SEv::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect();
        w.at(at + 5_000);
        let read = |w: &W| -> Option<i64> { w.eng.live.as_ref().unwrap().store.conn().query_row("SELECT read_ms FROM message WHERE message_id = ?1", [&BMSG[..]], |r| r.get(0)).unwrap() };
        w.eng.live.as_ref().unwrap().store.conn().execute_batch("CREATE TEMP TRIGGER injected BEFORE UPDATE OF read_ms ON main.message BEGIN SELECT RAISE(ABORT, 'injected'); END").unwrap();
        w.e_gets(&envs);
        assert_eq!(read(&w), None, "control");
        w.eng.live.as_ref().unwrap().store.conn().execute_batch("DROP TRIGGER injected").unwrap();
        w.eng.live.as_mut().unwrap().dirty = true;
        w.eng.commit_and_release();
        assert_eq!(read(&w), Some(at as i64));
        w.end();
    }

    /// An own device can change what the account wrote, on any of its devices, and nothing else.
    #[test]
    fn an_own_device_cannot_change_a_contacts_message() {
        let mut w = W::new("own-refuse", 122);
        w.say(ctype::EDIT, on(&BMSG, b"put in B's mouth"));
        w.say(ctype::DELETE, BMSG.to_vec());
        let i = w.item(&BMSG);
        assert!(i.text == "from B" && !i.edited && !i.deleted && !i.from_me, "{i:?}");
        assert!(w.found("put in B").0.is_empty(), "and the refused text is not kept");
        // one that E wrote itself: N may delete it
        let t = w.t + 1_000;
        w.at(t);
        let W { eng, rng, .. } = &mut w;
        let mine = eng.live.as_mut().unwrap().send_obj(&B, ctype::TEXT, b"E wrote this".to_vec(), t, rng).unwrap();
        eng.commit_and_release();
        w.say(ctype::DELETE, mine.to_vec());
        assert!(w.item(&mine).deleted);
        assert!(w.found("E wrote this").0.iter().all(|f| f.starts_with("outbox")), "{:?}", w.found("E wrote this").0);
        w.end();
    }

    /// Deleted for everyone, or expired: the text is on neither device, whichever order the
    /// messages came in.
    #[test]
    fn no_text_stays_on_either_device_after_a_delete_or_an_expiry() {
        let mut w = W::new("own-gone", 123);
        let a = w.say(ctype::TEXT, b"secret one".to_vec());
        w.say(ctype::EDIT, on(&a, b"secret two"));
        assert!(!w.found("secret two").0.is_empty() && !w.found("secret two").1.is_empty(), "control");
        w.say(ctype::DELETE, a.to_vec());
        for t in ["secret one", "secret two"] {
            assert_eq!(w.found(t), (vec![], vec![]), "{t}, deleted");
        }
        // the delete comes before its message
        let (b, text) = w.n_writes(ctype::TEXT, b"secret three".to_vec());
        let (_, del) = w.n_writes(ctype::DELETE, b.to_vec());
        w.e_gets(&del);
        w.e_gets(&text);
        assert_eq!(w.found("secret three"), (vec![], vec![]), "deleted before it came");
        // a timed message, and one that comes before the timer it was sent under
        let timer = 3_600u32.to_be_bytes().to_vec();
        let (_, set) = w.n_writes(ctype::DISAPPEARING, timer);
        let (_, early) = w.n_writes(ctype::TEXT, b"secret four".to_vec());
        w.e_gets(&early);
        w.e_gets(&set);
        w.say(ctype::TEXT, b"secret five".to_vec());
        assert!(!w.found("secret four").0.is_empty() && !w.found("secret five").0.is_empty(), "control: not yet");
        let end = w.t + 3_600_000;
        w.at(end);
        w.eng.live.as_mut().unwrap().dirty = true;
        w.eng.commit_and_release();
        w.store_n.transaction(|tx, _| view::expire(tx, end).map(|_| ())).unwrap();
        for t in ["secret four", "secret five"] {
            assert_eq!(w.found(t), (vec![], vec![]), "{t}, expired");
        }
        // nor in memory
        let g = &w.eng.live.as_ref().unwrap().dev.graphs[&B];
        assert!(!g.nodes.values().any(|n| n.content.windows(6).any(|x| x == b"secret")), "in the graph");
        w.end();
    }

    /// E lacks a message that N wrote and has N's edit of it, shown in its place. What E's user does
    /// with what is shown names the message itself, which is what the other devices have: a reaction,
    /// a reply, an edit, and a delete, which is a delete for everyone of the message.
    #[test]
    fn a_command_on_an_edit_in_a_messages_place_names_the_message() {
        let mut w = W::new("own-stand", 125);
        let (missing, _) = w.n_writes(ctype::TEXT, b"never got here".to_vec());
        let shown = w.say(ctype::EDIT, on(&missing, b"edited"));
        assert_eq!(w.item(&shown).text, "edited", "control: shown in its place");
        w.events();
        let conv = crate::api::ConvId(conv_of(&B));
        let target = crate::api::MessageId(shown);
        let before = w.eng.live.as_ref().unwrap().dev.graphs[&B].nodes.len();
        let cmds = vec![
            crate::api::Command::React { conv, target, emoji: "+".into(), add: true },
            crate::api::Command::SendText { conv, text: "a reply".into(), reply_to: Some(target), preview: None },
            crate::api::Command::Edit { conv, target, text: "edited on E".into() },
        ];
        let sent = |w: &W| -> Vec<(u8, Vec<u8>)> {
            let me = w.eng.live.as_ref().unwrap().dev.device_id;
            let mut v: Vec<(u64, u8, Vec<u8>)> = w.eng.live.as_ref().unwrap().dev.graphs[&B].nodes.values().filter(|n| n.sender_device == me).map(|n| { let o = ContentObject::decode(&n.content).unwrap(); (o.sent_ms, o.ctype, o.payload.clone()) }).collect();
            v.sort();
            v.into_iter().map(|(_, c, p)| (c, p)).collect()
        };
        for (k, c) in cmds.into_iter().enumerate() {
            let t = w.t + 1_000;
            w.at(t);
            w.eng.input(super::EngineInput::Command(k as u64 + 1, c));
            w.eng.commit_and_release();
        }
        let v = sent(&w);
        assert_eq!(v.iter().map(|x| x.0).collect::<Vec<_>>(), vec![ctype::REACTION, ctype::REPLY, ctype::EDIT]);
        assert!(v.iter().all(|x| x.1[..8] == missing), "each names the message");
        assert_eq!(w.eng.live.as_ref().unwrap().dev.graphs[&B].nodes.len(), before + 3);
        // E's own edit is shown there now, with the reaction
        let s = &w.eng.live.as_ref().unwrap().store;
        let now: Vec<u8> = s.conn().query_row("SELECT message_id FROM message WHERE stand_in_for = ?1", [&missing[..]], |r| r.get(0)).unwrap();
        let now: [u8; 8] = now.try_into().unwrap();
        let i = w.item(&now);
        assert_eq!((i.text.as_str(), i.reactions), ("edited on E", vec![("+".to_string(), 1, true)]));
        assert!(w.events().iter().any(|e| matches!(e, Event::MessageChanged { item, .. } if item.id.0 == shown && !item.reactions.is_empty())), "the app is told of the reaction");
        // the delete
        let t = w.t + 1_000;
        w.at(t);
        w.eng.input(super::EngineInput::Command(9, crate::api::Command::Delete { conv, target: crate::api::MessageId(now) }));
        w.eng.commit_and_release();
        assert_eq!(sent(&w).last().unwrap(), &(ctype::DELETE, missing.to_vec()));
        let left: i64 = w.eng.live.as_ref().unwrap().store.conn().query_row("SELECT count(*) FROM message WHERE stand_in_for IS NOT NULL", [], |r| r.get(0)).unwrap();
        assert_eq!(left, 0, "nothing is shown there any more");
        for t in ["edited on E", "never got here"] {
            let f: Vec<String> = w.found(t).0.into_iter().filter(|f| !f.starts_with("outbox")).collect();
            assert!(f.is_empty(), "{t}: {f:?}");
        }
        w.end();
    }

    /// A device that is no longer in the own manifest changes nothing here, though its session
    /// may still exist for a moment.
    #[test]
    fn a_device_that_left_the_manifest_is_not_shown() {
        let mut w = W::new("own-left", 124);
        let a = w.say(ctype::TEXT, b"while listed".to_vec());
        w.events();
        let own = w.n.account_id;
        let s = &w.eng.live.as_ref().unwrap().store;
        let (mut m, _) = hp_identity::account::load_manifest(s, &own).unwrap().unwrap();
        let nd = w.n.device.device_id;
        m.devices.retain(|d| d.device_id != nd);
        s.conn().execute("UPDATE manifest SET bytes = ?1 WHERE account_id = ?2", params![m.encode().unwrap(), &own[..]]).unwrap();
        w.say(ctype::DELETE, a.to_vec());
        w.say(ctype::TEXT, b"after it left".to_vec());
        let c = ContentObject { ctype: ctype::READ, sent_ms: w.t, parents: vec![], payload: [&[1u8][..], &BMSG].concat() };
        let ed = w.eng.live.as_ref().unwrap().dev.device_id;
        let evs = w.dev_n.send_own_read(&B, &c, &ed, w.t, &mut w.rng).unwrap();
        let envs: Vec<[u8; 408]> = evs.iter().filter_map(|e| if let SEv::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect();
        w.e_gets(&envs);
        let read: Option<i64> = w.eng.live.as_ref().unwrap().store.conn().query_row("SELECT read_ms FROM message WHERE message_id = ?1", [&BMSG[..]], |r| r.get(0)).unwrap();
        assert_eq!(read, None);
        assert_eq!(w.item(&a).text, "while listed");
        let told = w.events();
        assert!(!told.iter().any(|e| matches!(e, Event::MessageChanged { .. })), "{told:?}");
        w.end();
    }
}

/// M5a §5.3: the 72 h of an own bundle, from its first hand-over to a stranger, over a restart.
#[cfg(test)]
mod given_tests {
    use super::own_fixture::{linked, Own, B, T0};
    use super::{params, Config, Engine, OwnRow, Platform, RIn, ROut, RelayOp, Store};
    use crate::power::{Clock, SimulatedPower};
    use hp_crypto::test_rng::TestRng;
    use hp_platform::{KeyVault, NoAuth};
    use hp_route::{RouteParams, Router, TagSource};
    use hp_wire::consts::POSTAGE_BITS_MSG;
    use hp_wire::{Bundle, BundleFields, BundleKind, FrameSize, Payload};
    use std::sync::Arc;
    use tokio::sync::mpsc;

    const HOUR: u64 = 3_600_000;

    struct At(u64);
    impl Clock for At {
        fn now_ms(&self) -> u64 {
            self.0
        }
    }

    /// E's engine on its stored state at `now`, without links, the first commit done.
    fn start(dir: &std::path::Path, vault: Box<dyn KeyVault + Send>, now: u64) -> (Engine, tokio::runtime::Runtime) {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (me, _) = mpsc::unbounded_channel();
        let (ev, _) = mpsc::unbounded_channel();
        let mut cfg = Config::new(dir.to_path_buf());
        cfg.discovery = false;
        let plat = Platform {
            vault,
            auth: Box::new(NoAuth),
            power: Arc::new(SimulatedPower::full()),
            lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
            clock: Arc::new(At(now)),
            rng: Box::new(TestRng::seeded(7)),
            net: Arc::new(crate::preview::OsNet),
            internet: Arc::new(hp_net::node::ProductionNet),
        };
        let mut e = Engine::new(cfg, plat, rt.handle().clone(), me, ev);
        e.open_existing().unwrap();
        // as `after_account` does, without its links
        e.live.as_mut().unwrap().dirty = true;
        e.commit_and_release();
        (e, rt)
    }

    /// M5a §5.6: what a stop right after a block left in the bucket of an owner no longer served is
    /// gone after the next start, before it could reach the router.
    #[test]
    fn a_start_deletes_the_bucket_of_an_owner_that_is_no_longer_served() {
        let Own { dirs, vault_e, mut store_e, dev_e, .. } = linked("ownerless", 96);
        let r = store_e.relay();
        let b = r.ensure_bucket(hp_store::BucketKind::Mailbox, &[0x77; 32], 1 << 20).unwrap();
        r.put(b, &[7; 16], 0, T0, T0 + 86_400_000, &[7; 100], hp_store::PutPolicy::Reject).unwrap();
        hp_session::store::commit_rows(&mut store_e, &mut { dev_e }, &[], T0, &mut TestRng::seeded(9), |_| Ok(())).unwrap();
        drop(store_e);
        let (mut eng, rt) = start(&dirs[0], Box::new(vault_e), T0 + 1);
        let relay = eng.live.as_mut().unwrap().store.relay();
        assert!(relay.items(hp_store::BucketKind::Mailbox).unwrap().is_empty());
        assert_eq!(relay.kind_used(hp_store::BucketKind::Mailbox).unwrap(), 0);
        drop((eng, rt));
        for d in dirs {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// Link 7 from E's router to a stranger's, for `secs`: how many bundles the stranger got.
    fn meet(eng: &mut Engine, now: u64, secs: u64) -> usize {
        let mut rng = TestRng::seeded(8);
        let mut s = Router::new(RouteParams::production(), now);
        s.step(RIn::SetSources { own: TagSource { tag_key: hp_crypto::SecretBytes::from_array([0x51; 32]), device_id: [0x52; 16] }, duties: vec![] }, now, &mut rng);
        let up = || RIn::LinkUp { link: 7, frame: FrameSize::M, link_secret: [7; 32], uplink: false, metered: false };
        s.step(up(), now, &mut rng);
        eng.live.as_mut().unwrap().router.step(up(), now, &mut rng);
        let mut got = 0;
        for k in 0..secs {
            let now = now + k * 1_000;
            s.step(RIn::Tick, now, &mut rng);
            let live = eng.live.as_mut().unwrap();
            let outs = live.router.step(RIn::Tick, now, &mut rng);
            live.handle_router(outs, now, &mut rng);
            for _ in 0..4 {
                let live = eng.live.as_mut().unwrap();
                live.pull_links(&[7].into(), now, &mut rng);
                let frames = live.frames.clone();
                eng.store_and_flush(now);
                let live = eng.live.as_mut().unwrap();
                for (_, plaintext) in frames {
                    let before = s.stores().held.len();
                    s.step(RIn::Frame { link: 7, plaintext }, now, &mut rng);
                    got += s.stores().held.len() - before;
                }
                for o in s.step(RIn::Pull { link: 7, max_frames: 64 }, now, &mut rng) {
                    if let ROut::Frame { plaintext, .. } = o {
                        let outs = live.router.step(RIn::Frame { link: 7, plaintext }, now, &mut rng);
                        live.handle_router(outs, now, &mut rng);
                    }
                }
            }
        }
        got
    }

    /// What `relay.db` has of an own bundle.
    fn kept(eng: &mut Engine, id: &[u8; 16]) -> Option<OwnRow> {
        eng.live.as_mut().unwrap().store.relay().own_rows().unwrap().into_iter().find(|r| r.item_id == *id)
    }

    /// Own bundles in the outbox, each with a header of so many days.
    fn queue(store: &mut Store, days: &[u32]) -> Vec<[u8; 16]> {
        days.iter()
            .enumerate()
            .map(|(k, days)| {
                let k = k as u8 + 1;
                let mut b = Bundle::new(
                    BundleKind::Msg,
                    BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: (T0 / 60_000) as u32 + days * 24 * 60, postage_nonce: [0; 8], tags: [[k; 8]; 5], payload: Payload::Sealed(Box::new([k; 408])) },
                )
                .unwrap();
                b.set_postage_nonce(hp_crypto::postage_mint(b.bundle_id(), POSTAGE_BITS_MSG).unwrap());
                store
                    .transaction(|tx, _| {
                        Ok(tx.execute(
                            "INSERT INTO outbox (envelope, to_account, created_ms, bundle, bundle_id, expiry_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                            params![vec![k; 408], &B[..], T0 as i64, b.encode().to_vec(), &b.bundle_id()[..], i64::from(b.expiry()) * 60_000],
                        )?)
                    })
                    .unwrap();
                *b.bundle_id()
            })
            .collect()
    }

    #[test]
    fn the_72_h_of_an_own_bundle_go_on_after_a_restart() {
        let o = linked("given-72h", 91);
        let Own { dirs, vault_e, mut store_e, dev_e, .. } = o;
        let mut rng = TestRng::seeded(9);
        // two built rows: a header of 30 days, and one that ends 72 h after its build
        let ids = queue(&mut store_e, &[30, 3]);
        hp_session::store::commit_rows(&mut store_e, &mut { dev_e }, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop(store_e);

        let first = T0 + 10 * HOUR;
        let (mut eng, rt) = start(&dirs[0], Box::new(vault_e), first);
        assert_eq!(kept(&mut eng, &ids[0]), None, "not given yet");
        assert!(meet(&mut eng, first, 40) >= 2);
        let row = kept(&mut eng, &ids[0]).unwrap();
        assert!((first..first + 40_000).contains(&row.given_ms), "{row:?}");
        assert!(row.copies < 8, "{row:?}");
        assert!(kept(&mut eng, &ids[1]).is_some());
        // a row whose bundle left the outbox (the power went before the relay commit)
        let gone = OwnRow { item_id: [0xEE; 16], ..row };
        eng.live.as_mut().unwrap().store.relay().apply(&[RelayOp::PutOwn(gone)]).unwrap();
        let Engine { plat, .. } = eng;
        drop(rt);

        // a restart does not begin them again, nor give the copies back
        let (mut eng, rt) = start(&dirs[0], plat.vault, first + 71 * HOUR);
        assert!(eng.live.as_ref().unwrap().router.holds(&ids[0]));
        assert_eq!(kept(&mut eng, &gone.item_id), None);
        assert_eq!(eng.live.as_ref().unwrap().router.stores().held[&ids[0]].copies, row.copies);
        meet(&mut eng, first + 71 * HOUR, 40);
        assert_eq!(kept(&mut eng, &ids[0]).unwrap().given_ms, row.given_ms, "nor does a second hand-over");
        let Engine { plat, .. } = eng;
        drop(rt);
        let (mut eng, rt) = start(&dirs[0], plat.vault, first + 73 * HOUR);
        let r = &eng.live.as_ref().unwrap().router;
        assert!(!r.holds(&ids[0]) && r.keeps_for_recipient(&ids[0]));
        assert_eq!(meet(&mut eng, first + 73 * HOUR, 40), 0);
        drop((eng, rt));
        for d in dirs {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// M5a §5.3: what nobody has seen by the next day is built again before a link comes up, with
    /// that day's tags, expiry and postage, in the same row; what a frame has shown stays as it is,
    /// also over a restart. A row that is addressed by a stored tag, and today's, stay too.
    #[test]
    fn a_bundle_that_nobody_has_seen_is_built_again_the_next_day() {
        let o = linked("late-build", 94);
        let Own { dirs, vault_e, mut store_e, dev_e, .. } = o;
        let mut rng = TestRng::seeded(9);
        let ids = queue(&mut store_e, &[30, 30, 3]);
        // the second row has a stored tag; the third a shorter lifetime than the usual
        let end = (T0 + 60 * HOUR) as i64;
        store_e.conn().execute("UPDATE outbox SET expiry_ms = ?1 WHERE bundle_id = ?2", params![end, &ids[2][..]]).unwrap();
        store_e.conn().execute("UPDATE outbox SET tag0 = zeroblob(8) WHERE bundle_id = ?1", [&ids[1][..]]).unwrap();
        hp_session::store::commit_rows(&mut store_e, &mut { dev_e }, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop(store_e);
        type R = (Option<Vec<u8>>, i64, i64, Vec<u8>);
        let rows = |eng: &Engine| -> Vec<R> {
            let c = eng.live.as_ref().unwrap().store.conn();
            let mut st = c.prepare("SELECT bundle_id, created_ms, expiry_ms, envelope FROM outbox ORDER BY out_id").unwrap();
            st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))).unwrap().map(|x| x.unwrap()).collect()
        };
        let up = |eng: &mut Engine, id: u64, now: u64| eng.link(hp_link::LinkEvent::Up { id, peer: [9; 32], link_secret: [id as u8; 32], rtt_ms: 1, metered: false, kind: hp_link::LinkKind::Lan, dialed: true }, now);

        // the same day: nothing is built again
        let (mut eng, rt) = start(&dirs[0], Box::new(vault_e), T0 + 1);
        let before = rows(&eng);
        up(&mut eng, 5, T0 + 1);
        assert_eq!(rows(&eng), before);
        // the second day, on another link: neither end has sent a summary yet
        let now = T0 + 2 * 24 * HOUR;
        up(&mut eng, 6, now);
        let after = rows(&eng);
        assert_eq!((after[0].0.is_none(), after[1].0.is_none(), after[2].0.is_none()), (true, false, true), "to be built, and the tag's row stays");
        assert_eq!((after[0].1, after[0].2), (now as i64, 0), "the usual lifetime, from today");
        assert_eq!((after[2].1, after[2].2), (now as i64, end), "its own end stays");
        assert!(after.iter().zip(&before).all(|(a, b)| a.3 == b.3), "the same envelopes");
        let r = &eng.live.as_ref().unwrap().router;
        assert!(!r.holds(&ids[0]) && r.holds(&ids[1]) && !r.holds(&ids[2]));
        let Engine { plat, .. } = eng;
        drop(rt);
        for d in &dirs {
            let _ = std::fs::remove_dir_all(d);
        }
        drop(plat);

        // the same, but a stranger has been shown the first ones on the day they were made
        let o = linked("late-shown", 95);
        let Own { dirs, vault_e, mut store_e, dev_e, .. } = o;
        let ids = queue(&mut store_e, &[30, 30]);
        hp_session::store::commit_rows(&mut store_e, &mut { dev_e }, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop(store_e);
        let (mut eng, rt) = start(&dirs[0], Box::new(vault_e), T0 + 1);
        meet(&mut eng, T0 + 1, 40);
        assert!(ids.iter().all(|id| kept(&mut eng, id).is_some()), "written");
        let Engine { plat, .. } = eng;
        drop(rt);
        let (mut eng, rt) = start(&dirs[0], plat.vault, now);
        let before = rows(&eng);
        up(&mut eng, 6, now);
        assert_eq!(rows(&eng), before, "as they are");
        drop((eng, rt));
        for d in dirs {
            let _ = std::fs::remove_dir_all(d);
        }
    }

    /// M5a §5.3: a hand-over is in `relay.db` before its frame leaves; if it cannot be written the
    /// frames wait, no more are taken from the router, and they leave with the next commit. So does the
    /// first frame that only shows the bundle ("Built again when nobody has seen it"). `after`: the
    /// store fails once that mark is written, else from the start.
    #[test]
    fn a_hand_over_is_written_before_its_frame_leaves() {
        for after in [false, true] {
            written_first(after);
        }
    }

    fn written_first(after: bool) {
        let o = linked(&format!("given-first-{after}"), 92);
        let Own { dirs, vault_e, mut store_e, dev_e, .. } = o;
        let mut rng = TestRng::seeded(9);
        let ids = queue(&mut store_e, &[30]);
        hp_session::store::commit_rows(&mut store_e, &mut { dev_e }, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop(store_e);
        let now = T0 + HOUR;
        let (mut eng, rt) = start(&dirs[0], Box::new(vault_e), now);
        let broken = |eng: &mut Engine, on: bool| eng.live.as_mut().unwrap().store.relay().fail_writes_for_test(on).unwrap();
        broken(&mut eng, !after);
        let mut fails = !after;
        // the stranger's router asks and answers as in `meet`, only this side's store fails
        let mut s = Router::new(RouteParams::production(), now);
        let up = || RIn::LinkUp { link: 7, frame: FrameSize::M, link_secret: [7; 32], uplink: false, metered: false };
        s.step(up(), now, &mut rng);
        eng.live.as_mut().unwrap().router.step(up(), now, &mut rng);
        let mut seen = 0;
        let mut waits = None;
        for k in 0..40u64 {
            let now = now + k * 1_000;
            s.step(RIn::Tick, now, &mut rng);
            for o in s.step(RIn::Pull { link: 7, max_frames: 64 }, now, &mut rng) {
                if let ROut::Frame { plaintext, .. } = o {
                    let outs = eng.live.as_mut().unwrap().router.step(RIn::Frame { link: 7, plaintext }, now, &mut rng);
                    eng.live.as_mut().unwrap().handle_router(outs, now, &mut rng);
                }
            }
            let live = eng.live.as_mut().unwrap();
            let outs = live.router.step(RIn::Tick, now, &mut rng);
            live.handle_router(outs, now, &mut rng);
            live.pull_links(&[7].into(), now, &mut rng);
            let frames = live.frames.clone();
            eng.store_and_flush(now);
            if !fails && let Some(r) = kept(&mut eng, &ids[0]) {
                assert_eq!((r.place, r.given_ms), (3, 0), "shown, not handed over yet");
                broken(&mut eng, true);
                fails = true;
            }
            let live = eng.live.as_mut().unwrap();
            if live.relay_behind {
                assert_eq!(live.frames, frames, "they wait");
                assert_eq!(*waits.get_or_insert(frames.len()), frames.len(), "and do not pile up");
                continue;
            }
            seen += frames.len();
            for (_, plaintext) in frames {
                s.step(RIn::Frame { link: 7, plaintext }, now, &mut rng);
            }
        }
        assert_eq!(seen > 0, after, "the frames before the hand-over went, but none that shows the bundle before that is written");
        assert!(fails);
        assert!(waits.is_some_and(|n| n > 0) && !s.stores().held.contains_key(&ids[0]));
        broken(&mut eng, false);
        eng.store_and_flush(now + 41_000);
        let live = eng.live.as_ref().unwrap();
        assert!(!live.relay_behind && live.frames.is_empty());
        let r = kept(&mut eng, &ids[0]).unwrap();
        assert_eq!(r.place == 3, !after, "what the waiting frames did with it");
        drop((eng, rt));
        for d in dirs {
            let _ = std::fs::remove_dir_all(d);
        }
    }


    /// The change that could not be written is undone by itself (its ack came), and the
    /// disk works again: the links must be served again.
    #[test]
    fn links_are_served_again_once_what_could_not_be_written_is_gone() {
        let o = linked("behind", 93);
        let Own { dirs, vault_e, mut store_e, dev_e, .. } = o;
        let mut rng = TestRng::seeded(9);
        hp_session::store::commit_rows(&mut store_e, &mut { dev_e }, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop(store_e);
        let now = T0 + HOUR;
        let (mut eng, rt) = start(&dirs[0], Box::new(vault_e), now);
        eng.store_and_flush(now);
        eng.live.as_mut().unwrap().store.relay().fail_writes_for_test(true).unwrap();
        // a foreign bundle arrives and cannot be written
        let secret = [3u8; 16];
        let mut b = Bundle::new(
            BundleKind::Msg,
            BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: (now / 60_000) as u32 + 24 * 60, postage_nonce: [0; 8], tags: [[1; 8], [2; 8], [3; 8], [4; 8], hp_route::commit_of(&secret)], payload: Payload::Sealed(Box::new([5; 408])) },
        )
        .unwrap();
        b.set_postage_nonce(hp_crypto::postage_mint(b.bundle_id(), POSTAGE_BITS_MSG).unwrap());
        let live = eng.live.as_mut().unwrap();
        let outs = live.router.step(RIn::OracleBundle { bundle: b }, now, &mut rng);
        live.handle_router(outs, now, &mut rng);
        eng.store_and_flush(now);
        assert!(eng.live.as_ref().unwrap().relay_behind);
        // its ack
        let live = eng.live.as_mut().unwrap();
        let outs = live.router.step(RIn::OracleAck { ack_secret: secret }, now, &mut rng);
        live.handle_router(outs, now, &mut rng);
        // the disk works again
        live.store.relay().fail_writes_for_test(false).unwrap();
        eng.commit_and_release();
        // a new link, an hour of ticks
        eng.live.as_mut().unwrap().router.step(RIn::LinkUp { link: 7, frame: FrameSize::M, link_secret: [7; 32], uplink: false, metered: false }, now, &mut rng);
        let mut n = 0;
        for k in 0..3_600u64 {
            let at = now + k * 1_000;
            let live = eng.live.as_mut().unwrap();
            let outs = live.router.step(RIn::Tick, at, &mut rng);
            live.handle_router(outs, at, &mut rng);
            live.pull_links(&[7].into(), at, &mut rng);
            n += live.frames.len();
            eng.store_and_flush(at);
        }
        let behind = eng.live.as_ref().unwrap().relay_behind;
        drop((eng, rt));
        for d in dirs {
            let _ = std::fs::remove_dir_all(d);
        }
        assert!(n > 0 && !behind, "{n} frames in an hour, relay_behind {behind}");
    }

    /// M5a §5.3: an own bundle's row in `relay.db` goes after its row in the outbox. The other way
    /// round, a stop in between brings its author back as new. `failed`: the main commit with the
    /// ack failed; else a tick comes between the ack and the main commit. Returns the row left in
    /// `relay.db`, the bundle's copies before the stop, and those after the next start.
    fn acked_then_stopped(failed: bool) -> (Option<OwnRow>, u8, Option<u8>) {
        let o = linked(if failed { "ack-failed" } else { "ack-batch" }, 94);
        let Own { dirs, vault_e, mut store_e, dev_e, .. } = o;
        let mut rng = TestRng::seeded(9);
        let secret = [6u8; 16];
        let mut b = Bundle::new(
            BundleKind::Msg,
            BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: (T0 / 60_000) as u32 + 3 * 24 * 60, postage_nonce: [0; 8], tags: [[1; 8], [1; 8], [1; 8], [1; 8], hp_route::commit_of(&secret)], payload: Payload::Sealed(Box::new([1; 408])) },
        )
        .unwrap();
        b.set_postage_nonce(hp_crypto::postage_mint(b.bundle_id(), POSTAGE_BITS_MSG).unwrap());
        let id = *b.bundle_id();
        store_e
            .transaction(|tx, _| {
                Ok(tx.execute(
                    "INSERT INTO outbox (envelope, to_account, created_ms, bundle, bundle_id, expiry_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![&[1u8; 408][..], &B[..], T0 as i64, b.encode().to_vec(), &id[..], i64::from(b.expiry()) * 60_000],
                )?)
            })
            .unwrap();
        hp_session::store::commit_rows(&mut store_e, &mut { dev_e }, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop(store_e);
        let now = T0 + HOUR;
        let (mut eng, rt) = start(&dirs[0], Box::new(vault_e), now);
        assert!(meet(&mut eng, now, 40) >= 1);
        let before = kept(&mut eng, &id).unwrap().copies;
        let at = now + 41_000;
        let live = eng.live.as_mut().unwrap();
        let outs = live.router.step(RIn::OracleAck { ack_secret: secret }, at, &mut rng);
        live.handle_router(outs, at, &mut rng);
        assert_eq!(live.purged, vec![id]);
        if failed {
            let sql = |e: &Engine, s: &str| e.live.as_ref().unwrap().store.conn().execute_batch(s).unwrap();
            sql(&eng, "CREATE TEMP TRIGGER full BEFORE DELETE ON main.outbox BEGIN SELECT RAISE(ABORT, 'full'); END;");
            eng.commit_and_release();
            sql(&eng, "DROP TRIGGER full;");
            eng.commit_and_release();
        }
        eng.tick(at);
        if failed {
            eng.commit_and_release();
        }
        let own_row = kept(&mut eng, &id);
        // the engine stops here
        let Engine { plat, .. } = eng;
        drop(rt);
        let (eng, rt) = start(&dirs[0], plat.vault, at + 1_000);
        let after = eng.live.as_ref().unwrap().router.stores().held.get(&id).map(|h| h.copies);
        drop((eng, rt));
        for d in dirs {
            let _ = std::fs::remove_dir_all(d);
        }
        (own_row, before, after)
    }

    #[test]
    fn an_ack_whose_commit_failed_does_not_give_the_copies_back() {
        let (row, before, after) = acked_then_stopped(true);
        assert!(after.is_none_or(|a| a == before), "relay row {row:?}, copies before {before}, after the start {after:?}");
    }

    #[test]
    fn a_stop_right_after_an_ack_does_not_give_the_copies_back() {
        let (row, before, after) = acked_then_stopped(false);
        assert!(after.is_none_or(|a| a == before), "relay row {row:?}, copies before {before}, after the start {after:?}");
    }

    /// One storage error of `relay.db` is told once, not at every tick.
    #[test]
    fn a_relay_store_that_fails_is_told_once() {
        let o = linked("told-once", 95);
        let Own { dirs, vault_e, mut store_e, dev_e, .. } = o;
        let mut rng = TestRng::seeded(9);
        let ids = queue(&mut store_e, &[3]);
        hp_session::store::commit_rows(&mut store_e, &mut { dev_e }, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop(store_e);
        let now = T0 + HOUR;
        let (mut eng, rt) = start(&dirs[0], Box::new(vault_e), now);
        let (ev, mut got) = mpsc::unbounded_channel();
        eng.ev = ev;
        eng.live.as_mut().unwrap().store.relay().fail_writes_for_test(true).unwrap();
        meet(&mut eng, now, 40);
        for _ in 0..240 {
            eng.store_and_flush(now + 41_000);
        }
        let mut n = 0;
        while got.try_recv().is_ok() {
            n += 1;
        }
        let _ = ids;
        drop((eng, rt));
        for d in dirs {
            let _ = std::fs::remove_dir_all(d);
        }
        assert!(n <= 1, "{n} events in a minute of ticks");
    }
}

/// M1a §5.4 (`idsent`): the own manifest, prekey record and address key set go to a contact's
/// device until it says that it has them.
#[cfg(test)]
mod identity_receipt_tests {
    use super::block_op_tests::start;
    use super::own_fixture::{linked, Own, T0};
    use super::{ctype, Engine, SEv};
    use crate::idsent;
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::{SecretBytes, XWingSecretKey};
    use hp_identity::{account, Account};
    use hp_platform::{InMemoryVault, NoAuth};
    use hp_session::{Device, Known};
    use hp_store::sql::params;
    use hp_wire::session::ContentObject;

    const HOUR: u64 = 3_600_000;
    const DAY: u64 = 24 * HOUR;
    /// When E's prekey is due.
    const T: u64 = T0 + 8 * DAY;

    /// E's engine and its contact P, a device of its own, with a session between them.
    struct Pair {
        eng: Engine,
        rt: tokio::runtime::Runtime,
        evr: tokio::sync::mpsc::UnboundedReceiver<crate::api::Event>,
        p: Device,
        dirs: Vec<std::path::PathBuf>,
        rng: TestRng,
        tag: u64,
    }

    fn known(d: &Device) -> Known {
        let (spk_id, spk_pub) = d.spk_public();
        Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
    }

    impl Pair {
        fn new(name: &str, seed: u64) -> Self {
            let Own { dirs, vault_e, mut store_e, mut dev_e, mut rng, .. } = linked(name, seed);
            let dir_p = std::env::temp_dir().join(format!("hp-node-{name}-p-{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir_p);
            let mut vault_p = InMemoryVault::new(&mut rng);
            let (store_p, pa) = Account::create(&dir_p, &mut vault_p, &mut NoAuth, &mut rng, T0, "P").unwrap();
            let aks = account::own_aks(&store_p, &pa).unwrap();
            account::accept_contact_aks(&mut store_e, &pa.account_id, "P", &aks, Some(pa.device.device_id), T0, &mut rng).unwrap();
            let (_, m) = account::load_manifest(&store_p, &pa.account_id).unwrap().unwrap();
            account::accept_manifest(&mut store_e, &m, Some(&pa.account_id), T0).unwrap();
            account::accept_prekey(&mut store_e, &pa.account_id, &account::own_prekey_record(&store_p).unwrap(), T0).unwrap();
            let spk = account::own_spk_secret(&store_p, 1).unwrap().unwrap();
            let mut p = Device::new(pa.account_id, pa.device.device_id, XWingSecretKey::from_seed(SecretBytes::from_array(*pa.device.dik.expose_seed())), 1, spk);
            p.known = vec![known(&dev_e)];
            hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
            drop((store_e, dev_e));
            let (mut eng, rt, evr) = start(&dirs[0], Box::new(vault_e), T);
            let to = known(&p);
            let evs = eng.live.as_mut().unwrap().dev.setup(&to, None, T, &mut rng).unwrap();
            let mut dirs = dirs.to_vec();
            dirs.push(dir_p);
            let mut x = Self { eng, rt, evr, p, dirs, rng, tag: 0 };
            x.p_hears(&evs.iter().filter_map(|e| if let SEv::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect::<Vec<_>>());
            x.p_says(ctype::TEXT, b"hi".to_vec());
            x
        }

        fn end(self) {
            let Self { eng, rt, dirs, .. } = self;
            drop((eng, rt));
            for d in dirs {
                let _ = std::fs::remove_dir_all(&d);
            }
        }

        /// The objects that open on P.
        fn p_hears(&mut self, envs: &[[u8; hp_wire::consts::ENVELOPE_LEN]]) -> Vec<(u8, [u8; 8])> {
            let mut got = Vec::new();
            for e in envs {
                self.tag += 1;
                for x in self.p.deliver(self.tag, e, T, &mut self.rng) {
                    if let SEv::Msg { id, content, .. } = x {
                        got.push((ContentObject::decode(&content).unwrap().ctype, id));
                    }
                }
            }
            got
        }

        /// P sends an object, E's engine takes it in and commits.
        fn p_says(&mut self, ct: u8, payload: Vec<u8>) -> [u8; 8] {
            let own = self.live().account.account_id;
            let parents = self.p.graphs.get(&own).map(|g| g.parents_for_new()).unwrap_or_default();
            let evs = self.p.send_content(&own, &ContentObject { ctype: ct, sent_ms: T, parents, payload }, T, &mut self.rng).unwrap();
            self.e_hears(&evs);
            evs.iter().find_map(|e| if let SEv::Msg { id, .. } = e { Some(*id) } else { None }).unwrap()
        }

        fn e_hears(&mut self, evs: &[SEv]) {
            let ev = self.eng.ev.clone();
            let live = self.eng.live.as_mut().unwrap();
            for e in evs {
                if let SEv::Emit { envelope, .. } = e {
                    live.next_tag += 1;
                    let out = live.dev.deliver(live.next_tag, envelope, T, &mut self.rng);
                    live.session_events(out, &ev, T);
                }
            }
            live.dirty = true;
            self.eng.commit_and_release();
        }

        fn live(&self) -> &super::Live {
            self.eng.live.as_ref().unwrap()
        }

        /// What E has waiting for P's receipt: type, id, sendings, whether P showed itself.
        fn waiting(&self) -> Vec<(u8, [u8; 8], u8, bool)> {
            let c = self.live().store.conn();
            let mut st = c.prepare("SELECT ctype, message_id, sends, shown FROM identity_sent WHERE account_id = ?1 AND device_id = ?2 ORDER BY ctype").unwrap();
            st.query_map(params![&self.p.account[..], &self.p.device_id[..]], |r| Ok((r.get(0)?, r.get::<_, Vec<u8>>(1)?.try_into().unwrap(), r.get(2)?, r.get(3)?))).unwrap().map(|r| r.unwrap()).collect()
        }

        /// The envelopes in E's outbox that P or every device of its account gets.
        fn queued(&self) -> Vec<[u8; hp_wire::consts::ENVELOPE_LEN]> {
            let c = self.live().store.conn();
            let mut st = c.prepare("SELECT envelope FROM outbox WHERE to_account = ?1 AND message_id IS NOT NULL ORDER BY out_id").unwrap();
            st.query_map([&self.p.account[..]], |r| r.get::<_, Vec<u8>>(0)).unwrap().map(|r| r.unwrap().try_into().unwrap()).collect()
        }

        /// The outbox rows end with their lifetime. E's own other device got its own: else its session
        /// would start anew here (M5a §4.1), in the way of what the tests look at.
        fn expired(&mut self) {
            let live = self.eng.live.as_mut().unwrap();
            live.store.conn().execute("DELETE FROM outbox", []).unwrap();
            live.building.clear();
            let own = live.account.account_id;
            let others: Vec<[u8; 16]> = live.dev.known.iter().filter(|k| k.account == own).map(|k| k.device_id).collect();
            for sid in others.iter().filter_map(|d| live.dev.active_session(&own, d)).collect::<Vec<_>>() {
                live.dev.drop_setup(&sid);
            }
            self.no_worker();
        }

        /// The upkeep's look at what is due, the re-sends of the same step, and the commit.
        fn upkeep(&mut self) -> usize {
            let live = self.eng.live.as_mut().unwrap();
            let n = idsent::due(&mut live.store, T).unwrap();
            live.forward_step(T, &mut self.rng);
            self.eng.commit_and_release();
            n
        }

        /// What is being built for P, by object: one entry for each bundle. Not what goes to own
        /// devices, nor setups.
        fn building(&self) -> Vec<[u8; 8]> {
            let c = self.live().store.conn();
            self.live().building.iter().filter_map(|r| c.query_row("SELECT message_id FROM outbox WHERE out_id = ?1", [r], |r| r.get::<_, Option<Vec<u8>>>(0)).ok()).flatten().map(|m| m.try_into().unwrap()).collect()
        }

        /// What the workers still mint counts no more: the tests don't wait for it.
        fn no_worker(&mut self) {
            self.eng.live.as_mut().unwrap().late = std::sync::Arc::default();
        }

        /// All that is being built comes back from the worker, and is committed.
        fn built(&mut self) {
            let rows: Vec<i64> = self.live().building.iter().copied().collect();
            let mut out = Vec::new();
            for r in rows {
                let env: Vec<u8> = self.live().store.conn().query_row("SELECT envelope FROM outbox WHERE out_id = ?1", [r], |r| r.get(0)).unwrap();
                out.push((r, crate::outbound::unstamped(&env.try_into().unwrap(), [9; 8], None, T + DAY, &mut self.rng).unwrap(), vec![]));
            }
            self.no_worker();
            self.eng.input(super::EngineInput::Built(out));
            self.eng.commit_and_release();
        }

        /// E's prekey rotates and its new record goes out: the object's id.
        fn rotated(&mut self) -> [u8; 8] {
            let live = self.eng.live.as_mut().unwrap();
            live.upkeep(T, &mut self.rng);
            self.eng.commit_and_release();
            let w = self.waiting();
            assert_eq!(w.len(), 1, "{w:?}");
            assert_eq!((w[0].0, w[0].2, w[0].3), (ctype::PREKEY, 1, false));
            w[0].1
        }

        /// P's receipt for `id`.
        fn receipt(&mut self, id: [u8; 8]) {
            self.p_says(ctype::DELIVERED, [&[1][..], &id].concat());
        }
    }

    /// One of the 20 envelopes of a prekey record is lost. The record goes again once its first
    /// sending has expired, the same object, and its receipt ends that.
    #[test]
    fn a_prekey_record_with_a_piece_lost_goes_again_until_its_receipt() {
        let mut x = Pair::new("idr-lost", 101);
        let id = x.rotated();
        let envs = x.queued();
        assert_eq!(envs.len(), 20, "a pointer and 19 chunks");
        assert_eq!(x.p_hears(&envs[1..]), vec![], "one is lost");
        assert_eq!(x.upkeep(), 0, "not while the first ones may still arrive");
        x.expired();
        assert_eq!(x.upkeep(), 1);
        assert_eq!(x.waiting(), vec![(ctype::PREKEY, id, 2, false)]);
        let envs = x.queued();
        assert_eq!(x.p_hears(&envs), vec![(ctype::PREKEY, id)], "the same object, whole");
        assert_eq!(x.upkeep(), 0);
        while x.evr.try_recv().is_ok() {}
        x.receipt(id);
        assert_eq!(x.waiting(), vec![]);
        assert!(!std::iter::from_fn(|| x.evr.try_recv().ok()).any(|e| matches!(e, crate::api::Event::MessageStateChanged { .. })), "the app hears nothing of it");
        x.expired();
        assert_eq!(x.upkeep(), 0, "and it goes no more");
        x.end();
    }

    /// What goes again goes after everything else: one bundle at a time, none while a message is
    /// being built, waits for its postage or is stamped late. The first sending goes at once.
    #[test]
    fn a_second_sending_gives_way_to_messages() {
        let mut x = Pair::new("idr-after", 107);
        let id = x.rotated();
        assert_eq!(x.building().iter().filter(|m| **m == id).count(), 20, "the first time as anything else");
        x.expired();
        assert_eq!(x.upkeep(), 1);
        assert_eq!((x.queued().len(), x.building()), (20, vec![id]));
        // minted, but not yet back from the worker
        x.no_worker();
        x.eng.live.as_mut().unwrap().dirty = true;
        x.eng.commit_and_release();
        assert_eq!(x.building(), vec![id]);
        // a message comes in between: both are built, and nothing more of the record
        let peer = x.p.account;
        let live = x.eng.live.as_mut().unwrap();
        let text = live.send_obj(&peer, ctype::TEXT, b"hello".to_vec(), T, &mut x.rng).unwrap();
        x.eng.commit_and_release();
        let mut now = x.building();
        now.sort_by_key(|m| *m == text);
        assert_eq!(now, vec![id, text]);
        // the first of the two is done
        let live = x.eng.live.as_mut().unwrap();
        let first = *live.building.first().unwrap();
        live.building.remove(&first);
        live.store.conn().execute("UPDATE outbox SET bundle = zeroblob(480) WHERE out_id = ?1", [first]).unwrap();
        live.dirty = true;
        x.eng.commit_and_release();
        assert_eq!(x.building(), vec![text], "nothing beside the message");
        // a late stamp and a first postage hold it back too
        x.eng.live.as_mut().unwrap().stamping.insert(-1);
        x.built();
        assert!(x.building().is_empty());
        let live = x.eng.live.as_mut().unwrap();
        live.stamping.clear();
        let first = live.late.first_postage(1);
        live.dirty = true;
        x.eng.commit_and_release();
        assert!(x.building().is_empty());
        drop(first);
        // then the rest, one by one (three of them here: each one is minted)
        for left in (17..20).rev() {
            x.eng.live.as_mut().unwrap().dirty = true;
            x.eng.commit_and_release();
            assert_eq!(x.building(), vec![id], "{left} left");
            x.built();
        }
        x.end();
    }

    /// Without a receipt, a contact's device that is away gets the record twice, and then only once
    /// it has shown that it is there, once each time.
    #[test]
    fn a_device_that_is_away_gets_it_twice_and_then_when_it_is_back() {
        let mut x = Pair::new("idr-away", 102);
        let id = x.rotated();
        x.expired();
        assert_eq!(x.upkeep(), 1);
        for _ in 0..3 {
            x.expired();
            assert_eq!(x.upkeep(), 0, "gone for good, as far as E knows");
        }
        // another object goes a second time by itself, and doesn't take this one along
        let peer = x.p.account;
        let live = x.eng.live.as_mut().unwrap();
        let set = live.send_obj(&peer, ctype::ADDRESS_KEY_SET, vec![1; 900], T, &mut x.rng).unwrap();
        x.eng.commit_and_release();
        x.expired();
        assert_eq!(x.upkeep(), 1);
        assert_eq!(x.waiting(), vec![(ctype::PREKEY, id, 2, false), (ctype::ADDRESS_KEY_SET, set, 2, false)]);
        x.receipt(set);
        x.live().store.conn().execute("UPDATE identity_sent SET shown = 0", []).unwrap();
        for _ in 0..2 {
            x.p_says(ctype::TEXT, b"back".to_vec());
            assert_eq!(x.waiting(), vec![(ctype::PREKEY, id, 2, true)]);
            x.expired();
            assert_eq!(x.upkeep(), 1);
            assert_eq!(x.waiting(), vec![(ctype::PREKEY, id, 2, false)]);
            x.expired();
            assert_eq!(x.upkeep(), 0);
        }
        // a link that is bound to it says so too
        let key = (x.p.account, x.p.device_id);
        let link = super::BindValues::of(&[0x96; 32], true);
        let theirs = super::BindValues::value(&link.other, &key);
        let live = x.eng.live.as_mut().unwrap();
        live.link_bind.insert(906, link);
        live.bindings_in.push((key.0, key.1, true, theirs, None));
        live.apply_bindings(T, &mut x.rng);
        assert_eq!(live.bound.get(&906), Some(&key), "control: bound");
        live.dirty = true;
        x.eng.commit_and_release();
        assert_eq!(x.upkeep(), 1);
        // P has it by now: the copy that is queued has no more to do, and none follows
        x.receipt(id);
        x.expired();
        assert_eq!((x.upkeep(), x.waiting()), (0, vec![]));
        x.end();
    }

    /// Only the receipt of the device itself, for the newest object, counts; a receipt that comes
    /// while the next copy waits for a session keeps that copy here.
    #[test]
    fn only_the_newest_object_and_its_own_receipt_count() {
        let mut x = Pair::new("idr-newest", 103);
        let old = x.rotated();
        let peer = x.p.account;
        let live = x.eng.live.as_mut().unwrap();
        let rec = account::own_prekey_record(&live.store).unwrap();
        let new = live.send_obj(&peer, ctype::PREKEY, rec, T + 1, &mut x.rng).unwrap();
        x.eng.commit_and_release();
        assert_ne!(old, new);
        x.receipt(old);
        assert_eq!(x.waiting().iter().map(|w| (w.1, w.2)).collect::<Vec<_>>(), vec![(new, 1)]);
        // another device of P's account says so
        x.eng.live.as_mut().unwrap().id_got.push(((peer, [77; 16]), new));
        x.eng.live.as_mut().unwrap().dirty = true;
        x.eng.commit_and_release();
        assert_eq!(x.waiting().len(), 1);
        x.expired();
        let live = x.eng.live.as_mut().unwrap();
        assert_eq!(idsent::due(&mut live.store, T).unwrap(), 1);
        x.receipt(new);
        let n: i64 = x.live().store.conn().query_row("SELECT count(*) FROM forward_out", [], |r| r.get(0)).unwrap();
        assert_eq!((n, x.waiting()), (0, vec![]));
        x.end();
    }

    /// An object that goes in one bundle needs no receipt: its routing ack says as much. The ack of
    /// a pointer says nothing of the chunks.
    #[test]
    fn the_routing_ack_counts_for_one_bundle_only() {
        let mut x = Pair::new("idr-ack", 105);
        let peer = x.p.account;
        for (n, len) in [(1, 100), (4, 900)] {
            x.expired();
            let live = x.eng.live.as_mut().unwrap();
            live.send_obj(&peer, ctype::ADDRESS_KEY_SET, vec![1; len], T, &mut x.rng).unwrap();
            x.eng.commit_and_release();
            assert_eq!((x.queued().len(), x.waiting().len()), (n, 1));
            let live = x.eng.live.as_mut().unwrap();
            live.store.conn().execute("UPDATE outbox SET bundle_id = randomblob(16)", []).unwrap();
            let bid: Vec<u8> = live.store.conn().query_row("SELECT bundle_id FROM outbox WHERE to_device = ?1", [&x.p.device_id[..]], |r| r.get(0)).unwrap();
            live.store.transaction(|tx, _| crate::forward::purged(tx, &bid.try_into().unwrap(), T)).unwrap();
            assert_eq!(x.waiting().len(), usize::from(n > 1), "{n} envelopes");
        }
        x.end();
    }

    /// What waits for a receipt goes with the contact and on a block.
    #[test]
    fn a_contact_that_goes_takes_it_along() {
        let mut x = Pair::new("idr-block", 106);
        x.rotated();
        x.expired();
        let peer = x.p.account;
        let live = x.eng.live.as_mut().unwrap();
        assert_eq!(idsent::due(&mut live.store, T).unwrap(), 1);
        account::block(&mut live.store, &peer, 1, T).unwrap();
        let n: i64 = live.store.conn().query_row("SELECT count(*) FROM forward_out", [], |r| r.get(0)).unwrap();
        assert_eq!((n, x.waiting()), (0, vec![]));
        x.end();
    }

    /// The other side: E says that it has P's manifest, prekey record and address key set, once
    /// each, with the receipts it sends anyway.
    #[test]
    fn a_device_says_that_it_has_a_contacts_identity() {
        let mut x = Pair::new("idr-says", 104);
        x.eng.live.as_mut().unwrap().receipts.clear();
        let ids: Vec<[u8; 8]> = [ctype::MANIFEST, ctype::PREKEY, ctype::ADDRESS_KEY_SET].map(|ct| x.p_says(ct, vec![1; 900])).to_vec();
        let peer = x.p.account;
        assert_eq!(x.live().receipts.get(&peer).map(|r| r.1.clone()), Some(ids.clone()));
        // the receipt was lost, and the record comes again: E says so again, once, and shows it twice
        let live = x.eng.live.as_mut().unwrap();
        assert!(live.due_receipts(T).is_empty(), "a second later");
        assert_eq!(live.due_receipts(T + 1000), vec![(peer, ids.clone())]);
        let own = live.account.account_id;
        let content = x.p.graphs[&own].nodes[&ids[1]].content.clone();
        let device = known(&x.live().dev).device_id;
        let evs = x.p.resend_to(&own, &content, &[device], T, &mut x.rng).unwrap();
        let shown = |x: &Pair| x.live().store.conn().query_row("SELECT count(*) FROM message WHERE content_type = ?1", [ctype::PREKEY], |r| r.get::<_, i64>(0)).unwrap();
        let before = shown(&x);
        for _ in 0..2 {
            x.e_hears(&evs);
            assert_eq!(x.live().receipts.get(&peer).map(|r| r.1.clone()), Some(vec![ids[1]]), "not for the same envelopes twice");
        }
        assert_eq!(shown(&x), before, "one record");
        x.end();
    }
}

/// M5a §2.5 step 6, the session rule (orch 7931981588, confirmed 7949035427 and 7951587530): an
/// own-device op that gives this device a contact's device it can set up with makes it set up a
/// session with that device; at start the same check runs over every contact device without a
/// session; never for a blocked or provisional contact.
#[cfg(test)]
mod contact_setup_tests {
    use super::own_fixture::{device_of, linked, Own, T0};
    use super::revoke_step_tests::{kill, outbox, start, Row};
    use super::{contact_setups, known_devices, set_held_prekeys, setup_contacts, IdOp};
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::{SecretBytes, XWingSecretKey};
    use hp_identity::syncrepair::RepairMemory;
    use hp_identity::syncstore::{self, Effect, OwnDevices};
    use hp_identity::keys::DeviceKeys;
    use hp_identity::manifest::build_manifest;
    use hp_identity::prekey::create_spk;
    use hp_identity::{account, Account};
    use hp_platform::{InMemoryVault, KeyVault, NoAuth};
    use hp_session::{Device, Event as SEv};
    use hp_store::sql::params;
    use hp_store::Store;
    use hp_wire::consts::{SPK_GRACE, SPK_ROTATION, START_SETUP_CONTACTS_PER_TICK};
    use hp_wire::session::{ctype, ContentObject};

    /// Contact C, a real account of one device, which E adds once the link stands; C knows E's
    /// account with both devices, as E's published manifest and records give it.
    struct C {
        dir: std::path::PathBuf,
        store: Store,
        vault: InMemoryVault,
        acc: Account,
        dev: Device,
        tag: u64,
    }

    fn contact(o: &mut Own, name: &str, seed: u64) -> C {
        let dir = std::env::temp_dir().join(format!("hp-node-{name}-c-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut rng = TestRng::seeded(seed);
        let mut vault = InMemoryVault::new(&mut rng);
        let (mut store, acc) = Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, "C").unwrap();
        let own = o.e.account_id;
        let (_, m) = account::load_manifest(&o.store_e, &own).unwrap().unwrap();
        account::accept_manifest(&mut store, &m, Some(&own), T0).unwrap();
        account::accept_prekey(&mut store, &own, &account::own_prekey_record(&o.store_e).unwrap(), T0).unwrap();
        account::accept_prekey(&mut store, &own, &o.n_rec, T0).unwrap();
        account::add_contact(&mut store, &own, "E", &account::own_aks(&o.store_e, &o.e).unwrap(), T0, &mut rng).unwrap();
        let mut dev = device_of(&store, &acc);
        dev.known = known_devices(&store, &acc.account_id, &dev);
        C { dir, store, vault, acc, dev, tag: 0 }
    }

    /// E adds C (its manifest, its prekey record, its address key set), and the ops this made go
    /// to N as the repair sends them. Returns the effects at N.
    fn e_adds(o: &mut Own, c: &C, now: u64) -> Vec<Effect> {
        let ca = c.acc.account_id;
        let (_, m) = account::load_manifest(&c.store, &ca).unwrap().unwrap();
        account::accept_manifest(&mut o.store_e, &m, Some(&ca), now).unwrap();
        account::accept_prekey(&mut o.store_e, &ca, &account::own_prekey_record(&c.store).unwrap(), now).unwrap();
        account::add_contact(&mut o.store_e, &ca, "Cee", &account::own_aks(&c.store, &c.acc).unwrap(), now, &mut o.rng).unwrap();
        let hk = syncstore::hash_key(&o.store_n).unwrap().unwrap();
        let on = OwnDevices::load(&o.store_n, &o.n).unwrap();
        let mut mem = RepairMemory::default();
        let mut fx = Vec::new();
        for w in syncstore::waiting(&o.store_e, &o.n.device.device_id).unwrap() {
            let op = w.op.expect("rebuilt");
            let a = syncstore::receive(&mut o.store_n, &hk, &on, &mut mem, o.e.device.device_id, &op.encode().unwrap(), None, now, &mut o.rng).unwrap();
            fx.extend(a.effects);
        }
        fx
    }

    fn text(t: &str, now: u64) -> ContentObject {
        ContentObject { ctype: ctype::TEXT, sent_ms: now, parents: vec![], payload: t.as_bytes().to_vec() }
    }

    /// N's setups reach C, then C and N exchange a message each way.
    fn exchange(o: &mut Own, c: &mut C, setups: Vec<([u8; 32], Vec<SEv>)>, now: u64) {
        let (own, ca, cd, nd) = (o.e.account_id, c.acc.account_id, c.acc.device.device_id, o.n.device.device_id);
        assert_eq!(setups.iter().map(|(a, _)| *a).collect::<Vec<_>>(), vec![ca], "one contact set up");
        assert!(o.dev_n.active_session(&ca, &cd).is_some(), "N has a session with C's device");
        for e in setups.into_iter().flat_map(|(_, evs)| evs) {
            if let SEv::Emit { envelope, to } = e {
                assert!(to.is_some_and(|t| t.account == ca && t.device == cd), "to C's device only");
                c.tag += 1;
                c.dev.deliver(c.tag, &envelope, now, &mut o.rng);
            }
        }
        assert!(c.dev.active_session(&own, &nd).is_some(), "C took N's setup");
        let evs = c.dev.send_content(&own, &text("to E's account", now), now, &mut o.rng).unwrap();
        let got = o.deliver_n(&evs, now);
        assert!(got.iter().any(|e| matches!(e, SEv::Msg { conv, content, .. } if *conv == ca && content.ends_with(b"to E's account"))), "N reads C's message");
        o.dev_n.known = known_devices(&o.store_n, &own, &o.dev_n);
        let evs = o.dev_n.send_content(&ca, &text("from N", now + 1), now + 1, &mut o.rng).unwrap();
        let mut read = false;
        for e in evs {
            if let SEv::Emit { envelope, to: Some(t) } = e
                && t.account == ca
            {
                c.tag += 1;
                read |= c.dev.deliver(c.tag, &envelope, now + 1, &mut o.rng).iter().any(|e| matches!(e, SEv::Msg { conv, content, .. } if *conv == own && content.ends_with(b"from N")));
            }
        }
        assert!(read, "C reads N's message");
    }

    /// The start check over every contact, in one go.
    fn check_all(o: &mut Own, now: u64) -> Vec<([u8; 32], Vec<SEv>)> {
        let all: Vec<[u8; 32]> = setup_contacts(&o.store_n).into();
        contact_setups(&o.store_n, &o.e.account_id, &mut o.dev_n, &all, now, &mut o.rng)
    }

    /// C's second device C2, its prekey record and C's next manifest, which adds it.
    fn second_device(c: &mut C, seed: u64, now: u64) -> (Device, Vec<u8>, Vec<u8>) {
        let mut rng = TestRng::seeded(seed);
        let ca = c.acc.account_id;
        let aik = c.acc.aik(&c.store, &mut c.vault, &mut NoAuth).unwrap();
        let k = DeviceKeys::generate(&mut rng, &[]);
        let (rec, spk_seed) = create_spk(&k.dsk, k.device_id, 1, now / 1000, &mut rng).unwrap();
        let dev = Device::new(ca, k.device_id, XWingSecretKey::from_seed(SecretBytes::from_array(*k.dik.expose_seed())), 1, hp_crypto::XwhSecretKey::from_seed(spk_seed));
        let (cur, _) = account::load_manifest(&c.store, &ca).unwrap().unwrap();
        let entry = Account { account_id: ca, aik_pub: aik.aik_pub.clone(), device: k, display_name: String::new() }.device_entry(2);
        let m = build_manifest(&aik.aik, vec![c.acc.device_entry(1), entry], vec![], cur.version, 1, &mut rng).unwrap();
        (dev, rec, m)
    }

    fn vault_e(o: &mut Own) -> Box<dyn KeyVault + Send> {
        Box::new(std::mem::replace(&mut o.vault_e, InMemoryVault::new(&mut TestRng::seeded(1))))
    }

    /// How many of `rows` go to device `d` of account `a`.
    fn rows_to(rows: &[Row], a: &[u8; 32], d: &[u8; 16]) -> usize {
        rows.iter().filter(|(_, x, y)| x.as_deref() == Some(&a[..]) && y.as_deref() == Some(&d[..])).count()
    }

    /// Orch (7949644726): a prekey record of C's new device C2 comes before the manifest that lists
    /// C2, and waits. When the manifest comes the record is stored, and this device, which has no
    /// session with C2, sets one up in the same step. The same for a contact still provisional,
    /// which the manifest confirms (orch, 7966065250, point 2): the event is not dropped there.
    #[test]
    fn a_prekey_record_accepted_late_makes_this_device_set_up_with_its_device() {
        for provisional in [false, true] {
            let name = if provisional { "cs-late-p" } else { "cs-late" };
            let mut o = linked(name, 331);
            let mut c = contact(&mut o, name, 332);
            let (ca, cd) = (c.acc.account_id, c.acc.device.device_id);
            let now = T0 + 60_000;
            let (mut c2, rec2, m2) = second_device(&mut c, 333, now);
            if provisional {
                let dh = hp_crypto::hash(c.acc.device.dik.public_key().as_bytes());
                o.store_e
                    .conn()
                    .execute(
                        "INSERT INTO contact (account_id, display_name, name_skeleton, provisional, provisional_until_ms, claimed_device_id, claimed_dik_hash, added_ms) VALUES (?1, 'C', 'c', 1, ?2, ?3, ?4, 0)",
                        params![&ca[..], (now + 86_400_000) as i64, &cd[..], &dh[..16]],
                    )
                    .unwrap();
            } else {
                e_adds(&mut o, &c, now);
            }
            let vault = vault_e(&mut o);
            let (mut eng, rt, _mer, _evr) = start(&o.dirs[0], vault, now, 334);
            let ev = eng.ev.clone();
            let mut rng = TestRng::seeded(335);
            let mut op = |eng: &mut super::Engine, ct: u8, bytes: &[u8]| {
                eng.live.as_mut().unwrap().identity_op(IdOp::Control(ca, ct, zeroize::Zeroizing::new(bytes.to_vec()), Some(cd)), now, &mut rng, &ev);
                eng.commit_and_release();
                outbox(&eng.live.as_ref().unwrap().store)
            };
            let rows = op(&mut eng, ctype::PREKEY, &rec2);
            assert_eq!(rows_to(&rows, &ca, &c2.device_id), 0, "provisional {provisional}: the record waits, nothing is sent");
            let rows = op(&mut eng, ctype::MANIFEST, &m2);
            assert_eq!(account::contact_state(&eng.live.as_ref().unwrap().store, &ca).unwrap(), Some(false), "a final contact");
            assert!(rows_to(&rows, &ca, &c2.device_id) > 0, "provisional {provisional}: the setup goes to C2");
            // and a contact's record goes to the own other device N once, like one taken at once
            if !provisional {
                let ops = syncstore::waiting(&eng.live.as_ref().unwrap().store, &o.n.device.device_id).unwrap();
                let c2s = ops.iter().filter(|w| matches!(w.op.as_ref().map(|o| &o.body), Some(hp_wire::sync::SyncBody::ContactPrekey { record, .. }) if record.device_id == c2.device_id)).count();
                assert_eq!(c2s, 1, "a ContactPrekey for C2 waits for N");
            }
            // C2, which knows E's account, takes it
            c2.known = known_devices(&c.store, &ca, &c2);
            let to_c2 = c2.device_id;
            for (env, _, _) in rows.iter().filter(|(_, a, d)| a.as_deref() == Some(&ca[..]) && d.as_deref() == Some(&to_c2[..])) {
                c.tag += 1;
                c2.deliver(c.tag, env, now, &mut o.rng);
            }
            assert!(c2.active_session(&o.e.account_id, &o.e.device.device_id).is_some(), "provisional {provisional}: C2 has a session with E");
            // once: the same manifest again sets nothing up
            let again = op(&mut eng, ctype::MANIFEST, &m2);
            assert_eq!(rows_to(&again, &ca, &to_c2), rows_to(&rows, &ca, &to_c2), "provisional {provisional}: once");
            let _ = kill(eng);
            drop(rt);
            cleanup(o, c);
        }
    }

    /// `n` contacts on E with C's manifest and record under accounts of their own (the setups
    /// read only the keys), C's record made at `created_s`.
    fn many(o: &Own, c: &C, n: u8, created_s: u64) -> Vec<[u8; 32]> {
        let (_, m) = account::load_manifest(&c.store, &c.acc.account_id).unwrap().unwrap();
        let rec = account::own_prekey_record(&c.store).unwrap();
        let ids: Vec<[u8; 32]> = (0..n).map(|i| [0x40 + i; 32]).collect();
        for a in &ids {
            let s = o.store_e.conn();
            s.execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'x', 'x', 0)", params![&a[..]]).unwrap();
            s.execute("INSERT INTO manifest (account_id, version, bytes, hash, received_ms) VALUES (?1, 1, ?2, ?3, 0)", params![&a[..], &m, &[0u8; 32][..]]).unwrap();
            s.execute("INSERT INTO prekey (account_id, device_id, spk_id, created_s, record) VALUES (?1, ?2, 1, ?3, ?4)", params![&a[..], &c.acc.device.device_id[..], created_s as i64, &rec]).unwrap();
        }
        ids
    }

    /// Orch (7969007365): the check at start runs after the app is usable, and in batches.
    #[test]
    fn the_start_check_runs_from_the_first_tick_on_in_batches() {
        let mut o = linked("cs-batch", 341);
        let c = contact(&mut o, "cs-batch", 342);
        let now = T0 + 60_000;
        let ids = many(&o, &c, 2 * START_SETUP_CONTACTS_PER_TICK as u8 + 3, T0 / 1000);
        let cd = c.acc.device.device_id;
        let vault = vault_e(&mut o);
        let (mut eng, rt, _mer, _evr) = start(&o.dirs[0], vault, now, 343);
        let done = |eng: &super::Engine| {
            let rows = outbox(&eng.live.as_ref().unwrap().store);
            ids.iter().filter(|a| rows_to(&rows, a, &cd) > 0).count()
        };
        eng.commit_and_release();
        assert_eq!(done(&eng), 0, "nothing at the start itself");
        let mut seen = Vec::new();
        for _ in 0..5 {
            eng.tick(now);
            eng.commit_and_release();
            seen.push(done(&eng));
        }
        // the fixture's contact B, with no manifest, comes first in the order and takes one place
        // of the first batch
        let b = START_SETUP_CONTACTS_PER_TICK;
        assert_eq!(seen, vec![b - 1, 2 * b - 1, 2 * b + 3, 2 * b + 3, 2 * b + 3], "a batch per tick, each contact once");
        // each has its session on disk, so the next start sets up nothing
        let sent = outbox(&eng.live.as_ref().unwrap().store).len();
        let vault = kill(eng);
        drop(rt);
        let (mut eng, rt, _mer, _evr) = start(&o.dirs[0], vault, now + 1000, 344);
        for _ in 0..4 {
            eng.tick(now + 1000);
            eng.commit_and_release();
        }
        assert_eq!(outbox(&eng.live.as_ref().unwrap().store).len(), sent, "nothing again after a restart");
        let _ = kill(eng);
        drop(rt);
        cleanup(o, c);
    }

    /// Orch (7969007365): a contact whose prekey record ran out gets no setup, and causes no
    /// traffic, over three starts; once a newer record is stored, the next start sets it up. A
    /// record one second inside its life is still set up.
    #[test]
    fn a_contact_with_an_expired_prekey_record_causes_no_traffic_over_three_starts() {
        let mut o = linked("cs-old", 351);
        let c = contact(&mut o, "cs-old", 352);
        let now = T0 + 60_000;
        let life = (SPK_ROTATION + SPK_GRACE).as_secs();
        let a = many(&o, &c, 1, now / 1000 - life)[0];
        let cd = c.acc.device.device_id;
        let mut vault = vault_e(&mut o);
        let mut to_a = Vec::new();
        for (i, created) in [None, None, None, Some(now / 1000 + 3 - life + 1)].into_iter().enumerate() {
            let t = now + i as u64 * 1000;
            if let Some(s) = created {
                o.store_e.conn().execute("UPDATE prekey SET created_s = ?1 WHERE account_id = ?2", params![s as i64, &a[..]]).unwrap();
            }
            let (mut eng, rt, _mer, _evr) = start(&o.dirs[0], vault, t, 353 + i as u64);
            for _ in 0..3 {
                eng.tick(t);
                eng.commit_and_release();
            }
            let live = eng.live.as_ref().unwrap();
            assert_eq!(live.dev.active_session(&a, &cd).is_some(), created.is_some(), "start {i}");
            to_a.push(outbox(&live.store).iter().filter(|(_, x, _)| x.as_deref() == Some(&a[..])).count());
            vault = kill(eng);
            drop(rt);
        }
        assert_eq!(to_a[..3], [0, 0, 0], "no traffic for the expired record");
        assert!(to_a[3] > 0, "a record that has not run out is set up at the next start");
        cleanup(o, c);
    }

    /// Orch (7972740741, question 3): the commit that writes a setup fails for three ticks. The
    /// setup is not lost while its session stays: the next good commit writes both, sealed once,
    /// and the contact's device opens the setup. For the start check, and for a late record. A stop
    /// while the commit fails stores neither, so the next start sets up again.
    #[test]
    fn a_setup_whose_commit_fails_goes_with_the_next_good_commit() {
        let fail = "CREATE TEMP TRIGGER cs_fail BEFORE INSERT ON outbox BEGIN SELECT RAISE(ABORT, 'injected storage error'); END";
        for (i, name) in ["cs-fail-start", "cs-fail-late", "cs-fail-stop"].into_iter().enumerate() {
            let late = i == 1;
            let mut o = linked(name, 371);
            let mut c = contact(&mut o, name, 372);
            let (own, ca, cd) = (o.e.account_id, c.acc.account_id, c.acc.device.device_id);
            let now = T0 + 60_000;
            e_adds(&mut o, &c, now);
            let (mut c2, rec2, m2) = second_device(&mut c, 373, now);
            c2.known = known_devices(&c.store, &ca, &c2);
            let vault = vault_e(&mut o);
            let (mut eng, rt, _mer, _evr) = start(&o.dirs[0], vault, now, 374);
            eng.live.as_ref().unwrap().store.conn().execute_batch(fail).unwrap();
            if late {
                let ev = eng.ev.clone();
                let mut rng = TestRng::seeded(375);
                let live = eng.live.as_mut().unwrap();
                live.setup_check.clear();
                for (ct, bytes) in [(ctype::PREKEY, &rec2), (ctype::MANIFEST, &m2)] {
                    live.identity_op(IdOp::Control(ca, ct, zeroize::Zeroizing::new(bytes.clone()), Some(cd)), now, &mut rng, &ev);
                }
                eng.commit_and_release();
            }
            for _ in 0..3 {
                eng.tick(now);
                eng.commit_and_release();
            }
            let live = eng.live.as_ref().unwrap();
            assert!(outbox(&live.store).is_empty(), "{name}: nothing committed");
            let to = if late { c2.device_id } else { cd };
            let session = live.dev.active_session(&ca, &to);
            assert!(session.is_some(), "{name}: control: the session is in memory");
            let (mut eng, rt) = if i == 2 {
                let vault = kill(eng);
                drop(rt);
                let (eng, rt, _mer, _evr) = start(&o.dirs[0], vault, now, 376);
                assert_eq!(eng.live.as_ref().unwrap().dev.active_session(&ca, &to), None, "{name}: a stop stored no session without its setup");
                (eng, rt)
            } else {
                eng.live.as_ref().unwrap().store.conn().execute_batch("DROP TRIGGER cs_fail").unwrap();
                (eng, rt)
            };
            // storage works again; another thing to commit does not store the session alone
            eng.live.as_mut().unwrap().dirty = true;
            eng.commit_and_release();
            eng.tick(now);
            eng.commit_and_release();
            let live = eng.live.as_ref().unwrap();
            if i != 2 {
                assert_eq!(live.dev.active_session(&ca, &to), session, "{name}: set up once");
            }
            let rows = outbox(&live.store);
            let n = rows_to(&rows, &ca, &to);
            let dev = if late { &mut c2 } else { &mut c.dev };
            for (env, _, _) in rows.iter().filter(|(_, a, d)| a.as_deref() == Some(&ca[..]) && d.as_deref() == Some(&to[..])) {
                c.tag += 1;
                dev.deliver(c.tag, env, now, &mut o.rng);
            }
            assert!(dev.active_session(&own, &o.e.device.device_id).is_some(), "{name}: the setup reaches the contact's device");
            eng.tick(now);
            eng.commit_and_release();
            assert_eq!(rows_to(&outbox(&eng.live.as_ref().unwrap().store), &ca, &to), n, "{name}: once");
            let _ = kill(eng);
            drop(rt);
            cleanup(o, c);
        }
    }

    /// The lead's review of the op kinds (orch, 8005479761): an own other device adds C, which is a
    /// contact here already, with a newer manifest of C's: C lost device C1 and has C2 now. The op
    /// does here what the manifest itself would do: C1's session goes from memory too, or the next
    /// commit would write it back; so do its rows; what C1 never acknowledged goes to C2; and a
    /// request that claimed to be C's device C2 is proven (M1a §6.9).
    #[test]
    fn a_contact_added_with_a_newer_manifest_drops_the_lost_device_here() {
        let mut o = linked("cs-lost", 381);
        let mut c = contact(&mut o, "cs-lost", 382);
        let (ca, cd) = (c.acc.account_id, c.acc.device.device_id);
        let now = T0 + 60_000;
        let (c2, rec2, m2) = second_device(&mut c, 383, now);
        let aks = account::own_aks(&c.store, &c.acc).unwrap();
        let (m1v, m1) = account::load_manifest(&c.store, &ca).unwrap().unwrap();
        account::accept_manifest(&mut o.store_e, &m1, Some(&ca), now).unwrap();
        account::accept_prekey(&mut o.store_e, &ca, &account::own_prekey_record(&c.store).unwrap(), now).unwrap();
        account::add_contact(&mut o.store_e, &ca, "Cee", &aks, now, &mut o.rng).unwrap();
        // C's manifest that revokes C1
        let listed = hp_identity::manifest::verify_manifest(&m2, Some(&ca)).unwrap();
        let entry = listed.devices.iter().find(|d| d.device_id == c2.device_id).unwrap().clone();
        let dh: [u8; 16] = hp_crypto::hash(&entry.dik_pub[..])[..16].try_into().unwrap();
        let aik = c.acc.aik(&c.store, &mut c.vault, &mut NoAuth).unwrap();
        let m3 = build_manifest(&aik.aik, vec![entry], vec![cd], m1v.version, 3, &mut o.rng).unwrap();
        // and a request in C's name from C2, not proven yet
        let p = [0xF3u8; 32];
        o.store_e
            .conn()
            .execute(
                "INSERT INTO contact (account_id, display_name, name_skeleton, verified, provisional, provisional_until_ms, claimed_device_id, claimed_dik_hash, added_ms, claimed_account_id) VALUES (?1, 'Cee', 'cee', 0, 1, ?2, ?3, ?4, 5, ?5)",
                params![&p[..], (now + 86_400_000) as i64, &c2.device_id[..], &dh[..], &ca[..]],
            )
            .unwrap();
        // N adds C with that manifest, later than this device did (its op's counter is above E's)
        o.store_n.conn().execute("INSERT INTO sync_clock (id, counter) VALUES (1, 100) ON CONFLICT (id) DO UPDATE SET counter = 100", []).unwrap();
        account::accept_manifest(&mut o.store_n, &m3, Some(&ca), now).unwrap();
        account::accept_prekey(&mut o.store_n, &ca, &rec2, now).unwrap();
        account::add_contact(&mut o.store_n, &ca, "Cee", &aks, now + 1, &mut o.rng).unwrap();
        let ops: Vec<Vec<u8>> = syncstore::waiting(&o.store_n, &o.e.device.device_id).unwrap().into_iter().map(|w| w.op.expect("rebuilt").encode().unwrap().to_vec()).collect();
        let vault = vault_e(&mut o);
        let (mut eng, mut rt, _mer, _evr) = start(&o.dirs[0], vault, now + 2, 384);
        let ev = eng.ev.clone();
        let mut rng = TestRng::seeded(385);
        eng.tick(now + 2);
        eng.commit_and_release();
        let live = eng.live.as_mut().unwrap();
        assert!(live.dev.active_session(&ca, &cd).is_some(), "control: a session with C1");
        assert_eq!(live.dev.unproven().get(&p), Some(&ca), "control: the request is open");
        let asked = live.send_obj(&ca, ctype::TEXT, b"are you there?".to_vec(), now + 3, &mut rng).unwrap();
        live.dirty = true;
        eng.commit_and_release();
        assert!(rows_to(&outbox(&eng.live.as_ref().unwrap().store), &ca, &cd) > 0, "control: rows for C1");
        let live = eng.live.as_mut().unwrap();
        assert!(!ops.is_empty() && !live.manifest_not_queued() && live.repair.has_key(), "control: N's ops are taken: {}", ops.len());
        for op in ops {
            live.repair.heard(o.n.device.device_id, op);
        }
        live.repair_step(now + 4, &mut rng, &ev);
        live.dirty = true;
        eng.commit_and_release();
        for restart in [false, true] {
            if restart {
                let vault = kill(eng);
                let (e, r, _mer, _evr) = start(&o.dirs[0], vault, now + 5, 386);
                (eng, rt) = (e, r);
            }
            let live = eng.live.as_ref().unwrap();
            assert!(account::load_manifest(&live.store, &ca).unwrap().unwrap().1 == m3, "control: the op brought it");
            assert_eq!(live.dev.active_session(&ca, &cd), None, "restart {restart}: C1's session is gone here");
            let n: i64 = live.store.conn().query_row("SELECT count(*) FROM session WHERE peer_device_id = ?1", [&cd[..]], |r| r.get(0)).unwrap();
            assert_eq!(n, 0, "restart {restart}: and in the store");
            let rows = outbox(&live.store);
            assert_eq!(rows_to(&rows, &ca, &cd), 0, "restart {restart}: nothing waits for C1");
            assert!(rows_to(&rows, &ca, &c2.device_id) > 0, "restart {restart}: the setup goes to C2");
            let due: i64 = live
                .store
                .conn()
                .query_row(
                    "SELECT (SELECT count(*) FROM forward_out WHERE to_device = ?1 AND message_id = ?2) + (SELECT count(*) FROM outbox WHERE to_device = ?1 AND message_id = ?2)",
                    params![&c2.device_id[..], &asked[..]],
                    |r| r.get(0),
                )
                .unwrap();
            assert!(due > 0, "restart {restart}: what C1 never acknowledged goes to C2");
            assert!(live.dev.unproven().is_empty() && account::unproven(&live.store).unwrap().is_empty(), "restart {restart}: the request is proven");
        }
        let _ = kill(eng);
        drop(rt);
        cleanup(o, c);
    }

    /// Orch (7945099729, question 2): `SetSetting(DisplayName)` changes the account's name, in
    /// memory at once and after a restart, and on the other own device by the op.
    #[test]
    fn a_changed_display_name_is_the_accounts_name_on_both_own_devices() {
        use crate::api::{Command, Setting};
        let mut o = linked("cs-name", 361);
        let now = T0 + 60_000;
        let vault = vault_e(&mut o);
        let (mut eng, rt, _mer, _evr) = start(&o.dirs[0], vault, now, 362);
        assert_eq!(eng.live.as_ref().unwrap().account.display_name, "E", "control");
        eng.input(super::EngineInput::Command(1, Command::SetSetting(Setting::DisplayName("Eve two".into()))));
        eng.commit_and_release();
        assert_eq!(eng.live.as_ref().unwrap().account.display_name, "Eve two");
        let vault = kill(eng);
        drop(rt);
        let (eng, rt, _mer, _evr) = start(&o.dirs[0], vault, now + 1, 363);
        assert_eq!(eng.live.as_ref().unwrap().account.display_name, "Eve two", "after a restart");
        drop((eng, rt));
        // N's side: the op, then the effect as the engine applies it
        let hk = syncstore::hash_key(&o.store_n).unwrap().unwrap();
        let on = OwnDevices::load(&o.store_n, &o.n).unwrap();
        let mut mem = RepairMemory::default();
        let mut fx = Vec::new();
        for w in syncstore::waiting(&o.store_e, &o.n.device.device_id).unwrap() {
            let op = w.op.expect("rebuilt");
            fx.extend(syncstore::receive(&mut o.store_n, &hk, &on, &mut mem, o.e.device.device_id, &op.encode().unwrap(), None, now, &mut o.rng).unwrap().effects);
        }
        assert!(fx.contains(&Effect::SettingChanged), "{fx:?}");
        assert_eq!(Account::load(&o.store_n).unwrap().display_name, "Eve two", "N's account has the name");
        o.cleanup();
    }

    fn cleanup(o: Own, c: C) {
        let dir = c.dir.clone();
        drop(c);
        let _ = std::fs::remove_dir_all(&dir);
        o.cleanup();
    }

    #[test]
    fn n_sets_up_with_a_contact_e_added_and_they_exchange_messages() {
        let mut o = linked("cs-op", 301);
        let mut c = contact(&mut o, "cs-op", 302);
        let ca = c.acc.account_id;
        let now = T0 + 60_000;
        let fx = e_adds(&mut o, &c, now);
        assert!(fx.contains(&Effect::ContactAdded(ca)), "{fx:?}");
        assert!(fx.contains(&Effect::ContactPrekey(ca)), "{fx:?}");
        let own = o.e.account_id;
        let setups = contact_setups(&o.store_n, &own, &mut o.dev_n, &[ca], now, &mut o.rng);
        exchange(&mut o, &mut c, setups, now);
        // set up once: the check again finds nothing to do
        assert!(check_all(&mut o, now + 2).is_empty());
        cleanup(o, c);
    }

    #[test]
    fn after_a_restart_between_the_op_and_the_setup_the_start_check_sets_it_up() {
        let mut o = linked("cs-restart", 311);
        let mut c = contact(&mut o, "cs-restart", 312);
        let now = T0 + 60_000;
        e_adds(&mut o, &c, now);
        // N stops before the setup: its sessions are on disk, and it loads them again
        hp_session::store::commit_rows(&mut o.store_n, &mut o.dev_n, &[], now, &mut o.rng, |_| Ok(())).unwrap();
        let dik = XWingSecretKey::from_seed(SecretBytes::from_array(*o.n.device.dik.expose_seed()));
        let spk = account::own_spk_secret(&o.store_n, 1).unwrap().unwrap();
        o.dev_n = hp_session::store::load(&o.store_n, dik, 1, spk).unwrap().unwrap();
        set_held_prekeys(&o.store_n, &mut o.dev_n);
        let own = o.e.account_id;
        o.dev_n.known = known_devices(&o.store_n, &own, &o.dev_n);
        assert!(o.dev_n.active_session(&own, &o.e.device.device_id).is_some(), "the session with E came back");
        // the start check: every contact device without a session, no own device
        let setups = check_all(&mut o, now + 5);
        exchange(&mut o, &mut c, setups, now + 5);
        cleanup(o, c);
    }

    #[test]
    fn a_provisional_or_blocked_contact_gets_no_setup() {
        let mut o = linked("cs-none", 321);
        let c = contact(&mut o, "cs-none", 322);
        let ca = c.acc.account_id;
        let now = T0 + 60_000;
        e_adds(&mut o, &c, now);
        let own = o.e.account_id;
        o.store_n.conn().execute("UPDATE contact SET provisional = 1 WHERE account_id = ?1", [&ca[..]]).unwrap();
        assert!(contact_setups(&o.store_n, &own, &mut o.dev_n, &[ca], now, &mut o.rng).is_empty(), "provisional");
        assert!(check_all(&mut o, now).is_empty(), "provisional, at start");
        o.store_n.conn().execute("UPDATE contact SET provisional = 0 WHERE account_id = ?1", [&ca[..]]).unwrap();
        o.store_n.conn().execute("INSERT INTO blocklist (account_id, blocked_ms, source) VALUES (?1, 0, 1)", params![&ca[..]]).unwrap();
        assert!(check_all(&mut o, now).is_empty(), "blocked");
        assert!(contact_setups(&o.store_n, &own, &mut o.dev_n, &[ca], now, &mut o.rng).is_empty(), "blocked, by an op");
        assert!(o.dev_n.active_session(&ca, &c.acc.device.device_id).is_none());
        cleanup(o, c);
    }
}

/// M3 §6.7: when typing's frames leave.
#[cfg(test)]
mod typing_step_tests {
    use super::own_fixture::{B, BD, T0};
    use super::revoke_step_tests::{start, world};
    use super::*;
    use hp_crypto::test_rng::TestRng;

    const NOW: u64 = T0 + 60_000;

    /// They wait for the commit that stores the sessions' steps. After a failed commit, or a stop
    /// before it, nothing is out that shares its message key with the next message.
    #[test]
    fn typing_goes_out_after_its_commit() {
        let mut w = world("ty-commit", 216);
        let vault = std::mem::replace(&mut w.o.vault_e, hp_platform::InMemoryVault::new(&mut TestRng::seeded(1)));
        let (mut eng, rt, _mer, _evr) = start(&w.o.dirs[0], Box::new(vault), NOW, 3);
        let key = || SecretBytes::from_array([0x6B; 32]);
        eng.live.as_mut().unwrap().contacts.get_mut(&B).unwrap().tag_key = Some(key());
        // B has answered, so the session is established
        let own = (w.o.e.account_id, w.o.e.device.device_id);
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: NOW, parents: vec![], payload: b"hello".to_vec() };
        for e in w.dev_b.send_content(&own.0, &c, NOW, &mut w.o.rng).unwrap() {
            if let SEv::Emit { envelope, to: Some(t) } = e
                && (t.account, t.device) == own
            {
                let live = eng.live.as_mut().unwrap();
                live.dev.deliver(900_000 + live.next_tag, &envelope, NOW, &mut *eng.plat.rng);
                live.dirty = true;
            }
        }
        // a link whose other end listens for B's tag
        let mut b = Router::new(RouteParams::production(), NOW);
        b.step(RIn::SetSources { own: TagSource { tag_key: key(), device_id: BD }, duties: vec![] }, NOW, &mut w.o.rng);
        b.step(RIn::LinkUp { link: 7, frame: FrameSize::M, link_secret: [7; 32], uplink: false, metered: false }, NOW, &mut w.o.rng);
        eng.link(LinkEvent::Up { id: 7, peer: [7; 32], link_secret: [7; 32], rtt_ms: 1, metered: false, kind: hp_link::LinkKind::Lan, dialed: true }, NOW);
        // the `Flow` frames E sends until neither end has any more frames
        let mut flows = |eng: &mut Engine| {
            let mut n = 0;
            loop {
                eng.commit_and_release();
                let out = std::mem::take(&mut eng.live.as_mut().unwrap().tap);
                let mut any = !out.is_empty();
                for (_, pt) in out {
                    match Frame::decode(FrameSize::M, &pt).unwrap() {
                        Frame::Flow(_) => n += 1,
                        Frame::Control(c) if c.first() != Some(&hp_wire::route::CHANNEL_ROUTE) => {}
                        _ => {
                            b.step(RIn::Frame { link: 7, plaintext: pt }, NOW, &mut w.o.rng);
                        }
                    }
                }
                for o in b.step(RIn::Pull { link: 7, max_frames: 1000 }, NOW, &mut w.o.rng) {
                    if let ROut::Frame { plaintext, .. } = o {
                        any = true;
                        eng.link(LinkEvent::Frame { id: 7, plain: Box::new(plaintext[..].try_into().unwrap()) }, NOW);
                    }
                }
                if !any {
                    return n;
                }
            }
        };
        assert_eq!(flows(&mut eng), 0);
        let types = |eng: &mut Engine, on| eng.input(EngineInput::Command(1, Command::SetTyping { conv: api::ConvId(conv_of(&B)), on }));
        types(&mut eng, true);
        {
            let live = eng.live.as_mut().unwrap();
            assert!(live.tap.is_empty() && live.sync_frames.len() == 1, "held for the commit");
            live.store.conn().execute_batch("CREATE TEMP TRIGGER i1 BEFORE UPDATE ON main.session BEGIN SELECT RAISE(ABORT, 'injected'); END; CREATE TEMP TRIGGER i2 BEFORE INSERT ON main.session BEGIN SELECT RAISE(ABORT, 'injected'); END").unwrap();
        }
        eng.commit_and_release();
        eng.live.as_ref().unwrap().store.conn().execute_batch("DROP TRIGGER i1; DROP TRIGGER i2").unwrap();
        assert_eq!(flows(&mut eng), 0, "a failed commit has sent nothing");
        types(&mut eng, false);
        assert_eq!(flows(&mut eng), 1, "control");
        drop((eng, rt));
        w.o.cleanup();
    }
}
