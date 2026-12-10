"""ML-DSA-65, FIPS 204 (August 2024), written for clarity (test reference only).

Algorithm numbers refer to FIPS 204. Parameters of ML-DSA-65: q = 8380417, d = 13, tau = 49,
lambda = 192, gamma1 = 2^19, gamma2 = (q - 1) / 32, k = 6, l = 5, eta = 4, beta = 196, omega = 55.
Sizes: public key 1952, secret key 4032, signature 3309.
"""

import hashlib

Q = 8380417
D = 13
TAU = 49
LAMBDA = 192
GAMMA1 = 1 << 19
GAMMA2 = (Q - 1) // 32
K, L = 6, 5
ETA = 4
BETA = TAU * ETA
OMEGA = 55
CT_LEN = LAMBDA // 4                         # 48
PK_LEN, SK_LEN, SIG_LEN = 1952, 4032, 3309


def shake256(data, n):
    return hashlib.shake_256(data).digest(n)


class Stream:
    """Sequential reads of a SHAKE output."""

    def __init__(self, xof, data):
        self._x = xof(data)
        self._buf = b""
        self._pos = 0

    def read(self, n):
        while self._pos + n > len(self._buf):
            self._buf = self._x.digest(max(840, 2 * len(self._buf)))
        out = self._buf[self._pos:self._pos + n]
        self._pos += n
        return out


# --- NTT (Algorithms 41-42) ------------------------------------------------------------------------

def _brv8(i):
    return int(format(i, "08b")[::-1], 2)


ZETAS = [pow(1753, _brv8(k), Q) for k in range(256)]


def ntt(w):
    w = list(w)
    m = 0
    length = 128
    while length >= 1:
        start = 0
        while start < 256:
            m += 1
            z = ZETAS[m]
            for j in range(start, start + length):
                t = z * w[j + length] % Q
                w[j + length] = (w[j] - t) % Q
                w[j] = (w[j] + t) % Q
            start += 2 * length
        length //= 2
    return w


def ntt_inv(w):
    w = list(w)
    m = 256
    length = 1
    while length < 256:
        start = 0
        while start < 256:
            m -= 1
            z = -ZETAS[m]
            for j in range(start, start + length):
                t = w[j]
                w[j] = (t + w[j + length]) % Q
                w[j + length] = (t - w[j + length]) % Q
                w[j + length] = z * w[j + length] % Q
            start += 2 * length
        length *= 2
    return [x * 8347681 % Q for x in w]


def pmul(a, b):
    return [x * y % Q for x, y in zip(a, b)]


def padd(a, b):
    return [(x + y) % Q for x, y in zip(a, b)]


def psub(a, b):
    return [(x - y) % Q for x, y in zip(a, b)]


def mat_vec_ntt(A, v_hat):
    out = []
    for row in A:
        acc = [0] * 256
        for a, v in zip(row, v_hat):
            acc = padd(acc, pmul(a, v))
        out.append(acc)
    return out


# --- rounding (Algorithms 35-40) -----------------------------------------------------------------

def mod_pm(r, alpha):
    r = r % alpha
    return r - alpha if r > alpha // 2 else r


def power2round(r):
    r = r % Q
    r0 = mod_pm(r, 1 << D)
    return (r - r0) >> D, r0


def decompose(r):
    r = r % Q
    r0 = mod_pm(r, 2 * GAMMA2)
    if r - r0 == Q - 1:
        return 0, r0 - 1
    return (r - r0) // (2 * GAMMA2), r0


def high_bits(r):
    return decompose(r)[0]


def low_bits(r):
    return decompose(r)[1]


def make_hint(z, r):
    return 1 if high_bits(r) != high_bits(r + z) else 0


def use_hint(h, r):
    m = (Q - 1) // (2 * GAMMA2)
    r1, r0 = decompose(r)
    if h == 1 and r0 > 0:
        return (r1 + 1) % m
    if h == 1 and r0 <= 0:
        return (r1 - 1) % m
    return r1


def inf_norm(v):
    return max(abs(mod_pm(x, Q)) for p in v for x in p)


# --- packing (Algorithms 16-21, 22-28) -------------------------------------------------------------

def _bits(x):
    return x.bit_length()


def simple_bit_pack(w, b):
    n = _bits(b)
    acc = 0
    for i, c in enumerate(w):
        acc |= c << (n * i)
    return acc.to_bytes(32 * n, "little")


def bit_pack(w, a, b):
    return simple_bit_pack([(b - c) % Q if c < 0 or c > b else b - c for c in [mod_pm(x, Q) for x in w]], a + b)


