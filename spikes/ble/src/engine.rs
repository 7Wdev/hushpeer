//! The tests themselves, the same over every radio. `android/.../Engine.java` is the same in
//! Java, so either end can be a phone or a PC.

use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU16, AtomicU64, Ordering},
        mpsc::{Receiver, RecvTimeoutError, channel},
    },
    thread,
    time::{Duration, Instant},
};

use crate::{
    out::{Out, ms1, spread},
    radio::{Fail, Link, Mode, Radio, Sighting},
    wire::*,
};

const SECOND: Duration = Duration::from_secs(1);

pub fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

/// A link with frames on it. A thread of its own reads, so that every frame has the time at
/// which it came and not the one at which a test got to it.
pub struct Conn {
    link: Arc<dyn Link>,
    frames: Mutex<Receiver<(Frame, Instant)>>,
    write: Mutex<()>,
    skipped: Arc<AtomicU64>,
    stop: Arc<AtomicBool>,
    stream: AtomicU16,
}

impl Conn {
    pub fn new(link: Arc<dyn Link>) -> Self {
        let (tx, rx) = channel();
        let skipped = Arc::new(AtomicU64::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (l, k, s) = (link.clone(), skipped.clone(), stop.clone());
        thread::spawn(move || {
            let mut d = Deframer::default();
            while !s.load(Ordering::Relaxed) {
                match l.recv(SECOND / 2) {
                    Ok(Some(piece)) => {
                        let at = Instant::now();
                        for f in d.push(&piece) {
                            if tx.send((f, at)).is_err() {
                                return;
                            }
                        }
                        k.store(d.skipped, Ordering::Relaxed);
                    }
                    Ok(None) => {}
                    Err(_) => return,
                }
            }
        });
        Self { link, frames: Mutex::new(rx), write: Mutex::new(()), skipped, stop, stream: AtomicU16::new(0) }
    }

    pub fn send(&self, f: &Frame) -> Result<(), Fail> {
        let raw = f.encode();
        // One frame at a time: two threads send when data goes both ways.
        let _one = self.write.lock().unwrap();
        for piece in raw.chunks(self.link.piece().clamp(1, FRAME)) {
            self.link.send(piece)?;
        }
        Ok(())
    }

    /// The next frame, whatever it is.
    fn next(&self, wait: Duration) -> Result<Option<(Frame, Instant)>, Fail> {
        match self.frames.lock().unwrap().recv_timeout(wait) {
            Ok(f) => Ok(Some(f)),
            Err(RecvTimeoutError::Timeout) => Ok(None),
            Err(RecvTimeoutError::Disconnected) => Err("the link is gone".into()),
        }
    }

    /// The next frame of this kind on this stream; others are dropped.
    fn wait(&self, kind: u8, stream: u16, seq: Option<u32>, wait: Duration) -> Result<Instant, Fail> {
        let end = Instant::now() + wait;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            if let Some((f, at)) = self.next(left)?
                && f.kind == kind
                && f.stream == stream
                && seq.is_none_or(|s| s == f.seq)
            {
                return Ok(at);
            }
        }
        Err(format!("no answer within {} s", wait.as_secs()))
    }

    fn stream(&self) -> u16 {
        self.stream.fetch_add(1, Ordering::Relaxed) + 1
    }

    /// The first bytes there and back.
    pub fn hello(&self) -> Result<f64, Fail> {
        let s = self.stream();
        let t = Instant::now();
        // Again after 2 s: a peripheral may not have been ready for the first one.
        for _ in 0..5 {
            self.send(&Frame::new(HELLO, s, 0, 0))?;
            match self.wait(HELLO, s, None, 2 * SECOND) {
                Ok(at) => return Ok(ms(at - t)),
                Err(e) if e.starts_with("no answer") => {}
                Err(e) => return Err(e),
            }
        }
        Err("no first answer within 10 s".into())
    }

    /// One 512 B frame there and one back, `n` times.
    pub fn pings(&self, n: u32) -> Result<Vec<f64>, Fail> {
        let s = self.stream();
        let mut out = Vec::new();
        for i in 0..n {
            let t = Instant::now();
            self.send(&Frame::new(PING, s, i, 0))?;
            if let Ok(at) = self.wait(PONG, s, Some(i), 5 * SECOND) {
                out.push(ms(at - t));
            }
            thread::sleep(SECOND / 20);
        }
        Ok(out)
    }

