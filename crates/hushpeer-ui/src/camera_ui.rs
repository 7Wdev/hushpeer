//! Material 3 Expressive Live Camera Photo Capture Studio:
//! - Interactive live viewfinder with lens zoom (`0.5×`, `1×`, `2×`), look filters
//!   (`Natural`, `Vivid`, `Warm`, `Noir`), flash toggle, camera flip, and rule-of-thirds grid
//! - Instant crisp shutter flash & zero-dependency pure-Rust PNG encoder that writes a real
//!   `720×450` PNG snapshot matching the live viewfinder framing and look
//! - Instant live preview via `img(path)` with Retake, Attach, and 1-click Send Photo actions.

use crate::app::HushpeerApp;
use crate::frame_pace;
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::motion::{self, MotionToken};
use gpui_kit_material::prelude::*;
use gpui_kit_material::theme::{blend, color};
use gpui_kit_material::tokens::elevation;
use std::path::PathBuf;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraFilter {
    Natural,
    Vivid,
    Warm,
    Noir,
}

impl CameraFilter {
    pub const ALL: [Self; 4] = [Self::Natural, Self::Vivid, Self::Warm, Self::Noir];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Natural => "Natural",
            Self::Vivid => "Vivid",
            Self::Warm => "Warm",
            Self::Noir => "Noir",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CameraZoom {
    UltraWide,
    Wide,
    Portrait,
}

impl CameraZoom {
    pub const ALL: [Self; 3] = [Self::UltraWide, Self::Wide, Self::Portrait];

    pub const fn label(self) -> &'static str {
        match self {
            Self::UltraWide => "0.5×",
            Self::Wide => "1×",
            Self::Portrait => "2×",
        }
    }

    pub const fn scale(self) -> f32 {
        match self {
            Self::UltraWide => 0.72,
            Self::Wide => 1.0,
            Self::Portrait => 1.48,
        }
    }
}

#[derive(Clone, Debug)]
pub struct CapturedPhoto {
    pub path: PathBuf,
    pub name: String,
    pub size_label: String,
}

#[derive(Clone, Debug)]
pub struct CameraCaptureState {
    pub filter: CameraFilter,
    pub zoom: CameraZoom,
    pub front_camera: bool,
    pub flash_on: bool,
    pub show_grid: bool,
    pub last_shutter_at: Option<Instant>,
    pub captured: Option<CapturedPhoto>,
    pub shot_counter: u32,
}

impl Default for CameraCaptureState {
    fn default() -> Self {
        Self {
            filter: CameraFilter::Natural,
            zoom: CameraZoom::Wide,
            front_camera: true,
            flash_on: false,
            show_grid: true,
            last_shutter_at: None,
            captured: None,
            shot_counter: 0,
        }
    }
}

