//! Hushpeer platform traits (HLD §15). M1 defines [`KeyVault`] and its two software
//! implementations (brief decision 3; `docs/spec/M1a-store-and-identity.md` §2.2):
//! [`InMemoryVault`] for tests and [`PassphraseVault`], the HLD §5.2 Linux fallback.
//! Hardware vaults (Android Keystore, Secure Enclave, TPM) come with the platform milestones.

#![forbid(unsafe_code)]
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]

mod lan;
mod vault;

pub use hp_wire::{VaultKind, VaultSlot};
pub use lan::{default_route_addrs, select as select_lan, DefaultLanInterfaces, LanIf, LanInterfaces, Multicast, NoMulticastLock, DENY_PREFIXES};
pub use vault::{AuthPurpose, FixedAuth, InMemoryVault, KeyVault, NoAuth, PassphraseVault, UserAuth, VaultError, PASSPHRASE_MAX, PASSPHRASE_MIN};
