//! The restore's search against holders that lie, drip, flood and are slow (M5a §6.3 step 1).

use super::*;
use hp_crypto::test_rng::TestRng;
use hp_crypto::SecretBytes;
use hp_identity::backup::build_post;
use hp_wire::backup::AccountBackupV2;

const DAY: u64 = 86_400_000;
const T0: u64 = 3000 * 7 * DAY;
const ME: [u8; 32] = [0x11; 32];

fn keys() -> RecoveryKeys {
    RecoveryKeys::derive(&SecretBytes::from_array([7; 32]))
}

/// A post of `blocks` blocked accounts, made in `week` with the counter `seq`.
fn post(seq: u64, week: u32, blocks: u32) -> Vec<Vec<u8>> {
    let mut rng = TestRng::seeded(seq);
    let b = AccountBackupV2 {
        seq,
        seq_device: [3; 16],
        made_week: week,
        own_aks: hp_identity::aks::generate(1, 1, 1, true, 3, &mut rng),
        contacts: vec![],
        blocks: (0..blocks)
            .map(|i| {
                let mut account_id = [9u8; 32];
                account_id[..4].copy_from_slice(&i.to_be_bytes());
                hp_wire::backup::BackupBlock { account_id, blocked_ms: 5, source: 1 }
            })
            .collect(),
        mailboxes: vec![],
        invites: vec![],
        invite_prekeys: vec![],
        settings: vec![],
        manifest_floor: 12,
        left_out: 0,
    };
    build_post(&keys(), &ME, b, &mut rng).unwrap().pieces.iter().map(|(_, p)| p.encode().unwrap()).collect()
}

/// A search with its clock, and what it asks for.
struct S {
    s: Search,
    k: RecoveryKeys,
    now: u64,
    /// Asks not answered, by holder.
    asked: BTreeMap<Holder, Vec<Tag>>,
}

impl S {
    fn new() -> Self {
        let k = keys();
        Self { s: Search::new(&k, T0), k, now: T0, asked: BTreeMap::new() }
    }

    fn tag(&self, week: u32, i: usize) -> Tag {
        self.k.piece_tag(week, i as u8)
    }

    fn asks(&mut self) {
        for (h, t) in self.s.asks(&self.k, self.now) {
            // a further piece is asked for by its set's first tag, a first one by itself
            let first = self.s.first_of(&self.k, h, &t);
            assert_eq!(first.is_none(), t.iter().all(|t| self.s.firsts().contains(t)));
            if let Some(f) = first {
                let week = self.s.v2[&f];
                assert!(t.iter().all(|t| (1..=255).any(|i| self.k.piece_tag(week, i) == *t)));
            }
            self.asked.entry(h).or_default().extend(t);
        }
    }

    fn give(&mut self, h: Holder, tag: Tag, bytes: Option<&[u8]>) -> Option<Found> {
        if let Some(a) = self.asked.get_mut(&h) {
            a.retain(|t| *t != tag);
        }
        let f = self.s.answer(&self.k, &ME, h, &tag, bytes, self.now);
        self.asks();
        f
    }

    /// `h` offers `p`'s piece 0 under `week`.
    fn offer(&mut self, h: Holder, week: u32, p: &[Vec<u8>]) {
        assert!(self.give(h, self.tag(week, 0), Some(&p[0])).is_none());
    }

    /// Which piece of `week`'s post `t` is.
    fn index(&self, week: u32, t: &Tag) -> Option<usize> {
        (0..=255u8).position(|i| self.k.piece_tag(week, i) == *t)
    }

    /// `h` answers what it is asked of `p`, at most `n` pieces.
    fn serve(&mut self, h: Holder, week: u32, p: &[Vec<u8>], n: usize) -> Option<Found> {
        for _ in 0..n {
            let t = *self.asked.get(&h)?.first()?;
            let i = self.index(week, &t)?;
            if let Some(f) = self.give(h, t, p.get(i).map(Vec::as_slice)) {
                return Some(f);
            }
        }
        None
    }

    fn wait(&mut self, ms: u64) {
        self.now += ms;
        self.asks();
    }

    fn has_place(&self, h: Holder) -> bool {
        self.s.sets.iter().any(|s| s.holder == h)
    }

    fn waits(&self, h: Holder) -> bool {
        self.s.queue.iter().any(|q| q.holder == h)
    }
}

fn seq(f: Option<Found>) -> Option<u64> {
    match f {
        Some(Found::V2(b)) => b.best().map(|b| b.seq),
        _ => None,
    }
}

const W: u32 = 3000;

