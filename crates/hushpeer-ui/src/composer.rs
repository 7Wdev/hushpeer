//! Floating M3 Expressive Message Toolbar Composer, Pro Emoji Studio & Live Voice Recorder:
//! - Authentic `Toolbar` (`ToolbarConfiguration::Floating`, `ToolbarColor::Vibrant`) + paired `Fab`
//! - Pro-grade searchable Emoji Studio (250+ emojis, 8 categories, recents, live preview footer,
//!   6-tone skin selector, custom vertical scrollbar, and gliding M3E category dock indicator)
//! - Bi-directional open & close Material 3 Expressive (`DefaultSpatial` / `FastSpatial` / `FastEffects`)
//!   spring animations across Emoji Studio, `+` Attach & FX Hub, Reply Banner, and Voice Recording mode.

use crate::app::{HushpeerApp, VoiceRecordingState};
use crate::emoji_data::{
    EMOJI_CATEGORIES, SKIN_TONES, apply_skin_tone, lookup_emoji_name, search_emojis,
};
use crate::funky_font_family;
use gpui::{prelude::*, *};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::component::{Sizable as _, Size, input::Input};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::motion::{self, MotionToken};
use gpui_kit_material::prelude::*;
use gpui_kit_material::theme::color;
use gpui_kit_material::tokens::elevation;
use hushpeer_core::{AttachmentData, ComposerFxMode, summarize_message_preview};
use std::time::Duration;

const FUNKY_SHOUTOUTS: [&str; 4] = ["NICE", "LET'S GO!", "BOOM!", "FIRE!"];

