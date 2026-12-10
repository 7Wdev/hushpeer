#!/usr/bin/env python3
"""Converts the published known-answer test vectors into the line format the hp-crypto tests
read (spec §9.2; M0 approval Q9). Run once, by hand, when a source changes:

    python3 -I convert.py <directory with the downloaded sources>
    python3 -I convert.py --slh-dsa <directory with the three SLH-DSA files>   (M4c)

The tests never run Python; they read the *.kat files this script writes next to it.

Output format: records separated by a blank line; each line `name = value`, where value is
lowercase hex, or `int:<decimal>`, or `text:<utf-8>`; lines starting with `#` are comments.

Expected source files (URLs and revisions in PROVENANCE.md):
  ML-KEM-keyGen-FIPS203.json  ML-KEM-encapDecap-FIPS203.json
  ML-DSA-keyGen-FIPS204.json  ML-DSA-sigGen-FIPS204.json  ML-DSA-sigVer-FIPS204.json
  SLH-DSA-keyGen-FIPS205.json SLH-DSA-sigGen-FIPS205.json SLH-DSA-sigVer-FIPS205.json (M4c)
  blake3.json  trezor-bip39.json
  rfc5869.txt rfc7748.txt rfc8032.txt rfc8439.txt rfc9106.txt xchacha-03.txt xwing-11.txt
"""

import json
import os
import re
import sys

HERE = os.path.dirname(os.path.abspath(__file__))
HEXRE = re.compile(r"^[0-9a-fA-F]+$")


def write(name, header, records):
    path = os.path.join(HERE, name)
    os.makedirs(os.path.dirname(path), exist_ok=True)
    with open(path, "w", encoding="utf-8", newline="\n") as f:
        for h in header:
            f.write(f"# {h}\n")
        for r in records:
            f.write("\n")
            for k, v in r.items():
                f.write(f"{k} = {v}\n")
    print(f"{name}: {len(records)} records")


def hx(s):
    return s.lower()


def is_page_noise(line):
    s = line.strip()
    return (
        s == ""
        or "\f" in line
        or "[Page " in line
        or line.startswith("RFC ")
        or line.startswith("Internet-Draft")
    )


# ------------------------------------------------------------------------------------ ACVP


