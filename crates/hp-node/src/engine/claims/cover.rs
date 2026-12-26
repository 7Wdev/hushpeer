//! The cover in the node (M1b §6.7): what a contact hasn't acked under its new set, setups that wait
//! for a set, and what a mailbox is told.

use super::*;
use crate::outbound::{device_tag, epoch_of, unstamped_with};
use hp_crypto::{CoverKey, CoverKind};
use hp_wire::session::ETYPE_SETUP;
use hp_wire::{AddressKeySet, Payload, SecretKey32};

const DAY: u64 = 86_400_000;

/// C's session layer, which has E as a contact.
fn cee(w: &mut World) -> Device {
    let spk = account::own_spk_secret(&w.c.store, 1).unwrap().unwrap();
    let mut d = Device::new(w.c.acc.account_id, w.c.acc.device.device_id, XWingSecretKey::from_seed(SecretBytes::from_array(*w.c.acc.device.dik.expose_seed())), 1, spk);
    let l = w.live();
    let (spk_id, spk_pub) = l.dev.spk_public();
    d.known = vec![hp_session::Known { account: l.account.account_id, device_id: l.account.device.device_id, dik_pub: l.dev.dik_public(), spk_id, spk_pub }];
    d
}

/// Every row without a bundle gets one, as the mint thread makes it. The rows' numbers.
fn build(w: &mut World) -> Vec<i64> {
    let now = w.now;
    let mut rng = TestRng::seeded(77);
    let l = w.live();
    type R = (i64, Vec<u8>, Option<Vec<u8>>, Option<Vec<u8>>, Option<Vec<u8>>, u8);
    let rows: Vec<R> = {
        let mut st = l.store.conn().prepare("SELECT out_id, envelope, to_account, to_device, tag0, kind FROM outbox WHERE bundle IS NULL ORDER BY out_id").unwrap();
        st.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))).unwrap().map(|r| r.unwrap()).collect()
    };
    let mut done = Vec::new();
    for (row, env, acc, dev, tag0, kind) in rows {
        let env: [u8; ENVELOPE_LEN] = env.try_into().unwrap();
        let (acc, dev) = (acc.map(|a| <[u8; 32]>::try_from(a).unwrap()), dev.map(|d| <[u8; 16]>::try_from(d).unwrap()));
        let Some(tag0) = tag0.map(|t| t.try_into().unwrap()).or_else(|| l.address(&acc?, dev, now)) else { continue };
        let Some(key) = l.cover_for(&tag0, kind, acc.as_ref(), dev.as_ref(), now) else { continue };
        let b = unstamped_with(&env, tag0, &key, &[], None, now + 3 * DAY, &mut rng).unwrap();
        l.building_env.insert(row, Box::new(env));
        l.built_rows.push((row, b, Vec::new()));
        done.push(row);
    }
    w.run();
    done
}

fn bundles(w: &mut World) -> Vec<(i64, [u8; ENVELOPE_LEN], Option<Bundle>)> {
    let mut st = w.live().store.conn().prepare("SELECT out_id, envelope, bundle FROM outbox ORDER BY out_id").unwrap();
    let it = st.query_map([], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?, r.get::<_, Option<Vec<u8>>>(2)?))).unwrap();
    it.map(|r| r.unwrap()).map(|(i, e, b)| (i, e.try_into().unwrap(), b.map(|b| Bundle::decode(&b).unwrap()))).collect()
}

/// C's set `n` after the one that stands: other keys, all of them.
fn new_set(w: &World, n: u8) -> AddressKeySet {
    let mut s = account::own_aks(&w.c.store, &w.c.acc).unwrap();
    s.aks_version += u64::from(n);
    s.tag_key = SecretKey32::from_bytes([n; 32]);
    s.addr_key = SecretKey32::from_bytes([n + 100; 32]);
    s
}

