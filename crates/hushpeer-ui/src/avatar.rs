//! Multi-tone M3 Expressive avatars and 2D scattered "Music night out" header constellation.

use crate::theme_state::avatar_tone_colors;
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::motion::{self, MotionToken};
use gpui_kit_material::prelude::*;
use gpui_kit_material::shapes::polygon_path;
use gpui_kit_material::theme::color;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, OnceLock};

const AVATAR_ELENA_JPG: &[u8] = include_bytes!("../assets/avatars/elena.jpg");
const AVATAR_MARCUS_JPG: &[u8] = include_bytes!("../assets/avatars/marcus.jpg");
const AVATAR_JASMINE_JPG: &[u8] = include_bytes!("../assets/avatars/jasmine.jpg");
const AVATAR_ARIA_JPG: &[u8] = include_bytes!("../assets/avatars/aria.jpg");
const AVATAR_ALEX_JPG: &[u8] = include_bytes!("../assets/avatars/alex.jpg");

static PHOTO_ELENA: OnceLock<Arc<RenderImage>> = OnceLock::new();
static PHOTO_MARCUS: OnceLock<Arc<RenderImage>> = OnceLock::new();
static PHOTO_JASMINE: OnceLock<Arc<RenderImage>> = OnceLock::new();
static PHOTO_ARIA: OnceLock<Arc<RenderImage>> = OnceLock::new();
static PHOTO_ALEX: OnceLock<Arc<RenderImage>> = OnceLock::new();

const MORPH_DIM: u32 = 96;

static SHAPE_MASKS: OnceLock<Mutex<HashMap<(ShapeKind, u32), Arc<Vec<u8>>>>> = OnceLock::new();
static SHAPED_PHOTOS: OnceLock<Mutex<HashMap<(&'static str, ShapeKind), Arc<RenderImage>>>> =
    OnceLock::new();
static MORPH_BASE_BGRA: OnceLock<Mutex<HashMap<&'static str, Arc<Vec<u8>>>>> = OnceLock::new();

fn decode_embedded_jpeg(bytes: &[u8]) -> Arc<RenderImage> {
    Image::from_bytes(ImageFormat::Jpeg, bytes.to_vec())
        .to_image_data(SvgRenderer::new(Arc::new(())))
        .expect("embedded avatar JPEG must decode")
}

fn canonical_photo_key(initials: &str) -> Option<&'static str> {
    match initials {
        "EV" => Some("EV"),
        "MC" => Some("MC"),
        "JK" => Some("JK"),
        "AP" => Some("AP"),
        "AX" => Some("AX"),
        _ => None,
    }
}

/// Returns a synchronously pre-decoded `RenderImage` profile picture for select contacts
/// (so photos render immediately on frame 0 with zero async decode pop-in), while leaving
/// other contacts with clean Material 3 Expressive tonal monogram avatars.
pub fn avatar_photo_for_initials(initials: &str) -> Option<Arc<RenderImage>> {
    match initials {
        "EV" => Some(PHOTO_ELENA.get_or_init(|| decode_embedded_jpeg(AVATAR_ELENA_JPG)).clone()),
        "MC" => Some(PHOTO_MARCUS.get_or_init(|| decode_embedded_jpeg(AVATAR_MARCUS_JPG)).clone()),
        "JK" => Some(PHOTO_JASMINE.get_or_init(|| decode_embedded_jpeg(AVATAR_JASMINE_JPG)).clone()),
        "AP" => Some(PHOTO_ARIA.get_or_init(|| decode_embedded_jpeg(AVATAR_ARIA_JPG)).clone()),
        "AX" => Some(PHOTO_ALEX.get_or_init(|| decode_embedded_jpeg(AVATAR_ALEX_JPG)).clone()),
        _ => None,
    }
}

