//! The account-state backup of M4 §6.6 (HLD §5.5): the blocklist, the own address key set and the
//! contact list, sealed under `backup_key` and parked at the device's anchors on the recovery tag
//! of the current week (P2: the tag rotates weekly, it is never a lifetime pseudonym). A device
//! restored from the phrase derives the same keys, looks up the recent weeks' tags and restores
//! the blocklist (the other fields wait for M5).

use std::collections::BTreeSet;

use hp_crypto::labels::{IDENTITY_BACKUP_PIECE, NET_RECOVERY_BACKUP, NET_RECOVERY_TAG};
use hp_crypto::ratchet::{aead_open, aead_seal};
use hp_crypto::{derive_key, keyed_hash, SecretBytes};
use hp_store::sql::params;
use hp_store::Store;
use hp_wire::backup::{AccountBackupV2, BackupBlock, BackupContact, BackupInvitePrekey, BackupPiece, BACKUP_V2_VERSION};
use hp_wire::devrecord::{InviteRow, MailboxOwn, Setting, UserText};
use hp_wire::sync::{sync_kind, whole_op_key, SyncBody};
use hp_wire::consts::{BACKUP_FULL_REPOST, BACKUP_PIECE_MAX, BACKUP_PIECES_MAX, BACKUP_V2_MAX, KEY_ROTATION_BATCH, RECOVERY_LOOKBACK_WEEKS};
use rand_core::CryptoRng;
use zeroize::{Zeroize, Zeroizing};

use crate::account::Account;
use crate::blockstore;
use crate::error::IdentityError;
use crate::keys::backup_key;
use crate::Result;

const VERSION: u8 = 1;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
/// The largest plaintext whose sealed form is as long as a piece at most (`BACKUP_PIECE_MAX`).
pub const PLAIN_MAX: usize = BACKUP_PIECE_MAX - NONCE_LEN - TAG_LEN;

/// The backup week of a time: whole weeks since the Unix epoch, starting on Mondays (the epoch was
/// a Thursday). Provisional reading of P2's "ISO week": a week count does not wrap at the year.
pub fn week_of(now_ms: u64) -> u32 {
    u32::try_from((now_ms / 86_400_000 + 3) / 7).unwrap_or(u32::MAX)
}

/// The keys of the backup, derived from the root seed. Holds secrets: neither `Clone` nor `Debug`.
pub struct RecoveryKeys {
    backup_key: SecretBytes<32>,
    tag_key: SecretBytes<32>,
    piece_key: SecretBytes<32>,
}

impl RecoveryKeys {
    pub fn derive(root_seed: &SecretBytes<32>) -> Self {
        Self {
            backup_key: backup_key(root_seed),
            tag_key: derive_key(&NET_RECOVERY_TAG, root_seed.expose_secret()),
            piece_key: derive_key(&IDENTITY_BACKUP_PIECE, root_seed.expose_secret()),
        }
    }

    /// `piece_tag(week, i) = keyed_hash(derive_key(IDENTITY_BACKUP_PIECE, root_seed), week_be4 ‖
    /// u8(i))[..8]` (M5a §6.1). Another label from the version 1 recovery tag, so the two never
    /// collide.
    pub fn piece_tag(&self, week: u32, index: u8) -> [u8; 8] {
        let mut m = [0u8; 5];
        m[..4].copy_from_slice(&week.to_be_bytes());
        m[4] = index;
        let h = keyed_hash(&self.piece_key, &m);
        let mut t = [0u8; 8];
        t.copy_from_slice(&h[..8]);
        t
    }

    /// The tags of a week's `count` pieces, piece 0 first (a weekly retag's `piece_tags`).
    pub fn piece_tags(&self, week: u32, count: usize) -> Result<Vec<[u8; 8]>> {
        if count == 0 || count > BACKUP_PIECES_MAX {
            return Err(IdentityError::InvalidInput("backup piece count"));
        }
        Ok((0..count).map(|i| self.piece_tag(week, i as u8)).collect())
    }

    /// `recovery_tag(w)`: the first 8 bytes of `keyed_hash(tag_key, w_be4)`, with `tag_key` from
    /// the root seed (a two-step form of P2's `KDF(root_seed, LABEL ‖ w_be4)`, so the root seed
    /// need not stay in memory).
    pub fn tag(&self, week: u32) -> [u8; 8] {
        let h = keyed_hash(&self.tag_key, &week.to_be_bytes());
        let mut t = [0u8; 8];
        t.copy_from_slice(&h[..8]);
        t
    }

    /// The tags a restoring device looks up: this week first, then `RECOVERY_LOOKBACK_WEEKS - 1`
    /// earlier ones.
    pub fn lookback_tags(&self, now_ms: u64) -> Vec<[u8; 8]> {
        let w = week_of(now_ms);
        (0..RECOVERY_LOOKBACK_WEEKS).map(|k| self.tag(w.saturating_sub(k))).collect()
    }

    fn ad(tag: &[u8; 8]) -> Vec<u8> {
        let mut ad = NET_RECOVERY_BACKUP.as_str().as_bytes().to_vec();
        ad.extend_from_slice(tag);
        ad
    }

