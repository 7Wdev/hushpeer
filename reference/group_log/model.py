"""A model of the group log's rules, from the text alone.

Sources: HLD §10.1, §10.2, §10.4, §10.5 and docs/ALGORITHMS.md §13, as on main
a9c430e2. Signatures are a stand-in: an operation's author is taken as given.
The hash is BLAKE2b over a canonical text form, also a stand-in; only the order
it gives matters here.

Where the text does not decide, the choice is a field of `Readings`. `TEXT` is
the text taken literally, choosing the plainest reading where it is silent.
`PROPOSED` is what docs/reports/M5b-log-rules.md proposes.

The rules of ALGORITHMS §13, step 3 and 4, are read as equations over the
status of every operation (applied or rejected):

    applied(o) = permitted(o, pred_state(o)) and not any(applied(r) for r in voiders(o))

Step 4 refers to "a concurrent *applied* operation", and that one may come later
in the order of step 2, so the equations have to be solved as a whole.
`resolve` lists every solution. More than one solution means the text allows two
programs; no solution means it allows none.
"""
from __future__ import annotations

import hashlib
import heapq
from dataclasses import dataclass, field, replace
from functools import cached_property

RANK = {"member": 1, "admin": 2, "owner": 3}
GROUP_MAX_MEMBERS = 250


# --------------------------------------------------------------------------
# Readings: one field for every place where the text allows two programs.

@dataclass(frozen=True)
class Readings:
    # Two concurrent SetProfile/SetPolicy writing the same field:
    # "later" = ALGORITHMS §13 step 4 (later in the order of step 2 wins);
    # "lower_hash" = HLD §10.1 ("ties break by the lower operation hash").
    tie: str = "later"
    # "the state produced by its own predecessors" (§13 step 3, HLD §10.1):
    # "local" = replay of the ancestors as a log of their own;
    # "global" = the ancestors, each with the status it has in the whole log.
    pred_state: str = "local"
    # Which concurrent acts void the target's operations (§13 step 4).
    void_by: frozenset = frozenset({"remove", "demote", "mute"})
    # A voider counts if it is "applied" (step 4 as written), or if it is only
    # "authorised" (permitted by its own predecessors, whatever its status).
    voider: str = "applied"
    # Which of the target's operations a concurrent Mute voids: "all" (step 4
    # as written), "all_but_leave" (§10.4: a muted member "may still send ...
    # Leave"), "none" (mute concerns messages only).
    mute_voids: str = "all"
    # An act against Y is void if a concurrent applied operation raises Y to
    # the actor's rank or above (SetRole admin, TransferOwner).
    raise_guard: bool = False
    # Leave(X) beats a concurrent Add(X), as Remove(X) does.
    leave_beats_add: bool = False
    # Concurrent TransferOwner: "sequential" (each judged by its own
    # predecessors, applied in order: the later one wins), "first" (the earlier
    # in order wins), "both_void".
    transfer: str = "sequential"
    # A TransferOwner is void if its target leaves concurrently: tried first,
    # and it closes a cycle Remove(Y) -> Leave(Y) -> TransferOwner(Y) -> Remove(Y)
    # with no solution (see the report). Kept to show that.
    transfer_needs_target: bool = False
    # A Leave is void if a concurrent applied TransferOwner makes the leaver
    # owner: the new owner leaves only after transferring, as §10.4 says.
    leave_void_by_transfer: bool = False
    # What the old owner becomes after TransferOwner.
    old_owner_becomes: str = "admin"
    # A RotateSecret is void if a concurrent applied Remove takes away someone
    # who was a member in the rotation's own predecessor state.
    rotate_void: bool = False
    # A SetRole whose target is owner in the replay state has no effect (a
    # promotion concurrent with a transfer to the same account).
    setrole_spares_owner: bool = False
    # Who may RotateSecret: "any" member, or "admin".
    rotate_who: str = "any"
    # Two concurrent SetPolicy/SetProfile: "op" = the winning operation wins
    # as a whole and the other has no effect ("the one ... wins", §13 step 4,
    # as written); "fieldwise" = each field by itself, written by the last
    # applied operation that names it; "whole" = every operation writes the
    # whole record as its author saw it.
    fields: str = "op"
    # Default of add_members at creation: the text gives none.
    add_members_default: str = "admins"


