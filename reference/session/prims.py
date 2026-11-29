"""Primitives of M1b §2.2, from well-known packages (see README) plus the X-Wing construction.

HKDF and HMAC are written from RFC 5869 / RFC 2104 on top of hashlib/hmac, so that the info string
is used exactly as given (no length prefix unless the caller adds one).
"""

import hashlib
import hmac as _hmac

import blake3 as _blake3
from cryptography.exceptions import InvalidTag
from cryptography.hazmat.primitives.asymmetric.x25519 import X25519PrivateKey, X25519PublicKey
from cryptography.hazmat.primitives.ciphers import Cipher, algorithms
from cryptography.hazmat.primitives.ciphers.aead import ChaCha20Poly1305

import mlkem


class NonContributory(Exception):
    pass


class AeadFail(Exception):
    pass


def u8(x):
    return x.to_bytes(1, "big")


def u16(x):
    return x.to_bytes(2, "big")


def u32(x):
    return x.to_bytes(4, "big")


def u64(x):
    return x.to_bytes(8, "big")


# --- X25519 (RFC 7748) ----------------------------------------------------------------------

def x25519(k, P):
    """X25519(k, P). An all-zero output raises NonContributory (M1b §2.2)."""
    priv = X25519PrivateKey.from_private_bytes(k)
    try:
        out = priv.exchange(X25519PublicKey.from_public_bytes(P))
    except ValueError:
        # OpenSSL refuses an all-zero shared secret.
        raise NonContributory()
    if out == bytes(32):
        raise NonContributory()
    return out


def x25519_base(k):
    return X25519PrivateKey.from_private_bytes(k).public_key().public_bytes_raw()


def x25519_raw(k, P):
    """X25519 without the contributory check (X-Wing has none, M0 §2.4)."""
    priv = X25519PrivateKey.from_private_bytes(k)
    try:
        return priv.exchange(X25519PublicKey.from_public_bytes(P))
    except ValueError:
        return bytes(32)


# --- hashes and KDFs ------------------------------------------------------------------------

def sha3_256(x):
    return hashlib.sha3_256(x).digest()


def blake3(x):
    return _blake3.blake3(x).digest()


def derive(label, material, L):
    """BLAKE3 derive-key mode, context = label (M0 §2.8)."""
    return _blake3.blake3(material, derive_key_context=label).digest(length=L)


def hmac_sha256(k, d):
    return _hmac.new(k, d, hashlib.sha256).digest()


def hkdf(salt, ikm, info, L):
    """HKDF-SHA-256, RFC 5869, info used as given."""
    if len(salt) == 0:
        salt = bytes(32)
    prk = hmac_sha256(salt, ikm)
    out = b""
    t = b""
    i = 1
    while len(out) < L:
        t = hmac_sha256(prk, t + info + bytes([i]))
        out += t
        i += 1
    return out[:L]


def kdf_m0(label, ikm, info, L):
    """M0 §2.8 `kdf`: salt = 32 zero bytes, info = u8(len(label)) || label || info."""
    lb = label.encode("ascii")
    return hkdf(bytes(32), ikm, u8(len(lb)) + lb + info, L)


# --- AEAD (RFC 8439) ------------------------------------------------------------------------

def aead_seal(k, n, ad, p):
    return ChaCha20Poly1305(k).encrypt(n, p, ad)


def aead_open(k, n, ad, c):
    try:
        return ChaCha20Poly1305(k).decrypt(n, c, ad)
    except InvalidTag:
        raise AeadFail()


# --- X-Wing, draft-connolly-cfrg-xwing-kem-11 (M0 §3) ---------------------------------------

XWING_LABEL = bytes.fromhex("5c2e2f2f5e5c")


class XWingKey:
    """An X-Wing secret key (32 B seed) with its expansion."""

    def __init__(self, seed):
        assert len(seed) == 32
        self.seed = seed
        expanded = hashlib.shake_256(seed).digest(96)
        self.ek_m, self.dk_m = mlkem.keygen_internal(expanded[0:32], expanded[32:64])
        self.sk_x = expanded[64:96]
        self.pk_x = x25519_base(self.sk_x)
        self.pk = self.ek_m + self.pk_x


def xw_x25519_pub(pk):
    return pk[1184:1216]


def xw_encaps(pk, eseed):
    pk_m, pk_x = pk[:1184], pk[1184:1216]
    ek_x = eseed[32:64]
    ct_x = x25519_base(ek_x)
    ss_x = x25519_raw(ek_x, pk_x)
    ss_m, ct_m = mlkem.encaps_internal(pk_m, eseed[0:32])
    ss = sha3_256(ss_m + ss_x + ct_x + pk_x + XWING_LABEL)
    return ct_m + ct_x, ss


def xw_decaps(key, ct):
    ct_m, ct_x = ct[:1088], ct[1088:1120]
    ss_m = mlkem.decaps_internal(key.dk_m, ct_m)
    ss_x = x25519_raw(key.sk_x, ct_x)
    return sha3_256(ss_m + ss_x + ct_x + key.pk_x + XWING_LABEL)


# --- deterministic generator (M1b §13.1) ----------------------------------------------------

class Drbg:
    """ChaCha20 keystream (RFC 8439 block function, zero nonce, counter from 0), byte by byte."""

    def __init__(self, seed, name):
        key = derive("hushpeer/v1/test/drbg", u64(seed) + name.encode("ascii"), 32)
        # cryptography's 16-byte ChaCha20 nonce is u32_le(counter) || 12-byte nonce.
        self._enc = Cipher(algorithms.ChaCha20(key, bytes(16)), mode=None).encryptor()
        self.drawn = 0

    def draw(self, n):
        self.drawn += n
        return self._enc.update(bytes(n))
