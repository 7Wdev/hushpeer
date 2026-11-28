#![no_main]
use hp_crypto::{SecretVec, Share};
libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    // [len][x y1..ylen]* : a share list
    let Some((&len, mut rest)) = data.split_first() else { return };
    let len = usize::from(len % 64);
    let mut shares = Vec::new();
    while rest.len() > len && shares.len() < 300 {
        let (x, r) = rest.split_first().unwrap();
        let (y, r2) = r.split_at(len.min(r.len()));
        shares.push(Share { x: *x, y: SecretVec::from_vec(y.to_vec()) });
        rest = r2;
    }
    let _ = hp_crypto::shamir::combine(&shares);
});
