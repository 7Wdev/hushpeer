//! The router state machine (spec §4, §6–§11): contact procedure, forwarding, transmit order,
//! mix-like delay, stores and acks. Pure: time and randomness are arguments.

use std::collections::{BTreeMap, BTreeSet, HashMap, VecDeque};

use hp_crypto::{hash, postage_bits, tag, SecretBytes, TagKind};
use hp_wire::route::{split, Bloom, Hello, Reassembly, RouteMsg, RoutePart};
use hp_wire::{Bundle, BundleKind, Frame, FrameSize};
use hp_wire::consts::{FIRST_SUMMARY_WAIT, INTEREST_BITS_MAX, INTEREST_BITS_PERIOD_MAX, LISTEN_TAGS_MAX, REFUSED_BATCH, REFUSED_MAX};
use rand_core::CryptoRng;

use crate::filter::{bloom_build, bloom_filled, bloom_honest, bloom_test, link_salt, positions, positions_with, salt_key, BitFilter, HeardSketch};
use crate::params::{CopyBack, RouteParams};
use crate::store::{Admit, AckTable, AnchorQuotas, From, GossipTable, Held, Quotas, StoreKind, Stores, Who, STORE_ROOM};

pub type LinkId = u64;

/// `(class, priority, own_traffic_first, −postage_bits, expiry, shuffle)` (spec §8.1).
type SortKey = (u8, u8, u8, i16, u32, u64);

/// The oracle's lookup: online devices registered for a tag that do not hold the bundle.
pub type OracleLookup<'a> = dyn FnMut(&[u8; 8], &[u8; 16]) -> Vec<u32> + 'a;

/// Forwarding case (spec §7.2).
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Case {
    D,
    Dp,
    L,
    G,
    R,
    F,
}

impl Case {
    fn class(self) -> u8 {
        match self {
            Case::D | Case::Dp => 0,
            Case::L => 1,
            Case::G => 2,
            Case::R => 3,
            Case::F => 4,
        }
    }
}

/// A device's own tag source. Holds a secret, so it is neither `Clone` nor `Debug`.
pub struct TagSource {
    pub tag_key: SecretBytes<32>,
    pub device_id: [u8; 16],
}

/// A served owner (spec §7.6). Holds secrets, so it is neither `Clone` nor `Debug`.
pub struct MailboxDuty {
    pub owner_tag_key: SecretBytes<32>,
    pub mbox_key: SecretBytes<32>,
    pub owner_devices: Vec<[u8; 16]>,
}

/// (h) How long a bundle sent on a link is not offered there again without a newer summary
/// (orchestrator decision; an implementation constant of the as-built router, not HLD §17).
const SENT_SINCE_EXPIRY_MS: u64 = 5_000;

pub enum Input {
    Tick,
    LinkUp { link: LinkId, frame: FrameSize, link_secret: [u8; 32], uplink: bool, metered: bool },
    LinkDown { link: LinkId },
    /// A received frame plaintext.
    Frame { link: LinkId, plaintext: Vec<u8> },
    /// Take up to `max_frames` frames to send on `link`. (`LinkUp`'s `uplink` and `metered` are
    /// this device's own capabilities, announced in `Hello`.)
    Pull { link: LinkId, max_frames: usize },
    Own { bundle: Bundle, ack_secret: Option<[u8; 16]> },
    /// M5a: `Own` after a restart, for a bundle built before it: with what [`PersistChange::Own`]
    /// last said of it, so that it goes on as a relay's copy does; `None` if it said nothing (then
    /// no stranger had it, or the relay store has lost its last changes, as after a power cut).
    OwnAgain { bundle: Bundle, ack_secret: Option<[u8; 16]>, kept: Option<OwnKept> },
    /// M4 §15.15 ("send first, stamp later"; provisional for orch): an own bundle without
    /// postage, for the contact device at the other end of `link` (a link in the bound set). It
    /// goes out by case D on `link` only: never on another link, never uplinked, carried or
    /// sprayed, never to the oracle. `Stamp` makes it an ordinary own bundle. Given again for
    /// another bound link (M5a: a content chunk to an account tag, one link per device of the
    /// account), it goes by D on each of its links.
    OwnDirect { bundle: Bundle, ack_secret: Option<[u8; 16]>, link: LinkId },
    /// M4 §15.15: the postage nonce of an own direct bundle (the `bundle_id` does not cover the
    /// nonce, so the id stays). A nonce below the minimum is ignored.
    Stamp { bundle_id: [u8; 16], nonce: [u8; 8] },
    /// M4 §15.15: the links authenticated as a contact's device (each end showed, inside the
    /// end-to-end session, that it holds the link's secret). A bundle for this device without
    /// postage is taken only from one of them, and they bypass the per-neighbour token bucket
    /// (ALGORITHMS §6, M2 §10.4). Replaces the set.
    SetBoundLinks(Vec<LinkId>),
    /// M4 §15.15: link `from` went down and `to` is now bound to the same contact device (a
    /// replacement link, e.g. after crossing dials): own direct bundles of `from` go on `to`.
    Repoint { from: LinkId, to: LinkId },
    /// `hp-session` decrypted a bundle handed over by `ToSession`.
    AckProduced { bundle_id: [u8; 16], ack_secret: Option<[u8; 16]> },
    DecryptFailed { bundle_id: [u8; 16] },
    SetSources { own: TagSource, duties: Vec<MailboxDuty> },
    /// Fixed tags this device also listens for, beyond its own and its duties' (M3 §5.6: an
    /// inviter's invite tag; a joiner's LAN invite-bundle tag and reply tag). Replaces the set.
    SetExtraTags(Vec<[u8; 8]>),
    /// (g) Tags whose bundles are meant for several recipients (invite bundles on a LAN bundle
    /// tag): a consumed one stays in the relay store for the other recipients instead of being
    /// released.
    SetSharedTags(Vec<[u8; 8]>),
    /// M4 §6.1 (anchor): tags this device serves for its anchor clients, one entry for each client
    /// of a tag.
    /// They enter the interest filter, so senders hand such bundles over by case D; they are not
    /// this device's own. Bundles on them are held (`StoreKind::Anchor`, within
    /// `ANCHOR_HOLD_QUOTA` per client, outside the relay quota) and go on to each client of their
    /// tags by case D only, until their ack or their expiry.
    /// Replaces the set; held bundles move between the relay store and the client's holds.
    SetServedTags(Vec<Served>),
    /// M4 §6.3 (anchor): the served tags that carry a reserved hold (cached invites). Bundles on
    /// each are held apart from the client's quota (`StoreKind::Reserved`), within
    /// `INVITE_TAG_QUOTA` per tag, evicting by postage bits, then age (N7). Replaces the set.
    SetReservedTags(Vec<[u8; 8]>),
    /// M4 §6.1: the client key (as in `Served`) of the device at the other end of `link`, or
    /// `None`. An anchor's holds go by case D only on a link to their client.
    SetLinkClient { link: LinkId, client: Option<u64> },
    /// M4 §6.2, address privacy: tags that enter the interest filter only on `links` (a
    /// publicly reachable inviter's reusable invite tags, shown only to its own anchors). They
    /// must also be listen tags (extra tags) for bundles on them to be taken.
    SetPrivateTags { tags: Vec<[u8; 8]>, links: Vec<LinkId> },
    /// M4 §6.2 (anchor): a revoked invite. Held relay copies whose first tag is one of these are
    /// purged (the requests held for it); own bundles are kept.
    DropTags(Vec<[u8; 8]>),
    /// M5a §3.2: own bundles for a device its account dropped (lost or stolen). They are
    /// removed from the store and never offered again; a copy already handed on is out of reach.
    DropOwn(Vec<[u8; 16]>),
    /// The contribution level of the policy engine (M3 §5.8).
    SetContribution(Contribution),
    /// A bundle received over the internet oracle (spec §12.6).
    OracleBundle { bundle: Bundle },
    /// The recipient's ack for a bundle this device handed over through the oracle.
    OracleAck { ack_secret: [u8; 16] },
    /// A bundle of the persisted relay store, at start (M3 spec §5.2). `mailbox` is the owner
    /// index of a mailbox copy; an index without a current duty restores as a relay copy.
    Restore { blob: Vec<u8>, mailbox: Option<usize> },
}

/// One change of the persisted relay store (M3 spec §5.2), from [`Router::persist_changes`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PersistChange {
    /// Store `blob` (see [`Router::persist_changes`]) under `id`; `mailbox` as for `Restore`.
    Put { id: [u8; 16], mailbox: Option<usize>, expires_ms: u64, blob: Vec<u8> },
    Remove { id: [u8; 16], mailbox: Option<usize> },
    /// M5a: what to keep of an own bundle that went to a stranger, for `Input::OwnAgain`; `None` when
    /// the bundle has ended.
    Own { id: [u8; 16], kept: Option<OwnKept> },
}

/// M5a: what a restart must not forget of an own bundle once a stranger had it (HLD §9, origin
/// ambiguity): as much as the relay store keeps of a relay's. Before, its author came back with all
/// copies and a relay with those it had left, and a neighbour of both could tell.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwnKept {
    /// When it first went to a stranger.
    pub given_ms: u64,
    pub copies: u8,
    /// `Held::handed_on`.
    pub handed_on: bool,
    pub place: OwnPlace,
}

/// M5a: where an own bundle is that a stranger had.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OwnPlace {
    Held,
    /// Kept for its recipient alone: its 72 h are over (§5.3).
    Aside,
    /// A full store dropped it, as it does a relay's: only its ack or its header's end is awaited.
    Dropped,
}

#[derive(Debug)]
pub enum Output {
    Frame { link: LinkId, plaintext: Vec<u8> },
    ToSession { envelope: Box<[u8; 408]>, bundle_id: [u8; 16], hops_left: u8 },
    Event(RouteEvent),
}

#[derive(Debug, Clone)]
pub enum RouteEvent {
    /// `focus`: for case F, the sender's and the peer's recency over the tags focus used, and the
    /// slot of the tag that gave the peer's recency (0 = device tag, 1–3 = mailbox tags).
    Transfer { bundle_id: [u8; 16], case: Case, link: LinkId, hops_left: u8, focus: Option<(u8, u8, u8)> },
    Received { bundle_id: [u8; 16], link: Option<LinkId> },
    Refused { bundle_id: [u8; 16], reason: &'static str },
    Evicted { bundle_id: [u8; 16] },
    Purged { bundle_id: [u8; 16] },
    AckRequests { n: usize },
    AckVerified { n: usize },
    AckPushed { n: usize },
    /// A peer's interest filter with `bits` bits set was too full to count (M5a, ALGORITHMS §1).
    InterestIgnored { link: LinkId, bits: u32 },
    MsgSent { msg_type: u8, bytes: usize },
    /// The peer broke the route channel on `link` (M2 §6.1: a gap or a repeat in a message's
    /// parts). The router has dropped the link; the caller closes it.
    LinkFailed { link: LinkId },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Mine {
    OwnDevice,
    OwnAccount,
    Mailbox(usize),
}

/// M4 §6.1: a tag an anchor serves, and the client it serves it for (an opaque key the caller
/// chooses; equal for all the tags of one client).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Served {
    pub tag: [u8; 8],
    pub client: u64,
}

/// The contribution level (ALGORITHMS §8; M3 spec §5.8), as far as the router acts on it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Contribution {
    /// All cases (also "signalling and holding", and roaming: LAN and radio are local).
    #[default]
    Full,
    /// Own traffic only: no carriage of others' bundles (R, F, L, G, D of foreign bundles), no
    /// mailbox hand-over (D′), new foreign bundles refused; held ones are kept.
    Paused,
}

#[derive(Default)]
struct Peer {
    hello: Option<Hello>,
    interest: Option<(u64, BitFilter)>,
    summary: Option<Bloom>,
    /// When the peer's summary vector arrived (an own bundle created later cannot be in it).
    summary_ms: u64,
    sketch: Option<(Vec<(u64, BitFilter)>, u64)>,
    reach: Option<BitFilter>,
    ack_offer: Option<Bloom>,
}

struct Link {
    frame: FrameSize,
    salt: SecretBytes<32>,
    uplink: bool,
    metered: bool,
    peer: Peer,
    out: VecDeque<Vec<u8>>,
    seq: u16,
    reasm: Reassembly,
    d_queue: VecDeque<[u8; 16]>,
    /// When the link came up.
    up_ms: u64,
    /// M5a: what contact step 4 has for the peer that was there before the link, until the peer's
    /// first summary has come or `FIRST_SUMMARY_WAIT` is over (`first_waits`, `end_first_wait`).
    first_wait: VecDeque<[u8; 16]>,
    own_q: VecDeque<([u8; 16], Case)>,
    oth_q: VecDeque<([u8; 16], Case)>,
    /// M4c decision 5: the own case-R bundles of this link's last plan (spray copies). An own
    /// bundle queued later goes ahead of them (`place_own`).
    planned_r: BTreeSet<[u8; 16]>,
    next_own: bool,
    /// M2 §4.4: how many more commits an `AckRequest` may name on this link.
    requests: Bucket,
    tokens_milli: u64,
    tokens_at: u64,
    /// M4 §6.1: the peer's token bucket for bundles from this router, as far as this router can
    /// tell (the same burst and rate, full when the link came up, less each bundle sent).
    peer_tokens_milli: u64,
    peer_tokens_at: u64,
    /// M4 §15.21: an anchor's holds sent on this link at least once. Until then the peer's
    /// summary does not hold a hold back: its Bloom salt is fixed for the link, so a false positive
    /// for a hold that came before the link would last as long as the link, and the client would
    /// never get it.
    anchor_sent: BTreeSet<[u8; 16]>,
    last_reeval: u64,
    /// Summaries sent on this link (`queue_summary` changes their size with it).
    summaries: u8,
    last_reach: u64,
    reach_sent: Option<BitFilter>,
    interest_period: u64,
    /// M5a: the bits of the filters taken from this peer, together, by their salt period.
    interest_seen: Vec<(u64, BitFilter)>,
    ack_version: u64,
    wanted_sketch: bool,
    plan_pending: bool,
    /// F1: bundle ids announced in `GatewayIds` on this link (sent), and received from the peer.
    announced: BTreeSet<[u8; 16]>,
    /// (e) Bundles sent on this link since the peer's last summary vector: not sent again until a
    /// newer summary arrives.
    /// (h) with the time each was sent: an entry expires after `SENT_SINCE_EXPIRY_MS`.
    sent_since: BTreeMap<[u8; 16], u64>,
    /// M4 §15.15: bundles for the peer held back only by its summary vector (`decide_why`),
    /// decided again when its next summary arrives instead of at the next re-evaluation.
    summary_held: BTreeSet<[u8; 16]>,
    /// M4 §7.1: bundles refused on this link for want of tokens, to be named in `Refused`.
    refused_out: Vec<[u8; 16]>,
    refused_sent_ms: u64,
    gateway_in: BTreeSet<[u8; 16]>,
    /// F2 diagnostics: the peer's exact held ids, and its timestamped sketch (cur, prev).
    diag_peer_ids: Option<std::collections::HashSet<[u8; 16]>>,
    diag_peer_tbf: Option<(Vec<u16>, Vec<u16>)>,
}

/// M4 deferred delete: copies handed to `link` by L, F or R, not yet confirmed by its summary.
/// `whole` holds the sender's entry as it was when the handover took its last copies (L, F; it
/// stays held with 0 copies, M5a).
struct Handed {
    link: LinkId,
    id: [u8; 16],
    give: u8,
    whole: Option<Held>,
    case: Case,
}

impl Handed {
    /// M5a: whether these were the holder's last copies, of which one comes back when the link ends
    /// before the peer confirmed them.
    fn comes_back(&self, p: &RouteParams) -> bool {
        p.m5_stays
            && match p.m5_copy_back {
                CopyBack::Never => false,
                CopyBack::L => self.case == Case::L,
                CopyBack::Both => matches!(self.case, Case::L | Case::F),
            }
    }
}

/// `Router::persisted` and `Router::persisted_own`.
type Persisted = (BTreeMap<[u8; 16], (u8, Option<usize>, u32)>, BTreeMap<[u8; 16], OwnKept>);

pub struct Router {
    p: RouteParams,
    stores: Stores,
    acks: AckTable,
    own_secrets: BTreeMap<[u8; 8], [u8; 16]>,
    pending_session: BTreeMap<[u8; 16], Held>,
    links: BTreeMap<LinkId, Link>,
    own: Option<TagSource>,
    extra: Vec<[u8; 8]>,
    /// M4 §6.1: tags served for anchor clients, with the clients of each (M5a: several, since own
    /// devices share their account's tags).
    served: BTreeMap<[u8; 8], BTreeSet<u64>>,
    /// M4 §6.3: see `Input::SetReservedTags`.
    reserved: BTreeSet<[u8; 8]>,
    /// M4 §6.1: the client key (as in `Served`) of the device at the other end of each link that
    /// has one (`Input::SetLinkClient`): an anchor's holds go by case D on their client's link only.
    link_client: BTreeMap<LinkId, u64>,
    /// M4 §6.2: see `Input::SetPrivateTags`; `interest_private` is the filter with them.
    private: Vec<[u8; 8]>,
    private_links: Vec<LinkId>,
    interest_private: BitFilter,
    /// M4 §6.2: own bundles on a private tag that arrived over a non-private link. They are
    /// treated as foreign relay copies (carried like any carrier would) and reach this device's
    /// session only when handed over a private link, so the sender cannot tie the delivery (the
    /// ack's timing) to its link to this device.
    cloaked: BTreeSet<[u8; 16]>,
    /// (g) See `Input::SetSharedTags`.
    shared: BTreeSet<[u8; 8]>,
    /// (f) Foreign bundles stored and not yet decided: (eligible at, id).
    arrived: Vec<(u64, [u8; 16])>,
    /// What the relay store last persisted: id → (copies, mailbox owner, stored expiry).
    persisted: BTreeMap<[u8; 16], (u8, Option<usize>, u32)>,
    /// The same for own bundles that went to a stranger.
    persisted_own: BTreeMap<[u8; 16], OwnKept>,
    /// Both as they were before the last `persist_changes`, for `persist_failed`.
    persisted_before: Option<Persisted>,
    contribution: Contribution,
    duties: Vec<MailboxDuty>,
    mine: HashMap<[u8; 8], Mine>,
    /// Owner device tags, 31 epochs: tag → (duty, device index).
    duty_dev: HashMap<[u8; 8], (usize, usize)>,
    /// Owner account tags, 31 epochs: tag → duty.
    duty_acct: HashMap<[u8; 8], usize>,
    /// Current-epoch owner device tags: (duty, device) → tag.
    duty_cur: BTreeMap<(usize, usize), [u8; 8]>,
    tags_epoch: u64,
    period: u64,
    interest: BitFilter,
    sketch: HeardSketch,
    salts: BTreeMap<u64, SecretBytes<32>>,
    now_ms: u64,
    /// Links whose transfer plan must be built at the next pull (it draws shuffle keys).
    plan_needed: BTreeSet<LinkId>,
    /// E1: pushed acks that matched nothing held yet.
    gossip: GossipTable,
    /// F2 (5) diagnostic: the spike's timestamped sketch, cur and prev per salt hour.
    tbf_cur: Vec<u16>,
    tbf_prev: Vec<u16>,
    tbf_period: u64,
    /// E2: bundles this carrier has G'd, by `bundle_id` (once per carrier).
    uplinked_ids: BTreeSet<[u8; 16]>,
    /// G1: bundle_ids released by a transfer, with the time (listed in the summary vector).
    released: BTreeMap<[u8; 16], u64>,
    /// M4 deferred delete (C2): copies handed over by L, F or R that the peer has not yet
    /// confirmed in a newer summary. Restored when it does not list them, or when the link ends.
    handed: Vec<Handed>,
    /// M4 §15.15: own bundles without postage → the bound links they may go out on (case D);
    /// more than one for a content chunk to an account tag (M5a, one per device of the account).
    direct: HashMap<[u8; 16], BTreeSet<LinkId>>,
    /// M2 §4.4: how many more commits an `AckRequest` may name on all links that are not bound.
    requests: Bucket,
    /// M5a: how long a bundle has waited for the first summary of links that ended before it came, so
    /// that links which keep ending early do not hold it for ever.
    waited: BTreeMap<[u8; 16], u64>,
    /// M5a: random bytes of this router's own, of which the padding of its filters is made
    /// (`bloom_filled`). No peer may know them, or it could take the padding off.
    pad: [u8; 16],
    /// M4 §15.15: see `Input::SetBoundLinks`.
    bound: BTreeSet<LinkId>,
    /// M4 §15.15: bundles for this device without postage that arrived on a link not (yet) bound:
    /// (link, arrival, bundle). The contact's link binding may be in the same frame or the one
    /// before, still with the session; at most `PARK_MAX` per link for `PARK_MS`, then dropped.
    parked: Vec<(LinkId, u64, Bundle)>,
    /// M4 §15.15: bundles without postage handed to the session; a failure drops them.
    unstamped: BTreeSet<[u8; 16]>,
}

