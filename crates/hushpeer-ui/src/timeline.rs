//! GPU-Virtualized M3 Expressive Chat Timeline:
//! - True 2D scattered M3 constellation collage header ("Music night out") with Voice Call button
//! - Native GPUI SumTree `gpui::list` (`ListAlignment::Bottom` + `FollowMode::Tail`)
//! - Rich Photo, Video (interactive preview), and playable Voice Note cards with 1x / 1.5x / 2x speed control
//! - Multi-modal interactions: Double-click ❤️ burst, Right-click & 450ms Long-press Context Menu,
//!   Horizontal Swipe-to-Reply with M3E spring snapback, Hover quick-actions pill
//! - Authentic M3 Expressive (`m3e`) spring entrance animations on new messages, typing dots, and popovers.

use crate::app::{HushpeerApp, VOICE_PLAYBACK_SPEEDS, voice_speed_label};
use crate::avatar::{render_header_constellation, render_tonal_avatar};
use crate::funky_type;
use crate::scrollbar::PrecisionScrollbar;
use crate::sidebar::format_short_time;
use crate::theme_state::member_bubble_colors;
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::motion::{self, MotionToken, Spring};
use gpui_kit_material::prelude::*;
use gpui_kit_material::theme::{blend, color};
use gpui_kit_material::tokens::elevation;
use hushpeer_core::{
    AttachmentData, ChainPos, ConvId, ConvKind, DeliveryState, MsgId, MsgKind, REACTION_EMOJIS,
    date_day_bucket, summarize_message_preview,
};
use std::path::PathBuf;
use std::time::Duration;

/// High-velocity snappy spring for outgoing sent messages (~10.5% elastic overshoot, crisp settle).
const MSG_SEND_SPRING: Spring = Spring {
    damping: 0.58,
    stiffness: 680.0,
};

/// Fast organic spring for incoming received messages (~9.5% elastic overshoot, silky settle).
const MSG_RECV_SPRING: Spring = Spring {
    damping: 0.60,
    stiffness: 610.0,
};

/// Snappy pop spring for sender avatar arrival and delivery checkmark morphs.
const MSG_AVATAR_SPRING: Spring = Spring {
    damping: 0.52,
    stiffness: 740.0,
};

