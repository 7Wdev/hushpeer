//! Floating M3 Expressive Message Toolbar Composer, Pro Emoji Studio & Live Voice Recorder:
//! - Authentic `Toolbar` (`ToolbarConfiguration::Floating`, `ToolbarColor::Vibrant`) + paired `Fab`
//! - Pro-grade searchable Emoji Studio (250+ emojis, 8 categories, recents, live preview footer,
//!   6-tone skin selector, custom vertical scrollbar, and gliding M3E category dock indicator)
//! - Clean 2x2 Media & Voice Hub strictly scoped to Photos, Videos, Audio Recording, and Voice Calls
//! - Bi-directional open & close Material 3 Expressive (`DefaultSpatial` / `FastSpatial` / `FastEffects`)
//!   spring animations across Emoji Studio, `+` Media & Voice Hub, Reply Banner, and Voice Recording mode.

use crate::app::{HushpeerApp, VoiceRecordingState};
use crate::emoji_data::{
    EmojiEntry, SKIN_TONES, apply_skin_tone, emoji_categories, lookup_emoji_name, search_emojis,
};
use crate::frame_pace;
use crate::{
    color_emoji_font_family, display_flag_glyph, flag_font_family,
    is_flag_emoji_glyph, resolve_funky_typography,
};
use crate::scrollbar::PrecisionScrollbar;
use gpui::{prelude::*, *};
use gpui_base::{Easing, Transition, transition};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::components::toolbar_grid_deltas;
use gpui_kit_material::motion::{self, MotionToken, Spring};
use gpui_kit_material::prelude::*;
use gpui_kit_material::theme::{blend, color};
use gpui_kit_material::tokens::elevation;
use hushpeer_core::bidi_labels::embed_name;
use hushpeer_core::{
    ComposerFxMode, FunkyStyle, ScriptKind, detect_dominant_script,
};
use std::cell::Cell;
use std::f64::consts::{FRAC_PI_2, TAU};
use std::rc::Rc;
use std::time::Duration;

const SHOUTOUT_LANGS: [&str; 4] = ["EN", "עברית", "العربية", "Global"];

const FUNKY_SHOUTOUTS_EN: [(&str, FunkyStyle); 8] = [
    ("LET'S GO!", FunkyStyle::Extrude),
    ("NICE", FunkyStyle::Slant),
    ("BOOM!", FunkyStyle::Wave),
    ("Vibes", FunkyStyle::Brush),
    ("Neon!", FunkyStyle::Neon),
    ("FIRE! 🔥", FunkyStyle::Sticker),
    ("GLITCH", FunkyStyle::Glitch),
    ("Yay! 🍭", FunkyStyle::Rainbow),
];

const FUNKY_SHOUTOUTS_HE: [(&str, FunkyStyle); 8] = [
    ("יאללה!", FunkyStyle::Sticker),
    ("מדהים!", FunkyStyle::Extrude),
    ("שלום!", FunkyStyle::Brush),
    ("אש!", FunkyStyle::Neon),
    ("מטורף!", FunkyStyle::Retro),
    ("מזל טוב", FunkyStyle::Editorial),
    ("וואו!", FunkyStyle::Glitch),
    ("כיף! 🎉", FunkyStyle::Rainbow),
];

const FUNKY_SHOUTOUTS_AR: [(&str, FunkyStyle); 8] = [
    ("يا سلام!", FunkyStyle::Brush),
    ("يلا!", FunkyStyle::Sticker),
    ("رهيب!", FunkyStyle::Extrude),
    ("نار!", FunkyStyle::Neon),
    ("مبروك", FunkyStyle::Editorial),
    ("كفو!", FunkyStyle::Ribbon),
    ("واو!", FunkyStyle::Glitch),
    ("حلو! 🍬", FunkyStyle::Rainbow),
];

const FUNKY_SHOUTOUTS_GLOBAL: [(&str, FunkyStyle); 8] = [
    ("¡VAMOS!", FunkyStyle::Extrude),
    ("УРА!", FunkyStyle::Retro),
    ("すごい!", FunkyStyle::Ribbon),
    ("대박!", FunkyStyle::Sticker),
    ("वाह!", FunkyStyle::Brush),
    ("ΜΠΡΑΒΟ!", FunkyStyle::Editorial),
    ("ਵਧਾਈਆਂ!", FunkyStyle::Glitch),
    ("Hongera!", FunkyStyle::Rainbow),
];

pub fn render_floating_composer(
    app: &HushpeerApp,
    pane_w: f32,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let _span = crate::perf_spans::span("composer render");
    let conv = app.store.conv(app.active_conv);
    if let Some(c) = conv {
        if c.is_blocked || c.is_left || !c.can_user_send(app.store.me) {
            let cid = c.id;
            let is_blocked = c.is_blocked;
            let is_left = c.is_left;
            let is_ro_guard = !is_blocked && !is_left && c.is_read_only;
            let title = c.title.clone();
            let guard_max_w = (pane_w - 32.0).clamp(260.0, 560.0);
            let sym = if is_ro_guard {
                Symbol::named("lock").unwrap_or(Symbol::CLOSE)
            } else if is_blocked {
                Symbol::named("block").unwrap_or(Symbol::CLOSE)
            } else {
                Symbol::named("logout").unwrap_or(Symbol::CLOSE)
            };
            let msg = if is_ro_guard {
                "Read-only group — only admins and owner can send messages.".to_string()
            } else if is_blocked {
                format!("You blocked {}. Unblock to message again.", embed_name(&title))
            } else {
                "You left this group and can no longer send messages.".to_string()
            };
            let badge_bg = if is_ro_guard {
                color(ColorRole::SECONDARY_CONTAINER)
            } else {
                color(ColorRole::ERROR_CONTAINER)
            };
            let badge_fg = if is_ro_guard {
                color(ColorRole::ON_SECONDARY_CONTAINER)
            } else {
                color(ColorRole::ON_ERROR_CONTAINER)
            };
            return div()
                .absolute()
                .left_0()
                .right_0()
                .bottom(px(14.0))
                .px(px(16.0))
                .flex()
                .justify_center()
                .child(
                    div()
                        .occlude()
                        .flex()
                        .items_center()
                        .justify_between()
                        .w_full()
                        .max_w(px(guard_max_w))
                        .gap(px(10.0))
                        .px(px(14.0))
                        .py(px(10.0))
                        .rounded_full()
                        .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                        .border_1()
                        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.5))
                        .shadow(elevation::level(3))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_scroll(|_, _, cx| cx.stop_propagation())
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_1()
                                .min_w_0()
                                .gap(px(9.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .flex_shrink_0()
                                        .size(px(30.0))
                                        .rounded_full()
                                        .bg(badge_bg)
                                        .child(
                                            gpui_kit_material::icons::Icon::from(sym)
                                                .size(px(16.0))
                                                .color(badge_fg),
                                        ),
                                )
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                        .child(crate::render_label(&msg)),
                                ),
                        )
                        .when(!is_ro_guard, |bar| {
                            bar.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .flex_shrink_0()
                                    .gap(px(6.0))
                                    .when(is_blocked, |d| {
                                        let (ub_im, ub_state) = frame_pace::sample_interactive(
                                            "composer-unblock-btn",
                                            window,
                                            cx,
                                        );
                                        d.child(
                                            frame_pace::bind_interactive(
                                                div()
                                                    .id("composer-unblock-btn")
                                                    .px(px(12.0))
                                                    .py(px(6.0))
                                                    .rounded(px(ub_im.morph_radius(16.0, 9.0)))
                                                    .bg(blend(
                                                        color(ColorRole::PRIMARY),
                                                        color(ColorRole::ON_PRIMARY),
                                                        ub_im.state_layer_alpha(),
                                                    ))
                                                    .cursor_pointer()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(color(ColorRole::ON_PRIMARY))
                                                    .child("Unblock"),
                                                ub_state,
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.toggle_block_contact(cid, cx);
                                            })),
                                        )
                                    })
                                    .child({
                                        let (del_im, del_state) = frame_pace::sample_interactive(
                                            "composer-delete-chat-btn",
                                            window,
                                            cx,
                                        );
                                        frame_pace::bind_interactive(
                                            div()
                                                .id("composer-delete-chat-btn")
                                                .px(px(12.0))
                                                .py(px(6.0))
                                                .rounded(px(del_im.morph_radius(16.0, 9.0)))
                                                .bg(blend(
                                                    color(ColorRole::ERROR_CONTAINER),
                                                    color(ColorRole::ON_ERROR_CONTAINER),
                                                    del_im.state_layer_alpha(),
                                                ))
                                                .cursor_pointer()
                                                .text_size(px(12.0))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(color(ColorRole::ON_ERROR_CONTAINER))
                                                .child("Delete chat"),
                                            del_state,
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.delete_chat(cid, window, cx);
                                        }))
                                    }),
                            )
                        }),
                )
                .into_any_element();
        }
    }
    let active_edit = app.editing_msg.and_then(|(ecid, emid)| {
        if ecid != app.active_conv {
            return None;
        }
        conv.and_then(|c| c.find_msg_index(emid).map(|idx| &c.messages[idx]))
            .map(|m| {
                let raw = app.store.arena.get(m.text_span());
                let snippet = crate::bidi::preview(m.kind(), raw);
                let is_media = m.kind() == hushpeer_core::MsgKind::MediaAttachment;
                (snippet, is_media)
            })
    });
    let is_editing = active_edit.is_some();
    let is_editing_media = active_edit.as_ref().is_some_and(|(_, m)| *m);
    let edit_t = motion::token_value(
        "edit-banner-t",
        if is_editing { 1.0 } else { 0.0 },
        MotionToken::FastSpatial,
        window,
        cx,
    );
    let edit_alpha = motion::token_value(
        "edit-banner-a",
        if is_editing { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);
    let edit_display = active_edit
        .map(|(snippet, _)| snippet)
        .or_else(|| {
            if edit_t > 0.02 {
                app.last_edit_preview.clone()
            } else {
                None
            }
        });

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
                let snippet = crate::bidi::preview(m.kind(), raw);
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

    // Slower, springy, heavily feathered WhatsApp-style bottom-right Radial Opacity Fill:
    // - Smooth feathered radial sweep (`520ms` open / `320ms` close) across the full card
    // - Paired expressive underdamped spring (`damping: 0.56, stiffness: 240.0`) for tactile bounce
    const EMOJI_SPRING: Spring = Spring {
        damping: 0.56,
        stiffness: 240.0,
    };
    let emoji_easing = Easing::cubic_bezier(0.22, 0.86, 0.34, 1.0)
        .unwrap_or(Easing::EaseOut);
    let emoji_t = transition(
        "emoji-radial-reveal",
        if app.emoji_picker_open { 1.0 } else { 0.0 },
        Transition::new(Duration::from_millis(if app.emoji_picker_open {
            520
        } else {
            320
        }))
        .easing(emoji_easing),
        window,
        cx,
    )
    .clamp(0.0, 1.0);
    let emoji_spring = transition(
        "emoji-studio-spring",
        if app.emoji_picker_open { 1.0 } else { 0.0 },
        Transition::new(if app.emoji_picker_open {
            EMOJI_SPRING.duration()
        } else {
            Duration::from_millis(320)
        })
        .ease(EMOJI_SPRING.ease()),
        window,
        cx,
    );

    let media_t = motion::token_value(
        "attach-hub-t",
        if app.media_tray_open { 1.0 } else { 0.0 },
        MotionToken::DefaultSpatial,
        window,
        cx,
    );
    let media_alpha = motion::token_value(
        "attach-hub-a",
        if app.media_tray_open { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);

    let has_text = !app.composer_state.read(cx).value().trim().is_empty();
    let can_send = if is_editing {
        has_text || is_editing_media
    } else {
        has_text || !app.staged_attachments.is_empty()
    };
    let spatial = motion::curve(MotionToken::FastSpatial);
    let stack_max_w = (pane_w - 32.0).clamp(260.0, 680.0);

    let toolbar_row: AnyElement = if let Some(rec) = &app.voice_recording {
        render_voice_recording_toolbar(rec, pane_w, window, cx)
    } else {
        render_normal_floating_toolbar(app, pane_w, can_send, is_editing, window, cx)
    };

    let show_emoji = emoji_t > 0.015 || emoji_spring > 0.015;
    let show_media = media_t > 0.015;
    let show_edit = edit_t > 0.015 && edit_display.is_some();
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
            show_edit
                || show_reply
                || !app.staged_attachments.is_empty()
                || show_emoji
                || show_media,
            |outer| {
                outer.child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .max_w(px(stack_max_w))
                        .gap(px(8.0))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        // Pro Emoji Studio Popover (feathered bottom-right radial fill + elastic spring settle)
                        .when(show_emoji, |d| {
                            let spring_lift = (1.0 - emoji_spring) * 20.0;
                            let spring_dx = (1.0 - emoji_spring) * 9.0;
                            d.child(
                                div()
                                    .relative()
                                    .flex()
                                    .w_full()
                                    .justify_end()
                                    .left(px(spring_dx))
                                    .top(px(spring_lift))
                                    .child(render_emoji_studio(
                                        app,
                                        pane_w,
                                        emoji_t,
                                        emoji_spring,
                                        window,
                                        cx,
                                    )),
                            )
                        })
                        // Focused '+' Media & Voice Hub (Photos, Videos, Voice Note, Voice Call)
                        .when(show_media, |d| {
                            let lift = ((1.0 - media_t) * 20.0).clamp(-10.0, 24.0);
                            d.child(
                                div()
                                    .flex()
                                    .w_full()
                                    .justify_start()
                                    .opacity(media_alpha)
                                    .mb(px(-lift))
                                    .child(render_media_hub(app, pane_w, window, cx)),
                            )
                        })
                        // Bi-Directional Spring Editing Message Banner
                        .when(show_edit, |d| {
                            if let Some(snippet) = edit_display {
                                let lift = ((1.0 - edit_t) * 14.0).clamp(-6.0, 18.0);
                                let edit_sym = Symbol::named("edit").unwrap_or(Symbol::MORE_VERT);
                                d.child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .w_full()
                                        .gap(px(10.0))
                                        .px(px(14.0))
                                        .py(px(9.0))
                                        .mb(px(-lift))
                                        .opacity(edit_alpha)
                                        .rounded(px(18.0))
                                        .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                                        .border_1()
                                        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.5))
                                        .shadow(elevation::level(3))
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .w(px(3.5))
                                                .h(px(28.0))
                                                .rounded_full()
                                                .bg(color(ColorRole::PRIMARY)),
                                        )
                                        .child(
                                            gpui_kit_material::icons::Icon::from(edit_sym)
                                                .size(px(18.0))
                                                .color(color(ColorRole::PRIMARY)),
                                        )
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
                                                        .child("Editing message"),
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
                                                        .child(crate::render_preview(snippet)),
                                                ),
                                        )
                                        .child(
                                            IconButton::new(
                                                "cancel-edit",
                                                Symbol::CLOSE,
                                                "Cancel editing (Esc)",
                                            )
                                            .variant(IconButtonVariant::Standard)
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.cancel_edit_message(window, cx);
                                            })),
                                        ),
                                )
                            } else {
                                d
                            }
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
                                        .gap(px(10.0))
                                        .px(px(14.0))
                                        .py(px(9.0))
                                        .mb(px(-lift))
                                        .opacity(reply_alpha)
                                        .rounded(px(18.0))
                                        .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                                        .border_1()
                                        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.5))
                                        .shadow(elevation::level(3))
                                        .child(
                                            div()
                                                .flex_shrink_0()
                                                .w(px(3.5))
                                                .h(px(28.0))
                                                .rounded_full()
                                                .bg(color(ColorRole::PRIMARY)),
                                        )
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
                                                        .child(crate::render_label(&format!("Replying to {}", embed_name(&sender)))),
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
                                                        .child(crate::render_preview(snippet)),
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
                                                        .child(crate::render_label(&att.short_label_with(embed_name))),
                                                )
                                                .child({
                                                    let rid = ("rm-att", i);
                                                    let (rm_im, rm_state) =
                                                        frame_pace::sample_interactive(
                                                            rid, window, cx,
                                                        );
                                                    let rm_bg = blend(
                                                        color(ColorRole::SURFACE_CONTAINER_HIGH),
                                                        color(ColorRole::ERROR_CONTAINER),
                                                        rm_im.blend_factor(),
                                                    );
                                                    let rm_fg = blend(
                                                        color(ColorRole::ON_SURFACE),
                                                        color(ColorRole::ON_ERROR_CONTAINER),
                                                        rm_im.blend_factor(),
                                                    );
                                                    frame_pace::bind_interactive(
                                                        div()
                                                            .id(rid)
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .size(px(18.0))
                                                            .rounded(px(rm_im.morph_radius(9.0, 5.0)))
                                                            .bg(rm_bg)
                                                            .cursor_pointer()
                                                            .child(
                                                                gpui_kit_material::icons::Icon::from(
                                                                    Symbol::CLOSE,
                                                                )
                                                                .size(px(12.0))
                                                                .color(rm_fg),
                                                            ),
                                                        rm_state,
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.remove_staged_attachment(i, cx);
                                                    }))
                                                })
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
        // Centered Floating Material 3 Expressive Toolbar + Paired FAB with elastic catapult recoil
        .child({
            let pulse_seq = app.send_pulse_seq;
            let bar_bounds_out = app.composer_bar_bounds.clone();
            let base = div()
                .relative()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
                // Track live floating composer bounds so the timeline's capture-phase wheel
                // interceptor yields whenever the cursor is inside the composer box.
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, _, _| {
                            bar_bounds_out.set(Some(bounds));
                        },
                    )
                    .absolute()
                    .inset_0(),
                )
                .child(toolbar_row);
            if pulse_seq > 0 {
                base.with_animation(
                    ("composer-send-recoil", pulse_seq),
                    Animation::new(Duration::from_millis(420)),
                    |el, t| {
                        // Crisp damped spring recoil: dips 6.5px on launch, rebounds -2px upward, settles cleanly
                        let env = (-5.2 * t).exp();
                        let recoil = (t * std::f32::consts::TAU * 1.15).sin() * env * 8.5;
                        el.top(px(recoil))
                    },
                )
                .into_any_element()
            } else {
                base.into_any_element()
            }
        })
        .into_any_element()
}

