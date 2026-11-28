//! libcrux implementation selection (HLD §4: verified code paths only; owner answer 1).
//!
//! - x86-64: libcrux's top-level functions, which use AVX2 when the CPU has it and the portable
//!   implementation otherwise. Both are in libcrux's verified set.
//! - Every other architecture (ARM phones in particular): the portable implementation, called
//!   explicitly, so libcrux's unverified NEON code is never reached.

#[cfg(target_arch = "x86_64")]
pub(crate) use libcrux_ml_dsa::ml_dsa_65 as mldsa;
#[cfg(not(target_arch = "x86_64"))]
pub(crate) use libcrux_ml_dsa::ml_dsa_65::portable as mldsa;
#[cfg(target_arch = "x86_64")]
pub(crate) use libcrux_ml_kem::mlkem768 as mlkem;
#[cfg(not(target_arch = "x86_64"))]
pub(crate) use libcrux_ml_kem::mlkem768::portable as mlkem;

/// Types shared by every backend.
pub(crate) use libcrux_ml_dsa::ml_dsa_65::{MLDSA65Signature, MLDSA65SigningKey, MLDSA65VerificationKey};
pub(crate) use libcrux_ml_kem::mlkem768::{MlKem768Ciphertext, MlKem768PrivateKey, MlKem768PublicKey};

/// Which lattice implementation this build calls, for `hp-bench` and the report.
pub fn lattice_backend() -> &'static str {
    if cfg!(target_arch = "x86_64") {
        if libcrux_platform_avx2() { "libcrux AVX2 (runtime dispatch)" } else { "libcrux portable (runtime dispatch, no AVX2)" }
    } else {
        "libcrux portable (explicit)"
    }
}

#[cfg(target_arch = "x86_64")]
fn libcrux_platform_avx2() -> bool {
    std::arch::is_x86_feature_detected!("avx2")
}
#[cfg(not(target_arch = "x86_64"))]
fn libcrux_platform_avx2() -> bool {
    false
}
