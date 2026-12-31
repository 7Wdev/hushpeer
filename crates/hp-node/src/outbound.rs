//! Building a bundle from an envelope (M3 spec §5.4; the M2 simulator's rules): one pure function.

use hp_crypto::{ack_tag, postage_mint_parallel, tag, CoverKey, SecretBytes, TagKind};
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

/// The bundle for `envelope`, addressed to `tag0` and under the cover for it (M1b §6.7), with the
/// routing ack commitment that `ack`, the envelope's ack secret, has under this tag in slot 4 (random
/// when the envelope is not acknowledged) and random unused slots; postage minted at `postage_bits`
/// on up to `threads` threads (CPU-bound: call off the engine thread).
#[allow(clippy::too_many_arguments)]
pub fn build(envelope: &[u8; ENVELOPE_LEN], tag0: [u8; 8], cover: &CoverKey, ack: Option<&[u8; 16]>, expiry_ms: u64, postage_bits: u8, threads: usize, rng: &mut dyn CryptoRng) -> Option<Bundle> {
    let mut b = unstamped(envelope, tag0, cover, ack, expiry_ms, rng)?;
    let n = postage_mint_parallel(b.bundle_id(), postage_bits, threads).ok()?;
    b.set_postage_nonce(n);
    Some(b)
}

/// `build` before its mint: the bundle with a zero postage nonce. Its bundle id is final (the id
/// does not cover the nonce), so a burst of bundles can be built first and minted after, each
/// with its successor known (`stamp_burst`).
pub fn unstamped(envelope: &[u8; ENVELOPE_LEN], tag0: [u8; 8], cover: &CoverKey, ack: Option<&[u8; 16]>, expiry_ms: u64, rng: &mut dyn CryptoRng) -> Option<Bundle> {
    unstamped_with(envelope, tag0, cover, &[], ack, expiry_ms, rng)
}

/// `unstamped` with the recipient's mailbox tags (M5a §5.3, `duty::mailbox_tags`) in slots 1 to
/// 3, the rest of them random as before; at most 3 are taken. The header is the same for every
/// envelope, whatever is in it: the cover would be of no use if it said so.
pub fn unstamped_with(envelope: &[u8; ENVELOPE_LEN], tag0: [u8; 8], cover: &CoverKey, mbox: &[[u8; 8]], ack: Option<&[u8; 16]>, expiry_ms: u64, rng: &mut dyn CryptoRng) -> Option<Bundle> {
    let mut tags = [[0u8; 8]; 5];
    tags[0] = tag0;
    for (k, t) in tags.iter_mut().enumerate().skip(1) {
        match mbox.get(k - 1).filter(|_| k <= 3) {
            Some(m) => *t = *m,
            None => rng.fill_bytes(t),
        }
    }
    if let Some(a) = ack {
        tags[4] = commit_of(&ack_tag(a, &tag0));
    }
    // the tags are fixed now: the cover depends on all five
    let payload = cover.cover(&tags, envelope);
    Bundle::new(
        BundleKind::Msg,
        BundleFields {
            priority: 2,
            hops_left: BUNDLE_HOPS_INITIAL,
            copies: SPRAY_COPIES,
            expiry: (expiry_ms / 60_000) as u32,
            postage_nonce: [0; 8],
            tags,
            payload: Payload::Sealed(Box::new(payload)),
        },
    )
    .ok()
}

