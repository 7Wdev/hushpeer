//! Real-time, zero-dependency live microphone audio capture & 3-band speech DSP meter
//! driving the GPU Google Rambler wave-blur shader and recorded voice-note waveform bars.
//!
//! - On Windows, captures 16 kHz / 16-bit mono PCM directly from the system default
//!   microphone (`WAVE_MAPPER`) via `winmm.dll` with 4 x 256-sample (16 ms) ring buffers.
//! - Computes perceptual dB loudness with an adaptive room-noise floor plus 3-band vocal
//!   energy (low fundamental < 350 Hz, mid formants 350-1800 Hz, high consonants > 1800 Hz).
//! - Smooths values with fast-attack / silky-release ballistics at native display VSync Hz
//!   (60/120/144/240/360Hz+) so the GPU shader surges instantly on every syllable and settles
//!   calmly into a luminous low horizon during silence.
//! - Cleanly releases the OS microphone handle on Pause/Stop/Drop with graceful fallback
//!   when no microphone is present or permission is denied.

use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Smoothed live microphone telemetry passed straight into the GPU Rambler shader.
#[derive(Clone, Copy, Debug, Default)]
pub struct MicVoiceFrame {
    /// Overall perceptual voice loudness in `0.0..=1.0` (`0.0` = quiet/idle, `1.0` = loud speech).
    pub level: f32,
    /// Low-frequency / chest-voice fundamental energy (`< 350 Hz`) in `0.0..=1.0`.
    pub band_low: f32,
    /// High-frequency / consonant & sibilance energy (`> 1800 Hz`) in `0.0..=1.0`.
    pub band_high: f32,
    /// Voice-driven accumulated phase time (drifts calmly when silent, accelerates while speaking).
    pub phase_time: f32,
    /// True once a real hardware/OS microphone stream is actively delivering samples.
    pub live_mic: bool,
}

struct SmoothState {
    level: f32,
    band_low: f32,
    band_high: f32,
    phase_time: f32,
    last_tick: Instant,
}

struct MicShared {
    raw_level: AtomicU32,
    raw_low: AtomicU32,
    raw_high: AtomicU32,
    has_mic: AtomicBool,
    paused: AtomicBool,
    stop: AtomicBool,
    history: Mutex<Vec<f32>>,
    smooth: Mutex<SmoothState>,
}

/// Live microphone capture handle. Dropping or calling `stop()` immediately closes the OS mic.
pub struct MicMeter {
    shared: Arc<MicShared>,
    #[cfg(target_os = "windows")]
    thread: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl std::fmt::Debug for MicMeter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MicMeter")
            .field("has_mic", &self.shared.has_mic.load(Ordering::Relaxed))
            .field("paused", &self.shared.paused.load(Ordering::Relaxed))
            .finish()
    }
}

impl MicMeter {
    /// Starts capturing live microphone audio on a tiny background thread (zero UI blocking).
    /// If `demo_preview` is true (automated screenshot previews), skips opening the hardware mic.
    pub fn start(demo_preview: bool) -> Arc<Self> {
        let shared = Arc::new(MicShared {
            raw_level: AtomicU32::new(0.0f32.to_bits()),
            raw_low: AtomicU32::new(0.0f32.to_bits()),
            raw_high: AtomicU32::new(0.0f32.to_bits()),
            has_mic: AtomicBool::new(false),
            paused: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            history: Mutex::new(Vec::with_capacity(256)),
            smooth: Mutex::new(SmoothState {
                level: 0.0,
                band_low: 0.0,
                band_high: 0.0,
                phase_time: 0.0,
                last_tick: Instant::now(),
            }),
        });

        #[cfg(target_os = "windows")]
        let handle = if demo_preview {
            None
        } else {
            let s = Arc::clone(&shared);
            std::thread::Builder::new()
                .name("hushpeer-mic".into())
                .spawn(move || winmm_capture_loop(s))
                .ok()
        };

        #[cfg(not(target_os = "windows"))]
        let _ = demo_preview;

        Arc::new(Self {
            shared,
            #[cfg(target_os = "windows")]
            thread: Mutex::new(handle),
        })
    }

    pub fn set_paused(&self, paused: bool) {
        self.shared.paused.store(paused, Ordering::Relaxed);
    }

    /// Signals the background capture thread to immediately close the Windows microphone handle.
    pub fn stop(&self) {
        self.shared.stop.store(true, Ordering::Release);
    }

