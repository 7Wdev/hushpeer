//! M3 Expressive Right Conversation Info Drawer:
//! - Group / Contact Profile Card + Live Status Badges (Muted / Blocked / Left)
//! - Pin & Mute Conversation Controls with 4h / 1 day / 6 months / Forever options
//! - Telegram / WhatsApp-style Shared Media Hub (Media Grid / Voice / Links)
//! - Group Members List + Add Member Field
//! - Pinned Messages Jump List
//! - Chat Actions & Danger Zone (Clear chat, Leave group, Block/Unblock, Delete chat)

use crate::app::HushpeerApp;
use crate::avatar::render_tonal_avatar;
use crate::sidebar::format_short_time;
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::motion::{self, MotionToken};
use gpui_kit_material::prelude::*;
use gpui_kit_material::theme::{blend, color};
use hushpeer_core::{AttachmentData, ConvKind, MsgId, MuteDuration, summarize_message_preview};
use std::path::PathBuf;

enum SharedVisualItem {
    Photo {
        msg_idx: usize,
        path: String,
        name: String,
    },
    Video {
        msg_idx: usize,
        name: String,
        duration_sec: u16,
    },
}

struct SharedVoiceItem {
    msg_idx: usize,
    msg_id: MsgId,
    sender: String,
    time: String,
    duration_sec: u16,
    bars: [u8; 16],
}

struct SharedLinkItem {
    msg_idx: usize,
    host: String,
    url: String,
    sender: String,
    time: String,
}

fn extract_links_from_text(text: &str) -> Vec<(String, String)> {
    const TLDS: [&str; 10] = [
        ".io", ".app", ".com", ".org", ".dev", ".net", ".ai", ".co", ".gg", ".me",
    ];
    let mut out = Vec::new();
    for raw_tok in text.split_whitespace() {
        let tok = raw_tok.trim_matches(|c: char| {
            matches!(
                c,
                '(' | ')' | '[' | ']' | '{' | '}' | '"' | '\'' | ',' | ';' | '!' | '?' | '<' | '>'
            )
        });
        let tok = tok.trim_end_matches('.');
        if tok.is_empty() {
            continue;
        }
        if let Some(rest) = tok
            .strip_prefix("https://")
            .or_else(|| tok.strip_prefix("http://"))
        {
            let host = rest.split('/').next().unwrap_or(rest).trim();
            if host.contains('.') && host.len() >= 4 {
                out.push((host.to_string(), tok.to_string()));
            }
            continue;
        }
        let lower = tok.to_ascii_lowercase();
        let host_part = lower.split('/').next().unwrap_or(&lower);
        if TLDS.iter().any(|tld| host_part.ends_with(tld))
            && !host_part.starts_with('.')
            && host_part.len() >= 4
            && host_part
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        {
            let orig_host = tok.split('/').next().unwrap_or(tok);
            out.push((orig_host.to_string(), format!("https://{tok}")));
        }
    }
    out
}