    /// `nonce ‖ ChaCha20-Poly1305(backup_key, nonce, label ‖ tag, plaintext)`; a random nonce per
    /// weekly post.
    pub fn seal(&self, tag: &[u8; 8], plaintext: &[u8], rng: &mut dyn CryptoRng) -> Vec<u8> {
        let mut nonce = [0u8; NONCE_LEN];
        rng.fill_bytes(&mut nonce);
        let mut out = nonce.to_vec();
        out.extend_from_slice(&aead_seal(&self.backup_key, &nonce, &Self::ad(tag), plaintext));
        out
    }

    /// Opens a sealed backup for `tag`; `None` if it is not one (an invite bundle, another account's).
    pub fn open(&self, tag: &[u8; 8], sealed: &[u8]) -> Option<Vec<u8>> {
        let nonce: [u8; NONCE_LEN] = sealed.get(..NONCE_LEN)?.try_into().ok()?;
        aead_open(&self.backup_key, &nonce, &Self::ad(tag), sealed.get(NONCE_LEN..)?).ok()
    }

    /// The associated data of a version 2 backup (M5a §6.1): `NET_RECOVERY_BACKUP ‖ 0x02 ‖
    /// account_id`. No week is in it, so a weekly retag keeps the blob readable; the version and
    /// the account are bound (no swap with a v1 blob or another account's).
    fn ad_v2(account_id: &[u8; 32]) -> Vec<u8> {
        let mut ad = NET_RECOVERY_BACKUP.as_str().as_bytes().to_vec();
        ad.push(BACKUP_V2_VERSION);
        ad.extend_from_slice(account_id);
        ad
    }

    /// Seals an encoded `AccountBackupV2`: `nonce ‖ ChaCha20-Poly1305(backup_key, nonce, ad_v2,
    /// plaintext)`, a random nonce per full post.
    pub fn seal_v2(&self, account_id: &[u8; 32], plaintext: &[u8], rng: &mut dyn CryptoRng) -> Vec<u8> {
        let mut nonce = [0u8; NONCE_LEN];
        rng.fill_bytes(&mut nonce);
        let mut out = Vec::with_capacity(NONCE_LEN + plaintext.len() + TAG_LEN);
        out.extend_from_slice(&nonce);
        out.extend_from_slice(&aead_seal(&self.backup_key, &nonce, &Self::ad_v2(account_id), plaintext));
        out
    }

    /// Opens a version 2 blob, whatever week's tags it was found under; `None` if it is not one.
    pub fn open_v2(&self, account_id: &[u8; 32], sealed: &[u8]) -> Option<Zeroizing<Vec<u8>>> {
        let nonce: [u8; NONCE_LEN] = sealed.get(..NONCE_LEN)?.try_into().ok()?;
        aead_open(&self.backup_key, &nonce, &Self::ad_v2(account_id), sealed.get(NONCE_LEN..)?).ok().map(Zeroizing::new)
    }
}

/// What a restore did with one version 2 blob (M5a §6.1, §6.3 step 1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum V2Offer {
    /// The first blob that opened: kept, and the restore starts from it at once.
    Kept,
    /// A higher `(seq, seq_device)`: it replaces the kept blob whole, so removals and unblocks in
    /// it win too.
    Replaced,
    /// Not newer than the kept blob (an older post, or the same one again): ignored.
    NotNewer,
    /// Not a valid blob, or made in a later week than the week whose tags it was found under: a
    /// mailbox moved it, so it is discarded.
    Discarded,
}

/// The restore's choice among version 2 blobs: by the post's order, never by the week of the tag
/// it was found under (M5a §6.1). A mailbox that kept an older blob and serves it under newer tags
/// loses to any higher `seq` from another mailbox. Actions the user takes after the restore are
/// the caller's, kept on top of whichever blob wins.
#[derive(Default)]
pub struct V2Restore {
    best: Option<AccountBackupV2>,
}

impl V2Restore {
    /// Offers one opened blob found under week `found_week`'s tags.
    pub fn offer(&mut self, found_week: u32, plaintext: &[u8]) -> V2Offer {
        let Ok(b) = AccountBackupV2::decode(plaintext) else { return V2Offer::Discarded };
        if b.made_week > found_week {
            return V2Offer::Discarded;
        }
        match &self.best {
            None => {
                self.best = Some(b);
                V2Offer::Kept
            }
            Some(cur) if (b.seq, b.seq_device) > (cur.seq, cur.seq_device) => {
                self.best = Some(b);
                V2Offer::Replaced
            }
            Some(_) => V2Offer::NotNewer,
        }
    }

    /// The blob the restore uses now.
    pub fn best(&self) -> Option<&AccountBackupV2> {
        self.best.as_ref()
    }
}