    /// Three frames there and three back, as the first two messages of an HLink (HLD §7.1).
    /// No cryptography, so the real one takes that much longer.
    pub fn shape(&self) -> Result<f64, Fail> {
        let s = self.stream();
        let t = Instant::now();
        for i in 0..3 {
            self.send(&Frame::new(SHAPE, s, i, 0))?;
        }
        Ok(ms(self.wait(SHAPE_BACK, s, Some(2), 10 * SECOND)? - t))
    }

    /// Full speed for `time`: `up` from here to there, `down` the other way, or both at once.
    pub fn flow(&self, time: Duration, up: bool, down: bool) -> Result<Flow, Fail> {
        let s = self.stream();
        let (mut asked, mut pinged) = (HashMap::new(), 0u32);
        let start = Instant::now();
        if down {
            self.send(&Frame::new(GO, s, 0, time.as_millis() as u32))?;
        }
        let mut total = 0;
        if up {
            while start.elapsed() < time {
                self.send(&Frame::new(DATA, s, total, 0))?;
                total += 1;
                // How long a frame waits behind the others: the age of a queue at full speed.
                if start.elapsed() > SECOND / 2 * pinged {
                    asked.insert(pinged, Instant::now());
                    self.send(&Frame::new(PING, s, pinged, 0))?;
                    pinged += 1;
                }
            }
            self.send(&Frame::new(END, s, total, 0))?;
        }
        let mut got = Got::default();
        let mut out = Flow::default();
        let mut quiet = Instant::now();
        let end = Instant::now() + time + 30 * SECOND;
        while (up && out.up.is_none()) || (down && out.down.is_none()) {
            if Instant::now() > end {
                return Err("the data did not end in time".into());
            }
            let Some((f, at)) = self.next(SECOND)? else {
                if quiet.elapsed() > 5 * SECOND {
                    // The end or the answer got lost. Asking again is harmless.
                    if up && out.up.is_none() {
                        self.send(&Frame::new(END, s, total, 0))?;
                    }
                    if down && out.down.is_none() && got.frames > 0 {
                        out.down = Some(got.done(got.next));
                    }
                    quiet = Instant::now();
                }
                continue;
            };
            quiet = Instant::now();
            if f.stream != s {
                continue;
            }
            match f.kind {
                DATA => got.take(f.seq, at),
                END => out.down = Some(got.done(f.seq)),
                RESULT => out.up = Stats::from_body(&f.body),
                PONG => {
                    if let Some(t) = asked.remove(&f.seq) {
                        out.queued.push(ms(at - t));
                    }
                }
                _ => {}
            }
        }
        Ok(out)
    }

    pub fn close(&self) {
        let _ = self.send(&Frame::new(BYE, 0, 0, 0));
        self.stop.store(true, Ordering::Relaxed);
        self.link.close();
    }
}

impl Drop for Conn {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
        self.link.close();
    }
}

#[derive(Default)]
pub struct Flow {
    pub up: Option<Stats>,
    pub down: Option<Stats>,
    pub queued: Vec<f64>,
}

/// Counted where the data arrives, by the clock there.
#[derive(Default, Clone)]
struct Got {
    frames: u32,
    next: u32,
    late: u32,
    first: Option<Instant>,
    last: Option<Instant>,
    gap: Duration,
}

impl Got {
    fn take(&mut self, seq: u32, at: Instant) {
        self.frames += 1;
        if seq < self.next {
            self.late += 1;
        }
        self.next = self.next.max(seq + 1);
        self.first.get_or_insert(at);
        if let Some(l) = self.last {
            self.gap = self.gap.max(at - l);
        }
        self.last = Some(at);
    }

