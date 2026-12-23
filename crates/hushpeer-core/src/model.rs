//! Compact 24-byte message model, Direct & Group conversations, and ChatStore.

use crate::arena::{TextArena, TextSpan};
use crate::bidi_labels::{embed_name, label};
use crate::virtual_index::{PrefixHeightIndex, date_day_bucket};
use std::collections::BTreeMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct UserId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct ConvId(pub u32);

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct MsgId(pub u32);

pub const REACTION_EMOJIS: [&str; 6] = ["👍", "❤️", "🔥", "😂", "🎉", "👀"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct User {
    pub id: UserId,
    pub name: String,
    pub handle: String,
    pub initials: String,
    /// M3 tonal bubble slot (0..=5) for distinct harmonious group member bubble colors.
    pub tone_slot: u8,
    pub online: bool,
    pub status_text: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GroupRole {
    Owner,
    Admin,
    Member,
}

impl GroupRole {
    pub const fn label(self) -> &'static str {
        match self {
            Self::Owner => "Owner",
            Self::Admin => "Admin",
            Self::Member => "Member",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ConvKind {
    Direct {
        peer: UserId,
        typing: bool,
    },
    Group {
        description: String,
        members: Vec<(UserId, GroupRole)>,
        typing_users: Vec<UserId>,
    },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum ChainPos {
    Single = 0,
    First = 1,
    Middle = 2,
    Last = 3,
}

impl ChainPos {
    #[inline]
    pub const fn from_bits(bits: u8) -> Self {
        match bits & 0b11 {
            1 => Self::First,
            2 => Self::Middle,
            3 => Self::Last,
            _ => Self::Single,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum DeliveryState {
    Sending = 0,
    Sent = 1,
    Delivered = 2,
    Read = 3,
}

impl DeliveryState {
    #[inline]
    pub const fn from_bits(bits: u8) -> Self {
        match bits & 0b11 {
            0 => Self::Sending,
            1 => Self::Sent,
            2 => Self::Delivered,
            _ => Self::Read,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum MsgKind {
    Regular = 0,
    SystemEvent = 1,
    /// M3 Expressive extended funky / stylized display message (`FX|<code>|<text>` payload).
    FunkyStyled = 2,
    /// M3 Expressive oversized slanted display shoutout (e.g. "NICE").
    FunkySlant = 3,
    /// M3 Expressive 3D extruded poster shoutout (e.g. "LET'S GO!").
    FunkyExtrude = 4,
    /// M3 Expressive playful wavy kinetic display text (e.g. "BOOM!").
    FunkyWave = 5,
    /// Photo or video attachment with optional caption.
    MediaAttachment = 6,
    /// Playable voice recording with duration & 16-bar waveform levels.
    VoiceNote = 7,
}

impl MsgKind {
    #[inline]
    pub const fn from_bits(bits: u8) -> Self {
        match bits & 0b111 {
            1 => Self::SystemEvent,
            2 => Self::FunkyStyled,
            3 => Self::FunkySlant,
            4 => Self::FunkyExtrude,
            5 => Self::FunkyWave,
            6 => Self::MediaAttachment,
            7 => Self::VoiceNote,
            _ => Self::Regular,
        }
    }

    #[inline]
    pub const fn is_funky(self) -> bool {
        matches!(
            self,
            Self::FunkyStyled | Self::FunkySlant | Self::FunkyExtrude | Self::FunkyWave
        )
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Regular => "Message",
            Self::SystemEvent => "Event",
            Self::FunkyStyled => "Styled FX",
            Self::FunkySlant => "Slant",
            Self::FunkyExtrude => "3D Pop",
            Self::FunkyWave => "Wave",
            Self::MediaAttachment => "Media",
            Self::VoiceNote => "Voice Note",
        }
    }
}

/// 12 expressive display typography styles. Every style renders with the same effects in all
/// supported scripts (see [`SUPPORTED_LANGUAGES`]); only the typeface is chosen per script.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum FunkyStyle {
    /// Kinetic forward-leaning bold poster callout.
    Slant,
    /// Multi-layered 3D extruded isometric poster shadow.
    Extrude,
    /// Playful bouncy kinetic wave (word-safe for cursive Arabic/Indic/niqqud scripts).
    Wave,
    /// Luminous multi-halo glowing neon sign typography.
    Neon,
    /// Die-cut vinyl sticker outline pop with chunky playful lettering.
    Sticker,
    /// Hand-lettered calligraphic brush script (Diwani for Arabic, Yad-Brush for Hebrew, Script for Latin).
    Brush,
    /// High-contrast magazine & ceremonial serif (Andalus for Arabic, Hadassah/Frank for Hebrew, Georgia for Latin).
    Editorial,
    /// Tri-chromatic Y2K / festival stacked offset poster.
    Retro,
    /// Brutalist monospace cyber stamp with luminous accent brackets.
    Mono,
    /// M3 Expressive gradient-filled pill banner with sparkle ornaments.
    Ribbon,
    /// Corrupted-signal RGB split: cyan and magenta ghosts with horizontally torn slices.
    Glitch,
    /// Glossy rainbow candy letters: a hue sweep across the line, white rim and soft drop.
    Rainbow,
}

impl FunkyStyle {
    pub const ALL: [Self; 12] = [
        Self::Slant,
        Self::Extrude,
        Self::Wave,
        Self::Neon,
        Self::Sticker,
        Self::Brush,
        Self::Editorial,
        Self::Retro,
        Self::Mono,
        Self::Ribbon,
        Self::Glitch,
        Self::Rainbow,
    ];

    pub const fn code(self) -> &'static str {
        match self {
            Self::Slant => "slant",
            Self::Extrude => "extrude",
            Self::Wave => "wave",
            Self::Neon => "neon",
            Self::Sticker => "sticker",
            Self::Brush => "brush",
            Self::Editorial => "editorial",
            Self::Retro => "retro",
            Self::Mono => "mono",
            Self::Ribbon => "ribbon",
            Self::Glitch => "glitch",
            Self::Rainbow => "rainbow",
        }
    }

    pub fn from_code(s: &str) -> Option<Self> {
        match s {
            "slant" => Some(Self::Slant),
            "extrude" => Some(Self::Extrude),
            "wave" => Some(Self::Wave),
            "neon" => Some(Self::Neon),
            "sticker" => Some(Self::Sticker),
            "brush" => Some(Self::Brush),
            "editorial" => Some(Self::Editorial),
            "retro" => Some(Self::Retro),
            "mono" => Some(Self::Mono),
            "ribbon" => Some(Self::Ribbon),
            "glitch" => Some(Self::Glitch),
            "rainbow" => Some(Self::Rainbow),
            _ => None,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Slant => "Slant",
            Self::Extrude => "3D Pop",
            Self::Wave => "Wave",
            Self::Neon => "Neon",
            Self::Sticker => "Sticker",
            Self::Brush => "Brush",
            Self::Editorial => "Editorial",
            Self::Retro => "Retro",
            Self::Mono => "Mono",
            Self::Ribbon => "Ribbon",
            Self::Glitch => "Glitch",
            Self::Rainbow => "Rainbow",
        }
    }

    /// Encodes a styled display message for storage inside `CompactMessage` + `TextArena`
    /// while preserving full backwards compatibility with legacy `FunkySlant/Extrude/Wave`.
    pub fn encode(self, text: &str) -> (MsgKind, String) {
        match self {
            Self::Slant => (MsgKind::FunkySlant, text.to_string()),
            Self::Extrude => (MsgKind::FunkyExtrude, text.to_string()),
            Self::Wave => (MsgKind::FunkyWave, text.to_string()),
            other => (MsgKind::FunkyStyled, format!("FX|{}|{text}", other.code())),
        }
    }

    /// Decodes `(FunkyStyle, visible_text)` for any funky `MsgKind`.
    pub fn decode(kind: MsgKind, raw: &str) -> Option<(Self, &str)> {
        match kind {
            MsgKind::FunkySlant => Some((Self::Slant, raw)),
            MsgKind::FunkyExtrude => Some((Self::Extrude, raw)),
            MsgKind::FunkyWave => Some((Self::Wave, raw)),
            MsgKind::FunkyStyled => {
                if let Some(rest) = raw.strip_prefix("FX|") {
                    if let Some((code, body)) = rest.split_once('|') {
                        if let Some(style) = Self::from_code(code) {
                            return Some((style, body));
                        }
                    }
                }
                Some((Self::Neon, raw))
            }
            _ => None,
        }
    }
}

/// Unicode writing script, detected per message so styled text picks a typeface, line height and
/// direction that suit it. Covers the 60+ languages of [`SUPPORTED_LANGUAGES`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ScriptKind {
    /// English, Spanish, French, German, Portuguese, Turkish, Vietnamese, Yoruba, Swahili, ...
    Latin,
    /// Russian, Ukrainian, Bulgarian, Serbian, Kazakh, Mongolian (Cyrillic), ...
    Cyrillic,
    Greek,
    Armenian,
    Georgian,
    /// Hebrew, Yiddish (right to left).
    Hebrew,
    /// Arabic, Persian, Urdu, Kurdish (Sorani), Pashto, Uyghur (right to left, joining).
    Arabic,
    /// Syriac (right to left, joining).
    Syriac,
    /// Dhivehi (right to left).
    Thaana,
    /// Manding languages (right to left, joining).
    Nko,
    /// Hindi, Marathi, Nepali, Sanskrit.
    Devanagari,
    /// Bengali, Assamese.
    Bengali,
    /// Punjabi.
    Gurmukhi,
    Gujarati,
    /// Odia.
    Oriya,
    Tamil,
    Telugu,
    Kannada,
    Malayalam,
    Sinhala,
    Thai,
    Lao,
    /// Khmer (Cambodian).
    Khmer,
    /// Burmese.
    Myanmar,
    /// Tibetan, Dzongkha.
    Tibetan,
    /// Amharic, Tigrinya.
    Ethiopic,
    /// Chinese (Simplified and Traditional), and Kanji when no kana is present.
    Han,
    /// Japanese (Hiragana and Katakana, mixed with Kanji).
    Kana,
    /// Korean.
    Hangul,
    /// Mongolian (traditional script).
    Mongolian,
    Cherokee,
    /// Inuktitut, Cree, Ojibwe.
    CanadianSyllabics,
    /// Tamazight (Berber).
    Tifinagh,
}

impl ScriptKind {
    pub const ALL: [Self; 33] = [
        Self::Latin,
        Self::Cyrillic,
        Self::Greek,
        Self::Armenian,
        Self::Georgian,
        Self::Hebrew,
        Self::Arabic,
        Self::Syriac,
        Self::Thaana,
        Self::Nko,
        Self::Devanagari,
        Self::Bengali,
        Self::Gurmukhi,
        Self::Gujarati,
        Self::Oriya,
        Self::Tamil,
        Self::Telugu,
        Self::Kannada,
        Self::Malayalam,
        Self::Sinhala,
        Self::Thai,
        Self::Lao,
        Self::Khmer,
        Self::Myanmar,
        Self::Tibetan,
        Self::Ethiopic,
        Self::Han,
        Self::Kana,
        Self::Hangul,
        Self::Mongolian,
        Self::Cherokee,
        Self::CanadianSyllabics,
        Self::Tifinagh,
    ];

    /// Right-to-left scripts.
    #[inline]
    pub const fn is_rtl(self) -> bool {
        matches!(self, Self::Hebrew | Self::Arabic | Self::Syriac | Self::Thaana | Self::Nko)
    }

    /// Scripts whose letters join, or whose syllables are built from several glyphs (vowel signs,
    /// conjuncts, stacked marks). Effects that move or recolour glyphs one by one must treat a
    /// whole word as one unit in these scripts, or the joins and clusters break.
    #[inline]
    pub const fn is_cursive_or_complex(self) -> bool {
        matches!(
            self,
            Self::Arabic
                | Self::Syriac
                | Self::Nko
                | Self::Mongolian
                | Self::Devanagari
                | Self::Bengali
                | Self::Gurmukhi
                | Self::Gujarati
                | Self::Oriya
                | Self::Tamil
                | Self::Telugu
                | Self::Kannada
                | Self::Malayalam
                | Self::Sinhala
                | Self::Thai
                | Self::Lao
                | Self::Khmer
                | Self::Myanmar
                | Self::Tibetan
        )
    }

    /// Scripts whose uppercase forms are present in common fonts (poster styles shout in caps).
    #[inline]
    pub const fn supports_uppercase(self) -> bool {
        matches!(self, Self::Latin | Self::Cyrillic | Self::Greek | Self::Armenian)
    }

    /// Scripts written without spaces between words, where a line may break between characters.
    #[inline]
    pub const fn breaks_between_characters(self) -> bool {
        matches!(self, Self::Han | Self::Kana)
    }

    /// Line height for display text, as a multiple of the font size. Scripts with tall stacks of
    /// vowel signs or deep descenders need more room than Latin.
    pub const fn line_height_factor(self) -> f32 {
        match self {
            Self::Latin | Self::Cyrillic | Self::Greek | Self::Armenian | Self::Georgian => 1.18,
            Self::Cherokee | Self::CanadianSyllabics | Self::Tifinagh | Self::Ethiopic => 1.22,
            Self::Hebrew | Self::Han | Self::Kana | Self::Hangul => 1.24,
            Self::Mongolian => 1.3,
            Self::Arabic | Self::Syriac | Self::Thaana | Self::Nko => 1.42,
            Self::Devanagari
            | Self::Bengali
            | Self::Gurmukhi
            | Self::Gujarati
            | Self::Oriya
            | Self::Tamil
            | Self::Telugu
            | Self::Kannada
            | Self::Malayalam
            | Self::Sinhala => 1.48,
            Self::Thai | Self::Lao | Self::Khmer => 1.52,
            Self::Tibetan => 1.62,
            Self::Myanmar => 1.7,
        }
    }

    /// Size multiplier that makes display text look the same size in every script, for device
    /// fonts (the bundled Latin, Cyrillic, Hebrew and Arabic fonts are measured instead, see
    /// `hushpeer-ui`'s `fx_font`). Ideographs fill the whole em and look larger than Latin
    /// capitals; Indic, Thai and Arabic letters stand lower on the em and look smaller.
    pub const fn optical_size_scale(self) -> f32 {
        match self {
            Self::Han | Self::Kana | Self::Hangul => 0.86,
            Self::Myanmar | Self::Tibetan => 0.96,
            Self::Devanagari
            | Self::Bengali
            | Self::Gurmukhi
            | Self::Gujarati
            | Self::Oriya
            | Self::Tamil
            | Self::Telugu
            | Self::Kannada
            | Self::Malayalam => 1.04,
            Self::Sinhala | Self::Thai | Self::Lao | Self::Khmer => 1.0,
            Self::Ethiopic | Self::Cherokee | Self::CanadianSyllabics | Self::Tifinagh => 0.98,
            Self::Latin | Self::Cyrillic | Self::Greek | Self::Armenian | Self::Georgian => 1.0,
            Self::Hebrew | Self::Mongolian => 1.0,
            Self::Arabic | Self::Syriac | Self::Thaana | Self::Nko => 1.06,
        }
    }

    pub const fn name(self) -> &'static str {
        match self {
            Self::Latin => "Latin",
            Self::Cyrillic => "Cyrillic",
            Self::Greek => "Greek",
            Self::Armenian => "Armenian",
            Self::Georgian => "Georgian",
            Self::Hebrew => "Hebrew",
            Self::Arabic => "Arabic",
            Self::Syriac => "Syriac",
            Self::Thaana => "Thaana",
            Self::Nko => "N'Ko",
            Self::Devanagari => "Devanagari",
            Self::Bengali => "Bengali",
            Self::Gurmukhi => "Gurmukhi",
            Self::Gujarati => "Gujarati",
            Self::Oriya => "Odia",
            Self::Tamil => "Tamil",
            Self::Telugu => "Telugu",
            Self::Kannada => "Kannada",
            Self::Malayalam => "Malayalam",
            Self::Sinhala => "Sinhala",
            Self::Thai => "Thai",
            Self::Lao => "Lao",
            Self::Khmer => "Khmer",
            Self::Myanmar => "Myanmar",
            Self::Tibetan => "Tibetan",
            Self::Ethiopic => "Ethiopic",
            Self::Han => "Han",
            Self::Kana => "Japanese kana",
            Self::Hangul => "Hangul",
            Self::Mongolian => "Mongolian",
            Self::Cherokee => "Cherokee",
            Self::CanadianSyllabics => "Canadian syllabics",
            Self::Tifinagh => "Tifinagh",
        }
    }
}

/// The script a character belongs to, or `None` for characters shared by all scripts (digits,
/// punctuation, spaces, emoji) and for combining marks outside the script blocks.
pub fn script_of(ch: char) -> Option<ScriptKind> {
    use ScriptKind as S;
    let u = ch as u32;
    Some(match u {
        0x0041..=0x005A | 0x0061..=0x007A => S::Latin,
        0x00C0..=0x024F | 0x1E00..=0x1EFF | 0x2C60..=0x2C7F | 0xA720..=0xA7FF | 0xAB30..=0xAB6F => {
            if ch.is_alphabetic() { S::Latin } else { return None }
        }
        0x0250..=0x02AF => S::Latin,
        0x0370..=0x03FF | 0x1F00..=0x1FFF => {
            if ch.is_alphabetic() { S::Greek } else { return None }
        }
        0x0400..=0x052F | 0x1C80..=0x1C8F | 0x2DE0..=0x2DFF | 0xA640..=0xA69F => S::Cyrillic,
        0x0530..=0x058F | 0xFB13..=0xFB17 => S::Armenian,
        0x0590..=0x05FF | 0xFB1D..=0xFB4F => S::Hebrew,
        0x0600..=0x06FF | 0x0750..=0x077F | 0x0870..=0x08FF | 0xFB50..=0xFDFF | 0xFE70..=0xFEFF => {
            // Arabic-Indic digits and the Arabic comma are shared by all Arabic-script languages
            // but are not letters; they still mark the text as Arabic.
            S::Arabic
        }
        0x0700..=0x074F | 0x0860..=0x086F => S::Syriac,
        0x0780..=0x07BF => S::Thaana,
        0x07C0..=0x07FF => S::Nko,
        0x0900..=0x097F | 0xA8E0..=0xA8FF => S::Devanagari,
        0x0980..=0x09FF => S::Bengali,
        0x0A00..=0x0A7F => S::Gurmukhi,
        0x0A80..=0x0AFF => S::Gujarati,
        0x0B00..=0x0B7F => S::Oriya,
        0x0B80..=0x0BFF => S::Tamil,
        0x0C00..=0x0C7F => S::Telugu,
        0x0C80..=0x0CFF => S::Kannada,
        0x0D00..=0x0D7F => S::Malayalam,
        0x0D80..=0x0DFF => S::Sinhala,
        0x0E00..=0x0E7F => S::Thai,
        0x0E80..=0x0EFF => S::Lao,
        0x0F00..=0x0FFF => S::Tibetan,
        0x1000..=0x109F | 0xA9E0..=0xA9FF | 0xAA60..=0xAA7F => S::Myanmar,
        0x10A0..=0x10FF | 0x1C90..=0x1CBF | 0x2D00..=0x2D2F => S::Georgian,
        0x1100..=0x11FF | 0x3130..=0x318F | 0xA960..=0xA97F | 0xAC00..=0xD7FF => S::Hangul,
        0x1200..=0x139F | 0x2D80..=0x2DDF | 0xAB00..=0xAB2F => S::Ethiopic,
        0x13A0..=0x13FF | 0xAB70..=0xABBF => S::Cherokee,
        0x1400..=0x167F | 0x18B0..=0x18FF => S::CanadianSyllabics,
        0x1780..=0x17FF | 0x19E0..=0x19FF => S::Khmer,
        0x1800..=0x18AF => S::Mongolian,
        0x2D30..=0x2D7F => S::Tifinagh,
        0x3040..=0x30FF | 0x31F0..=0x31FF | 0xFF66..=0xFF9F => S::Kana,
        0x2E80..=0x2FDF | 0x3005..=0x3007 | 0x3400..=0x4DBF | 0x4E00..=0x9FFF | 0xF900..=0xFAFF
        | 0x20000..=0x3134F => S::Han,
        _ if ch.is_alphabetic() && u < 0x0250 => S::Latin,
        _ => return None,
    })
}

/// Every script that has at least one character in `text`, in order of first appearance.
pub fn scripts_in(text: &str) -> Vec<ScriptKind> {
    let mut out: Vec<ScriptKind> = Vec::new();
    for script in text.chars().filter_map(script_of) {
        if !out.contains(&script) {
            out.push(script);
        }
    }
    out
}

/// Detects the dominant script of `text`, so styled text picks a typeface, line height and
/// direction that suit it. A non-Latin script wins over Latin when it has at least half as many
/// letters (e.g. "يلا GO!" is Arabic); Kanji with any kana is Japanese.
pub fn detect_dominant_script(text: &str) -> ScriptKind {
    let mut counts = [0u32; ScriptKind::ALL.len()];
    for script in text.chars().filter_map(script_of) {
        counts[script as usize] += 1;
    }
    // Japanese mixes kana and Kanji: the Kanji count towards Japanese when kana is present.
    if counts[ScriptKind::Kana as usize] > 0 {
        counts[ScriptKind::Kana as usize] += std::mem::take(&mut counts[ScriptKind::Han as usize]);
    }

    let mut best = ScriptKind::Latin;
    let mut best_count = counts[ScriptKind::Latin as usize];
    for script in ScriptKind::ALL.into_iter().skip(1) {
        let cnt = counts[script as usize];
        if cnt > best_count || (cnt > 0 && best == ScriptKind::Latin && cnt * 2 >= best_count) {
            best = script;
            best_count = cnt;
        }
    }
    best
}

/// A language Hushpeer renders correctly in plain and styled messages, with a short shoutout used
/// in the composer's quick picks and in the rendering tests.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Language {
    /// BCP 47 language tag.
    pub code: &'static str,
    /// English name.
    pub name: &'static str,
    /// Name in the language itself.
    pub native: &'static str,
    pub script: ScriptKind,
    /// A short shoutout ("great!", "congratulations", "hello") in the language.
    pub sample: &'static str,
}

const fn lang(
    code: &'static str,
    name: &'static str,
    native: &'static str,
    script: ScriptKind,
    sample: &'static str,
) -> Language {
    Language { code, name, native, script, sample }
}

/// Languages whose plain and styled messages are rendered and tested (73 languages, 33 scripts).
pub const SUPPORTED_LANGUAGES: [Language; 73] = {
    use ScriptKind as S;
    [
        lang("en", "English", "English", S::Latin, "Let's go!"),
        lang("es", "Spanish", "Español", S::Latin, "¡Vamos!"),
        lang("fr", "French", "Français", S::Latin, "Génial !"),
        lang("de", "German", "Deutsch", S::Latin, "Wahnsinn!"),
        lang("it", "Italian", "Italiano", S::Latin, "Fantastico!"),
        lang("pt", "Portuguese", "Português", S::Latin, "Incrível!"),
        lang("nl", "Dutch", "Nederlands", S::Latin, "Geweldig!"),
        lang("pl", "Polish", "Polski", S::Latin, "Świetnie!"),
        lang("tr", "Turkish", "Türkçe", S::Latin, "Harika!"),
        lang("vi", "Vietnamese", "Tiếng Việt", S::Latin, "Tuyệt vời!"),
        lang("id", "Indonesian", "Bahasa Indonesia", S::Latin, "Mantap!"),
        lang("ms", "Malay", "Bahasa Melayu", S::Latin, "Hebat!"),
        lang("fil", "Filipino", "Filipino", S::Latin, "Galing!"),
        lang("sw", "Swahili", "Kiswahili", S::Latin, "Hongera!"),
        lang("yo", "Yoruba", "Yorùbá", S::Latin, "Ẹ kú iṣẹ́!"),
        lang("zu", "Zulu", "isiZulu", S::Latin, "Halala!"),
        lang("sv", "Swedish", "Svenska", S::Latin, "Grattis!"),
        lang("no", "Norwegian", "Norsk", S::Latin, "Fantastisk!"),
        lang("da", "Danish", "Dansk", S::Latin, "Fedt!"),
        lang("fi", "Finnish", "Suomi", S::Latin, "Mahtavaa!"),
        lang("is", "Icelandic", "Íslenska", S::Latin, "Frábært!"),
        lang("cs", "Czech", "Čeština", S::Latin, "Paráda!"),
        lang("hu", "Hungarian", "Magyar", S::Latin, "Szuper!"),
        lang("ro", "Romanian", "Română", S::Latin, "Felicitări!"),
        lang("hr", "Croatian", "Hrvatski", S::Latin, "Odlično!"),
        lang("lt", "Lithuanian", "Lietuvių", S::Latin, "Puiku!"),
        lang("az", "Azerbaijani", "Azərbaycanca", S::Latin, "Əla!"),
        lang("cy", "Welsh", "Cymraeg", S::Latin, "Gwych!"),
        lang("ru", "Russian", "Русский", S::Cyrillic, "Ура!"),
        lang("uk", "Ukrainian", "Українська", S::Cyrillic, "Чудово!"),
        lang("bg", "Bulgarian", "Български", S::Cyrillic, "Браво!"),
        lang("sr", "Serbian", "Српски", S::Cyrillic, "Супер!"),
        lang("kk", "Kazakh", "Қазақша", S::Cyrillic, "Керемет!"),
        lang("mn", "Mongolian", "Монгол", S::Cyrillic, "Гайхалтай!"),
        lang("mn-Mong", "Mongolian (traditional)", "ᠮᠣᠩᠭᠣᠯ", S::Mongolian, "ᠰᠠᠶᠢᠨ"),
        lang("el", "Greek", "Ελληνικά", S::Greek, "Μπράβο!"),
        lang("hy", "Armenian", "Հայերեն", S::Armenian, "Բրավո!"),
        lang("ka", "Georgian", "ქართული", S::Georgian, "მაგარია!"),
        lang("he", "Hebrew", "עברית", S::Hebrew, "יאללה!"),
        lang("yi", "Yiddish", "ייִדיש", S::Hebrew, "מזל טוב!"),
        lang("ar", "Arabic", "العربية", S::Arabic, "يا سلام!"),
        lang("fa", "Persian", "فارسی", S::Arabic, "عالی!"),
        lang("ur", "Urdu", "اردو", S::Arabic, "زبردست!"),
        lang("ckb", "Kurdish (Sorani)", "کوردی", S::Arabic, "زۆر باشە!"),
        lang("syr", "Syriac", "ܣܘܪܝܝܐ", S::Syriac, "ܫܠܡܐ"),
        lang("dv", "Dhivehi", "ދިވެހި", S::Thaana, "ޝުކުރިއްޔާ"),
        lang("nqo", "N'Ko", "ߒߞߏ", S::Nko, "ߒߞߏ"),
        lang("hi", "Hindi", "हिन्दी", S::Devanagari, "वाह!"),
        lang("mr", "Marathi", "मराठी", S::Devanagari, "छान!"),
        lang("ne", "Nepali", "नेपाली", S::Devanagari, "राम्रो!"),
        lang("bn", "Bengali", "বাংলা", S::Bengali, "দারুণ!"),
        lang("pa", "Punjabi", "ਪੰਜਾਬੀ", S::Gurmukhi, "ਵਧਾਈਆਂ!"),
        lang("gu", "Gujarati", "ગુજરાતી", S::Gujarati, "સરસ!"),
        lang("or", "Odia", "ଓଡ଼ିଆ", S::Oriya, "ବହୁତ ଭଲ!"),
        lang("ta", "Tamil", "தமிழ்", S::Tamil, "அருமை!"),
        lang("te", "Telugu", "తెలుగు", S::Telugu, "అద్భుతం!"),
        lang("kn", "Kannada", "ಕನ್ನಡ", S::Kannada, "ಅದ್ಭುತ!"),
        lang("ml", "Malayalam", "മലയാളം", S::Malayalam, "അടിപൊളി!"),
        lang("si", "Sinhala", "සිංහල", S::Sinhala, "නියමයි!"),
        lang("th", "Thai", "ไทย", S::Thai, "สุดยอด!"),
        lang("lo", "Lao", "ລາວ", S::Lao, "ດີຫຼາຍ!"),
        lang("km", "Khmer", "ខ្មែរ", S::Khmer, "ល្អណាស់!"),
        lang("my", "Burmese", "မြန်မာ", S::Myanmar, "အရမ်းကောင်း!"),
        lang("bo", "Tibetan", "བོད་ཡིག", S::Tibetan, "བཀྲ་ཤིས་བདེ་ལེགས།"),
        lang("am", "Amharic", "አማርኛ", S::Ethiopic, "ጎበዝ!"),
        lang("zh-Hans", "Chinese (Simplified)", "简体中文", S::Han, "太棒了!"),
        lang("ja", "Japanese", "日本語", S::Kana, "すごい!"),
        lang("zh-Hant", "Chinese (Traditional)", "繁體中文", S::Han, "太讚了!"),
        lang("ko", "Korean", "한국어", S::Hangul, "대박!"),
        lang("ti", "Tigrinya", "ትግርኛ", S::Ethiopic, "ጽቡቕ!"),
        lang("chr", "Cherokee", "ᏣᎳᎩ", S::Cherokee, "ᎣᏏᏲ"),
        lang("iu", "Inuktitut", "ᐃᓄᒃᑎᑐᑦ", S::CanadianSyllabics, "ᖁᔭᓐᓇᒦᒃ"),
        lang("zgh", "Tamazight", "ⵜⴰⵎⴰⵣⵉⵖⵜ", S::Tifinagh, "ⴰⵣⵓⵍ"),
    ]
};

/// Composer text effect mode (expressive display text styles for text messages).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ComposerFxMode {
    #[default]
    Auto,
    FunkySlant,
    FunkyExtrude,
    FunkyWave,
    FunkyNeon,
    FunkySticker,
    FunkyBrush,
    FunkyEditorial,
    FunkyRetro,
    FunkyMono,
    FunkyRibbon,
    FunkyGlitch,
    FunkyRainbow,
}

impl ComposerFxMode {
    pub const ALL: [Self; 13] = [
        Self::Auto,
        Self::FunkySlant,
        Self::FunkyExtrude,
        Self::FunkyWave,
        Self::FunkyNeon,
        Self::FunkySticker,
        Self::FunkyBrush,
        Self::FunkyEditorial,
        Self::FunkyRetro,
        Self::FunkyMono,
        Self::FunkyRibbon,
        Self::FunkyGlitch,
        Self::FunkyRainbow,
    ];

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Auto => "Auto FX",
            Self::FunkySlant => "Slant",
            Self::FunkyExtrude => "3D Pop",
            Self::FunkyWave => "Wave",
            Self::FunkyNeon => "Neon",
            Self::FunkySticker => "Sticker",
            Self::FunkyBrush => "Brush",
            Self::FunkyEditorial => "Editorial",
            Self::FunkyRetro => "Retro",
            Self::FunkyMono => "Mono",
            Self::FunkyRibbon => "Ribbon",
            Self::FunkyGlitch => "Glitch",
            Self::FunkyRainbow => "Rainbow",
        }
    }

    pub const fn funky_style(self) -> Option<FunkyStyle> {
        match self {
            Self::Auto => None,
            Self::FunkySlant => Some(FunkyStyle::Slant),
            Self::FunkyExtrude => Some(FunkyStyle::Extrude),
            Self::FunkyWave => Some(FunkyStyle::Wave),
            Self::FunkyNeon => Some(FunkyStyle::Neon),
            Self::FunkySticker => Some(FunkyStyle::Sticker),
            Self::FunkyBrush => Some(FunkyStyle::Brush),
            Self::FunkyEditorial => Some(FunkyStyle::Editorial),
            Self::FunkyRetro => Some(FunkyStyle::Retro),
            Self::FunkyMono => Some(FunkyStyle::Mono),
            Self::FunkyRibbon => Some(FunkyStyle::Ribbon),
            Self::FunkyGlitch => Some(FunkyStyle::Glitch),
            Self::FunkyRainbow => Some(FunkyStyle::Rainbow),
        }
    }

    pub fn encode_outgoing(self, text: &str) -> (MsgKind, String) {
        match self {
            Self::Auto => {
                if let Some(style) = should_auto_funky(text) {
                    style.encode(text)
                } else {
                    (MsgKind::Regular, text.to_string())
                }
            }
            explicit => explicit
                .funky_style()
                .map_or((MsgKind::Regular, text.to_string()), |st| st.encode(text)),
        }
    }

    pub const fn cycle(self) -> Self {
        match self {
            Self::Auto => Self::FunkySlant,
            Self::FunkySlant => Self::FunkyExtrude,
            Self::FunkyExtrude => Self::FunkyWave,
            Self::FunkyWave => Self::FunkyNeon,
            Self::FunkyNeon => Self::FunkySticker,
            Self::FunkySticker => Self::FunkyBrush,
            Self::FunkyBrush => Self::FunkyEditorial,
            Self::FunkyEditorial => Self::FunkyRetro,
            Self::FunkyRetro => Self::FunkyMono,
            Self::FunkyMono => Self::FunkyRibbon,
            Self::FunkyRibbon => Self::FunkyGlitch,
            Self::FunkyGlitch => Self::FunkyRainbow,
            Self::FunkyRainbow => Self::Auto,
        }
    }
}

/// Detects short punchy shoutouts across 40+ languages (with dedicated English, Hebrew & Arabic
/// libraries) when the composer is in `Auto FX` mode.
pub fn should_auto_funky(text: &str) -> Option<FunkyStyle> {
    let t = text.trim();
    let char_count = t.chars().count();
    if t.is_empty() || char_count > 18 || t.contains('\n') {
        return None;
    }
    let letters: usize = t.chars().filter(|c| c.is_alphabetic()).count();
    if letters < 2 {
        return None;
    }
    let norm = t
        .trim_matches(|c: char| matches!(c, '!' | '！' | '¡' | '?' | '؟' | '.' | '،' | ' '))
        .to_uppercase();

    // --- English & International Latin Shoutouts ---
    if matches!(
        norm.as_str(),
        "NICE" | "WHOA" | "YES" | "YAY" | "SICK" | "COOL" | "SLAY" | "DOPE" | "AWESOME"
        // Spanish / French / German / Italian / Portuguese / Polish / Turkish / Dutch / Nordic / SE Asian
        | "GENIAL" | "GÉNIAL" | "SUPER" | "SÜPER" | "GEIL" | "KRASS" | "LEKKER" | "GAAF"
        | "GRYMT" | "FETT" | "FEDT" | "PARÁDA" | "PECKA" | "SZTOS" | "KIRÁLY" | "SZUPER"
        | "MANTAP" | "KEREN" | "GOKIL" | "ASTIG" | "GALING" | "SAFI" | "POA" | "TOP"
    ) {
        return Some(FunkyStyle::Slant);
    }
    if matches!(
        norm.as_str(),
        "LET'S GO" | "LETS GO" | "EPIC" | "FIRE" | "HYPE" | "LEGEND" | "NO WAY" | "GOAT"
        | "VAMOS" | "BRUTAL" | "FORZA" | "BORA" | "HAMMER" | "EFSANE" | "HARİKA" | "HARIKA"
        | "MAHTAVAA" | "INCRÍVEL" | "INCROYABLE" | "TUYỆT VỜI" | "ĐỈNH" | "SUPERB" | "TARE"
    ) {
        return Some(FunkyStyle::Extrude);
    }
    if matches!(
        norm.as_str(),
        "BOOM" | "WOOT" | "VIBE" | "VIBES" | "GG" | "WOO" | "OMG" | "OLE" | "OLÉ" | "SHOW"
        | "BRAVO" | "BRAWO" | "GRANDE" | "MITICO" | "MAGNIFIQUE" | "BELLISSIMO" | "HELAL"
    ) {
        return Some(FunkyStyle::Wave);
    }
    if matches!(norm.as_str(), "LOVE" | "LOVE IT" | "MAGIC" | "DREAM" | "GLOW" | "STAR") {
        return Some(FunkyStyle::Neon);
    }

    // --- Hebrew (עברית) Expressive Shoutouts ---
    if matches!(
        norm.as_str(),
        "יואו" | "וואו" | "מדהים" | "אש" | "מטורף" | "סבבה" | "אחלה" | "קול" | "מושלם" | "פצצה"
    ) {
        return Some(FunkyStyle::Extrude);
    }
    if matches!(
        norm.as_str(),
        "יאללה" | "אלוף" | "אלופה" | "מלך" | "מלכה" | "תותח" | "בום" | "בראבו" | "יש"
    ) {
        return Some(FunkyStyle::Sticker);
    }
    if matches!(
        norm.as_str(),
        "שלום" | "אהבה" | "מזל טוב" | "איזה כיף" | "תודה" | "חבל על הזמן" | "לחיים" | "בוקר טוב"
    ) {
        return Some(FunkyStyle::Brush);
    }

    // --- Arabic / Persian / Urdu (العربية / فارسی / اردو) Expressive Shoutouts ---
    if matches!(
        norm.as_str(),
        "واو" | "رهيب" | "خرافي" | "أسطورة" | "اسطورة" | "نار" | "ولعت" | "جامد" | "ممتاز"
        | "عالی" | "دمت گرم" | "زبردست" | "کمال"
    ) {
        return Some(FunkyStyle::Extrude);
    }
    if matches!(
        norm.as_str(),
        "يلا" | "يالله" | "كفو" | "عاش" | "برافو" | "تمام" | "ایول" | "شاباش" | "آفرین"
    ) {
        return Some(FunkyStyle::Sticker);
    }
    if matches!(
        norm.as_str(),
        "يا سلام" | "سلام" | "مرحبا" | "أهلا" | "أهلاً" | "مبروك" | "روعة" | "تحفة"
        | "فنان" | "حلو" | "حبيبي" | "ماشاءالله" | "شكرا" | "شكراً" | "ما شاء الله"
    ) {
        return Some(FunkyStyle::Brush);
    }

    // --- Cyrillic, Greek, CJK, Hangul, Indic, Thai, Georgian, Armenian, Amharic, Burmese ---
    if matches!(
        norm.as_str(),
        // Cyrillic (Russian, Ukrainian, Bulgarian, Serbian, Kazakh)
        "УРА" | "СУПЕР" | "ОГОНЬ" | "КРУТО" | "ВАУ" | "КЛАСС" | "БРАВО" | "ВПЕРЁД" | "ВПЕРЕД"
        | "ТОП" | "МОЩЬ" | "ЖАРАЙСЫҢ" | "ЧУДОВО"
        // Greek
        | "ΜΠΡΑΒΟ" | "ΤΕΛΕΙΟ" | "ΟΥΑΟΥ" | "ΦΟΒΕΡΟ"
        // Japanese / Chinese / Korean
        | "すごい" | "やった" | "最高" | "やばい" | "おお" | "太棒了" | "厉害" | "加油"
        | "대박" | "최고" | "가자" | "와우" | "멋져"
        // Hindi / Bengali / Tamil / Telugu / Punjabi
        | "वाह" | "शानदार" | "ज़बरदस्त" | "बढ़िया" | "দারুণ" | "অসাধারণ"
        | "சூப்பர்" | "அருமை" | "సూపర్" | "ਸ਼ਾਬਾਸ਼" | "ਬੱਲੇ"
        // Thai / Georgian / Armenian / Amharic / Burmese
        | "สุดยอด" | "เจ๋ง" | "ว้าว" | "ბრავო" | "მაგარია"
        | "ԲՐԱՎՈ" | "ՀՐԱՇԱԼԻ" | "ጎበዝ" | "በጣም አሪፍ" | "အရမ်းကောင်း"
    ) {
        return Some(FunkyStyle::Ribbon);
    }

    // Generic fallback: short ALL-CAPS cased shoutout or short exclamation in any script
    let script = detect_dominant_script(t);
    let has_exclaim = t.ends_with('!') || t.ends_with('！');
    if script.supports_uppercase() {
        let all_caps = t
            .chars()
            .filter(|c| c.is_alphabetic())
            .all(|c| !c.is_lowercase());
        if all_caps && letters >= 3 && char_count <= 11 {
            return Some(if has_exclaim {
                FunkyStyle::Extrude
            } else {
                FunkyStyle::Slant
            });
        }
    } else if has_exclaim && letters >= 2 && char_count <= 9 {
        return Some(match script {
            ScriptKind::Arabic => FunkyStyle::Brush,
            ScriptKind::Hebrew => FunkyStyle::Slant,
            _ => FunkyStyle::Ribbon,
        });
    }
    None
}

/// Zero-bloat structured attachment payload packed cleanly inside `TextArena`.
/// Strictly scoped to supported media types: Photos, Videos, and Audio Recordings.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AttachmentData {
    Photo {
        path: String,
        name: String,
        size_label: String,
    },
    Video {
        path: String,
        name: String,
        size_label: String,
        duration_sec: u16,
    },
    Voice {
        duration_sec: u16,
        bars: [u8; 16],
    },
}

fn clean_field(s: &str) -> String {
    crate::bidi_islands::without_overrides(s).replace(['|', '\n', '\r'], " ")
}

impl AttachmentData {
    pub fn short_label(&self) -> String {
        self.short_label_with(str::to_string)
    }

    /// [`Self::short_label`] with the file's name written by `name`.
    pub fn short_label_with(&self, write_name: impl Fn(&str) -> String) -> String {
        match self {
            Self::Photo { name, .. } => format!("📷 {}", write_name(name)),
            Self::Video {
                name, duration_sec, ..
            } => format!(
                "🎬 {} ({:01}:{:02})",
                write_name(name),
                duration_sec / 60,
                duration_sec % 60
            ),
            Self::Voice { duration_sec, .. } => {
                format!("🎤 {:01}:{:02}", duration_sec / 60, duration_sec % 60)
            }
        }
    }

    pub fn encode(&self, caption: &str) -> (MsgKind, String) {
        let cap = caption.trim();
        let (kind, header) = match self {
            Self::Photo {
                path,
                name,
                size_label,
            } => (
                MsgKind::MediaAttachment,
                format!(
                    "IMG|{}|{}|{}",
                    clean_field(path),
                    clean_field(name),
                    clean_field(size_label)
                ),
            ),
            Self::Video {
                path,
                name,
                size_label,
                duration_sec,
            } => (
                MsgKind::MediaAttachment,
                format!(
                    "VID|{}|{}|{}|{duration_sec}",
                    clean_field(path),
                    clean_field(name),
                    clean_field(size_label)
                ),
            ),
            Self::Voice { duration_sec, bars } => {
                let bars_str: String = bars
                    .iter()
                    .map(|b| b.to_string())
                    .collect::<Vec<_>>()
                    .join(",");
                (MsgKind::VoiceNote, format!("VOICE|{duration_sec}|{bars_str}"))
            }
        };
        if cap.is_empty() {
            (kind, header)
        } else {
            (kind, format!("{header}\n{cap}"))
        }
    }

    pub fn decode(kind: MsgKind, raw: &str) -> Option<(Self, &str)> {
        if !matches!(kind, MsgKind::MediaAttachment | MsgKind::VoiceNote) {
            return None;
        }
        let (header, caption) = match raw.split_once('\n') {
            Some((h, c)) => (h, c.trim()),
            None => (raw, ""),
        };
        let mut parts = header.split('|');
        match parts.next()? {
            "IMG" => {
                let path = parts.next()?.to_string();
                let name = crate::bidi_islands::without_overrides(parts.next()?);
                let size_label = parts.next().unwrap_or("Photo").to_string();
                Some((
                    Self::Photo {
                        path,
                        name,
                        size_label,
                    },
                    caption,
                ))
            }
            "VID" => {
                let path = parts.next()?.to_string();
                let name = crate::bidi_islands::without_overrides(parts.next()?);
                let size_label = parts.next().unwrap_or("Video").to_string();
                let duration_sec = parts.next().and_then(|s| s.parse::<u16>().ok()).unwrap_or(18);
                Some((
                    Self::Video {
                        path,
                        name,
                        size_label,
                        duration_sec,
                    },
                    caption,
                ))
            }
            "VOICE" => {
                let duration_sec = parts.next()?.parse::<u16>().unwrap_or(14);
                let bars_csv = parts.next().unwrap_or("");
                let mut bars = [8u8; 16];
                for (i, val) in bars_csv.split(',').take(16).enumerate() {
                    if let Ok(v) = val.parse::<u8>() {
                        bars[i] = v.clamp(2, 15);
                    }
                }
                Some((Self::Voice { duration_sec, bars }, caption))
            }
            _ => None,
        }
    }
}

/// Clean single-line preview for sidebar items, reply quotes, and pinned banners.
pub fn summarize_message_preview(kind: MsgKind, raw: &str) -> String {
    if let Some((att, caption)) = AttachmentData::decode(kind, raw) {
        let base = att.short_label();
        if caption.is_empty() {
            return base;
        }
        return format!("{base} — {caption}");
    }
    if let Some((_, body)) = FunkyStyle::decode(kind, raw) {
        return format!("✦ {body}");
    }
    raw.to_string()
}

pub fn format_bytes(bytes: u64) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    }
}