TEXT = Readings()
PROPOSED = Readings(
    pred_state="global",
    fields="fieldwise",
    mute_voids="none",
    raise_guard=True,
    transfer="both_void",
    leave_void_by_transfer=True,
    rotate_void=True,
    setrole_spares_owner=True,
)


# --------------------------------------------------------------------------
# Operations

@dataclass(frozen=True)
class Op:
    author: str             # account
    device: str             # signing device (stand-in for the DSK signature)
    kind: str
    args: tuple = ()        # sorted (key, value) pairs
    preds: frozenset = frozenset()
    nonce: int = 0          # stands in for a signature's randomness

    def arg(self, k, default=None):
        return dict(self.args).get(k, default)

    @cached_property
    def h(self) -> bytes:
        text = repr((self.author, self.device, self.kind, self.args,
                     sorted(p.hex() for p in self.preds), self.nonce))
        return hashlib.blake2b(text.encode(), digest_size=32).digest()

    @property
    def target(self):
        """The account this operation acts against, if it is an act against one."""
        if self.kind in ("Remove", "Mute", "Unmute"):
            return self.arg("member")
        if self.kind == "SetRole" and self.arg("role") == "member":
            return self.arg("member")
        return None

    @property
    def act(self):
        """'remove', 'demote' or 'mute' for the acts named in §13 step 4."""
        if self.kind == "Remove":
            return "remove"
        if self.kind == "SetRole" and self.arg("role") == "member":
            return "demote"
        if self.kind == "Mute":
            return "mute"
        return None

    def short(self):
        a = ",".join(f"{k}={v.hex()[:6] if isinstance(v, bytes) else v}"
                     for k, v in self.args if k != "cutoff")
        return f"{self.device} {self.kind}({a})"


def mk(author, device, kind, preds=(), nonce=0, **args):
    ps = frozenset(p.h if isinstance(p, Op) else p for p in preds)
    return Op(author, device, kind, tuple(sorted(args.items())), ps, nonce)


# --------------------------------------------------------------------------
# The log as a graph: ancestors, depth, the order of step 2

class Log:
    def __init__(self, ops):
        self.ops = {o.h: o for o in ops}
        for o in self.ops.values():
            missing = [p for p in o.preds if p not in self.ops]
            if missing:
                raise ValueError("predecessor missing: park the operation (§13 step 1)")
        # depth = 1 + max depth of predecessors (genesis: 1); then the order of
        # step 2: repeatedly take the ready operation with the smallest
        # (depth, hash).
        self.depth, self.anc = {}, {}
        children = {h: [] for h in self.ops}
        waiting = {h: len(o.preds) for h, o in self.ops.items()}
        for h, o in self.ops.items():
            for p in o.preds:
                children[p].append(h)
        ready = []
        for h, n in waiting.items():
            if n == 0:
                self.depth[h] = 1
                heapq.heappush(ready, (1, h))
        self.order = []
        while ready:
            _, h = heapq.heappop(ready)
            o = self.ops[h]
            a = set()
            for p in o.preds:
                a.add(p)
                a |= self.anc[p]
            self.anc[h] = frozenset(a)
            self.order.append(h)
            for c in children[h]:
                waiting[c] -= 1
                if waiting[c] == 0:
                    self.depth[c] = 1 + max(self.depth[p] for p in self.ops[c].preds)
                    heapq.heappush(ready, (self.depth[c], c))
        if len(self.order) != len(self.ops):
            raise ValueError("cycle")
        self.pos = {h: i for i, h in enumerate(self.order)}

    def concurrent(self, a, b):
        return a != b and a not in self.anc[b] and b not in self.anc[a]

    def sub(self, hs):
        return Log([self.ops[h] for h in hs])

    def label(self, h):
        return f"op{self.pos[h]}"

    def show(self):
        lines = []
        for h in self.order:
            o = self.ops[h]
            ps = ",".join(sorted(self.label(p) for p in o.preds)) or "-"
            lines.append(f"  {self.label(h):5} d{self.depth[h]} {h.hex()[:6]}  "
                         f"{o.short():40} after {ps}")
        return "\n".join(lines)