pub fn render_timeline_pane(
    app: &mut HushpeerApp,
    compact: bool,
    wrap_width_px: f32,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let conv_id = app.active_conv;

    // Advance display-Hz-native smooth scrolling (works identically on 60Hz/120Hz/144Hz/240Hz/360Hz+)
    app.step_chat_smooth_scroll(window, cx);

    // Advance voice playback playhead at native display VSync refresh rate (zero 80ms timer stepping)
    if let Some(pb) = &app.voice_playback {
        if pb.playing {
            let speed =
                VOICE_PLAYBACK_SPEEDS[app.voice_playback_speed_idx % VOICE_PLAYBACK_SPEEDS.len()];
            let total_ms = (pb.duration_sec.max(1) as f32) * 1000.0;
            if pb.live_elapsed_ms(speed) >= total_ms {
                app.voice_playback = None;
            } else {
                let view_id = cx.entity_id();
                window.on_next_frame(move |_, cx| cx.notify(view_id));
            }
        }
    }

    if let Some(c_idx) = app.store.conv_index(conv_id) {
        let c = &mut app.store.convs[c_idx];
        c.ensure_width(&app.store.arena, wrap_width_px);
    }

    let conv = app.store.conv(conv_id).expect("active conv");
    let is_group = conv.is_group();
    let msg_total = conv.messages.len();

    let title: SharedString = conv.title.clone().into();
    let (typing_text, is_typing, typer_info) = match &conv.kind {
        ConvKind::Direct { peer, typing } => {
            let u = app.store.user(*peer);
            if *typing {
                let info = u.map(|u| (u.initials.clone(), u.tone_slot, u.name.clone()));
                (
                    u.map_or_else(|| "Typing...".into(), |u| format!("{} is typing...", u.name)),
                    true,
                    info,
                )
            } else {
                (
                    u.map(|u| {
                        if u.online {
                            "Online · End-to-end encrypted".to_string()
                        } else {
                            u.status_text.clone()
                        }
                    })
                    .unwrap_or_default(),
                    false,
                    None,
                )
            }
        }
        ConvKind::Group {
            members,
            typing_users,
            ..
        } => {
            if let Some(first_typer) = typing_users.first().and_then(|uid| app.store.user(*uid)) {
                (
                    format!("{} is typing...", first_typer.name),
                    true,
                    Some((
                        first_typer.initials.clone(),
                        first_typer.tone_slot,
                        first_typer.name.clone(),
                    )),
                )
            } else {
                let online_count = members
                    .iter()
                    .filter(|(uid, _)| app.store.user(*uid).is_some_and(|u| u.online))
                    .count();
                (
                    format!("{online_count} online · {} members · {msg_total} msgs", members.len()),
                    false,
                    None,
                )
            }
        }
    };

    let constellation_members: Vec<(String, u8)> = match &conv.kind {
        ConvKind::Group { members, .. } => members
            .iter()
            .take(6)
            .filter_map(|(uid, _)| app.store.user(*uid).map(|u| (u.initials.clone(), u.tone_slot)))
            .collect(),
        ConvKind::Direct { peer, .. } => app
            .store
            .user(*peer)
            .map(|u| vec![(u.initials.clone(), u.tone_slot)])
            .unwrap_or_default(),
    };

    let pin_count = conv.pinned_msg_ids.len();
    let latest_pin = conv.pinned_msg_ids.last().and_then(|pid| {
        conv.find_msg_index(MsgId(*pid)).map(|idx| {
            let m = &conv.messages[idx];
            let raw = app.store.arena.get(m.text_span());
            (idx, summarize_message_preview(m.kind(), raw))
        })
    });

    let pin_t = motion::token_value(
        "pinned-pill-t",
        if latest_pin.is_some() { 1.0 } else { 0.0 },
        MotionToken::FastSpatial,
        window,
        cx,
    );
    let pin_alpha = motion::token_value(
        "pinned-pill-a",
        if latest_pin.is_some() { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);

    let show_jump_bottom = !app.timeline_list.is_following_tail() && msg_total > 10;
    let jump_vis = motion::token_value(
        "jump-fab-vis",
        if show_jump_bottom { 1.0 } else { 0.0 },
        MotionToken::FastSpatial,
        window,
        cx,
    );

    let drawer_inline = app.show_info_drawer && app.last_viewport_w >= 1100.0;
    let sb_w = if app.chats_menu_open {
        crate::app::sidebar_width_for(app.last_viewport_w) + 8.0
    } else {
        0.0
    };
    let pane_left = if compact { 0.0 } else { 96.0 + sb_w + 8.0 };
    let right_drawer = if drawer_inline { 352.0 } else { 0.0 };
    let pane_w = (app.last_viewport_w - pane_left - right_drawer).max(280.0);
    let narrow_hdr = pane_w < 500.0;
    let wide_hdr = !compact && pane_w >= 620.0;
    let constellation_scale = if narrow_hdr { 0.94 } else { 1.24 };

    if typer_info.is_some() {
        app.last_typer_info = typer_info.clone();
    }

    let typing_t = motion::token_value(
        "typing-stage-t",
        if is_typing { 1.0 } else { 0.0 },
        MotionToken::DefaultSpatial,
        window,
        cx,
    );
    let typing_a = motion::token_value(
        "typing-stage-a",
        if is_typing { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);
    let display_typer = typer_info.or_else(|| {
        if typing_t > 0.015 {
            app.last_typer_info.clone()
        } else {
            None
        }
    });

    let has_extra_bars = app.reply_to.is_some() || !app.staged_attachments.is_empty();
    let typing_pad = typing_t.clamp(0.0, 1.0) * 52.0;
    let bottom_pad_f = (if has_extra_bars { 156.0 } else { 104.0 }) + typing_pad;
    let top_pad_f = if latest_pin.is_some() { 50.0 } else { 20.0 };
    let bottom_pad = px(bottom_pad_f);
    let top_pad = px(top_pad_f);

    // Top/bottom spacing lives on item 0 / last item (NOT CSS padding on `list`), so
    // `ListState::max_scroll_offset()` matches wheel & scrollbar extents to 0.000px.
    if msg_total > 0 {
        let (prev_top, prev_bot) = app.last_timeline_pads;
        if (top_pad_f - prev_top).abs() > 0.5 {
            app.timeline_list.remeasure_items(0..1);
        }
        if (bottom_pad_f - prev_bot).abs() > 0.5 {
            app.timeline_list.remeasure_items((msg_total - 1)..msg_total);
            if app.timeline_list.is_following_tail() {
                app.timeline_list.scroll_to_end();
            }
        }
        app.last_timeline_pads = (top_pad_f, bottom_pad_f);
    }

    app.rendered_counter.set(0);
    let view = cx.entity();
    let counter = app.rendered_counter.clone();
    let list_state = app.timeline_list.clone();

    let message_list = list(list_state, move |idx, window, cx| {
        counter.set(counter.get().saturating_add(1));
        render_message_item(
            &view,
            conv_id,
            idx,
            msg_total,
            top_pad,
            bottom_pad,
            wrap_width_px,
            window,
            cx,
        )
    })
    .size_full()
    .min_h_0();

    let surface_bg = color(ColorRole::SURFACE);
    let header_bg = blend(
        color(ColorRole::SURFACE_CONTAINER_HIGH),
        color(ColorRole::SECONDARY_CONTAINER),
        0.42,
    );
    let thumb_idle = color(ColorRole::ON_SURFACE_VARIANT).opacity(0.38);
    let thumb_hover = color(ColorRole::PRIMARY).opacity(0.85);
    let thumb_active = color(ColorRole::PRIMARY);
    let track_hover = color(ColorRole::SURFACE_CONTAINER_HIGH).opacity(0.45);

    let capture_wheel_allowed = !app.emoji_picker_open
        && !app.media_tray_open
        && app.context_menu.is_none()
        && app.camera_capture.is_none()
        && !(app.show_info_drawer && !drawer_inline)
        && !app.settings_dialog_open
        && !app.new_chat_dialog_open
        && app.active_call.as_ref().is_none_or(|c| c.minimized);
    let view_wheel = cx.entity();
    let view_sb_cancel = cx.entity();

    let timeline_viewport = div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_hidden()
        .child(message_list)
        // Capture-phase wheel/trackpad smooth-scroll interceptor (zero hitbox blocking!)
        .child(
            div()
                .absolute()
                .inset_0()
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            if !capture_wheel_allowed {
                                return;
                            }
                            let vw = view_wheel.clone();
                            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                                if phase == DispatchPhase::Capture
                                    && bounds.contains(&event.position)
                                {
                                    cx.stop_propagation();
                                    vw.update(cx, |this, cx| {
                                        this.enqueue_chat_scroll(event.delta, window, cx);
                                    });
                                }
                            });
                        },
                    )
                    .size_full(),
                ),
        )
        // Soft top fade veil inset cleanly past the 30px top corners (zero corner double-arc!)
        .child(
            div()
                .absolute()
                .left(px(30.0))
                .right(px(30.0))
                .top_0()
                .h(px(36.0))
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(surface_bg.opacity(0.92), 0.0),
                    linear_color_stop(surface_bg.opacity(0.0), 1.0),
                )),
        )
        .child(
            div()
                .absolute()
                .left(px(26.0))
                .right(px(26.0))
                .bottom_0()
                .h(px(72.0))
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(surface_bg.opacity(0.0), 0.0),
                    linear_color_stop(surface_bg.opacity(0.86), 1.0),
                )),
        )
        .child(
            div().absolute().inset_0().child(
                PrecisionScrollbar::list("chat-timeline-scrollbar", &app.timeline_list)
                    .track_width(13.0)
                    .thumb_widths(5.0, 7.5)
                    .min_thumb_len(40.0)
                    .vertical_insets(24.0, 24.0)
                    .right_margin(3.0)
                    .always_visible(true)
                    .colors(thumb_idle, thumb_hover, thumb_active, track_hover)
                    .on_interact(move |_, cx| {
                        view_sb_cancel.update(cx, |this, _| {
                            this.cancel_chat_smooth_scroll();
                        });
                    }),
            ),
        );

    let shape_step = app.header_shape_step;
    let switch_seq = app.conv_switch_seq;
    let menu_open_seq = app.menu_open_seq;

    let search_t = motion::token_value(
        "in-chat-search-t",
        if app.in_chat_search_open { 1.0 } else { 0.0 },
        MotionToken::DefaultSpatial,
        window,
        cx,
    );
    let search_alpha = motion::token_value(
        "in-chat-search-a",
        if app.in_chat_search_open { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);

    let ctx_t = motion::token_value(
        "ctx-menu-t",
        if app.context_menu.is_some() { 1.0 } else { 0.0 },
        MotionToken::FastSpatial,
        window,
        cx,
    );
    let ctx_alpha = motion::token_value(
        "ctx-menu-a",
        if app.context_menu.is_some() { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);

    let active_ctx = app.context_menu.and_then(|(mid, pos)| {
        let conv = app.store.conv(conv_id)?;
        let idx = conv.find_msg_index(mid)?;
        let is_pinned = conv.messages[idx].is_pinned();
        Some((mid, pos, is_pinned))
    });
    let ctx_overlay = active_ctx.or_else(|| {
        if ctx_t > 0.015 {
            app.last_context_menu
        } else {
            None
        }
    });
    let popover_backdrop_open = app.emoji_picker_open || app.media_tray_open;
    let hdr_eff = motion::curve(MotionToken::FastEffects);

    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .min_h_0()
        .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
            this.update_pointer_move(
                e.position,
                e.pressed_button == Some(MouseButton::Left),
                cx,
            );
        }))
        .on_mouse_up(
            MouseButton::Left,
            cx.listener(|this, _, window, cx| {
                this.end_pointer_press(window, cx);
            }),
        )
        .bg(header_bg)
        .when(!compact, |d| d.rounded(px(26.0)))
        .overflow_hidden()
        // Tinted Expressive Crown Header (extends downward around the curved chat canvas!)
        .child(
            div()
                .flex()
                .items_start()
                .justify_between()
                .w_full()
                .px(px(if narrow_hdr { 12.0 } else { 18.0 }))
                .pt(px(12.0))
                .pb(px(13.0))
                .gap(px(6.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .flex_shrink_0()
                        .min_w(px(if compact {
                            44.0
                        } else if wide_hdr {
                            136.0
                        } else {
                            48.0
                        }))
                        .pt(px(4.0))
                        .gap(px(6.0))
                        .when(compact, |d| {
                            d.child(
                                div()
                                    .rounded_full()
                                    .bg(surface_bg.opacity(0.62))
                                    .border_1()
                                    .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.28))
                                    .child(
                                        IconButton::new(
                                            "chat-back-btn",
                                            Symbol::ARROW_BACK,
                                            "Back to chats",
                                        )
                                        .variant(IconButtonVariant::Standard)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.fresh_msg_times.clear();
                                            this.mobile_in_chat = false;
                                            this.show_info_drawer = false;
                                            cx.notify();
                                        })),
                                    ),
                            )
                        })
                        .when(!compact && !app.chats_menu_open, |d| {
                            let open_sym = Symbol::named("left_panel_open")
                                .unwrap_or(Symbol::MENU);
                            d.child(
                                div()
                                    .rounded_full()
                                    .bg(surface_bg.opacity(0.62))
                                    .border_1()
                                    .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.28))
                                    .child(
                                        IconButton::new(
                                            "hdr-open-chats",
                                            open_sym,
                                            "Show chats menu (Ctrl+B)",
                                        )
                                        .variant(IconButtonVariant::Standard)
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.chats_menu_open = true;
                                            cx.notify();
                                        })),
                                    ),
                            )
                        }),
                )
                .child(
                    div()
                        .id("header-constellation")
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .items_center()
                        .gap(px(1.5))
                        .cursor_pointer()
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.header_shape_step = this.header_shape_step.wrapping_add(1);
                            cx.notify();
                        }))
                        .child(if is_group {
                            render_header_constellation(
                                &constellation_members,
                                shape_step,
                                header_bg,
                                constellation_scale,
                            )
                            .into_any_element()
                        } else {
                            let (initials, slot) = constellation_members
                                .first()
                                .cloned()
                                .unwrap_or_else(|| ("DM".into(), 1));
                            let dm_sz = if narrow_hdr { 48.0 } else { 56.0 };
                            div()
                                .relative()
                                .flex()
                                .items_center()
                                .justify_center()
                                .mb(px(3.0))
                                .child(render_tonal_avatar(
                                    "hdr-dm-av",
                                    initials,
                                    slot,
                                    dm_sz,
                                    Some(header_bg),
                                ))
                                .child(
                                    div().ml(px(-12.0)).mt(px(28.0)).child(
                                        MaterialShape::new("hdr-dm-shape", ShapeKind::Sunny)
                                            .size(20.0)
                                            .color(ColorRole::PRIMARY)
                                            .animated(true),
                                    ),
                                )
                                .into_any_element()
                        })
                        .child(
                            div()
                                .max_w_full()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .font_family(crate::brand_font_family())
                                .text_size(px(if narrow_hdr { 17.5 } else { 20.5 }))
                                .font_weight(FontWeight::EXTRA_BOLD)
                                .text_color(color(ColorRole::ON_SURFACE))
                                .child(title),
                        )
                        .child(
                            div()
                                .max_w_full()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(10.0))
                                .font_weight(if is_typing {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::NORMAL
                                })
                                .text_color(if is_typing {
                                    color(ColorRole::PRIMARY)
                                } else {
                                    color(ColorRole::ON_SURFACE_VARIANT).opacity(0.78)
                                })
                                .child(typing_text),
                        )
                        .with_animation(
                            ("hdr-swap", switch_seq),
                            Animation::new(hdr_eff.duration()).with_easing(hdr_eff.ease()),
                            |el, p| el.opacity((0.45 + 0.55 * p).clamp(0.0, 1.0)),
                        ),
                )
                .child({
                    let view_info = cx.entity();
                    let call_active_voice = app
                        .active_call
                        .as_ref()
                        .is_some_and(|c| c.conv_id == conv_id && !c.is_video);
                    let call_active_video = app
                        .active_call
                        .as_ref()
                        .is_some_and(|c| c.conv_id == conv_id && c.is_video);
                    let info_on = app.show_info_drawer;
                    let preview_press = app.preview_press_group;
                    div()
                        .flex()
                        .items_center()
                        .justify_end()
                        .flex_shrink_0()
                        .min_w(px(if narrow_hdr { 128.0 } else { 138.0 }))
                        .pt(px(4.0))
                        .child(
                            ButtonGroup::new("hdr-actions", "Conversation actions")
                                .button_size(ButtonSize::Small)
                                .gap_px(if narrow_hdr { 4.0 } else { 6.0 })
                                .expanded_ratio(0.26)
                                .item(
                                    IconButton::new(
                                        "hdr-call",
                                        Symbol::CALL,
                                        if is_group {
                                            "Start group voice call"
                                        } else {
                                            "Start private voice call"
                                        },
                                    )
                                    .variant(if call_active_voice {
                                        IconButtonVariant::Filled
                                    } else {
                                        IconButtonVariant::Tonal
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.start_voice_call(conv_id, cx);
                                    })),
                                )
                                .item(
                                    IconButton::new(
                                        "hdr-video-call",
                                        Symbol::VIDEOCAM,
                                        if is_group {
                                            "Start group video call"
                                        } else {
                                            "Start private video call"
                                        },
                                    )
                                    .variant(if call_active_video {
                                        IconButtonVariant::Filled
                                    } else {
                                        IconButtonVariant::Tonal
                                    })
                                    .when(preview_press, |b| {
                                        b.preview_state(InteractionPreview::Pressed)
                                    })
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.start_video_call(conv_id, cx);
                                    })),
                                )
                                .item(
                                    IconButton::new(
                                        "hdr-info",
                                        Symbol::MORE_VERT,
                                        "Conversation menu",
                                    )
                                    .variant(if info_on {
                                        IconButtonVariant::Filled
                                    } else {
                                        IconButtonVariant::Tonal
                                    })
                                    .toggle(true)
                                    .selected(info_on)
                                    .on_change(move |on, _, _, cx| {
                                        view_info.update(cx, |this, cx| {
                                            this.show_info_drawer = on;
                                            cx.notify();
                                        });
                                    }),
                                ),
                        )
                }),
        )
        // Spring-Animated Collapsible In-Chat Search Bar inside the Tinted Header Crown
        .when(search_t > 0.015, |d| {
            let hit_count = app.search_hits.len();
            let cur_display = if hit_count == 0 {
                0
            } else {
                app.search_cursor + 1
            };
            let h = (56.0 * search_t).clamp(0.0, 62.0);
            d.child(
                div()
                    .w_full()
                    .h(px(h))
                    .overflow_hidden()
                    .opacity(search_alpha)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .h(px(56.0))
                            .px(px(16.0))
                            .pb(px(6.0))
                            .child(
                                div().flex_1().min_w_0().child(
                                    SearchField::new(&app.in_chat_search_state)
                                        .id("in-chat-search")
                                        .density(SearchFieldDensity::Dense)
                                        .field_style(SearchFieldStyle::Surface)
                                        .leading(
                                            gpui_kit_material::icons::Icon::from(Symbol::SEARCH)
                                                .size(px(18.0))
                                                .color(color(ColorRole::ON_SURFACE_VARIANT)),
                                        ),
                                ),
                            )
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                    .child(format!(
                                        "{cur_display}/{hit_count} ({} us)",
                                        app.last_search_us
                                    )),
                            )
                            .child(
                                IconButton::new(
                                    "hit-prev",
                                    Symbol::KEYBOARD_ARROW_UP,
                                    "Previous match",
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.step_search_hit(-1, cx);
                                })),
                            )
                            .child(
                                IconButton::new(
                                    "hit-next",
                                    Symbol::KEYBOARD_ARROW_DOWN,
                                    "Next match",
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.step_search_hit(1, cx);
                                })),
                            ),
                    ),
            )
        })
        // Curved Chat Space Nested Inside the Floating Rounded Header Frame
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .flex_1()
                .min_h_0()
                .w_full()
                .bg(surface_bg)
                .when(compact, |d| d.rounded_tl(px(28.0)).rounded_tr(px(28.0)))
                .when(!compact, |d| d.rounded(px(26.0)))
                .overflow_hidden()
                // Virtualized Timeline List with Interactive Material Vertical Scrollbar
                .child(timeline_viewport)
                // Minimalist Whisper-Thin Floating Pinned Pill (matched to Vibrant Toolbar fill)
                .when_some(latest_pin, |d, (pin_idx, pin_text)| {
                    if pin_t <= 0.015 {
                        return d;
                    }
                    let drop_y = ((1.0 - pin_t) * -10.0).clamp(-14.0, 3.0);
                    let pin_max_w = (pane_w - 44.0).clamp(180.0, 380.0);
                    let pin_bg = color(ColorRole::PRIMARY_CONTAINER);
                    let pin_hover = blend(
                        color(ColorRole::PRIMARY_CONTAINER),
                        color(ColorRole::PRIMARY),
                        0.14,
                    );
                    let pin_fg = color(ColorRole::ON_PRIMARY_CONTAINER);
                    d.child(
                        div()
                            .absolute()
                            .top(px(10.0 + drop_y))
                            .left_0()
                            .right_0()
                            .px(px(18.0))
                            .flex()
                            .justify_center()
                            .opacity(pin_alpha)
                            .child(
                                div()
                                    .id("pinned-banner")
                                    .flex()
                                    .items_center()
                                    .min_w_0()
                                    .max_w(px(pin_max_w))
                                    .overflow_hidden()
                                    .gap(px(7.0))
                                    .px(px(13.0))
                                    .py(px(5.5))
                                    .rounded_full()
                                    .bg(pin_bg)
                                    .shadow(elevation::level(2))
                                    .cursor_pointer()
                                    .hover(move |s| s.bg(pin_hover))
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.jump_to_message_index(pin_idx, cx);
                                    }))
                                    .child(
                                        gpui_kit_material::icons::Icon::from(Symbol::KEEP)
                                            .size(px(13.5))
                                            .color(pin_fg),
                                    )
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(pin_fg)
                                            .child(pin_text),
                                    )
                                    .when(pin_count > 1, |d| {
                                        d.child(
                                            div()
                                                .flex_shrink_0()
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(pin_fg.opacity(0.85))
                                                .child(format!("+{}", pin_count - 1)),
                                        )
                                    })
                                    .child(
                                        gpui_kit_material::icons::Icon::from(
                                            Symbol::KEYBOARD_ARROW_UP,
                                        )
                                        .size(px(14.5))
                                        .color(pin_fg.opacity(0.75)),
                                    ),
                            ),
                    )
                })
                // Minimal, Fluid & Immersive Tailed Typing Bubble (GPU Liquid-Orbit Canvas, Zero Text Clutter)
                .when_some(display_typer, |d, (initials, slot, _name)| {
                    if typing_t <= 0.015 {
                        return d;
                    }
                    let (member_bg, member_fg, _) = member_bubble_colors(slot);
                    let typing_bg = blend(
                        color(ColorRole::SURFACE_CONTAINER_HIGH),
                        member_bg,
                        0.68,
                    );
                    let orb_color = blend(member_fg, color(ColorRole::PRIMARY), 0.35);
                    let base_bottom = if has_extra_bars { 142.0 } else { 88.0 };
                    let rise_offset = ((1.0 - typing_t) * 24.0).clamp(-8.0, 28.0);
                    let slide_x = ((1.0 - typing_t) * 18.0).clamp(-5.0, 22.0);

                    d.child(
                        div()
                            .absolute()
                            .left(px(22.0 - slide_x))
                            .bottom(px(base_bottom - rise_offset))
                            .opacity(typing_a)
                            .flex()
                            .items_end()
                            .gap(px(8.0))
                            .child(render_tonal_avatar(
                                "typing-av",
                                initials,
                                slot,
                                30.0,
                                None,
                            ))
                            // Minimal sculptural tailed bubble gently breathing with the fluid wave inside
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .px(px(13.0))
                                    .py(px(8.5))
                                    .rounded_tl(px(20.0))
                                    .rounded_tr(px(20.0))
                                    .rounded_br(px(20.0))
                                    .rounded_bl(px(3.0))
                                    .bg(typing_bg)
                                    .child(render_bubble_tail(false, typing_bg))
                                    .child(render_liquid_typing_canvas(orb_color))
                                    .with_animation(
                                        "typing-bubble-float",
                                        Animation::new(Duration::from_millis(2240)).repeat(),
                                        |el, t| {
                                            let phase = t * std::f32::consts::TAU;
                                            let tide = phase.sin() * 1.3;
                                            let corner_breathe = (phase * 2.0).sin() * 1.1;
                                            el.top(px(tide))
                                                .rounded_tl(px(20.0 + corner_breathe))
                                                .rounded_tr(px(20.0 - corner_breathe))
                                                .rounded_br(px(20.0 + corner_breathe * 0.6))
                                        },
                                    ),
                            ),
                    )
                })
                // Animated Floating Jump-to-Latest FAB
                .when(jump_vis > 0.02, |d| {
                    d.child(
                        div()
                            .absolute()
                            .bottom(px(88.0 + jump_vis * 10.0))
                            .right(px(28.0))
                            .opacity(jump_vis.clamp(0.0, 1.0))
                            .child(
                                Fab::new(
                                    "jump-bottom-fab",
                                    Symbol::ARROW_DOWNWARD,
                                    "Jump to latest",
                                )
                                .size(FabSize::Small)
                                .color(FabColor::SecondaryContainer)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.cancel_chat_smooth_scroll();
                                    this.timeline_list.set_follow_mode(FollowMode::Tail);
                                    this.timeline_list.scroll_to_end();
                                    cx.notify();
                                })),
                            ),
                    )
                })
                // Transparent click-outside backdrop to smoothly dismiss Emoji Studio / Attach Hub
                .when(popover_backdrop_open, |d| {
                    d.child(
                        div()
                            .id("composer-popover-backdrop")
                            .absolute()
                            .inset_0()
                            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                                this.emoji_picker_open = false;
                                this.media_tray_open = false;
                                cx.notify();
                            })),
                    )
                })
                // Floating M3 Expressive Message Toolbar & Live Voice Recorder
                .child(crate::composer::render_floating_composer(
                    app, pane_w, window, cx,
                )),
        )
        // Floating Right-Click / Long-Press M3 Expressive Context Menu Overlay (Bi-directional Spring)
        .when_some(ctx_overlay, |d, (mid, pos, is_pinned)| {
            d.child(render_context_menu_overlay(
                app.last_viewport_w,
                app.last_viewport_h,
                pane_left,
                drawer_inline,
                mid,
                pos,
                is_pinned,
                ctx_t,
                ctx_alpha,
                menu_open_seq,
                cx,
            ))
        })
        .into_any_element()
}

