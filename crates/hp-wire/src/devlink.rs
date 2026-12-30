//! The device link (M5a spec §2, §7.2, §7.3): the link code, the messages of channel
//! `CHANNEL_DEVLINK` and the plaintext inside `Sealed`.
//!
//! The part header is the route channel's (channel, `msg_type`, `msg_seq`, part, parts), as on
//! the net channel. The message type is carried only by the part header; every message body
//! starts with `DEVLINK_VERSION`. (The spec table put `type` in the body too; it is not repeated,
//! correction C1 of step 2.) The handshake transcript hashes each message as
//! `msg_type ‖ body` ([`DevlinkMsg::transcript_bytes`]).
//!
//! Unlike the net channel, an unknown message type is an error: it aborts the session (§2.6).
//!
//! Secrets (`LinkCode.commit`, sealed plaintexts and record bodies) are wiped on drop and are
//! neither `Clone` nor `Debug`-printed.

use core::fmt;

use subtle::ConstantTimeEq;
use zeroize::{Zeroize, Zeroizing};

use crate::base64url;
use crate::codec::Reader;
use crate::consts::{
    AEAD_TAG_LEN, DEVICE_ID_LEN, DEVICE_LABEL_MAX, DEVLINK_NONCE_LEN, DEVLINK_RECORD_HEADER_LEN,
    DEVLINK_MSG_MAX, DEVLINK_RESUME_ID_LEN, DEVLINK_SEALED_CT_MAX, DEVLINK_SEALED_MSGS_MAX, DEVLINK_SEALED_PLAIN_MAX,
    DEVLINK_VERSION, DISPLAY_NAME_MAX, HYBRID_PUBLIC_KEY_LEN, LINK_CODE_HINTS_MAX, LINK_CODE_PREFIX,
    LINK_CODE_VER, MANIFEST_DEVICE_ENTRY_LEN, MANIFEST_MAX_DEVICES, PREKEY_RECORD_LEN,
    ROUTE_MSG_PARTS_MAX, XWING_CIPHERTEXT_LEN, XWING_PUBLIC_KEY_LEN,
};
use crate::error::{ErrorKind, Field, Result, WireError};
use crate::manifest::{DeviceEntry, PrekeyRecord};
use crate::route::PART_HEADER_LEN;

fn oor(f: Field, at: usize) -> WireError {
    WireError::new(ErrorKind::OutOfRange(f), at)
}

fn boxed<const N: usize>(r: &mut Reader<'_>) -> Result<Box<[u8; N]>> {
    let s = r.bytes(N)?;
    let mut b = Box::new([0u8; N]);
    b.copy_from_slice(s);
    Ok(b)
}

/// The device-link channel of link-control frames.
pub const CHANNEL_DEVLINK: u8 = 0x03;

pub mod msg_type {
    pub const HELLO: u8 = 0x01;
    pub const OFFER: u8 = 0x02;
    pub const ACCEPT: u8 = 0x03;
    pub const CONFIRM: u8 = 0x04;
    pub const ABORT: u8 = 0x05;
    pub const SEALED: u8 = 0x06;
    pub const RESUME_HELLO: u8 = 0x07;
    pub const RESUME_OFFER: u8 = 0x08;
}

pub mod inner_type {
    pub const ACCOUNT_HELLO: u8 = 0x01;
    pub const JOIN_ANSWER: u8 = 0x02;
    pub const DEVICE_OFFER: u8 = 0x03;
    pub const STATE_RECORDS: u8 = 0x04;
    pub const STORED: u8 = 0x05;
    pub const HISTORY_RECORDS: u8 = 0x06;
    pub const HISTORY_ACK: u8 = 0x07;
    pub const RESUME: u8 = 0x08;
    pub const ABORT: u8 = 0x09;
    pub const HISTORY_SEEK: u8 = 0x0A;
    pub const HISTORY_END: u8 = 0x0B;
}

/// State record kinds (§2.5 step 3, §7.3), in stream order, and `Padding`. Bodies:
/// [`crate::devrecord::StateItem`].
pub mod state_kind {
    pub const ROOT_SEED: u8 = 1;
    pub const OWN_MANIFEST: u8 = 2;
    pub const OWN_PREKEY: u8 = 3;
    pub const OWN_AKS: u8 = 4;
    pub const CONTACT: u8 = 5;
    pub const CONTACT_MANIFEST: u8 = 6;
    pub const CONTACT_PREKEY: u8 = 7;
    pub const CONTACT_AKS: u8 = 8;
    // 9 was a block's row; since M5c a block comes whole, as its op
    pub const INVITE: u8 = 10;
    pub const INVITE_PREKEY: u8 = 11;
    pub const SETTING: u8 = 12;
    pub const CONVERSATION_SETTING: u8 = 13;
    pub const MAILBOX_OWN: u8 = 14;
    pub const MAILBOX_EXCLUDE: u8 = 15;
    pub const MAILBOX_DUTY: u8 = 16;
    pub const SYNC_CLOCK: u8 = 17;
    pub const SYNC_LWW: u8 = 18;
    pub const SYNC_TOMBSTONE: u8 = 19;
    pub const DEVICE_LABEL: u8 = 20;
    pub const END: u8 = 21;
    /// A `sync_gone` row (orch, 2026-12-17). Numbered after `End` so no kind before it moves,
    /// but it comes in the stream just after the `SyncLww` rows (§7.3).
    pub const SYNC_GONE: u8 = 22;
    /// E's own device, the one that sends the stream (orch, issue #1, 7925413089): exactly once,
    /// right after `OwnManifest`; a device link only, never a backup (§7.3).
    pub const LINKED_BY: u8 = 23;
    /// One sync op, whole (M5c layouts §6).
    pub const OP: u8 = 24;
    pub(super) const WAS_BLOCK: u8 = 9;
    /// A body of zero bytes, any length (the stream's 64 KiB steps).
    pub const PADDING: u8 = 0xFF;
}