/// A number of things allowed at once, refilled over an hour.
#[derive(Clone, Copy, Debug)]
struct Bucket {
    /// In thousandths.
    left: u64,
    at_ms: u64,
}

impl Bucket {
    fn new(max: u32, now_ms: u64) -> Self {
        Self { left: u64::from(max) * 1000, at_ms: now_ms }
    }
    /// How many are allowed now, of at most `max` at once and in an hour.
    fn has(&mut self, max: u32, now_ms: u64) -> usize {
        let full = u64::from(max) * 1000;
        let more = now_ms.saturating_sub(self.at_ms).saturating_mul(full) / 3_600_000;
        if more > 0 {
            self.left = (self.left + more).min(full);
            self.at_ms = now_ms;
        }
        (self.left / 1000) as usize
    }
    fn take(&mut self, n: usize) {
        self.left = self.left.saturating_sub(n as u64 * 1000);
    }
}

/// Keeps `n` of `v`, drawn at random.
fn draw<T>(v: &mut Vec<T>, n: usize, rng: &mut dyn CryptoRng) {
    let n = n.min(v.len());
    for i in 0..n {
        let j = i + (rng.next_u64() % (v.len() - i) as u64) as usize;
        v.swap(i, j);
    }
    v.truncate(n);
}

/// M4 §15.15: how long, and how many per link, unstamped bundles wait for their link's binding.
const PARK_MS: u64 = 3_000;
const PARK_MAX: usize = 64;

fn epoch_of(ms: u64) -> u64 {
    ms / 86_400_000
}
fn period_of(ms: u64) -> u64 {
    ms / 3_600_000
}
fn min_of(ms: u64) -> u32 {
    (ms / 60_000) as u32
}

/// The copies that a stop would leave of a held bundle: it ends every link, so one whose hand-over is
/// not confirmed yet (`open`) has one again.
fn left(open: &BTreeSet<[u8; 16]>, id: &[u8; 16], h: &Held) -> u8 {
    // an anchor's hold that a client has had: a relay copy after a start, and not one to spread
    if !h.had.is_empty() {
        return 0;
    }
    if h.copies == 0 && open.contains(id) { 1 } else { h.copies }
}

impl Router {
    pub fn new(p: RouteParams, now_ms: u64) -> Self {
        let sketch = HeardSketch::new(now_ms / 1000, p.buckets, p.heard_bits_log2, p.bucket_s);
        let mut stores = Stores::default();
        stores.anchor_quotas = AnchorQuotas { client: p.anchor_hold_quota, tag: p.invite_tag_quota };
        let requests = Bucket::new(p.ack_requests_strangers, now_ms);
        Self {
            p,
            stores,
            acks: AckTable::default(),
            own_secrets: BTreeMap::new(),
            pending_session: BTreeMap::new(),
            links: BTreeMap::new(),
            own: None,
            duties: Vec::new(),
            mine: HashMap::new(),
            duty_dev: HashMap::new(),
            extra: Vec::new(),
            served: BTreeMap::new(),
            reserved: BTreeSet::new(),
            link_client: BTreeMap::new(),
            private: Vec::new(),
            private_links: Vec::new(),
            interest_private: BitFilter::new(15),
            cloaked: BTreeSet::new(),
            shared: BTreeSet::new(),
            arrived: Vec::new(),
            persisted: BTreeMap::new(),
            persisted_own: BTreeMap::new(),
            persisted_before: None,
            contribution: Contribution::Full,
            duty_acct: HashMap::new(),
            duty_cur: BTreeMap::new(),
            tags_epoch: u64::MAX,
            period: u64::MAX,
            interest: BitFilter::new(15),
            sketch,
            salts: BTreeMap::new(),
            now_ms,
            plan_needed: BTreeSet::new(),
            gossip: GossipTable::default(),
            tbf_cur: Vec::new(),
            tbf_prev: Vec::new(),
            tbf_period: u64::MAX,
            uplinked_ids: BTreeSet::new(),
            released: BTreeMap::new(),
            handed: Vec::new(),
            direct: HashMap::new(),
            requests,
            waited: BTreeMap::new(),
            pad: [0; 16],
            bound: BTreeSet::new(),
            parked: Vec::new(),
            unstamped: BTreeSet::new(),
        }
    }

    /// M4 §15.15: whether `id` is an own bundle still without postage.
    pub fn is_direct(&self, id: &[u8; 16]) -> bool {
        self.direct.contains_key(id)
    }

    /// M4 §15.15: whether `id`, handed to the session, arrived without postage.
    pub fn is_unstamped(&self, id: &[u8; 16]) -> bool {
        self.unstamped.contains(id)
    }

    /// M4 §15.19: bundles without postage waiting for `link`'s binding (`parked`).
    pub fn parked(&self, link: LinkId) -> usize {
        self.parked.iter().filter(|(l, _, _)| *l == link).count()
    }

    /// M4 §15.15: whether `link` counts as bound (`Input::SetBoundLinks`).
    pub fn is_bound(&self, link: LinkId) -> bool {
        self.bound.contains(&link)
    }

    pub fn params(&self) -> &RouteParams {
        &self.p
    }
    pub fn quotas(&self) -> Quotas {
        Quotas { own: self.p.own_quota, relay: self.p.relay_quota, mailbox_owner: self.p.mailbox_owner_quota, mailbox_total: self.p.mailbox_total_quota }
    }
    pub fn stores(&self) -> &Stores {
        &self.stores
    }
    pub fn acks(&self) -> &AckTable {
        &self.acks
    }
    /// Fill of the heard sketch's current bucket, percent.
    /// Held bundles and the copies kept of handed-over ones until their hand-over is confirmed (L,
    /// F), for occupancy metrics.
    pub fn occupancy(&self) -> (usize, usize) {
        (self.stores.held.len(), self.handed.iter().filter(|h| h.whole.is_some()).count())
    }

    pub fn sketch_fill_pct(&self) -> u32 {
        self.sketch.buckets.first().map(|(_, f)| f.fill_pct()).unwrap_or(0)
    }
    pub fn interest(&self) -> &BitFilter {
        &self.interest
    }
    pub fn sketch(&self) -> &HeardSketch {
        &self.sketch
    }
    pub fn holds(&self, id: &[u8; 16]) -> bool {
        self.stores.contains(id) || self.pending_session.contains_key(id)
    }
    /// M5a §5.3: whether an own bundle past its 72 h is kept for its recipient (case D) alone.
    pub fn keeps_for_recipient(&self, id: &[u8; 16]) -> bool {
        self.stores.aside.contains_key(id)
    }
    pub fn knows_ack(&self, commit: &[u8; 8]) -> bool {
        self.acks.contains(commit) || self.gossip.contains(commit)
    }
    pub fn gossip_len(&self) -> usize {
        self.gossip.len()
    }
    /// E3: commits of the held bundles not yet acknowledged (for the oracle's ack board).
    pub fn held_commits(&self) -> Vec<[u8; 8]> {
        let mut v: Vec<[u8; 8]> = self.stores.held.values().map(|h| h.commit()).filter(|c| !self.acks.contains(c)).collect();
        v.sort_unstable();
        v.dedup();
        v
    }
    /// The verified (or own produced) ack secret for `commit`, if held.
    pub fn ack_secret(&self, commit: &[u8; 8]) -> Option<[u8; 16]> {
        self.acks.secret(commit).or_else(|| self.gossip.secret(commit))
    }

    fn salt(&mut self, period: u64) -> SecretBytes<32> {
        if !self.salts.contains_key(&period) {
            if self.salts.len() > 8 {
                let first = *self.salts.keys().next().unwrap_or(&0);
                self.salts.remove(&first);
            }
            self.salts.insert(period, salt_key(period));
        }
        SecretBytes::from_array(*self.salts[&period].expose_secret())
    }

    // ------------------------------------------------------------------------ tags

    /// Rebuilds the tags of this device and its duties; returns this device's own tags that are
    /// new (for `take_newly_mine`).
    fn refresh_tags(&mut self, now_ms: u64) -> BTreeSet<[u8; 8]> {
        let e = epoch_of(now_ms);
        if e == self.tags_epoch {
            return BTreeSet::new();
        }
        let own = |m: &Mine| matches!(m, Mine::OwnDevice | Mine::OwnAccount);
        let before: BTreeSet<[u8; 8]> = self.mine.iter().filter(|(_, m)| own(m)).map(|(t, _)| *t).collect();
        self.tags_epoch = e;
        self.mine.clear();
        self.duty_dev.clear();
        self.duty_acct.clear();
        self.duty_cur.clear();
        let hold = self.p.hold_epochs;
        if let Some(own) = &self.own {
            for k in 0..hold {
                let ep = e.saturating_sub(k);
                self.mine.insert(tag(&own.tag_key, TagKind::Device(&own.device_id), ep), Mine::OwnDevice);
                self.mine.insert(tag(&own.tag_key, TagKind::Account, ep), Mine::OwnAccount);
            }
        }
        for (o, d) in self.duties.iter().enumerate() {
            for k in 0..hold {
                let ep = e.saturating_sub(k);
                self.mine.entry(tag(&d.mbox_key, TagKind::Mailbox, ep)).or_insert(Mine::Mailbox(o));
                self.duty_acct.insert(tag(&d.owner_tag_key, TagKind::Account, ep), o);
                for (i, dev) in d.owner_devices.iter().enumerate() {
                    self.duty_dev.insert(tag(&d.owner_tag_key, TagKind::Device(dev), ep), (o, i));
                }
            }
            for (i, dev) in d.owner_devices.iter().enumerate() {
                self.duty_cur.insert((o, i), tag(&d.owner_tag_key, TagKind::Device(dev), e));
            }
        }
        for t in &self.extra {
            self.mine.entry(*t).or_insert(Mine::OwnDevice);
        }
        self.period = u64::MAX;
        self.mine.iter().filter(|(t, m)| own(m) && !before.contains(*t)).map(|(t, _)| *t).collect()
    }