/// Rasterizes an antialiased `dim x dim` alpha mask for any closed cubic Bézier outline
/// (either a resting `ShapeKind` polygon or an interpolated `Morph` frame) using exact cubic
/// flattening + 4x vertical supersampled analytical scanline coverage, matching
/// `MaterialShape`'s centering and scale.
fn rasterize_outline_mask(each: impl Fn(&mut dyn FnMut([f32; 8])), dim: u32) -> Vec<u8> {
    let mut ctrl_min_x = f32::MAX;
    let mut ctrl_min_y = f32::MAX;
    let mut ctrl_max_x = f32::MIN;
    let mut ctrl_max_y = f32::MIN;
    let mut cubic_count = 0usize;
    each(&mut |p| {
        cubic_count += 1;
        for i in (0..8).step_by(2) {
            ctrl_min_x = ctrl_min_x.min(p[i]);
            ctrl_min_y = ctrl_min_y.min(p[i + 1]);
            ctrl_max_x = ctrl_max_x.max(p[i]);
            ctrl_max_y = ctrl_max_y.max(p[i + 1]);
        }
    });
    let w = dim as usize;
    let h = dim as usize;
    if cubic_count == 0 || w == 0 || h == 0 {
        return vec![0u8; w * h];
    }

    let mid_x = (ctrl_min_x + ctrl_max_x) * 0.5;
    let mid_y = (ctrl_min_y + ctrl_max_y) * 0.5;

    // Flatten each cubic into 12 sub-segments and measure actual curve span around `mid`.
    const SUBDIV: usize = 12;
    let mut pts: Vec<(f32, f32)> = Vec::with_capacity(cubic_count * SUBDIV + 1);
    let mut max_dx = 0.5_f32;
    let mut max_dy = 0.5_f32;
    let mut first = true;
    each(&mut |p| {
        let [a0x, a0y, c0x, c0y, c1x, c1y, a1x, a1y] = p;
        if first {
            let dx = a0x - mid_x;
            let dy = a0y - mid_y;
            max_dx = max_dx.max(dx.abs());
            max_dy = max_dy.max(dy.abs());
            pts.push((dx, dy));
            first = false;
        }
        for s in 1..=SUBDIV {
            let t = s as f32 / SUBDIV as f32;
            let u = 1.0 - t;
            let uu = u * u;
            let tt = t * t;
            let uuu = uu * u;
            let ttt = tt * t;
            let x = uuu * a0x + 3.0 * uu * t * c0x + 3.0 * u * tt * c1x + ttt * a1x;
            let y = uuu * a0y + 3.0 * uu * t * c0y + 3.0 * u * tt * c1y + ttt * a1y;
            let dx = x - mid_x;
            let dy = y - mid_y;
            max_dx = max_dx.max(dx.abs());
            max_dy = max_dy.max(dy.abs());
            pts.push((dx, dy));
        }
    });

    // Leave a 1px antialiasing safety margin around the perimeter so curved lobes never clip.
    let half_dim = dim as f32 * 0.5;
    let max_half = max_dx.max(max_dy).max(0.5);
    let side = (dim as f32 - 2.0) / (max_half * 2.0);

    let mut edges: Vec<(f32, f32, f32, f32)> = Vec::with_capacity(pts.len());
    for pair in pts.windows(2) {
        let (x0, y0) = (half_dim + pair[0].0 * side, half_dim + pair[0].1 * side);
        let (x1, y1) = (half_dim + pair[1].0 * side, half_dim + pair[1].1 * side);
        if (y1 - y0).abs() > 1e-6 {
            edges.push((x0, y0, x1, y1));
        }
    }
    if let (Some(&last), Some(&first)) = (pts.last(), pts.first()) {
        let (x0, y0) = (half_dim + last.0 * side, half_dim + last.1 * side);
        let (x1, y1) = (half_dim + first.0 * side, half_dim + first.1 * side);
        if (y1 - y0).abs() > 1e-6 {
            edges.push((x0, y0, x1, y1));
        }
    }

    const SUB_Y: usize = 4;
    let mut mask = vec![0u8; w * h];
    let mut row_cov = vec![0.0_f32; w];
    let mut xs: Vec<f32> = Vec::with_capacity(32);

    for y in 0..h {
        row_cov.fill(0.0);
        for sy in 0..SUB_Y {
            let sample_y = y as f32 + (sy as f32 + 0.5) / SUB_Y as f32;
            xs.clear();
            for &(x0, y0, x1, y1) in &edges {
                if (y0 <= sample_y && y1 > sample_y) || (y1 <= sample_y && y0 > sample_y) {
                    let t = (sample_y - y0) / (y1 - y0);
                    xs.push(x0 + t * (x1 - x0));
                }
            }
            xs.sort_unstable_by(|a, b| a.total_cmp(b));
            for span in xs.chunks_exact(2) {
                let x_start = span[0].clamp(0.0, w as f32);
                let x_end = span[1].clamp(0.0, w as f32);
                if x_end <= x_start {
                    continue;
                }
                let ix0 = (x_start.floor() as usize).min(w.saturating_sub(1));
                let ix1 = ((x_end.ceil() as usize).saturating_sub(1)).min(w.saturating_sub(1));
                for x in ix0..=ix1 {
                    let cov = (x_end.min((x + 1) as f32) - x_start.max(x as f32)).clamp(0.0, 1.0);
                    row_cov[x] += cov;
                }
            }
        }
        let row_off = y * w;
        let inv_sub = 255.0 / SUB_Y as f32;
        for x in 0..w {
            mask[row_off + x] = (row_cov[x] * inv_sub).round().clamp(0.0, 255.0) as u8;
        }
    }

    mask
}

fn shape_alpha_mask(shape: ShapeKind, dim: u32) -> Arc<Vec<u8>> {
    let cache = SHAPE_MASKS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(existing) = cache.lock().unwrap().get(&(shape, dim)).cloned() {
        return existing;
    }
    let mask = rasterize_outline_mask(
        |visit| {
            for c in shape.polygon().cubics() {
                visit(c.points);
            }
        },
        dim,
    );
    let arc = Arc::new(mask);
    cache.lock().unwrap().insert((shape, dim), arc.clone());
    arc
}