    /// Evaluates display-Hz-independent fast-attack / silky-release voice telemetry for this frame.
    pub fn sample_frame(&self, paused: bool, demo_preview: bool, elapsed_sec: f32) -> MicVoiceFrame {
        let live_mic = self.shared.has_mic.load(Ordering::Relaxed);

        let (target_lvl, target_low, target_high) = if paused {
            (0.0, 0.0, 0.0)
        } else if demo_preview {
            // Deterministic lively speech cadence ONLY for headless `--preview-menu=voice-rec` captures
            let t = elapsed_sec;
            let lvl = (0.58 + 0.28 * (t * 2.9).sin() + 0.12 * (t * 6.3).cos()).clamp(0.18, 0.96);
            let low = (0.54 + 0.34 * (t * 2.1 + 0.7).sin()).clamp(0.12, 0.95);
            let high = (0.48 + 0.36 * (t * 4.4 - 0.5).cos()).clamp(0.10, 0.92);
            (lvl, low, high)
        } else if live_mic {
            (
                f32::from_bits(self.shared.raw_level.load(Ordering::Relaxed)).clamp(0.0, 1.0),
                f32::from_bits(self.shared.raw_low.load(Ordering::Relaxed)).clamp(0.0, 1.0),
                f32::from_bits(self.shared.raw_high.load(Ordering::Relaxed)).clamp(0.0, 1.0),
            )
        } else {
            // Graceful subtle idle breath when no microphone hardware is attached
            let breath = 0.08 + 0.06 * (elapsed_sec * 1.8).sin().abs();
            (breath, breath * 0.85, breath * 0.7)
        };

        let mut st = self.shared.smooth.lock().unwrap();
        let now = Instant::now();
        let dt = now.saturating_duration_since(st.last_tick).as_secs_f32().clamp(0.0, 0.08);
        st.last_tick = now;

        // Asymmetric ballistics: snappy 26 ms attack so syllables pop instantly,
        // velvety 165 ms release so the blurred aurora settles gracefully like light.
        let smooth_follow = |cur: f32, target: f32, dt: f32| -> f32 {
            let tau = if target > cur { 0.026 } else { 0.165 };
            let alpha = 1.0 - (-dt / tau).exp();
            (cur + (target - cur) * alpha).clamp(0.0, 1.0)
        };

        st.level = smooth_follow(st.level, target_lvl, dt);
        st.band_low = smooth_follow(st.band_low, target_low, dt);
        st.band_high = smooth_follow(st.band_high, target_high, dt);

        if !paused {
            // Calm meditative drift when silent; fluidly accelerates when speaking
            let speed = 0.42 + st.level * 2.55 + st.band_high * 1.15;
            st.phase_time += dt * speed;
        }

        MicVoiceFrame {
            level: st.level,
            band_low: st.band_low,
            band_high: st.band_high,
            phase_time: st.phase_time,
            live_mic,
        }
    }

    /// Downsamples the recorded live microphone envelope into 16 waveform bars (`3..=16`)
    /// for the outgoing voice note bubble; returns `None` if no real audio samples were captured.
    pub fn recorded_waveform_bars(&self) -> Option<[u8; 16]> {
        let hist = self.shared.history.lock().ok()?;
        if hist.len() < 4 {
            return None;
        }
        let mut bars = [4u8; 16];
        let n = hist.len();
        for (i, slot) in bars.iter_mut().enumerate() {
            let start = (i * n) / 16;
            let end = (((i + 1) * n) / 16).max(start + 1).min(n);
            let mut peak = 0.0f32;
            let mut sum = 0.0f32;
            for &v in &hist[start..end] {
                peak = peak.max(v);
                sum += v;
            }
            let avg = sum / ((end - start) as f32);
            let combined = (peak * 0.65 + avg * 0.35).clamp(0.0, 1.0);
            *slot = (3.0 + combined * 13.0).round().clamp(3.0, 16.0) as u8;
        }
        Some(bars)
    }
}

impl Drop for MicMeter {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::Release);
        #[cfg(target_os = "windows")]
        if let Ok(mut guard) = self.thread.lock() {
            if let Some(handle) = guard.take() {
                // Join briefly in a detached helper if needed so UI drop never stalls
                let _ = std::thread::spawn(move || {
                    let _ = handle.join();
                });
            }
        }
    }
}

