//! Hushpeer — Unified Material 3 Expressive GPUI Frontend for Desktop & Mobile.
//! Strictly focused on Text Messaging, Emojis, Photos & Videos, Variable-Speed Audio
//! Recordings, and Private & Group Voice Calls.

pub mod app;
pub mod avatar;
pub mod bidi;
pub mod call_ui;
pub mod camera_ui;
pub mod composer;
pub mod dialogs;
pub mod emoji_data;
pub mod frame_pace;
pub mod funky_type;
pub mod fx_text;
pub mod info_drawer;
pub mod layout_cache;
pub mod lru_strings;
pub mod media_lightbox;
pub mod mic_meter;
pub mod paragraph;
pub mod perf_spans;
pub mod scrollbar;
pub mod settings_page;
pub mod sidebar;
pub mod smart_input;
pub mod style_matrix;
pub mod theme_state;
pub mod timeline;

pub use app::HushpeerApp;
pub use gpui_kit_material::icons::Assets;
pub use theme_state::ThemeController;

/// Real-time GPU frosted backdrop Gaussian blur background (strokeless Google M3 Expressive glass).
/// On Windows, activates `backdrop_blur_shader` in `vendor/gpui-pre-windows/src/shaders.hlsl`
/// via sentinel `LinearGradient` angle `<= -20000.0`, sampling and blurring the live framebuffer
/// directly behind the element at native display VSync Hz. Falls back to solid translucent `tint`
/// on non-Windows platforms.
pub fn backdrop_blur_bg(tint: gpui::Rgba, logical_blur_px: f32, scale_factor: f32) -> gpui::Background {
    #[cfg(target_os = "windows")]
    {
        let physical_radius = (logical_blur_px * scale_factor.max(1.0)).clamp(2.0, 48.0);
        gpui::linear_gradient(
            -20000.0 - physical_radius,
            gpui::linear_color_stop(tint, 0.0),
            gpui::linear_color_stop(tint, 1.18),
        )
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = (logical_blur_px, scale_factor);
        tint.into()
    }
}

use gpui::{AnyElement, App, FontWeight, HighlightStyle, Image, ImageFormat, IntoElement, SharedString, StyledText};
use gpui_kit_material::theme;
use hushpeer_core::{FunkyStyle, ScriptKind};
use std::collections::HashMap;
use std::borrow::Cow;
use std::ops::Range;
use std::sync::{Arc, OnceLock};

/// Height of the custom frameless desktop title bar (VS Code / Discord style).
pub const TITLE_BAR_HEIGHT: f32 = 36.0;

/// Compact static SIL OFL expressive display font (`Barlow-BlackItalic.ttf`) for funky text shoutouts.
pub const FUNKY_FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/Barlow-BlackItalic.ttf");

/// Compact static SIL OFL expressive display font (`Bricolage Grotesque 96pt ExtraBold`) for Hushpeer wordmark & chat titles.
pub const BRAND_FONT_BYTES: &[u8] =
    include_bytes!("../assets/fonts/BricolageGrotesque-ExtraBold.ttf");

/// Bundled flag-only COLR/CPAL vector color font (`Hushpeer Flags`, subsetted from Twemoji with
/// UI-matched vertical metrics and zero BMP/ZWJ collisions) so all 260+ country & subdivision flags
/// render in crisp full GPU vector color across text boxes, chat bubbles, and the Emoji Studio.
pub const FLAG_EMOJI_FONT_BYTES: &[u8] = include_bytes!("../assets/fonts/HushpeerFlags.ttf");

/// Embedded Hushpeer PNG logo for crisp rendering inside the custom desktop title bar.
const APP_LOGO_PNG: &[u8] = include_bytes!("../../../assets/logo.png");

static RESOLVED_FUNKY_FAMILY: OnceLock<SharedString> = OnceLock::new();
static RESOLVED_BRAND_FAMILY: OnceLock<SharedString> = OnceLock::new();
static RESOLVED_FLAG_FAMILY: OnceLock<SharedString> = OnceLock::new();
static RESOLVED_COLOR_EMOJI_FAMILY: OnceLock<Option<SharedString>> = OnceLock::new();
static FONT_TABLE: OnceLock<FontTable> = OnceLock::new();
static APP_LOGO_IMAGE: OnceLock<Arc<Image>> = OnceLock::new();

/// Typographic role of a typeface in the styled-text table.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FontRole {
    /// Heavy sans: poster styles (Slant, 3D Pop, Wave, Neon, Sticker, Retro, Ribbon, Glitch,
    /// Rainbow).
    Display,
    /// Serif: Editorial.
    Serif,
    /// Handwritten or calligraphic: Brush.
    Script,
    /// Monospace: Mono.
    Mono,
}

/// Typeface families for styled text, one per (script, role), resolved once at startup from the
/// fonts installed on this device, plus the bundled Latin display faces.
#[derive(Clone, Debug)]
pub struct FontTable {
    families: HashMap<(ScriptKind, FontRole), SharedString>,
    /// Bundled Barlow Black Italic (Latin Slant, 3D Pop, Wave).
    latin_poster: SharedString,
    /// Bundled Bricolage Grotesque ExtraBold (Latin Ribbon).
    latin_display: SharedString,
}

impl FontTable {
    /// Family for `script` in `role`.
    pub fn family(&self, script: ScriptKind, role: FontRole) -> SharedString {
        self.families
            .get(&(script, role))
            .or_else(|| self.families.get(&(script, FontRole::Display)))
            .cloned()
            .unwrap_or_else(|| SYSTEM_UI_FAMILY.into())
    }
}

/// GPUI's name for the platform UI font.
const SYSTEM_UI_FAMILY: &str = ".SystemUIFont";

