
// ---- review probes: what happens after a held (or refused) setup is gone ----

/// N (device 3 of A) sets up a session to Bob at T0 and sends a text; `gone` then makes Bob lose
/// the held setup. The manifest that lists N comes, and N's next text after `SETUP_RESEND` carries
/// the setup again. Returns whether Bob has a session with N then, and what he answered.
fn lh_resend(mut w: World, account: [u8; 32], gone: impl FnOnce(&mut World)) -> (usize, Vec<&'static str>) {
    let mut n = dev(3, account);
    let mut rn = Drbg::new(3, "N");
    let kb = known(&w.b);
    n.known = vec![known(&w.b)];
    let setup = n.setup(&kb, None, T0, &mut rn).unwrap();
    w.deliver(&setup, T0);
    let t = |now: u64| ContentObject { ctype: ctype::TEXT, sent_ms: now, parents: vec![], payload: b"hi".to_vec() };
    let first = n.send_content(&B, &t(T0), T0, &mut rn).unwrap();
    w.deliver(&first, T0);
    gone(&mut w);
    w.b.known.push(known(&n));
    let at = T0 + 5 * 60_000 + 10_000;
    w.b.open_held_setups(at, &mut w.rb);
    // N's setup goes again with the first message more than SETUP_RESEND (10 min) after it
    let later = T0 + 11 * 60_000;
    let again = n.send_content(&B, &t(later), later, &mut rn).unwrap();
    assert!(emits(&again).len() > 1, "the setup goes again");
    let got = w.deliver(&again, later);
    (w.sessions_with(&n), results(&got))
}

/// Control: nothing was lost, only the re-send after the session opened.
#[test]
fn lh_0_control_a_setup_first_sent_after_the_manifest_opens() {
    let mut w = World::new();
    let (n, _) = {
        w.b.known.push(known(&dev(3, A)));
        w.new_device(3, A, T0)
    };
    assert_eq!(w.sessions_with(&n), 1);
}

#[test]
fn lh_1_a_setup_whose_hold_expired_opens_when_it_is_sent_again() {
    let (s, r) = lh_resend(World::new(), A, |w| w.b.tick(T0 + HISTORY_RESUME.as_millis() as u64 + 1));
    assert_eq!(s, 1, "{r:?}");
}

/// Another account that knows Bob's prekey claims devices of A: no signature or key of A's is
/// needed to be held, only A's account id.
#[test]
fn lh_2_a_setup_pushed_out_by_forged_claims_opens_when_it_is_sent_again() {
    let (s, r) = lh_resend(World::new(), A, |w| {
        for i in 0..SETUP_HOLD_MAX as u8 {
            // device keys made up by a third party; only the account id is A's
            w.new_device(60 + i, A, T0 + 1000 + u64::from(i));
        }
    });
    assert_eq!(s, 1, "{r:?}");
}

/// The same without the hold: the account was not known yet when the setup came (refused).
#[test]
fn lh_3_a_refused_setup_opens_when_it_is_sent_again() {
    let (s, r) = lh_resend(World::new(), C, |_| ());
    assert_eq!(s, 1, "{r:?}");
}