def acvp(src):
    def load(n):
        with open(os.path.join(src, n + ".json"), encoding="utf-8") as f:
            return json.load(f)

    def groups(j, **want):
        for g in j["testGroups"]:
            if all(g.get(k) == v for k, v in want.items()):
                yield g

    hdr = ["NIST ACVP-Server gen-val internalProjection.json; see PROVENANCE.md"]

    j = load("ML-KEM-keyGen-FIPS203")
    recs = [{"tcId": f"int:{t['tcId']}", "d": hx(t["d"]), "z": hx(t["z"]), "ek": hx(t["ek"]), "dk": hx(t["dk"])}
            for g in groups(j, parameterSet="ML-KEM-768") for t in g["tests"]]
    write("acvp/mlkem768-keygen.kat", hdr, recs)

    j = load("ML-KEM-encapDecap-FIPS203")
    recs = [{"tcId": f"int:{t['tcId']}", "ek": hx(t["ek"]), "m": hx(t["m"]), "c": hx(t["c"]), "k": hx(t["k"])}
            for g in groups(j, parameterSet="ML-KEM-768", function="encapsulation") for t in g["tests"]]
    write("acvp/mlkem768-encap.kat", hdr, recs)
    recs = [{"tcId": f"int:{t['tcId']}", "dk": hx(t["dk"]), "c": hx(t["c"]), "k": hx(t["k"]), "reason": "text:" + t.get("reason", "")}
            for g in groups(j, parameterSet="ML-KEM-768", function="decapsulation") for t in g["tests"]]
    write("acvp/mlkem768-decap.kat", hdr, recs)
    recs = [{"tcId": f"int:{t['tcId']}", "ek": hx(t["ek"]), "passed": "int:" + ("1" if t["testPassed"] in (True, "True") else "0")}
            for g in groups(j, parameterSet="ML-KEM-768", function="encapsulationKeyCheck") for t in g["tests"]]
    write("acvp/mlkem768-ekcheck.kat", hdr, recs)
    recs = [{"tcId": f"int:{t['tcId']}", "dk": hx(t["dk"]), "passed": "int:" + ("1" if t["testPassed"] in (True, "True") else "0")}
            for g in groups(j, parameterSet="ML-KEM-768", function="decapsulationKeyCheck") for t in g["tests"]]
    write("acvp/mlkem768-dkcheck.kat", hdr, recs)

    j = load("ML-DSA-keyGen-FIPS204")
    recs = [{"tcId": f"int:{t['tcId']}", "seed": hx(t["seed"]), "pk": hx(t["pk"]), "sk": hx(t["sk"])}
            for g in groups(j, parameterSet="ML-DSA-65") for t in g["tests"]]
    write("acvp/mldsa65-keygen.kat", hdr, recs)

    j = load("ML-DSA-sigGen-FIPS204")
    recs = []
    for g in groups(j, parameterSet="ML-DSA-65"):
        iface = g["signatureInterface"]
        if g.get("externalMu") or (iface == "external" and g.get("preHash") != "pure"):
            continue
        for t in g["tests"]:
            r = {"tcId": f"int:{t['tcId']}", "interface": "text:" + iface, "sk": hx(t["sk"]), "pk": hx(t["pk"]),
                 "message": hx(t["message"]), "rnd": hx(t.get("rnd", "00" * 32)), "signature": hx(t["signature"])}
            if iface == "external":
                r["context"] = hx(t.get("context", ""))
            recs.append(r)
    write("acvp/mldsa65-siggen.kat", hdr + ["ML-DSA-65: external/pure and internal (no external mu); deterministic cases have rnd = 0^32"], recs)

    j = load("ML-DSA-sigVer-FIPS204")
    recs = []
    for g in groups(j, parameterSet="ML-DSA-65"):
        iface = g["signatureInterface"]
        if g.get("externalMu") or (iface == "external" and g.get("preHash") != "pure"):
            continue
        for t in g["tests"]:
            r = {"tcId": f"int:{t['tcId']}", "interface": "text:" + iface, "pk": hx(t["pk"]), "message": hx(t["message"]),
                 "signature": hx(t["signature"]), "passed": "int:" + ("1" if t["testPassed"] in (True, "True") else "0")}
            if iface == "external":
                r["context"] = hx(t.get("context", ""))
            recs.append(r)
    write("acvp/mldsa65-sigver.kat", hdr, recs)


# ------------------------------------------------------------------------- BLAKE3, Trezor


def blake3_vectors(src):
    with open(os.path.join(src, "blake3.json"), encoding="utf-8") as f:
        j = json.load(f)
    hdr = ["BLAKE3 test_vectors/test_vectors.json; input byte i = i mod 251",
           "key = " + j["key"].encode().hex(), "context = " + j["context_string"].encode().hex()]
    recs = [{"input_len": f"int:{c['input_len']}", "hash": c["hash"], "keyed_hash": c["keyed_hash"], "derive_key": c["derive_key"]}
            for c in j["cases"]]
    write("blake3/blake3.kat", hdr, recs)


def trezor(src):
    with open(os.path.join(src, "trezor-bip39.json"), encoding="utf-8") as f:
        j = json.load(f)
    recs = [{"entropy": e, "mnemonic": "text:" + m} for e, m, *_ in j["english"] if len(e) == 64]
    write("bip39/trezor-24word.kat", ["trezor/python-mnemonic vectors.json, English, 32-byte entropy only"], recs)


# ------------------------------------------------------------------------------ RFC text


def lines_of(src, name):
    with open(os.path.join(src, name), encoding="utf-8") as f:
        return f.read().split("\n")