/// Candidate families for `script` in `role`, best first: Windows, then macOS/iOS, then
/// Linux/Android (Noto). An empty list means the role falls back to the script's display face.
pub fn font_candidates(script: ScriptKind, role: FontRole) -> &'static [&'static str] {
    use FontRole as R;
    use ScriptKind as S;
    const LATIN_SANS: &[&str] = &[
        "Segoe UI Black", "Arial Black", "Inter Black", "Inter", "Roboto", "Helvetica Neue",
        "Noto Sans", "DejaVu Sans",
    ];
    const LATIN_SERIF: &[&str] = &[
        "Georgia", "Sitka Display", "Palatino Linotype", "Times New Roman", "Noto Serif",
        "DejaVu Serif", "Liberation Serif",
    ];
    const LATIN_SCRIPT: &[&str] = &[
        "Segoe Script", "Segoe Print", "Brush Script MT", "Snell Roundhand", "Gabriola",
        "Ink Free", "URW Chancery L", "Z003",
    ];
    const LATIN_MONO: &[&str] = &[
        "Cascadia Mono", "JetBrains Mono", "Consolas", "SF Mono", "Menlo", "DejaVu Sans Mono",
        "Liberation Mono", "Courier New",
    ];
    match (script, role) {
        (S::Latin | S::Cyrillic | S::Greek, R::Display) => LATIN_SANS,
        (S::Latin | S::Cyrillic | S::Greek, R::Serif) => LATIN_SERIF,
        (S::Latin | S::Cyrillic | S::Greek, R::Script) => LATIN_SCRIPT,
        (S::Latin | S::Cyrillic | S::Greek, R::Mono) => LATIN_MONO,

        (S::Armenian, R::Display) => &["Segoe UI", "Noto Sans Armenian", "Mshtakan", "Sylfaen"],
        (S::Armenian, R::Serif) => &["Sylfaen", "Noto Serif Armenian"],
        (S::Armenian, R::Mono) => &["DejaVu Sans Mono"],
        (S::Georgian, R::Display) => &["Segoe UI", "Noto Sans Georgian", "Helvetica Neue", "Sylfaen"],
        (S::Georgian, R::Serif) => &["Sylfaen", "Noto Serif Georgian"],
        (S::Georgian, R::Mono) => &["DejaVu Sans Mono"],

        (S::Hebrew, R::Display) => &[
            "Guttman Haim", "Aharoni", "Gisha", "Segoe UI", "Arial Hebrew", "Noto Sans Hebrew",
        ],
        (S::Hebrew, R::Serif) => &[
            "Hadassah Friedlaender", "FrankRuehl", "Frank Ruehl CLM", "David", "Times New Roman",
            "Noto Serif Hebrew", "Noto Rashi Hebrew",
        ],
        (S::Hebrew, R::Script) => &["Guttman Yad-Brush", "Guttman Yad"],
        (S::Hebrew, R::Mono) => &["Miriam Fixed", "Courier New", "Noto Sans Mono"],

        (S::Arabic, R::Display) => &[
            "Cairo Black", "Cairo", "Dubai", "Segoe UI", "SF Arabic", "Geeza Pro",
            "Noto Kufi Arabic", "Noto Sans Arabic",
        ],
        (S::Arabic, R::Serif) => &[
            "Traditional Arabic", "Sakkal Majalla", "Times New Roman", "Al Nile",
            "Noto Naskh Arabic",
        ],
        (S::Arabic, R::Script) => &[
            "Aldhabi", "Diwan Thuluth", "Andalus", "Arabic Typesetting", "Noto Nastaliq Urdu",
        ],
        (S::Syriac, R::Display) => &["Segoe UI Historic", "Estrangelo Edessa", "Noto Sans Syriac"],
        (S::Thaana, R::Display) => &["MV Boli", "Noto Sans Thaana"],
        (S::Nko, R::Display) => &["Ebrima", "Noto Sans NKo"],

        (S::Devanagari, R::Display) => &["Nirmala UI", "Kohinoor Devanagari", "Noto Sans Devanagari"],
        (S::Devanagari, R::Serif) => &["Kokila", "Utsaah", "Noto Serif Devanagari"],
        (S::Bengali, R::Display) => &["Nirmala UI", "Kohinoor Bangla", "Noto Sans Bengali"],
        (S::Bengali, R::Serif) => &["Vrinda", "Noto Serif Bengali"],
        (S::Gurmukhi, R::Display) => &["Nirmala UI", "Gurmukhi MN", "Noto Sans Gurmukhi"],
        (S::Gurmukhi, R::Serif) => &["Raavi", "Noto Serif Gurmukhi"],
        (S::Gujarati, R::Display) => &["Nirmala UI", "Kohinoor Gujarati", "Noto Sans Gujarati"],
        (S::Gujarati, R::Serif) => &["Shruti", "Noto Serif Gujarati"],
        (S::Oriya, R::Display) => &["Nirmala UI", "Oriya Sangam MN", "Noto Sans Oriya"],
        (S::Oriya, R::Serif) => &["Kalinga", "Noto Serif Oriya"],
        (S::Tamil, R::Display) => &["Nirmala UI", "Tamil Sangam MN", "Noto Sans Tamil"],
        (S::Tamil, R::Serif) => &["Latha", "Noto Serif Tamil"],
        (S::Telugu, R::Display) => &["Nirmala UI", "Kohinoor Telugu", "Noto Sans Telugu"],
        (S::Telugu, R::Serif) => &["Gautami", "Noto Serif Telugu"],
        (S::Kannada, R::Display) => &["Nirmala UI", "Kannada Sangam MN", "Noto Sans Kannada"],
        (S::Kannada, R::Serif) => &["Tunga", "Noto Serif Kannada"],
        (S::Malayalam, R::Display) => &["Nirmala UI", "Malayalam Sangam MN", "Noto Sans Malayalam"],
        (S::Malayalam, R::Serif) => &["Kartika", "Noto Serif Malayalam"],
        (S::Sinhala, R::Display) => &[
            "Nirmala UI", "Iskoola Pota", "Sinhala Sangam MN", "Noto Sans Sinhala",
        ],
        (S::Sinhala, R::Serif) => &["Noto Serif Sinhala"],

        (S::Thai, R::Display) => &["Leelawadee UI", "Thonburi", "Noto Sans Thai", "Noto Looped Thai"],
        (S::Thai, R::Serif) => &["Angsana New", "Noto Serif Thai"],
        (S::Lao, R::Display) => &["Leelawadee UI", "Lao Sangam MN", "Noto Sans Lao"],
        (S::Lao, R::Serif) => &["Noto Serif Lao"],
        (S::Khmer, R::Display) => &["Leelawadee UI", "Khmer UI", "Khmer Sangam MN", "Noto Sans Khmer"],
        (S::Khmer, R::Serif) => &["Khmer OS", "Noto Serif Khmer"],
        (S::Myanmar, R::Display) => &["Myanmar Text", "Myanmar Sangam MN", "Noto Sans Myanmar"],
        (S::Myanmar, R::Serif) => &["Noto Serif Myanmar"],
        (S::Tibetan, R::Display) => &[
            "Microsoft Himalaya", "Kailasa", "Noto Sans Tibetan", "Noto Serif Tibetan",
        ],
        (S::Ethiopic, R::Display) => &["Ebrima", "Nyala", "Kefa", "Noto Sans Ethiopic"],
        (S::Ethiopic, R::Serif) => &["Noto Serif Ethiopic"],

        (S::Han, R::Display) => &[
            "Microsoft YaHei UI", "Microsoft YaHei", "PingFang SC", "Noto Sans CJK SC",
            "Source Han Sans SC",
        ],
        (S::Han, R::Serif) => &["SimSun", "Songti SC", "Noto Serif CJK SC"],
        (S::Han, R::Script) => &["STXingkai", "KaiTi", "Kaiti SC"],
        (S::Han, R::Mono) => &["NSimSun", "Noto Sans Mono CJK SC"],
        (S::Kana, R::Display) => &[
            "Yu Gothic UI", "Yu Gothic", "Meiryo", "Hiragino Sans", "Noto Sans CJK JP",
        ],
        (S::Kana, R::Serif) => &["Yu Mincho", "MS Mincho", "Hiragino Mincho ProN", "Noto Serif CJK JP"],
        (S::Kana, R::Script) => &["HGSGyoshotai", "HGGyoshotai", "Klee"],
        (S::Kana, R::Mono) => &["MS Gothic", "Osaka-Mono", "Noto Sans Mono CJK JP"],
        (S::Hangul, R::Display) => &["Malgun Gothic", "Apple SD Gothic Neo", "Noto Sans CJK KR"],
        (S::Hangul, R::Serif) => &["Batang", "AppleMyungjo", "Noto Serif CJK KR"],
        (S::Hangul, R::Script) => &["Nanum Brush Script", "Nanum Pen Script", "Gungsuh"],
        (S::Hangul, R::Mono) => &["GulimChe", "D2Coding", "Noto Sans Mono CJK KR"],

        (S::Mongolian, R::Display) => &["Mongolian Baiti", "Noto Sans Mongolian"],
        (S::Cherokee, R::Display) => &["Gadugi", "Plantagenet Cherokee", "Noto Sans Cherokee"],
        (S::CanadianSyllabics, R::Display) => &[
            "Gadugi", "Euphemia UCAS", "Noto Sans Canadian Aboriginal",
        ],
        (S::Tifinagh, R::Display) => &["Ebrima", "Noto Sans Tifinagh"],
        _ => &[],
    }
}

/// First of `candidates` installed on this device: exact name first, then a family whose name
/// contains the candidate.
fn find_installed_font(names: &[String], candidates: &[&str]) -> Option<SharedString> {
    for cand in candidates {
        if let Some(found) = names.iter().find(|n| n.eq_ignore_ascii_case(cand)) {
            return Some(found.clone().into());
        }
    }
    for cand in candidates {
        let lower = cand.to_ascii_lowercase();
        if let Some(found) = names.iter().find(|n| n.to_ascii_lowercase().contains(&lower)) {
            return Some(found.clone().into());
        }
    }
    None
}

/// Builds the styled-text font table from the installed font names.
pub fn build_font_table(names: &[String], funky: &str, brand: &str) -> FontTable {
    let mut families = HashMap::new();
    for script in ScriptKind::ALL {
        let display = find_installed_font(names, font_candidates(script, FontRole::Display))
            .unwrap_or_else(|| SYSTEM_UI_FAMILY.into());
        for role in [FontRole::Display, FontRole::Serif, FontRole::Script, FontRole::Mono] {
            let family = if role == FontRole::Display {
                display.clone()
            } else {
                find_installed_font(names, font_candidates(script, role)).unwrap_or_else(|| display.clone())
            };
            families.insert((script, role), family);
        }
    }
    FontTable {
        families,
        latin_poster: funky.to_string().into(),
        latin_display: brand.to_string().into(),
    }
}

/// Typeface and metrics for one styled message.
#[derive(Clone, Debug, PartialEq)]
pub struct FxFont {
    pub family: SharedString,
    pub weight: FontWeight,
    pub italic: bool,
    /// Multiplier on the base size, so every script looks the same size.
    pub size_scale: f32,
    /// Line height as a multiple of the font size.
    pub line_height: f32,
}

