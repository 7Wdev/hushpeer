//! Groups among the own devices (docs/spec/M5b-layouts.md §6): the bodies of sync ops 40 to 46, of
//! the device link's state records 32 to 38 and history record 6, and the entry of backup section 10.
//!
//! *Only the bodies.* `SyncOp`, `StateItem`, `HistoryItem` and `AccountBackupV2` don't know them yet:
//! whoever hooks them in raises `SYNC_VERSION`, `DEVLINK_VERSION` and `BACKUP_V2_VERSION` in the same
//! commit (docs/wire-numbers.md).

use core::fmt;

use zeroize::Zeroizing;

use crate::beacon::ObjectRef;
use crate::codec::Reader;
use crate::consts::{ACCOUNT_ID_LEN, DEVICE_ID_LEN, ENVELOPE_LEN, GROUP_NAME_MAX, GROUP_OP_MAX};
use crate::devrecord::{read_padded, write_padded, UserText};
use crate::error::{ErrorKind, Field, Result, WireError};
use crate::group::{key, oor, GroupEnvelope, GroupSecret, MailboxGroupKey, SenderKey, Welcome, LOCATED_MAX, SENDER_KEY_LEN};
use crate::group_op::Operation;
use crate::identity::SecretKey32;

/// Sync op kinds of groups. All but `READ` are in the digest of M5a §4.4.
pub mod group_sync_kind {
    pub const JOINED: u8 = 40;
    pub const GONE: u8 = 41;
    pub const OP_KEY: u8 = 42;
    pub const SECRET_HELD: u8 = 43;
    pub const OFFER_BACK: u8 = 44;
    pub const READ: u8 = 45;
    pub const SETTING: u8 = 46;
}

/// State record kinds of groups, after `MailboxDuty` in the stream.
pub mod group_state_kind {
    pub const GROUP: u8 = 32;
    pub const OP: u8 = 33;
    pub const REIGN: u8 = 34;
    pub const CHAIN: u8 = 35;
    pub const CUTOFF: u8 = 36;
    pub const MAILBOX: u8 = 37;
    pub const SAID: u8 = 38;
}

/// The history record that holds an envelope kept for others.
pub const GROUP_HISTORY_ENVELOPE: u8 = 6;
/// The backup's section of groups.
pub const GROUP_BACKUP_SECTION: u8 = 10;
/// `conversation.kind` of a group, where `peer` is the `group_id`.
pub const GROUP_CONVERSATION_KIND: u8 = 2;

/// A byte of flags of which none has a name yet.
fn no_flags(r: &mut Reader<'_>) -> Result<()> {
    r.zeros(1, ErrorKind::ReservedNonZero)
}

// -------------------------------------------------------------------------------------- sync ops

/// Why a group is gone from this account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum GoneWhy {
    Left = 1,
    Removed = 2,
    DeletedHere = 3,
}

/// The body of a sync op about a group.
pub enum GroupSync {
    /// 40: where the state lies, for a device that isn't in the group yet.
    Joined(Welcome),
    /// 41
    Gone { group_id: [u8; 32], why: GoneWhy },
    /// 42: a new device's own key, so that an old one can list it.
    OpKey { group_id: [u8; 32], op_key_hash: [u8; 32] },
    /// 43
    SecretHeld { group_id: [u8; 32], secret: GroupSecret },
    /// 44: the withdrawal of an open offer, signed with it, where any own device finds it.
    OfferBack { group_id: [u8; 32], offer: [u8; 32], withdrawal: ObjectRef },
    /// 45: read up to this message.
    Read { group_id: [u8; 32], message_id: [u8; 8] },
    /// 46
    Setting { group_id: [u8; 32], silent_until_ms: u64 },
}

impl fmt::Debug for GroupSync {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GroupSync({})", self.kind())
    }
}

impl GroupSync {
    pub fn kind(&self) -> u8 {
        use group_sync_kind::*;
        match self {
            Self::Joined(_) => JOINED,
            Self::Gone { .. } => GONE,
            Self::OpKey { .. } => OP_KEY,
            Self::SecretHeld { .. } => SECRET_HELD,
            Self::OfferBack { .. } => OFFER_BACK,
            Self::Read { .. } => READ,
            Self::Setting { .. } => SETTING,
        }
    }

