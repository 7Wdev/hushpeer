//! The node identity pair (M3 spec §2.3, V1): an Ed25519 key, used as the TLS raw public key, and
//! an X25519 key (HLink, M6), generated and rotated together. Never linked to the account.

use std::sync::Arc;

use hp_crypto::{derive_key, hash, labels, SecretBytes, X25519Secret};
use rand_core::CryptoRng;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer};
use rustls::sign::CertifiedKey;
use zeroize::Zeroizing;

/// RFC 8410 PKCS#8 v1 prefix of an Ed25519 private key (the 32-byte seed follows).
const PKCS8_ED25519: [u8; 16] = [0x30, 0x2e, 0x02, 0x01, 0x00, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x04, 0x22, 0x04, 0x20];
/// SubjectPublicKeyInfo prefix of an Ed25519 public key (the 32-byte key follows).
pub const SPKI_ED25519: [u8; 12] = [0x30, 0x2a, 0x30, 0x05, 0x06, 0x03, 0x2b, 0x65, 0x70, 0x03, 0x21, 0x00];

/// The 32-byte Ed25519 public key of a node (`NodeId`).
pub type NodeId = [u8; 32];

/// `hex(BLAKE3(ed_pk)[0..8])`: the mDNS instance name (M3 spec §3.1).
pub fn instance_name(ed_pk: &NodeId) -> String {
    hash(ed_pk)[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// The Ed25519 public key from a raw-public-key "certificate" (an SPKI), if it is one.
pub fn node_id_from_spki(spki: &[u8]) -> Option<NodeId> {
    if spki.len() != 44 || spki[..12] != SPKI_ED25519 {
        return None;
    }
    let mut k = [0u8; 32];
    k.copy_from_slice(&spki[12..]);
    Some(k)
}

/// The node id of [`NodeIdentity::from_seed`].
pub fn node_id_of(seed: &SecretBytes<32>) -> Result<NodeId, IdentityError> {
    ed_of(&crate::tls::provider(), seed).map(|(pk, _)| pk)
}

/// The Ed25519 key of an RFC 8032 secret key: the node id, and the key for TLS.
fn ed_of(provider: &rustls::crypto::CryptoProvider, seed: &SecretBytes<32>) -> Result<(NodeId, Arc<CertifiedKey>), IdentityError> {
    let mut der = Zeroizing::new(Vec::with_capacity(48));
    der.extend_from_slice(&PKCS8_ED25519);
    der.extend_from_slice(seed.expose_secret());
    let key = provider
        .key_provider
        .load_private_key(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(der.to_vec())))
        .map_err(|_| IdentityError)?;
    let spki = key.public_key().ok_or(IdentityError)?.to_vec();
    let ed_pk = node_id_from_spki(&spki).ok_or(IdentityError)?;
    Ok((ed_pk, Arc::new(CertifiedKey::new(vec![CertificateDer::from(spki)], key))))
}

/// One generation of the node identity. Secret; not `Clone`, not `Debug` beyond the name.
pub struct NodeIdentity {
    pub generation: u32,
    pub created_ms: u64,
    ed_pk: NodeId,
    certified: Arc<CertifiedKey>,
    x: X25519Secret,
}

impl core::fmt::Debug for NodeIdentity {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "NodeIdentity(generation {}, {})", self.generation, self.instance())
    }
}

#[derive(Debug)]
pub struct IdentityError;

impl NodeIdentity {
    /// A fresh pair from independent randomness.
    pub fn generate(generation: u32, created_ms: u64, provider: &rustls::crypto::CryptoProvider, rng: &mut dyn CryptoRng) -> Result<Self, IdentityError> {
        let r_ed = SecretBytes::<32>::random(rng);
        Self::from_seed(generation, created_ms, provider, &derive_key::<32>(&labels::LINK_NODE_ED, r_ed.expose_secret()), rng)
    }

    /// The Ed25519 key is `seed` (an RFC 8032 secret key), the same every time, the X25519 key
    /// fresh. A device that restarted during a device link's history copy is found again by the
    /// new device, which it told the node id (M5a §2.7).
    pub fn from_seed(generation: u32, created_ms: u64, provider: &rustls::crypto::CryptoProvider, seed: &SecretBytes<32>, rng: &mut dyn CryptoRng) -> Result<Self, IdentityError> {
        let (ed_pk, certified) = ed_of(provider, seed)?;
        let seed_x = derive_key::<32>(&labels::LINK_NODE_X, SecretBytes::<32>::random(rng).expose_secret());
        Ok(Self { generation, created_ms, ed_pk, certified, x: X25519Secret::from_seed(seed_x) })
    }

    pub fn node_id(&self) -> &NodeId {
        &self.ed_pk
    }

    pub fn instance(&self) -> String {
        instance_name(&self.ed_pk)
    }

    pub fn certified(&self) -> Arc<CertifiedKey> {
        self.certified.clone()
    }

    /// The X25519 half (HLink, M6).
    pub fn x25519_public(&self) -> [u8; 32] {
        self.x.public()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The Python reference's values (`reference/vectors/m5a-devlink.kat`, "resume-node seed" and
    /// "node_again" of the first scenario): the seed is the Ed25519 secret key itself.
    #[test]
    fn the_node_of_a_seed_is_the_references() {
        let hex = |s: &str| -> [u8; 32] { core::array::from_fn(|i| u8::from_str_radix(&s[2 * i..2 * i + 2], 16).unwrap()) };
        let seed = SecretBytes::from_slice(&hex("f9dd07d19828add459cc86d6df8528b4c8d95cb8d8feb7eb8eca714a97fee46f")).unwrap();
        let node = hex("8a87f311f5b0ba25fb2300ab87973d796bb34df42f5a8a502d926a3f9c491be7");
        assert_eq!(node_id_of(&seed).unwrap(), node);
        let id = NodeIdentity::from_seed(0, 0, &crate::tls::provider(), &seed, &mut hp_crypto::test_rng::TestRng::seeded(1)).unwrap();
        assert_eq!(*id.node_id(), node);
    }
}
