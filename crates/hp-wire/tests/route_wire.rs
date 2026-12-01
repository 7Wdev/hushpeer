//! M2 route types (docs/spec/M2-route-sim.md §3.4, §6): golden vectors, round trips, rejections.

mod common;

use common::*;
use hp_wire::route::*;
use hp_wire::ErrorKind;

fn set(b: u8, n: usize, seed: u32) -> PositionSet {
    let mut x = seed.wrapping_mul(2_654_435_761) | 1;
    let v: Vec<u16> = (0..n)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x % (1u32 << b)) as u16
        })
        .collect();
    PositionSet::new(b, v).unwrap()
}

fn msgs() -> Vec<(&'static str, RouteMsg)> {
    let bloom = |n: u16, s: u8| Bloom { n, bits: (0..Bloom::bits_for(usize::from(n)) / 8).map(|i| (i as u8).wrapping_mul(s)).collect() };
    vec![
        ("route_hello", RouteMsg::Hello(Hello { period: 7_215_101, frame_m: false, uplink: true, metered: false, battery: 2, store_free_kib: 204_800 })),
        ("route_ack_offer", RouteMsg::AckOffer(bloom(40, 7))),
        ("route_ack_request", RouteMsg::AckRequest((0..5u8).map(pat::<8>).collect())),
        ("route_ack_reply", RouteMsg::AckReply((0..5u8).map(pat::<16>).collect())),
        ("route_interest", RouteMsg::Interest { period: 7_215_101, set: set(15, 381, 1) }),
        ("route_summary", RouteMsg::Summary(bloom(200, 3))),
        ("route_sketch_request", RouteMsg::SketchRequest),
        ("route_sketch_reply", RouteMsg::SketchReply(Box::new([(7_215_101, set(15, 900, 2)), (7_215_101, set(15, 500, 3)), (7_215_100, set(15, 0, 4)), (7_215_100, set(15, 14_000, 5))]))),
        ("route_reach", RouteMsg::Reach { period: 7_215_101, set: set(14, 2000, 6) }),
        ("route_ack_push", RouteMsg::AckPush((10..14u8).map(pat::<16>).collect())),
        ("route_gateway_ids", RouteMsg::GatewayIds((20..23u8).map(pat::<16>).collect())),
        ("route_refused", RouteMsg::Refused((30..34u8).map(pat::<16>).collect())),
    ]
}

#[test]
fn rice_parameter_rule() {
    // floor(log2(0.69 · 2^b / n)) for the sizes of ALGORITHMS §1
    assert_eq!(rice_parameter(381, 15), 5);
    assert_eq!(rice_parameter(1, 15), 14);
    assert_eq!(rice_parameter(96, 15), 7);
    assert_eq!(rice_parameter(5000, 15), 2);
    assert_eq!(rice_parameter(30_000, 15), 0);
    assert_eq!(rice_parameter(0, 15), 0);
}

#[test]
fn position_sets() {
    // ALGORITHMS §1: 381 positions → about 390 B Golomb-Rice
    let s = set(15, 381, 1);
    let e = s.encode();
    assert_eq!(e[0], 0x00, "Golomb-Rice form");
    assert!((380..=400).contains(&e.len()), "381 positions: {} B", e.len());
    assert_eq!(PositionSet::decode(&e).unwrap(), s);
    golden("route_position_set_gr", &e);
    // dense when Golomb-Rice is larger
    let d = set(13, 7000, 5);
    let de = d.encode();
    assert_eq!(de[0], 0x01, "dense form");
    assert_eq!(de.len(), 4 + 1024);
    assert_eq!(PositionSet::decode(&de).unwrap(), d);
    golden("route_position_set_dense", &de);
    // empty and full
    let empty = PositionSet::new(14, vec![]).unwrap();
    assert_eq!(PositionSet::decode(&empty.encode()).unwrap(), empty);
    let full = PositionSet::new(10, (0..1024).collect()).unwrap();
    assert_eq!(PositionSet::decode(&full.encode()).unwrap(), full);
    // folding
    let f = s.fold(14).unwrap();
    assert!(f.positions().iter().all(|&p| p < 1 << 14));
    assert!(s.fold(15).is_ok() && s.fold(16).is_err());
    // rejections
    let mut t = e.clone();
    t.push(0);
    assert!(PositionSet::decode(&t).is_err(), "trailing byte");
    assert!(PositionSet::decode(&e[..e.len() - 1]).is_err(), "truncated");
    let mut bad = e.clone();
    bad[0] = 2;
    assert!(PositionSet::decode(&bad).is_err(), "form");
    let mut bad = e.clone();
    bad[1] = 16;
    assert!(PositionSet::decode(&bad).is_err(), "size");
    let mut bad = e.clone();
    bad[4] ^= 1;
    assert!(PositionSet::decode(&bad).is_err(), "wrong r");
    let mut bad = de.clone();
    bad[3] ^= 1;
    assert!(PositionSet::decode(&bad).is_err(), "dense count");
    assert!(PositionSet::new(13, vec![1 << 13]).is_err());
    // non-canonical form (fuzzer finding, M2): a dense set of 10 positions in 2^10 bits, where the
    // rule chooses Golomb-Rice, is rejected; its canonical form decodes
    let mut dense = vec![0x01, 10, 0, 10];
    let mut bm = vec![0u8; 128];
    bm[15] = 0x7A;
    bm[111] = 0x80;
    bm[127] = 0xCC;
    dense.extend_from_slice(&bm);
    assert!(PositionSet::decode(&dense).is_err(), "non-canonical dense form");
    let canon = PositionSet::from_bitmap(10, &bm).unwrap();
    assert_eq!(canon.encode()[0], 0x00);
    assert_eq!(PositionSet::decode(&canon.encode()).unwrap(), canon);
}

