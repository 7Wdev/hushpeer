//! `KeyVault` and the software vaults (M1a spec §2.2).

use hp_crypto::{argon2id, Argon2Profile, RandomNonceAead, SecretBytes, SecretVec};
use hp_wire::consts::{VAULT_BLOB_LEN, VAULT_SALT_LEN};
use hp_wire::{VaultBlob, VaultKind, VaultSlot};
use rand_core::CryptoRng;
use unicode_normalization::UnicodeNormalization;
use zeroize::Zeroize;

/// Why the vault asks for authentication.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AuthPurpose {
    CreateVault,
    UnlockDevice,
    UnlockAccount,
}

/// Vault errors. None carries key material.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VaultError {
    /// Wrong passphrase, or authentication refused.
    AuthFailed,
    /// The user cancelled.
    Cancelled,
    /// The blob is malformed or belongs to another vault or slot.
    Corrupt,
    /// The vault cannot be used (for example a passphrase outside 8..=1024 bytes).
    Unavailable,
}

impl core::fmt::Display for VaultError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{self:?}")
    }
}
impl std::error::Error for VaultError {}

/// Asks the user to authenticate. Software vaults ask for a passphrase; hardware vaults will
/// confirm biometrics or a PIN instead.
pub trait UserAuth {
    fn passphrase(&mut self, purpose: AuthPurpose) -> Result<SecretVec, VaultError>;
}

/// Wraps and unwraps the two random 32-byte keys of the key hierarchy (M1a spec §2.1): the
/// device master key (slot `Device`) and the account unlock key (slot `Account`, which requires
/// authentication on every use).
pub trait KeyVault {
    fn kind(&self) -> VaultKind;
    /// Wraps `key` for `slot`. The blob is opaque and at most `VAULT_BLOB_MAX` bytes.
    fn wrap(&mut self, slot: VaultSlot, key: &SecretBytes<32>, auth: &mut dyn UserAuth, rng: &mut dyn CryptoRng) -> Result<Vec<u8>, VaultError>;
    fn unwrap(&mut self, slot: VaultSlot, blob: &[u8], auth: &mut dyn UserAuth) -> Result<SecretBytes<32>, VaultError>;
}

/// `UserAuth` that never answers: for vaults that do not ask.
pub struct NoAuth;
impl UserAuth for NoAuth {
    fn passphrase(&mut self, _purpose: AuthPurpose) -> Result<SecretVec, VaultError> {
        Err(VaultError::Cancelled)
    }
}

/// `UserAuth` that answers every request with the same passphrase (tests, headless tools).
pub struct FixedAuth {
    passphrase: SecretVec,
    /// How many times the vault asked.
    pub asked: u32,
}
impl FixedAuth {
    pub fn new(passphrase: &str) -> Self {
        Self { passphrase: SecretVec::from_vec(passphrase.as_bytes().to_vec()), asked: 0 }
    }
}
impl UserAuth for FixedAuth {
    fn passphrase(&mut self, _purpose: AuthPurpose) -> Result<SecretVec, VaultError> {
        self.asked += 1;
        Ok(SecretVec::from_vec(self.passphrase.expose_secret().to_vec()))
    }
}

fn seal(kek: SecretBytes<32>, kind: VaultKind, slot: VaultSlot, salt: [u8; VAULT_SALT_LEN], key: &SecretBytes<32>, rng: &mut dyn CryptoRng) -> Result<Vec<u8>, VaultError> {
    let mut out = [0u8; 24 + 32 + 16];
    RandomNonceAead::new(kek)
        .seal(rng, &VaultBlob::aad(kind, slot), key.expose_secret(), &mut out)
        .map_err(|_| VaultError::Unavailable)?;
    let mut nonce = [0u8; 24];
    nonce.copy_from_slice(&out[..24]);
    let mut sealed = [0u8; 48];
    sealed.copy_from_slice(&out[24..]);
    Ok(VaultBlob { kind, slot, salt, nonce, sealed }.encode())
}

