//! The sender's link-preview fetcher (HLD §6.5; M3 spec §5.9) and the socket hook (§5.10).
//!
//! A bounded HTTPS/1.1 GET on rustls with the `webpki-roots` trust store (Q1): HTTPS only, the
//! host resolved by the node and every address checked to be public, the connection pinned to a
//! checked address (no DNS rebinding), redirects followed by hand (each re-checked), at most 1 MB
//! and 5 s, no cookies, no scripts, nothing else fetched. The HTML scanner (Q2) reads only the
//! title and the description.

use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hp_wire::consts::{PREVIEW_DESC_MAX, PREVIEW_MAX_BYTES, PREVIEW_REDIRECTS_MAX, PREVIEW_TIMEOUT, PREVIEW_TITLE_MAX, PREVIEW_URL_MAX};

/// Why a socket is opened (the socket guard of M3 spec §5.10 checks it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Purpose {
    Routing,
    Discovery,
    PreviewFetch,
}

/// A byte stream (TLS on a pinned TCP connection in production; plain in tests).
pub trait Stream: Read + Write + Send {}
impl<T: Read + Write + Send> Stream for T {}

/// The socket hook: every resolution and connection the node makes goes through it.
pub trait Net: Send + Sync {
    fn resolve(&self, host: &str, purpose: Purpose) -> io::Result<Vec<IpAddr>>;
    /// A secured stream to `ip:port`, authenticated as `host` (TLS server name).
    fn open(&self, ip: IpAddr, port: u16, host: &str, purpose: Purpose, timeout: Duration) -> io::Result<Box<dyn Stream>>;
}

/// The OS resolver and TCP, with TLS by rustls and the Mozilla root set.
pub struct OsNet;

impl Net for OsNet {
    fn resolve(&self, host: &str, _p: Purpose) -> io::Result<Vec<IpAddr>> {
        Ok((host, 443).to_socket_addrs()?.map(|a| a.ip()).collect())
    }
    fn open(&self, ip: IpAddr, port: u16, host: &str, _p: Purpose, timeout: Duration) -> io::Result<Box<dyn Stream>> {
        let tcp = TcpStream::connect_timeout(&SocketAddr::new(ip, port), timeout)?;
        tcp.set_read_timeout(Some(timeout))?;
        tcp.set_write_timeout(Some(timeout))?;
        let mut roots = rustls::RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let cfg = rustls::ClientConfig::builder_with_provider(Arc::new(rustls::crypto::aws_lc_rs::default_provider()))
            .with_safe_default_protocol_versions()
            .map_err(io::Error::other)?
            .with_root_certificates(roots)
            .with_no_client_auth();
        let name = rustls::pki_types::ServerName::try_from(host.to_string()).map_err(io::Error::other)?;
        let conn = rustls::ClientConnection::new(Arc::new(cfg), name).map_err(io::Error::other)?;
        Ok(Box::new(rustls::StreamOwned::new(conn, tcp)))
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum PreviewError {
    NotHttps,
    BadUrl,
    NonPublic,
    Resolve,
    Connect,
    TooManyRedirects,
    Timeout,
    Status(u16),
    NotHtml,
    NoMetadata,
    Protocol,
}

impl std::fmt::Display for PreviewError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{self:?}")
    }
}

/// Non-public addresses (M3 spec §5.9.2), IPv4-mapped and NAT64 IPv6 judged by their IPv4.
pub fn is_public(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v) => public4(v),
        IpAddr::V6(v) => {
            let s = v.segments();
            if let Some(m) = v.to_ipv4_mapped() {
                return public4(m);
            }
            if s[0] == 0x64 && s[1] == 0xff9b && s[2..6] == [0, 0, 0, 0] {
                return public4(Ipv4Addr::new((s[6] >> 8) as u8, s[6] as u8, (s[7] >> 8) as u8, s[7] as u8));
            }
            !(v.is_unspecified()
                || v.is_loopback()
                || (s[0] == 0x100 && s[1..4] == [0, 0, 0])
                || (s[0] == 0x2001 && s[1] == 0xdb8)
                || s[0] & 0xfe00 == 0xfc00
                || s[0] & 0xffc0 == 0xfe80
                || s[0] & 0xff00 == 0xff00)
        }
    }
}

