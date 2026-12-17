
    /// Stand-in: N stops right after its store is renamed into place, before the commit that
    /// writes its set-ups. At the next start it must still set up its sessions.
    #[test]
    fn si_d2_a_new_device_stopped_before_its_set_ups_makes_them_at_the_next_start() {
        use crate::power::{Clock, SimulatedPower};
        struct At(u64);
        impl Clock for At {
            fn now_ms(&self) -> u64 {
                self.0
            }
        }
        let mut p = Pair::new(1, 10, hp_wire::consts::HISTORY_TXN_RECORDS);
        p.confirm(false);
        let now = 1_800_000_060_000;
        let (own, ed, dir) = (p.ea.account_id, p.ea.device.device_id, p.ndir.clone());
        p.ns = None;
        let vault = std::mem::replace(&mut p.nvault, hp_platform::InMemoryVault::new(&mut hp_crypto::test_rng::TestRng::seeded(5)));
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (me, _) = mpsc::unbounded_channel();
        let (ev, _) = mpsc::unbounded_channel();
        let mut cfg = Config::new(dir);
        cfg.discovery = false;
        let plat = Platform {
            vault: Box::new(vault),
            auth: Box::new(hp_platform::NoAuth),
            power: Arc::new(SimulatedPower::full()),
            lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
            clock: Arc::new(At(now)),
            rng: Box::new(hp_crypto::test_rng::TestRng::seeded(7)),
            net: Arc::new(crate::preview::OsNet),
            internet: Arc::new(hp_net::node::ProductionNet),
        };
        let mut eng = Engine::new(cfg, plat, rt.handle().clone(), me, ev);
        eng.open_existing().unwrap();
        for k in 0..5 {
            eng.tick(now + k * 1000);
            eng.commit_and_release();
        }
        let has = eng.live.as_ref().unwrap().dev.active_session(&own, &ed).is_some();
        eng.open_link_sessions(now + 10_000);
        assert!(eng.live.as_ref().unwrap().dev.active_session(&own, &ed).is_some(), "control: the set-up works here");
        assert!(has, "no session with E after a restart: N can neither send nor receive");
    }
