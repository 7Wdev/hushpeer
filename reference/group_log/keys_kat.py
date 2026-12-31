"""Vectors for the key rule (M5b-layouts §4.3 with spec §6.3, orch's V13 of 2026-12-31), so that the
other side's group log can be checked: every history that keys_cases.py runs, and small random
histories of keys_v13.py (members add, O and admins promote, Leaves beside promotions).

    python keys_kat.py [inputs_path [answers_path]]
        defaults: ../vectors/m5b-keys-v13-inputs.kat and ../transcripts/m5b-keys/m5b-keys-v13.kat

V13 = the tenth draft's §4.3 with orch's sentences (V9, V10), the circle's narrow cure and a revoked
device's Leave (V11), then (i) to (iv) of 2026-12-31 with (iv) on, and (v'): a Leave's key counts
also by the list of a standing SetRole of level 1 of its author beside it, by what the Leave has
seen, unless a Devices that counts by that list revokes its device and hasn't seen the Leave.
draft2.py's §6.3 (the eighth draft with the pruning from the last reign back) under it.

Format, one case after another, a blank line between:
    case <name>
    op <name> <author> <device> <kind> after=<names|-> key=<key> [<field>=<value> ...]
        in the order in which they came to the app; a device's true key is "k:<device>";
        keys=<device>:<key>,... (a list; "-" empty); transfer=<op name>; join=<join key or ->;
        revoke=<device or ->
    session <account> <device> <key>              what that device said of itself (rule 3)
    manifest <account> <device> ...                (only where not the default: <account>1 to 3)
    ask                                            (inputs file)
    state owner=<a> <account>:<o|a|m> ... [muted=...] [policy=...]   (answers file, and:)
    keys <account> <device>:<key>,...              keys that count for an operation written now,
                                                   without revoked devices, for each account in
    stands <op names>                              the operations that stand
    no_effect <op names>                           Devices, Leave, TransferOwner, Accept without effect
                                                   (rule 4: the key; an Accept that starts no reign)
    void <op name>=<reason> ...                    5(a) to 5(f), or "no right" (rule 4, keys too)
"""
from __future__ import annotations

import os
import random
import sys
from contextlib import redirect_stdout
import io

import draft2 as D2
import keys as K
import keys_cases as KC
import keys_v13 as V13
from draft2 import TEXT
from draft2_cases import describe

KCFG = K.V13
RECORDED = []


def record():
    orig = K.KeyGroup.__init__

    def init(self, ops, cfg=TEXT, arrival=None, limit=8, sessions=None, kcfg=K.KTEXT, manifests=None,
             inert=frozenset()):
        if cfg == TEXT and not inert:
            arr = tuple(arrival) if arrival is not None else tuple(o.h for o in ops)
            RECORDED.append((CURRENT[0], list(ops), arr, dict(sessions or {}), manifests))
        orig(self, ops, cfg, arrival, limit, sessions, kcfg, manifests, inert)
    K.KeyGroup.__init__ = init
    return orig


CURRENT = [""]


def fmt_val(k, v, names):
    if k == "keys":
        return ",".join(f"{d}:{kk}" for d, kk in v) or "-"
    if k == "transfer":
        return names[v]
    if v is None:
        return "-"
    return str(v)


def rows(ops, arrival, sessions, manifests):
    by = {o.h: o for o in ops}
    names = {h: f"op{i}" for i, h in enumerate(arrival)}
    out = []
    for h in arrival:
        o = by[h]
        after = ",".join(sorted(names[p] for p in o.preds)) or "-"
        args = " ".join(f"{k}={fmt_val(k, v, names)}" for k, v in o.args if k != "key")
        out.append(f"op {names[h]} {o.author} {o.device} {o.kind} after={after} key={o.arg('key')}" +
                   (f" {args}" if args else ""))
    for (a, d), k in sorted(sessions.items()):
        out.append(f"session {a} {d} {k}")
    for a, devs in sorted((manifests or {}).items()):
        if set(devs) != {f"{a}1", f"{a}2", f"{a}3"}:
            out.append(f"manifest {a} {' '.join(sorted(devs))}")
    return out, names