/// Ultra-wide feathered radial-wave opacity for an item at normalized coordinates `(nx, ny)` in
/// `[0..1]` inside a card of width `card_w` × height `card_h` when the circular reveal blooms out
/// from the bottom-right emoji button anchor `(card_w - 24, card_h - 22)`.
#[inline]
fn radial_wave_alpha(
    nx: f32,
    ny: f32,
    card_w: f32,
    card_h: f32,
    reveal_t: f32,
) -> f32 {
    if reveal_t >= 0.995 {
        return 1.0;
    }
    let ax = card_w - 24.0;
    let ay = card_h - 22.0;
    let px_pos = nx.clamp(0.0, 1.0) * card_w;
    let py_pos = ny.clamp(0.0, 1.0) * card_h;
    let d_px = (px_pos - ax).hypot(py_pos - ay);
    let max_r = (card_w.hypot(card_h) / 0.42).max(960.0);
    let radius = 14.0 + (max_r - 14.0) * reveal_t;
    // Wide 240px+ feather gradient zone (`0.95*R` outer mist -> `0.42*R` dense core)
    let start_r = d_px / 0.95;
    let full_r = (d_px / 0.44).max(start_r + 170.0);
    let u = ((radius - start_r) / (full_r - start_r)).clamp(0.0, 1.0);
    let smooth = u * u * u * (u * (u * 6.0 - 15.0) + 10.0);
    let global = (reveal_t * 2.4).clamp(0.0, 1.0);
    smooth * global
}

