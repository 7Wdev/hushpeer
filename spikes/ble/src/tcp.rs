//! No radio: "advertising" is a listening socket on this machine and a "scan" asks known ports
//! for their tag. It proves the frames, the tests and the counting, and that the Rust and the
//! Java program understand each other. It says nothing about Bluetooth.
//!
//! A connection starts with one byte: `?` asks for the tag, `!` opens a link. After that every
//! piece goes as `length (2) ‖ piece`.

use std::{
    io::{Read, Write},
    net::{Ipv4Addr, Shutdown, TcpListener, TcpStream},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU32, Ordering},
        mpsc::{Receiver, RecvTimeoutError, channel},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    radio::{Fail, Link, Mode, Radio, Sighting},
    wire::Tag,
};

pub struct TcpRadio {
    /// Where this device serves; 0 for nowhere.
    port: u16,
    /// The ports of the devices "in range".
    others: Vec<u16>,
    piece: usize,
    /// Every nth piece that is sent gets lost; 0 for none.
    lose: u32,
    tag: Arc<Mutex<Option<Tag>>>,
    /// Counts scans; a scan ends when its number is no longer the current one.
    scan: Arc<AtomicU32>,
}

impl TcpRadio {
    pub fn new(port: u16, others: Vec<u16>, piece: usize, lose: u32) -> Self {
        Self { port, others, piece, lose, tag: Arc::new(Mutex::new(None)), scan: Arc::default() }
    }

    /// `serve,dial+dial,piece,lose`, for example `7001,7002,244,0`.
    pub fn parse(s: &str) -> Option<Self> {
        let p: Vec<&str> = s.split(',').collect();
        let others = p.get(1)?.split('+').filter(|x| !x.is_empty()).map(|x| x.parse().ok());
        Some(Self::new(
            p.first()?.parse().ok()?,
            others.collect::<Option<_>>()?,
            p.get(2).map_or(Some(244), |x| x.parse().ok())?,
            p.get(3).map_or(Some(0), |x| x.parse().ok())?,
        ))
    }
}

/// Bytes per second of one link: a few times what a radio gives. A socket at full speed would only
/// measure how fast the other end can check its frames.
const RATE: f64 = 800_000.0;

struct TcpLink {
    /// The socket, and when the next piece may go.
    write: Mutex<(TcpStream, Instant)>,
    read: Mutex<Receiver<Vec<u8>>>,
    piece: usize,
    lose: u32,
    count: AtomicU32,
}

impl TcpLink {
    fn start(s: TcpStream, piece: usize, lose: u32) -> Result<Arc<dyn Link>, Fail> {
        s.set_nodelay(true).map_err(said)?;
        let mut r = s.try_clone().map_err(said)?;
        let (tx, rx) = channel();
        thread::spawn(move || {
            let mut len = [0u8; 2];
            while r.read_exact(&mut len).is_ok() {
                let mut b = vec![0; usize::from(u16::from_be_bytes(len))];
                if r.read_exact(&mut b).is_err() || tx.send(b).is_err() {
                    break;
                }
            }
        });
        Ok(Arc::new(Self { write: Mutex::new((s, Instant::now())), read: Mutex::new(rx), piece, lose, count: AtomicU32::new(0) }))
    }
}

fn said(e: std::io::Error) -> Fail {
    format!("socket: {:?}", e.kind())
}

impl Link for TcpLink {
    fn send(&self, piece: &[u8]) -> Result<(), Fail> {
        let mut w = self.write.lock().unwrap();
        thread::sleep(w.1.saturating_duration_since(Instant::now()));
        w.1 = w.1.max(Instant::now() - Duration::from_millis(5)) + Duration::from_secs_f64(piece.len() as f64 / RATE);
        let n = self.count.fetch_add(1, Ordering::Relaxed) + 1;
        if self.lose != 0 && n.is_multiple_of(self.lose) {
            return Ok(());
        }
        let mut out = (piece.len() as u16).to_be_bytes().to_vec();
        out.extend_from_slice(piece);
        w.0.write_all(&out).map_err(said)
    }

    fn recv(&self, wait: Duration) -> Result<Option<Vec<u8>>, Fail> {
        match self.read.lock().unwrap().recv_timeout(wait) {
            Ok(b) => Ok(Some(b)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err("closed".into()),
        }
    }

    fn piece(&self) -> usize {
        self.piece
    }

    fn facts(&self) -> Vec<(&'static str, String)> {
        vec![("no radio", "a socket on one machine".into())]
    }

    fn close(&self) {
        let _ = self.write.lock().unwrap().0.shutdown(Shutdown::Both);
    }
}

impl Radio for TcpRadio {
    fn about(&self) -> Vec<(&'static str, String)> {
        vec![("radio", "none, sockets on one machine: these are no Bluetooth numbers".into())]
    }

    fn serve(&self, run: u32) -> Result<Receiver<Arc<dyn Link>>, Fail> {
        *self.tag.lock().unwrap() = Some(Tag { run, slot: 0, psm: 0x80 });
        let l = TcpListener::bind((Ipv4Addr::LOCALHOST, self.port)).map_err(said)?;
        let (tx, rx) = channel();
        let (tag, piece, lose) = (self.tag.clone(), self.piece, self.lose);
        thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut first = [0u8; 1];
                if s.read_exact(&mut first).is_err() {
                    continue;
                }
                if first[0] == b'?' {
                    if let Some(t) = *tag.lock().unwrap() {
                        let _ = s.write_all(&t.encode());
                    }
                } else if let Ok(link) = TcpLink::start(s, piece, lose)
                    && tx.send(link).is_err()
                {
                    return;
                }
            }
        });
        Ok(rx)
    }

    fn set_slot(&self, slot: u16, _restart: bool) -> Result<(), Fail> {
        if let Some(t) = &mut *self.tag.lock().unwrap() {
            t.slot = slot;
        }
        Ok(())
    }

    fn scan(&self) -> Result<Receiver<Sighting>, Fail> {
        let (tx, rx) = channel();
        let others = self.others.clone();
        let (now, mine) = (self.scan.clone(), self.scan.fetch_add(1, Ordering::Relaxed) + 1);
        thread::spawn(move || {
            while now.load(Ordering::Relaxed) == mine {
                for &port in &others {
                    let Some(tag) = ask(port) else { continue };
                    let s = Sighting { address: port.into(), address_kind: 1, tag, rssi: -50, named: false, at: Instant::now() };
                    if tx.send(s).is_err() {
                        return;
                    }
                }
                thread::sleep(Duration::from_millis(50));
            }
        });
        Ok(rx)
    }

    fn stop_scan(&self) {
        self.scan.fetch_add(1, Ordering::Relaxed);
    }

    fn connect(&self, to: &Sighting, _mode: Mode) -> Result<Arc<dyn Link>, Fail> {
        let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, to.address as u16)).map_err(said)?;
        s.write_all(b"!").map_err(said)?;
        TcpLink::start(s, self.piece, self.lose)
    }
}

fn ask(port: u16) -> Option<Tag> {
    let mut s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).ok()?;
    s.write_all(b"?").ok()?;
    let mut raw = [0u8; Tag::LEN];
    s.read_exact(&mut raw).ok()?;
    Tag::decode(&raw)
}
