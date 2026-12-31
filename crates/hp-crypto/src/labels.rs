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
/// M4 §4.4: the knock infohash `BLAKE3(label ‖ addr_key ‖ device_id ‖ slot_be8)[..20]`.
pub const NET_KNOCK: Label = Label("hushpeer/v1/net/knock");
/// M4 §4.2: the relay swarm infohash `BLAKE3(label ‖ day_be4)[..20]`.
pub const NET_RELAY_SWARM: Label = Label("hushpeer/v1/net/relay-swarm");
/// M4 §4.2: the relay proof of work (its Argon2id salt is the first 16 B of BLAKE3(label)).
pub const NET_RELAY_POW: Label = Label("hushpeer/v1/net/relay-pow");
/// M4 §5: `RelayHello` signature context.
pub const NET_RELAY_HELLO: Label = Label("hushpeer/v1/net/relay-hello");
/// M4 §4.5: the punch request's sealing key.
pub const NET_PUNCH: Label = Label("hushpeer/v1/net/punch");
/// M4 §6.1: `IH_tag(T) = BLAKE3(label ‖ T)[..20]`, announced by an anchor serving T for a
/// connected client.
pub const NET_TAG: Label = Label("hushpeer/v1/net/tag");
/// M4 §6.1: `IH_held(T)`, announced by a device holding bundles on T for a disconnected client.
pub const NET_HELD: Label = Label("hushpeer/v1/net/held");
/// M4 §6.6 (P2): the weekly recovery tag, `keyed_hash(derive_key(NET_RECOVERY_TAG, root_seed), week_be4)[..8]`.
pub const NET_RECOVERY_TAG: Label = Label("hushpeer/v1/net/recovery-tag");
/// M4 §6.6: associated data of the sealed account-state backup (with its recovery tag).
pub const NET_RECOVERY_BACKUP: Label = Label("hushpeer/v1/net/recovery-backup");
pub const INVITE_PSK: Label = Label("hushpeer/v1/invite/psk");
pub const INVITE_TAG: Label = Label("hushpeer/v1/invite/tag");
pub const INVITE_REPLY: Label = Label("hushpeer/v1/invite/reply");
pub const INVITE_KNOCK: Label = Label("hushpeer/v1/invite/knock");
pub const INVITE_DHT: Label = Label("hushpeer/v1/invite/dht");
pub const INVITE_ONION: Label = Label("hushpeer/v1/invite/onion");
pub const INVITE_BUNDLE: Label = Label("hushpeer/v1/invite/bundle");
pub const INVITE_ACCESS: Label = Label("hushpeer/v1/invite/access");
/// M4 §15.28: `invite_punch_key`, which seals a single-use invite's `InvitePunch`: only holders of
/// the link can make one its inviter accepts.
pub const INVITE_PUNCH: Label = Label("hushpeer/v1/invite/punch");
/// The key in each copy of the user's link: its tag, and the mask over what it says (M5c §3.1).
pub const INVITE_KEY_TAG: Label = Label("hushpeer/v1/invite/key-tag");
pub const INVITE_KEY_MASK: Label = Label("hushpeer/v1/invite/key-mask");
/// M5c layouts §1: where a request with a key goes, `DERIVE(label, key_secret ‖ u8(i))[..8]`, `i` the
/// lowest two bits of the key's number.
pub const INVITE_KEY_LISTEN: Label = Label("hushpeer/v1/invite/key-listen");
/// M5c §3.3: an introduction's word, `KEYED(DERIVE(label, reintro_secret ‖ tag_key), V ‖ day ‖ n ‖
/// account)[..16]`.
pub const INTRO_WORD: Label = Label("hushpeer/v1/intro/word");
/// M5c §3.3: where a request with an introduction goes, `DERIVE(label, tag_key of V ‖ week)[..8]`.
pub const INTRO_TAG: Label = Label("hushpeer/v1/intro/tag");
/// M5c §2.1: `s_id = DERIVE(label, s)[..8]`, by which both sides name one block.
pub const BLOCK_ID: Label = Label("hushpeer/v1/block/id");
/// M5c §2.4: the tag of the unblock object, `DERIVE(label, s ‖ week)[..8]`.
pub const BLOCK_TAG: Label = Label("hushpeer/v1/block/tag");
/// M5c §2.4: its key, `DERIVE(label, s ‖ week)`.
pub const BLOCK_SEAL: Label = Label("hushpeer/v1/block/seal");
pub const ACCOUNT_AIK: Label = Label("hushpeer/v1/identity/aik");
/// M4c spec §3.1: the AIK's SLH-DSA-SHA2-128s seed, `derive_key::<48>(label, root_seed)`.
pub const ACCOUNT_AIK_SLH: Label = Label("hushpeer/v1/identity/aik-slh");
pub const ACCOUNT_BACKUP: Label = Label("hushpeer/v1/identity/backup-key");
pub const RECOVERY_TAG: Label = Label("hushpeer/v1/identity/recovery-tag");
pub const RECOVERY_DHT: Label = Label("hushpeer/v1/identity/recovery-dht");
pub const SAFETY_CODE: Label = Label("hushpeer/v1/identity/safety-code");
pub const SESSION_HINT: Label = Label("hushpeer/v1/session/hint");
pub const SESSION_CONTENT: Label = Label("hushpeer/v1/session/content");
// M1a spec §11.
/// Main database key from the device master key.
pub const STORE_DB_KEY: Label = Label("hushpeer/v1/store/db-key");
/// Relay store key from the device master key.
pub const STORE_RELAY_DB_KEY: Label = Label("hushpeer/v1/store/relay-db-key");
/// Key of the sealed columns from the device master key.
pub const STORE_COLUMN_KEY: Label = Label("hushpeer/v1/store/column-key");
/// Challenge of the contact-request work puzzle.
pub const REQUEST_PUZZLE: Label = Label("hushpeer/v1/invite/puzzle");
// M1b spec §2.3.
/// First-stage key of the setup's identity block (HKDF, M0 `kdf` convention).
pub const SESSION_SETUP_ID: Label = Label("hushpeer/v1/session/setup-id");
/// Message id (BLAKE3 derive-key).
pub const SESSION_MESSAGE_ID: Label = Label("hushpeer/v1/session/message-id");
/// Fragment object id.
pub const SESSION_OBJECT_ID: Label = Label("hushpeer/v1/session/object-id");
/// Content id from the content key (C4).
pub const SESSION_CONTENT_ID: Label = Label("hushpeer/v1/session/content-id");
/// Deterministic test generator of the M1 scripts (M1b §13.1). Test drivers only.
pub const TEST_DRBG: Label = Label("hushpeer/v1/test/drbg");
/// Routing ack secret of a ratchet message, from its message key (M2 spec §4.2).
pub const SESSION_ACK: Label = Label("hushpeer/v1/session/ack");
/// Routing ack secret of fragment `i` of a setup message, from the setup secret (M2 step-0 answers).
pub const SESSION_ACK_FRAGMENT: Label = Label("hushpeer/v1/session/ack-fragment");
/// Hash of a fragment in the list of its object's first one (M1b §6.4).
pub const SESSION_FRAGMENT: Label = Label("hushpeer/v1/session/fragment");
/// What goes round as a bundle's ack, from the ack secret and the bundle's slot 0 (M1b §6.7).
pub const SESSION_ACK_TAG: Label = Label("hushpeer/v1/session/ack-tag");
/// The keys of an envelope's cover, from the secret behind the bundle's slot 0 (M1b §6.7).
pub const ENVELOPE_COVER: Label = Label("hushpeer/v1/session/envelope-cover");
/// Per-link salt of ack offers and summary vectors (M2 spec §3.6).
pub const ROUTE_LINK_SALT: Label = Label("hushpeer/v1/route/link-salt");
/// M4 §15.15: a link's binding, `derive_key(label, link_secret)[..16]`, which a contact names
/// inside the end-to-end session to show it is the other end of that link.
pub const ROUTE_LINK_BINDING: Label = Label("hushpeer/v1/route/link-binding");
/// Simulator streams, identities and link keys (M2 spec §2.2, §12). Simulator only.
pub const SIM_RNG: Label = Label("hushpeer/v1/sim/rng");
pub const SIM_KEY: Label = Label("hushpeer/v1/sim/key");
pub const SIM_LINK: Label = Label("hushpeer/v1/sim/link");
/// Node identity seeds, fresh at every rotation (M3 spec §2.3).
pub const LINK_NODE_ED: Label = Label("hushpeer/v1/link/node-ed");
pub const LINK_NODE_X: Label = Label("hushpeer/v1/link/node-x");
/// The public mask key of the handshake phase (M3 spec §2.4.3).
pub const LINK_MASK_PUBLIC: Label = Label("hushpeer/v1/link/len-mask-public");
/// The tag of an invite bundle carried on the LAN, from the invite seed (M3 V8).
pub const INVITE_LAN_BUNDLE: Label = Label("hushpeer/v1/invite/lan-bundle");

