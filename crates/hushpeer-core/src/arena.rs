//! Contiguous UTF-8 text arena so 100,000+ chat messages incur zero per-message heap allocations.

/// A compact 6-byte handle into a [`TextArena`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TextSpan {
    pub offset: u32,
    pub len: u16,
}

impl TextSpan {
    pub const EMPTY: Self = Self { offset: 0, len: 0 };
}

/// Append-only contiguous UTF-8 slab storing message payloads in a single allocation.
#[derive(Debug, Clone)]
pub struct TextArena {
    buf: String,
}

impl Default for TextArena {
    fn default() -> Self {
        Self::with_capacity(64 * 1024)
    }
}

impl TextArena {
    pub fn with_capacity(bytes: usize) -> Self {
        Self {
            buf: String::with_capacity(bytes),
        }
    }

    /// Reserve exact additional capacity before bulk-inserting synthetic or synced messages.
    pub fn reserve_exact(&mut self, additional_bytes: usize) {
        self.buf.reserve_exact(additional_bytes);
    }

    /// Intern `text` into the contiguous slab. Strings exceeding `u16::MAX` bytes are cleanly
    /// truncated on a UTF-8 character boundary.
    pub fn alloc(&mut self, text: &str) -> TextSpan {
        if text.is_empty() {
            return TextSpan::EMPTY;
        }
        let mut clamped = text;
        if clamped.len() > u16::MAX as usize {
            let mut end = u16::MAX as usize;
            while !clamped.is_char_boundary(end) {
                end -= 1;
            }
            clamped = &clamped[..end];
        }
        let offset = u32::try_from(self.buf.len()).expect("TextArena exceeded 4 GiB");
        let len = clamped.len() as u16;
        self.buf.push_str(clamped);
        TextSpan { offset, len }
    }

    #[inline]
    pub fn get(&self, span: TextSpan) -> &str {
        if span.len == 0 {
            return "";
        }
        let start = span.offset as usize;
        let end = start + span.len as usize;
        &self.buf[start..end]
    }

    #[inline]
    pub fn used_bytes(&self) -> usize {
        self.buf.len()
    }

    #[inline]
    pub fn heap_bytes(&self) -> usize {
        self.buf.capacity()
    }
}
