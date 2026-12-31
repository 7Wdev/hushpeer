//! The app's commands on own devices and mailboxes (M5a §8), over a real engine: E with an own other
//! device N and contact B.

use super::super::own_fixture::{linked, B, T0};
use super::super::revoke_step_tests::{kill, start, Events};
use super::*;
use hp_crypto::test_rng::TestRng;
use hp_platform::InMemoryVault;
use hp_wire::sync::{MailboxAnswer, MailboxAsk};
use hp_wire::SecretKey32;

const HOUR: u64 = 3_600_000;

struct E {
    eng: Engine,
    evr: Events,
    n: [u8; 16],
    next: CommandId,
    _rt: tokio::runtime::Runtime,
    // last, so that the stores are closed when it goes
    dirs: Dirs,
}

struct Dirs([PathBuf; 2]);

impl Drop for Dirs {
    fn drop(&mut self) {
        for d in &self.0 {
            let _ = std::fs::remove_dir_all(d);
        }
    }
}

impl E {
    fn new(name: &str, seed: u64, now: u64) -> E {
        let mut o = linked(name, seed);
        let (dirs, n) = (o.dirs.clone(), o.n.device.device_id);
        let vault = std::mem::replace(&mut o.vault_e, InMemoryVault::new(&mut TestRng::seeded(1)));
        drop(o);
        let (eng, _rt, _, evr) = start(&dirs[0], Box::new(vault), now, seed);
        E { eng, evr, n, next: 0, _rt, dirs: Dirs(dirs) }
    }

    /// The engine stops and starts again on its stored state at `now`.
    fn restarted(self, now: u64) -> E {
        let E { eng, n, dirs, .. } = self;
        let (eng, _rt, _, evr) = start(&dirs.0[0], kill(eng), now, 5);
        E { eng, evr, n, next: 0, _rt, dirs }
    }

    fn live(&mut self) -> &mut Live {
        self.eng.live.as_mut().unwrap()
    }

    /// What the engine says to `c`, but for the events that are no answer.
    fn ask(&mut self, c: Command) -> Vec<Event> {
        while self.evr.try_recv().is_ok() {}
        self.next += 1;
        self.eng.input(EngineInput::Command(self.next, c));
        self.eng.commit_and_release();
        std::iter::from_fn(|| self.evr.try_recv().ok()).filter(|e| matches!(e, Event::OwnDevices { .. } | Event::Mailboxes { .. } | Event::SafetyCode { .. } | Event::ContactChanged { .. } | Event::Conversations(_) | Event::Error { .. })).collect()
    }

    fn devices(&mut self) -> Vec<OwnDeviceItem> {
        match &self.ask(Command::ListOwnDevices)[..] {
            [Event::OwnDevices { items }] => items.clone(),
            other => panic!("{other:?}"),
        }
    }

    fn mailboxes(&mut self) -> (Vec<MailboxItem>, u32, u64) {
        match &self.ask(Command::ListMailboxes)[..] {
            [Event::Mailboxes { mine, serving, used_bytes }] => (mine.clone(), *serving, *used_bytes),
            other => panic!("{other:?}"),
        }
    }

    fn exclude(&mut self, excluded: bool) -> Vec<Event> {
        self.ask(Command::ExcludeMailbox { conv: ConvId(conv_of(&B)), excluded })
    }

    /// The duty driver's check at `now`, as the engine runs it once a minute.
    fn check(&mut self, now: u64) {
        let mut rng = TestRng::seeded(now);
        self.live().duty_tick(|| None, now, &mut rng);
    }

    fn mailbox_object(&mut self, ct: u8, payload: Vec<u8>, now: u64) {
        let (mut rng, ev) = (TestRng::seeded(now), self.eng.ev.clone());
        self.live().identity_op(IdOp::Mailbox(B, ct, now, zeroize::Zeroizing::new(payload)), None, now, &mut rng, &ev);
    }

    /// B, seen now, is chosen as a mailbox; it answers if `accept`.
    fn choose_b(&mut self, now: u64, accept: bool) {
        mailbox_store::record_seen(&mut self.live().store, &B, now, true).unwrap();
        self.check(now);
        if accept {
            self.mailbox_object(ctype::MAILBOX_ANSWER, MailboxAnswer { slot: 0, accept: true }.encode().unwrap().to_vec(), now);
        }
    }