/// Enhanced GPU-painted liquid-meniscus typing wave:
/// Three organic squash-and-stretch droplets connected by a fluid surface-tension ribbon,
/// traveling crest sheen, and delicate specular glass highlights on a silky 1120ms cycle.
fn render_liquid_typing_canvas(orb_color: Rgba) -> AnyElement {
    div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(48.0))
        .h(px(20.0))
        .with_animation(
            "typing-liquid-wave",
            Animation::new(Duration::from_millis(1120)).repeat(),
            move |el, t| {
                let phase = t * std::f32::consts::TAU;
                el.child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let ox = f32::from(bounds.origin.x);
                            let oy = f32::from(bounds.origin.y);
                            let w = f32::from(bounds.size.width);
                            let h = f32::from(bounds.size.height);
                            let cy_base = oy + h * 0.56;
                            let spacing = w / 3.0;

                            let mut pts = [(0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32, 0.0_f32); 3];
                            for (i, slot) in pts.iter_mut().enumerate() {
                                let theta = phase - (i as f32) * 0.98;
                                let s = theta.sin();
                                let c = theta.cos();
                                // Asymmetric snappy-rise, liquid-glide crest (0..1)
                                let wave = (0.5 + 0.5 * s).powf(1.85);
                                let cx = ox + spacing * (i as f32 + 0.5) + c * 1.35;
                                let cy = cy_base + 2.0 - wave * 6.2;
                                let base_r = 2.85 + wave * 1.45;
                                // Motion-graphics squash & stretch synced to instantaneous velocity
                                let stretch = c.abs() * (0.5 + 0.5 * s).clamp(0.0, 1.0);
                                let squash = (1.0 - wave).powi(2);
                                let rx = base_r * (1.0 - stretch * 0.19 + squash * 0.15);
                                let ry = base_r * (1.0 + stretch * 0.25 - squash * 0.13);
                                *slot = (cx, cy, rx, ry, wave, base_r);
                            }

                            // 1. Fluid surface-tension meniscus ribbon connecting the 3 droplets
                            if let Some(ribbon) = build_meniscus_ribbon(
                                (pts[0].0, pts[0].1),
                                (pts[1].0, pts[1].1),
                                (pts[2].0, pts[2].1),
                                1.55 + 0.55 * pts[1].4,
                            ) {
                                window.paint_path(ribbon, orb_color.opacity(0.17));
                            }

                            // 2. Traveling liquid droplets with soft diffused crest & glass specular dot
                            for (cx, cy, rx, ry, wave, base_r) in pts {
                                let alpha = 0.38 + 0.62 * wave;
                                if wave > 0.18 {
                                    if let Some(sheen) =
                                        build_ellipse_path(cx, cy, rx * 1.65, ry * 1.65)
                                    {
                                        window.paint_path(sheen, orb_color.opacity(0.13 * wave));
                                    }
                                }
                                if let Some(dot) = build_ellipse_path(cx, cy, rx, ry) {
                                    window.paint_path(dot, orb_color.opacity(alpha));
                                }
                                if wave > 0.25 {
                                    let spec_r = (base_r * 0.30).max(0.8);
                                    if let Some(spec) = build_ellipse_path(
                                        cx - rx * 0.28,
                                        cy - ry * 0.28,
                                        spec_r,
                                        spec_r * 0.85,
                                    ) {
                                        window.paint_path(
                                            spec,
                                            gpui::rgba(0xFFFFFFFF).opacity(0.34 * wave),
                                        );
                                    }
                                }
                            }
                        },
                    )
                    .size_full(),
                )
            },
        )
        .into_any_element()
}

