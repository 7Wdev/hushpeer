//! Polished Material 3 Expressive Dialogs:
//! - `render_new_chat_dialog`: Full-width segmented DM/Group toggle, clean single-placeholder fields, tonal member picker
//! - `render_settings_dialog`: Dedicated Settings modal with Appearance & Themes, Chat & Motion, and Engine & Storage tabs

use crate::app::{HushpeerApp, VOICE_PLAYBACK_SPEEDS, voice_speed_label};
use crate::avatar::render_tonal_avatar;
use crate::theme_state::{
    FEATURED_WORLDS, ThemeController, human_theme_name, scheme_preview_swatches,
};
use gpui::{prelude::*, *};
use gpui_kit_material::color::themes::{Contrast, ThemeMode};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::motion::{self, MotionToken};
use gpui_kit_material::prelude::*;
use gpui_kit_material::theme::color;
use hushpeer_core::ComposerFxMode;

pub fn render_new_chat_dialog(
    app: &HushpeerApp,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let is_group = app.new_chat_is_group;
    let mode_pos = motion::token_value(
        "new-chat-mode-pos",
        if is_group { 1.0 } else { 0.0 },
        MotionToken::FastSpatial,
        window,
        cx,
    );
    let peers: Vec<_> = app
        .store
        .users
        .iter()
        .filter(|u| u.id != app.store.me)
        .collect();

    MaterialDialog::new("new-chat-dialog")
        .modal(app.new_chat_dialog_open)
        .width(460.0)
        .close_button("Close dialog")
        .icon(gpui_kit_material::icons::Icon::from(if is_group {
            Symbol::GROUPS
        } else {
            Symbol::PERSON_ADD
        }))
        .headline(if is_group {
            "Create Expressive Group"
        } else {
            "Start Direct Chat"
        })
        .supporting_text(if is_group {
            "Create a shared room with tonal member avatars and instant virtualized history."
        } else {
            "Start a private 1-on-1 conversation."
        })
        .content(
            div()
                .flex()
                .flex_col()
                .w_full()
                .px(px(24.0))
                .pt(px(4.0))
                .pb(px(8.0))
                .gap(px(16.0))
                // Full-width M3 segmented mode selector with gliding spring pill
                .child(
                    div()
                        .w_full()
                        .p(px(4.0))
                        .rounded_full()
                        .bg(color(ColorRole::SURFACE_CONTAINER))
                        .border_1()
                        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.35))
                        .child(
                            div()
                                .relative()
                                .flex()
                                .w_full()
                                .h(px(36.0))
                                .child(
                                    div()
                                        .absolute()
                                        .top_0()
                                        .bottom_0()
                                        .w(relative(0.5))
                                        .left(relative((mode_pos * 0.5).clamp(0.0, 0.5)))
                                        .rounded_full()
                                        .bg(color(ColorRole::SECONDARY_CONTAINER)),
                                )
                                .child(
                                    mode_pill(
                                        "mode-dm",
                                        Symbol::PERSON,
                                        "Direct Message",
                                        !is_group,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.new_chat_is_group = false;
                                        cx.notify();
                                    })),
                                )
                                .child(
                                    mode_pill(
                                        "mode-group",
                                        Symbol::GROUPS,
                                        "Group Chat",
                                        is_group,
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.new_chat_is_group = true;
                                        cx.notify();
                                    })),
                                ),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .font_family(crate::flag_font_family())
                        .child(
                            TextField::new("dialog-name-input", &app.dialog_name_state)
                                .w_full()
                                .outlined()
                                .label(if is_group { "Group name" } else { "Contact name" })
                                .placeholder(if is_group {
                                    "e.g. Late Night Vinyl"
                                } else {
                                    "e.g. Jordan Lee"
                                }),
                        ),
                )
                .child(
                    div()
                        .w_full()
                        .font_family(crate::flag_font_family())
                        .child(
                            TextField::new("dialog-desc-input", &app.dialog_desc_state)
                                .w_full()
                                .outlined()
                                .label(if is_group {
                                    "Group description"
                                } else {
                                    "Handle (optional)"
                                })
                                .placeholder(if is_group {
                                    "Shared photos, setlists & tracks"
                                } else {
                                    "@jordan"
                                }),
                        ),
                )
                .when(is_group, |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .p(px(12.0))
                            .gap(px(10.0))
                            .rounded(px(16.0))
                            .bg(color(ColorRole::SURFACE_CONTAINER))
                            .border_1()
                            .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.35))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(12.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(color(ColorRole::ON_SURFACE))
                                            .child("Select members"),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(color(ColorRole::PRIMARY))
                                            .child(format!(
                                                "{} selected",
                                                app.dialog_selected_members.len()
                                            )),
                                    ),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(8.0))
                                    .children(peers.into_iter().map(|u| {
                                        let uid = u.id;
                                        let selected = app.dialog_selected_members.contains(&uid);
                                        let initials = u.initials.clone();
                                        let slot = u.tone_slot;
                                        let name = u.name.clone();
                                        div()
                                            .id(("pick-member", uid.0))
                                            .flex()
                                            .items_center()
                                            .gap(px(8.0))
                                            .pl(px(6.0))
                                            .pr(px(12.0))
                                            .py(px(5.0))
                                            .rounded_full()
                                            .cursor_pointer()
                                            .bg(if selected {
                                                color(ColorRole::PRIMARY_CONTAINER)
                                            } else {
                                                color(ColorRole::SURFACE_CONTAINER_HIGH)
                                            })
                                            .border_1()
                                            .border_color(if selected {
                                                color(ColorRole::PRIMARY)
                                            } else {
                                                color(ColorRole::OUTLINE_VARIANT).opacity(0.45)
                                            })
                                            .child(render_tonal_avatar(
                                                ("pick-av", uid.0),
                                                initials,
                                                slot,
                                                24.0,
                                                None,
                                            ))
                                            .child(
                                                div()
                                                    .text_size(px(12.0))
                                                    .font_weight(if selected {
                                                        FontWeight::BOLD
                                                    } else {
                                                        FontWeight::MEDIUM
                                                    })
                                                    .text_color(if selected {
                                                        color(ColorRole::ON_PRIMARY_CONTAINER)
                                                    } else {
                                                        color(ColorRole::ON_SURFACE)
                                                    })
                                                    .child(name),
                                            )
                                            .when(selected, |d| {
                                                d.child(
                                                    gpui_kit_material::icons::Icon::from(
                                                        Symbol::CHECK,
                                                    )
                                                    .size(px(14.0))
                                                    .color(color(ColorRole::ON_PRIMARY_CONTAINER)),
                                                )
                                            })
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                if let Some(pos) = this
                                                    .dialog_selected_members
                                                    .iter()
                                                    .position(|id| *id == uid)
                                                {
                                                    this.dialog_selected_members.remove(pos);
                                                } else {
                                                    this.dialog_selected_members.push(uid);
                                                }
                                                cx.notify();
                                            }))
                                    })),
                            ),
                    )
                }),
        )
        .action(
            MaterialButton::new("dialog-cancel")
                .variant(ButtonVariant::Text)
                .child("Cancel")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.new_chat_dialog_open = false;
                    cx.notify();
                })),
        )
        .action(
            MaterialButton::new("dialog-create")
                .variant(ButtonVariant::Filled)
                .child(if is_group { "Create Group" } else { "Start Chat" })
                .on_click(cx.listener(|this, _, window, cx| {
                    this.submit_new_chat_dialog(window, cx);
                })),
        )
        .on_dismiss({
            let view = cx.entity();
            move |_, cx| {
                view.update(cx, |this, cx| {
                    this.new_chat_dialog_open = false;
                    cx.notify();
                });
            }
        })
        .into_any_element()
}