# --------------------------------------------------------------------------
# State

@dataclass
class State:
    owner: str | None = None
    roles: dict = field(default_factory=dict)     # account -> role, members only
    former: set = field(default_factory=set)      # removed or left
    removed: set = field(default_factory=set)     # removed (not left), not added again
    muted: dict = field(default_factory=dict)     # account -> (until, cutoff)
    gaps: list = field(default_factory=list)      # (account, cutoff, resume|None, kind)
    policy: dict = field(default_factory=dict)
    profile: dict = field(default_factory=dict)
    secret: bytes | None = None                   # hash of the op that set it
    flags: list = field(default_factory=list)     # invariant breaches seen while folding

    def copy(self):
        return State(self.owner, dict(self.roles), set(self.former), set(self.removed),
                     dict(self.muted),
                     list(self.gaps), dict(self.policy), dict(self.profile),
                     self.secret, list(self.flags))

    def key(self):
        """What members must agree on."""
        return (self.owner, tuple(sorted(self.roles.items())),
                tuple(sorted(self.muted)), tuple(sorted(self.policy.items(), key=str)),
                tuple(sorted(self.profile.items())), self.secret)


def permitted(o: Op, S: State, cfg: Readings) -> bool:
    """§10.4's table: may the author do this in state S?"""
    k = o.kind
    if k == "Create":
        return not o.preds and S.owner is None
    r = S.roles.get(o.author)
    if r is None:
        return False
    rank = RANK[r]
    if k == "Add":
        m = o.arg("member")
        if m in S.roles or len(S.roles) >= GROUP_MAX_MEMBERS:
            return False
        return rank >= 2 or S.policy.get("add_members") == "all"
    if k in ("Remove", "Mute", "Unmute"):
        m = o.arg("member")
        t = S.roles.get(m)
        if t is None or m == o.author:
            return False
        if k == "Unmute" and m not in S.muted:
            return False
        return rank >= 2 and rank > RANK[t]   # only the owner acts against an admin
    if k == "SetRole":
        m, role = o.arg("member"), o.arg("role")
        t = S.roles.get(m)
        if t is None or t == "owner" or t == role:
            return False
        return rank >= 2 if role == "admin" else rank == 3
    if k == "TransferOwner":
        to = o.arg("to")
        return rank == 3 and to in S.roles and to != o.author
    if k == "Leave":
        return rank < 3                        # owner leaves only after transferring
    if k in ("SetProfile", "SetPolicy", "CreateLink", "RevokeLink"):
        return rank >= 2
    if k == "RotateSecret":
        return cfg.rotate_who == "any" or rank >= 2
    return False


