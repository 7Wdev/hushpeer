//! The internet node (M4 spec §2–§4, C2 tiers 1–2): one async actor owning the DHT, the shared
//! socket (`HookSocket`) and the internet QUIC endpoint.
//!
//! - Publishes this device's presence (§3.2) every `PRESENCE_REPUBLISH`, at each epoch start and
//!   when its addresses change: the reflexive IPv4, the mapped port (N9: "mapped, unverified")
//!   and the internet `node_key`.
//! - For each contact device the node gives it, looks up presence (epochs e and e−1) while no
//!   internet link to that device is up, and races its candidates (`race`). A dial must reach
//!   the `node_key` named in presence; the link is then attached to the link manager as
//!   `Internet`. Inbound connections are attached too.
//! - The node reports links to the actor (`LinkUp`, `LinkDown`) so a race restarts when its link
//!   drops.
//!
//! Not in this step: tiers 3–5, anchors, the knock, IPv6 sockets, the 24 h identity rotation,
//! last-known endpoints (P3), NAT classification in presence (sent as `Unknown`).

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::net::{Ipv4Addr, Ipv6Addr, SocketAddr, SocketAddrV4, SocketAddrV6};
use std::sync::Arc;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use hp_crypto::{Ed25519PublicKey, HybridSigningKey, SecretBytes};
use hp_link::{CloseReason, LinkId, LinkKind, ManagerHandle, NodeId, NodeIdentity, QuicNode};
use hp_wire::consts::{ANCHORS_MAX, ANCHORS_MIN, FRAME_M_PLAIN, KNOCK_POLL, KNOCK_POLL_FAST, LEG_REPROBE, PRESENCE_EPOCH, PRESENCE_LOOKUP_RETRY, PRESENCE_REPUBLISH, RELAY_ANNOUNCE};
use hp_wire::net::{CloseReason as RelayCloseReason, NetMsg, NetPart, NetReassembly, RegStatus, RegisterItem, RegisteredItem, ThereStatus, CAP_DATA_RELAY, CHANNEL_NET, REG_HELD, REG_INVITE_BUNDLE_FOLLOWS, REG_RESERVED_INVITE_TAG};
use hp_wire::presence::{Anchor, NatClass, PresencePlain};
use hp_wire::{Endpoint, Frame, FrameSize};
use n0_mainline::Dht;
use subtle::ConstantTimeEq;
use tokio::sync::mpsc;

use crate::race::{self, Candidates, Race};
use crate::dht::DhtApi;
use crate::punch::{self, PunchPlain};
use crate::stream_dgram::{StreamDatagrams, CIRCUIT_PEER};
use crate::tagdir::{self, Sealed, Served, Tag, Tags};
use crate::relay::{self as relay_id, RelayIdentity};
use crate::{knock, portmap, presence, HookSocket};
use lookups::For;

mod announce;
mod bound;
mod beacon;
mod choice;
mod circuits;
mod lookups;
mod passing;
mod past;
mod recovery;
mod taking;
mod targets;
mod there;

pub use beacon::{Anchors, By, Holder};
pub use past::AnchorsHad;

/// A client looks for relays this often while it has fewer than `ANCHORS_MIN` anchors.
const ANCHOR_SEARCH: Duration = Duration::from_secs(30);
/// How long after the first relay found the search waits for the others (orch, 2026-12-30): a lookup that
/// takes its [`LOOKUP_MAX`] must not leave a new device without an anchor for that long.
const RELAYS_WAIT: Duration = Duration::from_secs(5);
/// A client that left an anchor which had no room for its tags doesn't take it again for this long.
const ANCHOR_FULL_AWAY: Duration = Duration::from_secs(3600);
/// A dialed relay candidate must send a valid `RelayHello` within this time.
const HELLO_WAIT: Duration = Duration::from_secs(10);
/// A client asks for the holders (`IH_held`) of the tags that only its contacts know this often (§6.1).
const COLLECT_EVERY: Duration = Duration::from_secs(60);
/// A sender looks up a still-unlinked tag again after 5 s, doubling to this (a tag that stops
/// being requested, i.e. became linked, is forgotten, so its next loss is looked up at once).
const SEEK_EVERY: Duration = Duration::from_secs(60);
const SEEK_FIRST_RETRY: Duration = Duration::from_secs(5);
/// At most this many `IH_held` lookups per collection (§6.1: batched, at most 32 per minute).
const COLLECT_BATCH: usize = 32;
/// A lookup of anchors or holders keeps its place no longer than this (its end is at 10 s at p95).
const LOOKUP_MAX: Duration = Duration::from_secs(30);
/// The tags of `tags` due for a lookup now, with backoff: after 5 s, doubling to 60 s. Tags no
/// longer requested are forgotten, so a tag requested again is looked up at once.
fn due_tags<K: Copy + Eq + std::hash::Hash>(state: &mut HashMap<K, (u64, u64)>, tags: &[K], now: u64) -> Vec<K> {
    state.retain(|t, _| tags.contains(t));
    let mut due = Vec::new();
    for t in tags {
        let (next, gap) = state.get(t).copied().unwrap_or((0, 0));
        if now < next {
            continue;
        }
        let gap = if gap == 0 { SEEK_FIRST_RETRY.as_millis() as u64 } else { (gap * 2).min(SEEK_EVERY.as_millis() as u64) };
        state.insert(*t, (now + gap, gap));
        due.push(*t);
    }
    due
}

/// The header of a relayed circuit's stream: "HPRC" ‖ circuit_id (§4.6).
const CIRCUIT_MAGIC: &[u8; 4] = b"HPRC";

/// The knock's initiator sends Initials this long (spec §4.4: 35 s, a little more than
/// `KNOCK_POLL`, so a target polling every 30 s sees the announcement in time).
const KNOCK_DIAL: Duration = Duration::from_secs(35);
/// Interval of the knock's Initials (spec §4.4).
const KNOCK_INITIAL_EVERY: Duration = Duration::from_millis(500);
/// How long after the knock dial tier 5 (the relayed circuit) starts if no direct link came up
/// (M4 latency pass, owner-approved design, stand-in 2026-12-03; provisional for orch). Spec §4.1
/// said `PUNCH_WINDOW` + 1 s (6 s): tier 5 for a pair that needs it then took 6.3–9.8 s against a
/// 2 s target. A direct link that comes up later still replaces the relayed one (`hp-link`:
/// direct beats relayed), so starting early costs a circuit at the anchor, not the direct path.
const RELAY_GRACE: Duration = Duration::from_secs(1);
/// How long an initiator waits for an answer to its `RelayOpen` (accept or close) before it gives
/// the circuit up and asks again, and how many times it asks per tier-5 attempt (M4 §15.15,
/// stand-in 2026-12-03; provisional for orch). The request can be lost with the link it went on;
/// before this, an unanswered circuit stayed pending and tier 5 was never tried again for that
/// contact until a restart.
const CIRCUIT_RETRY: Duration = Duration::from_secs(3);
const CIRCUIT_TRIES: u8 = 3;
/// Relay: a circuit stream that comes before its `RelayOpen` (the initiator sends both at once,
/// M4 §15.15) is held this long, at most `EARLY_STREAMS_PER_LINK` per link, then dropped
/// (implementation constants, not HLD §17).
const EARLY_STREAM_HOLD: Duration = Duration::from_secs(5);
const EARLY_STREAMS_PER_LINK: usize = 4;

/// A client registers again at an anchor that refused some of its tags after this long, then after
/// twice the time before, at most `REGISTER_AGAIN_MAX_MS` (not HLD §17 constants).
const REGISTER_AGAIN_MS: u64 = 5_000;
const REGISTER_AGAIN_MAX_MS: u64 = 600_000;
/// `invite_knock` announcements are renewed this often (DHT peers keep them about 30 min).
const INVITE_REANNOUNCE: Duration = Duration::from_secs(5 * 60);
/// §15.31 (e): a contact device that answered a dial with another node key (it restarted) is
/// looked up again at once, at most this often, so whoever holds its old address cannot trigger
/// lookups on demand.
const REKEY_LOOKUP_EVERY_MS: u64 = 10_000;
/// §15.34: the node key of link `link_peer` if it may be matched to contact device `k`: the
/// device must be one this node keeps (`contacts`), and the link must be up. A binding for any
/// other device (not a contact, or unknown) matches nothing.
fn bound_target(contacts: &[([u8; 32], [u8; 16])], link_peer: Option<NodeId>, k: ([u8; 32], [u8; 16])) -> Option<NodeId> {
    if contacts.contains(&k) { link_peer } else { None }
}

/// §15.31: whether a lookup that ended (`found`) is retried at once: a miss, while unlinked, once.
fn retry_now(found: bool, linked: bool, retried: bool) -> bool {
    !found && !linked && !retried
}

/// §15.31 (e): whether a key mismatch may bring a lookup forward now (once per
/// `REKEY_LOOKUP_EVERY_MS` per contact device; `last` 0 = never).
fn rekey_due(last: u64, now: u64) -> bool {
    last == 0 || now >= last.saturating_add(REKEY_LOOKUP_EVERY_MS)
}

/// An address found on an `invite_knock` is dialed again at most this often.
const INVITE_REDIAL: Duration = Duration::from_secs(2 * 60);

/// M4 §15.28 (lever 1), anchor: invite punches forwarded per invite tag, a burst of 4, then one
/// per second; and per link, a burst of 2, then one per 2 s (implementation constants, not HLD
/// §17). A message over either limit is dropped without an answer.
const INVITE_PUNCH_TAG_BURST: f64 = 4.0;
const INVITE_PUNCH_TAG_EVERY_MS: u64 = 1000;
const INVITE_PUNCH_LINK_BURST: f64 = 2.0;
const INVITE_PUNCH_LINK_EVERY_MS: u64 = 2000;
/// Joiner: invite punches per link and invite, at least this far apart.
const INVITE_PUNCH_PER_LINK: u8 = 5;
const INVITE_PUNCH_GAP_MS: u64 = 2000;
/// The cap of each punch nonce cache (the inviter's for invite punches, and tier 3's): when
/// full (only holders of the key can fill it), further punches are not acted on until entries
/// expire.
const PUNCH_NONCES_MAX: usize = 1024;

/// M4 §15.28 (lever 1): the invite punch's state, in every role.
#[derive(Default)]
struct InvitePunchState {
    /// Inviter: (invite tag, punch key) of this device's open single-use invites.
    own: Vec<([u8; 8], SecretBytes<32>)>,
    /// Joiner: (invite tag, punch key) of its single-use joins not yet done.
    joins: Vec<([u8; 8], SecretBytes<32>)>,
    /// Joiner: per (link, invite tag), the punches sent and the last one (Unix ms).
    sent: HashMap<(LinkId, [u8; 8]), (u8, u64)>,
    /// Inviter: nonces of invite punches acted on → forget after (Unix ms): replays are dropped.
    nonces: HashMap<[u8; 16], u64>,
    /// Anchor: token buckets (tokens, last refill Unix ms) per invite tag and per link.
    per_tag: HashMap<[u8; 8], (f64, u64)>,
    per_link: HashMap<LinkId, (f64, u64)>,
}

/// A token bucket of `burst` tokens refilled at one per `every_ms`: true if a token was taken.
fn take_token(b: &mut (f64, u64), burst: f64, every_ms: u64, now: u64) -> bool {
    b.0 = (b.0 + now.saturating_sub(b.1) as f64 / every_ms as f64).min(burst);
    b.1 = now;
    if b.0 >= 1.0 {
        b.0 -= 1.0;
        true
    } else {
        false
    }
}

/// M4 §4.5 and §15.28: the targets of a punch request that opened (tier 3's or an invite
/// punch). It must not be a replay: `nonces` keeps each nonce for twice the
/// ± `PUNCH_CLOCK_SKEW_S` window, at most `PUNCH_NONCES_MAX` of them, and fails closed when full.
/// The targets are `observed` and the candidates on its IP. Hardening (§15.28, and tier 3 since
/// 2026-12-10): never another IP, so a holder of the key cannot point the punches at a third
/// party.
fn punch_targets(p: PunchPlain, observed: &Endpoint, nonces: &mut HashMap<[u8; 16], u64>, now_ms: u64) -> Option<Vec<SocketAddrV4>> {
    let obs = endpoint_v4(observed)?;
    nonces.retain(|_, until| *until > now_ms);
    if nonces.contains_key(&p.nonce) || nonces.len() >= PUNCH_NONCES_MAX {
        return None;
    }
    nonces.insert(p.nonce, now_ms + (2 * punch::PUNCH_CLOCK_SKEW_S + 1) * 1000);
    let mut to: Vec<SocketAddrV4> = p.candidates.into_iter().filter(|c| c.ip() == obs.ip()).collect();
    to.push(obs);
    to.sort();
    to.dedup();
    Some(to)
}

/// M4 §15.28 (lever 1), inviter: whether to act on a forwarded invite punch, and toward what.
/// It must open under the punch key of one of `own` (this device's open single-use invites: a
/// handful of AEAD opens) and be in time (± `PUNCH_CLOCK_SKEW_S`); then `punch_targets` decides.
/// Returns the targets and the joiner's `node_key`.
fn invite_punch_targets(own: &[([u8; 8], SecretBytes<32>)], nonces: &mut HashMap<[u8; 16], u64>, observed: &Endpoint, sealed: &[u8; hp_wire::consts::PUNCH_SEALED_LEN], now_s: u64, now_ms: u64) -> Option<(Vec<SocketAddrV4>, NodeId)> {
    endpoint_v4(observed)?;
    let p = own.iter().find_map(|(_, k)| punch::open_invite(sealed, k, now_s))?;
    let joiner = p.node_key;
    Some((punch_targets(p, observed, nonces, now_ms)?, joiner))
}

/// M4 §15.28, inviter: whether an acted-on invite punch starts a dial loop toward `a`: only if
/// none was started for it (by a punch or the invite knock) within `KNOCK_DIAL`, the length of a
/// dial loop. Without this, each of the joiner's resends started another loop, and the extra
/// connections cost handshakes on a phone.
fn needs_dial(dialed: &HashMap<SocketAddrV4, u64>, a: &SocketAddrV4, now: u64) -> bool {
    dialed.get(a).is_none_or(|t| now >= t + KNOCK_DIAL.as_millis() as u64)
}

/// An IPv4-mapped `Endpoint` as an IPv4 address (none for IPv6).
fn endpoint_v4(e: &Endpoint) -> Option<SocketAddrV4> {
    (e.addr[..10] == [0; 10] && e.addr[10..12] == [0xff, 0xff]).then(|| SocketAddrV4::new(Ipv4Addr::new(e.addr[12], e.addr[13], e.addr[14], e.addr[15]), e.port))
}

/// A contact device's key: (account, device id).
type DevKey = ([u8; 32], [u8; 16]);

/// A contact device the node keeps reachable.
pub struct ContactDevice {
    pub account: [u8; 32],
    pub device_id: [u8; 16],
    /// The Ed25519 part of the device's DSK (presence is blinded from it).
    pub a: Ed25519PublicKey,
    pub addr_key: SecretBytes<32>,
}

/// This device's presence material.
pub struct Own {
    pub dsk_seed: SecretBytes<64>,
    pub addr_key: SecretBytes<32>,
    pub device_id: [u8; 16],
}

/// §4.1 tier 1 (§15.27 lever (d)): where a contact device's internet node was reached in the
/// previous session, with its node key. Dialed at start, before any DHT step; a link is kept only
/// if the peer proves that key (the address alone is never trusted). `Debug` names nothing.
#[derive(Clone, PartialEq, Eq)]
pub struct KnownEndpoint {
    pub account: [u8; 32],
    pub device_id: [u8; 16],
    pub node_key: NodeId,
    pub addr: SocketAddr,
}

impl std::fmt::Debug for KnownEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("KnownEndpoint")
    }
}

/// §15.27 lever (d): a direct link to a contact device came up, from or to `addr`, with the
/// device's `node_key` (authenticated by the link's handshake). The engine keeps it for the next
/// start (P3). `Debug` names nothing.
#[derive(Clone, PartialEq, Eq)]
pub struct ContactEndpoint {
    pub account: [u8; 32],
    pub device_id: [u8; 16],
    pub node_key: NodeId,
    pub addr: SocketAddr,
}

impl std::fmt::Debug for ContactEndpoint {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ContactEndpoint")
    }
}

pub struct NetConfig {
    /// Try a UPnP port mapping (N9).
    pub portmap: bool,
    /// DHT bootstrap nodes; `None` = the public ones (tests use a local DHT).
    pub bootstrap: Option<Vec<String>>,
    /// Bind the DHT socket to this port (0 = random).
    pub port: u16,
    /// Tests only: publish this address as the reflexive IPv4 and its port as the mapped port,
    /// instead of learning them (a localhost DHT has no reflexive address; no UPnP).
    pub advertise: Option<SocketAddrV4>,
    /// Tests only (`hp-netsim`): take the relay role without the probe-verified reachability of
    /// §3.4 (the probe protocol is not built yet, so production never takes the role).
    pub relay: bool,
    /// The relay proof of work's bits: `RELAY_POW_BITS` in production; tests use fewer.
    pub pow_bits: u32,
    /// Look for anchors (production: always). Tests switch it off to make a node that is linked
    /// to no relay (a sender that must use the tag directory).
    pub anchors: bool,
    /// Spec §3.1: DHT nodes cached from the last session (`net_nodes`), tried at bootstrap
    /// besides the public hosts.
    pub cached_nodes: crate::dht::NodeCache,
    /// §15.27 lever (d): contact devices' last known endpoints, dialed at start (tier 1).
    pub last_endpoints: Vec<KnownEndpoint>,
    /// §15.35: the contact devices to keep reachable, as `SetContacts` would give them, at start:
    /// a tier-1 link counts as the contact's at once.
    pub contacts: Vec<ContactDevice>,
    /// §6.1: the anchors that this device had, over a restart (`NetEvent::AnchorsHad`).
    pub past_anchors: AnchorsHad,
    /// §15.35: bootstrap from `cached_nodes` alone (IP literals: no DNS on the start path) instead
    /// of adding them to the public hosts. The engine sets it only for a fresh, large enough cache;
    /// an empty routing table after `NODE_CACHE_FALLBACK` then reports `NetEvent::CacheStale`.
    pub cached_only: bool,
}

impl NetConfig {
    /// Production defaults: no fixed port, the public DHT, no test overrides.
    pub fn new(portmap: bool) -> Self {
        Self { portmap, bootstrap: None, port: 0, advertise: None, relay: false, pow_bits: hp_wire::consts::RELAY_POW_BITS, anchors: true, cached_nodes: crate::dht::NodeCache::default(), last_endpoints: Vec::new(), contacts: Vec::new(), past_anchors: AnchorsHad::default(), cached_only: false }
    }
}

pub enum NetCmd {
    SetContacts(Vec<ContactDevice>),
    SetOwn(Own),
    LinkUp { id: LinkId, peer: NodeId },
    LinkDown { id: LinkId },
    /// The link `id`, reported up next, is a relayed leg (tier 5). M4 §15.15: the node then tells
    /// the app which contact device it reaches (`NetEvent::ContactPath`).
    RelayedLink(LinkId),
    /// §15.34: the engine verified a link binding (§15.15) for link `link` inside the session with
    /// this contact device: the link's other end holds the link secret and the session's keys, so
    /// it is that device. The device is linked at once, with the link's node key (authenticated by
    /// the handshake), instead of after a presence lookup. Ignored unless the device is one of the
    /// contact devices this node keeps (`SetContacts`) and the link is up.
    ContactBound { link: LinkId, account: [u8; 32], device_id: [u8; 16] },
    /// M4 §15.15 (provisional for orch): the contact devices whose last link was relayed. Their
    /// tier 5 starts together with the knock dial instead of `RELAY_GRACE` after it.
    SetRelayFirst(Vec<([u8; 32], [u8; 16])>),
    /// A link-control frame body on the net channel (first byte `CHANNEL_NET`), from link `link`.
    NetFrame { link: LinkId, body: Vec<u8> },
    /// An extra stream the peer opened on link `link` (a relayed circuit, §4.6).
    Stream { link: LinkId, send: quinn::SendStream, recv: quinn::RecvStream },
    /// M4 §6.2: the `invite_knock` infohashes of open single-use invites (own) and of single-use
    /// invites being joined. The node announces on them and polls them; each address found there
    /// is punched toward and dialed, accepting any key (the invite exchange authenticates).
    SetInviteKnocks(Vec<[u8; 20]>),
    /// §6.1, client: the tags to register with anchors (the router's listen tags). What waits for
    /// them is collected from the anchors this device has and had (`past`).
    /// `held`: those of them that others than its contacts and own devices know. The anchors announce
    /// them as if this device were away, so that nobody sees by them when it is on.
    SetMyTags { tags: Tags, held: Tags },
    /// §6.1, client: those of its tags whose holders are asked for in the DHT, and dialed. Only tags
    /// that nobody but its contacts and own devices know: whoever knows one can announce an address
    /// under it, and this device goes there.
    AskHoldersOf(Tags),
    /// §6.1, sender: tags of own bundles that no link can take now. This device's anchors look up the
    /// recipients' anchors or holders and take the bundles there; without an anchor, or as a relay, the
    /// device goes itself (`node/taking.rs`). `contacts`: those of contacts and of the own account.
    SeekTags { contacts: Tags, others: Tags },
    /// §6.2, inviter: the sealed bundles of its open invites, by invite tag, to cache on every
    /// anchor (`CacheBundle`); an invite that leaves the list is dropped there (`DropBundle`).
    /// `true` marks a reusable invite: a reusable bundle is never handed out by the inviter
    /// itself, and a publicly reachable (relay) inviter caches it on another relay (address
    /// privacy, §6.2). An empty bundle marks an expired link whose tag is still listened on
    /// (no bundle is ever empty on the wire): nothing is cached or handed out for it, but its tag
    /// stays (a relay keeps it registered) and no `DropBundle` goes, which would purge what the
    /// anchors hold on the tag, until the entry leaves the list.
    SetInviteCache(Vec<([u8; 8], Sealed, bool)>),
    /// M4 §6.6: this device's sealed account-state backup on this week's recovery tag, parked at
    /// every anchor with a `RECOVERY_BACKUP_HOLD` reservation (`Register` with
    /// `REG_INVITE_BUNDLE_FOLLOWS`, then `CacheBundle`). A new tag drops the previous one there.
    SetBackup(Option<([u8; 8], Sealed)>),
    /// §6.2, joiner: invite tags whose bundle is still missing; their anchors are looked up
    /// (`IH_tag`/`IH_held`) and asked (`FetchBundle`), as are this device's own anchors.
    FetchInvites(Tags),
    /// §6.6, a restored device: the recent weeks' recovery tags whose backup is sought. Asked
    /// (`FetchBundle`) on anchor links and links to relays only (review fix 5: a recovery tag is
    /// not shown to contacts or strangers), and looked up (`IH_tag`/`IH_held`). The answers come
    /// as `NetEvent::Recovery`. With no tag the search is over.
    /// M5a §6.3: a backup's first pieces are `first`, and the links in `busy` aren't asked for these
    /// now. Each such question may turn a mailbox to another owner's set, and one is being fetched.
    FetchRecovery { tags: Tags, first: Tags, busy: Vec<LinkId> },
    /// M5a §6.3, a restored device: asks `link`, which gave a backup's first piece under `first`, for
    /// further ones. Their tags are shown to this holder only, and looked up nowhere. Without `first`:
    /// for first pieces.
    AskPieces { link: LinkId, first: Option<Tag>, tags: Tags },
    /// M5a §6.3, mailbox: the tags of every backup piece held here for an owner, and those of each
    /// backup's first piece. A `FetchBundle` for one of `tags` goes to the engine (`PieceAsked`);
    /// a relay announces `IH_held` for `first` (V10), any other device registers them at its anchors.
    SetKept { tags: Tags, first: Tags },
    /// M5a §6.3, mailbox: the answer to `PieceAsked`; `None` if the piece is gone meanwhile.
    SendPiece { link: LinkId, ask: Option<u32>, tag: Tag, piece: Option<Sealed> },
    /// M5a §6.3: looks up the account beacons under these DHT keys, all at once; answered by
    /// `BeaconItem` for each and one `BeaconEnd`, all with `ask`.
    ReadBeacon { ask: u64, keys: Vec<[u8; 32]> },
    /// M5a §6.3: this account's signed beacon, onto the DHT (`BeaconPut`).
    PutBeacon(n0_mainline::MutableItem),
    /// M5a §6.3: the pieces of this account's manifest object, by tag: parked at every anchor with
    /// the hold `RESTORE_BEACON_HOLD`, and given to whoever asks for one (a relay: only on the links
    /// of contacts and own devices, and on those of `ShowObject`). What leaves the list is dropped there.
    SetObject(Vec<([u8; 8], Sealed)>),
    /// M5a §6.3 step 6: the engine offers that object on `link`, so whoever asks there gets it.
    ShowObject(LinkId),
    /// M5a §6.3: asks `from` for the pieces under `tags` of another account's manifest object
    /// (`ObjectPiece`).
    AskObject { from: Holder, tags: Tags },
    /// §6.1: has the own anchor on link `by`, and no other, take bundles to the anchors of these tags, and
    /// say what came of it (`NetEvent::There`).
    TakeThere { by: LinkId, tags: Tags },
    /// §6.1: has the own anchor on link `by` fetch the pieces under `tags` from the relay `at`, so that
    /// this device goes nowhere itself (`ObjectPiece`, or `There` if that relay couldn't be asked). One
    /// relay at a time for each tag.
    AskThrough { by: LinkId, at: Anchor, tags: Tags },
    /// Anchor: the router has handed a bundle with these tags over on `link`, by case D.
    HandedOver { link: LinkId, tags: Tags },
    /// §6.2, inviter: the signed DHT items of its open single-use invites' bundles, published
    /// now and every `PRESENCE_REPUBLISH` while online (they lapse about 2 h after it goes away).
    SetInviteDht(Vec<n0_mainline::MutableItem>),
    /// §6.2, joiner: `invite_dht_key` public keys of single-use joins still without a bundle.
    FetchInviteDht(Vec<[u8; 32]>),
    /// M4 §15.28 (lever 1): (invite tag, punch key) of this device's open single-use invites
    /// (`own`: a forwarded punch that opens under one is acted on) and of its single-use joins not
    /// yet done (`joins`: an `InvitePunch` goes on every internet link with `FetchBundle`).
    /// Reusable invites never appear here (§6.2, address privacy).
    SetInvitePunch { own: Vec<([u8; 8], SecretBytes<32>)>, joins: Vec<([u8; 8], SecretBytes<32>)> },
    /// Poll the knock infohashes every `KNOCK_POLL_FAST` (true) or `KNOCK_POLL` (owner decision:
    /// fast while an own invite is open or in the foreground, unless metered, Paused or saver).
    SetPollFast(bool),
    /// Stops the node: the port mapping is removed and the endpoint closed, then `done` (if any)
    /// is signalled.
    Shutdown(Option<std::sync::mpsc::Sender<Option<bool>>>),
}

