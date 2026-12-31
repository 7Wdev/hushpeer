//! `AskClient`, `ClientReply` and `FetchPiece` (M4 §5, M5a §6.3) against the Python reference, which
//! was made from the text alone: every body it accepts is read and written again as it was, and every
//! one it refuses is refused. `FetchBundle` and `BundleReply` are there as a control.

use hp_wire::consts::{INVITE_BUNDLE_MAX, NET_VERSION};
use hp_wire::net::NetMsg;

const ASK: u32 = 0x0102_0304;
const TAG: [u8; 8] = [0x11, 0x12, 0x13, 0x14, 0x15, 0x16, 0x17, 0x18];
const FIRST: [u8; 8] = [0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27, 0x28];

fn bundle(n: usize) -> Vec<u8> {
    (0..n).map(|i| (i % 251) as u8).collect()
}

fn unhex(s: &str) -> Vec<u8> {
    if s == "-" {
        return Vec::new();
    }
    assert_eq!(s.len() % 2, 0);
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).expect("hex")).collect()
}

#[test]
fn the_references_bodies_are_read_as_it_reads_them() {
    let (mut accepted, mut refused) = (0, 0);
    for line in include_str!("vectors/net_ask_reference.txt").lines().filter(|l| !l.starts_with('#')) {
        let f: Vec<&str> = line.split(' ').collect();
        let [name, ty, result, body] = f[..] else { panic!("{line}") };
        let (ty, body) = (u8::from_str_radix(ty, 16).expect("a type"), unhex(body));
        let got = NetMsg::decode(ty, &body);
        if result == "accept" {
            let m = got.unwrap_or_else(|e| panic!("{name}: {e:?}")).expect("a known type");
            assert_eq!((m.msg_type(), m.encode().expect(name)), (ty, body), "{name}");
            accepted += 1;
        } else {
            assert!(got.is_err(), "{name}: accepted");
            refused += 1;
        }
    }
    assert_eq!((accepted, refused), (8, 37), "every case of the file");
}

/// The four sides of the text's limits that are too long for the file.
#[test]
fn the_longest_bundle_is_the_references() {
    // 7 200 in the reference's text; M5c made it longer, for the marks in a personal link's bundle
    assert_eq!(INVITE_BUNDLE_MAX, 8_224);
    for n in [7_200, 8_224, 8_225, 65_535] {
        let tail: Vec<u8> = [&[1][..], &(n as u16).to_be_bytes(), &bundle(n)].concat();
        let reply = [&[NET_VERSION][..], &ASK.to_be_bytes(), &TAG, &tail].concat();
        let answer = [&[NET_VERSION][..], &TAG, &tail].concat();
        assert_eq!(NetMsg::decode(0x14, &reply).is_ok(), n <= 8_224, "ClientReply {n}");
        assert_eq!(NetMsg::decode(0x07, &answer).is_ok(), n <= 8_224, "BundleReply {n}");
        if n <= 8_224 {
            assert_eq!(NetMsg::ClientReply { ask: ASK, tag: TAG, bundle: Some(bundle(n)) }.encode().unwrap(), reply);
            assert_eq!(NetMsg::BundleReply { invite_tag: TAG, bundle: Some(bundle(n)) }.encode().unwrap(), answer);
        } else {
            assert!(NetMsg::ClientReply { ask: ASK, tag: TAG, bundle: Some(bundle(n)) }.encode().is_err());
        }
    }
}

#[test]
fn what_is_written_is_what_the_reference_writes() {
    let line = |name: &str| include_str!("vectors/net_ask_reference.txt").lines().find(|l| l.split(' ').next() == Some(name)).map(|l| unhex(l.rsplit(' ').next().unwrap())).expect("a case");
    assert_eq!(NetMsg::AskClient { ask: ASK, tag: TAG }.encode().unwrap(), line("ask_client"));
    assert_eq!(NetMsg::FetchPiece { first: FIRST, tag: TAG }.encode().unwrap(), line("fetch_piece"));
    assert_eq!(NetMsg::ClientReply { ask: ASK, tag: TAG, bundle: None }.encode().unwrap(), line("client_reply_nothing"));
    assert_eq!(NetMsg::ClientReply { ask: ASK, tag: TAG, bundle: Some(bundle(300)) }.encode().unwrap(), line("client_reply_300"));
}
