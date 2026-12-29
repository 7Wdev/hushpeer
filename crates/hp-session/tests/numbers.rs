//! M1b §3.7: which session a device sends in, and when one takes the place of another, over a link
//! that delays, loses and reorders. The property in every scenario: a message whose envelope arrived
//! opens, at once or once its session's setup is there; and both ends end in one session.
//!
//! The scenarios are those in which an earlier rule lost messages that had arrived (issue #1,
//! 7980247088, 7980633669, 7981283274; `reference/session/sessions_v3.py`).

use std::collections::{BTreeMap, BTreeSet};

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::session::Status;
use hp_session::testkit::Drbg;
use hp_session::{Device, Event, Known};
use hp_wire::consts::{MAX_SKIPPED_KEYS, SESSIONS_HELD_MAX, SESSION_NUMBER_LIMIT, SETUP_RESEND};
use hp_wire::session::{ctype, ContentObject};
use rand_core::Rng;

const T0: u64 = 1_764_000_000_000;
const SEC: u64 = 1000;
const MIN: u64 = 60 * SEC;
const HOUR: u64 = 60 * MIN;
const DAY: u64 = 24 * HOUR;
type Env = [u8; 400];

/// One direction of the link: up or down, delay from..=to in ms, loss in percent.
#[derive(Clone, Copy)]
struct Link {
    up: bool,
    delay: (u64, u64),
    loss: u32,
}

const FAST: Link = Link { up: true, delay: (SEC, 2 * SEC), loss: 0 };
const DOWN: Link = Link { up: false, ..FAST };

/// Two devices, 0 and 1, and the link between them.
struct Sim {
    dev: [Device; 2],
    rng: [Drbg; 2],
    dice: Drbg,
    now: u64,
    /// Each device's clock minus the true time.
    clock: [i64; 2],
    /// The link from device `i` to the other.
    link: [Link; 2],
    /// (arrival, order) → (to, envelope, the message it carries: none for a setup's fragment).
    way: BTreeMap<(u64, u64), (usize, Env, Option<String>)>,
    count: u64,
    /// Per receiver, the messages whose envelope arrived, and those that opened.
    arrived: [BTreeSet<String>; 2],
    opened: [BTreeSet<String>; 2],
    /// Setups sent (first ones and copies) per device.
    setups: [u32; 2],
    /// How many messages went when `sends_no_setup` said so.
    alone: u32,
}