/// History record kinds (§2.7, §7.3). Bodies: [`crate::devrecord::HistoryItem`].
pub mod history_kind {
    pub const CONVERSATION: u8 = 1;
    pub const MESSAGE: u8 = 2;
    /// The rest of a message body that did not fit its `Message` record.
    pub const MESSAGE_MORE: u8 = 3;
    pub const REACTION: u8 = 4;
    pub const PARENT_EDGE: u8 = 5;
}

// ------------------------------------------------------------------------------ link code

/// One address hint of a link code: E's LAN listener.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkHint {
    V4 { addr: [u8; 4], port: u16 },
    V6 { addr: [u8; 16], port: u16 },
}

const LOOPBACK_V6: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1];

impl LinkHint {
    fn port(&self) -> u16 {
        match self {
            Self::V4 { port, .. } | Self::V6 { port, .. } => *port,
        }
    }

    /// Private, link-local and loopback addresses only (§2.1; *provisional, for orch*): IPv4
    /// 10/8, 172.16/12, 192.168/16, 169.254/16, 127/8; IPv6 fc00::/7, ::1. Not fe80::/10: a hint
    /// has no scope id, and such an address may be built from the interface's MAC address.
    /// Loopback lets two nodes on one machine (the simulator, tests) link; a loopback dial stays
    /// on N's own machine.
    pub fn is_local(&self) -> bool {
        match self {
            Self::V4 { addr: [a, b, ..], .. } => {
                *a == 10 || (*a == 172 && (16..=31).contains(b)) || (*a == 192 && *b == 168) || (*a == 169 && *b == 254) || *a == 127
            }
            Self::V6 { addr, .. } => (addr[0] & 0xFE) == 0xFC || *addr == LOOPBACK_V6,
        }
    }

    fn encoded_len(&self) -> usize {
        match self {
            Self::V4 { .. } => 1 + 4 + 2,
            Self::V6 { .. } => 1 + 16 + 2,
        }
    }
}

/// `LinkCode` v1 (§2.1). The code is a capability for one link session, so `commit` is wiped on
/// drop, not printed and compared in constant time.
pub struct LinkCode {
    /// `BLAKE3(DEVLINK_COMMIT ‖ pk_E)`.
    pub commit: [u8; 32],
    /// Unix minutes.
    pub expires_min: u32,
    /// 1..=4 hints, IPv4 before IPv6, no duplicates, local addresses only, no zero port.
    pub hints: Vec<LinkHint>,
}

impl Drop for LinkCode {
    fn drop(&mut self) {
        self.commit.zeroize();
    }
}

impl PartialEq for LinkCode {
    fn eq(&self, other: &Self) -> bool {
        bool::from(self.commit.ct_eq(&other.commit)) & (self.expires_min == other.expires_min) & (self.hints == other.hints)
    }
}

impl Eq for LinkCode {}

impl fmt::Debug for LinkCode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("LinkCode").field("commit", &"<redacted>").field("expires_min", &self.expires_min).field("hints", &self.hints).finish()
    }
}

/// Offset of the first hint.
const LINK_CODE_HINTS_OFFSET: usize = 1 + 32 + 4 + 1;

fn check_hints(hints: &[LinkHint], base: usize) -> Result<()> {
    if hints.is_empty() || hints.len() > LINK_CODE_HINTS_MAX {
        return Err(oor(Field::LinkHintCount, base - 1));
    }
    let mut at = base;
    let mut seen_v6 = false;
    for (i, h) in hints.iter().enumerate() {
        let is_v6 = matches!(h, LinkHint::V6 { .. });
        if (seen_v6 && !is_v6) || !h.is_local() || h.port() == 0 {
            return Err(oor(Field::LinkHint, at));
        }
        if hints.get(..i).is_some_and(|prev| prev.contains(h)) {
            return Err(WireError::new(ErrorKind::Duplicate(Field::LinkHint), at));
        }
        seen_v6 |= is_v6;
        at += h.encoded_len();
    }
    Ok(())
}