/// Bit layout in `CompactMessage::flags` (`u16`):
/// - bit 0: `is_outgoing`
/// - bits 1..=2: `DeliveryState`
/// - bits 3..=5: `MsgKind`
/// - bits 6..=7: `ChainPos`
/// - bit 8: `is_pinned`
/// - bit 9: `is_edited`
/// - bit 10: `has_reactions`
/// - bit 11: `has_expressive_badge` (e.g. highlighted sticker/keeper badge)
/// - bit 12: `is_user_created` (persisted across launches in compact binary store)
/// - bit 13: `is_forwarded` (message forwarded from another chat)
#[derive(Clone, Copy, Debug)]
#[repr(C)]
pub struct CompactMessage {
    pub id: u32,
    pub sender: u32,
    pub timestamp_sec: u32,
    pub reply_to: u32,
    pub text_offset: u32,
    pub text_len: u16,
    pub flags: u16,
}

const FLAG_OUTGOING: u16 = 1 << 0;
const SHIFT_DELIVERY: u16 = 1;
const MASK_DELIVERY: u16 = 0b11 << SHIFT_DELIVERY;
const SHIFT_KIND: u16 = 3;
const MASK_KIND: u16 = 0b111 << SHIFT_KIND;
const SHIFT_CHAIN: u16 = 6;
const MASK_CHAIN: u16 = 0b11 << SHIFT_CHAIN;
const FLAG_PINNED: u16 = 1 << 8;
const FLAG_EDITED: u16 = 1 << 9;
const FLAG_HAS_REACTIONS: u16 = 1 << 10;
const FLAG_BADGE_HIGHLIGHT: u16 = 1 << 11;
const FLAG_USER_CREATED: u16 = 1 << 12;
const FLAG_FORWARDED: u16 = 1 << 13;