impl Sim {
    fn new(seed: u64) -> Sim {
        let mk = |i: u8| Device::new([i + 1; 32], [i + 1; 16], XWingSecretKey::from_seed(SecretBytes::from_array([i + 1; 32])), 1, XwhSecretKey::from_seed(SecretBytes::from_array([!i; 32])));
        let mut dev = [mk(0), mk(1)];
        let known = |d: &Device| {
            let (spk_id, spk_pub) = d.spk_public();
            Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
        };
        let k = [known(&dev[0]), known(&dev[1])];
        dev[0].known = vec![k[1].clone()];
        dev[1].known = vec![k[0].clone()];
        let rng = [Drbg::new(seed, "a"), Drbg::new(seed, "b")];
        let none = || [BTreeSet::new(), BTreeSet::new()];
        Sim { dev, rng, dice: Drbg::new(seed, "link"), now: T0, clock: [0; 2], link: [FAST; 2], way: BTreeMap::new(), count: 0, arrived: none(), opened: none(), setups: [0; 2], alone: 0 }
    }
    /// A session that device 0 started, with a message read each way.
    fn started(seed: u64) -> Sim {
        let mut s = Sim::new(seed);
        s.setup(0);
        s.wait(MIN);
        for from in [1, 0] {
            s.say(from);
            s.wait(MIN);
        }
        s
    }
    fn at(&self, i: usize) -> u64 {
        self.now.saturating_add_signed(self.clock[i])
    }
    fn post(&mut self, from: usize, ev: Vec<Event>, text: Option<&str>) {
        let mut frags = 0;
        for e in ev {
            let Event::Emit { envelope, .. } = e else { continue };
            let frag = envelope[0] == hp_wire::session::ETYPE_SETUP;
            frags += u32::from(frag);
            let l = self.link[from];
            let (d, loss) = (l.delay.0 + self.dice.next_u64() % (l.delay.1 - l.delay.0 + 1), self.dice.next_u32() % 100 < l.loss);
            if l.up && !loss {
                self.count += 1;
                self.way.insert((self.now + d, self.count), (1 - from, envelope, if frag { None } else { text.map(str::to_string) }));
            }
        }
        self.setups[from] += frags.div_ceil(19);
    }
    fn setup(&mut self, from: usize) {
        let to = self.dev[from].known[0].clone();
        let t = self.at(from);
        let ev = self.dev[from].setup(&to, None, t, &mut self.rng[from]).unwrap();
        self.post(from, ev, None);
    }
    fn say(&mut self, from: usize) {
        self.count += 1;
        let text = format!("{} {}", self.count, from);
        let t = self.at(from);
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: t, parents: vec![], payload: text.clone().into_bytes() };
        let to = self.dev[1 - from].account;
        // what was read, for own devices only, goes only if no setup goes along (M5a §4.1)
        let alone = self.dev[from].sends_no_setup(&to, &self.dev[1 - from].device_id);
        let ev = self.dev[from].send_content(&to, &c, t, &mut self.rng[from]).unwrap();
        let frags = ev.iter().any(|e| matches!(e, Event::Emit { envelope, .. } if envelope[0] == hp_wire::session::ETYPE_SETUP));
        assert!(!(alone && frags), "a setup went along");
        self.alone += u32::from(alone);
        assert!(!ev.iter().any(|e| matches!(e, Event::NoSession { .. })), "a session to send in");
        self.post(from, ev, Some(&text));
    }
    /// Lets `ms` pass; what arrives in it is delivered.
    fn wait(&mut self, ms: u64) {
        let end = self.now + ms;
        while let Some((&(t, n), _)) = self.way.first_key_value() {
            if t > end {
                break;
            }
            let Some((to, env, text)) = self.way.remove(&(t, n)) else { break };
            self.now = t;
            self.arrived[to].extend(text);
            let at = self.at(to);
            for e in self.dev[to].deliver(n, &env, at, &mut self.rng[to]) {
                if let Event::Msg { content, .. } = e {
                    let c = ContentObject::decode(&content).unwrap();
                    assert!(self.opened[to].insert(String::from_utf8(c.payload.clone()).unwrap()), "opened once");
                }
            }
        }
        self.now = end;
    }
    fn tick(&mut self) {
        for i in 0..2 {
            let t = self.at(i);
            let ev = self.dev[i].tick(t, &mut self.rng[i]);
            self.post(i, ev, None);
        }
    }
    /// Messages each way, `gap` apart.
    fn chat(&mut self, rounds: u32, gap: u64) {
        for _ in 0..rounds {
            for i in 0..2 {
                self.wait(gap);
                self.say(i);
            }
        }
    }
    fn active(&self, i: usize) -> [u8; 16] {
        self.dev[i].active_session(&self.dev[1 - i].account, &self.dev[1 - i].device_id).unwrap()
    }
    fn number(&self, i: usize) -> u64 {
        let id = self.active(i);
        self.dev[i].sessions.iter().find(|s| s.id == id).unwrap().number
    }
    /// How many messages arrived at `to` and never opened.
    fn lost(&self, to: usize) -> usize {
        self.arrived[to].difference(&self.opened[to]).count()
    }
    /// The link is good from here on, for a few days with ticks: nothing that arrived is lost, and
    /// both ends are in one session.
    fn check(&mut self, why: &str) {
        self.link = [FAST; 2];
        for _ in 0..5 {
            self.chat(3, 4 * HOUR);
            self.tick();
        }
        self.wait(DAY);
        assert_eq!((self.lost(0), self.lost(1)), (0, 0), "{why}: messages that arrived and never opened");
        assert_eq!(self.active(0), self.active(1), "{why}: one session");
        for d in &self.dev {
            assert!(d.sessions.len() <= SESSIONS_HELD_MAX as usize, "{why}: {} sessions", d.sessions.len());
        }
    }
    /// The device lost every session and what it knew of them, as after a block and an unblock.
    fn forget(&mut self, i: usize) {
        let peer = self.dev[1 - i].account;
        self.dev[i].block(peer);
        self.dev[i].blocked.clear();
    }
}