/// Studio-Grade Material 3 Expressive Emoji Picker Popover:
/// - Search bar filtering 250+ emojis by name & keywords
/// - Frequently Used strip + 8 curated categories in a crisp scrollable 8-column grid
/// - Live hovered emoji preview footer + 6-dot Skin Tone selector
/// - Bottom Material Symbol category dock with M3E spring-gliding active pill indicator
/// - Heavily feathered springy bottom-right radial opacity fill (WhatsApp Android style)
fn render_emoji_studio(
    app: &HushpeerApp,
    pane_w: f32,
    reveal_t: f32,
    spring_t: f32,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let picker_w = (pane_w - 32.0).clamp(320.0, 416.0);
    const PICKER_H: f32 = 430.0;
    const EMOJI_COLS: usize = 8;
    const EMOJI_ROW_H: f32 = 40.0; // 38px cell + 2px row gap
    const VIEWPORT_H: f32 = 276.0;

    let categories = emoji_categories();
    let settled = reveal_t >= 0.995 && (spring_t - 1.0).abs() < 0.005;
    let cat_idx = app.emoji_cat_idx.min(categories.len().saturating_sub(1));
    let cat = &categories[cat_idx];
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
    let cat_count = categories.len() as f32;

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

    // Track visible virtualized row window inside `emoji_scroll` at native display Hz (only ~11 rows rendered!)
    let scroll_y = (-f32::from(app.emoji_scroll.offset().y)).max(0.0);
    let scroll_watch_row = window
        .use_keyed_state("emoji-scroll-row", cx, |_, _| Rc::new(Cell::new(0usize)))
        .read(cx)
        .clone();
    let scroll_handle_watch = app.emoji_scroll.clone();
    let cur_scroll_bucket = (scroll_y / EMOJI_ROW_H).floor() as usize;
    scroll_watch_row.set(cur_scroll_bucket);

    // Helper closure for windowed 8-column virtualized emoji grid (O(1) elements regardless of 400+ emojis!)
    let render_virtual_grid = |entries: &[&EmojiEntry],
                               id_salt: usize,
                               header_offset_px: f32,
                               grid_base_y: f32,
                               window: &mut Window,
                               cx: &mut Context<HushpeerApp>|
     -> AnyElement {
        let total_rows = entries.len().div_ceil(EMOJI_COLS);
        let rel_scroll = (scroll_y - header_offset_px).max(0.0);
        let first_vis = (rel_scroll / EMOJI_ROW_H).floor() as usize;
        let start_row = first_vis.saturating_sub(2);
        let visible_rows = ((VIEWPORT_H / EMOJI_ROW_H).ceil() as usize) + 5;
        let end_row = (start_row + visible_rows).min(total_rows);
        let top_spacer_h = (start_row as f32) * EMOJI_ROW_H;
        let bottom_spacer_h = (total_rows.saturating_sub(end_row) as f32) * EMOJI_ROW_H;

        let mut col_box = div().flex().flex_col().w_full();
        if top_spacer_h > 0.5 {
            col_box = col_box.child(div().w_full().h(px(top_spacer_h)).flex_shrink_0());
        }
        for row_idx in start_row..end_row {
            let row_start = row_idx * EMOJI_COLS;
            let row_end = (row_start + EMOJI_COLS).min(entries.len());
            let vis_row = row_idx.saturating_sub(first_vis).min(6) as f32;
            let row_norm_y = (grid_base_y + vis_row * 0.092).min(0.75);
            let mut row_div = div()
                .grid()
                .grid_cols(EMOJI_COLS as u16)
                .w_full()
                .h(px(EMOJI_ROW_H))
                .pb(px(2.0))
                .gap_x(px(2.0));
            for col_idx in 0..(row_end - row_start) {
                let ei = row_start + col_idx;
                let entry = entries[ei];
                let cell_a = radial_wave_alpha(
                    (col_idx as f32 + 0.5) / (EMOJI_COLS as f32),
                    row_norm_y,
                    picker_w,
                    PICKER_H,
                    reveal_t,
                );
                let rendered = apply_skin_tone(entry.glyph, entry.supports_tone, tone);
                row_div = row_div.child(emoji_cell(
                    ("em-v", id_salt * 4096 + ei),
                    rendered,
                    entry.name,
                    cell_a,
                    window,
                    cx,
                ));
            }
            col_box = col_box.child(row_div);
        }
        if bottom_spacer_h > 0.5 {
            col_box = col_box.child(div().w_full().h(px(bottom_spacer_h)).flex_shrink_0());
        }
        col_box.into_any_element()
    };

    let emoji_view_id = cx.entity_id();
    let scroll_body = div()
        .id("emoji-studio-scroll")
        .relative()
        .flex()
        .flex_col()
        .size_full()
        .overflow_y_scroll()
        .track_scroll(&app.emoji_scroll)
        .pl(px(10.0))
        .pr(px(14.0))
        .py(px(8.0))
        .gap(px(8.0))
        // Zero-cost scroll observer: refreshes visible virtual row slice whenever user scrolls >= 1 row
        .child(
            canvas(
                move |_, window, _| {
                    let y = (-f32::from(scroll_handle_watch.offset().y)).max(0.0);
                    let bucket = (y / EMOJI_ROW_H).floor() as usize;
                    if bucket != scroll_watch_row.get() {
                        scroll_watch_row.set(bucket);
                        frame_pace::request_vsync_frame_for(emoji_view_id, window);
                    }
                },
                |_, _, _, _| {},
            )
            .absolute()
            .size(px(0.0)),
        )
        .when(searching, |d| {
            let hdr_a = radial_wave_alpha(0.45, 0.16, picker_w, PICKER_H, reveal_t);
            d.child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(4.0))
                    .opacity(hdr_a)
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
                        .opacity(radial_wave_alpha(0.5, 0.44, picker_w, PICKER_H, reveal_t))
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
                d.child(render_virtual_grid(&search_results, 99, 28.0, 0.20, window, cx))
            })
        })
        .when(!searching, |d| {
            let show_recents = cat_idx == 0 && !app.recent_emojis.is_empty();
            let rec_hdr_a = radial_wave_alpha(0.30, 0.16, picker_w, PICKER_H, reveal_t);
            let cat_hdr_y = if show_recents { 0.33 } else { 0.16 };
            let cat_hdr_a = radial_wave_alpha(0.35, cat_hdr_y, picker_w, PICKER_H, reveal_t);
            let grid_base_y = if show_recents { 0.39 } else { 0.21 };
            let header_offset = if show_recents { 104.0 } else { 28.0 };
            let cat_refs: Vec<&EmojiEntry> = cat.emojis.iter().collect();

            d.when(show_recents, |d| {
                d.child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(5.0))
                        .child(
                            div()
                                .px(px(4.0))
                                .opacity(rec_hdr_a)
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
                                        let cell_a = radial_wave_alpha(
                                            (i as f32 + 0.5) / 8.0,
                                            0.23,
                                            picker_w,
                                            PICKER_H,
                                            reveal_t,
                                        );
                                        let name = lookup_emoji_name(glyph.as_ref());
                                        emoji_cell(
                                            ("em-rec", i),
                                            glyph.to_string(),
                                            name,
                                            cell_a,
                                            window,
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
                                .opacity(rec_hdr_a)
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
                    .opacity(cat_hdr_a)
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
            .child(render_virtual_grid(
                &cat_refs,
                cat_idx + 1,
                header_offset,
                grid_base_y,
                window,
                cx,
            ))
        });

    let mut search_field = crate::smart_input::search_field("emoji-studio-search", &app.emoji_search_state, cx)
        .density(SearchFieldDensity::Dense)
        .field_style(SearchFieldStyle::Surface)
        .leading(
            gpui_kit_material::icons::Icon::from(Symbol::SEARCH)
                .size(px(18.0))
                .color(color(ColorRole::ON_SURFACE_VARIANT)),
        );
    if searching {
        let (clr_im, clr_state) = frame_pace::sample_interactive("clear-emoji-search", window, cx);
        search_field = search_field.trailing(
            frame_pace::bind_interactive(
                div()
                    .id("clear-emoji-search")
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(26.0))
                    .rounded(px(clr_im.morph_radius(13.0, 8.0)))
                    .bg(color(ColorRole::ON_SURFACE).opacity(clr_im.state_layer_alpha()))
                    .cursor_pointer()
                    .child(
                        gpui_kit_material::icons::Icon::from(Symbol::CLOSE)
                            .size(px(15.0))
                            .color(color(ColorRole::ON_SURFACE_VARIANT)),
                    ),
                clr_state,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.emoji_search_state
                    .update(cx, |s, cx| s.set_value("", window, cx));
                cx.notify();
            })),
        );
    }

    let search_bar_a = radial_wave_alpha(0.45, 0.07, picker_w, PICKER_H, reveal_t);
    let close_btn_a = radial_wave_alpha(0.92, 0.07, picker_w, PICKER_H, reveal_t);
    let scroll_bar_a = radial_wave_alpha(0.96, 0.48, picker_w, PICKER_H, reveal_t);
    let preview_left_a = radial_wave_alpha(0.28, 0.82, picker_w, PICKER_H, reveal_t);
    let preview_right_a = radial_wave_alpha(0.84, 0.82, picker_w, PICKER_H, reveal_t);
    let div_mid_a = radial_wave_alpha(0.60, 0.77, picker_w, PICKER_H, reveal_t);
    let div_bot_a = radial_wave_alpha(0.65, 0.88, picker_w, PICKER_H, reveal_t);
    let dock_pill_a = radial_wave_alpha(
        ((smooth_cat + 0.5) / cat_count).clamp(0.05, 0.95),
        0.94,
        picker_w,
        PICKER_H,
        reveal_t,
    );

    let card_bg = color(ColorRole::SURFACE_CONTAINER_HIGH);
    let preview_bg = color(ColorRole::SURFACE_CONTAINER_LOW);
    let dock_bg = color(ColorRole::SURFACE_CONTAINER);
    let border_col = color(ColorRole::OUTLINE_VARIANT).opacity(0.48 * reveal_t);
    let divider_col = color(ColorRole::OUTLINE_VARIANT).opacity(0.28);
    let glow_col = color(ColorRole::PRIMARY);

    let mut outer = div()
        .id("emoji-studio-card")
        .relative()
        .flex()
        .flex_col()
        .w(px(picker_w))
        .rounded(px(28.0))
        .when(app.emoji_picker_open, |d| {
            d.occlude()
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                .on_scroll(|_, _, cx| cx.stop_propagation())
        });

    if settled {
        outer = outer
            .bg(card_bg)
            .border_1()
            .border_color(border_col)
            .shadow(elevation::level(4));
    } else {
        // Subtle radial elevation shadow fading in behind the circular reveal
        let sh_a = (reveal_t * reveal_t).clamp(0.0, 1.0);
        outer = outer
            .border_1()
            .border_color(gpui::transparent_black())
            .when(sh_a > 0.08, |d| {
                d.shadow(vec![BoxShadow {
                    color: gpui::black().opacity(0.24 * sh_a).into(),
                    offset: point(px(0.0), px(8.0 * sh_a)),
                    blur_radius: px(24.0 * sh_a),
                    spread_radius: px(0.0),
                    inset: false,
                }])
            })
            // Layer 0: GPU-painted multi-layer radial opacity fill emerging from bottom-right corner
            .child(
                div()
                    .absolute()
                    .inset_0()
                    .child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                paint_radial_emoji_reveal(
                                    bounds,
                                    reveal_t,
                                    card_bg,
                                    preview_bg,
                                    dock_bg,
                                    glow_col,
                                    divider_col,
                                    border_col,
                                    window,
                                );
                            },
                        )
                        .size_full(),
                    ),
            );
    }

    outer
        // 1. Top Search & Close Strip
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.0))
                .px(px(12.0))
                .pt(px(12.0))
                .pb(px(6.0))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .font_family(flag_font_family())
                        .opacity(search_bar_a)
                        .child(search_field),
                )
                .child(
                    div().opacity(close_btn_a).child(
                        IconButton::new("close-emoji-picker", Symbol::CLOSE, "Close emoji picker")
                            .variant(IconButtonVariant::Standard)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.emoji_picker_open = false;
                                cx.notify();
                            })),
                    ),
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
                        .opacity(scroll_bar_a)
                        .child(
                            PrecisionScrollbar::handle("emoji-studio-scrollbar", &app.emoji_scroll)
                                .track_width(10.0)
                                .thumb_widths(4.0, 5.5)
                                .min_thumb_len(32.0)
                                .vertical_insets(4.0, 4.0)
                                .right_margin(2.5)
                                .always_visible(true)
                                .colors(
                                    thumb_idle,
                                    thumb_hover,
                                    thumb_hover,
                                    gpui::rgba(0x00000000),
                                ),
                        ),
                ),
        )
        // Hairline divider before preview footer
        .child(
            div()
                .w_full()
                .h(px(1.0))
                .opacity(if settled { 1.0 } else { div_mid_a })
                .bg(divider_col),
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
                .when(settled, |d| d.bg(preview_bg))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .flex_1()
                        .min_w_0()
                        .opacity(preview_left_a)
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(32.0))
                                .rounded(px(10.0))
                                .bg(card_bg)
                                .text_size(px(20.0))
                                .map(|d| {
                                    if is_flag_emoji_glyph(preview_glyph.as_ref()) {
                                        d.font_family(flag_font_family())
                                    } else if let Some(emoji_fam) = color_emoji_font_family() {
                                        d.font_family(emoji_fam)
                                    } else {
                                        d
                                    }
                                })
                                .child(display_flag_glyph(preview_glyph.as_ref()).into_owned()),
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
                        .opacity(preview_right_a)
                        .children(SKIN_TONES.iter().enumerate().map(|(ti, opt)| {
                            let active = tone == ti;
                            let sid = ("skin-tone", ti);
                            let (im, im_state) = frame_pace::sample_interactive(sid, window, cx);
                            let (sel_s, sel_e) = frame_pace::sample_selected(sid, active, window, cx);
                            let dot_sz = (13.0 - 2.0 * sel_s + 1.5 * im.hover - 1.5 * im.press)
                                .clamp(9.5, 14.5);
                            frame_pace::bind_interactive(
                                div()
                                    .id(sid)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(18.0))
                                    .rounded_full()
                                    .cursor_pointer()
                                    .border_2()
                                    .border_color(color(ColorRole::PRIMARY).opacity(sel_e))
                                    .child(
                                        div()
                                            .size(px(dot_sz))
                                            .rounded_full()
                                            .bg(rgb(opt.swatch_hex)),
                                    ),
                                im_state,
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
                .opacity(if settled { 1.0 } else { div_bot_a })
                .bg(divider_col),
        )
        // 4. Bottom Material 3 Category Icon Dock (concentric rounded_b matches outer 28px - 1px border)
        .child(
            div()
                .w_full()
                .px(px(10.0))
                .py(px(7.0))
                .rounded_b(px(27.0))
                .when(settled, |d| d.bg(dock_bg))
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
                                    .opacity(dock_pill_a)
                                    .child(
                                        div()
                                            .size_full()
                                            .rounded_full()
                                            .bg(color(ColorRole::PRIMARY_CONTAINER)),
                                    ),
                            )
                        })
                        .children(categories.iter().enumerate().map(|(i, c)| {
                            let active = !searching && i == cat_idx;
                            let dock_item_a = radial_wave_alpha(
                                (i as f32 + 0.5) / cat_count,
                                0.94,
                                picker_w,
                                PICKER_H,
                                reveal_t,
                            );
                            let did = ("em-dock", i);
                            let (im, im_state) = frame_pace::sample_interactive(did, window, cx);
                            let (_, sel_e) = frame_pace::sample_selected(did, active, window, cx);
                            let ic_fg = blend(
                                color(ColorRole::ON_SURFACE_VARIANT),
                                color(ColorRole::ON_PRIMARY_CONTAINER),
                                sel_e,
                            );
                            frame_pace::bind_interactive(
                                div()
                                    .id(did)
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_1()
                                    .h_full()
                                    .rounded(px(im.morph_radius(18.0, 11.0)))
                                    .bg(color(ColorRole::ON_SURFACE)
                                        .opacity(im.state_layer_alpha() * (1.0 - sel_e * 0.55)))
                                    .opacity(dock_item_a)
                                    .cursor_pointer()
                                    .child(
                                        gpui_kit_material::icons::Icon::from(c.symbol)
                                            .size(px(17.5))
                                            .color(ic_fg),
                                    ),
                                im_state,
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.emoji_cat_idx = i;
                                this.hovered_emoji = None;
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

/// Paints a lush 10-step feathered radial opacity fill expanding from the bottom-right corner anchor,
/// mathematically intersected against the card's 28px rounded corners so zero pixels ever bleed.
#[allow(clippy::too_many_arguments)]
fn paint_radial_emoji_reveal(
    bounds: Bounds<Pixels>,
    reveal_t: f32,
    card_bg: Rgba,
    preview_bg: Rgba,
    dock_bg: Rgba,
    glow_col: Rgba,
    _divider_col: Rgba,
    _border_col: Rgba,
    window: &mut Window,
) {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    if w <= 2.0 || h <= 2.0 || reveal_t <= 0.005 {
        return;
    }

    let center = point(
        bounds.origin.x + bounds.size.width - px(24.0),
        bounds.origin.y + bounds.size.height - px(22.0),
    );
    let max_r = (w.hypot(h) / 0.42).max(960.0);
    let radius = 14.0 + (max_r - 14.0) * reveal_t;
    let global_a = (reveal_t * 2.4).clamp(0.0, 1.0);
    let card_corners = Corners::all(px(28.0));

    // Wide 10-stop heavily feathered circular opacity fill (`1.10R` outer mist -> `0.42R` solid core)
    let card_rings = [
        (1.10_f32, 0.05_f32),
        (1.02_f32, 0.07_f32),
        (0.94_f32, 0.10_f32),
        (0.86_f32, 0.14_f32),
        (0.78_f32, 0.19_f32),
        (0.70_f32, 0.25_f32),
        (0.62_f32, 0.34_f32),
        (0.55_f32, 0.45_f32),
        (0.48_f32, 0.62_f32),
        (0.42_f32, 0.94_f32),
    ];
    for (scale, ring_a) in card_rings {
        if let Some(path) =
            intersect_circle_rounded_rect(bounds, card_corners, center, px(radius * scale))
        {
            window.paint_path(path, card_bg.opacity(ring_a * global_a));
        }
    }

    // Soft diffused radial bloom haze sweeping across the feathered zone
    let wave_bloom = (1.0 - reveal_t).clamp(0.0, 1.0) * global_a;
    if wave_bloom > 0.01 {
        let bloom_color = blend(card_bg, glow_col, 0.24);
        for (scale, ha) in [(1.04_f32, 0.08_f32), (0.82_f32, 0.11_f32)] {
            if let Some(path) =
                intersect_circle_rounded_rect(bounds, card_corners, center, px(radius * scale))
            {
                window.paint_path(path, bloom_color.opacity(ha * wave_bloom));
            }
        }
    }

    // Preview footer band clipped cleanly inside both rounded card bounds AND the feathered circle
    let preview_top = (h - 99.0).max(0.0);
    let preview_bounds = Bounds::new(
        point(bounds.origin.x, bounds.origin.y + px(preview_top)),
        size(bounds.size.width, px(48.0)),
    );
    for (scale, ring_a) in [
        (0.92_f32, 0.18_f32),
        (0.76_f32, 0.32_f32),
        (0.60_f32, 0.56_f32),
        (0.46_f32, 0.88_f32),
    ] {
        if let Some(path) = intersect_circle_rounded_rect(
            preview_bounds,
            Corners::all(px(0.0)),
            center,
            px(radius * scale),
        ) {
            window.paint_path(path, preview_bg.opacity(ring_a * global_a));
        }
    }

    // Bottom icon dock band with matching 28px bottom rounded corners, feathered inside circle
    let dock_top = (h - 50.0).max(0.0);
    let dock_bounds = Bounds::new(
        point(bounds.origin.x, bounds.origin.y + px(dock_top)),
        size(bounds.size.width, px(50.0)),
    );
    let dock_corners = Corners {
        top_left: px(0.0),
        top_right: px(0.0),
        bottom_right: px(28.0),
        bottom_left: px(28.0),
    };
    for (scale, ring_a) in [
        (0.98_f32, 0.22_f32),
        (0.82_f32, 0.36_f32),
        (0.66_f32, 0.58_f32),
        (0.50_f32, 0.92_f32),
    ] {
        if let Some(path) =
            intersect_circle_rounded_rect(dock_bounds, dock_corners, center, px(radius * scale))
        {
            window.paint_path(path, dock_bg.opacity(ring_a * global_a));
        }
    }
}

fn emoji_cell(
    id: impl Into<ElementId> + Clone,
    glyph: String,
    name: &'static str,
    cell_alpha: f32,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> Stateful<Div> {
    let glyph_click = glyph.clone();
    let glyph_hover: SharedString = glyph.clone().into();
    let glyph_display = display_flag_glyph(&glyph).into_owned();
    let name_hover: SharedString = name.into();

    let float_dy = (1.0 - cell_alpha) * 5.0;
    let eid: ElementId = id.into();
    let (im, im_state) = frame_pace::sample_interactive(eid.clone(), window, cx);
    let hover_bg = color(ColorRole::PRIMARY_CONTAINER).opacity(im.hover);
    let cell_bg = blend(hover_bg, color(ColorRole::SECONDARY_CONTAINER), im.press);
    let im_hover = im_state.clone();
    let im_down = im_state.clone();
    let im_up = im_state;

    div()
        .id(eid)
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .w_full()
        .h(px(38.0))
        .rounded(px(im.morph_radius(11.0, 7.0)))
        .bg(cell_bg)
        .top(px(float_dy))
        .opacity(cell_alpha)
        .cursor_pointer()
        .text_size(px(21.5))
        .map(|d| {
            if is_flag_emoji_glyph(&glyph) {
                d.font_family(flag_font_family())
            } else if let Some(emoji_fam) = color_emoji_font_family() {
                d.font_family(emoji_fam)
            } else {
                d
            }
        })
        .child(glyph_display)
        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
            let changed = im_hover.update(cx, |f, cx| {
                let mut diff = false;
                if f.hovered != *hovered {
                    f.hovered = *hovered;
                    diff = true;
                }
                if !*hovered && f.pressed {
                    f.pressed = false;
                    diff = true;
                }
                if diff {
                    cx.notify();
                }
                diff
            });
            if *hovered {
                this.hovered_emoji = Some((glyph_hover.clone(), name_hover.clone()));
                cx.notify();
            } else if changed {
                cx.notify();
            }
        }))
        .on_mouse_down(MouseButton::Left, move |_, _, cx| {
            im_down.update(cx, |f, cx| {
                if !f.pressed {
                    f.pressed = true;
                    cx.notify();
                }
            });
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
            im_up.update(cx, |f, cx| {
                if f.pressed {
                    f.pressed = false;
                    cx.notify();
                }
            });
        })
        .on_click(cx.listener(move |this, _, window, cx| {
            this.insert_emoji(glyph_click.clone(), window, cx);
        }))
}

/// Focused '+' Media, Voice & Expressive Text Hub:
/// Photos, Videos, Audio Recordings, Voice Calls, and Expressive Text Styles & Shoutouts.
fn render_media_hub(
    app: &HushpeerApp,
    pane_w: f32,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let hub_w = (pane_w - 32.0).clamp(300.0, 456.0);
    let is_group = app
        .store
        .conv(app.active_conv)
        .is_some_and(|c| c.is_group());
    let call_subtitle = if is_group {
        "Group voice call"
    } else {
        "Private voice call"
    };
    let lang_idx = app.shoutout_lang_idx % SHOUTOUT_LANGS.len();
    let shoutouts: &[(&str, FunkyStyle)] = match lang_idx {
        1 => &FUNKY_SHOUTOUTS_HE,
        2 => &FUNKY_SHOUTOUTS_AR,
        3 => &FUNKY_SHOUTOUTS_GLOBAL,
        _ => &FUNKY_SHOUTOUTS_EN,
    };

    div()
        .id("media-hub-card")
        .occlude()
        .flex()
        .flex_col()
        .w(px(hub_w))
        .p(px(16.0))
        .gap(px(12.0))
        .rounded(px(28.0))
        .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .on_scroll(|_, _, cx| cx.stop_propagation())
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
                                .child("Media, Voice & Text FX"),
                        ),
                )
                .child(
                    IconButton::new("close-media-tray", Symbol::CLOSE, "Close menu")
                        .variant(IconButtonVariant::Standard)
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.media_tray_open = false;
                            cx.notify();
                        })),
                ),
        )
        // Clean 2x2 Expressive Media & Voice Grid
        .child(
            div()
                .grid()
                .grid_cols(2)
                .w_full()
                .gap(px(10.0))
                .child(
                    attach_tile(
                        "att-photo",
                        Symbol::IMAGE,
                        "Photo",
                        "PNG · JPG · WEBP",
                        ColorRole::PRIMARY_CONTAINER,
                        ColorRole::ON_PRIMARY_CONTAINER,
                        window,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.pick_media_files(false, window, cx);
                    })),
                )
                .child(
                    attach_tile(
                        "att-video",
                        Symbol::VIDEOCAM,
                        "Video",
                        "MP4 · MOV · WEBM",
                        ColorRole::SECONDARY_CONTAINER,
                        ColorRole::ON_SECONDARY_CONTAINER,
                        window,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.pick_media_files(true, window, cx);
                    })),
                )
                .child(
                    attach_tile(
                        "att-voice",
                        Symbol::MIC,
                        "Voice Note",
                        "Record audio",
                        ColorRole::TERTIARY_CONTAINER,
                        ColorRole::ON_TERTIARY_CONTAINER,
                        window,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.start_voice_recording(cx);
                    })),
                )
                .child(
                    attach_tile(
                        "att-call",
                        Symbol::CALL,
                        "Voice Call",
                        call_subtitle,
                        ColorRole::PRIMARY_CONTAINER,
                        ColorRole::ON_PRIMARY_CONTAINER,
                        window,
                        cx,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        let cid = this.active_conv;
                        this.start_voice_call(cid, cx);
                    })),
                ),
        )
        // Expressive Text Styles & Multilingual Quick Shoutouts Card (hushpeer_core::SUPPORTED_LANGUAGES)
        .child(
            div()
                .flex()
                .flex_col()
                .w_full()
                .p(px(12.0))
                .gap(px(10.0))
                .rounded(px(20.0))
                .bg(color(ColorRole::SURFACE_CONTAINER))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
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
                                        .px(px(7.5))
                                        .py(px(2.0))
                                        .rounded_full()
                                        .bg(color(ColorRole::PRIMARY_CONTAINER).opacity(0.65))
                                        .text_size(px(9.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(color(ColorRole::ON_PRIMARY_CONTAINER))
                                        .child(format!(
                                            "{} languages · EN · ",
                                            hushpeer_core::SUPPORTED_LANGUAGES.len()
                                        ))
                                        .child(crate::render_flag_text("עב"))
                                        .child(" · ")
                                        .child(crate::render_flag_text("عر")),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(5.5))
                                .children(ComposerFxMode::ALL.into_iter().map(|mode| {
                                    let active = app.composer_fx == mode;
                                    let fid = ("fx-mode", mode as u32);
                                    let (im, im_state) =
                                        frame_pace::sample_interactive(fid, window, cx);
                                    let (_, sel_e) =
                                        frame_pace::sample_selected(fid, active, window, cx);
                                    let base_bg = blend(
                                        color(ColorRole::SURFACE_CONTAINER_HIGH),
                                        color(ColorRole::PRIMARY),
                                        sel_e,
                                    );
                                    let chip_bg = blend(
                                        base_bg,
                                        if active {
                                            color(ColorRole::ON_PRIMARY)
                                        } else {
                                            color(ColorRole::SECONDARY_CONTAINER)
                                        },
                                        if active {
                                            im.state_layer_alpha()
                                        } else {
                                            im.blend_factor()
                                        },
                                    );
                                    let chip_fg = blend(
                                        color(ColorRole::ON_SURFACE),
                                        color(ColorRole::ON_PRIMARY),
                                        sel_e,
                                    );
                                    let mut chip = frame_pace::bind_interactive(
                                        div()
                                            .id(fid)
                                            .px(px(10.5))
                                            .py(px(4.5))
                                            .rounded(px(im.morph_radius(14.0, 8.0)))
                                            .cursor_pointer()
                                            .bg(chip_bg)
                                            .text_size(px(11.5))
                                            .text_color(chip_fg),
                                        im_state,
                                    );
                                    // Give each explicit style chip its own live typographic hint
                                    if let Some(style) = mode.funky_style() {
                                        // Each chip previews its style's Latin face, in that face's own weight,
                                        // at the face's calibrated size (the pixel face draws small on its em).
                                        let (fam, wt, is_it, scale) =
                                            resolve_funky_typography(style, ScriptKind::Latin);
                                        chip = chip
                                            .text_size(px(11.5 * scale.clamp(0.9, 1.3)))
                                            .font_family(fam)
                                            .font_weight(wt)
                                            .when(is_it, |d| d.italic());
                                    } else {
                                        chip = chip.font_weight(if active {
                                            FontWeight::BOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        });
                                    }
                                    chip.child(mode.short_label()).on_click(cx.listener(
                                        move |this, _, _, cx| {
                                            this.composer_fx = mode;
                                            cx.notify();
                                        },
                                    ))
                                })),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(7.0))
                        .pt(px(4.0))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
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
                                        .gap(px(2.0))
                                        .p(px(2.0))
                                        .rounded_full()
                                        .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                                        .children(SHOUTOUT_LANGS.into_iter().enumerate().map(
                                            |(li, label)| {
                                                let sel = lang_idx == li;
                                                let lid = ("shout-lang", li);
                                                let (im, im_state) =
                                                    frame_pace::sample_interactive(lid, window, cx);
                                                let (_, sel_e) =
                                                    frame_pace::sample_selected(lid, sel, window, cx);
                                                let base_bg = blend(
                                                    color(ColorRole::SURFACE_CONTAINER_HIGH),
                                                    color(ColorRole::SECONDARY_CONTAINER),
                                                    sel_e,
                                                );
                                                let pill_bg = blend(
                                                    base_bg,
                                                    color(ColorRole::ON_SURFACE),
                                                    im.state_layer_alpha(),
                                                );
                                                let pill_fg = blend(
                                                    color(ColorRole::ON_SURFACE_VARIANT),
                                                    color(ColorRole::ON_SECONDARY_CONTAINER),
                                                    sel_e,
                                                );
                                                frame_pace::bind_interactive(
                                                    div()
                                                        .id(lid)
                                                        .px(px(7.5))
                                                        .py(px(2.0))
                                                        .rounded(px(im.morph_radius(11.0, 6.0)))
                                                        .cursor_pointer()
                                                        .bg(pill_bg)
                                                        .text_size(px(10.0))
                                                        .font_weight(if sel {
                                                            FontWeight::BOLD
                                                        } else {
                                                            FontWeight::MEDIUM
                                                        })
                                                        .text_color(pill_fg)
                                                        .child(crate::render_flag_text(label)),
                                                    im_state,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.shoutout_lang_idx = li;
                                                    cx.notify();
                                                }))
                                            },
                                        )),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .flex_wrap()
                                .gap(px(6.0))
                                .children(shoutouts.iter().enumerate().map(|(i, &(word, style))| {
                                    let script = detect_dominant_script(word);
                                    let (fam, wt, is_it, sc) =
                                        resolve_funky_typography(style, script);
                                    let pill_px = (13.0 * sc.clamp(0.92, 1.32)).clamp(12.0, 17.5);
                                    let sid = ("shout", lang_idx * 16 + i);
                                    let (im, im_state) =
                                        frame_pace::sample_interactive(sid, window, cx);
                                    let pill_bg = blend(
                                        color(ColorRole::TERTIARY_CONTAINER),
                                        color(ColorRole::PRIMARY_CONTAINER),
                                        im.blend_factor(),
                                    );
                                    frame_pace::bind_interactive(
                                        div()
                                            .id(sid)
                                            .px(px(12.0))
                                            .py(px(4.5))
                                            .rounded(px(im.morph_radius(16.0, 9.0)))
                                            .cursor_pointer()
                                            .bg(pill_bg)
                                            .font_family(fam)
                                            .font_weight(wt)
                                            .when(is_it, |d| d.italic())
                                            .text_size(px(pill_px))
                                            .text_color(color(ColorRole::ON_TERTIARY_CONTAINER))
                                            .child(crate::render_flag_text(word)),
                                        im_state,
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.media_tray_open = false;
                                        this.send_quick_funky(word, style, window, cx);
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
    is_editing: bool,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let extra_wide_tools = pane_w >= 460.0;
    let wide_tools = pane_w >= 400.0;
    let mid_tools = pane_w >= 340.0;
    let chrome_w = if extra_wide_tools {
        282.0
    } else if wide_tools {
        236.0
    } else if mid_tools {
        192.0
    } else {
        142.0
    };
    let input_pill_w = (pane_w - 32.0 - chrome_w).clamp(118.0, 460.0);
    let preview_press = app.preview_press_group;

    let plus_btn = ToolbarButton::icon(
        "tb-plus",
        NavIcon::symbol(if app.media_tray_open {
            Symbol::CLOSE
        } else {
            Symbol::ADD
        }),
        "Photos, Videos, Voice & Text FX",
    )
    .color(ToolbarColor::Vibrant)
    .toggle(true)
    .selected(app.media_tray_open)
    .on_click(cx.listener(|this, _, _, cx| {
        this.media_tray_open = !this.media_tray_open;
        if this.media_tray_open {
            this.emoji_picker_open = false;
            this.context_menu = None;
            this.menu_open_seq = this.menu_open_seq.wrapping_add(1);
        }
        cx.notify();
    }));

    let photo_btn = ToolbarButton::icon(
        "tb-photo",
        NavIcon::symbol(Symbol::IMAGE),
        "Send photo from gallery",
    )
    .color(ToolbarColor::Vibrant)
    .on_click(cx.listener(|this, _, window, cx| {
        this.pick_media_files(false, window, cx);
    }));

    let camera_btn = ToolbarButton::icon(
        "tb-camera",
        NavIcon::symbol(Symbol::named("photo_camera").unwrap_or(Symbol::IMAGE)),
        "Take live photo",
    )
    .color(ToolbarColor::Vibrant)
    .when(preview_press, |b| {
        b.preview_state(InteractionPreview::Pressed)
    })
    .on_click(cx.listener(|this, _, _, cx| {
        this.open_camera_capture(cx);
    }));

    let fx_btn = ToolbarButton::icon(
        "tb-fx",
        NavIcon::symbol(Symbol::AUTO_AWESOME),
        "Cycle expressive text style",
    )
    .color(ToolbarColor::Vibrant)
    .toggle(true)
    .selected(app.composer_fx != ComposerFxMode::Auto)
    .on_click(cx.listener(|this, _, window, cx| {
        this.composer_fx = this.composer_fx.cycle();
        // Keep typing: the style applies to the text being written.
        this.composer_state.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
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
                        this.media_tray_open = false;
                        this.context_menu = None;
                        this.hovered_emoji = None;
                        this.menu_open_seq = this.menu_open_seq.wrapping_add(1);
                    }
                    cx.notify();
                });
            })
    };

    let mut tools = vec![plus_btn];
    if mid_tools {
        tools.push(photo_btn);
    }
    if wide_tools {
        tools.push(camera_btn);
    }
    if extra_wide_tools {
        tools.push(fx_btn);
    }
    let n = tools.len();

    // The input grows with the text and the tools fold to give it room: one row, then two rows
    // (from `GRID_LINES`), then one column (from `COLUMN_LINES`, where the input also shows more
    // lines). Each layout is chosen from the line count the text would have at that layout's own
    // input width, so a layout never undoes itself.
    let candidates = tool_row_candidates(n);
    let probe_cols: Vec<usize> = std::iter::once(n)
        .chain(candidates.iter().map(|&rows| tool_cols(n, rows)))
        .collect();
    let pill_target_w = |cols: usize| input_pill_w + (n - cols) as f32 * (TOOL_SLOT + TOOL_GAP);
    let (probe_lines, line_count) = {
        let input = app.composer_state.read(cx);
        (input.probe_lines().map(<[usize]>::to_vec), input.line_count())
    };
    let lines_at = |cols: usize| {
        let lines = probe_lines.as_ref()?;
        probe_cols.iter().position(|&c| c == cols).and_then(|ix| lines.get(ix).copied())
    };
    let rows = choose_tool_rows(n, app.composer_tool_rows.get(), &lines_at);
    app.composer_tool_rows.set(rows);
    let cols = tool_cols(n, rows);
    let (tools_w, tools_h) = tools_extent(n, rows);
    let max_lines = visible_line_limit(tools_h);
    let lines = lines_at(cols).unwrap_or(line_count);
    let pill_h = (PILL_CHROME_V + LINE_H * lines.min(max_lines) as f32).max(48.0);
    // Expanded, the style chip stands upright above the emoji button: the bar is at least tall
    // enough for both.
    let has_style = app.composer_fx != ComposerFxMode::Auto;
    let chip_label = app.composer_fx.short_label();
    let chip_len = upright_chip_length(chip_label, window);
    // The pill's padding and border, a little air under its rounded top, the chip, the gap and
    // the emoji button.
    // Between the two, while there is a direction to choose, its button.
    let has_direction = app.composer_state.read(cx).direction_choice().is_some();
    let upright_h = 8.0
        + 2.0
        + 6.0
        + if has_style { chip_len + UPRIGHT_CHIP_GAP } else { 0.0 }
        + if has_direction { DIRECTION_BUTTON + UPRIGHT_CHIP_GAP } else { 0.0 }
        + EMOJI_BUTTON;
    let target_h = pill_h.max(tools_h).max(if rows > 1 { upright_h } else { 0.0 });

    let tool_motion = Transition::new(TOOL_SPRING.duration()).ease(TOOL_SPRING.ease());
    let pill_w = transition("composer-pill-w", pill_target_w(cols), tool_motion.clone(), window, cx);
    let tools_w = transition("composer-tools-w", tools_w, tool_motion.clone(), window, cx);
    let bar_h = transition(
        "composer-bar-h",
        target_h,
        Transition::new(BAR_SPRING.duration()).ease(BAR_SPRING.ease()),
        window,
        cx,
    );
    // Probe the input at every candidate layout's width, relative to its width this frame.
    let probes: Vec<Pixels> = probe_cols.iter().map(|&c| px(pill_target_w(c) - pill_w)).collect();
    app.composer_state.update(cx, |input, cx| {
        input.set_width_probes(probes);
        input.set_max_lines(max_lines, cx);
    });

    // Button-group press effect (Material 3 Expressive) in every layout: the held tool grows
    // and its neighbours give way, across its row and along its column.
    let pressed = app.composer_tool_probes.iter().take(n).position(|probe| probe.get());
    let press: Vec<(f32, f32)> = toolbar_grid_deltas(n, cols, pressed, PRESS_RATIO)
        .into_iter()
        .enumerate()
        .map(|(i, (dw, dh))| {
            let w_id = SharedString::from(format!("composer-tool-dw-{i}"));
            let h_id = SharedString::from(format!("composer-tool-dh-{i}"));
            (
                motion::token_value(w_id, dw, MotionToken::FastSpatial, window, cx),
                motion::token_value(h_id, dh, MotionToken::FastSpatial, window, cx),
            )
        })
        .collect();
    // Where the press moves each slot: the growth of the tools before it in its row (to its
    // left) and in its column (below it).
    let press_shift = |i: usize| {
        let (row, col) = (i / cols, i % cols);
        let dx: f32 = (0..col).filter_map(|c| press.get(row * cols + c)).map(|d| d.0).sum();
        let dy: f32 = (0..row).filter_map(|r| press.get(r * cols + col)).map(|d| d.1).sum();
        (dx, dy)
    };

    // Each tool springs to its slot, one after another: the far end leads when folding up and
    // the `+` end leads when unfolding.
    let folding_up = rows > 1;
    let slots: Vec<(f32, f32)> = (0..n)
        .map(|i| {
            let (x, y) = tool_slot(i, cols);
            let order = if folding_up { n - 1 - i } else { i };
            let motion = tool_motion.clone().delay(Duration::from_millis(28 * order as u64));
            let x = transition(SharedString::from(format!("composer-tool-x-{i}")), x, motion.clone(), window, cx);
            let y = transition(SharedString::from(format!("composer-tool-y-{i}")), y, motion, window, cx);
            let (dx, dy) = press_shift(i);
            (x + dx, y + dy)
        })
        .collect();
    let size_of = |i: usize| {
        let (dw, dh) = press.get(i).copied().unwrap_or((0.0, 0.0));
        (TOOL_SLOT + dw, TOOL_SLOT + dh)
    };
    // The bar never cuts off a tool still on its way: it is at least as big as the tools are now.
    let bar_h = slots.iter().enumerate().fold(bar_h, |h, (i, &(_, y))| h.max(y + size_of(i).1));
    let tools_w = slots.iter().enumerate().fold(tools_w, |w, (i, &(x, _))| w.max(x + size_of(i).0));
    let mut tool_layer = div().relative().flex_shrink_0().w(px(tools_w)).h(px(bar_h));
    for (i, (tool, (x, y))) in tools.into_iter().zip(slots).enumerate() {
        let (w, h) = size_of(i);
        let (dw, dh) = press.get(i).copied().unwrap_or((0.0, 0.0));
        let probe = app.composer_tool_probes.get(i).cloned().unwrap_or_default();
        tool_layer = tool_layer.child(
            div()
                .absolute()
                .left(px(x))
                .bottom(px(y))
                .w(px(w))
                .h(px(h))
                .flex()
                .items_center()
                .justify_center()
                .child(tool.press_group(probe, dw, dh)),
        );
    }

    // The style chip: inline and centred with the emoji button while the tools are in one row;
    // once they fold (the composer is expanded), it stands up above the emoji button, turned a
    // quarter turn, so the text keeps the whole width.
    let float_t = transition(
        "composer-chip-float",
        if rows > 1 { 1.0f32 } else { 0.0 },
        Transition::new(BAR_SPRING.duration()).ease(BAR_SPRING.ease()),
        window,
        cx,
    );
    let inline_t = (1.0 - float_t).clamp(0.0, 1.0);
    let direction_t = transition(
        "composer-direction-in",
        if has_direction { 1.0f32 } else { 0.0 },
        Transition::new(BAR_SPRING.duration()).ease(BAR_SPRING.ease()),
        window,
        cx,
    )
    .max(0.0);
    // Beside the emoji button in one row, above it once the tools fold; it moves from one place
    // to the other as the style chip does.
    let direction_at = |id: &'static str, t: f32, upright: bool, cx: &App| {
        let extent = px((DIRECTION_BUTTON + if upright { UPRIGHT_CHIP_GAP } else { 0.0 }) * t);
        div()
            .flex()
            .flex_shrink_0()
            .justify_center()
            .overflow_hidden()
            .opacity(t.min(1.0))
            .map(|d| if upright { d.h(extent).items_start() } else { d.w(extent).items_center() })
            .children(crate::smart_input::direction_button(id, &app.composer_state, cx))
    };
    let inline_direction = (direction_t * inline_t > 0.001)
        .then(|| direction_at("composer-direction", direction_t * inline_t, false, cx));
    let upright_direction = (direction_t * float_t > 0.001)
        .then(|| direction_at("composer-direction-upright", direction_t * float_t, true, cx));
    // Clicking the active style chip clears forced styling (returning to default Auto/unstyled
    // so the chip disappears); the sparkle toolbar button remains dedicated to cycling styles.
    fn clear_style(cx: &mut Context<HushpeerApp>) -> impl Fn(&ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(|this, _: &ClickEvent, window, cx| {
            this.composer_fx = ComposerFxMode::Auto;
            this.composer_state.update(cx, |input, cx| input.focus(window, cx));
            cx.notify();
        })
    }
    let (ic_im, ic_state) = frame_pace::sample_interactive("composer-fx-clear", window, cx);
    let inline_chip = frame_pace::bind_interactive(
        div()
            .id("composer-fx-clear")
            .flex()
            .flex_shrink_0()
            .items_center()
            .justify_center()
            .h(px(28.0))
            .px(px(10.0))
            .rounded(px(ic_im.morph_radius(14.0, 8.0)))
            .bg(blend(
                color(ColorRole::PRIMARY_CONTAINER),
                color(ColorRole::ON_PRIMARY_CONTAINER),
                ic_im.state_layer_alpha(),
            ))
            .text_color(color(ColorRole::ON_PRIMARY_CONTAINER))
            .text_size(px(CHIP_TEXT))
            .font_weight(FontWeight::BOLD)
            .whitespace_nowrap()
            .cursor_pointer()
            .child(chip_label),
        ic_state,
    )
    .on_click(clear_style(cx));
    // Upright: it grows up out of the emoji button on the bar's spring (overshooting a little),
    // its label turned to read from top to bottom.
    let upright_chip = {
        let ink = color(ColorRole::ON_PRIMARY);
        let label = upright_label(chip_label, chip_len, ink, window.scale_factor());
        let grow = float_t.max(0.0);
        let (uc_im, uc_state) = frame_pace::sample_interactive("composer-fx-upright", window, cx);
        div()
            .flex_shrink_0()
            .w(px(UPRIGHT_CHIP_W))
            .h(px(chip_len * grow))
            .mb(px(UPRIGHT_CHIP_GAP * grow.min(1.0)))
            .opacity(grow.min(1.0))
            .child(
                frame_pace::bind_interactive(
                    div()
                        .id("composer-fx-upright")
                        .absolute()
                        .bottom_0()
                        .w(px(UPRIGHT_CHIP_W))
                        .h(px(chip_len))
                        .rounded(px(uc_im.morph_radius(14.0, 8.0)))
                        .bg(blend(
                            color(ColorRole::PRIMARY),
                            color(ColorRole::ON_PRIMARY),
                            uc_im.state_layer_alpha(),
                        ))
                        .shadow(elevation::level(1))
                        .cursor_pointer()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(img(label).w(px(UPRIGHT_CHIP_W)).h(px(chip_len))),
                    uc_state,
                )
                .on_click(clear_style(cx)),
            )
            .relative()
    };

    // The first line always starts cleanly from the pill's top padding (zero wasted space above
    // when the pill grows taller for folded tools), while the emoji button and upright style chip
    // stay anchored at the bottom-right corner.
    let nested_input_pill = div()
        .flex()
        .flex_shrink_0()
        .items_stretch()
        .w(px(pill_w))
        .h(px(bar_h))
        .overflow_hidden()
        .pl(px(16.0))
        .pr(px(4.0))
        .py(px(4.0))
        .gap(px(6.0))
        .rounded(px(24.0))
        .bg(color(ColorRole::SURFACE))
        .border_1()
        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.35))
        // Forward wheel/trackpad scrolling anywhere inside the input pill padding directly
        // into the multiline text box and prevent scroll from leaking into the chat behind it.
        .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
            cx.stop_propagation();
            this.composer_state.update(cx, |input, cx| {
                input.scroll_by_wheel(e.delta, cx);
            });
        }))
        .child(
            div()
                .flex()
                .flex_col()
                .justify_start()
                .flex_1()
                .min_w_0()
                .h_full()
                .py(px(9.5))
                .cursor(CursorStyle::IBeam)
                .text_color(color(ColorRole::ON_SURFACE))
                .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| {
                    this.composer_state.update(cx, |input, cx| input.focus(window, cx));
                }))
                .child(app.composer_state.clone()),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_shrink_0()
                .h_full()
                .justify_end()
                .items_center()
                .when(has_style && float_t > 0.001, |d| d.child(upright_chip))
                .children(upright_direction)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .when(has_style && inline_t > 0.001, |d| {
                            // Collapses smoothly (width and fade) as the chip stands up.
                            d.child(
                                div()
                                    .flex()
                                    .overflow_hidden()
                                    .max_w(px(120.0 * inline_t))
                                    .pr(px(6.0 * inline_t))
                                    .opacity(inline_t)
                                    .child(inline_chip),
                            )
                        })
                        .children(inline_direction)
                        .child(emoji_btn),
                ),
        );

    let action_fab = if is_editing {
        Fab::new("tb-save-edit-fab", Symbol::CHECK, "Save edited message")
            .color(if can_send {
                FabColor::Primary
            } else {
                FabColor::SecondaryContainer
            })
            .on_click(cx.listener(|this, _, window, cx| {
                this.send_current_message(window, cx);
            }))
    } else if can_send {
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

    // A floating toolbar (Material 3 Expressive, vibrant): `Toolbar`'s 64 dp minimum height,
    // 8 dp padding, 4 dp item gap and 8 dp gap to the FAB, with a height that springs to each
    // new line of the input.
    div()
        .flex()
        .items_end()
        .gap(px(8.0))
        .child(
            div()
                .id("chat-floating-toolbar")
                .flex()
                .flex_shrink_0()
                .items_end()
                .p(px(8.0))
                .gap(px(TOOL_GAP))
                .bg(color(ColorRole::PRIMARY_CONTAINER))
                .rounded(px(32.0))
                .shadow(elevation::level(3))
                .child(tool_layer)
                .child(nested_input_pill),
        )
        .child(div().pb(px(4.0)).child(action_fab))
        .into_any_element()
}