def simple_bit_unpack(v, b):
    n = _bits(b)
    acc = int.from_bytes(v, "little")
    return [(acc >> (n * i)) & ((1 << n) - 1) for i in range(256)]


def bit_unpack(v, a, b):
    n = _bits(a + b)
    acc = int.from_bytes(v, "little")
    return [(b - ((acc >> (n * i)) & ((1 << n) - 1))) % Q for i in range(256)]


def hint_bit_pack(h):
    y = bytearray(OMEGA + K)
    index = 0
    for i in range(K):
        for j in range(256):
            if h[i][j]:
                y[index] = j
                index += 1
        y[OMEGA + i] = index
    return bytes(y)


def hint_bit_unpack(y):
    h = [[0] * 256 for _ in range(K)]
    index = 0
    for i in range(K):
        if y[OMEGA + i] < index or y[OMEGA + i] > OMEGA:
            return None
        first = index
        while index < y[OMEGA + i]:
            if index > first and y[index - 1] >= y[index]:
                return None
            h[i][y[index]] = 1
            index += 1
    for i in range(index, OMEGA):
        if y[i] != 0:
            return None
    return h


def pk_encode(rho, t1):
    return rho + b"".join(simple_bit_pack(p, (1 << (_bits(Q - 1) - D)) - 1) for p in t1)


def pk_decode(pk):
    rho = pk[:32]
    t1 = [simple_bit_unpack(pk[32 + 320 * i:32 + 320 * (i + 1)], 1023) for i in range(K)]
    return rho, t1


def sk_encode(rho, key, tr, s1, s2, t0):
    out = rho + key + tr
    out += b"".join(bit_pack(p, ETA, ETA) for p in s1)
    out += b"".join(bit_pack(p, ETA, ETA) for p in s2)
    out += b"".join(bit_pack(p, (1 << (D - 1)) - 1, 1 << (D - 1)) for p in t0)
    return out


def sk_decode(sk):
    rho, key, tr = sk[:32], sk[32:64], sk[64:128]
    o = 128
    s1, s2, t0 = [], [], []
    for _ in range(L):
        s1.append(bit_unpack(sk[o:o + 128], ETA, ETA))
        o += 128
    for _ in range(K):
        s2.append(bit_unpack(sk[o:o + 128], ETA, ETA))
        o += 128
    for _ in range(K):
        t0.append(bit_unpack(sk[o:o + 416], (1 << (D - 1)) - 1, 1 << (D - 1)))
        o += 416
    return rho, key, tr, s1, s2, t0


def sig_encode(c_tilde, z, h):
    return c_tilde + b"".join(bit_pack(p, GAMMA1 - 1, GAMMA1) for p in z) + hint_bit_pack(h)


def sig_decode(sig):
    c_tilde = sig[:CT_LEN]
    o = CT_LEN
    z = []
    for _ in range(L):
        z.append(bit_unpack(sig[o:o + 640], GAMMA1 - 1, GAMMA1))
        o += 640
    return c_tilde, z, hint_bit_unpack(sig[o:])


