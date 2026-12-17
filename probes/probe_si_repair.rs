
#[cfg(test)]
mod standin_probe_6b {
    use super::own_fixture::{linked, B, T0};
    use super::own_sync;
    use crate::repair::Repair;
    use hp_identity::{account, syncstore};
    use hp_session::Event as SEv;
    use hp_store::sql::params;
    use hp_store::Store;
    use hp_wire::session::ctype;
    use hp_wire::sync::{sync_kind, SyncBody};

    const X: [u8; 32] = [0x58; 32];
    const DAY: u64 = 86_400_000;

    fn commit(store: &mut Store, r: &mut Repair) {
        let sent = r.take_sent();
        store.transaction(|tx, _| Ok(Repair::clear(tx, &sent)?)).unwrap();
        r.committed();
        r.lists_released(true);
    }

    fn syncs(own: &[u8; 32], evs: &[SEv]) -> usize {
        evs.iter().filter(|e| matches!(e, SEv::Control { account, device, ctype: ct, payload, .. } if *ct == ctype::SYNC && own_sync(own, account, *device, payload).is_some())).count()
    }

    fn clock_one(s: &Store) {
        s.conn().execute("INSERT INTO sync_clock (id, counter) VALUES (1, 1) ON CONFLICT (id) DO UPDATE SET counter = max(counter, 1)", []).unwrap();
    }

    /// s1: the clock runs a year fast for one step, then it is right again and the app restarts.
    /// The daily digest must still go within a day or two.
    #[test]
    fn si_s1_the_daily_digest_goes_on_after_a_fast_clock() {
        let mut o = linked("si-s1", 81);
        let own = o.e.account_id;
        clock_one(&o.store_e);
        let fast = T0 + 365 * DAY;
        let mut re = Repair::new(&o.store_e, T0);
        re.step(&mut o.store_e, &o.e, &mut o.dev_e, fast, &mut o.rng);
        commit(&mut o.store_e, &mut re);
        // the clock is right again, and the app starts again
        let mut re = Repair::new(&o.store_e, T0 + 60_000);
        let mut n = 0;
        for h in 0..24 * 10 {
            let t = T0 + 60_000 + h * 3_600_000;
            let s = re.step(&mut o.store_e, &o.e, &mut o.dev_e, t, &mut o.rng);
            commit(&mut o.store_e, &mut re);
            let got = o.deliver_n(&s.evs, t);
            n += syncs(&own, &got);
        }
        assert!(n >= 9, "{n} digests in ten days");
        o.cleanup();
    }

    /// s2: the same, but the app keeps running while the clock is corrected.
    #[test]
    fn si_s2_the_daily_digest_goes_on_after_a_fast_clock_without_a_restart() {
        let mut o = linked("si-s2", 82);
        let own = o.e.account_id;
        clock_one(&o.store_e);
        let mut re = Repair::new(&o.store_e, T0);
        re.step(&mut o.store_e, &o.e, &mut o.dev_e, T0 + 365 * DAY, &mut o.rng);
        commit(&mut o.store_e, &mut re);
        let mut n = 0;
        for h in 0..24 * 10 {
            let t = T0 + 60_000 + h * 3_600_000;
            let s = re.step(&mut o.store_e, &o.e, &mut o.dev_e, t, &mut o.rng);
            commit(&mut o.store_e, &mut re);
            let got = o.deliver_n(&s.evs, t);
            n += syncs(&own, &got);
        }
        assert!(n >= 9, "{n} digests in ten days");
        o.cleanup();
    }

    /// s3: a link comes up right after the clock was corrected: the digest still goes soon.
    #[test]
    fn si_s3_a_link_still_brings_a_digest_after_a_fast_clock() {
        let mut o = linked("si-s3", 83);
        let (own, nd) = (o.e.account_id, o.n.device.device_id);
        clock_one(&o.store_e);
        let mut re = Repair::new(&o.store_e, T0);
        re.step(&mut o.store_e, &o.e, &mut o.dev_e, T0 + 365 * DAY, &mut o.rng);
        commit(&mut o.store_e, &mut re);
        let t0 = T0 + 60_000;
        re.link_up(1, [0x4E; 32], t0);
        re.own_node(nd, [0x4E; 32], t0);
        let mut n = 0;
        for m in 0..180 {
            let t = t0 + m * 60_000;
            let s = re.step(&mut o.store_e, &o.e, &mut o.dev_e, t, &mut o.rng);
            commit(&mut o.store_e, &mut re);
            let got = o.deliver_n(&s.evs, t);
            n += syncs(&own, &got);
        }
        assert!(n >= 1, "no digest in three hours with a live link");
        o.cleanup();
    }

