//! A group's operations (docs/spec/M5b-layouts.md §4): the log's bytes. What an operation may do and
//! whose key it has is `hp-group`'s; here is what the bytes alone show.
//!
//! *`Debug` prints numbers alone: no id, hash or name.*

use core::fmt;

use zeroize::Zeroizing;

use crate::codec::Reader;
use crate::consts::{
    ACCOUNT_ID_LEN, DEVICE_ID_LEN, GROUP_ADD_MAX, GROUP_CUT_ALL_MAX, GROUP_CUT_MAX, GROUP_DESC_MAX, GROUP_NAME_MAX, GROUP_OP_MAX, GROUP_OP_PARENTS_MAX, HYBRID_PUBLIC_KEY_LEN,
    HYBRID_SIGNATURE_LEN, MANIFEST_MAX_DEVICES, MANIFEST_MAX_REVOKED, OBJECT_FMT_V1, SUITE_V2,
};
use crate::error::{ErrorKind, Field, Result, WireError};
use crate::group::{flag, oor, Located, GROUP_OBJECT_BYTES_MAX};

/// Kinds of operations (§4.2).
pub mod op_kind {
    pub const CREATE: u8 = 1;
    pub const ADD: u8 = 2;
    pub const REMOVE: u8 = 3;
    pub const LEAVE: u8 = 4;
    pub const SET_ROLE: u8 = 5;
    pub const MUTE: u8 = 6;
    pub const UNMUTE: u8 = 7;
    pub const SET_POLICY: u8 = 8;
    pub const SET_PROFILE: u8 = 9;
    pub const SET_TIMER: u8 = 10;
    pub const TRANSFER_OWNER: u8 = 11;
    pub const ACCEPT: u8 = 12;
    pub const DEVICES: u8 = 13;
    pub const ROTATE_SECRET: u8 = 14;
    pub const CREATE_LINK: u8 = 15;
    pub const REVOKE_LINK: u8 = 16;
    pub const OPEN_DOOR: u8 = 17;
}

/// Who may write, or add.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Who {
    All = 1,
    OwnerAndAdmins = 2,
}

impl Who {
    fn get(b: u8, at: usize) -> Result<Self> {
        match b {
            1 => Ok(Self::All),
            2 => Ok(Self::OwnerAndAdmins),
            _ => Err(oor(Field::GroupValue, at)),
        }
    }
}

/// A group's name or description. `Debug` prints its length alone.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct GroupText(pub String);

impl fmt::Debug for GroupText {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "GroupText({} B)", self.0.len())
    }
}

fn get_text(r: &mut Reader<'_>, len: usize) -> Result<GroupText> {
    let at = r.offset();
    String::from_utf8(r.bytes(len)?.to_vec()).map(GroupText).map_err(|_| oor(Field::Name, at))
}

/// `len (1, 1..=64) ‖ UTF-8`.
fn put_name(v: &mut Vec<u8>, t: &GroupText) -> Result<()> {
    if t.0.is_empty() || t.0.len() > GROUP_NAME_MAX {
        return Err(oor(Field::Name, v.len()));
    }
    v.push(t.0.len() as u8);
    v.extend_from_slice(t.0.as_bytes());
    Ok(())
}

fn get_name(r: &mut Reader<'_>) -> Result<GroupText> {
    let at = r.offset();
    let n = usize::from(r.u8()?);
    if n == 0 || n > GROUP_NAME_MAX {
        return Err(oor(Field::Name, at));
    }
    get_text(r, n)
}

/// `len (2, 0..=512) ‖ UTF-8`.
fn put_description(v: &mut Vec<u8>, t: &GroupText) -> Result<()> {
    if t.0.len() > GROUP_DESC_MAX {
        return Err(oor(Field::Name, v.len()));
    }
    v.extend_from_slice(&(t.0.len() as u16).to_be_bytes());
    v.extend_from_slice(t.0.as_bytes());
    Ok(())
}

fn get_description(r: &mut Reader<'_>) -> Result<GroupText> {
    let at = r.offset();
    let n = usize::from(r.u16()?);
    if n > GROUP_DESC_MAX {
        return Err(oor(Field::Name, at));
    }
    get_text(r, n)
}

/// `has_picture (1) [‖ ObjectRef ‖ anchors]`.
fn put_picture(v: &mut Vec<u8>, p: &Option<Located>) -> Result<()> {
    v.push(u8::from(p.is_some()));
    p.as_ref().map_or(Ok(()), |p| p.put(v, usize::MAX))
}

fn get_picture(r: &mut Reader<'_>) -> Result<Option<Located>> {
    if flag(r)? { Located::get(r, usize::MAX).map(Some) } else { Ok(None) }
}

/// Disappearing messages, in seconds: 0 is off, else M1b §9.2's range for content `0x08`.
fn timer(s: u32, at: usize) -> Result<u32> {
    if s != 0 && !(3_600..=2_419_200).contains(&s) {
        return Err(oor(Field::Expiry, at));
    }
    Ok(s)
}

/// The highest `seq` seen of some devices, each named by `cut_id` = `DERIVE(GROUP_CUT, salt ‖
/// account_id ‖ device_id, 8)`.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct Cutoffs {
    /// Drawn for this operation alone.
    pub salt: [u8; 8],
    /// `(cut_id, seq)`, by ascending `cut_id`, none twice.
    pub list: Vec<([u8; 8], u64)>,
}

impl fmt::Debug for Cutoffs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Cutoffs({})", self.list.len())
    }
}