    /// A foreign bundle held before its tag became this device's goes to the session, as it would
    /// have on arrival. Before, it stayed a relay copy that this device's summary listed, so no
    /// peer offered it again: an invite's bundles that reached a joiner before it opened the
    /// invite were never opened, and its request never went (the reusable-invite test failed about
    /// one run in three). Also a bundle for the next epoch's tags that came early. As on arrival,
    /// one on a private tag from a link that is not private is cloaked instead (M4 §6.2).
    fn take_newly_mine(&mut self, new: &BTreeSet<[u8; 8]>, out: &mut Vec<Output>) {
        if new.is_empty() {
            return;
        }
        let ids: Vec<[u8; 16]> = self
            .stores
            .held
            .iter()
            .filter(|(id, h)| {
                h.from != From::Own
                    && matches!(h.store, StoreKind::Relay | StoreKind::Anchor(_) | StoreKind::Reserved(_))
                    && !self.cloaked.contains(*id)
                    && h.bundle.tags()[..4].iter().any(|t| new.contains(t))
                    && matches!(self.mine_of(&h.bundle), Some(Mine::OwnDevice | Mine::OwnAccount))
            })
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            let Some(h) = self.stores.held.get(&id) else { continue };
            if (matches!(h.from, From::Link(l) if !self.private_links.contains(&l)) || matches!(h.from, From::Gone(_))) && self.private.contains(&h.bundle.tags()[0]) {
                self.cloaked.insert(id);
                continue;
            }
            let Some(mut h) = self.stores.held.get(&id).cloned() else { continue };
            self.stores.remove(&id);
            h.place(StoreKind::Relay);
            let mut env = Box::new([0u8; 408]);
            if let hp_wire::Payload::Sealed(p) = h.bundle.payload() {
                env.copy_from_slice(&p[..]);
            }
            let hops_left = h.bundle.hops_left();
            self.pending_session.insert(id, h);
            out.push(Output::ToSession { envelope: env, bundle_id: id, hops_left });
        }
    }

    /// The exact current tags this device listens for (spec §3.1), for the oracle registry.
    pub fn listen_tags(&self) -> Vec<[u8; 8]> {
        let (mut v, duties) = self.listen_tags_apart();
        v.extend(duties);
        v
    }

    /// The device's own tags, and those of the owners it is a mailbox for.
    fn listen_tags_apart(&self) -> (Vec<[u8; 8]>, Vec<[u8; 8]>) {
        let e = self.tags_epoch;
        let mut v = Vec::new();
        if let Some(own) = &self.own {
            for k in 0..self.p.listen_epochs {
                let ep = e.saturating_sub(k);
                v.push(tag(&own.tag_key, TagKind::Device(&own.device_id), ep));
                v.push(tag(&own.tag_key, TagKind::Account, ep));
            }
        }
        v.extend_from_slice(&self.extra);
        let epochs = 0..self.p.listen_epochs;
        (v, self.duties.iter().flat_map(|d| epochs.clone().map(|k| tag(&d.mbox_key, TagKind::Mailbox, e.saturating_sub(k)))).collect())
    }

    /// Links whose peer's interest filter holds any of `tags` (M3 §6.7: a direct link to a device).
    /// M4 §6.1, sender: the first tag of each held own bundle that no current link's interest
    /// covers (its recipient is not on a link): the internet node looks up its anchor or holder.
    /// Not one handed over whole (M5a): no relay looks up a recipient.
    pub fn own_unlinked_tags(&self) -> Vec<[u8; 8]> {
        let mut v: Vec<[u8; 8]> = self.stores.held.values().filter(|h| h.acts_own()).map(|h| h.bundle.tags()[0]).collect();
        v.sort();
        v.dedup();
        v.retain(|t| self.links_for_tags(&[*t]).is_empty());
        v
    }

    pub fn links_for_tags(&self, tags: &[[u8; 8]]) -> Vec<LinkId> {
        self.links
            .iter()
            .filter(|(_, k)| {
                k.peer.interest.as_ref().is_some_and(|(p, f)| {
                    let s = salt_key(*p);
                    tags.iter().any(|t| f.contains(&positions_with(&s, t)))
                })
            })
            .map(|(l, _)| *l)
            .collect()
    }

    /// Queued transfers on a link: (contact-step-4 D queue, own plan, others' plan). Diagnostics.
    pub fn queued(&self, link: LinkId) -> (usize, usize, usize) {
        self.links.get(&link).map(|k| (k.d_queue.len() + k.first_wait.len(), k.own_q.len(), k.oth_q.len())).unwrap_or_default()
    }

    /// How many held bundles have a sending case on `link` now, and how many own ones are held.
    /// Diagnostics.
    pub fn sendable(&self, link: LinkId) -> (usize, usize) {
        let own = self.stores.held.values().filter(|h| h.from == From::Own).count();
        let n = self.stores.held.iter().filter(|(id, h)| self.decide(id, h, link, false).is_some()).count();
        (n, own)
    }

    /// Why each held own bundle has no sending case on `link` (diagnostics): the first failing
    /// check of `decide` for the D path.
    pub fn why_not(&self, link: LinkId) -> Vec<&'static str> {
        self.why_not_filtered(link, true)
    }

    /// As `why_not`, for every held bundle (diagnostics).
    pub fn why_not_all(&self, link: LinkId) -> Vec<&'static str> {
        self.why_not_filtered(link, false)
    }

    fn why_not_filtered(&self, link: LinkId, own_only: bool) -> Vec<&'static str> {
        let Some(k) = self.links.get(&link) else { return vec!["no link"] };
        let now = self.now_ms;
        let mut v = Vec::new();
        for (id, h) in &self.stores.held {
            if (own_only && h.from != From::Own) || self.decide(id, h, link, false).is_some() {
                continue;
            }
            let r = if k.sent_since.get(id).is_some_and(|t| now < t + SENT_SINCE_EXPIRY_MS) {
                "sent since summary"
            } else if self.acks.contains(&h.commit()) || self.gossip.contains(&h.commit()) {
                "acked"
            } else if h.stored_expiry_min <= min_of(now) {
                "expired"
            } else if now < h.eligible_at_ms {
                "not yet eligible"
            } else if k.peer.summary.as_ref().is_some_and(|s| bloom_test(&k.salt, s, id)) {
                "in peer summary"
            } else if self.mine_held(id, &h.bundle).is_some() {
                "mine"
            } else if k.peer.interest.is_none() {
                "no peer interest"
            } else {
                "tag not in peer interest"
            };
            v.push(r);
        }
        v
    }

    /// The changes to the persisted relay store since the last call (M3 spec §5.2: the driver
    /// writes them in one relay transaction, **before the frames that show them leave**). Every held
    /// bundle except own ones (those live in the outbox) is persisted; a change of copies, store or
    /// time is a remove and a put. A stop ends every link, so a bundle without a copy whose hand-over
    /// is not confirmed yet is written with the copy it would have back then (M5a). Blob: `0x01 ‖ copies ‖ from_internet ‖
    /// stored_expiry_min (u32 BE) ‖ bundle (480 B)`.
    ///
    /// Of an own bundle that went to a stranger, what is left of it is written in the same
    /// transaction (`PersistChange::Own`), so that a stop at any moment takes from its author and
    /// from a relay the same.
    pub fn persist_changes(&mut self) -> Vec<PersistChange> {
        let mut v = Vec::new();
        let (now, own) = self.to_persist();
        for (id, p) in &self.persisted {
            if now.get(id) != Some(p) {
                v.push(PersistChange::Remove { id: *id, mailbox: p.1 });
            }
        }
        for (id, p) in &now {
            if self.persisted.get(id) != Some(p)
                && let Some(h) = self.stores.held.get(id)
            {
                let mut blob = Vec::with_capacity(7 + 480);
                blob.push(1);
                blob.push(p.0);
                blob.push(u8::from(h.from == From::Internet));
                blob.extend_from_slice(&h.stored_expiry_min.to_be_bytes());
                blob.extend_from_slice(&h.bundle.encode()[..]);
                v.push(PersistChange::Put { id: *id, mailbox: p.1, expires_ms: u64::from(h.stored_expiry_min) * 60_000, blob });
            }
        }
        for id in self.persisted_own.keys().filter(|id| !own.contains_key(*id)) {
            v.push(PersistChange::Own { id: *id, kept: None });
        }
        for (id, k) in &own {
            if self.persisted_own.get(id) != Some(k) {
                v.push(PersistChange::Own { id: *id, kept: Some(*k) });
            }
        }
        self.persisted_before = Some((std::mem::replace(&mut self.persisted, now), std::mem::replace(&mut self.persisted_own, own)));
        v
    }

    /// The last `persist_changes` could not be written: they come again with the next.
    pub fn persist_failed(&mut self) {
        if let Some((relay, own)) = self.persisted_before.take() {
            self.persisted = relay;
            self.persisted_own = own;
        }
    }

    /// Whether `persist_changes` would return anything (cheap check of the held set).
    pub fn persist_pending(&self) -> bool {
        let open = self.unconfirmed();
        let mut n = 0;
        for (id, h) in &self.stores.held {
            let m = match h.store {
                StoreKind::Own => continue,
                StoreKind::Relay | StoreKind::Anchor(_) | StoreKind::Reserved(_) => None,
                StoreKind::Mailbox(o) => Some(o),
            };
            n += 1;
            if self.persisted.get(id) != Some(&(left(&open, id, h), m, h.stored_expiry_min)) {
                return true;
            }
        }
        n != self.persisted.len() || self.own_to_persist(&open) != self.persisted_own
    }

    /// What the relay store should hold now.
    fn to_persist(&self) -> Persisted {
        let open = self.unconfirmed();
        let now: BTreeMap<[u8; 16], (u8, Option<usize>, u32)> = self
            .stores
            .held
            .iter()
            .filter_map(|(id, h)| match h.store {
                StoreKind::Own => None,
                StoreKind::Relay | StoreKind::Anchor(_) | StoreKind::Reserved(_) => Some((*id, (left(&open, id, h), None, h.stored_expiry_min))),
                StoreKind::Mailbox(o) => Some((*id, (left(&open, id, h), Some(o), h.stored_expiry_min))),
            })
            .collect();
        (now, self.own_to_persist(&open))
    }

    fn own_to_persist(&self, open: &BTreeSet<[u8; 16]>) -> BTreeMap<[u8; 16], OwnKept> {
        let held = self.stores.held.iter().filter(|(_, h)| h.store == StoreKind::Own).map(|(id, h)| (id, h, OwnPlace::Held));
        let aside = self.stores.aside.iter().map(|(id, h)| (id, h, OwnPlace::Aside));
        let mut own: BTreeMap<[u8; 16], OwnKept> =
            held.chain(aside).filter_map(|(id, h, place)| h.given_ms.map(|given_ms| (*id, OwnKept { given_ms, copies: left(open, id, h), handed_on: h.handed_on, place }))).collect();
        own.extend(self.stores.dropped.iter().map(|(id, (_, given_ms, _))| (*id, OwnKept { given_ms: *given_ms, copies: 0, handed_on: true, place: OwnPlace::Dropped })));
        own
    }

    /// M5a: bundles whose last copies went over by L or F on a link that is still up, to a peer
    /// that has not confirmed them: the ones a link's end gives one copy back to.
    fn unconfirmed(&self) -> BTreeSet<[u8; 16]> {
        self.handed.iter().filter(|h| h.comes_back(&self.p)).map(|h| h.id).collect()
    }

    /// How long a relay keeps a foreign bundle that arrives at `now_ms` (M5a §5.3): until its header
    /// expiry, at most `BUNDLE_MAX_LIFETIME`. The header is never changed: `bundle_id` covers it.
    fn relay_until(&self, b: &Bundle, now_ms: u64) -> u32 {
        b.expiry().min(min_of(now_ms + self.p.relay_hold_ms))
    }

    fn restore(&mut self, blob: &[u8], mailbox: Option<usize>, now_ms: u64) {
        let [1, copies, internet, e0, e1, e2, e3, rest @ ..] = blob else { return };
        let Ok(b) = Bundle::decode(rest) else { return };
        let written_min = u32::from_be_bytes([*e0, *e1, *e2, *e3]);
        if written_min <= min_of(now_ms) {
            return;
        }
        let id = *b.bundle_id();
        let store = match mailbox {
            Some(o) if o < self.duties.len() => StoreKind::Mailbox(o),
            _ => StoreKind::Relay,
        };
        let seq = self.stores.next_seq();
        let pb = postage_bits(b.bundle_id(), b.postage_nonce()) as u8;
        // a restored bundle came over no current link
        let from = if *internet == 1 { From::Internet } else { From::Link(u64::MAX) };
        // M5a §5.3: a relay copy's time is the one written (never longer: a restart does not extend
        // it). A longer one was written for a hold, or by a mailbox whose duty is not here: a relay
        // copy now, for at most 72 h from this start. Its new time is written again
        // (`persisted` keeps the old one), so the next start does not extend it either
        let relay_until_min = written_min.min(self.relay_until(&b, now_ms));
        let stored_expiry_min = if store == StoreKind::Relay { relay_until_min } else { written_min };
        if stored_expiry_min <= min_of(now_ms) {
            return;
        }
        let h = Held { copies: *copies, store, stored_expiry_min, relay_until_min, from, arrival_seq: seq, eligible_at_ms: now_ms, uplinked: false, postage_bits: pb, handed: BTreeSet::new(), via_gateway: false, unsent: false, not_out: false, handed_on: false, given_ms: None, had: BTreeSet::new(), bundle: b };
        let copies = h.copies;
        let q = self.quotas();
        let mut ev = Vec::new();
        if let Admit::Stored = self.stores.admit(id, h, &q, &mut ev) {
            let m = if let StoreKind::Mailbox(o) = store { Some(o) } else { None };
            self.persisted.insert(id, (copies, m, written_min));
            // M5a: without a copy it is listed with the bundles given away; when it went is not
            // written down
            if copies == 0 && self.p.summary_released {
                self.released.insert(id, now_ms);
            }
        }
    }

    pub fn contribution(&self) -> Contribution {
        self.contribution
    }

    fn rebuild_interest(&mut self, period: u64) {
        // M5a: at most `LISTEN_TAGS_MAX`, so that a neighbour takes the filter: the own tags first,
        // then the owners', then the anchor clients' (an anchor refuses those that find no room)
        let (mut tags, duties) = self.listen_tags_apart();
        let room = |n: usize| if self.p.interest_limits { (LISTEN_TAGS_MAX as usize).saturating_sub(self.private.len() + n) } else { usize::MAX };
        tags.extend(duties.into_iter().chain(self.served.keys().copied()).take(room(tags.len())));
        if self.p.diag_no_account_in_filter
            && let Some(own) = &self.own
        {
            let e = self.tags_epoch;
            let acct: Vec<[u8; 8]> = (0..self.p.listen_epochs).map(|k| tag(&own.tag_key, TagKind::Account, e.saturating_sub(k))).collect();
            tags.retain(|t| !acct.contains(t));
        }
        tags.retain(|t| !self.private.contains(t));
        let salt = self.salt(period);
        let mut f = BitFilter::new(15);
        for t in &tags {
            for p in positions_with(&salt, t) {
                f.set(p);
            }
        }
        let mut fp = f.clone();
        for t in &self.private {
            for p in positions_with(&salt, t) {
                fp.set(p);
            }
        }
        self.interest = f;
        self.interest_private = fp;
        self.period = period;
    }

    /// `mine_of` for a held bundle: a cloaked one is foreign until handed over a private link.
    fn mine_held(&self, id: &[u8; 16], b: &Bundle) -> Option<Mine> {
        if self.cloaked.contains(id) { None } else { self.mine_of(b) }
    }

    fn mine_of(&self, b: &Bundle) -> Option<Mine> {
        b.tags()[..4].iter().find_map(|t| self.mine.get(t).copied())
    }

    /// M4 §6.1, §6.3 (anchor): where a foreign bundle on a served tag is held: on a reserved tag
    /// apart (`Reserved`), else in the holds of one of its clients (`Anchor`): the one it is charged
    /// to `now`, or the one with the most room, so that a client that shares a tag takes no room from
    /// another. `None`: not on a served tag.
    fn anchor_kind(&self, b: &Bundle, now: StoreKind) -> Option<StoreKind> {
        let first = b.tags()[..4].iter().find(|t| self.reserved.contains(*t) || self.served.contains_key(*t))?;
        if self.reserved.contains(first) {
            return Some(StoreKind::Reserved(*first));
        }
        let clients = self.hold_clients(b, StoreKind::Relay);
        if let StoreKind::Anchor(c) = now
            && clients.contains(&c)
        {
            return Some(now);
        }
        clients.into_iter().min_by_key(|c| (self.stores.anchor_bytes(*c), *c)).map(StoreKind::Anchor)
    }

    /// M4 §6.1: the clients a hold goes to: those of its reserved tag, or of all its served tags.
    fn hold_clients(&self, b: &Bundle, store: StoreKind) -> BTreeSet<u64> {
        match store {
            StoreKind::Reserved(t) => self.served.get(&t).cloned().unwrap_or_default(),
            _ => b.tags()[..4].iter().filter(|t| !self.reserved.contains(*t)).filter_map(|t| self.served.get(t)).flatten().copied().collect(),
        }
    }

    /// The device at the other end of `link`, for `Held::had`.
    fn who(&self, link: LinkId) -> Who {
        self.link_client.get(&link).map_or(Who::Link(link), |c| Who::Client(*c))
    }

    /// M4 §6.1: the sender of these holds has lost its link, or is back on another one: their acks go
    /// to the link it has.
    fn senders_move(&mut self, old: From, new: From) {
        let ids: Vec<[u8; 16]> = self.stores.held.iter().filter(|(_, h)| h.from == old && matches!(h.store, StoreKind::Anchor(_) | StoreKind::Reserved(_))).map(|(id, _)| *id).collect();
        for id in ids {
            self.stores.change(&id, |h| h.from = new);
        }
    }

    /// M4 §6.1, §6.3: after the served or reserved tags changed, each held foreign bundle moves
    /// to where it now belongs: a relay copy on a newly served tag into a client's holds, a
    /// hold whose tag is no longer served back into the relay store (as any relay's copy; one that a
    /// client has had without a copy, so that it is not carried on). One that does not fit where it
    /// belongs stays where it was.
    fn rehome(&mut self, out: &mut Vec<Output>) {
        let place = |r: &Router, id: &[u8; 16], h: &Held| if r.cloaked.contains(id) { None } else { r.anchor_kind(&h.bundle, h.store) }.unwrap_or(StoreKind::Relay);
        let moves: Vec<[u8; 16]> = self
            .stores
            .held
            .iter()
            .filter(|(_, h)| matches!(h.store, StoreKind::Relay | StoreKind::Anchor(_) | StoreKind::Reserved(_)))
            .filter(|(id, h)| place(self, id, h) != h.store)
            .map(|(id, _)| *id)
            .collect();
        let q = self.quotas();
        for id in moves {
            let Some(h) = self.stores.remove(&id) else { continue };
            // the room of each client changes with every one that moved before
            let want = place(self, &id, &h);
            let mut back = h.clone();
            let mut h = h;
            h.place(want);
            // M5a: a relay's bundle without a copy becomes its client's: it is held for it now
            h.copies = if h.had.is_empty() { h.copies.max(1) } else { 0 };
            let mut ev = Vec::new();
            if let Admit::Refused(_) = self.stores.admit(id, h, &q, &mut ev) {
                // its old place was just freed
                if matches!(back.store, StoreKind::Reserved(t) if !self.reserved.contains(&t)) {
                    back.place(StoreKind::Relay);
                }
                if let Admit::Refused(_) = self.stores.admit(id, back, &q, &mut ev) {
                    ev.push(id);
                }
            }
            for e in ev {
                out.push(Output::Event(RouteEvent::Evicted { bundle_id: e }));
            }
        }
    }

    // ------------------------------------------------------------------------ step

    pub fn step(&mut self, input: Input, now_ms: u64, rng: &mut dyn CryptoRng) -> Vec<Output> {
        self.now_ms = now_ms;
        let mut out = Vec::new();
        match input {
            Input::Tick => self.tick(now_ms, &mut out),
            Input::SetSources { own, duties } => {
                self.own = Some(own);
                self.duties = duties;
                self.tags_epoch = u64::MAX;
                self.tick(now_ms, &mut out);
            }
            Input::SetExtraTags(tags) => {
                // only a change rebuilds the tags and the interest filter: an unchanged set sent
                // again (the engine refreshes after every identity step) re-sent the interest to
                // every link, and each peer answered by offering all its case-D bundles again,
                // most of them already received (first contact: 30–55 duplicates per side, whose
                // tokens delayed the bundles still missing by 4 s; M4 latency pass, stand-in
                // 2026-12-03; provisional for orch)
                if tags != self.extra {
                    self.extra = tags;
                    self.tags_epoch = u64::MAX;
                    self.tick(now_ms, &mut out);
                }
            }
            Input::SetSharedTags(tags) => self.shared = tags.into_iter().collect(),
            Input::SetServedTags(tags) => {
                let mut served: BTreeMap<[u8; 8], BTreeSet<u64>> = BTreeMap::new();
                for s in tags {
                    served.entry(s.tag).or_default().insert(s.client);
                }
                self.served = served;
                self.rehome(&mut out);
                // each peer answers the new filter with its summary, and is then given what is held on
                // a tag that is new for it
                self.period = u64::MAX;
                self.tick(now_ms, &mut out);
            }
            Input::SetReservedTags(tags) => {
                self.reserved = tags.into_iter().collect();
                self.rehome(&mut out);
            }
            Input::SetPrivateTags { tags, links } => {
                if tags != self.private || links != self.private_links {
                    self.private = tags;
                    self.private_links = links;
                    self.period = u64::MAX;
                    self.tick(now_ms, &mut out);
                }
            }
            Input::DropTags(tags) => {
                let gone: Vec<[u8; 16]> = self.stores.held.iter().filter(|(_, h)| h.from != From::Own && tags.contains(&h.bundle.tags()[0])).map(|(id, _)| *id).collect();
                for id in gone {
                    self.stores.remove(&id);
                    out.push(Output::Event(RouteEvent::Purged { bundle_id: id }));
                }
            }
            Input::DropOwn(ids) => {
                for id in ids {
                    self.direct.remove(&id);
                    self.handed.retain(|h| h.id != id);
                    if self.stores.held.get(&id).is_some_and(|h| h.from == From::Own) {
                        self.stores.remove(&id);
                        out.push(Output::Event(RouteEvent::Purged { bundle_id: id }));
                    }
                    if self.stores.aside.remove(&id).is_some() | self.stores.dropped.remove(&id).is_some() {
                        out.push(Output::Event(RouteEvent::Purged { bundle_id: id }));
                    }
                }
            }
            Input::Restore { blob, mailbox } => self.restore(&blob, mailbox, now_ms),
            // M4 §7.2: a re-queue of all held bundles on resuming from Paused was tried and
            // reverted (no measurable gain; the paused-relay test failed 2/8 with it, 1/9 without)
            Input::SetContribution(c) => {
                let was_paused = self.contribution == Contribution::Paused;
                self.contribution = c;
                // M4 (C2): a change into or out of Paused is announced in a new Hello
                if self.p.m4_announce_full && was_paused != (c == Contribution::Paused) {
                    let links: Vec<LinkId> = self.links.keys().copied().collect();
                    for l in links {
                        self.queue_hello(l, now_ms);
                    }
                }
            }
            Input::LinkUp { link, frame, link_secret, uplink, metered } => {
                // once, so that a peer cannot tell the padding by what changes
                if self.pad == [0; 16] {
                    rng.fill_bytes(&mut self.pad);
                }
                self.link_up(link, frame, &link_secret, uplink, metered, now_ms);
            }
            Input::SetLinkClient { link, client } => {
                match client {
                    Some(c) => {
                        self.link_client.insert(link, c);
                        self.senders_move(From::Gone(c), From::Link(link));
                    }
                    None => drop(self.link_client.remove(&link)),
                }
                // the holds for this client can go now
                let ids: Vec<[u8; 16]> = self.stores.held.iter().filter(|(_, h)| matches!(h.store, StoreKind::Anchor(_) | StoreKind::Reserved(_))).map(|(id, _)| *id).collect();
                if !ids.is_empty() && self.links.contains_key(&link) {
                    self.requeue(link, ids);
                }
            }
            Input::LinkDown { link } => {
                if let Some(c) = self.link_client.remove(&link) {
                    self.senders_move(From::Link(link), From::Gone(c));
                }
                self.drop_link(link, now_ms);
                self.plan_needed.remove(&link);
                self.bound.remove(&link);
                self.parked.retain(|(l, _, _)| *l != link);
                // M4 deferred delete: the contact ended before a newer summary confirmed them
                let (back, keep): (Vec<Handed>, Vec<Handed>) = std::mem::take(&mut self.handed).into_iter().partition(|h| h.link == link);
                self.handed = keep;
                let back: Vec<Handed> = if self.p.m4_dd_restore_on_down {
                    back
                } else {
                    // M5a: a bundle whose last copies went over has one again, unless it got some
                    // back meanwhile, or is gone (its ack, its expiry, a full store)
                    let bare = |h: &Handed| h.comes_back(&self.p) && self.stores.held.get(&h.id).is_some_and(|x| x.copies == 0);
                    let ids: BTreeSet<[u8; 16]> = back.iter().filter(|h| bare(h)).map(|h| h.id).collect();
                    ids.into_iter().map(|id| Handed { link, id, give: 1, whole: None, case: Case::L }).collect()
                };
                let ids = self.restore_handed(back, &mut out);
                let links: Vec<LinkId> = self.links.keys().copied().collect();
                for l in links {
                    self.requeue(l, ids.clone());
                }
            }
            Input::Frame { link, plaintext } => self.on_frame(link, &plaintext, now_ms, rng, &mut out),
            Input::Pull { link, max_frames } => self.pull(link, max_frames, now_ms, rng, &mut out),
            Input::Own { bundle, ack_secret } => self.own_bundle(bundle, ack_secret, false, None, now_ms),
            Input::OwnAgain { bundle, ack_secret, kept } => self.own_bundle(bundle, ack_secret, true, kept, now_ms),
            Input::OwnDirect { bundle, ack_secret, link } => {
                // a bundle with enough postage already is an ordinary own bundle
                let id = *bundle.bundle_id();
                let mut more = false;
                if postage_bits(&id, bundle.postage_nonce()) < u32::from(self.p.min_postage(bundle.kind() == BundleKind::Symbol)) {
                    // M5a (orch, issue #1, 7808489675): the same bundle may be given for several
                    // bound links (a content chunk to an account tag, one link per device of the
                    // account); it goes on each of them, and only on them
                    more = self.direct.get(&id).is_some_and(|d| !d.is_empty()) && self.stores.held.contains_key(&id);
                    self.direct.entry(id).or_default().insert(link);
                }
                if more {
                    self.queue_now(id, true);
                } else {
                    self.own_bundle(bundle, ack_secret, false, None, now_ms);
                }
            }
            Input::Stamp { bundle_id, nonce } => {
                if self.direct.contains_key(&bundle_id)
                    && let Some(mut h) = self.stores.remove(&bundle_id)
                {
                    let pb = postage_bits(&bundle_id, &nonce);
                    if pb >= u32::from(self.p.min_postage(h.bundle.kind() == BundleKind::Symbol)) {
                        h.bundle.set_postage_nonce(nonce);
                        self.direct.remove(&bundle_id);
                        h.postage_bits = pb as u8;
                    }
                    let q = self.quotas();
                    let mut ev = Vec::new();
                    let _ = self.stores.admit(bundle_id, h, &q, &mut ev);
                    for e in ev {
                        out.push(Output::Event(RouteEvent::Evicted { bundle_id: e }));
                    }
                    if !self.direct.contains_key(&bundle_id) {
                        // offered again everywhere at once: the copy sent without postage may have
                        // been dropped by a receiver that had not bound the link
                        for k in self.links.values_mut() {
                            k.sent_since.remove(&bundle_id);
                        }
                        self.queue_now(bundle_id, true);
                    }
                }
            }
            Input::SetBoundLinks(links) => {
                self.bound = links.into_iter().collect();
                let (go, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.parked).into_iter().partition(|(l, _, _)| self.bound.contains(l));
                self.parked = keep;
                for (l, at, b) in go {
                    // M4 §15.19: one that has waited `PARK_MS` is dropped here as at a tick, so
                    // that the wait does not depend on when the next tick comes
                    if now_ms < at + PARK_MS && self.links.contains_key(&l) {
                        self.receive_bundle(b, Some(l), now_ms, rng, &mut out);
                    } else {
                        // M4c A6: named to its sender, which offers it again (now to a bound link)
                        self.name_refused(l, *b.bundle_id(), now_ms);
                        out.push(Output::Event(RouteEvent::Refused { bundle_id: *b.bundle_id(), reason: "wait over" }));
                    }
                }
            }
            Input::Repoint { from, to } => {
                if from != to && self.bound.contains(&to) {
                    let ids: Vec<[u8; 16]> = self.direct.iter().filter(|(_, l)| l.contains(&from)).map(|(id, _)| *id).collect();
                    for id in ids {
                        if let Some(l) = self.direct.get_mut(&id) {
                            l.remove(&from);
                            l.insert(to);
                        }
                        if let Some(k) = self.links.get_mut(&to) {
                            k.sent_since.remove(&id);
                        }
                        self.queue_now(id, true);
                    }
                }
            }
            Input::AckProduced { bundle_id, ack_secret } => {
                self.unstamped.remove(&bundle_id);
                if let Some(mut h) = self.pending_session.remove(&bundle_id) {
                    // (g) a bundle for several recipients stays to be carried for the others
                    if ack_secret.is_none() && self.shared.contains(&h.bundle.tags()[0]) && h.bundle.expiry() > min_of(now_ms) {
                        h.place(StoreKind::Relay);
                        let q = self.quotas();
                        let mut ev = Vec::new();
                        let _ = self.stores.admit(bundle_id, h, &q, &mut ev);
                        for id in ev {
                            out.push(Output::Event(RouteEvent::Evicted { bundle_id: id }));
                        }
                        return out;
                    }
                    // G1 extended (M3): a bundle this node's session consumed is listed in the
                    // summary vector like a released one, so nobody hands it back (unacknowledged
                    // kinds, chunks and request fragments, would otherwise be offered by case D
                    // again at every plan)
                    if self.p.summary_released {
                        self.released.insert(bundle_id, now_ms);
                    }
                    if let Some(s) = ack_secret {
                        let c = commit_of(&s);
                        if c == h.commit() {
                            self.acks.insert(c, s, h.bundle.expiry().max(h.stored_expiry_min), self.p.ack_table_max);
                        }
                    }
                }
            }
            Input::DecryptFailed { bundle_id } => {
                // M4 §15.15: a bundle without postage is never stored or carried
                let unstamped = self.unstamped.remove(&bundle_id);
                if let Some(h) = self.pending_session.remove(&bundle_id)
                    && !unstamped
                    && h.bundle.expiry() > min_of(now_ms)
                {
                    let q = self.quotas();
                    let mut ev = Vec::new();
                    let _ = self.stores.admit(bundle_id, h, &q, &mut ev);
                    for id in ev {
                        out.push(Output::Event(RouteEvent::Evicted { bundle_id: id }));
                    }
                }
            }
            Input::OracleBundle { bundle } => self.receive_bundle(bundle, None, now_ms, rng, &mut out),
            Input::OracleAck { ack_secret } => {
                self.verify_ack(ack_secret, &mut out);
            }
        }
        out
    }

    fn tick(&mut self, now_ms: u64, out: &mut Vec<Output>) {
        let new = self.refresh_tags(now_ms);
        self.take_newly_mine(&new, out);
        // M4c A6: one that waited `PARK_MS` is named to its sender, so it offers it again
        let (keep, over): (Vec<_>, Vec<_>) = std::mem::take(&mut self.parked).into_iter().partition(|(_, at, _)| now_ms < at + PARK_MS);
        self.parked = keep;
        for (l, _, b) in over {
            self.name_refused(l, *b.bundle_id(), now_ms);
            out.push(Output::Event(RouteEvent::Refused { bundle_id: *b.bundle_id(), reason: "wait over" }));
        }
        if !self.direct.is_empty() {
            let held = &self.stores.held;
            self.direct.retain(|id, _| held.contains_key(id));
        }
        if !self.waited.is_empty() {
            let stores = &self.stores;
            self.waited.retain(|id, _| stores.kept(id).is_some());
        }
        // M4 §7.1: pending refusals, at most every REFUSED_BATCH per link
        let batch = REFUSED_BATCH.as_millis() as u64;
        let due: Vec<LinkId> = self.links.iter().filter(|(_, k)| !k.refused_out.is_empty() && now_ms >= k.refused_sent_ms + batch).map(|(l, _)| *l).collect();
        for l in due {
            self.flush_refused(l, now_ms);
        }
        // (h) "sent since summary" entries expire after 5 s: a copy the receiver refused (its token
        // bucket) is offered again without waiting for its next summary
        let links: Vec<LinkId> = if self.p.m3_h { self.links.iter().filter(|(_, k)| !self.p.m3_h_m_only || k.frame == FrameSize::M).map(|(l, _)| *l).collect() } else { Vec::new() };
        for l in links {
            let expired: Vec<[u8; 16]> = match self.links.get_mut(&l) {
                Some(k) => {
                    let e: Vec<[u8; 16]> = k.sent_since.iter().filter(|(_, t)| now_ms >= *t + SENT_SINCE_EXPIRY_MS).map(|(id, _)| *id).collect();
                    for id in &e {
                        k.sent_since.remove(id);
                    }
                    e
                }
                None => Vec::new(),
            };
            if !expired.is_empty() {
                self.requeue(l, expired);
            }
        }
        // (f) foreign bundles whose mix delay has ended
        if !self.arrived.is_empty() {
            let (due, rest): (Vec<_>, Vec<_>) = std::mem::take(&mut self.arrived).into_iter().partition(|(at, _)| *at <= now_ms);
            self.arrived = rest;
            for (_, id) in due {
                if self.stores.held.contains_key(&id) {
                    self.queue_now(id, false);
                }
            }
        }
        let period = period_of(now_ms);
        if period != self.period {
            self.rebuild_interest(period);
            let ids: Vec<LinkId> = self.links.keys().copied().collect();
            for l in ids {
                self.queue_interest(l);
            }
        }
        if self.p.diag_tbf {
            if self.tbf_cur.is_empty() {
                self.tbf_cur = vec![0; 1 << 14];
                self.tbf_prev = vec![0; 1 << 14];
            }
            if period != self.tbf_period {
                self.tbf_period = period;
                core::mem::swap(&mut self.tbf_cur, &mut self.tbf_prev);
                self.tbf_cur.iter_mut().for_each(|v| *v = 0);
            }
            let bkt = (now_ms / 1000 / self.p.bucket_s) as u16 + 1;
            let peers: Vec<Vec<u16>> = self.links.values().filter_map(|k| k.peer.interest.as_ref().map(|(_, f)| f.iter().collect())).collect();
            for ps in peers {
                for q in ps {
                    self.tbf_cur[usize::from(q & 0x3FFF)] = bkt;
                }
            }
        }
        let before = self.sketch.current;
        self.sketch.rotate_to(now_ms / 1000);
        if self.p.relearn_standing && self.sketch.current != before {
            let b = self.p.heard_bits_log2;
            let peers: Vec<(u64, BitFilter)> = self.links.values().filter_map(|k| k.peer.interest.as_ref().map(|(p, f)| (*p, f.fold(b)))).collect();
            for (p, f) in peers {
                self.sketch.learn(p, &f);
            }
        }
        let now_min = min_of(now_ms);
        self.acks.expire(now_min);
        self.gossip.expire(now_ms, self.p.gossip_life_ms);
        // case P by expiry (stored expiry, C3)
        let expired: Vec<[u8; 16]> = self.stores.held.iter().filter(|(_, h)| h.stored_expiry_min <= now_min).map(|(id, _)| *id).collect();
        for id in expired {
            // M5a §5.3: an own bundle past its 72 h leaves the store as a relay's copy does, so what
            // this node lists, announces and gives stays a relay's. Its author keeps it aside, for
            // its recipient alone, until the ack or the header's end
            if let Some(h) = self.stores.remove(&id)
                && h.from == From::Own
                && h.bundle.expiry() > now_min
            {
                self.stores.set_aside(id, h);
                continue;
            }
            out.push(Output::Event(RouteEvent::Purged { bundle_id: id }));
        }
        let ended: Vec<[u8; 16]> = self.stores.aside.iter().filter(|(_, h)| h.stored_expiry_min <= now_min).map(|(id, _)| *id).collect();
        for id in ended {
            self.stores.aside.remove(&id);
            out.push(Output::Event(RouteEvent::Purged { bundle_id: id }));
        }
        let gone: Vec<[u8; 16]> = self.stores.dropped.iter().filter(|(_, d)| d.2 <= now_min).map(|(id, _)| *id).collect();
        for id in gone {
            self.stores.dropped.remove(&id);
            out.push(Output::Event(RouteEvent::Purged { bundle_id: id }));
        }
        // standing links: re-offer acks, re-evaluate, reach
        let ids: Vec<LinkId> = self.links.keys().copied().collect();
        let reach = self.own_reach();
        for l in ids {
            let (ack_changed, reeval, send_reach) = {
                let Some(k) = self.links.get(&l) else { continue };
                (
                    k.ack_version != self.acks.version,
                    now_ms >= k.last_reeval + self.p.reevaluate_ms,
                    k.reach_sent.as_ref() != Some(&reach) && now_ms >= k.last_reach + self.p.reach_min_interval_ms && self.links.len() > 1,
                )
            };
            if ack_changed {
                self.queue_offer(l);
            }
            if reeval {
                self.queue_summary(l, now_ms);
            }
            if send_reach {
                self.queue_reach(l, &reach, now_ms);
            }
        }
    }

    fn own_reach(&self) -> BitFilter {
        let mut r = BitFilter::new(14);
        for k in self.links.values() {
            if let Some((_, f)) = &k.peer.interest {
                for p in f.iter() {
                    r.set(p);
                }
            }
        }
        r
    }

    fn link_up(&mut self, link: LinkId, frame: FrameSize, secret: &[u8; 32], uplink: bool, metered: bool, now_ms: u64) {
        let k = Link {
            frame,
            salt: link_salt(secret),
            uplink,
            metered,
            peer: Peer::default(),
            out: VecDeque::new(),
            seq: 0,
            reasm: Reassembly::default(),
            d_queue: VecDeque::new(),
            up_ms: now_ms,
            first_wait: VecDeque::new(),
            own_q: VecDeque::new(),
            planned_r: BTreeSet::new(),
            oth_q: VecDeque::new(),
            next_own: true,
            requests: Bucket::new(self.p.ack_requests_link, now_ms),
            tokens_milli: u64::from(self.p.token_burst) * 1000,
            tokens_at: now_ms,
            peer_tokens_milli: u64::from(self.p.token_burst) * 1000,
            peer_tokens_at: now_ms,
            summaries: 0,
            anchor_sent: BTreeSet::new(),
            last_reeval: now_ms,
            last_reach: 0,
            reach_sent: None,
            interest_period: u64::MAX,
            interest_seen: Vec::new(),
            ack_version: u64::MAX,
            wanted_sketch: false,
            plan_pending: false,
            announced: BTreeSet::new(),
            sent_since: BTreeMap::new(),
            summary_held: BTreeSet::new(),
            refused_out: Vec::new(),
            refused_sent_ms: 0,
            gateway_in: BTreeSet::new(),
            diag_peer_ids: None,
            diag_peer_tbf: None,
        };
        self.links.insert(link, k);
        self.queue_hello(link, now_ms);
        self.queue_offer(link);
        self.queue_interest(link);
        if self.links.len() > 1 {
            let r = self.own_reach();
            self.queue_reach(link, &r, now_ms);
        }
    }

    // ------------------------------------------------------------------------ messages

    /// `Hello` on `link`. M4 (C2): a paused node announces `store_free_kib` = 0, since it takes
    /// no foreign copies; senders then use only D and D′ toward it. So does a full one; any other
    /// says [`STORE_ROOM`], whatever it holds: nothing in `Hello` tells one device from another.
    fn queue_hello(&mut self, link: LinkId, now_ms: u64) {
        let Some(k) = self.links.get(&link) else { return };
        let (up, met, frame) = (k.uplink, k.metered, k.frame);
        let paused = self.p.m4_announce_full && self.contribution == Contribution::Paused;
        let store_free_kib = if !paused && self.stores.relay_has_room(self.p.relay_quota) { STORE_ROOM } else { 0 };
        self.queue_msg(link, RouteMsg::Hello(Hello { period: period_of(now_ms), frame_m: frame == FrameSize::M, uplink: up, metered: met, battery: 3, store_free_kib }));
    }

    /// M4 §7.1: names `id` to the sender on `link` in its next `Refused` (sent when `REFUSED_MAX`
    /// are pending, else at the next `REFUSED_BATCH`), so that it offers exactly that bundle again.
    /// M4c A6 (stand-in, 2026-12-11; the owner's decision while orch is away): also a bundle
    /// without postage that cannot wait for its link's binding, because the wait is full or it
    /// waited `PARK_MS`. Before, those were dropped silently: the sender took them as delivered and
    /// only its stamp after `STAMP_LATER_MS` (20 s) brought them. A budget joiner's 69 setup
    /// bundles at suite 0x02 met that in most first contacts (25-29 s). The wait's limits are
    /// unchanged, and nothing that waited is stored, carried or handed to the session; the sender
    /// learns only the ids of bundles it sent itself, on the same link.
    fn name_refused(&mut self, link: LinkId, id: [u8; 16], now_ms: u64) {
        if self.p.m4_refusal_signal
            && let Some(k) = self.links.get_mut(&link)
            && !k.refused_out.contains(&id)
            && k.refused_out.len() < 4 * REFUSED_MAX as usize
        {
            k.refused_out.push(id);
        }
        if self.links.get(&link).is_some_and(|k| k.refused_out.len() >= REFUSED_MAX as usize) {
            self.flush_refused(link, now_ms);
        }
    }

    /// Sends the pending `Refused` ids of `link` (at most `REFUSED_MAX` per message).
    fn flush_refused(&mut self, link: LinkId, now_ms: u64) {
        let ids: Vec<[u8; 16]> = match self.links.get_mut(&link) {
            Some(k) if !k.refused_out.is_empty() => {
                k.refused_sent_ms = now_ms;
                let n = k.refused_out.len().min(REFUSED_MAX as usize);
                k.refused_out.drain(..n).collect()
            }
            _ => return,
        };
        self.queue_msg(link, RouteMsg::Refused(ids));
    }

    fn queue_msg(&mut self, link: LinkId, m: RouteMsg) {
        let Some(k) = self.links.get_mut(&link) else { return };
        let cap = k.frame.cap();
        let Ok(parts) = split(&m, k.seq, cap) else { return };
        k.seq = k.seq.wrapping_add(1);
        for p in parts {
            if let Ok(body) = p.encode()
                && let Ok(pt) = Frame::Control(body).encode(k.frame)
            {
                k.out.push_back(pt);
            }
        }
    }

    fn queue_offer(&mut self, link: LinkId) {
        let Some(k) = self.links.get(&link) else { return };
        let mut commits = self.acks.newest(self.p.ack_offer_max);
        let room = self.p.ack_offer_max - commits.len();
        commits.extend(self.gossip.newest(room).into_iter().map(|(c, _)| c));
        let b = if self.p.m5_alike {
            bloom_filled(&k.salt, commits.iter().map(|c| &c[..]), k.frame, self.p.ack_offer_max, 0, &self.pad)
        } else {
            bloom_build(&k.salt, commits.iter().map(|c| &c[..]))
        };
        let v = self.acks.version;
        if let Some(k) = self.links.get_mut(&link) {
            k.ack_version = v;
        }
        self.queue_msg(link, RouteMsg::AckOffer(b));
    }

    fn queue_interest(&mut self, link: LinkId) {
        let set = if self.private_links.contains(&link) { self.interest_private.to_set() } else { self.interest.to_set() };
        let period = self.period;
        if let Some(k) = self.links.get_mut(&link) {
            k.interest_period = period;
        }
        self.queue_msg(link, RouteMsg::Interest { period, set });
    }

    fn queue_reach(&mut self, link: LinkId, r: &BitFilter, now_ms: u64) {
        let period = self.period;
        if let Some(k) = self.links.get_mut(&link) {
            k.reach_sent = Some(r.clone());
            k.last_reach = now_ms;
        }
        self.queue_msg(link, RouteMsg::Reach { period, set: r.to_set() });
    }

    fn queue_summary(&mut self, link: LinkId, now_ms: u64) {
        if !self.links.contains_key(&link) {
            return;
        }
        // M4 §6.1: the refusals not yet named go first, so that the sender has them before the
        // summary (which does not list those bundles, and whose Bloom filter may seem to)
        while self.links.get(&link).is_some_and(|k| !k.refused_out.is_empty()) {
            self.flush_refused(link, now_ms);
        }
        // M4 §6.2: cloaked bundles are left out of the summary for a private link, so the anchor,
        // which has them from the sender too, hands them over (and they are released then)
        let hide = self.private_links.contains(&link);
        let hidden = |id: &[u8; 16]| hide && self.cloaked.contains(id);
        // M5a: a bundle without a copy is listed with the ones given away (`released`), after
        // those this node still carries: it takes no place from them
        let given = |id: &[u8; 16], h: &Held| h.copies == 0 && self.released.contains_key(id);
        let mut ids: Vec<(u64, [u8; 16])> = self.stores.held.iter().filter(|(id, h)| h.bundle.kind() != BundleKind::Symbol && !hidden(id) && !given(id, h)).map(|(id, h)| (h.arrival_seq, *id)).collect();
        ids.sort_by(|a, b| b.cmp(a));
        ids.truncate(self.p.summary_max);
        if self.p.summary_released {
            let cut = now_ms.saturating_sub(self.p.summary_released_ms);
            let held = &self.stores.held;
            self.released.retain(|id, t| *t >= cut || held.get(id).is_some_and(|h| h.copies == 0));
            let cloaked = &self.cloaked;
            let mut rel: Vec<(u64, [u8; 16])> = self.released.iter().filter(|(id, _)| !(hide && cloaked.contains(*id))).map(|(id, t)| (*t, *id)).collect();
            // bundles delivered to this node's session and not yet answered count as held
            rel.extend(self.pending_session.keys().map(|id| (u64::MAX, *id)));
            rel.sort_by(|a, b| b.cmp(a));
            let room = self.p.summary_max.saturating_sub(ids.len());
            ids.extend(rel.into_iter().take(room));
        }
        let Some(k) = self.links.get(&link) else { return };
        // One item in about 120 seems to be listed and is not, and with the link's fixed salt it
        // stayed so while the list did not change: a bundle that a neighbour holds for this device
        // was not offered for as long as the link lasted. So the size of the filter changes from
        // one summary to the next (by 0 to 3 items), and with it every position.
        let turn = usize::from(k.summaries % 4);
        let b = if self.p.m5_alike {
            // and it fills its frame, so that hardly any item seems to be listed and is not
            ids.truncate(self.p.summary_max.saturating_sub(turn));
            bloom_filled(&k.salt, ids.iter().map(|(_, id)| &id[..]), k.frame, self.p.summary_max, turn, &self.pad)
        } else {
            let pad = if ids.is_empty() { 0 } else { turn };
            ids.truncate(self.p.summary_max.saturating_sub(pad));
            ids.extend((0..pad as u64).map(|i| (0, [0xFF - i as u8; 16])));
            bloom_build(&k.salt, ids.iter().map(|(_, id)| &id[..]))
        };
        let want = self.stores.held.iter().any(|(_, h)| h.copies == 1 && self.mine_of(&h.bundle).is_none());
        if let Some(k) = self.links.get_mut(&link) {
            k.last_reeval = now_ms;
            k.summaries = k.summaries.wrapping_add(1);
            k.wanted_sketch = want;
            k.plan_pending = true;
        }
        self.queue_msg(link, RouteMsg::Summary(b));
        if want {
            self.queue_msg(link, RouteMsg::SketchRequest);
        }
    }

    fn on_frame(&mut self, link: LinkId, pt: &[u8], now_ms: u64, rng: &mut dyn CryptoRng, out: &mut Vec<Output>) {
        let Some(k) = self.links.get(&link) else { return };
        let Ok(f) = Frame::decode(k.frame, pt) else { return };
        match f {
            Frame::Bundles(a, b) => {
                self.receive_bundle(*a, Some(link), now_ms, rng, out);
                if let Some(b) = b {
                    self.receive_bundle(*b, Some(link), now_ms, rng, out);
                }
            }
            Frame::Control(body) => {
                let Ok(part) = RoutePart::decode(&body) else { return };
                let msg = match self.links.get_mut(&link).map(|k| k.reasm.push(part)) {
                    Some(Ok(Some(m))) => m,
                    Some(Ok(None)) => return,
                    _ => {
                        // M4 §15.16: reported, so that the link is closed; before, the router
                        // forgot it silently and the node kept a link nothing was sent on
                        if self.drop_link(link, now_ms) {
                            out.push(Output::Event(RouteEvent::LinkFailed { link }));
                        }
                        return;
                    }
                };
                self.on_msg(link, msg, now_ms, rng, out);
            }
            _ => {}
        }
    }

    fn on_msg(&mut self, link: LinkId, m: RouteMsg, now_ms: u64, rng: &mut dyn CryptoRng, out: &mut Vec<Output>) {
        match m {
            RouteMsg::Refused(ids) => {
                // M4 deferred delete: a copy the peer refused is not there, so it comes back now,
                // not at the peer's next summary (whose Bloom filter may seem to list it; for an
                // anchor's hold, handed over whole, that would lose it)
                let (back, keep): (Vec<Handed>, Vec<Handed>) = std::mem::take(&mut self.handed).into_iter().partition(|h| h.link == link && ids.contains(&h.id));
                self.handed = keep;
                self.restore_handed(back, out);
                // M4 §7.1: re-offer exactly these once the pacer has tokens
                let mut sent = Vec::new();
                if let Some(k) = self.links.get_mut(&link) {
                    sent.extend(ids.iter().copied().filter(|id| k.sent_since.remove(id).is_some()));
                }
                // M5a: before the peer's first summary too, for the peer says it lacks them
                if self.p.m5_first_summary && self.links.get(&link).is_some_and(|k| k.peer.summary.is_none()) {
                    self.queue_first(link, &sent, true);
                } else {
                    self.requeue(link, ids);
                }
            }
            RouteMsg::Hello(h) => {
                if let Some(k) = self.links.get_mut(&link) {
                    k.peer.hello = Some(h);
                }
            }
            RouteMsg::Interest { period, set } => {
                let own = self.period;
                if period.abs_diff(own) > 1 || set.log2_bits() != 15 {
                    return;
                }
                let f = BitFilter::from_set(&set);
                if self.p.interest_limits && !self.takes_interest(link, period, &f, out) {
                    return;
                }
                self.sketch.learn(period, &f.fold(self.p.heard_bits_log2));
                if let Some(k) = self.links.get_mut(&link) {
                    k.peer.interest = Some((period, f));
                }
                // contact step 4: case-D bundles, priority then oldest (an anchor's held requests
                // after the rest, `order`)
                let mut d: Vec<(u8, u64, [u8; 16])> = Vec::new();
                for (id, h) in self.stores.kept_all() {
                    if self.decide(id, h, link, true).is_some() {
                        d.push((order(h), h.arrival_seq, *id));
                    }
                }
                d.sort();
                let ids = d.into_iter().map(|(_, _, id)| id);
                let (wait, go): (VecDeque<[u8; 16]>, VecDeque<[u8; 16]>) = ids.partition(|id| self.first_waits(link, id));
                if let Some(k) = self.links.get_mut(&link) {
                    k.d_queue = go;
                    k.first_wait = wait;
                }
                self.queue_summary(link, now_ms);
            }
            RouteMsg::Summary(b) => {
                // M4 deferred delete: what this peer lists it received; the rest comes back
                let (mine, keep): (Vec<Handed>, Vec<Handed>) = std::mem::take(&mut self.handed).into_iter().partition(|h| h.link == link);
                self.handed = keep;
                let back: Vec<Handed> = {
                    let k = self.links.get(&link);
                    mine.into_iter().filter(|h| k.is_none_or(|k| !bloom_test(&k.salt, &b, &h.id))).collect()
                };
                // M4 §6.1: an anchor's holds sent on this link that this summary lists: its client has
                // them
                let who = self.who(link);
                let has: Vec<[u8; 16]> = self.links.get(&link).map(|k| k.anchor_sent.iter().filter(|id| bloom_test(&k.salt, &b, *id)).copied().collect()).unwrap_or_default();
                for id in has {
                    if self.stores.held.get(&id).is_some_and(|h| matches!(h.store, StoreKind::Anchor(_) | StoreKind::Reserved(_)) && !h.had.contains(&who)) {
                        self.stores.change(&id, |h| {
                            h.had.insert(who);
                        });
                    }
                }
                let restored = self.restore_handed(back, out);
                let mut was_sent = Vec::new();
                let race_ms = self.p.m4_summary_race_ms;
                if let Some(k) = self.links.get_mut(&link) {
                    // M4 §15.33 (4d): a bundle sent within one round trip of this summary that it
                    // does not list was still on its way when the peer built it: its mark stays,
                    // so it is not sent twice (12-13 duplicates per first contact before)
                    let sent = std::mem::take(&mut k.sent_since);
                    let (keep, done): (BTreeMap<[u8; 16], u64>, BTreeMap<[u8; 16], u64>) =
                        sent.into_iter().partition(|(id, t)| now_ms < t.saturating_add(race_ms) && !bloom_test(&k.salt, &b, id));
                    k.sent_since = keep;
                    k.peer.summary = Some(b);
                    k.peer.summary_ms = now_ms;
                    was_sent = done.into_keys().collect();
                    // M4 §15.15: and what the previous summary alone held back
                    was_sent.extend(std::mem::take(&mut k.summary_held));
                }
                if !restored.is_empty() {
                    let links: Vec<LinkId> = self.links.keys().copied().filter(|l| *l != link).collect();
                    for l in links {
                        self.requeue(l, restored.clone());
                    }
                }
                // (e) completed: what was held back for this summary is decided again at once (a
                // copy the peer refused, e.g. while paused, is not left for the re-evaluation)
                if self.p.m3_e_requeue {
                    self.requeue(link, was_sent);
                }
                self.maybe_plan(link);
            }
            RouteMsg::SketchRequest => {
                let e = self.sketch.export(self.p.heard_bits_log2);
                self.queue_msg(link, RouteMsg::SketchReply(Box::new(e)));
            }
            RouteMsg::SketchReply(b) => {
                let v: Vec<(u64, BitFilter)> = b.iter().map(|(p, s)| (*p, BitFilter::from_set(s))).collect();
                if let Some(k) = self.links.get_mut(&link) {
                    k.peer.sketch = Some((v, now_ms));
                }
                self.maybe_plan(link);
            }
            RouteMsg::Reach { set, .. } => {
                if set.log2_bits() == 14
                    && let Some(k) = self.links.get_mut(&link)
                {
                    k.peer.reach = Some(BitFilter::from_set(&set));
                }
            }
            RouteMsg::AckOffer(b) => {
                // M5a, M2 §4.4: one that claims every ack would be answered with the commits of all
                // that this device holds. It counts as an empty one
                let b = if bloom_honest(&b) { b } else { Bloom { n: 0, bits: Vec::new() } };
                self.ask_acks(link, &b, now_ms, rng, out);
                if let Some(k) = self.links.get_mut(&link) {
                    k.peer.ack_offer = Some(b);
                }
                // E1: push the secrets the peer's offer lacks, newest first
                let offer = self.links.get(&link).and_then(|k| k.peer.ack_offer.clone());
                if let (Some(offer), Some(salt)) = (offer, self.links.get(&link).map(|k| SecretBytes::<32>::from_array(*k.salt.expose_secret()))) {
                    let mut push: Vec<[u8; 16]> = Vec::new();
                    for c in self.acks.newest(self.p.ack_table_max) {
                        if push.len() >= self.p.ack_push_max {
                            break;
                        }
                        if !bloom_test(&salt, &offer, &c)
                            && let Some(s) = self.acks.secret(&c)
                        {
                            push.push(s);
                        }
                    }
                    for (c, s) in self.gossip.newest(self.p.ack_gossip_max) {
                        if push.len() >= self.p.ack_push_max {
                            break;
                        }
                        if !bloom_test(&salt, &offer, &c) {
                            push.push(s);
                        }
                    }
                    if !push.is_empty() {
                        out.push(Output::Event(RouteEvent::AckPushed { n: push.len() }));
                        self.queue_msg(link, RouteMsg::AckPush(push));
                    }
                }
            }
            RouteMsg::AckRequest(cs) => {
                let mut reply = Vec::new();
                for c in cs {
                    if !self.take_token(link, now_ms) {
                        break;
                    }
                    if let Some(s) = self.acks.secret(&c).or_else(|| self.gossip.secret(&c)) {
                        reply.push(s);
                    }
                }
                if !reply.is_empty() {
                    self.queue_msg(link, RouteMsg::AckReply(reply));
                }
            }
            RouteMsg::GatewayIds(ids) => {
                if let Some(k) = self.links.get_mut(&link) {
                    k.gateway_in.extend(ids);
                }
            }
            RouteMsg::AckPush(ss) => {
                // E1: a pushed secret proves itself (H(secret) = commit); unmatched ones go to the
                // gossip table, never to the main table
                let mut n = 0;
                let mut on: BTreeMap<LinkId, Vec<[u8; 16]>> = BTreeMap::new();
                for s in ss {
                    if self.hold_ack(s, now_ms, &mut on, out) || self.verify_ack(s, out) {
                        n += 1;
                    } else {
                        let c = commit_of(&s);
                        if !self.acks.contains(&c) {
                            self.gossip.insert(c, s, now_ms, self.p.ack_gossip_max);
                        }
                    }
                }
                self.pass_on(on);
                out.push(Output::Event(RouteEvent::AckVerified { n }));
            }
            RouteMsg::AckReply(ss) => {
                let mut n = 0;
                let mut on: BTreeMap<LinkId, Vec<[u8; 16]>> = BTreeMap::new();
                for s in ss {
                    let c = commit_of(&s);
                    let aside = !self.stores.aside_with_commit(&c).is_empty();
                    if self.hold_ack(s, now_ms, &mut on, out) || self.verify_ack(s, out) {
                        n += 1;
                    } else if aside {
                        // no bundle of it here: passed on as a pushed one is
                        self.gossip.insert(c, s, now_ms, self.p.ack_gossip_max);
                    }
                }
                self.pass_on(on);
                out.push(Output::Event(RouteEvent::AckVerified { n }));
            }
        }
    }

    /// M5a (ALGORITHMS §1): whether a peer's interest filter counts. One that is nearly full matches
    /// nearly every bundle: its sender would be given them all by D, keep every other case from them,
    /// and stop the search for their recipients' anchors. It counts as not sent, and the one before it
    /// goes too. The filters that one link may send within a salt period are limited together, or
    /// a new one every second would come to the same; a later one is ignored.
    fn takes_interest(&mut self, link: LinkId, period: u64, f: &BitFilter, out: &mut Vec<Output>) -> bool {
        let own = self.period;
        let Some(k) = self.links.get_mut(&link) else { return false };
        let bits = f.count();
        if bits > INTEREST_BITS_MAX {
            k.peer.interest = None;
            self.plan_needed.insert(link);
            out.push(Output::Event(RouteEvent::InterestIgnored { link, bits }));
            return false;
        }
        k.interest_seen.retain(|(p, _)| p.abs_diff(own) <= 1);
        if !k.interest_seen.iter().any(|(p, _)| *p == period) {
            k.interest_seen.push((period, BitFilter::new(15)));
        }
        let Some((_, seen)) = k.interest_seen.iter_mut().find(|(p, _)| *p == period) else { return false };
        let mut all = seen.clone();
        all.or(f);
        if all.count() > INTEREST_BITS_PERIOD_MAX {
            out.push(Output::Event(RouteEvent::InterestIgnored { link, bits }));
            return false;
        }
        *seen = all;
        true
    }

    fn maybe_plan(&mut self, link: LinkId) {
        let ready = match self.links.get(&link) {
            Some(k) => k.plan_pending && k.peer.summary.is_some() && (!k.wanted_sketch || k.peer.sketch.is_some()),
            None => false,
        };
        if ready && let Some(k) = self.links.get_mut(&link) {
            k.plan_pending = false;
            k.own_q.clear();
            k.planned_r.clear();
            k.oth_q.clear();
            k.next_own = true;
        }
        if ready {
            self.plan_needed.insert(link);
        }
    }

    /// M2 §4.4: asks the peer for the acks that its offer lists of bundles held here. Each commit
    /// tells the peer of a bundle that is here. Of one that it gave, or got, it knows; the others are
    /// named at random and in a limited number, or a stranger would have the whole list, and in it
    /// what no other device has yet.
    fn ask_acks(&mut self, link: LinkId, offer: &Bloom, now_ms: u64, rng: &mut dyn CryptoRng, out: &mut Vec<Output>) {
        let who = self.who(link);
        let Some(k) = self.links.get(&link) else { return };
        let (mut known, mut other) = (Vec::new(), Vec::new());
        let mut seen = BTreeSet::new();
        // M5a §5.3: one kept aside only from the peer that has just had it by D, as any holder
        // would; any other learns nothing of it, and its ack comes with the peer's pushes
        let aside = self.stores.aside.iter().filter(|(id, _)| k.sent_since.contains_key(*id));
        for (id, h) in self.stores.held.iter().chain(aside) {
            let c = h.commit();
            if h.askable(now_ms) && !self.acks.contains(&c) && seen.insert(c) && bloom_test(&k.salt, offer, &c) {
                let knows = h.from == From::Link(link) || h.had.contains(&who) || k.sent_since.contains_key(id);
                if knows { known.push(c) } else { other.push(c) }
            }
        }
        let max = self.p.ack_requests_max;
        draw(&mut known, max, rng);
        let bound = self.bound.contains(&link);
        let (per_link, strangers) = (self.p.ack_requests_link, self.p.ack_requests_strangers);
        let Some(k) = self.links.get_mut(&link) else { return };
        let mut room = (max - known.len()).min(other.len()).min(k.requests.has(per_link, now_ms));
        if !bound {
            room = room.min(self.requests.has(strangers, now_ms));
            self.requests.take(room);
        }
        k.requests.take(room);
        draw(&mut other, room, rng);
        known.append(&mut other);
        // in no order that says which were known
        known.sort_unstable();
        if !known.is_empty() {
            out.push(Output::Event(RouteEvent::AckRequests { n: known.len() }));
            self.queue_msg(link, RouteMsg::AckRequest(known));
        }
    }

    /// Anchor: the ack of a hold, which ends it. It goes to the gossip table, as any ack without a
    /// bundle here, so that whoever makes contact later is told; and at once to the link the bundle
    /// came on (`on`), where the sender or a relay on its way still holds it. Not to the main table:
    /// that sends an offer on every link, at an anchor with 80 links 75 frames a message.
    fn hold_ack(&mut self, s: [u8; 16], now_ms: u64, on: &mut BTreeMap<LinkId, Vec<[u8; 16]>>, out: &mut Vec<Output>) -> bool {
        let c = commit_of(&s);
        let ids = self.stores.ids_with_commit(&c);
        let hold = |id: &[u8; 16]| self.stores.held.get(id).is_some_and(|h| matches!(h.store, StoreKind::Anchor(_) | StoreKind::Reserved(_)) || !h.had.is_empty());
        if ids.is_empty() || self.own_secrets.contains_key(&c) || !ids.iter().all(hold) {
            return false;
        }
        for id in ids {
            if let Some(h) = self.stores.remove(&id)
                && let From::Link(l) = h.from
                && self.links.contains_key(&l)
            {
                on.entry(l).or_default().push(s);
            }
            out.push(Output::Event(RouteEvent::Purged { bundle_id: id }));
        }
        self.gossip.insert(c, s, now_ms, self.p.ack_gossip_max);
        true
    }

    fn pass_on(&mut self, on: BTreeMap<LinkId, Vec<[u8; 16]>>) {
        for (l, ss) in on {
            for part in ss.chunks(self.p.ack_push_max) {
                self.queue_msg(l, RouteMsg::AckPush(part.to_vec()));
            }
        }
    }

    /// Verifies a secret against held bundles and own secrets (rules b, c). Returns whether it
    /// matched.
    fn verify_ack(&mut self, s: [u8; 16], out: &mut Vec<Output>) -> bool {
        let c = commit_of(&s);
        // M5a §5.3: an own bundle past its 72 h ends too, and nothing shows that it was here: the
        // ack is answered and passed on as by a relay that no longer has the bundle
        let gone: Vec<[u8; 16]> = self.stores.dropped.iter().filter(|(_, d)| d.0 == c).map(|(id, _)| *id).collect();
        for id in self.stores.aside_with_commit(&c).into_iter().chain(gone) {
            self.stores.aside.remove(&id);
            self.stores.dropped.remove(&id);
            self.own_secrets.remove(&c);
            out.push(Output::Event(RouteEvent::Purged { bundle_id: id }));
        }
        let ids = self.stores.ids_with_commit(&c);
        // M5a: only a full store takes an own bundle away before its ack or expiry, and then its
        // ack is news to its author as little as to a relay: known by its secret, it went to the main
        // table and a new offer on every link, where a relay's goes to the gossip table
        let own = !self.p.m5_stays && self.own_secrets.get(&c).is_some_and(|x| *x == s);
        if ids.is_empty() && !own {
            return false;
        }
        self.gossip.remove(&c);
        let exp = ids.iter().filter_map(|id| self.stores.held.get(id)).map(|h| h.stored_expiry_min.max(h.bundle.expiry())).max().unwrap_or(min_of(self.now_ms) + 72 * 60);
        self.acks.insert(c, s, exp, self.p.ack_table_max);
        for id in ids {
            self.stores.remove(&id);
            out.push(Output::Event(RouteEvent::Purged { bundle_id: id }));
        }
        self.own_secrets.remove(&c);
        true
    }

    fn take_token(&mut self, link: LinkId, now_ms: u64) -> bool {
        let (burst, rate) = (u64::from(self.p.token_burst) * 1000, self.p.token_rate_s, );
        let Some(k) = self.links.get_mut(&link) else { return false };
        let rate = u64::from(if k.frame == FrameSize::S { rate } else { self.p.token_rate_m });
        let dt = now_ms.saturating_sub(k.tokens_at);
        k.tokens_milli = (k.tokens_milli + dt * rate).min(burst);
        k.tokens_at = now_ms;
        if k.tokens_milli >= 1000 {
            k.tokens_milli -= 1000;
            true
        } else {
            false
        }
    }

    /// M4 §6.1: the peer's tokens for `link` now (milli-tokens), refilled as its bucket is.
    fn peer_tokens(&mut self, link: LinkId, now_ms: u64) -> u64 {
        let burst = u64::from(self.p.token_burst) * 1000;
        let (rs, rm) = (self.p.token_rate_s, self.p.token_rate_m);
        let Some(k) = self.links.get_mut(&link) else { return 0 };
        let rate = u64::from(if k.frame == FrameSize::S { rs } else { rm });
        let dt = now_ms.saturating_sub(k.peer_tokens_at);
        k.peer_tokens_milli = (k.peer_tokens_milli + dt * rate).min(burst);
        k.peer_tokens_at = now_ms;
        k.peer_tokens_milli
    }

    // ------------------------------------------------------------------------ bundles in

    /// `again`: built in a run before this one; `kept`: what that run kept of it, if a stranger had it.
    fn own_bundle(&mut self, b: Bundle, secret: Option<[u8; 16]>, again: bool, kept: Option<OwnKept>, now_ms: u64) {
        let id = *b.bundle_id();
        if let Some(s) = secret {
            self.own_secrets.insert(commit_of(&s), s);
        }
        if let Some(k) = kept {
            self.persisted_own.insert(id, k);
        }
        // written with a clock that was ahead: from now, as a relay's copy (`restore`), and it is
        // written again, so that the next start does not begin it anew
        let kept = kept.map(|k| OwnKept { given_ms: k.given_ms.min(now_ms), ..k });
        let seq = self.stores.next_seq();
        let pb = postage_bits(b.bundle_id(), b.postage_nonce()) as u8;
        let until = kept.map_or(b.expiry(), |k| self.relay_until(&b, k.given_ms));
        let copies = kept.map_or(b.copies(), |k| k.copies);
        let h = Held {
            copies,
            store: StoreKind::Own,
            stored_expiry_min: until,
            relay_until_min: until,
            from: From::Own,
            arrival_seq: seq,
            eligible_at_ms: now_ms,
            uplinked: false,
            postage_bits: pb,
            handed: BTreeSet::new(),
            via_gateway: false,
            unsent: !again,
            not_out: kept.is_none(),
            handed_on: kept.is_some_and(|k| k.handed_on),
            given_ms: kept.map(|k| k.given_ms),
            had: BTreeSet::new(),
            bundle: b,
        };
        let now_min = min_of(now_ms);
        let place = kept.map_or(OwnPlace::Held, |k| k.place);
        if place == OwnPlace::Dropped
            && let Some(k) = kept
        {
            self.stores.dropped.insert(id, (h.commit(), k.given_ms, h.bundle.expiry()));
            return;
        }
        if (until <= now_min || place == OwnPlace::Aside) && h.bundle.expiry() > now_min {
            self.stores.set_aside(id, h);
        } else {
            // a neighbour can have given this node its own bundle back, and the relay store kept
            // that copy over a restart: held once
            self.stores.remove(&id);
            let q = self.quotas();
            let mut ev = Vec::new();
            let refused = (h.commit(), h.bundle.expiry());
            match (self.stores.admit(id, h, &q, &mut ev), kept) {
                // as a relay's copy restored without a copy (`restore`)
                (Admit::Stored, Some(k)) if k.handed_on && copies == 0 && self.p.summary_released => {
                    self.released.insert(id, now_ms);
                }
                (Admit::Refused(_), Some(k)) => {
                    self.stores.dropped.insert(id, (refused.0, k.given_ms, refused.1));
                }
                _ => {}
            }
        }
        // M3: a new own bundle goes out at once on every link whose plan exists, instead of waiting
        // for the next re-evaluation (CONTACT_REEVALUATE, 30 s): it is decided alone and appended
        // to that link's own queue, so nothing already planned or sent is repeated
        self.queue_now(id, true);
    }

    /// Decides `ids` again on `link` and appends the sendable ones to its own or others queue.
    /// Gives handed-over copies back (M4 deferred delete): to the held entry if it is still
    /// there, otherwise the parked whole entry is admitted again. Acked or expired ones are
    /// dropped. Returns the ids restored.
    fn restore_handed(&mut self, back: Vec<Handed>, out: &mut Vec<Output>) -> Vec<[u8; 16]> {
        let mut ids = Vec::new();
        for h in back {
            if self.stores.contains(&h.id) {
                let was = h.whole.as_ref().map(|w| w.handed_on);
                self.stores.change(&h.id, |x| {
                    x.copies = x.copies.saturating_add(h.give);
                    // the peer has none of it: as before the hand-over
                    if let Some(was) = was {
                        x.handed_on = was;
                    }
                });
                self.released.remove(&h.id);
                ids.push(h.id);
            } else if let Some(mut w) = h.whole {
                if self.acks.contains(&w.commit()) || self.gossip.contains(&w.commit()) || w.stored_expiry_min <= min_of(self.now_ms) {
                    continue;
                }
                w.copies = h.give;
                w.unsent = false;
                // M4 §6.1: where it belongs now (its tag may have become served, or no longer be)
                if matches!(w.store, StoreKind::Relay | StoreKind::Anchor(_) | StoreKind::Reserved(_)) && !self.cloaked.contains(&h.id) {
                    w.place(self.anchor_kind(&w.bundle, w.store).unwrap_or(StoreKind::Relay));
                }
                self.released.remove(&h.id);
                let q = self.quotas();
                let mut ev = Vec::new();
                if matches!(self.stores.admit(h.id, w, &q, &mut ev), crate::store::Admit::Stored) {
                    ids.push(h.id);
                }
                for e in ev {
                    out.push(Output::Event(RouteEvent::Evicted { bundle_id: e }));
                }
            }
        }
        ids
    }

    fn requeue(&mut self, link: LinkId, ids: Vec<[u8; 16]>) {
        if self.p.m5_first_summary && self.links.get(&link).is_some_and(|k| k.peer.summary.is_none()) {
            return self.queue_first(link, &ids, false);
        }
        for id in ids {
            let why = self.stores.kept(&id).map(|h| (self.decide_why(&id, h, link, false), h.acts_own()));
            if let Some((Err(true), _)) = why
                && let Some(k) = self.links.get_mut(&link)
            {
                k.summary_held.insert(id);
            }
            let c = why.and_then(|(r, own)| r.ok().map(|c| (c, own)));
            let late_first = self.p.m4c_late_own_first;
            let held = &self.stores.held;
            if let Some((c, own)) = c
                && let Some(k) = self.links.get_mut(&link)
                && !k.own_q.iter().chain(k.oth_q.iter()).any(|(x, _)| *x == id)
            {
                if own {
                    // M4c decision 5: a refused spray copy of the plan goes back at the end, as
                    // before; any other own bundle is placed by `place_own`
                    if late_first && !k.planned_r.contains(&id) {
                        place_own(k, id, c, held);
                    } else {
                        k.own_q.push_back((id, c));
                    }
                } else {
                    k.oth_q.push_back((id, c));
                }
            }
        }
    }

    /// M5a: whether `id` still waits for `link`'s first summary. A bundle that was there before the
    /// link may have gone to this peer on an earlier one (after a rotation or a crossing dial, link
    /// identities do not show that it is the same device); sent again, it costs airtime and the
    /// peer's tokens, which the bundles it lacks then wait for. So it waits for the summary, at most
    /// `FIRST_SUMMARY_WAIT` of link time, counted over the links that ended early. One that became
    /// sendable since the link came up goes at once: it cannot have gone to the peer before.
    ///
    /// Only the bundle's age and the link's decide, the same for an own and a relayed one, and never
    /// whether it was sent before: a peer that keeps its summary back learns no more than a
    /// peer that sends one, which bundles came while the link was up.
    fn first_waits(&self, link: LinkId, id: &[u8; 16]) -> bool {
        let Some(k) = self.links.get(&link) else { return false };
        self.p.m5_first_summary
            && k.peer.summary.is_none()
            && self.stores.kept(id).is_some_and(|h| h.eligible_at_ms < k.up_ms)
            && self.now_ms.saturating_sub(k.up_ms) + self.waited.get(id).copied().unwrap_or(0) < FIRST_SUMMARY_WAIT.as_millis() as u64
    }

    /// Before the peer's first summary: puts those of `ids` that go by contact step 4 (D, D′) in its
    /// queue, or with the ones that wait. The other cases come with the plan. `lacks`: the peer
    /// said that it does not have them (`Refused`).
    fn queue_first(&mut self, link: LinkId, ids: &[[u8; 16]], lacks: bool) {
        for id in ids {
            if self.stores.kept(id).and_then(|h| self.decide(id, h, link, true)).is_none() {
                continue;
            }
            let wait = !lacks && self.first_waits(link, id);
            if let Some(k) = self.links.get_mut(&link)
                && !k.d_queue.contains(id)
                && !k.first_wait.contains(id)
            {
                if wait { k.first_wait.push_back(*id) } else { k.d_queue.push_back(*id) }
            }
        }
    }

    /// Moves what need not wait any longer to the contact-step-4 queue, ahead of what is there. Every
    /// pull asks, and the driver pulls after every tick, so no timer is needed.
    fn end_first_wait(&mut self, link: LinkId) {
        let Some(k) = self.links.get_mut(&link).filter(|k| !k.first_wait.is_empty()) else { return };
        let all = std::mem::take(&mut k.first_wait);
        let (wait, mut go): (VecDeque<[u8; 16]>, VecDeque<[u8; 16]>) = all.into_iter().partition(|id| self.first_waits(link, id));
        if let Some(k) = self.links.get_mut(&link) {
            go.append(&mut k.d_queue);
            k.d_queue = go;
            k.first_wait = wait;
        }
    }

    /// Forgets `link`; whether it was known. What still waited for its first summary has used up
    /// that much of its wait.
    fn drop_link(&mut self, link: LinkId, now_ms: u64) -> bool {
        let Some(k) = self.links.remove(&link) else { return false };
        if k.peer.summary.is_none() {
            for id in k.first_wait {
                *self.waited.entry(id).or_default() += now_ms.saturating_sub(k.up_ms);
            }
        }
        true
    }

    /// (b), (f): decides `id` alone on every link that has a plan and appends it to that link's
    /// own or others queue, so it goes out without waiting for the next re-evaluation.
    fn queue_now(&mut self, id: [u8; 16], own: bool) {
        let (links, first): (Vec<LinkId>, Vec<LinkId>) = self.links.keys().partition(|l| self.links.get(l).is_some_and(|k| k.peer.summary.is_some()));
        if self.p.m5_first_summary {
            for l in first {
                self.queue_first(l, &[id], false);
            }
        }
        for l in links {
            let why = self.stores.kept(&id).map(|h| self.decide_why(&id, h, l, false));
            if why == Some(Err(true))
                && let Some(k) = self.links.get_mut(&l)
            {
                k.summary_held.insert(id);
            }
            let case = why.and_then(|r| r.ok());
            let late_first = self.p.m4c_late_own_first;
            let held = &self.stores.held;
            if let Some(c) = case
                && let Some(k) = self.links.get_mut(&l)
                && !k.own_q.iter().chain(k.oth_q.iter()).any(|(x, _)| *x == id)
            {
                if own {
                    if late_first {
                        place_own(k, id, c, held);
                    } else {
                        k.own_q.push_back((id, c));
                    }
                } else {
                    k.oth_q.push_back((id, c));
                }
            }
        }
    }

    fn receive_bundle(&mut self, b: Bundle, link: Option<LinkId>, now_ms: u64, rng: &mut dyn CryptoRng, out: &mut Vec<Output>) {
        let id = *b.bundle_id();
        let refuse = |out: &mut Vec<Output>, reason| out.push(Output::Event(RouteEvent::Refused { bundle_id: id, reason }));
        // M4 §15.15: a link authenticated as a contact's device bypasses the bucket (ALGORITHMS §6)
        let bound = link.is_some_and(|l| self.bound.contains(&l));
        if let Some(l) = link
            && !bound
            && !self.take_token(l, now_ms)
        {
            // M4 §7.1: name it to the sender, so it re-offers exactly this one
            self.name_refused(l, id, now_ms);
            return refuse(out, "token bucket");
        }
        let pb = postage_bits(b.bundle_id(), b.postage_nonce());
        let unstamped = pb < u32::from(self.p.min_postage(b.kind() == BundleKind::Symbol));
        if unstamped {
            // M4 §15.15 (HLD §8.4: "bundles arriving over an authenticated contact session need
            // none"): only a message bundle for this device itself (not a mailbox, served,
            // private or shared tag), straight from a link bound to a contact's device; it goes
            // to the session alone and is dropped if the session does not open it. One that
            // comes before its link's binding waits briefly (`parked`).
            let for_me = b.kind() != BundleKind::Symbol
                && matches!(self.mine_of(&b), Some(Mine::OwnDevice) | Some(Mine::OwnAccount))
                && !self.private.contains(&b.tags()[0])
                && !self.shared.contains(&b.tags()[0]);
            match link {
                Some(_) if for_me && bound => {}
                Some(l) if for_me && self.links.contains_key(&l) => {
                    if self.parked.iter().any(|(_, _, x)| x.bundle_id() == &id) {
                        return;
                    }
                    if self.parked.iter().filter(|(x, _, _)| *x == l).count() < PARK_MAX {
                        self.parked.push((l, now_ms, b));
                        return;
                    }
                    // M4c A6: the wait is full; named, so the sender offers it again
                    self.name_refused(l, id, now_ms);
                    return refuse(out, "wait full");
                }
                _ => return refuse(out, "postage"),
            }
        }
        // a bundle this node held and released, or consumed itself, within SUMMARY_RELEASED_S is a
        // duplicate too (M3: otherwise a re-sent copy is delivered to the session again)
        // M4 §6.2: a cloaked bundle coming back through a private link (its anchor had it from
        // the sender too) is released to the session
        if let Some(l) = link
            && self.private_links.contains(&l)
            && self.cloaked.contains(&id)
        {
            out.push(Output::Event(RouteEvent::Received { bundle_id: id, link }));
            self.release_cloaked(&id, None, out);
            return;
        }
        if self.holds(&id) || self.released.contains_key(&id) {
            return refuse(out, "duplicate");
        }
        if self.acks.contains(&b.tags()[4]) || self.gossip.contains(&b.tags()[4]) {
            return refuse(out, "acked");
        }
        if self.contribution == Contribution::Paused && self.mine_of(&b).is_none() {
            return refuse(out, "paused");
        }
        out.push(Output::Event(RouteEvent::Received { bundle_id: id, link }));
        let now_min = min_of(now_ms);
        // M4 §6.2: an own bundle on a private tag from a non-private link is carried, not taken
        let cloak = link.is_some_and(|l| !self.private_links.contains(&l)) && self.private.contains(&b.tags()[0]) && self.mine_of(&b).is_some();
        let mine = if cloak { None } else { self.mine_of(&b) };
        let seq = self.stores.next_seq();
        let delay = self.p.mix_delay_min_ms + u64::from(rng.next_u32()) % (self.p.mix_delay_max_ms - self.p.mix_delay_min_ms + 1);
        let from = match link {
            Some(l) => From::Link(l),
            None => From::Internet,
        };
        // E2: a foreign bundle received over radio by an online device is terminal on radio. The
        // receiver cannot tell case G from the others on the wire, so every such bundle is.
        // F1: a bundle is terminal only if the sender listed it in GatewayIds before sending it
        let listed = link.and_then(|l| self.links.get_mut(&l)).is_some_and(|k| k.gateway_in.remove(&id));
        // carried by any relay at most 72 h, whatever the header says; a hold, a mailbox's copy and
        // what goes to the session set their own time below
        let relay_until_min = self.relay_until(&b, now_ms);
        let mut h = Held { copies: b.copies(), store: StoreKind::Relay, stored_expiry_min: relay_until_min, relay_until_min, from, arrival_seq: seq, eligible_at_ms: now_ms + delay, uplinked: false, postage_bits: pb as u8, handed: BTreeSet::new(), via_gateway: listed && mine.is_none(), unsent: true, not_out: false, handed_on: false, given_ms: None, had: BTreeSet::new(), bundle: b };
        match mine {
            Some(Mine::OwnDevice) | Some(Mine::OwnAccount) => {
                // C3: to the session whatever the header expiry; stored only if it fails
                let mut env = Box::new([0u8; 408]);
                if let hp_wire::Payload::Sealed(p) = h.bundle.payload() {
                    env.copy_from_slice(&p[..]);
                }
                let hops_left = h.bundle.hops_left();
                if unstamped {
                    self.unstamped.insert(id);
                }
                self.pending_session.insert(id, h);
                out.push(Output::ToSession { envelope: env, bundle_id: id, hops_left });
                return;
            }
            Some(Mine::Mailbox(o)) => {
                h.store = StoreKind::Mailbox(o);
                h.stored_expiry_min = min_of(now_ms + self.p.mailbox_hold_ms);
            }
            None => {
                if h.bundle.expiry() <= now_min {
                    return refuse(out, "expired");
                }
                // M4 §6.1, §6.3 (anchor): held for its client, apart from the relay store
                if !cloak && let Some(k) = self.anchor_kind(&h.bundle, StoreKind::Relay) {
                    h.place(k);
                }
            }
        }
        let q = self.quotas();
        let mut ev = Vec::new();
        let eligible = h.eligible_at_ms;
        let admitted = self.stores.admit(id, h, &q, &mut ev);
        if cloak && matches!(admitted, Admit::Stored) {
            self.cloaked.insert(id);
        }
        match admitted {
            // (f) decided once its mix delay ends, not at the next re-evaluation
            Admit::Stored if self.p.m3_f => self.arrived.push((eligible, id)),
            Admit::Stored => {}
            Admit::Refused(r) => refuse(out, r),
        }
        for e in ev {
            out.push(Output::Event(RouteEvent::Evicted { bundle_id: e }));
        }
    }

    // ------------------------------------------------------------------------ decisions

    fn peer_has(&mut self, link: LinkId, tags: &[[u8; 8]]) -> bool {
        let Some((period, f)) = self.links.get(&link).and_then(|k| k.peer.interest.as_ref()).map(|(p, f)| (*p, f.clone())) else { return false };
        let salt = self.salt(period);
        tags.iter().any(|t| f.contains(&positions_with(&salt, t)))
    }

    /// The case that applies to `id` on `link` now (spec §7.2), without effects. `d_only`: the
    /// contact-step-4 phase, before the summary vector.
    fn decide(&self, id: &[u8; 16], h: &Held, link: LinkId, d_only: bool) -> Option<Case> {
        self.decide_why(id, h, link, d_only).ok()
    }

    /// As `decide`, and on `Err(true)` the only reason is the peer's summary vector listing a
    /// bundle addressed to the peer (case D otherwise): a Bloom false positive (about 1 %) or a
    /// copy the peer has. Such bundles are decided again when its next summary arrives
    /// (`summary_held`, M4 §15.15).
    fn decide_why(&self, id: &[u8; 16], h: &Held, link: LinkId, d_only: bool) -> Result<Case, bool> {
        let now = self.now_ms;
        // M4 §15.15: an own bundle without postage goes out on its bound link only
        let direct = self.direct.get(id);
        if direct.is_some_and(|d| !d.contains(&link) || !self.bound.contains(&link)) {
            return Err(false);
        }
        let Some(k) = self.links.get(&link) else { return Err(false) };
        // (e) already sent on this link since its last summary
        let h_here = self.p.m3_h && (!self.p.m3_h_m_only || k.frame == FrameSize::M);
        if k.sent_since.get(id).is_some_and(|t| !h_here || now < t + SENT_SINCE_EXPIRY_MS) {
            return Err(false);
        }
        if self.acks.contains(&h.commit()) || self.gossip.contains(&h.commit()) || h.stored_expiry_min <= min_of(now) {
            return Err(false);
        }
        // Paused contribution: own traffic only (M3 §5.8)
        if self.contribution == Contribution::Paused && !h.acts_own() {
            return Err(false);
        }
        // received over this link: no case applies, except F under the E4 diagnostic
        let from_here = h.from == From::Link(link);
        if (from_here && !self.p.focus_no_received_skip) || now < h.eligible_at_ms {
            return Err(false);
        }
        let in_summary = match &k.diag_peer_ids {
            Some(set) if self.p.diag_exact_summary => set.contains(id),
            _ => k.peer.summary.as_ref().is_some_and(|s| bloom_test(&k.salt, s, id)),
        };
        let tags: Vec<[u8; 8]> = h.bundle.tags()[..4].to_vec();
        let mine = self.mine_held(id, &h.bundle);
        let (period, pi) = k.peer.interest.as_ref().map(|(p, f)| (*p, Some(f))).unwrap_or((0, None));
        let peer_i = |ts: &[[u8; 8]]| -> bool {
            let Some(f) = pi else { return false };
            let salt = salt_key(period);
            ts.iter().any(|t| f.contains(&positions_with(&salt, t)))
        };
        let for_peer = mine.is_none() && peer_i(&tags) && !from_here;
        // M5a: what only the author of a bundle knows about it counts for D and D′ alone, where a
        // relay's bundle has the like (below). For a stranger an own bundle is tested as a relayed
        // one: else a peer that claims to hold everything got just the bundles this device wrote
        let own_known = h.acts_own() && (for_peer || d_only || !self.p.m5_alike);
        // M3: an own bundle created after the peer's summary arrived cannot be in it; a Bloom hit
        // is then a false positive, which would hold the bundle back until the next re-evaluation
        // (30 s)
        let in_summary = in_summary && !(own_known && h.eligible_at_ms > k.peer.summary_ms);
        // M4: an own bundle never sent on any link cannot be in any peer's summary (the M3 rule
        // above misses a summary that arrives in the same engine iteration: equal times)
        let in_summary = in_summary && !(self.p.m4_unsent_skips_summary && h.unsent && own_known);
        // (d') the same for a foreign bundle that arrived after the summary: its eligible time is
        // its arrival plus at most the mix delay, so this bound proves arrival after the summary
        // (at most one duplicate send if the peer had it by another path)
        let in_summary = in_summary && !(self.p.m3_dprime && (self.p.m5_alike || !h.acts_own()) && h.eligible_at_ms > k.peer.summary_ms + self.p.mix_delay_max_ms);
        // M4 §15.15: for a bundle addressed to the peer (case D), (d') asks only whether the bundle
        // was still in its mix delay when the summary arrived (its eligible time is later), as (d)
        // does for own bundles: this router could not have sent it before that summary. The bound
        // above missed every bundle that arrived within the mix delay after a summary, and every
        // one whose mix delay a summary fell into; a Bloom false positive (about 1 % per item) then
        // held it, and a relayed first contact waited 37-66 s for one of its 13 request fragments.
        // At most one duplicate, as (d'). Carried and sprayed bundles keep the bound (no extra
        // duplicates among carriers).
        let in_summary = in_summary && !(self.p.m3_dprime && !h.acts_own() && for_peer && h.eligible_at_ms > k.peer.summary_ms);
        // M5a: and one this router has never sent on any link, own or not (D and D′ only). Before
        // `first_waits`, contact step 4 sent it ahead of the summary; now that it comes after it, a
        // false positive must not hold it for 30 s. At most one duplicate, as before
        let in_summary = in_summary && !(self.p.m5_first_summary && h.unsent && (for_peer || d_only));
        // M4 §15.21: an anchor's hold not yet sent on this link is not held back by the summary
        // (see `anchor_sent`); at most one duplicate, which the client refuses. Once a client has had
        // it the summary counts: the one that asks may be the same device with a new key
        let in_summary = in_summary && !(matches!(h.store, StoreKind::Anchor(_) | StoreKind::Reserved(_)) && for_peer && h.had.is_empty() && !k.anchor_sent.contains(id));
        // contact step 4 (`d_only`) sends before the summary vector; once a summary has arrived it
        // is read there too (M4 latency pass, `m4_step4_reads_summary`)
        if in_summary && (!d_only || self.p.m4_step4_reads_summary) {
            return Err(for_peer);
        }
        // D
        // M4 §6.1, §6.3: an anchor's hold goes by D to its client, never to another device whose
        // interest covers the tag, such as another anchor of the same client: with one copy, two
        // anchors handed it to each other and both dropped it (acceptance item 3, 2026-12-09). A
        // link whose device is known (`SetLinkClient`: every internet link) takes the hold only if
        // that device is a client of the hold's tag; a link with no known device (radio, LAN, tests) is
        // decided by interest as before.
        // M4 §6.2, address privacy: an own bundle on a private tag (a publicly reachable
        // inviter's reusable invite: its tag, and the LAN tag its bundle fragments travel on) goes
        // on private links (its anchors) only, by any case, so a requester linked to the inviter
        // never gets the invite's bundle from it (acceptance item 4)
        if h.from == From::Own && self.private.contains(&h.bundle.tags()[0]) && !self.private_links.contains(&link) {
            return Err(false);
        }
        // M5a: to each client of its tags, once
        if h.had.contains(&self.who(link)) {
            return Err(false);
        }
        if matches!(h.store, StoreKind::Anchor(_) | StoreKind::Reserved(_))
            && let Some(on_link) = self.link_client.get(&link)
            && !self.hold_clients(&h.bundle, h.store).contains(on_link)
        {
            return Err(false);
        }
        if for_peer {
            return Ok(Case::D);
        }
        // M4 §15.15: and by D only
        if direct.is_some() {
            return Err(false);
        }
        // M4 §6.1, §6.3 (orch's review, finding 3): an anchor's holds for its clients too
        if matches!(h.store, StoreKind::Anchor(_) | StoreKind::Reserved(_)) {
            return Err(false);
        }
        // D' (C2)
        if let StoreKind::Mailbox(o) = h.store {
            let slot0 = h.bundle.tags()[0];
            if let Some(&(oo, dev)) = self.duty_dev.get(&slot0) {
                if oo == o && let Some(cur) = self.duty_cur.get(&(o, dev)) && peer_i(&[*cur]) {
                    return Ok(Case::Dp);
                }
            } else if self.duty_acct.get(&slot0) == Some(&o) {
                for ((oo, dev), cur) in self.duty_cur.range((o, 0)..(o + 1, 0)) {
                    if *oo == o && !h.handed.contains(dev) && peer_i(&[*cur]) {
                        return Ok(Case::Dp);
                    }
                }
            }
        }
        // M4 (C2): a peer announcing no free store (paused, or full) takes no foreign copies:
        // only D and D′ (above) go to it
        let peer_full = self.p.m4_announce_full && k.peer.hello.as_ref().is_some_and(|hh| hh.store_free_kib == 0);
        // M5a: a bundle whose copies are all handed over goes straight to its recipient only
        if h.copies == 0 {
            return Err(false);
        }
        if d_only || mine.is_some() || h.bundle.hops_left() == 0 || h.via_gateway || peer_full {
            return Err(false);
        }
        if from_here {
            // E4 diagnostic: only focus may go back over the link it came from
            return self.focus(h, k, &tags).then_some(Case::F).ok_or(false);
        }
        // L
        if let Some(r) = &k.peer.reach
            && r.fill_pct() <= self.p.reach_saturation_pct
        {
            // R1 holds the peer's neighbours' filters, built for the peer's period
            let rs = salt_key(if pi.is_some() { period } else { self.period });
            if tags.iter().any(|t| r.contains(&positions_with(&rs, t))) {
                return Ok(Case::L);
            }
        }
        // G
        if k.peer.hello.as_ref().is_some_and(|hh| hh.uplink) && !self.uplinked_ids.contains(id) {
            let any_local = self.links.iter().any(|(l, kk)| {
                let di = kk.peer.interest.as_ref().is_some_and(|(p, f)| {
                    let s = salt_key(*p);
                    tags.iter().any(|t| f.contains(&positions_with(&s, t)))
                });
                let li = kk.peer.reach.as_ref().is_some_and(|r| {
                    let s = salt_key(self.period);
                    r.fill_pct() <= self.p.reach_saturation_pct && tags.iter().any(|t| r.contains(&positions_with(&s, t)))
                });
                let _ = l;
                di || li
            });
            let metered = k.peer.hello.as_ref().is_some_and(|hh| hh.metered);
            let unmetered_other = self.links.values().any(|kk| kk.peer.hello.as_ref().is_some_and(|hh| hh.uplink && !hh.metered));
            if !any_local && (!metered || !unmetered_other) {
                return Ok(Case::G);
            }
        }
        // R
        if h.copies > 1 {
            return Ok(Case::R);
        }
        // F
        if self.focus(h, k, &tags) {
            return Ok(Case::F);
        }
        Err(false)
    }

    fn focus(&self, h: &Held, k: &Link, tags: &[[u8; 8]]) -> bool {
        if h.copies != 1 {
            return false;
        }
        let tags = if self.p.diag_focus_dev_only { &tags[..1] } else { tags };
        if self.p.diag_tbf {
            let Some((pc, pp)) = &k.diag_peer_tbf else { return false };
            let bkt = (self.now_ms / 1000 / self.p.bucket_s) as u16 + 1;
            let sa = self.tbf_heard(&self.tbf_cur, &self.tbf_prev, tags, bkt);
            let sb = self.tbf_heard(pc, pp, tags, bkt);
            return sb > sa + self.p.focus_margin as u16;
        }
        let Some((sk, _)) = &k.peer.sketch else { return false };
        let g = self.p.sketch_guard_pct.map(|g| (g, self.link_sketch_bits(k)));
        let a = crate::filter::recency_guarded(&self.sketch.buckets, tags, g);
        let b = crate::filter::recency_guarded(sk, tags, g);
        if self.p.diag_focus_fresh && b != 0 {
            return false;
        }
        b < self.p.useful && b + self.p.focus_margin < a
    }

    /// The heard-sketch size sent on a link (G3: the same, unfolded, on every link).
    fn link_sketch_bits(&self, _k: &Link) -> u8 {
        self.p.heard_bits_log2
    }

    /// Diagnostics for a case-F transfer: (own recency, peer recency, slot that gave the peer's).
    fn focus_info(&self, h: &Held, link: LinkId) -> Option<(u8, u8, u8)> {
        let k = self.links.get(&link)?;
        let (sk, _) = k.peer.sketch.as_ref()?;
        let all: Vec<[u8; 8]> = h.bundle.tags()[..4].to_vec();
        let tags = if self.p.diag_focus_dev_only { &all[..1] } else { &all[..] };
        let g = self.p.sketch_guard_pct.map(|g| (g, self.link_sketch_bits(k)));
        let a = crate::filter::recency_guarded(&self.sketch.buckets, tags, g);
        let b = crate::filter::recency_guarded(sk, tags, g);
        let slot = (0..tags.len()).find(|&i| crate::filter::recency_guarded(sk, &tags[i..=i], g) == b).unwrap_or(0);
        Some((a as u8, b as u8, slot as u8))
    }

    /// The spike's `heard`: the best (latest) stamp over the tags, each tag's stamp the minimum
    /// over its positions, cur with this period's salt and prev with the previous one; useful only
    /// within the window of 2 buckets.
    fn tbf_heard(&self, cur: &[u16], prev: &[u16], tags: &[[u8; 8]], bkt: u16) -> u16 {
        if cur.is_empty() {
            return 0;
        }
        let (sc, sp) = (salt_key(self.tbf_period), salt_key(self.tbf_period.saturating_sub(1)));
        let mut best = 0u16;
        for t in tags {
            let a = positions_with(&sc, t).iter().map(|&p| cur[usize::from(p & 0x3FFF)]).min().unwrap_or(0);
            let b = positions_with(&sp, t).iter().map(|&p| prev[usize::from(p & 0x3FFF)]).min().unwrap_or(0);
            best = best.max(a).max(b);
        }
        if best + 2 >= bkt { best } else { 0 }
    }

    /// F2 (5) diagnostic: this router's timestamped sketch, for the simulator to hand to a peer.
    pub fn diag_tbf(&self) -> (Vec<u16>, Vec<u16>) {
        (self.tbf_cur.clone(), self.tbf_prev.clone())
    }
    /// F2 diagnostics: the peer's timestamped sketch and exact held ids on `link`.
    pub fn diag_set_peer(&mut self, link: LinkId, tbf: Option<(Vec<u16>, Vec<u16>)>, ids: Option<std::collections::HashSet<[u8; 16]>>) {
        if let Some(k) = self.links.get_mut(&link) {
            if tbf.is_some() {
                k.diag_peer_tbf = tbf;
            }
            if ids.is_some() {
                k.diag_peer_ids = ids;
            }
        }
    }
    /// Ids of every held bundle (F2 (6) diagnostic).
    pub fn held_ids(&self) -> std::collections::HashSet<[u8; 16]> {
        self.stores.held.keys().copied().collect()
    }

    fn build_plan(&mut self, link: LinkId, rng: &mut dyn CryptoRng) {
        let mut own: Vec<(SortKey, [u8; 16], Case)> = Vec::new();
        let mut oth = Vec::new();
        let mut held_back = BTreeSet::new();
        for (id, h) in self.stores.kept_all() {
            let c = match self.decide_why(id, h, link, false) {
                Ok(c) => c,
                Err(true) => {
                    held_back.insert(*id);
                    continue;
                }
                Err(false) => continue,
            };
            let o = h.acts_own();
            let key = (c.class(), order(h), u8::from(!o), -i16::from(h.postage_bits), h.bundle.expiry(), rng.next_u64());
            if o {
                own.push((key, *id, c));
            } else {
                oth.push((key, *id, c));
            }
        }
        own.sort();
        oth.sort();
        // F1: list the planned case-G bundles before they go
        let gs: Vec<[u8; 16]> = own.iter().chain(oth.iter()).filter(|x| x.2 == Case::G).map(|x| x.1).filter(|id| !self.links.get(&link).is_some_and(|k| k.announced.contains(id))).collect();
        for chunk in gs.chunks(hp_wire::consts::GATEWAY_IDS_MAX as usize) {
            if let Some(k) = self.links.get_mut(&link) {
                k.announced.extend(chunk.iter().copied());
            }
            self.queue_msg(link, RouteMsg::GatewayIds(chunk.to_vec()));
        }
        if let Some(k) = self.links.get_mut(&link) {
            k.summary_held = held_back;
            k.planned_r = own.iter().filter(|x| x.2 == Case::R).map(|x| x.1).collect();
            k.own_q = own.into_iter().map(|(_, id, c)| (id, c)).collect();
            k.oth_q = oth.into_iter().map(|(_, id, c)| (id, c)).collect();
            k.next_own = true;
        }
    }

    // ------------------------------------------------------------------------ bundles out

    fn pull(&mut self, link: LinkId, max: usize, now_ms: u64, rng: &mut dyn CryptoRng, out: &mut Vec<Output>) {
        if self.plan_needed.remove(&link) {
            self.build_plan(link, rng);
        }
        self.end_first_wait(link);
        let mut sent = 0;
        // M4 §6.1: anchor holds that wait for the peer's tokens, with the queue each came from
        // (0: contact step 4, 1: own, 2: others), put back in order when this pull ends
        let mut wait: Vec<(u8, [u8; 16], Case)> = Vec::new();
        // HLD §5: an M frame carries two bundles. A bundle waits here for a second one in the same
        // frame; it never waits beyond this pull, and it goes out alone before any route message
        // or announcement, so the order of everything sent is unchanged (route messages are never
        // put behind a bundle that came after them). S frames carry one.
        let Some(frame) = self.links.get(&link).map(|k| k.frame) else { return };
        let mut half: Option<Bundle> = None;
        while sent < max {
            // route messages first
            if self.links.get(&link).is_some_and(|k| !k.out.is_empty()) {
                if let Some(a) = half.take() {
                    sent += push_bundles(out, link, frame, a, None);
                    continue;
                }
                if let Some(pt) = self.links.get_mut(&link).and_then(|k| k.out.pop_front()) {
                    out.push(Output::Frame { link, plaintext: pt });
                    sent += 1;
                }
                continue;
            }
            // M5a: only what the peer's bucket has room for. A bundle taken here counts as sent
            // (its mark, its copies), so one that then waited for tokens behind the router was
            // lost when the link ended first: after every rotation of the LAN identity, and with
            // L, which hands every copy over, for good. Two tokens when two bundles wait, since
            // an M frame carries both. A bound link's receiver takes no tokens (M4 §15.15).
            if self.p.m5_pull_paced && !self.bound.contains(&link) {
                let waiting = self.links.get(&link).map_or(0, |k| k.d_queue.len() + k.own_q.len() + k.oth_q.len());
                let need = if half.is_none() && frame == FrameSize::M && waiting >= 2 { 2000 } else { 1000 };
                if self.peer_tokens(link, now_ms) < need {
                    break;
                }
            }
            // contact step 4, then the plan with own/others alternation
            let next = {
                let Some(k) = self.links.get_mut(&link) else { return };
                if let Some(id) = k.d_queue.pop_front() {
                    Some((id, true, 0, Case::D))
                } else {
                    let pick_own = k.next_own && !k.own_q.is_empty() || k.oth_q.is_empty();
                    let item = if pick_own { k.own_q.pop_front() } else { k.oth_q.pop_front() };
                    if item.is_some() {
                        k.next_own = !pick_own;
                    }
                    item.map(|(id, c)| (id, false, if pick_own { 1 } else { 2 }, c))
                }
            };
            let Some((id, d_only, q, c)) = next else { break };
            // M4 §6.1: an anchor hands its holds to a client no faster than the client's token
            // bucket takes them. A refused one would wait for the client's next summary, and a
            // Bloom false positive there would lose it.
            let anchored = self.stores.held.get(&id).is_some_and(|h| matches!(h.store, StoreKind::Anchor(_) | StoreKind::Reserved(_)));
            if anchored && self.peer_tokens(link, now_ms) < 1000 {
                wait.push((q, id, c));
                continue;
            }
            let need_announce = self.stores.held.get(&id).is_some_and(|h| self.decide(&id, h, link, d_only) == Some(Case::G)) && !self.links.get(&link).is_some_and(|k| k.announced.contains(&id));
            if need_announce {
                if let Some(a) = half.take() {
                    sent += push_bundles(out, link, frame, a, None);
                }
                if let Some(k) = self.links.get_mut(&link) {
                    k.announced.insert(id);
                }
                self.queue_msg(link, RouteMsg::GatewayIds(vec![id]));
                if let Some(pt) = self.links.get_mut(&link).and_then(|k| k.out.pop_front()) {
                    out.push(Output::Frame { link, plaintext: pt });
                    sent += 1;
                }
            }
            if let Some(b) = self.send_bundle(link, &id, d_only, now_ms, out) {
                match half.take() {
                    Some(a) => sent += push_bundles(out, link, frame, a, Some(b)),
                    None if frame == FrameSize::M => half = Some(b),
                    None => sent += push_bundles(out, link, frame, b, None),
                }
                // every bundle takes one of the peer's tokens, but on a bound link
                self.peer_tokens(link, now_ms);
                if !self.bound.contains(&link)
                    && let Some(k) = self.links.get_mut(&link)
                {
                    k.peer_tokens_milli = k.peer_tokens_milli.saturating_sub(1000);
                }
            }
        }
        if let Some(a) = half {
            push_bundles(out, link, frame, a, None);
        }
        if let Some(k) = self.links.get_mut(&link) {
            for (q, id, c) in wait.into_iter().rev() {
                match q {
                    0 => k.d_queue.push_front(id),
                    1 => k.own_q.push_front((id, c)),
                    _ => k.oth_q.push_front((id, c)),
                }
            }
        }
    }

    /// Re-decides `id` now and, if a sending case applies, performs it and returns the bundle to
    /// frame (`pull` puts two in an M frame).
    fn send_bundle(&mut self, link: LinkId, id: &[u8; 16], d_only: bool, now_ms: u64, out: &mut Vec<Output>) -> Option<Bundle> {
        let _ = now_ms;
        let h = self.stores.kept(id)?;
        let case = self.decide(id, h, link, d_only)?;
        if !matches!(case, Case::D | Case::Dp) {
            self.first_given(id);
        }
        let h = self.stores.kept(id)?;
        let cloaked_copy = (self.cloaked.contains(id) && self.private_links.contains(&link)).then(|| h.clone());
        let focus = if case == Case::F { self.focus_info(h, link) } else { None };
        let anchored_hold = matches!(h.store, StoreKind::Anchor(_) | StoreKind::Reserved(_));
        if let Some(k) = self.links.get_mut(&link) {
            k.sent_since.insert(*id, self.now_ms);
            if anchored_hold {
                k.anchor_sent.insert(*id);
            }
        }
        self.waited.remove(id);
        self.links.get(&link)?;
        let mut b = h.bundle.clone();
        let copies = h.copies;
        let give = match case {
            Case::D | Case::Dp | Case::G | Case::F => 1,
            Case::L => copies,
            Case::R => copies / 2,
        };
        if b.set_copies(give.max(1)).is_err() {
            return None;
        }
        let hops = if case == Case::Dp { b.hops_left() } else { b.hops_left().saturating_sub(1) };
        b.set_hops_left(hops);
        // effects
        let mut delete = false;
        // M4 §6.1: an anchor's hold stays for the other clients of its tag, and for this one until its
        // summary lists it (M5a). Bundles that are never acknowledged (request fragments, the chunks
        // of long content) stay until they expire, but make room first (`Held::had`)
        let anchored = matches!(h.store, StoreKind::Anchor(_) | StoreKind::Reserved(_)) && case == Case::D;
        // M4 deferred delete: L, F and R's given copies wait for the peer's next summary
        let defer = self.p.m4_deferred_delete && h.bundle.kind() != BundleKind::Symbol && matches!(case, Case::L | Case::F | Case::R);
        // M5a: L and F take the copies, not the bundle. A hand-over can be lost (the link ends before
        // the peer's next summary, or the peer spends the copies on a link that is dead), and what
        // this node gave away nobody hands back, since its summary lists it. The same for the
        // bundle's author and for any relay: if only the author kept it, a neighbour could tell
        let stays = self.p.m5_stays && matches!(case, Case::L | Case::F) && h.bundle.kind() != BundleKind::Symbol;
        if defer {
            let whole = matches!(case, Case::L | Case::F).then(|| h.clone());
            self.handed.push(Handed { link, id: *id, give: give.max(1), whole, case });
        }
        if let Some(h) = self.stores.held.get_mut(id) {
            h.unsent = false;
            h.not_out = false;
            match case {
                Case::D => {
                    if anchored {
                        // stays
                    } else if h.copies > 1 {
                        h.copies -= 1;
                    } else if !self.p.diag_keep_last {
                        delete = true;
                    }
                }
                Case::Dp => {
                    let slot0 = h.bundle.tags()[0];
                    if !self.duty_dev.contains_key(&slot0) {
                        // a non-acked bundle: record the owner device it went to
                        if let StoreKind::Mailbox(o) = h.store {
                            for ((oo, dev), _cur) in self.duty_cur.range((o, 0)..(o + 1, 0)) {
                                if *oo == o && !h.handed.contains(dev) {
                                    h.handed.insert(*dev);
                                    break;
                                }
                            }
                        }
                    }
                }
                Case::L | Case::F if stays => {}
                Case::L | Case::F => delete = true,
                Case::G => {
                    h.uplinked = true;
                    if self.p.g_costs_token && h.copies > 1 {
                        h.copies -= 1;
                    }
                }
                Case::R => h.copies -= give,
            }
        }
        if case == Case::G {
            self.uplinked_ids.insert(*id);
        }
        if stays {
            self.stores.change(id, |h| {
                h.copies = 0;
                h.handed_on = h.from == From::Own;
            });
        }
        if delete {
            self.stores.remove(id);
        }
        if (delete || stays) && self.p.summary_released {
            self.released.insert(*id, self.now_ms);
        }
        out.push(Output::Event(RouteEvent::Transfer { bundle_id: *id, case, link, hops_left: hops, focus }));
        // M4 §6.2: a cloaked own bundle handed over a private link (to this device's anchor)
        // now goes to the session, as if it had come back through the anchor
        if self.private_links.contains(&link) {
            self.release_cloaked(id, cloaked_copy, out);
        }
        Some(b)
    }

    /// M5a: an own bundle goes to a stranger for the first time. From now on a restart does not make
    /// it new again (`PersistChange::Own`), and its author shows it for as long as a relay would
    /// that got it now (§5.3): 72 h, or its header's time if that is less.
    fn first_given(&mut self, id: &[u8; 16]) {
        let Some(h) = self.stores.held.get(id) else { return };
        if h.store != StoreKind::Own || h.given_ms.is_some() {
            return;
        }
        let until = self.relay_until(&h.bundle, self.now_ms);
        let now_ms = self.now_ms;
        self.stores.change(id, |h| {
            h.given_ms = Some(now_ms);
            h.relay_until_min = until;
            h.stored_expiry_min = until;
        });
    }

    /// M4 §6.2: a cloaked bundle goes to the session (it passed, or came back through, an anchor):
    /// the held copy if any, else `copy`.
    fn release_cloaked(&mut self, id: &[u8; 16], copy: Option<Held>, out: &mut Vec<Output>) {
        if !self.cloaked.remove(id) {
            return;
        }
        let held = self.stores.held.get(id).cloned();
        if held.is_some() {
            self.stores.remove(id);
        }
        let Some(mut h) = held.or(copy) else { return };
        h.place(StoreKind::Relay);
        let mut env = Box::new([0u8; 408]);
        if let hp_wire::Payload::Sealed(p) = h.bundle.payload() {
            env.copy_from_slice(&p[..]);
        }
        let hops_left = h.bundle.hops_left();
        self.released.remove(id);
        self.pending_session.insert(*id, h);
        out.push(Output::ToSession { envelope: env, bundle_id: *id, hops_left });
    }

    // ------------------------------------------------------------------------ oracle

    /// The oracle hand-overs of this (online) device (spec §12.6). `lookup(tag, bundle_id)`
    /// returns the online devices registered for `tag` that do not hold the bundle. Returns
    /// `(target, bundle with copies 1)`; copies are adjusted here.
    pub fn oracle_round(&mut self, now_ms: u64, lookup: &mut OracleLookup<'_>) -> Vec<(u32, Bundle)> {
        self.now_ms = now_ms;
        let mut out = Vec::new();
        let ids: Vec<[u8; 16]> = self.stores.held.keys().copied().collect();
        for id in ids {
            let Some(h) = self.stores.held.get(&id) else { continue };
            if self.acks.contains(&h.commit()) || h.stored_expiry_min <= min_of(now_ms) || self.direct.contains_key(&id) {
                continue;
            }
            let mut b = h.bundle.clone();
            if b.set_copies(1).is_err() {
                continue;
            }
            match h.store {
                StoreKind::Mailbox(o) => {
                    let slot0 = h.bundle.tags()[0];
                    if let Some(&(oo, dev)) = self.duty_dev.get(&slot0) {
                        if oo == o && let Some(cur) = self.duty_cur.get(&(o, dev)) {
                            for t in lookup(cur, &id) {
                                out.push((t, b.clone()));
                            }
                        }
                    } else if self.duty_acct.get(&slot0) == Some(&o) {
                        let devs: Vec<(usize, [u8; 8])> = self.duty_cur.range((o, 0)..(o + 1, 0)).map(|((_, d), t)| (*d, *t)).collect();
                        let handed = h.handed.clone();
                        for (d, t) in devs {
                            if handed.contains(&d) {
                                continue;
                            }
                            let targets = lookup(&t, &id);
                            if !targets.is_empty()
                                && let Some(hh) = self.stores.held.get_mut(&id)
                            {
                                hh.handed.insert(d);
                            }
                            for tt in targets {
                                out.push((tt, b.clone()));
                            }
                        }
                    }
                }
                _ => {
                    if self.mine_held(&id, &h.bundle).is_some() {
                        continue;
                    }
                    let tags = h.bundle.tags();
                    let rec = lookup(&tags[0], &id);
                    if !rec.is_empty() {
                        for t in rec {
                            out.push((t, b.clone()));
                        }
                        continue;
                    }
                    // M4 §6.1: an anchor's holds go to their recipient only
                    if matches!(h.store, StoreKind::Anchor(_) | StoreKind::Reserved(_)) {
                        continue;
                    }
                    let mut copies = h.copies;
                    for t in &tags[1..4] {
                        for target in lookup(t, &id) {
                            if copies > 1 {
                                copies -= 1;
                                out.push((target, b.clone()));
                            }
                        }
                    }
                    if let Some(hh) = self.stores.held.get_mut(&id) {
                        hh.copies = copies;
                    }
                }
            }
        }
        out
    }

    // ------------------------------------------------------------------------ simulator hooks

    /// Whether a current neighbour other than `except` listens for one of `tags` (for the
    /// simulated `PathProbe`, spec §9).
    pub fn has_live_neighbour(&mut self, tags: &[[u8; 8]], except: LinkId) -> bool {
        let links: Vec<LinkId> = self.links.keys().copied().filter(|l| *l != except).collect();
        links.into_iter().any(|l| self.peer_has(l, tags))
    }

    /// Gossip comparison (spec §12.9): every ack secret this node holds.
    #[cfg(feature = "sim")]
    pub fn ack_entries(&self) -> Vec<([u8; 16], u32)> {
        self.acks.entries()
    }
    /// Gossip comparison: take an ack without verification (the spike's ideal rule).
    #[cfg(feature = "sim")]
    pub fn gossip_ack(&mut self, secret: [u8; 16], expiry_min: u32) -> Vec<[u8; 16]> {
        let c = commit_of(&secret);
        if self.acks.contains(&c) {
            return vec![];
        }
        self.acks.insert(c, secret, expiry_min, self.p.ack_table_max);
        let ids = self.stores.ids_with_commit(&c);
        for id in &ids {
            self.stores.remove(id);
        }
        self.own_secrets.remove(&c);
        ids
    }
}