/// Self-contained zero-dependency uncompressed-DEFLATE RGBA PNG encoder for in-memory
/// synchronous `RenderImage` creation.
fn encode_rgba_png(width: u32, height: u32, scanlines: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(scanlines.len() + 256);
    out.extend_from_slice(&[137, 80, 78, 71, 13, 10, 26, 10]);

    let mut ihdr = [0u8; 13];
    ihdr[0..4].copy_from_slice(&width.to_be_bytes());
    ihdr[4..8].copy_from_slice(&height.to_be_bytes());
    ihdr[8] = 8; // 8-bit per channel
    ihdr[9] = 6; // RGBA
    push_png_chunk(&mut out, b"IHDR", &ihdr);

    let mut zlib = Vec::with_capacity(scanlines.len() + (scanlines.len() / 65535 + 2) * 5 + 6);
    zlib.push(0x78);
    zlib.push(0x01);
    let mut offset = 0usize;
    while offset < scanlines.len() {
        let block_len = (scanlines.len() - offset).min(65535);
        let is_last = offset + block_len >= scanlines.len();
        zlib.push(if is_last { 0x01 } else { 0x00 });
        let len_u16 = block_len as u16;
        zlib.extend_from_slice(&len_u16.to_le_bytes());
        zlib.extend_from_slice(&(!len_u16).to_le_bytes());
        zlib.extend_from_slice(&scanlines[offset..offset + block_len]);
        offset += block_len;
    }
    zlib.extend_from_slice(&adler32(scanlines).to_be_bytes());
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

fn build_masked_render_image(bgra: &[u8], mask: &[u8], dim: u32) -> Option<Arc<RenderImage>> {
    let w_usize = dim as usize;
    let h_usize = dim as usize;
    if bgra.len() < w_usize * h_usize * 4 || mask.len() < w_usize * h_usize {
        return None;
    }
    let mut scanlines = Vec::with_capacity((w_usize * 4 + 1) * h_usize);
    for y in 0..h_usize {
        scanlines.push(0); // PNG filter type 0 (None)
        let row_pix = y * w_usize;
        for x in 0..w_usize {
            let p = row_pix + x;
            let src = p * 4;
            // Convert GPUI BGRA -> straight-alpha RGBA, keeping RGB intact on edge pixels
            // so GPU bilinear filtering never introduces dark fringe artifacts.
            scanlines.push(bgra[src + 2]);
            scanlines.push(bgra[src + 1]);
            scanlines.push(bgra[src]);
            scanlines.push(mask[p]);
        }
    }
    let png = encode_rgba_png(dim, dim, &scanlines);
    Image::from_bytes(ImageFormat::Png, png)
        .to_image_data(SvgRenderer::new(Arc::new(())))
        .ok()
}

/// Returns a 2x2 box-filtered `96x96` BGRA copy of an avatar photo for ultra-fast (~0.2ms)
/// display-Hz live Material Shape morph frames.
fn morph_base_bgra(key: &'static str) -> Option<Arc<Vec<u8>>> {
    let cache = MORPH_BASE_BGRA.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(existing) = cache.lock().unwrap().get(key).cloned() {
        return Some(existing);
    }

    let base = avatar_photo_for_initials(key)?;
    let src = base.as_bytes(0)?;
    let size = base.size(0);
    let sw = size.width.0 as usize;
    let sh = size.height.0 as usize;
    let dw = MORPH_DIM as usize;
    let dh = MORPH_DIM as usize;
    if sw == 0 || sh == 0 {
        return None;
    }

    let mut dst = vec![0u8; dw * dh * 4];
    if sw == dw * 2 && sh == dh * 2 {
        for y in 0..dh {
            let sy = y * 2;
            for x in 0..dw {
                let sx = x * 2;
                let i00 = (sy * sw + sx) * 4;
                let i10 = i00 + 4;
                let i01 = ((sy + 1) * sw + sx) * 4;
                let i11 = i01 + 4;
                let di = (y * dw + x) * 4;
                for c in 0..4 {
                    let sum = src[i00 + c] as u32
                        + src[i10 + c] as u32
                        + src[i01 + c] as u32
                        + src[i11 + c] as u32;
                    dst[di + c] = ((sum + 2) >> 2) as u8;
                }
            }
        }
    } else {
        for y in 0..dh {
            let sy = (y * sh / dh).min(sh - 1);
            for x in 0..dw {
                let sx = (x * sw / dw).min(sw - 1);
                let si = (sy * sw + sx) * 4;
                let di = (y * dw + x) * 4;
                dst[di..di + 4].copy_from_slice(&src[si..si + 4]);
            }
        }
    }

    let arc = Arc::new(dst);
    cache.lock().unwrap().insert(key, arc.clone());
    Some(arc)
}

/// Generates one live display-Hz morphed avatar `RenderImage` at `progress` between `from` and
/// `to` (matching `MaterialShape`'s `Morph::for_each_cubic`, including spring overshoot).
pub fn morphed_avatar_photo(
    initials: &str,
    from: ShapeKind,
    to: ShapeKind,
    progress: f32,
) -> Option<Arc<RenderImage>> {
    let key = canonical_photo_key(initials)?;
    let bgra = morph_base_bgra(key)?;
    let morph = from.morph_to(to);
    let mask = rasterize_outline_mask(
        |visit| {
            morph.for_each_cubic(progress, |c| visit(c.points));
        },
        MORPH_DIM,
    );
    build_masked_render_image(&bgra, &mask, MORPH_DIM)
}

/// Returns the contact's profile photo cleanly masked to an exact Material 3 Expressive
/// `ShapeKind` silhouette (cached forever as a zero-latency `Arc<RenderImage>`).
pub fn shaped_avatar_photo(initials: &str, shape: ShapeKind) -> Option<Arc<RenderImage>> {
    let key = canonical_photo_key(initials)?;
    let cache = SHAPED_PHOTOS.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(existing) = cache.lock().unwrap().get(&(key, shape)).cloned() {
        return Some(existing);
    }

    let base = avatar_photo_for_initials(key)?;
    let bgra = base.as_bytes(0)?;
    let size = base.size(0);
    let w = size.width.0 as u32;
    let h = size.height.0 as u32;
    if w == 0 || h == 0 || w != h {
        return None;
    }

    let mask = shape_alpha_mask(shape, w);
    let shaped = build_masked_render_image(bgra, &mask, w)?;
    cache.lock().unwrap().insert((key, shape), shaped.clone());
    Some(shaped)
}

/// Synchronously pre-decodes all embedded profile photos, morph bases, and initial
/// Material-Shape masks at app startup (~10ms total) so every avatar renders immediately
/// on Frame 0 and morphs with zero hitch on first click.
pub fn prewarm_avatars() {
    for key in ["EV", "MC", "JK", "AP", "AX"] {
        let _ = avatar_photo_for_initials(key);
        let _ = morph_base_bgra(key);
    }
    for (idx, shape) in CONSTELLATION_SHAPES.into_iter().enumerate() {
        let _ = shape_alpha_mask(shape, 192);
        let next = CONSTELLATION_SHAPES[(idx + 1) % CONSTELLATION_SHAPES.len()];
        let _ = shape.morph_to(next);
    }
    // Pre-build the default resting/intro shaped slots (`s0 = Cookie9Sided`, `s4 = Flower`)
    // for all photo contacts so opening any group chat has 0.0ms first-frame decode latency.
    for key in ["EV", "MC", "JK", "AP", "AX"] {
        let _ = shaped_avatar_photo(key, ShapeKind::Cookie9Sided);
        let _ = shaped_avatar_photo(key, ShapeKind::Flower);
    }
}

/// Total duration of the display-Hz constellation popup & accumulation entrance.
pub const CONSTELLATION_INTRO_DURATION_SECS: f32 = 0.94;

const CONSTELLATION_SHAPES: [ShapeKind; 5] = [
    ShapeKind::Cookie9Sided,
    ShapeKind::Sunny,
    ShapeKind::Clover4Leaf,
    ShapeKind::SoftBurst,
    ShapeKind::Flower,
];

/// Crisp circular avatar: renders the contact's profile photo when they have one set,
/// or a multi-tone Material 3 Expressive monogram avatar otherwise.
pub fn render_tonal_avatar(
    id: impl Into<ElementId>,
    initials: impl Into<SharedString>,
    tone_slot: u8,
    size_px: f32,
    ring_color: Option<Rgba>,
) -> Stateful<Div> {
    let (bg, fg) = avatar_tone_colors(tone_slot);
    let font_px = (size_px * 0.37).max(9.0);
    let label: SharedString = initials.into();

    if let Some(photo) = avatar_photo_for_initials(label.as_ref()) {
        if let Some(ring) = ring_color {
            return div()
                .id(id)
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(size_px))
                .rounded_full()
                .bg(ring)
                .p(px(2.0))
                .child(
                    div()
                        .size_full()
                        .rounded_full()
                        .overflow_hidden()
                        .child(
                            img(photo)
                                .size_full()
                                .rounded_full()
                                .object_fit(ObjectFit::Cover),
                        ),
                );
        }
        return div()
            .id(id)
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .size(px(size_px))
            .rounded_full()
            .overflow_hidden()
            .child(
                img(photo)
                    .size_full()
                    .rounded_full()
                    .object_fit(ObjectFit::Cover),
            );
    }

    if let Some(ring) = ring_color {
        return div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .size(px(size_px))
            .rounded_full()
            .bg(ring)
            .p(px(2.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size_full()
                    .rounded_full()
                    .bg(bg)
                    .text_color(fg)
                    .text_size(px(font_px))
                    .font_weight(FontWeight::BOLD)
                    .child(label),
            );
    }

    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(size_px))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_size(px(font_px))
        .font_weight(FontWeight::BOLD)
        .child(label)
}

