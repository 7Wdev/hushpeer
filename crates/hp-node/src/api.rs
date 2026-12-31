//! The command and event types of the UI seam (HLD §15; M3 spec §7). `hp-api` re-exports them; no
//! other `hp-*` type crosses into UI code. Identifiers are fixed-size byte arrays with hex display.

use std::fmt;

/// The API version (M3 spec §7.1): a changed field bumps it; new commands and events do not.
pub const API_VERSION: u32 = 3;

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex<const N: usize>(s: &str) -> Option<[u8; N]> {
    if s.len() != 2 * N {
        return None;
    }
    let mut o = [0u8; N];
    for (i, b) in o.iter_mut().enumerate() {
        *b = u8::from_str_radix(s.get(2 * i..2 * i + 2)?, 16).ok()?;
    }
    Some(o)
}

macro_rules! id {
    ($name:ident, $n:expr) => {
        #[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
        pub struct $name(pub [u8; $n]);
        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&hex(&self.0))
            }
        }
        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, "{}({})", stringify!($name), hex(&self.0))
            }
        }
        impl $name {
            pub fn parse(s: &str) -> Option<Self> {
                unhex::<$n>(s).map(Self)
            }
        }
    };
}

id!(ConvId, 16);
id!(MessageId, 8);
id!(RequestId, 16);
id!(DeviceId, 16);

/// A command's identifier, for correlating its result or error.
pub type CommandId = u64;

/// A link preview as carried in a message (title and description only in M3; V7).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preview {
    pub url: String,
    pub title: String,
    pub description: String,
}

/// Delivery state of an own message (M3 spec §6.4), never backwards.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Delivery {
    Queued = 0,
    Carried = 1,
    Delivered = 2,
    Read = 3,
}

/// Settings (M3 spec §6.5). None concerns contribution (D17).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Setting {
    ReadReceipts(bool),
    LinkPreviews(bool),
    DisappearDefault(u32),
    DisplayName(String),
}

/// The 24 recovery words (M1a §4), as a handle (M4 review fix 4): the words live once, in a cell
/// wiped when the last handle is dropped. Cloning the handle shares that cell and never copies the
/// words (so `Command` and `Event` can stay `Clone`); equality is identity (the same cell), never a
/// comparison of the words; `Debug` never shows them. Read them with `with_words`.
#[derive(Clone)]
pub struct Phrase(std::sync::Arc<PhraseCell>);

/// The secret itself: neither `Clone` nor `Debug`; wiped on drop.
struct PhraseCell(zeroize::Zeroizing<String>);

impl Phrase {
    pub fn new(words: String) -> Self {
        Self(std::sync::Arc::new(PhraseCell(zeroize::Zeroizing::new(words))))
    }

    /// Runs `f` with the words; nothing is copied unless `f` copies it.
    pub fn with_words<R>(&self, f: impl FnOnce(&str) -> R) -> R {
        f(self.0.0.as_str())
    }

    pub fn word_count(&self) -> usize {
        self.0.0.split_whitespace().count()
    }
}

impl PartialEq for Phrase {
    /// The same phrase handle (identity), not equal words: no comparison of secret content.
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Phrase {}

impl fmt::Debug for Phrase {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Phrase({} words)", self.word_count())
    }
}

/// A passphrase a command carries for its own user authentication (M5a §3.5): a handle like
/// [`Phrase`], wiped when the last handle is dropped, compared by identity only, and never shown
/// by `Debug`. M5a only: the platform vaults replace it before the app (HANDOFF).
#[derive(Clone)]
pub struct Secret(std::sync::Arc<PhraseCell>);

impl Secret {
    pub fn new(passphrase: String) -> Self {
        Self(std::sync::Arc::new(PhraseCell(zeroize::Zeroizing::new(passphrase))))
    }

    /// Runs `f` with the passphrase; nothing is copied unless `f` copies it.
    pub fn with_secret<R>(&self, f: impl FnOnce(&str) -> R) -> R {
        f(self.0.0.as_str())
    }
}

impl PartialEq for Secret {
    /// The same handle (identity), never a comparison of the secret.
    fn eq(&self, other: &Self) -> bool {
        std::sync::Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for Secret {}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret")
    }
}