impl CompactMessage {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        id: MsgId,
        sender: UserId,
        timestamp_sec: u32,
        reply_to: Option<MsgId>,
        text: TextSpan,
        is_outgoing: bool,
        delivery: DeliveryState,
        kind: MsgKind,
        chain: ChainPos,
        user_created: bool,
    ) -> Self {
        let mut flags = 0u16;
        if is_outgoing {
            flags |= FLAG_OUTGOING;
        }
        flags |= ((delivery as u16) << SHIFT_DELIVERY) & MASK_DELIVERY;
        flags |= ((kind as u16) << SHIFT_KIND) & MASK_KIND;
        flags |= ((chain as u16) << SHIFT_CHAIN) & MASK_CHAIN;
        if user_created {
            flags |= FLAG_USER_CREATED;
        }
        Self {
            id: id.0,
            sender: sender.0,
            timestamp_sec,
            reply_to: reply_to.map_or(0, |r| r.0),
            text_offset: text.offset,
            text_len: text.len,
            flags,
        }
    }

    #[inline]
    pub const fn msg_id(&self) -> MsgId {
        MsgId(self.id)
    }

    #[inline]
    pub const fn sender_id(&self) -> UserId {
        UserId(self.sender)
    }

    #[inline]
    pub const fn reply_to_id(&self) -> Option<MsgId> {
        if self.reply_to == 0 {
            None
        } else {
            Some(MsgId(self.reply_to))
        }
    }

    #[inline]
    pub const fn text_span(&self) -> TextSpan {
        TextSpan {
            offset: self.text_offset,
            len: self.text_len,
        }
    }

    #[inline]
    pub fn set_text_span(&mut self, span: TextSpan) {
        self.text_offset = span.offset;
        self.text_len = span.len;
    }

    #[inline]
    pub const fn is_outgoing(&self) -> bool {
        (self.flags & FLAG_OUTGOING) != 0
    }

    #[inline]
    pub const fn delivery(&self) -> DeliveryState {
        DeliveryState::from_bits(((self.flags & MASK_DELIVERY) >> SHIFT_DELIVERY) as u8)
    }

    #[inline]
    pub fn set_delivery(&mut self, state: DeliveryState) {
        self.flags = (self.flags & !MASK_DELIVERY) | (((state as u16) << SHIFT_DELIVERY) & MASK_DELIVERY);
    }

    #[inline]
    pub const fn kind(&self) -> MsgKind {
        MsgKind::from_bits(((self.flags & MASK_KIND) >> SHIFT_KIND) as u8)
    }

    #[inline]
    pub const fn chain(&self) -> ChainPos {
        ChainPos::from_bits(((self.flags & MASK_CHAIN) >> SHIFT_CHAIN) as u8)
    }

    #[inline]
    pub fn set_chain(&mut self, pos: ChainPos) {
        self.flags = (self.flags & !MASK_CHAIN) | (((pos as u16) << SHIFT_CHAIN) & MASK_CHAIN);
    }

    #[inline]
    pub const fn is_pinned(&self) -> bool {
        (self.flags & FLAG_PINNED) != 0
    }

    #[inline]
    pub fn set_pinned(&mut self, pinned: bool) {
        if pinned {
            self.flags |= FLAG_PINNED;
        } else {
            self.flags &= !FLAG_PINNED;
        }
    }

    #[inline]
    pub const fn is_edited(&self) -> bool {
        (self.flags & FLAG_EDITED) != 0
    }

    #[inline]
    pub fn set_edited(&mut self, edited: bool) {
        if edited {
            self.flags |= FLAG_EDITED;
        } else {
            self.flags &= !FLAG_EDITED;
        }
    }

    #[inline]
    pub const fn is_forwarded(&self) -> bool {
        (self.flags & FLAG_FORWARDED) != 0
    }

    #[inline]
    pub fn set_forwarded(&mut self, forwarded: bool) {
        if forwarded {
            self.flags |= FLAG_FORWARDED;
        } else {
            self.flags &= !FLAG_FORWARDED;
        }
    }

    /// Returns true if this message is a self-sent text or captioned media message that can be edited.
    #[inline]
    pub const fn is_editable(&self) -> bool {
        self.is_outgoing()
            && matches!(
                self.kind(),
                MsgKind::Regular
                    | MsgKind::FunkyStyled
                    | MsgKind::FunkySlant
                    | MsgKind::FunkyExtrude
                    | MsgKind::FunkyWave
                    | MsgKind::MediaAttachment
            )
    }

    #[inline]
    pub const fn has_reactions(&self) -> bool {
        (self.flags & FLAG_HAS_REACTIONS) != 0
    }

    #[inline]
    pub fn set_has_reactions(&mut self, has: bool) {
        if has {
            self.flags |= FLAG_HAS_REACTIONS;
        } else {
            self.flags &= !FLAG_HAS_REACTIONS;
        }
    }

    #[inline]
    pub const fn has_badge_highlight(&self) -> bool {
        (self.flags & FLAG_BADGE_HIGHLIGHT) != 0
    }

    #[inline]
    pub fn set_badge_highlight(&mut self, highlight: bool) {
        if highlight {
            self.flags |= FLAG_BADGE_HIGHLIGHT;
        } else {
            self.flags &= !FLAG_BADGE_HIGHLIGHT;
        }
    }

    #[inline]
    pub const fn is_user_created(&self) -> bool {
        (self.flags & FLAG_USER_CREATED) != 0
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MuteDuration {
    Hours4,
    Day1,
    Months6,
    Forever,
}

impl MuteDuration {
    pub const ALL: [Self; 4] = [Self::Hours4, Self::Day1, Self::Months6, Self::Forever];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Hours4 => "4 hours",
            Self::Day1 => "1 day",
            Self::Months6 => "6 months",
            Self::Forever => "Forever",
        }
    }

    pub const fn short_label(self) -> &'static str {
        match self {
            Self::Hours4 => "4h",
            Self::Day1 => "1d",
            Self::Months6 => "6m",
            Self::Forever => "∞",
        }
    }

    pub const fn duration_secs(self) -> Option<u64> {
        match self {
            Self::Hours4 => Some(4 * 3600),
            Self::Day1 => Some(24 * 3600),
            Self::Months6 => Some(180 * 24 * 3600),
            Self::Forever => None,
        }
    }

    pub const fn to_bits(self) -> u8 {
        match self {
            Self::Hours4 => 1,
            Self::Day1 => 2,
            Self::Months6 => 3,
            Self::Forever => 4,
        }
    }

    pub const fn from_bits(bits: u8) -> Option<Self> {
        match bits {
            1 => Some(Self::Hours4),
            2 => Some(Self::Day1),
            3 => Some(Self::Months6),
            4 => Some(Self::Forever),
            _ => None,
        }
    }
}