/// Role, weight and slant of each style. These are the same for every script: a style looks the
/// same in all languages, and only the typeface comes from the script.
pub const fn style_typography(style: FunkyStyle) -> (FontRole, FontWeight, bool) {
    match style {
        FunkyStyle::Slant | FunkyStyle::Extrude | FunkyStyle::Wave => {
            (FontRole::Display, FontWeight::BLACK, true)
        }
        FunkyStyle::Neon => (FontRole::Display, FontWeight::BOLD, false),
        FunkyStyle::Sticker | FunkyStyle::Retro | FunkyStyle::Glitch | FunkyStyle::Rainbow => {
            (FontRole::Display, FontWeight::BLACK, false)
        }
        FunkyStyle::Ribbon => (FontRole::Display, FontWeight::EXTRA_BOLD, false),
        FunkyStyle::Brush => (FontRole::Script, FontWeight::BOLD, false),
        FunkyStyle::Editorial => (FontRole::Serif, FontWeight::BOLD, false),
        FunkyStyle::Mono => (FontRole::Mono, FontWeight::BOLD, false),
    }
}

/// A bundled styled-text font (`assets/fonts/fx/`, built by `build.py` there from SIL OFL
/// sources, see `PROVENANCE.md`). `latin_ink` is the height of its Latin capitals and
/// `script_ink` that of its own script's letters (Hebrew, Arabic), as fractions of the em,
/// both measured by `build.py`.
pub struct BundledFxFont {
    pub family: &'static str,
    pub bytes: &'static [u8],
    pub latin_ink: f32,
    pub script_ink: f32,
}

macro_rules! fx_font_file {
    ($family:literal, $file:literal, $latin:literal, $script:literal) => {
        BundledFxFont {
            family: $family,
            bytes: include_bytes!(concat!("../assets/fonts/fx/", $file)),
            latin_ink: $latin,
            script_ink: $script,
        }
    };
}

/// The bundled styled-text fonts. One matched family per style for Latin, Cyrillic, Greek,
/// Hebrew, Arabic, Devanagari, Bengali, Tamil and Thai, and a black face for Georgian, Armenian
/// and Ethiopic, so a style has the same vibe on every platform and in every one of those
/// scripts.
pub const BUNDLED_FX_FONTS: [BundledFxFont; 57] = [
fx_font_file!("Hushpeer Poster Italic", "HushpeerPosterItalic.ttf", 0.700, 0.571),
    fx_font_file!("Hushpeer Poster Arabic", "HushpeerPosterArabic.ttf", 0.720, 0.760),
    fx_font_file!("Hushpeer Round", "HushpeerRound.ttf", 0.700, 0.571),
    fx_font_file!("Hushpeer Bubble", "HushpeerBubble.ttf", 0.691, 0.586),
    fx_font_file!("Hushpeer Bubble Arabic", "HushpeerBubbleArabic.ttf", 0.617, 0.678),
    fx_font_file!("Hushpeer Brush", "HushpeerBrush.ttf", 0.848, 0.848),
    fx_font_file!("Hushpeer Brush Hebrew", "HushpeerBrushHebrew.ttf", 0.782, 0.604),
    fx_font_file!("Hushpeer Brush Arabic", "HushpeerBrushArabic.ttf", 0.711, 0.730),
    fx_font_file!("Hushpeer Serif", "HushpeerSerif.ttf", 0.708, 0.708),
    fx_font_file!("Hushpeer Serif Hebrew", "HushpeerSerifHebrew.ttf", 0.660, 0.597),
    fx_font_file!("Hushpeer Serif Arabic", "HushpeerSerifArabic.ttf", 0.647, 0.765),
    fx_font_file!("Hushpeer Retro", "HushpeerRetro.ttf", 0.859, 0.859),
    fx_font_file!("Hushpeer Retro Hebrew", "HushpeerRetroHebrew.ttf", 0.700, 0.600),
    fx_font_file!("Hushpeer Retro Arabic", "HushpeerRetroArabic.ttf", 0.625, 0.638),
    fx_font_file!("Hushpeer Retro Cyrillic", "HushpeerRetroCyrillic.ttf", 0.810, 0.810),
    fx_font_file!("Hushpeer Pixel", "HushpeerPixel.ttf", 0.676, 0.676),
    fx_font_file!("Hushpeer Mono", "HushpeerMono.ttf", 0.698, 0.698),
    fx_font_file!("Hushpeer Mono Hebrew", "HushpeerMonoHebrew.ttf", 0.698, 0.610),
    fx_font_file!("Hushpeer Mono Arabic", "HushpeerMonoArabic.ttf", 0.698, 0.740),
    fx_font_file!("Hushpeer Poster Greek", "HushpeerPosterGreek.ttf", 0.696, 0.696),
    fx_font_file!("Hushpeer Bubble Round", "HushpeerBubbleRound.ttf", 0.730, 0.730),
    fx_font_file!("Hushpeer Brush Greek", "HushpeerBrushGreek.ttf", 0.782, 0.782),
    fx_font_file!("Hushpeer Serif Greek", "HushpeerSerifGreek.ttf", 0.714, 0.714),
    fx_font_file!("Hushpeer Retro Greek", "HushpeerRetroGreek.ttf", 0.696, 0.696),
    fx_font_file!("Hushpeer Mono Greek", "HushpeerMonoGreek.ttf", 0.730, 0.730),
    fx_font_file!("Hushpeer Poster Devanagari", "HushpeerPosterDevanagari.ttf", 0.714, 0.622),
    fx_font_file!("Hushpeer Bubble Devanagari", "HushpeerBubbleDevanagari.ttf", 0.617, 0.620),
    fx_font_file!("Hushpeer Retro Devanagari", "HushpeerRetroDevanagari.ttf", 0.714, 0.622),
    fx_font_file!("Hushpeer Brush Devanagari", "HushpeerBrushDevanagari.ttf", 0.745, 0.662),
    fx_font_file!("Hushpeer Serif Devanagari", "HushpeerSerifDevanagari.ttf", 0.714, 0.625),
    fx_font_file!("Hushpeer Mono Devanagari", "HushpeerMonoDevanagari.ttf", 0.698, 0.698),
    fx_font_file!("Hushpeer Poster Bengali", "HushpeerPosterBengali.ttf", 0.714, 0.635),
    fx_font_file!("Hushpeer Bubble Bengali", "HushpeerBubbleBengali.ttf", 0.617, 0.629),
    fx_font_file!("Hushpeer Retro Bengali", "HushpeerRetroBengali.ttf", 0.714, 0.634),
    fx_font_file!("Hushpeer Brush Bengali", "HushpeerBrushBengali.ttf", 0.750, 0.671),
    fx_font_file!("Hushpeer Serif Bengali", "HushpeerSerifBengali.ttf", 0.714, 0.622),
    fx_font_file!("Hushpeer Mono Bengali", "HushpeerMonoBengali.ttf", 0.714, 0.631),
    fx_font_file!("Hushpeer Poster Tamil", "HushpeerPosterTamil.ttf", 0.714, 0.581),
    fx_font_file!("Hushpeer Bubble Tamil", "HushpeerBubbleTamil.ttf", 0.617, 0.575),
    fx_font_file!("Hushpeer Retro Tamil", "HushpeerRetroTamil.ttf", 0.714, 0.581),
    fx_font_file!("Hushpeer Brush Tamil", "HushpeerBrushTamil.ttf", 0.758, 0.559),
    fx_font_file!("Hushpeer Serif Tamil", "HushpeerSerifTamil.ttf", 0.714, 0.568),
    fx_font_file!("Hushpeer Mono Tamil", "HushpeerMonoTamil.ttf", 0.714, 0.574),
    fx_font_file!("Hushpeer Poster Thai", "HushpeerPosterThai.ttf", 0.644, 0.540),
    fx_font_file!("Hushpeer Bubble Thai", "HushpeerBubbleThai.ttf", 0.715, 0.595),
    fx_font_file!("Hushpeer Retro Thai", "HushpeerRetroThai.ttf", 0.714, 0.548),
    fx_font_file!("Hushpeer Brush Thai", "HushpeerBrushThai.ttf", 0.668, 0.560),
    fx_font_file!("Hushpeer Serif Thai", "HushpeerSerifThai.ttf", 0.714, 0.558),
    fx_font_file!("Hushpeer Mono Thai", "HushpeerMonoThai.ttf", 0.698, 0.554),
    fx_font_file!("Hushpeer Poster Georgian", "HushpeerPosterGeorgian.ttf", 0.714, 0.563),
    fx_font_file!("Hushpeer Poster Armenian", "HushpeerPosterArmenian.ttf", 0.714, 0.730),
    fx_font_file!("Hushpeer Retro Georgian", "HushpeerRetroGeorgian.ttf", 0.714, 0.563),
    fx_font_file!("Hushpeer Retro Armenian", "HushpeerRetroArmenian.ttf", 0.714, 0.724),
    fx_font_file!("Hushpeer Poster Ethiopic", "HushpeerPosterEthiopic.ttf", 0.714, 0.714),
    // Mark-complete faces for words with rare diacritics (`fx_text::font_overrides`); not part
    // of any style's mapping.
    fx_font_file!("Hushpeer Marks Hebrew", "HushpeerMarksHebrew.ttf", 0.000, 0.593),
    fx_font_file!("Hushpeer Marks Hebrew Bold", "HushpeerMarksHebrewBold.ttf", 0.000, 0.606),
    fx_font_file!("Hushpeer Marks Arabic", "HushpeerMarksArabic.ttf", 0.000, 0.751),
];

