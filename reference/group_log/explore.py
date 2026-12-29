"""Try to break the group log's rules with random histories.

    python explore.py [seconds] [seed]

Devices write operations from their own view of the log, sync with each other
at random (partitions that merge in any order), and removed members with a
changed app write operations with old predecessors, sending different ones to
different devices. For every history the union is checked:

  text_ambiguous     the text as written (TEXT) has no solution or several
  proposed_ambiguous the same under PROPOSED (should never happen)
  diff:<switch>      TEXT and TEXT with one reading changed reach different states
  leak:<reading>     a removed member holds the secret in force although a rotation
                     followed its Remove (one who left is not counted: the text
                     rotates only on Remove)
  rotation_owed:<r>  a removed member holds it because no applied rotation
                     followed its Remove (Remove and RotateSecret are two ops)
  owner:<reading>    not exactly one owner who is a member, or a rank breach
  pred_rejected      under the local reading an op is applied that would not be
                     permitted once its ancestors carry their statuses in the whole log
  rule5              a replayer that recomputes only when an op sorts before the tip
                     (ALGORITHMS §13 step 5, literally) ends elsewhere than full replay
  unauthorised_matters  removing ops whose author lacked the role in their own
                     predecessor state (and whose descendants are all rejected)
                     changes the state

The first example of each kind is shrunk to a short history and printed.
"""
from __future__ import annotations

import random
import sys
import time
from dataclasses import replace

import model as M
from model import Log, Resolver, TEXT, PROPOSED, mk, permitted

DEVICES = {"O": ["O1", "O2"], "A": ["A1"], "B": ["B1", "B2"], "C": ["C1"],
           "D": ["D1"], "N": ["N1"]}
ACCOUNT = {d: a for a, ds in DEVICES.items() for d in ds}

SWITCHES = {
    "tie=lower_hash": replace(TEXT, tie="lower_hash"),
    "pred_state=global": replace(TEXT, pred_state="global"),
    "mute_voids=all_but_leave": replace(TEXT, mute_voids="all_but_leave"),
    "mute_voids=none": replace(TEXT, mute_voids="none"),
    "raise_guard": replace(TEXT, raise_guard=True),
    "transfer=first": replace(TEXT, transfer="first"),
    "transfer=both_void": replace(TEXT, transfer="both_void"),
    "rotate_void": replace(TEXT, rotate_void=True),
    "fields=fieldwise": replace(TEXT, fields="fieldwise"),
    "fields=whole": replace(TEXT, fields="whole"),
    "old_owner=member": replace(TEXT, old_owner_becomes="member"),
    "leave_void_by_transfer": replace(TEXT, leave_void_by_transfer=True),
    "transfer_needs_target": replace(TEXT, transfer_needs_target=True),
    "setrole_spares_owner": replace(TEXT, setrole_spares_owner=True),
    "voider=authorised": replace(TEXT, voider="authorised"),
}


# --------------------------------------------------------------------------
# outcomes

def outcome(ops, cfg):
    """(state key, solutions) or (None, 0) if the reading has no solution."""
    M.Resolver._local_cache.clear()
    log = Log(ops)
    r = Resolver(log, cfg, limit=3)
    sols = r.solutions()
    if not sols:
        return None, 0, None, log, r
    st = dict(sols[0])
    S = r.fold([h for h in log.order if st[h]], st)
    n = len(sols) if not r.local_ambiguous else max(2, len(sols))
    return S, n, st, log, r


def describe(S):
    if S is None:
        return "no solution"
    roles = " ".join(f"{a}:{r[0]}" for a, r in sorted(S.roles.items()))
    pol = ",".join(f"{k}={v}" for k, v in sorted(S.policy.items()) if k != "cutoffs")
    prof = ",".join(f"{k}={v}" for k, v in sorted(S.profile.items()))
    mute = ",".join(sorted(S.muted)) or "-"
    sec = S.secret.hex()[:6] if S.secret else "-"
    return f"owner={S.owner} roles[{roles}] muted={mute} policy[{pol}] profile[{prof}] secret={sec}"