    /// The op of B's exclusion that waits for own device N.
    fn op_waits(&mut self) -> bool {
        let n = self.n;
        let q = "SELECT count(*) FROM sync_pending WHERE to_device = ?1 AND kind = 16 AND key = ?2";
        self.live().store.conn().query_row(q, params![&n[..], &B[..]], |r| r.get::<_, i64>(0)).unwrap() > 0
    }
}

/// This device first, then the others of the manifest with the label and the last sighting that are
/// stored. What was heard since the start counts at once, and stays after a stop; a device that is
/// in the manifest no more isn't listed.
#[test]
fn the_own_devices_are_listed_with_their_labels_and_when_they_were_heard() {
    let mut e = E::new("app-devices", 301, T0);
    let (me, n) = (e.live().account.device.device_id, e.n);
    let item = |d: [u8; 16], label: &str, this_device, last_seen_ms| OwnDeviceItem { device: DeviceId(d), label: label.into(), this_device, last_seen_ms };
    assert_eq!(e.devices(), [item(me, "", true, Some(T0)), item(n, "", false, None)]);

    let s = &e.live().store;
    s.conn().execute("UPDATE device_self SET label = 'phone' WHERE id = 1", []).unwrap();
    s.conn().execute("INSERT INTO own_device (device_id, label) VALUES (?1, 'tablet'), (?2, 'sold')", params![&n[..], &[9u8; 16][..]]).unwrap();
    e.live().own_device_heard(n, T0 + 5);
    assert_eq!(e.devices(), [item(me, "phone", true, Some(T0)), item(n, "tablet", false, Some(T0 + 5))]);

    // stored at most once an hour, shown at once
    e.live().own_device_heard(n, T0 + HOUR);
    let row = |e: &mut E| own_device_row(&e.live().store, &n).unwrap().unwrap();
    assert_eq!(row(&mut e), ("tablet".into(), Some(T0 + 5)));
    assert_eq!(e.devices()[1].last_seen_ms, Some(T0 + HOUR));
    e.live().own_device_heard(n, T0 + HOUR + 5);
    assert_eq!(row(&mut e), ("tablet".into(), Some(T0 + HOUR + 5)));
    // a clock that was set back: the older time stands, and is shown until the next one
    e.live().own_device_heard(n, T0 - 2 * HOUR);
    assert_eq!(row(&mut e).1, Some(T0 - 2 * HOUR));

    let seen = T0 + 9 * HOUR;
    e.live().own_device_heard(n, seen);
    let mut e = e.restarted(T0 + 10 * HOUR);
    assert_eq!(e.devices()[1], item(n, "tablet", false, Some(seen)), "after a restart");
}

/// Every mailbox of this account with its state; and a count and a sum for what this device does for
/// others, never who.
#[test]
fn the_mailboxes_are_listed_with_what_this_device_holds() {
    let mut e = E::new("app-mailboxes", 311, T0);
    let b = |state| vec![MailboxItem { conv: ConvId(conv_of(&B)), state }];
    assert_eq!(e.mailboxes(), (vec![], 0, 0));
    e.choose_b(T0, false);
    assert_eq!(e.mailboxes(), (b(MailboxState::Asked), 0, 0));
    e.choose_b(T0 + 1, true);
    assert_eq!(e.mailboxes(), (b(MailboxState::Active), 0, 0));

    // B asks this device to be a mailbox; then a bundle and a backup's piece lie here for it
    let ask = MailboxAsk { slot: 0, key: SecretKey32::from_bytes([5; 32]), quota: 1 << 20 }.encode().unwrap().to_vec();
    e.mailbox_object(ctype::MAILBOX_ASK, ask, T0 + 2);
    assert_eq!(e.mailboxes(), (b(MailboxState::Active), 1, 0));
    let relay = e.live().store.relay();
    let bucket = relay.ensure_bucket(BucketKind::Mailbox, &B, 1 << 20).unwrap();
    relay.put(bucket, &[1; 16], 1, T0, T0 + HOUR, &[0; 1_000], hp_store::PutPolicy::Reject).unwrap();
    let one = relay.kind_used(BucketKind::Mailbox).unwrap();
    let week = hp_identity::backup::week_of(T0);
    assert!(relay.store_set(&B, 1 << 20, week, T0, &[6; 16], &[([2; 8], vec![0; 1_000])], T0, T0 + HOUR).unwrap().0);
    assert!(one >= 1_000);
    assert_eq!(e.mailboxes(), (b(MailboxState::Active), 1, 2 * one));
}

