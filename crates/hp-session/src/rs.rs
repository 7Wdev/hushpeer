//! Reed-Solomon pieces over GF(2¹⁶) (M1b §5.4; step-0 answer A6). Systematic: piece `i < k` is
//! source piece `i`; piece `m` is the evaluation at `m` of the column polynomials. Any `k`
//! distinct pieces reconstruct the message. All coded data is public, so nothing here is
//! constant-time.

use hp_wire::consts::PQ_PIECE_LEN;

/// Reduction polynomial x¹⁶ + x¹² + x³ + x + 1.
const POLY: u32 = 0x1100B;
const COLS: usize = PQ_PIECE_LEN / 2;

pub type Piece = [u8; PQ_PIECE_LEN];

pub fn gf_mul(a: u16, b: u16) -> u16 {
    let (mut a, mut b) = (u32::from(a), u32::from(b));
    let mut r = 0u32;
    while b != 0 {
        if b & 1 != 0 {
            r ^= a;
        }
        b >>= 1;
        a <<= 1;
        if a & 0x1_0000 != 0 {
            a ^= POLY;
        }
    }
    r as u16
}

/// Inverse by exponentiation: a^(2¹⁶ − 2). `a` must be non-zero.
pub fn gf_inv(a: u16) -> u16 {
    let mut result = 1u16;
    let mut base = a;
    let mut e: u32 = 0xFFFE;
    while e != 0 {
        if e & 1 != 0 {
            result = gf_mul(result, base);
        }
        base = gf_mul(base, base);
        e >>= 1;
    }
    result
}

fn symbols(p: &Piece) -> [u16; COLS] {
    let mut s = [0u16; COLS];
    for (j, v) in s.iter_mut().enumerate() {
        *v = u16::from_be_bytes([p[2 * j], p[2 * j + 1]]);
    }
    s
}

fn from_symbols(s: &[u16; COLS]) -> Piece {
    let mut p = [0u8; PQ_PIECE_LEN];
    for (j, v) in s.iter().enumerate() {
        p[2 * j..2 * j + 2].copy_from_slice(&v.to_be_bytes());
    }
    p
}

/// Number of source pieces of an `len`-byte message.
pub fn source_count(len: usize) -> usize {
    len.div_ceil(PQ_PIECE_LEN)
}

/// Evaluates at `x` the polynomial through `(xs[i], ys[i])` (Lagrange), per column.
fn interpolate(xs: &[u16], ys: &[[u16; COLS]], x: u16) -> [u16; COLS] {
    let mut out = [0u16; COLS];
    for i in 0..xs.len() {
        // L_i(x) = Π_{m≠i} (x − x_m) / (x_i − x_m); subtraction is XOR.
        let mut num = 1u16;
        let mut den = 1u16;
        for m in 0..xs.len() {
            if m != i {
                num = gf_mul(num, x ^ xs[m]);
                den = gf_mul(den, xs[i] ^ xs[m]);
            }
        }
        let l = gf_mul(num, gf_inv(den));
        for (o, y) in out.iter_mut().zip(ys[i].iter()) {
            *o ^= gf_mul(l, *y);
        }
    }
    out
}

/// Stateful encoder (Braid's `Encode`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Encoder {
    data: Vec<u8>,
    sources: Vec<[u16; COLS]>,
    next: u16,
}

impl Encoder {
    pub fn new(message: &[u8]) -> Self {
        let k = source_count(message.len());
        let mut sources = Vec::with_capacity(k);
        for i in 0..k {
            let mut p = [0u8; PQ_PIECE_LEN];
            let end = ((i + 1) * PQ_PIECE_LEN).min(message.len());
            p[..end - i * PQ_PIECE_LEN].copy_from_slice(&message[i * PQ_PIECE_LEN..end]);
            sources.push(symbols(&p));
        }
        Self { data: message.to_vec(), sources, next: 0 }
    }

    /// Rebuilds an encoder from its message and next index (state storage).
    pub fn with_next(message: &[u8], next: u16) -> Self {
        let mut e = Self::new(message);
        e.next = next;
        e
    }

    pub fn message(&self) -> &[u8] {
        &self.data
    }

