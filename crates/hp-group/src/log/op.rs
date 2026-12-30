//! An operation as the rules see it. Its bytes are `hp-wire`'s (layouts §4.1, §4.2).

use super::cut::Cutoffs;

pub type AccountId = [u8; 32];
pub type DeviceId = [u8; 16];
pub type OpHash = [u8; 32];
/// `op_key_hash`, or `join_key_hash` (layouts §4.1).
pub type KeyHash = [u8; 32];
/// Devices of one account with the keys that they sign operations with, as somebody has heard them.
pub type DeviceKeys = Vec<(DeviceId, KeyHash)>;

/// Who may write, or who may add.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Who {
    All,
    /// The stricter value: the owner and the admins.
    Admins,
}

/// What somebody is in the group.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Role {
    Member,
    Admin,
    Owner,
}

/// Somebody who is added, with the join key that the adder has made for them.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct Added {
    pub account: AccountId,
    pub join_key: KeyHash,
}

/// An operation whose signatures hold and whose hash is right. Whether the key is one of its
/// author's is for the rules to say (layouts §4.3).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Op {
    pub hash: OpHash,
    pub account: AccountId,
    pub device: DeviceId,
    /// Of the key that signed it.
    pub key: KeyHash,
    /// The operations that the author had when writing this one; empty only in `Create`.
    pub parents: Vec<OpHash>,
    pub body: Body,
}

/// What an operation does, as far as §6.3 asks. What else its bytes hold (names, manifests, times) stays with the caller.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Body {
    Create { write: Who, add: Who, timer_s: u32, picture: bool },
    Add { people: Vec<Added> },
    Remove { account: AccountId, cutoffs: Cutoffs },
    /// With the author's own devices.
    Leave { cutoffs: Cutoffs },
    /// `SetRole(X, admin)`, a promotion, with the keys that count for X from then on.
    Promote { account: AccountId, keys: DeviceKeys },
    /// `SetRole(X, member)`. With no keys it says nothing about them.
    Demote { account: AccountId, keys: DeviceKeys, cutoffs: Cutoffs },
    Mute { account: AccountId, cutoffs: Cutoffs },
    /// The cut-offs say from which counter each device is heard again.
    Unmute { account: AccountId, cutoffs: Cutoffs },
    /// A field that isn't named is `None`. The cut-offs belong to `write`.
    SetPolicy { write: Option<Who>, add: Option<Who>, cutoffs: Cutoffs },
    /// Which of the three it names.
    SetProfile { name: bool, description: bool, picture: bool },
    /// 0 is off.
    SetTimer { timer_s: u32 },
    TransferOwner { to: AccountId, keys: DeviceKeys },
    Accept { offer: OpHash },
    /// Of the author's own account: devices with their keys, and those that it revokes. The first
    /// one of somebody who was added is signed with their join key, too.
    Devices { keys: DeviceKeys, revoked: Vec<DeviceId>, join_key: Option<KeyHash> },
    /// In the log, and not judged by §6.3; §4 says which change counts.
    RotateSecret,
}

impl Body {
    /// Rule 2: these always stand.
    pub(super) fn always(&self) -> bool {
        matches!(self, Body::Create { .. } | Body::Devices { .. } | Body::Leave { .. } | Body::TransferOwner { .. } | Body::Accept { .. })
    }

    /// An `Add` or a promotion.
    pub(super) fn gives(&self) -> bool {
        matches!(self, Body::Add { .. } | Body::Promote { .. })
    }

    /// The people that it is about, other than the author of a `Leave`.
    pub(super) fn targets(&self) -> impl Iterator<Item = &AccountId> {
        let (many, one): (&[Added], Option<&AccountId>) = match self {
            Body::Add { people } => (people, None),
            Body::Remove { account, .. }
            | Body::Promote { account, .. }
            | Body::Demote { account, .. }
            | Body::Mute { account, .. }
            | Body::Unmute { account, .. } => (&[], Some(account)),
            _ => (&[], None),
        };
        many.iter().map(|p| &p.account).chain(one)
    }

    /// The keys that a `SetRole` lists for the one it's about.
    pub(super) fn role_keys(&self) -> &[(DeviceId, KeyHash)] {
        match self {
            Body::Promote { keys, .. } | Body::Demote { keys, .. } => keys,
            _ => &[],
        }
    }
}