const MORPH_HISTORY: usize = 8;

struct MorphPhotoState {
    kinds: [ShapeKind; MORPH_HISTORY],
    generation: usize,
    active_frame: Option<Arc<RenderImage>>,
    retire_frame: Option<Arc<RenderImage>>,
    last_key: Option<(ShapeKind, ShapeKind, i32)>,
}

impl MorphPhotoState {
    fn new(kind: ShapeKind) -> Self {
        Self {
            kinds: [kind; MORPH_HISTORY],
            generation: 0,
            active_frame: None,
            retire_frame: None,
            last_key: None,
        }
    }

    fn current(&self) -> ShapeKind {
        self.kinds[self.generation % MORPH_HISTORY]
    }

    fn advance(&mut self, kind: ShapeKind) -> usize {
        if self.current() != kind {
            self.generation += 1;
            self.kinds[self.generation % MORPH_HISTORY] = kind;
        }
        self.generation
    }

    fn resolve_frame(&self, shown: f32) -> (ShapeKind, ShapeKind, f32) {
        if self.generation == 0 {
            let k = self.current();
            return (k, k, 1.0);
        }
        let oldest = self.generation.saturating_sub(MORPH_HISTORY - 1);
        let last = (shown.ceil().max(0.0) as usize).clamp(oldest + 1, self.generation);
        let progress = shown - (last - 1) as f32;
        let from = self.kinds[(last - 1) % MORPH_HISTORY];
        let to = self.kinds[last % MORPH_HISTORY];
        let clamped = if last == oldest + 1 {
            progress.max(0.0)
        } else {
            progress
        };
        (from, to, clamped)
    }
}

/// Display-Hz spring-morphing Material-Shape-masked profile photo synchronized lock-step
/// with `MaterialShape::animated(true)` (`MotionToken::DefaultSpatial`), with safe 1-frame-
/// delayed GPU atlas eviction so repeated morphs leak zero atlas memory.
#[derive(IntoElement)]
struct MorphingShapedAvatar {
    id: ElementId,
    initials: &'static str,
    shape: ShapeKind,
    size_px: f32,
}

impl MorphingShapedAvatar {
    fn new(id: impl Into<ElementId>, initials: &'static str, shape: ShapeKind, size_px: f32) -> Self {
        Self {
            id: id.into(),
            initials,
            shape,
            size_px,
        }
    }
}

impl RenderOnce for MorphingShapedAvatar {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(
            (self.id.clone(), self.initials),
            cx,
            |_, _| MorphPhotoState::new(self.shape),
        );

        let generation = {
            let held = state.read(cx);
            if held.current() == self.shape {
                held.generation
            } else {
                state.update(cx, |s, _| s.advance(self.shape))
            }
        };

        let shown = motion::token_value(
            (self.id.clone(), self.initials),
            generation as f32,
            MotionToken::DefaultSpatial,
            window,
            cx,
        );

        let (from, to, progress) = state.read(cx).resolve_frame(shown);
        let settled = from == to
            || ((shown - generation as f32).abs() < 0.004 && (progress - 1.0).abs() < 0.004);

        let image = if settled {
            // Drop any finished transient morph frames cleanly from the GPU sprite atlas.
            let mut to_drop: [Option<Arc<RenderImage>>; 2] = [None, None];
            let needs_cleanup = {
                let s = state.read(cx);
                s.active_frame.is_some() || s.retire_frame.is_some()
            };
            if needs_cleanup {
                state.update(cx, |s, _| {
                    to_drop[0] = s.retire_frame.take();
                    to_drop[1] = s.active_frame.take();
                    s.last_key = None;
                });
                for img_opt in to_drop.into_iter().flatten() {
                    let _ = window.drop_image(img_opt);
                }
            }
            shaped_avatar_photo(self.initials, to)
        } else {
            let q = (progress * 240.0).round() as i32;
            let frame_key = (from, to, q);
            let cached_same = {
                let s = state.read(cx);
                if s.last_key == Some(frame_key) {
                    s.active_frame.clone()
                } else {
                    None
                }
            };
            if let Some(existing) = cached_same {
                Some(existing)
            } else if let Some(fresh) = morphed_avatar_photo(self.initials, from, to, progress) {
                let retired = state.update(cx, |s, _| {
                    let drop_now = s.retire_frame.take();
                    s.retire_frame = s.active_frame.replace(fresh.clone());
                    s.last_key = Some(frame_key);
                    drop_now
                });
                if let Some(old) = retired {
                    let _ = window.drop_image(old);
                }
                Some(fresh)
            } else {
                shaped_avatar_photo(self.initials, to)
            }
        };

        div()
            .relative()
            .flex_shrink_0()
            .size(px(self.size_px))
            .when_some(image, |d, photo| {
                d.child(img(photo).size_full().object_fit(ObjectFit::Contain))
            })
    }
}

fn shape_monogram_badge(
    id: impl Into<ElementId>,
    shape: ShapeKind,
    size_px: f32,
    bg_role: ColorRole,
    fg_role: ColorRole,
    text: Option<SharedString>,
) -> AnyElement {
    if let Some(ref initials) = text {
        if let Some(key) = canonical_photo_key(initials.as_ref()) {
            return MorphingShapedAvatar::new(id, key, shape, size_px).into_any_element();
        }
    }

    let font_px = (size_px * 0.34).max(9.0);
    div()
        .relative()
        .flex_shrink_0()
        .size(px(size_px))
        .child(
            MaterialShape::new(id, shape)
                .size(size_px)
                .color(bg_role)
                .animated(true),
        )
        .when_some(text, |d, label| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(font_px))
                    .font_weight(FontWeight::BOLD)
                    .text_color(color(fg_role))
                    .child(label),
            )
        })
        .into_any_element()
}

