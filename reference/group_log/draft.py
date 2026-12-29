"""A model of the draft's log rules, from the text alone.

Source: docs/spec/M5b-groups.md on claude/m5b-draft at 6018dad6, §6.1 to §6.7
(and §4 only where §6 points to it). No other file of that branch was read.

The rules are §6.3, steps 1 to 6, with the table of step 4. Where the text
allows more than one program, the choice is a field of `DReadings`; `DTEXT`
is the plainest reading of each. Not modelled: Checkpoint (§6.7, a known hole),
RotateSecret and the secret (§4), SetTimer, links, cut-off bytes (§6.5),
the 16 accounts of one Add (one each here).
"""
from __future__ import annotations

from dataclasses import dataclass, replace

from model import Log, Op, State, mk  # noqa: F401  (mk re-exported for cases)

RANK_OF_ROLE = {"owner": 1, "admin": 2, "member": 3}
RANK0 = ("Create", "Devices", "Leave")
MAX = 250


@dataclass(frozen=True)
class DReadings:
    # Step 4, "it is void if a concurrent operation that stands": one that has
    # been found to stand *so far* in the walk of step 4 ("pass"), or one that
    # stands in the end ("final": the statuses are a fixed point, and the walk
    # by rank no longer matters).
    stand: str = "pass"
    # Step 4, "the state made by those of its ancestors that stand": an ancestor
    # of a later rank has not been walked yet. Count it as standing, or not.
    undecided: str = "standing"
    # Step 6, "a SetRole to admin counts as an Add too": in step 6 only (it adds
    # the target again if a Remove came first: "apply"), also in step 4's table
    # (a concurrent Remove voids it, as it voids an Add: "both"), or in step 4
    # only ("step4").
    setrole_add: str = "apply"
    # "if the target was a member for its author": a member of the group (any
    # role), or one with the role member.
    setrole_member: str = "group"
    # Step 4, row "is the owner's and sets the role of the same target": does a
    # TransferOwner set the role of its target?
    transfer_sets_role: bool = False
    # §6.6 "It counts once the new owner's Accept stands": ownership moves at
    # the Accept ("accept") or at the transfer once accepted ("transfer").
    owner_moves: str = "accept"
    # Does a transfer that no Accept follows still void its author's concurrent
    # owner-only operations (row "is the author's own TransferOwner")?
    unaccepted_voids: bool = True
    # Step 6, "Of two SetProfile or SetPolicy the later one counts": by
    # operation ("op") or each field by itself ("fieldwise").
    fields: str = "op"
    # §6.6 "The one with more of them stands": Seen counted by account or by
    # device; a tie goes to the lower hash, or to neither.
    seen_count: str = "account"
    seen_tie: str = "lower_hash"
    # Which two transfers §6.6 settles: concurrent ones only, or any two by the
    # same owner that no Accept separates.
    seen_pairs: str = "concurrent"


DTEXT = DReadings()


# --------------------------------------------------------------------------
# state and rights

def new_state():
    S = State()
    S.revoked = set()
    return S


def role(S, a):
    return S.roles.get(a)


def permitted(o: Op, S, cfg: DReadings, log=None) -> bool:
    k = o.kind
    if k == "Create":
        return not o.preds
    if o.device in S.revoked:
        return False
    r = S.roles.get(o.author)
    if r is None:
        return False
    rk = RANK_OF_ROLE[r]
    if k == "Add":
        m = o.arg("member")
        if m in S.roles:
            return False
        return rk <= 2 or S.policy.get("add_members") == "all"
    if k in ("Remove", "Mute", "Unmute"):
        m = o.arg("member")
        t = S.roles.get(m)
        if t is None or m == o.author:
            return False
        if k == "Unmute" and m not in S.muted:
            return False
        return rk <= 2 and rk < RANK_OF_ROLE[t]
    if k == "SetRole":
        m, rl = o.arg("member"), o.arg("role")
        t = S.roles.get(m)
        if t is None or t == "owner" or t == rl:
            return False
        return rk <= 2 if rl == "admin" else rk == 1
    if k == "TransferOwner":
        to = o.arg("to")
        return rk == 1 and to in S.roles and to != o.author
    if k == "Accept":
        t = log.ops.get(o.arg("transfer")) if log else None
        return t is not None and t.h in log.anc[o.h] and t.arg("to") == o.author
    if k == "Leave":
        return True                     # an owner's Leave stands, and has no effect (step 6)
    if k in ("SetProfile", "SetPolicy"):
        return rk <= 2
    if k in ("Seen", "Devices"):
        return True
    return False


