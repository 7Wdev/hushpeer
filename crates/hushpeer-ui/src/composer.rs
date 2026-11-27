//! Floating M3 Expressive Message Toolbar Composer & Live Voice Recorder:
//! - Authentic `Toolbar` (`ToolbarConfiguration::Floating`, `ToolbarColor::Vibrant`) + paired `Fab`
//! - Quick tools inside the floating pill: `+` Hub, Photo Camera, Document Attach, Expressive FX, Voice Waveform
//! - Nested inner `Message` stadium pill with embedded Emoji selector toggle
//! - Live interactive Voice Recording toolbar with dancing 24-bar waveform, tabular timer, Pause/Resume & Discard
//! - M3 Expressive (`m3e`) FastSpatial spring reveal animations across sheets, voice mode, and attachment pills.

use crate::app::{HushpeerApp, VoiceRecordingState};
use crate::emoji_data::EMOJI_CATEGORIES;
use crate::funky_font_family;
use gpui::{prelude::*, *};
use gpui_kit::component::{Sizable as _, Size, input::Input};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::motion::{self, MotionToken};
use gpui_kit_material::prelude::*;
use gpui_kit_material::theme::color;
use hushpeer_core::{AttachmentData, ComposerFxMode, summarize_message_preview};
use std::time::Duration;

const FUNKY_SHOUTOUTS: [&str; 4] = ["NICE", "LET'S GO!", "BOOM!", "FIRE!"];