pub fn render_floating_composer(
    app: &HushpeerApp,
    pane_w: f32,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let conv = app.store.conv(app.active_conv);
    let active_reply = app.reply_to.and_then(|rid| {
        conv.and_then(|c| c.find_msg_index(rid).map(|idx| (c, idx)))
            .map(|(c, idx)| {
                let m = &c.messages[idx];
                let sender_name = app
                    .store
                    .user(m.sender_id())
                    .map_or("Someone", |u| u.name.as_str())
                    .to_string();
                let raw = app.store.arena.get(m.text_span());
                let snippet = summarize_message_preview(m.kind(), raw);
                (sender_name, snippet)
            })
    });

    let reply_t = motion::token_value(
        "reply-banner-t",
        if active_reply.is_some() { 1.0 } else { 0.0 },
        MotionToken::FastSpatial,
        window,
        cx,
    );
    let reply_alpha = motion::token_value(
        "reply-banner-a",
        if active_reply.is_some() { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);
    let reply_display = active_reply.or_else(|| {
        if reply_t > 0.02 {
            app.last_reply_preview.clone()
        } else {
            None
        }
    });

    // Bi-directional spring channels for Emoji Studio & Attach Hub popovers
    let emoji_t = motion::token_value(
        "emoji-studio-t",
        if app.emoji_picker_open { 1.0 } else { 0.0 },
        MotionToken::DefaultSpatial,
        window,
        cx,
    );
    let emoji_alpha = motion::token_value(
        "emoji-studio-a",
        if app.emoji_picker_open { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);

    let fx_t = motion::token_value(
        "attach-hub-t",
        if app.fx_tray_open { 1.0 } else { 0.0 },
        MotionToken::DefaultSpatial,
        window,
        cx,
    );
    let fx_alpha = motion::token_value(
        "attach-hub-a",
        if app.fx_tray_open { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);

    let has_text = !app.composer_state.read(cx).value().trim().is_empty();
    let can_send = has_text || !app.staged_attachments.is_empty();
    let spatial = motion::curve(MotionToken::FastSpatial);
    let stack_max_w = (pane_w - 32.0).clamp(260.0, 680.0);

    let toolbar_row: AnyElement = if let Some(rec) = &app.voice_recording {
        render_voice_recording_toolbar(rec, pane_w, cx)
    } else {
        render_normal_floating_toolbar(app, pane_w, can_send, cx)
    };

    let show_emoji = emoji_t > 0.015;
    let show_fx = fx_t > 0.015;
    let show_reply = reply_t > 0.015 && reply_display.is_some();

    div()
        .absolute()
        .left_0()
        .right_0()
        .bottom(px(14.0))
        .px(px(16.0))
        .flex()
        .flex_col()
        .items_center()
        .gap(px(8.0))
        // Floating Popover Stack above the Toolbar
        .when(
            show_reply || !app.staged_attachments.is_empty() || show_emoji || show_fx,
            |outer| {
                outer.child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .max_w(px(stack_max_w))
                        .gap(px(8.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        // Pro Emoji Studio Popover (right-aligned above the trailing Emoji icon!)
                        .when(show_emoji, |d| {
                            let lift = ((1.0 - emoji_t) * 20.0).clamp(-10.0, 24.0);
                            d.child(
                                div()
                                    .flex()
                                    .w_full()
                                    .justify_end()
                                    .opacity(emoji_alpha)
                                    .mb(px(-lift))
                                    .child(render_emoji_studio(app, pane_w, window, cx)),
                            )
                        })
                        // Enhanced '+' Attach & Expressive Studio Hub
                        .when(show_fx, |d| {
                            let lift = ((1.0 - fx_t) * 20.0).clamp(-10.0, 24.0);
                            d.child(
                                div()
                                    .flex()
                                    .w_full()
                                    .justify_start()
                                    .opacity(fx_alpha)
                                    .mb(px(-lift))
                                    .child(render_attach_hub(app, pane_w, cx)),
                            )
                        })
                        // Bi-Directional Spring Reply Quote Banner
                        .when(show_reply, |d| {
                            if let Some((sender, snippet)) = reply_display {
                                let lift = ((1.0 - reply_t) * 14.0).clamp(-6.0, 18.0);
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .w_full()
                                        .px(px(14.0))
                                        .py(px(9.0))
                                        .mb(px(-lift))
                                        .opacity(reply_alpha)
                                        .rounded(px(18.0))
                                        .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                                        .border_1()
                                        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.5))
                                        .border_l_4()
                                        .border_color(color(ColorRole::PRIMARY))
                                        .shadow(elevation::level(3))
                                        .child(
                                            div()
                                                .flex()
                                                .flex_col()
                                                .flex_1()
                                                .min_w_0()
                                                .child(
                                                    div()
                                                        .text_size(px(11.5))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(color(ColorRole::PRIMARY))
                                                        .child(format!("Replying to {sender}")),
                                                )
                                                .child(
                                                    div()
                                                        .overflow_hidden()
                                                        .whitespace_nowrap()
                                                        .text_ellipsis()
                                                        .text_size(px(12.5))
                                                        .text_color(color(
                                                            ColorRole::ON_SURFACE_VARIANT,
                                                        ))
                                                        .child(snippet),
                                                ),
                                        )
                                        .child(
                                            IconButton::new(
                                                "cancel-reply",
                                                Symbol::CLOSE,
                                                "Cancel reply",
                                            )
                                            .variant(IconButtonVariant::Standard)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.reply_to = None;
                                                cx.notify();
                                            })),
                                        ),
                                )
                            } else {
                                d
                            }
                        })
                        // Staged Attachments Strip (Removable Pills)
                        .when(!app.staged_attachments.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .items_center()
                                    .gap(px(6.0))
                                    .px(px(4.0))
                                    .children(app.staged_attachments.iter().enumerate().map(
                                        |(i, att)| {
                                            div()
                                                .id(("staged-att", i))
                                                .flex()
                                                .items_center()
                                                .gap(px(8.0))
                                                .px(px(12.0))
                                                .py(px(6.0))
                                                .rounded(px(14.0))
                                                .bg(color(ColorRole::SECONDARY_CONTAINER))
                                                .border_1()
                                                .border_color(
                                                    color(ColorRole::PRIMARY).opacity(0.35),
                                                )
                                                .shadow(elevation::level(2))
                                                .child(
                                                    div()
                                                        .text_size(px(12.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(color(
                                                            ColorRole::ON_SECONDARY_CONTAINER,
                                                        ))
                                                        .child(att.short_label()),
                                                )
                                                .child(
                                                    div()
                                                        .id(("rm-att", i))
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .size(px(18.0))
                                                        .rounded_full()
                                                        .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                                                        .cursor_pointer()
                                                        .hover(|s| {
                                                            s.bg(color(ColorRole::ERROR_CONTAINER))
                                                        })
                                                        .child(
                                                            gpui_kit_material::icons::Icon::from(
                                                                Symbol::CLOSE,
                                                            )
                                                            .size(px(12.0))
                                                            .color(color(ColorRole::ON_SURFACE)),
                                                        )
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.remove_staged_attachment(
                                                                    i, cx,
                                                                );
                                                            },
                                                        )),
                                                )
                                        },
                                    ))
                                    .with_animation(
                                        "staged-strip-in",
                                        Animation::new(spatial.duration())
                                            .with_easing(spatial.ease()),
                                        |el, p| el.opacity(p.clamp(0.0, 1.0)),
                                    ),
                            )
                        }),
                )
            },
        )
        // Centered Floating Material 3 Expressive Toolbar + Paired FAB
        .child(
            div()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .child(toolbar_row),
        )
        .into_any_element()
}