def hex_lines_after(lines, i):
    """Concatenates indented plain-hex lines after line i, skipping page noise, until a line
    that is neither."""
    out = ""
    j = i + 1
    while j < len(lines):
        s = lines[j].strip()
        if is_page_noise(lines[j]):
            j += 1
            continue
        if HEXRE.match(s.replace(" ", "")) and s.replace(" ", "") != "":
            out += s.replace(" ", "")
            j += 1
            continue
        break
    return out.lower()


HEXDUMP = re.compile(r"^\s*\d{3}  ((?:[0-9a-f]{2} ?){1,16})")
COLONHEX = re.compile(r"^\s*(?:[0-9a-f]{2}:)+[0-9a-f]{2}:?\s*$")


def hexdump_after(lines, i):
    """RFC 8439 style `000  4c 61 ...  ascii` lines after line i."""
    out = ""
    j = i + 1
    while j < len(lines):
        if is_page_noise(lines[j]):
            j += 1
            continue
        m = HEXDUMP.match(lines[j])
        c = COLONHEX.match(lines[j])
        if m:
            out += m.group(1).replace(" ", "")
        elif c:
            out += lines[j].strip().replace(":", "")
        else:
            break
        j += 1
    return out


def find(lines, text, start=0):
    for i in range(start, len(lines)):
        if lines[i].strip() == text:
            return i
    raise SystemExit(f"not found: {text!r} after line {start}")


def rfc5869(src):
    L = lines_of(src, "rfc5869.txt")
    recs = []
    for n in (1, 2, 3):
        i = next(k for k, l in enumerate(L) if l.startswith(f"A.{n}.  Test Case {n}"))
        fields = {}
        j = i
        while len(fields) < 6:
            m = re.match(r"^\s+(IKM|salt|info|L|PRK|OKM)\s+=\s+(\S*)", L[j])
            if m:
                k, v = m.group(1), m.group(2)
                if k == "L":
                    fields[k] = "int:" + v
                else:
                    v = v[2:] if v.startswith("0x") else ""
                    j2 = j + 1
                    while re.match(r"^\s{10}[0-9a-f]+", L[j2]):
                        v += L[j2].split()[0]
                        j2 += 1
                    fields[k] = v.lower()
            j += 1
        recs.append({"case": f"int:{n}", "ikm": fields["IKM"], "salt": fields["salt"], "info": fields["info"],
                     "len": fields["L"], "prk": fields["PRK"], "okm": fields["OKM"]})
    write("rfc/rfc5869-hkdf-sha256.kat", ["RFC 5869 Appendix A.1-A.3 (SHA-256)"], recs)


def rfc7748(src):
    L = lines_of(src, "rfc7748.txt")
    recs = []
    k = 0
    for _ in range(2):
        a = find(L, "Input scalar:", k)
        b = find(L, "Input u-coordinate:", a)
        c = find(L, "Output u-coordinate:", b)
        recs.append({"kind": "text:single", "scalar": hex_lines_after(L, a), "u": hex_lines_after(L, b), "out": hex_lines_after(L, c)})
        k = c + 1
    i1 = find(L, "After one iteration:")
    i1000 = find(L, "After 1,000 iterations:", i1)
    i1m = find(L, "After 1,000,000 iterations:", i1000)
    recs.append({"kind": "text:iterated", "after_1": hex_lines_after(L, i1), "after_1000": hex_lines_after(L, i1000),
                 "after_1000000": hex_lines_after(L, i1m)})
    a = find(L, "Alice's private key, a:")
    recs.append({"kind": "text:dh",
                 "alice_priv": hex_lines_after(L, a),
                 "alice_pub": hex_lines_after(L, find(L, "Alice's public key, X25519(a, 9):", a)),
                 "bob_priv": hex_lines_after(L, find(L, "Bob's private key, b:", a)),
                 "bob_pub": hex_lines_after(L, find(L, "Bob's public key, X25519(b, 9):", a)),
                 "shared": hex_lines_after(L, find(L, "Their shared secret, K:", a))})
    write("rfc/rfc7748-x25519.kat", ["RFC 7748 §5.2 and §6.1 (X25519 only)"], recs)