impl Cutoffs {
    fn check(&self, most: usize, at: usize) -> Result<()> {
        if self.list.len() > most {
            return Err(oor(Field::GroupCut, at));
        }
        for (i, w) in self.list.windows(2).enumerate() {
            if let [(a, _), (b, _)] = w
                && a >= b
            {
                let k = if a == b { ErrorKind::Duplicate(Field::GroupCut) } else { ErrorKind::NotSorted(Field::GroupCut) };
                return Err(WireError::new(k, at + 16 * (i + 1)));
            }
        }
        Ok(())
    }

    /// The highest `seq` that this names for a device. One that isn't named has 0 (spec §6.5).
    pub fn get(&self, cut_id: &[u8; 8]) -> u64 {
        self.list.binary_search_by(|(c, _)| c.cmp(cut_id)).ok().and_then(|i| self.list.get(i)).map_or(0, |(_, s)| *s)
    }

    /// `salt (8) ‖ count (1 or 2) ‖ entries`.
    fn put(&self, v: &mut Vec<u8>, most: usize, wide: bool) -> Result<()> {
        self.check(most, v.len())?;
        v.extend_from_slice(&self.salt);
        let n = self.list.len() as u16;
        if wide { v.extend_from_slice(&n.to_be_bytes()) } else { v.push(n as u8) }
        for (c, s) in &self.list {
            v.extend_from_slice(c);
            v.extend_from_slice(&s.to_be_bytes());
        }
        Ok(())
    }

    fn read(r: &mut Reader<'_>, most: usize, wide: bool) -> Result<Self> {
        let salt = *r.array()?;
        let at = r.offset();
        let n = if wide { usize::from(r.u16()?) } else { usize::from(r.u8()?) };
        if n > most {
            return Err(oor(Field::GroupCut, at));
        }
        // no more memory than the input can fill
        if r.remaining() < 16 * n {
            return Err(WireError::new(ErrorKind::Truncated, r.offset() + r.remaining()));
        }
        let at = r.offset();
        let mut list = Vec::with_capacity(n);
        for _ in 0..n {
            list.push((*r.array()?, r.u64()?));
        }
        let c = Self { salt, list };
        c.check(most, at)?;
        Ok(c)
    }
}

/// Whom an `Add` lets in.
#[derive(Clone, PartialEq, Eq)]
pub struct Added {
    pub account: [u8; ACCOUNT_ID_LEN],
    pub manifest_version: u64,
    pub manifest_hash: [u8; 32],
    /// The hash of the pair that the adder made for this account (§4.3).
    pub join_key_hash: [u8; 32],
}

impl fmt::Debug for Added {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Added(..)")
    }
}

/// By which link, and by which copy of it, somebody came (spec §9.1).
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct ByLink {
    pub link_id: [u8; 8],
    pub came_by: [u8; 4],
}

impl fmt::Debug for ByLink {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ByLink(..)")
    }
}

/// The keys for operations of some devices: `(device_id, op_key_hash)`, up to 8, ascending, none twice.
pub type DeviceKeys = Vec<([u8; DEVICE_ID_LEN], [u8; 32])>;

/// What somebody becomes by a `SetRole`. The keys are those that the giver has heard from the target's
/// devices, and take the place of every list before (§4.3).
pub enum NewRole {
    /// `keys` may be empty: then the lists before stay. The cut-offs are those of the target's devices.
    Member { keys: DeviceKeys, cutoffs: Cutoffs },
    /// `keys` names one device at least.
    Admin { keys: DeviceKeys },
}

const ROLE_MEMBER: u8 = 1;
const ROLE_ADMIN: u8 = 2;

/// What an operation does.
pub enum OpBody {
    /// The group's first operation; its hash is the `group_id`.
    Create { nonce: [u8; 16], who_may_write: Who, who_may_add: Who, timer_s: u32, name: GroupText, description: GroupText, picture: Option<Located> },
    /// 1 to `GROUP_ADD_MAX` accounts, ascending; one alone if it came by a link.
    Add { people: Vec<Added>, by_link: Option<ByLink> },
    /// `keeps_coming`: "this one keeps coming back" (spec §9.2). `had_left`: they had left by
    /// themselves, and the owner's app wrote this (spec §6.4).
    Remove { account: [u8; ACCOUNT_ID_LEN], keeps_coming: bool, had_left: bool, cutoffs: Cutoffs },
    /// The cut-offs are those of the author's own devices.
    Leave { cutoffs: Cutoffs },
    SetRole { account: [u8; ACCOUNT_ID_LEN], to: NewRole },
    /// `until_ms` 0 is without end. It's for the apps alone.
    Mute { account: [u8; ACCOUNT_ID_LEN], until_ms: u64, cutoffs: Cutoffs },
    /// Each device is heard again above its counter.
    Unmute { account: [u8; ACCOUNT_ID_LEN], cutoffs: Cutoffs },
    /// At least one of the two. With `who_may_write` come cut-offs: up to where each device is heard if
    /// the group becomes read-only, and above which counter again if it opens. Without it there are none, and the
    /// salt is 0.
    SetPolicy { who_may_write: Option<Who>, who_may_add: Option<Who>, cutoffs: Cutoffs },
    /// At least one of the three. A picture of `Some(None)` takes it away.
    SetProfile { name: Option<GroupText>, description: Option<GroupText>, picture: Option<Option<Located>> },
    SetTimer { timer_s: u32 },
    /// An offer of the group to `to`, whose devices `keys` names, one at least. `good_until_ms` is for
    /// the app of the one who is asked. To the author themself it's a withdrawal (spec §6.6).
    TransferOwner { to: [u8; ACCOUNT_ID_LEN], good_until_ms: u64, keys: DeviceKeys },
    /// The offer that is taken.
    Accept { offer: [u8; 32] },
    Devices(Devices),
    /// The hashes of the new secret, and of the new door key if that changes, too.
    RotateSecret { secret_hash: [u8; 32], door_key_hash: Option<[u8; 32]> },
    /// A link by which others can join (spec §9.1). `approval`: an admin lets each one in. `max_uses` 0
    /// is without limit, `expiry_min` 0 without end, and else minutes from the operation's `at_ms`.
    /// `joins_per_hour` is 1 at least.
    CreateLink { link_id: [u8; 8], approval: bool, max_uses: u16, expiry_min: u32, joins_per_hour: u8 },
    RevokeLink { link_id: [u8; 8] },
    /// "Open now": the door of the link's public copies (spec §9.2).
    OpenDoor { link_id: [u8; 8] },
}

