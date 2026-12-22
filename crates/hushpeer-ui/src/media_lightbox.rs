//! Full-window Material 3 Expressive Media Lightbox for zooming Photos & Videos.
//!
//! Features:
//! - Strokeless DX11 real-time backdrop Gaussian blur HUD pills and floating control dock
//! - Smooth `MotionToken::FastSpatial` spring zoom (`1.0x` – `4.0x`) via scroll wheel,
//!   double-click (`1.0x <-> 2.25x`), or `- / % / + / Fit` controls
//! - Click-and-drag panning when zoomed in
//! - For videos: colored `Cookie7Sided -> Cookie4Sided` `MaterialShape` Play/Pause button
//!   and a full-width draggable Material 3 Expressive wavy progress scrubber.

use crate::app::{HushpeerApp, LightboxMedia, ScrubTarget};
use crate::frame_pace;
use crate::timeline::{
    clean_media_title, render_cinema_video_canvas, render_editorial_photo_canvas,
    render_m3e_wavy_video_scrubber,
};
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::motion::{self, MotionToken};
use gpui_kit_material::shapes::{MaterialShape, ShapeKind};
use gpui_kit_material::theme::{blend, color};
use gpui_kit_material::tokens::elevation;
use std::path::PathBuf;

pub fn render_media_lightbox_overlay(
    app: &HushpeerApp,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> Option<AnyElement> {
    let is_open = app.media_lightbox.is_some();
    let stage_t = motion::token_value(
        "media-lb-open-t",
        if is_open { 1.0 } else { 0.0 },
        MotionToken::DefaultSpatial,
        window,
        cx,
    );
    let stage_a = motion::token_value(
        "media-lb-open-a",
        if is_open { 1.0 } else { 0.0 },
        MotionToken::FastEffects,
        window,
        cx,
    )
    .clamp(0.0, 1.0);
    if stage_t <= 0.015 && stage_a <= 0.015 {
        return None;
    }
    let lb = app
        .media_lightbox
        .as_ref()
        .or(app.last_media_lightbox.as_ref())?
        .clone();
    let msg_id = lb.msg_id;
    let scale = window.scale_factor();
    let vp = window.viewport_size();
    let vp_w = f32::from(vp.width).max(420.0);
    let vp_h = f32::from(vp.height).max(360.0);

    let smooth_zoom = motion::token_value(
        "media-lb-zoom",
        lb.zoom,
        MotionToken::FastSpatial,
        window,
        cx,
    )
    .clamp(1.0, 4.4);
    let is_zoomed = lb.zoom > 1.02;
    let (_, zoomed_e) = frame_pace::sample_selected("lb-zoomed-state", is_zoomed, window, cx);
    let zoom_pct = (lb.zoom * 100.0).round() as u32;

    let is_video = matches!(lb.media, LightboxMedia::Video { .. });
    let aspect = if is_video { 16.0 / 9.0 } else { 16.0 / 10.0 };
    let max_stage_w = (vp_w - 88.0).clamp(300.0, 940.0);
    let max_stage_h = (vp_h - if is_video { 236.0 } else { 190.0 }).clamp(200.0, 560.0);
    let (base_stage_w, base_stage_h) = if max_stage_w / max_stage_h > aspect {
        (max_stage_h * aspect, max_stage_h)
    } else {
        (max_stage_w, max_stage_w / aspect)
    };
    let enter_scale = (0.90 + 0.10 * stage_t).clamp(0.86, 1.04);
    let stage_w = base_stage_w * enter_scale;
    let stage_h = base_stage_h * enter_scale;
    let stage_lift_y = ((1.0 - stage_t) * 18.0).clamp(-8.0, 22.0);
    let dock_lift_y = ((1.0 - stage_t) * 24.0).clamp(-6.0, 28.0);

    let zoomed_w = stage_w * smooth_zoom;
    let zoomed_h = stage_h * smooth_zoom;
    let max_pan_x = ((zoomed_w - stage_w) * 0.5).max(0.0);
    let max_pan_y = ((zoomed_h - stage_h) * 0.5).max(0.0);
    let pan_x = lb.pan_x.clamp(-max_pan_x, max_pan_x);
    let pan_y = lb.pan_y.clamp(-max_pan_y, max_pan_y);
    let offset_x = (stage_w - zoomed_w) * 0.5 + pan_x;
    let offset_y = (stage_h - zoomed_h) * 0.5 + pan_y;

    let hud_blur = crate::backdrop_blur_bg(rgba(0x16182078).into(), 18.0, scale);
    let pill_blur = crate::backdrop_blur_bg(rgba(0x1c1e266e).into(), 15.0, scale);

    let zoom_in_sym = Symbol::named("zoom_in").unwrap_or(Symbol::ADD);
    let zoom_out_sym = Symbol::named("zoom_out")
        .or_else(|| Symbol::named("remove"))
        .unwrap_or(Symbol::CLOSE);
    let fit_sym = Symbol::named("fit_screen").unwrap_or(Symbol::REFRESH);

    let (title, meta_label, meta_icon) = match &lb.media {
        LightboxMedia::Photo {
            name, size_label, ..
        } => (
            clean_media_title(name),
            format!("Photo · {size_label}"),
            Symbol::IMAGE,
        ),
        LightboxMedia::Video {
            name,
            size_label,
            duration_sec,
            ..
        } => (
            clean_media_title(name),
            format!(
                "Video · {:01}:{:02} · {size_label}",
                duration_sec / 60,
                duration_sec % 60
            ),
            Symbol::VIDEOCAM,
        ),
    };

    // Active video playback state when inspecting a video
    let video_info = match &lb.media {
        LightboxMedia::Video { duration_sec, .. } => {
            let dur = (*duration_sec).max(1);
            let pb = app
                .video_playback
                .as_ref()
                .filter(|vp| vp.msg_id == msg_id);
            let is_playing = pb.is_some_and(|vp| vp.playing);
            let elapsed_ms = pb.map_or(0.0, |vp| vp.live_elapsed_ms());
            let total_ms = (dur as f32) * 1000.0;
            let progress = (elapsed_ms / total_ms).clamp(0.0, 1.0);
            let elapsed_sec = ((elapsed_ms / 1000.0).floor() as u16).min(dur);
            let is_dragging = matches!(
                app.active_scrub_drag.map(|d| d.target),
                Some(ScrubTarget::Video { msg_id: id, .. }) if id == msg_id
            );
            Some((
                dur,
                is_playing,
                progress,
                elapsed_sec,
                elapsed_ms / 1000.0,
                is_dragging,
            ))
        }
        LightboxMedia::Photo { .. } => None,
    };

    let stage_content: AnyElement = match &lb.media {
        LightboxMedia::Photo { path, is_out, .. } => {
            let has_real_file = !path.is_empty() && PathBuf::from(path).exists();
            if has_real_file {
                img(PathBuf::from(path))
                    .size_full()
                    .object_fit(ObjectFit::Contain)
                    .into_any_element()
            } else {
                render_editorial_photo_canvas(msg_id, *is_out)
            }
        }
        LightboxMedia::Video { .. } => {
            let is_playing = video_info.is_some_and(|(_, playing, ..)| playing);
            render_cinema_video_canvas(msg_id, is_playing)
        }
    };

    // Build video playback strip for the floating bottom control dock
    let video_dock_row: Option<AnyElement> = video_info.map(
        |(duration_sec, is_playing, progress, elapsed_sec, live_sec, is_dragging)| {
            let view = cx.entity().clone();
            let play_shape = if is_playing {
                ShapeKind::Cookie4Sided
            } else {
                ShapeKind::Cookie7Sided
            };
            let elapsed_str = format!("{:01}:{:02}", elapsed_sec / 60, elapsed_sec % 60);
            let total_str = format!("{:01}:{:02}", duration_sec / 60, duration_sec % 60);

            let wavy = render_m3e_wavy_video_scrubber(
                "lb-vid-wavy",
                msg_id,
                duration_sec,
                is_playing,
                progress,
                live_sec,
                is_dragging,
                28.0,
                view,
                window,
                cx,
            );

            div()
                .flex()
                .items_center()
                .gap(px(12.0))
                .w_full()
                // Colored opaque Material Shape Play/Pause button (Cookie7Sided -> Cookie4Sided)
                .child({
                    let (vp_im, vp_state) =
                        frame_pace::sample_interactive("lb-vid-play", window, cx);
                    let shape_sz = (44.0 + 2.0 * vp_im.hover - 3.5 * vp_im.press).clamp(39.0, 47.0);
                    frame_pace::bind_interactive(
                        div()
                            .id("lb-vid-play")
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .flex_shrink_0()
                            .size(px(44.0))
                            .cursor_pointer()
                            .child(
                                div()
                                    .absolute()
                                    .size(px((shape_sz * 0.68).max(24.0)))
                                    .rounded_full()
                                    .bg(color(ColorRole::PRIMARY))
                                    .shadow(elevation::level(2)),
                            )
                            .child(
                                MaterialShape::new(("lb-play-shape", msg_id.0), play_shape)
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
                                    .when(!is_playing, |d| d.pl(px(1.5)))
                                    .child(
                                        gpui_kit_material::icons::Icon::from(if is_playing {
                                            Symbol::PAUSE
                                        } else {
                                            Symbol::PLAY_ARROW
                                        })
                                        .size(px(22.0))
                                        .color(color(ColorRole::ON_PRIMARY)),
                                    ),
                            ),
                        vp_state,
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_video_play(msg_id, duration_sec, cx);
                    }))
                })
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(36.0))
                        .text_size(px(11.5))
                        .font_weight(FontWeight::BOLD)
                        .text_color(rgb(0xf4f2ff))
                        .child(elapsed_str),
                )
                .child(div().flex_1().min_w_0().child(wavy))
                .child(
                    div()
                        .flex_shrink_0()
                        .w(px(36.0))
                        .text_right()
                        .text_size(px(11.5))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(rgba(0xf4f2ffaa))
                        .child(total_str),
                )
                .into_any_element()
        },
    );

    // Optional center Play overlay on Video stage while paused and unzoomed
    let center_video_play = video_info.and_then(|(duration_sec, is_playing, ..)| {
        (!is_playing).then(|| {
            let (sp_im, sp_state) = frame_pace::sample_interactive("lb-stage-play", window, cx);
            let shape_sz = (72.0 + 3.5 * sp_im.hover - 6.0 * sp_im.press).clamp(64.0, 77.0);
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    frame_pace::bind_interactive(
                        div()
                            .id("lb-stage-play")
                            .relative()
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(72.0))
                            .cursor_pointer()
                            .child(
                                div()
                                    .absolute()
                                    .size(px((shape_sz * 0.70).max(40.0)))
                                    .rounded_full()
                                    .bg(color(ColorRole::PRIMARY))
                                    .shadow(elevation::level(3)),
                            )
                            .child(
                                MaterialShape::new(
                                    ("lb-stage-play-shape", msg_id.0),
                                    ShapeKind::Cookie7Sided,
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
                                    .pl(px(3.0))
                                    .child(
                                        gpui_kit_material::icons::Icon::from(Symbol::PLAY_ARROW)
                                            .size(px(34.0))
                                            .color(color(ColorRole::ON_PRIMARY)),
                                    ),
                            ),
                        sp_state,
                    )
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.toggle_video_play(msg_id, duration_sec, cx);
                    })),
                )
        })
    });

    let cur_zoom = lb.zoom;
    let cur_pan_x = lb.pan_x;
    let cur_pan_y = lb.pan_y;

    let (close_fx, close_st) = frame_pace::sample_interactive("lb-close-btn", window, cx);
    let (zout_fx, zout_st) = frame_pace::sample_interactive("lb-zoom-out", window, cx);
    let (zrst_fx, zrst_st) = frame_pace::sample_interactive("lb-zoom-reset", window, cx);
    let (zin_fx, zin_st) = frame_pace::sample_interactive("lb-zoom-in", window, cx);
    let (zfit_fx, zfit_st) = frame_pace::sample_interactive("lb-zoom-fit", window, cx);

    let zout_bg = gpui::white().opacity(
        (if cur_zoom > 1.02 { 0.14 } else { 0.06 } + zout_fx.state_layer_alpha() * 0.8)
            .clamp(0.06, 0.34),
    );
    let zrst_bg = gpui::white().opacity((0.10 + zrst_fx.state_layer_alpha() * 0.85).clamp(0.10, 0.30));
    let zin_bg = gpui::white().opacity(
        (if cur_zoom < 3.95 { 0.14 } else { 0.06 } + zin_fx.state_layer_alpha() * 0.8)
            .clamp(0.06, 0.34),
    );
    let fit_idle_rgba: Rgba = rgba(0xffffff24).into();
    let fit_base = blend(fit_idle_rgba, color(ColorRole::PRIMARY), zoomed_e);
    let fit_bg = blend(fit_base, rgb(0xffffff).into(), zfit_fx.state_layer_alpha() * 0.9);
    let fit_fg = blend(rgb(0xffffff).into(), color(ColorRole::ON_PRIMARY), zoomed_e);

    Some(
        div()
            .id("media-lightbox-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .bg(rgba(0x07080de8).opacity(stage_a))
            .flex()
            .flex_col()
            .items_center()
            .justify_between()
            .px(px(22.0))
            .py(px(18.0))
            .on_scroll(cx.listener(|this, e: &ScrollEvent, _, cx| {
                cx.stop_propagation();
                let dy = match e.delta {
                    ScrollDelta::Lines(d) => d.y,
                    ScrollDelta::Pixels(d) => f32::from(d.y) / 36.0,
                };
                if dy.abs() > 0.01 {
                    let cur = this.media_lightbox.as_ref().map_or(1.0, |l| l.zoom);
                    let step = if dy > 0.0 { 0.25 } else { -0.25 };
                    this.set_lightbox_zoom(cur + step, cx);
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.close_media_lightbox(cx);
            }))
            // Top floating HUD header (strokeless blurred pills)
            .child(
                div()
                    .w_full()
                    .max_w(px(960.0))
                    .opacity(stage_a)
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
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
                                    .gap(px(6.0))
                                    .px(px(12.0))
                                    .py(px(6.0))
                                    .rounded_full()
                                    .bg(pill_blur)
                                    .child(
                                        gpui_kit_material::icons::Icon::from(meta_icon)
                                            .size(px(14.5))
                                            .color(rgb(0xf6f4ff)),
                                    )
                                    .child(
                                        div()
                                            .text_size(px(11.5))
                                            .font_weight(FontWeight::SEMIBOLD)
                                            .text_color(rgb(0xf6f4ff))
                                            .child(meta_label),
                                    ),
                            )
                            .child(
                                div()
                                    .min_w_0()
                                    .overflow_hidden()
                                    .whitespace_nowrap()
                                    .text_ellipsis()
                                    .text_size(px(14.0))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(rgb(0xffffff))
                                    .child(crate::render_name(&title)),
                            ),
                    )
                    .child(frame_pace::bind_interactive(
                        div()
                            .id("lb-close-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(38.0))
                            .rounded(px(close_fx.morph_radius(19.0, 11.0)))
                            .bg(pill_blur)
                            .opacity((1.0 - close_fx.hover * 0.08 - close_fx.press.clamp(0.0, 1.0) * 0.08).clamp(0.82, 1.0))
                            .cursor_pointer()
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_media_lightbox(cx);
                            }))
                            .child(
                                gpui_kit_material::icons::Icon::from(Symbol::CLOSE)
                                    .size(px(20.0))
                                    .color(rgb(0xffffff)),
                            ),
                        close_st,
                    )),
            )
            // Center interactive zoomable & pannable media stage
            .child(
                div()
                    .id("lb-media-stage")
                    .relative()
                    .mt(px(stage_lift_y))
                    .opacity(stage_a)
                    .w(px(stage_w))
                    .h(px(stage_h))
                    .rounded(px(16.0))
                    .overflow_hidden()
                    .bg(rgb(0x0b0b12))
                    .shadow(elevation::level(4))
                    .when(is_zoomed, |d| d.cursor_grab())
                    .when(!is_zoomed, |d| d.cursor_pointer())
                    .on_mouse_down(MouseButton::Left, cx.listener(move |this, e: &MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        if let Some(lb) = this.media_lightbox.as_mut() {
                            if lb.zoom > 1.02 {
                                lb.dragging_pan = Some((
                                    f32::from(e.position.x),
                                    f32::from(e.position.y),
                                    cur_pan_x,
                                    cur_pan_y,
                                ));
                                cx.notify();
                            }
                        }
                    }))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                        if let Some(lb) = this.media_lightbox.as_mut() {
                            if lb.dragging_pan.take().is_some() {
                                cx.notify();
                            }
                        }
                    }))
                    .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| {
                        cx.stop_propagation();
                        if e.click_count() >= 2 {
                            let target = if cur_zoom > 1.15 { 1.0 } else { 2.25 };
                            this.set_lightbox_zoom(target, cx);
                        }
                    }))
                    .child(
                        div()
                            .absolute()
                            .left(px(offset_x))
                            .top(px(offset_y))
                            .w(px(zoomed_w))
                            .h(px(zoomed_h))
                            .child(stage_content),
                    )
                    .children(center_video_play)
                    // Subtle live zoom badge in top-right corner of media frame when zoomed
                    .when(zoomed_e > 0.02, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(12.0))
                                .right(px(12.0))
                                .opacity(zoomed_e)
                                .px(px(10.0))
                                .py(px(4.0))
                                .rounded_full()
                                .bg(pill_blur)
                                .text_size(px(11.0))
                                .font_weight(FontWeight::BOLD)
                                .text_color(rgb(0xffffff))
                                .child(format!("{zoom_pct}%")),
                        )
                    }),
            )
            // Bottom floating strokeless frosted-blur Material 3 Expressive control dock
            .child(
                div()
                    .mb(px(-dock_lift_y.max(0.0) * 0.4))
                    .opacity(stage_a)
                    .w(px(if is_video {
                        base_stage_w.clamp(340.0, 680.0)
                    } else {
                        424.0
                    }))
                    .px(px(16.0))
                    .py(px(12.0))
                    .rounded(px(28.0))
                    .bg(hud_blur)
                    .flex()
                    .flex_col()
                    .gap(px(10.0))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .children(video_dock_row)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_between()
                            .gap(px(10.0))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(6.0))
                                    // Zoom out (-)
                                    .child(frame_pace::bind_interactive(
                                        div()
                                            .id("lb-zoom-out")
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .size(px(34.0))
                                            .rounded(px(zout_fx.morph_radius(17.0, 10.0)))
                                            .bg(zout_bg)
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.set_lightbox_zoom(cur_zoom - 0.5, cx);
                                            }))
                                            .child(
                                                gpui_kit_material::icons::Icon::from(zoom_out_sym)
                                                    .size(px(18.0))
                                                    .color(gpui::white().opacity(
                                                        if cur_zoom > 1.02 { 0.96 } else { 0.42 },
                                                    )),
                                            ),
                                        zout_st,
                                    ))
                                    // Percentage readout (click resets to 100%)
                                    .child(frame_pace::bind_interactive(
                                        div()
                                            .id("lb-zoom-reset")
                                            .px(px(11.0))
                                            .py(px(5.0))
                                            .rounded(px(zrst_fx.morph_radius(14.0, 9.0)))
                                            .bg(zrst_bg)
                                            .cursor_pointer()
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(0xffffff))
                                            .child(format!("{zoom_pct}%"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.set_lightbox_zoom(1.0, cx);
                                            })),
                                        zrst_st,
                                    ))
                                    // Zoom in (+)
                                    .child(frame_pace::bind_interactive(
                                        div()
                                            .id("lb-zoom-in")
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .size(px(34.0))
                                            .rounded(px(zin_fx.morph_radius(17.0, 10.0)))
                                            .bg(zin_bg)
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.set_lightbox_zoom(cur_zoom + 0.5, cx);
                                            }))
                                            .child(
                                                gpui_kit_material::icons::Icon::from(zoom_in_sym)
                                                    .size(px(18.0))
                                                    .color(gpui::white().opacity(
                                                        if cur_zoom < 3.95 { 0.96 } else { 0.42 },
                                                    )),
                                            ),
                                        zin_st,
                                    ))
                                    // Quick 2x / Fit pill
                                    .child(frame_pace::bind_interactive(
                                        div()
                                            .id("lb-zoom-fit")
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .px(px(11.0))
                                            .py(px(6.0))
                                            .rounded(px(zfit_fx.morph_radius(16.0, 10.0)))
                                            .bg(fit_bg)
                                            .cursor_pointer()
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                let target = if is_zoomed { 1.0 } else { 2.0 };
                                                this.set_lightbox_zoom(target, cx);
                                            }))
                                            .child(
                                                gpui_kit_material::icons::Icon::from(fit_sym)
                                                    .size(px(14.5))
                                                    .color(fit_fg),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(fit_fg)
                                                    .child(if is_zoomed { "Fit" } else { "2×" }),
                                            ),
                                        zfit_st,
                                    )),
                            )
                            .child(
                                div()
                                    .text_size(px(11.0))
                                    .text_color(rgba(0xe8e4f499))
                                    .child(if is_zoomed {
                                        "Drag to pan · Scroll to zoom"
                                    } else {
                                        "Scroll or double-click to zoom"
                                    }),
                            ),
                    ),
            )
            .into_any_element(),
    )
}
