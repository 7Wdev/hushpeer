use super::super::register_again_tests::{actor, Keep};
use super::super::*;
use super::MIXED;
use std::sync::Mutex;
use tokio::time::Instant;

/// A DHT whose announcements take `takes`: when each began and ended, by infohash.
#[derive(Clone)]
struct Slow {
    takes: Duration,
    seen: Arc<Mutex<Seen>>,
}

#[derive(Default)]
struct Seen {
    under_way: Vec<[u8; 20]>,
    /// The most under way at once, and whether one infohash was so twice.
    most: usize,
    twice: bool,
    /// So many of the next never end.
    stuck: usize,
    done: Vec<([u8; 20], Instant)>,
}

impl DhtApi for Slow {
    async fn bootstrapped(&self) -> bool {
        true
    }
    async fn public_v4(&self) -> Option<SocketAddrV4> {
        None
    }
    async fn local_port(&self) -> Option<u16> {
        None
    }
    async fn announce(&self, ih: [u8; 20], _: Option<u16>) -> Result<(), crate::NetError> {
        let stuck = {
            let mut s = self.seen.lock().unwrap();
            s.twice |= s.under_way.contains(&ih);
            s.under_way.push(ih);
            s.most = s.most.max(s.under_way.len());
            let stuck = s.stuck > 0;
            s.stuck = s.stuck.saturating_sub(1);
            stuck
        };
        if stuck {
            std::future::pending::<()>().await;
        }
        tokio::time::sleep(self.takes).await;
        let mut s = self.seen.lock().unwrap();
        let at = s.under_way.iter().position(|x| *x == ih).unwrap();
        s.under_way.swap_remove(at);
        s.done.push((ih, Instant::now()));
        Ok(())
    }
    async fn get_peers(&self, _: [u8; 20]) -> Vec<SocketAddrV4> {
        Vec::new()
    }
    async fn put_mutable(&self, _: n0_mainline::MutableItem) -> Result<(), crate::NetError> {
        Ok(())
    }
    async fn get_mutable_first<F: FnMut(&n0_mainline::MutableItem) -> bool + Send + 'static>(&self, _: [u8; 32], _: F) -> Option<n0_mainline::MutableItem> {
        None
    }
    async fn get_mutable_salted(&self, _: [u8; 32], _: Vec<u8>) -> Option<n0_mainline::MutableItem> {
        None
    }
    async fn send_datagram(&self, _: Vec<u8>, _: SocketAddrV4) {}
}

impl Slow {
    /// How long after `since` the last of `tags` was found, if all were.
    fn all_found(&self, tags: &[[u8; 8]], since: Instant) -> Option<Duration> {
        let s = self.seen.lock().unwrap();
        let first = |t: &[u8; 8]| s.done.iter().find(|(ih, at)| *ih == tagdir::tag_infohash(t) && *at >= since).map(|(_, at)| *at - since);
        tags.iter().map(first).collect::<Option<Vec<_>>>()?.into_iter().max()
    }
}

/// An anchor with three clients on links 1 to 3, whose announcements take `secs` each.
fn anchor(secs: u64) -> (Actor<Slow>, Slow, Keep) {
    let dht = Slow { takes: Duration::from_secs(secs), seen: Arc::default() };
    let (mut a, keep) = actor(dht.clone());
    a.relay = Some(RelayIdentity::new([7; 32], 2_918, 1));
    (a, dht, keep)
}

fn tags(client: u8, n: u16) -> Vec<[u8; 8]> {
    (0..n).map(|i| [client, (i >> 8) as u8, i as u8, 0, 0, 0, 0, 0]).collect()
}

fn register(a: &mut Actor<Slow>, link: LinkId, tags: &[[u8; 8]]) {
    for c in tags.chunks(20) {
        a.on_net_msg(link, NetMsg::Register(c.iter().map(|t| RegisterItem { tag: *t, hold_until_min: 0, flags: 0 }).collect()));
    }
}

/// `n` tags that the anchor serves for the client on link 1, however many one client may have.
fn serve(a: &mut Actor<Slow>, n: u16) -> Vec<[u8; 8]> {
    let v = tags(1, n);
    for t in &v {
        a.served.insert(*t, Clients(vec![Client { key: [1; 32], since: 0, until: u64::MAX, reserved: false, held: false }]));
    }
    a.served_changed = true;
    v
}

