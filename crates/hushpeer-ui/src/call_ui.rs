//! Material 3 Expressive Private & Group Voice Call UI:
//! - Full-stage floating call modal with pulsing audio rings (Private) and
//!   live-speaking participant tile grid (Group)
//! - Interactive Mute, Speaker, Minimize-to-Chat, and End/Leave controls
//! - Minimized floating live call pill so you can message while on a voice call.

use crate::app::{ActiveVoiceCall, HushpeerApp};
use crate::avatar::render_tonal_avatar;
use crate::frame_pace;
use hushpeer_core::bidi_labels::embed_name;
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::motion::{self, MotionToken};
use gpui_kit_material::prelude::*;
use gpui_kit_material::theme::{blend, color};
use gpui_kit_material::tokens::elevation;
use std::time::Duration;

fn format_call_timer(call: &ActiveVoiceCall) -> String {
    if !call.connected {
        return if call.is_video {
            if call.is_group {
                "Joining video...".into()
            } else {
                "Starting video...".into()
            }
        } else if call.is_group {
            "Joining voice...".into()
        } else {
            "Calling...".into()
        };
    }
    let secs = call.elapsed_secs();
    let mins = secs / 60;
    let rem = secs % 60;
    format!("{mins:02}:{rem:02}")
}

/// Floating minimized live call bar rendered at the top of the workspace so users can keep chatting.
pub fn render_minimized_call_bar(
    app: &HushpeerApp,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> Option<AnyElement> {
    let show_bar = app.active_call.as_ref().is_some_and(|c| c.minimized);
    let bar_t = motion::token_value(
        "mini-call-bar-t",
        if show_bar { 1.0 } else { 0.0 },
        MotionToken::FastSpatial,
        window,
        cx,
    );
    let bar_a = motion::token_value(
        "mini-call-bar-a",
        if show_bar { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);
    if bar_t <= 0.015 && bar_a <= 0.015 {
        return None;
    }
    let call = app.active_call.as_ref()?;
    if call.connected {
        frame_pace::request_vsync_frame(window, cx);
    }
    let timer = format_call_timer(call);
    let label = if call.is_video {
        if call.is_group {
            format!(
                "Group video · {} ({}) · {}",
                embed_name(&call.title),
                call.participants.len(),
                timer
            )
        } else {
            format!("Video call · {} · {}", embed_name(&call.title), timer)
        }
    } else if call.is_group {
        format!(
            "Group voice · {} ({}) · {}",
            embed_name(&call.title),
            call.participants.len(),
            timer
        )
    } else {
        format!("Voice call · {} · {}", embed_name(&call.title), timer)
    };
    let call_icon = if call.is_video {
        Symbol::VIDEOCAM
    } else {
        Symbol::CALL
    };
    let muted = call.muted;
    let fg = color(ColorRole::ON_PRIMARY_CONTAINER);

    let (pill_fx, pill_st) = frame_pace::sample_interactive("mini-call-pill", window, cx);
    let (mute_fx, mute_st) = frame_pace::sample_interactive("mini-call-mute", window, cx);
    let (_, mute_e) = frame_pace::sample_selected("mini-call-mute-sel", muted, window, cx);
    let (end_fx, end_st) = frame_pace::sample_interactive("mini-call-end", window, cx);

    let pill_bg = blend(
        color(ColorRole::PRIMARY_CONTAINER),
        fg,
        pill_fx.state_layer_alpha() * 0.75,
    );
    let mute_base = blend(
        color(ColorRole::SURFACE).opacity(0.28),
        color(ColorRole::ERROR_CONTAINER),
        mute_e,
    );
    let mute_fg = blend(fg, color(ColorRole::ON_ERROR_CONTAINER), mute_e);
    let mute_bg = blend(mute_base, mute_fg, mute_fx.state_layer_alpha());
    let end_bg = blend(
        color(ColorRole::ERROR),
        color(ColorRole::ON_ERROR),
        end_fx.state_layer_alpha(),
    );
    let bar_h = (48.0 * bar_t).clamp(0.0, 52.0);

    Some(
        div()
            .flex()
            .items_center()
            .justify_center()
            .w_full()
            .h(px(bar_h))
            .overflow_hidden()
            .opacity(bar_a)
            .px(px(12.0))
            .bg(color(ColorRole::SURFACE_CONTAINER_LOWEST))
            .child(frame_pace::bind_interactive(
                div()
                    .id("mini-call-pill")
                    .flex()
                    .items_center()
                    .justify_between()
                    .w_full()
                    .max_w(px(560.0))
                    .gap(px(10.0))
                    .pl(px(12.0))
                    .pr(px(8.0))
                    .py(px(5.0))
                    .rounded(px(pill_fx.morph_radius(20.0, 14.0)))
                    .bg(pill_bg)
                    .shadow(elevation::level(2))
                    .cursor_pointer()
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.toggle_call_minimize(cx);
                    }))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_1()
                            .min_w_0()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .flex_shrink_0()
                                    .size(px(8.0))
                                    .rounded_full()
                                    .bg(color(ColorRole::PRIMARY))
                                    .with_animation(
                                        "mini-call-dot",
                                        Animation::new(Duration::from_millis(950)).repeat(),
                                        |el, t| {
                                            let s = (t * std::f32::consts::TAU).sin().abs();
                                            el.opacity(0.4 + 0.6 * s)
                                        },
                                    ),
                            )
                            .child(
                                gpui_kit_material::icons::Icon::from(call_icon)
                                    .size(px(14.0))
                                    .color(fg),
                            )
                            .child(
                                div()
                                    .flex_1()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(12.0))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(fg)
                                    .child(crate::render_label(&label)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .flex_shrink_0()
                            .gap(px(6.0))
                            .child(frame_pace::bind_interactive(
                                div()
                                    .id("mini-call-mute")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .size(px(28.0))
                                    .rounded(px(mute_fx.morph_radius(14.0, 8.0)))
                                    .cursor_pointer()
                                    .bg(mute_bg)
                                    .child(
                                        gpui_kit_material::icons::Icon::from(if muted {
                                            Symbol::MIC_OFF
                                        } else {
                                            Symbol::MIC
                                        })
                                        .size(px(15.0))
                                        .color(mute_fg),
                                    )
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        cx.stop_propagation();
                                        this.toggle_call_mute(cx);
                                    })),
                                mute_st,
                            ))
                            .child(frame_pace::bind_interactive(
                                div()
                                    .id("mini-call-end")
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .px(px(11.0))
                                    .h(px(28.0))
                                    .rounded(px(end_fx.morph_radius(14.0, 8.0)))
                                    .cursor_pointer()
                                    .bg(end_bg)
                                    .child(
                                        gpui_kit_material::icons::Icon::from(Symbol::CALL_END)
                                            .size(px(15.0))
                                            .color(color(ColorRole::ON_ERROR)),
                                    )
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        cx.stop_propagation();
                                        this.end_voice_call(window, cx);
                                    })),
                                end_st,
                            )),
                    ),
                pill_st,
            ))
            .into_any_element(),
    )
}

