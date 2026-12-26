//! The device-link driver (M5a §2): E's side ([`ELink`]) and N's side ([`NLink`]) around the pure
//! layers of `hp-identity` (`devlink` for the handshake and the sealed channel, `devstate` and
//! `transfer` for the account state, `devhistory` for the history copy) and this crate's
//! [`crate::linkhistory`] for the store side of the copy.
//!
//! Both are state machines: every input (a frame from a link, a link going up or down, a user
//! command, a tick) returns the outputs ([`DlOut`]). Time and randomness come from the caller.
//! The store, the account, the vault and the user authentication are passed in for the call that
//! needs them. The engine (`engine.rs`) routes `CHANNEL_DEVLINK` control frames and ticks here,
//! and carries out what comes back: frames to send, links to dial, a snapshot to take off its
//! thread, the publish at E's commit point, N's store to open, graph nodes and view effects.
//!
//! **Framing.** A device-link message travels as `DevlinkPart`s in control frames (§2.2); each
//! link has its own sending `msg_seq` and its own reassembly. A part that does not fit the
//! sequence aborts that link's session with `BadRecord`.
//!
//! **E** (§2.1 to §2.7):
//! 1. `start`: a code with E's LAN hints; one at a time.
//! 2. `Hello`s are checked at most `LINK_HELLO_RATE` a second per link (every `Hello` on a link
//!    counts, over a rolling second); a wrong proof is counted, and the 8th shows `CodeAttacked`.
//!    The first valid one binds the code; a second valid one before the commit point aborts both
//!    sessions with `CodeSeenTwice`, and after it gets no answer.
//! 3. The handshake, then the digits typed on E (`confirm`, with the user authentication, which
//!    unlocks `root_seed`), `AccountHello`, N's `JoinAnswer` and `DeviceOffer`.
//! 4. At the `DeviceOffer` E checks the device (§2.5 step 1), builds the new manifest (not
//!    stored) and sends the whole state.
//! 5. **The commit point** is `Stored` with the `End` hash. In one transaction E stores the new
//!    manifest, the pending-publish row (`manifest_publish_pending`, which the next start
//!    publishes if E stops before the publish goes out), N's prekey record, N's label and N's
//!    marks (§4.3). Then [`DlOut::Publish`]. A wrong hash gets an `Abort` and nothing is stored,
//!    and so does an own manifest that changed since the `DeviceOffer`. The code is burned.
//! 6. The history copy, with the resume keeper, until the final `HistoryAck` or the end of
//!    `HISTORY_RESUME` after a drop. E's plan is fixed at the commit point (the snapshot).
//! 7. The verdict (§2.5 step 7): any `HistoryAck`, or a message from N's device in a normal
//!    session ([`ELink::seen_device`]), confirms N. Without one by the end of the resume window,
//!    E offers to remove the device, and withdraws the offer if one comes later.
//! 8. A restart: what a copy needs to go on, and the verdict that is still open, are in the store
//!    ([`crate::linkresume`]); [`ELink::restore`] takes them up again.
//!
//! **N** (§2.2 to §2.7):
//! 1. `start` with the code: N dials each hint in turn, and sends `Hello` on the first link up.
//! 2. The handshake; N shows the digits at `Confirm`, the account at `AccountHello`, and its user
//!    accepts or declines (`answer`). N generates its device keys and first signed prekey.
//! 3. The state stream goes into a new store in a temporary directory (`create_from_link_pending`),
//!    then `Stored`. **N renames the directory into place only on a `HistoryRecords`, a
//!    `HistoryEnd` or a `ResumeOffer`** ([`DlOut::Ready`]). An `Abort` before that, or no
//!    confirmation within `HISTORY_RESUME`, deletes it.
//! 4. The history copy: each commit is one transaction ([`crate::linkhistory::Importer`]), then
//!    its `HistoryAck`. After a drop N dials the hints again and resumes, within `HISTORY_RESUME`
//!    from each drop; after a restart too ([`NLink::restore`]), within it from the last commit. A
//!    copy that ends before its end leaves a mark in the store, and every start says so.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};

use hp_crypto::SecretBytes;
use hp_identity::account::{self, Account};
use hp_identity::devhistory::{Acked, HistoryReceiver, HistorySender};
use hp_identity::devlink::{on_resume_hello, plain_abort, CodeHolder, Digits, EHandshake, HelloOutcome, Joiner, Outgoing, ResumeKeeper, ResumeStart, Resumable, Session};
use hp_identity::devstate::{pack, Read, StateReader, StateWriter};
use hp_identity::keys::{AccountKeys, DeviceKeys};
use hp_identity::manifest::ManifestDecision;
use hp_identity::IdentityError;
use hp_platform::{KeyVault, UserAuth};
use hp_store::sql::params;
use hp_store::{PendingStore, Store};
use hp_wire::consts::{HISTORY_RESUME, HISTORY_TXN_RECORDS, LINK_CODE_LIFETIME, LINK_CONFIRM_TIMEOUT, LINK_HELLO_RATE, LINK_OFFER_TIMEOUT, LINK_TRANSFER_IDLE, MANIFEST_MAX_DEVICES};
use hp_wire::devlink::{msg_type, AbortReason, AccountHello, DeviceOffer, DevlinkMsg, DevlinkPart, DevlinkReassembly, JoinAnswer, LinkCode, LinkHint, SealedInner};
use hp_wire::devrecord::StateItem;
use hp_wire::frame::FrameSize;
use hp_wire::sync::sync_kind;
use hp_wire::route::PART_HEADER_LEN;
use hp_wire::{DeviceEntry, PrekeyRecord};
use rand_core::CryptoRng;
use zeroize::Zeroizing;

use crate::linkhistory::{fresh, Finish, Importer, NewNode, ReadAhead, Snapshot};
use crate::linkresume;
use crate::view::Effect;

type LinkId = u64;

const fn ms(d: core::time::Duration) -> u64 {
    d.as_millis() as u64
}

/// A timer's base after the clock went back: never later than `now`. A wrong clock (a year
/// ahead or behind, then right) can stretch a timer by at most its own length.
fn clamp_base(t: &mut u64, now: u64) {
    if *t > now {
        *t = now;
    }
}

/// A deadline set `span` after some base: never more than `span` past `now`.
fn clamp_deadline(t: &mut u64, now: u64, span: u64) {
    if *t > now.saturating_add(span) {
        *t = now.saturating_add(span);
    }
}

/// How long N gives a hint's dial after the last one began, and a link's other end to answer
/// `Hello` while there is another to try: half of `LINK_OFFER_TIMEOUT`, which is the QUIC connect
/// timeout and then the same again for E's answer (its doc in `consts.rs`).
const HINT_DIAL_MS: u64 = ms(LINK_OFFER_TIMEOUT) / 2;

/// N starts the next hint's dial this long after the last, without giving up on the earlier ones
/// (the connection attempt delay of RFC 8305; node-local). A PC can list a VPN's or a virtual
/// adapter's address first.
const HINT_STAGGER_MS: u64 = 250;

/// How long nothing may come on the link of a copy before N goes on over another link to E's node that
/// is up (node-local). An app that is killed says no goodbye: it is back within a second, but N held its
/// dead link until that ran out after 30 s (the Stand-in's phone, issue #1, 8097626356).
const LINK_SILENT_MS: u64 = 2_000;

// ------------------------------------------------------------------------------- outputs

/// Why a link failed, as the user is told.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Failure {
    /// The session aborted, by this side or the other.
    Aborted(AbortReason),
    /// N: no `Offer` within `LINK_OFFER_TIMEOUT` of its `Hello`, or the code's time had passed.
    CodeExpired,
    /// N: no hint could be reached.
    Unreachable,
    /// N: the store could not be made or renamed.
    Storage,
    /// N: nothing confirmed `Stored` within `HISTORY_RESUME`; the new store is deleted.
    NotConfirmed,
}

/// What the user sees. The engine turns these into `api::Event`s (step 7).
#[derive(Debug, PartialEq, Eq)]
pub enum DlEvent {
    /// E: the code to show (text form).
    Code(Zeroizing<String>),
    /// E: the 8th wrong proof in this code's life; the code stays live.
    CodeAttacked,
    /// E: the code ended unused.
    CodeExpired,
    /// E: the digits typed were wrong; `left` tries remain.
    WrongDigits { left: u32 },
    /// E: waiting for the user to type the digits shown on N.
    WaitingForDigits,
    /// N: the six digits to show.
    Digits(u32),
    /// N: the account E offers, for its user to accept or decline (`NLink::answer`).
    Account { name: String, existing_label: String, device_count: u8 },
    /// E: the state is on its way to N.
    SendingAccount,
    /// N: the state is being stored.
    Storing,
    /// E at its commit point: N is in the manifest, published.
    DeviceAdded { device: [u8; 16], label: String },
    /// N: the store is in place and opened (follows [`DlOut::Ready`]).
    Linked,
    /// Either side: the history copy has ended; `complete` when every record arrived.
    HistoryCopied { conversations: u32, complete: bool },
    /// E: N confirmed (a `HistoryAck` or a normal-session message): the link is done.
    LinkDone { device: [u8; 16] },
    /// E: N never confirmed within the resume window: offer the user to remove it (§2.5 step 7).
    OfferRemove { device: [u8; 16] },
    /// E: N confirmed after all: the offer is withdrawn.
    OfferWithdrawn { device: [u8; 16] },
    /// Either side: the link failed before the commit point (E), or before N was linked (N).
    Failed(Failure),
    /// N after its rename: the session ended early; N stays linked, the history is incomplete.
    HistoryIncomplete,
}

/// What a driver asks of the engine.
pub enum DlOut {
    /// A control-frame body (an encoded `DevlinkPart`) for `link`, sent ahead of bundles.
    Frame { link: LinkId, body: Vec<u8> },
    Event(DlEvent),
    /// N: dial this hint.
    Dial(SocketAddr),
    /// N: close this link: a hint's that is not E's, or not needed any more.
    Close(LinkId),
    /// E: take [`Snapshot::take`] off the engine thread and give it to [`ELink::on_snapshot`].
    WantSnapshot { copy: u64 },
    /// E, after its commit point: send the stored manifest and N's prekey record (content
    /// `MANIFEST` and `PREKEY`) to every contact and to E's other own devices.
    Publish { prekey: Vec<u8> },
    /// N: its store is in place: open it as the account. Later calls pass it back as `store`.
    Ready(Box<Store>, Box<Account>),
    /// N: copied messages, for the session layer's graph in memory (`Device::restore_message`).
    Nodes(Vec<NewNode>),
    /// N: view effects of an import (held edits applied, receipts).
    Effects(Vec<Effect>),
    /// A copy's row changes where the driver has no store at hand: give it to [`note`].
    Note(Note),
}