/// Studio-Grade Material 3 Expressive Emoji Picker Popover:
/// - Search bar filtering 250+ emojis by name & keywords
/// - Frequently Used strip + 8 curated categories in a crisp scrollable 8-column grid
/// - Live hovered emoji preview footer + 6-dot Skin Tone selector
/// - Bottom Material Symbol category dock with M3E spring-gliding active pill indicator
fn render_emoji_studio(
    app: &HushpeerApp,
    pane_w: f32,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let picker_w = (pane_w - 32.0).clamp(300.0, 396.0);
    let cat_idx = app.emoji_cat_idx.min(EMOJI_CATEGORIES.len() - 1);
    let cat = &EMOJI_CATEGORIES[cat_idx];
    let query = app.emoji_search_state.read(cx).value().to_string();
    let searching = !query.trim().is_empty();
    let search_results = if searching {
        search_emojis(&query)
    } else {
        Vec::new()
    };
    let tone = app.emoji_skin_tone;

    // Smooth gliding category dock indicator
    let smooth_cat = motion::token_value(
        "emoji-dock-pos",
        cat_idx as f32,
        MotionToken::FastSpatial,
        window,
        cx,
    );
    let cat_count = EMOJI_CATEGORIES.len() as f32;

    let (preview_glyph, preview_name): (SharedString, SharedString) =
        if let Some((g, n)) = &app.hovered_emoji {
            (g.clone(), n.clone())
        } else {
            let def = &cat.emojis[0];
            (
                apply_skin_tone(def.glyph, def.supports_tone, tone).into(),
                def.name.into(),
            )
        };

    let thumb_idle = color(ColorRole::ON_SURFACE_VARIANT).opacity(0.32);
    let thumb_hover = color(ColorRole::PRIMARY).opacity(0.8);

    let scroll_body = div()
        .id("emoji-studio-scroll")
        .flex()
        .flex_col()
        .size_full()
        .overflow_y_scroll()
        .track_scroll(&app.emoji_scroll)
        .pl(px(10.0))
        .pr(px(14.0))
        .py(px(8.0))
        .gap(px(8.0))
        .when(searching, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(4.0))
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(color(ColorRole::PRIMARY))
                            .child("SEARCH RESULTS"),
                    )
                    .child(
                        div()
                            .px(px(7.0))
                            .py(px(1.5))
                            .rounded_full()
                            .bg(color(ColorRole::SECONDARY_CONTAINER))
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(color(ColorRole::ON_SECONDARY_CONTAINER))
                            .child(format!("{}", search_results.len())),
                    ),
            )
            .when(search_results.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .py(px(46.0))
                        .gap(px(8.0))
                        .child(
                            gpui_kit_material::icons::Icon::from(Symbol::MOOD)
                                .size(px(32.0))
                                .color(color(ColorRole::ON_SURFACE_VARIANT).opacity(0.55)),
                        )
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                .child("No matching emojis found"),
                        ),
                )
            })
            .when(!search_results.is_empty(), |d| {
                d.child(
                    div()
                        .grid()
                        .grid_cols(8)
                        .w_full()
                        .gap(px(2.0))
                        .children(search_results.iter().enumerate().map(|(i, entry)| {
                            let rendered = apply_skin_tone(entry.glyph, entry.supports_tone, tone);
                            emoji_cell(("em-sr", i), rendered, entry.name, cx)
                        })),
                )
            })
        })
        .when(!searching, |d| {
            d.when(cat_idx == 0 && !app.recent_emojis.is_empty(), |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .px(px(4.0))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                .child("RECENTLY USED"),
                        )
                        .child(
                            div()
                                .grid()
                                .grid_cols(8)
                                .w_full()
                                .gap(px(2.0))
                                .children(app.recent_emojis.iter().take(8).enumerate().map(
                                    |(i, glyph)| {
                                        let name = lookup_emoji_name(glyph.as_ref());
                                        emoji_cell(
                                            ("em-rec", i),
                                            glyph.to_string(),
                                            name,
                                            cx,
                                        )
                                    },
                                )),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(1.0))
                                .mt(px(4.0))
                                .bg(color(ColorRole::OUTLINE_VARIANT).opacity(0.32)),
                        ),
                )
            })
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(4.0))
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(color(ColorRole::PRIMARY))
                            .child(cat.label.to_uppercase()),
                    )
                    .child(
                        div()
                            .text_size(px(10.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                            .child(format!("{} emojis", cat.emojis.len())),
                    ),
            )
            .child(
                div()
                    .grid()
                    .grid_cols(8)
                    .w_full()
                    .gap(px(2.0))
                    .children(cat.emojis.iter().enumerate().map(|(ei, entry)| {
                        let rendered = apply_skin_tone(entry.glyph, entry.supports_tone, tone);
                        emoji_cell(("em-grid", cat_idx * 128 + ei), rendered, entry.name, cx)
                    })),
            )
        });

    let mut search_field = SearchField::new(&app.emoji_search_state)
        .id("emoji-studio-search")
        .density(SearchFieldDensity::Dense)
        .field_style(SearchFieldStyle::Surface)
        .leading(
            gpui_kit_material::icons::Icon::from(Symbol::SEARCH)
                .size(px(18.0))
                .color(color(ColorRole::ON_SURFACE_VARIANT)),
        );
    if searching {
        search_field = search_field.trailing(
            div()
                .id("clear-emoji-search")
                .flex()
                .items_center()
                .justify_center()
                .size(px(26.0))
                .rounded_full()
                .cursor_pointer()
                .hover(|s| s.bg(color(ColorRole::ON_SURFACE).opacity(0.08)))
                .child(
                    gpui_kit_material::icons::Icon::from(Symbol::CLOSE)
                        .size(px(15.0))
                        .color(color(ColorRole::ON_SURFACE_VARIANT)),
                )
                .on_click(cx.listener(|this, _, window, cx| {
                    this.emoji_search_state
                        .update(cx, |s, cx| s.set_value("", window, cx));
                    cx.notify();
                })),
        );
    }

    div()
        .flex()
        .flex_col()
        .w(px(picker_w))
        .rounded(px(28.0))
        .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
        .border_1()
        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.48))
        .shadow(elevation::level(4))
        // 1. Top Search & Close Strip (inherits outer rounded card bg so top corners never bleed)
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(12.0))
                .pt(px(12.0))
                .pb(px(6.0))
                .child(div().flex_1().min_w_0().child(search_field))
                .child(
                    IconButton::new("close-emoji-picker", Symbol::CLOSE, "Close emoji picker")
                        .variant(IconButtonVariant::Standard)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.emoji_picker_open = false;
                            cx.notify();
                        })),
                ),
        )
        // 2. Scrollable 8-Column Emoji Canvas with Sleek Material Scrollbar
        .child(
            div()
                .relative()
                .w_full()
                .h(px(276.0))
                .overflow_hidden()
                .child(scroll_body)
                .child(
                    div()
                        .absolute()
                        .inset_0()
                        .child(
                            Scrollbar::vertical(&app.emoji_scroll)
                                .id("emoji-studio-scrollbar")
                                .mode(ScrollbarMode::Always)
                                .viewport_from_layout()
                                .styles(move |styles| {
                                    styles
                                        .track(|s| s.width(px(9.0)).bg(gpui::transparent_black()))
                                        .thumb(move |s| {
                                            s.width(px(4.0))
                                                .inset(px(2.5))
                                                .radius(px(99.0))
                                                .min_length(px(32.0))
                                                .bg(thumb_idle)
                                        })
                                        .thumb_hover(move |s| {
                                            s.width(px(5.5))
                                                .inset(px(1.5))
                                                .radius(px(99.0))
                                                .bg(thumb_hover)
                                        })
                                        .thumb_active(move |s| {
                                            s.width(px(5.5))
                                                .inset(px(1.5))
                                                .radius(px(99.0))
                                                .bg(thumb_hover)
                                        })
                                }),
                        ),
                ),
        )
        // Hairline divider before preview footer
        .child(
            div()
                .w_full()
                .h(px(1.0))
                .bg(color(ColorRole::OUTLINE_VARIANT).opacity(0.28)),
        )
        // 3. Live Preview & Skin Tone Selector Footer
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .w_full()
                .px(px(14.0))
                .py(px(8.0))
                .bg(color(ColorRole::SURFACE_CONTAINER_LOW))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .flex_1()
                        .min_w_0()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(32.0))
                                .rounded(px(10.0))
                                .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                                .text_size(px(20.0))
                                .child(preview_glyph),
                        )
                        .child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color(ColorRole::ON_SURFACE))
                                .child(preview_name),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_shrink_0()
                        .gap(px(5.0))
                        .children(SKIN_TONES.iter().enumerate().map(|(ti, opt)| {
                            let active = tone == ti;
                            div()
                                .id(("skin-tone", ti))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(18.0))
                                .rounded_full()
                                .cursor_pointer()
                                .when(active, |d| {
                                    d.border_2().border_color(color(ColorRole::PRIMARY))
                                })
                                .child(
                                    div()
                                        .size(px(if active { 11.0 } else { 13.0 }))
                                        .rounded_full()
                                        .bg(rgb(opt.swatch_hex)),
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.emoji_skin_tone = ti;
                                    cx.notify();
                                }))
                        })),
                ),
        )
        // Hairline divider before bottom dock
        .child(
            div()
                .w_full()
                .h(px(1.0))
                .bg(color(ColorRole::OUTLINE_VARIANT).opacity(0.28)),
        )
        // 4. Bottom Material 3 Category Icon Dock (concentric rounded_b matches outer 28px - 1px border)
        .child(
            div()
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .rounded_b(px(27.0))
                .bg(color(ColorRole::SURFACE_CONTAINER))
                .child(
                    div()
                        .relative()
                        .flex()
                        .items_center()
                        .w_full()
                        .h(px(36.0))
                        // Gliding active category pill
                        .when(!searching, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .top(px(1.0))
                                    .bottom(px(1.0))
                                    .w(relative(1.0 / cat_count))
                                    .left(relative((smooth_cat / cat_count).clamp(0.0, 1.0 - 1.0 / cat_count)))
                                    .px(px(2.0))
                                    .child(
                                        div()
                                            .size_full()
                                            .rounded_full()
                                            .bg(color(ColorRole::PRIMARY_CONTAINER)),
                                    ),
                            )
                        })
                        .children(EMOJI_CATEGORIES.iter().enumerate().map(|(i, c)| {
                            let active = !searching && i == cat_idx;
                            div()
                                .id(("em-dock", i))
                                .relative()
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_1()
                                .h_full()
                                .rounded_full()
                                .cursor_pointer()
                                .hover(|s| {
                                    if !active {
                                        s.bg(color(ColorRole::ON_SURFACE).opacity(0.06))
                                    } else {
                                        s
                                    }
                                })
                                .child(
                                    gpui_kit_material::icons::Icon::from(c.symbol)
                                        .size(px(19.0))
                                        .color(if active {
                                            color(ColorRole::ON_PRIMARY_CONTAINER)
                                        } else {
                                            color(ColorRole::ON_SURFACE_VARIANT)
                                        }),
                                )
                                .on_click(cx.listener(move |this, _, window, cx| {
                                    this.emoji_cat_idx = i;
                                    this.emoji_scroll.set_offset(point(px(0.0), px(0.0)));
                                    if !this.emoji_search_state.read(cx).value().is_empty() {
                                        this.emoji_search_state
                                            .update(cx, |s, cx| s.set_value("", window, cx));
                                    }
                                    cx.notify();
                                }))
                        })),
                ),
        )
        .into_any_element()
}

