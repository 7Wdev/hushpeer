//! `BidiParagraph`: plain text that contains right-to-left letters.
//!
//! GPUI wraps a line by walking its glyphs in order and assumes they advance left to right, so a
//! wrapped Hebrew or Arabic paragraph came out with broken lines and glyphs outside the bubble on
//! every platform (CoreText, cosmic-text, and DirectWrite once it was fixed to return visual
//! order). This element breaks lines itself, in logical order, and lets the platform lay out each
//! line on its own with the paragraph's direction. Lines of a right-to-left paragraph are aligned
//! to the right edge.
//!
//! It inherits the parent's text style (font, size, colour, line height) like GPUI's text
//! element, and honours `whitespace_nowrap`, `text_ellipsis` (truncation at the logical end, so
//! the ellipsis sits on the left of a right-to-left line) and `line_clamp`.

use crate::bidi;
use crate::fx_text::{EmojiFonts, EmojiKind, direction_mark, emoji_spans, trim_end, wrap_lines};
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
    layout: Rc<RefCell<Option<ParagraphLayout>>>,
}

#[derive(Clone)]
struct ParagraphLayout {
    lines: Vec<ShapedLine>,
    line_height: Pixels,
    width: Pixels,
    rtl: bool,
    align: TextAlign,
}

/// Runs for one line: the text style for letters, the emoji fonts (upright, normal weight) for
/// emoji sequences.
fn line_runs(text: &str, style: &TextStyle, emoji: &EmojiFonts) -> Vec<TextRun> {
    let base = style.to_run(0);
    let mut runs = Vec::new();
    let mut push = |len: usize, font: Font| {
        if len > 0 {
            runs.push(TextRun {
                len,
                font,
                ..base.clone()
            });
        }
    };
    let mut cursor = 0;
    for (range, kind) in emoji_spans(text) {
        push(range.start - cursor, base.font.clone());
        let family = match kind {
            EmojiKind::Flag if cfg!(target_os = "windows") || emoji.color.is_none() => {
                emoji.flag.clone()
            }
            _ => emoji.color.clone().unwrap_or_else(|| base.font.family.clone()),
        };
        push(
            range.len(),
            Font {
                family,
                features: FontFeatures::default(),
                fallbacks: None,
                weight: FontWeight::NORMAL,
                style: FontStyle::Normal,
            },
        );
        cursor = range.end;
    }
    push(text.len() - cursor, base.font.clone());
    runs
}

fn shape(
    text: &str,
    paragraph_rtl: bool,
    style: &TextStyle,
    emoji: &EmojiFonts,
    font_size: Pixels,
    window: &mut Window,
) -> ShapedLine {
    let mark = direction_mark(paragraph_rtl, text);
    let line: SharedString = if mark.is_empty() {
        SharedString::from(text.to_string())
    } else {
        SharedString::from(format!("{mark}{text}"))
    };
    let runs = line_runs(&line, style, emoji);
    window.text_system().shape_line(line, font_size, &runs, None)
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
    let rem = window.rem_size();
    let font_size = style.font_size.to_pixels(rem);
    let line_height = style.line_height_in_pixels(rem);
    let rtl = bidi::is_rtl_paragraph(text);
    let nowrap = style.white_space == WhiteSpace::Nowrap;
    let break_chars = text.chars().any(|c| {
        hushpeer_core::script_of(c).is_some_and(hushpeer_core::ScriptKind::breaks_between_characters)
    });

    let mut ranges = wrap_lines(text, if nowrap { None } else { max_width }, break_chars, |r| {
        shape(&text[r], rtl, style, emoji, font_size, window).width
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
        let mut line_text = text[range.clone()].replace('\n', " ");
        if ix == last
            && let (Some(ellipsis), Some(avail)) = (&ellipsis, max_width)
        {
            let full = shape(&line_text, rtl, style, emoji, font_size, window);
            if full.width > avail || (clamped && ix == last) {
                line_text = truncate_end(text, range, ellipsis, avail, |candidate| {
                    shape(candidate, rtl, style, emoji, font_size, window).width
                });
            }
        }
        lines.push(shape(&line_text, rtl, style, emoji, font_size, window));
    }
    let width = lines.iter().map(|l| l.width).fold(px(0.0), Pixels::max);
    ParagraphLayout {
        lines,
        line_height,
        width: max_width.map_or(width, |w| width.min(w)),
        rtl,
        align: style.text_align,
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
                let max_width = known.width.or(match available.width {
                    AvailableSpace::Definite(w) => Some(w),
                    _ => None,
                });
                let layout = compute_layout(&text, &style, &emoji, max_width, window);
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
        if self.layout.borrow().is_none() {
            let style = window.text_style();
            let layout =
                compute_layout(&self.text, &style, &self.emoji, Some(bounds.size.width), window);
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
        let box_width = bounds.size.width;
        for (ix, line) in layout.lines.iter().enumerate() {
            let free = (box_width - line.width).max(px(0.0));
            let x = match layout.align {
                TextAlign::Center => free / 2.0,
                TextAlign::Right => free,
                TextAlign::Left if layout.rtl => free,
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
