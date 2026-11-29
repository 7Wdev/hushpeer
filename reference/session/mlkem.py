"""ML-KEM-768 from FIPS 203 (August 2024), written for clarity, not speed.

Function names follow FIPS 203. The incremental split used by the ML-KEM Braid (M1b §2.2) is at
the end: `encaps1` returns the first 960 bytes of the ciphertext (c1) and the shared secret, which
depend only on rho, H(ek) and m; `encaps2` completes c2 from t-hat.
"""

import hashlib

Q = 3329
N = 256
K = 3
ETA1 = 2
ETA2 = 2
DU = 10
DV = 4

EK_LEN = 384 * K + 32          # 1184
DK_LEN = 768 * K + 96          # 2400
CT_LEN = 32 * (DU * K + DV)    # 1088
EK_VECTOR_LEN = 384 * K        # 1152
CT1_LEN = 32 * DU * K          # 960
CT2_LEN = 32 * DV              # 128


# --- hash functions (FIPS 203 §4.1) ---------------------------------------------------------

def H(s):
    return hashlib.sha3_256(s).digest()


def J(s):
    return hashlib.shake_256(s).digest(32)


def G(c):
    d = hashlib.sha3_512(c).digest()
    return d[:32], d[32:]


def PRF(eta, s, b):
    return hashlib.shake_256(s + bytes([b])).digest(64 * eta)


# --- bits and bytes (FIPS 203 §4.2.1) -------------------------------------------------------

def byte_encode(d, F):
    """ByteEncode_d: 256 integers of d bits each -> 32*d bytes (little-endian bit order)."""
    m = (1 << d) if d < 12 else Q
    acc = 0
    for i, a in enumerate(F):
        a %= m
        acc |= a << (i * d)
    return acc.to_bytes(32 * d, "little")


def byte_decode(d, B):
    assert len(B) == 32 * d
    m = (1 << d) if d < 12 else Q
    acc = int.from_bytes(B, "little")
    mask = (1 << d) - 1
    return [((acc >> (i * d)) & mask) % m for i in range(N)]