/// The priority a held bundle is sent in, lowest first: its own, with an anchor's held requests
/// (`StoreKind::Reserved`) after every other bundle. A request's sender chooses its priority, so a
/// flood on a reserved tag could otherwise go to a returning client before its held messages
/// (M4 §6.3: "held ordinary messages are unaffected").
/// M4c decision 5 (the owner, 2026-12-12): puts own bundle `id` (case `c`), decided after the
/// link's plan, in the own queue:
/// - after everything queued of its class or a lower one, so the plan's class order holds and
///   bundles of one class keep the order they were queued in;
/// - for case R, also ahead of the plan's own case-R bundles. Those are spray copies already
///   waiting when the link came up (after a first contact: the setup and identity copies, sprayed
///   for up to 72 h because they carry no routing ack). So a new message no longer waits for the
///   peer's tokens (TOKEN_BURST, then TOKEN_RATE_M) to take them all first;
/// - but never ahead of a queued bundle with the same destination tag (`tags[0]`), such as a setup
///   its message needs: those move up with it, in their order, just ahead of it.
///
/// Only the order of this router's own queue changes, from what the router already has: which
/// plan put a bundle in the queue, its case and its routing tag. Nothing is added, removed, held
/// longer or refused differently; no constant, field or message changes; the peer's tokens limit
/// the link as before. A peer could already tell the bundles queued after the plan by where they
/// came (at the end); they now come first. A carrier passes bundles on in its own plan's order
/// (class, priority, postage, expiry, random), as before, and the recipient holds an envelope that
/// comes before its session (§6.5).
fn place_own(k: &mut Link, id: [u8; 16], c: Case, held: &BTreeMap<[u8; 16], Held>) {
    let dest = |x: &[u8; 16]| held.get(x).map(|h| h.bundle.tags()[0]);
    let to = dest(&id);
    let base = k.own_q.iter().position(|(x, e)| e.class() > c.class() || (c == Case::R && *e == Case::R && k.planned_r.contains(x))).unwrap_or(k.own_q.len());
    // older bundles to the same tag behind `base` move up to it, in their order
    let mut tail: VecDeque<([u8; 16], Case)> = k.own_q.split_off(base);
    let (same, rest): (VecDeque<_>, VecDeque<_>) = tail.drain(..).partition(|(x, _)| to.is_some() && dest(x) == to);
    k.own_q.extend(same);
    k.own_q.push_back((id, c));
    k.own_q.extend(rest);
}

