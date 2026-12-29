//! Identity errors. None carries key material.

use hp_store::StoreError;
use hp_wire::WireError;

#[derive(Debug)]
#[non_exhaustive]
pub enum IdentityError {
    /// A wire object failed to decode.
    Wire(WireError),
    /// `account_id` does not match the AIK, or not the expected account.
    WrongAccountId,
    /// A signature does not verify.
    BadSignature,
    /// A key does not decode.
    BadKey,
    /// More than 8 devices.
    TooManyDevices,
    /// More than 32 revoked devices.
    TooManyRevoked,
    /// A received manifest has a lower version than the stored one.
    StaleVersion { stored: u64 },
    /// A received manifest lists a device the stored manifest revoked.
    RevivedDevice,
    /// A prekey record for a device not in the manifest (ignored, not an error to the sender).
    UnknownDevice,
    /// A prekey record dated too far in the future.
    FromFuture,
    /// A display name, access word or passphrase outside its bounds.
    InvalidInput(&'static str),
    /// The invite is unknown, used, expired or revoked.
    InviteNotOpen,
    /// The stored account or device state is missing or malformed.
    Corrupt(&'static str),
    /// No account in this store.
    NoAccount,
    /// A sealed beacon, manifest object or notice did not open: another key, epoch, account or
    /// pair, a hash that does not match its `ObjectRef`, or tampering (M5a §6.3).
    NotOpened,
    /// A reintroduction message out of order, or one whose MAC or probe does not check (M5a
    /// §6.3); the handshake on that link is aborted with no answer.
    HandshakeFailed,
    /// A device-link session ended (M5a §2.6), with the reason to send or show.
    LinkAborted(hp_wire::devlink::AbortReason),
    /// A sync op refused (M5a §4.2): from a device not in the current own manifest, not made by
    /// the device that sent it, or with a counter out of range. It is dropped.
    SyncRefused,
    /// Signing failed (ML-DSA rejection sampling gave up; retry).
    SigningFailed,
    /// The account slot has to be unlocked for this (the AIK signs a new manifest); nothing was
    /// changed.
    NeedsUnlock,
    /// The account's last device cannot leave it (M5a §3.4): nobody would hold the account.
    LastDevice,
    /// This device is leaving its account already (M5a §3.4).
    Leaving,
    /// A step not built yet (an M5a step 6 seam); nothing was changed.
    NotYet(&'static str),
    Store(StoreError),
}

impl core::fmt::Display for IdentityError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{self:?}")
    }
}

impl std::error::Error for IdentityError {}

impl From<WireError> for IdentityError {
    fn from(e: WireError) -> Self {
        Self::Wire(e)
    }
}
impl From<StoreError> for IdentityError {
    fn from(e: StoreError) -> Self {
        Self::Store(e)
    }
}
impl From<hp_store::sql::Error> for IdentityError {
    fn from(e: hp_store::sql::Error) -> Self {
        Self::Store(StoreError::from(e))
    }
}

pub type Result<T> = core::result::Result<T, IdentityError>;