/// Capital height of the bundled Latin faces registered elsewhere (Barlow Black Italic for the
/// poster styles, Bricolage Grotesque ExtraBold for Ribbon), as fractions of the em.
const BARLOW_INK: f32 = 0.700;
const BRICOLAGE_INK: f32 = 0.660;

/// Letter height every style is drawn at, relative to its base size: Latin capitals at 70 % of
/// the size. Styles look the same size whatever their typeface.
const FX_TARGET_INK: f32 = 0.70;

/// Visual letter height of a script relative to Latin capitals of the same size, in typefaces
/// designed to match across scripts: Hebrew letters stand at about 0.86 of Latin capitals and
/// Arabic alef and lam at about 1.06 (median over the bundled multi-script families); the
/// others are measured on the Noto Sans face of each script against its own Latin capitals
/// (`build.py` probes: the Devanagari and Bengali headline, the body of Tamil, Thai and
/// Georgian letters, Ethiopic letters, Greek and Armenian capitals).
fn script_ink_ratio(script: ScriptKind) -> f32 {
    match script {
        ScriptKind::Hebrew => 0.86,
        ScriptKind::Arabic => 1.06,
        ScriptKind::Devanagari => 0.87,
        ScriptKind::Bengali => 0.89,
        ScriptKind::Tamil => 0.81,
        ScriptKind::Thai => 0.77,
        ScriptKind::Georgian => 0.79,
        _ => 1.0,
    }
}

/// The bundled family for `style` in `script`, if any. Persian, Urdu, Kurdish and the other
/// Arabic-script languages use the Arabic families, Hindi, Marathi and Nepali the Devanagari
/// ones; Latin Slant, 3D Pop, Wave and Ribbon keep the faces they were designed with (Barlow,
/// Bricolage). Georgian, Armenian and Ethiopic have one black face for every heavy style; their
/// Brush, Editorial and Mono use the device's fonts.
pub fn bundled_fx_family(style: FunkyStyle, script: ScriptKind) -> Option<&'static str> {
    use FunkyStyle as F;
    use ScriptKind as S;
    let poster = matches!(style, F::Slant | F::Extrude | F::Wave);
    let bubble = matches!(style, F::Neon | F::Sticker | F::Rainbow);
    let heavy = poster || bubble || matches!(style, F::Ribbon | F::Retro | F::Glitch);
    Some(match (style, script) {
        // Slant, 3D Pop, Wave: black italic posters.
        (_, S::Cyrillic | S::Hebrew) if poster => "Hushpeer Poster Italic",
        (_, S::Arabic) if poster => "Hushpeer Poster Arabic",
        (_, S::Greek) if poster => "Hushpeer Poster Greek",
        (_, S::Devanagari) if poster => "Hushpeer Poster Devanagari",
        (_, S::Bengali) if poster => "Hushpeer Poster Bengali",
        (_, S::Tamil) if poster => "Hushpeer Poster Tamil",
        (_, S::Thai) if poster => "Hushpeer Poster Thai",
        // Neon, Sticker, Rainbow (and Ribbon outside Latin): round and bubbly.
        (_, S::Latin | S::Hebrew) if bubble => "Hushpeer Bubble",
        (_, S::Cyrillic | S::Greek) if bubble => "Hushpeer Bubble Round",
        (F::Ribbon, S::Cyrillic | S::Hebrew) => "Hushpeer Round",
        (_, S::Arabic) if bubble || style == F::Ribbon => "Hushpeer Bubble Arabic",
        (F::Ribbon, S::Greek) => "Hushpeer Bubble Round",
        (_, S::Devanagari) if bubble || style == F::Ribbon => "Hushpeer Bubble Devanagari",
        (_, S::Bengali) if bubble || style == F::Ribbon => "Hushpeer Bubble Bengali",
        (_, S::Tamil) if bubble || style == F::Ribbon => "Hushpeer Bubble Tamil",
        (_, S::Thai) if bubble || style == F::Ribbon => "Hushpeer Bubble Thai",
        // Brush: handwriting.
        (F::Brush, S::Latin | S::Cyrillic) => "Hushpeer Brush",
        (F::Brush, S::Hebrew) => "Hushpeer Brush Hebrew",
        (F::Brush, S::Arabic) => "Hushpeer Brush Arabic",
        (F::Brush, S::Greek) => "Hushpeer Brush Greek",
        (F::Brush, S::Devanagari) => "Hushpeer Brush Devanagari",
        (F::Brush, S::Bengali) => "Hushpeer Brush Bengali",
        (F::Brush, S::Tamil) => "Hushpeer Brush Tamil",
        (F::Brush, S::Thai) => "Hushpeer Brush Thai",
        // Editorial: high-contrast serif.
        (F::Editorial, S::Latin | S::Cyrillic) => "Hushpeer Serif",
        (F::Editorial, S::Hebrew) => "Hushpeer Serif Hebrew",
        (F::Editorial, S::Arabic) => "Hushpeer Serif Arabic",
        (F::Editorial, S::Greek) => "Hushpeer Serif Greek",
        (F::Editorial, S::Devanagari) => "Hushpeer Serif Devanagari",
        (F::Editorial, S::Bengali) => "Hushpeer Serif Bengali",
        (F::Editorial, S::Tamil) => "Hushpeer Serif Tamil",
        (F::Editorial, S::Thai) => "Hushpeer Serif Thai",
        // Retro: condensed poster capitals.
        (F::Retro, S::Latin) => "Hushpeer Retro",
        (F::Retro, S::Cyrillic) => "Hushpeer Retro Cyrillic",
        (F::Retro, S::Hebrew) => "Hushpeer Retro Hebrew",
        (F::Retro, S::Arabic) => "Hushpeer Retro Arabic",
        (F::Retro, S::Greek) => "Hushpeer Retro Greek",
        // Glitch: the pixel face, or the condensed black faces where it has no letters.
        (F::Glitch, S::Latin | S::Cyrillic | S::Greek | S::Armenian | S::Hebrew | S::Arabic) => {
            "Hushpeer Pixel"
        }
        (F::Retro | F::Glitch, S::Devanagari) => "Hushpeer Retro Devanagari",
        (F::Retro | F::Glitch, S::Bengali) => "Hushpeer Retro Bengali",
        (F::Retro | F::Glitch, S::Tamil) => "Hushpeer Retro Tamil",
        (F::Retro | F::Glitch, S::Thai) => "Hushpeer Retro Thai",
        // Mono: monospace, or the plain sans of the IBM Plex or Noto family.
        (F::Mono, S::Latin | S::Cyrillic) => "Hushpeer Mono",
        (F::Mono, S::Hebrew) => "Hushpeer Mono Hebrew",
        (F::Mono, S::Arabic) => "Hushpeer Mono Arabic",
        (F::Mono, S::Greek) => "Hushpeer Mono Greek",
        (F::Mono, S::Devanagari) => "Hushpeer Mono Devanagari",
        (F::Mono, S::Bengali) => "Hushpeer Mono Bengali",
        (F::Mono, S::Tamil) => "Hushpeer Mono Tamil",
        (F::Mono, S::Thai) => "Hushpeer Mono Thai",
        // Georgian, Armenian, Ethiopic: a black face (condensed for Retro).
        (F::Retro, S::Georgian) => "Hushpeer Retro Georgian",
        (F::Retro, S::Armenian) => "Hushpeer Retro Armenian",
        (_, S::Georgian) if heavy => "Hushpeer Poster Georgian",
        (_, S::Armenian) if heavy => "Hushpeer Poster Armenian",
        (_, S::Ethiopic) if heavy => "Hushpeer Poster Ethiopic",
        _ => return None,
    })
}

/// Visual corrections, checked on the style matrix (`--preview-menu=funky-matrix-<page>`), for
/// faces whose measured letters do not stand for their apparent size: Changa's Kufi alef is
/// short for its large bodies, Karantina's condensed Hebrew reads small, Amiri's Naskh reads
/// light next to Playfair Display.
fn optical_correction(family: &str) -> f32 {
    match family {
        "Hushpeer Retro Arabic" => 0.88,
        "Hushpeer Retro Hebrew" => 1.10,
        "Hushpeer Serif Arabic" => 1.08,
        _ => 1.0,
    }
}

fn bundled_fx_font(family: &str) -> Option<&'static BundledFxFont> {
    BUNDLED_FX_FONTS.iter().find(|f| f.family == family)
}

