"""The simpler walk orch proposed to the draft's author (2026-12-29), from
orch's message alone, beside draft.py (which stays the draft as written).

1. Order: an operation is judged only when all its ancestors are. Among the
   ready ones: by rank (judged in the state of its standing ancestors), then
   (depth, hash).
2. Again: whenever an operation that stands voids one that was found standing
   before it, that one goes on the list of void ones and the walk begins
   again, for every row alike. The list only grows.
3. Rank 0: Devices before Leave; a Leave voids no Devices; of two revocations
   of one account the higher manifest_version stands.
4. An account's own Leave or revocation voids what it gave (Add, promotions),
   never its Remove or Mute. Cut(account), owner only: every operation of that
   account that is not an ancestor of the Cut is void.
5. SetRole counts as an Add only in the table. By field for SetPolicy and
   SetProfile; admins_only wins over a concurrent all. A transfer sets its
   target's role, and voids only once it is accepted.

Everything else is the draft's §6.3 as in draft.py. Where the proposal leaves
a choice, it is a field of `WReadings`.
"""
from __future__ import annotations

from dataclasses import dataclass, replace

import draft as D
from draft import DReadings, Draft, new_state, owner_only
from model import Log, Op, mk  # noqa: F401


@dataclass(frozen=True)
class WReadings(DReadings):
    setrole_add: str = "step4"
    fields: str = "fieldwise"
    transfer_sets_role: bool = True
    unaccepted_voids: bool = False
    # 4. "voids what it gave (Add, promotions), never its Remove or Mute": the
    # author's other operations (SetProfile, SetPolicy, Unmute, TransferOwner,
    # a demotion, ...) are void too ("all_but_restrictions"), or stand ("gave").
    gave: str = "gave"
    # 4. Cut: "every operation of that account that isn't an ancestor of the
    # Cut" - also those written after the Cut, if the account is added again
    # ("future"), or only those concurrent with it ("concurrent").
    cut: str = "future"
    # 2. The list only grows ("grow"), or an entry leaves the list when the
    # operation that put it there is found void ("reasons": for comparison
    # only; it may not end).
    list_mode: str = "grow"


WTEXT = WReadings()


def permitted(o: Op, S, cfg, log=None):
    if o.kind == "Cut":
        return S.roles.get(o.author) == "owner" and o.arg("member") != o.author \
            and o.device not in S.revoked
    return D.permitted(o, S, cfg, log)