/// Why a device link failed (M5a §2.6).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkFailure {
    Declined,
    WrongDigits,
    AuthRefused,
    Timeout,
    TooManyDevices,
    BadAccount,
    /// Something malformed, unknown or out of order.
    BadRecord,
    /// Another device knew the code.
    CodeSeenTwice,
    BadCommit,
    BadMac,
    Cancelled,
    Internal,
    /// N: no answer to the code (expired or used).
    CodeExpired,
    /// N: no hint could be reached.
    Unreachable,
    /// N: the new store could not be made.
    Storage,
    /// N: E never confirmed `Stored` within `HISTORY_RESUME`; nothing is kept.
    NotConfirmed,
}

/// A stage of a device link, for progress (M5a §8).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LinkStage {
    WaitingForDigits,
    SendingAccount,
    Storing,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Command {
    CreateAccount { display_name: String },
    /// M4 §6.6 (owner decision, 2026-12-02): an account restored from its 24 words on a new
    /// device (same account, new device keys). The device then looks for the account's backups for
    /// 10 minutes, also after a restart (M5a §6.3): `RestoreApplied`, `BackupRestored`,
    /// `RestoreRemoved` and `RestoreWaitsForUnlock` say what it found, `RestoreSearchEnded` that
    /// it is over. Until then it backs nothing up itself and `LinkDevice` is refused
    /// (`ErrorKind::Restoring`).
    RestoreAccount { words: Phrase, display_name: String },
    /// The account's 24 words (`Event::Phrase`). `auth` unlocks the account slot for this command
    /// alone (M3 §7.3), as for `ConfirmLink`: a minute with the unlocked app shows no words. A wrong
    /// one gives `Error { NotAllowed }` and changes nothing.
    ShowPhrase { auth: Secret },
    CreateInvite { reusable: bool },
    RevokeInvite { id: i64 },
    /// M6 §7.4: the app shows this link on the screen (`on`), or no longer. Without internet somebody
    /// nearby can come by a link for many people only while it is shown, and for 10 minutes after:
    /// at any other time nobody who has the link can see by it that this device is near. A link just
    /// made counts as shown for those 10 minutes; after a start of the node none does. Answered by an
    /// event only if it fails.
    ShowInvite { id: i64, on: bool },
    OpenInvite { link: String },
    AnswerRequest { id: RequestId, accept: bool },
    Block { conv: ConvId },
    Unblock { conv: ConvId },
    SendText { conv: ConvId, text: String, reply_to: Option<MessageId>, preview: Option<Preview> },
    React { conv: ConvId, target: MessageId, emoji: String, add: bool },
    Edit { conv: ConvId, target: MessageId, text: String },
    Delete { conv: ConvId, target: MessageId },
    Forward { from_conv: ConvId, message: MessageId, to_conv: ConvId },
    MarkRead { conv: ConvId, up_to: MessageId },
    SetTyping { conv: ConvId, on: bool },
    SetDisappearing { conv: ConvId, seconds: u32 },
    SetSetting(Setting),
    FetchPreview { url: String },
    ListConversations,
    LoadMessages { conv: ConvId, limit: u32 },
    /// M5a §3.2: revokes an own device. `auth` unlocks the account slot for this command alone
    /// (§3.5); a wrong one gives `Error { NotAllowed }` and changes nothing. Naming this device
    /// itself leaves the account (§3.4): `LeaveWaiting` says what it waits for, `DeviceRevoked`
    /// answers once the own other devices are told, and `Left` comes when one of them has the
    /// manifest and the keys here are gone. In between only reading and `EraseNow` are allowed. The
    /// account's last device is refused (`NotAllowed`).
    RevokeDevice { device: DeviceId, auth: Secret },
    /// M5a §8: this account's devices (`Event::OwnDevices`).
    ListOwnDevices,
    /// M5a §8: this account's mailboxes, and what this device holds for others (`Event::Mailboxes`).
    /// It only reads: no command changes the duty (D17).
    ListMailboxes,
    /// M5a §5.1: takes the contact of `conv` out of the choice of this account's own mailboxes
    /// (`excluded`), or lets it in again. If it is one now, the next check releases it. Whom this
    /// device serves stays as it is. Answered by an event only if it fails.
    ExcludeMailbox { conv: ConvId, excluded: bool },
    /// HLD §5.3, M1a §10: the safety code of the contact of `conv` (`Event::SafetyCode`), for the two
    /// users to compare outside this app. `NotYet` while nothing has proven that the contact's
    /// device is of that account (M1a §6.9): an equal code would say nothing of who writes.
    ShowSafetyCode { conv: ConvId },
    /// M1a §10: the user compared the safety code (`verified`), or takes that back. The own other
    /// devices get it. Answered by `Event::ContactChanged`; asking for what is so already does nothing.
    /// `NotYet` as for `ShowSafetyCode`.
    SetVerified { conv: ConvId, verified: bool },
    /// M1a §9: this account's own name for the contact of `conv`, which the contact never hears of;
    /// empty takes it away. As every name it is normalised, and at most 64 bytes. The own other
    /// devices get it. Answered by `Event::ContactChanged`.
    SetNickname { conv: ConvId, nickname: String },
    /// M5a §3.4: ends a leave under way at once (after `LeaveWaiting`): the keys here go without
    /// waiting any longer, and `Left` follows. **No other device may know that this one left:** the
    /// own other devices and the contacts then still list it, until one of the own devices removes
    /// it (`RevokeDevice`), and what `LeaveWaiting` names is lost if it has not arrived. The app says
    /// so before. `auth` as for `RevokeDevice`; a wrong one, or a device that is not leaving, gives
    /// `Error { NotAllowed }` and changes nothing.
    EraseNow { auth: Secret },
    /// Diagnostics (tests): counts only.
    Stats,
    /// The app is in the foreground (true) or not (M4: the knock is polled every
    /// `KNOCK_POLL_FAST` in the foreground, unless metered, Paused or in battery saver).
    Foreground(bool),
    /// M5a §2.1 (E): show a code for linking a new device (`Event::LinkCode`).
    LinkDevice,
    /// M5a §2.2 (N, a node without an account): join the account whose code this is, with the
    /// label the user gives this device. The vault's passphrase is the node's (`NodeOptions`).
    JoinWithCode { code: Secret, label: String },
    /// M5a §2.4 (N): accept or decline the account shown (`Event::LinkAccount`).
    ConfirmJoin { accept: bool },
    /// M5a §2.4 (E): the six digits shown on the new device, typed on this one. `auth` unlocks the
    /// account slot for this command alone (§3.5): a minute with the unlocked app links no device.
    /// A wrong one gives `Error { NotAllowed }` and changes nothing, so no try of the digits either.
    ConfirmLink { digits: u32, copy_history: bool, auth: Secret },
    /// M5a §2.6 (either side): stop a link before its commit point.
    CancelLink,
    /// Tests only (`sim`, the simulator's step 8 tests): closes the link the device link runs on,
    /// as a drop would, so a resume can be measured. Never in a production build (the `sim`
    /// guard in `hp-cli`'s tests).
    #[cfg(feature = "sim")]
    DropDevlinkLink,
    /// Tests only (`sim`, as above): `false` closes every LAN link, as when the Wi-Fi goes; `true`
    /// dials the peers of `Config::peers` again. Internet links are left alone.
    #[cfg(feature = "sim")]
    SimLan(bool),
    Shutdown,
}

