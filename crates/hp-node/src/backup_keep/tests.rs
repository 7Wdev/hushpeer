use super::*;
use hp_crypto::test_rng::TestRng;
use hp_identity::Account;
use hp_platform::{InMemoryVault, NoAuth};
use hp_store::BucketKind;
use hp_wire::consts::{BACKUP_PIECES_MAX, BACKUP_PIECE_DATA_MAX};

const T0: u64 = 1_800_000_000_000;
const HOUR: u64 = 3_600_000;
const OWNER: Acc = [0xA; 32];
const D1: Dev = [1; 16];
const D2: Dev = [2; 16];
const Q: u64 = 100 << 20;

struct World {
    store: Store,
    k: Keeper,
    dir: std::path::PathBuf,
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn world(name: &str) -> World {
    let dir = std::env::temp_dir().join(format!("hp-node-keep-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut rng = TestRng::seeded(5);
    let (store, _) = Account::create(&dir, &mut InMemoryVault::new(&mut rng), &mut NoAuth, &mut rng, T0, "M").unwrap();
    World { store, k: Keeper::default(), dir }
}

fn tag(week: u32, i: u8) -> [u8; 8] {
    let mut t = [i; 8];
    t[..4].copy_from_slice(&week.to_be_bytes());
    t
}

/// The pieces of a blob of `n` pieces, each filled with `b`.
fn post(week: u32, b: u8, n: usize) -> Vec<MailboxBackup> {
    let sealed = vec![b; (n - 1) * BACKUP_PIECE_DATA_MAX + 10];
    BackupPiece::split(&sealed).unwrap().into_iter().enumerate().map(|(i, piece)| MailboxBackup { week, piece_tag: tag(week, i as u8), piece }).collect()
}

fn h(week: u32, post_ms: u64, count: u8) -> MailboxBackupHeld {
    MailboxBackupHeld { week, post_ms, count }
}

impl World {
    fn piece(&mut self, link: u64, d: &Dev, ms: u64, p: MailboxBackup, quota: Option<u64>, now: u64) -> Option<MailboxBackupHeld> {
        self.k.piece(&mut PieceSets(&mut self.store), link, (&OWNER, d), ms, p, quota, now).unwrap()
    }
    /// A whole post on link `link`: the one answer, which comes with its last piece.
    fn send(&mut self, link: u64, d: &Dev, ms: u64, ps: Vec<MailboxBackup>, now: u64) -> MailboxBackupHeld {
        let n = ps.len();
        let mut got: Vec<Option<MailboxBackupHeld>> = ps.into_iter().map(|p| self.piece(link, d, ms, p, Some(Q), now)).collect();
        let last = got.pop().unwrap();
        assert!(got.iter().all(Option::is_none), "no answer before the last of {n} pieces");
        last.expect("a whole post is answered")
    }
    fn retag(&mut self, ms: u64, from: u32, to: u32, n: u8, serving: bool, now: u64) -> MailboxBackupHeld {
        let r = MailboxBackupRetag { from_week: from, to_week: to, piece_tags: (0..n).map(|i| tag(to, i)).collect() };
        self.k.retag(&mut PieceSets(&mut self.store), &OWNER, ms, &r, serving, now).unwrap()
    }
    /// The blob a restorer gets under `week`'s tags.
    fn blob(&mut self, week: u32, now: u64) -> Option<Vec<u8>> {
        let p0 = self.store.relay().piece_by_tag(&tag(week, 0), now).unwrap()?;
        let n = BackupPiece::decode(&p0).unwrap().count;
        let ps: Vec<BackupPiece> = (0..n).filter_map(|i| Some(BackupPiece::decode(&self.store.relay().piece_by_tag(&tag(week, i), now).unwrap()?).unwrap())).collect();
        BackupPiece::join(&ps).ok()
    }
    fn filled(&mut self, week: u32) -> Option<u8> {
        self.blob(week, T0).map(|b| {
            assert!(b.iter().all(|x| *x == b[0]), "one post's pieces only");
            b[0]
        })
    }
}

#[test]
fn a_whole_post_is_filed_and_answered_and_a_part_of_one_changes_nothing() {
    let mut w = world("whole");
    let wk = week_of(T0);
    assert_eq!(w.send(1, &D1, T0, post(wk, 7, 3), T0), h(wk, T0, 3));
    assert_eq!(w.filled(wk), Some(7));
    // two of three pieces of a newer post, then the link goes: the held set stays whole
    for p in post(wk, 8, 3).into_iter().take(2) {
        assert_eq!(w.piece(1, &D1, T0 + HOUR, p, Some(Q), T0 + HOUR), None);
    }
    assert_eq!(w.filled(wk), Some(7));
    w.k.link_down(1);
    // the last piece alone, on the next link, makes no set of it
    assert_eq!(w.piece(2, &D1, T0 + HOUR, post(wk, 8, 3).remove(2), Some(Q), T0 + HOUR), None);
    assert_eq!(w.filled(wk), Some(7));
    // the whole of it does; fewer pieces than before leave none of the old ones
    assert_eq!(w.send(3, &D1, T0 + HOUR, post(wk, 8, 2), T0 + HOUR), h(wk, T0 + HOUR, 2));
    assert_eq!(w.filled(wk), Some(8));
    assert_eq!(w.store.relay().items(BucketKind::Recovery).unwrap().len(), 2);
    w.store.relay().check_invariant().unwrap();
}

#[test]
fn pieces_in_any_order_and_twice_make_one_set_and_two_devices_posts_never_mix() {
    let mut w = world("mix");
    let wk = week_of(T0);
    let (mut a, mut b) = (post(wk, 1, 3), post(wk, 2, 3));
    a.reverse();
    // both own devices post at the same moment, each on its link; pieces interleave
    assert_eq!(w.piece(1, &D1, T0, a.remove(0), Some(Q), T0), None);
    assert_eq!(w.piece(2, &D2, T0, b.remove(0), Some(Q), T0), None);
    assert_eq!(w.piece(1, &D1, T0, a[0].clone(), Some(Q), T0), None);
    assert_eq!(w.piece(1, &D1, T0, a.remove(0), Some(Q), T0), None, "a piece that comes twice counts once");
    assert_eq!(w.piece(2, &D2, T0, b.remove(0), Some(Q), T0), None);
    assert_eq!(w.piece(1, &D1, T0, a.remove(0), Some(Q), T0), Some(h(wk, T0, 3)));
    assert_eq!(w.filled(wk), Some(1));
    // the same time: the greater device id wins, whichever comes last
    assert_eq!(w.piece(2, &D2, T0, b.remove(0), Some(Q), T0), Some(h(wk, T0, 3)));
    assert_eq!(w.filled(wk), Some(2));
    assert_eq!(w.send(1, &D1, T0, post(wk, 1, 3), T0), h(wk, T0, 3));
    assert_eq!(w.filled(wk), Some(2));
}

/// Orch (7945543850): every whole post gets an answer, a refused one too, and it names what is
/// held. Refused ones are not kept while they come in.
#[test]
fn a_refused_post_is_answered_with_what_is_held() {
    let mut w = world("refused");
    let wk = week_of(T0);
    // not served: nothing is held, nothing is taken
    let ps = post(wk, 9, 2);
    assert_eq!(w.piece(1, &D1, T0, ps[0].clone(), None, T0), None);
    assert_eq!(w.k.kept(), 0);
    assert_eq!(w.piece(1, &D1, T0, ps[1].clone(), None, T0), Some(MailboxBackupHeld::NONE));
    assert_eq!(w.store.relay().items(BucketKind::Recovery).unwrap().len(), 0);
    let now = T0 + HOUR;
    let have = h(wk, now, 2);
    assert_eq!(w.send(1, &D2, now, post(wk, 1, 2), now), have);
    let week_ms = 7 * 24 * HOUR;
    for (what, ms, week) in [
        ("an older post", now - 1, wk),
        ("the same post again", now, wk),
        ("an older week", now + 1, wk - 1),
        ("a week two ahead of the clock", now + 1, wk + 2),
        ("a time two weeks ahead of the clock", now + 2 * week_ms, wk + 1),
        ("the last possible time", u64::MAX, wk + 1),
        ("no time", 0, wk + 1),
    ] {
        let mut ps = post(week, 5, 2);
        let last = ps.pop().unwrap();
        assert_eq!(w.piece(1, &D2, ms, ps.pop().unwrap(), Some(Q), now), None);
        assert_eq!(w.k.kept(), 0, "{what}: nothing of it is kept");
        assert_eq!(w.piece(1, &D2, ms, last, Some(Q), now), Some(have), "{what}");
        assert_eq!(w.filled(wk), Some(1), "{what}");
    }
    // over the quota: refused whole, and the held set stays
    let ps = post(wk, 6, 3);
    let got: Vec<_> = ps.into_iter().map(|p| w.piece(1, &D1, now + 1, p, Some(10_000), now)).collect();
    assert_eq!(got, vec![None, None, Some(have)]);
    assert_eq!(w.filled(wk), Some(1));
    // the duty ended while the post came in
    let ps = post(wk, 6, 2);
    assert_eq!(w.piece(1, &D1, now + 1, ps[0].clone(), Some(Q), now), None);
    assert_eq!(w.piece(1, &D1, now + 1, ps[1].clone(), None, now), Some(have));
    assert_eq!(w.filled(wk), Some(1));
    // one week ahead is taken (a clock a little fast at the turn of the week)
    assert_eq!(w.send(1, &D1, now + 2, post(wk + 1, 4, 2), now), h(wk + 1, now + 2, 2));
}

#[test]
fn a_week_long_over_is_refused_and_a_set_runs_out_after_its_hold() {
    let mut w = world("hold");
    let wk = week_of(T0);
    assert_eq!(w.send(1, &D1, T0, post(wk - 20, 3, 1), T0), MailboxBackupHeld::NONE, "its hold ended weeks ago");
    assert_eq!(w.send(1, &D1, T0, post(wk, 3, 1), T0), h(wk, T0, 1));
    let end = hold_until(wk);
    assert_eq!((week_of(end - RECOVERY_BACKUP_HOLD.as_millis() as u64 - 1), week_of(end - RECOVERY_BACKUP_HOLD.as_millis() as u64)), (wk, wk + 1), "90 days after the week ends");
    assert!(w.blob(wk, end - 1).is_some() && w.blob(wk, end).is_none());
    // a retag that comes after that finds nothing
    assert_eq!(w.retag(T0, wk, wk + 13, 1, true, end), MailboxBackupHeld::NONE);
}

/// Orch (7969634348, point 4): the retag names its post by its time, whichever own device made it.
#[test]
fn a_retag_moves_the_post_it_names_and_only_that() {
    let mut w = world("retag");
    let wk = week_of(T0);
    let next = T0 + 7 * 24 * HOUR;
    assert_eq!(w.retag(T0, wk, wk + 1, 2, true, next), MailboxBackupHeld::NONE, "a mailbox that lost its store says so");
    let have = w.send(1, &D1, T0, post(wk, 1, 2), T0);
    for (what, got) in [
        ("another post", w.retag(T0 + 1, wk, wk + 1, 2, true, next)),
        ("another count", w.retag(T0, wk, wk + 1, 3, true, next)),
        ("another week", w.retag(T0, wk - 1, wk + 1, 2, true, next)),
        ("a week two ahead", w.retag(T0, wk, wk + 3, 2, true, next)),
        ("not served any more", w.retag(T0, wk, wk + 1, 2, false, next)),
    ] {
        assert_eq!(got, have, "{what}");
        assert!(w.blob(wk, next).is_some() && w.blob(wk + 1, next).is_none(), "{what}");
    }
    let moved = h(wk + 1, T0, 2);
    assert_eq!(w.retag(T0, wk, wk + 1, 2, true, next), moved);
    assert!(w.blob(wk, next).is_none() && w.blob(wk + 1, next).is_some());
    // again (its answer was lost), and the full post again under the old week: still that set
    assert_eq!(w.retag(T0, wk, wk + 1, 2, true, next), moved);
    assert_eq!(w.send(1, &D1, T0, post(wk, 1, 2), next), moved);
    assert!(w.blob(wk + 1, next).is_some());
}

/// Orch (7969634348, point 3): at most 8 posts are put together at once; a further one is counted
/// and answered with what is held, and a place is free again when a link goes or a post is whole.
#[test]
fn a_ninth_post_at_once_is_not_kept_but_answered() {
    let mut w = world("eight");
    let wk = week_of(T0);
    let owner = |i: u64| [i as u8 + 0x20; 32];
    let first = |w: &mut World, link: u64| {
        let p = post(wk, link as u8, 2).remove(0);
        assert_eq!(w.k.piece(&mut PieceSets(&mut w.store), link, (&owner(link), &D1), T0, p, Some(Q), T0).unwrap(), None);
    };
    let last = |w: &mut World, link: u64| w.k.piece(&mut PieceSets(&mut w.store), link, (&owner(link), &D1), T0, post(wk, link as u8, 2).remove(1), Some(Q), T0).unwrap().unwrap();
    for l in 0..9 {
        first(&mut w, l);
    }
    assert_eq!(w.k.kept(), UNFINISHED_MAX);
    assert_eq!(last(&mut w, 8), MailboxBackupHeld::NONE, "the ninth is not taken");
    assert_eq!(last(&mut w, 0), h(wk, T0, 2), "the others are");
    w.k.link_down(1);
    first(&mut w, 8);
    first(&mut w, 9);
    assert_eq!(w.k.kept(), UNFINISHED_MAX);
    assert_eq!((last(&mut w, 8), last(&mut w, 9)), (h(wk, T0, 2), h(wk, T0, 2)));
}

/// Orch (8023138057, point 1): one owner on 8 links with a piece on each keeps nobody else out. Two
/// of its posts are kept, the newest ones, and each of the others is still answered when it's whole.
#[test]
fn one_owner_never_takes_the_places_of_the_others() {
    let mut w = world("one");
    let wk = week_of(T0);
    let mut ps: Vec<Vec<MailboxBackup>> = (0..8).map(|l| post(wk, l + 1, 2)).collect();
    for l in 0..8u64 {
        // each a post of its own, made a little later than the one before
        assert_eq!(w.piece(l, &D1, T0 + l, ps[l as usize].remove(0), Some(Q), T0), None);
        assert_eq!(w.k.kept(), (l as usize + 1).min(UNFINISHED_PER_OWNER));
    }
    let other = [0xB; 32];
    let p = post(wk, 0x77, 2);
    let got: Vec<_> = p.into_iter().map(|p| w.k.piece(&mut PieceSets(&mut w.store), 20, (&other, &D2), T0, p, Some(Q), T0).unwrap()).collect();
    assert_eq!(got, [None, Some(h(wk, T0, 2))], "another owner's post is stored");
    assert_eq!(w.piece(0, &D1, T0, ps[0].remove(0), Some(Q), T0), Some(MailboxBackupHeld::NONE), "one that gave its place up is answered");
    assert_eq!(w.piece(7, &D1, T0 + 7, ps[7].remove(0), Some(Q), T0), Some(h(wk, T0 + 7, 2)), "the newest is stored");
}

/// The same, point 1: with all places taken, a post that has had no new piece for a minute gives its
/// place up, the one that has been quiet for the longest first. A slow one that sends a piece every
/// 30 s keeps it, and a piece that has come before is no new one.
#[test]
fn a_quiet_post_gives_its_place_up_and_a_slow_one_keeps_it() {
    let mut w = world("quiet");
    let wk = week_of(T0);
    let owner = |i: u64| [i as u8 + 0x20; 32];
    let put = |w: &mut World, l: u64, i: usize, at: u64| w.k.piece(&mut PieceSets(&mut w.store), l, (&owner(l), &D1), T0, post(wk, l as u8, 5).remove(i), Some(Q), at).unwrap();
    for l in 0..8 {
        assert_eq!(put(&mut w, l, 0, T0 + l), None);
    }
    // number 0 is slow; number 1 sends the same piece again and again
    for (i, at) in [(1, 30_000), (2, 60_000)] {
        put(&mut w, 0, i, T0 + at);
        put(&mut w, 1, 0, T0 + at);
        for l in 2..8 {
            put(&mut w, l, i, T0 + at - 10 + l);
        }
    }
    // a ninth comes while only number 1 has been quiet for a minute
    assert_eq!(put(&mut w, 8, 0, T0 + 60_001), None);
    assert_eq!(w.k.kept(), UNFINISHED_MAX);
    // a tenth finds no quiet one
    assert_eq!(put(&mut w, 9, 0, T0 + 60_002), None);
    for (l, held) in [(0, true), (1, false), (2, true), (8, true), (9, false)] {
        let last: Vec<_> = (0..5).filter_map(|i| put(&mut w, l, i, T0 + 90_000)).collect();
        assert_eq!(last, [if held { h(wk, T0, 5) } else { MailboxBackupHeld::NONE }], "post {l}");
    }
}

/// Until the relay store has whole sets: a stop at any step of the change leaves the old set, the
/// new one, or none, never a mixture that is taken for a set.
#[test]
fn a_stop_while_a_set_is_filed_never_leaves_a_mixture_that_counts() {
    let mut w = world("stop");
    let wk = week_of(T0);
    w.send(1, &D1, T0, post(wk, 1, 3), T0);
    // the row is gone, and one piece of three was replaced: a stop in the middle of `store_set`
    let mut sets = PieceSets(&mut w.store);
    sets.write_row(&OWNER, None).unwrap();
    let p = post(wk, 2, 3).remove(1);
    sets.0.relay().store_piece(&OWNER, Q, wk, 1, &p.piece_tag, &p.piece.encode().unwrap(), T0, hold_until(wk)).unwrap();
    assert!(sets.held_set(&OWNER, T0).unwrap().is_none());
    assert_eq!(w.retag(T0, wk, wk + 1, 3, true, T0), MailboxBackupHeld::NONE);
    assert_eq!(w.send(1, &D1, T0 + 1, post(wk, 3, 2), T0), h(wk, T0 + 1, 2));
    assert_eq!(w.filled(wk), Some(3));
    // a stop between a retag's pieces and its row: the retag again finds them moved
    let tags = [tag(wk + 1, 0), tag(wk + 1, 1)];
    assert!(w.store.relay().retag_pieces(&OWNER, wk, wk + 1, &tags, hold_until(wk + 1)).unwrap());
    assert_eq!(w.retag(T0 + 1, wk, wk + 1, 2, true, T0), h(wk + 1, T0 + 1, 2));
    // the bucket went (a block): nothing is held, and the row goes too
    w.store.relay().drop_bucket(BucketKind::Recovery, &OWNER).unwrap();
    assert_eq!(w.retag(T0 + 1, wk + 1, wk + 2, 2, true, T0), MailboxBackupHeld::NONE);
    let rows: i64 = w.store.conn().query_row("SELECT count(*) FROM settings WHERE key LIKE 'mailbox_backup:%'", [], |r| r.get(0)).unwrap();
    assert_eq!(rows, 0);
}

#[test]
fn the_largest_backup_is_filed() {
    let mut w = world("largest");
    let wk = week_of(T0);
    let n = BACKUP_PIECES_MAX;
    assert_eq!(w.send(1, &D1, T0, post(wk, 1, n), T0), h(wk, T0, n as u8));
    assert_eq!(w.filled(wk), Some(1));
}
