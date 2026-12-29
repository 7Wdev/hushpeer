"""Orch's "levels" proposal (2026-12-29, second one), from orch's message alone.

A. Which operations stand. An author's level is what they were in the state
   made by the standing ancestors. L0a Devices (by the manifest_version chain),
   L0b Leave (void only if its device is revoked and it isn't among the
   revocation's ancestors), L1 the owner's (void by L0 or by the owner's own
   accepted transfer; targets are not asked), L2 the admins' (void by L0, or by
   a concurrent standing L1 that removes, demotes, mutes or cuts the author),
   L3 the members' (the same by L0, L1, L2, and by a policy that closes
   adding). One's own Leave or revocation voids only what one gave. Nobody
   voids an operation of their own level or a higher one.
B. The state from what stands, for each target by itself, without order: the
   standing operations about X that no other standing one about X has among
   its ancestors ("maximal"). A Remove or Leave among them: out. An owner's word
   on X goes before an admin's concurrent one; a promotion before an admin's
   concurrent Remove or Mute. A promotion of somebody who isn't in has no
   effect and never adds. Mute before Unmute; the stricter send and
   add_members; name and picture by field, the later one.

"Each level is final before the next" is a claim to test, so the model does
not walk by level: it solves A as equations (applied iff permitted in the
B-state of the standing ancestors and no standing voider of a lower level
voids it) and counts the distinct final states. A walk by level gives the same
answer whenever the claim holds; where it doesn't, the count is 0 or >= 2.
Where the proposal leaves a choice, it is a field of `LReadings`.
"""
from __future__ import annotations

from dataclasses import dataclass, field

from model import Log, Op, mk  # noqa: F401

LEVEL = {"owner": 1, "admin": 2, "member": 3}
GAVE = ("Add",)


@dataclass(frozen=True)
class LReadings:
    # "A promotion of somebody who isn't in has no effect, and never adds"
    # (literal: "never"), or a standing promotion makes its target a member
    # ("adds"), so that a level needs no member's Add.
    promotion: str = "never"
    # A revoked device's operations: void only what it gave (Add, promotions:
    # "voids only what one gave, as before") or all of them ("L1: void by L0
    # (own device revoked)").
    revoked: str = "gave"
    # The level of an Accept: its author's (literal), or 0 like a Leave.
    accept_level: str = "author"
    # An owner's promotion and demotion of the same X at the same moment
    # (two devices): B does not say. "demote" (the stricter) or "promote".
    role_tie: str = "demote"
    # An owner's Leave: takes the owner out ("out", B as written: "a Remove or
    # Leave among them: out"), or is void ("void": the owner leaves only after
    # transferring, as the draft's step 6 and HLD §10.4 say), or stands with
    # no effect and voids nothing ("noeffect"; its status then needs no
    # transfer, which keeps level 0 well-founded).
    owner_leave: str = "out"
    # One's own Leave also voids one's concurrent Accept (consent given on
    # one device, withdrawn on another): else the new owner is gone.
    leave_voids_accept: bool = False
    # An act against X voids X's operations only if it counts in B (no
    # concurrent promotion of X, no concurrent owner's word on X beats it).
    act_counts: bool = False
    # A Remove or Leave of X ends X's role: only SetRole and Mute ops that are
    # not ancestors of a standing Remove or Leave of X count ("reset"); B as
    # written takes the maximal ones whatever came between ("keep").
    role_reset: str = "keep"
    # Who may Accept: anybody the transfer names ("any", as proposed), or only
    # a member in the Accept's standing ancestors ("member").
    accept_member: str = "any"
    # Cut(X) voids X's ops that are not its ancestors ("not_ancestor": then X,
    # added again, can never act), or only those concurrent with it
    # ("concurrent", orch's decision).
    cut: str = "not_ancestor"
    # A Cut has the right only if X is out in its standing ancestors.
    cut_needs_out: bool = False
    # The owner is always in, and an act against the owner (one who becomes
    # owner by a concurrent Accept) doesn't count.
    owner_in: bool = False


LTEXT = LReadings()


def is_promotion(o):
    return o.kind == "SetRole" and o.arg("role") == "admin"


def gives(o):
    return o.kind == "Add" or is_promotion(o)


def about(o):
    """The account an operation is about, for B."""
    if o.kind in ("Add", "Remove", "Mute", "Unmute", "SetRole", "Cut"):
        return o.arg("member")
    if o.kind == "Leave":
        return o.author
    if o.kind == "TransferOwner":
        return o.arg("to")
    return None