/// The style chip's text size, the upright chip's width, the gap below what stands above the
/// emoji button, the chip's padding at each end of its label, and the emoji button's size.
const CHIP_TEXT: f32 = 11.0;
const UPRIGHT_CHIP_W: f32 = 22.0;
const UPRIGHT_CHIP_GAP: f32 = 4.0;
const UPRIGHT_CHIP_PAD: f32 = 10.0;
const EMOJI_BUTTON: f32 = 40.0;
/// The button for the writing direction (`smart_input::direction_button`).
const DIRECTION_BUTTON: f32 = 32.0;

/// The upright chip's length: its label's width in the chip's bold text, plus padding.
fn upright_chip_length(label: &'static str, window: &mut Window) -> f32 {
    thread_local! {
        static WIDTHS: std::cell::RefCell<Vec<(&'static str, f32)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    if let Some(w) = WIDTHS.with(|c| c.borrow().iter().find(|(l, _)| *l == label).map(|e| e.1)) {
        return w;
    }
    let mut font = window.text_style().font();
    font.weight = FontWeight::BOLD;
    let run = TextRun { len: label.len(), font, color: gpui::black(), background_color: None, underline: None, strikethrough: None };
    let width = f32::from(window.text_system().shape_line(label.into(), px(CHIP_TEXT), &[run], None).width);
    let length = (width + 2.0 * UPRIGHT_CHIP_PAD).ceil();
    WIDTHS.with(|c| c.borrow_mut().push((label, length)));
    length
}

/// `label` turned a quarter turn clockwise (reading top to bottom) in a `UPRIGHT_CHIP_W` by
/// `length` box, as an SVG drawn at the window's `scale` so it is as sharp as upright text.
/// GPUI cannot rotate text; its SVG renderer draws `<text>` with the system's fonts, and the
/// label is stretched to its measured width so it sits exactly in the chip.
fn upright_label(label: &'static str, length: f32, ink: Rgba, scale: f32) -> std::sync::Arc<Image> {
    type Key = (&'static str, u32, u32, u32);
    thread_local! {
        static LABELS: std::cell::RefCell<Vec<(Key, std::sync::Arc<Image>)>> = const { std::cell::RefCell::new(Vec::new()) };
    }
    let rgba = ink;
    let to_u8 = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u32;
    let packed = to_u8(rgba.r) << 24 | to_u8(rgba.g) << 16 | to_u8(rgba.b) << 8 | to_u8(rgba.a);
    let key: Key = (label, packed, length.to_bits(), scale.to_bits());
    if let Some(image) = LABELS.with(|c| c.borrow().iter().find(|(k, _)| *k == key).map(|e| e.1.clone())) {
        return image;
    }
    let (w, h) = (UPRIGHT_CHIP_W * scale, length * scale);
    let text_len = (length - 2.0 * UPRIGHT_CHIP_PAD) * scale;
    let escaped: String = label
        .chars()
        .map(|c| match c {
            '&' => "&amp;".to_string(),
            '<' => "&lt;".to_string(),
            '>' => "&gt;".to_string(),
            c => c.to_string(),
        })
        .collect();
    let svg = format!(
        concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}">"#,
            r#"<text transform="translate({cx} {cy}) rotate(90)" text-anchor="middle" dy="0.36em" "#,
            r#"textLength="{tl}" lengthAdjust="spacingAndGlyphs" "#,
            r#"font-family="Segoe UI, SF Pro Text, Helvetica Neue, IBM Plex Sans, Noto Sans, DejaVu Sans, sans-serif" "#,
            r##"font-size="{fs}" font-weight="700" fill="#{rgb:06x}" fill-opacity="{a}">{t}</text></svg>"##
        ),
        w = w,
        h = h,
        cx = w / 2.0,
        cy = h / 2.0,
        tl = text_len,
        fs = CHIP_TEXT * scale,
        rgb = packed >> 8,
        a = rgba.a,
        t = escaped,
    );
    let image = std::sync::Arc::new(Image::from_bytes(ImageFormat::Svg, svg.into_bytes()));
    LABELS.with(|c| {
        let mut c = c.borrow_mut();
        // A label per style, theme and scale; a handful at most.
        if c.len() > 64 {
            c.clear();
        }
        c.push((key, image.clone()));
    });
    image
}