pub fn render_info_drawer(
    app: &mut HushpeerApp,
    full_width: bool,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    app.step_info_drawer_smooth_scroll(window, cx);
    let Some(conv) = app.store.conv(app.active_conv) else {
        return div().into_any_element();
    };
    let is_group = conv.is_group();
    let title_str = conv.title.clone();
    let title: SharedString = title_str.clone().into();
    let initials = hushpeer_core::model::make_initials(&conv.title);
    let conv_id = conv.id;
    let is_muted = conv.is_effectively_muted();
    let active_mute_dur = if is_muted {
        Some(conv.mute_duration.unwrap_or(MuteDuration::Forever))
    } else {
        None
    };
    let mute_status = conv.mute_status_label();
    let is_pinned_conv = conv.is_pinned_conv;
    let is_blocked = conv.is_blocked;
    let is_left = conv.is_left;
    let call_active_here = app
        .active_call
        .as_ref()
        .is_some_and(|c| c.conv_id == conv_id);

    let (subtitle, peer_slot, members_info) = match &conv.kind {
        ConvKind::Direct { peer, .. } => {
            let u = app.store.user(*peer);
            let sub = u
                .map(|u| format!("{} · {}", u.handle, u.status_text))
                .unwrap_or_else(|| "Direct Message".to_string());
            (sub, u.map_or(0, |u| u.tone_slot), Vec::new())
        }
        ConvKind::Group {
            description,
            members,
            ..
        } => {
            let list = members
                .iter()
                .filter_map(|(uid, role)| {
                    app.store.user(*uid).map(|u| {
                        (
                            u.id,
                            u.name.clone(),
                            u.initials.clone(),
                            u.tone_slot,
                            u.online,
                            *role,
                        )
                    })
                })
                .collect();
            (description.clone(), 1, list)
        }
    };

    // Collect Telegram/WhatsApp-style shared Media, Voice, and Links (newest first)
    let mut visual_items: Vec<SharedVisualItem> = Vec::new();
    let mut voice_items: Vec<SharedVoiceItem> = Vec::new();
    let mut link_items: Vec<SharedLinkItem> = Vec::new();
    for (idx, m) in conv.messages.iter().enumerate().rev() {
        let raw = app.store.arena.get(m.text_span());
        let sender = app
            .store
            .user(m.sender_id())
            .map_or("Someone", |u| u.name.as_str())
            .to_string();
        let time = format_short_time(m.timestamp_sec);
        if let Some((att, caption)) = AttachmentData::decode(m.kind(), raw) {
            match att {
                AttachmentData::Photo { path, name, .. } => {
                    if visual_items.len() < 24 {
                        visual_items.push(SharedVisualItem::Photo {
                            msg_idx: idx,
                            path,
                            name,
                        });
                    }
                }
                AttachmentData::Video {
                    name, duration_sec, ..
                } => {
                    if visual_items.len() < 24 {
                        visual_items.push(SharedVisualItem::Video {
                            msg_idx: idx,
                            name,
                            duration_sec,
                        });
                    }
                }
                AttachmentData::Voice { duration_sec, bars } => {
                    if voice_items.len() < 12 {
                        voice_items.push(SharedVoiceItem {
                            msg_idx: idx,
                            msg_id: m.msg_id(),
                            sender: sender.clone(),
                            time: time.clone(),
                            duration_sec,
                            bars,
                        });
                    }
                }
            }
            if !caption.is_empty() && link_items.len() < 16 {
                for (host, url) in extract_links_from_text(&caption) {
                    if link_items.len() < 16 {
                        link_items.push(SharedLinkItem {
                            msg_idx: idx,
                            host,
                            url,
                            sender: sender.clone(),
                            time: time.clone(),
                        });
                    }
                }
            }
        } else if link_items.len() < 16 {
            for (host, url) in extract_links_from_text(raw) {
                if link_items.len() < 16 {
                    link_items.push(SharedLinkItem {
                        msg_idx: idx,
                        host,
                        url,
                        sender: sender.clone(),
                        time: time.clone(),
                    });
                }
            }
        }
    }

    let total_shared = visual_items.len() + voice_items.len() + link_items.len();
    let media_tab = app.info_media_tab.min(2);
    let smooth_media_tab = motion::token_value(
        "info-media-tab-pos",
        media_tab as f32,
        MotionToken::FastSpatial,
        window,
        cx,
    );
    let mute_opts_t = motion::token_value(
        ("info-mute-opts-t", conv_id.0),
        if is_muted { 1.0 } else { 0.0 },
        MotionToken::FastSpatial,
        window,
        cx,
    );
    let mute_opts_a = motion::token_value(
        ("info-mute-opts-a", conv_id.0),
        if is_muted { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);
    let active_voice_id = app
        .voice_playback
        .as_ref()
        .filter(|pb| pb.playing)
        .map(|pb| pb.msg_id);

    let pinned_snippets: Vec<_> = conv
        .pinned_msg_ids
        .iter()
        .filter_map(|pid| {
            conv.find_msg_index(MsgId(*pid)).map(|idx| {
                let m = &conv.messages[idx];
                let raw = app.store.arena.get(m.text_span());
                (idx, summarize_message_preview(m.kind(), raw))
            })
        })
        .collect();

    let block_sym = Symbol::named("block").unwrap_or(Symbol::CLOSE);
    let logout_sym = Symbol::named("logout").unwrap_or(Symbol::CLOSE);
    let clear_sym = Symbol::named("cleaning_services").unwrap_or(Symbol::DELETE);
    let link_sym = Symbol::named("link").unwrap_or(Symbol::SEARCH);
    let gallery_sym = Symbol::named("photo_library").unwrap_or(Symbol::IMAGE);
    let schedule_sym = Symbol::named("schedule").unwrap_or(Symbol::NOTIFICATIONS_OFF);

    div()
        .id("info-drawer-root")
        .occlude()
        .relative()
        .flex()
        .flex_col()
        .on_scroll(|_, _, cx| cx.stop_propagation())
        .when(full_width, |d| d.w_full())
        .when(!full_width, |d| d.w(px(344.0)).rounded(px(26.0)))
        .h_full()
        .min_h_0()
        .bg(blend(
            color(ColorRole::SURFACE_CONTAINER_LOW),
            color(ColorRole::SURFACE_CONTAINER),
            0.4,
        ))
        // Header bar
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(18.0))
                .py(px(14.0))
                .border_b_1()
                .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.28))
                .child(
                    div()
                        .text_size(px(16.0))
                        .font_weight(FontWeight::BOLD)
                        .text_color(color(ColorRole::ON_SURFACE))
                        .child("Conversation Info"),
                )
                .child(
                    IconButton::new("close-drawer", Symbol::CLOSE, "Close details").on_click(
                        cx.listener(|this, _, _, cx| {
                            this.show_info_drawer = false;
                            cx.notify();
                        }),
                    ),
                ),
        )
        // Scrollable details body (display-Hz smooth scroll, no scrollbar)
        .child({
            let info_wheel_allowed = !app.settings_dialog_open
                && !app.new_chat_dialog_open
                && app.chat_context_menu.is_none()
                && app.camera_capture.is_none()
                && app.active_call.as_ref().is_none_or(|c| c.minimized);
            let view_info_wheel = cx.entity();
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .child(
                    div()
                        .id("info-drawer-scroll")
                        .flex()
                        .flex_col()
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&app.info_drawer_scroll)
                        .px(px(16.0))
                        .pt(px(16.0))
                        .pb(px(24.0))
                        .gap(px(14.0))
                        // 1. Profile Hero Card
                        .child(
                            MaterialCard::new("profile-card", CardVariant::Filled).child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .items_center()
                                    .w_full()
                                    .p(px(18.0))
                                    .gap(px(8.0))
                                    .child(if is_group {
                                        div()
                                            .relative()
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .size(px(64.0))
                                            .child(
                                                MaterialShape::new(
                                                    "drawer-grp-shape",
                                                    ShapeKind::Cookie9Sided,
                                                )
                                                .size(64.0)
                                                .color(ColorRole::PRIMARY_CONTAINER),
                                            )
                                            .child(
                                                div()
                                                    .absolute()
                                                    .inset_0()
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .child(
                                                        gpui_kit_material::icons::Icon::from(
                                                            Symbol::GROUPS,
                                                        )
                                                        .size(px(28.0))
                                                        .color(color(
                                                            ColorRole::ON_PRIMARY_CONTAINER,
                                                        )),
                                                    ),
                                            )
                                            .into_any_element()
                                    } else {
                                        render_tonal_avatar(
                                            ("info-av-d", conv_id.0),
                                            initials,
                                            peer_slot,
                                            60.0,
                                            None,
                                        )
                                        .into_any_element()
                                    })
                                    .child(
                                        div()
                                            .font_family(crate::brand_font_family())
                                            .text_size(px(19.5))
                                            .font_weight(FontWeight::EXTRA_BOLD)
                                            .text_color(color(ColorRole::ON_SURFACE))
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                            .child(subtitle),
                                    )
                                    .when(is_blocked || is_left || is_muted, |d| {
                                        d.child(
                                            div()
                                                .flex()
                                                .flex_wrap()
                                                .items_center()
                                                .justify_center()
                                                .gap(px(6.0))
                                                .pt(px(2.0))
                                                .when(is_muted, |row| {
                                                    row.child(status_chip(
                                                        Symbol::NOTIFICATIONS_OFF,
                                                        mute_status.clone(),
                                                        ColorRole::TERTIARY_CONTAINER,
                                                        ColorRole::ON_TERTIARY_CONTAINER,
                                                    ))
                                                })
                                                .when(is_blocked, |row| {
                                                    row.child(status_chip(
                                                        block_sym,
                                                        "Blocked".to_string(),
                                                        ColorRole::ERROR_CONTAINER,
                                                        ColorRole::ON_ERROR_CONTAINER,
                                                    ))
                                                })
                                                .when(is_left, |row| {
                                                    row.child(status_chip(
                                                        logout_sym,
                                                        "Left group".to_string(),
                                                        ColorRole::SURFACE_CONTAINER_HIGHEST,
                                                        ColorRole::ON_SURFACE_VARIANT,
                                                    ))
                                                }),
                                        )
                                    })
                                    .child({
                                        let mut group = ButtonGroup::new(
                                            "info-quick-actions",
                                            "Quick conversation actions",
                                        )
                                        .button_size(ButtonSize::Small)
                                        .gap_px(8.0)
                                        .expanded_ratio(0.24);
                                        if !is_blocked && !is_left {
                                            group = group
                                                .item(
                                                    IconButton::new(
                                                        "info-voice-call-btn",
                                                        Symbol::CALL,
                                                        if is_group {
                                                            "Start group voice call"
                                                        } else {
                                                            "Start voice call"
                                                        },
                                                    )
                                                    .variant(
                                                        if call_active_here
                                                            && app
                                                                .active_call
                                                                .as_ref()
                                                                .is_some_and(|c| !c.is_video)
                                                        {
                                                            IconButtonVariant::Filled
                                                        } else {
                                                            IconButtonVariant::Tonal
                                                        },
                                                    )
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.start_voice_call(conv_id, cx);
                                                        },
                                                    )),
                                                )
                                                .item(
                                                    IconButton::new(
                                                        "info-video-call-btn",
                                                        Symbol::VIDEOCAM,
                                                        if is_group {
                                                            "Start group video call"
                                                        } else {
                                                            "Start video call"
                                                        },
                                                    )
                                                    .variant(
                                                        if call_active_here
                                                            && app
                                                                .active_call
                                                                .as_ref()
                                                                .is_some_and(|c| c.is_video)
                                                        {
                                                            IconButtonVariant::Filled
                                                        } else {
                                                            IconButtonVariant::Tonal
                                                        },
                                                    )
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.start_video_call(conv_id, cx);
                                                        },
                                                    )),
                                                );
                                        }
                                        group = group.item({
                                            let search_open = app.in_chat_search_open;
                                            let view_s = cx.entity();
                                            IconButton::new(
                                                "info-search-btn",
                                                Symbol::SEARCH,
                                                if search_open {
                                                    "Close search"
                                                } else {
                                                    "Search in conversation"
                                                },
                                            )
                                            .variant(if search_open {
                                                IconButtonVariant::Filled
                                            } else {
                                                IconButtonVariant::Tonal
                                            })
                                            .toggle(true)
                                            .selected(search_open)
                                            .on_change(move |on, _, window, cx| {
                                                view_s.update(cx, |this, cx| {
                                                    if on {
                                                        this.in_chat_search_open = true;
                                                        if this.last_viewport_w < 1100.0 {
                                                            this.show_info_drawer = false;
                                                        }
                                                        this.in_chat_search_state.update(
                                                            cx,
                                                            |s, cx| {
                                                                s.focus(window, cx);
                                                            },
                                                        );
                                                        cx.notify();
                                                    } else {
                                                        this.close_in_chat_search(window, cx);
                                                    }
                                                });
                                            })
                                        });
                                        div().pt(px(8.0)).child(group)
                                    }),
                            ),
                        )
                        // 2. Pin & Mute Notifications Card (with 4h / 1 day / 6 months / Forever)
                        .child(
                            MaterialCard::new("conv-switches", CardVariant::Outlined).child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .w_full()
                                    .p(px(16.0))
                                    .gap(px(12.0))
                                    .child(
                                        MaterialSwitch::new("pin-conv-sw", "Pin conversation")
                                            .show_label(true)
                                            .checked(is_pinned_conv)
                                            .icons(SwitchIcons::Selected)
                                            .on_change(cx.listener(move |this, on: &bool, _, cx| {
                                                if let Some(c) = this.store.conv_mut(conv_id) {
                                                    c.is_pinned_conv = *on;
                                                }
                                                this.persist_now();
                                                cx.notify();
                                            })),
                                    )
                                    .child(
                                        div()
                                            .w_full()
                                            .h(px(1.0))
                                            .bg(color(ColorRole::OUTLINE_VARIANT).opacity(0.25)),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .w_full()
                                            .child(
                                                MaterialSwitch::new(
                                                    "mute-conv-sw",
                                                    "Mute notifications",
                                                )
                                                .show_label(true)
                                                .checked(is_muted)
                                                .icons(SwitchIcons::Selected)
                                                .on_change(cx.listener(
                                                    move |this, on: &bool, _, cx| {
                                                        let dur = if *on {
                                                            Some(MuteDuration::Forever)
                                                        } else {
                                                            None
                                                        };
                                                        this.set_conv_mute(conv_id, dur, cx);
                                                    },
                                                )),
                                            )
                                            // Only reveal mute duration options when Mute notifications is enabled
                                            .when(mute_opts_t > 0.015, |col| {
                                                // Exact inner height: pt(10) + status(18) + gap(8) + 2*pill(32) + grid_gap(6) + pb(4) = 110px
                                                let settled_open =
                                                    is_muted && (mute_opts_t - 1.0).abs() < 0.005;
                                                let h = (110.0 * mute_opts_t).clamp(0.0, 120.0);
                                                col.child(
                                                    div()
                                                        .w_full()
                                                        .when(!settled_open, |d| {
                                                            d.h(px(h)).overflow_hidden()
                                                        })
                                                        .opacity(mute_opts_a)
                                                        .child(
                                                            div()
                                                                .flex()
                                                                .flex_col()
                                                                .w_full()
                                                                .pt(px(10.0))
                                                                .pb(px(4.0))
                                                                .gap(px(8.0))
                                                                .child(
                                                                    div()
                                                                        .flex()
                                                                        .items_center()
                                                                        .h(px(18.0))
                                                                        .gap(px(5.0))
                                                                        .child(
                                                                            gpui_kit_material::icons::Icon::from(
                                                                                schedule_sym,
                                                                            )
                                                                            .size(px(13.0))
                                                                            .color(color(
                                                                                ColorRole::ON_SURFACE_VARIANT,
                                                                            )),
                                                                        )
                                                                        .child(
                                                                            div()
                                                                                .text_size(px(11.0))
                                                                                .font_weight(
                                                                                    FontWeight::MEDIUM,
                                                                                )
                                                                                .text_color(color(
                                                                                    ColorRole::ON_SURFACE_VARIANT,
                                                                                ))
                                                                                .child(mute_status),
                                                                        ),
                                                                )
                                                                // 2x2 Mute duration pills (4h / 1 day / 6 months / Forever)
                                                                .child(
                                                                    div()
                                                                        .grid()
                                                                        .grid_cols(2)
                                                                        .w_full()
                                                                        .gap(px(6.0))
                                                                        .children(
                                                                            MuteDuration::ALL
                                                                                .into_iter()
                                                                                .map(|dur| {
                                                                                    let selected = active_mute_dur == Some(dur);
                                                                                    let pill_label = match dur {
                                                                                        MuteDuration::Hours4 => "4h",
                                                                                        MuteDuration::Day1 => "1 day",
                                                                                        MuteDuration::Months6 => "6 months",
                                                                                        MuteDuration::Forever => "Forever",
                                                                                    };
                                                                                    div()
                                                                                        .id((
                                                                                            "info-mute-dur",
                                                                                            dur.to_bits() as u32,
                                                                                        ))
                                                                                        .flex()
                                                                                        .items_center()
                                                                                        .justify_center()
                                                                                        .h(px(32.0))
                                                                                        .gap(px(5.0))
                                                                                        .px(px(10.0))
                                                                                        .rounded_full()
                                                                                        .cursor_pointer()
                                                                                        .bg(if selected {
                                                                                            color(ColorRole::PRIMARY)
                                                                                        } else {
                                                                                            color(ColorRole::SURFACE_CONTAINER_HIGH)
                                                                                        })
                                                                                        .border_1()
                                                                                        .border_color(if selected {
                                                                                            color(ColorRole::PRIMARY)
                                                                                        } else {
                                                                                            color(ColorRole::OUTLINE_VARIANT).opacity(0.4)
                                                                                        })
                                                                                        .hover(move |s| {
                                                                                            if !selected {
                                                                                                s.bg(color(ColorRole::SECONDARY_CONTAINER))
                                                                                            } else {
                                                                                                s
                                                                                            }
                                                                                        })
                                                                                        .when(selected, |d| {
                                                                                            d.child(
                                                                                                gpui_kit_material::icons::Icon::from(
                                                                                                    Symbol::NOTIFICATIONS_OFF,
                                                                                                )
                                                                                                .size(px(12.5))
                                                                                                .color(color(ColorRole::ON_PRIMARY)),
                                                                                            )
                                                                                        })
                                                                                        .child(
                                                                                            div()
                                                                                                .text_size(px(11.5))
                                                                                                .font_weight(if selected {
                                                                                                    FontWeight::BOLD
                                                                                                } else {
                                                                                                    FontWeight::SEMIBOLD
                                                                                                })
                                                                                                .text_color(if selected {
                                                                                                    color(ColorRole::ON_PRIMARY)
                                                                                                } else {
                                                                                                    color(ColorRole::ON_SURFACE)
                                                                                                })
                                                                                                .child(pill_label),
                                                                                        )
                                                                                        .on_click(cx.listener(
                                                                                            move |this, _, _, cx| {
                                                                                                this.set_conv_mute(
                                                                                                    conv_id,
                                                                                                    Some(dur),
                                                                                                    cx,
                                                                                                );
                                                                                            },
                                                                                        ))
                                                                                }),
                                                                        ),
                                                                ),
                                                        ),
                                                )
                                            }),
                                    ),
                            ),
                        )
                        // 3. Telegram / WhatsApp-style Shared Media Hub (Media / Voice / Links)
                        .child(
                            MaterialCard::new("shared-media-card", CardVariant::Outlined).child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .w_full()
                                    .p(px(14.0))
                                    .gap(px(11.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .gap(px(9.0))
                                                    .child(
                                                        gpui_kit_material::icons::Icon::from(
                                                            gallery_sym,
                                                        )
                                                        .size(px(20.0))
                                                        .color(color(ColorRole::PRIMARY)),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(13.5))
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(color(ColorRole::ON_SURFACE))
                                                            .child("Shared Media"),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .px(px(8.5))
                                                    .py(px(2.0))
                                                    .rounded_full()
                                                    .bg(color(ColorRole::SECONDARY_CONTAINER))
                                                    .text_size(px(10.5))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(color(
                                                        ColorRole::ON_SECONDARY_CONTAINER,
                                                    ))
                                                    .child(format!("{total_shared}")),
                                            ),
                                    )
                                    // Gliding M3E 3-tab bar: Media | Voice | Links
                                    .child({
                                        let tabs: [(usize, String); 3] = [
                                            (0, format!("Media ({})", visual_items.len())),
                                            (1, format!("Voice ({})", voice_items.len())),
                                            (2, format!("Links ({})", link_items.len())),
                                        ];
                                        div()
                                            .w_full()
                                            .p(px(3.0))
                                            .rounded_full()
                                            .bg(color(ColorRole::SURFACE_CONTAINER))
                                            .border_1()
                                            .border_color(
                                                color(ColorRole::OUTLINE_VARIANT).opacity(0.32),
                                            )
                                            .child(
                                                div()
                                                    .relative()
                                                    .flex()
                                                    .items_center()
                                                    .w_full()
                                                    .h(px(27.0))
                                                    .child(
                                                        div()
                                                            .absolute()
                                                            .top_0()
                                                            .bottom_0()
                                                            .w(relative(1.0 / 3.0))
                                                            .left(relative(
                                                                (smooth_media_tab / 3.0)
                                                                    .clamp(0.0, 2.0 / 3.0),
                                                            ))
                                                            .rounded_full()
                                                            .bg(color(
                                                                ColorRole::SECONDARY_CONTAINER,
                                                            )),
                                                    )
                                                    .children(tabs.into_iter().map(
                                                        |(t_idx, label)| {
                                                            let sel = media_tab == t_idx;
                                                            div()
                                                                .id(("info-med-tab", t_idx))
                                                                .relative()
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .flex_1()
                                                                .h_full()
                                                                .rounded_full()
                                                                .cursor_pointer()
                                                                .text_size(px(11.0))
                                                                .font_weight(if sel {
                                                                    FontWeight::BOLD
                                                                } else {
                                                                    FontWeight::MEDIUM
                                                                })
                                                                .text_color(if sel {
                                                                    color(
                                                                        ColorRole::ON_SECONDARY_CONTAINER,
                                                                    )
                                                                } else {
                                                                    color(
                                                                        ColorRole::ON_SURFACE_VARIANT,
                                                                    )
                                                                })
                                                                .child(label)
                                                                .on_click(cx.listener(
                                                                    move |this, _, _, cx| {
                                                                        this.info_media_tab = t_idx;
                                                                        cx.notify();
                                                                    },
                                                                ))
                                                        },
                                                    )),
                                            )
                                    })
                                    // Tab Content
                                    .child(match media_tab {
                                        0 => render_media_grid_tab(visual_items, cx),
                                        1 => render_voice_list_tab(
                                            voice_items,
                                            active_voice_id,
                                            cx,
                                        ),
                                        _ => render_links_list_tab(link_items, link_sym, cx),
                                    }),
                            ),
                        )
                        // 4. Group Members Card
                        .when(is_group, |d| {
                            let count = members_info.len();
                            d.child(
                                MaterialCard::new("members-card", CardVariant::Outlined).child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .w_full()
                                        .p(px(16.0))
                                        .gap(px(10.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    div()
                                                        .text_size(px(13.5))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(color(ColorRole::ON_SURFACE))
                                                        .child("Members"),
                                                )
                                                .child(
                                                    div()
                                                        .px(px(9.0))
                                                        .py(px(2.0))
                                                        .rounded_full()
                                                        .bg(color(ColorRole::SECONDARY_CONTAINER))
                                                        .text_size(px(11.0))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(color(
                                                            ColorRole::ON_SECONDARY_CONTAINER,
                                                        ))
                                                        .child(format!("{count}")),
                                                ),
                                        )
                                        .children(members_info.into_iter().map(
                                            |(uid, name, initials, slot, online, role)| {
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .justify_between()
                                                    .gap(px(8.0))
                                                    .py(px(2.0))
                                                    .child(
                                                        div()
                                                            .flex()
                                                            .items_center()
                                                            .gap(px(10.0))
                                                            .flex_1()
                                                            .min_w_0()
                                                            .child(render_tonal_avatar(
                                                                ("mem-av", uid.0),
                                                                initials,
                                                                slot,
                                                                32.0,
                                                                None,
                                                            ))
                                                            .child(
                                                                div()
                                                                    .overflow_hidden()
                                                                    .whitespace_nowrap()
                                                                    .text_ellipsis()
                                                                    .text_size(px(13.0))
                                                                    .font_weight(FontWeight::MEDIUM)
                                                                    .text_color(color(
                                                                        ColorRole::ON_SURFACE,
                                                                    ))
                                                                    .child(name),
                                                            )
                                                            .when(online, |d| {
                                                                d.child(
                                                                    div()
                                                                        .flex_shrink_0()
                                                                        .size(px(7.0))
                                                                        .rounded_full()
                                                                        .bg(color(
                                                                            ColorRole::SUCCESS,
                                                                        )),
                                                                )
                                                            }),
                                                    )
                                                    .child(
                                                        div()
                                                            .flex_shrink_0()
                                                            .px(px(8.0))
                                                            .py(px(2.5))
                                                            .rounded_full()
                                                            .bg(color(
                                                                ColorRole::SURFACE_CONTAINER_HIGH,
                                                            ))
                                                            .text_size(px(10.5))
                                                            .font_weight(FontWeight::MEDIUM)
                                                            .text_color(color(
                                                                ColorRole::ON_SURFACE_VARIANT,
                                                            ))
                                                            .child(role.label()),
                                                    )
                                            },
                                        ))
                                        .when(!is_left, |card| {
                                            card.child(
                                                div()
                                                    .w_full()
                                                    .h(px(1.0))
                                                    .my(px(2.0))
                                                    .bg(color(ColorRole::OUTLINE_VARIANT)
                                                        .opacity(0.3)),
                                            )
                                            .child(
                                                div()
                                                    .flex()
                                                    .items_center()
                                                    .w_full()
                                                    .gap(px(8.0))
                                                    .child(
                                                        div()
                                                            .flex_1()
                                                            .min_w_0()
                                                            .font_family(crate::flag_font_family())
                                                            .child(
                                                                TextField::new(
                                                                    "add-member-field",
                                                                    &app.add_member_state,
                                                                )
                                                                .w_full()
                                                                .outlined()
                                                                .density(TextFieldDensity::Compact)
                                                                .placeholder("Add member name"),
                                                            ),
                                                    )
                                                    .child(
                                                        IconButton::new(
                                                            "add-member-btn",
                                                            Symbol::PERSON_ADD,
                                                            "Add member",
                                                        )
                                                        .variant(IconButtonVariant::Tonal)
                                                        .on_click(cx.listener(
                                                            |this, _, window, cx| {
                                                                this.submit_add_member(window, cx);
                                                            },
                                                        )),
                                                    ),
                                            )
                                        }),
                                ),
                            )
                        })
                        // 5. Pinned Messages Card
                        .when(!pinned_snippets.is_empty(), |d| {
                            d.child(
                                MaterialCard::new("pinned-card", CardVariant::Outlined).child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .w_full()
                                        .p(px(16.0))
                                        .gap(px(8.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .justify_between()
                                                .child(
                                                    div()
                                                        .text_size(px(13.5))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(color(ColorRole::ON_SURFACE))
                                                        .child("Pinned Messages"),
                                                )
                                                .child(
                                                    div()
                                                        .px(px(8.0))
                                                        .py(px(2.0))
                                                        .rounded_full()
                                                        .bg(color(ColorRole::SECONDARY_CONTAINER))
                                                        .text_size(px(11.0))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(color(
                                                            ColorRole::ON_SECONDARY_CONTAINER,
                                                        ))
                                                        .child(format!(
                                                            "{}",
                                                            pinned_snippets.len()
                                                        )),
                                                ),
                                        )
                                        .children(pinned_snippets.into_iter().map(
                                            |(msg_idx, snippet)| {
                                                div()
                                                    .id(("pin-jump", msg_idx))
                                                    .px(px(12.0))
                                                    .py(px(8.0))
                                                    .rounded(px(12.0))
                                                    .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                                                    .border_1()
                                                    .border_color(
                                                        color(ColorRole::OUTLINE_VARIANT)
                                                            .opacity(0.35),
                                                    )
                                                    .hover(|s| {
                                                        s.bg(color(ColorRole::SECONDARY_CONTAINER))
                                                    })
                                                    .text_size(px(12.0))
                                                    .text_color(color(ColorRole::ON_SURFACE))
                                                    .cursor_pointer()
                                                    .child(crate::render_flag_text(snippet))
                                                    .on_click(cx.listener(
                                                        move |this, _, _, cx| {
                                                            this.jump_to_message_index(msg_idx, cx);
                                                        },
                                                    ))
                                            },
                                        )),
                                ),
                            )
                        })
                        // 6. M3 Expressive Segmented Action Groups:
                        //    - Group A: Maintenance (Clear chat) + Caution/Exit (Leave group / Block)
                        //      with 16dp outer corners, 4dp inner corners, 2dp gap, bare 20dp symbols
                        //    - Group B (8dp gap below): Standalone destructive Delete chat (ERROR role)
                        .child({
                            let has_second_action = (is_group && !is_left) || !is_group;
                            div()
                                .flex()
                                .flex_col()
                                .w_full()
                                .gap(px(8.0))
                                // Segmented group 1: Clear chat + Leave group / Block
                                .child(
                                    div()
                                        .flex()
                                        .flex_col()
                                        .w_full()
                                        .gap(px(2.0))
                                        .child(
                                            info_action_row(
                                                "info-clear-chat",
                                                clear_sym,
                                                "Clear chat".to_string(),
                                                "Remove all messages in this chat".to_string(),
                                                InfoActionTone::Neutral,
                                                if has_second_action {
                                                    SegmentPosition::First
                                                } else {
                                                    SegmentPosition::Solo
                                                },
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.clear_chat(conv_id, cx);
                                            })),
                                        )
                                        .when(is_group && !is_left, |col| {
                                            col.child(
                                                info_action_row(
                                                    "info-leave-group",
                                                    logout_sym,
                                                    "Leave group".to_string(),
                                                    "Exit and stop receiving messages".to_string(),
                                                    InfoActionTone::Caution,
                                                    SegmentPosition::Last,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.leave_group_chat(conv_id, cx);
                                                })),
                                            )
                                        })
                                        .when(!is_group, |col| {
                                            let label = if is_blocked {
                                                format!("Unblock {title_str}")
                                            } else {
                                                format!("Block {title_str}")
                                            };
                                            let sub = if is_blocked {
                                                "Allow messages and calls again".to_string()
                                            } else {
                                                "Stop messages and calls from this contact"
                                                    .to_string()
                                            };
                                            let tone = if is_blocked {
                                                InfoActionTone::Primary
                                            } else {
                                                InfoActionTone::Caution
                                            };
                                            col.child(
                                                info_action_row(
                                                    "info-block-dm",
                                                    block_sym,
                                                    label,
                                                    sub,
                                                    tone,
                                                    SegmentPosition::Last,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.toggle_block_contact(conv_id, cx);
                                                })),
                                            )
                                        }),
                                )
                                // Segmented group 2 (separated): Irreversible destructive Delete chat
                                .child(
                                    info_action_row(
                                        "info-delete-chat",
                                        Symbol::DELETE,
                                        "Delete chat".to_string(),
                                        "Permanently remove this conversation".to_string(),
                                        InfoActionTone::Destructive,
                                        SegmentPosition::Solo,
                                    )
                                    .on_click(cx.listener(move |this, _, window, cx| {
                                        this.delete_chat(conv_id, window, cx);
                                    })),
                                )
                        }),
                )
                .child(
                    div().absolute().inset_0().child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                if !info_wheel_allowed {
                                    return;
                                }
                                let vw = view_info_wheel.clone();
                                window.on_mouse_event(
                                    move |event: &ScrollEvent, phase, window, cx| {
                                        if phase == DispatchPhase::Capture
                                            && bounds.contains(&event.position)
                                        {
                                            cx.stop_propagation();
                                            vw.update(cx, |this, cx| {
                                                this.enqueue_info_drawer_scroll(
                                                    event.delta,
                                                    window,
                                                    cx,
                                                );
                                            });
                                        }
                                    },
                                );
                            },
                        )
                        .size_full(),
                    ),
                )
        })
        .into_any_element()
}