def rfc8032(src):
    L = lines_of(src, "rfc8032.txt")
    recs = []
    for name in ("1", "2", "3", "1024", "SHA(abc)"):
        t = find(L, f"-----TEST {name}")
        sk = find(L, "SECRET KEY:", t)
        pk = find(L, "PUBLIC KEY:", t)
        msg = next(k for k in range(t, len(L)) if L[k].strip().startswith("MESSAGE"))
        sig = find(L, "SIGNATURE:", t)
        m = hex_lines_after(L, msg)
        recs.append({"test": "text:" + name, "secret": hex_lines_after(L, sk), "public": hex_lines_after(L, pk),
                     "message": m, "signature": hex_lines_after(L, sig)})
    write("rfc/rfc8032-ed25519.kat", ["RFC 8032 §7.1 Ed25519 TEST 1, 2, 3, 1024, SHA(abc)"], recs)


def rfc8439(src):
    L = lines_of(src, "rfc8439.txt")
    s = next(k for k, l in enumerate(L) if l.startswith("2.8.2.  Example and Test Vector"))
    r1 = {"case": "text:2.8.2",
          "plaintext": hexdump_after(L, find(L, "Plaintext:", s)),
          "aad": hexdump_after(L, find(L, "AAD:", s)),
          "key": hexdump_after(L, find(L, "Key:", s)),
          "iv": hexdump_after(L, find(L, "IV:", s)),
          "fixed": hexdump_after(L, find(L, "32-bit fixed-common part:", s)),
          "ciphertext": hexdump_after(L, find(L, "Ciphertext:", s)),
          "tag": hexdump_after(L, find(L, "Tag:", s))}
    r1["nonce"] = r1.pop("fixed") + r1.pop("iv")
    a = next(k for k, l in enumerate(L) if l.startswith("A.5.  ChaCha20-Poly1305 AEAD Decryption"))
    r2 = {"case": "text:A.5",
          "key": hexdump_after(L, find(L, "The ChaCha20 Key", a)),
          "ciphertext": hexdump_after(L, find(L, "Ciphertext:", a)),
          "nonce": hexdump_after(L, find(L, "The nonce:", a)),
          "aad": hexdump_after(L, find(L, "The AAD:", a)),
          "tag": hexdump_after(L, find(L, "Received Tag:", a)),
          "plaintext": hexdump_after(L, find(L, "Plaintext::", a) if any(l.strip() == "Plaintext::" for l in L[a:]) else find(L, "Plaintext:", a))}
    write("rfc/rfc8439-chacha20poly1305.kat", ["RFC 8439 §2.8.2 and Appendix A.5"], [r1, r2])


def xchacha(src):
    L = lines_of(src, "xchacha-03.txt")
    s = find(L, "A.3.1.  AEAD_XCHACHA20_POLY1305")
    r = {k: hex_lines_after(L, find(L, lab, s)) for k, lab in
         [("plaintext", "Plaintext:"), ("aad", "AAD:"), ("key", "Key:"), ("nonce", "IV:"), ("ciphertext", "Ciphertext:"), ("tag", "Tag:")]}
    write("rfc/xchacha20poly1305.kat", ["draft-irtf-cfrg-xchacha-03 Appendix A.3.1"], [r])


def rfc9106(src):
    L = lines_of(src, "rfc9106.txt")
    s = next(k for k, l in enumerate(L) if l.startswith("5.3.  Argon2id Test Vectors"))

    def spaced(label):
        i = next(k for k in range(s, len(L)) if L[k].strip().startswith(label))
        v = L[i].split(":", 1)[1]
        j = i + 1
        while re.match(r"^\s+([0-9a-f]{2} ?)+$", L[j]) and not L[j].strip().startswith("After"):
            v += " " + L[j]
            j += 1
        return "".join(v.split())

    r = {"memory_kib": "int:32", "passes": "int:3", "lanes": "int:4",
         "password": spaced("Password[32]:"), "salt": spaced("Salt[16]:"), "secret": spaced("Secret[8]:"),
         "ad": spaced("Associated data[12]:"), "tag": spaced("Tag:")}
    write("rfc/rfc9106-argon2id.kat", ["RFC 9106 §5.3 Argon2id"], [r])