/// Exact 4-segment cubic Bezier ellipse path (kappa = 0.55228475) for smooth squash-and-stretch.
fn build_ellipse_path(cx: f32, cy: f32, rx: f32, ry: f32) -> Option<Path> {
    const K: f32 = 0.552_284_75;
    let krx = rx * K;
    let kry = ry * K;
    let mut path = PathBuilder::fill();
    path.move_to(point(px(cx), px(cy - ry)));
    path.cubic_bezier_to(
        point(px(cx + rx), px(cy)),
        point(px(cx + krx), px(cy - ry)),
        point(px(cx + rx), px(cy - kry)),
    );
    path.cubic_bezier_to(
        point(px(cx), px(cy + ry)),
        point(px(cx + rx), px(cy + kry)),
        point(px(cx + krx), px(cy + ry)),
    );
    path.cubic_bezier_to(
        point(px(cx - rx), px(cy)),
        point(px(cx - krx), px(cy + ry)),
        point(px(cx - rx), px(cy + kry)),
    );
    path.cubic_bezier_to(
        point(px(cx), px(cy - ry)),
        point(px(cx - rx), px(cy - kry)),
        point(px(cx - krx), px(cy - ry)),
    );
    path.close();
    path.build().ok()
}

/// Smooth tapered cubic-Bezier liquid bridge linking the three typing droplets.
fn build_meniscus_ribbon(
    p0: (f32, f32),
    p1: (f32, f32),
    p2: (f32, f32),
    half_h: f32,
) -> Option<Path> {
    let mut path = PathBuilder::fill();
    let mid01_x = (p0.0 + p1.0) * 0.5;
    let mid12_x = (p1.0 + p2.0) * 0.5;
    let waist = half_h * 0.52;
    path.move_to(point(px(p0.0), px(p0.1 - half_h * 0.72)));
    path.cubic_bezier_to(
        point(px(p1.0), px(p1.1 - half_h)),
        point(px(mid01_x), px(p0.1 - waist)),
        point(px(mid01_x), px(p1.1 - waist)),
    );
    path.cubic_bezier_to(
        point(px(p2.0), px(p2.1 - half_h * 0.72)),
        point(px(mid12_x), px(p1.1 - waist)),
        point(px(mid12_x), px(p2.1 - waist)),
    );
    path.line_to(point(px(p2.0), px(p2.1 + half_h * 0.72)));
    path.cubic_bezier_to(
        point(px(p1.0), px(p1.1 + half_h)),
        point(px(mid12_x), px(p2.1 + waist)),
        point(px(mid12_x), px(p1.1 + waist)),
    );
    path.cubic_bezier_to(
        point(px(p0.0), px(p0.1 + half_h * 0.72)),
        point(px(mid01_x), px(p1.1 + waist)),
        point(px(mid01_x), px(p0.1 + waist)),
    );
    path.close();
    path.build().ok()
}

