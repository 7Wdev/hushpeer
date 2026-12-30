//! What blocking keeps in the store and makes of it (M5c layouts §4 and §6): who came in by which
//! way, the marks of contacts' devices, to whom a copy of the link went, "Open now", the list behind
//! the link, and who has blocked this user. All of it is own-device sync, so each function here works
//! on the rows of `sync_lww` that [`crate::syncstore`] applies, and an op's whole body stands in its
//! row, sealed.
//!
//! **What a `Came` and a `Mark` live by** ([`kept`]): the account is a contact, a `Block` of it is
//! known, or its removal isn't in `sync_gone` yet; a `Came` by a key of the link also as long as a
//! personal link stands, since whoever has the key can still come in by it. Of the rows that nothing
//! but the key keeps the [`CAME_KEPT_MAX`] newest stay, by time and then by key, so all own devices
//! keep the same ones whatever order they come in.
//!
//! Nothing here logs, and no error says whom it is about.

use std::collections::{BTreeMap, BTreeSet};

use hp_crypto::SecretBytes;
use hp_store::sql::{params, Connection, OptionalExtension, Transaction};
use hp_store::{ColumnSealer, Store};
use hp_wire::block::{Mark, MarkList, Marks};
use hp_wire::consts::{ACCOUNT_ID_LEN, BLOCK_TOLD_DEVICES, CAME_KEPT_MAX, DEVICE_ID_LEN, MARK_EVERY, MARK_LEN, MARK_SLOTS, TAG_LEN};
use hp_wire::devrecord::UserText;
use hp_wire::sync::{split_block_key, sync_kind, whole_op_key, WAY_LEN, BlockOp, BlockedState, DoorPlaces, LinkShared, OpId, SharedTo, SyncBody, SyncOp};
use hp_wire::{LinkWord, SecretKey32, Word, WordKind};
use rand_core::CryptoRng;
use zeroize::Zeroizing;

use crate::account::{arr, txn, Account};
use crate::door::{self, Blocked, Came, Door, Opened};
use crate::due::due;
use crate::error::{IdentityError, Result};
use crate::invitekey::{InviteKey, InviteKeyKind};
use crate::syncrepair::SyncHashKey;
use crate::syncstore::{self, id_of, Dev, OwnDevices, Sealing};

type Acc = [u8; ACCOUNT_ID_LEN];

/// A key's number without its kind.
const NUMBER: u32 = (1 << 30) - 1;
/// For how long a place in the list lives, a real one as one that is made up (`MARK_FOR`).
const PLACE_DAYS: u32 = 2 * 365;
const DAY_MS: u64 = 86_400_000;

// ------------------------------------------------------------------------------- whole bodies

fn whole_row_key(kind: u8, key: &[u8]) -> Vec<u8> {
    [&[kind][..], key].concat()
}

/// An op as it is encoded, sealed for `sync_lww.body_sealed`.
pub(crate) fn seal_whole(sealing: &mut Sealing<'_>, key: &[u8], op: &SyncOp) -> Result<Vec<u8>> {
    Ok(sealing.sealer.seal(sealing.rng, "sync_lww", "body_sealed", &whole_row_key(op.body.kind(), key), &op.encode()?)?)
}

/// What [`seal_whole`] sealed. It must be the op of its row.
pub(crate) fn open_whole(sealer: &ColumnSealer, kind: u8, key: &[u8], id: OpId, sealed: &[u8]) -> Result<SyncOp> {
    let op = SyncOp::decode(sealer.open("sync_lww", "body_sealed", &whole_row_key(kind, key), sealed)?.expose_secret())?;
    if op.id != id || op.body.kind() != kind || whole_op_key(&op).as_deref() != Some(key) {
        return Err(IdentityError::Corrupt("sync_lww.body_sealed"));
    }
    Ok(op)
}

/// The whole ops of `kind`, by key.
pub(crate) fn whole_ops(conn: &Connection, sealer: &ColumnSealer, kind: u8) -> Result<Vec<SyncOp>> {
    type Row = (Vec<u8>, i64, Vec<u8>, Vec<u8>);
    let mut st = conn.prepare("SELECT key, counter, device_id, body_sealed FROM sync_lww WHERE kind = ?1 ORDER BY key")?;
    let rows: Vec<Row> = st.query_map([kind], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<core::result::Result<_, _>>()?;
    rows.into_iter().map(|(key, c, d, sealed)| open_whole(sealer, kind, &key, id_of(c, &d)?, &sealed)).collect()
}

/// The whole op at `(kind, key)`.
pub(crate) fn whole_op(conn: &Connection, sealer: &ColumnSealer, kind: u8, key: &[u8]) -> Result<Option<SyncOp>> {
    type Row = (i64, Vec<u8>, Vec<u8>);
    let row: Option<Row> =
        conn.query_row("SELECT counter, device_id, body_sealed FROM sync_lww WHERE kind = ?1 AND key = ?2", params![kind, key], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?))).optional()?;
    row.map(|(c, d, sealed)| open_whole(sealer, kind, key, id_of(c, &d)?, &sealed)).transpose()
}

