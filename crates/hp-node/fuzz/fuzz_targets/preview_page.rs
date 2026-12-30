#![no_main]
//! The whole of `preview.rs` over what a stranger's server sends (spec-audit, 3): the answer's head,
//! a redirect, a chunked body and the page. The input is the answers in turn, one for each request,
//! apart by `SEP`; the name looked up is public, and the stream gives the bytes in uneven reads.
use hp_node::preview::{fetch_blocking, Net, Purpose, Stream};
use hp_wire::consts::{PREVIEW_DESC_MAX, PREVIEW_REDIRECTS_MAX, PREVIEW_TITLE_MAX};
use std::io::{self, Cursor, Read, Write};
use std::net::{IpAddr, Ipv4Addr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

const SEP: &[u8] = b"\0\xff\0";

struct Fake<'a> {
    answers: Vec<&'a [u8]>,
    asked: AtomicUsize,
}

struct Page(Cursor<Vec<u8>>, usize);

impl Read for Page {
    fn read(&mut self, b: &mut [u8]) -> io::Result<usize> {
        self.1 = self.1 % 4096 + 977;
        let n = b.len().min(self.1);
        self.0.read(&mut b[..n])
    }
}

impl Write for Page {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        // one request: a line break from a redirect's address must not make a header of its own
        assert_eq!(b.windows(2).filter(|w| w == b"\r\n").count(), 7, "{:?}", String::from_utf8_lossy(b));
        Ok(b.len())
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Net for Fake<'_> {
    fn resolve(&self, _: &str, _: Purpose) -> io::Result<Vec<IpAddr>> {
        Ok(vec![IpAddr::V4(Ipv4Addr::new(93, 184, 216, 34))])
    }
    fn open(&self, ip: IpAddr, port: u16, _: &str, _: Purpose, _: Duration) -> io::Result<Box<dyn Stream>> {
        assert!(hp_node::preview::is_public(ip) && port == 443);
        let i = self.asked.fetch_add(1, Ordering::Relaxed);
        let a = self.answers.get(i).ok_or(io::ErrorKind::ConnectionRefused)?;
        Ok(Box::new(Page(Cursor::new(a.to_vec()), i)))
    }
}

libfuzzer_sys::fuzz_target!(|data: &[u8]| {
    let mut answers = Vec::new();
    let mut rest = data;
    while let Some(i) = rest.windows(SEP.len()).position(|w| w == SEP) {
        answers.push(&rest[..i]);
        rest = &rest[i + SEP.len()..];
    }
    answers.push(rest);
    let net = Fake { answers, asked: AtomicUsize::new(0) };
    if let Ok((t, d)) = fetch_blocking("https://pub.test/x", &net) {
        assert!(t.len() <= PREVIEW_TITLE_MAX && d.len() <= PREVIEW_DESC_MAX);
    }
    assert!(net.asked.load(Ordering::Relaxed) <= PREVIEW_REDIRECTS_MAX as usize + 1);
});