impl LinkCode {
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        check_hints(&self.hints, LINK_CODE_HINTS_OFFSET)?;
        let mut v = Zeroizing::new(Vec::with_capacity(LINK_CODE_HINTS_OFFSET + self.hints.len() * 19));
        v.push(LINK_CODE_VER);
        v.extend_from_slice(&self.commit);
        v.extend_from_slice(&self.expires_min.to_be_bytes());
        v.push(self.hints.len() as u8);
        for h in &self.hints {
            match h {
                LinkHint::V4 { addr, port } => {
                    v.push(4);
                    v.extend_from_slice(addr);
                    v.extend_from_slice(&port.to_be_bytes());
                }
                LinkHint::V6 { addr, port } => {
                    v.push(6);
                    v.extend_from_slice(addr);
                    v.extend_from_slice(&port.to_be_bytes());
                }
            }
        }
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        Self::decode_at(input, 0)
    }

    fn decode_at(input: &[u8], base: usize) -> Result<Self> {
        let shift = |e: WireError| WireError::new(e.kind, e.offset + base);
        let mut r = Reader::new(input);
        if r.u8().map_err(shift)? != LINK_CODE_VER {
            return Err(WireError::new(ErrorKind::UnknownVersion, base));
        }
        let commit = *r.array::<32>().map_err(shift)?;
        let expires_min = r.u32().map_err(shift)?;
        let n = usize::from(r.u8().map_err(shift)?);
        if n == 0 || n > LINK_CODE_HINTS_MAX {
            return Err(oor(Field::LinkHintCount, base + LINK_CODE_HINTS_OFFSET - 1));
        }
        let mut hints = Vec::with_capacity(n);
        for _ in 0..n {
            let at = r.offset();
            let h = match r.u8().map_err(shift)? {
                4 => LinkHint::V4 { addr: *r.array::<4>().map_err(shift)?, port: r.u16().map_err(shift)? },
                6 => LinkHint::V6 { addr: *r.array::<16>().map_err(shift)?, port: r.u16().map_err(shift)? },
                _ => return Err(oor(Field::LinkHint, base + at)),
            };
            hints.push(h);
        }
        r.finish().map_err(shift)?;
        check_hints(&hints, base + LINK_CODE_HINTS_OFFSET)?;
        Ok(Self { commit, expires_min, hints })
    }

    /// `hushpeer-link:` ‖ base64url without padding.
    pub fn to_text(&self) -> Result<Zeroizing<String>> {
        Ok(Zeroizing::new(format!("{LINK_CODE_PREFIX}{}", base64url::encode(&self.encode()?))))
    }

    pub fn from_text(text: &str) -> Result<Self> {
        let p = LINK_CODE_PREFIX.as_bytes();
        let rest = text.as_bytes().strip_prefix(p).ok_or(WireError::new(ErrorKind::BadPrefix, 0))?;
        let payload = Zeroizing::new(base64url::decode(rest, p.len())?);
        // Error offsets inside the payload refer to decoded bytes, reported after the prefix.
        Self::decode_at(&payload, p.len())
    }
}

// ------------------------------------------------------------------------------ messages

/// Why a session ends (`Abort.reason`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum AbortReason {
    /// A user declined on N or E.
    Declined = 1,
    /// Three wrong digit entries on E.
    WrongDigits = 2,
    /// E's user authentication was refused.
    AuthRefused = 3,
    Timeout = 4,
    /// E's manifest already has `MANIFEST_MAX_DEVICES` devices.
    TooManyDevices = 5,
    /// N's re-derived AIK does not match the manifest's `account_id`.
    BadAccount = 6,
    /// A state or history record does not parse or does not fit the stream.
    BadRecord = 7,
    /// A second valid `Hello` for the same code.
    CodeSeenTwice = 8,
    BadCommit = 9,
    BadMac = 10,
    /// A user cancelled.
    Cancelled = 11,
    Internal = 12,
}

impl AbortReason {
    fn from_u8(v: u8, at: usize) -> Result<Self> {
        Ok(match v {
            1 => Self::Declined,
            2 => Self::WrongDigits,
            3 => Self::AuthRefused,
            4 => Self::Timeout,
            5 => Self::TooManyDevices,
            6 => Self::BadAccount,
            7 => Self::BadRecord,
            8 => Self::CodeSeenTwice,
            9 => Self::BadCommit,
            10 => Self::BadMac,
            11 => Self::Cancelled,
            12 => Self::Internal,
            _ => return Err(oor(Field::DevlinkReason, at)),
        })
    }
}

/// A message of channel `CHANNEL_DEVLINK` (§7.2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DevlinkMsg {
    /// N → E: `pk_N ‖ nonce_N ‖ proof`.
    Hello { pk_n: Box<[u8; XWING_PUBLIC_KEY_LEN]>, nonce_n: [u8; DEVLINK_NONCE_LEN], proof: [u8; 32] },
    /// E → N: `pk_E ‖ ct_1 ‖ nonce_E`.
    Offer { pk_e: Box<[u8; XWING_PUBLIC_KEY_LEN]>, ct_1: Box<[u8; XWING_CIPHERTEXT_LEN]>, nonce_e: [u8; DEVLINK_NONCE_LEN] },
    /// N → E: `ct_2 ‖ mac_N`.
    Accept { ct_2: Box<[u8; XWING_CIPHERTEXT_LEN]>, mac_n: [u8; 32] },
    /// E → N: `mac_E`.
    Confirm { mac_e: [u8; 32] },
    /// Plain, before keys exist.
    Abort { reason: AbortReason },
    /// `ctr (8) ‖ len (4) ‖ ct`; `ctr < DEVLINK_SEALED_MSGS_MAX`, `16 ≤ len ≤ DEVLINK_SEALED_CT_MAX`.
    Sealed { ctr: u64, ct: Vec<u8> },
    /// N → E: `nonce_N' ‖ resume_id`.
    ResumeHello { nonce_n: [u8; DEVLINK_NONCE_LEN], resume_id: [u8; DEVLINK_RESUME_ID_LEN] },
    /// E → N: `nonce_E'`.
    ResumeOffer { nonce_e: [u8; DEVLINK_NONCE_LEN] },
}

