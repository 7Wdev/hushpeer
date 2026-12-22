//! Full-page Material 3 Expressive Settings view (replacing the modal popup).
//!
//! - Desktop: 2-pane layout beside the NavigationRail (left profile + springy category rail,
//!   right centered scrollable detail surface with live theme chat preview & `PrecisionScrollbar`).
//! - Compact: single-column page with top Back bar, pill category switcher, and scrollable body.

use crate::app::{HushpeerApp, VOICE_PLAYBACK_SPEEDS, voice_speed_label};
use crate::avatar::render_tonal_avatar;
use crate::frame_pace;
use crate::scrollbar::PrecisionScrollbar;
use crate::theme_state::{
    FEATURED_WORLDS, ThemeController, human_theme_name, scheme_preview_swatches,
};
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::color::themes::{Contrast, ThemeMode};
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::motion::{self, MotionToken};
use gpui_kit_material::prelude::*;
use gpui_kit_material::theme::{blend, color};
use gpui_kit_material::tokens::elevation;
use hushpeer_core::bidi_labels::{embed_name, embed_words};
use hushpeer_core::{ComposerFxMode, ScriptKind};

const SETTINGS_CATS: [(&str, &str, &str); 5] = [
    ("appearance", "Appearance", "Themes, dark mode & contrast"),
    ("chat", "Chats & Media", "Voice speed, text styles & replies"),
    ("account", "Profile & Account", "Your profile, handle & encryption"),
    ("privacy", "Notifications & Privacy", "Alerts, receipts & muted chats"),
    ("about", "Storage & About", "Local storage & about Hushpeer"),
];

const CAT_ROW_H: f32 = 58.0;
const CAT_ROW_GAP: f32 = 4.0;