pub fn render_floating_composer(
    app: &HushpeerApp,
    pane_w: f32,
    _window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let conv = app.store.conv(app.active_conv);
    let reply_preview = app.reply_to.and_then(|rid| {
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

    let has_text = !app.composer_state.read(cx).value().trim().is_empty();
    let can_send = has_text || !app.staged_attachments.is_empty();
    let spatial = motion::curve(MotionToken::FastSpatial);
    let stack_max_w = (pane_w - 32.0).clamp(260.0, 680.0);

    let toolbar_row: AnyElement = if let Some(rec) = &app.voice_recording {
        render_voice_recording_toolbar(rec, pane_w, cx)
    } else {
        render_normal_floating_toolbar(app, pane_w, can_send, cx)
    };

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
        // Floating Popovers / Reply Banner / Staged Attachments Stack
        .when(
            reply_preview.is_some()
                || !app.staged_attachments.is_empty()
                || app.emoji_picker_open
                || app.fx_tray_open,
            |outer| {
                outer.child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .max_w(px(stack_max_w))
                        .gap(px(8.0))
                        // Spring-animated Reply Quote Banner
                        .when_some(reply_preview, |d, (sender, snippet)| {
                            d.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .w_full()
                                    .px(px(14.0))
                                    .py(px(8.0))
                                    .rounded(px(18.0))
                                    .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                                    .border_1()
                                    .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.5))
                                    .border_l_4()
                                    .border_color(color(ColorRole::PRIMARY))
                                    .shadow_lg()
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
                                                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                                    .child(snippet),
                                            ),
                                    )
                                    .child(
                                        IconButton::new("cancel-reply", Symbol::CLOSE, "Cancel reply")
                                            .variant(IconButtonVariant::Standard)
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                this.reply_to = None;
                                                cx.notify();
                                            })),
                                    )
                                    .with_animation(
                                        "reply-banner-enter",
                                        Animation::new(spatial.duration()).with_easing(spatial.ease()),
                                        |el, p| {
                                            el.opacity(p.clamp(0.0, 1.0))
                                                .pt(px((1.0 - p).max(0.0) * 8.0))
                                        },
                                    ),
                            )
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
                                    .children(app.staged_attachments.iter().enumerate().map(|(i, att)| {
                                        div()
                                            .id(("staged-att", i))
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .px(px(11.0))
                                            .py(px(6.0))
                                            .rounded(px(14.0))
                                            .bg(color(ColorRole::SECONDARY_CONTAINER))
                                            .border_1()
                                            .border_color(color(ColorRole::PRIMARY).opacity(0.35))
                                            .shadow_md()
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(color(ColorRole::ON_SECONDARY_CONTAINER))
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
                                                    .child(
                                                        gpui_kit_material::icons::Icon::from(Symbol::CLOSE)
                                                            .size(px(12.0))
                                                            .color(color(ColorRole::ON_SURFACE)),
                                                    )
                                                    .on_click(cx.listener(move |this, _, _, cx| {
                                                        this.remove_staged_attachment(i, cx);
                                                    })),
                                            )
                                    }))
                                    .with_animation(
                                        "staged-strip-in",
                                        Animation::new(spatial.duration()).with_easing(spatial.ease()),
                                        |el, p| el.opacity(p.clamp(0.0, 1.0)),
                                    ),
                            )
                        })
                        // Categorized Emoji Selector Popover (M3E Spring Reveal)
                        .when(app.emoji_picker_open, |d| {
                            let cat_idx = app.emoji_cat_idx.min(EMOJI_CATEGORIES.len() - 1);
                            let cat = &EMOJI_CATEGORIES[cat_idx];

                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .w_full()
                                    .p(px(14.0))
                                    .gap(px(12.0))
                                    .rounded(px(24.0))
                                    .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                                    .border_1()
                                    .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.6))
                                    .shadow_xl()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_wrap()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .children(EMOJI_CATEGORIES.iter().enumerate().map(|(i, c)| {
                                                        let active = i == cat_idx;
                                                        div()
                                                            .id(("em-cat", i))
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(5.0))
                                                            .px(px(11.0))
                                                            .py(px(5.5))
                                                            .rounded_full()
                                                            .cursor_pointer()
                                                            .bg(if active {
                                                                color(ColorRole::PRIMARY_CONTAINER)
                                                            } else {
                                                                color(ColorRole::SURFACE_CONTAINER)
                                                            })
                                                            .border_1()
                                                            .border_color(if active {
                                                                color(ColorRole::PRIMARY)
                                                            } else {
                                                                color(ColorRole::OUTLINE_VARIANT).opacity(0.4)
                                                            })
                                                            .child(div().text_size(px(13.0)).child(c.icon))
                                                            .child(
                                                                div()
                                                                    .text_size(px(11.5))
                                                                    .font_weight(if active {
                                                                        FontWeight::BOLD
                                                                    } else {
                                                                        FontWeight::MEDIUM
                                                                    })
                                                                    .text_color(if active {
                                                                        color(ColorRole::ON_PRIMARY_CONTAINER)
                                                                    } else {
                                                                        color(ColorRole::ON_SURFACE_VARIANT)
                                                                    })
                                                                    .child(c.label),
                                                            )
                                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                                this.emoji_cat_idx = i;
                                                                cx.notify();
                                                            }))
                                                    })),
                                            )
                                            .child(
                                                IconButton::new("close-emoji-picker", Symbol::CLOSE, "Close emoji selector")
                                                    .variant(IconButtonVariant::Standard)
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.emoji_picker_open = false;
                                                        cx.notify();
                                                    })),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap(px(5.0))
                                            .children(cat.emojis.iter().enumerate().map(|(ei, &emoji)| {
                                                div()
                                                    .id(("em-btn", cat_idx * 100 + ei))
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .size(px(38.0))
                                                    .rounded(px(12.0))
                                                    .cursor_pointer()
                                                    .hover(|s| s.bg(color(ColorRole::SECONDARY_CONTAINER)))
                                                    .text_size(px(21.0))
                                                    .child(emoji)
                                                    .on_click(cx.listener(move |this, _, window, cx| {
                                                        this.composer_state.update(cx, |s, cx| {
                                                            s.insert(emoji, window, cx);
                                                            s.focus(window, cx);
                                                        });
                                                        cx.notify();
                                                    }))
                                            })),
                                    )
                                    .with_animation(
                                        "emoji-popover-in",
                                        Animation::new(spatial.duration()).with_easing(spatial.ease()),
                                        |el, p| {
                                            el.opacity(p.clamp(0.0, 1.0))
                                                .pt(px((1.0 - p).max(0.0) * 10.0))
                                        },
                                    ),
                            )
                        })
                        // Rich '+' Attachment & Creative Hub Popover (M3E Spring Reveal)
                        .when(app.fx_tray_open, |d| {
                            let disp_font = funky_font_family();
                            d.child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .w_full()
                                    .p(px(16.0))
                                    .gap(px(12.0))
                                    .rounded(px(24.0))
                                    .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                                    .border_1()
                                    .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.6))
                                    .shadow_xl()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .text_size(px(13.0))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(color(ColorRole::ON_SURFACE))
                                                    .child("Attach & Expressive FX"),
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
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .w_full()
                                            .gap(px(8.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .w_full()
                                                    .gap(px(8.0))
                                                    .child(attach_tile(
                                                        "att-img",
                                                        Symbol::IMAGE,
                                                        "Photo / Image",
                                                        "Pick image file",
                                                        ColorRole::PRIMARY_CONTAINER,
                                                        ColorRole::ON_PRIMARY_CONTAINER,
                                                    )
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.pick_attachment_files(true, window, cx);
                                                    })))
                                                    .child(attach_tile(
                                                        "att-doc",
                                                        Symbol::DESCRIPTION,
                                                        "Document",
                                                        "PDF, ZIP, code",
                                                        ColorRole::SECONDARY_CONTAINER,
                                                        ColorRole::ON_SECONDARY_CONTAINER,
                                                    )
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.pick_attachment_files(false, window, cx);
                                                    })))
                                                    .child(attach_tile(
                                                        "att-sample-photo",
                                                        Symbol::AUTO_AWESOME,
                                                        "Stage Shot",
                                                        "Sample photo card",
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
                                                    }))),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .w_full()
                                                    .gap(px(8.0))
                                                    .child(attach_tile(
                                                        "att-voice",
                                                        Symbol::MIC,
                                                        "Voice Note",
                                                        "Live waveform recorder",
                                                        ColorRole::PRIMARY_CONTAINER,
                                                        ColorRole::ON_PRIMARY_CONTAINER,
                                                    )
                                                    .on_click(cx.listener(|this, _, _, cx| {
                                                        this.start_voice_recording(cx);
                                                    })))
                                                    .child(attach_tile(
                                                        "att-loc",
                                                        Symbol::LOCATION_ON,
                                                        "Location",
                                                        "Echoes Indie Hall",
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
                                                    })))
                                                    .child(attach_tile(
                                                        "att-code",
                                                        Symbol::CODE,
                                                        "Code Snippet",
                                                        "Monospace block",
                                                        ColorRole::SURFACE_CONTAINER_HIGH,
                                                        ColorRole::ON_SURFACE,
                                                    )
                                                    .on_click(cx.listener(|this, _, window, cx| {
                                                        this.composer_fx = ComposerFxMode::CodeSnippet;
                                                        this.fx_tray_open = false;
                                                        this.composer_state
                                                            .update(cx, |s, cx| s.focus(window, cx));
                                                        cx.notify();
                                                    }))),
                                            ),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(1.0))
                                            .bg(color(ColorRole::OUTLINE_VARIANT).opacity(0.35)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .flex_wrap()
                                            .gap(px(10.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(6.0))
                                                    .child(
                                                        div()
                                                            .text_size(px(10.5))
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                                            .child("TEXT FX"),
                                                    )
                                                    .children(ComposerFxMode::ALL.into_iter().map(|mode| {
                                                        let active = app.composer_fx == mode;
                                                        div()
                                                            .id(("fx-mode", mode as u32))
                                                            .px(px(10.0))
                                                            .py(px(4.5))
                                                            .rounded_full()
                                                            .cursor_pointer()
                                                            .bg(if active {
                                                                color(ColorRole::PRIMARY)
                                                            } else {
                                                                color(ColorRole::SURFACE_CONTAINER)
                                                            })
                                                            .border_1()
                                                            .border_color(if active {
                                                                color(ColorRole::PRIMARY)
                                                            } else {
                                                                color(ColorRole::OUTLINE_VARIANT).opacity(0.45)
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
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(5.0))
                                                    .child(
                                                        div()
                                                            .text_size(px(10.5))
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                                            .child("SHOUTOUTS"),
                                                    )
                                                    .children(FUNKY_SHOUTOUTS.into_iter().enumerate().map(
                                                        |(i, word)| {
                                                            div()
                                                                .id(("shout", i))
                                                                .px(px(11.0))
                                                                .py(px(3.5))
                                                                .rounded_full()
                                                                .cursor_pointer()
                                                                .bg(color(ColorRole::TERTIARY_CONTAINER))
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
                                                        },
                                                    )),
                                            ),
                                    )
                                    .with_animation(
                                        "plus-sheet-in",
                                        Animation::new(spatial.duration()).with_easing(spatial.ease()),
                                        |el, p| {
                                            el.opacity(p.clamp(0.0, 1.0))
                                                .pt(px((1.0 - p).max(0.0) * 10.0))
                                        },
                                    ),
                            )
                        }),
                )
            },
        )
        // Centered Floating Material 3 Expressive Toolbar + Paired FAB
        .child(toolbar_row)
        .into_any_element()
}

