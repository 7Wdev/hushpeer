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
pub mod lru_strings;
pub mod paragraph;
pub mod scrollbar;
pub mod sidebar;
pub mod theme_state;
pub mod timeline;

pub use app::HushpeerApp;
pub use gpui_kit_material::icons::Assets;
pub use theme_state::ThemeController;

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
    /// Bundled Barlow Black Italic (Slant, 3D Pop, Wave).
    latin_poster: SharedString,
    /// Bundled Bricolage Grotesque ExtraBold (Neon, Ribbon, Glitch).
    latin_display: SharedString,
    /// Rounded chunky face (Sticker, Rainbow).
    latin_chunky: SharedString,
    /// Condensed heavy face (Retro), also used for Cyrillic and Greek when it covers them.
    latin_retro: SharedString,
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

fn pick_system_font(names: &[String], candidates: &[&str], fallback: &str) -> SharedString {
    find_installed_font(names, candidates).unwrap_or_else(|| fallback.to_string().into())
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
        latin_chunky: pick_system_font(
            names,
            &["Cooper Black", "Showcard Gothic", "Arial Rounded MT Bold", "Segoe UI Black", "Inter Black"],
            brand,
        ),
        latin_retro: pick_system_font(
            names,
            &["Impact", "Haettenschweiler", "Arial Black", "Inter Display Black"],
            funky,
        ),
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

/// Typeface for `style` in `script`.
pub fn fx_font(style: FunkyStyle, script: ScriptKind) -> FxFont {
    let fallback;
    let table = match FONT_TABLE.get() {
        Some(t) => t,
        None => {
            fallback = build_font_table(&[], "Barlow", "Bricolage Grotesque");
            &fallback
        }
    };
    let (role, mut weight, italic) = style_typography(style);
    let latin = script == ScriptKind::Latin;
    let family = match style {
        FunkyStyle::Slant | FunkyStyle::Extrude | FunkyStyle::Wave if latin => {
            table.latin_poster.clone()
        }
        FunkyStyle::Neon | FunkyStyle::Ribbon | FunkyStyle::Glitch if latin => {
            table.latin_display.clone()
        }
        FunkyStyle::Sticker | FunkyStyle::Rainbow if latin => table.latin_chunky.clone(),
        FunkyStyle::Retro if matches!(script, ScriptKind::Latin | ScriptKind::Cyrillic | ScriptKind::Greek) => {
            table.latin_retro.clone()
        }
        _ => table.family(script, role),
    };

    // Typeface-specific corrections: calligraphic faces draw small on their em, monospace and
    // condensed faces draw wide.
    let lower = family.to_ascii_lowercase();
    let mut face_scale = match style {
        FunkyStyle::Mono => 0.8,
        FunkyStyle::Ribbon => 0.86,
        FunkyStyle::Neon | FunkyStyle::Sticker | FunkyStyle::Rainbow => 0.94,
        FunkyStyle::Editorial => 0.94,
        _ => 1.0,
    };
    let mut line_height = script.line_height_factor();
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
    let text: SharedString = text.into();
    let after_flags: SharedString = match map_subdivision_flags_for_display(&text) {
        Cow::Borrowed(_) => text,
        Cow::Owned(mapped) => mapped.into(),
    };
    // Text stays in logical order: every platform text system reorders and shapes
    // right-to-left runs itself (see `bidi`). GPUI's own line wrapping assumes left-to-right
    // glyph order, so text with right-to-left letters goes through `BidiParagraph`.
    let display = after_flags;
    if bidi::contains_rtl(&display) {
        return paragraph::bidi_paragraph(
            display,
            fx_text::EmojiFonts {
                flag: flag_font_family(),
                color: color_emoji_font_family(),
            },
        )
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
