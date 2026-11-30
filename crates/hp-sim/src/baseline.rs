//! Reference protocols from the spike (`spikes/route-sim`, `Proto::Epidemic` and `Proto::Snw`
//! with ideal acks, 0 % online), run on any sized trace. Sim-only diagnostics for check 6: they
//! give the delivery upper bound (epidemic) and the classic spray-and-wait figure on the same
//! contacts and workload as `hp-route`.

use std::collections::BTreeMap;

use crate::model::{Msg, Trace, STEP_S};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Proto {
    Epidemic,
    /// Binary spray-and-wait with this many copies.
    SprayWait(u32),
}

pub struct BaseStats {
    pub delivered: usize,
    pub msgs: usize,
    pub median_min: f64,
    pub tx: u64,
}

/// The spike's `run()` contact loop for `Epidemic` / `Snw` with `ideal_acks = true` and no
/// online devices: a delivered message vanishes everywhere at once; a copy reaching the recipient
/// delivers; epidemic copies to every peer lacking it; spray-and-wait halves its tokens while
/// above 1 and otherwise waits for the recipient.
pub fn run(p: Proto, tr: &Trace, msgs: &[Msg]) -> BaseStats {
    let n = tr.home.len();
    let mut buf: Vec<BTreeMap<u32, u32>> = vec![BTreeMap::new(); n];
    let mut delivered: Vec<Option<usize>> = vec![None; msgs.len()];
    let mut tx = 0u64;
    let mut nxt = 0usize;
    for (t, pairs) in tr.steps.iter().enumerate() {
        while nxt < msgs.len() && msgs[nxt].t <= t {
            let tok = match p {
                Proto::Epidemic => 1,
                Proto::SprayWait(l) => l,
            };
            buf[msgs[nxt].src].insert(nxt as u32, tok);
            nxt += 1;
        }
        for &(a16, b16) in pairs {
            let (a, b) = (a16 as usize, b16 as usize);
            for (a, b) in [(a, b), (b, a)] {
                let ids: Vec<(u32, u32)> = buf[a].iter().map(|(&k, &v)| (k, v)).collect();
                for (id, tok) in ids {
                    let m = &msgs[id as usize];
                    if delivered[id as usize].is_some() {
                        buf[a].remove(&id);
                        continue;
                    }
                    if b == m.dst {
                        tx += 1;
                        delivered[id as usize] = Some(t);
                        buf[a].remove(&id);
                        continue;
                    }
                    if buf[b].contains_key(&id) {
                        continue;
                    }
                    match p {
                        Proto::Epidemic => {
                            tx += 1;
                            buf[b].insert(id, 1);
                        }
                        Proto::SprayWait(_) => {
                            if tok > 1 {
                                buf[a].insert(id, tok - tok / 2);
                                buf[b].insert(id, tok / 2);
                                tx += 1;
                            }
                        }
                    }
                }
            }
        }
    }
    let mut lat: Vec<f64> = delivered
        .iter()
        .enumerate()
        .filter_map(|(i, d)| d.map(|t| (t - msgs[i].t) as f64 * STEP_S as f64 / 60.0))
        .collect();
    lat.sort_by(f64::total_cmp);
    BaseStats {
        delivered: lat.len(),
        msgs: msgs.len(),
        median_min: lat.get(lat.len() / 2).copied().unwrap_or(f64::NAN),
        tx,
    }
}
