"""The teacher: a large network that learns which way a message is written, then judges real messages
for the small reader. It never leaves this directory's output: the app holds only the reader.

    python teacher.py TEXTS MODEL learn LESSON.tsv OUT.npz [START.npz]
    python teacher.py TEXTS MODEL judge TEACHER.npz ASK.tsv OUT.npy

MODEL holds model.safetensors and tokenizer.json of huggingface.co/intfloat/multilingual-e5-small
(12 layers of 384) or of multilingual-e5-base (12 layers of 768): the reader learns from the average
of both. Only the last seven layers and the new last step learn; so a lesson takes 10 to 30 minutes on
four cores.
"""

import random
import sys
import time

import jax
import jax.numpy as jnp
import numpy as np
import optax
from safetensors.numpy import load_file
from texts import read
from tokenizers import Tokenizer, Truncation

T, MODEL, WHAT = sys.argv[1:4]
HEADS, LAYERS, FROZEN, BATCH = 12, 12, 5, 32
LENGTHS = [12, 16, 24, 32, 48, 64, 96]


def tokens(texts):
    t = Tokenizer.from_file(f"{MODEL}/tokenizer.json")
    t.truncation = Truncation(max_length=LENGTHS[-1])
    t.padding = None
    return [np.array(e.ids, np.int32) for e in t.compile().encode_batch(texts)]


def load():
    """The vectors of all word pieces, which stay as they are, and everything else."""
    w = {k.removeprefix("bert."): v for k, v in load_file(f"{MODEL}/model.safetensors").items()}
    w = {k.removeprefix("roberta."): v.astype(np.float32) for k, v in w.items() if v.dtype.kind == "f"}
    width = w["embeddings.word_embeddings.weight"].shape[1]

    places = w["embeddings.position_embeddings.weight"]

    def linear(name):
        return w[name + ".weight"].T, w[name + ".bias"]

    def scale(name):
        return w[name + ".weight"], w[name + ".bias"]

    def layer(i):
        at = f"encoder.layer.{i}."
        return dict(
            q=linear(at + "attention.self.query"),
            k=linear(at + "attention.self.key"),
            v=linear(at + "attention.self.value"),
            o=linear(at + "attention.output.dense"),
            n1=scale(at + "attention.output.LayerNorm"),
            a=linear(at + "intermediate.dense"),
            b=linear(at + "output.dense"),
            n2=scale(at + "output.LayerNorm"),
        )

    p = dict(
        emb=dict(
            pos=places[len(places) % 512 :],  # XLM-R keeps the first two for itself
            typ=w["embeddings.token_type_embeddings.weight"][0],
            ln=scale("embeddings.LayerNorm"),
        ),
        layers=jax.tree.map(lambda *x: np.stack(x), *[layer(i) for i in range(LAYERS)]),
        head=(np.random.default_rng(0).normal(0, 0.02, (width, 1)).astype(np.float32), np.zeros(1, np.float32)),
    )
    return w["embeddings.word_embeddings.weight"], p


def norm(x, n):
    m = x.mean(-1, keepdims=True)
    return (x - m) / jnp.sqrt(((x - m) ** 2).mean(-1, keepdims=True) + 1e-12) * n[0] + n[1]


def linear(x, w):
    return x @ w[0] + w[1]