/// Sends until the device goes on in a new session; how many messages that took.
fn until_new(s: &mut Sim, from: usize, gap: u64) -> u32 {
    let old = s.active(from);
    for k in 1..=MAX_SKIPPED_KEYS + 5 {
        s.wait(gap);
        s.say(from);
        if s.active(from) != old {
            return k;
        }
    }
    panic!("no new session")
}

/// The case that was 51 before: a long run is read only at its start, is then answered, and the
/// next chain begins with losses.
#[test]
fn a_run_after_an_answer() {
    let mut s = Sim::new(1);
    s.setup(0);
    s.wait(MIN);
    s.link[0].up = false;
    for _ in 0..1999 {
        s.say(0);
    }
    s.say(1);
    s.wait(MIN);
    for _ in 0..2 {
        s.say(0);
    }
    s.link[0].up = true;
    for _ in 0..50 {
        s.say(0);
        s.wait(SEC);
    }
    s.check("after an answer");
}

/// The new session's setup is lost, and the peer answers in the old one: the setup goes again by
/// itself, and what was held opens.
#[test]
fn a_lost_setup_goes_again_whatever_the_peer_answers() {
    for loss in [0, 30] {
        for seed in 0..4 {
            let mut s = Sim::started(seed);
            s.link[0].up = false;
            until_new(&mut s, 0, SEC);
            s.link = [Link { loss, delay: (SEC, 30 * SEC), up: true }; 2];
            s.chat(40, 5 * MIN);
            s.check(&format!("{loss} % loss, seed {seed}"));
        }
    }
}

/// Both ends write long runs with a fixed delay, so both start a new session before either has the
/// other's; then they write in lockstep.
#[test]
fn both_start_a_new_one_at_once_and_write_in_lockstep() {
    let mut s = Sim::started(3);
    s.link = [Link { up: true, delay: (2 * HOUR, 2 * HOUR), loss: 0 }; 2];
    for _ in 0..2100 {
        s.wait(SEC);
        s.say(0);
        s.say(1);
    }
    s.link = [Link { up: true, delay: (30 * SEC, 30 * SEC), loss: 0 }; 2];
    for _ in 0..1200 {
        s.wait(30 * SEC);
        s.say(0);
        s.say(1);
    }
    s.wait(3 * HOUR);
    s.check("lockstep");
    assert!(s.setups[0] <= 16 && s.setups[1] <= 16, "{:?}", s.setups);
}

/// Three messages a second after a setup that was lost: its copies come long before the receiver's
/// hold (1 000 envelopes) is full.
#[test]
fn a_fast_run_after_a_lost_setup_fits_the_hold() {
    for (seed, loss) in [(1, 0), (2, 0), (3, 30), (4, 30)] {
        let mut s = Sim::started(seed);
        s.link[0].up = false;
        until_new(&mut s, 0, 333);
        s.link[0] = Link { up: true, delay: (SEC, 5 * SEC), loss };
        for _ in 0..1500 {
            s.wait(333);
            s.say(0);
        }
        s.check(&format!("seed {seed}, {loss} % loss"));
    }
}

/// B starts a new session whose setup is lost, then A's greater one arrives: B moves over, and
/// what it sent in its own still opens, since that setup goes again too (20 of 20 were lost).
#[test]
fn a_session_superseded_before_its_setup_got_through() {
    for seed in 0..4 {
        let mut s = Sim::started(seed);
        s.link = [Link { up: true, delay: (2 * HOUR, 2 * HOUR), loss: 0 }; 2];
        s.link[1].up = false;
        until_new(&mut s, 1, SEC);
        s.link[1].up = true;
        for _ in 0..20 {
            s.wait(SEC);
            s.say(1);
        }
        // A's number is greater: it doesn't know B's
        s.wait(MIN);
        s.setup(0);
        s.wait(3 * HOUR);
        assert_eq!(s.active(0), s.active(1), "seed {seed}: B moved over");
        assert_eq!(s.lost(0), 20, "held at A until the setup comes");
        s.check(&format!("seed {seed}"));
    }
}