def apply(o: Op, S: State, cfg: Readings, ctx) -> None:
    k = o.kind
    if k == "Create":
        S.owner = o.author
        S.roles = {o.author: "owner"}
        S.policy = {"send": "all", "add_members": cfg.add_members_default}
        S.profile = {"name": o.arg("name", "")}
        S.secret = o.h
    elif k == "Add":
        m = o.arg("member")
        S.roles[m] = "member"
        S.former.discard(m)
        S.removed.discard(m)
    elif k in ("Remove", "Leave"):
        m = o.arg("member") if k == "Remove" else o.author
        if k == "Remove" and RANK[S.roles.get(o.author, "member")] <= RANK[S.roles.get(m, "member")]:
            S.flags.append(f"{o.author} removes {m} of equal or higher rank")
        S.roles.pop(m, None)
        S.former.add(m)
        if k == "Remove":
            S.removed.add(m)
        S.muted.pop(m, None)
    elif k == "SetRole":
        m = o.arg("member")
        if m in S.roles:
            if S.roles[m] == "owner":
                if cfg.setrole_spares_owner:
                    return
                S.flags.append(f"owner {m} given role {o.arg('role')}")
            S.roles[m] = o.arg("role")
    elif k == "TransferOwner":
        old, to = S.owner, o.arg("to")
        if old in S.roles:
            S.roles[old] = cfg.old_owner_becomes
        if to in S.roles:
            S.roles[to] = "owner"
        else:
            S.flags.append(f"ownership to {to}, who is not a member")
        S.owner = to
    elif k == "Mute":
        m = o.arg("member")
        if m in S.roles:
            S.muted[m] = (o.arg("until"), o.arg("cutoff"))
            S.gaps.append((m, o.arg("cutoff"), None, "mute"))
    elif k == "Unmute":
        m = o.arg("member")
        S.muted.pop(m, None)
        S.gaps = [(a, c, o.arg("resume") if (a == m and r is None and g == "mute") else r, g)
                  for a, c, r, g in S.gaps]
    elif k in ("SetProfile", "SetPolicy"):
        rec = S.profile if k == "SetProfile" else S.policy
        if cfg.fields == "op" and ctx.beaten(o):
            return
        given = {kk: v for kk, v in o.args if kk != "cutoffs"}
        if cfg.fields == "whole":
            seen = ctx.pred_state(o.h)
            base = dict(seen.profile if k == "SetProfile" else seen.policy)
            base.update(given)
            given = base
        for f_, v in given.items():
            if cfg.fields != "op" and cfg.tie == "lower_hash" \
                    and ctx.lower_concurrent_writer(o, f_):
                continue
            rec[f_] = v
        if k == "SetPolicy" and "send" in given:
            if given["send"] == "admins_only":
                for a, c in dict(o.arg("cutoffs", ())).items():
                    S.gaps.append((a, c, None, "readonly"))
            else:
                resume = dict(o.arg("cutoffs", ()))
                S.gaps = [(a, c, resume.get(a, 0) if (r is None and g == "readonly") else r, g)
                          for a, c, r, g in S.gaps]
    elif k == "RotateSecret":
        S.secret = o.h
    # CreateLink / RevokeLink: no effect on roles; not modelled further (M5b-2).


# --------------------------------------------------------------------------
# Resolution

class Ambiguous(Exception):
    pass


