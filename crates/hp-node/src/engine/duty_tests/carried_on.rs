//! M5a §5.4: what a mailbox can't tell to be its owner's goes on as well as into the bucket, over a
//! restart of the engine and with the owner's set of keys coming after it.

use super::*;
use hp_crypto::{postage_mint, tag, TagKind};
use hp_wire::{BundleFields, BundleKind, Payload};

const DAY: u64 = 86_400_000;

fn key(b: &[u8; 32]) -> SecretBytes<32> {
    SecretBytes::from_array(*b)
}

/// The rows of `relay.db`: of strangers' bundles, and of the owners'.
fn rows(m: &mut Eng) -> (usize, usize) {
    let relay = m.e.live.as_mut().unwrap().store.relay();
    (relay.carried().unwrap().len(), relay.items(BucketKind::Mailbox).unwrap().len())
}

/// The owner's ask with a new mailbox key is here and its set isn't: what comes under that set goes on
/// as a stranger's too. After a stop both copies are there; when the set comes, the owner's device
/// gets the bucket's, days after the other has ended.
#[test]
fn a_bundle_that_came_before_the_owners_set_is_in_the_bucket_and_goes_on_over_a_restart() {
    let (mut m, mut b) = served_owner("duty-carried", 171);
    let (dev, set) = (device_id(&b), rotated(&mut b));
    let e = T0 / DAY;
    let tags = [tag(&key(set.tag_key.expose_secret()), TagKind::Device(&dev), e), tag(&key(&[5; 32]), TagKind::Mailbox, e), [1; 8], [2; 8], [3; 8]];
    let sealed = hp_crypto::CoverKey::device(&key(set.tag_key.expose_secret()), &dev, e).cover(&tags, &[1; ENVELOPE_LEN]);
    let fields = BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: ((T0 + 20 * DAY) / 60_000) as u32, postage_nonce: [0; 8], tags, payload: Payload::Sealed(Box::new(sealed)) };
    let mut x = Bundle::new(BundleKind::Msg, fields).unwrap();
    x.set_postage_nonce(postage_mint(x.bundle_id(), POSTAGE_BITS_MSG).unwrap());
    let id = *x.bundle_id();
    let owner = b.id();
    let state = |m: &Eng| {
        let st = m.e.live.as_ref().unwrap().router.stores();
        (st.held.get(&id).map(|h| h.copies), st.mailbox_ids(&owner).contains(&id), st.is_unchecked(&owner, &id))
    };
    let live = m.e.live.as_mut().unwrap();
    live.router.step(RIn::OracleBundle { bundle: x }, T0, &mut TestRng::seeded(1));
    live.persist_relay(T0).unwrap();
    assert_eq!((state(&m), rows(&mut m)), ((Some(8), true, true), (1, 1)));
    m.e.live = None;
    m.e.open_existing().unwrap();
    assert_eq!((state(&m), rows(&mut m)), ((Some(8), true, true), (1, 1)), "after a restart");
    control(&mut m, &owner, ctype::ADDRESS_KEY_SET, set.encode().unwrap().to_vec(), dev, T0 + 1);
    assert_eq!(state(&m), (Some(8), true, false), "the bucket's copy is checked now");
    let live = m.e.live.as_mut().unwrap();
    live.router.step(RIn::Tick, T0 + 4 * DAY, &mut TestRng::seeded(1));
    live.persist_relay(T0 + 4 * DAY).unwrap();
    assert_eq!((state(&m), rows(&mut m)), ((None, true, false), (0, 1)), "a relay's for 72 h");
    assert!(meets(&mut m, id, &set.tag_key, dev, 901, T0 + 6 * DAY), "handed to the owner's device");
}
