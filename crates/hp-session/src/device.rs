//! One device's session layer (M1b §3.7, §6, §7, §8): its sessions, the hint index, held
//! envelopes, fragments, content chunks and conversation graphs. Pure: time and randomness are
//! passed in; output is a list of [`Event`]s in the order of M1b §13.5.

use std::cell::Cell;
use std::collections::{BTreeMap, BTreeSet, HashMap};

use hp_crypto::labels::{SESSION_CONTENT, SESSION_CONTENT_ID};
use hp_crypto::{aead_open, aead_seal, derive_key, hash, CoverKind, SecretBytes, XWingPublicKey, XWingSecretKey, XwhPublicKey, XwhSecretKey};
use hp_wire::consts::{
    BUNDLE_MAX_LIFETIME, BUNDLE_MAX_LIFETIME_MAILBOX, CONTENT_CHUNK_DATA_LEN, CONTENT_OBJECT_MAX_LEN, ENVELOPE_LEN, FRAGMENTS_MAX,
    HELD_CHUNKS_INVITES, HELD_CHUNKS_PER_INDEX, HELD_ENVELOPES_INVITES, HELD_ENVELOPES_MAX, HINT_WINDOW, HISTORY_RESUME, PENDING_CONTENT_MAX, REQUEST_BODY_LEN,
    SESSIONS_HELD_MAX, SESSIONS_PER_PEER_DEVICE, SESSION_RETIRE_AFTER, SETUP_HOLD_MAX, SETUP_HOLD_PER_SENDER, SKIPPED_KEY_LIFETIME, SESSION_NUMBER_LIMIT,
    UNPROVEN_HELD_BYTES, UNPROVEN_HELD_MAX, UNPROVEN_HELD_TOTAL, UNPROVEN_HELD_TOTAL_BYTES,
};
use hp_wire::group::{GroupPart, DTYPE_GROUP};
use hp_wire::session::{ctype, Content, ContentChunk, ContentObject, DeviceMessage, DmBody, Envelope, Fragment, SetupMode, ETYPE_INVITE_BUNDLE, ETYPE_REINTRO, ETYPE_REQUEST, ETYPE_SETUP};
use hp_wire::{ContactRequest, InviteKind, SecretKey32};
use rand_core::CryptoRng;

use crate::ec::HkKind;
use crate::error::{SessionError, Trace};
use crate::graph::{message_id, Graph, Node};
pub use crate::member::GroupSaid;
use crate::member::Groups;
pub use crate::pending::{fragment, Acked, Bringer, Under};
use crate::pending::{object_id, Added, Arrived, Pending};
use crate::session::{hint, Session, Status, DAY_MS};
use crate::setup::{self, SetupKeysB, SetupTo};

/// A device known to this one (the M1 harness's verified contact list, C8; in the product, from
/// verified manifests and prekey records).
#[derive(Clone)]
pub struct Known {
    pub account: [u8; 32],
    pub device_id: [u8; 16],
    pub dik_pub: XWingPublicKey,
    pub spk_id: u32,
    /// The device's signed prekey: an XWH key (M4c D1).
    pub spk_pub: XwhPublicKey,
}

/// The recipient of an envelope: an account and one of its devices.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct To {
    pub account: [u8; 32],
    pub device: [u8; 16],
}

/// Outputs and transcript records, in order. `Emit` carries the 400 B envelope inline: events
/// are short-lived and boxing every envelope would cost an allocation per emitted message.
#[derive(Debug, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)]
pub enum Event {
    Key(String, Vec<u8>),
    /// An envelope to release (`to = None`: for every recipient of the fan-out). The recipient
    /// is named by account and device: device ids are not secret, and a contact can list another
    /// contact's device id in its own manifest, so nothing looks an account up by device id alone.
    Emit { envelope: [u8; ENVELOPE_LEN], to: Option<To> },
    Recv { tag: u64, result: &'static str },
    /// `direct`: the content came inline from the session's own peer device. False for a C6
    /// re-send (whose `orig_device` is only a claim of the same account) and for content
    /// reassembled from a pointer. M4 §15.34: a link binding counts only when direct.
    ///
    /// `from_peer`: the content came from the session's own peer device, inline or by a pointer
    /// that itself arrived without `orig_device` (the pointer carries the content's hash, so the
    /// reassembled content is the peer's as surely as inline content). False for a C6 re-send.
    /// M5a step 6a (A1): what names a contact's address key set's sending device, which is
    /// larger than one ratchet body and so always comes by a pointer.
    Msg { conv: [u8; 32], id: [u8; 8], content: Vec<u8>, direct: bool, from_peer: bool },
    NoSession { to: To },
    /// Routing ack secret of a ratchet envelope (M2 spec §4.2). `tag = None`: the envelope of the
    /// preceding `Emit` (sender); `Some(t)`: the envelope delivered with tag `t` (recipient). `slot0`,
    /// at the recipient: the first tag of its bundle, which what goes round as the ack depends on
    /// (M1b §6.7); `None` if it came in no bundle. Not a transcript record.
    Ack { tag: Option<u64>, ack: [u8; 16], slot0: Option<[u8; 8]> },
    /// Routing ack secret of fragment `index` of object `object_id` (both ends; M2 step-0 answers).
    /// `slot0`, at the recipient: the one tag whose bundles are acked (M1b §6.7); only fragments that
    /// came under it have an event. Not a transcript record.
    FragmentAck { object_id: [u8; 8], index: u8, ack: [u8; 16], slot0: Option<[u8; 8]> },
    /// A contact request whose fragments are complete, for a device that does not hold the invite
    /// PSK itself: the node passes it to `hp-identity` (M3 §5.6). Not a transcript record.
    ContactRequest { request: Vec<u8> },
    /// A sealed invite bundle carried as fragments on the LAN (M3 V8). Not a transcript record.
    InviteBundle { sealed: Vec<u8> },
    /// A `ReintroNotice` (M5a §6.3). Not a transcript record.
    ReintroNotice { sealed: Vec<u8> },
    /// A peer's acknowledgement (`DmBody::Ack`) arrived in a session (M1a §6.7). Not a transcript
    /// record.
    PeerAck { account: [u8; 32], device: [u8; 16] },
    /// An ephemeral content object (typing; M3 V6): never stored. Not a transcript record.
    Ephemeral { account: [u8; 32], device: [u8; 16], content: Vec<u8> },
    /// M5a §4.1, §5.2, §6.1: a `SYNC` op from an own device, or a mailbox object from a contact,
    /// that passed the receive rules and its parser. Also the account's own manifest or a prekey
    /// record that an own other device sent straight to own devices in the own conversation
    /// (§2.5 step 5, §3.2 step 6, step 6a): `account` is then the own account and `device` the
    /// session's peer device, never a claimed `orig_device`. Never put in the message graph, never
    /// persisted here: the node applies it through `hp-identity`. `sent_ms` is the content
    /// object's, so the node can order two objects for one key that arrive out of order (step 6d).
    /// Also a `PAIR_KEY` that an own other device sent to this one, in the same way (§4.6), and a
    /// `LINK_BINDING` of [`Device::send_binding_to`] (M4 §15.15).
    /// Not a transcript record.
    Control { account: [u8; 32], device: [u8; 16], ctype: u8, sent_ms: u64, payload: ControlPayload },
    /// M5a §4.1: messages `ids` of contact `conv`'s conversation were read on own device `device`
    /// (the session's own peer device) at `at_ms`, told to own devices only. Never in the graph.
    /// Not a transcript record.
    OwnRead { device: [u8; 16], conv: [u8; 32], at_ms: u64, ids: Vec<[u8; 8]> },
    /// M5a §4.5 rule A: a `HAVE_IDS` or `GAP_REQUEST` from own device `device` (the session's
    /// own peer device) about contact `conv`'s conversation. Never in the graph. Not a transcript
    /// record.
    Offer { device: [u8; 16], conv: [u8; 32], ctype: u8, ids: Vec<[u8; 8]> },
    /// Contact `conv`'s own device `device` sent an object again that is in the graph already, in a
    /// new envelope. M1a §5.4: its sender may still wait for the receipt. Not a transcript record.
    Again { device: [u8; 16], conv: [u8; 32], ctype: u8, id: [u8; 8] },
    /// A part of a message to group `group_id`, from a member's session (M5b layouts §2.1). `device`
    /// wrote it; `direct`: it's the session's own peer device, and not another one of the same account
    /// that sends it again. `former`: this device's log no longer has the account in the group; what it
    /// wrote before may count (M5b spec §6.5). Whether the counter is new, whether somebody is muted and
    /// what the content may do is for `hp-group`. Not a transcript record.
    GroupPart { group_id: [u8; 32], account: [u8; 32], device: [u8; 16], direct: bool, former: bool, part: Box<GroupPart> },
    /// A control object of a group (M5b layouts §3), from the session's own peer device, which is a
    /// member's. Not a transcript record.
    GroupControl { group_id: [u8; 32], account: [u8; 32], device: [u8; 16], state_tag: [u8; 8], sent_ms: u64, said: GroupSaid },
}

/// The payload of a control object: it may hold secrets (invite seeds, mailbox keys, the own
/// `beacon_seed`), so it is wiped on drop, never shown by `Debug`, never copied by `Clone`, and
/// compared in constant time (the length is not secret).
pub struct ControlPayload(pub zeroize::Zeroizing<Vec<u8>>);

impl PartialEq for ControlPayload {
    fn eq(&self, other: &Self) -> bool {
        use subtle::ConstantTimeEq;
        self.0.len() == other.0.len() && bool::from(self.0.as_slice().ct_eq(other.0.as_slice()))
    }
}

impl Eq for ControlPayload {}

impl core::fmt::Debug for ControlPayload {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "ControlPayload({} B)", self.0.len())
    }
}

/// M5a: the content types that stay out of the message graph (`SYNC` and the six mailbox types).
pub fn is_control(ct: u8) -> bool {
    (ctype::SYNC..=ctype::MAILBOX_BACKUP_RETAG).contains(&ct) || matches!(ct, ctype::MAILBOX_BACKUP_HELD | ctype::MAILBOX_FETCHED)
}

/// The types the own conversation carries (M5a §4.1): a `SYNC` op, and the account's own
/// `MANIFEST` and `PREKEY` records sent to own other devices (§2.5 step 5, §3.2 step 6, step 6a),
/// and the `DELIVERED` that answers a leaving device's manifest (§3.4, `send_own_receipt`).
pub fn own_conv_type(ct: u8) -> bool {
    matches!(ct, ctype::SYNC | ctype::MANIFEST | ctype::PREKEY | ctype::DELIVERED)
}

/// M5a §4.5: the content types a contact may send that an own device forwards and that a
/// forward may carry (text, reply, reaction, edit, delete, disappearing timer, text with preview).
pub fn peer_may_send(ct: u8) -> bool {
    matches!(ct, ctype::TEXT | ctype::REPLY | ctype::REACTION | ctype::EDIT | ctype::DELETE | ctype::DISAPPEARING | ctype::TEXT_PREVIEW)
}

pub(crate) struct Rec<'a>(pub(crate) &'a mut Vec<Event>);
impl Trace for Rec<'_> {
    fn key(&mut self, name: &str, v: &[u8]) {
        self.0.push(Event::Key(name.to_string(), v.to_vec()));
    }
}

/// A ratchet envelope that no session opened yet (M1b §6.5).
#[derive(Clone)]
pub(crate) struct HeldEnvelope {
    pub(crate) tag: u64,
    pub(crate) env: Box<[u8; ENVELOPE_LEN]>,
    pub(crate) at_ms: u64,
    /// Slot 0 of its bundle, for its ack.
    pub(crate) slot0: Option<[u8; 8]>,
    /// It came under an invite's tag, and takes one of the places for those.
    pub(crate) invite: bool,
    /// Not stored.
    pub(crate) by: Bringer,
}

/// The chunks here of one content (M1b §6.6). With its pointer here, at most one for each index,
/// and it opens under the pointer's key. Before that nobody can tell which one is the author's: up
/// to `HELD_CHUNKS_PER_INDEX` different ones for an index, in the order in which they came.
pub(crate) struct HeldChunks {
    /// When the first came.
    pub(crate) arrived_ms: u64,
    pub(crate) parts: BTreeMap<u16, Vec<HeldChunk>>,
}

impl HeldChunks {
    fn len(&self) -> usize {
        self.parts.values().map(Vec::len).sum()
    }
}

pub(crate) struct HeldChunk {
    /// `BLAKE3(envelope)[0..16]`, as in `seen_envelope`.
    pub(crate) hash: [u8; 16],
    pub(crate) chunk: ContentChunk,
    /// It came under an invite's tag: while its pointer isn't here it takes one of the places for
    /// those.
    pub(crate) invite: bool,
    /// Not stored.
    pub(crate) by: Bringer,
}

pub(crate) struct PendingPointer {
    pub(crate) ck: SecretBytes<32>,
    pub(crate) content_hash: [u8; 32],
    pub(crate) content_len: u32,
    pub(crate) count: u16,
    pub(crate) sender_account: [u8; 32],
    pub(crate) sender_device: [u8; 16],
    pub(crate) conv: [u8; 32],
    /// When the last new chunk of it came, or the pointer itself.
    pub(crate) fresh_ms: u64,
    /// The pointer itself arrived without `orig_device`, from the session's own peer device
    /// (`Event::Msg::from_peer`; step 6a, A1).
    pub(crate) from_peer: bool,
    /// The pointer came in a forward from an own device (M5a §4.5): the content must be of a
    /// type a peer may send.
    pub(crate) forwarded: bool,
}

impl PendingPointer {
    /// Whether `c` is one of this content's chunks (§7.3): made with its key, for its place.
    fn opens(&self, c: &ContentChunk) -> bool {
        c.count == self.count && c.index < self.count && open_chunk(&derive_key(&SESSION_CONTENT, self.ck.expose_secret()), c).is_some()
    }
}

/// A completed contact-mode setup that claims a device of a known account (a contact, or the own
/// account) which that account's manifest does not list yet (M5a §2.5, orch's ruling on the L1
/// race). Held sealed: only the setup's bytes and what opening it later needs. No key from it is
/// kept and nothing is sent until the device is listed. Stored as a sealed `held_setup` row, so
/// it survives a restart (issue #1, 7808478619 point 2).
pub(crate) struct HeldSetup {
    pub(crate) account: [u8; 32],
    pub(crate) device: [u8; 16],
    pub(crate) setup_id: [u8; 16],
    pub(crate) setup: Vec<u8>,
    /// The object it came as, and which of its fragments get their routing acks when it opens.
    pub(crate) frags: ([u8; 8], Acked),
    /// The tag of the envelope that completed it.
    pub(crate) tag: u64,
    pub(crate) arrived_ms: u64,
    /// The account of the bound link its last fragment came on (`deliver_from`); `None` when no bound link
    /// brought it. Only stored: the share is counted by the places (`SetupPlace`).
    #[cfg_attr(not(feature = "store"), allow(dead_code))]
    pub(crate) via: Option<[u8; 32]>,
}

/// A place that a setup takes for `HISTORY_RESUME`: every one whose identity block opened and that
/// gave no session, whatever the reason and whoever it says it is from (M5a §2.5). If only those in
/// a contact's name took one, whoever fills the places would see who is a contact here. Not stored:
/// after a restart none is taken.
struct SetupPlace {
    setup_id: [u8; 16],
    /// Of the account and the device that it claims: one place for each pair.
    pair: [u8; 32],
    via: Option<[u8; 32]>,
    at_ms: u64,
}

/// A content object of an unproven session (M1a §6.9), kept until the claim is proven. Stored as a
/// sealed `held_content` row.
pub(crate) struct HeldContent {
    pub(crate) session: [u8; 16],
    /// Its place in the order of arrival.
    pub(crate) n: u64,
    pub(crate) sender_device: [u8; 16],
    pub(crate) direct: bool,
    pub(crate) from_peer: bool,
    #[cfg_attr(not(feature = "store"), allow(dead_code))]
    pub(crate) arrived_ms: u64,
    pub(crate) content: zeroize::Zeroizing<Vec<u8>>,
}

/// What `hold_setup` did with a setup.
enum Hold {
    Held,
    /// Not an account to hold for (not known, or blocked): `UnknownInitiator`, as before.
    NotKnown,
    /// A cap is full, or its (account, device) already holds another setup: `HoldFull`.
    Full,
}

/// What this device keeps of its sessions with one peer device (M1b §3.7).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Numbers {
    /// The highest number of any session with it, this device's or the peer's (rule 1).
    pub(crate) highest: u64,
    /// The peer forgot a session: the next envelope to it goes in a new one (rule 7).
    pub(crate) renew: bool,
}

/// A setup to an own device whose copy is due ([`Device::own_setups_due`]).
pub struct OwnSetupDue {
    /// Its session.
    pub session: [u8; 16],
    /// When it was made and first went.
    pub made_ms: u64,
    /// The session is the one this device sends in.
    pub in_use: bool,
    /// Its first fragment, to find it in the outbox.
    pub piece: [u8; ENVELOPE_LEN],
}

