//! Everything the program says goes through here, so that nothing private gets out: the results
//! are posted on a public issue. A radio address, or a system's own id of a device with an
//! address in it, is masked even if a system's error text brings it.

use std::{
    collections::HashMap,
    fs::File,
    io::Write,
    sync::Mutex,
    time::Instant,
};

pub struct Out {
    start: Instant,
    inner: Mutex<Inner>,
}

struct Inner {
    file: Option<File>,
    rows: Vec<(String, String)>,
    names: HashMap<u32, usize>,
    quiet: bool,
}

impl Out {
    pub fn new(file: Option<File>, quiet: bool) -> Self {
        Self {
            start: Instant::now(),
            inner: Mutex::new(Inner { file, rows: Vec::new(), names: HashMap::new(), quiet }),
        }
    }

    pub fn line(&self, text: &str) {
        let mut i = self.inner.lock().unwrap();
        let text = format!("{:9.3}  {}", self.start.elapsed().as_secs_f64(), scrub(text));
        if !i.quiet {
            println!("{text}");
        }
        if let Some(f) = &mut i.file {
            let _ = writeln!(f, "{text}");
        }
    }

    /// One result: said at once, and again in the table at the end.
    pub fn row(&self, what: &str, value: &str) {
        self.line(&format!("RESULT {what}: {value}"));
        self.inner.lock().unwrap().rows.push((scrub(what), scrub(value)));
    }

    /// "D1", "D2", … in the order in which devices show up. Never an address or a name.
    pub fn name(&self, run: u32) -> String {
        let mut i = self.inner.lock().unwrap();
        let next = i.names.len() + 1;
        format!("D{}", *i.names.entry(run).or_insert(next))
    }

    pub fn table(&self, head: &str) -> String {
        let i = self.inner.lock().unwrap();
        let mut t = format!("### {}\n\n| Measured | Value |\n|---|---|\n", scrub(head));
        for (a, b) in &i.rows {
            t += &format!("| {} | {} |\n", a.replace('|', "/"), b.replace('|', "/"));
        }
        t
    }
}

/// Masks what looks like a radio address: twelve hex digits in a row, or six pairs of them with
/// `:`, `-` or `_` between.
pub fn scrub(text: &str) -> String {
    let c: Vec<char> = text.chars().collect();
    let hex = |i: usize| c.get(i).is_some_and(char::is_ascii_hexdigit);
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < c.len() {
        let fresh = i == 0 || !hex(i - 1);
        // Also in the middle of a word: Windows puts an address right after "BluetoothLE".
        let pairs = (0..6).all(|p| {
            hex(i + p * 3)
                && hex(i + p * 3 + 1)
                && (p == 5 || matches!(c.get(i + p * 3 + 2), Some(':' | '-' | '_')))
        });
        let run = if fresh { (i..).take_while(|&j| hex(j)).count() } else { 0 };
        if pairs {
            out += "<address>";
            i += 17;
        } else if run >= 12 {
            out += "<address>";
            i += run;
        } else {
            out.push(c[i]);
            i += 1;
        }
    }
    out
}

/// Of a sorted or unsorted set of times in ms: the middle, the 95th of a hundred, the greatest.
pub fn spread(ms: &[f64]) -> String {
    if ms.is_empty() {
        return "none".into();
    }
    let mut v = ms.to_vec();
    v.sort_by(f64::total_cmp);
    let at = |p: f64| v[((v.len() as f64 * p).ceil() as usize).clamp(1, v.len()) - 1];
    format!("p50 {} ms, p95 {} ms, max {} ms (n={})", ms1(at(0.5)), ms1(at(0.95)), ms1(at(1.0)), v.len())
}

pub fn ms1(v: f64) -> String {
    if v < 10.0 { format!("{v:.1}") } else { format!("{v:.0}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_address_gets_out() {
        for (bad, good) in [
            ("dev AA:BB:CC:11:22:33 gone", "dev <address> gone"),
            ("/org/bluez/hci0/dev_AA_BB_CC_11_22_33/service0010", "/org/bluez/hci0/dev_<address>/service0010"),
            ("BluetoothLE#BluetoothLE00:1a:7d:da:71:13-5e:01:02:03:04:05", "BluetoothLE#BluetoothLE<address>-<address>"),
            ("addr 5e0102030405.", "addr <address>."),
            ("0x00005e0102030405", "0x<address>"),
            ("aa-bb-cc-dd-ee-ff", "<address>"),
        ] {
            assert_eq!(scrub(bad), good);
        }
    }

    #[test]
    fn ordinary_text_stays() {
        for t in ["RESULT up: 81.4 kB/s, 0 of 1234567 lost", "error 0x80070005", "p50 12 ms", "12:30:15", "status 133"] {
            assert_eq!(scrub(t), t);
        }
    }

    #[test]
    fn a_device_keeps_its_name() {
        let o = Out::new(None, true);
        assert_eq!([o.name(9), o.name(4), o.name(9)], ["D1", "D2", "D1"]);
    }

    #[test]
    fn the_spread_names_values_that_were_measured() {
        let v: Vec<f64> = (1..=100).rev().map(f64::from).collect();
        assert_eq!(spread(&v), "p50 50 ms, p95 95 ms, max 100 ms (n=100)");
        assert_eq!(spread(&[3.0]), "p50 3.0 ms, p95 3.0 ms, max 3.0 ms (n=1)");
        assert_eq!(spread(&[]), "none");
    }
}
