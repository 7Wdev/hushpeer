//! The state that a newcomer gets (docs/spec/M5b-layouts.md §5.2): the bytes of a group's object of
//! kind 2, and of the objects of kind 7 that go on where it ends. The newcomer works the state out from
//! the log by itself and compares; that is `hp-group`'s.
//!
//! *`Debug` prints numbers alone.*

use core::fmt;

use zeroize::Zeroizing;

use crate::beacon::ObjectRef;
use crate::codec::Reader;
use crate::consts::{ACCOUNT_ID_LEN, DEVICE_ID_LEN, MANIFEST_MAX_DEVICES, OBJECT_REF_LEN};
use crate::error::{ErrorKind, Field, Result, WireError};
use crate::group::{flag, key, object_kind, oor, Located, GROUP_OBJECT_BYTES_MAX, LOCATED_MAX, NOTICE_ANCHORS_MAX};
use crate::group_op::ascending;
use crate::group_records::{get_opt, put_opt};
use crate::identity::SecretKey32;

/// `ver` of the state.
pub const WELCOME_STATE_VERSION: u8 = 0x01;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum Role {
    Member = 1,
    Admin = 2,
    Owner = 3,
}

impl Role {
    fn get(r: &mut Reader<'_>) -> Result<Self> {
        let at = r.offset();
        match r.u8()? {
            1 => Ok(Self::Member),
            2 => Ok(Self::Admin),
            3 => Ok(Self::Owner),
            _ => Err(oor(Field::GroupValue, at)),
        }
    }
}

/// A member as the state has them.
pub struct Person {
    pub account: [u8; ACCOUNT_ID_LEN],
    pub role: Role,
    pub muted: bool,
    pub manifest_version: u64,
    pub manifest_hash: [u8; 32],
    /// The account's manifest object, with two anchors at most. Whoever hasn't written a `Devices` yet
    /// may have none: an `Add` doesn't name it.
    pub manifest: Option<Located>,
    /// `(device_id, op_key_hash)`, up to 8, ascending, none twice.
    pub devices: Vec<([u8; DEVICE_ID_LEN], [u8; 32])>,
}

impl fmt::Debug for Person {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Person({:?}, {} devices)", self.role, self.devices.len())
    }
}

/// The longest `Person`.
const PERSON_MAX: usize = ACCOUNT_ID_LEN + 1 + 1 + 8 + 32 + 1 + LOCATED_MAX + 1 + MANIFEST_MAX_DEVICES as usize * (DEVICE_ID_LEN + 32);

/// The shortest: without a manifest and without devices.
const PERSON_MIN: usize = ACCOUNT_ID_LEN + 1 + 1 + 8 + 32 + 1 + 1;

impl Person {
    fn put(&self, v: &mut Vec<u8>) -> Result<()> {
        v.extend_from_slice(&self.account);
        v.extend_from_slice(&[self.role as u8, u8::from(self.muted)]);
        v.extend_from_slice(&self.manifest_version.to_be_bytes());
        v.extend_from_slice(&self.manifest_hash);
        v.push(u8::from(self.manifest.is_some()));
        self.manifest.as_ref().map_or(Ok(()), |m| m.put(v, NOTICE_ANCHORS_MAX))?;
        if self.devices.len() > usize::from(MANIFEST_MAX_DEVICES) {
            return Err(oor(Field::DeviceCount, v.len()));
        }
        ascending(self.devices.iter().map(|(d, _)| d), Field::Device, v.len() + 1, DEVICE_ID_LEN + 32)?;
        v.push(self.devices.len() as u8);
        for (d, k) in &self.devices {
            v.extend_from_slice(d);
            v.extend_from_slice(k);
        }
        Ok(())
    }

    fn get(r: &mut Reader<'_>) -> Result<Self> {
        let (account, role, muted) = (*r.array()?, Role::get(r)?, flag(r)?);
        let (manifest_version, manifest_hash) = (r.u64()?, *r.array()?);
        let manifest = if flag(r)? { Some(Located::get(r, NOTICE_ANCHORS_MAX)?) } else { None };
        let at = r.offset();
        let n = r.u8()?;
        if n > MANIFEST_MAX_DEVICES {
            return Err(oor(Field::DeviceCount, at));
        }
        let mut devices = Vec::with_capacity(usize::from(n));
        for _ in 0..n {
            devices.push((*r.array()?, *r.array()?));
        }
        ascending(devices.iter().map(|(d, _)| d), Field::Device, at + 1, DEVICE_ID_LEN + 32)?;
        Ok(Self { account, role, muted, manifest_version, manifest_hash, manifest, devices })
    }
}

/// `people (2) ‖ person × people`, ascending.
fn put_people(v: &mut Vec<u8>, l: &[Person]) -> Result<()> {
    let n = u16::try_from(l.len()).map_err(|_| oor(Field::GroupLen, v.len()))?;
    sorted(l, v.len())?;
    v.extend_from_slice(&n.to_be_bytes());
    l.iter().try_for_each(|p| p.put(v))
}

fn get_people(r: &mut Reader<'_>) -> Result<Vec<Person>> {
    let at = r.offset();
    let n = usize::from(r.u16()?);
    // no more memory than the input can fill
    let mut l = Vec::with_capacity(n.min(r.remaining() / PERSON_MIN));
    for _ in 0..n {
        l.push(Person::get(r)?);
    }
    sorted(&l, at)?;
    Ok(l)
}

