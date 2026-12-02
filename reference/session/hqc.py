"""HQC v5.1.0 (KEM), written in Python from the official reference implementation.

Source: https://gitlab.com/pqc-hqc/hqc tag v5.1.0 (commit 06567ccba, 2026-10-26, public domain):
src/common/hqc-kem.c, src/common/symmetric.c, src/common/code.c, src/ref/{hqc.c, vector.c,
parsing.c, gf.c, reed_solomon.c, reed_muller.c} and the per-level parameters.h. Written for
clarity, not speed and not constant time (this is a test reference only). Polynomials over GF(2)
are Python ints: bit i is the coefficient of x^i; byte strings are the little-endian encoding.

API: keygen(level, seed_kem) -> (ek, dk); encaps(level, ek, m, salt) -> (K, ct);
decaps(level, dk, ct) -> K. `level` is 1, 3 or 5 (HQC-128 / 192 / 256).
"""

import hashlib

SEED_BYTES = 32
SALT_BYTES = 16
SS_BYTES = 32

# level: n, n1, n2, k (PARAM_K = security bytes), t (RS capacity), w, w_r (= w_e)
PARAMS = {
    1: dict(n=17669, n1=46, n2=384, k=16, t=15, w=67, w_r=76, w_e=76),
    3: dict(n=35851, n1=56, n2=640, k=24, t=16, w=101, w_r=114, w_e=114),
    5: dict(n=57637, n1=90, n2=640, k=32, t=29, w=132, w_r=150, w_e=150),
}
for _p in PARAMS.values():
    _p["n1n2"] = _p["n1"] * _p["n2"]
    _p["n_bytes"] = (_p["n"] + 7) // 8
    _p["n1n2_bytes"] = (_p["n1n2"] + 7) // 8
    _p["pk_bytes"] = SEED_BYTES + _p["n_bytes"]
    _p["ct_bytes"] = _p["n_bytes"] + _p["n1n2_bytes"] + SALT_BYTES
    _p["mult"] = (_p["n2"] + 127) // 128


# --- symmetric.c ------------------------------------------------------------------------------

class Xof:
    """SHAKE256 with sequential squeezing (xof_init / xof_init_dom_sep / xof_get_bytes)."""

    def __init__(self, data):
        self._h = hashlib.shake_256(data)
        self._buf = b""
        self._pos = 0

    def get(self, n):
        while self._pos + n > len(self._buf):
            self._buf = self._h.digest(max(1024, 2 * len(self._buf)))
        out = self._buf[self._pos:self._pos + n]
        self._pos += n
        return out


def xof_init(seed):
    return Xof(seed)


def xof_init_dom_sep(seed, dom):
    return Xof(seed + bytes([dom]))


def hash_g(h_ek, m, salt):           # SHA3-512, domain 0
    return hashlib.sha3_512(h_ek + m + salt + b"\x00").digest()


def hash_h(ek):                      # SHA3-256, domain 1
    return hashlib.sha3_256(ek + b"\x01").digest()


def hash_i(seed):                    # SHA3-512, domain 2
    return hashlib.sha3_512(seed + b"\x02").digest()


def hash_j(h_ek, sigma, u, v, salt):  # SHA3-256, domain 3
    return hashlib.sha3_256(h_ek + sigma + u + v + salt + b"\x03").digest()


# --- vector.c ---------------------------------------------------------------------------------

def to_bytes(x, nbytes):
    return x.to_bytes(nbytes, "little")


def from_bytes(b):
    return int.from_bytes(b, "little")


