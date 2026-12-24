//! The pair-key proof of own devices (M5a §4.6; issue #1, 7980715415, orch 7980774432).
//!
//! Each two own devices share a random key, their *pair key*. Every device sends the same small
//! frame on every link (`hp_wire::pair`): a slot for each own other device, a keyed hash of its
//! role on the link, its frame number and the link's binding value, and random bytes in the rest.
//! Only the device at the link's other end that holds the key can recognise its slot, and nobody
//! else can make or carry one: the binding value comes from the link's TLS exporter, so a frame
//! relayed from another link fits nothing; the role is hashed, so an echo doesn't; the frame number
//! is, so a repeat doesn't. A link on which both ends hold a slot for each other is *proven* to go
//! to that own device ([`PairLink::proven`]).
//!
//! - [`PairRing`]: the keys as the engine holds them. Every frame costs the same number of keyed
//!   hashes and compares, whatever the number of own devices.
//! - [`PairLink`]: one link's frames and its proof. Pure (`now_ms`, injected `Rng`).
//! - [`upkeep`], [`receive`], [`PairRing::heard`] and [`commit`]: the keys' life. The device with
//!   the lower id makes them. A key and the message that carries it, or the key and its answer, are
//!   for one commit: these give a [`Change`], and the caller writes it with the message's rows.
//!
//! A proof says which device is at the other end. It never gives anybody content: what goes over a
//! proven link still has to open in a session.
//!
//! Nothing here logs: slots, keys and device ids stay out of every trace and every `Debug`.

use hp_crypto::{derive_key, keyed_hash, labels, SecretBytes};
use hp_store::sql::{params, OptionalExtension, Transaction};
use hp_store::Store;
use hp_wire::consts::{DEVICE_ID_LEN, MANIFEST_MAX_DEVICES, PAIR_CHECK_RATE, PAIR_FRAME_EVERY, PAIR_KEYS_HELD, PAIR_KEY_REPEAT, PAIR_KEY_REPEAT_MAX, PAIR_KEY_ROTATION, PAIR_SLOTS, PAIR_SLOT_LEN, PAIR_TRIES};
use hp_wire::pair::{PairFrame, PairKeyMsg};
use hp_wire::{ErrorKind, Field, Manifest, SecretKey32, WireError};
use rand_core::CryptoRng;
use subtle::{Choice, ConditionallySelectable, ConstantTimeEq};
use zeroize::{Zeroize, Zeroizing};

use crate::account::{arr, Account};
use crate::due;
use crate::error::{IdentityError, Result};
use crate::reintro::HelloRate;

/// An own device's id.
pub type Dev = [u8; DEVICE_ID_LEN];

/// The most own other devices an account has.
const OTHERS_MAX: usize = MANIFEST_MAX_DEVICES as usize - 1;

/// The link binding of kind `0x03`: `derive_key(ROUTE_LINK_BINDING, link_secret ‖ 0x03)[..16]`.
/// Kinds `0x00` and `0x01` are M4 §15.15's, `0x02` is the reintroduction's.
pub fn link_binding(link_secret: &[u8; 32]) -> [u8; 16] {
    let mut m = Zeroizing::new([0u8; 33]);
    m[..32].copy_from_slice(link_secret);
    m[32] = 0x03;
    *derive_key::<16>(&labels::ROUTE_LINK_BINDING, m.as_slice()).expose_secret()
}

/// An end's role on a link, as it goes into its slots.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Role {
    Dialed = 1,
    Accepted = 2,
}

impl Role {
    pub fn of(dialed: bool) -> Self {
        if dialed { Self::Dialed } else { Self::Accepted }
    }
}

/// `keyed_hash(pair_key, role (1) ‖ n (4, BE) ‖ lb (16))[..16]`.
fn slot(key: &SecretBytes<32>, role: Role, n: u32, lb: &[u8; 16]) -> [u8; PAIR_SLOT_LEN] {
    #[cfg(test)]
    tests::HASHES.with(|h| h.set(h.get() + 1));
    let mut m = Zeroizing::new([0u8; 1 + 4 + 16]);
    m[0] = role as u8;
    m[1..5].copy_from_slice(&n.to_be_bytes());
    m[5..].copy_from_slice(lb);
    let mut out = [0u8; PAIR_SLOT_LEN];
    out.copy_from_slice(&keyed_hash(key, m.as_slice())[..PAIR_SLOT_LEN]);
    out
}