    /// s4: the app stops between `account::block`'s commit and the sync op's (`Command::Block`).
    /// At the next start the own other devices must still hear of the block.
    #[test]
    fn si_s4_a_stop_between_the_block_and_its_op_still_tells_the_own_devices() {
        let mut o = linked("si-s4", 84);
        let (own, nd) = (o.e.account_id, o.n.device.device_id);
        clock_one(&o.store_e);
        // the engine's own call for `Command::Block` since 7b1f882
        let k = Repair::new(&o.store_e, T0);
        hp_identity::syncstore::block_with_op(&mut o.store_e, k.key(), &o.e, &X, 1, T0 + 1).unwrap();
        // the app stops here; it starts again, runs three days, with every trigger
        let mut re = Repair::new(&o.store_e, T0 + 60_000);
        let mut rn = Repair::new(&o.store_n, T0 + 60_000);
        re.link_up(1, [0x4E; 32], T0 + 60_000);
        re.own_node(nd, [0x4E; 32], T0 + 60_000);
        for h in 0..24 * 3 {
            let t = T0 + 60_000 + h * 3_600_000;
            let s = re.step(&mut o.store_e, &o.e, &mut o.dev_e, t, &mut o.rng);
            commit(&mut o.store_e, &mut re);
            let mut got = o.deliver_n(&s.evs, t);
            for (_, l) in &s.link {
                got.extend(o.deliver_n(l, t));
            }
            for e in got {
                if let SEv::Control { account, device, ctype: ct, payload, .. } = e
                    && ct == ctype::SYNC
                    && let Some((d, p)) = own_sync(&own, &account, device, &payload)
                {
                    rn.heard(d, p);
                }
            }
            let s = rn.step(&mut o.store_n, &o.n, &mut o.dev_n, t, &mut o.rng);
            commit(&mut o.store_n, &mut rn);
            for e in o.deliver_e(&s.evs, t) {
                if let SEv::Control { account, device, ctype: ct, payload, .. } = e
                    && ct == ctype::SYNC
                    && let Some((d, p)) = own_sync(&own, &account, device, &payload)
                {
                    re.heard(d, p);
                }
            }
        }
        assert!(account::blocked(&o.store_e, &X).unwrap());
        assert!(account::blocked(&o.store_n, &X).unwrap(), "the other device never blocks X");
        o.cleanup();
    }

    /// s5: ops waiting for a device that is then revoked go with it.
    #[test]
    fn si_s5_no_waiting_row_is_left_for_a_revoked_device() {
        use hp_platform::NoAuth;
        let mut o = linked("si-s5", 85);
        let nd = o.n.device.device_id;
        let mut re = Repair::new(&o.store_e, T0);
        re.made(&mut o.store_e, &o.e, SyncBody::Block { account_id: X, blocked_ms: T0, source: 1 }, T0 + 1);
        assert_eq!(syncstore::pending_count(o.store_e.conn(), &nd).unwrap(), 1);
        let keys = o.e.aik(&o.store_e, &mut o.vault_e, &mut NoAuth).unwrap();
        account::revoke_device(&mut o.store_e, &o.e, &keys, &nd, T0 + 2, &mut o.rng).unwrap();
        re.forget(&nd);
        assert_eq!(syncstore::pending_count(o.store_e.conn(), &nd).unwrap(), 0, "a row waits for a revoked device for ever");
        o.cleanup();
    }

    /// Control: a block made through the op reaches N in the same setting as s4.
    #[test]
    fn si_s6_control_an_op_reaches_the_other_device() {
        let mut o = linked("si-s6", 86);
        let own = o.e.account_id;
        let mut re = Repair::new(&o.store_e, T0);
        let mut rn = Repair::new(&o.store_n, T0);
        re.made(&mut o.store_e, &o.e, SyncBody::Block { account_id: X, blocked_ms: T0, source: 1 }, T0 + 1);
        let s = re.step(&mut o.store_e, &o.e, &mut o.dev_e, T0 + 2, &mut o.rng);
        commit(&mut o.store_e, &mut re);
        for e in o.deliver_n(&s.evs, T0 + 2) {
            if let SEv::Control { account, device, ctype: ct, payload, .. } = e
                && ct == ctype::SYNC
                && let Some((d, p)) = own_sync(&own, &account, device, &payload)
            {
                rn.heard(d, p);
            }
        }
        rn.step(&mut o.store_n, &o.n, &mut o.dev_n, T0 + 3, &mut o.rng);
        assert!(account::blocked(&o.store_n, &X).unwrap());
        let _ = (B, sync_kind::BLOCK, params![1]);
        o.cleanup();
    }
}
