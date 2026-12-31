//! Sessions with the members of a group (M5b spec §5.1 and §5.3; layouts §2.1, §2.2 and §3).
//!
//! A session with a member who isn't a contact is a *member session*. It is set up like every other,
//! with the same keys and rules. What makes it one is the account at its other end: in a group of this
//! device, and either no contact or blocked. It takes a group's parts and control objects, `Ack` and a
//! `Setup` without content, and nothing else.
//!
//! Members' devices are kept apart from the contacts' (`Device::known`), so that nothing written for
//! contacts reaches one of them by a list that has grown.
//!
//! What this doesn't do: which operations count, whether a counter is new, who is muted and what a
//! content type may do are `hp-group`'s; the store has none of it yet, so the driver sets it at each
//! start.

use std::collections::{BTreeMap, BTreeSet};

use hp_crypto::group::{ack_key, ack_secret, envelope_name, group_ref};
use hp_crypto::{ack_commit, ack_tag, hash, SecretBytes};
use hp_wire::consts::{GROUP_SETUPS_ACCOUNT_DAY, GROUP_SETUPS_DAY, GROUP_SETUP_WAIT};
use hp_wire::group::{group_ctype, GroupControl, GroupDm, GroupEnvelope, GroupPart, Hello, DTYPE_GROUP};
use hp_wire::session::{ContentObject, DeviceMessage, DmBody};
use hp_wire::SecretKey32;
use rand_core::CryptoRng;
use zeroize::Zeroizing;

use crate::device::{Device, Event, Known, Rec, To};
use crate::error::SessionError;
use crate::session::DAY_MS;

/// A group as this device's log has it.
pub struct GroupHere {
    pub group_id: [u8; 32],
    /// The accounts in it, this device's own too.
    pub members: BTreeSet<[u8; 32]>,
    /// Who was in it. What they wrote before may still come, and count (M5b spec §6.5), so their
    /// sessions stay for as long as the driver lists them here.
    pub former: BTreeSet<[u8; 32]>,
    pub hello: HelloSays,
}

/// What this device's `Hello` says in a group, but for the `ack_key`, which is another for each device.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct HelloSays {
    pub op_key_hash: [u8; 32],
    pub manifest_version: u64,
    /// Of the newest secret that this device has: others address it under that one (spec §3.1).
    pub secret_id: [u8; 4],
    /// "Please send me your chain."
    pub wants_chain: bool,
}

/// A control object that a member said. It may hold keys: never shown by `Debug`, and compared in
/// constant time (its length and type aren't secret).
pub struct GroupSaid(pub Box<GroupControl>);

impl PartialEq for GroupSaid {
    fn eq(&self, other: &Self) -> bool {
        use subtle::ConstantTimeEq;
        match (self.0.encode(), other.0.encode()) {
            (Ok(a), Ok(b)) => self.0.ctype() == other.0.ctype() && a.len() == b.len() && bool::from(a.as_slice().ct_eq(b.as_slice())),
            _ => false,
        }
    }
}

impl Eq for GroupSaid {}

impl core::fmt::Debug for GroupSaid {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        self.0.fmt(f)
    }
}

/// What a device keeps of its groups.
#[derive(Default)]
pub(crate) struct Groups {
    here: BTreeMap<[u8; 8], GroupHere>,
    /// Groups that this account has left or that are gone: what still comes for them is dropped.
    gone: BTreeSet<[u8; 8]>,
    /// The members' devices, from verified manifests and prekey records.
    devices: Vec<Known>,
    /// Of this device alone. From it comes the key by which each other device acknowledges a copy.
    ack_root: Option<SecretBytes<32>>,
    /// By session and group: the hash of the last `Hello` said there. In memory: after a start each one
    /// is said once more.
    told: BTreeMap<([u8; 16], [u8; 8]), [u8; 32]>,
}

impl Groups {
    /// Whether an account is, or was, in a group with this one.
    pub(crate) fn has(&self, account: &[u8; 32]) -> bool {
        self.here.values().any(|g| g.members.contains(account) || g.former.contains(account))
    }

    pub(crate) fn forget_device(&mut self, account: &[u8; 32], device: &[u8; 16]) {
        self.devices.retain(|k| !(&k.account == account && &k.device_id == device));
    }
}