#[test]
fn a_whole_post_opens_and_is_not_fetched_again() {
    let mut s = S::new();
    assert_eq!(week_of(T0), W);
    let p = post(7, W, 6000);
    assert!(p.len() > 2 * ASK_WINDOW, "more than two windows");
    let (a, b, c) = (1, 2, 3);
    for h in [a, b, c] {
        s.offer(h, W, &p);
    }
    assert!(s.has_place(a) && s.has_place(b) && !s.has_place(c), "two at most fetch the same post");
    assert_eq!(s.asked[&a], (1..=ASK_WINDOW).map(|i| s.tag(W, i)).collect::<Vec<_>>(), "in order, one window");
    assert!(s.serve(a, W, &p, 1).is_none());
    assert_eq!(s.asked[&a].len(), ASK_WINDOW, "an answer makes room for the next ask");
    assert_eq!(seq(s.serve(a, W, &p, 999)), Some(7));
    assert!(s.s.sets.is_empty() && s.s.queue.is_empty(), "nobody else is asked for it");
    s.offer(a, W, &p);
    s.offer(c, W, &p);
    // the same post moved to another week by a retag
    s.offer(c, W - 1, &p);
    assert!(s.s.sets.is_empty() && s.s.queue.is_empty());
    // it was asked whether it has another one there, and has not
    assert!(s.asked[&c].contains(&s.tag(W, 0)));
    s.offer(c, W, &p);
    s.offer(c, W - 1, &p);
    // another post is fetched, an older one too: the restore chooses
    let old = post(5, W - 1, 0);
    s.offer(c, W - 1, &old);
    assert_eq!(seq(s.serve(c, W - 1, &old, 99)), Some(5));
}

#[test]
fn the_tags_are_every_week_of_the_lookback_and_the_next_when_the_week_turns() {
    let mut s = S::new();
    let t = s.s.tags(&s.k, s.now);
    let want = |s: &S, from: u32| -> BTreeSet<Tag> { (W - RECOVERY_LOOKBACK_WEEKS + 1..=from).flat_map(|w| [s.k.tag(w), s.tag(w, 0)]).collect() };
    assert_eq!((t.len(), t.into_iter().collect::<BTreeSet<_>>()), (2 * RECOVERY_LOOKBACK_WEEKS as usize, want(&s, W)));
    let turned = s.s.tags(&s.k, T0 + 7 * DAY);
    assert_eq!(turned.into_iter().collect::<BTreeSet<_>>(), want(&s, W + 1));
    // a clock that jumps far does not make the list grow without end
    for k in 3..50 {
        s.s.tags(&s.k, T0 + k * 14 * DAY);
    }
    assert_eq!(s.s.tags(&s.k, T0).len(), 2 * RECOVERY_LOOKBACK_WEEKS as usize + 2);
}

#[test]
fn a_version_1_copy_is_read_once_and_only_the_accounts_own() {
    let mut s = S::new();
    let mut rng = TestRng::seeded(4);
    let b = Backup { blocked: vec![[5; 32]], own_aks: vec![], contacts: vec![] };
    let tag = s.k.tag(W - 2);
    let sealed = s.k.seal(&tag, &b.encode().0, &mut rng);
    let other = RecoveryKeys::derive(&SecretBytes::from_array([8; 32])).seal(&tag, &b.encode().0, &mut rng);
    assert!(s.give(1, tag, Some(&other)).is_none(), "somebody else's");
    assert!(s.give(1, s.k.tag(W), Some(&sealed)).is_none(), "moved to another week");
    assert!(s.give(1, tag, None).is_none());
    match s.give(1, tag, Some(&sealed)) {
        Some(Found::V1 { week, blocked }) => assert_eq!((week, blocked), (W - 2, vec![[5; 32]])),
        _ => panic!("the copy opens"),
    }
    assert!(s.give(2, tag, Some(&sealed)).is_none(), "once");
    assert!(s.s.holders.is_empty(), "and nothing of it counts against a holder");
}

#[test]
fn a_forged_piece_ends_the_set_and_the_holder_waits_longer_each_time() {
    let mut s = S::new();
    let p = post(7, W, 0);
    let mut forged = p.clone();
    *forged[2].last_mut().unwrap() ^= 1;
    let mut wait = BACKOFF_MS;
    for n in 0..9 {
        s.offer(1, W, &forged);
        if n > 0 {
            assert!(!s.has_place(1) && s.asked[&1] == [s.tag(W, 0)], "has it another one?");
            s.offer(1, W, &forged);
        }
        assert!(s.has_place(1));
        assert!(s.serve(1, W, &forged, 99).is_none(), "it does not open");
        assert!(!s.has_place(1));
        // the next round of the engine's asks brings the same
        s.offer(1, W, &forged);
        assert!(s.waits(1) && !s.has_place(1));
        s.wait(wait - 1);
        assert!(!s.has_place(1), "it waits {wait} ms");
        s.wait(1);
        assert!(s.has_place(1));
        s.s.sets.clear();
        s.asked.clear();
        wait = (2 * wait).min(BACKOFF_MAX_MS);
    }
    assert_eq!(wait, BACKOFF_MAX_MS);
    // what did not open may be the post itself, with a piece of a newer one: it comes through
    s.now += BACKOFF_MAX_MS;
    assert_eq!(hash(&p[0]), hash(&forged[0]));
    s.offer(1, W, &p);
    s.offer(1, W, &p);
    assert_eq!(seq(s.serve(1, W, &p, 99)), Some(7));
}

#[test]
fn a_clock_set_back_ends_no_place_and_keeps_no_holder_waiting_for_good() {
    let mut s = S::new();
    let p = post(7, W, 0);
    s.offer(1, W, &p);
    s.now -= DAY;
    let other = (2..=5).map(|h| post(h, W, 0)).collect::<Vec<_>>();
    for (h, o) in (2..=5).zip(&other) {
        s.offer(h, W, o);
    }
    assert!(s.has_place(1), "a set is not late for it");
    s.wait(GRACE_MS);
    assert!(!s.has_place(1), "nor is it never late");
    s.s.sets.clear();
    s.s.queue.clear();
    for _ in 0..3 {
        s.s.lied(9, s.now + DAY);
    }
    s.offer(9, W, &p);
    s.wait(BACKOFF_MAX_MS - 1);
    assert!(!s.has_place(9));
    s.wait(1);
    assert!(s.has_place(9));
}

