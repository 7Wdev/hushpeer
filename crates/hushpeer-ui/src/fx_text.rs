//! `FxText`: the element behind every styled ("funky") message.
//!
//! The text is shaped once by the platform text system, in logical order, so bidi reordering,
//! Arabic joining, Indic conjuncts and emoji sequences are the platform's job on every OS. Each
//! effect layer (extrusion, die-cut rim, glow, RGB split, ...) then paints the same glyphs at an
//! offset and in its own colour. Because every style is defined by these layers rather than by a
//! script-specific font trick, a style looks the same in all scripts.
//!
//! Emoji take part in every layer: in the face layer they are painted in colour, and in the
//! effect layers as a rounded silhouette in the layer's colour (colour-emoji sprites cannot be
//! tinted). Emoji are never italicised or emboldened: their runs use the colour-emoji or flag
//! font in its normal style.
//!
//! Crispness: layer offsets are snapped to whole device pixels (GPUI rasterises glyphs at 1/4 px
//! horizontally and whole pixels vertically, so fractional offsets made uneven, stepped rims),
//! rims and glows are built from 16 directions plus an inner ring instead of 8 offsets, and the
//! text is drawn with grayscale anti-aliasing so coloured layers show no ClearType fringes.

use crate::bidi;
use gpui::{prelude::*, *};
use hushpeer_core::bidi_intent::CompleteMarks;
use hushpeer_core::{FunkyStyle, ScriptKind, script_of};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

/// Colours for the effect layers. Built by `funky_type` from the theme.
#[derive(Clone, Copy, Debug)]
pub struct FxPalette {
    /// Main ink of the letters.
    pub face: Hsla,
    /// Second accent: wave alternation, retro back layer.
    pub alt: Hsla,
    /// Third accent: retro middle layer.
    pub third: Hsla,
    /// Extrusion colour next to the letters.
    pub extrude_near: Hsla,
    /// Extrusion colour at the far end.
    pub extrude_far: Hsla,
    /// Die-cut rim of Sticker and Rainbow.
    pub rim: Hsla,
    /// Drop shadow.
    pub shadow: Hsla,
    /// Neon glow.
    pub glow: Hsla,
    /// True when the theme is dark (Rainbow picks lighter hues).
    pub dark: bool,
}

/// Font families used for emoji runs.
#[derive(Clone, Debug)]
pub struct EmojiFonts {
    /// Bundled flag-only colour font.
    pub flag: SharedString,
    /// Platform colour emoji font, when one was found.
    pub color: Option<SharedString>,
}

/// Static description of one styled text block.
#[derive(Clone, Debug)]
pub struct FxSpec {
    pub text: SharedString,
    pub font: Font,
    pub font_size: Pixels,
    /// Line height as a multiple of the font size.
    pub line_height: f32,
    pub style: FunkyStyle,
    pub palette: FxPalette,
    /// Paragraph direction (first strong character).
    pub rtl: bool,
    /// The text holds a joining or complex script (Arabic, the Indic scripts, ...), whose
    /// letters connect: the wave bends the strokes instead of moving letters one by one.
    pub joined: bool,
    /// Size of emoji relative to `font_size` (at most 1): emoji keep the same size in every
    /// style, whatever the scale of the style's typeface.
    pub emoji_scale: f32,
    /// Lines may break between characters (Chinese, Japanese).
    pub break_chars: bool,
    /// Centre every line (Editorial).
    pub center: bool,
    /// Optional cap on line width so `MaxContent` sizing wraps to the actual tight box width
    /// instead of stretching a `.max_w(...)` container wider than the wrapped lines.
    pub max_width: Option<Pixels>,
    pub emoji: EmojiFonts,
}

/// Creates the element.
pub fn fx_text(spec: FxSpec) -> FxText {
    FxText {
        spec: Rc::new(spec),
        layout: Rc::new(RefCell::new(None)),
    }
}

pub struct FxText {
    spec: Rc<FxSpec>,
    layout: Rc<RefCell<Option<Rc<FxLayout>>>>,
}

/// One glyph, ready to paint: position relative to the line's left edge and baseline.
#[derive(Clone, Debug)]
struct FxGlyph {
    font_id: FontId,
    id: GlyphId,
    x: Pixels,
    y: Pixels,
    advance: Pixels,
    emoji: bool,
    /// Cluster index, for colour alternation.
    unit: usize,
}

#[derive(Clone, Debug)]
struct FxLine {
    glyphs: Vec<FxGlyph>,
    width: Pixels,
    /// Horizontal offset of the line inside the text box (alignment).
    x: Pixels,
}

#[derive(Clone, Debug)]
struct FxLayout {
    lines: Vec<FxLine>,
    font_size: Pixels,
    line_height: Pixels,
    ascent: Pixels,
    descent: Pixels,
    /// Size of the text box, without the effect padding.
    content: Size<Pixels>,
    pad: Edges<Pixels>,
    /// The width this layout was made for (`None`: unbounded).
    max_width: Option<Pixels>,
}

thread_local! {
    /// Layouts of recent styled messages: a scrolling timeline lays out the same ones every
    /// frame, and a layout pass measures each several times.
    static FX_CACHE: RefCell<crate::layout_cache::LayoutCache<Rc<FxLayout>>> =
        RefCell::new(crate::layout_cache::LayoutCache::new(1024));
}

/// The layout of `spec` at `max_width`, from the cache when it was made before.
fn cached_layout(spec: &FxSpec, max_width: Option<Pixels>, window: &mut Window) -> Rc<FxLayout> {
    use crate::layout_cache::{hash_f32, hash_width, hasher};
    use std::hash::{Hash, Hasher};
    let mut h = hasher();
    spec.text.hash(&mut h);
    spec.font.hash(&mut h);
    hash_f32(&mut h, f32::from(spec.font_size));
    hash_f32(&mut h, spec.line_height);
    spec.style.hash(&mut h);
    (spec.rtl, spec.joined, spec.break_chars, spec.center).hash(&mut h);
    hash_f32(&mut h, spec.emoji_scale);
    spec.emoji.flag.hash(&mut h);
    spec.emoji.color.hash(&mut h);
    crate::bidi::context_fingerprint(&spec.text).hash(&mut h);
    hash_width(&mut h, max_width.map(f32::from));
    let key = h.finish();
    if let Some(layout) = FX_CACHE.with(|c| c.borrow_mut().get(key)) {
        return layout;
    }
    let layout = Rc::new(compute_layout(spec, max_width, window));
    FX_CACHE.with(|c| c.borrow_mut().insert(key, layout.clone()));
    layout
}

impl FxLayout {
    fn baseline(&self, line_ix: usize) -> Pixels {
        let padding_top = (self.line_height - self.ascent - self.descent) / 2.0;
        self.line_height * line_ix as f32 + padding_top + self.ascent
    }

    fn total_size(&self) -> Size<Pixels> {
        size(
            self.content.width + self.pad.left + self.pad.right,
            self.content.height + self.pad.top + self.pad.bottom,
        )
    }
}

