//! Hushpeer — Unified Multiplatform Mobile Runner (Android Vulkan/NDK & iOS Metal/UIKit).

extern crate gpui_mobile;

#[cfg(any(target_os = "android", target_os = "ios"))]
use gpui::{App, Application, Context, WindowOptions, prelude::*};
#[cfg(any(target_os = "android", target_os = "ios"))]
use hushpeer_ui::{HushpeerApp, ThemeController};

#[cfg(target_os = "android")]
use gpui_mobile::android::jni;

/// Android native entrypoint invoked by `android-activity` / `GpuiActivity`.
#[cfg(target_os = "android")]
#[unsafe(no_mangle)]
pub extern "C" fn android_main(app: android_activity::AndroidApp) {
    android_logger::init_once(
        android_logger::Config::default()
            .with_max_level(log::LevelFilter::Info)
            .with_tag("hushpeer"),
    );
    jni::install_panic_hook();

    let _platform = jni::init_platform(&app);
    let Some(shared) = jni::shared_platform() else {
        log::error!("hushpeer-mobile: shared_platform() returned None");
        return;
    };

    Application::with_platform(shared.into_rc())
        .with_assets(hushpeer_ui::material_assets())
        .run(|cx: &mut App| {
            let initial_theme = ThemeController::default();
            hushpeer_ui::init_hushpeer(cx, initial_theme);
            if let Err(err) = cx.open_window(
                WindowOptions {
                    window_bounds: None,
                    ..Default::default()
                },
                |window, cx| {
                    let app_view = cx.new(|cx| HushpeerApp::new(initial_theme, window, cx));
                    cx.new(|cx| gpui_kit::component::Root::new(app_view, window, cx))
                },
            ) {
                log::error!("hushpeer-mobile: cx.open_window failed: {err:#}");
            }
            cx.activate(true);
        });
}

/// iOS app callback registration called by `AppDelegate.swift` before `gpui_ios_run_demo()`.
#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn gpui_ios_register_app() {
    gpui_mobile::ios::ffi::set_app_callback(Box::new(|cx: &mut App| {
        let initial_theme = ThemeController::default();
        hushpeer_ui::init_hushpeer(cx, initial_theme);
        cx.open_window(
            WindowOptions {
                window_bounds: None,
                ..Default::default()
            },
            |window, cx| {
                let app_view = cx.new(|cx| HushpeerApp::new(initial_theme, window, cx));
                cx.new(|cx| gpui_kit::component::Root::new(app_view, window, cx))
            },
        )
        .expect("open Hushpeer iOS window");
        cx.activate(true);
    }));
}

#[cfg(target_os = "ios")]
#[unsafe(no_mangle)]
pub extern "C" fn hushpeer_ios_start() {
    gpui_ios_register_app();
    gpui_mobile::ios::ffi::run_app();
}