// ------------------------------------------------------------------------------------- the keys

struct Held {
    device: Dev,
    made_ms: u64,
    key: SecretBytes<32>,
    confirmed: bool,
    /// The maker's: when the key last went, and how often again since anything came from `device`.
    sent_ms: u64,
    tries: u32,
}

impl Held {
    /// Whether the key's message is due again: `PAIR_KEY_REPEAT` after the last, and twice as long
    /// each time that nothing came from the device since, up to `PAIR_KEY_REPEAT_MAX`.
    fn again(&self, now_ms: u64) -> bool {
        let (first, max) = (PAIR_KEY_REPEAT.as_millis() as u64, PAIR_KEY_REPEAT_MAX.as_millis() as u64);
        due::due(self.sent_ms, first.saturating_mul(1 << self.tries.min(32)).min(max), now_ms)
    }
}

/// A received slot that fitted: the own device it comes from, and the key it is under.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub device: Dev,
    pub made_ms: u64,
}

impl core::fmt::Debug for Hit {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("Hit(..)")
    }
}

/// This device's pair keys, as the engine holds them: made from the store at the start and after
/// every commit that changed them or the own manifest. The rest of the `PAIR_TRIES` places are
/// dummy keys, so that a frame's work doesn't depend on the number of own devices.
pub struct PairRing {
    me: Dev,
    /// The own other devices of the current own manifest, ascending; none on a device that the
    /// manifest doesn't list (it was revoked) or that has no account yet.
    others: Vec<Dev>,
    /// At most `PAIR_KEYS_HELD` per device of `others`, newest first per device.
    held: Vec<Held>,
    dummies: [SecretBytes<32>; PAIR_TRIES],
}

impl core::fmt::Debug for PairRing {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "PairRing({} keys)", self.held.len())
    }
}

impl PairRing {
    /// No own other device: a device without an account sends the same frames as every other.
    pub fn none(rng: &mut dyn CryptoRng) -> Self {
        Self { me: [0; DEVICE_ID_LEN], others: Vec::new(), held: Vec::new(), dummies: core::array::from_fn(|_| SecretBytes::random(rng)) }
    }