/// Makes the padded blob fit `BACKUP_V2_MAX` (M5a §6.2; M5c layouts §6). First go the `Came` rows of
/// accounts that are no contact and not blocked in it, the oldest first: nothing but the key of the link
/// keeps those. Then the least recently active contacts, each with its own `Came` rows, and they are
/// counted in `left_out`. `b.contacts` must be ordered newest-active first. Returns how many contacts
/// were dropped; an error if even no contacts do not fit.
pub fn fit_v2(b: &mut AccountBackupV2) -> Result<usize> {
    if b.padded_len() > BACKUP_V2_MAX {
        let of: BTreeSet<[u8; 32]> = b.contacts.iter().map(|c| c.account_id).chain(b.blocks.iter().map(|x| x.account_id)).collect();
        // the time and the key of each row that only the link's key keeps, the oldest first
        let mut spare: Vec<(u64, Vec<u8>, usize)> = Vec::new();
        for o in &b.ops {
            if let SyncBody::Came { account_id, at_ms, .. } = &o.body
                && !of.contains(account_id)
            {
                spare.push((*at_ms, whole_op_key(o).unwrap_or_default(), 2 + o.encoded_len()));
            }
        }
        spare.sort_unstable();
        let mut over = b.padded_len() - BACKUP_V2_MAX;
        let mut goes: BTreeSet<Vec<u8>> = BTreeSet::new();
        for (_, key, len) in spare {
            if over == 0 {
                break;
            }
            over = over.saturating_sub(len);
            goes.insert(key);
        }
        b.ops.retain(|o| o.body.kind() != sync_kind::CAME || whole_op_key(o).is_none_or(|k| !goes.contains(&k)));
    }
    let mut dropped = 0usize;
    while b.padded_len() > BACKUP_V2_MAX {
        let Some(c) = b.contacts.pop() else {
            return Err(IdentityError::InvalidInput("backup too large without contacts"));
        };
        if !b.blocks.iter().any(|x| x.account_id == c.account_id) {
            b.ops.retain(|o| !matches!(&o.body, SyncBody::Came { account_id, .. } if *account_id == c.account_id));
        }
        dropped += 1;
    }
    let add = u32::try_from(dropped).map_err(|_| IdentityError::InvalidInput("left out"))?;
    b.left_out = b.left_out.checked_add(add).ok_or(IdentityError::InvalidInput("left out"))?;
    Ok(dropped)
}

/// The last post to the mailboxes (`backup_state`, M5a §7.7).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LastPost {
    /// When the last full post was made.
    pub full_ms: u64,
    /// The week whose tags the pieces are under now (the full post's, or the last retag's).
    pub week: u32,
}

/// What the posting device does now (M5a §6.1).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PostAction {
    /// Post the backup in full, under this week's piece tags.
    Full,
    /// Send each mailbox `MailboxBackupRetag { from_week, to_week, .. }`.
    Retag { from_week: u32, to_week: u32 },
    /// The contents changed, but a full post was made less than `KEY_ROTATION_BATCH` ago: post
    /// when that has passed.
    Wait { until_ms: u64 },
    Nothing,
}

/// The posting rule of §6.1: a full post when the contents changed (at most one per
/// `KEY_ROTATION_BATCH`), when none was ever made, or `BACKUP_FULL_REPOST` after the last full
/// post; otherwise a retag when the week moved on; otherwise nothing.
pub fn post_action(last: Option<LastPost>, changed: bool, now_ms: u64) -> PostAction {
    let Some(last) = last else { return PostAction::Full };
    // a last post dated ahead of the clock (a clock that ran fast) counts as long ago
    if changed {
        let batch = KEY_ROTATION_BATCH.as_millis() as u64;
        return if crate::due::due(last.full_ms, batch, now_ms) { PostAction::Full } else { PostAction::Wait { until_ms: last.full_ms + batch } };
    }
    if crate::due::due(last.full_ms, BACKUP_FULL_REPOST.as_millis() as u64, now_ms) {
        return PostAction::Full;
    }
    let week = week_of(now_ms);
    if week > last.week {
        return PostAction::Retag { from_week: last.week, to_week: week };
    }
    PostAction::Nothing
}

/// A version 1 anchor copy adds its blocks to a version 2 restore only when it is from a later
/// week than the chosen blob's `made_week` (M5a §6.1, §6.3); blocks are only added by it, never
/// removed. With no version 2 blob, the version 1 copy is the restore, as in M4.
pub fn v1_adds_blocks(v1_week: u32, chosen_made_week: Option<u32>) -> bool {
    chosen_made_week.is_none_or(|w| v1_week > w)
}

/// The backup's contents. `own_aks` is secret: equality (not constant-time) exists for tests only
/// (M4 review fix 4).
#[cfg_attr(test, derive(PartialEq, Eq))]
pub struct Backup {
    /// Blocked accounts, most recently blocked first.
    pub blocked: Vec<[u8; 32]>,
    /// The own address key set with its `beacon_seed`, encoded (`OwnAddressKeySet::encode`,
    /// M5a §7.4). Secret.
    pub own_aks: Vec<u8>,
    pub contacts: Vec<[u8; 32]>,
}

impl Drop for Backup {
    fn drop(&mut self) {
        self.own_aks.zeroize();
    }
}

impl Backup {
    /// `version ‖ n_blocked u16 ‖ ids ‖ aks_len u16 ‖ aks ‖ n_contacts u16 ‖ ids`, within
    /// `PLAIN_MAX`: blocked accounts first (the reason for the backup), then contacts as room
    /// allows. Returns the encoding and how many contacts were left out.
    pub fn encode(&self) -> (Vec<u8>, usize) {
        let fixed = 1 + 2 + 2 + self.own_aks.len() + 2;
        let room = PLAIN_MAX.saturating_sub(fixed) / 32;
        let nb = self.blocked.len().min(room);
        let nc = self.contacts.len().min(room - nb);
        let mut v = Vec::with_capacity(fixed + 32 * (nb + nc));
        v.push(VERSION);
        v.extend_from_slice(&(nb as u16).to_be_bytes());
        for a in &self.blocked[..nb] {
            v.extend_from_slice(a);
        }
        v.extend_from_slice(&(self.own_aks.len() as u16).to_be_bytes());
        v.extend_from_slice(&self.own_aks);
        v.extend_from_slice(&(nc as u16).to_be_bytes());
        for a in &self.contacts[..nc] {
            v.extend_from_slice(a);
        }
        (v, self.contacts.len() - nc + (self.blocked.len() - nb))
    }