/// Full expanded M3 Expressive Private & Group Voice Call Stage Overlay.
pub fn render_voice_call_overlay(
    app: &HushpeerApp,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> Option<AnyElement> {
    let expanded_open = app.active_call.as_ref().is_some_and(|c| !c.minimized);
    let stage_t = motion::token_value(
        "voice-call-stage-t",
        if expanded_open { 1.0 } else { 0.0 },
        MotionToken::DefaultSpatial,
        window,
        cx,
    );
    let stage_a = motion::token_value(
        "voice-call-stage-a",
        if expanded_open { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);

    if stage_t <= 0.015 {
        return None;
    }
    let call = app.active_call.as_ref()?;
    // Keep live call audio equalizers animating continuously at native display VSync Hz
    if call.connected && !call.minimized {
        frame_pace::request_vsync_frame(window, cx);
    }
    let lift_y = ((1.0 - stage_t) * 24.0).clamp(-10.0, 28.0);
    let timer = format_call_timer(call);
    let card_w = if call.is_group || call.is_video {
        (app.last_viewport_w - 32.0).clamp(320.0, 580.0)
    } else {
        (app.last_viewport_w - 32.0).clamp(300.0, 420.0)
    };

    let body: AnyElement = if call.is_video {
        if call.is_group {
            render_group_video_body(call, &timer)
        } else {
            render_private_video_body(call, &timer)
        }
    } else if call.is_group {
        render_group_call_body(call, &timer)
    } else {
        render_private_call_body(call, &timer)
    };

    let muted = call.muted;
    let speaker = call.speaker_on;
    let is_group = call.is_group;
    let is_video = call.is_video;
    let camera_on = call.camera_on;

    Some(
        div()
            .id("voice-call-scrim")
            .occlude()
            .absolute()
            .inset_0()
            .flex()
            .items_center()
            .justify_center()
            .px(px(16.0))
            .bg(gpui::black().opacity(0.48 * stage_a))
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_scroll(|_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .flex()
                    .flex_col()
                    .w(px(card_w))
                    .mt(px(lift_y))
                    .opacity(stage_a)
                    .p(px(22.0))
                    .gap(px(20.0))
                    .rounded(px(28.0))
                    .bg(color(ColorRole::SURFACE_CONTAINER_HIGH))
                    .border_1()
                    .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.42))
                    .shadow(elevation::level(5))
                    // Header strip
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
                                    .px(px(12.0))
                                    .py(px(5.0))
                                    .rounded_full()
                                    .bg(color(ColorRole::PRIMARY_CONTAINER))
                                    .child(
                                        div()
                                            .size(px(7.5))
                                            .rounded_full()
                                            .bg(color(ColorRole::PRIMARY))
                                            .with_animation(
                                                "call-hdr-pulse",
                                                Animation::new(Duration::from_millis(900)).repeat(),
                                                |el, t| {
                                                    let s = (t * std::f32::consts::TAU).sin().abs();
                                                    el.opacity(0.35 + 0.65 * s)
                                                },
                                            ),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(10.5))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(color(ColorRole::ON_PRIMARY_CONTAINER))
                                            .child(if is_video {
                                                if is_group {
                                                    format!(
                                                        "GROUP VIDEO · {} IN CALL",
                                                        call.participants.len()
                                                    )
                                                } else {
                                                    "PRIVATE VIDEO CALL".to_string()
                                                }
                                            } else if is_group {
                                                format!(
                                                    "GROUP VOICE · {} IN CALL",
                                                    call.participants.len()
                                                )
                                            } else {
                                                "PRIVATE VOICE CALL".to_string()
                                            }),
                                    ),
                            )
                            .child(
                                IconButton::new(
                                    "call-minimize-btn",
                                    Symbol::KEYBOARD_ARROW_DOWN,
                                    "Minimize call to chat",
                                )
                                .variant(IconButtonVariant::Tonal)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.toggle_call_minimize(cx);
                                })),
                            ),
                    )
                    // Main private / group stage body
                    .child(body)
                    // Bottom expressive call control dock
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
                                    .gap(px(12.0))
                                    .px(px(14.0))
                                    .py(px(10.0))
                                    .rounded_full()
                                    .bg(color(ColorRole::SURFACE_CONTAINER))
                                    .border_1()
                                    .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.32))
                                    // Mute toggle
                                    .child(
                                        call_action_btn(
                                            "call-mute-btn",
                                            if muted { Symbol::MIC_OFF } else { Symbol::MIC },
                                            if muted { "Muted" } else { "Mute" },
                                            color(ColorRole::SURFACE_CONTAINER_HIGHEST),
                                            color(ColorRole::ERROR_CONTAINER),
                                            color(ColorRole::ON_SURFACE),
                                            color(ColorRole::ON_ERROR_CONTAINER),
                                            muted,
                                            52.0,
                                            window,
                                            cx,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_call_mute(cx);
                                        })),
                                    )
                                    // Camera toggle (video call or upgrade voice call to video)
                                    .child(
                                        call_action_btn(
                                            "call-cam-btn",
                                            if camera_on && is_video {
                                                Symbol::VIDEOCAM
                                            } else {
                                                Symbol::named("videocam_off")
                                                    .unwrap_or(Symbol::VIDEOCAM)
                                            },
                                            if camera_on && is_video {
                                                "Camera"
                                            } else {
                                                "Cam Off"
                                            },
                                            color(ColorRole::SURFACE_CONTAINER_HIGHEST),
                                            color(ColorRole::PRIMARY_CONTAINER),
                                            color(ColorRole::ON_SURFACE),
                                            color(ColorRole::ON_PRIMARY_CONTAINER),
                                            camera_on && is_video,
                                            52.0,
                                            window,
                                            cx,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_call_camera(cx);
                                        })),
                                    )
                                    // Speaker toggle
                                    .child(
                                        call_action_btn(
                                            "call-spk-btn",
                                            if speaker {
                                                Symbol::VOLUME_UP
                                            } else {
                                                Symbol::VOLUME_OFF
                                            },
                                            if speaker { "Speaker" } else { "Quiet" },
                                            color(ColorRole::SURFACE_CONTAINER_HIGHEST),
                                            color(ColorRole::SECONDARY_CONTAINER),
                                            color(ColorRole::ON_SURFACE),
                                            color(ColorRole::ON_SECONDARY_CONTAINER),
                                            speaker,
                                            52.0,
                                            window,
                                            cx,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_call_speaker(cx);
                                        })),
                                    )
                                    // Minimize to keep texting
                                    .child(
                                        call_action_btn(
                                            "call-chat-btn",
                                            Symbol::FORUM,
                                            "Chat",
                                            color(ColorRole::SURFACE_CONTAINER_HIGHEST),
                                            color(ColorRole::SURFACE_CONTAINER_HIGHEST),
                                            color(ColorRole::ON_SURFACE),
                                            color(ColorRole::ON_SURFACE),
                                            false,
                                            52.0,
                                            window,
                                            cx,
                                        )
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.toggle_call_minimize(cx);
                                        })),
                                    )
                                    // End / Leave call
                                    .child(
                                        call_action_btn(
                                            "call-end-btn",
                                            Symbol::CALL_END,
                                            if is_group { "Leave" } else { "End" },
                                            color(ColorRole::ERROR),
                                            color(ColorRole::ERROR),
                                            color(ColorRole::ON_ERROR),
                                            color(ColorRole::ON_ERROR),
                                            false,
                                            70.0,
                                            window,
                                            cx,
                                        )
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.end_voice_call(window, cx);
                                        })),
                                    ),
                            ),
                    ),
            )
            .into_any_element(),
    )
}