/// Stores `op` with its id, as a link or a backup brings it: the row that it had there, for a store
/// that has none at its key. A `Mark` counts as stored now.
pub(crate) fn put_whole_in(tx: &Transaction<'_>, sealing: &mut Sealing<'_>, op: &SyncOp, now_ms: u64) -> Result<()> {
    let key = whole_op_key(op).ok_or(IdentityError::InvalidInput("sync op kind"))?;
    let sealed = seal_whole(sealing, &key, op)?;
    let (blocked_ms, source) = match &op.body {
        SyncBody::Block(b) => (Some(i64::try_from(b.blocked_ms).map_err(|_| IdentityError::InvalidInput("blocked_ms"))?), Some(b.source)),
        _ => (None, None),
    };
    let stored_ms = matches!(op.body, SyncBody::Mark { .. }).then(|| i64::try_from(now_ms).unwrap_or(i64::MAX));
    tx.execute(
        "INSERT INTO sync_lww (kind, key, counter, device_id, blocked_ms, source, body_sealed, stored_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![op.body.kind(), key, op.id.counter as i64, &op.id.device_id[..], blocked_ms, source, sealed, stored_ms],
    )?;
    Ok(())
}

/// Takes in an op that stands whole in a backup, beside what is here: the newer id wins at a key, as
/// among own devices, and what may not stand here doesn't. `false` if nothing changed.
pub(crate) fn merge_whole_in(tx: &Transaction<'_>, sealing: &mut Sealing<'_>, own: &Acc, op: &SyncOp, now_ms: u64) -> Result<bool> {
    let kind = op.body.kind();
    let key = whole_op_key(op).ok_or(IdentityError::InvalidInput("sync op kind"))?;
    if syncstore::names_own(&op.body, own) || !may_stand(tx, &op.body)? {
        return Ok(false);
    }
    let here = syncstore::lww_id(tx, kind, &key)?;
    if here.is_some_and(|h| h >= op.id) {
        return Ok(false);
    }
    tx.execute("DELETE FROM sync_lww WHERE kind = ?1 AND key = ?2", params![kind, key])?;
    put_whole_in(tx, sealing, op, now_ms)?;
    after_stored(tx, &op.body)?;
    Ok(true)
}

// ------------------------------------------------------------------------------- what is kept

/// `(account, at_ms, way, the start of by)` of a `Came`'s key.
fn split_came_key(key: &[u8]) -> Result<(Acc, u64, u8, u32)> {
    let bad = || IdentityError::Corrupt("sync_lww came key");
    let (a, rest) = key.split_at_checked(ACCOUNT_ID_LEN).ok_or_else(bad)?;
    let (at, rest) = rest.split_at_checked(8).ok_or_else(bad)?;
    let (way, by) = rest.split_first().ok_or_else(bad)?;
    let number = by.get(..4).ok_or_else(bad)?;
    Ok((arr(a, "sync_lww came key")?, u64::from_be_bytes(arr(at, "sync_lww came key")?), *way, u32::from_be_bytes(arr(number, "sync_lww came key")?)))
}

/// Whether a way is a key of the link, by its number on the wire.
fn by_key(way: u8) -> bool {
    matches!(way, 1 | 2)
}

/// Whether a personal link of this user stands.
pub fn personal_link(conn: &Connection) -> Result<bool> {
    Ok(conn.query_row("SELECT EXISTS (SELECT 1 FROM invite WHERE kind = 2 AND state = 1)", [], |r| r.get(0))?)
}

/// The accounts for which a `Came` and a `Mark` are kept, whatever the way: contacts that are proven (an
/// unproven one is on this device alone, and may lapse without a word), those of which a
/// `Block` is known here, standing or undone, itself or by the `Unblock` that names it
/// ([`crate::sync::BlockState::cut`]), and those whose removal isn't in `sync_gone` yet.
fn known_accounts(conn: &Connection) -> Result<BTreeSet<Acc>> {
    let mut out = BTreeSet::new();
    let mut st = conn.prepare("SELECT account_id FROM contact WHERE provisional = 0 UNION SELECT key FROM sync_lww WHERE kind IN (1, 4)")?;
    for a in st.query_map([], |r| r.get::<_, Vec<u8>>(0))? {
        out.insert(arr(&a?, "account_id")?);
    }
    let mut st = conn.prepare("SELECT kind, key, counter, device_id FROM sync_lww WHERE kind IN (5, 6)")?;
    let rows: Vec<(u8, Vec<u8>, i64, Vec<u8>)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<core::result::Result<_, _>>()?;
    for (kind, key, c, d) in rows {
        let (acc, named) = split_block_key(&key).ok_or(IdentityError::Corrupt("sync_lww block key"))?;
        if kind == sync_kind::BLOCK || named < id_of(c, &d)? {
            out.insert(acc);
        }
    }
    Ok(out)
}

