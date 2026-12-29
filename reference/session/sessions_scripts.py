"""Writes the cases of M1b §3.7 as §13 scripts, for the Rust side, with their transcripts' sums.

Usage: python sessions_scripts.py [--out <scripts dir>] [--tdir <transcripts dir>] [name ...]
Defaults: docs/spec/m1-scripts/s37 (committed; orch's README there names the four verbs) and
reference/transcripts/m1b-37 (git-ignored).

Each case is a run of sessions_sim.py; its script is what the run fed the harness, line by line.
The transcript is then made from the script file alone, by a fresh Harness (with ORDER and FINAL
records, which the run leaves out). Writes <name>.hps into the scripts dir, and <name>.hpt and
transcripts.sha256 (sha256sum format) into the transcripts dir. The sums stay out of the scripts
dir: the Rust side makes its own first, and orch compares (2026-12-23). Transcripts are for
comparing, not for committing (§13.6, D5).

Four cases use verbs §13.2 doesn't have (QUESTIONS.md Q-SES-F-9): `forget`, `clock` (v2_2_*) and
`prekey`, `prekey_delete` (newer_prekey). The other cases use §13.2's verbs only.
"""

import hashlib
import os
import sys

import harness
import sessions
from sessions_sim import DAY, HOUR, MIN, Sim


def start(name, seed, delay=(1000, 30000)):
    s = Sim(name, seed)
    for k in s.links:
        s.links[k].delay = delay
    s.setup("A1", "B1")
    s.wait(10 * MIN)
    s.send("B1", "A")
    s.wait(10 * MIN)
    s.send("A1", "B")
    s.wait(10 * MIN)
    return s


def clean(s, n=3):
    for k in s.links:
        s.links[k].loss, s.links[k].up, s.links[k].delay = 0.0, True, (1000, 2000)
    for _ in range(n):
        s.wait(MIN)
        s.send("A1", "B")
        s.wait(MIN)
        s.send("B1", "A")
    s.flush()


def in_use(s, dev):
    D = s.h.devices[dev]
    P = [d for d in s.h.devices.values() if d is not D][0]
    return s.h.active_session(D, (P.account, P.device_id))


def until_due(s, frm, to, gap=1_000):
    while not sessions.due(in_use(s, frm)):
        s.wait(gap)
        s.send(frm, to)


# --- the cases -------------------------------------------------------------------------------

def q_ses_1():
    s = Sim("q_ses_1", 450)
    s.setup("A1", "B1")
    s.flush()
    s.links[("A1", "B1")].up = False
    for _ in range(1999):
        s.send("A1", "B")
    s.links[("A1", "B1")].up = True
    s.send("B1", "A")
    s.flush()
    s.links[("A1", "B1")].up = False
    s.send("A1", "B")
    s.send("A1", "B")
    s.links[("A1", "B1")].up = True
    for _ in range(50):
        s.send("A1", "B")
    s.wait(11 * MIN)
    s.send("A1", "B")
    s.flush()
    return [s]


def q_ses_2():
    s = start("q_ses_2", 451)
    until_due(s, "A1", "B", gap=5_000)
    s.flush()
    s.links[("A1", "B1")].up = False
    for _ in range(3):
        s.wait(5_000)
        s.send("A1", "B")
    s.links[("A1", "B1")].up = True
    for _ in range(5):
        s.wait(5_000)
        s.send("A1", "B")
    s.wait(MIN)
    s.flush()
    s.send("B1", "A")
    s.flush()
    for _ in range(5):
        s.wait(5_000)
        s.send("A1", "B")
    s.flush()
    s.days(4)
    clean(s)
    return [s]


def q_ses_3():
    s = start("q_ses_3", 452)
    for k in s.links:
        s.links[k].delay = (2 * HOUR, 2 * HOUR)
    for _ in range(2050):
        s.wait(5_000)
        s.send("A1", "B")
        s.send("B1", "A")
    for k in s.links:
        s.links[k].delay = (30_000, 30_000)
    for _ in range(100):
        s.wait(60_000)
        s.send("A1", "B")
        s.send("B1", "A")
    s.flush()
    return [s]


def q_ses_4():
    s = Sim("q_ses_4", 453)
    for k in s.links:
        s.links[k].delay = (100, 200)
    s.setup("A1", "B1")
    s.wait(MIN)
    s.send("B1", "A")
    s.wait(MIN)
    until_due(s, "A1", "B", gap=300)
    s.flush()
    s.links[("A1", "B1")].up = False
    s.send("A1", "B")
    s.links[("A1", "B1")].up = True
    for _ in range(1500):
        s.wait(300)
        s.send("A1", "B")
    s.wait(10 * MIN)
    s.send("A1", "B")
    s.flush()
    return [s]


def v2_1():
    s = start("v2_1", 470)
    s.flush()
    for k in s.links:
        s.links[k].delay = (2 * HOUR, 2 * HOUR)
    until_due(s, "B1", "A")
    until_due(s, "A1", "B")
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.flush()
    s.links[("B1", "A1")].up = False
    s.send("B1", "A")
    s.links[("B1", "A1")].up = True
    for _ in range(20):
        s.wait(1_000)
        s.send("B1", "A")
    s.wait(5_000)
    s.links[("B1", "A1")].delay = (2 * HOUR, 2 * HOUR)
    s.send("A1", "B")
    s.links[("B1", "A1")].delay = (1000, 2000)
    s.flush()
    clean(s)
    s.days(4)
    clean(s)
    return [s]