def w1_encode(w1):
    return b"".join(simple_bit_pack(p, (Q - 1) // (2 * GAMMA2) - 1) for p in w1)


# --- sampling (Algorithms 29-34) -------------------------------------------------------------------

def sample_in_ball(rho):
    st = Stream(hashlib.shake_256, rho)
    s = st.read(8)
    h = int.from_bytes(s, "little")
    c = [0] * 256
    for i in range(256 - TAU, 256):
        j = st.read(1)[0]
        while j > i:
            j = st.read(1)[0]
        c[i] = c[j]
        c[j] = Q - 1 if (h >> (i + TAU - 256)) & 1 else 1
    return c


def rej_ntt_poly(seed):
    st = Stream(hashlib.shake_128, seed)
    a = []
    while len(a) < 256:
        b = st.read(3)
        z = b[0] | (b[1] << 8) | ((b[2] & 0x7F) << 16)
        if z < Q:
            a.append(z)
    return a


def rej_bounded_poly(seed):
    st = Stream(hashlib.shake_256, seed)
    a = []
    while len(a) < 256:
        z = st.read(1)[0]
        for half in (z & 15, z >> 4):
            if half < 9 and len(a) < 256:        # eta = 4
                a.append((4 - half) % Q)
    return a


def expand_a(rho):
    return [[rej_ntt_poly(rho + bytes([s, r])) for s in range(L)] for r in range(K)]


def expand_s(rho_p):
    s1 = [rej_bounded_poly(rho_p + r.to_bytes(2, "little")) for r in range(L)]
    s2 = [rej_bounded_poly(rho_p + (r + L).to_bytes(2, "little")) for r in range(K)]
    return s1, s2


def expand_mask(rho_pp, mu):
    c = 1 + _bits(GAMMA1 - 1)                   # 20
    return [bit_unpack(shake256(rho_pp + (mu + r).to_bytes(2, "little"), 32 * c), GAMMA1 - 1, GAMMA1)
            for r in range(L)]


# --- ML-DSA (Algorithms 6-8, 2-3) ------------------------------------------------------------------

def keygen_internal(xi):
    h = shake256(xi + bytes([K, L]), 128)
    rho, rho_p, key = h[:32], h[32:96], h[96:128]
    A = expand_a(rho)
    s1, s2 = expand_s(rho_p)
    t = [padd(ntt_inv(p), e) for p, e in zip(mat_vec_ntt(A, [ntt(x) for x in s1]), s2)]
    t1, t0 = [], []
    for p in t:
        pr = [power2round(c) for c in p]
        t1.append([x for x, _ in pr])
        t0.append([y % Q for _, y in pr])
    pk = pk_encode(rho, t1)
    tr = shake256(pk, 64)
    return pk, sk_encode(rho, key, tr, s1, s2, t0)


def sign_internal(sk, m_prime, rnd):
    rho, key, tr, s1, s2, t0 = sk_decode(sk)
    s1h, s2h, t0h = [ntt(p) for p in s1], [ntt(p) for p in s2], [ntt(p) for p in t0]
    A = expand_a(rho)
    mu = shake256(tr + m_prime, 64)
    rho_pp = shake256(key + rnd + mu, 64)
    kappa = 0
    while True:
        y = expand_mask(rho_pp, kappa)
        w = [ntt_inv(p) for p in mat_vec_ntt(A, [ntt(p) for p in y])]
        w1 = [[high_bits(c) for c in p] for p in w]
        c_tilde = shake256(mu + w1_encode(w1), CT_LEN)
        ch = ntt(sample_in_ball(c_tilde))
        cs1 = [ntt_inv(pmul(ch, p)) for p in s1h]
        cs2 = [ntt_inv(pmul(ch, p)) for p in s2h]
        z = [padd(a, b) for a, b in zip(y, cs1)]
        r0 = [[low_bits(c) for c in psub(a, b)] for a, b in zip(w, cs2)]
        kappa += L
        if inf_norm(z) >= GAMMA1 - BETA or max(abs(x) for p in r0 for x in p) >= GAMMA2 - BETA:
            continue
        ct0 = [ntt_inv(pmul(ch, p)) for p in t0h]
        h = [[make_hint((-a) % Q, (b - c + a) % Q) for a, b, c in zip(pa, pw, pc)]
             for pa, pw, pc in zip(ct0, w, cs2)]
        if inf_norm(ct0) >= GAMMA2 or sum(map(sum, h)) > OMEGA:
            continue
        return sig_encode(c_tilde, z, h)


def verify_internal(pk, m_prime, sig):
    if len(pk) != PK_LEN or len(sig) != SIG_LEN:
        return False
    rho, t1 = pk_decode(pk)
    c_tilde, z, h = sig_decode(sig)
    if h is None:
        return False
    A = expand_a(rho)
    tr = shake256(pk, 64)
    mu = shake256(tr + m_prime, 64)
    ch = ntt(sample_in_ball(c_tilde))
    az = mat_vec_ntt(A, [ntt(p) for p in z])
    ct1 = [pmul(ch, ntt([(c << D) % Q for c in p])) for p in t1]
    w_approx = [ntt_inv(psub(a, b)) for a, b in zip(az, ct1)]
    w1 = [[use_hint(hb, c) for hb, c in zip(ph, pw)] for ph, pw in zip(h, w_approx)]
    return inf_norm(z) < GAMMA1 - BETA and shake256(mu + w1_encode(w1), CT_LEN) == c_tilde


def sign(sk, msg, ctx, rnd=bytes(32)):
    """Algorithm 2 (pure ML-DSA with context; rnd = 32 zero bytes is the deterministic variant)."""
    assert len(ctx) <= 255
    return sign_internal(sk, bytes([0, len(ctx)]) + ctx + msg, rnd)


def verify(pk, msg, sig, ctx):
    """Algorithm 3."""
    if len(ctx) > 255:
        return False
    return verify_internal(pk, bytes([0, len(ctx)]) + ctx + msg, sig)
