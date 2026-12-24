//! M1b §5.9: a chat in which nobody writes for more than 30 days goes on. `Device::tick` cleans up
//! old post-quantum receive chains by the day of their last message, and must not take one that no
//! message has used yet: without it, no envelope of the epoch to come opens, and the session is
//! dead in that direction for good.

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::testkit::Drbg;
use hp_session::{Device, Event, Known};
use hp_wire::session::{ctype, ContentObject};

const T0: u64 = 1_764_000_000_000;
const DAY: u64 = 86_400_000;

struct Node {
    dev: Device,
    rng: Drbg,
    tag: u64,
}

impl Node {
    fn new(i: u8) -> Node {
        let dik = XWingSecretKey::from_seed(SecretBytes::from_array([i; 32]));
        let spk = XwhSecretKey::from_seed(SecretBytes::from_array([!i; 32]));
        Node { dev: Device::new([i; 32], [i; 16], dik, 1, spk), rng: Drbg::new(1, &format!("{i}")), tag: 0 }
    }
    fn known(&self) -> Known {
        let (spk_id, spk_pub) = self.dev.spk_public();
        Known { account: self.dev.account, device_id: self.dev.device_id, dik_pub: self.dev.dik_public(), spk_id, spk_pub }
    }
    fn say(&mut self, to: u8, now: u64) -> Vec<[u8; 400]> {
        self.tag += 1;
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: now, parents: vec![], payload: self.tag.to_string().into_bytes() };
        emits(&self.dev.send_content(&[to; 32], &c, now, &mut self.rng).unwrap())
    }
    fn hear(&mut self, envs: &[[u8; 400]], now: u64) -> usize {
        let mut n = 0;
        for e in envs {
            self.tag += 1;
            n += self.dev.deliver(self.tag, e, now, &mut self.rng).iter().filter(|e| matches!(e, Event::Msg { .. })).count();
        }
        n
    }
}

fn emits(ev: &[Event]) -> Vec<[u8; 400]> {
    ev.iter().filter_map(|e| if let Event::Emit { envelope, .. } = e { Some(*envelope) } else { None }).collect()
}

/// 40 days without a message, wherever the post-quantum key exchange stood.
#[test]
fn a_chat_that_rests_for_40_days_goes_on() {
    let mut dead = Vec::new();
    for n in 0..64u64 {
        let (mut a, mut b) = (Node::new(1), Node::new(2));
        a.dev.known = vec![b.known()];
        b.dev.known = vec![a.known()];
        let ev = a.dev.setup(&b.known(), None, T0, &mut a.rng).unwrap();
        b.hear(&emits(&ev), T0);
        for k in 0..n {
            let e = a.say(2, T0 + 100 + 2 * k);
            assert_eq!(b.hear(&e, T0 + 100 + 2 * k), 1);
            let e = b.say(1, T0 + 101 + 2 * k);
            assert_eq!(a.hear(&e, T0 + 101 + 2 * k), 1);
        }
        let t = T0 + 40 * DAY;
        a.dev.tick(t, &mut a.rng);
        b.dev.tick(t, &mut b.rng);
        for k in 0..20 {
            let e = a.say(2, t + 2 * k);
            let ok = b.hear(&e, t + 2 * k);
            let e = b.say(1, t + 2 * k + 1);
            if (ok, a.hear(&e, t + 2 * k + 1)) != (1, 1) {
                dead.push((n, k));
                break;
            }
        }
    }
    assert!(dead.is_empty(), "(messages before, messages after): {dead:?}");
}