class Walk(Draft):
    def __init__(self, log: Log, cfg: WReadings = WTEXT):
        self.log, self.cfg = log, cfg
        self.status, self._fold_cache, self.restarts = {}, {}, 0
        self.found_order = []
        self.listed = {}            # void op -> the op that put it on the list

    # -- the table, with 3., 4. and 5. ------------------------------------------
    def voids(self, rh, h):
        L, c = self.log, self.cfg
        r, o = L.ops[rh], L.ops[h]
        a = o.author
        # Cut: every op of that account that is not an ancestor of the Cut
        if r.kind == "Cut" and r.arg("member") == a and rh != h:
            if h in L.anc[rh]:
                return False
            return c.cut == "future" or L.concurrent(rh, h)
        if not L.concurrent(rh, h):
            return False
        # 3. two revocations of one account: the higher manifest_version stands
        if r.kind == "Devices" and o.kind == "Devices" and r.author == a:
            return r.arg("mv", 0) > o.arg("mv", 0)
        gave = o.kind == "Add" or (o.kind == "SetRole" and o.arg("role") == "admin")
        restriction = o.kind in ("Remove", "Mute") or \
            (o.kind == "SetRole" and o.arg("role") == "member")
        # 4. an account's own revocation voids what the revoked device gave
        if r.kind == "Devices" and r.author == a and r.arg("revoke") == o.device:
            return gave or (c.gave == "all_but_restrictions" and not restriction)
        # 3./4. an account's own Leave voids what it gave; never a Devices
        if r.kind == "Leave" and r.author == a:
            if o.kind == "Devices":
                return False
            return gave or (c.gave == "all_but_restrictions" and not restriction
                            and o.kind != "Leave")
        if r.act and r.target == a:
            return True
        if r.kind == "TransferOwner" and r.author == a:
            if owner_only(o, self.standing_anc_state(h)) and self.accepted(r):
                return True
        So = self.standing_anc_state(h)
        if o.kind in ("Remove", "Mute", "SetRole") and So.roles.get(a) == "admin":
            t = o.arg("member")
            sets_role = (r.kind == "SetRole" and r.arg("member") == t) or \
                        (r.kind == "TransferOwner" and r.arg("to") == t)
            if sets_role and self.standing_anc_state(rh).roles.get(r.author) == "owner":
                return True
        if o.kind == "Add" and So.roles.get(a) == "member" and \
                r.kind == "SetPolicy" and r.arg("add_members") == "admins":
            return True
        if gave and ((r.kind == "Remove" and r.arg("member") == o.arg("member"))
                     or (r.kind == "Leave" and r.author == o.arg("member"))):
            return True
        if o.kind == "Unmute" and r.kind == "Mute" and r.arg("member") == o.arg("member"):
            return True
        if o.kind == "TransferOwner" and r.kind == "Leave" and r.author == o.arg("to"):
            return True
        return False

    def right(self, h):
        o = self.log.ops[h]
        S = self.all_anc_state(h) if o.kind in D.RANK0 else self.standing_anc_state(h)
        return permitted(o, S, self.cfg, self.log)

    def rank_key(self, h):
        o = self.log.ops[h]
        if o.kind in ("Create", "Devices"):
            r = (0, 0)
        elif o.kind == "Leave":
            r = (0, 1)
        else:
            role = self.standing_anc_state(h).roles.get(o.author)
            r = (D.RANK_OF_ROLE.get(role, 3), 0)
        return (r, self.log.depth[h], h)

    # -- the walk ------------------------------------------------------------
    def run(self):
        pre = self.settle_transfers()
        void_list = set()
        L = self.log
        limit = 4 * len(L.order) + 8
        while True:
            self.status, self.found_order = {}, []
            self._fold_cache.clear()
            again = None
            while len(self.status) < len(L.order):
                ready = [h for h in L.order if h not in self.status
                         and all(p in self.status for p in L.anc[h])]
                h = min(ready, key=self.rank_key)
                if h in pre or h in void_list:
                    self.status[h] = False
                else:
                    ok = self.right(h) and not any(
                        self.status.get(r) and self.voids(r, h) for r in self.found_order)
                    self.status[h] = ok
                    if ok:
                        self.found_order.append(h)
                self._fold_cache.clear()
                if self.status[h]:
                    # 2.: does any standing op now void one found standing before?
                    for g in self.found_order:
                        for r in self.found_order:
                            if r != g and self.voids(r, g):
                                again = (g, r)
                                break
                        if again:
                            break
                if again:
                    break
            if again:
                g, r = again
                void_list.add(g)
                self.listed[g] = r
                if self.cfg.list_mode == "reasons":
                    # drop entries whose voider is void in this walk
                    pass
                self.restarts += 1
                if self.restarts > limit:
                    raise RuntimeError("the walk does not end")
                continue
            if self.cfg.list_mode == "reasons":
                stale = {g for g, r in self.listed.items() if not self.status.get(r)}
                if stale & void_list:
                    void_list -= stale
                    for g in stale:
                        self.listed.pop(g, None)
                    self.restarts += 1
                    if self.restarts > limit:
                        raise RuntimeError("the walk does not end")
                    continue
            break
        self.void_list = void_list
        return self.final_state()

    def final_state(self):
        self._fold_cache.clear()
        S = new_state()
        ctx = _WCtx(self)
        for h in self.log.order:
            if self.status[h]:
                o = self.log.ops[h]
                if o.kind == "SetPolicy" and o.arg("send") == "all" and ctx.admins_only_beats(o):
                    o = mk(o.author, o.device, o.kind, o.preds, nonce=o.nonce,
                           **{k: v for k, v in o.args if k != "send"})
                    D.apply(o, S, self.cfg, ctx)
                    continue
                if o.kind == "Cut":
                    continue
                D.apply(o, S, self.cfg, ctx)
        return S


class _WCtx(D._Ctx):
    def admins_only_beats(self, o):
        L = self.log
        return any(L.ops[q].kind == "SetPolicy" and L.ops[q].arg("send") == "admins_only"
                   and self.d.status.get(q) and L.concurrent(q, o.h) for q in L.order)


def outcome(ops, cfg=WTEXT):
    w = Walk(Log(ops), cfg)
    S = w.run()
    return S, w
