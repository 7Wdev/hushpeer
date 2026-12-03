#!/usr/bin/env python3
"""Seeds each hp-crypto fuzz target's corpus from the checked-in vectors (X-Wing public keys,
a valid hybrid signature, BIP-39 mnemonics, a valid Shamir share list). Run from this directory:

    python3 -I make_seeds.py
"""

import os

HERE = os.path.dirname(os.path.abspath(__file__))
VEC = os.path.join(HERE, "..", "tests", "vectors")


def records(rel):
    recs, cur = [], {}
    with open(os.path.join(VEC, rel), encoding="utf-8") as f:
        for line in f:
            line = line.rstrip("\r\n")
            if line.startswith("#"):
                continue
            if not line:
                if cur:
                    recs.append(cur)
                cur = {}
                continue
            k, v = line.split(" = ", 1)
            cur[k] = v
    if cur:
        recs.append(cur)
    return recs


def put(target, name, data):
    d = os.path.join(HERE, "corpus", target)
    os.makedirs(d, exist_ok=True)
    with open(os.path.join(d, name), "wb") as f:
        f.write(data)


def main():
    for i, r in enumerate(records("xwing/draft11-appendix-c.kat")):
        put("xwing_public_key", f"seed-xwing-{i}", bytes.fromhex(r["pk"]))
    # A signature that verifies: key, signature and message of the golden vector, which signs
    # b"prekey record" under SIG_PREKEY (the label the fuzz target uses).
    g = records("hushpeer/blinding-signature-postage.kat")[0]
    put("hybrid_verify", "seed-valid", bytes.fromhex(g["hybrid_vk"]) + bytes.fromhex(g["hybrid_sig"]) + b"prekey record")
    for i, r in enumerate(records("bip39/trezor-24word.kat")):
        put("bip39_decode", f"seed-trezor-{i}", r["mnemonic"][len("text:"):].encode())
    # [len][x y...]*: three 4-byte shares.
    put("shamir_combine", "seed-3of5", bytes([4, 1, 9, 9, 9, 9, 2, 7, 7, 7, 7, 3, 5, 5, 5, 5]))
    # bundle id ‖ first nonce: zeros, and a first nonce whose pass crosses the 2^32 carry.
    put("postage_search", "seed-zero", bytes(24))
    put("postage_search", "seed-carry", bytes(16) + (0xFFFFFFFE).to_bytes(8, "big"))
    for t in ("xwing_public_key", "hybrid_verify", "bip39_decode", "shamir_combine", "postage_search"):
        print(t, len(os.listdir(os.path.join(HERE, "corpus", t))), "seeds")


if __name__ == "__main__":
    main()