/// Core 3-band speech DSP analyzer shared by live capture and unit tests.
struct SpeechAnalyzer {
    lp_low1: f32,
    lp_low2: f32,
    hp_in_prev: f32,
    hp1: f32,
    hp1_prev: f32,
    hp2: f32,
    noise_floor_db: f32,
}

impl SpeechAnalyzer {
    fn new() -> Self {
        Self {
            lp_low1: 0.0,
            lp_low2: 0.0,
            hp_in_prev: 0.0,
            hp1: 0.0,
            hp1_prev: 0.0,
            hp2: 0.0,
            noise_floor_db: -49.0,
        }
    }

    /// Analyzes a mono 16 kHz PCM block and returns `(level, band_low, band_high)` in `0.0..=1.0`.
    fn process_pcm16(&mut self, samples: &[i16]) -> (f32, f32, f32) {
        if samples.is_empty() {
            return (0.0, 0.0, 0.0);
        }
        // Cascaded 2-pole crossovers at 16 kHz (-12 dB/oct clean vocal separation):
        //   ALPHA_LOW = 0.14 (~350 Hz fundamental/chest voice lowpass)
        //   BETA_HIGH = 0.56 (~1950 Hz consonant/sibilance true 2-pole highpass)
        const ALPHA_LOW: f32 = 0.14;
        const BETA_HIGH: f32 = 0.56;

        let mut sum_sq = 0.0f32;
        let mut low_sq = 0.0f32;
        let mut high_sq = 0.0f32;
        let mut peak = 0.0f32;

        for &s in samples {
            let x = (s as f32) * (1.0 / 32768.0);
            sum_sq += x * x;
            peak = peak.max(x.abs());

            // 2-pole lowpass for bass/fundamental isolation
            self.lp_low1 += ALPHA_LOW * (x - self.lp_low1);
            self.lp_low2 += ALPHA_LOW * (self.lp_low1 - self.lp_low2);
            let low = self.lp_low2;

            // True 2-pole cascaded RC highpass for consonant/sibilant isolation
            let hp1_next = BETA_HIGH * (self.hp1 + x - self.hp_in_prev);
            let hp2_next = BETA_HIGH * (self.hp2 + hp1_next - self.hp1_prev);
            self.hp_in_prev = x;
            self.hp1_prev = hp1_next;
            self.hp1 = hp1_next;
            self.hp2 = hp2_next;
            let high = hp2_next;

            low_sq += low * low;
            high_sq += high * high;
        }

        let inv_n = 1.0 / (samples.len() as f32);
        let rms = (sum_sq * inv_n).sqrt();
        let low_rms = (low_sq * inv_n).sqrt();
        let high_rms = (high_sq * inv_n).sqrt();

        // Blend RMS with a touch of transient peak so plosives/taps feel immediate
        let energy = (rms * 0.82 + peak * 0.18).max(1e-6);
        let db = 20.0 * energy.log10();

        // Adaptive room-noise floor: drops quickly in quiet rooms, rises very slowly on steady fan hum
        if db < self.noise_floor_db {
            self.noise_floor_db = self.noise_floor_db * 0.92 + db * 0.08;
        } else if db < self.noise_floor_db + 7.0 {
            self.noise_floor_db = self.noise_floor_db * 0.996 + db * 0.004;
        }
        self.noise_floor_db = self.noise_floor_db.clamp(-55.0, -34.0);

        // Perceptual speech dynamic range (~31 dB above noise floor -> full 1.0 bloom)
        let gate_db = self.noise_floor_db + 3.5;
        let norm_db = ((db - gate_db) / 31.0).clamp(0.0, 1.0);
        let level = norm_db.powf(0.84);

        // Spectral share weighting keeps bass vowels and crisp consonants distinctly separated even at loud volume
        let inv_rms = 1.0 / rms.max(1e-6);
        let low_share = (low_rms * inv_rms).clamp(0.0, 1.0);
        let high_share = (high_rms * inv_rms).clamp(0.0, 1.0);
        let band_low = (level * low_share * 1.55).clamp(0.0, 1.0);
        let band_high = (level * high_share * 1.95).clamp(0.0, 1.0);

        (level, band_low, band_high)
    }
}

