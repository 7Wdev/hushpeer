"""Random histories against the draft's rules (draft.py).

    python draft_explore.py [seconds] [seed]

Accounts O (owner), A (admin), B, C, D, each with two devices. After a short
setup the devices split into two halves that sync only among themselves
(a fork from an early point) until a random step, then sync freely. Every
device writes from its own view. A device whose account has lost a right
writes with old parents (a late op: "rogue"), and the owner's two devices make
transfers; targets accept, and every device signs Seen for the first transfer
it gets.

  diff:<switch>     DTEXT and DTEXT with one reading changed reach different states
  final_ambiguous   with stand="final", the statuses have no solution or several
  owner             not exactly one owner who is a member, or a rank breach (DTEXT)
  rogue_stands      a late op stands under DTEXT
  unauthorised_matters  dropping ops with no right (and no standing descendant)
                    changes the state
"""
from __future__ import annotations

import random
import sys
import time
from dataclasses import replace

import draft as D
from draft import DTEXT, Draft
from model import Log, mk
from explore import shrink

DEVICES = {a: [a + "1", a + "2"] for a in "OABCD"}
ACCOUNT = {d: a for a, ds in DEVICES.items() for d in ds}

SWITCHES = {
    "stand=final": replace(DTEXT, stand="final"),
    "undecided=void": replace(DTEXT, undecided="void"),
    "setrole_add=both": replace(DTEXT, setrole_add="both"),
    "setrole_add=step4": replace(DTEXT, setrole_add="step4"),
    "transfer_sets_role": replace(DTEXT, transfer_sets_role=True),
    "owner_moves=transfer": replace(DTEXT, owner_moves="transfer"),
    "unaccepted_voids=False": replace(DTEXT, unaccepted_voids=False),
    "fields=fieldwise": replace(DTEXT, fields="fieldwise"),
    "seen_count=device": replace(DTEXT, seen_count="device"),
    "seen_tie=none": replace(DTEXT, seen_tie="none"),
    "seen_pairs=any": replace(DTEXT, seen_pairs="any"),
}


def state(ops, cfg=DTEXT):
    S, n, d = D.outcome(ops, cfg)
    return S, n, d


def key(S):
    return D.dkey(S)


def describe(S):
    if S is None:
        return "no solution"
    roles = " ".join(f"{a}:{r[0]}" for a, r in sorted(S.roles.items()))
    pol = ",".join(f"{k}={v}" for k, v in sorted(S.policy.items()))
    prof = ",".join(f"{k}={v}" for k, v in sorted(S.profile.items()))
    fl = (" BREACH: " + "; ".join(S.flags)) if S.flags else ""
    return (f"owner={S.owner} [{roles}] muted={','.join(sorted(S.muted)) or '-'} "
            f"policy[{pol}] profile[{prof}]{fl}")


def setup():
    g = mk("O", "O1", "Create", name="g")
    ops, last = [g], g
    for a in "ABCD":
        last = mk("O", "O1", "Add", [last], member=a)
        ops.append(last)
    last = mk("O", "O1", "SetRole", [last], member="A", role="admin")
    ops.append(last)
    return ops


def heads(log):
    ps = set()
    for o in log.ops.values():
        ps |= o.preds
    return [h for h in log.order if h not in ps]


def view(ops):
    S, n, d = state(ops)
    return d.log, S, d


def candidates(acc, rng):
    others = [a for a in DEVICES if a != acc]
    c = []
    for m in others + ["N", "M"]:
        c += [("Add", dict(member=m))]
    for m in others:
        c += [("Remove", dict(member=m)), ("Mute", dict(member=m, cutoff=rng.randrange(9))),
              ("Unmute", dict(member=m)), ("SetRole", dict(member=m, role="admin")),
              ("SetRole", dict(member=m, role="member")), ("TransferOwner", dict(to=m))]
    c += [("Devices", dict(revoke=rng.choice(DEVICES[acc])))]
    c += [("Leave", {}), ("SetProfile", dict(name=rng.choice("pqr"))),
          ("SetProfile", dict(picture=rng.choice("xyz"))),
          ("SetPolicy", dict(send=rng.choice(["all", "admins_only"]))),
          ("SetPolicy", dict(add_members=rng.choice(["all", "admins"])))]
    return c


def pick(acc, dev, S, preds, rng, nonce, log):
    c = candidates(acc, rng)
    rng.shuffle(c)
    for kind, args in c:
        if kind == "Leave" and rng.random() < 0.7:
            continue
        o = mk(acc, dev, kind, preds, nonce=nonce, **args)
        if D.permitted(o, S, DTEXT, log):
            return o
    return None


def state_at(log, h):
    sub = log.sub(log.anc[h] | {h})
    return Draft(sub, DTEXT).run()