impl Device {
    /// The groups of this account as the log has them now, in place of those before, and the groups that
    /// are gone. `ack_root`: 32 random bytes of this device, always the same ones. Two groups with one
    /// `group_ref` are refused, and nothing changes (layouts §1).
    ///
    /// Sessions with accounts that this one shares no group with any more end here, unless they are
    /// contacts who aren't blocked. The driver calls [`Self::retry_held_now`] afterwards: what waited
    /// for an operation can be taken now.
    pub fn set_groups(&mut self, here: Vec<GroupHere>, gone: BTreeSet<[u8; 8]>, ack_root: SecretBytes<32>) -> Result<(), SessionError> {
        let mut new = BTreeMap::new();
        for g in here {
            if new.insert(group_ref(&g.group_id), g).is_some() {
                return Err(SessionError::WrongConversation);
            }
        }
        let before: BTreeSet<[u8; 32]> = self.groups.here.values().flat_map(|g| g.members.iter().chain(&g.former)).copied().collect();
        self.groups.here = new;
        self.groups.gone = gone;
        self.groups.ack_root = Some(ack_root);
        for a in before {
            if !self.groups.has(&a) {
                self.end_member(&a);
            }
        }
        self.made_room();
        Ok(())
    }

    /// The devices of the groups' members who aren't contacts, or are blocked. An account that is in no
    /// group gets nothing by being in this list.
    pub fn set_member_devices(&mut self, devices: Vec<Known>) {
        self.groups.devices = devices.into_iter().filter(|k| k.account != self.account).collect();
        self.made_room();
    }

    /// The account and this one share no group any more.
    fn end_member(&mut self, account: &[u8; 32]) {
        self.groups.devices.retain(|k| &k.account != account);
        if *account == self.account || self.contact(account) && !self.blocked.contains(account) {
            return;
        }
        let gone: Vec<[u8; 16]> = self.sessions.iter().filter(|s| &s.peer_account == account).map(|s| s.id).collect();
        for id in &gone {
            self.remove_session(id);
        }
        self.numbers.retain(|(a, _), _| a != account);
        self.forget_held_setups(account);
        self.groups.told.retain(|(s, _), _| !gone.contains(s));
    }

    /// Whether anything but a group makes this account known here.
    fn contact(&self, account: &[u8; 32]) -> bool {
        self.known.iter().any(|k| &k.account == account) || self.no_manifest.contains(account) || self.unproven.contains_key(account)
    }

    /// Whether a session with this account is a member session.
    pub fn member_only(&self, account: &[u8; 32]) -> bool {
        *account != self.account && self.groups.has(account) && (self.blocked.contains(account) || !self.contact(account))
    }

    /// The keys of a contact's or own device, or of a member's.
    pub(crate) fn known_device(&self, account: &[u8; 32], device: &[u8; 16]) -> Option<&Known> {
        let of = |l: &&Known| &l.account == account && &l.device_id == device;
        self.known.iter().find(of).or_else(|| self.groups.devices.iter().find(of).filter(|_| self.groups.has(account)))
    }

    /// Whether a device message that session keys have opened is taken now. If it isn't, the session
    /// stays as it was, nothing acknowledges it, and whoever sent it still has it.
    /// - `NoRoom`: it comes before something else, and is given again like all that found no room (M1b
    ///   §6.3). That is a group's part before the operation that lets its sender in (layouts §3), or
    ///   before the claim of its session is proven (M1a §6.9).
    /// - `NotTaken`: what goes between contacts only, in a member session. *Dropping it with an ack would
    ///   show its writer as delivered what nobody ever sees;* so it is as before the group was there,
    ///   when no session opened it. From a blocked account it's taken and dropped, as always.
    pub(crate) fn takes(&self, acc: &[u8; 32], dm: &[u8]) -> Result<(), SessionError> {
        if dm.first() != Some(&DTYPE_GROUP) {
            if self.blocked.contains(acc) || !self.member_only(acc) {
                return Ok(());
            }
            return match DeviceMessage::decode(dm).map(|m| m.body) {
                Ok(DmBody::Ack | DmBody::Setup { content: None, .. }) => Ok(()),
                _ => Err(SessionError::NotTaken),
            };
        }
        if self.unproven.contains_key(acc) {
            return Err(SessionError::NoRoom);
        }
        let Ok(m) = GroupDm::decode(dm) else { return Ok(()) };
        if self.groups.gone.contains(&m.group_ref) || self.blocked.contains(acc) && !self.groups.has(acc) {
            return Ok(());
        }
        match self.groups.here.get(&m.group_ref) {
            Some(g) if g.members.contains(acc) || g.former.contains(acc) => Ok(()),
            _ => Err(SessionError::NoRoom),
        }
    }