/// What a reply answers. A reply carries only the id of that message, no text of it: the quote is
/// made here, from this device's own copy. When that copy is edited, deleted or expires, or comes
/// late, the reply's item is sent again (`Event::MessageChanged`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReplyTo {
    /// The message as it is shown here (an edit shown in its place has its own id).
    pub id: MessageId,
    pub quote: Quote,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Quote {
    /// The start of its text as it is now, after edits: at most `QUOTE_MAX` bytes.
    Text { from_me: bool, text: String, edited: bool },
    /// Deleted for everyone, or expired: nothing of its text is left here.
    Deleted,
    /// This device does not have it.
    Unavailable,
}

/// A quote's text is cut at this many bytes, at a character's end.
pub const QUOTE_MAX: usize = 64;

/// One message as the UI shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageItem {
    pub id: MessageId,
    pub from_me: bool,
    pub sent_ms: u64,
    /// The text (after edits); empty when deleted or expired.
    pub text: String,
    /// The message this one answers, as this device has it now.
    pub reply_to: Option<ReplyTo>,
    pub preview: Option<Preview>,
    pub edited: bool,
    /// Deleted for everyone, or expired (disappearing).
    pub deleted: bool,
    /// Own messages only.
    pub state: Option<Delivery>,
    /// (emoji, count, includes mine)
    pub reactions: Vec<(String, u32, bool)>,
    pub expires_ms: Option<u64>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConversationItem {
    pub conv: ConvId,
    /// The name the contact gives itself.
    pub display_name: String,
    /// The user's own name for the contact (`Command::SetNickname`), to show in place of the other.
    pub nickname: Option<String>,
    /// The user compared the safety code (`Command::SetVerified`).
    pub verified: bool,
    pub disappear_s: u32,
    pub last_ms: u64,
}

