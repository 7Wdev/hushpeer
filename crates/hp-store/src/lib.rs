//! Hushpeer storage (HLD §13; `docs/spec/M1a-store-and-identity.md` §2–§3).
//!
//! - One SQLCipher database per installation (`hushpeer.db`) and a separate relay store
//!   (`relay.db`) with hard quotas, both keyed from the device master key that the
//!   [`hp_platform::KeyVault`] unwraps (`vault.bin`).
//! - Private-key columns are sealed a second time under a column key ([`ColumnSealer`]).
//! - Writes go through [`Store::transaction`]; deletions of key material are followed by a WAL
//!   checkpoint so `secure_delete` reaches the file.
//!
//! This crate owns connection settings, schema, migrations, sealing and quotas. The queries of
//! the identity layer live in `hp-identity`, which reaches the connection through
//! [`Store::transaction`] and the re-exported `rusqlite` types.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod db;
mod error;
mod files;
mod relay;
mod reserve;
mod schema;
mod seal;
mod store;

pub use error::StoreError;
pub use relay::{BucketKind, CarriedItem, OwnRow, PieceOutcome, PutOutcome, PutPolicy, RelayOp, RelayStore};
pub use reserve::RESERVE_FILE;
pub use schema::{MAIN_SCHEMA_VERSION, RELAY_SCHEMA_VERSION};
pub use seal::{open_value, seal_value, ColumnSealer};
pub use store::{PendingStore, Store, MAIN_DB, RELAY_DB, VAULT_FILE};

/// The `rusqlite` types callers need for their queries.
pub mod sql {
    pub use rusqlite::types::Value;
    pub use rusqlite::{params, params_from_iter, Connection, Error, OptionalExtension, Row, Transaction};
}

pub type Result<T> = core::result::Result<T, StoreError>;