def forward(p, e, mask, key=None, drop=0.1):
    """How strongly each message leans to right to left. `key`: for learning, which forgets a
    tenth at random."""
    n, length, width = e.shape
    keys = jax.random.split(key, LAYERS + 1) if key is not None else jnp.zeros((LAYERS + 1, 2), jnp.uint32)

    def some(x, k):
        return x if key is None else jnp.where(jax.random.bernoulli(k, 1 - drop, x.shape), x / (1 - drop), 0)

    x = some(norm(e + p["emb"]["pos"][:length] + p["emb"]["typ"], p["emb"]["ln"]), keys[0])
    hidden = jnp.where(mask[:, None, None, :], 0.0, -1e9)

    def layer(x, one):
        w, k = one
        k1, k2 = jax.random.split(k) if key is not None else (k, k)

        def heads(y):
            return y.reshape(n, length, HEADS, width // HEADS).transpose(0, 2, 1, 3)

        q, kk, v = heads(linear(x, w["q"])), heads(linear(x, w["k"])), heads(linear(x, w["v"]))
        a = jax.nn.softmax(q @ kk.transpose(0, 1, 3, 2) / np.sqrt(width // HEADS) + hidden, -1) @ v
        x = norm(x + some(linear(a.transpose(0, 2, 1, 3).reshape(n, length, width), w["o"]), k1), w["n1"])
        return norm(x + some(linear(jax.nn.gelu(linear(x, w["a"]), approximate=False), w["b"]), k2), w["n2"]), None

    x, _ = jax.lax.scan(layer, x, (p["layers"], keys[1:]))
    mean = (x * mask[..., None]).sum(1) / mask.sum(1, keepdims=True)
    return linear(mean, p["head"])[:, 0]


def pack(ids, which):
    length = next(n for n in LENGTHS if n >= max(len(ids[i]) for i in which))
    t, m = np.full((len(which), length), 1, np.int32), np.zeros((len(which), length), bool)
    for r, i in enumerate(which):
        t[r, : len(ids[i])], m[r, : len(ids[i])] = ids[i], 1
    return t, m


def score(table, p, ids, size=64):
    run, out = jax.jit(forward), np.zeros(len(ids), np.float32)
    order = sorted(range(len(ids)), key=lambda i: len(ids[i]))
    for s in range(0, len(order), size):
        which = order[s : s + size]
        t, m = pack(ids, which + [which[-1]] * (size - len(which)))
        out[which] = np.asarray(run(p, table[t], m))[: len(which)]
    return out


def taught(path, p):
    z = np.load(path)
    return jax.tree.unflatten(jax.tree.structure(p), [z[f"arr_{i}"] for i in range(len(z.files))])


table, p = load()
if WHAT == "judge":
    teacher, ask, out = sys.argv[4:7]
    z = score(table, taught(teacher, p), tokens([t for _, _, t in read(ask)]))
    np.save(out, 1 / (1 + np.exp(-z)))
elif WHAT == "learn":
    lesson, out = sys.argv[4:6]
    if len(sys.argv) > 6:
        p = taught(sys.argv[6], p)
    rows = read(lesson)
    ids, y = tokens([t for _, _, t in rows]), np.array([y for _, y, _ in rows], np.float32)
    # Batches of messages that are about as long as each other.
    rng, batches = random.Random(3), []
    for s in range(0, len(rows) - BATCH * 50 + 1, BATCH * 50):
        some = sorted(range(s, s + BATCH * 50), key=lambda i: len(ids[i]))
        batches += [some[i : i + BATCH] for i in range(0, len(some), BATCH)]
    rng.shuffle(batches)
    steps = len(batches)
    rate = optax.warmup_cosine_decay_schedule(0, 6e-5 if table.shape[1] < 768 else 3e-5, min(100, steps // 10), steps, 3e-6)
    optimiser = optax.chain(optax.clip_by_global_norm(1.0), optax.adamw(rate, weight_decay=0.01))
    learns = dict(top=jax.tree.map(lambda a: a[FROZEN:], p["layers"]), head=p["head"])
    stays = dict(low=jax.tree.map(lambda a: a[:FROZEN], p["layers"]), emb=p["emb"])

    def join(learns, stays):
        layers = jax.tree.map(
            lambda a, b: jnp.concatenate([jax.lax.stop_gradient(a), b]), stays["low"], learns["top"]
        )
        return dict(emb=stays["emb"], layers=layers, head=learns["head"])

    @jax.jit
    def step(learns, state, e, m, y, k):
        def loss(learns):
            z = forward(join(learns, stays), e, m, k)
            return optax.sigmoid_binary_cross_entropy(z, y * 0.98 + 0.01).mean()

        value, slope = jax.value_and_grad(loss)(learns)
        change, state = optimiser.update(slope, state, learns)
        return optax.apply_updates(learns, change), state, value

    state, key, start, total = optimiser.init(learns), jax.random.key(1), time.time(), 0.0
    for n, which in enumerate(batches, 1):
        key, k = jax.random.split(key)
        t, m = pack(ids, which)
        learns, state, value = step(learns, state, table[t], m, y[which], k)
        total += float(value)
        if n % 100 == 0:
            print(f"{n} of {steps} steps, {time.time() - start:.0f} s, loss {total / 100:.3f}", flush=True)
            total = 0.0
    np.savez(out, *[np.asarray(x) for x in jax.tree.leaves(join(learns, stays))])
