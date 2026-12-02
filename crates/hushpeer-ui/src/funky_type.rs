//! Styled ("funky") display messages: 12 styles that look the same in every script.
//!
//! Each style is a set of effect layers painted by [`crate::fx_text`] (extrusion, rim, glow, RGB
//! split, rainbow, ...) plus, for some styles, a container drawn here (Neon tube, Mono stamp,
//! Ribbon pill, Editorial rules, Brush swash). Neither depends on the script: only the typeface
//! does (see [`crate::fx_font`]), with its size and line height normalised so that every script
//! reads at the same visual size. Text stays in logical order; mixed-language messages work
//! because the platform text system shapes and orders each run.

use crate::fx_text::{EmojiFonts, FxPalette, FxSpec, fx_text};
use crate::{bidi, color_emoji_font_family, flag_font_family, fx_font};
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::theme::{blend, color};
use hushpeer_core::{FunkyStyle, MsgKind, ScriptKind, detect_dominant_script, script_of, scripts_in};

/// Base display size from the number of visible characters: short shoutouts are big.
fn base_size(visible_chars: usize) -> f32 {
    match visible_chars {
        0..=7 => 58.0,
        8..=13 => 46.0,
        14..=22 => 36.0,
        _ => 30.0,
    }
}

/// Poster styles shout in capitals, in the scripts that have them. Other scripts, and any
/// lowercase-only letters inside a mixed message, are left as typed. Greek capitals drop the
/// tonos, as Greek all-caps setting does (the diaeresis stays).
fn shout(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c == '\u{0301}' && out.chars().last().is_some_and(|p| script_of(p) == Some(ScriptKind::Greek)) {
            continue;
        }
        if script_of(c).is_some_and(ScriptKind::supports_uppercase) {
            out.extend(c.to_uppercase().map(greek_capital_without_tonos));
        } else {
            out.push(c);
        }
    }
    out
}

/// The Greek capital without its tonos (Ά → Α, ΐ → Ϊ).
fn greek_capital_without_tonos(c: char) -> char {
    match c {
        'Ά' => 'Α',
        'Έ' => 'Ε',
        'Ή' => 'Η',
        'Ί' => 'Ι',
        'Ό' => 'Ο',
        'Ύ' => 'Υ',
        'Ώ' => 'Ω',
        'ΐ' => 'Ϊ',
        'ΰ' => 'Ϋ',
        _ => c,
    }
}

fn luminance(c: Rgba) -> f32 {
    0.2126 * c.r + 0.7152 * c.g + 0.0722 * c.b
}

