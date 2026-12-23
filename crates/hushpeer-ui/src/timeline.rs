//! GPU-Virtualized M3 Expressive Chat Timeline:
//! - True 2D scattered M3 constellation collage header ("Music night out") with Voice Call button
//! - Native GPUI SumTree `gpui::list` (`ListAlignment::Bottom` + `FollowMode::Tail`)
//! - Rich Photo, Video (interactive preview), and playable Voice Note cards with 1x / 1.5x / 2x speed control
//! - Multi-modal interactions: Double-click ❤️ burst, Right-click & 450ms Long-press Context Menu,
//!   Horizontal Swipe-to-Reply with M3E spring snapback, Hover quick-actions pill
//! - Authentic M3 Expressive (`m3e`) spring entrance animations on new messages, typing dots, and popovers.

use crate::app::{
    ContextMenuSnapshot, HushpeerApp, LightboxMedia, ScrubTarget, VOICE_PLAYBACK_SPEEDS,
    voice_speed_label,
};
use crate::avatar::{render_header_constellation, render_tonal_avatar};
use crate::frame_pace;
use crate::funky_type;
use crate::scrollbar::PrecisionScrollbar;
use crate::sidebar::format_short_time;
use crate::theme_state::member_bubble_colors;
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::motion::{self, MotionToken, Spring};
use gpui_kit_material::prelude::*;
use gpui_kit_material::shapes::{MaterialShape, ShapeKind, morph_path};
use gpui_kit_material::theme::{blend, color};
use gpui_kit_material::tokens::elevation;
use hushpeer_core::bidi_labels::{embed_name, embed_words};
use hushpeer_core::{
    AttachmentData, ChainPos, ConvId, ConvKind, DeliveryState, MsgId, MsgKind, REACTION_EMOJIS,
    date_day_bucket,
};
use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::time::{Duration, Instant};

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
    let _span = crate::perf_spans::span("timeline pane render (incl. composer)");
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
                frame_pace::request_vsync_frame(window, cx);
            }
        }
    }

    if let Some(c_idx) = app.store.conv_index(conv_id) {
        let c = &mut app.store.convs[c_idx];
        c.ensure_width(&app.store.arena, wrap_width_px);
    }

    let Some(conv) = app.store.conv(conv_id) else {
        return render_empty_timeline_pane(app, compact, window, cx);
    };
    let is_group = conv.is_group();
    let msg_total = conv.messages.len();
    let is_blocked = conv.is_blocked;
    let is_left = conv.is_left;
    let is_muted_now = conv.is_effectively_muted();

    let title: SharedString = conv.title.clone().into();
    let (typing_text, is_typing, typer_info) = if is_blocked {
        ("Blocked contact".to_string(), false, None)
    } else if is_left {
        ("You left this group".to_string(), false, None)
    } else {
        match &conv.kind {
            ConvKind::Direct { peer, typing } => {
                let u = app.store.user(*peer);
                if *typing {
                    let info = u.map(|u| (u.initials.clone(), u.tone_slot, u.name.clone()));
                    (
                        u.map_or_else(|| "Typing...".into(), |u| format!("{} is typing...", embed_name(&u.name))),
                        true,
                        info,
                    )
                } else {
                    let mut sub = u
                        .map(|u| {
                            if u.online {
                                "Online · End-to-end encrypted".to_string()
                            } else {
                                embed_words(&u.status_text)
                            }
                        })
                        .unwrap_or_default();
                    if is_muted_now {
                        sub.push_str(" · Muted");
                    }
                    (sub, false, None)
                }
            }
            ConvKind::Group {
                members,
                typing_users,
                ..
            } => {
                if let Some(first_typer) = typing_users.first().and_then(|uid| app.store.user(*uid))
                {
                    (
                        format!("{} is typing...", embed_name(&first_typer.name)),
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
                    let mut sub = format!(
                        "{online_count} online · {} members · {msg_total} msgs",
                        members.len()
                    );
                    if is_muted_now {
                        sub.push_str(" · Muted");
                    }
                    (sub, false, None)
                }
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
            (idx, crate::bidi::preview(m.kind(), raw))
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

    let has_extra_bars = app.reply_to.is_some()
        || app.editing_msg.is_some()
        || !app.staged_attachments.is_empty();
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
        let _span = crate::perf_spans::span("message row render");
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
        && app.chat_context_menu.is_none()
        && app.camera_capture.is_none()
        && app.media_lightbox.is_none()
        && !(app.show_info_drawer && !drawer_inline)
        && !app.settings_dialog_open
        && !app.new_chat_dialog_open
        && app.active_call.as_ref().is_none_or(|c| c.minimized);
    let view_wheel = cx.entity();
    let view_sb_cancel = cx.entity();
    let composer_bounds_wheel = app.composer_bar_bounds.clone();

    let timeline_viewport = div()
        .relative()
        .flex_1()
        .min_h_0()
        .w_full()
        .overflow_hidden()
        .child(message_list)
        // Capture-phase wheel/trackpad smooth-scroll interceptor (zero hitbox blocking!)
        // Yields whenever the pointer is hovering inside the floating composer bar so
        // scrolling over the text box scrolls the input instead of the chat behind it.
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
                            let cb = composer_bounds_wheel.clone();
                            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                                if phase == DispatchPhase::Capture
                                    && bounds.contains(&event.position)
                                    && !cb.get().is_some_and(|b| b.contains(&event.position))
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
        // Full-width soft top & bottom fade veils with unclamped matching corner radii
        // (`h=60px` > `2 * 28px` so GPUI never clamps the corner radius down to `h/2`!)
        .child({
            let top_r = if compact { 28.0_f32 } else { 26.0_f32 };
            div()
                .absolute()
                .left_0()
                .right_0()
                .top_0()
                .h(px(60.0))
                .rounded_tl(px(top_r))
                .rounded_tr(px(top_r))
                .bg(linear_gradient(
                    180.,
                    linear_color_stop(surface_bg.opacity(0.92), 0.0),
                    linear_color_stop(surface_bg.opacity(0.0), 0.62),
                ))
        })
        // Exact GPU corner spandrel masks in `header_bg` so scrolled bubbles & the top fade veil
        // follow one single razor-sharp `26px`/`28px` curve matching the header crown perfectly.
        .child({
            let top_r = if compact { 28.0_f32 } else { 26.0_f32 };
            div()
                .absolute()
                .left_0()
                .right_0()
                .top_0()
                .h(px(top_r + 2.0))
                .child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            const K: f32 = 0.552_284_75;
                            let ox = f32::from(bounds.origin.x);
                            let oy = f32::from(bounds.origin.y);
                            let rx = ox + f32::from(bounds.size.width);
                            let r = top_r;

                            let mut tl = PathBuilder::fill();
                            tl.move_to(point(px(ox - 0.5), px(oy - 0.5)));
                            tl.line_to(point(px(ox + r), px(oy - 0.5)));
                            tl.line_to(point(px(ox + r), px(oy)));
                            tl.cubic_bezier_to(
                                point(px(ox), px(oy + r)),
                                point(px(ox + r * (1.0 - K)), px(oy)),
                                point(px(ox), px(oy + r * (1.0 - K))),
                            );
                            tl.line_to(point(px(ox - 0.5), px(oy + r)));
                            tl.close();
                            if let Ok(path) = tl.build() {
                                window.paint_path(path, header_bg);
                            }

                            let mut tr = PathBuilder::fill();
                            tr.move_to(point(px(rx + 0.5), px(oy - 0.5)));
                            tr.line_to(point(px(rx + 0.5), px(oy + r)));
                            tr.line_to(point(px(rx), px(oy + r)));
                            tr.cubic_bezier_to(
                                point(px(rx - r), px(oy)),
                                point(px(rx), px(oy + r * (1.0 - K))),
                                point(px(rx - r * (1.0 - K)), px(oy)),
                            );
                            tr.line_to(point(px(rx - r), px(oy - 0.5)));
                            tr.close();
                            if let Ok(path) = tr.build() {
                                window.paint_path(path, header_bg);
                            }
                        },
                    )
                    .size_full(),
                )
        })
        .child(
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .h(px(72.0))
                .when(!compact, |d| d.rounded_bl(px(26.0)).rounded_br(px(26.0)))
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
    let constellation_elapsed = if is_group {
        let started = *app
            .constellation_anim_started
            .get_or_insert_with(Instant::now);
        let el = started.elapsed().as_secs_f32();
        if el < crate::avatar::CONSTELLATION_INTRO_DURATION_SECS {
            frame_pace::request_vsync_frame(window, cx);
        }
        el
    } else {
        crate::avatar::CONSTELLATION_INTRO_DURATION_SECS
    };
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

    let active_ctx = app
        .context_menu
        .and_then(|(mid, pos)| app.context_menu_snapshot(mid, pos));
    let ctx_overlay = active_ctx.or_else(|| {
        if ctx_t > 0.015 {
            app.last_context_menu.clone()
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
        // Capture phase: controls inside bubbles (video card, voice play) stop the release from
        // bubbling, which used to leave the long-press timer running, so a tap on a video or a
        // voice message opened the message menu.
        .capture_any_mouse_up(cx.listener(|this, e: &MouseUpEvent, window, cx| {
            if e.button == MouseButton::Left {
                this.end_pointer_press(window, cx);
            }
        }))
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
                                constellation_elapsed,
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
                                .child(crate::render_name(&title)),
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
                                .child(crate::render_label(&typing_text)),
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
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .child(
                                        crate::smart_input::search_field("in-chat-search", &app.in_chat_search_state, cx)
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
                            )
                            .child(
                                IconButton::new(
                                    "close-in-chat-search",
                                    Symbol::CLOSE,
                                    "Close search (Esc)",
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.close_in_chat_search(window, cx);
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
                    let (pin_im, pin_state) =
                        frame_pace::sample_interactive("pinned-banner", window, cx);
                    let pin_bg_now = blend(pin_bg, pin_hover, pin_im.blend_factor());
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
                                frame_pace::bind_interactive(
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
                                        .rounded(px(pin_im.morph_radius(16.0, 10.0)))
                                        .bg(pin_bg_now)
                                        .shadow(elevation::level(2))
                                        .cursor_pointer()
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
                                                .child(crate::render_preview(pin_text)),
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
                                    pin_state,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.jump_to_message_index(pin_idx, cx);
                                })),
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
                            // Minimal sculptural tailed bubble gently breathing with morphing M3E shapes inside
                            .child(
                                div()
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .px(px(12.0))
                                    .py(px(7.5))
                                    .rounded_tl(px(20.0))
                                    .rounded_tr(px(20.0))
                                    .rounded_br(px(20.0))
                                    .rounded_bl(px(3.0))
                                    .bg(typing_bg)
                                    .child(render_bubble_tail(false, typing_bg))
                                    .child(render_liquid_typing_canvas(orb_color))
                                    .with_animation(
                                        "typing-bubble-float",
                                        Animation::new(Duration::from_millis(2100)).repeat(),
                                        |el, t| {
                                            let phase = t * std::f32::consts::TAU;
                                            let tide = phase.sin() * 1.25;
                                            let corner_breathe = (phase * 2.0).sin() * 1.15;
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
                ))
                // Context-menu dimming: only the chat card, with the card's own corners (the
                // card clips to its rectangle, not its rounded shape, so the scrim is rounded
                // itself). The header and title bar stay undimmed.
                .when(ctx_alpha > 0.001, |d| {
                    d.child(
                        div()
                            .absolute()
                            .inset_0()
                            .when(compact, |d| d.rounded_tl(px(28.0)).rounded_tr(px(28.0)))
                            .when(!compact, |d| d.rounded(px(26.0)))
                            .bg(gpui::black().opacity(0.14 * ctx_alpha)),
                    )
                }),
        )
        // Floating Right-Click / Long-Press M3 Expressive Context Menu Overlay (Bi-directional Spring)
        .when_some(ctx_overlay, |d, snap| {
            d.child(render_context_menu_overlay(
                app.last_viewport_w,
                app.last_viewport_h,
                pane_left,
                drawer_inline,
                snap,
                ctx_t,
                ctx_alpha,
                menu_open_seq,
                window,
                cx,
            ))
        })
        .into_any_element()
}

/// Morphing Material 3 Expressive typing canvas (display-Hz native):
/// Three distinct M3E shapes ride a fluid surface-tension wave and smoothly morph
/// through curated Material shape loops (`Cookie4Sided`, `Gem`, `Clover4Leaf`, `Pill`,
/// `SoftBurst`, `Flower`, `PuffyDiamond`, `Sunny`, `Heart`, `Arch`, `Triangle`, `Pentagon`)
/// using GPU cubic-Bezier `Morph` interpolation synced to every wave crest.
fn render_liquid_typing_canvas(orb_color: Rgba) -> AnyElement {
    const SLOT_SHAPES: [[ShapeKind; 4]; 3] = [
        [
            ShapeKind::Cookie4Sided,
            ShapeKind::Gem,
            ShapeKind::Clover4Leaf,
            ShapeKind::Pill,
        ],
        [
            ShapeKind::SoftBurst,
            ShapeKind::Flower,
            ShapeKind::PuffyDiamond,
            ShapeKind::Sunny,
        ],
        [
            ShapeKind::Heart,
            ShapeKind::Arch,
            ShapeKind::Triangle,
            ShapeKind::Pentagon,
        ],
    ];

    div()
        .flex()
        .items_center()
        .justify_center()
        .w(px(58.0))
        .h(px(24.0))
        .with_animation(
            "typing-m3e-morph-wave",
            Animation::new(Duration::from_millis(4200)).repeat(),
            move |el, t| {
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

                            let mut slots = [(
                                0.0_f32,
                                0.0_f32,
                                0.0_f32,
                                0.0_f32,
                                0.0_f32,
                                0.0_f32,
                                ShapeKind::Circle,
                                ShapeKind::Circle,
                            ); 3];

                            for (i, slot) in slots.iter_mut().enumerate() {
                                // 4 seamless wave beats per 4200ms master cycle (1050ms/beat),
                                // staggered across the 3 slots so all 3 shapes stay visually distinct.
                                let u = (t * 4.0 - (i as f32) * 0.27).rem_euclid(4.0);
                                let step = (u.floor() as usize) % 4;
                                let next_step = (step + 1) % 4;
                                let local = u - u.floor();

                                let theta = local * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
                                let wave = (0.5 + 0.5 * theta.sin()).powf(1.65);

                                // Smooth morph synced to the wave arc (holds briefly in trough,
                                // glides fluidly through the shape transition across the crest).
                                let raw_m = ((local - 0.12) / 0.76).clamp(0.0, 1.0);
                                let morph_u = raw_m * raw_m * (3.0 - 2.0 * raw_m);

                                // 90 deg per beat * 4 beats = 360 deg -> mathematically seamless loop!
                                let rot_deg = ((step as f32) + morph_u) * 90.0 + (i as f32) * 18.0;

                                let cx = ox + spacing * (i as f32 + 0.5)
                                    + (local * std::f32::consts::TAU).cos() * 1.15;
                                let cy = cy_base + 2.2 - wave * 6.4;
                                let side = 8.4 + wave * 3.4;

                                *slot = (
                                    cx,
                                    cy,
                                    side,
                                    wave,
                                    morph_u,
                                    rot_deg,
                                    SLOT_SHAPES[i][step],
                                    SLOT_SHAPES[i][next_step],
                                );
                            }

                            // 1. Soft liquid meniscus ribbon linking the three morphing shapes
                            if let Some(ribbon) = build_meniscus_ribbon(
                                (slots[0].0, slots[0].1),
                                (slots[1].0, slots[1].1),
                                (slots[2].0, slots[2].1),
                                1.45 + 0.55 * slots[1].3,
                            ) {
                                window.paint_path(ribbon, orb_color.opacity(0.14));
                            }

                            // 2. Three GPU cubic-Bezier morphing Material 3 Expressive shapes
                            for (cx, cy, side, wave, morph_u, rot_deg, from_sh, to_sh) in slots {
                                let center = point(px(cx), px(cy));
                                let morph = from_sh.morph_to(to_sh);
                                let alpha = 0.52 + 0.48 * wave;

                                if wave > 0.16 {
                                    if let Some(halo) = morph_path(
                                        morph,
                                        morph_u,
                                        center,
                                        side * 1.42,
                                        rot_deg,
                                    ) {
                                        window.paint_path(halo, orb_color.opacity(0.13 * wave));
                                    }
                                }
                                if let Some(shape_path) =
                                    morph_path(morph, morph_u, center, side, rot_deg)
                                {
                                    window.paint_path(shape_path, orb_color.opacity(alpha));
                                }
                                if wave > 0.30 {
                                    let spec_r = (side * 0.115).max(0.85);
                                    if let Some(spec) = build_ellipse_path(
                                        cx - side * 0.16,
                                        cy - side * 0.16,
                                        spec_r,
                                        spec_r * 0.85,
                                    ) {
                                        window.paint_path(
                                            spec,
                                            gpui::rgba(0xFFFFFFFF).opacity(0.30 * wave),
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

/// GPU cubic-Bezier jelly bubble shell + fused chubby tail:
/// Applies area-preserving squash & stretch (`sx`, `sy`), phase-lagged horizontal gelatinous
/// shear (`shear_px`), and outward-bowing sidewalls (`bulge_px`) anchored at the landing corner.
/// At `(sx=1, sy=1, shear=0, bulge=0)` this matches GPUI's resting rounded-rect + tail to 0.00px.
fn build_jelly_bubble_path(
    ox: f32,
    oy: f32,
    w: f32,
    h: f32,
    radii: (f32, f32, f32, f32),
    is_out: bool,
    sx: f32,
    sy: f32,
    shear_px: f32,
    bulge_px: f32,
    offset: (f32, f32),
) -> Option<Path> {
    if w <= 1.0 || h <= 1.0 {
        return None;
    }
    const K: f32 = 0.552_284_75;
    let max_r = (w.min(h) * 0.5).max(1.0);
    let tl = radii.0.min(max_r);
    let tr = radii.1.min(max_r);
    let br = radii.2.min(max_r);
    let bl = radii.3.min(max_r);

    let ax = ox + if is_out { w } else { 0.0 };
    let ay = oy + h;
    // Scale gelatinous wall belly proportionally for both compact ("hi") and wide bubbles
    let bulge_side = bulge_px * 0.65 * (h / 56.0).clamp(0.65, 1.3);
    let bulge_top = bulge_px * 0.35 * (w / 110.0).clamp(0.55, 1.25);

    // C-infinity smooth analytic jelly warp field applied uniformly to every anchor AND Bezier
    // control point so corners and sidewalls stay 100% tangent-continuous (zero pinch/kink!).
    let xf = |x: f32, y: f32| {
        let u_top = ((h - y) / h).clamp(0.0, 1.0);
        let u_mid = (u_top * std::f32::consts::PI).sin();
        let u_x = (x / w).clamp(0.0, 1.0);
        let nx = u_x * 2.0 - 1.0;
        let belly_x = nx * bulge_side * u_mid;
        let crown_y = bulge_top * u_top * (u_x * std::f32::consts::PI).sin();
        // Smooth S-curve vertical shear profile (anchored at bottom, silky slosh at top)
        let shear_curve = u_top * u_top * (1.5 - 0.5 * u_top);
        let rx = x - if is_out { w } else { 0.0 };
        let ry = y - h;
        point(
            px(ax + rx * sx + belly_x + shear_px * shear_curve + offset.0),
            px(ay + ry * sy + crown_y + offset.1),
        )
    };

    let top_span = (w - tl - tr).max(0.0);
    let right_span = (h - tr - br).max(0.0);
    let bot_span = (w - br - bl).max(0.0);
    let left_span = (h - bl - tl).max(0.0);

    let mut path = PathBuilder::fill();
    path.move_to(xf(tl, 0.0));
    // Top edge (subdivided via cubic Bezier so the warp field curves it organically)
    path.cubic_bezier_to(
        xf(w - tr, 0.0),
        xf(tl + top_span * 0.33, 0.0),
        xf(tl + top_span * 0.67, 0.0),
    );
    // Top-right corner
    path.cubic_bezier_to(
        xf(w, tr),
        xf(w - tr + tr * K, 0.0),
        xf(w, tr - tr * K),
    );
    // Right sidewall
    path.cubic_bezier_to(
        xf(w, h - br),
        xf(w, tr + right_span * 0.33),
        xf(w, tr + right_span * 0.67),
    );
    // Bottom-right corner
    path.cubic_bezier_to(
        xf(w - br, h),
        xf(w, h - br + br * K),
        xf(w - br + br * K, h),
    );
    // Bottom edge
    path.cubic_bezier_to(
        xf(bl, h),
        xf(w - br - bot_span * 0.33, h),
        xf(w - br - bot_span * 0.67, h),
    );
    // Bottom-left corner
    path.cubic_bezier_to(
        xf(0.0, h - bl),
        xf(bl - bl * K, h),
        xf(0.0, h - bl + bl * K),
    );
    // Left sidewall
    path.cubic_bezier_to(
        xf(0.0, tl),
        xf(0.0, h - bl - left_span * 0.33),
        xf(0.0, h - bl - left_span * 0.67),
    );
    // Top-left corner
    path.cubic_bezier_to(
        xf(tl, 0.0),
        xf(0.0, tl - tl * K),
        xf(tl - tl * K, 0.0),
    );
    path.close();
    path.build().ok()
}

/// Builds the chubby bubble tail transformed by the exact same jelly physics so it
/// stays seamlessly fused to the landing corner with zero gap.
fn build_jelly_tail_path(
    ox: f32,
    oy: f32,
    w: f32,
    h: f32,
    is_out: bool,
    sx: f32,
    sy: f32,
    shear_px: f32,
    offset: (f32, f32),
) -> Option<Path> {
    let ax = ox + if is_out { w } else { 0.0 };
    let ay = oy + h;
    let base_x = if is_out { w - 6.0 } else { -4.0 };
    let base_y = h - 11.0;

    let pt = |tx: f32, ty: f32| {
        let lx = base_x + if is_out { 10.0 - tx } else { tx };
        let ly = base_y + ty;
        let u_top = ((h - ly) / h).clamp(0.0, 1.0);
        let shear_curve = u_top * u_top * (1.5 - 0.5 * u_top);
        let rx = lx - if is_out { w } else { 0.0 };
        let ry = ly - h;
        point(
            px(ax + rx * sx + shear_px * shear_curve + offset.0),
            px(ay + ry * sy + offset.1),
        )
    };

    let mut path = PathBuilder::fill();
    path.move_to(pt(6.5, 0.0));
    path.line_to(pt(4.0, 0.0));
    path.line_to(pt(4.0, 2.2));
    path.cubic_bezier_to(pt(1.4, 6.2), pt(4.0, 4.7), pt(2.9, 5.7));
    path.cubic_bezier_to(pt(0.0, 8.6), pt(0.45, 6.6), pt(0.0, 7.45));
    path.cubic_bezier_to(pt(2.6, 11.0), pt(0.0, 10.0), pt(1.05, 11.0));
    path.line_to(pt(10.0, 11.0));
    path.line_to(pt(10.0, 0.0));
    path.close();
    path.build().ok()
}

/// Evaluates a refined Material 3 Expressive landing curve at normalized progress `t in 0..1`:
/// sleek launch anticipation -> one soft, tactile cushiony gel squash -> one subtle whispered rebound ->
/// crisp professional settle with zero restless multi-bounce jiggle.
/// Returns `(sx, sy, shear_px, bulge_px, blur_strength, jelly_osc, shear_osc)`.
#[inline]
fn eval_jelly_landing(t: f32, sp: Spring, is_out: bool) -> (f32, f32, f32, f32, f32, f32, f32) {
    let dir = if is_out { 1.0_f32 } else { -1.0_f32 };
    let s = sp.ease()(t);
    let s_next = sp.ease()((t + 0.012).min(1.0));
    let speed = ((s_next - s) / 0.012).abs();

    // Subtle velocity-coupled shutter motion blur strictly during launch (zero glow halo!)
    let blur = ((speed - 1.05) / 5.4).clamp(0.0, 1.0) * (1.0 - t).powf(1.8);

    // Smooth zero-seam envelope guarantees exact identity transform at t = 1.0
    let settle_env = if t > 0.84 {
        let u = ((1.0 - t) / 0.16).clamp(0.0, 1.0);
        u * u * (3.0 - 2.0 * u)
    } else {
        1.0
    };

    // Phase 1: Sleek aerodynamic flight stretch along launch vector (t = 0.00..0.18)
    let launch = (1.0 - (t / 0.18).clamp(0.0, 1.0)).powf(1.35);

    // Phase 2 & 3: M3 Expressive damped gel cushion (1 tactile squash + 1 subtle whispered rebound)
    let u = ((t - 0.14) / 0.86).clamp(0.0, 1.0);
    let jelly_osc = (-6.4 * u).exp() * (u * 14.0).sin() * settle_env;
    // Quarter-cycle lagged micro-slosh (refined, never cartoon-rubbery)
    let shear_osc = (-6.2 * u).exp() * (u * 14.0 - 0.90).sin() * settle_env;

    // Area-preserving tactile squash & stretch (~4.3% peak impact cushion)
    let sx = (1.0 - 0.055 * launch + 0.088 * jelly_osc).clamp(0.92, 1.08);
    let sy = (1.0 / sx).clamp(0.92, 1.08);
    let shear_px = dir * (-2.4 * launch + 3.4 * shear_osc);
    let bulge_px = (-1.0 * launch + 2.6 * jelly_osc) * settle_env;

    (sx, sy, shear_px, bulge_px, blur, jelly_osc, shear_osc)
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
        video_pb,
        scrub_voice_dragging,
        scrub_video_dragging,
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
                hushpeer_core::bidi_labels::first_name(&u.name)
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
                let rtxt = crate::bidi::preview(rm.kind(), r_raw);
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
            .filter(|(id, _, started)| {
                *id == msg.msg_id() && started.elapsed() < Duration::from_millis(620)
            })
            .map(|(_, seq, _)| seq);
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
                (pb.playing, progress, elapsed_sec, elapsed_ms / 1000.0)
            });
        let video_pb = app
            .video_playback
            .as_ref()
            .filter(|vp| vp.msg_id == msg.msg_id())
            .map(|vp| {
                let total_ms = (vp.duration_sec.max(1) as f32) * 1000.0;
                let elapsed_ms = vp.live_elapsed_ms();
                let progress = (elapsed_ms / total_ms).clamp(0.0, 1.0);
                let elapsed_sec = ((elapsed_ms / 1000.0).floor() as u16).min(vp.duration_sec);
                (vp.playing, progress, elapsed_sec, elapsed_ms / 1000.0)
            });
        let scrub_voice_dragging = matches!(
            app.active_scrub_drag.map(|d| d.target),
            Some(ScrubTarget::Voice { msg_id: id, .. }) if id == msg.msg_id()
        );
        let scrub_video_dragging = matches!(
            app.active_scrub_drag.map(|d| d.target),
            Some(ScrubTarget::Video { msg_id: id, .. }) if id == msg.msg_id()
        );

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
            video_pb,
            scrub_voice_dragging,
            scrub_video_dragging,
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
    // Only while the bubble is moved towards the middle of the chat: the spring's overshoot on
    // release must not flash the badge on the far side.
    let swipe_active = smooth_dx * if is_out { -1.0 } else { 1.0 } > 2.0;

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
                        .child(crate::render_notice(cached_text)),
                ),
        );
        return maybe_animate_entrance(row, msg.id, false, should_animate_enter);
    }

    // Swipe-to-reply badge, in the middle of the gap the bubble opens up as it slides.
    let swipe_badge = swipe_active.then(|| swipe_reply_badge(smooth_dx, msg.id, window, cx));

    // Heart burst overlay when double-tapped / double-clicked (fades cleanly to 0.0 and unmounts)
    let burst_badge = heart_burst_seq.map(|seq| {
        div()
            .absolute()
            .when(is_out, |d| d.right(px(12.0)))
            .when(!is_out, |d| d.left(px(42.0)))
            .top(px(-8.0))
            .text_size(px(22.0))
            .child("❤️")
            .with_animation(
                ("heart-burst", seq),
                Animation::new(Duration::from_millis(580)),
                |el, t| {
                    // Pop in (0..0.18), brief buoyant hold (0.18..0.52), clean fade to exact 0.0 (0.52..0.96)
                    let alpha = if t < 0.18 {
                        (t / 0.18).clamp(0.0, 1.0)
                    } else if t < 0.52 {
                        1.0
                    } else {
                        (1.0 - (t - 0.52) / 0.44).clamp(0.0, 1.0)
                    };
                    let ease_out = 1.0 - (1.0 - t).powi(3);
                    el.opacity(alpha).mt(px(-24.0 * ease_out))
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
                // As wide as a chat bubble can be (`bubble_max_w`), plus room for the effects.
                Some((wrap_width_px * 0.78).clamp(248.0, 520.0) + 40.0),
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
                        let wobble = (-7.8 * t).exp() * (t * 17.0).sin() * 2.1 * dir;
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
                        .child(crate::render_name(&sender_name)),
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
                        .child(render_reply_pill(ridx, rwho, rtxt, vr, window, cx)),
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
            .when(msg.is_forwarded() || msg.is_edited(), |d| {
                let fwd_sym = Symbol::named("forward").unwrap_or(Symbol::REPLY);
                d.child(
                    div()
                        .flex()
                        .items_center()
                        .w_full()
                        .gap(px(6.0))
                        .pt(px(2.0))
                        .when(is_out, |x| x.justify_end())
                        .when(!is_out && is_group, |x| x.pl(px(38.0)))
                        .when(msg.is_forwarded(), |x| {
                            x.child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(3.0))
                                    .text_size(px(10.5))
                                    .italic()
                                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                    .child(
                                        gpui_kit_material::icons::Icon::from(fwd_sym)
                                            .size(px(12.0))
                                            .color(color(ColorRole::ON_SURFACE_VARIANT)),
                                    )
                                    .child("Forwarded"),
                            )
                        })
                        .when(msg.is_edited(), |x| {
                            x.child(
                                div()
                                    .text_size(px(10.5))
                                    .italic()
                                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                    .child("edited"),
                            )
                        }),
                )
            })
            .when(!reactions.is_empty(), |d| {
                d.child(render_reactions_row(
                    msg_id,
                    is_out,
                    &reactions,
                    view.clone(),
                    window,
                    cx,
                ))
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
    let is_visual_media = matches!(
        decoded_att.as_ref().map(|(a, _)| a),
        Some(AttachmentData::Photo { .. } | AttachmentData::Video { .. })
    );
    let is_voice_card = matches!(
        decoded_att.as_ref().map(|(a, _)| a),
        Some(AttachmentData::Voice { .. })
    );
    let has_att_caption = decoded_att
        .as_ref()
        .is_some_and(|(_, cap)| !cap.trim().is_empty());
    let embed_meta_in_attachment = is_voice_card || (is_visual_media && !has_att_caption);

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

    let bubble_max_w = (wrap_width_px * 0.78).clamp(248.0, 520.0);
    let media_inner_w = if is_visual_media {
        (bubble_max_w - 10.0).clamp(232.0, 326.0)
    } else {
        (bubble_max_w - 24.0).clamp(236.0, 312.0)
    };

    let meta_stamp_fg = if is_visual_media && !has_att_caption {
        rgb(0xffffff).into()
    } else {
        bubble_text_fg
    };
    let build_meta_row = |fg_col: Rgba, animate_ticks: bool| {
        div()
            .flex()
            .items_center()
            .gap(px(4.0))
            .text_color(fg_col)
            .when(msg.is_pinned(), |x| {
                x.child(
                    gpui_kit_material::icons::Icon::from(Symbol::KEEP)
                        .size(px(11.0))
                        .color(fg_col),
                )
            })
            .when(msg.is_edited(), |x| {
                x.child(div().text_size(px(10.0)).italic().child("edited"))
            })
            .child(div().text_size(px(10.0)).child(time_str.clone()))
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
                if animate_ticks {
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
            })
    };

    let embedded_meta: Option<AnyElement> = embed_meta_in_attachment.then(|| {
        if is_visual_media && !has_att_caption {
            div()
                .px(px(8.0))
                .py(px(2.5))
                .rounded_full()
                .bg(crate::backdrop_blur_bg(
                    rgba(0x1e212a58).into(),
                    16.0,
                    window.scale_factor(),
                ))
                .child(build_meta_row(meta_stamp_fg, should_animate_enter))
                .into_any_element()
        } else {
            div()
                .opacity(0.76)
                .child(build_meta_row(bubble_text_fg, should_animate_enter))
                .into_any_element()
        }
    });

    let body_content: AnyElement = if let Some((att, caption)) = decoded_att {
        render_attachment_body(
            msg_id,
            att,
            caption,
            is_out,
            voice_pb,
            voice_speed_idx,
            video_pb,
            scrub_voice_dragging,
            scrub_video_dragging,
            media_inner_w,
            bubble_text_fg,
            embedded_meta,
            view.clone(),
            window,
            cx,
        )
    } else {
        div()
            .text_size(px(14.0))
            .line_height(px(20.0))
            .whitespace_normal()
            .child(crate::render_flag_text(cached_text))
            .into_any_element()
    };

    let tl_f = f32::from(tl);
    let tr_f = f32::from(tr);
    let br_f = f32::from(br);
    let bl_f = f32::from(bl);
    let enter_spring = if is_out {
        MSG_SEND_SPRING
    } else {
        MSG_RECV_SPRING
    };
    let enter_dur = Duration::from_millis(if is_out { 420 } else { 440 });

    let (pad_x, pad_y) = if is_visual_media {
        (px(5.0), px(5.0))
    } else if is_voice_card {
        (px(12.0), px(10.0))
    } else {
        (px(14.0), px(9.0))
    };

    let bubble = div()
        .id(("bubble", msg.id))
        .relative()
        .flex()
        .flex_col()
        .max_w(px(bubble_max_w))
        .px(pad_x)
        .py(pad_y)
        .rounded_tl(tl)
        .rounded_tr(tr)
        .rounded_br(br)
        .rounded_bl(bl)
        .when(!should_animate_enter, |d| {
            d.bg(bubble_surface_bg)
                .when(is_rich_card && !has_tail, |x| x.shadow(elevation::level(1)))
                .when(has_tail, |x| {
                    x.child(render_bubble_tail(is_out, bubble_surface_bg))
                })
        })
        .when(should_animate_enter, |d| {
            // Paint GPU elastic jelly bubble + fused tail STRICTLY BEHIND text/media content
            d.child(
                div()
                    .absolute()
                    .inset_0()
                    .with_animation(
                        ("msg-jelly-shell", msg.id),
                        Animation::new(enter_dur),
                        move |el, t| {
                            let (sx, sy, shear_px, bulge_px, blur, _, _) =
                                eval_jelly_landing(t, enter_spring, is_out);
                            let radii = (tl_f, tr_f, br_f, bl_f);
                            el.child(
                                canvas(
                                    |_, _, _| {},
                                    move |bounds, _, window, _| {
                                        let ox = f32::from(bounds.origin.x);
                                        let oy = f32::from(bounds.origin.y);
                                        let w = f32::from(bounds.size.width);
                                        let h = f32::from(bounds.size.height);

                                        // 1. Directional shutter motion blur during high-speed launch (zero glow)
                                        if blur > 0.025 {
                                            let (o1, o2) = if is_out {
                                                ((3.6 * blur, 7.2 * blur), (7.0 * blur, 13.5 * blur))
                                            } else {
                                                ((-7.0 * blur, 3.6 * blur), (-12.5 * blur, 7.0 * blur))
                                            };
                                            for (off, alpha) in [(o2, 0.10 * blur), (o1, 0.22 * blur)] {
                                                if let Some(ghost) = build_jelly_bubble_path(
                                                    ox, oy, w, h, radii, is_out, sx, sy, shear_px,
                                                    bulge_px, off,
                                                ) {
                                                    window.paint_path(
                                                        ghost,
                                                        bubble_surface_bg.opacity(alpha),
                                                    );
                                                }
                                            }
                                        }

                                        // 2. Main gelatinous squashing/stretching/bulging bubble body
                                        if let Some(body_path) = build_jelly_bubble_path(
                                            ox,
                                            oy,
                                            w,
                                            h,
                                            radii,
                                            is_out,
                                            sx,
                                            sy,
                                            shear_px,
                                            bulge_px,
                                            (0.0, 0.0),
                                        ) {
                                            window.paint_path(body_path, bubble_surface_bg);
                                        }

                                        // 3. Fused chubby tail wobbling identically with the bubble corner
                                        if has_tail {
                                            if let Some(tail_path) = build_jelly_tail_path(
                                                ox,
                                                oy,
                                                w,
                                                h,
                                                is_out,
                                                sx,
                                                sy,
                                                shear_px,
                                                (0.0, 0.0),
                                            ) {
                                                window.paint_path(tail_path, bubble_surface_bg);
                                            }
                                        }
                                    },
                                )
                                .size_full(),
                            )
                        },
                    ),
            )
        })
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
        .when(msg.is_forwarded(), |d| {
            let fwd_sym = Symbol::named("forward").unwrap_or(Symbol::REPLY);
            d.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .when(is_visual_media, |x| x.px(px(8.0)).pt(px(4.0)))
                    .pb(px(3.0))
                    .opacity(0.78)
                    .child(
                        gpui_kit_material::icons::Icon::from(fwd_sym)
                            .size(px(12.5))
                            .color(bubble_text_fg),
                    )
                    .child(
                        div()
                            .text_size(px(10.5))
                            .font_weight(FontWeight::MEDIUM)
                            .italic()
                            .child("Forwarded"),
                    ),
            )
        })
        .when_some(reply_snippet, |d, (ridx, rwho, rtxt)| {
            let v_rep = view.clone();
            let quote_bg = if is_out {
                blend(bubble_surface_bg, bubble_text_fg, 0.13)
            } else {
                blend(
                    bubble_surface_bg,
                    color(ColorRole::SURFACE_CONTAINER_LOWEST),
                    0.36,
                )
            };
            let quote_hover = if is_out {
                blend(bubble_surface_bg, bubble_text_fg, 0.21)
            } else {
                blend(
                    bubble_surface_bg,
                    color(ColorRole::SURFACE_CONTAINER_LOWEST),
                    0.50,
                )
            };
            let bar_col = if is_out {
                bubble_text_fg.opacity(0.86)
            } else {
                color(ColorRole::PRIMARY)
            };
            let who_col = if is_out {
                bubble_text_fg
            } else {
                color(ColorRole::PRIMARY)
            };
            let _ = accent_col;
            let qid = ("b-reply", msg.id);
            let (q_im, q_state) = frame_pace::sample_interactive(qid, window, cx);
            let q_bg_now = blend(quote_bg, quote_hover, q_im.blend_factor());
            d.child(
                frame_pace::bind_interactive(
                    div()
                        .id(qid)
                        .when(is_visual_media, |x| x.mx(px(4.0)).mt(px(3.0)))
                        .mb(px(6.0))
                        .flex()
                        .items_stretch()
                        .gap(px(9.0))
                        .px(px(9.0))
                        .py(px(7.0))
                        .rounded(px(q_im.morph_radius(12.0, 8.0)))
                        .bg(q_bg_now)
                        .cursor_pointer()
                        .child(
                            div()
                                .flex_shrink_0()
                                .w(px(3.5))
                                .rounded_full()
                                .bg(bar_col),
                        )
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(1.5))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(4.0))
                                        .child(
                                            gpui_kit_material::icons::Icon::from(Symbol::REPLY)
                                                .size(px(12.5))
                                                .color(who_col.opacity(0.9)),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(who_col)
                                                .child(crate::render_name(&rwho)),
                                        ),
                                )
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(12.0))
                                        .text_color(bubble_text_fg.opacity(0.84))
                                        .child(crate::render_preview(rtxt)),
                                ),
                        ),
                    q_state,
                )
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    v_rep.update(cx, |this, cx| {
                        this.jump_to_message_index(ridx, cx);
                    });
                }),
            )
        })
        .child(body_content)
        .when(!embed_meta_in_attachment, |d| {
            d.child(
                div()
                    .flex()
                    .items_center()
                    .justify_end()
                    .when(is_visual_media, |x| x.px(px(9.0)).pb(px(3.0)))
                    .pt(px(3.0))
                    .opacity(0.76)
                    .child(build_meta_row(bubble_text_fg, should_animate_enter)),
            )
        })
        .children(burst_badge);

    let bubble_el: AnyElement = if should_animate_enter {
        let dir = if is_out { 1.0_f32 } else { -1.0_f32 };
        let dy_start = if is_out { 38.0_f32 } else { 18.0_f32 };
        let dx_start = if is_out { 16.0_f32 } else { -28.0_f32 };
        let anim_key = if is_out {
            ("msg-send-spring", msg.id)
        } else {
            ("msg-recv-spring", msg.id)
        };
        bubble
            .with_animation(anim_key, Animation::new(enter_dur), move |el, t| {
                let s = enter_spring.ease()(t);
                let fade_u = (t * 8.5).clamp(0.0, 1.0);
                let fade = fade_u * fade_u * (3.0 - 2.0 * fade_u);
                let (_, _, _, _, _, jelly_osc, shear_osc) =
                    eval_jelly_landing(t, enter_spring, is_out);
                // Subtle synchronized micro-follow so inner text rides smoothly with zero visual jitter
                let dy = (1.0 - s) * dy_start + jelly_osc * 0.95;
                let dx = (1.0 - s) * dx_start + dir * shear_osc * 0.75;
                el.top(px(dy)).left(px(dx)).opacity(fade)
            })
            .into_any_element()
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

    let final_pb = if idx + 1 == msg_total {
        bottom_pad
    } else {
        bottom_gap
    };
    row = row
        .pb(final_pb)
        .when(show_sender_header, |d| {
            d.child(
                div()
                    .pl(px(38.0))
                    .pb(px(3.0))
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                    .child(crate::render_name(&sender_name)),
            )
        })
        .child(bubble_row)
        .when(!reactions.is_empty(), |d| {
            d.child(render_reactions_row(
                msg_id,
                is_out,
                &reactions,
                view.clone(),
                window,
                cx,
            ))
        });

    row.into_any_element()
}

/// Distance (px) a message is swiped to reply.
const SWIPE_REPLY_AT: f32 = 40.0;

/// The swipe-to-reply badge: a circular arrow that draws itself around the badge as the
/// message slides (clockwise for received messages, which slide right; anticlockwise for sent
/// ones), the reply arrow spinning into place in its middle; past the reply distance it fills
/// with the primary colour and pops on a bouncy spring. Positioned in the gap the bubble opens.
fn swipe_reply_badge(dx: f32, msg_id: u32, window: &mut Window, cx: &mut App) -> AnyElement {
    const POP: Spring = Spring {
        damping: 0.42,
        stiffness: 900.0,
    };
    let progress = (dx.abs() / SWIPE_REPLY_AT).clamp(0.0, 1.0);
    let triggered = dx.abs() >= SWIPE_REPLY_AT;
    let pop = gpui_base::transition(
        SharedString::from(format!("swipe-pop-{msg_id}")),
        if triggered { 1.0f32 } else { 0.0 },
        gpui_base::Transition::new(POP.duration()).ease(POP.ease()),
        window,
        cx,
    );
    let eased = 1.0 - (1.0 - progress).powi(3);
    let size = 34.0 * (0.55 + 0.45 * eased + 0.14 * pop);
    let fill: Hsla = blend(color(ColorRole::SECONDARY_CONTAINER), color(ColorRole::PRIMARY), pop.clamp(0.0, 1.0)).into();
    let ink: Hsla = blend(
        color(ColorRole::ON_SECONDARY_CONTAINER),
        color(ColorRole::ON_PRIMARY),
        pop.clamp(0.0, 1.0),
    )
    .into();
    let ring: Hsla = blend(color(ColorRole::PRIMARY), color(ColorRole::ON_PRIMARY), pop.clamp(0.0, 1.0)).into();
    let clockwise = dx > 0.0;
    let sweep = progress * 0.92 * std::f32::consts::TAU;
    let badge = div()
        .relative()
        .size(px(size))
        .child(
            canvas(|_, _, _| {}, move |bounds, _, window, _| {
                let c = bounds.center();
                let r = f32::from(bounds.size.width) / 2.0;
                window.paint_quad(fill_quad(bounds, fill, r));
                if sweep < 0.05 {
                    return;
                }
                // The circular arrow: from the top, round the badge, with a head at its end.
                let rr = (r - 4.0).max(2.0);
                let dir = if clockwise { 1.0 } else { -1.0 };
                let start = -std::f32::consts::FRAC_PI_2;
                let at = |a: f32, radius: f32| point(c.x + px(radius * a.cos()), c.y + px(radius * a.sin()));
                let steps = 40usize;
                let mut arc = PathBuilder::stroke(px(2.4));
                arc.move_to(at(start, rr));
                for i in 1..=steps {
                    arc.line_to(at(start + dir * sweep * i as f32 / steps as f32, rr));
                }
                if let Ok(path) = arc.build() {
                    window.paint_path(path, ring);
                }
                let end = start + dir * sweep;
                let tangent = (-end.sin() * dir, end.cos() * dir);
                let radial = (end.cos(), end.sin());
                let tip = at(end, rr) + point(px(tangent.0 * 3.2), px(tangent.1 * 3.2));
                let back = at(end, rr) - point(px(tangent.0 * 1.6), px(tangent.1 * 1.6));
                let mut head = PathBuilder::fill();
                head.move_to(tip);
                head.line_to(back + point(px(radial.0 * 3.0), px(radial.1 * 3.0)));
                head.line_to(back - point(px(radial.0 * 3.0), px(radial.1 * 3.0)));
                head.close();
                if let Ok(path) = head.build() {
                    window.paint_path(path, ring);
                }
            })
            .absolute()
            .inset_0(),
        )
        .child(
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    gpui_kit_material::icons::Icon::from(Symbol::REPLY)
                        .size(px(15.0 * (0.8 + 0.2 * eased + 0.1 * pop)))
                        .color(ink.opacity(eased))
                        // Spins half a turn into place as the swipe goes on.
                        .rotate(if clockwise { -1.0 } else { 1.0 } * (1.0 - eased) * std::f32::consts::PI),
                ),
        );
    // In the middle of the gap, vertically centred on the row.
    let offset = (dx.abs() / 2.0 - size / 2.0).max(0.0);
    div()
        .absolute()
        .top_0()
        .bottom_0()
        .flex()
        .items_center()
        .map(|d| if clockwise { d.left(px(offset)) } else { d.right(px(offset)) })
        .child(badge)
        .into_any_element()
}

