//! Every constant of HLD §17, under the names used there, plus the byte layout sizes of
//! `docs/spec/M0-wire-and-crypto.md` §6.
//!
//! Naming (spec §11): a §17 name with `/` becomes one constant per part; a range becomes
//! `_MIN` / `_MAX`; a value with variants gets one constant per variant. Sizes are bytes in
//! binary units (KiB, MiB, GiB; M0 approval Q7). Rates are bits per second (decimal kilo).
//! Ratios are `(numerator, denominator)` pairs; there are no floats.

use core::time::Duration;

const KIB: u64 = 1024;
const MIB: u64 = 1024 * KIB;
const GIB: u64 = 1024 * MIB;
const MIN: u64 = 60;
const HOUR: u64 = 60 * MIN;
const DAY: u64 = 24 * HOUR;

const fn secs(s: u64) -> Duration {
    Duration::from_secs(s)
}
const fn millis(ms: u64) -> Duration {
    Duration::from_millis(ms)
}

// ---------------------------------------------------------------------------------------------
// HLD §17
// ---------------------------------------------------------------------------------------------

/// Small link frame, Bluetooth (HLD §7.1).
pub const FRAME_S: usize = 512;
/// Medium link frame, every other link (HLD §7.1).
pub const FRAME_M: usize = 1024;
/// Bundle size (HLD §8.3).
pub const BUNDLE_LEN: usize = 480;
/// Every UDP datagram on a QUIC link: the masked envelope (M3 spec §2.4.3; step-0 answer (a)).
pub const QUIC_DATAGRAM_LEN: usize = 1252;
/// QUIC's fixed MTU inside the envelope (M3 spec §2.4.2).
pub const QUIC_MTU: usize = QUIC_DATAGRAM_LEN - 2;
/// Link identity rotation on LAN links, as on radio (M3 spec §2.3).
pub const NODE_KEY_ROTATION_LAN: Duration = secs(15 * MIN);
/// QUIC link timers (M3 spec §2.4.2, §2.7).
pub const LINK_CONNECT_TIMEOUT: Duration = secs(10);
pub const LINK_IDLE_TIMEOUT: Duration = secs(30);
/// The node takes no more from its router for a link while so many of its frames wait (M4 §5): more
/// than a second's worth on a link of 2 Mbit/s. An implementation constant.
pub const LINK_FRAMES_WAIT_MAX: usize = 256;
pub const LINK_KEEPALIVE: Duration = secs(10);
pub const LINK_DIAL_BACKOFF: Duration = secs(3);
pub const LINK_RECONNECT_MAX: Duration = secs(30);
/// Envelope receive hold for datagrams no key opens yet (M3 spec §2.4.3, V3).
pub const MASK_HOLD: Duration = millis(200);
pub const MASK_HOLD_MAX: usize = 64;
/// How long the public mask stays acceptable after the first keyed datagram (M3 spec §2.4.3).
pub const MASK_PUBLIC_GRACE: Duration = secs(10);
/// Message features (M3 spec §6.3, §5.9).
pub const RECEIPT_BATCH: Duration = secs(1);
pub const TYPING_RESEND: Duration = secs(5);
pub const TYPING_TIMEOUT: Duration = secs(8);
pub const PREVIEW_MAX_BYTES: usize = 1 << 20;
pub const PREVIEW_TIMEOUT: Duration = secs(5);
pub const PREVIEW_REDIRECTS_MAX: u32 = 5;
pub const PREVIEW_URL_MAX: usize = 2048;
pub const PREVIEW_TITLE_MAX: usize = 200;
pub const PREVIEW_DESC_MAX: usize = 500;
/// Contribution policy re-evaluation (ALGORITHMS §8).
pub const POLICY_EVAL: Duration = secs(60);
/// Routing tag length (HLD §8.1).
pub const TAG_LEN: usize = 8;
/// Tag slots per bundle (HLD §8.3).
pub const TAG_SLOTS: usize = 5;
/// Tag epoch (HLD §8.1).
pub const TAG_EPOCH: Duration = secs(DAY);
/// Epochs a device listens for: current + 3 (HLD §8.1).
pub const TAG_LISTEN_EPOCHS: u32 = 4;
/// Maximum bundle lifetime on strangers' devices (HLD §7.4, §8.1).
pub const BUNDLE_MAX_LIFETIME: Duration = secs(72 * HOUR);
/// Maximum bundle lifetime in mailboxes (HLD §8.4).
pub const BUNDLE_MAX_LIFETIME_MAILBOX: Duration = secs(30 * DAY);
/// Initial spray copies (HLD §8.4, ALGORITHMS §4.2).
pub const SPRAY_COPIES: u8 = 8;
/// Initial spray copies for priority-0 bundles (HLD §8.4, ALGORITHMS §4.2).
pub const SPRAY_COPIES_PRIORITY: u8 = 12;
/// Live horizon in links (HLD §8.2, ALGORITHMS §5).
pub const LIVE_HORIZON: u32 = 2;
/// Interest filter size in bits (HLD §8.2, ALGORITHMS §1).
pub const FILTER_BITS: u32 = 32_768;
/// Positions per tag in the interest filter (ALGORITHMS §1).
pub const FILTER_HASHES: u32 = 4;
/// Public filter salt period (HLD §8.2, ALGORITHMS §1).
pub const FILTER_SALT_PERIOD: Duration = secs(HOUR);
/// Heard-sketch bucket size in bits, kept and sent unfolded on every link (ALGORITHMS §2;
/// M2 scale answer G3: folding to 2^14 / 2^13 saturated the sketch at hubs).
pub const HEARD_BITS: u32 = 32_768;
/// Heard-sketch bucket length (ALGORITHMS §2).
pub const HEARD_BUCKET: Duration = secs(30 * MIN);
/// Heard-sketch bucket count (ALGORITHMS §2).
pub const HEARD_BUCKET_COUNT: u32 = 4;
/// Heard-sketch buckets that count as recent (ALGORITHMS §2).
pub const HEARD_BUCKET_USEFUL: u32 = 2;
/// Fill above which a heard-sketch bucket is treated as unknown, percent (ALGORITHMS §2).
pub const HEARD_SATURATION: u8 = 35;
/// Most bits set in an interest filter; one with more counts as not sent (ALGORITHMS §1). 25 % of
/// 2^15: a bundle's 4 tags match such a filter by chance in 1.6 % of cases.
pub const INTEREST_BITS_MAX: u32 = 8_192;
/// Most bits that the filters of one link may set together within one salt period.
pub const INTEREST_BITS_PERIOD_MAX: u32 = 2 * INTEREST_BITS_MAX;
/// Most tags a device puts into its interest filter (ALGORITHMS §1): its own first, then those of the
/// owners it is a mailbox for, then those of its anchor clients.
pub const LISTEN_TAGS_MAX: u32 = 2_000;
/// Focus margin in buckets (ALGORITHMS §4.2).
pub const FOCUS_MARGIN: u32 = 0;
/// Fill above which a reachability filter is treated as unknown, percent (ALGORITHMS §5).
pub const REACH_SATURATION: u8 = 50;
/// Link identity rotation on radio links (HLD §7.1).
pub const NODE_KEY_ROTATION_RADIO: Duration = secs(15 * MIN);
/// Link identity rotation on internet links (HLD §7.1).
pub const NODE_KEY_ROTATION_INTERNET: Duration = secs(DAY);
/// HLink resumption ticket lifetime (HLD §7.1).
pub const HLINK_TICKET_LIFETIME: Duration = secs(DAY);
/// Postage bits for message-kind bundles (HLD §8.4).
pub const POSTAGE_BITS_MSG: u8 = 22;
/// Postage bits for symbol bundles (HLD §8.4).
pub const POSTAGE_BITS_SYMBOL: u8 = 16;
/// Default relay store size (HLD §8.4).
pub const RELAY_STORE_DEFAULT: u64 = 200 * MIB;
/// Maximum mailboxes per account (HLD §8.4).
pub const MAILBOXES_MAX: u32 = 5;
/// Mailbox tags per bundle (HLD §8.4).
pub const MAILBOXES_PER_BUNDLE: u32 = 3;
/// Mailbox storage per owner (HLD §8.4, D20).
pub const MAILBOX_QUOTA_PER_OWNER: u64 = 100 * MIB;
/// What bundles whose cover a mailbox can't check may take of an owner's quota: requests, answers, and
/// what goes under a set that the mailbox doesn't have (M5a §5.4). Implementation.
pub const MAILBOX_UNCHECKED_QUOTA: u64 = MIB;
/// Bundles that one `MAILBOX_FETCHED` names at most (M1b §6.7).
pub const MAILBOX_FETCHED_MAX: usize = 50;
/// One of them at most in this time, for each device of a mailbox (M1b §6.7). Implementation.
pub const MAILBOX_FETCHED_EVERY: Duration = secs(MIN);
/// Total mailbox storage on a phone (HLD §8.4).
pub const MAILBOX_TOTAL_CAP_PHONE: u64 = GIB;
/// Total mailbox storage on a desktop (HLD §8.4).
pub const MAILBOX_TOTAL_CAP_DESKTOP: u64 = 4 * GIB;
/// Total mailbox storage never exceeds this share of free disk, percent (HLD §8.4).
pub const MAILBOX_TOTAL_CAP_FREE_DISK_PERCENT: u8 = 10;
/// Largest attachment, images and video only (HLD §11, D19).
pub const ATTACHMENT_MAX: u64 = 4 * GIB;
/// Relay rate cap on metered networks, bit/s (HLD §7.4).
pub const RELAY_RATE_CAP_METERED: u64 = 128_000;
/// Relay daily cap on metered networks (HLD §7.4).
pub const RELAY_DAILY_CAP_METERED: u64 = 300 * MIB;
/// Relay rate cap, bit/s (HLD §7.4).
pub const RELAY_RATE_CAP: u64 = 256_000;
/// Relay daily cap (HLD §7.4).
pub const RELAY_DAILY_CAP: u64 = 2 * GIB;
/// Below this battery level, percent, contribution is reduced (HLD §7.4, ALGORITHMS §8).
pub const CONTRIB_BATTERY_REDUCED: u8 = 50;
/// Below this battery level, percent, contribution pauses (HLD §7.4, ALGORITHMS §8).
pub const CONTRIB_BATTERY_PAUSED: u8 = 20;
/// Edit window (HLD §6.5).
pub const EDIT_WINDOW: Duration = secs(DAY);
/// Largest link-preview fetch (HLD §6.5).
pub const LINK_PREVIEW_MAX: u64 = MIB;
/// Longest link-preview fetch (HLD §6.5).
pub const LINK_PREVIEW_MAX_TIME: Duration = secs(5);
/// Presence record epoch (HLD §7.2).
pub const PRESENCE_EPOCH: Duration = secs(6 * HOUR);
/// IPv6 addresses per presence record (HLD §7.2).
pub const PRESENCE_MAX_IPV6: u8 = 3;
/// Initial `hops_left` of a bundle; provisional until M2 (HLD §17).
pub const BUNDLE_HOPS_INITIAL: u8 = 32;
/// Devices per manifest (HLD §5.1).
pub const MANIFEST_MAX_DEVICES: u8 = 8;
/// Revoked entries per manifest (HLD §5.1).
pub const MANIFEST_MAX_REVOKED: u8 = 32;
/// Presence republish interval (HLD §7.2).
pub const PRESENCE_REPUBLISH: Duration = secs(45 * MIN);
/// DHT knock slot (HLD §7.3).
pub const KNOCK_SLOT: Duration = secs(10 * MIN);
/// Fast DHT knock poll (owner decision, M4 C2): while the device has an open invite of its own
/// or the app is in the foreground, unless metered, Paused or in battery saver.
pub const KNOCK_POLL_FAST: Duration = secs(3);
/// DHT knock poll interval (HLD §7.3).
pub const KNOCK_POLL: Duration = secs(30);
/// Minimum anchors (HLD §7.4).
pub const ANCHORS_MIN: u8 = 2;
/// Maximum anchors (HLD §7.4).
pub const ANCHORS_MAX: u8 = 3;
/// Hole-punch window (HLD §7.3).
pub const PUNCH_WINDOW: Duration = secs(5);
/// Mix circuit hops (HLD §9.2).
pub const CIRCUIT_HOPS: u8 = 3;
/// Mix circuit lifetime (HLD §9.2).
pub const CIRCUIT_LIFETIME: Duration = secs(10 * MIN);
/// Mean mixing delay per hop (HLD §9.2).
pub const MIX_DELAY_MEAN_PER_HOP: Duration = millis(500);
/// Cover traffic rate, cells per second (HLD §9.2).
pub const COVER_RATE: (u32, u32) = (1, 2);
/// Guard lifetime (HLD §9.3).
pub const GUARD_LIFETIME: Duration = secs(30 * DAY);
/// Signed prekey rotation (HLD §5.1).
pub const SPK_ROTATION: Duration = secs(7 * DAY);
/// Every this many epochs the ML-KEM Braid also carries an HQC rekey: epoch `e` is a rekey
/// epoch iff `e % HQC_REKEY_EPOCHS == 0` (HLD §6.2; M4c spec D6, S7 §9.4).
pub const HQC_REKEY_EPOCHS: u64 = 30;
/// Group sender key rotation by time (HLD §10.2).
pub const SENDER_KEY_ROTATION: Duration = secs(7 * DAY);
/// Group sender key rotation by message count (HLD §10.2).
pub const SENDER_KEY_ROTATION_MSGS: u32 = 1000;
/// Skipped message keys kept per chain (HLD §6.2).
pub const MAX_SKIPPED_KEYS: u32 = 2000;
/// Group size cap (HLD §10, D4).
pub const GROUP_MAX_MEMBERS: u32 = 250;
/// PRM symbol size for layers up to 256 KiB (HLD §11).
pub const PRM_SYMBOL_SMALL: usize = 320;
/// PRM symbol size above that, fast links only (HLD §11).
pub const PRM_SYMBOL_LARGE: usize = 960;
/// PRM redundancy for L1 (HLD §11).
pub const PRM_REDUNDANCY_L1: (u32, u32) = (1, 1);
/// PRM redundancy for L2 (HLD §11).
pub const PRM_REDUNDANCY_L2: (u32, u32) = (3, 10);
/// Most that strangers' devices carry per message (HLD §11).
pub const PRM_STRANGER_CAP: u64 = 256 * KIB;
/// Promotion horizon (HLD §11, ALGORITHMS §12).
pub const PRM_PROMOTE_HORIZON: Duration = secs(10 * MIN);
/// Trusted-contact recovery delay (HLD §5.5).
pub const RECOVERY_DELAY: Duration = secs(48 * HOUR);
/// Default recovery threshold (HLD §5.5).
pub const GUARDIANS_THRESHOLD: u8 = 3;
/// Default number of guardians (HLD §5.5).
pub const GUARDIANS_COUNT: u8 = 5;
/// Single-use invite lifetime (HLD §5.3).
pub const INVITE_LIFETIME: Duration = secs(7 * DAY);
/// Holding quota per client at an anchor (HLD §7.4).
pub const ANCHOR_HOLD_QUOTA: u64 = 256 * KIB;
/// Reusable-link prekey rotation (HLD §5.3).
pub const REUSABLE_PREKEY_ROTATION: Duration = secs(7 * DAY);
/// Grace period for the previous reusable-link prekey (HLD §5.3).
pub const REUSABLE_PREKEY_GRACE: Duration = secs(7 * DAY);
/// Requests kept per reusable link on the inviter's device (HLD §5.3).
pub const REQUEST_INBOX_MAX: u32 = 5000;
/// Base request work level `w` (HLD §5.3). Argon2id parameters: `hp-crypto::params`.
pub const REQUEST_WORK_BASE: u8 = 5;
/// Maximum request work level (HLD §5.3).
pub const REQUEST_WORK_MAX: u8 = 12;
/// Cheap postage on requests, bits (HLD §5.3).
pub const REQUEST_WORK_POSTAGE_BITS: u8 = 12;
/// Unacknowledged requests are re-sent after this (HLD §5.3).
pub const REQUEST_RETRY_ESCALATE: Duration = secs(6 * HOUR);
/// Work level increase per re-send (HLD §5.3).
pub const REQUEST_RETRY_ESCALATE_STEP: u8 = 1;
/// Request quota per reserved invite tag (HLD §7.4). 232 KiB since M4c (spec D7, owner Q2): a
/// tag still holds 18 contact requests of 24 bundles each.
pub const INVITE_TAG_QUOTA: u64 = 232 * KIB;
/// Mutual-contact tokens per request (HLD §5.3).
pub const INTRO_TOKENS: u32 = 48;
/// Length of one mutual-contact token (HLD §5.3).
pub const INTRO_TOKEN_LEN: usize = 16;
/// Flood threshold: requests in the window (HLD §5.3, ALGORITHMS §14).
pub const FLOOD_THRESHOLD_COUNT: u32 = 20;
/// Flood threshold window (HLD §5.3).
pub const FLOOD_THRESHOLD_WINDOW: Duration = secs(DAY);
/// Flood threshold relative to the trailing weekly mean (HLD §5.3).
pub const FLOOD_THRESHOLD_FACTOR: u32 = 5;
/// Work increase in protected mode (HLD §5.3).
pub const PROTECTED_MODE_WORK_INCREASE: u8 = 3;
/// Quiet period that ends protected mode (HLD §5.3).
pub const PROTECTED_MODE_QUIET: Duration = secs(72 * HOUR);
/// How long the door for public copies of the user's link is shut at the first comeback (M5c §3.4).
pub const DOOR_FIRST: Duration = secs(2 * HOUR);
/// Each further comeback shuts it this many times as long (M5c §3.4).
pub const DOOR_FACTOR: u64 = 12;
/// The longest that it is ever shut (M5c §3.4).
pub const DOOR_MAX: Duration = secs(60 * DAY);
/// What the door remembers halves in this time (M5c §3.4). `hp-identity` `door.rs` has a table for it.
pub const DOOR_HALF: Duration = secs(30 * DAY);
/// How long a friend's introductions don't count after somebody they sent turned out to be a pest,
/// and how long if it happens again (M5c §3.3).
pub const INTRO_REST: [Duration; 2] = [secs(90 * DAY), secs(365 * DAY)];
/// The key in each copy of the user's link, and the tag in it (M5c §3.1).
pub const INVITE_KEY_LEN: usize = 16;
pub const INVITE_KEY_TAG_LEN: usize = 12;
/// Tags to which requests with a key go, for each personal link (M5c §3.1).
pub const KEY_TAGS: u8 = 4;
/// How long a friend's introduction is good (M5c §3.3), and how many one friend makes a day at most.
pub const INTRO_FOR: Duration = secs(7 * DAY);
pub const INTRO_A_DAY: u8 = 10;
/// A device's mark (M5c §3.2).
pub const MARK_LEN: usize = 8;
/// Marks of one device for one account: one for each place where the platform keeps its secret.
pub const MARKS_PER_DEVICE: usize = 2;
/// A device's marks change at most this often, the first ones at once (orch, issue #1, 8219843462).
pub const MARK_EVERY: Duration = secs(DAY);
/// Rows about people who came by a key, were removed and are kept for the key's sake alone (orch,
/// issue #1, 8221655943). Implementation.
pub const CAME_KEPT_MAX: usize = 4_096;
/// Marks in the list behind a personal link, real ones and made-up ones (M5c §3.2).
pub const MARK_SLOTS: usize = 128;
pub const MARK_LIST_LEN: usize = MARK_SLOTS * MARK_LEN;
/// Devices of a blocked account that the `Block` op names as told: all that a manifest can have.
pub const BLOCK_TOLD_DEVICES: usize = MANIFEST_MAX_DEVICES as usize;
/// A shared copy's app and note as `LinkShared` keeps them, UTF-8 bytes (M5c layouts §4).
pub const LINK_APP_MAX: usize = 32;
pub const LINK_NOTE_MAX: usize = 64;
/// The unblock object's plaintext and its sealed form (M5c layouts §5).
pub const UNBLOCK_PLAIN_LEN: usize = 1 + 1 + INVITE_SEED_LEN + 4;
pub const UNBLOCK_SEALED_LEN: usize = 2 + XNONCE_LEN + UNBLOCK_PLAIN_LEN + AEAD_TAG_LEN;
/// Most frequent address-key-set rotation (HLD §5.6).
pub const KEY_ROTATION_BATCH: Duration = secs(HOUR);
/// Grace period of the previous signed prekey (HLD §5.1; M1a spec §12).
pub const SPK_GRACE: Duration = secs(7 * DAY);
/// Accepted requests kept at once that claim to be from one account and aren't proven yet; one more
/// drops the oldest (M1a spec §6.9; orch, issue #1, 8005696475). Implementation.
pub const UNPROVEN_PER_ACCOUNT_MAX: u32 = 4;
/// Contents kept of one unproven session until its claim is proven (M1a spec §6.9), and their
/// bytes; then in all. What finds no room isn't taken: it comes again. Implementation.
pub const UNPROVEN_HELD_MAX: u32 = 64;
pub const UNPROVEN_HELD_BYTES: u32 = 256 * 1024;
pub const UNPROVEN_HELD_TOTAL: u32 = 256;
pub const UNPROVEN_HELD_TOTAL_BYTES: u32 = 1024 * 1024;
/// Requests kept in the *Known* lane per reusable link; never evicted (M1a spec §7.3, Q6).
pub const REQUEST_KNOWN_MAX: u32 = 1000;
/// Bytes kept in the *Others* lane per reusable link (HLD §5.3 "about 25 MB"; M1a spec §7.3).
pub const REQUEST_INBOX_BYTES: u64 = 25 * MIB;
/// Longest access word, bytes after NFKC and trimming (M1a spec §7.1).
pub const ACCESS_WORD_MAX: usize = 32;
/// Tag epochs a device keeps listening on its previous address key set (M1a spec §8.3).
pub const AKS_OLD_LISTEN: u32 = TAG_LISTEN_EPOCHS;
/// Tag epochs for which the cover of an old tag can still be taken off: the longest life of a bundle,
/// at a mailbox, and a day (M1b §6.7). Implementation.
pub const COVER_KEY_HOLD: u32 = 31;
/// The days after a device's leave for which a device that stays seals it a receipt, each under the
/// leaver's tag of that day (M5a §3.4; orch, issue #1, 8005355588). Implementation.
pub const LEAVE_RECEIPT_DAYS: [u32; 7] = [0, 1, 2, 4, 8, 16, 29];
/// Own mailbox keys kept only to recognise bundles a mailbox still holds (M5a §5.2,
/// `mailbox_key_held` mode 2: an old set's mailbox keys, and released keys whose listening a block
/// or revocation ended early): at most this many; the oldest goes first. They are never listened
/// on. (Orch, 2026-12-16.)
pub const AKS_HELD_MAX: usize = 32;
/// `mailbox_key_held` mode 2 rows: `AKS_HELD_MAX` sets' worth, each with up to `MAILBOXES_MAX`
/// mailbox keys (160). At the cap the oldest row goes first. (Orch, 2026-12-16.)
pub const AKS_HELD_KEYS_MAX: usize = AKS_HELD_MAX * MAILBOXES_MAX as usize;
/// Accepted clock skew for a received prekey record's `created_at` (M1a spec §5.4).
pub const PREKEY_FUTURE_SKEW: Duration = secs(10 * MIN);
/// Longest session setup message inside a contact request (M1a spec §6.4).
pub const SETUP_MAX_LEN: usize = 16 * 1024;
/// Fixed per-item overhead charged to a relay-store quota (M1a spec §3.3).
pub const RELAY_ITEM_OVERHEAD: u64 = 64;
/// Longest wrapped key blob a key vault may return (M1a spec §2.3).
pub const VAULT_BLOB_MAX: usize = 512;
/// Epochs of mailbox tags carried in an invite bundle (M1a spec §6.3, C6).
pub const INVITE_MBOX_EPOCHS: usize = 8;