/// How much a held tool grows, as a fraction of its pill (`ToolbarButtonGroup`'s default).
const PRESS_RATIO: f32 = 0.26;

/// One tool slot of the composer's floating toolbar, and the gap between slots.
const TOOL_SLOT: f32 = 48.0;
const TOOL_GAP: f32 = 4.0;
/// The composer input's line height and the pill's vertical padding around its text
/// (`SmartInput` renders at 15/21 px; the pill adds 4 + 4 px, the text 9.5 + 9.5 px).
const LINE_H: f32 = 21.0;
const PILL_CHROME_V: f32 = 27.0;
/// Text lines at which the tools fold into two rows, and into one column.
const GRID_LINES: usize = 3;
const COLUMN_LINES: usize = 6;
/// Lines the input shows before it scrolls, when the tools do not make the bar taller.
const BASE_MAX_LINES: usize = 6;
/// Expressive springs (Material 3 Expressive spatial springs, a little bouncier): tools moving
/// between layouts, and the bar's height at each new line.
const TOOL_SPRING: Spring = Spring {
    damping: 0.62,
    stiffness: 480.0,
};
const BAR_SPRING: Spring = Spring {
    damping: 0.58,
    stiffness: 700.0,
};

/// Columns used by `n` tools arranged in `rows` rows.
fn tool_cols(n: usize, rows: usize) -> usize {
    n.max(1).div_ceil(rows.max(1)).max(1)
}