impl fmt::Debug for OpBody {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "OpBody(kind {})", self.kind())
    }
}

/// An account's devices and their keys for this group.
pub struct Devices {
    /// The operation is signed with the join key as well ([`Operation::join`]).
    pub with_join_key: bool,
    /// Of the manifest whose version is in the header.
    pub manifest_hash: [u8; 32],
    pub manifest: Located,
    /// One at least.
    pub devices: DeviceKeys,
    /// Up to 32, ascending, none of them in `devices`.
    pub revoked: Vec<[u8; DEVICE_ID_LEN]>,
}

impl fmt::Debug for Devices {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Devices({}, {} revoked)", self.devices.len(), self.revoked.len())
    }
}

const REMOVE_KEEPS_COMING: u8 = 1;
const REMOVE_HAD_LEFT: u8 = 2;
const POLICY_WRITE: u8 = 1;
const POLICY_ADD: u8 = 2;
const PROFILE_NAME: u8 = 1;
const PROFILE_DESCRIPTION: u8 = 2;
const PROFILE_PICTURE: u8 = 4;
const DEVICES_JOIN: u8 = 1;
const APPROVAL_REQUIRED: u8 = 1;
const APPROVAL_NONE: u8 = 2;

pub(crate) fn ascending<'a, const N: usize>(ids: impl Iterator<Item = &'a [u8; N]>, field: Field, at: usize, stride: usize) -> Result<()> {
    let mut prev: Option<&[u8; N]> = None;
    for (i, id) in ids.enumerate() {
        match prev {
            Some(p) if p == id => return Err(WireError::new(ErrorKind::Duplicate(field), at + i * stride)),
            Some(p) if p > id => return Err(WireError::new(ErrorKind::NotSorted(field), at + i * stride)),
            _ => prev = Some(id),
        }
    }
    Ok(())
}

/// `n (1) ‖ (device_id ‖ op_key_hash) × n`, at least `least`.
fn check_keys(l: &DeviceKeys, least: usize, at: usize) -> Result<()> {
    if l.len() < least || l.len() > usize::from(MANIFEST_MAX_DEVICES) {
        return Err(oor(Field::DeviceCount, at));
    }
    ascending(l.iter().map(|(d, _)| d), Field::Device, at + 1, DEVICE_ID_LEN + 32)
}

pub(crate) fn put_keys(v: &mut Vec<u8>, l: &DeviceKeys, least: usize) -> Result<()> {
    check_keys(l, least, v.len())?;
    v.push(l.len() as u8);
    for (d, k) in l {
        v.extend_from_slice(d);
        v.extend_from_slice(k);
    }
    Ok(())
}

pub(crate) fn get_keys(r: &mut Reader<'_>, least: usize) -> Result<DeviceKeys> {
    let at = r.offset();
    let n = r.u8()?;
    if n > MANIFEST_MAX_DEVICES {
        return Err(oor(Field::DeviceCount, at));
    }
    let mut l = Vec::with_capacity(usize::from(n));
    for _ in 0..n {
        l.push((*r.array()?, *r.array()?));
    }
    check_keys(&l, least, at)?;
    Ok(l)
}

impl Devices {
    /// What the list of keys doesn't show by itself; `at` is its offset.
    fn check(&self, at: usize) -> Result<()> {
        if self.revoked.len() > usize::from(MANIFEST_MAX_REVOKED) {
            return Err(oor(Field::RevokedCount, at));
        }
        let rev = at + 1 + 48 * self.devices.len() + 1;
        ascending(self.revoked.iter(), Field::Revoked, rev, DEVICE_ID_LEN)?;
        // as in a manifest (M0 §6.5): no all-zero id, and no device both there and gone
        if self.devices.first().is_some_and(|(d, _)| *d == [0; DEVICE_ID_LEN]) {
            return Err(oor(Field::Device, at + 1));
        }
        if self.revoked.first() == Some(&[0; DEVICE_ID_LEN]) {
            return Err(oor(Field::Revoked, rev));
        }
        match self.revoked.iter().position(|x| self.devices.iter().any(|(d, _)| d == x)) {
            Some(i) => Err(WireError::new(ErrorKind::Duplicate(Field::Revoked), rev + i * DEVICE_ID_LEN)),
            None => Ok(()),
        }
    }

    fn put(&self, v: &mut Vec<u8>) -> Result<()> {
        v.push(if self.with_join_key { DEVICES_JOIN } else { 0 });
        v.extend_from_slice(&self.manifest_hash);
        self.manifest.put(v, usize::MAX)?;
        self.check(v.len())?;
        put_keys(v, &self.devices, 1)?;
        v.push(self.revoked.len() as u8);
        for d in &self.revoked {
            v.extend_from_slice(d);
        }
        Ok(())
    }