impl DevlinkMsg {
    pub fn msg_type(&self) -> u8 {
        use msg_type::*;
        match self {
            Self::Hello { .. } => HELLO,
            Self::Offer { .. } => OFFER,
            Self::Accept { .. } => ACCEPT,
            Self::Confirm { .. } => CONFIRM,
            Self::Abort { .. } => ABORT,
            Self::Sealed { .. } => SEALED,
            Self::ResumeHello { .. } => RESUME_HELLO,
            Self::ResumeOffer { .. } => RESUME_OFFER,
        }
    }

    /// The body: `DEVLINK_VERSION ‖ fields`.
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut v = vec![DEVLINK_VERSION];
        match self {
            Self::Hello { pk_n, nonce_n, proof } => {
                v.extend_from_slice(&pk_n[..]);
                v.extend_from_slice(nonce_n);
                v.extend_from_slice(proof);
            }
            Self::Offer { pk_e, ct_1, nonce_e } => {
                v.extend_from_slice(&pk_e[..]);
                v.extend_from_slice(&ct_1[..]);
                v.extend_from_slice(nonce_e);
            }
            Self::Accept { ct_2, mac_n } => {
                v.extend_from_slice(&ct_2[..]);
                v.extend_from_slice(mac_n);
            }
            Self::Confirm { mac_e } => v.extend_from_slice(mac_e),
            Self::Abort { reason } => v.push(*reason as u8),
            Self::Sealed { ctr, ct } => {
                if *ctr >= DEVLINK_SEALED_MSGS_MAX {
                    return Err(oor(Field::DevlinkCounter, 1));
                }
                if ct.len() < AEAD_TAG_LEN || ct.len() > DEVLINK_SEALED_CT_MAX {
                    return Err(oor(Field::DevlinkLen, 9));
                }
                v.extend_from_slice(&ctr.to_be_bytes());
                v.extend_from_slice(&(ct.len() as u32).to_be_bytes());
                v.extend_from_slice(ct);
            }
            Self::ResumeHello { nonce_n, resume_id } => {
                v.extend_from_slice(nonce_n);
                v.extend_from_slice(resume_id);
            }
            Self::ResumeOffer { nonce_e } => v.extend_from_slice(nonce_e),
        }
        Ok(v)
    }

    /// `msg_type ‖ body`: what the handshake transcript `th_k` hashes (§2.3).
    pub fn transcript_bytes(&self) -> Result<Vec<u8>> {
        let mut v = vec![self.msg_type()];
        v.extend_from_slice(&self.encode()?);
        Ok(v)
    }

    /// Decodes a body of type `msg_type`. An unknown type is an error (§2.6).
    pub fn decode(msg_type: u8, data: &[u8]) -> Result<Self> {
        use msg_type::*;
        if !(HELLO..=RESUME_OFFER).contains(&msg_type) {
            return Err(WireError::new(ErrorKind::UnknownType, 0));
        }
        let mut r = Reader::new(data);
        if r.u8()? != DEVLINK_VERSION {
            return Err(WireError::new(ErrorKind::UnknownVersion, 0));
        }
        let m = match msg_type {
            HELLO => Self::Hello { pk_n: boxed(&mut r)?, nonce_n: *r.array()?, proof: *r.array()? },
            OFFER => Self::Offer { pk_e: boxed(&mut r)?, ct_1: boxed(&mut r)?, nonce_e: *r.array()? },
            ACCEPT => Self::Accept { ct_2: boxed(&mut r)?, mac_n: *r.array()? },
            CONFIRM => Self::Confirm { mac_e: *r.array()? },
            ABORT => {
                let at = r.offset();
                Self::Abort { reason: AbortReason::from_u8(r.u8()?, at)? }
            }
            SEALED => {
                let ctr = r.u64()?;
                if ctr >= DEVLINK_SEALED_MSGS_MAX {
                    return Err(oor(Field::DevlinkCounter, 1));
                }
                let at = r.offset();
                let len = r.u32()? as usize;
                if !(AEAD_TAG_LEN..=DEVLINK_SEALED_CT_MAX).contains(&len) || len != r.remaining() {
                    return Err(oor(Field::DevlinkLen, at));
                }
                Self::Sealed { ctr, ct: r.bytes(len)?.to_vec() }
            }
            RESUME_HELLO => Self::ResumeHello { nonce_n: *r.array()?, resume_id: *r.array()? },
            _ => Self::ResumeOffer { nonce_e: *r.array()? },
        };
        r.finish()?;
        Ok(m)
    }
}

// ------------------------------------------------------------------------------ sealed phase

/// Direction of a sealed message.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Dir {
    /// From the existing device to the new one, key `k_EN`.
    EToN = 0x01,
    /// From the new device to the existing one, key `k_NE`.
    NToE = 0x02,
}

/// ChaCha20-Poly1305 nonce: `dir ‖ 0x000000 ‖ ctr (8, big-endian)`.
pub fn sealed_nonce(dir: Dir, ctr: u64) -> [u8; 12] {
    let mut n = [0u8; 12];
    n[0] = dir as u8;
    n[4..].copy_from_slice(&ctr.to_be_bytes());
    n
}

/// Associated data: `DEVLINK_VERSION ‖ dir ‖ ctr (8) ‖ th (32)`, with `th = th_hs`, or `th_r`
/// after a resume.
pub fn sealed_ad(dir: Dir, ctr: u64, th: &[u8; 32]) -> [u8; 42] {
    let mut a = [0u8; 42];
    a[0] = DEVLINK_VERSION;
    a[1] = dir as u8;
    a[2..10].copy_from_slice(&ctr.to_be_bytes());
    a[10..].copy_from_slice(th);
    a
}

