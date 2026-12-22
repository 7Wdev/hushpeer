//! M3 Expressive Right Conversation Info Drawer:
//! - Group / Contact Profile Card + Live Status Badges (Muted / Blocked / Left)
//! - Pin & Mute Conversation Controls with 4h / 1 day / 6 months / Forever options
//! - Telegram / WhatsApp-style Shared Media Hub (Media Grid / Voice / Links)
//! - Group Members List + Add Member Field
//! - Pinned Messages Jump List
//! - Chat Actions & Danger Zone (Clear chat, Leave group, Block/Unblock, Delete chat)

use crate::app::HushpeerApp;
use crate::avatar::render_tonal_avatar;
use crate::frame_pace;
use crate::sidebar::format_short_time;
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::motion::{self, MotionToken};
use gpui_kit_material::prelude::*;
use gpui_kit_material::theme::{blend, color};
use hushpeer_core::bidi_labels::{embed_name, embed_words};
use hushpeer_core::{
    AttachmentData, ConvId, ConvKind, MsgId, MuteDuration,
};
use std::path::PathBuf;

#[derive(Clone)]
pub struct InfoMediaCache {
    conv_id: ConvId,
    msg_count: usize,
    last_msg_id: Option<MsgId>,
    visual_items: Vec<SharedVisualItem>,
    voice_items: Vec<SharedVoiceItem>,
    link_items: Vec<SharedLinkItem>,
}

#[derive(Clone)]
enum SharedVisualItem {
    Photo {
        msg_idx: usize,
        path: String,
        name: String,
        size_label: String,
        sender: String,
        time: String,
    },
    Video {
        msg_idx: usize,
        name: String,
        size_label: String,
        duration_sec: u16,
        sender: String,
        time: String,
    },
}

#[derive(Clone)]
struct SharedVoiceItem {
    msg_idx: usize,
    msg_id: MsgId,
    sender: String,
    time: String,
    duration_sec: u16,
    bars: [u8; 16],
}