def xwing(src):
    L = lines_of(src, "xwing-11.txt")
    s = next(k for k, l in enumerate(L) if l.startswith("Appendix C.  Test vectors"))
    e = next(k for k, l in enumerate(L) if l.startswith("Appendix D."))
    recs, cur = [], {}
    j = s + 1
    while j < e:
        m = re.match(r"^(seed|sk|pk|eseed|ct|ss)\s*([0-9a-f]*)\s*$", L[j])
        if m:
            k, v = m.group(1), m.group(2)
            if k == "seed" and cur:
                recs.append(cur)
                cur = {}
            v += hex_lines_after(L, j) if not v else ""
            cur[k] = v
        j += 1
    if cur:
        recs.append(cur)
    write("xwing/draft11-appendix-c.kat", ["draft-connolly-cfrg-xwing-kem-11 Appendix C"], recs)


def slhdsa(src):
    """M4c: SLH-DSA-SHA2-128s only. Signing and verification keep the external "pure" interface
    and the internal one, deterministic and hedged; pre-hash groups are dropped (Hushpeer uses
    none). `addrnd` is absent in the deterministic cases."""
    def load(n):
        with open(os.path.join(src, n + ".json"), encoding="utf-8") as f:
            return json.load(f)

    ps = "SLH-DSA-SHA2-128s"
    hdr = ["NIST ACVP-Server gen-val internalProjection.json; see PROVENANCE.md", ps]
    j = load("SLH-DSA-keyGen-FIPS205")
    recs = [{"tcId": f"int:{t['tcId']}", "skSeed": hx(t["skSeed"]), "skPrf": hx(t["skPrf"]), "pkSeed": hx(t["pkSeed"]),
             "sk": hx(t["sk"]), "pk": hx(t["pk"])}
            for g in j["testGroups"] if g.get("parameterSet") == ps for t in g["tests"]]
    write("acvp/slhdsa128s-keygen.kat", hdr, recs)

    j = load("SLH-DSA-sigGen-FIPS205")
    recs = []
    for g in j["testGroups"]:
        if g.get("parameterSet") != ps or g.get("preHash") == "preHash":
            continue
        for t in g["tests"]:
            r = {"tcId": f"int:{t['tcId']}", "interface": "text:" + g["signatureInterface"], "sk": hx(t["sk"]),
                 "message": hx(t["message"])}
            if g["signatureInterface"] == "external":
                r["context"] = hx(t["context"])
            if not g["deterministic"]:
                r["addrnd"] = hx(t["additionalRandomness"])
            r["signature"] = hx(t["signature"])
            recs.append(r)
    write("acvp/slhdsa128s-siggen.kat", hdr, recs)

    j = load("SLH-DSA-sigVer-FIPS205")
    recs = []
    for g in j["testGroups"]:
        if g.get("parameterSet") != ps or g.get("preHash") == "preHash":
            continue
        for t in g["tests"]:
            r = {"tcId": f"int:{t['tcId']}", "interface": "text:" + g["signatureInterface"], "pk": hx(t["pk"]),
                 "message": hx(t["message"])}
            if g["signatureInterface"] == "external":
                r["context"] = hx(t["context"])
            r["signature"] = hx(t["signature"])
            r["passed"] = f"int:{int(t['testPassed'])}"
            recs.append(r)
    write("acvp/slhdsa128s-sigver.kat", hdr, recs)


def main():
    if len(sys.argv) == 3 and sys.argv[1] == "--slh-dsa":
        slhdsa(sys.argv[2])
        return
    if len(sys.argv) != 2:
        raise SystemExit(__doc__)
    src = sys.argv[1]
    acvp(src)
    blake3_vectors(src)
    trezor(src)
    rfc5869(src)
    rfc7748(src)
    rfc8032(src)
    rfc8439(src)
    xchacha(src)
    rfc9106(src)
    xwing(src)


if __name__ == "__main__":
    main()
