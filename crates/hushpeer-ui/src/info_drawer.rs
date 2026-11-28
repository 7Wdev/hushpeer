//! Clean Single-Purpose Right Conversation Info Drawer:
//! - Group / Contact Profile Card
//! - Pin & Mute Conversation Switches
//! - Group Members List + Add Member Field
//! - Pinned Messages Jump List

use crate::app::HushpeerApp;
use crate::avatar::render_tonal_avatar;
use gpui::{prelude::*, *};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::prelude::*;
use gpui_kit_material::theme::{blend, color};
use hushpeer_core::{ConvKind, summarize_message_preview};

pub fn render_info_drawer(
    app: &HushpeerApp,
    full_width: bool,
    _window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let conv = app.store.conv(app.active_conv).expect("active conv");
    let is_group = conv.is_group();
    let title: SharedString = conv.title.clone().into();
    let initials = hushpeer_core::model::make_initials(&conv.title);
    let conv_id = conv.id;
    let is_muted = conv.is_muted;
    let is_pinned_conv = conv.is_pinned_conv;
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

    let pinned_snippets: Vec<_> = conv
        .pinned_msg_ids
        .iter()
        .filter_map(|pid| {
            conv.find_msg_index(hushpeer_core::MsgId(*pid)).map(|idx| {
                let m = &conv.messages[idx];
                let raw = app.store.arena.get(m.text_span());
                (idx, summarize_message_preview(m.kind(), raw))
            })
        })
        .collect();

    div()
        .relative()
        .flex()
        .flex_col()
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
        // Scrollable details body with subtle Material Scrollbar
        .child({
            let thumb_idle = color(ColorRole::ON_SURFACE_VARIANT).opacity(0.3);
            let thumb_hover = color(ColorRole::PRIMARY).opacity(0.8);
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
                        .pb(px(22.0))
                        .gap(px(14.0))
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
                                                gpui_kit_material::icons::Icon::from(Symbol::GROUPS)
                                                    .size(px(28.0))
                                                    .color(color(ColorRole::ON_PRIMARY_CONTAINER)),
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
                            .child(
                                div().pt(px(8.0)).child(
                                    ButtonGroup::new("info-quick-actions", "Quick conversation actions")
                                        .button_size(ButtonSize::Small)
                                        .gap_px(8.0)
                                        .expanded_ratio(0.24)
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
                                            .variant(if call_active_here && app.active_call.as_ref().is_some_and(|c| !c.is_video) {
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
                                                "info-video-call-btn",
                                                Symbol::VIDEOCAM,
                                                if is_group {
                                                    "Start group video call"
                                                } else {
                                                    "Start video call"
                                                },
                                            )
                                            .variant(if call_active_here && app.active_call.as_ref().is_some_and(|c| c.is_video) {
                                                IconButtonVariant::Filled
                                            } else {
                                                IconButtonVariant::Tonal
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.start_video_call(conv_id, cx);
                                            })),
                                        )
                                        .item(
                                            IconButton::new(
                                                "info-search-btn",
                                                Symbol::SEARCH,
                                                "Search in conversation",
                                            )
                                            .variant(if app.in_chat_search_open {
                                                IconButtonVariant::Filled
                                            } else {
                                                IconButtonVariant::Tonal
                                            })
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.in_chat_search_open = true;
                                                this.show_info_drawer = false;
                                                this.in_chat_search_state.update(cx, |s, cx| {
                                                    s.focus(window, cx);
                                                });
                                                cx.notify();
                                            })),
                                        ),
                                ),
                            ),
                    ),
                )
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
                                MaterialSwitch::new("mute-conv-sw", "Mute notifications")
                                    .show_label(true)
                                    .checked(is_muted)
                                    .icons(SwitchIcons::Selected)
                                    .on_change(cx.listener(move |this, on: &bool, _, cx| {
                                        if let Some(c) = this.store.conv_mut(conv_id) {
                                            c.is_muted = *on;
                                        }
                                        this.persist_now();
                                        cx.notify();
                                    })),
                            ),
                    ),
                )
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
                                                .text_color(color(ColorRole::ON_SECONDARY_CONTAINER))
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
                                                            .text_color(color(ColorRole::ON_SURFACE))
                                                            .child(name),
                                                    )
                                                    .when(online, |d| {
                                                        d.child(
                                                            div()
                                                                .flex_shrink_0()
                                                                .size(px(7.0))
                                                                .rounded_full()
                                                                .bg(color(ColorRole::SUCCESS)),
                                                        )
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .flex_shrink_0()
                                                    .px(px(8.0))
                                                    .py(px(2.5))
                                                    .rounded_full()
                                                    .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                                                    .text_size(px(10.5))
                                                    .font_weight(FontWeight::MEDIUM)
                                                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                                    .child(role.label()),
                                            )
                                    },
                                ))
                                .child(
                                    div()
                                        .w_full()
                                        .h(px(1.0))
                                        .my(px(2.0))
                                        .bg(color(ColorRole::OUTLINE_VARIANT).opacity(0.3)),
                                )
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .w_full()
                                        .gap(px(8.0))
                                        .child(
                                            div().flex_1().min_w_0().child(
                                                TextField::new("add-member-field", &app.add_member_state)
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
                                            .on_click(cx.listener(|this, _, window, cx| {
                                                this.submit_add_member(window, cx);
                                            })),
                                        ),
                                ),
                        ),
                    )
                })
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
                                                .text_color(color(ColorRole::ON_SECONDARY_CONTAINER))
                                                .child(format!("{}", pinned_snippets.len())),
                                        ),
                                )
                                .children(pinned_snippets.into_iter().map(|(msg_idx, snippet)| {
                                    div()
                                        .id(("pin-jump", msg_idx))
                                        .px(px(12.0))
                                        .py(px(8.0))
                                        .rounded(px(12.0))
                                        .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                                        .border_1()
                                        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.35))
                                        .hover(|s| s.bg(color(ColorRole::SECONDARY_CONTAINER)))
                                        .text_size(px(12.0))
                                        .text_color(color(ColorRole::ON_SURFACE))
                                        .cursor_pointer()
                                        .child(snippet)
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.jump_to_message_index(msg_idx, cx);
                                        }))
                                })),
                        ),
                    )
                }),
                )
                .child(
                    div()
                        .absolute()
                        .top(px(8.0))
                        .bottom(px(22.0))
                        .left_0()
                        .right_0()
                        .child(
                            Scrollbar::vertical(&app.info_drawer_scroll)
                            .id("info-drawer-scrollbar")
                            .mode(ScrollbarMode::Hover)
                            .viewport_from_layout()
                            .styles(move |styles| {
                                styles
                                    .track(|s| s.width(px(8.0)).bg(gpui::transparent_black()))
                                    .thumb(move |s| {
                                        s.width(px(3.5))
                                            .inset(px(2.0))
                                            .radius(px(99.0))
                                            .bg(thumb_idle)
                                    })
                                    .thumb_hover(move |s| {
                                        s.width(px(5.0))
                                            .inset(px(1.5))
                                            .radius(px(99.0))
                                            .bg(thumb_hover)
                                    })
                                    .thumb_active(move |s| {
                                        s.width(px(5.0))
                                            .inset(px(1.5))
                                            .radius(px(99.0))
                                            .bg(thumb_hover)
                                    })
                            }),
                    ),
                )
        })
        .into_any_element()
}