pub fn render_settings_page(
    app: &mut HushpeerApp,
    compact: bool,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    app.step_settings_smooth_scroll(window, cx);

    let active_tab = app.settings_tab.clone();
    let active_idx = SETTINGS_CATS
        .iter()
        .position(|(id, _, _)| *id == active_tab.as_ref())
        .unwrap_or(0);

    let smooth_cat_idx = motion::token_value(
        "settings-cat-pill-idx",
        active_idx as f32,
        MotionToken::FastSpatial,
        window,
        cx,
    );
    let smooth_mode = motion::token_value(
        "settings-mode-pos",
        if app.theme.mode == ThemeMode::Dark {
            1.0
        } else {
            0.0
        },
        MotionToken::FastSpatial,
        window,
        cx,
    );
    let contrast_idx = match app.theme.contrast {
        Contrast::Standard => 0.0,
        Contrast::Medium => 1.0,
        Contrast::High => 2.0,
    };
    let smooth_contrast = motion::token_value(
        "settings-contrast-pos",
        contrast_idx,
        MotionToken::FastSpatial,
        window,
        cx,
    );
    let smooth_voice_speed = motion::token_value(
        "settings-voice-speed-pos",
        (app.voice_playback_speed_idx % VOICE_PLAYBACK_SPEEDS.len()) as f32,
        MotionToken::FastSpatial,
        window,
        cx,
    );

    let me_user = app.store.user(app.store.me);
    let me_handle = me_user.map_or("@alex".to_string(), |u| u.handle.clone());
    let me_initials = me_user.map_or("AX".to_string(), |u| u.initials.clone());
    let me_status = me_user.map_or("Listening to lo-fi ☕".to_string(), |u| u.status_text.clone());

    let palette_sym = Symbol::named("palette").unwrap_or(Symbol::AUTO_AWESOME);
    let notif_sym = Symbol::named("notifications").unwrap_or(Symbol::INFO);
    let lock_sym = Symbol::named("lock").unwrap_or(Symbol::CHECK);
    let light_sym = Symbol::named("light_mode").unwrap_or(Symbol::AUTO_AWESOME);
    let dark_sym = Symbol::named("dark_mode").unwrap_or(Symbol::AUTO_AWESOME);
    let back_sym = Symbol::named("arrow_back").unwrap_or(Symbol::CLOSE);

    let cat_icon = |id: &str| match id {
        "appearance" => palette_sym,
        "chat" => Symbol::FORUM,
        "account" => Symbol::PERSON,
        "privacy" => notif_sym,
        _ => Symbol::INFO,
    };

    let (page_title, page_subtitle) = match active_tab.as_ref() {
        "chat" => (
            "Chats & Media",
            "Tune voice playback speed, default text styles, and conversation behavior.",
        ),
        "account" => (
            "Profile & Account",
            "Manage how friends see you across chats, calls, and groups.",
        ),
        "privacy" => (
            "Notifications & Privacy",
            "Control sounds, read receipts, typing status, and muted or blocked chats.",
        ),
        "about" => (
            "Storage & About",
            "Overview of your local chat storage and Hushpeer version details.",
        ),
        _ => (
            "Appearance",
            "Switch light or dark mode, fine-tune contrast, and explore all 20 color themes.",
        ),
    };

    let detail_content: AnyElement = match active_tab.as_ref() {
        "chat" => render_chat_section(app, smooth_voice_speed, window, cx),
        "account" => render_account_section(app, &me_handle, &me_initials, &me_status, lock_sym),
        "privacy" => render_privacy_section(app, window, cx),
        "about" => render_about_section(app),
        _ => render_appearance_section(
            app,
            smooth_mode,
            smooth_contrast,
            light_sym,
            dark_sym,
            window,
            cx,
        ),
    };

    let tab_eff = motion::curve(MotionToken::FastEffects);
    let detail_scroll_view = {
        let view_wheel = cx.entity();
        let view_sb_cancel = cx.entity();
        let thumb_idle = color(ColorRole::ON_SURFACE_VARIANT).opacity(0.32);
        let thumb_hover = color(ColorRole::ON_SURFACE_VARIANT).opacity(0.62);
        let thumb_active = color(ColorRole::PRIMARY).opacity(0.88);
        let track_hover = color(ColorRole::SURFACE_CONTAINER_HIGH).opacity(0.45);

        div()
            .relative()
            .flex_1()
            .min_h_0()
            .w_full()
            .overflow_hidden()
            .child(
                div()
                    .id("settings-page-scroll")
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&app.settings_scroll)
                    .child(
                        div()
                            .w_full()
                            .flex()
                            .justify_center()
                            .px(px(if compact { 16.0 } else { 32.0 }))
                            .pt(px(if compact { 14.0 } else { 26.0 }))
                            .pb(px(36.0))
                            .child(
                                div()
                                    .w_full()
                                    .max_w(px(740.0))
                                    .flex()
                                    .flex_col()
                                    .gap(px(18.0))
                                    .child(
                                        div()
                                            .flex()
                                            .flex_col()
                                            .gap(px(4.0))
                                            .child(
                                                div()
                                                    .font_family(crate::brand_font_family())
                                                    .text_size(px(if compact { 22.0 } else { 26.0 }))
                                                    .font_weight(FontWeight::EXTRA_BOLD)
                                                    .text_color(color(ColorRole::ON_SURFACE))
                                                    .child(page_title),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(13.0))
                                                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                                    .child(page_subtitle),
                                            ),
                                    )
                                    .child(detail_content)
                                    .with_animation(
                                        ("settings-page-body", active_idx as u64),
                                        Animation::new(tab_eff.duration())
                                            .with_easing(tab_eff.ease()),
                                        |el, p| el.opacity((0.55 + 0.45 * p).clamp(0.0, 1.0)),
                                    ),
                            ),
                    ),
            )
            // Smooth display-Hz wheel scrolling on the Settings detail pane
            .child(
                div().absolute().inset_0().child(
                    canvas(
                        |_, _, _| {},
                        move |bounds, _, window, _| {
                            let vw = view_wheel.clone();
                            window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
                                if phase == DispatchPhase::Capture
                                    && bounds.contains(&event.position)
                                {
                                    cx.stop_propagation();
                                    vw.update(cx, |this, cx| {
                                        this.enqueue_settings_scroll(event.delta, window, cx);
                                    });
                                }
                            });
                        },
                    )
                    .size_full(),
                ),
            )
            .child(
                div().absolute().inset_0().child(
                    PrecisionScrollbar::handle("settings-page-scrollbar", &app.settings_scroll)
                        .track_width(13.0)
                        .thumb_widths(5.0, 7.5)
                        .min_thumb_len(40.0)
                        .vertical_insets(16.0, 16.0)
                        .right_margin(3.0)
                        .always_visible(true)
                        .colors(thumb_idle, thumb_hover, thumb_active, track_hover)
                        .on_interact(move |_, cx| {
                            view_sb_cancel.update(cx, |this, _| {
                                this.settings_smooth_scroll.cancel();
                            });
                        }),
                ),
            )
    };

    if compact {
        return div()
            .flex()
            .flex_col()
            .size_full()
            .min_h_0()
            .bg(color(ColorRole::SURFACE))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .px(px(14.0))
                    .pt(px(12.0))
                    .pb(px(10.0))
                    .bg(color(ColorRole::SURFACE_CONTAINER_LOW))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.0))
                            .child(
                                IconButton::new("settings-compact-back", back_sym, "Back to chats")
                                    .variant(IconButtonVariant::Standard)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.settings_dialog_open = false;
                                        cx.notify();
                                    })),
                            )
                            .child(
                                div()
                                    .font_family(crate::brand_font_family())
                                    .text_size(px(21.0))
                                    .font_weight(FontWeight::EXTRA_BOLD)
                                    .text_color(color(ColorRole::ON_SURFACE))
                                    .child("Settings"),
                            ),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(6.0))
                    .px(px(14.0))
                    .py(px(10.0))
                    .bg(color(ColorRole::SURFACE_CONTAINER_LOW))
                    .border_b_1()
                    .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.3))
                    .children(SETTINGS_CATS.into_iter().enumerate().map(|(ci, (id, label, _))| {
                        let active = active_tab.as_ref() == id;
                        let cid = ("set-mob-cat", ci);
                        let (im, im_state) = frame_pace::sample_interactive(cid, window, cx);
                        let (_, sel_e) = frame_pace::sample_selected(cid, active, window, cx);
                        let base_bg = blend(
                            color(ColorRole::SURFACE_CONTAINER_HIGH),
                            color(ColorRole::SECONDARY_CONTAINER),
                            sel_e,
                        );
                        let pill_bg = blend(base_bg, color(ColorRole::ON_SURFACE), im.state_layer_alpha());
                        let ic_fg = blend(
                            color(ColorRole::ON_SURFACE_VARIANT),
                            color(ColorRole::ON_SECONDARY_CONTAINER),
                            sel_e,
                        );
                        let tx_fg = blend(
                            color(ColorRole::ON_SURFACE),
                            color(ColorRole::ON_SECONDARY_CONTAINER),
                            sel_e,
                        );
                        frame_pace::bind_interactive(
                            div()
                                .id(cid)
                                .flex()
                                .items_center()
                                .gap(px(6.0))
                                .px(px(12.0))
                                .py(px(6.0))
                                .rounded(px(im.morph_radius(16.0, 9.0)))
                                .cursor_pointer()
                                .bg(pill_bg)
                                .child(
                                    gpui_kit_material::icons::Icon::from(cat_icon(id))
                                        .size(px(15.0))
                                        .color(ic_fg),
                                )
                                .child(
                                    div()
                                        .text_size(px(12.0))
                                        .font_weight(if active {
                                            FontWeight::BOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(tx_fg)
                                        .child(label),
                                ),
                            im_state,
                        )
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.settings_tab = id.into();
                            this.settings_smooth_scroll.cancel();
                            this.settings_scroll.set_offset(point(px(0.0), px(0.0)));
                            cx.notify();
                        }))
                    })),
            )
            .child(detail_scroll_view)
            .into_any_element();
    }

    // Desktop 2-pane Settings Page
    let pill_top = (smooth_cat_idx * (CAT_ROW_H + CAT_ROW_GAP)).max(0.0);

    let left_nav_pane = div()
        .flex_shrink_0()
        .w(px(292.0))
        .h_full()
        .min_h_0()
        .rounded(px(26.0))
        .bg(color(ColorRole::SURFACE_CONTAINER_LOW))
        .p(px(16.0))
        .flex()
        .flex_col()
        .gap(px(14.0))
        // Header + Back to chats pill
        .child(
            div()
                .flex()
                .items_center()
                .justify_between()
                .px(px(4.0))
                .child(
                    div()
                        .font_family(crate::brand_font_family())
                        .text_size(px(24.0))
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .text_color(color(ColorRole::ON_SURFACE))
                        .child("Settings"),
                )
                .child({
                    let (back_im, back_state) =
                        frame_pace::sample_interactive("settings-back-chats", window, cx);
                    let back_bg = blend(
                        color(ColorRole::SURFACE_CONTAINER_HIGH),
                        color(ColorRole::SURFACE_CONTAINER_HIGHEST),
                        back_im.blend_factor(),
                    );
                    frame_pace::bind_interactive(
                        div()
                            .id("settings-back-chats")
                            .flex()
                            .items_center()
                            .gap(px(5.0))
                            .px(px(11.0))
                            .py(px(6.0))
                            .rounded(px(back_im.morph_radius(16.0, 9.0)))
                            .bg(back_bg)
                            .cursor_pointer()
                            .child(
                                gpui_kit_material::icons::Icon::from(back_sym)
                                    .size(px(14.5))
                                    .color(color(ColorRole::ON_SURFACE)),
                            )
                            .child(
                                div()
                                    .text_size(px(11.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(color(ColorRole::ON_SURFACE))
                                    .child("Chats"),
                            ),
                        back_state,
                    )
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.settings_dialog_open = false;
                        cx.notify();
                    }))
                }),
        )
        // Profile summary hero card
        .child({
            let (prof_im, prof_state) =
                frame_pace::sample_interactive("settings-profile-summary", window, cx);
            let prof_bg = blend(
                color(ColorRole::SURFACE_CONTAINER_HIGH),
                color(ColorRole::SURFACE_CONTAINER_HIGHEST),
                prof_im.blend_factor(),
            );
            frame_pace::bind_interactive(
                div()
                    .id("settings-profile-summary")
                    .flex()
                    .items_center()
                    .gap(px(12.0))
                    .p(px(12.0))
                    .rounded(px(prof_im.morph_radius(20.0, 13.0)))
                    .bg(prof_bg)
                    .cursor_pointer()
                    .child(
                        div()
                            .relative()
                            .flex_shrink_0()
                            .child(render_tonal_avatar("set-rail-me", me_initials, 0, 48.0, None))
                            .child(
                                div()
                                    .absolute()
                                    .right(px(0.0))
                                    .bottom(px(0.0))
                                    .size(px(13.0))
                                    .rounded_full()
                                    .bg(rgb(0x46d18a))
                                    .border_2()
                                    .border_color(prof_bg),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .flex_1()
                            .gap(px(1.5))
                            .child(
                                div()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(color(ColorRole::ON_SURFACE))
                                    .child("Alex Rivera"),
                            )
                            .child(
                                div()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(11.5))
                                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                    .child(crate::render_label(&format!("{} · {}", embed_name(&me_handle), embed_words(&me_status)))),
                            ),
                    ),
                prof_state,
            )
            .on_click(cx.listener(|this, _, _, cx| {
                this.settings_tab = "account".into();
                this.settings_smooth_scroll.cancel();
                this.settings_scroll.set_offset(point(px(0.0), px(0.0)));
                cx.notify();
            }))
        })
        // Expressive category rail with springy sliding pill indicator
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .w_full()
                .gap(px(CAT_ROW_GAP))
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .right_0()
                        .top(px(pill_top))
                        .h(px(CAT_ROW_H))
                        .rounded(px(18.0))
                        .bg(color(ColorRole::SECONDARY_CONTAINER)),
                )
                .children(SETTINGS_CATS.into_iter().enumerate().map(|(ci, (id, title, sub))| {
                    let active = active_tab.as_ref() == id;
                    let cid = ("set-cat", ci);
                    let (im, im_state) = frame_pace::sample_interactive(cid, window, cx);
                    let (_, sel_e) = frame_pace::sample_selected(cid, active, window, cx);
                    let icon_bg = blend(
                        color(ColorRole::SURFACE_CONTAINER_HIGH),
                        color(ColorRole::PRIMARY),
                        sel_e,
                    );
                    let icon_fg = blend(
                        color(ColorRole::ON_SURFACE_VARIANT),
                        color(ColorRole::ON_PRIMARY),
                        sel_e,
                    );
                    let title_fg = blend(
                        color(ColorRole::ON_SURFACE),
                        color(ColorRole::ON_SECONDARY_CONTAINER),
                        sel_e,
                    );
                    let sub_fg = blend(
                        color(ColorRole::ON_SURFACE_VARIANT),
                        color(ColorRole::ON_SECONDARY_CONTAINER).opacity(0.78),
                        sel_e,
                    );
                    let hover_alpha = im.state_layer_alpha() * (1.0 - sel_e * 0.45);
                    frame_pace::bind_interactive(
                        div()
                            .id(cid)
                            .relative()
                            .flex()
                            .items_center()
                            .gap(px(12.0))
                            .w_full()
                            .h(px(CAT_ROW_H))
                            .px(px(12.0))
                            .rounded(px(im.morph_radius(18.0, 12.0)))
                            .bg(color(ColorRole::ON_SURFACE).opacity(hover_alpha))
                            .cursor_pointer()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .flex_shrink_0()
                                    .size(px(34.0))
                                    .rounded(px(im.morph_radius(12.0, 9.0)))
                                    .bg(icon_bg)
                                    .child(
                                        gpui_kit_material::icons::Icon::from(cat_icon(id))
                                            .size(px(18.0))
                                            .color(icon_fg),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .min_w_0()
                                    .flex_1()
                                    .gap(px(1.0))
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .font_weight(if active {
                                                FontWeight::BOLD
                                            } else {
                                                FontWeight::SEMIBOLD
                                            })
                                            .text_color(title_fg)
                                            .child(title),
                                    )
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(11.0))
                                            .text_color(sub_fg)
                                            .child(sub),
                                    ),
                            ),
                        im_state,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.settings_tab = id.into();
                        this.settings_smooth_scroll.cancel();
                        this.settings_scroll.set_offset(point(px(0.0), px(0.0)));
                        cx.notify();
                    }))
                })),
        );

    let right_detail_pane = div()
        .relative()
        .flex()
        .flex_col()
        .flex_1()
        .min_w_0()
        .h_full()
        .min_h_0()
        .rounded(px(26.0))
        .bg(color(ColorRole::SURFACE))
        .overflow_hidden()
        .child(detail_scroll_view);

    div()
        .flex()
        .flex_row()
        .flex_1()
        .min_w_0()
        .h_full()
        .min_h_0()
        .gap(px(8.0))
        .child(left_nav_pane)
        .child(right_detail_pane)
        .into_any_element()
}