def compress(d, x):
    # round((2^d / q) * x) mod 2^d, with exact rational rounding (ties up)
    return ((x * (1 << d) * 2 + Q) // (2 * Q)) % (1 << d)


def decompress(d, y):
    return (y * Q * 2 + (1 << d)) // (2 << d)


# --- sampling (FIPS 203 §4.2.2) -------------------------------------------------------------

def sample_ntt(B):
    """Algorithm 7, SampleNTT: B is 34 bytes (rho || j || i)."""
    xof = hashlib.shake_128(B)
    # Pull a generous amount of output; extend if rejection sampling needs more.
    length = 840
    buf = xof.digest(length)
    a = []
    pos = 0
    while len(a) < N:
        if pos + 3 > len(buf):
            length *= 2
            buf = xof.digest(length)
        c0, c1, c2 = buf[pos], buf[pos + 1], buf[pos + 2]
        pos += 3
        d1 = c0 + 256 * (c1 % 16)
        d2 = (c1 // 16) + 16 * c2
        if d1 < Q:
            a.append(d1)
        if d2 < Q and len(a) < N:
            a.append(d2)
    return a


def sample_poly_cbd(eta, B):
    """Algorithm 8, SamplePolyCBD_eta: B is 64*eta bytes."""
    bits = int.from_bytes(B, "little")
    f = []
    for i in range(N):
        x = sum((bits >> (2 * i * eta + j)) & 1 for j in range(eta))
        y = sum((bits >> (2 * i * eta + eta + j)) & 1 for j in range(eta))
        f.append((x - y) % Q)
    return f


# --- NTT (FIPS 203 §4.3) --------------------------------------------------------------------

def _bitrev7(i):
    return int(format(i, "07b")[::-1], 2)


ZETAS = [pow(17, _bitrev7(i), Q) for i in range(128)]
GAMMAS = [pow(17, 2 * _bitrev7(i) + 1, Q) for i in range(128)]


def ntt(f):
    f = list(f)
    i = 1
    length = 128
    while length >= 2:
        for start in range(0, 256, 2 * length):
            zeta = ZETAS[i]
            i += 1
            for j in range(start, start + length):
                t = (zeta * f[j + length]) % Q
                f[j + length] = (f[j] - t) % Q
                f[j] = (f[j] + t) % Q
        length //= 2
    return f


def ntt_inv(f):
    f = list(f)
    i = 127
    length = 2
    while length <= 128:
        for start in range(0, 256, 2 * length):
            zeta = ZETAS[i]
            i -= 1
            for j in range(start, start + length):
                t = f[j]
                f[j] = (t + f[j + length]) % Q
                f[j + length] = (zeta * (f[j + length] - t)) % Q
        length *= 2
    return [(x * 3303) % Q for x in f]


def multiply_ntts(f, g):
    h = [0] * N
    for i in range(128):
        a0, a1, b0, b1 = f[2 * i], f[2 * i + 1], g[2 * i], g[2 * i + 1]
        gamma = GAMMAS[i]
        h[2 * i] = (a0 * b0 + a1 * b1 * gamma) % Q
        h[2 * i + 1] = (a0 * b1 + a1 * b0) % Q
    return h


def _add(f, g):
    return [(a + b) % Q for a, b in zip(f, g)]


def _sub(f, g):
    return [(a - b) % Q for a, b in zip(f, g)]


def _matrix(rho):
    """A-hat[i][j] = SampleNTT(rho || j || i)."""
    return [[sample_ntt(rho + bytes([j, i])) for j in range(K)] for i in range(K)]


# --- K-PKE (FIPS 203 §5) --------------------------------------------------------------------

def kpke_keygen(d):
    rho, sigma = G(d + bytes([K]))
    A = _matrix(rho)
    n = 0
    s = []
    for _ in range(K):
        s.append(sample_poly_cbd(ETA1, PRF(ETA1, sigma, n)))
        n += 1
    e = []
    for _ in range(K):
        e.append(sample_poly_cbd(ETA1, PRF(ETA1, sigma, n)))
        n += 1
    s_hat = [ntt(x) for x in s]
    e_hat = [ntt(x) for x in e]
    t_hat = []
    for i in range(K):
        acc = [0] * N
        for j in range(K):
            acc = _add(acc, multiply_ntts(A[i][j], s_hat[j]))
        t_hat.append(_add(acc, e_hat[i]))
    ek = b"".join(byte_encode(12, t) for t in t_hat) + rho
    dk = b"".join(byte_encode(12, s) for s in s_hat)
    return ek, dk


def _encrypt_parts(rho, t_hat_bytes, m, r):
    """K-PKE.Encrypt split: returns (c1, c2_function_inputs). c1 needs only rho and r."""
    A = _matrix(rho)
    n = 0
    y = []
    for _ in range(K):
        y.append(sample_poly_cbd(ETA1, PRF(ETA1, r, n)))
        n += 1
    e1 = []
    for _ in range(K):
        e1.append(sample_poly_cbd(ETA2, PRF(ETA2, r, n)))
        n += 1
    e2 = sample_poly_cbd(ETA2, PRF(ETA2, r, n))
    y_hat = [ntt(x) for x in y]
    u = []
    for i in range(K):
        acc = [0] * N
        for j in range(K):
            acc = _add(acc, multiply_ntts(A[j][i], y_hat[j]))  # A-transpose
        u.append(_add(ntt_inv(acc), e1[i]))
    c1 = b"".join(byte_encode(DU, [compress(DU, x) for x in ui]) for ui in u)
    return c1, (y_hat, e2)


def _encrypt_c2(t_hat_bytes, m, y_hat, e2):
    t_hat = [byte_decode(12, t_hat_bytes[384 * i:384 * (i + 1)]) for i in range(K)]
    mu = [decompress(1, b) for b in byte_decode(1, m)]
    acc = [0] * N
    for i in range(K):
        acc = _add(acc, multiply_ntts(t_hat[i], y_hat[i]))
    v = _add(_add(ntt_inv(acc), e2), mu)
    return byte_encode(DV, [compress(DV, x) for x in v])


def kpke_encrypt(ek, m, r):
    t_hat_bytes, rho = ek[:384 * K], ek[384 * K:]
    c1, (y_hat, e2) = _encrypt_parts(rho, t_hat_bytes, m, r)
    return c1 + _encrypt_c2(t_hat_bytes, m, y_hat, e2)


def kpke_decrypt(dk_pke, c):
    c1, c2 = c[:32 * DU * K], c[32 * DU * K:]
    u = [[decompress(DU, x) for x in byte_decode(DU, c1[32 * DU * i:32 * DU * (i + 1)])] for i in range(K)]
    v = [decompress(DV, x) for x in byte_decode(DV, c2)]
    s_hat = [byte_decode(12, dk_pke[384 * i:384 * (i + 1)]) for i in range(K)]
    acc = [0] * N
    for i in range(K):
        acc = _add(acc, multiply_ntts(s_hat[i], ntt(u[i])))
    w = _sub(v, ntt_inv(acc))
    return byte_encode(1, [compress(1, x) for x in w])


# --- ML-KEM internal (FIPS 203 §6) ----------------------------------------------------------

def keygen_internal(d, z):
    ek, dk_pke = kpke_keygen(d)
    dk = dk_pke + ek + H(ek) + z
    return ek, dk


def encaps_internal(ek, m):
    Kk, r = G(m + H(ek))
    c = kpke_encrypt(ek, m, r)
    return Kk, c


def decaps_internal(dk, c):
    dk_pke = dk[:384 * K]
    ek = dk[384 * K:768 * K + 32]
    h = dk[768 * K + 32:768 * K + 64]
    z = dk[768 * K + 64:768 * K + 96]
    m2 = kpke_decrypt(dk_pke, c)
    K2, r2 = G(m2 + h)
    K_bar = J(z + c)
    c2 = kpke_encrypt(ek, m2, r2)
    return K2 if c2 == c else K_bar


def ek_modulus_check(ek):
    """FIPS 203 §7.2 modulus check: every 12-bit coefficient of t-hat is below q."""
    t = ek[:384 * K]
    acc = int.from_bytes(t, "little")
    return all(((acc >> (12 * i)) & 0xFFF) < Q for i in range(N * K))


# --- incremental split (M1b §2.2) -----------------------------------------------------------

def encaps1(ek_seed, hek, m):
    """Returns (encaps_state, ct1, ss). ct1 and ss depend only on rho = ek_seed, hek and m."""
    Kk, r = G(m + hek)
    c1, (y_hat, e2) = _encrypt_parts(ek_seed, None, m, r)
    return (m, y_hat, e2), c1, Kk


def encaps2(encaps_state, ek_vector):
    m, y_hat, e2 = encaps_state
    return _encrypt_c2(ek_vector, m, y_hat, e2)


def decaps(dk, ct1, ct2):
    return decaps_internal(dk, ct1 + ct2)