#[test]
fn pieces_that_do_not_fit_or_are_not_there_end_the_set_at_once() {
    let p = post(7, W, 0);
    let mut count = p[1].clone();
    count[2] += 1;
    let mut index = p[1].clone();
    index[1] = 2;
    let long = [p[1].clone(), vec![0]].concat();
    for bad in [Some(count), Some(index), Some(long), Some(vec![]), Some(vec![0xFF; 40]), None] {
        let mut s = S::new();
        s.offer(1, W, &p);
        assert!(s.give(1, s.tag(W, 1), bad.as_deref()).is_none());
        assert!(!s.has_place(1), "{:?}", bad.map(|b| b.len()));
        let counted = |s: &S| (s.s.record(1).lies, s.s.record(1).bad);
        let once = (u32::from(bad.is_none()), u32::from(bad.is_some()));
        assert_eq!(counted(&s), once, "a lie is only what is not there");
        // what else it was asked comes too late, and counts for nothing
        assert!(s.give(1, s.tag(W, 2), Some(&p[2])).is_none());
        assert_eq!(counted(&s), once);
    }
}

#[test]
fn a_post_moved_to_a_week_before_it_was_made_does_not_open() {
    let mut s = S::new();
    let p = post(7, W, 0);
    s.offer(1, W - 1, &p);
    assert!(s.serve(1, W - 1, &p, 99).is_none());
    assert_eq!((s.s.record(1).lies, s.s.record(1).bad), (0, 1));
    s.offer(2, W, &p);
    assert_eq!(seq(s.serve(2, W, &p, 99)), Some(7), "and the post itself is not spoilt by it");
}

/// An anchor caches what a stranger gives it under any tag: no such piece may count against it,
/// nor take a place.
#[test]
fn a_first_piece_that_is_none_takes_no_place_and_blames_nobody() {
    let p = post(7, W, 0);
    let mut s = S::new();
    let mut small = p[2].clone();
    (small[1], small[2]) = (0, 1);
    let mut two = p[0].clone();
    two[2] = 2;
    assert!(BackupPiece::decode(&small).is_ok() && BackupPiece::decode(&two).is_ok());
    assert!(PIECES_MIN == 3 && p.len() == PIECES_MIN, "no blob is smaller");
    for bad in [&vec![0xFF; 40], &vec![], &p[1], &small, &two] {
        s.offer(1, W, std::slice::from_ref(bad));
        assert!(s.s.sets.is_empty() && s.s.queue.is_empty() && s.s.holders.is_empty());
    }
    assert!(s.give(1, s.tag(W, 0), None).is_none());
    s.offer(1, W, &p);
    assert_eq!(seq(s.serve(1, W, &p, 99)), Some(7));
}

/// Only what a holder was asked counts, and only from it.
#[test]
fn a_piece_nobody_asked_for_is_ignored() {
    let mut s = S::new();
    let p = post(7, W, 0);
    let forged = [p[1].clone(), vec![1]].concat();
    s.offer(1, W, &p);
    assert!(s.give(2, s.tag(W, 1), Some(&forged)).is_none(), "from another link");
    assert!(s.give(1, s.tag(W, 1), Some(&p[1])).is_none());
    assert!(s.give(1, s.tag(W, 1), Some(&forged)).is_none(), "a second answer");
    assert!(s.give(1, s.tag(W - 1, 1), Some(&forged)).is_none(), "another week's");
    assert!(s.give(1, [0; 8], Some(&forged)).is_none());
    assert_eq!(seq(s.serve(1, W, &p, 99)), Some(7));
    assert!(s.s.holders.values().all(|r| r.lies == 0));
}

#[test]
fn a_first_piece_whose_others_never_come_gives_its_place_up_when_another_waits() {
    let mut s = S::new();
    for h in 1..=4 {
        s.offer(h, W, &post(h, W, 0));
    }
    s.wait(10 * GRACE_MS);
    assert_eq!(s.s.sets.len(), SETS_MAX, "nobody else is there: they keep their places");
    let good = post(9, W, 0);
    s.offer(9, W, &good);
    assert!(s.has_place(9) && s.s.sets.len() == SETS_MAX);
    assert_eq!(seq(s.serve(9, W, &good, 99)), Some(9));
    assert!(s.s.holders.values().all(|r| r.lies == 0), "being slow is no lie");
}

/// The four places are taken by holders that send a piece every 5 s; the honest one waits for
/// `GRACE_MS` and a little, not until the 4 blobs are whole after 6 minutes.
#[test]
fn a_holder_that_drips_loses_its_place_to_the_one_that_waits() {
    let mut s = S::new();
    let drip: Vec<_> = (1..=4).map(|h| post(h, W, 12_000)).collect();
    assert!(drip[0].len() > 60, "large blobs");
    for (h, p) in (1..).zip(&drip) {
        s.offer(h, W, p);
    }
    let good = post(9, W, 0);
    s.offer(9, W, &good);
    let begun = s.now;
    while !s.has_place(9) {
        s.wait(5_000);
        for (h, p) in (1..).zip(&drip) {
            assert!(s.serve(h, W, p, 1).is_none());
        }
        assert!(s.now - begun <= 2 * GRACE_MS, "the honest holder never has its turn");
    }
    assert_eq!(seq(s.serve(9, W, &good, 99)), Some(9));
}