fn parse(blob: &[u8], kind: VaultKind, slot: VaultSlot) -> Result<VaultBlob, VaultError> {
    if blob.len() != VAULT_BLOB_LEN {
        return Err(VaultError::Corrupt);
    }
    let b = VaultBlob::decode(blob).map_err(|_| VaultError::Corrupt)?;
    if b.kind != kind || b.slot != slot {
        return Err(VaultError::Corrupt);
    }
    Ok(b)
}

fn open(kek: SecretBytes<32>, b: &VaultBlob, wrong: VaultError) -> Result<SecretBytes<32>, VaultError> {
    let mut sealed = [0u8; 24 + 48];
    sealed[..24].copy_from_slice(&b.nonce);
    sealed[24..].copy_from_slice(&b.sealed);
    let mut out = [0u8; 32];
    let r = RandomNonceAead::new(kek).open(&VaultBlob::aad(b.kind, b.slot), &sealed, &mut out);
    if r.is_err() {
        out.zeroize();
        return Err(wrong);
    }
    Ok(SecretBytes::from_array(out))
}

/// Keeps one random key-encryption key per slot in memory (tests). Share one instance between
/// simulated restarts to model a device keystore.
pub struct InMemoryVault {
    device: SecretBytes<32>,
    account: SecretBytes<32>,
}

impl InMemoryVault {
    pub fn new(rng: &mut dyn CryptoRng) -> Self {
        Self { device: SecretBytes::random(rng), account: SecretBytes::random(rng) }
    }
    fn kek(&self, slot: VaultSlot) -> SecretBytes<32> {
        let k = match slot {
            VaultSlot::Device => &self.device,
            VaultSlot::Account => &self.account,
        };
        SecretBytes::from_array(*k.expose_secret())
    }
}

impl KeyVault for InMemoryVault {
    fn kind(&self) -> VaultKind {
        VaultKind::InMemory
    }
    fn wrap(&mut self, slot: VaultSlot, key: &SecretBytes<32>, _auth: &mut dyn UserAuth, rng: &mut dyn CryptoRng) -> Result<Vec<u8>, VaultError> {
        seal(self.kek(slot), VaultKind::InMemory, slot, [0; VAULT_SALT_LEN], key, rng)
    }
    fn unwrap(&mut self, slot: VaultSlot, blob: &[u8], _auth: &mut dyn UserAuth) -> Result<SecretBytes<32>, VaultError> {
        let b = parse(blob, VaultKind::InMemory, slot)?;
        if b.salt != [0; VAULT_SALT_LEN] {
            return Err(VaultError::Corrupt);
        }
        open(self.kek(slot), &b, VaultError::Corrupt)
    }
}

/// Argon2id of a mandatory passphrase (HLD §5.2 Linux fallback; M1a spec §2.2). Stateless: the
/// passphrase is asked for on every unwrap, so the `Account` slot needs it on every use.
#[derive(Default)]
pub struct PassphraseVault;

/// Passphrase bounds after NFKC, bytes.
pub const PASSPHRASE_MIN: usize = 8;
pub const PASSPHRASE_MAX: usize = 1024;

fn kek_from(auth: &mut dyn UserAuth, purpose: AuthPurpose, salt: &[u8; VAULT_SALT_LEN]) -> Result<SecretBytes<32>, VaultError> {
    let p = auth.passphrase(purpose)?;
    let s = core::str::from_utf8(p.expose_secret()).map_err(|_| VaultError::Unavailable)?;
    let mut n: String = s.nfkc().collect();
    if n.len() < PASSPHRASE_MIN || n.len() > PASSPHRASE_MAX {
        n.zeroize();
        return Err(VaultError::Unavailable);
    }
    let k = argon2id(Argon2Profile::Password, n.as_bytes(), salt).map_err(|_| VaultError::Unavailable);
    n.zeroize();
    k
}

