"""Trains the word reader and writes crates/hushpeer-core/src/bidi_reader.bin.

    python train.py TEXTS OUT.bin

TEXTS holds own.bin, real.bin, mix.bin and chats.bin, each made by `describe`, and chats.odds.npy,
what the teacher says of the messages of chats.bin (README.md). The reader learns the teacher's
doubts too: odds, not yes or no. The network is the
one of bidi_reader.rs: every word gets a score from its spelling, 32 facts about it, its two
neighbours and a summary of each direction's words; the message leans to the direction whose
words score higher.
"""

import sys
import time

import jax
import jax.numpy as jnp
import numpy as np
import optax

TEXTS, OUT = sys.argv[1:3]
BUCKETS, TABLE, WIDTH, WORDS, PIECES, FACTS = 16384, 16, 40, 28, 7, 32
STEPS, BATCH, RATE, DECAY, DROP, SEED = 12000, 512, 3e-3, 1e-3, 0.15, 18
# How much of a batch each kind of text is, before they are scaled to one.
SHARES = dict(mix=0.32, np=0.07, two=0.1, tag=0.08, slots=0.15, real=0.2, gen=0.08, hand=0.6)
SHARES |= dict(
    talk=1.5, frames=0.3, closers=0.1, judged=0.12, greetings=0.03, structures=0.06, mentions=0.06, combined=0.8
)

WORD = np.dtype([("facts", "<u4"), ("p", "<u2", PIECES), ("rtl", "<u2")])
RECORD = np.dtype(
    [
        ("y", "u1"),
        ("w", "u1"),
        ("set", "<u2"),
        ("n", "u1"),
        ("pad", "u1"),
        ("m", "<u4"),
        ("f", "<f4", 23),
        ("k", WORD, WORDS),
    ]
)


def load(name):
    """The records of a file, one array for each of its sets, and for each record the odds that its
    message is written from right to left."""
    records = np.fromfile(f"{TEXTS}/{name}.bin", RECORD)
    sets = open(f"{TEXTS}/{name}.bin.sets", encoding="utf8").read().split("\n")
    known = np.zeros(len(records), [("q", "f4")] + RECORD.descr)
    for field in RECORD.names:
        known[field] = records[field]
    known["q"] = records["y"]
    if name == "chats":
        known["q"] = np.load(f"{TEXTS}/chats.odds.npy")[records["m"]]
        known["y"] = known["q"] > 0.5
    return {s: known[known["set"] == i] for i, s in enumerate(sets)}


def group(name):
    """The kind of a set of made-up messages."""
    if name[0] == "s":
        return "slots"
    return name.split("-")[1] if "-" in name else "mix"


rng = np.random.default_rng(SEED)
own = load("own")
parts = {
    "gen": [(own["gen"], 1.0)],
    "hand": [(own["hand"], 1.0)],
    "real": [(records, 1.0) for records in load("real").values()],
}
aside = []
for name, records in load("chats").items():
    if name in SHARES:
        parts[name] = [(records, 1.0)]
    else:
        # A source of real messages. Every tenth line is kept to score the reader with.
        aside.append(records[records["m"] % 10 == 0])
        parts.setdefault("talk", []).append((records[records["m"] % 10 != 0], len(records) ** 0.5))
for name, records in load("mix").items():
    parts.setdefault(group(name), []).append((records, {"nar": 3, "nur": 1.5}.get(name.split("-")[0], 1.0)))

# Every set and direction weighs the same within its kind, and both directions the same in all.
whole = sum(SHARES[g] for g in parts)
flat = []
for g, sets in parts.items():
    total = sum(w for records, w in sets if len(records))
    for records, w in sets:
        for y in (0, 1):
            if len(one := records[records["y"] == y]):
                flat.append((one, SHARES[g] / whole * w / total))
side = {y: sum(w for q, w in flat if q["y"][0] == y) for y in (0, 1)}
flat = [(q, w * 0.5 / side[q["y"][0]]) for q, w in flat]
odds = np.array([w for _, w in flat])
odds /= odds.sum()
print({g: sum(len(records) for records, _ in sets) for g, sets in parts.items()}, flush=True)


def batch():
    counts = rng.multinomial(BATCH, odds)
    return inputs(np.concatenate([q[rng.integers(0, len(q), n)] for (q, _), n in zip(flat, counts) if n]))


def inputs(d):
    k = d["k"]
    return dict(
        y=d["q"],
        facts=((k["facts"][..., None] >> np.arange(FACTS)) & 1).astype("f4"),
        p=np.where(k["p"] == 65535, BUCKETS, k["p"] % BUCKETS).astype("i4"),
        rtl=k["rtl"].astype("f4"),
        mask=(np.arange(WORDS)[None] < d["n"][:, None]).astype("f4"),
    )


keys = jax.random.split(jax.random.PRNGKey(SEED), 12)


def normal(i, *shape):
    return jax.random.normal(keys[i], shape)


params = dict(
    E=normal(0, BUCKETS + 1, TABLE) * 0.1,
    W0=normal(1, TABLE, WIDTH) / TABLE**0.5,
    W1=normal(2, TABLE, WIDTH) / TABLE**0.5 * 0.5,
    W2=normal(3, TABLE, WIDTH) / TABLE**0.5 * 0.5,
    F=normal(4, FACTS, WIDTH) * 0.1,
    F1=normal(8, FACTS, WIDTH) * 0.05,
    F2=normal(9, FACTS, WIDTH) * 0.05,
    R=normal(5, 1, WIDTH) * 0.3,
    b=jnp.zeros(WIDTH),
    U=normal(6, WIDTH, WIDTH) / WIDTH**0.5,
    G=normal(7, 4 * WIDTH, WIDTH) / (4 * WIDTH) ** 0.5,
    c=jnp.zeros(WIDTH),
    v=normal(10, WIDTH, 1) * 0.1,
    vr=jnp.zeros(1),
)


