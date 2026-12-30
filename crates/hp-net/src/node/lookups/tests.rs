use super::*;
use super::super::register_again_tests::actor;
use super::super::{mpsc, now_ms, relay_id, tagdir, Actor, Internal, NetEvent};
use crate::dht::DhtApi;
use crate::NetError;
use n0_mainline::MutableItem;
use std::net::{Ipv4Addr, SocketAddrV4};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn ih(what: u8, n: u16) -> Infohash {
    let mut i = [what; 20];
    i[..2].copy_from_slice(&n.to_be_bytes());
    i
}

fn tag(n: u16) -> Tag {
    let mut t = [0; 8];
    t[..2].copy_from_slice(&n.to_be_bytes());
    t
}

fn started(l: &mut Lookups) -> Vec<Lookup> {
    std::iter::from_fn(|| l.next()).collect()
}

/// A restore and a thousand messages that wait leave a join its places, and each other theirs.
#[test]
fn no_purpose_takes_the_places_of_another() {
    let mut l = Lookups::default();
    for n in 0..1_000 {
        l.add(For::Seek, tag(n), ih(1, n), false);
    }
    for n in 0..56 {
        l.add(For::Backup, tag(n), ih(2, n), false);
    }
    let run = started(&mut l);
    let of = |v: &[Lookup], w: For| v.iter().filter(|x| x.0 == w).count();
    assert_eq!((of(&run, For::Seek), of(&run, For::Backup), run.len()), (SEEK, BACKUP, SEEK + BACKUP));
    // a join comes: at once
    l.add(For::Join, tag(7), ih(3, 0), false);
    l.add(For::Join, tag(7), ih(3, 1), false);
    assert_eq!(started(&mut l), [(For::Join, ih(3, 0)), (For::Join, ih(3, 1))]);
    // many joins: never more than all
    for n in 2..100 {
        l.add(For::Join, tag(7), ih(3, n), false);
    }
    started(&mut l);
    assert_eq!(l.running.len(), ALL);
    // an anchor's for its clients have their own places beside these, and take none of the others'
    for n in 0..100 {
        l.add(For::Taken, tag(n), ih(4, n), false);
    }
    let taken = started(&mut l);
    assert_eq!((of(&taken, For::Taken), taken.len(), l.waits(For::Taken)), (TAKEN, TAKEN, 100 - TAKEN));
    // whoever ends makes room for one
    l.done(&run[0]);
    assert_eq!(started(&mut l), [(For::Join, ih(3, ALL as u16 - (SEEK + BACKUP) as u16))]);
}

/// What runs or waits isn't taken twice, a new message's lookup doesn't wait for the old ones, and what is
/// not sought any more isn't looked up.
#[test]
fn each_is_looked_up_once_the_new_ones_first() {
    let mut l = Lookups::default();
    for n in 0..100 {
        l.add(For::Seek, tag(n), ih(1, n), true);
    }
    let run = started(&mut l);
    assert_eq!(run, (0..SEEK as u16).map(|n| (For::Seek, ih(1, n))).collect::<Vec<_>>());
    // the same again: those that run and those that wait aren't taken twice
    for n in 0..100 {
        l.add(For::Seek, tag(n), ih(1, n), true);
    }
    assert_eq!(l.waiting.iter().flatten().map(VecDeque::len).sum::<usize>(), 100 - SEEK);
    // a new message's goes ahead of them
    l.add(For::Seek, tag(500), ih(1, 500), false);
    l.done(&run[3]);
    assert_eq!(started(&mut l), [(For::Seek, ih(1, 500))]);
    // what is not sought any more isn't looked up
    l.only(For::Seek, &[tag(90)]);
    l.done(&run[0]);
    l.done(&run[1]);
    assert_eq!(started(&mut l), [(For::Seek, ih(1, 90))]);
    // and the same infohash may be looked up again once it is through
    l.done(&run[2]);
    l.add(For::Seek, tag(0), ih(1, 0), true);
    assert_eq!(started(&mut l), [(For::Seek, ih(1, 0))]);
}

/// A DHT as slow as the real one: a lookup's first answer comes after 250 ms, its end after 4 s. One holder
/// is announced, under `at`. It counts the lookups under way, and the most there were.
#[derive(Clone)]
struct Slow {
    at: Infohash,
    /// This one's lookup never ends.
    stuck: Option<Infohash>,
    runs: Arc<Mutex<(usize, usize)>>,
}