/// Compact, chubby-rounded GPU cubic Bezier bubble tail matching the exact Google Messages /
/// M3 Expressive reference silhouette: straight vertical wall down to a tight concave neck,
/// flaring only 4px outward into a plump, softly rounded little foot along the flat bottom edge.
fn render_bubble_tail(is_out: bool, fill: Rgba) -> AnyElement {
    let container = div()
        .absolute()
        .bottom_0()
        .w(px(10.0))
        .h(px(11.0))
        .when(is_out, |d| d.right(px(-4.0)))
        .when(!is_out, |d| d.left(px(-4.0)));

    container
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let ox = bounds.origin.x;
                    let oy = bounds.origin.y;
                    let sx = f32::from(bounds.size.width) / 10.0;
                    let sy = f32::from(bounds.size.height) / 11.0;
                    let pt = |x: f32, y: f32| {
                        let lx = if is_out { 10.0 - x } else { x };
                        point(ox + px(lx * sx), oy + px(y * sy))
                    };

                    let mut path = PathBuilder::fill();
                    // Interior overlap (x = 4..10) seals the 3px bubble corner with zero HiDPI seam
                    path.move_to(pt(6.5, 0.0));
                    path.line_to(pt(4.0, 0.0));
                    path.line_to(pt(4.0, 2.2));
                    // Snug concave neck flaring into the plump rounded upper shoulder of the foot
                    path.cubic_bezier_to(pt(1.4, 6.2), pt(4.0, 4.7), pt(2.9, 5.7));
                    // Plump, soft circular-like outer tip (radius ~2.4px)
                    path.cubic_bezier_to(pt(0.0, 8.6), pt(0.45, 6.6), pt(0.0, 7.45));
                    // Rounded bottom corner turning flush onto the flat bottom edge of the bubble
                    path.cubic_bezier_to(pt(2.6, 11.0), pt(0.0, 10.0), pt(1.05, 11.0));
                    path.line_to(pt(10.0, 11.0));
                    path.line_to(pt(10.0, 0.0));
                    path.close();

                    if let Ok(built) = path.build() {
                        window.paint_path(built, fill);
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

fn render_message_item(
    view: &Entity<HushpeerApp>,
    conv_id: ConvId,
    idx: usize,
    msg_total: usize,
    top_pad: Pixels,
    bottom_pad: Pixels,
    wrap_width_px: f32,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let (
        msg,
        is_group,
        show_date,
        raw_text,
        cached_text,
        sender_name,
        sender_initials,
        tone_slot,
        reply_snippet,
        reactions,
        is_search_hit,
        should_animate_enter,
        swipe_target_dx,
        heart_burst_seq,
        voice_pb,
        voice_speed_idx,
        is_video_playing,
    ) = {
        let app = view.read(cx);
        let Some(conv) = app.store.conv(conv_id) else {
            return div().into_any_element();
        };
        if idx >= conv.messages.len() {
            return div().into_any_element();
        }
        let msg = conv.messages[idx];
        let is_group = conv.is_group();
        let show_date = idx == 0
            || date_day_bucket(conv.messages[idx - 1].timestamp_sec)
                != date_day_bucket(msg.timestamp_sec);

        let raw = app.store.arena.get(msg.text_span()).to_string();
        let cached_text: SharedString = raw.clone().into();

        let sender_user = app.store.user(msg.sender_id());
        let sender_name: SharedString = sender_user
            .map(|u| {
                u.name
                    .split_whitespace()
                    .next()
                    .unwrap_or(&u.name)
                    .to_string()
                    .into()
            })
            .unwrap_or_else(|| "User".into());
        let sender_initials: SharedString = sender_user
            .map(|u| u.initials.clone().into())
            .unwrap_or_else(|| "??".into());
        let tone_slot = sender_user.map_or(0, |u| u.tone_slot);

        let reply_snippet: Option<(usize, String, String)> = msg.reply_to_id().and_then(|rid| {
            conv.find_msg_index(rid).map(|ridx| {
                let rm = &conv.messages[ridx];
                let rwho = app
                    .store
                    .user(rm.sender_id())
                    .map_or("User", |u| u.name.as_str())
                    .to_string();
                let r_raw = app.store.arena.get(rm.text_span());
                let rtxt = summarize_message_preview(rm.kind(), r_raw);
                (ridx, rwho, rtxt)
            })
        });

        let reactions: Vec<(u8, u16, bool)> = conv
            .reactions
            .get(&msg.id)
            .map(|list| {
                list.iter()
                    .map(|r| (r.emoji_idx, r.count, r.reacted_by_me))
                    .collect()
            })
            .unwrap_or_default();

        let is_search_hit = !app.search_hits.is_empty()
            && app.search_hits.get(app.search_cursor).copied() == Some(idx);
        let should_animate_enter = app
            .fresh_msg_times
            .get(&msg.id)
            .is_some_and(|at| at.elapsed() < Duration::from_millis(650));
        let swipe_target_dx = app
            .active_swipe
            .filter(|(id, _, _)| *id == msg.msg_id())
            .map_or(0.0, |(_, _, dx)| dx);
        let heart_burst_seq = app
            .quick_react_burst
            .filter(|(id, _)| *id == msg.msg_id())
            .map(|(_, seq)| seq);
        let voice_speed_idx = app.voice_playback_speed_idx;
        let voice_speed =
            VOICE_PLAYBACK_SPEEDS[voice_speed_idx % VOICE_PLAYBACK_SPEEDS.len()];
        let voice_pb = app
            .voice_playback
            .as_ref()
            .filter(|pb| pb.msg_id == msg.msg_id())
            .map(|pb| {
                let total_ms = (pb.duration_sec.max(1) as f32) * 1000.0;
                let elapsed_ms = pb.live_elapsed_ms(voice_speed);
                let progress = (elapsed_ms / total_ms).clamp(0.0, 1.0);
                let elapsed_sec = ((elapsed_ms / 1000.0).floor() as u16).min(pb.duration_sec);
                (pb.playing, progress, elapsed_sec)
            });
        let is_video_playing = app.playing_video_msg == Some(msg.msg_id());

        (
            msg,
            is_group,
            show_date,
            raw,
            cached_text,
            sender_name,
            sender_initials,
            tone_slot,
            reply_snippet,
            reactions,
            is_search_hit,
            should_animate_enter,
            swipe_target_dx,
            heart_burst_seq,
            voice_pb,
            voice_speed_idx,
            is_video_playing,
        )
    };

    let is_out = msg.is_outgoing();
    let kind = msg.kind();
    let chain = msg.chain();
    let msg_id = msg.msg_id();

    let show_sender_header =
        is_group && !is_out && matches!(chain, ChainPos::Single | ChainPos::First);
    let show_group_avatar =
        is_group && !is_out && matches!(chain, ChainPos::Single | ChainPos::Last);

    // M3E FastSpatial swipe-to-reply offset + smooth spring snapback
    let smooth_dx = motion::token_value(
        ("swipe-x", msg.id),
        swipe_target_dx,
        MotionToken::FastSpatial,
        window,
        cx,
    );
    let swipe_active = smooth_dx.abs() > 2.0;
    let swipe_triggered = smooth_dx.abs() >= 40.0;

    let mut row = div()
        .id(("msg-row", msg.id))
        .relative()
        .flex()
        .flex_col()
        .w_full()
        .pl(px(22.0))
        .pr(px(28.0))
        .when(idx == 0, |d| d.pt(top_pad))
        .when(idx + 1 == msg_total, |d| d.pb(bottom_pad))
        .when(is_search_hit, |d| {
            d.bg(color(ColorRole::TERTIARY_CONTAINER).opacity(0.3))
                .rounded(px(14.0))
        });

    if show_date {
        row = row.child(
            div()
                .flex()
                .justify_center()
                .py(px(10.0))
                .child(
                    div()
                        .px(px(12.0))
                        .py(px(3.0))
                        .rounded_full()
                        .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                        .border_1()
                        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.35))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                        .child(format_day_pill(msg.timestamp_sec)),
                ),
        );
    }

    if kind == MsgKind::SystemEvent {
        row = row.child(
            div()
                .flex()
                .justify_center()
                .py(px(6.0))
                .child(
                    div()
                        .px(px(12.0))
                        .py(px(4.0))
                        .rounded_full()
                        .bg(color(ColorRole::SURFACE_CONTAINER))
                        .text_size(px(11.5))
                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                        .child(cached_text),
                ),
        );
        return maybe_animate_entrance(row, msg.id, false, should_animate_enter);
    }

    // Swipe-to-Reply spring indicator
    let swipe_badge = swipe_active.then(|| {
        let ratio = (smooth_dx.abs() / 42.0).clamp(0.2, 1.0);
        let badge = div()
            .flex()
            .items_center()
            .justify_center()
            .size(px(28.0 * ratio.max(0.75)))
            .rounded_full()
            .bg(if swipe_triggered {
                color(ColorRole::PRIMARY)
            } else {
                color(ColorRole::SECONDARY_CONTAINER)
            })
            .child(
                gpui_kit_material::icons::Icon::from(Symbol::REPLY)
                    .size(px(16.0))
                    .color(if swipe_triggered {
                        color(ColorRole::ON_PRIMARY)
                    } else {
                        color(ColorRole::ON_SECONDARY_CONTAINER)
                    }),
            );
        if smooth_dx > 0.0 {
            div().absolute().left(px(6.0)).top(px(14.0)).child(badge)
        } else {
            div().absolute().right(px(6.0)).top(px(14.0)).child(badge)
        }
    });

    // Heart burst overlay when double-tapped / double-clicked
    let burst_badge = heart_burst_seq.map(|seq| {
        let sp = motion::curve(MotionToken::FastSpatial);
        div()
            .absolute()
            .when(is_out, |d| d.right(px(12.0)))
            .when(!is_out, |d| d.left(px(42.0)))
            .top(px(-8.0))
            .text_size(px(22.0))
            .child("❤️")
            .with_animation(
                ("heart-burst", seq),
                Animation::new(sp.duration()).with_easing(sp.ease()),
                |el, p| {
                    let s = p.clamp(0.0, 1.2);
                    el.opacity((1.25 - p).clamp(0.0, 1.0))
                        .mt(px(-14.0 * s))
                },
            )
    });

    // Helper closures for pointer interactions (click / double-click / right-click / long-press / drag)
    let v_down = view.clone();
    let v_rdown = view.clone();
    let v_click = view.clone();

    if kind.is_funky() {
        let tint = if is_out {
            Some(color(ColorRole::PRIMARY))
        } else {
            Some(color(ColorRole::TERTIARY))
        };
        let word_el = div()
            .id(("funky-hit", msg.id))
            .relative()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                v_down.update(cx, |this, cx| {
                    this.begin_message_press(msg_id, e.position, cx);
                });
            })
            .on_mouse_down(MouseButton::Right, move |e, _, cx| {
                cx.stop_propagation();
                v_rdown.update(cx, |this, cx| {
                    this.open_context_menu(msg_id, e.position, cx);
                });
            })
            .on_click(move |e: &ClickEvent, _, cx| {
                if e.click_count() >= 2 {
                    v_click.update(cx, |this, cx| {
                        this.trigger_double_tap_heart(msg_id, cx);
                    });
                }
            })
            .child(funky_type::render_funky_word(
                ("fw", msg.id),
                &raw_text,
                kind,
                is_out,
                tint,
            ))
            .children(burst_badge);

        let animated_word: AnyElement = if should_animate_enter {
            let sp = if is_out {
                MSG_SEND_SPRING
            } else {
                MSG_RECV_SPRING
            };
            let dur = sp.duration().min(Duration::from_millis(if is_out {
                390
            } else {
                420
            }));
            let dx_start = if is_out { 18.0 } else { -26.0 };
            let dy_start = if is_out { 36.0 } else { 20.0 };
            let dir = if is_out { 1.0_f32 } else { -1.0_f32 };
            word_el
                .with_animation(
                    ("funky-spring-in", msg.id),
                    Animation::new(dur),
                    move |el, t| {
                        let s = sp.ease()(t);
                        let fade_u = (t * 7.5).clamp(0.0, 1.0);
                        let fade = fade_u * fade_u * (3.0 - 2.0 * fade_u);
                        let wobble = (-7.2 * t).exp() * (t * 25.0).sin() * 3.8 * dir;
                        el.top(px((1.0 - s) * dy_start))
                            .left(px((1.0 - s) * dx_start + wobble))
                            .opacity(fade)
                    },
                )
                .into_any_element()
        } else {
            word_el.into_any_element()
        };

        let funky_row = div()
            .flex()
            .flex_col()
            .w_full()
            .pt(px(6.0))
            .pb(px(10.0))
            .when(smooth_dx > 0.0, |d| d.pl(px(smooth_dx)))
            .when(smooth_dx < 0.0, |d| d.pr(px(-smooth_dx)))
            .children(swipe_badge)
            .when(show_sender_header, |d| {
                d.child(
                    div()
                        .pl(px(38.0))
                        .pb(px(2.0))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                        .child(sender_name.clone()),
                )
            })
            .when_some(reply_snippet, |d, (ridx, rwho, rtxt)| {
                let vr = view.clone();
                d.child(
                    div()
                        .flex()
                        .w_full()
                        .when(is_out, |x| x.justify_end())
                        .pb(px(4.0))
                        .child(render_reply_pill(ridx, rwho, rtxt, vr)),
                )
            })
            .child(
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .w_full()
                    .gap(px(8.0))
                    .when(is_out, |d| d.justify_end())
                    .child(animated_word),
            )
            .when(!reactions.is_empty(), |d| {
                d.child(render_reactions_row(msg_id, is_out, &reactions, view.clone()))
            });

        row = row.child(funky_row);
        return row.into_any_element();
    }

    // Regular / MediaAttachment / VoiceNote M3 Expressive Bubble
    let (bubble_bg, bubble_fg, accent_col) = if is_out {
        (
            color(ColorRole::PRIMARY),
            color(ColorRole::ON_PRIMARY),
            color(ColorRole::ON_PRIMARY),
        )
    } else {
        member_bubble_colors(tone_slot)
    };

    let has_tail = matches!(chain, ChainPos::Single | ChainPos::Last);
    let (tl, tr, br, bl) = bubble_radii(is_out, chain);
    let bottom_gap = match chain {
        ChainPos::First | ChainPos::Middle => px(3.0),
        ChainPos::Single | ChainPos::Last => px(11.0),
    };
    let time_str = format_short_time(msg.timestamp_sec);
    let decoded_att = AttachmentData::decode(kind, &raw_text);
    let is_rich_card = decoded_att.is_some();

    let bubble_surface_bg = if is_rich_card && !is_out {
        color(ColorRole::SURFACE_CONTAINER_HIGH)
    } else {
        bubble_bg
    };
    let bubble_text_fg = if is_rich_card && !is_out {
        color(ColorRole::ON_SURFACE)
    } else {
        bubble_fg
    };

    let bubble_max_w = (wrap_width_px * 0.78).clamp(240.0, 520.0);
    let media_inner_w = (bubble_max_w - 30.0).clamp(210.0, 300.0);

    let body_content: AnyElement = if let Some((att, caption)) = decoded_att {
        render_attachment_body(
            msg_id,
            att,
            caption,
            is_out,
            voice_pb,
            voice_speed_idx,
            is_video_playing,
            media_inner_w,
            bubble_text_fg,
            view.clone(),
        )
    } else {
        div()
            .text_size(px(14.0))
            .line_height(px(20.0))
            .whitespace_normal()
            .child(cached_text)
            .into_any_element()
    };

    let bubble = div()
        .id(("bubble", msg.id))
        .relative()
        .flex()
        .flex_col()
        .max_w(px(bubble_max_w))
        .px(px(14.0))
        .py(px(9.0))
        .rounded_tl(tl)
        .rounded_tr(tr)
        .rounded_br(br)
        .rounded_bl(bl)
        .bg(bubble_surface_bg)
        .when(is_rich_card && !has_tail, |d| d.shadow(elevation::level(1)))
        .when(has_tail, |d| d.child(render_bubble_tail(is_out, bubble_surface_bg)))
        .text_color(bubble_text_fg)
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |e, _, cx| {
            v_down.update(cx, |this, cx| {
                this.begin_message_press(msg_id, e.position, cx);
            });
        })
        .on_mouse_down(MouseButton::Right, move |e, _, cx| {
            cx.stop_propagation();
            v_rdown.update(cx, |this, cx| {
                this.open_context_menu(msg_id, e.position, cx);
            });
        })
        .on_click(move |e: &ClickEvent, _, cx| {
            if e.click_count() >= 2 {
                v_click.update(cx, |this, cx| {
                    this.trigger_double_tap_heart(msg_id, cx);
                });
            }
        })
        .when_some(reply_snippet, |d, (ridx, rwho, rtxt)| {
            let v_rep = view.clone();
            d.child(
                div()
                    .id(("b-reply", msg.id))
                    .mb(px(6.0))
                    .px(px(10.0))
                    .py(px(5.0))
                    .rounded(px(10.0))
                    .bg(color(ColorRole::SURFACE).opacity(0.24))
                    .border_l_2()
                    .border_color(accent_col)
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        v_rep.update(cx, |this, cx| {
                            this.jump_to_message_index(ridx, cx);
                        });
                    })
                    .child(
                        div()
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .child(rwho),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(11.5))
                            .opacity(0.88)
                            .child(rtxt),
                    ),
            )
        })
        .child(body_content)
        .child(
            div()
                .flex()
                .items_center()
                .justify_end()
                .gap(px(4.0))
                .pt(px(3.0))
                .opacity(0.75)
                .when(msg.is_pinned(), |x| {
                    x.child(
                        gpui_kit_material::icons::Icon::from(Symbol::KEEP)
                            .size(px(11.0))
                            .color(bubble_text_fg),
                    )
                })
                .child(div().text_size(px(10.0)).child(time_str))
                .when(is_out, |x| {
                    let delivery = msg.delivery();
                    let label = match delivery {
                        DeliveryState::Sending => "·",
                        DeliveryState::Sent => "✓",
                        DeliveryState::Delivered | DeliveryState::Read => "✓✓",
                    };
                    let tick_el = div()
                        .relative()
                        .text_size(px(10.0))
                        .font_weight(FontWeight::BOLD)
                        .child(label);
                    if should_animate_enter {
                        let sp = MSG_AVATAR_SPRING;
                        x.child(tick_el.with_animation(
                            ("deliv-pop", (msg.id as u64) * 8 + delivery as u64),
                            Animation::new(sp.duration()).with_easing(sp.ease()),
                            |el, s| {
                                el.top(px((1.0 - s) * 4.0))
                                    .opacity(s.clamp(0.0, 1.0))
                            },
                        ))
                    } else {
                        x.child(tick_el)
                    }
                }),
        )
        .children(burst_badge);

    let bubble_el: AnyElement = if should_animate_enter {
        let tl_f = f32::from(tl);
        let tr_f = f32::from(tr);
        let br_f = f32::from(br);
        let bl_f = f32::from(bl);
        if is_out {
            let sp = MSG_SEND_SPRING;
            let dur = sp.duration().min(Duration::from_millis(400));
            bubble
                .with_animation(
                    ("msg-send-spring", msg.id),
                    Animation::new(dur),
                    move |el, t| {
                        let s = sp.ease()(t);
                        let s_next = sp.ease()((t + 0.014).min(1.0));
                        let speed = ((s_next - s) / 0.014).abs();
                        // Instant silky fade-in (~55ms) so launch feels razor-fast, never sluggish
                        let fade_u = (t * 7.5).clamp(0.0, 1.0);
                        let fade = fade_u * fade_u * (3.0 - 2.0 * fade_u);
                        // Velocity-coupled directional shutter motion blur (zero glow halo!)
                        let blur = ((speed - 0.85) / 5.2).clamp(0.0, 1.0) * (1.0 - t).powf(1.35);
                        // Elastic gelatinous bubble wobble on landing (zero padding reflow!)
                        let wobble = (-7.2 * t).exp() * (t * 25.0).sin();
                        let dy = (1.0 - s) * 38.0 + (-8.2 * t).exp() * (t * 25.0 - 0.85).sin() * 1.8;
                        let dx = (1.0 - s) * 16.0 + wobble * 3.4;
                        let r_wob = wobble * 4.4;
                        el.top(px(dy))
                            .left(px(dx))
                            .rounded_tl(px((tl_f + r_wob).clamp(4.0, 26.0)))
                            .rounded_tr(px((tr_f - r_wob).clamp(4.0, 26.0)))
                            .rounded_br(px((br_f + r_wob * 0.55).clamp(2.5, 24.0)))
                            .rounded_bl(px((bl_f - r_wob * 0.55).clamp(4.0, 26.0)))
                            .opacity(fade)
                            .when(blur > 0.025, |d| {
                                d.shadow(vec![
                                    BoxShadow {
                                        color: bubble_surface_bg.opacity(0.36 * blur).into(),
                                        offset: point(px(4.5 * blur), px(9.5 * blur)),
                                        blur_radius: px(5.0 * blur),
                                        spread_radius: px(-1.5),
                                        inset: false,
                                    },
                                    BoxShadow {
                                        color: bubble_surface_bg.opacity(0.18 * blur).into(),
                                        offset: point(px(8.5 * blur), px(16.5 * blur)),
                                        blur_radius: px(8.5 * blur),
                                        spread_radius: px(-2.0),
                                        inset: false,
                                    },
                                ])
                            })
                    },
                )
                .into_any_element()
        } else {
            let sp = MSG_RECV_SPRING;
            let dur = sp.duration().min(Duration::from_millis(430));
            bubble
                .with_animation(
                    ("msg-recv-spring", msg.id),
                    Animation::new(dur),
                    move |el, t| {
                        let s = sp.ease()(t);
                        let s_next = sp.ease()((t + 0.014).min(1.0));
                        let speed = ((s_next - s) / 0.014).abs();
                        let fade_u = (t * 7.2).clamp(0.0, 1.0);
                        let fade = fade_u * fade_u * (3.0 - 2.0 * fade_u);
                        // Velocity-coupled directional shutter motion blur strictly trailing left-down
                        let blur = ((speed - 0.85) / 5.2).clamp(0.0, 1.0) * (1.0 - t).powf(1.35);
                        // Elastic bubble wobble (diagonal corner jiggle + micro horizontal slosh)
                        let wobble = (-6.8 * t).exp() * (t * 24.0).sin();
                        let dy = (1.0 - s) * 18.0 + (-7.8 * t).exp() * (t * 24.0 - 0.8).sin() * 1.6;
                        let dx = -(1.0 - s) * 28.0 - wobble * 3.8;
                        let r_wob = wobble * 4.4;
                        el.top(px(dy))
                            .left(px(dx))
                            .rounded_tl(px((tl_f - r_wob).clamp(4.0, 26.0)))
                            .rounded_tr(px((tr_f + r_wob).clamp(4.0, 26.0)))
                            .rounded_br(px((br_f - r_wob * 0.55).clamp(4.0, 26.0)))
                            .rounded_bl(px((bl_f + r_wob * 0.55).clamp(2.5, 24.0)))
                            .opacity(fade)
                            .when(blur > 0.025, |d| {
                                d.shadow(vec![
                                    BoxShadow {
                                        color: bubble_surface_bg.opacity(0.36 * blur).into(),
                                        offset: point(px(-9.0 * blur), px(5.0 * blur)),
                                        blur_radius: px(5.0 * blur),
                                        spread_radius: px(-1.5),
                                        inset: false,
                                    },
                                    BoxShadow {
                                        color: bubble_surface_bg.opacity(0.18 * blur).into(),
                                        offset: point(px(-15.5 * blur), px(9.0 * blur)),
                                        blur_radius: px(8.5 * blur),
                                        spread_radius: px(-2.0),
                                        inset: false,
                                    },
                                ])
                            })
                    },
                )
                .into_any_element()
        }
    } else {
        bubble.into_any_element()
    };

    let bubble_row = div()
        .relative()
        .flex()
        .items_end()
        .w_full()
        .gap(px(8.0))
        .when(smooth_dx > 0.0, |d| d.pl(px(smooth_dx)))
        .when(smooth_dx < 0.0, |d| d.pr(px(-smooth_dx)))
        .when(is_out, |d| d.justify_end())
        .children(swipe_badge)
        .when(is_group && !is_out, |d| {
            d.child(if show_group_avatar {
                let av = render_tonal_avatar(("msg-av", msg.id), sender_initials, tone_slot, 30.0, None);
                if should_animate_enter {
                    let sp = MSG_AVATAR_SPRING;
                    div()
                        .relative()
                        .flex_shrink_0()
                        .child(av)
                        .with_animation(
                            ("msg-av-pop", msg.id),
                            Animation::new(sp.duration()),
                            move |el, t| {
                                let s = sp.ease()(t);
                                el.top(px((1.0 - s) * 26.0))
                                    .opacity((t * 4.2).clamp(0.0, 1.0))
                            },
                        )
                        .into_any_element()
                } else {
                    av.into_any_element()
                }
            } else if msg.has_badge_highlight() {
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(30.0))
                    .flex_shrink_0()
                    .child(
                        MaterialShape::new(("msg-shape", msg.id), ShapeKind::Sunny)
                            .size(22.0)
                            .color(ColorRole::TERTIARY),
                    )
                    .into_any_element()
            } else {
                div().w(px(30.0)).flex_shrink_0().into_any_element()
            })
        })
        .child(bubble_el);

    row = row
        .pb(bottom_gap)
        .when(show_sender_header, |d| {
            d.child(
                div()
                    .pl(px(38.0))
                    .pb(px(3.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                    .child(sender_name),
            )
        })
        .child(bubble_row)
        .when(!reactions.is_empty(), |d| {
            d.child(render_reactions_row(msg_id, is_out, &reactions, view.clone()))
        });

    row.into_any_element()
}

fn maybe_animate_entrance(
    row: Stateful<Div>,
    msg_id: u32,
    is_out: bool,
    should_animate: bool,
) -> AnyElement {
    if !should_animate {
        return row.into_any_element();
    }
    let sp = if is_out {
        MSG_SEND_SPRING
    } else {
        MSG_RECV_SPRING
    };
    row.with_animation(
        ("msg-sys-in", msg_id),
        Animation::new(sp.duration()),
        move |el, t| {
            let s = sp.ease()(t);
            let fade = (t * 3.0).clamp(0.0, 1.0);
            el.top(px((1.0 - s) * 14.0)).opacity(fade)
        },
    )
    .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_attachment_body(
    msg_id: MsgId,
    att: AttachmentData,
    caption: &str,
    is_out: bool,
    voice_pb: Option<(bool, f32, u16)>,
    voice_speed_idx: usize,
    is_video_playing: bool,
    media_inner_w: f32,
    fg: Rgba,
    view: Entity<HushpeerApp>,
) -> AnyElement {
    let caption_el = (!caption.is_empty()).then(|| {
        div()
            .pt(px(6.0))
            .text_size(px(13.5))
            .line_height(px(19.0))
            .whitespace_normal()
            .text_color(fg)
            .child(caption.to_string())
    });

    match att {
        AttachmentData::Photo {
            path,
            name,
            size_label,
        } => {
            let card_w = media_inner_w.min(272.0);
            let has_real_file = !path.is_empty() && PathBuf::from(&path).exists();
            let media_box: AnyElement = if has_real_file {
                img(PathBuf::from(path))
                    .w(px(card_w))
                    .h(px((card_w * 0.62).clamp(132.0, 172.0)))
                    .rounded(px(14.0))
                    .object_fit(ObjectFit::Cover)
                    .into_any_element()
            } else {
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .w(px(card_w))
                    .h(px((card_w * 0.56).clamp(124.0, 154.0)))
                    .rounded(px(14.0))
                    .bg(color(ColorRole::TERTIARY_CONTAINER))
                    .gap(px(8.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(48.0))
                            .rounded(px(16.0))
                            .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST).opacity(0.65))
                            .child(
                                gpui_kit_material::icons::Icon::from(Symbol::IMAGE)
                                    .size(px(24.0))
                                    .color(color(ColorRole::PRIMARY)),
                            ),
                    )
                    .child(
                        div()
                            .px(px(10.0))
                            .py(px(3.5))
                            .rounded_full()
                            .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST).opacity(0.88))
                            .text_size(px(11.0))
                            .font_weight(FontWeight::BOLD)
                            .text_color(color(ColorRole::ON_SURFACE))
                            .child(format!("{name} · {size_label}")),
                    )
                    .into_any_element()
            };

            div()
                .flex()
                .flex_col()
                .child(media_box)
                .children(caption_el)
                .into_any_element()
        }

        AttachmentData::Video {
            path: _,
            name,
            size_label,
            duration_sec,
        } => {
            let v_vid = view;
            let card_w = media_inner_w.min(276.0);
            let card_h = (card_w * 0.58).clamp(134.0, 160.0);
            let dur_label = format!("{:01}:{:02}", duration_sec / 60, duration_sec % 60);
            let cinema_bg = blend(rgb(0x13111c), color(ColorRole::PRIMARY_CONTAINER), 0.16);
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(("vid-card", msg_id.0))
                        .relative()
                        .flex()
                        .flex_col()
                        .justify_between()
                        .w(px(card_w))
                        .h(px(card_h))
                        .p(px(10.0))
                        .rounded(px(14.0))
                        .bg(cinema_bg)
                        .border_1()
                        .border_color(color(ColorRole::PRIMARY).opacity(if is_video_playing {
                            0.65
                        } else {
                            0.24
                        }))
                        .overflow_hidden()
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            v_vid.update(cx, |this, cx| {
                                this.toggle_video_play(msg_id, cx);
                            });
                        })
                        // Top metadata pills
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .w_full()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .px(px(8.0))
                                        .py(px(3.0))
                                        .rounded_full()
                                        .bg(gpui::black().opacity(0.55))
                                        .child(
                                            gpui_kit_material::icons::Icon::from(Symbol::VIDEOCAM)
                                                .size(px(12.5))
                                                .color(if is_video_playing {
                                                    color(ColorRole::PRIMARY)
                                                } else {
                                                    rgb(0xf4f0ff)
                                                }),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(0xf4f0ff))
                                                .child(if is_video_playing {
                                                    format!("PLAYING · {dur_label}")
                                                } else {
                                                    format!("VIDEO · {dur_label}")
                                                }),
                                        ),
                                )
                                .child(
                                    div()
                                        .px(px(7.5))
                                        .py(px(2.5))
                                        .rounded_full()
                                        .bg(gpui::black().opacity(0.5))
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(0xd8d2e6))
                                        .child(size_label),
                                ),
                        )
                        // Center play/pause frosted trigger
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .w_full()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(46.0))
                                        .rounded_full()
                                        .bg(if is_video_playing {
                                            color(ColorRole::PRIMARY)
                                        } else {
                                            rgb(0xffffff).opacity(0.22)
                                        })
                                        .border_1()
                                        .border_color(gpui::white().opacity(0.35))
                                        .child(
                                            gpui_kit_material::icons::Icon::from(
                                                if is_video_playing {
                                                    Symbol::PAUSE
                                                } else {
                                                    Symbol::PLAY_ARROW
                                                },
                                            )
                                            .size(px(26.0))
                                            .color(if is_video_playing {
                                                color(ColorRole::ON_PRIMARY)
                                            } else {
                                                rgb(0xffffff)
                                            }),
                                        ),
                                ),
                        )
                        // Bottom filename & scrubber bar
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .w_full()
                                .gap(px(5.0))
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(0xf4f0ff))
                                        .child(name),
                                )
                                .child(
                                    div()
                                        .relative()
                                        .w_full()
                                        .h(px(3.5))
                                        .rounded_full()
                                        .bg(gpui::white().opacity(0.22))
                                        .overflow_hidden()
                                        .when(is_video_playing, |d| {
                                            d.child(
                                                div()
                                                    .h_full()
                                                    .rounded_full()
                                                    .bg(color(ColorRole::PRIMARY))
                                                    .with_animation(
                                                        ("vid-scrub", msg_id.0),
                                                        Animation::new(Duration::from_secs(
                                                            (duration_sec as u64).clamp(4, 30),
                                                        ))
                                                        .repeat(),
                                                        |el, t| el.w(relative(t.clamp(0.05, 1.0))),
                                                    ),
                                            )
                                        }),
                                ),
                        ),
                )
                .children(caption_el)
                .into_any_element()
        }

        AttachmentData::Voice { duration_sec, bars } => {
            let v_play = view.clone();
            let v_speed = view;
            let is_playing = voice_pb.is_some_and(|(playing, _, _)| playing);
            let progress = voice_pb.map_or(0.0, |(_, p, _)| p);
            let elapsed_sec = voice_pb.map_or(0, |(_, _, e)| e);
            let speed_idx = voice_speed_idx % VOICE_PLAYBACK_SPEEDS.len();
            let speed_mult = VOICE_PLAYBACK_SPEEDS[speed_idx];
            let speed_text = voice_speed_label(speed_idx);
            let boosted = speed_idx > 0;

            let bar_color = if is_out {
                fg
            } else {
                color(ColorRole::PRIMARY)
            };
            let dur_text = if voice_pb.is_some() {
                format!(
                    "{:01}:{:02} / {:01}:{:02}",
                    elapsed_sec / 60,
                    elapsed_sec % 60,
                    duration_sec / 60,
                    duration_sec % 60
                )
            } else {
                format!("{:01}:{:02}", duration_sec / 60, duration_sec % 60)
            };
            let wave_period_ms = ((650.0 / speed_mult).round() as u64).clamp(260, 700);

            let speed_pill_bg = if boosted {
                if is_out {
                    color(ColorRole::SURFACE).opacity(0.32)
                } else {
                    color(ColorRole::PRIMARY_CONTAINER)
                }
            } else if is_out {
                color(ColorRole::SURFACE).opacity(0.18)
            } else {
                color(ColorRole::SURFACE_CONTAINER_HIGHEST)
            };
            let speed_pill_fg = if boosted && !is_out {
                color(ColorRole::ON_PRIMARY_CONTAINER)
            } else {
                fg
            };

            let voice_w = media_inner_w.min(280.0);
            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(9.0))
                        .w(px(voice_w))
                        // Play / Pause circle button
                        .child(
                            div()
                                .id(("voice-play", msg_id.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .size(px(34.0))
                                .rounded_full()
                                .bg(color(ColorRole::SURFACE).opacity(if is_out { 0.25 } else { 0.7 }))
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.88))
                                .child(
                                    gpui_kit_material::icons::Icon::from(if is_playing {
                                        Symbol::PAUSE
                                    } else {
                                        Symbol::PLAY_ARROW
                                    })
                                    .size(px(19.0))
                                    .color(fg),
                                )
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    v_play.update(cx, |this, cx| {
                                        this.toggle_voice_play(msg_id, duration_sec, cx);
                                    });
                                }),
                        )
                        // Waveform + elapsed/total duration stack
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(3.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .w_full()
                                        .h(px(24.0))
                                        .gap(px(2.0))
                                        .overflow_hidden()
                                        .children(bars.into_iter().enumerate().map(|(bi, level)| {
                                            let base_h = (level as f32 * 1.45).clamp(4.0, 23.0);
                                            let bar_frac = (bi as f32 + 0.5) / 16.0;
                                            let played = voice_pb.is_some() && bar_frac <= progress;
                                            let opacity = if voice_pb.is_some() {
                                                if played { 0.98 } else { 0.34 }
                                            } else if bi % 2 == 0 {
                                                0.90
                                            } else {
                                                0.64
                                            };
                                            let bar = div()
                                                .w(px(2.5))
                                                .h(px(base_h))
                                                .rounded_full()
                                                .bg(bar_color.opacity(opacity));
                                            if is_playing {
                                                bar.with_animation(
                                                    (
                                                        "vbar",
                                                        (msg_id.0 as usize) * 64
                                                            + speed_idx * 20
                                                            + bi,
                                                    ),
                                                    Animation::new(Duration::from_millis(
                                                        wave_period_ms,
                                                    ))
                                                    .repeat(),
                                                    move |el, t| {
                                                        let s = (((t + bi as f32 * 0.14) % 1.0)
                                                            * std::f32::consts::TAU)
                                                            .sin()
                                                            .abs();
                                                        el.h(px(
                                                            (base_h * (0.45 + 0.7 * s))
                                                                .clamp(4.0, 24.0),
                                                        ))
                                                    },
                                                )
                                                .into_any_element()
                                            } else {
                                                bar.into_any_element()
                                            }
                                        })),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(fg.opacity(0.84))
                                                .child(dur_text),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(10.0))
                                                .text_color(fg.opacity(0.65))
                                                .child(if is_playing {
                                                    "Listening"
                                                } else {
                                                    "Voice note"
                                                }),
                                        ),
                                ),
                        )
                        // Interactive Playback Speed Toggle Pill (1× / 1.5× / 2×)
                        .child(
                            div()
                                .id(("voice-spd", msg_id.0))
                                .flex()
                                .items_center()
                                .justify_center()
                                .flex_shrink_0()
                                .min_w(px(36.0))
                                .h(px(26.0))
                                .px(px(8.0))
                                .rounded_full()
                                .bg(speed_pill_bg)
                                .border_1()
                                .border_color(if boosted {
                                    if is_out {
                                        fg.opacity(0.55)
                                    } else {
                                        color(ColorRole::PRIMARY).opacity(0.6)
                                    }
                                } else {
                                    fg.opacity(0.18)
                                })
                                .cursor_pointer()
                                .hover(|s| s.opacity(0.88))
                                .text_size(px(11.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(speed_pill_fg)
                                .child(speed_text)
                                .on_click(move |_, _, cx| {
                                    cx.stop_propagation();
                                    v_speed.update(cx, |this, cx| {
                                        this.cycle_voice_speed(cx);
                                    });
                                }),
                        ),
                )
                .children(caption_el)
                .into_any_element()
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn render_context_menu_overlay(
    vp_w: f32,
    vp_h: f32,
    pane_left: f32,
    drawer_open_inline: bool,
    msg_id: MsgId,
    window_pos: Point<Pixels>,
    is_pinned: bool,
    ctx_t: f32,
    ctx_alpha: f32,
    open_seq: u64,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let right_drawer = if drawer_open_inline { 344.0 } else { 0.0 };
    let pane_w = (vp_w - pane_left - right_drawer).max(280.0);
    let top_chrome = if cfg!(not(any(target_os = "android", target_os = "ios"))) {
        crate::TITLE_BAR_HEIGHT
    } else {
        0.0
    };
    let px_x = (f32::from(window_pos.x) - pane_left).clamp(14.0, (pane_w - 282.0).max(14.0));
    let px_y = (f32::from(window_pos.y) - top_chrome).clamp(68.0, (vp_h - top_chrome - 320.0).max(96.0));
    let sp = motion::curve(MotionToken::FastSpatial);
    let slide_y = ((1.0 - ctx_t) * 14.0).clamp(-6.0, 18.0);

    div()
        .id("ctx-menu-backdrop")
        .absolute()
        .inset_0()
        .bg(gpui::black().opacity(0.10 * ctx_alpha))
        .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
            this.context_menu = None;
            cx.notify();
        }))
        .on_mouse_down(MouseButton::Right, cx.listener(|this, _, _, cx| {
            this.context_menu = None;
            cx.notify();
        }))
        .child(
            div()
                .absolute()
                .left(px(px_x))
                .top(px(px_y + slide_y))
                .w(px(268.0))
                .opacity(ctx_alpha)
                .flex()
                .flex_col()
                .gap(px(8.0))
                .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                // Top quick-reaction pill with staggered spring wave
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .px(px(10.0))
                        .py(px(7.0))
                        .rounded_full()
                        .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                        .border_1()
                        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.6))
                        .shadow(elevation::level(4))
                        .children(REACTION_EMOJIS.into_iter().enumerate().map(|(ei, emoji)| {
                            let delay = Duration::from_millis((ei as u64) * 26);
                            div()
                                .id(("ctx-rx", ei))
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(36.0))
                                .rounded_full()
                                .cursor_pointer()
                                .hover(|s| s.bg(color(ColorRole::PRIMARY_CONTAINER)))
                                .active(|s| s.bg(color(ColorRole::SECONDARY_CONTAINER)))
                                .text_size(px(18.5))
                                .child(emoji)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.toggle_reaction(msg_id, ei as u8, cx);
                                }))
                                .with_animation(
                                    ("ctx-rx-wave", open_seq.wrapping_mul(16) + ei as u64),
                                    Animation::new(sp.duration() + delay).with_easing(sp.ease()),
                                    move |el, p| {
                                        let lift = ((1.0 - p) * 6.0).clamp(-2.0, 8.0);
                                        el.opacity(p.clamp(0.0, 1.0)).mt(px(lift))
                                    },
                                )
                        })),
                )
                // Main action sheet with tonal icon badges
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .p(px(8.0))
                        .gap(px(3.0))
                        .rounded(px(24.0))
                        .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                        .border_1()
                        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.6))
                        .shadow(elevation::level(4))
                        .child(
                            ctx_item(
                                "ctx-reply",
                                Symbol::REPLY,
                                "Reply",
                                Some("Swipe"),
                                false,
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.start_reply_to(msg_id, window, cx);
                            })),
                        )
                        .child(
                            ctx_item(
                                "ctx-pin",
                                Symbol::KEEP,
                                if is_pinned {
                                    "Unpin message"
                                } else {
                                    "Pin message"
                                },
                                None,
                                false,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_pin_message(msg_id, cx);
                            })),
                        )
                        .child(
                            ctx_item("ctx-copy", Symbol::CONTENT_COPY, "Copy text", None, false)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.copy_message_text(msg_id, cx);
                                })),
                        )
                        .child(
                            div()
                                .w_full()
                                .h(px(1.0))
                                .my(px(4.0))
                                .bg(color(ColorRole::OUTLINE_VARIANT).opacity(0.42)),
                        )
                        .child(
                            ctx_item("ctx-del", Symbol::DELETE, "Delete message", None, true)
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.delete_message(msg_id, cx);
                                })),
                        ),
                ),
        )
        .into_any_element()
}