/// The tool layouts that fold (more than one row), tallest first: a column, then two rows.
fn tool_row_candidates(n: usize) -> Vec<usize> {
    let mut rows = Vec::new();
    if n >= 2 {
        rows.push(n);
    }
    if n >= 3 {
        rows.push(2);
    }
    rows
}

/// Rows the tools take: the tallest candidate whose input would have enough lines at its own
/// width (one line fewer to stay in a layout already shown, so the layout cannot flicker at a
/// boundary). `lines_at(cols)` is the input's line count with the tools in `cols` columns.
fn choose_tool_rows(n: usize, current: usize, lines_at: &dyn Fn(usize) -> Option<usize>) -> usize {
    for rows in tool_row_candidates(n) {
        let mut need = if rows <= 2 { GRID_LINES } else { COLUMN_LINES };
        if current >= rows {
            need -= 1;
        }
        match lines_at(tool_cols(n, rows)) {
            Some(lines) if lines >= need => return rows,
            Some(_) => {}
            // Not measured yet: keep what is shown.
            None => return current.clamp(1, n.max(1)),
        }
    }
    1
}

/// Position of tool `i` with the tools in `cols` columns: left, and up from the bottom. The
/// first tool stays in the bottom-left corner; the others fill rows upwards.
fn tool_slot(i: usize, cols: usize) -> (f32, f32) {
    let cols = cols.max(1);
    let step = TOOL_SLOT + TOOL_GAP;
    ((i % cols) as f32 * step, (i / cols) as f32 * step)
}