/// B loses every session, and its clock may read earlier than when it made the old ones, so that
/// its new session has a smaller number: A still learns of it from `known`.
#[test]
fn a_peer_that_forgot_with_any_clock() {
    for (before, after) in [(0, 0), (365 * DAY as i64, 0), (0, -30 * DAY as i64)] {
        for a_writes_first in [false, true] {
            let mut s = Sim::new(7);
            s.clock[1] = before;
            s.setup(1);
            s.wait(MIN);
            s.chat(5, MIN);
            s.wait(HOUR);
            let old = s.active(0);
            s.forget(1);
            s.clock[1] = after;
            s.setup(1);
            if a_writes_first {
                // still in the old session, which B no longer holds
                s.say(0);
            }
            s.wait(MIN);
            let forgotten = s.dev[0].sessions.iter().find(|x| x.id == old).unwrap();
            assert!(forgotten.forgotten && forgotten.leaving == Some(0) && forgotten.status == Status::Retired);
            let started = s.setups[0];
            let mark = s.arrived[1].clone();
            s.chat(300, 30 * SEC);
            s.wait(MIN);
            // the one message sent in what B had forgotten is all that B can't open
            let lost: Vec<_> = s.arrived[1].difference(&s.opened[1]).filter(|m| !mark.contains(*m)).collect();
            assert!(lost.is_empty(), "clock {before} then {after}: {lost:?}");
            assert_eq!((s.lost(0), s.setups[0] - started), (0, 1), "one new session is enough");
            assert_eq!(s.active(0), s.active(1));
            assert_ne!(s.active(0), old);
        }
    }
}

/// A's first setup comes hours late, after both have gone on in B's session. It looks as if A had
/// forgotten that one: B leaves it, and the new session it starts at once brings both together
/// (100 to 157 messages were lost without).
#[test]
fn a_late_first_setup() {
    for ticks in [false, true] {
        for hours in [2, 30, 60] {
            let mut s = Sim::new(5);
            s.link[0].delay = (hours * HOUR, hours * HOUR);
            s.setup(0);
            for _ in 0..3 {
                s.wait(SEC);
                s.say(0);
            }
            s.link[0] = FAST;
            s.setup(1);
            for _ in 0..hours * 4 {
                s.chat(1, 7 * MIN);
            }
            for _ in 0..10 {
                s.chat(20, 36 * MIN);
                if ticks {
                    s.tick();
                }
            }
            s.check(&format!("{hours} h late, ticks {ticks}"));
        }
    }
}

/// The same made by the copies themselves: a simultaneous start at 30 % loss, over days.
#[test]
fn simultaneous_starts_at_30_percent_loss() {
    for seed in 0..12 {
        let mut s = Sim::new(seed);
        s.link = [Link { up: true, delay: (SEC, 30 * SEC), loss: 30 }; 2];
        s.setup(0);
        if seed % 3 == 0 {
            s.wait(SEC);
        }
        s.setup(1);
        for _ in 0..6 {
            s.chat(72, 10 * MIN);
            s.tick();
        }
        s.check(&format!("seed {seed}"));
    }
}

/// Both renew at 30 % loss, again and again: long runs both ways.
#[test]
fn both_renew_at_30_percent_loss() {
    for seed in 0..4 {
        let mut s = Sim::started(seed);
        s.link = [Link { up: true, delay: (SEC, MIN), loss: 30 }; 2];
        for run in 0..3 {
            for _ in 0..1700 {
                s.wait(20 * SEC);
                s.say((run + seed as usize) % 2);
                if s.dice.next_u32().is_multiple_of(3) {
                    s.say((run + seed as usize + 1) % 2);
                }
            }
            s.tick();
        }
        s.check(&format!("seed {seed}"));
    }
}

