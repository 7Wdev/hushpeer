//! M3 Expressive conversation sidebar: SearchField, Mark All As Read action,
//! 3-pill segmented filter bar, Pinned / Recent section hierarchy, multi-tone avatars,
//! sculpted muted indicator badges, and right-click Chat Context Menu with Mute durations.

use crate::app::HushpeerApp;
use crate::avatar::{render_group_sidebar_avatar, render_tonal_avatar};
use crate::frame_pace;
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::motion::{self, MotionToken};
use gpui_kit_material::prelude::*;
use gpui_kit_material::theme::{blend, color};
use gpui_kit_material::tokens::elevation;
use hushpeer_core::{ChatFilter, ConvId, ConvKind, MuteDuration};

pub fn render_sidebar(
    app: &mut HushpeerApp,
    compact: bool,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let _span = crate::perf_spans::span("sidebar render");
    app.step_sidebar_smooth_scroll(window, cx);
    let query = hushpeer_core::search_key(app.search_query_state.read(cx).value().trim());

    let filtered_ids: Vec<ConvId> = app
        .store
        .convs
        .iter()
        .filter(|c| match app.nav_tab {
            "direct" => !c.is_group(),
            "groups" => c.is_group(),
            _ => true,
        })
        .filter(|c| match app.filter {
            ChatFilter::All => true,
            ChatFilter::Unread => c.unread_count > 0,
            ChatFilter::Direct => !c.is_group(),
            ChatFilter::Groups => c.is_group(),
            ChatFilter::Pinned => c.is_pinned_conv,
        })
        .filter(|c| {
            if query.is_empty() {
                true
            } else {
                hushpeer_core::search_key(&c.title).contains(&query)
            }
        })
        .map(|c| c.id)
        .collect();

    let pinned_ids: Vec<ConvId> = filtered_ids
        .iter()
        .copied()
        .filter(|cid| {
            app.store
                .conv(*cid)
                .is_some_and(|c| c.is_pinned_conv)
        })
        .collect();
    let recent_ids: Vec<ConvId> = filtered_ids
        .iter()
        .copied()
        .filter(|cid| {
            app.store
                .conv(*cid)
                .is_some_and(|c| !c.is_pinned_conv)
        })
        .collect();

    let sb_w = crate::app::sidebar_width_for(app.last_viewport_w);
    let total_unread = app.store.total_unread();
    let done_all_sym = Symbol::named("done_all").unwrap_or(Symbol::CHECK);

    div()
        .flex()
        .flex_col()
        .when(compact, |d| d.w_full())
        .when(!compact, |d| d.w(px(sb_w)).rounded(px(26.0)))
        .h_full()
        .min_h_0()
        .bg(blend(
            color(ColorRole::SURFACE_CONTAINER_LOW),
            color(ColorRole::SURFACE_CONTAINER),
            0.4,
        ))
        .px(px(14.0))
        .pt(px(16.0))
        .pb(px(16.0))
        .gap(px(10.0))
        // Header row with Brand Title + Mark All Read + Hide/Compact controls
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(6.0))
                .px(px(4.0))
                .child(
                    div()
                        .font_family(crate::brand_font_family())
                        .text_size(px(26.0))
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .text_color(color(ColorRole::ON_SURFACE))
                        .child("Hushpeer"),
                )
                .when(!compact, |d| {
                    let close_sym = Symbol::named("left_panel_close")
                        .unwrap_or(Symbol::MENU_OPEN);
                    let show_pill = total_unread > 0 && sb_w >= 304.0;
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .gap(px(4.0))
                            .child(if show_pill {
                                let (rm_im, rm_state) = frame_pace::sample_interactive(
                                    "sidebar-mark-all-read",
                                    window,
                                    cx,
                                );
                                let pill_bg = blend(
                                    color(ColorRole::SECONDARY_CONTAINER),
                                    color(ColorRole::PRIMARY_CONTAINER),
                                    rm_im.blend_factor(),
                                );
                                frame_pace::bind_interactive(
                                    div()
                                        .id("sidebar-mark-all-read")
                                        .flex()
                                        .items_center()
                                        .gap(px(5.0))
                                        .h(px(32.0))
                                        .px(px(11.0))
                                        .rounded(px(rm_im.morph_radius(16.0, 9.0)))
                                        .bg(pill_bg)
                                        .cursor_pointer()
                                        .child(
                                            gpui_kit_material::icons::Icon::from(done_all_sym)
                                                .size(px(15.5))
                                                .color(color(ColorRole::ON_SECONDARY_CONTAINER)),
                                        )
                                        .child(
                                            div()
                                                .text_size(px(11.5))
                                                .font_weight(FontWeight::BOLD)
                                                .text_color(color(
                                                    ColorRole::ON_SECONDARY_CONTAINER,
                                                ))
                                                .child("Read all"),
                                        ),
                                    rm_state,
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mark_all_chats_read(cx);
                                }))
                                .into_any_element()
                            } else {
                                IconButton::new(
                                    "sidebar-mark-all-read",
                                    done_all_sym,
                                    "Mark all as read",
                                )
                                .variant(if total_unread > 0 {
                                    IconButtonVariant::Tonal
                                } else {
                                    IconButtonVariant::Standard
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mark_all_chats_read(cx);
                                }))
                                .into_any_element()
                            })
                            .child(
                                IconButton::new(
                                    "sidebar-close-btn",
                                    close_sym,
                                    "Hide chats menu (Ctrl+B)",
                                )
                                .variant(IconButtonVariant::Standard)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.chats_menu_open = false;
                                    cx.notify();
                                })),
                            ),
                    )
                })
                .when(compact, |d| {
                    d.child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(4.0))
                            .child(
                                IconButton::new(
                                    "sidebar-mark-all-read",
                                    done_all_sym,
                                    "Mark all as read",
                                )
                                .variant(if total_unread > 0 {
                                    IconButtonVariant::Tonal
                                } else {
                                    IconButtonVariant::Standard
                                })
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.mark_all_chats_read(cx);
                                })),
                            )
                            .child(
                                IconButton::new(
                                    "sidebar-new-chat",
                                    Symbol::EDIT_SQUARE,
                                    "New chat or group",
                                )
                                .variant(IconButtonVariant::Tonal)
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.open_new_chat_dialog(window, cx);
                                })),
                            )
                            .child(
                                IconButton::new("sidebar-settings", Symbol::SETTINGS, "Settings")
                                    .variant(IconButtonVariant::Standard)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings_dialog_open = true;
                                        cx.notify();
                                    })),
                            ),
                    )
                }),
        )
        // M3 SearchField
        .child({
            let mut sf = crate::smart_input::search_field("sidebar-search", &app.search_query_state, cx)
                .density(SearchFieldDensity::Dense)
                .field_style(SearchFieldStyle::Tonal)
                .leading(
                    gpui_kit_material::icons::Icon::from(Symbol::SEARCH)
                        .size(px(19.0))
                        .color(color(ColorRole::ON_SURFACE_VARIANT)),
                );
            if !query.is_empty() {
                let (cs_im, cs_state) =
                    frame_pace::sample_interactive("clear-sidebar-search", window, cx);
                sf = sf.trailing(
                    frame_pace::bind_interactive(
                        div()
                            .id("clear-sidebar-search")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(26.0))
                            .rounded(px(cs_im.morph_radius(13.0, 8.0)))
                            .bg(color(ColorRole::ON_SURFACE).opacity(cs_im.state_layer_alpha()))
                            .cursor_pointer()
                            .child(
                                gpui_kit_material::icons::Icon::from(Symbol::CLOSE)
                                    .size(px(15.0))
                                    .color(color(ColorRole::ON_SURFACE_VARIANT)),
                            ),
                        cs_state,
                    )
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.search_query_state
                            .update(cx, |s, cx| s.set_value("", window, cx));
                        cx.notify();
                    })),
                );
            }
            div().w_full().child(sf)
        })
        // Crisp 3-pill segmented filter bar with M3E gliding spring indicator
        .child({
            let active_idx = ChatFilter::SIDEBAR_PILLS
                .iter()
                .position(|&f| f == app.filter)
                .unwrap_or(0) as f32;
            let smooth_pos = motion::token_value(
                "sb-filter-pos",
                active_idx,
                MotionToken::FastSpatial,
                window,
                cx,
            );
            let count = ChatFilter::SIDEBAR_PILLS.len() as f32;

            div()
                .w_full()
                .p(px(3.0))
                .rounded_full()
                .bg(color(ColorRole::SURFACE_CONTAINER))
                .border_1()
                .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.35))
                .child(
                    div()
                        .relative()
                        .flex()
                        .items_center()
                        .w_full()
                        .h(px(28.0))
                        .child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .w(relative(1.0 / count))
                                .left(relative((smooth_pos / count).clamp(0.0, 1.0 - 1.0 / count)))
                                .rounded_full()
                                .bg(color(ColorRole::SECONDARY_CONTAINER)),
                        )
                        .children(ChatFilter::SIDEBAR_PILLS.into_iter().map(|f| {
                            let selected = app.filter == f;
                            let sid = ("sb-seg", f as u32);
                            let (im, im_state) = frame_pace::sample_interactive(sid, window, cx);
                            let (_, sel_e) = frame_pace::sample_selected(sid, selected, window, cx);
                            let fg = blend(
                                color(ColorRole::ON_SURFACE_VARIANT),
                                color(ColorRole::ON_SECONDARY_CONTAINER),
                                sel_e,
                            );
                            frame_pace::bind_interactive(
                                div()
                                    .id(sid)
                                    .relative()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_1()
                                    .h_full()
                                    .rounded_full()
                                    .bg(color(ColorRole::ON_SURFACE)
                                        .opacity(im.hover * 0.06 * (1.0 - sel_e)))
                                    .cursor_pointer()
                                    .text_size(px(12.0))
                                    .font_weight(if selected {
                                        FontWeight::BOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(fg)
                                    .child(f.label()),
                                im_state,
                            )
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.filter = f;
                                cx.notify();
                            }))
                        })),
                )
        })
        // Scrollable conversation list with Pinned + Recent sections and M3 Expressive
        // spring-physics sliding selection pill (matching the segmented filter bar).
        .child({
            const ROW_H: f32 = 64.0;
            const HEADER_H: f32 = 24.0;
            const LIST_GAP: f32 = 4.0;

            // Compute exact deterministic Y coordinate of the active conversation row
            let mut y = 0.0f32;
            let mut count = 0usize;
            let mut target_y: Option<f32> = None;
            let mut advance = |h: f32| -> f32 {
                if count > 0 {
                    y += LIST_GAP;
                }
                let start = y;
                y += h;
                count += 1;
                start
            };
            if !pinned_ids.is_empty() {
                advance(HEADER_H);
                for &cid in &pinned_ids {
                    let row_y = advance(ROW_H);
                    if cid == app.active_conv {
                        target_y = Some(row_y);
                    }
                }
            }
            if !recent_ids.is_empty() {
                advance(HEADER_H);
                for &cid in &recent_ids {
                    let row_y = advance(ROW_H);
                    if cid == app.active_conv {
                        target_y = Some(row_y);
                    }
                }
            }
            let content_h = y;

            let is_visible = target_y.is_some();
            if let Some(ty) = target_y {
                app.sidebar_last_sel_y = ty;
            }
            let anim_target_y = app.sidebar_last_sel_y;
            let smooth_y = motion::token_value(
                "sb-active-conv-y",
                anim_target_y,
                MotionToken::FastSpatial,
                window,
                cx,
            );
            let pill_alpha = motion::token_value(
                "sb-active-conv-alpha",
                if is_visible { 1.0 } else { 0.0 },
                MotionToken::FastEffects,
                window,
                cx,
            )
            .clamp(0.0, 1.0);

            // Expressive mid-flight elastic stretch & horizontal squeeze while gliding across chats
            let travel = (anim_target_y - smooth_y).abs();
            let flight = (travel / 120.0).clamp(0.0, 1.0);
            let pill_h = ROW_H + 6.0 * flight;
            let pill_inset_x = 3.5 * flight;
            let pill_radius = 26.0 - 4.5 * flight;
            let pill_top = (smooth_y - 3.0 * flight).clamp(0.0, (content_h - pill_h).max(0.0));

            let sidebar_wheel_allowed = !app.settings_dialog_open
                && !app.new_chat_dialog_open
                && app.camera_capture.is_none()
                && app.context_menu.is_none()
                && app.chat_context_menu.is_none()
                && app.active_call.as_ref().is_none_or(|c| c.minimized);
            let view_sb_wheel = cx.entity();
            div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_hidden()
                .child(
                    div()
                        .id("sidebar-conv-scroll")
                        .flex()
                        .flex_col()
                        .size_full()
                        .overflow_y_scroll()
                        .track_scroll(&app.sidebar_scroll)
                        .child(
                            div()
                                .relative()
                                .flex()
                                .flex_col()
                                .w_full()
                                .gap(px(LIST_GAP))
                                // Gliding Material 3 Expressive spring selection pill behind chat rows
                                .when(pill_alpha > 0.005 && !filtered_ids.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .absolute()
                                            .left(px(pill_inset_x))
                                            .right(px(pill_inset_x))
                                            .top(px(pill_top))
                                            .h(px(pill_h))
                                            .rounded(px(pill_radius))
                                            .bg(
                                                color(ColorRole::SECONDARY_CONTAINER)
                                                    .opacity(pill_alpha),
                                            ),
                                    )
                                })
                                .when(filtered_ids.is_empty(), |d| {
                                    d.child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .items_center()
                                            .justify_center()
                                            .py(px(36.0))
                                            .gap(px(6.0))
                                            .child(
                                                gpui_kit_material::icons::Icon::from(Symbol::FORUM)
                                                    .size(px(28.0))
                                                    .color(
                                                        color(ColorRole::ON_SURFACE_VARIANT)
                                                            .opacity(0.6),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(13.0))
                                                    .text_color(color(
                                                        ColorRole::ON_SURFACE_VARIANT,
                                                    ))
                                                    .child("No matching conversations"),
                                            ),
                                    )
                                })
                                .when(!pinned_ids.is_empty(), |d| {
                                    d.child(section_header("PINNED")).children(
                                        pinned_ids
                                            .into_iter()
                                            .map(|cid| render_conv_row(app, cid, window, cx)),
                                    )
                                })
                                .when(!recent_ids.is_empty(), |d| {
                                    d.child(section_header("RECENT")).children(
                                        recent_ids
                                            .into_iter()
                                            .map(|cid| render_conv_row(app, cid, window, cx)),
                                    )
                                }),
                        ),
                )
                .child(
                    div().absolute().inset_0().child(
                        canvas(
                            |_, _, _| {},
                            move |bounds, _, window, _| {
                                if !sidebar_wheel_allowed {
                                    return;
                                }
                                let vw = view_sb_wheel.clone();
                                window.on_mouse_event(
                                    move |event: &ScrollEvent, phase, window, cx| {
                                        if phase == DispatchPhase::Capture
                                            && bounds.contains(&event.position)
                                        {
                                            cx.stop_propagation();
                                            vw.update(cx, |this, cx| {
                                                this.enqueue_sidebar_scroll(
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

fn section_header(label: &'static str) -> Div {
    div()
        .relative()
        .flex()
        .items_end()
        .flex_shrink_0()
        .h(px(24.0))
        .px(px(10.0))
        .pb(px(3.0))
        .text_size(px(10.5))
        .font_weight(FontWeight::BOLD)
        .text_color(color(ColorRole::ON_SURFACE_VARIANT).opacity(0.8))
        .child(label)
}

/// `bidi::prior_of` a chat of the list, worked out again only when it gets a message.
fn chat_prior(app: &HushpeerApp, conv: &hushpeer_core::Conversation) -> f32 {
    use crate::layout_cache::{LayoutCache, hasher};
    use std::hash::{Hash, Hasher};
    thread_local! {
        static PRIORS: std::cell::RefCell<LayoutCache<f32>> = std::cell::RefCell::new(LayoutCache::new(512));
    }
    let mut h = hasher();
    (conv.id, conv.messages.len(), conv.last_message().map(|m| m.id)).hash(&mut h);
    let key = h.finish();
    if let Some(prior) = PRIORS.with(|c| c.borrow_mut().get(key)) {
        return prior;
    }
    let prior = crate::bidi::prior_of(&app.store, conv);
    PRIORS.with(|c| c.borrow_mut().insert(key, prior));
    prior
}

fn render_conv_row(
    app: &HushpeerApp,
    cid: ConvId,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let conv = app.store.conv(cid).expect("valid cid");
    let selected = app.active_conv == cid;
    let ctx_active = app.chat_context_menu.is_some_and(|(id, _)| id == cid);
    let is_group = conv.is_group();

    let sel_morph = motion::token_value(
        ("conv-sel-morph", cid.0),
        if selected { 1.0 } else { 0.0 },
        MotionToken::FastSpatial,
        window,
        cx,
    )
    .clamp(0.0, 1.15);
    let sel_fade = motion::token_value(
        ("conv-sel-fade", cid.0),
        if selected { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);

    let (online, dm_slot) = match &conv.kind {
        ConvKind::Direct { peer, .. } => {
            let u = app.store.user(*peer);
            (u.is_some_and(|u| u.online), u.map_or(0, |u| u.tone_slot))
        }
        ConvKind::Group { .. } => (false, 1),
    };

    let group_members: Vec<(String, u8)> = match &conv.kind {
        ConvKind::Group { members, .. } => members
            .iter()
            .filter(|(uid, _)| *uid != app.store.me)
            .take(3)
            .filter_map(|(uid, _)| app.store.user(*uid).map(|u| (u.initials.clone(), u.tone_slot)))
            .collect(),
        ConvKind::Direct { .. } => Vec::new(),
    };

    let (subtitle, time_label) = if let Some(last) = conv.last_message() {
        let raw = app.store.arena.get(last.text_span());
        let sender = if last.kind() == hushpeer_core::MsgKind::SystemEvent {
            // "You left the group" says who.
            None
        } else if last.is_outgoing() {
            Some("You")
        } else if is_group {
            app.store.user(last.sender_id()).map(|u| hushpeer_core::bidi_labels::first_name(&u.name))
        } else {
            None
        };
        // As its bubble in that chat, not as a message of the chat on screen.
        let prior = (conv.id != app.active_conv).then(|| chat_prior(app, conv));
        (
            crate::bidi::preview_in(last.kind(), raw, sender, prior),
            format_short_time(last.timestamp_sec),
        )
    } else {
        ("No messages yet".to_string(), "".to_string())
    };

    let unread = conv.unread_count;
    let muted = conv.is_effectively_muted();
    let is_blocked = conv.is_blocked;
    let is_left = conv.is_left;
    let initials = hushpeer_core::model::make_initials(&conv.title);
    let title: SharedString = conv.title.clone().into();

    let row_bg = blend(
        blend(
            color(ColorRole::SURFACE_CONTAINER_LOW),
            color(ColorRole::SURFACE_CONTAINER),
            0.4,
        ),
        color(ColorRole::SECONDARY_CONTAINER),
        sel_fade,
    );
    let title_fg = blend(
        color(ColorRole::ON_SURFACE),
        color(ColorRole::ON_SECONDARY_CONTAINER),
        sel_fade,
    );
    let sub_fg = blend(
        color(ColorRole::ON_SURFACE_VARIANT),
        color(ColorRole::ON_SECONDARY_CONTAINER).opacity(0.85),
        sel_fade,
    );

    let rid = ("conv-row", cid.0);
    let (row_im, row_im_state) = frame_pace::sample_interactive(rid, window, cx);
    let ctx_ring = motion::token_value(
        ("conv-ctx-ring", cid.0),
        if ctx_active { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);
    let row_radius = row_im.morph_radius((18.0 + 8.0 * sel_morph).clamp(18.0, 26.0), 14.0);
    let hover_alpha = row_im.state_layer_alpha() * (1.0 - sel_fade * 0.55);
    let mute_medallion_bg = blend(
        color(ColorRole::TERTIARY_CONTAINER),
        color(ColorRole::PRIMARY_CONTAINER),
        0.32,
    );

    frame_pace::bind_interactive(
        div()
            .id(rid)
            .relative()
            .flex()
            .items_center()
            .flex_shrink_0()
            .w_full()
            .h(px(64.0))
            .gap(px(12.0))
            .px(px(11.0))
            .rounded(px(row_radius))
            .bg(color(ColorRole::ON_SURFACE).opacity(hover_alpha))
            .border_1()
            .border_color(color(ColorRole::PRIMARY).opacity(0.6 * ctx_ring))
            .cursor_pointer(),
        row_im_state,
    )
    .on_click(cx.listener(move |this, _, window, cx| {
        this.select_conversation(cid, window, cx);
    }))
        .on_mouse_down(
            MouseButton::Right,
            cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                cx.stop_propagation();
                this.open_chat_context_menu(cid, e.position, cx);
            }),
        )
        // Avatar or 2x2 Group Collage + Sculpted Muted Medallion + Online Dot
        .child(
            div()
                .relative()
                .flex_shrink_0()
                .child(if is_group {
                    render_group_sidebar_avatar(cid.0, &group_members, row_bg).into_any_element()
                } else {
                    render_tonal_avatar(("av-d", cid.0), initials, dm_slot, 44.0, None)
                        .into_any_element()
                })
                // Cool M3E cutout muted indicator medallion at top-right of avatar
                .when(muted, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(-3.5))
                            .right(px(-3.5))
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(21.0))
                            .rounded_full()
                            .bg(mute_medallion_bg)
                            .border_2()
                            .border_color(row_bg)
                            .child(
                                gpui_kit_material::icons::Icon::from(Symbol::NOTIFICATIONS_OFF)
                                    .size(px(11.5))
                                    .color(color(ColorRole::ON_TERTIARY_CONTAINER)),
                            ),
                    )
                })
                .when(online && !is_blocked, |d| {
                    d.child(
                        div()
                            .absolute()
                            .bottom(px(0.0))
                            .right(px(0.0))
                            .size(px(12.0))
                            .rounded_full()
                            .border_2()
                            .border_color(row_bg)
                            .bg(color(ColorRole::SUCCESS)),
                    )
                }),
        )
        // Title + Muted Badge + Timestamp / Preview + Unread Pill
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
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(14.5))
                                .font_weight(if selected || (unread > 0 && !muted) {
                                    FontWeight::BOLD
                                } else {
                                    FontWeight::SEMIBOLD
                                })
                                .text_color(title_fg)
                                .child(crate::render_name(&title)),
                        )
                        .when(!time_label.is_empty(), |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .text_size(px(11.0))
                                    .font_weight(if selected || (unread > 0 && !muted) {
                                        FontWeight::BOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(if selected || (unread > 0 && !muted) {
                                        color(ColorRole::PRIMARY)
                                    } else {
                                        sub_fg
                                    })
                                    .child(time_label),
                            )
                        }),
                )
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
                                .text_size(px(12.5))
                                .text_color(sub_fg)
                                .child(crate::render_preview(subtitle)),
                        )
                        .when(is_blocked, |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded_full()
                                    .bg(color(ColorRole::ERROR_CONTAINER))
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(color(ColorRole::ON_ERROR_CONTAINER))
                                    .child("Blocked"),
                            )
                        })
                        .when(!is_blocked && is_left, |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(6.0))
                                    .py(px(1.5))
                                    .rounded_full()
                                    .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                                    .text_size(px(9.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                    .child("Left"),
                            )
                        })
                        .when(unread > 0 && !is_blocked && !is_left, |d| {
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(7.0))
                                    .py(px(1.5))
                                    .rounded_full()
                                    .bg(if muted {
                                        color(ColorRole::SURFACE_CONTAINER_HIGHEST)
                                    } else {
                                        color(ColorRole::PRIMARY)
                                    })
                                    .when(muted, |pill| {
                                        pill.border_1()
                                            .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.45))
                                    })
                                    .text_size(px(11.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(if muted {
                                        color(ColorRole::ON_SURFACE_VARIANT)
                                    } else {
                                        color(ColorRole::ON_PRIMARY)
                                    })
                                    .child(format!("{unread}")),
                            )
                        }),
                ),
        )
        .into_any_element()
}