/// What [`DlOut::Note`] says about a copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Note {
    /// E: the device has confirmed (§2.5 step 7).
    Confirmed { device: [u8; 16] },
    /// E: the copy to the device is over, whole or not.
    Over { device: [u8; 16] },
    /// N: its copy ended before its end.
    Incomplete,
}

/// Writes a [`Note`] into the store. What a failed write leaves is found at the next start.
pub fn note(store: &mut Store, n: Note) {
    let _ = match n {
        Note::Confirmed { device } => linkresume::out_confirmed(store, &device),
        Note::Over { device } => linkresume::out_over(store, &device),
        Note::Incomplete => linkresume::in_incomplete(store),
    };
}

impl core::fmt::Debug for DlOut {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        match self {
            Self::Frame { link, body } => write!(f, "Frame(link {link}, {} B)", body.len()),
            Self::Event(e) => write!(f, "Event({e:?})"),
            Self::Dial(_) => f.write_str("Dial(<hint>)"),
            Self::Close(l) => write!(f, "Close(link {l})"),
            Self::WantSnapshot { copy } => write!(f, "WantSnapshot({copy})"),
            Self::Publish { .. } => f.write_str("Publish"),
            Self::Ready(..) => f.write_str("Ready"),
            Self::Nodes(n) => write!(f, "Nodes({})", n.len()),
            Self::Effects(e) => write!(f, "Effects({})", e.len()),
            Self::Note(n) => write!(f, "Note({n:?})"),
        }
    }
}

fn ev(e: DlEvent) -> DlOut {
    DlOut::Event(e)
}

// ------------------------------------------------------------------------------- framing

/// One link's device-link carriage: the next `msg_seq` out, and the reassembly in.
#[derive(Default)]
struct Wire {
    seq: u16,
    reasm: DevlinkReassembly,
}

/// Splits `msg` into control-frame bodies, as `hp_wire::devlink::split` does.
fn frames(wires: &mut HashMap<LinkId, Wire>, link: LinkId, msg: &Outgoing, out: &mut Vec<DlOut>) {
    let w = wires.entry(link).or_default();
    let seq = w.seq;
    w.seq = w.seq.wrapping_add(1);
    let room = FrameSize::M.cap() - PART_HEADER_LEN;
    let chunks: Vec<&[u8]> = msg.1.chunks(room).collect();
    let parts = chunks.len() as u16;
    for (i, c) in chunks.into_iter().enumerate() {
        let p = DevlinkPart { msg_type: msg.0, msg_seq: seq, part: i as u16, parts, data: c.to_vec() };
        if let Ok(body) = p.encode() {
            out.push(DlOut::Frame { link, body });
        }
    }
}

/// One control-frame body from `link`: `Ok(Some((type, body)))` once a message is whole.
fn reassemble(wires: &mut HashMap<LinkId, Wire>, link: LinkId, body: &[u8]) -> Result<Option<Outgoing>, AbortReason> {
    let p = DevlinkPart::decode(body).map_err(|_| AbortReason::BadRecord)?;
    let w = wires.entry(link).or_default();
    match w.reasm.push(p) {
        Ok(Some(m)) => Ok(Some((m.msg_type(), m.encode().map_err(|_| AbortReason::BadRecord)?))),
        Ok(None) => Ok(None),
        Err(_) => {
            // the link's carriage is broken: start again on it
            *w = Wire::default();
            Err(AbortReason::BadRecord)
        }
    }
}

fn reason_of(e: &IdentityError) -> AbortReason {
    match e {
        IdentityError::LinkAborted(r) => *r,
        IdentityError::TooManyDevices => AbortReason::TooManyDevices,
        IdentityError::WrongAccountId => AbortReason::BadAccount,
        _ => AbortReason::Internal,
    }
}

/// Seals `inner` and frames it, or `Err` with the reason to abort.
fn send_sealed(wires: &mut HashMap<LinkId, Wire>, link: LinkId, sess: &mut Session, inner: &SealedInner, out: &mut Vec<DlOut>) -> Result<(), AbortReason> {
    let m = sess.seal(inner).map_err(|e| reason_of(&e))?;
    frames(wires, link, &m, out);
    Ok(())
}

/// A sealed `Abort` if the session can still seal, else a plain one; the session ends.
fn abort_on(wires: &mut HashMap<LinkId, Wire>, link: LinkId, sess: Option<&mut Session>, reason: AbortReason, out: &mut Vec<DlOut>) {
    let sealed = sess.and_then(|s| {
        let m = s.seal(&SealedInner::Abort(reason)).ok();
        s.close();
        m
    });
    let m = match sealed {
        Some(m) => Some(m),
        None => plain_abort(reason).ok(),
    };
    if let Some(m) = m {
        frames(wires, link, &m, out);
    }
}

/// The own read-receipt setting, on unless set off (as the engine reads it).
fn read_receipts_on(store: &Store) -> bool {
    store.conn().query_row("SELECT value FROM settings WHERE key = 'read_receipts'", [], |r| r.get::<_, Vec<u8>>(0)).ok().and_then(|v| v.first().copied()).is_none_or(|b| b != 0)
}

fn padded_text(b: &[u8]) -> String {
    hp_identity::names::normalize_name(b)
}

fn hint_addr(h: &LinkHint) -> SocketAddr {
    match *h {
        LinkHint::V4 { addr, port } => SocketAddr::new(IpAddr::V4(Ipv4Addr::from(addr)), port),
        LinkHint::V6 { addr, port } => SocketAddr::new(IpAddr::V6(Ipv6Addr::from(addr)), port),
    }
}

/// E's LAN listener addresses as code hints: local addresses only (§2.1), IPv4 first, at most 4.
pub fn hints_of(addrs: &[SocketAddr]) -> Vec<LinkHint> {
    let mut v: Vec<LinkHint> = Vec::new();
    for fam in [4, 6] {
        for a in addrs {
            let h = match (fam, a.ip()) {
                (4, IpAddr::V4(ip)) => LinkHint::V4 { addr: ip.octets(), port: a.port() },
                (6, IpAddr::V6(ip)) => LinkHint::V6 { addr: ip.octets(), port: a.port() },
                _ => continue,
            };
            if h.is_local() && a.port() != 0 && !v.contains(&h) && v.len() < hp_wire::consts::LINK_CODE_HINTS_MAX {
                v.push(h);
            }
        }
    }
    v
}

// ------------------------------------------------------------------------------------- E

/// E's session before the commit point.
enum EStage {
    /// After the `Offer`, waiting for `Accept`.
    Handshake(Box<EHandshake>),
    /// Waiting for the user's digits.
    Digits,
    /// `AccountHello` sent, waiting for `JoinAnswer`.
    Join,
    /// Waiting for `DeviceOffer`.
    Offer,
    /// The state is sent, waiting for `Stored`.
    Stored,
}

struct EPre {
    link: LinkId,
    stage: EStage,
    sess: Option<Session>,
    /// The first valid `Hello`: `LINK_CONFIRM_TIMEOUT` runs from here to both confirmations.
    hello_ms: u64,
    /// The last message from N (`LINK_TRANSFER_IDLE` after the confirmations).
    last_ms: u64,
    /// Unlocked by the user's authentication at the digits; wiped when this ends.
    keys: Option<(SecretBytes<32>, AccountKeys)>,
    copy_history: bool,
    label_n: Vec<u8>,
    /// Built at the `DeviceOffer`, stored only at the commit point.
    manifest: Option<Vec<u8>>,
    /// The hash of the stored manifest that `manifest` was built on: at the commit point it must
    /// still be the stored one.
    built_on: [u8; 32],
    prekey_n: Vec<u8>,
    device_n: [u8; 16],
    /// Of the state sent to N, only its `Unblock` rows (kind 6): the commit point marks N for the
    /// ones it did not get. Nothing else of the stream, which starts with the root seed, is kept.
    sent: Vec<StateItem>,
    end_hash: [u8; 32],
}

/// E after its commit point: one history copy, its resume keeper and the verdict on N.
struct ECopy {
    id: u64,
    /// N: the own account and the new device (never a device id alone).
    account: [u8; 32],
    device: [u8; 16],
    link: Option<LinkId>,
    sess: Option<Session>,
    /// A `ResumeOffer` went out; the first sealed message must be `Resume`.
    resuming: bool,
    sender: Option<HistorySender>,
    snapshot: Option<Snapshot>,
    /// No session: the resume window ends here.
    until_ms: u64,
    last_ms: u64,
    confirmed: bool,
    offered: bool,
    /// The copy is over (final ack, window passed, or a bad message): no more resumes.
    over: bool,
    /// The snapshot failed: the copy ends with nothing in it, and E's user is told so.
    failed: bool,
    conversations: u32,
}

impl ECopy {
    /// The copy is over: no more resumes, and its secret goes from the store.
    fn end(&mut self, out: &mut Vec<DlOut>) {
        if !self.over {
            self.over = true;
            out.push(DlOut::Note(Note::Over { device: self.device }));
        }
    }
}

/// E's side of device linking.
pub struct ELink {
    /// The live code, whether `CodeAttacked` was shown, and its end (ms, whole minutes as in the
    /// code: `expires_min * 60 000`).
    code: Option<(CodeHolder, bool, u64)>,
    pre: Option<EPre>,
    copies: Vec<ECopy>,
    /// One per copy, same index (`on_resume_hello` takes the slice).
    keepers: Vec<ResumeKeeper>,
    wires: HashMap<LinkId, Wire>,
    hellos: HashMap<LinkId, VecDeque<u64>>,
    next_copy: u64,
    txn_records: u32,
    /// The port of the addresses in the live code.
    port: u16,
}

impl core::fmt::Debug for ELink {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "ELink(code {}, session {}, copies {})", self.code.is_some(), self.pre.is_some(), self.copies.len())
    }
}

impl Default for ELink {
    fn default() -> Self {
        Self::new()
    }
}

/// What a `Hello` rate check says.
fn over_rate(q: &mut VecDeque<u64>, now: u64) -> bool {
    while q.front().is_some_and(|t| now.saturating_sub(*t) >= 1_000 || *t > now) {
        q.pop_front();
    }
    q.push_back(now);
    q.len() > LINK_HELLO_RATE as usize
}

impl ELink {
    pub fn new() -> Self {
        Self { code: None, pre: None, copies: Vec::new(), keepers: Vec::new(), wires: HashMap::new(), hellos: HashMap::new(), next_copy: 1, txn_records: HISTORY_TXN_RECORDS, port: 0 }
    }

    /// Tests: N's ack rule at another `HISTORY_TXN_RECORDS` (L8).
    pub fn with_txn(txn_records: u32) -> Self {
        Self { txn_records, ..Self::new() }
    }

