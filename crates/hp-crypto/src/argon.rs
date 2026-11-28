//! Argon2id (spec §2.10; HLD §4).

use argon2::{Algorithm, Argon2, AssociatedData, ParamsBuilder, Version};

use crate::error::CryptoError;
use crate::params::{
    ARGON2_MEMORY_KIB, ARGON2_OUT_LEN, ARGON2_PASSWORD_P, ARGON2_PASSWORD_T, ARGON2_REQUEST_P,
    ARGON2_REQUEST_T, ARGON2_SALT_LEN,
};
use crate::secret::SecretBytes;

/// The two profiles of HLD §4.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Argon2Profile {
    /// Recovery passphrase, PIN fallback: 64 MiB, t = 3, p = 4 (RFC 9106 second profile).
    Password,
    /// One evaluation of the contact-request work puzzle: 64 MiB, t = 1, p = 1.
    RequestWork,
}

/// Argon2id v1.3, 16-byte salt, 32-byte output.
pub fn argon2id(profile: Argon2Profile, password: &[u8], salt: &[u8; ARGON2_SALT_LEN]) -> Result<SecretBytes<ARGON2_OUT_LEN>, CryptoError> {
    let (t, p) = match profile {
        Argon2Profile::Password => (ARGON2_PASSWORD_T, ARGON2_PASSWORD_P),
        Argon2Profile::RequestWork => (ARGON2_REQUEST_T, ARGON2_REQUEST_P),
    };
    let mut out = SecretBytes::<ARGON2_OUT_LEN>::zero();
    argon2id_raw(ARGON2_MEMORY_KIB, t, p, None, &[], password, salt, out.as_mut())?;
    Ok(out)
}

/// Full-parameter Argon2id, for the RFC 9106 test vector (secret and associated data).
#[allow(clippy::too_many_arguments)]
pub(crate) fn argon2id_raw(m_kib: u32, t: u32, p: u32, secret: Option<&[u8]>, ad: &[u8], password: &[u8], salt: &[u8], out: &mut [u8]) -> Result<(), CryptoError> {
    let mut pb = ParamsBuilder::new();
    pb.m_cost(m_kib).t_cost(t).p_cost(p).output_len(out.len());
    if !ad.is_empty() {
        pb.data(AssociatedData::new(ad).map_err(|_| CryptoError::Argon2)?);
    }
    let params = pb.build().map_err(|_| CryptoError::Argon2)?;
    let a = match secret {
        Some(s) => Argon2::new_with_secret(s, Algorithm::Argon2id, Version::V0x13, params).map_err(|_| CryptoError::Argon2)?,
        None => Argon2::new(Algorithm::Argon2id, Version::V0x13, params),
    };
    a.hash_password_into(password, salt, out).map_err(|_| CryptoError::Argon2)
}