class Resolver:
    """Solves the status equations of one log under one reading."""

    _local_cache: dict = {}

    def __init__(self, log: Log, cfg: Readings, limit=16):
        self.log, self.cfg, self.limit = log, cfg, limit
        self.fold_cache = {}
        self.local_ambiguous = False
        # structural voiders: concurrent operations that would void o if applied
        self.sv = {h: self._structural_voiders(h) for h in log.order}

    # -- voiders -----------------------------------------------------------
    def _structural_voiders(self, h):
        L, c = self.log, self.cfg
        o = L.ops[h]
        out = []
        for rh in L.order:
            if not L.concurrent(h, rh):
                continue
            r = L.ops[rh]
            if r.act in c.void_by and r.target == o.author and o.kind != "Create":
                if r.act == "mute":
                    if c.mute_voids == "none":
                        continue
                    if c.mute_voids == "all_but_leave" and o.kind == "Leave":
                        continue
                out.append(rh)
            elif o.kind == "Add" and r.kind == "Remove" and r.arg("member") == o.arg("member"):
                out.append(rh)
            elif c.leave_beats_add and o.kind == "Add" and r.kind == "Leave" \
                    and r.author == o.arg("member"):
                out.append(rh)
            elif c.raise_guard and o.act and self._raises(r, o.target):
                out.append(rh)
            elif c.transfer == "first" and o.kind == r.kind == "TransferOwner" \
                    and L.pos[rh] < L.pos[h]:
                out.append(rh)
            elif c.transfer_needs_target and o.kind == "TransferOwner" and r.kind == "Leave" \
                    and r.author == o.arg("to"):
                out.append(rh)
            elif c.leave_void_by_transfer and o.kind == "Leave" and r.kind == "TransferOwner" \
                    and r.arg("to") == o.author:
                out.append(rh)
            elif c.rotate_void and o.kind == "RotateSecret" and r.kind == "Remove":
                out.append(rh)
        return out

    @staticmethod
    def _raises(r, y):
        return (r.kind == "SetRole" and r.arg("role") == "admin" and r.arg("member") == y) or \
               (r.kind == "TransferOwner" and r.arg("to") == y)

    def _voider_counts(self, o, rh, st):
        """Does applied voider rh void o? (some edges need a state condition)"""
        r = self.log.ops[rh]
        c = self.cfg
        if c.raise_guard and o.act and self._raises(r, o.target):
            # raised to the actor's rank or above
            new = RANK["owner"] if r.kind == "TransferOwner" else RANK["admin"]
            actor = self.pred_state(o.h, st).roles.get(o.author)
            return actor is not None and new >= RANK[actor]
        if c.rotate_void and o.kind == "RotateSecret" and r.kind == "Remove":
            return r.arg("member") in self.pred_state(o.h, st).roles
        return True

    # -- states --------------------------------------------------------------
    def fold(self, hs_applied_in_order, st=None):
        S = State()
        for h in hs_applied_in_order:
            apply(self.log.ops[h], S, self.cfg, _Ctx(self, st))
        return S

    def pred_state(self, h, st=None):
        if self.cfg.pred_state == "local":
            return self._local_state(h)
        anc = self.log.anc[h]
        app = tuple(x for x in self.log.order if x in anc and st.get(x))
        if app not in self.fold_cache:
            self.fold_cache[app] = self.fold(app, st)
        return self.fold_cache[app]

    def _local_state(self, h):
        anc = self.log.anc[h]
        key = (self.cfg, anc)
        if key not in Resolver._local_cache:
            if not anc:
                Resolver._local_cache[key] = (State(), False)
            else:
                sub = self.log.sub(anc)
                r = Resolver(sub, self.cfg, limit=2)
                sols = r.solutions()
                amb = len(sols) != 1 or r.local_ambiguous
                st = dict(sols[0]) if sols else {x: False for x in sub.order}
                app = [x for x in sub.order if st[x]]
                Resolver._local_cache[key] = (r.fold(app, st), amb)
        S, amb = Resolver._local_cache[key]
        if amb:
            self.local_ambiguous = True
        return S

    def authorised(self, h, st):
        o = self.log.ops[h]
        if not permitted(o, self.pred_state(h, st), self.cfg):
            return False
        if self.cfg.transfer == "both_void" and o.kind == "TransferOwner":
            for rh in self.log.order:
                r = self.log.ops[rh]
                if r.kind == "TransferOwner" and self.log.concurrent(h, rh) \
                        and permitted(r, self.pred_state(rh, st), self.cfg):
                    return False
        return True

    # -- solving ---------------------------------------------------------------
    def solutions(self):
        L = self.log
        order = L.order
        n = len(order)
        out = []
        st = {}
        auth = {}
        # an op's equation can be checked once it and all its voiders are assigned
        last_needed = {}
        for i, h in enumerate(order):
            m = max([L.pos[v] for v in self.sv[h]] + [i])
            last_needed.setdefault(m, []).append(h)

        def ok(h):
            o = L.ops[h]
            # with rotate_void / raise_guard the edge needs a state condition
            live = auth if self.cfg.voider == "authorised" else st
            voided = any(live[v] and self._voider_counts(o, v, st) for v in self.sv[h])
            return st[h] == (auth[h] and not voided)

        def rec(i):
            if len(out) >= self.limit:
                return
            if i == n:
                out.append(tuple((h, st[h]) for h in order))
                return
            h = order[i]
            auth[h] = self.authorised(h, st)
            choices = [False] if not auth[h] else ([True] if not self.sv[h] else [True, False])
            for v in choices:
                st[h] = v
                if all(ok(x) for x in last_needed.get(i, [])):
                    rec(i + 1)
                del st[h]
            self.fold_cache.clear() if len(self.fold_cache) > 4096 else None

        rec(0)
        return out

    def final(self):
        """(state, number of solutions, applied hashes); raises Ambiguous if none."""
        sols = self.solutions()
        if not sols:
            raise Ambiguous("no solution")
        st = dict(sols[0])
        app = [h for h in self.log.order if st[h]]
        return self.fold(app, st), len(sols), st


