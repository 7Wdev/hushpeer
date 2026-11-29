"""Reed-Solomon pieces over GF(2^16), M1b §5.4 (Braid §2.2, §3.5-3.6).

Field: polynomial x^16 + x^12 + x^3 + x + 1 (0x1100B). A message of L bytes has k = ceil(L/32)
source pieces of 16 big-endian u16 symbols. Column j is the polynomial P_j of degree < k with
P_j(i) = symbol j of source piece i (i = 0..k-1); piece m carries P_j(m) for all j.
"""

POLY = 0x1100B
PIECE = 32


def _clmul_mod(a, b):
    r = 0
    while b:
        if b & 1:
            r ^= a
        b >>= 1
        a <<= 1
        if a & 0x10000:
            a ^= POLY
    return r


def _build_tables():
    # find a generator (the reduction polynomial need not make x primitive)
    for g in range(2, 1 << 16):
        exp = [0] * (2 * 65535)
        log = [0] * 65536
        x = 1
        seen_one_early = False
        for i in range(65535):
            exp[i] = x
            log[x] = i
            x = _clmul_mod(x, g)
            if x == 1 and i < 65534:
                seen_one_early = True
                break
        if not seen_one_early and x == 1:
            for i in range(65535, 2 * 65535):
                exp[i] = exp[i - 65535]
            return g, exp, log
    raise RuntimeError("no generator")


GEN, EXP, LOG = _build_tables()


def mul(a, b):
    if a == 0 or b == 0:
        return 0
    return EXP[LOG[a] + LOG[b]]


def inv(a):
    assert a != 0
    return EXP[65535 - LOG[a]]


def _lagrange_coeffs(xs, x):
    """Coefficients c_i with P(x) = sum c_i * P(xs[i]) for any P of degree < len(xs)."""
    if x in xs:
        return [1 if xi == x else 0 for xi in xs]
    # numerator: prod_l (x - x_l); per i divide by (x - x_i) and by prod_{l != i} (x_i - x_l)
    cs = []
    for i, xi in enumerate(xs):
        num = 1
        den = 1
        for l, xl in enumerate(xs):
            if l == i:
                continue
            num = mul(num, x ^ xl)
            den = mul(den, xi ^ xl)
        cs.append(mul(num, inv(den)))
    return cs


def _symbols(piece):
    return [int.from_bytes(piece[2 * j:2 * j + 2], "big") for j in range(16)]


def _piece(symbols):
    return b"".join(s.to_bytes(2, "big") for s in symbols)


def _combine(cs, pieces_syms):
    out = [0] * 16
    for c, syms in zip(cs, pieces_syms):
        if c == 0:
            continue
        for j in range(16):
            if syms[j]:
                out[j] ^= mul(c, syms[j])
    return out


class Encoder:
    def __init__(self, data, next_index=0):
        self.data = bytes(data)
        self.L = len(data)
        self.k = (self.L + PIECE - 1) // PIECE
        padded = self.data.ljust(self.k * PIECE, b"\0")
        self.src = [padded[PIECE * i:PIECE * (i + 1)] for i in range(self.k)]
        self.src_syms = [_symbols(p) for p in self.src]
        self.next = next_index

    def piece(self, m):
        if m < self.k:
            return self.src[m]
        cs = _lagrange_coeffs(list(range(self.k)), m)
        return _piece(_combine(cs, self.src_syms))

    def next_pieces(self, n):
        """Pieces start .. start+n-1 (indices wrap from 65535 to 0); returns (start, [pieces])."""
        start = self.next
        out = []
        for _ in range(n):
            out.append(self.piece(self.next))
            self.next = (self.next + 1) & 0xFFFF
        return start, out


class Decoder:
    def __init__(self, L):
        self.L = L
        self.k = (L + PIECE - 1) // PIECE
        self.pieces = {}  # index -> piece, insertion ordered

    def add(self, index, piece):
        if index in self.pieces:
            return  # a piece whose index the decoder already holds is ignored
        self.pieces[index] = bytes(piece)

    def complete(self):
        return len(self.pieces) >= self.k

    def message(self):
        assert self.complete()
        xs = list(self.pieces.keys())[: self.k]
        syms = [_symbols(self.pieces[x]) for x in xs]
        out = b""
        for i in range(self.k):
            if i in self.pieces:
                out += self.pieces[i]
            else:
                out += _piece(_combine(_lagrange_coeffs(xs, i), syms))
        return out[: self.L]