def support1(xof, weight, n):
    """vect_generate_random_support1: rejection sampling, 3 bytes per candidate."""
    threshold = ((1 << 24) // n) * n           # UTILS_REJECTION_THRESHOLD
    support = []
    while len(support) < weight:
        b = xof.get(3)
        cand = b[0] | (b[1] << 8) | (b[2] << 16)
        if cand < threshold:
            cand %= n
            if cand not in support:
                support.append(cand)
    return support


def support2(xof, weight, n):
    """vect_generate_random_support2: modular mapping, then duplicates -> i (scan from end)."""
    raw = xof.get(4 * weight)
    support = []
    for i in range(weight):
        u = int.from_bytes(raw[4 * i:4 * i + 4], "little")
        support.append(i + ((u * (n - i)) >> 32))
    for i in range(weight - 2, -1, -1):
        if support[i] in support[i + 1:]:
            support[i] = i
    return support


def from_support(support):
    v = 0
    for pos in support:
        v |= 1 << pos
    return v


def set_random(xof, p):
    """vect_set_random: n bits from the XOF, top bits masked."""
    return from_bytes(xof.get(p["n_bytes"])) & ((1 << p["n"]) - 1)


def vect_mul(a, b, n):
    """a * b mod (x^n - 1) over GF(2)."""
    prod = 0
    x = a
    while x:                      # a is the sparse operand (y or r2): walk its set bits
        low = x & -x
        prod ^= b << (low.bit_length() - 1)
        x ^= low
    mask = (1 << n) - 1
    while prod >> n:
        prod = (prod & mask) ^ (prod >> n)
    return prod


# --- gf.c: GF(2^8) mod 0x11B, alpha = 3 --------------------------------------------------------

def gf_mul(a, b):
    r = 0
    while b:
        if b & 1:
            r ^= a
        b >>= 1
        a <<= 1
        if a & 0x100:
            a ^= 0x11B
    return r


GF_EXP = [1]
for _ in range(254):
    GF_EXP.append(gf_mul(GF_EXP[-1], 3))
assert len(set(GF_EXP)) == 255
GF_LOG = {v: i for i, v in enumerate(GF_EXP)}


def gf_pow_alpha(e):
    return GF_EXP[e % 255]


def gf_inv(a):
    return 0 if a == 0 else GF_EXP[(255 - GF_LOG[a]) % 255]


# --- reed_solomon.c -----------------------------------------------------------------------------

def rs_generator(t):
    g = [1]
    for i in range(1, 2 * t + 1):
        r = gf_pow_alpha(i)
        ng = [0] * (len(g) + 1)
        for j, c in enumerate(g):
            ng[j] ^= gf_mul(c, r)
            ng[j + 1] ^= c
        g = ng
    return g


def rs_encode(msg, p):
    n1, k = p["n1"], p["k"]
    g = rs_generator(p["t"])
    cdw = [0] * n1
    for i in range(k):
        gate = msg[k - 1 - i] ^ cdw[n1 - k - 1]
        for kk in range(n1 - k - 1, 0, -1):
            cdw[kk] = cdw[kk - 1] ^ gf_mul(gate, g[kk])
        cdw[0] = gf_mul(gate, g[0])
    cdw[n1 - k:] = list(msg)
    return cdw


def rs_syndromes(cdw, p):
    out = []
    for i in range(2 * p["t"]):
        s = cdw[0]
        for j in range(1, p["n1"]):
            s ^= gf_mul(cdw[j], gf_pow_alpha((i + 1) * j))
        out.append(s)
    return out


def rs_error_locator(syn, p):
    """compute_error_locator_polynomial (Berlekamp-Massey as in the reference; 16-bit arithmetic
    on the degree and rho bookkeeping, reproduced with masks of 0xFFFF)."""
    t = p["t"]
    M = 0xFFFF
    sigma = [0] * (t + 1)
    sigma[0] = 1
    deg_sigma = 0
    x_sigma_rho = [0] * (t + 1)
    x_sigma_rho[1] = 1
    deg_sigma_rho = 0
    rho = M                         # (uint16_t) -1
    d_rho = 1
    d_mu = syn[0]
    for mu in range(2 * t):
        sigma_mu = list(sigma)
        deg_sigma_mu = deg_sigma
        coef = gf_mul(d_mu, gf_inv(d_rho))
        for i in range(1, min(mu + 1, t) + 1):
            sigma[i] ^= gf_mul(coef, x_sigma_rho[i])
        deg_x_sigma_rho = ((mu - rho) + deg_sigma_rho) & M
        grow = ((deg_sigma_mu - deg_x_sigma_rho) & M) >> 15   # 1 iff deg_x_sigma_rho > deg_sigma_mu
        promote = d_mu != 0 and grow == 1
        if promote:
            deg_sigma = deg_x_sigma_rho
            x_sigma_rho = [0] + sigma_mu[:t]
            deg_sigma_rho = deg_sigma_mu
            rho = mu
            d_rho = d_mu
        else:
            x_sigma_rho = [0] + x_sigma_rho[:t]
        if mu + 1 < 2 * t:
            d_mu = syn[mu + 1]
            for i in range(1, min(mu + 1, t) + 1):
                d_mu ^= gf_mul(sigma[i], syn[mu + 1 - i])
    return sigma


def rs_decode_internals(cdw, p):
    """reed_solomon_decode: returns (message, syndromes, sigma, error_positions)."""
    n1, k, t = p["n1"], p["k"], p["t"]
    syn = rs_syndromes(cdw, p)
    sigma = rs_error_locator(syn, p)

    def ev(poly, pos):
        # evaluate at beta^-1 ... as eval_alpha_pow: powers beta_inv^j, beta = alpha^pos
        out = poly[0]
        for j in range(1, t + 1):
            out ^= gf_mul(poly[j], gf_pow_alpha(-pos * j))
        return out

    positions = [1 if ev(sigma, n1 - k + i) == 0 else 0 for i in range(k)]
    z = [1] + [0] * t
    for i in range(t):
        zi = syn[i]
        for j in range(i):
            zi ^= gf_mul(sigma[j + 1], syn[i - 1 - j])
        z[i + 1] = zi ^ sigma[i + 1]
    sigma_odd = [sigma[i] if i % 2 == 1 else 0 for i in range(t + 1)]
    msg = []
    for i in range(k):
        pos = n1 - k + i
        num = ev(z, pos)
        den = ev(sigma_odd, pos)
        corr = gf_mul(num, gf_inv(den)) if (positions[i] and den) else 0
        msg.append(cdw[pos] ^ corr)
    return msg, syn, sigma, positions


# --- reed_muller.c ------------------------------------------------------------------------------

def _bit0mask(x):
    return 0xFFFFFFFF if x & 1 else 0


def rm_encode_byte(m):
    """encode(): returns the 128-bit codeword as an int (u32[0] lowest)."""
    w = _bit0mask(m >> 7)
    w ^= _bit0mask(m >> 0) & 0x55555555
    w ^= _bit0mask(m >> 1) & 0x33333333
    w ^= _bit0mask(m >> 2) & 0x0F0F0F0F
    w ^= _bit0mask(m >> 3) & 0xFF00FF00
    w ^= _bit0mask(m >> 4) & 0xFFFF0000
    u = [0, 0, 0, 0]
    u[0] = w
    w ^= _bit0mask(m >> 5)
    u[1] = w
    w ^= _bit0mask(m >> 6)
    u[3] = w
    w ^= _bit0mask(m >> 5)
    u[2] = w
    return u[0] | (u[1] << 32) | (u[2] << 64) | (u[3] << 96)


def rm_encode(rs_cdw, p):
    mult = p["mult"]
    em = 0
    for i, byte in enumerate(rs_cdw):
        cw = rm_encode_byte(byte)
        for c in range(mult):
            em |= cw << (128 * (i * mult + c))
    return em


def rm_decode(em, p):
    mult = p["mult"]
    out = []
    for i in range(p["n1"]):
        expanded = [0] * 128
        for c in range(mult):
            cw = (em >> (128 * (i * mult + c))) & ((1 << 128) - 1)
            for part in range(4):
                word = (cw >> (32 * part)) & 0xFFFFFFFF
                for bit in range(32):
                    expanded[part * 32 + bit] += (word >> (bit ^ 7)) & 1
        src = expanded
        for _ in range(7):
            dst = [0] * 128
            for j in range(64):
                dst[j] = src[2 * j] + src[2 * j + 1]
                dst[j + 64] = src[2 * j] - src[2 * j + 1]
            src = dst
        src[0] -= 64 * mult
        peak_abs, peak_val, peak_pos = 0, 0, 0
        for j in range(128):
            a = abs(src[j])
            if a > peak_abs:
                peak_abs, peak_val, peak_pos = a, src[j], j
        if peak_val > 0:
            peak_pos |= 128
        out.append(peak_pos)
    return out


# --- code.c ---------------------------------------------------------------------------------------

def code_encode(m, p):
    return rm_encode(rs_encode(m, p), p)


def code_decode(em, p):
    return bytes(rs_decode_internals(rm_decode(em, p), p)[0])


# --- hqc.c, parsing.c -----------------------------------------------------------------------------

def pke_keygen(seed, p):
    ks = hash_i(seed)
    seed_dk, seed_ek = ks[:32], ks[32:64]
    dk_x = xof_init(seed_dk)
    y = from_support(support1(dk_x, p["w"], p["n"]))
    x = from_support(support1(dk_x, p["w"], p["n"]))
    h = set_random(xof_init(seed_ek), p)
    s = vect_mul(y, h, p["n"]) ^ x
    ek = seed_ek + to_bytes(s, p["n_bytes"])
    return ek, seed_dk


def pke_encrypt(ek, m, theta, p):
    n = p["n"]
    tx = xof_init(theta)
    h = set_random(xof_init(ek[:32]), p)
    s = from_bytes(ek[32:32 + p["n_bytes"]])
    r2 = from_support(support2(tx, p["w_r"], n))
    e = from_support(support2(tx, p["w_e"], n))
    r1 = from_support(support2(tx, p["w_r"], n))
    u = vect_mul(r2, h, n) ^ r1
    tmp = (vect_mul(r2, s, n) ^ e) & ((1 << p["n1n2"]) - 1)
    v = code_encode(m, p) ^ tmp
    return to_bytes(u, p["n_bytes"]), to_bytes(v, p["n1n2_bytes"])


def pke_decrypt(dk_pke, u, v, p):
    y = from_support(support1(xof_init(dk_pke), p["w"], p["n"]))
    tmp = vect_mul(y, from_bytes(u), p["n"]) & ((1 << p["n1n2"]) - 1)
    return code_decode(from_bytes(v) ^ tmp, p)


# --- hqc-kem.c ------------------------------------------------------------------------------------

def keygen(level, seed_kem):
    p = PARAMS[level]
    seed_pke = xof_init_dom_sep(seed_kem, p["k"]).get(SEED_BYTES)
    ek, _ = pke_keygen(seed_pke, p)
    return ek, bytes(seed_kem)


def encaps(level, ek, m, salt):
    p = PARAMS[level]
    assert len(m) == p["k"] and len(salt) == SALT_BYTES
    kt = hash_g(hash_h(ek), m, salt)
    u, v = pke_encrypt(ek, m, kt[32:64], p)
    return kt[:32], u + v + salt


def decaps(level, dk, ct):
    p = PARAMS[level]
    x = xof_init_dom_sep(dk, p["k"])
    seed_pke = x.get(SEED_BYTES)
    sigma = x.get(p["k"])
    ek, dk_pke = pke_keygen(seed_pke, p)
    nb = p["n_bytes"]
    u, v, salt = ct[:nb], ct[nb:nb + p["n1n2_bytes"]], ct[nb + p["n1n2_bytes"]:]
    m2 = pke_decrypt(dk_pke, u, v, p)
    h_ek = hash_h(ek)
    kt = hash_g(h_ek, m2, salt)
    u2, v2 = pke_encrypt(ek, m2, kt[32:64], p)
    k_bar = hash_j(h_ek, sigma, u, v, salt)
    return kt[:32] if (u2 == u and v2 == v) else k_bar