/// Room the effects of each style need around the text box, in logical pixels.
fn effect_padding(style: FunkyStyle, font_size: Pixels) -> Edges<Pixels> {
    let wave = wave_amplitude(font_size);
    let (top, right, bottom, left) = match style {
        FunkyStyle::Extrude => (1.0, EXTRUDE_DEPTH + 1.0, EXTRUDE_DEPTH + 1.0, 1.0),
        FunkyStyle::Wave => (wave + 1.0, 3.0, wave + 4.0, 1.0),
        FunkyStyle::Neon => (NEON_GLOW + 1.0, NEON_GLOW + 1.0, NEON_GLOW + 1.0, NEON_GLOW + 1.0),
        FunkyStyle::Sticker | FunkyStyle::Rainbow => {
            (RIM + 1.0, RIM + 4.0, RIM + 5.0, RIM + 1.0)
        }
        FunkyStyle::Retro => (1.0, 9.0, 10.0, 1.0),
        FunkyStyle::Glitch => (2.0, GLITCH_SPLIT + GLITCH_TEAR + 1.0, 2.0, GLITCH_SPLIT + GLITCH_TEAR + 1.0),
        FunkyStyle::Slant => (1.0, 4.0, 11.0, 1.0),
        _ => (1.0, 2.0, 2.0, 1.0),
    };
    Edges {
        top: px(top),
        right: px(right),
        bottom: px(bottom),
        left: px(left),
    }
}

const EXTRUDE_DEPTH: f32 = 6.0;
const NEON_GLOW: f32 = 5.0;
const RIM: f32 = 3.0;
const GLITCH_SPLIT: f32 = 3.0;
const GLITCH_TEAR: f32 = 5.0;

fn wave_amplitude(font_size: Pixels) -> f32 {
    (f32::from(font_size) * 0.12).clamp(3.0, 7.0)
}

/// Length of one wave, in ems: about five Latin capitals, in every script.
const WAVE_PERIOD_EM: f32 = 3.1;

/// Width of the strips a joined script is cut into to bend it along the wave, in device pixels.
const WARP_STRIP_DEVICE_PX: f32 = 2.0;

// ---------------------------------------------------------------------------------------------
// Text runs: the main font for letters, the colour-emoji or flag font (upright, normal weight)
// for emoji.
// ---------------------------------------------------------------------------------------------

/// Kind of emoji sequence, which decides its font.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmojiKind {
    /// Country or subdivision flag (bundled flag font).
    Flag,
    /// Any other emoji (platform colour emoji font).
    Other,
}

#[inline]
fn is_regional_indicator(c: char) -> bool {
    ('\u{1F1E6}'..='\u{1F1FF}').contains(&c)
}

#[inline]
fn is_emoji_modifier_or_joiner(c: char) -> bool {
    matches!(c as u32, 0xFE0F | 0x20E3 | 0x200D | 0x1F3FB..=0x1F3FF | 0xE0020..=0xE007F)
}

/// Characters that start an emoji sequence on their own (pictographs with default emoji
/// presentation, and the direct flag code points of the bundled flag font).
#[inline]
fn is_emoji_base(c: char) -> bool {
    matches!(
        c as u32,
        0x1F000..=0x1FAFF | 0x1FC00..=0x1FFFD | 0xF0001..=0xF0003 | 0xF0010..=0xF0028
            | 0x231A..=0x231B | 0x23E9..=0x23EC | 0x23F0 | 0x23F3 | 0x25FD..=0x25FE
            | 0x2614..=0x2615 | 0x2648..=0x2653 | 0x267F | 0x2693 | 0x26A1 | 0x26AA..=0x26AB
            | 0x26BD..=0x26BE | 0x26C4..=0x26C5 | 0x26CE | 0x26D4 | 0x26EA | 0x26F2..=0x26F3
            | 0x26F5 | 0x26FA | 0x26FD | 0x2705 | 0x270A..=0x270B | 0x2728 | 0x274C | 0x274E
            | 0x2753..=0x2755 | 0x2757 | 0x2795..=0x2797 | 0x27B0 | 0x27BF | 0x2B1B..=0x2B1C
            | 0x2B50 | 0x2B55
    )
}

/// Byte ranges of emoji sequences in `s`, with their kind. A sequence is a base emoji, or a
/// symbol or keycap base followed by VS16 (U+FE0F) or U+20E3, extended by skin tones, VS16, tags
/// and ZWJ-joined emoji.
pub fn emoji_spans(s: &str) -> Vec<(Range<usize>, EmojiKind)> {
    if s.is_ascii() {
        return Vec::new();
    }
    let chars: Vec<(usize, char)> = s.char_indices().collect();
    let end_of = |j: usize| chars.get(j).map_or(s.len(), |&(b, _)| b);
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        let (start, c) = chars[i];
        let next = chars.get(i + 1).map(|&(_, n)| n);
        // Country flag: two regional indicators.
        if is_regional_indicator(c) && next.is_some_and(is_regional_indicator) {
            out.push((start..end_of(i + 2), EmojiKind::Flag));
            i += 2;
            continue;
        }
        let flag_pua = ('\u{F0001}'..='\u{F0003}').contains(&c);
        let starts = is_emoji_base(c)
            || (next.is_some_and(|n| n == '\u{FE0F}' || n == '\u{20E3}') && !c.is_whitespace());
        if !starts {
            i += 1;
            continue;
        }
        let mut j = i + 1;
        let mut tag_flag = false;
        while j < chars.len() {
            let n = chars[j].1;
            if n == '\u{200D}' {
                // ZWJ joins the following emoji into the same sequence.
                j += 1;
                if j < chars.len() {
                    j += 1;
                }
            } else if is_emoji_modifier_or_joiner(n) {
                if ('\u{E0020}'..='\u{E007F}').contains(&n) && c == '\u{1F3F4}' {
                    tag_flag = true;
                }
                j += 1;
            } else {
                break;
            }
        }
        let kind = if flag_pua || tag_flag {
            EmojiKind::Flag
        } else {
            EmojiKind::Other
        };
        out.push((start..end_of(j), kind));
        i = j;
    }
    out
}

/// Families that draw every Hebrew or Arabic diacritic, for words whose marks most fonts lack
/// (`hushpeer_core::bidi_intent::needs_complete_marks`). `bold` picks the styled-text weight.
pub(crate) fn complete_marks_family(marks: CompleteMarks, bold: bool) -> &'static str {
    match (marks, bold) {
        (CompleteMarks::Hebrew, false) => "Hushpeer Marks Hebrew",
        (CompleteMarks::Hebrew, true) => "Hushpeer Marks Hebrew Bold",
        (CompleteMarks::Arabic, false) => "Hushpeer Marks Arabic",
        (CompleteMarks::Arabic, true) => "Hushpeer Serif Arabic",
    }
}

fn upright(family: SharedString) -> Font {
    Font {
        family,
        features: FontFeatures::default(),
        fallbacks: None,
        weight: FontWeight::NORMAL,
        style: FontStyle::Normal,
    }
}

