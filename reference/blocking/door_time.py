"""The door's time (orch, 2026-12-30), with my own door (door.py), from docs/ of a65adaa8 alone:
docs/spec/M5c-blocking.md 3.4 and 3.6, docs/spec/M5c-layouts.md section 4.

V has 2 or 3 devices. Each has a clock (right, ahead, behind, or jumping and coming back) and the
one Lamport counter of M5a (an op id is (counter, device); a device's counter is above every op it
has seen). Every op goes to every other device after a delay of its own, so they come in any
order. Tom comes by the public copy P whenever some device's door lets him in (the device writes
`Came` by its own clock); V blocks him again with "keeps coming back" on some device, which needs
to have heard of him. Besides: V opens the door now and then, lets the members of group G write
again, blocks a seller who came by a given key (no word), and blocks somebody whom friend F sent
and somebody who came by G (with the word). The pest never sets V's clock.

Every history is run twice, with the clocks as drawn and with all clocks right, the same delays,
the same moves of V's. At samples, before the two first differ in whom they let in, each device's
answer for P, F and G is compared in real time. "Sooner" is how much earlier something is open
with the wrong clocks. Some of it no rule can help: a device whose own clock is ahead by d looks
at the door d later, and a block by a device that is behind by d is dated d earlier. `excess` is
what is beyond that.

The readings of "now" and the times (each a Rule):
- OLD: a65adaa8 without HeardAhead: now is the clock or the latest time of kinds 5, 23, 27.
- OLD_HA: a65adaa8 as it stands: HeardAhead by confirmed devices, the time that counts, and a
  Came below a Block never later than it. "Confirmed" is modelled: the user has old friends
  (a parameter), and the device's clock has been within 10 minutes for the last 12 hours.
- R1: orch's rule 1 alone: now is the device's clock; a time of kind 5, 23, 27 later than it
  counts as now.
- R12: rules 1 and 2: an Open now (and a Let members) ends no word with a higher op id: its time
  is that of the earliest word with a higher id, if sooner. Ties go against the one who comes back.
- R12CB: R12 and the Came-below-Block rule of a65adaa8.
- RID: rule 1, and an Open now ends exactly the words whose op id is below its own.

    python door_time.py cases
    python door_time.py run <rule> <histories> [seed]
"""
from __future__ import annotations

import heapq
import random
import sys
import time
from dataclasses import dataclass, field, replace

import door as D

MIN = 60_000
HOUR = D.HOUR
DAY = D.DAY
SKEW = 10 * MIN                     # PREKEY_FUTURE_SKEW
CONFIRM_FOR = 12 * HOUR             # modelled: two old friends' mail within this time
P, F, G, K = ("public", "P"), ("intro", "F"), ("group", "G"), ("given", "K")
KEYS = (P, F, G)
TIMED = {"came", "block", "word", "open_now", "let_members"}     # kinds 23, 5 (with its word), 27


@dataclass(frozen=True)
class Rule:
    name: str
    now: str = "own"           # "own" | "max" (the clock or the latest time of kinds 5, 23, 27)
    ha: bool = False
    clamp: bool = True         # rule 1: a later time counts as now
    rule2: bool = False
    cb: bool = False           # a Came below a Block is never later than it
    open_by: str = "time"      # "time" | "id"
    came_after: str = "time"   # "time" | "counter" (door.py's reading)
    vc: bool = False           # knowledge vectors: each op says what its maker had seen
    concurrent: str = "order"  # door.py's reading, with vc


RULES = {r.name: r for r in (
    Rule("OLD", now="max", clamp=False),
    Rule("OLD_HA", now="max", clamp=False, ha=True, cb=True),
    Rule("R1"),
    Rule("R12", rule2=True),
    Rule("R12CB", rule2=True, cb=True),
    Rule("RID", open_by="id"),
    Rule("R12C", rule2=True, came_after="counter"),
    Rule("OLD_HA_C", now="max", clamp=False, ha=True, cb=True, came_after="counter"),
    Rule("RVC", vc=True),
    Rule("RIDC", open_by="id", came_after="counter_any"),
    Rule("RVC2", vc=True, concurrent="both"),
)}