    /// Strict decoding: known version, lengths in range, no trailing bytes.
    pub fn decode(b: &[u8]) -> Result<Self> {
        let bad = || IdentityError::InvalidInput("backup");
        let mut r = b;
        let mut take = |n: usize| -> Result<&[u8]> {
            if r.len() < n {
                return Err(bad());
            }
            let (h, t) = r.split_at(n);
            r = t;
            Ok(h)
        };
        if take(1)?[0] != VERSION {
            return Err(bad());
        }
        let ids = |raw: &[u8]| -> Result<Vec<[u8; 32]>> {
            let (ids, rest) = raw.as_chunks::<32>();
            if !rest.is_empty() {
                return Err(bad());
            }
            Ok(ids.to_vec())
        };
        let nb = u16::from_be_bytes([take(1)?[0], take(1)?[0]]) as usize;
        let blocked = ids(take(nb * 32)?)?;
        let na = u16::from_be_bytes([take(1)?[0], take(1)?[0]]) as usize;
        let own_aks = take(na)?.to_vec();
        let nc = u16::from_be_bytes([take(1)?[0], take(1)?[0]]) as usize;
        let contacts = ids(take(nc * 32)?)?;
        if !r.is_empty() {
            return Err(bad());
        }
        Ok(Self { blocked, own_aks, contacts })
    }
}

/// The current contents of the backup for `account`.
pub fn contents(store: &Store, account: &Account) -> Result<Backup> {
    let ids = |sql: &str| -> Result<Vec<[u8; 32]>> {
        let mut st = store.conn().prepare(sql)?;
        let rows: Vec<Vec<u8>> = st.query_map([], |r| r.get(0))?.collect::<core::result::Result<_, _>>()?;
        Ok(rows.iter().filter_map(|v| <[u8; 32]>::try_from(v.as_slice()).ok()).collect())
    };
    let blocked = ids("SELECT account_id FROM blocklist ORDER BY blocked_ms DESC")?;
    let contacts = ids("SELECT account_id FROM contact WHERE provisional = 0 ORDER BY added_ms")?;
    // moved out whole, so no unwiped copy is left; `Backup` wipes it on drop
    let own_aks = core::mem::take(&mut *crate::account::own_aks_full(store, account)?.encode()?);
    Ok(Backup { blocked, own_aks, contacts })
}

// ------------------------------------------------------------------- version 2 (M5a §6.1–§6.3)