    /// Wiped on drop: some hold a key.
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        let mut v = Zeroizing::new(Vec::with_capacity(32 + 32 + LOCATED_MAX));
        match self {
            Self::Joined(w) => w.put(&mut v)?,
            Self::Gone { group_id, why } => {
                v.extend_from_slice(group_id);
                v.push(*why as u8);
            }
            Self::OpKey { group_id, op_key_hash } => {
                v.extend_from_slice(group_id);
                v.extend_from_slice(op_key_hash);
            }
            Self::SecretHeld { group_id, secret } => {
                v.extend_from_slice(group_id);
                secret.put(&mut v);
            }
            Self::OfferBack { group_id, offer, withdrawal } => {
                v.extend_from_slice(group_id);
                v.extend_from_slice(offer);
                withdrawal.put(&mut v, 64)?;
            }
            Self::Read { group_id, message_id } => {
                v.extend_from_slice(group_id);
                v.extend_from_slice(message_id);
            }
            Self::Setting { group_id, silent_until_ms } => {
                v.extend_from_slice(group_id);
                v.extend_from_slice(&silent_until_ms.to_be_bytes());
                v.push(0);
            }
        }
        Ok(v)
    }

    pub fn decode(kind: u8, body: &[u8]) -> Result<Self> {
        use group_sync_kind::*;
        let mut r = Reader::new(body);
        let s = match kind {
            JOINED => Self::Joined(Welcome::get(&mut r)?),
            GONE => {
                let group_id = *r.array()?;
                let why = match r.u8()? {
                    1 => GoneWhy::Left,
                    2 => GoneWhy::Removed,
                    3 => GoneWhy::DeletedHere,
                    _ => return Err(oor(Field::GroupValue, 32)),
                };
                Self::Gone { group_id, why }
            }
            OP_KEY => Self::OpKey { group_id: *r.array()?, op_key_hash: *r.array()? },
            SECRET_HELD => Self::SecretHeld { group_id: *r.array()?, secret: GroupSecret::get(&mut r)? },
            OFFER_BACK => Self::OfferBack { group_id: *r.array()?, offer: *r.array()?, withdrawal: ObjectRef::get(&mut r)? },
            READ => Self::Read { group_id: *r.array()?, message_id: *r.array()? },
            SETTING => {
                let (group_id, silent_until_ms) = (*r.array()?, r.u64()?);
                no_flags(&mut r)?;
                Self::Setting { group_id, silent_until_ms }
            }
            _ => return Err(oor(Field::SyncKind, 0)),
        };
        r.finish()?;
        Ok(s)
    }
}

// --------------------------------------------------------------------------------- state records

/// A group as an own device knows it.
pub struct GroupRow {
    pub group_id: [u8; 32],
    pub secret: SecretKey32,
    /// The secret before, still listened on.
    pub secret_before: Option<SecretKey32>,
    pub door_key: SecretKey32,
    pub door_key_before: Option<SecretKey32>,
    /// The next counter of the device that sends this; a new device has its own.
    pub next_seq: u64,
    pub joined_ms: u64,
}

pub(crate) fn put_opt(v: &mut Vec<u8>, k: &Option<SecretKey32>) -> Result<()> {
    match k {
        // all zero is "none"
        Some(k) if k.expose_secret() == &[0; 32] => return Err(oor(Field::GroupValue, v.len())),
        Some(k) => v.extend_from_slice(k.expose_secret()),
        None => v.extend_from_slice(&[0; 32]),
    }
    Ok(())
}

pub(crate) fn get_opt(r: &mut Reader<'_>) -> Result<Option<SecretKey32>> {
    let k = key(r)?;
    Ok((k.expose_secret() != &[0; 32]).then_some(k))
}

/// A mailbox key that an own device is told of: `op` is 1.
fn has_keys(k: &MailboxGroupKey) -> Result<()> {
    if k.keys.is_none() {
        return Err(oor(Field::Kind, ACCOUNT_ID_LEN + 2));
    }
    Ok(())
}