/// Lifetime of a skipped message key (HLD §6.2; M1b §14).
pub const SKIPPED_KEY_LIFETIME: Duration = secs(30 * DAY);
/// Skipped keys kept per session, both ratchets together (M1b §5.9).
pub const SKIPPED_PER_SESSION_MAX: u32 = 4000;
/// Unsealed post-quantum receive chains kept per session (M1b §5.9, R3).
pub const PQ_UNSEALED_CHAINS_MAX: u32 = 8;
/// Message numbers ahead of `Nr` covered by the hint index (M1b §6.3).
pub const HINT_WINDOW: u32 = 32;
/// Ratchet envelopes held per device while no session opens them (M1b §6.5); 72 h each.
pub const HELD_ENVELOPES_MAX: u32 = 1000;
/// Inputs kept while the storage is blocked, to carry out afterwards (M3 §5.2): frames of a device
/// link, invites found. Beyond that the link closes, and an invite is looked up again. Implementation.
pub const BLOCKED_INPUTS_MAX: usize = 256;
/// Bundles that came while the storage was blocked and are opened in one step afterwards (M3 §5.2).
/// Implementation.
pub const GIVEN_PER_STEP: usize = 64;
/// Starts at which an identity op left by a stop is run (M5a §7.7): one that was cut short each time
/// is given up at the next one. Implementation.
pub const IDENTITY_OP_STARTS: u32 = 2;
/// The room kept for a full disk (M1a §2.9), for what removes something then. Implementation.
pub const STORE_RESERVE: u64 = 4 * MIB;
/// How often it is tried to make it, while it is missing. Implementation.
pub const STORE_RESERVE_EVERY: Duration = Duration::from_secs(30);
/// How often the relay store's cap may double again after a full disk has lowered it (M1a §2.9).
/// Implementation.
pub const RELAY_CAP_RISE_EVERY: Duration = secs(DAY);
/// Expired messages whose texts go in one commit, and how many bytes of texts: it must fit into
/// `STORE_RESERVE` (M1a §2.9). The rest goes with the next ones. Implementation.
pub const EXPIRE_PER_COMMIT: usize = 64;
pub const EXPIRE_BYTES_PER_COMMIT: usize = 512 * KIB as usize;
/// Incomplete fragmented objects pending per device (M1b §6.4).
pub const FRAGMENT_OBJECTS_MAX: u32 = 64;
/// Of those, at most from the devices of one account over bound links, and from each other link
/// (M1b §6.4; orch, issue #1, 7995989137). Implementation.
pub const FRAGMENT_OBJECTS_PER_LINK: u32 = 16;
/// Of the pending fragment objects, those that accounts may own together: the rest always stays for
/// links that are bound to nobody (M1b §6.4; orch, issue #1, 8014992807). Implementation.
pub const FRAGMENT_OBJECTS_ACCOUNTS: u32 = 48;
/// A pending fragment object ends this long after its first fragment, whatever comes later (M1b §6.4;
/// orch, issue #1, 8014992807). Implementation.
pub const FRAGMENT_OBJECT_LIFE: Duration = secs(6 * DAY);
/// Bytes of a fragment after the first (M1b §6.4). A setup's or request's first fragment holds
/// [`FRAGMENT_FIRST_LEN`], less the list of the others.
pub const FRAGMENT_DATA_LEN: usize = 390;
/// Bytes of a first fragment for its list and data together (M1b §6.4).
pub const FRAGMENT_FIRST_LEN: usize = 387;
/// One entry of the list in a first fragment: the hash of another fragment (M1b §6.4).
pub const FRAGMENT_HASH_LEN: usize = 12;
/// Fragments of one object at most: as many as the list in the first one has room for (M1b §6.4).
pub const FRAGMENTS_MAX: usize = 33;
/// Different fragments held for one index of an object whose first fragment isn't here, from one
/// bringer (M1b §6.4). Implementation.
pub const HELD_FRAGMENTS_PER_INDEX: usize = 4;
/// Fragments held of one such object, from one bringer (M1b §6.4). Implementation.
pub const FRAGMENTS_UNCHECKED_MAX: usize = 64;
/// Pending fragment objects of contact requests and invite bundles, beside `FRAGMENT_OBJECTS_MAX`
/// (M1b §6.4; orch, issue #1, 8021316714 point 4). Implementation.
pub const FRAGMENT_OBJECTS_INVITES: u32 = 32;
/// Different tags kept with one pending object, for its acks (M1b §6.7). Implementation.
pub const FRAGMENT_TAGS_MAX: usize = 8;
/// Envelopes held that came under an invite's tag, beside `HELD_ENVELOPES_MAX`; half of them from
/// one bringer at most (M1b §6.5; orch, issue #1, 8022484347). Implementation.
pub const HELD_ENVELOPES_INVITES: u32 = 128;
/// Chunks without a pointer that came under an invite's tag, beside `HELD_ENVELOPES_MAX`; half of
/// them from one bringer at most (M1b §6.6; orch, issue #1, 8022484347). Implementation.
pub const HELD_CHUNKS_INVITES: u32 = 1_500;
/// How many fragments an object of `total_len` bytes has (M1b §6.4), the smallest number that holds
/// it; `None` for an empty one and one that is too long.
pub const fn fragment_count(total_len: usize) -> Option<u8> {
    if total_len == 0 {
        return None;
    }
    // each further fragment takes its entry in the list from the first one
    let each = FRAGMENT_DATA_LEN - FRAGMENT_HASH_LEN;
    let n = if total_len <= FRAGMENT_FIRST_LEN { 1 } else { 1 + (total_len - FRAGMENT_FIRST_LEN).div_ceil(each) };
    if n > FRAGMENTS_MAX { None } else { Some(n as u8) }
}
/// Data bytes per content chunk (M1b §6.6).
pub const CONTENT_CHUNK_DATA_LEN: usize = 363;
/// The longest content object (M1b §9.1): version, type, time, 4 parents, a payload of 65 535 B.
pub const CONTENT_OBJECT_MAX_LEN: usize = 1 + 1 + 8 + 1 + 4 * 8 + 2 + u16::MAX as usize;
/// Different chunks held for one index of a content while its pointer is not here (M1b §6.6; orch,
/// issue #1, 8006059138). Implementation.
pub const HELD_CHUNKS_PER_INDEX: usize = 4;
/// Bytes of the contents of one author whose pointer is here and which are not complete, with
/// `ENVELOPE_LEN` for each pointer and each chunk (M1b §6.6; orch, issue #1, 8006059138): ten of the
/// longest. Implementation.
pub const PENDING_CONTENT_MAX: usize = 768 * 1024;
/// Sessions with a peer device that aren't leaving, normally (M1b §3.7 rule 3).
pub const SESSIONS_PER_PEER_DEVICE: u32 = 2;
/// Sessions with a peer device at the most, the leaving ones included (M1b §3.7 rule 3).
pub const SESSIONS_HELD_MAX: u32 = 6;
/// A session without a message for this long retires (M1b §3.7).
pub const SESSION_RETIRE_AFTER: Duration = secs(7 * DAY);
/// The first copy of an unanswered session's setup goes after this long; the time doubles with each
/// copy, up to a day (M1b §3.7 rule 4).
pub const SETUP_RESEND: Duration = secs(10 * MIN);
/// The first copy goes with this envelope of the session, if that is sooner; the number doubles
/// with each copy (M1b §3.7 rule 4).
pub const SETUP_RESEND_ENVELOPES: u32 = 32;
/// A session's number is below this (M1b §3.7 rule 1, §7.1): 2^62.
pub const SESSION_NUMBER_LIMIT: u64 = 1 << 62;
/// Delay before a gap request (M1b §8).
pub const GAP_REQUEST_DELAY: Duration = secs(60);
/// Edits and deletes held per conversation while their target is missing (M1b §9.2).
pub const PENDING_EDITS_MAX: u32 = 1000;
/// Post-quantum piece size (step-0 answer A6).
pub const PQ_PIECE_LEN: usize = 32;
/// Most post-quantum pieces in one message (M1b §7.3).
pub const PQ_PIECES_MAX: usize = 9;