fn emoji_cell(
    id: impl Into<ElementId>,
    glyph: String,
    name: &'static str,
    cx: &mut Context<HushpeerApp>,
) -> Stateful<Div> {
    let glyph_click = glyph.clone();
    let glyph_hover: SharedString = glyph.clone().into();
    let name_hover: SharedString = name.into();

    div()
        .id(id)
        .flex()
        .items_center()
        .justify_center()
        .w_full()
        .h(px(38.0))
        .rounded(px(11.0))
        .cursor_pointer()
        .hover(|s| s.bg(color(ColorRole::PRIMARY_CONTAINER)))
        .active(|s| s.bg(color(ColorRole::SECONDARY_CONTAINER)))
        .text_size(px(21.5))
        .child(glyph)
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            if *hovered {
                this.hovered_emoji = Some((glyph_hover.clone(), name_hover.clone()));
                cx.notify();
            }
        }))
        .on_click(cx.listener(move |this, _, window, cx| {
            this.insert_emoji(glyph_click.clone(), window, cx);
        }))
}

/// Enhanced '+' Attach & Expressive Studio Popover
fn render_attach_hub(
    app: &HushpeerApp,
    pane_w: f32,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let disp_font = funky_font_family();
    let hub_w = (pane_w - 32.0).clamp(290.0, 580.0);

    div()
        .flex()
        .flex_col()
        .w(px(hub_w))
        .p(px(16.0))
        .gap(px(12.0))
        .rounded(px(28.0))
        .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
        .border_1()
        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.48))
        .shadow(elevation::level(4))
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
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(28.0))
                                .rounded(px(9.0))
                                .bg(color(ColorRole::PRIMARY_CONTAINER))
                                .child(
                                    gpui_kit_material::icons::Icon::from(Symbol::AUTO_AWESOME)
                                        .size(px(16.0))
                                        .color(color(ColorRole::ON_PRIMARY_CONTAINER)),
                                ),
                        )
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(color(ColorRole::ON_SURFACE))
                                .child("Attach & Expressive Studio"),
                        ),
                )
                .child(
                    IconButton::new("close-fx-tray", Symbol::CLOSE, "Close menu")
                        .variant(IconButtonVariant::Standard)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.fx_tray_open = false;
                            cx.notify();
                        })),
                ),
        )
        // 3x2 Centered Expressive Attachment Grid (Zero Truncation on Any Width)
        .child(
            div()
                .grid()
                .grid_cols(3)
                .w_full()
                .gap(px(8.0))
                .child(
                    attach_tile(
                        "att-img",
                        Symbol::IMAGE,
                        "Photo",
                        "Pick image",
                        ColorRole::PRIMARY_CONTAINER,
                        ColorRole::ON_PRIMARY_CONTAINER,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.pick_attachment_files(true, window, cx);
                    })),
                )
                .child(
                    attach_tile(
                        "att-doc",
                        Symbol::DESCRIPTION,
                        "Document",
                        "PDF · ZIP",
                        ColorRole::SECONDARY_CONTAINER,
                        ColorRole::ON_SECONDARY_CONTAINER,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.pick_attachment_files(false, window, cx);
                    })),
                )
                .child(
                    attach_tile(
                        "att-sample-photo",
                        Symbol::PHOTO_CAMERA,
                        "Stage Shot",
                        "Demo photo",
                        ColorRole::TERTIARY_CONTAINER,
                        ColorRole::ON_TERTIARY_CONTAINER,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.stage_attachment(
                            AttachmentData::Image {
                                path: String::new(),
                                name: "Stage_Lights_Encore.jpg".into(),
                                size_label: "1.8 MB".into(),
                            },
                            window,
                            cx,
                        );
                    })),
                )
                .child(
                    attach_tile(
                        "att-voice",
                        Symbol::MIC,
                        "Voice Note",
                        "Live mic",
                        ColorRole::PRIMARY_CONTAINER,
                        ColorRole::ON_PRIMARY_CONTAINER,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.start_voice_recording(cx);
                    })),
                )
                .child(
                    attach_tile(
                        "att-loc",
                        Symbol::LOCATION_ON,
                        "Location",
                        "Map pin",
                        ColorRole::SECONDARY_CONTAINER,
                        ColorRole::ON_SECONDARY_CONTAINER,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.stage_attachment(
                            AttachmentData::Location {
                                title: "Echoes Indie Hall".into(),
                                subtitle: "245 Mercer St · 2 min away".into(),
                            },
                            window,
                            cx,
                        );
                    })),
                )
                .child(
                    attach_tile(
                        "att-code",
                        Symbol::CODE,
                        "Code Block",
                        "Monospace",
                        ColorRole::SURFACE_CONTAINER_HIGHEST,
                        ColorRole::ON_SURFACE,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.composer_fx = ComposerFxMode::CodeSnippet;
                        this.fx_tray_open = false;
                        this.composer_state
                            .update(cx, |s, cx| s.focus(window, cx));
                        cx.notify();
                    })),
                ),
        )
        // Dedicated Expressive Typography & Shoutouts Card
        .child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .p(px(12.0))
                .gap(px(10.0))
                .rounded(px(18.0))
                .bg(color(ColorRole::SURFACE_CONTAINER))
                .border_1()
                .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.32))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(10.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                .child("TEXT STYLE"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .children(ComposerFxMode::ALL.into_iter().map(|mode| {
                                    let active = app.composer_fx == mode;
                                    div()
                                        .id(("fx-mode", mode as u32))
                                        .px(px(11.0))
                                        .py(px(4.5))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .bg(if active {
                                            color(ColorRole::PRIMARY)
                                        } else {
                                            color(ColorRole::SURFACE_CONTAINER_HIGH)
                                        })
                                        .border_1()
                                        .border_color(if active {
                                            color(ColorRole::PRIMARY)
                                        } else {
                                            color(ColorRole::OUTLINE_VARIANT).opacity(0.45)
                                        })
                                        .hover(|s| {
                                            if !active {
                                                s.bg(color(ColorRole::SECONDARY_CONTAINER))
                                            } else {
                                                s
                                            }
                                        })
                                        .text_size(px(11.5))
                                        .font_weight(if active {
                                            FontWeight::BOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(if active {
                                            color(ColorRole::ON_PRIMARY)
                                        } else {
                                            color(ColorRole::ON_SURFACE)
                                        })
                                        .child(mode.short_label())
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.composer_fx = mode;
                                            cx.notify();
                                        }))
                                })),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .h(px(1.0))
                        .bg(color(ColorRole::OUTLINE_VARIANT).opacity(0.24)),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.0))
                        .child(
                            div()
                                .text_size(px(10.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                .child("QUICK SHOUTOUTS"),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .children(FUNKY_SHOUTOUTS.into_iter().enumerate().map(|(i, word)| {
                                    div()
                                        .id(("shout", i))
                                        .px(px(12.0))
                                        .py(px(4.0))
                                        .rounded_full()
                                        .cursor_pointer()
                                        .bg(color(ColorRole::TERTIARY_CONTAINER))
                                        .hover(|s| s.bg(color(ColorRole::PRIMARY_CONTAINER)))
                                        .font_family(disp_font.clone())
                                        .font_weight(FontWeight::BLACK)
                                        .italic()
                                        .text_size(px(13.5))
                                        .text_color(color(ColorRole::ON_TERTIARY_CONTAINER))
                                        .child(word)
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.fx_tray_open = false;
                                            this.send_quick_funky(word, window, cx);
                                        }))
                                })),
                        ),
                ),
        )
        .into_any_element()
}