/// One of this account's devices (`Event::OwnDevices`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnDeviceItem {
    pub device: DeviceId,
    /// The label its user gave it; empty if none.
    pub label: String,
    pub this_device: bool,
    /// When this device last heard from it (to the hour after a restart); for this device, now.
    /// `None`: not yet.
    pub last_seen_ms: Option<u64>,
}

/// One of this account's own mailboxes (`Event::Mailboxes`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MailboxItem {
    pub conv: ConvId,
    pub state: MailboxState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MailboxState {
    /// Asked, no answer yet.
    Asked,
    /// It accepted.
    Active,
}

/// The contribution level (ALGORITHMS §8), with the state that caused it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Contribution {
    Full,
    FullMetered,
    SignalAndHold,
    Paused,
    RadioOnly,
    Suspended,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ErrorKind {
    NoAccount,
    AlreadyExists,
    NotFound,
    NotAllowed,
    Invalid,
    Storage,
    NotYet,
    Busy,
    /// M5a §6.3 step 1: a restored account still looks for its backup (`RestoreSearchEnded` ends
    /// it, 10 minutes after the restore, or later if it waits for an unlock). The app says so.
    Restoring,
}

/// What this device knows of the account that a contact request claims to be from (M1a §6.9). No
/// request proves it; the requester's manifest does, after the request was accepted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum RequestClaim {
    /// No contact here.
    New,
    /// A contact's account: theirs with a new device, or somebody else in their name.
    Contact,
    /// A known account's, and false by the manifest held here.
    Contradicted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Event {
    Started { api_version: u32, node_version: &'static str, has_account: bool },
    AccountReady { display_name: String },
    InviteCreated { id: i64, link: String },
    /// `claim`: what is known here of the account the request claims to be from. Before the user
    /// accepts one that is not `New`, the app says that it is not proven, or false.
    ContactRequest { id: RequestId, display_name: String, claim: RequestClaim },
    /// M1a §6.9: a request on a single-use invite was accepted, as always, and claims to be from the
    /// account of `conv`, which is a contact here (or was). Nothing of it shows there unless its
    /// manifest proves the claim.
    UnprovenContact { conv: ConvId, claim: RequestClaim },
    /// M1a §6.9: an accepted request's claim to be from the account of `conv` is settled. `proven`:
    /// that account's manifest lists its device, and what it wrote meanwhile shows there now. Not
    /// proven: the manifest it sent doesn't fit, or none came in 7 days; all of it is gone, and
    /// the contact, if there is one, is as it was.
    ClaimSettled { conv: ConvId, proven: bool },
    ContactAdded { conv: ConvId, display_name: String },
    /// The user's own name for a contact or its verified mark changed, here or on an own other
    /// device: both, as they are now.
    ContactChanged { conv: ConvId, nickname: Option<String>, verified: bool },
    /// The answer to `ShowSafetyCode` (M1a §10): the same 12 words, and the same 40 digits in groups
    /// of 4, on both sides. The app shows one of the two forms. If the other side's differ,
    /// somebody is in between, and the app says so before it offers anything else.
    SafetyCode { conv: ConvId, words: Vec<String>, digits: String, verified: bool },
    /// M4 §15.21: an invite was opened; `conv` is the inviter's conversation. Messages sent to it
    /// before the contact exists are first messages: queued until the request goes, then sent in
    /// the new session right after it (HLD §5.3). The inviter sees them once it accepts.
    JoinStarted { conv: ConvId },
    /// HLD §5.3 item 4–6, M4 §6.3: a reusable invite is being flooded and entered protected mode
    /// (its bundle now asks `min_work` + 3 and is cached again at the anchors). Informational.
    InviteFlood { invite: i64 },
    /// M4 §6.4: the account of `conv` was blocked (its sessions are gone and this device's
    /// address keys rotate) or unblocked (talking again needs a new invite).
    Blocked { conv: ConvId, blocked: bool },
    /// The answer to `ShowPhrase`.
    Phrase(Phrase),
    /// M5a §3.2, §3.3: an own device was revoked. A device whose vault was open to someone can
    /// still sign a newer manifest (`root_exposed_if_unlocked`, always true): the UI says so. Every
    /// other own device says it too, when it takes the manifest without the device.
    DeviceRevoked { device: DeviceId, root_exposed_if_unlocked: bool },
    /// M5a §3.4: this device is leaving its account and waits. Sent when what it waits for changes,
    /// and at every start until it ends. The app says so and offers `EraseNow`.
    ///
    /// - `told: false`: the own other devices do not know of the leave yet. `devices` are those that
    ///   do not have everything this one holds, `messages` counts the messages written here that no
    ///   device of their contact has. It waits for both, 72 hours at most (longer only while no own
    ///   device at all has everything).
    /// - `told: true`: they are being told, and it waits until one of them says that it knows. The
    ///   fields say what was still missing then: `devices` may not have everything, and `messages`
    ///   may not have arrived.
    LeaveWaiting { devices: Vec<DeviceId>, messages: u32, told: bool },
    /// M5a §3.4, §8: this device left its account. Its keys are destroyed and nothing in its
    /// directory can be read any more; deleting the files is left to the user. Also sent right
    /// after `Started { has_account: false }` at every later start on that directory.
    Left,
    /// M5a §3.6: this account has another list of devices somewhere, and own-device sync brought
    /// nothing of it: it was changed on a device the user may not know. `added` can be revoked with
    /// `RevokeDevice`; `removed` can hold this device. Once per version of the list.
    AccountChangedElsewhere { added: Vec<DeviceId>, removed: Vec<DeviceId> },
    /// M4 §6.6: a restored account found a backup that names blocked accounts; `blocked` of them
    /// are in it (a version 1 copy) or blocked here now (a version 2 blob, after
    /// `RestoreApplied`).
    BackupRestored { blocked: u32 },
    /// M5a §6.3 step 1: the account was restored from a backup: its contacts, blocks, invites,
    /// mailboxes and settings. `left_out`: that many contacts are not in it, because all did not
    /// fit (the app says how many are missing). `newer`: it replaced an older one restored a
    /// moment before, and may have more or less in it.
    RestoreApplied { contacts: u32, left_out: u32, newer: bool },
    /// M5a §6.3 step 1: a contact that was here went with a backup found now: it is `blocked`
    /// there, or no longer in it.
    RestoreRemoved { conv: ConvId, display_name: String, blocked: bool },
    /// M5a §6.3 step 1: a backup was found, and restoring from it needs the user's authentication,
    /// which was refused. It is kept; `ShowPhrase`, `LinkDevice` or the next start asks again.
    /// Until then this device makes no backup and links no device.
    RestoreWaitsForUnlock,
    /// M5a §6.3 step 1: the search for the account's backups is over. `found`: there was one.
    /// Without one the contacts are gone, and the app says so.
    RestoreSearchEnded { found: bool },
    Conversations(Vec<ConversationItem>),
    Messages { conv: ConvId, items: Vec<MessageItem> },
    MessageReceived { conv: ConvId, item: MessageItem },
    /// An own message was stored (queued) or a message changed (edit, delete, reaction, expiry).
    MessageChanged { conv: ConvId, item: MessageItem },
    MessageStateChanged { conv: ConvId, id: MessageId, state: Delivery },
    /// M5a §4.5 (B8): a message shown in place of one this device never got (an edit of it) is no
    /// longer shown: the message itself arrived (and shows as edited, if the edit applied), or its
    /// sender deleted it.
    MessageRemoved { conv: ConvId, id: MessageId },
    Typing { conv: ConvId, on: bool },
    PreviewReady { url: String, title: String, description: String },
    PreviewFailed { url: String, reason: String },
    /// A count only: no addresses or keys.
    LinkStateChanged { lan_links: u32 },
    /// M4 diagnostics: a stage of the internet overlay (counts, tiers and timings only; never
    /// addresses or keys), e.g. `Dialed { tier: MappedUnverified, ok: true, ms: 21 }`.
    NetStage { stage: String },
    ContributionChanged { level: Contribution, reason: String },
    /// M3 §5.2. `on`: the storage doesn't take what it should. Nothing is stored, sent or
    /// acknowledged until it does; what was written last is kept and goes by itself. Commands that
    /// change something are answered with `Error { Storage }`. An `Error` beside it says why. Sent
    /// once with `on`, and once without when it works again.
    StorageBlocked { on: bool },
    Error { command: Option<CommandId>, kind: ErrorKind, detail: String },
    /// Answer to `Stats`: outbox rows, bundles built so far, envelopes sent on links as Flow
    /// frames (typing).
    /// `commits`: main-DB commits so far; `busy_us`: engine time spent in iterations (benchmarks).
    /// `own_off_anchor`: bundles for this device that arrived over a link other than its anchors'
    /// while it had anchors (M4 §6.2 tap: a relay inviter's requests must come through its anchor).
    /// `unreadable_rows`: stored messages whose content did not decode at this start, loaded
    /// without parents (z1; should stay 0 outside a bug).
    Stats { outbox: u32, built: u64, flow_sent: u64, commits: u32, busy_us: u64, own_off_anchor: u64, unreadable_rows: u64 },
    /// M5a §2.1 (E): the code to show, in its text form.
    LinkCode { code: Secret },
    /// M5a §2.6 (E): the 8th wrong proof in this code's life; the code stays live.
    LinkCodeAttacked,
    /// M5a §2.4 (E): wrong digits; `left` tries remain.
    LinkWrongDigits { left: u32 },
    /// M5a §2.4 (N): the six digits to show; the user types them on the other device.
    LinkDigits { digits: u32 },
    /// M5a §2.4 (N, orch 2026-12-17): the account offered, after E's user typed the digits.
    LinkAccount { account_name: String, existing_label: String, device_count: u8 },
    LinkProgress { stage: LinkStage },
    /// M5a §2.5 (E, the commit point): the new device is in the account, published. Every other own
    /// device says it too, when it takes the manifest that adds the device (§8). There `label` can be
    /// empty: it comes by the sync, and `ListOwnDevices` shows it then.
    DeviceAdded { device: DeviceId, label: String },
    /// E: the new device confirmed. N: its store is in place and the account opened (then
    /// `AccountReady`).
    LinkDone { device: Option<DeviceId> },
    LinkFailed { reason: LinkFailure },
    /// The history copy ended; `complete` when every record arrived. On N after a link drop
    /// that was not resumed, `complete` is false and N stays linked.
    HistoryCopied { conversations: u32, complete: bool },
    /// M5a §2.5 step 7 (E): the new device never confirmed; offer the user to remove it
    /// (`RevokeDevice`, step 6a). `confirmed: true` withdraws the offer.
    LinkUnconfirmed { device: DeviceId, confirmed: bool },
    /// The answer to `ListOwnDevices`: this device first.
    OwnDevices { items: Vec<OwnDeviceItem> },
    /// The answer to `ListMailboxes`. `mine`: this account's mailboxes. `serving`: how many contacts
    /// this device is a mailbox for; `used_bytes`: what it holds for all of them, their backups too,
    /// as it counts against the caps.
    Mailboxes { mine: Vec<MailboxItem>, serving: u32, used_bytes: u64 },
    /// The answer to `Shutdown`, and the last event: the links and the account's databases are closed.
    Stopped,
}
