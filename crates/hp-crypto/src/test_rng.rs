//! Deterministic RNG for tests and benchmarks only (spec §9.1): BLAKE3 in XOF mode over a
//! 32-byte seed. Compiled only with the `test-rng` feature or in this crate's tests.

use core::convert::Infallible;

use rand_core::{TryCryptoRng, TryRng};

/// Not for production use: anyone who knows the seed knows every output.
pub struct TestRng {
    xof: blake3::OutputReader,
}

impl TestRng {
    pub fn from_seed(seed: [u8; 32]) -> Self {
        let mut h = blake3::Hasher::new_derive_key("hushpeer/test-only/rng");
        h.update(&seed);
        Self { xof: h.finalize_xof() }
    }

    /// Convenience: seed from a small integer.
    pub fn seeded(n: u64) -> Self {
        let mut s = [0u8; 32];
        s[..8].copy_from_slice(&n.to_be_bytes());
        Self::from_seed(s)
    }
}

impl TryRng for TestRng {
    type Error = Infallible;

    fn try_next_u32(&mut self) -> Result<u32, Infallible> {
        let mut b = [0u8; 4];
        self.xof.fill(&mut b);
        Ok(u32::from_le_bytes(b))
    }

    fn try_next_u64(&mut self) -> Result<u64, Infallible> {
        let mut b = [0u8; 8];
        self.xof.fill(&mut b);
        Ok(u64::from_le_bytes(b))
    }

    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Infallible> {
        self.xof.fill(dst);
        Ok(())
    }
}

impl TryCryptoRng for TestRng {}
