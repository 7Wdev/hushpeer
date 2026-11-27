//! Multi-tone M3 Expressive avatars and 2D scattered "Music night out" header constellation.

use crate::theme_state::avatar_tone_colors;
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::prelude::*;
use gpui_kit_material::theme::color;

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

/// True 2D Scattered M3 Expressive Constellation Collage for active group headers
/// (scalable so wide headers showcase larger expressive avatars while narrow headers stay clean).
pub fn render_header_constellation(
    members: &[(String, u8)],
    shape_step: usize,
    surface_bg: Rgba,
    scale: f32,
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

    div()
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
        )
}