fn render_private_call_body(call: &ActiveVoiceCall, timer: &str) -> AnyElement {
    let peer = call
        .participants
        .iter()
        .find(|p| p.name != "You")
        .or_else(|| call.participants.first());
    let (initials, slot, speaking) = peer
        .map(|p| (p.initials.clone(), p.tone_slot, p.speaking))
        .unwrap_or_else(|| ("DM".into(), 1, false));
    let connected = call.connected;
    let elapsed_sec = call.started_at.elapsed().as_secs_f32();

    div()
        .flex()
        .flex_col()
        .items_center()
        .w_full()
        .py(px(8.0))
        .gap(px(14.0))
        // Hero avatar with animated pulsing voice rings
        .child(
            div()
                .relative()
                .flex()
                .items_center()
                .justify_center()
                .size(px(138.0))
                .child(
                    div()
                        .absolute()
                        .size(px(136.0))
                        .rounded_full()
                        .bg(color(ColorRole::PRIMARY).opacity(if speaking || !connected {
                            0.18
                        } else {
                            0.06
                        }))
                        .with_animation(
                            "priv-call-ring-outer",
                            Animation::new(Duration::from_millis(1400)).repeat(),
                            move |el, t| {
                                let s = (t * std::f32::consts::TAU).sin().abs();
                                let sz = 116.0 + 22.0 * s;
                                let op = if speaking || !connected {
                                    0.12 + 0.20 * (1.0 - s)
                                } else {
                                    0.05
                                };
                                el.size(px(sz)).opacity(op)
                            },
                        ),
                )
                .child(
                    div()
                        .absolute()
                        .size(px(114.0))
                        .rounded_full()
                        .border_2()
                        .border_color(color(ColorRole::PRIMARY).opacity(if speaking {
                            0.72
                        } else {
                            0.25
                        })),
                )
                .child(render_tonal_avatar(
                    "priv-call-av",
                    initials,
                    slot,
                    92.0,
                    Some(color(ColorRole::SURFACE_CONTAINER_HIGH)),
                )),
        )
        // Name + live encrypted timer
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(4.0))
                .child(
                    div()
                        .font_family(crate::brand_font_family())
                        .text_size(px(24.0))
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .text_color(color(ColorRole::ON_SURFACE))
                        .text_center()
                        .child(crate::render_name(&call.title)),
                )
                .child(
                    div()
                        .text_size(px(12.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if connected {
                            color(ColorRole::PRIMARY)
                        } else {
                            color(ColorRole::ON_SURFACE_VARIANT)
                        })
                        .child(if connected {
                            format!("{timer} · End-to-end encrypted")
                        } else {
                            timer.to_string()
                        }),
                ),
        )
        // Live 12-bar voice meter
        .child(
            div()
                .flex()
                .items_center()
                .justify_center()
                .h(px(28.0))
                .gap(px(4.0))
                .children((0..12).map(|i| {
                    let phase = frame_pace::live_voice_bar_level(elapsed_sec, i, 12);
                    let h = if connected && (speaking || !call.muted) {
                        (5.0 + 19.0 * phase).clamp(5.0, 24.0)
                    } else {
                        5.0
                    };
                    div()
                        .w(px(3.5))
                        .h(px(h))
                        .rounded_full()
                        .bg(color(ColorRole::PRIMARY).opacity(if connected { 0.85 } else { 0.35 }))
                })),
        )
        .into_any_element()
}

