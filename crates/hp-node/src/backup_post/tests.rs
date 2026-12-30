//! The posting against a stand-in for the mailbox driver: real stores and seals, mailboxes that
//! hold whole posts and confirm when told to.

use super::*;
use crate::engine::own_fixture::{linked, T0};
use hp_crypto::test_rng::TestRng;
use hp_identity::mailbox::plan;
use hp_identity::syncrepair::{RepairMemory, SyncHashKey};
use hp_identity::syncstore;
use hp_platform::{InMemoryVault, NoAuth};
use hp_wire::backup::AccountBackupV2;
use hp_wire::sync::{sync_kind, SyncBody, SyncOp};

const HOUR: u64 = 3_600_000;
const DAY: u64 = 24 * HOUR;
/// Past the start's delay.
const UP: u64 = START_DELAY_MS;

/// A whole post at a mailbox: its name, its week, its pieces.
type Held = (u64, u32, Vec<([u8; 8], BackupPiece)>);

/// One mailbox: whether it can be reached (its link), and what it holds.
#[derive(Default)]
struct Box1 {
    link: Option<u64>,
    refuses: bool,
    held: Option<Held>,
    got: Vec<HandOver>,
}

/// The mailboxes 1 to 5, by the first byte of their account.
#[derive(Default)]
struct Boxes(BTreeMap<u8, Box1>);

impl Mailboxes for Boxes {
    fn route(&self, m: &OwnMailbox) -> Option<u64> {
        self.0.get(&m.account_id[0])?.link
    }
    fn hand_over(&mut self, m: &OwnMailbox, h: HandOver) -> bool {
        let b = self.0.get_mut(&m.account_id[0]).unwrap();
        assert!(b.link.is_some(), "only over a route");
        if b.refuses {
            return false;
        }
        match &h {
            HandOver::Post { week, sent_ms, pieces } => {
                // the newest whole set stays
                if b.held.as_ref().is_none_or(|(s, w, _)| (*week, *sent_ms) > (*w, *s)) {
                    b.held = Some((*sent_ms, *week, pieces.clone()));
                }
            }
            HandOver::Retag { sent_ms, retag } => {
                if let Some((s, w, p)) = &mut b.held
                    && (*s, *w, p.len()) == (*sent_ms, retag.from_week, retag.piece_tags.len())
                {
                    *w = retag.to_week;
                    for (x, t) in p.iter_mut().zip(&retag.piece_tags) {
                        x.0 = *t;
                    }
                }
            }
        }
        b.got.push(h);
        true
    }
}

impl Boxes {
    fn link(&mut self, n: u8, link: Option<u64>) {
        self.0.entry(n).or_default().link = link;
    }
    fn got(&mut self, n: u8) -> Vec<HandOver> {
        std::mem::take(&mut self.0.get_mut(&n).unwrap().got)
    }
    /// What mailbox `n` would confirm.
    fn word(&self, n: u8) -> (u32, u64, u8) {
        let (s, w, p) = self.0[&n].held.as_ref().unwrap();
        (*w, *s, p.len() as u8)
    }
}

/// One own device with its poster.
struct D {
    store: Store,
    account: Account,
    p: Poster,
    keys: RecoveryKeys,
    hk: SyncHashKey,
    rng: TestRng,
    dir: std::path::PathBuf,
}

impl D {
    fn step(&mut self, now: u64, b: &mut Boxes) {
        self.p.step(&mut self.store, &self.account, Some(&self.keys), now, &mut self.rng, b).unwrap();
    }
    /// Mailbox `n` answers with what it holds; whether that is what it is to hold.
    fn confirm(&mut self, n: u8, b: &Boxes, now: u64) -> bool {
        self.p.answered(&mut self.store, &self.account, &[n; 32], b.word(n), now).unwrap()
    }
    /// Mailbox `n` answers that it holds nothing.
    fn none(&mut self, n: u8, now: u64) -> bool {
        self.p.answered(&mut self.store, &self.account, &[n; 32], (0, 0, 0), now).unwrap()
    }
    /// A stop and a start: only the store stays.
    fn restart(&mut self, now: u64) -> u64 {
        self.p = Poster::new();
        // the first step sets the start's delay
        self.step(now, &mut Boxes::default());
        now + UP
    }
    fn mailbox(&mut self, slot: u8, n: u8) {
        let held: Vec<(u8, [u8; 32])> = account::current_mailboxes(&self.store).unwrap().iter().map(|m| (m.slot, m.account_id)).collect();
        assert!(held.iter().all(|h| h.0 != slot));
        let mut want: Vec<[u8; 32]> = held.iter().map(|h| h.1).collect();
        want.push([n; 32]);
        account::apply_mailbox_plan(&mut self.store, &plan(&held, &want), T0, &mut self.rng).unwrap();
    }
    fn accept(&mut self) {
        self.store.conn().execute("UPDATE mailbox_own SET state = 2", []).unwrap();
        self.p.look();
    }
    fn block(&mut self, n: u8, at: u64) {
        syncstore::block_with_op(&mut self.store, Some(&self.hk), &self.account, &[n; 32], 1, at, &mut self.rng).unwrap();
        self.p.look();
    }
    fn ops(&self) -> Vec<(u32, u64)> {
        syncstore::backup_posts(self.store.conn()).unwrap().iter().filter(|p| p.id.device_id == self.account.device.device_id).map(|p| (p.week, p.posted_ms)).collect()
    }
    fn rows(&self, table: &str) -> i64 {
        self.store.conn().query_row(&format!("SELECT count(*) FROM {table}"), [], |r| r.get(0)).unwrap()
    }
    /// The blob mailbox `n` holds, opened as a restoring device would: by its tags.
    fn opened(&self, n: u8, b: &Boxes) -> AccountBackupV2 {
        let (_, week, pieces) = b.0[&n].held.as_ref().unwrap();
        let tags = self.keys.piece_tags(*week, pieces.len()).unwrap();
        assert_eq!(pieces.iter().map(|p| p.0).collect::<Vec<_>>(), tags, "under its week's tags");
        let sealed = BackupPiece::join(&pieces.iter().map(|p| p.1.clone()).collect::<Vec<_>>()).unwrap();
        let blob = AccountBackupV2::decode(&self.keys.open_v2(&self.account.account_id, &sealed).unwrap()).unwrap();
        assert!(blob.made_week <= *week, "a restore would discard it");
        blob
    }
    fn blocks_at(&self, n: u8, b: &Boxes) -> Vec<u8> {
        let mut v: Vec<u8> = self.opened(n, b).blocks.iter().map(|x| x.account_id[0]).collect();
        v.sort();
        v
    }
}

