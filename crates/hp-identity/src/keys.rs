//! Derivations from `root_seed` (HLD §5.1, §5.5; M1a spec §4) and random device keys.

use hp_crypto::labels::{ACCOUNT_AIK, ACCOUNT_AIK_SLH, ACCOUNT_BACKUP, RECOVERY_DHT, RECOVERY_TAG};
use hp_crypto::{derive_key, hash, AikPublicKey, AikSigningKey, Ed25519PublicKey, HybridSigningKey, SecretBytes, XWingSecretKey};
use hp_wire::consts::{ACCOUNT_ID_LEN, AIK_PUBLIC_KEY_LEN, DEVICE_ID_LEN, SUITE_V2};
use rand_core::CryptoRng;

/// `account_id = BLAKE3(0x02 ‖ AIK_ed_pub ‖ AIK_mldsa_pub ‖ AIK_slh_pub)` (HLD §5.1; M4c D5: the
/// SLH-DSA key is bound into the identity).
pub fn account_id_of(aik_pub: &[u8; AIK_PUBLIC_KEY_LEN]) -> [u8; ACCOUNT_ID_LEN] {
    let mut m = Vec::with_capacity(1 + AIK_PUBLIC_KEY_LEN);
    m.push(SUITE_V2);
    m.extend_from_slice(aik_pub);
    hash(&m)
}

/// The account identity key and its identifiers, derived from `root_seed`.
pub struct AccountKeys {
    pub aik: AikSigningKey,
    pub aik_pub: AikPublicKey,
    pub account_id: [u8; ACCOUNT_ID_LEN],
}

impl AccountKeys {
    /// AIK = `AikSigningKey::from_seeds(derive_key::<64>(ACCOUNT_AIK, root_seed),
    /// derive_key::<48>(ACCOUNT_AIK_SLH, root_seed))` (M1a §4; M4c S7 §9.5).
    pub fn derive(root_seed: &SecretBytes<32>) -> Self {
        let aik = AikSigningKey::from_seeds(
            derive_key::<64>(&ACCOUNT_AIK, root_seed.expose_secret()),
            derive_key::<48>(&ACCOUNT_AIK_SLH, root_seed.expose_secret()),
        );
        let aik_pub = aik.public_key();
        let account_id = account_id_of(aik_pub.as_bytes());
        Self { aik, aik_pub, account_id }
    }
}

/// `backup_key = derive_key::<32>(ACCOUNT_BACKUP, root_seed)`.
pub fn backup_key(root_seed: &SecretBytes<32>) -> SecretBytes<32> {
    derive_key(&ACCOUNT_BACKUP, root_seed.expose_secret())
}

/// Recovery tag: `derive_key::<32>(RECOVERY_TAG, root_seed)[0..8]`.
pub fn recovery_tag(root_seed: &SecretBytes<32>) -> [u8; 8] {
    let k: SecretBytes<32> = derive_key(&RECOVERY_TAG, root_seed.expose_secret());
    let mut t = [0u8; 8];
    t.copy_from_slice(&k.expose_secret()[..8]);
    t
}

/// Public half of the recovery DHT key (Ed25519 from seed `derive_key::<32>(RECOVERY_DHT, root_seed)`).
pub fn recovery_dht_public(root_seed: &SecretBytes<32>) -> Ed25519PublicKey {
    Ed25519PublicKey::from_seed(&derive_key::<32>(&RECOVERY_DHT, root_seed.expose_secret()))
}

/// This device's keys (random, never derived from the seed).
pub struct DeviceKeys {
    pub device_id: [u8; DEVICE_ID_LEN],
    /// The 64-byte DSK seed (`ed_seed ‖ ξ`), kept for storage.
    pub dsk_seed: SecretBytes<64>,
    pub dsk: HybridSigningKey,
    pub dik: XWingSecretKey,
}

impl DeviceKeys {
    /// Fresh keys; `device_id` is neither all zero nor one of `taken`.
    pub fn generate(rng: &mut dyn CryptoRng, taken: &[[u8; DEVICE_ID_LEN]]) -> Self {
        let mut device_id = [0u8; DEVICE_ID_LEN];
        loop {
            rng.fill_bytes(&mut device_id);
            if device_id != [0u8; DEVICE_ID_LEN] && !taken.contains(&device_id) {
                break;
            }
        }
        let dsk_seed = SecretBytes::<64>::random(rng);
        Self::from_parts(device_id, dsk_seed, SecretBytes::random(rng))
    }

    pub fn from_parts(device_id: [u8; DEVICE_ID_LEN], dsk_seed: SecretBytes<64>, dik_seed: SecretBytes<32>) -> Self {
        let dsk = HybridSigningKey::from_seed(SecretBytes::from_array(*dsk_seed.expose_secret()));
        Self { device_id, dsk_seed, dsk, dik: XWingSecretKey::from_seed(dik_seed) }
    }
}
