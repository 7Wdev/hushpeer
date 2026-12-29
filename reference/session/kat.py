"""Known-answer checks of the reference's primitives against external vectors.

Run: python kat.py   (from reference/session, with the venv's python)
"""

import json
import os
import random
import sys

import mlkem
import prims
import rs

HERE = os.path.dirname(os.path.abspath(__file__))
fails = 0


def check(name, ok):
    global fails
    print(("ok   " if ok else "FAIL ") + name)
    if not ok:
        fails += 1


def b(h):
    return bytes.fromhex(h)


def acvp():
    data = json.load(open(os.path.join(HERE, "vectors", "acvp-mlkem768.json")))
    n_ok = n = 0
    for g in data["ML-KEM-keyGen-FIPS203"]["groups"]:
        for t in g["tests"]:
            ek, dk = mlkem.keygen_internal(b(t["d"]), b(t["z"]))
            n += 1
            n_ok += (ek == b(t["ek"]) and dk == b(t["dk"]))
    check(f"ACVP ML-KEM-768 keyGen {n_ok}/{n}", n_ok == n)
    for g in data["ML-KEM-encapDecap-FIPS203"]["groups"]:
        f = g["function"]
        n_ok = n = 0
        n_inc = 0
        for t in g["tests"]:
            n += 1
            if f == "encapsulation":
                Kk, c = mlkem.encaps_internal(b(t["ek"]), b(t["m"]))
                n_ok += (Kk == b(t["k"]) and c == b(t["c"]))
                # incremental path: Encaps1 + Encaps2 must give the same ciphertext and secret
                ek = b(t["ek"])
                st, ct1, ss = mlkem.encaps1(ek[1152:], mlkem.H(ek), b(t["m"]))
                ct2 = mlkem.encaps2(st, ek[:1152])
                n_inc += (ct1 + ct2 == b(t["c"]) and ss == b(t["k"]))
            elif f == "decapsulation":
                c = b(t["c"])
                Kk = mlkem.decaps(b(t["dk"]), c[:960], c[960:])
                n_ok += (Kk == b(t["k"]))
            elif f == "encapsulationKeyCheck":
                ek = b(t["ek"])
                ok = len(ek) == mlkem.EK_LEN and mlkem.ek_modulus_check(ek)
                n_ok += (ok == t["testPassed"])
            elif f == "decapsulationKeyCheck":
                dk = b(t["dk"])
                ok = len(dk) == mlkem.DK_LEN and mlkem.H(dk[1152:2336]) == dk[2336:2368]
                n_ok += (ok == t["testPassed"])
        check(f"ACVP ML-KEM-768 {f} {n_ok}/{n}", n_ok == n)
        if f == "encapsulation":
            check(f"ACVP ML-KEM-768 encapsulation via Encaps1+Encaps2 {n_inc}/{n}", n_inc == n)


def incremental_random():
    r = random.Random(1)
    n_ok = 0
    for _ in range(20):
        d, z, m = (bytes(r.getrandbits(8) for _ in range(32)) for _ in range(3))
        ek, dk = mlkem.keygen_internal(d, z)
        Kk, c = mlkem.encaps_internal(ek, m)
        st, ct1, ss = mlkem.encaps1(ek[1152:], prims.sha3_256(ek[:1152] + ek[1152:]), m)
        ct2 = mlkem.encaps2(st, ek[:1152])
        n_ok += (ct1 + ct2 == c and ss == Kk and mlkem.decaps(dk, ct1, ct2) == Kk)
    check(f"incremental == one-shot on 20 random seeds {n_ok}/20", n_ok == 20)


def xwing():
    data = json.load(open(os.path.join(HERE, "vectors", "xwing-11.json")))
    for i, v in enumerate(data["vectors"]):
        key = prims.XWingKey(b(v["seed"]))
        ct, ss = prims.xw_encaps(key.pk, b(v["eseed"]))
        ok = key.pk == b(v["pk"]) and ct == b(v["ct"]) and ss == b(v["ss"]) and prims.xw_decaps(key, ct) == ss
        check(f"X-Wing draft-11 Appendix C vector {i + 1}", ok)