#[test]
fn route_messages() {
    for (name, m) in msgs() {
        let data = m.encode().unwrap();
        golden(name, &data);
        assert_eq!(RouteMsg::decode(m.msg_type(), &data).unwrap(), m, "{name}");
        let mut t = data.clone();
        t.push(0);
        assert!(RouteMsg::decode(m.msg_type(), &t).is_err(), "{name}: trailing");
        if !data.is_empty() {
            assert!(RouteMsg::decode(m.msg_type(), &data[..data.len() - 1]).is_err(), "{name}: truncated");
        }
    }
    let Some((_, RouteMsg::Hello(h))) = msgs().into_iter().next() else { panic!() };
    assert_eq!(RouteMsg::Hello(h).encode().unwrap().len(), 16, "Hello is 16 B");
    assert_eq!(RouteMsg::decode(0x0D, &[]).unwrap_err().kind, ErrorKind::UnknownType);
    // M4 §7.1: Refused carries 1..=REFUSED_MAX ids; Hello carries ROUTE_VERSION 2
    assert!(RouteMsg::Refused(vec![]).encode().is_err());
    assert!(RouteMsg::Refused(vec![[0; 16]; 61]).encode().is_err());
    assert!(RouteMsg::Refused(vec![[0; 16]; 60]).encode().is_ok());
    let mut h1 = RouteMsg::Hello(Hello { period: 1, frame_m: true, uplink: false, metered: false, battery: 0, store_free_kib: 0 }).encode().unwrap();
    assert_eq!(h1[0], 2, "route version 2");
    h1[0] = 1;
    assert_eq!(RouteMsg::decode(0x01, &h1).unwrap_err().kind, ErrorKind::UnknownVersion, "a version-1 Hello is refused");
    assert!(RouteMsg::GatewayIds(vec![]).encode().is_err());
    assert!(RouteMsg::GatewayIds(vec![[0; 16]; 65]).encode().is_err());
    assert!(RouteMsg::AckPush(vec![[0; 16]; 65]).encode().is_err());
    // limits
    assert!(RouteMsg::AckRequest(vec![[0; 8]; 65]).encode().is_err());
    assert!(RouteMsg::AckOffer(Bloom { n: 401, bits: vec![0; Bloom::bits_for(401) / 8] }).encode().is_err());
    assert!(RouteMsg::Interest { period: 1, set: set(14, 10, 1) }.encode().is_err(), "interest is 2^15");
}

#[test]
fn parts_and_reassembly() {
    for (name, m) in msgs() {
        for cap in [491usize, 1003] {
            let parts = split(&m, 3, cap).unwrap();
            let mut r = Reassembly::default();
            // skip to seq 3
            for s in 0..3u16 {
                let p = split(&RouteMsg::SketchRequest, s, cap).unwrap();
                assert!(r.push(p[0].clone()).unwrap().is_some());
            }
            let mut got = None;
            for p in &parts {
                let body = p.encode().unwrap();
                assert!(body.len() <= cap, "{name}: part fits");
                let back = RoutePart::decode(&body).unwrap();
                assert_eq!(&back, p);
                got = r.push(back).unwrap();
            }
            assert_eq!(got.as_ref(), Some(&m), "{name} cap {cap}");
        }
    }
    // the dense 2^15 sketch reply is the largest (G3): 4 × (8 + 4 + 4 096) B = 16 432 B, 35 S frames
    let big = RouteMsg::SketchReply(Box::new([(1, set(15, 18_000, 1)), (1, set(15, 18_000, 2)), (1, set(15, 18_000, 3)), (1, set(15, 18_000, 4))]));
    assert_eq!(big.encode().unwrap().len(), 4 * (8 + 4 + 4096));
    assert_eq!(split(&big, 0, 491).unwrap().len(), 35);
    // G3: a sketch reply at any other size is rejected
    let small = RouteMsg::SketchReply(Box::new([(1, set(14, 10, 1)), (1, set(14, 10, 2)), (1, set(14, 10, 3)), (1, set(14, 10, 4))]));
    assert!(small.encode().is_err(), "2^14 sketch reply");
    golden("route_part_first", &split(&big, 0, 491).unwrap()[0].encode().unwrap());
    // out of order or wrong channel
    let ps = split(&big, 0, 491).unwrap();
    let mut r = Reassembly::default();
    assert!(r.push(ps[1].clone()).is_err(), "part 1 before part 0");
    let mut body = ps[0].encode().unwrap();
    body[0] = 2;
    assert!(RoutePart::decode(&body).is_err(), "other channel");
}
