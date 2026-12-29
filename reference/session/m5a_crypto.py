"""Primitives for the M5a backup, beacon and reintroduction vectors that `cryptography` lacks.

- XChaCha20-Poly1305 (draft-irtf-cfrg-xchacha-03): HChaCha20 written here from §2.2, then the
  RFC 8439 AEAD of `cryptography` with the derived subkey and nonce `0x00000000 ‖ nonce[16..24]`.
- Ed25519 arithmetic from RFC 8032 §5.1 (pure Python, slow, for vectors only), and the key
  blinding of M0 §4.3 (Tor rend-spec-v3 A.2 with Hushpeer's `h`).

Self-checks: `python m5a_crypto.py` (the draft's HChaCha20 and AEAD vectors; unblinded signatures
and public keys equal those of `cryptography`'s Ed25519 for 20 seeds; blinded signatures verify
under the blinded key with `cryptography`'s verifier).
"""

import hashlib

from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey, Ed25519PublicKey
from cryptography.hazmat.primitives.serialization import Encoding, PublicFormat

import prims

# --- HChaCha20 and XChaCha20-Poly1305 ---------------------------------------------------------

M32 = 0xFFFFFFFF


def _rotl(x, n):
    return ((x << n) | (x >> (32 - n))) & M32


def _qr(s, a, b, c, d):
    s[a] = (s[a] + s[b]) & M32
    s[d] = _rotl(s[d] ^ s[a], 16)
    s[c] = (s[c] + s[d]) & M32
    s[b] = _rotl(s[b] ^ s[c], 12)
    s[a] = (s[a] + s[b]) & M32
    s[d] = _rotl(s[d] ^ s[a], 8)
    s[c] = (s[c] + s[d]) & M32
    s[b] = _rotl(s[b] ^ s[c], 7)


def hchacha20(key, nonce16):
    assert len(key) == 32 and len(nonce16) == 16
    s = [0x61707865, 0x3320646E, 0x79622D32, 0x6B206574]
    s += [int.from_bytes(key[4 * i:4 * i + 4], "little") for i in range(8)]
    s += [int.from_bytes(nonce16[4 * i:4 * i + 4], "little") for i in range(4)]
    for _ in range(10):
        _qr(s, 0, 4, 8, 12); _qr(s, 1, 5, 9, 13); _qr(s, 2, 6, 10, 14); _qr(s, 3, 7, 11, 15)
        _qr(s, 0, 5, 10, 15); _qr(s, 1, 6, 11, 12); _qr(s, 2, 7, 8, 13); _qr(s, 3, 4, 9, 14)
    return b"".join(w.to_bytes(4, "little") for w in s[0:4] + s[12:16])


def xchacha_seal(key, nonce24, ad, plain):
    assert len(nonce24) == 24
    return prims.aead_seal(hchacha20(key, nonce24[:16]), bytes(4) + nonce24[16:], ad, plain)


def xchacha_open(key, nonce24, ad, ct):
    return prims.aead_open(hchacha20(key, nonce24[:16]), bytes(4) + nonce24[16:], ad, ct)


# --- Ed25519 (RFC 8032 §5.1) ------------------------------------------------------------------

