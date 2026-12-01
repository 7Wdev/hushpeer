//! `BidiParagraph`: plain text that contains right-to-left letters.
//!
//! GPUI wraps a line by walking its glyphs in order and assumes they advance left to right, so a
//! wrapped Hebrew or Arabic paragraph came out with broken lines and glyphs outside the bubble on
//! every platform (CoreText, cosmic-text, and DirectWrite once it was fixed to return visual
//! order). This element breaks lines itself, in logical order, and lets the platform lay out each
//! line on its own with its paragraph's intended direction (`bidi::paragraph_directions`) and
//! isolates around embedded phrases, numbers and links. Lines of a right-to-left paragraph are
//! aligned to the right edge.
//!
//! It inherits the parent's text style (font, size, colour, line height) like GPUI's text
//! element, and honours `whitespace_nowrap`, `text_ellipsis` (truncation at the logical end, so
//! the ellipsis sits on the left of a right-to-left line) and `line_clamp`.

use crate::bidi;
use crate::fx_text::{
    DisplayLine, EmojiFonts, font_overrides, runs_with_overrides, trim_end, wrap_lines,
};
use gpui::{prelude::*, *};
use std::cell::RefCell;
use std::ops::Range;
use std::rc::Rc;

/// Creates the element. `text` is in logical order.
pub fn bidi_paragraph(text: SharedString, emoji: EmojiFonts) -> BidiParagraph {
    BidiParagraph {
        text,
        emoji,
        layout: Rc::new(RefCell::new(None)),
    }
}

pub struct BidiParagraph {
    text: SharedString,
    emoji: EmojiFonts,
    layout: Rc<RefCell<Option<Rc<ParagraphLayout>>>>,
}

#[derive(Clone)]
struct ParagraphLayout {
    /// Each line with its paragraph's direction.
    lines: Vec<(ShapedLine, bool)>,
    line_height: Pixels,
    width: Pixels,
    align: TextAlign,
    /// The width the lines were broken for (`None`: unbounded).
    max_width: Option<Pixels>,
}

thread_local! {
    /// Layouts of recent paragraphs, so a scrolling timeline does not break and shape the same
    /// messages again every frame.
    static PARAGRAPH_CACHE: RefCell<crate::layout_cache::LayoutCache<Rc<ParagraphLayout>>> =
        RefCell::new(crate::layout_cache::LayoutCache::new(2048));
}

/// The layout of `text` at `max_width`, from the cache when the same paragraph was laid out with
/// the same style, width and conversation direction before.
fn cached_layout(
    text: &str,
    style: &TextStyle,
    emoji: &EmojiFonts,
    max_width: Option<Pixels>,
    window: &mut Window,
) -> Rc<ParagraphLayout> {
    use crate::layout_cache::{hash_f32, hash_width, hasher};
    use std::hash::{Hash, Hasher};
    let rem = window.rem_size();
    let mut h = hasher();
    text.hash(&mut h);
    style.font().hash(&mut h);
    hash_f32(&mut h, f32::from(style.font_size.to_pixels(rem)));
    hash_f32(&mut h, f32::from(style.line_height_in_pixels(rem)));
    for c in [style.color.h, style.color.s, style.color.l, style.color.a] {
        hash_f32(&mut h, c);
    }
    (style.white_space == WhiteSpace::Nowrap).hash(&mut h);
    style.line_clamp.hash(&mut h);
    format!("{:?}{:?}{:?}{:?}", style.text_overflow, style.text_align, style.underline, style.strikethrough)
        .hash(&mut h);
    emoji.flag.hash(&mut h);
    emoji.color.hash(&mut h);
    bidi::context_fingerprint(text).hash(&mut h);
    hash_width(&mut h, max_width.map(f32::from));
    let key = h.finish();
    if let Some(layout) = PARAGRAPH_CACHE.with(|c| c.borrow_mut().get(key)) {
        return layout;
    }
    let layout = Rc::new(compute_layout(text, style, emoji, max_width, window));
    PARAGRAPH_CACHE.with(|c| c.borrow_mut().insert(key, layout.clone()));
    layout
}