/// C rotated while E was away, or E while C was. What C hasn't acked goes again under the tags C
/// listens on now, whether or not others have the old bundle, and with a stop in between.
#[test]
fn what_a_contact_has_not_acked_goes_again_under_its_new_set() {
    for stop in [false, true] {
        let mut w = world(&format!("newset-{stop}"), true);
        let (ca, cd) = (w.c.acc.account_id, w.c.acc.device.device_id);
        let now = w.now;
        w.run();
        let mut rng = TestRng::seeded(5);
        let l = w.live();
        let k = l.dev.known.iter().find(|k| k.account == ca).cloned().unwrap();
        let evs = l.dev.setup(&k, None, now, &mut rng).unwrap();
        l.emit_rows(&ca, evs);
        l.send_obj(&ca, ctype::TEXT, b"before".to_vec(), now, &mut rng).unwrap();
        w.run();
        build(&mut w);
        let old = bundles(&mut w);
        let waiting = old.iter().filter(|b| b.2.is_none()).count();
        assert!(old.len() >= 20 && waiting == 0, "a setup and a message: {} rows, {waiting} without a bundle", old.len());
        let ids: Vec<[u8; 16]> = old.iter().map(|b| *b.2.as_ref().unwrap().bundle_id()).collect();
        assert!(ids.iter().all(|i| w.live().router.holds(i)));
        let set = new_set(&w, 1);
        let r = account::accept_contact_aks(&mut w.live().store, &ca, "Cee", &set, None, now, &mut rng).unwrap();
        assert_eq!(r, account::AksOutcome::Stored);
        if stop {
            w.restart();
        }
        w.eng.as_mut().unwrap().refresh_contacts();
        w.run();
        assert!(ids.iter().all(|i| !w.live().router.holds(i)), "stop {stop}: none goes under the old tags any more");
        assert!(bundles(&mut w).iter().all(|b| b.2.is_none()));
        assert_eq!(build(&mut w).len(), old.len());
        // the same envelopes, under the new set's tags and cover
        let key = SecretBytes::from_array([1; 32]);
        let new = bundles(&mut w);
        assert_eq!(new.iter().map(|b| b.1).collect::<Vec<_>>(), old.iter().map(|b| b.1).collect::<Vec<_>>());
        for (_, env, b) in new {
            let b = b.unwrap();
            assert_eq!(b.tags()[0], device_tag(&key, &cd, now));
            let Payload::Sealed(p) = b.payload() else { panic!() };
            assert_eq!(CoverKey::device(&key, &cd, epoch_of(now)).uncover(b.tags(), p), Some(env));
        }
        // once more, the same set: nothing changes
        let ids: Vec<Vec<u8>> = bundles(&mut w).iter().map(|b| b.2.as_ref().unwrap().bundle_id().to_vec()).collect();
        w.eng.as_mut().unwrap().refresh_contacts();
        w.run();
        assert_eq!(bundles(&mut w).iter().map(|b| b.2.as_ref().unwrap().bundle_id().to_vec()).collect::<Vec<_>>(), ids);
    }
}

/// A setup never goes under an invite's tag or an answer's: one device alone listens on that, and
/// could do nothing with a setup for another. It waits for the contact's set.
#[test]
fn a_setup_waits_for_the_contacts_set() {
    let mut w = world("setupwaits", false);
    let (x, now) = ([0x3C; 32], w.now);
    let mut rng = TestRng::seeded(6);
    let key = CoverKey::undated(CoverKind::Reply, &SecretBytes::from_array([4; 32]));
    let l = w.live();
    l.store.transaction_with(|tx, seal| account::put_route_in(tx, seal, &mut rng, &x, &[8; 8], &key, now + DAY)).unwrap();
    assert!(l.cover_for(&[8; 8], 0, Some(&x), Some(&[1; 16]), now).is_some(), "a message goes");
    assert!(l.cover_for(&[8; 8], KIND_SETUP, Some(&x), Some(&[1; 16]), now).is_none(), "a setup doesn't");
    assert!(l.cover_for(&[9; 8], 0, Some(&x), Some(&[1; 16]), now).is_none(), "nor anything under a tag nobody knows");
}

