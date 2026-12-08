//! The GPU helper against the CPU search. On a machine without a usable GPU these tests pass
//! without testing anything, and say so.

use hp_crypto::{postage_bits, postage_mint, postage_mint_with, MintHelper};

#[test]
fn the_gpu_finds_the_cpus_nonces() {
    let Some(g) = hp_mint_gpu::probe() else {
        eprintln!("no usable GPU: nothing tested");
        return;
    };
    eprintln!("gpu: {}, {:.0} M tries/s, span 2^{}", g.name(), g.rate() / 1e6, g.span().trailing_zeros());
    for k in 0u8..24 {
        let id: [u8; 16] = core::array::from_fn(|i| k.wrapping_mul(41) ^ (i as u8).wrapping_mul(7) ^ 0xc3);
        let want = postage_mint(&id, 20).unwrap();
        // the GPU alone (one CPU thread shares the search), and with four
        assert_eq!(postage_mint_with(&id, 20, 1, Some(g.clone())).unwrap(), want, "id {k}");
        assert_eq!(postage_mint_with(&id, 20, 4, Some(g.clone())).unwrap(), want, "id {k}");
    }
}

#[test]
fn a_range_is_answered_with_its_smallest_hit() {
    let Some(g) = hp_mint_gpu::probe() else {
        eprintln!("no usable GPU: nothing tested");
        return;
    };
    let span = g.span();
    let id = [7u8; 16];
    for (start, bits) in [(0u64, 12u32), (span, 12), (3 * span + 4096, 14), (9 << 32, 12), ((9 << 32) + span, 16), (0, 32)] {
        let want = (start..start + span).find(|n| postage_bits(&id, &n.to_be_bytes()) >= bits);
        assert_eq!(g.search(&id, start, bits), Ok(want), "start {start} bits {bits}");
    }
    // a range whose low word would carry is refused (the CPU searches it)
    assert_eq!(g.search(&id, (1 << 32) - 4096, 12), Err(hp_crypto::MintHelperFailed));
}
