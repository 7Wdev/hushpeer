//! Network endpoint: 16-byte IPv6 address (IPv4 as IPv4-mapped) ‖ port (spec §6.0).

use crate::codec::{Reader, Writer};
use crate::consts::ENDPOINT_LEN;
use crate::error::Result;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Endpoint {
    pub addr: [u8; 16],
    pub port: u16,
}

impl Endpoint {
    pub const LEN: usize = ENDPOINT_LEN;

    /// An IPv4 address as an IPv4-mapped IPv6 address (`::ffff:a.b.c.d`).
    pub fn ipv4(a: [u8; 4], port: u16) -> Self {
        let mut addr = [0u8; 16];
        addr[10] = 0xff;
        addr[11] = 0xff;
        addr[12..].copy_from_slice(&a);
        Self { addr, port }
    }

    pub(crate) fn read(r: &mut Reader<'_>) -> Result<Self> {
        let addr = *r.array::<16>()?;
        let port = r.u16()?;
        Ok(Self { addr, port })
    }

    pub(crate) fn write(&self, w: &mut Writer<'_>) -> Result<()> {
        w.bytes(&self.addr)?;
        w.u16(self.port)
    }

    pub(crate) fn is_zero(&self) -> bool {
        self.port == 0 && self.addr == [0u8; 16]
    }
}