    /// At a start, before the LAN links come up: the copies that were under way go on, or their
    /// windows end at the next tick, with the verdicts that are still open. Returns the seed of the
    /// LAN identity by which N finds this device again, and the port that its code named; of two
    /// copies, the newer's.
    pub(crate) fn restore(&mut self, store: &mut Store, account: &[u8; 32], dik: &hp_crypto::XWingSecretKey, now: u64) -> Result<Option<(SecretBytes<32>, u16)>, hp_store::StoreError> {
        let mut node = None;
        for c in linkresume::out_load(store, dik, now)? {
            let mut e = ECopy {
                id: self.next_copy,
                account: *account,
                device: c.device,
                link: None,
                sess: None,
                resuming: false,
                sender: None,
                snapshot: None,
                until_ms: c.until_ms,
                last_ms: c.last_ms,
                confirmed: c.confirmed,
                offered: false,
                over: c.over,
                failed: c.failed,
                conversations: c.conversations,
            };
            self.next_copy += 1;
            let keeper = match c.keeper {
                Some(k) => {
                    node = c.node.or(node);
                    let (snap, left) = c.left.map_or((None, Vec::new()), |(s, l)| (Some(s), l));
                    e.sender = Some(HistorySender::restored(&left, self.txn_records));
                    e.snapshot = snap;
                    k
                }
                // its window has passed, now or before this start: only the verdict may be open
                None => ResumeKeeper::none(),
            };
            self.copies.push(e);
            self.keepers.push(keeper);
        }
        Ok(node)
    }

    /// The links its sessions run on (tests: a drop on purpose).
    pub fn links(&self) -> Vec<LinkId> {
        self.pre.iter().map(|p| p.link).chain(self.copies.iter().filter_map(|c| c.link)).collect()
    }

    /// A link session is between its first `Hello` and the commit point.
    pub fn busy(&self) -> bool {
        self.pre.is_some()
    }

    /// Whether E holds anything for `CHANNEL_DEVLINK` (a live code or a copy that may resume).
    pub fn listening(&self) -> bool {
        self.code.is_some() || self.in_session()
    }

    /// Whether a session or a copy needs E's LAN endpoint as it is (an unused code does not: the
    /// next `start` replaces it).
    pub fn in_session(&self) -> bool {
        self.pre.is_some() || self.copies.iter().any(|c| !c.over)
    }

    /// `LinkDevice`: a new code with E's LAN listener addresses. Refused while a session is past
    /// its first `Hello`; an unused code is replaced.
    pub fn start(&mut self, listen: &[SocketAddr], now: u64, rng: &mut dyn CryptoRng) -> Result<Vec<DlOut>, IdentityError> {
        if self.pre.is_some() {
            return Err(IdentityError::InvalidInput("a link is under way"));
        }
        let hints = hints_of(listen);
        if hints.is_empty() {
            return Err(IdentityError::InvalidInput("no LAN address to put in a code"));
        }
        self.port = hint_addr(&hints[0]).port();
        let (holder, code) = CodeHolder::new(rng, hints, now / 1_000)?;
        let text = code.to_text()?;
        let ends = u64::from(code.expires_min) * 60_000;
        if let Some((old, ..)) = self.code.as_mut() {
            old.burn();
        }
        self.code = Some((holder, false, ends));
        let _ = LINK_CODE_LIFETIME;
        Ok(vec![ev(DlEvent::Code(text))])
    }

    /// `CancelLink`: the session before the commit point ends with `Cancelled`, and the code is
    /// burned. A copy after the commit point is not cut off.
    pub fn cancel(&mut self) -> Vec<DlOut> {
        let mut out = Vec::new();
        if let Some((c, ..)) = self.code.as_mut() {
            c.burn();
        }
        self.code = None;
        if let Some(mut p) = self.pre.take() {
            abort_on(&mut self.wires, p.link, p.sess.as_mut(), AbortReason::Cancelled, &mut out);
            out.push(ev(DlEvent::Failed(Failure::Aborted(AbortReason::Cancelled))));
        }
        out
    }

    fn fail_pre(&mut self, reason: AbortReason, send: bool, out: &mut Vec<DlOut>) {
        if let Some(mut p) = self.pre.take() {
            if send {
                abort_on(&mut self.wires, p.link, p.sess.as_mut(), reason, out);
            }
            out.push(ev(DlEvent::Failed(Failure::Aborted(reason))));
        }
        // one code, one session (§2.1)
        if let Some((c, ..)) = self.code.as_mut() {
            c.burn();
        }
        self.code = None;
    }

    /// One control-frame body on `CHANNEL_DEVLINK` from `link`.
    pub fn on_frame(&mut self, link: LinkId, body: &[u8], store: &mut Store, account: &Account, now: u64, rng: &mut dyn CryptoRng) -> Vec<DlOut> {
        let mut out = Vec::new();
        let msg = match reassemble(&mut self.wires, link, body) {
            Ok(Some(m)) => m,
            Ok(None) => return out,
            Err(r) => {
                self.broken(link, r, &mut out);
                return out;
            }
        };
        let (ty, body) = msg;
        match ty {
            msg_type::HELLO => self.on_hello(link, &body, now, rng, &mut out),
            msg_type::RESUME_HELLO => self.on_resume_hello(link, &body, store, now, rng, &mut out),
            _ => {
                if self.pre.as_ref().is_some_and(|p| p.link == link) {
                    self.on_pre(ty, &body, store, account, now, rng, &mut out);
                } else if let Some(i) = self.copies.iter().position(|c| c.link == Some(link) && c.sess.is_some()) {
                    self.on_copy(i, ty, &body, store, now, &mut out);
                }
                // anything else on the channel is dropped without an answer (§2.2)
            }
        }
        out
    }

    /// A broken carriage on `link`: its session aborts.
    fn broken(&mut self, link: LinkId, r: AbortReason, out: &mut Vec<DlOut>) {
        if self.pre.as_ref().is_some_and(|p| p.link == link) {
            self.fail_pre(r, true, out);
        } else if let Some(c) = self.copies.iter_mut().find(|c| c.link == Some(link) && c.sess.is_some()) {
            abort_on(&mut self.wires, link, c.sess.as_mut(), r, out);
            c.sess = None;
            c.link = None;
            c.end(out);
        }
    }

    fn on_hello(&mut self, link: LinkId, body: &[u8], now: u64, rng: &mut dyn CryptoRng, out: &mut Vec<DlOut>) {
        if over_rate(self.hellos.entry(link).or_default(), now) {
            return; // dropped unchecked, not counted as a wrong proof
        }
        let Some((holder, shown, _)) = self.code.as_mut() else { return };
        match holder.on_hello(body, now / 1_000, rng) {
            Ok(HelloOutcome::Ignored { attacked }) => {
                if attacked && !*shown {
                    *shown = true;
                    out.push(ev(DlEvent::CodeAttacked));
                }
            }
            Ok(HelloOutcome::Bound(hs, offer)) => {
                frames(&mut self.wires, link, &offer, out);
                self.pre = Some(EPre {
                    link,
                    stage: EStage::Handshake(hs),
                    sess: None,
                    hello_ms: now,
                    last_ms: now,
                    keys: None,
                    copy_history: true,
                    label_n: Vec::new(),
                    manifest: None,
                    built_on: [0; 32],
                    sent: Vec::new(),
                    prekey_n: Vec::new(),
                    device_n: [0; 16],
                    end_hash: [0; 32],
                });
            }
            Ok(HelloOutcome::SeenTwice) => {
                if let Ok(m) = plain_abort(AbortReason::CodeSeenTwice) {
                    frames(&mut self.wires, link, &m, out);
                }
                self.fail_pre(AbortReason::CodeSeenTwice, true, out);
            }
            Err(_) => self.fail_pre(AbortReason::Internal, true, out),
        }
    }