fn render_group_call_body(call: &ActiveVoiceCall, timer: &str) -> AnyElement {
    let connected = call.connected;
    let count = call.participants.len();

    div()
        .flex()
        .flex_col()
        .items_center()
        .w_full()
        .gap(px(14.0))
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(3.0))
                .child(
                    div()
                        .font_family(crate::brand_font_family())
                        .text_size(px(21.5))
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .text_color(color(ColorRole::ON_SURFACE))
                        .text_center()
                        .child(crate::render_name(&call.title)),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if connected {
                            color(ColorRole::PRIMARY)
                        } else {
                            color(ColorRole::ON_SURFACE_VARIANT)
                        })
                        .child(if connected {
                            format!("{count} in voice · {timer} · End-to-end encrypted")
                        } else {
                            timer.to_string()
                        }),
                ),
        )
        // Responsive 3-column expressive speaker tile grid
        .child(
            div()
                .grid()
                .grid_cols(3)
                .w_full()
                .gap(px(10.0))
                .children(call.participants.iter().enumerate().map(|(i, p)| {
                    let is_speaking = connected && p.speaking && !p.muted;
                    div()
                        .id(("grp-call-p", i))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .p(px(12.0))
                        .gap(px(7.0))
                        .rounded(px(20.0))
                        .bg(if is_speaking {
                            color(ColorRole::SECONDARY_CONTAINER)
                        } else {
                            color(ColorRole::SURFACE_CONTAINER)
                        })
                        .border_2()
                        .border_color(if is_speaking {
                            color(ColorRole::PRIMARY)
                        } else {
                            color(ColorRole::OUTLINE_VARIANT).opacity(0.28)
                        })
                        .child(
                            div()
                                .relative()
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(render_tonal_avatar(
                                    ("gc-av", p.user_id.0),
                                    p.initials.clone(),
                                    p.tone_slot,
                                    48.0,
                                    None,
                                ))
                                .when(p.muted, |d| {
                                    d.child(
                                        div()
                                            .absolute()
                                            .right(px(-3.0))
                                            .bottom(px(-3.0))
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .size(px(20.0))
                                            .rounded_full()
                                            .bg(color(ColorRole::ERROR_CONTAINER))
                                            .child(
                                                gpui_kit_material::icons::Icon::from(
                                                    Symbol::MIC_OFF,
                                                )
                                                .size(px(11.5))
                                                .color(color(ColorRole::ON_ERROR_CONTAINER)),
                                            ),
                                    )
                                }),
                        )
                        .child(
                            div()
                                .max_w_full()
                                .overflow_hidden()
                                .whitespace_nowrap()
                                .text_ellipsis()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(color(ColorRole::ON_SURFACE))
                                .child(crate::render_name(&p.name)),
                        )
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(4.0))
                                .when(is_speaking, |d| {
                                    d.child(
                                        div()
                                            .size(px(6.0))
                                            .rounded_full()
                                            .bg(color(ColorRole::PRIMARY)),
                                    )
                                })
                                .child(
                                    div()
                                        .text_size(px(10.0))
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_color(if is_speaking {
                                            color(ColorRole::PRIMARY)
                                        } else {
                                            color(ColorRole::ON_SURFACE_VARIANT)
                                        })
                                        .child(if p.muted {
                                            "Muted"
                                        } else if is_speaking {
                                            "Speaking"
                                        } else {
                                            "Connected"
                                        }),
                                ),
                        )
                })),
        )
        .into_any_element()
}