/// A row whose stored tag has no route any more goes by the contact's address; without one it goes away
/// once its bundle would have run out, and doesn't lie there for good. A route ends with its time.
#[test]
fn a_row_without_a_route_finds_another_way_or_ends() {
    let mut w = world("noroute", true);
    let (ca, cd, now) = (w.c.acc.account_id, w.c.acc.device.device_id, w.now);
    w.run();
    let l = w.live();
    l.store.conn().execute("DELETE FROM outbox", []).unwrap();
    let mut r = OutRow::bare(hp_session::device::fragment(ETYPE_SETUP, &[1; 300]).unwrap()[0]);
    (r.to_account, r.to_device, r.tag0) = (Some(ca), Some(cd), Some([0xEE; 8]));
    l.out.push(r);
    l.dirty = true;
    w.eng.as_mut().unwrap().commit_and_release();
    let l = w.live();
    assert_eq!(l.building.len(), 1, "the contact's goes by its address");
    let row = *l.building.first().unwrap();
    assert_eq!(l.building_env[&row][0], ETYPE_SETUP);
    // nobody's: it waits, and goes after three days
    l.building.clear();
    l.store.conn().execute("UPDATE outbox SET to_account = NULL, to_device = NULL", []).unwrap();
    let left = |w: &mut World| w.count("SELECT count(*) FROM outbox WHERE ?1 = x''", &[]);
    w.eng.as_mut().unwrap().build_pending(now + 3 * DAY - 1);
    assert_eq!((left(&mut w), w.live().building.len()), (1, 0));
    w.eng.as_mut().unwrap().build_pending(now + 3 * DAY + 60_000);
    assert_eq!(left(&mut w), 0);
    // a route's keys go with its time
    let mut rng = TestRng::seeded(8);
    let key = crate::outbound::any_cover();
    let l = w.live();
    for (a, until) in [(1u8, now - 1), (2, now + 1_000)] {
        l.store.transaction_with(|tx, seal| account::put_route_in(tx, seal, &mut rng, &[a; 32], &[a; 8], &key, until)).unwrap();
    }
    w.eng.as_mut().unwrap().refresh_extra_tags();
    let l = w.live();
    assert!(account::route(&l.store, &[1; 32]).unwrap().is_none() && account::route(&l.store, &[2; 32]).unwrap().is_some());
}

/// Whose cover doesn't fit, or whose first tag this device doesn't have, is no envelope for it: it
/// reaches no session and is carried on.
#[test]
fn what_has_no_cover_of_this_devices_reaches_no_session() {
    let mut w = world("nocover", true);
    let now = w.now;
    let mut c = cee(&mut w);
    let e = c.known[0].clone();
    let mut rng = TestRng::seeded(7);
    let evs = c.setup(&e, None, now, &mut rng).unwrap();
    let env = evs.iter().find_map(|e| if let SEv::Emit { envelope, .. } = e { Some(*envelope) } else { None }).unwrap();
    let l = w.live();
    let ROut::ToSession { payload, tags, .. } = l.covered(&env, [1; 16], now) else { panic!() };
    let mut wrong = payload.clone();
    wrong[300] ^= 1;
    let mut other = tags;
    other[2][0] ^= 1;
    let mut nobody = tags;
    nobody[0][0] ^= 1;
    for (i, (p, t)) in [(wrong, tags), (payload.clone(), other), (payload.clone(), nobody)].into_iter().enumerate() {
        l.handle_router(vec![ROut::ToSession { payload: p, tags: t, bundle_id: [2 + i as u8; 16], hops_left: 8 }], now, &mut rng);
        assert!(matches!(l.no_ack_after.pop(), Some((_, Taken::No))), "carried on");
        assert!(l.dev.pending_objects().is_empty());
    }
    l.handle_router(vec![ROut::ToSession { payload, tags, bundle_id: [9; 16], hops_left: 8 }], now, &mut rng);
    assert_eq!(l.dev.pending_objects().len(), 1, "control: the one that fits");
}

