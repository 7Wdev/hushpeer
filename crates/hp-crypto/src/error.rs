//! Errors (spec §2.1). No variant carries secret data.

use core::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[non_exhaustive]
pub enum CryptoError {
    InvalidPublicKey,
    InvalidSignature,
    InvalidLength,
    AeadOpenFailed,
    CounterExhausted,
    NonContributoryDh,
    ShamirInvalidShares,
    ShamirInvalidParameters,
    Bip39UnknownWord,
    Bip39WrongWordCount,
    Bip39BadChecksum,
    PostageBitsOutOfRange,
    Argon2,
    SigningFailed,
}

impl fmt::Display for CryptoError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Debug::fmt(self, f)
    }
}

impl std::error::Error for CryptoError {}
