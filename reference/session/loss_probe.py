"""Diagnostic: per Braid epoch and message type, how many ratchet envelopes of a script were never
delivered. Usage: python loss_probe.py <script name> [epoch ...]"""
import os
import sys

import braid
import harness
import ratchet

T = {0: "None", 1: "Hdr", 2: "Ek", 3: "EkCt1Ack", 4: "Ct1Ack", 5: "Ct1", 6: "Ct2"}
name, want = sys.argv[1], [int(x) for x in sys.argv[2:]]
sent = {}
orig = ratchet.encrypt


def spy(st, dm, n, rng, now, rec):
    e, t = st.braid["epoch"], braid.next_type(st.braid)
    env = orig(st, dm, n, rng, now, rec)
    sent[env] = (e, T[t])
    return env


ratchet.encrypt = spy
h = harness.Harness(os.path.join("..", "..", "docs", "spec", "m1-scripts", name + ".hps"))
h.run()
delivered = {int(l.split()[2]) for l in h.lines if len(l.split()) > 2 and l.split()[1] == "deliver"}
lost, dups = {}, 0
for ref, env in enumerate(h.refs):
    if env in sent and ref not in delivered:
        k = sent[env]
        lost[k] = lost.get(k, 0) + 1
for e in want:
    print(f"{name}: epoch {e} (rekey: {braid.is_rekey(e)}) lost by type:",
          {t: c for (ee, t), c in sorted(lost.items()) if ee == e})
print(f"{name}: undelivered ratchet envelopes in total: {sum(lost.values())}")
