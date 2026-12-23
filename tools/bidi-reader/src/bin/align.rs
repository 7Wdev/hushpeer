//! `align <pairs.tsv> <links.tsv>`: which word of a sentence is which word of its translation.
//!
//! In: `id <TAB> English <TAB> translation`. Out: `id <TAB> i-j i-j ...` (word i of the English is
//! word j of the translation). IBM model 2 with a preference for the diagonal (as `fast_align`),
//! learnt from the pairs themselves in both directions, the two grown together from what they
//! agree on.

use std::collections::HashMap;
use std::io::Write;
fn bare(w: &str) -> String {
    let w: String = w
        .chars()
        .filter(|c| c.is_alphanumeric())
        .collect::<String>()
        .to_lowercase();
    let w: String = w
        .chars()
        .filter(|c| !('\u{064b}'..='\u{0652}').contains(c))
        .map(|c| match c {
            'أ' | 'إ' | 'آ' => 'ا',
            'ة' => 'ه',
            'ى' => 'ي',
            c => c,
        })
        .collect();
    for p in ["وال", "بال", "فال", "كال", "لل", "ال"] {
        if let Some(r) = w.strip_prefix(p)
            && r.chars().count() > 2
        {
            return r.to_string();
        }
    }
    if w.is_empty() { "#".into() } else { w }
}
type Pair = (Vec<u32>, Vec<u32>);
// the best source word (or none) for each target word
fn train(pairs: &[Pair]) -> Vec<Vec<Option<usize>>> {
    let mut t: HashMap<(u32, u32), f32> = HashMap::new();
    let diag = |i: usize, n: usize, j: usize, m: usize| {
        (-4.0 * ((i as f32 + 0.5) / n as f32 - (j as f32 + 0.5) / m as f32).abs()).exp()
    };
    const NONE: u32 = u32::MAX;
    for round in 0..6 {
        let mut c: HashMap<(u32, u32), f32> = HashMap::new();
        let mut total: HashMap<u32, f32> = HashMap::new();
        for (e, f) in pairs {
            for (j, &g) in f.iter().enumerate() {
                let z: f32 = (0..e.len()).map(|i| diag(i, e.len(), j, f.len())).sum();
                let p: Vec<f32> = std::iter::once((NONE, 0.08))
                    .chain(
                        e.iter()
                            .enumerate()
                            .map(|(i, &x)| (x, 0.92 * diag(i, e.len(), j, f.len()) / z)),
                    )
                    .map(|(x, d)| {
                        d * if round == 0 {
                            1.0
                        } else {
                            t.get(&(x, g)).copied().unwrap_or(1e-7)
                        }
                    })
                    .collect();
                let s: f32 = p.iter().sum();
                for (x, p) in std::iter::once(NONE).chain(e.iter().copied()).zip(&p) {
                    if p / s > 1e-4 {
                        *c.entry((x, g)).or_default() += p / s;
                        *total.entry(x).or_default() += p / s
                    }
                }
            }
        }
        t = c
            .into_iter()
            .map(|((x, g), n)| ((x, g), (n + 0.01) / (total[&x] + 10.0)))
            .collect();
    }
    pairs
        .iter()
        .map(|(e, f)| {
            f.iter()
                .enumerate()
                .map(|(j, &g)| {
                    let z: f32 = (0..e.len()).map(|i| diag(i, e.len(), j, f.len())).sum();
                    let mut best = (0.08 * t.get(&(NONE, g)).copied().unwrap_or(1e-7), None);
                    for (i, &x) in e.iter().enumerate() {
                        let p = 0.92 * diag(i, e.len(), j, f.len()) / z * t.get(&(x, g)).copied().unwrap_or(1e-9);
                        if p > best.0 {
                            best = (p, Some(i))
                        }
                    }
                    best.1
                })
                .collect()
        })
        .collect()
}
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let text = std::fs::read_to_string(&a[1]).unwrap();
    let mut ids: HashMap<String, u32> = HashMap::new();
    let mut id = |w: &str| {
        let b = bare(w);
        let n = ids.len() as u32;
        *ids.entry(b).or_insert(n)
    };
    let mut names = vec![];
    let mut pairs: Vec<Pair> = vec![];
    for l in text.lines() {
        let mut p = l.split('\t');
        let (n, e, f) = (p.next().unwrap(), p.next().unwrap(), p.next().unwrap());
        names.push(n);
        pairs.push((e.split(' ').map(&mut id).collect(), f.split(' ').map(&mut id).collect()))
    }
    let back: Vec<Pair> = pairs.iter().map(|(e, f)| (f.clone(), e.clone())).collect();
    let (one, two) = std::thread::scope(|s| {
        let h = s.spawn(|| train(&back));
        (train(&pairs), h.join().unwrap())
    });
    let mut out = std::io::BufWriter::new(std::fs::File::create(&a[2]).unwrap());
    for ((n, f), e) in names.iter().zip(one).zip(two) {
        // f[j] = Some(i), e[i] = Some(j)
        let u: Vec<(usize, usize)> = f
            .iter()
            .enumerate()
            .filter_map(|(j, i)| i.map(|i| (i, j)))
            .chain(e.iter().enumerate().filter_map(|(i, j)| j.map(|j| (i, j))))
            .collect();
        let mut links: Vec<(usize, usize)> = f
            .iter()
            .enumerate()
            .filter_map(|(j, i)| i.filter(|&i| e[i] == Some(j)).map(|i| (i, j)))
            .collect();
        loop {
            let before = links.len();
            for &(i, j) in &u {
                if links.contains(&(i, j)) {
                    continue;
                }
                let near = links.iter().any(|&(a, b)| a.abs_diff(i) <= 1 && b.abs_diff(j) <= 1);
                let free = !links.iter().any(|&(a, _)| a == i) || !links.iter().any(|&(_, b)| b == j);
                if near && free {
                    links.push((i, j))
                }
            }
            if links.len() == before {
                break;
            }
        }
        links.sort();
        writeln!(
            out,
            "{n}\t{}",
            links
                .iter()
                .map(|(i, j)| format!("{i}-{j}"))
                .collect::<Vec<_>>()
                .join(" ")
        )
        .unwrap();
    }
}