/// Runs for one line: the text style for letters, the emoji and diacritics fonts where needed.
fn line_runs(text: &str, style: &TextStyle, emoji: &EmojiFonts) -> Vec<TextRun> {
    let base = style.to_run(0);
    let overrides = font_overrides(text, &base.font.family, emoji, false);
    runs_with_overrides(text.len(), &base, overrides)
}

fn shape(
    text: &str,
    paragraph_rtl: bool,
    style: &TextStyle,
    emoji: &EmojiFonts,
    font_size: Pixels,
    window: &mut Window,
) -> ShapedLine {
    shape_display(DisplayLine::new(text, paragraph_rtl), style, emoji, font_size, window)
}

/// Shapes the line `range` of `text`, so an isolate a wrap splits stays one on both lines.
fn shape_in(
    text: &str,
    range: Range<usize>,
    paragraph_rtl: bool,
    style: &TextStyle,
    emoji: &EmojiFonts,
    font_size: Pixels,
    window: &mut Window,
) -> ShapedLine {
    shape_display(DisplayLine::new_in(text, range, paragraph_rtl, &[]), style, emoji, font_size, window)
}

fn shape_display(display: DisplayLine, style: &TextStyle, emoji: &EmojiFonts, font_size: Pixels, window: &mut Window) -> ShapedLine {
    let runs = line_runs(&display.text, style, emoji);
    window.text_system().shape_line(display.text, font_size, &runs, None)
}