/// A filled circle as a quad.
fn fill_quad(bounds: Bounds<Pixels>, color: Hsla, radius: f32) -> PaintQuad {
    fill(bounds, color).corner_radii(px(radius))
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

/// A photo's or video's file name as its title: without the extension, its underscores as
/// spaces. So are the hyphens of a name without spaces ("beach-day"), but not one in a date or a
/// range: "2024-05-12" as three numbers would run backwards in a right-to-left title.
pub(crate) fn clean_media_title(raw_name: &str) -> String {
    let is_extension = |e: &str| {
        (2..=5).contains(&e.len()) && e.bytes().all(|b| b.is_ascii_alphanumeric()) && e.bytes().any(|b| b.is_ascii_alphabetic())
    };
    let base = raw_name.rsplit_once('.').filter(|(_, e)| is_extension(e)).map_or(raw_name, |(stem, _)| stem);
    let one_word = !base.trim().contains(char::is_whitespace);
    let mut title = String::with_capacity(base.len());
    let mut rest = base.chars().peekable();
    while let Some(c) = rest.next() {
        let in_number = title.ends_with(char::is_numeric) && rest.peek().is_some_and(|c| c.is_numeric());
        title.push(if c == '_' || (c == '-' && one_word && !in_number) { ' ' } else { c });
    }
    let title = title.trim();
    if title.is_empty() { raw_name.to_string() } else { title.to_string() }
}

/// Exact vertical `(top_y, bot_y)` interior bounds at horizontal offset `lx` inside
/// a rounded rectangle `(w, h)` with corner radius `r`, ensuring zero GPU corner bleed.
#[inline]
fn rounded_rect_y_bounds(lx: f32, w: f32, h: f32, r: f32) -> (f32, f32) {
    let r = r.min(w * 0.5).min(h * 0.5).max(0.0);
    let dx = if lx < r {
        r - lx
    } else if lx > w - r {
        lx - (w - r)
    } else {
        0.0
    };
    let dy = (r * r - dx * dx).max(0.0).sqrt();
    (r - dy, h - r + dy)
}

/// Hardware-accelerated Material 3 Expressive editorial artwork canvas for illustrative photos:
/// Soft layered tonal hills, glowing ambient horizon bloom, and a luminous spring-curve spline —
/// 100% clipped to concentric `16dp` rounded corners with zero clunky icon-in-a-box placeholders.
pub(crate) fn render_editorial_photo_canvas(msg_id: MsgId, is_out: bool) -> AnyElement {
    let seed = msg_id.0;
    let p_col = color(ColorRole::PRIMARY);
    let t_col = color(ColorRole::TERTIARY);
    let pc_col = color(ColorRole::PRIMARY_CONTAINER);
    let tc_col = color(ColorRole::TERTIARY_CONTAINER);
    let sc_col = color(ColorRole::SECONDARY_CONTAINER);

    let (sky_top, sky_bot, hill_far, hill_near, glow_col, curve_col) = match seed % 3 {
        0 => (
            blend(tc_col, rgb(0x1b152a).into(), 0.35),
            blend(pc_col, sc_col, 0.45),
            blend(sc_col, p_col, 0.28),
            blend(rgb(0x14111d).into(), tc_col, 0.42),
            if is_out { t_col } else { p_col },
            blend(rgb(0xffffff).into(), p_col, 0.35),
        ),
        1 => (
            blend(pc_col, rgb(0x121b22).into(), 0.38),
            blend(tc_col, sc_col, 0.5),
            blend(pc_col, t_col, 0.32),
            blend(rgb(0x12151f).into(), pc_col, 0.38),
            t_col,
            blend(rgb(0xffffff).into(), t_col, 0.35),
        ),
        _ => (
            blend(sc_col, rgb(0x1c1424).into(), 0.32),
            blend(tc_col, pc_col, 0.5),
            blend(tc_col, p_col, 0.3),
            blend(rgb(0x15111e).into(), sc_col, 0.4),
            p_col,
            blend(rgb(0xffffff).into(), p_col, 0.4),
        ),
    };
    let phase = (seed as f32) * 0.85;

    div()
        .absolute()
        .inset_0()
        .rounded(px(16.0))
        .bg(linear_gradient(
            145.0,
            linear_color_stop(sky_top, 0.0),
            linear_color_stop(sky_bot, 1.0),
        ))
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let ox = f32::from(bounds.origin.x);
                    let oy = f32::from(bounds.origin.y);
                    let w = f32::from(bounds.size.width);
                    let h = f32::from(bounds.size.height);
                    if w <= 4.0 || h <= 4.0 {
                        return;
                    }
                    let r = 16.0_f32;

                    // 1. Silky multi-layered atmospheric radial glow bloom (zero hard stepped rings)
                    let orb_x = ox + w * (0.28 + 0.44 * ((phase * 0.7).sin() * 0.5 + 0.5));
                    let orb_y = oy + h * 0.36;
                    for step in (0..10).rev() {
                        let frac = (step as f32 + 1.0) / 10.0;
                        let rad = 10.0 + frac * 44.0;
                        let alpha = (1.0 - frac).powf(1.5) * 0.14 + 0.018;
                        let d = rad * 2.0;
                        window.paint_quad(
                            fill(
                                Bounds {
                                    origin: point(px(orb_x - rad), px(orb_y - rad)),
                                    size: size(px(d), px(d)),
                                },
                                glow_col.opacity(alpha),
                            )
                            .corner_radii(px(rad)),
                        );
                    }

                    // 2. Two concentric organic M3E landscape ridges strictly clipped inside the 16dp frame
                    let steps = 48usize;
                    let paint_ridge = |base_frac: f32,
                                       amp1: f32,
                                       amp2: f32,
                                       ph: f32,
                                       col: Rgba,
                                       window: &mut Window| {
                        let mut b = PathBuilder::fill();
                        let mut first = true;
                        for i in 0..=steps {
                            let u = (i as f32) / (steps as f32);
                            let lx = u * w;
                            let (top_y, bot_y) = rounded_rect_y_bounds(lx, w, h, r);
                            let wave = (u * std::f32::consts::TAU * 0.85 + ph).sin() * amp1
                                + (u * std::f32::consts::TAU * 1.65 - ph * 0.6).cos() * amp2;
                            let lo = (top_y + 2.0).min(bot_y);
                            let y = (h * base_frac + wave).clamp(lo, bot_y);
                            let pt = point(px(ox + lx), px(oy + y));
                            if first {
                                b.move_to(pt);
                                first = false;
                            } else {
                                b.line_to(pt);
                            }
                        }
                        for i in (0..=steps).rev() {
                            let u = (i as f32) / (steps as f32);
                            let lx = u * w;
                            let (_, bot_y) = rounded_rect_y_bounds(lx, w, h, r);
                            b.line_to(point(px(ox + lx), px(oy + bot_y)));
                        }
                        b.close();
                        if let Ok(path) = b.build() {
                            window.paint_path(path, col);
                        }
                    };

                    paint_ridge(0.58, 12.0, 6.0, phase, hill_far.opacity(0.62), window);
                    paint_ridge(0.74, 9.0, 5.0, phase + 1.9, hill_near.opacity(0.78), window);

                    // 3. Delicate luminous spring-damping accent ribbon floating across the sky
                    let mut ribbon = PathBuilder::fill();
                    let thickness = 2.2_f32;
                    let mut started = false;
                    for i in 0..=steps {
                        let u = (i as f32) / (steps as f32);
                        let lx = 14.0 + u * (w - 28.0);
                        let env = (-2.6 * u).exp();
                        let osc = (u * std::f32::consts::TAU * 2.1 + phase).sin() * env * 22.0;
                        let y = h * 0.44 - osc;
                        let pt = point(px(ox + lx), px(oy + y - thickness * 0.5));
                        if !started {
                            ribbon.move_to(pt);
                            started = true;
                        } else {
                            ribbon.line_to(pt);
                        }
                    }
                    for i in (0..=steps).rev() {
                        let u = (i as f32) / (steps as f32);
                        let lx = 14.0 + u * (w - 28.0);
                        let env = (-2.6 * u).exp();
                        let osc = (u * std::f32::consts::TAU * 2.1 + phase).sin() * env * 22.0;
                        let y = h * 0.44 - osc;
                        ribbon.line_to(point(px(ox + lx), px(oy + y + thickness * 0.5)));
                    }
                    ribbon.close();
                    if let Ok(path) = ribbon.build() {
                        window.paint_path(path, curve_col.opacity(0.42));
                    }
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Atmospheric GPU-painted cinema stage backdrop for video bubbles (zero clunky outline box).
pub(crate) fn render_cinema_video_canvas(msg_id: MsgId, is_playing: bool) -> AnyElement {
    let p_col = color(ColorRole::PRIMARY);
    let t_col = color(ColorRole::TERTIARY);
    let bg_top = blend(rgb(0x0d0b15).into(), color(ColorRole::TERTIARY_CONTAINER), 0.16);
    let bg_bot = blend(rgb(0x111520).into(), color(ColorRole::PRIMARY_CONTAINER), 0.20);
    let seed = (msg_id.0 as f32) * 0.7;

    let paint_stage = move |t: f32| {
        canvas(
            |_, _, _| {},
            move |bounds, _, window, _| {
                let ox = f32::from(bounds.origin.x);
                let oy = f32::from(bounds.origin.y);
                let w = f32::from(bounds.size.width);
                let h = f32::from(bounds.size.height);
                if w <= 4.0 || h <= 4.0 {
                    return;
                }
                let r = 16.0_f32;
                let phase = if is_playing {
                    t * std::f32::consts::TAU + seed
                } else {
                    seed
                };

                // Soft feathered volumetric concert/cinema bokeh blooms safely inset from rounded corners
                let spots = [
                    (0.30 + 0.04 * phase.sin(), 0.44, 38.0_f32, p_col, 0.14),
                    (0.70 - 0.04 * phase.cos(), 0.40, 40.0_f32, t_col, 0.13),
                    (0.50 + 0.05 * (phase * 0.7).sin(), 0.58, 42.0_f32, p_col, 0.10),
                ];
                for (fx, fy, max_rad, col, base_alpha) in spots {
                    let cx = ox + w * fx;
                    let cy = oy + h * fy;
                    let boost = if is_playing { 1.35 } else { 1.0 };
                    for step in (0..6).rev() {
                        let frac = (step as f32 + 1.0) / 6.0;
                        let rad = max_rad * (0.28 + 0.72 * frac);
                        let alpha = base_alpha * boost * (1.0 - frac * 0.78) * 0.42;
                        let d = rad * 2.0;
                        window.paint_quad(
                            fill(
                                Bounds {
                                    origin: point(px(cx - rad), px(cy - rad)),
                                    size: size(px(d), px(d)),
                                },
                                col.opacity(alpha),
                            )
                            .corner_radii(px(rad)),
                        );
                    }
                }

                // Subtle glowing audio/light horizon wave along the lower third of the cinema frame
                let steps = 44usize;
                let mut b = PathBuilder::fill();
                let mut first = true;
                for i in 0..=steps {
                    let u = (i as f32) / (steps as f32);
                    let lx = u * w;
                    let (top_y, bot_y) = rounded_rect_y_bounds(lx, w, h, r);
                    let wave = (u * std::f32::consts::TAU * 1.4 + phase).sin() * 8.0
                        + (u * std::f32::consts::TAU * 2.7 - phase * 1.3).cos() * 4.0;
                    let lo = (top_y + 2.0).min(bot_y);
                    let y = (h * 0.74 + wave).clamp(lo, bot_y);
                    let pt = point(px(ox + lx), px(oy + y));
                    if first {
                        b.move_to(pt);
                        first = false;
                    } else {
                        b.line_to(pt);
                    }
                }
                for i in (0..=steps).rev() {
                    let u = (i as f32) / (steps as f32);
                    let lx = u * w;
                    let (_, bot_y) = rounded_rect_y_bounds(lx, w, h, r);
                    b.line_to(point(px(ox + lx), px(oy + bot_y)));
                }
                b.close();
                if let Ok(path) = b.build() {
                    window.paint_path(
                        path,
                        blend(p_col, t_col, 0.45).opacity(if is_playing { 0.24 } else { 0.15 }),
                    );
                }
            },
        )
        .size_full()
    };

    let base = div()
        .absolute()
        .inset_0()
        .rounded(px(16.0))
        .bg(linear_gradient(
            155.0,
            linear_color_stop(bg_top, 0.0),
            linear_color_stop(bg_bot, 1.0),
        ));
    if is_playing {
        base.with_animation(
            ("vid-stage-glow", msg_id.0),
            Animation::new(Duration::from_millis(3600)).repeat(),
            move |el, t| el.child(paint_stage(t)),
        )
        .into_any_element()
    } else {
        base.child(paint_stage(0.0)).into_any_element()
    }
}

/// Material 3 Expressive draggable wavy video progress scrubber:
/// - Left (played): smooth sinusoidal wave with analytical uniform normal thickness and
///   rounded end-caps, springing flat when paused and rippling gently while playing.
/// - Center: tall vertical rounded-pill handle separated by crisp 6.5dp stop-gaps on both sides
///   (widening with a soft tonal halo while actively dragged).
/// - Right (unplayed): clean straight rounded track.
#[allow(clippy::too_many_arguments)]
pub(crate) fn render_m3e_wavy_video_scrubber(
    id_prefix: &'static str,
    msg_id: MsgId,
    duration_sec: u16,
    is_playing: bool,
    progress: f32,
    live_elapsed_sec: f32,
    is_dragging: bool,
    scrubber_h: f32,
    view: Entity<HushpeerApp>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let raw_p = color(ColorRole::PRIMARY);
    let luma = 0.2126 * raw_p.r + 0.7152 * raw_p.g + 0.0722 * raw_p.b;
    // Ensure luminous, vibrant wave contrast on dark video frames in both dark and light themes.
    let wave_col = if luma < 0.56 {
        blend(raw_p, rgb(0xffffff).into(), (0.72 - luma).clamp(0.22, 0.62))
    } else {
        raw_p
    };
    let track_col = gpui::white().opacity(0.32);

    // M3E FastSpatial spring flattens the played wave smoothly when paused and lifts it when playing/scrubbing.
    let wave_target = if is_playing {
        1.0_f32
    } else if is_dragging {
        0.72_f32
    } else {
        0.0_f32
    };
    let wave_amp_t = motion::token_value(
        (id_prefix, msg_id.0),
        wave_target,
        MotionToken::FastSpatial,
        window,
        cx,
    )
    .clamp(0.0, 1.15);

    let scrub_bounds = Rc::new(Cell::new((0.0_f32, 240.0_f32)));
    let scrub_bounds_down = scrub_bounds.clone();
    let v_scrub = view.clone();
    let v_up = view.clone();
    let v_click = view;

    div()
        .id((id_prefix, msg_id.0))
        .w_full()
        .h(px(scrubber_h))
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |e, _, cx| {
            cx.stop_propagation();
            let (ox, w) = scrub_bounds_down.get();
            v_scrub.update(cx, |this, cx| {
                this.begin_scrub_drag(
                    ScrubTarget::Video {
                        msg_id,
                        duration_sec,
                    },
                    ox,
                    w,
                    f32::from(e.position.x),
                    cx,
                );
            });
        })
        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
            cx.stop_propagation();
            v_up.update(cx, |this, cx| {
                this.end_scrub_drag(cx);
            });
        })
        .on_click(move |_, _, cx| {
            // Prevent release after click/drag from bubbling up and toggling card play/pause,
            // and always ensure scrub drag state is released.
            cx.stop_propagation();
            v_click.update(cx, |this, cx| {
                this.end_scrub_drag(cx);
            });
        })
        .child(
            canvas(
                |_, _, _| {},
                move |bounds, _, window, _| {
                    let ox = f32::from(bounds.origin.x);
                    let oy = f32::from(bounds.origin.y);
                    let w = f32::from(bounds.size.width);
                    let h = f32::from(bounds.size.height);
                    scrub_bounds.set((ox, w));
                    if w <= 16.0 || h <= 6.0 {
                        return;
                    }

                    let cy = oy + h * 0.5;
                    let handle_w = if is_dragging { 4.8_f32 } else { 3.8_f32 };
                    let handle_h = if is_dragging {
                        (h - 2.0).clamp(18.0, 24.0)
                    } else {
                        (h - 4.0).clamp(16.0, 21.0)
                    };
                    let half_hw = handle_w * 0.5;
                    let usable_w = (w - handle_w).max(1.0);
                    let hx = ox + half_hw + progress.clamp(0.0, 1.0) * usable_w;
                    let stop_gap = if is_dragging { 7.5_f32 } else { 6.5_f32 };
                    let stroke_h = 3.2_f32;
                    let half_t = stroke_h * 0.5;

                    // 1. Played left segment: animated M3E sinusoidal wave with analytical normal thickness
                    let wave_start_x = ox + half_t;
                    let wave_end_x = hx - stop_gap - half_t;
                    if wave_end_x > wave_start_x + 1.5 {
                        let wave_len = wave_end_x - wave_start_x;
                        let amp = 3.2_f32 * wave_amp_t;
                        if amp < 0.08 {
                            // Flat straight played bar when paused
                            window.paint_quad(
                                fill(
                                    Bounds {
                                        origin: point(px(ox), px(cy - half_t)),
                                        size: size(
                                            px((hx - stop_gap - ox).max(stroke_h)),
                                            px(stroke_h),
                                        ),
                                    },
                                    wave_col,
                                )
                                .corner_radii(px(half_t)),
                            );
                        } else {
                            let omega = std::f32::consts::TAU / 24.0_f32;
                            let phase = live_elapsed_sec * 4.8_f32;
                            let steps = ((wave_len / 2.0).ceil() as usize).clamp(14, 180);
                            let mut top_pts = Vec::with_capacity(steps + 1);
                            let mut bot_pts = Vec::with_capacity(steps + 1);

                            for i in 0..=steps {
                                let u = (i as f32) / (steps as f32);
                                let lx = u * wave_len;
                                let x = wave_start_x + lx;
                                let theta = lx * omega - phase;
                                let y = cy + amp * theta.sin();
                                let dydx = amp * omega * theta.cos();
                                let inv_len = 1.0 / (1.0 + dydx * dydx).sqrt();
                                let nx = dydx * inv_len * half_t;
                                let ny = inv_len * half_t;
                                top_pts.push(point(px(x + nx), px(y - ny)));
                                bot_pts.push(point(px(x - nx), px(y + ny)));
                            }

                            let mut pb = PathBuilder::fill();
                            pb.move_to(top_pts[0]);
                            for &pt in &top_pts[1..] {
                                pb.line_to(pt);
                            }
                            for &pt in bot_pts.iter().rev() {
                                pb.line_to(pt);
                            }
                            pb.close();
                            if let Ok(path) = pb.build() {
                                window.paint_path(path, wave_col);
                            }

                            // Smooth circular end-caps at start and end of sinusoidal wave
                            let y0 = cy + amp * (-phase).sin();
                            let y1 = cy + amp * (wave_len * omega - phase).sin();
                            for (cap_x, cap_y) in [(wave_start_x, y0), (wave_end_x, y1)] {
                                window.paint_quad(
                                    fill(
                                        Bounds {
                                            origin: point(px(cap_x - half_t), px(cap_y - half_t)),
                                            size: size(px(stroke_h), px(stroke_h)),
                                        },
                                        wave_col,
                                    )
                                    .corner_radii(px(half_t)),
                                );
                            }
                        }
                    }

                    // 2. Unplayed right segment: straight rounded track after the stop-gap
                    let track_start_x = hx + stop_gap;
                    let track_w = (ox + w) - track_start_x;
                    if track_w > 2.5 {
                        window.paint_quad(
                            fill(
                                Bounds {
                                    origin: point(px(track_start_x), px(cy - half_t)),
                                    size: size(px(track_w), px(stroke_h)),
                                },
                                track_col,
                            )
                            .corner_radii(px(half_t)),
                        );
                    }

                    // 3. Tall M3 Expressive vertical pill handle (with subtle press halo when dragging)
                    if is_dragging {
                        let halo_w = handle_w + 8.0;
                        let halo_h = (handle_h + 4.0).min(h);
                        window.paint_quad(
                            fill(
                                Bounds {
                                    origin: point(
                                        px(hx - halo_w * 0.5),
                                        px(cy - halo_h * 0.5),
                                    ),
                                    size: size(px(halo_w), px(halo_h)),
                                },
                                wave_col.opacity(0.24),
                            )
                            .corner_radii(px(halo_w * 0.5)),
                        );
                    }
                    window.paint_quad(
                        fill(
                            Bounds {
                                origin: point(px(hx - half_hw), px(cy - handle_h * 0.5)),
                                size: size(px(handle_w), px(handle_h)),
                            },
                            wave_col,
                        )
                        .corner_radii(px(half_hw)),
                    );
                },
            )
            .size_full(),
        )
        .into_any_element()
}