    /// The stored keys of the devices that the current own manifest lists.
    pub fn load(store: &Store, account: &Account, rng: &mut dyn CryptoRng) -> Result<Self> {
        let mut ring = Self::none(rng);
        ring.me = account.device.device_id;
        let (m, _) = crate::account::load_manifest(store, &account.account_id)?.ok_or(IdentityError::Corrupt("own manifest missing"))?;
        ring.others = others_of(&m, &ring.me);
        let mut st = store.conn().prepare("SELECT device_id, made_ms, key_sealed, confirmed, sent_ms, tries FROM own_pair_key ORDER BY device_id, made_ms DESC")?;
        let rows = st.query_map([], |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, i64>(1)?, r.get::<_, Vec<u8>>(2)?, r.get::<_, i64>(3)?, r.get::<_, i64>(4)?, r.get::<_, i64>(5)?)))?;
        for row in rows {
            let (d, made, sealed, confirmed, sent, tries) = row?;
            let device: Dev = arr(&d, "own_pair_key.device_id")?;
            let made_ms = u64::try_from(made).map_err(|_| IdentityError::Corrupt("own_pair_key.made_ms"))?;
            if !ring.others.contains(&device) || ring.of(&device).count() >= PAIR_KEYS_HELD {
                continue;
            }
            let key = store.sealer().open_array::<32>(TABLE, COLUMN, &row_key(&device, made_ms), &sealed)?;
            ring.held.push(Held { device, made_ms, key, confirmed: confirmed == 1, sent_ms: u64::try_from(sent).unwrap_or(0), tries: u32::try_from(tries).unwrap_or(u32::MAX) });
        }
        Ok(ring)
    }

    /// The own other devices whose keys these are, ascending.
    pub fn others(&self) -> &[Dev] {
        &self.others
    }

    /// The keys with `d`, newest first.
    fn of(&self, d: &Dev) -> impl Iterator<Item = &Held> {
        self.held.iter().filter(move |h| h.device == *d)
    }

    /// Whether this device makes the keys it shares with `d`: the one with the lower id does.
    fn makes(&self, d: &Dev) -> bool {
        self.me < *d
    }

    /// The key a slot for `d` is under. The maker takes the newest that `d` has confirmed, or the
    /// very first one before that; the other end takes its newest, which the maker always holds.
    fn slot_key(&self, d: &Dev) -> Option<&SecretBytes<32>> {
        let newest = self.of(d).next();
        if !self.makes(d) {
            return newest.map(|h| &h.key);
        }
        self.of(d).find(|h| h.confirmed).or(newest).map(|h| &h.key)
    }

    /// The slots of this end's frame number `n` on a link, in random order, and the devices that
    /// have one. One keyed hash for each possible own device, under a dummy key where there is
    /// none, and random bytes in the last slot.
    fn slots(&self, role: Role, n: u32, lb: &[u8; 16], rng: &mut dyn CryptoRng) -> ([[u8; PAIR_SLOT_LEN]; PAIR_SLOTS], Vec<Dev>) {
        let mut out = [[0u8; PAIR_SLOT_LEN]; PAIR_SLOTS];
        let mut held = Vec::with_capacity(OTHERS_MAX);
        for (i, s) in out.iter_mut().enumerate() {
            let d = self.others.get(i);
            let key = d.and_then(|d| self.slot_key(d));
            if let (Some(d), Some(_)) = (d, key) {
                held.push(*d);
            }
            if i < OTHERS_MAX {
                *s = slot(key.unwrap_or(&self.dummies[i]), role, n, lb);
            } else {
                rng.fill_bytes(s);
            }
        }
        // Fisher-Yates: which slot fits says nothing about the device ids' order
        for i in (1..PAIR_SLOTS).rev() {
            out.swap(i, (rng.next_u64() % (i as u64 + 1)) as usize);
        }
        (out, held)
    }

    /// The key under which one of `slots` fits, of the end with `role`, in its frame `n`. Always
    /// `PAIR_TRIES` hashes, dummies included, each compared with every slot in constant time, with
    /// no early exit; the hit is kept with a constant-time select (as `reintro::match_probe`).
    fn fits(&self, role: Role, n: u32, lb: &[u8; 16], slots: &[[u8; PAIR_SLOT_LEN]; PAIR_SLOTS]) -> Option<Hit> {
        let mut found = Choice::from(0);
        let mut index = 0u64;
        for (i, dummy) in self.dummies.iter().enumerate() {
            let want = slot(self.held.get(i).map_or(dummy, |h| &h.key), role, n, lb);
            let mut hit = Choice::from(0);
            for s in slots {
                hit |= want.ct_eq(s);
            }
            hit &= !found;
            index.conditional_assign(&(i as u64), hit);
            found |= hit;
        }
        if !bool::from(found) {
            return None;
        }
        // a dummy has no device
        self.held.get(usize::try_from(index).ok()?).map(|h| Hit { device: h.device, made_ms: h.made_ms })
    }

    /// What a slot that fitted changes: the other end holds that key, so it is confirmed and the
    /// older one goes. `None` when the store says so already.
    pub fn heard(&self, hit: &Hit) -> Option<Change> {
        let news = self.of(&hit.device).any(|h| (h.made_ms == hit.made_ms && !h.confirmed) || h.made_ms < hit.made_ms);
        news.then_some(Change::Confirmed { device: hit.device, made_ms: hit.made_ms })
    }

    /// Something came from own device `d`, so it is there: the message of a key that it hasn't
    /// confirmed goes again after `PAIR_KEY_REPEAT` from here on. `None` when it does already.
    pub fn back(&self, d: &Dev) -> Option<Change> {
        let h = self.of(d).next()?;
        (self.makes(d) && !h.confirmed && h.tries > 0).then_some(Change::Sent { device: *d, made_ms: h.made_ms, sent_ms: h.sent_ms, tries: 0 })
    }
}

