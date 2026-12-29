//! Session errors. None carries key material or message content.

#[derive(Debug, Clone, PartialEq, Eq)]
#[non_exhaustive]
pub enum SessionError {
    /// A wire object failed to decode.
    Malformed,
    /// No session key opened the header, or the body did not authenticate.
    Undecryptable,
    /// A skip beyond `MAX_SKIP`, or a key that no longer exists.
    SkipLimit,
    /// The Braid rejected the message (integrity, lengths).
    Braid(&'static str),
    /// An all-zero Diffie-Hellman output.
    NonContributory,
    /// The session cannot send yet (no sending chain).
    CannotSend,
    /// Setup failures (M1b §3.5).
    NoPrekey,
    BadIdentityBlock,
    UnknownInitiator,
    /// Opened, but what an unproven session may keep is full (M1a §6.9): nothing was taken.
    NoRoom,
    /// Opened, but it is a contact's and this device is leaving its account (M5a §3.4): nothing was
    /// taken.
    NotTaken,
    KeyConfirmationFailed,
    /// Content too large for the chosen path.
    TooLarge,
    /// M5a §4.1: a `SYNC` sent to another account, or anything else sent to the own account.
    WrongConversation,
}

impl core::fmt::Display for SessionError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for SessionError {}

impl From<hp_wire::WireError> for SessionError {
    fn from(_: hp_wire::WireError) -> Self {
        Self::Malformed
    }
}
impl From<hp_crypto::CryptoError> for SessionError {
    fn from(e: hp_crypto::CryptoError) -> Self {
        match e {
            hp_crypto::CryptoError::NonContributoryDh => Self::NonContributory,
            _ => Self::Undecryptable,
        }
    }
}

/// Transcript checkpoints (M1b §13.3). Production code passes [`NoTrace`].
pub trait Trace {
    fn key(&mut self, name: &str, value: &[u8]);
}

/// Records nothing.
pub struct NoTrace;
impl Trace for NoTrace {
    fn key(&mut self, _name: &str, _value: &[u8]) {}
}