/// Sculpted Material 3 Expressive audio waveform for voice notes:
/// - 28 bold rounded-pill capsules with smooth Catmull-Rom amplitude contouring
/// - Authentic M3E vertical pill scrubber handle with breathing stop-gap (nearby bars duck smoothly)
/// - Crisp played/unplayed tonal contrast, acoustic ripple near playhead, and full drag scrubbing.
#[allow(clippy::too_many_arguments)]
fn render_voice_waveform_canvas(
    bars: [u8; 16],
    is_out: bool,
    is_active: bool,
    is_playing: bool,
    is_dragging: bool,
    progress: f32,
    live_elapsed_sec: f32,
    speed_mult: f32,
    fg: Rgba,
    bounds_out: Rc<Cell<(f32, f32)>>,
) -> AnyElement {
    let active_col = if is_out {
        fg
    } else {
        color(ColorRole::PRIMARY)
    };
    let accent_col = if is_out {
        rgb(0xffffff).into()
    } else {
        color(ColorRole::TERTIARY)
    };
    let unplayed_col = if is_out {
        fg.opacity(0.26)
    } else {
        color(ColorRole::ON_SURFACE_VARIANT).opacity(0.28)
    };

    canvas(
        |_, _, _| {},
        move |bounds, _, window, _| {
            let ox = f32::from(bounds.origin.x);
            let oy = f32::from(bounds.origin.y);
            let w = f32::from(bounds.size.width);
            let h = f32::from(bounds.size.height);
            bounds_out.set((ox, w));
            if w <= 12.0 || h <= 6.0 {
                return;
            }

            const BAR_COUNT: usize = 28;
            let bar_w = 3.6_f32;
            let usable_w = (w - bar_w).max(1.0);
            let step_x = usable_w / ((BAR_COUNT - 1) as f32);
            let cy = oy + h * 0.5;
            let max_h = (h - 4.0).max(12.0);
            let min_h = 4.2_f32;
            let wave_time = live_elapsed_sec * (3.4 * speed_mult.clamp(1.0, 2.0));
            let show_handle = is_active || is_dragging;
            let hx = ox + bar_w * 0.5 + progress.clamp(0.0, 1.0) * usable_w;

            // Smooth Catmull-Rom sample helper across the 16 stored amplitude values
            let sample_amp = |pos: f32| -> f32 {
                let p = pos.clamp(0.0, 15.0);
                let i1 = (p.floor() as usize).min(15);
                let i0 = i1.saturating_sub(1);
                let i2 = (i1 + 1).min(15);
                let i3 = (i1 + 2).min(15);
                let t = p - (i1 as f32);
                let y0 = (bars[i0] as f32) / 16.0;
                let y1 = (bars[i1] as f32) / 16.0;
                let y2 = (bars[i2] as f32) / 16.0;
                let y3 = (bars[i3] as f32) / 16.0;
                let t2 = t * t;
                let t3 = t2 * t;
                0.5 * ((2.0 * y1)
                    + (-y0 + y2) * t
                    + (2.0 * y0 - 5.0 * y1 + 4.0 * y2 - y3) * t2
                    + (-y0 + 3.0 * y1 - 3.0 * y2 + y3) * t3)
            };

            for i in 0..BAR_COUNT {
                let frac = (i as f32) / ((BAR_COUNT - 1) as f32);
                let bx = ox + (i as f32) * step_x;
                let bx_center = bx + bar_w * 0.5;

                // M3 Expressive stop-gap: bars right under the vertical handle part gracefully
                let mut gap_scale = 1.0_f32;
                let mut gap_alpha = 1.0_f32;
                if show_handle {
                    let dist_px = (bx_center - hx).abs();
                    let clear_r = if is_dragging { 5.2 } else { 4.4 };
                    if dist_px < clear_r {
                        continue;
                    }
                    if dist_px < clear_r + 5.5 {
                        let u = ((dist_px - clear_r) / 5.5).clamp(0.0, 1.0);
                        let ease = u * u * (3.0 - 2.0 * u);
                        gap_scale = 0.45 + 0.55 * ease;
                        gap_alpha = 0.45 + 0.55 * ease;
                    }
                }

                let mut amp = sample_amp(frac * 15.0).clamp(0.14, 1.0);
                // Organic sculpted speech phrasing envelope (soft ends, lush peaks)
                let edge_taper = 0.70 + 0.30 * (frac * std::f32::consts::PI).sin().powf(0.38);
                amp = (amp * edge_taper).clamp(0.14, 1.0);

                // Expressive acoustic wave ripple trailing behind the active playhead
                let dist_to_head = (frac - progress).abs();
                let near_head = if is_playing {
                    (1.0 - (dist_to_head / 0.16)).clamp(0.0, 1.0)
                } else {
                    0.0
                };
                if is_playing {
                    let ripple = (wave_time * 2.5 - (i as f32) * 0.48).sin() * 0.5 + 0.5;
                    let boost = 0.80 + 0.20 * ripple + 0.24 * near_head;
                    amp = (amp * boost).clamp(0.14, 1.0);
                }

                let bar_h = ((min_h + amp * (max_h - min_h)) * gap_scale).clamp(min_h, max_h);
                let by = cy - bar_h * 0.5;

                let bar_col = if show_handle {
                    if bx_center <= hx {
                        let crest = if near_head > 0.2 {
                            blend(active_col, accent_col, near_head * 0.42)
                        } else if amp > 0.72 {
                            blend(active_col, accent_col, (amp - 0.72) * 0.55)
                        } else {
                            active_col
                        };
                        crest.opacity(gap_alpha)
                    } else {
                        unplayed_col.opacity(gap_alpha)
                    }
                } else {
                    // Idle sculpted M3E tonal depth (vivid peaks -> softer valleys)
                    let idle_alpha = 0.54 + 0.44 * amp;
                    if amp > 0.78 {
                        blend(active_col, accent_col, (amp - 0.78) * 0.45).opacity(idle_alpha)
                    } else {
                        active_col.opacity(idle_alpha)
                    }
                };

                window.paint_quad(
                    fill(
                        Bounds {
                            origin: point(px(bx), px(by)),
                            size: size(px(bar_w), px(bar_h)),
                        },
                        bar_col,
                    )
                    .corner_radii(px(bar_w * 0.5)),
                );
            }

            // Material 3 Expressive vertical pill scrubber handle
            if show_handle {
                let thumb_w = if is_dragging { 4.8_f32 } else { 3.8_f32 };
                let thumb_h = if is_dragging {
                    (h - 3.0).clamp(22.0, 28.0)
                } else {
                    (h - 6.0).clamp(20.0, 25.0)
                };
                if is_dragging || is_playing {
                    let halo_w = if is_dragging { 12.0_f32 } else { 9.5_f32 };
                    let halo_h = (thumb_h + 4.0).min(h);
                    window.paint_quad(
                        fill(
                            Bounds {
                                origin: point(px(hx - halo_w * 0.5), px(cy - halo_h * 0.5)),
                                size: size(px(halo_w), px(halo_h)),
                            },
                            active_col.opacity(if is_dragging { 0.24 } else { 0.14 }),
                        )
                        .corner_radii(px(halo_w * 0.5)),
                    );
                }
                window.paint_quad(
                    fill(
                        Bounds {
                            origin: point(px(hx - thumb_w * 0.5), px(cy - thumb_h * 0.5)),
                            size: size(px(thumb_w), px(thumb_h)),
                        },
                        if is_out {
                            blend(active_col, rgb(0xffffff).into(), 0.25)
                        } else {
                            active_col
                        },
                    )
                    .corner_radii(px(thumb_w * 0.5)),
                );
            }
        },
    )
    .size_full()
    .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn render_attachment_body(
    msg_id: MsgId,
    att: AttachmentData,
    caption: &str,
    is_out: bool,
    voice_pb: Option<(bool, f32, u16, f32)>,
    voice_speed_idx: usize,
    video_pb: Option<(bool, f32, u16, f32)>,
    scrub_voice_dragging: bool,
    scrub_video_dragging: bool,
    media_inner_w: f32,
    fg: Rgba,
    embedded_meta: Option<AnyElement>,
    view: Entity<HushpeerApp>,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let caption_el = (!caption.trim().is_empty()).then(|| {
        div()
            .px(px(9.0))
            .pt(px(7.0))
            .text_size(px(13.5))
            .line_height(px(19.0))
            .whitespace_normal()
            .text_color(fg)
            .child(crate::render_flag_text(caption.to_string()))
    });

    match att {
        AttachmentData::Photo {
            path,
            name,
            size_label,
        } => {
            let card_w = media_inner_w.clamp(244.0, 316.0);
            let card_h = (card_w * 0.62).clamp(152.0, 194.0);
            let has_real_file = !path.is_empty() && PathBuf::from(&path).exists();
            let title = clean_media_title(&name);
            let has_caption = !caption.trim().is_empty();
            let photo_pill_blur = crate::backdrop_blur_bg(
                rgba(0x1e212a58).into(),
                16.0,
                window.scale_factor(),
            );
            let zoom_sym = Symbol::named("open_in_full")
                .or_else(|| Symbol::named("zoom_in"))
                .unwrap_or(Symbol::ADD);
            let lb_media = LightboxMedia::Photo {
                path: path.clone(),
                name: name.clone(),
                size_label: size_label.clone(),
                is_out,
            };
            let v_open = view.clone();
            let lb_open = lb_media.clone();
            let v_zoom_btn = view;

            let photo_frame = div()
                .id(("photo-card", msg_id.0))
                .relative()
                .w(px(card_w))
                .h(px(card_h))
                .rounded(px(16.0))
                .overflow_hidden()
                .cursor_pointer()
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let media = lb_open.clone();
                    v_open.update(cx, |this, cx| {
                        this.open_media_lightbox(msg_id, media, cx);
                    });
                })
                .child(if has_real_file {
                    img(PathBuf::from(path))
                        .w_full()
                        .h_full()
                        .rounded(px(16.0))
                        .object_fit(ObjectFit::Cover)
                        .into_any_element()
                } else {
                    render_editorial_photo_canvas(msg_id, is_out)
                })
                // Top strokeless Google frosted backdrop-blur size capsule + zoom button
                .child(
                    div()
                        .absolute()
                        .top(px(9.0))
                        .left(px(9.0))
                        .right(px(9.0))
                        .flex()
                        .items_center()
                        .justify_between()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .px(px(9.0))
                                .py(px(3.5))
                                .rounded_full()
                                .bg(photo_pill_blur)
                                .child(
                                    gpui_kit_material::icons::Icon::from(Symbol::IMAGE)
                                        .size(px(12.5))
                                        .color(rgb(0xf6f4ff)),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(rgb(0xf6f4ff))
                                        .child(size_label),
                                ),
                        )
                        .child({
                            let zid = ("photo-zoom", msg_id.0);
                            let (z_im, z_state) = frame_pace::sample_interactive(zid, window, cx);
                            frame_pace::bind_interactive(
                                div()
                                    .id(zid)
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(28.0))
                                    .rounded(px(z_im.morph_radius(14.0, 8.0)))
                                    .bg(photo_pill_blur)
                                    .cursor_pointer()
                                    .child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .rounded(px(z_im.morph_radius(14.0, 8.0)))
                                            .bg(gpui::white().opacity(z_im.state_layer_alpha())),
                                    )
                                    .child(
                                        gpui_kit_material::icons::Icon::from(zoom_sym)
                                            .size(px(14.5))
                                            .color(rgb(0xf6f4ff)),
                                    ),
                                z_state,
                            )
                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                cx.stop_propagation();
                            })
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                let media = lb_media.clone();
                                v_zoom_btn.update(cx, |this, cx| {
                                    this.open_media_lightbox(msg_id, media, cx);
                                });
                            })
                        }),
                )
                // Concentric bottom gradient scrim with clean human title (and timestamp pill if captionless)
                .when(!has_real_file || !has_caption, |d| {
                    d.child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .h(px(48.0))
                            .rounded_b(px(16.0))
                            .bg(linear_gradient(
                                180.0,
                                linear_color_stop(gpui::black().opacity(0.0), 0.0),
                                linear_color_stop(gpui::black().opacity(0.66), 1.0),
                            ))
                            .px(px(11.0))
                            .pb(px(9.0))
                            .flex()
                            .items_end()
                            .justify_between()
                            .gap(px(8.0))
                            .child(if !has_real_file {
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0xffffff))
                                    .child(crate::render_name(&title))
                                    .into_any_element()
                            } else {
                                div().flex_1().into_any_element()
                            })
                            .children(embedded_meta),
                    )
                });

            div()
                .flex()
                .flex_col()
                .child(photo_frame)
                .children(caption_el)
                .into_any_element()
        }

        AttachmentData::Video {
            path,
            name,
            size_label,
            duration_sec,
        } => {
            let v_vid = view.clone();
            let v_zoom = view.clone();
            let v_scrub = view;
            let card_w = media_inner_w.clamp(254.0, 320.0);
            let card_h = (card_w * 0.62).clamp(164.0, 198.0);
            let is_video_active = video_pb.is_some();
            let is_video_playing = video_pb.is_some_and(|(playing, _, _, _)| playing);
            let video_progress = video_pb.map_or(0.0, |(_, p, _, _)| p);
            let video_elapsed_sec = video_pb.map_or(0, |(_, _, e, _)| e);
            let video_live_sec = video_pb.map_or(0.0, |(_, _, _, s)| s);
            let dur_label = if is_video_active {
                format!(
                    "{:01}:{:02} / {:01}:{:02}",
                    video_elapsed_sec / 60,
                    video_elapsed_sec % 60,
                    duration_sec / 60,
                    duration_sec % 60
                )
            } else {
                format!("{:01}:{:02}", duration_sec / 60, duration_sec % 60)
            };
            let title = clean_media_title(&name);
            let media_pill_blur = crate::backdrop_blur_bg(
                rgba(0x1e212a58).into(),
                16.0,
                window.scale_factor(),
            );
            let vid_play_shape = if is_video_playing {
                ShapeKind::Cookie4Sided
            } else {
                ShapeKind::Cookie7Sided
            };
            let zoom_sym = Symbol::named("open_in_full")
                .or_else(|| Symbol::named("zoom_in"))
                .unwrap_or(Symbol::ADD);
            let lb_video = LightboxMedia::Video {
                path,
                name,
                size_label: size_label.clone(),
                duration_sec,
            };

            let wavy_scrubber = render_m3e_wavy_video_scrubber(
                "vid-wavy",
                msg_id,
                duration_sec,
                is_video_playing,
                video_progress,
                video_live_sec,
                scrub_video_dragging,
                22.0,
                v_scrub,
                window,
                cx,
            );

            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .id(("vid-card", msg_id.0))
                        .relative()
                        .w(px(card_w))
                        .h(px(card_h))
                        .rounded(px(16.0))
                        .overflow_hidden()
                        .cursor_pointer()
                        .on_click(move |_, _, cx| {
                            cx.stop_propagation();
                            v_vid.update(cx, |this, cx| {
                                this.toggle_video_play(msg_id, duration_sec, cx);
                            });
                        })
                        // Atmospheric GPU cinema canvas
                        .child(render_cinema_video_canvas(msg_id, is_video_playing))
                        // Top strokeless Google frosted backdrop-blur metadata pills + zoom button
                        .child(
                            div()
                                .absolute()
                                .top(px(9.0))
                                .left(px(9.0))
                                .right(px(9.0))
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.5))
                                        .px(px(9.0))
                                        .py(px(3.5))
                                        .rounded_full()
                                        .bg(media_pill_blur)
                                        .child(if is_video_playing {
                                            div()
                                                .size(px(7.0))
                                                .rounded_full()
                                                .bg(color(ColorRole::PRIMARY))
                                                .into_any_element()
                                        } else {
                                            gpui_kit_material::icons::Icon::from(Symbol::VIDEOCAM)
                                                .size(px(13.0))
                                                .color(rgb(0xf6f4ff))
                                                .into_any_element()
                                        })
                                        .child(
                                            div()
                                                .text_size(px(10.5))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(rgb(0xffffff))
                                                .child(dur_label),
                                        ),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .child(
                                            div()
                                                .px(px(8.5))
                                                .py(px(3.5))
                                                .rounded_full()
                                                .bg(media_pill_blur)
                                                .text_size(px(10.0))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(0xf0ecf8))
                                                .child(size_label),
                                        )
                                        .child({
                                            let zid = ("vid-zoom", msg_id.0);
                                            let (z_im, z_state) =
                                                frame_pace::sample_interactive(zid, window, cx);
                                            frame_pace::bind_interactive(
                                                div()
                                                    .id(zid)
                                                    .relative()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .size(px(26.0))
                                                    .rounded(px(z_im.morph_radius(13.0, 8.0)))
                                                    .bg(media_pill_blur)
                                                    .cursor_pointer()
                                                    .child(
                                                        div()
                                                            .absolute()
                                                            .inset_0()
                                                            .rounded(px(z_im
                                                                .morph_radius(13.0, 8.0)))
                                                            .bg(gpui::white()
                                                                .opacity(z_im.state_layer_alpha())),
                                                    )
                                                    .child(
                                                        gpui_kit_material::icons::Icon::from(
                                                            zoom_sym,
                                                        )
                                                        .size(px(14.0))
                                                        .color(rgb(0xf6f4ff)),
                                                    ),
                                                z_state,
                                            )
                                            .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                                cx.stop_propagation();
                                            })
                                            .on_click(move |_, _, cx| {
                                                cx.stop_propagation();
                                                let media = lb_video.clone();
                                                v_zoom.update(cx, |this, cx| {
                                                    this.open_media_lightbox(msg_id, media, cx);
                                                });
                                            })
                                        }),
                                ),
                        )
                        // Center colored Material 3 Expressive scalloped Play/Pause shape
                        // (Cookie7Sided -> spring morphs to Cookie4Sided while playing, opaque PRIMARY)
                        .child({
                            let vpid = ("vid-play-fx", msg_id.0);
                            let (vp_im, vp_state) =
                                frame_pace::sample_interactive(vpid, window, cx);
                            let shape_sz =
                                (58.0 + 3.0 * vp_im.hover - 5.0 * vp_im.press).clamp(51.0, 62.0);
                            div()
                                .absolute()
                                .inset_0()
                                .flex()
                                .items_center()
                                .justify_center()
                                .pb(px(18.0))
                                .child(frame_pace::bind_interactive(
                                    div()
                                        .id(vpid)
                                        .relative()
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .size(px(58.0))
                                        .cursor_pointer()
                                        .child(
                                            div()
                                                .absolute()
                                                .size(px((shape_sz * 0.69).max(32.0)))
                                                .rounded_full()
                                                .bg(color(ColorRole::PRIMARY))
                                                .shadow(elevation::level(3)),
                                        )
                                        .child(
                                            MaterialShape::new(
                                                ("vid-play-shape", msg_id.0),
                                                vid_play_shape,
                                            )
                                            .animated(true)
                                            .motion(MotionToken::FastSpatial)
                                            .color(ColorRole::PRIMARY)
                                            .size(shape_sz),
                                        )
                                        .child(
                                            div()
                                                .absolute()
                                                .inset_0()
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .when(!is_video_playing, |d| d.pl(px(2.0)))
                                                .child(
                                                    gpui_kit_material::icons::Icon::from(
                                                        if is_video_playing {
                                                            Symbol::PAUSE
                                                        } else {
                                                            Symbol::PLAY_ARROW
                                                        },
                                                    )
                                                    .size(px(28.0))
                                                    .color(color(ColorRole::ON_PRIMARY)),
                                                ),
                                        ),
                                    vp_state,
                                ))
                        })
                        // Concentric bottom cinema scrim with clean title, timestamp (if captionless),
                        // and Material 3 Expressive draggable wavy progress indicator
                        .child(
                            div()
                                .absolute()
                                .left_0()
                                .right_0()
                                .bottom_0()
                                .rounded_b(px(16.0))
                                .bg(linear_gradient(
                                    180.0,
                                    linear_color_stop(gpui::black().opacity(0.0), 0.0),
                                    linear_color_stop(gpui::black().opacity(0.78), 1.0),
                                ))
                                .px(px(11.0))
                                .pt(px(14.0))
                                .pb(px(7.0))
                                .flex()
                                .flex_col()
                                .gap(px(2.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .flex_1()
                                                .min_w_0()
                                                .overflow_hidden()
                                                .whitespace_nowrap()
                                                .text_ellipsis()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::SEMIBOLD)
                                                .text_color(rgb(0xffffff))
                                                .child(crate::render_name(&title)),
                                        )
                                        .children(embedded_meta),
                                )
                                .child(wavy_scrubber),
                        ),
                )
                .children(caption_el)
                .into_any_element()
        }

        AttachmentData::Voice { duration_sec, bars } => {
            let v_play = view.clone();
            let v_seek = view.clone();
            let v_seek_up = view.clone();
            let v_seek_click = view.clone();
            let v_speed = view;
            let is_active = voice_pb.is_some();
            let is_playing = voice_pb.is_some_and(|(playing, _, _, _)| playing);
            let progress = voice_pb.map_or(0.0, |(_, p, _, _)| p);
            let elapsed_sec = voice_pb.map_or(0, |(_, _, e, _)| e);
            let live_elapsed_sec = voice_pb.map_or(0.0, |(_, _, _, s)| s);
            let speed_idx = voice_speed_idx % VOICE_PLAYBACK_SPEEDS.len();
            let speed_mult = VOICE_PLAYBACK_SPEEDS[speed_idx];
            let speed_text = voice_speed_label(speed_idx);
            let boosted = speed_idx > 0;

            let dur_text = if is_active {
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

            // Authentic M3E Material Shape morphing on Play/Pause container: Cookie7Sided -> Cookie4Sided
            let voice_play_shape = if is_playing {
                ShapeKind::Cookie4Sided
            } else {
                ShapeKind::Cookie7Sided
            };
            let (play_shape_role, play_fg) = if is_out {
                (ColorRole::ON_PRIMARY, color(ColorRole::PRIMARY))
            } else {
                (ColorRole::PRIMARY, color(ColorRole::ON_PRIMARY))
            };

            let speed_pill_bg = if boosted {
                if is_out {
                    fg.opacity(0.24)
                } else {
                    color(ColorRole::PRIMARY_CONTAINER)
                }
            } else if is_out {
                fg.opacity(0.14)
            } else {
                color(ColorRole::SURFACE_CONTAINER_HIGHEST)
            };
            let speed_pill_fg = if boosted && !is_out {
                color(ColorRole::ON_PRIMARY_CONTAINER)
            } else {
                fg.opacity(0.92)
            };

            let voice_w = media_inner_w.clamp(254.0, 308.0);
            let wave_bounds = Rc::new(Cell::new((0.0_f32, 180.0_f32)));
            let wave_bounds_click = wave_bounds.clone();

            div()
                .flex()
                .flex_col()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(11.0))
                        .w(px(voice_w))
                        // M3E Material Shape Play / Pause focal button (Cookie7Sided -> Cookie4Sided, 44dp)
                        .child({
                            let vpid = ("voice-play", msg_id.0);
                            let (vp_im, vp_state) =
                                frame_pace::sample_interactive(vpid, window, cx);
                            let shape_sz =
                                (44.0 + 2.5 * vp_im.hover - 4.0 * vp_im.press).clamp(39.0, 47.0);
                            frame_pace::bind_interactive(
                                div()
                                    .id(vpid)
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .size(px(44.0))
                                    .cursor_pointer()
                                    .child(
                                        MaterialShape::new(
                                            ("voice-play-shape", msg_id.0),
                                            voice_play_shape,
                                        )
                                        .animated(true)
                                        .motion(MotionToken::FastSpatial)
                                        .color(play_shape_role)
                                        .size(shape_sz),
                                    )
                                    .child(
                                        div()
                                            .absolute()
                                            .inset_0()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .when(!is_playing, |d| d.pl(px(1.5)))
                                            .child(
                                                gpui_kit_material::icons::Icon::from(
                                                    if is_playing {
                                                        Symbol::PAUSE
                                                    } else {
                                                        Symbol::PLAY_ARROW
                                                    },
                                                )
                                                .size(px(22.0))
                                                .color(play_fg),
                                            ),
                                    ),
                                vp_state,
                            )
                            .on_click(move |_, _, cx| {
                                cx.stop_propagation();
                                v_play.update(cx, |this, cx| {
                                    this.toggle_voice_play(msg_id, duration_sec, cx);
                                });
                            })
                        })
                        // Sculpted M3E draggable GPU waveform + compact metadata & speed strip
                        .child(
                            div()
                                .flex()
                                .flex_col()
                                .flex_1()
                                .min_w_0()
                                .gap(px(4.0))
                                .child(
                                    div()
                                        .id(("voice-wave", msg_id.0))
                                        .w_full()
                                        .h(px(34.0))
                                        .cursor_pointer()
                                        .on_mouse_down(MouseButton::Left, move |e, _, cx| {
                                            cx.stop_propagation();
                                            let (ox, w) = wave_bounds_click.get();
                                            v_seek.update(cx, |this, cx| {
                                                this.begin_scrub_drag(
                                                    ScrubTarget::Voice {
                                                        msg_id,
                                                        duration_sec,
                                                    },
                                                    ox,
                                                    w,
                                                    f32::from(e.position.x),
                                                    cx,
                                                );
                                            });
                                        })
                                        .on_mouse_up(MouseButton::Left, move |_, _, cx| {
                                            cx.stop_propagation();
                                            v_seek_up.update(cx, |this, cx| {
                                                this.end_scrub_drag(cx);
                                            });
                                        })
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            v_seek_click.update(cx, |this, cx| {
                                                this.end_scrub_drag(cx);
                                            });
                                        })
                                        .child(render_voice_waveform_canvas(
                                            bars,
                                            is_out,
                                            is_active,
                                            is_playing,
                                            scrub_voice_dragging,
                                            progress,
                                            live_elapsed_sec,
                                            speed_mult,
                                            fg,
                                            wave_bounds,
                                        )),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .gap(px(6.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .when(is_playing, |d| {
                                                    d.child(
                                                        div()
                                                            .size(px(6.0))
                                                            .rounded_full()
                                                            .bg(if is_out {
                                                                fg
                                                            } else {
                                                                color(ColorRole::PRIMARY)
                                                            }),
                                                    )
                                                })
                                                .child(
                                                    div()
                                                        .text_size(px(11.0))
                                                        .font_weight(FontWeight::SEMIBOLD)
                                                        .text_color(fg.opacity(0.86))
                                                        .child(dur_text),
                                                )
                                                // Sleek borderless M3E tonal speed toggle pill
                                                .child({
                                                    let sid = ("voice-spd", msg_id.0);
                                                    let (sp_im, sp_state) =
                                                        frame_pace::sample_interactive(
                                                            sid, window, cx,
                                                        );
                                                    let spd_bg = blend(
                                                        speed_pill_bg,
                                                        speed_pill_fg,
                                                        sp_im.state_layer_alpha(),
                                                    );
                                                    frame_pace::bind_interactive(
                                                        div()
                                                            .id(sid)
                                                            .flex()
                                                            .items_center()
                                                            .justify_center()
                                                            .h(px(20.0))
                                                            .px(px(7.0))
                                                            .rounded(px(sp_im
                                                                .morph_radius(10.0, 5.5)))
                                                            .bg(spd_bg)
                                                            .cursor_pointer()
                                                            .text_size(px(10.0))
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(speed_pill_fg)
                                                            .child(speed_text),
                                                        sp_state,
                                                    )
                                                    .on_click(move |_, _, cx| {
                                                        cx.stop_propagation();
                                                        v_speed.update(cx, |this, cx| {
                                                            this.cycle_voice_speed(cx);
                                                        });
                                                    })
                                                }),
                                        )
                                        .children(embedded_meta),
                                ),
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
    snap: ContextMenuSnapshot,
    ctx_t: f32,
    ctx_alpha: f32,
    open_seq: u64,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let msg_id = snap.msg_id;
    let window_pos = snap.pos;
    let is_pinned = snap.is_pinned;
    let is_outgoing = snap.is_outgoing;
    let can_edit = snap.can_edit;
    let can_forward = snap.can_forward;
    let read_hint = snap.read_hint;

    let item_count = 4usize
        + usize::from(can_forward)
        + usize::from(can_edit)
        + usize::from(is_outgoing);
    let est_menu_h = 56.0 + (item_count as f32 * 43.0) + 38.0;

    let right_drawer = if drawer_open_inline { 344.0 } else { 0.0 };
    let pane_w = (vp_w - pane_left - right_drawer).max(280.0);
    let top_chrome = if cfg!(not(any(target_os = "android", target_os = "ios"))) {
        crate::TITLE_BAR_HEIGHT
    } else {
        0.0
    };
    let px_x = (f32::from(window_pos.x) - pane_left).clamp(14.0, (pane_w - 282.0).max(14.0));
    let px_y = (f32::from(window_pos.y) - top_chrome)
        .clamp(68.0, (vp_h - top_chrome - est_menu_h).max(68.0));
    let sp = motion::curve(MotionToken::FastSpatial);
    let slide_y = ((1.0 - ctx_t) * 14.0).clamp(-6.0, 18.0);

    let forward_sym = Symbol::named("forward").unwrap_or(Symbol::REPLY);
    let edit_sym = Symbol::named("edit").unwrap_or(Symbol::MORE_VERT);
    let done_all_sym = Symbol::named("done_all").unwrap_or(Symbol::CHECK);

    div()
        .id("ctx-menu-backdrop")
        .occlude()
        .absolute()
        .inset_0()
        // Transparent: it only catches the click that closes the menu. The dimming is drawn
        // inside the chat card (`render_timeline_pane`).
        .on_scroll(|_, _, cx| cx.stop_propagation())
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
                            let rid = ("ctx-rx", ei);
                            let (rx_im, rx_state) =
                                frame_pace::sample_interactive(rid, window, cx);
                            let rx_bg = blend(
                                color(ColorRole::PRIMARY_CONTAINER).opacity(rx_im.hover),
                                color(ColorRole::SECONDARY_CONTAINER),
                                rx_im.press,
                            );
                            frame_pace::bind_interactive(
                                div()
                                    .id(rid)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(36.0))
                                    .rounded(px(rx_im.morph_radius(18.0, 11.0)))
                                    .bg(rx_bg)
                                    .cursor_pointer()
                                    .text_size(px(18.5))
                                    .child(emoji),
                                rx_state,
                            )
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
                // Main M3 Expressive action menu (bare 20dp leading icons, zero icon boxes, 8dp gap before destructive)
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
                                Some("Swipe".into()),
                                false,
                                window,
                                cx,
                            )
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.start_reply_to(msg_id, window, cx);
                            })),
                        )
                        .when(can_forward, |menu| {
                            menu.child(
                                ctx_item(
                                    "ctx-forward",
                                    forward_sym,
                                    "Forward",
                                    None,
                                    false,
                                    window,
                                    cx,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_forward_dialog(msg_id, cx);
                                })),
                            )
                        })
                        .when(can_edit, |menu| {
                            menu.child(
                                ctx_item("ctx-edit", edit_sym, "Edit", None, false, window, cx)
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.start_edit_message(msg_id, window, cx);
                                    })),
                            )
                        })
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
                                window,
                                cx,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle_pin_message(msg_id, cx);
                            })),
                        )
                        .child(
                            ctx_item(
                                "ctx-copy",
                                Symbol::CONTENT_COPY,
                                "Copy text",
                                None,
                                false,
                                window,
                                cx,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.copy_message_text(msg_id, cx);
                            })),
                        )
                        .when(is_outgoing, |menu| {
                            menu.child(
                                ctx_item(
                                    "ctx-read-by",
                                    done_all_sym,
                                    "Read by",
                                    read_hint,
                                    false,
                                    window,
                                    cx,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.open_read_receipts_dialog(msg_id, cx);
                                })),
                            )
                        })
                        .child(
                            div().pt(px(6.0)).child(
                                ctx_item(
                                    "ctx-del",
                                    Symbol::DELETE,
                                    "Delete message",
                                    None,
                                    true,
                                    window,
                                    cx,
                                )
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.delete_message(msg_id, cx);
                                })),
                            ),
                        ),
                ),
        )
        .into_any_element()
}