/// The offset is the list's: a person has no fixed length.
fn sorted(l: &[Person], at: usize) -> Result<()> {
    ascending(l.iter().map(|p| &p.account), Field::GroupAccount, at, 0)
}

/// The bytes of an object of kind 7: more people of a state. Wiped on drop: an `ObjectRef` has a key.
pub fn encode_people(l: &[Person]) -> Result<Zeroizing<Vec<u8>>> {
    let mut v = sized(2 + l.len().saturating_mul(PERSON_MAX));
    put_people(&mut v, l)?;
    fits(&v)?;
    Ok(v)
}

pub fn decode_people(input: &[u8]) -> Result<Vec<Person>> {
    fits(input)?;
    let mut r = Reader::new(input);
    let l = get_people(&mut r)?;
    r.finish()?;
    Ok(l)
}

/// As large as it can get at once, so that no growth leaves a key behind.
fn sized(most: usize) -> Zeroizing<Vec<u8>> {
    Zeroizing::new(Vec::with_capacity(most))
}

fn fits(b: &[u8]) -> Result<()> {
    if b.len() > GROUP_OBJECT_BYTES_MAX {
        return Err(oor(Field::GroupLen, GROUP_OBJECT_BYTES_MAX));
    }
    Ok(())
}

/// What an object that the state names holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum RefKind {
    Log = object_kind::LOG,
    Proofs = object_kind::PROOFS,
    People = object_kind::PEOPLE,
}

/// The bytes of an object of kind 2.
pub struct WelcomeState {
    pub group_secret: SecretKey32,
    pub group_secret_before: Option<SecretKey32>,
    pub door_key: SecretKey32,
    pub door_key_before: Option<SecretKey32>,
    /// `hp_crypto::group::join_key` makes the newcomer's join key of it. Only the adder knows it, so a
    /// new welcome by somebody else has none.
    pub join_seed: Option<SecretKey32>,
    /// The two tags of the state as the writer has it (§4.4).
    pub log: [u8; 8],
    pub state: [u8; 8],
    /// The first `Accept` that came of each reign but the first one.
    pub accepts: Vec<[u8; 32]>,
    /// The log and what else didn't fit, in the order in which it goes on.
    pub refs: Vec<(RefKind, ObjectRef)>,
    /// By ascending account; those in objects of kind 7 come on top.
    pub people: Vec<Person>,
}

impl fmt::Debug for WelcomeState {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "WelcomeState({} reigns, {} refs, {} people)", 1 + self.accepts.len(), self.refs.len(), self.people.len())
    }
}

impl WelcomeState {
    pub fn encode(&self) -> Result<Zeroizing<Vec<u8>>> {
        let most = 1 + 5 * 32 + 8 + 8 + 2 + 32 * self.accepts.len() + 1 + (1 + OBJECT_REF_LEN) * self.refs.len() + 2 + PERSON_MAX * self.people.len();
        let mut v = sized(most);
        v.push(WELCOME_STATE_VERSION);
        v.extend_from_slice(self.group_secret.expose_secret());
        put_opt(&mut v, &self.group_secret_before)?;
        v.extend_from_slice(self.door_key.expose_secret());
        put_opt(&mut v, &self.door_key_before)?;
        put_opt(&mut v, &self.join_seed)?;
        v.extend_from_slice(&self.log);
        v.extend_from_slice(&self.state);
        let reigns = u16::try_from(1 + self.accepts.len()).map_err(|_| oor(Field::GroupLen, REIGNS_AT))?;
        v.extend_from_slice(&reigns.to_be_bytes());
        for a in &self.accepts {
            v.extend_from_slice(a);
        }
        let refs = u8::try_from(self.refs.len()).map_err(|_| oor(Field::GroupLen, v.len()))?;
        v.push(refs);
        for (what, o) in &self.refs {
            v.push(*what as u8);
            let at = v.len();
            o.put(&mut v, at)?;
        }
        put_people(&mut v, &self.people)?;
        fits(&v)?;
        Ok(v)
    }

    pub fn decode(input: &[u8]) -> Result<Self> {
        fits(input)?;
        let mut r = Reader::new(input);
        if r.u8()? != WELCOME_STATE_VERSION {
            return Err(WireError::new(ErrorKind::UnknownVersion, 0));
        }
        let (group_secret, group_secret_before) = (key(&mut r)?, get_opt(&mut r)?);
        let (door_key, door_key_before) = (key(&mut r)?, get_opt(&mut r)?);
        let join_seed = get_opt(&mut r)?;
        let (log, state) = (*r.array()?, *r.array()?);
        // the first reign counts, and has no `Accept`
        let accepts = usize::from(r.u16()?).checked_sub(1).ok_or(oor(Field::GroupLen, REIGNS_AT))?;
        let accepts = r.bytes(32 * accepts)?.as_chunks().0.to_vec();
        let mut refs = Vec::new();
        for _ in 0..r.u8()? {
            let at = r.offset();
            let what = match r.u8()? {
                object_kind::LOG => RefKind::Log,
                object_kind::PROOFS => RefKind::Proofs,
                object_kind::PEOPLE => RefKind::People,
                _ => return Err(oor(Field::Kind, at)),
            };
            refs.push((what, ObjectRef::get(&mut r)?));
        }
        let people = get_people(&mut r)?;
        r.finish()?;
        Ok(Self { group_secret, group_secret_before, door_key, door_key_before, join_seed, log, state, accepts, refs, people })
    }
}

/// Offset of the number of reigns.
const REIGNS_AT: usize = 1 + 5 * 32 + 8 + 8;