/// M4c spec §3.1: XWH's seed split, `xw_seed ‖ hqc_seed = derive_key::<64>(label, s)`.
pub const XWH_SEED: Label = Label("hushpeer/v1/crypto/xwh-seed");
/// M4c spec §3.1: XWH's combiner label, the last input of its SHA3-256 (22 bytes, no length
/// prefix), as X-Wing's own label ends its combiner.
pub const XWH_LABEL: Label = Label("hushpeer/v1/crypto/xwh");

// HKDF labels, inside handshakes and ratchets (spec §5.3).
pub const SESSION_SETUP: Label = Label("hushpeer/v1/session/setup");

// M5a device link (docs/spec/M5a-devices-mailboxes.md §2.3, §2.7, §7.6).
/// `commit = BLAKE3(label ‖ pk_E)`: plain hash with the label as prefix.
pub const DEVLINK_COMMIT: Label = Label("hushpeer/v1/devlink/commit");
/// Key of `Hello.proof = BLAKE3-keyed(derive_key(label, commit), pk_N ‖ nonce_N)`.
pub const DEVLINK_HELLO: Label = Label("hushpeer/v1/devlink/hello");
/// `prk = derive_key(label, commit ‖ th_3' ‖ ss_1 ‖ ss_2)`.
pub const DEVLINK_KEY: Label = Label("hushpeer/v1/devlink/key");
pub const DEVLINK_MAC_N: Label = Label("hushpeer/v1/devlink/mac-n");
pub const DEVLINK_MAC_E: Label = Label("hushpeer/v1/devlink/mac-e");
/// Sealed-phase key, E → N.
pub const DEVLINK_SEAL_EN: Label = Label("hushpeer/v1/devlink/seal-en");
/// Sealed-phase key, N → E.
pub const DEVLINK_SEAL_NE: Label = Label("hushpeer/v1/devlink/seal-ne");
/// The short code: `derive_key(label, prk)` read as a big-endian u64, modulo 10⁶.
pub const DEVLINK_SAS: Label = Label("hushpeer/v1/devlink/sas");
pub const DEVLINK_RESUME: Label = Label("hushpeer/v1/devlink/resume");
pub const DEVLINK_RESUME_ID: Label = Label("hushpeer/v1/devlink/resume-id");
pub const DEVLINK_RESUME_KEY: Label = Label("hushpeer/v1/devlink/resume-key");
/// M5a §2.7: `derive_key(label, resume_secret)`, the seed of E's LAN identity after a restart.
pub const DEVLINK_RESUME_NODE: Label = Label("hushpeer/v1/devlink/resume-node");
/// M5a §6.3: the `Reintroduce` object key.
pub const IDENTITY_REINTRODUCE: Label = Label("hushpeer/v1/identity/reintroduce");
/// M5a §6.3: `reintro_secret = derive_key(label, S ‖ TH)` of the contact request's session.
pub const IDENTITY_REINTRO_SECRET: Label = Label("hushpeer/v1/identity/reintro-secret");
/// M5a §6.1 (provisional): the tag of piece `i` of a week's sealed backup v2,
/// `keyed_hash(derive_key(label, root_seed), week_be4 ‖ u8(i))[..8]`, apart from the version 1 recovery tag.
pub const IDENTITY_BACKUP_PIECE: Label = Label("hushpeer/v1/identity/backup-piece");
/// M5a §6.3: the account beacon key `BK`, an Ed25519 key with seed `derive_key(label,
/// beacon_seed)`.
pub const IDENTITY_BEACON: Label = Label("hushpeer/v1/identity/beacon");
/// M5a §6.3: the beacon's blinding factor, `h = H(label ‖ addr_key ‖ BK_pub ‖ epoch)`.
pub const IDENTITY_BEACON_BLIND: Label = Label("hushpeer/v1/identity/beacon-blind");
/// M5a §6.3: the beacon value's key, `derive_key(label, addr_key ‖ epoch_be8)`.
pub const IDENTITY_BEACON_SEAL: Label = Label("hushpeer/v1/identity/beacon-seal");
/// M5a §6.3: the manifest object's piece tags, `keyed_hash(derive_key(label, object_key),
/// u8(i))[..8]`.
pub const IDENTITY_MANIFEST_OBJECT: Label = Label("hushpeer/v1/identity/manifest-object");
/// M5a §6.3: the live reintroduction handshake's key, `k_pair = derive_key(label,
/// reintro_secret)`.
pub const IDENTITY_REINTRO_LINK: Label = Label("hushpeer/v1/identity/reintro-link");
// M5a §4.4: lost sync ops (orch, 2026-12-16).
/// `sync_hash_key = derive_key(label, root_seed)`, made at creation, linking and restore; the key
/// of `key_hash = BLAKE3-keyed(sync_hash_key, kind ‖ key)[..8]`.
pub const SYNC_KEY_HASH: Label = Label("hushpeer/v1/sync/key-hash");
/// One kind's digest, `derive_key(label, kind ‖ entries)[..16]`.
pub const SYNC_DIGEST: Label = Label("hushpeer/v1/sync/digest");