fn settings_card() -> Div {
    div()
        .flex()
        .flex_col()
        .w_full()
        .p(px(18.0))
        .gap(px(14.0))
        .rounded(px(22.0))
        .bg(color(ColorRole::SURFACE_CONTAINER_LOW))
        .border_1()
        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.32))
}

fn card_divider() -> Div {
    div()
        .w_full()
        .h(px(1.0))
        .bg(color(ColorRole::OUTLINE_VARIANT).opacity(0.28))
}

fn render_appearance_section(
    app: &HushpeerApp,
    smooth_mode: f32,
    smooth_contrast: f32,
    light_sym: Symbol,
    dark_sym: Symbol,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let world_rows: Vec<_> = FEATURED_WORLDS
        .chunks(2)
        .enumerate()
        .map(|(row_idx, pair)| {
            div()
                .flex()
                .flex_wrap()
                .w_full()
                .gap(px(10.0))
                .children(pair.iter().enumerate().map(|(col_idx, &(tid, label, dark))| {
                    let i = row_idx * 2 + col_idx;
                    let active = app.theme.theme_id == tid
                        && (app.theme.mode == ThemeMode::Dark) == dark;
                    let swatches = scheme_preview_swatches(
                        tid,
                        if dark {
                            ThemeMode::Dark
                        } else {
                            ThemeMode::Light
                        },
                        app.theme.contrast,
                    );
                    let wid = ("set-page-world", i);
                    let (im, im_state) = frame_pace::sample_interactive(wid, window, cx);
                    let (_, sel_e) = frame_pace::sample_selected(wid, active, window, cx);
                    let base_bg = blend(
                        color(ColorRole::SURFACE_CONTAINER),
                        color(ColorRole::SECONDARY_CONTAINER),
                        sel_e,
                    );
                    let card_bg = blend(
                        base_bg,
                        color(ColorRole::SURFACE_CONTAINER_HIGH),
                        im.blend_factor() * (1.0 - sel_e * 0.7),
                    );
                    let card_bd = blend(
                        color(ColorRole::OUTLINE_VARIANT).opacity(0.36),
                        color(ColorRole::PRIMARY),
                        sel_e,
                    );
                    let label_fg = blend(
                        color(ColorRole::ON_SURFACE),
                        color(ColorRole::ON_SECONDARY_CONTAINER),
                        sel_e,
                    );
                    frame_pace::bind_interactive(
                        div()
                            .id(wid)
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(8.0))
                            .flex_1()
                            .min_w(px(210.0))
                            .px(px(14.0))
                            .py(px(12.0))
                            .rounded(px(im.morph_radius(18.0, 11.0)))
                            .cursor_pointer()
                            .bg(card_bg)
                            .border_1()
                            .border_color(card_bd)
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(10.0))
                                    .min_w_0()
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .gap(px(3.0))
                                            .flex_shrink_0()
                                            .children(swatches.into_iter().map(|c| {
                                                div().size(px(11.0)).rounded_full().bg(c)
                                            })),
                                    )
                                    .child(
                                        div()
                                            .overflow_hidden()
                                            .whitespace_nowrap()
                                            .text_ellipsis()
                                            .text_size(px(13.0))
                                            .font_weight(if active {
                                                FontWeight::BOLD
                                            } else {
                                                FontWeight::MEDIUM
                                            })
                                            .text_color(label_fg)
                                            .child(label),
                                    ),
                            )
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .px(px(8.0))
                                    .py(px(2.5))
                                    .rounded_full()
                                    .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                    .child(if dark { "Dark" } else { "Light" }),
                            ),
                        im_state,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.theme.theme_id = tid;
                        this.theme.mode = if dark {
                            ThemeMode::Dark
                        } else {
                            ThemeMode::Light
                        };
                        this.start_theme_transition(window, cx);
                    }))
                }))
        })
        .collect();

    // Live interactive chat preview updating immediately with theme/mode/contrast
    let live_preview = settings_card()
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
                        .child("Live Chat Preview"),
                )
                .child(
                    div()
                        .px(px(9.0))
                        .py(px(3.0))
                        .rounded_full()
                        .bg(color(ColorRole::PRIMARY_CONTAINER))
                        .text_size(px(11.0))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(color(ColorRole::ON_PRIMARY_CONTAINER))
                        .child(format!(
                            "{} · {}",
                            human_theme_name(app.theme.theme_id),
                            if app.theme.mode == ThemeMode::Dark {
                                "Dark"
                            } else {
                                "Light"
                            }
                        )),
                ),
        )
        .child(
            div()
                .w_full()
                .p(px(16.0))
                .rounded(px(18.0))
                .bg(color(ColorRole::SURFACE))
                .flex()
                .flex_col()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_end()
                        .gap(px(8.0))
                        .child(render_tonal_avatar("set-prev-elena", "EV", 1, 30.0, None))
                        .child(
                            div()
                                .px(px(14.0))
                                .py(px(9.0))
                                .rounded_tl(px(20.0))
                                .rounded_tr(px(20.0))
                                .rounded_br(px(20.0))
                                .rounded_bl(px(5.0))
                                .bg(color(ColorRole::SECONDARY_CONTAINER))
                                .text_size(px(13.0))
                                .text_color(color(ColorRole::ON_SECONDARY_CONTAINER))
                                .child("Coffee at the corner cafe around 4? ☕"),
                        ),
                )
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .child(
                            div()
                                .px(px(14.0))
                                .py(px(9.0))
                                .rounded_tl(px(20.0))
                                .rounded_tr(px(20.0))
                                .rounded_bl(px(20.0))
                                .rounded_br(px(5.0))
                                .bg(color(ColorRole::PRIMARY))
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color(ColorRole::ON_PRIMARY))
                                .child("100% in, see you there ✨"),
                        ),
                ),
        );

    let mode_and_contrast = settings_card()
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(180.0))
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(color(ColorRole::ON_SURFACE))
                                .child("Theme Mode"),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                .child("Switch smoothly between light and dark surfaces."),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(196.0))
                        .p(px(3.0))
                        .rounded_full()
                        .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                        .child(
                            div()
                                .relative()
                                .flex()
                                .items_center()
                                .w_full()
                                .h(px(32.0))
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .w(relative(0.5))
                                        .left(relative((smooth_mode * 0.5).clamp(0.0, 0.5)))
                                        .rounded_full()
                                        .bg(color(ColorRole::PRIMARY)),
                                )
                                .child(
                                    mode_seg_btn(
                                        "set-mode-light",
                                        light_sym,
                                        "Light",
                                        app.theme.mode == ThemeMode::Light,
                                        window,
                                        cx,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.theme.mode = ThemeMode::Light;
                                            this.start_theme_transition(window, cx);
                                        },
                                    )),
                                )
                                .child(
                                    mode_seg_btn(
                                        "set-mode-dark",
                                        dark_sym,
                                        "Dark",
                                        app.theme.mode == ThemeMode::Dark,
                                        window,
                                        cx,
                                    )
                                    .on_click(cx.listener(
                                        |this, _, window, cx| {
                                            this.theme.mode = ThemeMode::Dark;
                                            this.start_theme_transition(window, cx);
                                        },
                                    )),
                                ),
                        ),
                ),
        )
        .child(card_divider())
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(180.0))
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(color(ColorRole::ON_SURFACE))
                                .child("Contrast Level"),
                        )
                        .child(
                            div()
                                .text_size(px(11.5))
                                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                .child("Boost text and bubble contrast for crisp legibility."),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(240.0))
                        .p(px(3.0))
                        .rounded_full()
                        .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                        .child(
                            div()
                                .relative()
                                .flex()
                                .items_center()
                                .w_full()
                                .h(px(30.0))
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .w(relative(1.0 / 3.0))
                                        .left(relative(
                                            (smooth_contrast / 3.0).clamp(0.0, 2.0 / 3.0),
                                        ))
                                        .rounded_full()
                                        .bg(color(ColorRole::PRIMARY)),
                                )
                                .children(
                                    [
                                        (Contrast::Standard, "Standard"),
                                        (Contrast::Medium, "Medium"),
                                        (Contrast::High, "High"),
                                    ]
                                    .into_iter()
                                    .enumerate()
                                    .map(|(ci, (level, label))| {
                                        let selected = app.theme.contrast == level;
                                        let cid = ("set-page-contrast", ci);
                                        let (im, im_state) =
                                            frame_pace::sample_interactive(cid, window, cx);
                                        let (_, sel_e) =
                                            frame_pace::sample_selected(cid, selected, window, cx);
                                        let fg = blend(
                                            color(ColorRole::ON_SURFACE_VARIANT),
                                            color(ColorRole::ON_PRIMARY),
                                            sel_e,
                                        );
                                        frame_pace::bind_interactive(
                                            div()
                                                .id(cid)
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
                                                .text_size(px(11.5))
                                                .font_weight(if selected {
                                                    FontWeight::BOLD
                                                } else {
                                                    FontWeight::MEDIUM
                                                })
                                                .text_color(fg)
                                                .child(label),
                                            im_state,
                                        )
                                        .on_click(cx.listener(move |this, _, window, cx| {
                                            this.theme.contrast = level;
                                            this.start_theme_transition(window, cx);
                                        }))
                                    }),
                                ),
                        ),
                ),
        );

    let worlds_card = settings_card()
        .child(
            div()
                .text_size(px(13.5))
                .font_weight(FontWeight::BOLD)
                .text_color(color(ColorRole::ON_SURFACE))
                .child("Featured Color Presets"),
        )
        .children(world_rows);

    let all_palettes = settings_card()
        .child(
            div()
                .text_size(px(13.5))
                .font_weight(FontWeight::BOLD)
                .text_color(color(ColorRole::ON_SURFACE))
                .child("All 20 Color Palettes"),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(7.0))
                .children(ThemeController::all_themes().iter().enumerate().map(|(i, &tid)| {
                    let active = app.theme.theme_id == tid;
                    let dot = scheme_preview_swatches(tid, app.theme.mode, app.theme.contrast)[0];
                    let pid = ("set-page-tid", i);
                    let (im, im_state) = frame_pace::sample_interactive(pid, window, cx);
                    let (_, sel_e) = frame_pace::sample_selected(pid, active, window, cx);
                    let base_bg = blend(
                        color(ColorRole::SURFACE_CONTAINER_HIGH),
                        color(ColorRole::PRIMARY_CONTAINER),
                        sel_e,
                    );
                    let chip_bg = blend(base_bg, color(ColorRole::ON_SURFACE), im.state_layer_alpha());
                    let chip_bd = blend(
                        color(ColorRole::OUTLINE_VARIANT).opacity(0.4),
                        color(ColorRole::PRIMARY),
                        sel_e,
                    );
                    let chip_fg = blend(
                        color(ColorRole::ON_SURFACE),
                        color(ColorRole::ON_PRIMARY_CONTAINER),
                        sel_e,
                    );
                    frame_pace::bind_interactive(
                        div()
                            .id(pid)
                            .flex()
                            .items_center()
                            .gap(px(7.0))
                            .px(px(12.0))
                            .py(px(6.5))
                            .rounded(px(im.morph_radius(16.0, 9.0)))
                            .cursor_pointer()
                            .bg(chip_bg)
                            .border_1()
                            .border_color(chip_bd)
                            .child(div().size(px(10.0)).rounded_full().bg(dot))
                            .child(
                                div()
                                    .text_size(px(12.0))
                                    .font_weight(if active {
                                        FontWeight::BOLD
                                    } else {
                                        FontWeight::MEDIUM
                                    })
                                    .text_color(chip_fg)
                                    .child(human_theme_name(tid)),
                            ),
                        im_state,
                    )
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.theme.theme_id = tid;
                        this.start_theme_transition(window, cx);
                    }))
                })),
        );

    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(16.0))
        .child(live_preview)
        .child(mode_and_contrast)
        .child(worlds_card)
        .child(all_palettes)
        .into_any_element()
}