/// What the node reports (counts and stages only; never keys or addresses).
#[derive(Debug)]
pub enum NetEvent {
    /// The DHT bootstrap is done, `bootstrap_ms` after start; `cached`: the node-cache entries it
    /// was given (spec §3.1).
    Ready { bootstrap_ms: u64, cached: usize },
    /// Spec §3.1: the routing table's nodes for the node cache (at start-up once bootstrapped,
    /// then every `NODE_CACHE_REFRESH`). Its `Debug` shows only the count.
    NodesCached(crate::dht::NodeCache),
    /// §15.35: the node started from the cache alone and its routing table is still empty after
    /// `NODE_CACHE_FALLBACK`: the cache is stale (the engine restarts the node with the hosts).
    CacheStale,
    /// §15.27 lever (d): a direct link to a contact device, for its last known endpoints.
    ContactEndpoint(ContactEndpoint),
    Mapped { ok: bool, reason: &'static str },
    Published { ok: bool, ms: u64 },
    Dialed { tier: race::Tier, ok: bool, ms: u64 },
    Accepted,
    Unmapped { ok: bool },
    /// A presence lookup for a contact device finished.
    Looked { found: bool, ms: u64 },
    /// The DHT learned this device's reflexive address (after `ms` since start).
    Reflexive { ms: u64 },
    /// A step of the actor timed out (it carries on).
    TimedOut { what: &'static str },
    /// The reflexive address changed (a network change).
    NetworkChanged,
    /// The knock infohash was polled; announcers found (all, not only new ones).
    KnockPolled { announcers: usize },
    /// Punch datagrams sent toward new announcers.
    Punching { targets: usize },
    /// The `invite_knock` infohashes were polled; addresses found (own included).
    InvitePolled { found: usize },
    /// Every 10 s: the actor runs; counts of contact devices and links; own data and the
    /// reflexive address known.
    Alive { peers: usize, linked: usize, own: bool, reflexive: bool },
    /// The relay identity is ready (proof of work found in `ms`).
    RelayReady { ms: u64 },
    /// Relays found in the swarm.
    RelaysFound { n: usize },
    /// An anchor link is established (a verified `RelayHello`); anchors now, and whether this device
    /// had one at that address before (`node/past.rs`). In a trace, a line without it is a change of
    /// anchor, and one with it a link that came back.
    Anchored { anchors: usize, had: bool },
    /// An anchor link was lost; anchors now.
    AnchorLost { anchors: usize },
    /// A net-channel message could not be decoded; the link was closed.
    NetFrameError,
    /// Tier 3: a punch request was sent toward a contact's anchor.
    PunchRequested,
    /// Relay: a punch request was forwarded to its target (or dropped: no such client).
    PunchForwarded { ok: bool },
    /// Target: a forwarded punch request opened and was acted on (punches sent).
    PunchedOnRequest,
    /// M4 §15.28, joiner: an invite punch was sent on a link.
    InvitePunchSent,
    /// M4 §15.28, anchor: an invite punch was forwarded to its inviter (or dropped: not served
    /// here, the inviter not linked, or over a rate limit).
    InvitePunchForwarded { ok: bool },
    /// M4 §15.28, inviter: a forwarded invite punch opened, was not a replay, and was acted on
    /// (punches and dials toward `targets` addresses).
    InvitePunched { targets: usize },
    /// A link to a contact device is up as the engine sees it (after the link manager settled any
    /// crossing dials); the latency tests measure to this.
    ContactLinked,
    /// M4 §15.15: a link to this contact device came up, relayed (tier 5) or direct. The app keeps
    /// the last kind per contact (the tier-5 hint, `NetCmd::SetRelayFirst`).
    ContactPath { account: [u8; 32], device_id: [u8; 16], relayed: bool },
    /// Tier 5: a relayed circuit was requested (initiator), offered (target), or joined (relay).
    RelayOpened,
    RelayIncoming,
    CircuitJoined,
    /// Relay: bytes carried by a circuit when it ended.
    CircuitEnded { bytes: u64 },
    /// A step of a circuit (diagnostics).
    CircuitStage(&'static str),
    /// Anchor: the tags it now serves, each with its client (to the router: `SetServedTags`).
    ServedTags(Served),
    /// Client: tags registered with an anchor (count of `Registered` ok answers).
    Registered { ok: usize, refused: usize },
    /// Holders or anchors that a lookup found, to dial: as they come, so a lookup may say it twice.
    TagPeers { found: usize },
    /// Anchor: how many addresses a lookup for a client's tag found (`TakeThere`).
    TakenPeers { found: usize },
    /// Joiner: an invite bundle fetched from an anchor (§6.2).
    InviteBundle(Sealed),
    /// §6.6, a restored device: what `link` holds under a tag it was asked for (`FetchRecovery`,
    /// `AskPieces`), or that it holds nothing.
    Recovery { link: LinkId, tag: Tag, bundle: Option<Sealed> },
    /// Inviter: an anchor answered a `CacheBundle` (diagnostics).
    InviteCached,
    /// M4 §6.6: an anchor answered the backup's `CacheBundle` (diagnostics).
    BackupCached,
    /// The links to this device's anchors (changed); the engine shows private tags on them.
    AnchorLinks(Vec<LinkId>),
    /// Anchor: an inviter revoked invites; the requests held on these tags are dropped (router
    /// `DropTags`).
    DroppedTags(Tags),
    /// Anchor: the served tags that carry a reserved hold, i.e. cached invites (§6.3; router
    /// `SetReservedTags`, which keeps each within `INVITE_TAG_QUOTA`).
    ReservedTags(Tags),
    /// M5a §6.3, mailbox: a held backup piece was asked for on `link` (answer: `SendPiece`). `ask`:
    /// by somebody whose question an anchor passed on, with this number there.
    PieceAsked { link: LinkId, ask: Option<u32>, tag: Tag },
    /// M5a §6.3: an item found under key number `at` of `ReadBeacon { ask, .. }`. One with a higher
    /// `seq` may follow. Its signature is the key's.
    BeaconItem { ask: u64, at: usize, seq: i64, value: Sealed },
    /// M5a §6.3: that read is over.
    BeaconEnd { ask: u64 },
    /// M5a §6.3: whether a node stored the item of `PutBeacon`.
    BeaconPut { ok: bool },
    /// M5a §6.3: what the node with key `by` holds under a tag that it was asked for (`AskObject`).
    ObjectPiece { by: By, tag: Tag, piece: Option<Sealed> },
    /// §6.1: what came of the errands that an own anchor was given (`TakeThere`, `AskThrough`).
    There(Vec<(Tag, ThereStatus)>),
    /// M5a §6.3: this device's anchors changed: the beacon names them.
    Anchors(Anchors),
    /// §6.1: the anchors this device has and had, for the next start (`NetConfig::past_anchors`).
    AnchorsHad(AnchorsHad),
}

#[derive(Clone)]
pub struct NetHandle {
    tx: mpsc::UnboundedSender<NetCmd>,
}

/// A handle whose commands go to `tx`: for whoever stands in for the node.
impl From<mpsc::UnboundedSender<NetCmd>> for NetHandle {
    fn from(tx: mpsc::UnboundedSender<NetCmd>) -> Self {
        NetHandle { tx }
    }
}

impl NetHandle {
    pub fn send(&self, c: NetCmd) {
        let _ = self.tx.send(c);
    }
}

/// Unix milliseconds, from the runtime's clock: the wall clock read once, plus tokio's elapsed
/// time. In production this is the system clock; under a paused tokio clock (`hp-netsim`) it is
/// simulated time, so lookups, slots and timeouts follow the simulation (determinism rule).
fn now_ms() -> u64 {
    static BASE: std::sync::OnceLock<(u64, std::time::Instant)> = std::sync::OnceLock::new();
    let (wall0, base) = *BASE.get_or_init(|| (SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0), tokio::time::Instant::now().into_std()));
    wall0 + tokio::time::Instant::now().into_std().saturating_duration_since(base).as_millis() as u64
}

/// One lookup, whoever asks: `all` gets every answer, `early` a few addresses of it at once. Returns those
/// for the end, also when it was given up after `wait` ([`targets::Answers`]).
async fn lookup_few<D: DhtApi>(dht: &D, ih: [u8; 20], linked: Arc<HashSet<SocketAddr>>, wait: Option<Duration>, all: impl Fn(&[SocketAddrV4]) + Send + 'static, early: impl Fn(Vec<SocketAddrV4>) + Send + 'static) -> Vec<SocketAddrV4> {
    let answers = Arc::new(std::sync::Mutex::new(targets::Answers::new(linked)));
    let a = answers.clone();
    let each = dht.get_peers_each(ih, move |v| {
        all(&v);
        let few = a.lock().unwrap_or_else(|p| p.into_inner()).answer(v);
        if !few.is_empty() {
            early(few);
        }
    });
    match wait {
        Some(w) => drop(tokio::time::timeout(w, each).await),
        None => each.await,
    }
    answers.lock().unwrap_or_else(|p| p.into_inner()).end()
}

/// M4 spec §15.26: `get_peers` on every infohash at once; `each` gets a few addresses of every answer
/// as they come, and at the end of each lookup those that most answers named, with `true`
/// ([`targets::Answers`]). Returns how many distinct addresses were named in all.
async fn lookup_each<D: DhtApi>(dht: &D, ihs: Vec<[u8; 20]>, linked: HashSet<SocketAddr>, each: impl Fn(Vec<SocketAddrV4>, bool) + Send + Sync + 'static) -> usize {
    let linked = Arc::new(linked);
    let (each, seen) = (Arc::new(each), Arc::new(std::sync::Mutex::new(BTreeSet::new())));
    let mut set = tokio::task::JoinSet::new();
    for ih in ihs {
        let (dht, each, seen, linked) = (dht.clone(), each.clone(), seen.clone(), linked.clone());
        set.spawn(async move {
            let (all, sure) = (seen, each.clone());
            let few = lookup_few(&dht, ih, linked, None, move |v| all.lock().unwrap_or_else(|p| p.into_inner()).extend(v.iter().copied()), move |v| each(v, false)).await;
            if !few.is_empty() {
                sure(few, true);
            }
        });
    }
    while set.join_next().await.is_some() {}
    seen.lock().unwrap_or_else(|p| p.into_inner()).len()
}

struct Peer {
    dev: ContactDevice,
    race: Race,
    node_key: Option<NodeId>,
    next_lookup_ms: u64,
    /// Lookups in a row that found nothing fresh (PRESENCE_LOOKUP_RETRY).
    misses: usize,
    /// The device's anchors, from its latest presence (tier 3).
    anchors: Vec<Anchor>,
    /// §15.31 (e): when a key mismatch last brought a lookup forward.
    rekey_ms: u64,
    /// §15.31: a missed lookup was already retried at once (cleared by a find or a link).
    retried: bool,
}

enum Internal {
    /// The full DHT bootstrap (`bootstrapped`) ended (§15.27 lever (c)): the node cache is saved.
    Bootstrapped,
    Looked { key: ([u8; 32], [u8; 16]), found: Option<PresencePlain> },
    /// §15.31 (e): a dial to the contact device reached its address, but the peer proved another
    /// node key: the device restarted, and its new presence is looked up.
    KeyMismatch(([u8; 32], [u8; 16])),
    DialDone { key: ([u8; 32], [u8; 16]), addr: SocketAddr, ok: bool },
    /// Announcers found on this device's knock infohash, and whether the lookup is over.
    Knocked(Vec<SocketAddrV4>, bool),
    /// Addresses found on an `invite_knock` infohash, in the same way.
    InviteFound(Vec<SocketAddrV4>, bool),
    Published,
    RelayReady(Box<RelayIdentity>, u64),
    /// Relays found on their swarm (`choose_relays`).
    Relays(Vec<SocketAddrV4>),
    /// A relay candidate was dialed: its link `node_key` and address (its hello is awaited).
    RelayDialed(NodeId, SocketAddrV4),
    /// A dial to a relay address ended (either path), so another may start; on failure the
    /// messages waiting for that relay are dropped (a later request dials afresh).
    RelayDialDone(SocketAddrV4, bool),
    /// The remote address of a link about to be attached (by its peer's `node_key`).
    Remote(NodeId, SocketAddr),
    /// Tier 5 is due for a contact (the knock/punch did not link within `RELAY_GRACE`).
    RelayDue([u8; 32], [u8; 16]),
    /// `CIRCUIT_RETRY` after a `RelayOpen`: the contact, the circuit, and the next try's number.
    RelayRetry(DevKey, u32, u8),
    /// A dial to a tag holder ended: its address and, if it connected, its `node_key` (sent
    /// before the link is attached, as `RelayDialed`).
    HolderDialDone(SocketAddrV4, Option<NodeId>),
    /// Relay: a circuit stream with its header read.
    CircuitStream(u32, LinkId, quinn::SendStream, quinn::RecvStream),
    /// An end-to-end endpoint of a relayed leg, kept while something uses it.
    KeepNode(Arc<QuicNode>),
    /// Relay: the streams of this circuit (its number and serial) have ended.
    CircuitOver(u32, u64),
    /// Called device: what a `RelayIncoming` on this link began is over, or has its link.
    CallOver(LinkId),
    /// Addresses of anchors or holders found for tags (to dial), and whether the lookup is over.
    TagPeers(Vec<SocketAddrV4>, bool),
    /// Anchor: the same for a client's tag (`TakeThere`), of this lookup.
    Taken(lookups::Lookup, Vec<SocketAddrV4>),
    /// A lookup of them has ended.
    LookedUp(lookups::Lookup),
}

/// Says that a `RelayIncoming` is over when it is dropped (`Internal::CallOver`).
struct Call(mpsc::UnboundedSender<Internal>, LinkId);

impl Drop for Call {
    fn drop(&mut self) {
        let _ = self.0.send(Internal::CallOver(self.1));
    }
}

/// Relay: a circuit stream whose `RelayOpen` has not come yet (§15.15).
struct EarlyStream {
    link: LinkId,
    stream: (quinn::SendStream, quinn::RecvStream),
    until_ms: u64,
}

/// The net-channel state of one internet link.
struct NetLink {
    peer: NodeId,
    reasm: NetReassembly,
    seq: u16,
}

/// A verified anchor link (client side).
struct AnchorLink {
    link: LinkId,
    relay_node_key: NodeId,
    addr: SocketAddrV4,
    /// M5a: it had no room for some of our tags (`RegStatus::QuotaFull`). It counts as none in the
    /// search for anchors, and gives way to one that has room.
    full: bool,
    /// M5a §6.3: the tags of the backups held here that are registered there (`passing`).
    kept: Vec<[u8; 8]>,
}

/// An IPv6 socket for the node (N4: IPv6 QUIC on its own socket, the DHT being IPv4 only), and
/// the global addresses to publish in presence (at most `PRESENCE_MAX_IPV6`).
pub struct Ipv6Socket {
    pub socket: Arc<dyn quinn::AsyncUdpSocket>,
    pub addrs: Vec<SocketAddrV6>,
}

/// The local address of the default IPv6 route if it is global unicast (2000::/3), as the
/// source the OS would pick toward the internet (no packet is sent).
pub fn default_route_ipv6() -> Option<Ipv6Addr> {
    let s = std::net::UdpSocket::bind("[::]:0").ok()?;
    s.connect("[2001:4860:4860::8888]:53").ok()?;
    match s.local_addr().ok()?.ip() {
        std::net::IpAddr::V6(v) if (v.segments()[0] & 0xe000) == 0x2000 => Some(v),
        _ => None,
    }
}

/// How the engine starts its internet node (HLD §15 injection): production uses the public DHT
/// and real sockets ([`ProductionNet`]); `hp-netsim` supplies a node on a simulated host.
pub trait NetFactory: Send + Sync {
    fn start(&self, cfg: NetConfig, links: ManagerHandle, events: mpsc::UnboundedSender<NetEvent>) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<NetHandle, crate::NetError>> + Send>>;
}

/// The production internet node: `n0-mainline` on a real socket, IPv6 if available.
pub struct ProductionNet;

impl NetFactory for ProductionNet {
    fn start(&self, cfg: NetConfig, links: ManagerHandle, events: mpsc::UnboundedSender<NetEvent>) -> std::pin::Pin<Box<dyn std::future::Future<Output = Result<NetHandle, crate::NetError>> + Send>> {
        Box::pin(start(cfg, links, events))
    }
}

/// Starts the internet node on the current tokio runtime. Links it makes or accepts go to `links`.
pub async fn start(cfg: NetConfig, links: ManagerHandle, events: mpsc::UnboundedSender<NetEvent>) -> Result<NetHandle, crate::NetError> {
    let t0 = now_ms();
    let mut b = Dht::builder();
    if let Some(bs) = &cfg.bootstrap {
        if bs.is_empty() {
            b.no_bootstrap();
        } else {
            b.bootstrap(bs);
        }
    }
    // spec §3.1: the cached nodes, besides the public hosts (or the test's nodes); none for a
    // node that must not bootstrap at all. §15.35: a fresh cache alone replaces the public hosts,
    // so `build` resolves no hostname (n0-mainline resolves them one by one, blocking, 0.6-1.5 s)
    if cfg.bootstrap.as_ref().is_none_or(|bs| !bs.is_empty()) && !cfg.cached_nodes.0.is_empty() {
        let cached: Vec<String> = cfg.cached_nodes.0.iter().map(|a| a.to_string()).collect();
        if cfg.cached_only && cfg.bootstrap.is_none() {
            b.bootstrap(&cached);
        } else {
            b.extra_bootstrap(&cached);
        }
    }
    b.port(cfg.port);
    let dht = b.build().map_err(|e| crate::NetError::Io(e.to_string()))?;
    let port = dht.info().await.map_err(|e| crate::NetError::Dht(format!("{e:?}")))?.local_addr().port();
    let local = SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, port));
    let sock = HookSocket::install(&dht, local, |_, _| false).await.map_err(|e| crate::NetError::Io(e.to_string()))?;
    // IPv6: a second socket on the same port number if free, when the host has a global address
    let v6 = default_route_ipv6().and_then(|ip| {
        let s = std::net::UdpSocket::bind(SocketAddr::new(std::net::IpAddr::V6(Ipv6Addr::UNSPECIFIED), 0)).ok()?;
        s.set_nonblocking(true).ok()?;
        let p = s.local_addr().ok()?.port();
        let socket = quinn::Runtime::wrap_udp_socket(&quinn::TokioRuntime, s).ok()?;
        Some(Ipv6Socket { socket, addrs: vec![SocketAddrV6::new(ip, p, 0, 0)] })
    });
    start_with(dht, port, sock, v6, cfg, links, events, t0)
}

/// Starts the node on any DHT and QUIC socket (production: `n0-mainline` and `HookSocket`;
/// the simulator: its in-memory DHT and virtual sockets). `port`: the DHT socket's local port.
/// `t0`: when the start began (Unix ms), the origin of `Ready::bootstrap_ms` and
/// `Reflexive::ms`; 0 means now (the simulator's callers pass 0; before, those two stages then
/// showed absolute times).
#[allow(clippy::too_many_arguments)]
pub fn start_with<D: DhtApi>(dht: D, port: u16, sock: Arc<dyn quinn::AsyncUdpSocket>, v6: Option<Ipv6Socket>, cfg: NetConfig, links: ManagerHandle, events: mpsc::UnboundedSender<NetEvent>, t0: u64) -> Result<NetHandle, crate::NetError> {
    let t0 = if t0 == 0 { now_ms() } else { t0 };
    let mut rng = hp_link::rng::OsRng;
    let id = NodeIdentity::generate(0, now_ms(), &hp_link::tls::provider(), &mut rng).map_err(|_| crate::NetError::Io("identity".into()))?;
    let node_key = *id.node_id();
    let quic = Arc::new(QuicNode::with_socket(id, sock, hp_link::tls::provider()).map_err(|e| crate::NetError::Io(format!("{e:?}")))?);
    // the IPv6 endpoint has the same identity, so contacts check the same node_key
    let (quic6, v6_addrs) = match v6 {
        Some(v) => (Some(Arc::new(QuicNode::with_socket_shared(quic.identity.clone(), v.socket, hp_link::tls::provider()).map_err(|e| crate::NetError::Io(format!("{e:?}")))?)), v.addrs),
        None => (None, Vec::new()),
    };
    let (tx, rx) = mpsc::unbounded_channel();
    let (itx, irx) = mpsc::unbounded_channel();
    // inbound connections: attached as they come (any peer, as on the LAN), on both endpoints.
    // Latency pass (stand-in, 2026-12-02): each one completes in its own task. The serial
    // `QuicNode::accept` (tests only) waited up to LINK_CONNECT_TIMEOUT twice per incoming
    // connection; a knock dial starts a connection every 500 ms and abandons the losers, so each
    // abandoned one blocked the next for up to 20 s: restarts re-linked in 5 s, or failed for 36 s.
    for quic in std::iter::once(quic.clone()).chain(quic6.clone()) {
        let links = links.clone();
        let events = events.clone();
        let itx = itx.clone();
        tokio::spawn(async move {
            while let Some(inc) = quic.incoming().await {
                let (links, events, itx, table) = (links.clone(), events.clone(), itx.clone(), quic.table());
                tokio::spawn(async move {
                    if let Ok(l) = QuicNode::complete(table, inc).await {
                        let _ = events.send(NetEvent::Accepted);
                        let _ = itx.send(Internal::Remote(*l.peer(), l.remote()));
                        links.attach(l, LinkKind::Internet, node_key);
                    }
                });
            }
        });
    }
    let actor = Actor::new(cfg, dht, (quic, quic6, v6_addrs, node_key), links, events, port, (itx, t0));
    tokio::spawn(actor.run(rx, irx));
    Ok(NetHandle { tx })
}

/// Anchor: a client of a served tag.
struct Client {
    key: NodeId,
    /// When it registered first, and when its registration ends (Unix ms).
    since: u64,
    until: u64,
    /// Registered as an invite's or a backup's tag (`REG_RESERVED_INVITE_TAG`), or with a bundle.
    reserved: bool,
    /// Announced as if it were away (`REG_HELD`).
    held: bool,
}

/// Anchor: the clients of a served tag, the last to register last. Own devices share their account's
/// tags, and a contact can register them too: it knows them. A reserved tag has one client: only
/// the inviter hears of its requests.
#[derive(Default)]
struct Clients(Vec<Client>);

impl Clients {
    fn others<'a>(&'a self, k: &'a NodeId) -> impl Iterator<Item = &'a Client> {
        self.0.iter().filter(move |c| c.key != *k)
    }
    fn get(&self, k: &NodeId) -> Option<&Client> {
        self.0.iter().find(|c| c.key == *k)
    }
    /// Whether any went.
    fn retain(&mut self, f: impl Fn(&Client) -> bool) -> bool {
        let n = self.0.len();
        self.0.retain(f);
        self.0.len() != n
    }
    /// Whether `k` may have the tag: for itself (`reserved`), or beside its other clients. The first
    /// asks for a tag that nobody else has, but for a client that left with it (a device restarts
    /// with a new node key). `cached`: a bundle is held on the tag.
    fn free(&self, k: &NodeId, reserved: bool, cached: bool, linked: &HashSet<NodeId>) -> Free {
        if !reserved && !cached && self.others(k).all(|c| !c.reserved) {
            return Free::Beside;
        }
        if self.others(k).any(|c| linked.contains(&c.key) || (reserved && !c.reserved)) { Free::No } else { Free::Alone }
    }
    /// A client that is linked always gets a place, so nobody can keep another out. Of those that are
    /// not, the tag remembers as many as an account has devices; the first to register go first. A
    /// device that comes back registers again and gets what is held, on the list or not.
    fn register(&mut self, mut new: Client, linked: &HashSet<NodeId>) {
        let k = new.key;
        new.since = self.get(&k).map_or(new.since, |c| c.since);
        self.0.retain(|c| c.key != k);
        self.0.push(new);
        let gone = |c: &Client| c.key != k && !linked.contains(&c.key);
        let mut away = self.0.iter().filter(|c| gone(c)).count();
        self.0.retain(|c| {
            let goes = away > hp_wire::consts::MANIFEST_MAX_DEVICES as usize && gone(c);
            away -= usize::from(goes);
            !goes
        });
    }
}