fn known(conn: &Connection, account: &Acc) -> Result<bool> {
    let row: bool = conn.query_row(
        "SELECT EXISTS (SELECT 1 FROM contact WHERE account_id = ?1 AND provisional = 0) OR EXISTS (SELECT 1 FROM sync_lww WHERE kind IN (1, 4) AND key = ?1)",
        [&account[..]],
        |r| r.get(0),
    )?;
    Ok(row || syncstore::block_state(conn, account)?.cut().is_some())
}

/// Whether an op may have a row (module docs; layouts §4), beyond the rules for every kind. One that
/// may not leaves none, so the repair brings it again.
/// - `Came`, `Mark`: only for an account of which something is known.
/// - `BlockedBy`: "it stands" never comes after "it's over": a device that was away and hears its
///   notice late would write it with a higher id.
pub(crate) fn may_stand(conn: &Connection, body: &SyncBody) -> Result<bool> {
    Ok(match body {
        SyncBody::Came { account_id, way, .. } => {
            let key = matches!(way, hp_wire::sync::Way::Given { .. } | hp_wire::sync::Way::Public { .. });
            known(conn, account_id)? || (key && personal_link(conn)?)
        }
        SyncBody::Mark { account_id, .. } => known(conn, account_id)?,
        SyncBody::BlockedBy { account_id, s_id, state: BlockedState::Stands(_), .. } => {
            !conn.query_row("SELECT EXISTS (SELECT 1 FROM sync_lww WHERE kind = ?1 AND key = ?2)", params![sync_kind::BLOCKED_BY, blocked_by_key(account_id, s_id, 2)], |r| r.get(0))?
        }
        _ => true,
    })
}

fn blocked_by_key(account: &Acc, s_id: &[u8; 8], state: u8) -> Vec<u8> {
    [&account[..], &s_id[..], &[state][..]].concat()
}