fn ctx_item(
    id: impl Into<ElementId>,
    symbol: Symbol,
    label: &'static str,
    hint: Option<&'static str>,
    danger: bool,
) -> Stateful<Div> {
    let fg = if danger {
        color(ColorRole::ERROR)
    } else {
        color(ColorRole::ON_SURFACE)
    };
    let badge_bg = if danger {
        color(ColorRole::ERROR_CONTAINER)
    } else {
        color(ColorRole::SURFACE_CONTAINER_HIGH)
    };
    let badge_fg = if danger {
        color(ColorRole::ON_ERROR_CONTAINER)
    } else {
        color(ColorRole::PRIMARY)
    };

    div()
        .id(id)
        .flex()
        .items_center()
        .justify_between()
        .px(px(10.0))
        .py(px(7.0))
        .rounded(px(14.0))
        .cursor_pointer()
        .hover(move |s| {
            s.bg(if danger {
                color(ColorRole::ERROR_CONTAINER)
            } else {
                color(ColorRole::SECONDARY_CONTAINER)
            })
        })
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(30.0))
                        .rounded(px(10.0))
                        .bg(badge_bg)
                        .child(
                            gpui_kit_material::icons::Icon::from(symbol)
                                .size(px(17.0))
                                .color(badge_fg),
                        ),
                )
                .child(
                    div()
                        .text_size(px(13.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(fg)
                        .child(label),
                ),
        )
        .when_some(hint, |d, h| {
            d.child(
                div()
                    .px(px(8.0))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(color(ColorRole::SURFACE_CONTAINER))
                    .border_1()
                    .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.35))
                    .text_size(px(10.0))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                    .child(h),
            )
        })
}