fn render_chat_section(
    app: &HushpeerApp,
    smooth_voice_speed: f32,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let messaging_card = settings_card()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.0))
                .child(
                    MaterialSwitch::new("settings-page-auto-reply", "Friendly auto-replies")
                        .show_label(true)
                        .checked(app.auto_reply_enabled)
                        .icons(SwitchIcons::Selected)
                        .on_change(cx.listener(|this, on: &bool, _, cx| {
                            this.auto_reply_enabled = *on;
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                        .child("Contacts show typing dots and send chill replies when you test chatting."),
                ),
        )
        .child(card_divider())
        .child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(12.0))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .flex_1()
                        .min_w(px(180.0))
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_size(px(13.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(color(ColorRole::ON_SURFACE))
                                .child("Voice Note Playback Speed"),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                .child("Default speed when listening to voice messages."),
                        ),
                )
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(192.0))
                        .p(px(3.0))
                        .rounded_full()
                        .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                        .child(
                            div()
                                .relative()
                                .flex()
                                .items_center()
                                .w_full()
                                .h(px(30.0))
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .w(relative(1.0 / 3.0))
                                        .left(relative(
                                            (smooth_voice_speed / 3.0).clamp(0.0, 2.0 / 3.0),
                                        ))
                                        .rounded_full()
                                        .bg(color(ColorRole::PRIMARY)),
                                )
                                .children((0..VOICE_PLAYBACK_SPEEDS.len()).map(|si| {
                                    let selected =
                                        (app.voice_playback_speed_idx % VOICE_PLAYBACK_SPEEDS.len())
                                            == si;
                                    let sid = ("set-page-voice-spd", si);
                                    let (im, im_state) =
                                        frame_pace::sample_interactive(sid, window, cx);
                                    let (_, sel_e) =
                                        frame_pace::sample_selected(sid, selected, window, cx);
                                    let fg = blend(
                                        color(ColorRole::ON_SURFACE_VARIANT),
                                        color(ColorRole::ON_PRIMARY),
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
                                            .child(voice_speed_label(si)),
                                        im_state,
                                    )
                                    .on_click(cx.listener(move |this, _, _, cx| {
                                        this.set_voice_speed(si, cx);
                                    }))
                                })),
                        ),
                ),
        );

    let text_fx_card = settings_card()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    div()
                        .text_size(px(13.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(color(ColorRole::ON_SURFACE))
                        .child("Expressive Text Style"),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                        .child(format!(
                            "Choose a default display style across {} supported languages.",
                            hushpeer_core::SUPPORTED_LANGUAGES.len()
                        )),
                ),
        )
        .child(
            div()
                .flex()
                .flex_wrap()
                .gap(px(7.0))
                .children(ComposerFxMode::ALL.into_iter().map(|mode| {
                    let active = app.composer_fx == mode;
                    let fid = ("set-page-fx", mode as u32);
                    let (im, im_state) = frame_pace::sample_interactive(fid, window, cx);
                    let (_, sel_e) = frame_pace::sample_selected(fid, active, window, cx);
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
                            .px(px(13.0))
                            .py(px(6.5))
                            .rounded(px(im.morph_radius(16.0, 9.0)))
                            .cursor_pointer()
                            .bg(chip_bg)
                            .text_size(px(12.0))
                            .text_color(chip_fg),
                        im_state,
                    );
                    if let Some(style) = mode.funky_style() {
                        let (fam, wt, is_it, _) =
                            crate::resolve_funky_typography(style, ScriptKind::Latin);
                        chip = chip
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
                    chip.child(mode.short_label())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.composer_fx = mode;
                            cx.notify();
                        }))
                })),
        );

    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(16.0))
        .child(messaging_card)
        .child(text_fx_card)
        .into_any_element()
}