/// See `Actor::has_room`; `own`: how many tags this device listens for itself.
fn has_room(served: &HashMap<[u8; 8], Clients>, own: usize, peer: &NodeId, tag: &[u8; 8]) -> bool {
    let has = |c: &Clients| c.get(peer).is_some();
    let of_tag = served.get(tag);
    if of_tag.is_some_and(has) {
        return true;
    }
    let fits = of_tag.is_some() || own + served.len() < hp_wire::consts::LISTEN_TAGS_MAX as usize;
    fits && served.values().filter(|c| has(c)).count() < hp_wire::consts::ANCHOR_CLIENT_TAGS_MAX as usize
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Free {
    No,
    Beside,
    Alone,
}

struct Actor<D: DhtApi> {
    cfg: NetConfig,
    dht: D,
    quic: Arc<QuicNode>,
    /// The IPv6 endpoint (same identity), if the host has a global IPv6 address.
    quic6: Option<Arc<QuicNode>>,
    v6_addrs: Vec<SocketAddrV6>,
    node_key: NodeId,
    links: ManagerHandle,
    events: mpsc::UnboundedSender<NetEvent>,
    port: u16,
    peers: BTreeMap<([u8; 32], [u8; 16]), Peer>,
    by_link: HashMap<LinkId, ([u8; 32], [u8; 16])>,
    own: Option<Own>,
    mapping: Option<portmap::Mapping>,
    mapped: Option<u16>,
    reflexive: Option<SocketAddrV4>,
    published_ms: u64,
    published_epoch: u64,
    published_mapped: Option<u16>,
    knock_slot: u64,
    /// Knock announcers punched toward, with the time of the last punch (latency pass: an
    /// announcer is punched again once its window has passed while no link to it exists).
    knock_seen: HashMap<SocketAddrV4, u64>,
    invite_knocks: Vec<[u8; 20]>,
    poll_fast: bool,
    last_poll_ms: u64,
    invite_announced_ms: u64,
    invite_dialed: HashMap<SocketAddrV4, u64>,
    relay: Option<RelayIdentity>,
    relay_announced_ms: u64,
    netlinks: HashMap<LinkId, NetLink>,
    anchors: Vec<AnchorLink>,
    /// Anchors that refused some of the tags: when they are asked again (0: asked, no answer yet)
    /// and the wait after that; and whether the backup's tag was refused, so that it is posted again.
    register_again: BTreeMap<LinkId, (u64, u64, bool)>,
    /// Own tags that an anchor refused. An invite's bundle sent meanwhile was refused too, without a
    /// word: it goes again once the anchor takes the tag.
    tags_refused: BTreeSet<(LinkId, [u8; 8])>,
    /// Relays that had no room for our tags, not taken again until then (Unix ms).
    anchors_full: HashMap<SocketAddrV4, u64>,
    /// Dialed relay candidates awaiting their hello: link `node_key` → (address, deadline).
    anchor_pending: HashMap<NodeId, (SocketAddrV4, u64)>,
    anchor_search_ms: u64,
    published_anchors: Vec<(SocketAddrV4, NodeId)>,
    /// Remote addresses of links, by the peer's `node_key` (a relay forwards it as `observed`).
    remote_of: HashMap<NodeId, SocketAddr>,
    /// Relay addresses with a dial in flight, from the anchor search or `send_to_anchor` (latency
    /// pass: two concurrent dials to one relay made two links with the same client, which the two
    /// ends could resolve differently, losing both links and the punch or circuit request queued
    /// for the relay), and whether the anchor search wants the address: a dial of `send_to_anchor` to
    /// a relay that the search finds too becomes the anchor's link, as a holder's does.
    relay_dialing: HashMap<SocketAddrV4, bool>,
    /// The relay address of each `waiting` entry.
    waiting_addr: HashMap<NodeId, SocketAddrV4>,
    /// Net messages waiting for a link to a `node_key` (an anchor being dialed).
    waiting: HashMap<NodeId, Vec<NetMsg>>,
    /// Relay: circuits by id.
    circuits: HashMap<u32, circuits::RelayCircuit>,
    circuit_serial: u64,
    /// Called device: how many `RelayIncoming` of each link are under way.
    called: HashMap<LinkId, usize>,
    /// Initiator: circuits it opened, by id: the contact and its expected `node_key`.
    my_circuits: HashMap<u32, (DevKey, NodeId)>,
    /// Initiator: contacts whose accepted circuit is running its end-to-end handshake.
    circuit_dialing: HashSet<DevKey>,
    /// Initiator: circuits whose stream went with their `RelayOpen` (§15.15), by contact: the
    /// circuit, its anchor link, and its dial (ended if the circuit is closed or given up first).
    early_dials: HashMap<DevKey, (u32, LinkId, tokio::task::AbortHandle)>,
    /// Relay: circuit streams that came before their `RelayOpen`, by circuit.
    early_streams: HashMap<u32, EarlyStream>,
    /// Dials to tag holders under way, and whether the anchor search wants that address too
    /// (it then waits for this dial instead of dialing again; §15.15).
    holder_dialing: HashMap<SocketAddrV4, bool>,
    /// End-to-end endpoints of relayed legs (kept while the node runs).
    circuit_nodes: Vec<Arc<QuicNode>>,
    /// Client: own tags to register, and those whose holders are asked for.
    my_tags: Vec<[u8; 8]>,
    held_tags: BTreeSet<[u8; 8]>,
    asked_tags: Vec<[u8; 8]>,
    collected_ms: u64,
    /// Client: its anchors of before (§6.1).
    past: past::Past,
    /// Sender: per sought tag, when it may be looked up next, and the current retry gap (ms).
    sought: HashMap<[u8; 8], (u64, u64)>,
    /// Inviter: own open invites' sealed bundles by invite tag, and whether reusable (cached on
    /// every anchor).
    invite_cache: Vec<([u8; 8], Vec<u8>, bool)>,
    /// M4 §6.6: the current backup (recovery tag, sealed bytes).
    backup: Option<([u8; 8], Vec<u8>)>,
    /// Joiner: invite tags whose bundles are wanted, and their lookup backoff.
    fetching: Vec<[u8; 8]>,
    /// §6.6: recovery tags sought, their lookup backoff, and links whose peer showed a valid relay
    /// hello (where they are asked, with the anchors).
    recovery: Vec<[u8; 8]>,
    recovery_sought: HashMap<[u8; 8], (u64, u64)>,
    /// The lookups of anchors and holders under way, for every purpose.
    lookups: lookups::Lookups,
    /// What the search for relays has found since the last choice, and when the first of them came.
    relays_found: (BTreeSet<SocketAddrV4>, Option<u64>),
    /// A choice was made before both days' lookups had ended ([`RELAYS_WAIT`]).
    relays_early: bool,
    relay_peers: std::collections::HashSet<LinkId>,
    /// Bundles taken to the recipients' anchors (§6.1).
    taking: taking::Taking,
    there: there::There,
    /// M5a §6.3, mailbox: the backup pieces held for their owners (`NetCmd::SetKept`).
    kept: recovery::Kept,
    /// M5a §6.3, relay: the questions passed on to clients.
    passing: passing::Passing,
    /// What went out, for the tests of who is told what.
    #[cfg(test)]
    said: Vec<(LinkId, NetMsg)>,
    /// M5a §6.3: this account's manifest object, and what was asked of another's.
    objects: beacon::Objects,
    /// M5a §6.3, a restored device: the further pieces asked for and not answered yet.
    pieces_asked: HashSet<(LinkId, [u8; 8])>,
    /// How many `PieceAsked` of each link the engine has not answered (`bound`).
    pieces_out: HashMap<LinkId, usize>,
    fetch_sought: HashMap<[u8; 8], (u64, u64)>,
    /// Inviter: the DHT items of open single-use invites, and when they were last published.
    invite_dht: Vec<n0_mainline::MutableItem>,
    /// Links reported as relayed legs (`NetCmd::RelayedLink`).
    relayed_links: HashSet<LinkId>,
    /// Contact devices whose tier 5 starts with the knock dial (`NetCmd::SetRelayFirst`).
    relay_first: HashSet<([u8; 32], [u8; 16])>,
    invite_dht_ms: u64,
    /// Joiner: DHT keys of wanted bundles, and their lookup backoff.
    dht_sought: HashMap<[u8; 32], (u64, u64)>,
    /// Anchor: cached invite bundles by invite tag → (the inviter's `node_key`, hold until, bundle).
    cached: HashMap<[u8; 8], (NodeId, u64, Vec<u8>)>,
    /// Anchor: served tags → their clients, the last one to register last.
    served: HashMap<[u8; 8], Clients>,
    /// Anchor: when all its infohashes were announced last, which ones those are, and whether they may
    /// have changed since.
    served_announced_ms: u64,
    announced: std::collections::BTreeSet<[u8; 20]>,
    served_changed: bool,
    announcer: announce::Announcer,
    /// Anchor: the served tags as the router knows them.
    served_told: std::collections::BTreeSet<([u8; 8], u64)>,
    /// M4 §15.28: the invite punch.
    ip: InvitePunchState,
    /// Tier 3 (§4.5): nonces of forwarded punch requests acted on → forget after (Unix ms).
    punch_nonces: HashMap<[u8; 16], u64>,
    /// How often this device punches addresses that others name.
    punch_budget: targets::Budget,
    /// And dials those found for an open single-use link.
    invite_budget: targets::Budget,
    /// And those found as anchors or holders of a tag.
    holder_budget: targets::Budget,
    itx: mpsc::UnboundedSender<Internal>,
    t0: u64,
    /// §15.31: the DHT is usable (its routing table is non-empty) and start-up is done.
    started: bool,
    /// §15.34: links whose binding the engine verified, with their contact device, while up.
    bound_links: HashMap<LinkId, ([u8; 32], [u8; 16])>,
}

impl<D: DhtApi> Actor<D> {
    /// `quic`: the endpoint, the IPv6 one with its addresses, and their `node_key`.
    fn new(cfg: NetConfig, dht: D, quic: (Arc<QuicNode>, Option<Arc<QuicNode>>, Vec<SocketAddrV6>, NodeId), links: ManagerHandle, events: mpsc::UnboundedSender<NetEvent>, port: u16, (itx, t0): (mpsc::UnboundedSender<Internal>, u64)) -> Self {
        let (quic, quic6, v6_addrs, node_key) = quic;
        let past = past::Past::new(cfg.past_anchors.clone(), now_ms());
        Self { cfg, dht, quic, quic6, v6_addrs, node_key, links, events, port, peers: BTreeMap::new(), by_link: HashMap::new(), own: None, mapping: None, mapped: None, reflexive: None, published_ms: 0, published_epoch: u64::MAX, published_mapped: None, knock_slot: 0, knock_seen: HashMap::new(), invite_knocks: Vec::new(), poll_fast: false, last_poll_ms: 0, invite_announced_ms: 0, invite_dialed: HashMap::new(), relay: None, relay_announced_ms: 0, netlinks: HashMap::new(), anchors: Vec::new(), register_again: BTreeMap::new(), tags_refused: BTreeSet::new(), anchors_full: HashMap::new(), anchor_pending: HashMap::new(), anchor_search_ms: 0, published_anchors: Vec::new(), remote_of: HashMap::new(), relay_dialing: HashMap::new(), waiting_addr: HashMap::new(), waiting: HashMap::new(), circuits: HashMap::new(), circuit_serial: 0, called: HashMap::new(), my_circuits: HashMap::new(), circuit_dialing: std::collections::HashSet::new(), early_dials: HashMap::new(), early_streams: HashMap::new(), holder_dialing: HashMap::new(), circuit_nodes: Vec::new(), my_tags: Vec::new(), asked_tags: Vec::new(), collected_ms: 0, past, sought: HashMap::new(), invite_cache: Vec::new(), backup: None, fetching: Vec::new(), fetch_sought: HashMap::new(), recovery: Vec::new(), recovery_sought: HashMap::new(), lookups: Default::default(), relays_found: Default::default(), relays_early: false, relay_peers: std::collections::HashSet::new(), kept: recovery::Kept::default(), passing: passing::Passing::default(), #[cfg(test)] said: Vec::new(), objects: beacon::Objects::default(), pieces_asked: std::collections::HashSet::new(), pieces_out: HashMap::new(), invite_dht: Vec::new(), relayed_links: std::collections::HashSet::new(), relay_first: std::collections::HashSet::new(), invite_dht_ms: 0, dht_sought: HashMap::new(), cached: HashMap::new(), served: HashMap::new(), served_announced_ms: 0, announced: std::collections::BTreeSet::new(), served_changed: false, announcer: announce::Announcer::default(), served_told: std::collections::BTreeSet::new(), ip: InvitePunchState::default(), punch_nonces: HashMap::new(), itx, t0, started: false, bound_links: HashMap::new(), punch_budget: targets::Budget::new(targets::PUNCHES), invite_budget: targets::Budget::new(targets::INVITE_DIALS), holder_budget: targets::Budget::new(targets::HOLDER_DIALS), held_tags: BTreeSet::new(), taking: taking::Taking::default(), there: there::There::default() }
    }

    /// Spec §3.1: sends the routing table's nodes for the node cache (nothing if it is empty).
    async fn save_nodes(&self) {
        let n = DhtApi::nodes(&self.dht).await;
        if !n.0.is_empty() {
            let _ = self.events.send(NetEvent::NodesCached(n));
        }
    }

    async fn run(mut self, mut rx: mpsc::UnboundedReceiver<NetCmd>, mut irx: mpsc::UnboundedReceiver<Internal>) {
        // §15.35: the contact devices first, so a tier-1 link is matched as soon as it is up
        let contacts = std::mem::take(&mut self.cfg.contacts);
        if !contacts.is_empty() {
            self.set_contacts(contacts);
        }
        // §15.27 lever (d): the contact devices' last known endpoints, before any DHT step
        self.dial_last_known();
        // §15.27 lever (c), §3.1: the bootstrap is done when the routing table is non-empty. The
        // full self-lookup of `n0-mainline`'s `bootstrapped` (about 2 s more) goes on in the
        // background; the node cache is saved when it ends (`Internal::Bootstrapped`).
        let full = {
            let dht = self.dht.clone();
            let itx = self.itx.clone();
            tokio::spawn(async move {
                let _ = DhtApi::bootstrapped(&dht).await;
                let _ = itx.send(Internal::Bootstrapped);
            })
        };
        // §15.31: the loop runs from the start, so commands (the contacts, links that tier 1
        // brought up) are taken at once; what needs the DHT waits for `started`
        let startup = {
            let dht = self.dht.clone();
            async move {
                while DhtApi::table_size(&dht).await == 0 && !full.is_finished() {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            }
        };
        tokio::pin!(startup);
        // §15.35: a start from the cache alone falls back to the hosts if the table stays empty
        let fallback = tokio::time::sleep(crate::dht::NODE_CACHE_FALLBACK);
        tokio::pin!(fallback);
        let mut fallback_checked = !self.cfg.cached_only;
        let mut tick = tokio::time::interval(Duration::from_millis(500));
        let mut alive = tokio::time::interval(Duration::from_secs(10));
        let mut renew = tokio::time::interval(Duration::from_secs(u64::from(portmap::LEASE_S) / 2));
        renew.tick().await;
        let mut nodes = tokio::time::interval(crate::dht::NODE_CACHE_REFRESH);
        nodes.tick().await;
        let mut done = None;
        loop {
            tokio::select! {
                _ = &mut fallback, if !fallback_checked => {
                    fallback_checked = true;
                    if DhtApi::table_size(&self.dht).await == 0 {
                        let _ = self.events.send(NetEvent::CacheStale);
                    }
                }
                _ = &mut startup, if !self.started => {
                    self.started = true;
                    let _ = self.events.send(NetEvent::Ready { bootstrap_ms: now_ms().saturating_sub(self.t0), cached: self.cfg.cached_nodes.0.len() });
                    if let Some(a) = self.cfg.advertise {
                        self.reflexive = Some(a);
                        self.mapped = Some(a.port());
                    } else {
                        self.learn_reflexive().await;
                    }
                    if self.cfg.relay {
                        // the weekly relay identity and its proof of work (about 43 s at 11 bits)
                        let bits = self.cfg.pow_bits;
                        let itx = self.itx.clone();
                        let mut seed = [0u8; 32];
                        rand_core::Rng::fill_bytes(&mut hp_link::rng::OsRng, &mut seed);
                        let week = relay_id::week_of(now_ms() / 1000);
                        tokio::task::spawn_blocking(move || {
                            let t = std::time::Instant::now();
                            let id = RelayIdentity::new(seed, week, bits);
                            let _ = itx.send(Internal::RelayReady(Box::new(id), t.elapsed().as_millis() as u64));
                        });
                    }
                    // the contacts that arrived meanwhile are looked up now
                    self.tick_peers(now_ms());
                }
                c = rx.recv() => match c {
                    None => break,
                    Some(NetCmd::Shutdown(d)) => {
                        done = d;
                        break;
                    }
                    Some(NetCmd::SetOwn(o)) => {
                        // the engine resends this on every contact or invite change: publish
                        // again only if the presence material itself changed
                        let same = self.own.as_ref().is_some_and(|x| x.device_id == o.device_id && bool::from(x.addr_key.ct_eq(&o.addr_key) & x.dsk_seed.ct_eq(&o.dsk_seed)));
                        if !same {
                            self.published_ms = 0;
                        }
                        self.own = Some(o);
                    }
                    Some(NetCmd::SetContacts(v)) => self.set_contacts(v),
                    Some(NetCmd::SetPollFast(f)) => {
                        let was = self.poll_fast;
                        self.poll_fast = f;
                        if f && !was {
                            self.last_poll_ms = 0;
                        }
                    }
                    Some(NetCmd::SetMyTags { tags: Tags(v), held: Tags(held) }) => {
                        let held: BTreeSet<[u8; 8]> = held.into_iter().collect();
                        if v != self.my_tags || held != self.held_tags {
                            // tags dropped (a revoked invite, rotated tags) are unregistered
                            let gone: Vec<[u8; 8]> = self.my_tags.iter().filter(|t| !v.contains(t)).copied().collect();
                            self.my_tags = v;
                            self.held_tags = held;
                            for part in gone.chunks(hp_wire::consts::REGISTER_MAX as usize) {
                                self.tell_anchors(|| NetMsg::Unregister(part.to_vec()));
                            }
                            self.register_all();
                            self.trim_served();
                        }
                    }
                    Some(NetCmd::SetInviteCache(v)) => {
                        let v: Vec<([u8; 8], Vec<u8>, bool)> = v.into_iter().map(|(t, s, r)| (t, s.0, r)).collect();
                        let gone: Vec<[u8; 8]> = self.invite_cache.iter().filter(|(t, _, _)| !v.iter().any(|(u, _, _)| u == t)).map(|(t, _, _)| *t).collect();
                        // §6.3: a bundle that changed for a tag already cached (protected mode's
                        // min_work + 3, a prekey rotation) is cached again; the anchor replaces it
                        // an empty bundle (an expired link still listened on) is never sent: the
                        // anchor keeps the copy it has until the entry goes, or its hold ends
                        let new: Vec<([u8; 8], Vec<u8>)> = v.iter().filter(|(t, b, _)| !b.is_empty() && !self.invite_cache.iter().any(|(u, c, _)| u == t && c == b)).map(|(t, b, _)| (*t, b.clone())).collect();
                        self.invite_cache = v;
                        for t in gone {
                            self.tell_anchors(|| NetMsg::DropBundle { invite_tag: t });
                            // the bundle gave this device the tag there, registered or not. A listened
                            // one is given up when it leaves the tags; any other one now, or no other
                            // device could have it while this one is linked (a leave, M5a §3.4)
                            if self.relay.is_some() || !self.my_tags.contains(&t) {
                                self.tell_anchors(|| NetMsg::Unregister(vec![t]));
                            }
                        }
                        for (t, b) in new {
                            self.tell_anchors(|| NetMsg::CacheBundle { invite_tag: t, bundle: b.clone() });
                        }
                        // a relay's invite tags are registered with the anchor it takes for them
                        if self.relay.is_some() {
                            self.register_all();
                        }
                    }
                    Some(NetCmd::SetBackup(b)) => {
                        let new = b.map(|(t, s)| (t, s.0));
                        if new != self.backup {
                            if let Some((old, _)) = self.backup.clone()
                                && new.as_ref().is_none_or(|(t, _)| *t != old)
                            {
                                self.tell_anchors(|| NetMsg::DropBundle { invite_tag: old });
                                self.tell_anchors(|| NetMsg::Unregister(vec![old]));
                            }
                            self.backup = new;
                            let links: Vec<LinkId> = self.anchors.iter().map(|a| a.link).collect();
                            for l in links {
                                self.post_backup(l);
                            }
                        }
                    }
                    Some(NetCmd::FetchInvites(Tags(v))) => {
                        self.fetch(v);
                        // M4 §15.28: the invite punch again with each round (bounded per link)
                        let links: Vec<LinkId> = self.netlinks.keys().copied().collect();
                        for l in links {
                            self.send_invite_punches(l);
                        }
                    }
                    Some(NetCmd::SetInvitePunch { own, joins }) => {
                        let fresh = joins.iter().any(|(t, _)| !self.ip.joins.iter().any(|(u, _)| u == t));
                        self.ip.own = own;
                        self.ip.joins = joins;
                        let tags: Vec<[u8; 8]> = self.ip.joins.iter().map(|(t, _)| *t).collect();
                        self.ip.sent.retain(|(_, t), _| tags.contains(t));
                        if fresh {
                            let links: Vec<LinkId> = self.netlinks.keys().copied().collect();
                            for l in links {
                                self.send_invite_punches(l);
                            }
                        }
                    }
                    Some(NetCmd::FetchRecovery { tags, first, busy }) => self.fetch_recovery(tags.0, &first.0, &busy),
                    Some(NetCmd::AskPieces { link, first, tags }) => self.ask_pieces(link, first.map(|t| t.0), tags.0),
                    Some(NetCmd::SetKept { tags, first }) => self.set_kept(tags.0, first.0),
                    Some(NetCmd::SendPiece { link, ask, tag, piece }) => self.send_piece(link, ask, tag.0, piece.map(|p| p.0)),
                    Some(NetCmd::ReadBeacon { ask, keys }) => self.read_beacon(ask, keys),
                    Some(NetCmd::PutBeacon(item)) => self.put_beacon(item),
                    Some(NetCmd::SetObject(v)) => self.set_object(v.into_iter().map(|(t, p)| (t, p.0)).collect()),
                    Some(NetCmd::ShowObject(link)) => self.show_object(link),
                    Some(NetCmd::AskObject { from, tags }) => self.ask_object(from, tags.0),
                    Some(NetCmd::TakeThere { by, tags }) => self.take_by(by, tags.0),
                    Some(NetCmd::AskThrough { by, at, tags }) => self.ask_through(by, at, tags.0),
                    Some(NetCmd::HandedOver { link, tags }) => self.handed_over(link, &tags.0),
                    Some(NetCmd::SetInviteDht(v)) => {
                        let changed = v.len() != self.invite_dht.len() || v.iter().zip(&self.invite_dht).any(|(a, b)| a.target() != b.target() || a.value() != b.value());
                        if changed {
                            self.invite_dht = v;
                            self.invite_dht_ms = 0;
                        }
                    }
                    Some(NetCmd::FetchInviteDht(keys)) => {
                        let due = due_tags(&mut self.dht_sought, &keys, now_ms());
                        for k in due {
                            let dht = self.dht.clone();
                            let ev = self.events.clone();
                            tokio::spawn(async move {
                                if let Some(b) = crate::invitedht::fetch(&dht, k).await {
                                    let _ = ev.send(NetEvent::InviteBundle(Sealed(b)));
                                }
                            });
                        }
                    }
                    Some(NetCmd::AskHoldersOf(Tags(v))) => {
                        if v != self.asked_tags {
                            self.asked_tags = v;
                            self.collected_ms = 0;
                        }
                    }
                    Some(NetCmd::SeekTags { contacts, others }) => self.seek(contacts.0, others.0),
                    Some(NetCmd::SetInviteKnocks(v)) => {
                        let fresh = v.iter().any(|ih| !self.invite_knocks.contains(ih));
                        self.invite_knocks = v;
                        if fresh {
                            self.invite_announced_ms = 0;
                            self.poll_invites();
                        }
                    }
                    Some(NetCmd::LinkUp { id, peer }) => {
                        self.netlinks.insert(id, NetLink { peer, reasm: NetReassembly::default(), seq: 0 });
                        if self.past.is_one(&peer) {
                            self.back_at(&peer);
                        }
                        // joiner: every new internet link may be an anchor holding a wanted bundle
                        for t in self.fetching.clone() {
                            self.send_net(id, NetMsg::FetchBundle { invite_tag: t });
                        }
                        // M4 §15.28: and the invite punch, in the same flight
                        self.send_invite_punches(id);
                        self.waiting_addr.remove(&peer);
                        for m in self.waiting.remove(&peer).unwrap_or_default() {
                            self.send_net(id, m);
                        }
                        // a relay introduces itself on every internet link
                        if let Some(r) = &self.relay {
                            let h = r.hello(&self.node_key, CAP_DATA_RELAY, 256);
                            self.send_net(id, NetMsg::RelayHello(Box::new(h)));
                        }
                        if let Some(k) = self.peers.iter().find(|(_, p)| p.node_key == Some(peer)).map(|(k, _)| *k) {
                            self.by_link.insert(id, k);
                            // a link to that device (dialed, or inbound): its race is done
                            if let Some(p) = self.peers.get_mut(&k) {
                                p.race.mark_linked();
                                p.misses = 0;
                            }
                            let _ = self.events.send(NetEvent::ContactPath { account: k.0, device_id: k.1, relayed: self.relayed_links.contains(&id) });
                            let _ = self.events.send(NetEvent::ContactLinked);
                            self.report_endpoint(k, id, peer);
                        }
                    }
                    Some(NetCmd::NetFrame { link, body }) => self.on_net_frame(link, body),
                    Some(NetCmd::Stream { link, send, recv }) => self.on_stream(link, send, recv),
                    Some(NetCmd::ContactBound { link, account, device_id }) => {
                        // kept while the link is up: in a first contact the binding verifies
                        // before the device becomes a contact device here (`set_contacts`)
                        if self.netlinks.contains_key(&link) {
                            self.bound_links.insert(link, (account, device_id));
                        }
                        self.link_bound((account, device_id), link);
                    }
                    Some(NetCmd::RelayedLink(id)) => {
                        self.relayed_links.insert(id);
                    }
                    Some(NetCmd::SetRelayFirst(v)) => self.relay_first = v.into_iter().collect(),
                    Some(NetCmd::LinkDown { id }) => {
                        self.relayed_links.remove(&id);
                        self.ip.per_link.remove(&id);
                        self.ip.sent.retain(|(l, _), _| *l != id);
                        // anchor: a client gone means its served tags are now held: announce
                        // IH_held at the next tick (§6.1)
                        if let Some(n) = self.netlinks.get(&id)
                            && self.served.values().any(|c| c.get(&n.peer).is_some())
                        {
                            self.served_changed = true;
                        }
                        let was = self.netlinks.remove(&id).map(|n| n.peer);
                        if let Some(p) = was.filter(|p| !self.netlinks.values().any(|n| n.peer == *p)) {
                            self.taking.gone(&p);
                            self.there.gone(&p);
                            if self.past.gone(&p) {
                                self.tell_anchor_links();
                            }
                        }
                        if let Some(p) = was {
                            self.passing_link_down(id, &p);
                        }
                        self.bound_links.remove(&id);
                        self.objects.link_down(id);
                        self.relay_peers.remove(&id);
                        self.past.link_down(id);
                        self.pieces_asked.retain(|(l, _)| *l != id);
                        self.kept.link_down(id);
                        self.pieces_out.remove(&id);
                        self.circuits_link_down(id);
                        if let Some(i) = self.anchors.iter().position(|a| a.link == id) {
                            self.anchors.remove(i);
                            self.anchor_search_ms = 0;
                            let _ = self.events.send(NetEvent::AnchorLost { anchors: self.anchors.len() });
                            self.tell_anchor_links();
                        }
                        // a replaced link going down while its replacement is up (a duplicate or a
                        // rotation retired) leaves the contact linked: no new race
                        if let Some(k) = self.by_link.remove(&id)
                            && !self.by_link.values().any(|v| *v == k)
                            && let Some(p) = self.peers.get_mut(&k)
                        {
                            let out = p.race.step(race::Input::LinkDown, now_ms());
                            p.next_lookup_ms = 0;
                            p.misses = 0;
                            self.dial_all(k, out);
                        }
                    }
                },
                Some(m) = irx.recv() => match m {
                    // spec §3.1: the node cache, once the full bootstrap has filled the table
                    // (a short session also leaves it warm), then hourly
                    Internal::Bootstrapped => self.save_nodes().await,
                    Internal::Looked { key, found } => {
                        let Some(p) = self.peers.get_mut(&key) else { continue };
                        // while unlinked, lookups follow PRESENCE_LOOKUP_RETRY whatever they found: a
                        // record may be the contact's previous run (a dead node_key and port) while
                        // its new one is being published; the counter resets on a link
                        let now = now_ms();
                        if !p.race.linked() && let Some(d) = PRESENCE_LOOKUP_RETRY.get(p.misses) {
                            p.next_lookup_ms = now + d.as_millis() as u64;
                            p.misses += 1;
                        }
                        // §15.31 (orch, 2026-12-09): a lookup that found nothing is retried once at
                        // once (a DHT lookup misses about 7.5 % of the time, §15.26), then follows
                        // PRESENCE_LOOKUP_RETRY; a find clears it
                        if found.is_some() {
                            p.retried = false;
                        } else if retry_now(false, p.race.linked(), p.retried) {
                            p.retried = true;
                            p.next_lookup_ms = now;
                        }
                        if let Some(pl) = found {
                            // a new node_key (the contact restarted): earlier rounds dialed a dead
                            // key; the race starts over even if the addresses are the same
                            if p.node_key.is_some_and(|k| k != pl.node_key) && !p.race.linked() {
                                p.race = Race::new();
                            }
                            // its first record after a start names no anchors yet. The next one does, and
                            // the race sees nothing new in it: the same key and addresses
                            let anchored = p.node_key == Some(pl.node_key) && pl.anchors.first().is_some_and(|a| p.anchors.first() != Some(a));
                            p.node_key = Some(pl.node_key);
                            // before the dials below: their links then say whose they are
                            self.links.name_node(key, pl.node_key);
                            p.anchors = pl.anchors.clone();
                            // a link to that node_key may already be up: it came up before this
                            // contact existed (the invite's link). The race is done; a second
                            // connection would replace that link and lose what was in flight on
                            // it (M4 latency pass, stand-in 2026-12-03; provisional for orch)
                            if let Some(id) = self.netlinks.iter().find(|(_, n)| n.peer == pl.node_key).map(|(l, _)| *l) {
                                self.by_link.insert(id, key);
                                p.race.mark_linked();
                                p.misses = 0;
                                // the path kind too, as on `LinkUp` (§15.15: the tier-5 hint; a
                                // first contact through a relay comes up this way)
                                let _ = self.events.send(NetEvent::ContactPath { account: key.0, device_id: key.1, relayed: self.relayed_links.contains(&id) });
                                let _ = self.events.send(NetEvent::ContactLinked);
                                self.report_endpoint(key, id, pl.node_key);
                                continue;
                            }
                            let mut c = Candidates::default();
                            if let (Some((ip, _)), Some(mp)) = (pl.ipv4, pl.mapped_port) {
                                c.mapped.push(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(ip), mp)));
                            }
                            if let Some((ip, port)) = pl.ipv4 {
                                c.reflexive.push(SocketAddr::V4(SocketAddrV4::new(Ipv4Addr::from(ip), port)));
                            }
                            for e in &pl.ipv6 {
                                c.ipv6.push(SocketAddr::new(std::net::IpAddr::V6(e.addr.into()), e.port));
                            }
                            let out = p.race.step(race::Input::Candidates(c), now_ms());
                            // a round that begins now goes by the anchor itself
                            let by_anchor = anchored && !p.race.linked() && !out.iter().any(|race::Output::Dial { tier, .. }| *tier == race::Tier::Knock);
                            self.dial_all(key, out);
                            if by_anchor {
                                self.reach_by_anchor(key, pl.node_key);
                            }
                        }
                    }
                    Internal::KeyMismatch(key) => {
                        let now = now_ms();
                        if let Some(p) = self.peers.get_mut(&key)
                            && !p.race.linked()
                            && rekey_due(p.rekey_ms, now)
                        {
                            p.rekey_ms = now;
                            p.misses = 0;
                            p.retried = false;
                            p.next_lookup_ms = now;
                            self.tick_peers(now);
                        }
                    }
                    Internal::DialDone { key, addr, ok } => {
                        if addr == CIRCUIT_PEER {
                            self.circuit_dialing.remove(&key);
                            self.early_dials.remove(&key);
                        }
                        if let Some(p) = self.peers.get_mut(&key) {
                            // a failed dial may mean an outdated presence record: look again soon
                            if !ok && !p.race.linked() && let Some(d) = PRESENCE_LOOKUP_RETRY.get(p.misses) {
                                p.next_lookup_ms = p.next_lookup_ms.min(now_ms() + d.as_millis() as u64);
                                p.misses += 1;
                            }
                            let out = p.race.step(race::Input::DialDone { addr, ok }, now_ms());
                            self.dial_all(key, out);
                        }
                    }
                    Internal::Knocked(v, sure) => self.punch(v, sure),
                    Internal::InviteFound(v, sure) => {
                        let now = now_ms();
                        for a in v {
                            if self.is_self(a) {
                                continue;
                            }
                            // once per address per INVITE_REDIAL
                            if self.invite_dialed.get(&a).is_some_and(|t| now < t + INVITE_REDIAL.as_millis() as u64) {
                                continue;
                            }
                            if !self.invite_budget.take(*a.ip(), sure, now) {
                                continue;
                            }
                            self.invite_dialed.insert(a, now);
                            self.punch(vec![a], true);
                            self.knock_connect(SocketAddr::V4(a), None, None);
                        }
                    }
                    Internal::Published => {}
                    Internal::RelayReady(id, ms) => {
                        let _ = self.events.send(NetEvent::RelayReady { ms });
                        let links: Vec<LinkId> = self.netlinks.keys().copied().collect();
                        let hello = id.hello(&self.node_key, CAP_DATA_RELAY, 256);
                        for l in links {
                            self.send_net(l, NetMsg::RelayHello(Box::new(hello.clone())));
                        }
                        self.relay = Some(*id);
                        self.relay_announced_ms = 0;
                    }
                    Internal::Relays(v) => self.relays_seen(v),
                    Internal::RelayDue(acc, dev) => self.relay_open((acc, dev), 1),
                    Internal::RelayRetry(key, circuit_id, next) => {
                        // unanswered: given up, so it no longer blocks tier 5 for this contact;
                        // a stream sent with it, and its dial, end with it (the relay frees its side)
                        if self.my_circuits.remove(&circuit_id).is_some() {
                            if let Some(link) = self.drop_early_dial(circuit_id) {
                                self.send_net(link, NetMsg::RelayClose { circuit_id, reason: RelayCloseReason::Gone });
                            }
                            if next <= CIRCUIT_TRIES {
                                self.relay_open(key, next);
                            }
                        }
                    }
                    Internal::KeepNode(n) => self.circuit_nodes.push(n),
                    Internal::CircuitOver(id, serial) => self.circuit_over(id, serial),
                    Internal::CallOver(link) => self.call_over(link),
                    Internal::Taken(l, v) => self.on_taken(&l, v),
                    Internal::TagPeers(v, sure) => {
                        let _ = self.events.send(NetEvent::TagPeers { found: v.len() });
                        self.dial_holders(v, Some(sure));
                    }
                    Internal::LookedUp(l) => self.looked_up(&l),
                    Internal::CircuitStream(cid, link, send, recv) => self.on_circuit_stream(cid, link, send, recv),
                    Internal::Remote(peer, addr) => {
                        self.remote_of.insert(peer, addr);
                        // the link may have come up before its address was known here
                        if let Some((id, k)) = self.netlinks.iter().find(|(_, n)| n.peer == peer).and_then(|(id, _)| self.by_link.get(id).map(|k| (*id, *k))) {
                            self.report_endpoint(k, id, peer);
                        }
                    }
                    Internal::RelayDialDone(addr, ok) => {
                        self.relay_dialing.remove(&addr);
                        if !ok {
                            let gone: Vec<NodeId> = self.waiting_addr.iter().filter(|(_, a)| **a == addr).map(|(k, _)| *k).collect();
                            for k in gone {
                                self.waiting.remove(&k);
                                self.waiting_addr.remove(&k);
                            }
                        }
                    }
                    Internal::RelayDialed(peer, addr) => {
                        if self.relay_dialing.get(&addr).is_some_and(|wanted| *wanted) {
                            self.anchor_pending.insert(peer, (addr, now_ms() + HELLO_WAIT.as_millis() as u64));
                        }
                    }
                    Internal::HolderDialDone(addr, peer) => {
                        let wanted = self.holder_dialing.remove(&addr).unwrap_or(false);
                        if let Some(p) = peer
                            && self.past.answered(addr, p)
                        {
                            self.past_answered(p);
                        }
                        self.taken_dialed(addr, peer);
                        // the anchor search wanted it: a relay candidate, as if it had dialed it
                        if let (Some(peer), true) = (peer, wanted) {
                            self.anchor_pending.insert(peer, (addr, now_ms() + HELLO_WAIT.as_millis() as u64));
                        }
                        // what waited for another node at this address (or for a dial that failed)
                        // is dropped, as after a failed relay dial; it is asked for again later
                        let gone: Vec<NodeId> = self.waiting_addr.iter().filter(|(k, a)| **a == addr && Some(**k) != peer).map(|(k, _)| *k).collect();
                        for k in gone {
                            self.waiting.remove(&k);
                            self.waiting_addr.remove(&k);
                        }
                    }
                },
                _ = alive.tick(), if self.started => {
                    // a network change shows as a new reflexive address: re-map and republish
                    if self.reflexive.is_some() && self.cfg.advertise.is_none() && self.refresh_reflexive().await {
                        self.poll_knocks();
                    }
                    let _ = self.events.send(NetEvent::Alive { peers: self.peers.len(), linked: self.peers.values().filter(|p| p.race.linked()).count(), own: self.own.is_some(), reflexive: self.reflexive.is_some() });
                }
                _ = tick.tick(), if self.started => {
                    // the DHT learns the reflexive address from its peers' answers, sometimes
                    // only after start-up (seen on the phone): keep asking until it is known
                    if self.reflexive.is_none() && self.cfg.advertise.is_none() {
                        self.learn_reflexive().await;
                    }
                    self.tick();
                }
                _ = nodes.tick(), if self.started => self.save_nodes().await,
                _ = renew.tick(), if self.started => {
                    if let Some(m) = &self.mapping && !tokio::time::timeout(Duration::from_secs(15), m.renew()).await.unwrap_or(false) {
                        let _ = self.events.send(NetEvent::Mapped { ok: false, reason: "renewal refused" });
                    }
                }
            }
        }
        // the removal's outcome goes back with the acknowledgement: the node's event stream is no
        // longer read at shutdown. None = there was no mapping.
        let mut unmapped = None;
        if let Some(m) = self.mapping.take() {
            let ok = tokio::time::timeout(Duration::from_secs(4), m.remove()).await.unwrap_or(false);
            unmapped = Some(ok);
            let _ = self.events.send(NetEvent::Unmapped { ok });
        }
        self.quic.close(CloseReason::Shutdown);
        if let Some(d) = done {
            let _ = d.send(unmapped);
        }
    }

    /// Re-reads the reflexive address; if it changed (a network change), the old mapping is
    /// removed, a new one tried, and presence republished at the next tick.
    async fn refresh_reflexive(&mut self) -> bool {
        let now = match tokio::time::timeout(Duration::from_secs(2), self.dht.public_v4()).await {
            Ok(a) => a,
            Err(_) => return false,
        };
        if now.is_none() || now == self.reflexive {
            return false;
        }
        let _ = self.events.send(NetEvent::NetworkChanged);
        if let Some(m) = self.mapping.take() {
            let ok = tokio::time::timeout(Duration::from_secs(4), m.remove()).await.unwrap_or(false);
            let _ = self.events.send(NetEvent::Unmapped { ok });
        }
        self.mapped = None;
        self.reflexive = None;
        self.published_ms = 0;
        self.learn_reflexive().await;
        for p in self.peers.values_mut() {
            p.misses = 0;
        }
        true
    }

    /// The target side of the knock (§4.4): polls this device's knock infohash (current and
    /// previous slot); announcers not yet seen in this slot get punch datagrams (`punch`).
    fn poll_knocks(&mut self) {
        let Some(own) = &self.own else { return };
        let unix_s = now_ms() / 1000;
        let ihs: Vec<[u8; 20]> = knock::poll_slots(unix_s).iter().map(|s| knock::infohash(&own.addr_key, &own.device_id, *s)).collect();
        let slot = knock::slot_of(unix_s);
        if self.knock_slot != slot {
            self.knock_slot = slot;
            self.knock_seen.clear();
        }
        let dht = self.dht.clone();
        let ev = self.events.clone();
        let itx = self.itx.clone();
        // §15.26: both slots at once, and announcers are punched as the lookups find them
        let linked = self.linked_addrs();
        tokio::spawn(async move {
            let found = lookup_each(&dht, ihs, linked, move |v, sure| {
                let _ = itx.send(Internal::Knocked(v, sure));
            })
            .await;
            let _ = ev.send(NetEvent::KnockPolled { announcers: found });
        });
    }

    /// M4 §6.2, single-use invites: announce on each `invite_knock` (renewed every
    /// `INVITE_REANNOUNCE`) and poll it; addresses found are punched and dialed.
    fn poll_invites(&mut self) {
        if self.invite_knocks.is_empty() {
            return;
        }
        let now = now_ms();
        let announce = now >= self.invite_announced_ms + INVITE_REANNOUNCE.as_millis() as u64;
        if announce {
            self.invite_announced_ms = now;
        }
        let ihs = self.invite_knocks.clone();
        let dht = self.dht.clone();
        let itx = self.itx.clone();
        let ev = self.events.clone();
        // with a port mapping, announce the mapped port (reachable from outside, and hairpinned
        // by the home router); otherwise the implied port (the DHT socket's reflexive one)
        let port = self.mapped;
        // §15.26 (a): the announce runs on its own, and the lookup does not wait for it. On the
        // real DHT an announce takes about 3.0 s (p95 6.5 s), and the other side's address is
        // usually there already: the inviter announced when it made the invite.
        if announce {
            for ih in ihs.clone() {
                let dht = dht.clone();
                tokio::spawn(async move {
                    let _ = dht.announce(ih, port).await;
                });
            }
        }
        // §15.26 (b): addresses are dialed as the lookups find them (the first after about
        // 0.23 s), not at the end of the lookup (about 2.5 s, p95 10.7 s); one that comes later in
        // the same lookup is dialed too, so a stale first answer costs no new lookup
        let linked = self.linked_addrs();
        tokio::spawn(async move {
            let found = lookup_each(&dht, ihs, linked, move |v, sure| {
                let _ = itx.send(Internal::InviteFound(v, sure));
            })
            .await;
            let _ = ev.send(NetEvent::InvitePolled { found });
        });
    }

    /// The addresses that a link is open to.
    fn linked_addrs(&self) -> HashSet<SocketAddr> {
        self.netlinks.values().filter_map(|n| self.remote_of.get(&n.peer).copied()).collect()
    }

    /// Punch datagrams ([`targets::PUNCH_AT`]) toward `to` (a forwarded punch request: no dedup).
    fn punch_now(&mut self, mut to: Vec<SocketAddrV4>) {
        let now = now_ms();
        to.retain(|a| self.punch_budget.take(*a.ip(), true, now));
        if to.is_empty() {
            return;
        }
        let dht = self.dht.clone();
        tokio::spawn(async move {
            let mut rng = hp_link::rng::OsRng;
            let start = tokio::time::Instant::now();
            for ms in targets::PUNCH_AT {
                tokio::time::sleep_until(start + Duration::from_millis(ms)).await;
                for a in &to {
                    dht.send_datagram(knock::punch_datagram(&mut rng), *a).await;
                }
            }
        });
    }

    /// Punch datagrams ([`targets::PUNCH_AT`]) from the DHT socket toward new announcers, so the
    /// initiator's Initials get through this device's NAT. `sure`: see `targets::Budget`.
    fn punch(&mut self, from: Vec<SocketAddrV4>, sure: bool) {
        let others: Vec<SocketAddrV4> = from.into_iter().filter(|a| !self.is_self(*a)).collect();
        // Latency pass (stand-in, 2026-12-02; provisional for orch): an announcer is punched again
        // (after `PUNCH_AGAIN`) while no link to its address exists. With a
        // once-per-slot rule, a contact that restarted within the 10 min slot behind the same
        // NAT mapping (the same reflexive address) was never punched again, and its knock failed
        // until the slot changed.
        let now = now_ms();
        let linked = self.linked_addrs();
        let new: Vec<SocketAddrV4> = others
            .into_iter()
            .filter(|a| !linked.contains(&SocketAddr::V4(*a)))
            .filter(|a| self.knock_seen.get(a).is_none_or(|last| now >= last + targets::PUNCH_AGAIN))
            .filter(|a| self.punch_budget.take(*a.ip(), sure, now))
            .collect();
        for a in &new {
            self.knock_seen.insert(*a, now);
        }
        if new.is_empty() {
            return;
        }
        let _ = self.events.send(NetEvent::Punching { targets: new.len() });
        let dht = self.dht.clone();
        tokio::spawn(async move {
            let mut rng = hp_link::rng::OsRng;
            let start = tokio::time::Instant::now();
            for ms in targets::PUNCH_AT {
                tokio::time::sleep_until(start + Duration::from_millis(ms)).await;
                for a in &new {
                    dht.send_datagram(knock::punch_datagram(&mut rng), *a).await;
                }
            }
        });
    }

    /// Reads the reflexive address from the DHT; once known, tries the port mapping (N9).
    async fn learn_reflexive(&mut self) {
        let info = match tokio::time::timeout(Duration::from_secs(2), self.dht.public_v4()).await {
            Ok(a) => a,
            Err(_) => {
                let _ = self.events.send(NetEvent::TimedOut { what: "dht info" });
                None
            }
        };
        let Some(r) = info else { return };
        self.reflexive = Some(r);
        let _ = self.events.send(NetEvent::Reflexive { ms: now_ms().saturating_sub(self.t0) });
        if !self.cfg.portmap {
            return;
        }
        // igd-next's HTTP calls to the gateway have no timeout of their own
        let mapped = match tokio::time::timeout(Duration::from_secs(15), portmap::map(self.port, *r.ip())).await {
            Ok(x) => x,
            Err(_) => {
                let _ = self.events.send(NetEvent::TimedOut { what: "port mapping" });
                return;
            }
        };
        match mapped {
            Ok(m) => {
                let _ = self.events.send(NetEvent::Mapped { ok: true, reason: "mapped" });
                self.mapped = Some(m.external.port());
                self.mapping = Some(m);
            }
            Err(e) => {
                let _ = self.events.send(NetEvent::Mapped { ok: false, reason: match e {
                    portmap::MapError::NoGateway => "no gateway",
                    portmap::MapError::NotPublic => "external address not public or not reflexive",
                    portmap::MapError::Refused => "refused",
                } });
            }
        }
    }

    // ------------------------------------------------------------------ net channel, anchors

    /// Sends a net message on `link`, split into link-control frames.
    fn send_net(&mut self, link: LinkId, m: NetMsg) {
        let opened = if let NetMsg::RelayOpen { circuit_id, .. } = &m { Some(*circuit_id) } else { None };
        self.send_net_msg(link, m);
        if let Some(circuit_id) = opened {
            self.early_circuit(link, circuit_id);
        }
    }

    fn send_net_msg(&mut self, link: LinkId, m: NetMsg) {
        let Some(nl) = self.netlinks.get_mut(&link) else { return };
        #[cfg(test)]
        self.said.push((link, m.clone()));
        let seq = nl.seq;
        nl.seq = nl.seq.wrapping_add(1);
        let Ok(parts) = hp_wire::net::split(&m, seq, FrameSize::M.cap()) else { return };
        for p in parts {
            let Ok(body) = p.encode() else { return };
            let Ok(pt) = Frame::Control(body).encode(FrameSize::M) else { return };
            let Ok(b) = <Box<[u8; FRAME_M_PLAIN]>>::try_from(pt.into_boxed_slice()) else { return };
            // net messages are small control messages (circuit set-up, punch requests,
            // registration): ahead of the link's queued bundles (M4 latency pass, §15.14)
            self.links.send_urgent(link, b);
        }
    }

    /// A net-channel frame body from `link`: reassembled, then handled. A malformed message
    /// closes the link (M3 rule); unknown types are ignored.
    fn on_net_frame(&mut self, link: LinkId, body: Vec<u8>) {
        if body.first() != Some(&CHANNEL_NET) {
            return;
        }
        let Some(nl) = self.netlinks.get_mut(&link) else { return };
        let msg = NetPart::decode(&body).and_then(|p| nl.reasm.push(p));
        match msg {
            Err(_) => {
                let _ = self.events.send(NetEvent::NetFrameError);
                self.links.close(link);
            }
            Ok(Some(Some(m))) => self.on_net_msg(link, m),
            Ok(_) => {}
        }
    }

    fn on_net_msg(&mut self, link: LinkId, m: NetMsg) {
        let Some(peer) = self.netlinks.get(&link).map(|n| n.peer) else { return };
        if !self.takes(link, &m) {
            return;
        }
        if let NetMsg::PunchRequest { target, sealed } = m {
            // relay: forward to the target's link with the requester's address as seen here
            if self.relay.is_none() {
                return;
            }
            let observed = match self.remote_of.get(&peer) {
                Some(SocketAddr::V4(a)) => *a,
                _ => return,
            };
            let to = self.netlinks.iter().find(|(_, n)| n.peer == target).map(|(l, _)| *l).filter(|l| self.link_has_room(*l));
            let _ = self.events.send(NetEvent::PunchForwarded { ok: to.is_some() });
            if let Some(to) = to {
                self.send_net(to, NetMsg::PunchForward { observed: Endpoint::ipv4(observed.ip().octets(), observed.port()), sealed });
            }
            return;
        }
        if let NetMsg::TakeThere { answer, tags } = m {
            self.take_there(peer, answer, tags);
            return;
        }
        if let NetMsg::FetchThere { relay, node_key, tag } = m {
            self.fetch_there(link, peer, &relay, node_key, tag);
            return;
        }
        if let NetMsg::There(items) = m {
            self.heard_there(peer, items);
            return;
        }
        if let NetMsg::InvitePunch { invite_tag, sealed } = m {
            self.forward_invite_punch(link, peer, invite_tag, sealed);
            return;
        }
        match m {
            NetMsg::Register(items) => {
                // anchor: serve these tags for this client (§6.1)
                if self.relay.is_none() {
                    let reply: Vec<RegisteredItem> = items.iter().map(|i| RegisteredItem { tag: i.tag, status: RegStatus::Refused, hold_until_min: 0 }).collect();
                    self.send_net(link, NetMsg::Registered(reply));
                    return;
                }
                let now = now_ms();
                let default_until = now + hp_wire::consts::ANCHOR_HOLD_MAX.as_millis() as u64;
                let mut reply = Vec::new();
                let linked: HashSet<NodeId> = self.netlinks.values().map(|n| n.peer).collect();
                for i in &items {
                    // M5a: a tag has every client that registers it, but a reserved one only its
                    // inviter: it is not taken over while that client is linked, and is once it left,
                    // with its bundle
                    let reserved = i.flags & REG_RESERVED_INVITE_TAG != 0;
                    if !self.has_room(&peer, &i.tag) {
                        reply.push(RegisteredItem { tag: i.tag, status: RegStatus::QuotaFull, hold_until_min: 0 });
                        continue;
                    }
                    let free = self.served.entry(i.tag).or_default().free(&peer, reserved, self.cached.contains_key(&i.tag), &linked);
                    if free == Free::Alone {
                        self.served.remove(&i.tag);
                        if reserved {
                            if let Some((k, _, _)) = self.cached.get_mut(&i.tag) {
                                *k = peer;
                            }
                        } else if self.cached.get(&i.tag).is_some_and(|(k, _, _)| *k != peer) {
                            self.cached.remove(&i.tag);
                            self.reserved_changed();
                        }
                    }
                    let free = free != Free::No;
                    // §6.6: a client may ask a longer hold for a tag whose bundle follows (its
                    // account-state backup), up to RECOVERY_BACKUP_HOLD
                    let until = if i.flags & REG_INVITE_BUNDLE_FOLLOWS != 0 && i.hold_until_min != 0 {
                        (u64::from(i.hold_until_min) * 60_000).clamp(default_until, now + hp_wire::consts::RECOVERY_BACKUP_HOLD.as_millis() as u64)
                    } else if reserved && let Some((_, held, _)) = self.cached.get_mut(&i.tag).filter(|(k, _, _)| *k == peer) {
                        // an invite whose bundle is here: both are held for as long (§15.4), from the
                        // client's last registration on
                        *held = (*held).max(now + hp_wire::consts::ANCHOR_HOLD_MAX_RESERVED.as_millis() as u64);
                        *held
                    } else {
                        default_until
                    };
                    if free {
                        self.served.entry(i.tag).or_default().register(Client { key: peer, since: now, until, reserved, held: i.flags & REG_HELD != 0 }, &linked);
                    }
                    reply.push(RegisteredItem { tag: i.tag, status: if free { RegStatus::Ok } else { RegStatus::Refused }, hold_until_min: (until / 60_000) as u32 });
                }
                let any = reply.iter().any(|i| i.status == RegStatus::Ok);
                self.send_net(link, NetMsg::Registered(reply));
                // one that got nothing changes nothing: a client that asks again and again would
                // otherwise renew the announcements and the filter on every link each time
                if any {
                    self.served_changed = true;
                    self.tell_served();
                }
                return;
            }
            NetMsg::Unregister(tags) => {
                let mut gone = false;
                self.served.retain(|t, c| {
                    if tags.contains(t) {
                        gone |= c.retain(|x| x.key != peer);
                    }
                    !c.0.is_empty()
                });
                if gone {
                    // what was still to be announced for it isn't any more
                    self.served_changed = true;
                    self.tell_served();
                }
                return;
            }
            NetMsg::CacheBundle { invite_tag, bundle } => {
                // anchor: hold an invite bundle for its inviter (reserved hold, §6.2); the tag is
                // served for the inviter, so requests sent to it are held here too
                let linked: HashSet<NodeId> = self.netlinks.values().map(|n| n.peer).collect();
                let cached = self.cached.contains_key(&invite_tag);
                if self.relay.is_none() || self.served.get(&invite_tag).is_some_and(|c| c.free(&peer, true, cached, &linked) == Free::No) || !self.has_room(&peer, &invite_tag) {
                    return;
                }
                let used: usize = self.cached.iter().filter(|(t, (k, _, _))| *k == peer && **t != invite_tag).map(|(_, (_, _, b))| b.len()).sum();
                if (used + bundle.len()) as u64 > hp_wire::consts::ANCHOR_HOLD_QUOTA {
                    return;
                }
                // the reserved hold, or the longer one the client registered for a backup (§6.6)
                let registered = self.served.get(&invite_tag).and_then(|c| c.get(&peer)).map_or(0, |c| c.until);
                let until = (now_ms() + hp_wire::consts::ANCHOR_HOLD_MAX_RESERVED.as_millis() as u64).max(registered);
                let reserved_new = self.cached.insert(invite_tag, (peer, until, bundle)).is_none();
                let held = self.served.get(&invite_tag).and_then(|c| c.get(&peer)).is_some_and(|c| c.held);
                let fresh = self.served.insert(invite_tag, Clients(vec![Client { key: peer, since: now_ms(), until, reserved: true, held }])).is_none_or(|c| c.get(&peer).is_none());
                self.served_changed = true;
                if fresh {
                    self.tell_served();
                }
                if reserved_new {
                    self.reserved_changed();
                }
                self.send_net(link, NetMsg::BundleReply { invite_tag, bundle: None });
                return;
            }
            NetMsg::DropBundle { invite_tag } => {
                if self.cached.get(&invite_tag).is_some_and(|(k, _, _)| *k == peer) {
                    self.cached.remove(&invite_tag);
                    let _ = self.events.send(NetEvent::DroppedTags(Tags(vec![invite_tag])));
                    self.reserved_changed();
                }
                return;
            }
            NetMsg::FetchBundle { invite_tag } => {
                // M5a §6.3: a client of this anchor may have it
                if !self.pass_on(link, invite_tag)
                    && let Some(m) = self.fetch_answer(link, invite_tag)
                {
                    self.send_net(link, m);
                }
                return;
            }
            NetMsg::FetchPiece { first, tag } => {
                if !self.pass_on_piece(link, first, tag)
                    && let Some(m) = self.fetch_answer(link, tag)
                {
                    self.send_net(link, m);
                }
                return;
            }
            NetMsg::AskClient { ask, tag } => {
                self.asked_by_anchor(link, ask, tag);
                return;
            }
            NetMsg::ClientReply { ask, tag, bundle } => {
                self.client_reply(peer, ask, tag, bundle);
                return;
            }
            NetMsg::BundleReply { invite_tag, bundle } => {
                let fetched = self.fetched_there(peer, invite_tag, &bundle);
                if self.object_answer(peer, invite_tag, &bundle) || fetched {
                    return;
                }
                if self.is_recovery(link, &invite_tag) {
                    let _ = self.events.send(NetEvent::Recovery { link, tag: Tag(invite_tag), bundle: bundle.map(Sealed) });
                    return;
                }
                match bundle {
                    Some(b) if self.fetching.contains(&invite_tag) => {
                        let _ = self.events.send(NetEvent::InviteBundle(Sealed(b)));
                    }
                    None if self.invite_cache.iter().any(|(t, _, _)| *t == invite_tag) => {
                        let _ = self.events.send(NetEvent::InviteCached);
                    }
                    None if self.backup.as_ref().is_some_and(|(t, _)| *t == invite_tag) => {
                        let _ = self.events.send(NetEvent::BackupCached);
                    }
                    _ => {}
                }
                return;
            }
            NetMsg::Registered(items) => {
                let ok = items.iter().filter(|i| i.status == RegStatus::Ok).count();
                // M5a: the anchor has no room: another one is looked for at once
                if self.no_room_for_own(link, &items)
                    && let Some(a) = self.anchors.iter_mut().find(|a| a.link == link && !a.full)
                {
                    a.full = true;
                    self.anchor_search_ms = 0;
                }
                // a device that comes back within its old link's idle timeout finds its tags taken
                // by the node key it had before; they are free once the anchor sees that link gone
                // The wait goes on growing over a good answer: that may be to one message of several
                if ok < items.len() && self.anchors.iter().any(|a| a.link == link) {
                    let parked = |t: &[u8; 8]| self.backup.as_ref().is_some_and(|(b, _)| b == t) || self.objects.has(t);
                    let backup = items.iter().any(|i| i.status != RegStatus::Ok && parked(&i.tag));
                    let (due, wait, post) = self.register_again.entry(link).or_insert((0, REGISTER_AGAIN_MS, false));
                    *post |= backup;
                    if *due == 0 {
                        *due = now_ms() + *wait;
                        *wait = (*wait * 2).min(REGISTER_AGAIN_MAX_MS);
                    }
                }
                if self.anchors.iter().any(|a| a.link == link) {
                    for i in &items {
                        if i.status == RegStatus::Ok {
                            if self.tags_refused.remove(&(link, i.tag))
                                && let Some((t, b, _)) = self.invite_cache.iter().find(|(t, b, _)| *t == i.tag && !b.is_empty()).cloned()
                            {
                                self.send_net(link, NetMsg::CacheBundle { invite_tag: t, bundle: b });
                            }
                        } else if self.my_tags.contains(&i.tag) || self.invite_cache.iter().any(|(t, _, _)| *t == i.tag) {
                            self.tags_refused.insert((link, i.tag));
                        }
                    }
                }
                let _ = self.events.send(NetEvent::Registered { ok, refused: items.len() - ok });
                return;
            }
            NetMsg::RelayOpen { circuit_id, target } => {
                // relay: offer the circuit to the target's link
                if self.relay.is_none() {
                    return;
                }
                self.circuit_asked(link, circuit_id, target);
                return;
            }
            NetMsg::RelayIncoming { circuit_id } => {
                // target: accept; open this end's stream to the relay and listen on it
                if !self.takes_call(link) {
                    return;
                }
                let _ = self.events.send(NetEvent::RelayIncoming);
                self.send_net(link, NetMsg::RelayAccept { circuit_id });
                self.circuit_end(link, circuit_id, None);
                return;
            }
            NetMsg::RelayAccept { circuit_id } => {
                if self.relay.is_some() {
                    // relay: from the target, to the initiator
                    match self.circuits.get(&circuit_id).filter(|c| c.b == link && self.link_has_room(c.a)) {
                        Some(c) => {
                            let a = c.a;
                            let _ = self.events.send(NetEvent::CircuitStage("accept forwarded"));
                            self.send_net(a, NetMsg::RelayAccept { circuit_id });
                        }
                        None => {
                            let _ = self.events.send(NetEvent::CircuitStage("accept for an unknown circuit"));
                        }
                    }
                } else if let Some((key, expect)) = self.my_circuits.remove(&circuit_id) {
                    // initiator: open this end's stream and dial through it, unless it went with
                    // the RelayOpen (§15.15), the contact linked meanwhile, or another circuit to
                    // it is already being dialed
                    if self.early_dials.get(&key).is_some_and(|(c, _, _)| *c == circuit_id) {
                        // answered; its dial runs already
                    } else if self.circuit_dialing.contains(&key) || self.peers.get(&key).is_some_and(|p| p.race.linked()) {
                        self.send_net(link, NetMsg::RelayClose { circuit_id, reason: RelayCloseReason::Gone });
                    } else {
                        self.circuit_dialing.insert(key);
                        self.circuit_end(link, circuit_id, Some((key, expect)));
                    }
                } else {
                    // an answer to a circuit given up (`CIRCUIT_RETRY`): the relay frees it
                    self.send_net(link, NetMsg::RelayClose { circuit_id, reason: RelayCloseReason::Gone });
                }
                return;
            }
            NetMsg::RelayClose { circuit_id, .. } => {
                self.circuit_closed_by(link, circuit_id);
                self.drop_early_stream(circuit_id, link);
                self.my_circuits.remove(&circuit_id);
                self.drop_early_dial(circuit_id);
                return;
            }
            _ => {}
        }
        if let NetMsg::PunchForward { observed, sealed } = m {
            // target: only from an anchor, since it says where the request came from (M4 §4.5): anybody
            // else could name whom they like. By its key, since a link may just have been replaced
            if !self.anchors.iter().any(|a| a.relay_node_key == peer) && !self.past.is_one(&peer) {
                return;
            }
            // and only a request sealed to this device's address key is acted on
            let now = now_ms();
            let now_s = now / 1000;
            let tier3 = self.own.as_ref().and_then(|own| punch::open(&sealed, &own.addr_key, presence::epoch_of(now_s), now_s));
            let Some(p) = tier3 else {
                // M4 §15.28: or an invite punch for one of this device's open single-use invites
                self.on_invite_punch(&observed, &sealed, now_s);
                return;
            };
            // hardening (2026-12-10, approved by orch): `observed` and the candidates on its IP
            // only, and never a replay (tier 3's own nonce cache, failing closed when full)
            let Some(mut to) = punch_targets(p, &observed, &mut self.punch_nonces, now) else { return };
            to.retain(|a| !self.is_self(*a));
            let _ = self.events.send(NetEvent::PunchedOnRequest);
            self.punch_now(to);
            return;
        }
        if let NetMsg::RelayHello(h) = m {
            let week = relay_id::week_of(now_ms() / 1000);
            // §6.6: while a restored device seeks its backup, a link whose peer is a relay (its
            // hello checks out) is asked for the recovery tags (review fix 5); the check costs an
            // Argon2id evaluation, so it is made only then, for an anchor candidate below, or for who
            // answered where an anchor was before
            let pending = self.anchor_pending.contains_key(&peer);
            let past = self.past.awaits_hello(&peer);
            let taken = self.taking.awaits_hello(&peer);
            let check = pending || past || taken || !self.recovery.is_empty();
            let valid = check && relay_id::verify_hello(&h, &peer, week, self.cfg.pow_bits);
            if past && self.past.checked(&peer, valid) {
                self.back_at(&peer);
            } else if !check {
                self.past.keep_hello(link, *h);
            }
            if valid && self.relay_peers.insert(link) {
                for t in self.recovery.clone() {
                    self.send_net(link, NetMsg::FetchBundle { invite_tag: t });
                }
            }
            if taken {
                self.taken_hello(peer, valid);
            }
            // a client takes as anchors only relays it dialed for that purpose, after checking
            // the hello: the proof of work, and the signature binding the relay key to this link
            if !self.wants_anchors() || self.anchors.iter().any(|a| a.link == link) {
                return;
            }
            let Some((addr, _)) = self.anchor_pending.remove(&peer) else { return };
            // a relay finds itself in the swarm: by its address it is left out (`is_self`), unless that
            // is not what it takes it for
            if !valid || peer == self.node_key {
                self.links.close(link);
                return;
            }
            // one that has no room for our tags gives way
            if self.anchors.len() >= usize::from(ANCHORS_MAX)
                && let Some(i) = self.anchors.iter().position(|a| a.full)
            {
                let a = self.anchors.remove(i);
                self.anchors_full.insert(a.addr, now_ms() + ANCHOR_FULL_AWAY.as_millis() as u64);
                if !self.by_link.contains_key(&a.link) {
                    self.links.close(a.link);
                }
            }
            if self.anchors.len() < usize::from(ANCHORS_MAX) {
                self.anchors.push(AnchorLink { link, relay_node_key: peer, addr, full: false, kept: Vec::new() });
                let _ = self.events.send(NetEvent::Anchored { anchors: self.anchors.len(), had: self.past.had_at(&addr) });
                self.tell_anchor_links();
                self.register(link);
                // it is asked at once to take there what this device went for itself so far
                self.sought.clear();
                for (t, b, _) in self.invite_cache.clone() {
                    if !b.is_empty() {
                        self.send_net(link, NetMsg::CacheBundle { invite_tag: t, bundle: b });
                    }
                }
                self.post_backup(link);
                self.post_own_object(link);
            }
        }
    }

    /// This node's own answer to `FetchBundle` on `link`; `None`: the engine gives it.
    ///
    /// An anchor answers from its cache; an inviter from its own single-use invites (a reusable bundle
    /// never comes from the inviter itself: address privacy).
    fn fetch_answer(&mut self, link: LinkId, invite_tag: [u8; 8]) -> Option<NetMsg> {
        // M5a §6.3: a held backup's piece has its turn beside what a client cached under its tag
        if self.piece_before_cache(link, &invite_tag) && self.ask_engine(link, invite_tag) {
            return None;
        }
        let bundle = self.bundle_here(link, &invite_tag);
        if bundle.is_none() && self.ask_engine(link, invite_tag) {
            return None;
        }
        Some(NetMsg::BundleReply { invite_tag, bundle })
    }

    /// What this node itself has under `tag` for whoever asks on `link`, but for what the engine holds.
    fn bundle_here(&self, link: LinkId, tag: &[u8; 8]) -> Option<Vec<u8>> {
        self.cached.get(tag).map(|(_, _, b)| b.clone()).or_else(|| self.invite_cache.iter().find(|(t, b, r)| t == tag && !*r && !b.is_empty()).map(|(_, b, _)| b.clone())).or_else(|| self.own_piece(link, tag))
    }

    fn has_here(&self, link: LinkId, tag: &[u8; 8]) -> bool {
        self.kept.has(tag) || self.bundle_here(link, tag).is_some()
    }

    /// Relay: announce on today's swarm every `RELAY_ANNOUNCE` (with the mapped port if any).
    /// Client: look for relays while below `ANCHORS_MIN`; drop candidates that sent no hello.
    fn tick_anchors(&mut self, now: u64) {
        if self.relay.is_some() && now >= self.relay_announced_ms + RELAY_ANNOUNCE.as_millis() as u64 {
            self.relay_announced_ms = now;
            let ih = relay_id::swarm_infohash(relay_id::day_of(now / 1000));
            let dht = self.dht.clone();
            let port = self.mapped;
            tokio::spawn(async move {
                let _ = dht.announce(ih, port).await;
            });
        }
        if self.relays_found.1.is_some_and(|t| now >= t + RELAYS_WAIT.as_millis() as u64) {
            self.relays_early = self.lookups.any(For::Relays);
            self.choose_relays();
        }
        if !self.cfg.anchors || !self.wants_anchors() {
            return;
        }
        let expired: Vec<NodeId> = self.anchor_pending.iter().filter(|(_, (_, d))| now >= *d).map(|(k, _)| *k).collect();
        for k in expired {
            self.anchor_pending.remove(&k);
        }
        if self.anchors.iter().filter(|a| !a.full).count() >= usize::from(ANCHORS_MIN) || self.reflexive.is_none() || now < self.anchor_search_ms {
            return;
        }
        self.anchor_search_ms = now + ANCHOR_SEARCH.as_millis() as u64;
        let day = relay_id::day_of(now / 1000);
        for d in [day, day.saturating_sub(1)] {
            // no tag's lookup: they are told apart by the infohash alone
            self.lookups.add(For::Relays, [0; 8], relay_id::swarm_infohash(d), false);
        }
        self.start_lookups();
    }

    fn relays_seen(&mut self, v: Vec<SocketAddrV4>) {
        if !v.is_empty() {
            self.relays_found.0.extend(v);
            self.relays_found.1.get_or_insert_with(now_ms);
        }
    }

    /// The choice is among all relays that both days have (§4.3), so it waits for the later lookup, but no
    /// longer than [`RELAYS_WAIT`] after the first relay. What comes after that is chosen from in its turn.
    fn choose_relays(&mut self) {
        let (found, _) = std::mem::take(&mut self.relays_found);
        let _ = self.events.send(NetEvent::RelaysFound { n: found.len() });
        self.taking.searched(!found.is_empty(), now_ms());
        self.dial_relays(found.into_iter().collect());
    }

    /// Dials relay candidates (any key; the hello is checked on arrival), chosen as §4.3 has it.
    fn dial_relays(&mut self, v: Vec<SocketAddrV4>) {
        // a holder dial to the same address is under way: it becomes the relay candidate when it
        // connects (`HolderDialDone`), instead of a second connection (§15.15). So does a dial for a
        // message to a contact's anchor (M4 §15.15): the search would otherwise have found nothing to dial,
        // and the device had no anchor until the next one, 30 s later
        for a in &v {
            for dialing in [&mut self.holder_dialing, &mut self.relay_dialing] {
                if let Some(w) = dialing.get_mut(a) {
                    *w = true;
                }
            }
        }
        let busy: Vec<SocketAddrV4> = self.anchors.iter().map(|a| a.addr).chain(self.anchor_pending.values().map(|(a, _)| *a)).chain(self.relay_dialing.keys().copied()).chain(self.holder_dialing.keys().copied()).collect();
        let wanted = self.holder_dialing.values().chain(self.relay_dialing.values()).filter(|w| **w).count();
        let anchors = self.anchors.iter().filter(|a| !a.full).count();
        let room = usize::from(ANCHORS_MAX).saturating_sub(anchors + self.anchor_pending.len() + wanted);
        let now = now_ms();
        self.anchors_full.retain(|_, until| *until > now);
        let free: Vec<SocketAddrV4> = v.into_iter().filter(|a| !self.is_self(*a) && !busy.contains(a) && !self.anchors_full.contains_key(a)).collect();
        let have: Vec<SocketAddrV4> = self.anchors.iter().filter(|a| !a.full).map(|a| a.addr).chain(self.anchor_pending.values().map(|(a, _)| *a)).chain(self.relay_dialing.keys().copied()).collect();
        let picked = choice::choose(free, &have, room, &mut hp_link::rng::OsRng);
        for addr in picked {
            self.relay_dialing.insert(addr, true);
            let quic = self.quic.clone();
            let links = self.links.clone();
            let itx = self.itx.clone();
            let own = self.node_key;
            tokio::spawn(async move {
                let mut ok = false;
                if let Ok(Ok(l)) = tokio::time::timeout(Duration::from_secs(10), quic.connect(SocketAddr::V4(addr))).await {
                    let _ = itx.send(Internal::RelayDialed(*l.peer(), addr));
                    let _ = itx.send(Internal::Remote(*l.peer(), l.remote()));
                    links.attach(l, LinkKind::Internet, own);
                    ok = true;
                }
                let _ = itx.send(Internal::RelayDialDone(addr, ok));
            });
        }
    }

    // ------------------------------------------------------------------ tier 5 (relay)

    /// Initiator: asks the contact's anchor for a circuit (if still unlinked, with no circuit to
    /// it pending or being dialed). `attempt` counts the asks of this tier-5 attempt.
    fn relay_open(&mut self, key: ([u8; 32], [u8; 16]), attempt: u8) {
        let Some(p) = self.peers.get(&key) else { return };
        let (Some(expect), Some(a)) = (p.node_key, p.anchors.first().copied()) else { return };
        if p.race.linked() || self.circuit_dialing.contains(&key) || self.my_circuits.values().any(|(k, _)| *k == key) {
            return;
        }
        let mut b = [0u8; 4];
        rand_core::Rng::fill_bytes(&mut hp_link::rng::OsRng, &mut b);
        let circuit_id = u32::from_be_bytes(b);
        self.my_circuits.insert(circuit_id, (key, expect));
        let _ = self.events.send(NetEvent::RelayOpened);
        self.send_to_anchor(a, NetMsg::RelayOpen { circuit_id, target: expect });
        let itx = self.itx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(CIRCUIT_RETRY).await;
            let _ = itx.send(Internal::RelayRetry(key, circuit_id, attempt + 1));
        });
    }

    /// One end of a circuit: opens a stream on the anchor link, sends the header, and runs the
    /// end-to-end QUIC connection over it with this device's internet identity. The initiator
    /// (`dial` = the contact and its key) connects; the target accepts. The leg is attached as
    /// `PeerRelay`.
    fn circuit_end(&mut self, link: LinkId, circuit_id: u32, dial: Option<(DevKey, NodeId)>) -> tokio::task::AbortHandle {
        let links = self.links.clone();
        let identity = self.quic.identity.clone();
        let own = self.node_key;
        let itx = self.itx.clone();
        let ev = self.events.clone();
        // a call counts until its task ends, in whatever way
        let call = dial.is_none().then(|| Call(itx.clone(), link));
        let task = tokio::spawn(async move {
            let _call = call;
            let t = now_ms();
            // the initiator's dial ends here too (`circuit_dialing`)
            let failed = |itx: &tokio::sync::mpsc::UnboundedSender<Internal>| {
                if let Some((key, _)) = dial {
                    let _ = itx.send(Internal::DialDone { key, addr: CIRCUIT_PEER, ok: false });
                }
            };
            let Some((mut send, recv)) = links.open_stream(link).await else {
                let _ = ev.send(NetEvent::CircuitStage("no stream"));
                failed(&itx);
                return;
            };
            let mut hdr = CIRCUIT_MAGIC.to_vec();
            hdr.extend_from_slice(&circuit_id.to_be_bytes());
            if send.write_all(&hdr).await.is_err() {
                let _ = ev.send(NetEvent::CircuitStage("header not sent"));
                failed(&itx);
                return;
            }
            let _ = ev.send(NetEvent::CircuitStage("stream open"));
            let sock = Arc::new(StreamDatagrams::new(send, recv));
            let Ok(node) = QuicNode::with_socket_shared(identity, sock, hp_link::tls::provider()) else {
                failed(&itx);
                return;
            };
            let node = Arc::new(node);
            // the actor keeps the endpoint while the node runs
            let _ = itx.send(Internal::KeepNode(node.clone()));
            match dial {
                Some((key, expect)) => {
                    let ok = match tokio::time::timeout(Duration::from_secs(15), node.connect(CIRCUIT_PEER)).await {
                        Ok(Ok(l)) if *l.peer() == expect => {
                            links.attach(l, LinkKind::PeerRelay, own);
                            true
                        }
                        Ok(Ok(l)) => {
                            l.close(CloseReason::NameMismatch);
                            false
                        }
                        _ => false,
                    };
                    let _ = ev.send(NetEvent::Dialed { tier: race::Tier::Relay, ok, ms: now_ms().saturating_sub(t) });
                    let _ = itx.send(Internal::DialDone { key, addr: CIRCUIT_PEER, ok });
                }
                None => {
                    if let Ok(Some(Ok(l))) = tokio::time::timeout(Duration::from_secs(20), node.accept()).await {
                        links.attach(l, LinkKind::PeerRelay, own);
                    }
                }
            }
        });
        task.abort_handle()
    }

    /// Initiator: the circuit's stream goes with its `RelayOpen` (M4 §15.15; provisional, for orch
    /// to confirm). The relay then joins the circuit as soon as the target's stream comes, without
    /// the accept's trip back to the initiator and the stream's trip after it. The relay sees the
    /// same messages and bytes as before, only sooner; a circuit given up or closed before its
    /// answer ends this dial (`drop_early_dial`).
    fn early_circuit(&mut self, link: LinkId, circuit_id: u32) {
        let Some(&(key, expect)) = self.my_circuits.get(&circuit_id) else { return };
        if self.circuit_dialing.contains(&key) || self.peers.get(&key).is_some_and(|p| p.race.linked()) {
            return;
        }
        self.circuit_dialing.insert(key);
        let h = self.circuit_end(link, circuit_id, Some((key, expect)));
        self.early_dials.insert(key, (circuit_id, link, h));
    }

    /// Initiator: ends the dial of a circuit whose stream went with its `RelayOpen`; the circuit's
    /// anchor link, if there was such a dial.
    fn drop_early_dial(&mut self, circuit_id: u32) -> Option<LinkId> {
        let key = self.early_dials.iter().find(|(_, (c, _, _))| *c == circuit_id).map(|(k, _)| *k)?;
        let (_, link, h) = self.early_dials.remove(&key)?;
        h.abort();
        self.circuit_dialing.remove(&key);
        Some(link)
    }

    /// Relay: drops a held stream of `circuit_id` that came on `link`.
    fn drop_early_stream(&mut self, circuit_id: u32, link: LinkId) {
        if self.early_streams.get(&circuit_id).is_some_and(|e| e.link == link) {
            self.early_streams.remove(&circuit_id);
        }
    }

    /// Relay: an extra stream on a link; its header names the circuit.
    fn on_stream(&mut self, link: LinkId, send: quinn::SendStream, mut recv: quinn::RecvStream) {
        if self.relay.is_none() {
            return;
        }
        let _ = self.events.send(NetEvent::CircuitStage("stream arrived"));
        let itx = self.itx.clone();
        tokio::spawn(async move {
            let mut hdr = [0u8; 8];
            if tokio::time::timeout(Duration::from_secs(10), recv.read_exact(&mut hdr)).await.ok().and_then(|r| r.ok()).is_none() || &hdr[..4] != CIRCUIT_MAGIC {
                return;
            }
            let cid = u32::from_be_bytes([hdr[4], hdr[5], hdr[6], hdr[7]]);
            let _ = itx.send(Internal::CircuitStream(cid, link, send, recv));
        });
    }

    /// Relay: when both ends' streams are in, they are joined; bytes are counted against
    /// `RELAY_DAILY_CAP` (§4.6), after which the circuit is closed (`RelayClose{Cap}`).
    fn on_circuit_stream(&mut self, cid: u32, link: LinkId, send: quinn::SendStream, recv: quinn::RecvStream) {
        let Some(c) = self.circuits.get_mut(&cid) else {
            // its RelayOpen may still be on the way (§15.15): held a while, a few per link
            let now = now_ms();
            self.early_streams.retain(|_, e| e.until_ms > now);
            if !self.early_streams.contains_key(&cid) && self.early_streams.values().filter(|e| e.link == link).count() < EARLY_STREAMS_PER_LINK {
                let _ = self.events.send(NetEvent::CircuitStage("stream before its open"));
                self.early_streams.insert(cid, EarlyStream { link, stream: (send, recv), until_ms: now + EARLY_STREAM_HOLD.as_millis() as u64 });
            }
            return;
        };
        if link == c.a {
            c.a_stream = Some((send, recv));
        } else if link == c.b {
            c.b_stream = Some((send, recv));
        } else {
            return;
        }
        if c.a_stream.is_none() || c.b_stream.is_none() {
            return;
        }
        let (Some((mut a_send, mut a_recv)), Some((mut b_send, mut b_recv))) = (c.a_stream.take(), c.b_stream.take()) else { return };
        c.join_by_ms = None;
        let (itx, serial) = (self.itx.clone(), c.serial);
        let _ = self.events.send(NetEvent::CircuitJoined);
        let bytes = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let cap = hp_wire::consts::RELAY_DAILY_CAP;
        let ev = self.events.clone();
        let (b1, b2) = (bytes.clone(), bytes.clone());
        tokio::spawn(async move {
            let ab = async move {
                let mut buf = vec![0u8; 16 * 1024];
                while let Ok(Some(n)) = a_recv.read(&mut buf).await {
                    if b1.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed) + n as u64 > cap || b_send.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
                let _ = b_send.finish();
            };
            let ba = async move {
                let mut buf = vec![0u8; 16 * 1024];
                while let Ok(Some(n)) = b_recv.read(&mut buf).await {
                    if b2.fetch_add(n as u64, std::sync::atomic::Ordering::Relaxed) + n as u64 > cap || a_send.write_all(&buf[..n]).await.is_err() {
                        break;
                    }
                }
                let _ = a_send.finish();
            };
            tokio::join!(ab, ba);
            let _ = itx.send(Internal::CircuitOver(cid, serial));
            let _ = ev.send(NetEvent::CircuitEnded { bytes: bytes.load(std::sync::atomic::Ordering::Relaxed) });
        });
    }

    // ------------------------------------------------------------------ tag delivery (§6.1)

    /// Whether `a` is one of this device's own public addresses: its reflexive address, or its
    /// public IP with the mapped port (what it announces when it has a mapping). Without the
    /// second, a node with a port mapping found its own invite-knock announcement and kept
    /// dialing itself (friend test, owner side: 15 failed "Invite" dials).
    fn is_self(&self, a: SocketAddrV4) -> bool {
        match self.reflexive {
            Some(r) => a == r || (a.ip() == r.ip() && Some(a.port()) == self.mapped),
            None => false,
        }
    }

    /// Client: registers its tags with every anchor.
    fn register_all(&mut self) {
        let links: Vec<LinkId> = self.anchors.iter().map(|a| a.link).collect();
        for l in links {
            self.register(l);
        }
    }

    /// A client always anchors; a relay only for its reusable invites and its manifest object
    /// (M5a §6.3), which it must not serve from its own (public) address (§6.2, address privacy).
    fn wants_anchors(&self) -> bool {
        self.relay.is_none() || self.invite_cache.iter().any(|(_, _, r)| *r) || self.objects.any()
    }

    fn register(&mut self, link: LinkId) {
        // a relay registers only its reusable invites' tags
        let tags: Vec<[u8; 8]> = if self.relay.is_some() { self.invite_cache.iter().filter(|(_, _, r)| *r).map(|(t, _, _)| *t).collect() } else { self.my_tags.clone() };
        if let Some(a) = self.anchors.iter_mut().find(|a| a.link == link) {
            a.full = false;
        }
        // no more than an anchor takes from one client: the own tags come first (`listen_tags`)
        let most = hp_wire::consts::ANCHOR_CLIENT_TAGS_MAX as usize - usize::from(self.backup.is_some());
        self.register_kept(link, true, |x| {
            for chunk in tags[..tags.len().min(most)].chunks(hp_wire::consts::REGISTER_MAX as usize) {
                let reserved = |t: &[u8; 8]| x.invite_cache.iter().any(|(u, _, _)| u == t);
                // whoever has the link knows an invite's tag; a relay registers no others
                let held = |t: &[u8; 8]| x.relay.is_some() || x.held_tags.contains(t);
                let flags = |t: &[u8; 8]| if reserved(t) { REG_RESERVED_INVITE_TAG } else { 0 } | if held(t) { REG_HELD } else { 0 };
                let items = chunk.iter().map(|t| RegisterItem { tag: *t, hold_until_min: 0, flags: flags(t) }).collect();
                x.send_net(link, NetMsg::Register(items));
            }
        });
    }

    /// Anchor: announces `IH_tag` for tags with a linked client and `IH_held` for those with another
    /// (every `RELAY_ANNOUNCE` and after a registration); drops expired holds.
    /// Client: goes back to its anchors of before, and asks for the holders (`IH_held`) of the tags
    /// that only its contacts know, every `COLLECT_EVERY`.
    fn tick_tags(&mut self, now: u64) {
        // client: once more at an anchor that refused some of its tags
        let anchors: Vec<LinkId> = self.anchors.iter().map(|a| a.link).collect();
        self.register_again.retain(|l, _| anchors.contains(l));
        self.tags_refused.retain(|(l, t)| anchors.contains(l) && (self.my_tags.contains(t) || self.invite_cache.iter().any(|(x, _, _)| x == t)));
        for l in anchors {
            if let Some((due, _, post)) = self.register_again.get_mut(&l)
                && *due != 0
                && *due <= now
            {
                *due = 0;
                let post = std::mem::take(post);
                self.register(l);
                if post {
                    self.post_backup(l);
                    self.post_own_object(l);
                }
            }
        }
        // inviter: the single-use bundles' DHT items, republished while online (§6.2)
        if !self.invite_dht.is_empty() && (self.invite_dht_ms == 0 || now >= self.invite_dht_ms + PRESENCE_REPUBLISH.as_millis() as u64) {
            self.invite_dht_ms = now;
            let items = self.invite_dht.clone();
            let dht = self.dht.clone();
            tokio::spawn(async move {
                for it in items {
                    let _ = dht.put_mutable(it).await;
                }
            });
        }
        if self.relay.is_some() {
            let mut expired = false;
            let cached_before = self.cached.len();
            self.served.retain(|_, c| {
                expired |= c.retain(|x| x.until > now);
                !c.0.is_empty()
            });
            self.cached.retain(|_, (_, until, _)| *until > now);
            if expired {
                self.served_changed = true;
                self.tell_served();
            }
            if self.cached.len() != cached_before {
                self.reserved_changed();
            }
            // a round waits for the one before
            let all = now >= self.served_announced_ms + RELAY_ANNOUNCE.as_millis() as u64 && !self.announcer.round_runs();
            if self.served.is_empty() && self.kept.is_empty() {
                self.announced.clear();
                self.announcer.keep(|_| false);
            } else if std::mem::take(&mut self.served_changed) || all {
                let linked: HashSet<NodeId> = self.netlinks.values().map(|n| n.peer).collect();
                // both, if some of a tag's clients are linked and some are not: a sender finds the
                // anchor by the first, and a client that comes back finds what is held by the other
                let now_served: BTreeMap<[u8; 20], NodeId> = self
                    .served
                    .iter()
                    .flat_map(|(t, c)| {
                        let here = c.0.iter().find(|x| !x.held && linked.contains(&x.key)).map(|x| (tagdir::tag_infohash(t), x.key));
                        let away = c.0.iter().find(|x| x.held || !linked.contains(&x.key)).map(|x| (tagdir::held_infohash(t), x.key));
                        here.into_iter().chain(away)
                    })
                    // M5a §6.3: the owners' backups held here
                    .chain(self.kept.infohashes().map(|ih| (ih, self.node_key)))
                    .collect();
                // between two rounds only what is new: a client that registers would otherwise have
                // every tag of the anchor announced again
                self.announcer.keep(|ih| now_served.contains_key(ih));
                self.announcer.add(now_served.iter().filter(|(ih, _)| !self.announced.contains(*ih)).map(|(ih, client)| (*ih, *client)));
                if all {
                    self.served_announced_ms = now;
                    self.announcer.round(now_served.keys().copied());
                }
                self.announced = now_served.into_keys().collect();
            }
            self.announcer.run(&self.dht, self.mapped);
        }
        self.visit_past(now);
        self.tick_taking(now);
        self.tick_there(now);
        if !self.asked_tags.is_empty() && now >= self.collected_ms + COLLECT_EVERY.as_millis() as u64 {
            self.collected_ms = now;
            let tags: Vec<[u8; 8]> = self.asked_tags.iter().take(COLLECT_BATCH).copied().collect();
            self.look_up(For::Collect, &tags, &tags);
        }
    }

    /// Looks up the anchors (`IH_tag`) and holders (`IH_held`) of `due`, as places get free ([`lookups`]);
    /// for this device's own tags the holders alone. Whoever is found is dialed at once. `tags` are all that
    /// are sought for this purpose now.
    fn look_up(&mut self, what: For, tags: &[[u8; 8]], due: &[[u8; 8]]) {
        self.lookups.only(what, tags);
        let state = match what {
            For::Join => Some(&self.fetch_sought),
            For::Backup => Some(&self.recovery_sought),
            For::Seek => Some(&self.sought),
            For::Collect | For::Relays | For::Taken => None,
        };
        for t in due {
            let again = state.and_then(|s| s.get(t)).is_some_and(|(_, gap)| *gap > SEEK_FIRST_RETRY.as_millis() as u64);
            if what != For::Collect {
                self.lookups.add(what, *t, tagdir::tag_infohash(t), again);
            }
            self.lookups.add(what, *t, tagdir::held_infohash(t), again);
        }
        self.start_lookups();
    }

    fn start_lookups(&mut self) {
        let mut linked = None;
        while let Some(l) = self.lookups.next() {
            let linked = linked.get_or_insert_with(|| Arc::new(self.linked_addrs())).clone();
            let (dht, itx, found) = (self.dht.clone(), self.itx.clone(), self.itx.clone());
            tokio::spawn(async move {
                // the relays are chosen among all that are announced, and an anchor picks by what it knows
                // (`taking::Taking`): neither takes the few that `lookup_few` would leave
                if matches!(l.0, For::Relays | For::Taken) {
                    let each = dht.get_peers_each(l.1, move |v| {
                        let _ = found.send(if l.0 == For::Relays { Internal::Relays(v) } else { Internal::Taken(l, v) });
                    });
                    let _ = tokio::time::timeout(LOOKUP_MAX, each).await;
                    let _ = itx.send(Internal::LookedUp(l));
                    return;
                }
                // one that never ends must not keep its place
                let end = lookup_few(&dht, l.1, linked, Some(LOOKUP_MAX), |_| (), move |v| {
                    let _ = found.send(Internal::TagPeers(v, false));
                })
                .await;
                if !end.is_empty() {
                    let _ = itx.send(Internal::TagPeers(end, true));
                }
                let _ = itx.send(Internal::LookedUp(l));
            });
        }
    }

    fn looked_up(&mut self, l: &lookups::Lookup) {
        self.lookups.done(l);
        if l.0 == For::Taken {
            self.taken_ended(l);
        }
        self.start_lookups();
        if l.0 == For::Relays && !self.lookups.any(For::Relays) {
            // nothing new after an early choice: nothing to choose from
            if !std::mem::take(&mut self.relays_early) || !self.relays_found.0.is_empty() {
                self.choose_relays();
            }
        }
    }

    /// Joiner: asks the own anchors for the wanted bundles, and looks up the inviter's anchors
    /// (`IH_tag`/`IH_held` of the invite tag); every link that comes up is asked too.
    fn fetch(&mut self, tags: Vec<[u8; 8]>) {
        self.fetching = tags.clone();
        let due = due_tags(&mut self.fetch_sought, &tags, now_ms());
        self.look_up(For::Join, &tags, &due);
        if due.is_empty() {
            return;
        }
        let links: Vec<LinkId> = self.netlinks.keys().copied().collect();
        for l in links {
            for t in &due {
                self.send_net(l, NetMsg::FetchBundle { invite_tag: *t });
            }
        }
    }

    /// §6.6, a restored device (review fix 5): asks its anchors and the relays it is linked to for
    /// the recovery tags due, and looks up their holders (`IH_tag`/`IH_held`; a holder found is a
    /// relay, asked once its hello checks out). Never on other links, and none of `first` on `busy`.
    fn fetch_recovery(&mut self, tags: Vec<[u8; 8]>, first: &[[u8; 8]], busy: &[LinkId]) {
        self.recovery = tags.clone();
        if tags.is_empty() {
            self.pieces_asked.clear();
        }
        let due = due_tags(&mut self.recovery_sought, &tags, now_ms());
        self.look_up(For::Backup, &tags, &due);
        if due.is_empty() {
            return;
        }
        let mut links: Vec<LinkId> = self.anchors.iter().map(|a| a.link).collect();
        links.extend(self.relay_peers.iter().copied());
        links.sort_unstable();
        links.dedup();
        for l in links {
            for t in due.iter().filter(|t| !(busy.contains(&l) && first.contains(t))) {
                self.send_net(l, NetMsg::FetchBundle { invite_tag: *t });
            }
        }
    }

    /// Sends a message to every anchor.
    /// §6.6: parks the backup at the anchor on `link`: a `Register` asking the long hold, then
    /// the sealed bytes.
    fn post_backup(&mut self, link: LinkId) {
        let Some((t, b)) = self.backup.clone() else { return };
        let hold = (now_ms() + hp_wire::consts::RECOVERY_BACKUP_HOLD.as_millis() as u64) / 60_000;
        let item = RegisterItem { tag: t, hold_until_min: hold as u32, flags: REG_RESERVED_INVITE_TAG | REG_INVITE_BUNDLE_FOLLOWS };
        self.send_net(link, NetMsg::Register(vec![item]));
        self.send_net(link, NetMsg::CacheBundle { invite_tag: t, bundle: b });
    }

    /// Anchor (M5a, §6.1): whether `peer` may have `tag`: a client has at most
    /// `ANCHOR_CLIENT_TAGS_MAX`, and all served tags with this device's own at most `LISTEN_TAGS_MAX`,
    /// or its interest filter would be too full to count.
    fn has_room(&self, peer: &NodeId, tag: &[u8; 8]) -> bool {
        has_room(&self.served, self.my_tags.len(), peer, tag)
    }

    /// Anchor: this device listens for more tags of its own now, so some of the served ones may have to
    /// go: those whose clients left first, and of these the ones whose hold ends first. A client that
    /// is linked is told, and looks for another anchor.
    fn trim_served(&mut self) {
        let over = (self.my_tags.len() + self.served.len()).saturating_sub(hp_wire::consts::LISTEN_TAGS_MAX as usize);
        if over == 0 || self.served.is_empty() {
            return;
        }
        let links: HashMap<NodeId, LinkId> = self.netlinks.iter().map(|(l, n)| (n.peer, *l)).collect();
        let mut v: Vec<(bool, u64, [u8; 8])> = self.served.iter().map(|(t, c)| (c.0.iter().any(|x| links.contains_key(&x.key)), c.0.iter().map(|x| x.until).max().unwrap_or(0), *t)).collect();
        v.sort_unstable();
        for (_, _, tag) in v.into_iter().take(over) {
            for c in self.served.remove(&tag).unwrap_or_default().0 {
                if let Some(l) = links.get(&c.key) {
                    self.send_net(*l, NetMsg::Registered(vec![RegisteredItem { tag, status: RegStatus::QuotaFull, hold_until_min: 0 }]));
                }
            }
            if self.cached.remove(&tag).is_some() {
                self.reserved_changed();
            }
        }
        self.tell_served();
    }

    /// Anchor: the cached invites changed; their tags are the router's reserved tags (§6.3).
    fn reserved_changed(&self) {
        let _ = self.events.send(NetEvent::ReservedTags(Tags(self.cached.keys().copied().collect())));
    }

    /// Anchor: tells the router the served tags, if they are not the ones it has. It sends its new
    /// interest on every link then.
    fn tell_served(&mut self) {
        let served = self.served_tags();
        let now: std::collections::BTreeSet<([u8; 8], u64)> = served.0.iter().copied().collect();
        if now != self.served_told {
            self.served_told = now;
            let _ = self.events.send(NetEvent::ServedTags(served));
        }
    }

    /// Anchor: the served tags with the key of each of their clients (M4 §6.1).
    fn served_tags(&self) -> Served {
        Served(
            self.served
                .iter()
                .flat_map(|(t, c)| c.0.iter().map(|x| (*t, x.key)))
                .map(|(t, k)| {
                    let mut c = [0u8; 8];
                    c.copy_from_slice(&k[..8]);
                    (t, u64::from_be_bytes(c))
                })
                .collect(),
        )
    }

    fn tell_anchors(&mut self, m: impl Fn() -> NetMsg) {
        let links: Vec<LinkId> = self.anchors.iter().map(|a| a.link).collect();
        for l in links {
            self.send_net(l, m());
        }
    }

    /// Dials anchors or holders found for tags (any key: the router decides what to hand over),
    /// skipping this device and addresses already linked. `found`: a lookup named them, within
    /// `holder_budget`, and whether that is its end; `None`: this device's own memory.
    fn dial_holders(&mut self, v: Vec<SocketAddrV4>, found: Option<bool>) {
        let now = now_ms();
        let linked: Vec<SocketAddr> = self.remote_of.iter().filter(|(k, _)| self.netlinks.values().any(|n| n.peer == **k)).map(|(_, a)| *a).collect();
        // nor addresses already being dialed as a relay or anchor: a second connection to the same
        // peer at start-up is a duplicate, and what was sent on the one closed was lost (§15.15)
        let busy: Vec<SocketAddrV4> = self.anchors.iter().map(|a| a.addr).chain(self.anchor_pending.values().map(|(a, _)| *a)).chain(self.relay_dialing.keys().copied()).chain(self.holder_dialing.keys().copied()).collect();
        for a in v {
            if self.is_self(a) || linked.contains(&SocketAddr::V4(a)) || busy.contains(&a) {
                continue;
            }
            if found.is_some_and(|sure| !self.holder_budget.take(*a.ip(), sure, now)) {
                continue;
            }
            self.holder_dialing.insert(a, false);
            let quic = self.quic.clone();
            let links = self.links.clone();
            let itx = self.itx.clone();
            let own = self.node_key;
            tokio::spawn(async move {
                if let Ok(Ok(l)) = tokio::time::timeout(Duration::from_secs(10), quic.connect(SocketAddr::V4(a))).await {
                    let _ = itx.send(Internal::Remote(*l.peer(), l.remote()));
                    let _ = itx.send(Internal::HolderDialDone(a, Some(*l.peer())));
                    links.attach(l, LinkKind::Internet, own);
                } else {
                    let _ = itx.send(Internal::HolderDialDone(a, None));
                }
            });
        }
    }

    fn set_contacts(&mut self, v: Vec<ContactDevice>) {
        let keys: std::collections::BTreeSet<([u8; 32], [u8; 16])> = v.iter().map(|d| (d.account, d.device_id)).collect();
        self.peers.retain(|k, _| keys.contains(k));
        self.links.keep_names(keys.into_iter().collect());
        let mut added = false;
        let mut new = Vec::new();
        for d in v {
            let k = (d.account, d.device_id);
            if let std::collections::btree_map::Entry::Vacant(e) = self.peers.entry(k) {
                // §15.31: the node key of the device's last known endpoint (tier 1, newest first),
                // authenticated on the link it was recorded from; a lookup replaces a stale one
                let node_key = self.cfg.last_endpoints.iter().find(|x| x.account == k.0 && x.device_id == k.1).map(|x| x.node_key);
                if let Some(node) = node_key {
                    self.links.name_node(k, node);
                }
                e.insert(Peer { dev: d, race: Race::new(), node_key, next_lookup_ms: 0, misses: 0, anchors: Vec::new(), rekey_ms: 0, retried: false });
                added = true;
                new.push(k);
            }
        }
        // §15.34: a link whose binding the engine verified in this device's session (before it
        // became a contact device here) makes it linked now
        for k in new.clone() {
            let links: Vec<LinkId> = self.bound_links.iter().filter(|(_, v)| **v == k).map(|(l, _)| *l).collect();
            for l in links {
                self.link_bound(k, l);
            }
        }
        // §15.31: tier 1 may have linked to the device before its contact entry arrived; that
        // link (it proved the stored key) makes the device linked now, not after a lookup
        for k in new {
            let Some(nk) = self.peers.get(&k).and_then(|p| p.node_key) else { continue };
            if let Some(id) = self.netlinks.iter().find(|(_, n)| n.peer == nk).map(|(l, _)| *l) {
                self.by_link.insert(id, k);
                if let Some(p) = self.peers.get_mut(&k) {
                    p.race.mark_linked();
                    p.misses = 0;
                }
                let _ = self.events.send(NetEvent::ContactPath { account: k.0, device_id: k.1, relayed: self.relayed_links.contains(&id) });
                let _ = self.events.send(NetEvent::ContactLinked);
                self.report_endpoint(k, id, nk);
            }
        }
        // a new contact device is looked up at once, not at the next tick: after a start the
        // contacts arrive just after the first tick, which cost up to 500 ms of every re-link
        // (M4 latency pass, stand-in 2026-12-03; provisional for orch)
        if added {
            self.tick_peers(now_ms());
        }
    }

    fn tick(&mut self) {
        let now = now_ms();
        self.early_streams.retain(|_, e| e.until_ms > now);
        self.tick_circuits(now);
        self.tick_passing(now);
        self.tick_anchors(now);
        self.tick_tags(now);
        self.tick_object(now);
        // the knock and invite-knock polls: KNOCK_POLL_FAST or KNOCK_POLL
        let every = if self.poll_fast { KNOCK_POLL_FAST } else { KNOCK_POLL }.as_millis() as u64;
        if now >= self.last_poll_ms + every {
            self.last_poll_ms = now;
            self.poll_knocks();
            self.poll_invites();
        }
        // presence: republish period, epoch start, or a new mapped port
        let epoch = presence::epoch_of(now / 1000);
        let mapped = self.mapped;
        let anchors: Vec<(SocketAddrV4, NodeId)> = self.anchors.iter().map(|a| (a.addr, a.relay_node_key)).collect();
        if let (Some(own), Some(refl)) = (&self.own, self.reflexive)
            && (self.published_ms == 0 || now >= self.published_ms + PRESENCE_REPUBLISH.as_millis() as u64 || epoch != self.published_epoch || mapped != self.published_mapped || anchors != self.published_anchors)
        {
            self.published_ms = now;
            self.published_epoch = epoch;
            self.published_mapped = mapped;
            self.published_anchors = anchors.clone();
            let anchors = anchors.iter().map(|(a, k)| Anchor { endpoint: Endpoint::ipv4(a.ip().octets(), a.port()), node_key: *k }).collect();
            let ipv6 = self.v6_addrs.iter().take(usize::from(hp_wire::consts::PRESENCE_MAX_IPV6)).map(|a| Endpoint { addr: a.ip().octets(), port: a.port() }).collect();
            let plain = PresencePlain { timestamp: now / 1000, nat_class: NatClass::Unknown, ipv4: Some((refl.ip().octets(), refl.port())), mapped_port: mapped, ipv6, node_key: self.node_key, anchors, onion: None };
            // sealed and signed here; only the DHT put runs in the task
            let dsk = HybridSigningKey::from_seed(SecretBytes::from_array(*own.dsk_seed.expose_secret()));
            let mut rng = hp_link::rng::OsRng;
            let Ok(value) = presence::seal(&plain, &own.addr_key, epoch, &mut rng) else { return };
            let item = presence::signed_item(&dsk, &own.addr_key, &own.device_id, epoch, plain.timestamp as i64, &value);
            let dht = self.dht.clone();
            let ev = self.events.clone();
            let itx = self.itx.clone();
            tokio::spawn(async move {
                let t = now_ms();
                let r = dht.put_mutable(item).await;
                let _ = ev.send(NetEvent::Published { ok: r.is_ok(), ms: now_ms().saturating_sub(t) });
                let _ = itx.send(Internal::Published);
            });
        }
        self.tick_peers(now);
        let _ = PRESENCE_EPOCH;
    }

    /// Lookups for unlinked contacts that are due, and the races' timers.
    fn tick_peers(&mut self, now: u64) {
        let keys: Vec<([u8; 32], [u8; 16])> = self.peers.keys().copied().collect();
        for k in keys {
            let Some(p) = self.peers.get_mut(&k) else { continue };
            let out = p.race.step(race::Input::Tick, now);
            if self.started && !p.race.linked() && now >= p.next_lookup_ms {
                p.next_lookup_ms = now + LEG_REPROBE.as_millis() as u64;
                let dht = self.dht.clone();
                let a = p.dev.a;
                let addr_key = SecretBytes::from_array(*p.dev.addr_key.expose_secret());
                let dev = p.dev.device_id;
                let itx = self.itx.clone();
                let ev = self.events.clone();
                tokio::spawn(async move {
                    let t = now_ms();
                    let e = presence::epoch_of(now_ms() / 1000);
                    let (x, y) = tokio::join!(presence::lookup(&dht, &a, &addr_key, &dev, e), presence::lookup(&dht, &a, &addr_key, &dev, e.saturating_sub(1)));
                    // the newer record wins
                    let found = match (x, y) {
                        (Some(a), Some(b)) => Some(if a.timestamp >= b.timestamp { a } else { b }),
                        (a, b) => a.or(b),
                    };
                    let _ = ev.send(NetEvent::Looked { found: found.is_some(), ms: now_ms().saturating_sub(t) });
                    let _ = itx.send(Internal::Looked { key: k, found });
                });
            }
            self.dial_all(k, out);
        }
    }

    fn dial_all(&mut self, key: ([u8; 32], [u8; 16]), out: Vec<race::Output>) {
        if self.peers.get(&key).and_then(|p| p.node_key).is_none() {
            return;
        }
        // Both sides dial at once (M4 latency pass, owner-approved design, stand-in 2026-12-03;
        // provisional for orch). The internet race no longer applies the M3 LAN dial rule's
        // LINK_DIAL_BACKOFF to the higher instance: who waited was random per restart (a restart
        // makes a new node key) and cost 3 s. Simultaneous dials are settled by the link
        // manager's crossing hold before `Up`, so each end still sees one link. A device whose
        // link to the contact still looks up does not race at all; it only punches (knock,
        // forwarded punch request), so after a restart the restarted side is the one that dials.
        for race::Output::Dial { addr, tier } in out {
            self.dial_now(key, addr, tier);
        }
    }

    /// The initiator side of the knock (§4.4): announce on the target's knock infohash (the
    /// current slot, and the next in its last minute), then start a QUIC connection to `addr`
    /// every 500 ms for 35 s; the first that reaches `expect` is attached, the rest are dropped.
    fn knock_dial(&mut self, key: ([u8; 32], [u8; 16]), addr: SocketAddr, expect: NodeId) {
        let Some(p) = self.peers.get(&key) else { return };
        let unix_s = now_ms() / 1000;
        let ihs: Vec<[u8; 20]> = knock::announce_slots(unix_s).iter().map(|s| knock::infohash(&p.dev.addr_key, &p.dev.device_id, *s)).collect();
        let dht = self.dht.clone();
        tokio::spawn(async move {
            for ih in ihs {
                let _ = dht.announce(ih, None).await;
            }
        });
        self.knock_connect(addr, Some(expect), Some(key));
        self.reach_by_anchor(key, expect);
    }

    /// Asks the contact's anchor to have it punch this device, and for a circuit after [`RELAY_GRACE`].
    fn reach_by_anchor(&mut self, key: ([u8; 32], [u8; 16]), expect: NodeId) {
        self.punch_via_anchor(key, expect);
        // tier 5 if tiers 3/4 have not linked within RELAY_GRACE (§4.1 as changed by §15.13), at
        // once for a contact whose last link was relayed (§15.15: the tier-5 hint; tiers 3/4 still
        // race, and a direct link that comes up replaces the relayed one in `hp-link`)
        let grace = if self.relay_first.contains(&key) { Duration::ZERO } else { RELAY_GRACE };
        let itx = self.itx.clone();
        tokio::spawn(async move {
            tokio::time::sleep(grace).await;
            let _ = itx.send(Internal::RelayDue(key.0, key.1));
        });
    }

    /// Tier 3 (§4.5): a sealed punch request to the contact's first anchor, so the contact punches
    /// toward this device at once (instead of at its next knock poll). The anchor link is reused
    /// or dialed (expecting the anchor's `node_key` from presence).
    fn punch_via_anchor(&mut self, key: ([u8; 32], [u8; 16]), target: NodeId) {
        let Some(p) = self.peers.get(&key) else { return };
        let Some(a) = p.anchors.first().copied() else { return };
        let now = now_ms();
        let mut cands = Vec::new();
        if let Some(r) = self.reflexive {
            cands.push(r);
            if let Some(m) = self.mapped.filter(|m| *m != r.port()) {
                cands.push(SocketAddrV4::new(*r.ip(), m));
            }
        }
        let mut nonce = [0u8; 16];
        rand_core::Rng::fill_bytes(&mut hp_link::rng::OsRng, &mut nonce);
        let plain = PunchPlain { candidates: cands, node_key: self.node_key, nonce, timestamp: now / 1000 };
        let mut rng = hp_link::rng::OsRng;
        let Some(sealed) = punch::seal(&plain, &p.dev.addr_key, presence::epoch_of(now / 1000), &mut rng) else { return };
        let msg = NetMsg::PunchRequest { target, sealed: Box::new(sealed) };
        let _ = self.events.send(NetEvent::PunchRequested);
        self.send_to_anchor(a, msg);
    }

    /// M4 §15.28 (lever 1), joiner: an invite punch for each single-use join on `link`, at most
    /// `INVITE_PUNCH_PER_LINK` per link and invite, `INVITE_PUNCH_GAP_MS` apart. Its candidates are
    /// those of a knock: the reflexive address, and the mapped port on its IP if any.
    fn send_invite_punches(&mut self, link: LinkId) {
        if self.ip.joins.is_empty() {
            return;
        }
        let now = now_ms();
        let mut cands = Vec::new();
        if let Some(r) = self.reflexive {
            cands.push(r);
            if let Some(m) = self.mapped.filter(|m| *m != r.port()) {
                cands.push(SocketAddrV4::new(*r.ip(), m));
            }
        }
        let mut out = Vec::new();
        for (tag, key) in &self.ip.joins {
            let e = self.ip.sent.entry((link, *tag)).or_insert((0, 0));
            if e.0 >= INVITE_PUNCH_PER_LINK || (e.0 > 0 && now < e.1 + INVITE_PUNCH_GAP_MS) {
                continue;
            }
            let mut nonce = [0u8; 16];
            rand_core::Rng::fill_bytes(&mut hp_link::rng::OsRng, &mut nonce);
            let plain = PunchPlain { candidates: cands.clone(), node_key: self.node_key, nonce, timestamp: now / 1000 };
            let Some(sealed) = punch::seal_invite(&plain, key, &mut hp_link::rng::OsRng) else { continue };
            *e = (e.0 + 1, now);
            out.push(NetMsg::InvitePunch { invite_tag: *tag, sealed: Box::new(sealed) });
        }
        for m in out {
            let _ = self.events.send(NetEvent::InvitePunchSent);
            self.send_net(link, m);
        }
    }

    /// M4 §15.28 (lever 1), anchor: forwards an invite punch to the client that cached this
    /// invite tag (a reserved tag served here, its hold not expired), if it is linked here, as a
    /// `PunchForward` with the sender's address as seen here. Otherwise, or over a rate limit
    /// (per link first, then per tag), it is dropped without an answer: a prober learns no more
    /// than `FetchBundle` tells it.
    fn forward_invite_punch(&mut self, link: LinkId, peer: NodeId, invite_tag: [u8; 8], sealed: Box<[u8; hp_wire::consts::PUNCH_SEALED_LEN]>) {
        if self.relay.is_none() {
            return;
        }
        let now = now_ms();
        let Some(SocketAddr::V4(observed)) = self.remote_of.get(&peer).copied() else { return };
        let owner = self.cached.get(&invite_tag).filter(|(_, until, _)| *until > now).map(|(k, _, _)| *k);
        let to = owner.filter(|k| *k != peer).and_then(|k| self.netlinks.iter().find(|(_, n)| n.peer == k).map(|(l, _)| *l));
        let ok = to.is_some()
            && take_token(self.ip.per_link.entry(link).or_insert((INVITE_PUNCH_LINK_BURST, now)), INVITE_PUNCH_LINK_BURST, INVITE_PUNCH_LINK_EVERY_MS, now)
            && take_token(self.ip.per_tag.entry(invite_tag).or_insert((INVITE_PUNCH_TAG_BURST, now)), INVITE_PUNCH_TAG_BURST, INVITE_PUNCH_TAG_EVERY_MS, now);
        if self.ip.per_tag.len() > 1024 {
            self.ip.per_tag.retain(|_, (_, last)| now.saturating_sub(*last) < 10_000);
        }
        let _ = self.events.send(NetEvent::InvitePunchForwarded { ok });
        if let (true, Some(to)) = (ok, to) {
            self.send_net(to, NetMsg::PunchForward { observed: Endpoint::ipv4(observed.ip().octets(), observed.port()), sealed });
        }
    }

    /// M4 §15.28 (lever 1), inviter: a `PunchForward` from an anchor that did not open under the
    /// address key; acted on as an address found on the invite knock (punches, and a dial
    /// expecting the joiner's `node_key`) if `invite_punch_targets` accepts it.
    fn on_invite_punch(&mut self, observed: &Endpoint, sealed: &[u8; hp_wire::consts::PUNCH_SEALED_LEN], now_s: u64) {
        let now = now_ms();
        let Some((mut to, joiner)) = invite_punch_targets(&self.ip.own, &mut self.ip.nonces, observed, sealed, now_s, now) else { return };
        to.retain(|a| !self.is_self(*a));
        let _ = self.events.send(NetEvent::InvitePunched { targets: to.len() });
        // every valid resend punches again (cheap, and it extends the window), but the joiner's
        // resends share one dial loop per address
        self.punch_now(to.clone());
        for a in to {
            if needs_dial(&self.invite_dialed, &a, now) {
                self.invite_dialed.insert(a, now);
                self.knock_connect(SocketAddr::V4(a), Some(joiner), None);
            }
        }
    }

    /// Sends `msg` to the anchor `a` (a contact's, from presence): on an existing link to its
    /// `node_key`, or after dialing it (expecting that key).
    fn send_to_anchor(&mut self, a: Anchor, msg: NetMsg) {
        if let Some(l) = self.netlinks.iter().find(|(_, n)| n.peer == a.node_key).map(|(l, _)| *l) {
            self.send_net(l, msg);
            return;
        }
        let first = !self.waiting.contains_key(&a.node_key);
        self.waiting.entry(a.node_key).or_default().push(msg);
        if !first {
            return;
        }
        let e = a.endpoint;
        if e.addr[..10] != [0; 10] || e.addr[10..12] != [0xff, 0xff] {
            return;
        }
        let v4 = SocketAddrV4::new(Ipv4Addr::new(e.addr[12], e.addr[13], e.addr[14], e.addr[15]), e.port);
        self.waiting_addr.insert(a.node_key, v4);
        // a dial to that relay is already under way (the anchor search, or a tag-holder dial):
        // the message waits for its link (flushed on LinkUp of the relay's node_key)
        if self.holder_dialing.contains_key(&v4) || self.relay_dialing.contains_key(&v4) {
            return;
        }
        self.relay_dialing.insert(v4, false);
        let addr = SocketAddr::V4(v4);
        let expect = a.node_key;
        let quic = self.quic.clone();
        let links = self.links.clone();
        let itx = self.itx.clone();
        let own = self.node_key;
        tokio::spawn(async move {
            let mut ok = false;
            if let Ok(Ok(l)) = tokio::time::timeout(Duration::from_secs(10), quic.connect(addr)).await
                && *l.peer() == expect
            {
                let _ = itx.send(Internal::RelayDialed(expect, v4));
                let _ = itx.send(Internal::Remote(*l.peer(), l.remote()));
                links.attach(l, LinkKind::Internet, own);
                ok = true;
            }
            let _ = itx.send(Internal::RelayDialDone(v4, ok));
        });
    }

    /// Starts a QUIC connection to `addr` every 500 ms for 35 s; the first that completes (and
    /// reaches `expect`, if given) is attached; the others are closed (M4 §15.16: the other
    /// end holds them until then, `hp-link` `DUP_HOLD`). `report`: the race to tell the outcome.
    fn knock_connect(&mut self, addr: SocketAddr, expect: Option<NodeId>, report: Option<([u8; 32], [u8; 16])>) {
        let own = self.node_key;
        let quic = self.quic.clone();
        let links = self.links.clone();
        let itx = self.itx.clone();
        let ev = self.events.clone();
        tokio::spawn(async move {
            let t = now_ms();
            let (rtx, mut rrx) = mpsc::unbounded_channel();
            let mut tries = Vec::new();
            let end = tokio::time::Instant::now() + KNOCK_DIAL;
            let mut every = tokio::time::interval(KNOCK_INITIAL_EVERY);
            let mut won = None;
            loop {
                tokio::select! {
                    _ = every.tick(), if tokio::time::Instant::now() < end => {
                        let quic = quic.clone();
                        let rtx = rtx.clone();
                        tries.push(tokio::spawn(async move {
                            if let Ok(Ok(l)) = tokio::time::timeout(KNOCK_DIAL, quic.connect(addr)).await {
                                let _ = rtx.send(l);
                            }
                        }));
                    }
                    Some(l) = rrx.recv() => {
                        if expect.is_none_or(|e| *l.peer() == e) {
                            won = Some(l);
                            break;
                        }
                        l.close(CloseReason::NameMismatch);
                        // §15.31 (e): the address answers with another key, so the contact
                        // restarted: stop dialing the old key and look up its new presence
                        if let Some(key) = report {
                            let _ = itx.send(Internal::KeyMismatch(key));
                            break;
                        }
                    }
                    _ = tokio::time::sleep_until(end + Duration::from_secs(1)) => break,
                }
            }
            let ok = won.is_some();
            if let Some(l) = won {
                let _ = itx.send(Internal::Remote(*l.peer(), l.remote()));
                links.attach(l, LinkKind::Internet, own);
            }
            let _ = ev.send(NetEvent::Dialed { tier: if report.is_some() { race::Tier::Knock } else { race::Tier::Invite }, ok, ms: now_ms().saturating_sub(t) });
            if let Some(key) = report {
                let _ = itx.send(Internal::DialDone { key, addr, ok });
            }
            for h in tries {
                h.abort();
            }
            // M4 §15.16 (stand-in 2026-12-04; provisional for orch): attempts that completed
            // beside the first are closed explicitly. The other end may have reported one of
            // them and held the one kept here; the close tells it which this side kept.
            while let Ok(l) = rrx.try_recv() {
                l.close(CloseReason::Duplicate);
            }
        });
    }

    /// §15.34: link `link`, whose binding the engine verified inside the session with contact device
    /// `k`, is that device's link: linked at once, with the link's node key (authenticated by the
    /// handshake). Nothing happens for a device that is not a contact device here, a link that is
    /// down, or a device already linked.
    fn link_bound(&mut self, k: ([u8; 32], [u8; 16]), link: LinkId) {
        let contacts: Vec<([u8; 32], [u8; 16])> = self.peers.keys().copied().collect();
        let Some(peer) = bound_target(&contacts, self.netlinks.get(&link).map(|n| n.peer), k) else { return };
        let Some(p) = self.peers.get_mut(&k) else { return };
        if p.race.linked() {
            return;
        }
        p.node_key = Some(peer);
        self.links.name_node(k, peer);
        p.race.mark_linked();
        p.misses = 0;
        self.by_link.insert(link, k);
        let _ = self.events.send(NetEvent::ContactPath { account: k.0, device_id: k.1, relayed: self.relayed_links.contains(&link) });
        let _ = self.events.send(NetEvent::ContactLinked);
        self.report_endpoint(k, link, peer);
    }

    /// §15.27 lever (d): reports a direct link to contact device `k` (not a relayed leg) with the
    /// address it was reached at, for the engine's last known endpoints (P3).
    fn report_endpoint(&self, k: ([u8; 32], [u8; 16]), id: LinkId, peer: NodeId) {
        if self.relayed_links.contains(&id) {
            return;
        }
        if let Some(addr) = self.remote_of.get(&peer).copied() {
            let _ = self.events.send(NetEvent::ContactEndpoint(ContactEndpoint { account: k.0, device_id: k.1, node_key: peer, addr }));
        }
    }

    /// §4.1 tier 1 (§15.27 lever (d)): at start, before any DHT step, each contact device's last
    /// known endpoints are dialed at once (one task per node key, its addresses in parallel,
    /// `LINK_CONNECT_TIMEOUT` each). A link is attached only if the peer proves the stored node key
    /// in the handshake, and only the first per key; every other connection is closed. The
    /// address alone is never trusted: whoever holds it now learns only that this device tried.
    fn dial_last_known(&self) {
        let mut by_key: BTreeMap<NodeId, Vec<SocketAddr>> = BTreeMap::new();
        for e in &self.cfg.last_endpoints {
            let v = by_key.entry(e.node_key).or_default();
            if !v.contains(&e.addr) {
                v.push(e.addr);
            }
        }
        for (expect, addrs) in by_key {
            let own = self.node_key;
            let (quic, quic6) = (self.quic.clone(), self.quic6.clone());
            let links = self.links.clone();
            let itx = self.itx.clone();
            let ev = self.events.clone();
            tokio::spawn(async move {
                let t = now_ms();
                let (rtx, mut rrx) = mpsc::unbounded_channel();
                for addr in addrs {
                    let q = match addr {
                        SocketAddr::V6(_) => quic6.clone(),
                        SocketAddr::V4(_) => Some(quic.clone()),
                    };
                    let Some(q) = q else { continue };
                    let rtx = rtx.clone();
                    tokio::spawn(async move {
                        if let Ok(Ok(l)) = tokio::time::timeout(hp_wire::consts::LINK_CONNECT_TIMEOUT, q.connect(addr)).await {
                            let _ = rtx.send(l);
                        }
                    });
                }
                drop(rtx);
                let mut won = false;
                while let Some(l) = rrx.recv().await {
                    if *l.peer() != expect {
                        l.close(CloseReason::NameMismatch);
                    } else if won {
                        l.close(CloseReason::Duplicate);
                    } else {
                        won = true;
                        let _ = itx.send(Internal::Remote(*l.peer(), l.remote()));
                        links.attach(l, LinkKind::Internet, own);
                        let _ = ev.send(NetEvent::Dialed { tier: race::Tier::LastKnown, ok: true, ms: now_ms().saturating_sub(t) });
                    }
                }
                if !won {
                    let _ = ev.send(NetEvent::Dialed { tier: race::Tier::LastKnown, ok: false, ms: now_ms().saturating_sub(t) });
                }
            });
        }
    }

    fn dial_now(&mut self, key: ([u8; 32], [u8; 16]), addr: SocketAddr, tier: race::Tier) {
        let Some(expect) = self.peers.get(&key).and_then(|p| p.node_key) else { return };
        if tier == race::Tier::Knock {
            self.knock_dial(key, addr, expect);
            return;
        }
        let own = self.node_key;
        // IPv6 candidates through the IPv6 endpoint (none: nothing to dial them from)
        let quic = match (addr, &self.quic6) {
            (SocketAddr::V6(_), Some(q6)) => q6.clone(),
            (SocketAddr::V6(_), None) => {
                let _ = self.itx.send(Internal::DialDone { key, addr, ok: false });
                return;
            }
            _ => self.quic.clone(),
        };
        let links = self.links.clone();
        let itx = self.itx.clone();
        let ev = self.events.clone();
        tokio::spawn(async move {
            let t = now_ms();
            let ok = match tokio::time::timeout(Duration::from_secs(10), quic.connect(addr)).await {
                Ok(Ok(l)) if *l.peer() == expect => {
                    let _ = itx.send(Internal::Remote(*l.peer(), l.remote()));
                    links.attach(l, LinkKind::Internet, own);
                    true
                }
                Ok(Ok(l)) => {
                    l.close(CloseReason::NameMismatch);
                    // §15.31 (e): the contact restarted; its new presence is looked up
                    let _ = itx.send(Internal::KeyMismatch(key));
                    false
                }
                _ => false,
            };
            let _ = ev.send(NetEvent::Dialed { tier, ok, ms: now_ms().saturating_sub(t) });
            let _ = itx.send(Internal::DialDone { key, addr, ok });
        });
    }

}