fn rows<T>(store: &Store, sql: &str, f: impl FnMut(&hp_store::sql::Row<'_>) -> core::result::Result<T, hp_store::sql::Error>) -> Result<Vec<T>> {
    let mut st = store.conn().prepare(sql)?;
    let it = st.query_map([], f)?;
    Ok(it.collect::<core::result::Result<_, _>>()?)
}

fn key32(b: &SecretBytes<32>) -> hp_wire::SecretKey32 {
    hp_wire::SecretKey32::from_bytes(*b.expose_secret())
}

fn arr32(v: &[u8], what: &'static str) -> Result<[u8; 32]> {
    <[u8; 32]>::try_from(v).map_err(|_| IdentityError::Corrupt(what))
}

/// SQL: a row of `message` that the user sees in the chat: a text, a reply, a text with a preview, and an
/// edit that stands in for a message that is not here. The others act on messages or on the contact; an
/// own key set goes to every contact at once. So how active a chat is hangs on these rows alone.
pub const SHOWN_ROW: &str = "(content_type IN (1, 2, 11) OR stand_in_for IS NOT NULL)";

/// The final contacts, newest-active first: the order of [`contents_v2`].
pub fn by_activity(store: &Store) -> Result<Vec<[u8; 32]>> {
    let sql = format!(
        "SELECT c.account_id FROM contact c WHERE c.provisional = 0 ORDER BY coalesce((SELECT max(m.received_ms) FROM message m JOIN conversation v ON m.conv_id = v.conv_id \
         WHERE v.peer_account_id = c.account_id AND {SHOWN_ROW}), c.added_ms) DESC, c.account_id"
    );
    rows(store, &sql, |r| r.get::<_, Vec<u8>>(0))?.iter().map(|a| arr32(a, "contact account_id")).collect()
}

/// The account-state backup, version 2, as the store holds it now (M5a §6.2), for a post whose
/// order is `(seq, seq_device)` (its own `BackupPosted` op) made at `now_ms`. Only what §6.2
/// lists:
/// - the own address key set, with its `beacon_seed`;
/// - every final contact, newest-active first (its conversation's last message that the user sees, else
///   when it was added; what goes to every contact by itself, like an own key set, makes none active): name, nickname, verified flag, newest address key set, device ids from its stored
///   manifest, `reintro_secret`. A contact with no address key set or no manifest yet (the
///   identity exchange has not finished) cannot be restored and is not in the blob; it is counted
///   in `left_out`, so the user is told it was not backed up (orch);
/// - the blocklist; the own mailbox assignments;
/// - **reusable** open invites with their prekey seeds. A single-use invite never goes, nor its
///   seeds: its secret exists on the device that made it only (§2.5, orch);
/// - the settings; `manifest_floor`.
///
/// Never: messages or any other history (message times only order the contacts), sessions,
/// device keys, `root_seed`. `fit_v2` then cuts the least active contacts if it is too large.
pub fn contents_v2(store: &Store, account: &Account, seq: u64, seq_device: [u8; 16], now_ms: u64) -> Result<AccountBackupV2> {
    let own_aks = crate::account::own_aks_full(store, account)?;
    // contacts, newest-active first
    type ContactCols = (Vec<u8>, String, Option<String>, i64, Option<Vec<u8>>, bool);
    let cs: Vec<ContactCols> = rows(
        store,
        &format!(
            "SELECT c.account_id, c.display_name, c.nickname, c.verified, c.reintro_secret_sealed, c.unanswered FROM contact c WHERE c.provisional = 0 \
             ORDER BY coalesce((SELECT max(m.received_ms) FROM message m JOIN conversation v ON m.conv_id = v.conv_id \
             WHERE v.peer_account_id = c.account_id AND {SHOWN_ROW}), c.added_ms) DESC, c.account_id"
        ),
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?)),
    )?;
    let mut contacts = Vec::with_capacity(cs.len());
    let mut left_out = 0u32;
    for (id, name, nick, verified, reintro, unanswered) in cs {
        let account_id = arr32(&id, "contact account_id")?;
        let (Some(aks), Some((m, _))) = (crate::account::current_aks(store, &account_id)?, crate::account::load_manifest(store, &account_id)?) else {
            left_out = left_out.saturating_add(1);
            continue;
        };
        let device_ids = m.devices.iter().map(|d| d.device_id).collect();
        let reintro_secret = match reintro {
            Some(s) => Some(key32(&store.sealer().open_array::<32>("contact", "reintro_secret_sealed", &account_id, &s)?)),
            None => None,
        };
        contacts.push(BackupContact { account_id, name: UserText(name.into_bytes()), nickname: UserText(nick.unwrap_or_default().into_bytes()), verified: verified != 0, aks, device_ids, reintro_secret, unanswered });
    }
    let (blocks, ops) = blocks_and_ops(store, &contacts)?;
    let mut mailboxes = Vec::new();
    for (slot, acc, key, state, asked) in rows(store, "SELECT slot, account_id, key_sealed, state, asked_ms FROM mailbox_own ORDER BY slot", |r| {
        Ok((r.get::<_, u8>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, Vec<u8>>(2)?, r.get::<_, u8>(3)?, r.get::<_, i64>(4)?))
    })? {
        let key = key32(&store.sealer().open_array::<32>("mailbox_own", "key_sealed", &[slot], &key)?);
        mailboxes.push(MailboxOwn { slot, account_id: arr32(&acc, "mailbox account_id")?, key, state, asked_ms: asked.max(0) as u64, listen_until_epoch: None });
    }
    // reusable open invites only, with their prekey seeds
    let mut invites = Vec::new();
    let mut invite_prekeys = Vec::new();
    type InviteCols = (i64, Vec<u8>, Vec<u8>, Option<Vec<u8>>, Option<String>, i64, i64, u8, u8, Option<Vec<u8>>, Option<Vec<u8>>);
    let iv: Vec<InviteCols> = rows(
        store,
        "SELECT invite_id, seed_sealed, invite_tag, access_key_sealed, label, created_ms, expiry_min, state, min_work, creator_device_id, key_secret_sealed FROM invite WHERE kind = 2 AND state = 1 ORDER BY invite_id",
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?, r.get(8)?, r.get(9)?, r.get(10)?)),
    )?;
    let opt = |v: Option<i64>| v.filter(|&x| x > 0).map(|x| x as u64);
    for (iid, seed, tag, access, label, created, expiry, state, min_work, creator, key_secret) in iv {
        let rk = (iid as u64).to_be_bytes();
        let invite_tag: [u8; 8] = tag.as_slice().try_into().map_err(|_| IdentityError::Corrupt("invite_tag"))?;
        let creator_device_id: [u8; 16] = match creator {
            Some(c) => c.as_slice().try_into().map_err(|_| IdentityError::Corrupt("creator_device_id"))?,
            None => account.device.device_id,
        };
        let seed = store.sealer().open_array::<32>("invite", "seed_sealed", &rk, &seed)?;
        let access_key = match access {
            Some(a) => Some(key32(&store.sealer().open_array::<32>("invite", "access_key_sealed", &rk, &a)?)),
            None => None,
        };
        let key_secret = match key_secret {
            Some(s) => Some(key32(&store.sealer().open_array::<32>("invite", "key_secret_sealed", &rk, &s)?)),
            None => None,
        };
        invites.push(InviteRow {
            invite_tag,
            kind: 2,
            seed: key32(&seed),
            access_key,
            label: UserText(label.unwrap_or_default().into_bytes()),
            created_ms: created.max(0) as u64,
            expiry_min: u32::try_from(expiry).map_err(|_| IdentityError::Corrupt("invite expiry"))?,
            state,
            min_work,
            creator_device_id,
            key_secret,
        });
        type PrekeyCols = (u32, i64, Vec<u8>, Option<i64>, Option<i64>);
        let pks: Vec<PrekeyCols> = rows(
            store,
            &format!("SELECT prekey_id, created_s, seed_sealed, superseded_ms, delete_after_ms FROM invite_prekey WHERE invite_id = {iid} ORDER BY prekey_id"),
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )?;
        for (pid, created_s, sealed, sup, del) in pks {
            let mut prk = rk.to_vec();
            prk.extend_from_slice(&pid.to_be_bytes());
            let sd = store.sealer().open_array::<32>("invite_prekey", "seed_sealed", &prk, &sealed)?;
            invite_prekeys.push(BackupInvitePrekey { invite_tag, prekey_id: pid, created_s: created_s.max(0) as u64, seed: key32(&sd), superseded_ms: opt(sup), delete_after_ms: opt(del) });
        }
    }
    // settings, as the link transfer reads them
    let setting = |key: &str| -> Result<Option<Vec<u8>>> { Ok(rows(store, &format!("SELECT value FROM settings WHERE key = '{key}'"), |r| r.get(0))?.pop()) };
    let mut settings = Vec::new();
    if let Some(v) = setting("read_receipts")? {
        settings.push(Setting::ReadReceipts(v.first().is_some_and(|&b| b != 0)));
    }
    if let Some(v) = setting("link_previews")? {
        settings.push(Setting::LinkPreviews(v.first().is_some_and(|&b| b != 0)));
    }
    if let Some(v) = setting("disappear_default")? {
        let s: [u8; 4] = v.as_slice().try_into().map_err(|_| IdentityError::Corrupt("disappear_default"))?;
        settings.push(Setting::DisappearDefault(u32::from_be_bytes(s)));
    }
    if let Some(v) = setting("ask_first")? {
        settings.push(Setting::AskFirst(v.first().is_some_and(|&b| b != 0)));
    }
    // from the table: an own device's op changes it there first, in the transaction whose
    // difference is that device's change (`posting::heard`)
    let name: String = store.conn().query_row("SELECT display_name FROM account WHERE id = 1", [], |r| r.get(0))?;
    settings.push(Setting::DisplayName(UserText(name.into_bytes())));
    let manifest_floor = crate::account::load_manifest(store, &account.account_id)?.map_or(0, |(m, _)| m.version);
    Ok(AccountBackupV2 { seq, seq_device, made_week: week_of(now_ms), own_aks, contacts, blocks, mailboxes, invites, invite_prekeys, settings, manifest_floor, left_out, ops })
}

