"""Triple Ratchet of M1b §4-§5: Double Ratchet with header encryption (DR §4), the Sparse
Post-Quantum Ratchet with the PN-based cleanup (DR §5, §5.7 alternative), the ML-KEM Braid
(braid.py) and their combination (DR §6), and the 400 B ratchet envelope (M1b §5.7-§5.8, §6.2).
"""

import copy

import braid
import prims
from prims import u8, u16, u32, u64

SPQR_PROTOCOL_INFO = b"hushpeer/v1/session/spqr"
TR_PROTOCOL_INFO = b"hushpeer/v1/session/tr"
RK_HE_INFO = b"hushpeer/v1/session/rk-he"
SESSION_HINT = "hushpeer/v1/session/hint"

MAX_SKIP = 2000
SKIPPED_PER_SESSION_MAX = 4000
PQ_UNSEALED_CHAINS_MAX = 8
SKIPPED_KEY_LIFETIME = 30 * 24 * 3600 * 1000
PQ_PIECES_MAX = 9
BODY_LEN = 299                 # M1b §5.7 (3363617): 306 before the cover
HEADER_LEN = 60
ENVELOPE_LEN = 400             # M1b §6.1 (3363617): 408 before the cover


class DecryptFail(Exception):
    pass


# --- classical KDFs (M1b §5.1) --------------------------------------------------------------

def kdf_rk_he(rk, dh_out):
    o = prims.hkdf(rk, dh_out, RK_HE_INFO, 96)
    return o[0:32], o[32:64], o[64:96]


def kdf_ck(ck):
    return prims.hmac_sha256(ck, b"\x02"), prims.hmac_sha256(ck, b"\x01")  # (next ck, mk)


def generate_dh(rng):
    s = rng.draw(32)
    return {"s": s, "pub": prims.x25519_base(s)}


def dh(pair, pub):
    try:
        return prims.x25519(pair["s"], pub)
    except prims.NonContributory:
        raise DecryptFail("all-zero DH")


# --- post-quantum KDFs (M1b §5.6) -----------------------------------------------------------

def kdf_scka_init(sk):
    o = prims.hkdf(bytes(32), sk, SPQR_PROTOCOL_INFO + b"Chain Start", 96)
    return o[0:32], o[32:64], o[64:96]


def kdf_scka_rk(rk, key):
    o = prims.hkdf(rk, key, SPQR_PROTOCOL_INFO + b"Chain Add Epoch", 96)
    return o[0:32], o[32:64], o[64:96]


def kdf_scka_ck(ck, ctr):
    o = prims.hkdf(bytes(32), ck, SPQR_PROTOCOL_INFO + b"Chain Next" + u32(ctr), 64)
    return o[0:32], o[32:64]  # (next chain key, message key)


def kdf_hybrid(ec_mk, pq_mk):
    return prims.hkdf(pq_mk, ec_mk, TR_PROTOCOL_INFO, 32)


# --- the session's cryptographic state ------------------------------------------------------

class RatchetState:
    """ec: Double Ratchet HE state; pq: SPQR state; braid: Braid state; skipped: both kinds of
    skipped keys in one insertion-ordered map (key -> (mk, stored_ms)) for the per-session cap."""

    def __init__(self):
        self.ec = {}
        self.pq = {}
        self.braid = None
        self.role = None  # "A2B" (Alice) or "B2A" (Bob)
        self.session_ad = None
        self.skipped = {}  # ("ec", hk, n) or ("pq", e, n) -> (mk, stored_ms)

    # skipped-key store ------------------------------------------------------------------
    def store_skipped(self, key, mk, now_ms):
        while len(self.skipped) >= SKIPPED_PER_SESSION_MAX:
            del self.skipped[next(iter(self.skipped))]
        self.skipped[key] = (mk, now_ms)

    def skipped_header_keys(self):
        """Distinct header keys among the skipped EC keys, newest stored first (R4)."""
        out = []
        for k in reversed(list(self.skipped.keys())):
            if k[0] == "ec" and k[1] not in out:
                out.append(k[1])
        return out


def init_alice(st, SKec, SKscka, bob_pub, HK_A, NHK_B, rng, now_ms, rec):
    st.role = "A2B"
    ec = st.ec
    ec["DHRs"] = generate_dh(rng)
    ec["DHRr"] = bob_pub
    ec["RK"], ec["CKs"], ec["NHKs"] = kdf_rk_he(SKec, dh(ec["DHRs"], ec["DHRr"]))
    rec.append(("rk_ec", ec["RK"]))
    ec["CKr"] = None
    ec["Ns"] = ec["Nr"] = ec["PN"] = 0
    ec["HKs"] = HK_A
    ec["HKr"] = None
    ec["NHKr"] = NHK_B
    _spqr_init(st, SKscka, now_ms)
    st.braid = braid.init_alice()