pub struct Device {
    pub account: [u8; 32],
    pub device_id: [u8; 16],
    pub(crate) dik: XWingSecretKey,
    pub(crate) spk_id: u32,
    pub(crate) spk: XwhSecretKey,
    /// The signed prekeys before the current one whose seeds are still held, each in its grace
    /// (M1a §5.4): setups made with them by contacts that have not yet received a newer record
    /// still open. Usually one; more after a clock that once ran fast, when a prekey contacts
    /// refused sits between the current one and the one they still use (reviewer, upkeep 3). The
    /// driver sets them from the store (`set_prekeys`); not serialised.
    pub(crate) prev_spks: Vec<(u32, XwhSecretKey)>,
    /// Invite pre-shared keys by prekey id (harness: invite mode uses the SPK as invite prekey).
    pub psk: HashMap<u32, SecretBytes<32>>,
    pub known: Vec<Known>,
    pub sessions: Vec<Session>,
    /// Own devices with a setup whose copy is due (§3.7 rule 4). In memory: the next send or tick
    /// marks one again. The node sends the same bytes again only under the tag they went under, and
    /// starts a new session otherwise (M5a §4.1): no bytes a carrier can read ever go under two tags
    /// (orch, issue #1, 7976020374).
    pub setup_due: BTreeSet<[u8; 16]>,
    /// Setup bytes of sessions this device initiated, for re-sends (§3.7 rule 4).
    pub(crate) setups: HashMap<[u8; 16], Vec<u8>>,
    /// `BLAKE3(envelope)[0..16]` → time it was consumed (§6.3; purged at `tick`, Q-R3).
    pub(crate) seen_env: BTreeMap<[u8; 16], u64>,
    /// Of some of these: the ack secret that is still to be given (`ack_used`).
    late_acks: BTreeMap<[u8; 16], SecretBytes<16>>,
    /// The envelopes of the acks given since the last `take_rows`, by their tag.
    acks_of: Vec<(u64, [u8; 16])>,
    /// Not stored.
    setup_places: Vec<SetupPlace>,
    pub(crate) seen_setup: BTreeSet<[u8; 16]>,
    /// Setups held until their account's manifest lists the claimed device (M5a §2.5): one per
    /// (account, device), at most `SETUP_HOLD_MAX` in all and `SETUP_HOLD_PER_SENDER` per sending
    /// link's account, each for at most `HISTORY_RESUME`. Rows (`held_setup`), not in the blob.
    pub(crate) held_setups: Vec<HeldSetup>,
    /// Who brought the envelope being delivered (`deliver_on`).
    pub(crate) via: Bringer,
    /// M1b §3.7 rule 2: the sessions whose peer device sent its newest message in another session,
    /// with the days counted since ([`Device::count_quiet_day`]). A session leaves it when a
    /// message comes in it. Stored in the session's row (`quiet_days`), not in the blob.
    pub(crate) quiet: BTreeMap<[u8; 16], u32>,
    /// The tick that last counted a day on `quiet` (`session_day`, one row).
    pub(crate) quiet_day_ms: Option<u64>,
    /// M1b §3.7 rules 1 and 7, per peer device (`session_number` rows): what outlives its sessions,
    /// but not the contact.
    pub(crate) numbers: BTreeMap<([u8; 32], [u8; 16]), Numbers>,
    pub(crate) hints: HashMap<[u8; 8], [u8; 16]>,
    /// M1a §6.9: the accounts of unproven sessions, each with the account it claims to be. Such a
    /// session stands under an account id of its own, so it has no part in anything of the claimed
    /// account. From it only a manifest is taken, and a link binding (for that id); the rest is kept
    /// in `held_content` until [`Device::prove`]. Set by the driver from the store
    /// ([`Device::set_unproven`]); not serialised. A session missing here would still be apart.
    pub(crate) unproven: BTreeMap<[u8; 32], [u8; 32]>,
    pub(crate) held_content: Vec<HeldContent>,
    pub(crate) held: Vec<HeldEnvelope>,
    /// The objects of which fragments are still missing (§6.4).
    pub(crate) pending: Pending,
    /// Held content chunks by `content_id` (§6.6).
    pub(crate) chunks: BTreeMap<[u8; 16], HeldChunks>,
    pub(crate) pointers: BTreeMap<[u8; 16], PendingPointer>,
    /// Something left a hold or a pointer came since the last `take_made_room`. Not stored, so set
    /// at a start: a stop may have come in between.
    made_room: bool,
    /// The last envelope completed a setup that opened (`setup_opened`). Not stored.
    setup_opened: bool,
    pub graphs: BTreeMap<[u8; 32], Graph>,
    /// Conversations whose order changed since the last `take_changed`.
    changed: BTreeSet<[u8; 32]>,
    /// Envelopes decrypted (for statistics and tests).
    pub decrypted: u64,
    /// Blocked accounts (M1a §8.5): their messages are dropped after decryption and before
    /// anything is stored.
    pub blocked: BTreeSet<[u8; 32]>,
    /// M5a §3.4: this device is leaving its account and takes nothing new from others any more: a
    /// message or a session set-up that isn't of the own account is `refused` with nothing changed
    /// and no ack, so its sender keeps it. A content whose pointer was taken before still
    /// completes. Set by the driver; not serialised.
    pub own_only: bool,
    /// M5a §4.5 rule A: contact devices that a forward may name besides those of the contacts'
    /// current manifests: the devices of the manifests this device got with its link, which a
    /// newer manifest has dropped since. Set by the driver from the store; not serialised.
    pub link_devices: BTreeSet<([u8; 32], [u8; 16])>,
    /// Contacts whose manifest is not here, so that `known` has no device of them (a restore brings
    /// them so, M5a §6.3). Their setups are held like any contact's new device's. Set by the driver
    /// from the store; not serialised.
    pub no_manifest: BTreeSet<[u8; 32]>,
    /// When a setup last claimed a device that its account's manifest does not list, for each account
    /// that setups are held for ([`Self::held_senders`]). In memory only.
    unlisted: BTreeMap<[u8; 32], u64>,
    /// The groups of this device, their members' devices, and what each was told (M5b). Set by the
    /// driver ([`Device::set_groups`], [`Device::set_member_devices`]) at a start before anything is
    /// delivered, like the blocklist: a session with a member is otherwise like any other. Not
    /// serialised.
    pub(crate) groups: Groups,
    /// Messages dropped because of the blocklist.
    pub dropped_blocked: u64,
    /// Message rows whose content did not decode at the last `store::load`, loaded without
    /// parents (z1; counted so that it is noticed). Not serialised.
    pub unreadable_rows: u64,
    /// Tests only: no new session after a long silence (§3.7 rule 5). A script of §13 with
    /// `rule5 off` tests the skip limit itself, which the rule never lets a session reach.
    #[cfg(feature = "testkit")]
    pub no_renewal: bool,
    /// Tests only: how far the clock is off that a new session's number comes from (§3.7 rule 1),
    /// in ms. Everything else keeps to the time it is given.
    #[cfg(feature = "testkit")]
    pub number_clock_ms: i64,
    /// Row changes not yet taken by the driver (M1-review D9): the graph and `seen_envelope` are
    /// stored as rows, not in the `engine_state` blob. Not serialised.
    pub(crate) rows: Vec<RowChange>,
    /// Fingerprints of the row-stored items as last committed (M3 decision 7): `store::commit`
    /// writes only items whose encoding changed. Not serialised.
    #[cfg_attr(not(feature = "store"), allow(dead_code))]
    pub(crate) committed: Committed,
}

/// What the last commit wrote, by key: BLAKE3 of each item's encoding.
#[derive(Default)]
#[cfg_attr(not(feature = "store"), allow(dead_code))]
pub(crate) struct Committed {
    pub(crate) sessions: HashMap<[u8; 16], [u8; 32]>,
    pub(crate) quiet_day_ms: Option<u64>,
    pub(crate) numbers: BTreeMap<([u8; 32], [u8; 16]), Numbers>,
    pub(crate) held: BTreeSet<[u8; 16]>,
    /// By envelope hash; what is stored of the tags they came under.
    pub(crate) fragments: HashMap<[u8; 16], Vec<u8>>,
    /// By envelope hash.
    pub(crate) chunks: BTreeSet<[u8; 16]>,
    /// With `fresh_ms`.
    pub(crate) pointers: BTreeMap<[u8; 16], u64>,
    pub(crate) seen_setup: BTreeSet<[u8; 16]>,
    pub(crate) held_setups: BTreeSet<[u8; 16]>,
    pub(crate) held_content: BTreeSet<([u8; 16], u64)>,
}

/// A change to the row-stored part of the device (M1-review D9), taken by the driver with
/// [`Device::take_rows`] and written in the same transaction as the engine state.
#[derive(Debug)]
pub enum RowChange {
    /// A message entered the graph of the conversation with `conv` (a peer account).
    Message { conv: [u8; 32], id: [u8; 8], node: Node },
    /// An envelope hash entered `seen_envelope` at `at_ms`.
    Seen { hash: [u8; 16], at_ms: u64 },
    /// An envelope hash was purged from `seen_envelope` (`tick`).
    SeenGone { hash: [u8; 16] },
    /// A seen envelope's ack secret, which no bundle had a use for yet (§6.7), or `None` once one had.
    LateAck { hash: [u8; 16], ack: Option<SecretBytes<16>> },
}

/// §13.5 (D2): the records of one decryption, then its `RECV`, then the `MSG`s it delivered.
fn recv_then_msgs(ev: &mut Vec<Event>, tmp: Vec<Event>, recv: Event) {
    let (msgs, rest): (Vec<Event>, Vec<Event>) = tmp.into_iter().partition(|e| matches!(e, Event::Msg { .. }));
    ev.extend(rest);
    ev.push(recv);
    ev.extend(msgs);
}

pub(crate) fn envelope_hash(env: &[u8]) -> [u8; 16] {
    let mut h = [0u8; 16];
    h.copy_from_slice(&hash(env)[..16]);
    h
}

/// Whether content object `c` waits when it comes in an unproven session: all but a manifest and a
/// link binding. One that does not decode is as good as none.
fn kept_back(c: &[u8]) -> bool {
    ContentObject::decode(c).is_ok_and(|o| !matches!(o.ctype, ctype::MANIFEST | ctype::LINK_BINDING))
}

/// The data of `c`, if it is the chunk its place says under content key `k_c` (§7.3).
fn open_chunk(k_c: &SecretBytes<32>, c: &ContentChunk) -> Option<Vec<u8>> {
    let mut nonce = [0u8; 12];
    nonce[8..].copy_from_slice(&u32::from(c.index).to_be_bytes());
    aead_open(k_c, &nonce, &c.aad(), &c.sealed[..]).ok()
}

struct BKeys<'a> {
    d: &'a Device,
    /// Whom the setup says it is from, once its identity block is open.
    claim: Cell<Option<([u8; 32], [u8; 16])>>,
}
impl SetupKeysB for BKeys<'_> {
    fn prekey(&self, id: u32) -> Option<(XwhSecretKey, XwhPublicKey)> {
        let k = if id == self.d.spk_id {
            &self.d.spk
        } else {
            self.d.prev_spks.iter().find(|(pid, _)| *pid == id).map(|(_, k)| k)?
        };
        let s = XwhSecretKey::from_seed(SecretBytes::from_array(*k.expose_seed()));
        let p = s.public_key();
        Some((s, p))
    }
    fn dik(&self) -> &XWingSecretKey {
        &self.d.dik
    }
    fn initiator_dik(&self, account: &[u8; 32], device: &[u8; 16]) -> Option<XWingPublicKey> {
        self.claim.set(Some((*account, *device)));
        self.d.known_device(account, device).map(|k| k.dik_pub.clone())
    }
    fn own_account(&self) -> [u8; 32] {
        self.d.account
    }
    fn own_device(&self) -> [u8; 16] {
        self.d.device_id
    }
}

/// What a pointer says of content sealed as chunks (M1b §7).
struct Pointer {
    ck: SecretBytes<32>,
    content_hash: [u8; 32],
    content_len: u32,
    count: u16,
}

/// Seals `bytes` as chunks under a new `ck` (M1b §7) and emits them to `to`, or with `None` for
/// every device of the peer account.
fn seal_chunks(bytes: &[u8], to: Option<To>, rng: &mut dyn CryptoRng, ev: &mut Vec<Event>) -> Result<Pointer, SessionError> {
    let ck = SecretBytes::<32>::random(rng);
    ev.push(Event::Key("ck".into(), ck.expose_secret().to_vec()));
    let k_c: SecretBytes<32> = derive_key(&SESSION_CONTENT, ck.expose_secret());
    let cid = *derive_key::<16>(&SESSION_CONTENT_ID, ck.expose_secret()).expose_secret();
    let count = u16::try_from(bytes.len().div_ceil(CONTENT_CHUNK_DATA_LEN)).map_err(|_| SessionError::TooLarge)?;
    for (i, part) in bytes.chunks(CONTENT_CHUNK_DATA_LEN).enumerate() {
        let mut data = zeroize::Zeroizing::new(vec![0u8; CONTENT_CHUNK_DATA_LEN]);
        data[..part.len()].copy_from_slice(part);
        let mut chunk = ContentChunk { content_id: cid, index: i as u16, count, sealed: Box::new([0u8; CONTENT_CHUNK_DATA_LEN + 16]) };
        let mut nonce = [0u8; 12];
        nonce[8..].copy_from_slice(&(i as u32).to_be_bytes());
        let sealed = aead_seal(&k_c, &nonce, &chunk.aad(), &data);
        chunk.sealed.copy_from_slice(&sealed);
        ev.push(Event::Emit { envelope: Envelope::Chunk(chunk).encode()?, to });
    }
    Ok(Pointer { ck, content_hash: hash(bytes), content_len: bytes.len() as u32, count })
}

impl Device {
    pub fn new(account: [u8; 32], device_id: [u8; 16], dik: XWingSecretKey, spk_id: u32, spk: XwhSecretKey) -> Self {
        Self {
            account,
            device_id,
            dik,
            spk_id,
            spk,
            prev_spks: Vec::new(),
            psk: HashMap::new(),
            known: Vec::new(),
            sessions: Vec::new(),
            setup_due: BTreeSet::new(),
            setups: HashMap::new(),
            seen_env: BTreeMap::new(),
            late_acks: BTreeMap::new(),
            acks_of: Vec::new(),
            setup_places: Vec::new(),
            seen_setup: BTreeSet::new(),
            held_setups: Vec::new(),
            via: Bringer::Unknown,
            quiet: BTreeMap::new(),
            quiet_day_ms: None,
            numbers: BTreeMap::new(),
            hints: HashMap::new(),
            unproven: BTreeMap::new(),
            held_content: Vec::new(),
            held: Vec::new(),
            pending: Pending::default(),
            chunks: BTreeMap::new(),
            pointers: BTreeMap::new(),
            made_room: true,
            setup_opened: false,
            graphs: BTreeMap::new(),
            changed: BTreeSet::new(),
            decrypted: 0,
            own_only: false,
            blocked: BTreeSet::new(),
            link_devices: BTreeSet::new(),
            no_manifest: BTreeSet::new(),
            unlisted: BTreeMap::new(),
            groups: Groups::default(),
            dropped_blocked: 0,
            unreadable_rows: 0,
            #[cfg(feature = "testkit")]
            no_renewal: false,
            #[cfg(feature = "testkit")]
            number_clock_ms: 0,
            rows: Vec::new(),
            committed: Committed::default(),
        }
    }

    pub fn dik_public(&self) -> XWingPublicKey {
        self.dik.public_key()
    }
    pub fn spk_public(&self) -> (u32, XwhPublicKey) {
        (self.spk_id, self.spk.public_key())
    }

    /// The device's signed prekeys after a rotation or at load (M1a §5.4): the current one, and
    /// every earlier one whose seed the store still holds (each in its grace). A setup naming one
    /// of them opens; one naming any other fails. `seen_setup` keeps every accepted setup, so
    /// none is accepted twice.
    pub fn set_prekeys(&mut self, current: (u32, XwhSecretKey), previous: Vec<(u32, XwhSecretKey)>) {
        (self.spk_id, self.spk) = current;
        let cur = self.spk_id;
        self.prev_spks = previous.into_iter().filter(|(id, _)| *id != cur).collect();
    }

    /// `session_tick` (M1b §5.9, §6.3–§6.6, Q-R3). Every time limit is applied here and only here
    /// (no lazy check elsewhere); an entry goes when `now − stored > limit`:
    /// skipped keys and unsealed post-quantum receive chains (30 d), `seen_envelope` entries
    /// (30 d), held envelopes, fragments and held chunks (72 h).
    /// Drops the kept setup messages of sessions whose setup never goes again (or that are gone): a
    /// setup is kept only to re-send it until the peer answers (M3 benchmark finding: they were
    /// never removed, so the `engine_state` rest grew by about 2.8 KB per contact).
    pub fn prune_setups(&mut self) {
        let sessions = &self.sessions;
        self.setups.retain(|sid, _| sessions.iter().any(|s| s.id == *sid && s.wants_copies()));
    }

    /// The driver's tick: counts days, deletes what has run out, and returns the copies of setups
    /// that go by themselves (M1b §3.7 rule 4), for the caller to send.
    pub fn tick(&mut self, now_ms: u64, rng: &mut dyn CryptoRng) -> Vec<Event> {
        self.count_quiet_day(now_ms);
        self.retire_quiet_sessions();
        self.prune_setups();
        let life = hp_wire::consts::SKIPPED_KEY_LIFETIME.as_millis() as u64;
        let alive = |t: u64, limit: u64| now_ms.saturating_sub(t) <= limit;
        let ids: Vec<[u8; 16]> = self.sessions.iter().map(|s| s.id).collect();
        for s in self.sessions.iter_mut() {
            s.ec.skipped.retain(|_, (_, t)| alive(*t, life));
            s.spqr.skipped.retain(|_, (_, t)| alive(*t, life));
            let (re, se) = (s.spqr.receiving_epoch, s.spqr.sending_epoch);
            for (e, c) in s.spqr.chains.iter_mut() {
                // only an unsealed chain (§5.9), one of an epoch before the receiving one. A
                // later one has no message yet, and the peer's next one may need it
                if *e < re
                    && *e != se
                    && let Some(r) = &c.recv
                    && !alive(r.last_used_ms, life)
                {
                    c.recv = None;
                }
            }
        }
        for id in ids {
            self.reindex(id);
        }
        let gone: Vec<[u8; 16]> = self.seen_env.iter().filter(|(_, t)| !alive(**t, life)).map(|(h, _)| *h).collect();
        for h in gone {
            self.seen_env.remove(&h);
            self.late_acks.remove(&h);
            self.rows.push(RowChange::SeenGone { hash: h });
        }
        let held_life = BUNDLE_MAX_LIFETIME.as_millis() as u64;
        // an envelope that no session opened in time leaves `seen_envelope` too: a copy of its bundle
        // may still come once its session is there (§6.5)
        let over: Vec<[u8; 16]> = self.held.iter().filter(|h| !alive(h.at_ms, held_life)).map(|h| envelope_hash(&h.env[..])).collect();
        self.held.retain(|h| alive(h.at_ms, held_life));
        self.made_room |= !over.is_empty();
        for h in over {
            self.unsee_hash(h);
        }
        // an object that never completed: its fragments leave `seen_envelope`, or a copy sent later,
        // byte for byte the same, would be a duplicate and never complete either
        self.pending.expire(now_ms);
        self.settle_pending();
        // chunks without their pointer; with it, all of the content goes once nothing new of it can
        // come any more
        let old: Vec<[u8; 16]> = self.chunks.iter().filter(|(k, c)| !self.pointers.contains_key(*k) && !alive(c.arrived_ms, held_life)).map(|(k, _)| *k).collect();
        let life = BUNDLE_MAX_LIFETIME_MAILBOX.as_millis() as u64;
        let over: Vec<[u8; 16]> = self.pointers.iter().filter(|(_, p)| !alive(p.fresh_ms, life)).map(|(k, _)| *k).collect();
        for k in old.into_iter().chain(over) {
            self.drop_content(&k);
        }
        self.expire_held_setups(now_ms);
        self.copies_alone(now_ms, rng)
    }

