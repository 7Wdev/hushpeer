//! Preview-only page: every styled-message style (rows) in several languages (columns), drawn by
//! the same code as chat messages, to check that each style looks alike in every script.
//! Opened with the desktop app's `--preview-menu=funky-matrix-<page>`.

use crate::funky_type::render_funky_word;
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::theme::color;
use hushpeer_core::FunkyStyle;

/// The same short shout ("Let's go!") in each language of a page, with its label.
pub const PAGES: &[&[(&str, &str)]] = &[
    &[
        ("English", "Let's go! 🎉"),
        ("Arabic", "يلا بينا! 🎉"),
        ("Hebrew", "יאללה בואו! 🎉"),
        ("Russian", "Погнали! 🎉"),
    ],
    &[
        ("Persian", "بزن بریم! 🎉"),
        ("Urdu", "چلو چلیں! 🎉"),
        ("Greek", "Πάμε! 🎉"),
        ("Hindi", "चलो चलें! 🎉"),
    ],
    &[
        ("Bengali", "চলো যাই! 🎉"),
        ("Tamil", "போகலாம்! 🎉"),
        ("Thai", "ไปกันเลย! 🎉"),
        ("Georgian", "წავედით! 🎉"),
    ],
    &[
        ("Chinese", "走吧! 🎉"),
        ("Japanese", "行こう! 🎉"),
        ("Korean", "가자! 🎉"),
        ("Amharic", "እንሂድ! 🎉"),
    ],
    &[
        ("Arabic + English", "يلا GO! 🎉"),
        ("Hebrew + English", "Hello שלום!"),
        ("Arabic marks", "مَبْرُوكٌ!"),
        ("Hebrew marks", "שָׁלוֹם!"),
    ],
];

/// Renders page `page` of the matrix (pages wrap around).
pub fn render_style_matrix(page: usize) -> AnyElement {
    let samples = PAGES[page % PAGES.len()];
    let cell_w = 300.0;
    let label = |text: SharedString| {
        div()
            .w(px(96.0))
            .flex_shrink_0()
            .text_size(px(12.0))
            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
            .child(text)
    };
    let mut rows = div().flex().flex_col().gap(px(2.0)).p(px(12.0)).child(
        div().flex().child(label("".into())).children(samples.iter().map(|(name, _)| {
            div()
                .w(px(cell_w))
                .text_size(px(12.0))
                .font_weight(FontWeight::BOLD)
                .text_color(color(ColorRole::ON_SURFACE))
                .child(*name)
        })),
    );
    for (row, style) in FunkyStyle::ALL.into_iter().enumerate() {
        let mut line = div()
            .flex()
            .items_center()
            .min_h(px(92.0))
            .child(label(format!("{style:?}").into()));
        for (col, (_, text)) in samples.iter().enumerate() {
            let (kind, payload) = style.encode(text);
            line = line.child(
                div()
                    .w(px(cell_w))
                    .flex_shrink_0()
                    .overflow_hidden()
                    .child(render_funky_word(
                        SharedString::from(format!("matrix-{row}-{col}")),
                        &payload,
                        kind,
                        false,
                        None,
                        Some(cell_w - 8.0),
                    )),
            );
        }
        rows = rows.child(line);
    }
    div()
        .size_full()
        .bg(color(ColorRole::SURFACE))
        .child(rows)
        .into_any_element()
}