def init_bob(st, SKec, SKscka, bob_pair, HK_A, NHK_B, now_ms):
    st.role = "B2A"
    ec = st.ec
    ec["DHRs"] = bob_pair
    ec["DHRr"] = None
    ec["RK"] = SKec
    ec["CKs"] = ec["CKr"] = None
    ec["Ns"] = ec["Nr"] = ec["PN"] = 0
    ec["HKs"] = None
    ec["NHKs"] = NHK_B
    ec["HKr"] = None
    ec["NHKr"] = HK_A
    _spqr_init(st, SKscka, now_ms)
    st.braid = braid.init_bob()


def _spqr_init(st, SKscka, now_ms):
    rk, c1, c2 = kdf_scka_init(SKscka)
    pq = st.pq
    pq["RK"] = rk
    pq["epoch"] = pq["sending_epoch"] = pq["receiving_epoch"] = 0
    pq["PN"] = 0
    pq["chains"] = {0: _new_chain(st.role, c1, c2, now_ms)}


def _new_chain(role, c1, c2, now_ms):
    if role == "A2B":
        send, recv = c1, c2
    else:
        send, recv = c2, c1
    return {"send": {"CK": send, "N": 0}, "recv": {"CK": recv, "N": 0, "last_used_ms": now_ms}}


def _new_epoch_key(st, e, key, now_ms):
    pq = st.pq
    assert e == pq["epoch"] + 1, (e, pq["epoch"])
    pq["RK"], c1, c2 = kdf_scka_rk(pq["RK"], key)
    pq["chains"][e] = _new_chain(st.role, c1, c2, now_ms)
    pq["epoch"] = e


# --- SPQR send / receive (M1b §5.6) ---------------------------------------------------------

def spqr_send_key(st, n, rng, now_ms):
    pq = st.pq
    st.braid, msg, s_e, out = braid.send(st.braid, n, rng)
    if s_e > pq["sending_epoch"]:
        assert s_e == pq["sending_epoch"] + 1
        ch = pq["chains"][pq["sending_epoch"]]
        pq["PN"] = ch["send"]["N"]
        ch["send"] = None
        pq["sending_epoch"] = s_e
    if out:
        assert out[0] != s_e  # key independence (C1)
        _new_epoch_key(st, out[0], out[1], now_ms)
    ch = pq["chains"][s_e]["send"]
    ch["N"] += 1
    ch["CK"], pq_mk = kdf_scka_ck(ch["CK"], ch["N"])
    return msg, pq["PN"], ch["N"], pq_mk, out


def _skip_pq(st, e, until, now_ms):
    ch = st.pq["chains"].get(e)
    if ch is None or ch["recv"] is None:
        return
    r = ch["recv"]
    if r["N"] + MAX_SKIP < until:
        raise DecryptFail("pq skip limit")
    while r["N"] < until:
        r["N"] += 1
        r["CK"], mk = kdf_scka_ck(r["CK"], r["N"])
        st.store_skipped(("pq", e, r["N"]), mk, now_ms)


def spqr_receive_key(st, pq_epoch, pq_pn, pq_n, now_ms):
    pq = st.pq
    if pq_epoch < 1:
        raise DecryptFail("pq_epoch 0")
    r_e = pq_epoch - 1
    if r_e > pq["receiving_epoch"]:
        prev = pq["chains"].get(r_e - 1)
        if prev is not None and prev["recv"] is not None:
            _skip_pq(st, r_e - 1, pq_pn, now_ms)
            prev["recv"] = None
        pq["receiving_epoch"] = r_e
        _limit_unsealed(st)
    k = ("pq", r_e, pq_n)
    if k in st.skipped:
        mk = st.skipped.pop(k)[0]
        return mk
    ch = pq["chains"].get(r_e)
    if ch is None or ch["recv"] is None:
        raise DecryptFail("no pq chain")
    if pq_n <= ch["recv"]["N"]:
        raise DecryptFail("pq key already used or expired")  # M1-review Q-R10.5: fail at once
    _skip_pq(st, r_e, pq_n - 1, now_ms)
    r = ch["recv"]
    r["N"] += 1
    r["CK"], mk = kdf_scka_ck(r["CK"], pq_n)
    r["last_used_ms"] = now_ms
    return mk


