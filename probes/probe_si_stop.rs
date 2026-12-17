
#[cfg(all(test, feature = "crash-points"))]
mod standin_probe_stop {
    use super::own_fixture::{linked, Own, T0};
    use super::{Config, CrashAt, Engine, Platform};
    use crate::power::{Clock, SimulatedPower};
    use hp_crypto::test_rng::TestRng;
    use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
    use hp_identity::keys::DeviceKeys;
    use hp_identity::manifest::build_manifest;
    use hp_identity::prekey::create_spk;
    use hp_identity::{account, Account};
    use hp_platform::{InMemoryVault, KeyVault, NoAuth};
    use hp_session::{Device, Event as SEv, Known};
    use hp_store::sql::params;
    use hp_wire::session::{ctype, ContentObject};
    use std::sync::Arc;
    use tokio::sync::mpsc;

    struct At(u64);
    impl Clock for At {
        fn now_ms(&self) -> u64 {
            self.0
        }
    }

    fn start(dir: &std::path::Path, vault: Box<dyn KeyVault + Send>, now: u64, seed: u64, crash: Option<CrashAt>) -> (Engine, tokio::runtime::Runtime) {
        let rt = tokio::runtime::Builder::new_current_thread().build().unwrap();
        let (me, _) = mpsc::unbounded_channel();
        let (ev, _) = mpsc::unbounded_channel();
        let mut cfg = Config::new(dir.to_path_buf());
        cfg.discovery = false;
        cfg.crash = crash;
        let plat = Platform {
            vault,
            auth: Box::new(NoAuth),
            power: Arc::new(SimulatedPower::full()),
            lan_interfaces: Box::new(hp_platform::DefaultLanInterfaces),
            clock: Arc::new(At(now)),
            rng: Box::new(TestRng::seeded(seed)),
            net: Arc::new(crate::preview::OsNet),
            internet: Arc::new(hp_net::node::ProductionNet),
        };
        let mut e = Engine::new(cfg, plat, rt.handle().clone(), me, ev);
        e.open_existing().unwrap();
        (e, rt)
    }

    fn to_e(eng: &mut Engine, evs: &[SEv], now: u64) {
        let ev = eng.ev.clone();
        let live = eng.live.as_mut().unwrap();
        let (own, ed) = (live.account.account_id, live.account.device.device_id);
        for e in evs {
            if let SEv::Emit { envelope, to } = e
                && to.is_none_or(|t| t.account == own && t.device == ed)
            {
                let tag = live.next_tag;
                live.next_tag += 1;
                let out = live.dev.deliver(tag, envelope, now, &mut *eng.plat.rng);
                live.session_events(out, &ev, now);
                // as after every delivered bundle: the session state has to be stored
                live.dirty = true;
            }
        }
    }