#[cfg(test)]
mod clients_tests {
    use super::{has_room, Client, Clients, Free, NodeId};
    use std::collections::{HashMap, HashSet};

    fn key(i: u8) -> NodeId {
        [i; 32]
    }

    /// M4 §6.1 (M5a): nobody can keep a client out of a tag. Everyone who is linked has a place, however
    /// many a contact brings; of those who left, 8 are remembered, the first to register goes first.
    #[test]
    fn a_linked_client_always_gets_a_place() {
        let mut c = Clients::default();
        let mut linked: HashSet<NodeId> = (1..=50).map(key).collect();
        for i in 1..=50 {
            assert_eq!(c.free(&key(i), false, false, &linked), Free::Beside);
            c.register(Client { key: key(i), since: 0, until: 1, reserved: false, held: false }, &linked);
        }
        assert_eq!(c.0.len(), 50);
        // 30 of them leave; the owner's device is one of 21 linked then
        linked.retain(|k| k[0] > 30);
        linked.insert(key(100));
        c.register(Client { key: key(100), since: 0, until: 1, reserved: false, held: false }, &linked);
        let left: Vec<u8> = c.0.iter().map(|x| x.key[0]).collect();
        assert_eq!(left, (23..=50).chain([100]).collect::<Vec<u8>>());
        // to register again is not a second place
        c.register(Client { key: key(23), since: 0, until: 2, reserved: false, held: false }, &linked);
        assert_eq!((c.0.len(), c.get(&key(23)).map(|x| x.until)), (29, Some(2)));
    }