/// A link of 72 kbit/s keeps its place though others wait; one of half that comes through at its
/// second try.
#[test]
fn an_honest_holder_on_a_slow_link_comes_through() {
    let p = post(9, W, 12_000);
    let serve_at = |s: &mut S, ms: u64| -> Option<u64> {
        while s.has_place(9) {
            s.wait(ms);
            if let Some(f) = s.serve(9, W, &p, 1) {
                return seq(Some(f));
            }
        }
        None
    };
    // three that drip, and more behind them
    let crowd = |s: &mut S| {
        for h in 20..40 {
            s.offer(h, W, &post(h, W, 0));
        }
    };
    let mut s = S::new();
    s.offer(9, W, &p);
    crowd(&mut s);
    assert_eq!(serve_at(&mut s, PIECE_MS), Some(9));

    let mut s = S::new();
    s.offer(9, W, &p);
    crowd(&mut s);
    assert_eq!(serve_at(&mut s, 2 * PIECE_MS), None, "too slow while so many wait");
    assert_eq!(s.s.record(9).lies, 0);
    s.asked.remove(&9);
    s.offer(9, W, &p);
    while !s.has_place(9) {
        s.wait(1_000);
        assert!(s.now - T0 < 300_000, "it has its second turn");
    }
    for h in 50..70 {
        s.offer(h, W, &post(h, W, 0));
    }
    assert_eq!(serve_at(&mut s, 2 * PIECE_MS), Some(9), "with twice the time");
    // alone it has all the time there is
    let mut s = S::new();
    s.offer(9, W, &p);
    assert_eq!(serve_at(&mut s, GRACE_MS - 1), Some(9));
}

/// One holder offers every week, all forged; the good one comes after it.
#[test]
fn one_holder_with_many_weeks_has_one_place_and_stands_behind() {
    let mut s = S::new();
    let bad: Vec<_> = (0..RECOVERY_LOOKBACK_WEEKS).map(|w| post(100 + u64::from(w), W - w, 0)).collect();
    for h in 1..=3 {
        for (w, p) in (0..).zip(&bad) {
            // three links of the same attacker, with posts of their own
            let mut p = p.clone();
            p[0][20] = h as u8;
            s.offer(h, W - w, &p);
        }
    }
    assert_eq!(s.s.sets.len(), 3, "a place each");
    assert!(s.s.queue.len() <= QUEUE_MAX);
    let good = post(9, W, 0);
    s.offer(9, W, &good);
    assert!(s.has_place(9));
    // and when all places are taken, the good one is the next, not the last
    let mut s = S::new();
    for h in 1..=4 {
        for (w, p) in (0..).zip(&bad) {
            let mut p = p.clone();
            p[0][20] = h as u8;
            s.offer(h, W - w, &p);
        }
    }
    assert_eq!((s.s.sets.len(), s.s.queue.len()), (SETS_MAX, QUEUE_MAX), "the line is full");
    s.offer(9, W, &good);
    assert!(s.waits(9), "a full line drops the last of the one with the most");
    assert_eq!(s.s.queue.len(), QUEUE_MAX);
    s.wait(GRACE_MS);
    assert!(s.has_place(9));
}

#[test]
fn a_good_holder_behind_bad_ones_comes_first_once_they_lied() {
    let mut s = S::new();
    let lie = |s: &mut S, h: u64| {
        s.offer(h, W, &post(h, W, 0));
        s.give(h, s.tag(W, 1), None);
    };
    for h in 1..=8 {
        lie(&mut s, h);
    }
    s.wait(BACKOFF_MS);
    // they are back, and one that did not lie comes behind them
    for h in 1..=8 {
        s.offer(h, W, &post(h, W, 0));
    }
    let good = post(9, W, 0);
    s.offer(9, W, &good);
    s.wait(GRACE_MS);
    assert!(s.has_place(9));
    // an honest one that is slow does not lose its place to a liar
    s.wait(100 * GRACE_MS);
    assert!(s.has_place(9));
    assert_eq!(seq(s.serve(9, W, &good, 99)), Some(9));
}

/// The line is by who lied least, not by who came first or had the fewest places.
#[test]
fn a_liar_stands_behind_one_that_had_more_places() {
    let mut s = S::new();
    for k in 0..2 {
        let p = post(20 + k, W, 0);
        s.offer(9, W, &p);
        assert!(s.serve(9, W, &p, 99).is_some());
    }
    s.offer(8, W, &post(8, W, 0));
    s.give(8, s.tag(W, 1), None);
    s.wait(BACKOFF_MS);
    assert!(s.s.record(9).sets == 2 && s.s.record(8).sets == 1);
    for h in 1..=4 {
        s.offer(h, W, &post(h, W, 0));
    }
    s.offer(8, W, &post(8, W, 0));
    s.offer(9, W, &post(30, W, 0));
    assert!(s.waits(8) && s.waits(9));
    s.s.gone(1);
    s.asks();
    assert!(s.has_place(9) && s.waits(8));
}

