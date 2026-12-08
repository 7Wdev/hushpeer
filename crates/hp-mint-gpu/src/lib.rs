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
#![forbid(unsafe_code)]

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use hp_crypto::{MintHelper, MintHelperFailed};

/// The BLAKE3 message permutation.
const PERM: [usize; 16] = [2, 6, 3, 10, 7, 0, 4, 13, 1, 11, 12, 5, 9, 14, 15, 8];
/// Invocations per workgroup.
const GROUP: u32 = 64;
/// The time one `search` call should take: short enough that a hit found elsewhere is not kept
/// waiting, long enough that the fixed cost of a call is small against it.
const CALL_TARGET: Duration = Duration::from_millis(12);
/// The span's bounds as powers of two; a GPU that needs longer than `CALL_TARGET` for 2^14 nonces
/// (about 1.4 M tries per second) is not used.
const SPAN_LOG2_MIN: u32 = 14;
const SPAN_LOG2_MAX: u32 = 22;
/// How long a call may take before the GPU is given up for the rest of the process.
const CALL_TIMEOUT: Duration = Duration::from_secs(3);

/// The search shader: for invocation `i`, word 0 of the compression of the one 24-byte block
/// `id ‖ u64_be(hi ‖ base + i)` (flags CHUNK_START | CHUNK_END | ROOT), and the smallest `i`
/// whose word passes the mask, kept with an atomic minimum. The seven rounds are written out;
/// message words 6–15 are zero and are left out.
fn shader() -> String {
    let mut s = String::from(
        "struct P { id: vec4<u32>, m4: u32, base: u32, mask: u32, row: u32 }
@group(0) @binding(0) var<uniform> p: P;
@group(0) @binding(1) var<storage, read_write> best: atomic<u32>;
fn rotr(x: u32, n: u32) -> u32 { return (x >> n) | (x << (32u - n)); }
fn bswap(x: u32) -> u32 { return (x >> 24u) | ((x >> 8u) & 0xff00u) | ((x << 8u) & 0xff0000u) | (x << 24u); }
@compute @workgroup_size(64)
fn main(@builtin(global_invocation_id) gid: vec3<u32>) {
  let i = gid.x + gid.y * p.row;
  var m: array<u32, 6>;
  m[0] = p.id.x; m[1] = p.id.y; m[2] = p.id.z; m[3] = p.id.w; m[4] = p.m4; m[5] = bswap(p.base + i);
  var s0 = 0x6A09E667u; var s1 = 0xBB67AE85u; var s2 = 0x3C6EF372u; var s3 = 0xA54FF53Au;
  var s4 = 0x510E527Fu; var s5 = 0x9B05688Cu; var s6 = 0x1F83D9ABu; var s7 = 0x5BE0CD19u;
  var s8 = 0x6A09E667u; var s9 = 0xBB67AE85u; var s10 = 0x3C6EF372u; var s11 = 0xA54FF53Au;
  var s12 = 0u; var s13 = 0u; var s14 = 24u; var s15 = 11u;
",
    );
    let mut w: [usize; 16] = core::array::from_fn(|i| i);
    let g = |s: &mut String, a: usize, b: usize, c: usize, d: usize, x: usize, y: usize| {
        let m = |k: usize| if k < 6 { format!(" + m[{k}]") } else { String::new() };
        s.push_str(&format!(
            "  s{a} = s{a} + s{b}{}; s{d} = rotr(s{d} ^ s{a}, 16u); s{c} = s{c} + s{d}; s{b} = rotr(s{b} ^ s{c}, 12u);\n  s{a} = s{a} + s{b}{}; s{d} = rotr(s{d} ^ s{a}, 8u); s{c} = s{c} + s{d}; s{b} = rotr(s{b} ^ s{c}, 7u);\n",
            m(x),
            m(y)
        ));
    };
    for _ in 0..7 {
        g(&mut s, 0, 4, 8, 12, w[0], w[1]);
        g(&mut s, 1, 5, 9, 13, w[2], w[3]);
        g(&mut s, 2, 6, 10, 14, w[4], w[5]);
        g(&mut s, 3, 7, 11, 15, w[6], w[7]);
        g(&mut s, 0, 5, 10, 15, w[8], w[9]);
        g(&mut s, 1, 6, 11, 12, w[10], w[11]);
        g(&mut s, 2, 7, 8, 13, w[12], w[13]);
        g(&mut s, 3, 4, 9, 14, w[14], w[15]);
        w = core::array::from_fn(|i| w[PERM[i]]);
    }
    s.push_str("  if (((s0 ^ s8) & p.mask) == 0u) { atomicMin(&best, i); }\n}\n");
    s
}

struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    pipeline: wgpu::ComputePipeline,
    bind: wgpu::BindGroup,
    params: wgpu::Buffer,
    best: wgpu::Buffer,
    read: wgpu::Buffer,
}