/// A key for bundles whose cover plays no part in a test.
#[cfg(test)]
pub fn any_cover() -> CoverKey {
    CoverKey::undated(hp_crypto::CoverKind::Reply, &SecretBytes::from_array([0x2C; 32]))
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::{postage_bits, MintHelper, MintHelperFailed, PostageBurst};
    use rand_core::Rng;
    use std::sync::Arc;

    /// A mint helper on the CPU, one range per call (the default stream), so the burst's helper
    /// path runs without a GPU.
    struct CpuHelper;

    impl MintHelper for CpuHelper {
        fn span(&self) -> u64 {
            1 << 14
        }
        fn search(&self, id: &[u8; 16], start: u64, bits: u32) -> Result<Option<u64>, MintHelperFailed> {
            Ok((start..start + self.span()).find(|n| postage_bits(id, &n.to_be_bytes()) >= bits))
        }
    }

    /// M5a §5.3: the recipient's mailbox tags take slots 1 to 3, the ack commitment slot 4; with
    /// fewer than 3 the rest stay random, and a fourth is never taken.
    #[test]
    fn the_mailbox_tags_take_slots_one_to_three() {
        let mut rng = hp_link::rng::OsRng;
        let env = [7u8; ENVELOPE_LEN];
        let m = [[1u8; 8], [2; 8], [3; 8], [4; 8]];
        let k = CoverKey::undated(hp_crypto::CoverKind::Reply, &SecretBytes::from_array([6; 32]));
        let b = unstamped_with(&env, [9; 8], &k, &m, Some(&[5; 16]), 3_600_000, &mut rng).unwrap();
        assert_eq!(b.tags(), &[[9; 8], [1; 8], [2; 8], [3; 8], commit_of(&ack_tag(&[5; 16], &[9; 8]))]);
        let Payload::Sealed(p) = b.payload() else { panic!() };
        assert_eq!(k.uncover(b.tags(), p), Some(env));
        let b = unstamped_with(&env, [9; 8], &k, &m[..1], None, 3_600_000, &mut rng).unwrap();
        assert_eq!(&b.tags()[..2], &[[9; 8], [1; 8]]);
        assert!(!b.tags()[2..].contains(&[1; 8]) && !b.tags()[2..].contains(&[4; 8]));
    }

    /// M1b §6.7: the header stays in the clear, so nothing in it may say what the cover hides. One bundle
    /// of each type of envelope under each kind of tag that it can come under, field by field.
    #[test]
    fn the_header_is_the_same_whatever_is_inside() {
        use hp_crypto::CoverKind as K;
        use hp_wire::session::*;
        let mut rng = hp_link::rng::OsRng;
        let fragment = |t: u8, len: usize| hp_session::device::fragment(t, &vec![7; len]).unwrap()[0];
        let ratchet = Envelope::Ratchet(RatchetEnvelope { hint: [1; 8], c_h: [2; hp_wire::consts::RATCHET_HEADER_LEN + 16], c_b: Box::new([3; hp_wire::consts::RATCHET_BODY_LEN + 16]) }).encode().unwrap();
        let chunk = Envelope::Chunk(ContentChunk { content_id: [4; 16], index: 1, count: 9, sealed: Box::new([5; hp_wire::consts::CONTENT_CHUNK_DATA_LEN + 16]) }).encode().unwrap();
        let all = [
            (ratchet, vec![K::Device, K::Invite, K::Reply]),
            (chunk, vec![K::Device, K::Account, K::Invite, K::Reply]),
            (fragment(ETYPE_SETUP, 7_176), vec![K::Device]),
            (fragment(ETYPE_REQUEST, hp_wire::consts::CONTACT_REQUEST_LEN), vec![K::Invite]),
            (fragment(ETYPE_INVITE_BUNDLE, 7_185), vec![K::Lan]),
            (fragment(ETYPE_REINTRO, 266), vec![K::Device, K::Account]),
            (fragment(ETYPE_UNBLOCK, hp_wire::consts::UNBLOCK_SEALED_LEN), vec![K::Unblock]),
        ];
        let now = 1_800_000_000_000;
        let mut heads = std::collections::BTreeSet::new();
        for (env, kinds) in all {
            for k in kinds {
                assert!(hp_session::Under { kind: k, slot0: None }.allows(env[0]), "control: {k:?} {:#x}", env[0]);
                let key = CoverKey::undated(k, &SecretBytes::from_array([9; 32]));
                let b = unstamped(&env, [k as u8; 8], &key, Some(&[8; 16]), now + LIFETIME_MS, &mut rng).unwrap();
                heads.insert((format!("{:?}", b.kind()), b.priority(), b.hops_left(), b.copies(), b.expiry()));
            }
        }
        assert_eq!(heads.into_iter().collect::<Vec<_>>(), [("Msg".to_string(), 2, BUNDLE_HOPS_INITIAL, SPRAY_COPIES, ((now + LIFETIME_MS) / 60_000) as u32)]);
    }

    /// M4c speed-up g+j, the stand-in's test: a first contact's stamps are the same with and
    /// without the burst. 25 bundles are built first, without postage, and minted as the engine
    /// mints them (each with its successor as `next`, with a helper beside the CPU threads); each
    /// nonce is `postage_mint`'s, and stamping does not change a bundle's id.
    #[test]
    fn a_burst_stamps_as_one_bundle_at_a_time() {
        let mut rng = hp_link::rng::OsRng;
        let bits = 16;
        let bundles: Vec<Bundle> = (0..25u8)
            .map(|k| {
                let mut env = [0u8; ENVELOPE_LEN];
                rng.fill_bytes(&mut env);
                unstamped(&env, [k; 8], &CoverKey::undated(hp_crypto::CoverKind::Lan, &SecretBytes::from_array([k; 32])), (k % 2 == 0).then_some(&[k; 16]), 3_600_000, &mut rng).unwrap()
            })
            .collect();
        let alone: Vec<[u8; 8]> = bundles.iter().map(|b| hp_crypto::postage_mint(b.bundle_id(), bits).unwrap()).collect();
        for helper in [None, Some(Arc::new(CpuHelper) as Arc<dyn MintHelper>)] {
            let mut burst = PostageBurst::with(bits, 2, helper).unwrap();
            for (k, b) in bundles.iter().enumerate() {
                let next = bundles.get(k + 1).map(|n| *n.bundle_id());
                let n = burst.mint(b.bundle_id(), next.as_ref());
                assert_eq!(n, alone[k], "bundle {k}");
                let mut stamped = b.clone();
                stamped.set_postage_nonce(n);
                let back = Bundle::decode(&stamped.encode()).unwrap();
                assert_eq!(back.bundle_id(), b.bundle_id(), "the id does not cover the nonce");
                assert!(postage_bits(back.bundle_id(), back.postage_nonce()) >= u32::from(bits));
            }
        }
    }
}
