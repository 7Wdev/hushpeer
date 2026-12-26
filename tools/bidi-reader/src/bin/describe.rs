//! `describe <texts.tsv> <out> <beginnings>`: texts as the app's reader sees them, for `train.py`.
//!
//! In: `set <TAB> 1 for right to left or 0 <TAB> text`. Out: a record for each text and for this many
//! random beginnings of it (as it looks while it is typed); the names of the sets go to
//! `<out>.sets`. A record is: label u8, writing u8, set u16, words u8, unused u8, line u32, 23 f32
//! (the evidence of `bidi_intent.rs`, kept for experiments), and for each of 28 words facts u32,
//! 7 pieces u16, right to left u16; all little endian.

use hushpeer_core::bidi_intent::*;
use hushpeer_core::bidi_reader::*;
use std::io::Write;
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let text = std::fs::read_to_string(&a[1]).unwrap();
    let begun: usize = a[3].parse().unwrap();
    let lines: Vec<(usize, &str)> = text.lines().enumerate().collect();
    let mut sets: Vec<&str> = lines.iter().filter_map(|l| l.1.split('\t').next()).collect();
    sets.sort();
    sets.dedup();
    let parts: Vec<Vec<u8>> = std::thread::scope(|s| {
        let hs: Vec<_> = lines
            .chunks(lines.len().div_ceil(4).max(1))
            .map(|c| {
                let sets = &sets;
                s.spawn(move || {
                    let mut out: Vec<u8> = vec![];
                    let mut put = |set: usize, y: u8, m: usize, t: &str, writing: bool| {
                        let e = evidence(t, &tokenize(t), 0.0);
                        if e.rtl_words == 0 || e.ltr_words == 0 {
                            return;
                        }
                        let f = if writing { e.so_far } else { e.features };
                        let w = reader_words(t, writing);
                        out.extend([y, u8::from(writing)]);
                        out.extend((set as u16).to_le_bytes());
                        out.extend([w.len() as u8, 0]);
                        out.extend((m as u32).to_le_bytes());
                        for v in f.as_array().into_iter().take(23) {
                            out.extend(v.to_le_bytes())
                        }
                        for i in 0..MOST_WORDS {
                            let w = w.get(i).copied().unwrap_or(Word {
                                rtl: false,
                                pieces: [u16::MAX; PIECES],
                                facts: 0,
                            });
                            out.extend(w.facts.to_le_bytes());
                            for p in w.pieces {
                                out.extend(p.to_le_bytes())
                            }
                            out.extend(u16::from(w.rtl).to_le_bytes());
                        }
                    };
                    for &(m, l) in c {
                        let mut p = l.splitn(3, '\t');
                        let (Some(s), Some(y), Some(t)) = (p.next(), p.next(), p.next()) else {
                            continue;
                        };
                        let set = sets.binary_search(&s).unwrap();
                        let y = u8::from(y == "1");
                        put(set, y, m, t, false);
                        if begun > 0 {
                            let ends: Vec<usize> = t.char_indices().map(|c| c.0).skip(3).collect();
                            let mut h = m as u64 ^ 0x9E37;
                            for _ in 0..begun {
                                h = h.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
                                if ends.is_empty() {
                                    break;
                                }
                                let mut e = ends[(h >> 33) as usize % ends.len()];
                                // half of them end at a word
                                if h >> 63 == 1 {
                                    e = t[e..].find(' ').map_or(t.len(), |k| e + k + (h >> 62 & 1) as usize)
                                }
                                put(set, y, m, &t[..e], true)
                            }
                        }
                    }
                    out
                })
            })
            .collect();
        hs.into_iter().map(|h| h.join().unwrap()).collect()
    });
    let mut f = std::fs::File::create(&a[2]).unwrap();
    for p in parts {
        f.write_all(&p).unwrap()
    }
    std::fs::write(format!("{}.sets", a[2]), sets.join("\n")).unwrap();
}