CFG = D.TEXT
CFG_ID = replace(D.TEXT, open_tie="id")


# --- clocks ------------------------------------------------------------------------------------
def off_at(clock, tau):
    """clock: [(from_tau, offset)], the first from 0."""
    o = 0
    for t0, off in clock:
        if t0 <= tau:
            o = off
        else:
            break
    return o


def confirmed(clock, tau, old_friends):
    if not old_friends:
        return False
    lo = tau - CONFIRM_FOR
    for i, (t0, off) in enumerate(clock):
        t1 = clock[i + 1][0] if i + 1 < len(clock) else float("inf")
        if t1 > lo and t0 <= tau and abs(off) > SKEW:
            return False
    return True


# --- one history --------------------------------------------------------------------------------
@dataclass
class Scenario:
    seed: int
    n: int
    clocks: list                     # per device
    old_friends: bool
    span: int
    step: int                        # Tom tries every step
    tom_max: int
    first_dev: int
    reacts: list                     # per comeback: (delay, device)
    opens: list                      # (tau, device)
    lets: list                       # (tau, device)
    seller: tuple | None             # (tau_came, dev, tau_block, dev)
    friend: tuple | None             # somebody whom F sent: (tau_came, dev, tau_block, dev)
    member: tuple | None             # somebody who came by G
    delays: dict = field(default_factory=dict)


DELAYS = ((1000, 30), (MIN, 20), (HOUR, 20), (DAY, 15), (7 * DAY, 10), (40 * DAY, 5))


FAST = False                         # every op reaches every device within a second


def delay(sc, label, k):
    r = random.Random(f"{sc.seed}|{label}|{k}")
    if FAST:
        return 1 + r.randrange(1000)
    x = r.randrange(100)
    for d, w in DELAYS:
        if x < w:
            return max(1, int(d * (0.5 + r.random())))
        x -= w
    return 1