def history(rng, steps):
    base = setup()
    ops = {o.h: o for o in base}
    known = {d: set(ops) for d in ACCOUNT}
    devs = list(ACCOUNT)
    rng.shuffle(devs)
    half = {d: i % 2 for i, d in enumerate(devs)}
    join_at = rng.randrange(steps + 1)
    rogue, nonce, seen_by = set(), 0, {}
    for step in range(steps):
        d = rng.choice(devs)
        acc = ACCOUNT[d]
        x = rng.random()
        if x < 0.3:
            pool = [e for e in devs if step >= join_at or half[e] == half[d]]
            known[d] |= known[rng.choice(pool)]
            continue
        log, S, dr = view([ops[h] for h in known[d]])
        nonce += 1
        # Seen for the first transfer this device gets; Accept if it is the target
        for h in log.order:
            o = log.ops[h]
            if o.kind == "TransferOwner" and d not in seen_by:
                seen_by[d] = h
                s = mk(acc, d, "Seen", heads(log), nonce=nonce, transfer=h)
                ops[s.h] = s
                known[d].add(s.h)
                break
        for h in log.order:
            o = log.ops[h]
            if o.kind == "TransferOwner" and o.arg("to") == acc and not any(
                    log.ops[x].kind == "Accept" and log.ops[x].arg("transfer") == h
                    for x in log.order) and rng.random() < 0.6:
                nonce += 1
                lg = Log([ops[x] for x in known[d]])
                a = mk(acc, d, "Accept", heads(lg), nonce=nonce, transfer=h)
                ops[a.h] = a
                known[d].add(a.h)
                break
        if x < 0.45:
            # a late op: from a past point where this account could do more
            pts = list(log.order)
            p = rng.choice(pts)
            S0 = state_at(log, p)
            then = D.RANK_OF_ROLE.get(S0.roles.get(acc), 4)
            now = D.RANK_OF_ROLE.get(S.roles.get(acc), 4)
            if now <= then and d not in S.revoked:
                continue                       # it lost nothing since p
            o = pick(acc, d, S0, [p], rng, nonce, None)
            if o is None or D.permitted(replace_preds(o, heads(log)), S, DTEXT, None):
                continue
            ops[o.h] = o
            rogue.add(o.h)
            for e in rng.sample(devs, rng.randrange(1, 4)):
                known[e] |= {o.h} | log.anc[p] | {p}
            known[d].add(o.h)
            continue
        if acc not in S.roles:
            continue
        o = pick(acc, d, S, heads(log), rng, nonce, log)
        if o is None:
            continue
        ops[o.h] = o
        known[d].add(o.h)
    return list(ops.values()), rogue


def replace_preds(o, preds):
    return mk(o.author, o.device, o.kind, preds, nonce=o.nonce, **dict(o.args))


def checks(ops, rogue):
    found = {}
    S, _, d = state(ops)
    for name, cfg in SWITCHES.items():
        S2, n2, _ = state(ops, cfg)
        if name == "stand=final" and n2 != 1:
            found["final_ambiguous"] = lambda xs: state(xs, SWITCHES["stand=final"])[1] != 1
            continue
        if key(S2) != key(S):
            found[f"diff:{name}"] = (lambda cfg: lambda xs: _differs(xs, cfg))(cfg)
    if _owner_bad(S):
        found["owner"] = lambda xs: _owner_bad(state(xs)[0])
    rs = {h for h in rogue if d.status.get(h)}
    if rs:
        found["rogue_stands"] = (lambda rs: lambda xs: any(
            state(xs)[2].status.get(h) for h in rs if h in {o.h for o in xs}))(rs)
    if _unauthorised_matters(ops):
        found["unauthorised_matters"] = _unauthorised_matters
    return found


def _differs(xs, cfg):
    a, na, _ = state(xs)
    b, nb, _ = state(xs, cfg)
    return nb == 1 and key(a) != key(b)


def _owner_bad(S):
    if S is None:
        return False
    owners = [a for a, r in S.roles.items() if r == "owner"]
    return S.owner not in S.roles or len(owners) != 1 or bool(S.flags)


def _unauthorised_matters(xs):
    S, n, d = state(xs)
    log = d.log
    drop = set()
    for h in log.order:
        d._fold_cache.clear()
        if not d.right(h) and not any(d.status[x] for x in log.order if h in log.anc[x]):
            drop |= {h} | {x for x in log.order if h in log.anc[x]}
    if not drop:
        return False
    S2, _, _ = state([o for o in xs if o.h not in drop])
    return key(S2) != key(S)


def main():
    secs = float(sys.argv[1]) if len(sys.argv) > 1 else 120
    seed = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    rng = random.Random(seed)
    t0 = time.time()
    counts, examples, runs, nrogue = {}, {}, 0, 0
    while time.time() - t0 < secs:
        ops, rogue = history(rng, rng.randrange(6, 16))
        runs += 1
        nrogue += len(rogue)
        for kind, shows in checks(ops, rogue).items():
            counts[kind] = counts.get(kind, 0) + 1
            if kind not in examples:
                try:
                    examples[kind] = shrink(ops, shows)
                except Exception as e:     # a shrink step that breaks a reading
                    examples[kind] = ops
                    print(f"shrink of {kind} stopped: {e!r}")
    print(f"{runs} histories, {nrogue} late ops, {time.time() - t0:.0f} s, seed {seed}")
    for kind in sorted(counts):
        print(f"  {kind:28} {counts[kind]:5}  ({100 * counts[kind] / runs:.1f} %)")
    for kind in sorted(examples):
        ops = examples[kind]
        print(f"\n== {kind}: {len(ops)} ops")
        print(Log(ops).show())
        rows = [("DTEXT", DTEXT)]
        if kind.startswith("diff:"):
            rows.append(("SWITCH", SWITCHES[kind[5:]]))
        if kind == "final_ambiguous":
            rows.append(("final", SWITCHES["stand=final"]))
        for name, cfg in rows:
            S, n, d = state(ops, cfg)
            rej = ",".join(d.log.label(h) for h in d.log.order if not d.status.get(h)) or "-"
            print(f"  {name:7} solutions={n} rejected[{rej}] {describe(S)}")


if __name__ == "__main__":
    main()
