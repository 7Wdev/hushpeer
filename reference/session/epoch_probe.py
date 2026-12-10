"""Diagnostic: for each delivered ratchet envelope, the sender's post-quantum epoch (r_e =
pq_epoch - 1, the chain that keyed it) and the receiver's receiving_epoch just before decryption.
Also lists the rekey epochs whose key was produced. Usage: python epoch_probe.py <script name>"""
import os
import sys

import braid
import harness
import ratchet

name = sys.argv[1]
rows = []
orig = ratchet.decrypt


def spy(st, kind, hk, H, env, rng, now):
    h = ratchet.parse_header(H)
    before = st.pq["receiving_epoch"]
    out = orig(st, kind, hk, H, env, rng, now)
    rows.append((h["pq_epoch"] - 1, before, st.role, h["pq_type"]))
    return out


ratchet.decrypt = spy
keys = []
orig_kdf = braid.kdf_ok_hqc


def spy_kdf(ss_m, ss_h, pk_h, ct_h, e):
    keys.append(e)
    return orig_kdf(ss_m, ss_h, pk_h, ct_h, e)


braid.kdf_ok_hqc = spy_kdf
h = harness.Harness(os.path.join("..", "..", "docs", "spec", "m1-scripts", name + ".hps"))
h.run()
late = [(r, b) for r, b, role, t in rows if b - r >= 2]
print(f"{name}: decryptions {len(rows)}; HQC rekey keys derived for epochs {sorted(set(keys))} "
      f"({len(keys)} derivations, both sides)")
print(f"  messages keyed by epoch r delivered when receiving_epoch >= r + 2: {len(late)}")
for r in sorted(set(x for x, _ in late)):
    print(f"    r_e = {r}: {sum(1 for x, _ in late if x == r)} message(s), receiving_epoch then "
          f"{sorted(set(b for x, b in late if x == r))}")