    /// `ConfirmLink`: the digits shown on N, typed on E, and the user authentication that unlocks
    /// `root_seed` (§2.4 step 2).
    #[allow(clippy::too_many_arguments)]
    pub fn confirm(&mut self, digits: u32, copy_history: bool, store: &Store, account: &Account, vault: &mut dyn KeyVault, auth: &mut dyn UserAuth, now: u64) -> Vec<DlOut> {
        let mut out = Vec::new();
        let Some(p) = self.pre.as_mut() else { return out };
        let (EStage::Digits, Some(sess)) = (&p.stage, p.sess.as_mut()) else { return out };
        match sess.check_digits(digits) {
            Ok(Digits::Confirmed) => {}
            Ok(Digits::Wrong { left }) => {
                out.push(ev(DlEvent::WrongDigits { left }));
                return out;
            }
            Ok(Digits::Aborted) | Err(_) => {
                self.fail_pre(AbortReason::WrongDigits, true, &mut out);
                return out;
            }
        }
        let root = match account.root_seed(store, vault, auth) {
            Ok(r) => r,
            Err(_) => {
                self.fail_pre(AbortReason::AuthRefused, true, &mut out);
                return out;
            }
        };
        let keys = AccountKeys::derive(&root);
        let count = account::load_manifest(store, &account.account_id).ok().flatten().map_or(1, |(m, _)| m.devices.len()) as u8;
        let label: String = store.conn().query_row("SELECT label FROM own_device WHERE device_id = ?1", [&account.device.device_id[..]], |r| r.get::<_, Option<String>>(0)).ok().flatten().unwrap_or_default();
        let Ok(node_again) = hp_link::identity::node_id_of(&sess.resumable().node_seed(&account.device.dik)) else {
            self.fail_pre(AbortReason::Internal, true, &mut out);
            return out;
        };
        let hello = SealedInner::AccountHello(AccountHello { name: account.display_name.as_bytes().to_vec(), device_count: count.max(1), label: label.into_bytes(), node_again });
        p.keys = Some((root, keys));
        p.copy_history = copy_history;
        p.last_ms = now;
        let link = p.link;
        let Some(sess) = p.sess.as_mut() else { return out };
        match send_sealed(&mut self.wires, link, sess, &hello, &mut out) {
            Ok(()) => p.stage = EStage::Join,
            Err(r) => self.fail_pre(r, true, &mut out),
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn on_pre(&mut self, ty: u8, body: &[u8], store: &mut Store, account: &Account, now: u64, rng: &mut dyn CryptoRng, out: &mut Vec<DlOut>) {
        let Some(mut p) = self.pre.take() else { return };
        p.last_ms = now;
        // a plain `Abort` from N before keys, or after
        if ty == msg_type::ABORT {
            let reason = match DevlinkMsg::decode(ty, body) {
                Ok(DevlinkMsg::Abort { reason }) => reason,
                _ => AbortReason::BadRecord,
            };
            self.pre = Some(p);
            self.fail_pre(reason, false, out);
            return;
        }
        if let EStage::Handshake(hs) = p.stage {
            match hs.on_accept(ty, body) {
                Ok((sess, confirm)) => {
                    frames(&mut self.wires, p.link, &confirm, out);
                    p.sess = Some(sess);
                    p.stage = EStage::Digits;
                    out.push(ev(DlEvent::WaitingForDigits));
                    self.pre = Some(p);
                }
                Err(e) => {
                    p.stage = EStage::Digits;
                    self.pre = Some(p);
                    // no keys yet: a plain abort
                    if let Some(pp) = self.pre.as_mut() {
                        pp.sess = None;
                    }
                    self.fail_pre(reason_of(&e), true, out);
                }
            }
            return;
        }
        let link = p.link;
        let Some(sess) = p.sess.as_mut() else {
            self.pre = Some(p);
            self.fail_pre(AbortReason::Internal, true, out);
            return;
        };
        let inner = match sess.open(ty, body) {
            Ok(i) => i,
            Err(e) => {
                self.pre = Some(p);
                self.fail_pre(reason_of(&e), true, out);
                return;
            }
        };
        let r = match (&p.stage, inner) {
            (_, SealedInner::Abort(reason)) => {
                self.pre = Some(p);
                self.fail_pre(reason, false, out);
                return;
            }
            (EStage::Join, SealedInner::JoinAnswer(JoinAnswer { accept, label })) => {
                if accept {
                    p.label_n = label;
                    p.stage = EStage::Offer;
                    Ok(())
                } else {
                    Err(AbortReason::Declined)
                }
            }
            (EStage::Offer, SealedInner::DeviceOffer(offer)) => self.on_offer(&mut p, &offer, store, account, now, rng, out),
            (EStage::Stored, SealedInner::Stored(h)) => {
                if bool::from(subtle::ConstantTimeEq::ct_eq(&h[..], &p.end_hash[..])) {
                    self.commit(p, store, account, now, rng, out);
                    return;
                }
                Err(AbortReason::BadRecord)
            }
            _ => Err(AbortReason::BadRecord),
        };
        self.pre = Some(p);
        if let Err(r) = r {
            self.fail_pre(r, true, out);
        } else if let Some(pp) = self.pre.as_ref() {
            let _ = link == pp.link;
        }
    }

    /// N's `DeviceOffer` (§2.5 steps 1 to 3): the checks, the new manifest (not stored), and the
    /// whole state, sealed.
    #[allow(clippy::too_many_arguments)]
    fn on_offer(&mut self, p: &mut EPre, offer: &DeviceOffer, store: &mut Store, account: &Account, now: u64, rng: &mut dyn CryptoRng, out: &mut Vec<DlOut>) -> Result<(), AbortReason> {
        let Some((root, keys)) = p.keys.as_ref() else { return Err(AbortReason::Internal) };
        let e = &offer.entry;
        // N sends added_at 0; E sets it (Q-M5a-11)
        if e.added_at != 0 || e.device_id == [0u8; 16] || offer.prekey.device_id != e.device_id {
            return Err(AbortReason::BadRecord);
        }
        let Ok(Some((current, current_bytes))) = account::load_manifest(store, &account.account_id) else { return Err(AbortReason::Internal) };
        if current.devices.iter().any(|d| d.device_id == e.device_id) || current.revoked.contains(&e.device_id) {
            return Err(AbortReason::BadRecord);
        }
        if current.devices.len() >= usize::from(MANIFEST_MAX_DEVICES) {
            return Err(AbortReason::TooManyDevices);
        }
        let now_s = now / 1_000;
        let mut devices = current.devices.clone();
        devices.push(DeviceEntry { device_id: e.device_id, dsk_pub: e.dsk_pub.clone(), dik_pub: e.dik_pub.clone(), added_at: now_s });
        let mbytes = hp_identity::manifest::build_manifest(&keys.aik, devices, current.revoked.clone(), current.version, now_s, rng).map_err(|e| reason_of(&e))?;
        let m = hp_identity::manifest::verify_manifest(&mbytes, Some(&account.account_id)).map_err(|_| AbortReason::Internal)?;
        // the prekey record is signed by N's DSK, which the new manifest lists
        let prekey = offer.prekey.encode().to_vec();
        hp_identity::prekey::verify_prekey(&prekey, &m, None, now_s).map_err(|_| AbortReason::BadRecord)?;
        let items = hp_identity::transfer::export_state(store, account, root, &mbytes, &prekey).map_err(|e| reason_of(&e))?;
        let mut w = StateWriter::new();
        let mut recs = Vec::with_capacity(items.len() + 4);
        for i in &items {
            recs.push(w.push(i).map_err(|e| reason_of(&e))?);
        }
        // the rest is wiped here; the records are wiped as each message is sealed
        p.sent = items.into_iter().filter(|i| matches!(i, StateItem::SyncLww(l) if l.kind == sync_kind::UNBLOCK)).collect();
        recs.extend(w.finish().map_err(|e| reason_of(&e))?);
        let Some(Ok(StateItem::End { hash, .. })) = recs.last().map(StateItem::from_record) else { return Err(AbortReason::Internal) };
        p.end_hash = hash;
        let msgs = pack(recs).map_err(|e| reason_of(&e))?;
        let Some(sess) = p.sess.as_mut() else { return Err(AbortReason::Internal) };
        for m in msgs {
            send_sealed(&mut self.wires, p.link, sess, &m, out)?;
        }
        p.manifest = Some(mbytes);
        p.built_on = hp_crypto::hash(&current_bytes);
        p.prekey_n = prekey;
        p.device_n = e.device_id;
        p.stage = EStage::Stored;
        out.push(ev(DlEvent::SendingAccount));
        Ok(())
    }

    /// The commit point (§2.5 step 5): the manifest, the pending publish, N's prekey record, its
    /// label and its marks in one transaction, then the publish and the history copy.
    #[allow(clippy::too_many_arguments)]
    fn commit(&mut self, mut p: EPre, store: &mut Store, account: &Account, now: u64, rng: &mut dyn CryptoRng, out: &mut Vec<DlOut>) {
        let Some(mbytes) = p.manifest.take() else {
            self.pre = Some(p);
            self.fail_pre(AbortReason::Internal, true, out);
            return;
        };
        let Ok(m) = hp_wire::Manifest::decode(&mbytes) else {
            self.pre = Some(p);
            self.fail_pre(AbortReason::Internal, true, out);
            return;
        };
        // the manifest was built at the `DeviceOffer`. If the own manifest changed since (the user
        // removed a device, or another own device's newer one arrived), storing it would undo that
        // change: nothing is stored. No other writer can come between this and the transaction
        // below: the store is borrowed for both
        let unchanged = matches!(account::load_manifest(store, &account.account_id), Ok(Some((_, b))) if hp_crypto::hash(&b) == p.built_on);
        if !unchanged {
            self.pre = Some(p);
            self.fail_pre(AbortReason::Internal, true, out);
            return;
        }
        let rec = PrekeyRecord::decode(&p.prekey_n).ok();
        let label = padded_text(&p.label_n);
        let me = account.account_id;
        let device = p.device_n;
        // what the copy needs to go on after a restart, from here on
        let of = p.sess.as_ref().map(Session::resumable);
        let secret = of.as_ref().and_then(|o| linkresume::out_seal(store, o, &device, rng));
        let (port, history) = (self.port, p.copy_history);
        // one transaction: the manifest, N's marks (§4.3), and what is written here
        let r = account::accept_linked_manifest_with(store, &mbytes, &device, &p.sent, now, |tx| {
            tx.execute("INSERT INTO manifest_publish_pending (id, version) VALUES (1, ?1) ON CONFLICT (id) DO UPDATE SET version = excluded.version", [m.version as i64])?;
            if let Some(r) = &rec {
                tx.execute(
                    "INSERT INTO prekey (account_id, device_id, spk_id, created_s, record) VALUES (?1, ?2, ?3, ?4, ?5) \
                     ON CONFLICT (account_id, device_id) DO UPDATE SET spk_id = excluded.spk_id, created_s = excluded.created_s, record = excluded.record",
                    params![&me[..], &device[..], r.spk_id, r.created_at as i64, &p.prekey_n],
                )?;
            }
            tx.execute("INSERT INTO own_device (device_id, label, last_seen_ms) VALUES (?1, ?2, ?3) ON CONFLICT (device_id) DO UPDATE SET label = excluded.label", params![&device[..], &label, now as i64])?;
            if let (Some(o), Some(s)) = (&of, &secret) {
                linkresume::out_begin(tx, &device, s, o.th_hs(), port, history, now)?;
            }
            Ok(())
        });
        if !matches!(r, Ok((ManifestDecision::Store { .. }, _))) {
            // nothing was stored: an abort, never a publish
            self.pre = Some(p);
            self.fail_pre(AbortReason::Internal, true, out);
            return;
        }
        if let Some((c, ..)) = self.code.as_mut() {
            c.burn();
        }
        self.code = None;
        out.push(DlOut::Publish { prekey: core::mem::take(&mut p.prekey_n) });
        out.push(ev(DlEvent::DeviceAdded { device, label }));
        let Some(sess) = p.sess.take() else { return };
        let keeper = sess.resume_keeper();
        let id = self.next_copy;
        self.next_copy += 1;
        let mut c = ECopy {
            id,
            account: me,
            device,
            link: Some(p.link),
            sess: Some(sess),
            resuming: false,
            sender: None,
            snapshot: None,
            until_ms: now + ms(HISTORY_RESUME),
            last_ms: now,
            confirmed: false,
            offered: false,
            over: false,
            failed: false,
            conversations: 0,
        };
        if p.copy_history {
            out.push(DlOut::WantSnapshot { copy: id });
        } else {
            // no history: `HistoryEnd(0)` is E's first message after `Stored`
            c.sender = Some(HistorySender::with_txn(&[], self.txn_records));
        }
        self.copies.push(c);
        self.keepers.push(keeper);
        // `p` (the keys, the session's leftovers) is dropped and wiped here
        drop(p);
        let i = self.copies.len() - 1;
        self.pump(i, store, now, out);
    }

    /// The snapshot asked for by [`DlOut::WantSnapshot`].
    pub fn on_snapshot(&mut self, copy: u64, snapshot: Snapshot, store: &mut Store, now: u64) -> Vec<DlOut> {
        let mut out = Vec::new();
        let Some(i) = self.copies.iter().position(|c| c.id == copy) else { return out };
        let c = &mut self.copies[i];
        // if this can't be written, a start lists them anew: N leaves out what it has
        let _ = linkresume::out_listed(store, &c.device, Some(&snapshot));
        c.conversations = snapshot.plan.len() as u32;
        c.sender = Some(HistorySender::with_txn(&snapshot.plan, self.txn_records));
        c.snapshot = Some(snapshot);
        self.pump(i, store, now, &mut out);
        out
    }

    /// The snapshot could not be taken: the copy is empty. `HistoryEnd(0)` goes at once, so N is
    /// confirmed instead of waiting for E and giving up (6c, point 4a).
    pub fn on_snapshot_failed(&mut self, copy: u64, store: &mut Store, now: u64) -> Vec<DlOut> {
        let mut out = Vec::new();
        let Some(i) = self.copies.iter().position(|c| c.id == copy) else { return out };
        let c = &mut self.copies[i];
        let _ = linkresume::out_listed(store, &c.device, None);
        c.failed = true;
        c.sender = Some(HistorySender::with_txn(&[], self.txn_records));
        self.pump(i, store, now, &mut out);
        out
    }

    /// Loads units and sends what the window allows.
    fn pump(&mut self, i: usize, store: &mut Store, now: u64, out: &mut Vec<DlOut>) {
        let Some(c) = self.copies.get_mut(i) else { return };
        let (Some(link), Some(sess), Some(sender)) = (c.link, c.sess.as_mut(), c.sender.as_mut()) else { return };
        if c.resuming {
            return;
        }
        // load what the sender wants, send what the window allows, until neither moves: a sent
        // message makes room for more units. What is read ahead is this pump's only
        let mut ahead = ReadAhead::default();
        loop {
            if let Some(snap) = c.snapshot.as_ref() {
                let r = store.transaction(|tx, _| snap.load_wanted(tx, sender, &mut ahead, now));
                if r.is_err() {
                    abort_on(&mut self.wires, link, Some(sess), AbortReason::Internal, out);
                    c.sess = None;
                    c.end(out);
                    return;
                }
            }
            let mut sent = false;
            while let Some(m) = sender.next_message() {
                sent = true;
                if let Err(r) = send_sealed(&mut self.wires, link, sess, &m, out) {
                    abort_on(&mut self.wires, link, Some(sess), r, out);
                    c.sess = None;
                    c.end(out);
                    return;
                }
            }
            if !sent || !sender.wants_units() {
                return;
            }
        }
    }

    fn confirm_n(c: &mut ECopy, out: &mut Vec<DlOut>) {
        if !c.confirmed {
            c.confirmed = true;
            out.push(DlOut::Note(Note::Confirmed { device: c.device }));
            out.push(ev(DlEvent::LinkDone { device: c.device }));
            if c.offered {
                c.offered = false;
                out.push(ev(DlEvent::OfferWithdrawn { device: c.device }));
            }
        }
    }

    fn on_copy(&mut self, i: usize, ty: u8, body: &[u8], store: &mut Store, now: u64, out: &mut Vec<DlOut>) {
        let Some(c) = self.copies.get_mut(i) else { return };
        let (Some(link), Some(sess)) = (c.link, c.sess.as_mut()) else { return };
        c.last_ms = now;
        let inner = match sess.open(ty, body) {
            Ok(x) => x,
            Err(e) => {
                // a bad message after publishing: an abort, the resume entry dropped; the verdict
                // stays the confirmation rule's
                abort_on(&mut self.wires, link, Some(sess), reason_of(&e), out);
                c.sess = None;
                c.link = None;
                c.end(out);
                return;
            }
        };
        let mut bad = false;
        match inner {
            SealedInner::Resume(upto) if c.resuming => {
                c.resuming = false;
                if let Some(sender) = c.sender.as_mut() {
                    let r = store.transaction(|tx, _| {
                        let mut err = None;
                        let res = sender.on_resume(upto, |conv, id| match fresh(tx, conv, id, now) {
                            Ok(f) => f,
                            Err(e) => {
                                err = Some(e);
                                hp_identity::devhistory::Fresh::Expired
                            }
                        });
                        if let Some(e) = err {
                            return Err(e);
                        }
                        Ok(res.is_ok())
                    });
                    bad = !matches!(r, Ok(true));
                }
            }
            _ if c.resuming => bad = true,
            SealedInner::HistoryAck(upto) => {
                Self::confirm_n(c, out);
                let acked = c.sender.as_mut().map(|s| s.on_ack(upto));
                if matches!(acked, Some(Ok(Acked::Continue)))
                    && let Some(s) = c.sender.as_mut()
                {
                    // an ack that can't be written here comes a second time after a restart
                    let _ = linkresume::out_progress(store, &c.device, c.snapshot.as_ref(), &s.progress(), now);
                }
                match acked {
                    Some(Ok(Acked::Done)) => {
                        c.end(out);
                        if let Some(s) = c.sess.as_mut() {
                            s.close();
                        }
                        c.sess = None;
                        c.link = None;
                        out.push(ev(DlEvent::HistoryCopied { conversations: c.conversations, complete: !c.failed }));
                        return;
                    }
                    Some(Ok(Acked::Continue)) => {}
                    _ => bad = true,
                }
            }
            SealedInner::HistorySeek(conv) => {
                if let Some(s) = c.sender.as_mut() {
                    s.seek(&conv);
                }
            }
            SealedInner::Abort(_) => {
                c.sess = None;
                c.link = None;
                c.until_ms = now + ms(HISTORY_RESUME);
                return;
            }
            _ => bad = true,
        }
        if bad {
            let Some(c) = self.copies.get_mut(i) else { return };
            abort_on(&mut self.wires, link, c.sess.as_mut(), AbortReason::BadRecord, out);
            c.sess = None;
            c.link = None;
            c.end(out);
            return;
        }
        self.pump(i, store, now, out);
    }

    fn on_resume_hello(&mut self, link: LinkId, body: &[u8], store: &mut Store, now: u64, rng: &mut dyn CryptoRng, out: &mut Vec<DlOut>) {
        let Ok(Some((i, sess, offer))) = on_resume_hello(&mut self.keepers, body, rng) else { return };
        let Some(c) = self.copies.get_mut(i) else { return };
        if c.over {
            return; // the copy ended: no answer
        }
        // the nonce is stored before its offer goes out; if it can't be, N asks again with another
        if self.keepers.get(i).is_none_or(|k| linkresume::out_seen(store, &c.device, k, now).is_err()) {
            return;
        }
        // a valid ResumeHello replaces the old session at once, even while its link is up
        if let Some(old) = c.sess.as_mut() {
            old.close();
        }
        c.sess = Some(sess);
        c.link = Some(link);
        c.resuming = true;
        c.last_ms = now;
        frames(&mut self.wires, link, &offer, out);
    }

    /// A message from `account`'s device `device` opened in a normal session: N's confirmation
    /// (§2.5 step 7). The account is checked too: a contact can list any device id.
    pub fn seen_device(&mut self, account: &[u8; 32], device: &[u8; 16]) -> Vec<DlOut> {
        let mut out = Vec::new();
        for c in self.copies.iter_mut().filter(|c| c.account == *account && c.device == *device) {
            Self::confirm_n(c, &mut out);
        }
        out
    }

    /// `account`'s device `device` was removed (`RevokeDevice`, 6a): a copy to it ends at once,
    /// with a sealed `Abort` if its session is up; no resume, no offer to remove it.
    pub fn device_removed(&mut self, account: &[u8; 32], device: &[u8; 16]) -> Vec<DlOut> {
        let mut out = Vec::new();
        for c in self.copies.iter_mut().filter(|c| c.account == *account && c.device == *device) {
            if let Some(link) = c.link {
                abort_on(&mut self.wires, link, c.sess.as_mut(), AbortReason::Cancelled, &mut out);
            }
            c.sess = None;
            c.link = None;
            c.end(&mut out);
            // removed: nothing more to decide about it
            c.confirmed = true;
            c.offered = false;
        }
        out
    }

    /// `link` went down.
    pub fn on_link_down(&mut self, link: LinkId, now: u64) -> Vec<DlOut> {
        let mut out = Vec::new();
        self.wires.remove(&link);
        self.hellos.remove(&link);
        if self.pre.as_ref().is_some_and(|p| p.link == link) {
            self.fail_pre(AbortReason::Timeout, false, &mut out);
        }
        for c in self.copies.iter_mut().filter(|c| c.link == Some(link)) {
            c.sess = None;
            c.link = None;
            c.resuming = false;
            c.until_ms = now + ms(HISTORY_RESUME);
        }
        out
    }

    /// Timers: the code's life, the confirmation and idle timeouts, the resume windows.
    pub fn tick(&mut self, now: u64) -> Vec<DlOut> {
        let mut out = Vec::new();
        if let Some((_, _, ends)) = self.code.as_mut() {
            clamp_deadline(ends, now, ms(LINK_CODE_LIFETIME));
        }
        if let Some(p) = self.pre.as_mut() {
            clamp_base(&mut p.hello_ms, now);
            clamp_base(&mut p.last_ms, now);
        }
        for c in self.copies.iter_mut() {
            clamp_base(&mut c.last_ms, now);
            clamp_deadline(&mut c.until_ms, now, ms(HISTORY_RESUME));
        }
        if self.pre.is_none()
            && let Some((_, _, ends)) = self.code.as_ref()
            && now >= *ends
        {
            self.code = None;
            out.push(ev(DlEvent::CodeExpired));
        }
        if let Some(p) = self.pre.as_ref() {
            let confirmed = matches!(p.stage, EStage::Offer | EStage::Stored);
            let late = if confirmed { now >= p.last_ms + ms(LINK_TRANSFER_IDLE) } else { now >= p.hello_ms + ms(LINK_CONFIRM_TIMEOUT) };
            if late {
                self.fail_pre(AbortReason::Timeout, true, &mut out);
            }
        }
        for c in self.copies.iter_mut() {
            if let (Some(link), Some(sess)) = (c.link, c.sess.as_mut())
                && now >= c.last_ms + ms(LINK_TRANSFER_IDLE)
            {
                abort_on(&mut self.wires, link, Some(sess), AbortReason::Timeout, &mut out);
                c.sess = None;
                c.link = None;
                c.until_ms = now + ms(HISTORY_RESUME);
            }
            if c.sess.is_none() && !c.offered && now >= c.until_ms {
                if !c.over && !c.confirmed {
                    out.push(ev(DlEvent::HistoryCopied { conversations: 0, complete: false }));
                }
                c.end(&mut out);
                if !c.confirmed {
                    c.offered = true;
                    out.push(ev(DlEvent::OfferRemove { device: c.device }));
                }
            }
        }
        // a copy that is over and confirmed holds nothing any more
        let mut i = 0;
        while i < self.copies.len() {
            if self.copies[i].over && self.copies[i].confirmed {
                self.copies.remove(i);
                self.keepers.remove(i);
            } else {
                i += 1;
            }
        }
        out
    }
}

// ------------------------------------------------------------------------------------- N

enum NStage {
    /// Dialing the hints before `next_hint`; the next one at `until`, or giving up then if there is
    /// none left.
    Dialing { until: u64 },
    /// `Hello` sent; no `Offer` by `until` is `CodeExpired`.
    Offer { until: u64 },
    /// `Accept` sent.
    Confirm,
    /// The digits shown; waiting for `AccountHello`.
    AccountHello,
    /// The account shown; waiting for the user's answer.
    Answer,
    /// `DeviceOffer` sent; the state stream comes.
    State,
    /// `Stored` sent; waiting for E's confirmation.
    StoredSent,
    /// Renamed, copying history.
    Copy,
    /// Over (done or failed).
    Over,
}

/// N's side of device linking.
pub struct NLink {
    dir: PathBuf,
    code: Option<LinkCode>,
    hints: Vec<SocketAddr>,
    stage: NStage,
    link: Option<LinkId>,
    /// The hint to dial next, when the last one was dialed, and how many links came up.
    next_hint: usize,
    dialed_ms: u64,
    ups: usize,
    /// Links to other hints that came up while one waits for its `Offer`: the next to try if it
    /// does not answer, closed once it does.
    spares: VecDeque<(LinkId, [u8; 32])>,
    /// A `Hello` went out on some link.
    asked: bool,
    /// The node at the other end of `link`, and E's once its `Offer` is the code's. E keeps its
    /// LAN identity until the link is over (§2.2), so a resume goes to that node only.
    link_peer: Option<[u8; 32]>,
    e_node: Option<[u8; 32]>,
    /// E's node after a restart of its app, as its `AccountHello` named it.
    e_again: Option<[u8; 32]>,
    /// E's device id, once the state is stored.
    from: Option<[u8; 16]>,
    /// Another link to E's node that is up beside `link`, and whether it is to the node that E has after a
    /// restart: a resume takes it at once.
    e_other: Option<(LinkId, bool)>,
    /// `link` is to that node.
    again: bool,
    wires: HashMap<LinkId, Wire>,
    joiner: Option<Joiner>,
    sess: Option<Session>,
    hello_ms: u64,
    last_ms: u64,
    device: Option<DeviceKeys>,
    spk: Option<(Vec<u8>, SecretBytes<32>)>,
    reader: StateReader,
    items: Vec<StateItem>,
    pending: Option<PendingStore>,
    account: Option<[u8; 32]>,
    receiver: HistoryReceiver,
    importer: Importer,
    conversations: u32,
    /// A drop after `Stored`: the resume, its window, and the hint being dialed.
    resume: Option<ResumeStart>,
    /// What a resume uses, from `Stored` until the copy ends.
    of: Option<Resumable>,
    /// The resume window is open (since a drop, until a `ResumeOffer`): a further drop while it
    /// is, an unanswered attempt, does not start it again.
    window_open: bool,
    resume_until: u64,
    redial: Option<(usize, u64)>,
}

impl core::fmt::Debug for NLink {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("NLink(<redacted>)")
    }
}

impl NLink {
    /// `JoinWithCode`: the code's text form. N's store will be made at `dir`.
    pub fn start(dir: &Path, code: &str, now: u64) -> (Self, Vec<DlOut>) {
        Self::with_txn(dir, code, now, HISTORY_TXN_RECORDS)
    }