    fn get(r: &mut Reader<'_>) -> Result<Self> {
        let flags = known(r, DEVICES_JOIN)?;
        let manifest_hash = *r.array()?;
        let manifest = Located::get(r, usize::MAX)?;
        let at = r.offset();
        let devices = get_keys(r, 1)?;
        let m_at = r.offset();
        let m = r.u8()?;
        if m > MANIFEST_MAX_REVOKED {
            return Err(oor(Field::RevokedCount, m_at));
        }
        let mut revoked = Vec::with_capacity(usize::from(m));
        for _ in 0..m {
            revoked.push(*r.array()?);
        }
        let d = Self { with_join_key: flags & DEVICES_JOIN != 0, manifest_hash, manifest, devices, revoked };
        d.check(at)?;
        Ok(d)
    }
}

/// Only an operation that says who may write has a list (§4.2, kind 8).
fn policy_list(who_may_write: Option<Who>, c: &Cutoffs, at: usize) -> Result<()> {
    if who_may_write.is_none() && *c != Cutoffs::default() {
        return Err(oor(Field::GroupCut, at));
    }
    Ok(())
}

/// A byte of flags of which only `named` may be set.
fn known(r: &mut Reader<'_>, named: u8) -> Result<u8> {
    let at = r.offset();
    let b = r.u8()?;
    if b & !named != 0 {
        return Err(WireError::new(ErrorKind::ReservedNonZero, at));
    }
    Ok(b)
}

impl OpBody {
    pub fn kind(&self) -> u8 {
        use op_kind::*;
        match self {
            Self::Create { .. } => CREATE,
            Self::Add { .. } => ADD,
            Self::Remove { .. } => REMOVE,
            Self::Leave { .. } => LEAVE,
            Self::SetRole { .. } => SET_ROLE,
            Self::Mute { .. } => MUTE,
            Self::Unmute { .. } => UNMUTE,
            Self::SetPolicy { .. } => SET_POLICY,
            Self::SetProfile { .. } => SET_PROFILE,
            Self::SetTimer { .. } => SET_TIMER,
            Self::TransferOwner { .. } => TRANSFER_OWNER,
            Self::Accept { .. } => ACCEPT,
            Self::Devices(_) => DEVICES,
            Self::RotateSecret { .. } => ROTATE_SECRET,
            Self::CreateLink { .. } => CREATE_LINK,
            Self::RevokeLink { .. } => REVOKE_LINK,
            Self::OpenDoor { .. } => OPEN_DOOR,
        }
    }

    /// Whether this names its author where it has to be about others.
    fn about_oneself(&self, author: &[u8; ACCOUNT_ID_LEN]) -> bool {
        match self {
            Self::Add { people, .. } => people.iter().any(|p| p.account == *author),
            Self::Remove { account, .. } | Self::SetRole { account, .. } | Self::Mute { account, .. } | Self::Unmute { account, .. } => account == author,
            _ => false,
        }
    }

