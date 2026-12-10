"""The AIK triple signature of suite 0x02 (M4c spec D2, D5; normative S7 §9.5).

AIK keys from root_seed:
  ed_seed (32) ‖ mldsa_xi (32) = DERIVE("hushpeer/v1/identity/aik", root_seed, 64)   (M1a §4)
  SK.seed ‖ SK.prf ‖ PK.seed (16 each) = DERIVE("hushpeer/v1/identity/aik-slh", root_seed, 48)
aik_pub    = ed (32) ‖ mldsa (1952) ‖ slh (32)          2 016 B
account_id = BLAKE3(0x02 ‖ aik_pub)
M'         = u8(len(label)) ‖ label ‖ aik_pub ‖ msg
signature  = Ed25519(M') (64) ‖ ML-DSA-65(M', ctx = label, rnd 32) (3309)
             ‖ SLH-DSA-SHA2-128s(M', ctx = label, addrnd 16) (7856)          11 229 B
Draws, in order: rnd 32, then addrnd 16. Verify: all three must verify, exact length.
"""

from cryptography.exceptions import InvalidSignature
from cryptography.hazmat.primitives.asymmetric.ed25519 import Ed25519PrivateKey, Ed25519PublicKey

import mldsa
import prims
import slhdsa

ACCOUNT_AIK = "hushpeer/v1/identity/aik"
ACCOUNT_AIK_SLH = "hushpeer/v1/identity/aik-slh"
SUITE = 0x02
SIG_LEN = 64 + mldsa.SIG_LEN + slhdsa.SIG_LEN        # 11 229
PUB_LEN = 32 + mldsa.PK_LEN + slhdsa.PK_LEN         # 2 016


class Aik:
    def __init__(self, root_seed):
        k = prims.derive(ACCOUNT_AIK, root_seed, 64)
        self.ed = Ed25519PrivateKey.from_private_bytes(k[:32])
        self.mldsa_pk, self.mldsa_sk = mldsa.keygen_internal(k[32:64])
        s = prims.derive(ACCOUNT_AIK_SLH, root_seed, 48)
        self.slh_sk, self.slh_pk = slhdsa.keygen_internal(s[:16], s[16:32], s[32:48])
        self.pub = self.ed.public_key().public_bytes_raw() + self.mldsa_pk + self.slh_pk
        assert len(self.pub) == PUB_LEN
        self.account_id = prims.blake3(bytes([SUITE]) + self.pub)

    def sign(self, label, msg, rnd, addrnd):
        lb = label.encode("ascii")
        m = bytes([len(lb)]) + lb + self.pub + msg
        sig = (self.ed.sign(m) + mldsa.sign(self.mldsa_sk, m, lb, rnd)
               + slhdsa.sign(m, lb, self.slh_sk, addrnd))
        assert len(sig) == SIG_LEN
        return sig


def verify(aik_pub, label, msg, sig):
    """All three must verify; any other length fails. Every check is computed."""
    if len(aik_pub) != PUB_LEN or len(sig) != SIG_LEN:
        return False
    lb = label.encode("ascii")
    m = bytes([len(lb)]) + lb + aik_pub + msg
    ed_pk, ml_pk, slh_pk = aik_pub[:32], aik_pub[32:32 + mldsa.PK_LEN], aik_pub[32 + mldsa.PK_LEN:]
    s_ed, s_ml, s_slh = sig[:64], sig[64:64 + mldsa.SIG_LEN], sig[64 + mldsa.SIG_LEN:]
    try:
        Ed25519PublicKey.from_public_bytes(ed_pk).verify(s_ed, m)
        ok_ed = True
    except (InvalidSignature, ValueError):
        ok_ed = False
    ok_ml = mldsa.verify(ml_pk, m, s_ml, lb)
    ok_slh = slhdsa.verify(m, s_slh, lb, slh_pk)
    return ok_ed and ok_ml and ok_slh