/// Font overrides inside one line, sorted and non-overlapping:
/// - emoji sequences use the colour-emoji font (the bundled flag font for flags on Windows),
///   upright and at normal weight, so the style's italic or bold never distorts them;
/// - Hebrew and Arabic words with diacritics most fonts lack use a mark-complete font, so every
///   mark is positioned by the same font as its letter.
pub(crate) fn font_overrides(
    text: &str,
    base_family: &SharedString,
    emoji: &EmojiFonts,
    bold: bool,
) -> Vec<(Range<usize>, Font)> {
    let mut out: Vec<(Range<usize>, Font)> = Vec::new();
    for (range, kind) in emoji_spans(text) {
        let family = match kind {
            EmojiKind::Flag if cfg!(target_os = "windows") || emoji.color.is_none() => {
                emoji.flag.clone()
            }
            _ => emoji.color.clone().unwrap_or_else(|| base_family.clone()),
        };
        out.push((range, upright(family)));
    }
    if text.chars().any(hushpeer_core::bidi_intent::is_combining_mark) {
        for token in hushpeer_core::bidi_intent::tokenize(text) {
            if token.kind != hushpeer_core::bidi_intent::TokenKind::RtlWord {
                continue;
            }
            if let Some(marks) =
                hushpeer_core::bidi_intent::needs_complete_marks(&text[token.range.clone()])
            {
                out.push((token.range, upright(complete_marks_family(marks, bold).into())));
            }
        }
        out.sort_by_key(|(r, _)| r.start);
    }
    out
}

/// Splits `len` bytes into runs: `base` everywhere except the `overrides` ranges.
pub(crate) fn runs_with_overrides(
    len: usize,
    base: &TextRun,
    overrides: Vec<(Range<usize>, Font)>,
) -> Vec<TextRun> {
    let mut runs = Vec::with_capacity(overrides.len() * 2 + 1);
    let mut push = |len: usize, font: Font| {
        if len > 0 {
            runs.push(TextRun { len, font, ..base.clone() });
        }
    };
    let mut cursor = 0;
    for (range, font) in overrides {
        if range.start < cursor {
            continue;
        }
        push(range.start - cursor, base.font.clone());
        push(range.len(), font);
        cursor = range.end;
    }
    push(len.saturating_sub(cursor), base.font.clone());
    if runs.is_empty() {
        runs.push(TextRun { len: 0, ..base.clone() });
    }
    runs
}