def answer(ops, arrival, sessions, manifests, names):
    g = K.KeyGroup(ops, TEXT, list(arrival), sessions=sessions, kcfg=KCFG, manifests=manifests)
    sts = g.run()
    if len(sts) != 1:
        return [f"state none ({len(sts)} solutions)"]
    S, sol = sts[0]
    g2 = K.KeyGroup(ops, TEXT, list(arrival), sessions=sessions, kcfg=KCFG, manifests=manifests)
    w, ok = g2.walk()
    assert ok and g2.final(w).key() == S.key(), "the walk disagrees"
    out = ["state " + describe(S).strip()]
    g.st = sol
    for a in sorted(S.roles):
        out.append(f"keys {a} " + (",".join(f"{d}:{k}" for d, k in g.keys_now(a)) or "-"))
    stand = [names[h] for h in arrival if g.log.ops[h].kind not in D2.RULE2 and sol[h]]
    out.append("stands " + (" ".join(stand) or "-"))
    g.st = sol
    ne = [names[h] for h in arrival if g.log.ops[h].kind in ("Devices", "Leave", "TransferOwner", "Accept")
          and g._no_effect(h)]
    out.append("no_effect " + (" ".join(ne) or "-"))
    why = g.why_void(sol)
    out.append("void " + (" ".join(f"{names[h]}={str(w).replace(' ', '_')}" for h, w in
                                   sorted(why.items(), key=lambda x: arrival.index(x[0]))) or "-"))
    return out


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    ipath = sys.argv[1] if len(sys.argv) > 1 else os.path.join(here, "..", "vectors", "m5b-keys-v13-inputs.kat")
    apath = sys.argv[2] if len(sys.argv) > 2 else os.path.join(here, "..", "transcripts", "m5b-keys", "m5b-keys-v13.kat")
    record()
    KC.KC = K.V13
    for name, f in KC.CASES.items():
        CURRENT[0] = name
        with redirect_stdout(io.StringIO()):
            try:
                f()
            except AssertionError:
                pass
    seen, cases = set(), []
    for name, ops, arr, sess, man in RECORDED:
        key = (arr, tuple(sorted(sess.items())), repr(sorted((man or {}).items())))
        if key in seen:
            continue
        seen.add(key)
        cases.append((name, ops, arr, sess, man))
    rng = random.Random(20261231)
    rnd = []
    while len(rnd) < 80:
        mode = rng.choice(["", "beside", "honest"])
        ops = V13.history(rng, mode)
        if sum(1 for o in ops if o.kind not in D2.RULE2) > 16:
            continue
        rnd.append((f"random_{len(rnd)}_{mode or 'back'}", ops, tuple(o.h for o in ops), {}, None))
    head = __doc__.split("Format,")[0].rstrip().splitlines()
    fmt = ("Format," + __doc__.split("Format,")[1]).rstrip().splitlines()
    hl = ["# " + l.replace("\u00a7", "s.").replace("\u2019", "'") if l else "#" for l in head + [""] + fmt]
    ins, ans = list(hl), list(hl)
    count = {}
    for name, ops, arr, sess, man in cases + rnd:
        count[name] = count.get(name, 0) + 1
        cname = name if name.startswith("random_") else f"{name}.{count[name]}"
        r, names = rows(ops, arr, sess, man)
        ins += ["", f"case {cname}"] + r + ["ask"]
        ans += ["", f"case {cname}"] + r + answer(ops, arr, sess, man, names)
    for path, lines in ((ipath, ins), (apath, ans)):
        os.makedirs(os.path.dirname(path), exist_ok=True)
        text = "\n".join(lines) + "\n"
        text.encode("ascii")
        with open(path, "w", encoding="ascii", newline="\n") as fh:
            fh.write(text)
    print(f"{len(cases)} histories from the cases, {len(rnd)} random -> {ipath}, {apath}")


if __name__ == "__main__":
    main()
