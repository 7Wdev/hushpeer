"""SLH-DSA-SHA2-128s, FIPS 205 (August 2024), written for clarity (test reference only).

Only the parameter set the AIK uses (M4c spec D2, S7 §9.5): n = 16, h = 63, d = 7, h' = 9, a = 12,
k = 14, lg_w = 4, m = 30. Algorithm numbers refer to FIPS 205. The SHA2 instantiation for
security category 1 (FIPS 205 §11.2.1): PRF, F, H and T_l are SHA-256 over
PK.seed ‖ toByte(0, 64 − n) ‖ ADRSc ‖ ..., truncated to n; H_msg is MGF1-SHA-256 and PRF_msg is
HMAC-SHA-256. Since PK.seed ‖ 0^48 is exactly one SHA-256 block, its state is computed once per
key and copied for every call (same output, much faster).
"""

import hashlib
import hmac

N, H, D, HP, A, K, LG_W, M = 16, 63, 7, 9, 12, 14, 4, 30
W = 1 << LG_W
LEN1 = (8 * N + LG_W - 1) // LG_W               # 32
LEN2 = 3                                        # floor(log2(LEN1 (W-1)) / LG_W) + 1
LEN = LEN1 + LEN2                               # 35
SIG_LEN = N + K * (A + 1) * N + (H + D * LEN) * N   # 7856
PK_LEN = 2 * N
SK_LEN = 4 * N

WOTS_HASH, WOTS_PK, TREE, FORS_TREE, FORS_ROOTS, WOTS_PRF, FORS_PRF = range(7)


# --- ADRS (FIPS 205 §4.2) and its 22-byte compressed form (§11.2) ---------------------------------

class Adrs:
    def __init__(self):
        self.b = bytearray(32)

    def copy(self):
        a = Adrs()
        a.b[:] = self.b
        return a

    def _set(self, off, length, v):
        self.b[off:off + length] = v.to_bytes(length, "big")

    def _get(self, off, length):
        return int.from_bytes(self.b[off:off + length], "big")

    def set_layer(self, v): self._set(0, 4, v)
    def set_tree(self, v): self._set(4, 12, v)

    def set_type_and_clear(self, t):
        self._set(16, 4, t)
        self.b[20:32] = bytes(12)

    def set_key_pair(self, v): self._set(20, 4, v)
    def get_key_pair(self): return self._get(20, 4)
    def set_chain(self, v): self._set(24, 4, v)
    def set_tree_height(self, v): self._set(24, 4, v)
    def set_hash(self, v): self._set(28, 4, v)
    def set_tree_index(self, v): self._set(28, 4, v)
    def get_tree_index(self): return self._get(28, 4)

    def compressed(self):
        b = self.b
        return bytes(b[3:4]) + bytes(b[8:16]) + bytes(b[19:20]) + bytes(b[20:32])


class Ctx:
    """Per-key hashing context: the SHA-256 state after PK.seed ‖ 0^48."""

    def __init__(self, pk_seed, sk_seed=None):
        self.pk_seed = pk_seed
        self.sk_seed = sk_seed
        self.base = hashlib.sha256(pk_seed + bytes(64 - N))

    def _h(self, adrs, data):
        h = self.base.copy()
        h.update(adrs.compressed())
        h.update(data)
        return h.digest()[:N]

    def prf(self, adrs):
        return self._h(adrs, self.sk_seed)

    def f(self, adrs, m):
        return self._h(adrs, m)

    def hh(self, adrs, m):
        return self._h(adrs, m)

    def t(self, adrs, m):
        return self._h(adrs, m)


def h_msg(r, pk_seed, pk_root, msg):
    seed = r + pk_seed + hashlib.sha256(r + pk_seed + pk_root + msg).digest()
    out = b""
    c = 0
    while len(out) < M:
        out += hashlib.sha256(seed + c.to_bytes(4, "big")).digest()
        c += 1
    return out[:M]


def prf_msg(sk_prf, opt_rand, msg):
    return hmac.new(sk_prf, opt_rand + msg, hashlib.sha256).digest()[:N]


def base_2b(x, b, out_len):
    """Algorithm 4."""
    out = []
    i = bits = total = 0
    for _ in range(out_len):
        while bits < b:
            total = (total << 8) | x[i]
            i += 1
            bits += 8
        bits -= b
        out.append((total >> bits) & ((1 << b) - 1))
    return out