/// What the backup keeps of blocking (M5c layouts §6): every `Block` that stands, and the ops that
/// stand whole: `Came` of whoever may still be known by it, `Mark` of the blocked accounts, "Open now",
/// the list behind the link, and who has blocked this user. A
/// contact's marks aren't in it: their devices give them again with a new session.
fn blocks_and_ops(store: &Store, contacts: &[BackupContact]) -> Result<(Vec<BackupBlock>, Vec<hp_wire::sync::SyncOp>)> {
    let (conn, sealer) = (store.conn(), store.sealer());
    let mut standing: std::collections::BTreeMap<[u8; 32], crate::sync::BlockState> = Default::default();
    let mut blocks = Vec::new();
    // in the order of their keys, which is the order of the section
    for op in blockstore::whole_ops(conn, sealer, sync_kind::BLOCK)? {
        let SyncBody::Block(b) = op.body else { return Err(IdentityError::Corrupt("sync_lww.body_sealed")) };
        let st = match standing.entry(b.account_id) {
            std::collections::btree_map::Entry::Occupied(e) => e.into_mut(),
            std::collections::btree_map::Entry::Vacant(e) => e.insert(crate::syncstore::block_state(conn, &b.account_id)?),
        };
        if st.live().any(|id| *id == op.id) {
            blocks.push(BackupBlock { id: op.id, account_id: b.account_id, blocked_ms: b.blocked_ms, source: b.source, again: b.again, secret: b.secret });
        }
    }
    let blocked: BTreeSet<[u8; 32]> = blocks.iter().map(|b| b.account_id).collect();
    // a contact that the blob leaves out is counted as such: its rows stay out with it
    let there: BTreeSet<[u8; 32]> = contacts.iter().map(|c| c.account_id).collect();
    let mut left: BTreeSet<[u8; 32]> = BTreeSet::new();
    for id in rows(store, "SELECT account_id FROM contact", |r| r.get::<_, Vec<u8>>(0))? {
        let id = arr32(&id, "contact account_id")?;
        if !there.contains(&id) && !blocked.contains(&id) {
            left.insert(id);
        }
    }
    let mut ops = Vec::new();
    for kind in [sync_kind::CAME, sync_kind::MARK, sync_kind::DOOR_OPENED, sync_kind::DOOR_LIST, sync_kind::BLOCKED_BY] {
        ops.extend(blockstore::whole_ops(conn, sealer, kind)?.into_iter().filter(|o| match &o.body {
            SyncBody::Came { account_id, .. } => !left.contains(account_id),
            SyncBody::Mark { account_id, .. } => blocked.contains(account_id),
            _ => true,
        }));
    }
    Ok((blocks, ops))
}

/// One full post to the mailboxes (M5a §6.1): the week whose tags the pieces are under, and each
/// piece with its `piece_tag`, piece 0 first (one `MailboxBackup` each). `left_out`: contacts that
/// did not fit.
pub struct Post {
    pub week: u32,
    pub pieces: Vec<([u8; 8], BackupPiece)>,
    pub left_out: usize,
}

impl core::fmt::Debug for Post {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "Post(week {}, {} pieces, {} left out)", self.week, self.pieces.len(), self.left_out)
    }
}