/// Links that never had a place cannot fill the line with their many weeks either.
#[test]
fn the_line_is_not_filled_by_the_many_weeks_of_links_without_a_place() {
    let mut s = S::new();
    for h in 1..=4 {
        s.offer(h, W, &post(h, W, 0));
    }
    let bad: Vec<_> = (0..RECOVERY_LOOKBACK_WEEKS).map(|w| post(100 + u64::from(w), W - w, 0)).collect();
    for h in 5..=7u8 {
        for (w, p) in (0..).zip(&bad) {
            let mut p = p.clone();
            p[0][20] = h;
            s.offer(h.into(), W - w, &p);
        }
    }
    assert_eq!(s.s.queue.len(), QUEUE_MAX);
    s.offer(9, W, &post(9, W, 0));
    assert!(s.waits(9));
}

#[test]
fn the_holders_records_are_bounded() {
    let mut s = S::new();
    for h in 0..2 * HOLDERS_MAX as u64 {
        s.s.lied(h, s.now);
    }
    assert_eq!(s.s.holders.len(), HOLDERS_MAX);
    assert_eq!(s.s.record(2 * HOLDERS_MAX as u64 - 1).lies, 1, "the newest stay");
    // who lied more than the others is not forgotten for new links
    let liar = s.s.holders.keys().next().copied().unwrap();
    s.s.lied(liar, s.now);
    for h in 0..HOLDERS_MAX as u64 {
        s.s.lied(10_000 + h, s.now);
    }
    assert_eq!((s.s.holders.len(), s.s.record(liar).lies), (HOLDERS_MAX, 2));
}

/// Two links that hold the places for a post do not keep the third from it.
#[test]
fn the_two_that_fetch_a_post_give_way_to_a_third() {
    let mut s = S::new();
    let p = post(9, W, 0);
    // a holder of another post keeps its place: that is not what the third one waits for
    s.offer(4, W, &post(4, W, 0));
    for h in 1..=3 {
        s.offer(h, W, &p);
    }
    s.wait(GRACE_MS - 1);
    assert!(!s.has_place(3));
    s.wait(1);
    assert!(s.has_place(3) && s.has_place(4));
    assert_eq!(s.s.sets.iter().filter(|x| x.first == hash(&p[0])).count(), SAME_MAX);
    assert_eq!(seq(s.serve(3, W, &p, 99)), Some(9));
    assert!(s.has_place(4));
}

/// An answer that got lost must not keep a holder out for good.
#[test]
fn a_set_that_got_nothing_for_long_gives_way_to_its_own_holders_next_offer() {
    let mut s = S::new();
    let p = post(9, W, 0);
    s.offer(1, W, &p);
    s.wait(GRACE_MS - 1);
    s.offer(1, W, &p);
    assert!(s.s.queue.is_empty(), "the same again changes nothing");
    s.wait(1);
    s.asked.clear();
    s.offer(1, W, &p);
    assert_eq!(s.asked[&1].len(), p.len() - 1, "asked again");
    assert_eq!(s.s.sets.len(), 1);
    // one that answers, slowly, is not begun anew
    s.wait(GRACE_MS - 1);
    assert!(s.serve(1, W, &p, 1).is_none());
    s.wait(GRACE_MS - 1);
    s.offer(1, W, &p);
    assert!(s.s.queue.is_empty());
    assert_eq!(s.asked[&1].len(), p.len() - 2);
    s.wait(1);
    s.asked.clear();
    s.offer(1, W, &p);
    assert_eq!(s.asked[&1].len(), p.len() - 1);
    // a clock set back keeps nobody out either
    s.now -= DAY;
    s.asks();
    s.wait(GRACE_MS);
    s.asked.clear();
    s.offer(1, W, &p);
    assert_eq!(s.asked[&1].len(), p.len() - 1);
    assert_eq!(seq(s.serve(1, W, &p, 99)), Some(9));
}

#[test]
fn a_link_that_goes_down_frees_its_place_and_its_record() {
    let mut s = S::new();
    s.offer(1, W, &post(1, W, 0));
    s.offer(1, W - 1, &post(2, W - 1, 0));
    s.offer(1, W - 1, &post(2, W - 1, 0));
    assert!(s.has_place(1) && s.waits(1));
    assert_eq!(s.s.queue.len(), 1, "the same offer again waits once");
    s.s.gone(1);
    assert!(!s.has_place(1) && !s.waits(1) && s.s.holders.is_empty());
}

/// `n` new links of one liar, from `h` on: each offers a blob of its own that knows `big`'s tags.
fn liars(s: &mut S, h: &mut Holder, n: usize, big: &[Vec<u8>]) {
    for _ in 0..n {
        *h += 1;
        let mut p0 = big[0].clone();
        p0[20..28].copy_from_slice(&h.to_be_bytes());
        s.offer(*h, W, &[p0]);
    }
}

/// A liar on new links takes all that the search gives at this moment.
fn burn(s: &mut S, h: &mut Holder, big: &[Vec<u8>]) {
    loop {
        liars(s, h, QUEUE_MAX, big);
        let in_place: Vec<Holder> = s.s.sets.iter().map(|x| x.holder).collect();
        if in_place.is_empty() {
            return;
        }
        for g in in_place {
            assert!(s.asked[&g].len() <= ASK_WINDOW);
            assert!(s.serve(g, W, big, 99).is_none());
            assert!(s.s.sets.len() * big.len() + s.s.queue.len() <= SETS_MAX * BACKUP_PIECES_MAX + QUEUE_MAX);
        }
    }
}

