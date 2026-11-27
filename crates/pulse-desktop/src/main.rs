//! Pulse Chat — Unified Multiplatform Desktop Runner (Windows, Linux, macOS).

#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use gpui::{Bounds, WindowBounds, WindowOptions, px, size};
use gpui_kit::prelude::*;
use pulse_core::MsgKind;
use pulse_ui::{PulseApp, ThemeController};
use std::time::Duration;

fn main() {
    let smoke_test = std::env::args().any(|a| a == "--smoke-test");

    gpui_kit::application()
        .with_assets(pulse_ui::material_assets())
        .run(move |cx| {
            let initial_theme = ThemeController::default();
            pulse_ui::init_pulse(cx, initial_theme);

            let bounds = Bounds::centered(None, size(px(1220.0), px(800.0)), cx);
            let (_win_handle, app_entity) = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some("Pulse — Material 3 Expressive Chat".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| PulseApp::new(initial_theme, window, cx)),
            )
            .expect("failed to open Pulse desktop window");

            if smoke_test {
                let win_handle = _win_handle;
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(650))
                        .await;
                    let _ = win_handle.update(cx, |_, window, cx| {
                        let _ = app_entity.update(cx, |app, cx| {
                            let bench_cid = app
                                .store
                                .convs
                                .iter()
                                .find(|c| c.title.contains("50k"))
                                .map(|c| c.id)
                                .expect("50k bench chat present");
                            app.select_conversation(bench_cid, window, cx);
                            app.inject_50k_stress(window, cx);
                            let stats = app.store.memory_stats();
                            let conv = app.store.conv(bench_cid).unwrap();
                            let slice = conv.height_index.visible_range(1_200_000.0, 760.0, 6);
                            let funky_ok = app
                                .store
                                .convs
                                .first()
                                .unwrap()
                                .messages
                                .iter()
                                .any(|m| m.kind() == MsgKind::FunkySlant);
                            let line = format!(
                                "PULSE_SMOKE_OK msgs={} ram_kb={} slice={}..{} funky={} font={}",
                                stats.total_messages,
                                stats.total_bytes / 1024,
                                slice.range.start,
                                slice.range.end,
                                funky_ok,
                                pulse_ui::funky_font_family()
                            );
                            let _ = std::fs::write(std::env::temp_dir().join("pulse_smoke.txt"), &line);
                            println!("{line}");
                        });
                    });
                    cx.background_executor()
                        .timer(Duration::from_millis(200))
                        .await;
                    let _ = cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
}
