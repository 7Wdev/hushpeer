//! The account-state backup of M4 §6.6 (HLD §5.5): the blocklist, the own address key set and the
//! contact list, sealed under `backup_key` and parked at the device's anchors on the recovery tag
//! of the current week (P2: the tag rotates weekly, it is never a lifetime pseudonym). A device
//! restored from the phrase derives the same keys, looks up the recent weeks' tags and restores
//! the blocklist (the other fields wait for M5).

use hp_crypto::labels::{IDENTITY_BACKUP_PIECE, NET_RECOVERY_BACKUP, NET_RECOVERY_TAG};
use hp_crypto::ratchet::{aead_open, aead_seal};
use hp_crypto::{derive_key, keyed_hash, SecretBytes};
use hp_store::sql::params;
use hp_store::Store;
use hp_wire::backup::{AccountBackupV2, BACKUP_V2_VERSION};
use hp_wire::consts::{BACKUP_FULL_REPOST, BACKUP_PIECES_MAX, BACKUP_V2_MAX, INVITE_BUNDLE_MAX, KEY_ROTATION_BATCH, RECOVERY_LOOKBACK_WEEKS};
use rand_core::CryptoRng;
use zeroize::{Zeroize, Zeroizing};

use crate::account::Account;
use crate::error::IdentityError;
use crate::keys::backup_key;
use crate::Result;

const VERSION: u8 = 1;
const NONCE_LEN: usize = 12;
const TAG_LEN: usize = 16;
/// The largest plaintext whose sealed form fits one cached bundle (`INVITE_BUNDLE_MAX`).
pub const PLAIN_MAX: usize = INVITE_BUNDLE_MAX - NONCE_LEN - TAG_LEN;

/// The backup week of a time: whole weeks since the Unix epoch, starting on Mondays (the epoch was
/// a Thursday). Provisional reading of P2's "ISO week": a week count does not wrap at the year.
pub fn week_of(now_ms: u64) -> u32 {
    ((now_ms / 86_400_000 + 3) / 7) as u32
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

/// Drops the least recently active contacts until the padded blob fits `BACKUP_V2_MAX`, and counts
/// them in `left_out` (M5a §6.2). `b.contacts` must be ordered newest-active first. Returns how
/// many were dropped; an error if even no contacts do not fit.
pub fn fit_v2(b: &mut AccountBackupV2) -> Result<usize> {
    let mut dropped = 0usize;
    while b.padded_len() > BACKUP_V2_MAX {
        if b.contacts.pop().is_none() {
            return Err(IdentityError::InvalidInput("backup too large without contacts"));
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

/// Restores the blocklist of a backup (M4 §6.6). Accounts already listed keep their entry; the
/// mailbox duty for each blocked account ends (M5a §5.6), and the caller tells the router;
/// returns how many were added. The address key set and contacts wait for M5.
pub fn restore_blocklist(store: &mut Store, b: &Backup, now_ms: u64) -> Result<usize> {
    let added = store.transaction_with(|tx, _| {
        let mut added = 0;
        for a in &b.blocked {
            added += tx.execute("INSERT OR IGNORE INTO blocklist (account_id, blocked_ms, source) VALUES (?1, ?2, 1)", params![&a[..], now_ms as i64])?;
            crate::mailbox_store::end_duty(tx, a)?;
        }
        Ok::<_, IdentityError>(added)
    })?;
    // a blocked owner is not served (M5a §5.6)
    for a in &b.blocked {
        store.relay().drop_bucket(hp_store::BucketKind::Mailbox, a)?;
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
        assert!(sealed.len() <= INVITE_BUNDLE_MAX);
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