const HOLDER: SocketAddrV4 = SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 40), 4_000);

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
    async fn announce(&self, _: Infohash, _: Option<u16>) -> Result<(), NetError> {
        Ok(())
    }
    async fn get_peers(&self, ih: Infohash) -> Vec<SocketAddrV4> {
        let found = Arc::new(Mutex::new(Vec::new()));
        let f = found.clone();
        self.get_peers_each(ih, move |v| f.lock().unwrap().extend(v)).await;
        std::mem::take(&mut *found.lock().unwrap())
    }
    async fn get_peers_each<F: FnMut(Vec<SocketAddrV4>) + Send + 'static>(&self, ih: Infohash, mut each: F) {
        {
            let mut r = self.runs.lock().unwrap();
            r.0 += 1;
            r.1 = r.1.max(r.0);
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
        if ih == self.at {
            each(vec![HOLDER]);
        }
        tokio::time::sleep(Duration::from_millis(3_750)).await;
        if self.stuck == Some(ih) {
            std::future::pending::<()>().await;
        }
        self.runs.lock().unwrap().0 -= 1;
    }
    async fn put_mutable(&self, _: MutableItem) -> Result<(), NetError> {
        Ok(())
    }
    async fn get_mutable_first<F: FnMut(&MutableItem) -> bool + Send + 'static>(&self, _: [u8; 32], _: F) -> Option<MutableItem> {
        None
    }
    async fn get_mutable_salted(&self, _: [u8; 32], _: Vec<u8>) -> Option<MutableItem> {
        None
    }
    async fn send_datagram(&self, _: Vec<u8>, _: SocketAddrV4) {}
}

/// A restore looks for 28 tags, and a mailbox is announced under one of them. It is known after the first
/// answer when it is this week's, and within three rounds of lookups when it is the oldest: never only after all 56.
#[tokio::test(start_paused = true)]
async fn a_restore_dials_the_holder_as_soon_as_it_is_found() {
    let tags: Vec<Tag> = (0..28).map(|n| tag(n + 1)).collect();
    for (of, within) in [(0, 1), (27, 20)] {
        let dht = Slow { at: tagdir::held_infohash(&tags[of]), stuck: None, runs: Default::default() };
        let (mut a, (_events, mut inner, _links)) = actor(dht.clone());
        let t = now_ms();
        a.fetch_recovery(tags.clone(), &[], &[]);
        let found = loop {
            match inner.recv().await.expect("the actor") {
                Internal::TagPeers(v, _) => break v,
                Internal::LookedUp(l) => a.looked_up(&l),
                _ => {}
            }
        };
        let ms = now_ms() - t;
        assert_eq!(found, [HOLDER]);
        assert!(ms <= within * 1_000, "tag {of}: found after {ms} ms");
        let most = dht.runs.lock().unwrap().1;
        assert!(most <= BACKUP, "{most} lookups at once");
    }
}

/// While a restore searches, a join's holder is dialed as soon as it is found.
#[tokio::test(start_paused = true)]
async fn a_join_does_not_wait_for_a_restore() {
    let tags: Vec<Tag> = (0..28).map(|n| tag(n + 1)).collect();
    let dht = Slow { at: tagdir::held_infohash(&tag(900)), stuck: None, runs: Default::default() };
    let (mut a, (_events, mut inner, _links)) = actor(dht);
    a.fetch_recovery(tags, &[], &[]);
    let t = now_ms();
    a.fetch(vec![tag(900)]);
    while !matches!(inner.recv().await.expect("the actor"), Internal::TagPeers(..)) {}
    let ms = now_ms() - t;
    assert!(ms <= 1_000, "found after {ms} ms");
}

/// Runs the actor's inner messages and ticks for `ms`: when it chose among relays, and among how many.
async fn choices(a: &mut Actor<Slow>, events: &mut mpsc::UnboundedReceiver<NetEvent>, inner: &mut mpsc::UnboundedReceiver<Internal>, ms: u64) -> Vec<(u64, usize)> {
    let t = tokio::time::Instant::now();
    let mut tick = tokio::time::interval(Duration::from_millis(500));
    let mut chosen = Vec::new();
    while t.elapsed() < Duration::from_millis(ms) {
        tokio::select! {
            _ = tick.tick() => a.tick_anchors(now_ms()),
            i = inner.recv() => match i.expect("the actor") {
                Internal::Relays(v) => a.relays_seen(v),
                Internal::LookedUp(l) => a.looked_up(&l),
                _ => {}
            },
        }
        while let Ok(e) = events.try_recv() {
            if let NetEvent::RelaysFound { n } = e {
                chosen.push((t.elapsed().as_millis() as u64, n));
            }
        }
    }
    chosen
}

