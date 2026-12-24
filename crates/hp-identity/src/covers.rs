//! The keys of the cover for the tags of own sets that were replaced (M1b §6.7). A bundle that
//! waited at a mailbox can be 30 days old, and goes under the set that its writer had then. For
//! each day on which one can have been built, the device keeps the finished keys of that day's
//! device tag and account tag, and nothing from which another day's could be computed. The set
//! itself goes when its listening ends, as before (M1a §8.3).

use hp_crypto::{tag, CoverKey, CoverKind, SecretBytes, TagKind};
use hp_store::sql::params;
use hp_store::Store;
use hp_wire::consts::COVER_KEY_HOLD;
use rand_core::CryptoRng;

use crate::account::Account;
use crate::aks;
use crate::error::Result;

/// One tag of a replaced own set, with the keys of its cover.
pub struct OldTag {
    pub tag: [u8; 8],
    pub kind: CoverKind,
    pub epoch: u64,
    pub key: CoverKey,
}

const HOLD: u64 = COVER_KEY_HOLD as u64;

/// Writes the rows of every replaced own set that is still here, and deletes the rows whose day is
/// more than `COVER_KEY_HOLD` ago. After each change of the own set, at the start and with the
/// upkeep: a set stays long enough for a stop in between. The days: from `COVER_KEY_HOLD` before
/// its replacement, but none that has ended its hold, to the last one on which its tags are
/// listened on, and one more for a sender whose clock is ahead. Returns whether anything changed.
pub fn keep_old(store: &mut Store, account: &Account, now_ms: u64, rng: &mut dyn CryptoRng) -> Result<bool> {
    let today = aks::tag_epoch(now_ms);
    let me = account.account_id;
    let old: Vec<(i64, i64)> = {
        let mut st = store.conn().prepare("SELECT aks_version, listen_until_epoch FROM address_key_set WHERE account_id = ?1 AND from_device IS NULL AND listen_until_epoch IS NOT NULL")?;
        let it = st.query_map([&me[..]], |r| Ok((r.get(0)?, r.get(1)?)))?;
        it.collect::<core::result::Result<_, _>>()?
    };
    let mut new = Vec::new();
    for (version, until) in old {
        let Some(set) = crate::account::load_aks(store, &me, version.max(0) as u64)? else { continue };
        let key = SecretBytes::from_array(*set.tag_key.expose_secret());
        let last = (until.max(0) as u64).saturating_add(1);
        for epoch in today.saturating_sub(HOLD)..=last {
            let device = account.device.device_id;
            for (kind, t) in [(CoverKind::Device, tag(&key, TagKind::Device(&device), epoch)), (CoverKind::Account, tag(&key, TagKind::Account, epoch))] {
                let there: bool = store.conn().query_row("SELECT EXISTS (SELECT 1 FROM own_old_tag WHERE tag = ?1)", [&t[..]], |r| r.get(0))?;
                if !there {
                    let k = if kind == CoverKind::Device { CoverKey::device(&key, &device, epoch) } else { CoverKey::account(&key, epoch) };
                    let sealed = store.sealer().seal(rng, "own_old_tag", "keys_sealed", &t, k.to_bytes().expose_secret())?;
                    new.push((t, kind as u8, epoch, sealed));
                }
            }
        }
    }
    let over: bool = store.conn().query_row("SELECT EXISTS (SELECT 1 FROM own_old_tag WHERE epoch < ?1)", [today.saturating_sub(HOLD) as i64], |r| r.get(0))?;
    if new.is_empty() && !over {
        return Ok(false);
    }
    let n = store.transaction(|tx, _| {
        for (t, kind, epoch, sealed) in &new {
            tx.execute("INSERT OR IGNORE INTO own_old_tag (tag, kind, epoch, keys_sealed) VALUES (?1, ?2, ?3, ?4)", params![&t[..], kind, *epoch as i64, sealed])?;
        }
        Ok(tx.execute("DELETE FROM own_old_tag WHERE epoch < ?1", [today.saturating_sub(HOLD) as i64])?)
    })?;
    if n > 0 {
        store.note_key_deletion();
    }
    Ok(n > 0 || !new.is_empty())
}

/// The tags of replaced own sets, with the keys of their covers.
pub fn old_tags(store: &Store) -> Result<Vec<OldTag>> {
    let mut st = store.conn().prepare("SELECT tag, kind, epoch, keys_sealed FROM own_old_tag")?;
    let rows: Vec<(Vec<u8>, i64, i64, Vec<u8>)> = st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?.collect::<core::result::Result<_, _>>()?;
    let mut out = Vec::with_capacity(rows.len());
    for (t, kind, epoch, sealed) in rows {
        let Ok(tag) = <[u8; 8]>::try_from(t.as_slice()) else { continue };
        let key = CoverKey::from_bytes(&store.sealer().open_array::<64>("own_old_tag", "keys_sealed", &tag, &sealed)?);
        out.push(OldTag { tag, kind: if kind == CoverKind::Device as i64 { CoverKind::Device } else { CoverKind::Account }, epoch: epoch.max(0) as u64, key });
    }
    Ok(out)
}