/// A state or history record: `kind (1) ‖ ver (1) ‖ len (4) ‖ body` (§7.3). The body may hold
/// secrets (`root_seed`, keys): wiped on drop, not `Clone`, not printed. The kind bodies are
/// parsed by the code that stores them.
pub struct Record {
    pub kind: u8,
    pub body: Zeroizing<Vec<u8>>,
}

impl fmt::Debug for Record {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Record").field("kind", &self.kind).field("len", &self.body.len()).finish()
    }
}

/// Which record list: kinds and rules differ.
#[derive(Clone, Copy)]
enum RecordList {
    State,
    History,
}

impl RecordList {
    fn kind_ok(self, k: u8) -> bool {
        match self {
            Self::State => ((state_kind::ROOT_SEED..=state_kind::OP).contains(&k) && k != state_kind::WAS_BLOCK) || k == state_kind::PADDING,
            Self::History => (history_kind::CONVERSATION..=history_kind::PARENT_EDGE).contains(&k),
        }
    }
}

/// `AccountHello` (§2.4 step 3): what N's user sees before accepting. `Debug` prints only the
/// lengths of what the user typed.
#[derive(Clone, PartialEq, Eq)]
pub struct AccountHello {
    /// The account's display name, `len (1) ‖ 64 B` zero padded (bytes as M1a; N normalises).
    pub name: Vec<u8>,
    /// Devices in E's current manifest, 1..=8.
    pub device_count: u8,
    /// E's device label, `len (1) ‖ 32 B` zero padded.
    pub label: Vec<u8>,
    /// The LAN node id by which E is found after a restart of its app, while the history copy is
    /// under way (§2.7). 32 B, not zero.
    pub node_again: [u8; 32],
}

/// `JoinAnswer` (§2.4 step 4). A declining answer carries no label. `Debug` prints only the
/// label's length.
#[derive(Clone, PartialEq, Eq)]
pub struct JoinAnswer {
    pub accept: bool,
    pub label: Vec<u8>,
}

impl fmt::Debug for AccountHello {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccountHello").field("name_len", &self.name.len()).field("device_count", &self.device_count).field("label_len", &self.label.len()).finish()
    }
}

impl fmt::Debug for JoinAnswer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("JoinAnswer").field("accept", &self.accept).field("label_len", &self.label.len()).finish()
    }
}

/// `DeviceOffer` (§2.5 step 1): N's device entry and first signed prekey record.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceOffer {
    pub entry: DeviceEntry,
    pub prekey: PrekeyRecord,
}

/// The plaintext of a `Sealed` message: `inner_type (1) ‖ body`.
pub enum SealedInner {
    /// E → N: `name (1 + 64) ‖ device_count (1) ‖ label (1 + 32) ‖ node_again (32)`; 132 B with
    /// the type.
    AccountHello(AccountHello),
    /// N → E: `accept (1: 0 or 1) ‖ label (1 + 32)`; 35 B with the type.
    JoinAnswer(JoinAnswer),
    /// N → E: device entry (3 224, `added_at` 0) ‖ prekey record (6 860); 10 085 B with the type.
    DeviceOffer(Box<DeviceOffer>),
    /// E → N: `count (2, ≥ 1) ‖ records`.
    StateRecords(Vec<Record>),
    /// N → E: BLAKE3 over the account-state stream (32).
    Stored([u8; 32]),
    /// E → N: `count (2, ≥ 1) ‖ records`.
    HistoryRecords(Vec<Record>),
    /// N → E: `upto (8)`, the last stored history record, counted from 1.
    HistoryAck(u64),
    /// N → E, first under the resume keys: `upto (8)`.
    Resume(u64),
    /// Either way: `reason (1)`.
    Abort(AbortReason),
    /// N → E: `conv_id (16, not zero)`, the conversation to send next (§2.7); 17 B with the type.
    HistorySeek([u8; 16]),
    /// E → N: `count (8)`, the position of the last history record in E's order, 0 when none;
    /// E's last message of every link (§2.7).
    HistoryEnd(u64),
}

impl fmt::Debug for SealedInner {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AccountHello(h) => f.debug_tuple("AccountHello").field(h).finish(),
            Self::JoinAnswer(a) => f.debug_tuple("JoinAnswer").field(a).finish(),
            Self::DeviceOffer(o) => f.debug_tuple("DeviceOffer").field(o).finish(),
            Self::StateRecords(r) => f.debug_tuple("StateRecords").field(r).finish(),
            Self::Stored(h) => f.debug_tuple("Stored").field(h).finish(),
            Self::HistoryRecords(r) => f.debug_tuple("HistoryRecords").field(r).finish(),
            Self::HistoryAck(u) => f.debug_tuple("HistoryAck").field(u).finish(),
            Self::Resume(u) => f.debug_tuple("Resume").field(u).finish(),
            Self::Abort(a) => f.debug_tuple("Abort").field(a).finish(),
            Self::HistorySeek(_) => f.write_str("HistorySeek(..)"),
            Self::HistoryEnd(u) => f.debug_tuple("HistoryEnd").field(u).finish(),
        }
    }
}

fn write_padded(v: &mut Vec<u8>, s: &[u8], max: usize, field: Field) -> Result<()> {
    if s.len() > max {
        return Err(oor(field, v.len()));
    }
    v.push(s.len() as u8);
    v.extend_from_slice(s);
    v.resize(v.len() + max - s.len(), 0);
    Ok(())
}

