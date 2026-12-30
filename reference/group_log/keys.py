"""M5b-layouts §4.3 (third draft, 92972563) with rules 1, 5(f) and 6(c) of spec §6.3, built from
the text alone, on top of draft2.py (the eighth draft's §6.3).

Every operation carries `key`, the key it is signed with (a stand-in string; the true key of
device X1 is "k:X1"). Lists of keys are tuples of (device, key):
- `TransferOwner(keys=...)` and `SetRole(role="admin", keys=...)`: the target's devices, as the
  giver has heard them;
- `Add(member=X, join=j)`: the join key's hash (here the key itself);
- `Devices(keys=..., revoke=device|None, join=j|None)`: the devices it lists; `join` if it is
  signed with a join key as well.

An app also has `sessions`: (account, device) -> key, what a device has said of itself.

`KeyGroup` decides for each operation which keys count for it (§4.3 rules 1 to 3), and gives an
operation whose key isn't among them no effect (rule 4). Since which promotions stand decides
the keys, this sits inside the equations of draft2.py, not before them.

Where the text leaves a choice, it is a field of `KeyReadings`.
"""
from __future__ import annotations

from dataclasses import dataclass, replace

import draft2 as D2
from draft2 import Unknown, is_promotion, TEXT


@dataclass(frozen=True)
class KeyReadings:
    # Rule 3: what a session does for a device that no list names: "replace" only what is listed
    # (the words "takes the place of whatever is listed for it"), or "add" it.
    session: str = "replace"
    # Rule 1, row 4: the Add whose join key counts must stand ("stands"), or be in the log ("any").
    join_add: str = "stands"
    # Rule 1, row 1: "the first Accept of that reign that came": of all good ones ("first"), or of
    # the starts that are left after pruning ("left").
    first: str = "first"
    # The hash of an operation (§4.1): "new" names the keys (orch, after 92972563), "old" doesn't.
    op_hash: str = "new"
    # Rule 2: "One whose key counts by then adds the devices that it lists": by then in the order
    # in which they came ("came", the words), or by what that Devices has seen ("seen").
    devices: str = "came"


KTEXT = KeyReadings()


def keys_of(o):
    return dict(o.arg("keys") or ())


