//! The OS random generator for the node (HLD §15: randomness is injected; this is what production
//! injects). It uses the system CSPRNG through aws-lc, which rustls already links. A failure of the
//! system generator aborts the process: continuing without randomness is never acceptable.

use rand_core::{TryCryptoRng, TryRng};

pub struct OsRng;

impl TryRng for OsRng {
    type Error = core::convert::Infallible;
    fn try_next_u32(&mut self) -> Result<u32, Self::Error> {
        let mut b = [0u8; 4];
        self.try_fill_bytes(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }
    fn try_next_u64(&mut self) -> Result<u64, Self::Error> {
        let mut b = [0u8; 8];
        self.try_fill_bytes(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }
    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Self::Error> {
        let sr = rustls::crypto::aws_lc_rs::default_provider().secure_random;
        if sr.fill(dst).is_err() {
            std::process::abort();
        }
        Ok(())
    }
}

impl TryCryptoRng for OsRng {}
