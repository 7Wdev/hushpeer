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
use crate::timeline::{
    clean_media_title, render_cinema_video_canvas, render_editorial_photo_canvas,
    render_m3e_wavy_video_scrubber,
};
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::motion::{self, MotionToken};
use gpui_kit_material::shapes::{MaterialShape, ShapeKind};
use gpui_kit_material::theme::color;
use gpui_kit_material::tokens::elevation;
use std::path::PathBuf;

pub fn render_media_lightbox_overlay(
    app: &HushpeerApp,
    window: &mut Window,
    cx: &mut Context<HushpeerApp>,
) -> Option<AnyElement> {
    let lb = app.media_lightbox.as_ref()?.clone();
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
    let zoom_pct = (lb.zoom * 100.0).round() as u32;

    let is_video = matches!(lb.media, LightboxMedia::Video { .. });
    let aspect = if is_video { 16.0 / 9.0 } else { 16.0 / 10.0 };
    let max_stage_w = (vp_w - 88.0).clamp(300.0, 940.0);
    let max_stage_h = (vp_h - if is_video { 236.0 } else { 190.0 }).clamp(200.0, 560.0);
    let (stage_w, stage_h) = if max_stage_w / max_stage_h > aspect {
        (max_stage_h * aspect, max_stage_h)
    } else {
        (max_stage_w, max_stage_w / aspect)
    };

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
                .child(
                    div()
                        .id("lb-vid-play")
                        .relative()
                        .flex()
                        .items_center()
                        .justify_center()
                        .flex_shrink_0()
                        .size(px(44.0))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.92))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_video_play(msg_id, duration_sec, cx);
                        }))
                        .child(
                            div()
                                .absolute()
                                .size(px(30.0))
                                .rounded_full()
                                .bg(color(ColorRole::PRIMARY))
                                .shadow(elevation::level(2)),
                        )
                        .child(
                            MaterialShape::new(("lb-play-shape", msg_id.0), play_shape)
                                .animated(true)
                                .motion(MotionToken::FastSpatial)
                                .color(ColorRole::PRIMARY)
                                .size(44.0),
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
                )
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
            div()
                .absolute()
                .inset_0()
                .flex()
                .items_center()
                .justify_center()
                .child(
                    div()
                        .id("lb-stage-play")
                        .relative()
                        .flex()
                        .items_center()
                        .justify_center()
                        .size(px(72.0))
                        .cursor_pointer()
                        .hover(|s| s.opacity(0.94))
                        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, _, cx| {
                            cx.stop_propagation();
                            this.toggle_video_play(msg_id, duration_sec, cx);
                        }))
                        .child(
                            div()
                                .absolute()
                                .size(px(50.0))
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
                            .size(72.0),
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
                )
        })
    });

    let cur_zoom = lb.zoom;
    let cur_pan_x = lb.pan_x;
    let cur_pan_y = lb.pan_y;

    Some(
        div()
            .id("media-lightbox-backdrop")
            .occlude()
            .absolute()
            .inset_0()
            .bg(rgba(0x07080de8))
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
                                    .child(title),
                            ),
                    )
                    .child(
                        div()
                            .id("lb-close-btn")
                            .flex()
                            .items_center()
                            .justify_center()
                            .size(px(38.0))
                            .rounded_full()
                            .bg(pill_blur)
                            .cursor_pointer()
                            .hover(|s| s.opacity(0.86))
                            .on_click(cx.listener(|this, _, _, cx| {
                                cx.stop_propagation();
                                this.close_media_lightbox(cx);
                            }))
                            .child(
                                gpui_kit_material::icons::Icon::from(Symbol::CLOSE)
                                    .size(px(20.0))
                                    .color(rgb(0xffffff)),
                            ),
                    ),
            )
            // Center interactive zoomable & pannable media stage
            .child(
                div()
                    .id("lb-media-stage")
                    .relative()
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
                    .when(is_zoomed, |d| {
                        d.child(
                            div()
                                .absolute()
                                .top(px(12.0))
                                .right(px(12.0))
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
                    .w(px(if is_video {
                        stage_w.clamp(340.0, 680.0)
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
                                    .child(
                                        div()
                                            .id("lb-zoom-out")
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .size(px(34.0))
                                            .rounded_full()
                                            .bg(gpui::white().opacity(if cur_zoom > 1.02 {
                                                0.14
                                            } else {
                                                0.06
                                            }))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(gpui::white().opacity(0.22)))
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
                                    )
                                    // Percentage readout (click resets to 100%)
                                    .child(
                                        div()
                                            .id("lb-zoom-reset")
                                            .px(px(11.0))
                                            .py(px(5.0))
                                            .rounded_full()
                                            .bg(gpui::white().opacity(0.10))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(gpui::white().opacity(0.18)))
                                            .text_size(px(12.0))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(rgb(0xffffff))
                                            .child(format!("{zoom_pct}%"))
                                            .on_click(cx.listener(|this, _, _, cx| {
                                                cx.stop_propagation();
                                                this.set_lightbox_zoom(1.0, cx);
                                            })),
                                    )
                                    // Zoom in (+)
                                    .child(
                                        div()
                                            .id("lb-zoom-in")
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .size(px(34.0))
                                            .rounded_full()
                                            .bg(gpui::white().opacity(if cur_zoom < 3.95 {
                                                0.14
                                            } else {
                                                0.06
                                            }))
                                            .cursor_pointer()
                                            .hover(|s| s.bg(gpui::white().opacity(0.22)))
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
                                    )
                                    // Quick 2x / Fit pill
                                    .child(
                                        div()
                                            .id("lb-zoom-fit")
                                            .flex()
                                            .items_center()
                                            .gap(px(5.0))
                                            .px(px(11.0))
                                            .py(px(6.0))
                                            .rounded_full()
                                            .bg(if is_zoomed {
                                                Hsla::from(color(ColorRole::PRIMARY))
                                            } else {
                                                gpui::white().opacity(0.14)
                                            })
                                            .cursor_pointer()
                                            .hover(|s| s.opacity(0.88))
                                            .on_click(cx.listener(move |this, _, _, cx| {
                                                cx.stop_propagation();
                                                let target = if is_zoomed { 1.0 } else { 2.0 };
                                                this.set_lightbox_zoom(target, cx);
                                            }))
                                            .child(
                                                gpui_kit_material::icons::Icon::from(fit_sym)
                                                    .size(px(14.5))
                                                    .color(if is_zoomed {
                                                        color(ColorRole::ON_PRIMARY)
                                                    } else {
                                                        rgb(0xffffff).into()
                                                    }),
                                            )
                                            .child(
                                                div()
                                                    .text_size(px(11.5))
                                                    .font_weight(FontWeight::BOLD)
                                                    .text_color(if is_zoomed {
                                                        color(ColorRole::ON_PRIMARY)
                                                    } else {
                                                        rgb(0xffffff).into()
                                                    })
                                                    .child(if is_zoomed { "Fit" } else { "2×" }),
                                            ),
                                    ),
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