fn public4(v: Ipv4Addr) -> bool {
    let o = v.octets();
    !(o[0] == 0
        || o[0] == 10
        || (o[0] == 100 && (64..128).contains(&o[1]))
        || o[0] == 127
        || (o[0] == 169 && o[1] == 254)
        || (o[0] == 172 && (16..32).contains(&o[1]))
        || (o[0] == 192 && o[1] == 0 && o[2] == 0)
        || (o[0] == 192 && o[1] == 0 && o[2] == 2)
        || (o[0] == 192 && o[1] == 88 && o[2] == 99)
        || (o[0] == 192 && o[1] == 168)
        || (o[0] == 198 && (18..20).contains(&o[1]))
        || (o[0] == 198 && o[1] == 51 && o[2] == 100)
        || (o[0] == 203 && o[1] == 0 && o[2] == 113)
        || o[0] >= 224)
}

/// `https://host[:443]/path` → (host, path). No userinfo, no other port.
pub fn parse_url(url: &str) -> Result<(String, String), PreviewError> {
    if url.len() > PREVIEW_URL_MAX {
        return Err(PreviewError::BadUrl);
    }
    let rest = url.strip_prefix("https://").ok_or(PreviewError::NotHttps)?;
    let (auth, path) = match rest.find(['/', '?', '#']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    if auth.is_empty() || auth.contains('@') {
        return Err(PreviewError::BadUrl);
    }
    let host = if let Some(v6) = auth.strip_prefix('[') {
        let (h, tail) = v6.split_once(']').ok_or(PreviewError::BadUrl)?;
        if !(tail.is_empty() || tail == ":443") {
            return Err(PreviewError::BadUrl);
        }
        h.to_string()
    } else {
        match auth.split_once(':') {
            Some((h, "443")) => h.to_string(),
            Some(_) => return Err(PreviewError::BadUrl),
            None => auth.to_string(),
        }
    };
    if host.is_empty() || !host.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._:".contains(&b)) {
        return Err(PreviewError::BadUrl);
    }
    let path = path.split('#').next().unwrap_or("/");
    let path = if path.starts_with('/') { path.to_string() } else { format!("/{path}") };
    if path.bytes().any(|b| b < 0x21 || b == 0x7f) {
        return Err(PreviewError::BadUrl);
    }
    Ok((host.to_ascii_lowercase(), path))
}

/// `(title, description)` of `url`, under the rules of HLD §6.5. Blocking; call it off async
/// worker threads.
pub fn fetch_blocking(url: &str, net: &dyn Net) -> Result<(String, String), PreviewError> {
    let deadline = Instant::now() + PREVIEW_TIMEOUT;
    let mut url = url.to_string();
    for _ in 0..=PREVIEW_REDIRECTS_MAX {
        let (host, path) = parse_url(&url)?;
        let ips = match host.parse::<IpAddr>() {
            Ok(ip) => vec![ip],
            Err(_) => net.resolve(&host, Purpose::PreviewFetch).map_err(|_| PreviewError::Resolve)?,
        };
        // every resolved address must be public; connect to a checked one only
        if ips.is_empty() || !ips.iter().all(|ip| is_public(*ip)) {
            return Err(PreviewError::NonPublic);
        }
        let left = deadline.checked_duration_since(Instant::now()).ok_or(PreviewError::Timeout)?;
        let mut s = net.open(ips[0], 443, &host, Purpose::PreviewFetch, left).map_err(|_| PreviewError::Connect)?;
        let req = format!("GET {path} HTTP/1.1\r\nHost: {host}\r\nUser-Agent: Mozilla/5.0\r\nAccept: text/html\r\nAccept-Encoding: identity\r\nConnection: close\r\n\r\n");
        s.write_all(req.as_bytes()).map_err(|_| PreviewError::Connect)?;
        let raw = read_capped(&mut *s, deadline)?;
        let (status, headers, body) = parse_response(&raw)?;
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            let loc = header(&headers, "location").ok_or(PreviewError::Protocol)?;
            url = if loc.starts_with("https://") || loc.starts_with("http://") {
                loc
            } else if loc.starts_with('/') {
                format!("https://{host}{loc}")
            } else {
                return Err(PreviewError::BadUrl);
            };
            continue;
        }
        if status != 200 {
            return Err(PreviewError::Status(status));
        }
        if !header(&headers, "content-type").is_some_and(|c| c.to_ascii_lowercase().contains("text/html")) {
            return Err(PreviewError::NotHtml);
        }
        let body = if header(&headers, "transfer-encoding").is_some_and(|t| t.to_ascii_lowercase().contains("chunked")) { dechunk(&body) } else { body };
        let (t, d) = scan_html(&body);
        if t.is_empty() && d.is_empty() {
            return Err(PreviewError::NoMetadata);
        }
        return Ok((t, d));
    }
    Err(PreviewError::TooManyRedirects)
}