fn render_private_video_body(call: &ActiveVoiceCall, timer: &str) -> AnyElement {
    let peer = call
        .participants
        .iter()
        .find(|p| p.name != "You")
        .or_else(|| call.participants.first());
    let (initials, slot, speaking) = peer
        .map(|p| (p.initials.clone(), p.tone_slot, p.speaking))
        .unwrap_or_else(|| ("DM".into(), 1, false));
    let connected = call.connected;
    let elapsed_sec = call.started_at.elapsed().as_secs_f32();
    let cam_on = call.camera_on;

    div()
        .flex()
        .flex_col()
        .items_center()
        .w_full()
        .gap(px(12.0))
        // 16:9 Live Video Stage with floating PiP self-camera tile
        .child(
            div()
                .relative()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .w_full()
                .h(px(292.0))
                .rounded(px(22.0))
                .overflow_hidden()
                .bg(color(ColorRole::SURFACE_CONTAINER_LOWEST))
                .border_1()
                .border_color(color(ColorRole::PRIMARY).opacity(if speaking { 0.65 } else { 0.28 }))
                // Subtle ambient studio camera gradient orb
                .child(
                    div()
                        .absolute()
                        .top(px(-40.0))
                        .left(px(-30.0))
                        .size(px(240.0))
                        .rounded_full()
                        .bg(color(ColorRole::PRIMARY).opacity(0.14)),
                )
                .child(
                    div()
                        .absolute()
                        .bottom(px(-50.0))
                        .right(px(-20.0))
                        .size(px(220.0))
                        .rounded_full()
                        .bg(color(ColorRole::TERTIARY).opacity(0.12)),
                )
                // Top-left live HD status pill
                .child(
                    div()
                        .absolute()
                        .top(px(12.0))
                        .left(px(12.0))
                        .flex()
                        .items_center()
                        .gap(px(6.0))
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded_full()
                        .bg(gpui::black().opacity(0.42))
                        .child(
                            gpui_kit_material::icons::Icon::from(Symbol::VIDEOCAM)
                                .size(px(13.0))
                                .color(color(ColorRole::PRIMARY)),
                        )
                        .child(
                            div()
                                .text_size(px(10.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(gpui::white())
                                .child(if connected { "HD · E2EE" } else { "Connecting..." }),
                        ),
                )
                // Remote participant center stage
                .child(
                    div()
                        .relative()
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(10.0))
                        .child(render_tonal_avatar(
                            "vid-call-av",
                            initials,
                            slot,
                            88.0,
                            Some(color(ColorRole::SURFACE_CONTAINER_LOWEST)),
                        ))
                        .child(
                            div()
                                .font_family(crate::brand_font_family())
                                .text_size(px(21.0))
                                .font_weight(FontWeight::EXTRA_BOLD)
                                .text_color(color(ColorRole::ON_SURFACE))
                                .text_center()
                                .child(crate::render_name(&call.title)),
                        )
                        .child(
                            div()
                                .text_size(px(12.0))
                                .font_weight(FontWeight::SEMIBOLD)
                                .text_color(if connected {
                                    color(ColorRole::PRIMARY)
                                } else {
                                    color(ColorRole::ON_SURFACE_VARIANT)
                                })
                                .child(timer.to_string()),
                        ),
                )
                // Subtle audio activity visualizer along bottom-left
                .child(
                    div()
                        .absolute()
                        .left(px(14.0))
                        .bottom(px(14.0))
                        .flex()
                        .items_end()
                        .gap(px(3.0))
                        .h(px(20.0))
                        .children((0..8).map(|i| {
                            let phase = frame_pace::live_voice_bar_level(elapsed_sec, i, 8);
                            let h = if connected && (speaking || !call.muted) {
                                (4.0 + 14.0 * phase).clamp(4.0, 18.0)
                            } else {
                                4.0
                            };
                            div()
                                .w(px(3.0))
                                .h(px(h))
                                .rounded_full()
                                .bg(color(ColorRole::PRIMARY).opacity(0.85))
                        })),
                )
                // Floating PiP Self-Camera preview in bottom-right
                .child(
                    div()
                        .absolute()
                        .right(px(12.0))
                        .bottom(px(12.0))
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .w(px(112.0))
                        .h(px(74.0))
                        .rounded(px(14.0))
                        .bg(if cam_on {
                            color(ColorRole::SECONDARY_CONTAINER).opacity(0.92)
                        } else {
                            color(ColorRole::SURFACE_CONTAINER_HIGH)
                        })
                        .border_1()
                        .border_color(color(ColorRole::OUTLINE_VARIANT).opacity(0.55))
                        .shadow(elevation::level(3))
                        .gap(px(3.0))
                        .child(
                            gpui_kit_material::icons::Icon::from(if cam_on {
                                Symbol::VIDEOCAM
                            } else {
                                Symbol::named("videocam_off").unwrap_or(Symbol::VIDEOCAM)
                            })
                            .size(px(18.0))
                            .color(if cam_on {
                                color(ColorRole::ON_SECONDARY_CONTAINER)
                            } else {
                                color(ColorRole::ON_SURFACE_VARIANT)
                            }),
                        )
                        .child(
                            div()
                                .text_size(px(9.5))
                                .font_weight(FontWeight::BOLD)
                                .text_color(if cam_on {
                                    color(ColorRole::ON_SECONDARY_CONTAINER)
                                } else {
                                    color(ColorRole::ON_SURFACE_VARIANT)
                                })
                                .child(if cam_on { "You · Live" } else { "Camera off" }),
                        ),
                ),
        )
        .into_any_element()
}

fn render_group_video_body(call: &ActiveVoiceCall, timer: &str) -> AnyElement {
    let connected = call.connected;
    let count = call.participants.len();
    let self_cam = call.camera_on;

    div()
        .flex()
        .flex_col()
        .items_center()
        .w_full()
        .gap(px(12.0))
        .child(
            div()
                .flex()
                .flex_col()
                .items_center()
                .gap(px(2.0))
                .child(
                    div()
                        .font_family(crate::brand_font_family())
                        .text_size(px(20.5))
                        .font_weight(FontWeight::EXTRA_BOLD)
                        .text_color(color(ColorRole::ON_SURFACE))
                        .text_center()
                        .child(crate::render_name(&call.title)),
                )
                .child(
                    div()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(if connected {
                            color(ColorRole::PRIMARY)
                        } else {
                            color(ColorRole::ON_SURFACE_VARIANT)
                        })
                        .child(if connected {
                            format!("{count} on video · {timer} · End-to-end encrypted")
                        } else {
                            timer.to_string()
                        }),
                ),
        )
        .child(
            div()
                .grid()
                .grid_cols(2)
                .w_full()
                .gap(px(10.0))
                .children(call.participants.iter().take(4).enumerate().map(|(i, p)| {
                    let is_speaking = connected && p.speaking && !p.muted;
                    let is_me = p.name == "You";
                    let cam_live = if is_me { self_cam } else { connected };
                    div()
                        .id(("grp-vid-p", i))
                        .relative()
                        .flex()
                        .flex_col()
                        .items_center()
                        .justify_center()
                        .h(px(128.0))
                        .rounded(px(18.0))
                        .overflow_hidden()
                        .bg(if cam_live {
                            color(ColorRole::SURFACE_CONTAINER_LOWEST)
                        } else {
                            color(ColorRole::SURFACE_CONTAINER)
                        })
                        .border_2()
                        .border_color(if is_speaking {
                            color(ColorRole::PRIMARY)
                        } else {
                            color(ColorRole::OUTLINE_VARIANT).opacity(0.32)
                        })
                        .when(cam_live, |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .top(px(-22.0))
                                    .right(px(-18.0))
                                    .size(px(110.0))
                                    .rounded_full()
                                    .bg(color(ColorRole::PRIMARY).opacity(0.12)),
                            )
                        })
                        .child(render_tonal_avatar(
                            ("gv-av", p.user_id.0),
                            p.initials.clone(),
                            p.tone_slot,
                            46.0,
                            None,
                        ))
                        .child(
                            div()
                                .absolute()
                                .left(px(8.0))
                                .bottom(px(8.0))
                                .flex()
                                .items_center()
                                .gap(px(5.0))
                                .px(px(8.0))
                                .py(px(3.0))
                                .rounded_full()
                                .bg(gpui::black().opacity(0.45))
                                .child(
                                    div()
                                        .text_size(px(10.5))
                                        .font_weight(FontWeight::BOLD)
                                        .text_color(gpui::white())
                                        .child(crate::render_name(&p.name)),
                                )
                                .when(p.muted, |d| {
                                    d.child(
                                        gpui_kit_material::icons::Icon::from(Symbol::MIC_OFF)
                                            .size(px(11.0))
                                            .color(color(ColorRole::ERROR)),
                                    )
                                }),
                        )
                })),
        )
        .into_any_element()
}