/// 2x2 expressive mini collage badge for group chats in the sidebar.
pub fn render_group_sidebar_avatar(
    cid: u32,
    members: &[(String, u8)],
    surface_bg: Rgba,
) -> Div {
    let (bg0, fg0) = avatar_tone_colors(members.first().map_or(1, |m| m.1));
    let (bg1, fg1) = avatar_tone_colors(members.get(1).map_or(2, |m| m.1));
    let (bg2, fg2) = avatar_tone_colors(members.get(2).map_or(4, |m| m.1));

    let init0: SharedString = members
        .first()
        .map_or_else(|| "G".into(), |(s, _)| s.clone().into());
    let init1: SharedString = members
        .get(1)
        .map_or_else(|| "R".into(), |(s, _)| s.clone().into());
    let init2: SharedString = members
        .get(2)
        .map_or_else(|| "+".into(), |(s, _)| s.clone().into());

    div()
        .relative()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .flex_shrink_0()
        .size(px(44.0))
        .rounded(px(16.0))
        .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
        .border_1()
        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.45))
        .p(px(3.0))
        .gap(px(2.0))
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .child(mini_dot(bg0, fg0, init0, surface_bg))
                .child(mini_dot(bg1, fg1, init1, surface_bg)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(2.0))
                .child(mini_dot(bg2, fg2, init2, surface_bg))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(17.0))
                        .child(
                            MaterialShape::new(("sb-grp-shape", cid), ShapeKind::Sunny)
                                .size(16.0)
                                .color(ColorRole::PRIMARY),
                        ),
                ),
        )
}

fn mini_dot(bg: Rgba, fg: Rgba, initials: SharedString, _ring: Rgba) -> Div {
    if let Some(photo) = avatar_photo_for_initials(initials.as_ref()) {
        return div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(17.0))
            .rounded_full()
            .overflow_hidden()
            .child(
                img(photo)
                    .size_full()
                    .rounded_full()
                    .object_fit(ObjectFit::Cover),
            );
    }
    let ch: SharedString = initials.chars().take(1).collect::<String>().into();
    div()
        .flex()
        .items_center()
        .justify_center()
        .size(px(17.0))
        .rounded_full()
        .bg(bg)
        .text_color(fg)
        .text_size(px(9.0))
        .font_weight(FontWeight::BOLD)
        .child(ch)
}

/// Analytical underdamped M3 Expressive spring response (`0.0 -> 1.0`, C-infinity smooth
/// at any display refresh rate: 60Hz / 120Hz / 144Hz / 240Hz / 360Hz+).
#[inline]
fn expressive_spring(elapsed_s: f32, zeta: f32, omega: f32) -> f32 {
    if elapsed_s <= 0.0 {
        return 0.0;
    }
    let wd = omega * (1.0 - zeta * zeta).sqrt();
    let decay = (-zeta * omega * elapsed_s).exp();
    1.0 - decay * ((wd * elapsed_s).cos() + (zeta * omega / wd) * (wd * elapsed_s).sin())
}

#[derive(Clone, Copy)]
struct ConstellationSpec {
    /// Final unscaled top-left `(x, y)` and bounding `size` inside the `176 x 68` stage.
    left: f32,
    top: f32,
    size: f32,
    /// Stagger delay in seconds so elements pop up progressively and accumulate into formation.
    delay_s: f32,
    /// Starting radial fraction from the center nucleus (`0.0` = dead center, `1.0` = final spot).
    origin_blend: f32,
    /// Subtle vertical lift offset at launch (`+px` = rises upward into place).
    lift_y: f32,
    /// Gentle curved tangential swirl (`px`) mid-flight so items arc organically around the center.
    arc_swirl: f32,
    /// Starting clockwise rotation in degrees for M3E shapes (`-> 0.0` at rest).
    spin_deg: f32,
    /// True for decorative M3E accent sparks (slightly livelier spring bounce).
    is_spark: bool,
}

#[derive(Clone, Copy)]
struct AnimatedPlacement {
    cx: f32,
    cy: f32,
    size: f32,
    scale_p: f32,
    alpha: f32,
    rot_deg: f32,
}

impl ConstellationSpec {
    #[inline]
    fn eval(&self, elapsed_s: f32, k: f32) -> Option<AnimatedPlacement> {
        let local_t = elapsed_s - self.delay_s;
        if local_t <= 0.0 {
            return None;
        }
        // Center hero nucleus sits at `(86.0, 34.0)` in unscaled stage coordinates.
        const NUCLEUS_X: f32 = 86.0;
        const NUCLEUS_Y: f32 = 34.0;

        let final_cx = self.left + self.size * 0.5;
        let final_cy = self.top + self.size * 0.5;
        let start_cx = NUCLEUS_X + (final_cx - NUCLEUS_X) * self.origin_blend;
        let start_cy = NUCLEUS_Y + (final_cy - NUCLEUS_Y) * self.origin_blend + self.lift_y;

        // Smooth scale spring (crisp M3E overshoot) + calmer radial glide spring
        let (scale_zeta, scale_omega) = if self.is_spark {
            (0.55, 21.5)
        } else {
            (0.60, 19.5)
        };
        let scale_p = expressive_spring(local_t, scale_zeta, scale_omega).max(0.0);
        let pos_p = expressive_spring(local_t, 0.72, 15.5);

        // Tangential orbital swirl peaks smoothly mid-flight and vanishes cleanly at rest
        let dx = final_cx - NUCLEUS_X;
        let dy = final_cy - NUCLEUS_Y;
        let dist = dx.hypot(dy).max(1.0);
        let perp_x = -dy / dist;
        let perp_y = dx / dist;
        let u_arc = (local_t / 0.34).clamp(0.0, 1.0);
        let arc_env = (u_arc * std::f32::consts::PI).sin() * (-local_t * 3.8).exp();

        let cx = (start_cx + (final_cx - start_cx) * pos_p + perp_x * self.arc_swirl * arc_env) * k;
        let cy = (start_cy + (final_cy - start_cy) * pos_p + perp_y * self.arc_swirl * arc_env) * k;
        let size = (self.size * k * scale_p).max(0.0);
        if size < 1.5 {
            return None;
        }

        let fade_dur = if self.is_spark { 0.085 } else { 0.075 };
        let alpha = (local_t / fade_dur).clamp(0.0, 1.0);
        let rot_deg = self.spin_deg * (1.0 - pos_p);

        Some(AnimatedPlacement {
            cx,
            cy,
            size,
            scale_p,
            alpha,
            rot_deg,
        })
    }
}