fn others_of(m: &Manifest, me: &Dev) -> Vec<Dev> {
    if !m.devices.iter().any(|d| d.device_id == *me) {
        return Vec::new();
    }
    let mut v: Vec<Dev> = m.devices.iter().map(|d| d.device_id).filter(|d| d != me).collect();
    v.sort_unstable();
    v
}

// ------------------------------------------------------------------------------------- one link

/// The pair frames of one link and what they prove. In memory only; it goes with the link.
pub struct PairLink {
    dialed: bool,
    lb: [u8; 16],
    /// Frames sent and received so far: the next one's number.
    sent: u32,
    got: u32,
    next_ms: u64,
    rate: HelloRate,
    /// The devices that this end's newest frame had a slot for.
    ours: Vec<Dev>,
    /// The device whose key fitted the other end's newest frame.
    theirs: Option<Dev>,
}

impl Drop for PairLink {
    fn drop(&mut self) {
        self.lb.zeroize();
    }
}

impl core::fmt::Debug for PairLink {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str("PairLink(..)")
    }
}

fn closes(field: Field, at: usize) -> WireError {
    WireError { kind: ErrorKind::OutOfRange(field), offset: at }
}

impl PairLink {
    /// A link that just came up. `dialed`: this end opened it. Its first frame is due at once.
    pub fn new(link_secret: &[u8; 32], dialed: bool) -> Self {
        Self { dialed, lb: link_binding(link_secret), sent: 0, got: 0, next_ms: 0, rate: HelloRate::default(), ours: Vec::new(), theirs: None }
    }

    /// Whether the next frame is due: the first at once, then one every `PAIR_FRAME_EVERY`, whatever
    /// this device has to prove and whatever came in.
    pub fn due(&self, now_ms: u64) -> bool {
        self.sent == 0 || due::reached(self.next_ms, PAIR_FRAME_EVERY.as_millis() as u64, now_ms)
    }

    /// This end's next frame. `None` when the link has no number left (it is closed then).
    pub fn send(&mut self, ring: &PairRing, now_ms: u64, rng: &mut dyn CryptoRng) -> Option<PairFrame> {
        let n = self.sent;
        self.sent = n.checked_add(1)?;
        self.next_ms = now_ms.saturating_add(PAIR_FRAME_EVERY.as_millis() as u64);
        let (slots, ours) = ring.slots(Role::of(self.dialed), n, &self.lb, rng);
        self.ours = ours;
        Some(PairFrame { seq: (n & 0xFFFF) as u16, slots })
    }

    /// The other end's next frame, a control frame's body on `CHANNEL_PAIR`. An error is for a
    /// malformed frame or one out of its number: the caller closes the link, as for the route
    /// channel. At most `PAIR_CHECK_RATE` frames a second are checked; every one is counted, and
    /// one that wasn't checked, or fits nothing, ends the proof.
    pub fn receive(&mut self, ring: &PairRing, body: &[u8], now_ms: u64) -> core::result::Result<Option<Hit>, WireError> {
        self.theirs = None;
        let f = PairFrame::decode(body)?;
        let n = self.got;
        if f.seq != (n & 0xFFFF) as u16 {
            return Err(closes(Field::PairPart, 2));
        }
        self.got = n.checked_add(1).ok_or(closes(Field::PairPart, 2))?;
        if !self.rate.allow_at(PAIR_CHECK_RATE, now_ms) {
            return Ok(None);
        }
        let hit = ring.fits(Role::of(!self.dialed), n, &self.lb, &f.slots);
        self.theirs = hit.map(|h| h.device);
        Ok(hit)
    }

    /// The own device at the other end: its newest frame fits a key shared with it, and this end's
    /// newest had a slot for it.
    pub fn proven(&self) -> Option<Dev> {
        self.theirs.filter(|d| self.ours.contains(d))
    }

    /// The current own other devices changed: a proof of one that is gone ends now.
    pub fn retain(&mut self, others: &[Dev]) {
        self.ours.retain(|d| others.contains(d));
        self.theirs = self.theirs.filter(|d| others.contains(d));
    }
}

