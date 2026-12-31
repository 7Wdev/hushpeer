//! Decoder and encoder errors (spec §7.2). No error carries input bytes.

use core::fmt;

/// The field an error refers to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum Field {
    FrameType,
    FrameLen,
    Priority,
    Copies,
    Kind,
    Expiry,
    NodeCount,
    Node,
    HintCount,
    Hint,
    Version,
    DeviceCount,
    Device,
    RevokedCount,
    Revoked,
    NatClass,
    Ipv4,
    MappedPort,
    Ipv6Count,
    Ipv6,
    AnchorCount,
    Anchor,
    Onion,
    // M1a (docs/spec/M1a-store-and-identity.md)
    PrekeyId,
    MinWork,
    Name,
    MailboxCount,
    MailboxEpoch,
    Mailbox,
    WorkLevel,
    WorkNonce,
    SetupLen,
    ReplyTag,
    Flags,
    AccessMac,
    TokenCount,
    AksVersion,
    IntroKey,
    /// M5a §6.1: an `AccountBackupV2.seq` of zero or at least `SYNC_COUNTER_MAX`.
    BackupSeq,
    /// M5a §7.4: a zero `manifest_version` in an address key set.
    AksManifestVersion,
    /// M5a §7.4: an all-zero `beacon_pub` in an address key set.
    BeaconPub,
    /// M5a §7.4: an all-zero `beacon_seed` in an own address key set.
    BeaconSeed,
    /// M5a §7.4: an all-zero `object_key` in an `ObjectRef`.
    ObjectKey,
    /// M5a §7.4: an `ObjectRef` piece count outside `1..=MANIFEST_OBJECT_PIECES_MAX`, or pieces
    /// that do not match it.
    ObjectPieces,
    /// M5a §7.4: a manifest object's length or `record_len` out of range.
    ManifestObjectLen,
    VaultKind,
    VaultSlot,
    VaultBlobLen,
    /// M1b §7.1: a session number of 0 or at least 2^62, or a `known` that isn't below it.
    SessionNumber,
    // M2 (docs/spec/M2-route-sim.md)
    PositionForm,
    PositionBits,
    PositionCount,
    Position,
    BloomBits,
    ItemCount,
    RouteChannel,
    RoutePart,
    Battery,
    // M4 (docs/spec/M4-net.md §5)
    NetChannel,
    NetPart,
    NetCount,
    NetLen,
    NetStatus,
    // M5a (docs/spec/M5a-devices-mailboxes.md §7.2, §7.3)
    LinkHintCount,
    LinkHint,
    DevlinkPart,
    ReintroPart,
    DevlinkLen,
    DevlinkCounter,
    DevlinkCount,
    DevlinkRecordKind,
    DevlinkReason,
    DevlinkAccept,
    DeviceLabel,
    DevlinkValue,
    // M5a §7.4 (sync ops, mailbox content, backup v2)
    SyncKind,
    SyncCounter,
    SyncLen,
    /// M5a §4.4: a `SyncList`'s `page` or `pages`, or a page that is not full but not the last.
    SyncListPage,
    /// M5a §4.4: `SyncList` entries not in strictly ascending order.
    SyncListOrder,
    /// M5a §4.4: a `SyncList` entry's value (a kind 7 version of zero, the wrong stamp for the
    /// kind).
    SyncListEntry,
    /// M5a §4.4: a non-zero byte in a `SyncList`'s padding.
    SyncListPad,
    MailboxSlot,
    MailboxAnswer,
    BackupSection,
    BackupLen,
    BackupPiece,
    // M5a §4.6, §7.4 (the pair-key proof of own devices)
    PairChannel,
    PairPart,
    /// A pair key's `made_ms` of zero, or one past the store's integer.
    PairMade,
    /// An all-zero pair key.
    PairKey,
    // M5c (docs/spec/M5c-layouts.md)
    /// The word in a personal link or a request: its kind, or one where none may be.
    LinkWord,
    /// A device's mark, their number or their order.
    Mark,
    /// An all-zero secret of a block.
    BlockSecret,
    /// How an account came (`Came`).
    Way,
    /// The number of a key.
    KeyNumber,
    // M5b (docs/spec/M5b-layouts.md)
    /// `part` and `parts` of a `GroupPart`, or data that doesn't fill a part that isn't the last.
    GroupPart,
    /// An operation's kind, or one whose layout isn't settled yet.
    GroupOp,
    /// An operation about its own author that only another one may write.
    GroupSelf,
    /// A `group_id` where none may be, or none where one has to be.
    GroupId,
    /// Parents of an operation: their number.
    GroupParent,
    /// A cut-off's list: its number or its order.
    GroupCut,
    /// The accounts of an `Add`.
    GroupAccount,
    /// A length or a count of a group's object or list.
    GroupLen,
    /// A field of a group's message or record outside its range.
    GroupValue,
}

/// What went wrong.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// Input ended before the field.
    Truncated,
    /// Bytes left after a complete value.
    TrailingBytes,
    /// Unknown container `ver`.
    UnknownVersion,
    /// Unknown `suite_id`.
    UnknownSuite,
    /// Unknown format version of a key-carrying object.
    UnknownFormat,
    /// Unknown type code.
    UnknownType,
    /// A reserved bit or byte is set.
    ReservedNonZero,
    /// Padding is not zero.
    PaddingNonZero,
    /// A value is outside its allowed range.
    OutOfRange(Field),
    /// A list holds the same entry twice.
    Duplicate(Field),
    /// A list is not in ascending order.
    NotSorted(Field),
    /// The bundle's `bundle_id` does not match its content.
    BundleIdMismatch,
    /// The invite text does not start with `hushpeer://i/`.
    BadPrefix,
    /// The invite text is not canonical base64url.
    BadBase64,
    /// Hints are not allowed in an invite link (only in a QR payload).
    HintNotAllowed,
    /// Input length is not the size of this frame type.
    WrongFrameSize,
    /// The output buffer does not have the encoded size.
    WrongOutputSize,
}

/// A decode or encode error with the byte offset where it was found.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WireError {
    pub kind: ErrorKind,
    pub offset: usize,
}

impl WireError {
    pub(crate) const fn new(kind: ErrorKind, offset: usize) -> Self {
        Self { kind, offset }
    }
}

impl fmt::Display for WireError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?} at byte {}", self.kind, self.offset)
    }
}

impl std::error::Error for WireError {}

pub type Result<T> = core::result::Result<T, WireError>;