    /// A message was decrypted in session `sid` (M1b §3.7 rule 2): its peer device uses it, so no
    /// day counts on it any more, and from now on days count on the device's other sessions.
    fn heard_in(&mut self, sid: &[u8; 16]) {
        self.quiet.remove(sid);
        let Some(s) = self.sessions.iter().find(|s| &s.id == sid) else { return };
        let (acc, dev) = (s.peer_account, s.peer_device);
        for o in self.sessions.iter().filter(|o| &o.id != sid && o.peer_account == acc && o.peer_device == dev) {
            self.quiet.entry(o.id).or_insert(0);
        }
    }

    /// Counts a day on every quiet or leaving session, at most one a day, as the forwarding windows of M5a
    /// §4.5 do: at the first tick a day after the one that last counted; a clock read earlier than
    /// that tick moves it back and counts nothing. So a clock that jumps ahead counts one day, and
    /// a device that was off counts one when it starts.
    fn count_quiet_day(&mut self, now_ms: u64) {
        match self.quiet_day_ms {
            Some(last) if now_ms >= last && now_ms - last < DAY_MS => return,
            Some(last) if now_ms >= last => {
                // a session the peer seems to have forgotten may be the one it still sends in, until
                // it was heard in a greater one: no day counts on its leaving before
                let waits: Vec<[u8; 16]> = self.sessions.iter().filter(|s| s.forgotten && !self.superseded(s)).map(|s| s.id).collect();
                for d in self.quiet.values_mut().chain(self.sessions.iter_mut().filter(|s| !waits.contains(&s.id)).filter_map(|s| s.leaving.as_mut())) {
                    *d = d.saturating_add(1);
                }
            }
            _ => {}
        }
        self.quiet_day_ms = Some(now_ms);
    }

    /// M1b §3.7 rule 2: a session is retired once more than `SESSION_RETIRE_AFTER` in days was
    /// counted on it, and deleted after `SKIPPED_KEY_LIFETIME` in days (more than, since the first
    /// day counted may have been a part of one). Never the session this device sends in to that
    /// peer device, and so never the only one. Rule 3: one that is leaving goes once
    /// `BUNDLE_MAX_LIFETIME` was counted on its own count, and one that the peer has forgotten also by
    /// the days of rule 2, since its own count may never start.
    fn retire_quiet_sessions(&mut self) {
        let days = |d: core::time::Duration| (d.as_millis() as u64 / DAY_MS) as u32;
        let (leave, retire, delete) = (days(BUNDLE_MAX_LIFETIME), days(SESSION_RETIRE_AFTER), days(SKIPPED_KEY_LIFETIME));
        let ids: Vec<[u8; 16]> = self.sessions.iter().map(|s| s.id).collect();
        self.quiet.retain(|id, _| ids.contains(id));
        for id in ids {
            let Some(i) = self.sessions.iter().position(|s| s.id == id) else { continue };
            let s = &self.sessions[i];
            if let Some(d) = s.leaving {
                if d > leave || self.quiet.get(&id).is_some_and(|q| *q > delete) {
                    self.remove_session(&id);
                }
                continue;
            }
            let d = self.quiet.get(&id).copied().unwrap_or(0);
            if d <= retire || self.active_session(&s.peer_account, &s.peer_device) == Some(id) {
                continue;
            }
            if d > delete {
                self.remove_session(&id);
            } else {
                self.sessions[i].status = Status::Retired;
            }
        }
    }

    /// The peer was heard in a greater session, one that it hasn't forgotten.
    fn superseded(&self, s: &Session) -> bool {
        self.sessions.iter().any(|o| o.peer_account == s.peer_account && o.peer_device == s.peer_device && o.received_any && !o.forgotten && o.rank() > s.rank())
    }

    /// Deletes a session, with what belongs to it alone.
    pub(crate) fn remove_session(&mut self, id: &[u8; 16]) {
        self.sessions.retain(|s| &s.id != id);
        self.quiet.remove(id);
        self.setups.remove(id);
        self.hints.retain(|_, v| v != id);
    }

    /// The accounts whose manifest did not list the device of a setup, and when the last such setup
    /// arrived (M5a §6.3, case d: the account's beacon says whether the device is one of its own). One
    /// that found no place counts too: a false claim may have taken it.
    pub fn held_senders(&self) -> Vec<([u8; 32], u64)> {
        let mut last = self.unlisted.clone();
        for h in &self.held_setups {
            let t = last.entry(h.account).or_default();
            *t = (*t).max(h.arrived_ms);
        }
        last.into_iter().collect()
    }

    /// Drops the held setups older than `HISTORY_RESUME` (M5a §2.5).
    fn expire_held_setups(&mut self, now_ms: u64) {
        let life = HISTORY_RESUME.as_millis() as u64;
        self.unlisted.retain(|_, t| now_ms.saturating_sub(*t) <= life);
        self.drop_held_setups(|h| now_ms.saturating_sub(h.arrived_ms) > life);
    }

    /// Drops the held setups `gone` names. None of them opened, so each one's fragments leave
    /// `seen_envelope`: sent again, byte for byte, it completes and is judged again (issue #1,
    /// 7808478619 point 2).
    fn drop_held_setups(&mut self, gone: impl Fn(&HeldSetup) -> bool) {
        let (out, keep): (Vec<HeldSetup>, Vec<HeldSetup>) = core::mem::take(&mut self.held_setups).into_iter().partition(|h| gone(h));
        self.held_setups = keep;
        for h in out {
            self.unsee(ETYPE_SETUP, &h.setup);
        }
    }

    /// Removes the fragments of an object that completed but did not open from `seen_envelope`
    /// (issue #1, 7808478619 point 2). `fragment` gives exactly the envelopes it came in again: a
    /// fragment's bytes depend only on the object. Without this, a re-send of the same setup (the
    /// sender's `SETUP_RESEND`) is a duplicate, fragment by fragment, and never completes.
    fn unsee(&mut self, obj_type: u8, obj: &[u8]) {
        let Ok(envs) = fragment(obj_type, obj) else { return };
        for e in envs {
            self.unsee_envelope(&e);
        }
    }

    /// The fragments of an object that opened only now: a copy of one takes no place any more.
    fn see(&mut self, obj_type: u8, obj: &[u8], now_ms: u64) {
        let Ok(envs) = fragment(obj_type, obj) else { return };
        for e in envs {
            let h = envelope_hash(&e);
            if let std::collections::btree_map::Entry::Vacant(v) = self.seen_env.entry(h) {
                v.insert(now_ms);
                self.rows.push(RowChange::Seen { hash: h, at_ms: now_ms });
            }
        }
    }

    fn unsee_envelope(&mut self, env: &[u8; ENVELOPE_LEN]) {
        self.unsee_hash(envelope_hash(env));
    }

    /// M1b §6.7: the ack given with `tag` (`Event::Ack`) was of use to its bundle, or it wasn't: somebody
    /// who carried the envelope had put it into a bundle of its own, or it opened only later than it
    /// came. Then the first copy that comes in a bundle with a use for it gets it.
    pub fn ack_used(&mut self, tag: u64, ack: &[u8; 16], used: bool) {
        let Some((_, h)) = self.acks_of.iter().find(|(t, _)| *t == tag).copied() else { return };
        if used && self.late_acks.remove(&h).is_some() {
            self.rows.push(RowChange::LateAck { hash: h, ack: None });
        } else if !used && self.late_acks.insert(h, SecretBytes::from_array(*ack)).is_none() {
            self.rows.push(RowChange::LateAck { hash: h, ack: Some(SecretBytes::from_array(*ack)) });
        }
    }

    /// Restores a stored ack that is still to be given (loading).
    #[cfg(feature = "store")]
    pub(crate) fn restore_late_ack(&mut self, hash: [u8; 16], ack: SecretBytes<16>) {
        self.late_acks.insert(hash, ack);
    }

    fn unsee_hash(&mut self, h: [u8; 16]) {
        self.late_acks.remove(&h);
        if self.seen_env.remove(&h).is_some() {
            self.rows.push(RowChange::SeenGone { hash: h });
        }
    }

    /// Blocks an account: its sessions are deleted and any later message from it is dropped
    /// after decryption, before storage (M1a §8.5).
    pub fn block(&mut self, account: [u8; 32]) {
        self.blocked.insert(account);
        let gone: Vec<[u8; 16]> = self.sessions.iter().filter(|s| s.peer_account == account).map(|s| s.id).collect();
        self.sessions.retain(|s| s.peer_account != account);
        self.numbers.retain(|(a, _), _| *a != account);
        self.hints.retain(|_, v| !gone.contains(v));
        self.drop_contents(|p| p.sender_account == account);
        self.drop_held_setups(|h| h.account == account);
    }

    /// Tests only: every session and what is known of the peers' numbers goes, as when each contact is
    /// removed and added again. What waits for a session, and what was seen, stays.
    #[cfg(feature = "testkit")]
    pub fn forget_sessions(&mut self) {
        for id in self.sessions.iter().map(|s| s.id).collect::<Vec<_>>() {
            self.remove_session(&id);
        }
        self.numbers.clear();
    }

    /// M5a §3.2: a device revoked from its account's manifest (an own device or a contact's).
    /// Its sessions, held setups and pending pointers go, and it leaves `known`, so nothing more
    /// is sent to it and an envelope it sends later opens in no session. The sessions are deleted,
    /// not retired, because `on_ratchet` tries every session, a retired one too (as `block` does);
    /// `commit_rows` then deletes their rows, and `hp-identity` deletes the device's other stored
    /// rows in the same revocation.
    pub fn forget_device(&mut self, account: &[u8; 32], device: &[u8; 16]) {
        let gone: Vec<[u8; 16]> = self.sessions.iter().filter(|s| &s.peer_account == account && &s.peer_device == device).map(|s| s.id).collect();
        self.sessions.retain(|s| !(&s.peer_account == account && &s.peer_device == device));
        self.numbers.remove(&(*account, *device));
        self.hints.retain(|_, v| !gone.contains(v));
        for id in &gone {
            self.setups.remove(id);
        }
        self.drop_contents(|p| &p.sender_account == account && &p.sender_device == device);
        self.drop_held_setups(|h| &h.account == account && &h.device == device);
        self.known.retain(|k| !(&k.account == account && &k.device_id == device));
        self.groups.forget_device(account, device);
    }

    /// The highest number of any session with a peer device (M1b §3.7 rule 1); 0 for none. For
    /// tests and tools.
    pub fn highest_number(&self, account: &[u8; 32], device: &[u8; 16]) -> u64 {
        self.numbers.get(&(*account, *device)).map_or(0, |n| n.highest)
    }

    /// Tests only: as after a session with this number (a crafted setup can have one far ahead).
    #[cfg(feature = "testkit")]
    pub fn set_highest_number(&mut self, account: &[u8; 32], device: &[u8; 16], highest: u64) {
        self.numbers.entry((*account, *device)).or_default().highest = highest;
    }

    /// A contact that was removed (M1a §6.9, M5a §4.2): every session with `account` goes but the
    /// one whose setup is `keep` (a join under way by a new invite of it), and so do the
    /// numbers of its devices (M1b §3.7 rule 1) but that join's, its pending pointers, every held
    /// setup of it ([`Self::forget_held_setups`]) and its place in `known`, where the caller puts the
    /// inviter of such a join back from the store.
    pub fn forget_account(&mut self, account: &[u8; 32], keep: Option<&[u8; 16]>) {
        let gone: Vec<[u8; 16]> = self.sessions.iter().filter(|s| &s.peer_account == account && Some(&s.setup_id) != keep).map(|s| s.id).collect();
        self.sessions.retain(|s| !gone.contains(&s.id));
        let sessions = &self.sessions;
        self.numbers.retain(|(a, d), _| a != account || sessions.iter().any(|s| &s.peer_account == a && &s.peer_device == d));
        self.hints.retain(|_, v| !gone.contains(v));
        for id in &gone {
            self.setups.remove(id);
        }
        self.drop_contents(|p| &p.sender_account == account);
        self.forget_held_setups(account);
        self.held_content.retain(|h| !gone.contains(&h.session));
        // an unproven contact's conversation is only its own (the store deleted it with it)
        if self.unproven.remove(account).is_some_and(|claimed| &claimed != account) {
            self.graphs.remove(account);
            self.changed.remove(account);
            self.rows.retain(|r| !matches!(r, RowChange::Message { conv, .. } if conv == account));
        }
        self.known.retain(|k| &k.account != account);
    }

    /// Drops every held setup of `account` (M5a §2.5), for a contact that was removed. By account,
    /// since a held setup's device has no session here by which to find it. Their fragments leave
    /// `seen_envelope`, as for any setup that did not open; `seen_setup` keeps every one that did.
    pub fn forget_held_setups(&mut self, account: &[u8; 32]) {
        self.drop_held_setups(|h| &h.account == account);
    }

    /// The session id this device would send in to a peer device (tests of §3.7, C5).
    pub fn active_session(&self, account: &[u8; 32], device: &[u8; 16]) -> Option<[u8; 16]> {
        self.active(account, device).map(|i| self.sessions[i].id)
    }

    /// Whether the next message to a peer device goes without any setup: the session in use is
    /// established and no new one is due (M1b §3.7 rules 5 to 7), and no setup of another session
    /// with that device may still go again (rule 4).
    pub fn sends_no_setup(&self, account: &[u8; 32], device: &[u8; 16]) -> bool {
        self.active(account, device).is_some_and(|i| self.sessions[i].status == Status::Established && !self.new_session_due(i))
            && !self.sessions_with(account, device).iter().any(|&i| self.sessions[i].wants_copies() && self.setups.contains_key(&self.sessions[i].id))
    }

    /// The days counted on a session since its peer device sent its newest message in another one
    /// (M1b §3.7 rule 2); `None` while it did not. For tests and tools.
    pub fn quiet_days(&self, sid: &[u8; 16]) -> Option<u32> {
        self.quiet.get(sid).copied()
    }

    /// Rebuilds the hint index of every session (after loading).
    pub(crate) fn rebuild_hints(&mut self) {
        let ids: Vec<[u8; 16]> = self.sessions.iter().map(|s| s.id).collect();
        for id in ids {
            self.reindex(id);
        }
    }

    /// Adds an established session (benchmarks, tools); same rules as a setup that completed.
    pub fn insert_session(&mut self, s: Session) {
        self.add_session(s);
    }

    /// Tries the held envelopes (§6.5) again, after a session was inserted from outside a
    /// `deliver` (M4 §15.21: an inviter's session made at acceptance opens the joiner's first
    /// messages that arrived before it). Returns the events, as `deliver` does.
    pub fn retry_held_now(&mut self, now_ms: u64, rng: &mut dyn CryptoRng) -> Vec<Event> {
        let mut ev = Vec::new();
        self.retry_held(now_ms, rng, &mut ev, 0);
        ev
    }

    /// The accounts of unproven sessions, each with the account it claims to be (M1a §6.9), as the
    /// store has them. Those no longer in it have to be proven ([`Self::prove`]) or forgotten
    /// ([`Self::forget_account`]) by the driver in the same step.
    pub fn set_unproven(&mut self, unproven: BTreeMap<[u8; 32], [u8; 32]>) {
        self.unproven = unproven;
    }

    /// The accounts of unproven sessions, each with the account it claims to be.
    pub fn unproven(&self) -> &BTreeMap<[u8; 32], [u8; 32]> {
        &self.unproven
    }

    /// Whether the unproven session under `contact` may keep `len` bytes more.
    fn held_room(&self, contact: &[u8; 32], len: usize) -> bool {
        let Some(sid) = self.sessions.iter().find(|s| &s.peer_account == contact).map(|s| s.id) else { return false };
        let sum = |of: &dyn Fn(&HeldContent) -> bool| self.held_content.iter().filter(|h| of(h)).fold((0, 0), |(n, b), h| (n + 1, b + h.content.len()));
        let ((n, b), (tn, tb)) = (sum(&|h| h.session == sid), sum(&|_| true));
        n < UNPROVEN_HELD_MAX as usize && tn < UNPROVEN_HELD_TOTAL as usize && b + len <= UNPROVEN_HELD_BYTES as usize && tb + len <= UNPROVEN_HELD_TOTAL_BYTES as usize
    }

    /// Whether device message `dm` of unproven session `sid` can be taken now: content to be kept
    /// needs room; pointers waiting for their chunks are as many as contents at most.
    fn kept_room(&self, sid: &[u8; 16], dm: &[u8]) -> bool {
        let Some(acc) = self.sessions.iter().find(|s| &s.id == sid).map(|s| s.peer_account) else { return true };
        match DeviceMessage::decode(dm).map(|m| m.body) {
            Ok(DmBody::Inline(c)) => !kept_back(&c) || self.held_room(&acc, c.len()),
            Ok(DmBody::Setup { content: Some(c), .. }) => !kept_back(&c) || self.held_room(&acc, c.len()),
            Ok(DmBody::Pointer { .. }) => self.pointers.values().filter(|p| p.conv == acc).count() < UNPROVEN_HELD_MAX as usize,
            _ => true,
        }
    }

    fn keep_back(&mut self, contact: &[u8; 32], sender_device: [u8; 16], direct: bool, from_peer: bool, content: zeroize::Zeroizing<Vec<u8>>, now_ms: u64) {
        let Some(sid) = self.sessions.iter().find(|s| &s.peer_account == contact).map(|s| s.id) else { return };
        let n = self.held_content.iter().filter(|h| h.session == sid).map(|h| h.n + 1).max().unwrap_or(0);
        self.held_content.push(HeldContent { session: sid, n, sender_device, direct, from_peer, arrived_ms: now_ms, content });
    }

