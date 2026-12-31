//! Sender keys (docs/spec/M5b-groups.md §5.2, §5.3; layouts §2.2, §3): piece 4 of §12. In a group of
//! more than `GROUP_PAIRWISE_MAX` devices each device that writes has a chain of its own. Every
//! message takes a step of it, and every other device is told the chain once, in a session.
//!
//! - [`Own`]: this device's chain. When a new one is due, who has it, and from which place on each
//!   device is to have it.
//! - [`Theirs`]: the others' chains. Finds the one that an envelope is of by its hint, opens it, and
//!   keeps the keys of numbers that were passed over.
//!
//! **Pure:** no clock, network or session, and the state is what [`Own::save`] and [`Theirs::save`]
//! give. *Store it before anything leaves:* a chain that comes back from an older state would seal a
//! second message with the same key.
//!
//! **What a member sends must not take the place of what another one wrote** (orch, 8217539445). So an
//! envelope changes nothing here before its signature has held, and a chain is known by the device
//! that told it, never by what it says of itself.

#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::indexing_slicing))]

mod own;
mod theirs;
#[cfg(test)]
mod tests;

pub use own::{ChainError, Own, Written};
pub use theirs::{Learned, Opens, Theirs};

use hp_crypto::group as crypto;
use hp_crypto::SecretBytes;
use hp_wire::consts::{DEVICE_ID_LEN, GROUP_KEEP, SENDER_KEY_ROTATION};
use hp_wire::{Reader, WireError};
use zeroize::Zeroizing;

use crate::pass::MemberDevice;

type Key = SecretBytes<32>;

/// A saved state that can't be read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Unreadable;

impl From<WireError> for Unreadable {
    fn from(_: WireError) -> Self {
        Self
    }
}

/// The version of the two states as they are saved.
const SAVED: u8 = 1;

fn copy(k: &Key) -> Key {
    // `SecretBytes` isn't `Clone`, so that each copy is seen
    let mut a = Zeroizing::new([0u8; 32]);
    a.copy_from_slice(k.expose_secret());
    Key::from_array(*a)
}

fn ms(d: std::time::Duration) -> u64 {
    u64::try_from(d.as_millis()).unwrap_or(u64::MAX)
}

/// The key `steps` further on.
fn onward(k: &Key, steps: u32) -> Key {
    let mut k = copy(k);
    for _ in 0..steps {
        k = crypto::next_chain_key(&k);
    }
    k
}

fn put_device(v: &mut Vec<u8>, d: &MemberDevice) {
    v.extend_from_slice(&d.account);
    v.extend_from_slice(&d.device);
}

fn get_device(r: &mut Reader<'_>) -> Result<MemberDevice, Unreadable> {
    Ok(MemberDevice { account: *r.array::<32>()?, device: *r.array::<DEVICE_ID_LEN>()? })
}

fn get_key(r: &mut Reader<'_>) -> Result<Key, Unreadable> {
    Key::from_slice(r.bytes(32)?).ok_or(Unreadable)
}

/// A count in a saved state, no greater than what is left could hold with `each` bytes for one.
fn get_count(r: &mut Reader<'_>, each: usize) -> Result<usize, Unreadable> {
    let n = usize::try_from(r.u32()?).unwrap_or(usize::MAX);
    if n > r.remaining() / each.max(1) {
        return Err(Unreadable);
    }
    Ok(n)
}

fn put_count(v: &mut Vec<u8>, n: usize) {
    v.extend_from_slice(&u32::try_from(n).unwrap_or(u32::MAX).to_be_bytes());
}

/// So long after a chain was made, or told to us, nothing that it sealed is kept by anybody.
const CHAIN_GONE: std::time::Duration = GROUP_KEEP.saturating_add(SENDER_KEY_ROTATION);

/// So many chains of one device are kept at most, its present one among them. An honest one that is
/// asked for all of them tells no more than that.
const CHAINS_MAX: usize = 16;
