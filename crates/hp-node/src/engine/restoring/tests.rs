//! A restored device R as an engine with a real store. The backup is one that the owner E posted to
//! its mailbox M over all of their engines; the test plays the internet node between R and whoever
//! holds pieces.

use super::*;
use crate::engine::backup_tests::{opened, posting, start, At, Node, Pair};
use hp_crypto::test_rng::TestRng;
use hp_identity::backup::{build_post, week_of, Backup};
use hp_platform::{InMemoryVault, KeyVault, UserAuth, VaultError, VaultKind, VaultSlot};
use hp_wire::backup::{BackupBlock, BackupPiece};
use hp_wire::devrecord::Setting;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};

const MIN: u64 = 60_000;
const SEARCH: u64 = restore::RESTORE_SEARCH_MS;

/// A vault whose account slot opens only while the user agrees, and how often they were asked.
#[derive(Clone)]
struct User {
    agrees: Arc<AtomicBool>,
    asked: Arc<AtomicU32>,
}

impl User {
    fn says(&self, yes: bool) {
        self.agrees.store(yes, Ordering::Relaxed);
    }
    fn asked(&self) -> u32 {
        self.asked.swap(0, Ordering::Relaxed)
    }
}

struct Guarded(InMemoryVault, User);

impl KeyVault for Guarded {
    fn kind(&self) -> VaultKind {
        self.0.kind()
    }
    fn wrap(&mut self, slot: VaultSlot, key: &SecretBytes<32>, auth: &mut dyn UserAuth, rng: &mut dyn CryptoRng) -> Result<Vec<u8>, VaultError> {
        self.0.wrap(slot, key, auth, rng)
    }
    fn unwrap(&mut self, slot: VaultSlot, blob: &[u8], auth: &mut dyn UserAuth) -> Result<SecretBytes<32>, VaultError> {
        if slot == VaultSlot::Account {
            self.1.asked.fetch_add(1, Ordering::Relaxed);
            if !self.1.agrees.load(Ordering::Relaxed) {
                return Err(VaultError::Cancelled);
            }
        }
        self.0.unwrap(slot, blob, auth)
    }
}

/// What somebody holds, by tag.
type Held = BTreeMap<[u8; 8], Vec<u8>>;

/// The restored device.
struct R {
    n: Node,
    user: User,
    now: u64,
    clock: At,
}