fn render_reply_pill(
    ridx: usize,
    rwho: String,
    rtxt: String,
    view: Entity<HushpeerApp>,
) -> Stateful<Div> {
    div()
        .id(("f-reply", ridx))
        .max_w(px(320.0))
        .px(px(10.0))
        .py(px(4.0))
        .rounded(px(12.0))
        .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
        .border_l_2()
        .border_color(color(ColorRole::PRIMARY))
        .cursor_pointer()
        .on_click(move |_, _, cx| {
            view.update(cx, |this, cx| {
                this.jump_to_message_index(ridx, cx);
            });
        })
        .child(
            div()
                .overflow_hidden()
                .whitespace_nowrap()
                .text_ellipsis()
                .text_size(px(11.5))
                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                .child(format!("{rwho}: {rtxt}")),
        )
}

fn render_reactions_row(
    msg_id: MsgId,
    is_out: bool,
    reactions: &[(u8, u16, bool)],
    view: Entity<HushpeerApp>,
) -> Div {
    let sp = motion::curve(MotionToken::FastSpatial);
    div()
        .flex()
        .flex_wrap()
        .gap(px(5.0))
        .pt(px(4.0))
        .when(is_out, |d| d.justify_end())
        .when(!is_out, |d| d.pl(px(38.0)))
        .children(reactions.iter().map(|&(emoji_idx, count, reacted_by_me)| {
            let emoji = REACTION_EMOJIS
                .get(emoji_idx as usize)
                .copied()
                .unwrap_or("👍");
            let v_rx = view.clone();
            div()
                .id(("rx", (msg_id.0 as usize) * 8 + emoji_idx as usize))
                .px(px(9.0))
                .py(px(2.5))
                .rounded_full()
                .bg(if reacted_by_me {
                    color(ColorRole::SECONDARY_CONTAINER)
                } else {
                    color(ColorRole::SURFACE_CONTAINER_HIGH)
                })
                .border_1()
                .border_color(if reacted_by_me {
                    color(ColorRole::PRIMARY)
                } else {
                    color(ColorRole::OUTLINE_VARIANT).opacity(0.6)
                })
                .hover(|s| s.bg(color(ColorRole::PRIMARY_CONTAINER)))
                .text_size(px(11.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(if reacted_by_me {
                    color(ColorRole::ON_SECONDARY_CONTAINER)
                } else {
                    color(ColorRole::ON_SURFACE_VARIANT)
                })
                .cursor_pointer()
                .child(format!("{emoji} {count}"))
                .on_click(move |_, _, cx| {
                    v_rx.update(cx, |this, cx| {
                        this.toggle_reaction(msg_id, emoji_idx, cx);
                    });
                })
                .with_animation(
                    (
                        "rx-pop",
                        (msg_id.0 as u64) * 256 + (emoji_idx as u64) * 32 + count as u64,
                    ),
                    Animation::new(sp.duration()).with_easing(sp.ease()),
                    |el, p| el.opacity((0.4 + 0.6 * p).clamp(0.0, 1.0)).mt(px(((1.0 - p) * 4.0).clamp(-1.5, 5.0))),
                )
        }))
}

fn bubble_radii(is_out: bool, chain: ChainPos) -> (Pixels, Pixels, Pixels, Pixels) {
    let big = px(20.0);
    let tight = px(5.0);
    let tail = px(3.0);
    match (is_out, chain) {
        (true, ChainPos::Single) => (big, big, tail, big),
        (true, ChainPos::First) => (big, big, tight, big),
        (true, ChainPos::Middle) => (big, tight, tight, big),
        (true, ChainPos::Last) => (big, tight, tail, big),
        (false, ChainPos::Single) => (big, big, big, tail),
        (false, ChainPos::First) => (big, big, big, tight),
        (false, ChainPos::Middle) => (tight, big, big, tight),
        (false, ChainPos::Last) => (tight, big, big, tail),
    }
}

fn format_day_pill(ts_sec: u32) -> SharedString {
    let bucket = date_day_bucket(ts_sec);
    let today_bucket = date_day_bucket(1_764_250_000);
    if bucket >= today_bucket {
        "Today".into()
    } else if bucket + 1 == today_bucket {
        "Yesterday".into()
    } else {
        let days_ago = today_bucket - bucket;
        format!("{days_ago}d ago").into()
    }
}
