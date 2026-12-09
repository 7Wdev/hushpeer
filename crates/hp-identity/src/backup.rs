//! The account-state backup of M4 §6.6 (HLD §5.5): the blocklist, the own address key set and the
//! contact list, sealed under `backup_key` and parked at the device's anchors on the recovery tag
//! of the current week (P2: the tag rotates weekly, it is never a lifetime pseudonym). A device
//! restored from the phrase derives the same keys, looks up the recent weeks' tags and restores
//! the blocklist (the other fields wait for M5).

use hp_crypto::labels::{NET_RECOVERY_BACKUP, NET_RECOVERY_TAG};
use hp_crypto::ratchet::{aead_open, aead_seal};
use hp_crypto::{derive_key, keyed_hash, SecretBytes};
use hp_store::sql::params;
use hp_store::Store;
use hp_wire::consts::{INVITE_BUNDLE_MAX, RECOVERY_LOOKBACK_WEEKS};
use rand_core::CryptoRng;
use zeroize::Zeroize;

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
}

impl RecoveryKeys {
    pub fn derive(root_seed: &SecretBytes<32>) -> Self {
        Self { backup_key: backup_key(root_seed), tag_key: derive_key(&NET_RECOVERY_TAG, root_seed.expose_secret()) }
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
}

/// The backup's contents. `own_aks` is secret: equality (not constant-time) exists for tests only
/// (M4 review fix 4).
#[cfg_attr(test, derive(PartialEq, Eq))]
pub struct Backup {
    /// Blocked accounts, most recently blocked first.
    pub blocked: Vec<[u8; 32]>,
    /// The own address key set, encoded (`AddressKeySet::encode`). Secret.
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
    let own_aks = crate::account::own_aks(store, account)?.encode()?;
    Ok(Backup { blocked, own_aks, contacts })
}

/// Restores the blocklist of a backup (M4 §6.6). Accounts already listed keep their entry;
/// returns how many were added. The address key set and contacts wait for M5.
pub fn restore_blocklist(store: &mut Store, b: &Backup, now_ms: u64) -> Result<usize> {
    store.transaction_with(|tx, _| {
        let mut added = 0;
        for a in &b.blocked {
            added += tx.execute("INSERT OR IGNORE INTO blocklist (account_id, blocked_ms, source) VALUES (?1, ?2, 1)", params![&a[..], now_ms as i64])?;
        }
        Ok(added)
    })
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