    fn put(&self, v: &mut Vec<u8>) -> Result<()> {
        match self {
            Self::Create { nonce, who_may_write, who_may_add, timer_s, name, description, picture } => {
                v.extend_from_slice(nonce);
                v.extend_from_slice(&[*who_may_write as u8, *who_may_add as u8]);
                v.extend_from_slice(&timer(*timer_s, v.len())?.to_be_bytes());
                put_name(v, name)?;
                put_description(v, description)?;
                put_picture(v, picture)?;
            }
            Self::Add { people, by_link } => {
                if people.is_empty() || people.len() > if by_link.is_some() { 1 } else { GROUP_ADD_MAX } {
                    return Err(oor(Field::GroupAccount, v.len()));
                }
                ascending(people.iter().map(|p| &p.account), Field::GroupAccount, v.len() + 1, ADDED_LEN)?;
                v.push(people.len() as u8);
                for p in people {
                    v.extend_from_slice(&p.account);
                    v.extend_from_slice(&p.manifest_version.to_be_bytes());
                    v.extend_from_slice(&p.manifest_hash);
                    v.extend_from_slice(&p.join_key_hash);
                }
                v.push(u8::from(by_link.is_some()));
                if let Some(l) = by_link {
                    v.extend_from_slice(&l.link_id);
                    v.extend_from_slice(&l.came_by);
                }
            }
            Self::Remove { account, keeps_coming, had_left, cutoffs } => {
                v.extend_from_slice(account);
                v.push(if *keeps_coming { REMOVE_KEEPS_COMING } else { 0 } | if *had_left { REMOVE_HAD_LEFT } else { 0 });
                cutoffs.put(v, GROUP_CUT_MAX, false)?;
            }
            Self::Leave { cutoffs } => cutoffs.put(v, GROUP_CUT_MAX, false)?,
            Self::SetRole { account, to } => {
                v.extend_from_slice(account);
                match to {
                    NewRole::Member { keys, cutoffs } => {
                        v.push(ROLE_MEMBER);
                        put_keys(v, keys, 0)?;
                        cutoffs.put(v, GROUP_CUT_MAX, false)?;
                    }
                    NewRole::Admin { keys } => {
                        v.push(ROLE_ADMIN);
                        put_keys(v, keys, 1)?;
                    }
                }
            }
            Self::Mute { account, until_ms, cutoffs } => {
                v.extend_from_slice(account);
                v.extend_from_slice(&until_ms.to_be_bytes());
                cutoffs.put(v, GROUP_CUT_MAX, false)?;
            }
            Self::Unmute { account, cutoffs } => {
                v.extend_from_slice(account);
                cutoffs.put(v, GROUP_CUT_MAX, false)?;
            }
            Self::SetPolicy { who_may_write, who_may_add, cutoffs } => {
                let fields = if who_may_write.is_some() { POLICY_WRITE } else { 0 } | if who_may_add.is_some() { POLICY_ADD } else { 0 };
                if fields == 0 {
                    return Err(oor(Field::GroupValue, v.len()));
                }
                policy_list(*who_may_write, cutoffs, v.len() + 3)?;
                v.extend_from_slice(&[fields, who_may_write.map_or(0, |w| w as u8), who_may_add.map_or(0, |w| w as u8)]);
                cutoffs.put(v, GROUP_CUT_ALL_MAX, true)?;
            }
            Self::SetProfile { name, description, picture } => {
                let fields =
                    if name.is_some() { PROFILE_NAME } else { 0 } | if description.is_some() { PROFILE_DESCRIPTION } else { 0 } | if picture.is_some() { PROFILE_PICTURE } else { 0 };
                if fields == 0 {
                    return Err(oor(Field::GroupValue, v.len()));
                }
                v.push(fields);
                name.as_ref().map_or(Ok(()), |n| put_name(v, n))?;
                description.as_ref().map_or(Ok(()), |d| put_description(v, d))?;
                picture.as_ref().map_or(Ok(()), |p| put_picture(v, p))?;
            }
            Self::SetTimer { timer_s } => v.extend_from_slice(&timer(*timer_s, v.len())?.to_be_bytes()),
            Self::TransferOwner { to, good_until_ms, keys } => {
                v.extend_from_slice(to);
                v.extend_from_slice(&good_until_ms.to_be_bytes());
                put_keys(v, keys, 1)?;
            }
            Self::Accept { offer } => v.extend_from_slice(offer),
            Self::Devices(d) => d.put(v)?,
            Self::RotateSecret { secret_hash, door_key_hash } => {
                if door_key_hash == &Some([0; 32]) {
                    return Err(oor(Field::GroupValue, v.len() + 32));
                }
                v.extend_from_slice(secret_hash);
                v.extend_from_slice(&door_key_hash.unwrap_or_default());
            }
            Self::CreateLink { link_id, approval, max_uses, expiry_min, joins_per_hour } => {
                if *joins_per_hour == 0 {
                    return Err(oor(Field::GroupValue, v.len() + 15));
                }
                v.extend_from_slice(link_id);
                v.push(if *approval { APPROVAL_REQUIRED } else { APPROVAL_NONE });
                v.extend_from_slice(&max_uses.to_be_bytes());
                v.extend_from_slice(&expiry_min.to_be_bytes());
                v.push(*joins_per_hour);
            }
            Self::RevokeLink { link_id } | Self::OpenDoor { link_id } => v.extend_from_slice(link_id),
        }
        Ok(())
    }