#[allow(clippy::too_many_arguments)]
fn call_action_btn(
    id: impl Into<ElementId>,
    symbol: Symbol,
    label: &'static str,
    idle_bg: Rgba,
    active_bg: Rgba,
    idle_fg: Rgba,
    active_fg: Rgba,
    selected: bool,
    width: f32,
    window: &mut Window,
    cx: &mut App,
) -> Stateful<Div> {
    let id = id.into();
    let (fx, st) = frame_pace::sample_interactive(id.clone(), window, cx);
    let (sel_s, sel_e) = frame_pace::sample_selected((id.clone(), "sel"), selected, window, cx);
    let base_bg = blend(idle_bg, active_bg, sel_e);
    let fg = blend(idle_fg, active_fg, sel_e);
    let bg = blend(base_bg, fg, fx.state_layer_alpha());
    let rest_r = 24.0 - 6.0 * sel_s.clamp(0.0, 1.0);
    let r = fx.morph_radius(rest_r, 12.0);

    frame_pace::bind_interactive(
        div()
            .id(id)
            .flex()
            .flex_col()
            .items_center()
            .gap(px(5.0))
            .cursor_pointer()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .w(px(width))
                    .h(px(48.0))
                    .rounded(px(r))
                    .bg(bg)
                    .child(
                        gpui_kit_material::icons::Icon::from(symbol)
                            .size(px(21.0))
                            .color(fg),
                    ),
            )
            .child(
                div()
                    .text_size(px(10.5))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(color(ColorRole::ON_SURFACE_VARIANT))
                    .child(label),
            ),
        st,
    )
}