fn render_normal_floating_toolbar(
    app: &HushpeerApp,
    pane_w: f32,
    can_send: bool,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let wide_tools = pane_w >= 580.0;
    let mid_tools = pane_w >= 430.0;
    let chrome_w = if wide_tools {
        352.0
    } else if mid_tools {
        256.0
    } else {
        164.0
    };
    let input_pill_w = (pane_w - 32.0 - chrome_w).clamp(118.0, 430.0);

    let plus_btn = ToolbarButton::icon(
        "tb-plus",
        NavIcon::symbol(if app.fx_tray_open {
            Symbol::CLOSE
        } else {
            Symbol::ADD
        }),
        "Attachments & Effects",
    )
    .color(ToolbarColor::Vibrant)
    .toggle(true)
    .selected(app.fx_tray_open)
    .on_click(cx.listener(|this, _, _, cx| {
        this.fx_tray_open = !this.fx_tray_open;
        if this.fx_tray_open {
            this.emoji_picker_open = false;
            this.context_menu = None;
            this.menu_open_seq = this.menu_open_seq.wrapping_add(1);
        }
        cx.notify();
    }));

    let camera_btn = ToolbarButton::icon(
        "tb-camera",
        NavIcon::symbol(Symbol::PHOTO_CAMERA),
        "Attach photo or image",
    )
    .color(ToolbarColor::Vibrant)
    .on_click(cx.listener(|this, _, window, cx| {
        this.pick_attachment_files(true, window, cx);
    }));

    let voice_wave_btn = ToolbarButton::icon(
        "tb-voice-wave",
        NavIcon::symbol(Symbol::GRAPHIC_EQ),
        "Record voice message",
    )
    .color(ToolbarColor::Vibrant)
    .on_click(cx.listener(|this, _, _, cx| {
        this.start_voice_recording(cx);
    }));

    let emoji_btn = {
        let view = cx.entity();
        IconButton::new("emoji-picker-btn", Symbol::MOOD, "Insert emoji")
            .variant(IconButtonVariant::Standard)
            .toggle(true)
            .selected(app.emoji_picker_open)
            .on_change(move |on, _, _, cx| {
                view.update(cx, |this, cx| {
                    this.emoji_picker_open = on;
                    if on {
                        this.fx_tray_open = false;
                        this.context_menu = None;
                        this.hovered_emoji = None;
                        this.menu_open_seq = this.menu_open_seq.wrapping_add(1);
                    }
                    cx.notify();
                });
            })
    };

    let nested_input_pill = div()
        .flex()
        .items_center()
        .w(px(input_pill_w))
        .h(px(48.0))
        .pl(px(16.0))
        .pr(px(4.0))
        .gap(px(6.0))
        .rounded_full()
        .bg(color(ColorRole::SURFACE))
        .border_1()
        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.35))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .text_color(color(ColorRole::ON_SURFACE))
                .child(
                    Input::new(&app.composer_state)
                        .appearance(false)
                        .with_size(Size::Small)
                        .p_0(),
                ),
        )
        .when(app.composer_fx != ComposerFxMode::Auto, |d| {
            d.child(
                div()
                    .id("composer-fx-cycle")
                    .flex()
                    .items_center()
                    .justify_center()
                    .h(px(28.0))
                    .px(px(10.0))
                    .rounded_full()
                    .bg(color(ColorRole::PRIMARY_CONTAINER))
                    .text_size(px(11.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(color(ColorRole::ON_PRIMARY_CONTAINER))
                    .cursor_pointer()
                    .child(app.composer_fx.short_label())
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.composer_fx = this.composer_fx.cycle();
                        cx.notify();
                    })),
            )
        })
        .child(emoji_btn);

    let action_fab = if can_send {
        Fab::new("tb-send-fab", Symbol::SEND, "Send message")
            .color(FabColor::Primary)
            .on_click(cx.listener(|this, _, window, cx| {
                this.send_current_message(window, cx);
            }))
    } else {
        Fab::new("tb-mic-fab", Symbol::MIC, "Record voice message")
            .color(FabColor::TertiaryContainer)
            .on_click(cx.listener(|this, _, _, cx| {
                this.start_voice_recording(cx);
            }))
    };

    let mut toolbar = Toolbar::new("chat-floating-toolbar", "Message composer")
        .configuration(ToolbarConfiguration::Floating)
        .color(ToolbarColor::Vibrant)
        .elevated(true)
        .item(plus_btn);

    if mid_tools {
        toolbar = toolbar.item(camera_btn);
    }

    if wide_tools {
        let attach_btn = ToolbarButton::icon(
            "tb-attach",
            NavIcon::symbol(Symbol::ATTACH_FILE),
            "Attach document",
        )
        .color(ToolbarColor::Vibrant)
        .on_click(cx.listener(|this, _, window, cx| {
            this.pick_attachment_files(false, window, cx);
        }));

        let fx_btn = ToolbarButton::icon(
            "tb-fx",
            NavIcon::symbol(Symbol::AUTO_AWESOME),
            "Cycle expressive text style",
        )
        .color(ToolbarColor::Vibrant)
        .toggle(true)
        .selected(app.composer_fx != ComposerFxMode::Auto)
        .on_click(cx.listener(|this, _, _, cx| {
            this.composer_fx = this.composer_fx.cycle();
            cx.notify();
        }));

        toolbar = toolbar.item(attach_btn).item(fx_btn);
    }

    if mid_tools {
        toolbar = toolbar.item(voice_wave_btn);
    }

    toolbar
        .item(nested_input_pill)
        .fab(action_fab)
        .into_any_element()
}