    /// M5a: 64 tags for a client, and 2 000 in all with the device's own. What somebody has already may
    /// always be registered again, and by another client too: that needs no room in the filter.
    #[test]
    fn an_anchor_has_room_for_64_tags_of_a_client_and_2000_in_all() {
        let tag = |i: u32| (u64::from(i) << 8).to_be_bytes();
        let of = |i: u8| Clients(vec![Client { key: key(i), since: 0, until: 1, reserved: false, held: false }]);
        let mut served: HashMap<[u8; 8], Clients> = (0..63).map(|i| (tag(i), of(1))).collect();
        assert!(has_room(&served, 8, &key(1), &tag(63)));
        served.insert(tag(63), of(1));
        assert!(!has_room(&served, 8, &key(1), &tag(64)), "its 65th");
        assert!(has_room(&served, 8, &key(1), &tag(5)) && has_room(&served, 8, &key(2), &tag(64)));
        for i in 64..1_992 {
            served.insert(tag(i), of(3 + (i / 64) as u8));
        }
        assert!(!has_room(&served, 8, &key(2), &tag(2_000)), "the 2001st in all");
        assert!(has_room(&served, 7, &key(2), &tag(2_000)));
        assert!(has_room(&served, 8, &key(2), &tag(5)), "a tag that is there already");
    }