/// Fits `b` (the least active contacts go first), pads it (`AccountBackupV2::encode`), seals it
/// with no week in the associated data, and cuts it into pieces under `b.made_week`'s tags.
pub fn build_post(keys: &RecoveryKeys, account_id: &[u8; 32], mut b: AccountBackupV2, rng: &mut dyn CryptoRng) -> Result<Post> {
    let left_out = fit_v2(&mut b)?;
    let plain = b.encode()?;
    let sealed = keys.seal_v2(account_id, &plain, rng);
    let pieces = BackupPiece::split(&sealed)?;
    let tags = keys.piece_tags(b.made_week, pieces.len())?;
    Ok(Post { week: b.made_week, pieces: tags.into_iter().zip(pieces).collect(), left_out })
}

/// The restore side of one week's pieces (M5a §6.3): piece 0, found under `piece_tag(week, 0)`,
/// gives the count, and so the tags of the others to fetch from the same holder. Whole, the blob
/// is joined, opened and offered to the restore's choice. A piece that does not fit (another
/// count, the wrong index for its tag) is refused; a forged one makes the whole blob fail to open.
pub struct PieceCollector {
    week: u32,
    tags: Vec<[u8; 8]>,
    got: Vec<Option<BackupPiece>>,
}

impl core::fmt::Debug for PieceCollector {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "PieceCollector(week {}, {} of {})", self.week, self.got.iter().filter(|p| p.is_some()).count(), self.got.len())
    }
}

impl PieceCollector {
    /// Starts from piece 0 found under week `week`'s first tag; also returns the tags of pieces
    /// 1 to `count − 1`, to fetch.
    pub fn start(keys: &RecoveryKeys, week: u32, piece0: BackupPiece) -> Result<(Self, Vec<[u8; 8]>)> {
        if piece0.index != 0 {
            return Err(IdentityError::InvalidInput("not piece 0"));
        }
        let tags = keys.piece_tags(week, usize::from(piece0.count))?;
        let rest = tags.get(1..).map(<[[u8; 8]]>::to_vec).unwrap_or_default();
        let mut got: Vec<Option<BackupPiece>> = (0..tags.len()).map(|_| None).collect();
        if let Some(first) = got.first_mut() {
            *first = Some(piece0);
        }
        Ok((Self { week, tags, got }, rest))
    }

    /// A piece fetched by `tag`. `Ok(true)` once every piece is in.
    pub fn add(&mut self, tag: &[u8; 8], piece: BackupPiece) -> Result<bool> {
        let i = self.tags.iter().position(|t| t == tag).ok_or(IdentityError::InvalidInput("not a tag of this post"))?;
        if usize::from(piece.index) != i || usize::from(piece.count) != self.tags.len() {
            return Err(IdentityError::InvalidInput("a piece that does not fit this post"));
        }
        if let Some(slot) = self.got.get_mut(i) {
            *slot = Some(piece);
        }
        Ok(self.got.iter().all(Option::is_some))
    }

    /// The whole blob, opened and offered to `restore`; `Discarded` if it does not open (a piece
    /// forged or from another post) or was moved to a week before it was made.
    pub fn finish(self, keys: &RecoveryKeys, account_id: &[u8; 32], restore: &mut V2Restore) -> V2Offer {
        let Some(pieces) = self.got.into_iter().collect::<Option<Vec<_>>>() else { return V2Offer::Discarded };
        let Ok(sealed) = BackupPiece::join(&pieces) else { return V2Offer::Discarded };
        let Some(plain) = keys.open_v2(account_id, &sealed) else { return V2Offer::Discarded };
        restore.offer(self.week, &plain)
    }
}

