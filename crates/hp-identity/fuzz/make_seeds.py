#!/usr/bin/env python3
"""Seeds the hp-identity fuzz corpora (M1a spec §13). Run from this directory:

    python3 -I make_seeds.py

normalize_name: the display-name cases of names.rs's tests (controls, bidi, zero-width, emoji with
joiners, full-width, a 70-byte name). accept_manifest: the hp-wire manifest vectors (their
signatures do not verify, so they exercise decode and signature rejection).
"""

import glob
import os

HERE = os.path.dirname(os.path.abspath(__file__))
WIRE = os.path.join(HERE, "..", "..", "hp-wire", "tests", "vectors")

NAMES = [
    "  Ａｌｉｃｅ​\t\n Smith  ",
    "a‮b⁦c‏",
    "\U0001F468‍\U0001F469‍\U0001F467",
    "\U0001F44D\U0001F3FD‍♂️",
    "Pay" + "Pa" + "I",
    "аnna",
    "é" * 35,
    "",
]


def put(target, name, data):
    d = os.path.join(HERE, "corpus", target)
    os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, name), "wb") as f:
        f.write(data)


def main():
    for i, n in enumerate(NAMES):
        put("normalize_name", f"seed-name-{i}", n.encode("utf-8"))
    put("normalize_name", "seed-invalid-utf8", b"\xff\xfeok\xc3")
    n = 0
    for p in sorted(glob.glob(os.path.join(WIRE, "manifest_*.hex"))):
        with open(p, encoding="utf-8") as f:
            put("accept_manifest", "seed-" + os.path.basename(p), bytes.fromhex("".join(f.read().split())))
        n += 1
    if n == 0:
        raise SystemExit("no manifest seeds")
    # backup_decode (M4 §6.6): version 1 ‖ n_blocked u16 ‖ ids ‖ aks_len u16 ‖ aks ‖ n_contacts u16 ‖ ids
    def backup(blocked, aks, contacts):
        v = bytes([1]) + len(blocked).to_bytes(2, "big") + b"".join(blocked)
        v += len(aks).to_bytes(2, "big") + aks + len(contacts).to_bytes(2, "big") + b"".join(contacts)
        return v
    put("backup_decode", "seed-empty", backup([], b"", []))
    put("backup_decode", "seed-small", backup([bytes([1]) * 32, bytes([2]) * 32], bytes([9]) * 170, [bytes([3]) * 32]))
    put("backup_decode", "seed-contacts", backup([], bytes([7]) * 40, [bytes([i]) * 32 for i in range(1, 21)]))
    for t in ("normalize_name", "accept_manifest", "backup_decode"):
        print(t, len(os.listdir(os.path.join(HERE, "corpus", t))), "seeds")


if __name__ == "__main__":
    main()