// M5b groups (docs/spec/M5b-layouts.md §7).
/// `inbox_key = derive_key(label, group_secret ‖ account_id)`: every member's address key in a group.
pub const GROUP_INBOX: Label = Label("hushpeer/v1/group/inbox");
/// `mbox_key(i) = derive_key(label, inbox_key ‖ u8(i))`.
pub const GROUP_MBOX: Label = Label("hushpeer/v1/group/mbox");
/// `door_sub(s) = derive_key(label, door_key ‖ u8(s))`.
pub const GROUP_DOOR: Label = Label("hushpeer/v1/group/door");
/// The key of a door's notice, `derive_key(label, door_key)`.
pub const GROUP_DOOR_SEAL: Label = Label("hushpeer/v1/group/door-seal");
/// Two secrets made at the same moment, `derive_key(label, smaller ‖ larger)`.
pub const GROUP_MERGE: Label = Label("hushpeer/v1/group/merge");
/// The 4 bytes by which a message names a secret.
pub const GROUP_SECRET_ID: Label = Label("hushpeer/v1/group/secret-id");
/// What `RotateSecret` says of a secret or a door key.
pub const GROUP_SECRET_HASH: Label = Label("hushpeer/v1/group/secret-hash");
/// A group message's id.
pub const GROUP_MESSAGE_ID: Label = Label("hushpeer/v1/group/message-id");
/// Key and nonce of one envelope `0x17`, from its chain key.
pub const GROUP_MESSAGE: Label = Label("hushpeer/v1/group/message");
/// The next chain key.
pub const GROUP_CHAIN: Label = Label("hushpeer/v1/group/chain");
/// An envelope's hint, `derive_key(label, hint_key ‖ u32(n))[..8]`.
pub const GROUP_HINT: Label = Label("hushpeer/v1/group/hint");
/// The key for the acks of `0x17` from one device to another in a group.
pub const GROUP_ACK: Label = Label("hushpeer/v1/group/ack");
/// `cut_id = derive_key(label, salt ‖ account_id ‖ device_id)[..8]` in a cut-off.
pub const GROUP_CUT: Label = Label("hushpeer/v1/group/cut");
/// The key that covers by which copy of a link somebody came (spec §9.1).
pub const GROUP_CAME: Label = Label("hushpeer/v1/group/came-by");
/// An operation's hash.
pub const GROUP_OP: Label = Label("hushpeer/v1/group/op");
/// The hash of a device's key for operations, and of a join key.
pub const GROUP_OP_KEY: Label = Label("hushpeer/v1/group/op-key");
/// The join key's seed, `derive_key::<64>(label, join_seed)` as `ed_seed ‖ ξ` (orch, 8205331934).
pub const GROUP_JOIN_KEY: Label = Label("hushpeer/v1/group/join-key");
/// `state` of `Heads` and of `state_tag`.
pub const GROUP_STATE: Label = Label("hushpeer/v1/group/state");
/// `state_tag = derive_key(label, log ‖ state)[..8]`.
pub const GROUP_STATE_TAG: Label = Label("hushpeer/v1/group/state-tag");
/// `log = derive_key(label, group_id ‖ the heads, ascending)[..8]`.
pub const GROUP_LOG_TAG: Label = Label("hushpeer/v1/group/log-tag");
/// Signature label: a device's Ed25519 over an envelope `0x17`.
pub const SIG_GROUP_MESSAGE: Label = Label("hushpeer/v1/group/message-sig");
/// Signature label: the hybrid signature over an operation's hash.
pub const SIG_GROUP_OP: Label = Label("hushpeer/v1/group/op-sig");
/// Signature label: the join key's hybrid signature over an operation's hash.
pub const SIG_GROUP_JOIN: Label = Label("hushpeer/v1/group/join-sig");