fn now_epoch_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReactionEntry {
    pub emoji_idx: u8,
    pub count: u16,
    pub reacted_by_me: bool,
}

#[derive(Clone, Debug)]
pub struct Conversation {
    pub id: ConvId,
    pub title: String,
    pub kind: ConvKind,
    pub messages: Vec<CompactMessage>,
    pub height_index: PrefixHeightIndex,
    pub reactions: BTreeMap<u32, Vec<ReactionEntry>>,
    pub pinned_msg_ids: Vec<u32>,
    pub unread_count: u32,
    pub is_pinned_conv: bool,
    pub is_muted: bool,
    pub mute_duration: Option<MuteDuration>,
    pub mute_until_epoch_sec: Option<u64>,
    pub is_blocked: bool,
    pub is_left: bool,
    pub is_read_only: bool,
    pub invite_rev: u32,
    pub user_created: bool,
    pub draft: String,
}

impl Conversation {
    pub fn is_group(&self) -> bool {
        matches!(self.kind, ConvKind::Group { .. })
    }

    /// Returns the role of `user` if this is a group conversation and `user` is a member.
    pub fn user_role(&self, user: UserId) -> Option<GroupRole> {
        match &self.kind {
            ConvKind::Group { members, .. } => members
                .iter()
                .find(|(uid, _)| *uid == user)
                .map(|(_, role)| *role),
            ConvKind::Direct { .. } => None,
        }
    }