/// Async wrapper used by the engine.
pub async fn fetch(url: &str, net: Arc<dyn Net>) -> Result<(String, String), PreviewError> {
    let u = url.to_string();
    tokio::task::spawn_blocking(move || fetch_blocking(&u, &*net)).await.map_err(|_| PreviewError::Protocol)?
}

/// Headers plus at most 1 MB of body, by the deadline.
fn read_capped(s: &mut dyn Stream, deadline: Instant) -> Result<Vec<u8>, PreviewError> {
    let cap = PREVIEW_MAX_BYTES + 16 * 1024;
    let mut v = Vec::new();
    let mut buf = [0u8; 8192];
    while v.len() < cap {
        if Instant::now() >= deadline {
            return Err(PreviewError::Timeout);
        }
        match s.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => v.extend_from_slice(&buf[..n.min(cap - v.len())]),
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => return Err(PreviewError::Timeout),
            // a peer that closes without close_notify still delivered what it sent
            Err(_) if !v.is_empty() => break,
            Err(_) => return Err(PreviewError::Connect),
        }
    }
    Ok(v)
}

type Headers = Vec<(String, String)>;

fn parse_response(raw: &[u8]) -> Result<(u16, Headers, Vec<u8>), PreviewError> {
    let end = raw.windows(4).position(|w| w == b"\r\n\r\n").ok_or(PreviewError::Protocol)?;
    let head = std::str::from_utf8(&raw[..end]).map_err(|_| PreviewError::Protocol)?;
    let mut lines = head.split("\r\n");
    let status_line = lines.next().ok_or(PreviewError::Protocol)?;
    let mut parts = status_line.split(' ');
    if !parts.next().is_some_and(|p| p.starts_with("HTTP/1.")) {
        return Err(PreviewError::Protocol);
    }
    let status: u16 = parts.next().and_then(|s| s.parse().ok()).ok_or(PreviewError::Protocol)?;
    let headers = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_ascii_lowercase(), v.trim().to_string())).collect();
    let mut body = raw[end + 4..].to_vec();
    body.truncate(PREVIEW_MAX_BYTES);
    Ok((status, headers, body))
}

fn header(h: &Headers, name: &str) -> Option<String> {
    h.iter().find(|(k, _)| k == name).map(|(_, v)| v.clone())
}

/// A chunked body without its chunk lines. The sizes are the page's own words: one that is larger
/// than what came takes what came, and one that is no number ends the body.
fn dechunk(mut rest: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    while let Some(e) = rest.windows(2).position(|w| w == b"\r\n") {
        let (line, after) = rest.split_at(e);
        let size_s = std::str::from_utf8(line).unwrap_or("0");
        let size = usize::from_str_radix(size_s.split(';').next().unwrap_or("0").trim(), 16).unwrap_or(0);
        if size == 0 {
            break;
        }
        let after = after.get(2..).unwrap_or_default();
        let (data, next) = after.split_at(size.min(after.len()));
        out.extend_from_slice(data);
        rest = next.get(2..).unwrap_or_default();
    }
    out
}

/// The bounded HTML scanner (Q2): `og:title` or `<title>`; `og:description` or
/// `<meta name="description">`. Entities `&amp; &lt; &gt; &quot; &#39; &#N; &#xN;` decoded,
/// whitespace collapsed, truncated at character boundaries to 200 / 500 bytes.
pub fn scan_html(input: &[u8]) -> (String, String) {
    let input = &input[..input.len().min(PREVIEW_MAX_BYTES)];
    let text = String::from_utf8_lossy(input);
    let lower = text.to_ascii_lowercase();
    let mut title = None;
    let mut og_title = None;
    let mut og_desc = None;
    let mut desc = None;
    // whether a `</title` may still come: a page of nothing but open titles is looked through once
    let mut closes = true;
    let mut pos = 0;
    while let Some(i) = lower[pos..].find('<') {
        let start = pos + i;
        let Some(j) = lower[start..].find('>') else { break };
        let tag_end = start + j;
        let tag = &lower[start + 1..tag_end];
        let tag_orig = &text[start + 1..tag_end];
        if tag.starts_with("title") && title.is_none() && closes {
            match lower[tag_end + 1..].find("</title") {
                Some(k) => title = Some(text[tag_end + 1..tag_end + 1 + k].to_string()),
                None => closes = false,
            }
        } else if tag.starts_with("meta") {
            let prop = attr(tag, tag_orig, "property").or_else(|| attr(tag, tag_orig, "name")).map(|p| p.to_ascii_lowercase());
            let content = attr(tag, tag_orig, "content");
            match (prop.as_deref(), content) {
                (Some("og:title"), Some(c)) if og_title.is_none() => og_title = Some(c),
                (Some("og:description"), Some(c)) if og_desc.is_none() => og_desc = Some(c),
                (Some("description"), Some(c)) if desc.is_none() => desc = Some(c),
                _ => {}
            }
        }
        pos = tag_end + 1;
    }
    let t = clean(&og_title.or(title).unwrap_or_default(), PREVIEW_TITLE_MAX);
    let d = clean(&og_desc.or(desc).unwrap_or_default(), PREVIEW_DESC_MAX);
    (t, d)
}

