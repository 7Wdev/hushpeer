# Native Display-Hz Rendering Contract (Hushpeer)

Hushpeer is a GPU-accelerated Rust + GPUI desktop app. Every animation, button, menu,
popover, message bubble, typing indicator, scrollbar, and live visualizer MUST run
natively at the user's monitor refresh rate (60Hz, 120Hz, 144Hz, 165Hz, 240Hz, 360Hz,
480Hz+) without any artificial 60fps or 120fps ceiling.

## Mandatory Engineering Rules for All Current & Future Features

1. **Zero FPS Caps**:
   - NEVER call `Animation::with_max_fps(...)` on any UI animation.
   - NEVER use `gpui_kit::component::scroll::Scrollbar` (its upstream `max_fps` clamps drags to `30..=120`). Always use `crate::scrollbar::PrecisionScrollbar`.
2. **Hardware VSync Only — No Stepped Frame Timers**:
   - NEVER drive visual animations, waveforms, progress bars, or physics using `.timer(Duration::from_millis(...))` loops.
   - Use one of:
     - `gpui::Animation::new(...)` (defaults to `max_fps: None` -> native DWM VSync).
     - `gpui_kit_material::motion::token_value(...)` / `token_transition(...)` / `gpui_base::Transition` (exact wall-clock elapsed time on every VSync frame).
     - `crate::frame_pace::request_vsync_frame(window, cx)` + `Instant` wall-clock time / `sample_dt` + `exp_decay_alpha`.
3. **Event-Handler Safety**:
   - Outside of `render()` (e.g. inside `ScrollEvent` or mouse/keyboard callbacks), NEVER call `window.request_animation_frame()` because GPUI's `current_view()` panics when no view is rendering. Always call `crate::frame_pace::request_vsync_frame(window, cx)`.
4. **Refresh-Rate-Invariant Math**:
   - Never assume a fixed frame delta (`16.6ms` or `8.33ms`). All continuous damping/smoothing must use `1.0 - (-responsiveness * dt).exp()` (`frame_pace::exp_decay_alpha`) or analytic wall-clock `t = elapsed / duration`.