/// What an attacker with as many links as it likes can make the search hold and take.
#[test]
fn the_memory_and_the_traffic_are_bounded() {
    let mut s = S::new();
    let big = post(1, W, 12_000);
    let mut h = 100;
    let share = PIECES_IN_MAX / SHARES as usize;
    let over = SETS_MAX * BACKUP_PIECES_MAX;
    for n in 1..=SHARES as usize {
        burn(&mut s, &mut h, &big);
        assert!((n * share..n * share + over).contains(&s.s.pieces_in), "{} pieces after share {n}", s.s.pieces_in);
        s.wait(SHARE_MS - 1);
        assert!(s.s.sets.is_empty(), "nothing before the next share");
        s.wait(1);
    }
    assert!(s.s.holders.len() <= HOLDERS_MAX);
    s.s.queue.clear();
    s.wait(RESTORE_SEARCH_MS);
    s.offer(1, W, &big);
    assert!(s.s.sets.is_empty(), "no more after {PIECES_IN_MAX} pieces");
}

/// A liar that spends all it is given in the first minute does not end the search for an honest
/// holder that comes on in the second (issue #1, 8122570068).
#[test]
fn a_liar_that_burns_the_traffic_does_not_shut_out_one_that_comes_later() {
    let mut s = S::new();
    let (big, good) = (post(1, W, 12_000), post(2, W, 3));
    let mut h = 100;
    burn(&mut s, &mut h, &big);
    s.wait(SHARE_MS / 2);
    burn(&mut s, &mut h, &big);
    // the liar's links are gone, and it offers no more than the line can hold beside the honest one
    for g in 100..=h {
        s.s.gone(g);
    }
    s.asked.clear();
    s.wait(SHARE_MS / 2 - 1);
    s.offer(1, W, &good);
    assert!(!s.has_place(1) && s.waits(1));
    liars(&mut s, &mut h, QUEUE_MAX, &big);
    assert!(s.waits(1), "it came first");
    s.wait(1);
    assert!(s.has_place(1), "its turn is the next share's");
    assert_eq!(seq(s.serve(1, W, &good, 99)), Some(2));
}

/// What a quiet minute leaves is there later, and a clock set back or ahead gives no share twice.
#[test]
fn the_shares_add_up_whatever_the_clock_does() {
    let mut s = S::new();
    let big = post(1, W, 12_000);
    let mut h = 100;
    let share = PIECES_IN_MAX / SHARES as usize;
    let over = SETS_MAX * BACKUP_PIECES_MAX;
    s.wait(3 * SHARE_MS);
    burn(&mut s, &mut h, &big);
    assert!((4 * share..4 * share + over).contains(&s.s.pieces_in), "{}", s.s.pieces_in);
    // an hour back: the next share comes after a share's time, not after an hour
    s.now -= 3_600_000;
    s.asks();
    assert!(s.s.sets.is_empty());
    s.wait(SHARE_MS);
    burn(&mut s, &mut h, &big);
    assert!((5 * share..5 * share + over).contains(&s.s.pieces_in), "{}", s.s.pieces_in);
}

/// An honest mailbox with the sets of several owners, each under one week's tags: at every question
/// for a first piece the next owner's turn, the further ones from the set asked for last.
struct Mailbox {
    sets: Vec<(u32, Vec<Vec<u8>>)>,
    turn: BTreeMap<u32, usize>,
    of: usize,
    /// First pieces it gave.
    firsts: usize,
}

impl Mailbox {
    fn new(sets: Vec<(u32, Vec<Vec<u8>>)>) -> Self {
        Self { sets, turn: BTreeMap::new(), of: 0, firsts: 0 }
    }

    fn piece(&mut self, s: &S, t: &Tag) -> Option<Vec<u8>> {
        if let Some(w) = self.sets.iter().map(|x| x.0).find(|w| s.tag(*w, 0) == *t) {
            let here: Vec<usize> = (0..self.sets.len()).filter(|i| self.sets[*i].0 == w).collect();
            let n = self.turn.entry(w).or_default();
            self.of = here[*n % here.len()];
            *n += 1;
            self.firsts += 1;
            return Some(self.sets[self.of].1[0].clone());
        }
        let (w, p) = &self.sets[self.of];
        p.get(s.index(*w, t)?).cloned()
    }

    /// The internet node's round: every week's first piece, unless `h` is busy.
    fn round(&mut self, s: &mut S, h: Holder) -> Vec<u64> {
        if s.s.busy(s.now).contains(&h) {
            return vec![];
        }
        s.asked.entry(h).or_default().extend((0..RECOVERY_LOOKBACK_WEEKS).map(|w| s.k.piece_tag(W - w, 0)));
        self.answers(s, h)
    }

    /// Answers what it is asked until a blob opened; which.
    fn answers(&mut self, s: &mut S, h: Holder) -> Vec<u64> {
        let mut v = Vec::new();
        for n in 0.. {
            assert!(n < 10_000, "the questions never end");
            let Some(t) = s.asked.get(&h).and_then(|a| a.first()).copied() else { break };
            let b = self.piece(s, &t);
            v.extend(seq(s.give(h, t, b.as_deref())));
            if !v.is_empty() {
                break;
            }
        }
        v
    }