# --- WOTS+ (Algorithms 5-8) -------------------------------------------------------------------------

def chain(ctx, x, i, s, adrs):
    tmp = x
    for j in range(i, i + s):
        adrs.set_hash(j)
        tmp = ctx.f(adrs, tmp)
    return tmp


def _wots_digits(msg):
    digits = base_2b(msg, LG_W, LEN1)
    csum = sum(W - 1 - d for d in digits)
    csum <<= (8 - ((LEN2 * LG_W) % 8)) % 8
    return digits + base_2b(csum.to_bytes((LEN2 * LG_W + 7) // 8, "big"), LG_W, LEN2)


def _wots_sk(ctx, adrs, i):
    sk_adrs = adrs.copy()
    sk_adrs.set_type_and_clear(WOTS_PRF)
    sk_adrs.set_key_pair(adrs.get_key_pair())
    sk_adrs.set_chain(i)
    return ctx.prf(sk_adrs)


def _wots_pk_compress(ctx, adrs, tmp):
    pk_adrs = adrs.copy()
    pk_adrs.set_type_and_clear(WOTS_PK)
    pk_adrs.set_key_pair(adrs.get_key_pair())
    return ctx.t(pk_adrs, b"".join(tmp))


def wots_pkgen(ctx, adrs):
    tmp = []
    for i in range(LEN):
        sk = _wots_sk(ctx, adrs, i)
        adrs.set_chain(i)
        tmp.append(chain(ctx, sk, 0, W - 1, adrs))
    return _wots_pk_compress(ctx, adrs, tmp)


def wots_sign(ctx, msg, adrs):
    sig = []
    for i, d in enumerate(_wots_digits(msg)):
        sk = _wots_sk(ctx, adrs, i)
        adrs.set_chain(i)
        sig.append(chain(ctx, sk, 0, d, adrs))
    return b"".join(sig)


def wots_pk_from_sig(ctx, sig, msg, adrs):
    tmp = []
    for i, d in enumerate(_wots_digits(msg)):
        adrs.set_chain(i)
        tmp.append(chain(ctx, sig[i * N:(i + 1) * N], d, W - 1 - d, adrs))
    return _wots_pk_compress(ctx, adrs, tmp)


# --- XMSS (Algorithms 9-11) --------------------------------------------------------------------------

def xmss_node(ctx, i, z, adrs):
    if z == 0:
        adrs.set_type_and_clear(WOTS_HASH)
        adrs.set_key_pair(i)
        return wots_pkgen(ctx, adrs)
    l = xmss_node(ctx, 2 * i, z - 1, adrs)
    r = xmss_node(ctx, 2 * i + 1, z - 1, adrs)
    adrs.set_type_and_clear(TREE)
    adrs.set_tree_height(z)
    adrs.set_tree_index(i)
    return ctx.hh(adrs, l + r)


def _xmss_tree(ctx, adrs):
    """All nodes of one XMSS tree: levels[z][i] (same values as xmss_node, computed once)."""
    leaves = []
    for i in range(1 << HP):
        adrs.set_type_and_clear(WOTS_HASH)
        adrs.set_key_pair(i)
        leaves.append(wots_pkgen(ctx, adrs))
    levels = [leaves]
    for z in range(1, HP + 1):
        prev = levels[-1]
        cur = []
        for i in range(len(prev) // 2):
            adrs.set_type_and_clear(TREE)
            adrs.set_tree_height(z)
            adrs.set_tree_index(i)
            cur.append(ctx.hh(adrs, prev[2 * i] + prev[2 * i + 1]))
        levels.append(cur)
    return levels


def xmss_sign(ctx, msg, idx, adrs):
    levels = _xmss_tree(ctx, adrs)
    auth = b"".join(levels[j][(idx >> j) ^ 1] for j in range(HP))
    adrs.set_type_and_clear(WOTS_HASH)
    adrs.set_key_pair(idx)
    return wots_sign(ctx, msg, adrs) + auth


def xmss_pk_from_sig(ctx, idx, sig, msg, adrs):
    adrs.set_type_and_clear(WOTS_HASH)
    adrs.set_key_pair(idx)
    node = wots_pk_from_sig(ctx, sig[:LEN * N], msg, adrs)
    auth = sig[LEN * N:]
    adrs.set_type_and_clear(TREE)
    adrs.set_tree_index(idx)
    for k in range(HP):
        adrs.set_tree_height(k + 1)
        a = auth[k * N:(k + 1) * N]
        if (idx >> k) % 2 == 0:
            adrs.set_tree_index(adrs.get_tree_index() // 2)
            node = ctx.hh(adrs, node + a)
        else:
            adrs.set_tree_index((adrs.get_tree_index() - 1) // 2)
            node = ctx.hh(adrs, a + node)
    return node


# --- hypertree (Algorithms 12-13) --------------------------------------------------------------------

XMSS_SIG = (HP + LEN) * N


def ht_sign(ctx, msg, idx_tree, idx_leaf):
    adrs = Adrs()
    adrs.set_tree(idx_tree)
    s = xmss_sign(ctx, msg, idx_leaf, adrs)
    out = s
    root = xmss_pk_from_sig(ctx, idx_leaf, s, msg, adrs)
    for j in range(1, D):
        idx_leaf = idx_tree % (1 << HP)
        idx_tree >>= HP
        adrs.set_layer(j)
        adrs.set_tree(idx_tree)
        s = xmss_sign(ctx, root, idx_leaf, adrs)
        out += s
        if j < D - 1:
            root = xmss_pk_from_sig(ctx, idx_leaf, s, root, adrs)
    return out


def ht_verify(ctx, msg, sig, idx_tree, idx_leaf, pk_root):
    adrs = Adrs()
    adrs.set_tree(idx_tree)
    node = xmss_pk_from_sig(ctx, idx_leaf, sig[:XMSS_SIG], msg, adrs)
    for j in range(1, D):
        idx_leaf = idx_tree % (1 << HP)
        idx_tree >>= HP
        adrs.set_layer(j)
        adrs.set_tree(idx_tree)
        node = xmss_pk_from_sig(ctx, idx_leaf, sig[j * XMSS_SIG:(j + 1) * XMSS_SIG], node, adrs)
    return node == pk_root


# --- FORS (Algorithms 14-17) -------------------------------------------------------------------------

def fors_sk(ctx, adrs, idx):
    sk_adrs = adrs.copy()
    sk_adrs.set_type_and_clear(FORS_PRF)
    sk_adrs.set_key_pair(adrs.get_key_pair())
    sk_adrs.set_tree_index(idx)
    return ctx.prf(sk_adrs)


def fors_node(ctx, i, z, adrs):
    if z == 0:
        sk = fors_sk(ctx, adrs, i)
        adrs.set_tree_height(0)
        adrs.set_tree_index(i)
        return ctx.f(adrs, sk)
    l = fors_node(ctx, 2 * i, z - 1, adrs)
    r = fors_node(ctx, 2 * i + 1, z - 1, adrs)
    adrs.set_tree_height(z)
    adrs.set_tree_index(i)
    return ctx.hh(adrs, l + r)


def _fors_tree(ctx, adrs, t):
    """All nodes of FORS tree t: levels[z][j] = fors_node(t 2^(a-z) + j, z)."""
    leaves = []
    for j in range(1 << A):
        i = (t << A) + j
        sk = fors_sk(ctx, adrs, i)
        adrs.set_tree_height(0)
        adrs.set_tree_index(i)
        leaves.append(ctx.f(adrs, sk))
    levels = [leaves]
    for z in range(1, A + 1):
        prev = levels[-1]
        cur = []
        for j in range(len(prev) // 2):
            adrs.set_tree_height(z)
            adrs.set_tree_index((t << (A - z)) + j)
            cur.append(ctx.hh(adrs, prev[2 * j] + prev[2 * j + 1]))
        levels.append(cur)
    return levels


def fors_sign(ctx, md, adrs):
    out = b""
    for t, idx in enumerate(base_2b(md, A, K)):
        out += fors_sk(ctx, adrs, (t << A) + idx)
        levels = _fors_tree(ctx, adrs, t)
        out += b"".join(levels[j][(idx >> j) ^ 1] for j in range(A))
    return out


def fors_pk_from_sig(ctx, sig, md, adrs):
    roots = []
    for t, idx in enumerate(base_2b(md, A, K)):
        part = sig[t * (A + 1) * N:(t + 1) * (A + 1) * N]
        sk, auth = part[:N], part[N:]
        adrs.set_tree_height(0)
        adrs.set_tree_index((t << A) + idx)
        node = ctx.f(adrs, sk)
        for j in range(A):
            adrs.set_tree_height(j + 1)
            a = auth[j * N:(j + 1) * N]
            if (idx >> j) % 2 == 0:
                adrs.set_tree_index(adrs.get_tree_index() // 2)
                node = ctx.hh(adrs, node + a)
            else:
                adrs.set_tree_index((adrs.get_tree_index() - 1) // 2)
                node = ctx.hh(adrs, a + node)
        roots.append(node)
    pk_adrs = adrs.copy()
    pk_adrs.set_type_and_clear(FORS_ROOTS)
    pk_adrs.set_key_pair(adrs.get_key_pair())
    return ctx.t(pk_adrs, b"".join(roots))


# --- SLH-DSA (Algorithms 18-20, 22, 24) ----------------------------------------------------------------

FORS_SIG = K * (A + 1) * N


def keygen_internal(sk_seed, sk_prf, pk_seed):
    """Algorithm 18. Returns (sk 64, pk 32)."""
    ctx = Ctx(pk_seed, sk_seed)
    adrs = Adrs()
    adrs.set_layer(D - 1)
    root = _xmss_tree(ctx, adrs)[HP][0]
    return sk_seed + sk_prf + pk_seed + root, pk_seed + root


def _digest_split(digest):
    md = digest[:(K * A + 7) // 8]
    t_len = (H - H // D + 7) // 8
    l_len = (H // D + 7) // 8
    o = (K * A + 7) // 8
    idx_tree = int.from_bytes(digest[o:o + t_len], "big") % (1 << (H - H // D))
    idx_leaf = int.from_bytes(digest[o + t_len:o + t_len + l_len], "big") % (1 << (H // D))
    return md, idx_tree, idx_leaf


def sign_internal(msg, sk, addrnd=None):
    """Algorithm 19. `addrnd` None = deterministic (opt_rand = PK.seed)."""
    sk_seed, sk_prf, pk_seed, pk_root = sk[:N], sk[N:2 * N], sk[2 * N:3 * N], sk[3 * N:]
    ctx = Ctx(pk_seed, sk_seed)
    opt_rand = pk_seed if addrnd is None else addrnd
    r = prf_msg(sk_prf, opt_rand, msg)
    md, idx_tree, idx_leaf = _digest_split(h_msg(r, pk_seed, pk_root, msg))
    adrs = Adrs()
    adrs.set_tree(idx_tree)
    adrs.set_type_and_clear(FORS_TREE)
    adrs.set_key_pair(idx_leaf)
    sig_fors = fors_sign(ctx, md, adrs)
    pk_fors = fors_pk_from_sig(ctx, sig_fors, md, adrs)
    return r + sig_fors + ht_sign(ctx, pk_fors, idx_tree, idx_leaf)


def verify_internal(msg, sig, pk):
    """Algorithm 20."""
    if len(sig) != SIG_LEN or len(pk) != PK_LEN:
        return False
    pk_seed, pk_root = pk[:N], pk[N:]
    ctx = Ctx(pk_seed)
    r, sig_fors, sig_ht = sig[:N], sig[N:N + FORS_SIG], sig[N + FORS_SIG:]
    md, idx_tree, idx_leaf = _digest_split(h_msg(r, pk_seed, pk_root, msg))
    adrs = Adrs()
    adrs.set_tree(idx_tree)
    adrs.set_type_and_clear(FORS_TREE)
    adrs.set_key_pair(idx_leaf)
    pk_fors = fors_pk_from_sig(ctx, sig_fors, md, adrs)
    return ht_verify(ctx, pk_fors, sig_ht, idx_tree, idx_leaf, pk_root)


def sign(msg, ctx_str, sk, addrnd=None):
    """Algorithm 22 (pure SLH-DSA with context)."""
    assert len(ctx_str) <= 255
    return sign_internal(bytes([0, len(ctx_str)]) + ctx_str + msg, sk, addrnd)


def verify(msg, sig, ctx_str, pk):
    """Algorithm 24."""
    if len(ctx_str) > 255:
        return False
    return verify_internal(bytes([0, len(ctx_str)]) + ctx_str + msg, sig, pk)
