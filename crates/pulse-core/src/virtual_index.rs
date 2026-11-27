//! O(1) append, O(log N) prefix-sum viewport slicer for 100k+ message timelines.

use crate::arena::TextArena;
use crate::model::{ChainPos, CompactMessage, MsgKind};
use std::ops::Range;

#[derive(Clone, Debug, PartialEq)]
pub struct VisibleSlice {
    pub range: Range<usize>,
    pub top_spacer_px: f32,
    pub bottom_spacer_px: f32,
    pub total_height_px: f32,
}

#[derive(Clone, Debug, Default)]
pub struct PrefixHeightIndex {
    heights: Vec<u16>,
    /// Length is `heights.len() + 1`, with `prefix_y[0] == 0`.
    prefix_y: Vec<u32>,
    width_bucket: u16,
}

impl PrefixHeightIndex {
    pub fn len(&self) -> usize {
        self.heights.len()
    }

    pub fn is_empty(&self) -> bool {
        self.heights.is_empty()
    }

    pub fn total_height_px(&self) -> f32 {
        self.prefix_y.last().copied().unwrap_or(0) as f32
    }

    #[inline]
    pub fn row_height_px(&self, idx: usize) -> f32 {
        self.heights.get(idx).copied().unwrap_or(0) as f32
    }

    #[inline]
    pub fn offset_for_message(&self, idx: usize) -> f32 {
        self.prefix_y.get(idx).copied().unwrap_or(0) as f32
    }

    pub fn heap_bytes(&self) -> usize {
        self.heights.capacity() * std::mem::size_of::<u16>()
            + self.prefix_y.capacity() * std::mem::size_of::<u32>()
    }

    pub fn push_message(
        &mut self,
        msg: &CompactMessage,
        text: &str,
        is_group: bool,
        show_date_pill: bool,
        has_reactions: bool,
        wrap_width_px: f32,
    ) {
        if self.prefix_y.is_empty() {
            self.prefix_y.push(0);
        }
        let h = estimate_row_height(msg, text, is_group, show_date_pill, has_reactions, wrap_width_px);
        let prev_end = *self.prefix_y.last().unwrap_or(&0);
        self.heights.push(h);
        self.prefix_y.push(prev_end.saturating_add(h as u32));
        self.width_bucket = width_bucket(wrap_width_px);
    }

    pub fn update_last(
        &mut self,
        msg: &CompactMessage,
        text: &str,
        is_group: bool,
        show_date_pill: bool,
        has_reactions: bool,
        wrap_width_px: f32,
    ) {
        if let Some(last_h) = self.heights.last_mut() {
            let new_h =
                estimate_row_height(msg, text, is_group, show_date_pill, has_reactions, wrap_width_px);
            *last_h = new_h;
            let len = self.heights.len();
            let base = self.prefix_y[len - 1];
            self.prefix_y[len] = base.saturating_add(new_h as u32);
        }
    }

    pub fn ensure_width(
        &mut self,
        messages: &[CompactMessage],
        arena: &TextArena,
        is_group: bool,
        wrap_width_px: f32,
    ) {
        let bucket = width_bucket(wrap_width_px);
        if self.heights.len() == messages.len() && self.width_bucket == bucket {
            return;
        }
        self.rebuild(messages, arena, is_group, wrap_width_px);
    }

    pub fn rebuild(
        &mut self,
        messages: &[CompactMessage],
        arena: &TextArena,
        is_group: bool,
        wrap_width_px: f32,
    ) {
        self.heights.clear();
        self.prefix_y.clear();
        self.heights.reserve(messages.len());
        self.prefix_y.reserve(messages.len() + 1);
        self.prefix_y.push(0);
        self.width_bucket = width_bucket(wrap_width_px);

        let mut acc = 0u32;
        let mut prev_day = u32::MAX;
        for msg in messages {
            let day = date_day_bucket(msg.timestamp_sec);
            let show_date = day != prev_day;
            prev_day = day;
            let text = arena.get(msg.text_span());
            let h = estimate_row_height(
                msg,
                text,
                is_group,
                show_date,
                msg.has_reactions(),
                wrap_width_px,
            );
            self.heights.push(h);
            acc = acc.saturating_add(h as u32);
            self.prefix_y.push(acc);
        }
    }