fn read_padded(r: &mut Reader<'_>, max: usize, field: Field) -> Result<Vec<u8>> {
    let at = r.offset();
    let len = usize::from(r.u8()?);
    if len > max {
        return Err(oor(field, at));
    }
    let raw = r.bytes(max)?;
    let (s, pad) = raw.split_at(len);
    if let Some(i) = pad.iter().position(|&b| b != 0) {
        return Err(WireError::new(ErrorKind::PaddingNonZero, at + 1 + len + i));
    }
    Ok(s.to_vec())
}

fn write_records(v: &mut Vec<u8>, recs: &[Record], list: RecordList) -> Result<()> {
    if recs.is_empty() || recs.len() > usize::from(u16::MAX) {
        return Err(oor(Field::DevlinkCount, 1));
    }
    v.extend_from_slice(&(recs.len() as u16).to_be_bytes());
    for rec in recs {
        if !list.kind_ok(rec.kind) {
            return Err(oor(Field::DevlinkRecordKind, v.len()));
        }
        if rec.kind == state_kind::PADDING && matches!(list, RecordList::State) && rec.body.iter().any(|&b| b != 0) {
            return Err(WireError::new(ErrorKind::PaddingNonZero, v.len() + DEVLINK_RECORD_HEADER_LEN));
        }
        if rec.body.len() > DEVLINK_SEALED_PLAIN_MAX {
            return Err(oor(Field::DevlinkLen, v.len() + 2));
        }
        v.push(rec.kind);
        v.push(DEVLINK_VERSION);
        v.extend_from_slice(&(rec.body.len() as u32).to_be_bytes());
        v.extend_from_slice(&rec.body);
    }
    Ok(())
}

fn read_records(r: &mut Reader<'_>, list: RecordList) -> Result<Vec<Record>> {
    let at = r.offset();
    let n = usize::from(r.u16()?);
    if n == 0 {
        return Err(oor(Field::DevlinkCount, at));
    }
    // Allocate no more than the input can hold.
    let mut out = Vec::with_capacity(n.min(r.remaining() / DEVLINK_RECORD_HEADER_LEN));
    for _ in 0..n {
        let at = r.offset();
        let kind = r.u8()?;
        if !list.kind_ok(kind) {
            return Err(oor(Field::DevlinkRecordKind, at));
        }
        if r.u8()? != DEVLINK_VERSION {
            return Err(WireError::new(ErrorKind::UnknownVersion, at + 1));
        }
        let len = r.u32()? as usize;
        if len > r.remaining() {
            return Err(oor(Field::DevlinkLen, at + 2));
        }
        let body_at = r.offset();
        let body = Zeroizing::new(r.bytes(len)?.to_vec());
        if kind == state_kind::PADDING
            && matches!(list, RecordList::State)
            && let Some(i) = body.iter().position(|&b| b != 0)
        {
            return Err(WireError::new(ErrorKind::PaddingNonZero, body_at + i));
        }
        out.push(Record { kind, body });
    }
    Ok(out)
}

fn encode_entry(v: &mut Vec<u8>, e: &DeviceEntry) {
    v.extend_from_slice(&e.device_id);
    v.extend_from_slice(&e.dsk_pub[..]);
    v.extend_from_slice(&e.dik_pub[..]);
    v.extend_from_slice(&e.added_at.to_be_bytes());
}

fn decode_entry(r: &mut Reader<'_>) -> Result<DeviceEntry> {
    let at = r.offset();
    let device_id = *r.array::<DEVICE_ID_LEN>()?;
    if device_id == [0u8; DEVICE_ID_LEN] {
        return Err(oor(Field::Device, at));
    }
    let dsk_pub = boxed::<HYBRID_PUBLIC_KEY_LEN>(r)?;
    let dik_pub = boxed::<XWING_PUBLIC_KEY_LEN>(r)?;
    // N sends `added_at = 0`; E sets the field itself (§2.5 step 1, Q-M5a-11).
    let at = r.offset();
    let added_at = r.u64()?;
    if added_at != 0 {
        return Err(oor(Field::Device, at));
    }
    Ok(DeviceEntry { device_id, dsk_pub, dik_pub, added_at })
}

impl SealedInner {
    pub fn inner_type(&self) -> u8 {
        use inner_type::*;
        match self {
            Self::AccountHello(_) => ACCOUNT_HELLO,
            Self::JoinAnswer(_) => JOIN_ANSWER,
            Self::DeviceOffer(_) => DEVICE_OFFER,
            Self::StateRecords(_) => STATE_RECORDS,
            Self::Stored(_) => STORED,
            Self::HistoryRecords(_) => HISTORY_RECORDS,
            Self::HistoryAck(_) => HISTORY_ACK,
            Self::Resume(_) => RESUME,
            Self::Abort(_) => ABORT,
            Self::HistorySeek(_) => HISTORY_SEEK,
            Self::HistoryEnd(_) => HISTORY_END,
        }
    }