def owner_only(o: Op, S) -> bool:
    if o.kind in ("TransferOwner",):
        return True
    if o.kind == "SetRole" and o.arg("role") == "member":
        return True
    if o.kind in ("Remove", "Mute", "Unmute") and S.roles.get(o.arg("member")) == "admin":
        return True
    return False


def apply(o: Op, S, cfg: DReadings, ctx) -> None:
    k = o.kind
    if k == "Create":
        S.owner = o.author
        S.roles = {o.author: "owner"}
        S.policy = {"send": "all", "add_members": "admins"}
        S.profile = {"name": o.arg("name", "")}
    elif k == "Add":
        m = o.arg("member")
        if m not in S.roles and len(S.roles) < MAX:      # "An Add past 250 has no effect"
            S.roles[m] = "member"
    elif k == "Remove":
        m = o.arg("member")
        if m in S.roles and S.roles[m] != "owner":
            if RANK_OF_ROLE.get(S.roles.get(o.author, "member"), 3) >= RANK_OF_ROLE[S.roles[m]]:
                S.flags.append(f"{o.author} removes {m} of equal or higher rank")
            del S.roles[m]
            S.muted.pop(m, None)
        elif S.roles.get(m) == "owner":
            S.flags.append(f"{o.author} removes the owner {m}")
            del S.roles[m]
    elif k == "Leave":
        if S.roles.get(o.author) != "owner":              # "An owner's Leave has no effect"
            S.roles.pop(o.author, None)
            S.muted.pop(o.author, None)
    elif k == "SetRole":
        m, rl = o.arg("member"), o.arg("role")
        if m in S.roles:
            if S.roles[m] == "owner":
                S.flags.append(f"owner {m} given role {rl}")
            S.roles[m] = rl
        elif rl == "admin" and cfg.setrole_add in ("apply", "both") and ctx.was_member(o):
            if len(S.roles) < MAX:
                S.roles[m] = "admin"                       # "counts as an Add too"
    elif k == "TransferOwner":
        if cfg.owner_moves == "transfer" and ctx.accepted(o):
            _move(S, o.arg("to"), cfg)
    elif k == "Accept":
        if cfg.owner_moves == "accept":
            t = ctx.log.ops[o.arg("transfer")]
            if ctx.standing(t.h) and S.owner == t.author:
                _move(S, t.arg("to"), cfg)
    elif k == "Mute":
        m = o.arg("member")
        if m in S.roles:
            S.muted[m] = o.arg("cutoff")
    elif k == "Unmute":
        S.muted.pop(o.arg("member"), None)
    elif k in ("SetProfile", "SetPolicy"):
        if cfg.fields == "op" and ctx.later_same_kind(o):
            return
        rec = S.profile if k == "SetProfile" else S.policy
        for f_, v in o.args:
            if f_ != "cutoffs":
                rec[f_] = v
    elif k == "Devices":
        if o.arg("revoke"):
            S.revoked.add(o.arg("revoke"))


def _move(S, to, cfg):
    old = S.owner
    if to not in S.roles:
        S.flags.append(f"ownership to {to}, who is not a member")
        S.owner = to
        return
    if old in S.roles:
        S.roles[old] = "admin"
    S.roles[to] = "owner"
    S.owner = to


# --------------------------------------------------------------------------
# the walk of §6.3