    fn get(kind: u8, at: usize, r: &mut Reader<'_>) -> Result<Self> {
        use op_kind::*;
        Ok(match kind {
            CREATE => {
                let nonce = *r.array()?;
                let at = r.offset();
                let (who_may_write, who_may_add) = (Who::get(r.u8()?, at)?, Who::get(r.u8()?, at + 1)?);
                let timer_s = timer(r.u32()?, at + 2)?;
                Self::Create { nonce, who_may_write, who_may_add, timer_s, name: get_name(r)?, description: get_description(r)?, picture: get_picture(r)? }
            }
            ADD => {
                let at = r.offset();
                let n = usize::from(r.u8()?);
                if n == 0 || n > GROUP_ADD_MAX {
                    return Err(oor(Field::GroupAccount, at));
                }
                let mut people = Vec::with_capacity(n);
                for _ in 0..n {
                    people.push(Added { account: *r.array()?, manifest_version: r.u64()?, manifest_hash: *r.array()?, join_key_hash: *r.array()? });
                }
                ascending(people.iter().map(|p| &p.account), Field::GroupAccount, at + 1, ADDED_LEN)?;
                let by_link = if flag(r)? { Some(ByLink { link_id: *r.array()?, came_by: *r.array()? }) } else { None };
                if by_link.is_some() && n != 1 {
                    return Err(oor(Field::GroupAccount, at));
                }
                Self::Add { people, by_link }
            }
            REMOVE => {
                let account = *r.array()?;
                let flags = known(r, REMOVE_KEEPS_COMING | REMOVE_HAD_LEFT)?;
                Self::Remove { account, keeps_coming: flags & REMOVE_KEEPS_COMING != 0, had_left: flags & REMOVE_HAD_LEFT != 0, cutoffs: Cutoffs::read(r, GROUP_CUT_MAX, false)? }
            }
            SET_ROLE => {
                let account = *r.array()?;
                let at = r.offset();
                let to = match r.u8()? {
                    ROLE_MEMBER => NewRole::Member { keys: get_keys(r, 0)?, cutoffs: Cutoffs::read(r, GROUP_CUT_MAX, false)? },
                    ROLE_ADMIN => NewRole::Admin { keys: get_keys(r, 1)? },
                    _ => return Err(oor(Field::GroupValue, at)),
                };
                Self::SetRole { account, to }
            }
            LEAVE => Self::Leave { cutoffs: Cutoffs::read(r, GROUP_CUT_MAX, false)? },
            MUTE => Self::Mute { account: *r.array()?, until_ms: r.u64()?, cutoffs: Cutoffs::read(r, GROUP_CUT_MAX, false)? },
            UNMUTE => Self::Unmute { account: *r.array()?, cutoffs: Cutoffs::read(r, GROUP_CUT_MAX, false)? },
            SET_POLICY => {
                let at = r.offset();
                let fields = known(r, POLICY_WRITE | POLICY_ADD)?;
                if fields == 0 {
                    return Err(oor(Field::GroupValue, at));
                }
                let mut who = |bit: u8| {
                    let at = r.offset();
                    match (fields & bit != 0, r.u8()?) {
                        (false, 0) => Ok(None),
                        (false, _) => Err(oor(Field::GroupValue, at)),
                        (true, b) => Who::get(b, at).map(Some),
                    }
                };
                let (who_may_write, who_may_add) = (who(POLICY_WRITE)?, who(POLICY_ADD)?);
                let at = r.offset();
                let cutoffs = Cutoffs::read(r, GROUP_CUT_ALL_MAX, true)?;
                policy_list(who_may_write, &cutoffs, at)?;
                Self::SetPolicy { who_may_write, who_may_add, cutoffs }
            }
            SET_PROFILE => {
                let at = r.offset();
                let fields = known(r, PROFILE_NAME | PROFILE_DESCRIPTION | PROFILE_PICTURE)?;
                if fields == 0 {
                    return Err(oor(Field::GroupValue, at));
                }
                Self::SetProfile {
                    name: if fields & PROFILE_NAME != 0 { Some(get_name(r)?) } else { None },
                    description: if fields & PROFILE_DESCRIPTION != 0 { Some(get_description(r)?) } else { None },
                    picture: if fields & PROFILE_PICTURE != 0 { Some(get_picture(r)?) } else { None },
                }
            }
            SET_TIMER => {
                let at = r.offset();
                Self::SetTimer { timer_s: timer(r.u32()?, at)? }
            }
            TRANSFER_OWNER => Self::TransferOwner { to: *r.array()?, good_until_ms: r.u64()?, keys: get_keys(r, 1)? },
            ACCEPT => Self::Accept { offer: *r.array()? },
            DEVICES => Self::Devices(Devices::get(r)?),
            ROTATE_SECRET => {
                let (secret_hash, door) = (*r.array()?, *r.array()?);
                Self::RotateSecret { secret_hash, door_key_hash: (door != [0; 32]).then_some(door) }
            }
            CREATE_LINK => {
                let link_id = *r.array()?;
                let at = r.offset();
                let approval = match r.u8()? {
                    APPROVAL_REQUIRED => true,
                    APPROVAL_NONE => false,
                    _ => return Err(oor(Field::GroupValue, at)),
                };
                let (max_uses, expiry_min, joins_per_hour) = (r.u16()?, r.u32()?, r.u8()?);
                if joins_per_hour == 0 {
                    return Err(oor(Field::GroupValue, at + 7));
                }
                Self::CreateLink { link_id, approval, max_uses, expiry_min, joins_per_hour }
            }
            REVOKE_LINK => Self::RevokeLink { link_id: *r.array()? },
            OPEN_DOOR => Self::OpenDoor { link_id: *r.array()? },
            _ => return Err(oor(Field::GroupOp, at)),
        })
    }
}

const ADDED_LEN: usize = ACCOUNT_ID_LEN + 8 + 32 + 32;

/// Everything of an operation before the key. Its hash covers this and the keys. A log without keys and
/// signatures is a list of these.
pub struct OpCore {
    /// Zero in `Create`, whose hash it is, and nowhere else.
    pub group_id: [u8; 32],
    /// The author.
    pub account: [u8; ACCOUNT_ID_LEN],
    pub device: [u8; DEVICE_ID_LEN],
    /// Of the author's manifest.
    pub manifest_version: u64,
    /// The author's clock.
    pub at_ms: u64,
    /// `op_hash`es, ascending, none twice: 1 to 8, and none in `Create`.
    pub parents: Vec<[u8; 32]>,
    pub body: OpBody,
}

impl fmt::Debug for OpCore {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "OpCore({:?}, {} parents)", self.body, self.parents.len())
    }
}

/// Fields before the body, without parents.
const CORE_HEAD_LEN: usize = 1 + 1 + 32 + ACCOUNT_ID_LEN + DEVICE_ID_LEN + 8 + 8 + 1 + 1 + 2;
/// Offset of `manifest_version`.
const VERSION_AT: usize = 1 + 1 + 32 + ACCOUNT_ID_LEN + DEVICE_ID_LEN;
/// Offset of the number of parents.
const PARENTS_AT: usize = VERSION_AT + 8 + 8;
/// The longest [`OpCore`].
pub const OP_CORE_MAX: usize = GROUP_OP_MAX - HYBRID_PUBLIC_KEY_LEN - HYBRID_SIGNATURE_LEN;

impl OpCore {
    fn check(&self) -> Result<()> {
        let create = matches!(self.body, OpBody::Create { .. });
        if create != (self.group_id == [0; 32]) {
            return Err(oor(Field::GroupId, 2));
        }
        if create != self.parents.is_empty() || self.parents.len() > GROUP_OP_PARENTS_MAX {
            return Err(oor(Field::GroupParent, PARENTS_AT));
        }
        ascending(self.parents.iter(), Field::GroupParent, PARENTS_AT + 1, 32)?;
        if self.body.about_oneself(&self.account) {
            return Err(oor(Field::GroupSelf, CORE_HEAD_LEN + 32 * self.parents.len()));
        }
        // the manifest that a `Devices` tells of is the header's
        if matches!(self.body, OpBody::Devices(_)) && self.manifest_version == 0 {
            return Err(oor(Field::Version, VERSION_AT));
        }
        Ok(())
    }