def neighbour(x, k):
    """The words shifted by one: each beside the one before it (1) or after it (-1)."""
    if k > 0:
        return jnp.pad(x, ((0, 0), (1, 0), (0, 0)))[:, :-1]
    return jnp.pad(x, ((0, 0), (0, 1), (0, 0)))[:, 1:]


def score(p, x, key, learning=1.0):
    table = p["E"].at[BUCKETS].set(0.0)
    # Now and then a word's spelling, a piece of it or a fact is hidden, so that no one of them is
    # relied upon.
    a, b, c = jax.random.split(key, 3)
    hidden = jax.random.bernoulli(a, DROP * learning, x["p"].shape[:2] + (1,))
    hidden |= jax.random.bernoulli(b, 0.2 * learning, x["p"].shape)
    pieces = jnp.where(hidden, BUCKETS, x["p"])
    facts = jnp.where(jax.random.bernoulli(c, 0.05 * learning, x["facts"].shape), 0.0, x["facts"])
    mask = x["mask"][..., None]
    spelling = table[pieces].sum(2) / (PIECES**0.5) * mask
    direction = (x["rtl"][..., None] * 2 - 1) * mask
    facts = facts * mask
    h = (
        jax.nn.relu(
            spelling @ p["W0"]
            + neighbour(spelling, 1) @ p["W1"]
            + neighbour(spelling, -1) @ p["W2"]
            + facts @ p["F"]
            + neighbour(facts, 1) @ p["F1"]
            + neighbour(facts, -1) @ p["F2"]
            + direction @ p["R"]
            + p["b"]
        )
        * mask
    )
    rtl = x["rtl"][..., None] * mask
    ltr = mask - rtl

    def mean(of):
        return (h * of).sum(1) / jnp.maximum(of.sum(1), 1.0)

    def most(of):
        return (h * of).max(1)

    summary = jnp.concatenate([mean(rtl), mean(ltr), most(rtl), most(ltr)], -1)
    h2 = jax.nn.relu(h @ p["U"] + (summary @ p["G"])[:, None] + p["c"])
    s = (h2 @ p["v"])[..., 0] + direction[..., 0] * p["vr"][0]

    def best(of):
        return jax.nn.logsumexp(jnp.where(of[..., 0] > 0, s, -30.0), axis=1)

    return best(rtl) - best(ltr)


def loss(p, x, key):
    return jnp.mean(optax.sigmoid_binary_cross_entropy(score(p, x, key), x["y"] * 0.96 + 0.02))


optimiser = optax.adamw(optax.cosine_decay_schedule(RATE, STEPS), weight_decay=DECAY)
state = optimiser.init(params)


@jax.jit
def step(p, state, x, key):
    value, slope = jax.value_and_grad(loss)(p, x, key)
    change, state = optimiser.update(slope, state, p)
    return optax.apply_updates(p, change), state, value


@jax.jit
def follow(slow, p, i):
    """The average of the weights over about the last thousand steps: less hangs on the seed."""
    d = jnp.minimum(0.999, (1 + i) / (10 + i))
    return jax.tree.map(lambda a, b: d * a + (1 - d) * b, slow, p)


slow = params


def export(p):
    """13 scales and the direction's own score (f32), the table (i8), all else (i16), little endian."""
    p = {k: np.asarray(v) for k, v in p.items()}
    p["E"] = p["E"][:BUCKETS] / PIECES**0.5
    scales, body = [], b""
    for name in ["E", "W0", "W1", "W2", "F", "F1", "F2", "R", "b", "U", "G", "c", "v"]:
        a = p[name].astype("f8")
        scale = np.abs(a).max() / (127 if name == "E" else 32767)
        scales.append(scale)
        body += np.round(a / scale).astype("i1" if name == "E" else "<i2").tobytes()
    with open(OUT, "wb") as f:
        f.write(np.array(scales + [float(p["vr"][0])], "<f4").tobytes() + body)


start, key, total = time.time(), jax.random.PRNGKey(SEED + 1), 0.0
for i in range(1, STEPS + 1):
    key, k = jax.random.split(key)
    params, state, value = step(params, state, batch(), k)
    slow = follow(slow, params, i)
    total += float(value)
    if i % 400 == 0:
        print(f"{i} steps, {time.time() - start:.0f} s, loss {total / 400:.3f}", flush=True)
        total = 0.0
params = slow
export(params)

# The tenth of the real messages that was kept, where the teacher is sure.
plain = jax.jit(lambda p, x: score(p, x, key, 0.0))
d = np.concatenate(aside)
z = np.concatenate([np.asarray(plain(params, inputs(d[i : i + 4096]))) for i in range(0, len(d), 4096)])
for begun, name in ((0, "whole"), (1, "begun")):
    k = (np.abs(d["q"] - 0.5) > 0.4) & (d["w"] == begun)
    print(
        f"{name} messages read as the teacher does: {100 * np.mean((z[k] > 0) == (d['y'][k] == 1)):.2f} % of {k.sum()}"
    )