fn render_account_section(
    app: &HushpeerApp,
    handle: &str,
    initials: &str,
    status: &str,
    lock_sym: Symbol,
) -> AnyElement {
    let total_chats = app.store.convs.len();
    let group_chats = app.store.convs.iter().filter(|c| c.is_group()).count();
    let dm_chats = total_chats.saturating_sub(group_chats);

    let hero = settings_card().child(
        div()
            .flex()
            .items_center()
            .gap(px(18.0))
            .child(
                div()
                    .relative()
                    .flex_shrink_0()
                    .child(render_tonal_avatar("set-hero-me", initials.to_string(), 0, 74.0, None))
                    .child(
                        div()
                            .absolute()
                            .right(px(2.0))
                            .bottom(px(2.0))
                            .size(px(16.0))
                            .rounded_full()
                            .bg(rgb(0x46d18a))
                            .border_2()
                            .border_color(color(ColorRole::SURFACE_CONTAINER_LOW)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .font_family(crate::brand_font_family())
                            .text_size(px(20.0))
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .text_color(color(ColorRole::ON_SURFACE))
                            .child("Alex Rivera"),
                    )
                    .child(
                        div()
                            .text_size(px(13.0))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(color(ColorRole::PRIMARY))
                            .child(handle.to_string()),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                            .child(status.to_string()),
                    ),
            ),
    );

    let overview = settings_card()
        .child(info_row("Direct chats", format!("{dm_chats}")))
        .child(card_divider())
        .child(info_row("Group chats", format!("{group_chats}")))
        .child(card_divider())
        .child(info_row("Contacts", format!("{}", app.store.users.len().saturating_sub(1))));

    let security = settings_card().child(
        div()
            .flex()
            .items_center()
            .gap(px(14.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .size(px(42.0))
                    .rounded(px(14.0))
                    .bg(color(ColorRole::PRIMARY_CONTAINER))
                    .child(
                        gpui_kit_material::icons::Icon::from(lock_sym)
                            .size(px(20.0))
                            .color(color(ColorRole::ON_PRIMARY_CONTAINER)),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .text_size(px(13.5))
                            .font_weight(FontWeight::BOLD)
                            .text_color(color(ColorRole::ON_SURFACE))
                            .child("End-to-End Encrypted"),
                    )
                    .child(
                        div()
                            .text_size(px(12.0))
                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                            .child("Messages, voice notes, photos, and calls stay private between you and your friends."),
                    ),
            ),
    );

    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(16.0))
        .child(hero)
        .child(overview)
        .child(security)
        .into_any_element()
}

fn render_privacy_section(
    app: &HushpeerApp,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let muted_convs: Vec<_> = app
        .store
        .convs
        .iter()
        .filter(|c| c.is_effectively_muted())
        .map(|c| (c.id, c.title.clone()))
        .collect();
    let blocked_convs: Vec<_> = app
        .store
        .convs
        .iter()
        .filter(|c| c.is_blocked)
        .map(|c| (c.id, c.title.clone()))
        .collect();

    let alerts_card = settings_card()
        .child(
            MaterialSwitch::new("set-page-sounds", "Message sounds")
                .show_label(true)
                .checked(app.sound_notifications)
                .icons(SwitchIcons::Selected)
                .on_change(cx.listener(|this, on: &bool, _, cx| {
                    this.sound_notifications = *on;
                    cx.notify();
                })),
        )
        .child(card_divider())
        .child(
            MaterialSwitch::new("set-page-desktop-notif", "Desktop notifications")
                .show_label(true)
                .checked(app.desktop_notifications)
                .icons(SwitchIcons::Selected)
                .on_change(cx.listener(|this, on: &bool, _, cx| {
                    this.desktop_notifications = *on;
                    cx.notify();
                })),
        );

    let privacy_card = settings_card()
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    MaterialSwitch::new("set-page-read-receipts", "Read receipts")
                        .show_label(true)
                        .checked(app.read_receipts_enabled)
                        .icons(SwitchIcons::Selected)
                        .on_change(cx.listener(|this, on: &bool, _, cx| {
                            this.read_receipts_enabled = *on;
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                        .child("Let friends see checkmarks when you've read their messages."),
                ),
        )
        .child(card_divider())
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(3.0))
                .child(
                    MaterialSwitch::new("set-page-typing", "Typing indicators")
                        .show_label(true)
                        .checked(app.typing_indicators_enabled)
                        .icons(SwitchIcons::Selected)
                        .on_change(cx.listener(|this, on: &bool, _, cx| {
                            this.typing_indicators_enabled = *on;
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .text_size(px(12.0))
                        .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                        .child("Show live typing indicators while composing a reply."),
                ),
        );

    let muted_card = settings_card()
        .child(
            div()
                .text_size(px(13.5))
                .font_weight(FontWeight::BOLD)
                .text_color(color(ColorRole::ON_SURFACE))
                .child("Muted & Blocked Chats"),
        )
        .when(muted_convs.is_empty() && blocked_convs.is_empty(), |d| {
            d.child(
                div()
                    .text_size(px(12.5))
                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                    .child("No muted or blocked conversations right now."),
            )
        })
        .children(muted_convs.into_iter().map(|(cid, title)| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color(ColorRole::ON_SURFACE))
                                .child(title),
                        )
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                                .text_size(px(10.5))
                                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                .child("Muted"),
                        ),
                )
                .child({
                    let uid = ("set-unmute", cid.0);
                    let (im, im_state) = frame_pace::sample_interactive(uid, window, cx);
                    let pill_bg = blend(
                        color(ColorRole::SECONDARY_CONTAINER),
                        color(ColorRole::ON_SECONDARY_CONTAINER),
                        im.state_layer_alpha(),
                    );
                    frame_pace::bind_interactive(
                        div()
                            .id(uid)
                            .px(px(11.0))
                            .py(px(5.0))
                            .rounded(px(im.morph_radius(14.0, 8.0)))
                            .bg(pill_bg)
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color(ColorRole::ON_SECONDARY_CONTAINER))
                            .child("Unmute"),
                        im_state,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.set_conv_mute(cid, None, cx);
                    }))
                })
        }))
        .children(blocked_convs.into_iter().map(|(cid, title)| {
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.0))
                        .child(
                            div()
                                .text_size(px(13.0))
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(color(ColorRole::ON_SURFACE))
                                .child(title),
                        )
                        .child(
                            div()
                                .px(px(8.0))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(color(ColorRole::ERROR_CONTAINER))
                                .text_size(px(10.5))
                                .text_color(color(ColorRole::ON_ERROR_CONTAINER))
                                .child("Blocked"),
                        ),
                )
                .child({
                    let bid = ("set-unblock", cid.0);
                    let (im, im_state) = frame_pace::sample_interactive(bid, window, cx);
                    let pill_bg = blend(
                        color(ColorRole::PRIMARY),
                        color(ColorRole::ON_PRIMARY),
                        im.state_layer_alpha(),
                    );
                    frame_pace::bind_interactive(
                        div()
                            .id(bid)
                            .px(px(11.0))
                            .py(px(5.0))
                            .rounded(px(im.morph_radius(14.0, 8.0)))
                            .bg(pill_bg)
                            .cursor_pointer()
                            .text_size(px(11.5))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(color(ColorRole::ON_PRIMARY))
                            .child("Unblock"),
                        im_state,
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.toggle_block_contact(cid, cx);
                    }))
                })
        }));

    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(16.0))
        .child(alerts_card)
        .child(privacy_card)
        .child(muted_card)
        .into_any_element()
}

