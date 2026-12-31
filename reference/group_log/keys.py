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
    # Orch's six sentences after 153e92f3:
    # 1. a key counts for a device only if the account's manifest names that device.
    manifest: bool = False
    # 2. what was before X was last out counts no longer ("orch": a reign or SetRole of X that a
    #    remaining Remove or Leave of X has seen, if a standing Add of X has seen that one; then that
    #    Add's join key counts), or the wording orch didn't take ("after_add": only promotions that
    #    have seen X's last Add), or neither ("none").
    reset: str = "none"
    # 3. SetRole to member has `keys` too; if not empty, it takes the place of the lists before it.
    demote_keys: bool = False
    # The ninth draft's two (5c7961ff): a Devices or Leave that could make an operation void (5(a),
    # 5(b), and rule 1's revocation) is judged by the list that counts for the operation, followed
    # by what that Devices or Leave has seen itself ("itself"), or by what the operation has seen
    # ("op", before).
    against: str = "op"
    # Row 4: the operation must have seen the first join-signed Devices ("must"), or needn't
    # ("neednt"; it has seen the Add, and the Devices has seen that Add).
    join_seen: str = "must"
    # Not in the text (found with the thief): a Leave by a revoked device. "none": it stands like
    # every Leave (rule 2); "seen": one that has seen a revocation of its own device that counts
    # has no effect, as an offer or Accept (rule 1); "beside": also one that such a revocation
    # hasn't seen (5(a) for a Leave).
    leave_revoked: str = "none"
    # The circle of members' Adds (tenth draft 9a6633dc, and orch's wider form): while levels 1
    # and 2 are settled, an Add of level 3 gives no key to a Leave ("narrow"), or isn't there for
    # the key rule at all: no key hangs on it and it ends no list ("wide"); "none": neither.
    l3: str = "none"
    # Found with the thief: a Leave that has no effect itself (its key doesn't count by what it
    # has seen, or it is a revoked device's) makes nothing void either, in 5(b) (True). Not for a
    # Devices: the ninth draft judges a revocation by the operation's list on purpose.
    against_effect: bool = False
    # V12 (orch, 2026-12-31): (i) 5(b): a Leave counts against an operation if its key follows from
    # the list that counts for the operation, by what the Leave has seen, and no Devices that counts
    # by that list, revokes its device and hasn't seen the Leave (as 5(a)); its own effect isn't
    # asked ("v12"), or as before ("v11").
    leave_against: str = "v11"
    # (ii) a key told in a session counts inside `follow`, too: what such a device lists or revokes
    # follows (rule 3, "in every row").
    follow_sessions: bool = False
    # (iii) a Devices signed with a join key that hasn't seen an Add with that join key is never
    # "the first" of it.
    join_first_seen_add: bool = False
    # (iv) 6(c): a Leave is also dropped by a remaining SetRole to member WITH keys beside it, if
    # its key doesn't follow from that one's list.
    c6_demote: bool = False
    # (v), mine: a Leave's key counts also if it follows from the list of a standing SetRole of
    # its author beside it that gives a list (6(c)'s), by what the Leave has seen. Else a newcomer
    # whose Add is void by 5(b) can't leave, and a promotion beside its Leave keeps it in.
    leave_beside_list: bool = False
    # (v') orch's form: only for a standing SetRole of level 1 (an owner's)
    leave_beside_level1: bool = False


KTEXT = KeyReadings()
V9 = KeyReadings(session="add", devices="seen", manifest=True, reset="orch", demote_keys=True)
V10 = replace(V9, against="itself", join_seen="neednt")
V11 = replace(V10, l3="narrow", leave_revoked="beside", against_effect=True)
V12 = replace(V11, against_effect=False, leave_against="v12", follow_sessions=True, join_first_seen_add=True)
V12_ON = replace(V12, c6_demote=True)
V12_V = replace(V12_ON, leave_beside_list=True)       # with my (v), on top of (iv) on
V13 = replace(V12_V, leave_beside_level1=True)        # orch's (v'): (v) for an owner's SetRole only


