//! The tap (M3 spec §2.8, decision 9): a test-only recorder of every datagram the envelope socket
//! sends or receives: time, direction, size, remote address, and the masked bytes the uniformity
//! test needs (the 2 length bytes and the first 16 pad-region bytes as seen on the wire).

use std::net::SocketAddr;
use std::sync::Mutex;
use std::time::Instant;

#[derive(Clone, Debug)]
pub struct Record {
    pub t_us: u64,
    pub out: bool,
    pub size: usize,
    pub remote: SocketAddr,
    /// Bytes 0..2 of the datagram (the masked length).
    pub mlen: [u8; 2],
    /// The last 16 bytes of the datagram (inside the pad whenever the packet is shorter than
    /// 1 234 B; otherwise packet bytes).
    pub tail: [u8; 16],
    /// The true QUIC packet length (sent datagrams only).
    pub inner: Option<usize>,
}

static START: Mutex<Option<Instant>> = Mutex::new(None);
static RECORDS: Mutex<Vec<Record>> = Mutex::new(Vec::new());
static MARKS: Mutex<Vec<(SocketAddr, u64)>> = Mutex::new(Vec::new());

fn now_us() -> u64 {
    let mut s = START.lock().unwrap_or_else(|p| p.into_inner());
    s.get_or_insert_with(Instant::now).elapsed().as_micros() as u64
}

pub(crate) fn record(out: bool, remote: SocketAddr, d: &[u8], inner: Option<usize>) {
    let mut tail = [0u8; 16];
    if d.len() >= 16 {
        tail.copy_from_slice(&d[d.len() - 16..]);
    }
    let rec = Record { t_us: now_us(), out, size: d.len(), remote, mlen: [d.first().copied().unwrap_or(0), d.get(1).copied().unwrap_or(0)], tail, inner };
    RECORDS.lock().unwrap_or_else(|p| p.into_inner()).push(rec);
}

/// Marks "connection established" with `remote` (records before belong to the handshake).
pub(crate) fn mark_established(remote: SocketAddr) {
    let t = now_us();
    MARKS.lock().unwrap_or_else(|p| p.into_inner()).push((remote, t));
}

/// Takes all records so far.
pub fn take() -> Vec<Record> {
    std::mem::take(&mut *RECORDS.lock().unwrap_or_else(|p| p.into_inner()))
}

/// How many datagrams were sent so far.
pub fn sent() -> usize {
    RECORDS.lock().unwrap_or_else(|p| p.into_inner()).iter().filter(|r| r.out).count()
}

/// The established marks so far.
pub fn marks() -> Vec<(SocketAddr, u64)> {
    MARKS.lock().unwrap_or_else(|p| p.into_inner()).clone()
}

pub fn clear() {
    RECORDS.lock().unwrap_or_else(|p| p.into_inner()).clear();
    MARKS.lock().unwrap_or_else(|p| p.into_inner()).clear();
}
