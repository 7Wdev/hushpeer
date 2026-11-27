//! Hushpeer — Unified Material 3 Expressive GPUI Frontend for Desktop & Mobile.

pub mod app;
pub mod avatar;
pub mod composer;
pub mod dialogs;
pub mod emoji_data;
pub mod funky_type;
pub mod info_drawer;
pub mod lru_strings;
pub mod sidebar;
pub mod theme_state;
pub mod timeline;

pub use app::HushpeerApp;
pub use gpui_kit_material::icons::Assets;
pub use theme_state::ThemeController;

use gpui::{App, SharedString};
use gpui_kit_material::theme;
use std::sync::OnceLock;

/// Compact static SIL OFL Ultra-Black Italic display font for M3 Expressive callouts ("NICE").
pub const FUNKY_FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/Barlow-BlackItalic.ttf");

static RESOLVED_FUNKY_FAMILY: OnceLock<SharedString> = OnceLock::new();

/// Returns the embedded Material Symbols asset source required by `HushpeerApp`.
pub fn material_assets() -> Assets {
    Assets::new()
}

/// Returns the resolved font family name registered from [`FUNKY_FONT_BYTES`].
pub fn funky_font_family() -> SharedString {
    RESOLVED_FUNKY_FAMILY
        .get()
        .cloned()
        .unwrap_or_else(|| "Barlow".into())
}

/// Initializes `gpui-kit`, `gpui-kit-material`, the embedded display font, and the initial M3 Expressive theme.
/// Must be called once before opening the main window.
pub fn init_hushpeer(cx: &mut App, controller: ThemeController) {
    gpui_kit::init(cx);
    gpui_kit_material::init(cx);
    gpui_kit_material::motion::set_motion_scheme(gpui_kit_material::motion::MotionScheme::Expressive);
    let _ = cx
        .text_system()
        .add_fonts(vec![std::borrow::Cow::Borrowed(FUNKY_FONT_BYTES)]);
    let names = cx.text_system().all_font_names();
    let detected = names
        .iter()
        .find(|n| n.as_str() == "Barlow")
        .or_else(|| names.iter().find(|n| n.as_str() == "Kanit"))
        .or_else(|| names.iter().find(|n| n.contains("Barlow")))
        .or_else(|| names.iter().find(|n| n.contains("Kanit")))
        .cloned()
        .unwrap_or_else(|| "Barlow".to_string());
    let _ = RESOLVED_FUNKY_FAMILY.set(detected.into());
    theme::init_component_theme(controller.scheme(), controller.scale, cx);
}