// ---------------------------------------------------------------- M2 (docs/spec/M2-route-sim.md §13)

/// Routing ack secret and its commitment in tag slot 4 (M2 §4).
pub const ACK_SECRET_LEN: usize = 16;
pub const ACK_COMMIT_LEN: usize = 8;
/// Own and mailbox tags recognised by `mine()` (M2 approval C4): current epoch and 30 before.
pub const MAILBOX_HOLD_EPOCHS: u32 = 31;
/// Verified acks kept (ALGORITHMS §6).
pub const ACK_TABLE_MAX: u32 = 50_000;
/// Commits in one ack offer (M2 §4.4).
pub const ACK_OFFER_MAX: u32 = 400;
/// Ack requests per contact (M2 §4.4).
pub const ACK_REQUESTS_MAX: u32 = 64;
/// Commits that a device names on one link beyond those of bundles the peer gave it or got from it:
/// at once, and refilled in an hour (M2 §4.4). An implementation constant.
pub const ACK_REQUESTS_LINK: u32 = 64;
/// The same for all links together that are not bound to a contact device or an own one.
pub const ACK_REQUESTS_STRANGERS: u32 = 128;
/// Secrets in one `AckPush` (M2 run-1 answer E1).
pub const ACK_PUSH_MAX: u32 = 64;
/// Frames of route messages that may wait for a link before what its peer asks for is answered later
/// (M2 §6.4): more than three answers of the largest kind on an S link. An implementation constant.
pub const ANSWERS_WAIT_MAX: usize = 128;
/// Interest filters and ack offers of one peer that are answered at once, each kind for itself (M2
/// §6.4); after them one in `ANSWER_EVERY`, always the newest. Implementation constants.
pub const ANSWERS_AT_ONCE: u32 = 4;
pub const ANSWER_EVERY: Duration = secs(1);
/// A peer is given the sketch at most this often on one link, however often it asks (M2 §6.4). It
/// asks with its summary: once in `CONTACT_REEVALUATE`, and after an `Interest`. An implementation
/// constant.
pub const SKETCH_ANSWER_EVERY: Duration = secs(10);
/// Gossip ack table entries (E1); oldest arrival dropped first.
pub const ACK_GOSSIP_MAX: u32 = 20_000;
/// Bundle ids in one `GatewayIds` message (M2 run-2 answer F1).
pub const GATEWAY_IDS_MAX: u32 = 64;
/// Ids that a peer named in `GatewayIds` and whose bundles have not come, remembered per link. An
/// implementation constant.
pub const GATEWAY_IDS_KEPT: usize = 16_384;
/// Version of the route channel, the first byte of `Hello` (M4 §7.1: 2 adds `Refused`).
pub const ROUTE_VERSION: u8 = 2;
/// M4 §7.1: at most this many ids in one `Refused` message, sent at most every `REFUSED_BATCH`.
pub const REFUSED_MAX: u32 = 60;
pub const REFUSED_BATCH: Duration = Duration::from_millis(200);
/// Bundle ids in a summary vector (M2 §3.6).
pub const SUMMARY_MAX: u32 = 2_000;
/// On a new link, how long a bundle that was there before the link waits for the peer's first summary
/// (ALGORITHMS §4.4). An implementation constant, not HLD §17.
pub const FIRST_SUMMARY_WAIT: Duration = secs(2);
/// How long a released bundle_id stays listed in the summary vector, seconds (M2 scale answer G1).
pub const SUMMARY_RELEASED_S: u64 = 6 * 3600;
/// Bloom filters of ack offers and summary vectors (M2 §3.6).
pub const BLOOM_BITS_PER_ITEM: u32 = 10;
pub const BLOOM_HASHES: u32 = 7;
/// The share of its bits that such a filter has set on average at most, per mille: 1 − e^−0.7.
pub const BLOOM_FILL_PERMILLE: u32 = 504;
/// Standard deviations above that average at which an ack offer counts as empty (M2 §4.4). An honest
/// one never comes there (fewer than one in a hundred million).
pub const BLOOM_FILL_SIGMAS: u32 = 6;
/// A neighbour's heard sketch is cached this long (ALGORITHMS §2).
pub const SKETCH_CACHE: Duration = secs(5 * MIN);
/// Contact steps 5-7 re-evaluated on a standing link (ALGORITHMS §3).
pub const CONTACT_REEVALUATE: Duration = secs(30);
/// `Reach` (R1) sent at most this often (ALGORITHMS §5).
pub const REACH_MIN_INTERVAL: Duration = secs(20);
/// A `PathProbe` dead end costs this (ALGORITHMS §5).
pub const PROBE_TIMEOUT: Duration = secs(2);
/// Mix-like forwarding delay of a received bundle (HLD §9.1).
pub const MIX_DELAY_MIN: Duration = millis(200);
pub const MIX_DELAY_MAX: Duration = secs(2);
/// Per-link token bucket (ALGORITHMS §6).
pub const TOKEN_BURST: u32 = 64;
pub const TOKEN_RATE_M: u32 = 8;
pub const TOKEN_RATE_S: u32 = 2;
/// M4 §15.15: a contact that keeps asking for more than the bucket gives for this long loses the
/// binding of its link. Node-local, not HLD §17; *provisional, for orch* (M4 §15.15).
pub const TOKEN_FLOOD: Duration = secs(10);
/// And no link of that device is bound for this long, so that a new link doesn't bring it `TOKEN_FLOOD`
/// more each time. Node-local, not HLD §17, and kept in memory only (orch, issue #1, 8105419355).
pub const TOKEN_FLOOD_BAR: Duration = secs(10 * MIN);
/// Nothing at all came on a bound link for this long after a bundle without postage went there: the
/// link counts as quiet until the next frame (M4 §15.15; as a history copy's link, M5a §2.7). Node-local.
pub const LINK_QUIET: Duration = secs(2);
/// The exchange that proves a link (M4 §15.15), on every link. Each end's offer goes this long after
/// the link came up. These are node-local, not HLD §17; orch's numbers (issue #1, 8028724370) but for
/// `EXCHANGE_MAKE` and `OFFER_CROSSING`, which are *provisional, for orch*.
pub const EXCHANGE_OFFER: Duration = secs(1);
/// Its answer goes this long after the other end's offer came,
pub const EXCHANGE_ANSWER: Duration = secs(1);
/// or this long after the link came up if none came. It was 3 s until 2026-12-30 (orch). An end that
/// is held up for longer than that made its offer after the other one's answer had gone, and the link
/// was never proven.
pub const EXCHANGE_ANSWER_LATEST: Duration = secs(10);
/// Each is made at the first tick from this long before its time, and goes `EXCHANGE_COMMIT` after
/// that at the earliest: the commit of what it was sealed from comes in between.
pub const EXCHANGE_MAKE: Duration = millis(500);
pub const EXCHANGE_COMMIT: Duration = millis(250);
/// After a real offer that wasn't answered, a device gets no other one for this long, then for twice
/// as long each time, up to `OFFER_WAIT_MAX`.
pub const OFFER_WAIT_MIN: Duration = secs(10 * MIN);
pub const OFFER_WAIT_MAX: Duration = secs(DAY);
/// But for one on a second link to the same node that comes up within this time: crossing dials leave
/// two for a moment, and the older one is closed (`hp-link`'s `ROTATE_OVERLAP`).
pub const OFFER_CROSSING: Duration = secs(5);
/// Store for own outgoing bundles (M2 §10.1).
pub const OWN_STORE_MAX: u64 = 50 * MIB;
/// Accounting overhead per stored bundle (M2 §10.1).
pub const STORE_ITEM_OVERHEAD: u64 = 64;
/// Parts of one route message (M2 §6.1).
pub const ROUTE_MSG_PARTS_MAX: u16 = 64;
/// A coded position set larger than this is sent dense (ALGORITHMS §1).
pub const POSITION_SET_DENSE_MAX: usize = 4096;