    /// Tests: another `HISTORY_TXN_RECORDS` (L8).
    pub fn with_txn(dir: &Path, code: &str, now: u64, txn: u32) -> (Self, Vec<DlOut>) {
        let mut n = Self::empty(dir, now, txn);
        let mut out = Vec::new();
        let code = match LinkCode::from_text(code) {
            Ok(c) => c,
            Err(_) => {
                out.push(ev(DlEvent::Failed(Failure::Aborted(AbortReason::BadRecord))));
                return (n, out);
            }
        };
        if now / 60_000 >= u64::from(code.expires_min) {
            out.push(ev(DlEvent::Failed(Failure::CodeExpired)));
            return (n, out);
        }
        n.hints = code.hints.iter().map(hint_addr).collect();
        n.code = Some(code);
        n.stage = NStage::Dialing { until: n.next_at(now) };
        if let Some(a) = n.hints.first() {
            out.push(DlOut::Dial(*a));
        }
        (n, out)
    }

    fn empty(dir: &Path, now: u64, txn: u32) -> Self {
        Self {
            dir: dir.to_path_buf(),
            code: None,
            hints: Vec::new(),
            stage: NStage::Over,
            link: None,
            next_hint: 1,
            dialed_ms: now,
            ups: 0,
            spares: VecDeque::new(),
            asked: false,
            link_peer: None,
            e_node: None,
            e_again: None,
            from: None,
            e_other: None,
            again: false,
            wires: HashMap::new(),
            joiner: None,
            sess: None,
            hello_ms: now,
            last_ms: now,
            device: None,
            spk: None,
            reader: StateReader::new(),
            items: Vec::new(),
            pending: None,
            account: None,
            receiver: HistoryReceiver::new(txn),
            importer: Importer::new(),
            conversations: 0,
            resume: None,
            of: None,
            window_open: false,
            resume_until: 0,
            redial: None,
        }
    }

