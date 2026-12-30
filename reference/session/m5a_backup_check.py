"""Checks the results of m5a_backup_vectors.py the other way round: every seal opens, the pieces join,
the beacon signatures verify under the lookup key with `cryptography`'s Ed25519, and the backup blob
parses back, section by section, by the rules of M5a §7.4.

    python m5a_backup_check.py [inputs_dir [results_dir]]
"""

import os
import sys

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PublicKey

import m5a_backup_vectors as V
import m5a_crypto as mc
import prims


def read_kat(path):
    out, cur = {}, None
    for line in open(path, encoding="utf-8"):
        if line.startswith("#") or " = " not in line:
            continue
        k, v = line.rstrip("\n").split(" = ", 1)
        if k == "case":
            cur = v.removeprefix("text:")
            out[cur] = {}
        out[cur][k] = v
    return out


def read_txt(path):
    out = {}
    for line in open(path, encoding="utf-8"):
        c, kv = line.rstrip("\n").split(" ", 1)
        k, v = kv.split("=", 1)
        out.setdefault(c, {})[k] = v
    return out


def b(x):
    return b"" if x == "-" else bytes.fromhex(x)


def parse_aks(x):
    assert len(x) == V.AKS_LEN and x[0] == 0x02 and x[1] == 0x03 and x[316:318] == bytes(2)
    assert x[90] in (0, 1) and (x[90] or not any(x[91:123]))
    n = x[123]
    assert n <= 5 and not any(x[124 + 32 * n:284]) and any(x[284:316])
    return x[284:316]


