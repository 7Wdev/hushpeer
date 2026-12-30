//! Hushpeer identity layer (HLD §5; `docs/spec/M1a-store-and-identity.md`).
//!
//! - [`keys`]: derivations from `root_seed`, random device keys.
//! - [`manifest`], [`prekey`]: device manifests and signed prekeys.
//! - [`door`]: who comes in by a link: the rule of M5c §3.4 (pure, `now_ms`).
//! - [`invitekey`]: the key in each copy of the user's link (M5c §3.1).
//! - [`invite`]: invite derivations, bundle, request work and postage.
//! - [`lanes`]: tokens, access word, lanes, eviction, flood detection (pure, `now_ms`).
//! - [`aks`]: address key sets and rotation batching.
//! - [`beacon`]: the account beacon, manifest object and reintroduction notice (M5a §6.3).
//! - [`beacon_store`]: what the account beacon keeps in the store (M5a §3.6, §6.3).
//! - [`reintro`]: the live reintroduction handshake (M5a §6.3).
//! - [`devlink`]: the device-link handshake, digits, sealed channel and resume (M5a §2, §7.2).
//! - [`devstate`]: the account-state stream's order, padding and `End` check (M5a §2.5, §7.3).
//! - [`leave`]: a device that leaves its account: its manifest, the wait, the erase (M5a §3.4).
//! - [`mailbox`]: the owner's mailbox choice: presence rings, score, pick, slots (M5a §5.2).
//! - [`mailbox_store`]: mailbox duty and the owner's choice over the store (M5a §5.1 to §5.6).
//! - [`sync`]: own-device sync rules: clock, sender, last writer wins, block against unblock (M5a §4.2).
//! - [`syncrepair`]: lost sync ops: key hash, digests, lists, what to re-send, pace (M5a §4.4).
//! - [`syncstore`]: own-device sync and the lost-op repair over the store (M5a §4.2 to §4.4).
//! - [`pair`]: the pair-key proof by which own devices recognise each other on a link (M5a §4.6).
//! - [`names`], [`safety`]: display names and the safety code.
//! - [`posting`]: what is known of the backup's posts: digests, other devices' changes, names (M5a §6.1).
//! - [`restore`]: the restore from version 2 backups: the merge of a newer blob (M5a §6.1, §6.3).
//! - [`account`]: everything above persisted through `hp-store`.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

pub mod account;
pub mod aks;
pub mod aks_lag;
pub mod backup;
pub mod beacon;
pub mod beacon_store;
pub mod devhistory;
pub mod covers;
pub mod devlink;
pub mod devstate;
pub mod blockstore;
pub mod door;
pub mod due;
pub mod error;
pub mod invite;
pub mod invitekey;
pub mod keys;
pub mod lanes;
pub mod leave;
pub mod mailbox;
pub mod mailbox_store;
pub mod manifest;
pub mod names;
pub mod own_again;
pub mod pair;
pub mod posting;
pub mod prekey;
pub mod reintro;
pub mod restore;
pub mod safety;
pub mod sync;
pub mod syncrepair;
pub mod syncsm;
pub mod syncstore;
pub mod transfer;

pub use account::{Account, IdentityEvent, OpenedSetup, RequestOutcome, SetupKeys, SetupOpener};
pub use error::{IdentityError, Result};