/// Default joins per hour through an open group link (HLD §10.5).
pub const GROUP_LINK_JOINS_PER_HOUR: u32 = 10;
/// Group name length (HLD §10.4).
pub const GROUP_NAME_MAX: usize = 64;
/// Group description length (HLD §10.4).
pub const GROUP_DESC_MAX: usize = 512;
/// Group links require approval by default (HLD §10.5).
pub const GROUP_LINK_APPROVAL_REQUIRED: bool = true;
/// Leg re-probe interval (HLD §7.6).
pub const LEG_REPROBE: Duration = secs(30);
/// Leg re-probe backoff limit (HLD §7.6).
pub const LEG_REPROBE_MAX: Duration = secs(2 * MIN);
/// M4 C2 (orchestrator): a contact's presence lookup that found nothing, or only a stale record
/// (older than `PRESENCE_REPUBLISH`), is retried after these delays before `LEG_REPROBE` takes over.
pub const PRESENCE_LOOKUP_RETRY: [Duration; 3] = [secs(5), secs(10), secs(20)];
/// Elective upgrade margin, relative part (ALGORITHMS §7).
pub const LEG_UPGRADE_MARGIN_RATIO: (u32, u32) = (20, 100);
/// Elective upgrade margin, absolute floor (ALGORITHMS §7).
pub const LEG_UPGRADE_MARGIN_MIN: Duration = millis(30);
/// Window in which elective switches double the margin (ALGORITHMS §7).
pub const LEG_UPGRADE_MARGIN_WINDOW: Duration = secs(120);
/// Largest margin multiplier (ALGORITHMS §7).
pub const LEG_UPGRADE_MARGIN_MAX_FACTOR: u32 = 16;
/// Probe duration (HLD §7.6).
pub const LEG_PROBE: Duration = secs(2);
/// Minimum overlap (HLD §7.6).
pub const LEG_OVERLAP_MIN: Duration = secs(1);
/// Overlap as a multiple of the jitter-buffer depth (HLD §7.6).
pub const LEG_OVERLAP_JITTER_FACTOR: u32 = 2;
/// Hold after an elective switch (ALGORITHMS §7).
pub const LEG_HOLD_ELECTIVE: Duration = secs(10);
/// Hold after an escape (ALGORITHMS §7).
pub const LEG_HOLD_ESCAPE: Duration = secs(3);
/// Slow estimator weight (ALGORITHMS §7).
pub const LEG_EST_ALPHA_SLOW: (u32, u32) = (1, 32);
/// Fast estimator weight (ALGORITHMS §7).
pub const LEG_EST_ALPHA_FAST: (u32, u32) = (1, 4);
/// Recovery time before returning to an escaped leg (ALGORITHMS §7).
pub const LEG_RETURN_AFTER: Duration = secs(3);
/// A leg is dead after this long without packets (HLD §7.6).
pub const LEG_DEAD_AFTER: Duration = millis(300);
/// A call without a leg ends after this (HLD §7.6).
pub const CALL_RECONNECT_LIMIT: Duration = secs(30);
/// Largest audio time-scaling when shortening the jitter buffer, percent (HLD §7.6).
pub const JITTER_TIMESCALE_MAX: (u32, u32) = (12, 100);
/// Call offer expiry (HLD §12).
pub const CALL_RING_TIMEOUT: Duration = secs(45);
/// Longest hold at an anchor (HLD §7.4).
pub const ANCHOR_HOLD_MAX: Duration = secs(72 * HOUR);
/// Longest hold at an anchor for reserved tags (HLD §7.4).
pub const ANCHOR_HOLD_MAX_RESERVED: Duration = secs(7 * DAY);
/// Longest hold at an anchor for an account-state backup (M4 §6.6): a device asks for it with
/// `RegisterItem.hold_until_min` and `REG_INVITE_BUNDLE_FOLLOWS`, and re-posts weekly under the
/// new recovery tag. Owner decision (2026-12-02): longer than the 7-day reserved hold, so a lost
/// device's blocklist can still be recovered months later.
pub const RECOVERY_BACKUP_HOLD: Duration = secs(90 * DAY);
/// Weeks of recovery tags a restoring device looks up (M4 §6.6): `RECOVERY_BACKUP_HOLD` plus a
/// week of slack.
pub const RECOVERY_LOOKBACK_WEEKS: u32 = 14;
/// Display name length (HLD §5.3).
pub const DISPLAY_NAME_MAX: usize = 64;

// ---------------------------------------------------------------------------------------------
// Layout (spec §6). Versions and sizes of the M0 wire types.
// ---------------------------------------------------------------------------------------------

/// `suite_id` of the cryptographic suite of HLD §4: `0x02` since M4c (spec D4): XWH prekeys, the
/// AIK triple signature, the Braid's HQC rekey. Every object carries it; suite `0x01` is retired,
/// and no object of any type is made or accepted with it.
pub const SUITE_V2: u8 = 0x02;
/// Format version of every key-carrying object in M0.
pub const OBJECT_FMT_V1: u8 = 0x01;
/// Format version of the invite link and code since M5c: a personal link has a word in it (M5c layouts
/// §2). Format 1 is refused; it was never released.
pub const INVITE_FMT_V2: u8 = 0x02;
/// Format version of `AddressKeySet` since M5a step 6a added `manifest_version` (310 → 318 B;
/// orch's ruling 1 of 2026-12-16, M5a §7.4). Formats 1 (278 B, before `beacon_pub`) and 2 (310 B,
/// before `manifest_version`) are refused; neither was released.
pub const AKS_FMT_V3: u8 = 0x03;
/// `ver` of the link frame (spec §6.1).
pub const FRAME_VER: u8 = 0x01;
/// `ver` of the bundle (spec §6.2).
pub const BUNDLE_VER: u8 = 0x01;
/// `ver` of the symbol payload (spec §6.3).
pub const SYMBOL_VER: u8 = 0x01;