def leaks(ops, cfg, owed=False):
    """Removed members who hold the secret in force. A member whose applied
    Remove has no applied RotateSecret after it is a rotation owed, not a leak
    of the rules (owed=True lists those instead)."""
    S, n, st, log, r = outcome(ops, cfg)
    if S is None:
        return set()
    holders = M.secret_holders(log, cfg, st, S)
    out = set()
    for a in holders & S.removed:
        rotated = any(
            st[h] and log.ops[h].kind == "Remove" and log.ops[h].arg("member") == a
            and any(st[x] and log.ops[x].kind == "RotateSecret" and h in log.anc[x]
                    for x in log.order)
            for h in log.order)
        if rotated != owed:
            out.add(a)
    return out


def owner_bad(S):
    if S is None:
        return False
    owners = [a for a, r in S.roles.items() if r == "owner"]
    return S.owner not in S.roles or len(owners) != 1 or bool(S.flags)


def backdoor_local(ops):
    """An op applied under the local reading whose author lacks the role when
    its ancestors carry their statuses in the whole log."""
    S, n, st, log, r = outcome(ops, TEXT)
    if S is None:
        return False
    g = Resolver(log, replace(TEXT, pred_state="global"))
    for h in log.order:
        if st[h] and not permitted(log.ops[h], g.pred_state(h, st), TEXT):
            return True
    return False


# --------------------------------------------------------------------------
# a replayer that follows rule 5 literally

def incremental(ops_in_arrival_order, cfg):
    have, parked, st = {}, [], {}
    for o in ops_in_arrival_order:
        parked.append(o)
        moved = True
        while moved:
            moved = False
            for p in list(parked):
                if all(x in have for x in p.preds):
                    parked.remove(p)
                    have[p.h] = p
                    _take(have, st, p, cfg)
                    moved = True
    log = Log(have.values())
    r = Resolver(log, cfg)
    return r.fold([h for h in log.order if st[h]], st).key()


def _take(have, st, o, cfg):
    log = Log(have.values())
    r = Resolver(log, cfg)
    if log.order[-1] == o.h:
        # sorts at the tip: judge the newcomer only, against what is there
        ok = r.authorised(o.h, st) and not any(
            st.get(v) and r._voider_counts(o, v, st) for v in r.sv[o.h])
        st[o.h] = ok
    else:
        # sorts before the tip: recompute (from a checkpoint; here from the start)
        sols = r.solutions()
        if not sols:
            raise M.Ambiguous("a prefix has no solution")
        st.clear()
        st.update(sols[0])


def arrival_order(ops, rng):
    xs = list(ops)
    rng.shuffle(xs)
    return xs


# --------------------------------------------------------------------------
# random histories

def setup():
    g = mk("O", "O1", "Create", name="g")
    ops = [g]
    last = g
    for a in ("A", "B", "C", "D"):
        last = mk("O", "O1", "Add", [last], member=a)
        ops.append(last)
    last = mk("O", "O1", "SetRole", [last], member="A", role="admin")
    ops.append(last)
    return ops


def heads(log):
    preds = set()
    for o in log.ops.values():
        preds |= o.preds
    return [h for h in log.order if h not in preds]


def candidates(acc, S, rng):
    others = [a for a in DEVICES if a != acc]
    c = []
    for m in others:
        c += [("Add", dict(member=m)), ("Remove", dict(member=m)),
              ("Mute", dict(member=m, cutoff=rng.randrange(10), until=None)),
              ("Unmute", dict(member=m, resume=rng.randrange(10, 20))),
              ("SetRole", dict(member=m, role="admin")),
              ("SetRole", dict(member=m, role="member")),
              ("TransferOwner", dict(to=m))]
    c += [("Leave", {}), ("RotateSecret", {}),
          ("SetProfile", dict(name=rng.choice("pqrs"))),
          ("SetProfile", dict(picture=rng.choice("xyz"))),
          ("SetPolicy", dict(send=rng.choice(["all", "admins_only"]))),
          ("SetPolicy", dict(add_members=rng.choice(["all", "admins"])))]
    return c


