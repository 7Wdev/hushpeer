//! Link-preview fetch rules (M3 spec §10.4) against a local test server. The fake `Net` maps host
//! names to chosen addresses and connects "public" ones to the local server (plain HTTP: TLS is
//! the production `OsNet`'s job; the rules tested here sit above it).

use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hp_node::preview::{fetch_blocking, Net, PreviewError, Purpose, Stream};

struct FakeNet {
    names: HashMap<&'static str, Vec<IpAddr>>,
    port: u16,
    opened: Mutex<Vec<IpAddr>>,
}

impl Net for FakeNet {
    fn resolve(&self, host: &str, _p: Purpose) -> io::Result<Vec<IpAddr>> {
        self.names.get(host).cloned().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such host"))
    }
    fn open(&self, ip: IpAddr, _port: u16, _host: &str, _p: Purpose, timeout: Duration) -> io::Result<Box<dyn Stream>> {
        self.opened.lock().unwrap().push(ip);
        let s = TcpStream::connect(("127.0.0.1", self.port))?;
        s.set_read_timeout(Some(timeout))?;
        Ok(Box::new(s))
    }
}

/// Serves by path; records every request head.
fn server() -> (u16, Arc<Mutex<Vec<String>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let s2 = seen.clone();
    std::thread::spawn(move || {
        for c in l.incoming() {
            let Ok(mut c) = c else { continue };
            let seen = s2.clone();
            std::thread::spawn(move || {
                let mut buf = vec![0u8; 4096];
                let n = c.read(&mut buf).unwrap_or(0);
                let head = String::from_utf8_lossy(&buf[..n]).to_string();
                seen.lock().unwrap().push(head.clone());
                let path = head.split(' ').nth(1).unwrap_or("/").to_string();
                let html = |body: &str| format!("HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nSet-Cookie: track=1\r\nContent-Length: {}\r\n\r\n{body}", body.len());
                let resp = match path.as_str() {
                    "/ok" => html("<title>Hello page</title><meta name=\"description\" content=\"A test page\">"),
                    "/to-private" => "HTTP/1.1 302 Found\r\nLocation: https://internal.test/ok\r\nContent-Length: 0\r\n\r\n".into(),
                    "/to-ok" => "HTTP/1.1 301 Moved\r\nLocation: /ok\r\nContent-Length: 0\r\n\r\n".into(),
                    "/loop" => "HTTP/1.1 302 Found\r\nLocation: /loop\r\nContent-Length: 0\r\n\r\n".into(),
                    "/json" => "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}".into(),
                    "/big" => {
                        let body = format!("<title>Big</title>{}", "x".repeat(2 << 20));
                        format!("HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{body}", body.len())
                    }
                    "/stall" => {
                        std::thread::sleep(Duration::from_secs(12));
                        html("<title>late</title>")
                    }
                    _ => "HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n".into(),
                };
                let _ = c.write_all(resp.as_bytes());
            });
        }
    });
    (port, seen)
}

fn net(port: u16) -> FakeNet {
    let ip = |s: &str| s.parse::<IpAddr>().unwrap();
    let mut names = HashMap::new();
    names.insert("pub.test", vec![ip("93.184.216.34")]);
    names.insert("internal.test", vec![ip("10.0.0.5")]);
    names.insert("mixed.test", vec![ip("93.184.216.34"), ip("192.168.1.10")]);
    names.insert("local.test", vec![ip("127.0.0.1")]);
    FakeNet { names, port, opened: Mutex::new(Vec::new()) }
}

#[test]
fn fetch_rules() {
    let (port, seen) = server();
    let n = net(port);
    // a public page
    assert_eq!(fetch_blocking("https://pub.test/ok", &n), Ok(("Hello page".into(), "A test page".into())));
    // http is refused before any socket
    assert_eq!(fetch_blocking("http://pub.test/ok", &n), Err(PreviewError::NotHttps));
    // direct non-public targets: refused, and nothing is opened
    let before = n.opened.lock().unwrap().len();
    for u in ["https://127.0.0.1/ok", "https://[::1]/ok", "https://169.254.1.1/ok", "https://10.0.0.5/ok", "https://[fd00::1]/ok", "https://[::ffff:127.0.0.1]/ok"] {
        assert_eq!(fetch_blocking(u, &n), Err(PreviewError::NonPublic), "{u}");
    }
    // names resolving to private, loopback, or a mix
    for u in ["https://internal.test/ok", "https://local.test/ok", "https://mixed.test/ok"] {
        assert_eq!(fetch_blocking(u, &n), Err(PreviewError::NonPublic), "{u}");
    }
    assert_eq!(n.opened.lock().unwrap().len(), before, "no connection to a non-public target");
    // a public name redirecting to a private one: refused at the redirect
    assert_eq!(fetch_blocking("https://pub.test/to-private", &n), Err(PreviewError::NonPublic));
    // a relative redirect is followed
    assert_eq!(fetch_blocking("https://pub.test/to-ok", &n).map(|x| x.0), Ok("Hello page".into()));
    // a redirect chain longer than 5
    assert_eq!(fetch_blocking("https://pub.test/loop", &n), Err(PreviewError::TooManyRedirects));
    // non-HTML
    assert_eq!(fetch_blocking("https://pub.test/json", &n), Err(PreviewError::NotHtml));
    // 2 MB: truncated at 1 MB and still parsed
    assert_eq!(fetch_blocking("https://pub.test/big", &n).map(|x| x.0), Ok("Big".into()));
    // a stalling server: refused at 5 s
    let t = Instant::now();
    assert_eq!(fetch_blocking("https://pub.test/stall", &n), Err(PreviewError::Timeout));
    assert!(t.elapsed() < Duration::from_secs(7), "{:?}", t.elapsed());
    // no Cookie header is ever sent (the server sets one on every page)
    for h in seen.lock().unwrap().iter() {
        assert!(!h.to_ascii_lowercase().contains("\r\ncookie:"), "a cookie was sent: {h}");
    }
}

/// The production path (TLS, Mozilla roots, the OS resolver) against a real site. Needs the
/// internet; run by hand: `cargo test -p hp-node --test preview -- --ignored`.
#[test]
#[ignore]
fn real_https_fetch() {
    let r = fetch_blocking("https://example.com/", &hp_node::preview::OsNet);
    eprintln!("example.com: {r:?}");
    assert!(r.is_ok_and(|(t, _)| t.contains("Example Domain")));
}

/// A page whose chunk size wraps round: what came of it is read.
#[test]
fn a_made_up_chunk_size_is_no_panic() {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for c in l.incoming().flatten() {
            let mut c = c;
            let mut b = [0u8; 4096];
            let _ = c.read(&mut b);
            let _ = c.write_all(b"HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nTransfer-Encoding: chunked\r\n\r\nffffffffffffffff\r\n<title>x</title>\r\n0\r\n\r\n");
        }
    });
    let r = std::panic::catch_unwind(|| fetch_blocking("https://pub.test/x", &net(port)));
    let r = r.expect("the preview's reader panicked");
    assert_eq!(r.map(|(t, _)| t), Ok("x".into()));
}