fn render_animated_avatar_node(
    id: impl Into<ElementId>,
    initials: SharedString,
    tone_slot: u8,
    surface_bg: Rgba,
    place: AnimatedPlacement,
) -> AnyElement {
    let (bg, fg) = avatar_tone_colors(tone_slot);
    let sz = place.size;
    let font_px = (sz * 0.37).max(4.0);
    let text_a = (((place.scale_p - 0.22) / 0.35).clamp(0.0, 1.0)) * place.alpha;
    let show_ring = sz >= 12.0;

    if let Some(photo) = avatar_photo_for_initials(initials.as_ref()) {
        let node = if show_ring {
            div()
                .id(id)
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(sz))
                .rounded_full()
                .bg(surface_bg)
                .p(px(2.0))
                .child(
                    div()
                        .size_full()
                        .rounded_full()
                        .overflow_hidden()
                        .child(
                            img(photo)
                                .size_full()
                                .rounded_full()
                                .object_fit(ObjectFit::Cover),
                        ),
                )
        } else {
            div()
                .id(id)
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(sz))
                .rounded_full()
                .overflow_hidden()
                .child(
                    img(photo)
                        .size_full()
                        .rounded_full()
                        .object_fit(ObjectFit::Cover),
                )
        };
        return div()
            .absolute()
            .left(px(place.cx - sz * 0.5))
            .top(px(place.cy - sz * 0.5))
            .opacity(place.alpha)
            .child(node)
            .into_any_element();
    }

    let monogram = if show_ring {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .size(px(sz))
            .rounded_full()
            .bg(surface_bg)
            .p(px(2.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size_full()
                    .rounded_full()
                    .bg(bg)
                    .when(text_a > 0.02, |d| {
                        d.child(
                            div()
                                .opacity(text_a)
                                .text_color(fg)
                                .text_size(px(font_px))
                                .font_weight(FontWeight::BOLD)
                                .child(initials),
                        )
                    }),
            )
    } else {
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .flex_shrink_0()
            .size(px(sz))
            .rounded_full()
            .bg(bg)
            .when(text_a > 0.02, |d| {
                d.child(
                    div()
                        .opacity(text_a)
                        .text_color(fg)
                        .text_size(px(font_px))
                        .font_weight(FontWeight::BOLD)
                        .child(initials),
                )
            })
    };

    div()
        .absolute()
        .left(px(place.cx - sz * 0.5))
        .top(px(place.cy - sz * 0.5))
        .opacity(place.alpha)
        .child(monogram)
        .into_any_element()
}

fn render_animated_shape_node(
    shape: ShapeKind,
    bg_role: ColorRole,
    fg_role: ColorRole,
    text: Option<SharedString>,
    place: AnimatedPlacement,
) -> AnyElement {
    let sz = place.size;
    if let Some(ref initials) = text {
        if let Some(photo) = shaped_avatar_photo(initials.as_ref(), shape) {
            return div()
                .absolute()
                .left(px(place.cx - sz * 0.5))
                .top(px(place.cy - sz * 0.5))
                .size(px(sz))
                .opacity(place.alpha)
                .child(img(photo).size_full().object_fit(ObjectFit::Contain))
                .into_any_element();
        }
    }

    // Slight padding around the GPU path canvas so rotating lobes never clip.
    let box_sz = (sz * 1.18).max(2.0);
    let fill = color(bg_role).opacity(place.alpha);
    let rot = place.rot_deg;
    let font_px = (sz * 0.34).max(4.0);
    let text_a = (((place.scale_p - 0.24) / 0.34).clamp(0.0, 1.0)) * place.alpha;

    div()
        .absolute()
        .left(px(place.cx - box_sz * 0.5))
        .top(px(place.cy - box_sz * 0.5))
        .size(px(box_sz))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    if let Some(path) = polygon_path(shape.polygon(), bounds.center(), sz, rot) {
                        window.paint_path(path, fill);
                    }
                },
            )
            .size_full(),
        )
        .when_some(text, |d, label| {
            if text_a <= 0.02 {
                return d;
            }
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .flex()
                    .items_center()
                    .justify_center()
                    .opacity(text_a)
                    .text_size(px(font_px))
                    .font_weight(FontWeight::BOLD)
                    .text_color(color(fg_role))
                    .child(label),
            )
        })
        .into_any_element()
}