fn order(h: &Held) -> u8 {
    let reserved = matches!(h.store, StoreKind::Reserved(_));
    h.bundle.priority() + if reserved { hp_wire::consts::BUNDLE_PRIORITY_MAX + 1 } else { 0 }
}

pub fn commit_of(secret: &[u8; 16]) -> [u8; 8] {
    let h = hash(secret);
    let mut c = [0u8; 8];
    c.copy_from_slice(&h[..8]);
    c
}

/// The current interest positions of `tag` (for tests).
pub fn tag_positions(t: &[u8; 8], now_ms: u64) -> [u16; 4] {
    positions(t, period_of(now_ms))
}

/// Puts `a` (and `b`, on an M link) in one bundle frame on `link` (HLD §5); returns the frames
/// pushed. Bundles have a fixed size and two fit an M frame, so the encoding does not fail; if it
/// did, each bundle would go in a frame of its own.
fn push_bundles(out: &mut Vec<Output>, link: LinkId, frame: FrameSize, a: Bundle, b: Option<Bundle>) -> usize {
    let f = Frame::Bundles(Box::new(a), b.map(Box::new));
    if let Ok(pt) = f.encode(frame) {
        out.push(Output::Frame { link, plaintext: pt });
        return 1;
    }
    let Frame::Bundles(a, b) = f else { return 0 };
    let mut n = 0;
    for x in std::iter::once(a).chain(b) {
        if let Ok(pt) = Frame::Bundles(x, None).encode(frame) {
            out.push(Output::Frame { link, plaintext: pt });
            n += 1;
        }
    }
    n
}