    /// Returns the `[start..end)` range of rows intersecting `[scroll_top, scroll_top + viewport_h]`,
    /// padded by `overscan` rows on each side, plus top/bottom spacer heights in `O(log N)`.
    pub fn visible_range(
        &self,
        scroll_top: f32,
        viewport_h: f32,
        overscan: usize,
    ) -> VisibleSlice {
        let count = self.heights.len();
        if count == 0 {
            return VisibleSlice {
                range: 0..0,
                top_spacer_px: 0.0,
                bottom_spacer_px: 0.0,
                total_height_px: 0.0,
            };
        }
        let total = self.prefix_y[count] as f32;
        let top = scroll_top.max(0.0);
        let bottom = (top + viewport_h.max(64.0)).min(total);

        // First row whose bottom edge > top
        let first_visible = self.prefix_y[1..]
            .partition_point(|&end_y| (end_y as f32) <= top)
            .min(count.saturating_sub(1));

        // First row whose top edge >= bottom
        let after_visible = self.prefix_y[..count]
            .partition_point(|&start_y| (start_y as f32) < bottom)
            .max(first_visible + 1)
            .min(count);

        let start = first_visible.saturating_sub(overscan);
        let end = (after_visible + overscan).min(count);

        let top_spacer_px = self.prefix_y[start] as f32;
        let bottom_spacer_px = (self.prefix_y[count] - self.prefix_y[end]) as f32;

        VisibleSlice {
            range: start..end,
            top_spacer_px,
            bottom_spacer_px,
            total_height_px: total,
        }
    }
}

#[inline]
pub const fn date_day_bucket(timestamp_sec: u32) -> u32 {
    timestamp_sec / 86_400
}

#[inline]
fn width_bucket(wrap_width_px: f32) -> u16 {
    let clamped = wrap_width_px.clamp(180.0, 1400.0);
    ((clamped / 16.0).round() as u16).max(12)
}

pub fn estimate_row_height(
    msg: &CompactMessage,
    text: &str,
    is_group: bool,
    show_date_pill: bool,
    has_reactions: bool,
    wrap_width_px: f32,
) -> u16 {
    let mut h: f32 = 0.0;
    if show_date_pill {
        h += 34.0;
    }

    match msg.kind() {
        MsgKind::FunkySlant | MsgKind::FunkyExtrude | MsgKind::FunkyWave => {
            h += 74.0;
            if is_group && !msg.is_outgoing() {
                h += 18.0;
            }
            if msg.reply_to_id().is_some() {
                h += 38.0;
            }
            if has_reactions {
                h += 28.0;
            }
            h += 10.0;
            return h.ceil() as u16;
        }
        MsgKind::SystemEvent => {
            return (h + 34.0).ceil() as u16;
        }
        MsgKind::MediaAttachment => {
            return (h + 186.0).ceil() as u16;
        }
        MsgKind::VoiceNote => {
            return (h + 78.0).ceil() as u16;
        }
        MsgKind::Regular | MsgKind::CodeSnippet => {}
    }

    let max_bubble_w = (wrap_width_px * 0.72).clamp(180.0, 520.0) - 28.0;
    let avg_char_w = if msg.kind() == MsgKind::CodeSnippet {
        7.8
    } else {
        7.2
    };
    let chars_per_line = (max_bubble_w / avg_char_w).floor().max(16.0) as usize;

    let mut lines = 0usize;
    for raw_line in text.split('\n') {
        let char_count = raw_line.chars().count().max(1);
        lines += (char_count + chars_per_line - 1) / chars_per_line;
    }
    let lines = lines.max(1);

    // Bubble vertical padding + line height (20px) + meta/timestamp inside or under
    let text_h = (lines as f32) * 20.0 + 18.0;
    h += text_h;

    if msg.kind() == MsgKind::CodeSnippet {
        h += 16.0;
    }
    if msg.reply_to_id().is_some() {
        h += 42.0;
    }
    if is_group && !msg.is_outgoing() && matches!(msg.chain(), ChainPos::Single | ChainPos::First) {
        h += 20.0;
    }
    if has_reactions {
        h += 28.0;
    }

    // M3 Expressive chained bubble gap: 3px inside chain, 10px at chain end
    let gap = match msg.chain() {
        ChainPos::First | ChainPos::Middle => 3.0,
        ChainPos::Single | ChainPos::Last => 10.0,
    };
    (h + gap).ceil().clamp(32.0, u16::MAX as f32) as u16
}