/// True 2D Scattered M3 Expressive Constellation Collage for active group headers
/// with display-Hz-native staggered popup & orbital accumulation on app launch or group entry.
pub fn render_header_constellation(
    members: &[(String, u8)],
    shape_step: usize,
    surface_bg: Rgba,
    scale: f32,
    intro_elapsed_s: f32,
) -> Div {
    let pick_initials = |idx: usize, fallback: &'static str| -> SharedString {
        members
            .get(idx)
            .map(|(s, _)| SharedString::from(s.clone()))
            .unwrap_or_else(|| fallback.into())
    };
    let pick_slot = |idx: usize, fallback: u8| -> u8 {
        members.get(idx).map_or(fallback, |(_, slot)| *slot)
    };

    let s0 = CONSTELLATION_SHAPES[shape_step % 5];
    let s1 = CONSTELLATION_SHAPES[(shape_step + 1) % 5];
    let s2 = CONSTELLATION_SHAPES[(shape_step + 2) % 5];
    let s3 = CONSTELLATION_SHAPES[(shape_step + 3) % 5];
    let s4 = CONSTELLATION_SHAPES[(shape_step + 4) % 5];
    let k = scale.clamp(0.85, 1.4);

    // Once settled (`>= CONSTELLATION_INTRO_DURATION_SECS`), hand off seamlessly to resting
    // `MaterialShape::animated(true)` elements so clicking the header morphs shapes at 0% idle cost.
    if intro_elapsed_s >= CONSTELLATION_INTRO_DURATION_SECS {
        return div()
            .relative()
            .w(px(176.0 * k))
            .h(px(68.0 * k))
            .flex_shrink_0()
            // 1. Center hero circular avatar (member 0)
            .child(
                div().absolute().left(px(66.0 * k)).top(px(14.0 * k)).child(
                    render_tonal_avatar(
                        "hc-av-0",
                        pick_initials(0, "AX"),
                        pick_slot(0, 0),
                        40.0 * k,
                        Some(surface_bg),
                    ),
                ),
            )
            // 2. Top-left scalloped M3 shape monogram (member 1)
            .child(
                div().absolute().left(px(25.0 * k)).top(px(2.0 * k)).child(
                    shape_monogram_badge(
                        "hc-sh-1",
                        s0,
                        30.0 * k,
                        ColorRole::TERTIARY,
                        ColorRole::ON_TERTIARY,
                        Some(pick_initials(1, "JK")),
                    ),
                ),
            )
            // 3. Mid-left circular avatar (member 2)
            .child(
                div().absolute().left(px(10.0 * k)).top(px(32.0 * k)).child(
                    render_tonal_avatar(
                        "hc-av-2",
                        pick_initials(2, "MR"),
                        pick_slot(2, 2),
                        26.0 * k,
                        Some(surface_bg),
                    ),
                ),
            )
            // 4. Bottom-left decorative M3 spark
            .child(
                div().absolute().left(px(43.0 * k)).top(px(46.0 * k)).child(
                    shape_monogram_badge(
                        "hc-sp-3",
                        s1,
                        18.0 * k,
                        ColorRole::PRIMARY,
                        ColorRole::ON_PRIMARY,
                        None,
                    ),
                ),
            )
            // 5. Top-center small decorative clover
            .child(
                div().absolute().left(px(60.0 * k)).top(px(0.0)).child(
                    shape_monogram_badge(
                        "hc-sp-4",
                        s2,
                        15.0 * k,
                        ColorRole::SECONDARY,
                        ColorRole::ON_SECONDARY,
                        None,
                    ),
                ),
            )
            // 6. Top-right circular avatar (member 3)
            .child(
                div().absolute().left(px(105.0 * k)).top(px(3.0 * k)).child(
                    render_tonal_avatar(
                        "hc-av-5",
                        pick_initials(3, "LO"),
                        pick_slot(3, 1),
                        27.0 * k,
                        Some(surface_bg),
                    ),
                ),
            )
            // 7. Mid-right flower badge (member 4)
            .child(
                div().absolute().left(px(111.0 * k)).top(px(27.0 * k)).child(
                    shape_monogram_badge(
                        "hc-sh-6",
                        s4,
                        33.0 * k,
                        ColorRole::PRIMARY_CONTAINER,
                        ColorRole::ON_PRIMARY_CONTAINER,
                        Some(pick_initials(4, "SK")),
                    ),
                ),
            )
            // 8. Bottom-right small circular avatar (member 5)
            .child(
                div().absolute().left(px(93.0 * k)).top(px(47.0 * k)).child(
                    render_tonal_avatar(
                        "hc-av-7",
                        pick_initials(5, "+"),
                        pick_slot(5, 4),
                        21.0 * k,
                        Some(surface_bg),
                    ),
                ),
            )
            // 9. Far-right trailing burst
            .child(
                div().absolute().left(px(147.0 * k)).top(px(15.0 * k)).child(
                    shape_monogram_badge(
                        "hc-sp-8",
                        s3,
                        16.0 * k,
                        ColorRole::TERTIARY,
                        ColorRole::ON_TERTIARY,
                        None,
                    ),
                ),
            );
    }

    // Active entrance choreography:
    // Center hero pops up first -> members bloom outward in staggered orbital waves ->
    // decorative M3E accent shapes pop and twist into the negative spaces.
    const SPECS: [ConstellationSpec; 9] = [
        // 0: Center hero circular avatar (AX) — nucleus pops up first
        ConstellationSpec {
            left: 66.0,
            top: 14.0,
            size: 40.0,
            delay_s: 0.00,
            origin_blend: 0.0,
            lift_y: 10.0,
            arc_swirl: 0.0,
            spin_deg: 0.0,
            is_spark: false,
        },
        // 1: Top-left scalloped shape (JK)
        ConstellationSpec {
            left: 25.0,
            top: 2.0,
            size: 30.0,
            delay_s: 0.06,
            origin_blend: 0.18,
            lift_y: 6.0,
            arc_swirl: 6.0,
            spin_deg: -34.0,
            is_spark: false,
        },
        // 2: Mid-left outer circular avatar (MR)
        ConstellationSpec {
            left: 10.0,
            top: 32.0,
            size: 26.0,
            delay_s: 0.20,
            origin_blend: 0.24,
            lift_y: 5.0,
            arc_swirl: -7.0,
            spin_deg: 0.0,
            is_spark: false,
        },
        // 3: Bottom-left decorative M3 spark
        ConstellationSpec {
            left: 43.0,
            top: 46.0,
            size: 18.0,
            delay_s: 0.28,
            origin_blend: 0.34,
            lift_y: 4.0,
            arc_swirl: -4.5,
            spin_deg: 46.0,
            is_spark: true,
        },
        // 4: Top-center decorative clover
        ConstellationSpec {
            left: 60.0,
            top: 0.0,
            size: 15.0,
            delay_s: 0.24,
            origin_blend: 0.32,
            lift_y: 5.0,
            arc_swirl: 4.0,
            spin_deg: -48.0,
            is_spark: true,
        },
        // 5: Top-right circular avatar (LO)
        ConstellationSpec {
            left: 105.0,
            top: 3.0,
            size: 27.0,
            delay_s: 0.10,
            origin_blend: 0.18,
            lift_y: 6.0,
            arc_swirl: -6.0,
            spin_deg: 0.0,
            is_spark: false,
        },
        // 6: Mid-right flower badge (SK)
        ConstellationSpec {
            left: 111.0,
            top: 27.0,
            size: 33.0,
            delay_s: 0.14,
            origin_blend: 0.20,
            lift_y: 5.0,
            arc_swirl: 6.5,
            spin_deg: 36.0,
            is_spark: false,
        },
        // 7: Bottom-right small circular avatar (EV)
        ConstellationSpec {
            left: 93.0,
            top: 47.0,
            size: 21.0,
            delay_s: 0.18,
            origin_blend: 0.22,
            lift_y: 4.0,
            arc_swirl: -4.5,
            spin_deg: 0.0,
            is_spark: false,
        },
        // 8: Far-right trailing burst
        ConstellationSpec {
            left: 147.0,
            top: 15.0,
            size: 16.0,
            delay_s: 0.32,
            origin_blend: 0.38,
            lift_y: 4.0,
            arc_swirl: 5.0,
            spin_deg: -54.0,
            is_spark: true,
        },
    ];

    let mut stage = div()
        .relative()
        .w(px(176.0 * k))
        .h(px(68.0 * k))
        .flex_shrink_0();

    if let Some(p) = SPECS[0].eval(intro_elapsed_s, k) {
        stage = stage.child(render_animated_avatar_node(
            "hc-av-0",
            pick_initials(0, "AX"),
            pick_slot(0, 0),
            surface_bg,
            p,
        ));
    }
    if let Some(p) = SPECS[1].eval(intro_elapsed_s, k) {
        stage = stage.child(render_animated_shape_node(
            s0,
            ColorRole::TERTIARY,
            ColorRole::ON_TERTIARY,
            Some(pick_initials(1, "JK")),
            p,
        ));
    }
    if let Some(p) = SPECS[2].eval(intro_elapsed_s, k) {
        stage = stage.child(render_animated_avatar_node(
            "hc-av-2",
            pick_initials(2, "MR"),
            pick_slot(2, 2),
            surface_bg,
            p,
        ));
    }
    if let Some(p) = SPECS[3].eval(intro_elapsed_s, k) {
        stage = stage.child(render_animated_shape_node(
            s1,
            ColorRole::PRIMARY,
            ColorRole::ON_PRIMARY,
            None,
            p,
        ));
    }
    if let Some(p) = SPECS[4].eval(intro_elapsed_s, k) {
        stage = stage.child(render_animated_shape_node(
            s2,
            ColorRole::SECONDARY,
            ColorRole::ON_SECONDARY,
            None,
            p,
        ));
    }
    if let Some(p) = SPECS[5].eval(intro_elapsed_s, k) {
        stage = stage.child(render_animated_avatar_node(
            "hc-av-5",
            pick_initials(3, "LO"),
            pick_slot(3, 1),
            surface_bg,
            p,
        ));
    }
    if let Some(p) = SPECS[6].eval(intro_elapsed_s, k) {
        stage = stage.child(render_animated_shape_node(
            s4,
            ColorRole::PRIMARY_CONTAINER,
            ColorRole::ON_PRIMARY_CONTAINER,
            Some(pick_initials(4, "SK")),
            p,
        ));
    }
    if let Some(p) = SPECS[7].eval(intro_elapsed_s, k) {
        stage = stage.child(render_animated_avatar_node(
            "hc-av-7",
            pick_initials(5, "+"),
            pick_slot(5, 4),
            surface_bg,
            p,
        ));
    }
    if let Some(p) = SPECS[8].eval(intro_elapsed_s, k) {
        stage = stage.child(render_animated_shape_node(
            s3,
            ColorRole::TERTIARY,
            ColorRole::ON_TERTIARY,
            None,
            p,
        ));
    }

    stage
}