def v2_2():
    out = []
    for name, before, after in (("v2_2_clock_right", 0, 0), ("v2_2_was_a_year_ahead", 365 * DAY, 0),
                                ("v2_2_set_back_30_days", 0, -30 * DAY)):
        s = Sim(name, 460)
        for k in s.links:
            s.links[k].delay = (1000, 2000)
        s.clock("B1", before)
        s.setup("B1", "A1")
        s.wait(MIN)
        s.flush()
        clean(s, 5)
        s.wait(HOUR)
        s.forget("B1")
        s.clock("B1", after)
        s.setup("B1", "A1")
        s.wait(MIN)
        s.flush()
        for _ in range(30):
            s.wait(30_000)
            s.send("A1", "B")
            s.wait(30_000)
            s.send("B1", "A")
        s.flush()
        out.append(s)
    return out


def late_first_setup():
    out = []
    for ticks in (False, True):
        s = Sim("late_first_setup" + ("_ticks" if ticks else ""), 630)
        for k in s.links:
            s.links[k].delay = (1000, 2000)
        s.links[("A1", "B1")].delay = (2 * HOUR, 2 * HOUR)
        s.setup("A1", "B1")
        for _ in range(3):
            s.wait(1_000)
            s.send("A1", "B")
        s.links[("A1", "B1")].delay = (1000, 2000)
        s.wait(5_000)
        s.setup("B1", "A1")
        s.advance(s.t + 31 * MIN)
        for _ in range(5):
            s.wait(MIN)
            s.send("A1", "B")
            s.wait(MIN)
            s.send("B1", "A")
        s.advance(s.t + 2 * HOUR)
        for _ in range(5):
            for _ in range(20):
                s.wait(71 * MIN)
                s.send("A1", "B")
                s.wait(MIN)
                s.send("B1", "A")
            if ticks:
                s.tick()
        s.flush()
        out.append(s)
    return out


def only_reads():
    s = start("only_reads", 435)
    s.flush()
    for _ in range(2050):
        s.wait(10_000)
        s.send("A1", "B")
    s.flush()
    clean(s)
    return [s]


def newer_prekey():
    s = Sim("newer_prekey", 438)
    for k in s.links:
        s.links[k].delay = (1000, 2000)
    s.links[("A1", "B1")].up = False
    s.setup("A1", "B1")
    s.send("A1", "B")
    s.prekey("B1", 8, 0x38)
    s.prekey_delete("B1", 7)
    s.links[("A1", "B1")].up = True
    s.send("A1", "B")
    s.flush()
    s.send("B1", "A")
    s.flush()
    clean(s)
    return [s]


def both_renew_at_once():
    out = []
    for d, label in ((1000, "1s"), (30 * MIN, "30min"), (2 * HOUR, "2h")):
        s = start(f"both_renew_{label}", 447, delay=(1000, 2000))
        s.flush()
        for k in s.links:
            s.links[k].delay = (d, d)
        for _ in range(2050):
            s.wait(5_000)
            s.send("A1", "B")
            s.send("B1", "A")
        s.flush()
        clean(s)
        out.append(s)
    return out


def exact_limit():
    s = Sim("exact_limit", 437)
    for k in s.links:
        s.links[k].delay = (1, 1)
    s.setup("A1", "B1")
    s.flush()
    s.links[("A1", "B1")].up = False
    for _ in range(999):
        s.send("A1", "B")
    s.links[("A1", "B1")].up = True
    s.send("B1", "A")
    s.flush()
    s.links[("A1", "B1")].up = False
    x = s.h.devices["A1"].sessions[0]
    while x.st.ec["PN"] + x.st.ec["Ns"] < sessions.MAX_SKIPPED_KEYS - 1:
        s.send("A1", "B")
    s.links[("A1", "B1")].up = True
    s.send("A1", "B")          # 1 998 missing at B: opens
    s.send("A1", "B")          # in a new session
    s.flush()
    return [s]


CASES = [q_ses_1, q_ses_2, q_ses_3, q_ses_4, v2_1, v2_2, late_first_setup, only_reads, newer_prekey,
         both_renew_at_once, exact_limit]


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    out = os.path.normpath(os.path.join(here, "..", "..", "docs", "spec", "m1-scripts", "s37"))
    tdir = os.path.normpath(os.path.join(here, "..", "transcripts", "m1b-37"))
    args, want = sys.argv[1:], set()
    while args:
        a = args.pop(0)
        if a == "--out":
            out = args.pop(0)
        elif a == "--tdir":
            tdir = args.pop(0)
        else:
            want.add(a)
    os.makedirs(out, exist_ok=True)
    os.makedirs(tdir, exist_ok=True)
    sums = {}
    sp = os.path.join(tdir, "transcripts.sha256")
    if os.path.exists(sp):
        for line in open(sp, encoding="utf-8"):
            if line.strip():
                h, n = line.split()
                sums[n] = h
    for case in CASES:
        if want and case.__name__ not in want:
            continue
        for s in case():
            script = s.script()
            path = os.path.join(out, s.name + ".hps")
            with open(path, "w", encoding="utf-8", newline="\n") as f:
                f.write(script)
            t = "\n".join(harness.Harness(path).run()) + "\n"
            with open(os.path.join(tdir, s.name + ".hpt"), "w", encoding="utf-8", newline="\n") as f:
                f.write(t)
            rows, lost = s.report()
            sums[s.name + ".hpt"] = hashlib.sha256(t.encode()).hexdigest()
            print(f"{s.name}: {len(s.lines)} lines, lost {len(lost)}, {rows}", flush=True)
    with open(sp, "w", encoding="utf-8", newline="\n") as f:
        for n in sorted(sums):
            f.write(f"{sums[n]}  {n}\n")


if __name__ == "__main__":
    main()