fn ctx_item(
    id: impl Into<ElementId> + Clone,
    symbol: Symbol,
    label: &'static str,
    hint: Option<SharedString>,
    danger: bool,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> Stateful<Div> {
    let surface = color(ColorRole::SURFACE_CONTAINER_HIGHEST);
    let fg = if danger {
        color(ColorRole::ERROR)
    } else {
        color(ColorRole::ON_SURFACE)
    };
    let icon_fg = if danger {
        color(ColorRole::ERROR)
    } else {
        color(ColorRole::ON_SURFACE_VARIANT)
    };
    let hover_bg = if danger {
        color(ColorRole::ERROR_CONTAINER)
    } else {
        blend(surface, color(ColorRole::ON_SURFACE), 0.08)
    };
    let eid: ElementId = id.into();
    let (im, im_state) = frame_pace::sample_interactive(eid.clone(), window, cx);
    let bg_now = blend(surface.opacity(0.0), hover_bg, im.blend_factor());

    frame_pace::bind_interactive(
        div()
            .id(eid)
            .flex()
            .items_center()
            .justify_between()
            .h(px(40.0))
            .px(px(12.0))
            .rounded(px(im.morph_radius(12.0, 8.0)))
            .bg(bg_now)
            .cursor_pointer()
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .child(
                        gpui_kit_material::icons::Icon::from(symbol)
                            .size(px(20.0))
                            .color(icon_fg),
                    )
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(fg)
                            .child(label),
                    ),
            )
            .when_some(hint, |d, h| {
                d.child(
                    div()
                        .text_size(px(11.0))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                        .child(h),
                )
            }),
        im_state,
    )
}