class VDict(dict):
    """The statuses, counting their own changes, so that what is worked out from them can be kept
    exactly as long as they stay the same."""
    version = 0

    def __setitem__(self, k, v):
        type(self).version += 1
        super().__setitem__(k, v)

    def __delitem__(self, k):
        type(self).version += 1
        super().__delitem__(k)


def keys_of(o):
    return dict(o.arg("keys") or ())


class KeyGroup(D2.Group):
    @property
    def st(self):
        return self._st

    @st.setter
    def st(self, d):
        type(VDict).__setattr__(VDict, "version", VDict.version + 1)
        self._st = d if isinstance(d, VDict) else VDict(d)

    def __init__(self, ops, cfg=TEXT, arrival=None, limit=8, sessions=None, kcfg: KeyReadings = KTEXT,
                 manifests=None, inert=frozenset()):
        """manifests: account -> the devices its manifest names (its own and revoked ones); by
        default X1, X2 and X3 for every account X (the model has no manifests of its own)."""
        self.kcfg = kcfg
        self.manifests = manifests
        self._phase12 = False
        self.sessions = dict(sessions or {})
        self._lists = {}
        self._building = True
        self.inert = frozenset(inert)          # forced to have no effect, for comparisons
        super().__init__(ops, cfg, arrival, limit, inert)
        self._building = False

    # -- §4.3 rule 2: what follows from a list --------------------------------------------------
    def follow(self, base, x, seen):
        """Go through X's Devices among `seen` in the order in which they came, from `base`.
        Returns (device -> key, the devices revoked by a Devices that counts)."""
        L = self.log
        own = frozenset(d for d in seen if L.ops[d].kind == "Devices" and L.ops[d].author == x)
        ck = (tuple(sorted(base.items())), x, own)
        memo = self.__dict__.setdefault("_follow_memo", {})
        if ck not in memo:
            m, rev = self._follow(base, x, seen)
            memo[ck] = (m, frozenset(rev))
        m, rev = memo[ck]
        return dict(m), set(rev)

    def _follow(self, base, x, seen):
        L = self.log
        m = dict(base)
        revoked = set()
        counted = []
        for d in sorted((d for d in seen if L.ops[d].kind == "Devices" and L.ops[d].author == x
                         and d not in self.inert), key=lambda d: self.arrival[d]):
            o = L.ops[d]
            if self.kcfg.devices == "seen":
                m_d, _ = self.follow(base, x, L.anc[d])
                if self._key_in(x, m_d, o.device) != o.arg("key"):
                    continue
            elif self._key_in(x, m, o.device) != o.arg("key"):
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

    def _key_in(self, x, m, dev):
        """The key that counts for dev inside `follow`: the list's, or with (ii) a session's."""
        if not self.kcfg.follow_sessions:
            return m.get(dev)
        k = self.sessions.get((x, dev), m.get(dev))
        if self.kcfg.manifest and dev not in self.manifest_of(x):
            return None
        return k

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
        if self.kcfg.manifest:
            named = self.manifest_of(x)
            out = {d: k for d, k in out.items() if d in named}
        return out

    def manifest_of(self, x):
        if self.manifests is not None and x in self.manifests:
            return self.manifests[x]
        return {f"{x}1", f"{x}2", f"{x}3"}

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

    def _l3_out(self, a, for_leave):
        """Is the Add a not there for the key rule just now (the circle's cure)?"""
        if self.kcfg.l3 == "none" or not self._phase12:
            return False
        if self.kcfg.l3 == "narrow" and not for_leave:
            return False
        return self.level(a) == 3

    def _value(self, h):
        if self.kcfg.l3 == "none":
            return super()._value(h)
        prev = self._phase12
        self._phase12 = True
        try:
            if self.level(h) in (1, 2):
                return self.right(h) and self.void(h) is None
        finally:
            self._phase12 = prev
        return self.right(h) and self.void(h) is None

    def level(self, h):
        """With the circle's cure: an operation that levels 1 and 2 settle keeps the level that it
        had there, also while level 3 and the state are worked out."""
        if self.kcfg.l3 == "none" or self._phase12 or self._building:
            return super().level(h)
        self._phase12 = True
        try:
            lv = super().level(h)
        finally:
            self._phase12 = False
        if lv in (1, 2):
            return lv
        return super().level(h)

    def _may_stand(self, h):
        if self.kcfg.l3 == "none":
            return self.right(h)
        prev = self._phase12
        self._phase12 = True
        try:
            if self.level(h) in (1, 2):
                return self.right(h)
        finally:
            self._phase12 = prev
        return self.right(h)

    def base_for(self, x, seen, k, for_leave=False):
        """(base list, row, join base) for an op by X that has seen `seen`, in reign k."""
        L = self.log
        if x == self.owners[k]:
            return self.reign_list(k), "owner", None
        proms = [p for p in seen if self._gives_list(L.ops[p], x) and self.stands(p)]
        earlier = [j for j in range(k) if self.owners[j] == x]
        join_after = None
        if self.kcfg.reset == "orch" and self._may_reset(x, seen):
            S = frozenset(q for q in seen if self.stands(q))
            rem, _, _ = self.remaining(x, S, k)
            outs = [r for r in rem if L.ops[r].kind in ("Remove", "Leave")]
            adds = [a for a in seen if L.ops[a].kind == "Add" and L.ops[a].arg("member") == x
                    and self.stands(a) and not (self.kcfg.l3 == "wide" and self._l3_out(a, True))]
            cut = [r for r in outs if any(r in L.anc[a] for a in adds)]
            if cut:
                before = frozenset().union(*(L.anc[r] for r in cut))
                proms = [p for p in proms if p not in before]
                earlier = [j for j in earlier if not (self.starts[j] & before)]
                join_after = [a for a in adds if all(r in L.anc[a] for r in cut)]
        elif self.kcfg.reset == "after_add":
            adds = [a for a in seen if L.ops[a].kind == "Add" and L.ops[a].arg("member") == x
                    and self.stands(a)]
            last_adds = [a for a in adds if not any(a in L.anc[b] for b in adds)]
            proms = [p for p in proms if all(a in L.anc[p] for a in last_adds)]
            if last_adds and not proms:
                join_after = last_adds                 # and then the join key of that Add counts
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
                and (self.kcfg.join_add == "any" or self.stands(a)) and not self._l3_out(a, for_leave)]
        if join_after is not None:
            adds = [a for a in adds if a in join_after]
        joins = {L.ops[a].arg("join"): a for a in adds if L.ops[a].arg("join")}
        pool = L.order if self.kcfg.join_seen == "neednt" else seen
        cands = [d for d in pool if L.ops[d].kind == "Devices" and L.ops[d].author == x
                 and d not in self.inert and L.ops[d].arg("join") in joins and joins[L.ops[d].arg("join")] in L.anc[d]]
        # "A join key signs this one and no other": the first that came of each join key.
        firsts = {}
        for d in sorted(self._all_join_signed(x), key=lambda d: self.arrival[d]):
            if self.kcfg.join_first_seen_add and not any(
                    L.ops[a].kind == "Add" and L.ops[a].arg("member") == x
                    and L.ops[a].arg("join") == L.ops[d].arg("join") for a in L.anc[d]):
                continue                           # (iii): it hasn't seen the Add
            firsts.setdefault(self.log.ops[d].arg("join"), d)
        cands = [d for d in cands if firsts.get(L.ops[d].arg("join")) == d]
        if not cands:
            return {}, "none", None
        d = min(cands, key=lambda d: self.arrival[d])
        b = keys_of(L.ops[d])
        return b, "join", b

    def _may_reset(self, x, seen):
        """Sentence 2 can only apply if a Remove or Leave of X, and an Add of X that has seen it,
        are among `seen` (whatever their statuses)."""
        L = self.log
        outs = [r for r in seen if (L.ops[r].kind == "Remove" and L.ops[r].arg("member") == x)
                or (L.ops[r].kind == "Leave" and L.ops[r].author == x)]
        if not outs:
            return False
        return any(L.ops[a].kind == "Add" and L.ops[a].arg("member") == x
                   and any(r in L.anc[a] for r in outs) for a in seen)

    def _gives_list(self, o, x):
        """A SetRole of X whose list counts: a promotion, or (sentence 3) a demotion with keys."""
        if o.kind != "SetRole" or o.arg("member") != x:
            return False
        if is_promotion(o):
            return True
        return self.kcfg.demote_keys and bool(o.arg("keys"))

    def _all_join_signed(self, x):
        L = self.log
        return [d for d in L.order if L.ops[d].kind == "Devices" and L.ops[d].author == x
                and L.ops[d].arg("join") and d not in self.inert]

    def list_for(self, x, seen, k, for_leave=False):
        """device -> key that counts for an operation by X that has seen `seen`, in reign k;
        and the devices revoked by what counts."""
        L = self.log
        if self.kcfg.reset == "orch" and self._may_reset(x, seen):
            rel = frozenset(p for p in seen if L.ops[p].kind not in D2.RULE2)
        else:
            rel = frozenset(p for p in seen if self._gives_list(L.ops[p], x))
        st = tuple(sorted((p, self.stands(p)) for p in rel))
        adds = frozenset(a for a in seen if L.ops[a].kind == "Add" and L.ops[a].arg("member") == x)
        st2 = tuple(sorted((a, self.stands(a)) for a in adds)) if self.kcfg.join_add == "stands" else ()
        filt = self.kcfg.l3 != "none" and self._phase12 and (self.kcfg.l3 == "wide" or for_leave)
        ck = (x, seen, k, st, st2, filt)
        if ck not in self._lists:
            base, row, jb = self.base_for(x, seen, k, for_leave)
            m, rev = self.follow(base, x, seen)
            self._lists[ck] = (self.with_sessions(x, m, jb), rev, row)
        return self._lists[ck]

    def key_ok(self, h):
        ck = (h, VDict.version, self.partial, self._phase12)
        memo = self.__dict__.setdefault("_key_ok_memo", {})
        if ck not in memo:
            if len(memo) > 200000:
                memo.clear()
            memo[ck] = self._key_ok(h)
        return memo[ck]

    def _key_ok(self, h):
        L = self.log
        o = L.ops[h]
        if o.kind == "Create":
            return True
        if o.kind == "Accept":
            return True                            # judged in rule 1 (good, starts)
        m, _, _ = self.list_for(o.author, L.anc[h], self.reign[h], o.kind == "Leave")
        if m.get(o.device) == o.arg("key"):
            return True
        if o.kind == "Leave" and self.kcfg.leave_beside_list:
            for p in L.order:
                if self._gives_list(L.ops[p], o.author) and self.beside(p, h) \
                        and (not self.kcfg.leave_beside_level1 or L.ops[p].author == self.owners[self.reign[p]]) \
                        and self.stands(p) and self._leave_kept(h, p) and not self._revoked_by_list(keys_of(L.ops[p]), h):
                    return True
        return False

    def _revoked_by_list(self, base, l):
        """A Devices of the Leave l's author that revokes its device, hasn't seen l, and counts by
        `base` (by what it has seen itself)."""
        L, o = self.log, self.log.ops[l]
        return any(L.ops[r].kind == "Devices" and L.ops[r].author == o.author and L.ops[r].arg("revoke") == o.device
                   and r not in self.inert and l not in L.anc[r] and self._counts_by_itself(base, None, r)
                   for r in L.order)

    # -- the hooks of draft2 --------------------------------------------------------------------
    def _no_effect(self, h):
        if h in self.inert:
            return True
        if self._building:
            return False
        o = self.log.ops[h]
        if o.kind == "Accept":
            return not any(h in s for s in self.starts)
        if not self.key_ok(h):
            return True
        if o.kind == "Leave" and self.kcfg.leave_revoked != "none":
            return self._leave_revoked(h)
        return False

    def _leave_revoked(self, l):
        L, o = self.log, self.log.ops[l]
        base, _, jb = self.base_for(o.author, L.anc[l], self.reign[l], True)
        for r in L.order:
            ro = L.ops[r]
            if ro.kind != "Devices" or ro.author != o.author or ro.arg("revoke") != o.device or r in self.inert:
                continue
            if self.kcfg.leave_revoked == "seen" and r not in L.anc[l]:
                continue
            if l in L.anc[r]:
                continue                               # the revocation has seen the Leave
            if self._counts_by_itself(base, jb, r):
                return True
        return False

    def _counts_for(self, d, h):
        """A Devices or Leave d of X counts against h only if its key counts for h (rules 1,
        5(a), 5(b)). While the reigns are built, h is an offer or Accept: the owner's list or
        the offer's."""
        L = self.log
        do, o = L.ops[d], L.ops[h]
        if do.author != o.author or d in self.inert:
            return False
        if self._building:
            return False                           # rule 1 asks _revoked_seen, below
        if do.kind == "Leave" and self.kcfg.leave_against == "v12":
            # (i): by the operation's list, followed by what the Leave has seen, and no Devices
            # that counts by that list revokes its device; the Leave's own effect isn't asked
            base, _, jb = self.base_for(o.author, L.anc[h], self.reign[h], True)
            if not self._counts_by_itself(base, jb, d):
                return False
            for r in L.order:
                ro = L.ops[r]
                if ro.kind == "Devices" and ro.author == do.author and ro.arg("revoke") == do.device \
                        and r not in self.inert and d not in L.anc[r] and self._counts_by_itself(base, jb, r):
                    return False
            return True
        if do.kind == "Leave" and self.kcfg.leave_revoked != "none" and self._leave_revoked(d):
            return False                           # a Leave without effect makes nothing void
        if self.kcfg.against_effect and do.kind == "Leave" and self._no_effect(d):
            return False
        if self.kcfg.against == "itself":
            base, _, jb = self.base_for(o.author, L.anc[h], self.reign[h], do.kind == "Leave")
            return self._counts_by_itself(base, jb, d)
        m, _, _ = self.list_for(o.author, L.anc[h], self.reign[h], do.kind == "Leave")
        return m.get(do.device) == do.arg("key")

    def _counts_by_itself(self, base, jb, d):
        """The ninth draft: d's key follows from `base` by what d itself has seen, and d hasn't
        seen a revocation of its own device that counts."""
        L, do = self.log, self.log.ops[d]
        m, rev = self.follow(base, do.author, L.anc[d])
        m = self.with_sessions(do.author, m, jb)
        return m.get(do.device) == do.arg("key") and do.device not in rev

    def _good_keys(self, t, a):
        """The offer's key counts for the reign's owner; the Accept's key is one that the offer
        lists, or follows from that."""
        L = self.log
        if t in self.inert or a in self.inert:
            return False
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
        if self.kcfg.against == "itself":
            return any(L.ops[r].kind == "Devices" and L.ops[r].author == o.author
                       and L.ops[r].arg("revoke") == o.device and r not in self.inert
                       and self._counts_by_itself(base, None, r) for r in L.anc[h])
        _, rev = self.follow(base, o.author, L.anc[h])
        return o.device in rev

    def _void_f(self, h, lo):
        """5(f): a promotion of its author at level 1 stands beside it, or the start of a reign of
        its author is beside it, and its key isn't among those that follow from that one's list."""
        L, o = self.log, self.log.ops[h]
        x = o.author
        for p in L.order:
            po = L.ops[p]
            if self._gives_list(po, x) and self.beside(p, h) and self.stands(p) \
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

    def _drops_leave(self, o):
        if D2.is_promotion(o):
            return True
        return self.kcfg.c6_demote and o.kind == "SetRole" and o.arg("role") == "member" and bool(o.arg("keys"))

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


def outcome(ops, cfg=TEXT, arrival=None, limit=8, sessions=None, kcfg=KTEXT, inert=frozenset()):
    g = KeyGroup(ops, cfg, arrival, limit, sessions, kcfg, inert=inert)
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
