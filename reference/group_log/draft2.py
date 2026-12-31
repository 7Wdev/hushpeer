"""M5b-groups.md §6.3 from the text alone: the second draft (claude/m5b-draft 222cfc98), and with
`rules="v5"` (the default since 2026-12-30) the fifth draft's rule 1, 5(c), settled, counts and 6(g)
(a7652e39): reigns, then levels, one settled after the other.

The text is solved as equations, not walked: every operation that rule 2 does not make stand has
the status  stands = right(rule 4) and not void(rule 5),  where right and void are read off the
statuses of the others. Every assignment that satisfies all equations is a solution; the model
counts them and the distinct states (rule 8) they give, so "exactly one" is tested, not assumed.

Reigns (rule 1) don't depend on statuses: they follow from the set of operations and from the
arrival order (which Accept the app got first), an input.

Where the text leaves a choice, it is a field of `Readings`; the defaults are the readings I think
the text means, and each is named in the report.
"""
from __future__ import annotations

from dataclasses import dataclass

from model import Log, mk  # noqa: F401  (mk for the cases)


@dataclass(frozen=True)
class Readings:
    # 2: "A Leave written by the owner of its reign has no effect": also not in 5(b) and not as
    # the Leave of "settled" ("none"), or only in 6(c) as written there ("state").
    owner_leave: str = "none"
    # 3: "from the standing operations that it has seen, in its reign": the reign is rule 6's
    # parameter ("param"), or only ops of the same reign are taken ("only").
    in_its_reign: str = "param"
    # 5(d) and settled: "comes from a level above (1 is above 2, 2 above 3)": any higher level
    # ("higher"), or the next one only ("next").
    above: str = "higher"
    # counts, third exception, "a reign that X began or gave away: its offer ... its start":
    # the reign's own start and the offer of that start, X its new owner or the old one
    # ("transition"); or, for "gave away", X's own reign: the offer that ended it and its start
    # ("own_reign").
    gave_away: str = "transition"
    # 6(c) "Drop those of level 2 that have one of level 1 beside them": of level 1 about X
    # ("about"), or any of level 1 ("any").
    drop_l1: str = "about"
    # 6(g): GROUP_MAX_MEMBERS (None: no limit).
    max_members: int | None = None
    # Rule 1 and 6(g) of the second draft (222cfc98, "v2") or of the fifth (a7652e39, "v5"): the
    # first good Accept says who; the starts are all good ones by that account (for an offer to
    # oneself: the first and others of its offer); once the reign ends, only the starts that one of
    # its own ending offers has seen are left; an offer or Accept that has seen a revocation of
    # its own device has no effect. 6(g): no Add first, then by (level, depth, hash).
    rules: str = "v5"
    # v5: the ending offers of a reign are the offers of the next reign's starts as they are left
    # after that next reign has ended ("left"), or of all its starts ("all").
    ending: str = "left"
    # v5: the order in which the starts are pruned: from the last reign back to the first, as the
    # eighth draft (92972563) says ("back"), or reign by reign as they are found ("forward"), which
    # my model did before and which is wrong after four changes of hands.
    prune: str = "back"


TEXT = Readings()

RULE2 = ("Create", "Devices", "Leave", "TransferOwner", "Accept")
DEFAULT_POLICY = {"send": "all", "add_members": "admins"}
STRICT = {"send": "admins_only", "add_members": "admins"}


def is_promotion(o):
    return o.kind == "SetRole" and o.arg("role") == "admin"


def gives(o):
    return o.kind == "Add" or is_promotion(o)


def about(o):
    if o.kind in ("Add", "Remove", "Mute", "Unmute", "SetRole"):
        return o.arg("member")
    if o.kind == "Leave":
        return o.author
    return None


def act_against(o):
    if o.kind in ("Remove", "Mute") or (o.kind == "SetRole" and o.arg("role") == "member"):
        return o.arg("member")
    return None


class Unknown(Exception):
    """An equation touched a status that isn't assigned yet."""


@dataclass
class Person:
    status: str = "out"       # out, member, admin, owner
    muted: bool = False