fn render_reply_pill(
    ridx: usize,
    rwho: String,
    rtxt: String,
    view: Entity<HushpeerApp>,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let base = color(ColorRole::SURFACE_CONTAINER_HIGH);
    let hover_bg = color(ColorRole::SURFACE_CONTAINER_HIGHEST);
    let pid = ("f-reply", ridx);
    let (im, im_state) = frame_pace::sample_interactive(pid, window, cx);
    let bg_now = blend(base, hover_bg, im.blend_factor());
    frame_pace::bind_interactive(
        div()
            .id(pid)
            .max_w(px(320.0))
            .flex()
            .items_stretch()
            .gap(px(8.0))
            .px(px(10.0))
            .py(px(6.0))
            .rounded(px(im.morph_radius(14.0, 9.0)))
            .bg(bg_now)
            .cursor_pointer()
            .child(
                div()
                    .flex_shrink_0()
                    .w(px(3.5))
                    .rounded_full()
                    .bg(color(ColorRole::PRIMARY)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .gap(px(1.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                gpui_kit_material::icons::Icon::from(Symbol::REPLY)
                                    .size(px(12.0))
                                    .color(color(ColorRole::PRIMARY)),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(color(ColorRole::PRIMARY))
                                    .child(crate::render_name(&rwho)),
                            ),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(11.5))
                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                            .child(crate::render_preview(rtxt)),
                    ),
            ),
        im_state,
    )
    .on_click(move |_, _, cx| {
        view.update(cx, |this, cx| {
            this.jump_to_message_index(ridx, cx);
        });
    })
}

