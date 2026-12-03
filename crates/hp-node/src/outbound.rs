//! Building a bundle from an envelope (M3 spec §5.4; the M2 simulator's rules): one pure function.

use hp_crypto::{postage_mint_parallel, tag, SecretBytes, TagKind};
use hp_route::commit_of;
use hp_wire::consts::{BUNDLE_HOPS_INITIAL, ENVELOPE_LEN, SPRAY_COPIES};
use hp_wire::{Bundle, BundleFields, BundleKind, Payload};
use rand_core::CryptoRng;

/// Bundle expiry: 72 h (HLD §8.3, `BUNDLE_MAX_LIFETIME`).
pub const LIFETIME_MS: u64 = 72 * 3600 * 1000;

/// `epoch = unix_seconds / 86 400` (HLD §8.1).
pub fn epoch_of(now_ms: u64) -> u64 {
    now_ms / 86_400_000
}

/// The current device tag of `device` under `tag_key`.
pub fn device_tag(tag_key: &SecretBytes<32>, device: &[u8; 16], now_ms: u64) -> [u8; 8] {
    tag(tag_key, TagKind::Device(device), epoch_of(now_ms))
}

/// The bundle for `envelope`, addressed to `tag0`, with the routing ack commitment of `ack` in slot
/// 4 (random when the envelope is not acknowledged) and random unused slots; postage minted at
/// `postage_bits` on up to `threads` threads (CPU-bound: call off the engine thread).
pub fn build(envelope: &[u8; ENVELOPE_LEN], tag0: [u8; 8], ack: Option<&[u8; 16]>, expiry_ms: u64, postage_bits: u8, threads: usize, rng: &mut dyn CryptoRng) -> Option<Bundle> {
    let mut tags = [[0u8; 8]; 5];
    tags[0] = tag0;
    for t in tags.iter_mut().skip(1) {
        rng.fill_bytes(t);
    }
    if let Some(a) = ack {
        tags[4] = commit_of(a);
    }
    let mut b = Bundle::new(
        BundleKind::Msg,
        BundleFields {
            priority: 2,
            hops_left: BUNDLE_HOPS_INITIAL,
            copies: SPRAY_COPIES,
            expiry: (expiry_ms / 60_000) as u32,
            postage_nonce: [0; 8],
            tags,
            payload: Payload::Sealed(Box::new(*envelope)),
        },
    )
    .ok()?;
    let n = postage_mint_parallel(b.bundle_id(), postage_bits, threads).ok()?;
    b.set_postage_nonce(n);
    Some(b)
}