/// AEAD tag length on link frames.
pub const AEAD_TAG_LEN: usize = 16;
/// Link frame header: `ver ‖ type ‖ flags ‖ len`.
pub const FRAME_HEADER_LEN: usize = 5;
/// Body capacity of an S frame.
pub const FRAME_S_CAP: usize = FRAME_S - FRAME_HEADER_LEN - AEAD_TAG_LEN;
/// Body capacity of an M frame.
pub const FRAME_M_CAP: usize = FRAME_M - FRAME_HEADER_LEN - AEAD_TAG_LEN;
/// Plaintext length of an S frame (what `hp-wire` encodes).
pub const FRAME_S_PLAIN: usize = FRAME_S - AEAD_TAG_LEN;
/// Plaintext length of an M frame.
pub const FRAME_M_PLAIN: usize = FRAME_M - AEAD_TAG_LEN;

/// Bundle `bundle_id` length.
pub const BUNDLE_ID_LEN: usize = 16;
/// Bundle postage nonce length.
pub const POSTAGE_NONCE_LEN: usize = 8;
/// Offset of the bundle payload.
pub const BUNDLE_PAYLOAD_OFFSET: usize = 72;
/// Bundle payload length.
pub const BUNDLE_PAYLOAD_LEN: usize = BUNDLE_LEN - BUNDLE_PAYLOAD_OFFSET;
/// Highest bundle priority value (lowest priority).
pub const BUNDLE_PRIORITY_MAX: u8 = 7;

/// Symbol payload MAC length.
pub const SYMBOL_MAC_LEN: usize = 12;
/// Symbol payload object id length.
pub const OBJECT_ID_LEN: usize = 16;
/// Used part of the symbol payload: `ver ‖ object_id ‖ index ‖ symbol ‖ mac`.
pub const SYMBOL_USED_LEN: usize = 1 + OBJECT_ID_LEN + 4 + PRM_SYMBOL_SMALL + SYMBOL_MAC_LEN;

/// Account id length (HLD §5.1).
pub const ACCOUNT_ID_LEN: usize = 32;
/// Device id length (HLD §5.1).
pub const DEVICE_ID_LEN: usize = 16;
/// Hybrid verifying key length: Ed25519 (32) ‖ ML-DSA-65 (1952). The DSK's.
pub const HYBRID_PUBLIC_KEY_LEN: usize = 1984;
/// Hybrid signature length: Ed25519 (64) ‖ ML-DSA-65 (3309). The DSK's.
pub const HYBRID_SIGNATURE_LEN: usize = 3373;
/// AIK public key length (M4c D5): Ed25519 (32) ‖ ML-DSA-65 (1952) ‖ SLH-DSA-SHA2-128s (32).
pub const AIK_PUBLIC_KEY_LEN: usize = 2016;
/// AIK triple signature length (M4c D2): Ed25519 (64) ‖ ML-DSA-65 (3309) ‖ SLH-DSA (7856).
pub const AIK_SIGNATURE_LEN: usize = 11_229;
/// X-Wing public key length.
pub const XWING_PUBLIC_KEY_LEN: usize = 1216;
/// X-Wing ciphertext length.
pub const XWING_CIPHERTEXT_LEN: usize = 1120;
/// XWH public key length (M4c D1): X-Wing (1216) ‖ HQC-1 (2241).
pub const XWH_PUBLIC_KEY_LEN: usize = 3457;
/// XWH ciphertext length (M4c D1): X-Wing (1120) ‖ HQC-1 (4433).
pub const XWH_CIPHERTEXT_LEN: usize = 5553;
/// One device entry of the manifest: `device_id ‖ dsk_pub ‖ dik_pub ‖ added_at`.
pub const MANIFEST_DEVICE_ENTRY_LEN: usize =
    DEVICE_ID_LEN + HYBRID_PUBLIC_KEY_LEN + XWING_PUBLIC_KEY_LEN + 8;
/// Prekey record length: an XWH `spk_pub`, a DSK signature (M4c, S7 §9.3).
pub const PREKEY_RECORD_LEN: usize =
    2 + DEVICE_ID_LEN + 4 + 8 + XWH_PUBLIC_KEY_LEN + HYBRID_SIGNATURE_LEN;
/// Fixed part of a manifest: everything but the device entries and the revoked ids.
pub const MANIFEST_FIXED_LEN: usize = 2 + ACCOUNT_ID_LEN + AIK_PUBLIC_KEY_LEN + 8 + 1 + 1 + AIK_SIGNATURE_LEN;
/// Manifest with one device and nothing revoked (M4c, S7 §9.5).
pub const MANIFEST_MIN_LEN: usize = MANIFEST_FIXED_LEN + MANIFEST_DEVICE_ENTRY_LEN;
/// Manifest with 8 devices and 32 revoked.
pub const MANIFEST_MAX_LEN: usize = MANIFEST_FIXED_LEN
    + MANIFEST_MAX_DEVICES as usize * MANIFEST_DEVICE_ENTRY_LEN
    + MANIFEST_MAX_REVOKED as usize * DEVICE_ID_LEN;

/// Invite seed length (HLD §5.3).
pub const INVITE_SEED_LEN: usize = 32;
/// DHT nodes in an invite.
pub const INVITE_MAX_NODES: u8 = 4;
/// Hints in a QR payload.
pub const INVITE_MAX_HINTS: u8 = 2;
/// Address entry: 16-byte (IPv4-mapped) IPv6 address ‖ port.
pub const ENDPOINT_LEN: usize = 18;
/// Text prefix of an invite link.
pub const INVITE_LINK_PREFIX: &str = "hushpeer://i/";
/// Length of BLE service data in a QR hint (HLD §7.1).
pub const BLE_SERVICE_DATA_LEN: usize = 8;

/// Presence plaintext length (HLD §7.2).
pub const PRESENCE_PLAIN_LEN: usize = 512;
/// XChaCha20-Poly1305 nonce length.
pub const XNONCE_LEN: usize = 24;
/// Sealed presence record length: header ‖ nonce ‖ ciphertext ‖ tag.
pub const PRESENCE_SEALED_LEN: usize = 2 + XNONCE_LEN + PRESENCE_PLAIN_LEN + AEAD_TAG_LEN;
/// Anchor entry in a presence record: endpoint ‖ relay node key.
pub const PRESENCE_ANCHOR_LEN: usize = ENDPOINT_LEN + 32;
/// M4 §4.2: leading zero bits of the relay proof of work (Argon2id REQUEST profile, one
/// evaluation per nonce). Measured C1: 20.8 ms per evaluation on the PC, so about 43 s; kept at
/// 11 by the orchestrator.
pub const RELAY_POW_BITS: u32 = 11;
/// M4 §4.2: a relay announces on `IH_relay(day)` this often.
pub const RELAY_ANNOUNCE: Duration = secs(20 * MIN);
/// M4 §5: the net channel's message format version (first byte of every net message).
pub const NET_VERSION: u8 = 4;
/// M4 §6.1: tags an anchor serves for one client. Two key sets, own and old, with 20 invites are 64.
pub const ANCHOR_CLIENT_TAGS_MAX: u32 = 64;
/// M4 §8: tags per `Register` / `Registered` / `Unregister` message.
pub const REGISTER_MAX: u32 = 20;
/// M4 §8: largest sealed invite bundle carried by `CacheBundle` / `BundleReply`. 7 200 since M4c
/// (was 6 144): eight 900 B DHT pieces (spec D7), room for the 7 185 B sealed bundle. 8 224 since
/// M5c: a personal link's has the list of marks in it, 8 209 B sealed. That one has no DHT items.
pub const INVITE_BUNDLE_MAX: usize = 8_224;
/// M4 §4.5: the punch request's plaintext, fixed size: `n` u8 ‖ 3 × candidate `Endpoint`
/// (unused ones zero) ‖ the initiator's `node_key` 32 ‖ nonce 16 ‖ timestamp u64.
pub const PUNCH_PLAIN_LEN: usize = 1 + 3 * ENDPOINT_LEN + 32 + 16 + 8;
/// `PunchRequest.sealed`: nonce ‖ XChaCha20-Poly1305(plain) ‖ tag.
pub const PUNCH_SEALED_LEN: usize = XNONCE_LEN + PUNCH_PLAIN_LEN + AEAD_TAG_LEN;

/// Mailbox slots per epoch row of an invite bundle (`MAILBOXES_MAX`).
pub const INVITE_MBOX_SLOTS: usize = MAILBOXES_MAX as usize;
/// Invite bundle plaintext (M1a spec §6.3; M4c: the AIK key, an XWH prekey).
pub const INVITE_BUNDLE_LEN: usize = 2 + 1 + ACCOUNT_ID_LEN + AIK_PUBLIC_KEY_LEN + DEVICE_ID_LEN
    + XWING_PUBLIC_KEY_LEN + 4 + 8 + XWH_PUBLIC_KEY_LEN + 1 + 1 + DISPLAY_NAME_MAX + 1 + 4
    + INVITE_MBOX_EPOCHS * INVITE_MBOX_SLOTS * TAG_LEN;
/// Sealed invite bundle: header ‖ nonce ‖ ciphertext ‖ tag.
pub const INVITE_BUNDLE_SEALED_LEN: usize = 2 + XNONCE_LEN + INVITE_BUNDLE_LEN + AEAD_TAG_LEN;
/// The bundle of a personal link, with the list of marks at its end (M5c layouts §2), and sealed.
pub const INVITE_BUNDLE_PERSONAL_LEN: usize = INVITE_BUNDLE_LEN + MARK_LIST_LEN;
pub const INVITE_BUNDLE_PERSONAL_SEALED_LEN: usize = INVITE_BUNDLE_SEALED_LEN + MARK_LIST_LEN;
/// Fixed part of a contact request before the setup message (M1a spec §6.4).
pub const CONTACT_REQUEST_HEADER_LEN: usize = 2 + 1 + TAG_LEN + 1 + 8 + POSTAGE_NONCE_LEN + 2;
/// Offset of `work_nonce` in a contact request.
pub const CONTACT_REQUEST_WORK_NONCE_OFFSET: usize = 12;
/// Offset of `postage_nonce` in a contact request.
pub const CONTACT_REQUEST_POSTAGE_OFFSET: usize = 20;
/// Request body (M1a spec §6.6, C1; 936 before M5c put the link's word into it).
pub const REQUEST_BODY_LEN: usize = 952;
/// Address key set payload (M1a spec §8.4; M5a §7.4 adds `beacon_pub`, 278 → 310, and
/// `manifest_version`, 310 → 318).
pub const ADDRESS_KEY_SET_LEN: usize = 318;
/// The own address key set: `AddressKeySet ‖ beacon_seed (32)` (M5a §7.4).
pub const OWN_ADDRESS_KEY_SET_LEN: usize = ADDRESS_KEY_SET_LEN + 32;
/// Wrapped-key blob of the software vaults (M1a spec §2.2).
pub const VAULT_BLOB_LEN: usize = 92;
/// Argon2id salt in a vault blob.
pub const VAULT_SALT_LEN: usize = 16;