pub fn render_settings_dialog(
    app: &HushpeerApp,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> AnyElement {
    let active_tab = app.settings_tab.clone();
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
    let stats = app.store.memory_stats();
    let total_mb = stats.total_bytes as f64 / (1024.0 * 1024.0);
    let arena_mb = stats.arena_used_bytes as f64 / (1024.0 * 1024.0);
    let active_msgs = app
        .store
        .conv(app.active_conv)
        .map_or(0, |c| c.messages.len());
    let rendered_count = app.rendered_counter.get().min(active_msgs);

    let world_rows: Vec<_> = FEATURED_WORLDS
        .chunks(2)
        .enumerate()
        .map(|(row_idx, pair)| {
            div()
                .flex()
                .w_full()
                .gap(px(10.0))
                .children(pair.iter().enumerate().map(|(col_idx, &(tid, label, dark))| {
                    let i = row_idx * 2 + col_idx;
                    let active = app.theme.theme_id == tid
                        && (app.theme.mode == ThemeMode::Dark) == dark;
                    let swatches = scheme_preview_swatches(
                        tid,
                        if dark { ThemeMode::Dark } else { ThemeMode::Light },
                        app.theme.contrast,
                    );
                    div()
                        .id(("set-world", i))
                        .flex()
                        .items_center()
                        .justify_between()
                        .flex_1()
                        .min_w_0()
                        .px(px(12.0))
                        .py(px(10.0))
                        .rounded(px(16.0))
                        .cursor_pointer()
                        .bg(if active {
                            color(ColorRole::SECONDARY_CONTAINER)
                        } else {
                            color(ColorRole::SURFACE_CONTAINER)
                        })
                        .border_1()
                        .border_color(if active {
                            color(ColorRole::PRIMARY)
                        } else {
                            color(ColorRole::OUTLINE_VARIANT).opacity(0.4)
                        })
                        .hover(|s| {
                            if !active {
                                s.bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                            } else {
                                s
                            }
                        })
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(9.0))
                                .min_w_0()
                                .child(
                                    div()
                                        .flex()
                                        .items_center()
                                        .gap(px(2.5))
                                        .flex_shrink_0()
                                        .children(swatches.into_iter().map(|c| {
                                            div().size(px(10.0)).rounded_full().bg(c)
                                        })),
                                )
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(12.5))
                                        .font_weight(if active {
                                            FontWeight::BOLD
                                        } else {
                                            FontWeight::MEDIUM
                                        })
                                        .text_color(if active {
                                            color(ColorRole::ON_SECONDARY_CONTAINER)
                                        } else {
                                            color(ColorRole::ON_SURFACE)
                                        })
                                        .child(label),
                                ),
                        )
                        .child(
                            div()
                                .flex_shrink_0()
                                .px(px(7.0))
                                .py(px(2.0))
                                .rounded_full()
                                .bg(color(ColorRole::SURFACE_CONTAINER_HIGHEST))
                                .text_size(px(10.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                .child(if dark { "Dark" } else { "Light" }),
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

    let tab_eff = motion::curve(MotionToken::FastEffects);
    let tab_seq: u64 = match active_tab.as_ref() {
        "chat" => 1,
        "engine" => 2,
        _ => 0,
    };

    MaterialDialog::new("settings-dialog")
        .modal(app.settings_dialog_open)
        .size(DialogSize::Medium)
        .headline("Settings")
        .subtitle("Theme palettes, expressive motion, and virtualized storage.")
        .close_button("Close settings")
        .dividers(true)
        .track_body_scroll(&app.settings_scroll)
        .content(
            div()
                .flex()
                .flex_col()
                .w_full()
                .child(
                    MaterialTabs::new("settings-tabs", "Settings categories")
                        .variant(TabsVariant::Secondary)
                        .container(ColorRole::SURFACE_CONTAINER_HIGH)
                        .items([
                            TabItem::new("appearance", "Appearance"),
                            TabItem::new("chat", "Chat & Motion"),
                            TabItem::new("engine", "Engine & Storage"),
                        ])
                        .selected(active_tab.clone())
                        .on_change(cx.listener(|this, val: &SharedString, _, cx| {
                            this.settings_tab = val.clone();
                            cx.notify();
                        })),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .w_full()
                        .px(px(24.0))
                        .pt(px(16.0))
                        .pb(px(18.0))
                        .gap(px(14.0))
                        .when(active_tab.as_ref() == "appearance", |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .p(px(16.0))
                            .gap(px(12.0))
                            .rounded(px(18.0))
                            .bg(color(ColorRole::SURFACE_CONTAINER))
                            .border_1()
                            .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.35))
                            .child(
                                MaterialSwitch::new("settings-dark-sw", "Dark theme")
                                    .show_label(true)
                                    .checked(app.theme.mode == ThemeMode::Dark)
                                    .icons(SwitchIcons::Both)
                                    .on_change(cx.listener(|this, on: &bool, window, cx| {
                                        this.theme.mode = if *on {
                                            ThemeMode::Dark
                                        } else {
                                            ThemeMode::Light
                                        };
                                        this.start_theme_transition(window, cx);
                                    })),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(1.0))
                                    .bg(color(ColorRole::OUTLINE_VARIANT).opacity(0.28)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .gap(px(12.0))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(color(ColorRole::ON_SURFACE))
                                            .child("Contrast level"),
                                    )
                                    .child(
                                        div()
                                            .w(px(234.0))
                                            .p(px(3.0))
                                            .rounded_full()
                                            .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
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
                                                            .w(relative(1.0 / 3.0))
                                                            .left(relative(
                                                                (smooth_contrast / 3.0)
                                                                    .clamp(0.0, 2.0 / 3.0),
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
                                                            let selected =
                                                                app.theme.contrast == level;
                                                            div()
                                                                .id(("set-contrast", ci))
                                                                .relative()
                                                                .flex()
                                                                .items_center()
                                                                .justify_center()
                                                                .flex_1()
                                                                .h_full()
                                                                .rounded_full()
                                                                .cursor_pointer()
                                                                .text_size(px(11.5))
                                                                .font_weight(if selected {
                                                                    FontWeight::BOLD
                                                                } else {
                                                                    FontWeight::MEDIUM
                                                                })
                                                                .text_color(if selected {
                                                                    color(ColorRole::ON_PRIMARY)
                                                                } else {
                                                                    color(
                                                                        ColorRole::ON_SURFACE_VARIANT,
                                                                    )
                                                                })
                                                                .child(label)
                                                                .on_click(cx.listener(
                                                                    move |this, _, window, cx| {
                                                                        this.theme.contrast = level;
                                                                        this.start_theme_transition(
                                                                            window, cx,
                                                                        );
                                                                    },
                                                                ))
                                                        }),
                                                    ),
                                            ),
                                    ),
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
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(color(ColorRole::ON_SURFACE))
                                    .child("Featured Expressive Worlds"),
                            )
                            .children(world_rows),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .p(px(14.0))
                            .gap(px(10.0))
                            .rounded(px(18.0))
                            .bg(color(ColorRole::SURFACE_CONTAINER))
                            .border_1()
                            .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.35))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(color(ColorRole::ON_SURFACE))
                                    .child("All 20 Material 3 Palettes"),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_wrap()
                                    .gap(px(6.0))
                                    .children(ThemeController::all_themes().iter().enumerate().map(
                                        |(i, &tid)| {
                                            let active = app.theme.theme_id == tid;
                                            let dot = scheme_preview_swatches(
                                                tid,
                                                app.theme.mode,
                                                app.theme.contrast,
                                            )[0];
                                            div()
                                                .id(("set-tid", i))
                                                .flex()
                                                .items_center()
                                                .gap(px(6.0))
                                                .px(px(10.0))
                                                .py(px(5.0))
                                                .rounded_full()
                                                .cursor_pointer()
                                                .bg(if active {
                                                    color(ColorRole::PRIMARY_CONTAINER)
                                                } else {
                                                    color(ColorRole::SURFACE_CONTAINER_HIGH)
                                                })
                                                .border_1()
                                                .border_color(if active {
                                                    color(ColorRole::PRIMARY)
                                                } else {
                                                    color(ColorRole::OUTLINE_VARIANT).opacity(0.45)
                                                })
                                                .child(div().size(px(9.0)).rounded_full().bg(dot))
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
                                                            color(ColorRole::ON_SURFACE)
                                                        })
                                                        .child(human_theme_name(tid)),
                                                )
                                                .on_click(cx.listener(
                                                    move |this, _, window, cx| {
                                                        this.theme.theme_id = tid;
                                                        this.start_theme_transition(window, cx);
                                                    },
                                                ))
                                        },
                                    )),
                            ),
                    )
                })
                .when(active_tab.as_ref() == "chat", |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .p(px(16.0))
                            .gap(px(14.0))
                            .rounded(px(18.0))
                            .bg(color(ColorRole::SURFACE_CONTAINER))
                            .border_1()
                            .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.35))
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(4.0))
                                    .child(
                                        MaterialSwitch::new(
                                            "settings-auto-reply-sw",
                                            "Simulated auto-replies",
                                        )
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
                                            .text_size(px(11.5))
                                            .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                                            .child("Peers show live typing indicators and reply after you send a message."),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(1.0))
                                    .bg(color(ColorRole::OUTLINE_VARIANT).opacity(0.28)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .flex()
                                            .items_center()
                                            .justify_between()
                                            .gap(px(12.0))
                                            .child(
                                                div()
                                                    .flex()
                                                    .flex_col()
                                                    .gap(px(2.0))
                                                    .child(
                                                        div()
                                                            .text_size(px(13.0))
                                                            .font_weight(FontWeight::BOLD)
                                                            .text_color(color(ColorRole::ON_SURFACE))
                                                            .child("Voice Note Playback Speed"),
                                                    )
                                                    .child(
                                                        div()
                                                            .text_size(px(11.5))
                                                            .text_color(color(
                                                                ColorRole::ON_SURFACE_VARIANT,
                                                            ))
                                                            .child("Speed up audio listening to 1.5× or 2×."),
                                                    ),
                                            )
                                            .child(
                                                div()
                                                    .w(px(186.0))
                                                    .p(px(3.0))
                                                    .rounded_full()
                                                    .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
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
                                                                    .w(relative(1.0 / 3.0))
                                                                    .left(relative(
                                                                        (smooth_voice_speed / 3.0)
                                                                            .clamp(0.0, 2.0 / 3.0),
                                                                    ))
                                                                    .rounded_full()
                                                                    .bg(color(ColorRole::PRIMARY)),
                                                            )
                                                            .children(
                                                                (0..VOICE_PLAYBACK_SPEEDS.len())
                                                                    .map(|si| {
                                                                        let selected = (app
                                                                            .voice_playback_speed_idx
                                                                            % VOICE_PLAYBACK_SPEEDS
                                                                                .len())
                                                                            == si;
                                                                        div()
                                                                            .id((
                                                                                "set-voice-spd",
                                                                                si,
                                                                            ))
                                                                            .relative()
                                                                            .flex()
                                                                            .items_center()
                                                                            .justify_center()
                                                                            .flex_1()
                                                                            .h_full()
                                                                            .rounded_full()
                                                                            .cursor_pointer()
                                                                            .text_size(px(11.5))
                                                                            .font_weight(
                                                                                if selected {
                                                                                    FontWeight::BOLD
                                                                                } else {
                                                                                    FontWeight::MEDIUM
                                                                                },
                                                                            )
                                                                            .text_color(
                                                                                if selected {
                                                                                    color(ColorRole::ON_PRIMARY)
                                                                                } else {
                                                                                    color(ColorRole::ON_SURFACE_VARIANT)
                                                                                },
                                                                            )
                                                                            .child(voice_speed_label(
                                                                                si,
                                                                            ))
                                                                            .on_click(cx.listener(
                                                                                move |this, _, _, cx| {
                                                                                    this.set_voice_speed(si, cx);
                                                                                },
                                                                            ))
                                                                    }),
                                                            ),
                                                    ),
                                            ),
                                    ),
                            )
                            .child(
                                div()
                                    .w_full()
                                    .h(px(1.0))
                                    .bg(color(ColorRole::OUTLINE_VARIANT).opacity(0.28)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .gap(px(8.0))
                                    .child(
                                        div()
                                            .text_size(px(13.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(color(ColorRole::ON_SURFACE))
                                            .child("Expressive Text Effect"),
                                    )
                                    .child(
                                        div()
                                            .flex()
                                            .flex_wrap()
                                            .gap(px(6.0))
                                            .children(ComposerFxMode::ALL.into_iter().map(
                                                |mode| {
                                                    let active = app.composer_fx == mode;
                                                    div()
                                                        .id(("set-fx", mode as u32))
                                                        .px(px(12.0))
                                                        .py(px(6.0))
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
                                                            color(ColorRole::OUTLINE_VARIANT)
                                                                .opacity(0.45)
                                                        })
                                                        .text_size(px(12.0))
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
                                                        .on_click(cx.listener(
                                                            move |this, _, _, cx| {
                                                                this.composer_fx = mode;
                                                                cx.notify();
                                                            },
                                                        ))
                                                },
                                            )),
                                    ),
                            ),
                    )
                })
                .when(active_tab.as_ref() == "engine", |d| {
                    d.child(
                        div()
                            .flex()
                            .flex_col()
                            .w_full()
                            .p(px(16.0))
                            .gap(px(10.0))
                            .rounded(px(18.0))
                            .bg(color(ColorRole::SURFACE_CONTAINER))
                            .border_1()
                            .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.35))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .child(
                                        div()
                                            .text_size(px(13.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(color(ColorRole::PRIMARY))
                                            .child("GPU & Memory Engine"),
                                    )
                                    .child(
                                        div()
                                            .px(px(9.0))
                                            .py(px(2.5))
                                            .rounded_full()
                                            .bg(color(ColorRole::TERTIARY_CONTAINER))
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(color(ColorRole::ON_TERTIARY_CONTAINER))
                                            .child("SumTree O(log N)"),
                                    ),
                            )
                            .child(stat_row(
                                "Total Store RAM",
                                format!("{total_mb:.2} MB ({} KB)", stats.total_bytes / 1024),
                            ))
                            .child(stat_row("TextArena Slab", format!("{arena_mb:.2} MB")))
                            .child(stat_row("Message Struct", "24 bytes (repr(C))".into()))
                            .child(stat_row("Total Messages", format!("{}", stats.total_messages)))
                            .child(stat_row("Active Chat", format!("{active_msgs} msgs")))
                            .child(stat_row(
                                "Mounted GPU Rows",
                                format!("{rendered_count} / {active_msgs}"),
                            ))
                            .child(stat_row("Last Search", format!("{} us", app.last_search_us)))
                            .child(
                                div().pt(px(6.0)).child(
                                    MaterialButton::new("stress-50k-btn")
                                        .variant(ButtonVariant::Filled)
                                        .button_size(ButtonSize::Small)
                                        .icon(Symbol::BOLT)
                                        .child("Inject +50,000 Messages")
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.inject_50k_stress(window, cx);
                                        })),
                                ),
                            ),
                    )
                })
                        .with_animation(
                            ("settings-tab-body", tab_seq),
                            Animation::new(tab_eff.duration()).with_easing(tab_eff.ease()),
                            |el, p| el.opacity((0.45 + 0.55 * p).clamp(0.0, 1.0)),
                        ),
                ),
        )
        .action(
            MaterialButton::new("settings-done")
                .variant(ButtonVariant::Filled)
                .child("Done")
                .on_click(cx.listener(|this, _, _, cx| {
                    this.settings_dialog_open = false;
                    cx.notify();
                })),
        )
        .on_dismiss({
            let view = cx.entity();
            move |_, cx| {
                view.update(cx, |this, cx| {
                    this.settings_dialog_open = false;
                    cx.notify();
                });
            }
        })
        .into_any_element()
}