fn status_chip(symbol: Symbol, text: String, bg_role: ColorRole, fg_role: ColorRole) -> Div {
    div()
        .flex()
        .items_center()
        .gap(px(5.0))
        .px(px(9.0))
        .py(px(3.5))
        .rounded_full()
        .bg(color(bg_role))
        .child(
            gpui_kit_material::icons::Icon::from(symbol)
                .size(px(12.5))
                .color(color(fg_role)),
        )
        .child(
            div()
                .text_size(px(10.5))
                .font_weight(FontWeight::BOLD)
                .text_color(color(fg_role))
                .child(text),
        )
}

fn render_media_grid_tab(
    items: Vec<SharedVisualItem>,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    if items.is_empty() {
        return media_empty_state(Symbol::IMAGE, "No photos or videos shared yet");
    }
    div()
        .grid()
        .grid_cols(3)
        .w_full()
        .gap(px(6.0))
        .children(items.into_iter().enumerate().map(|(i, item)| match item {
            SharedVisualItem::Photo {
                msg_idx,
                path,
                name,
            } => {
                let has_file = !path.is_empty() && PathBuf::from(&path).exists();
                let (top_c, bot_c) = match i % 3 {
                    0 => (
                        color(ColorRole::PRIMARY_CONTAINER),
                        color(ColorRole::TERTIARY_CONTAINER),
                    ),
                    1 => (
                        color(ColorRole::SECONDARY_CONTAINER),
                        color(ColorRole::PRIMARY_CONTAINER),
                    ),
                    _ => (
                        color(ColorRole::TERTIARY_CONTAINER),
                        color(ColorRole::SECONDARY_CONTAINER),
                    ),
                };
                let short_name = name
                    .rsplit_once('.')
                    .map_or(name.as_str(), |(stem, _)| stem)
                    .replace('_', " ");
                div()
                    .id(("info-media-tile", msg_idx))
                    .relative()
                    .h(px(86.0))
                    .rounded(px(14.0))
                    .overflow_hidden()
                    .cursor_pointer()
                    .border_1()
                    .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.32))
                    .hover(|s| s.border_color(color(ColorRole::PRIMARY)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.jump_to_message_index(msg_idx, cx);
                    }))
                    .child(if has_file {
                        img(PathBuf::from(path))
                            .size_full()
                            .object_fit(ObjectFit::Cover)
                            .into_any_element()
                    } else {
                        div()
                            .relative()
                            .flex()
                            .flex_col()
                            .items_center()
                            .justify_center()
                            .size_full()
                            .bg(linear_gradient(
                                135.,
                                linear_color_stop(top_c, 0.0),
                                linear_color_stop(bot_c, 1.0),
                            ))
                            .pb(px(14.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(34.0))
                                    .rounded(px(11.0))
                                    .bg(color(ColorRole::SURFACE).opacity(0.55))
                                    .child(
                                        gpui_kit_material::icons::Icon::from(Symbol::IMAGE)
                                            .size(px(18.0))
                                            .color(color(ColorRole::PRIMARY)),
                                    ),
                            )
                            .into_any_element()
                    })
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .px(px(6.0))
                            .py(px(3.5))
                            .bg(gpui::black().opacity(0.46))
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0xffffff))
                                    .child(short_name),
                            ),
                    )
                    .into_any_element()
            }
            SharedVisualItem::Video {
                msg_idx,
                name,
                duration_sec,
            } => {
                let dur_label = format!("{:01}:{:02}", duration_sec / 60, duration_sec % 60);
                let cinema_top = blend(rgb(0x161224), color(ColorRole::PRIMARY_CONTAINER), 0.24);
                let cinema_bot = blend(rgb(0x0f0c18), color(ColorRole::TERTIARY_CONTAINER), 0.16);
                let short_name = name
                    .rsplit_once('.')
                    .map_or(name.as_str(), |(stem, _)| stem)
                    .replace('_', " ");
                div()
                    .id(("info-video-tile", msg_idx))
                    .relative()
                    .h(px(86.0))
                    .rounded(px(14.0))
                    .overflow_hidden()
                    .cursor_pointer()
                    .bg(linear_gradient(
                        145.,
                        linear_color_stop(cinema_top, 0.0),
                        linear_color_stop(cinema_bot, 1.0),
                    ))
                    .border_1()
                    .border_color(color(ColorRole::PRIMARY).opacity(0.32))
                    .hover(|s| s.border_color(color(ColorRole::PRIMARY)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.jump_to_message_index(msg_idx, cx);
                    }))
                    // Centered frosted play circle
                    .child(
                        div()
                            .absolute()
                            .inset_0()
                            .pb(px(12.0))
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(30.0))
                                    .rounded_full()
                                    .bg(rgb(0xffffff).opacity(0.24))
                                    .border_1()
                                    .border_color(gpui::white().opacity(0.4))
                                    .child(
                                        gpui_kit_material::icons::Icon::from(Symbol::PLAY_ARROW)
                                            .size(px(17.0))
                                            .color(rgb(0xffffff)),
                                    ),
                            ),
                    )
                    // Bottom duration + clip label
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .right_0()
                            .bottom_0()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(4.0))
                            .px(px(5.0))
                            .py(px(3.5))
                            .bg(gpui::black().opacity(0.54))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(9.0))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0xe8e2f8))
                                    .child(short_name),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(9.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(0xffffff))
                                    .child(dur_label),
                            ),
                    )
                    .into_any_element()
            }
        }))
        .into_any_element()
}

