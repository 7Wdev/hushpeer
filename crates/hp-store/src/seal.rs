//! Sealed columns (M1a spec §2.3): `RandomNonceAead`, value = `nonce (24) ‖ ciphertext ‖ tag
//! (16)`, AAD = `u8(len(table)) ‖ table ‖ u8(len(column)) ‖ column ‖ row_key`.

use hp_crypto::{RandomNonceAead, SecretBytes, SecretVec};
use rand_core::CryptoRng;

use crate::error::StoreError;
use crate::Result;

const OVERHEAD: usize = 24 + 16;

fn aad(table: &str, column: &str, row_key: &[u8]) -> Vec<u8> {
    let mut a = Vec::with_capacity(2 + table.len() + column.len() + row_key.len());
    a.push(table.len() as u8);
    a.extend_from_slice(table.as_bytes());
    a.push(column.len() as u8);
    a.extend_from_slice(column.as_bytes());
    a.extend_from_slice(row_key);
    a
}

fn copy(k: &SecretBytes<32>) -> SecretBytes<32> {
    SecretBytes::from_array(*k.expose_secret())
}

/// Seals `plaintext` for one cell under `key`.
pub fn seal_value(key: &SecretBytes<32>, rng: &mut dyn CryptoRng, table: &str, column: &str, row_key: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
    let mut out = vec![0u8; plaintext.len() + OVERHEAD];
    RandomNonceAead::new(copy(key))
        .seal(rng, &aad(table, column, row_key), plaintext, &mut out)
        .map_err(|_| StoreError::Corrupt("seal"))?;
    Ok(out)
}

/// Opens a sealed cell. A value moved to another row, column or table fails.
pub fn open_value(key: &SecretBytes<32>, table: &str, column: &str, row_key: &[u8], sealed: &[u8]) -> Result<SecretVec> {
    let n = sealed.len().checked_sub(OVERHEAD).ok_or(StoreError::Corrupt("sealed value too short"))?;
    let mut out = vec![0u8; n];
    RandomNonceAead::new(copy(key))
        .open(&aad(table, column, row_key), sealed, &mut out)
        .map_err(|_| StoreError::Corrupt("sealed value"))?;
    Ok(SecretVec::from_vec(out))
}

/// The column key of one installation (`derive_key(STORE_COLUMN_KEY, DMK)`).
pub struct ColumnSealer {
    key: SecretBytes<32>,
}

impl ColumnSealer {
    pub(crate) fn new(key: SecretBytes<32>) -> Self {
        Self { key }
    }

    pub fn seal(&self, rng: &mut dyn CryptoRng, table: &str, column: &str, row_key: &[u8], plaintext: &[u8]) -> Result<Vec<u8>> {
        seal_value(&self.key, rng, table, column, row_key, plaintext)
    }

    pub fn open(&self, table: &str, column: &str, row_key: &[u8], sealed: &[u8]) -> Result<SecretVec> {
        open_value(&self.key, table, column, row_key, sealed)
    }

    /// Opens a sealed value of exactly `N` bytes.
    pub fn open_array<const N: usize>(&self, table: &str, column: &str, row_key: &[u8], sealed: &[u8]) -> Result<SecretBytes<N>> {
        let v = self.open(table, column, row_key, sealed)?;
        SecretBytes::from_slice(v.expose_secret()).ok_or(StoreError::Corrupt("sealed value length"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::test_rng::TestRng;

    #[test]
    fn aad_binds_the_cell() {
        let mut rng = TestRng::seeded(5);
        let s = ColumnSealer::new(SecretBytes::random(&mut rng));
        let v = s.seal(&mut rng, "own_spk", "seed_sealed", &1u32.to_be_bytes(), b"secret!").unwrap();
        assert_eq!(s.open("own_spk", "seed_sealed", &1u32.to_be_bytes(), &v).unwrap().expose_secret(), b"secret!");
        assert!(s.open("own_spk", "seed_sealed", &2u32.to_be_bytes(), &v).is_err()); // other row
        assert!(s.open("own_spk", "other", &1u32.to_be_bytes(), &v).is_err()); // other column
        assert!(s.open("invite", "seed_sealed", &1u32.to_be_bytes(), &v).is_err()); // other table
        // "ab" ‖ "c" must not equal "a" ‖ "bc": lengths are in the AAD
        let v = s.seal(&mut rng, "ab", "c", b"", b"x").unwrap();
        assert!(s.open("a", "bc", b"", &v).is_err());
        assert!(s.open("a", "b", b"", &v[..10]).is_err());
        let other = ColumnSealer::new(SecretBytes::random(&mut rng));
        let v = s.seal(&mut rng, "t", "c", b"k", b"x").unwrap();
        assert!(other.open("t", "c", b"k", &v).is_err());
    }
}