/// §5.1: an excluded contact that is a mailbox is released at the next check, not a day later, and
/// isn't chosen again until the user takes the exclusion back. The own other devices get both.
#[test]
fn an_excluded_mailbox_is_released_at_the_next_check_and_not_chosen_again() {
    let mut e = E::new("app-exclude", 321, T0);
    e.choose_b(T0, true);
    assert_eq!(e.mailboxes().0.len(), 1);
    assert!(!e.op_waits());
    assert_eq!(e.exclude(true), []);
    assert!(e.op_waits(), "the other own device gets it");
    e.check(T0 + 60_000);
    assert_eq!(e.mailboxes().0, [], "released a minute later");
    let day = 24 * HOUR;
    e.choose_b(T0 + 2 * day, false);
    assert_eq!(e.mailboxes().0, [], "not chosen again");
    assert_eq!(e.exclude(false), []);
    e.choose_b(T0 + 4 * day, false);
    assert_eq!(e.mailboxes().0.len(), 1, "chosen again");
}

/// Asking for what is so already makes no op; what names no contact is refused.
#[test]
fn an_exclusion_that_changes_nothing_makes_no_op() {
    let mut e = E::new("app-exclude-same", 331, T0);
    assert_eq!(e.exclude(false), []);
    assert!(!e.op_waits(), "B wasn't excluded");
    let kind = |v: Vec<Event>| match &v[..] {
        [Event::Error { command: Some(_), kind, .. }] => *kind,
        other => panic!("{other:?}"),
    };
    assert_eq!(kind(e.ask(Command::ExcludeMailbox { conv: ConvId([7; 16]), excluded: true })), ErrorKind::NotFound);
    let own = e.live().account.account_id;
    let k = kind(e.ask(Command::ExcludeMailbox { conv: ConvId(conv_of(&own)), excluded: true }));
    assert!(matches!(k, ErrorKind::NotFound | ErrorKind::Invalid), "{k:?}");
    assert!(!mailbox_store::is_excluded(&e.live().store, &own).unwrap());
}

/// M4 §6.1: which tags the anchors announce as if this device were away: those that others know than
/// contacts and own devices, and all while somebody who was blocked knows the own set. And whose tags
/// a device without an anchor may go to itself: its contacts' and its own account's.
#[test]
fn tags_that_others_know_get_the_mark_and_only_contacts_tags_are_gone_to() {
    let mut e = E::new("cmd-held", 73, T0);
    let live = e.live();
    let (own, (mine, held)) = live.own_and_anchor_tags();
    assert!(!own.is_empty() && own.iter().all(|t| mine.contains(t) && !held.contains(t)));
    let rest: Vec<_> = mine.iter().filter(|t| !own.contains(t)).copied().collect();
    assert_eq!(held, rest);
    // an invite's tag, say
    let invite = [0x49; 8];
    let mut rng = TestRng::seeded(5);
    live.router.step(RIn::SetExtraTags(vec![invite]), T0, &mut rng);
    assert_eq!(live.own_and_anchor_tags().1.1, [invite]);
    live.store.conn().execute("INSERT INTO blocklist (account_id, blocked_ms, source) VALUES (?1, ?2, 1)", params![&[0x58u8; 32][..], (T0 + 1_000_000_000) as i64]).unwrap();
    let (own, (mine, held)) = live.own_and_anchor_tags();
    assert!(own.is_empty() && held == mine && mine.contains(&invite), "somebody who was blocked knows them all");

    // (the fixture's contact has no address keys: the own account's tag stands for a contact's)
    let me = live.account.account_id;
    let b = live.address(&me, None, T0).expect("its tag");
    assert_eq!(live.contacts_among(vec![b, invite], T0), (vec![b], vec![invite]));
    // a tag that comes a moment later is looked at, too
    let c = live.address(&me, None, T0 + 86_400_000).expect("its tag of tomorrow");
    assert_eq!(live.contacts_among(vec![c], T0 + 2_000), (vec![c], vec![]));
}