/// Per-style size factor on top of the letter-height normalisation, so the styles also look the
/// same size as each other: monospace and pill styles run wide and are set a little smaller;
/// condensed (Retro, the pixel face of Glitch) and lowercase script (Brush) faces look small at
/// equal capital height and are set larger.
fn style_size_factor(style: FunkyStyle) -> f32 {
    match style {
        FunkyStyle::Mono => 0.84,
        FunkyStyle::Ribbon => 0.88,
        FunkyStyle::Neon | FunkyStyle::Sticker | FunkyStyle::Rainbow | FunkyStyle::Editorial => 0.94,
        FunkyStyle::Retro => 1.22,
        FunkyStyle::Brush => 1.15,
        FunkyStyle::Glitch => 1.25,
        _ => 1.0,
    }
}

/// Typeface for `style` in `script`.
///
/// Latin, Cyrillic, Hebrew and Arabic (and Greek for Glitch) use bundled fonts,
/// chosen per style to share one vibe, and sized so their letters stand at the same height
/// (`FX_TARGET_INK`, `script_ink_ratio`). Other scripts use the device's fonts (`FontTable`)
/// with the style's weight and slant and a per-script optical size.
pub fn fx_font(style: FunkyStyle, script: ScriptKind) -> FxFont {
    let factor = style_size_factor(style);
    let line_height = script.line_height_factor();
    if let Some(font) = bundled_fx_family(style, script).and_then(bundled_fx_font) {
        // A family that also serves this style's Latin keeps its designer's balance between
        // scripts; otherwise the script's letters are matched to the Latin capitals.
        let (ink, ratio) = if bundled_fx_family(style, ScriptKind::Latin) == Some(font.family) {
            (font.latin_ink, 1.0)
        } else {
            (font.script_ink, script_ink_ratio(script))
        };
        return FxFont {
            family: font.family.into(),
            // Bundled faces are single static instances marked Regular: requesting anything
            // else would make the platform synthesise bold or italic, or skip the face.
            weight: FontWeight::NORMAL,
            italic: false,
            size_scale: factor * FX_TARGET_INK * ratio / ink * optical_correction(font.family),
            line_height,
        };
    }

    let fallback;
    let table = match FONT_TABLE.get() {
        Some(t) => t,
        None => {
            fallback = build_font_table(&[], "Barlow", "Bricolage Grotesque");
            &fallback
        }
    };
    let (role, mut weight, italic) = style_typography(style);
    if script == ScriptKind::Latin {
        match style {
            FunkyStyle::Slant | FunkyStyle::Extrude | FunkyStyle::Wave => {
                return FxFont {
                    family: table.latin_poster.clone(),
                    weight,
                    italic,
                    size_scale: factor * FX_TARGET_INK / BARLOW_INK,
                    line_height,
                };
            }
            FunkyStyle::Ribbon => {
                return FxFont {
                    family: table.latin_display.clone(),
                    weight,
                    italic,
                    size_scale: factor * FX_TARGET_INK / BRICOLAGE_INK,
                    line_height,
                };
            }
            _ => {}
        }
    }

    // Device fonts. Calligraphic faces draw small on their em; Nastaliq needs tall lines.
    let family = table.family(script, role);
    let lower = family.to_ascii_lowercase();
    let mut face_scale = factor;
    let mut line_height = line_height;
    if lower == "aldhabi" {
        face_scale = 1.4;
    } else if ["andalus", "arabic typesetting", "traditional arabic", "gabriola", "diwan", "yad"]
        .iter()
        .any(|k| lower.contains(k))
    {
        face_scale *= 1.2;
    } else if lower.contains("nastaliq") {
        line_height = line_height.max(1.9);
    }
    if role == FontRole::Script && script == ScriptKind::Arabic {
        weight = FontWeight::NORMAL;
    }
    FxFont {
        family,
        weight,
        italic,
        size_scale: face_scale * script.optical_size_scale(),
        line_height,
    }
}

/// Returns `(font_family, weight, italic, visual_size_scale)` for `style` in `script`.
pub fn resolve_funky_typography(
    style: FunkyStyle,
    script: ScriptKind,
) -> (SharedString, FontWeight, bool, f32) {
    let f = fx_font(style, script);
    (f.family, f.weight, f.italic, f.size_scale)
}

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

/// Returns the resolved flag-only COLR/CPAL color font family (`Hushpeer Flags`).
/// Contains ONLY regional indicators and subdivision flag tag sequences with UI-matched vertical
/// metrics, so it can safely be applied directly to text inputs (`Input` / `SearchField` /
/// `TextField`) without intercepting Latin, digits, punctuation, or non-flag ZWJ emojis.
pub fn flag_font_family() -> SharedString {
    RESOLVED_FLAG_FAMILY
        .get()
        .cloned()
        .unwrap_or_else(|| "Hushpeer Flags".into())
}

/// Returns the platform's native color emoji font family (e.g. `Segoe UI Emoji` on Windows),
/// used to ensure VS16 BMP symbols and keycaps (`♠️`, `♥️`, `©️`, `#️⃣`, `1️⃣`, ...) render in
/// full color rather than monochrome UI text glyphs.
pub fn color_emoji_font_family() -> Option<SharedString> {
    RESOLVED_COLOR_EMOJI_FAMILY.get().cloned().flatten()
}

#[inline]
fn is_regional_indicator(c: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&c)
}

#[inline]
fn is_tag_spec_char(c: char) -> bool {
    ('\u{E0020}'..='\u{E007E}').contains(&c)
}

#[inline]
fn is_skin_tone_modifier(c: char) -> bool {
    ('\u{1F3FB}'..='\u{1F3FF}').contains(&c)
}

#[inline]
fn is_direct_flag_pua(c: char) -> bool {
    ('\u{F0001}'..='\u{F0003}').contains(&c)
}

/// Direct PUA glyph mappings baked into `HushpeerFlags.ttf` for the 3 ISO 3166-2 subdivision
/// flags. Windows DirectWrite strips Default_Ignorable tag characters (`U+E0020..U+E007F`) before
/// OpenType GSUB runs, so routing England/Scotland/Wales to direct COLR/CPAL PUA codepoints at
/// display time guarantees crisp full-color flags while keeping standard Unicode on disk/clipboard.
const SUBDIVISION_FLAG_MAP: [(&str, char); 3] = [
    ("\u{1F3F4}\u{E0067}\u{E0062}\u{E0065}\u{E006E}\u{E0067}\u{E007F}", '\u{F0001}'), // England
    ("\u{1F3F4}\u{E0067}\u{E0062}\u{E0073}\u{E0063}\u{E0074}\u{E007F}", '\u{F0002}'), // Scotland
    ("\u{1F3F4}\u{E0067}\u{E0062}\u{E0077}\u{E006C}\u{E0073}\u{E007F}", '\u{F0003}'), // Wales
];

/// Direct PUA glyph mappings baked into `HushpeerFlags.ttf` for the exact 25 Unicode 15.1
/// VS16/keycap emojis whose base codepoint exists monochrome in Windows `Segoe UI`. Encoding
/// standalone occurrences inside text boxes guarantees full-color rendering + single-backspace
/// deletion while decoding right back to pure standard Unicode on send / search.
const INPUT_DIRECT_EMOJI_MAP: [(&str, char); 25] = [
    ("\u{2660}\u{FE0F}", '\u{F0010}'),          // ♠️
    ("\u{2665}\u{FE0F}", '\u{F0011}'),          // ♥️
    ("\u{2666}\u{FE0F}", '\u{F0012}'),          // ♦️
    ("\u{2663}\u{FE0F}", '\u{F0013}'),          // ♣️
    ("\u{2197}\u{FE0F}", '\u{F0014}'),          // ↗️
    ("\u{2199}\u{FE0F}", '\u{F0015}'),          // ↙️
    ("\u{2194}\u{FE0F}", '\u{F0016}'),          // ↔️
    ("\u{203C}\u{FE0F}", '\u{F0017}'),          // ‼️
    ("\u{00A9}\u{FE0F}", '\u{F0018}'),          // ©️
    ("\u{00AE}\u{FE0F}", '\u{F0019}'),          // ®️
    ("\u{2122}\u{FE0F}", '\u{F001A}'),          // ™️
    ("#\u{FE0F}\u{20E3}", '\u{F001B}'),         // #️⃣
    ("*\u{FE0F}\u{20E3}", '\u{F001C}'),         // *️⃣
    ("0\u{FE0F}\u{20E3}", '\u{F001D}'),         // 0️⃣
    ("1\u{FE0F}\u{20E3}", '\u{F001E}'),         // 1️⃣
    ("2\u{FE0F}\u{20E3}", '\u{F001F}'),         // 2️⃣
    ("3\u{FE0F}\u{20E3}", '\u{F0020}'),         // 3️⃣
    ("4\u{FE0F}\u{20E3}", '\u{F0021}'),         // 4️⃣
    ("5\u{FE0F}\u{20E3}", '\u{F0022}'),         // 5️⃣
    ("6\u{FE0F}\u{20E3}", '\u{F0023}'),         // 6️⃣
    ("7\u{FE0F}\u{20E3}", '\u{F0024}'),         // 7️⃣
    ("8\u{FE0F}\u{20E3}", '\u{F0025}'),         // 8️⃣
    ("9\u{FE0F}\u{20E3}", '\u{F0026}'),         // 9️⃣
    ("\u{25AA}\u{FE0F}", '\u{F0027}'),          // ▪️
    ("\u{25AB}\u{FE0F}", '\u{F0028}'),          // ▫️
];

