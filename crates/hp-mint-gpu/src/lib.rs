//! Postage minting on the GPU (M4 spec §15.16; owner decision of 2026-12-04, provisional for
//! orch): a compute shader that evaluates the postage function, `BLAKE3(bundle_id ‖ nonce)`, for
//! a range of nonces at once and reports the smallest one that qualifies.
//!
//! It is a `MintHelper` of `hp-crypto`: `postage_mint_parallel` runs it beside the CPU threads
//! on the same search, so each does as much as it is fast, and the nonce found is the one the CPU
//! alone would find. Nothing here is trusted: `hp-crypto` checks every nonce the helper reports
//! with the `blake3` crate, and a helper that fails or lies is dropped for that search. The
//! difficulty, the function and the stamps are unchanged; no key or other secret reaches the GPU
//! (a bundle id and nonces are on the wire anyway).
//!
//! `probe` returns nothing when there is no usable GPU, when the GPU's result for a known search
//! differs from the CPU's (a driver that miscompiles the shader), or when it is too slow to help.
//!
//! Every GPU call is made on the GPU's own thread and has a deadline (M4 spec §15.19, orch's
//! condition on Decision 12): a driver that hangs costs a search `CALL_TIMEOUT` at most. The
//! call then fails, its range is searched on the CPU, and the GPU is given up for the rest of the
//! process (an installed helper uninstalls itself).
//!
//! A lost GPU must not stop the process (the stand-in's finding on the S24, 2026-12-12): the
//! release profile has `panic = "abort"`, so a panic in wgpu ends the app. wgpu's default
//! handler for an uncaptured error panics, and so does `Device::poll` on a device that is
//! already lost. So an uncaptured error and a lost device each set `broken` (they never panic),
//! and the GPU's thread checks `broken` before every `submit`, every `poll` and every read, and
//! does not touch the device after. No fence wait is shorter than `FENCE_WAIT`: the S24's Adreno
//! driver lost the device at every probe with 250 µs waits. What remains: a loss that wgpu 30
//! first sees inside a `poll` still panics there (M4c-crypto §8, the audit list).
#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};

use hp_crypto::{MintCall, MintHelper, MintHelperFailed, MintNext, MintSource};

/// The BLAKE3 message permutation.
const PERM: [usize; 16] = [2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8];
/// Invocations per workgroup. 128, the stand-in's measurement on the S24's Adreno with the early
/// exit (option k): about 7 % faster than 64, since half the groups means half the reads of `best`;
/// 256 was the same, and 32 halved the rate. The shader's `@workgroup_size` must match.
const GROUP: u32 = 128;
/// The time one `search` call should take: short enough that a hit found elsewhere is not kept
/// waiting, long enough that the fixed cost of a call is small against it.
const CALL_TARGET: Duration = Duration::from_millis(12);
/// The span's bounds as powers of two; a GPU that needs longer than `CALL_TARGET` for 2^14 nonces
/// (about 1.4 M tries per second) is not used.
const SPAN_LOG2_MIN: u32 = 14;
const SPAN_LOG2_MAX: u32 = 22;
/// How long a call may take, waiting for the GPU's thread included, before the GPU is given up
/// for the rest of the process.
const CALL_TIMEOUT: Duration = Duration::from_secs(3);

