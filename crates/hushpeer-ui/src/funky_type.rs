//! GPU-rasterized M3 Expressive display typography (`FunkyWordArt`) using the embedded
//! static Ultra-Black Italic display font (`BarlowCondensed-BlackItalic.ttf`),
//! guaranteeing razor-sharp poster letterforms with zero Even-Odd fill holes and
//! zero italic overhang clipping.

use crate::funky_font_family;
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::theme::color;
use hushpeer_core::MsgKind;

/// Renders a funky oversized expressive display callout (`NICE`, `BOOM`, `LET'S GO!`, etc.).
pub fn render_funky_word(
    id: impl Into<ElementId>,
    text: &str,
    kind: MsgKind,
    is_outgoing: bool,
    primary_tint: Option<Rgba>,
) -> AnyElement {
    let clean: SharedString = text.trim().to_ascii_uppercase().into();
    let char_count = clean.chars().count().max(1);
    let font_px: f32 = if char_count <= 7 {
        64.0
    } else if char_count <= 13 {
        50.0
    } else {
        38.0
    };
    let line_px = font_px + 2.0;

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
    let mid_shadow = if is_outgoing {
        color(ColorRole::PRIMARY_CONTAINER)
    } else {
        color(ColorRole::TERTIARY_CONTAINER)
    };
    let deep_shadow = color(ColorRole::SURFACE_CONTAINER_HIGHEST);
    let font = funky_font_family();

    match kind {
        MsgKind::FunkyExtrude => div()
            .id(id)
            .flex()
            .w_full()
            .when(is_outgoing, |d| d.justify_end())
            .child(
                div()
                    .relative()
                    .pl(px(6.0))
                    .pr(px(18.0))
                    .pt(px(2.0))
                    .pb(px(8.0))
                    // Deep solid tonal block shadow
                    .child(
                        div()
                            .absolute()
                            .left(px(12.0))
                            .top(px(8.0))
                            .pr(px(12.0))
                            .font_family(font.clone())
                            .font_weight(FontWeight::BLACK)
                            .italic()
                            .text_size(px(font_px))
                            .line_height(px(line_px))
                            .text_color(deep_shadow)
                            .child(clean.clone()),
                    )
                    // Mid container shadow step
                    .child(
                        div()
                            .absolute()
                            .left(px(9.0))
                            .top(px(5.0))
                            .pr(px(12.0))
                            .font_family(font.clone())
                            .font_weight(FontWeight::BLACK)
                            .italic()
                            .text_size(px(font_px))
                            .line_height(px(line_px))
                            .text_color(mid_shadow)
                            .child(clean.clone()),
                    )
                    // Crisp front face (in flow to define bounds)
                    .child(
                        div()
                            .relative()
                            .pr(px(12.0))
                            .font_family(font)
                            .font_weight(FontWeight::BLACK)
                            .italic()
                            .text_size(px(font_px))
                            .line_height(px(line_px))
                            .text_color(fg_main)
                            .child(clean),
                    ),
            )
            .into_any_element(),

        MsgKind::FunkyWave => {
            let wave_px = (font_px * 0.88).clamp(34.0, 56.0);
            let chars: Vec<char> = clean.chars().collect();
            div()
                .id(id)
                .flex()
                .w_full()
                .when(is_outgoing, |d| d.justify_end())
                .child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .pl(px(6.0))
                        .pr(px(16.0))
                        .py(px(8.0))
                        .children(chars.into_iter().enumerate().map(|(idx, ch)| {
                            if ch == ' ' {
                                return div().w(px(14.0)).into_any_element();
                            }
                            let offset = ((idx as f32) * 1.15).sin() * 6.0;
                            let col = if idx % 2 == 0 { fg_main } else { fg_alt };
                            let s: SharedString = ch.to_string().into();
                            let d = div()
                                .font_family(font.clone())
                                .font_weight(FontWeight::BLACK)
                                .italic()
                                .text_size(px(wave_px))
                                .line_height(px(wave_px + 2.0))
                                .text_color(col)
                                .pr(px(2.0));
                            if offset >= 0.0 {
                                d.mt(px(offset)).mb(px(0.0)).child(s).into_any_element()
                            } else {
                                d.mt(px(0.0)).mb(px(-offset)).child(s).into_any_element()
                            }
                        })),
                )
                .into_any_element()
        }

        _ => div()
            .id(id)
            .flex()
            .w_full()
            .when(is_outgoing, |d| d.justify_end())
            .child(
                div()
                    .pl(px(6.0))
                    .pr(px(16.0))
                    .py(px(2.0))
                    .font_family(font)
                    .font_weight(FontWeight::BLACK)
                    .italic()
                    .text_size(px(font_px))
                    .line_height(px(line_px))
                    .text_color(fg_main)
                    .child(clean),
            )
            .into_any_element(),
    }
}
