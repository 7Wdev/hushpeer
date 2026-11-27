//! Hushpeer — Unified Multiplatform Desktop Runner (Windows, Linux, macOS).

#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use gpui::{Bounds, WindowBounds, WindowOptions, px, size};
use gpui_kit::prelude::*;
use hushpeer_core::MsgKind;
use hushpeer_ui::{HushpeerApp, ThemeController};
use std::time::Duration;

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let smoke_test = args.iter().any(|a| a == "--smoke-test");
    let preview_menu = args
        .iter()
        .find_map(|a| a.strip_prefix("--preview-menu=").map(str::to_string));

    gpui_kit::application()
        .with_assets(hushpeer_ui::material_assets())
        .run(move |cx| {
            let initial_theme = ThemeController::default();
            hushpeer_ui::init_hushpeer(cx, initial_theme);

            let bounds = Bounds::centered(None, size(px(1220.0), px(800.0)), cx);
            let (_win_handle, app_entity) = gpui_kit::open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(bounds)),
                    titlebar: Some(gpui::TitlebarOptions {
                        title: Some("Hushpeer".into()),
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                cx,
                |window, cx| cx.new(|cx| HushpeerApp::new(initial_theme, window, cx)),
            )
            .expect("failed to open Hushpeer desktop window");

            if let Some(menu_kind) = preview_menu.clone() {
                let win_handle = _win_handle;
                let app_for_menu = app_entity.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(350))
                        .await;
                    let _ = win_handle.update(cx, |_, window, cx| {
                        let _ = app_for_menu.update(cx, |app, cx| match menu_kind.as_str() {
                            "emoji" => {
                                app.emoji_picker_open = true;
                                cx.notify();
                            }
                            "attach" => {
                                app.fx_tray_open = true;
                                cx.notify();
                            }
                            "context" => {
                                if let Some(mid) = app
                                    .store
                                    .conv(app.active_conv)
                                    .and_then(|c| c.messages.last().map(|m| m.msg_id()))
                                {
                                    app.open_context_menu(
                                        mid,
                                        gpui::point(px(680.0), px(340.0)),
                                        cx,
                                    );
                                }
                            }
                            "info" => {
                                app.show_info_drawer = true;
                                cx.notify();
                            }
                            "settings" => {
                                app.settings_dialog_open = true;
                                cx.notify();
                            }
                            "newchat" => {
                                app.open_new_chat_dialog(window, cx);
                            }
                            _ => {}
                        });
                    });
                })
                .detach();
            }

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
                                "HUSHPEER_SMOKE_OK msgs={} ram_kb={} slice={}..{} funky={} font={}",
                                stats.total_messages,
                                stats.total_bytes / 1024,
                                slice.range.start,
                                slice.range.end,
                                funky_ok,
                                hushpeer_ui::funky_font_family()
                            );
                            let _ = std::fs::write(
                                std::env::temp_dir().join("hushpeer_smoke.txt"),
                                &line,
                            );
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