    /// The plaintext's length (records unchecked).
    pub fn encoded_len(&self) -> usize {
        let records = |r: &[Record]| 2 + r.iter().map(|x| DEVLINK_RECORD_HEADER_LEN + x.body.len()).sum::<usize>();
        1 + match self {
            Self::AccountHello(_) => 1 + DISPLAY_NAME_MAX + 1 + 1 + DEVICE_LABEL_MAX + 32,
            Self::JoinAnswer(_) => 1 + 1 + DEVICE_LABEL_MAX,
            Self::DeviceOffer(_) => MANIFEST_DEVICE_ENTRY_LEN + PREKEY_RECORD_LEN,
            Self::StateRecords(r) | Self::HistoryRecords(r) => records(r),
            Self::Stored(_) => 32,
            Self::HistoryAck(_) | Self::Resume(_) | Self::HistoryEnd(_) => 8,
            Self::Abort(_) => 1,
            Self::HistorySeek(_) => 16,
        }
    }

    /// The plaintext, at most `DEVLINK_SEALED_PLAIN_MAX` bytes. The buffer is sized once, so no
    /// reallocation leaves an unwiped copy of the records behind.
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        let len = self.encoded_len();
        if len > DEVLINK_SEALED_PLAIN_MAX {
            return Err(oor(Field::DevlinkLen, 0));
        }
        let mut v = Zeroizing::new(Vec::with_capacity(len));
        v.push(self.inner_type());
        match self {
            Self::AccountHello(h) => {
                write_padded(&mut v, &h.name, DISPLAY_NAME_MAX, Field::Name)?;
                if h.device_count == 0 || h.device_count > MANIFEST_MAX_DEVICES {
                    return Err(oor(Field::DeviceCount, v.len()));
                }
                v.push(h.device_count);
                write_padded(&mut v, &h.label, DEVICE_LABEL_MAX, Field::DeviceLabel)?;
                if h.node_again == [0; 32] {
                    return Err(oor(Field::DevlinkValue, v.len()));
                }
                v.extend_from_slice(&h.node_again);
            }
            Self::JoinAnswer(a) => {
                if !a.accept && !a.label.is_empty() {
                    return Err(oor(Field::DeviceLabel, 2));
                }
                v.push(u8::from(a.accept));
                write_padded(&mut v, &a.label, DEVICE_LABEL_MAX, Field::DeviceLabel)?;
            }
            Self::DeviceOffer(o) => {
                if o.entry.device_id == [0u8; DEVICE_ID_LEN] || o.prekey.device_id != o.entry.device_id || o.entry.added_at != 0 {
                    return Err(oor(Field::Device, 1));
                }
                encode_entry(&mut v, &o.entry);
                v.extend_from_slice(&o.prekey.encode());
            }
            Self::StateRecords(recs) => write_records(&mut v, recs, RecordList::State)?,
            Self::Stored(h) => v.extend_from_slice(h),
            Self::HistoryRecords(recs) => write_records(&mut v, recs, RecordList::History)?,
            Self::HistoryAck(u) | Self::Resume(u) | Self::HistoryEnd(u) => v.extend_from_slice(&u.to_be_bytes()),
            Self::Abort(a) => v.push(*a as u8),
            Self::HistorySeek(c) => {
                if c == &[0u8; 16] {
                    return Err(oor(Field::DevlinkValue, 1));
                }
                v.extend_from_slice(c);
            }
        }
        if v.len() > DEVLINK_SEALED_PLAIN_MAX {
            return Err(oor(Field::DevlinkLen, 0));
        }
        Ok(v)
    }

    pub fn decode(plain: &[u8]) -> Result<Self> {
        use inner_type::*;
        if plain.len() > DEVLINK_SEALED_PLAIN_MAX {
            return Err(oor(Field::DevlinkLen, 0));
        }
        let mut r = Reader::new(plain);
        let m = match r.u8()? {
            ACCOUNT_HELLO => {
                let name = read_padded(&mut r, DISPLAY_NAME_MAX, Field::Name)?;
                let at = r.offset();
                let device_count = r.u8()?;
                if device_count == 0 || device_count > MANIFEST_MAX_DEVICES {
                    return Err(oor(Field::DeviceCount, at));
                }
                let label = read_padded(&mut r, DEVICE_LABEL_MAX, Field::DeviceLabel)?;
                let at = r.offset();
                let node_again = *r.array::<32>()?;
                if node_again == [0; 32] {
                    return Err(oor(Field::DevlinkValue, at));
                }
                Self::AccountHello(AccountHello { name, device_count, label, node_again })
            }
            JOIN_ANSWER => {
                let at = r.offset();
                let accept = match r.u8()? {
                    0 => false,
                    1 => true,
                    _ => return Err(oor(Field::DevlinkAccept, at)),
                };
                let label = read_padded(&mut r, DEVICE_LABEL_MAX, Field::DeviceLabel)?;
                if !accept && !label.is_empty() {
                    return Err(oor(Field::DeviceLabel, at + 1));
                }
                Self::JoinAnswer(JoinAnswer { accept, label })
            }
            DEVICE_OFFER => {
                let entry = decode_entry(&mut r)?;
                let at = r.offset();
                let prekey = PrekeyRecord::decode(r.bytes(PREKEY_RECORD_LEN)?).map_err(|e| WireError::new(e.kind, e.offset + at))?;
                if prekey.device_id != entry.device_id {
                    return Err(oor(Field::Device, at + 2));
                }
                Self::DeviceOffer(Box::new(DeviceOffer { entry, prekey }))
            }
            STATE_RECORDS => Self::StateRecords(read_records(&mut r, RecordList::State)?),
            STORED => Self::Stored(*r.array()?),
            HISTORY_RECORDS => Self::HistoryRecords(read_records(&mut r, RecordList::History)?),
            HISTORY_ACK => Self::HistoryAck(r.u64()?),
            RESUME => Self::Resume(r.u64()?),
            ABORT => {
                let at = r.offset();
                Self::Abort(AbortReason::from_u8(r.u8()?, at)?)
            }
            HISTORY_SEEK => {
                let c = *r.array::<16>()?;
                if c == [0u8; 16] {
                    return Err(oor(Field::DevlinkValue, 1));
                }
                Self::HistorySeek(c)
            }
            HISTORY_END => Self::HistoryEnd(r.u64()?),
            _ => return Err(WireError::new(ErrorKind::UnknownType, 0)),
        };
        r.finish()?;
        Ok(m)
    }
}

