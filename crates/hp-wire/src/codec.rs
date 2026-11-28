//! `Reader` and `Writer` with explicit length checks (spec §7.1). Every type in this crate is
//! decoded and encoded through these two; nothing else indexes into wire data.

use crate::error::{ErrorKind, Result, WireError};

/// Reads big-endian fields from a byte slice. Every read checks the remaining length first.
pub struct Reader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Reader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    /// Current offset from the start of the input.
    pub fn offset(&self) -> usize {
        self.pos
    }

    /// Bytes not yet read.
    pub fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    /// An error of `kind` at the current offset.
    pub fn err(&self, kind: ErrorKind) -> WireError {
        WireError::new(kind, self.pos)
    }

    /// The next `n` bytes.
    pub fn bytes(&mut self, n: usize) -> Result<&'a [u8]> {
        let end = self.pos.checked_add(n).ok_or(self.err(ErrorKind::Truncated))?;
        let out = self.buf.get(self.pos..end).ok_or(self.err(ErrorKind::Truncated))?;
        self.pos = end;
        Ok(out)
    }

    /// The next `N` bytes as an array reference.
    pub fn array<const N: usize>(&mut self) -> Result<&'a [u8; N]> {
        let at = self.pos;
        let s = self.bytes(N)?;
        s.try_into().map_err(|_| WireError::new(ErrorKind::Truncated, at))
    }

    pub fn u8(&mut self) -> Result<u8> {
        Ok(self.array::<1>()?[0])
    }

    pub fn u16(&mut self) -> Result<u16> {
        Ok(u16::from_be_bytes(*self.array::<2>()?))
    }

    pub fn u32(&mut self) -> Result<u32> {
        Ok(u32::from_be_bytes(*self.array::<4>()?))
    }

    pub fn u64(&mut self) -> Result<u64> {
        Ok(u64::from_be_bytes(*self.array::<8>()?))
    }

    /// Consumes `n` bytes that must all be zero; `kind` is reported otherwise, at the first
    /// non-zero byte.
    pub fn zeros(&mut self, n: usize, kind: ErrorKind) -> Result<()> {
        let at = self.pos;
        let s = self.bytes(n)?;
        match s.iter().position(|&b| b != 0) {
            None => Ok(()),
            Some(i) => Err(WireError::new(kind, at + i)),
        }
    }

    /// Succeeds only if every byte was read.
    pub fn finish(self) -> Result<()> {
        if self.remaining() == 0 {
            Ok(())
        } else {
            Err(self.err(ErrorKind::TrailingBytes))
        }
    }
}

/// Writes big-endian fields into a buffer of exactly the encoded size.
pub struct Writer<'a> {
    buf: &'a mut [u8],
    pos: usize,
}

impl<'a> Writer<'a> {
    pub fn new(buf: &'a mut [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub fn bytes(&mut self, src: &[u8]) -> Result<()> {
        let end = self
            .pos
            .checked_add(src.len())
            .ok_or(WireError::new(ErrorKind::WrongOutputSize, self.pos))?;
        let dst = self
            .buf
            .get_mut(self.pos..end)
            .ok_or(WireError::new(ErrorKind::WrongOutputSize, self.pos))?;
        dst.copy_from_slice(src);
        self.pos = end;
        Ok(())
    }

    pub fn u8(&mut self, v: u8) -> Result<()> {
        self.bytes(&[v])
    }

    pub fn u16(&mut self, v: u16) -> Result<()> {
        self.bytes(&v.to_be_bytes())
    }

    pub fn u32(&mut self, v: u32) -> Result<()> {
        self.bytes(&v.to_be_bytes())
    }

    pub fn u64(&mut self, v: u64) -> Result<()> {
        self.bytes(&v.to_be_bytes())
    }

    /// Writes `n` zero bytes.
    pub fn zeros(&mut self, n: usize) -> Result<()> {
        let end = self
            .pos
            .checked_add(n)
            .ok_or(WireError::new(ErrorKind::WrongOutputSize, self.pos))?;
        let dst = self
            .buf
            .get_mut(self.pos..end)
            .ok_or(WireError::new(ErrorKind::WrongOutputSize, self.pos))?;
        dst.fill(0);
        self.pos = end;
        Ok(())
    }

    /// Succeeds only if the buffer is exactly full.
    pub fn finish(self) -> Result<()> {
        if self.pos == self.buf.len() {
            Ok(())
        } else {
            Err(WireError::new(ErrorKind::WrongOutputSize, self.pos))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reader_checks_lengths() {
        let mut r = Reader::new(&[1, 2, 3]);
        assert_eq!(r.u16().unwrap(), 0x0102);
        assert_eq!(r.u16().unwrap_err().kind, ErrorKind::Truncated);
        assert_eq!(r.u8().unwrap(), 3);
        r.finish().unwrap();
        let r = Reader::new(&[0]);
        assert_eq!(r.finish().unwrap_err().kind, ErrorKind::TrailingBytes);
        let mut r = Reader::new(&[0, 0, 5]);
        let e = r.zeros(3, ErrorKind::PaddingNonZero).unwrap_err();
        assert_eq!(e, WireError::new(ErrorKind::PaddingNonZero, 2));
        let mut r = Reader::new(&[]);
        assert!(r.bytes(usize::MAX).is_err());
    }

    #[test]
    fn writer_checks_lengths() {
        let mut b = [0u8; 3];
        let mut w = Writer::new(&mut b);
        w.u16(0xABCD).unwrap();
        assert!(w.u16(1).is_err());
        w.u8(7).unwrap();
        w.finish().unwrap();
        assert_eq!(b, [0xAB, 0xCD, 7]);
        let mut b = [0u8; 2];
        let mut w = Writer::new(&mut b);
        w.u8(1).unwrap();
        assert_eq!(w.finish().unwrap_err().kind, ErrorKind::WrongOutputSize);
    }
}