fn render_voice_list_tab(
    items: Vec<SharedVoiceItem>,
    active_voice_id: Option<MsgId>,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    if items.is_empty() {
        return media_empty_state(Symbol::MIC, "No voice notes shared yet");
    }
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(6.0))
        .children(items.into_iter().map(|v| {
            let playing = active_voice_id == Some(v.msg_id);
            let dur_label = format!("{:01}:{:02}", v.duration_sec / 60, v.duration_sec % 60);
            let msg_id = v.msg_id;
            let dur_sec = v.duration_sec;
            let msg_idx = v.msg_idx;
            div()
                .id(("info-voice-row", msg_idx))
                .flex()
                .items_center()
                .gap(px(9.0))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(14.0))
                .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                .border_1()
                .border_color(if playing {
                    color(ColorRole::PRIMARY).opacity(0.6)
                } else {
                    color(ColorRole::OUTLINE_VARIANT).opacity(0.32)
                })
                .hover(|s| s.bg(color(ColorRole::SECONDARY_CONTAINER).opacity(0.65)))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.jump_to_message_index(msg_idx, cx);
                }))
                .child(
                    div()
                        .id(("info-voice-play", msg_id.0))
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .size(px(32.0))
                        .rounded_full()
                        .bg(if playing {
                            color(ColorRole::PRIMARY)
                        } else {
                            color(ColorRole::PRIMARY_CONTAINER)
                        })
                        .cursor_pointer()
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_voice_play(msg_id, dur_sec, cx);
                        }))
                        .child(
                            gpui_kit_material::icons::Icon::from(if playing {
                                Symbol::PAUSE
                            } else {
                                Symbol::PLAY_ARROW
                            })
                            .size(px(17.0))
                            .color(if playing {
                                color(ColorRole::ON_PRIMARY)
                            } else {
                                color(ColorRole::ON_PRIMARY_CONTAINER)
                            }),
                        ),
                )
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
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(color(ColorRole::ON_SURFACE))
                                        .child(v.sender),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(color(ColorRole::PRIMARY))
                                        .child(dur_label),
                                ),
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
                                        .items_end()
                                        .gap(px(2.5))
                                        .h(px(12.0))
                                        .children(v.bars.iter().take(12).map(|&b| {
                                            let h = (3.0 + (b as f32 / 16.0) * 9.0).clamp(3.0, 12.0);
                                            div()
                                                .w(px(2.5))
                                                .h(px(h))
                                                .rounded_full()
                                                .bg(color(ColorRole::PRIMARY).opacity(0.65))
                                        })),
                                )
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                        .child(v.time),
                                ),
                        ),
                )
        }))
        .into_any_element()
}