/// A writes 5 900 messages while B is off for days; B comes back, writes in the oldest session, and
/// reads all of them.
#[test]
fn three_sessions_while_the_peer_is_off() {
    for days in [2, 5] {
        let mut s = Sim::started(6);
        let oldest = s.active(0);
        s.link[0] = Link { up: true, delay: (days * DAY, days * DAY + HOUR), loss: 0 };
        s.link[1].up = false;
        for _ in 0..5900 {
            s.wait(20 * SEC);
            s.say(0);
        }
        s.tick();
        assert_eq!(s.dev[0].sessions.len(), 3);
        assert_eq!(s.dev[0].sessions.iter().filter(|x| x.leaving.is_some()).count(), 0, "B was heard in none of the greater ones");
        assert!(s.dev[0].sessions.iter().any(|x| x.id == oldest));
        s.link = [FAST; 2];
        s.say(1);
        s.wait(days * DAY + 2 * HOUR);
        s.check(&format!("{days} days"));
    }
}

/// A session of the peer's own that comes late, while an old one, the one in use and a new one are
/// held: the one that the peer seems to have forgotten, and still sends in, isn't the one that goes
/// (322 messages were lost in one run with three sessions at most, the leaving one first).
#[test]
fn the_forgotten_session_stays_while_the_peer_sends_in_it() {
    let mut s = Sim::started(11);
    // B's own setup takes hours, and A starts a greater one, which both use
    s.link[1].delay = (10 * HOUR, 10 * HOUR);
    s.setup(1);
    s.say(1);
    s.link[1] = FAST;
    s.wait(5 * SEC);
    s.setup(0);
    s.wait(MIN);
    s.chat(3, MIN);
    let used = s.active(0);
    assert_eq!(s.active(1), used);
    s.wait(10 * HOUR);
    let x = s.dev[0].sessions.iter().find(|x| x.id == used).unwrap();
    assert!(x.forgotten && x.leaving.is_some(), "B's late setup says so");
    // A's new one is lost at first, and B goes on in the old one for a day
    s.link[0].up = false;
    s.say(0);
    for _ in 0..200 {
        s.wait(7 * MIN);
        s.say(1);
    }
    s.wait(MIN);
    assert_eq!((s.active(1), s.lost(0)), (used, 0));
    s.check("the late one");
}

/// With `SESSIONS_HELD_MAX` held and none leaving, a new session takes the place of the smallest that
/// was never answered, not of the smallest one of all: B still sends in that.
#[test]
fn the_one_the_peer_was_heard_in_stays_when_a_new_one_needs_room() {
    let mut s = Sim::started(14);
    let heard = s.active(0);
    s.link[0].up = false;
    let mut made = Vec::new();
    let n = SESSIONS_HELD_MAX as usize;
    for _ in 0..n + 2 {
        s.wait(SEC);
        s.setup(0);
        made.push(s.active(0));
    }
    let held: BTreeSet<_> = s.dev[0].sessions.iter().map(|x| x.id).collect();
    assert_eq!(held, made[made.len() - (n - 1)..].iter().copied().chain([heard]).collect());
    s.say(1);
    s.wait(MIN);
    assert_eq!(s.lost(0), 0);
    s.check("many in a row");
}

/// A session that the peer has forgotten makes no other one leave: what was heard in it says nothing
/// of the others. A started three that B never got, and B's second setup F comes, then its first, X.
/// F makes one of the three leave; but X makes F the forgotten one, and none of the other three is
/// below one that B was heard in then.
#[test]
fn a_forgotten_session_makes_no_other_leave() {
    let mut s = Sim::new(13);
    s.link[0].up = false;
    s.link[1].delay = (HOUR, HOUR);
    s.setup(1);
    s.link[1] = FAST;
    let x = s.active(1);
    for _ in 0..3 {
        s.wait(SEC);
        s.setup(0);
    }
    s.wait(10 * SEC);
    s.setup(1);
    let f = s.active(1);
    s.wait(MIN);
    s.wait(HOUR);
    let of = |id| s.dev[0].sessions.iter().find(|y| y.id == id).map(|y| (y.leaving, y.forgotten));
    assert_eq!((of(f), of(x)), (Some((Some(0), true)), Some((None, false))));
    assert_eq!((s.dev[0].sessions.len(), s.dev[0].sessions.iter().filter(|y| y.leaving.is_none()).count()), (5, 3));
    s.check("X, F and three that never arrived");
}

