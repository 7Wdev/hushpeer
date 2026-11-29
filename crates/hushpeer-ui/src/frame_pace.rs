//! Display-Hz-native animation pacing helpers for Hushpeer.
//!
//! Every visual motion in Hushpeer (60Hz, 120Hz, 144Hz, 165Hz, 240Hz, 360Hz, 480Hz+)
//! must synchronize to the display's hardware VSync via GPUI's native frame loop and
//! evaluate positions/progress from continuous wall-clock `Instant` elapsed time.
//!
//! Rules enforced across all current and future UI features:
//! 1. Never cap animations with `.with_max_fps(...)` or hardcode 60Hz/120Hz frame steps.
//! 2. Never drive visual motion with fixed `.timer(Duration::from_millis(...))` loops.
//! 3. Always schedule follow-up frames via [`request_vsync_frame`] / [`request_vsync_frame_for`]
//!    (uses `window.on_next_frame` with explicit `EntityId`, so it is safe both inside `render()`
//!    and inside mouse/scroll/keyboard event handlers).

use gpui::{Context, EntityId, Window};
use std::time::Instant;

/// Schedules the owning view to redraw on the very next hardware VSync frame
/// (works at 60Hz, 120Hz, 144Hz, 240Hz, 360Hz, 480Hz+ with zero FPS cap, and is
/// safe to call from both `render()` and input event handlers).
#[inline]
pub fn request_vsync_frame<T: 'static>(window: &mut Window, cx: &Context<T>) {
    let view_id = cx.entity_id();
    window.on_next_frame(move |_, cx| cx.notify(view_id));
}

/// Schedules a specific `EntityId` to redraw on the very next hardware VSync frame.
#[inline]
pub fn request_vsync_frame_for(view_id: EntityId, window: &mut Window) {
    window.on_next_frame(move |_, cx| cx.notify(view_id));
}

/// Measures wall-clock frame delta `dt` in seconds (clamped safely for up to 2000Hz
/// displays and window stalls) so physics and smoothing behave identically across
/// all display refresh rates.
#[inline]
pub fn sample_dt(last_tick: &mut Option<Instant>) -> f32 {
    let now = Instant::now();
    let dt = last_tick
        .map(|prev| now.saturating_duration_since(prev).as_secs_f32())
        .unwrap_or(1.0 / 240.0)
        .clamp(0.0005, 0.05);
    *last_tick = Some(now);
    dt
}

/// Refresh-rate-invariant exponential smoothing factor `1 - exp(-responsiveness * dt)`.
#[inline]
pub fn exp_decay_alpha(responsiveness: f32, dt: f32) -> f32 {
    1.0 - (-responsiveness.max(0.0) * dt).exp()
}

/// Continuous wall-clock multi-harmonic organic voice waveform level in `0.0..=1.0`,
/// evaluated smoothly at any display refresh rate (60Hz..480Hz+) without stepped timers.
#[inline]
pub fn live_voice_bar_level(elapsed_sec: f32, bar_index: usize, total_bars: usize) -> f32 {
    let idx = bar_index as f32;
    let total = total_bars.max(1) as f32;
    // Traveling speech-cadence wave scrolling smoothly right-to-left
    let flow = elapsed_sec * 5.8 - idx * 0.42;
    let envelope = 0.55 + 0.45 * (elapsed_sec * 2.3 - idx * 0.19).sin();
    let h1 = (flow).sin().abs();
    let h2 = (flow * 1.73 + 1.1).sin().abs();
    let h3 = (flow * 2.61 + idx * 0.77).cos().abs();
    // Taper slightly at the outer edges for a sculpted capsule silhouette
    let edge = ((idx + 0.5) / total * std::f32::consts::PI).sin().powf(0.35);
    let raw = (0.48 * h1 + 0.34 * h2 + 0.18 * h3) * envelope * (0.72 + 0.28 * edge);
    raw.clamp(0.08, 1.0)
}

/// Continuous wall-clock multi-harmonic envelope in `0.0..=1.0` for the Google Rambler
/// luminous dotted aurora wave (`nx` in `0.0..=1.0`), evaluated at native display VSync Hz.
#[inline]
pub fn rambler_wave_envelope(nx: f32, elapsed_sec: f32, paused: bool) -> f32 {
    let u = nx.clamp(0.0, 1.0);
    // Smooth arch weighting so crests bloom organically across the capsule while hugging pill ends cleanly
    let arch = (u * std::f32::consts::PI).sin().max(0.0).powf(0.42);
    if paused {
        let calm = 0.24 + 0.08 * (u * std::f32::consts::TAU * 1.5).sin();
        return (calm * (0.65 + 0.35 * arch)).clamp(0.14, 0.36);
    }
    let w1 = (u * std::f32::consts::TAU * 1.15 - elapsed_sec * 3.1).sin() * 0.5 + 0.5;
    let w2 = (u * std::f32::consts::TAU * 2.35 + elapsed_sec * 4.4).cos() * 0.5 + 0.5;
    let w3 = (u * std::f32::consts::TAU * 3.80 - elapsed_sec * 6.2).sin() * 0.5 + 0.5;
    // Speech-cadence breathing surge so the luminous mist swells & ebbs like natural voice
    let cadence = 0.68 + 0.32 * (elapsed_sec * 2.7 + u * 2.1).sin();
    let blended = (0.46 * w1 + 0.34 * w2 + 0.20 * w3) * cadence;
    let height = (0.30 + 0.68 * blended) * (0.58 + 0.42 * arch);
    height.clamp(0.20, 1.0)
}