/// Longest prefix of `range` that fits in `avail` with `ellipsis` appended, cut between clusters.
fn truncate_end(
    text: &str,
    range: Range<usize>,
    ellipsis: &str,
    avail: Pixels,
    mut width_of: impl FnMut(&str) -> Pixels,
) -> String {
    let slice = &text[range];
    let mut cuts: Vec<usize> = slice
        .char_indices()
        .filter(|&(_, c)| !crate::fx_text::is_cluster_extender(c))
        .map(|(b, _)| b)
        .collect();
    cuts.push(slice.len());
    let candidate = |n: usize| format!("{}{ellipsis}", slice[..cuts[n]].trim_end());
    let (mut lo, mut hi) = (0usize, cuts.len() - 1);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        if width_of(&candidate(mid)) <= avail {
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    candidate(lo)
}

fn compute_layout(
    text: &str,
    style: &TextStyle,
    emoji: &EmojiFonts,
    max_width: Option<Pixels>,
    window: &mut Window,
) -> ParagraphLayout {
    let _span = crate::perf_spans::span("bidi paragraph layout");
    let rem = window.rem_size();
    let font_size = style.font_size.to_pixels(rem);
    let line_height = style.line_height_in_pixels(rem);
    // Each paragraph's intended direction (matrix language and conversation, not just the
    // first letter).
    let directions = bidi::paragraph_directions(text);
    let paragraph_starts: Vec<usize> = std::iter::once(0)
        .chain(text.match_indices('\n').map(|(b, _)| b + 1))
        .collect();
    let direction_at = |offset: usize| {
        let ix = paragraph_starts.partition_point(|&s| s <= offset).saturating_sub(1);
        directions.get(ix).copied().unwrap_or(false)
    };
    let nowrap = style.white_space == WhiteSpace::Nowrap;
    let break_chars = text.chars().any(|c| {
        hushpeer_core::script_of(c).is_some_and(hushpeer_core::ScriptKind::breaks_between_characters)
    });

    let mut ranges = wrap_lines(text, if nowrap { None } else { max_width }, break_chars, |r| {
        let rtl = direction_at(r.start);
        shape_in(text, r, rtl, style, emoji, font_size, window).width
    });
    if nowrap {
        // One line; newlines are shown as spaces.
        ranges = vec![0..text.len()];
    }
    let mut clamped = false;
    if let Some(max_lines) = style.line_clamp
        && ranges.len() > max_lines
    {
        ranges.truncate(max_lines.max(1));
        clamped = true;
    }

    let ellipsis = match &style.text_overflow {
        Some(TextOverflow::Truncate(s) | TextOverflow::TruncateStart(s) | TextOverflow::TruncateMiddle(s)) => {
            Some(s.clone())
        }
        None => clamped.then(|| SharedString::from("…")),
    };
    let last = ranges.len().saturating_sub(1);
    let mut lines = Vec::with_capacity(ranges.len());
    for (ix, range) in ranges.into_iter().enumerate() {
        let range = trim_end(text, range);
        let rtl = if nowrap { directions.first().copied().unwrap_or(false) } else { direction_at(range.start) };
        let has_newline = text[range.clone()].contains('\n');
        let mut line_text = text[range.clone()].replace('\n', " ");
        let mut truncated = false;
        if ix == last
            && let (Some(ellipsis), Some(avail)) = (&ellipsis, max_width)
        {
            let full = shape(&line_text, rtl, style, emoji, font_size, window);
            if full.width > avail || (clamped && ix == last) {
                line_text = truncate_end(text, range.clone(), ellipsis, avail, |candidate| {
                    shape(candidate, rtl, style, emoji, font_size, window).width
                });
                truncated = true;
            }
        }
        let shaped = if truncated || has_newline {
            shape(&line_text, rtl, style, emoji, font_size, window)
        } else {
            shape_in(text, range, rtl, style, emoji, font_size, window)
        };
        lines.push((shaped, rtl));
    }
    let width = lines.iter().map(|(l, _)| l.width).fold(px(0.0), Pixels::max);
    ParagraphLayout {
        lines,
        line_height,
        width: max_width.map_or(width, |w| width.min(w)),
        align: style.text_align,
        max_width,
    }
}

impl Element for BidiParagraph {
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
        let style = window.text_style();
        let text = self.text.clone();
        let emoji = self.emoji.clone();
        let state = self.layout.clone();
        let layout_id = window.request_measured_layout(
            Style::default(),
            move |known, available, window, _cx| {
                // Min-content is the widest unbreakable piece: break as narrowly as possible
                // (long words split between letters), so a parent never sizes a bubble wider
                // than its room.
                let max_width = known.width.or(match available.width {
                    AvailableSpace::Definite(w) => Some(w),
                    AvailableSpace::MinContent => Some(px(0.0)),
                    AvailableSpace::MaxContent => None,
                });
                let layout = cached_layout(&text, &style, &emoji, max_width, window);
                let size = size(layout.width, layout.line_height * layout.lines.len().max(1) as f32);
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
        // The last measurement may have been for another width (min-content, say): lay out
        // again for the final width unless the stored lines already fit it.
        let stale = match &*self.layout.borrow() {
            None => true,
            Some(l) => match l.max_width {
                Some(w) => (w - bounds.size.width).abs() > px(0.5),
                None => l.width > bounds.size.width + px(0.5),
            },
        };
        if stale {
            let style = window.text_style();
            let layout = cached_layout(&self.text, &style, &self.emoji, Some(bounds.size.width), window);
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
        let _span = crate::perf_spans::span("bidi paragraph paint");
        let Some(layout) = self.layout.borrow().clone() else {
            return;
        };
        let box_width = bounds.size.width;
        for (ix, (line, rtl)) in layout.lines.iter().enumerate() {
            let free = (box_width - line.width).max(px(0.0));
            let x = match layout.align {
                TextAlign::Center => free / 2.0,
                TextAlign::Right => free,
                TextAlign::Left if *rtl => free,
                TextAlign::Left => px(0.0),
            };
            let origin = bounds.origin + point(x, layout.line_height * ix as f32);
            let _ = line.paint(origin, layout.line_height, TextAlign::Left, None, window, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::truncate_end;
    use gpui::px;

    #[test]
    fn truncation_keeps_whole_clusters_and_appends_the_ellipsis() {
        // Width = number of chars, so "…" counts as one.
        let width = |s: &str| px(s.chars().count() as f32);
        let text = "שָׁלוֹם עולם";
        // "שָׁ…" is four chars wide; the points of ש are never cut off it.
        assert_eq!(truncate_end(text, 0..text.len(), "…", px(4.0), width), "שָׁ…");
        assert_eq!(truncate_end(text, 0..text.len(), "…", px(3.0), width), "…");
        let out = truncate_end("hello world", 0..11, "…", px(100.0), width);
        assert_eq!(out, "hello world…");
    }
}