/// Every Hushpeer label, for the uniqueness test.
pub const ALL: &[Label] = &[
    SIG_MANIFEST,
    SIG_PREKEY,
    ROUTE_SALT,
    PRESENCE_BLIND,
    PRESENCE_SEAL,
    NET_KNOCK,
    NET_RELAY_SWARM,
    NET_RELAY_POW,
    NET_RELAY_HELLO,
    NET_PUNCH,
    NET_TAG,
    NET_HELD,
    NET_RECOVERY_TAG,
    NET_RECOVERY_BACKUP,
    INVITE_PSK,
    INVITE_TAG,
    INVITE_REPLY,
    INVITE_KNOCK,
    INVITE_DHT,
    INVITE_ONION,
    INVITE_BUNDLE,
    INVITE_ACCESS,
    INVITE_PUNCH,
    INVITE_KEY_TAG,
    INVITE_KEY_MASK,
    INVITE_KEY_LISTEN,
    INTRO_WORD,
    INTRO_TAG,
    BLOCK_ID,
    BLOCK_TAG,
    BLOCK_SEAL,
    ACCOUNT_AIK,
    ACCOUNT_AIK_SLH,
    ACCOUNT_BACKUP,
    RECOVERY_TAG,
    RECOVERY_DHT,
    SAFETY_CODE,
    SESSION_HINT,
    SESSION_CONTENT,
    STORE_DB_KEY,
    STORE_RELAY_DB_KEY,
    STORE_COLUMN_KEY,
    REQUEST_PUZZLE,
    SESSION_SETUP_ID,
    SESSION_MESSAGE_ID,
    SESSION_OBJECT_ID,
    SESSION_CONTENT_ID,
    TEST_DRBG,
    SESSION_ACK,
    SESSION_ACK_FRAGMENT,
    SESSION_FRAGMENT,
    SESSION_ACK_TAG,
    ENVELOPE_COVER,
    ROUTE_LINK_SALT,
    ROUTE_LINK_BINDING,
    SIM_RNG,
    SIM_KEY,
    SIM_LINK,
    SESSION_SETUP,
    LINK_NODE_ED,
    LINK_NODE_X,
    LINK_MASK_PUBLIC,
    INVITE_LAN_BUNDLE,
    XWH_SEED,
    XWH_LABEL,
    DEVLINK_COMMIT,
    DEVLINK_HELLO,
    DEVLINK_KEY,
    DEVLINK_MAC_N,
    DEVLINK_MAC_E,
    DEVLINK_SEAL_EN,
    DEVLINK_SEAL_NE,
    DEVLINK_SAS,
    DEVLINK_RESUME,
    DEVLINK_RESUME_ID,
    DEVLINK_RESUME_KEY,
    DEVLINK_RESUME_NODE,
    IDENTITY_REINTRODUCE,
    IDENTITY_REINTRO_SECRET,
    IDENTITY_BACKUP_PIECE,
    IDENTITY_BEACON,
    IDENTITY_BEACON_BLIND,
    IDENTITY_BEACON_SEAL,
    IDENTITY_MANIFEST_OBJECT,
    IDENTITY_REINTRO_LINK,
    SYNC_KEY_HASH,
    SYNC_DIGEST,
    GROUP_INBOX,
    GROUP_MBOX,
    GROUP_DOOR,
    GROUP_DOOR_SEAL,
    GROUP_MERGE,
    GROUP_SECRET_ID,
    GROUP_SECRET_HASH,
    GROUP_MESSAGE_ID,
    GROUP_MESSAGE,
    GROUP_CHAIN,
    GROUP_HINT,
    GROUP_ACK,
    GROUP_CUT,
    GROUP_CAME,
    GROUP_OP,
    GROUP_OP_KEY,
    GROUP_JOIN_KEY,
    GROUP_STATE,
    GROUP_STATE_TAG,
    GROUP_LOG_TAG,
    SIG_GROUP_MESSAGE,
    SIG_GROUP_OP,
    SIG_GROUP_JOIN,
];