fn render_links_list_tab(
    items: Vec<SharedLinkItem>,
    link_sym: Symbol,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    if items.is_empty() {
        return media_empty_state(link_sym, "No links shared yet");
    }
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(6.0))
        .children(items.into_iter().enumerate().map(|(i, item)| {
            let msg_idx = item.msg_idx;
            div()
                .id(("info-link-row", i))
                .flex()
                .items_center()
                .gap(px(10.0))
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(14.0))
                .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                .border_1()
                .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.32))
                .hover(|s| s.bg(color(ColorRole::SECONDARY_CONTAINER)))
                .cursor_pointer()
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.jump_to_message_index(msg_idx, cx);
                }))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .size(px(32.0))
                        .rounded(px(10.0))
                        .bg(color(ColorRole::TERTIARY_CONTAINER))
                        .child(
                            gpui_kit_material::icons::Icon::from(link_sym)
                                .size(px(16.0))
                                .color(color(ColorRole::ON_TERTIARY_CONTAINER)),
                        ),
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
                                .justify_between()
                                .gap(px(6.0))
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(12.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(color(ColorRole::ON_SURFACE))
                                        .child(item.host),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(10.0))
                                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                        .child(item.time),
                                ),
                        )
                        .child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(11.0))
                                .text_color(color(ColorRole::PRIMARY))
                                .child(item.url),
                        )
                        .child(
                            div()
                                .text_size(px(10.0))
                                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                .child(format!("Shared by {}", item.sender)),
                        ),
                )
        }))
        .into_any_element()
}

