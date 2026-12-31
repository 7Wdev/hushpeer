use super::super::register_again_tests::{actor, Quiet};
use super::*;

fn at(a: u8, b: u8, port: u16) -> SocketAddrV4 {
    SocketAddrV4::new(Ipv4Addr::new(8, 8, a, b), port)
}

/// One DHT node names a thousand addresses, of one machine or of a thousand.
#[test]
fn an_answer_gives_a_few_addresses_however_many_it_names() {
    let mut one = Answers::default();
    let got = one.answer((1..=1000).map(|p| at(1, 1, p)).collect());
    assert_eq!(got.len(), EACH_MAX);
    assert_eq!(one.end().len(), IP_MAX);
    let mut many = Answers::default();
    let mut early = BTreeSet::new();
    for i in 0..20 {
        early.extend(many.answer((0..100).map(|b| at(i, b, 443)).collect()));
    }
    assert_eq!(early.len(), EARLY_MAX);
    early.extend(many.end());
    assert_eq!(early.len(), LOOKUP_MAX, "in all");
    assert!(Answers::default().answer(vec![at(1, 1, 0)]).is_empty(), "port 0");
}

/// Ten contacts that are linked still stand in the DHT, and an eleventh has come.
#[test]
fn who_is_linked_takes_no_room() {
    let linked: HashSet<SocketAddr> = (0..10).map(|i| SocketAddr::V4(at(i, 1, 443))).collect();
    let mut a = Answers::new(Arc::new(linked));
    for _ in 0..12 {
        assert!(a.answer((0..11).map(|i| at(i, 1, 443)).collect()).iter().all(|x| *x == at(10, 1, 443)));
    }
    assert_eq!(a.end(), vec![at(10, 1, 443)]);
}

/// A contact announced itself: some twenty nodes keep that. Half as many answers beside them name others,
/// a hundred each, and come first.
#[test]
fn whom_most_answers_name_is_among_those_at_the_end() {
    let honest = at(200, 200, 4_000);
    for _ in 0..50 {
        let mut a = Answers::default();
        for i in 0..10 {
            a.answer((0..100).map(|b| at(i, b, 443)).collect());
        }
        for _ in 0..12 {
            a.answer(vec![honest]);
        }
        assert_eq!(a.end()[0], honest);
    }
}

#[test]
fn one_address_is_gone_to_rarely_and_all_of_them_as_well() {
    let ip = Ipv4Addr::new(8, 8, 8, 8);
    let mut b = Budget::new(PUNCHES);
    let hour = (0..3_600u64).filter(|s| b.take(ip, true, s * 1_000)).count();
    assert!((360..=16 + 360).contains(&hour), "{hour}");
    let mut b = Budget::new(PUNCHES);
    let all = (0..60_000u64).filter(|i| b.take(Ipv4Addr::from(0x0808_0000 + *i as u32), true, i * 10)).count();
    assert!((360..=64 + 300).contains(&all), "in 10 minutes, {all}");
    assert!(b.ips.len() <= 1_100);
}

/// A contact was at an address and isn't any more; the DHT names it all the same, at each poll. It comes
/// back with another port after ten minutes.
#[test]
fn an_address_nobody_is_at_leaves_room_for_the_next_one() {
    let mut b = Budget::new(PUNCHES);
    let old = (0..600_000).step_by(PUNCH_AGAIN as usize).filter(|t| b.take(Ipv4Addr::new(8, 8, 8, 8), true, *t)).count();
    assert_eq!(old, 40, "each time");
    assert!(b.take(Ipv4Addr::new(8, 8, 8, 8), false, 600_001));
}

/// First answers take the upper half only: what most answers name in the end finds room.
#[test]
fn first_answers_do_not_use_up_the_budget() {
    let mut b = Budget::new(INVITE_DIALS);
    let early = (0..100u8).filter(|i| b.take(Ipv4Addr::new(8, 8, 1, *i), false, 1_000)).count();
    assert_eq!(early, 8);
    assert!(b.take(Ipv4Addr::new(8, 8, 2, 1), true, 1_000));
}

/// The knock and the punches that an anchor passes on, at one machine.
#[tokio::test]
async fn nobody_points_the_punches_at_somebody_for_long() {
    let (mut a, (mut ev, ..)) = actor(Quiet::default());
    let mut n = 0;
    for i in 0..200u16 {
        a.punch((0..100).map(|p| at(1, 1, 1 + i * 100 + p)).collect(), i % 2 == 0);
        a.punch_now(vec![at(1, 1, 53), at(1, 1, 80)]);
        while let Ok(e) = ev.try_recv() {
            n += if let NetEvent::Punching { targets } = e { targets } else { 0 };
        }
    }
    assert!((8..=16).contains(&n), "{n} punches");
}