/// M5a §8: another own device links a third one, and later removes it. This device hears of both by
/// that device's manifests, and says so to its user, once each: whoever has the account's words or an
/// unlocked device could add one of their own.
#[test]
fn a_device_that_another_own_device_adds_or_removes_is_named_to_the_app() {
    use hp_identity::keys::DeviceKeys;
    let mut e = E::new("cmd-added", 71, T0);
    let (n, r) = (e.n, [0x52; 16]);
    // N's manifest with `r` in it or gone from it, as it reaches E from N
    let takes = |e: &mut E, add: bool, at: u64| -> Vec<Event> {
        let mut rng = TestRng::seeded(at);
        let live = e.eng.live.as_ref().unwrap();
        let own = live.account.account_id;
        let keys = live.account.aik(&live.store, &mut *e.eng.plat.vault, &mut hp_platform::NoAuth).unwrap();
        let (cur, _) = account::load_manifest(&live.store, &own).unwrap().unwrap();
        let (mut devices, mut revoked) = (cur.devices.clone(), cur.revoked.clone());
        devices.retain(|d| d.device_id != r);
        if add {
            let mut device = DeviceKeys::generate(&mut rng, &[]);
            device.device_id = r;
            devices.push(Account { account_id: own, aik_pub: keys.aik_pub.clone(), device, display_name: String::new() }.device_entry(5));
        } else {
            revoked.push(r);
        }
        let m = hp_identity::manifest::build_manifest(&keys.aik, devices, revoked, cur.version, at / 1000, &mut rng).unwrap();
        let mut said = Vec::new();
        // the second time it is no news
        for _ in 0..2 {
            while e.evr.try_recv().is_ok() {}
            let ev = e.eng.ev.clone();
            let op = IdOp::Control(own, hp_wire::session::ctype::MANIFEST, zeroize::Zeroizing::new(m.clone()), Some(n));
            e.eng.live.as_mut().unwrap().identity_op(op, None, at, &mut *e.eng.plat.rng, &ev);
            said.extend(std::iter::from_fn(|| e.evr.try_recv().ok()).filter(|e| matches!(e, Event::DeviceAdded { .. } | Event::DeviceRevoked { .. })));
        }
        said
    };
    e.live().store.conn().execute("INSERT INTO own_device (device_id, label) VALUES (?1, 'tablet')", params![&r[..]]).unwrap();
    assert_eq!(takes(&mut e, true, T0 + 1_000), vec![Event::DeviceAdded { device: DeviceId(r), label: "tablet".into() }]);
    assert_eq!(e.devices().len(), 3);
    assert_eq!(takes(&mut e, false, T0 + 2_000), vec![Event::DeviceRevoked { device: DeviceId(r), root_exposed_if_unlocked: true }]);
    assert_eq!(e.devices().len(), 2);
}

fn refused(v: &[Event]) -> ErrorKind {
    match v {
        [Event::Error { command: Some(_), kind, .. }] => *kind,
        other => panic!("{other:?}"),
    }
}