class Draft:
    def __init__(self, log: Log, cfg: DReadings = DTEXT):
        self.log, self.cfg = log, cfg
        self.status = {}
        self._fold_cache = {}
        self.restarts = 0
        self.rank = {h: self._rank(h) for h in log.order}
        self.walk = sorted(log.order, key=lambda h: (self.rank[h], log.pos[h]))

    # -- states ---------------------------------------------------------------
    def fold(self, hs):
        key = tuple(hs)
        if key in self._fold_cache:
            return self._fold_cache[key]
        S = new_state()
        ctx = _Ctx(self)
        for h in hs:
            apply(self.log.ops[h], S, self.cfg, ctx)
        self._fold_cache[key] = S
        return S

    def all_anc_state(self, h):
        anc = self.log.anc[h]
        return self.fold([x for x in self.log.order if x in anc])

    def standing_anc_state(self, h):
        anc = self.log.anc[h]
        und = self.cfg.undecided == "standing"
        return self.fold([x for x in self.log.order
                          if x in anc and self.status.get(x, und)])

    def _rank(self, h):
        o = self.log.ops[h]
        if o.kind in RANK0:
            return 0
        r = self.all_anc_state(h).roles.get(o.author)
        return RANK_OF_ROLE.get(r, 3)

    # -- step 4's table -----------------------------------------------------------
    def voids(self, rh, h):
        """Does r (if it stands) void o, by a row of step 4's table?"""
        L, c = self.log, self.cfg
        if not L.concurrent(rh, h):
            return False
        r, o = L.ops[rh], L.ops[h]
        a = o.author
        if r.kind == "Devices" and r.author == a and r.arg("revoke") == o.device:
            return True
        if r.kind == "Leave" and r.author == a and o.kind != "Create":
            return True
        if r.act and r.target == a:
            return True
        if r.kind == "TransferOwner" and r.author == a:
            if owner_only(o, self.all_anc_state(h)) and (c.unaccepted_voids or self.accepted(r)):
                return True
        So = self.all_anc_state(h)
        if o.kind in ("Remove", "Mute", "SetRole") and So.roles.get(a) == "admin":
            t = o.arg("member")
            sets_role = (r.kind == "SetRole" and r.arg("member") == t) or \
                        (c.transfer_sets_role and r.kind == "TransferOwner" and r.arg("to") == t)
            if sets_role and self.all_anc_state(rh).roles.get(r.author) == "owner":
                return True
        if o.kind == "Add" and So.roles.get(a) == "member" and \
                r.kind == "SetPolicy" and r.arg("add_members") == "admins":
            return True
        if self._is_add(o) and ((r.kind == "Remove" and r.arg("member") == o.arg("member"))
                                or (r.kind == "Leave" and r.author == o.arg("member"))):
            return True
        if o.kind == "Unmute" and r.kind == "Mute" and r.arg("member") == o.arg("member"):
            return True
        if o.kind == "TransferOwner" and r.kind == "Leave" and r.author == o.arg("to"):
            return True
        return False

    def _is_add(self, o):
        if o.kind == "Add":
            return True
        return o.kind == "SetRole" and o.arg("role") == "admin" and \
            self.cfg.setrole_add in ("both", "step4")

    def right(self, h):
        o = self.log.ops[h]
        S = self.all_anc_state(h) if self.rank[h] == 0 else self.standing_anc_state(h)
        return permitted(o, S, self.cfg, self.log)

    def accepted(self, t):
        th = t.h if isinstance(t, Op) else t
        return any(self.log.ops[x].kind == "Accept" and self.log.ops[x].arg("transfer") == th
                   and self.status.get(x, self.cfg.undecided == "standing")
                   for x in self.log.order)

    # -- §6.6: two transfers by one owner -------------------------------------
    def settle_transfers(self):
        L, c = self.log, self.cfg
        ts = [h for h in L.order if L.ops[h].kind == "TransferOwner"]
        losers = set()
        for i, a in enumerate(ts):
            for b in ts[i + 1:]:
                ta, tb = L.ops[a], L.ops[b]
                if ta.author != tb.author:
                    continue
                if c.seen_pairs == "concurrent" and not L.concurrent(a, b):
                    continue
                na, nb = self._seen(a), self._seen(b)
                if na == nb:
                    if c.seen_tie == "lower_hash":
                        losers.add(max(a, b))
                    else:
                        losers |= {a, b}
                else:
                    losers.add(a if na < nb else b)
        return losers

    def _seen(self, th):
        xs = [self.log.ops[x] for x in self.log.order
              if self.log.ops[x].kind == "Seen" and self.log.ops[x].arg("transfer") == th]
        return len({(x.author if self.cfg.seen_count == "account" else x.device) for x in xs})

    # -- the walk -------------------------------------------------------------
    def run(self):
        if self.cfg.stand == "final":
            return self._final()
        pre = self.settle_transfers()
        void_list = set()
        while True:
            self.status = {}
            self._fold_cache.clear()
            for h in self.walk:
                if h in pre or h in void_list:
                    self.status[h] = False
                    continue
                ok = self.right(h)
                if ok:
                    ok = not any(self.status.get(rh) and self.voids(rh, h) for rh in self.log.order)
                self.status[h] = ok
                self._fold_cache.clear()
            # step 5
            new = set()
            for rh in self.walk:
                r = self.log.ops[rh]
                if not self.status[rh] or r.kind not in ("Remove", "Mute"):
                    continue
                for h in self.walk:
                    o = self.log.ops[h]
                    if self.status[h] and (self._is_add(o) or o.kind == "Unmute") \
                            and self.voids(rh, h):
                        new.add(h)
            if new - void_list:
                void_list |= new
                self.restarts += 1
                continue
            break
        return self.final_state()

    def final_state(self):
        self._fold_cache.clear()
        return self.fold([h for h in self.log.order if self.status[h]])

    def _final(self, limit=4):
        """The statuses as a fixed point: every solution (up to `limit`). Walks
        the order of 2, so ancestors are assigned first; an op branches only
        if some concurrent op could void it."""
        self._pre = self.settle_transfers()
        L = self.log
        order = L.order
        self.status = {}
        sv = {h: [r for r in order if self.voids(r, h)] for h in order}
        last = {}
        for i, h in enumerate(order):
            m = max([L.pos[v] for v in sv[h]] + [i])
            last.setdefault(m, []).append(h)
        sols, right = [], {}

        def eq(h):
            ok = right[h] and not any(self.status[r] and self.voids(r, h) for r in sv[h])
            return self.status[h] == ok

        def rec(i):
            if len(sols) >= limit:
                return
            if i == len(order):
                sols.append(dict(self.status))
                return
            h = order[i]
            self._fold_cache.clear()
            right[h] = h not in self._pre and self.right(h)
            for v in ([True, False] if right[h] and sv[h] else [right[h]]):
                self.status[h] = v
                if all(eq(x) for x in last.get(i, [])):
                    rec(i + 1)
                del self.status[h]

        rec(0)
        self.solutions = sols
        if not sols:
            return None
        self.status = sols[0]
        return self.final_state()


