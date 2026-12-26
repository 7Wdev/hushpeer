//! Which cover an envelope goes under and comes under (M1b §6.7): the table of this device's own
//! tags, by which it takes one off, and the key for the tag of an outbox row.

use std::collections::HashMap;

use hp_crypto::{tag, CoverKey, CoverKind, SecretBytes, TagKind};
use hp_identity::account::{self, Account};
use hp_session::Under;
use hp_store::Store;
use hp_wire::consts::{BUNDLE_PAYLOAD_LEN, COVER_KEY_HOLD, ENVELOPE_LEN, TAG_LISTEN_EPOCHS};
use hp_wire::session::ETYPE_RATCHET;
use hp_wire::{Frame, FrameSize};
use rand_core::CryptoRng;

/// This device's tags that can be in slot 0 of a bundle with an envelope for it, and the key for
/// each: those of the own set for every day from `COVER_KEY_HOLD` back to 3 ahead, those of replaced
/// sets, those of the invites it listens on, and those of its joins. A role has its own rows only: an
/// inviter has none for its bundle's LAN tag, a joiner none for the invite's tag.
#[derive(Default)]
pub struct Covers {
    by_tag: HashMap<[u8; 8], (CoverKind, CoverKey)>,
}

impl Covers {
    /// The tags of the own set and of replaced ones; `epoch`: today.
    pub fn load(store: &Store, account: &Account, epoch: u64) -> Self {
        let mut c = Self::default();
        for t in hp_identity::covers::old_tags(store).unwrap_or_default() {
            c.by_tag.insert(t.tag, (t.kind, t.key));
        }
        if let Ok(set) = account::own_aks(store, account) {
            let key = SecretBytes::from_array(*set.tag_key.expose_secret());
            let device = account.device.device_id;
            for e in epoch.saturating_sub(u64::from(COVER_KEY_HOLD))..epoch.saturating_add(u64::from(TAG_LISTEN_EPOCHS)) {
                c.by_tag.insert(tag(&key, TagKind::Device(&device), e), (CoverKind::Device, CoverKey::device(&key, &device, e)));
                c.by_tag.insert(tag(&key, TagKind::Account, e), (CoverKind::Account, CoverKey::account(&key, e)));
            }
        }
        c
    }

    pub fn add(&mut self, tag: [u8; 8], kind: CoverKind, key: CoverKey) {
        self.by_tag.insert(tag, (kind, key));
    }

    /// The envelope under the cover, and what it came under. `None`: slot 0 is no tag of this
    /// device's, or the payload wasn't made with its key for these very tags.
    pub fn open(&self, tags: &[[u8; 8]; 5], payload: &[u8; BUNDLE_PAYLOAD_LEN]) -> Option<(Under, [u8; ENVELOPE_LEN])> {
        let (kind, key) = self.by_tag.get(&tags[0])?;
        Some((Under { kind: *kind, slot0: Some(tags[0]) }, key.uncover(tags, payload)?))
    }
}

/// The key of the cover for `tag0` under account key `tag_key`: that of a device's tag, or the
/// account's (`None`), of today or one of the last days on which such a tag is listened on.
pub fn of_tag_key(tag_key: &SecretBytes<32>, device: Option<&[u8; 16]>, tag0: &[u8; 8], epoch: u64) -> Option<CoverKey> {
    (epoch.saturating_sub(u64::from(TAG_LISTEN_EPOCHS))..=epoch.saturating_add(1)).rev().find_map(|e| match device {
        Some(d) => (tag(tag_key, TagKind::Device(d), e) == *tag0).then(|| CoverKey::device(tag_key, d, e)),
        None => (tag(tag_key, TagKind::Account, e) == *tag0).then(|| CoverKey::account(tag_key, e)),
    })
}

/// The key for the LAN tag of one of the own invites' bundles.
pub fn of_lan_tag(store: &Store, tag0: &[u8; 8]) -> Option<CoverKey> {
    let id = account::open_invites(store).ok()?.into_iter().find(|(_, _, lan, _)| lan.as_ref() == Some(tag0))?.0;
    Some(account::invite_covers(store, id).ok()?.1)
}

/// A `Flow` frame that looks like one with a session's ratchet envelope to everybody who doesn't have
/// that session (M4 §15.15). An envelope in such a frame has no cover (M1b §6.7), so its type byte
/// shows, and the rest is ciphertext and a hint that is new with each message. If that ever changes,
/// it changes here too.
pub fn made_up_frame(rng: &mut dyn CryptoRng) -> Vec<u8> {
    let mut e = vec![0u8; ENVELOPE_LEN];
    rng.fill_bytes(&mut e);
    if let Some(t) = e.first_mut() {
        *t = ETYPE_RATCHET;
    }
    Frame::Flow(e).encode(FrameSize::M).unwrap_or_default()
}
