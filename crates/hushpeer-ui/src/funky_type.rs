//! GPU-rasterized M3 Expressive Multilingual Display Typography (`FunkyWordArt`):
//! - 10 distinct expressive & artistic styles: `Slant`, `3D Pop`, `Wave`, `Neon`, `Sticker`,
//!   `Brush`, `Editorial`, `Retro`, `Mono`, and `Ribbon`
//! - Native script-aware typography across 40+ languages with dedicated first-class craft for
//!   English/Latin, Hebrew (Guttman Haim, Yad-Brush, Hadassah/Stam, Gisha, Miriam Fixed),
//!   and Arabic (Cairo, Aldhabi Diwani calligraphy, Dubai, Andalus, Simplified Arabic Fixed)
//! - 100% cursive-safe RTL shaping (never splits Arabic/Indic/niqqud mid-word during Wave).

use crate::{render_flag_text, resolve_funky_typography};
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::theme::{blend, color};
use hushpeer_core::{FunkyStyle, MsgKind, ScriptKind, detect_dominant_script};

/// True if `text` contains combining marks (e.g. Hebrew niqqud, Arabic harakat, Indic matras)
/// that must stay fused with their base letters.
fn has_combining_marks(s: &str) -> bool {
    s.chars().any(|c| {
        matches!(
            c as u32,
            0x0300..=0x036F
                | 0x0591..=0x05C7
                | 0x0610..=0x061A
                | 0x064B..=0x065F
                | 0x0670
                | 0x0900..=0x0903
                | 0x093A..=0x094F
                | 0x0E31
                | 0x0E34..=0x0E3A
                | 0x0E47..=0x0E4E
        )
    })
}