/// The setup of a new session arrives in part, and the rest only after the 72 h that parts are kept:
/// the copy that comes then completes, though its first fragments are the same bytes as before.
#[test]
fn a_setup_in_part_doesnt_stop_a_later_copy() {
    let mut s = Sim::started(12);
    s.link[0].up = false;
    until_new(&mut s, 0, SEC);
    s.wait(DAY);
    // a copy goes; its last fragment is lost
    s.link[0].up = true;
    s.say(0);
    let last = *s.way.iter().filter(|(_, v)| v.2.is_none()).map(|(k, _)| k).next_back().unwrap();
    s.way.remove(&last);
    s.wait(MIN);
    assert_eq!(s.lost(1), 1);
    s.link[0].up = false;
    for _ in 0..4 {
        s.wait(DAY);
        s.tick();
    }
    s.link[0].up = true;
    s.say(0);
    s.wait(MIN);
    assert_eq!((s.active(0), s.lost(1)), (s.active(1), 1), "only the message that waited 72 h for its setup is gone");
}

/// The number: the clock's seconds, but above every one known, whoever started that session; and it
/// goes with the contact.
#[test]
fn the_number_grows_whatever_the_clock_does() {
    let mut s = Sim::new(8);
    s.setup(0);
    s.wait(MIN);
    assert_eq!((s.number(0), s.number(1)), (T0 / 1000, T0 / 1000));
    // B's clock is 10 years behind
    s.clock[1] = -3650 * DAY as i64;
    s.setup(1);
    s.wait(MIN);
    assert_eq!((s.number(0), s.number(1)), (T0 / 1000 + 1, T0 / 1000 + 1));
    // and then a year ahead
    s.clock[1] = 365 * DAY as i64;
    s.setup(1);
    let ahead = s.at(1) / 1000;
    s.wait(MIN);
    s.setup(0);
    s.wait(MIN);
    assert_eq!((s.number(0), s.number(1)), (ahead + 1, ahead + 1));
    // no session is left after a block, and nothing of the number either
    let peer = (s.dev[1].account, s.dev[1].device_id);
    assert_eq!(s.dev[0].highest_number(&peer.0, &peer.1), ahead + 1);
    s.forget(0);
    assert_eq!(s.dev[0].highest_number(&peer.0, &peer.1), 0);
}

/// A crafted setup with the last number there is: it opens, the chat goes on in it, and the end that
/// is left without a number starts none, but keeps sending.
#[test]
fn the_last_number() {
    let mut s = Sim::new(9);
    s.setup(0);
    s.wait(MIN);
    let peer = s.dev[1].known[0].clone();
    s.dev[1].set_highest_number(&peer.account, &peer.device_id, SESSION_NUMBER_LIMIT - 2);
    s.setup(1);
    s.wait(MIN);
    assert_eq!((s.number(0), s.number(1)), (SESSION_NUMBER_LIMIT - 1, SESSION_NUMBER_LIMIT - 1));
    let to = s.dev[0].known[0].clone();
    assert!(s.dev[0].setup(&to, None, T0, &mut s.rng[0]).is_err());
    let used = s.active(0);
    for _ in 0..MAX_SKIPPED_KEYS + 10 {
        s.say(0);
        s.wait(SEC);
    }
    assert_eq!((s.active(0), s.lost(1)), (used, 0));
}

/// Rule 4: a user writes a few times, the setup is lost, and nothing more is written. A copy goes
/// by itself at the first tick at or after its time, and all of it opens.
#[test]
fn a_lost_setup_goes_again_without_another_message() {
    let mut s = Sim::new(31);
    s.link[0] = DOWN;
    s.setup(0);
    s.link = [FAST; 2];
    for _ in 0..10 {
        s.say(0);
    }
    let resend = SETUP_RESEND.as_millis() as u64;
    s.wait(resend - 1);
    s.tick();
    s.wait(1 + resend / 4);
    assert_eq!((s.setups[0], s.opened[1].len()), (1, 0), "not before its time");
    s.tick();
    s.wait(MIN);
    assert_eq!((s.setups[0], s.opened[1].len()), (2, 10));
}