    /// An invite's tag has one client, taken over only once that one left; and nobody can make a
    /// device's tag an invite's, not even while the device is away.
    #[test]
    fn a_reserved_tag_has_one_client_and_a_devices_tag_does_not_become_one() {
        let all: HashSet<NodeId> = [key(1), key(2)].into();
        let only2: HashSet<NodeId> = [key(2)].into();
        let with = |reserved| Clients(vec![Client { key: key(1), since: 0, until: 1, reserved, held: false }]);
        assert_eq!(Clients::default().free(&key(2), true, false, &all), Free::Alone);
        // key 1 has it as an invite's
        for reserved in [false, true] {
            assert_eq!(with(true).free(&key(2), reserved, true, &all), Free::No);
            assert_eq!(with(true).free(&key(2), reserved, false, &all), Free::No, "before its bundle is there too");
            assert_eq!(with(true).free(&key(2), reserved, true, &only2), Free::Alone);
        }
        assert_eq!(with(true).free(&key(1), true, true, &all), Free::Alone, "its own again");
        // key 1 is a device
        assert_eq!(with(false).free(&key(2), false, false, &all), Free::Beside);
        for linked in [&all, &only2] {
            assert_eq!(with(false).free(&key(2), true, false, linked), Free::No);
        }
    }
}