/// Width and height of `n` tools arranged in `rows` rows.
fn tools_extent(n: usize, rows: usize) -> (f32, f32) {
    let cols = tool_cols(n, rows);
    let rows = n.max(1).div_ceil(cols);
    let span = |k: usize| k as f32 * TOOL_SLOT + k.saturating_sub(1) as f32 * TOOL_GAP;
    (span(cols), span(rows))
}

/// Lines the input shows before it scrolls when the tools are `tools_h` tall: a column of
/// tools makes the bar taller, and the input uses that height.
fn visible_line_limit(tools_h: f32) -> usize {
    let fit = ((tools_h - PILL_CHROME_V) / LINE_H).floor().max(0.0) as usize;
    fit.max(BASE_MAX_LINES)
}

/// Sentinel base angle activating the DirectX 11 HLSL Google Rambler wave-blur + halftone
/// fragment shader in `vendor/gpui-pre-windows/src/shaders.hlsl`.
#[cfg(target_os = "windows")]
const RAMBLER_SHADER_ANGLE_BASE: f32 = -10000.0;

#[cfg(target_os = "windows")]
fn rambler_shader_bg(voice: crate::mic_meter::MicVoiceFrame, style_mode: f32) -> Background {
    let primary = color(ColorRole::PRIMARY);
    let tertiary = color(ColorRole::TERTIARY);
    linear_gradient(
        RAMBLER_SHADER_ANGLE_BASE - voice.phase_time.max(0.0),
        linear_color_stop(
            primary.opacity(voice.band_low.clamp(0.0, 1.0)),
            voice.level.clamp(0.0, 1.0),
        ),
        linear_color_stop(
            tertiary.opacity(voice.band_high.clamp(0.0, 1.0)),
            style_mode,
        ),
    )
}

/// Hardware-accelerated Google "Rambler" wave-blur + diagonal halftone GPU shader background.
/// On Windows, runs a real DirectX 11 (`ps_4_1`) per-pixel fragment shader driven live by
/// 3-band microphone audio (`level`, `band_low`, `band_high`) with 9-tap spatial Gaussian wave
/// blur, smooth optical vertical falloff, bottom-arc glow, and a 45-degree halftone mesh.
fn render_rambler_wave_layer(voice: crate::mic_meter::MicVoiceFrame, is_dark: bool) -> AnyElement {
    #[cfg(target_os = "windows")]
    {
        let style_mode = if is_dark { 0.0 } else { 1.0 };
        return div()
            .size_full()
            .rounded_full()
            .bg(rambler_shader_bg(voice, style_mode))
            .into_any_element();
    }

    #[cfg(not(target_os = "windows"))]
    {
        let primary = color(ColorRole::PRIMARY);
        let glow_white: Rgba = rgb(0xffffff).into();
        let base_bg = if is_dark {
            blend(rgb(0x090a0c).into(), color(ColorRole::PRIMARY_CONTAINER), 0.10)
        } else {
            blend(rgb(0xf4f7f5).into(), primary, 0.08)
        };
        let energy = (0.28 + voice.level * 0.72).clamp(0.0, 1.0);
        div()
            .size_full()
            .rounded_full()
            .bg(linear_gradient(
                0.0,
                linear_color_stop(blend(glow_white, primary, 0.25).opacity(0.92 * energy), 0.0),
                linear_color_stop(base_bg, 0.78),
            ))
            .into_any_element()
    }
}

fn render_voice_recording_toolbar(
    rec: &VoiceRecordingState,
    pane_w: f32,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let elapsed_ms = rec.elapsed_ms();
    let voice = rec.live_voice_frame();
    // Stay display-Hz native while recording, and smoothly glide down to calm when paused.
    if !rec.paused || voice.level > 0.004 || voice.band_low > 0.004 || voice.band_high > 0.004 {
        frame_pace::request_vsync_frame(window, cx);
    }
    let mins = elapsed_ms / 60_000;
    let secs = (elapsed_ms / 1000) % 60;
    let tenths = (elapsed_ms / 100) % 10;
    let time_label = format!("{mins}:{secs:02}.{tenths}");

    let wave_pill_w = (pane_w - 36.0 - 224.0).clamp(220.0, 480.0);
    let spatial = motion::curve(MotionToken::FastSpatial);
    let surface = color(ColorRole::SURFACE);
    let is_dark = (surface.r * 0.2126 + surface.g * 0.7152 + surface.b * 0.0722) < 0.45;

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
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .size(px(13.0))
        .when(!paused, |d| {
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded_full()
                    .bg(color(ColorRole::ERROR).opacity(0.36))
                    .with_animation(
                        "vr-rec-halo",
                        Animation::new(Duration::from_millis(1050)).repeat(),
                        |el, t| {
                            let s = (t * std::f32::consts::TAU).sin().abs();
                            el.opacity(0.18 + 0.48 * s)
                        },
                    ),
            )
        })
        .child(
            div()
                .size(px(8.0))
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
                            el.opacity(0.45 + 0.55 * s)
                        }
                    },
                ),
        );

    let hud_pill_tint: Rgba = if is_dark {
        rgba(0x1e20246e).into()
    } else {
        rgba(0xf4f6fa80).into()
    };
    let hud_time_fg: Rgba = if is_dark {
        rgb(0xf7f9fa).into()
    } else {
        color(ColorRole::ON_SURFACE)
    };
    let hud_blur_bg = crate::backdrop_blur_bg(hud_pill_tint, 15.0, window.scale_factor());

    let waveform_capsule = div()
        .relative()
        .flex()
        .items_center()
        .w(px(wave_pill_w))
        .h(px(56.0))
        .rounded_full()
        .overflow_hidden()
        // Full-bleed live mic-reactive DirectX 11 HLSL Google Rambler wave-blur shader
        .child(
            div()
                .absolute()
                .inset_0()
                .child(render_rambler_wave_layer(voice, is_dark)),
        )
        // Vertically centered strokeless Google frosted backdrop-blur timer chip
        .child(
            div()
                .relative()
                .flex()
                .items_center()
                .h_full()
                .px(px(14.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.5))
                        .px(px(10.5))
                        .py(px(4.5))
                        .rounded_full()
                        .bg(hud_blur_bg)
                        .child(rec_dot)
                        .child(
                            div()
                                .text_size(px(12.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(hud_time_fg)
                                .child(time_label),
                        ),
                ),
        );

    #[cfg(target_os = "windows")]
    let waveform_pill = {
        div()
            .relative()
            .flex()
            .items_center()
            .justify_center()
            // Live mic-synced outer atmospheric Gaussian bloom strictly along the glowing lower arc
            .child(
                div()
                    .absolute()
                    .left(px(-9.0))
                    .right(px(-9.0))
                    .top(px(-4.0))
                    .bottom(px(-8.0))
                    .bg(rambler_shader_bg(voice, 2.0)),
            )
            .child(waveform_capsule)
    };

    #[cfg(not(target_os = "windows"))]
    let waveform_pill = waveform_capsule;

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
    id: impl Into<ElementId> + Clone,
    symbol: Symbol,
    title: &'static str,
    subtitle: &'static str,
    bg_role: ColorRole,
    fg_role: ColorRole,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> Stateful<Div> {
    let eid: ElementId = id.into();
    let (im, im_state) = frame_pace::sample_interactive(eid.clone(), window, cx);
    let mix = im.blend_factor();
    let tile_bg = blend(
        color(ColorRole::SURFACE_CONTAINER),
        color(ColorRole::SECONDARY_CONTAINER),
        mix,
    );
    let tile_bd = blend(
        color(ColorRole::OUTLINE_VARIANT).opacity(0.38),
        color(ColorRole::PRIMARY).opacity(0.5),
        mix,
    );
    frame_pace::bind_interactive(
        div()
            .id(eid)
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .w_full()
            .min_w_0()
            .gap(px(7.0))
            .px(px(8.0))
            .py(px(12.0))
            .rounded(px(im.morph_radius(18.0, 12.0)))
            .bg(tile_bg)
            .border_1()
            .border_color(tile_bd)
            .cursor_pointer()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(42.0))
                    .rounded(px(im.morph_radius(14.0, 10.0)))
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
            ),
        im_state,
    )
}

// ============================================================================
// Analytic Disk ∩ Rounded-Rect Intersection Path for Smooth Circular Reveals
// ============================================================================

const GEO_EPS: f64 = 1e-6;
type GeoXY = [f64; 2];

#[derive(Clone, Copy)]
enum GeoEdge {
    Line {
        start: GeoXY,
        end: GeoXY,
    },
    Arc {
        center: GeoXY,
        radius: f64,
        start: f64,
        sweep: f64,
    },
}

#[inline]
fn geo_dist(a: GeoXY, b: GeoXY) -> f64 {
    (a[0] - b[0]).hypot(a[1] - b[1])
}

impl GeoEdge {
    fn at(self, t: f64) -> GeoXY {
        match self {
            Self::Line { start, end } => [
                start[0] + (end[0] - start[0]) * t,
                start[1] + (end[1] - start[1]) * t,
            ],
            Self::Arc {
                center,
                radius,
                start,
                sweep,
            } => {
                let ang = start + sweep * t;
                [center[0] + radius * ang.cos(), center[1] + radius * ang.sin()]
            }
        }
    }

    fn param(self, p: GeoXY) -> Option<f64> {
        let t = match self {
            Self::Line { start, end } => {
                let dx = end[0] - start[0];
                let dy = end[1] - start[1];
                let l2 = dx * dx + dy * dy;
                if l2 <= GEO_EPS * GEO_EPS {
                    return None;
                }
                ((p[0] - start[0]) * dx + (p[1] - start[1]) * dy) / l2
            }
            Self::Arc {
                center,
                start,
                sweep,
                ..
            } => {
                let ang = (p[1] - center[1]).atan2(p[0] - center[0]);
                let mut delta = (ang - start).rem_euclid(TAU);
                if TAU - delta < GEO_EPS {
                    delta = 0.0;
                }
                delta / sweep
            }
        };
        (-GEO_EPS..=1.0 + GEO_EPS)
            .contains(&t)
            .then_some(t.clamp(0.0, 1.0))
    }

    fn slice(self, from: f64, to: f64) -> Self {
        match self {
            Self::Line { .. } => Self::Line {
                start: self.at(from),
                end: self.at(to),
            },
            Self::Arc {
                center,
                radius,
                start,
                sweep,
            } => Self::Arc {
                center,
                radius,
                start: start + sweep * from,
                sweep: sweep * (to - from),
            },
        }
    }
}

struct RoundedBox {
    left: f64,
    top: f64,
    right: f64,
    bottom: f64,
    radii: [f64; 4], // top-right, bottom-right, bottom-left, top-left
}

impl RoundedBox {
    fn radius_at(&self, p: GeoXY) -> f64 {
        let right = p[0] >= (self.left + self.right) * 0.5;
        let bottom = p[1] >= (self.top + self.bottom) * 0.5;
        self.radii[match (right, bottom) {
            (true, false) => 0,
            (true, true) => 1,
            (false, true) => 2,
            (false, false) => 3,
        }]
    }