/// The search shader: for invocation `i`, word 0 of the compression of the one 24-byte block
/// `id ‖ u64_be(hi ‖ base + i)` (flags CHUNK_START | CHUNK_END | ROOT), and the smallest `i`
/// whose word passes the mask, kept with an atomic minimum. The seven rounds are written out;
/// message words 6–15 are zero and are left out.
///
/// Round 1's steps that do not read the nonce's low word (message word 5) are the same for every
/// invocation of a call: G on columns 0, 1 and 3, and the first half of G on column 2. They are
/// done once on the CPU (`fixed_part`) and passed in as the state `p.s`; the shader starts with
/// the second half of G on column 2. That is about 6 % of the work per nonce. The function is
/// the same, and every nonce found is still checked with the `blake3` crate by `hp-crypto`.
///
/// `rotr` is `insertBits(x >> n, x, 32 - n, n)`: the shift leaves the top `n` bits zero and the
/// insert puts the low `n` bits of `x` there, a rotate in two operations where `(x >> n) |
/// (x << (32 - n))` takes three, on a GPU with a bit-field insert that does not already fuse the
/// shifts (speed-up option h). The same function.
///
/// A workgroup whose invocations all come after a hit already known skips its hashes (speed-up
/// option k, the stand-in's): one invocation reads `best` once for the group, and an invocation
/// whose index is above it returns. A skipped index cannot be the smallest hit (a smaller one is
/// known), and every index below the smallest hit is still computed, so the call's answer is the
/// same; `atomicMin` keeps the smallest. One read per group, not per invocation: an atomic load in
/// every invocation cost more than it saved on the S24's Adreno.
///
/// `best` holds `off + i`, an index from the first nonce of the search's first call on the GPU
/// (speed-up g+j): the calls of one search share it, so a call queued behind the one that found a
/// hit sees that hit and skips everything above it.
fn shader() -> String {
    let mut s = String::from(
        "struct P { s: array<vec4<u32>, 4>, id: vec4<u32>, m4: u32, base: u32, mask: u32, row: u32, off: u32, pad0: u32, pad1: u32, pad2: u32 }
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read_write> best: atomic<u32>;
var<workgroup> wbest: u32;
fn rotr(x: u32, n: u32) -> u32 { return insertBits(x >> n, x, 32u - n, n); }
fn bswap(x: u32) -> u32 { return (x >> 24u) | ((x >> 8u) & 0xff00u) | ((x << 8u) & 0xff0000u) | (x << 24u); }
@compute @workgroup_size(128)
fn main(@builtin(global_invocation_id) gid: vec3<u32>, @builtin(local_invocation_index) li: u32) {
  let i = gid.x + gid.y * p.row;
  let g = i + p.off;
  if (li == 0u) { wbest = atomicLoad(&best); }
  let wb = workgroupUniformLoad(&wbest);
  if (wb < g) { return; }
  var m: array<u32, 6>;
  m[0] = p.id.x; m[1] = p.id.y; m[2] = p.id.z; m[3] = p.id.w; m[4] = p.m4; m[5] = bswap(p.base + i);
  var s0 = p.s[0].x; var s1 = p.s[0].y; var s2 = p.s[0].z; var s3 = p.s[0].w;
  var s4 = p.s[1].x; var s5 = p.s[1].y; var s6 = p.s[1].z; var s7 = p.s[1].w;
  var s8 = p.s[2].x; var s9 = p.s[2].y; var s10 = p.s[2].z; var s11 = p.s[2].w;
  var s12 = p.s[3].x; var s13 = p.s[3].y; var s14 = p.s[3].z; var s15 = p.s[3].w;
",
    );
    let mut w: [usize; 16] = core::array::from_fn(|i| i);
    let m = |k: usize| if k < 6 { format!(" + m[{k}]") } else { String::new() };
    let first = |s: &mut String, a: usize, b: usize, c: usize, d: usize, x: usize| {
        s.push_str(&format!("  s{a} = s{a} + s{b}{}; s{d} = rotr(s{d} ^ s{a}, 16u); s{c} = s{c} + s{d}; s{b} = rotr(s{b} ^ s{c}, 12u);\n", m(x)));
    };
    let second = |s: &mut String, a: usize, b: usize, c: usize, d: usize, y: usize| {
        s.push_str(&format!("  s{a} = s{a} + s{b}{}; s{d} = rotr(s{d} ^ s{a}, 8u); s{c} = s{c} + s{d}; s{b} = rotr(s{b} ^ s{c}, 7u);\n", m(y)));
    };
    let g = |s: &mut String, a: usize, b: usize, c: usize, d: usize, x: usize, y: usize| {
        first(s, a, b, c, d, x);
        second(s, a, b, c, d, y);
    };
    for r in 0..7 {
        if r == 0 {
            // the rest of round 1's columns after `fixed_part`: the second half of G on column 2
            second(&mut s, 2, 6, 10, 14, w[5]);
        } else {
            g(&mut s, 0, 4, 8, 12, w[0], w[1]);
            g(&mut s, 1, 5, 9, 13, w[2], w[3]);
            g(&mut s, 2, 6, 10, 14, w[4], w[5]);
            g(&mut s, 3, 7, 11, 15, w[6], w[7]);
        }
        g(&mut s, 0, 5, 10, 15, w[8], w[9]);
        g(&mut s, 1, 6, 11, 12, w[10], w[11]);
        g(&mut s, 2, 7, 8, 13, w[12], w[13]);
        g(&mut s, 3, 4, 9, 14, w[14], w[15]);
        w = core::array::from_fn(|i| w[PERM[i]]);
    }
    s.push_str("  if (((s0 ^ s8) & p.mask) == 0u) { atomicMin(&best, g); }\n}\n");
    s
}

/// The state after round 1's steps that do not read message word 5 (the nonce's low word), for
/// the block `id ‖ m4 ‖ word 5` (see `shader`): G on columns 0, 1 and 3 in full, and the first half
/// of G on column 2. Message words 6 and 7 are zero.
fn fixed_part(id: &[u8; 16], m4: u32) -> [u32; 16] {
    let iv: [u32; 8] = [0x6A09_E667, 0xBB67_AE85, 0x3C6E_F372, 0xA54F_F53A, 0x510E_527F, 0x9B05_688C, 0x1F83_D9AB, 0x5BE0_CD19];
    let m: [u32; 4] = core::array::from_fn(|i| u32::from_le_bytes([id[4 * i], id[4 * i + 1], id[4 * i + 2], id[4 * i + 3]]));
    let mut s = [iv[0], iv[1], iv[2], iv[3], iv[4], iv[5], iv[6], iv[7], iv[0], iv[1], iv[2], iv[3], 0, 0, 24, 11];
    let half = |s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize, x: u32, r1: u32, r2: u32| {
        s[a] = s[a].wrapping_add(s[b]).wrapping_add(x);
        s[d] = (s[d] ^ s[a]).rotate_right(r1);
        s[c] = s[c].wrapping_add(s[d]);
        s[b] = (s[b] ^ s[c]).rotate_right(r2);
    };
    for (a, b, c, d, x, y) in [(0, 4, 8, 12, m[0], m[1]), (1, 5, 9, 13, m[2], m[3]), (3, 7, 11, 15, 0, 0)] {
        half(&mut s, a, b, c, d, x, 16, 12);
        half(&mut s, a, b, c, d, y, 8, 7);
    }
    half(&mut s, 2, 6, 10, 14, m4, 16, 12);
    s
}

/// What the GPU's thread drives: the GPU, or a stand-in in the tests (speed-up g+j). Two calls
/// may be queued at once, in call slots 0 and 1, and run in the order queued; a call keeps its
/// hits in a best slot (0 or 1), which the calls of one search share.
trait Device: Send {
    /// Queues a call: over `i < 2^log2`, the nonces `u64_be(hi ‖ lo + i)` that pass `mask` give
    /// `off + i` to an atomic minimum in best slot `b`, which is first set to none when `fresh`.
    fn submit(&mut self, c: usize, b: usize, fresh: bool, call: &Call) -> Result<(), MintHelperFailed>;
    /// Whether the call in slot `c` has ended, waiting for it at most `wait` (`None`: a check
    /// that does not wait).
    fn done(&mut self, c: usize, wait: Option<Duration>) -> Result<bool, MintHelperFailed>;
    /// Its best slot's value when the call in slot `c` ended (`None`: no hit).
    fn read(&mut self, c: usize) -> Result<Option<u32>, MintHelperFailed>;
}

/// One call's work, as `Device::submit` takes it.
struct Call {
    id: [u8; 16],
    hi: u32,
    lo: u32,
    mask: u32,
    log2: u32,
    off: u32,
}

struct Gpu {
    /// Set by an uncaptured error or a lost device: the device is not used again.
    broken: Arc<AtomicBool>,
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    /// Per call slot.
    params: [wgpu::Buffer; 2],
    read: [wgpu::Buffer; 2],
    sub: [Option<wgpu::SubmissionIndex>; 2],
    /// The mapping of `read`: 0 pending, 1 mapped, 2 failed.
    mapped: [Arc<AtomicU8>; 2],
    /// Per best slot.
    best: [wgpu::Buffer; 2],
    /// Per call slot and best slot.
    bind: [[wgpu::BindGroup; 2]; 2],
}

impl Gpu {
    /// `Err` once the device is broken: it is not touched after that, since on a lost device
    /// `poll` would panic, and the release profile aborts on a panic.
    fn ok(&self) -> Result<(), MintHelperFailed> {
        if self.broken.load(Ordering::Acquire) {
            Err(MintHelperFailed)
        } else {
            Ok(())
        }
    }
}

impl Device for Gpu {
    fn submit(&mut self, c: usize, b: usize, fresh: bool, call: &Call) -> Result<(), MintHelperFailed> {
        self.ok()?;
        let groups_log2 = call.log2.saturating_sub(GROUP.trailing_zeros());
        let row_groups = 1u32 << groups_log2.min(15);
        let rows = 1u32 << (groups_log2 - groups_log2.min(15));
        let p = params(&call.id, call.hi, call.lo, call.mask, row_groups * GROUP, call.off);
        // the writes take effect at the next submit, after the calls submitted before it
        self.queue.write_buffer(&self.params[c], 0, &p);
        if fresh {
            self.queue.write_buffer(&self.best[b], 0, &u32::MAX.to_le_bytes());
        }
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind[c][b], &[]);
            pass.dispatch_workgroups(row_groups, rows, 1);
        }
        enc.copy_buffer_to_buffer(&self.best[b], 0, &self.read[c], 0, 4);
        self.ok()?;
        let sub = self.queue.submit([enc.finish()]);
        self.mapped[c].store(0, Ordering::Release);
        let m = self.mapped[c].clone();
        self.read[c].map_async(wgpu::MapMode::Read, .., move |r| m.store(if r.is_ok() { 1 } else { 2 }, Ordering::Release));
        self.sub[c] = Some(sub);
        Ok(())
    }

    fn done(&mut self, c: usize, wait: Option<Duration>) -> Result<bool, MintHelperFailed> {
        self.ok()?;
        match self.mapped[c].load(Ordering::Acquire) {
            1 => return Ok(true),
            2 => return Err(MintHelperFailed),
            _ => {}
        }
        let sub = self.sub[c].clone().ok_or(MintHelperFailed)?;
        let how = match wait {
            Some(w) => wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(w) },
            None => wgpu::PollType::Poll,
        };
        match self.device.poll(how) {
            Ok(_) if self.ok().is_err() => Err(MintHelperFailed),
            Ok(_) => match self.mapped[c].load(Ordering::Acquire) {
                1 => Ok(true),
                2 => Err(MintHelperFailed),
                // after a wait the submission has ended and its callbacks have run
                _ if wait.is_some() => Err(MintHelperFailed),
                _ => Ok(false),
            },
            Err(wgpu::PollError::Timeout) => Ok(false),
            Err(_) => Err(MintHelperFailed),
        }
    }

    fn read(&mut self, c: usize) -> Result<Option<u32>, MintHelperFailed> {
        self.ok()?;
        let v = {
            let view = self.read[c].get_mapped_range(..).map_err(|_| MintHelperFailed)?;
            let b: [u8; 4] = view.get(..4).and_then(|x| x.try_into().ok()).ok_or(MintHelperFailed)?;
            u32::from_le_bytes(b)
        };
        self.read[c].unmap();
        self.sub[c] = None;
        Ok((v != u32::MAX).then_some(v))
    }
}