fn render_about_section(app: &HushpeerApp) -> AnyElement {
    let stats = app.store.memory_stats();
    let total_mb = stats.total_bytes as f64 / (1024.0 * 1024.0);
    let total_convs = app.store.convs.len();

    let storage_card = settings_card()
        .child(
            div()
                .text_size(px(13.5))
                .font_weight(FontWeight::BOLD)
                .text_color(color(ColorRole::ON_SURFACE))
                .child("Local Storage"),
        )
        .child(info_row("Conversations", format!("{total_convs}")))
        .child(card_divider())
        .child(info_row("Saved messages", format!("{}", stats.total_messages)))
        .child(card_divider())
        .child(info_row("Storage used", format!("{total_mb:.2} MB")));

    let about_card = settings_card().child(
        div()
            .flex()
            .items_center()
            .gap(px(16.0))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_shrink_0()
                    .size(px(54.0))
                    .rounded(px(16.0))
                    .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                    .shadow(elevation::level(1))
                    .child(
                        img(crate::app_logo_image())
                            .size(px(38.0))
                            .object_fit(ObjectFit::Contain),
                    ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .font_family(crate::brand_font_family())
                                    .text_size(px(18.0))
                                    .font_weight(FontWeight::EXTRA_BOLD)
                                    .text_color(color(ColorRole::ON_SURFACE))
                                    .child("Hushpeer"),
                            )
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded_full()
                                    .bg(color(ColorRole::TERTIARY_CONTAINER))
                                    .text_size(px(10.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(color(ColorRole::ON_TERTIARY_CONTAINER))
                                    .child("Desktop"),
                            ),
                    )
                    .child(
                        div()
                            .text_size(px(12.5))
                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                            .child("Private peer-to-peer messaging with expressive themes, voice notes, and rich media."),
                    ),
            ),
    );

    div()
        .flex()
        .flex_col()
        .w_full()
        .gap(px(16.0))
        .child(storage_card)
        .child(about_card)
        .into_any_element()
}