/// Maps subdivision flag tag sequences to their direct PUA display glyphs in `HushpeerFlags.ttf`.
/// All other emojis pass through borrowed with zero allocation.
pub fn display_flag_glyph<'a>(glyph: &'a str) -> Cow<'a, str> {
    if glyph.as_bytes().first() == Some(&0xF0) {
        for &(seq, pua) in &SUBDIVISION_FLAG_MAP {
            if glyph == seq {
                return Cow::Owned(pua.to_string());
            }
        }
    }
    Cow::Borrowed(glyph)
}

/// Replaces subdivision flag tag sequences in `s` with their direct `HushpeerFlags.ttf` PUA
/// codepoints for display in chat/UI elements. Zero-allocation fast-path when absent.
fn map_subdivision_flags_for_display<'a>(s: &'a str) -> Cow<'a, str> {
    if !s.contains('\u{E007F}') {
        return Cow::Borrowed(s);
    }
    let mut out = s.to_string();
    for &(seq, pua) in &SUBDIVISION_FLAG_MAP {
        if out.contains(seq) {
            let mut buf = [0u8; 4];
            out = out.replace(seq, pua.encode_utf8(&mut buf));
        }
    }
    Cow::Owned(out)
}

/// Encodes subdivision flags and standalone Segoe-UI-colliding VS16/keycap emojis to their direct
/// `HushpeerFlags.ttf` PUA codepoints for live editing inside `Input` / `SearchField` / `TextField`.
/// Never splits ZWJ sequences (e.g. `🙂‍↔️` stays completely untouched).
pub fn encode_emojis_for_input<'a>(s: &'a str) -> Cow<'a, str> {
    if s.is_ascii() {
        return Cow::Borrowed(s);
    }
    let has_subdiv = s.contains('\u{E007F}');
    let has_vs16 = s.contains('\u{FE0F}');
    if !has_subdiv && !has_vs16 {
        return Cow::Borrowed(s);
    }

    let mut out = String::with_capacity(s.len());
    let mut changed = false;
    let mut idx = 0;
    let bytes = s.as_bytes();
    while idx < bytes.len() {
        let rest = &s[idx..];
        let mut matched = false;

        if has_subdiv && rest.as_bytes().first() == Some(&0xF0) {
            for &(seq, pua) in &SUBDIVISION_FLAG_MAP {
                if rest.starts_with(seq) {
                    out.push(pua);
                    idx += seq.len();
                    changed = true;
                    matched = true;
                    break;
                }
            }
        }
        if matched {
            continue;
        }

        if has_vs16 {
            let prev_is_zwj = s[..idx].ends_with('\u{200D}');
            if !prev_is_zwj {
                for &(seq, pua) in &INPUT_DIRECT_EMOJI_MAP {
                    if rest.starts_with(seq) {
                        let after = &rest[seq.len()..];
                        if !after.starts_with('\u{200D}') {
                            out.push(pua);
                            idx += seq.len();
                            changed = true;
                            matched = true;
                            break;
                        }
                    }
                }
            }
        }
        if matched {
            continue;
        }

        let ch = rest.chars().next().unwrap();
        out.push(ch);
        idx += ch.len_utf8();
    }

    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(s)
    }
}

/// Decodes any internal `HushpeerFlags.ttf` display PUA codepoints back into 100% standard
/// Unicode emoji sequences (for storage, sending, searching, and clipboard export).
pub fn decode_emojis_from_input<'a>(s: &'a str) -> Cow<'a, str> {
    // Fast-path: U+F0001..U+F0028 all begin with UTF-8 leading byte 0xF3.
    if !s.as_bytes().contains(&0xF3) {
        return Cow::Borrowed(s);
    }
    let mut out = String::with_capacity(s.len() + 16);
    let mut changed = false;
    for ch in s.chars() {
        if ('\u{F0001}'..='\u{F0028}').contains(&ch) {
            if let Some(&(seq, _)) = SUBDIVISION_FLAG_MAP
                .iter()
                .chain(INPUT_DIRECT_EMOJI_MAP.iter())
                .find(|&&(_, pua)| pua == ch)
            {
                out.push_str(seq);
                changed = true;
                continue;
            }
        }
        out.push(ch);
    }
    if changed {
        Cow::Owned(out)
    } else {
        Cow::Borrowed(s)
    }
}

/// True for regional-indicator country flags (e.g. `🇺🇸`, `🇻🇦`, `🇻🇨`, `🇹🇿`, `🇪🇬`, `🇵🇸`)
/// and ISO 3166-2 subdivision tag-sequence flags (`🏴󠁧󠁢󠁥󠁮󠁧󠁿`, `🏴󠁧󠁢󠁳󠁣󠁴󠁿`, `🏴󠁧󠁢󠁷󠁬󠁳󠁿`) that Windows'
/// `Segoe UI Emoji` omits or collapses into letters / plain black flags.
pub fn is_flag_emoji_glyph(s: &str) -> bool {
    let mut chars = s.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if is_direct_flag_pua(c) => true,
        (Some(a), Some(b)) if is_regional_indicator(a) && is_regional_indicator(b) => true,
        (Some('\u{1F3F4}'), Some(b)) if is_tag_spec_char(b) => {
            for c in chars {
                if c == '\u{E007F}' {
                    return true;
                }
                if !is_tag_spec_char(c) {
                    return false;
                }
            }
            false
        }
        _ => false,
    }
}

/// Returns sorted, non-overlapping UTF-8 byte ranges for every regional-indicator country flag
/// and ISO 3166-2 subdivision flag tag sequence (`🏴󠁧󠁢󠁥󠁮󠁧󠁿`, `🏴󠁧󠁢󠁳󠁣󠁴󠁿`, `🏴󠁧󠁢󠁷󠁬󠁳󠁿`) in `s`.
pub fn find_flag_emoji_ranges(s: &str) -> Vec<Range<usize>> {
    // Fast-path: regional indicators & U+1F3F4 start with 0xF0; direct PUA flags start with 0xF3.
    if !s.as_bytes().iter().any(|&b| b == 0xF0 || b == 0xF3) {
        return Vec::new();
    }
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let mut ranges = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let (start, ch) = chars[i];
        if is_direct_flag_pua(ch) {
            ranges.push(start..(start + ch.len_utf8()));
            i += 1;
            continue;
        }
        if is_regional_indicator(ch)
            && i + 1 < chars.len()
            && is_regional_indicator(chars[i + 1].1)
        {
            let (next_idx, next_ch) = chars[i + 1];
            ranges.push(start..(next_idx + next_ch.len_utf8()));
            i += 2;
            continue;
        }
        if ch == '\u{1F3F4}' && i + 1 < chars.len() && is_tag_spec_char(chars[i + 1].1) {
            let mut j = i + 1;
            while j < chars.len() && is_tag_spec_char(chars[j].1) {
                j += 1;
            }
            if j < chars.len() && chars[j].1 == '\u{E007F}' {
                let (end_idx, end_ch) = chars[j];
                ranges.push(start..(end_idx + end_ch.len_utf8()));
                i = j + 1;
                continue;
            }
        }
        i += 1;
    }
    ranges
}