class _Ctx:
    def __init__(self, d: Draft):
        self.d, self.log = d, d.log

    def standing(self, h):
        return self.d.status.get(h, self.d.cfg.undecided == "standing")

    def accepted(self, t):
        return self.d.accepted(t)

    def was_member(self, o):
        r = self.d.all_anc_state(o.h).roles.get(o.arg("member"))
        if self.d.cfg.setrole_member == "group":
            return r is not None
        return r == "member"

    def later_same_kind(self, o):
        L = self.log
        return any(L.ops[q].kind == o.kind and L.concurrent(q, o.h) and L.pos[q] > L.pos[o.h]
                   and self.d.status.get(q) for q in L.order)


def dkey(S):
    """What members must agree on, with the revoked devices."""
    return None if S is None else (S.key(), tuple(sorted(S.revoked)))


def outcome(ops, cfg=DTEXT):
    """(state, number of distinct states, Draft). Under stand="final" the number
    counts distinct final states over all solutions (0: none)."""
    d = Draft(Log(ops), cfg)
    S = d.run()
    n = 1
    if cfg.stand == "final":
        keys = set()
        for sol in d.solutions:
            d.status = sol
            keys.add(dkey(d.final_state()))
        if d.solutions:
            d.status = d.solutions[0]
        n = len(keys)
    return S, n, d
