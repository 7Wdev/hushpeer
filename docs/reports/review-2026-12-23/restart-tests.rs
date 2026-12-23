// Review of claude/m5a-stay-restart 5954683. Each fails there.

// 1) crates/hp-node/src/engine.rs, inside `mod given_tests`:

    /// Review D: the change that could not be written is undone by itself (its ack came), and the
    /// disk works again: the links must be served again.
    #[test]
    fn rev_d_links_are_served_again_after_a_failed_relay_commit() {
        let o = linked("rev-d", 93);
        let Own { dirs, vault_e, mut store_e, dev_e, .. } = o;
        let mut rng = TestRng::seeded(9);
        hp_session::store::commit_rows(&mut store_e, &mut { dev_e }, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop(store_e);
        let now = T0 + HOUR;
        let (mut eng, rt) = start(&dirs[0], Box::new(vault_e), now);
        eng.store_and_flush(now);
        eng.live.as_mut().unwrap().store.relay().fail_writes_for_test(true).unwrap();
        // a foreign bundle arrives and cannot be written
        let secret = [3u8; 16];
        let mut b = Bundle::new(
            BundleKind::Msg,
            BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: (now / 60_000) as u32 + 24 * 60, postage_nonce: [0; 8], tags: [[1; 8], [2; 8], [3; 8], [4; 8], hp_route::commit_of(&secret)], payload: Payload::Sealed(Box::new([5; 408])) },
        )
        .unwrap();
        b.set_postage_nonce(hp_crypto::postage_mint(b.bundle_id(), POSTAGE_BITS_MSG).unwrap());
        let live = eng.live.as_mut().unwrap();
        let outs = live.router.step(RIn::OracleBundle { bundle: b }, now, &mut rng);
        live.handle_router(outs, now, &mut rng);
        eng.store_and_flush(now);
        assert!(eng.live.as_ref().unwrap().relay_behind);
        // its ack
        let live = eng.live.as_mut().unwrap();
        let outs = live.router.step(RIn::OracleAck { ack_secret: secret }, now, &mut rng);
        live.handle_router(outs, now, &mut rng);
        // the disk works again
        live.store.relay().fail_writes_for_test(false).unwrap();
        eng.commit_and_release();
        // a new link, an hour of ticks
        eng.live.as_mut().unwrap().router.step(RIn::LinkUp { link: 7, frame: FrameSize::M, link_secret: [7; 32], uplink: false, metered: false }, now, &mut rng);
        let mut n = 0;
        for k in 0..3_600u64 {
            let at = now + k * 1_000;
            let live = eng.live.as_mut().unwrap();
            let outs = live.router.step(RIn::Tick, at, &mut rng);
            live.handle_router(outs, at, &mut rng);
            live.pull_links(&[7].into(), at, &mut rng);
            n += live.frames.len();
            eng.store_and_flush(at);
        }
        let behind = eng.live.as_ref().unwrap().relay_behind;
        drop((eng, rt));
        for d in dirs {
            let _ = std::fs::remove_dir_all(d);
        }
        assert!(n > 0 && !behind, "{n} frames in an hour, relay_behind {behind}");
    }

    /// Review E: an own bundle's ack ends its row in `relay.db` before its outbox row is gone, so a
    /// stop then brings its author back as new. `failed`: the main commit with the ack failed (its
    /// `purged` is forgotten) and the next tick writes; else a tick in the same batch as the ack.
    fn rev_acked_then_stopped(failed: bool) -> (Option<OwnRow>, u8, Option<(u8, Option<u64>)>) {
        let o = linked(if failed { "rev-e1" } else { "rev-e2" }, 94);
        let Own { dirs, vault_e, mut store_e, dev_e, .. } = o;
        let mut rng = TestRng::seeded(9);
        let secret = [6u8; 16];
        let mut b = Bundle::new(
            BundleKind::Msg,
            BundleFields { priority: 2, hops_left: 32, copies: 8, expiry: (T0 / 60_000) as u32 + 3 * 24 * 60, postage_nonce: [0; 8], tags: [[1; 8], [1; 8], [1; 8], [1; 8], hp_route::commit_of(&secret)], payload: Payload::Sealed(Box::new([1; 408])) },
        )
        .unwrap();
        b.set_postage_nonce(hp_crypto::postage_mint(b.bundle_id(), POSTAGE_BITS_MSG).unwrap());
        let id = *b.bundle_id();
        store_e
            .transaction(|tx, _| {
                Ok(tx.execute(
                    "INSERT INTO outbox (envelope, to_account, created_ms, bundle, bundle_id, expiry_ms) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                    params![&[1u8; 408][..], &B[..], T0 as i64, b.encode().to_vec(), &id[..], i64::from(b.expiry()) * 60_000],
                )?)
            })
            .unwrap();
        hp_session::store::commit_rows(&mut store_e, &mut { dev_e }, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop(store_e);
        let now = T0 + HOUR;
        let (mut eng, rt) = start(&dirs[0], Box::new(vault_e), now);
        assert!(meet(&mut eng, now, 40) >= 1);
        let before = kept(&mut eng, &id).unwrap().copies;
        let at = now + 41_000;
        let live = eng.live.as_mut().unwrap();
        let outs = live.router.step(RIn::OracleAck { ack_secret: secret }, at, &mut rng);
        live.handle_router(outs, at, &mut rng);
        assert_eq!(live.purged, vec![id]);
        if failed {
            let sql = |e: &Engine, s: &str| e.live.as_ref().unwrap().store.conn().execute_batch(s).unwrap();
            sql(&eng, "CREATE TEMP TRIGGER rev BEFORE DELETE ON main.outbox BEGIN SELECT RAISE(ABORT, 'full'); END;");
            eng.commit_and_release();
            sql(&eng, "DROP TRIGGER rev;");
            eng.commit_and_release();
        }
        eng.tick(at);
        if failed {
            eng.commit_and_release();
        }
        let own_row = kept(&mut eng, &id);
        // the engine stops here
        let Engine { plat, .. } = eng;
        drop(rt);
        let (eng, rt) = start(&dirs[0], plat.vault, at + 1_000);
        let after = eng.live.as_ref().unwrap().router.stores().held.get(&id).map(|h| (h.copies, h.given_ms));
        drop((eng, rt));
        for d in dirs {
            let _ = std::fs::remove_dir_all(d);
        }
        (own_row, before, after)
    }

    #[test]
    fn rev_e1_an_ack_whose_main_commit_failed() {
        let (row, before, after) = rev_acked_then_stopped(true);
        assert!(after.is_none_or(|a| a.0 == before), "relay row {row:?}, copies before {before}, after the start {after:?}");
    }

    #[test]
    fn rev_e2_an_ack_and_a_tick_in_one_batch() {
        let (row, before, after) = rev_acked_then_stopped(false);
        assert!(after.is_none_or(|a| a.0 == before), "relay row {row:?}, copies before {before}, after the start {after:?}");
    }

    /// Review F: one storage error of `relay.db` is told once, not at every tick.
    #[test]
    fn rev_f_a_failing_relay_store_is_told_once() {
        let o = linked("rev-f", 95);
        let Own { dirs, vault_e, mut store_e, dev_e, .. } = o;
        let mut rng = TestRng::seeded(9);
        let ids = queue(&mut store_e, &[3]);
        hp_session::store::commit_rows(&mut store_e, &mut { dev_e }, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop(store_e);
        let now = T0 + HOUR;
        let (mut eng, rt) = start(&dirs[0], Box::new(vault_e), now);
        let (ev, mut got) = mpsc::unbounded_channel();
        eng.ev = ev;
        eng.live.as_mut().unwrap().store.relay().fail_writes_for_test(true).unwrap();
        meet(&mut eng, now, 40);
        for _ in 0..240 {
            eng.store_and_flush(now + 41_000);
        }
        let mut n = 0;
        while got.try_recv().is_ok() {
            n += 1;
        }
        let _ = ids;
        drop((eng, rt));
        for d in dirs {
            let _ = std::fs::remove_dir_all(d);
        }
        assert!(n <= 1, "{n} events in a minute of ticks");
    }

// 2) crates/hp-route/tests/stays.rs, at the end:

/// C: the clock was ahead at the hand-over and is right again at the start.
#[test]
fn rev_c_a_hand_over_in_the_future() {
    let x = long_x(8);
    let id = *x.bundle_id();
    let now = T0 + H;
    let mut r = node(params(), 1, now);
    let kept = OwnKept { given_ms: now + 20 * 24 * H, copies: 4, handed_on: false, place: OwnPlace::Held };
    r.step(Input::OwnAgain { bundle: x, ack_secret: None, kept: Some(kept) }, now, &mut TestRng::seeded(3));
    r.step(Input::Tick, now + 73 * H, &mut TestRng::seeded(3));
    assert!(!r.holds(&id), "a relay's copy ends 72 h after the start at the latest");
}