impl KeyVault for PassphraseVault {
    fn kind(&self) -> VaultKind {
        VaultKind::Passphrase
    }
    fn wrap(&mut self, slot: VaultSlot, key: &SecretBytes<32>, auth: &mut dyn UserAuth, rng: &mut dyn CryptoRng) -> Result<Vec<u8>, VaultError> {
        let mut salt = [0u8; VAULT_SALT_LEN];
        rng.fill_bytes(&mut salt);
        let kek = kek_from(auth, AuthPurpose::CreateVault, &salt)?;
        seal(kek, VaultKind::Passphrase, slot, salt, key, rng)
    }
    fn unwrap(&mut self, slot: VaultSlot, blob: &[u8], auth: &mut dyn UserAuth) -> Result<SecretBytes<32>, VaultError> {
        let b = parse(blob, VaultKind::Passphrase, slot)?;
        let purpose = match slot {
            VaultSlot::Device => AuthPurpose::UnlockDevice,
            VaultSlot::Account => AuthPurpose::UnlockAccount,
        };
        let kek = kek_from(auth, purpose, &b.salt)?;
        open(kek, &b, VaultError::AuthFailed)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::test_rng::TestRng;

    #[test]
    fn in_memory_round_trip_and_slot_binding() {
        let mut rng = TestRng::seeded(1);
        let mut v = InMemoryVault::new(&mut rng);
        let key = SecretBytes::<32>::random(&mut rng);
        let blob = v.wrap(VaultSlot::Device, &key, &mut NoAuth, &mut rng).unwrap();
        assert_eq!(blob.len(), VAULT_BLOB_LEN);
        assert_eq!(v.unwrap(VaultSlot::Device, &blob, &mut NoAuth).unwrap().expose_secret(), key.expose_secret());
        assert_eq!(v.unwrap(VaultSlot::Account, &blob, &mut NoAuth).unwrap_err(), VaultError::Corrupt);
        let mut other = InMemoryVault::new(&mut rng);
        assert_eq!(other.unwrap(VaultSlot::Device, &blob, &mut NoAuth).unwrap_err(), VaultError::Corrupt);
        let mut bad = blob.clone();
        bad[60] ^= 1;
        assert_eq!(v.unwrap(VaultSlot::Device, &bad, &mut NoAuth).unwrap_err(), VaultError::Corrupt);
    }

    #[test]
    fn passphrase_vault() {
        let mut rng = TestRng::seeded(2);
        let mut v = PassphraseVault;
        let key = SecretBytes::<32>::random(&mut rng);
        let mut auth = FixedAuth::new("correct horse battery");
        let blob = v.wrap(VaultSlot::Account, &key, &mut auth, &mut rng).unwrap();
        assert_eq!(blob.len(), VAULT_BLOB_LEN);
        let back = v.unwrap(VaultSlot::Account, &blob, &mut auth).unwrap();
        assert_eq!(back.expose_secret(), key.expose_secret());
        // asked once for the wrap and once per unwrap: every use of the Account slot asks
        assert_eq!(auth.asked, 2);
        let _ = v.unwrap(VaultSlot::Account, &blob, &mut auth).unwrap();
        assert_eq!(auth.asked, 3);
        assert_eq!(v.unwrap(VaultSlot::Account, &blob, &mut FixedAuth::new("wrong horse battery")).unwrap_err(), VaultError::AuthFailed);
        assert_eq!(v.unwrap(VaultSlot::Account, &blob, &mut NoAuth).unwrap_err(), VaultError::Cancelled);
        assert_eq!(v.unwrap(VaultSlot::Device, &blob, &mut auth).unwrap_err(), VaultError::Corrupt);
        assert_eq!(v.wrap(VaultSlot::Device, &key, &mut FixedAuth::new("short"), &mut rng).unwrap_err(), VaultError::Unavailable);
        // NFKC: a full-width passphrase equals its ASCII form
        let blob = v.wrap(VaultSlot::Device, &key, &mut FixedAuth::new("ｐａｓｓｗｏｒｄ１"), &mut rng).unwrap();
        assert!(v.unwrap(VaultSlot::Device, &blob, &mut FixedAuth::new("password1")).is_ok());
    }
}