/// Renders any of the 10 funky & stylistic display text treatments with native script shaping.
pub fn render_funky_word(
    id: impl Into<ElementId>,
    raw_payload: &str,
    kind: MsgKind,
    is_outgoing: bool,
    primary_tint: Option<Rgba>,
) -> AnyElement {
    let (style, body) = FunkyStyle::decode(kind, raw_payload).unwrap_or((FunkyStyle::Slant, raw_payload));
    let trimmed = body.trim();
    let script = detect_dominant_script(trimmed);
    let is_rtl = script.is_rtl();

    // Only uppercase cased scripts for punchy poster styles; preserve natural case for Brush/Editorial/Neon/Mono/Ribbon
    let should_upper = script.supports_uppercase()
        && matches!(
            style,
            FunkyStyle::Slant | FunkyStyle::Extrude | FunkyStyle::Wave | FunkyStyle::Retro
        );
    let clean: SharedString = if should_upper {
        trimmed.to_uppercase().into()
    } else {
        trimmed.to_string().into()
    };

    let char_count = clean.chars().count().max(1);
    let base_px: f32 = if char_count <= 7 {
        58.0
    } else if char_count <= 13 {
        46.0
    } else if char_count <= 22 {
        36.0
    } else {
        30.0
    };

    let (font, weight, use_italic, size_scale) = resolve_funky_typography(style, script);
    let font_px = (base_px * size_scale).clamp(26.0, 80.0);
    let line_px = font_px * if script == ScriptKind::Arabic { 1.32 } else { 1.12 };

    let fg_main = primary_tint.unwrap_or_else(|| {
        if is_outgoing {
            color(ColorRole::PRIMARY)
        } else {
            color(ColorRole::TERTIARY)
        }
    });
    let fg_alt = if is_outgoing {
        color(ColorRole::TERTIARY)
    } else {
        color(ColorRole::PRIMARY)
    };
    let fg_sec = color(ColorRole::SECONDARY);
    let mid_shadow = if is_outgoing {
        color(ColorRole::PRIMARY_CONTAINER)
    } else {
        color(ColorRole::TERTIARY_CONTAINER)
    };
    let deep_shadow = color(ColorRole::SURFACE_CONTAINER_HIGHEST);
    let white: Rgba = rgb(0xffffff).into();

    let styled_text_box = |text_s: SharedString, col: Rgba, size_px: f32, lh_px: f32| {
        let f = font.clone();
        div()
            .font_family(f)
            .font_weight(weight)
            .when(use_italic, |d| d.italic())
            .text_size(px(size_px))
            .line_height(px(lh_px))
            .text_color(col)
            .child(render_flag_text(text_s))
    };

    let shadow_text_box = |text_s: SharedString, col: Rgba, size_px: f32, lh_px: f32| {
        let f = font.clone();
        let vis: SharedString = crate::rtl_shaper::shape_rtl_for_display(&text_s)
            .into_owned()
            .into();
        div()
            .font_family(f)
            .font_weight(weight)
            .when(use_italic, |d| d.italic())
            .text_size(px(size_px))
            .line_height(px(lh_px))
            .text_color(col)
            .child(vis)
    };

    let outer = |inner: AnyElement| {
        div()
            .id(id)
            .flex()
            .w_full()
            .when(is_outgoing, |d| d.justify_end())
            .child(inner)
            .into_any_element()
    };

    match style {
        FunkyStyle::Extrude => {
            // RTL scripts extrude cleanly down-left; LTR extrudes down-right
            let dx_mid = if is_rtl { -3.0 } else { 3.0 };
            let dx_deep = if is_rtl { -6.0 } else { 6.0 };
            let pad_l = if is_rtl { 14.0 } else { 6.0 };
            let pad_r = if is_rtl { 8.0 } else { 18.0 };
            outer(
                div()
                    .relative()
                    .pl(px(pad_l))
                    .pr(px(pad_r))
                    .pt(px(2.0))
                    .pb(px(10.0))
                    .child(
                        div()
                            .absolute()
                            .left(px(pad_l + dx_deep))
                            .top(px(8.0))
                            .pr(px(12.0))
                            .child(shadow_text_box(clean.clone(), deep_shadow, font_px, line_px)),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(pad_l + dx_mid))
                            .top(px(5.0))
                            .pr(px(12.0))
                            .child(shadow_text_box(clean.clone(), mid_shadow, font_px, line_px)),
                    )
                    .child(
                        div()
                            .relative()
                            .pr(px(12.0))
                            .child(styled_text_box(clean, fg_main, font_px, line_px)),
                    )
                    .into_any_element(),
            )
        }

        FunkyStyle::Wave => {
            let wave_px = (font_px * 0.90).clamp(28.0, 56.0);
            let wave_lh = wave_px * if script == ScriptKind::Arabic { 1.32 } else { 1.12 };
            let keep_words_intact = script.is_cursive_or_complex() || has_combining_marks(&clean);

            let mut row = div()
                .flex()
                .flex_wrap()
                .items_center()
                .pl(px(6.0))
                .pr(px(16.0))
                .py(px(8.0));
            if is_rtl {
                row = row.flex_row_reverse();
            }

            if keep_words_intact {
                // 100% cursive-safe & ligature-preserving word wave (Arabic, Persian, Urdu, Indic, Thai, niqqud Hebrew)
                let words: Vec<String> = clean.split_whitespace().map(str::to_string).collect();
                let single_word = words.len() <= 1;
                row = row.gap(px(10.0)).children(words.into_iter().enumerate().map(|(wi, w)| {
                    let offset = if single_word {
                        -3.0
                    } else {
                        ((wi as f32) * 1.45).sin() * 6.5
                    };
                    let col = if wi % 2 == 0 { fg_main } else { fg_alt };
                    let el = div().child(styled_text_box(w.into(), col, wave_px, wave_lh));
                    if offset >= 0.0 {
                        el.mt(px(offset)).into_any_element()
                    } else {
                        el.mb(px(-offset)).into_any_element()
                    }
                }));
            } else {
                let chars: Vec<char> = clean.chars().collect();
                row = row.children(chars.into_iter().enumerate().map(|(idx, ch)| {
                    if ch == ' ' {
                        return div().w(px(14.0)).into_any_element();
                    }
                    let offset = ((idx as f32) * 1.15).sin() * 6.0;
                    let col = if idx % 2 == 0 { fg_main } else { fg_alt };
                    let s: SharedString = ch.to_string().into();
                    let d = div()
                        .pr(px(2.0))
                        .child(styled_text_box(s, col, wave_px, wave_lh));
                    if offset >= 0.0 {
                        d.mt(px(offset)).into_any_element()
                    } else {
                        d.mb(px(-offset)).into_any_element()
                    }
                }));
            }
            outer(row.into_any_element())
        }

        FunkyStyle::Neon => {
            // Multi-pass luminous soft-glow neon tube with subtle ambient horizon reflection
            let glow_core = blend(fg_main, white, 0.52);
            let neon_px = (font_px * 0.94).clamp(28.0, 62.0);
            let neon_lh = neon_px * if script == ScriptKind::Arabic { 1.32 } else { 1.14 };
            let glow_offsets: [(f32, f32, f32); 8] = [
                (-3.5, 0.0, 0.20),
                (3.5, 0.0, 0.20),
                (0.0, -3.5, 0.20),
                (0.0, 3.5, 0.20),
                (-2.0, -2.0, 0.30),
                (2.0, -2.0, 0.30),
                (-2.0, 2.0, 0.30),
                (2.0, 2.0, 0.30),
            ];
            let mut inner = div()
                .relative()
                .flex()
                .flex_col()
                .px(px(16.0))
                .py(px(8.0))
                .rounded(px(20.0))
                .bg(blend(color(ColorRole::SURFACE_CONTAINER_LOWEST), fg_main, 0.08).opacity(0.65));

            let mut text_stack = div().relative().px(px(4.0));
            for (dx, dy, alpha) in glow_offsets {
                text_stack = text_stack.child(
                    div()
                        .absolute()
                        .left(px(4.0 + dx))
                        .top(px(dy))
                        .child(shadow_text_box(
                            clean.clone(),
                            fg_main.opacity(alpha),
                            neon_px,
                            neon_lh,
                        )),
                );
            }
            text_stack = text_stack.child(
                div()
                    .relative()
                    .child(styled_text_box(clean, glow_core, neon_px, neon_lh)),
            );

            inner = inner.child(text_stack).child(
                div()
                    .mt(px(2.0))
                    .h(px(2.5))
                    .w_full()
                    .rounded_full()
                    .bg(linear_gradient(
                        90.0,
                        linear_color_stop(fg_main.opacity(0.0), 0.0),
                        linear_color_stop(fg_main.opacity(0.75), 0.5),
                    )),
            );
            outer(inner.into_any_element())
        }

        FunkyStyle::Sticker => {
            // Die-cut vinyl sticker pop: 8-way crisp die-cut outline halo + soft elevation shadow
            let sticker_px = (font_px * 0.94).clamp(28.0, 62.0);
            let sticker_lh = sticker_px * if script == ScriptKind::Arabic { 1.32 } else { 1.14 };
            let die_cut_ring: Rgba = rgb(0xf8f6ff).into();
            let ring_offsets: [(f32, f32); 8] = [
                (-2.6, 0.0),
                (2.6, 0.0),
                (0.0, -2.6),
                (0.0, 2.6),
                (-1.9, -1.9),
                (1.9, -1.9),
                (-1.9, 1.9),
                (1.9, 1.9),
            ];
            let mut stack = div().relative().px(px(12.0)).py(px(8.0));
            // Soft peel shadow underneath die-cut border
            stack = stack.child(
                div()
                    .absolute()
                    .left(px(14.5))
                    .top(px(12.5))
                    .child(shadow_text_box(
                        clean.clone(),
                        gpui::black().opacity(0.32).into(),
                        sticker_px,
                        sticker_lh,
                    )),
            );
            // Crisp white vinyl die-cut rim
            for (dx, dy) in ring_offsets {
                stack = stack.child(
                    div()
                        .absolute()
                        .left(px(12.0 + dx))
                        .top(px(8.0 + dy))
                        .child(shadow_text_box(
                            clean.clone(),
                            die_cut_ring,
                            sticker_px,
                            sticker_lh,
                        )),
                );
            }
            // Vibrant vinyl ink face
            stack = stack.child(
                div()
                    .relative()
                    .child(styled_text_box(clean, fg_main, sticker_px, sticker_lh)),
            );
            outer(stack.into_any_element())
        }

        FunkyStyle::Brush => {
            // Expressive hand-lettered calligraphy (Andalus/Sakkal Majalla Arabic, Guttman Yad-Brush Hebrew,
            // Segoe Script/Gabriola Latin/Cyrillic) with a GPU-painted organic ink brush swash below!
            let brush_px = (font_px * 0.98).clamp(30.0, 76.0);
            let brush_lh = brush_px * if script == ScriptKind::Arabic { 1.24 } else { 1.15 };
            let swash_col = blend(fg_main, fg_alt, 0.35);

            let swash = canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let ox = f32::from(bounds.origin.x);
                    let oy = f32::from(bounds.origin.y);
                    let w = f32::from(bounds.size.width);
                    let h = f32::from(bounds.size.height);
                    if w <= 16.0 || h <= 2.0 {
                        return;
                    }
                    let steps = 32usize;
                    let mut b = PathBuilder::fill();
                    let mut first = true;
                    for i in 0..=steps {
                        let u = (i as f32) / (steps as f32);
                        let lx = 6.0 + u * (w - 12.0);
                        // Clamp sin() >= 0 because f32::PI.sin() is slightly negative (-8.7e-8), which would NaN in powf!
                        let arch = (u * std::f32::consts::PI).sin().max(0.0);
                        let thick = 0.75 + 3.6 * arch.powf(0.85);
                        let cy = h * 0.62 - arch * 4.2 + (u * 5.2).sin() * 0.85;
                        let pt = point(px(ox + lx), px(oy + cy - thick * 0.5));
                        if first {
                            b.move_to(pt);
                            first = false;
                        } else {
                            b.line_to(pt);
                        }
                    }
                    for i in (0..=steps).rev() {
                        let u = (i as f32) / (steps as f32);
                        let lx = 6.0 + u * (w - 12.0);
                        let arch = (u * std::f32::consts::PI).sin().max(0.0);
                        let thick = 0.75 + 3.6 * arch.powf(0.85);
                        let cy = h * 0.62 - arch * 4.2 + (u * 5.2).sin() * 0.85;
                        b.line_to(point(px(ox + lx), px(oy + cy + thick * 0.5)));
                    }
                    b.close();
                    if let Ok(path) = b.build() {
                        window.paint_path(path, swash_col.opacity(0.82));
                    }
                },
            )
            .w_full()
            .h(px(14.0));

            outer(
                div()
                    .flex()
                    .flex_col()
                    .px(px(12.0))
                    .py(px(4.0))
                    .child(styled_text_box(clean, fg_main, brush_px, brush_lh))
                    .child(swash)
                    .into_any_element(),
            )
        }

        FunkyStyle::Editorial => {
            // High-contrast luxury magazine / ceremonial serif framed by minimal diamond rules
            let ed_px = (font_px * 0.90).clamp(28.0, 58.0);
            let ed_lh = ed_px * if script == ScriptKind::Arabic { 1.32 } else { 1.16 };
            let rule_col = fg_main.opacity(0.45);
            let rule = |col: Rgba| {
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .gap(px(8.0))
                    .child(div().flex_1().h(px(1.0)).bg(col))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(fg_alt.opacity(0.85))
                            .child("✦"),
                    )
                    .child(div().flex_1().h(px(1.0)).bg(col))
            };
            outer(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .px(px(14.0))
                    .py(px(6.0))
                    .gap(px(4.0))
                    .child(rule(rule_col))
                    .child(
                        div()
                            .px(px(6.0))
                            .child(styled_text_box(
                                clean,
                                color(ColorRole::ON_SURFACE),
                                ed_px,
                                ed_lh,
                            )),
                    )
                    .child(rule(rule_col))
                    .into_any_element(),
            )
        }

        FunkyStyle::Retro => {
            // Tri-chromatic Y2K / festival poster stack
            let retro_px = (font_px * 0.96).clamp(28.0, 62.0);
            let retro_lh = retro_px * if script == ScriptKind::Arabic { 1.30 } else { 1.10 };
            let dir = if is_rtl { -1.0_f32 } else { 1.0_f32 };
            let pad_l = if is_rtl { 16.0 } else { 8.0 };
            let pad_r = if is_rtl { 10.0 } else { 18.0 };
            let top_face = blend(fg_main, white, 0.25);

            outer(
                div()
                    .relative()
                    .pl(px(pad_l))
                    .pr(px(pad_r))
                    .pt(px(2.0))
                    .pb(px(12.0))
                    .child(
                        div()
                            .absolute()
                            .left(px(pad_l + dir * 7.5))
                            .top(px(9.5))
                            .child(shadow_text_box(
                                clean.clone(),
                                fg_alt.opacity(0.85),
                                retro_px,
                                retro_lh,
                            )),
                    )
                    .child(
                        div()
                            .absolute()
                            .left(px(pad_l + dir * 4.0))
                            .top(px(5.5))
                            .child(shadow_text_box(
                                clean.clone(),
                                fg_sec.opacity(0.92),
                                retro_px,
                                retro_lh,
                            )),
                    )
                    .child(
                        div()
                            .relative()
                            .child(styled_text_box(clean, top_face, retro_px, retro_lh)),
                    )
                    .into_any_element(),
            )
        }

        FunkyStyle::Mono => {
            // Cyber brutalist monospace stamp pill with crisp accent brackets
            let mono_px = (font_px * 0.78).clamp(22.0, 44.0);
            let mono_lh = mono_px * if script == ScriptKind::Arabic { 1.32 } else { 1.18 };
            let stamp_bg = blend(
                color(ColorRole::SURFACE_CONTAINER_HIGHEST),
                fg_main,
                0.08,
            );
            outer(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(16.0))
                    .py(px(10.0))
                    .rounded(px(14.0))
                    .bg(stamp_bg)
                    .border_1()
                    .border_color(fg_main.opacity(0.65))
                    .child(
                        div()
                            .w(px(4.0))
                            .h(px(mono_px * 0.85))
                            .rounded_full()
                            .bg(fg_main),
                    )
                    .child(styled_text_box(clean, fg_main, mono_px, mono_lh))
                    .child(
                        div()
                            .w(px(8.0))
                            .h(px(mono_px * 0.72))
                            .rounded(px(2.0))
                            .bg(fg_alt.opacity(0.85)),
                    )
                    .into_any_element(),
            )
        }

        FunkyStyle::Ribbon => {
            // Vibrant M3 Expressive gradient-filled pill banner with sparkling accents
            let rib_px = (font_px * 0.80).clamp(24.0, 48.0);
            let rib_lh = rib_px * if script == ScriptKind::Arabic { 1.30 } else { 1.14 };
            let (grad_a, grad_b, rib_fg) = if is_outgoing {
                (
                    color(ColorRole::PRIMARY_CONTAINER),
                    color(ColorRole::TERTIARY_CONTAINER),
                    color(ColorRole::ON_PRIMARY_CONTAINER),
                )
            } else {
                (
                    color(ColorRole::TERTIARY_CONTAINER),
                    color(ColorRole::SECONDARY_CONTAINER),
                    color(ColorRole::ON_TERTIARY_CONTAINER),
                )
            };
            outer(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.0))
                    .px(px(20.0))
                    .py(px(10.0))
                    .rounded_full()
                    .bg(linear_gradient(
                        120.0,
                        linear_color_stop(grad_a, 0.0),
                        linear_color_stop(grad_b, 1.0),
                    ))
                    .border_1()
                    .border_color(fg_main.opacity(0.42))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .text_color(fg_main)
                            .child("✦"),
                    )
                    .child(styled_text_box(clean, rib_fg, rib_px, rib_lh))
                    .child(
                        div()
                            .text_size(px(15.0))
                            .text_color(fg_alt)
                            .child("✦"),
                    )
                    .into_any_element(),
            )
        }

        FunkyStyle::Slant => {
            // Kinetic forward-leaning bold poster callout
            outer(
                div()
                    .flex()
                    .flex_col()
                    .pl(px(6.0))
                    .pr(px(16.0))
                    .py(px(2.0))
                    .child(styled_text_box(clean, fg_main, font_px, line_px))
                    .when(!use_italic, |d| {
                        // Subtle kinetic underline accent for upright scripts (Hebrew, Arabic, CJK, Indic)
                        d.child(
                            div()
                                .mt(px(2.0))
                                .h(px(3.5))
                                .w(relative(0.65))
                                .when(is_rtl, |x| x.self_end())
                                .rounded_full()
                                .bg(fg_alt.opacity(0.8)),
                        )
                    })
                    .into_any_element(),
            )
        }
    }
}
