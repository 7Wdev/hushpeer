//! M2 step 0 (brief decision 2): the ported contact trace equals the spike's for every A1 seed,
//! both roaming settings. The expected hashes are the output of
//! `spikes/route-sim` `cargo run --release -- trace-hash`.

use hp_sim::model::{trace, trace_hash};

const SPIKE: [(u64, f64, usize, &str); 6] = [
    (1, 0.05, 197_130, "87d0532d51105952e4bd7345d8580b2bfac985b1107ec8113e76468949a65778"),
    (2, 0.05, 250_553, "c4e8b7b36715beca004a979baba92ad252174ee65472c710501553c0ae4e0261"),
    (3, 0.05, 253_782, "a119abdc8edf56185405a3f9234f9f1fab486304cf6d8414559d995555bee617"),
    (101, 0.15, 164_828, "4c123944cdc90c87fd685a6100ec60f4eacd523115815da43985b9c6926f8090"),
    (102, 0.15, 185_953, "3739e2978bee5b168a459a4318209fe52171ff4ffb9865fd86cb5e78b83cf745"),
    (103, 0.15, 174_802, "e6c528b92d4e4f578d42d530da83debfbcfb39bd3944b4232bd87b6a46a6f0bb"),
];

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

#[test]
fn contact_traces_equal_the_spike() {
    for (seed, roam, pairs, want) in SPIKE {
        let t = trace(seed, roam);
        let n: usize = t.steps.iter().map(|s| s.len()).sum();
        let got = hex(&trace_hash(&t));
        println!("seed {seed} roam {roam}: {} steps, {n} contact pairs, trace {got}", t.steps.len());
        assert_eq!(n, pairs, "seed {seed}: pair count");
        assert_eq!(got, want, "seed {seed}: trace hash");
    }
}

/// The run setup (online set, friends, mailboxes, messages) equals the spike's: output of
/// `spikes/route-sim` `cargo run --release -- setup-hash`.
#[test]
fn run_setup_equals_the_spike() {
    use hp_sim::model::{setup, setup_hash};
    let want = [
        (1u64, 0.05, 0.0, "4ac59293d5f6350acd3fafacf64430bbeb8610e79b5f28e6a35aa705e77d1dbc"),
        (2, 0.05, 0.0, "30d3b0c1e69c69dcc3093ac739744970d95fe334c1cefb7379e7e4d399ab4cb8"),
        (3, 0.05, 0.0, "b51f8d0b471440375d7e2eb445f8f21c1ed7aaf497c364b7c40787b73f59dccb"),
        (1, 0.05, 0.1, "4ffd0cd5ceedc1376c9aa7ebaabba733d37937a361eef762048b45a821cc45c8"),
        (1, 0.05, 0.3, "a948511fca8e322fdc40f482af6f397578ffbde7c23b513f2fe85862765be317"),
        (101, 0.15, 0.0, "967e7c49da2ed43fd3d521bee7076ce15996745a7f2a8fa4b836c40d48127dc3"),
    ];
    for (seed, roam, frac, h) in want {
        let t = trace(seed, roam);
        let s = setup(seed, &t.home, frac);
        assert_eq!(hex(&setup_hash(&s)), h, "seed {seed} online {frac}");
    }
}
