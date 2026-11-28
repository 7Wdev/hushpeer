#!/usr/bin/env python3
"""Seeds each hp-wire fuzz target's corpus from the checked-in golden vectors, so libFuzzer
starts from valid inputs of the right size (a 1008-byte M frame or an 8.6 KB manifest is
not reached from an empty corpus in 10 minutes). Run from this directory:

    python3 -I make_seeds.py
"""

import glob
import os

HERE = os.path.dirname(os.path.abspath(__file__))
VEC = os.path.join(HERE, "..", "tests", "vectors")

SEEDS = {
    "frame_s": ["frame_s_*.hex"],
    "frame_m": ["frame_m_*.hex"],
    "bundle": ["bundle_*.hex"],
    "symbol_payload": ["symbol_payload.hex"],
    "invite_payload": ["invite_*.hex"],
    "invite_link": ["invite_single.txt", "invite_reusable.txt"],
    "invite_qr": ["invite_*.txt"],
    "manifest": ["manifest_*.hex"],
    "prekey_record": ["prekey_record.hex"],
    "presence_plain": ["presence_plain_*.hex"],
    "presence_sealed": ["presence_sealed.hex"],
}


def main():
    for target, patterns in SEEDS.items():
        out = os.path.join(HERE, "corpus", target)
        os.makedirs(out, exist_ok=True)
        n = 0
        for pat in patterns:
            for path in sorted(glob.glob(os.path.join(VEC, pat))):
                with open(path, encoding="utf-8") as f:
                    text = f.read()
                if path.endswith(".hex"):
                    data = bytes.fromhex("".join(text.split()))
                else:
                    data = text.strip().encode()
                with open(os.path.join(out, "seed-" + os.path.basename(path)), "wb") as f:
                    f.write(data)
                n += 1
        print(f"{target}: {n} seeds")
        if n == 0:
            raise SystemExit(f"no seeds for {target}")


if __name__ == "__main__":
    main()