#[cfg(test)]
mod tests {
    use super::*;

    #[::core::prelude::v1::test]
    fn avatars_decode_synchronously_and_mask_without_channel_swap() {
        prewarm_avatars();

        for key in ["EV", "MC", "JK", "AP", "AX"] {
            let base = avatar_photo_for_initials(key).expect("avatar must decode");
            let sz = base.size(0);
            assert_eq!(sz.width.0, 192);
            assert_eq!(sz.height.0, 192);
            let base_bytes = base.as_bytes(0).expect("BGRA bytes");
            assert_eq!(base_bytes.len(), 192 * 192 * 4);
        }
        assert!(avatar_photo_for_initials("DB").is_none());
        assert!(shaped_avatar_photo("DB", ShapeKind::Cookie9Sided).is_none());

        for shape in CONSTELLATION_SHAPES {
            let base = avatar_photo_for_initials("EV").unwrap();
            let shaped = shaped_avatar_photo("EV", shape).expect("shaped avatar must build");
            assert_eq!(shaped.size(0), base.size(0));
            let base_b = base.as_bytes(0).unwrap();
            let shaped_b = shaped.as_bytes(0).unwrap();

            // Corner (0, 0) must be fully transparent (masked out by MaterialShape).
            assert_eq!(shaped_b[3], 0, "corner pixel for {shape:?} should have alpha=0");

            // Center pixel (96, 96) must be opaque AND preserve exact BGRA channels (no R/B swap!).
            let center_off = (96 * 192 + 96) * 4;
            assert_eq!(
                shaped_b[center_off + 3],
                255,
                "center pixel for {shape:?} should be opaque"
            );
            assert_eq!(
                &shaped_b[center_off..center_off + 3],
                &base_b[center_off..center_off + 3],
                "shaped BGRA channels must match base photo exactly for {shape:?}"
            );
        }

        // Verify live mid-morph & spring-overshoot photo rasterization
        for p in [0.0_f32, 0.25, 0.5, 0.75, 1.0, 1.08] {
            let morphed = morphed_avatar_photo("JK", ShapeKind::Cookie9Sided, ShapeKind::Sunny, p)
                .expect("morphed avatar frame must build");
            let sz = morphed.size(0);
            assert_eq!(sz.width.0, MORPH_DIM as i32);
            assert_eq!(sz.height.0, MORPH_DIM as i32);
            let mb = morphed.as_bytes(0).unwrap();
            assert_eq!(mb[3], 0, "corner pixel at morph progress {p} should be transparent");
            let mid = ((MORPH_DIM as usize / 2) * MORPH_DIM as usize + (MORPH_DIM as usize / 2)) * 4;
            assert_eq!(mb[mid + 3], 255, "center pixel at morph progress {p} should be opaque");
        }
    }
}