/// The body of a state record about a group.
pub enum GroupState {
    /// 32
    Group(GroupRow),
    /// 33
    Op(Box<Operation>),
    /// 34: the first `Accept` that came for the reign with this number.
    Reign { group_id: [u8; 32], number: u16, accept: [u8; 32] },
    /// 35
    Chain { group_id: [u8; 32], account: [u8; ACCOUNT_ID_LEN], device: [u8; DEVICE_ID_LEN], chain: SenderKey },
    /// 36: the highest counter heard from a device.
    Cutoff { group_id: [u8; 32], account: [u8; ACCOUNT_ID_LEN], device: [u8; DEVICE_ID_LEN], seq: u64 },
    /// 37: a key that this account serves as a mailbox, and whose. Never one that is dropped.
    Mailbox { owner: [u8; ACCOUNT_ID_LEN], key: MailboxGroupKey },
    /// 38: the key that a device has named for itself in a session. It has the last word (§4.3).
    Said { group_id: [u8; 32], account: [u8; ACCOUNT_ID_LEN], device: [u8; DEVICE_ID_LEN], op_key_hash: [u8; 32] },
}

impl fmt::Debug for GroupState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GroupState({})", self.kind())
    }
}

const _: () = assert!(32 + 32 + DEVICE_ID_LEN + SENDER_KEY_LEN > 5 * 32 + 8 + 8);

impl GroupState {
    pub fn kind(&self) -> u8 {
        use group_state_kind::*;
        match self {
            Self::Group(_) => GROUP,
            Self::Op(_) => OP,
            Self::Reign { .. } => REIGN,
            Self::Chain { .. } => CHAIN,
            Self::Cutoff { .. } => CUTOFF,
            Self::Mailbox { .. } => MAILBOX,
            Self::Said { .. } => SAID,
        }
    }

    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        // sized once, so that no growth leaves a key behind; an operation holds none
        let mut v = Zeroizing::new(Vec::with_capacity(32 + 32 + DEVICE_ID_LEN + SENDER_KEY_LEN));
        match self {
            Self::Group(g) => {
                v.extend_from_slice(&g.group_id);
                v.extend_from_slice(g.secret.expose_secret());
                put_opt(&mut v, &g.secret_before)?;
                v.extend_from_slice(g.door_key.expose_secret());
                put_opt(&mut v, &g.door_key_before)?;
                v.extend_from_slice(&g.next_seq.to_be_bytes());
                v.extend_from_slice(&g.joined_ms.to_be_bytes());
                v.push(0);
            }
            Self::Op(o) => v = Zeroizing::new(o.encode()?),
            Self::Reign { group_id, number, accept } => {
                v.extend_from_slice(group_id);
                v.extend_from_slice(&number.to_be_bytes());
                v.extend_from_slice(accept);
            }
            Self::Chain { group_id, account, device, chain } => {
                v.extend_from_slice(group_id);
                v.extend_from_slice(account);
                v.extend_from_slice(device);
                chain.put(&mut v)?;
            }
            Self::Cutoff { group_id, account, device, seq } => {
                v.extend_from_slice(group_id);
                v.extend_from_slice(account);
                v.extend_from_slice(device);
                v.extend_from_slice(&seq.to_be_bytes());
            }
            Self::Mailbox { owner, key } => {
                has_keys(key)?;
                v.extend_from_slice(owner);
                key.put(&mut v)?;
            }
            Self::Said { group_id, account, device, op_key_hash } => {
                v.extend_from_slice(group_id);
                v.extend_from_slice(account);
                v.extend_from_slice(device);
                v.extend_from_slice(op_key_hash);
            }
        }
        Ok(v)
    }

    pub fn decode(kind: u8, body: &[u8]) -> Result<Self> {
        use group_state_kind::*;
        if body.len() > GROUP_OP_MAX {
            return Err(oor(Field::GroupLen, GROUP_OP_MAX));
        }
        let mut r = Reader::new(body);
        let s = match kind {
            GROUP => {
                let g = GroupRow {
                    group_id: *r.array()?,
                    secret: key(&mut r)?,
                    secret_before: get_opt(&mut r)?,
                    door_key: key(&mut r)?,
                    door_key_before: get_opt(&mut r)?,
                    next_seq: r.u64()?,
                    joined_ms: r.u64()?,
                };
                no_flags(&mut r)?;
                Self::Group(g)
            }
            OP => return Operation::decode(body).map(|o| Self::Op(Box::new(o))),
            REIGN => Self::Reign { group_id: *r.array()?, number: r.u16()?, accept: *r.array()? },
            CHAIN => Self::Chain { group_id: *r.array()?, account: *r.array()?, device: *r.array()?, chain: SenderKey::get(&mut r)? },
            CUTOFF => Self::Cutoff { group_id: *r.array()?, account: *r.array()?, device: *r.array()?, seq: r.u64()? },
            MAILBOX => {
                let (owner, key) = (*r.array()?, MailboxGroupKey::get(&mut r)?);
                has_keys(&key)?;
                Self::Mailbox { owner, key }
            }
            SAID => Self::Said { group_id: *r.array()?, account: *r.array()?, device: *r.array()?, op_key_hash: *r.array()? },
            _ => return Err(oor(Field::DevlinkRecordKind, 0)),
        };
        r.finish()?;
        Ok(s)
    }
}