    /// A part `0x06` that [`Self::takes`] let through.
    pub(crate) fn on_group(&mut self, dm: &[u8], acc: &[u8; 32], dev: &[u8; 16], ev: &mut Vec<Event>) {
        // an own device: only one of the own manifest, as for everything else
        if *acc == self.account && !self.known.iter().any(|k| &k.account == acc && &k.device_id == dev) {
            return;
        }
        let Ok(m) = GroupDm::decode(dm) else { return };
        let Some(g) = self.groups.here.get(&m.group_ref) else { return };
        let member = g.members.contains(acc);
        if !member && !g.former.contains(acc) {
            return;
        }
        let group_id = g.group_id;
        if m.part.seq > 0 {
            ev.push(Event::GroupPart { group_id, account: *acc, device: m.orig_device.unwrap_or(*dev), direct: m.orig_device.is_none(), former: !member, part: Box::new(m.part) });
            return;
        }
        // a control object is its sender's own word, so nobody hands one on, and only a member's counts
        if m.orig_device.is_some() || !member {
            return;
        }
        let Ok(o) = ContentObject::decode_frame(&m.part.data) else { return };
        // `Welcome` and `MailboxGroupKey` go between contacts, and not in a part
        if !o.parents.is_empty() || !(group_ctype::OP_NOTICE..=group_ctype::SECRET).contains(&o.ctype) {
            return;
        }
        if let Ok(c) = GroupControl::decode(o.ctype, &o.payload) {
            ev.push(Event::GroupControl { group_id, account: *acc, device: *dev, state_tag: m.part.state_tag, sent_ms: o.sent_ms, said: GroupSaid(Box::new(c)) });
        }
    }

    /// Sends one part to devices of the group's members, each in its session (spec §5.1). This device's
    /// `Hello` goes ahead of it wherever the session hasn't had the present one. A device without a
    /// session gets `NoSession`; one that isn't a member's refuses the whole call.
    pub fn send_group(&mut self, to: &[To], m: &GroupDm, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        let dm = m.encode()?;
        self.send_member(to, &m.group_ref, &m.part.state_tag, Some(&dm), now_ms, rng)
    }

    /// Sends a control object (layouts §3), as [`Self::send_group`]. `Hello` goes by
    /// [`Self::say_hello`]; `Welcome` and `MailboxGroupKey` don't go in a part.
    pub fn tell_group(&mut self, to: &[To], group: &[u8; 8], state_tag: [u8; 8], c: &GroupControl, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        if matches!(c, GroupControl::Hello(_) | GroupControl::Welcome(_) | GroupControl::MailboxGroupKey(_)) {
            return Err(SessionError::WrongConversation);
        }
        let says = self.groups.here.get(group).ok_or(SessionError::WrongConversation)?.hello;
        let dm = control_dm(*group, state_tag, says.secret_id, c, now_ms)?;
        self.send_member(to, group, &state_tag, Some(&dm), now_ms, rng)
    }

    /// Says `Hello` to each of these devices whose session hasn't had the present one: at first, and when
    /// a field of it has changed.
    pub fn say_hello(&mut self, to: &[To], group: &[u8; 8], state_tag: [u8; 8], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        self.send_member(to, group, &state_tag, None, now_ms, rng)
    }

    fn send_member(&mut self, to: &[To], group: &[u8; 8], state_tag: &[u8; 8], dm: Option<&[u8]>, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        let g = self.groups.here.get(group).ok_or(SessionError::WrongConversation)?;
        let me = To { account: self.account, device: self.device_id };
        if to.iter().any(|t| *t == me || !g.members.contains(&t.account)) {
            return Err(SessionError::WrongConversation);
        }
        let to: BTreeSet<To> = to.iter().copied().collect();
        let mut ev = Vec::new();
        for t in to {
            let Some(sid) = self.session_for(&t.account, &t.device, now_ms, rng, &mut ev) else {
                ev.push(Event::NoSession { to: t });
                continue;
            };
            let hello = self.hello_due(&sid, &t, group, state_tag, now_ms)?;
            if hello.is_none() && dm.is_none() {
                continue;
            }
            self.send_copies(&t.account, &t.device, &sid, now_ms, rng, &mut ev)?;
            if let Some((h, said)) = hello {
                self.emit_in(&sid, t, &h, now_ms, rng, &mut ev)?;
                self.groups.told.insert((sid, *group), said);
            }
            if let Some(dm) = dm {
                self.emit_in(&sid, t, dm, now_ms, rng, &mut ev)?;
            }
        }
        Ok(ev)
    }