/// A peer that is gone gets eight or nine copies in the three days after the last envelope, at doubling
/// distances, and then none; also when the clock is set back meanwhile. The next envelope takes one
/// along again.
#[test]
fn the_copies_that_go_by_themselves_end() {
    for back in [0, 20 * DAY as i64] {
        let mut s = Sim::new(32);
        s.setup(0);
        s.link[0] = DOWN;
        s.say(0);
        let mut copies = Vec::new();
        for m in 1..10 * 24 * 60 {
            if m == 5 {
                s.clock[0] -= back;
            }
            s.wait(MIN);
            let t = s.at(0);
            let frags = s.dev[0].tick(t, &mut s.rng[0]).iter().filter(|e| matches!(e, Event::Emit { .. })).count();
            assert!(frags == 0 || frags == 19, "a whole copy");
            if frags > 0 {
                copies.push(m);
            }
        }
        let late = if back > 0 { 5 } else { 0 };
        // each after its distance and at most a quarter more (§6.7 point 3), by the minute
        let mut last = late;
        for (m, d) in copies.iter().zip([10, 20, 40, 80, 160, 320, 640, 1_280, 1_440]) {
            assert!((d..=d + d / 4 + 1).contains(&(m - last)), "{copies:?}");
            last = *m;
        }
        // the last one 3 days after the envelope at the latest, so 8 or 9 of them
        assert!((8..=9).contains(&copies.len()) && last <= 4_320 + late, "{copies:?}");
        if copies.len() == 8 {
            assert!(last + 1_440 + 360 > 4_320, "{copies:?}");
        }
        let before = s.setups[0];
        s.link[0] = FAST;
        s.say(0);
        assert_eq!(s.setups[0], before + 1);
        s.wait(MIN);
        assert_eq!(s.lost(1), 0);
    }
}

/// Chance: everything above at once. Losses, delays up to a day, long runs, lost clocks, a contact
/// that forgets, extra setups, days without a message.
#[test]
fn chance() {
    let mut alone = 0;
    for seed in 0..24 {
        let mut s = Sim::started(100 + seed);
        let mut forgot = false;
        // one clock is wrong, by up to 30 days either way
        s.clock[(seed % 2) as usize] = (u64::from(s.dice.next_u32() % 60) * DAY) as i64 - 30 * DAY as i64;
        for _ in 0..8 {
            for i in 0..2 {
                let slow = [(SEC, 2 * SEC), (SEC, 30 * MIN), (HOUR, 20 * HOUR)][(s.dice.next_u32() % 3) as usize];
                s.link[i] = Link { up: !s.dice.next_u32().is_multiple_of(5), delay: slow, loss: [0, 10, 40][(s.dice.next_u32() % 3) as usize] };
            }
            match s.dice.next_u32() % 8 {
                0 => s.setup(0),
                1 => s.setup(1),
                2 => {
                    let i = (s.dice.next_u32() % 2) as usize;
                    s.forget(i);
                    s.setup(i);
                    forgot = true;
                }
                _ => {}
            }
            let share = [1, 10, 50, 90, 99][(s.dice.next_u32() % 5) as usize];
            for _ in 0..s.dice.next_u32() % 900 {
                let gap = u64::from(s.dice.next_u32() % 60_000);
                s.wait(gap);
                let from = usize::from(s.dice.next_u32() % 100 < share);
                s.say(from);
                for d in &s.dev {
                    for x in &d.sessions {
                        assert!(x.ec.pn + x.ec.ns <= MAX_SKIPPED_KEYS, "seed {seed}");
                    }
                }
            }
            s.tick();
        }
        s.wait(DAY);
        if forgot {
            // what was sent in a session the other end had thrown away can't open; from here on
            // everything does
            s.link = [FAST; 2];
            for _ in 0..3 {
                s.chat(3, 5 * HOUR);
            }
            s.wait(MIN);
            for a in &mut s.arrived {
                a.clear();
            }
        }
        s.check(&format!("seed {seed}"));
        alone += s.alone;
    }
    assert!(alone > 24 * 500, "messages without a setup are the rule: {alone}");
}