    pub fn encode(&self) -> Result<Vec<u8>> {
        self.check()?;
        let mut v = Vec::with_capacity(512);
        v.extend_from_slice(&[SUITE_V2, OBJECT_FMT_V1]);
        v.extend_from_slice(&self.group_id);
        v.extend_from_slice(&self.account);
        v.extend_from_slice(&self.device);
        v.extend_from_slice(&self.manifest_version.to_be_bytes());
        v.extend_from_slice(&self.at_ms.to_be_bytes());
        v.push(self.parents.len() as u8);
        for p in &self.parents {
            v.extend_from_slice(p);
        }
        v.push(self.body.kind());
        let at = v.len();
        v.extend_from_slice(&[0; 2]);
        self.body.put(&mut v)?;
        let len = v.len() - at - 2;
        if v.len() > OP_CORE_MAX {
            return Err(oor(Field::GroupLen, at));
        }
        if let Some(l) = v.get_mut(at..at + 2) {
            l.copy_from_slice(&(len as u16).to_be_bytes());
        }
        Ok(v)
    }

    fn get(r: &mut Reader<'_>) -> Result<Self> {
        let start = r.offset();
        if r.u8()? != SUITE_V2 {
            return Err(WireError::new(ErrorKind::UnknownSuite, start));
        }
        if r.u8()? != OBJECT_FMT_V1 {
            return Err(WireError::new(ErrorKind::UnknownFormat, start + 1));
        }
        let (group_id, account, device, manifest_version, at_ms) = (*r.array()?, *r.array()?, *r.array()?, r.u64()?, r.u64()?);
        let at = r.offset();
        let n = usize::from(r.u8()?);
        if n > GROUP_OP_PARENTS_MAX {
            return Err(oor(Field::GroupParent, at));
        }
        let mut parents = Vec::with_capacity(n);
        for _ in 0..n {
            parents.push(*r.array()?);
        }
        let kind_at = r.offset();
        let kind = r.u8()?;
        let len_at = r.offset();
        let len = usize::from(r.u16()?);
        let body_at = r.offset();
        let mut b = Reader::new(r.bytes(len)?);
        let shift = |e: WireError| WireError::new(e.kind, e.offset + body_at);
        // an unknown kind is reported where it stands
        let body = OpBody::get(kind, 0, &mut b).map_err(|e| if e.kind == ErrorKind::OutOfRange(Field::GroupOp) { oor(Field::GroupOp, kind_at) } else { shift(e) })?;
        b.finish().map_err(shift)?;
        if r.offset() - start > OP_CORE_MAX {
            return Err(oor(Field::GroupLen, len_at));
        }
        let c = Self { group_id, account, device, manifest_version, at_ms, parents, body };
        c.check().map_err(|e| WireError::new(e.kind, e.offset + start))?;
        Ok(c)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        let mut r = Reader::new(input);
        let c = Self::get(&mut r)?;
        r.finish()?;
        Ok(c)
    }
}

/// A public key for operations and a signature with it (Ed25519 and ML-DSA-65, both).
#[derive(Clone, PartialEq, Eq)]
pub struct Signed {
    pub key: Box<[u8; HYBRID_PUBLIC_KEY_LEN]>,
    pub signature: Box<[u8; HYBRID_SIGNATURE_LEN]>,
}

impl fmt::Debug for Signed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Signed(..)")
    }
}

/// `key ‖ signature`.
pub const SIGNED_LEN: usize = HYBRID_PUBLIC_KEY_LEN + HYBRID_SIGNATURE_LEN;

impl Signed {
    fn put(&self, v: &mut Vec<u8>) {
        v.extend_from_slice(&self.key[..]);
        v.extend_from_slice(&self.signature[..]);
    }

    fn get(r: &mut Reader<'_>) -> Result<Self> {
        fn boxed<const N: usize>(r: &mut Reader<'_>) -> Result<Box<[u8; N]>> {
            let s = r.bytes(N)?;
            let mut b = Box::new([0u8; N]);
            b.copy_from_slice(s);
            Ok(b)
        }
        Ok(Self { key: boxed(r)?, signature: boxed(r)? })
    }
}

/// One operation (§4.1): [`OpCore`] ‖ key ‖ signature over `op_hash`, and in the first `Devices` of a
/// newcomer the same by the join key.
#[derive(Debug)]
pub struct Operation {
    pub core: OpCore,
    pub signed: Signed,
    /// Exactly with [`Devices::with_join_key`].
    pub join: Option<Signed>,
}

impl OpCore {
    fn wants_join(&self) -> bool {
        matches!(&self.body, OpBody::Devices(d) if d.with_join_key)
    }
}

impl Operation {
    pub fn encode(&self) -> Result<Vec<u8>> {
        let mut v = self.core.encode()?;
        if self.join.is_some() != self.core.wants_join() {
            return Err(oor(Field::Flags, v.len()));
        }
        self.signed.put(&mut v);
        if let Some(j) = &self.join {
            j.put(&mut v);
        }
        if v.len() > GROUP_OP_MAX {
            return Err(oor(Field::GroupLen, GROUP_OP_MAX));
        }
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        if input.len() > GROUP_OP_MAX {
            return Err(oor(Field::GroupLen, GROUP_OP_MAX));
        }
        let mut r = Reader::new(input);
        let core = OpCore::get(&mut r)?;
        let signed = Signed::get(&mut r)?;
        let join = if core.wants_join() { Some(Signed::get(&mut r)?) } else { None };
        r.finish()?;
        Ok(Self { core, signed, join })
    }
}