/// The shader's uniform `P`: the state after `fixed_part`, the bundle id, message word 4 (the
/// nonce's high word as the block holds it), the first low word, the mask, the row length and the
/// offset of this call's indices in `best`.
fn params(id: &[u8; 16], hi: u32, lo: u32, mask: u32, row: u32, off: u32) -> [u8; PARAMS_LEN] {
    let mut p = [0u8; PARAMS_LEN];
    for (k, w) in fixed_part(id, hi.swap_bytes()).iter().enumerate() {
        p[4 * k..4 * k + 4].copy_from_slice(&w.to_le_bytes());
    }
    p[64..80].copy_from_slice(id);
    p[80..84].copy_from_slice(&hi.swap_bytes().to_le_bytes());
    p[84..88].copy_from_slice(&lo.to_le_bytes());
    p[88..92].copy_from_slice(&mask.to_le_bytes());
    p[92..96].copy_from_slice(&row.to_le_bytes());
    p[96..100].copy_from_slice(&off.to_le_bytes());
    p
}

/// The size of `P` in the shader.
const PARAMS_LEN: usize = 112;

/// One call for the GPU's thread: the smallest `n` in `start..start + 2^log2` whose nonce
/// `u64_be(n)` passes `mask`, or a smaller hit of the same search (`key`, 0 for a call that shares
/// nothing) found by an earlier call.
struct Job {
    id: [u8; 16],
    start: u64,
    mask: u32,
    log2: u32,
    key: u64,
    reply: mpsc::SyncSender<Result<Option<u64>, MintHelperFailed>>,
}

/// The GPU's thread (speed-up g+j): up to two calls queued on the device, so the GPU does not
/// idle while one call's answer is read and the next is set up. The calls of one search share a
/// best slot (from the first nonce of the search's first call there), so a call queued behind a
/// hit of its search skips everything above it (option k). Ends when the minter is dropped, or
/// after the minter has given up.
/// The shortest wait on a GPU fence. The S24's Adreno 750 driver lost the device at every probe
/// with 250 µs waits (the stand-in's finding on `7fa29d8`); 5 ms waits run clean there.
const FENCE_WAIT: Duration = Duration::from_millis(5);
/// While a second call could be queued: how long to wait for one on the channel between checks
/// of the GPU that do not wait (`done(c, None)`), so the next call is taken soon.
const NEXT_CALL_WAIT: Duration = Duration::from_micros(250);

fn drive(mut dev: impl Device, rx: mpsc::Receiver<Job>, broken: Arc<AtomicBool>) {
    // per best slot: the search and its first nonce there
    let mut slots: [Option<(u64, u64)>; 2] = [None; 2];
    // queued on the device: the job, its call slot, its best slot and that slot's first nonce
    let mut q: std::collections::VecDeque<(Job, usize, usize, u64)> = Default::default();
    let mut open = true;
    // a call taken off the channel while waiting for the GPU, not yet queued
    let mut held: Option<Job> = None;
    loop {
        while (open || held.is_some()) && q.len() < 2 {
            let j = if let Some(j) = held.take() {
                j
            } else if q.is_empty() {
                match rx.recv() {
                    Ok(j) => j,
                    Err(_) => {
                        open = false;
                        break;
                    }
                }
            } else {
                match rx.try_recv() {
                    Ok(j) => j,
                    Err(mpsc::TryRecvError::Empty) => break,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        open = false;
                        break;
                    }
                }
            };
            // a call queued behind one that failed or timed out fails at once
            if broken.load(Ordering::Relaxed) {
                let _ = j.reply.send(Err(MintHelperFailed));
                continue;
            }
            let c = q.front().map_or(0, |f| 1 - f.1);
            let span = 1u64 << j.log2;
            let shared = (0..2).find(|&b| j.key != 0 && slots[b].is_some_and(|(k, first)| k == j.key && j.start >= first && j.start - first + span <= 1 << 32));
            let (b, fresh) = match shared {
                Some(b) => (b, false),
                // a slot no queued call uses
                None => (if q.iter().any(|x| x.2 == 0) { 1 } else { 0 }, true),
            };
            if fresh {
                slots[b] = Some((j.key, j.start));
            }
            let first = slots[b].map_or(j.start, |s| s.1);
            let call = Call { id: j.id, hi: (j.start >> 32) as u32, lo: j.start as u32, mask: j.mask, log2: j.log2, off: (j.start - first) as u32 };
            match dev.submit(c, b, fresh, &call) {
                Ok(()) => q.push_back((j, c, b, first)),
                Err(e) => {
                    broken.store(true, Ordering::Relaxed);
                    let _ = j.reply.send(Err(e));
                }
            }
        }
        let Some(&(_, c, _, _)) = q.front() else {
            if open {
                continue;
            }
            return;
        };
        // While another call could be queued: a check that does not wait, then a short wait on
        // the channel, so that call is taken soon. No fence wait shorter than `FENCE_WAIT`.
        let next = q.len() < 2 && open;
        let r = match dev.done(c, if next { None } else { Some(FENCE_WAIT) }) {
            Ok(false) => {
                if next {
                    match rx.recv_timeout(NEXT_CALL_WAIT) {
                        Ok(j) => held = Some(j),
                        Err(mpsc::RecvTimeoutError::Timeout) => {}
                        Err(mpsc::RecvTimeoutError::Disconnected) => open = false,
                    }
                }
                if broken.load(Ordering::Relaxed) {
                    // given up (a call past its deadline): the queued calls fail
                    for (j, ..) in q.drain(..) {
                        let _ = j.reply.send(Err(MintHelperFailed));
                    }
                    slots = [None; 2];
                }
                continue;
            }
            Ok(true) => dev.read(c),
            Err(e) => Err(e),
        };
        let Some((j, _, _, first)) = q.pop_front() else { continue };
        if r.is_err() {
            broken.store(true, Ordering::Relaxed);
        }
        let _ = j.reply.send(r.map(|v| v.map(|i| first + u64::from(i))));
    }
}