/// The search for relays looks up its two days side by side, also while a restore and many messages have
/// their places, and chooses once, when both are over. A lookup that never ends delays the choice to 5 s
/// after the first relay, not to the end of the 30 s; and if it finds nothing more, nothing is chosen again.
#[tokio::test(start_paused = true)]
async fn the_search_for_relays_takes_as_long_as_one_lookup() {
    let day = relay_id::day_of(now_ms() / 1000);
    let [today, before] = [day, day - 1].map(relay_id::swarm_infohash);
    for (stuck, from, to) in [(None, 4_000, 4_500), (Some(today), 5_250, 6_000)] {
        let (mut a, (mut events, mut inner, _links)) = actor(Slow { at: before, stuck, runs: Default::default() });
        a.reflexive = Some(HOLDER);
        a.fetch_recovery((0..28).map(|n| tag(n + 1)).collect(), &[], &[]);
        let sought: Vec<Tag> = (100..160).map(tag).collect();
        a.look_up(For::Seek, &sought, &sought);
        let chosen = choices(&mut a, &mut events, &mut inner, 29_000).await;
        assert!(matches!(chosen[..], [(t, 1)] if (from..=to).contains(&t)), "{chosen:?}, one stuck: {}", stuck.is_some());
    }
}

/// Whoever is asked on the way names a hundred addresses, all of one machine or each another's, in every
/// answer, and a thousand messages wait. Nobody answers at any of them.
#[tokio::test(start_paused = true)]
async fn nobody_points_the_dials_for_a_tag_at_somebody_for_long() {
    #[derive(Clone)]
    struct Liar {
        one: bool,
        n: Arc<Mutex<u32>>,
    }
    impl DhtApi for Liar {
        async fn bootstrapped(&self) -> bool {
            true
        }
        async fn public_v4(&self) -> Option<SocketAddrV4> {
            None
        }
        async fn local_port(&self) -> Option<u16> {
            None
        }
        async fn announce(&self, _: [u8; 20], _: Option<u16>) -> Result<(), NetError> {
            Ok(())
        }
        async fn get_peers(&self, _: [u8; 20]) -> Vec<SocketAddrV4> {
            Vec::new()
        }
        async fn get_peers_each<F: FnMut(Vec<SocketAddrV4>) + Send + 'static>(&self, _: [u8; 20], mut each: F) {
            for _ in 0..8 {
                tokio::time::sleep(Duration::from_millis(300)).await;
                let mut n = self.n.lock().unwrap();
                let v = (0..100).map(|_| {
                    *n += 1;
                    if self.one { SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 66), 1 + (*n % 60_000) as u16) } else { SocketAddrV4::new(Ipv4Addr::from(0x0A00_0000 + *n), 443) }
                });
                each(v.collect());
            }
        }
        async fn put_mutable(&self, _: MutableItem) -> Result<(), NetError> {
            Ok(())
        }
        async fn get_mutable_first<F: FnMut(&MutableItem) -> bool + Send + 'static>(&self, _: [u8; 32], _: F) -> Option<MutableItem> {
            None
        }
        async fn get_mutable_salted(&self, _: [u8; 32], _: Vec<u8>) -> Option<MutableItem> {
            None
        }
        async fn send_datagram(&self, _: Vec<u8>, _: SocketAddrV4) {}
    }
    for (one, most) in [(true, 8 + 60), (false, 64 + 2_400)] {
        let (mut a, (_events, mut inner, _links)) = actor(Liar { one, n: Default::default() });
        a.cfg.anchors = false;
        let tags: Vec<Tag> = (0..1_000).map(|n| tag(n + 1)).collect();
        let (start, mut named, mut dialed) = (now_ms(), 0, 0);
        let mut again = start;
        while now_ms() < start + 600_000 {
            if now_ms() >= again {
                a.seek(tags.clone(), Vec::new());
                again += 5_000;
            }
            match tokio::time::timeout(Duration::from_secs(1), inner.recv()).await {
                Ok(Some(Internal::TagPeers(v, sure))) => {
                    named += v.len();
                    a.dial_holders(v, Some(sure));
                    dialed += a.holder_dialing.drain().count();
                }
                Ok(Some(Internal::LookedUp(l))) => a.looked_up(&l),
                _ => {}
            }
        }
        assert!(named > 10_000, "control: {named}");
        assert!((most / 2..=most).contains(&dialed), "{dialed} dials in ten minutes, {named} named");
    }
}