/// A mailbox would keep a copy that nobody acks for up to 30 days, and bring it at every contact. The
/// owner's device tells it, on its bound link, once a minute at most, and only of what it opened.
#[test]
fn a_mailbox_is_told_what_was_got_without_an_ack() {
    let mut w = world("fetched", true);
    let (ca, cd) = (w.c.acc.account_id, w.c.acc.device.device_id);
    w.run();
    let mut c = cee(&mut w);
    let e = c.known[0].clone();
    let mut rng = TestRng::seeded(9);
    let now = w.now;
    let envs = |evs: Vec<SEv>| -> Vec<[u8; ENVELOPE_LEN]> { evs.into_iter().filter_map(|e| if let SEv::Emit { envelope, .. } = e { Some(envelope) } else { None }).collect() };
    let setup = envs(c.setup(&e, None, now, &mut rng).unwrap());
    let text = ContentObject { ctype: ctype::TEXT, sent_ms: now, parents: vec![], payload: b"hello".to_vec() };
    let msg = envs(c.send_content(&e.account, &text, now, &mut rng).unwrap()).pop().unwrap();
    assert_eq!((setup.len(), setup[0][0]), (19, ETYPE_SETUP));
    const L: u64 = 21;
    const MBOX: [u8; 8] = [0xAB; 8];
    // C is E's mailbox, on a bound link; each bundle comes once a day, under that day's tag
    let l = w.live();
    l.bound.insert(L, (ca, cd));
    l.own_mbox_tags.insert(MBOX, ca);
    let mut n = 0u8;
    let mut brings = |w: &mut World, env: &[u8; ENVELOPE_LEN], day: u64| {
        n += 1;
        let id = [n; 16];
        let l = w.live();
        let (tags, payload) = l.cover_own(env, [MBOX, [2; 8], [3; 8], [n; 8]], now + day * DAY);
        l.recv_link.insert(id, L);
        l.handle_router(vec![ROut::ToSession { payload: Box::new(payload), tags, bundle_id: id, hops_left: 8 }], now, &mut TestRng::seeded(u64::from(n)));
        id
    };
    let told = |w: &mut World, c: &mut Device, rng: &mut TestRng| -> Vec<[u8; 16]> {
        let l = w.live();
        let frames: Vec<Vec<u8>> = std::mem::take(&mut l.tap).into_iter().chain(std::mem::take(&mut l.frames)).filter(|(k, _)| *k == L).map(|(_, f)| f).collect();
        let mut out = Vec::new();
        for f in frames {
            let Ok(Frame::Flow(env)) = Frame::decode(FrameSize::M, &f) else { continue };
            for e in c.deliver_flow(900, &env[..ENVELOPE_LEN], now, rng) {
                if let SEv::Control { ctype: ctype::MAILBOX_FETCHED, payload, .. } = e {
                    out.extend(hp_wire::sync::MailboxFetched::decode(&payload.0).unwrap().bundles);
                }
            }
        }
        out
    };
    // 12 fragments of the first day, a message that waits, all of the next day, then the rest of the first
    for f in &setup[..12] {
        brings(&mut w, f, 0);
    }
    brings(&mut w, &msg, 0);
    let again = brings(&mut w, &msg, 1);
    w.run();
    assert!(told(&mut w, &mut c, &mut rng).is_empty(), "what waits may still go unused: {again:?}");
    let next: Vec<[u8; 16]> = setup[..12].iter().map(|f| brings(&mut w, f, 1)).collect();
    for f in &setup[12..] {
        brings(&mut w, f, 0);
    }
    assert!(w.live().dev.active_session(&ca, &cd).is_some(), "the setup opened");
    // got before under the first day's tag, and opened by now
    let dup = brings(&mut w, &msg, 2);
    w.run();
    let got: BTreeSet<[u8; 16]> = told(&mut w, &mut c, &mut rng).into_iter().collect();
    let want: BTreeSet<[u8; 16]> = next.into_iter().chain([dup]).collect();
    assert_eq!(got, want, "the setup's bundles of the day that isn't acked, and the message's copy");
    // not more than once a minute
    let more = brings(&mut w, &msg, 3);
    w.run();
    assert!(told(&mut w, &mut c, &mut rng).is_empty());
    let l = w.live();
    l.tell_fetched(now + 60_000, &mut rng);
    w.run();
    assert_eq!(told(&mut w, &mut c, &mut rng), [more]);
}