    /// True if `user` is an Owner or Admin of this group conversation.
    pub fn can_manage_group(&self, user: UserId) -> bool {
        matches!(
            self.user_role(user),
            Some(GroupRole::Owner | GroupRole::Admin)
        )
    }

    /// True if `user` is allowed to send messages in this conversation.
    pub fn can_user_send(&self, user: UserId) -> bool {
        if self.is_blocked || self.is_left {
            return false;
        }
        if self.is_read_only && self.is_group() {
            return self.can_manage_group(user);
        }
        true
    }

    /// Deterministic shareable invite link for group chats, rotating whenever `invite_rev` increments.
    pub fn invite_link(&self) -> String {
        let slug: String = self
            .title
            .chars()
            .filter_map(|c| {
                if c.is_ascii_alphanumeric() {
                    Some(c.to_ascii_lowercase())
                } else if c == ' ' || c == '-' || c == '_' {
                    Some('-')
                } else {
                    None
                }
            })
            .collect();
        let clean_slug = slug.trim_matches('-');
        let base = if clean_slug.is_empty() {
            "group"
        } else {
            clean_slug
        };
        let mut h: u32 = 0x811C_9DC5;
        for &b in base.as_bytes() {
            h ^= b as u32;
            h = h.wrapping_mul(0x0100_0193);
        }
        h ^= self.id.0.wrapping_mul(2654435761);
        h ^= self.invite_rev.wrapping_mul(0x9E37_79B9);
        format!("https://hushpeer.app/invite/{base}-{:06x}", h & 0x00FF_FFFF)
    }