/// Restores the blocklist of a backup (M4 §6.6). Accounts already listed keep their entry; the
/// mailbox duty for each blocked account ends (M5a §5.6), and the caller tells the router;
/// returns how many were added. The address key set and contacts wait for M5.
pub fn restore_blocklist(store: &mut Store, b: &Backup, now_ms: u64) -> Result<usize> {
    let added = store.transaction_with(|tx, _| {
        let mut added = 0;
        for a in &b.blocked {
            added += tx.execute("INSERT OR IGNORE INTO blocklist (account_id, blocked_ms, source) VALUES (?1, ?2, 1)", params![&a[..], now_ms as i64])?;
            crate::mailbox_store::end_duty(tx, a)?;
            crate::account::end_join(tx, a)?;
        }
        Ok::<_, IdentityError>(added)
    })?;
    // a blocked owner is not served (M5a §5.6)
    for a in &b.blocked {
        crate::mailbox_store::drop_owner_bucket(store, a);
    }
    Ok(added)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::test_rng::TestRng;

    #[test]
    fn weeks_start_on_monday_and_tags_rotate_weekly() {
        // 1970-01-05 was the first Monday: week 1 starts there
        assert_eq!(week_of(4 * 86_400_000 - 1), 0);
        assert_eq!(week_of(4 * 86_400_000), 1);
        let k = RecoveryKeys::derive(&SecretBytes::from_array([7; 32]));
        let other = RecoveryKeys::derive(&SecretBytes::from_array([8; 32]));
        assert_ne!(k.tag(100), k.tag(101));
        assert_ne!(k.tag(100), other.tag(100));
        let now = 1_764_000_000_000;
        let tags = k.lookback_tags(now);
        assert_eq!(tags.len(), RECOVERY_LOOKBACK_WEEKS as usize);
        assert_eq!(tags[0], k.tag(week_of(now)));
    }

    #[test]
    fn a_backup_seals_to_its_tag_and_round_trips() {
        let mut rng = TestRng::seeded(5);
        let k = RecoveryKeys::derive(&SecretBytes::from_array([7; 32]));
        let b = Backup { blocked: vec![[1; 32], [2; 32]], own_aks: vec![9; 170], contacts: vec![[3; 32]] };
        let (plain, left_out) = b.encode();
        assert_eq!(left_out, 0);
        let t = k.tag(3000);
        let sealed = k.seal(&t, &plain, &mut rng);
        assert!(sealed.len() <= BACKUP_PIECE_MAX);
        let opened = k.open(&t, &sealed).expect("opens");
        assert!(Backup::decode(&opened).unwrap() == b);
        assert!(k.open(&k.tag(3001), &sealed).is_none(), "bound to its week's tag");
        assert!(RecoveryKeys::derive(&SecretBytes::from_array([8; 32])).open(&t, &sealed).is_none(), "another account's keys");
        // trailing bytes, a wrong version and a short input are refused
        let mut x = plain.clone();
        x.push(0);
        assert!(Backup::decode(&x).is_err());
        let mut y = plain.clone();
        y[0] = 2;
        assert!(Backup::decode(&y).is_err());
        assert!(Backup::decode(&plain[..plain.len() - 1]).is_err());
    }

    fn v2(seq: u64, device: u8, made_week: u32, rng: &mut TestRng) -> Zeroizing<Vec<u8>> {
        AccountBackupV2 {
            seq,
            seq_device: [device; 16],
            made_week,
            own_aks: crate::aks::generate(1, 1, 1, true, 0, rng),
            contacts: vec![],
            blocks: vec![],
            mailboxes: vec![],
            invites: vec![],
            invite_prekeys: vec![],
            settings: vec![],
            manifest_floor: seq,
            left_out: 0,
            ops: vec![],
        }
        .encode()
        .unwrap()
    }

    #[test]
    fn a_v2_backup_opens_after_a_retag_to_a_later_week() {
        let mut rng = TestRng::seeded(6);
        let k = RecoveryKeys::derive(&SecretBytes::from_array([7; 32]));
        let me = [0x11; 32];
        let plain = v2(5, 1, 3000, &mut rng);
        let sealed = k.seal_v2(&me, &plain, &mut rng);
        // the same sealed bytes, found under week 3000's tags or, after retags, 3001's and 3013's
        let mut r = V2Restore::default();
        for week in [3000, 3001, 3013] {
            let opened = k.open_v2(&me, &sealed).expect("no week in the associated data");
            assert_eq!(opened.as_slice(), plain.as_slice());
            assert_eq!(r.offer(week, &opened), if week == 3000 { V2Offer::Kept } else { V2Offer::NotNewer });
        }
        assert!(k.open_v2(&[0x12; 32], &sealed).is_none(), "bound to the account");
        assert!(RecoveryKeys::derive(&SecretBytes::from_array([8; 32])).open_v2(&me, &sealed).is_none(), "another account's keys");
        assert!(k.open(&k.tag(3000), &sealed).is_none(), "not a v1 blob");
        let v1 = k.seal(&k.tag(3000), &plain, &mut rng);
        assert!(k.open_v2(&me, &v1).is_none(), "a v1 blob is not a v2 blob");
    }

    #[test]
    fn the_restore_picks_the_highest_seq_never_the_newest_week() {
        let mut rng = TestRng::seeded(7);
        let old = v2(5, 1, 3000, &mut rng); // made before a block
        let new = v2(9, 1, 3002, &mut rng); // the block is in this one
        // a mailbox serves the old blob under week 3010's tags and answers first
        let mut r = V2Restore::default();
        assert_eq!(r.offer(3010, &old), V2Offer::Kept, "start at once with the first that opens");
        assert_eq!(r.offer(3002, &new), V2Offer::Replaced, "a higher seq from another mailbox wins");
        assert_eq!(r.best().unwrap().seq, 9);
        // a lower seq found later, under any week, never replaces a higher one
        assert_eq!(r.offer(3013, &old), V2Offer::NotNewer);
        assert_eq!(r.best().unwrap().manifest_floor, 9);
        // the same counter from two devices: the higher device id wins, as sync's order has it
        let twin = v2(9, 2, 3002, &mut rng);
        assert_eq!(r.offer(3002, &twin), V2Offer::Replaced);
        assert_eq!(r.offer(3002, &new), V2Offer::NotNewer);
        // a blob found under an earlier week than it was made was moved back by a mailbox
        let mut r = V2Restore::default();
        assert_eq!(r.offer(3001, &new), V2Offer::Discarded);
        assert_eq!(r.offer(3001, &[0u8; 16]), V2Offer::Discarded, "not a v2 blob");
        assert!(r.best().is_none());
    }

    #[test]
    fn a_large_backup_keeps_the_blocklist_and_drops_contacts_first() {
        let blocked: Vec<[u8; 32]> = (0..50u8).map(|i| [i; 32]).collect();
        let contacts: Vec<[u8; 32]> = (0..250u8).map(|i| [i; 32]).collect();
        let b = Backup { blocked: blocked.clone(), own_aks: vec![9; 170], contacts };
        let (plain, left_out) = b.encode();
        assert!(plain.len() <= PLAIN_MAX);
        assert!(left_out > 0);
        let d = Backup::decode(&plain).unwrap();
        assert_eq!(d.blocked, blocked, "every blocked account is kept");
        assert_eq!(d.contacts.len(), 250 - left_out);
    }
}