    fn signed_dist(&self, p: GeoXY) -> f64 {
        let r = self.radius_at(p);
        let x = (p[0] - (self.left + self.right) * 0.5).abs()
            - (self.right - self.left) * 0.5
            + r;
        let y = (p[1] - (self.top + self.bottom) * 0.5).abs()
            - (self.bottom - self.top) * 0.5
            + r;
        x.max(0.0).hypot(y.max(0.0)) + x.max(y).min(0.0) - r
    }

    fn edges(&self) -> Vec<GeoEdge> {
        let [tr, br, bl, tl] = self.radii;
        let corners = [
            [self.right - tr, self.top + tr],
            [self.right - br, self.bottom - br],
            [self.left + bl, self.bottom - bl],
            [self.left + tl, self.top + tl],
        ];
        let mut out = Vec::with_capacity(8);
        for i in 0..4 {
            let arc = GeoEdge::Arc {
                center: corners[i],
                radius: self.radii[i],
                start: (i as f64 - 1.0) * FRAC_PI_2,
                sweep: FRAC_PI_2,
            };
            let prev = GeoEdge::Arc {
                center: corners[(i + 3) % 4],
                radius: self.radii[(i + 3) % 4],
                start: (i as f64 - 2.0) * FRAC_PI_2,
                sweep: FRAC_PI_2,
            };
            let line = GeoEdge::Line {
                start: prev.at(1.0),
                end: arc.at(0.0),
            };
            if geo_dist(line.at(0.0), line.at(1.0)) > GEO_EPS {
                out.push(line);
            }
            if self.radii[i] > GEO_EPS {
                out.push(arc);
            }
        }
        out
    }
}

fn edge_circle_hits(edge: GeoEdge, c: GeoXY, r: f64) -> Vec<GeoXY> {
    match edge {
        GeoEdge::Line { start, end } => {
            let d = [end[0] - start[0], end[1] - start[1]];
            let f = [start[0] - c[0], start[1] - c[1]];
            let a = d[0] * d[0] + d[1] * d[1];
            if a <= GEO_EPS * GEO_EPS {
                return vec![];
            }
            let b = f[0] * d[0] + f[1] * d[1];
            let cc = f[0] * f[0] + f[1] * f[1] - r * r;
            let disc = b * b - a * cc;
            if disc < 0.0 {
                return vec![];
            }
            let sq = disc.sqrt();
            [(-b - sq) / a, (-b + sq) / a]
                .into_iter()
                .filter(|t| (0.0..=1.0).contains(t))
                .map(|t| edge.at(t))
                .collect()
        }
        GeoEdge::Arc {
            center: other,
            radius: r2,
            ..
        } => {
            let d = geo_dist(c, other);
            if d <= GEO_EPS || d > r + r2 || d < (r - r2).abs() {
                return vec![];
            }
            let along = (r * r - r2 * r2 + d * d) / (2.0 * d);
            let h = (r * r - along * along).max(0.0).sqrt();
            let u = [(other[0] - c[0]) / d, (other[1] - c[1]) / d];
            let base = [c[0] + along * u[0], c[1] + along * u[1]];
            [-1.0, 1.0]
                .into_iter()
                .map(|s| [base[0] - s * h * u[1], base[1] + s * h * u[0]])
                .filter(|p| edge.param(*p).is_some())
                .collect()
        }
    }
}

fn intersect_circle_rounded_rect(
    bounds: Bounds<Pixels>,
    corners: Corners<Pixels>,
    center: Point<Pixels>,
    radius: Pixels,
) -> Option<Path> {
    let [left, top, width, height, cx, cy, r] = [
        bounds.origin.x,
        bounds.origin.y,
        bounds.size.width,
        bounds.size.height,
        center.x,
        center.y,
        radius,
    ]
    .map(|v| f64::from(f32::from(v)));
    if ![left, top, width, height, cx, cy, r]
        .into_iter()
        .all(f64::is_finite)
        || width <= 0.0
        || height <= 0.0
        || r <= 0.0
    {
        return None;
    }
    let clamped = corners
        .map(|cr| (*cr).max(px(0.0)))
        .clamp_radii_for_quad_size(bounds.size);
    let rbox = RoundedBox {
        left,
        top,
        right: left + width,
        bottom: top + height,
        radii: [
            clamped.top_right,
            clamped.bottom_right,
            clamped.bottom_left,
            clamped.top_left,
        ]
        .map(|cr| f64::from(f32::from(cr))),
    };
    let c = [cx, cy];
    if rbox.signed_dist(c) >= r {
        return None;
    }

    let mut pieces = Vec::new();
    let mut hits = Vec::new();
    for edge in rbox.edges() {
        let isects = edge_circle_hits(edge, c, r);
        let mut cuts: Vec<f64> = isects.iter().filter_map(|p| edge.param(*p)).collect();
        cuts.extend([0.0, 1.0]);
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < GEO_EPS);
        for w in cuts.windows(2) {
            if w[1] - w[0] > GEO_EPS && geo_dist(edge.at((w[0] + w[1]) * 0.5), c) <= r + GEO_EPS {
                pieces.push(edge.slice(w[0], w[1]));
            }
        }
        hits.extend(isects);
    }

    for q in 0..4 {
        let edge = GeoEdge::Arc {
            center: c,
            radius: r,
            start: q as f64 * FRAC_PI_2,
            sweep: FRAC_PI_2,
        };
        let mut cuts: Vec<f64> = hits.iter().filter_map(|p| edge.param(*p)).collect();
        cuts.extend([0.0, 1.0]);
        cuts.sort_by(f64::total_cmp);
        cuts.dedup_by(|a, b| (*a - *b).abs() < GEO_EPS);
        for w in cuts.windows(2) {
            if w[1] - w[0] > GEO_EPS && rbox.signed_dist(edge.at((w[0] + w[1]) * 0.5)) < -GEO_EPS {
                pieces.push(edge.slice(w[0], w[1]));
            }
        }
    }

    if pieces.is_empty() {
        return None;
    }

    let avg = pieces
        .iter()
        .map(|e| e.at(0.5))
        .fold([0.0, 0.0], |a, p| [a[0] + p[0], a[1] + p[1]])
        .map(|v| v / pieces.len() as f64);
    pieces.sort_by(|a, b| {
        let ang = |e: &GeoEdge| {
            let p = e.at(0.5);
            (p[1] - avg[1]).atan2(p[0] - avg[0])
        };
        ang(a).total_cmp(&ang(b))
    });

    let to_pt = |p: GeoXY| point(px(p[0] as f32), px(p[1] as f32));
    let mut builder = PathBuilder::fill();
    builder.move_to(to_pt(pieces[0].at(0.0)));
    for piece in pieces {
        match piece {
            GeoEdge::Line { end, .. } => builder.line_to(to_pt(end)),
            GeoEdge::Arc {
                center,
                radius,
                start,
                sweep,
            } => {
                let steps = (sweep / (std::f64::consts::PI / 24.0))
                    .ceil()
                    .max(1.0) as usize;
                let step = sweep / steps as f64;
                let reach = radius / (step * 0.5).cos();
                for i in 0..steps {
                    let mid = start + step * (i as f64 + 0.5);
                    let ctrl = [center[0] + reach * mid.cos(), center[1] + reach * mid.sin()];
                    builder.curve_to(
                        to_pt(piece.at((i + 1) as f64 / steps as f64)),
                        to_pt(ctrl),
                    );
                }
            }
        }
    }
    builder.close();
    builder.build().ok()
}

#[cfg(test)]
mod toolbar_layout_tests {
    use super::{
        COLUMN_LINES, GRID_LINES, LINE_H, PILL_CHROME_V, TOOL_GAP, TOOL_SLOT, choose_tool_rows, tool_cols,
        tool_slot, tools_extent, visible_line_limit,
    };

    /// `lines_at` for text that wraps to `lines(cols)` lines with the tools in `cols` columns.
    fn rows_for(n: usize, current: usize, lines: impl Fn(usize) -> usize) -> usize {
        choose_tool_rows(n, current, &|cols| Some(lines(cols)))
    }

    #[test]
    fn tools_fold_into_a_grid_then_a_column_as_the_text_grows() {
        assert_eq!(rows_for(4, 1, |_| 1), 1);
        assert_eq!(rows_for(4, 1, |_| GRID_LINES - 1), 1);
        assert_eq!(rows_for(4, 1, |_| GRID_LINES), 2);
        assert_eq!(rows_for(4, 2, |_| COLUMN_LINES - 1), 2);
        assert_eq!(rows_for(4, 2, |_| COLUMN_LINES), 4);
        // Two tools: their only folded layout is a column, two slots tall like the grid.
        assert_eq!(rows_for(2, 1, |_| GRID_LINES), 2);
        // One tool never moves.
        assert_eq!(rows_for(1, 1, |_| 50), 1);
    }

    #[test]
    fn a_layout_is_judged_at_its_own_width_and_does_not_flicker() {
        // Three lines in a row, but two once the grid frees width: stay in a row.
        assert_eq!(rows_for(4, 1, |cols| if cols == 4 { 3 } else { 2 }), 1);
        // Shown layouts keep one line of slack, so a boundary case does not alternate.
        assert_eq!(rows_for(4, 2, |_| GRID_LINES - 1), 2);
        assert_eq!(rows_for(4, 2, |_| GRID_LINES - 2), 1);
        assert_eq!(rows_for(4, 4, |_| COLUMN_LINES - 1), 4);
        assert_eq!(rows_for(4, 4, |cols| if cols == 1 { COLUMN_LINES - 2 } else { COLUMN_LINES }), 2);
        // Not measured yet: keep what is shown.
        assert_eq!(choose_tool_rows(4, 2, &|_| None), 2);
    }

    #[test]
    fn slots_fill_upwards_from_the_bottom_left() {
        let step = TOOL_SLOT + TOOL_GAP;
        assert_eq!(tool_slot(0, 4), (0.0, 0.0));
        assert_eq!(tool_slot(3, 4), (3.0 * step, 0.0));
        assert_eq!(tool_slot(2, 2), (0.0, step));
        assert_eq!(tool_slot(3, 1), (0.0, 3.0 * step));
        assert_eq!(tool_cols(3, 2), 2);
        assert_eq!(tools_extent(4, 1), (4.0 * TOOL_SLOT + 3.0 * TOOL_GAP, TOOL_SLOT));
        assert_eq!(tools_extent(3, 2), (2.0 * TOOL_SLOT + TOOL_GAP, 2.0 * TOOL_SLOT + TOOL_GAP));
        assert_eq!(tools_extent(4, 4), (TOOL_SLOT, 4.0 * TOOL_SLOT + 3.0 * TOOL_GAP));
    }

    #[test]
    fn a_held_tool_grows_across_its_row_and_along_its_column() {
        use gpui_kit_material::components::toolbar_grid_deltas;
        let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
        // Row of four: as the kit's ToolbarButtonGroup (40 dp pill, ratio 0.26).
        let row = toolbar_grid_deltas(4, 4, Some(1), super::PRESS_RATIO);
        assert!(close(row[1].0, 10.4) && close(row[0].0, -5.2) && close(row[2].0, -5.2));
        assert!(row.iter().all(|d| d.1 == 0.0) && row[3] == (0.0, 0.0));
        // Column of four: the same morph in height.
        let column = toolbar_grid_deltas(4, 1, Some(3), super::PRESS_RATIO);
        assert!(close(column[3].1, 10.4) && close(column[2].1, -10.4));
        assert!(column.iter().all(|d| d.0 == 0.0));
        // Grid: both ways; every row and column keeps its length; the diagonal tool stays.
        let grid = toolbar_grid_deltas(4, 2, Some(0), super::PRESS_RATIO);
        assert!(close(grid[0].0 + grid[1].0, 0.0) && close(grid[0].1 + grid[2].1, 0.0));
        assert!(grid[0].0 > 0.0 && grid[0].1 > 0.0 && grid[3] == (0.0, 0.0));
        assert!(toolbar_grid_deltas(4, 2, None, super::PRESS_RATIO).iter().all(|d| *d == (0.0, 0.0)));
    }

    #[test]
    fn a_column_of_tools_lets_the_input_show_more_lines() {
        assert_eq!(visible_line_limit(TOOL_SLOT), 6);
        let (_, column) = tools_extent(4, 4);
        let limit = visible_line_limit(column);
        assert_eq!(limit, 8);
        assert!(PILL_CHROME_V + LINE_H * limit as f32 <= column);
    }
}