    /// A manifest proved that the session under `from` is with a device of account `to` (M1a §6.9):
    /// it stands under `to` from now on, as one more session with that device, and the link
    /// bindings of its conversation under the ids they have there. What it had brought before is
    /// given out by [`Self::release_proven`].
    pub fn prove(&mut self, from: &[u8; 32], to: &[u8; 32]) {
        self.unproven.remove(from);
        if from == to {
            return;
        }
        let ids: Vec<[u8; 16]> = self.sessions.iter().filter(|s| &s.peer_account == from).map(|s| s.id).collect();
        for id in ids {
            let Some(i) = self.sessions.iter().position(|s| s.id == id) else { continue };
            let mut s = self.sessions.remove(i);
            s.peer_account = *to;
            // the rules for sessions with one device (M1b §3.7) count it from here on
            self.add_session(s);
        }
        for p in self.pointers.values_mut().filter(|p| &p.conv == from) {
            (p.conv, p.sender_account) = (*to, *to);
        }
        // `add_session` has counted the session's number for the device of `to` (M1b §3.7), and
        // what its bound link brought is that account's share now (§6.4)
        self.numbers.retain(|(a, _), _| a != from);
        self.pending.rename(from, to);
        let chunks = self.chunks.values_mut().flat_map(|h| h.parts.values_mut().flatten()).map(|c| &mut c.by);
        for by in self.held.iter_mut().map(|h| &mut h.by).chain(chunks) {
            if *by == Bringer::Account(*from) {
                *by = Bringer::Account(*to);
            }
        }
        // what found no room in the unproven session has a place now
        self.made_room = true;
        self.rows.retain(|r| !matches!(r, RowChange::Message { conv, .. } if conv == from));
        self.changed.remove(from);
        for (_, mut node) in self.graphs.remove(from).map(|g| g.nodes).unwrap_or_default() {
            if &node.sender_account == from {
                node.sender_account = *to;
            }
            let id = message_id(&node.sender_account, &node.sender_device, &node.content);
            if self.graphs.entry(*to).or_default().add(id, node.clone()) {
                self.rows.push(RowChange::Message { conv: *to, id, node });
                self.changed.insert(*to);
            }
        }
    }

    /// Gives out what sessions brought before their claim was proven, in the order it came, once
    /// they stand under their accounts; and drops what is left of sessions that are gone. After
    /// [`Self::prove`], and after a start, which may have come in between. Returns the events, as
    /// `deliver` does.
    pub fn release_proven(&mut self, now_ms: u64) -> Vec<Event> {
        let mut ev = Vec::new();
        for h in core::mem::take(&mut self.held_content) {
            let Some(acc) = self.sessions.iter().find(|s| s.id == h.session).map(|s| s.peer_account) else { continue };
            if self.unproven.contains_key(&acc) {
                self.held_content.push(h);
            } else if !self.blocked.contains(&acc) {
                self.deliver_content(acc, acc, h.sender_device, h.content, h.direct, h.from_peer, false, now_ms, &mut ev);
            }
        }
        // an object that found no room waits as its chunks, with its pointer
        let whole: Vec<[u8; 16]> = self.pointers.iter().filter(|(cid, p)| !self.unproven.contains_key(&p.conv) && self.chunks.get(*cid).is_some_and(|c| c.parts.len() >= usize::from(p.count))).map(|(cid, _)| *cid).collect();
        for cid in whole {
            self.try_content(cid, now_ms, &mut ev);
        }
        ev
    }

    /// Contents kept of unproven sessions (tests, statistics).
    pub fn held_contents(&self) -> usize {
        self.held_content.len()
    }

    /// Number of setups held until their account's manifest lists the claimed device (M5a §2.5).
    pub fn held_setups(&self) -> usize {
        self.held_setups.len()
    }

    /// M5a §2.5: after an accepted manifest changed `known`, opens each held setup whose claimed
    /// device `known` now lists, as any setup (every check of M1b §3.4 runs: prekey, identity,
    /// key confirmation, `seen_setup`), then retries the held envelopes, which the new sessions
    /// may open. A held setup whose account is no longer known (dropped, blocked) goes; one whose
    /// device is still not listed stays, until `HISTORY_RESUME` ends. One that goes without
    /// opening leaves its fragments' `seen_envelope` entries (`drop_held_setups`). Returns the
    /// events, as `deliver` does.
    pub fn open_held_setups(&mut self, now_ms: u64, rng: &mut dyn CryptoRng) -> Vec<Event> {
        self.expire_held_setups(now_ms);
        let mut ev = Vec::new();
        let mut opened = false;
        let mut unlisted = core::mem::take(&mut self.unlisted);
        unlisted.retain(|a, _| self.holds_for(a));
        self.unlisted = unlisted;
        for h in core::mem::take(&mut self.held_setups) {
            if !self.holds_for(&h.account) {
                self.unsee(ETYPE_SETUP, &h.setup);
                continue;
            }
            if self.known_device(&h.account, &h.device).is_none() {
                self.held_setups.push(h);
                continue;
            }
            let mut tmp = Vec::new();
            let r = self.on_setup(&h.setup, None, false, h.frags, h.tag, now_ms, rng, &mut tmp);
            recv_then_msgs(&mut ev, tmp, Event::Recv { tag: h.tag, result: r });
            if matches!(r, "ok" | "dup") {
                self.setup_places.retain(|p| p.setup_id != h.setup_id);
                self.see(ETYPE_SETUP, &h.setup, now_ms);
            } else {
                self.unsee(ETYPE_SETUP, &h.setup);
            }
            opened |= r == "ok";
        }
        if opened {
            self.retry_held(now_ms, rng, &mut ev, 0);
        }
        ev
    }

    /// A setup claiming an unlisted device of `account` may be held: the account is known (a
    /// contact's or the own manifest, a contact without one here, a joiner's inviter, or what an
    /// unproven session claims to be) and not blocked; or it's a member of a group.
    fn holds_for(&self, account: &[u8; 32]) -> bool {
        self.groups.has(account) || !self.blocked.contains(account) && (self.known.iter().any(|k| &k.account == account) || self.no_manifest.contains(account) || self.unproven.values().any(|a| a == account))
    }

    /// Takes a place for a setup that opened and gave no session (`SetupPlace`; caps by orch, issue
    /// #1, 7808489675, 7808579486, 7808670964): one per (account, claimed device); at most
    /// `SETUP_HOLD_MAX` in all and `SETUP_HOLD_PER_SENDER` per account of the bound link that
    /// brought it (none counted for a setup with no known sender). Whether it has one.
    fn take_setup_place(&mut self, setup_id: [u8; 16], (account, device): ([u8; 32], [u8; 16]), now_ms: u64) -> bool {
        self.expire_setup_places(now_ms);
        if self.setup_places.iter().any(|x| x.setup_id == setup_id) {
            return true;
        }
        let pair = hp_crypto::hash(&[&account[..], &device[..]].concat());
        let via = if let Bringer::Account(a) = self.via { Some(a) } else { None };
        let sender_full = via.is_some() && self.setup_places.iter().filter(|x| x.via == via).count() >= SETUP_HOLD_PER_SENDER as usize;
        if sender_full || self.setup_places.len() >= SETUP_HOLD_MAX as usize || self.setup_places.iter().any(|x| x.pair == pair) {
            return false;
        }
        self.setup_places.push(SetupPlace { setup_id, pair, via, at_ms: now_ms });
        true
    }

    fn expire_setup_places(&mut self, now_ms: u64) {
        let life = HISTORY_RESUME.as_millis() as u64;
        self.setup_places.retain(|p| now_ms.saturating_sub(p.at_ms) <= life);
    }

    /// Holds a setup (M5a §2.5), if it has a place. A setup already held is not held twice. Without a
    /// place the new one is not held and nothing held goes: made-up claims cannot push a real setup
    /// out.
    fn hold_setup(&mut self, h: HeldSetup, place: bool) -> Hold {
        if !self.holds_for(&h.account) {
            return Hold::NotKnown;
        }
        self.unlisted.insert(h.account, h.arrived_ms);
        if self.held_setups.iter().any(|x| x.setup_id == h.setup_id) {
            return Hold::Held;
        }
        if !place {
            return Hold::Full;
        }
        self.held_setups.push(h);
        Hold::Held
    }

    /// An acknowledgement (`DmBody::Ack`, M1a §6.7–§6.8) in session `sid`: the inviter's answer to
    /// an accepted request. Returns the envelope.
    pub fn send_ack(&mut self, sid: &[u8; 16], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Option<[u8; ENVELOPE_LEN]>, SessionError> {
        let Some(i) = self.sessions.iter().position(|s| s.id == *sid) else { return Ok(None) };
        let dm = DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Ack }.encode()?;
        let mut ev = Vec::new();
        let (env, _ack) = self.sessions[i].encrypt_acked(&dm, now_ms, rng, &mut Rec(&mut ev))?;
        self.reindex(*sid);
        Ok(Some(env))
    }

    /// Takes the row changes made since the last call (D9). The driver writes them in the
    /// transaction that also writes the engine state; if that transaction fails, it gives them back
    /// ([`Device::give_rows_back`]).
    pub fn take_rows(&mut self) -> Vec<RowChange> {
        self.acks_of.clear();
        core::mem::take(&mut self.rows)
    }

    /// The transaction that should have written `rows` failed: they come before what changed since.
    #[cfg(feature = "store")]
    pub(crate) fn give_rows_back(&mut self, mut rows: Vec<RowChange>) {
        rows.append(&mut self.rows);
        self.rows = rows;
    }

    /// Restores a stored graph message (loading; records no row change).
    pub fn restore_message(&mut self, conv: [u8; 32], id: [u8; 8], node: Node) {
        self.graphs.entry(conv).or_default().add(id, node);
    }

    /// The stored content object of message `id` was replaced (its text was edited, or is gone and
    /// a marker stands in for it): the graph takes it as `store::load` would at the next start, so
    /// no text stays in memory longer than in the store. Records no row change. Only an object with
    /// the same `sent_ms` and parents is taken, so the ids, the order and the gaps stay as they
    /// are; returns whether it was.
    pub fn replace_content(&mut self, conv: &[u8; 32], id: &[u8; 8], content: Vec<u8>) -> bool {
        let Some(n) = self.graphs.get_mut(conv).and_then(|g| g.nodes.get_mut(id)) else { return false };
        if !ContentObject::decode(&content).is_ok_and(|o| o.sent_ms == n.sent_ms && o.parents == n.parents) {
            return false;
        }
        zeroize::Zeroize::zeroize(&mut n.content);
        n.content = content;
        true
    }

    /// Restores a stored `seen_envelope` entry (loading; records no row change).
    pub fn restore_seen(&mut self, hash: [u8; 16], at_ms: u64) {
        self.seen_env.insert(hash, at_ms);
    }

    /// Number of `seen_envelope` entries (§6.3; statistics and tests).
    pub fn seen_envelopes(&self) -> usize {
        self.seen_env.len()
    }

    /// The session a hint points to (§6.3).
    pub fn session_for_hint(&self, hint: &[u8; 8]) -> Option<[u8; 16]> {
        self.hints.get(hint).copied()
    }

    /// Conversations whose order changed since the last call.
    pub fn take_changed(&mut self) -> Vec<[u8; 32]> {
        core::mem::take(&mut self.changed).into_iter().collect()
    }

    pub(crate) fn reindex(&mut self, sid: [u8; 16]) {
        let mut old = BTreeSet::new();
        self.hints.retain(|h, v| {
            let of = *v == sid;
            if of {
                old.insert(*h);
            }
            !of
        });
        let Some(s) = self.sessions.iter().find(|s| s.id == sid) else { return };
        let mut add = Vec::new();
        if let Some(hk) = &s.ec.hkr {
            for n in s.ec.nr..s.ec.nr.saturating_add(HINT_WINDOW) {
                add.push(hint(hk, n));
            }
        }
        if let Some(hk) = &s.ec.nhkr {
            for n in 0..HINT_WINDOW {
                add.push(hint(hk, n));
            }
        }
        for (hk, n) in s.ec.skipped.keys() {
            add.push(hint(&SecretBytes::from_array(*hk), *n));
        }
        // an envelope that found no room, and that these reach now, needs none any more (§6.3)
        self.made_room |= add.iter().any(|h| !old.contains(h));
        for h in add {
            self.hints.insert(h, sid);
        }
    }

    /// Adds a session this device started or opened (M1b §3.7).
    fn add_session(&mut self, s: Session) {
        self.made_room = true;
        let sid = s.id;
        let (acc, dev) = (s.peer_account, s.peer_device);
        let heard = s.received_any;
        let numbers = self.numbers.entry((acc, dev)).or_default();
        if s.a2b {
            numbers.renew = false;
        } else if s.number > 0 {
            // rule 7: the peer knew the number of every session it started or answered in. One above
            // its `known` it has forgotten, or this setup is an old one that comes late. The two
            // look the same, so that session leaves, and a new one brings both ends together
            for o in self.sessions.iter_mut().filter(|o| o.peer_account == acc && o.peer_device == dev) {
                if o.number > s.known && (!o.a2b || o.received_any) && !o.forgotten {
                    o.forgotten = true;
                    numbers.renew = true;
                    if o.leaving.is_none() {
                        o.leaving = Some(0);
                        o.status = Status::Retired;
                    }
                }
            }
        }
        numbers.highest = numbers.highest.max(s.number);
        self.make_room(&acc, &dev);
        self.sessions.push(s);
        if heard {
            self.heard_in(&sid);
        }
        self.one_leaves(&acc, &dev);
        self.reindex(sid);
    }

    /// The sessions with a peer device, by index.
    fn sessions_with(&self, acc: &[u8; 32], dev: &[u8; 16]) -> Vec<usize> {
        (0..self.sessions.len()).filter(|&i| &self.sessions[i].peer_account == acc && &self.sessions[i].peer_device == dev).collect()
    }

    /// M1b §3.7 rule 3: with `SESSIONS_HELD_MAX` held, a new session takes the place of one at once.
    /// Of the smallest leaving one; else of the smallest but the greatest one the peer was heard in.
    fn make_room(&mut self, acc: &[u8; 32], dev: &[u8; 16]) {
        let old = self.sessions_with(acc, dev);
        if old.len() < SESSIONS_HELD_MAX as usize {
            return;
        }
        let heard = old.iter().copied().filter(|&i| self.sessions[i].received_any && !self.sessions[i].forgotten).max_by_key(|&i| self.sessions[i].rank());
        let goes = old.into_iter().filter(|&i| Some(i) != heard).min_by_key(|&i| {
            let s = &self.sessions[i];
            (s.leaving.is_none(), s.rank())
        });
        if let Some(i) = goes {
            let id = self.sessions[i].id;
            self.remove_session(&id);
        }
    }

    /// M1b §3.7 rule 3: of three sessions with a peer device that aren't leaving, the smallest one
    /// below a session the peer was heard in starts to. It is retired, so nothing more is sent in
    /// it, but it still opens what is on its way. Not while the peer was heard in none that is
    /// greater: it may not have got those yet. Never the one in use, and a session that the peer
    /// has forgotten doesn't count as one it was heard in. Run whenever a session is added or a
    /// message opens.
    fn one_leaves(&mut self, acc: &[u8; 32], dev: &[u8; 16]) {
        let all = self.sessions_with(acc, dev);
        let stay: Vec<usize> = all.iter().copied().filter(|&i| self.sessions[i].leaving.is_none()).collect();
        if stay.len() <= SESSIONS_PER_PEER_DEVICE as usize {
            return;
        }
        let Some(heard) = all.iter().map(|&i| &self.sessions[i]).filter(|s| s.received_any && !s.forgotten).map(Session::rank).max() else { return };
        let used = self.active(acc, dev);
        if let Some(i) = stay.into_iter().filter(|&i| Some(i) != used && self.sessions[i].rank() < heard).min_by_key(|&i| self.sessions[i].rank()) {
            self.sessions[i].leaving = Some(0);
            self.sessions[i].status = Status::Retired;
        }
    }

    /// The session used to send to a peer device (§3.7 rule 1): the greatest that isn't retired.
    pub(crate) fn active(&self, acc: &[u8; 32], dev: &[u8; 16]) -> Option<usize> {
        self.sessions_with(acc, dev).into_iter().filter(|&i| self.sessions[i].status != Status::Retired && self.sessions[i].ec.cks.is_some()).max_by_key(|&i| self.sessions[i].rank())
    }

    /// The number of the next session with a peer device, and the highest one known with it before
    /// (§3.7 rule 1); `None` when there is none left (a crafted setup had one just below the limit).
    pub fn next_number(&self, acc: &[u8; 32], dev: &[u8; 16], now_ms: u64) -> Option<(u64, u64)> {
        #[cfg(feature = "testkit")]
        let now_ms = now_ms.saturating_add_signed(self.number_clock_ms);
        let known = self.numbers.get(&(*acc, *dev)).map_or(0, |n| n.highest);
        let number = known.saturating_add(1).max(now_ms / 1000);
        (number < SESSION_NUMBER_LIMIT).then_some((number, known))
    }

    /// Whether the next envelope goes in a new session rather than in `i`, the one in use: after a
    /// long silence (§3.7 rule 5), for a newer prekey (rule 6), or since the peer has forgotten one
    /// (rule 7).
    fn new_session_due(&self, i: usize) -> bool {
        let s = &self.sessions[i];
        #[cfg(feature = "testkit")]
        let long = s.due() && !self.no_renewal;
        #[cfg(not(feature = "testkit"))]
        let long = s.due();
        long || self.stale_prekey(i) || self.numbers.get(&(s.peer_account, s.peer_device)).is_some_and(|n| n.renew)
    }

    /// Rule 6: the peer never answered in session `i`, and its setup names an older prekey than the
    /// peer's newest record here. The peer may have deleted that prekey, and then opens nothing in
    /// the session.
    fn stale_prekey(&self, i: usize) -> bool {
        let s = &self.sessions[i];
        if !s.unanswered() {
            return false;
        }
        // the kept setup: its object type, then the message, whose prekey id is bytes 3..7 (§3.3)
        let Some((&ETYPE_SETUP, setup)) = self.setups.get(&s.id).and_then(|o| o.split_first()) else { return false };
        let Some(id) = setup.get(3..7).and_then(|b| <[u8; 4]>::try_from(b).ok()).map(u32::from_be_bytes) else { return false };
        self.known_device(&s.peer_account, &s.peer_device).is_some_and(|k| k.spk_id > id)
    }