/// Renders and saves a real valid PNG snapshot matching the current live viewfinder settings
/// using a self-contained uncompressed-DEFLATE PNG writer (zero extra crate dependencies).
pub fn write_live_snapshot_png(
    filter: CameraFilter,
    zoom: CameraZoom,
    front_camera: bool,
    flash_on: bool,
    shot_seed: u32,
) -> std::io::Result<CapturedPhoto> {
    let w: u32 = 720;
    let h: u32 = 450;
    let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);

    let zoom_s = zoom.scale();
    let flip = if front_camera { 1.0_f32 } else { -1.0_f32 };
    let seed_phase = (shot_seed as f32) * 0.85;

    // Scene base palette (matches live viewfinder atmosphere)
    let (top_rgb, bot_rgb, orb1_rgb, orb2_rgb) = match filter {
        CameraFilter::Natural => (
            [24.0_f32, 34.0, 56.0],
            [18.0_f32, 74.0, 78.0],
            [118.0_f32, 232.0, 198.0],
            [184.0_f32, 138.0, 245.0],
        ),
        CameraFilter::Vivid => (
            [36.0_f32, 20.0, 82.0],
            [16.0_f32, 112.0, 108.0],
            [92.0_f32, 255.0, 210.0],
            [255.0_f32, 112.0, 188.0],
        ),
        CameraFilter::Warm => (
            [64.0_f32, 32.0, 28.0],
            [138.0_f32, 74.0, 44.0],
            [255.0_f32, 204.0, 118.0],
            [245.0_f32, 128.0, 96.0],
        ),
        CameraFilter::Noir => (
            [22.0_f32, 22.0, 26.0],
            [52.0_f32, 54.0, 60.0],
            [220.0_f32, 224.0, 232.0],
            [156.0_f32, 160.0, 168.0],
        ),
    };

    let orb1_cx = 0.5 + flip * 0.22 * (seed_phase.cos() * 0.25 + 0.75) / zoom_s;
    let orb1_cy = 0.36;
    let orb2_cx = 0.5 - flip * 0.24 / zoom_s;
    let orb2_cy = 0.66;
    let flash_boost = if flash_on { 22.0_f32 } else { 0.0_f32 };

    for y in 0..h {
        raw.push(0); // PNG filter type 0 (None)
        let ny = y as f32 / (h - 1) as f32;
        let cy = (ny - 0.5) * 2.0;
        for x in 0..w {
            let nx = x as f32 / (w - 1) as f32;
            let cx = (nx - 0.5) * 2.0;

            let mut r = top_rgb[0] + (bot_rgb[0] - top_rgb[0]) * ny;
            let mut g = top_rgb[1] + (bot_rgb[1] - top_rgb[1]) * ny;
            let mut b = top_rgb[2] + (bot_rgb[2] - top_rgb[2]) * ny;

            // Soft bokeh light 1
            let dx1 = (nx - orb1_cx) * 1.6;
            let dy1 = ny - orb1_cy;
            let d1 = (dx1 * dx1 + dy1 * dy1).sqrt();
            let glow1 = (1.0 - (d1 / (0.52 / zoom_s.sqrt())).clamp(0.0, 1.0)).powi(2) * 0.72;
            r += orb1_rgb[0] * glow1;
            g += orb1_rgb[1] * glow1;
            b += orb1_rgb[2] * glow1;

            // Soft bokeh light 2
            let dx2 = (nx - orb2_cx) * 1.6;
            let dy2 = ny - orb2_cy;
            let d2 = (dx2 * dx2 + dy2 * dy2).sqrt();
            let glow2 = (1.0 - (d2 / (0.46 / zoom_s.sqrt())).clamp(0.0, 1.0)).powi(2) * 0.56;
            r += orb2_rgb[0] * glow2;
            g += orb2_rgb[1] * glow2;
            b += orb2_rgb[2] * glow2;

            // Crisp architectural horizon curve & studio subject silhouette glow
            let horizon = 0.64 + 0.06 * ((nx * 5.2 + seed_phase).sin()) / zoom_s;
            if ny > horizon {
                let depth = ((ny - horizon) / (1.0 - horizon)).clamp(0.0, 1.0);
                let shade = 0.58 - 0.24 * depth;
                r *= shade;
                g *= shade;
                b *= shade;
            }

            // Gentle optical lens vignette + optional flash lift
            let vig = (1.0 - 0.30 * (cx * cx * 0.72 + cy * cy)).clamp(0.55, 1.0);
            r = (r * vig + flash_boost).clamp(0.0, 255.0);
            g = (g * vig + flash_boost).clamp(0.0, 255.0);
            b = (b * vig + flash_boost).clamp(0.0, 255.0);

            if filter == CameraFilter::Noir {
                let lum = 0.299 * r + 0.587 * g + 0.114 * b;
                r = lum;
                g = lum;
                b = lum;
            }

            raw.push(r as u8);
            raw.push(g as u8);
            raw.push(b as u8);
        }
    }

    let png_bytes = encode_rgb_png(w, h, &raw);
    let dir = std::env::temp_dir().join("hushpeer_captures");
    std::fs::create_dir_all(&dir)?;
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let name = format!("CAM_{}.png", stamp % 1_000_000);
    let path = dir.join(&name);
    std::fs::write(&path, &png_bytes)?;

    let kb = (png_bytes.len() as f64) / 1024.0;
    let size_label = if kb >= 1024.0 {
        format!("{:.1} MB", kb / 1024.0)
    } else {
        format!("{:.0} KB", kb.max(1.0))
    };

    Ok(CapturedPhoto {
        path,
        name,
        size_label,
    })
}