/// The nonce of an envelope's cover, `s` (M1b §6.7).
pub const COVER_NONCE_LEN: usize = 8;
/// Envelope (M1b §6). In a `msg` bundle it goes under its cover (§6.7), which fills the payload.
pub const ENVELOPE_LEN: usize = BUNDLE_PAYLOAD_LEN - COVER_NONCE_LEN;
/// Ratchet header plaintext `H` (M1b §5.7, C1).
pub const RATCHET_HEADER_LEN: usize = 60;
/// Ratchet body plaintext `P` (M1b §5.7, C1).
pub const RATCHET_BODY_LEN: usize = 299;
/// Contact-mode setup message (M1b §3.3; M4c: XWH `ct_s`, S7 §9.3).
pub const SETUP_CONTACT_LEN: usize = 7176;
/// Invite-mode setup message (M1b §3.3, C2; M4c; 9 296 before M5c put the word into the request).
pub const SETUP_INVITE_LEN: usize = 9312;
/// A contact request, 9 342 B: its header and an invite-mode setup message (25 fragments, which hold
/// up to 9 459 B).
pub const CONTACT_REQUEST_LEN: usize = CONTACT_REQUEST_HEADER_LEN + SETUP_INVITE_LEN;

// ---------------------------------------------------------------------------------------------
// M5a: own devices (docs/spec/M5a-devices-mailboxes.md §2, §7.2, §7.5). All provisional; the
// owner decides those marked §17 (Q7), the others are implementation constants for orch.
// ---------------------------------------------------------------------------------------------