    /// At a start with an account: the copy that was under way, if its window hasn't passed. It
    /// dials at the next tick. A copy that isn't whole and won't be gives its event, at every start.
    pub(crate) fn restore(store: &mut Store, account: &[u8; 32], now: u64) -> Result<(Option<Self>, Vec<DlOut>), hp_store::StoreError> {
        Self::restore_with(store, account, now, HISTORY_TXN_RECORDS)
    }

    pub(crate) fn restore_with(store: &mut Store, account: &[u8; 32], now: u64, txn: u32) -> Result<(Option<Self>, Vec<DlOut>), hp_store::StoreError> {
        let Some(c) = linkresume::in_load(store, now)? else { return Ok((None, Vec::new())) };
        let Some(of) = c.of else {
            return Ok((None, vec![DlOut::Note(Note::Incomplete), ev(DlEvent::HistoryCopied { conversations: c.conversations, complete: false })]));
        };
        let mut n = Self::empty(Path::new(""), now, txn);
        n.stage = NStage::Copy;
        n.account = Some(*account);
        n.from = Some(c.from);
        n.e_node = Some(c.e_node);
        n.e_again = Some(c.e_node_again);
        n.of = Some(of);
        n.hints = c.hints.iter().map(hint_addr).collect();
        n.conversations = c.conversations;
        n.receiver = HistoryReceiver::restored(c.upto, txn);
        n.last_ms = c.last_ms;
        n.window_open = true;
        n.resume_until = c.until_ms;
        n.redial = Some((0, now));
        Ok((Some(n), Vec::new()))
    }

    /// The own device that the history comes from, while a copy is under way, was removed: the copy
    /// ends (its row says so already).
    pub fn device_removed(&mut self, device: &[u8; 16]) -> Vec<DlOut> {
        let mut out = Vec::new();
        if matches!(self.stage, NStage::Copy) && self.from.as_ref() == Some(device) {
            self.abort(AbortReason::Cancelled, &mut out);
        }
        out
    }

    /// The link to E, while one is up (tests: a drop on purpose).
    pub fn link(&self) -> Option<LinkId> {
        self.link
    }

    /// Whether the link is still under way (the engine refuses `CreateAccount`,
    /// `RestoreAccount` and a second `JoinWithCode` while it is, the stand-in's point 2).
    pub fn active(&self) -> bool {
        !matches!(self.stage, NStage::Over)
    }

    /// The node stops. Before E's confirmation a link does not go on after a restart, so a store
    /// still waiting for it is closed and deleted now, not at the next start: it holds the account's
    /// keys. After it, the copy goes on at the next start.
    pub fn stop(mut self) {
        if let Some(p) = self.pending.take() {
            let _ = p.abandon();
        }
    }

    fn fail(&mut self, f: Failure, out: &mut Vec<DlOut>) {
        // a leftover that cannot be removed now is removed at the next start (M1a C4)
        if let Some(p) = self.pending.take() {
            let _ = p.abandon();
        }
        self.sess = None;
        self.joiner = None;
        self.resume = None;
        self.stage = NStage::Over;
        out.extend(self.spares.drain(..).map(|(l, _)| DlOut::Close(l)));
        out.push(ev(DlEvent::Failed(f)));
    }

    fn abort(&mut self, reason: AbortReason, out: &mut Vec<DlOut>) {
        if let Some(link) = self.link {
            abort_on(&mut self.wires, link, self.sess.as_mut(), reason, out);
        }
        if matches!(self.stage, NStage::Copy) {
            // after the rename N stays linked
            self.incomplete(out);
            out.push(ev(DlEvent::HistoryIncomplete));
            return;
        }
        self.fail(Failure::Aborted(reason), out);
    }

    /// After the rename, the copy ends before its end: N stays linked, and its store says so.
    fn incomplete(&mut self, out: &mut Vec<DlOut>) {
        self.stage = NStage::Over;
        self.sess = None;
        self.of = None;
        out.push(DlOut::Note(Note::Incomplete));
    }

    /// When the hint after the one just dialed goes, or N gives up if that was the last.
    fn next_at(&self, now: u64) -> u64 {
        now + if self.next_hint < self.hints.len() { HINT_STAGGER_MS } else { HINT_DIAL_MS }
    }

    /// Whether there is another address of the code to try: a link that is up, a hint not dialed
    /// yet, or a dial that may still succeed.
    fn another(&self, now: u64) -> bool {
        !self.spares.is_empty() || self.next_hint < self.hints.len() || (self.ups < self.hints.len() && now < self.dialed_ms + HINT_DIAL_MS)
    }

    /// The device on `link` is not E, or is silent: on to the next address (at the next tick).
    fn try_next(&mut self, now: u64) {
        if let Some(l) = self.link.take() {
            self.wires.remove(&l);
        }
        self.link_peer = None;
        self.joiner = None;
        self.stage = NStage::Dialing { until: if self.next_hint < self.hints.len() { now } else { self.dialed_ms + HINT_DIAL_MS } };
    }

    /// `Hello` on `link`: the first that came up, or the next to try. Each gets a fresh key and
    /// nonce; E binds its code to the first valid one it sees.
    fn say_hello(&mut self, link: LinkId, now: u64, rng: &mut dyn CryptoRng, out: &mut Vec<DlOut>) {
        let Some(code) = self.code.as_ref() else { return };
        match Joiner::start(code, rng) {
            Ok((j, hello)) => {
                self.link = Some(link);
                self.joiner = Some(j);
                self.asked = true;
                self.hello_ms = now;
                self.last_ms = now;
                frames(&mut self.wires, link, &hello, out);
                self.stage = NStage::Offer { until: now + ms(LINK_OFFER_TIMEOUT) };
            }
            Err(_) => self.fail(Failure::Aborted(AbortReason::Internal), out),
        }
    }

    /// `ResumeHello` on `link`, a link to E's node (§2.7): fresh keys from `resume_secret`.
    fn say_resume(&mut self, (link, again): (LinkId, bool), now: u64, rng: &mut dyn CryptoRng, out: &mut Vec<DlOut>) {
        let Some(of) = self.of.as_ref() else { return };
        if let Ok((start, hello)) = of.resume(rng) {
            self.link = Some(link);
            self.again = again;
            self.redial = None;
            self.resume = Some(start);
            self.last_ms = now;
            self.wires.insert(link, Wire::default());
            frames(&mut self.wires, link, &hello, out);
        }
    }