/// HLD §5.3, M1a §10: the code the app shows is the pair's, and the same whichever side asks. The
/// mark that it was compared and the user's own name last over a restart, and the own other device
/// hears of them, for its app too.
#[test]
fn a_contact_is_compared_marked_and_named() {
    let mut e = E::new("app-safety", 332, T0);
    let (conv, own) = (ConvId(conv_of(&B)), e.live().account.account_id);
    let code = |v: Vec<Event>| match &v[..] {
        [Event::SafetyCode { conv: c, words, digits, verified }] => {
            assert_eq!(*c, conv);
            (words.join(" "), digits.clone(), *verified)
        }
        other => panic!("{other:?}"),
    };
    // as B's side makes it
    let (words, digits) = (hp_identity::safety::safety_words(&B, &own).join(" "), hp_identity::safety::safety_digits(&B, &own));
    assert_eq!(code(e.ask(Command::ShowSafetyCode { conv })), (words.clone(), digits.clone(), false));

    // the own devices know the contact by its `ContactAdded`, without which no op about it is made
    e.live().store.conn().execute("INSERT INTO sync_lww (kind, key, counter, device_id) VALUES (1, ?1, 1, ?2)", params![&B[..], &[1u8; 16][..]]).unwrap();
    let changed = |nickname: Option<&str>, verified| vec![Event::ContactChanged { conv, nickname: nickname.map(Into::into), verified }];
    assert_eq!(e.ask(Command::SetVerified { conv, verified: true }), changed(None, true));
    assert_eq!(e.ask(Command::SetVerified { conv, verified: true }), [], "it is so already");
    assert_eq!(e.ask(Command::SetNickname { conv, nickname: "  Aunt\u{202e}  Bee ".into() }), changed(Some("Aunt Bee"), true), "normalised, and the mark stays");
    assert_eq!(e.ask(Command::SetNickname { conv, nickname: "Aunt Bee".into() }), []);
    assert_eq!(refused(&e.ask(Command::SetNickname { conv, nickname: "x".repeat(65) })), ErrorKind::Invalid);
    let op: i64 = {
        let n = e.n;
        e.live().store.conn().query_row("SELECT count(*) FROM sync_pending WHERE to_device = ?1 AND kind = 3 AND key = ?2", params![&n[..], &B[..]], |r| r.get(0)).unwrap()
    };
    assert_eq!(op, 1, "the own other device gets it");

    let mut e = e.restarted(T0 + 1_000);
    assert_eq!(code(e.ask(Command::ShowSafetyCode { conv })), (words, digits, true));
    e.live().contacts.get_mut(&B).unwrap().announced = true;
    match &e.ask(Command::ListConversations)[..] {
        [Event::Conversations(v)] => assert_eq!((v.len(), v[0].nickname.as_deref(), v[0].verified), (1, Some("Aunt Bee"), true)),
        other => panic!("{other:?}"),
    }
    assert_eq!(e.ask(Command::SetNickname { conv, nickname: " ".into() }), changed(None, true), "taken away");
    assert_eq!(e.ask(Command::SetVerified { conv, verified: false }), changed(None, false));

    // the own other device's op: this app hears of it too
    let (ev, mut rng) = (e.eng.ev.clone(), TestRng::seeded(6));
    e.live().store.conn().execute("UPDATE contact SET nickname = 'Bea', verified = 1 WHERE account_id = ?1", params![&B[..]]).unwrap();
    while e.evr.try_recv().is_ok() {}
    assert!(e.live().sync_effect(hp_identity::syncstore::Effect::ContactChanged(B), &ev, T0, &mut rng));
    assert_eq!(std::iter::from_fn(|| e.evr.try_recv().ok()).collect::<Vec<_>>(), changed(Some("Bea"), true));
}

/// M1a §6.9: a contact whose account nothing has proven yet can't be marked: the code is made of
/// the account it claims, so it would fit whoever writes in its name. Nor can the own account, or
/// what is no contact.
#[test]
fn an_unproven_contact_is_not_marked() {
    let mut e = E::new("app-safety-prov", 333, T0);
    let (conv, own) = (ConvId(conv_of(&B)), e.live().account.account_id);
    e.live().store.conn().execute("UPDATE contact SET provisional = 1, provisional_until_ms = ?1", params![(T0 + HOUR) as i64]).unwrap();
    assert_eq!(refused(&e.ask(Command::ShowSafetyCode { conv })), ErrorKind::NotYet);
    assert_eq!(refused(&e.ask(Command::SetVerified { conv, verified: true })), ErrorKind::NotYet);
    assert!(matches!(&e.ask(Command::SetNickname { conv, nickname: "Bee".into() })[..], [Event::ContactChanged { verified: false, .. }]), "a name of one's own is no claim");
    for c in [ConvId([7; 16]), ConvId(conv_of(&own))] {
        let k = refused(&e.ask(Command::ShowSafetyCode { conv: c }));
        assert!(matches!(k, ErrorKind::NotFound | ErrorKind::Invalid), "{k:?}");
        let k = refused(&e.ask(Command::SetVerified { conv: c, verified: true }));
        assert!(matches!(k, ErrorKind::NotFound | ErrorKind::Invalid), "{k:?}");
    }
}