/// `ver` of `LinkCode` (§2.1).
pub const LINK_CODE_VER: u8 = 0x01;
/// Text form prefix of a `LinkCode`, followed by base64url without padding.
pub const LINK_CODE_PREFIX: &str = "hushpeer-link:";
/// Most address hints in a `LinkCode`.
pub const LINK_CODE_HINTS_MAX: usize = 4;
/// A code's life (§17, the owner).
pub const LINK_CODE_LIFETIME: Duration = secs(10 * MIN);
/// From `Hello` to both confirmations.
pub const LINK_CONFIRM_TIMEOUT: Duration = secs(2 * MIN);
/// Longest gap with no device-link message after the confirmations.
pub const LINK_TRANSFER_IDLE: Duration = secs(30);
/// N reports `CodeExpired` when no `Offer` came this long after its `Hello` (§2.6; the spec
/// named it `LINK_DIAL_TIMEOUT`): the QUIC connect timeout, then the same again for E's answer.
pub const LINK_OFFER_TIMEOUT: Duration = secs(20);
/// Wrong proofs within one code's life before E shows `CodeAttacked`; never burns the code.
pub const LINK_BAD_HELLO_MAX: u32 = 8;
/// `Hello`s E checks per second per link; the rest are dropped unchecked.
pub const LINK_HELLO_RATE: u32 = 4;
/// Digits of the short code (§17, the owner).
pub const LINK_SAS_DIGITS: u32 = 6;
/// Wrong digit entries on E before the session aborts with `WrongDigits`.
pub const LINK_DIGIT_TRIES: u32 = 3;
/// How long N may resume an interrupted history copy (§2.7).
pub const HISTORY_RESUME: Duration = secs(5 * MIN);
/// Completed setups held in all whose claimed device of a known account (a contact, or the own
/// account) that account's manifest does not list yet (M5a §2.5, orch's rulings on the L1 race and
/// on issue #1, 7808489675 and 7808579486). One per (account, claimed device), each for at most
/// `HISTORY_RESUME`; when full, a new setup is not held and nothing held goes. Implementation.
pub const SETUP_HOLD_MAX: u32 = 64;
/// Of those, held at most per account of the bound link that brought the setup's last fragment
/// (orch, 7808579486 and 7808670964); a setup with no known sender counts only against
/// `SETUP_HOLD_MAX`. Implementation.
pub const SETUP_HOLD_PER_SENDER: u32 = 16;
/// Contacts the start check of the session rule (M5a §2.5 step 6) looks at per engine tick
/// (250 ms), so that it never holds up a start: 1 300 contacts take about 41 s (orch, 7969007365:
/// after the app is usable, in batches). Implementation.
pub const START_SETUP_CONTACTS_PER_TICK: usize = 8;
/// History records per transaction on N, each acknowledged by `HistoryAck`.
pub const HISTORY_TXN_RECORDS: u32 = 500;
/// E sends at most this far past the last acknowledged history record.
pub const HISTORY_AHEAD_MAX: usize = 4 << 20;
/// Messages per conversation per round of the history copy (§2.7): first each conversation's
/// newest `HISTORY_TAIL`, newest first, then the rest round-robin in batches of this size.
pub const HISTORY_TAIL: usize = 50;
/// A device label (§2.8): normalised UTF-8, never in a manifest.
pub const DEVICE_LABEL_MAX: usize = 32;
/// `nonce_N`, `nonce_E`, `nonce_N'`, `nonce_E'`.
pub const DEVLINK_NONCE_LEN: usize = 16;
/// `ResumeHello.resume_id`.
pub const DEVLINK_RESUME_ID_LEN: usize = 16;
/// `ver` of every device-link message body, of the sealed associated data, of `th_3'` and of
/// every state and history record (§7.2). `0x03` since M5c's `Op` records; the ones before were
/// never released and are accepted nowhere. `LinkCode` keeps its own version.
pub const DEVLINK_VERSION: u8 = 0x03;
/// Largest device-link message: `ROUTE_MSG_PARTS_MAX` parts of an M frame (the part header is
/// the route channel's).
pub const DEVLINK_MSG_MAX: usize = ROUTE_MSG_PARTS_MAX as usize * (FRAME_M_CAP - crate::route::PART_HEADER_LEN);
/// Largest plaintext of one `Sealed` message (`inner_type ‖ body`). The spec's 1 MiB cannot be
/// carried by one device-link message (`DEVLINK_MSG_MAX`); a large state record is split into
/// several records instead (§7.3).
pub const DEVLINK_SEALED_PLAIN_MAX: usize = 60 * 1024;
/// Largest `Sealed.ct`: the plaintext and the tag.
pub const DEVLINK_SEALED_CT_MAX: usize = DEVLINK_SEALED_PLAIN_MAX + AEAD_TAG_LEN;
/// Messages per direction of one sealed session (keys and counters); reaching it aborts.
pub const DEVLINK_SEALED_MSGS_MAX: u64 = 1 << 32;
/// The account-state stream is padded with `Padding` records to a multiple of this (§2.5).
pub const DEVLINK_STATE_PAD_STEP: usize = 64 * 1024;
/// An invite's label ("where I shared it") in a state record, bytes, zero padded.
pub const INVITE_LABEL_MAX: usize = 64;
/// A sync op's counter must stay below this (M5a §4.2).
pub const SYNC_COUNTER_MAX: u64 = 1 << 63;
/// The most a received sync op may jump past the highest counter seen (M5a §4.2).
pub const SYNC_COUNTER_JUMP: u64 = 1 << 32;
/// A reaction's emoji in a history record (as the `REACTION` content: a u8 length).
pub const REACTION_EMOJI_MAX: usize = 255;
/// A mailbox releases an owner none of whose devices it has seen for this long (M5a §5.4; §17,
/// the owner; provisional).
pub const MAILBOX_OWNER_IDLE: Duration = secs(60 * DAY);
/// A mailbox ends the duty for an owner whose sets, made since the ask, have not named the duty's
/// key for this long (M5a §5.4; orch, issue #1, 8005549779, point 4; implementation).
pub const MAILBOX_UNNAMED_FOR: Duration = secs(7 * DAY);
/// Largest padded `AccountBackupV2` plaintext (M5a §6.2; §17, the owner: 512 KiB, about 1 300
/// contacts, 2026-12-12). Sealing
/// adds `BACKUP_V2_SEAL_OVERHEAD`.
pub const BACKUP_V2_MAX: usize = 512 * 1024;
/// `AccountBackupV2` is zero padded to a multiple of this before sealing (M5a §6.2).
pub const BACKUP_V2_STEP: usize = 16 * 1024;
/// Sealing a backup (M4): `nonce (12) ‖ ct ‖ tag (16)`.
pub const BACKUP_V2_SEAL_OVERHEAD: usize = 12 + AEAD_TAG_LEN;
/// Largest sealed backup v2.
pub const BACKUP_V2_SEALED_MAX: usize = BACKUP_V2_MAX + BACKUP_V2_SEAL_OVERHEAD;
/// Largest backup piece (`ver ‖ index ‖ count ‖ data`): one cached bundle (M5a §6.1; provisional).
/// It stayed where it was when M5c let a personal link's bundle be longer.
pub const BACKUP_PIECE_MAX: usize = 7_200;
const _: () = assert!(BACKUP_PIECE_MAX <= INVITE_BUNDLE_MAX);
/// Sealed-blob bytes per backup piece.
pub const BACKUP_PIECE_DATA_MAX: usize = BACKUP_PIECE_MAX - 3;
/// Pieces of the largest sealed backup v2.
pub const BACKUP_PIECES_MAX: usize = BACKUP_V2_SEALED_MAX.div_ceil(BACKUP_PIECE_DATA_MAX);
/// An unchanged backup is posted in full again after this long; in the weeks between, a
/// `MailboxBackupRetag` moves the stored pieces to the new week's tags (M5a §6.1; provisional).
pub const BACKUP_FULL_REPOST: Duration = secs(28 * DAY);
/// A removed contact's tombstone on own devices (M5a §4.2).
pub const SYNC_TOMBSTONE: Duration = secs(90 * DAY);
/// `key_hash` of a lost-op list entry: `BLAKE3-keyed(sync_hash_key, kind ‖ key)[..8]` (M5a §4.4;
/// orch, 2026-12-16).
pub const SYNC_KEY_HASH_LEN: usize = 8;
/// The key of a `Block` (kind 5) row, and of the `Unblock` (kind 6) row that names it:
/// `account_id ‖ counter (8, BE) ‖ device_id` of the `Block`'s op id, so each `Block` has a row of
/// its own (M5a §4.4; orch, 7808384432).
pub const SYNC_BLOCK_KEY_LEN: usize = ACCOUNT_ID_LEN + 8 + DEVICE_ID_LEN;
/// The longest key a `SyncLww` row of the link transfer carries (M5a §7.3 row 18): a `Block` or
/// `Unblock` row's, 56 B (`SYNC_BLOCK_KEY_LEN`; orch, 7808384432); before that a `ContactPrekey`'s
/// (kind 2), `account_id ‖ device_id`, 48 B (orch, Q-M5a-31). An implementation constant.
pub const SYNC_LWW_KEY_MAX: usize = 56;
const _: () = assert!(SYNC_LWW_KEY_MAX == SYNC_BLOCK_KEY_LEN);
/// One kind's digest in a `SyncDigest`: `derive_key(SYNC_DIGEST, kind ‖ entries)[..16]` (M5a §4.4).
pub const SYNC_DIGEST_LEN: usize = 16;
/// Entries in one `SyncList` page, 31 × `SYNC_LIST_PAD`; a full page of 32-byte entries is
/// 63 523 B as a `SyncOp`, within one content payload (M5a §4.4; orch, 2026-12-16).
pub const SYNC_LIST_MAX: usize = 1_984;
/// Every `SyncList` page but kind 7's is zero padded to a multiple of this many entries, an empty
/// page included, so a list shows a kind's count only to within 64 (M5a §4.4; orch, 2026-12-16).
pub const SYNC_LIST_PAD: usize = 64;
/// A `SyncList` goes only over a live link to that own device, or through a mailbox once there has
/// been no live link to it for this long (M5a §4.4; orch, 2026-12-16; name provisional).
pub const SYNC_LIST_MAILBOX_AFTER: Duration = secs(7 * DAY);
/// The most ops a device re-sends for one `SyncList` round (M5a §4.4; implementation constant,
/// orch, 2026-12-16).
pub const SYNC_RESEND_MAX: usize = 256;
/// A device sends each own device a `SyncDigest` at least this often (M5a §4.4).
pub const SYNC_DIGEST_EVERY: Duration = secs(DAY);
/// At most one `SyncDigest` per own peer device per this long, whatever triggered it; also at most
/// one `SyncList` round per kind per peer per this long (M5a §4.4).
pub const SYNC_DIGEST_GAP: Duration = secs(HOUR);
/// Ids in one `HAVE_IDS` offer (M5a §4.5 rule A), as many as a `GAP_REQUEST` can ask back.
pub const HAVE_IDS_MAX: usize = 40;
/// An own device offers a newly linked own device the ids of one conversation at most this
/// often, for `BUNDLE_MAX_LIFETIME_MAILBOX` after a contact device acknowledged the new manifest
/// (M5a §4.5 rule A; implementation constant).
pub const HAVE_IDS_EVERY: Duration = secs(DAY);
/// The most of its own unacknowledged messages a device sends again to a contact's remaining
/// devices when the contact's newer manifest drops a device (M5a §4.5 rule B; implementation
/// constant).
pub const RULE_B_RESEND_MAX: usize = 500;
/// A sender's own bundle for an owner's mailbox is not among the first this many bundles sent on a
/// busy link (M5a §5.3 rule 3; ordering only, never adds waiting).
pub const MBOX_HANDOVER_SKIP: u32 = 4;
/// A bundle with mailbox tags gets its expiry shortened by a uniform draw up to this
/// (M5a §5.3 rule 5).
pub const MBOX_EXPIRY_JITTER: Duration = secs(6 * HOUR);
/// The owner's mailbox choice runs this often (M5a §5.2: daily; implementation constant).
pub const MAILBOX_CHOICE_EVERY: Duration = secs(DAY);
/// A `MailboxAsk` with no answer for this long counts as `full` (M5a §5.2).
pub const MAILBOX_ANSWER_WAIT: Duration = secs(72 * HOUR);
/// An `accept` counts only for an ask younger than this: the mailbox may have ended the duty
/// `MAILBOX_UNNAMED_FOR` after its answer, so a day less, in which the set with the key gets there
/// (M5a §5.2; orch, issue #1, 8022094850, point 2; implementation).
pub const MAILBOX_ACCEPT_WITHIN: Duration = secs(MAILBOX_UNNAMED_FOR.as_secs() - DAY);
/// An `accept` sent more than this before the ask that it would answer belongs to an older ask.
/// The day is for the two clocks (M5a §5.2; orch, issue #1, 8105419355, section 2; implementation).
pub const MAILBOX_ANSWER_SKEW: Duration = secs(DAY);
/// A contact with no device seen for this long is not chosen, and a chosen mailbox is replaced
/// (M5a §5.2, ALGORITHMS §10: "silent for 72 h").
pub const MAILBOX_UNREACHABLE: Duration = secs(72 * HOUR);
/// A contact that answered `full`, or did not answer in `MAILBOX_ANSWER_WAIT`, is not chosen again
/// for this long (M5a §5.2: "for that day"; implementation constant).
pub const MAILBOX_FULL_FOR: Duration = secs(DAY);
/// A device serving an owner makes a `MailboxDuty` op with the owner's newest sighting at most
/// this often, so that the other own devices do not release the owner as idle (M5a §5.4;
/// implementation constant).
pub const MAILBOX_SEEN_SYNC_EVERY: Duration = secs(DAY);
/// How often the platform's free disk is read for the mailbox storage's cap (M5a §5.4: never more
/// than `MAILBOX_TOTAL_CAP_FREE_DISK_PERCENT` of it; implementation constant).
pub const MAILBOX_FREE_DISK_EVERY: Duration = secs(HOUR);
/// `ver` of the frame on `CHANNEL_PAIR`, by which two own devices recognise each other on a link
/// (M5a §4.6, §7.4; the pair-key proof, orch, issue #1, 7980774432). All of `PAIR_*` are
/// implementation constants.
pub const PAIR_LINK_VERSION: u8 = 0x01;
/// Slots in a pair frame, whatever the number of own devices: room for the other
/// `MANIFEST_MAX_DEVICES - 1`.
pub const PAIR_SLOTS: usize = 8;
/// One slot: the first 16 B of a keyed hash, or random bytes.
pub const PAIR_SLOT_LEN: usize = 16;
/// The control frame's body: the part header, `ver` and the slots; 137 B, also one S frame.
pub const PAIR_FRAME_LEN: usize = crate::route::PART_HEADER_LEN + 1 + PAIR_SLOTS * PAIR_SLOT_LEN;
/// Pair keys kept per own device: the newest, and the one before it until that is confirmed.
pub const PAIR_KEYS_HELD: usize = 2;
/// Keys tried on every received pair frame, dummies included, so that its time tells nothing about
/// the number of own devices.
pub const PAIR_TRIES: usize = PAIR_KEYS_HELD * (MANIFEST_MAX_DEVICES as usize - 1);
/// A pair key is replaced after this long, so that a copied one heals (as `SPK_ROTATION`).
pub const PAIR_KEY_ROTATION: Duration = secs(7 * DAY);
/// The maker of a pair key sends its message again after this long until it is confirmed. The wait
/// doubles with each time, up to `PAIR_KEY_REPEAT_MAX`, while nothing comes from that device.
pub const PAIR_KEY_REPEAT: Duration = secs(DAY);
/// The longest wait between two messages of a key that is not confirmed.
pub const PAIR_KEY_REPEAT_MAX: Duration = secs(8 * DAY);
/// Every device sends a pair frame on every link when it comes up, then this often.
pub const PAIR_FRAME_EVERY: Duration = secs(15 * MIN);
/// Pair frames checked per second per link; the rest are counted, not checked.
pub const PAIR_CHECK_RATE: u32 = 4;
/// `ver` of every message on `CHANNEL_REINTRO` (M5a §6.3, §7.4).
pub const REINTRO_LINK_VERSION: u8 = 0x01;
/// `nonce_R` and `nonce_C` of the reintroduction handshake.
pub const REINTRO_NONCE_LEN: usize = 16;
/// `probe` of `ReintroHello`: the first 16 B of a keyed hash.
pub const REINTRO_PROBE_LEN: usize = 16;
/// Largest message on `CHANNEL_REINTRO`: `ReintroAnswer` with a contact-mode setup (7 213 B).
pub const REINTRO_MSG_MAX: usize = 1 + 32 + 4 + SETUP_CONTACT_LEN;
/// `ReintroNotice`'s plaintext: `manifest_version (8) ‖ ObjectRef (65) ‖ anchor_count (1) ‖
/// anchors ‖ zeros`, padded to three anchors so every notice has one size (M5a §7.4; provisional).
pub const REINTRO_NOTICE_PLAIN_LEN: usize = 8 + OBJECT_REF_LEN + 1 + ANCHORS_MAX as usize * PRESENCE_ANCHOR_LEN;
/// `ReintroNotice`: `suite ‖ ver ‖ nonce (24) ‖ ct`, 266 B, one fragment.
pub const REINTRO_NOTICE_LEN: usize = 2 + XNONCE_LEN + REINTRO_NOTICE_PLAIN_LEN + AEAD_TAG_LEN;
/// The account beacon's padded plaintext (M5a §6.3, §7.4; provisional, for orch).
pub const BEACON_VALUE_LEN: usize = 512;
/// The sealed beacon, the BEP-44 value: `nonce ‖ ct ‖ tag`, 552 B.
pub const BEACON_SEALED_LEN: usize = XNONCE_LEN + BEACON_VALUE_LEN + AEAD_TAG_LEN;
/// `ObjectRef`: `object_key (32) ‖ object_hash (32) ‖ piece_count (1)` (M5a §7.4).
pub const OBJECT_REF_LEN: usize = 32 + 32 + 1;
/// Largest sealed `ManifestObject` (M5a §7.4; 8 devices are about 94 KB; provisional).
pub const MANIFEST_OBJECT_MAX: usize = 96 * KIB as usize;
/// Pieces of the largest manifest object, in the `BackupPiece` format.
pub const MANIFEST_OBJECT_PIECES_MAX: usize = MANIFEST_OBJECT_MAX.div_ceil(BACKUP_PIECE_DATA_MAX);
/// A restored account's old key set beacon and tags, and a manifest object's hold at an anchor
/// (M5a §6.3; §17, the owner, Q9, 2026-12-12).
pub const RESTORE_BEACON_HOLD: Duration = secs(31 * DAY);
/// Contacts pulled or pushed at once during a restore (M5a §6.3; provisional).
pub const REINTRO_PARALLEL: usize = 32;
/// No acknowledgement for this long, so read the beacon (M5a §6.3 case c; provisional).
pub const BEACON_ACK_WAIT: Duration = secs(2 * MIN);
/// Own sync's grace before the beacon alert (M5a §3.6; §17, the owner, Q9, 2026-12-12).
pub const BEACON_ALERT_WAIT: Duration = secs(10 * MIN);
/// Smallest framed record: `kind ‖ ver ‖ len` and an empty body.
pub const DEVLINK_RECORD_HEADER_LEN: usize = 6;
// One `Sealed` (ver ‖ ctr ‖ len ‖ ct) fits one device-link message.
const _: () = assert!(1 + 8 + 4 + DEVLINK_SEALED_CT_MAX <= DEVLINK_MSG_MAX);
// Backup v2 is a whole number of padding steps.
const _: () = assert!(BACKUP_V2_MAX.is_multiple_of(BACKUP_V2_STEP));
// Every own other device has a slot, and a pair frame fits every link's frame.
const _: () = assert!(PAIR_SLOTS >= MANIFEST_MAX_DEVICES as usize - 1 && PAIR_FRAME_LEN <= FRAME_S_CAP);
// Every backup piece's index and count fit one byte.
const _: () = assert!(BACKUP_PIECES_MAX <= 255);
// Every round of the history copy moves each conversation on (§2.7).
const _: () = assert!(HISTORY_TAIL >= 1);
// A `ReintroNotice` is one fragment (M5a §7.4).
const _: () = assert!(REINTRO_NOTICE_LEN <= FRAGMENT_FIRST_LEN);
// The sealed beacon fits a BEP-44 value (1 000 B).
const _: () = assert!(BEACON_SEALED_LEN <= 1000);
// An 8-device manifest object fits: `ver ‖ manifest_len ‖ manifest ‖ count ‖ (len ‖ record) × 8`,
// sealed.
const _: () = assert!(
    XNONCE_LEN + 1 + 4 + MANIFEST_MAX_LEN + 1 + MANIFEST_MAX_DEVICES as usize * (4 + PREKEY_RECORD_LEN) + AEAD_TAG_LEN
        <= MANIFEST_OBJECT_MAX
);

// ---------------------------------------------------------------- groups (M5b)
//
// docs/spec/M5b-groups.md §10 and M5b-layouts.md. None is in HLD §17; the times and numbers of
// passing on stay provisional until `hp-sim` has shown them (piece S).