fn render_voice_recording_toolbar(
    rec: &VoiceRecordingState,
    pane_w: f32,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let elapsed_ms = rec.elapsed_ms();
    let mins = elapsed_ms / 60_000;
    let secs = (elapsed_ms / 1000) % 60;
    let tenths = (elapsed_ms / 100) % 10;
    let time_label = if rec.paused {
        format!("PAUSED {mins}:{secs:02}.{tenths}")
    } else {
        format!("{mins}:{secs:02}.{tenths}")
    };

    let wave_pill_w = (pane_w - 36.0 - 232.0).clamp(200.0, 460.0);
    let spatial = motion::curve(MotionToken::FastSpatial);

    let cancel_btn = ToolbarButton::icon(
        "vr-cancel",
        NavIcon::symbol(Symbol::DELETE),
        "Discard voice note",
    )
    .ink(ColorRole::ERROR)
    .on_click(cx.listener(|this, _, _, cx| {
        this.cancel_voice_recording(cx);
    }));

    let pause_btn = ToolbarButton::icon(
        "vr-pause",
        NavIcon::symbol(if rec.paused {
            Symbol::PLAY_ARROW
        } else {
            Symbol::PAUSE
        }),
        if rec.paused {
            "Resume recording"
        } else {
            "Pause recording"
        },
    )
    .toggle(true)
    .selected(rec.paused)
    .on_click(cx.listener(|this, _, _, cx| {
        this.toggle_pause_voice_recording(cx);
    }));

    let paused = rec.paused;
    let rec_dot = div()
        .size(px(10.0))
        .rounded_full()
        .bg(if paused {
            color(ColorRole::TERTIARY)
        } else {
            color(ColorRole::ERROR)
        })
        .with_animation(
            "vr-rec-dot",
            Animation::new(Duration::from_millis(900)).repeat(),
            move |el, t| {
                if paused {
                    el.opacity(0.85)
                } else {
                    let s = (t * std::f32::consts::TAU).sin().abs();
                    el.opacity(0.35 + 0.65 * s)
                }
            },
        );

    let waveform_pill = div()
        .flex()
        .items_center()
        .w(px(wave_pill_w))
        .h(px(48.0))
        .px(px(14.0))
        .gap(px(10.0))
        .rounded_full()
        .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
        .border_1()
        .border_color(if paused {
            color(ColorRole::TERTIARY).opacity(0.55)
        } else {
            color(ColorRole::PRIMARY).opacity(0.55)
        })
        .child(rec_dot)
        .child(
            div()
                .flex_shrink_0()
                .text_size(px(12.5))
                .font_weight(FontWeight::BOLD)
                .text_color(color(ColorRole::ON_SURFACE))
                .child(time_label),
        )
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .flex_1()
                .min_w_0()
                .h(px(30.0))
                .gap(px(2.5))
                .children(rec.live_bars.into_iter().enumerate().map(|(i, bar)| {
                    let h_px = (4.0 + (bar as f32) * 1.6).clamp(4.0, 29.0);
                    let bar_color = if paused {
                        color(ColorRole::ON_SURFACE_VARIANT).opacity(0.5)
                    } else if i % 3 == 0 {
                        color(ColorRole::TERTIARY)
                    } else {
                        color(ColorRole::PRIMARY)
                    };
                    div()
                        .w(px(3.0))
                        .h(px(h_px))
                        .rounded_full()
                        .bg(bar_color)
                })),
        );

    let send_voice_fab = Fab::new("vr-send-fab", Symbol::SEND, "Send voice message")
        .color(FabColor::Primary)
        .on_click(cx.listener(|this, _, window, cx| {
            this.finish_voice_recording(window, cx);
        }));

    div()
        .flex()
        .items_center()
        .child(
            Toolbar::new("chat-voice-toolbar", "Voice recording toolbar")
                .configuration(ToolbarConfiguration::Floating)
                .color(ToolbarColor::Standard)
                .elevated(true)
                .item(cancel_btn)
                .item(pause_btn)
                .item(waveform_pill)
                .fab(send_voice_fab),
        )
        .with_animation(
            "vr-bar-enter",
            Animation::new(spatial.duration()).with_easing(spatial.ease()),
            |el, p| el.opacity(p.clamp(0.0, 1.0)).pt(px((1.0 - p).max(0.0) * 10.0)),
        )
        .into_any_element()
}

fn attach_tile(
    id: impl Into<ElementId>,
    symbol: Symbol,
    title: &'static str,
    subtitle: &'static str,
    bg_role: ColorRole,
    fg_role: ColorRole,
) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .w_full()
        .min_w_0()
        .gap(px(7.0))
        .px(px(8.0))
        .py(px(12.0))
        .rounded(px(18.0))
        .bg(color(ColorRole::SURFACE_CONTAINER))
        .border_1()
        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.38))
        .cursor_pointer()
        .hover(|s| {
            s.bg(color(ColorRole::SECONDARY_CONTAINER))
                .border_color(color(ColorRole::PRIMARY).opacity(0.5))
        })
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(42.0))
                .rounded(px(14.0))
                .bg(color(bg_role))
                .child(
                    gpui_kit_material::icons::Icon::from(symbol)
                        .size(px(21.0))
                        .color(color(fg_role)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .w_full()
                .gap(px(1.5))
                .child(
                    div()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(color(ColorRole::ON_SURFACE))
                        .child(title),
                )
                .child(
                    div()
                        .text_size(px(10.5))
                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                        .child(subtitle),
                ),
        )
}