def rfc():
    # RFC 5869 A.1
    okm = prims.hkdf(b("000102030405060708090a0b0c"), b("0b" * 22), b("f0f1f2f3f4f5f6f7f8f9"), 42)
    check("HKDF-SHA-256 RFC 5869 A.1", okm == b("3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"))
    okm = prims.hkdf(b""[:0], b("0b" * 22), b"", 42)
    check("HKDF-SHA-256 RFC 5869 A.3", okm == b("8da4e775a563c18f715f802a063c5a31b8a11f5c5ee1879ec3454e5f3c738d2d9d201395faa4b61a96c8"))
    # RFC 7748 §5.2 vector 1
    out = prims.x25519(b("a546e36bf0527c9d3b16154b82465edd62144c0ac1fc5a18506a2244ba449ac4"),
                       b("e6db6867583030db3594c1a424b15f7c726624ec26b3353b10a903a6d0ab1c4c"))
    check("X25519 RFC 7748 §5.2", out == b("c3da55379de9c6908e94ea4df28d084f32eccf03491c71f754b4075577a28552"))
    # RFC 8439 §2.8.2
    key = b("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f")
    nonce = b("070000004041424344454647")
    ad = b("50515253c0c1c2c3c4c5c6c7")
    pt = (b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, "
          b"sunscreen would be it.")
    ct = prims.aead_seal(key, nonce, ad, pt)
    check("ChaCha20-Poly1305 RFC 8439 §2.8.2 tag", ct[-16:] == b("1ae10b594f09e26a7e902ecbd0600691"))
    # RFC 8439 §2.4.2: ChaCha20 keystream with counter 1 (our DRBG uses counter 0 from the same code)
    from cryptography.hazmat.primitives.ciphers import Cipher, algorithms
    k = bytes(range(32))
    n12 = b("000000000000004a00000000")
    enc = Cipher(algorithms.ChaCha20(k, (1).to_bytes(4, "little") + n12), mode=None).encryptor()
    c = enc.update(b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.")
    check("ChaCha20 RFC 8439 §2.4.2", c[:16] == b("6e2e359a2568f98041ba0728dd0d6981"))
    # BLAKE3 official vector: empty input
    check("BLAKE3 hash(empty)", prims.blake3(b"") == b("af1349b9f5f9a1a6a0404dea36dcc9499bcb25c9adc112b7cc9a93cae41f3262"))
    # BLAKE3 derive_key, official test_vectors.json, input_len 0
    dk = prims.derive("BLAKE3 2019-12-27 16:29:52 test vectors context", b"", 32)
    check("BLAKE3 derive_key(empty)", dk == b("2cc39783c223154fea8dfb7c1b1660f2ac2dcbd1c1de8277b0b0dd39b7e50d7d"))
    # BLAKE3 keyed_hash, official test_vectors.json, input_len 0
    kh = prims.keyed_hash(b"whats the Elvish word for friend", b"")
    check("BLAKE3 keyed_hash(empty)", kh == b("92b2b75604ed3c761f9d6f62392c8a9227ad0ea3f09573e783f1498a4ed60d26"))


def rs_selfcheck():
    r = random.Random(7)
    ok = True
    for L in (64, 1152, 960, 128, 1, 33, 100):
        msg = bytes(r.getrandbits(8) for _ in range(L))
        enc = rs.Encoder(msg)
        k = enc.k
        pieces = [(i, enc.piece(i)) for i in range(k + 10)]
        ok &= all(pieces[i][1] == msg[32 * i:32 * i + 32].ljust(32, b"\0") for i in range(k))
        for _ in range(3):
            sub = r.sample(pieces, k)
            dec = rs.Decoder(L)
            for i, p in sub:
                dec.add(i, p)
            ok &= dec.complete() and dec.message() == msg
    # wrap-around indices
    enc = rs.Encoder(bytes(range(64)))
    dec = rs.Decoder(64)
    dec.add(65535, enc.piece(65535))
    dec.add(40000, enc.piece(40000))
    ok &= dec.message() == bytes(range(64))
    check("Reed-Solomon GF(2^16): systematic, any-k decode, high indices", ok)


if __name__ == "__main__":
    rfc()
    rs_selfcheck()
    xwing()
    incremental_random()
    acvp()
    print("FAILURES:", fails)
    sys.exit(1 if fails else 0)