fn media_empty_state(sym: Symbol, message: &'static str) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .w_full()
        .py(px(18.0))
        .gap(px(6.0))
        .rounded(px(14.0))
        .bg(color(ColorRole::SURFACE_CONTAINER))
        .child(
            gpui_kit_material::icons::Icon::from(sym)
                .size(px(22.0))
                .color(color(ColorRole::ON_SURFACE_VARIANT).opacity(0.6)),
        )
        .child(
            div()
                .text_size(px(11.5))
                .font_weight(FontWeight::MEDIUM)
                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                .child(message),
        )
        .into_any_element()
}

#[derive(Clone, Copy)]
enum InfoActionTone {
    /// Routine / maintenance action (`ON_SURFACE` text + `ON_SURFACE_VARIANT` bare icon).
    Neutral,
    /// Positive / restore action (`PRIMARY` text + bare icon).
    Primary,
    /// Reversible caution / exit / restriction (`WARNING` amber — visually distinct from Delete).
    Caution,
    /// Irreversible data destruction (`ERROR` crimson — reserved exclusively for permanent deletion).
    Destructive,
}

#[derive(Clone, Copy)]
enum SegmentPosition {
    Solo,
    First,
    Last,
}

/// Authentic M3 Expressive Segmented List action row:
/// - `16dp` outer corners, `4dp` inner corners (`2dp` gap between items), morphs to `16dp` on press
/// - Clean bare `20dp` Material Symbol leading icon (zero boxed background clutter)
/// - Tonal surface container + M3 semantic state-layer hover tint
fn info_action_row(
    id: impl Into<ElementId>,
    symbol: Symbol,
    title: String,
    subtitle: String,
    tone: InfoActionTone,
    pos: SegmentPosition,
) -> Stateful<Div> {
    let base_surface = color(ColorRole::SURFACE_CONTAINER_HIGH);
    let (container_bg, hover_bg, icon_fg, title_fg, sub_fg) = match tone {
        InfoActionTone::Neutral => (
            base_surface,
            blend(base_surface, color(ColorRole::ON_SURFACE), 0.08),
            color(ColorRole::ON_SURFACE_VARIANT),
            color(ColorRole::ON_SURFACE),
            color(ColorRole::ON_SURFACE_VARIANT),
        ),
        InfoActionTone::Primary => (
            base_surface,
            blend(base_surface, color(ColorRole::PRIMARY), 0.12),
            color(ColorRole::PRIMARY),
            color(ColorRole::PRIMARY),
            color(ColorRole::ON_SURFACE_VARIANT),
        ),
        InfoActionTone::Caution => (
            base_surface,
            color(ColorRole::WARNING_BG),
            color(ColorRole::WARNING),
            color(ColorRole::WARNING),
            color(ColorRole::ON_SURFACE_VARIANT),
        ),
        InfoActionTone::Destructive => (
            blend(base_surface, color(ColorRole::ERROR_CONTAINER), 0.24),
            color(ColorRole::ERROR_CONTAINER),
            color(ColorRole::ERROR),
            color(ColorRole::ERROR),
            color(ColorRole::ON_SURFACE_VARIANT),
        ),
    };

    let (r_tl, r_tr, r_bl, r_br) = match pos {
        SegmentPosition::Solo => (16.0, 16.0, 16.0, 16.0),
        SegmentPosition::First => (16.0, 16.0, 4.0, 4.0),
        SegmentPosition::Last => (4.0, 4.0, 16.0, 16.0),
    };

    div()
        .id(id)
        .flex()
        .items_center()
        .w_full()
        .gap(px(14.0))
        .px(px(16.0))
        .py(px(12.0))
        .rounded_tl(px(r_tl))
        .rounded_tr(px(r_tr))
        .rounded_bl(px(r_bl))
        .rounded_br(px(r_br))
        .bg(container_bg)
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .active(|s| s.rounded(px(16.0)))
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .flex_shrink_0()
                .size(px(22.0))
                .child(
                    gpui_kit_material::icons::Icon::from(symbol)
                        .size(px(20.0))
                        .color(icon_fg),
                ),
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
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(title_fg)
                        .child(title),
                )
                .child(
                    div()
                        .overflow_hidden()
                        .whitespace_nowrap()
                        .text_ellipsis()
                        .text_size(px(11.5))
                        .text_color(sub_fg)
                        .child(subtitle),
                ),
        )
}
