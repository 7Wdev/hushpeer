//! M5a §4.5 rule B, how often: a contact's manifest that drops a device has the user's texts that no device of
//! that contact acknowledged go again to the devices it lists ([`crate::forward::queue_resends`]).
//!
//! A contact can put another new device in the place of the last one again and again, and each looks like an
//! honest replacement. So a contact's manifests set the rule off once per `KEY_ROTATION_BATCH`, as its new key
//! sets do. The first one goes at once. What comes within the hour waits, and goes in one round to the devices
//! of the manifest that stands then. What waits is in the store (`settings`, `rule_b`), so a restart neither
//! loses it nor starts the hour anew.
//!
//! The bound is no harder one (orch, 2026-12-31): what goes are only texts of the last days that the user wrote
//! to this very contact and that nobody there acknowledged, a handful in life.

use super::*;

const EVERY_MS: u64 = hp_wire::consts::KEY_ROTATION_BATCH.as_millis() as u64;

/// By contact: when the rule was last set off, and whether it is due once more.
#[derive(Default)]
pub(super) struct RuleB(BTreeMap<[u8; 32], (u64, bool)>);

impl RuleB {
    /// Rows of 41 bytes; a partial last row (a damaged value) is ignored.
    pub(super) fn load(store: &Store) -> Self {
        let v: Vec<u8> = store.conn().query_row("SELECT value FROM settings WHERE key = 'rule_b'", [], |r| r.get(0)).unwrap_or_default();
        let (rows, _) = v.as_chunks::<41>();
        let row = |c: &[u8; 41]| Some((<[u8; 32]>::try_from(c.get(..32)?).ok()?, (u64::from_be_bytes(<[u8; 8]>::try_from(c.get(32..40)?).ok()?), *c.get(40)? != 0)));
        Self(rows.iter().filter_map(row).collect())
    }

    fn save(&self, store: &mut Store) {
        let v: Vec<u8> = self.0.iter().flat_map(|(a, (at, due))| a.iter().copied().chain(at.to_be_bytes()).chain([u8::from(*due)])).collect();
        let _ = store.transaction(|tx, _| Ok(tx.execute("INSERT OR REPLACE INTO settings (key, value) VALUES ('rule_b', ?1)", params![v])?));
    }
}

impl Live {
    /// A newer manifest of contact `a` dropped a device: what is owed goes, now or when the hour is over.
    pub(super) fn devices_replaced(&mut self, a: &[u8; 32], now: u64) {
        match self.rule_b.0.get_mut(a) {
            Some((at, due)) if !hp_identity::due::due(*at, EVERY_MS, now) => *due = true,
            _ => self.texts_again(a, now),
        }
        self.rule_b.save(&mut self.store);
    }

    /// Once a second: the rounds whose hour is over.
    pub(super) fn devices_replaced_step(&mut self, now: u64, rng: &mut dyn CryptoRng) {
        let over: Vec<([u8; 32], bool)> = self.rule_b.0.iter().filter(|(_, (at, _))| hp_identity::due::due(*at, EVERY_MS, now)).map(|(a, (_, due))| (*a, *due)).collect();
        if over.is_empty() {
            return;
        }
        for (a, due) in over {
            self.rule_b.0.remove(&a);
            if due {
                self.texts_again(&a, now);
                self.set_up_contacts(&[a], now, rng);
            }
        }
        self.rule_b.save(&mut self.store);
        self.dirty = true;
    }

    fn texts_again(&mut self, a: &[u8; 32], now: u64) {
        // none: the contact is gone
        let devices: Vec<[u8; 16]> = known_from_manifest(&self.store, a).iter().map(|k| k.device_id).collect();
        if devices.is_empty() {
            return;
        }
        let (own, device) = (self.account.account_id, self.account.device.device_id);
        let _ = crate::forward::queue_resends(&mut self.store, &own, &device, a, &conv_of(a), &devices, now);
        self.rule_b.0.insert(*a, (now, false));
    }
}