P = 2 ** 255 - 19
L = 2 ** 252 + 27742317777372353535851937790883648493
D = -121665 * pow(121666, P - 2, P) % P
SQRT_M1 = pow(2, (P - 1) // 4, P)
_GY = 4 * pow(5, P - 2, P) % P


def _recover_x(y, sign):
    if y >= P:
        return None
    x2 = (y * y - 1) * pow(D * y * y + 1, P - 2, P) % P
    if x2 == 0:
        return None if sign else 0
    x = pow(x2, (P + 3) // 8, P)
    if (x * x - x2) % P:
        x = x * SQRT_M1 % P
    if (x * x - x2) % P:
        return None
    if (x & 1) != sign:
        x = P - x
    return x


_GX = _recover_x(_GY, 0)
G = (_GX, _GY, 1, _GX * _GY % P)
ZERO = (0, 1, 1, 0)


def _add(p, q):
    a = (p[1] - p[0]) * (q[1] - q[0]) % P
    b = (p[1] + p[0]) * (q[1] + q[0]) % P
    c = 2 * p[3] * q[3] * D % P
    d = 2 * p[2] * q[2] % P
    e, f, g, h = b - a, d - c, d + c, b + a
    return (e * f % P, g * h % P, f * g % P, e * h % P)


def mul(s, p):
    q = ZERO
    while s > 0:
        if s & 1:
            q = _add(q, p)
        p = _add(p, p)
        s >>= 1
    return q


def encode(p):
    zi = pow(p[2], P - 2, P)
    x, y = p[0] * zi % P, p[1] * zi % P
    return (y | ((x & 1) << 255)).to_bytes(32, "little")


def decode(b):
    assert len(b) == 32
    y = int.from_bytes(b, "little")
    sign = y >> 255
    y &= (1 << 255) - 1
    x = _recover_x(y, sign)
    if x is None:
        raise ValueError("not a point")
    return (x, y, 1, x * y % P)


def _eq(p, q):
    return (p[0] * q[2] - q[0] * p[2]) % P == 0 and (p[1] * q[2] - q[1] * p[2]) % P == 0


def torsion_free(p):
    return _eq(mul(L, p), ZERO)


def expand(seed):
    """RFC 8032 §5.1.5: (a, RH) from a 32 B seed; a clamped, as an integer."""
    h = hashlib.sha512(seed).digest()
    a = bytearray(h[:32])
    a[0] &= 248
    a[31] &= 127
    a[31] |= 64
    return int.from_bytes(a, "little"), h[32:]


def public_key(seed):
    a, _ = expand(seed)
    return encode(mul(a, G))


def sign_expanded(a, rh, pub, msg):
    """RFC 8032 §5.1.6 with an expanded key: r = SHA-512(RH ‖ M) mod L."""
    r = int.from_bytes(hashlib.sha512(rh + msg).digest(), "little") % L
    R = encode(mul(r, G))
    k = int.from_bytes(hashlib.sha512(R + pub + msg).digest(), "little") % L
    return R + ((r + k * a) % L).to_bytes(32, "little")


TOR_BLIND_STRING = b"Derive temporary signing key hash input"


def clamp_h(h_raw):
    """M0 §4.3: h[0] &= 248; h[31] &= 63; h[31] |= 64; s_h little-endian mod L."""
    h = bytearray(h_raw)
    h[0] &= 248
    h[31] &= 63
    h[31] |= 64
    return bytes(h), int.from_bytes(h, "little") % L


def blind_public(pub, s_h):
    p = decode(pub)
    if not torsion_free(p):
        raise ValueError("not torsion-free")
    return encode(mul(s_h, p))


def blind_secret(seed, s_h):
    """(a', RH') = (s_h · a mod L, SHA-512(Tor's string ‖ RH)[0..32])."""
    a, rh = expand(seed)
    return s_h * a % L, hashlib.sha512(TOR_BLIND_STRING + rh).digest()[:32]


# --- self-checks ------------------------------------------------------------------------------

def _selfcheck():
    k = bytes(range(32))
    n = bytes.fromhex("000000090000004a0000000031415927")
    assert hchacha20(k, n).hex() == "82413b4227b27bfed30e42508a877d73a0f9e4d58a74a853c12ec41326d3ecdc"
    pt = bytes.fromhex(
        "4c616469657320616e642047656e746c656d656e206f662074686520636c6173"
        "73206f66202739393a204966204920636f756c64206f6666657220796f75206f"
        "6e6c79206f6e652074697020666f7220746865206675747572652c2073756e73"
        "637265656e20776f756c642062652069742e")
    ct = bytes.fromhex(
        "bd6d179d3e83d43b9576579493c0e939572a1700252bfaccbed2902c21396cbb"
        "731c7f1b0b4aa6440bf3a82f4eda7e39ae64c6708c54c216cb96b72e1213b452"
        "2f8c9ba40db5d945b11b69b982c1bb9e3f3fac2bc369488f76b2383565d3fff9"
        "21f9664c97637da9768812f615c68b13b52e") + bytes.fromhex("c0875924c1c7987947deafd8780acf49")
    key = bytes(range(0x80, 0xa0))
    iv = bytes(range(0x40, 0x58))
    ad = bytes.fromhex("50515253c0c1c2c3c4c5c6c7")
    assert xchacha_seal(key, iv, ad, pt) == ct
    assert xchacha_open(key, iv, ad, ct) == pt
    print("ok   XChaCha20-Poly1305: draft-irtf-cfrg-xchacha-03 §2.2.1 and A.3.1")
    for i in range(20):
        seed = prims.derive("hushpeer/v1/test/drbg", b"m5a-ed25519|" + bytes([i]), 32)
        msg = prims.derive("hushpeer/v1/test/drbg", b"m5a-msg|" + bytes([i]), 40 + i)
        sk = Ed25519PrivateKey.from_private_bytes(seed)
        pub = sk.public_key().public_bytes(Encoding.Raw, PublicFormat.Raw)
        assert public_key(seed) == pub
        a, rh = expand(seed)
        assert sign_expanded(a, rh, pub, msg) == sk.sign(msg)
        _, s_h = clamp_h(prims.derive("hushpeer/v1/test/drbg", b"m5a-h|" + bytes([i]), 32))
        bpub = blind_public(pub, s_h)
        ba, brh = blind_secret(seed, s_h)
        assert encode(mul(ba, G)) == bpub
        sig = sign_expanded(ba, brh, bpub, msg)
        Ed25519PublicKey.from_public_bytes(bpub).verify(sig, msg)
    print("ok   Ed25519: 20 seeds equal cryptography's keys and signatures; blinded ones verify")


if __name__ == "__main__":
    _selfcheck()