// ------------------------------------------------------------------------- history and the backup

/// History record 6: an envelope kept for others, `group_id ‖ received_ms (8) ‖ 400 B`.
#[derive(Clone, PartialEq, Eq)]
pub struct GroupHistoryEnvelope {
    pub group_id: [u8; 32],
    pub received_ms: u64,
    pub envelope: GroupEnvelope,
}

impl fmt::Debug for GroupHistoryEnvelope {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GroupHistoryEnvelope({:?})", self.envelope)
    }
}

impl GroupHistoryEnvelope {
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut v = Vec::with_capacity(32 + 8 + ENVELOPE_LEN);
        v.extend_from_slice(&self.group_id);
        v.extend_from_slice(&self.received_ms.to_be_bytes());
        v.extend_from_slice(&self.envelope.encode()?);
        Ok(v)
    }

    pub fn decode(body: &[u8]) -> Result<Self> {
        let mut r = Reader::new(body);
        let (group_id, received_ms) = (*r.array()?, r.u64()?);
        let at = r.offset();
        let envelope = GroupEnvelope::decode(r.array::<ENVELOPE_LEN>()?).map_err(|e| WireError::new(e.kind, e.offset + at))?;
        r.finish()?;
        Ok(Self { group_id, received_ms, envelope })
    }
}

/// One group in the backup: enough to come back to it by a contact or a door.
pub struct GroupBackup {
    pub group_id: [u8; 32],
    pub secret: SecretKey32,
    pub door_key: SecretKey32,
    /// Its name as it was, `len (1) ‖ 64 B`, zero padded.
    pub name: UserText,
    pub joined_ms: u64,
}

/// `GroupBackup`'s length.
pub const GROUP_BACKUP_LEN: usize = 32 + 32 + 32 + 1 + GROUP_NAME_MAX + 8 + 1;

impl fmt::Debug for GroupBackup {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GroupBackup({:?})", self.name)
    }
}

impl GroupBackup {
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        let mut v = Zeroizing::new(Vec::with_capacity(GROUP_BACKUP_LEN));
        v.extend_from_slice(&self.group_id);
        v.extend_from_slice(self.secret.expose_secret());
        v.extend_from_slice(self.door_key.expose_secret());
        write_padded(&mut v, &self.name.0, GROUP_NAME_MAX, Field::Name)?;
        v.extend_from_slice(&self.joined_ms.to_be_bytes());
        v.push(0);
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let g = Self { group_id: *r.array()?, secret: key(&mut r)?, door_key: key(&mut r)?, name: read_padded(&mut r, GROUP_NAME_MAX, Field::Name)?, joined_ms: r.u64()? };
        no_flags(&mut r)?;
        r.finish()?;
        Ok(g)
    }
}