@dataclass
class BState:
    owner: str | None = None
    roles: dict = field(default_factory=dict)
    muted: set = field(default_factory=set)
    policy: dict = field(default_factory=dict)
    profile: dict = field(default_factory=dict)
    revoked: set = field(default_factory=set)
    flags: list = field(default_factory=list)

    def key(self):
        return (self.owner, tuple(sorted(self.roles.items())), tuple(sorted(self.muted)),
                tuple(sorted(self.policy.items())), tuple(sorted(self.profile.items())),
                tuple(sorted(self.revoked)))


class Levels:
    def __init__(self, log: Log, cfg: LReadings = LTEXT, limit=4, kept=frozenset()):
        """kept: transfers that the app has kept (orch: each app keeps the
        first one whose Accept it has seen); at most one for each owner."""
        self.log, self.cfg, self.limit = log, cfg, limit
        self.kept = frozenset(kept)
        self.cache = {}

    # -- B ---------------------------------------------------------------------
    def bstate(self, hs):
        """B over a set of standing operations: a function of the set alone
        (the level of an op in it comes from its ancestors in the set)."""
        key = frozenset(hs)
        if key in self.cache:
            return self.cache[key]
        L = self.log
        ops = [L.ops[h] for h in L.order if h in key]
        S = BState()
        create = next((o for o in ops if o.kind == "Create"), None)
        if create is None:
            self.cache[key] = S
            return S
        S.policy = {"send": "all", "add_members": "admins"}
        S.profile = {"name": create.arg("name", "")}
        for o in ops:
            if o.kind == "Devices" and o.arg("revoke"):
                S.revoked.add(o.arg("revoke"))
        # the owner: follow accepted transfers from the creator
        owner, olds = create.author, set()
        accepted = {o.arg("transfer") for o in ops if o.kind == "Accept"}
        moved = True
        while moved:
            moved = False
            for o in ops:
                if o.kind == "TransferOwner" and o.author == owner and o.h in accepted:
                    olds.add(owner)
                    owner = o.arg("to")
                    moved = True
                    break
        S.owner = owner
        lv = {o.h: self._level_in(o, key) for o in ops}
        targets = {about(o) for o in ops if about(o)} | {create.author}
        for x in targets:
            mine = [o for o in ops if about(o) == x]
            # precedence, over concurrent pairs about X
            keep = []
            for o in mine:
                if lv[o.h] == 2 and any(lv[q.h] == 1 and L.concurrent(o.h, q.h) for q in mine):
                    continue
                if lv[o.h] == 2 and o.kind in ("Remove", "Mute") and \
                        any(is_promotion(q) and L.concurrent(o.h, q.h) for q in mine):
                    continue
                keep.append(o)

            def maximal(kinds):
                xs = [o for o in keep if kinds(o)]
                return [o for o in xs if not any(o.h in L.anc[q.h] for q in xs)]

            mem = maximal(lambda o: (o.kind in ("Add", "Remove") or
                                     (o.kind == "Leave" and not self._owners_leave(o, key)) or
                                     (self.cfg.promotion == "adds" and is_promotion(o))))
            gone = any(o.kind in ("Remove", "Leave") for o in mem)
            inn = (x == create.author or bool(mem)) and not gone
            if self.cfg.owner_in and x == owner:
                inn = True
            if not inn:
                if x == owner:
                    S.flags.append(f"owner {x} is not a member")
                continue
            S.roles[x] = "member"
            if self.cfg.role_reset == "reset":
                ends = [o for o in keep if o.kind in ("Remove", "Leave")]
                keep = [o for o in keep if o.kind not in ("SetRole", "Mute", "Unmute")
                        or not any(o.h in L.anc[e.h] for e in ends)]
            roles = {o.arg("role") for o in maximal(lambda o: o.kind == "SetRole")}
            if roles == {"admin"} or (roles == {"admin", "member"} and self.cfg.role_tie == "promote"):
                S.roles[x] = "admin"
            if any(o.kind == "Mute" for o in maximal(lambda o: o.kind in ("Mute", "Unmute"))):
                S.muted.add(x)
        for x in olds:
            if x in S.roles:
                S.roles[x] = "admin"
        if owner in S.roles:
            S.roles[owner] = "owner"
        for f_, strict in (("send", "admins_only"), ("add_members", "admins")):
            ps = [o for o in ops if o.kind == "SetPolicy" and o.arg(f_) is not None]
            mx = [o for o in ps if not any(o.h in L.anc[q.h] for q in ps)]
            if mx:
                vals = {o.arg(f_) for o in mx}
                S.policy[f_] = strict if strict in vals else vals.pop()
        for f_ in ("name", "picture"):
            ps = [o for o in ops if o.kind == "SetProfile" and o.arg(f_) is not None]
            mx = [o for o in ps if not any(o.h in L.anc[q.h] for q in ps)]
            if mx:
                S.profile[f_] = max(mx, key=lambda o: (L.depth[o.h], o.h)).arg(f_)
        self.cache[key] = S
        return S

    def _owners_leave(self, o, key):
        """A Leave by the owner of its standing ancestors, under "noeffect"."""
        if self.cfg.owner_leave != "noeffect" or o.kind != "Leave":
            return False
        return self.bstate(x for x in self.log.anc[o.h] if x in key).owner == o.author

    def _level_in(self, o, key):
        if o.kind in ("Create", "Devices", "Leave"):
            return 0
        if o.kind == "Accept" and self.cfg.accept_level == "L0":
            return 0
        S = self.bstate(x for x in self.log.anc[o.h] if x in key)
        return LEVEL.get(S.roles.get(o.author), 4)

    # -- A ---------------------------------------------------------------------
    def _level_at(self, o, st):
        return self._level_in(o, frozenset(h for h in self.log.anc[o.h] if st.get(h)))

    def permitted(self, o, S):
        k = o.kind
        if k == "Create":
            return not o.preds
        if k == "Devices":
            return True
        if k == "Leave":
            return not (self.cfg.owner_leave == "void" and S.owner == o.author)
        if k == "Accept":
            t = self.log.ops.get(o.arg("transfer"))
            return t is not None and t.h in self.log.anc[o.h] and t.arg("to") == o.author \
                and (self.cfg.accept_member == "any" or o.author in S.roles)
        if o.device in S.revoked:
            return False
        r = S.roles.get(o.author)
        if r is None:
            return False
        lv = LEVEL[r]
        t = S.roles.get(o.arg("member")) if o.arg("member") else None
        if k == "Add":
            return lv <= 2 or S.policy.get("add_members") == "all"
        if k in ("Remove", "Mute", "Unmute", "Cut"):
            if o.arg("member") == o.author:
                return False
            if k == "Cut":
                return lv == 1 and (not self.cfg.cut_needs_out or o.arg("member") not in S.roles)
            return lv == 1 or (lv == 2 and (t is None or LEVEL[t] > 2))
        if k == "SetRole":
            if o.arg("role") == "admin":
                return lv <= 2
            return lv == 1
        if k == "TransferOwner":
            return lv == 1 and o.arg("to") != o.author
        if k in ("SetProfile", "SetPolicy"):
            return lv <= 2
        if k == "Seen":
            return True
        return False

    def voids(self, r, o, st):
        """Does standing r void o?"""
        L, c = self.log, self.cfg
        if r.h == o.h:
            return False
        a = o.author
        # Cut: every op of the account that isn't an ancestor of the Cut
        if r.kind == "Cut" and r.arg("member") == a and o.h not in L.anc[r.h]:
            if c.cut == "concurrent" and r.h in L.anc[o.h]:
                return False
            return self._level_at(r, st) < self._level_at(o, st)
        # L0a: a revoked device
        if r.kind == "Devices" and r.author == a and r.arg("revoke") == o.device \
                and o.h not in L.anc[r.h]:
            if o.kind == "Devices":
                return r.arg("mv", 0) > o.arg("mv", 0)     # the chain of manifest_version
            if o.kind == "Leave":
                return True
            return gives(o) or c.revoked == "all"
        if o.kind in ("Devices", "Leave"):
            return False
        # one's own Leave voids what one gave
        if r.kind == "Leave" and r.author == a and L.concurrent(r.h, o.h):
            if self._owners_leave(r, frozenset(x for x in L.anc[r.h] if st.get(x))):
                return False
            return gives(o) or (c.leave_voids_accept and o.kind == "Accept")
        # the owner's own accepted transfer
        if r.kind == "TransferOwner" and r.author == a and o.h not in L.anc[r.h] \
                and self._accepted(r, st) and self._level_at(o, st) == 1:
            return True
        if not L.concurrent(r.h, o.h):
            return False
        lr, lo = self._level_at(r, st), self._level_at(o, st)
        if lr >= lo:
            return False
        if (r.kind in ("Remove", "Mute") or
                (r.kind == "SetRole" and r.arg("role") == "member")) and r.arg("member") == a:
            return not c.act_counts or self._counts_in_b(r, lr, st)
        if lo == 3 and o.kind == "Add" and r.kind == "SetPolicy" and r.arg("add_members") == "admins":
            return True
        return False

    def _counts_in_b(self, r, lr, st):
        """B's precedence: an admin's act loses to a concurrent owner's op about
        the same account, and an admin's Remove or Mute to a concurrent
        promotion of it."""
        L, x = self.log, r.arg("member")
        if self.cfg.owner_in and x == self.bstate(h for h in L.order if st.get(h)).owner:
            return False
        if lr != 2:
            return True
        for q in L.order:
            if not st.get(q) or not L.concurrent(q, r.h):
                continue
            qo = L.ops[q]
            if about(qo) != x:
                continue
            if self._level_at(qo, st) == 1:
                return False
            if is_promotion(qo) and r.kind in ("Remove", "Mute"):
                return False
        return True

    def _accepted(self, t, st):
        return any(self.log.ops[x].kind == "Accept" and self.log.ops[x].arg("transfer") == t.h
                   and st.get(x) for x in self.log.order)

    def right(self, h, st):
        o = self.log.ops[h]
        if o.kind == "TransferOwner" and any(
                k != h and self.log.ops[k].author == o.author and self.log.concurrent(k, h)
                for k in self.kept if k in self.log.ops):
            return False                  # another transfer of this owner is kept
        S = self.bstate(x for x in self.log.anc[h] if st.get(x))
        return self.permitted(o, S)

    def solutions(self):
        L = self.log
        order = L.order
        cand = {h: [r for r in order if r != h and self._could_void(L.ops[r], L.ops[h])]
                for h in order}
        sols = []
        self.status = {}
        st = self.status

        # an equation can be checked once its op, its voiders, and the
        # ancestors of those voiders (their levels) are assigned
        last = {}
        for i, h in enumerate(order):
            need = {h} | set(cand[h])
            for r in cand[h]:
                need |= L.anc[r]
                t = L.ops[r].arg("member") if L.ops[r].kind in ("Remove", "Mute", "SetRole") else None
                if t is not None and self.cfg.act_counts:
                    for q in order:
                        if about(L.ops[q]) == t:
                            need |= {q} | L.anc[q]
            last.setdefault(max(L.pos[x] for x in need), []).append(h)

        def rec(i):
            if len(sols) >= self.limit:
                return
            if i == len(order):
                # every equation again, now that all inputs are assigned: `last` does not
                # cover the final owner that owner_in reads (H9 of M5b-groups.md §6.4)
                if all(self._eq(x, st, cand) for x in order):
                    sols.append(dict(st))
                return
            h = order[i]
            ok = self.right(h, st)
            for v in ([True, False] if ok and cand[h] else [ok]):
                st[h] = v
                if all(self._eq(x, st, cand) for x in last.get(i, [])):
                    rec(i + 1)
                del st[h]

        rec(0)
        return sols

    def _could_void(self, r, o):
        a = o.author
        if r.kind == "Cut" and r.arg("member") == a:
            return True
        if r.kind == "Devices" and r.author == a:
            return True
        if r.kind == "Leave" and r.author == a and (gives(o) or o.kind == "Accept"):
            return True
        if r.kind == "TransferOwner" and r.author == a:
            return True
        if r.kind in ("Remove", "Mute") and r.arg("member") == a:
            return True
        if r.kind == "SetRole" and r.arg("role") == "member" and r.arg("member") == a:
            return True
        if o.kind == "Add" and r.kind == "SetPolicy" and r.arg("add_members") == "admins":
            return True
        if r.kind == "Accept":   # an Accept makes a transfer void its author's ops
            t = self.log.ops.get(r.arg("transfer"))
            return t is not None and t.author == a
        return False

    def _eq(self, h, st, cand):
        o = self.log.ops[h]
        ok = self.right(h, st) and not any(
            st[r] and self.voids(self.log.ops[r], o, st) for r in cand[h]
            if self.log.ops[r].kind != "Accept")
        return st[h] == ok

    def run(self):
        sols = self.solutions()
        states = {}
        for s in sols:
            self.status = s
            S = self.bstate(h for h in self.log.order if s[h])
            states.setdefault(S.key(), (S, s))
        self.sols = sols
        return list(states.values())


def outcome(ops, cfg=LTEXT, kept=()):
    """[(state, statuses)] for every distinct final state (one if the rules hold)."""
    return Levels(Log(ops), cfg, kept=kept).run()