@dataclass
class State:
    owner: str
    persons: dict
    policy: dict
    profile: dict
    timer: int | None

    @property
    def roles(self):
        return {x: p.status for x, p in self.persons.items() if p.status != "out"}

    @property
    def muted(self):
        return {x for x, p in self.persons.items() if p.muted and p.status != "out"}

    def key(self):
        return (self.owner, tuple(sorted(self.roles.items())), tuple(sorted(self.muted)),
                tuple(sorted(self.policy.items())), tuple(sorted(self.profile.items())), self.timer)


class Group:
    def __init__(self, ops, cfg: Readings = TEXT, arrival=None, limit=8, inert=frozenset()):
        """inert: operations in the log without effect (M5b-layouts §4.3, orch's rule 3: their key
        isn't known yet). They are in the graph, so "has seen" goes through them, but they stand
        nowhere, start nothing, revoke nothing and leave nothing."""
        self.inert = frozenset(inert)
        self.log = L = Log(ops)
        self.cfg, self.limit = cfg, limit
        self.arrival = {h: i for i, h in enumerate(arrival or L.order)}
        assert set(self.arrival) == set(L.ops)
        for h, o in L.ops.items():          # the arrival order must respect "waits for parents"
            assert all(self.arrival[p] < self.arrival[h] for p in o.preds), "arrival order"
        self._reigns()
        self.cache_state, self.cache_level = {}, {}

    # -- rule 1 ----------------------------------------------------------------------------
    def _reigns(self):
        L = self.log
        create = [h for h in L.order if L.ops[h].kind == "Create"]
        assert len(create) == 1
        self.starts = [frozenset(create)]          # each start: a set of Accepts of one offer
        self.owners = [L.ops[create[0]].author]
        self.offers = [frozenset()]                # the offers that led to each reign
        self.firsts = [create[0]]                  # the first good Accept that came, of each reign
        if self.cfg.rules == "v5":
            self._reigns_v5()
            return
        while True:
            s, w = self.starts[-1], self.owners[-1]
            cands = []
            for h, o in L.ops.items():
                if o.kind != "Accept":
                    continue
                t = L.ops.get(o.arg("transfer"))
                if t is None or t.kind != "TransferOwner" or t.author != w:
                    continue
                if not (s & L.anc[t.h]) or t.arg("to") != o.author or t.h not in L.anc[h]:
                    continue
                cands.append(h)
            if not cands:
                break
            first = min(cands, key=lambda h: self.arrival[h])
            fo = L.ops[first]
            t = fo.arg("transfer")
            same = frozenset(h for h in cands if L.ops[h].arg("transfer") == t
                             and L.ops[h].author == fo.author)
            self.starts.append(same)
            self.owners.append(fo.author)
            self.offers.append(frozenset([t]))
        self._reign_of_ops()

    # -- hooks for the key rule (M5b-layouts §4.3; keys.py). The defaults: no keys asked. ------
    def _no_effect(self, h):
        """h is in the log and has no effect."""
        return h in self.inert

    def _counts_for(self, d, h):
        """The Devices or Leave d counts against h (rules 1, 5(a), 5(b))."""
        return d not in self.inert

    def _good_keys(self, t, a):
        """Offer t and Accept a may make a good Accept, as far as keys go."""
        return a not in self.inert and t not in self.inert

    def _starts_of(self, first, same):
        """The starts of the next reign, of the good Accepts `same`, `first` the first that came."""
        return same

    def _void_f(self, h, lo):
        """Rule 5(f) of the eighth draft; None if it doesn't make h void."""
        return None

    def _leave_kept(self, l, p):
        """Rule 6(c) of the eighth draft: is the Leave l kept beside the remaining promotion p?"""
        return True

    def _drops_leave(self, o):
        """Rule 6(c): the remaining operations about X beside which a Leave may be dropped."""
        return is_promotion(o)

    def _revoked_seen(self, h):
        """Has op h seen a Devices that revokes its own device?"""
        L, o = self.log, self.log.ops[h]
        return any(L.ops[d].kind == "Devices" and L.ops[d].author == o.author
                   and L.ops[d].arg("revoke") == o.device and self._counts_for(d, h) for d in L.anc[h])

    def _reigns_v5(self):
        L = self.log
        while True:
            k = len(self.starts) - 1
            s, w = self.starts[k], self.owners[k]
            good = []
            for h, o in L.ops.items():
                if o.kind != "Accept":
                    continue
                t = L.ops.get(o.arg("transfer"))
                if t is None or t.kind != "TransferOwner" or t.author != w:
                    continue
                if not (s & L.anc[t.h]) or t.arg("to") != o.author or t.h not in L.anc[h]:
                    continue
                if self._revoked_seen(t.h) or self._revoked_seen(h):
                    continue
                if not self._good_keys(t.h, h):
                    continue
                good.append(h)
            if not good:
                break
            first = min(good, key=lambda h: self.arrival[h])
            nxt = L.ops[first].author
            if nxt == w:                           # an offer to oneself
                same = frozenset(h for h in good if L.ops[h].arg("transfer") == L.ops[first].arg("transfer"))
            else:
                same = frozenset(h for h in good if L.ops[h].author == nxt)
            same = self._starts_of(first, same)
            self.firsts.append(first)
            if self.cfg.prune == "forward":        # the order of the drafts before the eighth
                ending = frozenset(L.ops[h].arg("transfer") for h in same)
                if k >= 1:
                    kept = frozenset(a for a in s if any(a in L.anc[t] for t in ending))
                    self.starts[k] = kept
                    if self.cfg.ending == "left":
                        self.offers[k] = frozenset(L.ops[a].arg("transfer") for a in kept)
                self.offers.append(ending)
            else:
                self.offers.append(frozenset(L.ops[h].arg("transfer") for h in same))
            self.starts.append(same)
            self.owners.append(nxt)
        if self.cfg.prune == "back":               # eighth draft: from the last reign to the first
            for k in range(len(self.starts) - 2, 0, -1):
                ending = self.offers[k + 1]        # of reign k+1's starts as they are left
                kept = frozenset(a for a in self.starts[k] if any(a in L.anc[t] for t in ending))
                self.starts[k] = kept
                if self.cfg.ending == "left":
                    self.offers[k] = frozenset(L.ops[a].arg("transfer") for a in kept)
        self._reign_of_ops()

    def _reign_of_ops(self):
        L = self.log
        self.reign = {}
        for h in L.order:
            k = max(i for i, s in enumerate(self.starts) if (s & L.anc[h]) or h in s)
            self.reign[h] = k

    def seen(self, a, b):
        """a has seen b."""
        return b in self.log.anc[a]

    def beside(self, a, b):
        return self.log.concurrent(a, b)

    def seen_start(self, h, k):
        return bool(self.starts[k] & self.log.anc[h])

    # -- statuses ----------------------------------------------------------------------------
    partial = False      # the walk: what isn't decided yet counts as not standing

    def stands(self, h):
        if self._no_effect(h):
            return False
        o = self.log.ops[h]
        if o.kind in RULE2:
            return True
        v = self.st.get(h)
        if v is None:
            if self.partial:
                return False
            raise Unknown(h)
        return v

    def standing_anc(self, h):
        return frozenset(x for x in self.log.anc[h] if self.stands(x))

    # -- rule 3 ----------------------------------------------------------------------------
    def level(self, h):
        """1, 2, 3, or None (no right): from the op's standing ancestors and its reign."""
        o = self.log.ops[h]
        if o.kind in RULE2:
            return None
        k = self.reign[h]
        if o.author == self.owners[k]:
            return 1
        S = self.standing_anc(h)
        key = (h, S)
        if key not in self.cache_level:
            if self.cfg.in_its_reign == "only":
                S2 = frozenset(x for x in S if self.reign[x] == k)
            else:
                S2 = S
            p = self.state(S2, k).persons.get(o.author, Person())
            self.cache_level[key] = {"admin": 2, "member": 3}.get(p.status)
        return self.cache_level[key]

    # -- rule 4 ----------------------------------------------------------------------------
    def right(self, h):
        if self._no_effect(h):
            return False
        o = self.log.ops[h]
        if o.kind in RULE2:
            return True
        if about(o) == o.author:
            return False
        lv = self.level(h)
        if lv is None:
            return False
        if lv == 1:
            return True
        k = self.reign[h]
        S = self.standing_anc(h)
        st = self.state(S, k)
        if lv == 2:
            if o.kind in ("Add", "SetPolicy", "SetProfile", "SetTimer"):
                return True
            if is_promotion(o) or o.kind in ("Remove", "Mute", "Unmute"):
                t = st.persons.get(o.arg("member"), Person()).status
                return t not in ("owner", "admin")
            return False
        if lv == 3:
            return o.kind == "Add" and st.policy["add_members"] == "all"
        return False

    # -- rule 5 ----------------------------------------------------------------------------
    def higher(self, la, lo):
        if la is None or lo is None:
            return False
        return la < lo if self.cfg.above == "higher" else la == lo - 1

    def owner_leave_no_effect(self, h):
        o = self.log.ops[h]
        return o.kind == "Leave" and o.author == self.owners[self.reign[h]]

    def counts(self, r):
        """Rule 5, "an act counts"."""
        lr = self.level(r)
        if lr == 1:
            return True
        if lr != 2:
            return False
        x = act_against(self.log.ops[r])
        L = self.log
        for q in L.order:
            if not self.beside(q, r):
                continue
            qo = L.ops[q]
            if about(qo) == x and qo.kind != "Leave" and self.stands(q) and self.level(q) == 1:
                return False
            if is_promotion(qo) and qo.arg("member") == x and self.stands(q):
                if self.level(q) == 2 and any(
                        self.beside(z, q) and about(L.ops[z]) == x and L.ops[z].kind != "Leave"
                        and self.stands(z) and self.level(z) == 1 for z in L.order):
                    pass
                else:
                    return False
        for k in range(1, len(self.starts)):
            new, old = self.owners[k], self.owners[k - 1]
            if self.cfg.rules == "v5":             # "a reign that X began" only
                if x == new and self._reign_beside(k, r):
                    return False
                continue
            if self.cfg.gave_away == "transition":
                if x in (new, old) and self._reign_beside(k, r):
                    return False
            else:
                if x == new and self._reign_beside(k, r):
                    return False
                if x == old and k - 1 >= 1 and self._reign_beside(k - 1, r, ended_by=k):
                    return False
        return True

    def _reign_beside(self, k, r, ended_by=None):
        """"its offer hasn't seen the act, and the act hasn't seen its start"."""
        offers = self.offers[ended_by if ended_by is not None else k]
        return not any(self.seen(t, r) for t in offers) and not self.seen_start(r, k)

    def strong_act(self, r, h, lo):
        """r is an act against h's author that stands, comes from a level above, and counts."""
        ro = self.log.ops[r]
        return act_against(ro) == self.log.ops[h].author and self.stands(r) \
            and self.higher(self.level(r), lo) and self.counts(r)

    def settled(self, h, lo, d):
        """Is h settled against the Devices or Leave d?"""
        L = self.log
        if lo == 1:
            k = self.reign[h]
            if k + 1 >= len(self.starts):
                return False
            return any(self.seen(t, h) and not self.seen(t, d) for t in self.offers[k + 1])
        for r in L.order:
            if self.seen(r, h) and not self.seen(r, d) and act_against(L.ops[r]) is not None \
                    and self.strong_act(r, h, lo):
                return True
        return False

    def void(self, h):
        L, o = self.log, self.log.ops[h]
        lo = self.level(h)
        for d in L.order:
            do = L.ops[d]
            if do.kind not in ("Devices", "Leave") or not self._counts_for(d, h):
                continue
            # (a)
            if do.kind == "Devices" and do.author == o.author and do.arg("revoke") == o.device \
                    and not self.seen(d, h) and not self.settled(h, lo, d):
                return "a"
            # (b)
            if lo in (2, 3) and gives(o) and do.kind == "Leave" and do.author == o.author \
                    and self.beside(d, h) \
                    and not (self.cfg.owner_leave == "none" and self.owner_leave_no_effect(d)) \
                    and not self.settled(h, lo, d):
                return "b"
        # (c)
        if lo == 1:
            k = self.reign[h]
            if k + 1 < len(self.starts) and not any(self.seen(t, h) for t in self.offers[k + 1]):
                return "c"
        for r in L.order:
            if not self.beside(r, h):
                continue
            # (d)
            if lo in (2, 3) and act_against(L.ops[r]) is not None and self.strong_act(r, h, lo):
                return "d"
            # (e)
            ro = L.ops[r]
            if lo == 3 and ro.kind == "SetPolicy" and ro.arg("add_members") == "admins" \
                    and self.stands(r):
                return "e"
        # (f)
        if lo in (2, 3):
            return self._void_f(h, lo)
        return None

    def _may_stand(self, h):
        """The solver's pruning: h can stand only if it has the right (rule 4)."""
        return self.right(h)

    def _value(self, h):
        """What h's status must be by rules 4 and 5, from the others'."""
        return self.right(h) and self.void(h) is None

    def equation(self, h):
        return self.st[h] == self._value(h)

    # -- rules 6 and 7 -------------------------------------------------------------------------
    def state(self, S, k):
        key = (S, k)
        if key in self.cache_state:
            return self.cache_state[key]
        L = self.log
        owner = self.owners[k]
        people = {owner} | set(self.owners[:k + 1]) | {about(L.ops[h]) for h in S if about(L.ops[h])}
        persons = {}
        keys = {}
        for x in people:
            persons[x], keys[x] = self.person(x, S, k)
        cap = self.cfg.max_members
        if cap is not None:
            ins = [x for x, p in persons.items() if p.status != "out"]
            if len(ins) > cap:
                stay = [x for x in ins if persons[x].status in ("owner", "admin")]
                if self.cfg.rules == "v5":         # no Add first, then (level, depth, hash)
                    rest = sorted((x for x in ins if persons[x].status == "member"),
                                  key=lambda x: (0,) if keys[x] is None else (1,) + keys[x])
                else:
                    rest = sorted((x for x in ins if persons[x].status == "member"),
                                  key=lambda x: keys[x] or (10 ** 9, b""))
                room = max(0, cap - len(stay))
                for x in rest[room:]:
                    persons[x] = Person()
        policy = dict(DEFAULT_POLICY)
        for f_ in ("send", "add_members"):
            ps = [h for h in S if L.ops[h].kind == "SetPolicy" and L.ops[h].arg(f_) is not None]
            mx = [h for h in ps if not any(self.seen(q, h) for q in ps)]
            if mx:
                vals = {L.ops[h].arg(f_) for h in mx}
                policy[f_] = STRICT[f_] if STRICT[f_] in vals else vals.pop()
        profile = {}
        for f_ in ("name", "picture", "description"):
            ps = [h for h in S if L.ops[h].kind == "SetProfile" and L.ops[h].arg(f_) is not None]
            mx = [h for h in ps if not any(self.seen(q, h) for q in ps)]
            if mx:
                profile[f_] = L.ops[max(mx, key=lambda h: (L.depth[h], h))].arg(f_)
        ts = [h for h in S if L.ops[h].kind == "SetTimer"]
        mx = [h for h in ts if not any(self.seen(q, h) for q in ts)]
        timer = min(L.ops[h].arg("timer") for h in mx) if mx else None
        out = State(owner, persons, policy, profile, timer)
        self.cache_state[key] = out
        return out

    def remaining(self, x, S, k):
        """Rule 6 (b) and (c) for X: (the operations about X that remain, start in, start admin)."""
        L = self.log
        earlier = [j for j in range(k) if self.owners[j] == x]
        if earlier:                                                 # (b)
            start_in, start_admin = True, True
            end = self.starts[max(earlier) + 1]
            ops = [h for h in S if about(L.ops[h]) == x and (end & L.anc[h])]
        else:
            start_in, start_admin = False, False
            ops = [h for h in S if about(L.ops[h]) == x]
        # (c)
        ops = [h for h in ops if not (L.ops[h].kind == "Leave" and self.owner_leave_no_effect(h))]
        lv = {h: self.level(h) for h in ops}
        if self.cfg.drop_l1 == "about":
            l1 = [h for h in ops if lv[h] == 1]
        else:
            l1 = [h for h in S if self.level(h) == 1]
        ops = [h for h in ops if not (lv[h] == 2 and any(self.beside(h, q) for q in l1))]
        proms = [h for h in ops if is_promotion(L.ops[h])]
        ops = [h for h in ops if not (lv[h] == 2 and L.ops[h].kind in ("Remove", "Mute")
                                      and any(self.beside(h, q) for q in proms))]
        proms = [h for h in ops if self._drops_leave(L.ops[h])]
        ops = [h for h in ops if not (L.ops[h].kind == "Leave" and any(
            self.beside(h, q) and not self._leave_kept(h, q) for q in proms))]
        return ops, start_in, start_admin

    def person(self, x, S, k):
        """Rule 6 (a) to (f) for X; returns (Person, the key of 6(g))."""
        L = self.log
        if x == self.owners[k]:
            return Person("owner", False), None                    # (a)
        ops, start_in, start_admin = self.remaining(x, S, k)

        def last(hs):
            return [h for h in hs if not any(self.seen(q, h) for q in hs)]

        # (d)
        mem = last([h for h in ops if L.ops[h].kind in ("Add", "Remove", "Leave") or is_promotion(L.ops[h])])
        if mem:
            inn = not any(L.ops[h].kind in ("Remove", "Leave") for h in mem)
        else:
            inn = start_in
        # (e)
        rl = [h for h in ops if L.ops[h].kind in ("Remove", "Leave")]
        srs = last([h for h in ops if L.ops[h].kind == "SetRole" and all(self.seen(h, q) for q in rl)])
        if srs:
            adm = all(is_promotion(L.ops[h]) for h in srs)
        else:
            adm = start_admin if not rl else False
        # (f)
        mus = last([h for h in ops if L.ops[h].kind in ("Mute", "Unmute")
                    and not any(self.seen(q, h) for q in rl)])
        muted = any(L.ops[h].kind == "Mute" for h in mus)
        if self.cfg.rules == "v5":
            gk = [(self.level(h) or 9, L.depth[h], h) for h in ops if L.ops[h].kind == "Add" or is_promotion(L.ops[h])]
        else:
            gk = [(L.depth[h], h) for h in ops if L.ops[h].kind == "Add" or is_promotion(L.ops[h])]
        if not inn:
            return Person("out", muted), None
        return Person("admin" if adm else "member", muted), (min(gk) if gk else None)

    # -- solving ------------------------------------------------------------------------------
    def solutions(self):
        L = self.log
        free = [h for h in L.order if L.ops[h].kind not in RULE2]
        self.st = {}
        sols = []
        pending = set()

        def check(pend):
            """Check what can be checked; return (ok, still pending)."""
            left = set()
            for h in pend:
                try:
                    if not self.equation(h):
                        return False, None
                except Unknown:
                    left.add(h)
            return True, left

        def rec(i, pend):
            if len(sols) >= self.limit:
                return
            if i == len(free):
                assert not pend
                sols.append(dict(self.st))
                return
            h = free[i]
            try:
                ok = self._may_stand(h)
                vals = [True, False] if ok else [False]
            except Unknown:
                vals = [True, False]
            for v in vals:
                self.st[h] = v
                good, left = check(pend | {h})
                if good:
                    rec(i + 1, left)
                del self.st[h]

        rec(0, pending)
        return sols

    def walk(self):
        """"The order of work": the reigns; then levels 1, 2 and 3, and within each those first
        that others have seen. Returns (statuses, whether they satisfy every equation)."""
        L = self.log
        free = [h for h in L.order if L.ops[h].kind not in RULE2]
        self.st, self.cache_state, self.cache_level = {}, {}, {}
        self.partial = True
        try:
            for want in (1, 2):
                for h in free:
                    if h in self.st:
                        continue
                    o = L.ops[h]
                    if want == 1 and o.author != self.owners[self.reign[h]]:
                        continue
                    if want == 2 and self.level(h) != 2:
                        continue
                    self.st[h] = self._value(h)
            for h in free:
                if h not in self.st:
                    self.st[h] = self._value(h)
        finally:
            self.partial = False
            self.cache_state, self.cache_level = {}, {}
        sol = dict(self.st)
        ok = all(self.equation(h) for h in free)
        self.cache_state, self.cache_level = {}, {}
        return sol, ok

    def final(self, sol):
        self.st = sol
        S = frozenset(h for h in self.log.order if self.stands(h))
        return self.state(S, len(self.starts) - 1)

    def run(self):
        sols = self.solutions()
        states = {}
        for s in sols:
            F = self.final(s)
            states.setdefault(F.key(), (F, s))
        self.sols = sols
        return list(states.values())

    def why_void(self, sol):
        self.st = sol
        out = {}
        for h in self.log.order:
            if self.log.ops[h].kind not in RULE2 and not sol[h]:
                out[h] = "no right" if not self.right(h) else self.void(h)
        return out


def outcome(ops, cfg=TEXT, arrival=None, limit=8, inert=frozenset()):
    """[(state, statuses)] for every distinct end state; and the Group."""
    g = Group(ops, cfg, arrival, limit, inert)
    return g.run(), g
