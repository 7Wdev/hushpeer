
/// Stand-in: while a link is under way (the state is sent, `Stored` not yet back), the user
/// removes another own device on E (or a newer own manifest arrives). It must stay removed.
#[test]
fn si_d1_a_device_removed_while_a_link_is_under_way_stays_removed() {
    let mut p = Pair::new(1, 10, HISTORY_TXN_RECORDS);
    let id = p.ea.account_id;
    let keys = p.ea.aik(&p.es, &mut p.evault, &mut NoAuth).unwrap();
    let rk = DeviceKeys::generate(&mut p.rng, &[]);
    let r = rk.device_id;
    let (rec, _) = hp_identity::prekey::create_spk(&rk.dsk, r, 1, T0 / 1000, &mut p.rng).unwrap();
    let entry = Account { account_id: id, aik_pub: keys.aik_pub.clone(), device: rk, display_name: String::new() }.device_entry(3);
    let (cur, _) = account::load_manifest(&p.es, &id).unwrap().unwrap();
    let mut devs = cur.devices.clone();
    devs.push(entry);
    let m = hp_identity::manifest::build_manifest(&keys.aik, devs, vec![], cur.version, 1, &mut p.rng).unwrap();
    account::accept_manifest(&mut p.es, &m, Some(&id), T0).unwrap();
    account::accept_prekey(&mut p.es, &id, &rec, T0).unwrap();
    p.run();
    let d = p.n_ev.iter().find_map(|e| if let DlEvent::Digits(d) = e { Some(*d) } else { None }).unwrap();
    let out = p.e.confirm(d, false, &p.es, &p.ea, &mut p.evault, &mut NoAuth, p.now);
    p.on_e_out(out);
    p.run();
    let out = p.n.answer(true, "phone", p.now, &mut p.rng);
    p.on_n_out(out);
    while !p.e_ev.contains(&DlEvent::SendingAccount) {
        // one step at a time, as `run`, and stop as soon as E has sent the account
        let (el, nl) = p.up.unwrap();
        if let Some(b) = p.to_n.pop_front() {
            let out = p.n.on_frame(nl, &b, p.ns.as_mut(), &mut p.nvault, &mut NoAuth, p.now, &mut p.rng);
            p.on_n_out(out);
            continue;
        }
        let b = p.to_e.pop_front().unwrap_or_else(|| panic!("N and E stopped: E {:?} N {:?}", p.e_ev, p.n_ev));
        let out = p.e.on_frame(el, &b, &mut p.es, &p.ea, p.now, &mut p.rng);
        p.on_e_out(out);
    }
    account::revoke_device(&mut p.es, &p.ea, &keys, &r, p.now, &mut p.rng).unwrap();
    let (m, _) = account::load_manifest(&p.es, &id).unwrap().unwrap();
    assert!(m.revoked.contains(&r) && !m.devices.iter().any(|d| d.device_id == r), "control: removed");
    p.run();
    let (m, _) = account::load_manifest(&p.es, &id).unwrap().unwrap();
    assert!(!m.devices.iter().any(|d| d.device_id == r), "the link put the removed device back");
    assert!(m.revoked.contains(&r), "and forgot that it was removed");
}
