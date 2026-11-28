//! Secret holders (spec §2.2): zeroized on drop, not `Clone`/`Copy`/`PartialEq`, `Debug` prints
//! `<redacted>`, compared with `subtle`.

use rand_core::CryptoRng;
use subtle::{Choice, ConstantTimeEq};
use zeroize::{Zeroize, ZeroizeOnDrop};

/// `N` secret bytes.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SecretBytes<const N: usize>([u8; N]);

impl<const N: usize> SecretBytes<N> {
    /// Takes the array; the caller's copy is zeroized.
    pub fn from_array(mut a: [u8; N]) -> Self {
        let s = Self(a);
        a.zeroize();
        s
    }

    /// Copies from a slice of exactly `N` bytes.
    pub fn from_slice(s: &[u8]) -> Option<Self> {
        let mut out = Self([0u8; N]);
        if s.len() != N {
            return None;
        }
        out.0.copy_from_slice(s);
        Some(out)
    }

    pub fn random<R: CryptoRng + ?Sized>(rng: &mut R) -> Self {
        let mut out = Self([0u8; N]);
        rng.fill_bytes(&mut out.0);
        out
    }

    pub(crate) fn zero() -> Self {
        Self([0u8; N])
    }

    pub(crate) fn as_mut(&mut self) -> &mut [u8; N] {
        &mut self.0
    }

    pub fn expose_secret(&self) -> &[u8; N] {
        &self.0
    }
}

impl<const N: usize> ConstantTimeEq for SecretBytes<N> {
    fn ct_eq(&self, other: &Self) -> Choice {
        self.0.ct_eq(&other.0)
    }
}

impl<const N: usize> core::fmt::Debug for SecretBytes<N> {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "SecretBytes<{N}>(<redacted>)")
    }
}

/// A variable-length secret.
#[derive(Zeroize, ZeroizeOnDrop)]
pub struct SecretVec(Vec<u8>);

impl SecretVec {
    pub fn from_vec(v: Vec<u8>) -> Self {
        Self(v)
    }
    pub fn expose_secret(&self) -> &[u8] {
        &self.0
    }
    pub fn len(&self) -> usize {
        self.0.len()
    }
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }
    pub(crate) fn as_mut_vec(&mut self) -> &mut Vec<u8> {
        &mut self.0
    }
}

impl ConstantTimeEq for SecretVec {
    fn ct_eq(&self, other: &Self) -> Choice {
        // Length is not secret.
        if self.0.len() != other.0.len() {
            return Choice::from(0);
        }
        self.0.ct_eq(&other.0)
    }
}

impl core::fmt::Debug for SecretVec {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "SecretVec(len {}, <redacted>)", self.0.len())
    }
}
