//! Brief item 1 (HLD §16 row M1): two accounts with two devices each exchange 10 000 messages
//! (all four devices sending, mixed sizes) through a channel with 20 % loss and resend, reordering
//! within a window of 50 and 5 % duplication. Every message must be delivered exactly once on
//! every intended device, duplicates rejected, and the final graphs identical. 5 seeds.
//! M4c (spec §7 A2): the same channel with more channel steps per send (so the queue stays short
//! and round trips are quick) crosses at least two HQC rekey epochs (30 and 60) on every pair of
//! devices within 10 000 messages. With 3 steps per send (the M1 test) the queue grows all run
//! long and the Braid reaches only epoch 3–4.

use hp_crypto::{SecretBytes, XWingSecretKey, XwhSecretKey};
use hp_session::testkit::Drbg;
use hp_session::{Device, Event, Known};
use hp_wire::consts::ENVELOPE_LEN;
use hp_wire::session::{ctype, ContentObject};
use rand_core::Rng;

pub fn device(name: &str, account: [u8; 32]) -> Device {
    let n = name.as_bytes();
    let mut id = [0u8; 16];
    id[..n.len()].copy_from_slice(n);
    let seed = |k: u8| {
        let mut s = [k; 32];
        s[..n.len()].copy_from_slice(n);
        SecretBytes::from_array(s)
    };
    Device::new(account, id, XWingSecretKey::from_seed(seed(1)), 1, XwhSecretKey::from_seed(seed(2)))
}

pub fn known(d: &Device) -> Known {
    let (spk_id, spk_pub) = d.spk_public();
    Known { account: d.account, device_id: d.device_id, dik_pub: d.dik_public(), spk_id, spk_pub }
}

pub struct Net {
    pub devs: Vec<Device>,
    pub rngs: Vec<Drbg>,
    /// (envelope, destination index, attempt)
    pub queue: Vec<([u8; ENVELOPE_LEN], usize)>,
    pub net: Drbg,
    pub t: u64,
    pub ok: Vec<u64>,
    pub dup: Vec<u64>,
    pub other: Vec<(usize, &'static str)>,
}

pub const A: [u8; 32] = [0xA1; 32];
pub const B: [u8; 32] = [0xB2; 32];

impl Net {
    pub fn new(seed: u64) -> Self {
        let names = ["A1", "A2", "B1", "B2"];
        let mut devs: Vec<Device> = names.iter().map(|n| device(n, if n.starts_with('A') { A } else { B })).collect();
        let ks: Vec<Known> = devs.iter().map(known).collect();
        for (i, d) in devs.iter_mut().enumerate() {
            d.known = ks.iter().enumerate().filter(|(j, _)| *j != i).map(|(_, k)| k.clone()).collect();
        }
        let rngs = names.iter().map(|n| Drbg::new(seed, n)).collect();
        Self { devs, rngs, queue: vec![], net: Drbg::new(seed, "net"), t: 1_764_000_000_000, ok: vec![0; 4], dup: vec![0; 4], other: vec![] }
    }

    fn idx(&self, id: &[u8; 16]) -> usize {
        self.devs.iter().position(|d| &d.device_id == id).unwrap_or(0)
    }

    /// Queues the envelopes of `ev`, sent by `from`; broadcast chunks go to `recips`.
    pub fn queue(&mut self, ev: &[Event], recips: &[usize]) {
        for e in ev {
            if let Event::Emit { envelope, to } = e {
                match to {
                    Some(id) => {
                        let j = self.idx(&id.device);
                        self.queue.push((*envelope, j));
                    }
                    None => {
                        for &j in recips {
                            self.queue.push((*envelope, j));
                        }
                    }
                }
            }
        }
    }

    pub fn setup_all(&mut self) {
        for (a, b) in [(0, 2), (0, 3), (0, 1), (1, 2), (1, 3), (2, 3)] {
            let k = known(&self.devs[b]);
            let ev = self.devs[a].setup(&k, None, self.t, &mut self.rngs[a]).unwrap();
            self.queue(&ev, &[]);
        }
    }

    /// One channel step: picks one of the first 50 queued envelopes; 20 % lost (and re-queued at
    /// the end: the harness resends), 5 % delivered twice.
    pub fn step(&mut self) {
        if self.queue.is_empty() {
            return;
        }
        let w = self.queue.len().min(50);
        let i = (self.net.next_u32() as usize) % w;
        let (env, to) = self.queue.remove(i);
        self.t += 1;
        let r = self.net.next_u32() % 100;
        if r < 20 {
            self.queue.push((env, to));
            return;
        }
        let times = if r < 25 { 2 } else { 1 };
        for _ in 0..times {
            let tag = self.t;
            let ev = self.devs[to].deliver(tag, &env, self.t, &mut self.rngs[to]);
            for e in &ev {
                if let Event::Recv { result, .. } = e {
                    match *result {
                        "ok" => self.ok[to] += 1,
                        "dup" => self.dup[to] += 1,
                        "held" => {}
                        other => self.other.push((to, other)),
                    }
                }
            }
        }
    }