/// A GPU that takes part in postage searches.
pub struct GpuMinter {
    /// To the thread that drives the GPU (`drive`). It ends when this is dropped (or stays
    /// blocked in a hung driver, which no longer matters then).
    jobs: mpsc::Sender<Job>,
    /// How long a call may take (`CALL_TIMEOUT`; shorter in the tests).
    deadline: Duration,
    span_log2: u32,
    /// Set by a device error or a call that failed: every later call fails at once.
    broken: Arc<AtomicBool>,
    /// Set by `install`: giving up uninstalls the helper too.
    installed: AtomicBool,
    name: String,
    rate: f64,
}

/// The mask on word 0 for `bits` leading zero bits of the digest (as `postage_bits` counts).
fn mask(bits: u32) -> u32 {
    if bits == 0 { 0 } else { (u32::MAX << (32 - bits.min(32))).swap_bytes() }
}

/// A call sent to the GPU's thread, and when.
type Pending = (mpsc::Receiver<Result<Option<u64>, MintHelperFailed>>, Instant);

impl GpuMinter {
    /// A minter whose calls `dev` answers, on a thread of its own. `None`: no thread.
    fn new(dev: impl Device + 'static, broken: Arc<AtomicBool>, name: String, deadline: Duration) -> Option<Self> {
        let (jobs, rx) = mpsc::channel::<Job>();
        let b = broken.clone();
        std::thread::Builder::new().name("hp-mint-gpu".into()).spawn(move || drive(dev, rx, b)).ok()?;
        Some(GpuMinter { jobs, deadline, span_log2: SPAN_LOG2_MIN, broken, installed: AtomicBool::new(false), name, rate: 0.0 })
    }

    /// No more GPU calls in this process.
    fn give_up(&self) {
        self.broken.store(true, Ordering::Relaxed);
        if self.installed.swap(false, Ordering::Relaxed) {
            hp_crypto::set_mint_helper(None);
        }
    }

    /// The adapter's name and backend (for a log line; nothing about the device's owner).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Tries per second measured at `probe`, in whole calls.
    pub fn rate(&self) -> f64 {
        self.rate
    }

    /// Measurement only (`spikes/gpu-mint sweep`): the mean wall time of `calls` calls of
    /// `2^log2` nonces that cannot hit (32 bits), as `search` makes them. Over several spans,
    /// time = fixed cost per call + nonces / GPU rate, which gives the GPU's idle time between
    /// calls. `None`: the GPU did not answer, or `log2` is outside 10..=24.
    pub fn time_calls(&self, log2: u32, calls: u32) -> Option<f64> {
        if !(10..=24).contains(&log2) || calls == 0 {
            return None;
        }
        let id = [0xa5u8; 16];
        let t = Instant::now();
        for k in 0..calls {
            self.call(&id, u64::from(k) << log2, 32, log2).ok()?;
        }
        Some(t.elapsed().as_secs_f64() / f64::from(calls))
    }

    /// Sends a call to the GPU's thread.
    fn send(&self, id: &[u8; 16], start: u64, bits: u32, log2: u32, key: u64) -> Result<Pending, MintHelperFailed> {
        if self.broken.load(Ordering::Relaxed) || bits == 0 || bits > 32 {
            return Err(MintHelperFailed);
        }
        // the low word must not carry inside the range (the CPU takes such a range)
        if (start & 0xffff_ffff) + (1u64 << log2) > 1u64 << 32 {
            return Err(MintHelperFailed);
        }
        let (reply, answer) = mpsc::sync_channel(1);
        let job = Job { id: *id, start, mask: mask(bits), log2, key, reply };
        match self.jobs.send(job) {
            Ok(()) => Ok((answer, Instant::now())),
            Err(_) => {
                self.give_up();
                Err(MintHelperFailed)
            }
        }
    }

    /// A call's answer, by its deadline from when it was sent; a call that fails or misses its
    /// deadline gives the GPU up. In `stream` the second call queued counts its deadline from
    /// its send too, while it waits behind the first on the GPU's thread. That is fine while
    /// `CALL_TIMEOUT` (3 s) is far longer than two calls: `probe` sizes a call near `CALL_TARGET`
    /// and keeps no GPU whose call takes over twice that. A deadline from the GPU's own start of
    /// a call would need the GPU's thread to report that start.
    fn wait(&self, (answer, sent): Pending) -> Result<Option<u64>, MintHelperFailed> {
        let r = answer.recv_timeout(self.deadline.saturating_sub(sent.elapsed())).unwrap_or(Err(MintHelperFailed));
        if r.is_err() || self.broken.load(Ordering::Relaxed) {
            self.give_up();
            return Err(MintHelperFailed);
        }
        r
    }

    fn call(&self, id: &[u8; 16], start: u64, bits: u32, log2: u32) -> Result<Option<u64>, MintHelperFailed> {
        let p = self.send(id, start, bits, log2, 0)?;
        self.wait(p)
    }
}

impl MintHelper for GpuMinter {
    fn span(&self) -> u64 {
        1 << self.span_log2
    }

    fn search(&self, bundle_id: &[u8; 16], start: u64, bits: u32) -> Result<Option<u64>, MintHelperFailed> {
        self.call(bundle_id, start, bits, self.span_log2)
    }

    /// Two calls in flight (speed-up g+j): the next is on the GPU's thread while one runs, and the
    /// calls of one search share their hits on the GPU (see `drive`).
    fn stream(&self, src: &dyn MintSource) {
        let mut q: std::collections::VecDeque<(MintCall, Pending)> = Default::default();
        let mut ended = false;
        loop {
            while q.len() < 2 && !ended {
                match src.next(q.is_empty()) {
                    MintNext::Call(c) => match self.send(&c.bundle_id, c.start, c.bits, self.span_log2, c.search) {
                        Ok(p) => q.push_back((c, p)),
                        Err(e) => {
                            if !src.answer(c, Err(e)) {
                                return;
                            }
                        }
                    },
                    MintNext::Empty => break,
                    MintNext::End => ended = true,
                }
            }
            let Some((c, p)) = q.pop_front() else { return };
            if !src.answer(c, self.wait(p)) {
                return;
            }
        }
    }
}