/// The bytes that `hp_crypto::group::op_hash` takes beside the hashes of the keys, from a whole
/// operation's.
pub fn before_key(op: &[u8]) -> Option<&[u8]> {
    let n = usize::from(*op.get(PARENTS_AT)?);
    let len_at = PARENTS_AT + 1 + 32 * n + 1;
    let len = usize::from(u16::from_be_bytes([*op.get(len_at)?, *op.get(len_at + 1)?]));
    op.get(..len_at + 2 + len)
}

/// An operation in a log without keys and signatures. The hashes of the keys say which operations
/// have an effect (§4.3), and the operation's own hash needs them; the keys themselves come later
/// ([`OpProof`]).
pub struct LogEntry {
    pub op_key_hash: [u8; 32],
    /// Exactly with [`Devices::with_join_key`].
    pub join_key_hash: Option<[u8; 32]>,
    pub core: OpCore,
}

impl fmt::Debug for LogEntry {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "LogEntry({:?})", self.core)
    }
}

/// The bytes of an object of kind 3: `(len (2) ‖ op_key_hash (32) ‖ OpCore [‖ join_key_hash (32)]) ×`,
/// `len` being everything after it, in the order in which the operations came to the one who writes it.
/// That order has parents first and says which `Devices` of an account was the first; whether it does
/// have parents first is `hp-group`'s to check.
pub fn encode_log(ops: &[LogEntry]) -> Result<Vec<u8>> {
    let mut v = Vec::new();
    for o in ops {
        if o.join_key_hash.is_some() != o.core.wants_join() {
            return Err(oor(Field::Flags, v.len()));
        }
        let b = o.core.encode()?;
        let len = 32 + b.len() + if o.join_key_hash.is_some() { 32 } else { 0 };
        v.extend_from_slice(&(len as u16).to_be_bytes());
        v.extend_from_slice(&o.op_key_hash);
        v.extend_from_slice(&b);
        if let Some(j) = &o.join_key_hash {
            v.extend_from_slice(j);
        }
    }
    if v.is_empty() || v.len() > GROUP_OBJECT_BYTES_MAX {
        return Err(oor(Field::GroupLen, 0));
    }
    Ok(v)
}

pub fn decode_log(input: &[u8]) -> Result<Vec<LogEntry>> {
    if input.is_empty() || input.len() > GROUP_OBJECT_BYTES_MAX {
        return Err(oor(Field::GroupLen, 0));
    }
    let mut r = Reader::new(input);
    let mut v = Vec::new();
    while r.remaining() > 0 {
        let len = usize::from(r.u16()?);
        let at = r.offset();
        let shift = |e: WireError| WireError::new(e.kind, e.offset + at);
        let mut one = Reader::new(r.bytes(len)?);
        let mut entry = || -> Result<LogEntry> {
            let op_key_hash = *one.array()?;
            let core = OpCore::get(&mut one)?;
            let join_key_hash = if core.wants_join() { Some(*one.array()?) } else { None };
            Ok(LogEntry { op_key_hash, join_key_hash, core })
        };
        v.push(entry().map_err(shift)?);
        one.finish().map_err(shift)?;
    }
    Ok(v)
}

/// What a log without signatures lacks of one operation.
#[derive(Clone, PartialEq, Eq)]
pub struct OpProof {
    pub op_hash: [u8; 32],
    pub signed: Signed,
    pub join: Option<Signed>,
}

impl fmt::Debug for OpProof {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "OpProof(join {})", self.join.is_some())
    }
}

/// The bytes of an object of kind 6: `count (1) ‖ (op_hash ‖ with_join (1) ‖ key ‖ signature [‖ join
/// key ‖ join signature]) × count`.
pub fn encode_proofs(l: &[OpProof]) -> Result<Zeroizing<Vec<u8>>> {
    let len = 1 + l.iter().map(|p| 32 + 1 + SIGNED_LEN * if p.join.is_some() { 2 } else { 1 }).sum::<usize>();
    if l.is_empty() || len > GROUP_OBJECT_BYTES_MAX {
        return Err(oor(Field::GroupLen, 0));
    }
    let mut v = Zeroizing::new(Vec::with_capacity(len));
    v.push(l.len() as u8);
    for p in l {
        v.extend_from_slice(&p.op_hash);
        v.push(u8::from(p.join.is_some()));
        p.signed.put(&mut v);
        if let Some(j) = &p.join {
            j.put(&mut v);
        }
    }
    Ok(v)
}

pub fn decode_proofs(input: &[u8]) -> Result<Vec<OpProof>> {
    let mut r = Reader::new(input);
    let n = usize::from(r.u8()?);
    if n == 0 || input.len() > GROUP_OBJECT_BYTES_MAX {
        return Err(oor(Field::GroupLen, 0));
    }
    let mut v = Vec::with_capacity(n.min(r.remaining() / SIGNED_LEN));
    for _ in 0..n {
        let op_hash = *r.array()?;
        let with_join = flag(&mut r)?;
        v.push(OpProof { op_hash, signed: Signed::get(&mut r)?, join: if with_join { Some(Signed::get(&mut r)?) } else { None } });
    }
    r.finish()?;
    Ok(v)
}
