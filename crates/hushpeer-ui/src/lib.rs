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

use gpui::{AnyElement, App, HighlightStyle, Image, ImageFormat, IntoElement, SharedString, StyledText};
use gpui_kit_material::theme;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

/// Height of the custom frameless desktop title bar (VS Code / Discord style).
pub const TITLE_BAR_HEIGHT: f32 = 36.0;

/// Compact static SIL OFL expressive display font (`Barlow-BlackItalic.ttf`) for funky text shoutouts.
pub const FUNKY_FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/Barlow-BlackItalic.ttf");

/// Compact static SIL OFL expressive display font (`Bricolage Grotesque 96pt ExtraBold`) for Hushpeer wordmark & chat titles.
pub const BRAND_FONT_BYTES: &[u8] =
    include_bytes!("../assets/fonts/BricolageGrotesque-ExtraBold.ttf");

/// Bundled COLR/CPAL vector color flag font (`Twemoji Mozilla`) so all 260+ country & subdivision
/// flags render in crisp full GPU vector color on Windows (where Segoe UI Emoji omits country flags).
pub const FLAG_EMOJI_FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/Twemoji.Mozilla.ttf");

/// Embedded Hushpeer PNG logo for crisp rendering inside the custom desktop title bar.
const APP_LOGO_PNG: &[u8] = include_bytes!("../../../assets/logo.png");

static RESOLVED_FUNKY_FAMILY: OnceLock<SharedString> = OnceLock::new();
static RESOLVED_BRAND_FAMILY: OnceLock<SharedString> = OnceLock::new();
static RESOLVED_FLAG_FAMILY: OnceLock<SharedString> = OnceLock::new();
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

/// Returns the resolved COLR/CPAL color emoji font family used for regional & subdivision flags.
pub fn flag_font_family() -> SharedString {
    RESOLVED_FLAG_FAMILY
        .get()
        .cloned()
        .unwrap_or_else(|| "Twemoji Mozilla".into())
}

#[inline]
fn is_regional_indicator(c: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&c)
}

/// True for regional-indicator country flags (e.g. `🇺🇸`, `🇪🇬`, `🇵🇸`, `🇯🇵`) that Windows'
/// `Segoe UI Emoji` omits and renders as plain two-letter codes. Standard flags (`🏁`, `🏳️‍🌈`)
/// and subdivision flags (`🏴󠁧󠁢󠁥󠁮󠁧󠁿`, `🏴󠁧󠁢󠁳󠁣󠁴󠁿`, `🏴󠁧󠁢󠁷󠁬󠁳󠁿`) stay on Windows' native Fluent emoji font.
pub fn is_flag_emoji_glyph(s: &str) -> bool {
    let mut chars = s.chars();
    matches!(
        (chars.next(), chars.next()),
        (Some(a), Some(b)) if is_regional_indicator(a) && is_regional_indicator(b)
    )
}

/// Returns sorted, non-overlapping UTF-8 byte ranges for every regional-indicator country flag in `s`.
pub fn find_flag_emoji_ranges(s: &str) -> Vec<Range<usize>> {
    // Fast-path: all regional indicators (U+1F1E6..U+1F1FF) begin with UTF-8 byte 0xF0.
    if !s.as_bytes().contains(&0xF0) {
        return Vec::new();
    }
    let mut ranges = Vec::new();
    let mut iter = s.char_indices().peekable();
    while let Some((start, ch)) = iter.next() {
        if is_regional_indicator(ch) {
            if let Some(&(next_idx, next_ch)) = iter.peek() {
                if is_regional_indicator(next_ch) {
                    iter.next();
                    ranges.push(start..(next_idx + next_ch.len_utf8()));
                }
            }
        }
    }
    ranges
}

/// Renders text inheriting parent style while routing country & subdivision flag sequences
/// through the bundled COLR/CPAL vector flag font (zero overhead fast-path when no flags exist).
pub fn render_flag_text(text: impl Into<SharedString>) -> AnyElement {
    let text: SharedString = text.into();
    let ranges = find_flag_emoji_ranges(&text);
    if ranges.is_empty() {
        text.into_any_element()
    } else {
        let family = flag_font_family();
        // `with_highlights` splits `TextRun` boundaries at each flag span so
        // `with_font_family_overrides` switches only the flag runs to `Twemoji Mozilla`.
        let split_highlights: Vec<_> = ranges
            .iter()
            .cloned()
            .map(|r| (r, HighlightStyle::default()))
            .collect();
        StyledText::new(text)
            .with_highlights(split_highlights)
            .with_font_family_overrides(ranges.into_iter().map(move |r| (r, family.clone())))
            .into_any_element()
    }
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
        std::borrow::Cow::Borrowed(FLAG_EMOJI_FONT_BYTES),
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
    let detected_flag = names
        .iter()
        .find(|n| n.contains("Twemoji"))
        .cloned()
        .unwrap_or_else(|| "Twemoji Mozilla".to_string());
    let _ = RESOLVED_FUNKY_FAMILY.set(detected_funky.into());
    let _ = RESOLVED_BRAND_FAMILY.set(detected_brand.into());
    let _ = RESOLVED_FLAG_FAMILY.set(detected_flag.into());
    theme::init_component_theme(controller.scheme(), controller.scale, cx);
}