def parse_blob(plain):
    """M5a §7.4 AccountBackupV2, strictly: the header, sections 1 to 9 and 11 each once and in order,
    the pad. BACKUP_V2_VERSION 3 (M5c-layouts §6): blocks of 98 B, contact flag 4, invites of 201 B
    with key_secret, and section 11's ops."""
    import os as _os
    sys.path.insert(0, _os.path.join(_os.path.dirname(_os.path.abspath(__file__)), "..", "blocking"))
    import devlink as DL
    import layout_vectors as LV
    import sync_wire as W
    assert plain[0] == V.BACKUP_V2_VERSION and len(plain) % V.BACKUP_V2_STEP == 0
    body_len = int.from_bytes(plain[29:33], "big")
    body, pad = plain[33:33 + body_len], plain[33 + body_len:]
    assert not any(pad) and len(plain) == -(-(33 + body_len) // V.BACKUP_V2_STEP) * V.BACKUP_V2_STEP
    off, counts = 0, []
    prev3, prev11 = None, None
    for want in list(range(1, 10)) + [11]:
        sec, count = body[off], int.from_bytes(body[off + 1:off + 3], "big")
        assert sec == want
        off += 3
        for _ in range(count):
            if sec == 1:
                pub = parse_aks(body[off:off + 318])
                seed = body[off + 318:off + 350]
                assert mc.public_key(prims.derive(V.IDENTITY_BEACON, seed, 32)) == pub
                off += 350
            elif sec == 2:
                off += 32
                off += 1 + body[off]
                off += 1 + body[off]
                flags = body[off]
                assert flags & ~7 == 0
                off += 1
                parse_aks(body[off:off + 318])
                off += 318
                nd = body[off]
                assert 1 <= nd <= 8
                devs = [body[off + 1 + 16 * i:off + 17 + 16 * i] for i in range(nd)]
                assert len(set(devs)) == nd and all(any(d) for d in devs)
                off += 1 + 16 * nd
                if flags & 2:
                    assert any(body[off:off + 32])
                    off += 32
            elif sec == 3:
                e = body[off:off + 98]
                k3 = e[24:56] + e[0:24]                 # account ‖ counter ‖ device_id
                assert prev3 is None or k3 > prev3
                prev3 = k3
                assert any(e[8:24]) and any(e[66:98]) and 1 <= e[64] <= 3 and e[65] in (0, 1)
                off += 98
            elif sec == 11:
                ln = int.from_bytes(body[off:off + 2], "big")
                op = body[off + 2:off + 2 + ln]
                kind, _, _, ob = W.parse_op_header(op)
                assert kind in (23, 24, 27, 28, 29, 31) and LV.check(kind, ob) is None
                k11 = (kind, DL.op_key(kind, op))
                assert prev11 is None or k11 > prev11
                prev11 = k11
                off += 2 + ln
            else:
                size = {4: 82, 5: 201, 6: 68, 8: 8, 9: 4}.get(sec)
                if sec == 7:
                    size = 1 + {1: 1, 2: 1, 3: 4, 4: 65}[body[off]]
                if sec == 5:
                    assert body[off + 8] == 2 and any(body[off + 74:off + 106])   # key_secret, not zero
                off += size
        counts.append(count)
    assert off == body_len
    assert counts[0] == 1 and counts[7] == 1 and counts[8] == 1
    return counts


def main():
    here = os.path.dirname(os.path.abspath(__file__))
    idir = sys.argv[1] if len(sys.argv) > 1 else os.path.join(here, "..", "vectors")
    rdir = sys.argv[2] if len(sys.argv) > 2 else os.path.join(here, "..", "transcripts", "m5a-backup")
    ins, res = {}, {}
    for part in ("beacon", "reintro", "backupv2"):
        ins.update(read_kat(os.path.join(idir, f"m5a-{part}-inputs.kat")))
        res.update(read_txt(os.path.join(rdir, f"m5a-{part}-results.txt")))
    for c, I in ins.items():
        R = res[c]
        op = I["op"].removeprefix("text:")
        if op == "beacon":
            ep = int(R["epoch"])
            val = b(R["value"])
            pl = mc.xchacha_open(b(R["seal_key"]), val[:24], bytes([2, 0x10]) + ep.to_bytes(8, "big"), val[24:])
            assert pl.hex() == R["plain"] and len(val) == 552 and not any(pl[75 + 50 * pl[74]:])
            sig = b"3:seqi" + I["seq"].encode() + b"e1:v552:" + val
            Ed25519PublicKey.from_public_bytes(b(R["lookup_key"])).verify(b(R["signature"]), sig)
        elif op == "manifest_object":
            n = int(R["piece_count"])
            ps = [b(R[f"piece_{i}"]) for i in range(n)]
            assert all(p[0] == 2 and p[1] == i and p[2] == n for i, p in enumerate(ps))
            assert all(len(p) == 7200 for p in ps[:-1]) and len(ps[-1]) > 3
            data = b"".join(p[3:] for p in ps)
            assert prims.blake3(data).hex() == R["object_hash"] and len(data) == int(R["sealed_len"])
            pl = mc.xchacha_open(b(I["object_key"]), data[:24], bytes([2, 0x11]) + b(I["account_id"]), data[24:])
            assert len(pl) == int(R["plain_len"]) and pl[0] == 1
            assert R["object_ref"] == I["object_key"] + R["object_hash"] + f"{n:02x}"
        elif op == "notice":
            n = b(R["notice"])
            key = prims.derive(V.REINTRODUCE, b(I["reintro_secret"]), 32)
            pl = mc.xchacha_open(key, n[2:26], bytes([2, 2]) + b(I["sender"]) + b(I["recipient"]), n[26:])
            assert pl.hex() == R["plain"] and len(n) == 266
            f = b(R["fragment"])
            assert f[0] == 0x16 and f[1:9].hex() == R["object_id"] and f[9] == 0 and f[10] == 1
            assert int.from_bytes(f[11:13], "big") == 266 and f[13:279] == n and not any(f[279:])
        elif op == "handshake":
            assert len(b(R["hello"])) == 33 and len(b(R["offer"])) == 98 and len(b(R["answer"])) in (37, 7213)
        elif op == "backup_v2":
            n = int(R["piece_count"])
            data = b"".join(b(R[f"piece_{i}"])[3:] for i in range(n))
            assert data.hex() == R["sealed"]
            key = prims.derive(V.ACCOUNT_BACKUP, b(I["root_seed"]), 32)
            pl = prims.aead_open(key, data[:12], V.NET_RECOVERY_BACKUP + bytes([V.BACKUP_V2_VERSION]) + b(I["account_id"]), data[12:])
            assert pl.hex() == R["plain"]
            counts = parse_blob(pl)
            print(f"  {c}: sections {counts}")
        print(f"ok   {c}")


if __name__ == "__main__":
    main()