// ---------------------------------------------------------------------------------- the keys' life

const TABLE: &str = "own_pair_key";
const COLUMN: &str = "key_sealed";

fn row_key(device: &Dev, made_ms: u64) -> [u8; DEVICE_ID_LEN + 8] {
    let mut k = [0u8; DEVICE_ID_LEN + 8];
    k[..DEVICE_ID_LEN].copy_from_slice(device);
    k[DEVICE_ID_LEN..].copy_from_slice(&made_ms.to_be_bytes());
    k
}

/// What [`commit`] writes, in the transaction that writes the rows of the message it goes with.
pub enum Change {
    /// A new key with `device`, made here or received, sealed. `sent_ms`: when it went, if made here.
    Stored { device: Dev, made_ms: u64, sealed: Vec<u8>, sent_ms: u64 },
    /// The key's message went again at `sent_ms`, for the `tries`th time since anything came from
    /// `device`.
    Sent { device: Dev, made_ms: u64, sent_ms: u64, tries: u32 },
    /// `device` has shown that it holds this key.
    Confirmed { device: Dev, made_ms: u64 },
}

impl core::fmt::Debug for Change {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            Self::Stored { .. } => "Stored(..)",
            Self::Sent { .. } => "Sent(..)",
            Self::Confirmed { .. } => "Confirmed(..)",
        })
    }
}

/// What to do for one own device: a message to send to it alone, and what the same commit writes.
#[derive(Debug)]
pub struct Step {
    pub to: Dev,
    pub msg: Option<PairKeyMsg>,
    pub change: Option<Change>,
}

fn give(h: &Held) -> PairKeyMsg {
    PairKeyMsg::Give { made_ms: h.made_ms, key: SecretKey32::from_bytes(*h.key.expose_secret()) }
}