#[derive(Clone)]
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
    let is_read_only = conv.is_read_only;
    let can_manage_group = is_group && !is_left && conv.can_manage_group(app.store.me);
    let available_contacts_count = if is_group {
        if let ConvKind::Group { members, .. } = &conv.kind {
            app.store
                .users
                .iter()
                .filter(|u| u.id != app.store.me && !members.iter().any(|(id, _)| *id == u.id))
                .count()
        } else {
            0
        }
    } else {
        0
    };
    let call_active_here = app
        .active_call
        .as_ref()
        .is_some_and(|c| c.conv_id == conv_id);

    let (subtitle, peer_slot, members_info) = match &conv.kind {
        ConvKind::Direct { peer, .. } => {
            let u = app.store.user(*peer);
            let sub = u
                .map(|u| format!("{} · {}", embed_name(&u.handle), embed_words(&u.status_text)))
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

    // Collect Telegram/WhatsApp-style shared Media, Voice, and Links (newest first),
    // cached per (conv_id, msg_count, last_msg_id) so 50k-message chats stay O(1) at 240/360Hz.
    let msg_count = conv.messages.len();
    let last_msg_id = conv.messages.last().map(|m| m.msg_id());
    let pinned_snippets: Vec<_> = conv
        .pinned_msg_ids
        .iter()
        .filter_map(|pid| {
            conv.find_msg_index(MsgId(*pid)).map(|idx| {
                let m = &conv.messages[idx];
                let raw = app.store.arena.get(m.text_span());
                (idx, crate::bidi::preview(m.kind(), raw))
            })
        })
        .collect();

    let cache_valid = app.info_media_cache.as_ref().is_some_and(|c| {
        c.conv_id == conv_id && c.msg_count == msg_count && c.last_msg_id == last_msg_id
    });
    if !cache_valid {
        let mut visual_items: Vec<SharedVisualItem> = Vec::new();
        let mut voice_items: Vec<SharedVoiceItem> = Vec::new();
        let mut link_items: Vec<SharedLinkItem> = Vec::new();
        if let Some(conv_ref) = app.store.conv(conv_id) {
            for (idx, m) in conv_ref.messages.iter().enumerate().rev() {
                if visual_items.len() >= 24 && voice_items.len() >= 12 && link_items.len() >= 16 {
                    break;
                }
                let raw = app.store.arena.get(m.text_span());
                if let Some((att, caption)) = AttachmentData::decode(m.kind(), raw) {
                    let mut sender_opt: Option<String> = None;
                    let mut time_opt: Option<String> = None;
                    let mut ensure_meta = || -> (String, String) {
                        let s = sender_opt.get_or_insert_with(|| {
                            app.store
                                .user(m.sender_id())
                                .map_or("Someone", |u| u.name.as_str())
                                .to_string()
                        });
                        let t = time_opt.get_or_insert_with(|| format_short_time(m.timestamp_sec));
                        (s.clone(), t.clone())
                    };
                    match att {
                        AttachmentData::Photo {
                            path,
                            name,
                            size_label,
                        } => {
                            if visual_items.len() < 24 {
                                let (sender, time) = ensure_meta();
                                visual_items.push(SharedVisualItem::Photo {
                                    msg_idx: idx,
                                    path,
                                    name,
                                    size_label,
                                    sender,
                                    time,
                                });
                            }
                        }
                        AttachmentData::Video {
                            name,
                            size_label,
                            duration_sec,
                            ..
                        } => {
                            if visual_items.len() < 24 {
                                let (sender, time) = ensure_meta();
                                visual_items.push(SharedVisualItem::Video {
                                    msg_idx: idx,
                                    name,
                                    size_label,
                                    duration_sec,
                                    sender,
                                    time,
                                });
                            }
                        }
                        AttachmentData::Voice { duration_sec, bars } => {
                            if voice_items.len() < 12 {
                                let (sender, time) = ensure_meta();
                                voice_items.push(SharedVoiceItem {
                                    msg_idx: idx,
                                    msg_id: m.msg_id(),
                                    sender,
                                    time,
                                    duration_sec,
                                    bars,
                                });
                            }
                        }
                    }
                    if !caption.is_empty() && caption.contains('.') && link_items.len() < 16 {
                        for (host, url) in extract_links_from_text(&caption) {
                            if link_items.len() < 16 {
                                let (sender, time) = ensure_meta();
                                link_items.push(SharedLinkItem {
                                    msg_idx: idx,
                                    host,
                                    url,
                                    sender,
                                    time,
                                });
                            }
                        }
                    }
                } else if link_items.len() < 16 && raw.contains('.') {
                    let extracted = extract_links_from_text(raw);
                    if !extracted.is_empty() {
                        let sender = app
                            .store
                            .user(m.sender_id())
                            .map_or("Someone", |u| u.name.as_str())
                            .to_string();
                        let time = format_short_time(m.timestamp_sec);
                        for (host, url) in extracted {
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
            }
        }
        app.info_media_cache = Some(InfoMediaCache {
            conv_id,
            msg_count,
            last_msg_id,
            visual_items,
            voice_items,
            link_items,
        });
    }
    let (visual_items, voice_items, link_items) = app
        .info_media_cache
        .as_ref()
        .map(|c| {
            (
                c.visual_items.clone(),
                c.voice_items.clone(),
                c.link_items.clone(),
            )
        })
        .unwrap_or_default();

    let total_shared = visual_items.len() + voice_items.len() + link_items.len();
    let media_tab = app.info_media_tab.min(2);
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

    let block_sym = Symbol::named("block").unwrap_or(Symbol::CLOSE);
    let logout_sym = Symbol::named("logout").unwrap_or(Symbol::CLOSE);
    let clear_sym = Symbol::named("cleaning_services").unwrap_or(Symbol::DELETE);
    let link_sym = Symbol::named("link").unwrap_or(Symbol::SEARCH);
    let gallery_sym = Symbol::named("photo_library").unwrap_or(Symbol::IMAGE);
    let voice_eq_sym = Symbol::named("graphic_eq").unwrap_or(Symbol::MIC);
    let lock_sym = Symbol::named("lock").unwrap_or(Symbol::CLOSE);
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
                                            .text_center()
                                            .child(crate::render_name(&title)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                            // A group's description is its admins' own text.
                                            .child(if is_group {
                                                crate::render_flag_text(subtitle)
                                            } else {
                                                crate::render_label(&subtitle)
                                            }),
                                    )
                                    .when(is_blocked || is_left || is_muted || (is_group && is_read_only), |d| {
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
                                                .when(is_group && is_read_only, |row| {
                                                    row.child(status_chip(
                                                        lock_sym,
                                                        "Read-only".to_string(),
                                                        ColorRole::SECONDARY_CONTAINER,
                                                        ColorRole::ON_SECONDARY_CONTAINER,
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
                                                                                    let pid = (
                                                                                        "info-mute-dur",
                                                                                        dur.to_bits() as u32,
                                                                                    );
                                                                                    let (im, im_state) = frame_pace::sample_interactive(pid, window, cx);
                                                                                    let (_, sel_e) = frame_pace::sample_selected(pid, selected, window, cx);
                                                                                    let base_bg = blend(
                                                                                        color(ColorRole::SURFACE_CONTAINER_HIGH),
                                                                                        color(ColorRole::PRIMARY),
                                                                                        sel_e,
                                                                                    );
                                                                                    let pill_bg = blend(
                                                                                        base_bg,
                                                                                        if selected {
                                                                                            color(ColorRole::ON_PRIMARY)
                                                                                        } else {
                                                                                            color(ColorRole::SECONDARY_CONTAINER)
                                                                                        },
                                                                                        if selected {
                                                                                            im.state_layer_alpha()
                                                                                        } else {
                                                                                            im.blend_factor()
                                                                                        },
                                                                                    );
                                                                                    let pill_bd = blend(
                                                                                        color(ColorRole::OUTLINE_VARIANT).opacity(0.4),
                                                                                        color(ColorRole::PRIMARY),
                                                                                        sel_e,
                                                                                    );
                                                                                    let pill_fg = blend(
                                                                                        color(ColorRole::ON_SURFACE),
                                                                                        color(ColorRole::ON_PRIMARY),
                                                                                        sel_e,
                                                                                    );
                                                                                    frame_pace::bind_interactive(
                                                                                        div()
                                                                                            .id(pid)
                                                                                            .flex()
                                                                                            .items_center()
                                                                                            .justify_center()
                                                                                            .h(px(32.0))
                                                                                            .gap(px(5.0))
                                                                                            .px(px(10.0))
                                                                                            .rounded(px(im.morph_radius(16.0, 10.0)))
                                                                                            .cursor_pointer()
                                                                                            .bg(pill_bg)
                                                                                            .border_1()
                                                                                            .border_color(pill_bd)
                                                                                            .when(sel_e > 0.05, |d| {
                                                                                                d.child(
                                                                                                    gpui_kit_material::icons::Icon::from(
                                                                                                        Symbol::NOTIFICATIONS_OFF,
                                                                                                    )
                                                                                                    .size(px(12.5))
                                                                                                    .color(pill_fg.opacity(sel_e)),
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
                                                                                                    .text_color(pill_fg)
                                                                                                    .child(pill_label),
                                                                                            ),
                                                                                        im_state,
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
                                    )
                                    // Admin / Owner only: Make read only toggle directly below Mute
                                    .when(can_manage_group, |card| {
                                        card.child(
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
                                                .gap(px(4.0))
                                                .child(
                                                    MaterialSwitch::new(
                                                        "read-only-conv-sw",
                                                        "Make read only",
                                                    )
                                                    .show_label(true)
                                                    .checked(is_read_only)
                                                    .icons(SwitchIcons::Selected)
                                                    .on_change(cx.listener(
                                                        move |this, on: &bool, _, cx| {
                                                            this.set_group_read_only(
                                                                conv_id,
                                                                *on,
                                                                cx,
                                                            );
                                                        },
                                                    )),
                                                )
                                                .child(
                                                    div()
                                                        .flex()
                                                        .items_center()
                                                        .gap(px(5.0))
                                                        .child(
                                                            gpui_kit_material::icons::Icon::from(
                                                                lock_sym,
                                                            )
                                                            .size(px(12.5))
                                                            .color(if is_read_only {
                                                                color(ColorRole::PRIMARY)
                                                            } else {
                                                                color(ColorRole::ON_SURFACE_VARIANT)
                                                            }),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(px(11.0))
                                                                .font_weight(FontWeight::MEDIUM)
                                                                .text_color(if is_read_only {
                                                                    color(ColorRole::PRIMARY)
                                                                } else {
                                                                    color(
                                                                        ColorRole::ON_SURFACE_VARIANT,
                                                                    )
                                                                })
                                                                .child(if is_read_only {
                                                                    "Only admins and owner can send messages"
                                                                } else {
                                                                    "Admins & owner only · Limit sending"
                                                                }),
                                                        ),
                                                ),
                                        )
                                    }),
                            ),
                        )
                        // 3. M3 Expressive Shared Media Hub (Tonal Container + Connected Button Group)
                        .child(
                            div()
                                .id("shared-media-card")
                                .flex()
                                .flex_col()
                                .w_full()
                                .p(px(14.0))
                                .gap(px(12.0))
                                .rounded(px(22.0))
                                .bg(color(ColorRole::SURFACE_CONTAINER))
                                // Expressive section header (bare leading icon + tonal item count)
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .justify_between()
                                        .px(px(2.0))
                                        .child(
                                            div()
                                                .flex()
                                                .items_center()
                                                .gap(px(9.0))
                                                .child(
                                                    gpui_kit_material::icons::Icon::from(
                                                        gallery_sym,
                                                    )
                                                    .size(px(19.0))
                                                    .color(color(ColorRole::PRIMARY)),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(14.0))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(color(ColorRole::ON_SURFACE))
                                                        .child("Shared Media"),
                                                ),
                                        )
                                        .when(total_shared > 0, |d| {
                                            let count_text = if total_shared == 1 {
                                                "1 item".to_string()
                                            } else {
                                                format!("{total_shared} items")
                                            };
                                            d.child(
                                                div()
                                                    .px(px(9.0))
                                                    .py(px(2.5))
                                                    .rounded_full()
                                                    .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                                                    .text_size(px(10.5))
                                                    .font_weight(FontWeight::SEMIBOLD)
                                                    .text_color(color(
                                                        ColorRole::ON_SURFACE_VARIANT,
                                                    ))
                                                    .child(count_text),
                                            )
                                        }),
                                )
                                // M3 Expressive Connected Segment Switcher: Media | Voice | Links
                                // Active segment smoothly springs to full pill; idle segments use connected 18dp/6dp corners
                                .child({
                                    let tabs: [(usize, Symbol, &'static str, usize); 3] = [
                                        (0, gallery_sym, "Media", visual_items.len()),
                                        (1, voice_eq_sym, "Voice", voice_items.len()),
                                        (2, link_sym, "Links", link_items.len()),
                                    ];
                                    let idle_bg = color(ColorRole::SURFACE_CONTAINER_HIGH);
                                    div()
                                        .flex()
                                        .items_center()
                                        .w_full()
                                        .h(px(36.0))
                                        .gap(px(2.0))
                                        .children(tabs.into_iter().map(
                                            |(t_idx, sym, label, count)| {
                                                let sel = media_tab == t_idx;
                                                let tid = ("info-med-tab", t_idx);
                                                let (im, im_state) =
                                                    frame_pace::sample_interactive(tid, window, cx);
                                                let (sel_s, sel_e) =
                                                    frame_pace::sample_selected(tid, sel, window, cx);
                                                let (base_tl, base_tr, base_bl, base_br) = match t_idx {
                                                    0 => (18.0, 6.0, 18.0, 6.0),
                                                    1 => (6.0, 6.0, 6.0, 6.0),
                                                    _ => (6.0, 18.0, 6.0, 18.0),
                                                };
                                                let morph = |rest: f32| {
                                                    let selected_r = rest + (18.0 - rest) * sel_s;
                                                    (selected_r + (12.0 - selected_r) * im.press)
                                                        .clamp(4.0, 18.0)
                                                };
                                                let tl = morph(base_tl);
                                                let tr = morph(base_tr);
                                                let bl = morph(base_bl);
                                                let br = morph(base_br);
                                                let fg = blend(
                                                    color(ColorRole::ON_SURFACE_VARIANT),
                                                    color(ColorRole::ON_PRIMARY_CONTAINER),
                                                    sel_e,
                                                );
                                                let base_seg_bg = blend(
                                                    idle_bg,
                                                    color(ColorRole::PRIMARY_CONTAINER),
                                                    sel_e,
                                                );
                                                let seg_bg = blend(
                                                    base_seg_bg,
                                                    color(ColorRole::ON_SURFACE),
                                                    im.state_layer_alpha() * (1.0 - sel_e * 0.4),
                                                );
                                                frame_pace::bind_interactive(
                                                    div()
                                                        .id(tid)
                                                        .flex()
                                                        .items_center()
                                                        .justify_center()
                                                        .flex_1()
                                                        .min_w_0()
                                                        .h_full()
                                                        .gap(px(4.5))
                                                        .px(px(6.0))
                                                        .rounded_tl(px(tl))
                                                        .rounded_tr(px(tr))
                                                        .rounded_bl(px(bl))
                                                        .rounded_br(px(br))
                                                        .bg(seg_bg)
                                                        .cursor_pointer()
                                                        .child(
                                                            gpui_kit_material::icons::Icon::from(sym)
                                                                .size(px(14.5))
                                                                .color(fg),
                                                        )
                                                        .child(
                                                            div()
                                                                .text_size(px(11.5))
                                                                .font_weight(if sel {
                                                                    FontWeight::BOLD
                                                                } else {
                                                                    FontWeight::MEDIUM
                                                                })
                                                                .text_color(fg)
                                                                .child(label),
                                                        )
                                                        .when(count > 0, |d| {
                                                            d.child(
                                                                div()
                                                                    .text_size(px(10.0))
                                                                    .font_weight(FontWeight::BOLD)
                                                                    .text_color(fg.opacity(
                                                                        0.65 + 0.20 * sel_e,
                                                                    ))
                                                                    .child(format!("{count}")),
                                                            )
                                                        }),
                                                    im_state,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.info_media_tab = t_idx;
                                                    cx.notify();
                                                }))
                                            },
                                        ))
                                })
                                // Tab Content
                                .child(match media_tab {
                                    0 => render_media_grid_tab(visual_items, window, cx),
                                    1 => render_voice_list_tab(
                                        voice_items,
                                        active_voice_id,
                                        voice_eq_sym,
                                        window,
                                        cx,
                                    ),
                                    _ => render_links_list_tab(link_items, link_sym, window, cx),
                                }),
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
                                                                    .child(crate::render_name(&name)),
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
                                            let contacts_sub = if available_contacts_count == 0 {
                                                "All contacts are already in this group".to_string()
                                            } else if available_contacts_count == 1 {
                                                "1 contact available to add".to_string()
                                            } else {
                                                format!("{available_contacts_count} contacts available to add")
                                            };
                                            card.child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .w_full()
                                                    .pt(px(6.0))
                                                    .gap(px(2.0))
                                                    .child(
                                                        info_member_action_row(
                                                            "info-invite-link-btn",
                                                            link_sym,
                                                            "Invite via link",
                                                            "Share or copy a group invite link"
                                                                .to_string(),
                                                            SegmentPosition::First,
                                                            window,
                                                            cx,
                                                        )
                                                        .on_click(cx.listener(
                                                            |this, _, _, cx| {
                                                                this.open_invite_link_dialog(cx);
                                                            },
                                                        )),
                                                    )
                                                    .child(
                                                        info_member_action_row(
                                                            "info-add-contacts-btn",
                                                            Symbol::PERSON_ADD,
                                                            "Add from contacts",
                                                            contacts_sub,
                                                            SegmentPosition::Last,
                                                            window,
                                                            cx,
                                                        )
                                                        .on_click(cx.listener(
                                                            |this, _, _, cx| {
                                                                this.open_add_contacts_dialog(cx);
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
                                                let pid = ("pin-jump", msg_idx);
                                                let (im, im_state) =
                                                    frame_pace::sample_interactive(pid, window, cx);
                                                let row_bg = blend(
                                                    color(ColorRole::SURFACE_CONTAINER_HIGH),
                                                    color(ColorRole::SECONDARY_CONTAINER),
                                                    im.blend_factor(),
                                                );
                                                frame_pace::bind_interactive(
                                                    div()
                                                        .id(pid)
                                                        .px(px(12.0))
                                                        .py(px(8.0))
                                                        .rounded(px(im.morph_radius(12.0, 8.0)))
                                                        .bg(row_bg)
                                                        .border_1()
                                                        .border_color(
                                                            color(ColorRole::OUTLINE_VARIANT)
                                                                .opacity(0.35),
                                                        )
                                                        .text_size(px(12.0))
                                                        .text_color(color(ColorRole::ON_SURFACE))
                                                        .cursor_pointer()
                                                        .child(crate::render_preview(snippet)),
                                                    im_state,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.jump_to_message_index(msg_idx, cx);
                                                }))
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
                                                window,
                                                cx,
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
                                                    window,
                                                    cx,
                                                )
                                                .on_click(cx.listener(move |this, _, _, cx| {
                                                    this.leave_group_chat(conv_id, cx);
                                                })),
                                            )
                                        })
                                        .when(!is_group, |col| {
                                            let label = if is_blocked {
                                                format!("Unblock {}", embed_name(&title_str))
                                            } else {
                                                format!("Block {}", embed_name(&title_str))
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
                                                    window,
                                                    cx,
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
                                        window,
                                        cx,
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

fn clean_media_stem(name: &str) -> String {
    name.rsplit_once('.')
        .map_or(name, |(stem, _)| stem)
        .replace('_', " ")
}

fn segment_pos(idx: usize, len: usize) -> SegmentPosition {
    if len <= 1 {
        SegmentPosition::Solo
    } else if idx == 0 {
        SegmentPosition::First
    } else if idx + 1 == len {
        SegmentPosition::Last
    } else {
        SegmentPosition::Middle
    }
}

fn segment_radii(pos: SegmentPosition) -> (f32, f32, f32, f32) {
    match pos {
        SegmentPosition::Solo => (16.0, 16.0, 16.0, 16.0),
        SegmentPosition::First => (16.0, 16.0, 4.0, 4.0),
        SegmentPosition::Middle => (4.0, 4.0, 4.0, 4.0),
        SegmentPosition::Last => (4.0, 4.0, 16.0, 16.0),
    }
}

/// Adaptive M3 Expressive Media Gallery:
/// - 1 item: full-width Hero Showcase card (`144dp`, `18dp` corners) with type & size badges,
///   layered tonal art, smooth concentric gradient scrim (zero square corner bleed), and jump cue
/// - 2 items: balanced 2-column feature grid (`116dp`, `16dp` corners)
/// - 3+ items: crisp 3-column gallery (`90dp`, `14dp` corners)
fn render_media_grid_tab(
    items: Vec<SharedVisualItem>,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    if items.is_empty() {
        return media_empty_state(
            Symbol::IMAGE,
            "No photos or videos yet",
            "Media shared in this chat appears here",
        );
    }

    let arrow_sym = Symbol::named("arrow_outward").unwrap_or(Symbol::CHEVRON_RIGHT);
    let video_sym = Symbol::named("videocam").unwrap_or(Symbol::PLAY_ARROW);
    let count = items.len();
    let is_hero = count == 1;
    let is_pair = count == 2;
    let tile_h = if is_hero {
        144.0
    } else if is_pair {
        116.0
    } else {
        90.0
    };
    let radius = if is_hero {
        18.0
    } else if is_pair {
        16.0
    } else {
        14.0
    };

    let render_tile = |i: usize,
                       item: SharedVisualItem,
                       window: &mut Window,
                       cx: &mut Context<HushpeerApp>|
     -> AnyElement {
        let (msg_idx, is_video, file_path, raw_name, size_label, duration_sec, sender, time) =
            match item {
                SharedVisualItem::Photo {
                    msg_idx,
                    path,
                    name,
                    size_label,
                    sender,
                    time,
                } => (msg_idx, false, path, name, size_label, 0, sender, time),
                SharedVisualItem::Video {
                    msg_idx,
                    name,
                    size_label,
                    duration_sec,
                    sender,
                    time,
                } => (msg_idx, true, String::new(), name, size_label, duration_sec, sender, time),
            };

        let has_file = !is_video && !file_path.is_empty() && PathBuf::from(&file_path).exists();
        let short_name = clean_media_stem(&raw_name);
        let dur_label = format!("{:01}:{:02}", duration_sec / 60, duration_sec % 60);

        // Rich theme-harmonized tonal backdrop directly on the rounded tile (zero square corner bleed!)
        let (grad_a, grad_b) = if is_video {
            (
                blend(rgb(0x161326), color(ColorRole::PRIMARY_CONTAINER), 0.36),
                blend(rgb(0x0f0d1a), color(ColorRole::TERTIARY_CONTAINER), 0.28),
            )
        } else {
            match i % 3 {
                0 => (
                    blend(
                        color(ColorRole::PRIMARY_CONTAINER),
                        color(ColorRole::SURFACE_CONTAINER_HIGHEST),
                        0.12,
                    ),
                    blend(
                        color(ColorRole::TERTIARY_CONTAINER),
                        color(ColorRole::SURFACE_CONTAINER_HIGH),
                        0.16,
                    ),
                ),
                1 => (
                    blend(
                        color(ColorRole::SECONDARY_CONTAINER),
                        color(ColorRole::SURFACE_CONTAINER_HIGHEST),
                        0.12,
                    ),
                    blend(
                        color(ColorRole::PRIMARY_CONTAINER),
                        color(ColorRole::SURFACE_CONTAINER_HIGH),
                        0.16,
                    ),
                ),
                _ => (
                    blend(
                        color(ColorRole::TERTIARY_CONTAINER),
                        color(ColorRole::SURFACE_CONTAINER_HIGHEST),
                        0.12,
                    ),
                    blend(
                        color(ColorRole::SECONDARY_CONTAINER),
                        color(ColorRole::SURFACE_CONTAINER_HIGH),
                        0.16,
                    ),
                ),
            }
        };

        let tid = ("info-media-tile", msg_idx);
        let (im, im_state) = frame_pace::sample_interactive(tid, window, cx);
        let card_r = im.morph_radius(radius, (radius - 5.0).max(8.0));

        let mut card = frame_pace::bind_interactive(
            div()
                .id(tid)
                .relative()
                .w_full()
                .h(px(tile_h))
                .rounded(px(card_r))
                .overflow_hidden()
                .cursor_pointer()
                .bg(linear_gradient(
                    138.,
                    linear_color_stop(grad_a, 0.0),
                    linear_color_stop(grad_b, 1.0),
                )),
            im_state,
        )
        .on_click(cx.listener(move |this, _, _, cx| {
            this.jump_to_message_index(msg_idx, cx);
        }));

        if has_file {
            card = card.child(
                img(PathBuf::from(file_path))
                    .size_full()
                    .rounded(px(card_r))
                    .object_fit(ObjectFit::Cover),
            );
        } else {
            // Clean centered focal emblem: circular frosted play control for Video, bare symbol for Photo
            if is_video {
                let play_sz = if is_hero { 42.0 } else if is_pair { 34.0 } else { 30.0 };
                let icon_sz = if is_hero { 22.0 } else if is_pair { 18.0 } else { 16.0 };
                card = card.child(
                    div()
                        .absolute()
                        .inset_0()
                        .pb(px(if is_hero { 20.0 } else { 14.0 }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(play_sz))
                                .rounded_full()
                                .bg(gpui::white().opacity(0.22 + 0.14 * im.hover))
                                .border_1()
                                .border_color(gpui::white().opacity(0.36 + 0.18 * im.hover))
                                .child(
                                    gpui_kit_material::icons::Icon::from(Symbol::PLAY_ARROW)
                                        .size(px(icon_sz))
                                        .color(rgb(0xffffff)),
                                ),
                        ),
                );
            } else {
                let icon_sz = if is_hero { 30.0 } else if is_pair { 24.0 } else { 20.0 };
                card = card.child(
                    div()
                        .absolute()
                        .inset_0()
                        .pb(px(if is_hero { 20.0 } else { 14.0 }))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            gpui_kit_material::icons::Icon::from(Symbol::IMAGE)
                                .size(px(icon_sz))
                                .color(color(ColorRole::ON_PRIMARY_CONTAINER).opacity(0.86)),
                        ),
                );
            }
        }
        // Smooth hover / press state layer overlay
        let state_a = im.state_layer_alpha();
        if state_a > 0.002 {
            card = card.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(px(card_r))
                    .bg(gpui::white().opacity(state_a * 0.9)),
            );
        }

        // Top metadata pills (Hero: type + file size; Pair: type/duration; 3-col: video duration pill)
        if is_hero {
            let type_label = if is_video {
                format!("Video · {dur_label}")
            } else {
                "Photo".to_string()
            };
            let type_sym = if is_video { video_sym } else { Symbol::IMAGE };
            card = card.child(
                div()
                    .absolute()
                    .top(px(10.0))
                    .left(px(10.0))
                    .right(px(10.0))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.5))
                            .px(px(8.5))
                            .py(px(3.0))
                            .rounded_full()
                            .bg(gpui::black().opacity(0.44))
                            .child(
                                gpui_kit_material::icons::Icon::from(type_sym)
                                    .size(px(12.0))
                                    .color(rgb(0xffffff)),
                            )
                            .child(
                                div()
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(0xffffff))
                                    .child(type_label),
                            ),
                    )
                    .when(!size_label.is_empty(), |d| {
                        d.child(
                            div()
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded_full()
                                .bg(gpui::black().opacity(0.44))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(rgb(0xffffff).opacity(0.92))
                                .child(size_label.clone()),
                        )
                    }),
            );
        } else if is_video {
            card = card.child(
                div()
                    .absolute()
                    .top(px(6.0))
                    .right(px(6.0))
                    .px(px(6.0))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(gpui::black().opacity(0.56))
                    .text_size(px(9.0))
                    .font_weight(FontWeight::BOLD)
                    .text_color(rgb(0xffffff))
                    .child(dur_label),
            );
        }

        // Smooth bottom gradient scrim strictly matching outer corner radius (zero square corner bleed!)
        let scrim = div()
            .absolute()
            .left_0()
            .right_0()
            .bottom_0()
            .rounded_b(px(radius))
            .bg(linear_gradient(
                180.,
                linear_color_stop(gpui::black().opacity(0.0), 0.0),
                linear_color_stop(gpui::black().opacity(0.76), 1.0),
            ));

        if is_hero {
            let meta = if sender.is_empty() {
                time
            } else {
                format!("{} · {time}", embed_name(&sender))
            };
            card = card.child(
                scrim
                    .pt(px(28.0))
                    .pb(px(10.0))
                    .px(px(12.0))
                    .flex()
                    .items_end()
                    .justify_between()
                    .gap(px(8.0))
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
                                    .text_size(px(13.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(rgb(0xffffff))
                                    .child(crate::render_name(&short_name)),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(rgb(0xffffff).opacity(0.8))
                                    .child(crate::render_label(&meta)),
                            ),
                    )
                    .child(
                        gpui_kit_material::icons::Icon::from(arrow_sym)
                            .size(px(16.0))
                            .color(rgb(0xffffff).opacity(0.86)),
                    ),
            );
        } else {
            card = card.child(
                scrim
                    .pt(px(if is_pair { 22.0 } else { 18.0 }))
                    .pb(px(if is_pair { 7.0 } else { 5.5 }))
                    .px(px(if is_pair { 9.0 } else { 7.0 }))
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(if is_pair { 11.0 } else { 9.5 }))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(rgb(0xffffff))
                            .child(crate::render_name(&short_name)),
                    ),
            );
        }

        card.into_any_element()
    };

    if is_hero {
        let only = items.into_iter().next().unwrap();
        render_tile(0, only, window, cx)
    } else if is_pair {
        div()
            .grid()
            .grid_cols(2)
            .w_full()
            .gap(px(8.0))
            .children(
                items
                    .into_iter()
                    .enumerate()
                    .map(|(i, it)| render_tile(i, it, window, cx)),
            )
            .into_any_element()
    } else {
        div()
            .grid()
            .grid_cols(3)
            .w_full()
            .gap(px(6.0))
            .children(
                items
                    .into_iter()
                    .enumerate()
                    .map(|(i, it)| render_tile(i, it, window, cx)),
            )
            .into_any_element()
    }
}

/// M3 Expressive Segmented Voice Note List (`16dp` outer / `4dp` inner corners, `2dp` gap,
/// zero outline border clutter, circular hero play/pause toggle + 16-bar pill waveform).
fn render_voice_list_tab(
    items: Vec<SharedVoiceItem>,
    active_voice_id: Option<MsgId>,
    voice_eq_sym: Symbol,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    if items.is_empty() {
        return media_empty_state(
            voice_eq_sym,
            "No voice notes yet",
            "Recorded audio messages appear here",
        );
    }
    let total = items.len();
    let base_surface = color(ColorRole::SURFACE_CONTAINER_HIGH);
    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(2.0))
        .children(items.into_iter().enumerate().map(|(i, v)| {
            let playing = active_voice_id == Some(v.msg_id);
            let dur_label = format!("{:01}:{:02}", v.duration_sec / 60, v.duration_sec % 60);
            let msg_id = v.msg_id;
            let dur_sec = v.duration_sec;
            let msg_idx = v.msg_idx;
            let (r_tl, r_tr, r_bl, r_br) = segment_radii(segment_pos(i, total));
            let row_id = ("info-voice-row", msg_idx);
            let (row_im, row_im_state) = frame_pace::sample_interactive(row_id, window, cx);
            let (_, play_e) = frame_pace::sample_selected(row_id, playing, window, cx);
            let row_base = blend(
                base_surface,
                color(ColorRole::PRIMARY_CONTAINER),
                0.42 * play_e,
            );
            let row_bg = blend(row_base, color(ColorRole::ON_SURFACE), row_im.state_layer_alpha());

            let play_id = ("info-voice-play", msg_id.0);
            let (play_im, play_im_state) = frame_pace::sample_interactive(play_id, window, cx);
            let play_base_bg = blend(
                color(ColorRole::PRIMARY_CONTAINER),
                color(ColorRole::PRIMARY),
                play_e,
            );
            let play_fg = blend(
                color(ColorRole::ON_PRIMARY_CONTAINER),
                color(ColorRole::ON_PRIMARY),
                play_e,
            );
            let play_bg = blend(play_base_bg, play_fg, play_im.state_layer_alpha());

            frame_pace::bind_interactive(
                div()
                    .id(row_id)
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(12.0))
                    .py(px(10.0))
                    .rounded_tl(px(row_im.morph_radius(r_tl, 16.0)))
                    .rounded_tr(px(row_im.morph_radius(r_tr, 16.0)))
                    .rounded_bl(px(row_im.morph_radius(r_bl, 16.0)))
                    .rounded_br(px(row_im.morph_radius(r_br, 16.0)))
                    .bg(row_bg)
                    .cursor_pointer(),
                row_im_state,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.jump_to_message_index(msg_idx, cx);
            }))
            // Hero circular Play / Pause control
            .child(
                frame_pace::bind_interactive(
                    div()
                        .id(play_id)
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .size(px(36.0))
                        .rounded(px(play_im.morph_radius(18.0, 11.0)))
                        .bg(play_bg)
                        .cursor_pointer()
                        .child(
                            gpui_kit_material::icons::Icon::from(if playing {
                                Symbol::PAUSE
                            } else {
                                Symbol::PLAY_ARROW
                            })
                            .size(px(19.0))
                            .color(play_fg),
                        ),
                    play_im_state,
                )
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.toggle_voice_play(msg_id, dur_sec, cx);
                })),
            )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(5.0))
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
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(color(ColorRole::ON_SURFACE))
                                        .child(crate::render_name(&v.sender)),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(10.5))
                                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                        .child(v.time),
                                ),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .gap(px(8.0))
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(2.5))
                                        .h(px(14.0))
                                        .children(v.bars.iter().enumerate().map(|(bi, &b)| {
                                            let h = (3.5 + (b as f32 / 16.0) * 10.5).clamp(3.5, 14.0);
                                            let bar_col = if playing && bi < 7 {
                                                color(ColorRole::PRIMARY)
                                            } else if playing {
                                                color(ColorRole::PRIMARY).opacity(0.42)
                                            } else {
                                                color(ColorRole::PRIMARY).opacity(0.62)
                                            };
                                            div()
                                                .w(px(2.5))
                                                .h(px(h))
                                                .rounded_full()
                                                .bg(bar_col)
                                        })),
                                )
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .text_size(px(11.0))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(color(ColorRole::PRIMARY))
                                        .child(dur_label),
                                ),
                        ),
                )
        }))
        .into_any_element()
}