    /// Goes on until blob `want` opened, with a round a minute; how long that took.
    fn until(&mut self, s: &mut S, h: Holder, want: u64) -> u64 {
        let begun = s.now;
        for sec in 0..RESTORE_SEARCH_MS / 1_000 {
            let mut got = if sec % 60 == 0 { self.round(s, h) } else { self.answers(s, h) };
            while let Some(seq) = got.pop() {
                if seq == want {
                    return s.now - begun;
                }
                got = self.answers(s, h);
            }
            s.wait(1_000);
        }
        panic!("never found");
    }
}

/// Rubbish that looks like a post: its pieces fit, and it opens to nothing.
fn rubbish(n: u64) -> Vec<Vec<u8>> {
    let mut p = post(n, W, 0);
    for x in &mut p {
        x[20..28].copy_from_slice(&n.to_be_bytes());
    }
    p
}

/// The other mailboxes of the account, or whoever they told its tags, filed sets of their own at
/// this one, before the account's: `k` of them cost `k` tries, not the backup.
#[test]
fn sets_of_others_under_the_same_tag_cost_a_try_each() {
    for k in [1, 4, 8, 12] {
        let good = post(9, W, 3);
        let mut m = Mailbox::new((0..k).map(|i| (W, rubbish(100 + i))).chain([(W, good.clone())]).collect());
        let mut s = S::new();
        let ms = m.until(&mut s, 1, 9);
        let r = s.s.record(1);
        assert_eq!((u64::from(r.bad), u64::from(r.sets), r.lies), (k, k + 1, 0));
        // 5 s for each of the first four, 10 s for the next four, and so on
        let most: u64 = (0..k).map(|i| BACKOFF_MS << (i / 4)).sum::<u64>() + 1_000 * k;
        assert!(ms <= most && most < RESTORE_SEARCH_MS / 3, "{k} sets: {ms} ms");
    }
}

/// Another owner filed old blobs of the account itself, which it holds as a mailbox: they open, and
/// don't hide the newest either.
#[test]
fn old_blobs_of_the_account_do_not_hide_the_newest() {
    let old = (1..=6).map(|i| (W, post(i, W, 3)));
    let mut m = Mailbox::new(old.chain([(W, post(9, W, 3))]).collect());
    let mut s = S::new();
    assert!(m.until(&mut s, 1, 9) < GRACE_MS, "no round is needed for it");
    // all known: a round costs a question for each, no more
    let before = m.firsts;
    s.wait(60_000);
    assert_eq!((m.round(&mut s, 1), m.firsts - before), (vec![], 8));
}

/// A liar gives the account's own first piece with a forged rest. That must not keep the search
/// from the honest holder's set, which begins with the same piece.
#[test]
fn a_true_first_piece_with_a_forged_rest_spoils_no_other_holders_set() {
    let p = post(9, W, 0);
    let mut forged = p.clone();
    *forged[1].last_mut().unwrap() ^= 1;
    let mut s = S::new();
    for h in 1..=3 {
        s.offer(h, W, &forged);
        s.serve(h, W, &forged, 2);
        assert_eq!(s.s.record(h).bad, 1);
    }
    s.offer(9, W, &p);
    assert!(s.has_place(9), "at once");
    assert_eq!(seq(s.serve(9, W, &p, 99)), Some(9));
}

/// Nor is the honest mailbox a liar for what another owner filed there: beside holders that drip
/// it has its turn as one that never gave a set.
#[test]
fn an_honest_mailbox_with_rubbish_still_takes_the_place_of_one_that_drips() {
    let mut m = Mailbox::new(vec![(W, rubbish(100)), (W, post(9, W, 0))]);
    let mut s = S::new();
    assert_eq!(m.round(&mut s, 9), vec![]);
    assert_eq!(s.s.record(9).bad, 1);
    for h in 1..=4 {
        s.offer(h, W, &post(h, W, 12_000));
    }
    assert_eq!(s.s.sets.len(), SETS_MAX);
    let ms = m.until(&mut s, 9, 9);
    assert!(ms <= GRACE_MS + 1_000, "{ms}");
}

/// A mailbox's own set waits while it gives another week's: its pieces would be of that one.
#[test]
fn what_is_not_the_last_its_holder_gave_is_asked_for_again() {
    let mut s = S::new();
    for h in 1..=4 {
        s.offer(h, W, &post(h, W, 0));
    }
    let (a, b) = (post(8, W, 0), post(9, W - 1, 0));
    s.offer(9, W, &a);
    s.offer(9, W - 1, &b);
    s.s.gone(1);
    s.asks();
    assert_eq!((s.has_place(9), &s.asked[&9]), (false, &vec![s.tag(W, 0)]));
    assert_eq!(s.s.busy(s.now), vec![2, 3, 4, 9]);
    s.wait(1_000);
    assert_eq!(s.asked[&9].len(), 1, "once");
    s.offer(9, W, &a);
    assert!(s.has_place(9));
    assert_eq!(seq(s.serve(9, W, &a, a.len() - 1)), Some(8));
    // and it is asked for this week's next; then the other week's again
    s.offer(9, W, &a);
    assert_eq!(s.asked[&9], vec![s.tag(W - 1, 0)]);
    s.offer(9, W - 1, &b);
    assert_eq!(seq(s.serve(9, W - 1, &b, b.len() - 1)), Some(9));
    // an answer that is lost costs GRACE_MS
    s.asked.clear();
    let c = post(10, W - 2, 0);
    s.offer(9, W - 2, &c);
    assert!(!s.has_place(9));
    s.wait(GRACE_MS);
    assert!(s.has_place(9));
    assert!(s.s.busy(s.now).contains(&9));
    s.wait(GRACE_MS);
    assert_eq!(s.s.busy(s.now), vec![], "nor is one that answers no more busy for good");
}

