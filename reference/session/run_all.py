"""Runs every script of docs/spec/m1-scripts/ and writes reference/transcripts/<name>.hpt.

Usage: python run_all.py [script names...]
"""

import os
import sys
import time

import harness

HERE = os.path.dirname(os.path.abspath(__file__))
SCRIPTS = os.path.normpath(os.path.join(HERE, "..", "..", "docs", "spec", "m1-scripts"))
OUT = os.path.normpath(os.path.join(HERE, "..", "transcripts"))


def main():
    os.makedirs(OUT, exist_ok=True)
    names = sys.argv[1:] or sorted(f[:-4] for f in os.listdir(SCRIPTS) if f.endswith(".hps"))
    for name in names:
        t0 = time.time()
        h = harness.Harness(os.path.join(SCRIPTS, name + ".hps"))
        out = h.run()
        with open(os.path.join(OUT, name + ".hpt"), "w", encoding="utf-8", newline="\n") as f:
            f.write("\n".join(out) + "\n")
        recv = [l.split()[4] for l in out if len(l.split()) > 4 and l.split()[2] == "RECV"]
        counts = {k: recv.count(k) for k in sorted(set(recv))}
        epochs = sorted({int(l.split()[3][9:]) for l in out if " KEY pq_epoch_" in l})
        print(f"{name:28s} {time.time() - t0:6.1f}s records={len(out) - 2:6d} recv={counts} "
              f"pq_epochs={epochs[-1] if epochs else 0} nosession={sum(1 for l in out if ' NOSESSION ' in l)}",
              flush=True)


if __name__ == "__main__":
    main()