fn render_normal_floating_toolbar(
    app: &HushpeerApp,
    pane_w: f32,
    can_send: bool,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let wide_tools = pane_w >= 580.0;
    let chrome_w = if wide_tools { 336.0 } else { 232.0 };
    let input_pill_w = (pane_w - 36.0 - chrome_w).clamp(156.0, 430.0);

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
        .item(plus_btn)
        .item(camera_btn);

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

    toolbar
        .item(voice_wave_btn)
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
        .items_center()
        .flex_1()
        .min_w_0()
        .gap(px(10.0))
        .px(px(12.0))
        .py(px(9.0))
        .rounded(px(16.0))
        .bg(color(ColorRole::SURFACE_CONTAINER))
        .border_1()
        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.4))
        .cursor_pointer()
        .hover(|s| s.bg(color(ColorRole::SECONDARY_CONTAINER)))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(36.0))
                .rounded(px(12.0))
                .bg(color(bg_role))
                .child(
                    gpui_kit_material::icons::Icon::from(symbol)
                        .size(px(18.0))
                        .color(color(fg_role)),
                ),
        )
        .child(
            div()
                .flex()
                .flex_col()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(12.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(color(ColorRole::ON_SURFACE))
                        .child(title),
                )
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(10.5))
                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                        .child(subtitle),
                ),
        )
}
