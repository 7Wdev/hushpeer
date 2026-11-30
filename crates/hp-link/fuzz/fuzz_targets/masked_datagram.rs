#![no_main]
//! M3 spec §10.8: `unmask` with fixed keys on arbitrary datagrams, and mask/unmask round trips.
use hp_crypto::SecretBytes;
use hp_link::envelope::{mask, public_key, unmask, CHECK, MIN_PACKET};
use hp_wire::consts::{QUIC_DATAGRAM_LEN, QUIC_MTU};

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let keys = [public_key(), SecretBytes::from_array([0x5a; 32])];
    for k in &keys {
        // arbitrary bytes as a received datagram
        if let Some(l) = unmask(k, data) {
            assert!((MIN_PACKET..=QUIC_MTU).contains(&l));
            let mut out = [0u8; QUIC_DATAGRAM_LEN];
            mask(k, &data[2..2 + l], &mut out).unwrap();
            let checked = 2 + l + CHECK.min(QUIC_MTU - l);
            assert_eq!(&out[..checked], &data[..checked]);
        }
        // arbitrary bytes as an outgoing packet: the round trip holds for every legal length
        let mut out = [0u8; QUIC_DATAGRAM_LEN];
        match mask(k, data, &mut out) {
            Ok(()) => assert_eq!(unmask(k, &out), Some(data.len())),
            Err(_) => assert!(!(MIN_PACKET..=QUIC_MTU).contains(&data.len())),
        }
    }
});