impl R {
    /// Restored at `now` from the words of `from`.
    fn new(name: &str, from: &mut Pair, now: u64, seed: u64) -> Self {
        let live = from.e.e.live.as_mut().unwrap();
        let words = live.account.phrase(&live.store, &mut *from.e.e.plat.vault, &mut hp_platform::NoAuth).unwrap();
        let mut rng = TestRng::seeded(seed);
        // one of its own for each: the device before it may still be open, and Windows deletes no
        // folder with an open file in it
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!("hp-node-restoring-{name}-{}-{}", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
        let _ = std::fs::remove_dir_all(&dir);
        let mut vault = InMemoryVault::new(&mut rng);
        drop(Account::restore(&dir, words.expose_secret(), &mut vault, &mut hp_platform::NoAuth, &mut rng, now, "Typed").unwrap());
        let user = User { agrees: Arc::new(AtomicBool::new(true)), asked: Arc::default() };
        let clock = from.clock.clone();
        clock.0.store(now, Ordering::Relaxed);
        let n = start(name, &dir, Box::new(Guarded(vault, user.clone())), &clock, seed + 1, 0xC1);
        let mut r = Self { n, user, now, clock };
        r.began();
        r
    }

    /// As `after_account` does at every start.
    fn began(&mut self) {
        let live = self.n.e.live.as_mut().unwrap();
        let seed = live.account.root_seed(&live.store, &mut *self.n.e.plat.vault, &mut hp_platform::NoAuth).ok();
        live.recovery = seed.as_ref().map(RecoveryKeys::derive);
        self.n.e.resume_search(seed.as_ref(), self.now);
        self.user.asked();
    }

    /// The app is killed and started again at `now`.
    fn restart(&mut self, now: u64) {
        self.at(now);
        self.n.e.live = None;
        self.n.e.open_existing().unwrap();
        self.began();
    }

    fn at(&mut self, now: u64) {
        self.now = now;
        self.clock.0.store(now, Ordering::Relaxed);
    }

    /// A tick at `now`.
    fn tick(&mut self, now: u64) {
        self.at(now);
        self.n.e.tick(now);
        self.n.e.commit_and_release();
    }

    /// Link `l`'s holder answers the first tags out of `held`, and then every piece it is asked.
    /// How many further pieces it was asked.
    fn serve(&mut self, l: u64, held: &Held) -> usize {
        self.serve_by(l, |t| held.get(t).cloned())
    }

    /// The same with a holder that decides at each question.
    fn serve_by(&mut self, l: u64, mut held: impl FnMut(&[u8; 8]) -> Option<Vec<u8>>) -> usize {
        let now = self.now;
        let live = self.n.live();
        let mut n = 0;
        let first = live.recovery_tags(now);
        let mut asks: Vec<(u64, [u8; 8])> = first.iter().map(|t| (l, *t)).collect();
        while let Some((to, t)) = asks.pop() {
            live.recovery_answer(to, &t, held(&t).as_deref(), now);
            let more: Vec<_> = live.recovery_asks(now).into_iter().flat_map(|(to, v)| v.into_iter().map(move |t| (to, t))).collect();
            assert!(more.iter().all(|(to, _)| *to == l), "the pieces come from whoever offered the first");
            n += more.iter().filter(|(_, t)| !first.contains(t)).count();
            asks.extend(more);
        }
        n
    }

    fn events(&mut self) -> Vec<Event> {
        let mut v = Vec::new();
        while let Ok(e) = self.n.evr.try_recv() {
            v.push(e);
        }
        v
    }

    fn state(&mut self) -> Option<restore::RestoreState> {
        restore::state(&self.n.live().store).unwrap()
    }

    /// `LinkDevice` is refused because of the search. (Without links it is refused otherwise.)
    fn link_refused(&mut self) -> bool {
        self.events();
        self.n.e.command(5, Command::LinkDevice);
        self.events().iter().any(|e| matches!(e, Event::Error { command: Some(5), kind: ErrorKind::Restoring, .. }))
    }

    fn contacts(&mut self) -> Vec<[u8; 32]> {
        self.n.live().contacts.keys().copied().collect()
    }
}

/// R and M get to know each other's devices and have a session, as the pull (6d) will make it, and
/// a link: R takes E's place in `p`, whose post is then R's.
fn meets(r: &mut R, p: &mut Pair) {
    std::mem::swap(&mut r.n, &mut p.e);
    let now = r.now;
    let (ek, mk) = (p.e.key(), p.m.key());
    let of = |n: &mut Node| {
        let l = n.live();
        (account::load_manifest(&l.store, &l.account.account_id).unwrap().unwrap().1, account::own_prekey_record(&l.store).unwrap())
    };
    let (a, b) = (of(&mut p.e), of(&mut p.m));
    for (n, (man, rec), k) in [(&mut p.e, b, mk), (&mut p.m, a, ek)] {
        let store = &mut n.live().store;
        account::accept_manifest(store, &man, Some(&k.0), now).unwrap();
        account::accept_prekey(store, &k.0, &rec, now).unwrap();
        n.e.refresh_contacts();
    }
    let live = p.e.e.live.as_mut().unwrap();
    let k = live.dev.known.iter().find(|k| k.account == mk.0).unwrap().clone();
    let evs = live.dev.setup(&k, None, now, &mut TestRng::seeded(11)).unwrap();
    live.emit_rows(&mk.0, evs);
    p.settle();
    p.m.live().send_quiet(&ek.0, ctype::MAILBOX_RELEASE, vec![4], now, &mut TestRng::seeded(12));
    p.settle();
    p.link(7);
}

/// What mailbox M holds, by tag.
fn held_at(p: &mut Pair, keys: &RecoveryKeys) -> Held {
    let (ek, now) = (p.e.key().0, p.clock.now_ms());
    let store = &mut p.m.live().store;
    let h = store.relay().held_set(&ek, now).unwrap().unwrap();
    let tags = keys.piece_tags(h.week, usize::from(h.count)).unwrap();
    tags.iter().map(|t| (*t, store.relay().piece_by_tag(t, now).unwrap().unwrap())).collect()
}

/// `b` as a post, by tag.
fn posted(keys: &RecoveryKeys, account: &[u8; 32], b: AccountBackupV2) -> Held {
    let p = build_post(keys, account, b, &mut TestRng::seeded(77)).unwrap();
    p.pieces.iter().map(|(t, x): &([u8; 8], BackupPiece)| (*t, x.encode().unwrap())).collect()
}

/// E's backup as M holds it, changed by `f` and one post newer.
fn newer(p: &mut Pair, keys: &RecoveryKeys, by: u64, f: impl FnOnce(&mut AccountBackupV2)) -> Held {
    let ek = p.e.key().0;
    let mut b = opened(p, keys);
    b.seq += by;
    f(&mut b);
    posted(keys, &ek, b)
}

fn restored(e: &[Event]) -> Option<u32> {
    e.iter().find_map(|e| if let Event::BackupRestored { blocked } = e { Some(*blocked) } else { None })
}
fn ended(e: &[Event]) -> Option<bool> {
    e.iter().find_map(|e| if let Event::RestoreSearchEnded { found } = e { Some(*found) } else { None })
}

const X: [u8; 32] = [0xDD; 32];

/// E's manifest was signed under a clock ahead: the blob goes in only with a new one of R's (§6.3
/// step 2), which needs the account slot.
fn needs_unlock(b: &mut AccountBackupV2) {
    b.manifest_floor = u64::MAX >> 8;
}

/// E blocks X and turns read receipts off; an hour later that is at M.
fn owner(name: &str, seed: u64) -> (Pair, RecoveryKeys, u64) {
    let (mut p, keys, t) = posting(name, seed);
    p.e.live().store.conn().execute("INSERT INTO blocklist (account_id, blocked_ms, source) VALUES (?1, 1, 1)", [&X[..]]).unwrap();
    p.e.e.command(1, Command::SetSetting(api::Setting::ReadReceipts(false)));
    assert!(p.post_at(t + 60 * MIN) > 0);
    (p, keys, t + 61 * MIN)
}

/// The whole way: a mailbox holds the backup, R finds it, has it in the store and in memory, links
/// nobody and posts nothing until the search is over, and then does both.
#[test]
fn a_new_device_takes_the_backup_from_a_mailbox_and_posts_after_the_search() {
    let (mut p, keys, t) = owner("whole", 501);
    let (held, mk) = (held_at(&mut p, &keys), p.m.key().0);
    let mut r = R::new("whole", &mut p, t, 502);
    assert!(r.link_refused(), "from the start");
    assert_eq!(r.serve(7, &held), held.len() - 1);
    assert!(r.contacts().is_empty() && r.state().unwrap().chosen.is_none(), "an answer writes nothing");
    r.tick(t + 250);
    let e = r.events();
    assert_eq!(restored(&e), Some(1));
    assert!(e.contains(&Event::RestoreApplied { contacts: 1, left_out: 0, newer: false }));
    assert!(e.iter().any(|e| matches!(e, Event::ContactAdded { conv, .. } if *conv == ConvId(conv_of(&mk)))));
    let live = r.n.live();
    assert!(live.dev.blocked.contains(&X) && !live.read_receipts);
    assert_eq!(live.account.display_name, "Typed", "the name typed at the restore");
    let own = account::own_aks(&live.store, &live.account).unwrap();
    let mine = outbound::device_tag(&SecretBytes::from_array(*own.tag_key.expose_secret()), &live.account.device.device_id, t);
    assert!(live.router.listen_tags().contains(&mine), "the router listens for the new set");
    assert_eq!(r.contacts(), vec![mk]);
    assert_eq!(r.serve(7, &held), 0, "it isn't fetched again");
    // with a mailbox on a live link: nothing is posted meanwhile
    meets(&mut r, &mut p);
    assert_eq!(p.post_at(t + 3 * MIN) + p.post_at(t + SEARCH - 1), 0);
    std::mem::swap(&mut r.n, &mut p.e);
    assert!(r.link_refused() && r.state().is_some());
    r.events();
    std::mem::swap(&mut r.n, &mut p.e);
    let before = opened(&mut p, &keys);
    assert!(p.post_at(t + SEARCH) > 0, "then R posts");
    assert_eq!(p.heard().map(|h| h.post_ms), Some(t + SEARCH));
    let b = opened(&mut p, &keys);
    assert!(b.seq > before.seq && b.seq_device != before.seq_device, "above the post it came from");
    assert_eq!((b.blocks.iter().map(|x| x.account_id).collect::<Vec<_>>(), b.contacts.len()), (vec![X], 1));
    std::mem::swap(&mut r.n, &mut p.e);
    assert_eq!(ended(&r.events()), Some(true));
    assert!(r.state().is_none() && !r.link_refused());
    assert!(r.n.live().recovery_tags(t + SEARCH).is_empty(), "nobody is asked any more");
}

/// Nothing is written while a commit waits, and what was found isn't lost by it.
#[test]
fn what_is_found_while_a_commit_waits_goes_in_after_it() {
    let (mut p, keys, t) = owner("waits", 511);
    let held = held_at(&mut p, &keys);
    let mut r = R::new("waits", &mut p, t, 512);
    r.serve(7, &held);
    r.n.live().blocked = Some(Blocked::default());
    r.n.e.search_step(t + 250);
    assert!(r.contacts().is_empty() && r.state().unwrap().chosen.is_none());
    r.n.live().blocked = None;
    // a revocation's manifest that waits for its commit (R1)
    r.n.live().aks_held = true;
    r.n.e.search_step(t + 500);
    assert!(r.contacts().is_empty());
    r.n.e.search_step(t + SEARCH);
    assert!(r.state().is_some(), "nor does the search end over it");
    r.n.live().aks_held = false;
    r.n.e.search_step(t + SEARCH + 250);
    assert_eq!(r.contacts().len(), 1);
    assert!(r.state().is_none());
}

/// A stop before anything was found, and one after it: the search goes on to its first deadline.
#[test]
fn a_restart_goes_on_with_the_search() {
    let (mut p, keys, t) = owner("again", 521);
    let held = held_at(&mut p, &keys);
    let mut r = R::new("again", &mut p, t, 522);
    r.restart(t + MIN);
    assert!(r.link_refused());
    r.serve(7, &held);
    r.tick(t + MIN + 250);
    assert_eq!(restored(&r.events()), Some(1));
    r.restart(t + 2 * MIN);
    assert!(r.link_refused());
    assert_eq!((r.contacts().len(), r.serve(8, &held)), (1, held.len() - 1), "its memory is new");
    r.tick(t + 2 * MIN + 250);
    assert_eq!(restored(&r.events()), None, "the same blob changes nothing");
    let n = newer(&mut p, &keys, 1, |b| b.settings = vec![Setting::ReadReceipts(true)]);
    r.serve(9, &n);
    r.tick(t + 3 * MIN);
    assert!(r.events().iter().any(|e| matches!(e, Event::RestoreApplied { newer: true, .. })));
    assert!(r.n.live().read_receipts);
    r.tick(t + SEARCH - 1);
    assert!(r.state().is_some());
    r.restart(t + SEARCH + MIN);
    r.tick(t + SEARCH + MIN);
    assert_eq!(ended(&r.events()), Some(true), "found before the stop");
    assert!(r.state().is_none());
    r.restart(t + SEARCH + 2 * MIN);
    assert!(!r.link_refused() && r.n.live().search.is_none(), "over for good");
}

/// The user refuses to unlock: the blob waits, over a restart and past the deadline. Nobody is asked
/// twice, a newer one takes its place, and the next unlock puts it in.
#[test]
fn a_blob_waits_for_the_unlock() {
    let (mut p, keys, t) = owner("unlock", 531);
    let mk = p.m.key().0;
    let held = newer(&mut p, &keys, 1, needs_unlock);
    let two = newer(&mut p, &keys, 2, |b| {
        needs_unlock(b);
        b.blocks.push(BackupBlock { account_id: [0xEE; 32], blocked_ms: 1, source: 1 });
    });
    let mut r = R::new("unlock", &mut p, t, 532);
    r.user.says(false);
    r.serve(7, &held);
    r.tick(t + 250);
    assert_eq!((r.user.asked(), r.events().contains(&Event::RestoreWaitsForUnlock)), (1, true));
    r.serve(8, &two);
    r.tick(t + 500);
    assert_eq!((r.user.asked(), r.events().contains(&Event::RestoreWaitsForUnlock)), (0, false), "not again");
    assert!(r.contacts().is_empty() && r.state().unwrap().newer.is_some());
    r.tick(t + SEARCH + MIN);
    assert!(r.state().is_some() && ended(&r.events()).is_none(), "it doesn't end without the account's newest state");
    assert!(r.n.live().recovery_tags(r.now).is_empty(), "but nobody is asked any more");
    r.restart(t + SEARCH + 2 * MIN);
    r.tick(t + SEARCH + 2 * MIN);
    assert!(r.state().is_some() && r.contacts().is_empty());
    // a new device: the user is asked, and refuses
    assert!(r.link_refused());
    assert_eq!(r.user.asked(), 1);
    r.user.says(true);
    r.n.e.command(6, Command::ShowPhrase { auth: crate::api::Secret::new("any".into()) });
    assert_eq!(r.user.asked(), 1, "one unlock for both");
    let e = r.events();
    assert!(e.iter().any(|e| matches!(e, Event::Phrase(_))));
    assert_eq!((restored(&e), r.contacts()), (Some(2), vec![mk]));
    r.tick(r.now + 250);
    assert_eq!(ended(&r.events()), Some(true));
    assert!(r.state().is_none());
}

/// Asked for a new device, the user unlocks: the blob goes in, and once the time is over too the
/// device can be linked in the same step.
#[test]
fn asking_for_a_new_device_unlocks_and_is_never_locked_out() {
    let (mut p, keys, t) = owner("tolink", 541);
    let held = newer(&mut p, &keys, 1, needs_unlock);
    let mut r = R::new("tolink", &mut p, t, 542);
    r.user.says(false);
    r.serve(7, &held);
    r.tick(t + 250);
    r.user.says(true);
    assert!(r.link_refused(), "still looking");
    assert_eq!(r.contacts().len(), 1);
    // and with the deadline over
    let mut r = R::new("tolink", &mut p, t, 543);
    r.user.says(false);
    r.serve(7, &held);
    r.tick(t + 250);
    r.tick(t + SEARCH);
    assert!(r.link_refused());
    r.user.says(true);
    assert!(!r.link_refused() && r.state().is_none());
    assert_eq!(r.contacts().len(), 1);
    // at a start
    let mut r = R::new("tolink", &mut p, t, 544);
    r.user.says(false);
    r.serve(7, &held);
    r.tick(t + 250);
    r.user.says(true);
    r.restart(t + SEARCH + MIN);
    assert_eq!((r.contacts().len(), restored(&r.events())), (1, Some(1)));
    r.tick(r.now);
    assert!(r.state().is_none());
}

/// A blob in the store that can't go in although the slot is open doesn't keep the search for good.
#[test]
fn a_waiting_blob_that_cannot_go_in_is_dropped() {
    let (mut p, keys, t) = owner("broken", 551);
    let mut r = R::new("broken", &mut p, t, 552);
    let mut b = opened(&mut p, &keys);
    let twice = hp_wire::backup::AccountBackupV2::decode(&b.encode().unwrap()).unwrap().contacts.remove(0);
    b.contacts.push(twice);
    let rng = &mut TestRng::seeded(5);
    assert!(restore::keep_newer(&mut r.n.live().store, &b, rng).unwrap());
    r.user.says(false);
    r.restart(t + MIN);
    r.tick(t + SEARCH);
    assert!(r.link_refused());
    r.user.says(true);
    assert!(!r.link_refused());
    assert!(r.state().is_none() && r.contacts().is_empty());
}

/// Nothing is found, with the account's keys and without them (the unlock was refused at the start).
#[test]
fn a_search_that_finds_nothing_ends_too() {
    let (mut p, _, t) = owner("nothing", 561);
    for unlocked in [true, false] {
        let mut r = R::new("nothing", &mut p, t, 562);
        r.user.says(unlocked);
        r.restart(t + MIN);
        assert_eq!(r.n.live().recovery_tags(t + MIN).is_empty(), !unlocked);
        r.serve(7, &Held::new());
        r.tick(t + SEARCH - 1);
        assert!(r.link_refused());
        r.events();
        r.tick(t + SEARCH);
        assert_eq!(ended(&r.events()), Some(false));
        assert!(r.state().is_none() && !r.link_refused());
    }
}

/// The clock was a year ahead at the restore, and is right from then on: the search is a search long.
#[test]
fn a_clock_set_back_does_not_keep_the_search_for_good() {
    let (mut p, _, t) = owner("clock", 571);
    let year = 365 * 24 * 60 * MIN;
    let mut r = R::new("clock", &mut p, t + year, 572);
    r.tick(t);
    r.tick(t + SEARCH - 1);
    assert!(r.state().is_some());
    r.tick(t + SEARCH);
    assert!(r.state().is_none());
    let mut r = R::new("clock", &mut p, t + year, 573);
    r.restart(t);
    r.restart(t + SEARCH - MIN);
    r.tick(t + SEARCH);
    assert!(r.state().is_none(), "a start doesn't begin it anew");
}

/// An account of M4's: only a version 1 copy, at an anchor. Its blocks go in, and the search ends
/// and posts like any other.
#[test]
fn a_version_1_copy_goes_in_and_does_not_end_the_search() {
    let (mut p, keys, t) = owner("v1", 581);
    let mk = p.m.key().0;
    let copy = |week: u32, blocked: Vec<[u8; 32]>| -> Held {
        let tag = keys.tag(week);
        let plain = Backup { blocked, own_aks: vec![], contacts: vec![] }.encode().0;
        [(tag, keys.seal(&tag, &plain, &mut TestRng::seeded(3)))].into()
    };
    let wk = week_of(t);
    let mut r = R::new("v1", &mut p, t, 582);
    r.serve(7, &copy(wk - 1, vec![X]));
    r.tick(t + 250);
    assert_eq!(restored(&r.events()), Some(1));
    assert!(r.n.live().dev.blocked.contains(&X) && r.link_refused());
    r.tick(t + SEARCH);
    assert_eq!(ended(&r.events()), Some(true));
    assert!(r.state().is_none());

    // beside a blob: one from a later week blocks a contact that the blob has
    let held = held_at(&mut p, &keys);
    let mut r = R::new("v1", &mut p, t, 583);
    r.serve(7, &held);
    r.tick(t + 250);
    assert_eq!(r.contacts(), vec![mk]);
    r.events();
    r.serve(8, &copy(wk - 1, vec![mk]));
    r.tick(t + 500);
    assert_eq!((restored(&r.events()), r.contacts()), (None, vec![mk]), "an older copy says nothing");
    let next = t + 7 * 24 * 60 * MIN;
    let mut r = R::new("v1", &mut p, next, 584);
    r.serve(7, &held);
    r.serve(8, &copy(wk + 1, vec![mk]));
    r.tick(next + 250);
    r.tick(next + 500);
    let e = r.events();
    assert!(r.contacts().is_empty() && r.n.live().dev.blocked.contains(&mk));
    assert!(e.iter().any(|e| matches!(e, Event::BackupRestored { blocked: 1 })));
}

/// One mailbox offers pieces that open to nothing, and a week of them; the other is honest.
#[test]
fn a_lying_mailbox_beside_a_good_one() {
    let (mut p, keys, t) = owner("liar", 591);
    let held = held_at(&mut p, &keys);
    let mut bad = held.clone();
    for (_, v) in bad.iter_mut().filter(|(k, _)| **k != keys.piece_tag(week_of(t), 0)) {
        *v.last_mut().unwrap() ^= 1;
    }
    let mut r = R::new("liar", &mut p, t, 592);
    assert_eq!(r.serve(7, &bad), held.len() - 1);
    r.tick(t + 250);
    assert!(r.contacts().is_empty() && restored(&r.events()).is_none());
    r.serve(7, &bad);
    assert_eq!(r.serve(8, &held), held.len() - 1);
    r.tick(t + 500);
    assert_eq!((restored(&r.events()), r.contacts().len()), (Some(1), 1));
}

/// A newer blob no longer has a contact, and blocks another one's account: both go here, with their
/// sessions, and the app is told which. What the user set since stays.
#[test]
fn a_newer_blob_replaces_the_restore_in_memory_too() {
    let (mut p, keys, t) = owner("newer", 601);
    let mk = p.m.key().0;
    let one = held_at(&mut p, &keys);
    let gone = newer(&mut p, &keys, 1, |b| {
        b.contacts.clear();
        b.mailboxes.clear();
        b.blocks.clear();
    });
    let blocked = newer(&mut p, &keys, 1, |b| {
        b.contacts.clear();
        b.mailboxes.clear();
        b.blocks.push(BackupBlock { account_id: mk, blocked_ms: 1, source: 1 });
    });
    for (then, is_blocked) in [(gone, false), (blocked, true)] {
        let mut r = R::new("newer", &mut p, t, 602);
        r.serve(7, &one);
        r.tick(t + 250);
        // a session, as the pull would make it
        let k = p.e.live().dev.known.iter().find(|k| k.account == mk).unwrap().clone();
        let live = r.n.e.live.as_mut().unwrap();
        live.dev.known.push(k.clone());
        let evs = live.dev.setup(&k, None, t, &mut TestRng::seeded(9)).unwrap();
        live.emit_rows(&mk, evs);
        assert!(live.dev.sessions.iter().any(|s| s.peer_account == mk));
        r.n.e.command(1, Command::SetSetting(api::Setting::LinkPreviews(false)));
        r.events();
        r.serve(8, &then);
        assert!(r.n.live().out.iter().any(|x| x.to_account == Some(mk)));
        r.n.e.search_step(t + 500);
        assert!(!r.n.live().out.iter().any(|x| x.to_account == Some(mk)), "what was queued for it goes too");
        r.tick(t + 500);
        let e = r.events();
        assert!(e.contains(&Event::RestoreRemoved { conv: ConvId(conv_of(&mk)), display_name: "m".into(), blocked: is_blocked }) || e.iter().any(|e| matches!(e, Event::RestoreRemoved { blocked, .. } if *blocked == is_blocked)), "{e:?}");
        let live = r.n.live();
        assert!(live.contacts.is_empty() && live.dev.sessions.is_empty());
        assert_eq!((live.dev.blocked.contains(&mk), live.dev.blocked.contains(&X)), (is_blocked, is_blocked));
        assert!(!live.link_previews && !live.read_receipts);
    }
}

/// Two posts found within one tick, the older one last: the newer goes in, and the older never.
#[test]
fn the_newest_blob_of_a_tick_goes_in() {
    let (mut p, keys, t) = owner("newest", 651);
    let one = held_at(&mut p, &keys);
    let two = newer(&mut p, &keys, 1, |b| b.blocks.push(BackupBlock { account_id: [0xEE; 32], blocked_ms: 1, source: 1 }));
    let mut r = R::new("newest", &mut p, t, 652);
    r.serve(7, &two);
    r.serve(8, &one);
    r.tick(t + 250);
    assert_eq!(restored(&r.events()), Some(2));
}

/// The user refused the unlock at the start, so the search has no keys. Any later unlock gives it
/// them.
#[test]
fn a_start_without_the_unlock_searches_after_the_next() {
    let (mut p, keys, t) = owner("nokeys", 661);
    let held = held_at(&mut p, &keys);
    let mut r = R::new("nokeys", &mut p, t, 662);
    let live = r.n.live();
    (live.recovery, live.search) = (None, None);
    r.n.e.resume_search(None, t + 1);
    r.tick(t + 250);
    assert!(r.n.live().recovery_tags(t + 250).is_empty() && r.link_refused());
    r.n.e.command(6, Command::ShowPhrase { auth: crate::api::Secret::new("any".into()) });
    assert_eq!(r.serve(7, &held), held.len() - 1);
    r.tick(t + 500);
    assert_eq!(restored(&r.events()), Some(1));
}

/// A link that is down has no place any more: what still comes under its number is nobody's.
#[test]
fn a_link_that_went_down_is_forgotten() {
    let (mut p, keys, t) = owner("down", 671);
    let held = held_at(&mut p, &keys);
    let mut r = R::new("down", &mut p, t, 672);
    let live = r.n.live();
    let first = keys.piece_tag(week_of(t), 0);
    live.recovery_answer(7, &first, held.get(&first).map(Vec::as_slice), t);
    let asks = live.recovery_asks(t);
    assert_eq!((asks.len(), asks[0].1.len()), (1, held.len() - 1));
    r.n.down(7);
    for tag in &asks[0].1 {
        r.n.live().recovery_answer(7, tag, held.get(tag).map(Vec::as_slice), t);
    }
    r.tick(t + 250);
    assert!(r.contacts().is_empty() && restored(&r.events()).is_none());
}

/// What a backup blocks loses all it had here (M1a §8.5): a join under way, what is queued for it,
/// the devices a forward may name.
#[test]
fn a_block_from_a_backup_ends_what_was_under_way() {
    let (mut p, keys, t) = owner("ends", 621);
    let mk = p.m.key().0;
    let k = p.e.live().dev.known.iter().find(|k| k.account == mk).unwrap().clone();
    let mut r = R::new("ends", &mut p, t, 622);
    let live = r.n.live();
    live.store.conn().execute("INSERT INTO joining (inviter_account, link_sealed, reply_tag, state, created_ms) VALUES (?1, x'00', zeroblob(8), 2, 0)", [&mk[..]]).unwrap();
    live.resending.insert(mk);
    live.dev.link_devices.insert((mk, [1; 16]));
    live.dev.known.push(k.clone());
    let evs = live.dev.setup(&k, None, t, &mut TestRng::seeded(9)).unwrap();
    live.emit_rows(&mk, evs);
    assert!(live.out.iter().any(|x| x.to_account == Some(mk)));
    // a message that waits in the outbox, its bundle in the router (§5.3)
    let env = live.out.iter().find(|x| x.to_account == Some(mk)).unwrap().envelope;
    let b = crate::outbound::build(&env, [0xAB; 8], &crate::outbound::any_cover(), None, t + 86_400_000, POSTAGE_BITS_MSG, 3, &mut TestRng::seeded(4)).unwrap();
    live.store
        .conn()
        .execute("INSERT INTO outbox (envelope, to_account, created_ms, bundle, bundle_id) VALUES (?1, ?2, 1, ?3, ?4)", params![&env[..], &mk[..], b.encode().to_vec(), &b.bundle_id()[..]])
        .unwrap();
    let id = *b.bundle_id();
    live.router.step(RIn::Own { bundle: b, ack_secret: None }, t, &mut TestRng::seeded(5));
    assert!(live.router.holds(&id));
    let duty = hp_route::MailboxDuty {
        owner: mk,
        quota: 1 << 20,
        owner_tag_key: SecretBytes::from_array([1; 32]),
        prev_tag_keys: vec![],
        mbox_key: SecretBytes::from_array([2; 32]),
        owner_devices: vec![[3; 16]],
        serving: true,
    };
    live.router.step(RIn::SetDuties(vec![duty]), t, &mut TestRng::seeded(9));
    assert!(!live.router.duty_tags().is_empty());
    let tag = keys.tag(week_of(t));
    let plain = Backup { blocked: vec![mk], own_aks: vec![], contacts: vec![] }.encode().0;
    r.serve(7, &[(tag, keys.seal(&tag, &plain, &mut TestRng::seeded(3)))].into());
    r.n.e.search_step(t + 250);
    let live = r.n.live();
    assert!(live.dev.blocked.contains(&mk) && live.dev.sessions.is_empty());
    assert!(!live.out.iter().any(|x| x.to_account == Some(mk)), "nothing goes to it any more");
    assert!(!live.router.holds(&id) && account::waiting_rows(live.store.conn(), &mk).unwrap().rows.is_empty(), "nor what waited");
    assert!(live.resending.is_empty(), "the join is over");
    assert!(live.router.duty_tags().is_empty(), "nothing is kept for it");
    assert!(live.dev.link_devices.is_empty());
}

/// A newer blob has another choice of mailboxes and fewer settings: the mailbox that is no longer
/// one is told at once, and has R's new set; a setting that nobody made is the app's own again.
#[test]
fn a_mailbox_the_newer_blob_dropped_is_released() {
    let (mut p, keys, t) = owner("release", 631);
    let one = held_at(&mut p, &keys);
    let two = newer(&mut p, &keys, 1, |b| {
        assert_eq!(b.mailboxes.len(), 1);
        b.mailboxes.clear();
        b.settings.clear();
    });
    let ek = p.e.key().0;
    let mut r = R::new("release", &mut p, t, 632);
    r.serve(7, &one);
    r.tick(t + 250);
    assert!(!r.n.live().read_receipts);
    meets(&mut r, &mut p);
    let serves = |p: &mut Pair| p.m.live().store.conn().query_row("SELECT state FROM mailbox_duty WHERE owner = ?1", [&ek[..]], |r| r.get::<_, i64>(0)).unwrap() == 1;
    assert!(serves(&mut p));
    r.at(t + 500);
    std::mem::swap(&mut r.n, &mut p.e);
    r.serve(8, &two);
    r.n.e.search_step(t + 500);
    let live = r.n.live();
    assert!(live.read_receipts && live.link_previews);
    let v = account::own_aks(&live.store, &live.account).unwrap().aks_version;
    std::mem::swap(&mut r.n, &mut p.e);
    p.settle();
    assert!(!serves(&mut p));
    assert_eq!(account::current_aks(&p.m.live().store, &ek).unwrap().unwrap().aks_version, v);
}

/// The storage takes nothing: what was found is kept, tried again a little later, also after a
/// clock set back, and the search does not end over it.
#[test]
fn what_the_storage_refuses_is_tried_again() {
    let (mut p, keys, t) = owner("refuses", 641);
    let mut held = held_at(&mut p, &keys);
    let tag = keys.tag(week_of(t) - 1);
    let plain = Backup { blocked: vec![[0xCC; 32]], own_aks: vec![], contacts: vec![] }.encode().0;
    let copy: Held = [(tag, keys.seal(&tag, &plain, &mut TestRng::seeded(3)))].into();
    let refuses = |r: &mut R, on: bool| r.n.live().store.conn().execute_batch(&format!("PRAGMA query_only = {}", u8::from(on))).unwrap();
    let mut r = R::new("refuses", &mut p, t, 642);
    r.serve(7, &copy);
    refuses(&mut r, true);
    r.n.e.search_step(t + 250);
    r.serve(7, &held);
    r.n.e.search_step(t + 300);
    assert!(r.contacts().is_empty() && restored(&r.events()).is_none());
    r.n.e.search_step(t + 250 + AGAIN_MS);
    r.n.e.search_step(t + SEARCH);
    refuses(&mut r, false);
    assert!(r.state().is_some(), "it does not end over it");
    r.n.e.search_step(t + SEARCH + AGAIN_MS - 1);
    assert!(r.contacts().is_empty(), "not before its time");
    r.n.e.search_step(t + SEARCH + AGAIN_MS);
    assert_eq!(r.contacts().len(), 1);
    assert!(r.state().is_none());

    // the copy alone, and a clock set back an hour after the refusal
    held.clear();
    let mut r = R::new("refuses", &mut p, t, 643);
    r.serve(7, &copy);
    refuses(&mut r, true);
    r.n.e.search_step(t + 250);
    refuses(&mut r, false);
    let back = t - 60 * MIN;
    r.n.e.search_step(back);
    assert_eq!(restored(&r.events()), None);
    r.n.e.search_step(back + AGAIN_MS);
    assert_eq!(restored(&r.events()), Some(1));
}

/// The mailbox's side: the internet node learns of the held set within a tick, gets a piece by its
/// tag, and is told when the set moves to other tags or goes with its owner.
#[test]
fn a_mailbox_tells_the_internet_node_what_it_holds() {
    use hp_net::node::NetCmd;
    use hp_net::tagdir::Tag;
    let (mut p, keys, t) = owner("serve", 611);
    let held = held_at(&mut p, &keys);
    let told = |p: &mut Pair, now: u64| match p.m.live().kept_pieces(now) {
        Some(NetCmd::SetKept { tags, first }) => Some((tags.0, first.0)),
        None => None,
        _ => panic!(),
    };
    let first = vec![keys.piece_tag(week_of(t), 0)];
    assert_eq!(told(&mut p, t), Some((held.keys().copied().collect(), first.clone())));
    assert_eq!((told(&mut p, t + 2_000), told(&mut p, t + 2 * MIN)), (None, None), "once");
    let piece = |p: &mut Pair, tag: [u8; 8]| match p.m.live().piece_for((9, None), Tag(tag), t) {
        NetCmd::SendPiece { link: 9, ask: None, tag: x, piece } if x.0 == tag => piece.map(|s| s.0),
        _ => panic!(),
    };
    for (tag, bytes) in &held {
        assert_eq!(piece(&mut p, *tag).as_ref(), Some(bytes));
    }
    assert_eq!(piece(&mut p, [9; 8]), None);
    // another internet node knows nothing
    p.m.live().pieces.new_node();
    assert_eq!(told(&mut p, t + 2 * MIN + 1), Some((held.keys().copied().collect(), first)));
    // the week turns: the same post under other tags, told with the next tick
    let next = t + 7 * 24 * 60 * MIN;
    assert_eq!(told(&mut p, next), None);
    assert!(p.post_at(next) > 0);
    let (tags, first) = told(&mut p, next + 1).unwrap();
    assert_eq!((tags.len(), first), (held.len(), vec![keys.piece_tag(week_of(next), 0)]));
    // the owner is blocked: nothing is served, and in a minute nothing announced
    let ek = p.e.key().0;
    p.m.e.command(1, Command::Block { conv: ConvId(conv_of(&ek)) });
    assert_eq!(piece(&mut p, keys.piece_tag(week_of(next), 0)), None);
    assert_eq!(told(&mut p, next + 2), None);
    // also when the clock was set back meanwhile
    assert_eq!(told(&mut p, next - 60 * MIN), Some((vec![], vec![])));
    p.m.live().pieces.new_node();
    assert_eq!(told(&mut p, next + 2 * MIN), None, "nothing to say to a new node");
}

/// Files a set of somebody else's at mailbox M under `tags` (Mallory, M5a §6.3): an old one of
/// Mallory's own, now moved to these tags. It looks like a backup and opens to nothing. Its first
/// piece.
fn file_as(p: &mut Pair, by: u8, like: AccountBackupV2, tags: &[[u8; 8]], t: u64) -> Vec<u8> {
    let theirs = RecoveryKeys::derive(&SecretBytes::from_array([by; 32]));
    let set = build_post(&theirs, &[by; 32], like, &mut TestRng::seeded(by.into())).unwrap().pieces;
    let set: Vec<([u8; 8], Vec<u8>)> = set.iter().map(|(t, x)| (*t, x.encode().unwrap())).collect();
    assert_eq!(set.len(), tags.len());
    let (week, hold, old) = (week_of(t), t + 90 * 24 * 60 * MIN, t - 24 * 60 * MIN);
    let relay = p.m.live().store.relay();
    assert!(relay.store_set(&[by; 32], 1 << 20, week - 1, 5, &[by; 16], &set, old, hold).unwrap().0);
    assert_eq!(relay.retag_set(&[by; 32], 5, week - 1, week, tags, t, hold).unwrap().map(|h| h.week), Some(week));
    set[0].1.clone()
}

/// R searches at mailbox M on link `l`, with the questions as the internet node sends them and M's
/// own answers, until it has the backup. How long that took, and how many pieces.
fn search_at(r: &mut R, p: &mut Pair, l: u64) -> Option<(u64, usize)> {
    search_as(r, p, (l, None), |_, _| ())
}

/// The same as asker `who`, with `between` before each question.
fn search_as(r: &mut R, p: &mut Pair, who: (u64, Option<u32>), mut between: impl FnMut(&mut Pair, u64)) -> Option<(u64, usize)> {
    let l = who.0;
    use hp_net::node::NetCmd;
    let begun = r.now;
    p.m.live().link_node.insert(l, [1; 32]);
    let mut asks: Vec<[u8; 8]> = Vec::new();
    let mut pieces = 0;
    for sec in 0..SEARCH / 1_000 {
        let now = begun + sec * 1_000;
        r.at(now);
        asks.extend(r.n.live().recovery_asks(now).into_iter().flat_map(|(_, t)| t));
        if sec % 60 == 0 {
            let NetCmd::FetchRecovery { tags, first, busy } = r.n.live().recovery_round(now) else { panic!() };
            asks.extend(tags.0.iter().filter(|t| !(busy.contains(&l) && first.0.contains(t))));
        }
        while !asks.is_empty() {
            let t = asks.remove(0);
            between(p, now);
            let NetCmd::SendPiece { piece, .. } = p.m.live().piece_for(who, hp_net::tagdir::Tag(t), now) else { panic!() };
            pieces += usize::from(piece.is_some());
            r.n.live().recovery_answer(l, &t, piece.as_ref().map(|x| &x.0[..]), now);
            asks.extend(r.n.live().recovery_asks(now).into_iter().flat_map(|(_, t)| t));
        }
        r.tick(now);
        if !r.contacts().is_empty() {
            return Some((now - begun, pieces));
        }
    }
    None
}

/// Issue #1, 8129350510: M is E's mailbox, and so is Mallory, who knows E's tags therefore and is an
/// owner at M too. Mallory's old set lies under E's tags there, before E's own. E's new device has
/// its backup from M all the same.
#[test]
fn a_bad_mailbox_does_not_hide_the_backup_at_a_good_one() {
    let (mut p, keys, t) = owner("hide", 621);
    let n = held_at(&mut p, &keys).len();
    let tags = keys.piece_tags(week_of(t), n).unwrap();
    let like = opened(&mut p, &keys);
    let theirs = file_as(&mut p, 0x3A, like, &tags, t);
    assert_eq!(p.m.live().store.relay().piece_by_tag(&tags[0], t).unwrap(), Some(theirs), "it is the first there");
    let mut r = R::new("hide", &mut p, t, 622);
    let (ms, _) = search_at(&mut r, &mut p, 9).expect("found");
    assert!(ms <= 6_000, "{ms}");
    assert_eq!(restored(&r.events()), Some(1));
    p.m.down(9);
    assert_eq!(p.m.live().turns.links(), 0, "the link's turns go with it");
}

/// Mallory again, and M is behind a NAT, so all who ask it come on its anchor's link. Mallory's set at
/// M has its first piece under a tag of Mallory's own and the further ones under E's, and Mallory asks
/// for that first piece before each question of E's new device. The numbers that the anchor gives
/// them keep them apart; with one for both, the backup wouldn't be found.
#[test]
fn somebody_at_the_same_anchor_does_not_mix_a_set_into_the_backup() {
    for (apart, seed) in [(true, 623), (false, 626)] {
        let name = format!("apart-{apart}");
        let (mut p, keys, t) = owner(&name, seed);
        let n = held_at(&mut p, &keys).len();
        let mut tags = keys.piece_tags(week_of(t), n).unwrap();
        tags[0] = [0x4D; 8];
        let like = opened(&mut p, &keys);
        file_as(&mut p, 0x3A, like, &tags, t);
        let mut r = R::new(&name, &mut p, t, seed + 1);
        let mallory = (9, Some(if apart { 2 } else { 1 }));
        let found = search_as(&mut r, &mut p, (9, Some(1)), |p, now| {
            p.m.live().piece_for(mallory, hp_net::tagdir::Tag([0x4D; 8]), now);
        });
        assert_eq!(found.is_some(), apart, "{found:?}");
        assert!(found.is_none_or(|(ms, _)| ms <= 2_000), "{found:?}");
    }
}

/// Twelve owners at M do it together, each with another set: twelve tries.
#[test]
fn bad_mailboxes_together_cost_the_restore_a_try_each() {
    let (mut p, keys, t) = owner("many", 631);
    let n = held_at(&mut p, &keys).len();
    let tags = keys.piece_tags(week_of(t), n).unwrap();
    let like: Vec<_> = (0..12).map(|_| opened(&mut p, &keys)).collect();
    for (by, like) in (0x30..).zip(like) {
        file_as(&mut p, by, like, &tags, t);
    }
    let mut r = R::new("many", &mut p, t, 632);
    let (ms, pieces) = search_at(&mut r, &mut p, 9).expect("found");
    // 4 × 5 s, 4 × 10 s and 4 × 20 s
    assert!(ms <= 155_000, "{ms}");
    // each set once, and in the end the first pieces of all once more round, twice at most
    assert!((13 * n..=13 * n + 2 * 13 + n + 1).contains(&pieces), "{pieces} pieces of sets of {n}");
}

/// Mallory files the first piece under another week's tag and the further ones under this week's,
/// so that M can't tell by a tag alone whose piece is asked for.
#[test]
fn a_set_filed_across_the_weeks_does_not_hide_the_backup() {
    let (mut p, keys, t) = owner("across", 641);
    let n = held_at(&mut p, &keys).len();
    let week = week_of(t);
    let mine = keys.piece_tags(week, n).unwrap();
    // last week's is asked for before this week's; those of a set that took this week's place too
    let like: Vec<_> = (0..3).map(|_| opened(&mut p, &keys)).collect();
    for ((by, other), like) in [(0x3A, week - 1), (0x3B, week - 2), (0x3C, week)].into_iter().zip(like) {
        let mut tags = mine.clone();
        tags[0] = keys.piece_tag(other, 0);
        if other == week {
            tags.rotate_left(1);
        }
        file_as(&mut p, by, like, &tags, t);
    }
    let mut r = R::new("across", &mut p, t, 642);
    let (ms, _) = search_at(&mut r, &mut p, 9).expect("found");
    assert!(ms <= 60_000, "{ms}");
}