    /// The session for the next envelope to a peer device, after a setup for a new one where that
    /// is due. The setup and the new session are in the same step, and so in the same commit, as
    /// the envelope. Where no setup can be made that the peer could open, the old session goes on.
    pub(crate) fn session_for(&mut self, acc: &[u8; 32], dev: &[u8; 16], now_ms: u64, rng: &mut dyn CryptoRng, ev: &mut Vec<Event>) -> Option<[u8; 16]> {
        let i = self.active(acc, dev)?;
        let old = self.sessions[i].id;
        if !self.new_session_due(i) {
            return Some(old);
        }
        // a contact request that is not accepted yet: the peer opens no other setup from here
        if self.setups.get(&old).is_some_and(|o| o.first() != Some(&ETYPE_SETUP)) {
            return Some(old);
        }
        // no record yet (id 0), or a provisional contact, whose keys here are this device's own
        let own = self.dik.public_key();
        let Some(to) = self.known_device(acc, dev).filter(|k| k.spk_id != 0 && k.dik_pub != own).cloned() else { return Some(old) };
        match self.start(&to, None, now_ms, rng) {
            Ok((id, e)) => {
                ev.extend(e);
                Some(id)
            }
            Err(_) => Some(old),
        }
    }

    /// M1b §3.7 rule 4: the setup of every session this device started that the peer hasn't answered
    /// goes again, by a count of its own, with the envelope that goes next in session `used`. Every
    /// one: the peer may use a greater session of its own by now, and what went in this one is lost
    /// if its setup never gets through.
    pub(crate) fn send_copies(&mut self, acc: &[u8; 32], dev: &[u8; 16], used: &[u8; 16], now_ms: u64, rng: &mut dyn CryptoRng, ev: &mut Vec<Event>) -> Result<(), SessionError> {
        let mut all = self.sessions_with(acc, dev);
        all.sort_by_key(|&i| self.sessions[i].rank());
        for i in all {
            let s = &mut self.sessions[i];
            let here = &s.id == used;
            if !s.copy_due(here, now_ms) || self.leave_to_the_node(i) {
                continue;
            }
            if self.push_copy(i, ev)? {
                self.sessions[i].copied(here, now_ms, rng);
            }
        }
        Ok(())
    }

    /// Rule 4: the copies whose time has come and that no envelope takes along, by peer device, the
    /// session with the smallest number first.
    fn copies_alone(&mut self, now_ms: u64, rng: &mut dyn CryptoRng) -> Vec<Event> {
        let mut all: Vec<usize> = (0..self.sessions.len()).collect();
        all.sort_by_key(|&i| (self.sessions[i].peer_account, self.sessions[i].peer_device, self.sessions[i].rank()));
        let mut ev = Vec::new();
        for i in all {
            if self.sessions[i].copy_due_alone(now_ms) && !self.leave_to_the_node(i) && self.push_copy(i, &mut ev) == Ok(true) {
                self.sessions[i].copied(false, now_ms, rng);
            }
        }
        ev
    }

    /// A copy is due in session `i`. For an own device the node decides ([`Self::setup_due`]), and
    /// this notes it; `false` for a contact's device.
    fn leave_to_the_node(&mut self, i: usize) -> bool {
        let s = &self.sessions[i];
        let own = s.peer_account == self.account;
        if own && self.setups.contains_key(&s.id) {
            self.setup_due.insert(s.peer_device);
        }
        own
    }

    /// The kept setup of session `i`, byte for byte as it went first; `false` if none is kept.
    fn push_copy(&self, i: usize, ev: &mut Vec<Event>) -> Result<bool, SessionError> {
        let s = &self.sessions[i];
        let Some((obj_type, obj)) = self.setups.get(&s.id).and_then(|o| o.split_first()) else { return Ok(false) };
        let to = To { account: s.peer_account, device: s.peer_device };
        ev.extend(fragment(*obj_type, obj)?.into_iter().map(|envelope| Event::Emit { envelope, to: Some(to) }));
        Ok(true)
    }

    /// `setup D_from D_to` / `invite_setup` (M1b §3.2, §13.4).
    pub fn setup(&mut self, to: &Known, invite: Option<(&SecretBytes<32>, &[u8; REQUEST_BODY_LEN])>, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        self.start(to, invite, now_ms, rng).map(|(_, ev)| ev)
    }