/// Text runs for styled `text`: `font` for letters, the emoji and diacritics fonts where needed.
pub(crate) fn text_runs(text: &str, font: &Font, emoji: &EmojiFonts) -> Vec<TextRun> {
    let base = TextRun {
        len: 0,
        font: font.clone(),
        color: black(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    runs_with_overrides(text.len(), &base, font_overrides(text, &font.family, emoji, true))
}

// ---------------------------------------------------------------------------------------------
// Units: clusters (a base character with its combining marks) or words.
// ---------------------------------------------------------------------------------------------

/// Combining marks and joiners that belong to the preceding character: every Arabic and Hebrew
/// diacritic, generic combining marks, ZWJ/ZWNJ, variation selectors, skin tones and tags
/// (`hushpeer_core::bidi_intent::is_combining_mark`).
#[inline]
pub fn is_cluster_extender(c: char) -> bool {
    hushpeer_core::bidi_intent::is_combining_mark(c)
}

/// Start offsets of the units of `text`, ascending. Emoji sequences are always one unit.
fn unit_starts(text: &str, word_units: bool) -> Vec<usize> {
    if !word_units {
        return hushpeer_core::edit_units::graphemes(text).map(|(i, _)| i).collect();
    }
    let emoji = emoji_spans(text);
    let in_emoji = |b: usize| emoji.iter().any(|(r, _)| r.start < b && b < r.end);
    let mut starts = Vec::new();
    let mut prev: Option<char> = None;
    for (b, c) in text.char_indices() {
        let new_unit = match prev {
            None => true,
            Some(p) => {
                if in_emoji(b) {
                    false
                } else {
                    // A word starts after whitespace; an emoji is a word of its own.
                    (p.is_whitespace() && !c.is_whitespace())
                        || emoji.iter().any(|(r, _)| r.start == b || r.end == b)
                }
            }
        };
        if new_unit {
            starts.push(b);
        }
        prev = Some(c);
    }
    starts
}

/// Unit index of byte offset `byte`.
fn unit_at(starts: &[usize], byte: usize) -> usize {
    starts.partition_point(|&s| s <= byte).saturating_sub(1)
}

// ---------------------------------------------------------------------------------------------
// Line breaking.
// ---------------------------------------------------------------------------------------------

#[inline]
fn is_wide_cjk(c: char) -> bool {
    matches!(script_of(c), Some(ScriptKind::Han | ScriptKind::Kana))
}

/// Break units: a word with its trailing spaces, or one ideograph. Returned as byte ranges.
pub(crate) fn break_units(text: &str, break_chars: bool) -> Vec<Range<usize>> {
    let mut units = Vec::new();
    let mut start = 0;
    let mut prev: Option<char> = None;
    for (b, c) in text.char_indices() {
        if let Some(p) = prev {
            let after_space = p.is_whitespace() && !c.is_whitespace();
            let between_ideographs =
                break_chars && (is_wide_cjk(c) || is_wide_cjk(p)) && !c.is_whitespace()
                    && !p.is_whitespace() && (c.is_alphanumeric() || is_wide_cjk(c));
            if (after_space || between_ideographs) && b > start {
                units.push(start..b);
                start = b;
            }
        }
        prev = Some(c);
    }
    if start < text.len() {
        units.push(start..text.len());
    }
    units
}

/// Byte ranges of the paragraphs of `text` (split at newlines, newline excluded).
pub(crate) fn paragraphs(text: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut start = 0;
    for (b, c) in text.char_indices() {
        if c == '\n' {
            out.push(start..b);
            start = b + 1;
        }
    }
    out.push(start..text.len());
    out
}

/// `range` without trailing whitespace.
pub(crate) fn trim_end(text: &str, range: Range<usize>) -> Range<usize> {
    range.start..range.start + text[range.clone()].trim_end().len()
}

/// Clusters of `range`: a base character with its combining marks, or a whole emoji sequence.
fn cluster_ranges(text: &str, range: Range<usize>) -> Vec<Range<usize>> {
    let slice = &text[range.clone()];
    let mut starts = unit_starts(slice, false);
    starts.push(slice.len());
    starts
        .windows(2)
        .map(|w| (range.start + w[0])..(range.start + w[1]))
        .collect()
}

/// Greedy line breaking of `text` into line ranges, in logical order. Lines break after spaces
/// (and between ideographs when `break_chars`); a word wider than `avail` is broken between
/// clusters. `width_of` measures a candidate line (trailing spaces already trimmed).
pub(crate) fn wrap_lines(
    text: &str,
    avail: Option<Pixels>,
    break_chars: bool,
    mut width_of: impl FnMut(Range<usize>) -> Pixels,
) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    for para in paragraphs(text) {
        let words: Vec<Range<usize>> = break_units(&text[para.clone()], break_chars)
            .into_iter()
            .map(|u| (para.start + u.start)..(para.start + u.end))
            .collect();
        let Some(avail) = avail else {
            out.push(para);
            continue;
        };
        if words.is_empty() {
            out.push(para);
            continue;
        }
        let mut units: Vec<Range<usize>> = Vec::with_capacity(words.len());
        for word in words {
            if width_of(trim_end(text, word.clone())) > avail {
                units.extend(cluster_ranges(text, word));
            } else {
                units.push(word);
            }
        }
        let mut line_start = units[0].start;
        for unit in &units[1..] {
            if width_of(trim_end(text, line_start..unit.end)) > avail {
                out.push(line_start..unit.start);
                line_start = unit.start;
            }
        }
        out.push(line_start..para.end);
    }
    out
}

/// Shapes one line of `spec.text` (`range`) as [`DisplayLine`] prepares it, in the paragraph's
/// direction. Returns the shaped line and the mapping of its glyphs back to the text.
fn shape_range(
    spec: &FxSpec,
    range: Range<usize>,
    font_size: Pixels,
    window: &mut Window,
) -> (ShapedLine, DisplayLine) {
    let slice = spec.text[range.clone()].trim_end_matches(['\n', '\r']);
    let display = DisplayLine::new_in(&spec.text, range.start..range.start + slice.len(), spec.rtl, &[]);
    let runs = text_runs(&display.text, &spec.font, &spec.emoji);
    let shaped = window
        .text_system()
        .shape_line(display.text.clone(), font_size, &runs, None);
    (shaped, display)
}

/// A line as shaped for display (`hushpeer_core::bidi_intent::display_line`): embedded phrases,
/// numbers, links and insertions inside words read in their own direction, with every run's
/// bidi level pinned, so DirectWrite, CoreText and cosmic-text draw it in the same order. Maps
/// shaped glyph indices back to the line.
#[derive(Clone, Debug)]
pub(crate) struct DisplayLine {
    pub text: SharedString,
    isolated: bidi::Isolated,
}

impl DisplayLine {
    pub fn new(line: &str, paragraph_rtl: bool) -> Self {
        Self::new_in(line, 0..line.len(), paragraph_rtl, &[])
    }

    /// The line `range` of `text` (which may hold several paragraphs), with `islands` (in
    /// `text`, from the composer) and the isolates `text` carries, cut to the line, so an
    /// island that a soft wrap splits stays one on both lines; plus the islands grammar and the
    /// conversation's word pairs infer (`hushpeer_core::bidi_islands`).
    pub fn new_in(text: &str, range: Range<usize>, paragraph_rtl: bool, islands: &[bidi::Island]) -> Self {
        let line = &text[range.clone()];
        let p_start = text[..range.start].rfind('\n').map_or(0, |i| i + 1);
        let p_end = text[range.end..].find('\n').map_or(text.len(), |i| range.end + i);
        let carried = hushpeer_core::bidi_islands::content_islands(&text[p_start..p_end]).into_iter().map(|i| bidi::Island {
            range: i.range.start + p_start..i.range.end + p_start,
            rtl: i.rtl,
        });
        let clipped: Vec<bidi::Island> = islands
            .iter()
            .cloned()
            .chain(carried)
            .filter_map(|i| {
                let (s, e) = (i.range.start.max(range.start), i.range.end.min(range.end));
                (s < e).then(|| bidi::Island { range: s - range.start..e - range.start, rtl: i.rtl })
            })
            .collect();
        let isolated = bidi::with_phrase_memory(|memory| {
            hushpeer_core::bidi_islands::display_line_with(line, paragraph_rtl, &clipped, memory)
        });
        let text: SharedString = if isolated.is_plain() {
            SharedString::from(line.to_string())
        } else {
            SharedString::from(isolated.text.clone())
        };
        Self { text, isolated }
    }

    /// Offset in the line of display offset `display` (a glyph's index).
    pub fn to_line(&self, display: usize) -> usize {
        self.isolated.to_logical(display)
    }

    /// Display offset of line offset `line`.
    pub fn to_display(&self, line: usize) -> usize {
        self.isolated.to_display(line)
    }

    /// The resolved bidi level of the character at line offset `line` (odd: right to left).
    pub fn level_at(&self, line: usize) -> Option<u8> {
        self.isolated.level_at(line)
    }
}

/// Width saved on a shaped line by drawing its emoji at `emoji_scale` of the font size.
fn emoji_savings(shaped: &ShapedLine, emoji_scale: f32) -> Pixels {
    let scale = emoji_scale.clamp(0.5, 1.0);
    if scale >= 1.0 {
        return px(0.0);
    }
    let mut xs: Vec<(Pixels, bool)> = shaped
        .runs
        .iter()
        .flat_map(|run| run.glyphs.iter().map(|g| (g.position.x, g.is_emoji)))
        .collect();
    xs.sort_by(|a, b| f32::from(a.0).total_cmp(&f32::from(b.0)));
    let mut saved = px(0.0);
    for (i, &(x, is_emoji)) in xs.iter().enumerate() {
        if is_emoji {
            let next = xs[i + 1..].iter().map(|g| g.0).find(|&n| n > x).unwrap_or(shaped.width);
            saved += (next - x) * (1.0 - scale);
        }
    }
    saved
}

fn compute_layout(spec: &FxSpec, max_width: Option<Pixels>, window: &mut Window) -> FxLayout {
    let _span = crate::perf_spans::span("fx_text layout");
    let mut font_size = spec.font_size;
    let pad = effect_padding(spec.style, font_size);
    let avail = max_width.map(|w| (w - pad.left - pad.right).max(px(24.0)));

    // Shrink the font when a single word is wider than the available width (long words in
    // scripts without spaces, or a narrow phone screen), down to 70 % of the requested size.
    if let Some(avail) = avail {
        let mut widest = px(0.0);
        for para in paragraphs(&spec.text) {
            for unit in break_units(&spec.text[para.clone()], spec.break_chars) {
                let r = (para.start + unit.start)..(para.start + unit.end);
                let (line, _) = shape_range(spec, trim_end(&spec.text, r), font_size, window);
                widest = widest.max(line.width);
            }
        }
        if widest > avail {
            let factor = (f32::from(avail) / f32::from(widest)).max(0.7);
            font_size = px((f32::from(font_size) * factor).floor().max(12.0));
        }
    }

    let line_ranges = wrap_lines(&spec.text, avail, spec.break_chars, |r| {
        let (shaped, _) = shape_range(spec, r, font_size, window);
        shaped.width - emoji_savings(&shaped, spec.emoji_scale)
    });

    // Colours alternate letter by letter (cluster by cluster) in every script.
    let unit_starts = unit_starts(&spec.text, false);
    let mut lines = Vec::with_capacity(line_ranges.len());
    let mut ascent = px(0.0);
    let mut descent = px(0.0);
    let mut content_w = px(0.0);
    for range in line_ranges {
        let (shaped, display) = shape_range(spec, trim_end(&spec.text, range.clone()), font_size, window);
        ascent = ascent.max(shaped.ascent);
        descent = descent.max(shaped.descent);

        // Flatten runs into glyphs in visual order and work out each glyph's advance.
        let mut glyphs: Vec<FxGlyph> = Vec::new();
        for run in shaped.runs.iter() {
            for g in &run.glyphs {
                let logical = range.start + display.to_line(g.index);
                glyphs.push(FxGlyph {
                    font_id: run.font_id,
                    id: g.id,
                    x: g.position.x,
                    y: g.position.y,
                    advance: px(0.0),
                    emoji: g.is_emoji,
                    unit: unit_at(&unit_starts, logical),
                });
            }
        }
        glyphs.sort_by(|a, b| f32::from(a.x).total_cmp(&f32::from(b.x)));
        for i in 0..glyphs.len() {
            let next_x = glyphs[i + 1..]
                .iter()
                .map(|g| g.x)
                .find(|&x| x > glyphs[i].x)
                .unwrap_or(shaped.width);
            glyphs[i].advance = next_x - glyphs[i].x;
        }
        // Smaller emoji: each one takes less room, and what follows it moves up (visual order).
        let mut saved = px(0.0);
        let emoji_scale = spec.emoji_scale.clamp(0.5, 1.0);
        for g in &mut glyphs {
            g.x -= saved;
            if g.emoji && emoji_scale < 1.0 {
                let shrink = g.advance * (1.0 - emoji_scale);
                g.advance -= shrink;
                saved += shrink;
            }
        }
        let width = shaped.width - saved;
        content_w = content_w.max(width);
        lines.push(FxLine {
            glyphs,
            width,
            x: px(0.0),
        });
    }

    for line in &mut lines {
        line.x = if spec.center {
            (content_w - line.width) / 2.0
        } else if spec.rtl {
            content_w - line.width
        } else {
            px(0.0)
        };
    }

    let line_height = (font_size * spec.line_height).max(ascent + descent);
    let pad = effect_padding(spec.style, font_size);
    FxLayout {
        content: size(content_w, line_height * lines.len().max(1) as f32),
        lines,
        font_size,
        line_height,
        ascent,
        descent,
        pad,
        max_width,
    }
}

// ---------------------------------------------------------------------------------------------
// Element.
// ---------------------------------------------------------------------------------------------

impl Element for FxText {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        _cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let spec = self.spec.clone();
        let state = self.layout.clone();
        let layout_id = window.request_measured_layout(
            Style::default(),
            move |known, available, window, _cx| {
                // Min-content: break as narrowly as possible (a long word splits between
                // letters), so the message never forces its parent wider than its room.
                // Cap MaxContent by `spec.max_width` so wrapped styled messages report their
                // tight wrapped width rather than leaving empty gap inside a `.max_w(...)` box.
                let avail_w = known.width.or(match available.width {
                    AvailableSpace::Definite(w) => Some(w),
                    AvailableSpace::MinContent => Some(px(0.0)),
                    AvailableSpace::MaxContent => None,
                });
                let max_width = match (avail_w, spec.max_width) {
                    (Some(a), Some(cap)) => Some(a.min(cap)),
                    (Some(a), None) => Some(a),
                    (None, Some(cap)) => Some(cap),
                    (None, None) => None,
                };
                let layout = cached_layout(&spec, max_width, window);
                let size = layout.total_size();
                *state.borrow_mut() = Some(layout);
                size
            },
        );
        (layout_id, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        _cx: &mut App,
    ) {
        // The last measurement may have been for another width (min-content, say).
        // Skip re-layout when the stored layout already produced `bounds.size.width`.
        let cap = match self.spec.max_width {
            Some(c) => bounds.size.width.min(c),
            None => bounds.size.width,
        };
        let stale = match &*self.layout.borrow() {
            None => true,
            Some(l) => {
                let total_w = l.total_size().width;
                if (total_w - bounds.size.width).abs() <= px(0.5)
                    && l.max_width.is_some_and(|w| w >= cap - px(0.5))
                {
                    false
                } else {
                    match l.max_width {
                        Some(w) => (w - cap).abs() > px(0.5),
                        None => total_w > cap + px(0.5),
                    }
                }
            }
        };
        if stale {
            let layout = cached_layout(&self.spec, Some(cap), window);
            *self.layout.borrow_mut() = Some(layout);
        }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(layout) = self.layout.borrow().clone() else {
            return;
        };
        let _span = crate::perf_spans::span("fx_text paint");
        let previous_mode = cx.text_rendering_mode();
        cx.set_text_rendering_mode(TextRenderingMode::Grayscale);
        let free = (bounds.size.width - layout.total_size().width).max(px(0.0));
        let align_x = if self.spec.center {
            free / 2.0
        } else if self.spec.rtl {
            free
        } else {
            px(0.0)
        };
        let painter = Painter {
            spec: &self.spec,
            layout: &layout,
            origin: bounds.origin + point(layout.pad.left + align_x, layout.pad.top),
            scale: window.scale_factor(),
        };
        painter.paint(window);
        cx.set_text_rendering_mode(previous_mode);
    }
}

// ---------------------------------------------------------------------------------------------
// Painting.
// ---------------------------------------------------------------------------------------------

/// How emoji are drawn in a layer.
#[derive(Clone, Copy)]
enum EmojiPaint {
    /// The colour emoji itself.
    Real,
    /// A rounded silhouette in the given colour, grown by the given number of pixels.
    Silhouette(Hsla, f32),
    /// A round halo in the given colour, grown by the given number of pixels (glows).
    Halo(Hsla, f32),
}

struct Painter<'a> {
    spec: &'a FxSpec,
    layout: &'a FxLayout,
    /// Top-left corner of the text box.
    origin: Point<Pixels>,
    scale: f32,
}