def unsealed_chains(st):
    """R3: receive chains of epochs before receiving_epoch that were never sealed."""
    pq = st.pq
    return sorted(e for e, ch in pq["chains"].items() if e < pq["receiving_epoch"] and ch["recv"] is not None)


def _limit_unsealed(st):
    u = unsealed_chains(st)
    while len(u) > PQ_UNSEALED_CHAINS_MAX:
        st.pq["chains"][u.pop(0)]["recv"] = None


def spqr_receive_pieces(st, msg, r_e, now_ms):
    st.braid, out = braid.receive(st.braid, msg)
    if out:
        assert out[0] != r_e and out[0] == msg[0]  # key independence (C1)
        _new_epoch_key(st, out[0], out[1], now_ms)
    return out


# --- Double Ratchet HE send / receive (M1b §5.2) --------------------------------------------

def ratchet_send_key(st):
    ec = st.ec
    assert ec["CKs"] is not None
    ec["CKs"], ec_mk = kdf_ck(ec["CKs"])
    header = (ec["DHRs"]["pub"], ec["PN"], ec["Ns"])
    hk = ec["HKs"]
    ec["Ns"] += 1
    return header, hk, ec_mk


def _skip_ec(st, until, now_ms):
    ec = st.ec
    if ec["Nr"] + MAX_SKIP < until:
        raise DecryptFail("ec skip limit")
    if ec["CKr"] is not None:
        while ec["Nr"] < until:
            ec["CKr"], mk = kdf_ck(ec["CKr"])
            st.store_skipped(("ec", ec["HKr"], ec["Nr"]), mk, now_ms)
            ec["Nr"] += 1


def ratchet_receive_key(st, kind, hk, h, now_ms, rec):
    """kind: "CURRENT", "NEXT" or "SKIPPED". Returns (ec_mk, followup)."""
    ec = st.ec
    key = ("ec", hk, h["ec_n"])
    if key in st.skipped:  # skipped keys first (§5.3 build correction)
        return st.skipped.pop(key)[0], False
    if kind == "SKIPPED":
        raise DecryptFail("skipped key absent")
    followup = False
    if kind == "NEXT":
        _skip_ec(st, h["ec_pn"], now_ms)
        ec["PN"] = ec["Ns"]
        ec["Ns"] = 0
        ec["Nr"] = 0
        ec["HKs"] = ec["NHKs"]
        ec["HKr"] = ec["NHKr"]
        ec["DHRr"] = h["ec_dh"]
        ec["RK"], ec["CKr"], ec["NHKr"] = kdf_rk_he(ec["RK"], dh(ec["DHRs"], ec["DHRr"]))
        rec.append(("rk_ec", ec["RK"]))
        followup = True
    _skip_ec(st, h["ec_n"], now_ms)
    ec["CKr"], ec_mk = kdf_ck(ec["CKr"])
    ec["Nr"] += 1
    return ec_mk, followup


def second_half(st, rng, rec):
    ec = st.ec
    ec["DHRs"] = generate_dh(rng)
    ec["RK"], ec["CKs"], ec["NHKs"] = kdf_rk_he(ec["RK"], dh(ec["DHRs"], ec["DHRr"]))
    rec.append(("rk_ec", ec["RK"]))


# --- one ratchet envelope (M1b §5.7, §5.8) --------------------------------------------------