    /// Contact C has two phones and revokes the second (stolen). E receives C's new manifest; with
    /// `stop`, E's app is killed right after the commit that stores it. It starts again and the
    /// bundles come again (they were never acknowledged). Returns whether E still lists the
    /// stolen phone.
    fn run(name: &str, seed: u64, stop: bool) -> bool {
        let Own { dirs, vault_e, mut store_e, e, mut dev_e, mut rng, .. } = linked(name, seed);
        let own = e.account_id;
        let cdir = std::env::temp_dir().join(format!("hp-node-{name}-c-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&cdir);
        let mut vc = InMemoryVault::new(&mut rng);
        let (mut store_c, c) = Account::create(&cdir, &mut vc, &mut NoAuth, &mut rng, T0, "C").unwrap();
        let (cid, c1) = (c.account_id, c.device.device_id);
        let ck = c.aik(&store_c, &mut vc, &mut NoAuth).unwrap();
        let c2k = DeviceKeys::generate(&mut TestRng::seeded(seed + 100), &[]);
        let c2 = c2k.device_id;
        let entry = Account { account_id: cid, aik_pub: ck.aik_pub.clone(), device: c2k, display_name: String::new() }.device_entry(2);
        let (cur, _) = account::load_manifest(&store_c, &cid).unwrap().unwrap();
        let mut devs = cur.devices.clone();
        devs.push(entry);
        let m2 = build_manifest(&ck.aik, devs, vec![], cur.version, 1, &mut rng).unwrap();
        account::accept_manifest(&mut store_c, &m2, Some(&cid), T0).unwrap();
        // E holds C as a contact with both phones
        store_e.conn().execute("INSERT INTO contact (account_id, display_name, name_skeleton, added_ms) VALUES (?1, 'C', 'c', 0)", params![&cid[..]]).unwrap();
        account::accept_manifest(&mut store_e, &m2, Some(&cid), T0).unwrap();
        let (c1_rec, c1_seed) = create_spk(&c.device.dsk, c1, 1, T0 / 1000, &mut rng).unwrap();
        account::accept_prekey(&mut store_e, &cid, &c1_rec, T0).unwrap();
        let mut dev_c = Device::new(cid, c1, XWingSecretKey::from_seed(SecretBytes::from_array(*c.device.dik.expose_seed())), 1, XwhSecretKey::from_seed(c1_seed));
        let known = |d: &Device| {
            let (spk_id, spk_pub) = d.spk_public();
            Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
        };
        dev_c.known = vec![known(&dev_e)];
        let kc = known(&dev_c);
        dev_e.known.push(known(&dev_c));
        let setup = dev_e.setup(&kc, None, T0, &mut rng).unwrap();
        for ev in &setup {
            if let SEv::Emit { envelope, .. } = ev {
                dev_c.deliver(1_000, envelope, T0, &mut rng);
            }
        }
        hp_session::store::commit_rows(&mut store_e, &mut dev_e, &[], T0, &mut rng, |_| Ok(())).unwrap();
        drop((store_e, dev_e));
        // C revokes the stolen phone and tells E
        account::revoke_device(&mut store_c, &c, &ck, &c2, T0 + 1, &mut rng).unwrap();
        let (m, m3) = account::load_manifest(&store_c, &cid).unwrap().unwrap();
        assert!(!m.devices.iter().any(|d| d.device_id == c2));
        let obj = ContentObject { ctype: ctype::MANIFEST, sent_ms: T0 + 2, parents: vec![], payload: m3 };
        let evs = dev_c.send_content(&own, &obj, T0 + 2, &mut rng).unwrap();

        let lists = |eng: &Engine| {
            let s = &eng.live.as_ref().unwrap().store;
            account::load_manifest(s, &cid).unwrap().unwrap().0.devices.iter().any(|d| d.device_id == c2)
        };
        let now = T0 + 60_000;
        let mut vault: Box<dyn KeyVault + Send> = Box::new(vault_e);
        if stop {
            let (mut eng, rt) = start(&dirs[0], vault, now, 1, Some(CrashAt::MainCommit(1)));
            assert!(lists(&eng));
            to_e(&mut eng, &evs, now);
            eng.commit_and_release();
            assert!(eng.crashed, "stopped right after the commit");
            let Engine { plat, .. } = eng;
            vault = plat.vault;
            drop(rt);
        }
        let (mut eng, rt) = start(&dirs[0], vault, now + 1000, 2, None);
        to_e(&mut eng, &evs, now + 1000);
        eng.commit_and_release();
        for k in 2..6 {
            let t = now + k * 1000;
            eng.tick(t);
            eng.commit_and_release();
        }
        let held = eng.live.as_ref().unwrap().dev.graphs.get(&cid).is_some_and(|g| g.nodes.values().any(|n| ContentObject::decode(&n.content).is_ok_and(|o| o.ctype == ctype::MANIFEST && o.payload == obj.payload)));
        assert!(held, "control: E holds the MANIFEST object");
        let r = lists(&eng);
        drop(eng);
        drop(rt);
        drop(store_c);
        for d in dirs.iter().chain([&cdir]) {
            let _ = std::fs::remove_dir_all(d);
        }
        r
    }

    #[test]
    fn si_g0_control_a_revocation_is_applied() {
        assert!(!run("si-g0", 97, false), "E still lists the stolen phone");
    }

    #[test]
    fn si_g1_a_stop_right_after_the_commit_does_not_lose_a_contacts_revocation() {
        assert!(!run("si-g1", 98, true), "E holds the new manifest's object but still lists the stolen phone");
    }
}