    /// A link to the node `peer` came up. `lan`: over the LAN; `dialed`: N opened it itself.
    ///
    /// Until E's `Offer`, only a LAN link that N dialed counts: such a link goes to one of the
    /// code's hints, and `Hello` holds the code's proof, so a device that opened a link to N gets
    /// nothing. After it, N knows E's node, and nothing goes to any other: once the account is open N
    /// also has links to others (found on the LAN, its relays), and a `ResumeHello` on one of them
    /// would wait there for `LINK_TRANSFER_IDLE`. Who opened a link to E's node does not
    /// matter then: after a drop, E may find N on the LAN and dial it first.
    pub fn on_link_up(&mut self, link: LinkId, peer: &[u8; 32], lan: bool, dialed: bool, now: u64, rng: &mut dyn CryptoRng) -> Vec<DlOut> {
        let mut out = Vec::new();
        if !lan {
            return out;
        }
        match self.stage {
            NStage::Dialing { .. } if dialed => {
                self.ups += 1;
                self.link_peer = Some(*peer);
                self.say_hello(link, now, rng, &mut out);
            }
            NStage::Offer { .. } if dialed => {
                self.ups += 1;
                self.spares.push_back((link, *peer));
            }
            // a dial of the code's that came up late: before the account, N has no other links
            NStage::Confirm | NStage::AccountHello | NStage::Answer | NStage::State if dialed => out.push(DlOut::Close(link)),
            NStage::StoredSent | NStage::Copy if self.e_node.as_ref() == Some(peer) || self.e_again.as_ref() == Some(peer) => {
                let new = (link, self.e_again.as_ref() == Some(peer));
                if self.link.is_none() && self.redial.is_some() {
                    self.say_resume(new, now, rng, &mut out);
                } else {
                    self.e_other = Some(new);
                    // E has started again, so the link from before is dead
                    if new.1 && !self.again {
                        self.take_other(now, rng, &mut out);
                    }
                }
            }
            _ => {}
        }
        out
    }

    /// The user's answer to the account shown (`ConfirmJoin`), with N's label.
    pub fn answer(&mut self, accept: bool, label: &str, now: u64, rng: &mut dyn CryptoRng) -> Vec<DlOut> {
        let mut out = Vec::new();
        let (NStage::Answer, Some(link)) = (&self.stage, self.link) else { return out };
        let Some(sess) = self.sess.as_mut() else { return out };
        let ans = SealedInner::JoinAnswer(JoinAnswer { accept, label: if accept { label.as_bytes().iter().copied().take(32).collect() } else { Vec::new() } });
        if send_sealed(&mut self.wires, link, sess, &ans, &mut out).is_err() {
            self.fail(Failure::Aborted(AbortReason::Internal), &mut out);
            return out;
        }
        if !accept {
            self.stage = NStage::Over;
            self.sess = None;
            out.push(ev(DlEvent::Failed(Failure::Aborted(AbortReason::Declined))));
            return out;
        }
        // N's device keys and first signed prekey, from its own RNG (§2.5 step 1)
        let keys = DeviceKeys::generate(rng, &[]);
        let Ok((spk_record, spk_seed)) = hp_identity::prekey::create_spk(&keys.dsk, keys.device_id, 1, now / 1_000, rng) else {
            self.abort(AbortReason::Internal, &mut out);
            return out;
        };
        let Ok(prekey) = PrekeyRecord::decode(&spk_record) else {
            self.abort(AbortReason::Internal, &mut out);
            return out;
        };
        let entry = DeviceEntry { device_id: keys.device_id, dsk_pub: Box::new(*keys.dsk.verifying_key().as_bytes()), dik_pub: Box::new(*keys.dik.public_key().as_bytes()), added_at: 0 };
        let offer = SealedInner::DeviceOffer(Box::new(DeviceOffer { entry, prekey }));
        let Some(sess) = self.sess.as_mut() else { return out };
        if send_sealed(&mut self.wires, link, sess, &offer, &mut out).is_err() {
            self.abort(AbortReason::Internal, &mut out);
            return out;
        }
        self.device = Some(keys);
        self.spk = Some((spk_record, spk_seed));
        self.last_ms = now;
        self.stage = NStage::State;
        out
    }

    /// `CancelLink`.
    pub fn cancel(&mut self) -> Vec<DlOut> {
        let mut out = Vec::new();
        if self.active() {
            self.abort(AbortReason::Cancelled, &mut out);
        }
        out
    }

    /// One control-frame body from `link`. `store` is N's store once [`DlOut::Ready`] gave it to
    /// the engine.
    #[allow(clippy::too_many_arguments)]
    pub fn on_frame(&mut self, link: LinkId, body: &[u8], store: Option<&mut Store>, vault: &mut dyn KeyVault, auth: &mut dyn UserAuth, now: u64, rng: &mut dyn CryptoRng) -> Vec<DlOut> {
        let mut out = Vec::new();
        if self.link != Some(link) {
            return out;
        }
        let (ty, body) = match reassemble(&mut self.wires, link, body) {
            Ok(Some(m)) => m,
            Ok(None) => return out,
            Err(r) => {
                self.abort(r, &mut out);
                return out;
            }
        };
        self.last_ms = now;
        if ty == msg_type::ABORT {
            // a plain abort: E has no keys, or refused something before them
            let reason = match DevlinkMsg::decode(ty, &body) {
                Ok(DevlinkMsg::Abort { reason }) => reason,
                _ => AbortReason::BadRecord,
            };
            self.sess = None;
            self.link = None;
            self.abort_received(reason, &mut out);
            return out;
        }
        match self.stage {
            NStage::Offer { .. } => {
                let r = self.joiner.as_mut().map(|j| j.on_offer(ty, &body, rng));
                match r {
                    Some(Ok(accept)) => {
                        // the `Offer` opens the code's commitment: this is E, and the others are not
                        self.e_node = self.link_peer;
                        out.extend(self.spares.drain(..).map(|(l, _)| DlOut::Close(l)));
                        frames(&mut self.wires, link, &accept, &mut out);
                        self.stage = NStage::Confirm;
                    }
                    Some(Err(e)) => {
                        self.sess = None;
                        self.abort(reason_of(&e), &mut out);
                    }
                    None => self.abort(AbortReason::Internal, &mut out),
                }
            }
            NStage::Confirm => match self.joiner.take().map(|j| j.on_confirm(ty, &body)) {
                Some(Ok(sess)) => {
                    let Some(d) = sess.digits() else {
                        self.abort(AbortReason::Internal, &mut out);
                        return out;
                    };
                    self.sess = Some(sess);
                    self.stage = NStage::AccountHello;
                    out.push(ev(DlEvent::Digits(d)));
                }
                Some(Err(e)) => self.abort(reason_of(&e), &mut out),
                None => self.abort(AbortReason::Internal, &mut out),
            },
            _ if ty == msg_type::RESUME_OFFER => self.on_resume_offer(link, &body, store, now, &mut out),
            NStage::Over | NStage::Dialing { .. } => {}
            _ => {
                let Some(sess) = self.sess.as_mut() else { return out };
                match sess.open(ty, &body) {
                    Ok(inner) => self.on_sealed(inner, store, vault, auth, now, rng, &mut out),
                    Err(e) => self.abort(reason_of(&e), &mut out),
                }
            }
        }
        out
    }