def pick(acc, dev, S, preds, rng, nonce):
    c = candidates(acc, S, rng)
    rng.shuffle(c)
    for kind, args in c:
        if kind == "SetPolicy" and "send" in args:
            args = dict(args, cutoffs=tuple(sorted(
                (a, rng.randrange(10)) for a, r in S.roles.items() if r == "member")))
        o = mk(acc, dev, kind, preds, nonce=nonce, **args)
        if permitted(o, S, PROPOSED):
            return o
    return None


def view(ops_known):
    M.Resolver._local_cache.clear()
    log = Log(ops_known)
    r = Resolver(log, PROPOSED, limit=1)
    sols = r.solutions()
    st = dict(sols[0])
    return log, r.fold([h for h in log.order if st[h]], st)


def history(rng, steps):
    base = setup()
    ops = {o.h: o for o in base}
    known = {d: set(ops) for d in ACCOUNT}
    nonce = 0
    for _ in range(steps):
        d = rng.choice(list(ACCOUNT))
        acc = ACCOUNT[d]
        x = rng.random()
        if x < 0.3:
            e = rng.choice(list(ACCOUNT))
            known[d] |= known[e]
            continue
        log, S = view([ops[h] for h in known[d]])
        nonce += 1
        if acc not in S.roles and x < 0.5 and acc != "N":
            # a changed app: an op from a past point where it still had a role
            pts = [h for h in log.order if acc in _state_at(log, h).roles]
            if not pts:
                continue
            p = rng.choice(pts)
            S0 = _state_at(log, p)
            o = pick(acc, d, S0, [p], rng, nonce)
            if o is None:
                continue
            ops[o.h] = o
            # different ops to different devices
            for e in rng.sample(list(ACCOUNT), rng.randrange(1, 4)):
                known[e] |= {o.h} | log.anc[p] | {p}
            known[d].add(o.h)
            continue
        if acc not in S.roles:
            continue
        o = pick(acc, d, S, heads(log), rng, nonce)
        if o is None:
            continue
        ops[o.h] = o
        known[d].add(o.h)
        if o.kind == "Remove":
            nonce += 1
            rot = mk(acc, d, "RotateSecret", [o], nonce=nonce)
            ops[rot.h] = rot
            known[d].add(rot.h)
    return list(ops.values())


def _state_at(log, h):
    sub = log.sub(log.anc[h] | {h})
    r = Resolver(sub, PROPOSED, limit=1)
    st = dict(r.solutions()[0])
    return r.fold([x for x in sub.order if st[x]], st)


# --------------------------------------------------------------------------
# shrinking

def shrink(ops, shows):
    ops = list(ops)
    changed = True
    while changed:
        changed = False
        log = Log(ops)
        for h in reversed(log.order[1:]):
            drop = {h} | {x for x in log.order if h in log.anc[x]}
            trial = [o for o in ops if o.h not in drop]
            try:
                if shows(trial):
                    ops = trial
                    changed = True
                    break
            except Exception:
                continue
    return ops


