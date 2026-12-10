"""Checks mldsa.py, slhdsa.py and aik.py.

Usage: python kat_sig.py            (about 3 min; SLH-DSA signing dominates)

- ML-DSA-65 and SLH-DSA-SHA2-128s against NIST ACVP vectors (vectors/acvp-mldsa65.json and
  vectors/acvp-slhdsa-sha2-128s.json; pure and internal interfaces, deterministic and hedged;
  the pre-hash and external-mu groups are not used by Hushpeer and not run).
- The AIK triple signature (S7 §9.5): a valid signature verifies; a bit flip in each of the three
  parts, in each third of aik_pub, in the message or in the label makes it fail; a wrong length
  fails; an SLH-DSA part made by another key over the same M' fails.
"""

import json
import os
import time

import aik
import mldsa
import slhdsa

HERE = os.path.dirname(os.path.abspath(__file__))
b = bytes.fromhex
fails = 0


def check(name, ok):
    global fails
    print(("ok   " if ok else "FAIL ") + name, flush=True)
    fails += 0 if ok else 1


def groups(path, f):
    return json.load(open(os.path.join(HERE, "vectors", path)))[f]["groups"]


def acvp_mldsa():
    P = "acvp-mldsa65.json"
    n = ok = 0
    for g in groups(P, "ML-DSA-keyGen-FIPS204"):
        for t in g["tests"]:
            pk, sk = mldsa.keygen_internal(b(t["seed"]))
            n += 1
            ok += (pk, sk) == (b(t["pk"]), b(t["sk"]))
    check(f"ACVP ML-DSA-65 keyGen {ok}/{n}", ok == n)
    n = ok = 0
    for g in groups(P, "ML-DSA-sigGen-FIPS204"):
        for t in g["tests"]:
            rnd = bytes(32) if g["deterministic"] else b(t["rnd"])
            if g["signatureInterface"] == "external":
                s = mldsa.sign(b(t["sk"]), b(t["message"]), b(t["context"]), rnd)
            else:
                s = mldsa.sign_internal(b(t["sk"]), b(t["message"]), rnd)
            n += 1
            ok += s == b(t["signature"])
    check(f"ACVP ML-DSA-65 sigGen (pure/internal, det/hedged) {ok}/{n}", ok == n)
    n = ok = 0
    for g in groups(P, "ML-DSA-sigVer-FIPS204"):
        for t in g["tests"]:
            if g["signatureInterface"] == "external":
                r = mldsa.verify(b(t["pk"]), b(t["message"]), b(t["signature"]), b(t["context"]))
            else:
                r = mldsa.verify_internal(b(t["pk"]), b(t["message"]), b(t["signature"]))
            n += 1
            ok += r == t["testPassed"]
    check(f"ACVP ML-DSA-65 sigVer {ok}/{n}", ok == n)


def acvp_slhdsa():
    P = "acvp-slhdsa-sha2-128s.json"
    n = ok = 0
    for g in groups(P, "SLH-DSA-keyGen-FIPS205"):
        for t in g["tests"]:
            sk, pk = slhdsa.keygen_internal(b(t["skSeed"]), b(t["skPrf"]), b(t["pkSeed"]))
            n += 1
            ok += (sk, pk) == (b(t["sk"]), b(t["pk"]))
    check(f"ACVP SLH-DSA-SHA2-128s keyGen {ok}/{n}", ok == n)
    n = ok = 0
    t0 = time.time()
    for g in groups(P, "SLH-DSA-sigGen-FIPS205"):
        for t in g["tests"]:
            rnd = None if g["deterministic"] else b(t["additionalRandomness"])
            if g["signatureInterface"] == "external":
                s = slhdsa.sign(b(t["message"]), b(t["context"]), b(t["sk"]), rnd)
            else:
                s = slhdsa.sign_internal(b(t["message"]), b(t["sk"]), rnd)
            n += 1
            ok += s == b(t["signature"])
    check(f"ACVP SLH-DSA-SHA2-128s sigGen (pure/internal, det/hedged) {ok}/{n} ({time.time() - t0:.0f} s)", ok == n)
    n = ok = 0
    for g in groups(P, "SLH-DSA-sigVer-FIPS205"):
        for t in g["tests"]:
            if g["signatureInterface"] == "external":
                r = slhdsa.verify(b(t["message"]), b(t["signature"]), b(t["context"]), b(t["pk"]))
            else:
                r = slhdsa.verify_internal(b(t["message"]), b(t["signature"]), b(t["pk"]))
            n += 1
            ok += r == t["testPassed"]
    check(f"ACVP SLH-DSA-SHA2-128s sigVer {ok}/{n}", ok == n)


def flip(x, i):
    x = bytearray(x)
    x[i] ^= 1
    return bytes(x)


def triple():
    label = "hushpeer/v1/identity/manifest-sig"
    msg = b"suite 0x02 triple-signature test"
    k = aik.Aik(bytes(range(32)))
    sig = k.sign(label, msg, bytes([0x11]) * 32, bytes([0x22]) * 16)
    check(f"AIK: aik_pub {len(k.pub)} B, signature {len(sig)} B", (len(k.pub), len(sig)) == (2016, 11229))
    check("AIK: valid signature verifies", aik.verify(k.pub, label, msg, sig))
    parts = {"Ed25519": 10, "ML-DSA": 64 + 100, "SLH-DSA": 64 + 3309 + 100}
    for name, i in parts.items():
        check(f"AIK: bit flip in the {name} part fails", not aik.verify(k.pub, label, msg, flip(sig, i)))
    for name, i in {"ed": 5, "mldsa": 32 + 500, "slh": 2016 - 5}.items():
        check(f"AIK: bit flip in the {name} third of aik_pub fails", not aik.verify(flip(k.pub, i), label, msg, sig))
    check("AIK: other message fails", not aik.verify(k.pub, label, msg + b"x", sig))
    check("AIK: other label fails", not aik.verify(k.pub, "hushpeer/v1/identity/prekey-sig", msg, sig))
    check("AIK: truncated or extended signature fails",
          not aik.verify(k.pub, label, msg, sig[:-1]) and not aik.verify(k.pub, label, msg, sig + b"\0"))
    # an SLH-DSA part made by another key over the same M' (the victim's aik_pub inside M')
    other = aik.Aik(bytes(range(1, 33)))
    lb = label.encode()
    m_prime = bytes([len(lb)]) + lb + k.pub + msg
    forged_slh = slhdsa.sign(m_prime, lb, other.slh_sk, bytes([0x33]) * 16)
    forged = sig[:64 + 3309] + forged_slh
    check("AIK: SLH-DSA part by another key over the same M' fails", not aik.verify(k.pub, label, msg, forged))
    # the SLH-DSA part of a second valid signature by the same key (other addrnd) is valid: hedging
    second = k.sign(label, msg, bytes([0x11]) * 32, bytes([0x44]) * 16)
    check("AIK: a second hedged signature by the same key also verifies",
          second != sig and aik.verify(k.pub, label, msg, sig[:64 + 3309] + second[64 + 3309:]))


if __name__ == "__main__":
    acvp_mldsa()
    triple()
    acvp_slhdsa()
    print("FAILURES:", fails)
    raise SystemExit(1 if fails else 0)