class KeyGroup(D2.Group):
    def __init__(self, ops, cfg=TEXT, arrival=None, limit=8, sessions=None, kcfg: KeyReadings = KTEXT):
        self.kcfg = kcfg
        self.sessions = dict(sessions or {})
        self._lists = {}
        self._building = True
        super().__init__(ops, cfg, arrival, limit)
        self._building = False

    # -- §4.3 rule 2: what follows from a list --------------------------------------------------
    def follow(self, base, x, seen):
        """Go through X's Devices among `seen` in the order in which they came, from `base`.
        Returns (device -> key, the devices revoked by a Devices that counts)."""
        L = self.log
        m = dict(base)
        revoked = set()
        counted = []
        for d in sorted((d for d in seen if L.ops[d].kind == "Devices" and L.ops[d].author == x),
                        key=lambda d: self.arrival[d]):
            o = L.ops[d]
            if self.kcfg.devices == "seen":
                m_d, _ = self.follow(base, x, L.anc[d])
                if m_d.get(o.device) != o.arg("key"):
                    continue
            elif m.get(o.device) != o.arg("key"):
                continue
            # "A Devices that has seen a revocation of its own device names nothing."
            if any(L.ops[r].arg("revoke") == o.device and r in L.anc[d] for r in counted):
                continue
            counted.append(d)
            for dev, k in keys_of(o).items():
                m.setdefault(dev, k)               # the first key named for a device stays
            if o.arg("revoke"):
                revoked.add(o.arg("revoke"))
        return m, revoked

    def with_sessions(self, x, m, join_base=None):
        """§4.3 rule 3: what a device says of itself takes the place of what is listed."""
        if join_base is not None:
            for dev, k in join_base.items():
                if (x, dev) in self.sessions and self.sessions[(x, dev)] != k:
                    m = {}                         # nothing of that Devices counts any more
                    break
        out = {}
        for dev, k in m.items():
            out[dev] = self.sessions.get((x, dev), k)
        if self.kcfg.session == "add":
            for (a, dev), k in self.sessions.items():
                if a == x:
                    out[dev] = k
        return out

    # -- §4.3 rule 1: the list that counts ------------------------------------------------------
    def reign_list(self, j):
        L = self.log
        f = self.firsts[j]
        if j == 0:
            return {L.ops[f].device: L.ops[f].arg("key")}
        if self.kcfg.first == "left" and not self._building:
            left = self.starts[j]
            f = min(left, key=lambda h: self.arrival[h])
        return keys_of(L.ops[L.ops[f].arg("transfer")])

    def base_for(self, x, seen, k):
        """(base list, row, join base) for an op by X that has seen `seen`, in reign k."""
        L = self.log
        if x == self.owners[k]:
            return self.reign_list(k), "owner", None
        proms = [p for p in seen if is_promotion(L.ops[p]) and L.ops[p].arg("member") == x
                 and self.stands(p)]
        earlier = [j for j in range(k) if self.owners[j] == x]
        if earlier:
            j = max(earlier)
            end = self.starts[j + 1]
            since = [p for p in proms if end & L.anc[p]]
            if not since:
                return self.reign_list(j), "owner before", None
            proms = since
        if proms:
            last = [p for p in proms if not any(p in L.anc[q] for q in proms)]
            by_owner = [p for p in last if self.level(p) == 1]
            use = by_owner or last
            m = {}
            for p in sorted(use, key=lambda p: self.arrival[p]):
                for dev, key in keys_of(L.ops[p]).items():
                    m.setdefault(dev, key)
            return m, "promoted", None
        adds = [a for a in seen if L.ops[a].kind == "Add" and L.ops[a].arg("member") == x
                and (self.kcfg.join_add == "any" or self.stands(a))]
        joins = {L.ops[a].arg("join"): a for a in adds if L.ops[a].arg("join")}
        cands = [d for d in seen if L.ops[d].kind == "Devices" and L.ops[d].author == x
                 and L.ops[d].arg("join") in joins and joins[L.ops[d].arg("join")] in L.anc[d]]
        # "A join key signs this one and no other": the first that came of each join key.
        firsts = {}
        for d in sorted(self._all_join_signed(x), key=lambda d: self.arrival[d]):
            firsts.setdefault(self.log.ops[d].arg("join"), d)
        cands = [d for d in cands if firsts.get(L.ops[d].arg("join")) == d]
        if not cands:
            return {}, "none", None
        d = min(cands, key=lambda d: self.arrival[d])
        b = keys_of(L.ops[d])
        return b, "join", b

    def _all_join_signed(self, x):
        L = self.log
        return [d for d in L.order if L.ops[d].kind == "Devices" and L.ops[d].author == x
                and L.ops[d].arg("join")]

    def list_for(self, x, seen, k):
        """device -> key that counts for an operation by X that has seen `seen`, in reign k;
        and the devices revoked by what counts."""
        L = self.log
        proms = frozenset(p for p in seen if is_promotion(L.ops[p]) and L.ops[p].arg("member") == x)
        st = tuple(sorted((p, self.stands(p)) for p in proms))
        adds = frozenset(a for a in seen if L.ops[a].kind == "Add" and L.ops[a].arg("member") == x)
        st2 = tuple(sorted((a, self.stands(a)) for a in adds)) if self.kcfg.join_add == "stands" else ()
        ck = (x, seen, k, st, st2)
        if ck not in self._lists:
            base, row, jb = self.base_for(x, seen, k)
            m, rev = self.follow(base, x, seen)
            self._lists[ck] = (self.with_sessions(x, m, jb), rev, row)
        return self._lists[ck]

    def key_ok(self, h):
        L = self.log
        o = L.ops[h]
        if o.kind == "Create":
            return True
        if o.kind == "Accept":
            return True                            # judged in rule 1 (good, starts)
        m, _, _ = self.list_for(o.author, L.anc[h], self.reign[h])
        return m.get(o.device) == o.arg("key")

    # -- the hooks of draft2 --------------------------------------------------------------------
    def _no_effect(self, h):
        if self._building:
            return False
        o = self.log.ops[h]
        if o.kind == "Accept":
            return not any(h in s for s in self.starts)
        return not self.key_ok(h)

    def _counts_for(self, d, h):
        """A Devices or Leave d of X counts against h only if its key counts for h (rules 1,
        5(a), 5(b)). While the reigns are built, h is an offer or Accept: the owner's list or
        the offer's."""
        L = self.log
        do, o = L.ops[d], L.ops[h]
        if do.author != o.author:
            return False
        if self._building:
            return False                           # rule 1 asks _revoked_seen, below
        m, _, _ = self.list_for(o.author, L.anc[h], self.reign[h])
        return m.get(do.device) == do.arg("key")

    def _good_keys(self, t, a):
        """The offer's key counts for the reign's owner; the Accept's key is one that the offer
        lists, or follows from that."""
        L = self.log
        k = len(self.starts) - 1
        to, ao = L.ops[t], L.ops[a]
        mo, _ = self.follow(self.reign_list(k), to.author, L.anc[t])
        mo = self.with_sessions(to.author, mo)
        if mo.get(to.device) != to.arg("key"):
            return False
        ma, _ = self.follow(keys_of(to), ao.author, L.anc[a])
        ma = self.with_sessions(ao.author, ma)
        return ma.get(ao.device) == ao.arg("key")

    def _starts_of(self, first, same):
        """Only those whose key is among the first Accept's offer's list, or follows from it."""
        L = self.log
        base = keys_of(L.ops[L.ops[first].arg("transfer")])
        out = []
        for a in same:
            ao = L.ops[a]
            m, _ = self.follow(base, ao.author, L.anc[a])
            m = self.with_sessions(ao.author, m)
            if m.get(ao.device) == ao.arg("key"):
                out.append(a)
        return frozenset(out)

    def _revoked_seen(self, h):
        """Rule 1: an offer or Accept that has seen a Devices revoking its own device, judged by
        the keys that count for it."""
        L, o = self.log, self.log.ops[h]
        if o.kind == "TransferOwner":
            k = len(self.starts) - 1
            base = self.reign_list(k)
        else:
            base = keys_of(L.ops[o.arg("transfer")])
        _, rev = self.follow(base, o.author, L.anc[h])
        return o.device in rev

    def _void_f(self, h, lo):
        """5(f): a promotion of its author at level 1 stands beside it, or the start of a reign of
        its author is beside it, and its key isn't among those that follow from that one's list."""
        L, o = self.log, self.log.ops[h]
        x = o.author
        for p in L.order:
            po = L.ops[p]
            if is_promotion(po) and po.arg("member") == x and self.beside(p, h) and self.stands(p) \
                    and self.level(p) == 1:
                m, _ = self.follow(keys_of(po), x, L.anc[h])
                if self.with_sessions(x, m).get(o.device) != o.arg("key"):
                    return "f"
        for k in range(1, len(self.starts)):
            if self.owners[k] != x:
                continue
            if any(self.beside(s, h) for s in self.starts[k]):
                m, _ = self.follow(self.reign_list(k), x, L.anc[h])
                if self.with_sessions(x, m).get(o.device) != o.arg("key"):
                    return "f"
        return None

    def _leave_kept(self, l, p):
        L = self.log
        lo, po = L.ops[l], L.ops[p]
        m, _ = self.follow(keys_of(po), lo.author, L.anc[l])
        return self.with_sessions(lo.author, m).get(lo.device) == lo.arg("key")

    # -- S's keys (§4.4) ------------------------------------------------------------------------
    def keys_now(self, x):
        """Keys that count for an operation by X written now, without revoked devices."""
        L = self.log
        seen = frozenset(L.order)
        m, rev, _ = self.list_for(x, seen, len(self.starts) - 1)
        return tuple(sorted((d, k) for d, k in m.items() if d not in rev))

    def full_key(self, F):
        """The state with keys, for comparing two apps."""
        return F.key() + (tuple((x, self.keys_now(x)) for x in sorted(F.roles)),)