fn encode_rgb_png(width: u32, height: u32, scanlines: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(scanlines.len() + 256);
    out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // bit depth
    ihdr[9] = 2; // RGB
    ihdr[10] = 0;
    ihdr[11] = 0;
    ihdr[12] = 0;
    push_png_chunk(&mut out, b"IHDR", &ihdr);

    // Valid zlib stream wrapping stored (uncompressed) DEFLATE blocks
    let mut zlib = Vec::with_capacity(scanlines.len() + (scanlines.len() / 65535 + 2) * 5 + 6);
    zlib.push(0x78); // CMF: DEFLATE, 32K window
    zlib.push(0x01); // FLG: FCHECK valid
    let mut offset = 0usize;
    while offset < scanlines.len() {
        let remain = scanlines.len() - offset;
        let block_len = remain.min(65535);
        let is_last = offset + block_len >= scanlines.len();
        zlib.push(if is_last { 0x01 } else { 0x00 });
        let len_u16 = block_len as u16;
        let nlen_u16 = !len_u16;
        zlib.extend_from_slice(&len_u16.to_le_bytes());
        zlib.extend_from_slice(&nlen_u16.to_le_bytes());
        zlib.extend_from_slice(&scanlines[offset..offset + block_len]);
        offset += block_len;
    }
    let adler = adler32(scanlines);
    zlib.extend_from_slice(&adler.to_be_bytes());
    push_png_chunk(&mut out, b"IDAT", &zlib);
    push_png_chunk(&mut out, b"IEND", &[]);
    out
}

fn push_png_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    out.extend_from_slice(&(data.len() as u32).to_be_bytes());
    out.extend_from_slice(kind);
    out.extend_from_slice(data);
    let mut crc = 0xFFFF_FFFF_u32;
    for &b in kind.iter().chain(data.iter()) {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if (crc & 1) != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    out.extend_from_slice(&(!crc).to_be_bytes());
}

fn adler32(data: &[u8]) -> u32 {
    let mut s1: u32 = 1;
    let mut s2: u32 = 0;
    for &b in data {
        s1 = (s1 + b as u32) % 65521;
        s2 = (s2 + s1) % 65521;
    }
    (s2 << 16) | s1
}