/// Floating Right-Click M3 Expressive Chat Context Menu:
/// - Read all
/// - Pin / Unpin chat
/// - Mute chat (with expandable 4h / 1 day / 6 months / Forever + Unmute options)
/// - Clear chat
/// - Delete chat
pub fn render_chat_context_menu_overlay(
    app: &HushpeerApp,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> Option<AnyElement> {
    let ctx_t = motion::token_value(
        "chat-ctx-menu-t",
        if app.chat_context_menu.is_some() {
            1.0
        } else {
            0.0
        },
        MotionToken::FastSpatial,
        window,
        cx,
    );
    let ctx_alpha = motion::token_value(
        "chat-ctx-menu-a",
        if app.chat_context_menu.is_some() {
            1.0
        } else {
            0.0
        },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);

    let (cid, pos) = app.chat_context_menu.or_else(|| {
        if ctx_t > 0.015 {
            app.last_chat_context_menu
        } else {
            None
        }
    })?;
    if ctx_t <= 0.015 {
        return None;
    }

    let conv = app.store.conv(cid)?;
    let title = conv.title.clone();
    let is_group = conv.is_group();
    let is_pinned = conv.is_pinned_conv;
    let is_muted = conv.is_effectively_muted();
    let active_mute_dur = if is_muted {
        Some(conv.mute_duration.unwrap_or(MuteDuration::Forever))
    } else {
        None
    };
    let mute_short = conv.mute_badge_short();
    let unread = conv.unread_count;
    let mute_expanded = app.chat_context_mute_expanded;

    let menu_w = 252.0_f32;
    let est_h = if mute_expanded {
        if is_muted { 418.0_f32 } else { 378.0_f32 }
    } else {
        292.0_f32
    };
    let max_x = (app.last_viewport_w - menu_w - 12.0).max(12.0);
    let max_y = (app.last_viewport_h - est_h - 12.0).max(46.0);
    let left_x = f32::from(pos.x).clamp(12.0, max_x);
    let top_y = f32::from(pos.y).clamp(46.0, max_y);
    let rise = ((1.0 - ctx_t) * 10.0).clamp(-4.0, 14.0);

    let done_all_sym = Symbol::named("done_all").unwrap_or(Symbol::CHECK);
    let clear_sym = Symbol::named("cleaning_services").unwrap_or(Symbol::DELETE);
    let chevron_sym = if mute_expanded {
        Symbol::KEYBOARD_ARROW_DOWN
    } else {
        Symbol::named("chevron_right").unwrap_or(Symbol::KEYBOARD_ARROW_DOWN)
    };
    let unmute_sym = Symbol::named("notifications_active").unwrap_or(Symbol::NOTIFICATIONS_OFF);

    let unread_hint: Option<String> = if unread > 0 {
        Some(format!("{unread}"))
    } else {
        None
    };

    Some(
        div()
            .id("chat-ctx-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, _, cx| {
                    this.close_chat_context_menu(cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, _, _, cx| {
                    this.close_chat_context_menu(cx);
                }),
            )
            .child(
                div()
                    .id("chat-ctx-card")
                    .occlude()
                    .absolute()
                    .left(px(left_x))
                    .top(px(top_y + rise))
                    .w(px(menu_w))
                    .opacity(ctx_alpha)
                    .flex()
                    .flex_col()
                    .p(px(8.0))
                    .gap(px(3.0))
                    .rounded(px(24.0))
                    .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                    .border_1()
                    .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.6))
                    .shadow(elevation::level(4))
                    .on_scroll(|_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_mouse_down(MouseButton::Right, |_, _, cx| cx.stop_propagation())
                    // Header identifying target chat
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .px(px(10.0))
                            .pt(px(4.0))
                            .pb(px(7.0))
                            .border_b_1()
                            .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.32))
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(color(ColorRole::ON_SURFACE))
                                    .child(crate::render_name(&title)),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(7.0))
                                    .py(px(1.5))
                                    .rounded_full()
                                    .bg(color(ColorRole::SURFACE_CONTAINER))
                                    .text_size(px(10.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                    .child(if is_group { "Group" } else { "Direct" }),
                            ),
                    )
                    // 1. Read all
                    .child(
                        chat_ctx_item(
                            "chat-ctx-read-all",
                            done_all_sym,
                            "Read all",
                            unread_hint,
                            None,
                            false,
                            window,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            if unread > 0 {
                                this.mark_conv_read(cid, cx);
                            } else {
                                this.mark_all_chats_read(cx);
                            }
                        })),
                    )
                    // 2. Pin / Unpin
                    .child(
                        chat_ctx_item(
                            "chat-ctx-pin",
                            Symbol::KEEP,
                            if is_pinned { "Unpin chat" } else { "Pin chat" },
                            None,
                            None,
                            false,
                            window,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.toggle_conv_pin(cid, cx);
                        })),
                    )
                    // 3. Mute chat (expandable with 4h / 1 day / 6 months / Forever + Unmute)
                    .child(
                        chat_ctx_item(
                            "chat-ctx-mute",
                            Symbol::NOTIFICATIONS_OFF,
                            "Mute chat",
                            mute_short.map(str::to_string),
                            Some(chevron_sym),
                            false,
                            window,
                            cx,
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.chat_context_mute_expanded = !this.chat_context_mute_expanded;
                            cx.notify();
                        })),
                    )
                    .when(mute_expanded, |card| {
                        card.child(
                            div()
                                .flex()
                                .flex_col()
                                .w_full()
                                .p(px(7.0))
                                .my(px(2.0))
                                .gap(px(6.0))
                                .rounded(px(16.0))
                                .bg(color(ColorRole::SURFACE_CONTAINER))
                                .border_1()
                                .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.35))
                                .child(
                                    div()
                                        .grid()
                                        .grid_cols(2)
                                        .w_full()
                                        .gap(px(5.0))
                                        .children(MuteDuration::ALL.into_iter().map(|dur| {
                                            let sel = active_mute_dur == Some(dur);
                                            let label = match dur {
                                                MuteDuration::Hours4 => "4h",
                                                MuteDuration::Day1 => "1 day",
                                                MuteDuration::Months6 => "6 months",
                                                MuteDuration::Forever => "Forever",
                                            };
                                            let did = ("ctx-mute-dur", dur.to_bits() as u32);
                                            let (im, im_state) =
                                                frame_pace::sample_interactive(did, window, cx);
                                            let (_, sel_e) =
                                                frame_pace::sample_selected(did, sel, window, cx);
                                            let base_bg = blend(
                                                color(ColorRole::SURFACE_CONTAINER_HIGH),
                                                color(ColorRole::PRIMARY),
                                                sel_e,
                                            );
                                            let pill_bg = blend(
                                                base_bg,
                                                if sel {
                                                    color(ColorRole::ON_PRIMARY)
                                                } else {
                                                    color(ColorRole::SECONDARY_CONTAINER)
                                                },
                                                if sel {
                                                    im.state_layer_alpha()
                                                } else {
                                                    im.blend_factor()
                                                },
                                            );
                                            let fg = blend(
                                                color(ColorRole::ON_SURFACE),
                                                color(ColorRole::ON_PRIMARY),
                                                sel_e,
                                            );
                                            frame_pace::bind_interactive(
                                                div()
                                                    .id(did)
                                                    .flex()
                                                    .items_center()
                                                    .justify_center()
                                                    .gap(px(4.0))
                                                    .py(px(6.0))
                                                    .px(px(8.0))
                                                    .rounded(px(im.morph_radius(14.0, 8.0)))
                                                    .cursor_pointer()
                                                    .bg(pill_bg)
                                                    .text_size(px(11.5))
                                                    .font_weight(if sel {
                                                        FontWeight::BOLD
                                                    } else {
                                                        FontWeight::SEMIBOLD
                                                    })
                                                    .text_color(fg)
                                                    .child(label),
                                                im_state,
                                            )
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                this.set_conv_mute(cid, Some(dur), cx);
                                            }))
                                        })),
                                )
                                .when(is_muted, |sub| {
                                    let (um_im, um_state) = frame_pace::sample_interactive(
                                        "ctx-mute-unmute",
                                        window,
                                        cx,
                                    );
                                    let um_bg = blend(
                                        color(ColorRole::SECONDARY_CONTAINER),
                                        color(ColorRole::PRIMARY_CONTAINER),
                                        um_im.blend_factor(),
                                    );
                                    sub.child(
                                        frame_pace::bind_interactive(
                                            div()
                                                .id("ctx-mute-unmute")
                                                .flex()
                                                .items_center()
                                                .justify_center()
                                                .gap(px(6.0))
                                                .w_full()
                                                .py(px(6.0))
                                                .rounded(px(um_im.morph_radius(14.0, 8.0)))
                                                .bg(um_bg)
                                                .cursor_pointer()
                                                .child(
                                                    gpui_kit_material::icons::Icon::from(
                                                        unmute_sym,
                                                    )
                                                    .size(px(14.0))
                                                    .color(color(
                                                        ColorRole::ON_SECONDARY_CONTAINER,
                                                    )),
                                                )
                                                .child(
                                                    div()
                                                        .text_size(px(11.5))
                                                        .font_weight(FontWeight::BOLD)
                                                        .text_color(color(
                                                            ColorRole::ON_SECONDARY_CONTAINER,
                                                        ))
                                                        .child("Unmute notifications"),
                                                ),
                                            um_state,
                                        )
                                        .on_click(cx.listener(move |this, _, _, cx| {
                                            this.set_conv_mute(cid, None, cx);
                                        })),
                                    )
                                }),
                        )
                    })
                    .child(
                        div()
                            .w_full()
                            .h(px(1.0))
                            .my(px(3.0))
                            .bg(color(ColorRole::OUTLINE_VARIANT).opacity(0.42)),
                    )
                    // 4. Clear chat
                    .child(
                        chat_ctx_item(
                            "chat-ctx-clear",
                            clear_sym,
                            "Clear chat",
                            None,
                            None,
                            false,
                            window,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.clear_chat(cid, cx);
                        })),
                    )
                    // 5. Delete chat
                    .child(
                        chat_ctx_item(
                            "chat-ctx-delete",
                            Symbol::DELETE,
                            "Delete chat",
                            None,
                            None,
                            true,
                            window,
                            cx,
                        )
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.delete_chat(cid, window, cx);
                        })),
                    ),
            )
            .into_any_element(),
    )
}

fn chat_ctx_item(
    id: impl Into<ElementId> + Clone,
    symbol: Symbol,
    label: &'static str,
    pill: Option<String>,
    trailing_icon: Option<Symbol>,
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
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.0))
                    .when_some(pill, |d, txt| {
                        d.child(
                            div()
                                .px(px(7.5))
                                .py(px(1.5))
                                .rounded_full()
                                .bg(color(ColorRole::TERTIARY_CONTAINER))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(color(ColorRole::ON_TERTIARY_CONTAINER))
                                .child(txt),
                        )
                    })
                    .when_some(trailing_icon, |d, sym| {
                        d.child(
                            gpui_kit_material::icons::Icon::from(sym)
                                .size(px(18.0))
                                .color(color(ColorRole::ON_SURFACE_VARIANT)),
                        )
                    }),
            ),
        im_state,
    )
}

pub fn format_short_time(ts_sec: u32) -> String {
    let mins_in_day = (ts_sec % 86_400) / 60;
    let h = mins_in_day / 60;
    let m = mins_in_day % 60;
    format!("{h:02}:{m:02}")
}