fn render_reactions_row(
    msg_id: MsgId,
    is_out: bool,
    reactions: &[(u8, u16, bool)],
    view: Entity<HushpeerApp>,
    window: &mut Window,
    cx: &mut App,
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
            let rid = ("rx", (msg_id.0 as usize) * 8 + emoji_idx as usize);
            let (im, im_state) = frame_pace::sample_interactive(rid, window, cx);
            let (_, sel_e) = frame_pace::sample_selected(rid, reacted_by_me, window, cx);
            let base_bg = blend(
                color(ColorRole::SURFACE_CONTAINER_HIGH),
                color(ColorRole::SECONDARY_CONTAINER),
                sel_e,
            );
            let pill_bg = blend(base_bg, color(ColorRole::PRIMARY_CONTAINER), im.blend_factor());
            let pill_bd = blend(
                color(ColorRole::OUTLINE_VARIANT).opacity(0.6),
                color(ColorRole::PRIMARY),
                sel_e,
            );
            let pill_fg = blend(
                color(ColorRole::ON_SURFACE_VARIANT),
                color(ColorRole::ON_SECONDARY_CONTAINER),
                sel_e,
            );
            frame_pace::bind_interactive(
                div()
                    .id(rid)
                    .px(px(9.0))
                    .py(px(2.5))
                    .rounded(px(im.morph_radius(14.0, 7.5)))
                    .bg(pill_bg)
                    .border_1()
                    .border_color(pill_bd)
                    .text_size(px(11.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(pill_fg)
                    .cursor_pointer()
                    .child(format!("{emoji} {count}")),
                im_state,
            )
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
                |el, p| {
                    el.opacity((0.4 + 0.6 * p).clamp(0.0, 1.0))
                        .mt(px(((1.0 - p) * 4.0).clamp(-1.5, 5.0)))
                },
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

fn render_empty_timeline_pane(
    app: &HushpeerApp,
    compact: bool,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let (btn_im, btn_state) = frame_pace::sample_interactive("empty-new-chat-btn", window, cx);
    let btn_bg = blend(
        color(ColorRole::PRIMARY),
        color(ColorRole::ON_PRIMARY),
        btn_im.state_layer_alpha(),
    );
    div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .min_h_0()
        .items_center()
        .justify_center()
        .gap(px(14.0))
        .bg(color(ColorRole::SURFACE))
        .when(!compact, |d| d.rounded(px(26.0)))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .size(px(64.0))
                .rounded(px(22.0))
                .bg(color(ColorRole::PRIMARY_CONTAINER))
                .child(
                    gpui_kit_material::icons::Icon::from(Symbol::FORUM)
                        .size(px(30.0))
                        .color(color(ColorRole::ON_PRIMARY_CONTAINER)),
                ),
        )
        .child(
            div()
                .font_family(crate::brand_font_family())
                .text_size(px(20.0))
                .font_weight(FontWeight::EXTRA_BOLD)
                .text_color(color(ColorRole::ON_SURFACE))
                .child(if app.store.convs.is_empty() {
                    "No conversations yet"
                } else {
                    "Select a conversation"
                }),
        )
        .child(
            div()
                .text_size(px(13.0))
                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                .child("Start a new direct message or group chat to begin."),
        )
        .child(
            frame_pace::bind_interactive(
                div()
                    .id("empty-new-chat-btn")
                    .px(px(18.0))
                    .py(px(10.0))
                    .rounded(px(btn_im.morph_radius(20.0, 12.0)))
                    .bg(btn_bg)
                    .cursor_pointer()
                    .text_size(px(13.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(color(ColorRole::ON_PRIMARY))
                    .child("Start new chat"),
                btn_state,
            )
            .on_click(cx.listener(|this, _, window, cx| {
                this.open_new_chat_dialog(window, cx);
            })),
        )
        .into_any_element()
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

#[cfg(test)]
mod tests {
    use super::clean_media_title;

    #[test]
    fn a_file_name_makes_a_title() {
        for (file, title) in [
            ("beach-day_2.jpg", "beach day 2"),
            ("غروب_الشمس.jpeg", "غروب الشمس"),
            // A date stays one thing, and so do the hyphens of a name with spaces.
            ("رحلة-2024-05-12.mp4", "رحلة 2024-05-12"),
            ("رحلة 2024-05-12 (Jean-Luc).mp4", "رحلة 2024-05-12 (Jean-Luc)"),
            // What follows the last dot is not always an extension.
            ("Trip to St. Moritz", "Trip to St. Moritz"),
            ("الإصدار 2.0", "الإصدار 2.0"),
            ("__.jpg", "__.jpg"),
            ("", ""),
        ] {
            assert_eq!(clean_media_title(file), title);
        }
    }
}