/// Triple Ratchet constants (M1b §2.3; step-0 answer A2): raw HKDF/HMAC info, no length prefix.
pub mod ratchet {
    pub const SPQR_PROTOCOL_INFO: &[u8] = b"hushpeer/v1/session/spqr";
    pub const TR_PROTOCOL_INFO: &[u8] = b"hushpeer/v1/session/tr";
    pub const BRAID_PROTOCOL_INFO: &[u8] = b"hushpeer/v1/session/braid_MLKEM768_SHA-256";
    pub const RK_HE_INFO: &[u8] = b"hushpeer/v1/session/rk-he";
    /// Signal's suffixes, verbatim (DR §7.2, Braid §2.2).
    pub const CHAIN_START: &[u8] = b"Chain Start";
    pub const CHAIN_ADD_EPOCH: &[u8] = b"Chain Add Epoch";
    pub const SCKA_KEY: &[u8] = b":SCKA Key";
    /// Hushpeer's suffix of `KDF_OK_HQC`, the epoch key of an HQC rekey epoch (M4c spec §3.4).
    pub const SCKA_KEY_HQC: &[u8] = b":SCKA Key HQC";
    /// Hushpeer's suffix for KDF_SCKA_CK (A2).
    pub const CHAIN_NEXT: &[u8] = b"Chain Next";
    /// Hash-input domain prefixes of the setup transcript (M1b §3.2, §3.6); not KDF labels.
    pub const TH1_PREFIX: &[u8] = b"hushpeer/v1/session/th1";
    pub const TH_PREFIX: &[u8] = b"hushpeer/v1/session/th";
    pub const SID_PREFIX: &[u8] = b"hushpeer/v1/session/sid";
}