    fn abort_received(&mut self, reason: AbortReason, out: &mut Vec<DlOut>) {
        if matches!(self.stage, NStage::Copy) {
            self.incomplete(out);
            out.push(ev(DlEvent::HistoryIncomplete));
        } else {
            self.fail(Failure::Aborted(reason), out);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn on_sealed(&mut self, inner: SealedInner, store: Option<&mut Store>, vault: &mut dyn KeyVault, auth: &mut dyn UserAuth, now: u64, rng: &mut dyn CryptoRng, out: &mut Vec<DlOut>) {
        match (&self.stage, inner) {
            (_, SealedInner::Abort(reason)) => {
                self.sess = None;
                self.abort_received(reason, out);
            }
            (NStage::AccountHello, SealedInner::AccountHello(h)) => {
                self.stage = NStage::Answer;
                self.e_again = Some(h.node_again);
                out.push(ev(DlEvent::Account { name: padded_text(&h.name), existing_label: padded_text(&h.label), device_count: h.device_count }));
            }
            (NStage::State, SealedInner::StateRecords(recs)) => {
                for rec in &recs {
                    match self.reader.push(rec) {
                        Ok(Read::Item(i)) => self.items.push(*i),
                        Ok(Read::Padding) => {}
                        Ok(Read::End { hash }) => {
                            self.store_state(hash, vault, auth, now, rng, out);
                            return;
                        }
                        Err(e) => {
                            self.abort(reason_of(&e), out);
                            return;
                        }
                    }
                }
                if self.items.len() == 1 {
                    out.push(ev(DlEvent::Storing));
                }
            }
            (NStage::StoredSent, inner @ (SealedInner::HistoryRecords(_) | SealedInner::HistoryEnd(_))) => {
                // E got `Stored`: the store goes into place
                let Some(mut st) = self.rename(out) else { return };
                self.history(inner, Some(&mut st), now, out);
                if let Some(acc) = self.account_loaded(&st) {
                    out.insert(0, DlOut::Ready(Box::new(st), Box::new(acc)));
                    out.insert(1, ev(DlEvent::Linked));
                }
            }
            (NStage::Copy, inner @ (SealedInner::HistoryRecords(_) | SealedInner::HistoryEnd(_))) => self.history(inner, store, now, out),
            _ => self.abort(AbortReason::BadRecord, out),
        }
    }

    fn account_loaded(&self, st: &Store) -> Option<Account> {
        Account::load(st).ok()
    }

    /// `End` matched: the state goes into a new store in the temporary directory, then `Stored`.
    fn store_state(&mut self, hash: [u8; 32], vault: &mut dyn KeyVault, auth: &mut dyn UserAuth, now: u64, rng: &mut dyn CryptoRng, out: &mut Vec<DlOut>) {
        let (Some(device), Some((spk_record, spk_seed))) = (self.device.take(), self.spk.take()) else {
            self.abort(AbortReason::Internal, out);
            return;
        };
        let items = core::mem::take(&mut self.items);
        self.from = items.iter().find_map(|i| if let StateItem::LinkedBy(d) = i { Some(*d) } else { None });
        match Account::create_from_link_pending(&self.dir, vault, auth, rng, now, device, &spk_record, &spk_seed, items) {
            Ok((pending, account)) => {
                self.account = Some(account.account_id);
                self.pending = Some(pending);
            }
            Err(e) => {
                let r = match e {
                    IdentityError::WrongAccountId => AbortReason::BadAccount,
                    _ => AbortReason::BadRecord,
                };
                self.abort(r, out);
                return;
            }
        }
        let Some(link) = self.link else { return };
        let Some(sess) = self.sess.as_mut() else { return };
        // what the copy needs to go on after a restart, before E can confirm anything
        let of = sess.resumable();
        let kept = match (self.pending.as_mut(), self.from, self.e_node.zip(self.e_again), self.code.as_ref()) {
            (Some(p), Some(from), Some((node, again)), Some(code)) => linkresume::in_begin(p.store(), &of, &from, &[node, again], &code.hints, now, rng).is_ok(),
            _ => false,
        };
        if !kept {
            self.abort(AbortReason::Internal, out);
            return;
        }
        self.of = Some(of);
        if send_sealed(&mut self.wires, link, sess, &SealedInner::Stored(hash), out).is_err() {
            self.abort(AbortReason::Internal, out);
            return;
        }
        self.stage = NStage::StoredSent;
    }

    /// E confirmed `Stored`: the pending store is renamed into place.
    fn rename(&mut self, out: &mut Vec<DlOut>) -> Option<Store> {
        let p = self.pending.take()?;
        match p.finalize() {
            Ok(s) => {
                self.stage = NStage::Copy;
                Some(s)
            }
            Err(_) => {
                self.fail(Failure::Storage, out);
                None
            }
        }
    }

    /// History records or the end: commits, each its own transaction, then their acks.
    fn history(&mut self, inner: SealedInner, store: Option<&mut Store>, now: u64, out: &mut Vec<DlOut>) {
        let Some(store) = store else {
            self.abort(AbortReason::Internal, out);
            return;
        };
        let commits = match inner {
            SealedInner::HistoryRecords(r) => self.receiver.on_records(&r),
            SealedInner::HistoryEnd(c) => self.receiver.on_end(c).map(|c| vec![c]),
            _ => return,
        };
        let commits = match commits {
            Ok(c) => c,
            Err(e) => {
                self.abort(reason_of(&e), out);
                return;
            }
        };
        let fin = Finish { own_account: self.account.unwrap_or([0; 32]), read_receipts: read_receipts_on(store) };
        for c in commits {
            let (importer, before) = (&mut self.importer, self.conversations);
            let r = store.transaction(|tx, _| {
                let imp = importer.import(tx, &c.items, c.last.then_some(&fin))?;
                linkresume::in_commit(tx, c.upto, before + imp.conversations, c.last, now)?;
                Ok(imp)
            });
            let done = match r {
                Ok(imp) => {
                    self.conversations += imp.conversations;
                    if !imp.nodes.is_empty() {
                        out.push(DlOut::Nodes(imp.nodes));
                    }
                    if !imp.effects.is_empty() {
                        out.push(DlOut::Effects(imp.effects));
                    }
                    c.last
                }
                Err(_) => {
                    self.abort(AbortReason::Internal, out);
                    return;
                }
            };
            if self.receiver.committed(c.upto).is_err() {
                self.abort(AbortReason::Internal, out);
                return;
            }
            let (Some(link), Some(sess)) = (self.link, self.sess.as_mut()) else { return };
            if send_sealed(&mut self.wires, link, sess, &SealedInner::HistoryAck(c.upto), out).is_err() {
                self.abort(AbortReason::Internal, out);
                return;
            }
            if done {
                // the final ack: the copy is over; resume_secret goes with the session
                self.stage = NStage::Over;
                self.sess = None;
                self.of = None;
                store.note_key_deletion();
                out.push(ev(DlEvent::HistoryCopied { conversations: self.conversations, complete: true }));
                return;
            }
        }
    }

    fn on_resume_offer(&mut self, link: LinkId, body: &[u8], store: Option<&mut Store>, now: u64, out: &mut Vec<DlOut>) {
        let Some(start) = self.resume.take() else { return };
        let Ok(sess) = start.on_offer(msg_type::RESUME_OFFER, body) else {
            self.abort(AbortReason::BadRecord, out);
            return;
        };
        self.sess = Some(sess);
        self.last_ms = now;
        self.window_open = false;
        // a ResumeOffer confirms `Stored` too
        let mut renamed = None;
        if matches!(self.stage, NStage::StoredSent) {
            renamed = self.rename(out);
            if renamed.is_none() {
                return;
            }
        }
        let upto = self.receiver.resume_upto();
        let Some(sess) = self.sess.as_mut() else { return };
        if send_sealed(&mut self.wires, link, sess, &SealedInner::Resume(upto), out).is_err() {
            self.abort(AbortReason::Internal, out);
            return;
        }
        if let Some(st) = renamed
            && let Some(acc) = self.account_loaded(&st)
        {
            out.insert(0, DlOut::Ready(Box::new(st), Box::new(acc)));
            out.insert(1, ev(DlEvent::Linked));
        }
        let _ = store;
    }

    /// `link` went down.
    pub fn on_link_down(&mut self, link: LinkId, now: u64) -> Vec<DlOut> {
        let mut out = Vec::new();
        self.spares.retain(|(l, _)| *l != link);
        if self.e_other.is_some_and(|(l, _)| l == link) {
            self.e_other = None;
        }
        if self.link != Some(link) {
            return out;
        }
        self.link = None;
        self.wires.remove(&link);
        if matches!(self.stage, NStage::Offer { .. }) && self.another(now) {
            self.try_next(now);
        } else {
            self.drop_to_resume(now, &mut out);
        }
        out
    }

    /// Goes on over the other link to E's node: the session on the link in use ends, as at a drop, and
    /// the resume starts on the other one at once. The link itself stays, as at `LINK_TRANSFER_IDLE`: it may
    /// carry other things than the copy, and ends by itself if it is dead.
    fn take_other(&mut self, now: u64, rng: &mut dyn CryptoRng, out: &mut Vec<DlOut>) {
        let Some(other) = self.e_other.take() else { return };
        if let Some(link) = self.link.take() {
            abort_on(&mut self.wires, link, self.sess.as_mut(), AbortReason::Timeout, out);
            self.wires.remove(&link);
        }
        self.sess = None;
        self.resume = None;
        self.open_window(now);
        self.say_resume(other, now, rng, out);
    }

    /// The window for a resume starts at each drop of a working session (Q-M5a-13).
    fn open_window(&mut self, now: u64) {
        if !self.window_open {
            self.window_open = true;
            self.resume_until = now + ms(HISTORY_RESUME);
        }
    }

    /// The link to E is gone. Before `Stored` the link failed; after it, N dials again to resume.
    fn drop_to_resume(&mut self, now: u64, out: &mut Vec<DlOut>) {
        match self.stage {
            NStage::StoredSent | NStage::Copy => {
                self.sess = None;
                self.resume = None;
                self.open_window(now);
                self.redial = Some((1, self.redial_at(1, now)));
                if let Some(a) = self.hints.first() {
                    out.push(DlOut::Dial(*a));
                }
            }
            NStage::Over => {}
            _ => self.fail(Failure::Aborted(AbortReason::Timeout), out),
        }
    }

    /// When a resume dials again after `n` dials: the hints one after the other, as at the start,
    /// then the round again.
    fn redial_at(&self, n: usize, now: u64) -> u64 {
        now + if n.is_multiple_of(self.hints.len().max(1)) { HINT_DIAL_MS } else { HINT_STAGGER_MS }
    }

    /// Timers.
    pub fn tick(&mut self, now: u64, rng: &mut dyn CryptoRng) -> Vec<DlOut> {
        let mut out = Vec::new();
        clamp_base(&mut self.dialed_ms, now);
        clamp_base(&mut self.hello_ms, now);
        clamp_base(&mut self.last_ms, now);
        clamp_deadline(&mut self.resume_until, now, ms(HISTORY_RESUME));
        if let Some((_, until)) = self.redial.as_mut() {
            clamp_deadline(until, now, HINT_DIAL_MS);
        }
        match &mut self.stage {
            NStage::Dialing { until } => clamp_deadline(until, now, HINT_DIAL_MS),
            NStage::Offer { until } => clamp_deadline(until, now, ms(LINK_OFFER_TIMEOUT)),
            _ => {}
        }
        match self.stage {
            NStage::Dialing { until } => {
                if let Some((l, peer)) = self.spares.pop_front() {
                    self.link_peer = Some(peer);
                    self.say_hello(l, now, rng, &mut out);
                } else if now >= until {
                    if let Some(a) = self.hints.get(self.next_hint) {
                        out.push(DlOut::Dial(*a));
                        self.next_hint += 1;
                        self.dialed_ms = now;
                        self.stage = NStage::Dialing { until: self.next_at(now) };
                    } else {
                        // some device answered the link, but none the code
                        self.fail(if self.asked { Failure::CodeExpired } else { Failure::Unreachable }, &mut out);
                    }
                }
            }
            NStage::Offer { until } => {
                if now >= self.hello_ms + HINT_DIAL_MS && self.another(now) {
                    out.extend(self.link.map(DlOut::Close));
                    self.try_next(now);
                } else if now >= until {
                    self.sess = None;
                    self.fail(Failure::CodeExpired, &mut out);
                }
            }
            NStage::Confirm | NStage::AccountHello | NStage::Answer if now >= self.hello_ms + ms(LINK_CONFIRM_TIMEOUT) => self.abort(AbortReason::Timeout, &mut out),
            NStage::State if now >= self.last_ms + ms(LINK_TRANSFER_IDLE) => self.abort(AbortReason::Timeout, &mut out),
            NStage::StoredSent | NStage::Copy => {
                if self.link.is_some() && self.e_other.is_some() && now >= self.last_ms + LINK_SILENT_MS {
                    self.take_other(now, rng, &mut out);
                } else if self.link.is_some() && now >= self.last_ms + ms(LINK_TRANSFER_IDLE) {
                    // the idle gap counts as a drop: abort this session, resume on a new one
                    if let Some(link) = self.link.take() {
                        abort_on(&mut self.wires, link, self.sess.as_mut(), AbortReason::Timeout, &mut out);
                        self.wires.remove(&link);
                    }
                    self.drop_to_resume(now, &mut out);
                } else if self.link.is_none() {
                    if now >= self.resume_until {
                        if matches!(self.stage, NStage::Copy) {
                            self.incomplete(&mut out);
                            out.push(ev(DlEvent::HistoryCopied { conversations: self.conversations, complete: false }));
                        } else {
                            self.of = None;
                            self.fail(Failure::NotConfirmed, &mut out);
                        }
                    } else if let Some(l) = self.e_other.take() {
                        self.say_resume(l, now, rng, &mut out);
                    } else if let Some((next, until)) = self.redial
                        && now >= until
                    {
                        let i = next % self.hints.len().max(1);
                        if let Some(a) = self.hints.get(i) {
                            out.push(DlOut::Dial(*a));
                        }
                        self.redial = Some((next + 1, self.redial_at(next + 1, now)));
                    }
                }
            }
            _ => {}
        }
        out
    }
}

#[cfg(test)]
pub(crate) mod tests;
