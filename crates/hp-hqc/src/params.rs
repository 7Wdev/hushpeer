//! HQC-1 (NIST level 1) parameters of HQC v5.1.0. Levels 3 and 5 are left out (M4c spec §5.1).

/// Seed size in bytes.
pub(crate) const SEED_BYTES: usize = 32;
/// Salt size in bytes.
pub(crate) const SALT_BYTES: usize = 16;
/// Shared secret size in bytes.
pub(crate) const SS_BYTES: usize = 32;
/// GF(2^M) parameter M.
#[allow(dead_code)]
pub(crate) const PARAM_M: usize = 8;

/// Internal runtime parameter set.
#[doc(hidden)]
#[derive(Debug, Clone, Copy)]
pub struct HqcParameters {
    /// Ring dimension.
    pub n: usize,
    /// RS code length.
    pub n1: usize,
    /// RM code length.
    pub n2: usize,
    /// Concatenated code length n1*n2.
    pub n1n2: usize,
    /// Message length in bytes.
    pub k: usize,
    /// RS error-correction capability.
    pub delta: usize,
    /// Secret key Hamming weight.
    pub w: usize,
    /// Error vector Hamming weight.
    pub w_e: usize,
    /// Random vector Hamming weight.
    pub w_r: usize,
    /// Byte size of n-bit vector: ceil(n/8).
    pub n_bytes: usize,
    /// Byte size of n1n2-bit vector: ceil(n1n2/8).
    pub n1n2_bytes: usize,
    /// u64 array size for n-bit vector: ceil(n/64).
    pub vec_n_size_64: usize,
    /// Public key size in bytes: SEED_BYTES + n_bytes.
    pub pk_bytes: usize,
    /// Ciphertext size in bytes: n_bytes + n1n2_bytes + SALT_BYTES.
    pub ct_bytes: usize,
    /// Reduction mask for top u64 word.
    pub red_mask: u64,
    /// Barrett reciprocal for constant-time modular reduction: floor(2^32 / n).
    pub barrett_recip: u32,
    /// RS generator polynomial coefficients (ascending degree, monic).
    pub rs_poly: &'static [u8],
    /// HQC v5.1.0: alpha^((i+1)j), [2t][n1-1] row-major.
    pub alpha_ij_pow: &'static [u8],
    /// HQC v5.1.0: beta^j for the k message positions, [k][t] row-major.
    pub eval_alpha_pow: &'static [u8],
}

/// HQC-128 parameters.
pub(crate) const HQC_128: HqcParameters = HqcParameters {
    n: 17669,
    n1: 46,
    n2: 384,
    n1n2: 17664,
    k: 16,
    delta: 15,
    w: 67,
    w_e: 76,
    w_r: 76,
    n_bytes: 2209,
    n1n2_bytes: 2208,
    vec_n_size_64: 277,
    pk_bytes: 2241,
    ct_bytes: 4433,
    red_mask: 0x1f,
    barrett_recip: 243079, // floor(2^32 / 17669)
    rs_poly: &crate::tables::RS_POLY_128,
    alpha_ij_pow: &crate::tables::ALPHA_IJ_POW_128,
    eval_alpha_pow: &crate::tables::EVAL_ALPHA_POW_128,
};

// Maximum sizes for stack-allocated arrays.
pub(crate) const MAX_N1: usize = 46;
pub(crate) const MAX_DELTA: usize = 15;
/// Maximum fixed-vector Hamming weight (w_e/w_r of HQC-1).
pub(crate) const MAX_W: usize = 76;

/// Fixed-size buffer abstraction over `[T; N]` arrays.
///
/// Lets generic code allocate exact per-level stack buffers through the
/// associated types on [`HqcParams`] without heap allocation or unstable
/// `generic_const_exprs`.
#[doc(hidden)]
pub trait Buffer<T: Copy + Default>: AsRef<[T]> + AsMut<[T]> + Clone {
    /// A zero-initialized buffer.
    fn zeroed() -> Self;
}

impl<T: Copy + Default, const N: usize> Buffer<T> for [T; N] {
    fn zeroed() -> Self {
        [T::default(); N]
    }
}

mod sealed {
    /// Sealed trait preventing external implementations of [`HqcParams`](super::HqcParams).
    pub trait Sealed {}
}

/// Trait defining an HQC parameter set.
///
/// Sealed: cannot be implemented outside this crate. The only parameter set is [`Hqc128Params`].
pub trait HqcParams: sealed::Sealed + 'static {
    /// n-bit vector as u64 words: `[u64; ceil(n/64)]`.
    #[doc(hidden)]
    type VecN: Buffer<u64>;
    /// n1n2-bit vector as u64 words: `[u64; ceil(n1n2/64)]`.
    #[doc(hidden)]
    type VecN1N2: Buffer<u64>;
    /// Full Karatsuba product: `[u64; 2*ceil(n/64)]`.
    #[doc(hidden)]
    type ProdBuf: Buffer<u64>;
    /// n-bit vector as bytes: `[u8; ceil(n/8)]`.
    #[doc(hidden)]
    type NBytesBuf: Buffer<u8>;
    /// Message buffer: `[u8; k]`.
    #[doc(hidden)]
    type KBuf: Buffer<u8>;
    /// Public key bytes: `[u8; pk_bytes]`.
    #[doc(hidden)]
    type PkBuf: Buffer<u8>;
    /// Ciphertext bytes: `[u8; ct_bytes]`.
    #[doc(hidden)]
    type CtBuf: Buffer<u8>;
    /// PKE ciphertext bytes (u || v, no salt): `[u8; n_bytes + n1n2_bytes]`.
    #[doc(hidden)]
    type CPkeBuf: Buffer<u8>;

    /// Runtime parameter struct for internal operations.
    #[doc(hidden)]
    fn params() -> &'static HqcParameters;
}

/// HQC-128 parameter marker (NIST Level 1, 128-bit security).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Hqc128Params;

impl sealed::Sealed for Hqc128Params {}

impl HqcParams for Hqc128Params {
    type VecN = [u64; 277];
    type VecN1N2 = [u64; 276];
    type ProdBuf = [u64; 554];
    type NBytesBuf = [u8; 2209];
    type KBuf = [u8; 16];
    type PkBuf = [u8; 2241];
    type CtBuf = [u8; 4433];
    type CPkeBuf = [u8; 4417];
    fn params() -> &'static HqcParameters {
        &HQC_128
    }
}

