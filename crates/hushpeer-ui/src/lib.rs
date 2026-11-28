//! Hushpeer — Unified Material 3 Expressive GPUI Frontend for Desktop & Mobile.
//! Strictly focused on Text Messaging, Emojis, Photos & Videos, Variable-Speed Audio
//! Recordings, and Private & Group Voice Calls.

pub mod app;
pub mod avatar;
pub mod call_ui;
pub mod camera_ui;
pub mod composer;
pub mod dialogs;
pub mod emoji_data;
pub mod frame_pace;
pub mod funky_type;
pub mod info_drawer;
pub mod lru_strings;
pub mod scrollbar;
pub mod sidebar;
pub mod theme_state;
pub mod timeline;

pub use app::HushpeerApp;
pub use gpui_kit_material::icons::Assets;
pub use theme_state::ThemeController;

use gpui::{App, Image, ImageFormat, SharedString};
use gpui_kit_material::theme;
use std::sync::{Arc, OnceLock};

/// Height of the custom frameless desktop title bar (VS Code / Discord style).
pub const TITLE_BAR_HEIGHT: f32 = 36.0;

/// Compact static SIL OFL expressive display font (`Barlow-BlackItalic.ttf`) for funky text shoutouts.
pub const FUNKY_FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/Barlow-BlackItalic.ttf");

/// Compact static SIL OFL expressive display font (`Bricolage Grotesque 96pt ExtraBold`) for Hushpeer wordmark & chat titles.
pub const BRAND_FONT_BYTES: &[u8] =
    include_bytes!("../assets/fonts/BricolageGrotesque-ExtraBold.ttf");

/// Embedded Hushpeer PNG logo for crisp rendering inside the custom desktop title bar.
const APP_LOGO_PNG: &[u8] = include_bytes!("../../../assets/logo.png");

static RESOLVED_FUNKY_FAMILY: OnceLock<SharedString> = OnceLock::new();
static RESOLVED_BRAND_FAMILY: OnceLock<SharedString> = OnceLock::new();
static APP_LOGO_IMAGE: OnceLock<Arc<Image>> = OnceLock::new();

/// Returns a cached GPU-ready handle to the embedded Hushpeer app logo.
pub fn app_logo_image() -> Arc<Image> {
    APP_LOGO_IMAGE
        .get_or_init(|| Arc::new(Image::from_bytes(ImageFormat::Png, APP_LOGO_PNG.to_vec())))
        .clone()
}

/// Returns the embedded Material Symbols asset source required by `HushpeerApp`.
pub fn material_assets() -> Assets {
    Assets::new()
}

/// Returns the resolved display font family registered from [`FUNKY_FONT_BYTES`].
pub fn funky_font_family() -> SharedString {
    RESOLVED_FUNKY_FAMILY
        .get()
        .cloned()
        .unwrap_or_else(|| "Barlow".into())
}

/// Returns the resolved expressive brand/title display font family registered from [`BRAND_FONT_BYTES`].
pub fn brand_font_family() -> SharedString {
    RESOLVED_BRAND_FAMILY
        .get()
        .cloned()
        .unwrap_or_else(|| "Bricolage Grotesque".into())
}

/// Initializes `gpui-kit`, `gpui-kit-material`, the embedded display fonts, and the initial M3 Expressive theme.
/// Must be called once before opening the main window.
pub fn init_hushpeer(cx: &mut App, controller: ThemeController) {
    gpui_kit::init(cx);
    gpui_kit_material::init(cx);
    gpui_kit_material::motion::set_motion_scheme(gpui_kit_material::motion::MotionScheme::Expressive);
    let _ = cx.text_system().add_fonts(vec![
        std::borrow::Cow::Borrowed(FUNKY_FONT_BYTES),
        std::borrow::Cow::Borrowed(BRAND_FONT_BYTES),
    ]);
    let names = cx.text_system().all_font_names();
    let detected_funky = names
        .iter()
        .find(|n| n.contains("Barlow"))
        .cloned()
        .unwrap_or_else(|| "Barlow".to_string());
    let detected_brand = names
        .iter()
        .find(|n| n.contains("Bricolage"))
        .cloned()
        .unwrap_or_else(|| "Bricolage Grotesque".to_string());
    let _ = RESOLVED_FUNKY_FAMILY.set(detected_funky.into());
    let _ = RESOLVED_BRAND_FAMILY.set(detected_brand.into());
    theme::init_component_theme(controller.scheme(), controller.scale, cx);
}