/// Renders a styled message. `raw_payload` is the stored payload of a funky `MsgKind`.
/// `max_width` caps it like a chat bubble: longer text wraps (long words between letters).
pub fn render_funky_word(
    id: impl Into<ElementId>,
    raw_payload: &str,
    kind: MsgKind,
    is_outgoing: bool,
    primary_tint: Option<Rgba>,
    max_width: Option<f32>,
) -> AnyElement {
    let (style, body) = FunkyStyle::decode(kind, raw_payload).unwrap_or((FunkyStyle::Slant, raw_payload));
    let trimmed = body.trim();
    let script = detect_dominant_script(trimmed);
    let scripts = scripts_in(trimmed);
    let rtl = bidi::is_rtl_paragraph(trimmed);

    let text: SharedString = if matches!(
        style,
        FunkyStyle::Slant
            | FunkyStyle::Extrude
            | FunkyStyle::Wave
            | FunkyStyle::Retro
            | FunkyStyle::Glitch
    ) {
        shout(trimmed).into()
    } else {
        trimmed.to_string().into()
    };

    let visible = text
        .chars()
        .filter(|&c| !crate::fx_text::is_cluster_extender(c))
        .count()
        .max(1);
    let typo = fx_font(style, script);
    let base = base_size(visible);
    let font_px = (base * typo.size_scale).clamp(22.0, 80.0);
    // Mixed-language text: room for the tallest script present.
    let line_height = scripts
        .iter()
        .map(|s| s.line_height_factor())
        .fold(typo.line_height, f32::max);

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
    let container = if is_outgoing {
        color(ColorRole::PRIMARY_CONTAINER)
    } else {
        color(ColorRole::TERTIARY_CONTAINER)
    };
    let dark = luminance(color(ColorRole::SURFACE)) < 0.45;
    let palette = FxPalette {
        face: fg_main.into(),
        alt: fg_alt.into(),
        third: color(ColorRole::SECONDARY).into(),
        extrude_near: blend(container, fg_main, 0.18).into(),
        extrude_far: blend(container, color(ColorRole::ON_SURFACE), if dark { 0.30 } else { 0.16 }).into(),
        rim: rgb(0xf8f6ff).into(),
        shadow: black(),
        glow: fg_main.into(),
        dark,
    };

    let chrome_w = match style {
        FunkyStyle::Neon => 24.0,
        FunkyStyle::Brush => 20.0,
        FunkyStyle::Editorial => 28.0,
        FunkyStyle::Mono => 28.0 + 6.0 + (font_px * 0.42).round(),
        FunkyStyle::Ribbon => 36.0 + 16.0 + 32.0,
        _ => 8.0,
    };
    let text_max_width = max_width.map(|w| px((w - chrome_w).max(60.0)));

    let spec = |face: Rgba, center: bool| FxSpec {
        text: text.clone(),
        font: Font {
            family: typo.family.clone(),
            features: FontFeatures::default(),
            fallbacks: None,
            weight: typo.weight,
            style: if typo.italic {
                FontStyle::Italic
            } else {
                FontStyle::Normal
            },
        },
        font_size: px(font_px),
        line_height,
        style,
        palette: FxPalette {
            face: face.into(),
            ..palette
        },
        rtl,
        joined: scripts.iter().any(|s| s.is_cursive_or_complex()),
        // Emoji at the message's base size, whatever the scale of the style's typeface.
        emoji_scale: (base / font_px).min(1.0),
        break_chars: scripts.iter().any(|s| s.breaks_between_characters()),
        center,
        max_width: text_max_width,
        emoji: EmojiFonts {
            flag: flag_font_family(),
            color: color_emoji_font_family(),
        },
    };

    let outer = |inner: AnyElement| {
        div()
            .id(id)
            .flex()
            .w_full()
            .when(is_outgoing, |d| d.justify_end())
            .child(
                div()
                    .flex()
                    .min_w_0()
                    .when(is_outgoing, |d| d.justify_end())
                    .when_some(max_width, |d, w| d.max_w(px(w)))
                    .child(inner),
            )
            .into_any_element()
    };

    match style {
        FunkyStyle::Neon => {
            // A neon sign needs darkness: the tube backdrop is dark in both themes, so the style
            // looks the same everywhere and the glow reads.
            let tube = blend(rgb(0x17131d), fg_main, 0.10);
            let mut neon = spec(fg_main, false);
            neon.palette.dark = true;
            neon.palette.glow = blend(fg_main, rgb(0xffffff), 0.15).into();
            outer(
                div()
                    .flex()
                    .flex_col()
                    .px(px(12.0))
                    .py(px(6.0))
                    .rounded(px(20.0))
                    .bg(tube.opacity(0.94))
                    .child(fx_text(neon))
                    .child(
                        div()
                            .mx(px(8.0))
                            .h(px(2.0))
                            .rounded_full()
                            .bg(linear_gradient(
                                if rtl { 270.0 } else { 90.0 },
                                linear_color_stop(fg_main.opacity(0.0), 0.0),
                                linear_color_stop(fg_main.opacity(0.75), 0.5),
                            )),
                    )
                    .into_any_element(),
            )
        }

        FunkyStyle::Brush => {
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
                    let steps = 48usize;
                    let edge = |u: f32, side: f32| {
                        let lx = 6.0 + u * (w - 12.0);
                        // sin() of PI is slightly negative; clamp so powf stays finite.
                        let arch = (u * std::f32::consts::PI).sin().max(0.0);
                        let thick = 0.75 + 3.6 * arch.powf(0.85);
                        let cy = h * 0.62 - arch * 4.2 + (u * 5.2).sin() * 0.85;
                        point(px(ox + lx), px(oy + cy + side * thick * 0.5))
                    };
                    let mut b = PathBuilder::fill();
                    b.move_to(edge(0.0, -1.0));
                    for i in 1..=steps {
                        b.line_to(edge(i as f32 / steps as f32, -1.0));
                    }
                    for i in (0..=steps).rev() {
                        b.line_to(edge(i as f32 / steps as f32, 1.0));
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
                    .px(px(10.0))
                    .py(px(2.0))
                    .child(fx_text(spec(fg_main, false)))
                    .child(swash)
                    .into_any_element(),
            )
        }

        FunkyStyle::Editorial => {
            let rule_col = fg_main.opacity(0.45);
            let rule = || {
                div()
                    .flex()
                    .items_center()
                    .w_full()
                    .gap(px(8.0))
                    .child(div().flex_1().h(px(1.0)).bg(rule_col))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .text_color(fg_alt.opacity(0.85))
                            .child("✦"),
                    )
                    .child(div().flex_1().h(px(1.0)).bg(rule_col))
            };
            outer(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .px(px(14.0))
                    .py(px(6.0))
                    .gap(px(4.0))
                    .child(rule())
                    .child(fx_text(spec(color(ColorRole::ON_SURFACE), true)))
                    .child(rule())
                    .into_any_element(),
            )
        }

        FunkyStyle::Mono => {
            // Terminal stamp: framed pill and a block cursor at the end of the reading direction.
            let stamp_bg = blend(color(ColorRole::SURFACE_CONTAINER_HIGHEST), fg_main, 0.08);
            let cursor = div()
                .flex_none()
                .w(px((font_px * 0.42).round()))
                .h(px((font_px * 0.8).round()))
                .rounded(px(2.0))
                .bg(fg_alt.opacity(0.85));
            outer(
                div()
                    .flex()
                    .items_center()
                    .when(rtl, |d| d.flex_row_reverse())
                    .gap(px(6.0))
                    .px(px(14.0))
                    .py(px(8.0))
                    .rounded(px(14.0))
                    .bg(stamp_bg)
                    .border_1()
                    .border_color(fg_main.opacity(0.65))
                    .child(fx_text(spec(fg_main, false)))
                    .child(cursor)
                    .into_any_element(),
            )
        }

        FunkyStyle::Ribbon => {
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
            let sparkle = |c: Rgba| {
                div()
                    .flex_none()
                    .text_size(px(15.0))
                    .text_color(c)
                    .child("✦")
            };
            outer(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.0))
                    .px(px(18.0))
                    .py(px(8.0))
                    .rounded_full()
                    .bg(linear_gradient(
                        if rtl { 240.0 } else { 120.0 },
                        linear_color_stop(grad_a, 0.0),
                        linear_color_stop(grad_b, 1.0),
                    ))
                    .border_1()
                    .border_color(fg_main.opacity(0.42))
                    .child(sparkle(fg_main))
                    .child(fx_text(spec(rib_fg, false)))
                    .child(sparkle(fg_alt))
                    .into_any_element(),
            )
        }

        FunkyStyle::Slant
        | FunkyStyle::Extrude
        | FunkyStyle::Wave
        | FunkyStyle::Sticker
        | FunkyStyle::Retro
        | FunkyStyle::Glitch
        | FunkyStyle::Rainbow => {
            let face = if style == FunkyStyle::Glitch {
                color(ColorRole::ON_SURFACE)
            } else {
                fg_main
            };
            outer(div().px(px(4.0)).child(fx_text(spec(face, false))).into_any_element())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::shout;

    #[test]
    fn shout_uppercases_only_cased_scripts() {
        assert_eq!(shout("let's go 🎉"), "LET'S GO 🎉");
        assert_eq!(shout("ура"), "УРА");
        assert_eq!(shout("يلا go"), "يلا GO");
        assert_eq!(shout("მაგარია"), "მაგარია");
        assert_eq!(shout("straße"), "STRASSE");
        assert_eq!(shout("Πάμε! Καλημέρα"), "ΠΑΜΕ! ΚΑΛΗΜΕΡΑ");
        assert_eq!(shout("προϋπόθεση"), "ΠΡΟΫΠΟΘΕΣΗ");
    }
}