/// M3 Expressive Segmented Links List:
/// - Clean bare `20dp` leading symbol directly on the tonal row (zero icon box!)
/// - `16dp` outer / `4dp` inner corners, `2dp` inter-row gap, morphs to `16dp` on press
/// - Trailing bare `arrow_outward` jump affordance
fn render_links_list_tab(
    items: Vec<SharedLinkItem>,
    link_sym: Symbol,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    if items.is_empty() {
        return media_empty_state(
            link_sym,
            "No links shared yet",
            "Web links from messages appear here",
        );
    }
    let globe_sym = Symbol::named("language").unwrap_or(link_sym);
    let arrow_sym = Symbol::named("arrow_outward").unwrap_or(Symbol::CHEVRON_RIGHT);
    let total = items.len();
    let base_surface = color(ColorRole::SURFACE_CONTAINER_HIGH);

    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(2.0))
        .children(items.into_iter().enumerate().map(|(i, item)| {
            let msg_idx = item.msg_idx;
            let (r_tl, r_tr, r_bl, r_br) = segment_radii(segment_pos(i, total));
            let lid = ("info-link-row", i);
            let (im, im_state) = frame_pace::sample_interactive(lid, window, cx);
            let row_bg = blend(base_surface, color(ColorRole::ON_SURFACE), im.state_layer_alpha());
            frame_pace::bind_interactive(
                div()
                    .id(lid)
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .px(px(14.0))
                    .py(px(11.0))
                    .rounded_tl(px(im.morph_radius(r_tl, 16.0)))
                    .rounded_tr(px(im.morph_radius(r_tr, 16.0)))
                    .rounded_bl(px(im.morph_radius(r_bl, 16.0)))
                    .rounded_br(px(im.morph_radius(r_br, 16.0)))
                    .bg(row_bg)
                    .cursor_pointer(),
                im_state,
            )
            .on_click(cx.listener(move |this, _, _, cx| {
                this.jump_to_message_index(msg_idx, cx);
            }))
                // Bare 20dp leading globe icon (strictly following M3E Rules §1)
                .child(
                    div()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .size(px(22.0))
                        .child(
                            gpui_kit_material::icons::Icon::from(globe_sym)
                                .size(px(20.0))
                                .color(color(ColorRole::PRIMARY)),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w_0()
                        .gap(px(2.0))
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
                                        .text_size(px(12.5))
                                        .font_weight(FontWeight::SEMIBOLD)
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
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color(ColorRole::PRIMARY))
                                .child(crate::render_label(&embed_name(&item.url))),
                        )
                        .child(
                            div()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(10.0))
                                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                .child(crate::render_label(&format!("Shared by {}", embed_name(&item.sender)))),
                        ),
                )
                .child(
                    gpui_kit_material::icons::Icon::from(arrow_sym)
                        .size(px(16.0))
                        .color(color(ColorRole::ON_SURFACE_VARIANT).opacity(0.65)),
                )
        }))
        .into_any_element()
}

