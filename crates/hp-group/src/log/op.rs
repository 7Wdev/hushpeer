//! An operation as the rules see it. Its bytes are `hp-wire`'s (layouts §4.1, §4.2).

use super::cut::Cutoffs;

pub type AccountId = [u8; 32];
pub type DeviceId = [u8; 16];
pub type OpHash = [u8; 32];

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

/// An operation whose signature holds. Whose key signed it is another question ([`super::Keys`]).
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Op {
    pub hash: OpHash,
    pub account: AccountId,
    pub device: DeviceId,
    /// The operations that the author had when writing this one; empty only in `Create`.
    pub parents: Vec<OpHash>,
    pub body: Body,
}

/// What an operation does, as far as §6.3 asks. What else its bytes hold (names, manifests, keys,
/// times) stays with the caller.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum Body {
    Create { write: Who, add: Who, timer_s: u32, picture: bool },
    Add { accounts: Vec<AccountId> },
    Remove { account: AccountId, cutoffs: Cutoffs },
    /// With the author's own devices.
    Leave { cutoffs: Cutoffs },
    /// `SetRole(X, admin)`, a promotion.
    Promote { account: AccountId },
    /// `SetRole(X, member)`.
    Demote { account: AccountId, cutoffs: Cutoffs },
    Mute { account: AccountId, cutoffs: Cutoffs },
    /// The cut-offs say from which counter each device is heard again.
    Unmute { account: AccountId, cutoffs: Cutoffs },
    /// A field that isn't named is `None`. The cut-offs belong to `write`.
    SetPolicy { write: Option<Who>, add: Option<Who>, cutoffs: Cutoffs },
    /// Which of the three it names.
    SetProfile { name: bool, description: bool, picture: bool },
    /// 0 is off.
    SetTimer { timer_s: u32 },
    TransferOwner { to: AccountId },
    Accept { offer: OpHash },
    /// The devices of the author's own account that it revokes.
    Devices { revoked: Vec<DeviceId> },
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
    pub(super) fn targets(&self) -> &[AccountId] {
        match self {
            Body::Add { accounts } => accounts,
            Body::Remove { account, .. }
            | Body::Promote { account }
            | Body::Demote { account, .. }
            | Body::Mute { account, .. }
            | Body::Unmute { account, .. } => core::slice::from_ref(account),
            _ => &[],
        }
    }
}
