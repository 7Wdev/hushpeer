//! Multi-tone M3 Expressive avatars and 2D scattered "Music night out" header constellation.

use crate::theme_state::avatar_tone_colors;
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::prelude::*;
use gpui_kit_material::shapes::polygon_path;
use gpui_kit_material::theme::color;

/// Total duration of the display-Hz constellation popup & accumulation entrance.
pub const CONSTELLATION_INTRO_DURATION_SECS: f32 = 0.94;

const CONSTELLATION_SHAPES: [ShapeKind; 5] = [
    ShapeKind::Cookie9Sided,
    ShapeKind::Sunny,
    ShapeKind::Clover4Leaf,
    ShapeKind::SoftBurst,
    ShapeKind::Flower,
];

/// Crisp multi-tone circular monogram avatar with an optional surface cutout ring.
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
        .when_some(ring_color, |d, ring| d.border_2().border_color(ring))
        .child(label)
}

fn shape_monogram_badge(
    id: impl Into<ElementId>,
    shape: ShapeKind,
    size_px: f32,
    bg_role: ColorRole,
    fg_role: ColorRole,
    text: Option<SharedString>,
) -> Div {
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
        .map_or_else(|| "G".into(), |(s, _)| s.chars().take(1).collect::<String>().into());
    let init1: SharedString = members
        .get(1)
        .map_or_else(|| "R".into(), |(s, _)| s.chars().take(1).collect::<String>().into());
    let init2: SharedString = members
        .get(2)
        .map_or_else(|| "+".into(), |(s, _)| s.chars().take(1).collect::<String>().into());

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

fn mini_dot(bg: Rgba, fg: Rgba, ch: SharedString, _ring: Rgba) -> Div {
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

    div()
        .absolute()
        .left(px(place.cx - sz * 0.5))
        .top(px(place.cy - sz * 0.5))
        .opacity(place.alpha)
        .child(
            div()
                .id(id)
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(sz))
                .rounded_full()
                .bg(bg)
                .when(show_ring, |d| d.border_2().border_color(surface_bg))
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