/// Attribute `name` of a tag (`lower` for matching, `orig` for the value).
fn attr(lower: &str, orig: &str, name: &str) -> Option<String> {
    let mut from = 0;
    while let Some(i) = lower[from..].find(name) {
        let at = from + i;
        from = at + name.len();
        let before_ok = at == 0 || lower.as_bytes()[at - 1].is_ascii_whitespace();
        let rest = lower[at + name.len()..].trim_start();
        if !before_ok || !rest.starts_with('=') {
            continue;
        }
        let off = lower.len() - rest.len() + 1;
        let v = orig.get(off..)?.trim_start();
        let (q, body) = match v.chars().next()? {
            '"' => ('"', &v[1..]),
            '\'' => ('\'', &v[1..]),
            _ => (' ', v),
        };
        let end = body.find(q).unwrap_or(body.len());
        return Some(body[..end].to_string());
    }
    None
}

fn clean(s: &str, max: usize) -> String {
    let mut out = String::new();
    let mut chars = s.chars().peekable();
    let mut decoded = String::new();
    while let Some(c) = chars.next() {
        if c == '&' {
            let mut ent = String::new();
            while let Some(&n) = chars.peek() {
                if n == ';' || ent.len() > 10 {
                    break;
                }
                ent.push(n);
                chars.next();
            }
            if chars.peek() == Some(&';') {
                chars.next();
                let r = match ent.as_str() {
                    "amp" => Some('&'),
                    "lt" => Some('<'),
                    "gt" => Some('>'),
                    "quot" => Some('"'),
                    "#39" | "apos" => Some('\''),
                    e if e.starts_with("#x") || e.starts_with("#X") => u32::from_str_radix(&e[2..], 16).ok().and_then(char::from_u32),
                    e if e.starts_with('#') => e[1..].parse().ok().and_then(char::from_u32),
                    _ => None,
                };
                match r {
                    Some(ch) => decoded.push(ch),
                    None => {
                        decoded.push('&');
                        decoded.push_str(&ent);
                        decoded.push(';');
                    }
                }
            } else {
                decoded.push('&');
                decoded.push_str(&ent);
            }
        } else {
            decoded.push(c);
        }
    }
    for w in decoded.split_whitespace() {
        let add = if out.is_empty() { w.len() } else { w.len() + 1 };
        if out.len() + add > max {
            for ch in format!("{}{w}", if out.is_empty() { "" } else { " " }).chars() {
                if out.len() + ch.len_utf8() > max {
                    break;
                }
                out.push(ch);
            }
            // the separator fitted but nothing of the word did (fuzz finding, preview_html)
            while out.ends_with(' ') {
                out.pop();
            }
            break;
        }
        if !out.is_empty() {
            out.push(' ');
        }
        out.push_str(w);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chunked bodies: what a server sends in pieces is whole again, cut off anywhere it is what
    /// came, and no size that a page makes up is taken for more than that.
    #[test]
    fn a_chunked_body_is_joined_and_its_sizes_are_not_believed() {
        let page = b"<title>Joined</title>\r\n<p>0\r\n\r\n";
        for n in 1..=page.len() {
            let mut b = Vec::new();
            for c in page.chunks(n) {
                b.extend(format!("{:x};name=value\r\n", c.len()).bytes().chain(c.iter().copied()).chain(*b"\r\n"));
            }
            let all = b.len();
            b.extend(b"0\r\nTrailer: x\r\n\r\n");
            assert_eq!(dechunk(&b), page, "in pieces of {n}");
            for cut in 0..all {
                assert!(page.starts_with(&dechunk(&b[..cut])), "in pieces of {n}, cut at {cut}");
            }
        }
        let max = format!("{:x}", usize::MAX);
        for size in [&max[..], &max[1..], "fffffffffffffffe", "7fffffffffffffff", "ffffffff", "fffffff0", "100", "3"] {
            assert_eq!(dechunk(format!("2\r\nab\r\n{size}\r\ncde").as_bytes()), b"abcde", "{size}");
        }
        // no number, one that fits no `usize`, and nothing at all: the body ends there
        for size in ["", " ", "x", "-1", "0", "0x3", "10000000000000000", "\u{e9}"] {
            assert_eq!(dechunk(format!("2\r\nab\r\n{size}\r\ncde").as_bytes()), b"ab", "{size:?}");
        }
        for b in ["", "\r", "\r\n", "3", "3\r", "3\r\n"] {
            assert!(dechunk(b.as_bytes()).is_empty(), "{b:?}");
        }
    }

    #[test]
    fn addresses() {
        for s in ["127.0.0.1", "10.0.0.5", "169.254.1.1", "172.16.0.1", "192.168.1.1", "100.64.0.1", "0.0.0.0", "224.0.0.1", "::1", "fe80::1", "fd00::1", "::ffff:127.0.0.1", "64:ff9b::a00:1", "2001:db8::1", "::"] {
            assert!(!is_public(s.parse().unwrap()), "{s}");
        }
        for s in ["93.184.216.34", "1.1.1.1", "2606:4700::1111", "::ffff:8.8.8.8"] {
            assert!(is_public(s.parse().unwrap()), "{s}");
        }
    }

    #[test]
    fn urls() {
        assert_eq!(parse_url("https://example.com"), Ok(("example.com".into(), "/".into())));
        assert_eq!(parse_url("https://Example.com:443/a?b#c"), Ok(("example.com".into(), "/a?b".into())));
        assert_eq!(parse_url("http://example.com/"), Err(PreviewError::NotHttps));
        assert_eq!(parse_url("https://user@example.com/"), Err(PreviewError::BadUrl));
        assert_eq!(parse_url("https://example.com:8443/"), Err(PreviewError::BadUrl));
        assert_eq!(parse_url("https://[::1]/"), Ok(("::1".into(), "/".into())));
    }

    #[test]
    fn scanner() {
        let h = br#"<html><head><title>Plain &amp; simple</title><meta property="og:title" content="OG &quot;title&quot;"><meta name="description" content="A   page
            about &#x41;&#66;."></head></html>"#;
        assert_eq!(scan_html(h), ("OG \"title\"".into(), "A page about AB.".into()));
        let h = b"<title>Only title</title>";
        assert_eq!(scan_html(h), ("Only title".into(), String::new()));
        let long = format!("<title>{}</title>", "x".repeat(1000));
        assert_eq!(scan_html(long.as_bytes()).0.len(), 200);
        assert_eq!(scan_html(b"<<<<>>>>&&&;"), (String::new(), String::new()));
    }

    /// A page of nothing but open titles is read once, not once for each of them, which took
    /// 6 s for 1 MB (150,000 searches; release build, a busy PC).
    #[test]
    fn a_page_of_open_titles_is_read_once() {
        let page = "<title>".repeat(PREVIEW_MAX_BYTES / 7);
        let t = std::time::Instant::now();
        assert_eq!(scan_html(page.as_bytes()), (String::new(), String::new()));
        assert!(t.elapsed() < std::time::Duration::from_secs(2), "{:?}", t.elapsed());
    }

    /// The fuzz finding: a title cut at 200 bytes right after a separator ended with a space.
    #[test]
    fn truncation_leaves_no_trailing_space() {
        let input = include_bytes!("../tests/vectors/preview_html_trailing_space.bin");
        let (t, d) = scan_html(input);
        assert!(t.len() <= PREVIEW_TITLE_MAX && d.len() <= PREVIEW_DESC_MAX);
        assert!(!t.starts_with(' ') && !t.ends_with(' '), "{t:?}");
        let long = format!("<title>{} {}</title>", "a".repeat(198), "\u{fffd}".repeat(5));
        assert_eq!(scan_html(long.as_bytes()).0, "a".repeat(198));
    }
}