/// A holder that says it has nothing under a tag any more.
#[test]
fn what_a_holder_no_longer_has_waits_no_longer() {
    let mut s = S::new();
    for h in 1..=4 {
        s.offer(h, W, &post(h, W, 0));
    }
    s.offer(9, W, &post(9, W, 0));
    s.offer(9, W - 1, &post(8, W - 1, 0));
    s.give(9, s.tag(W, 0), None);
    assert_eq!(s.s.queue.iter().map(|q| q.week).collect::<Vec<_>>(), vec![W - 1]);
}

/// However a holder answers for first pieces: one round's questions end, and its memory is bounded.
#[test]
fn a_holder_cannot_keep_the_search_asking() {
    let p = post(7, W, 0);
    let junk = |n: usize| [vec![0xFF; 40], n.to_be_bytes().to_vec()].concat();
    for (what, most) in [("new junk", LAP_MAX), ("the same", 2), ("a changing set that opens to nothing", 2 * 9)] {
        let mut s = S::new();
        let mut n = 0;
        // eight known ones, for the last case
        let known: Vec<_> = (0..8).map(|i| rubbish(100 + i)).collect();
        for k in &known {
            s.s.bad(1, hash(&k[0]), T0);
        }
        s.asked.insert(1, vec![s.k.piece_tag(W, 0)]);
        while s.asked[&1].first().is_some_and(|t| *t == s.tag(W, 0)) {
            n += 1;
            assert!(n <= most, "{what}");
            let b = match what {
                "new junk" => junk(n),
                "the same" => junk(0),
                _ => known[n % 8][0].clone(),
            };
            s.give(1, s.tag(W, 0), Some(&b));
        }
        // unasked, more of it begins nothing so soon
        s.give(1, s.tag(W, 0), Some(&junk(0)));
        assert!(s.asked[&1].is_empty());
        s.wait(BACKOFF_MS);
        assert!(s.s.laps.is_empty());
        s.offer(1, W, &p);
        s.wait(BACKOFF_MS);
        assert_eq!(seq(s.serve(1, W, &p, 99)), Some(7));
    }
}

/// Who fills the memory of what did not open loses its own part of it.
#[test]
fn the_memory_of_what_did_not_open_is_bounded() {
    let mut s = S::new();
    let mine = [7; 32];
    s.s.bad(1, mine, s.now);
    s.s.bad(1, mine, s.now);
    for i in 0..2 * BADS_MAX as u64 {
        s.s.bad(2 + i % 2, hash(&i.to_be_bytes()), s.now);
    }
    assert_eq!(s.s.bads.len(), BADS_MAX);
    assert_eq!(s.s.bads[&(1, mine)].tries, 2);
    // a clock set back keeps nothing out for good
    s.s.bads.get_mut(&(1, mine)).unwrap().until_ms = s.now + DAY;
    s.asks();
    assert_eq!(s.s.bad_until(1, &mine), s.now + BACKOFF_MAX_MS);
    s.s.gone(2);
    s.s.gone(3);
    assert_eq!(s.s.bads.len(), 1);
}

/// One link that has new rubbish each time cannot burn a share alone.
#[test]
fn new_rubbish_each_time_costs_less_than_a_share() {
    let mut s = S::new();
    let big = post(1, W, 12_000);
    let mut n = 0u64;
    while s.now < T0 + SHARE_MS {
        n += 1;
        let mut p = big.clone();
        p[0][20..28].copy_from_slice(&n.to_be_bytes());
        s.offer(1, W, &p);
        s.serve(1, W, &p, 99);
        s.wait(1_000);
    }
    assert!(s.s.record(1).bad >= 7);
    assert!(s.s.pieces_in < PIECES_IN_MAX / SHARES as usize, "{}", s.s.pieces_in);
}

/// A slow device is a minute behind: the honest holder's pieces lie in its queue, while its first piece came
/// once more and others wait. It keeps its place, and its set isn't begun anew. Once all has been told, and
/// nothing came of it, it gives way as ever.
#[test]
fn a_busy_engine_takes_no_place_from_an_honest_holder() {
    let p = post(9, W, 0);
    for told in [false, true] {
        let mut s = S::new();
        for h in 1..=3 {
            s.offer(h, W, &post(h, W, 0));
        }
        s.offer(9, W, &p);
        assert!(s.has_place(9));
        s.s.heard(s.now + 1_000);
        s.now += 60_000;
        if told {
            s.s.heard(s.now);
        }
        for h in 20..24 {
            s.offer(h, W, &post(h, W, 0));
        }
        assert_eq!(s.has_place(9), !told);
        if !told {
            assert_eq!(seq(s.serve(9, W, &p, 99)), Some(9));
        }
    }
}