/// Points on a circle of radius `r`, snapped to device pixels, without duplicates.
fn ring(r: f32, directions: usize, scale: f32) -> Vec<(f32, f32)> {
    let mut out: Vec<(f32, f32)> = Vec::with_capacity(directions);
    for i in 0..directions {
        let a = i as f32 / directions as f32 * std::f32::consts::TAU;
        let p = (snap(r * a.cos(), scale), snap(r * a.sin(), scale));
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

#[inline]
fn snap(v: f32, scale: f32) -> f32 {
    (v * scale).round() / scale
}

/// Deterministic pseudo-random number in [0, 1) for slice patterns.
fn hash01(text: &str, salt: u32) -> f32 {
    let mut h: u32 = 0x811C_9DC5 ^ salt.wrapping_mul(0x9E37_79B9);
    for b in text.bytes() {
        h ^= u32::from(b);
        h = h.wrapping_mul(0x0100_0193);
    }
    h ^= h >> 15;
    h = h.wrapping_mul(0x2C1B_3C6D);
    h ^= h >> 12;
    (h % 10_000) as f32 / 10_000.0
}

impl Painter<'_> {
    fn paint(&self, window: &mut Window) {
        let p = self.spec.palette;
        let scale = self.scale;
        match self.spec.style {
            FunkyStyle::Extrude => {
                // A solid extrusion, one device pixel per step, from far to near.
                let steps = (EXTRUDE_DEPTH * scale).round().max(1.0) as usize;
                for step in (1..=steps).rev() {
                    let d = step as f32 / scale;
                    let t = (step - 1) as f32 / (steps.max(2) - 1) as f32;
                    let c = mix(p.extrude_near, p.extrude_far, t);
                    self.layer(window, d, d, |_, _| Some(c), EmojiPaint::Silhouette(c, 0.0), 0.0);
                }
                self.face(window, |_, _| Some(p.face));
            }
            FunkyStyle::Wave => {
                let shadow = p.shadow.opacity(0.22);
                self.layer(window, 0.0, snap(3.0, scale), |_, _| Some(shadow), EmojiPaint::Silhouette(shadow, 0.0), 1.0);
                self.layer(
                    window,
                    0.0,
                    0.0,
                    |g, _| Some(if g.unit % 2 == 0 { p.face } else { p.alt }),
                    EmojiPaint::Real,
                    1.0,
                );
            }
            FunkyStyle::Neon => {
                // Concentric rings of faint copies build a soft glow. Each ring has about a dozen
                // overlapping copies, so each copy is very faint; emoji get one grown silhouette
                // per ring instead.
                let all = 0..self.layout.lines.len();
                for (r, alpha) in [(NEON_GLOW, 0.035), (3.5, 0.05), (2.0, 0.07), (1.0, 0.11)] {
                    let c = p.glow.opacity(alpha);
                    for (dx, dy) in ring(r, 16, scale) {
                        self.layer_lines(window, all.clone(), dx, dy, |_, _| Some(c), None, 0.0);
                    }
                    let halo = p.glow.opacity(alpha * 1.3);
                    self.layer_lines(
                        window,
                        all.clone(),
                        0.0,
                        0.0,
                        |_, _| None,
                        Some(EmojiPaint::Halo(halo, r)),
                        0.0,
                    );
                }
                let core = mix(p.face, hsla(0.0, 0.0, 1.0, 1.0), if p.dark { 0.7 } else { 0.45 });
                self.face(window, |_, _| Some(core));
            }
            FunkyStyle::Sticker => {
                self.rim_with_shadow(window, p.rim, p.shadow.opacity(0.30));
                self.face(window, |_, _| Some(p.face));
            }
            FunkyStyle::Rainbow => {
                self.rim_with_shadow(window, p.rim, p.shadow.opacity(0.24));
                let w = f32::from(self.layout.content.width).max(1.0);
                let rtl = self.spec.rtl;
                let dark = p.dark;
                let hue_at = move |g: &FxGlyph, line: &FxLine| {
                    let x = f32::from(line.x + g.x + g.advance / 2.0) / w;
                    let t = if rtl { 1.0 - x } else { x }.clamp(0.0, 1.0);
                    hsla((0.97 + t * 0.78) % 1.0, 0.86, if dark { 0.64 } else { 0.52 }, 1.0)
                };
                self.face(window, |g, line| Some(hue_at(g, line)));
                // Gloss: the upper part of every line again, lighter.
                let white = hsla(0.0, 0.0, 1.0, 1.0);
                for (ix, _) in self.layout.lines.iter().enumerate() {
                    let top = self.origin.y + self.layout.line_height * ix as f32;
                    let gloss_bottom =
                        self.origin.y + self.layout.baseline(ix) - self.layout.ascent * 0.38;
                    let mask = Bounds::from_corners(
                        point(self.origin.x - px(RIM + 4.0), top),
                        point(
                            self.origin.x + self.layout.content.width + px(RIM + 4.0),
                            gloss_bottom,
                        ),
                    );
                    window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                        self.layer_lines(
                            window,
                            ix..ix + 1,
                            0.0,
                            0.0,
                            |g, line| Some(mix(hue_at(g, line), white, 0.38)),
                            None,
                            0.0,
                        );
                    });
                }
            }
            FunkyStyle::Retro => {
                let (bx, by) = (snap(7.0, scale), snap(8.0, scale));
                let (mx, my) = (snap(3.5, scale), snap(4.0, scale));
                let back = p.alt.opacity(0.88);
                let mid = p.third.opacity(0.94);
                self.layer(window, bx, by, |_, _| Some(back), EmojiPaint::Silhouette(back, 0.0), 0.0);
                self.layer(window, mx, my, |_, _| Some(mid), EmojiPaint::Silhouette(mid, 0.0), 0.0);
                let top = mix(p.face, hsla(0.0, 0.0, 1.0, 1.0), 0.22);
                self.face(window, |_, _| Some(top));
            }
            FunkyStyle::Glitch => self.paint_glitch(window),
            FunkyStyle::Slant => {
                let shadow = p.shadow.opacity(0.20);
                let d = snap(2.0, scale);
                self.layer(window, d, d, |_, _| Some(shadow), EmojiPaint::Silhouette(shadow, 0.0), 0.0);
                self.face(window, |_, _| Some(p.face));
                // Kinetic underline under the last line, from the start of the reading direction.
                if let Some(last) = self.layout.lines.last() {
                    let ix = self.layout.lines.len() - 1;
                    let bar_w = last.width * 0.65;
                    let x = if self.spec.rtl {
                        last.x + last.width - bar_w
                    } else {
                        last.x
                    };
                    let y = self.layout.line_height * (ix + 1) as f32 + px(2.0);
                    let bar = Bounds::new(
                        self.origin + point(x, y),
                        size(bar_w, px(snap(3.5, scale))),
                    );
                    window.paint_quad(fill(bar, p.alt.opacity(0.8)).corner_radii(px(2.0)));
                }
            }
            FunkyStyle::Ribbon => {
                let shadow = p.shadow.opacity(0.18);
                let d = snap(1.0, scale);
                self.layer(window, 0.0, d, |_, _| Some(shadow), EmojiPaint::Silhouette(shadow, 0.0), 0.0);
                self.face(window, |_, _| Some(p.face));
            }
            FunkyStyle::Brush | FunkyStyle::Editorial | FunkyStyle::Mono => {
                self.face(window, |_, _| Some(p.face));
            }
        }
    }

    /// Die-cut rim (16 directions plus an inner ring, so it has no notches), with a soft drop
    /// shadow of the rim underneath.
    fn rim_with_shadow(&self, window: &mut Window, rim: Hsla, shadow: Hsla) {
        let scale = self.scale;
        let (sx, sy) = (snap(2.0, scale), snap(3.0, scale));
        for (dx, dy) in ring(RIM, 12, scale) {
            self.layer(window, dx + sx, dy + sy, |_, _| Some(shadow), EmojiPaint::Silhouette(shadow, RIM), 0.0);
        }
        let mut offsets = ring(RIM, 16, scale);
        for o in ring(RIM * 0.5, 8, scale) {
            if !offsets.contains(&o) {
                offsets.push(o);
            }
        }
        for (dx, dy) in offsets {
            self.layer(window, dx, dy, |_, _| Some(rim), EmojiPaint::Silhouette(rim, RIM * 0.6), 0.0);
        }
    }

    fn paint_glitch(&self, window: &mut Window) {
        let p = self.spec.palette;
        let scale = self.scale;
        let text = self.spec.text.as_ref();
        let split = snap(GLITCH_SPLIT, scale);
        let cyan = hsla(186.0 / 360.0, 1.0, 0.5, 0.85);
        let magenta = hsla(312.0 / 360.0, 1.0, 0.56, 0.85);
        self.layer(window, -split, 0.0, |_, _| Some(cyan), EmojiPaint::Silhouette(cyan, 0.0), 0.0);
        self.layer(window, split, 0.0, |_, _| Some(magenta), EmojiPaint::Silhouette(magenta, 0.0), 0.0);

        // The face, torn into horizontal slices; some slices slide sideways.
        let total_h = f32::from(self.layout.content.height);
        let slices = 7usize;
        let mut cuts: Vec<f32> = (1..slices)
            .map(|i| {
                let base = i as f32 / slices as f32;
                (base + (hash01(text, i as u32) - 0.5) * 0.08).clamp(0.02, 0.98)
            })
            .collect();
        cuts.sort_by(f32::total_cmp);
        let mut edges = vec![0.0f32];
        edges.extend(cuts);
        edges.push(1.0);
        let wide = px(GLITCH_SPLIT + GLITCH_TEAR + 2.0);
        for (i, pair) in edges.windows(2).enumerate() {
            let r = hash01(text, 100 + i as u32);
            let shift = if r < 0.5 {
                0.0
            } else {
                let s = GLITCH_TEAR * (0.4 + 0.6 * hash01(text, 200 + i as u32));
                snap(if r < 0.75 { s } else { -s }, scale)
            };
            let top = self.origin.y + px(snap(pair[0] * total_h, scale));
            let bottom = self.origin.y + px(snap(pair[1] * total_h, scale));
            let mask = Bounds::from_corners(
                point(self.origin.x - wide, top),
                point(self.origin.x + self.layout.content.width + wide, bottom),
            );
            window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                self.layer(window, shift, 0.0, |_, _| Some(p.face), EmojiPaint::Real, 0.0);
            });
        }

        // Scan lines across the block.
        let step = 3.0;
        let mut y = 0.0;
        while y < total_h {
            let line = Bounds::new(
                self.origin + point(-wide, px(snap(y, scale))),
                size(self.layout.content.width + wide * 2.0, px(1.0 / scale)),
            );
            window.paint_quad(fill(line, p.face.opacity(0.07)));
            y += step;
        }
    }

    /// The face layer: emoji in colour.
    fn face(&self, window: &mut Window, color: impl Fn(&FxGlyph, &FxLine) -> Option<Hsla>) {
        self.layer(window, 0.0, 0.0, color, EmojiPaint::Real, 0.0);
    }

    /// Paints all lines at offset `(dx, dy)`. `wave` scales the per-unit wave offset (0 = none,
    /// 1 = the Wave style's own offsets).
    fn layer(
        &self,
        window: &mut Window,
        dx: f32,
        dy: f32,
        color: impl Fn(&FxGlyph, &FxLine) -> Option<Hsla>,
        emoji: EmojiPaint,
        wave: f32,
    ) {
        self.layer_lines(window, 0..self.layout.lines.len(), dx, dy, color, Some(emoji), wave);
    }

    #[allow(clippy::too_many_arguments)]
    fn layer_lines(
        &self,
        window: &mut Window,
        lines: Range<usize>,
        dx: f32,
        dy: f32,
        color: impl Fn(&FxGlyph, &FxLine) -> Option<Hsla>,
        emoji: Option<EmojiPaint>,
        wave: f32,
    ) {
        let layout = self.layout;
        for ix in lines {
            let Some(line) = layout.lines.get(ix) else {
                continue;
            };
            if wave > 0.0 && self.spec.joined {
                self.paint_line_warped(window, ix, dx, dy, &color, emoji, wave);
            } else {
                let glyph_wave = |g: &FxGlyph| {
                    if wave > 0.0 {
                        self.wave_offset(f32::from(line.x + g.x + g.advance / 2.0), wave)
                    } else {
                        0.0
                    }
                };
                for g in &line.glyphs {
                    self.paint_glyph_at(window, ix, g, dx, dy + glyph_wave(g), &color, emoji);
                }
            }
        }
    }

    /// Vertical wave offset at `x` (text-box coordinates): one smooth wave along the reading
    /// direction, the same in every script.
    fn wave_offset(&self, x: f32, wave: f32) -> f32 {
        let font_size = self.layout.font_size;
        let period = WAVE_PERIOD_EM * f32::from(font_size);
        let along = if self.spec.rtl { f32::from(self.layout.content.width) - x } else { x };
        let off = (along / period * std::f32::consts::TAU).sin() * wave_amplitude(font_size) * wave;
        snap(off, self.scale)
    }

    /// Paints line `ix` bent along the wave: the line is cut into narrow vertical strips, each
    /// moved by the wave at its centre, so joined letters stay joined.
    #[allow(clippy::too_many_arguments)]
    fn paint_line_warped(
        &self,
        window: &mut Window,
        ix: usize,
        dx: f32,
        dy: f32,
        color: &impl Fn(&FxGlyph, &FxLine) -> Option<Hsla>,
        emoji: Option<EmojiPaint>,
        wave: f32,
    ) {
        let Some(line) = self.layout.lines.get(ix) else {
            return;
        };
        let fs = f32::from(self.layout.font_size);
        let strip = WARP_STRIP_DEVICE_PX / self.scale;
        // Ink can reach past a glyph's advance (swashes, marks): look half an em around it.
        let reach = fs * 0.5;
        let line_left = f32::from(self.origin.x + line.x) + dx;
        let start = ((line_left - reach) * self.scale).floor() / self.scale;
        let end = line_left + f32::from(line.width) + reach;
        let top = self.origin.y - px(fs * 2.0);
        let height = self.layout.content.height + px(fs * 4.0);
        let mut x = start;
        while x < end {
            let center = x + strip / 2.0 - f32::from(self.origin.x) - dx;
            let offset = self.wave_offset(center, wave);
            let mask = Bounds::new(point(px(x), top), size(px(strip), height));
            window.with_content_mask(Some(ContentMask { bounds: mask }), |window| {
                for g in &line.glyphs {
                    let gx = line_left + f32::from(g.x);
                    if gx - reach < x + strip && gx + f32::from(g.advance) + reach > x {
                        self.paint_glyph_at(window, ix, g, dx, dy + offset, color, emoji);
                    }
                }
            });
            x += strip;
        }
    }

    /// Paints one glyph of line `ix` at offset `(dx, dy)` from its place.
    #[allow(clippy::too_many_arguments)]
    fn paint_glyph_at(
        &self,
        window: &mut Window,
        ix: usize,
        g: &FxGlyph,
        dx: f32,
        dy: f32,
        color: &impl Fn(&FxGlyph, &FxLine) -> Option<Hsla>,
        emoji: Option<EmojiPaint>,
    ) {
        let layout = self.layout;
        let Some(line) = layout.lines.get(ix) else {
            return;
        };
        let font_size = layout.font_size;
        let baseline = layout.baseline(ix);
        {
            {
                let origin = point(
                    self.origin.x + line.x + g.x + px(dx),
                    self.origin.y + baseline + g.y + px(dy),
                );
                if g.emoji {
                    match emoji {
                        Some(EmojiPaint::Real) => {
                            // Smaller emoji keep their centre where a full-size one has it.
                            let scale = self.spec.emoji_scale.clamp(0.5, 1.0);
                            let lift = px(f32::from(font_size) * 0.34 * (1.0 - scale));
                            let _ = window.paint_emoji(
                                point(origin.x, origin.y - lift),
                                g.font_id,
                                g.id,
                                font_size * scale,
                            );
                        }
                        Some(EmojiPaint::Silhouette(c, grow)) => {
                            self.paint_emoji_silhouette(window, origin, g, c, grow, false);
                        }
                        Some(EmojiPaint::Halo(c, grow)) => {
                            self.paint_emoji_silhouette(window, origin, g, c, grow, true);
                        }
                        None => {}
                    }
                } else if let Some(c) = color(g, line) {
                    let _ = window.paint_glyph(origin, g.font_id, g.id, font_size, c);
                }
            }
        }
    }

    /// A rounded stand-in for an emoji's shape, used in shadow, rim and glow layers.
    fn paint_emoji_silhouette(
        &self,
        window: &mut Window,
        baseline_origin: Point<Pixels>,
        g: &FxGlyph,
        color: Hsla,
        grow: f32,
        round: bool,
    ) {
        let fs = f32::from(self.layout.font_size);
        let advance = f32::from(g.advance).max(fs * 0.6);
        let side = (advance * 0.9).min(fs * 1.12);
        let is_flag = g.font_id == self.flag_font_id(window);
        let (w, h, radius) = if is_flag {
            (side * 0.98, side * 0.72, side * 0.14)
        } else {
            (side * 0.92, side * 0.92, side * 0.32)
        };
        let cx = f32::from(baseline_origin.x) + advance / 2.0;
        let cy = f32::from(baseline_origin.y) - fs * 0.34;
        let bounds = Bounds::new(
            point(px(cx - w / 2.0 - grow), px(cy - h / 2.0 - grow)),
            size(px(w + 2.0 * grow), px(h + 2.0 * grow)),
        );
        let radius = if round { w.min(h) / 2.0 + grow } else { radius + grow };
        window.paint_quad(fill(bounds, color).corner_radii(px(radius)));
    }

    fn flag_font_id(&self, window: &mut Window) -> FontId {
        window.text_system().resolve_font(&Font {
            family: self.spec.emoji.flag.clone(),
            features: FontFeatures::default(),
            fallbacks: None,
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        })
    }
}