#[cfg(test)]
mod relink_tests {
    use super::{bound_target, rekey_due, retry_now, REKEY_LOOKUP_EVERY_MS};

    /// §15.34: a binding is matched only to a contact device this node keeps, on a link that is up.
    #[test]
    fn a_binding_for_an_unknown_device_or_a_link_that_is_down_matches_nothing() {
        let k = ([1u8; 32], [2u8; 16]);
        let peer = [9u8; 32];
        assert_eq!(bound_target(&[k], Some(peer), k), Some(peer));
        assert_eq!(bound_target(&[k], None, k), None, "the link is down");
        assert_eq!(bound_target(&[k], Some(peer), ([1; 32], [3; 16])), None, "another device of the contact");
        assert_eq!(bound_target(&[], Some(peer), k), None, "not a contact device");
    }

    /// §15.31: a missed lookup is retried at once, once, and only while unlinked.
    #[test]
    fn a_missed_lookup_is_retried_at_once_only_once_and_only_while_unlinked() {
        assert!(retry_now(false, false, false), "a miss: at once");
        assert!(!retry_now(false, false, true), "only once in a row");
        assert!(!retry_now(true, false, false), "a find is not retried");
        assert!(!retry_now(false, true, false), "linked: nothing to look up");
    }

    /// §15.31 (e): a key mismatch brings a lookup forward at most once per 10 s per contact device,
    /// so whoever holds the old address cannot trigger lookups on demand.
    #[test]
    fn a_key_mismatch_brings_a_lookup_forward_at_most_every_ten_seconds() {
        assert!(rekey_due(0, 1_000), "never before");
        assert!(!rekey_due(1_000, 1_000 + REKEY_LOOKUP_EVERY_MS - 1));
        assert!(rekey_due(1_000, 1_000 + REKEY_LOOKUP_EVERY_MS));
    }
}