    fn done(&self, sent: u32) -> Stats {
        let time = match (self.first, self.last) {
            (Some(a), Some(b)) => b - a,
            _ => Duration::ZERO,
        };
        Stats { sent, frames: self.frames, late: self.late, us: time.as_micros() as u32, gap_us: self.gap.as_micros() as u32 }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stats {
    pub sent: u32,
    pub frames: u32,
    /// Frames that came after a later one, or twice.
    pub late: u32,
    pub us: u32,
    pub gap_us: u32,
}

impl Stats {
    fn to_body(self) -> Vec<u8> {
        [self.sent, self.frames, self.late, self.us, self.gap_us].iter().flat_map(|v| v.to_be_bytes()).collect()
    }

    fn from_body(b: &[u8]) -> Option<Self> {
        let v: Vec<u32> = b.get(..20)?.chunks(4).map(be32).collect();
        Some(Self { sent: v[0], frames: v[1], late: v[2], us: v[3], gap_us: v[4] })
    }

    /// kB/s of whole 512 B frames, from the first that came to the last.
    pub fn rate(&self) -> f64 {
        if self.us == 0 { 0.0 } else { f64::from(self.frames.saturating_sub(1)) * FRAME as f64 * 1000.0 / f64::from(self.us) }
    }

    pub fn say(&self) -> String {
        format!(
            "{:.1} kB/s ({:.0} kbit/s), {} of {} frames lost, {} out of order, longest gap {} ms",
            self.rate(),
            self.rate() * 8.0,
            self.sent.saturating_sub(self.frames),
            self.sent,
            self.late,
            self.gap_us / 1000,
        )
    }
}

/// The other end of every test. Returns when the link ends.
pub fn answer(conn: &Arc<Conn>) {
    let mut got = Got::default();
    let mut stream = 0;
    let mut gone = HashSet::new();
    let mut quiet = Instant::now();
    loop {
        let (f, at) = match conn.next(SECOND) {
            Ok(Some(x)) => x,
            Ok(None) if quiet.elapsed() < 120 * SECOND => continue,
            _ => return,
        };
        quiet = Instant::now();
        if matches!(f.kind, DATA | END) && f.stream != stream {
            stream = f.stream;
            got = Got::default();
        }
        let done = match f.kind {
            HELLO => conn.send(&Frame::new(HELLO, f.stream, 0, 0)),
            PING => conn.send(&Frame::new(PONG, f.stream, f.seq, 0)),
            SHAPE if f.seq == 2 => (0..3).try_for_each(|i| conn.send(&Frame::new(SHAPE_BACK, f.stream, i, 0))),
            GO if gone.insert(f.stream) => {
                let (c, time) = (conn.clone(), Duration::from_millis(f.arg.min(600_000).into()));
                thread::spawn(move || {
                    let (start, mut n) = (Instant::now(), 0);
                    while start.elapsed() < time {
                        if c.send(&Frame::new(DATA, f.stream, n, 0)).is_err() {
                            return;
                        }
                        n += 1;
                    }
                    let _ = c.send(&Frame::new(END, f.stream, n, 0));
                });
                Ok(())
            }
            DATA => {
                got.take(f.seq, at);
                Ok(())
            }
            END => conn.send(&Frame { body: got.done(f.seq).to_body(), ..Frame::new(RESULT, f.stream, 0, 0) }),
            BYE => return,
            _ => Ok(()),
        };
        if done.is_err() {
            return;
        }
    }
}

/// What a scan has heard, by device.
pub struct Ear {
    last: Mutex<HashMap<u32, Sighting>>,
    heard: Condvar,
    own: u32,
}

impl Ear {
    pub fn start(radio: &dyn Radio, own: u32) -> Result<Arc<Self>, Fail> {
        let rx = radio.scan()?;
        let ear = Arc::new(Self { last: Mutex::new(HashMap::new()), heard: Condvar::new(), own });
        let e = ear.clone();
        thread::spawn(move || {
            for s in rx {
                if s.tag.run != e.own {
                    e.last.lock().unwrap().insert(s.tag.run, s);
                    e.heard.notify_all();
                }
            }
        });
        Ok(ear)
    }

    /// The next advertisement after `after`, of `run` or of anybody.
    pub fn wait(&self, run: Option<u32>, after: Instant, wait: Duration) -> Option<Sighting> {
        let end = Instant::now() + wait;
        let mut last = self.last.lock().unwrap();
        loop {
            if let Some(s) = last.values().find(|s| s.at > after && run.is_none_or(|r| r == s.tag.run)) {
                return Some(*s);
            }
            let left = end.checked_duration_since(Instant::now())?;
            last = self.heard.wait_timeout(last, left).unwrap().0;
        }
    }

    pub fn devices(&self) -> Vec<Sighting> {
        self.last.lock().unwrap().values().copied().collect()
    }
}

/// The connection, its link, and after how many ms the link was ready and the first answer came.
type Open = (Arc<Conn>, Arc<dyn Link>, f64, f64);

pub struct Ctx {
    pub radio: Arc<dyn Radio>,
    pub out: Arc<Out>,
    pub run: u32,
}

impl Ctx {
    /// Serves until the program ends; a new slot every `slot`, if any.
    pub fn serve(self: &Arc<Self>, slot: Option<(Duration, bool)>) -> Result<(), Fail> {
        let links = self.radio.serve(self.run)?;
        self.out.line("advertising and serving");
        let me = self.clone();
        thread::spawn(move || {
            for (n, link) in links.into_iter().enumerate() {
                let me = me.clone();
                thread::spawn(move || {
                    let start = Instant::now();
                    me.out.line(&format!("link {} came in: {}", n + 1, facts(&link.facts())));
                    let conn = Arc::new(Conn::new(link.clone()));
                    answer(&conn);
                    me.out.line(&format!(
                        "link {} ended after {:.1} s: {}, {} bytes in no whole frame",
                        n + 1,
                        start.elapsed().as_secs_f64(),
                        facts(&link.facts()),
                        conn.skipped.load(Ordering::Relaxed)
                    ));
                });
            }
        });
        if let Some((every, restart)) = slot {
            let me = self.clone();
            thread::spawn(move || {
                for n in 1..=u16::MAX {
                    thread::sleep(every);
                    let t = Instant::now();
                    match me.radio.set_slot(n, restart) {
                        Ok(()) => me.out.line(&format!("slot {n}, {} ms", ms1(ms(t.elapsed())))),
                        Err(e) => me.out.line(&format!("slot {n} failed: {e}")),
                    }
                }
            });
        }
        Ok(())
    }

    fn find(&self, ear: &Ear, run: Option<u32>, wait: Duration) -> Result<(Sighting, f64), Fail> {
        let t = Instant::now();
        let s = ear.wait(run, t, wait).ok_or_else(|| format!("nobody found within {} s", wait.as_secs()))?;
        Ok((s, ms(s.at - t)))
    }

    /// Connects and gets the first answer: when the link was ready, and when the answer came.
    fn open(&self, to: &Sighting, mode: Mode) -> Result<Open, Fail> {
        let t = Instant::now();
        let link = self.radio.connect(to, mode)?;
        let ready = ms(t.elapsed());
        let conn = Arc::new(Conn::new(link.clone()));
        conn.hello()?;
        Ok((conn, link, ready, ms(t.elapsed())))
    }

    /// Everything about one pair of devices: find, connect, answer times, speed, and coming back.
    pub fn measure(&self, mode: Mode, time: Duration, rounds: u32) -> Result<(), Fail> {
        let m = mode.name();
        let ear = Ear::start(&*self.radio, self.run)?;
        let (peer, found) = self.find(&ear, None, 60 * SECOND)?;
        self.out.row(&format!("{m}: found"), &format!("{} after {} ms, {} dBm", self.out.name(peer.tag.run), ms1(found), peer.rssi));
        let (conn, link, ready, first) = self.open(&peer, mode)?;
        // A scan takes air time, so the plain numbers are without one.
        self.radio.stop_scan();
        self.out.row(&format!("{m}: connected, first answer"), &format!("{} ms, {} ms", ms1(ready), ms1(first)));
        self.out.row(&format!("{m}: 512 B there and back"), &spread(&conn.pings(20)?));
        let shapes = (0..5).map(|_| conn.shape()).collect::<Result<Vec<_>, _>>()?;
        self.out.row(&format!("{m}: 3 frames there, 3 back"), &spread(&shapes));
        self.flows(&conn, m, "", time)?;
        // The system may have changed the interval meanwhile, so the facts come last.
        self.out.row(&format!("{m}: the link"), &facts(&link.facts()));
        let ear = Ear::start(&*self.radio, self.run)?;
        let f = conn.flow(time, true, true)?;
        self.say_flow(&f, m, " both ways while scanning");
        conn.close();
        self.again(&ear, peer, mode, rounds, false)?;
        self.again(&ear, peer, mode, rounds, true)?;
        self.radio.stop_scan();
        Ok(())
    }

    fn flows(&self, conn: &Conn, m: &str, what: &str, time: Duration) -> Result<(), Fail> {
        self.say_flow(&conn.flow(time, true, false)?, m, what);
        self.say_flow(&conn.flow(time, false, true)?, m, what);
        self.say_flow(&conn.flow(time, true, true)?, m, " both ways at once");
        Ok(())
    }

    fn say_flow(&self, f: &Flow, m: &str, what: &str) {
        if let Some(s) = &f.up {
            self.out.row(&format!("{m}: to the peer{what}"), &s.say());
            self.out.row(&format!("{m}: there and back at full speed{what}"), &spread(&f.queued));
        }
        if let Some(s) = &f.down {
            self.out.row(&format!("{m}: from the peer{what}"), &s.say());
        }
    }

    /// Coming back after a break: either by hearing the peer again, or by dialling the address
    /// it had before at once.
    fn again(&self, ear: &Ear, mut peer: Sighting, mode: Mode, rounds: u32, blind: bool) -> Result<(), Fail> {
        let (mut founds, mut readys, mut firsts) = (Vec::new(), Vec::new(), Vec::new());
        let mut fails = Fails::default();
        for _ in 0..rounds {
            let mut found = 0.0;
            if !blind {
                match self.find(ear, Some(peer.tag.run), 30 * SECOND) {
                    Ok((s, f)) => (peer, found) = (s, f),
                    Err(e) => {
                        fails.add(e);
                        continue;
                    }
                }
            }
            match self.open(&peer, mode) {
                Ok((c, _, ready, first)) => {
                    founds.push(found);
                    readys.push(ready);
                    firsts.push(found + first);
                    c.close();
                }
                Err(e) => fails.add(e),
            }
            thread::sleep(SECOND / 5);
        }
        let how = if blind { "back at the old address" } else { "back after hearing it" };
        if !blind {
            self.out.row(&format!("{}: {how}, heard", mode.name()), &spread(&founds));
        }
        self.out.row(&format!("{}: {how}, connected", mode.name()), &spread(&readys));
        self.out.row(&format!("{}: {how}, first answer", mode.name()), &spread(&firsts));
        self.out.row(&format!("{}: {how}, failed", mode.name()), &fails.say(rounds));
        Ok(())
    }

    /// A visit every `every`: for a phone whose screen is off, or whose app is in the background.
    pub fn cycle(&self, mode: Mode, every: Duration, total: Duration) -> Result<(), Fail> {
        let ear = Ear::start(&*self.radio, self.run)?;
        let start = Instant::now();
        let (mut founds, mut firsts, mut pings) = (Vec::new(), Vec::new(), Vec::new());
        let mut fails = Fails::default();
        let (mut run, mut turns) = (None, 0);
        while start.elapsed() < total {
            let turn = Instant::now();
            turns += 1;
            let done = self.find(&ear, run, every.max(10 * SECOND)).and_then(|(peer, found)| {
                run = Some(peer.tag.run);
                let (c, _, _, first) = self.open(&peer, mode)?;
                let p = c.pings(5)?;
                c.close();
                Ok((found, first, p))
            });
            match done {
                Ok((found, first, p)) => {
                    self.out.line(&format!("turn {turns}: heard {} ms, first answer {} ms, then {}", ms1(found), ms1(first), spread(&p)));
                    founds.push(found);
                    firsts.push(first);
                    pings.extend(p);
                }
                Err(e) => {
                    self.out.line(&format!("turn {turns}: {e}"));
                    fails.add(e);
                }
            }
            thread::sleep(every.saturating_sub(turn.elapsed()));
        }
        self.radio.stop_scan();
        self.out.row("visits: heard after", &spread(&founds));
        self.out.row("visits: first answer after the dial", &spread(&firsts));
        self.out.row("visits: 512 B there and back", &spread(&pings));
        self.out.row("visits: failed", &fails.say(turns));
        Ok(())
    }

    /// Links to several devices at once: is the speed one per link or one for the whole radio?
    pub fn fan(&self, mode: Mode, peers: usize, time: Duration) -> Result<(), Fail> {
        let ear = Ear::start(&*self.radio, self.run)?;
        let start = Instant::now();
        while ear.devices().len() < peers {
            if start.elapsed() > 60 * SECOND {
                return Err(format!("only {} of {peers} devices found within 60 s", ear.devices().len()));
            }
            thread::sleep(SECOND / 5);
        }
        let mut conns = Vec::new();
        for s in ear.devices().iter().take(peers) {
            let (s, _) = self.find(&ear, Some(s.tag.run), 30 * SECOND)?;
            conns.push((self.out.name(s.tag.run), self.open(&s, mode)?.0));
        }
        self.radio.stop_scan();
        for (up, down, what) in [(true, false, "to"), (false, true, "from")] {
            let all: Vec<_> = thread::scope(|s| {
                let h: Vec<_> = conns.iter().map(|(n, c)| (n, s.spawn(move || c.flow(time, up, down)))).collect();
                h.into_iter().map(|(n, h)| (n, h.join().unwrap())).collect()
            });
            let mut sum = 0.0;
            for (n, f) in all {
                let f = f?;
                let s = f.up.or(f.down).ok_or("no numbers came")?;
                sum += s.rate();
                self.out.row(&format!("{}: {peers} links at once, {what} {n}", mode.name()), &s.say());
            }
            self.out.row(&format!("{}: {peers} links at once, {what} all", mode.name()), &format!("{sum:.1} kB/s"));
        }
        for (_, c) in conns {
            c.close();
        }
        Ok(())
    }

    /// Listens only: how often a device is heard, and whether its address and its data change
    /// together. If they don't, a listener can follow the device from one to the next.
    pub fn watch(&self, total: Duration) -> Result<(), Fail> {
        let rx = self.radio.scan()?;
        let start = Instant::now();
        let mut all: HashMap<u32, Seen> = HashMap::new();
        while let Some(left) = total.checked_sub(start.elapsed()) {
            match rx.recv_timeout(left.min(SECOND)) {
                Ok(s) if s.tag.run != self.run => {
                    let name = self.out.name(s.tag.run);
                    if let Some(note) = all.entry(s.tag.run).or_default().take(&s) {
                        self.out.line(&format!("{name}: {note}"));
                    }
                }
                Err(RecvTimeoutError::Disconnected) => return Err("the scan stopped".into()),
                _ => {}
            }
        }
        self.radio.stop_scan();
        if all.is_empty() {
            self.out.row("watch", "nobody heard");
        }
        for (run, s) in &all {
            let n = self.out.name(*run);
            for (what, v) in s.say(total) {
                self.out.row(&format!("watch {n}: {what}"), &v);
            }
        }
        Ok(())
    }
}

#[derive(Default)]
struct Fails(HashMap<String, u32>);

impl Fails {
    fn add(&mut self, e: Fail) {
        *self.0.entry(e).or_default() += 1;
    }

    fn say(&self, of: u32) -> String {
        let mut v: Vec<_> = self.0.iter().map(|(e, n)| format!("{n}× {e}")).collect();
        v.sort();
        let n: u32 = self.0.values().sum();
        if n == 0 { format!("0 of {of}") } else { format!("{n} of {of}: {}", v.join("; ")) }
    }
}

/// One device as a listener sees it.
#[derive(Default)]
pub struct Seen {
    last: Option<Sighting>,
    /// When each address was first heard, and the slots heard under it.
    addresses: HashMap<u64, HashSet<u16>>,
    slots: HashMap<u16, HashSet<u64>>,
    lives: Vec<f64>,
    since: Option<Instant>,
    gaps: Vec<f64>,
    rssi: Vec<f64>,
    kinds: HashSet<u8>,
    named: u32,
    clean: u32,
    linkable: u32,
}

impl Seen {
    pub fn take(&mut self, s: &Sighting) -> Option<String> {
        self.rssi.push(s.rssi.into());
        self.kinds.insert(s.address_kind);
        self.named += u32::from(s.named);
        let new_address = !self.addresses.contains_key(&s.address);
        let new_slot = !self.slots.contains_key(&s.tag.slot);
        self.addresses.entry(s.address).or_default().insert(s.tag.slot);
        self.slots.entry(s.tag.slot).or_default().insert(s.address);
        let before = self.last.replace(*s);
        let Some(before) = before else {
            self.since = Some(s.at);
            return Some(format!("heard first, {} dBm", s.rssi));
        };
        self.gaps.push(ms(s.at.saturating_duration_since(before.at)));
        if !new_address && !new_slot {
            return None;
        }
        if new_address && let Some(t) = self.since.replace(s.at) {
            self.lives.push((s.at - t).as_secs_f64());
        }
        Some(match (new_address, new_slot) {
            (true, true) => {
                self.clean += 1;
                format!("new address and new data together, silent for {} ms", ms1(*self.gaps.last()?))
            }
            (true, false) => {
                self.linkable += 1;
                "new address with the old data: it can be followed".into()
            }
            _ => {
                self.linkable += 1;
                "new data at the old address: it can be followed".into()
            }
        })
    }

    fn say(&self, total: Duration) -> Vec<(&'static str, String)> {
        let mut r = self.rssi.clone();
        r.sort_by(f64::total_cmp);
        let kind = |k: &u8| ["public", "random", "unknown"][usize::from(*k).min(2)];
        let mut kinds: Vec<_> = self.kinds.iter().map(kind).collect();
        kinds.sort_unstable();
        let lives: Vec<String> = self.lives.iter().map(|s| format!("{s:.0} s")).collect();
        vec![
            ("heard", format!("{} times in {} s, median {:.0} dBm", self.rssi.len(), total.as_secs(), r[r.len() / 2])),
            ("time between two", spread(&self.gaps)),
            ("addresses", format!("{} ({}); each lasted: {}", self.addresses.len(), kinds.join(", "), if lives.is_empty() { "the whole time".into() } else { lives.join(", ") })),
            ("gives its name away", if self.named == 0 { "no".into() } else { format!("yes, in {} of {}", self.named, self.rssi.len()) }),
            ("changes", format!("{} of address and data together, {} of one alone", self.clean, self.linkable)),
        ]
    }
}

pub fn facts(f: &[(&'static str, String)]) -> String {
    f.iter().map(|(k, v)| format!("{k} {v}")).collect::<Vec<_>>().join(", ")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tcp::TcpRadio;

    fn ctx(port: u16, others: &[u16], piece: usize, lose: u32) -> Arc<Ctx> {
        let radio = Arc::new(TcpRadio::new(port, others.to_vec(), piece, lose));
        Arc::new(Ctx { radio, out: Arc::new(Out::new(None, true)), run: 0x1000 + u32::from(port) })
    }

    fn dial(a: &Ctx) -> Arc<Conn> {
        let ear = Ear::start(&*a.radio, a.run).unwrap();
        let (s, _) = a.find(&ear, None, 5 * SECOND).unwrap();
        a.radio.stop_scan();
        a.open(&s, Mode::Gatt).unwrap().0
    }

    #[test]
    fn a_whole_measurement_runs_and_says_every_number() {
        let b = ctx(47101, &[], 509, 0);
        b.serve(None).unwrap();
        let a = ctx(47102, &[47101], 509, 0);
        a.measure(Mode::Gatt, SECOND / 2, 3).unwrap();
        let t = a.out.table("x");
        for want in ["found", "connected, first answer", "512 B there and back", "3 frames there, 3 back", "to the peer",
            "from the peer", "both ways at once", "while scanning", "back after hearing it, first answer", "back at the old address"]
        {
            assert!(t.contains(want), "{want} is missing in\n{t}");
        }
        assert!(!t.contains("none"), "{t}");
        assert_eq!(t.matches("failed | 0 of 3").count(), 2, "{t}");
        assert_eq!(t.matches(" 0 of ").count() - 2, t.matches("frames lost").count(), "a frame got lost on a socket:\n{t}");
    }

    #[test]
    fn lost_pieces_are_counted_and_stop_nothing() {
        // Every 50th piece is lost in each direction: with 244 B pieces that hits about 6 % of frames.
        let b = ctx(47111, &[], 244, 50);
        b.serve(None).unwrap();
        let c = dial(&ctx(47112, &[47111], 244, 50));
        let f = c.flow(SECOND / 5, true, true).unwrap();
        for s in [f.up.unwrap(), f.down.unwrap()] {
            let lost = f64::from(s.sent - s.frames) / f64::from(s.sent);
            assert!(s.sent > 200, "{s:?}");
            assert!((0.03..0.15).contains(&lost), "{lost} of {s:?}");
            assert_eq!(s.late, 0);
        }
    }

    #[test]
    fn the_rate_is_the_one_at_the_receiver() {
        let s = Stats { sent: 101, frames: 101, late: 0, us: 1_000_000, gap_us: 20_000 };
        assert_eq!(s.rate(), 51.2);
        assert_eq!(Stats::from_body(&s.to_body()), Some(s));
        assert_eq!(Stats { frames: 1, us: 0, ..s }.rate(), 0.0);
    }

    #[test]
    fn a_device_in_the_middle_serves_one_and_dials_another() {
        let end = ctx(47121, &[], 509, 0);
        end.serve(None).unwrap();
        let middle = ctx(47122, &[47121], 509, 0);
        middle.serve(None).unwrap();
        let start = ctx(47123, &[47122], 509, 0);
        let (up, down) = (dial(&start), dial(&middle));
        thread::scope(|s| {
            let a = s.spawn(|| up.flow(SECOND / 5, true, true).unwrap());
            let b = s.spawn(|| down.flow(SECOND / 5, true, true).unwrap());
            for f in [a.join().unwrap(), b.join().unwrap()] {
                assert!(f.up.unwrap().frames > 10 && f.down.unwrap().frames > 10);
            }
        });
    }

    #[test]
    fn two_links_at_once_and_visits() {
        for p in [47131, 47132] {
            ctx(p, &[], 509, 0).serve(None).unwrap();
        }
        let a = ctx(47133, &[47131, 47132], 509, 0);
        a.fan(Mode::Gatt, 2, SECOND / 5).unwrap();
        assert_eq!(a.out.table("x").matches("links at once, to all").count(), 1);
        a.cycle(Mode::Gatt, SECOND / 5, SECOND).unwrap();
        assert!(a.out.table("x").contains("visits: failed | 0 of "));
    }

    #[test]
    fn a_peer_that_is_gone_is_a_failure_and_no_hang() {
        let a = ctx(47142, &[47141], 509, 0);
        let s = Sighting { address: 47141, address_kind: 1, tag: Tag { run: 1, slot: 0, psm: 0 }, rssi: 0, named: false, at: Instant::now() };
        assert!(a.open(&s, Mode::Gatt).is_err());
        let ear = Ear::start(&*a.radio, a.run).unwrap();
        assert!(a.find(&ear, None, SECOND / 5).is_err());
    }

    #[test]
    fn a_watcher_tells_a_clean_change_from_one_it_can_follow() {
        let t = Instant::now();
        let at = |address, slot, s| Sighting {
            address, address_kind: 1, tag: Tag { run: 7, slot, psm: 0 }, rssi: -60, named: false, at: t + SECOND * s,
        };
        let mut w = Seen::default();
        w.take(&at(1, 0, 0));
        assert_eq!(w.take(&at(1, 0, 1)), None);
        w.take(&at(2, 1, 60));
        assert_eq!((w.clean, w.linkable), (1, 0));
        w.take(&at(2, 2, 120)); // new data, old address
        assert_eq!((w.clean, w.linkable), (1, 1));
        w.take(&at(3, 2, 180)); // new address, old data
        assert_eq!((w.clean, w.linkable), (1, 2));
        // A late echo of an old pair changes nothing.
        assert_eq!(w.take(&at(2, 2, 181)), None);
        assert_eq!(w.lives, [60.0, 120.0]);
    }
}