/// What a row that was just stored takes with it.
pub(crate) fn after_stored(tx: &Transaction<'_>, body: &SyncBody) -> Result<()> {
    match body {
        SyncBody::BlockedBy { account_id, s_id, state: BlockedState::Ended, .. } => {
            tx.execute("DELETE FROM sync_lww WHERE kind = ?1 AND key = ?2", params![sync_kind::BLOCKED_BY, blocked_by_key(account_id, s_id, 1)])?;
        }
        SyncBody::Came { .. } => {
            let rows: i64 = tx.query_row("SELECT count(*) FROM sync_lww WHERE kind = ?1", [sync_kind::CAME], |r| r.get(0))?;
            if rows > CAME_KEPT_MAX as i64 {
                tidy_in(tx)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Deletes the `Came` and `Mark` rows that nothing keeps any more (module docs). On all own devices the
/// same rows are left once they hold the same others. A row can lose what keeps it only when removals
/// shrink ([`syncstore::shrink`]) or a personal link ends, so this runs then.
pub(crate) fn tidy_in(tx: &Transaction<'_>) -> Result<()> {
    let mut st = tx.prepare("SELECT kind, key FROM sync_lww WHERE kind IN (?1, ?2)")?;
    let rows: Vec<(u8, Vec<u8>)> = st.query_map([sync_kind::CAME, sync_kind::MARK], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<core::result::Result<_, _>>()?;
    drop(st);
    if rows.is_empty() {
        return Ok(());
    }
    let (known, link) = (known_accounts(tx)?, personal_link(tx)?);
    let mut only_key: Vec<(u64, Vec<u8>)> = Vec::new();
    let mut gone: Vec<(u8, Vec<u8>)> = Vec::new();
    for (kind, key) in rows {
        let acc: Acc = arr(key.get(..ACCOUNT_ID_LEN).unwrap_or_default(), "sync key")?;
        if known.contains(&acc) {
            continue;
        }
        if kind == sync_kind::CAME && link {
            let (_, at, way, _) = split_came_key(&key)?;
            if by_key(way) {
                only_key.push((at, key));
                continue;
            }
        }
        gone.push((kind, key));
    }
    only_key.sort_unstable();
    only_key.truncate(only_key.len().saturating_sub(CAME_KEPT_MAX));
    gone.extend(only_key.into_iter().map(|(_, key)| (sync_kind::CAME, key)));
    for (kind, key) in gone {
        tx.execute("DELETE FROM sync_lww WHERE kind = ?1 AND key = ?2", params![kind, key])?;
    }
    Ok(())
}

/// `account` is a contact on every own device from now on (its `ContactAdded` was made or came): what
/// this device said of how it came in and of its marks waits for them again, since one that heard it
/// before the contact dropped it.
pub(crate) fn say_again_in(tx: &Transaction<'_>, own: &OwnDevices, account: &Acc) -> Result<()> {
    for d in own.others() {
        tx.execute(
            "INSERT OR IGNORE INTO sync_pending (to_device, kind, key) \
             SELECT ?1, kind, key FROM sync_lww WHERE kind IN (?2, ?3) AND substr(key, 1, 32) = ?4 AND device_id = ?5",
            params![&d[..], sync_kind::CAME, sync_kind::MARK, &account[..], &own.device[..]],
        )?;
    }
    Ok(())
}

// ------------------------------------------------------------------------------------ the door

/// What the door is worked out from.
#[derive(Debug, Default)]
struct Facts {
    came: Vec<Came>,
    blocked: Vec<Blocked>,
    opened: Vec<Opened>,
}

impl Facts {
    fn read(conn: &Connection, sealer: &ColumnSealer) -> Result<Self> {
        let mut out = Self::default();
        let mut standing: BTreeSet<Acc> = BTreeSet::new();
        for op in whole_ops(conn, sealer, sync_kind::BLOCK)? {
            let SyncBody::Block(b) = op.body else { continue };
            if syncstore::block_state(conn, &b.account_id)?.live().any(|l| *l == op.id) {
                standing.insert(b.account_id);
                out.blocked.push(Blocked { id: op.id, at_ms: b.blocked_ms, who: b.account_id, again: b.again });
            }
        }
        if standing.is_empty() {
            return Ok(out);
        }
        for op in whole_ops(conn, sealer, sync_kind::DOOR_OPENED)? {
            let SyncBody::DoorOpened { group, .. } = op.body else { continue };
            out.opened.push(Opened { id: op.id, group: (group != [0; 32]).then_some(group) });
        }
        let by_hand = made_public(conn, sealer)?;
        let mut st = conn.prepare("SELECT key FROM sync_lww WHERE kind = ?1 ORDER BY key")?;
        let keys: Vec<Vec<u8>> = st.query_map([sync_kind::CAME], |r| r.get(0))?.collect::<core::result::Result<_, _>>()?;
        for key in keys {
            let who = split_came_key(&key)?.0;
            // only how a blocked account came says anything to the door
            if !standing.contains(&who) {
                continue;
            }
            let Some(SyncOp { id, body: SyncBody::Came { at_ms, way, .. } }) = whole_op(conn, sealer, sync_kind::CAME, &key)? else { continue };
            out.came.push(Came { id, at_ms, who, way: door_way(&way, &by_hand) });
        }
        Ok(out)
    }
}

/// The way as the door knows it. A given copy that the user made public counts as a public one.
fn door_way(way: &hp_wire::sync::Way, by_hand: &BTreeSet<u32>) -> door::Way {
    use hp_wire::sync::Way;
    match way {
        Way::Given { number } if by_hand.contains(&(number & NUMBER)) => door::Way::Public(number & NUMBER),
        Way::Given { number } => door::Way::Given(number & NUMBER),
        Way::Public { number } => door::Way::Public(number & NUMBER),
        Way::Group { group } => door::Way::Group(*group),
        Way::Friend { friend, .. } => door::Way::Friend(*friend),
    }
}

/// The given copies that the user has made public.
fn made_public(conn: &Connection, sealer: &ColumnSealer) -> Result<BTreeSet<u32>> {
    let mut out = BTreeSet::new();
    for op in whole_ops(conn, sealer, sync_kind::LINK_SHARED)? {
        if let SyncBody::LinkShared(l) = op.body
            && l.public
            && l.number & NUMBER == l.number
        {
            out.insert(l.number);
        }
    }
    Ok(out)
}

/// The way in of a real key ([`crate::invitekey`]), as the door has to be asked about it.
pub fn way_of_key(store: &Store, key: &crate::invitekey::InviteKey) -> Result<door::Way> {
    Ok(match key.way() {
        door::Way::Given(n) if made_public(store.conn(), store.sealer())?.contains(&n) => door::Way::Public(n),
        way => way,
    })
}

/// The door as this device knows it, now by its own clock.
pub fn door(store: &Store, now_ms: u64) -> Result<Door> {
    let f = Facts::read(store.conn(), store.sealer())?;
    Ok(Door::work_out(&f.came, &f.blocked, &f.opened, now_ms))
}

/// The number of every copy that this device knows, of this link or of one before it. A new copy never
/// gets one of them, whatever the kind of either.
pub(crate) fn numbers_known(conn: &Connection) -> Result<BTreeSet<u32>> {
    let mut out = BTreeSet::new();
    let mut st = conn.prepare("SELECT kind, key FROM sync_lww WHERE kind IN (?1, ?2)")?;
    let rows: Vec<(u8, Vec<u8>)> = st.query_map([sync_kind::CAME, sync_kind::LINK_SHARED], |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<core::result::Result<_, _>>()?;
    for (kind, key) in rows {
        if kind == sync_kind::LINK_SHARED {
            out.insert(u32::from_be_bytes(arr(&key, "sync key")?) & NUMBER);
        } else {
            let (_, _, way, number) = split_came_key(&key)?;
            if by_key(way) {
                out.insert(number & NUMBER);
            }
        }
    }
    Ok(out)
}

// ----------------------------------------------------------------------------- making the ops

/// The length of one way in `contact.came`.
const CAME_LEN: usize = 8 + 8 + WAY_LEN;

/// `contact` came in here at `now_ms` by `way`, in the transaction that makes it a contact and after its
/// row. The own other devices hear of it once the account is proven ([`say_ways_in`]): before that the
/// contact is on this device alone, under an id of its own, and anybody can claim to be anybody.
///
/// **The op's counter is the highest that this device (`device`) knows now.** Rule 3 of the door goes by it:
/// whoever came here before a word was heard has a lower one. With the counter of when it's said, four people
/// who came together and are blocked one after the other would shut the door for 60 days (orch, 8237528574).
pub(crate) fn came_in(tx: &Transaction<'_>, device: Dev, contact: &Acc, way: hp_wire::sync::Way, now_ms: u64) -> Result<()> {
    let heard = syncstore::heard_by_now(tx, device)?;
    let entry = [&now_ms.to_be_bytes()[..], &heard.to_be_bytes()[..], &way.encode()?[..]].concat();
    let n = tx.execute("UPDATE contact SET came = CAST(coalesce(came, x'') || ?2 AS BLOB) WHERE account_id = ?1", params![&contact[..], entry])?;
    if n == 0 {
        return Err(IdentityError::InvalidInput("came in without a contact"));
    }
    Ok(())
}

/// [`came_in`] and [`say_ways_in`] in a transaction of their own.
pub fn came(store: &mut Store, account: &Account, contact: &Acc, way: hp_wire::sync::Way, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<()> {
    txn(store, |tx, sealer| {
        came_in(tx, account.device.device_id, contact, way, now_ms)?;
        say_ways_in(tx, sealer, rng, account, now_ms).map(|_| ())
    })
}

/// Makes the `Came` ops of contacts that are proven by now. The driver calls it after claims were
/// settled and at its start: a stop in between only leaves it for later. How many were made.
pub fn say_ways(store: &mut Store, account: &Account, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<usize> {
    let due: bool = store.conn().query_row("SELECT EXISTS (SELECT 1 FROM contact WHERE provisional = 0 AND came IS NOT NULL)", [], |r| r.get(0))?;
    if !due {
        return Ok(0);
    }
    txn(store, |tx, sealer| say_ways_in(tx, sealer, rng, account, now_ms))
}

fn say_ways_in(tx: &Transaction<'_>, sealer: &ColumnSealer, rng: &mut dyn CryptoRng, account: &Account, now_ms: u64) -> Result<usize> {
    let rows = ways_of(tx, "provisional = 0", None)?;
    let own = OwnDevices::load_conn(tx, account)?;
    let mut made = 0;
    for (who, ways) in rows {
        tx.execute("UPDATE contact SET came = NULL WHERE account_id = ?1", [&who[..]])?;
        made += make_ways(tx, sealer, rng, &own, &who, &ways, now_ms)?;
    }
    Ok(made)
}

/// The ways in `contact.came` of the contacts that `which` names; `arg` is its `?1`, if it has one.
fn ways_of(conn: &Connection, which: &str, arg: Option<&Acc>) -> Result<Vec<(Acc, Vec<u8>)>> {
    let mut st = conn.prepare(&format!("SELECT account_id, came FROM contact WHERE came IS NOT NULL AND ({which}) ORDER BY account_id"))?;
    let rows: Vec<(Vec<u8>, Vec<u8>)> = st.query_map(hp_store::sql::params_from_iter(arg.map(|a| &a[..])), |r| Ok((r.get(0)?, r.get(1)?)))?.collect::<core::result::Result<_, _>>()?;
    rows.into_iter().map(|(a, w)| Ok((arr(&a, "account_id")?, w))).collect()
}

/// A `Came` of `who` for each entry of `ways`, with the counter that was noted with it. One that doesn't stand
/// is left out: two who claimed this account in the same millisecond by the same way have one `Came`.
/// It's no error, since that would undo the block that it comes with. How many stand.
fn make_ways(tx: &Transaction<'_>, sealer: &ColumnSealer, rng: &mut dyn CryptoRng, own: &OwnDevices, who: &Acc, ways: &[u8], now_ms: u64) -> Result<usize> {
    let (entries, rest) = ways.as_chunks::<CAME_LEN>();
    if !rest.is_empty() {
        return Err(IdentityError::Corrupt("contact.came"));
    }
    let mut stand = 0;
    for e in entries {
        let (at, rest) = e.split_at(8);
        let (counter, way) = rest.split_at(8);
        let way = hp_wire::sync::Way::decode(&arr(way, "contact.came")?).map_err(|_| IdentityError::Corrupt("contact.came"))?;
        let id = OpId { counter: u64::from_be_bytes(arr(counter, "contact.came")?), device_id: own.device };
        let op = SyncOp { id, body: SyncBody::Came { account_id: *who, at_ms: u64::from_be_bytes(arr(at, "contact.came")?), way } };
        stand += usize::from(syncstore::put_op_in(tx, sealer, rng, own, &op, now_ms)?);
    }
    Ok(stand)
}

/// The ways that no `Came` tells yet of an account that is being blocked: its own, and those of whoever
/// claims to be it and has not proven it. They are read before the block takes the contacts away, and
/// said right after it ([`say_blocked_ways`]): what they came by is dead with the rest.
pub(crate) fn ways_at_block(tx: &Transaction<'_>, who: &Acc) -> Result<Vec<u8>> {
    Ok(ways_of(tx, "account_id = ?1 OR claimed_account_id = ?1", Some(who))?.into_iter().flat_map(|(_, w)| w).collect())
}

pub(crate) fn say_blocked_ways(tx: &Transaction<'_>, sealer: &ColumnSealer, rng: &mut dyn CryptoRng, own: &OwnDevices, who: &Acc, ways: &[u8], now_ms: u64) -> Result<()> {
    make_ways(tx, sealer, rng, own, who, ways, now_ms).map(|_| ())
}

/// Device `device` of `who` says these marks of itself (`MARKS`, spec §3.2). They go to the own other
/// devices if they're new, at once the first time and then at most once in `MARK_EVERY`: a contact's
/// device could else say other ones each minute. Whether an op was made; none for an account that is
/// no contact.
pub fn note_marks(store: &mut Store, account: &Account, who: &Acc, device: &Dev, marks: Marks, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<bool> {
    let own = OwnDevices::load(store, account)?;
    txn(store, |tx, sealer| {
        let key = [&who[..], &device[..]].concat();
        if let Some(SyncOp { body: SyncBody::Mark { marks: held, .. }, .. }) = whole_op(tx, sealer, sync_kind::MARK, &key)? {
            let stored: i64 = tx.query_row("SELECT stored_ms FROM sync_lww WHERE kind = ?1 AND key = ?2", params![sync_kind::MARK, key], |r| r.get(0))?;
            if held == marks || !due(stored.max(0) as u64, MARK_EVERY.as_millis() as u64, now_ms) {
                return Ok(false);
            }
        }
        if !known(tx, who)? {
            return Ok(false);
        }
        syncstore::make_op_in(tx, sealer, rng, None, &own, SyncBody::Mark { account_id: *who, device_id: *device, marks }, now_ms)?;
        Ok(true)
    })
}

/// The marks that `who`'s devices have said, for their places in the list once they're blocked.
pub fn marks_of(store: &Store, who: &Acc) -> Result<BTreeSet<Mark>> {
    let mut out = BTreeSet::new();
    for op in whole_ops(store.conn(), store.sealer(), sync_kind::MARK)? {
        if let SyncBody::Mark { account_id, marks, .. } = op.body
            && account_id == *who
        {
            out.extend(marks.marks().iter().copied());
        }
    }
    Ok(out)
}

/// The user has answered contact `who` (wrote, called, or tapped that it's fine): nothing is held back
/// any more. Whether that was new.
pub fn answered(store: &mut Store, hk: &SyncHashKey, account: &Account, who: &Acc, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<bool> {
    let own = OwnDevices::load(store, account)?;
    txn(store, |tx, sealer| {
        if tx.execute("UPDATE contact SET unanswered = 0 WHERE account_id = ?1 AND unanswered = 1", [&who[..]])? == 0 {
            return Ok(false);
        }
        // before its `ContactAdded` is made there's nothing to say: that one will have it
        if syncstore::has_row(tx, sync_kind::CONTACT_ADDED, who)? {
            syncstore::make_op_in(tx, sealer, rng, Some(hk), &own, SyncBody::Answered { account_id: *who }, now_ms)?;
        }
        Ok(true)
    })
}

/// "Open now", or with a group "Let members write to me again". Its id is above that of every word that
/// this device has heard, and so it ends them, whatever any clock shows.
pub fn open_door(store: &mut Store, account: &Account, group: Option<[u8; 32]>, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<()> {
    let own = OwnDevices::load(store, account)?;
    txn(store, |tx, sealer| {
        syncstore::make_op_in(tx, sealer, rng, None, &own, SyncBody::DoorOpened { group: group.unwrap_or_default(), at_ms: now_ms }, now_ms)?;
        Ok(())
    })
}

/// `who` has blocked this user (`secret`), or it's over (`None`), for the block with the id `s_id`.
/// Whether that was news here.
pub fn blocked_by(store: &mut Store, account: &Account, who: &Acc, s_id: &[u8; 8], secret: Option<SecretKey32>, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<bool> {
    let own = OwnDevices::load(store, account)?;
    txn(store, |tx, sealer| {
        let held = |state: u8| -> Result<bool> { syncstore::has_row(tx, sync_kind::BLOCKED_BY, &blocked_by_key(who, s_id, state)) };
        if held(2)? || (secret.is_some() && held(1)?) {
            return Ok(false);
        }
        let state = secret.map_or(BlockedState::Ended, BlockedState::Stands);
        let day = u32::try_from(now_ms / DAY_MS).unwrap_or(u32::MAX);
        syncstore::make_op_in(tx, sealer, rng, None, &own, SyncBody::BlockedBy { account_id: *who, s_id: *s_id, day, state }, now_ms)?;
        Ok(true)
    })
}

/// A block of an account by somebody else that stands, as this user's devices know it.
#[derive(Debug)]
pub struct StandingBlock {
    pub by: Acc,
    pub s_id: [u8; 8],
    pub day: u32,
    pub secret: SecretKey32,
}

/// Who has blocked this user: the blocks that stand.
pub fn blocked_by_whom(store: &Store) -> Result<Vec<StandingBlock>> {
    let ops = whole_ops(store.conn(), store.sealer(), sync_kind::BLOCKED_BY)?;
    Ok(ops
        .into_iter()
        .filter_map(|op| match op.body {
            SyncBody::BlockedBy { account_id, s_id, day, state: BlockedState::Stands(secret) } => Some(StandingBlock { by: account_id, s_id, day, secret }),
            _ => None,
        })
        .collect())
}

// -------------------------------------------------------------------------- a copy of the link

/// What the user says of a copy of their link. The app fills in most of it.
#[derive(Clone, PartialEq, Eq)]
pub struct LinkCopy {
    pub kind: InviteKeyKind,
    pub to: SharedTo,
    /// The app through which it went.
    pub app: String,
    pub note: String,
}

impl Default for LinkCopy {
    fn default() -> Self {
        Self { kind: InviteKeyKind::Given, to: SharedTo::Unknown, app: String::new(), note: String::new() }
    }
}

/// Draws a key for a copy of the link `link` whose secret is `secret`, and notes the copy.
pub(crate) fn copy_in(tx: &Transaction<'_>, sealer: &ColumnSealer, rng: &mut dyn CryptoRng, link: &[u8; TAG_LEN], secret: &SecretBytes<32>, copy: &LinkCopy, now_ms: u64) -> Result<LinkWord> {
    let known = numbers_known(tx)?;
    let key = InviteKey::draw(copy.kind, |w| matches!(w, door::Way::Given(n) | door::Way::Public(n) if known.contains(&n)), rng);
    let word = LinkWord { word: Word { kind: WordKind::Key, word: key.word(secret) }, tag: key.tag(secret) };
    if let Some(own) = OwnDevices::load_here(tx)? {
        let public = copy.kind == InviteKeyKind::Public;
        let said = LinkShared {
            number: u32::from(public) << 30 | key.number(),
            link: *link,
            shared_ms: now_ms,
            public,
            to: copy.to,
            app: UserText(copy.app.clone().into_bytes()),
            note: UserText(copy.note.clone().into_bytes()),
        };
        syncstore::make_op_in(tx, sealer, rng, None, &own, SyncBody::LinkShared(said), now_ms)?;
    }
    Ok(word)
}

// --------------------------------------------------------------------------------- the block

/// What a block says beyond whom it blocks.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HowBlocked {
    /// "This is Tom": an account that is blocked already and is the same person.
    pub same_as: Option<Acc>,
    /// It's somebody who was blocked before and came back.
    pub again: bool,
    /// The devices for which a notice was made here ([`BLOCK_TOLD_DEVICES`] at most).
    pub told: Vec<Dev>,
}

/// The body of a `Block` made here, with the secret of the person that it is, if a block of them stands,
/// and else with a new one.
pub(crate) fn block_body(conn: &Connection, sealer: &ColumnSealer, rng: &mut dyn CryptoRng, who: &Acc, source: u8, how: &HowBlocked, now_ms: u64) -> Result<SyncBody> {
    let standing = |acc: &Acc| -> Result<Option<SecretKey32>> {
        let Some(id) = syncstore::block_state(conn, acc)?.newest_live() else { return Ok(None) };
        Ok(match whole_op(conn, sealer, sync_kind::BLOCK, &hp_wire::sync::block_key(acc, &id))?.map(|o| o.body) {
            Some(SyncBody::Block(b)) => Some(b.secret),
            _ => None,
        })
    };
    let secret = match (&how.same_as, standing(who)?) {
        (Some(p), _) => standing(p)?.ok_or(IdentityError::InvalidInput("no block of that person stands"))?,
        (None, Some(s)) => s,
        (None, None) => {
            let mut b = Zeroizing::new([0u8; 32]);
            rng.fill_bytes(&mut b[..]);
            SecretKey32::from_bytes(*b)
        }
    };
    let mut told = how.told.clone();
    told.sort_unstable();
    told.dedup();
    if told.len() > BLOCK_TOLD_DEVICES || told.first() == Some(&[0; DEVICE_ID_LEN]) {
        return Err(IdentityError::InvalidInput("devices told of a block"));
    }
    Ok(SyncBody::Block(BlockOp { account_id: *who, blocked_ms: now_ms, source, again: how.again, secret, told }))
}

// ------------------------------------------------------------------------------ the list

/// The list behind the link as the own devices share it. `None` until a personal link is made.
pub fn door_places(store: &Store) -> Result<Option<DoorPlaces>> {
    door_places_in(store.conn(), store.sealer())
}

fn door_places_in(conn: &Connection, sealer: &ColumnSealer) -> Result<Option<DoorPlaces>> {
    Ok(whole_op(conn, sealer, sync_kind::DOOR_LIST, &[0])?.and_then(|o| match o.body {
        SyncBody::DoorList(p) => Some(p),
        _ => None,
    }))
}

/// The marks of the list, as they stand in the link's bundle; a list is made up when there's none.
pub(crate) fn mark_list_in(tx: &Transaction<'_>, sealer: &ColumnSealer, rng: &mut dyn CryptoRng, own: Option<&OwnDevices>, now_ms: u64) -> Result<MarkList> {
    let places = match door_places_in(tx, sealer)? {
        Some(p) => p,
        None => {
            let p = made_up(rng, now_ms)?;
            if let Some(own) = own {
                syncstore::make_op_in(tx, sealer, rng, None, own, SyncBody::DoorList(p.clone()), now_ms)?;
            }
            p
        }
    };
    let mut marks = Box::new([[0u8; MARK_LEN]; MARK_SLOTS]);
    for (m, (mark, _)) in marks.iter_mut().zip(places.places()) {
        *m = *mark;
    }
    Ok(MarkList::new(marks)?)
}

/// A list of nothing but made-up marks. Their places end on days drawn over the whole life of a place,
/// so from the first day on they go one by one, as real ones will.
fn made_up(rng: &mut dyn CryptoRng, now_ms: u64) -> Result<DoorPlaces> {
    let today = u32::try_from(now_ms / DAY_MS).unwrap_or(u32::MAX);
    let mut marks: BTreeMap<Mark, u32> = BTreeMap::new();
    while marks.len() < MARK_SLOTS {
        let (mut m, mut d) = ([0u8; MARK_LEN], [0u8; 8]);
        rng.fill_bytes(&mut m);
        rng.fill_bytes(&mut d);
        let days = (u64::from_be_bytes(d) % u64::from(PLACE_DAYS)) as u32;
        marks.insert(m, today.saturating_add(1 + days));
    }
    let mut places = Box::new([([0u8; MARK_LEN], 0u32); MARK_SLOTS]);
    for (p, m) in places.iter_mut().zip(marks) {
        *p = m;
    }
    Ok(DoorPlaces::new(places)?)
}
