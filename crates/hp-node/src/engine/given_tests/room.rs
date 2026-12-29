//! What waits for a link stays bounded (M4 §5), also what the router has for it: a peer that keeps
//! its link up and reads nothing never empties the link's queue.

use super::*;
use hp_route::filter::{positions, BitFilter};
use hp_wire::consts::LINK_FRAMES_WAIT_MAX;
use hp_wire::route::{split, Bloom, Hello, RouteMsg};
use hp_wire::Frame;

const LINK: u64 = 7;

#[test]
fn a_peer_that_reads_nothing_gets_no_more_than_its_queue_holds() {
    let o = linked("room", 97);
    let Own { dirs, vault_e, mut store_e, dev_e, .. } = o;
    let mut rng = TestRng::seeded(9);
    hp_session::store::commit_rows(&mut store_e, &mut { dev_e }, &[], T0, &mut rng, |_| Ok(())).unwrap();
    drop(store_e);
    let now = T0 + HOUR;
    let (mut eng, rt) = start(&dirs[0], Box::new(vault_e), now);
    // the manager runs on this thread, so nothing leaves its queue until the test lets it
    let one = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
    let mut c = hp_link::ManagerConfig::lan(Vec::new());
    c.bind = std::net::Ipv4Addr::LOCALHOST.into();
    c.discovery = false;
    let (m, _events) = one.block_on(async { hp_link::LinkManager::start(c, Box::new(TestRng::seeded(1)), 0).unwrap() });
    let t = [0x77; 8];
    let live = eng.live.as_mut().unwrap();
    for i in 0..200u8 {
        let mut b = Bundle::new(
            BundleKind::Msg,
            BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: (now / 60_000) as u32 + 24 * 60, postage_nonce: [0; 8], tags: [t, [i; 8], [2; 8], [3; 8], [i; 8]], payload: Payload::Sealed(Box::new([i; hp_wire::consts::BUNDLE_PAYLOAD_LEN])) },
        )
        .unwrap();
        b.set_postage_nonce(hp_crypto::postage_mint(b.bundle_id(), POSTAGE_BITS_MSG).unwrap());
        live.router.step(RIn::OracleBundle { bundle: b }, now, &mut rng);
    }
    live.router.step(RIn::LinkUp { link: LINK, frame: FrameSize::M, link_secret: [7; 32], uplink: false, metered: false }, now, &mut rng);
    let mut f = BitFilter::new(15);
    for p in positions(&t, now / HOUR) {
        f.set(p);
    }
    let hello = Hello { period: now / HOUR, frame_m: true, uplink: false, metered: false, battery: 3, store_free_kib: 1 << 20 };
    let msgs = [RouteMsg::Hello(hello), RouteMsg::Interest { period: now / HOUR, set: f.to_set() }, RouteMsg::Summary(Bloom { n: 0, bits: vec![0; 8] })];
    let mut seq = 0u16;
    let mut say = |r: &mut Router, msg: &RouteMsg, at: u64, rng: &mut TestRng| {
        for part in split(msg, seq, FrameSize::M.cap()).unwrap() {
            let plaintext = Frame::Control(part.encode().unwrap()).encode(FrameSize::M).unwrap();
            r.step(RIn::Frame { link: LINK, plaintext }, at, rng);
        }
        seq += 1;
    };
    for msg in &msgs {
        say(&mut live.router, msg, now, &mut rng);
    }
    let mut most = 0;
    for k in 0..4 * 600u64 {
        let at = now + k * 250;
        // it says again and again that it has nothing, so all of it goes to it again
        if k % 4 == 0 {
            say(&mut live.router, &msgs[2], at, &mut rng);
        }
        let outs = live.router.step(RIn::Tick, at, &mut rng);
        live.handle_router(outs, at, &mut rng);
        live.pull_links(&[LINK].into(), Some(&m), at, &mut rng);
        live.flush_frames(Some(&m), at);
        let paced = live.pace.get(&LINK).map_or(0, |p| p.queue.len());
        most = most.max(paced + m.waiting(LINK));
        if k % 480 == 0 {
            eprintln!("after {} s: {paced} wait for tokens, {} for the link", k / 4, m.waiting(LINK));
        }
    }
    drop((eng, rt, one));
    for d in dirs {
        let _ = std::fs::remove_dir_all(d);
    }
    assert!(most > 64, "control: {most}");
    // one pull of 64 frames may come on top
    assert!(most < LINK_FRAMES_WAIT_MAX + 64, "{most} frames wait");
}