/// Computes sorted, non-overlapping `(byte_range, font_family)` overrides so:
/// - Country & subdivision flags route through `flag_font_family()` (`Hushpeer Flags`)
/// - Keycaps (`#️⃣`, `*️⃣`, `0️⃣..9️⃣`) and BMP VS16 emojis (`♠️`, `♥️`, `©️`, `‼️`, `↗️`, ...) —
///   including full ZWJ sequences containing VS16 (`🙂‍↔️`, `❤️‍🔥`, `🏴‍☠️`, `🏳️‍🌈`) — route intact
///   through the native color emoji font (`Segoe UI Emoji`) so the UI text font never steals them.
fn find_emoji_font_overrides(
    s: &str,
    flag_family: &SharedString,
    color_emoji_family: Option<&SharedString>,
) -> Vec<(Range<usize>, SharedString)> {
    if s.is_ascii() {
        return Vec::new();
    }
    let has_flag_lead = s.as_bytes().iter().any(|&b| b == 0xF0 || b == 0xF3);
    let has_vs_or_keycap =
        color_emoji_family.is_some() && (s.contains('\u{FE0F}') || s.contains('\u{20E3}'));
    if !has_flag_lead && !has_vs_or_keycap {
        return Vec::new();
    }

    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let (start, ch) = chars[i];

        // 0. Direct PUA subdivision flag glyph (England/Scotland/Wales)
        if has_flag_lead && is_direct_flag_pua(ch) {
            out.push((start..(start + ch.len_utf8()), flag_family.clone()));
            i += 1;
            continue;
        }

        // 1. Regional indicator country flag (2-char pair)
        if has_flag_lead
            && is_regional_indicator(ch)
            && i + 1 < chars.len()
            && is_regional_indicator(chars[i + 1].1)
        {
            let (next_idx, next_ch) = chars[i + 1];
            out.push((start..(next_idx + next_ch.len_utf8()), flag_family.clone()));
            i += 2;
            continue;
        }

        // 2. Unmapped subdivision tag-sequence flag (fallback for any future ISO-3166-2 flag)
        if has_flag_lead
            && ch == '\u{1F3F4}'
            && i + 1 < chars.len()
            && is_tag_spec_char(chars[i + 1].1)
        {
            let mut j = i + 1;
            while j < chars.len() && is_tag_spec_char(chars[j].1) {
                j += 1;
            }
            if j < chars.len() && chars[j].1 == '\u{E007F}' {
                let (end_idx, end_ch) = chars[j];
                out.push((start..(end_idx + end_ch.len_utf8()), flag_family.clone()));
                i = j + 1;
                continue;
            }
        }

        // 3. Whole emoji cluster scan (keeps ZWJ sequences atomic & fixes BMP VS16 / keycaps)
        if has_vs_or_keycap {
            let mut j = i + 1;
            let mut saw_vs16 = false;
            let mut saw_keycap = false;
            let mut saw_zwj = false;

            if j < chars.len() && is_skin_tone_modifier(chars[j].1) {
                j += 1;
            }
            if j < chars.len() && chars[j].1 == '\u{FE0F}' {
                saw_vs16 = true;
                j += 1;
            }
            if j < chars.len() && chars[j].1 == '\u{20E3}' {
                saw_keycap = true;
                j += 1;
            }
            while j < chars.len() && chars[j].1 == '\u{200D}' {
                saw_zwj = true;
                j += 1;
                if j < chars.len() {
                    j += 1; // joined base char
                    if j < chars.len() && is_skin_tone_modifier(chars[j].1) {
                        j += 1;
                    }
                    if j < chars.len() && chars[j].1 == '\u{FE0F}' {
                        saw_vs16 = true;
                        j += 1;
                    }
                    if j < chars.len() && chars[j].1 == '\u{20E3}' {
                        saw_keycap = true;
                        j += 1;
                    }
                }
            }

            if saw_keycap || (saw_vs16 && (ch <= '\u{3299}' || saw_zwj)) {
                if let Some(emoji_fam) = color_emoji_family {
                    let end = if j < chars.len() { chars[j].0 } else { s.len() };
                    out.push((start..end, emoji_fam.clone()));
                }
                i = j;
                continue;
            }
            if saw_zwj {
                // Skip past intact non-VS16 ZWJ sequence without splitting it.
                i = j;
                continue;
            }
        }

        i += 1;
    }
    out
}

/// Renders text inheriting parent style while routing country & subdivision flag sequences
/// through the bundled flag-only COLR/CPAL font and VS16 BMP / keycap emojis through the native
/// color emoji font (zero overhead fast-path for plain ASCII / standard text).
pub fn render_flag_text(text: impl Into<SharedString>) -> AnyElement {
    render_text(text.into(), None)
}

/// A name (a person's, a chat's, a file's) on a line of its own, in its own direction and at the
/// start of its place, with [`render_flag_text`]'s fonts.
pub fn render_name(name: &str) -> AnyElement {
    if !bidi::contains_rtl(name) {
        return render_text(name.to_string().into(), Some(true));
    }
    // Every message row and list row asks for its names on every frame.
    thread_local! {
        static NAMES: std::cell::RefCell<layout_cache::LayoutCache<SharedString>> =
            std::cell::RefCell::new(layout_cache::LayoutCache::new(512));
    }
    use std::hash::{Hash, Hasher};
    let mut h = layout_cache::hasher();
    name.hash(&mut h);
    let key = h.finish();
    let line = NAMES.with(|c| c.borrow_mut().get(key)).unwrap_or_else(|| {
        let line = SharedString::from(hushpeer_core::bidi_labels::name_line(name));
        NAMES.with(|c| c.borrow_mut().insert(key, line.clone()));
        line
    });
    render_text(line, Some(true))
}

/// A line of the interface with names in it, put in by `hushpeer_core::bidi_labels::embed_name`.
pub fn render_label(text: &str) -> AnyElement {
    render_text(hushpeer_core::bidi_labels::label(text).into(), Some(true))
}

/// A notice in a conversation ("... joined the group"): one with a right-to-left name was made by
/// `hushpeer_core::bidi_labels::label`, which starts it with its direction.
pub fn render_notice(text: SharedString) -> AnyElement {
    if hushpeer_core::bidi_intent::explicit_direction(&text).is_some() {
        render_text(text, Some(true))
    } else {
        render_flag_text(text)
    }
}

/// A one-line preview of a message, made by `hushpeer_core::bidi_labels::preview`: on the side
/// its bubble's text is on.
pub fn render_preview(line: impl Into<SharedString>) -> AnyElement {
    render_text(line.into(), Some(false))
}

/// `line`: a line made by `bidi_labels`, and whether it stays at the start in either direction.
fn render_text(text: SharedString, line: Option<bool>) -> AnyElement {
    let after_flags: SharedString = match map_subdivision_flags_for_display(&text) {
        Cow::Borrowed(_) => text,
        Cow::Owned(mapped) => mapped.into(),
    };
    // Text stays in logical order: every platform text system reorders and shapes
    // right-to-left runs itself (see `bidi`). GPUI's own line wrapping assumes left-to-right
    // glyph order, so text with right-to-left letters goes through `BidiParagraph`.
    let display = after_flags;
    if bidi::contains_rtl(&display) {
        let paragraph = paragraph::bidi_paragraph(
            display,
            fx_text::EmojiFonts {
                flag: flag_font_family(),
                color: color_emoji_font_family(),
            },
        );
        return match line {
            Some(at_start) => paragraph.line(at_start),
            None => paragraph,
        }
        .into_any_element();
    }
    let color_emoji = color_emoji_font_family();
    // The bundled flag font exists because Windows' emoji font has no flags; elsewhere the
    // platform emoji font draws them.
    let flag_family = match &color_emoji {
        Some(emoji) if !cfg!(target_os = "windows") => emoji.clone(),
        _ => flag_font_family(),
    };
    let overrides = find_emoji_font_overrides(&display, &flag_family, color_emoji.as_ref());
    if overrides.is_empty() {
        display.into_any_element()
    } else {
        // `with_highlights` splits `TextRun` boundaries at each emoji span so
        // `with_font_family_overrides` switches only those runs to their target color font.
        let split_highlights: Vec<_> = overrides
            .iter()
            .map(|(r, _)| (r.clone(), HighlightStyle::default()))
            .collect();
        StyledText::new(display)
            .with_highlights(split_highlights)
            .with_font_family_overrides(overrides)
            .into_any_element()
    }
}