/// `DeviceOffer`'s plaintext length.
pub const DEVICE_OFFER_PLAIN_LEN: usize = 1 + MANIFEST_DEVICE_ENTRY_LEN + PREKEY_RECORD_LEN;

// ------------------------------------------------------------------------------ carriage

/// One part of a device-link message, the body of a link-control frame (same header as
/// `RoutePart`, channel `CHANNEL_DEVLINK`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DevlinkPart {
    pub msg_type: u8,
    pub msg_seq: u16,
    pub part: u16,
    pub parts: u16,
    pub data: Vec<u8>,
}

impl DevlinkPart {
    pub fn encode(&self) -> Result<Vec<u8>> {
        if self.parts == 0 || self.parts > ROUTE_MSG_PARTS_MAX || self.part >= self.parts || self.data.is_empty() {
            return Err(oor(Field::DevlinkPart, 4));
        }
        let mut v = Vec::with_capacity(PART_HEADER_LEN + self.data.len());
        v.push(CHANNEL_DEVLINK);
        v.push(self.msg_type);
        v.extend_from_slice(&self.msg_seq.to_be_bytes());
        v.extend_from_slice(&self.part.to_be_bytes());
        v.extend_from_slice(&self.parts.to_be_bytes());
        v.extend_from_slice(&self.data);
        Ok(v)
    }

    pub fn decode(body: &[u8]) -> Result<Self> {
        let mut r = Reader::new(body);
        if r.u8()? != CHANNEL_DEVLINK {
            return Err(oor(Field::DevlinkPart, 0));
        }
        let msg_type = r.u8()?;
        let msg_seq = r.u16()?;
        let part = r.u16()?;
        let parts = r.u16()?;
        if parts == 0 || parts > ROUTE_MSG_PARTS_MAX || part >= parts {
            return Err(oor(Field::DevlinkPart, 4));
        }
        let data = r.bytes(r.remaining())?.to_vec();
        if data.is_empty() {
            return Err(oor(Field::DevlinkPart, PART_HEADER_LEN));
        }
        Ok(Self { msg_type, msg_seq, part, parts, data })
    }
}

/// Splits a message into parts for frames of body capacity `cap`.
pub fn split(msg: &DevlinkMsg, msg_seq: u16, cap: usize) -> Result<Vec<DevlinkPart>> {
    let data = msg.encode()?;
    let room = cap.checked_sub(PART_HEADER_LEN).filter(|r| *r > 0).ok_or_else(|| oor(Field::DevlinkPart, 0))?;
    let chunks: Vec<&[u8]> = data.chunks(room).collect();
    if chunks.len() > usize::from(ROUTE_MSG_PARTS_MAX) {
        return Err(oor(Field::DevlinkPart, 0));
    }
    let parts = chunks.len() as u16;
    Ok(chunks.into_iter().enumerate().map(|(i, c)| DevlinkPart { msg_type: msg.msg_type(), msg_seq, part: i as u16, parts, data: c.to_vec() }).collect())
}

/// Reassembly of one direction's device-link messages: parts arrive in order, and a message
/// gathers at most `DEVLINK_MSG_MAX` bytes. Any error aborts the session (§2.6).
#[derive(Default, Debug)]
pub struct DevlinkReassembly {
    next_seq: u16,
    pending: Option<(u8, u16, u16, Vec<u8>)>,
}

impl DevlinkReassembly {
    /// Feeds one part. `Ok(Some(m))`: a message; `Ok(None)`: more parts to come.
    pub fn push(&mut self, p: DevlinkPart) -> Result<Option<DevlinkMsg>> {
        match &mut self.pending {
            None => {
                if p.part != 0 || p.msg_seq != self.next_seq {
                    return Err(oor(Field::DevlinkPart, 2));
                }
                if p.data.len() > DEVLINK_MSG_MAX {
                    return Err(oor(Field::DevlinkLen, 0));
                }
                self.pending = Some((p.msg_type, p.parts, 1, p.data));
            }
            Some((ty, parts, got, data)) => {
                if p.msg_seq != self.next_seq || p.msg_type != *ty || p.parts != *parts || p.part != *got {
                    return Err(oor(Field::DevlinkPart, 2));
                }
                if data.len() + p.data.len() > DEVLINK_MSG_MAX {
                    return Err(oor(Field::DevlinkLen, 0));
                }
                data.extend_from_slice(&p.data);
                *got += 1;
            }
        }
        let done = matches!(&self.pending, Some((_, parts, got, _)) if got == parts);
        if !done {
            return Ok(None);
        }
        let Some((ty, _, _, data)) = self.pending.take() else { return Ok(None) };
        self.next_seq = self.next_seq.wrapping_add(1);
        DevlinkMsg::decode(ty, &data).map(Some)
    }
}