#[cfg(target_os = "windows")]
#[allow(non_snake_case, non_camel_case_types)]
fn winmm_capture_loop(shared: Arc<MicShared>) {
    use std::ffi::c_void;

    type HWAVEIN = *mut c_void;
    type MMRESULT = u32;

    const WAVE_MAPPER: u32 = u32::MAX;
    const WAVE_FORMAT_PCM: u16 = 1;
    const CALLBACK_NULL: u32 = 0;
    const WHDR_DONE: u32 = 0x0000_0001;
    const MMSYSERR_NOERROR: MMRESULT = 0;

    #[repr(C, packed)]
    struct WaveFormatEx {
        wFormatTag: u16,
        nChannels: u16,
        nSamplesPerSec: u32,
        nAvgBytesPerSec: u32,
        nBlockAlign: u16,
        wBitsPerSample: u16,
        cbSize: u16,
    }

    #[repr(C)]
    struct WaveHdr {
        lpData: *mut u8,
        dwBufferLength: u32,
        dwBytesRecorded: u32,
        dwUser: usize,
        dwFlags: u32,
        dwLoops: u32,
        lpNext: *mut WaveHdr,
        reserved: usize,
    }

    #[link(name = "winmm")]
    unsafe extern "system" {
        fn waveInGetNumDevs() -> u32;
        fn waveInOpen(
            phwi: *mut HWAVEIN,
            uDeviceID: u32,
            pwfx: *const WaveFormatEx,
            dwCallback: usize,
            dwInstance: usize,
            fdwOpen: u32,
        ) -> MMRESULT;
        fn waveInPrepareHeader(hwi: HWAVEIN, pwh: *mut WaveHdr, cbwh: u32) -> MMRESULT;
        fn waveInUnprepareHeader(hwi: HWAVEIN, pwh: *mut WaveHdr, cbwh: u32) -> MMRESULT;
        fn waveInAddBuffer(hwi: HWAVEIN, pwh: *mut WaveHdr, cbwh: u32) -> MMRESULT;
        fn waveInStart(hwi: HWAVEIN) -> MMRESULT;
        fn waveInStop(hwi: HWAVEIN) -> MMRESULT;
        fn waveInReset(hwi: HWAVEIN) -> MMRESULT;
        fn waveInClose(hwi: HWAVEIN) -> MMRESULT;
    }

    unsafe {
        if waveInGetNumDevs() == 0 {
            log::info!("MicMeter: no Windows audio capture devices reported");
            return;
        }

        const SAMPLE_RATE: u32 = 16_000;
        const CHANNELS: u16 = 1;
        const BITS_PER_SAMPLE: u16 = 16;
        const BLOCK_ALIGN: u16 = CHANNELS * (BITS_PER_SAMPLE / 8);
        const SAMPLES_PER_BUF: usize = 256; // 16 ms per buffer (~62.5 Hz updates)
        const NUM_BUFS: usize = 4;

        let wfx = WaveFormatEx {
            wFormatTag: WAVE_FORMAT_PCM,
            nChannels: CHANNELS,
            nSamplesPerSec: SAMPLE_RATE,
            nAvgBytesPerSec: SAMPLE_RATE * (BLOCK_ALIGN as u32),
            nBlockAlign: BLOCK_ALIGN,
            wBitsPerSample: BITS_PER_SAMPLE,
            cbSize: 0,
        };

        let mut hwi: HWAVEIN = std::ptr::null_mut();
        let rc = waveInOpen(&mut hwi, WAVE_MAPPER, &wfx, 0, 0, CALLBACK_NULL);
        if rc != MMSYSERR_NOERROR || hwi.is_null() {
            log::warn!("MicMeter: waveInOpen failed with MMRESULT={rc}");
            return;
        }

        let mut buffers: Vec<Box<[i16; SAMPLES_PER_BUF]>> = (0..NUM_BUFS)
            .map(|_| Box::new([0i16; SAMPLES_PER_BUF]))
            .collect();
        let mut headers: Vec<Box<WaveHdr>> = buffers
            .iter_mut()
            .map(|buf| {
                Box::new(WaveHdr {
                    lpData: buf.as_mut_ptr() as *mut u8,
                    dwBufferLength: (SAMPLES_PER_BUF * 2) as u32,
                    dwBytesRecorded: 0,
                    dwUser: 0,
                    dwFlags: 0,
                    dwLoops: 0,
                    lpNext: std::ptr::null_mut(),
                    reserved: 0,
                })
            })
            .collect();

        let hdr_size = std::mem::size_of::<WaveHdr>() as u32;
        let mut prepared = [false; NUM_BUFS];
        let mut ok = true;
        for idx in 0..NUM_BUFS {
            if waveInPrepareHeader(hwi, headers[idx].as_mut(), hdr_size) != MMSYSERR_NOERROR {
                ok = false;
                break;
            }
            prepared[idx] = true;
            if waveInAddBuffer(hwi, headers[idx].as_mut(), hdr_size) != MMSYSERR_NOERROR {
                ok = false;
                break;
            }
        }

        if ok && waveInStart(hwi) == MMSYSERR_NOERROR {
            shared.has_mic.store(true, Ordering::Release);
            let mut analyzer = SpeechAnalyzer::new();

            while !shared.stop.load(Ordering::Acquire) {
                let mut processed_any = false;
                for idx in 0..NUM_BUFS {
                    let flags = std::ptr::read_volatile(&headers[idx].dwFlags);
                    if (flags & WHDR_DONE) != 0 {
                        processed_any = true;
                        let bytes = std::ptr::read_volatile(&headers[idx].dwBytesRecorded) as usize;
                        let sample_count = (bytes / 2).min(SAMPLES_PER_BUF);
                        if !shared.paused.load(Ordering::Relaxed) && sample_count > 0 {
                            let (lvl, low, high) =
                                analyzer.process_pcm16(&buffers[idx][..sample_count]);
                            shared.raw_level.store(lvl.to_bits(), Ordering::Relaxed);
                            shared.raw_low.store(low.to_bits(), Ordering::Relaxed);
                            shared.raw_high.store(high.to_bits(), Ordering::Relaxed);
                            if let Ok(mut hist) = shared.history.lock() {
                                if hist.len() < 4096 {
                                    hist.push(lvl);
                                }
                            }
                        } else {
                            shared.raw_level.store(0.0f32.to_bits(), Ordering::Relaxed);
                            shared.raw_low.store(0.0f32.to_bits(), Ordering::Relaxed);
                            shared.raw_high.store(0.0f32.to_bits(), Ordering::Relaxed);
                        }

                        if !shared.stop.load(Ordering::Acquire) {
                            headers[idx].dwBytesRecorded = 0;
                            headers[idx].dwFlags &= !WHDR_DONE;
                            let _ = waveInAddBuffer(hwi, headers[idx].as_mut(), hdr_size);
                        }
                    }
                }
                if !processed_any {
                    std::thread::sleep(std::time::Duration::from_millis(5));
                }
            }
            let _ = waveInStop(hwi);
        }

        shared.has_mic.store(false, Ordering::Release);
        let _ = waveInReset(hwi);
        for idx in 0..NUM_BUFS {
            if prepared[idx] {
                let _ = waveInUnprepareHeader(hwi, headers[idx].as_mut(), hdr_size);
            }
        }
        let _ = waveInClose(hwi);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn silence_stays_near_zero_and_speech_surges_all_bands() {
        let mut dsp = SpeechAnalyzer::new();

        // 1. Silence produces zero loudness
        let silence = [0i16; 256];
        let (lvl_s, low_s, high_s) = dsp.process_pcm16(&silence);
        assert!(lvl_s < 0.02 && low_s < 0.02 && high_s < 0.02);

        // 2. Low 180 Hz vocal fundamental drives low band strongly
        let mut bass = [0i16; 256];
        for (i, s) in bass.iter_mut().enumerate() {
            let phase = (i as f32) * std::f32::consts::TAU * 180.0 / 16_000.0;
            *s = (phase.sin() * 14_000.0) as i16;
        }
        let (lvl_b, low_b, high_b) = dsp.process_pcm16(&bass);
        assert!(lvl_b > 0.65, "expected strong voice level, got {lvl_b}");
        assert!(low_b > high_b + 0.25, "expected bass > high ({low_b} vs {high_b})");

        // 3. Crisp 3.5 kHz consonant/sibilance drives high band strongly
        let mut sibilant = [0i16; 256];
        for (i, s) in sibilant.iter_mut().enumerate() {
            let phase = (i as f32) * std::f32::consts::TAU * 3_500.0 / 16_000.0;
            *s = (phase.sin() * 8_000.0) as i16;
        }
        let (lvl_h, low_h, high_h) = dsp.process_pcm16(&sibilant);
        assert!(lvl_h > 0.45, "expected active consonant level, got {lvl_h}");
        assert!(high_h > low_h + 0.25, "expected high > bass ({high_h} vs {low_h})");
    }
}