/// Initializes `gpui-kit`, `gpui-kit-material`, the embedded display fonts, and the initial M3 Expressive theme.
/// Must be called once before opening the main window.
pub fn init_hushpeer(cx: &mut App, controller: ThemeController) {
    gpui_kit::init(cx);
    gpui_kit_material::init(cx);
    smart_input::bind_keys(cx);
    gpui_kit_material::motion::set_motion_scheme(gpui_kit_material::motion::MotionScheme::Expressive);
    let _ = cx.text_system().add_fonts(vec![
        std::borrow::Cow::Borrowed(FUNKY_FONT_BYTES),
        std::borrow::Cow::Borrowed(BRAND_FONT_BYTES),
        std::borrow::Cow::Borrowed(FLAG_EMOJI_FONT_BYTES),
    ]);
    let _ = cx.text_system().add_fonts(
        BUNDLED_FX_FONTS
            .iter()
            .map(|f| std::borrow::Cow::Borrowed(f.bytes))
            .collect(),
    );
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
        .find(|n| n.contains("Hushpeer Flags"))
        .cloned()
        .unwrap_or_else(|| "Hushpeer Flags".to_string());
    let detected_color_emoji = ["Segoe UI Emoji", "Apple Color Emoji", "Noto Color Emoji"]
        .into_iter()
        .find_map(|preferred| {
            names
                .iter()
                .find(|n| n.eq_ignore_ascii_case(preferred))
                .cloned()
                .map(SharedString::from)
        });
    let _ = FONT_TABLE.set(build_font_table(&names, &detected_funky, &detected_brand));
    let _ = RESOLVED_FUNKY_FAMILY.set(detected_funky.into());
    let _ = RESOLVED_BRAND_FAMILY.set(detected_brand.into());
    let _ = RESOLVED_FLAG_FAMILY.set(detected_flag.into());
    let _ = RESOLVED_COLOR_EMOJI_FAMILY.set(detected_color_emoji);
    avatar::prewarm_avatars();
    theme::init_component_theme(controller.scheme(), controller.scale, cx);
}

#[cfg(test)]
mod emoji_font_tests {
    use super::*;

    #[test]
    fn detects_regional_and_subdivision_flags() {
        assert!(is_flag_emoji_glyph("🇺🇸"));
        assert!(is_flag_emoji_glyph("🇻🇦"));
        assert!(is_flag_emoji_glyph("🏴󠁧󠁢󠁥󠁮󠁧󠁿"));
        assert!(is_flag_emoji_glyph("🏴󠁧󠁢󠁳󠁣󠁴󠁿"));
        assert!(is_flag_emoji_glyph("🏴󠁧󠁢󠁷󠁬󠁳󠁿"));
        assert!(!is_flag_emoji_glyph("🏴"));
        assert!(!is_flag_emoji_glyph("🏴‍☠️"));
        assert!(!is_flag_emoji_glyph("🏳️‍🌈"));
        assert!(!is_flag_emoji_glyph("😀"));
    }

    #[test]
    fn finds_adjacent_country_and_subdivision_flag_ranges() {
        let s = "Hi 🇻🇦🇻🇨🇹🇿 and 🏴󠁧󠁢󠁥󠁮󠁧󠁿🏴󠁧󠁢󠁳󠁣󠁴󠁿🏴󠁧󠁢󠁷󠁬󠁳󠁿 🏴‍☠️";
        let ranges = find_flag_emoji_ranges(s);
        let slices: Vec<&str> = ranges.iter().map(|r| &s[r.clone()]).collect();
        assert_eq!(slices, vec!["🇻🇦", "🇻🇨", "🇹🇿", "🏴󠁧󠁢󠁥󠁮󠁧󠁿", "🏴󠁧󠁢󠁳󠁣󠁴󠁿", "🏴󠁧󠁢󠁷󠁬󠁳󠁿"]);
    }

    #[test]
    fn overrides_keep_zwj_atomic_and_route_keycaps_and_flags() {
        let flag_fam: SharedString = "Hushpeer Flags".into();
        let emoji_fam: SharedString = "Segoe UI Emoji".into();
        let s = "ok 🇻🇦 🏴󠁧󠁢󠁥󠁮󠁧󠁿 🏴‍☠️ 1️⃣ ©️ ♠️ 🙂‍↔️ ❤️‍🔥";
        let ov = find_emoji_font_overrides(s, &flag_fam, Some(&emoji_fam));
        let pairs: Vec<(&str, &str)> = ov
            .iter()
            .map(|(r, f)| (&s[r.clone()], f.as_ref()))
            .collect();
        assert_eq!(
            pairs,
            vec![
                ("🇻🇦", "Hushpeer Flags"),
                ("🏴󠁧󠁢󠁥󠁮󠁧󠁿", "Hushpeer Flags"),
                ("🏴‍☠️", "Segoe UI Emoji"),
                ("1️⃣", "Segoe UI Emoji"),
                ("©️", "Segoe UI Emoji"),
                ("♠️", "Segoe UI Emoji"),
                ("🙂‍↔️", "Segoe UI Emoji"),
                ("❤️‍🔥", "Segoe UI Emoji"),
            ]
        );
    }

    #[test]
    fn ascii_fast_path_returns_empty() {
        let flag_fam: SharedString = "Hushpeer Flags".into();
        let emoji_fam: SharedString = "Segoe UI Emoji".into();
        assert!(find_emoji_font_overrides("Hello 123 #tag *bold*", &flag_fam, Some(&emoji_fam)).is_empty());
        assert!(find_emoji_font_overrides("Copyright © 2026", &flag_fam, Some(&emoji_fam)).is_empty());
    }

    #[test]
    fn input_emoji_roundtrip_preserves_zwj_and_standard_unicode() {
        let raw = "Hi 123 © 🇻🇦 🏴󠁧󠁢󠁥󠁮󠁧󠁿🏴󠁧󠁢󠁳󠁣󠁴󠁿🏴󠁧󠁢󠁷󠁬󠁳󠁿 🏴‍☠️ 1️⃣#️⃣©️♠️ ↔️ 🙂‍↔️ 🩷";
        let enc = encode_emojis_for_input(raw);
        assert!(enc.contains('\u{F0001}'));
        assert!(enc.contains('\u{F0002}'));
        assert!(enc.contains('\u{F0003}'));
        assert!(enc.contains('\u{F001E}')); // 1️⃣
        assert!(enc.contains('\u{F0016}')); // standalone ↔️
        assert!(enc.contains("🙂\u{200D}↔️")); // ZWJ 🙂‍↔️ untouched!
        assert!(enc.contains("🏴\u{200D}☠️")); // Pirate flag untouched!
        assert!(enc.contains("Hi 123 © ")); // Plain digits & © untouched!
        assert_eq!(decode_emojis_from_input(&enc), raw);
        // Idempotent re-encoding
        assert!(matches!(encode_emojis_for_input(&enc), Cow::Borrowed(_)));
    }
}

#[cfg(test)]
mod fx_font_tests {
    use super::{BUNDLED_FX_FONTS, bundled_fx_family, bundled_fx_font, fx_font};
    use hushpeer_core::{FunkyStyle, ScriptKind};

    #[test]
    fn every_mapping_points_at_a_bundled_font_and_every_font_is_used() {
        let mut used = vec![false; BUNDLED_FX_FONTS.len()];
        for style in FunkyStyle::ALL {
            for script in ScriptKind::ALL {
                if let Some(family) = bundled_fx_family(style, script) {
                    let ix = BUNDLED_FX_FONTS
                        .iter()
                        .position(|f| f.family == family)
                        .unwrap_or_else(|| panic!("{family} is not bundled"));
                    used[ix] = true;
                }
            }
        }
        for (font, used) in BUNDLED_FX_FONTS.iter().zip(used) {
            let marks_only = font.family.starts_with("Hushpeer Marks");
            assert!(used || marks_only, "{} is bundled but never used", font.family);
            // The family name is in the font's name table (UTF-16BE), so lookups by name work.
            let utf16: Vec<u8> = font.family.encode_utf16().flat_map(u16::to_be_bytes).collect();
            assert!(
                font.bytes.windows(utf16.len()).any(|w| w == utf16.as_slice()),
                "{} not found in its file",
                font.family
            );
            assert!(font.bytes.starts_with(&[0, 1, 0, 0]), "{} is not a TrueType file", font.family);
        }
    }

    #[test]
    fn styles_in_the_main_scripts_use_bundled_fonts_at_calibrated_sizes() {
        use ScriptKind as S;
        for style in FunkyStyle::ALL {
            for script in [
                S::Latin,
                S::Cyrillic,
                S::Greek,
                S::Hebrew,
                S::Arabic,
                S::Devanagari,
                S::Bengali,
                S::Tamil,
                S::Thai,
            ] {
                let f = fx_font(style, script);
                let bundled = bundled_fx_font(&f.family).is_some()
                    || matches!(f.family.as_ref(), "Barlow" | "Bricolage Grotesque");
                assert!(bundled, "{style:?} in {script:?} uses {}", f.family);
                assert!(
                    (0.7..=1.6).contains(&f.size_scale),
                    "{style:?} in {script:?}: size scale {}",
                    f.size_scale
                );
            }
        }
        // A style's letters stand at the same height in every script: Arabic poster text is
        // scaled so its alef matches Latin capitals (x 1.06).
        let latin = fx_font(FunkyStyle::Extrude, ScriptKind::Latin);
        let arabic = fx_font(FunkyStyle::Extrude, ScriptKind::Arabic);
        let latin_cap = latin.size_scale * 0.700;
        let arabic_alef = arabic.size_scale * 0.760;
        assert!((arabic_alef / latin_cap - 1.06).abs() < 0.01);
    }
}