    fn emit_in(&mut self, sid: &[u8; 16], to: To, dm: &[u8], now_ms: u64, rng: &mut dyn CryptoRng, ev: &mut Vec<Event>) -> Result<(), SessionError> {
        let Some(s) = self.sessions.iter_mut().find(|s| &s.id == sid) else { return Err(SessionError::CannotSend) };
        if !s.fits(dm.len()) {
            return Err(SessionError::TooLarge);
        }
        let (envelope, ack) = s.encrypt_acked(dm, now_ms, rng, &mut Rec(ev))?;
        ev.push(Event::Emit { envelope, to: Some(to) });
        ev.push(Event::Ack { tag: None, ack, slot0: None });
        self.reindex(*sid);
        Ok(())
    }

    /// This device's `Hello` for `to` and its hash, if session `sid` hasn't had it yet.
    #[allow(clippy::type_complexity)]
    fn hello_due(&self, sid: &[u8; 16], to: &To, group: &[u8; 8], state_tag: &[u8; 8], now_ms: u64) -> Result<Option<(Zeroizing<Vec<u8>>, [u8; 32])>, SessionError> {
        let (Some(g), Some(root)) = (self.groups.here.get(group), &self.groups.ack_root) else { return Err(SessionError::WrongConversation) };
        let k = ack_key(root, &g.group_id, &to.account, &to.device);
        let h = g.hello;
        let c = GroupControl::Hello(Hello { op_key_hash: h.op_key_hash, ack_key: SecretKey32::from_bytes(*k.expose_secret()), manifest_version: h.manifest_version, secret_id: h.secret_id, wants_chain: h.wants_chain });
        let said = hash(&c.encode()?);
        if self.groups.told.get(&(*sid, *group)) == Some(&said) {
            return Ok(None);
        }
        Ok(Some((control_dm(*group, *state_tag, h.secret_id, &c, now_ms)?, said)))
    }