def pieces_for(st, dm_len):
    """M1b §7.3: n for a device message of dm_len bytes, or None if it does not fit."""
    free = BODY_LEN - 2 - dm_len
    if free < 0:
        return None
    if braid.next_type(st.braid) in braid.DATA_TYPES:
        n = min(PQ_PIECES_MAX, free // 32)
        return n if n >= 1 else None
    return 0


def encrypt(st, dm, n, rng, now_ms, rec):
    msg, pq_pn, pq_n, pq_mk, out = spqr_send_key(st, n, rng, now_ms)
    if out:
        rec.append((f"pq_epoch_{out[0]}", out[1]))
    ec_header, hk, ec_mk = ratchet_send_key(st)
    mk = kdf_hybrid(ec_mk, pq_mk)
    rec += [("ec_mk", ec_mk), ("pq_mk", pq_mk), ("mk", mk), ("hk", hk)]
    epoch, ptype, start, pieces = msg
    assert len(pieces) == (n if ptype in braid.DATA_TYPES else 0)
    if ptype not in braid.DATA_TYPES:
        start = 0
    H = (ec_header[0] + u32(ec_header[1]) + u32(ec_header[2]) + u64(epoch) + u8(ptype)
         + u32(pq_pn) + u32(pq_n) + u16(start) + u8(len(pieces)))
    assert len(H) == HEADER_LEN
    P = b"".join(pieces) + u16(len(dm)) + dm
    assert len(P) <= BODY_LEN
    P = P.ljust(BODY_LEN, b"\0")
    C_b = prims.aead_seal(mk, bytes(12), st.session_ad + H, P)
    hint = prims.derive(SESSION_HINT, hk + u32(ec_header[2]), 8)
    prefix = b"\x11" + hint          # §5.7 (3363617): type 0x11, 9 bytes
    C_h = prims.aead_seal(hk, C_b[303:315], prefix, H)  # D1: last 12 B of the body tag
    env = prefix + C_h + C_b
    assert len(env) == ENVELOPE_LEN
    return env


def parse_header(H):
    h = {
        "ec_dh": H[0:32],
        "ec_pn": int.from_bytes(H[32:36], "big"),
        "ec_n": int.from_bytes(H[36:40], "big"),
        "pq_epoch": int.from_bytes(H[40:48], "big"),
        "pq_type": H[48],
        "pq_pn": int.from_bytes(H[49:53], "big"),
        "pq_n": int.from_bytes(H[53:57], "big"),
        "start": int.from_bytes(H[57:59], "big"),
        "n": H[59],
    }
    if h["pq_epoch"] == 0 or h["pq_type"] > 6 or h["n"] > PQ_PIECES_MAX:
        raise DecryptFail("header fields")
    if h["pq_type"] in (braid.NONE, braid.CT1ACK):
        if h["n"] != 0 or h["start"] != 0:
            raise DecryptFail("pieces on a type without data")
    elif h["n"] == 0:
        raise DecryptFail("no pieces on a data type")
    return h


def candidate_keys(st):
    """M1b §5.3: HKr, NHKr, then distinct skipped header keys newest stored first."""
    out = []
    if st.ec.get("HKr") is not None:
        out.append(("CURRENT", st.ec["HKr"]))
    if st.ec.get("NHKr") is not None:
        out.append(("NEXT", st.ec["NHKr"]))
    for hk in st.skipped_header_keys():
        out.append(("SKIPPED", hk))
    return out


def open_header(st, env):
    """Returns (kind, hk, H) for the first candidate key that opens the header, or None."""
    prefix, C_h, C_b = env[0:9], env[9:85], env[85:400]
    for kind, hk in candidate_keys(st):
        try:
            H = prims.aead_open(hk, C_b[303:315], prefix, C_h)  # D1
        except prims.AeadFail:
            continue
        return kind, hk, H
    return None


def decrypt(st, kind, hk, H, env, rng, now_ms):
    """Decrypts on a copy. Returns (new_state, dm, records) or raises DecryptFail with the state
    untouched and nothing drawn."""
    rec = []
    c = copy.deepcopy(st)
    h = parse_header(H)
    ec_mk, followup = ratchet_receive_key(c, kind, hk, h, now_ms, rec)
    pq_mk = spqr_receive_key(c, h["pq_epoch"], h["pq_pn"], h["pq_n"], now_ms)
    mk = kdf_hybrid(ec_mk, pq_mk)
    rec += [("ec_mk", ec_mk), ("pq_mk", pq_mk), ("mk", mk), ("hk", hk)]
    C_b = env[85:400]
    try:
        P = prims.aead_open(mk, bytes(12), c.session_ad + H, C_b)
    except prims.AeadFail:
        raise DecryptFail("body")
    n = h["n"]
    pieces = [P[32 * i:32 * i + 32] for i in range(n)]
    L = int.from_bytes(P[32 * n:32 * n + 2], "big")
    if L > BODY_LEN - 32 * n - 2:
        raise DecryptFail("dm length")
    dm = P[32 * n + 2:32 * n + 2 + L]
    if any(P[32 * n + 2 + L:]):
        raise DecryptFail("padding")
    try:
        out = spqr_receive_pieces(c, (h["pq_epoch"], h["pq_type"], h["start"], pieces), h["pq_epoch"] - 1, now_ms)
    except braid.BraidError as e:
        raise DecryptFail(str(e))
    if followup:
        second_half(c, rng, rec)
    if out:
        rec.append((f"pq_epoch_{out[0]}", out[1]))
    return c, dm, rec


def tick(st, now_ms):
    """M1b §5.9 expiry."""
    for k in [k for k, (mk, t) in st.skipped.items() if now_ms - t > SKIPPED_KEY_LIFETIME]:
        del st.skipped[k]
    for e in unsealed_chains(st):
        ch = st.pq["chains"][e]
        if now_ms - ch["recv"]["last_used_ms"] > SKIPPED_KEY_LIFETIME:
            ch["recv"] = None