def checks(ops, rng):
    """Every kind of finding this history shows, as {kind: predicate}."""
    found = {}
    S_t, n_t, *_ = outcome(ops, TEXT)
    if n_t != 1:
        found["text_ambiguous"] = lambda xs: outcome(xs, TEXT)[1] != 1
    S_p, n_p, *_ = outcome(ops, PROPOSED)
    if n_p != 1:
        found["proposed_ambiguous"] = lambda xs: outcome(xs, PROPOSED)[1] != 1
    if n_t == 1:
        for name, cfg in SWITCHES.items():
            S_s, n_s, *_ = outcome(ops, cfg)
            if n_s == 1 and S_s.key() != S_t.key():
                found[f"diff:{name}"] = (lambda cfg: lambda xs: _differs(xs, TEXT, cfg))(cfg)
    for name, cfg in (("text", TEXT), ("proposed", PROPOSED)):
        if leaks(ops, cfg):
            found[f"leak:{name}"] = (lambda cfg: lambda xs: bool(leaks(xs, cfg)))(cfg)
        if leaks(ops, cfg, owed=True):
            found[f"rotation_owed:{name}"] = \
                (lambda cfg: lambda xs: bool(leaks(xs, cfg, owed=True)))(cfg)
        S, n, *_ = outcome(ops, cfg)
        if owner_bad(S):
            found[f"owner:{name}"] = (lambda cfg: lambda xs: owner_bad(outcome(xs, cfg)[0]))(cfg)
    if n_t == 1 and backdoor_local(ops):
        found["pred_rejected"] = backdoor_local
    if n_p == 1:
        full = S_p.key()
        for _ in range(2):
            try:
                inc = incremental(arrival_order(ops, rng), PROPOSED)
            except M.Ambiguous:
                found["proposed_prefix_unsolvable"] = lambda xs: _prefix_unsolvable(xs)
                break
            if inc != full:
                seed = rng.randrange(1 << 30)
                found["rule5"] = (lambda seed: lambda xs: _rule5_differs(xs, seed))(seed)
                break
        for name, cfg in (("text", TEXT), ("proposed", PROPOSED)):
            if _unauthorised_matters(ops, cfg):
                found[f"unauthorised_matters:{name}"] = \
                    (lambda cfg: lambda xs: _unauthorised_matters(xs, cfg))(cfg)
    return found


def _prefix_unsolvable(xs):
    log = Log(xs)
    return any(outcome([log.ops[h] for h in log.order[:k]], PROPOSED)[1] == 0
               for k in range(1, len(log.order) + 1))


def _differs(xs, a, b):
    Sa, na, *_ = outcome(xs, a)
    Sb, nb, *_ = outcome(xs, b)
    return na == 1 and nb == 1 and Sa.key() != Sb.key()


def _rule5_differs(xs, seed):
    rng = random.Random(seed)
    full = outcome(xs, PROPOSED)[0].key()
    return any(incremental(arrival_order(xs, rng), PROPOSED) != full for _ in range(6))


def _unauthorised_matters(xs, cfg):
    S, n, st, log, r = outcome(xs, cfg)
    if n != 1:
        return False
    drop = set()
    for h in log.order:
        if not permitted(log.ops[h], r.pred_state(h, st), cfg) \
                and all(not st[x] for x in log.order if h in log.anc[x]):
            drop |= {h} | {x for x in log.order if h in log.anc[x]}
    if not drop:
        return False
    S2, n2, *_ = outcome([o for o in xs if o.h not in drop], cfg)
    return n2 != 1 or S2.key() != S.key()


def main():
    secs = float(sys.argv[1]) if len(sys.argv) > 1 else 120
    seed = int(sys.argv[2]) if len(sys.argv) > 2 else 1
    rng = random.Random(seed)
    t0 = time.time()
    counts, examples, runs = {}, {}, 0
    while time.time() - t0 < secs:
        ops = history(rng, rng.randrange(6, 16))
        runs += 1
        for kind, shows in checks(ops, rng).items():
            counts[kind] = counts.get(kind, 0) + 1
            if kind not in examples:
                examples[kind] = shrink(ops, shows)
    print(f"{runs} histories in {time.time() - t0:.0f} s, seed {seed}")
    for kind in sorted(counts):
        print(f"  {kind:28} {counts[kind]:5}  ({100 * counts[kind] / runs:.1f} %)")
    for kind in sorted(examples):
        ops = examples[kind]
        print(f"\n== {kind}: {len(ops)} ops")
        print(Log(ops).show())
        for name, cfg in (("TEXT", TEXT), ("PROPOSED", PROPOSED)) + (
                (("SWITCH", SWITCHES[kind[5:]]),) if kind.startswith("diff:") else ()):
            S, n, *_ = outcome(ops, cfg)
            extra = f" leak={sorted(leaks(ops, cfg))}" if kind.startswith("leak") else ""
            print(f"  {name:9} solutions={n} {describe(S)}{extra}")


if __name__ == "__main__":
    main()