fn media_empty_state(sym: Symbol, title: &'static str, hint: &'static str) -> AnyElement {
    div()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .w_full()
        .px(px(16.0))
        .py(px(20.0))
        .gap(px(4.0))
        .rounded(px(16.0))
        .bg(color(ColorRole::SURFACE_CONTAINER_HIGH).opacity(0.65))
        .child(
            gpui_kit_material::icons::Icon::from(sym)
                .size(px(24.0))
                .color(color(ColorRole::ON_SURFACE_VARIANT).opacity(0.6)),
        )
        .child(
            div()
                .pt(px(2.0))
                .text_size(px(12.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                .child(title),
        )
        .child(
            div()
                .text_size(px(10.5))
                .text_color(color(ColorRole::ON_SURFACE_VARIANT).opacity(0.75))
                .child(hint),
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
    Middle,
    Last,
}

/// Authentic M3 Expressive Segmented List action row:
/// - `16dp` outer corners, `4dp` inner corners (`2dp` gap between items), morphs to `16dp` on press
/// - Clean bare `20dp` Material Symbol leading icon (zero boxed background clutter)
/// - Tonal surface container + M3 semantic state-layer hover tint
fn info_action_row(
    id: impl Into<ElementId> + Clone,
    symbol: Symbol,
    title: String,
    subtitle: String,
    tone: InfoActionTone,
    pos: SegmentPosition,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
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

    let (r_tl, r_tr, r_bl, r_br) = segment_radii(pos);
    let eid: ElementId = id.into();
    let (im, im_state) = frame_pace::sample_interactive(eid.clone(), window, cx);
    let bg_now = blend(container_bg, hover_bg, im.blend_factor());

    frame_pace::bind_interactive(
        div()
            .id(eid)
            .flex()
            .items_center()
            .w_full()
            .gap(px(14.0))
            .px(px(16.0))
            .py(px(12.0))
            .rounded_tl(px(im.morph_radius(r_tl, 16.0)))
            .rounded_tr(px(im.morph_radius(r_tr, 16.0)))
            .rounded_bl(px(im.morph_radius(r_bl, 16.0)))
            .rounded_br(px(im.morph_radius(r_br, 16.0)))
            .bg(bg_now)
            .cursor_pointer()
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
                            .child(crate::render_label(&title)),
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
            ),
        im_state,
    )
}

/// Compact M3 Expressive Segmented List action row for group member management
/// (`Invite via link` / `Add from contacts`): bare `20dp` leading icon, zero icon boxes,
/// `16dp` outer / `4dp` inner corners, trailing bare chevron, smoothly morphs to `16dp` on press.
fn info_member_action_row(
    id: impl Into<ElementId> + Clone,
    symbol: Symbol,
    title: &'static str,
    subtitle: String,
    pos: SegmentPosition,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> Stateful<Div> {
    let base_surface = color(ColorRole::SURFACE_CONTAINER_HIGH);
    let (r_tl, r_tr, r_bl, r_br) = segment_radii(pos);
    let eid: ElementId = id.into();
    let (im, im_state) = frame_pace::sample_interactive(eid.clone(), window, cx);
    let bg_now = blend(base_surface, color(ColorRole::ON_SURFACE), im.state_layer_alpha());

    frame_pace::bind_interactive(
        div()
            .id(eid)
            .flex()
            .items_center()
            .w_full()
            .gap(px(12.0))
            .px(px(14.0))
            .py(px(10.5))
            .rounded_tl(px(im.morph_radius(r_tl, 16.0)))
            .rounded_tr(px(im.morph_radius(r_tr, 16.0)))
            .rounded_bl(px(im.morph_radius(r_bl, 16.0)))
            .rounded_br(px(im.morph_radius(r_br, 16.0)))
            .bg(bg_now)
            .cursor_pointer()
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
                            .color(color(ColorRole::PRIMARY)),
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
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color(ColorRole::ON_SURFACE))
                            .child(title),
                    )
                    .child(
                        div()
                            .overflow_hidden()
                            .whitespace_nowrap()
                            .text_ellipsis()
                            .text_size(px(11.0))
                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                            .child(subtitle),
                    ),
            )
            .child(
                gpui_kit_material::icons::Icon::from(Symbol::CHEVRON_RIGHT)
                    .size(px(18.0))
                    .color(color(ColorRole::ON_SURFACE_VARIANT).opacity(0.65)),
            ),
        im_state,
    )
}