fn mode_seg_btn(
    id: impl Into<ElementId> + Clone,
    symbol: Symbol,
    label: &'static str,
    selected: bool,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> Stateful<Div> {
    let eid: ElementId = id.into();
    let (im, im_state) = frame_pace::sample_interactive(eid.clone(), window, cx);
    let (_, sel_e) = frame_pace::sample_selected(eid.clone(), selected, window, cx);
    let fg = blend(
        color(ColorRole::ON_SURFACE_VARIANT),
        color(ColorRole::ON_PRIMARY),
        sel_e,
    );
    frame_pace::bind_interactive(
        div()
            .id(eid)
            .relative()
            .flex()
            .items_center()
            .justify_center()
            .flex_1()
            .h_full()
            .gap(px(6.0))
            .rounded_full()
            .bg(color(ColorRole::ON_SURFACE).opacity(im.hover * 0.06 * (1.0 - sel_e)))
            .cursor_pointer()
            .child(
                gpui_kit_material::icons::Icon::from(symbol)
                    .size(px(15.0))
                    .color(fg),
            )
            .child(
                div()
                    .text_size(px(12.0))
                    .font_weight(if selected {
                        FontWeight::BOLD
                    } else {
                        FontWeight::MEDIUM
                    })
                    .text_color(fg)
                    .child(label),
            ),
        im_state,
    )
}

fn info_row(label: &'static str, value: String) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(12.0))
        .child(
            div()
                .text_size(px(13.0))
                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                .child(label),
        )
        .child(
            div()
                .text_size(px(13.0))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(ColorRole::ON_SURFACE))
                .child(value),
        )
}