    /// `setup`, with the new session's id.
    pub(crate) fn start(&mut self, to: &Known, invite: Option<(&SecretBytes<32>, &[u8; REQUEST_BODY_LEN])>, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<([u8; 16], Vec<Event>), SessionError> {
        let mut ev = Vec::new();
        let (number, known) = self.next_number(&to.account, &to.device_id, now_ms).ok_or(SessionError::CannotSend)?;
        let st = SetupTo {
            mode: if invite.is_some() { SetupMode::Invite } else { SetupMode::Contact },
            peer_account: to.account,
            peer_device: to.device_id,
            spk_id: to.spk_id,
            spk: &to.spk_pub,
            dik_b: &to.dik_pub,
            psk: invite.map(|i| i.0),
            body: invite.map(|i| i.1),
            number,
            known,
        };
        let (sess, bytes, setup_secret) = setup::initiate_full(&self.account, &self.device_id, &self.dik, &st, None, now_ms, rng, &mut Rec(&mut ev))?;
        let (obj_type, obj) = match invite {
            None => (ETYPE_SETUP, bytes.clone()),
            Some(_) => {
                let r = ContactRequest { kind: InviteKind::SingleUse, invite_tag: [0u8; 8], work_level: 0, work_nonce: 0, postage_nonce: 0, setup: bytes.clone() };
                (ETYPE_REQUEST, r.encode()?)
            }
        };
        let oid = object_id(obj_type, &obj).ok_or(SessionError::TooLarge)?;
        for (i, f) in fragment(obj_type, &obj)?.into_iter().enumerate() {
            ev.push(Event::Emit { envelope: f, to: Some(To { account: to.account, device: to.device_id }) });
            ev.push(Event::FragmentAck { object_id: oid, index: i as u8, ack: setup::fragment_ack(&setup_secret, i as u8), slot0: None });
        }
        let id = sess.id;
        self.setups.insert(id, [&[obj_type][..], &obj].concat());
        self.add_session(sess);
        Ok((id, ev))
    }

    /// M5a §6.3, the live handshake's step 5: the setup message for contact device `to`, which goes
    /// to it over a link of its own and not in fragments. That of the session it has not answered
    /// yet, if there is one: the peer may never have got it. `None`: there is a session, and the
    /// peer has spoken in it (or it began with a contact request, which the peer has).
    ///
    /// The session is new state: the bytes may leave only after the commit that stores it. Should
    /// they get lost, the setup goes again with later messages, as every other does (§3.7 rule 4).
    pub fn setup_for_link(&mut self, to: &Known, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Option<Vec<u8>>, SessionError> {
        let kept = |d: &Self, id: &[u8; 16]| d.setups.get(id).and_then(|o| o.split_first()).filter(|(t, _)| **t == ETYPE_SETUP).map(|(_, b)| b.to_vec());
        if let Some(i) = self.active(&to.account, &to.device_id).filter(|&i| !self.new_session_due(i)) {
            let s = &self.sessions[i];
            return Ok(if s.unanswered() { kept(self, &s.id) } else { None });
        }
        let (id, _) = self.start(to, None, now_ms, rng)?;
        kept(self, &id).map(Some).ok_or(SessionError::CannotSend)
    }

    /// Opens a setup message that came whole over a link (M5a §6.3, the live handshake's step 6), as
    /// one whose last fragment has come. Nothing acknowledges it, and one of a device that this one
    /// does not know is refused, not held: its fragments may still come. `tag` is a delivery tag of
    /// the caller's.
    pub fn open_setup(&mut self, tag: u64, setup: &[u8], now_ms: u64, rng: &mut dyn CryptoRng) -> Vec<Event> {
        let (mut ev, mut tmp) = (Vec::new(), Vec::new());
        let result = self.on_setup(setup, None, false, ([0; 8], Acked::default()), tag, now_ms, rng, &mut tmp);
        recv_then_msgs(&mut ev, tmp, Event::Recv { tag, result });
        if result == "ok" {
            self.retry_held(now_ms, rng, &mut ev, tag);
        }
        ev
    }

    /// Whether contact device `device` of `account` has spoken in a session that the two still have. A
    /// setup of its own counts: it carries a first message. Then it knows this device.
    pub fn heard_from(&self, account: &[u8; 32], device: &[u8; 16]) -> bool {
        self.sessions.iter().any(|s| s.received_any && !s.forgotten && s.peer_account == *account && s.peer_device == *device)
    }

    /// `send` of a content object to an account (M1b §7.2).
    ///
    /// M5a §4.1: a `SYNC` goes to the own account only, and reaches own other devices with
    /// `conv_peer` = the own `account_id`. The account's own `MANIFEST` and `PREKEY` objects may go
    /// there too, to own other devices only (§2.5 step 5, §3.2 step 6, step 6a); nothing else goes
    /// to the own account (`WrongConversation`). A mailbox object (§5.2, §6.1) goes to the peer account's devices
    /// only. Neither enters the message graph.
    ///
    /// An object that `Content::parse` refuses is refused (`Malformed`) before anything is stored
    /// or sent: stored, it would not load at the next start (z1, Stand-in, 2026-12-16).
    pub fn send_content(&mut self, to_account: &[u8; 32], c: &ContentObject, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        Content::parse(c)?;
        self.send_parsed(to_account, c, None, now_ms, rng)
    }

    /// M5a §4.4: a `SYNC` to own device `device` only (a repair round's digest, list or rebuilt
    /// ops go to the one device in that round, not to every own device). Anything but a `SYNC` is
    /// refused (`WrongConversation`); a device not known gets nothing.
    pub fn send_sync_to(&mut self, device: &[u8; 16], c: &ContentObject, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        if c.ctype != ctype::SYNC {
            return Err(SessionError::WrongConversation);
        }
        Content::parse(c)?;
        let me = self.account;
        self.send_parsed(&me, c, Some(*device), now_ms, rng)
    }

    /// M5a §3.4: a `DELIVERED` to own device `device` only, in the own conversation: this device
    /// has stored the manifest by which `device` leaves the account. Anything but a `DELIVERED` is
    /// refused (`WrongConversation`); a device not known, or with no session, gets nothing.
    pub fn send_own_receipt(&mut self, device: &[u8; 16], c: &ContentObject, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        if c.ctype != ctype::DELIVERED {
            return Err(SessionError::WrongConversation);
        }
        Content::parse(c)?;
        let me = self.account;
        self.send_parsed(&me, c, Some(*device), now_ms, rng)
    }

    /// M5a §6.1: a mailbox object to device `device` of contact `to_account` only (backup objects
    /// travel on that device's live link; a mailbox answers the device that posted). Anything but
    /// a mailbox object, or the own account, is refused (`WrongConversation`); a device not known
    /// gets nothing.
    pub fn send_mailbox_to(&mut self, to_account: &[u8; 32], device: &[u8; 16], c: &ContentObject, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        if !is_control(c.ctype) || c.ctype == ctype::SYNC || *to_account == self.account {
            return Err(SessionError::WrongConversation);
        }
        Content::parse(c)?;
        self.send_parsed(to_account, c, Some(*device), now_ms, rng)
    }

    /// M5a §4.6: a `PAIR_KEY` to own device `device` only: the key two own devices share is for
    /// those two, so it never goes through [`Self::send_content`] or a sync op, which reach the
    /// other own devices too. Always inline (41 B). Any other type, and any device but a current
    /// own other one, is refused (`WrongConversation`).
    pub fn send_pair_key_to(&mut self, device: &[u8; 16], c: &ContentObject, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        let me = self.account;
        if c.ctype != ctype::PAIR_KEY || *device == self.device_id || !self.known.iter().any(|k| k.account == me && &k.device_id == device) {
            return Err(SessionError::WrongConversation);
        }
        Content::parse(c)?;
        let bytes = zeroize::Zeroizing::new(c.encode()?);
        let dm_for = |_: &[u8; 32], body: DmBody| DeviceMessage { conv_peer: Some(me), orig_device: None, forward: false, body };
        let mut ev = Vec::new();
        self.send_dms(&[(me, *device)], &bytes, &dm_for, now_ms, rng, &mut ev)?;
        Ok(ev)
    }

    /// M5a §4.5: one of the account's identity objects (`MANIFEST`, `PREKEY`, `ADDRESS_KEY_SET`)
    /// to device `device` of `to_account` only, which had no session when the others got it; or (§4.3,
    /// step 8) to an own device that is behind the own address key set and needs the manifest a newer
    /// set names, or gets again what was sealed under an older set. Anything else is refused (`WrongConversation`); a device not known gets nothing.
    pub fn send_identity_to(&mut self, to_account: &[u8; 32], device: &[u8; 16], c: &ContentObject, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        if !matches!(c.ctype, ctype::MANIFEST | ctype::PREKEY | ctype::ADDRESS_KEY_SET) {
            return Err(SessionError::WrongConversation);
        }
        Content::parse(c)?;
        self.send_parsed(to_account, c, Some(*device), now_ms, rng)
    }

    /// Tests only: `send_content` without its `Content::parse` check, to put an object a sender
    /// refuses on the wire and test the receiver's checks.
    #[cfg(feature = "testkit")]
    pub fn send_content_unparsed(&mut self, to_account: &[u8; 32], c: &ContentObject, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        self.send_parsed(to_account, c, None, now_ms, rng)
    }

    fn send_parsed(&mut self, to_account: &[u8; 32], c: &ContentObject, only: Option<[u8; 16]>, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        let me = self.account;
        let own_conv = *to_account == me;
        // M5a §4.5, §4.6: `HAVE_IDS` and `PAIR_KEY` go to one own device only (`send_offer_to`,
        // `send_pair_key_to`)
        if matches!(c.ctype, ctype::HAVE_IDS | ctype::PAIR_KEY) || if own_conv { !own_conv_type(c.ctype) } else { c.ctype == ctype::SYNC } {
            return Err(SessionError::WrongConversation);
        }
        // M5b spec §5.1
        if self.member_only(to_account) {
            return Err(SessionError::WrongConversation);
        }
        let control = is_control(c.ctype);
        let mut ev = Vec::new();
        let bytes = zeroize::Zeroizing::new(c.encode()?);
        // nothing in the own conversation enters the message graph
        if !control && !own_conv {
            let id = message_id(&self.account, &self.device_id, &bytes);
            let g = self.graphs.entry(*to_account).or_default();
            let node = Node { sent_ms: c.sent_ms, parents: c.parents.clone(), sender_account: self.account, sender_device: self.device_id, content: bytes.to_vec() };
            if g.add(id, node.clone()) {
                self.changed.insert(*to_account);
                self.rows.push(RowChange::Message { conv: *to_account, id, node });
            }
            ev.push(Event::Msg { conv: *to_account, id, content: bytes.to_vec(), direct: true, from_peer: true });
        }
        // recipients: the peer account's devices, then own other devices (not for a mailbox
        // object, which own devices learn by `SYNC`), by (account, device)
        let mut recips: Vec<([u8; 32], [u8; 16])> = self
            .known
            .iter()
            .filter(|k| (&k.account == to_account || (k.account == me && !(control && !own_conv))) && k.device_id != self.device_id)
            // one device only: of the account it is sent to, since a contact can list any device id
            .filter(|k| only.is_none_or(|d| d == k.device_id && &k.account == to_account))
            .map(|k| (k.account, k.device_id))
            .collect();
        recips.sort();
        recips.dedup();
        let dm_for = |acc: &[u8; 32], body: DmBody| -> DeviceMessage {
            // to an own device, `self_sync = 1` with the conversation named (the own account for
            // a `SYNC`, M5a §4.1)
            DeviceMessage { conv_peer: (*acc == me).then_some(*to_account), orig_device: None, forward: false, body }
        };
        self.send_dms(&recips, &bytes, &dm_for, now_ms, rng, &mut ev)?;
        Ok(ev)
    }

    /// The fan-out of M1b §7.2 to `recips`, sorted by (account, device): a device without an active
    /// session gets `NoSession`; content that fits inline for every recipient goes inline, anything
    /// else as chunks and a pointer each. The chunks are sealed once for all devices of the peer
    /// (`to = None`: they go on its account tag), and **once more, under a key of its own, for each
    /// own other device** (`to` names it: they go on its device tag; orch, issue #1, 7975901764).
    /// A chunk shows its `content_id` to whoever carries it, so equal chunks under two tags would
    /// show that the tags belong together. `dm_for` makes each recipient's device message around
    /// the body.
    fn send_dms(&mut self, recips: &[([u8; 32], [u8; 16])], bytes: &[u8], dm_for: &dyn Fn(&[u8; 32], DmBody) -> DeviceMessage, now_ms: u64, rng: &mut dyn CryptoRng, ev: &mut Vec<Event>) -> Result<(), SessionError> {
        let me = self.account;
        let mut with_session = Vec::new();
        for (acc, dev) in recips {
            match self.session_for(acc, dev, now_ms, rng, ev) {
                Some(sid) => with_session.push((*acc, *dev, sid)),
                None => ev.push(Event::NoSession { to: To { account: *acc, device: *dev } }),
            }
        }
        let inline_fits = with_session.iter().all(|(acc, _, sid)| {
            let dm_len = dm_for(acc, DmBody::Inline(zeroize::Zeroizing::new(bytes.to_vec()))).encode().map(|v| v.len()).unwrap_or(usize::MAX);
            self.sessions.iter().find(|s| s.id == *sid).is_some_and(|s| s.fits(dm_len))
        });
        // who reads the same chunks: the devices of one peer account, or one own device
        let readers = |acc: &[u8; 32], dev: &[u8; 16]| (*acc, (*acc == me).then_some(*dev));
        let mut pointers: BTreeMap<([u8; 32], Option<[u8; 16]>), Pointer> = BTreeMap::new();
        if !inline_fits {
            for (acc, dev, _) in &with_session {
                let r = readers(acc, dev);
                if let std::collections::btree_map::Entry::Vacant(e) = pointers.entry(r) {
                    e.insert(seal_chunks(bytes, r.1.map(|d| To { account: *acc, device: d }), rng, ev)?);
                }
            }
        }
        for (acc, dev, sid) in with_session {
            let body = match pointers.get(&readers(&acc, &dev)) {
                None => DmBody::Inline(zeroize::Zeroizing::new(bytes.to_vec())),
                Some(p) => DmBody::Pointer { ck: SecretKey32::from_bytes(*p.ck.expose_secret()), content_hash: p.content_hash, content_len: p.content_len, count: p.count },
            };
            let dm = dm_for(&acc, body).encode()?;
            let Some(i) = self.sessions.iter().position(|s| s.id == sid) else { continue };
            self.send_copies(&acc, &dev, &sid, now_ms, rng, ev)?;
            let (env, ack) = self.sessions[i].encrypt_acked(&dm, now_ms, rng, &mut Rec(ev))?;
            ev.push(Event::Emit { envelope: env, to: Some(To { account: acc, device: dev }) });
            ev.push(Event::Ack { tag: None, ack, slot0: None });
            self.reindex(sid);
        }
        Ok(())
    }

    /// The setups to own device `device` whose copy is due (M1b §3.7 rule 4), the session with the
    /// smallest number first. The caller makes sure that the same bytes go only under the tag they
    /// went under before (M5a §4.1).
    pub fn own_setups_due(&mut self, device: &[u8; 16], now_ms: u64) -> Vec<OwnSetupDue> {
        let me = self.account;
        let used = self.active(&me, device);
        let mut all = self.sessions_with(&me, device);
        all.sort_by_key(|&i| self.sessions[i].rank());
        let mut due = Vec::new();
        for i in all {
            if self.sessions[i].copy_due(false, now_ms)
                && let Some((t, obj)) = self.setups.get(&self.sessions[i].id).and_then(|o| o.split_first())
                && let Some(piece) = fragment(*t, obj).ok().and_then(|f| f.into_iter().next())
            {
                let s = &self.sessions[i];
                due.push(OwnSetupDue { session: s.id, made_ms: s.created_ms, in_use: Some(i) == used, piece });
            }
        }
        due
    }

    /// The setup of session `sid` with an own device again, the same bytes.
    pub fn resend_setup(&mut self, sid: &[u8; 16], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        let mut ev = Vec::new();
        if let Some(i) = self.sessions.iter().position(|s| &s.id == sid)
            && self.push_copy(i, &mut ev)?
        {
            self.sessions[i].copied(false, now_ms, rng);
        }
        Ok(ev)
    }

    /// The kept setup of session `sid` never goes again: its bytes may not go under the tag that its
    /// device has now.
    pub fn drop_setup(&mut self, sid: &[u8; 16]) {
        self.setups.remove(sid);
    }

    /// The setup with this object id was opened, by a routing ack of one of its fragments: it need
    /// not go again.
    pub fn setup_arrived(&mut self, object: &[u8; 8]) {
        self.setups.retain(|_, o| o.split_first().is_none_or(|(t, b)| object_id(*t, b) != Some(*object)));
    }

    /// Whether this device has opened nothing of own device `device` in the session it sends in.
    pub fn unanswered(&self, device: &[u8; 16]) -> bool {
        self.active(&self.account, device).is_some_and(|i| self.sessions[i].unanswered())
    }

    /// Nothing more is sent in the sessions with own device `device`; what it still sends in them
    /// opens. Their setups never go again. For a session whose receiver could not follow what comes
    /// next (M5a §4.3).
    pub fn retire_sessions(&mut self, device: &[u8; 16]) {
        let me = self.account;
        for s in self.sessions.iter_mut().filter(|s| s.peer_account == me && &s.peer_device == device) {
            s.status = Status::Retired;
            self.setups.remove(&s.id);
        }
    }

    /// M5a §4.5 rule A: forwards `content`, a content object that contact `conv_peer`'s device
    /// `orig_device` sent to this device, unchanged to own device `device` (flags `self_sync`,
    /// `resend` and `forward`). Only a type a peer may send ([`peer_may_send`]) is forwarded, and
    /// only to a current own other device; nothing enters the graph here (the message is held
    /// already). Inline when it fits, else as chunks for that device and a pointer.
    pub fn forward_to(&mut self, device: &[u8; 16], conv_peer: &[u8; 32], orig_device: &[u8; 16], content: &[u8], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        let me = self.account;
        let c = ContentObject::decode(content)?;
        if *conv_peer == me || !peer_may_send(c.ctype) {
            return Err(SessionError::WrongConversation);
        }
        if *device == self.device_id || !self.known.iter().any(|k| k.account == me && &k.device_id == device) {
            return Err(SessionError::WrongConversation);
        }
        let (peer, orig) = (*conv_peer, *orig_device);
        let dm_for = move |_: &[u8; 32], body: DmBody| DeviceMessage { conv_peer: Some(peer), orig_device: Some(orig), forward: true, body };
        let mut ev = Vec::new();
        self.send_dms(&[(me, *device)], content, &dm_for, now_ms, rng, &mut ev)?;
        Ok(ev)
    }

    /// M5a §4.5 rule A: a `HAVE_IDS` or `GAP_REQUEST` about contact `conv_peer`'s conversation to
    /// own device `device` only (`self_sync = 1`, `conv_peer` set). Never in the graph, never to
    /// a contact; any other type is refused (`WrongConversation`).
    pub fn send_offer_to(&mut self, device: &[u8; 16], conv_peer: &[u8; 32], c: &ContentObject, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        let me = self.account;
        if !matches!(c.ctype, ctype::HAVE_IDS | ctype::GAP_REQUEST) || *conv_peer == me {
            return Err(SessionError::WrongConversation);
        }
        if *device == self.device_id || !self.known.iter().any(|k| k.account == me && &k.device_id == device) {
            return Err(SessionError::WrongConversation);
        }
        Content::parse(c)?;
        let bytes = zeroize::Zeroizing::new(c.encode()?);
        let peer = *conv_peer;
        let dm_for = move |_: &[u8; 32], body: DmBody| DeviceMessage { conv_peer: Some(peer), orig_device: None, forward: false, body };
        let mut ev = Vec::new();
        self.send_dms(&[(me, *device)], &bytes, &dm_for, now_ms, rng, &mut ev)?;
        Ok(ev)
    }

    /// M5a §4.5 rule B: sends again, unchanged, content this device sent to account `to_account`
    /// (so its message id stays the same), to that account's `devices` only: devices of its
    /// current manifest that did not get it. No own device gets a copy and the graph is not
    /// touched. Refused (`WrongConversation`) for the own account or content whose message id is
    /// not this device's own message held in that conversation.
    pub fn resend_to(&mut self, to_account: &[u8; 32], content: &[u8], devices: &[[u8; 16]], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        // M5b spec §5.1
        if self.member_only(to_account) {
            return Err(SessionError::WrongConversation);
        }
        let me = self.account;
        let id = message_id(&me, &self.device_id, content);
        let held = self.graphs.get(to_account).and_then(|g| g.nodes.get(&id)).is_some_and(|n| n.sender_account == me && n.sender_device == self.device_id && n.content == content);
        if *to_account == me || !held {
            return Err(SessionError::WrongConversation);
        }
        let mut recips: Vec<([u8; 32], [u8; 16])> = self.known.iter().filter(|k| &k.account == to_account && devices.contains(&k.device_id)).map(|k| (k.account, k.device_id)).collect();
        recips.sort();
        recips.dedup();
        let dm_for = |_: &[u8; 32], body: DmBody| DeviceMessage { conv_peer: None, orig_device: None, forward: false, body };
        let mut ev = Vec::new();
        self.send_dms(&recips, content, &dm_for, now_ms, rng, &mut ev)?;
        Ok(ev)
    }

    /// M5a §4.5: an own message of contact `conv_peer`'s conversation to own device `device`, which
    /// had no session when it was sent, or was sent one sealed under an own set it has left (§4.3,
    /// step 8): the copy it would have got then (`self_sync`, with
    /// `conv_peer`, and no claim of another sender), so its id is the same. Only a message that
    /// this device sent and the graph holds as given, and only to a current own other device.
    pub fn copy_to_own(&mut self, device: &[u8; 16], conv_peer: &[u8; 32], content: &[u8], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        let (me, peer) = (self.account, *conv_peer);
        let id = message_id(&me, &self.device_id, content);
        let held = self.graphs.get(conv_peer).and_then(|g| g.nodes.get(&id)).is_some_and(|n| n.sender_account == me && n.sender_device == self.device_id && n.content == content);
        if peer == me || !held || *device == self.device_id || !self.known.iter().any(|k| k.account == me && &k.device_id == device) {
            return Err(SessionError::WrongConversation);
        }
        let dm_for = move |_: &[u8; 32], body: DmBody| DeviceMessage { conv_peer: Some(peer), orig_device: None, forward: false, body };
        let mut ev = Vec::new();
        self.send_dms(&[(me, *device)], content, &dm_for, now_ms, rng, &mut ev)?;
        Ok(ev)
    }

    /// M5a §4.1: a `READ` about contact `conv_peer`'s conversation for own other device `device`
    /// only: what was read here while read receipts are off. It has **no
    /// parents** and enters no graph, here or there: a later message would name it as a parent, and
    /// the contact would see that something was kept from it. With receipts on, `READ` goes to
    /// everyone by `send_content`, and always has parents, since what was read is in the graph.
    pub fn send_own_read(&mut self, conv_peer: &[u8; 32], c: &ContentObject, device: &[u8; 16], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        let (me, peer) = (self.account, *conv_peer);
        if c.ctype != ctype::READ || !c.parents.is_empty() || peer == me {
            return Err(SessionError::WrongConversation);
        }
        Content::parse(c)?;
        if *device == self.device_id || !self.known.iter().any(|k| k.account == me && &k.device_id == device) {
            return Err(SessionError::WrongConversation);
        }
        let dm_for = move |_: &[u8; 32], body: DmBody| DeviceMessage { conv_peer: Some(peer), orig_device: None, forward: false, body };
        let mut ev = Vec::new();
        self.send_dms(&[(me, *device)], &c.encode()?, &dm_for, now_ms, rng, &mut ev)?;
        Ok(ev)
    }

    /// M4 §15.15: content object `c` inline in session `sid` only, without the fan-out to the peer
    /// account's known devices (an inviter's link binding goes to the requester's device before
    /// its manifest, and so its device list, has arrived). Stored in the graph as `send_content`
    /// does, and refused as there when `Content::parse` refuses it.
    pub fn send_in_session(&mut self, sid: &[u8; 16], c: &ContentObject, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        Content::parse(c)?;
        let Some(i) = self.sessions.iter().position(|s| &s.id == sid && s.status != Status::Retired && s.ec.cks.is_some()) else { return Err(SessionError::CannotSend) };
        let bytes = c.encode()?;
        let dm = DeviceMessage { conv_peer: None, orig_device: None, forward: false, body: DmBody::Inline(zeroize::Zeroizing::new(bytes.clone())) }.encode()?;
        if !self.sessions[i].fits(dm.len()) {
            return Err(SessionError::TooLarge);
        }
        let (to_account, dev) = (self.sessions[i].peer_account, self.sessions[i].peer_device);
        if self.member_only(&to_account) {
            return Err(SessionError::WrongConversation);
        }
        let mut ev = Vec::new();
        let id = message_id(&self.account, &self.device_id, &bytes);
        let node = Node { sent_ms: c.sent_ms, parents: c.parents.clone(), sender_account: self.account, sender_device: self.device_id, content: bytes.clone() };
        if self.graphs.entry(to_account).or_default().add(id, node.clone()) {
            self.changed.insert(to_account);
            self.rows.push(RowChange::Message { conv: to_account, id, node });
        }
        ev.push(Event::Msg { conv: to_account, id, content: bytes, direct: true, from_peer: true });
        let (env, ack) = self.sessions[i].encrypt_acked(&dm, now_ms, rng, &mut Rec(&mut ev))?;
        ev.push(Event::Emit { envelope: env, to: Some(To { account: to_account, device: dev }) });
        ev.push(Event::Ack { tag: None, ack, slot0: None });
        self.reindex(*sid);
        Ok(ev)
    }

    /// An ephemeral content object (typing, M3 V6) to the peer account's devices that have an
    /// active session: one ratchet envelope each, nothing stored in the graph. The caller sends the
    /// envelopes on direct links only, never as bundles.
    pub fn send_ephemeral(&mut self, to_account: &[u8; 32], c: &ContentObject, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        let mut ev = Vec::new();
        let devs: Vec<[u8; 16]> = self.known.iter().filter(|k| &k.account == to_account).map(|k| k.device_id).collect();
        for dev in devs {
            ev.extend(self.send_ephemeral_to(to_account, &dev, c, now_ms, rng)?);
        }
        Ok(ev)
    }

    /// [`Self::send_ephemeral`] to device `device` of `to_account` alone.
    pub fn send_ephemeral_to(&mut self, to_account: &[u8; 32], device: &[u8; 16], c: &ContentObject, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        self.send_on_link(to_account, device, DmBody::Ephemeral(c.encode()?), now_ms, rng)
    }

    /// M4 §15.15: a `LINK_BINDING` for the `Flow` frame of the exchange that proves a link, to device
    /// `device` of `to_account` alone. It is not in the message graph on either side, since such a
    /// frame may well be dropped, and nothing may name it as a parent then. It says so itself, by a
    /// `sent_ms` of 0: whoever got the frame may bring its envelope in another way. The own account is
    /// refused (`WrongConversation`).
    pub fn send_binding_to(&mut self, to_account: &[u8; 32], device: &[u8; 16], payload: Vec<u8>, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        if *to_account == self.account {
            return Err(SessionError::WrongConversation);
        }
        let c = ContentObject { ctype: ctype::LINK_BINDING, sent_ms: 0, parents: Vec::new(), payload };
        Content::parse(&c)?;
        self.send_on_link(to_account, device, DmBody::Inline(zeroize::Zeroizing::new(c.encode()?)), now_ms, rng)
    }

    /// Whether [`Self::send_binding_to`] and [`Self::send_ephemeral_to`] have a session to send in:
    /// they start none.
    pub fn sends_on_link(&self, account: &[u8; 32], device: &[u8; 16]) -> bool {
        *account != self.account && !self.member_only(account) && self.active(account, device).is_some_and(|i| !self.new_session_due(i) && self.sessions[i].status == Status::Established)
    }

    /// Scripts only (`testkit`): `c`, whatever it is, inline in the own conversation, to every own
    /// other device with a session. The app sends only control objects there.
    #[cfg(feature = "testkit")]
    pub(crate) fn send_own_unchecked(&mut self, c: &ContentObject, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        let me = self.account;
        let dm = DeviceMessage { conv_peer: Some(me), orig_device: None, forward: false, body: DmBody::Inline(zeroize::Zeroizing::new(c.encode()?)) }.encode()?;
        let mut ev = Vec::new();
        for device in self.known.iter().filter(|k| k.account == me).map(|k| k.device_id).collect::<Vec<_>>() {
            let Some(i) = self.active(&me, &device) else { continue };
            let sid = self.sessions[i].id;
            let (env, _ack) = self.sessions[i].encrypt_acked(&dm, now_ms, rng, &mut Rec(&mut ev))?;
            ev.push(Event::Emit { envelope: env, to: Some(To { account: me, device }) });
            self.reindex(sid);
        }
        Ok(ev)
    }

    /// One envelope for a direct link to one device; none if there is no session for it.
    fn send_on_link(&mut self, to_account: &[u8; 32], device: &[u8; 16], body: DmBody, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        let mut ev = Vec::new();
        let dm = DeviceMessage { conv_peer: None, orig_device: None, forward: false, body }.encode()?;
        let Some(i) = self.active(to_account, device).filter(|_| self.sends_on_link(to_account, device)) else { return Ok(ev) };
        if !self.sessions[i].fits(dm.len()) {
            return Ok(ev);
        }
        let sid = self.sessions[i].id;
        let (env, _ack) = self.sessions[i].encrypt_acked(&dm, now_ms, rng, &mut Rec(&mut ev))?;
        ev.push(Event::Emit { envelope: env, to: Some(To { account: *to_account, device: *device }) });
        self.reindex(sid);
        Ok(ev)
    }

    /// `deliver` of one envelope (M1b §13.4). An envelope is added to `seen_envelope` only once it
    /// was consumed (decrypted, held, or stored as a fragment or chunk); one that failed may be
    /// delivered again (§6.3, build clarification).
    pub fn deliver(&mut self, tag: u64, env: &[u8], now_ms: u64, rng: &mut dyn CryptoRng) -> Vec<Event> {
        self.deliver_from(tag, env, now_ms, rng, None)
    }

    /// `deliver` of an envelope that came on a link bound to a contact or own device of account
    /// `from` (M5a §2.5: a setup held from it counts against that account's share of the hold).
    /// `None`: no bound link brought it (another node, a mailbox, the LAN before binding).
    pub fn deliver_from(&mut self, tag: u64, env: &[u8], now_ms: u64, rng: &mut dyn CryptoRng, from: Option<[u8; 32]>) -> Vec<Event> {
        self.deliver_on(tag, env, now_ms, rng, from.map_or(Bringer::Unknown, Bringer::Account), Under::of_type(env))
    }

    /// `deliver` of an envelope with who brought it: the account of a bound link, as in
    /// [`Self::deliver_from`], or the link. A pending object takes its share of the pending ones from
    /// that account or link (M1b §6.4). `under`: the tag in slot 0 of its bundle (§6.7).
    pub fn deliver_on(&mut self, tag: u64, env: &[u8], now_ms: u64, rng: &mut dyn CryptoRng, from: Bringer, under: Under) -> Vec<Event> {
        self.via = from;
        let ev = self.deliver_marked(tag, env, now_ms, rng, true, under);
        self.via = Bringer::Unknown;
        ev
    }

    /// Delivers `env`, and marks it as seen if it was consumed. `hold`: a ratchet envelope that no
    /// session opens is held (§6.5).
    fn deliver_marked(&mut self, tag: u64, env: &[u8], now_ms: u64, rng: &mut dyn CryptoRng, hold: bool, under: Under) -> Vec<Event> {
        let ev = self.deliver_inner(tag, env, now_ms, rng, hold, under);
        // (a setup that is held has opened, a fragment that is held has not)
        let consumed = ev.iter().any(|e| matches!(e, Event::Recv { tag: t, result } if *t == tag && (*result == "ok" || *result == "held" && !self.setup_opened)));
        if consumed {
            let h = envelope_hash(env);
            if let std::collections::btree_map::Entry::Vacant(v) = self.seen_env.entry(h) {
                v.insert(now_ms);
                self.rows.push(RowChange::Seen { hash: h, at_ms: now_ms });
            }
        }
        ev
    }

    /// `deliver` of the envelope of a `Flow` frame (M3 §6.7). Such a frame passed no router, so it
    /// brought no postage and took no token, from whatever node the link goes to. So nothing of it
    /// is ever held for later, and it can take no room that a paid envelope needs:
    /// - a fragment (a setup, a contact request, an invite bundle) is `refused`;
    /// - a ratchet envelope is taken only if a session opens it now;
    /// - a chunk only if a message that a session opened has announced it (its pointer waits) and
    ///   it opens under that message's key now. The sender sends the pointer first.
    ///
    /// The result is `undecryptable` when keys were tried and none fitted: the caller limits those
    /// per link. `refused` cost a lookup at most.
    pub fn deliver_flow(&mut self, tag: u64, env: &[u8], now_ms: u64, rng: &mut dyn CryptoRng) -> Vec<Event> {
        let refused = |result| vec![Event::Recv { tag, result }];
        let under = Under { slot0: None, ..Under::of_type(env) };
        match Envelope::decode(env) {
            Err(_) => refused("Malformed"),
            Ok(Envelope::Fragment(_)) => refused("refused"),
            Ok(Envelope::Chunk(c)) => {
                let Some(p) = self.pointers.get(&c.content_id) else { return refused("refused") };
                if c.count != p.count || c.index >= p.count {
                    return refused("refused");
                }
                if !p.opens(&c) {
                    return refused("undecryptable");
                }
                self.deliver_marked(tag, env, now_ms, rng, false, under)
            }
            Ok(Envelope::Ratchet(_)) => self.deliver_marked(tag, env, now_ms, rng, false, under),
        }
    }

    /// Which session the hint of ratchet envelope `env` names, and whether that one opens its header:
    /// `None` if it names none. One lookup, and one session's header keys. Only the two ends of a
    /// session can make its hints, so a frame that has one is no stranger's; if that one session
    /// doesn't open it, no other needs to be asked (M4 §15.15). [`Self::deliver_flow`] then opens it
    /// in the session that is named, which it asks first.
    pub fn hint_opens(&self, env: &[u8]) -> Option<bool> {
        let Ok(Envelope::Ratchet(r)) = Envelope::decode(env) else { return None };
        let sid = self.hints.get(&r.hint)?;
        Some(self.sessions.iter().find(|s| &s.id == sid)?.open_header(&r).is_some())
    }

    /// Whether something left a hold or a pointer came since the last call: what found no room
    /// before may find some now ([`Self::room_for`]).
    pub fn take_made_room(&mut self) -> bool {
        core::mem::take(&mut self.made_room)
    }

    pub(crate) fn made_room(&mut self) {
        self.made_room = true;
    }

    /// Whether an envelope that found no room (`HoldFull`) is worth another try now (M1b §6.3): a
    /// chunk once its pointer is here, a ratchet envelope or a fragment once there is a free place.
    /// A chunk without its pointer waits just as well with the caller as here. `kind`: that of the tag
    /// it came under.
    /// `from`: who brought its bundle, also when it is given again.
    pub fn room_for(&self, env: &[u8], kind: CoverKind, from: Bringer) -> bool {
        match Envelope::decode(env) {
            Ok(Envelope::Chunk(c)) => self.pointers.contains_key(&c.content_id),
            // one whose session has come needs none
            Ok(Envelope::Ratchet(r)) => self.hints.contains_key(&r.hint) || self.room_to_hold(kind == CoverKind::Invite, from),
            Ok(Envelope::Fragment(f)) => self.pending.room_for(&f),
            Err(_) => false,
        }
    }

    /// Whose envelopes take from no share of the places for what waits: this account's own devices, and
    /// those of whom nothing is known.
    fn no_share(&self, from: Bringer) -> bool {
        from == Bringer::Unknown || from == Bringer::Account(self.account)
    }

    /// M1b §6.5: whether one more ratchet envelope from `from` can be held. What came under an
    /// invite's tag has places of its own, half of them for one bringer at most: whoever has a
    /// public link can make some up.
    fn room_to_hold(&self, invite: bool, from: Bringer) -> bool {
        let here = |by: Option<Bringer>| self.held.iter().filter(|h| h.invite == invite && by.is_none_or(|b| h.by == b)).count();
        if !invite {
            return here(None) < HELD_ENVELOPES_MAX as usize && (self.no_share(from) || here(Some(from)) < HELD_ENVELOPES_MAX as usize / 2);
        }
        here(None) < HELD_ENVELOPES_INVITES as usize && (from == Bringer::Unknown || here(Some(from)) < HELD_ENVELOPES_INVITES as usize / 2)
    }

    /// The highest delivery tag of what is held: those of the next run start above it, so that what
    /// was held before a restart and opens after it isn't taken for a bundle of this run.
    pub fn highest_held_tag(&self) -> u64 {
        self.held.iter().map(|h| h.tag).chain(self.held_setups.iter().map(|h| h.tag)).max().unwrap_or(0)
    }

    /// Whether this envelope waits here for something else: for its session, or for the rest of its
    /// object. What waits may still go unused, and a copy of its bundle would be of use then.
    pub fn waits(&self, env: &[u8]) -> bool {
        let h = envelope_hash(env);
        self.held.iter().any(|x| x.env[..] == *env) || self.pending.has(&h) || self.chunks.values().flat_map(|c| c.parts.values().flatten()).any(|c| c.hash == h)
    }

    /// The held chunks without a pointer, those of contents whose pointer is here, and those
    /// pointers (statistics and tests).
    pub fn held_chunks(&self) -> (usize, usize, usize) {
        let with: usize = self.chunks.iter().filter(|(k, _)| self.pointers.contains_key(*k)).map(|(_, h)| h.len()).sum();
        (self.unannounced().count(), with, self.pointers.len())
    }

    /// The held chunks whose pointer isn't here.
    fn unannounced(&self) -> impl Iterator<Item = &HeldChunk> {
        self.chunks.iter().filter(|(k, _)| !self.pointers.contains_key(*k)).flat_map(|(_, h)| h.parts.values().flatten())
    }

    /// M1b §6.6: whether one more chunk without its pointer can be held, as [`Self::room_to_hold`].
    fn room_for_chunk(&self, invite: bool, from: Bringer) -> bool {
        let here = |by: Option<Bringer>| self.unannounced().filter(|c| c.invite == invite && by.is_none_or(|b| c.by == b)).count();
        if !invite {
            return here(None) < HELD_ENVELOPES_MAX as usize && (self.no_share(from) || here(Some(from)) < HELD_ENVELOPES_MAX as usize / 2);
        }
        here(None) < HELD_CHUNKS_INVITES as usize && (from == Bringer::Unknown || here(Some(from)) < HELD_CHUNKS_INVITES as usize / 2)
    }

    /// A chunk of long content (M1b §6.6).
    fn on_chunk(&mut self, tag: u64, c: ContentChunk, hash: [u8; 16], now_ms: u64, invite: bool, ev: &mut Vec<Event>) {
        let cid = c.content_id;
        let by = self.via;
        if let Some(p) = self.pointers.get_mut(&cid) {
            // somebody who saw a chunk go by can send another in its place: only one that opens is
            // kept, and one that doesn't isn't seen
            if !p.opens(&c) {
                ev.push(Event::Recv { tag, result: "undecryptable" });
                return;
            }
            ev.push(Event::Recv { tag, result: "held" });
            let parts = self.chunks.entry(cid).or_insert_with(|| HeldChunks { arrived_ms: now_ms, parts: BTreeMap::new() }).parts.entry(c.index).or_default();
            if parts.is_empty() {
                parts.push(HeldChunk { hash, chunk: c, invite, by });
                p.fresh_ms = now_ms;
                let account = p.sender_account;
                self.try_content(cid, now_ms, ev);
                self.bound_contents(&account, &cid);
            }
            return;
        }
        // nobody can say yet which one is the author's
        let here = self.chunks.get(&cid).and_then(|h| h.parts.get(&c.index)).map_or(0, Vec::len);
        if here >= HELD_CHUNKS_PER_INDEX || !self.room_for_chunk(invite, by) {
            ev.push(Event::Recv { tag, result: "HoldFull" });
            return;
        }
        self.chunks.entry(cid).or_insert_with(|| HeldChunks { arrived_ms: now_ms, parts: BTreeMap::new() }).parts.entry(c.index).or_default().push(HeldChunk { hash, chunk: c, invite, by });
        ev.push(Event::Recv { tag, result: "held" });
    }

    /// The pointer of long content (M1b §6.6). Of the chunks that came before it, only those stay
    /// that open under its key.
    fn on_pointer(&mut self, cid: [u8; 16], p: PendingPointer, ev: &mut Vec<Event>) {
        // longer than any content object is: it could never open
        if p.content_len as usize > CONTENT_OBJECT_MAX_LEN {
            return;
        }
        let mut gone = Vec::new();
        if let Some(h) = self.chunks.get_mut(&cid) {
            for list in h.parts.values_mut() {
                let (mut open, out): (Vec<HeldChunk>, Vec<HeldChunk>) = core::mem::take(list).into_iter().partition(|c| p.opens(&c.chunk));
                gone.extend(out);
                gone.extend(open.drain(open.len().min(1)..));
                *list = open;
            }
            h.parts.retain(|_, l| !l.is_empty());
        }
        self.unsee_chunks(gone);
        self.chunks.retain(|_, h| !h.parts.is_empty());
        let (account, now_ms) = (p.sender_account, p.fresh_ms);
        self.pointers.insert(cid, p);
        self.made_room = true;
        self.try_content(cid, now_ms, ev);
        self.bound_contents(&account, &cid);
    }

    /// M1b §6.6: the pending contents of one author take at most `PENDING_CONTENT_MAX` bytes, their
    /// pointers and chunks counted with `ENVELOPE_LEN` each. Beyond that the one goes that got
    /// nothing new for the longest time, but not `now`, which just did. So a contact that announces
    /// what it never sends costs nobody else's messages.
    fn bound_contents(&mut self, account: &[u8; 32], now: &[u8; 16]) {
        let size = |d: &Self, k: &[u8; 16]| (1 + d.chunks.get(k).map_or(0, HeldChunks::len)) * ENVELOPE_LEN;
        let mut of: Vec<(u64, [u8; 16])> = self.pointers.iter().filter(|(_, p)| &p.sender_account == account).map(|(k, p)| (p.fresh_ms, *k)).collect();
        let mut sum: usize = of.iter().map(|(_, k)| size(self, k)).sum();
        if sum <= PENDING_CONTENT_MAX {
            return;
        }
        of.retain(|(_, k)| k != now);
        of.sort_unstable();
        for (_, k) in of {
            if sum <= PENDING_CONTENT_MAX {
                break;
            }
            sum -= size(self, &k);
            self.drop_content(&k);
        }
    }

    fn drop_contents(&mut self, gone: impl Fn(&PendingPointer) -> bool) {
        let ids: Vec<[u8; 16]> = self.pointers.iter().filter(|(_, p)| gone(p)).map(|(k, _)| *k).collect();
        for k in ids {
            self.drop_content(&k);
        }
    }

    /// Content that never became complete goes: its pointer, if that is here, and its chunks.
    fn drop_content(&mut self, cid: &[u8; 16]) {
        self.pointers.remove(cid);
        if let Some(h) = self.chunks.remove(cid) {
            self.unsee_chunks(h.parts.into_values().flatten().collect());
        }
        self.made_room = true;
    }

    /// Chunks that went unused aren't seen: the same bytes may come again.
    fn unsee_chunks(&mut self, gone: Vec<HeldChunk>) {
        for c in gone {
            self.unsee_hash(c.hash);
        }
    }

    /// Whether the last envelope completed a setup that opened with this device's keys, whatever
    /// became of it: a session, held, refused, or no place to hold it. It was for this device then,
    /// and nobody else can use it. So the driver treats it as consumed in every case: the claimed
    /// account says which of these it is, and whoever made the setup must not see it (M5a §2.5).
    pub fn setup_opened(&self) -> bool {
        self.setup_opened
    }

    fn deliver_inner(&mut self, tag: u64, env: &[u8], now_ms: u64, rng: &mut dyn CryptoRng, hold: bool, under: Under) -> Vec<Event> {
        self.setup_opened = false;
        let mut ev = Vec::new();
        let h = envelope_hash(env);
        let allowed = env.first().is_some_and(|t| under.allows(*t));
        if self.seen_env.contains_key(&h) {
            // a copy of a fragment that is still here counts for the tag it came under (§6.7)
            if allowed && let Some(slot0) = under.slot0 {
                self.pending.count_copy(&h, slot0);
            }
            // its first copy came in a bundle that had no use for the ack (§6.7)
            if allowed && let Some(ack) = self.late_acks.get(&h) {
                ev.push(Event::Ack { tag: Some(tag), ack: *ack.expose_secret(), slot0: under.slot0 });
                self.acks_of.push((tag, h));
            }
            ev.push(Event::Recv { tag, result: "dup" });
            return ev;
        }
        let Ok(e) = Envelope::decode(env) else {
            ev.push(Event::Recv { tag, result: "Malformed" });
            return ev;
        };
        // M1b §6.7: so nobody brings a setup under a public link's tag, where it takes a place among
        // those of contacts
        if !allowed {
            ev.push(Event::Recv { tag, result: "Malformed" });
            return ev;
        }
        let invite = under.kind == CoverKind::Invite;
        match e {
            Envelope::Fragment(f) => self.on_fragment(tag, &f, env, h, under, now_ms, rng, &mut ev),
            Envelope::Chunk(c) => self.on_chunk(tag, c, h, now_ms, invite, &mut ev),
            Envelope::Ratchet(_) => {
                let mut a = [0u8; ENVELOPE_LEN];
                a.copy_from_slice(env);
                let mut tmp = Vec::new();
                match self.on_ratchet(&a, tag, under.slot0, now_ms, rng, &mut tmp) {
                    Ok(()) => recv_then_msgs(&mut ev, tmp, Event::Recv { tag, result: "ok" }),
                    Err(SessionError::Undecryptable) | Err(SessionError::SkipLimit) | Err(SessionError::Braid(_)) | Err(SessionError::NonContributory) | Err(SessionError::Malformed) => {
                        ev.push(Event::Recv { tag, result: "undecryptable" })
                    }
                    Err(SessionError::NoRoom) => ev.push(Event::Recv { tag, result: "HoldFull" }),
                    Err(SessionError::NotTaken) => ev.push(Event::Recv { tag, result: "refused" }),
                    Err(_) if !hold => ev.push(Event::Recv { tag, result: "undecryptable" }),
                    Err(_) => {
                        // no session opened it: hold (§6.5)
                        let room = self.room_to_hold(invite, self.via);
                        if room {
                            self.held.push(HeldEnvelope { tag, env: Box::new(a), at_ms: now_ms, slot0: under.slot0, invite, by: self.via });
                        }
                        ev.push(Event::Recv { tag, result: if room { "held" } else { "HoldFull" } })
                    }
                }
            }
        }
        ev
    }

    /// What left the pending objects since the last call isn't seen any more, and may have made room.
    fn settle_pending(&mut self) {
        for h in self.pending.take_gone() {
            self.unsee_hash(h);
        }
        self.made_room |= self.pending.take_made_room();
    }

    #[allow(clippy::too_many_arguments)]
    fn on_fragment(&mut self, tag: u64, f: &Fragment, env: &[u8], hash: [u8; 16], under: Under, now_ms: u64, rng: &mut dyn CryptoRng, ev: &mut Vec<Event>) {
        let Ok(env) = <&[u8; ENVELOPE_LEN]>::try_from(env) else { return };
        let added = self.pending.add(&Arrived { fragment: f, env, hash, slot0: under.slot0.unwrap_or_default(), from: self.via, now_ms }, rng);
        self.settle_pending();
        let done = match added {
            Added::Complete(d) => d,
            Added::Held => return ev.push(Event::Recv { tag, result: "held" }),
            Added::Undecryptable => return ev.push(Event::Recv { tag, result: "undecryptable" }),
            // not kept, so not seen: a copy that comes later has the same bytes
            Added::NoRoom => return ev.push(Event::Recv { tag, result: "HoldFull" }),
        };
        // padding that isn't zero: nobody's fragments but its maker's fit such a list
        let Some(obj) = done.object else { return ev.push(Event::Recv { tag, result: "Malformed" }) };
        if done.obj == ETYPE_INVITE_BUNDLE || done.obj == ETYPE_REINTRO {
            ev.push(if done.obj == ETYPE_REINTRO { Event::ReintroNotice { sealed: obj } } else { Event::InviteBundle { sealed: obj } });
            ev.push(Event::Recv { tag, result: "ok" });
            return;
        }
        let (setup_bytes, psk) = if done.obj == ETYPE_SETUP {
            (obj.clone(), None)
        } else {
            match ContactRequest::decode(&obj) {
                Ok(r) => {
                    let pid = r.setup.get(3..7).map(|b| u32::from_be_bytes([b[0], b[1], b[2], b[3]])).unwrap_or(0);
                    let psk = self.psk.get(&pid).map(|k| SecretBytes::from_array(*k.expose_secret()));
                    if psk.is_none() {
                        // the node's path: hp-identity validates and opens the request (M3 §5.6)
                        ev.push(Event::ContactRequest { request: obj });
                        ev.push(Event::Recv { tag, result: "ok" });
                        return;
                    }
                    (r.setup, psk)
                }
                Err(_) => {
                    ev.push(Event::Recv { tag, result: "Malformed" });
                    return;
                }
            }
        };
        let mut tmp = Vec::new();
        let r = self.on_setup(&setup_bytes, psk.as_ref(), done.obj == ETYPE_SETUP, (done.object_id, done.acked), tag, now_ms, rng, &mut tmp);
        recv_then_msgs(ev, tmp, Event::Recv { tag, result: r });
        match r {
            "ok" => self.retry_held(now_ms, rng, ev, tag),
            // already opened: its fragments stay seen
            "dup" => {}
            // refused, held, or not held: the same setup sent again must complete (issue #1,
            // 7808478619 point 2); `deliver` does not add this last fragment either. All alike: a
            // piece that comes again must not show whether the account it names is a contact here,
            // and a mailbox keeps what is only held
            _ => {
                for h in done.envelopes {
                    self.unsee_hash(h);
                }
            }
        }
    }

    /// The pending objects in the order of the draw (M1b §6.4), and how many fragments of each are
    /// held (statistics and tests). An object without its first fragment is here once for each who
    /// brought some of it.
    pub fn pending_objects(&self) -> Vec<([u8; 8], usize)> {
        self.pending.list()
    }

    /// Whose shares the pending objects with this id take (tests).
    pub fn pending_owners(&self, id: &[u8; 8]) -> Vec<Bringer> {
        self.pending.owners(id)
    }

    #[allow(clippy::too_many_arguments)]
    fn on_setup(&mut self, setup: &[u8], psk: Option<&SecretBytes<32>>, may_hold: bool, frags: ([u8; 8], Acked), tag: u64, now_ms: u64, rng: &mut dyn CryptoRng, ev: &mut Vec<Event>) -> &'static str {
        let sid = setup::setup_id(setup);
        if self.seen_setup.contains(&sid) || self.sessions.iter().any(|s| s.setup_id == sid) {
            return "dup";
        }
        let mut rec = Vec::new();
        let (opened, claim) = {
            let keys = BKeys { d: self, claim: Cell::new(None) };
            let r = setup::respond_or_claim(setup, &keys, psk, now_ms, rng, &mut Rec(&mut rec));
            (r, keys.claim.get())
        };
        // whatever becomes of it, but for a session (M5a §2.5)
        let place = match (&opened, claim) {
            (Ok(Ok(_)), _) | (_, None) => false,
            (_, Some(c)) => self.take_setup_place(sid, c, now_ms),
        };
        // its identity block opened, unless it says one of these (a malformed setup never gets there)
        self.setup_opened = match &opened {
            Ok(_) => true,
            Err(e) => !matches!(e, SessionError::NoPrekey | SessionError::BadIdentityBlock) && hp_wire::session::SetupMessage::decode(setup).is_ok(),
        };
        match opened {
            // M5a §2.5: a device of a known account that its manifest does not list yet: held
            // sealed until a manifest lists it (`open_held_setups`), not refused
            // (only a setup that came as a setup object, whose fragments `unsee` can name)
            Ok(Err((account, device))) => {
                if !may_hold {
                    return "UnknownInitiator";
                }
                let h = HeldSetup { account, device, setup_id: sid, setup: setup.to_vec(), frags, tag, arrived_ms: now_ms, via: if let Bringer::Account(a) = self.via { Some(a) } else { None } };
                match self.hold_setup(h, place) {
                    Hold::Held => "held",
                    Hold::NotKnown => "UnknownInitiator",
                    Hold::Full => "HoldFull",
                }
            }
            // (an invite's requester is another account, whatever its body says)
            Ok(Ok(o)) if self.own_only && (o.body.is_some() || o.session.peer_account != self.account) => "refused",
            Ok(Ok(o)) => {
                ev.extend(rec);
                for i in (0..FRAGMENTS_MAX as u8).filter(|i| frags.1.has(*i)) {
                    ev.push(Event::FragmentAck { object_id: frags.0, index: i, ack: setup::fragment_ack(&o.setup_secret, i), slot0: Some(frags.1.slot0) });
                }
                self.seen_setup.insert(sid);
                let mut s = o.session;
                if let Some(body) = &o.body {
                    // invite mode: the claimed requester account (M1a §6.6)
                    if let Some(b) = body.get(2..34) {
                        s.peer_account.copy_from_slice(b);
                    }
                }
                let (acc, dev) = (s.peer_account, s.peer_device);
                self.decrypted += 1;
                self.add_session(s);
                self.on_dm(&o.first_dm, true, &acc, &dev, now_ms, ev);
                "ok"
            }
            Err(SessionError::NoPrekey) => "NoPrekey",
            Err(SessionError::BadIdentityBlock) => "BadIdentityBlock",
            Err(SessionError::UnknownInitiator) => "UnknownInitiator",
            Err(SessionError::NonContributory) => "NonContributory",
            Err(SessionError::KeyConfirmationFailed) => "KeyConfirmationFailed",
            Err(_) => "Malformed",
        }
    }

    fn retry_held(&mut self, now_ms: u64, rng: &mut dyn CryptoRng, ev: &mut Vec<Event>, _cause: u64) {
        let held = core::mem::take(&mut self.held);
        let before = held.len();
        for h in held {
            let (mut tmp, tag) = (Vec::new(), h.tag);
            match self.on_ratchet(&h.env, tag, h.slot0, now_ms, rng, &mut tmp) {
                Ok(()) => recv_then_msgs(ev, tmp, Event::Recv { tag, result: "ok" }),
                Err(SessionError::UnknownInitiator | SessionError::NoRoom) => self.held.push(h),
                Err(_) => {}
            }
        }
        self.made_room |= self.held.len() < before;
    }

    /// Finds the session that opens a ratchet envelope and decrypts it.
    fn on_ratchet(&mut self, env: &[u8; ENVELOPE_LEN], tag: u64, slot0: Option<[u8; 8]>, now_ms: u64, rng: &mut dyn CryptoRng, ev: &mut Vec<Event>) -> Result<(), SessionError> {
        let Ok(Envelope::Ratchet(r)) = Envelope::decode(env) else { return Err(SessionError::Malformed) };
        // lookup order (§6.3): the hinted session, then every session by last_recv_ms, newest first
        let mut order: Vec<usize> = (0..self.sessions.len()).collect();
        order.sort_by_key(|&i| (core::cmp::Reverse(self.sessions[i].last_recv_ms), self.sessions[i].id));
        if let Some(sid) = self.hints.get(&r.hint)
            && let Some(p) = order.iter().position(|&i| &self.sessions[i].id == sid)
        {
            let i = order.remove(p);
            order.insert(0, i);
        }
        for i in order {
            let Some((kind, h, hk)) = self.sessions[i].open_header(&r) else { continue };
            let mut rec = Vec::new();
            let (s, dm, ack) = self.sessions[i].decrypt_acked(&r, kind, &h, &hk, now_ms, rng, &mut Rec(&mut rec))?;
            let _ = kind == HkKind::Current;
            let (acc, dev, sid) = (s.peer_account, s.peer_device, s.id);
            // an unproven session's content that finds no room to be kept is not taken: the
            // session stays as it was and nothing acknowledges it. It doesn't take one of the held
            // envelopes' places either, which all sessions share: the caller keeps its bundle, and
            // it comes again once the claim is settled (M1b §6.3)
            if self.unproven.contains_key(&acc) && !self.kept_room(&sid, &dm) {
                return Err(SessionError::NoRoom);
            }
            if self.own_only && acc != self.account {
                return Err(SessionError::NotTaken);
            }
            // M5b: what has to wait for the log, and what a member's session doesn't take
            self.takes(&acc, &dm)?;
            ev.extend(rec);
            ev.push(Event::Ack { tag: Some(tag), ack, slot0 });
            self.acks_of.push((tag, envelope_hash(env)));
            self.sessions[i] = s;
            self.heard_in(&sid);
            self.one_leaves(&acc, &dev);
            self.decrypted += 1;
            self.reindex(sid);
            self.on_dm(&dm, false, &acc, &dev, now_ms, ev);
            return Ok(());
        }
        Err(SessionError::UnknownInitiator)
    }

    /// `setup`: the message is a setup's `F`, the only place for a `Setup` (§7.1).
    fn on_dm(&mut self, dm: &[u8], setup: bool, acc: &[u8; 32], dev: &[u8; 16], now_ms: u64, ev: &mut Vec<Event>) {
        // M5b: a group's part, from a contact, an own device or a member, a blocked one too (spec §5.1)
        if dm.first() == Some(&DTYPE_GROUP) {
            if !setup {
                self.on_group(dm, acc, dev, ev);
            }
            return;
        }
        if self.blocked.contains(acc) {
            // after decryption, before anything is stored or shown (M1a §8.5)
            self.dropped_blocked += 1;
            return;
        }
        let Ok(m) = DeviceMessage::decode(dm) else { return };
        // a setup's content too: nothing in a member's session is a conversation
        if self.member_only(acc) && !matches!(m.body, DmBody::Ack) {
            return;
        }
        let own = *acc == self.account;
        // M5a §3.2: content from an own device only from a device of the own manifest (`known`), a
        // second lock after `process_request`'s refusal of a request claiming the own account
        if own && !self.known.iter().any(|k| k.account == self.account && &k.device_id == dev) {
            return;
        }
        // §7.4 with Q-R10.2: content from an own device needs `self_sync = 1` (Inline, Pointer,
        // and a Setup's content); content from a peer needs `self_sync = 0`. A Setup without
        // content and an Ack need neither.
        // Neither an Ack nor anything ephemeral is taken from an unproven session (M1a §6.9).
        if self.unproven.contains_key(acc) && matches!(m.body, DmBody::Ack | DmBody::Ephemeral(_)) {
            return;
        }
        if matches!(m.body, DmBody::Ack) {
            ev.push(Event::PeerAck { account: *acc, device: *dev });
            return;
        }
        if matches!(m.body, DmBody::Setup { .. }) && (!setup || matches!(m.body, DmBody::Setup { content: None, .. })) {
            return;
        }
        if let DmBody::Ephemeral(c) = m.body {
            // from a peer only, never stored
            if !own {
                ev.push(Event::Ephemeral { account: *acc, device: *dev, content: c });
            }
            return;
        }
        let conv = match (own, m.conv_peer) {
            (false, None) => *acc,
            (true, Some(p)) => p,
            _ => return,
        };
        // M5a §4.2: an op's `device_id` must be the sending device, so the own conversation takes
        // nothing re-sent under a claimed `orig_device` (C6)
        if conv == self.account && m.orig_device.is_some() {
            return;
        }
        let (sender_device, sender_account) = match m.orig_device {
            // M5a §4.5 rule A: a forward from an own device (`known` checked it above) carries the
            // content of contact `conv_peer`'s device `orig_device`: only of a contact that is not
            // blocked, and only of a device of its current manifest or of one this device got with
            // its link. The id is then the contact's own, so a copy from the contact is a duplicate.
            Some(d) if m.forward => {
                let named = self.known.iter().any(|k| k.account == conv && k.device_id == d) || self.link_devices.contains(&(conv, d));
                if !own || conv == self.account || self.blocked.contains(&conv) || !named {
                    return;
                }
                (d, conv)
            }
            Some(d) => (d, *acc), // C6: re-sent messages keep the original sender of the same account
            None => (*dev, *acc),
        };
        // M4 §15.34: from the session's own peer device, not a re-send claiming another device;
        // inline content is then `direct` too, a pointer's content only `from_peer` (step 6a, A1)
        let from_peer = m.orig_device.is_none();
        let forwarded = m.forward;
        match m.body {
            DmBody::Inline(c) => self.deliver_content(conv, sender_account, sender_device, c, from_peer, from_peer, forwarded, now_ms, ev),
            DmBody::Setup { content: Some(c), .. } => self.deliver_content(conv, sender_account, sender_device, zeroize::Zeroizing::new(c), from_peer, from_peer, false, now_ms, ev),
            DmBody::Pointer { ck, content_hash, content_len, count } => {
                let k = SecretBytes::from_array(*ck.expose_secret());
                let cid = *derive_key::<16>(&SESSION_CONTENT_ID, k.expose_secret()).expose_secret();
                self.on_pointer(cid, PendingPointer { ck: k, content_hash, content_len, count, sender_account, sender_device, conv, fresh_ms: now_ms, from_peer, forwarded }, ev);
            }
            DmBody::Ack | DmBody::Setup { content: None, .. } | DmBody::Ephemeral(_) => {}
        }
    }

    fn try_content(&mut self, cid: [u8; 16], now_ms: u64, ev: &mut Vec<Event>) {
        let Some(p) = self.pointers.get(&cid) else { return };
        let Some(parts) = self.chunks.get(&cid).map(|h| &h.parts) else { return };
        if parts.len() < usize::from(p.count) {
            return;
        }
        let k_c: SecretBytes<32> = derive_key(&SESSION_CONTENT, p.ck.expose_secret());
        let mut obj = zeroize::Zeroizing::new(Vec::with_capacity(usize::from(p.count) * CONTENT_CHUNK_DATA_LEN));
        for i in 0..p.count {
            // each opened when it came, or when the pointer did
            let Some(d) = parts.get(&i).and_then(|l| l.first()).and_then(|c| open_chunk(&k_c, &c.chunk)) else { return };
            obj.extend_from_slice(&d);
        }
        obj.truncate(p.content_len as usize);
        // an unproven session's object waits as its chunks while there is no room to keep it
        if self.unproven.contains_key(&p.conv) && hash(&obj) == p.content_hash && kept_back(&obj) && !self.held_room(&p.conv, obj.len()) {
            return;
        }
        let Some(p) = self.pointers.remove(&cid) else { return };
        self.chunks.remove(&cid);
        self.made_room = true;
        if hash(&obj) != p.content_hash {
            return;
        }
        // pointer content is never `direct` (a link binding is small and always inline), but it
        // is `from_peer` when the pointer was (step 6a, A1)
        self.deliver_content(p.conv, p.sender_account, p.sender_device, obj, false, p.from_peer, p.forwarded, now_ms, ev);
    }

    #[allow(clippy::too_many_arguments)]
    fn deliver_content(&mut self, conv: [u8; 32], sender_account: [u8; 32], sender_device: [u8; 16], c: zeroize::Zeroizing<Vec<u8>>, direct: bool, from_peer: bool, forwarded: bool, now_ms: u64, ev: &mut Vec<Event>) {
        // M1a §6.9: until its claim is proven, nothing of a session is taken but the manifest that
        // may prove it (and its link bindings, for the id it stands under). An address key set is
        // not signed: taken now, an impostor's would lead the contact's messages to itself
        if self.unproven.contains_key(&conv) && kept_back(&c) {
            return self.keep_back(&conv, sender_device, direct, from_peer, c, now_ms);
        }
        let Ok(mut obj) = ContentObject::decode(&c) else { return };
        // ephemeral types never enter the graph (M3 §6.2)
        if obj.ctype == ctype::TYPING {
            return;
        }
        // M5a §4.5: a forward carries only what a peer may send
        if forwarded && !peer_may_send(obj.ctype) {
            return;
        }
        let own_sender = sender_account == self.account;
        let own_conv = conv == self.account;
        // M5a §4.5 rule A: an offer of ids or a gap request between own devices about a contact's
        // conversation, from the session's own peer device: to the node, never in the graph. A
        // `HAVE_IDS` from anyone else is dropped; a contact's `GAP_REQUEST` keeps the M1b path
        // (the node answers none, §4.5).
        if own_sender && !own_conv && matches!(obj.ctype, ctype::HAVE_IDS | ctype::GAP_REQUEST) {
            if from_peer && let Ok(Content::HaveIds(ids) | Content::GapRequest(ids)) = Content::parse(&obj) {
                ev.push(Event::Offer { device: sender_device, conv, ctype: obj.ctype, ids });
            }
            return;
        }
        if obj.ctype == ctype::HAVE_IDS {
            return;
        }
        // M5a §4.6: a pair key counts only when the session's own peer device, an own device, sent
        // it itself, inline and in the own conversation. From anyone else it is dropped here, so
        // it never enters a graph either
        if obj.ctype == ctype::PAIR_KEY {
            if own_sender && own_conv && direct && from_peer && !forwarded {
                ev.push(Event::Control { account: sender_account, device: sender_device, ctype: obj.ctype, sent_ms: obj.sent_ms, payload: ControlPayload(zeroize::Zeroizing::new(core::mem::take(&mut obj.payload))) });
            }
            return;
        }
        // M5a §4.1: what an own device read, for own devices only (`send_own_read`): the one
        // object kept out of the graph by its shape, so the test is as narrow as it can be. A
        // contact's `READ` is a message like any other, whatever its parents
        if own_sender && !own_conv && from_peer && !forwarded && obj.ctype == ctype::READ && obj.parents.is_empty() {
            if let Ok(Content::Read(ids)) = Content::parse(&obj) {
                ev.push(Event::OwnRead { device: sender_device, conv, at_ms: obj.sent_ms, ids });
            }
            return;
        }
        if is_control(obj.ctype) {
            // M5a §4.1: a `SYNC` only from an own device, in the own conversation; §5.2, §6.1: a
            // mailbox object only from a contact, in its own conversation, and from the session's
            // own peer device: a backup post is kept per posting device (§6.1), so a device must
            // not name another one. Then its parser.
            let ok = if obj.ctype == ctype::SYNC { own_sender && own_conv } else { !own_sender && conv == sender_account && from_peer };
            if ok && Content::parse(&obj).is_ok() {
                ev.push(Event::Control { account: sender_account, device: sender_device, ctype: obj.ctype, sent_ms: obj.sent_ms, payload: ControlPayload(zeroize::Zeroizing::new(core::mem::take(&mut obj.payload))) });
            }
            return;
        }
        // M4 §15.15: the binding of the link that its frame came on, from the session's own peer
        // device: to the node, never in the graph, whatever way it came (`send_binding_to`)
        if obj.ctype == ctype::LINK_BINDING && obj.sent_ms == 0 {
            if !own_sender && conv == sender_account && direct && from_peer && Content::parse(&obj).is_ok() {
                ev.push(Event::Control { account: sender_account, device: sender_device, ctype: obj.ctype, sent_ms: obj.sent_ms, payload: ControlPayload(zeroize::Zeroizing::new(core::mem::take(&mut obj.payload))) });
            }
            return;
        }
        if own_conv {
            // nothing but a `SYNC` lives in the own conversation; the account's own manifest and
            // prekey records pass through it to the node from the session's own peer device (an
            // own device, step 6a), and never enter the graph
            if own_sender && from_peer && own_conv_type(obj.ctype) && Content::parse(&obj).is_ok() {
                ev.push(Event::Control { account: sender_account, device: sender_device, ctype: obj.ctype, sent_ms: obj.sent_ms, payload: ControlPayload(zeroize::Zeroizing::new(core::mem::take(&mut obj.payload))) });
            }
            return;
        }
        let c = c.to_vec();
        // an unproven sender's own name for it: the id may go out as a parent
        let id = message_id(self.unproven.get(&sender_account).unwrap_or(&sender_account), &sender_device, &c);
        let g = self.graphs.entry(conv).or_default();
        let node = Node { sent_ms: obj.sent_ms, parents: obj.parents.clone(), sender_account, sender_device, content: c.clone() };
        if g.add(id, node.clone()) {
            self.rows.push(RowChange::Message { conv, id, node });
            self.changed.insert(conv);
            ev.push(Event::Msg { conv, id, content: c, direct, from_peer });
        } else if from_peer && sender_account == conv {
            ev.push(Event::Again { device: sender_device, conv, ctype: obj.ctype, id });
        }
    }
}