class _Ctx:
    def __init__(self, res, st):
        self.res, self.st = res, st

    def pred_state(self, h):
        if self.res.cfg.pred_state == "local":
            return self.res._local_state(h)
        return self.res.pred_state(h, self.st or {})

    def beaten(self, o):
        """Is o beaten by a concurrent applied operation of its kind?"""
        L = self.res.log
        for qh in L.order:
            q = L.ops[qh]
            if q.kind != o.kind or not L.concurrent(qh, o.h):
                continue
            if self.st is not None and not self.st.get(qh):
                continue
            if self.res.cfg.tie == "later" and L.pos[qh] > L.pos[o.h]:
                return True
            if self.res.cfg.tie == "lower_hash" and qh < o.h:
                return True
        return False

    def lower_concurrent_writer(self, o, f_):
        L = self.res.log
        for qh in L.order:
            q = L.ops[qh]
            if q.kind == o.kind and qh < o.h and L.concurrent(qh, o.h) \
                    and (self.st is None or self.st.get(qh)) and f_ in dict(q.args):
                return True
        return False


def final(ops, cfg=TEXT, limit=16):
    log = ops if isinstance(ops, Log) else Log(ops)
    return Resolver(log, cfg, limit).final()


def count_solutions(ops, cfg=TEXT, limit=4):
    log = ops if isinstance(ops, Log) else Log(ops)
    r = Resolver(log, cfg, limit)
    return len(r.solutions()), r.local_ambiguous


# --------------------------------------------------------------------------
# Secret holders (§10.2): who holds the secret in force at the end

def secret_holders(log: Log, cfg: Readings, st, S_final: State):
    """Accounts that hold the final secret: the members its rotator knew, and
    whoever was added later by someone who held it (the welcome carries it)."""
    r = Resolver(log, cfg)
    cur = S_final.secret
    if cur is None:
        return set()
    o = log.ops[cur]
    holders = set(r.pred_state(cur, st).roles) | {o.author}
    for h in log.order:
        x = log.ops[h]
        if st.get(h) and x.kind == "Add":
            ps = r.pred_state(h, st)
            if ps.secret == cur:
                holders.add(x.arg("member"))
    return holders


# --------------------------------------------------------------------------
# Messages and cut-offs (§10.4)

@dataclass(frozen=True)
class Msg:
    account: str
    device: str
    chain: int       # which sender chain of the device (chains change every 7 days)
    counter: int     # counter within the chain
    sent_ms: int = 0


def visible(msg: Msg, S: State, cut="counter", now_ms=None, clock="sender",
            missing="free"):
    """Is a group message shown, given the final log state?

    cut="counter": a cut-off is one counter per member (§10.4 as written);
    cut="chain": a cut-off maps device -> (chain, counter); a chain or device
    that it does not name is above the cut-off.
    clock: how `Mute{until}` is judged: by the message's sent_ms ("sender") or
    by the receiver's clock now_ms ("receiver").
    missing: a non-admin in a read-only group whom the SetPolicy's cut-offs do
    not name (added or demoted concurrently): "free" (no cut-off, no limit) or
    "closed" (everything is above a missing cut-off)."""
    if msg.account not in S.roles:
        return False
    if S.policy.get("send") == "admins_only" and S.roles[msg.account] == "member" \
            and not any(a == msg.account and g == "readonly" and r is None
                        for a, c, r, g in S.gaps):
        if missing == "closed":
            return False
    for a, c, resume, kind in S.gaps:
        if a != msg.account:
            continue
        if kind == "mute" and resume is None and a in S.muted:
            until = S.muted[a][0]
            t = msg.sent_ms if clock == "sender" else now_ms
            if until is not None and t is not None and t >= until:
                continue
        if not _above(msg, c, cut):
            continue
        if resume is None or not _above(msg, resume, cut, inclusive=True):
            return False
    return True


def _above(msg, c, cut, inclusive=False):
    if cut == "counter":
        return msg.counter >= c if inclusive else msg.counter > c
    e = dict(c).get(msg.device)
    if e is None:
        return True
    ch, ctr = e
    if msg.chain != ch:
        return msg.chain > ch
    return msg.counter >= ctr if inclusive else msg.counter > ctr