#[cfg(test)]
mod invite_punch_tests {
    use std::collections::HashMap;
    use std::net::SocketAddrV4;

    use hp_crypto::test_rng::TestRng;
    use hp_crypto::SecretBytes;
    use hp_wire::consts::PUNCH_SEALED_LEN;
    use hp_wire::Endpoint;

    use super::{endpoint_v4, invite_punch_targets, needs_dial, punch_targets, take_token, KNOCK_DIAL, INVITE_PUNCH_LINK_BURST, INVITE_PUNCH_LINK_EVERY_MS, INVITE_PUNCH_TAG_BURST, INVITE_PUNCH_TAG_EVERY_MS, PUNCH_NONCES_MAX};
    use crate::punch::{open, seal, seal_invite, PunchPlain};

    const NOW_S: u64 = 1_765_000_000;

    /// Two open single-use invites, with punch keys [11; 32] and [22; 32].
    fn own() -> Vec<([u8; 8], SecretBytes<32>)> {
        vec![([1; 8], SecretBytes::from_array([11; 32])), ([2; 8], SecretBytes::from_array([22; 32]))]
    }

    fn sealed(key: u8, nonce: u8, ts: u64, cands: &[&str]) -> [u8; PUNCH_SEALED_LEN] {
        let p = PunchPlain { candidates: cands.iter().map(|c| c.parse().unwrap()).collect(), node_key: [7; 32], nonce: [nonce; 16], timestamp: ts };
        seal_invite(&p, &SecretBytes::from_array([key; 32]), &mut TestRng::seeded(u64::from(nonce))).unwrap()
    }

    fn observed() -> Endpoint {
        Endpoint::ipv4([192, 0, 2, 12], 40_001)
    }

    /// §15.28: a punch under an open invite's key is acted on toward `observed` and the candidates
    /// on its IP, never toward another IP (hardening: no reflection at a third party).
    #[test]
    fn the_inviter_punches_only_the_observed_ip() {
        let mut nonces = HashMap::new();
        let s = sealed(22, 1, NOW_S, &["192.0.2.12:40000", "198.51.100.9:40000", "192.0.2.12:40001"]);
        let (to, joiner) = invite_punch_targets(&own(), &mut nonces, &observed(), &s, NOW_S, NOW_S * 1000).unwrap();
        let want: Vec<SocketAddrV4> = vec!["192.0.2.12:40000".parse().unwrap(), "192.0.2.12:40001".parse().unwrap()];
        assert_eq!(to, want);
        assert_eq!(joiner, [7; 32]);
    }

    /// §15.28: forged (no open invite's key: a closed or reusable invite's, or none), stale,
    /// early, replayed, or with an IPv6 `observed`: not acted on.
    #[test]
    fn forged_stale_or_replayed_punches_are_not_acted_on() {
        let mut nonces = HashMap::new();
        let f = |nonces: &mut HashMap<[u8; 16], u64>, s: [u8; PUNCH_SEALED_LEN], now_s: u64| invite_punch_targets(&own(), nonces, &observed(), &s, now_s, now_s * 1000);
        assert!(f(&mut nonces, sealed(33, 1, NOW_S, &[]), NOW_S).is_none(), "another invite's key");
        assert!(f(&mut nonces, sealed(11, 2, NOW_S - 61, &[]), NOW_S).is_none(), "stale");
        assert!(f(&mut nonces, sealed(11, 3, NOW_S + 61, &[]), NOW_S).is_none(), "from the future");
        let s = sealed(11, 4, NOW_S, &[]);
        assert!(f(&mut nonces, s, NOW_S).is_some());
        assert!(f(&mut nonces, s, NOW_S + 1).is_none(), "a replay");
        assert!(f(&mut nonces, s, NOW_S + 60).is_none(), "a replay at the end of the window");
        let t = NOW_S * 1000;
        let v6 = Endpoint { addr: [0x20; 16], port: 1 };
        assert!(invite_punch_targets(&own(), &mut nonces, &v6, &sealed(11, 5, NOW_S, &[]), NOW_S, t).is_none(), "IPv6 observed");
        assert!(invite_punch_targets(&[], &mut nonces, &observed(), &sealed(11, 6, NOW_S, &[]), NOW_S, t).is_none(), "no open invite");
    }

    /// §15.28: the nonce cache is capped; when full, nothing is acted on until entries expire.
    #[test]
    fn a_full_nonce_cache_fails_closed() {
        let t = NOW_S * 1000;
        let mut nonces: HashMap<[u8; 16], u64> = (0..PUNCH_NONCES_MAX as u32)
            .map(|i| {
                let mut n = [0xee; 16];
                n[..4].copy_from_slice(&i.to_be_bytes());
                (n, t + 1)
            })
            .collect();
        let s = sealed(11, 9, NOW_S, &[]);
        assert!(invite_punch_targets(&own(), &mut nonces, &observed(), &s, NOW_S, t).is_none(), "full");
        assert!(invite_punch_targets(&own(), &mut nonces, &observed(), &s, NOW_S, t + 2).is_some(), "expired entries pruned");
        assert_eq!(nonces.len(), 1);
    }

    /// Tier 3 (§4.5), hardened 2026-12-10: a request that opens under the address key is acted on
    /// toward `observed` and the candidates on its IP only (a foreign-IP candidate is never
    /// punched); a replay is refused; a full nonce cache fails closed.
    #[test]
    fn tier_3_punches_only_the_observed_ip_and_refuses_replays() {
        let addr_key = SecretBytes::from_array([5; 32]);
        let p = PunchPlain {
            candidates: vec!["192.0.2.12:40000".parse().unwrap(), "198.51.100.9:40000".parse().unwrap(), "203.0.113.5:40000".parse().unwrap()],
            node_key: [7; 32],
            nonce: [0x31; 16],
            timestamp: NOW_S,
        };
        let s = seal(&p, &addr_key, 100, &mut TestRng::seeded(7)).unwrap();
        let t = NOW_S * 1000;
        let mut nonces = HashMap::new();
        let opened = |now_s| open(&s, &addr_key, 100, now_s).unwrap();
        let want: Vec<SocketAddrV4> = vec!["192.0.2.12:40000".parse().unwrap(), "192.0.2.12:40001".parse().unwrap()];
        assert_eq!(punch_targets(opened(NOW_S), &observed(), &mut nonces, t), Some(want), "foreign IPs never punched");
        assert_eq!(punch_targets(opened(NOW_S + 1), &observed(), &mut nonces, t + 1_000), None, "a replay");
        assert_eq!(punch_targets(opened(NOW_S + 60), &observed(), &mut nonces, t + 60_000), None, "a replay at the end of the window");
        // full: fails closed, until entries expire
        let mut full: HashMap<[u8; 16], u64> = (0..PUNCH_NONCES_MAX as u32)
            .map(|i| {
                let mut n = [0xdd; 16];
                n[..4].copy_from_slice(&i.to_be_bytes());
                (n, t + 1)
            })
            .collect();
        assert_eq!(punch_targets(opened(NOW_S), &observed(), &mut full, t), None, "full");
        assert!(punch_targets(opened(NOW_S), &observed(), &mut full, t + 2).is_some(), "expired entries pruned");
    }

    /// §15.28, anchor: per invite tag a burst of 4, then one per second; per link a burst of 2,
    /// then one per 2 s; a long quiet time refills only to the burst.
    #[test]
    fn the_anchors_rate_limits() {
        let tag = |b: &mut (f64, u64), now| take_token(b, INVITE_PUNCH_TAG_BURST, INVITE_PUNCH_TAG_EVERY_MS, now);
        let mut b = (INVITE_PUNCH_TAG_BURST, 0);
        assert_eq!((0..5).map(|_| tag(&mut b, 0)).collect::<Vec<_>>(), [true, true, true, true, false]);
        assert!(!tag(&mut b, 500));
        assert!(tag(&mut b, 1000));
        assert!(!tag(&mut b, 1000));
        let link = |b: &mut (f64, u64), now| take_token(b, INVITE_PUNCH_LINK_BURST, INVITE_PUNCH_LINK_EVERY_MS, now);
        let mut l = (INVITE_PUNCH_LINK_BURST, 0);
        assert_eq!((0..3).map(|_| link(&mut l, 0)).collect::<Vec<_>>(), [true, true, false]);
        assert!(!link(&mut l, 1000));
        assert!(link(&mut l, 2000));
        assert_eq!((0..5).filter(|_| link(&mut l, 1_000_000)).count(), 2);
    }

    /// §15.28: the joiner's resends punch again but share one dial loop per address.
    #[test]
    fn resends_share_one_dial_loop() {
        let a: SocketAddrV4 = "192.0.2.12:40000".parse().unwrap();
        let loop_ms = KNOCK_DIAL.as_millis() as u64;
        let mut d = HashMap::new();
        assert!(needs_dial(&d, &a, 1_000));
        d.insert(a, 1_000);
        assert!(!needs_dial(&d, &a, 3_000), "a resend 2 s later");
        assert!(!needs_dial(&d, &a, 1_000 + loop_ms - 1));
        assert!(needs_dial(&d, &a, 1_000 + loop_ms), "the loop has ended");
        assert!(needs_dial(&d, &"192.0.2.12:40001".parse().unwrap(), 3_000), "another address");
    }

    #[test]
    fn endpoints_v4_only() {
        assert_eq!(endpoint_v4(&Endpoint::ipv4([192, 0, 2, 1], 5)), Some("192.0.2.1:5".parse().unwrap()));
        assert_eq!(endpoint_v4(&Endpoint { addr: [0x20; 16], port: 5 }), None);
    }
}

// All five tests fail on 3bddc8c.

#[cfg(test)]
mod register_again_tests {
    //! What a client does when its anchor refuses tags, and what that costs the anchor.
    use super::*;
    use crate::NetError;
    use n0_mainline::MutableItem;

    #[derive(Clone, Default)]
    pub(super) struct Quiet(pub(super) Arc<std::sync::atomic::AtomicUsize>);
    impl DhtApi for Quiet {
        async fn bootstrapped(&self) -> bool {
            true
        }
        async fn public_v4(&self) -> Option<SocketAddrV4> {
            None
        }
        async fn local_port(&self) -> Option<u16> {
            None
        }
        async fn announce(&self, _: [u8; 20], _: Option<u16>) -> Result<(), NetError> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            Ok(())
        }
        async fn get_peers(&self, _: [u8; 20]) -> Vec<SocketAddrV4> {
            Vec::new()
        }
        async fn put_mutable(&self, _: MutableItem) -> Result<(), NetError> {
            Ok(())
        }
        async fn get_mutable_first<F: FnMut(&MutableItem) -> bool + Send + 'static>(&self, _: [u8; 32], _: F) -> Option<MutableItem> {
            None
        }
        async fn get_mutable_salted(&self, _: [u8; 32], _: Vec<u8>) -> Option<MutableItem> {
            None
        }
        async fn send_datagram(&self, _: Vec<u8>, _: SocketAddrV4) {}
    }

    pub(super) type Keep = (mpsc::UnboundedReceiver<NetEvent>, mpsc::UnboundedReceiver<Internal>, mpsc::UnboundedReceiver<hp_link::LinkEvent>);

    pub(super) fn actor<D: DhtApi>(dht: D) -> (Actor<D>, Keep) {
        let mut rng = hp_link::rng::OsRng;
        let mut mc = hp_link::ManagerConfig::lan(Vec::new());
        mc.bind = std::net::IpAddr::V4(Ipv4Addr::LOCALHOST);
        mc.discovery = false;
        let (links, lrx) = hp_link::LinkManager::start(mc, Box::new(hp_link::rng::OsRng), now_ms()).unwrap();
        let id = NodeIdentity::generate(0, now_ms(), &hp_link::tls::provider(), &mut rng).unwrap();
        let node_key = *id.node_id();
        let s = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        s.set_nonblocking(true).unwrap();
        let sock = quinn::Runtime::wrap_udp_socket(&quinn::TokioRuntime, s).unwrap();
        let quic = Arc::new(QuicNode::with_socket(id, sock, hp_link::tls::provider()).unwrap());
        let (events, erx) = mpsc::unbounded_channel();
        let (itx, irx) = mpsc::unbounded_channel();
        let mut a = Actor::new(NetConfig::new(false), dht, (quic, None, Vec::new(), node_key), links, events, 0, (itx, 0));
        for l in 1..=3u64 {
            a.netlinks.insert(l, NetLink { peer: [l as u8; 32], reasm: NetReassembly::default(), seq: 0 });
        }
        (a, (erx, irx, lrx))
    }

    fn answer(tags: &[[u8; 8]], refused: &[[u8; 8]]) -> NetMsg {
        NetMsg::Registered(tags.iter().map(|t| RegisteredItem { tag: *t, status: if refused.contains(t) { RegStatus::Refused } else { RegStatus::Ok }, hold_until_min: 0 }).collect())
    }

    /// How often an anchor that keeps refusing one tag (the last of `n`) is asked in an hour.
    fn asked(a: &mut Actor<Quiet>, n: u8) -> usize {
        let tags: Vec<[u8; 8]> = (0..n).map(|i| [i + 1; 8]).collect();
        a.my_tags = tags.clone();
        a.anchors.push(AnchorLink { link: 1, relay_node_key: [1; 32], addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1), full: false, kept: Vec::new() });
        let refused = [tags[tags.len() - 1]];
        let mut times = 0;
        let start = now_ms();
        let mut now = start;
        a.register(1);
        loop {
            for c in tags.chunks(hp_wire::consts::REGISTER_MAX as usize) {
                a.on_net_msg(1, answer(c, &refused));
            }
            let Some((due, wait, _)) = a.register_again.get(&1).copied() else { return times };
            // `on_net_msg` reads the real clock: the wait is what it set beyond it
            let w = due.saturating_sub(now_ms());
            assert!(w <= wait);
            now += w;
            if now > start + 3_600_000 {
                return times;
            }
            a.tick_tags(due);
            assert_eq!(a.register_again.get(&1).map(|x| x.0), Some(0), "asked again");
            times += 1;
        }
    }

    #[tokio::test]
    async fn more_tags_than_one_message_holds_keep_the_growing_wait() {
        let mut n = Vec::new();
        for tags in [20, 21] {
            let (mut a, _keep) = actor(Quiet::default());
            n.push(asked(&mut a, tags));
        }
        eprintln!("one tag refused for good: asked {} times in an hour with 20 tags, {} with 21", n[0], n[1]);
        assert!(n[1] <= 14, "{n:?}");
    }

    /// The anchor's side: a registration makes it announce the tags that are new with it, and tell the
    /// router once. One that is refused, or that says what the anchor knows, does neither.
    #[tokio::test]
    async fn a_registration_announces_only_what_is_new() {
        let dht = Quiet::default();
        let (mut a, (mut events, ..)) = actor(dht.clone());
        a.relay = Some(RelayIdentity::new([7; 32], 2_918, 1));
        let tags: Vec<[u8; 8]> = (0..20).map(|i| [i + 1; 8]).collect();
        let reg = |t: &[[u8; 8]], flags: u8| NetMsg::Register(t.iter().map(|t| RegisterItem { tag: *t, hold_until_min: 0, flags }).collect());
        let mut said = Vec::new();
        for (link, m) in [
            (1, reg(&tags, REG_RESERVED_INVITE_TAG)), // new
            (2, reg(&tags[..1], REG_RESERVED_INVITE_TAG)), // refused
            (1, reg(&tags, REG_RESERVED_INVITE_TAG)), // known
            (2, reg(&[[99; 8]], 0)), // new
            (3, reg(&[[99; 8]], 0)), // a second client: the router's business, not the DHT's
            (1, NetMsg::Unregister(tags.clone())),
            (2, NetMsg::Unregister(vec![[99; 8]])),
            (3, NetMsg::Unregister(vec![[99; 8]])), // none left
            (3, reg(&[[99; 8]], 0)), // new again
        ] {
            let before = dht.0.load(std::sync::atomic::Ordering::Relaxed);
            a.on_net_msg(link, m);
            a.tick_tags(now_ms());
            tokio::time::sleep(Duration::from_millis(30)).await;
            let told = std::iter::from_fn(|| events.try_recv().ok()).filter(|e| matches!(e, NetEvent::ServedTags(_))).count();
            said.push((dht.0.load(std::sync::atomic::Ordering::Relaxed) - before, told));
        }
        assert_eq!(said, vec![(20, 1), (0, 0), (0, 0), (1, 1), (0, 1), (0, 1), (0, 1), (0, 1), (1, 1)]);
        // and a round has them all
        let before = dht.0.load(std::sync::atomic::Ordering::Relaxed);
        a.tick_tags(now_ms() + RELAY_ANNOUNCE.as_millis() as u64);
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert_eq!(dht.0.load(std::sync::atomic::Ordering::Relaxed) - before, 1);
    }

    /// The backup's tag is refused (the old key still has it): nobody asks again for that one.
    #[tokio::test]
    async fn a_refused_backup_is_posted_again() {
        let (mut a, _keep) = actor(Quiet::default());
        let (t, b) = ([1u8; 8], [9u8; 8]);
        a.my_tags = vec![t];
        a.backup = Some((b, vec![0; 100]));
        a.anchors.push(AnchorLink { link: 1, relay_node_key: [1; 32], addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1), full: false, kept: Vec::new() });
        let seq = |a: &Actor<Quiet>| a.netlinks.get(&1).map(|n| n.seq).unwrap();
        a.register(1);
        a.post_backup(1);
        a.on_net_msg(1, answer(&[t], &[t]));
        a.on_net_msg(1, answer(&[b], &[b]));
        let due = a.register_again.get(&1).unwrap().0;
        let before = seq(&a);
        a.tick_tags(due);
        let sent = seq(&a) - before;
        a.on_net_msg(1, answer(&[t], &[]));
        let waits = a.register_again.get(&1).is_some_and(|x| x.0 != 0);
        eprintln!("the retry sent {sent} message(s) (1 = the tags alone); still waiting to ask: {waits}");
        assert!(sent >= 3 || waits, "the backup is never posted again on this link");
    }

    /// M5a §3.4: a device that stays takes a leaver's link over while the anchor still has the tag for
    /// the leaver. The bundle it sends then is refused without a word; it goes again, once, when the
    /// anchor takes the tag, also if the tag had been refused before the link was this device's.
    #[tokio::test]
    async fn a_refused_invites_bundle_goes_again_once_the_tag_is_taken() {
        let (mut a, _keep) = actor(Quiet::default());
        let (t, u) = ([1u8; 8], [2u8; 8]);
        a.my_tags = vec![t, u];
        a.anchors.push(AnchorLink { link: 1, relay_node_key: [1; 32], addr: SocketAddrV4::new(Ipv4Addr::LOCALHOST, 1), full: false, kept: Vec::new() });
        let seq = |a: &Actor<Quiet>| a.netlinks.get(&1).map(|n| n.seq).unwrap();
        a.register(1);
        a.on_net_msg(1, answer(&[t, u], &[t]));
        a.invite_cache = vec![(t, vec![0; 100], true), (u, vec![0; 100], true)];
        let before = seq(&a);
        a.on_net_msg(1, answer(&[t, u], &[t]));
        assert_eq!(seq(&a), before, "nothing while it is refused, nor for one that was taken at once");
        a.on_net_msg(1, answer(&[t, u], &[]));
        assert_eq!(seq(&a), before + 1, "the bundle");
        a.on_net_msg(1, answer(&[t, u], &[]));
        assert_eq!(seq(&a), before + 1, "once");
        // an anchor cannot make this device remember tags it has nothing to do with
        a.on_net_msg(1, answer(&[[7; 8]], &[[7; 8]]));
        assert!(a.tags_refused.is_empty());
    }

    /// The anchor's side of the same: the bundle alone gave the leaver its tag, so dropping the
    /// bundle leaves the tag with it, and only giving the tag up lets another device have it.
    #[tokio::test]
    async fn a_tag_had_by_its_bundle_alone_is_free_once_it_is_given_up() {
        let (mut a, _keep) = actor(Quiet::default());
        a.relay = Some(RelayIdentity::new([7; 32], 2_918, 1));
        let t = [1u8; 8];
        let cache = || NetMsg::CacheBundle { invite_tag: t, bundle: vec![0; 100] };
        let holder = |a: &Actor<Quiet>| a.cached.get(&t).map(|(k, _, _)| *k);
        a.on_net_msg(1, cache());
        assert_eq!(holder(&a), Some([1; 32]));
        a.on_net_msg(1, NetMsg::DropBundle { invite_tag: t });
        a.on_net_msg(2, cache());
        assert_eq!(holder(&a), None, "still the first one's");
        a.on_net_msg(1, NetMsg::Unregister(vec![t]));
        a.on_net_msg(2, cache());
        assert_eq!(holder(&a), Some([2; 32]));
    }
}

#[cfg(test)]
mod open_faults_tests;
#[cfg(test)]
mod rules_tests;