impl Drop for D {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn alone(name: &str, seed: u64) -> D {
    let dir = std::env::temp_dir().join(format!("hp-node-bp-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let mut rng = TestRng::seeded(seed);
    let mut vault = InMemoryVault::new(&mut rng);
    let (store, account) = Account::create(&dir, &mut vault, &mut NoAuth, &mut rng, T0, "E").unwrap();
    let root = account.root_seed(&store, &mut vault, &mut NoAuth).unwrap();
    D { store, account, p: Poster::new(), keys: RecoveryKeys::derive(&root), hk: SyncHashKey::derive(&root), rng, dir }
}

/// A device with the active mailboxes 1 to `n`, started, all in reach on link 10.
fn with_boxes(name: &str, seed: u64, n: u8) -> (D, Boxes, u64) {
    let mut d = alone(name, seed);
    let mut b = Boxes::default();
    for i in 1..=n {
        d.mailbox(i - 1, i);
        b.link(i, Some(10));
    }
    d.accept();
    let t = d.restart(T0);
    (d, b, t)
}

/// [`with_boxes`], its first post confirmed by all.
fn posted(name: &str, seed: u64, n: u8) -> (D, Boxes, u64) {
    let (mut d, mut b, t) = with_boxes(name, seed, n);
    d.step(t, &mut b);
    for i in 1..=n {
        assert!(d.confirm(i, &b, t));
        b.got(i);
    }
    d.step(t + 1, &mut b);
    assert_eq!((d.ops().len(), d.rows("backup_out"), d.rows("backup_mailbox")), (1, 1, i64::from(n)));
    (d, b, t)
}

#[test]
fn with_no_mailbox_nothing_is_posted_and_the_first_active_one_gets_a_post() {
    let mut d = alone("none", 1);
    let mut b = Boxes::default();
    b.link(1, Some(10));
    let t = d.restart(T0);
    for i in 0..100 {
        d.block(100 + i, t);
        d.step(t + u64::from(i) * HOUR, &mut b);
    }
    assert_eq!((d.ops().len(), d.rows("backup_out"), d.p.checks), (0, 0, 0));
    let t = t + 100 * HOUR;
    // asked only: still none
    d.mailbox(0, 1);
    d.p.look();
    d.step(t, &mut b);
    assert!(b.got(1).is_empty());
    d.accept();
    d.step(t + 1, &mut b);
    assert_eq!(d.blocks_at(1, &b).len(), 100);
    assert!(d.ops().is_empty(), "no word of it yet");
    assert!(d.confirm(1, &b, t + 2));
    assert_eq!(d.ops(), vec![(week_of(t + 1), t + 1)]);
}

#[test]
fn every_mailbox_gets_the_same_post_and_its_op_goes_out_at_the_first_confirmation() {
    let (mut d, mut b, t) = with_boxes("same", 2, 3);
    b.link(3, None);
    d.step(t, &mut b);
    let (one, two) = (b.got(1), b.got(2));
    assert_eq!(one.len(), 1);
    assert_eq!(one, two);
    let blob = d.opened(1, &b);
    assert_eq!(blob.seq_device, d.account.device.device_id);
    assert!(d.ops().is_empty());
    assert!(d.confirm(2, &b, t + 5));
    let op = syncstore::backup_posts(d.store.conn()).unwrap()[0];
    assert_eq!((op.id.counter, op.full), (blob.seq, Some((blob.seq, t))), "the blob's order is its op's id");
    // again on the same link: no. A second confirmation makes no second op
    d.step(t + 10, &mut b);
    assert!(d.confirm(1, &b, t + 10));
    d.step(t + 11, &mut b);
    assert!(b.got(1).is_empty() && b.got(2).is_empty());
    assert_eq!(d.ops().len(), 1);
    // the third comes into reach two days later and gets the same blob
    b.link(3, Some(33));
    d.step(t + 2 * DAY, &mut b);
    assert_eq!(b.got(3), one);
    assert_eq!(d.rows("backup_out"), 1);
    assert!(d.confirm(3, &b, t + 2 * DAY));
    d.step(t + 2 * DAY + 1, &mut b);
    assert_eq!((d.rows("backup_out"), d.rows("backup_mailbox")), (1, 3), "all have it: the blob stays for one that loses it");
}

#[test]
fn with_no_mailbox_in_reach_nothing_is_made_and_the_newest_contents_go_later() {
    let (mut d, mut b, t) = with_boxes("reach", 3, 1);
    b.link(1, None);
    d.block(9, t);
    d.step(t, &mut b);
    let c = syncstore::clock(d.store.conn()).unwrap().counter();
    d.block(10, t + HOUR);
    d.step(t + HOUR, &mut b);
    assert_eq!((d.rows("backup_out"), d.ops().len()), (0, 0));
    assert_eq!(syncstore::clock(d.store.conn()).unwrap().counter(), c + 1, "no id taken for a post");
    b.link(1, Some(4));
    d.step(t + 90 * 60_000, &mut b);
    assert_eq!(d.blocks_at(1, &b), vec![9, 10]);
}

#[test]
fn a_post_cut_off_by_a_lost_link_goes_again_on_the_next() {
    let (mut d, mut b, t) = with_boxes("again", 4, 2);
    b.0.get_mut(&2).unwrap().refuses = true;
    d.step(t, &mut b);
    // the first got a part only: it holds nothing and confirms nothing
    b.0.get_mut(&1).unwrap().held = None;
    let first = b.got(1);
    d.step(t + 1_000, &mut b);
    assert!(b.got(1).is_empty(), "not twice on one link");
    b.link(1, None);
    d.step(t + 2_000, &mut b);
    b.link(1, Some(11));
    b.0.get_mut(&2).unwrap().refuses = false;
    d.step(t + 3_000, &mut b);
    assert_eq!(b.got(1), first);
    assert_eq!(b.got(2), first, "what could not be handed over is offered again");
}

#[test]
fn a_stop_at_any_point_of_a_post_neither_loses_nor_doubles_it() {
    let (mut d, mut b, t) = with_boxes("stops", 5, 2);
    d.block(9, t);
    // made and handed to the first, no word yet
    b.link(2, None);
    d.step(t, &mut b);
    let first = b.got(1);
    let t = d.restart(t + 1);
    d.step(t, &mut b);
    assert_eq!(b.got(1), first, "the same blob, not a new one");
    assert!(d.ops().is_empty());
    assert!(d.confirm(1, &b, t));
    // stopped after the first word: the second still gets it, and no second op is made
    let t = d.restart(t + 1);
    b.link(2, Some(12));
    d.step(t, &mut b);
    assert!(b.got(1).is_empty());
    assert_eq!(b.got(2), first);
    assert!(d.confirm(2, &b, t));
    let t = d.restart(t + 1);
    d.step(t, &mut b);
    assert!(b.got(1).is_empty() && b.got(2).is_empty());
    assert_eq!((d.ops().len(), d.rows("backup_out")), (1, 1));
    // stopped before anything was made: the difference shows by itself, no mark needed
    d.store.conn().execute("INSERT INTO settings (key, value) VALUES ('read_receipts', x'00')", []).unwrap();
    let t = d.restart(t + 2 * HOUR);
    d.step(t, &mut b);
    assert_eq!(b.got(1).len(), 1);
}

#[test]
fn posts_are_a_batch_apart_and_the_last_holds_all() {
    let (mut d, mut b, t) = posted("batch", 6, 1);
    d.block(9, t + 1);
    for m in 1..60 {
        d.step(t + m * 60_000, &mut b);
    }
    assert!(b.got(1).is_empty(), "within the batch of the last post");
    d.block(10, t + 50 * 60_000);
    d.step(t + HOUR, &mut b);
    assert_eq!(b.got(1).len(), 1);
    assert_eq!(d.blocks_at(1, &b), vec![9, 10]);
    // also when the post under way was not confirmed: a change waits for its batch
    d.block(11, t + HOUR + 1);
    d.step(t + HOUR + 2, &mut b);
    assert!(b.got(1).is_empty());
    d.step(t + 2 * HOUR, &mut b);
    assert_eq!(b.got(1).len(), 1);
    assert_eq!(d.blocks_at(1, &b), vec![9, 10, 11]);
}

#[test]
fn an_unchanged_post_without_a_word_is_not_made_again() {
    let (mut d, mut b, t) = with_boxes("silent", 18, 1);
    d.step(t, &mut b);
    let first = b.got(1);
    for h in 1..20 {
        d.step(t + h * HOUR, &mut b);
    }
    assert!(b.got(1).is_empty());
    b.link(1, Some(77));
    d.step(t + 20 * HOUR, &mut b);
    assert_eq!(b.got(1), first, "the same one, on the next link");
}

#[test]
fn at_the_turn_of_a_week_a_post_about_to_be_made_saves_the_retag() {
    let (mut d, mut b, t) = posted("saves", 19, 1);
    let turn = week_start(week_of(t) + 1);
    d.block(9, turn - HOUR / 2);
    d.step(turn - HOUR / 2, &mut b);
    assert!(d.confirm(1, &b, turn - HOUR / 2));
    b.got(1);
    d.block(10, turn - 1_000);
    d.step(turn + 1_000, &mut b);
    assert!(b.got(1).is_empty(), "the change waits for its batch, and no retag goes before it");
    d.step(turn + HOUR / 2, &mut b);
    assert!(matches!(&b.got(1)[..], [HandOver::Post { week, .. }] if *week == week_of(turn)));
}

#[test]
fn a_clock_set_back_over_a_turn_gives_no_name_twice_and_the_week_of_the_name() {
    let (mut d, mut b, t) = with_boxes("back", 21, 1);
    let turn = week_start(week_of(t) + 1);
    d.p.look();
    d.step(turn + 2 * DAY, &mut b);
    let ahead = b.word(1).1;
    b.got(1);
    // the clock was ahead; the post it named has no word yet, and the contents changed
    d.block(9, turn - 2 * DAY);
    d.step(turn - 2 * DAY, &mut b);
    d.step(turn - 2 * DAY + UP, &mut b);
    assert!(matches!(&b.got(1)[..], [HandOver::Post { week, sent_ms, .. }] if (*week, *sent_ms) == (week_of(turn), ahead + 1)));
    assert_eq!(d.blocks_at(1, &b), vec![9]);
    assert!(d.confirm(1, &b, turn - 2 * DAY + UP));
    assert_eq!(d.ops(), vec![(week_of(turn), ahead + 1)], "and its op is taken");
}

#[test]
fn a_change_undone_after_its_post_left_is_posted_again() {
    let (mut d, mut b, t) = posted("undone", 7, 1);
    let t = t + 2 * HOUR;
    d.block(9, t);
    d.step(t, &mut b);
    assert_eq!(d.blocks_at(1, &b), vec![9]);
    // the mailbox holds it, but its word was lost; the contents are what the last op posted again
    syncstore::unblock_with_op(&mut d.store, Some(&d.hk), &d.account, &[9; 32], t + 1, &mut d.rng).unwrap();
    d.p.look();
    d.step(t + 2, &mut b);
    d.step(t + HOUR, &mut b);
    assert_eq!(d.blocks_at(1, &b), Vec::<u8>::new());
}

#[test]
fn a_change_made_while_a_post_is_under_way_is_the_next_post() {
    let (mut d, mut b, t) = with_boxes("during", 8, 1);
    d.step(t, &mut b);
    d.block(9, t + 1);
    assert!(d.confirm(1, &b, t + 2));
    b.got(1);
    d.step(t + 3, &mut b);
    assert!(b.got(1).is_empty());
    d.step(t + HOUR, &mut b);
    assert_eq!(d.blocks_at(1, &b), vec![9]);
}

#[test]
fn an_unchanged_backup_is_retagged_each_week_and_reposted_after_28_days() {
    let (mut d, mut b, t) = posted("retag", 9, 2);
    let week = week_of(t);
    let start = |w: u32| week_start(w);
    assert_eq!((week_of(start(week + 1)), week_of(start(week + 1) - 1)), (week + 1, week));
    d.step(start(week + 1) - 1, &mut b);
    assert!(b.got(1).is_empty());
    // the second mailbox is away at the first turn
    b.link(2, None);
    let at = start(week + 1) + HOUR;
    d.step(at, &mut b);
    assert!(matches!(&b.got(1)[..], [HandOver::Retag { retag, .. }] if (retag.from_week, retag.to_week) == (week, week + 1)));
    assert_eq!(d.ops(), vec![(week + 1, t)], "the full post's time");
    assert!(d.confirm(1, &b, at));
    assert_eq!(d.opened(1, &b).made_week, week);
    // a stop, then the next turn: each mailbox is moved from the week it is at
    let at = d.restart(start(week + 2) + HOUR);
    b.link(2, Some(20));
    d.step(at, &mut b);
    d.step(at + 1, &mut b);
    assert!(matches!(&b.got(1)[..], [HandOver::Retag { retag, .. }] if (retag.from_week, retag.to_week) == (week + 1, week + 2)));
    assert!(matches!(&b.got(2)[..], [HandOver::Retag { retag, .. }] if (retag.from_week, retag.to_week) == (week, week + 2)));
    for i in [1, 2] {
        assert!(d.confirm(i, &b, at + 2));
        d.opened(i, &b);
    }
    d.step(at + 3, &mut b);
    assert_eq!(d.rows("backup_retag"), 0);
    // 28 days after the full post, whatever was retagged since
    d.step(t + 28 * DAY - 1, &mut b);
    assert!(!b.got(1).iter().any(|h| matches!(h, HandOver::Post { .. })));
    d.step(t + 28 * DAY, &mut b);
    assert!(b.got(1).iter().any(|h| matches!(h, HandOver::Post { .. })));
}

#[test]
fn a_mailbox_reached_a_week_late_gets_the_post_under_the_new_week() {
    let (mut d, mut b, t) = with_boxes("late", 10, 2);
    b.link(2, None);
    d.step(t, &mut b);
    assert!(d.confirm(1, &b, t));
    let turn = week_start(week_of(t) + 1) + HOUR;
    d.step(turn, &mut b);
    assert!(d.confirm(1, &b, turn));
    b.link(2, Some(5));
    d.step(turn + DAY, &mut b);
    assert!(matches!(&b.got(2)[..], [HandOver::Post { week, sent_ms, .. }] if (*week, *sent_ms) == (week_of(turn), t)));
    d.opened(2, &b);
    assert!(d.confirm(2, &b, turn + DAY));
}

#[test]
fn a_post_without_a_word_at_the_turn_of_a_week_is_made_new() {
    let (mut d, mut b, t) = with_boxes("turn", 11, 1);
    let turn = week_start(week_of(t) + 1);
    d.p.look();
    d.step(turn - 10, &mut b);
    assert_eq!(b.got(1).len(), 1);
    d.p.look();
    d.step(turn + 5, &mut b);
    d.step(turn - 10 + HOUR, &mut b);
    assert!(matches!(&b.got(1)[..], [HandOver::Post { week, .. }] if *week == week_of(turn)));
    assert!(d.confirm(1, &b, turn + HOUR));
    assert_eq!(d.ops(), vec![(week_of(turn), turn - 10 + HOUR)]);
}

#[test]
fn only_a_mailbox_and_only_the_post_it_was_given_counts() {
    let (mut d, mut b, t) = with_boxes("word", 12, 2);
    d.step(t, &mut b);
    let (w, s, n) = b.word(1);
    let say = |d: &mut D, who: u8, c: (u32, u64, u8)| d.p.answered(&mut d.store, &d.account, &[who; 32], c, t).unwrap();
    for (who, c) in [(7, (w, s, n)), (1, (w + 1, s, n)), (1, (w, s + 1, n)), (1, (w, s, n + 1)), (1, (w, s, 0))] {
        assert!(!say(&mut d, who, c), "{who} {c:?}");
    }
    assert!(d.ops().is_empty());
    // a mailbox blocked while the post was on its way is none any more, and holds up nobody
    d.block(2, t + 1);
    assert!(!say(&mut d, 2, (w, s, n)));
    assert!(say(&mut d, 1, (w, s, n)));
    b.got(2);
    d.step(t + HOUR, &mut b);
    assert!(b.got(2).is_empty());
    assert_eq!(d.blocks_at(1, &b), vec![2]);
    assert!(d.confirm(1, &b, t + HOUR));
    d.step(t + HOUR + 1, &mut b);
    assert_eq!((d.rows("backup_out"), d.rows("backup_mailbox")), (1, 1));
}

#[test]
fn what_a_former_mailbox_confirmed_is_forgotten() {
    let (mut d, mut b, t) = posted("former", 22, 2);
    d.block(2, t + HOUR);
    d.step(t + HOUR, &mut b);
    assert!(d.confirm(1, &b, t + HOUR));
    d.step(t + HOUR + 1, &mut b);
    assert_eq!(d.rows("backup_mailbox"), 1);
}

#[test]
fn a_mailbox_that_never_answers_holds_up_nobody() {
    let (mut d, mut b, mut t) = with_boxes("never", 13, 2);
    b.0.get_mut(&2).unwrap().refuses = true;
    for i in 0..5u8 {
        d.block(100 + i, t);
        d.step(t, &mut b);
        assert_eq!(d.blocks_at(1, &b).len(), usize::from(i) + 1);
        assert!(d.confirm(1, &b, t));
        t += HOUR;
    }
    assert_eq!(d.rows("backup_out"), 1, "one blob waits for it, the last");
}

#[test]
fn nothing_is_posted_while_a_restore_searches_nor_without_the_keys() {
    let (mut d, mut b, t) = with_boxes("search", 14, 1);
    d.store.conn().execute("INSERT INTO restore_state (id, deadline_ms) VALUES (1, ?1)", [(t + HOUR) as i64]).unwrap();
    d.p.look();
    d.step(t, &mut b);
    assert!(b.got(1).is_empty());
    restore::end_search(&mut d.store, t + 1, &mut d.rng).unwrap();
    d.p.look();
    d.p.step(&mut d.store, &d.account, None, t + 1, &mut d.rng, &mut b).unwrap();
    assert!(b.got(1).is_empty(), "the account slot was not unlocked yet");
    d.step(t + 2, &mut b);
    assert_eq!(b.got(1).len(), 1);
    assert!(d.opened(1, &b).seq > t / 1000, "above the lost device's posts");
}

#[test]
fn the_contents_are_read_after_the_start_and_then_only_when_asked_or_once_a_batch() {
    let (mut d, mut b, _) = posted("cost", 15, 1);
    d.p = Poster::new();
    let t = T0 + 10 * DAY;
    let mut now = t;
    while now < t + START_DELAY_MS {
        d.step(now, &mut b);
        now += 1_000;
    }
    assert_eq!(d.p.checks, 0, "the app is usable first");
    d.step(now, &mut b);
    assert_eq!(d.p.checks, 1);
    let from = now;
    while now < from + 3 * HOUR {
        now += 1_000;
        d.step(now, &mut b);
    }
    assert_eq!(d.p.checks, 4, "once per batch");
    d.p.look();
    d.step(now + 1, &mut b);
    assert_eq!(d.p.checks, 5);
}

#[test]
fn a_clock_set_back_does_not_stop_the_posts() {
    let (mut d, mut b, t) = posted("clock", 16, 1);
    let far = t + 400 * DAY;
    d.block(9, far);
    d.step(far, &mut b);
    assert!(d.confirm(1, &b, far));
    b.got(1);
    b.0.get_mut(&1).unwrap().held = None;
    d.block(10, t + 3 * HOUR);
    d.step(t + 3 * HOUR, &mut b);
    d.step(t + 3 * HOUR + UP, &mut b);
    assert_eq!(d.blocks_at(1, &b), vec![9, 10]);
    assert!(d.confirm(1, &b, t + 4 * HOUR));
    assert_eq!(d.ops()[0].0, week_of(t));
}

// ----------------------------------------------- a mailbox that holds another set, or none

/// A word about a post that the mailbox was not given yet, as a late one from before a restart,
/// does not put the post off.
#[test]
fn an_answer_to_nothing_changes_nothing() {
    let (mut d, mut b, t) = with_boxes("unasked", 49, 2);
    b.link(2, None);
    d.step(t, &mut b);
    assert!(!d.none(2, t));
    assert!(!d.p.answered(&mut d.store, &d.account, &[2; 32], (week_of(t), t + HOUR, 3), t).unwrap());
    b.link(2, Some(20));
    d.step(t + 1, &mut b);
    assert_eq!(whole(&b.got(2)).0, t, "at once, under its own time");
}

/// The name and the data of the one whole post in `got`.
fn whole(got: &[HandOver]) -> (u64, u32, Vec<BackupPiece>) {
    match got {
        [HandOver::Post { week, sent_ms, pieces }] => (*sent_ms, *week, pieces.iter().map(|p| p.1.clone()).collect()),
        other => panic!("not one whole post: {} hand-overs", other.len()),
    }
}

/// Mailbox `n` holds a set of another own device, called `sent_ms`, under that time's week.
fn holds(b: &mut Boxes, n: u8, sent_ms: u64) {
    let piece = BackupPiece::split(&[7; 10]).unwrap().remove(0);
    b.0.get_mut(&n).unwrap().held = Some((sent_ms, week_of(sent_ms), vec![([9; 8], piece)]));
}

#[test]
fn a_refused_post_goes_again_a_batch_later_and_not_with_every_link() {
    let (mut d, mut b, t) = with_boxes("refused", 40, 1);
    d.step(t, &mut b);
    let first = b.got(1);
    b.0.get_mut(&1).unwrap().held = None;
    assert!(!d.none(1, t + 5));
    for i in 0..50 {
        b.link(1, Some(100 + i));
        d.step(t + 6 + i * 60_000, &mut b);
    }
    d.step(t + 4 + HOUR, &mut b);
    assert!(b.got(1).is_empty(), "within the batch");
    // on the link it went over before too
    d.step(t + 5 + HOUR, &mut b);
    assert_eq!(b.got(1), first, "the same blob under the same name");
    assert!(d.ops().is_empty(), "no mailbox has it, so no op");
    assert!(d.confirm(1, &b, t + 6 + HOUR));
    assert_eq!(d.ops(), vec![(week_of(t), t)]);
    // a newer post does not wait for the refusal of an older one
    let t = t + 3 * HOUR;
    d.block(9, t);
    d.step(t, &mut b);
    b.got(1);
    assert!(!d.none(1, t + HOUR - 1));
    d.block(10, t + 1);
    d.step(t + HOUR, &mut b);
    assert_eq!(b.got(1).len(), 1);
    assert_eq!(d.blocks_at(1, &b), vec![9, 10]);
}

#[test]
fn a_mailbox_that_lost_the_post_gets_the_whole_of_it_when_it_refuses_the_retag() {
    let (mut d, mut b, t) = with_boxes("lost", 41, 2);
    d.step(t, &mut b);
    let blob = whole(&b.got(1)).2;
    assert!(d.confirm(1, &b, t) && d.confirm(2, &b, t));
    b.got(2);
    d.step(t + 1, &mut b);
    let at = d.restart(week_start(week_of(t) + 1) + HOUR);
    b.0.get_mut(&1).unwrap().held = None;
    d.step(at, &mut b);
    assert!(matches!((&b.got(1)[..], &b.got(2)[..]), ([HandOver::Retag { .. }], [HandOver::Retag { .. }])));
    assert!(d.confirm(2, &b, at) && !d.none(1, at));
    d.step(at + 1, &mut b);
    assert_eq!(whole(&b.got(1)), (t, week_of(t) + 1, blob), "at once, on the same link");
    assert_eq!(d.ops().len(), 1, "no new post for the others");
    // it cannot take that either: the next try is a batch later
    assert!(!d.none(1, at + 2));
    d.step(at + HOUR, &mut b);
    assert!(b.got(1).is_empty());
    d.step(at + 2 + HOUR, &mut b);
    b.got(1);
    assert!(d.confirm(1, &b, at + 2 + HOUR));
    // a second device of the mailbox that has nothing does not undo what the first one holds
    assert!(!d.none(1, at + 3 + HOUR));
    d.step(at + 3 * HOUR, &mut b);
    assert!(b.got(1).is_empty() && b.got(2).is_empty());
    assert_eq!(d.rows("backup_mailbox"), 2);
}

#[test]
fn a_mailbox_whose_set_is_under_another_week_is_retagged_from_that_one() {
    let (mut d, mut b, _) = posted("behind", 42, 1);
    let (w, _, _) = b.word(1);
    let turn = |k: u32| week_start(w + k) + HOUR;
    // it says that it moved the set, and at the next turn it still has it under the first week
    d.step(turn(1), &mut b);
    assert!(d.confirm(1, &b, turn(1)));
    d.step(turn(1) + 1, &mut b);
    b.got(1);
    b.0.get_mut(&1).unwrap().held.as_mut().unwrap().1 = w;
    d.step(turn(2), &mut b);
    assert!(matches!(&b.got(1)[..], [HandOver::Retag { retag, .. }] if retag.from_week == w + 1));
    assert!(!d.confirm(1, &b, turn(2)));
    assert_eq!(d.rows("backup_mailbox"), 1, "it holds the post, but not under this week");
    d.step(turn(2) + 1, &mut b);
    assert!(matches!(&b.got(1)[..], [HandOver::Retag { retag, .. }] if (retag.from_week, retag.to_week) == (w, w + 2)));
    assert!(d.confirm(1, &b, turn(2) + 1));
    d.opened(1, &b);
    d.step(turn(2) + 2, &mut b);
    assert_eq!(d.rows("backup_retag"), 0);
}

/// Orch's clock rule (8023138057): another own device whose clock runs fast posted to mailbox 1
/// alone. This one's post goes there under the name after that, and nowhere else.
#[test]
fn a_post_behind_a_set_from_a_fast_clock_takes_the_name_after_it() {
    // in this week, and in the next one
    for (seed, ahead) in [(43, DAY), (44, 5 * DAY)] {
        let (mut d, mut b, t) = with_boxes("fast", seed, 2);
        let fast = t + ahead;
        holds(&mut b, 1, fast);
        d.step(t, &mut b);
        let (one, two) = (whole(&b.got(1)), whole(&b.got(2)));
        assert_eq!((one.0, one.1), (t, week_of(t)), "nothing is known of the set yet");
        assert_eq!(one, two);
        assert!(!d.confirm(1, &b, t + 1));
        d.step(t + 1, &mut b);
        assert_eq!(whole(&b.got(1)), (fast + 1, week_of(fast), one.2.clone()), "the same blob, at once");
        assert!(b.got(2).is_empty());
        assert!(d.confirm(1, &b, t + 2), "it holds it now");
        d.opened(1, &b);
        // the other own devices hear the post's own time, not the one the mailbox made it take
        assert_eq!(d.ops(), vec![(week_of(t), t)]);
        assert!(d.confirm(2, &b, t + 2));
        assert_eq!(d.ops().len(), 1);
        // a stop, and the next two weeks: the retag names the set as the mailbox knows it
        let mut t2 = d.restart(week_start(week_of(t) + 1) + HOUR);
        for _ in 0..2 {
            d.step(t2, &mut b);
            for n in [1, 2] {
                let name = if n == 1 { fast + 1 } else { t };
                let got = b.got(n);
                let moved = matches!(&got[..], [HandOver::Retag { sent_ms, .. }] if *sent_ms == name);
                assert!(moved || (got.is_empty() && b.word(n).0 == week_of(t2)), "mailbox {n}");
                if moved {
                    assert!(d.confirm(n, &b, t2));
                }
                assert_eq!((b.word(n).0, b.word(n).1), (week_of(t2), name));
                d.opened(n, &b);
            }
            t2 += WEEK_MS;
        }
    }
}

/// While the set from the future stands there, the next post goes under a name above it at once,
/// not first under its own for nothing. Once the clock is past it, posts have their own names.
#[test]
fn the_next_post_knows_the_name_the_mailbox_holds() {
    let (mut d, mut b, t) = with_boxes("next", 45, 1);
    let fast = t + 6 * HOUR;
    holds(&mut b, 1, fast);
    d.step(t, &mut b);
    assert!(!d.confirm(1, &b, t));
    d.step(t + 1, &mut b);
    assert!(d.confirm(1, &b, t + 1));
    d.step(t + 2, &mut b);
    b.got(1);
    let t1 = d.restart(t + 2 * HOUR);
    d.block(9, t1);
    d.step(t1, &mut b);
    assert_eq!(whole(&b.got(1)).0, fast + 2);
    assert!(d.confirm(1, &b, t1));
    assert_eq!((d.blocks_at(1, &b), d.ops()), (vec![9], vec![(week_of(t), t1)]));
    let t2 = fast + HOUR;
    d.block(10, t2);
    d.step(t2, &mut b);
    assert_eq!(whole(&b.got(1)).0, t2);
}

/// The held time is at most a week ahead of the own clock, or there is no name after it that the
/// mailbox would take: then the post waits under its own.
#[test]
fn no_name_goes_more_than_a_week_ahead() {
    let (mut d, mut b, t) = with_boxes("far", 46, 1);
    holds(&mut b, 1, t + WEEK_MS + 2);
    d.step(t, &mut b);
    b.got(1);
    assert!(!d.confirm(1, &b, t + 1));
    d.step(t + 2, &mut b);
    assert!(b.got(1).is_empty(), "not at once");
    // an hour later the set is less than a week ahead
    d.step(t + 1 + HOUR, &mut b);
    assert_eq!(whole(&b.got(1)).0, t + WEEK_MS + 3);
    // the bounds one by one: the time, the week, and a name that would fall into a week too far
    let n = |sent_ms, week| Name { sent_ms, week };
    let (now, w) = (week_start(100) + DAY, 100);
    let own = n(now, w);
    assert_eq!(name_above(own, None, now), own);
    assert_eq!(name_above(own, Some(n(now - 1, w)), now), own, "a lower set keeps nothing out");
    assert_eq!(name_above(own, Some(n(now + WEEK_MS + 1, w + 1)), now), own);
    assert_eq!(name_above(own, Some(n(now + WEEK_MS, w + 1)), now), n(now + WEEK_MS + 1, w + 1));
    assert_eq!(name_above(own, Some(n(now + DAY, w + 2)), now), own);
    assert_eq!(name_above(own, Some(n(now - DAY, w + 1)), now), n(now, w + 1), "a set moved to the next week");
    let end = week_start(101) - 1;
    assert_eq!(name_above(n(end, w), Some(n(end + WEEK_MS, w + 1)), end), n(end, w));
}

/// A set that is not from the future is another own device's, whose op is still on its way: this
/// device's post does not take its place at once.
#[test]
fn a_newer_post_of_another_device_gets_the_time_to_be_heard_of() {
    let (mut d, mut b, t) = with_boxes("race", 47, 1);
    d.step(t, &mut b);
    b.got(1);
    holds(&mut b, 1, t + 3);
    assert!(!d.confirm(1, &b, t + 10));
    b.link(1, Some(11));
    d.step(t + 11, &mut b);
    d.step(t + HOUR, &mut b);
    assert!(b.got(1).is_empty());
    // nothing was heard: this device's state is the newest it knows of
    d.step(t + 10 + HOUR, &mut b);
    assert_eq!(whole(&b.got(1)).0, t + 10 + HOUR);
    // the same name on the next link
    b.link(1, Some(12));
    d.step(t + 20 + HOUR, &mut b);
    assert_eq!(whole(&b.got(1)).0, t + 10 + HOUR);
    assert!(d.confirm(1, &b, t + 20 + HOUR));
}

/// A mailbox that lies about what it holds gets the post twice an hour at most, whatever it says,
/// and moves nobody else's name.
#[test]
fn no_answer_drives_a_loop() {
    let (mut d, mut b, t) = with_boxes("liar", 48, 2);
    d.step(t, &mut b);
    assert!(d.confirm(2, &b, t));
    let mut whole_posts = b.got(1).len();
    for i in 1..1_000u64 {
        let now = t + i * 3_000;
        if i % 3 == 0 {
            d.none(1, now);
        } else {
            d.p.answered(&mut d.store, &d.account, &[1; 32], (week_of(now), now + i * 1_000, 3), now).unwrap();
        }
        d.step(now, &mut b);
        whole_posts += b.got(1).len();
    }
    assert_eq!(whole_posts, 2, "in 50 minutes");
    // the week turns, and it says another week each time: at most two retags
    let at = week_start(week_of(t) + 1) + 2 * HOUR;
    b.got(2);
    d.step(at, &mut b);
    assert!(d.confirm(2, &b, at));
    b.got(1);
    b.got(2);
    let (_, s, n) = b.word(2);
    for i in 1..1_000u64 {
        let now = at + i * 3_000;
        d.p.answered(&mut d.store, &d.account, &[1; 32], (week_of(t) - (i % 5) as u32, s, n), now).unwrap();
        d.step(now, &mut b);
    }
    assert!(b.got(1).len() <= 2);
    assert!(b.got(2).is_empty());
    assert_eq!(b.word(2).1, t);
}

// ------------------------------------------------------------------------- two own devices

/// E and N, linked, each with mailbox 1 active; the lower `device_id` has rank 1.
fn two(name: &str, seed: u64) -> (D, D) {
    let o = linked(name, seed);
    let mut vault = o.vault_e;
    let root = o.e.root_seed(&o.store_e, &mut vault, &mut NoAuth).unwrap();
    let [de, dn] = o.dirs;
    let d = |store, account, dir, s| D { store, account, p: Poster::new(), keys: RecoveryKeys::derive(&root), hk: SyncHashKey::derive(&root), rng: TestRng::seeded(s), dir };
    let (mut e, mut n) = (d(o.store_e, o.e, de, seed + 7), d(o.store_n, o.n, dn, seed + 8));
    for x in [&mut e, &mut n] {
        x.mailbox(0, 1);
        x.accept();
        // the mailbox's key reaches the other device by an op of 6d's: here it is explained
        let now = posting::digests(&x.store, &x.account).unwrap();
        x.store.conn().execute("UPDATE backup_state SET seen_user = ?1", [&now.user[..]]).unwrap();
        assert_eq!(x.restart(T0), T0 + UP);
    }
    (e, n)
}

/// `a`'s waiting ops reach `b`, as the repair hears a batch.
fn sync(a: &mut D, b: &mut D, now: u64) {
    let (from, to) = (a.account.device.device_id, b.account.device.device_id);
    let ops: Vec<SyncOp> = syncstore::waiting(&a.store, &to).unwrap().into_iter().filter_map(|w| w.op).collect();
    a.store.conn().execute("DELETE FROM sync_pending WHERE to_device = ?1", [&to[..]]).unwrap();
    let before = posting::digests(&b.store, &b.account).unwrap();
    let own = OwnDevices::load(&b.store, &b.account).unwrap();
    for op in ops {
        syncstore::receive(&mut b.store, &b.hk, &own, &mut RepairMemory::default(), from, &op.encode().unwrap(), None, now, &mut b.rng).unwrap();
    }
    let after = posting::digests(&b.store, &b.account).unwrap();
    posting::explained(&mut b.store, &before, &after).unwrap();
    b.p.look();
}

/// Both hold the account's first post, made by E.
fn two_posted(name: &str, seed: u64) -> (D, D, Boxes, u64) {
    let (mut e, mut n) = two(name, seed);
    let mut b = Boxes::default();
    b.link(1, Some(1));
    let t = T0 + UP;
    e.p.look();
    e.step(t, &mut b);
    assert!(e.confirm(1, &b, t));
    e.step(t, &mut b);
    sync(&mut e, &mut n, t);
    n.step(t, &mut b);
    b.got(1);
    assert_eq!((e.ops().len(), n.ops().len()), (1, 0));
    (e, n, b, t)
}

fn rank(d: &D) -> u64 {
    let own = OwnDevices::load(&d.store, &d.account).unwrap();
    1 + own.others().iter().filter(|o| **o < own.device).count() as u64
}

#[test]
fn the_device_with_the_change_posts_and_the_other_stands_down() {
    let (mut e, mut n, mut b, t) = two_posted("bp-pair", 7_000);
    let t = t + 2 * HOUR;
    e.block(9, t);
    sync(&mut e, &mut n, t);
    n.step(t, &mut b);
    assert!(b.got(1).is_empty(), "N waits");
    e.step(t, &mut b);
    assert_eq!(b.got(1).len(), 1);
    assert!(e.confirm(1, &b, t));
    sync(&mut e, &mut n, t);
    for h in 0..24 {
        n.step(t + h * HOUR, &mut b);
        e.step(t + h * HOUR, &mut b);
    }
    assert!(b.got(1).is_empty() && n.ops().is_empty(), "covered");
}

#[test]
fn a_change_whose_maker_goes_away_is_posted_by_the_other_after_its_turns() {
    let (mut e, mut n, mut b, t) = two_posted("bp-gone", 7_010);
    let t = t + 2 * HOUR;
    e.block(9, t);
    // E hands its post over, but no mailbox ever has it whole, and E is gone
    sync(&mut e, &mut n, t);
    let turns = rank(&n) + 1;
    n.step(t, &mut b);
    n.step(t + turns * HOUR - 1, &mut b);
    assert!(b.got(1).is_empty(), "k + 1 batches, since E made the highest post");
    n.step(t + turns * HOUR, &mut b);
    assert_eq!(n.blocks_at(1, &b), vec![9]);
}

#[test]
fn the_holder_of_the_highest_post_waits_one_batch_only() {
    let (mut e, mut n, mut b, t) = two_posted("bp-highest", 7_060);
    let t = t + 2 * HOUR;
    n.block(10, t);
    n.step(t, &mut b);
    assert!(n.confirm(1, &b, t));
    b.got(1);
    let t = t + 5 * HOUR;
    e.block(9, t);
    sync(&mut e, &mut n, t);
    n.step(t, &mut b);
    n.step(t + HOUR - 1, &mut b);
    assert!(b.got(1).is_empty());
    n.step(t + HOUR, &mut b);
    assert_eq!(n.blocks_at(1, &b), vec![9, 10]);
}

#[test]
fn a_post_overtaken_by_another_devices_goes_to_nobody_any_more() {
    let (mut e, mut n, mut b, t) = two_posted("bp-over", 7_070);
    let t = t + 2 * HOUR;
    // a second mailbox, out of E's reach
    b.link(2, None);
    e.mailbox(1, 2);
    e.accept();
    e.step(t, &mut b);
    assert!(e.confirm(1, &b, t));
    e.step(t + 1, &mut b);
    assert_eq!(e.rows("backup_out"), 1);
    sync(&mut e, &mut n, t + 1);
    n.block(10, t + 2 * HOUR);
    n.step(t + 2 * HOUR, &mut b);
    assert!(n.confirm(1, &b, t + 2 * HOUR));
    sync(&mut n, &mut e, t + 2 * HOUR);
    b.link(2, Some(5));
    e.step(t + 2 * HOUR, &mut b);
    assert!(b.got(2).is_empty(), "N's post is the one to hold");
    assert_eq!(e.rows("backup_out"), 0);
}

#[test]
fn two_posts_at_the_same_time_end_with_one_that_has_both_changes() {
    let (mut e, mut n, mut b, t) = two_posted("bp-both", 7_020);
    let t = t + 2 * HOUR;
    e.block(9, t);
    n.block(10, t);
    let mut other = Boxes::default();
    other.link(1, Some(2));
    // each reaches the mailbox by itself, at the same moment
    e.step(t, &mut b);
    n.step(t, &mut other);
    assert!(e.confirm(1, &b, t) && n.confirm(1, &other, t));
    let (ee, nn) = (e.ops().len(), n.ops().len());
    assert_eq!((ee, nn), (1, 1));
    sync(&mut e, &mut n, t + 1);
    sync(&mut n, &mut e, t + 1);
    for h in 1..12 {
        let at = t + h * HOUR;
        for d in [&mut e, &mut n] {
            d.step(at, &mut b);
            if b.0[&1].held.is_some() {
                let _ = d.confirm(1, &b, at);
            }
        }
        sync(&mut e, &mut n, at);
        sync(&mut n, &mut e, at);
    }
    assert_eq!(e.blocks_at(1, &b), vec![9, 10]);
    let posts = b.got(1).iter().filter(|h| matches!(h, HandOver::Post { .. })).count();
    assert_eq!(posts, 2, "E's first, and one more with both");
}

#[test]
fn the_weekly_retag_goes_by_rank() {
    let (e, n, mut b, t) = two_posted("bp-rank", 7_030);
    let (mut first, mut second) = if rank(&e) == 1 { (e, n) } else { (n, e) };
    let turn = week_start(week_of(t) + 1);
    for d in [&mut first, &mut second] {
        d.step(turn, &mut b);
        d.step(turn + HOUR - 1, &mut b);
    }
    assert!(b.got(1).is_empty());
    second.step(turn + HOUR, &mut b);
    first.step(turn + HOUR, &mut b);
    assert!(matches!(&b.got(1)[..], [HandOver::Retag { .. }]));
    assert!(first.confirm(1, &b, turn + HOUR));
    sync(&mut first, &mut second, turn + HOUR);
    second.step(turn + 2 * HOUR, &mut b);
    assert!(b.got(1).is_empty(), "the op stood it down");
    // with the first away, the second does it in its turn
    let turn = week_start(week_of(t) + 2);
    second.step(turn + 2 * HOUR - 1, &mut b);
    assert!(b.got(1).is_empty());
    second.step(turn + 2 * HOUR, &mut b);
    assert!(matches!(&b.got(1)[..], [HandOver::Retag { retag, .. }] if retag.to_week == week_of(turn)));
    second.opened(1, &b);
}

#[test]
fn what_moves_by_itself_is_posted_once_a_day_and_goes_along_with_other_posts() {
    let (mut d, mut b, t) = posted("drift", 17, 1);
    let (id, _) = account::create_invite(&mut d.store, &d.account, hp_wire::InviteKind::Reusable, Default::default(), t, &mut d.rng).unwrap();
    d.p.look();
    let t = t + HOUR;
    d.step(t, &mut b);
    assert!(d.confirm(1, &b, t));
    b.got(1);
    // the work level moves every hour
    for h in 1..24u64 {
        d.store.conn().execute("UPDATE invite SET min_work = min_work + 1 WHERE invite_id = ?1", [id]).unwrap();
        d.step(t + h * HOUR, &mut b);
        assert!(b.got(1).is_empty(), "hour {h}");
    }
    d.step(t + DAY, &mut b);
    assert_eq!(b.got(1).len(), 1);
    assert!(d.confirm(1, &b, t + DAY));
    // with a change of the user's it goes at once
    d.store.conn().execute("UPDATE invite SET min_work = min_work - 1", []).unwrap();
    d.block(9, t + DAY + HOUR);
    d.step(t + DAY + HOUR, &mut b);
    assert_eq!(b.got(1).len(), 1);
    assert!(d.confirm(1, &b, t + DAY + HOUR));
    d.step(t + 2 * DAY + 2 * HOUR, &mut b);
    assert!(b.got(1).is_empty(), "it was in that one");
}

#[test]
fn a_device_a_year_ahead_blocks_nobodys_posts() {
    let (mut e, mut n, mut b, t) = two_posted("bp-year", 7_040);
    let year = t + 365 * DAY;
    // E's clock is a year ahead: its post is refused by every mailbox's own clock
    let mut nowhere = Boxes::default();
    nowhere.link(1, Some(9));
    e.block(9, year);
    e.step(year, &mut nowhere);
    assert!(e.confirm(1, &nowhere, year));
    sync(&mut e, &mut n, t + HOUR);
    assert_eq!(syncstore::backup_posts(n.store.conn()).unwrap().iter().map(|p| p.week).max(), Some(week_of(t)));
    let turns = rank(&n) + 1;
    n.step(t + HOUR, &mut b);
    n.step(t + (1 + turns) * HOUR, &mut b);
    assert_eq!(n.blocks_at(1, &b), vec![9], "E's change, by N");
    // and N's own
    assert!(n.confirm(1, &b, t + (1 + turns) * HOUR));
    n.block(10, t + 10 * HOUR);
    n.step(t + 10 * HOUR, &mut b);
    assert_eq!(n.blocks_at(1, &b), vec![9, 10]);
}

/// A post named after one of a fast clock lies ahead of this device's own clock. The next one still
/// waits its hour: a mailbox that saw each change at once would learn when the user makes them.
#[test]
fn posts_behind_a_fast_clocks_are_a_batch_apart_too() {
    let (mut e, mut n, mut b, t) = two_posted("bp-ahead", 7_070);
    // E's clock is two days ahead: every mailbox takes that
    let fast = t + 2 * DAY;
    e.block(9, fast);
    e.step(fast, &mut b);
    assert!(e.confirm(1, &b, fast));
    let t = t + 2 * HOUR;
    sync(&mut e, &mut n, t);
    n.step(t, &mut b);
    b.got(1);
    n.block(10, t);
    n.step(t, &mut b);
    assert_eq!(whole(&b.got(1)).0, fast + 1);
    assert!(n.confirm(1, &b, t));
    for i in 1..60 {
        n.block(10 + i, t + u64::from(i) * 60_000);
        n.step(t + u64::from(i) * 60_000, &mut b);
        assert!(b.got(1).is_empty(), "minute {i}");
    }
    n.step(t + HOUR, &mut b);
    assert_eq!(whole(&b.got(1)).0, fast + 2);
    assert_eq!(n.blocks_at(1, &b).len(), 61);
}

/// A post made under a clock that ran far ahead, which no mailbox ever took: once the clock is
/// right it is not waited for until that time comes.
#[test]
fn a_post_from_the_far_future_that_nobody_took_is_made_new() {
    let (mut d, mut b, t) = posted("future", 50, 1);
    let far = t + 400 * DAY;
    d.block(9, far);
    d.step(far, &mut b);
    b.got(1);
    // the clock is right again, the contents are the same, and the mailbox holds nothing
    b.0.get_mut(&1).unwrap().held = None;
    let t = d.restart(t + 3 * HOUR);
    d.step(t, &mut b);
    assert_eq!(whole(&b.got(1)).0, t);
    assert!(d.confirm(1, &b, t));
    assert_eq!(d.blocks_at(1, &b), vec![9]);
    // one in the next week, by a clock a little fast, is still the one to hand over
    let near = week_start(week_of(t) + 1);
    d.block(10, near);
    d.step(near, &mut b);
    let name = whole(&b.got(1)).0;
    let t = d.restart(near - HOUR);
    d.step(t, &mut b);
    assert_eq!(whole(&b.got(1)).0, name);
}

/// A post that cannot be made (here: more blocks than a backup holds) is tried once per check, not
/// at every step: each try reads all contents and takes an op id.
#[test]
fn a_post_that_cannot_be_made_is_not_tried_at_every_step() {
    let (mut d, mut b, t) = posted("toobig", 51, 1);
    for i in 0..13_000u32 {
        let mut a = [0xCC; 32];
        a[..4].copy_from_slice(&i.to_be_bytes());
        d.store.conn().execute("INSERT INTO blocklist (account_id, blocked_ms, source) VALUES (?1, 1, 1)", [&a[..]]).unwrap();
    }
    let ids = |d: &D| d.store.conn().query_row("SELECT counter FROM sync_clock", [], |r| r.get::<_, i64>(0)).unwrap();
    let (at, from) = (t + 2 * HOUR, ids(&d));
    d.p.look();
    for i in 0..60 {
        let r = d.p.step(&mut d.store, &d.account, Some(&d.keys), at + i * 1_000, &mut d.rng, &mut b);
        assert_eq!(r.is_err(), i == 0, "second {i}");
    }
    assert_eq!(ids(&d) - from, 1);
}

/// What the mailboxes see says nothing of the number of contacts but the padding step: accounts
/// of the same step hand over the same number of pieces of the same sizes, in the same order.
#[test]
fn a_mailbox_sees_the_padding_step_only() {
    let mut seen = Vec::new();
    for (i, blocks) in [0u8, 1, 40].into_iter().enumerate() {
        let (mut d, mut b, t) = with_boxes(&format!("pad{i}"), 20 + i as u64, 2);
        for x in 0..blocks {
            d.block(100 + x, t);
        }
        d.step(t, &mut b);
        let sizes = |h: &HandOver| payloads(h).iter().map(|(ct, p)| (*ct, p.len())).collect::<Vec<_>>();
        let got = b.got(1);
        assert_eq!(got, b.got(2));
        seen.push(sizes(&got[0]));
    }
    assert!(seen.windows(2).all(|w| w[0] == w[1]));
    assert!(seen[0].iter().all(|(ct, _)| *ct == ctype::MAILBOX_BACKUP));
}

#[test]
fn kind_19_ops_wait_for_the_other_devices_only_once_a_mailbox_has_the_post() {
    let (mut e, n) = two("bp-op", 7_050);
    let mut b = Boxes::default();
    b.link(1, Some(1));
    let to = n.account.device.device_id;
    let waits = |e: &D| syncstore::waiting(&e.store, &to).unwrap().iter().filter(|w| w.kind == sync_kind::BACKUP_POSTED).count();
    e.p.look();
    e.step(T0 + UP, &mut b);
    assert_eq!((b.got(1).len(), waits(&e)), (1, 0));
    assert!(e.confirm(1, &b, T0 + UP));
    assert_eq!(waits(&e), 1);
    let w = syncstore::waiting(&e.store, &to).unwrap().into_iter().find(|w| w.kind == sync_kind::BACKUP_POSTED).unwrap();
    assert!(matches!(w.op.unwrap().body, SyncBody::BackupPosted { posted_ms, .. } if posted_ms == T0 + UP));
}

/// A device linked while the restore's search runs knows nothing of the search. It waits for a post
/// of the device that linked it for longer than the search lasts, and that one's post, made once
/// the search has ended, covers all it has.
#[test]
fn a_device_linked_during_a_search_waits_for_longer_than_it_lasts() {
    let search = restore::RESTORE_SEARCH_MS;
    let (mut e, mut n) = two("bp-search", 7_110);
    let mut b = Boxes::default();
    b.link(1, Some(1));
    e.store.conn().execute("INSERT INTO restore_state (id, deadline_ms) VALUES (1, ?1)", [(T0 + search) as i64]).unwrap();
    for t in (T0..T0 + search).step_by(30_000) {
        e.step(t, &mut b);
        n.step(t, &mut b);
        assert!(b.got(1).is_empty());
    }
    restore::end_search(&mut e.store, T0 + search, &mut e.rng).unwrap();
    e.p.look();
    let t = T0 + search;
    e.step(t, &mut b);
    whole(&b.got(1));
    assert!(e.confirm(1, &b, t));
    sync(&mut e, &mut n, t);
    for h in 0..DAY / HOUR {
        n.step(t + h * HOUR, &mut b);
        assert!(b.got(1).is_empty(), "hour {h}");
    }
}

// ------------------------------------------- "none" to a retag of another own device's post

/// How many whole posts mailbox `n` got since the last look; a mailbox that keeps nothing says
/// "none" to each thing it gets.
fn keeps_nothing(d: &mut D, b: &mut Boxes, n: u8, now: u64) -> usize {
    b.0.get_mut(&n).unwrap().held = None;
    let got = b.got(n);
    if !got.is_empty() {
        assert!(!d.none(n, now));
    }
    got.iter().filter(|h| matches!(h, HandOver::Post { .. })).count()
}

/// The stand-in, 8116426101: the mailbox lost its store, and the maker of the last post is away. The other
/// device has no blob to give it: it makes a new post, at once.
#[test]
fn a_mailbox_that_lost_another_devices_post_gets_a_new_one() {
    let (mut e, mut n, mut b, t) = two_posted("bp-none", 7_100);
    let at = week_start(week_of(t) + 1) + rank(&n) * HOUR;
    b.0.get_mut(&1).unwrap().held = None;
    n.step(at, &mut b);
    assert!(matches!(&b.got(1)[..], [HandOver::Retag { .. }]));
    assert!(!n.none(1, at));
    n.step(at + 1, &mut b);
    let (sent, week, _) = whole(&b.got(1));
    assert_eq!((sent, week), (at + 1, week_of(at)));
    n.opened(1, &b);
    assert!(n.confirm(1, &b, at + 2));
    assert_eq!(n.ops(), vec![(week_of(at), at + 1)], "a post like any other");
    // the maker of the first one hears of it, and all is quiet for the week
    sync(&mut n, &mut e, at + 3);
    for h in 0..7 * 24 - 5 {
        n.step(at + 3 + h * HOUR, &mut b);
        e.step(at + 3 + h * HOUR, &mut b);
    }
    assert!(b.got(1).is_empty());
    assert_eq!(n.rows("backup_out"), 1, "the blob is here now, for a mailbox that loses it");
}

/// Another device's post took the place of the one that the mailbox does not hold: none is made.
#[test]
fn a_newer_post_of_another_device_ends_the_need_for_one() {
    let (mut e, mut n, mut b, t) = two_posted("bp-none-over", 7_110);
    let at = week_start(week_of(t) + 1) + rank(&n) * HOUR;
    n.step(at, &mut b);
    b.0.get_mut(&1).unwrap().held = None;
    b.got(1);
    assert!(!n.none(1, at));
    e.block(9, at);
    e.step(at, &mut b);
    assert!(e.confirm(1, &b, at));
    b.got(1);
    sync(&mut e, &mut n, at);
    n.step(at + 1, &mut b);
    n.step(at + 2 * HOUR, &mut b);
    assert!(b.got(1).is_empty());
    assert_eq!(n.ops(), vec![(week_of(at), t)], "its retag of the first post, and no post");
}

/// A mailbox that never holds anything gets one post a week, whatever stops, new links and hours
/// lie in between. A change goes to it as to any other.
#[test]
fn a_mailbox_that_always_says_none_gets_one_post_a_week() {
    let (_e, mut n, mut b, t) = two_posted("bp-none-always", 7_120);
    let first = week_start(week_of(t) + 1);
    let mut link = 100;
    for w in 0..4 {
        let mut posts = 0;
        for h in 0..7 * 24 {
            let at = first + (w * 7 * 24 + h) * HOUR;
            // a stop and a new link, each at its own pace
            if h % 31 == 30 {
                n.p = Poster::new();
            }
            if h % 7 == 6 {
                link += 1;
                b.link(1, Some(link));
            }
            for m in 0..3 {
                let at = at + m * 5 * 60_000;
                n.step(at, &mut b);
                posts += keeps_nothing(&mut n, &mut b, 1, at);
            }
        }
        assert_eq!(posts, 1, "week {w}");
        assert_eq!(n.rows("backup_none"), 1);
    }
    let at = first + 4 * 7 * 24 * HOUR - 2 * HOUR;
    n.block(9, at);
    n.step(at, &mut b);
    assert_eq!(keeps_nothing(&mut n, &mut b, 1, at), 1, "the change");
    n.step(at + HOUR + 1, &mut b);
    assert_eq!(keeps_nothing(&mut n, &mut b, 1, at + HOUR + 1), 0, "not again an hour later");
    assert!(n.ops().iter().all(|o| o.1 == t), "retags of the first post: no mailbox ever held one of its own");
}

/// Two devices take turns, week by week, and mailbox 1 never holds anything: one post a week for it
/// from both together, and mailbox 2 always holds the newest.
#[test]
fn two_devices_together_give_a_mailbox_that_says_none_one_post_a_week() {
    let (mut e, mut n) = two("bp-none-two", 7_130);
    let mut b = Boxes::default();
    for x in [&mut e, &mut n] {
        x.mailbox(1, 2);
        x.accept();
        let now = posting::digests(&x.store, &x.account).unwrap();
        x.store.conn().execute("UPDATE backup_state SET seen_user = ?1", [&now.user[..]]).unwrap();
    }
    b.link(1, Some(1));
    b.link(2, Some(1));
    let t = T0 + UP;
    e.p.look();
    e.step(t, &mut b);
    assert!(e.confirm(1, &b, t) && e.confirm(2, &b, t));
    e.step(t, &mut b);
    sync(&mut e, &mut n, t);
    n.step(t, &mut b);
    b.got(1);
    b.got(2);
    let first = week_start(week_of(t) + 1);
    // E made the last post, so N is here first
    let (mut here, mut away) = (n, e);
    for w in 0..4 {
        let mut posts = 0;
        for h in 0..7 * 24 - 1 {
            let at = first + (w * 7 * 24 + h) * HOUR;
            for s in 0..3 {
                here.step(at + s, &mut b);
                posts += keeps_nothing(&mut here, &mut b, 1, at + s);
                if !b.got(2).is_empty() {
                    here.confirm(2, &b, at + s);
                }
            }
        }
        assert_eq!(posts, 1, "week {w}");
        here.opened(2, &b);
        let at = first + ((w + 1) * 7 * 24 - 1) * HOUR;
        sync(&mut here, &mut away, at);
        away.step(at, &mut b);
        assert!(b.got(1).is_empty() && b.got(2).is_empty(), "week {w}: the other one has nothing to add");
        std::mem::swap(&mut here, &mut away);
    }
}

#[test]
fn no_post_is_made_for_a_mailbox_that_says_none_while_a_restore_searches() {
    let (_e, mut n, mut b, t) = two_posted("bp-none-restore", 7_140);
    let at = week_start(week_of(t) + 1) + rank(&n) * HOUR;
    b.0.get_mut(&1).unwrap().held = None;
    n.step(at, &mut b);
    b.got(1);
    assert!(!n.none(1, at));
    n.store.conn().execute("INSERT INTO restore_state (id, deadline_ms) VALUES (1, ?1)", [(at + 9 * HOUR) as i64]).unwrap();
    for h in 0..5 {
        n.step(at + 1 + h * HOUR, &mut b);
        assert_eq!(keeps_nothing(&mut n, &mut b, 1, at + 1 + h * HOUR), 0);
    }
    n.store.conn().execute("DELETE FROM restore_state", []).unwrap();
    n.step(at + 2 + 5 * HOUR, &mut b);
    assert_eq!(b.got(1).iter().filter(|h| matches!(h, HandOver::Post { .. })).count(), 1);
}
