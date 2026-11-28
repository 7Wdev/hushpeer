//! Every derivation and signature label (HLD §4; spec §5). A [`Label`] can only be one of the
//! constants below, so no KDF or signature is ever called with an ad-hoc string.

/// A `hushpeer/v1/<module>/<purpose>` label.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct Label(&'static str);

impl Label {
    pub const fn as_str(&self) -> &'static str {
        self.0
    }
    pub const fn as_bytes(&self) -> &'static [u8] {
        self.0.as_bytes()
    }
}

// Signature labels (spec §5.1).
/// AIK over a device manifest.
pub const SIG_MANIFEST: Label = Label("hushpeer/v1/identity/manifest-sig");
/// DSK over a prekey record.
pub const SIG_PREKEY: Label = Label("hushpeer/v1/identity/prekey-sig");

// BLAKE3 derive-key labels (spec §5.2).
pub const ROUTE_SALT: Label = Label("hushpeer/v1/route/salt");
pub const PRESENCE_BLIND: Label = Label("hushpeer/v1/net/presence-blind");
pub const PRESENCE_SEAL: Label = Label("hushpeer/v1/net/presence-seal");
pub const INVITE_PSK: Label = Label("hushpeer/v1/invite/psk");
pub const INVITE_TAG: Label = Label("hushpeer/v1/invite/tag");
pub const INVITE_REPLY: Label = Label("hushpeer/v1/invite/reply");
pub const INVITE_KNOCK: Label = Label("hushpeer/v1/invite/knock");
pub const INVITE_DHT: Label = Label("hushpeer/v1/invite/dht");
pub const INVITE_ONION: Label = Label("hushpeer/v1/invite/onion");
pub const INVITE_BUNDLE: Label = Label("hushpeer/v1/invite/bundle");
pub const INVITE_ACCESS: Label = Label("hushpeer/v1/invite/access");
pub const ACCOUNT_AIK: Label = Label("hushpeer/v1/identity/aik");
pub const ACCOUNT_BACKUP: Label = Label("hushpeer/v1/identity/backup-key");
pub const RECOVERY_TAG: Label = Label("hushpeer/v1/identity/recovery-tag");
pub const RECOVERY_DHT: Label = Label("hushpeer/v1/identity/recovery-dht");
pub const SAFETY_CODE: Label = Label("hushpeer/v1/identity/safety-code");
pub const SESSION_HINT: Label = Label("hushpeer/v1/session/hint");
pub const SESSION_CONTENT: Label = Label("hushpeer/v1/session/content");

// HKDF labels, inside handshakes and ratchets (spec §5.3).
pub const SESSION_SETUP: Label = Label("hushpeer/v1/session/setup");

/// Every Hushpeer label, for the uniqueness test.
pub const ALL: &[Label] = &[
    SIG_MANIFEST,
    SIG_PREKEY,
    ROUTE_SALT,
    PRESENCE_BLIND,
    PRESENCE_SEAL,
    INVITE_PSK,
    INVITE_TAG,
    INVITE_REPLY,
    INVITE_KNOCK,
    INVITE_DHT,
    INVITE_ONION,
    INVITE_BUNDLE,
    INVITE_ACCESS,
    ACCOUNT_AIK,
    ACCOUNT_BACKUP,
    RECOVERY_TAG,
    RECOVERY_DHT,
    SAFETY_CODE,
    SESSION_HINT,
    SESSION_CONTENT,
    SESSION_SETUP,
];

/// Domain strings that are not Hushpeer labels (spec §5.4).
pub mod external {
    /// Tag kind codes (ALGORITHMS §1).
    pub const TAG_DEV: &[u8] = b"dev";
    pub const TAG_MBOX: &[u8] = b"mbox";
    pub const TAG_GRP: &[u8] = b"grp";
    /// Mutual-contact token prefix (HLD §5.3).
    pub const INTRO: &[u8] = b"intro";
    /// X-Wing combiner label (draft-connolly-cfrg-xwing-kem-11 §5.3): `\./` ‖ `/^\`.
    pub const XWING_LABEL: &[u8; 6] = b"\\.//^\\";
    /// Tor rend-spec-v3 A.2, blinded signing-key prefix (M0 approval Q2).
    pub const TOR_BLIND_PREFIX: &[u8] = b"Derive temporary signing key hash input";

    pub const ALL: &[&[u8]] = &[TAG_DEV, TAG_MBOX, TAG_GRP, INTRO, XWING_LABEL, TOR_BLIND_PREFIX];
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn labels_are_unique_and_well_formed() {
        let mut seen = HashSet::new();
        for l in ALL {
            let s = l.as_str();
            assert!(seen.insert(s), "duplicate label {s}");
            assert!(s.is_ascii() && s.len() <= 64, "{s}");
            let parts: Vec<&str> = s.split('/').collect();
            assert_eq!(parts.len(), 4, "{s}");
            assert_eq!(&parts[..2], &["hushpeer", "v1"], "{s}");
            for p in &parts[2..] {
                assert!(!p.is_empty() && p.bytes().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-'), "{s}");
            }
        }
        let mut ext = HashSet::new();
        for e in external::ALL {
            assert!(ext.insert(*e));
            assert!(!seen.contains(core::str::from_utf8(e).unwrap()));
        }
        assert_eq!(external::XWING_LABEL, &[0x5c, 0x2e, 0x2f, 0x2f, 0x5e, 0x5c]);
    }
}