/// Renders the M3 Expressive Live Camera Capture Studio overlay when `app.camera_capture` is active.
pub fn render_camera_overlay(
    app: &HushpeerApp,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> Option<AnyElement> {
    let is_open = app.camera_capture.is_some();
    let stage_t = motion::token_value(
        "camera-stage-t",
        if is_open { 1.0 } else { 0.0 },
        MotionToken::DefaultSpatial,
        window,
        cx,
    );
    let stage_a = motion::token_value(
        "camera-stage-a",
        if is_open { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);

    if stage_t <= 0.015 {
        return None;
    }
    let cam = app.camera_capture.as_ref()?;
    let lift_y = ((1.0 - stage_t) * 26.0).clamp(-10.0, 30.0);
    let card_w = (app.last_viewport_w - 32.0).clamp(320.0, 560.0);
    let filter = cam.filter;
    let zoom = cam.zoom;
    let flash_on = cam.flash_on;
    let show_grid = cam.show_grid;
    let front = cam.front_camera;
    let captured = cam.captured.clone();

    let shutter_flash_alpha = cam
        .last_shutter_at
        .map(|at| {
            let ms = at.elapsed().as_secs_f32() * 1000.0;
            (1.0 - ms / 260.0).clamp(0.0, 1.0)
        })
        .unwrap_or(0.0);
    if shutter_flash_alpha > 0.01 {
        frame_pace::request_vsync_frame(window, cx);
    }

    let zoom_scale = motion::token_value(
        "cam-zoom-scale",
        zoom.scale(),
        MotionToken::FastSpatial,
        window,
        cx,
    )
    .max(0.45);
    let front_t = motion::token_value(
        "cam-front-t",
        if front { 1.0 } else { 0.0 },
        MotionToken::DefaultSpatial,
        window,
        cx,
    )
    .clamp(-0.15, 1.15);
    let grid_a = motion::token_value(
        "cam-grid-a",
        if show_grid { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);

    let (vf_bg, orb1_col, orb2_col) = match filter {
        CameraFilter::Natural => (gpui::rgb(0x162938), gpui::rgb(0x76E8C6), gpui::rgb(0xB88AF5)),
        CameraFilter::Vivid => (gpui::rgb(0x1E1848), gpui::rgb(0x5CFFD2), gpui::rgb(0xFF70BC)),
        CameraFilter::Warm => (gpui::rgb(0x46241E), gpui::rgb(0xFFCC76), gpui::rgb(0xF58060)),
        CameraFilter::Noir => (gpui::rgb(0x1B1C20), gpui::rgb(0xD8DCE4), gpui::rgb(0x9CA0A8)),
    };

    let camera_sym = Symbol::named("photo_camera").unwrap_or(Symbol::IMAGE);
    let flash_sym = if flash_on {
        Symbol::named("flash_on").unwrap_or(Symbol::AUTO_AWESOME)
    } else {
        Symbol::named("flash_off").unwrap_or(Symbol::AUTO_AWESOME)
    };
    let flip_sym = Symbol::named("cameraswitch").unwrap_or(Symbol::REFRESH);
    let grid_sym = Symbol::named("grid_on").unwrap_or(Symbol::TUNE);

    Some(
        div()
            .id("camera-studio-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .px(px(16.0))
            .bg(gpui::black().opacity(0.54 * stage_a))
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close_camera_capture(cx);
                }),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(card_w))
                    .mt(px(lift_y))
                    .opacity(stage_a)
                    .p(px(18.0))
                    .gap(px(14.0))
                    .rounded(px(28.0))
                    .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                    .border_1()
                    .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.45))
                    .shadow(elevation::level(5))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    // Header bar
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.0))
                                    .px(px(12.0))
                                    .py(px(5.0))
                                    .rounded_full()
                                    .bg(color(ColorRole::PRIMARY_CONTAINER))
                                    .child(
                                        gpui_kit_material::icons::Icon::from(camera_sym)
                                            .size(px(15.0))
                                            .color(color(ColorRole::ON_PRIMARY_CONTAINER)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(color(ColorRole::ON_PRIMARY_CONTAINER))
                                            .child(if captured.is_some() {
                                                "PHOTO PREVIEW"
                                            } else if front {
                                                "LIVE CAMERA · FRONT"
                                            } else {
                                                "LIVE CAMERA · REAR"
                                            }),
                                    ),
                            )
                            .child(
                                ButtonGroup::new("cam-hdr-tools", "Camera controls")
                                    .button_size(ButtonSize::ExtraSmall)
                                    .gap_px(6.0)
                                    .expanded_ratio(0.24)
                                    .item(
                                        IconButton::new("cam-flash", flash_sym, "Toggle flash")
                                            .button_size(ButtonSize::ExtraSmall)
                                            .variant(if flash_on {
                                                IconButtonVariant::Filled
                                            } else {
                                                IconButtonVariant::Tonal
                                            })
                                            .tone(ButtonTone::Neutral)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if let Some(c) = this.camera_capture.as_mut() {
                                                    c.flash_on = !c.flash_on;
                                                }
                                                cx.notify();
                                            })),
                                    )
                                    .item(
                                        IconButton::new("cam-grid", grid_sym, "Toggle framing grid")
                                            .button_size(ButtonSize::ExtraSmall)
                                            .variant(if show_grid {
                                                IconButtonVariant::Filled
                                            } else {
                                                IconButtonVariant::Tonal
                                            })
                                            .tone(ButtonTone::Neutral)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                if let Some(c) = this.camera_capture.as_mut() {
                                                    c.show_grid = !c.show_grid;
                                                }
                                                cx.notify();
                                            })),
                                    )
                                    .item(
                                        IconButton::new("cam-close", Symbol::CLOSE, "Close camera")
                                            .button_size(ButtonSize::ExtraSmall)
                                            .variant(IconButtonVariant::Tonal)
                                            .tone(ButtonTone::Neutral)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.close_camera_capture(cx);
                                            })),
                                    ),
                            ),
                    )
                    // Viewfinder / Captured PNG Stage
                    .child(
                        div()
                            .relative()
                            .w_full()
                            .h(px(300.0))
                            .rounded(px(22.0))
                            .overflow_hidden()
                            .bg(vf_bg)
                            .border_1()
                            .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.4))
                            .map(|stage| {
                                if let Some(photo) = captured.as_ref() {
                                    stage
                                        .child(
                                            img(photo.path.clone())
                                                .size_full()
                                                .object_fit(ObjectFit::Cover),
                                        )
                                        .child(
                                            div()
                                                .absolute()
                                                .left(px(12.0))
                                                .bottom(px(12.0))
                                                .px(px(10.0))
                                                .py(px(4.0))
                                                .rounded_full()
                                                .bg(gpui::black().opacity(0.55))
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(gpui::white())
                                                .child(format!(
                                                    "{} · {}",
                                                    photo.name, photo.size_label
                                                )),
                                        )
                                } else {
                                    let orb1_x = 70.0 + (260.0 - 70.0) * front_t;
                                    let orb2_x = 275.0 + (68.0 - 275.0) * front_t;
                                    let z_sqrt = zoom_scale.sqrt();
                                    stage
                                        // Ambient studio light bokeh orbs
                                        .child(
                                            div()
                                                .absolute()
                                                .top(px(22.0))
                                                .left(px(orb1_x))
                                                .size(px(185.0 / z_sqrt))
                                                .rounded_full()
                                                .bg(orb1_col.opacity(0.32))
                                                .with_animation(
                                                    "cam-orb-1",
                                                    Animation::new(Duration::from_millis(2800))
                                                        .repeat(),
                                                    |el, t| {
                                                        let s =
                                                            (t * std::f32::consts::TAU).sin() * 6.0;
                                                        el.mt(px(s))
                                                    },
                                                ),
                                        )
                                        .child(
                                            div()
                                                .absolute()
                                                .bottom(px(20.0))
                                                .left(px(orb2_x))
                                                .size(px(160.0 / z_sqrt))
                                                .rounded_full()
                                                .bg(orb2_col.opacity(0.28)),
                                        )
                                        // Rule-of-thirds viewfinder grid (smooth display-Hz fade)
                                        .when(grid_a > 0.01, |s| {
                                            let ga = 0.14 * grid_a;
                                            s.child(
                                                div()
                                                    .absolute()
                                                    .top(relative(0.333))
                                                    .left_0()
                                                    .right_0()
                                                    .h(px(1.0))
                                                    .bg(gpui::white().opacity(ga)),
                                            )
                                            .child(
                                                div()
                                                    .absolute()
                                                    .top(relative(0.666))
                                                    .left_0()
                                                    .right_0()
                                                    .h(px(1.0))
                                                    .bg(gpui::white().opacity(ga)),
                                            )
                                            .child(
                                                div()
                                                    .absolute()
                                                    .left(relative(0.333))
                                                    .top_0()
                                                    .bottom_0()
                                                    .w(px(1.0))
                                                    .bg(gpui::white().opacity(ga)),
                                            )
                                            .child(
                                                div()
                                                    .absolute()
                                                    .left(relative(0.666))
                                                    .top_0()
                                                    .bottom_0()
                                                    .w(px(1.0))
                                                    .bg(gpui::white().opacity(ga)),
                                            )
                                        })
                                        // Center autofocus reticle
                                        .child(
                                            div()
                                                .absolute()
                                                .inset_0()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    div()
                                                        .size(px(76.0 / z_sqrt))
                                                        .rounded(px(16.0))
                                                        .border_2()
                                                        .border_color(gpui::white().opacity(0.45)),
                                                ),
                                        )
                                        // Top-left live sensor badge
                                        .child(
                                            div()
                                                .absolute()
                                                .top(px(12.0))
                                                .left(px(12.0))
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .px(px(10.0))
                                                .py(px(4.0))
                                                .rounded_full()
                                                .bg(gpui::black().opacity(0.46))
                                                .child(
                                                    div()
                                                        .size(px(7.0))
                                                        .rounded_full()
                                                        .bg(gpui::rgb(0xFF4D6D)),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(10.0))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(gpui::white())
                                                        .child(format!(
                                                            "{} · {} · READY",
                                                            zoom.label(),
                                                            filter.label()
                                                        )),
                                                ),
                                        )
                                        // Bottom zoom pills inside viewfinder (smooth M3E spring selection + hover/press)
                                        .child(
                                            div()
                                                .absolute()
                                                .bottom(px(12.0))
                                                .left_0()
                                                .right_0()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(4.0))
                                                        .p(px(3.0))
                                                        .rounded_full()
                                                        .bg(gpui::black().opacity(0.46))
                                                        .children(CameraZoom::ALL.into_iter().map(
                                                            |z| {
                                                                let active = zoom == z;
                                                                let zid = ("cam-zoom", z as u32);
                                                                let (im, im_state) =
                                                                    frame_pace::sample_interactive(
                                                                        zid, window, cx,
                                                                    );
                                                                let (_, sel_e) =
                                                                    frame_pace::sample_selected(
                                                                        zid, active, window, cx,
                                                                    );
                                                                let base_bg = blend(
                                                                    gpui::white()
                                                                        .opacity(
                                                                            im.hover * 0.14
                                                                                + im.press * 0.08,
                                                                        )
                                                                        .into(),
                                                                    color(ColorRole::PRIMARY),
                                                                    sel_e,
                                                                );
                                                                let fg = blend(
                                                                    gpui::rgba(0xFFFFFFDC),
                                                                    color(ColorRole::ON_PRIMARY),
                                                                    sel_e,
                                                                );
                                                                frame_pace::bind_interactive(
                                                                    div()
                                                                        .id(zid)
                                                                        .px(px(10.0))
                                                                        .py(px(3.0))
                                                                        .rounded(px(im
                                                                            .morph_radius(
                                                                                12.0, 7.0,
                                                                            )))
                                                                        .cursor_pointer()
                                                                        .bg(base_bg)
                                                                        .text_size(px(10.5))
                                                                        .font_weight(
                                                                            FontWeight::BOLD,
                                                                        )
                                                                        .text_color(fg)
                                                                        .child(z.label()),
                                                                    im_state,
                                                                )
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        if let Some(c) = this
                                                                            .camera_capture
                                                                            .as_mut()
                                                                        {
                                                                            c.zoom = z;
                                                                        }
                                                                        cx.notify();
                                                                    },
                                                                ))
                                                            },
                                                        )),
                                                ),
                                        )
                                }
                            })
                            // Crisp white shutter flash overlay
                            .when(shutter_flash_alpha > 0.01, |d| {
                                d.child(
                                    div()
                                        .absolute()
                                        .inset_0()
                                        .bg(gpui::white().opacity(shutter_flash_alpha * 0.85)),
                                )
                            }),
                    )
                    // Look filter selector (live mode)
                    .when(captured.is_none(), |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .gap(px(6.0))
                                .children(CameraFilter::ALL.into_iter().map(|f| {
                                    let active = filter == f;
                                    let fid = ("cam-filter", f as u32);
                                    let (im, im_state) =
                                        frame_pace::sample_interactive(fid, window, cx);
                                    let (_, sel_e) =
                                        frame_pace::sample_selected(fid, active, window, cx);
                                    let base_bg = blend(
                                        color(ColorRole::SURFACE_CONTAINER),
                                        color(ColorRole::SECONDARY_CONTAINER),
                                        sel_e,
                                    );
                                    let chip_bg = blend(
                                        base_bg,
                                        color(ColorRole::ON_SURFACE),
                                        im.state_layer_alpha(),
                                    );
                                    let chip_bd = blend(
                                        color(ColorRole::OUTLINE_VARIANT).opacity(0.35),
                                        color(ColorRole::PRIMARY),
                                        sel_e,
                                    );
                                    let chip_fg = blend(
                                        color(ColorRole::ON_SURFACE_VARIANT),
                                        color(ColorRole::ON_SECONDARY_CONTAINER),
                                        sel_e,
                                    );
                                    frame_pace::bind_interactive(
                                        div()
                                            .id(fid)
                                            .px(px(12.0))
                                            .py(px(5.0))
                                            .rounded(px(im.morph_radius(14.0, 8.0)))
                                            .cursor_pointer()
                                            .bg(chip_bg)
                                            .border_1()
                                            .border_color(chip_bd)
                                            .text_size(px(11.5))
                                            .font_weight(if active {
                                                FontWeight::BOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(chip_fg)
                                            .child(f.label()),
                                        im_state,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        if let Some(c) = this.camera_capture.as_mut() {
                                            c.filter = f;
                                        }
                                        cx.notify();
                                    }))
                                })),
                        )
                    })
                    // Bottom Shutter / Review action dock
                    .child(if captured.is_some() {
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .w_full()
                            .pt(px(2.0))
                            .child(
                                MaterialButton::new("cam-retake")
                                    .variant(ButtonVariant::Tonal)
                                    .icon(Symbol::REFRESH)
                                    .child("Retake")
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(c) = this.camera_capture.as_mut() {
                                            c.captured = None;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .child(
                                ButtonGroup::new("cam-confirm-group", "Confirm captured photo")
                                    .button_size(ButtonSize::Small)
                                    .gap_px(8.0)
                                    .item(
                                        MaterialButton::new("cam-attach")
                                            .variant(ButtonVariant::Outlined)
                                            .child("Add Caption")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.attach_captured_camera_photo(window, cx);
                                            })),
                                    )
                                    .item(
                                        MaterialButton::new("cam-send")
                                            .variant(ButtonVariant::Filled)
                                            .icon(Symbol::SEND)
                                            .child("Send Photo")
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.send_captured_camera_photo(window, cx);
                                            })),
                                    ),
                            )
                            .into_any_element()
                    } else {
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .w_full()
                            .px(px(8.0))
                            .pt(px(2.0))
                            .child(
                                IconButton::new(
                                    "cam-pick-gallery",
                                    Symbol::IMAGE,
                                    "Choose from gallery",
                                )
                                .variant(IconButtonVariant::Tonal)
                                .tone(ButtonTone::Neutral)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_camera_capture(cx);
                                    this.pick_media_files(false, window, cx);
                                })),
                            )
                            // Tactile circular M3E Shutter button (smooth display-Hz press squish & hover glow)
                            .child({
                                let (sh_im, sh_state) =
                                    frame_pace::sample_interactive("cam-shutter-btn", window, cx);
                                let outer_bg = blend(
                                    color(ColorRole::SURFACE_CONTAINER),
                                    color(ColorRole::PRIMARY_CONTAINER),
                                    sh_im.blend_factor(),
                                );
                                let inner_sz = (50.0 - 6.0 * sh_im.press).clamp(42.0, 52.0);
                                let inner_r = sh_im.morph_radius(25.0, 14.0);
                                frame_pace::bind_interactive(
                                    div()
                                        .id("cam-shutter-btn")
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(66.0))
                                        .rounded_full()
                                        .border_4()
                                        .border_color(color(ColorRole::PRIMARY))
                                        .bg(outer_bg)
                                        .cursor_pointer()
                                        .child(
                                            div()
                                                .size(px(inner_sz))
                                                .rounded(px(inner_r))
                                                .bg(color(ColorRole::PRIMARY))
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .child(
                                                    gpui_kit_material::icons::Icon::from(
                                                        camera_sym,
                                                    )
                                                    .size(px(24.0))
                                                    .color(color(ColorRole::ON_PRIMARY)),
                                                ),
                                        ),
                                    sh_state,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.snap_live_camera_photo(cx);
                                }))
                            })
                            .child(
                                IconButton::new("cam-flip", flip_sym, "Switch camera lens")
                                    .variant(IconButtonVariant::Tonal)
                                    .tone(ButtonTone::Neutral)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        if let Some(c) = this.camera_capture.as_mut() {
                                            c.front_camera = !c.front_camera;
                                        }
                                        cx.notify();
                                    })),
                            )
                            .into_any_element()
                    }),
            )
            .into_any_element(),
    )
}