/// Domain strings that are not Hushpeer labels (spec §5.4).
pub mod external {
    /// Tag kind codes (ALGORITHMS §1).
    pub const TAG_DEV: &[u8] = b"dev";
    pub const TAG_MBOX: &[u8] = b"mbox";
    pub const TAG_GRP: &[u8] = b"grp";
    /// Account tag (M2 approval C1).
    pub const TAG_ACCT: &[u8] = b"acct";
    /// A member's device tag, its mailbox tag and a door tag in a group (M5b layouts §1).
    pub const TAG_GDEV: &[u8] = b"gdev";
    pub const TAG_GMBX: &[u8] = b"gmbx";
    pub const TAG_GDOR: &[u8] = b"gdor";
    /// Mutual-contact token prefix (HLD §5.3).
    pub const INTRO: &[u8] = b"intro";
    /// X-Wing combiner label (draft-connolly-cfrg-xwing-kem-11 §5.3): `\./` ‖ `/^\`.
    pub const XWING_LABEL: &[u8; 6] = b"\\.//^\\";
    /// Tor rend-spec-v3 A.2, blinded signing-key prefix (M0 approval Q2).
    pub const TOR_BLIND_PREFIX: &[u8] = b"Derive temporary signing key hash input";

    pub const ALL: &[&[u8]] = &[TAG_DEV, TAG_MBOX, TAG_GRP, TAG_ACCT, TAG_GDEV, TAG_GMBX, TAG_GDOR, INTRO, XWING_LABEL, TOR_BLIND_PREFIX];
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
        // a tag's string comes first in what is hashed, and no length before it: none begins another
        let tags = [external::TAG_DEV, external::TAG_MBOX, external::TAG_GRP, external::TAG_ACCT, external::TAG_GDEV, external::TAG_GMBX, external::TAG_GDOR];
        for (i, a) in tags.iter().enumerate() {
            assert!(tags.iter().enumerate().all(|(j, b)| i == j || !b.starts_with(a)), "{a:?}");
        }
        assert_eq!(external::XWING_LABEL, &[0x5c, 0x2e, 0x2f, 0x2f, 0x5e, 0x5c]);
    }
}