fn mode_pill(
    id: impl Into<ElementId>,
    symbol: Symbol,
    label: &'static str,
    selected: bool,
) -> Stateful<Div> {
    let fg = if selected {
        color(ColorRole::ON_SECONDARY_CONTAINER)
    } else {
        color(ColorRole::ON_SURFACE_VARIANT)
    };
    div()
        .id(id)
        .relative()
        .flex()
        .items_center()
        .justify_center()
        .flex_1()
        .h_full()
        .gap(px(7.0))
        .rounded_full()
        .cursor_pointer()
        .hover(|s| {
            if !selected {
                s.bg(color(ColorRole::ON_SURFACE).opacity(0.05))
            } else {
                s
            }
        })
        .child(
            gpui_kit_material::icons::Icon::from(symbol)
                .size(px(16.0))
                .color(fg),
        )
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(if selected {
                    FontWeight::BOLD
                } else {
                    FontWeight::MEDIUM
                })
                .text_color(fg)
                .child(label),
        )
}

fn stat_row(label: &'static str, value: String) -> Div {
    div()
        .flex()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .py(px(2.0))
        .child(
            div()
                .text_size(px(12.5))
                .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                .child(label),
        )
        .child(
            div()
                .text_size(px(12.5))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(color(ColorRole::ON_SURFACE))
                .child(value),
        )
}