    pub fn next_index(&self) -> u16 {
        self.next
    }

    /// Piece `m`.
    pub fn piece(&self, m: u16) -> Piece {
        let k = self.sources.len();
        if usize::from(m) < k {
            return from_symbols(&self.sources[usize::from(m)]);
        }
        let xs: Vec<u16> = (0..k as u16).collect();
        from_symbols(&interpolate(&xs, &self.sources, m))
    }

    /// `next_pieces(n)`: pieces `start .. start + n − 1`; returns `start` and the pieces.
    pub fn next_pieces(&mut self, n: usize) -> (u16, Vec<Piece>) {
        let start = self.next;
        let mut v = Vec::with_capacity(n);
        for _ in 0..n {
            v.push(self.piece(self.next));
            self.next = self.next.wrapping_add(1);
        }
        (start, v)
    }
}

/// Stateful decoder (Braid's `Decoder`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Decoder {
    len: usize,
    got: Vec<(u16, Piece)>,
}

impl Decoder {
    pub fn new(len: usize) -> Self {
        Self { len, got: Vec::new() }
    }

    pub fn len(&self) -> usize {
        self.len
    }

    pub fn is_empty(&self) -> bool {
        self.got.is_empty()
    }

    /// Received pieces, in arrival order (state storage).
    pub fn pieces(&self) -> &[(u16, Piece)] {
        &self.got
    }

    /// Adds a piece; a known index is ignored.
    pub fn add(&mut self, index: u16, piece: &Piece) {
        if self.has_message() || self.got.iter().any(|(i, _)| *i == index) {
            return;
        }
        self.got.push((index, *piece));
    }

    pub fn has_message(&self) -> bool {
        self.got.len() >= source_count(self.len)
    }

    /// The message, once `k` pieces are present.
    pub fn message(&self) -> Option<Vec<u8>> {
        let k = source_count(self.len);
        if self.got.len() < k {
            return None;
        }
        let use_ = &self.got[..k];
        let xs: Vec<u16> = use_.iter().map(|(i, _)| *i).collect();
        let ys: Vec<[u16; COLS]> = use_.iter().map(|(_, p)| symbols(p)).collect();
        let mut out = Vec::with_capacity(k * PQ_PIECE_LEN);
        for i in 0..k as u16 {
            let s = match xs.iter().position(|x| *x == i) {
                Some(pos) => ys[pos],
                None => interpolate(&xs, &ys, i),
            };
            out.extend_from_slice(&from_symbols(&s));
        }
        out.truncate(self.len);
        Some(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn field_inverse() {
        for a in [1u16, 2, 3, 0x1234, 0xFFFF, 0x8000] {
            assert_eq!(gf_mul(a, gf_inv(a)), 1, "a = {a:#x}");
        }
    }

    #[test]
    fn any_k_pieces_reconstruct() {
        for len in [64usize, 128, 960, 1152] {
            let msg: Vec<u8> = (0..len).map(|i| (i * 37 + 11) as u8).collect();
            let mut e = Encoder::new(&msg);
            let k = source_count(len);
            let (_, pieces) = e.next_pieces(k + 6);
            // systematic
            assert_eq!(pieces[0][..], msg[..32]);
            // the last k pieces (mostly parity) reconstruct
            let mut d = Decoder::new(len);
            for (i, p) in pieces.iter().enumerate().skip(6) {
                d.add(i as u16, p);
            }
            assert_eq!(d.message().unwrap(), msg);
            // an every-other mix with duplicates
            let mut d = Decoder::new(len);
            for (i, p) in pieces.iter().enumerate().rev() {
                d.add(i as u16, p);
                d.add(i as u16, p);
            }
            assert_eq!(d.message().unwrap(), msg);
        }
    }

    #[test]
    fn indices_wrap() {
        let msg = [7u8; 64];
        let mut e = Encoder::with_next(&msg, 65535);
        let (start, p) = e.next_pieces(2);
        assert_eq!(start, 65535);
        assert_eq!(e.next_index(), 1);
        let mut d = Decoder::new(64);
        d.add(65535, &p[0]);
        d.add(0, &p[1]);
        assert_eq!(d.message().unwrap(), msg);
    }
}