/// Opens the fastest GPU, checks it against the CPU and measures it. `None`: no GPU, a GPU whose
/// results are wrong, or one too slow to help. Takes 0.1–1 s (the shader is compiled here), so
/// it is called off the engine thread, once.
pub fn probe() -> Option<Arc<GpuMinter>> {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor::new_without_display_handle());
    let adapter = pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions { power_preference: wgpu::PowerPreference::HighPerformance, ..Default::default() })).ok()?;
    let info = adapter.get_info();
    // a software rasterizer would only take CPU time from the CPU search
    if info.device_type == wgpu::DeviceType::Cpu {
        return None;
    }
    let name = format!("{} ({:?})", info.name, info.backend);
    let gpu = open(&adapter)?;
    let broken = gpu.broken.clone();
    let mut m = GpuMinter::new(gpu, broken, name, CALL_TIMEOUT)?;
    check_and_measure(&mut m)?;
    Some(Arc::new(m))
}

/// The device, the compiled shader and the buffers on `adapter`, with `broken` wired to wgpu's
/// error and device-lost callbacks.
fn open(adapter: &wgpu::Adapter) -> Option<Gpu> {
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { required_limits: wgpu::Limits::downlevel_defaults(), ..Default::default() })).ok()?;
    let broken = Arc::new(AtomicBool::new(false));
    // a validation or device error must not panic the process (wgpu's default handler panics):
    // the GPU is given up instead
    let b = broken.clone();
    device.on_uncaptured_error(Arc::new(move |_| b.store(true, Ordering::Release)));
    // nor a lost device: it is given up before any later call can reach it
    let b = broken.clone();
    device.set_device_lost_callback(move |_, _| b.store(true, Ordering::Release));
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(shader().into()) });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: None, layout: None, module: &module, entry_point: Some("main"), compilation_options: Default::default(), cache: None });
    let buf = |size, usage| device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage, mapped_at_creation: false });
    let params = [(); 2].map(|_| buf(PARAMS_LEN as u64, wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST));
    let best = [(); 2].map(|_| buf(4, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC));
    let read = [(); 2].map(|_| buf(4, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST));
    let layout = pipeline.get_bind_group_layout(0);
    let bind = [0, 1].map(|c: usize| {
        [0, 1].map(|b: usize| {
            device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: None,
                layout: &layout,
                entries: &[wgpu::BindGroupEntry { binding: 0, resource: params[c].as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: best[b].as_entire_binding() }],
            })
        })
    });
    Some(Gpu { broken, device, queue, pipeline, params, read, sub: [None, None], mapped: [Arc::default(), Arc::default()], best, bind })
}

/// Checks a new minter against the CPU and measures it, setting its span and rate. `None`: wrong
/// answers, a failed call, or too slow to help.
fn check_and_measure(m: &mut GpuMinter) -> Option<()> {
    // 1. the same answers as the CPU: for two bundle ids, the first hit of each of the first
    //    ranges at 10 bits (16 hits expected per range), with a high word on the second id
    for (k, base) in [(1u8, 0u64), (2, 5 << 32)] {
        let id: [u8; 16] = core::array::from_fn(|i| k.wrapping_mul(0x3b) ^ (i as u8).wrapping_mul(0x65));
        for r in 0..4u64 {
            let start = base + (r << SPAN_LOG2_MIN);
            let want = (start..start + (1 << SPAN_LOG2_MIN)).find(|n| hp_crypto::postage_bits(&id, &n.to_be_bytes()) >= 10);
            if m.call(&id, start, 10, SPAN_LOG2_MIN).ok()? != want {
                return None;
            }
        }
    }
    // 2. its speed, in calls that cannot hit, and from it the span of a call
    let id = [0x5au8; 16];
    let time = |log2: u32, n: u32| -> Option<f64> {
        let t = Instant::now();
        for k in 0..n {
            m.call(&id, u64::from(k) << log2, 32, log2).ok()?;
        }
        Some(t.elapsed().as_secs_f64() / f64::from(n))
    };
    let mut log2 = SPAN_LOG2_MIN;
    let mut per_call = time(log2, 3)?;
    while log2 < SPAN_LOG2_MAX && per_call * 2.0 <= CALL_TARGET.as_secs_f64() {
        log2 += 1;
        per_call = time(log2, 2)?;
    }
    if per_call > CALL_TARGET.as_secs_f64() * 2.0 {
        return None;
    }
    m.span_log2 = log2;
    m.rate = f64::from(1u32 << log2) / per_call;
    Some(())
}

