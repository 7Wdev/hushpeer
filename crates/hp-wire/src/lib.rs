//! Hushpeer wire formats: byte layouts and constants (HLD §15, §17;
//! `docs/spec/M0-wire-and-crypto.md`).
//!
//! Every decoder rejects trailing bytes, unknown versions and out-of-range lengths, allocates no
//! more than its input length, and never panics. Cryptographic content is carried as opaque
//! fixed-length bytes; `hp-crypto` checks it when it is used.

#![forbid(unsafe_code)]
#![cfg_attr(
    not(test),
    deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing)
)]

pub mod base64url;
pub mod block;
pub mod bundle;
mod codec;
pub mod consts;
pub mod devlink;
pub mod devrecord;
pub mod backup;
pub mod beacon;
pub mod reintro;
pub mod pair;
pub mod sync;
pub mod endpoint;
pub mod error;
pub mod frame;
pub mod group;
pub mod group_op;
pub mod group_records;
pub mod group_welcome;
pub mod identity;
pub mod invite;
pub mod manifest;
pub mod presence;
pub mod net;
pub mod route;
pub mod session;

pub use block::{LinkWord, MarkList, Word, WordKind};
pub use bundle::{Bundle, BundleFields, BundleKind, Payload, SymbolPayload};
pub use codec::{Reader, Writer};
pub use endpoint::Endpoint;
pub use error::{ErrorKind, Field, Result, WireError};
pub use frame::{Frame, FrameSize};
pub use identity::{AddressKeySet, OwnAddressKeySet, ContactRequest, InviteBundle, InviteBundleSealed, MailboxRows, RequestBody, SecretKey32, VaultBlob, VaultFile, VaultKind, VaultSlot};
pub use invite::{Hints, Invite, InviteKind, InviteSeed};
pub use manifest::{DeviceEntry, Manifest, PrekeyRecord};
pub use presence::{Anchor, NatClass, PresencePlain, PresenceSealed};