def outcome(ops, cfg=TEXT, arrival=None, limit=8, sessions=None, kcfg=KTEXT):
    g = KeyGroup(ops, cfg, arrival, limit, sessions, kcfg)
    return g.run(), g


def received(ops_in_arrival, kcfg=KTEXT):
    """What an app keeps of operations in the order they came: with the old hash (no key in it),
    a second operation with the same fields and another key is the same one, known already, and
    dropped; those after it that name it as a parent get the first one. Returns (ops, arrival)."""
    from model import Op
    if kcfg.op_hash == "new":
        return list(ops_in_arrival), [o.h for o in ops_in_arrival]

    def old_id(o, mapped):
        drop = ("key", "join") if o.kind == "Devices" else ("key",)
        args = tuple((k, v) for k, v in o.args if k not in drop)
        preds = frozenset(mapped.get(p, p) for p in o.preds)
        return (o.author, o.device, o.kind, args, preds, o.nonce)

    kept, mapped, by_id, out = {}, {}, {}, []
    for o in ops_in_arrival:
        i = old_id(o, mapped)
        if i in by_id:
            mapped[o.h] = by_id[i]                 # "known already"
            continue
        o2 = Op(o.author, o.device, o.kind, o.args, frozenset(mapped.get(p, p) for p in o.preds), o.nonce)
        by_id[i] = o2.h
        mapped[o.h] = o2.h
        out.append(o2)
    return out, [o.h for o in out]