/// Linear mix of two colours in RGB.
fn mix(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let a: Rgba = a.into();
    let b: Rgba = b.into();
    let t = t.clamp(0.0, 1.0);
    Rgba {
        r: a.r + (b.r - a.r) * t,
        g: a.g + (b.g - a.g) * t,
        b: a.b + (b.b - a.b) * t,
        a: a.a + (b.a - a.a) * t,
    }
    .into()
}

#[cfg(test)]
mod tests {
    use super::{EmojiKind, Range, break_units, emoji_spans, ring, unit_at, unit_starts};

    fn slices<'a>(s: &'a str, spans: &[(Range<usize>, EmojiKind)]) -> Vec<(&'a str, EmojiKind)> {
        spans.iter().map(|(r, k)| (&s[r.clone()], *k)).collect()
    }

    #[test]
    fn emoji_spans_cover_flags_zwj_keycaps_and_skin_tones() {
        let s = "GHG 🇨🇦 ok 👍🏽 ❤️ 1️⃣ 👩‍👩‍👧 🏴󠁧󠁢󠁳󠁣󠁴󠁿 🏳️‍🌈 ©";
        let spans = emoji_spans(s);
        assert_eq!(
            slices(s, &spans),
            vec![
                ("🇨🇦", EmojiKind::Flag),
                ("👍🏽", EmojiKind::Other),
                ("❤️", EmojiKind::Other),
                ("1️⃣", EmojiKind::Other),
                ("👩‍👩‍👧", EmojiKind::Other),
                ("🏴󠁧󠁢󠁳󠁣󠁴󠁿", EmojiKind::Flag),
                ("🏳️‍🌈", EmojiKind::Other),
            ]
        );
        assert!(emoji_spans("plain ascii").is_empty());
        assert!(emoji_spans("שלום مرحبا").is_empty());
    }

    #[test]
    fn units_keep_marks_and_emoji_with_their_base() {
        // "é" as e + U+0301, Hebrew with niqqud, and a ZWJ family: one unit each.
        let s = "e\u{301}x שָׁ👩‍👩‍👧";
        let starts = unit_starts(s, false);
        let units: Vec<&str> = starts
            .iter()
            .zip(starts.iter().skip(1).chain(std::iter::once(&s.len())))
            .map(|(&a, &b)| &s[a..b])
            .collect();
        assert_eq!(units, vec!["e\u{301}", "x", " ", "שָׁ", "👩‍👩‍👧"]);
        // Word units: words and emoji.
        let s = "يا سلام 🎉!";
        let starts = unit_starts(s, true);
        assert_eq!(starts.len(), 4, "{starts:?}");
        assert_eq!(unit_at(&starts, 0), 0);
        assert_eq!(unit_at(&starts, s.find('🎉').unwrap()), 2);
        // Arabic letters with their marks are units of their own (colours alternate per letter).
        let s = "بَّا";
        assert_eq!(unit_starts(s, false), vec![0, "بَّ".len()]);
    }

    #[test]
    fn break_units_split_words_and_ideographs() {
        let s = "Hello big world";
        let u: Vec<&str> = break_units(s, false).into_iter().map(|r| &s[r]).collect();
        assert_eq!(u, vec!["Hello ", "big ", "world"]);
        let s = "太棒了!";
        let u: Vec<&str> = break_units(s, true).into_iter().map(|r| &s[r]).collect();
        assert_eq!(u, vec!["太", "棒", "了!"]);
        let s = "مرحبا بالعالم";
        assert_eq!(break_units(s, false).len(), 2);
    }

    #[test]
    fn rings_are_snapped_and_unique() {
        let r = ring(3.0, 16, 1.0);
        assert!(r.len() >= 12);
        for (x, y) in &r {
            assert_eq!(x.fract(), 0.0);
            assert_eq!(y.fract(), 0.0);
        }
        let r2 = ring(3.0, 16, 2.0);
        for (x, y) in &r2 {
            assert_eq!((x * 2.0).fract(), 0.0);
            assert_eq!((y * 2.0).fract(), 0.0);
        }
    }
}