/// This device's part as the maker, for each own other device that `reach` says a message can go
/// to: the first key at once, a new one `PAIR_KEY_ROTATION` after the last was made, once that one
/// is confirmed, and the message of an unconfirmed key again: a day after it last went, then two
/// days, four and eight, while nothing comes from that device ([`PairRing::back`]), or now when
/// `again` (its message was dropped). An unconfirmed key is never replaced, so two devices that are
/// apart for weeks still share one.
///
/// A key made under a clock that ran fast is replaced now, but only when `daily`: the next one's
/// time has to be later still, so it would be due at once again.
pub fn upkeep(store: &Store, ring: &PairRing, reach: impl Fn(&Dev) -> bool, daily: bool, again: bool, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<Vec<Step>> {
    let mut out = Vec::new();
    for d in ring.others.iter().filter(|d| ring.makes(d) && reach(d)) {
        let newest = ring.of(d).next();
        let fresh = match newest {
            None => true,
            Some(h) if h.confirmed => (daily || !due::ahead(h.made_ms, now_ms)) && due::due(h.made_ms, PAIR_KEY_ROTATION.as_millis() as u64, now_ms),
            Some(h) => {
                if again || h.again(now_ms) {
                    let tries = if again { h.tries } else { h.tries.saturating_add(1) };
                    out.push(Step { to: *d, msg: Some(give(h)), change: Some(Change::Sent { device: *d, made_ms: h.made_ms, sent_ms: now_ms, tries }) });
                }
                false
            }
        };
        if fresh {
            // later than the last one also when the clock was set back: the other end takes only a
            // later key
            let made_ms = now_ms.max(newest.map_or(0, |h| h.made_ms).saturating_add(1));
            if i64::try_from(made_ms).is_err() {
                continue;
            }
            let h = Held { device: *d, made_ms, key: SecretBytes::random(rng), confirmed: false, sent_ms: now_ms, tries: 0 };
            let sealed = store.sealer().seal(rng, TABLE, COLUMN, &row_key(d, made_ms), h.key.expose_secret())?;
            out.push(Step { to: *d, msg: Some(give(&h)), change: Some(Change::Stored { device: *d, made_ms, sealed, sent_ms: now_ms }) });
        }
    }
    Ok(out)
}

/// A `PAIR_KEY` payload from own device `from`, straight from it (the session layer takes no
/// other). `None`: nothing to do or to say.
///
/// A key counts only from the device that makes the keys of this pair, and only a later one than
/// those held; the same one again is confirmed again (its confirmation was lost). A confirmation
/// counts only at the maker, for a key it holds.
pub fn receive(store: &Store, ring: &PairRing, from: &Dev, payload: &[u8], rng: &mut dyn CryptoRng) -> Result<Option<Step>> {
    let msg = PairKeyMsg::decode(payload)?;
    if !ring.others.contains(from) {
        return Ok(None);
    }
    Ok(match msg {
        PairKeyMsg::Give { made_ms, key } if !ring.makes(from) => {
            let confirm = |change| Some(Step { to: *from, msg: Some(PairKeyMsg::Confirm { made_ms }), change });
            if let Some(h) = ring.of(from).find(|h| h.made_ms == made_ms) {
                if bool::from(h.key.expose_secret().ct_eq(key.expose_secret())) { confirm(None) } else { None }
            } else if ring.of(from).next().is_none_or(|h| made_ms > h.made_ms) {
                let sealed = store.sealer().seal(rng, TABLE, COLUMN, &row_key(from, made_ms), key.expose_secret())?;
                confirm(Some(Change::Stored { device: *from, made_ms, sealed, sent_ms: 0 }))
            } else {
                None
            }
        }
        PairKeyMsg::Confirm { made_ms } if ring.makes(from) && ring.of(from).any(|h| h.made_ms == made_ms) => {
            ring.heard(&Hit { device: *from, made_ms }).map(|c| Step { to: *from, msg: None, change: Some(c) })
        }
        _ => None,
    })
}

/// Writes `changes`, in the transaction of their messages' rows. Returns whether a key was
/// deleted: the caller then calls `Store::note_key_deletion`, and loads its [`PairRing`] again.
///
/// The rules are asked again here, of the store: a key is written only for a device that the own
/// manifest lists beside this one, and only if it is later than those held; at most
/// `PAIR_KEYS_HELD` stay. So a manifest that dropped the device meanwhile wins.
pub fn commit(tx: &Transaction<'_>, changes: &[Change]) -> core::result::Result<bool, hp_store::StoreError> {
    if changes.is_empty() {
        return Ok(false);
    }
    let me: Option<Vec<u8>> = tx.query_row("SELECT device_id FROM device_self WHERE id = 1", [], |r| r.get(0)).optional()?;
    let bytes: Option<Vec<u8>> = tx.query_row("SELECT bytes FROM manifest WHERE account_id = (SELECT account_id FROM account WHERE id = 1)", [], |r| r.get(0)).optional()?;
    let others = match (me.and_then(|m| Dev::try_from(m.as_slice()).ok()), bytes.and_then(|b| Manifest::decode(&b).ok())) {
        (Some(me), Some(m)) => others_of(&m, &me),
        _ => Vec::new(),
    };
    let mut deleted = 0;
    for c in changes {
        match c {
            Change::Stored { device, made_ms, sealed, sent_ms } => {
                let newest: Option<i64> = tx.query_row("SELECT max(made_ms) FROM own_pair_key WHERE device_id = ?1", [&device[..]], |r| r.get(0))?;
                let made = i64::try_from(*made_ms).unwrap_or(0);
                if !others.contains(device) || made <= newest.unwrap_or(0) {
                    continue;
                }
                tx.execute("INSERT INTO own_pair_key (device_id, made_ms, key_sealed, confirmed, sent_ms) VALUES (?1, ?2, ?3, 0, ?4)", params![&device[..], made, sealed, i64::try_from(*sent_ms).unwrap_or(0)])?;
                deleted += tx.execute(
                    "DELETE FROM own_pair_key WHERE device_id = ?1 AND made_ms NOT IN (SELECT made_ms FROM own_pair_key WHERE device_id = ?1 ORDER BY made_ms DESC LIMIT ?2)",
                    params![&device[..], PAIR_KEYS_HELD as i64],
                )?;
            }
            Change::Sent { device, made_ms, sent_ms, tries } => {
                let ms = |t: &u64| i64::try_from(*t).unwrap_or(0);
                tx.execute("UPDATE own_pair_key SET sent_ms = ?3, tries = ?4 WHERE device_id = ?1 AND made_ms = ?2 AND confirmed = 0", params![&device[..], ms(made_ms), ms(sent_ms), i64::from(*tries)])?;
            }
            Change::Confirmed { device, made_ms } => {
                let made = i64::try_from(*made_ms).unwrap_or(0);
                if tx.execute("UPDATE own_pair_key SET confirmed = 1 WHERE device_id = ?1 AND made_ms = ?2", params![&device[..], made])? > 0 {
                    deleted += tx.execute("DELETE FROM own_pair_key WHERE device_id = ?1 AND made_ms < ?2", params![&device[..], made])?;
                }
            }
        }
    }
    Ok(deleted > 0)
}

/// Deletes the keys of every device that own manifest `m` does not list, and all of them when it
/// does not list this one. In the transaction that stores the manifest.
pub(crate) fn drop_unlisted(tx: &Transaction<'_>, m: &Manifest) -> Result<()> {
    let me: Option<Vec<u8>> = tx.query_row("SELECT device_id FROM device_self WHERE id = 1", [], |r| r.get(0)).optional()?;
    let others = me.and_then(|v| Dev::try_from(v.as_slice()).ok()).map(|me| others_of(m, &me)).unwrap_or_default();
    let held: Vec<Vec<u8>> = tx.prepare("SELECT DISTINCT device_id FROM own_pair_key")?.query_map([], |r| r.get(0))?.collect::<core::result::Result<_, _>>()?;
    for d in held.iter().filter(|d| !others.iter().any(|o| o[..] == d[..])) {
        tx.execute("DELETE FROM own_pair_key WHERE device_id = ?1", [d])?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::test_rng::TestRng;
    use std::cell::Cell;

    thread_local! {
        /// Keyed hashes made on this thread.
        pub(super) static HASHES: Cell<usize> = const { Cell::new(0) };
    }

    const S: [u8; 32] = [9; 32];
    const NOW: u64 = 1_764_000_000_000;

    /// Device `me`'s ring in an account of the devices `all`: with each other one a confirmed key
    /// made at 5 and an unconfirmed one made at 6, the same at both ends.
    fn ring(me: u8, all: &[u8], keys: usize) -> PairRing {
        let mut r = PairRing::none(&mut TestRng::seeded(u64::from(me) + 100));
        r.me = [me; 16];
        r.others = all.iter().filter(|d| **d != me).map(|d| [*d; 16]).collect();
        for d in r.others.clone() {
            let (lo, hi) = (me.min(d[0]), me.max(d[0]));
            for k in (0..keys as u8).rev() {
                r.held.push(Held { device: d, made_ms: 5 + u64::from(k), key: SecretBytes::from_array([lo.wrapping_mul(16).wrapping_add(hi) ^ (k << 7); 32]), confirmed: k == 0, sent_ms: 0, tries: 0 });
            }
        }
        r
    }

    fn hashes(f: impl FnOnce()) -> usize {
        let before = HASHES.with(Cell::get);
        f();
        HASHES.with(Cell::get) - before
    }

    /// Seven hashes to send and fourteen to check, with no other own device, seven, or none of the
    /// keys, and whether something fits or not.
    #[test]
    fn a_frame_costs_the_same_with_no_and_with_seven_own_devices() {
        let mut rng = TestRng::seeded(1);
        let all: Vec<u8> = (1..=8).collect();
        for r in [ring(1, &[1], 0), ring(1, &all, 1), ring(1, &all, 2), ring(8, &all, 2), PairRing::none(&mut rng)] {
            let mut rng = TestRng::seeded(2);
            let (mut mine, mut peer) = (PairLink::new(&S, true), PairLink::new(&S, false));
            let mut frame = Vec::new();
            assert_eq!(hashes(|| frame = mine.send(&r, NOW, &mut rng).unwrap().encode()), 7);
            let stranger = PairRing::none(&mut rng);
            assert_eq!(hashes(|| assert_eq!(peer.receive(&stranger, &frame, NOW).unwrap(), None)), PAIR_TRIES);
            // a frame that fits costs no less
            // the other end holds the same keys
            let other = ring(2, &all, r.held.len() / r.others.len().max(1));
            let f = peer.send(&other, NOW, &mut rng).unwrap().encode();
            let mut hit = None;
            assert_eq!(hashes(|| hit = mine.receive(&r, &f, NOW).unwrap()), PAIR_TRIES);
            assert_eq!(hit.is_some(), r.held.iter().any(|h| h.device == [2; 16]));
            // the same random bytes are drawn, so the frame is as long and as random
            assert_eq!(frame.len(), f.len());
        }
    }

    /// The slot is the design's: `keyed_hash(pair_key, role ‖ n (4, BE) ‖ lb)[..16]`, `lb` of kind 3.
    #[test]
    fn the_slot_is_as_written() {
        let mut m = S.to_vec();
        m.push(3);
        let lb = *derive_key::<16>(&labels::ROUTE_LINK_BINDING, &m).expose_secret();
        assert_eq!(link_binding(&S), lb);
        assert_ne!(lb, crate::reintro::link_binding(&S), "kind 2 is the reintroduction's");
        let key = SecretBytes::from_array([7; 32]);
        for (role, b) in [(Role::Dialed, 1u8), (Role::Accepted, 2)] {
            let n = 0x0102_0304u32;
            let want = keyed_hash(&key, &[&[b][..], &[1, 2, 3, 4], &lb].concat());
            assert_eq!(slot(&key, role, n, &lb), want[..16]);
        }
    }

    /// Where a device's slot stands is random, and so is every other slot.
    #[test]
    fn the_slots_are_shuffled_and_never_repeat() {
        let (a, mut rng) = (ring(1, &[1, 2, 3], 1), TestRng::seeded(4));
        let lb = link_binding(&S);
        let want = |d: u8, n: u32| slot(a.slot_key(&[d; 16]).unwrap(), Role::Dialed, n, &lb);
        let mut at = std::collections::BTreeSet::new();
        let mut seen = std::collections::BTreeSet::new();
        for n in 0..64 {
            let (s, held) = a.slots(Role::Dialed, n, &lb, &mut rng);
            assert_eq!(held, vec![[2; 16], [3; 16]]);
            at.insert(s.iter().position(|x| *x == want(2, n)).unwrap());
            assert!(s.contains(&want(3, n)));
            assert!(s.iter().all(|x| seen.insert(*x)), "no slot twice, on one link");
        }
        assert_eq!(at.len(), PAIR_SLOTS, "in every place");
    }

    /// The maker (the lower id) uses the newest confirmed key, the other end its newest; both take
    /// both. The very first key is used at once.
    #[test]
    fn which_key_a_slot_is_under() {
        let (low, high) = (ring(1, &[1, 2], 2), ring(2, &[1, 2], 2));
        let lb = link_binding(&S);
        let mut rng = TestRng::seeded(5);
        let (s, _) = low.slots(Role::Dialed, 0, &lb, &mut rng);
        assert_eq!(high.fits(Role::Dialed, 0, &lb, &s).unwrap().made_ms, 5, "the maker: the confirmed one");
        let (s, _) = high.slots(Role::Accepted, 0, &lb, &mut rng);
        assert_eq!(low.fits(Role::Accepted, 0, &lb, &s).unwrap().made_ms, 6, "the other end: its newest");
        let mut first = ring(1, &[1, 2], 1);
        first.held[0].confirmed = false;
        assert!(first.slot_key(&[2; 16]).is_some(), "the very first one at once");
    }

    #[test]
    fn debug_prints_no_key_and_no_device() {
        let r = ring(1, &[1, 2], 2);
        assert_eq!(format!("{r:?}"), "PairRing(2 keys)");
        assert_eq!(format!("{:?}", PairLink::new(&S, true)), "PairLink(..)");
        assert_eq!(format!("{:?}", Hit { device: [2; 16], made_ms: 5 }), "Hit(..)");
        assert_eq!(format!("{:?}", Change::Stored { device: [2; 16], made_ms: 5, sealed: vec![1], sent_ms: 0 }), "Stored(..)");
    }
}