/// `probe`, and the GPU installed as the process's mint helper. Returns its name and rate.
pub fn install() -> Option<(String, f64)> {
    let m = probe()?;
    let r = (m.name().to_string(), m.rate());
    hp_crypto::set_mint_helper(Some(m.clone()));
    m.installed.store(true, Ordering::Relaxed);
    // given up in between: not left installed
    if m.broken.load(Ordering::Relaxed) {
        m.give_up();
    }
    Some(r)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, AtomicU64, AtomicUsize};

    use hp_crypto::postage_bits;

    /// Runs the shader's text for one invocation on the CPU: the shader is straight-line code of a
    /// few statement forms, so a small reader checks what the GPU would compute, here, without a
    /// GPU. Returns word 0 (`s0 ^ s8`).
    fn run_shader(src: &str, p: &[u8; PARAMS_LEN], i: u32) -> u32 {
        run_shader_with(src, p, i, u32::MAX).expect("no hit known: not skipped")
    }

    /// `run_shader` for an invocation whose workgroup read `best` as `wbest`: `None` if it skips.
    fn run_shader_with(src: &str, p: &[u8; PARAMS_LEN], i: u32, wbest: u32) -> Option<u32> {
        let word = |k: usize| u32::from_le_bytes(p[4 * k..4 * k + 4].try_into().unwrap());
        let body = &src[src.find("fn main").unwrap()..];
        let body = &body[body.find('{').unwrap() + 1..];
        let (mut s, mut m) = ([None::<u32>; 16], [None::<u32>; 6]);
        let reg = |t: &str| -> usize { t.trim().strip_prefix('s').unwrap().parse().unwrap() };
        let (mut wb, mut g) = (None, None);
        for st in body.split(';').map(|x| x.trim().trim_start_matches('}').trim()).filter(|x| !x.is_empty()) {
            if st.starts_with("let i =") || st.starts_with("var m:") {
                continue;
            }
            // the early exit (option k): the group's read of `best`, then the skip
            if st == "if (li == 0u) { wbest = atomicLoad(&best)" {
                continue;
            }
            if st == "let wb = workgroupUniformLoad(&wbest)" {
                wb = Some(wbest);
                continue;
            }
            if st == "let g = i + p.off" {
                g = Some(i.wrapping_add(word(24)));
                continue;
            }
            if st == "if (wb < g) { return" {
                if wb.expect("read before the skip") < g.expect("g before the skip") {
                    return None;
                }
                continue;
            }
            if st.starts_with("if (((s0 ^ s8) & p.mask) == 0u)") {
                return Some(s[0].unwrap() ^ s[8].unwrap());
            }
            let (lhs, rhs) = st.split_once(" = ").unwrap_or_else(|| panic!("statement {st:?}"));
            if let Some(k) = lhs.strip_prefix("m[") {
                let k: usize = k.trim_end_matches(']').parse().unwrap();
                m[k] = Some(match rhs {
                    "p.id.x" => word(16),
                    "p.id.y" => word(17),
                    "p.id.z" => word(18),
                    "p.id.w" => word(19),
                    "p.m4" => word(20),
                    "bswap(p.base + i)" => word(21).wrapping_add(i).swap_bytes(),
                    _ => panic!("m[{k}] = {rhs}"),
                });
                continue;
            }
            let lhs = lhs.trim_start_matches("var ");
            let v = if let Some(r) = rhs.strip_prefix("p.s[") {
                let (row, c) = r.split_once("].").unwrap();
                word(4 * row.parse::<usize>().unwrap() + "xyzw".find(c).unwrap())
            } else if let Some(r) = rhs.strip_prefix("rotr(") {
                let (x, n) = r.trim_end_matches(')').split_once(", ").unwrap();
                let (a, b) = x.split_once(" ^ ").unwrap();
                (s[reg(a)].unwrap() ^ s[reg(b)].unwrap()).rotate_right(n.trim_end_matches('u').parse().unwrap())
            } else {
                rhs.split(" + ").fold(0u32, |acc, t| {
                    let v = match t.strip_prefix("m[") {
                        Some(k) => m[k.trim_end_matches(']').parse::<usize>().unwrap()].unwrap(),
                        None => s[reg(t)].unwrap(),
                    };
                    acc.wrapping_add(v)
                })
            };
            s[reg(lhs)] = Some(v);
        }
        panic!("no result")
    }

    /// Option k: a range with several hits, its workgroups run in an order that finds a late hit
    /// first, then an early one, then the rest (each group reads `best` when it starts, as on the
    /// GPU), gives the smallest hit, as the CPU search does; and groups after a known hit skip.
    #[test]
    fn the_shader_groups_match_the_dispatch() {
        assert!(shader().contains(&format!("@compute @workgroup_size({GROUP})\n")));
        assert!(1u32 << SPAN_LOG2_MIN >= GROUP && (SPAN_LOG2_MAX - GROUP.trailing_zeros()) <= 15 + 15);
    }

    #[test]
    fn the_early_exit_keeps_the_smallest_hit() {
        let src = shader();
        let main = src.split("fn main").nth(1).unwrap();
        assert!(main.contains("if (wb < g) { return; }") && main.matches("atomicLoad").count() == 1, "one read of best per group");
        let (id, hi, lo, bits) = ([0x3cu8; 16], 0u32, 1u32 << 20, 8u32);
        let p = params(&id, hi, lo, mask(bits), 1 << 12, 0);
        let group = GROUP as usize;
        let n = 4096usize;
        let hits: Vec<u32> = (0..n as u32).filter(|i| postage_bits(&id, &((u64::from(hi) << 32) | u64::from(lo + i)).to_be_bytes()) >= bits).collect();
        assert!(hits.len() >= 4, "several hits ({})", hits.len());
        let (early, late) = (hits[0] as usize / group, hits[hits.len() - 1] as usize / group);
        let mut order: Vec<usize> = vec![late, early];
        order.extend((0..n / group).rev().filter(|g| *g != late && *g != early));
        let mut best = u32::MAX;
        let mut skipped = 0;
        for g in order {
            let wbest = best;
            for i in (g * group) as u32..((g + 1) * group) as u32 {
                match run_shader_with(&src, &p, i, wbest) {
                    None => skipped += 1,
                    Some(w) if w & mask(bits) == 0 => best = best.min(i),
                    Some(_) => {}
                }
            }
        }
        assert_eq!(best, hits[0], "the smallest hit");
        assert!(skipped > n / 2, "groups after a known hit skip ({skipped})");
    }

    /// The shader, with round 1's fixed part done on the CPU (`fixed_part`), computes word 0 of
    /// the postage hash: checked against `hp-crypto`'s search (itself checked against the `blake3`
    /// crate) for ids, high words and nonces, without a GPU.
    /// WGSL's `insertBits` on `u32` (WGSL spec, bit reinterpretation built-ins): bits
    /// `[o, o + c)` of `e` replaced by the low `c` bits of `newbits`, `o = min(offset, 32)`,
    /// `c = min(count, 32 - o)`.
    fn insert_bits(e: u32, newbits: u32, offset: u32, count: u32) -> u32 {
        let o = offset.min(32);
        let c = count.min(32 - o);
        if c == 0 {
            return e;
        }
        let mask = (u32::MAX >> (32 - c)) << o;
        (e & !mask) | ((newbits << o) & mask)
    }

    /// The shader reader takes `rotr` as a rotate; this checks that the shader's `rotr` is one,
    /// for every amount the shader uses.
    #[test]
    fn the_shaders_rotr_is_a_rotate() {
        let src = shader();
        let line = src.lines().find(|l| l.starts_with("fn rotr(")).unwrap();
        assert_eq!(line, "fn rotr(x: u32, n: u32) -> u32 { return insertBits(x >> n, x, 32u - n, n); }");
        let mut x = 0x2545_f491u32;
        for _ in 0..10_000 {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            for n in [7, 8, 12, 16] {
                assert_eq!(insert_bits(x >> n, x, 32 - n, n), x.rotate_right(n), "{x:#x} by {n}");
            }
        }
        let main = src.split("fn main").nth(1).unwrap();
        for call in main.split("rotr(").skip(1) {
            let n = call.split_once(", ").unwrap().1.split_once("u)").unwrap().0;
            assert!(["7", "8", "12", "16"].contains(&n), "rotr by {n}");
        }
    }

    #[test]
    fn the_shader_computes_the_postage_word() {
        let src = shader();
        let mut x = 0x9e37_79b9_7f4a_7c15u64;
        let mut next = move || {
            x ^= x << 13;
            x ^= x >> 7;
            x ^= x << 17;
            x
        };
        for case in 0..400 {
            let id: [u8; 16] = core::array::from_fn(|_| next() as u8);
            let hi = match case % 4 {
                0 => 0,
                1 => 1,
                2 => u32::MAX,
                _ => next() as u32,
            };
            let lo = next() as u32 & !0xfff;
            let i = (next() % 4096) as u32;
            let p = params(&id, hi, lo, 0, 64, 0);
            let n = (u64::from(hi) << 32) | u64::from(lo.wrapping_add(i));
            assert_eq!(run_shader(&src, &p, i), hp_crypto::postage::postage_search_words(&id, n)[0], "case {case}");
        }
    }

    /// A driver that does not return from its first submit (for longer than the tests run).
    struct Hung(Arc<AtomicU32>);

    impl Device for Hung {
        fn submit(&mut self, _: usize, _: usize, _: bool, _: &Call) -> Result<(), MintHelperFailed> {
            self.0.fetch_add(1, Ordering::Relaxed);
            std::thread::sleep(Duration::from_secs(600));
            Ok(())
        }
        fn done(&mut self, _: usize, _: Option<Duration>) -> Result<bool, MintHelperFailed> {
            Ok(false)
        }
        fn read(&mut self, _: usize) -> Result<Option<u32>, MintHelperFailed> {
            Err(MintHelperFailed)
        }
    }

    /// A GPU on the CPU, with the shader's rules: a call runs at its submit, in the order queued,
    /// over the nonces below its best slot's hit (option k), and takes `delay` to end. It counts
    /// the nonces it hashed and how many calls it had queued at most.
    struct CpuGpu {
        best: [u32; 2],
        ended: [Option<u32>; 2],
        queued: usize,
        delay: Duration,
        hashed: Arc<AtomicU64>,
        most: Arc<AtomicUsize>,
    }

    impl Device for CpuGpu {
        fn submit(&mut self, c: usize, b: usize, fresh: bool, call: &Call) -> Result<(), MintHelperFailed> {
            assert!(self.ended[c].is_none() && self.queued < 2, "a call slot in use");
            if fresh {
                self.best[b] = u32::MAX;
            }
            let bits = call.mask.swap_bytes().count_ones();
            for i in 0..1u32 << call.log2 {
                let g = call.off + i;
                if self.best[b] < g {
                    break;
                }
                self.hashed.fetch_add(1, Ordering::Relaxed);
                let n = (u64::from(call.hi) << 32) | u64::from(call.lo + i);
                if postage_bits(&call.id, &n.to_be_bytes()) >= bits {
                    self.best[b] = self.best[b].min(g);
                }
            }
            self.ended[c] = Some(self.best[b]);
            self.queued += 1;
            self.most.fetch_max(self.queued, Ordering::Relaxed);
            Ok(())
        }
        fn done(&mut self, c: usize, wait: Option<Duration>) -> Result<bool, MintHelperFailed> {
            assert!(wait.is_none_or(|w| w >= Duration::from_millis(1)), "a fence wait under 1 ms: {wait:?}");
            std::thread::sleep(wait.unwrap_or_default().min(self.delay));
            Ok(self.ended[c].is_some())
        }
        fn read(&mut self, c: usize) -> Result<Option<u32>, MintHelperFailed> {
            self.queued -= 1;
            let v = self.ended[c].take().ok_or(MintHelperFailed)?;
            Ok((v != u32::MAX).then_some(v))
        }
    }

    fn cpu_gpu(delay: Duration) -> (GpuMinter, Arc<AtomicU64>, Arc<AtomicUsize>) {
        let (hashed, most) = (Arc::new(AtomicU64::new(0)), Arc::new(AtomicUsize::new(0)));
        let dev = CpuGpu { best: [u32::MAX; 2], ended: [None; 2], queued: 0, delay, hashed: hashed.clone(), most: most.clone() };
        (GpuMinter::new(dev, Arc::default(), "cpu".into(), Duration::from_secs(20)).unwrap(), hashed, most)
    }

    /// Speed-up g+j: with two calls queued, a call queued behind a hit of its search skips its
    /// nonces and answers the earlier hit (the smaller one), a call of another search starts
    /// fresh, and an answer is the smallest hit from the search's first nonce on the GPU.
    #[test]
    fn queued_calls_of_a_search_share_its_hit() {
        let (m, hashed, most) = cpu_gpu(Duration::from_millis(20));
        let id = [3u8; 16];
        let log2 = SPAN_LOG2_MIN;
        let span = 1u64 << log2;
        // the first range with a hit at 12 bits, from 0
        let first = (0u64..).step_by(span as usize).find(|&s| m.call(&id, s, 12, log2).unwrap().is_some()).unwrap();
        let hit = m.call(&id, first, 12, log2).unwrap().unwrap();
        assert!(hit >= first && hit < first + span);
        let before = hashed.load(Ordering::Relaxed);
        let a = m.send(&id, first, 12, log2, 77).unwrap();
        let b = m.send(&id, first + span, 12, log2, 77).unwrap();
        let other = [4u8; 16];
        let c = m.send(&other, first + span, 12, log2, 78).unwrap();
        assert_eq!(m.wait(a).unwrap(), Some(hit));
        assert_eq!(m.wait(b).unwrap(), Some(hit), "the queued call answers the search's hit");
        let want = m.call(&other, first + span, 12, log2).unwrap();
        assert_eq!(m.wait(c).unwrap(), want, "another search starts fresh");
        let skipped = hashed.load(Ordering::Relaxed) - before;
        // a: up to its hit; b: nothing (its first nonce is above the hit); c and the check: a span each at most
        assert!(skipped <= (hit - first + 1) + 2 * span, "{skipped}");
        assert_eq!(most.load(Ordering::Relaxed), 2, "two calls queued");
    }

    /// Speed-up g+j through `PostageBurst`: each bundle's nonce is `postage_mint`'s, with the GPU
    /// stand-in streaming two calls at a time.
    #[test]
    fn a_burst_on_the_gpu_minter_mints_as_postage_mint() {
        let (m, _, most) = cpu_gpu(Duration::from_millis(2));
        let m: Arc<dyn MintHelper> = Arc::new(m);
        let ids: Vec<[u8; 16]> = (0..6u8).map(|k| [k.wrapping_mul(37).wrapping_add(5); 16]).collect();
        let mut burst = hp_crypto::PostageBurst::with(17, 1, Some(m)).unwrap();
        for (k, id) in ids.iter().enumerate() {
            let got = burst.mint(id, ids.get(k + 1));
            assert_eq!(got, hp_crypto::postage_mint(id, 17).unwrap(), "bundle {k}");
        }
        assert_eq!(most.load(Ordering::Relaxed), 2, "two calls queued");
    }

    /// M4 §15.19 (orch's condition 3(b) on Decision 12, and review finding 2): a GPU call that
    /// does not come back within its deadline fails; the GPU is given up (every later call fails at
    /// once, without asking it, and the installed helper uninstalls itself); and a search with a
    /// hung GPU as its helper does not wait for it, and finds the nonce the CPU alone finds.
    #[test]
    fn a_hung_gpu_costs_a_search_its_deadline_and_is_given_up() {
        let deadline = Duration::from_millis(300);
        let asked = Arc::new(AtomicU32::new(0));
        let hung = |asked: Arc<AtomicU32>| Hung(asked);
        let m = Arc::new(GpuMinter::new(hung(asked.clone()), Arc::default(), "hung".into(), deadline).unwrap());
        hp_crypto::set_mint_helper(Some(m.clone()));
        m.installed.store(true, Ordering::Relaxed);
        assert_eq!(Arc::strong_count(&m), 2, "installed");
        let id = [9u8; 16];
        let t = Instant::now();
        assert_eq!(m.search(&id, 0, 18), Err(MintHelperFailed));
        let took = t.elapsed();
        assert!(took >= deadline && took < deadline * 5, "failed at its deadline ({took:?})");
        assert_eq!(asked.load(Ordering::Relaxed), 1);
        assert!(m.broken.load(Ordering::Relaxed), "given up");
        assert_eq!(Arc::strong_count(&m), 1, "uninstalled");
        let t = Instant::now();
        assert_eq!(m.search(&id, 1 << 14, 18), Err(MintHelperFailed));
        assert!(t.elapsed() < deadline / 2, "a later call fails at once");
        assert_eq!(asked.load(Ordering::Relaxed), 1, "without asking the GPU");
        // a search with a GPU that hangs at its first call (and a deadline longer than the search):
        // it does not wait for the call, and its nonce is the CPU's
        let asked2 = Arc::new(AtomicU32::new(0));
        let m2 = Arc::new(GpuMinter::new(hung(asked2.clone()), Arc::default(), "hung".into(), Duration::from_secs(20)).unwrap());
        let want = hp_crypto::postage_mint(&id, 18).unwrap();
        let t = Instant::now();
        assert_eq!(hp_crypto::postage_mint_with(&id, 18, 2, Some(m2.clone())).unwrap(), want);
        let took = t.elapsed();
        assert!(asked2.load(Ordering::Relaxed) <= 1);
        assert!(took < Duration::from_secs(10), "the search did not wait for the GPU ({took:?})");
    }

    /// A `Gpu` on wgpu's no-op backend (no GPU needed). Its shader does nothing.
    fn noop_gpu() -> Gpu {
        let mut d = wgpu::InstanceDescriptor::new_without_display_handle();
        d.backends = wgpu::Backends::NOOP;
        d.backend_options.noop.enable = true;
        let instance = wgpu::Instance::new(d);
        let adapter = pollster::block_on(instance.request_adapter(&Default::default())).expect("the no-op adapter");
        open(&adapter).expect("a device on the no-op adapter")
    }

    /// One call on `gpu` in call slot 0 and best slot 0, as the GPU's thread makes it.
    fn batch(gpu: &mut Gpu, id: &[u8; 16]) -> Result<Option<u32>, MintHelperFailed> {
        let call = Call { id: *id, hi: 0, lo: 0, mask: mask(10), log2: SPAN_LOG2_MIN, off: 0 };
        gpu.submit(0, 0, true, &call)?;
        if !gpu.done(0, Some(Duration::from_secs(5)))? {
            return Err(MintHelperFailed);
        }
        gpu.read(0)
    }

    /// A device that counts the calls submitted to it.
    struct Counted(Gpu, Arc<AtomicU32>);

    impl Device for Counted {
        fn submit(&mut self, c: usize, b: usize, fresh: bool, call: &Call) -> Result<(), MintHelperFailed> {
            self.1.fetch_add(1, Ordering::Relaxed);
            self.0.submit(c, b, fresh, call)
        }
        fn done(&mut self, c: usize, wait: Option<Duration>) -> Result<bool, MintHelperFailed> {
            self.0.done(c, wait)
        }
        fn read(&mut self, c: usize) -> Result<Option<u32>, MintHelperFailed> {
            self.0.read(c)
        }
    }

    /// The stand-in's finding on the S24 (2026-12-12): a lost device must not stop the process,
    /// whose release profile aborts on a panic. The device-lost callback sets `broken`, and after
    /// it no call reaches the device (wgpu's `poll` panics on a lost device), so the call fails
    /// without a panic, the GPU is given up, and later calls fail at once.
    #[test]
    fn a_lost_device_gives_the_gpu_up_without_a_panic() {
        let mut gpu = noop_gpu();
        let id = [3u8; 16];
        assert!(batch(&mut gpu, &id).is_ok(), "a working device answers");
        assert!(!gpu.broken.load(Ordering::Acquire));
        // `destroy` marks the device invalid at once and runs the device-lost callback at the next
        // poll; a lost device (a driver's error) runs it at once
        gpu.device.destroy();
        let _ = gpu.device.poll(wgpu::PollType::Poll);
        assert!(gpu.broken.load(Ordering::Acquire), "the device-lost callback set broken");
        assert_eq!(batch(&mut gpu, &id), Err(MintHelperFailed));
        // `broken` alone stops each step on a device that still works: nothing reaches the device
        let mut gpu = noop_gpu();
        gpu.broken.store(true, Ordering::Release);
        assert_eq!(batch(&mut gpu, &id), Err(MintHelperFailed));
        let mut gpu = noop_gpu();
        let call = Call { id, hi: 0, lo: 0, mask: mask(10), log2: SPAN_LOG2_MIN, off: 0 };
        gpu.submit(0, 0, true, &call).unwrap();
        gpu.broken.store(true, Ordering::Release);
        assert_eq!(gpu.done(0, Some(Duration::from_secs(5))), Err(MintHelperFailed), "no poll once broken");
        assert_eq!(gpu.read(0), Err(MintHelperFailed));
        // a call on a destroyed device before its callback has run fails, without a panic (the
        // buffer is not mapped)
        let mut gpu = noop_gpu();
        gpu.device.destroy();
        assert_eq!(batch(&mut gpu, &id), Err(MintHelperFailed));
        // through the minter: the call fails, the GPU is given up, and the next call does not
        // reach the device
        let gpu = noop_gpu();
        let broken = gpu.broken.clone();
        let device = gpu.device.clone();
        let asked = Arc::new(AtomicU32::new(0));
        let m = GpuMinter::new(Counted(gpu, asked.clone()), broken, "noop".into(), Duration::from_secs(5)).unwrap();
        assert!(m.call(&id, 0, 10, SPAN_LOG2_MIN).is_ok());
        assert_eq!(asked.load(Ordering::Relaxed), 1);
        device.destroy();
        let _ = device.poll(wgpu::PollType::Poll);
        assert_eq!(m.call(&id, 1 << 14, 10, SPAN_LOG2_MIN), Err(MintHelperFailed));
        assert!(m.broken.load(Ordering::Relaxed), "given up");
        assert_eq!(m.call(&id, 2 << 14, 10, SPAN_LOG2_MIN), Err(MintHelperFailed));
        assert_eq!(asked.load(Ordering::Relaxed), 1, "no call after the loss reached the device");
    }

    /// An uncaptured wgpu error (here a validation error) sets `broken` instead of panicking, and
    /// the next call fails without touching the device.
    #[test]
    fn an_uncaptured_error_gives_the_gpu_up_without_a_panic() {
        let mut gpu = noop_gpu();
        // MAP_READ with STORAGE needs a feature the device was not given
        let _ = gpu.device.create_buffer(&wgpu::BufferDescriptor { label: None, size: 4, usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::STORAGE, mapped_at_creation: false });
        assert!(gpu.broken.load(Ordering::Acquire), "the error handler set broken");
        assert_eq!(batch(&mut gpu, &[4u8; 16]), Err(MintHelperFailed));
    }
}