    pub fn set_mute(&mut self, duration: Option<MuteDuration>) {
        match duration {
            Some(dur) => {
                self.is_muted = true;
                self.mute_duration = Some(dur);
                self.mute_until_epoch_sec = dur
                    .duration_secs()
                    .map(|secs| now_epoch_secs().saturating_add(secs));
            }
            None => {
                self.is_muted = false;
                self.mute_duration = None;
                self.mute_until_epoch_sec = None;
            }
        }
    }

    pub fn is_effectively_muted(&self) -> bool {
        if !self.is_muted {
            return false;
        }
        match self.mute_until_epoch_sec {
            Some(until) => now_epoch_secs() < until,
            None => true,
        }
    }

    pub fn mute_badge_short(&self) -> Option<&'static str> {
        if !self.is_effectively_muted() {
            return None;
        }
        Some(
            self.mute_duration
                .unwrap_or(MuteDuration::Forever)
                .short_label(),
        )
    }

    pub fn mute_status_label(&self) -> String {
        if !self.is_effectively_muted() {
            return "Notifications on".to_string();
        }
        match self.mute_duration.unwrap_or(MuteDuration::Forever) {
            MuteDuration::Hours4 => "Muted · 4 hours".to_string(),
            MuteDuration::Day1 => "Muted · 1 day".to_string(),
            MuteDuration::Months6 => "Muted · 6 months".to_string(),
            MuteDuration::Forever => "Muted forever".to_string(),
        }
    }

    pub fn last_message(&self) -> Option<&CompactMessage> {
        self.messages.last()
    }

    pub fn find_msg_index(&self, msg_id: MsgId) -> Option<usize> {
        self.messages
            .binary_search_by_key(&msg_id.0, |m| m.id)
            .ok()
            .or_else(|| self.messages.iter().position(|m| m.id == msg_id.0))
    }

    pub fn recompute_chains(&mut self) {
        let len = self.messages.len();
        if len == 0 {
            return;
        }
        for i in 0..len {
            let cur = self.messages[i];
            if cur.kind() == MsgKind::SystemEvent {
                self.messages[i].set_chain(ChainPos::Single);
                continue;
            }
            let same_prev = if i > 0 {
                let prev = self.messages[i - 1];
                prev.kind() != MsgKind::SystemEvent
                    && prev.sender == cur.sender
                    && cur.timestamp_sec.saturating_sub(prev.timestamp_sec) <= 180
                    && date_day_bucket(prev.timestamp_sec) == date_day_bucket(cur.timestamp_sec)
            } else {
                false
            };
            let same_next = if i + 1 < len {
                let next = self.messages[i + 1];
                next.kind() != MsgKind::SystemEvent
                    && next.sender == cur.sender
                    && next.timestamp_sec.saturating_sub(cur.timestamp_sec) <= 180
                    && date_day_bucket(next.timestamp_sec) == date_day_bucket(cur.timestamp_sec)
            } else {
                false
            };
            let chain = match (same_prev, same_next) {
                (false, false) => ChainPos::Single,
                (false, true) => ChainPos::First,
                (true, true) => ChainPos::Middle,
                (true, false) => ChainPos::Last,
            };
            self.messages[i].set_chain(chain);
        }
    }

    /// Recomputes chain positions and rebuilds the prefix-sum virtualizer for `wrap_width_px`.
    pub fn rebuild_index(&mut self, arena: &TextArena, wrap_width_px: f32) {
        let is_group = self.is_group();
        self.height_index
            .rebuild(&self.messages, arena, is_group, wrap_width_px);
    }

    pub fn ensure_width(&mut self, arena: &TextArena, wrap_width_px: f32) {
        let is_group = self.is_group();
        self.height_index
            .ensure_width(&self.messages, arena, is_group, wrap_width_px);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChatFilter {
    All,
    Unread,
    Direct,
    Groups,
    Pinned,
}

impl ChatFilter {
    pub const ALL: [Self; 5] = [
        Self::All,
        Self::Unread,
        Self::Direct,
        Self::Groups,
        Self::Pinned,
    ];

    pub const SIDEBAR_PILLS: [Self; 3] = [Self::All, Self::Unread, Self::Pinned];

    pub const fn label(self) -> &'static str {
        match self {
            Self::All => "All",
            Self::Unread => "Unread",
            Self::Direct => "Direct",
            Self::Groups => "Groups",
            Self::Pinned => "Pinned",
        }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct MemoryStats {
    pub arena_used_bytes: usize,
    pub arena_cap_bytes: usize,
    pub messages_bytes: usize,
    pub index_bytes: usize,
    pub total_messages: usize,
    pub total_bytes: usize,
}

pub struct ChatStore {
    pub me: UserId,
    pub users: Vec<User>,
    pub convs: Vec<Conversation>,
    pub arena: TextArena,
    next_user_id: u32,
    next_conv_id: u32,
    next_msg_id: u32,
    clock_sec: u32,
}

impl ChatStore {
    pub fn new(me: UserId, users: Vec<User>, arena: TextArena) -> Self {
        let max_u = users.iter().map(|u| u.id.0).max().unwrap_or(1);
        Self {
            me,
            users,
            convs: Vec::new(),
            arena,
            next_user_id: max_u + 1,
            next_conv_id: 1,
            next_msg_id: 1,
            clock_sec: 1_764_250_000,
        }
    }

    pub fn alloc_conv_id(&mut self) -> ConvId {
        let id = ConvId(self.next_conv_id);
        self.next_conv_id += 1;
        id
    }

    pub fn alloc_msg_id(&mut self) -> MsgId {
        let id = MsgId(self.next_msg_id);
        self.next_msg_id += 1;
        id
    }

    pub fn next_timestamp(&mut self, delta_sec: u32) -> u32 {
        self.clock_sec += delta_sec;
        self.clock_sec
    }

    pub fn current_clock(&self) -> u32 {
        self.clock_sec
    }

    pub fn max_msg_id(&self) -> u32 {
        self.next_msg_id.saturating_sub(1)
    }

    pub fn user(&self, id: UserId) -> Option<&User> {
        self.users.iter().find(|u| u.id == id)
    }

    pub fn conv_index(&self, id: ConvId) -> Option<usize> {
        self.convs.iter().position(|c| c.id == id)
    }

    pub fn conv(&self, id: ConvId) -> Option<&Conversation> {
        self.convs.iter().find(|c| c.id == id)
    }

    pub fn conv_mut(&mut self, id: ConvId) -> Option<&mut Conversation> {
        self.convs.iter_mut().find(|c| c.id == id)
    }

    pub fn total_unread(&self) -> u32 {
        self.convs.iter().map(|c| c.unread_count).sum()
    }

    pub fn unread_direct(&self) -> u32 {
        self.convs
            .iter()
            .filter(|c| !c.is_group())
            .map(|c| c.unread_count)
            .sum()
    }

    pub fn unread_groups(&self) -> u32 {
        self.convs
            .iter()
            .filter(|c| c.is_group())
            .map(|c| c.unread_count)
            .sum()
    }

    pub fn mark_read(&mut self, conv_id: ConvId) {
        if let Some(conv) = self.conv_mut(conv_id) {
            conv.unread_count = 0;
        }
    }

    pub fn mark_all_read(&mut self) {
        for conv in &mut self.convs {
            conv.unread_count = 0;
        }
    }

    pub fn clear_conversation(&mut self, conv_id: ConvId, wrap_width_px: f32) -> bool {
        let Some(c_idx) = self.conv_index(conv_id) else {
            return false;
        };
        let conv = &mut self.convs[c_idx];
        conv.messages.clear();
        conv.reactions.clear();
        conv.pinned_msg_ids.clear();
        conv.unread_count = 0;
        conv.rebuild_index(&self.arena, wrap_width_px);
        true
    }

    pub fn delete_conversation(&mut self, conv_id: ConvId) -> Option<ConvId> {
        let pos = self.conv_index(conv_id)?;
        self.convs.remove(pos);
        if self.convs.is_empty() {
            None
        } else {
            let next_ix = pos.min(self.convs.len() - 1);
            Some(self.convs[next_ix].id)
        }
    }

    pub fn leave_group(&mut self, conv_id: ConvId, wrap_width_px: f32) -> Option<MsgId> {
        let c_idx = self.conv_index(conv_id)?;
        let me = self.me;
        {
            let conv = &mut self.convs[c_idx];
            if !conv.is_group() || conv.is_left {
                return None;
            }
            if let ConvKind::Group { members, .. } = &mut conv.kind {
                members.retain(|(uid, _)| *uid != me);
            }
            conv.is_left = true;
            conv.unread_count = 0;
        }
        self.append_message(
            conv_id,
            me,
            "You left the group",
            MsgKind::SystemEvent,
            None,
            DeliveryState::Read,
            true,
            wrap_width_px,
        )
    }

    pub fn toggle_block(&mut self, conv_id: ConvId, wrap_width_px: f32) -> Option<(bool, MsgId)> {
        let c_idx = self.conv_index(conv_id)?;
        let me = self.me;
        let (now_blocked, title) = {
            let conv = &mut self.convs[c_idx];
            if conv.is_group() {
                return None;
            }
            conv.is_blocked = !conv.is_blocked;
            (conv.is_blocked, conv.title.clone())
        };
        let note = if now_blocked {
            label(&format!("You blocked {}", embed_name(&title)))
        } else {
            label(&format!("You unblocked {}", embed_name(&title)))
        };
        let mid = self.append_message(
            conv_id,
            me,
            &note,
            MsgKind::SystemEvent,
            None,
            DeliveryState::Read,
            true,
            wrap_width_px,
        )?;
        Some((now_blocked, mid))
    }

    pub fn append_message(
        &mut self,
        conv_id: ConvId,
        sender: UserId,
        text: &str,
        kind: MsgKind,
        reply_to: Option<MsgId>,
        delivery: DeliveryState,
        user_created: bool,
        wrap_width_px: f32,
    ) -> Option<MsgId> {
        let Some(c_idx) = self.conv_index(conv_id) else {
            return None;
        };
        let msg_id = self.alloc_msg_id();
        let ts = self.next_timestamp(4);
        let span = self.arena.alloc(text);
        let is_outgoing = sender == self.me;

        let conv = &mut self.convs[c_idx];
        let is_group = conv.is_group();
        let prev_idx = conv.messages.len().checked_sub(1);
        let prev_day = prev_idx.map(|i| date_day_bucket(conv.messages[i].timestamp_sec));
        let cur_day = date_day_bucket(ts);
        let show_date_pill = prev_day != Some(cur_day);

        let mut msg = CompactMessage::new(
            msg_id,
            sender,
            ts,
            reply_to,
            span,
            is_outgoing,
            delivery,
            kind,
            ChainPos::Single,
            user_created,
        );

        // Update chain relationship with the immediately preceding message in O(1).
        if let Some(p_idx) = prev_idx {
            let prev = conv.messages[p_idx];
            let can_chain = kind != MsgKind::SystemEvent
                && prev.kind() != MsgKind::SystemEvent
                && prev.sender == msg.sender
                && ts.saturating_sub(prev.timestamp_sec) <= 180
                && !show_date_pill;
            if can_chain {
                let next_prev_chain = match prev.chain() {
                    ChainPos::Single => ChainPos::First,
                    ChainPos::Last => ChainPos::Middle,
                    other => other,
                };
                conv.messages[p_idx].set_chain(next_prev_chain);
                msg.set_chain(ChainPos::Last);
                let prev_show_date = p_idx == 0
                    || date_day_bucket(conv.messages[p_idx - 1].timestamp_sec)
                        != date_day_bucket(prev.timestamp_sec);
                let prev_text = self.arena.get(conv.messages[p_idx].text_span());
                let prev_has_rx = !conv
                    .reactions
                    .get(&prev.id)
                    .map_or(true, |r| r.is_empty());
                let updated_prev = conv.messages[p_idx];
                conv.height_index.update_last(
                    &updated_prev,
                    prev_text,
                    is_group,
                    prev_show_date,
                    prev_has_rx,
                    wrap_width_px,
                );
            }
        }

        conv.messages.push(msg);
        conv.height_index.push_message(
            &msg,
            self.arena.get(span),
            is_group,
            show_date_pill,
            false,
            wrap_width_px,
        );
        if !is_outgoing {
            conv.unread_count = conv.unread_count.saturating_add(1);
        }
        Some(msg_id)
    }

    pub fn set_delivery(&mut self, conv_id: ConvId, msg_id: MsgId, state: DeliveryState) -> bool {
        if let Some(conv) = self.conv_mut(conv_id) {
            if let Some(idx) = conv.find_msg_index(msg_id) {
                conv.messages[idx].set_delivery(state);
                return true;
            }
        }
        false
    }

    pub fn set_typing(&mut self, conv_id: ConvId, who: UserId, typing: bool) {
        if let Some(conv) = self.conv_mut(conv_id) {
            match &mut conv.kind {
                ConvKind::Direct { typing: t, .. } => *t = typing,
                ConvKind::Group { typing_users, .. } => {
                    if typing {
                        if !typing_users.contains(&who) {
                            typing_users.push(who);
                        }
                    } else {
                        typing_users.retain(|u| *u != who);
                    }
                }
            }
        }
    }

    pub fn toggle_reaction(
        &mut self,
        conv_id: ConvId,
        msg_id: MsgId,
        emoji_idx: u8,
        wrap_width_px: f32,
    ) {
        let Some(c_idx) = self.conv_index(conv_id) else {
            return;
        };
        let conv = &mut self.convs[c_idx];
        let Some(idx) = conv.find_msg_index(msg_id) else {
            return;
        };
        let entry_list = conv.reactions.entry(msg_id.0).or_default();
        if let Some(pos) = entry_list.iter().position(|e| e.emoji_idx == emoji_idx) {
            if entry_list[pos].reacted_by_me {
                if entry_list[pos].count <= 1 {
                    entry_list.remove(pos);
                } else {
                    entry_list[pos].count -= 1;
                    entry_list[pos].reacted_by_me = false;
                }
            } else {
                entry_list[pos].count = entry_list[pos].count.saturating_add(1);
                entry_list[pos].reacted_by_me = true;
            }
        } else {
            entry_list.push(ReactionEntry {
                emoji_idx,
                count: 1,
                reacted_by_me: true,
            });
        }
        let has_rx = !entry_list.is_empty();
        if !has_rx {
            conv.reactions.remove(&msg_id.0);
        }
        conv.messages[idx].set_has_reactions(has_rx);
        let is_group = conv.is_group();
        conv.height_index
            .rebuild(&conv.messages, &self.arena, is_group, wrap_width_px);
    }

    pub fn toggle_pin_message(&mut self, conv_id: ConvId, msg_id: MsgId) {
        let Some(conv) = self.conv_mut(conv_id) else {
            return;
        };
        let Some(idx) = conv.find_msg_index(msg_id) else {
            return;
        };
        let next = !conv.messages[idx].is_pinned();
        conv.messages[idx].set_pinned(next);
        if next {
            if !conv.pinned_msg_ids.contains(&msg_id.0) {
                conv.pinned_msg_ids.push(msg_id.0);
            }
        } else {
            conv.pinned_msg_ids.retain(|id| *id != msg_id.0);
        }
    }

    pub fn delete_message(&mut self, conv_id: ConvId, msg_id: MsgId, wrap_width_px: f32) {
        let Some(c_idx) = self.conv_index(conv_id) else {
            return;
        };
        let conv = &mut self.convs[c_idx];
        let Some(idx) = conv.find_msg_index(msg_id) else {
            return;
        };
        conv.messages.remove(idx);
        conv.reactions.remove(&msg_id.0);
        conv.pinned_msg_ids.retain(|id| *id != msg_id.0);
        conv.recompute_chains();
        let is_group = conv.is_group();
        conv.height_index
            .rebuild(&conv.messages, &self.arena, is_group, wrap_width_px);
    }

    /// Returns the editable text (or media caption) for an outgoing editable message.
    pub fn editable_text(&self, conv_id: ConvId, msg_id: MsgId) -> Option<String> {
        let conv = self.conv(conv_id)?;
        let idx = conv.find_msg_index(msg_id)?;
        let msg = conv.messages[idx];
        if !msg.is_editable() {
            return None;
        }
        let raw = self.arena.get(msg.text_span());
        if msg.kind() == MsgKind::MediaAttachment {
            AttachmentData::decode(msg.kind(), raw).map(|(_, caption)| caption.to_string())
        } else if let Some((_, body)) = FunkyStyle::decode(msg.kind(), raw) {
            Some(body.to_string())
        } else {
            Some(raw.to_string())
        }
    }

    /// Edits the text (or attachment caption) of an outgoing message, marks `FLAG_EDITED`,
    /// and rebuilds the conversation's `PrefixHeightIndex`. Returns `true` if updated.
    pub fn edit_message(
        &mut self,
        conv_id: ConvId,
        msg_id: MsgId,
        new_text: &str,
        wrap_width_px: f32,
    ) -> bool {
        let Some(c_idx) = self.conv_index(conv_id) else {
            return false;
        };
        let Some(idx) = self.convs[c_idx].find_msg_index(msg_id) else {
            return false;
        };
        let msg = self.convs[c_idx].messages[idx];
        if !msg.is_editable() {
            return false;
        }
        let trimmed = new_text.trim();
        let next_payload = if msg.kind() == MsgKind::MediaAttachment {
            let raw = self.arena.get(msg.text_span());
            let Some((att, old_cap)) = AttachmentData::decode(msg.kind(), raw) else {
                return false;
            };
            if old_cap == trimmed {
                return false;
            }
            att.encode(trimmed).1
        } else if let Some((style, old_body)) = FunkyStyle::decode(msg.kind(), self.arena.get(msg.text_span())) {
            if trimmed.is_empty() || old_body == trimmed {
                return false;
            }
            style.encode(trimmed).1
        } else {
            if trimmed.is_empty() || self.arena.get(msg.text_span()) == trimmed {
                return false;
            }
            trimmed.to_string()
        };

        let new_span = self.arena.alloc(&next_payload);
        let conv = &mut self.convs[c_idx];
        conv.messages[idx].set_text_span(new_span);
        conv.messages[idx].set_edited(true);
        let is_group = conv.is_group();
        conv.height_index
            .rebuild(&conv.messages, &self.arena, is_group, wrap_width_px);
        true
    }

    /// Forwards a message from `from_conv` into each eligible target conversation
    /// (skipping duplicates and conversations where `me` cannot send).
    /// Returns `(target_conv_id, new_msg_id)` for every forwarded copy.
    pub fn forward_message(
        &mut self,
        from_conv: ConvId,
        msg_id: MsgId,
        target_convs: &[ConvId],
        wrap_width_px: f32,
    ) -> Vec<(ConvId, MsgId)> {
        let Some((kind, payload)) = self.conv(from_conv).and_then(|c| {
            let idx = c.find_msg_index(msg_id)?;
            let m = c.messages[idx];
            if m.kind() == MsgKind::SystemEvent {
                return None;
            }
            Some((m.kind(), self.arena.get(m.text_span()).to_string()))
        }) else {
            return Vec::new();
        };

        let me = self.me;
        let mut seen = Vec::new();
        let mut created = Vec::new();
        for &target_cid in target_convs {
            if seen.contains(&target_cid) {
                continue;
            }
            seen.push(target_cid);
            if !self
                .conv(target_cid)
                .is_some_and(|c| c.can_user_send(me))
            {
                continue;
            }
            if let Some(new_mid) = self.append_message(
                target_cid,
                me,
                &payload,
                kind,
                None,
                DeliveryState::Sent,
                true,
                wrap_width_px,
            ) {
                if let Some(conv) = self.conv_mut(target_cid) {
                    if let Some(idx) = conv.find_msg_index(new_mid) {
                        conv.messages[idx].set_forwarded(true);
                    }
                }
                created.push((target_cid, new_mid));
            }
        }
        created
    }

    /// Computes read and delivery receipts for an outgoing message (`is_outgoing() == true`).
    pub fn message_read_receipts(
        &self,
        conv_id: ConvId,
        msg_id: MsgId,
    ) -> Option<MessageReadReceipts> {
        let conv = self.conv(conv_id)?;
        let idx = conv.find_msg_index(msg_id)?;
        let msg = conv.messages[idx];
        if !msg.is_outgoing() {
            return None;
        }
        let delivery = msg.delivery();
        let sent_at_sec = msg.timestamp_sec;
        let mut read_by = Vec::new();
        let mut delivered_to = Vec::new();

        match &conv.kind {
            ConvKind::Direct { peer, .. } => match delivery {
                DeliveryState::Read => {
                    read_by.push((*peer, sent_at_sec.saturating_add(38)));
                }
                DeliveryState::Delivered => {
                    delivered_to.push((*peer, sent_at_sec.saturating_add(6)));
                }
                DeliveryState::Sent | DeliveryState::Sending => {}
            },
            ConvKind::Group { members, .. } => {
                let peers: Vec<UserId> = members
                    .iter()
                    .map(|(uid, _)| *uid)
                    .filter(|uid| *uid != self.me)
                    .collect();
                match delivery {
                    DeliveryState::Sending | DeliveryState::Sent => {}
                    DeliveryState::Delivered => {
                        for (i, uid) in peers.iter().enumerate() {
                            delivered_to.push((
                                *uid,
                                sent_at_sec.saturating_add(5 + (i as u32) * 4),
                            ));
                        }
                    }
                    DeliveryState::Read => {
                        let from_tail = conv.messages.len().saturating_sub(1 + idx);
                        for (i, uid) in peers.iter().enumerate() {
                            let online = self.user(*uid).is_some_and(|u| u.online);
                            // Online peers read promptly; older messages are also read by offline peers
                            // except for the most recent couple messages so "Delivered to" is visible too.
                            let has_read = online || (from_tail >= 4 && i % 2 == 0);
                            if has_read {
                                let delta = 18 + ((uid.0 * 29 + i as u32 * 41) % 165);
                                read_by.push((*uid, sent_at_sec.saturating_add(delta)));
                            } else {
                                let delta = 4 + ((uid.0 * 7 + i as u32 * 5) % 18);
                                delivered_to.push((*uid, sent_at_sec.saturating_add(delta)));
                            }
                        }
                        if read_by.is_empty() && !delivered_to.is_empty() {
                            let (first_uid, _) = delivered_to.remove(0);
                            read_by.push((first_uid, sent_at_sec.saturating_add(24)));
                        }
                        read_by.sort_by_key(|&(_, ts)| ts);
                        delivered_to.sort_by_key(|&(_, ts)| ts);
                    }
                }
            }
        }

        Some(MessageReadReceipts {
            delivery,
            sent_at_sec,
            read_by,
            delivered_to,
        })
    }

    pub fn create_direct_chat(&mut self, name: &str, handle: &str, online: bool) -> ConvId {
        let clean_name = if name.trim().is_empty() {
            "New Contact"
        } else {
            name.trim()
        };
        let clean_handle = if handle.trim().is_empty() {
            format!("@{}", clean_name.trim_start_matches(['\u{200E}', '\u{200F}', '\u{061C}']).to_lowercase().replace(' ', "_"))
        } else {
            handle.trim().to_string()
        };
        let initials = make_initials(clean_name);
        let uid = UserId(self.next_user_id);
        self.next_user_id += 1;
        let tone_slot = (uid.0 % 6) as u8;
        self.users.push(User {
            id: uid,
            name: clean_name.to_string(),
            handle: clean_handle,
            initials,
            tone_slot,
            online,
            status_text: "Connected via Hushpeer E2EE".to_string(),
        });

        let cid = self.alloc_conv_id();
        let conv = Conversation {
            id: cid,
            title: clean_name.to_string(),
            kind: ConvKind::Direct {
                peer: uid,
                typing: false,
            },
            messages: Vec::new(),
            height_index: PrefixHeightIndex::default(),
            reactions: BTreeMap::new(),
            pinned_msg_ids: Vec::new(),
            unread_count: 0,
            is_pinned_conv: false,
            is_muted: false,
            mute_duration: None,
            mute_until_epoch_sec: None,
            is_blocked: false,
            is_left: false,
            is_read_only: false,
            invite_rev: 1,
            user_created: true,
            draft: String::new(),
        };
        self.convs.insert(0, conv);
        self.append_message(
            cid,
            uid,
            &format!("Hey! Glad we connected here on Hushpeer."),
            MsgKind::Regular,
            None,
            DeliveryState::Read,
            true,
            520.0,
        );
        self.mark_read(cid);
        cid
    }

    pub fn create_group_chat(
        &mut self,
        title: &str,
        description: &str,
        member_ids: Vec<UserId>,
    ) -> ConvId {
        let clean_title = if title.trim().is_empty() {
            "New Expressive Group"
        } else {
            title.trim()
        };
        let clean_desc = if description.trim().is_empty() {
            "Material 3 Expressive group space".to_string()
        } else {
            description.trim().to_string()
        };

        let mut members = vec![(self.me, GroupRole::Owner)];
        for uid in member_ids {
            if uid != self.me && !members.iter().any(|(id, _)| *id == uid) {
                members.push((uid, GroupRole::Member));
            }
        }
        if members.len() == 1 && self.users.len() > 1 {
            for u in &self.users {
                if u.id != self.me {
                    members.push((u.id, GroupRole::Admin));
                    if members.len() >= 3 {
                        break;
                    }
                }
            }
        }

        let cid = self.alloc_conv_id();
        let conv = Conversation {
            id: cid,
            title: clean_title.to_string(),
            kind: ConvKind::Group {
                description: clean_desc,
                members: members.clone(),
                typing_users: Vec::new(),
            },
            messages: Vec::new(),
            height_index: PrefixHeightIndex::default(),
            reactions: BTreeMap::new(),
            pinned_msg_ids: Vec::new(),
            unread_count: 0,
            is_pinned_conv: false,
            is_muted: false,
            mute_duration: None,
            mute_until_epoch_sec: None,
            is_blocked: false,
            is_left: false,
            is_read_only: false,
            invite_rev: 1,
            user_created: true,
            draft: String::new(),
        };
        self.convs.insert(0, conv);
        self.append_message(
            cid,
            self.me,
            &label(&format!("Created group \"{}\"", embed_name(clean_title))),
            MsgKind::SystemEvent,
            None,
            DeliveryState::Read,
            true,
            520.0,
        );
        cid
    }

    pub fn add_group_member(&mut self, conv_id: ConvId, name: &str) -> Option<UserId> {
        let clean = name.trim();
        if clean.is_empty() {
            return None;
        }
        let uid = UserId(self.next_user_id);
        self.next_user_id += 1;
        self.users.push(User {
            id: uid,
            name: clean.to_string(),
            handle: format!("@{}", clean.to_lowercase().replace(' ', "_")),
            initials: make_initials(clean),
            tone_slot: (uid.0 % 6) as u8,
            online: true,
            status_text: "Active now".to_string(),
        });
        if let Some(conv) = self.conv_mut(conv_id) {
            if let ConvKind::Group { members, .. } = &mut conv.kind {
                members.push((uid, GroupRole::Member));
            }
        }
        self.append_message(
            conv_id,
            self.me,
            &label(&format!("{} joined the group", embed_name(clean))),
            MsgKind::SystemEvent,
            None,
            DeliveryState::Read,
            true,
            520.0,
        );
        Some(uid)
    }

    /// Adds existing contacts by `UserId` to a group conversation and appends a system event.
    pub fn add_group_contacts(&mut self, conv_id: ConvId, user_ids: &[UserId]) -> usize {
        let mut added_names: Vec<String> = Vec::new();
        for &uid in user_ids {
            if uid == self.me {
                continue;
            }
            let Some(user_name) = self.user(uid).map(|u| u.name.clone()) else {
                continue;
            };
            let inserted = if let Some(conv) = self.conv_mut(conv_id) {
                if let ConvKind::Group { members, .. } = &mut conv.kind {
                    if !members.iter().any(|(id, _)| *id == uid) {
                        members.push((uid, GroupRole::Member));
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            };
            if inserted {
                added_names.push(user_name);
            }
        }
        let count = added_names.len();
        if count > 0 {
            let text = match count {
                1 => format!("You added {} to the group", embed_name(&added_names[0])),
                2 => format!("You added {} and {} to the group", embed_name(&added_names[0]), embed_name(&added_names[1])),
                n => format!("You added {} and {} others to the group", embed_name(&added_names[0]), n - 1),
            };
            self.append_message(
                conv_id,
                self.me,
                &label(&text),
                MsgKind::SystemEvent,
                None,
                DeliveryState::Read,
                true,
                520.0,
            );
        }
        count
    }

    /// Toggles read-only group mode (`Owner` / `Admin` only). Returns `true` if state changed.
    pub fn set_group_read_only(&mut self, conv_id: ConvId, read_only: bool) -> bool {
        let me = self.me;
        let changed = {
            let Some(conv) = self.conv_mut(conv_id) else {
                return false;
            };
            if !conv.is_group() || !conv.can_manage_group(me) || conv.is_read_only == read_only {
                return false;
            }
            conv.is_read_only = read_only;
            true
        };
        if changed {
            let text = if read_only {
                "You turned on read-only mode — only admins and owner can send messages"
            } else {
                "You turned off read-only mode — all members can send messages"
            };
            self.append_message(
                conv_id,
                me,
                text,
                MsgKind::SystemEvent,
                None,
                DeliveryState::Read,
                true,
                520.0,
            );
        }
        changed
    }

    /// Rotates a group's invite link token and returns the updated invite URL.
    pub fn reset_group_invite_link(&mut self, conv_id: ConvId) -> Option<String> {
        let me = self.me;
        let conv = self.conv_mut(conv_id)?;
        if !conv.is_group() || !conv.can_manage_group(me) {
            return None;
        }
        conv.invite_rev = conv.invite_rev.wrapping_add(1).max(1);
        Some(conv.invite_link())
    }

    /// Injects `count` synthetic messages into `conv_id` in one contiguous arena reservation
    /// to test 50k–250k+ message timelines at native display Hz with ultra-low RAM.
    pub fn inject_stress_messages(&mut self, conv_id: ConvId, count: usize, wrap_width_px: f32) {
        if count == 0 {
            return;
        }
        const SNIPPETS: [&str; 12] = [
            "Anyone up for iced coffee after work today?",
            "Just got home, today was such a long one 😮‍💨",
            "Wait that song has been stuck in my head all morning",
            "NICE",
            "Sending good vibes for the weekend everyone ✨",
            "Who's down for late-night tacos or burgers?",
            "That sunset sky looked unreal outside my window",
            "VIBE",
            "Let's plan a chill picnic at the park on Sunday 🧺",
            "Grabbing extra coffee and snacks on the way over right now.",
            "Just put on a lo-fi playlist and finally relaxing 🎧",
            "CHILL!",
        ];

        let Some(c_idx) = self.conv_index(conv_id) else {
            return;
        };
        let avg_bytes_per_msg = 45usize;
        self.arena.reserve_exact(count * avg_bytes_per_msg);
        let me = self.me;
        let participants: Vec<UserId> = match &self.convs[c_idx].kind {
            ConvKind::Direct { peer, .. } => vec![me, *peer],
            ConvKind::Group { members, .. } => members.iter().map(|(u, _)| *u).collect(),
        };
        if participants.is_empty() {
            return;
        }

        let start_msg_id = self.next_msg_id;
        self.next_msg_id += count as u32;
        let mut ts = self.clock_sec;

        let conv = &mut self.convs[c_idx];
        let is_group = conv.is_group();
        conv.messages.reserve_exact(count);

        for i in 0..count {
            ts += if i % 5 == 0 { 90 } else { 15 };
            let sender = participants[i % participants.len()];
            let raw = SNIPPETS[i % SNIPPETS.len()];
            let kind = MsgKind::Regular;
            let span = self.arena.alloc(raw);
            let msg = CompactMessage::new(
                MsgId(start_msg_id + i as u32),
                sender,
                ts,
                None,
                span,
                sender == me,
                DeliveryState::Read,
                kind,
                ChainPos::Single,
                false,
            );
            conv.messages.push(msg);
        }
        self.clock_sec = ts;
        conv.recompute_chains();
        conv.height_index
            .rebuild(&conv.messages, &self.arena, is_group, wrap_width_px);
    }

    pub fn memory_stats(&self) -> MemoryStats {
        let mut messages_bytes = 0usize;
        let mut index_bytes = 0usize;
        let mut total_messages = 0usize;
        for c in &self.convs {
            total_messages += c.messages.len();
            messages_bytes += c.messages.capacity() * std::mem::size_of::<CompactMessage>();
            index_bytes += c.height_index.heap_bytes();
        }
        let arena_used_bytes = self.arena.used_bytes();
        let arena_cap_bytes = self.arena.heap_bytes();
        let total_bytes = arena_cap_bytes + messages_bytes + index_bytes;
        MemoryStats {
            arena_used_bytes,
            arena_cap_bytes,
            messages_bytes,
            index_bytes,
            total_messages,
            total_bytes,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MessageReadReceipts {
    pub delivery: DeliveryState,
    pub sent_at_sec: u32,
    pub read_by: Vec<(UserId, u32)>,
    pub delivered_to: Vec<(UserId, u32)>,
}

impl MessageReadReceipts {
    pub fn total_recipients(&self) -> usize {
        self.read_by.len() + self.delivered_to.len()
    }

    pub fn summary_hint(&self, is_group: bool) -> String {
        if is_group {
            if !self.read_by.is_empty() {
                let total = self.total_recipients();
                if total > 0 {
                    format!("{}/{}", self.read_by.len(), total)
                } else {
                    format!("{}", self.read_by.len())
                }
            } else if !self.delivered_to.is_empty() {
                "Delivered".to_string()
            } else {
                match self.delivery {
                    DeliveryState::Sending => "Sending".to_string(),
                    _ => "Sent".to_string(),
                }
            }
        } else {
            match self.delivery {
                DeliveryState::Read => "Read".to_string(),
                DeliveryState::Delivered => "Delivered".to_string(),
                DeliveryState::Sent => "Sent".to_string(),
                DeliveryState::Sending => "Sending".to_string(),
            }
        }
    }
}

/// The letters of a name's avatar ([`crate::bidi_labels::initials`]).
pub fn make_initials(name: &str) -> String {
    crate::bidi_labels::initials(name)
}