    pub fn send(&mut self, from: usize, len: usize) {
        let to_acc = if self.devs[from].account == A { B } else { A };
        let parents = self.devs[from].graphs.get(&to_acc).map(|g| g.parents_for_new()).unwrap_or_default();
        let mut text = vec![0u8; len];
        self.net.fill_bytes(&mut text);
        for b in text.iter_mut() {
            *b = b'a' + (*b % 26);
        }
        self.t += 1;
        let c = ContentObject { ctype: ctype::TEXT, sent_ms: self.t, parents, payload: text };
        let ev = self.devs[from].send_content(&to_acc, &c, self.t, &mut self.rngs[from]).unwrap();
        // the shared chunks are the peer's: an own device gets its own, named (orch, 7975901764)
        let recips: Vec<usize> = (0..4).filter(|&j| self.devs[j].account == to_acc).collect();
        self.queue(&ev, &recips);
    }
}

/// Returns the Braid epoch each device reached with each peer device (its furthest session).
fn run(seed: u64, messages: usize, steps_per_send: usize) -> Vec<u64> {
    let mut n = Net::new(seed);
    n.setup_all();
    for _ in 0..200 {
        n.step();
    }
    let mut sent = 0;
    while sent < messages {
        let from = (n.net.next_u32() % 4) as usize;
        let len = match n.net.next_u32() % 10 {
            0 => 400 + (n.net.next_u32() % 800) as usize, // multi-bundle (pointer)
            _ => 1 + (n.net.next_u32() % 200) as usize,
        };
        n.send(from, len);
        sent += 1;
        for _ in 0..steps_per_send {
            n.step();
        }
    }
    let mut guard = 0;
    while !n.queue.is_empty() {
        n.step();
        guard += 1;
        assert!(guard < 10_000_000, "channel does not drain");
    }
    // every device holds every message exactly once, in the same order
    let orders: Vec<Vec<[u8; 8]>> = n.devs.iter().map(|d| d.graphs.get(if d.account == A { &B } else { &A }).map(|g| g.order()).unwrap_or_default()).collect();
    for (i, o) in orders.iter().enumerate() {
        assert_eq!(o.len(), messages, "device {i} holds {} of {messages}", o.len());
    }
    for o in &orders[1..] {
        assert_eq!(o, &orders[0], "graphs differ");
    }
    assert!(n.other.is_empty(), "unexpected results: {:?}", &n.other[..n.other.len().min(10)]);
    let dups: u64 = n.dup.iter().sum();
    assert!(dups > 0, "duplicates were injected");
    // M4c A2: the Braid epoch each device reached with each peer device (its furthest session)
    let mut reached: Vec<u64> = Vec::new();
    for d in &n.devs {
        let mut peers: Vec<[u8; 16]> = d.sessions.iter().map(|s| s.peer_device).collect();
        peers.sort();
        peers.dedup();
        for p in peers {
            reached.push(d.sessions.iter().filter(|s| s.peer_device == p).map(|s| s.spqr.braid.epoch()).max().unwrap_or(0));
        }
    }
    println!("seed {seed}, {steps_per_send} steps per send: Braid epoch reached per device pair {reached:?}");
    println!("seed {seed}: {messages} messages; ok per device {:?}; duplicates rejected {:?}", n.ok, n.dup);
    // M1-review D8/D9: the engine_state blob (unsealed bytes per device) must not grow with the
    // number of messages; the graph and seen_envelope are rows, counted separately
    let sizes: Vec<usize> = n.devs.iter().map(|d| d.save().len()).collect();
    let msgs: Vec<usize> = n.devs.iter().map(|d| d.graphs.values().map(|g| g.nodes.len()).sum()).collect();
    let seen: Vec<usize> = n.devs.iter().map(|d| d.seen_envelopes()).collect();
    println!("seed {seed}: engine_state per device {sizes:?} B; rows: messages {msgs:?}, seen_envelope {seen:?}");
    reached
}

#[test]
fn exchange_10000_messages_5_seeds() {
    let messages: usize = std::env::var("HP_EXCHANGE_MESSAGES").ok().and_then(|v| v.parse().ok()).unwrap_or(10_000);
    for seed in 1..=5 {
        run(seed, messages, 3);
    }
}

/// M4c A2: 10 000 messages, same channel (20 % loss and resend, reordering within 50, 5 %
/// duplication), 8 channel steps per send; every device pair crosses rekey epochs 30 and 60.
#[test]
fn exchange_10000_messages_across_two_rekey_epochs() {
    for seed in [11, 12] {
        let reached = run(seed, 10_000, 8);
        assert!(reached.iter().all(|&e| e > 60), "seed {seed}: every device pair crosses rekey epochs 30 and 60: {reached:?}");
    }
}