impl Gpu {
    /// The smallest `i < 2^log2` whose nonce `u64_be(hi ‖ lo + i)` passes `mask`; `lo + 2^log2`
    /// must not pass 2^32. `Err`: the GPU did not answer.
    fn batch(&self, id: &[u8; 16], hi: u32, lo: u32, mask: u32, log2: u32) -> Result<Option<u32>, MintHelperFailed> {
        let groups_log2 = log2.saturating_sub(GROUP.trailing_zeros());
        let row_groups = 1u32 << groups_log2.min(15);
        let rows = 1u32 << (groups_log2 - groups_log2.min(15));
        let mut p = [0u8; 32];
        p[..16].copy_from_slice(id);
        p[16..20].copy_from_slice(&hi.swap_bytes().to_le_bytes());
        p[20..24].copy_from_slice(&lo.to_le_bytes());
        p[24..28].copy_from_slice(&mask.to_le_bytes());
        p[28..32].copy_from_slice(&(row_groups * GROUP).to_le_bytes());
        self.queue.write_buffer(&self.params, 0, &p);
        self.queue.write_buffer(&self.best, 0, &u32::MAX.to_le_bytes());
        let mut enc = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = enc.begin_compute_pass(&Default::default());
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &self.bind, &[]);
            pass.dispatch_workgroups(row_groups, rows, 1);
        }
        enc.copy_buffer_to_buffer(&self.best, 0, &self.read, 0, 4);
        let sub = self.queue.submit([enc.finish()]);
        let mapped = Arc::new(AtomicBool::new(false));
        let m = mapped.clone();
        self.read.map_async(wgpu::MapMode::Read, .., move |r| m.store(r.is_ok(), Ordering::Release));
        self.device.poll(wgpu::PollType::Wait { submission_index: Some(sub), timeout: Some(CALL_TIMEOUT) }).map_err(|_| MintHelperFailed)?;
        if !mapped.load(Ordering::Acquire) {
            return Err(MintHelperFailed);
        }
        let v = {
            let view = self.read.get_mapped_range(..).map_err(|_| MintHelperFailed)?;
            let b: [u8; 4] = view.get(..4).and_then(|x| x.try_into().ok()).ok_or(MintHelperFailed)?;
            u32::from_le_bytes(b)
        };
        self.read.unmap();
        Ok((v != u32::MAX).then_some(v))
    }
}

/// A GPU that takes part in postage searches.
pub struct GpuMinter {
    gpu: Mutex<Gpu>,
    span_log2: u32,
    /// Set by a device error or a call that failed: every later call fails at once.
    broken: Arc<AtomicBool>,
    name: String,
    rate: f64,
}

/// The mask on word 0 for `bits` leading zero bits of the digest (as `postage_bits` counts).
fn mask(bits: u32) -> u32 {
    if bits == 0 { 0 } else { (u32::MAX << (32 - bits.min(32))).swap_bytes() }
}

impl GpuMinter {
    /// The adapter's name and backend (for a log line; nothing about the device's owner).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Tries per second measured at `probe`, in whole calls.
    pub fn rate(&self) -> f64 {
        self.rate
    }

    fn call(&self, id: &[u8; 16], start: u64, bits: u32, log2: u32) -> Result<Option<u64>, MintHelperFailed> {
        if self.broken.load(Ordering::Relaxed) || bits == 0 || bits > 32 {
            return Err(MintHelperFailed);
        }
        let (hi, lo) = ((start >> 32) as u32, start as u32);
        // the low word must not carry inside the range (the CPU takes such a range)
        if u64::from(lo) + (1u64 << log2) > 1u64 << 32 {
            return Err(MintHelperFailed);
        }
        let Ok(gpu) = self.gpu.lock() else { return Err(MintHelperFailed) };
        let r = gpu.batch(id, hi, lo, mask(bits), log2);
        if r.is_err() || self.broken.load(Ordering::Relaxed) {
            self.broken.store(true, Ordering::Relaxed);
            return Err(MintHelperFailed);
        }
        r.map(|o| o.map(|i| start + u64::from(i)))
    }
}

impl MintHelper for GpuMinter {
    fn span(&self) -> u64 {
        1 << self.span_log2
    }

    fn search(&self, bundle_id: &[u8; 16], start: u64, bits: u32) -> Result<Option<u64>, MintHelperFailed> {
        self.call(bundle_id, start, bits, self.span_log2)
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
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor { required_limits: wgpu::Limits::downlevel_defaults(), ..Default::default() })).ok()?;
    let broken = Arc::new(AtomicBool::new(false));
    let b = broken.clone();
    // a validation or device error must not panic the process: the GPU is given up instead
    device.on_uncaptured_error(Arc::new(move |_| b.store(true, Ordering::Relaxed)));
    let module = device.create_shader_module(wgpu::ShaderModuleDescriptor { label: None, source: wgpu::ShaderSource::Wgsl(shader().into()) });
    let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor { label: None, layout: None, module: &module, entry_point: Some("main"), compilation_options: Default::default(), cache: None });
    let buf = |size, usage| device.create_buffer(&wgpu::BufferDescriptor { label: None, size, usage, mapped_at_creation: false });
    let params = buf(32, wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST);
    let best = buf(4, wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::COPY_SRC);
    let read = buf(4, wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST);
    let bind = device.create_bind_group(&wgpu::BindGroupDescriptor {
        label: None,
        layout: &pipeline.get_bind_group_layout(0),
        entries: &[wgpu::BindGroupEntry { binding: 0, resource: params.as_entire_binding() }, wgpu::BindGroupEntry { binding: 1, resource: best.as_entire_binding() }],
    });
    let mut m = GpuMinter { gpu: Mutex::new(Gpu { device, queue, pipeline, bind, params, best, read }), span_log2: SPAN_LOG2_MIN, broken, name, rate: 0.0 };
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
    Some(Arc::new(m))
}

/// `probe`, and the GPU installed as the process's mint helper. Returns its name and rate.
pub fn install() -> Option<(String, f64)> {
    let m = probe()?;
    let r = (m.name().to_string(), m.rate());
    hp_crypto::set_mint_helper(Some(m));
    Some(r)
}