    /// Answers a member's notice that it wants to write (spec §5.3, step 2): a session with that device,
    /// if there is none, within `budget`, and this device's `Hello`. `None`: the budget is used up, so the
    /// writer sets up itself. A device whose keys aren't here gets `NoSession`, which costs nothing.
    pub fn answer_writer(&mut self, budget: &mut SetupBudget, to: To, group: &[u8; 8], state_tag: [u8; 8], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Option<Vec<Event>>, SessionError> {
        if !self.groups.here.get(group).is_some_and(|g| g.members.contains(&to.account)) {
            return Err(SessionError::WrongConversation);
        }
        if self.active(&to.account, &to.device).is_none() {
            if self.known_device(&to.account, &to.device).is_none_or(|k| k.spk_id == 0) {
                return Ok(Some(vec![Event::NoSession { to }]));
            }
            if !budget.take(&to.account, now_ms) {
                return Ok(None);
            }
        }
        self.setup_member(to, group, state_tag, now_ms, rng).map(Some)
    }

    /// Sets up a session with a member's device, if there is none, and says `Hello`: a newcomer with those
    /// who wrote, a writer with those who haven't come ([`Self::late_readers`]). No budget holds it.
    pub fn setup_member(&mut self, to: To, group: &[u8; 8], state_tag: [u8; 8], now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Event>, SessionError> {
        if !self.groups.here.get(group).is_some_and(|g| g.members.contains(&to.account)) || to.account == self.account {
            return Err(SessionError::WrongConversation);
        }
        let mut ev = Vec::new();
        if self.active(&to.account, &to.device).is_none() {
            let Some(k) = self.known_device(&to.account, &to.device).filter(|k| k.spk_id != 0).cloned() else { return Ok(vec![Event::NoSession { to }]) };
            ev = self.setup(&k, None, now_ms, rng)?;
        }
        ev.extend(self.say_hello(&[to], group, state_tag, now_ms, rng)?);
        Ok(ev)
    }

    /// Spec §5.3, step 4: `GROUP_SETUP_WAIT` after a writer's notice, those of `readers` who still have no
    /// session, the ones seen last first. Before that nobody.
    pub fn late_readers(&self, readers: &[(To, u64)], noticed_ms: u64, now_ms: u64) -> Vec<To> {
        if now_ms.saturating_sub(noticed_ms) < GROUP_SETUP_WAIT.as_millis() as u64 {
            return Vec::new();
        }
        let mut l: Vec<(u64, To)> = readers.iter().filter(|(t, _)| self.active(&t.account, &t.device).is_none()).map(|(t, seen)| (*seen, *t)).collect();
        l.sort_by_key(|(seen, t)| (core::cmp::Reverse(*seen), *t));
        l.into_iter().map(|(_, t)| t).collect()
    }
}

/// A control object in a part: `seq` 0, one part, no parents.
fn control_dm(group_ref: [u8; 8], state_tag: [u8; 8], secret_id: [u8; 4], c: &GroupControl, now_ms: u64) -> Result<Zeroizing<Vec<u8>>, SessionError> {
    let o = ContentObject { ctype: c.ctype(), sent_ms: now_ms, parents: Vec::new(), payload: c.encode()?.to_vec() };
    let part = GroupPart { seq: 0, part: 0, parts: 1, state_tag, secret_id, data: Zeroizing::new(o.encode()?) };
    Ok(GroupDm { orig_device: None, group_ref, part }.encode()?)
}

/// How many setups a device makes in a day because others say that they want to write (spec §5.3):
/// `GROUP_SETUPS_DAY` in all groups together, `GROUP_SETUPS_ACCOUNT_DAY` for one account. *Otherwise a
/// member who links new devices again and again would have everybody make 20 stamps each time.*
#[derive(Clone, Default, PartialEq, Eq, Debug)]
pub struct SetupBudget {
    /// For whom, and when, in the last day.
    made: Vec<([u8; 32], u64)>,
}

impl SetupBudget {
    /// From what the store kept ([`Self::made`]).
    pub fn new(made: Vec<([u8; 32], u64)>) -> Self {
        Self { made }
    }

    pub fn made(&self) -> &[([u8; 32], u64)] {
        &self.made
    }

    /// Takes one setup for `account`, if there is one left.
    fn take(&mut self, account: &[u8; 32], now_ms: u64) -> bool {
        // one from a clock that ran ahead counts from now on
        for (_, at) in &mut self.made {
            *at = (*at).min(now_ms);
        }
        self.made.retain(|(_, at)| now_ms - at < DAY_MS);
        if self.made.len() >= GROUP_SETUPS_DAY as usize || self.made.iter().filter(|(a, _)| a == account).count() >= GROUP_SETUPS_ACCOUNT_DAY as usize {
            return false;
        }
        self.made.push((*account, now_ms));
        true
    }
}

// ------------------------------------------------------------------------- acks of an envelope `0x17`

/// The keys that this device has told the devices of one group, each its own, to acknowledge the copies
/// they send (layouts §2.2). By it the receiver finds who sent a copy, which nothing in the envelope says.
pub struct CopyAcks {
    keys: Vec<(To, SecretBytes<32>)>,
}

impl CopyAcks {
    pub fn new(ack_root: &SecretBytes<32>, group_id: &[u8; 32], devices: impl IntoIterator<Item = To>) -> Self {
        Self { keys: devices.into_iter().map(|t| (t, ack_key(ack_root, group_id, &t.account, &t.device))).collect() }
    }

    /// Who sent the copy that came in a bundle with these slots 0 and 4, and its ack secret (M1b §6.7).
    /// `None`: none of them, and the copy is taken without an ack.
    pub fn find(&self, e: &GroupEnvelope, slot0: &[u8; 8], slot4: &[u8; 8]) -> Option<(To, [u8; 16])> {
        let name = envelope_name(&e.without_arc());
        self.keys.iter().find_map(|(t, k)| {
            let s = ack_secret(k, &name);
            (ack_commit(&ack_tag(&s, slot0)) == *slot4).then_some((*t, s))
        })
    }
}

/// The ack secret of a copy that goes to a device which has told this `ack_key` in its `Hello`.
pub fn copy_ack(told: &SecretKey32, e: &GroupEnvelope) -> [u8; 16] {
    ack_secret(&SecretBytes::from_array(*told.expose_secret()), &envelope_name(&e.without_arc()))
}
