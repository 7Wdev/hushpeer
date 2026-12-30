//! A single-use invite's sealed bundle on the DHT (HLD §5.3 item 3; M4 spec §6.2): BEP-44
//! mutable items under `invite_dht_key`, salts "0", "1", …, each value at most
//! `INVITE_DHT_PIECE` bytes of the sealed bundle, in order. The items carry no header: the joiner
//! concatenates the pieces up to the first missing salt, and the bundle's AEAD decides.

use hp_crypto::Ed25519SigningKey;
use n0_mainline::MutableItem;

use crate::dht::DhtApi;

/// The largest piece (HLD §5.3: items of at most 900 B).
pub const INVITE_DHT_PIECE: usize = 900;
/// The pieces of a single-use invite's bundle. Only those are here: a personal link's is longer, by its list
/// of marks, and never goes onto the DHT.
pub const INVITE_DHT_PIECES_MAX: usize = hp_wire::consts::INVITE_BUNDLE_SEALED_LEN.div_ceil(INVITE_DHT_PIECE);
/// The items' sequence number: a single-use bundle never changes.
const SEQ: i64 = 1;

/// BEP-44 signable bytes with a salt: `4:salt<len>:<salt>3:seqi<seq>e1:v<len>:<value>`.
fn signable(salt: &[u8], seq: i64, value: &[u8]) -> Vec<u8> {
    let mut v = format!("4:salt{}:", salt.len()).into_bytes();
    v.extend_from_slice(salt);
    v.extend_from_slice(format!("3:seqi{seq}e1:v{}:", value.len()).as_bytes());
    v.extend_from_slice(value);
    v
}

fn salt(i: usize) -> Vec<u8> {
    i.to_string().into_bytes()
}

/// The signed items of `sealed` (empty if it is too large).
pub fn items(key: &Ed25519SigningKey, sealed: &[u8]) -> Vec<MutableItem> {
    if sealed.is_empty() || sealed.len() > hp_wire::consts::INVITE_BUNDLE_SEALED_LEN {
        return Vec::new();
    }
    let pk = *key.public_key().as_bytes();
    sealed
        .chunks(INVITE_DHT_PIECE)
        .enumerate()
        .map(|(i, piece)| {
            let s = salt(i);
            let sig = key.sign(&signable(&s, SEQ, piece));
            MutableItem::new_signed_unchecked(pk, *sig.as_bytes(), piece, SEQ, Some(&s))
        })
        .collect()
}

/// Fetches the pieces under `key` (all salts at once) and joins them up to the first missing one.
pub async fn fetch<D: DhtApi>(dht: &D, key: [u8; 32]) -> Option<Vec<u8>> {
    let gets = (0..INVITE_DHT_PIECES_MAX).map(|i| dht.get_mutable_salted(key, salt(i)));
    let mut pieces = Vec::new();
    for g in join_all(gets).await {
        match g {
            Some(item) if item.value().len() <= INVITE_DHT_PIECE => pieces.push(item.value().to_vec()),
            _ => break,
        }
    }
    let b = pieces.concat();
    (!b.is_empty()).then_some(b)
}

/// Drives the futures together (the DHT gets run concurrently) and returns their outputs in order.
async fn join_all<F: std::future::Future>(fs: impl Iterator<Item = F>) -> Vec<F::Output> {
    let mut hs: Vec<_> = fs.map(|f| Some(Box::pin(f))).collect();
    let mut res: Vec<Option<F::Output>> = (0..hs.len()).map(|_| None).collect();
    std::future::poll_fn(|cx| {
        let mut pending = false;
        for (i, h) in hs.iter_mut().enumerate() {
            if let Some(f) = h {
                match f.as_mut().poll(cx) {
                    std::task::Poll::Ready(v) => {
                        res[i] = Some(v);
                        *h = None;
                    }
                    std::task::Poll::Pending => pending = true,
                }
            }
        }
        if pending { std::task::Poll::Pending } else { std::task::Poll::Ready(()) }
    })
    .await;
    res.into_iter().flatten().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hp_crypto::SecretBytes;

    #[test]
    fn items_are_valid_bep44_with_salts_in_order() {
        let key = Ed25519SigningKey::from_seed(&SecretBytes::from_array([7u8; 32]));
        let sealed: Vec<u8> = (0..4500u32).map(|i| i as u8).collect();
        let it = items(&key, &sealed);
        assert_eq!(it.len(), 5);
        for (i, item) in it.iter().enumerate() {
            assert_eq!(item.salt(), Some(i.to_string().as_bytes()));
            assert!(item.value().len() <= INVITE_DHT_PIECE);
            // the crate's own signer gives the same item: our signable bytes are BEP-44's
            let theirs = n0_mainline::MutableItem::new(&n0_mainline::SigningKey::from_bytes(&[7u8; 32]), item.value(), item.seq(), item.salt());
            assert_eq!(theirs.signature(), item.signature());
            assert_eq!(theirs.target(), item.target());
        }
        let joined: Vec<u8> = it.iter().flat_map(|i| i.value().to_vec()).collect();
        assert_eq!(joined, sealed);
        assert!(items(&key, &vec![0u8; hp_wire::consts::INVITE_BUNDLE_SEALED_LEN + 1]).is_empty());
    }

    /// M4c D7: a sealed suite-0x02 bundle (7 185 B) is 8 DHT items, and the joiner asks for 8.
    #[test]
    fn suite_2_bundle_is_8_items() {
        let key = Ed25519SigningKey::from_seed(&SecretBytes::from_array([7u8; 32]));
        let sealed = vec![0x5Au8; hp_wire::consts::INVITE_BUNDLE_SEALED_LEN];
        assert_eq!(sealed.len(), 7_185);
        assert_eq!(items(&key, &sealed).len(), 8);
        assert_eq!(INVITE_DHT_PIECES_MAX, 8);
    }
}