async fn run(a: &mut Actor<Slow>, secs: u64) {
    for _ in 0..secs * 2 {
        a.tick_tags(now_ms());
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
}

/// Nothing makes the anchor announce more than 16 at once, and those who come together take turns.
#[tokio::test(start_paused = true)]
async fn sixteen_at_once_whatever_comes() {
    let (mut a, dht, _keep) = anchor(3);
    let many = serve(&mut a, 640);
    let start = Instant::now();
    run(&mut a, 10).await;
    let (then, new) = (Instant::now(), tags(2, 8));
    register(&mut a, 2, &new);
    run(&mut a, 200).await;
    let (all, found) = (dht.all_found(&many, start).expect("found"), dht.all_found(&new, then).expect("found"));
    eprintln!("640 new tags: found after {all:?}; 8 of another client in the middle of it: {found:?}");
    assert!(found <= Duration::from_secs(7), "{found:?}");
    assert!(all <= Duration::from_secs(130), "{all:?}");
    let s = dht.seen.lock().unwrap();
    assert_eq!((s.most, s.twice, s.done.len()), (16, false, 648));
}

/// Nobody waits for the repeats, so a round is spread over most of its time. New tags wait for none of
/// them.
#[tokio::test(start_paused = true)]
async fn a_rounds_repeats_are_spread_and_new_tags_go_first() {
    let (mut a, dht, _keep) = anchor(3);
    let many = serve(&mut a, 640);
    run(&mut a, RELAY_ANNOUNCE.as_secs() - 60).await;
    let round = Instant::now();
    dht.seen.lock().unwrap().most = 0;
    run(&mut a, 500).await;
    let (then, new) = (Instant::now(), tags(2, 8));
    let beside = std::mem::take(&mut dht.seen.lock().unwrap().most);
    register(&mut a, 2, &new);
    run(&mut a, 600).await;
    let (all, found) = (dht.all_found(&many, round).expect("again"), dht.all_found(&new, then).expect("found"));
    eprintln!("a round of 640: {beside} at once at most, through after {:?}; 8 new tags in it: {found:?}", all - Duration::from_secs(60));
    assert!(beside <= 6, "{beside}");
    assert!(all <= Duration::from_secs(60 + 15 * 60 + 5), "{all:?}");
    assert!(found <= Duration::from_secs(4), "{found:?}");
}

/// A round that takes longer than `RELAY_ANNOUNCE` is finished before the next one. If that one began
/// over, the last tags' turn would never come, and beside it more than 16 would be under way.
#[tokio::test(start_paused = true)]
async fn a_round_waits_for_the_one_before() {
    let (mut a, dht, _keep) = anchor(15);
    // 125 times 15 s for a round: 31 min
    let v = serve(&mut a, 2_000);
    let start = Instant::now();
    run(&mut a, 6 * 3600).await;
    let s = dht.seen.lock().unwrap();
    assert!(!s.twice && s.most == 16, "{} at once, one twice: {}", s.most, s.twice);
    // the longest time that a tag wasn't announced again
    let mut last: BTreeMap<[u8; 20], Instant> = v.iter().map(|t| (tagdir::tag_infohash(t), start)).collect();
    let mut longest = Duration::ZERO;
    for (ih, at) in s.done.iter().copied().chain(last.clone().into_keys().map(|ih| (ih, Instant::now()))) {
        let before = last.insert(ih, at).unwrap();
        longest = longest.max(at - before);
    }
    eprintln!("2 000 tags, 15 s each: none is announced later than {} min after the last time", longest.as_secs() / 60);
    assert!(longest <= Duration::from_secs(1_875 + 15), "{longest:?}");
}

/// A client that changes its tags all the time doesn't keep the others' from being announced again:
/// the DHT would forget them.
#[tokio::test(start_paused = true)]
async fn the_repeats_go_on_beside_ever_new_tags() {
    let (mut a, dht, _keep) = anchor(3);
    let own = tags(2, 64);
    register(&mut a, 2, &own);
    run(&mut a, 60).await;
    assert!(dht.all_found(&own, Instant::now() - Duration::from_secs(60)).is_some(), "control: the first time");
    let mut had = Vec::new();
    let mut since = Instant::now();
    for i in 0..2 * RELAY_ANNOUNCE.as_secs() - 120 {
        if i == RELAY_ANNOUNCE.as_secs() - 61 {
            since = Instant::now();
        }
        let mut v = tags(1, 60);
        v.iter_mut().for_each(|t| t[4..6].copy_from_slice(&(i as u16).to_be_bytes()));
        a.on_net_msg(1, NetMsg::Unregister(std::mem::replace(&mut had, v.clone())));
        register(&mut a, 1, &v);
        run(&mut a, 1).await;
    }
    assert_eq!(dht.seen.lock().unwrap().most, 16);
    assert!(dht.all_found(&own, since).is_some(), "the round's tags waited for the new ones");
}

/// The clients take turns: one that comes with 64 tags holds nobody up who comes after it.
#[tokio::test(start_paused = true)]
async fn a_client_with_many_tags_holds_nobody_up() {
    let (mut a, dht, _keep) = anchor(3);
    register(&mut a, 1, &tags(1, 64));
    register(&mut a, 3, &tags(3, 64));
    run(&mut a, 1).await;
    let (start, new) = (Instant::now(), tags(2, 8));
    register(&mut a, 2, &new);
    run(&mut a, 60).await;
    let found = dht.all_found(&new, start).expect("found");
    eprintln!("8 tags behind 128 of two others: found after {found:?}");
    assert!(found <= Duration::from_secs(9), "{found:?}");
}

/// A tag that is given up while it waits isn't announced any more, and a node that ends announces
/// nothing after what is under way.
#[tokio::test(start_paused = true)]
async fn what_is_gone_before_its_turn_is_not_announced() {
    let (mut a, dht, _keep) = anchor(3);
    let v = tags(1, 64);
    register(&mut a, 1, &v);
    run(&mut a, 1).await;
    a.on_net_msg(1, NetMsg::Unregister(v[4..].to_vec()));
    run(&mut a, 60).await;
    let n = dht.seen.lock().unwrap().done.len();
    assert!((16..=16 + 4).contains(&n), "{n} announced, 16 of them before the others were given up");
    serve(&mut a, 640);
    a.tick_tags(now_ms());
    tokio::time::sleep(Duration::from_secs(1)).await;
    drop(a);
    tokio::time::sleep(Duration::from_secs(600)).await;
    assert_eq!(dht.seen.lock().unwrap().done.len(), n + 16);
}

/// An announcement that never ends gives its place up, and doesn't keep the next round from beginning.
#[tokio::test(start_paused = true)]
async fn one_that_never_ends_holds_nothing_up() {
    let (mut a, dht, _keep) = anchor(3);
    dht.seen.lock().unwrap().stuck = 16;
    let v = tags(1, 64);
    register(&mut a, 1, &v);
    run(&mut a, RELAY_ANNOUNCE.as_secs() - 1).await;
    assert_eq!(dht.seen.lock().unwrap().done.len(), 48);
    let round = Instant::now();
    run(&mut a, 16 * 60).await;
    assert!(dht.all_found(&v, round).is_some());
}

/// The longest time between two announcements of one of `tags`, the time since the last included.
fn longest_gap(dht: &Slow, tags: &[[u8; 8]]) -> Duration {
    let s = dht.seen.lock().unwrap();
    let mut longest = Duration::ZERO;
    for ih in tags.iter().map(tagdir::tag_infohash) {
        let at: Vec<Instant> = s.done.iter().filter(|(x, _)| *x == ih).map(|(_, at)| *at).chain([Instant::now()]).collect();
        longest = at.windows(2).map(|w| w[1] - w[0]).chain([longest]).max().unwrap();
    }
    longest
}

/// The DHT forgets an address after some 30 min. Tags that come right after a round began are announced
/// again soon after the next one began, at an anchor with few tags and at a full one (orch, issue #1,
/// 8217466412).
#[tokio::test(start_paused = true)]
async fn nobody_waits_much_longer_than_a_round_to_be_announced_again() {
    for others in [0, 64, 1_936] {
        let (mut a, dht, _keep) = anchor(3);
        let many = serve(&mut a, others.max(1));
        run(&mut a, RELAY_ANNOUNCE.as_secs() + 5).await;
        let new = tags(2, 64);
        register(&mut a, 2, &new);
        run(&mut a, 3 * 3600).await;
        let (new, many) = (longest_gap(&dht, &new), longest_gap(&dht, &many));
        eprintln!("{others} tags and 64 new ones: announced again after {new:?} at the latest, the others after {many:?}");
        assert!(new <= Duration::from_secs(25 * 60), "{new:?}");
        // once, after 2 000 came at the same moment: they are through in 6 min, and the next round takes 15
        assert!(many < Duration::from_secs(30 * 60), "{many:?}");
    }
}

/// Clients that come after one another aren't told apart by the order of the next round.
#[tokio::test(start_paused = true)]
async fn a_round_mixes_the_clients() {
    let (mut a, dht, _keep) = anchor(3);
    // a stretch of `MIXED` begins
    let ms = MIXED.as_millis() as u64;
    tokio::time::sleep(Duration::from_millis(ms - now_ms() % ms)).await;
    let (one, two) = (tags(1, 64), tags(2, 64));
    register(&mut a, 1, &one);
    run(&mut a, 60).await;
    register(&mut a, 2, &two);
    run(&mut a, 60).await;
    let first = dht.seen.lock().unwrap().done.len();
    assert_eq!(first, 128);
    run(&mut a, 1500).await;
    let ones: BTreeSet<[u8; 20]> = one.iter().map(tagdir::tag_infohash).collect();
    let n = dht.seen.lock().unwrap().done[first..first + 64].iter().filter(|(ih, _)| ones.contains(ih)).count();
    eprintln!("of the first 64 repeats {n} are the first client's");
    assert!((16..=48).contains(&n), "{n}");
}