/// Groups of one account. 50 once it's shown that relays carry it (§3.2).
pub const GROUPS_MAX: usize = 20;
/// Up to this many devices a group uses the sessions of 1:1 chats; above it sender keys (§5).
pub const GROUP_PAIRWISE_MAX: usize = 24;
/// A group that has shrunk goes back to the sessions at this many devices (§5.2).
pub const GROUP_PAIRWISE_BACK: usize = 16;
/// Arcs that a device cuts its own into (§1.5, rule 2) if it makes a stamp in less than
/// `GROUP_FAST_STAMP`, and otherwise.
pub const GROUP_PARTS: usize = 24;
pub const GROUP_PARTS_SLOW: usize = 8;
pub const GROUP_FAST_STAMP: Duration = Duration::from_millis(100);
/// An arc is good for this long after the message's `sent_ms` (§1.5, rule 5).
pub const GROUP_ARC_LIFE: Duration = secs(MIN);
/// No ack for this long, so the arc goes to another device in it (§1.5, rule 4).
pub const GROUP_HAND_WAIT: Duration = Duration::from_millis(4_500);
/// A linked device says within this time that it took an arc (§1.5, rule 2).
pub const GROUP_SHARE_WAIT: Duration = secs(1);
/// And within this one that it has served it.
pub const GROUP_SERVED_WAIT: Duration = secs(15);
/// The anchor looks for a tag again after this long, up to `GROUP_LOOK_TIMES` in all (§1.5, rule 7).
pub const GROUP_LOOK_AGAIN: Duration = secs(5);
pub const GROUP_LOOK_TIMES: u32 = 3;
/// The writer sets up with those who haven't come after this long (§5.3).
pub const GROUP_SETUP_WAIT: Duration = secs(10 * MIN);
/// Notices of new writers that a device answers in a day, in all groups together (§5.3).
pub const GROUP_SETUPS_DAY: u32 = 30;
/// Messages of one device that others pass on in `GROUP_RATE_WINDOW`, and in a day (§3.3).
pub const GROUP_RATE: u32 = 60;
pub const GROUP_RATE_WINDOW: Duration = secs(10 * MIN);
pub const GROUP_RATE_DAY: u32 = 1_000;
/// Envelopes that don't open and are passed on all the same, for each group in `GROUP_RATE_WINDOW`
/// (layouts §2.2).
pub const GROUP_BLIND: u32 = 10;
/// Envelopes kept for others: how long, and how much for each group (§5.5).
pub const GROUP_KEEP: Duration = secs(30 * DAY);
pub const GROUP_KEEP_BYTES: u64 = 16 * MIB;
/// Doors of a group, and how long a door key is in use; the one before is kept as long again (§4).
pub const GROUP_DOORS: usize = 3;
pub const GROUP_DOOR_ROTATION: Duration = secs(90 * DAY);
/// An offer of the group can be accepted for this long, and is taken back after `GROUP_OFFER_BACK`
/// (§6.6).
pub const GROUP_OFFER_FOR: Duration = secs(5 * DAY);
pub const GROUP_OFFER_BACK: Duration = secs(7 * DAY);
/// Message keys kept of one chain for numbers that were passed over (layouts §2.2).
pub const GROUP_SKIP_MAX: u32 = 1_000;
/// How long a group's object lies at its author's anchors (layouts §5.1).
pub const GROUP_OBJECT_HOLD: Duration = secs(3 * DAY);
/// Parts of one group message (layouts §2.1).
pub const GROUP_PARTS_MAX: u8 = 8;
/// `seq ‖ part ‖ parts ‖ state_tag ‖ secret_id`.
pub const GROUP_PART_HEADER_LEN: usize = 8 + 1 + 1 + 8 + 4;
/// The plaintext of an envelope `0x17`: `signature ‖ len ‖ GroupPart ‖ zeros`.
pub const GROUP_PLAIN_LEN: usize = ENVELOPE_LEN - 1 - 4 - 8 - AEAD_TAG_LEN;
/// Content bytes of a part in an envelope `0x17`.
pub const GROUP_PART_DATA_BIG: usize = GROUP_PLAIN_LEN - 64 - 2 - GROUP_PART_HEADER_LEN;
/// Content bytes of a part in a device message `0x06`, and in one that names the device that wrote it.
/// A ratchet body has room for one braid piece beside it, as always.
pub const GROUP_PART_DATA_SMALL: usize = RATCHET_BODY_LEN - PQ_PIECE_LEN - 2 - 2 - 8 - GROUP_PART_HEADER_LEN;
pub const GROUP_PART_DATA_RESENT: usize = GROUP_PART_DATA_SMALL - DEVICE_ID_LEN;
/// The largest operation, whole (layouts §4.1).
pub const GROUP_OP_MAX: usize = 40 * KIB as usize;
/// Parents of one operation.
pub const GROUP_OP_PARENTS_MAX: usize = 8;
/// Accounts of one `Add`.
pub const GROUP_ADD_MAX: usize = 16;
/// Devices in the cut-off of one account: those of its manifest and those revoked.
pub const GROUP_CUT_MAX: usize = MANIFEST_MAX_DEVICES as usize + MANIFEST_MAX_REVOKED as usize;
/// Devices in the cut-off of a whole group.
pub const GROUP_CUT_ALL_MAX: usize = GROUP_MAX_MEMBERS as usize * MANIFEST_MAX_DEVICES as usize;
/// The largest sealed `GroupObject` (layouts §5.1), as a manifest object.
pub const GROUP_OBJECT_MAX: usize = MANIFEST_OBJECT_MAX;
/// Ids in one `Ask`, for messages and for operations.
pub const GROUP_ASK_MESSAGES: usize = 24;
pub const GROUP_ASK_OPS: usize = 6;
/// Heads of the log and of the message graph in one `Heads`.
pub const GROUP_HEADS_OPS: usize = 4;
pub const GROUP_HEADS_MESSAGES: usize = 8;
/// Objects asked for in one message between two linked members.
pub const GROUP_LINK_ASK_MAX: usize = 8;
const _: () = assert!(GROUP_PLAIN_LEN == 371 && GROUP_PART_DATA_BIG == 283 && GROUP_PART_DATA_SMALL == 233 && GROUP_PART_DATA_RESENT == 217);
const _: () = assert!(GROUP_CUT_MAX == 40);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layout_sums() {
        assert_eq!(FRAME_HEADER_LEN + FRAME_S_CAP + AEAD_TAG_LEN, FRAME_S);
        assert_eq!(FRAME_S_CAP, 491);
        assert_eq!(FRAME_M_CAP, 1003);
        assert_eq!(BUNDLE_PAYLOAD_LEN, 408);
        assert_eq!(BUNDLE_PAYLOAD_OFFSET, 8 + BUNDLE_ID_LEN + POSTAGE_NONCE_LEN + TAG_SLOTS * TAG_LEN);
        assert_eq!(SYMBOL_USED_LEN, 353);
        assert_eq!(MANIFEST_DEVICE_ENTRY_LEN, 3224);
        assert_eq!(DEVLINK_MSG_MAX, 63_680);
        // M4c sizes, S7 §9.6
        assert_eq!(PREKEY_RECORD_LEN, 6860);
        assert_eq!(PRESENCE_SEALED_LEN, 554);
        assert_eq!(INVITE_BUNDLE_LEN, 7143);
        assert_eq!(INVITE_BUNDLE_SEALED_LEN, 7185);
        assert_eq!((INVITE_BUNDLE_PERSONAL_LEN, INVITE_BUNDLE_PERSONAL_SEALED_LEN), (8167, 8209));
        assert_eq!((MARK_LIST_LEN, UNBLOCK_PLAIN_LEN, UNBLOCK_SEALED_LEN), (1024, 38, 80));
        assert_eq!(fragment_count(UNBLOCK_SEALED_LEN), Some(1));
        assert_eq!(MANIFEST_MIN_LEN, 16_513);
        assert_eq!(MANIFEST_MAX_LEN, 39_593);
        assert_eq!(CONTACT_REQUEST_HEADER_LEN, 30);
        assert_eq!(CONTACT_REQUEST_LEN, 9342);
        assert_eq!(fragment_count(CONTACT_REQUEST_LEN), Some(25));
        assert_eq!(fragment_count(SETUP_CONTACT_LEN), Some(19));
        assert_eq!(fragment_count(INVITE_BUNDLE_SEALED_LEN), Some(19));
        assert_eq!(fragment_count(REINTRO_NOTICE_LEN), Some(1));
        // the longest that fits, and what 19 fragments hold
        assert_eq!((fragment_count(12_483), fragment_count(12_484), fragment_count(0)), (Some(FRAGMENTS_MAX as u8), None, None));
        assert_eq!((fragment_count(387), fragment_count(388), fragment_count(765), fragment_count(766)), (Some(1), Some(2), Some(2), Some(3)));
        assert_eq!((fragment_count(7_191), fragment_count(7_192)), (Some(19), Some(20)));
        assert_eq!(PREKEY_RECORD_LEN.div_ceil(CONTENT_CHUNK_DATA_LEN), 19);
        assert_eq!(MANIFEST_MIN_LEN.div_ceil(CONTENT_CHUNK_DATA_LEN), 46);
        assert_eq!(INVITE_BUNDLE_SEALED_LEN.div_ceil(900), 8);
        const { assert!(INVITE_BUNDLE_PERSONAL_SEALED_LEN <= INVITE_BUNDLE_MAX) };
        const { assert!(CONTACT_REQUEST_LEN - CONTACT_REQUEST_HEADER_LEN <= SETUP_MAX_LEN) };
        assert_eq!(AIK_PUBLIC_KEY_LEN, HYBRID_PUBLIC_KEY_LEN + 32);
        assert_eq!(AIK_SIGNATURE_LEN, HYBRID_SIGNATURE_LEN + 7856);
        assert_eq!(XWH_PUBLIC_KEY_LEN, XWING_PUBLIC_KEY_LEN + 2241);
        assert_eq!(XWH_CIPHERTEXT_LEN, XWING_CIPHERTEXT_LEN + 4433);
        // 17 contact requests (25 bundles each, charged with the store's item overhead) per
        // reserved invite tag (M4c D7, Q2)
        assert_eq!(INVITE_TAG_QUOTA / (25 * (BUNDLE_LEN as u64 + STORE_ITEM_OVERHEAD)), 17);
        assert_eq!(REQUEST_BODY_LEN, 2 + ACCOUNT_ID_LEN + 1 + DISPLAY_NAME_MAX + 32 + 1 + 32 + 1 + INTRO_TOKENS as usize * INTRO_TOKEN_LEN + 1 + INVITE_KEY_LEN + 2);
        assert_eq!(ADDRESS_KEY_SET_LEN, 2 + 8 + 8 + 8 + 32 + 32 + 1 + 32 + 1 + INVITE_MBOX_SLOTS * 32 + 32 + 2);
        assert_eq!(COVER_NONCE_LEN + ENVELOPE_LEN, BUNDLE_PAYLOAD_LEN);
        assert_eq!(9 + RATCHET_HEADER_LEN + 16 + RATCHET_BODY_LEN + 16, ENVELOPE_LEN);
        assert_eq!(10 + FRAGMENT_DATA_LEN, ENVELOPE_LEN);
        assert_eq!(13 + FRAGMENT_FIRST_LEN, ENVELOPE_LEN);
        assert_eq!(21 + CONTENT_CHUNK_DATA_LEN + 16, ENVELOPE_LEN);
        assert_eq!(VAULT_BLOB_LEN, 4 + VAULT_SALT_LEN + XNONCE_LEN + 32 + AEAD_TAG_LEN);
        const { assert!(2 * BUNDLE_LEN <= FRAME_M_CAP) };
        const { assert!(BUNDLE_LEN <= FRAME_S_CAP) };
    }

    #[test]
    fn binary_units() {
        assert_eq!(RELAY_STORE_DEFAULT, 200 * 1024 * 1024);
        assert_eq!(PRM_STRANGER_CAP, 262_144);
        assert_eq!(ATTACHMENT_MAX, 4 << 30);
    }
}