class World:
    def __init__(self, sc, clocks, rule, sample_at=(), law_at=()):
        self.sc, self.clocks, self.rule = sc, clocks, rule
        n = sc.n
        self.known = [dict() for _ in range(n)]
        self.counter = [0] * n
        self.seen = [[0] * n for _ in range(n)]    # per device: the highest counter seen of each
        self.vcs = {}                             # op id -> what its maker had seen
        self.ev = []                              # (tau, order, what)
        self.order = 0
        self.tom_in = []                          # (tau, device) of each comeback
        self.samples = {}                         # (tau, j) -> {key: real-time answer}
        self.law = []                             # violations of "one more block opens nothing"
        self.effect = {}                          # (label, j) -> [had effect at some sample, with time]
        self.sample_at, self.law_at = sample_at, law_at
        self.labels = {}                          # op id -> label
        self.snaps = {}                           # (tau, j) -> the device's store then

    def clock(self, j, tau):
        return tau + off_at(self.clocks[j], tau)

    def push(self, tau, what):
        self.order += 1
        heapq.heappush(self.ev, (tau, self.order, what))

    def make(self, j, tau, label, ops):
        """ops: [(kind, *args)] made at once (a block and its word); one counter."""
        c = self.counter[j] + 1
        self.counter[j] = c
        self.seen[j][j] = c
        vc = tuple(self.seen[j])
        out = []
        for i, (kind, *args) in enumerate(ops):
            t = self.clock(j, tau)
            if kind in ("block", "word"):
                acc = args[0]
                cs = [o[0] for o in self.known[j].values() if o[2] == "came" and o[3] == acc]
                t = max([t] + cs)                 # blocked_ms: never before what it blocks
            o = (t, (c, j, i), kind, *args)
            self.known[j][o[1]] = o
            self.labels[o[1]] = label
            self.vcs[o[1]] = vc
            out.append(o)
        for k in range(self.sc.n):
            if k != j:
                self.push(tau + delay(self.sc, label, k), ("deliver", k, out, label))
        return out

    def receive(self, k, tau, ops, label):
        for o in ops:
            self.known[k][o[1]] = o
            self.counter[k] = max(self.counter[k], o[1][0])
            self.seen[k][o[1][1]] = max(self.seen[k][o[1][1]], o[1][0])
        if not self.rule.ha:
            return
        head = ops[0]
        if head[2] in ("came", "block", "open_now", "let_members") \
                and head[0] > self.clock(k, tau) + SKEW and confirmed(self.clocks[k], tau, self.sc.old_friends):
            self.make(k, tau, ("ha", label, k), [("heard", head[1], self.clock(k, tau))])

    # the door, as device j sees it
    def view(self, j, tau, drop=(), known=None):
        now = self.clock(j, tau)
        R = self.rule
        ops = [o for o in (known or self.known[j]).values() if self.labels[o[1]] not in drop]
        T = {o[1]: o[0] for o in ops}
        if R.ha:
            heard = {}
            for o in ops:
                if o[2] == "heard":
                    tid = o[3]
                    heard[tid[:2]] = min(heard.get(tid[:2], o[4]), o[4])
            for o in ops:
                if o[2] in TIMED and o[1][:2] in heard:
                    T[o[1]] = min(T[o[1]], heard[o[1][:2]])
        if R.cb:
            blocks = [o for o in ops if o[2] == "block"]
            for o in ops:
                if o[2] == "came":
                    for b in blocks:
                        if b[3] == o[3] and b[1] > o[1]:
                            T[o[1]] = min(T[o[1]], T[b[1]])
        if R.now == "max":
            now = max([now] + [T[o[1]] for o in ops if o[2] in TIMED])
        if R.clamp:
            for o in ops:
                if o[2] in TIMED:
                    T[o[1]] = min(T[o[1]], now)
        if R.rule2:
            words = [o for o in ops if o[2] == "word"]
            for o in ops:
                if o[2] in ("open_now", "let_members"):
                    hi = [T[w[1]] for w in words if w[1] > o[1]]
                    if hi:
                        T[o[1]] = min([T[o[1]]] + hi)
        out = [(T[o[1]],) + o[1:] for o in ops if o[2] != "heard"]
        return out, now

    def answer(self, j, tau, drop=(), known=None):
        ops, now = self.view(j, tau, drop, known)
        cfg = replace(CFG_ID if self.rule.open_by == "id" else CFG, came_after=self.rule.came_after,
                      concurrent=self.rule.concurrent)
        a = D.answer(ops, now, cfg, self.knew if self.rule.vc else None)
        off = self.clock(j, tau) - tau            # the device's clock against real time
        res = {}
        for k in KEYS:
            x = a.get(k, ("in",))
            if x[0] in ("wait", "plain") and x[1] is not None:
                x = (x[0], x[1] - off)
            res[k] = x
        return res

    def real_end(self, j, tau, key):
        """When the door for key really opens on device j, if nothing more comes in after tau:
        the answer's own end can slide (a time from the future counts as now)."""
        known = self.snaps[(tau, j)]
        t = tau
        for step in range(300):
            x = self.answer(j, t, known=known)[key]
            if x[0] not in ("wait", "plain") or x[1] is None:
                return t if x[0] == "in" else float("inf")
            u = max(x[1], t + 1)
            if step >= 20:                            # a time from the future: jump towards it
                nows = self.clock(j, t)
                fut = [o[0] for o in known.values() if o[2] in TIMED and o[0] > nows]
                if fut:
                    target = min(fut) - (self.clock(j, t) - t)
                    if target > u:
                        probes = [t + (target - t) * i // 16 for i in range(1, 16)]
                        hole = next((p for p in probes
                                     if self.answer(j, p, known=known)[key][0] not in ("wait", "plain")), None)
                        if hole is not None:
                            return hole
                        u = target
            t = u
        return t

    def knew(self, a, b):
        return a == b or self.vcs[a][b[1]] >= b[0]

    def run(self):
        sc = self.sc
        self.push(HOUR, ("tom", sc.first_dev, 0))
        for i, (tau, d) in enumerate(sc.opens):
            self.push(tau, ("open", d, i))
        for i, (tau, d) in enumerate(sc.lets):
            self.push(tau, ("let", d, i))
        for name, it in (("seller", sc.seller), ("friend", sc.friend), ("member", sc.member)):
            if it:
                self.push(it[0], ("came_other", name, it[1]))
                self.push(it[2], ("block_other", name, it[3]))
        for tau in self.sample_at:
            self.push(tau, ("sample",))
        for tau in self.law_at:
            self.push(tau, ("law",))
        waiting_from = None                       # Tom tries again from this time
        tom_n = 0
        while self.ev:
            tau, _, what = heapq.heappop(self.ev)
            if tau > sc.span:
                break
            kind = what[0]
            if kind == "deliver":
                self.receive(what[1], tau, what[2], what[3])
            elif kind == "tom":                   # Tom's first coming, unconditional
                self.tom_came(what[1], tau, 0)
                tom_n = 1
            elif kind == "try":
                if tom_n >= sc.tom_max:
                    continue
                for j in range(sc.n):
                    if self.answer(j, tau)[P] == ("in",):
                        self.tom_came(j, tau, tom_n)
                        tom_n += 1
                        break
                else:
                    self.push(tau + sc.step, ("try",))
            elif kind == "react":
                n_, d = what[1], what[2]
                self.make(d, tau, ("react", n_), [("block", f"tom{n_}", "tom"), ("word", f"tom{n_}")])
                self.push(tau + sc.step, ("try",))
            elif kind == "open":
                self.make(what[1], tau, ("open", what[2]), [("open_now",)])
            elif kind == "let":
                self.make(what[1], tau, ("let", what[2]), [("let_members", "G")])
            elif kind == "came_other":
                name, d = what[1], what[2]
                key = {"seller": K, "friend": F, "member": G}[name]
                self.make(d, tau, ("came", name), [("came", name, key)])
            elif kind == "block_other":
                name, d = what[1], what[2]
                if not any(o[2] == "came" and o[3] == name for o in self.known[d].values()):
                    self.push(tau + HOUR, what)   # V has to know the account first
                    continue
                ops = [("block", name, name)] + ([] if name == "seller" else [("word", name)])
                self.make(d, tau, ("block", name), ops)
            elif kind == "sample":
                for j in range(sc.n):
                    self.samples[(tau, j)] = self.answer(j, tau)
                    self.snaps[(tau, j)] = dict(self.known[j])
            elif kind == "law":
                self.check_law(tau)
        return self

    def tom_came(self, j, tau, n_):
        acc = f"tom{n_}"
        (o,) = self.make(j, tau, ("tom", n_), [("came", acc, P)])
        self.tom_in.append((tau, j))
        r, d = self.sc.reacts[n_ % len(self.sc.reacts)]
        t_r = tau + r if d == j else max(tau + r, tau + delay(self.sc, ("tom", n_), d) + 1)
        self.push(t_r, ("react", n_, d))

    def check_law(self, tau):
        """One more block (with its word, if it has one) opens nothing, on any device."""
        for j in range(self.sc.n):
            base = self.answer(j, tau)
            lbls = {self.labels[o[1]] for o in self.known[j].values() if o[2] == "block"}
            for lb in lbls:
                less = self.answer(j, tau, drop={lb})
                for k in KEYS:
                    if not D.closed_at_least(base[k], less[k]):
                        self.law.append((tau, j, lb, k, base[k], less[k]))
                    if base[k] != less[k]:
                        self.effect.setdefault((lb, j), set()).add(k)


def draw(seed):
    r = random.Random(seed)
    n = r.choice((2, 2, 3))
    span = 240 * DAY
    offs = (11 * MIN, 2 * HOUR, DAY, 14 * DAY, 4 * 365 * DAY)
    clocks = []
    for j in range(n):
        x = r.random()
        if x < 0.35:
            clocks.append([(0, 0)])
        elif x < 0.6:
            clocks.append([(0, r.choice((1, -1)) * r.choice(offs))])
        else:                                       # right, wrong for a while, right again
            a = r.randrange(span)
            b = a + r.choice((HOUR, DAY, 7 * DAY, 30 * DAY))
            c = [(0, 0), (a, r.choice((1, -1)) * r.choice(offs)), (b, 0)]
            if r.random() < 0.3:
                c.append((b + r.randrange(10 * DAY), r.choice((1, -1)) * r.choice(offs)))
                c.append((c[-1][0] + r.choice((HOUR, DAY, 7 * DAY)), 0))
            clocks.append(c)
    if all(c == [(0, 0)] for c in clocks):
        clocks[r.randrange(n)] = [(0, r.choice((1, -1)) * r.choice(offs))]

    def dev():
        return r.randrange(n)

    def other():
        t0 = r.randrange(span // 2)
        return (t0, dev(), t0 + r.choice((MIN, HOUR, DAY, 5 * DAY)), dev())
    return Scenario(
        seed=seed, n=n, clocks=clocks, old_friends=r.random() < 0.7, span=span,
        step=r.choice((6 * HOUR, 12 * HOUR, DAY)), tom_max=r.choice((3, 6, 9)), first_dev=dev(),
        reacts=[(r.choice((10 * MIN, 2 * HOUR, DAY, 2 * DAY)), dev()) for _ in range(4)],
        opens=sorted((r.randrange(span), dev()) for _ in range(r.choice((0, 0, 1, 2)))),
        lets=sorted((r.randrange(span), dev()) for _ in range(r.choice((0, 1)))),
        seller=other() if r.random() < 0.6 else None,
        friend=other() if r.random() < 0.6 else None,
        member=other() if r.random() < 0.5 else None,
    )


def compare(sc, rule, sample_every=DAY, law_every=4 * DAY, law=True):
    """Both worlds, and what the wrong clocks open sooner."""
    acts = [HOUR] + [t for t, _ in sc.opens] + [t for t, _ in sc.lets]
    for it in (sc.seller, sc.friend, sc.member):
        if it:
            acts += [it[0], it[2]]
    samples = sorted(set(list(range(0, sc.span, sample_every)) + [a + 1 for a in acts]))
    laws = list(range(law_every // 2, sc.span, law_every)) if law else []
    right = World(sc, [[(0, 0)]] * sc.n, rule, samples).run()
    wrong = World(sc, sc.clocks, rule, samples, laws).run()
    # the first moment at which the two differ in whom they let in
    split = sc.span
    for a, b in zip(right.tom_in + [(sc.span, None)] * 20, wrong.tom_in + [(sc.span, None)] * 20):
        if a != b:
            split = min(a[0], b[0])
            break
    behind = max([0] + [-o for c in sc.clocks for _, o in c])
    found, later = [], []
    for (tau, j), aw in wrong.samples.items():
        if tau >= split:
            continue
        ar = right.samples[(tau, j)]
        for k in KEYS:
            if D.closed_at_least(aw[k], ar[k]):
                if aw[k] != ar[k] and aw[k][0] in ("wait", "plain"):
                    later.append((wrong.real_end(j, tau, k) - right.real_end(j, tau, k), tau, j, k))
                elif aw[k] != ar[k]:
                    later.append((float("inf"), tau, j, k))
                continue
            ahead = max(0, off_at(sc.clocks[j], tau))
            if ar[k][0] in ("wait", "plain"):
                end_w = wrong.real_end(j, tau, k)
                end_r = right.real_end(j, tau, k)
                sooner = end_r - end_w
                if sooner <= 0:
                    continue
            else:
                sooner = float("inf")             # a group, or a given key
            found.append((sooner - ahead - behind, sooner, tau, j, k, ar[k], aw[k]))
    tom = None
    if split < sc.span:
        a = next((x for x in right.tom_in if x[0] >= split), None)
        b = next((x for x in wrong.tom_in if x[0] >= split), None)
        if b is not None and (a is None or b[0] < a[0]):
            tom = ((a[0] if a else sc.span) - b[0], b)
    compare.later = later
    return right, wrong, found, tom, behind


def run(rule_name, count, seed0=1):
    rule = RULES[rule_name]
    t0 = time.time()
    stats = dict(hist=0, beyond=0, beyond_keys={}, tom_beyond=0, law=0, law_hist=0, opened_inf=0)
    worst = []
    for s in range(seed0, seed0 + count):
        sc = draw(s)
        right, wrong, found, tom, behind = compare(sc, rule)
        stats["hist"] += 1
        bad = [f for f in found if f[0] > 1000]
        if bad:
            stats["beyond"] += 1
            for f in bad:
                stats["beyond_keys"][f[4][0]] = stats["beyond_keys"].get(f[4][0], 0) + 1
            worst.append((max(f[0] for f in bad), s, max(bad)))
        if tom:
            ahead = max([0] + [o for c in sc.clocks for _, o in c])
            if tom[0] > ahead + behind + sc.step + 1000:
                stats["tom_beyond"] += 1
        ahead = max([0] + [o for c in sc.clocks for _, o in c])
        for x in compare.later:
            k = x[3][0]
            beyond = x[0] - ahead - behind        # longer than the clocks' errors together
            if beyond > 1000:
                stats.setdefault("later_beyond_ahead", {}).setdefault(k, 0)
                stats["later_beyond_ahead"][k] += 1
                stats.setdefault("later_max", {})
                stats["later_max"][k] = max(stats["later_max"].get(k, 0), beyond)
        stats.setdefault("later_hist", 0)
        stats["later_hist"] += bool(compare.later)
        if wrong.law:
            stats["law_hist"] += 1
            stats["law"] += len(wrong.law)
    worst.sort(reverse=True)
    if "later_max" in stats:
        stats["later_max"] = {k: fmt_ms(v) for k, v in stats["later_max"].items()}
    print(f"{rule_name}: {stats} in {time.time() - t0:.0f} s")
    for w in worst[:8]:
        print("  seed", w[1], "excess", fmt_ms(w[0]), "sample", w[2][2:])
    return stats, worst


def fmt_ms(x):
    if x == float("inf"):
        return "inf"
    return f"{x / DAY:.2f} d" if abs(x) >= DAY else f"{x / HOUR:.2f} h"


def cost(rule_a, rule_b, count, seed0=1):
    """With all clocks right: where is rule_b more closed than rule_a, and by how much (real
    time); and how often Tom comes under each."""
    A, B = RULES[rule_a], RULES[rule_b]
    more, less, hist_more, tom_a, tom_b, worst = 0, 0, 0, 0, 0, []
    for s in range(seed0, seed0 + count):
        sc = draw(s)
        acts = [HOUR] + [t for t, _ in sc.opens] + [t for t, _ in sc.lets]
        samples = sorted(set(list(range(0, sc.span, DAY)) + [a + 1 for a in acts]))
        right = [[(0, 0)]] * sc.n
        wa = World(sc, right, A, samples).run()
        wb = World(sc, right, B, samples).run()
        tom_a += len(wa.tom_in)
        tom_b += len(wb.tom_in)
        split = sc.span
        for x, y in zip(wa.tom_in + [(sc.span, None)] * 20, wb.tom_in + [(sc.span, None)] * 20):
            if x != y:
                split = min(x[0], y[0])
                break
        h = False
        for key, xa in wa.samples.items():
            if key[0] >= split:
                continue
            xb = wb.samples[key]
            for k in KEYS:
                if xa[k] == xb[k]:
                    continue
                if D.closed_at_least(xb[k], xa[k]):
                    more += 1
                    h = True
                    if xa[k][0] == xb[k][0] and xa[k][0] in ("wait", "plain"):
                        worst.append((xb[k][1] - xa[k][1], s, key, k))
                    else:
                        worst.append((float("inf"), s, key, k, xa[k], xb[k]))
                else:
                    less += 1
        hist_more += h
    worst.sort(reverse=True)
    print(f"{rule_b} against {rule_a}, clocks right, {count} histories: more closed at {more} samples "
          f"in {hist_more} histories, less closed at {less}; Tom comes {tom_a} and {tom_b} times")
    for w in worst[:6]:
        print("  ", fmt_ms(w[0]), w[1:])



# --- hand cases ----------------------------------------------------------------------------------
class Hand:
    """A device's store, written by hand: ops with (counter, device) ids and what each maker had
    seen; the door at that device's clock."""

    def __init__(self, n=2):
        self.ops, self.vcs, self.seen, self.n = [], {}, [[0] * n for _ in range(n)], n

    def add(self, dev, t, ops, counter=None, saw=None):
        """saw: the devices whose ops so far this maker has seen (default: its own only)."""
        for d in (saw or []):
            for k in range(self.n):
                self.seen[dev][k] = max(self.seen[dev][k], self.seen[d][k])
        c = counter or max(self.seen[dev]) + 1
        self.seen[dev][dev] = c
        for i, (kind, *args) in enumerate(ops):
            oid = (c, dev, i)
            self.ops.append((t, oid, kind, *args))
            self.vcs[oid] = tuple(self.seen[dev])
        return c

    def door(self, rule, now, heard=()):
        w = World(Scenario(0, self.n, [], True, 0, 0, 0, 0, [], [], [], None, None, None),
                  [[(0, 0)]] * self.n, RULES[rule])
        w.known[0] = {o[1]: o for o in self.ops}
        for tid, hms in heard:                      # HeardAhead, by hand
            o = (hms, (999, 0, len(w.known[0])), "heard", tid, hms)
            w.known[0][o[1]] = o
        w.labels = {o[1]: o[1] for o in w.known[0].values()}
        w.vcs = dict(self.vcs)
        w.clock = lambda j, tau: tau
        a = w.answer(0, now)
        for k in (P, F):                            # the real end: a time from the future slides
            if a[k][0] in ("wait", "plain"):
                w.snaps[(now, 0)] = w.known[0]
                a[k] = (a[k][0], w.real_end(0, now, k))
        return a


def tom_chain(h):
    """Tom by the public copy on device 0, three times, blocked each time an hour later; somebody
    whom friend F sent, blocked with the word on day 2."""
    h.add(0, 0, [("came", "tom0", P)])
    h.add(0, HOUR, [("block", "tom0", "tom"), ("word", "tom0")])
    h.add(0, DAY, [("came", "tom1", P)])
    h.add(0, DAY + HOUR, [("block", "tom1", "tom"), ("word", "tom1")])
    h.add(0, 2 * DAY, [("came", "x", F)])
    h.add(0, 2 * DAY + HOUR, [("block", "x", "x"), ("word", "x")])
    h.add(0, 3 * DAY, [("came", "tom2", P)])
    h.add(0, 3 * DAY + HOUR, [("block", "tom2", "tom"), ("word", "tom2")])


Y4 = 4 * 365 * DAY


def show(label, ans):
    def f(x):
        if x[0] in ("wait", "plain"):
            return f"{x[0]} to day {x[1] / DAY:.2f}"
        return x[0]
    print(f"  {label:<44} P: {f(ans[P]):<20} F: {f(ans[F]):<20} G: {f(ans[G])}")


def cases():
    rules = ("OLD", "OLD_HA", "R12", "RID", "RVC2")
    print("a1. One more block: device 1 stands four years ahead and blocks a seller on day 4 (no "
          "word).\n    Device 0's door on day 5, before and after it hears that block:")
    for r in rules:
        h = Hand()
        tom_chain(h)
        show(f"{r}, before", h.door(r, 5 * DAY))
        h.add(1, 4 * DAY + Y4, [("came", "seller", K)])
        h.add(1, 4 * DAY + Y4 + HOUR, [("block", "seller", "seller")])
        show(f"{r}, after", h.door(r, 5 * DAY))
        if r == "OLD_HA":
            show("OLD_HA, after, device 0 confirmed (HeardAhead)",
                 h.door(r, 5 * DAY, heard=[(h.ops[-1][1], 4 * DAY + 2 * HOUR), (h.ops[-2][1], 4 * DAY + 2 * HOUR)]))
    print("\na2. 'Open now' from four years ahead on day 5 (device 1), heard by device 0; Tom comes "
          "again on day 6\n    by device 0 and is blocked an hour later. The door on day 6 + 2 h:")
    for r in rules:
        h = Hand()
        tom_chain(h)
        h.add(1, 5 * DAY + Y4, [("open_now",)], saw=[0])
        h.add(0, 6 * DAY, [("came", "tom3", P)], saw=[1])
        h.add(0, 6 * DAY + HOUR, [("block", "tom3", "tom"), ("word", "tom3")])
        show(r, h.door(r, 6 * DAY + 2 * HOUR))
    print("\na3. The same, but device 0 hasn't heard the Open yet, and device 1's counter is higher "
          "(it has\n    made 20 ops):")
    for r in rules:
        h = Hand()
        tom_chain(h)
        h.add(1, 5 * DAY + Y4, [("open_now",)], counter=20, saw=[0])
        h.add(0, 6 * DAY, [("came", "tom3", P)])
        h.add(0, 6 * DAY + HOUR, [("block", "tom3", "tom"), ("word", "tom3")])
        show(r, h.door(r, 6 * DAY + 2 * HOUR))
    print("\n   The same with right clocks (the Open on day 5):")
    for r in rules:
        h = Hand()
        tom_chain(h)
        h.add(1, 5 * DAY, [("open_now",)], counter=20, saw=[0])
        h.add(0, 6 * DAY, [("came", "tom3", P)])
        h.add(0, 6 * DAY + HOUR, [("block", "tom3", "tom"), ("word", "tom3")])
        show(r, h.door(r, 6 * DAY + 2 * HOUR))
    for ahead, name in ((DAY, "a day"), (Y4, "four years")):
        print(f"\nd1. Device 1 stands {name} ahead. Tom came by device 0 on day 0 and is blocked "
              f"on device 1\n    an hour later (2 h). Device 0's door at 3 h, and after V taps "
              f"'Open now' on device 0 at 4 h:")
        for r in rules:
            h = Hand()
            h.add(0, 0, [("came", "tom0", P)])
            h.add(1, HOUR + ahead, [("block", "tom0", "tom"), ("word", "tom0")], saw=[0])
            show(f"{r}, 3 h", h.door(r, 3 * HOUR))
            h.add(0, 4 * HOUR, [("open_now",)], saw=[1])
            show(f"{r}, Open now at 4 h, at 5 h", h.door(r, 5 * HOUR))
    print("\nd2. The same for a group: Max came by group G on day 0 and is blocked with the word "
          "on device 1\n    (a day ahead) an hour later; 'Let members write to me again' on "
          "device 0 at 4 h. At 5 h:")
    for r in rules:
        h = Hand()
        h.add(0, 0, [("came", "max", G)])
        h.add(1, HOUR + DAY, [("block", "max", "max"), ("word", "max")], saw=[0])
        h.add(0, 4 * HOUR, [("let_members", "G")], saw=[1])
        show(r, h.door(r, 5 * HOUR))


if __name__ == "__main__":
    if "fast" in sys.argv:
        sys.argv.remove("fast")
        FAST = True
    if sys.argv[1] == "run":
        run(sys.argv[2], int(sys.argv[3]), int(sys.argv[4]) if len(sys.argv) > 4 else 1)
    elif sys.argv[1] == "cases":
        cases()
    elif sys.argv[1] == "cost":
        cost(sys.argv[2], sys.argv[3], int(sys.argv[4]))

