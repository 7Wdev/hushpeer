//! `SmartInput`: the message composer's text editor.
//!
//! - **Grows with the text.** One line when empty; it grows line by line up to `max_lines`, then
//!   scrolls, with a scrollbar.
//! - **Writes the way the message will look.** Lines are broken and laid out exactly as in the
//!   chat bubble (`paragraph::BidiParagraph`): each paragraph takes the direction the writer
//!   means (`bidi`: matrix language and the conversation's recent direction, not the first
//!   letter), right-to-left paragraphs are right-aligned, and embedded phrases, numbers and links
//!   are isolated so they never scramble while typing.
//! - **Bidi-aware caret.** The caret sits at the visual edge of the character it belongs to;
//!   Left and Right follow the direction of the text under the caret; Up and Down keep the
//!   horizontal position; clicks and drags hit-test glyph by glyph.
//! - **Diacritics.** Arrow keys and Delete treat a letter with its marks as one unit; Backspace
//!   removes one mark at a time, so a vowel can be corrected without retyping the letter. Words
//!   with rare marks are drawn in a mark-complete font (`fx_text::font_overrides`).
//! - IME composition (underlined), clipboard, undo/redo, word movement, select all.
//!
//! The stored text never contains display controls: isolates and direction marks exist only in
//! the shaped lines.

use crate::bidi;
use crate::fx_text::{
    DisplayLine, EmojiFonts, emoji_spans, font_overrides, runs_with_overrides,
    wrap_lines,
};
use hushpeer_core::bidi_caret::{Edited, Erase, Session, erase};
use hushpeer_core::edit_units::{backspace_start, graphemes, is_symbol_gesture, next_cluster, previous_cluster};
use crate::scrollbar::PrecisionScrollbar;
use gpui::{prelude::*, *};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::components::{ButtonSize, IconButton, IconButtonVariant, SearchField, TextField};
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::theme::color;
use std::cell::{Cell, RefCell};
use std::ops::Range;
use std::rc::Rc;
use std::time::{Duration, Instant};

actions!(
    smart_input,
    [
        Backspace,
        Delete,
        DeleteWordLeft,
        DeleteWordRight,
        Left,
        Right,
        Up,
        Down,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        SelectAll,
        Home,
        End,
        SelectHome,
        SelectEnd,
        Paste,
        Cut,
        Copy,
        Undo,
        Redo,
        Enter,
        NewLine,
        ShowCharacterPalette,
        ToggleDirection,
    ]
);

const KEY_CONTEXT: &str = "SmartInput";

/// The direction of the current keyboard layout, when the platform names one we know.
fn keyboard_direction(cx: &App) -> Option<bool> {
    let layout = cx.keyboard_layout();
    bidi::keyboard_rtl(layout.id(), layout.name())
}

/// Registers the editor's key bindings. Call once at startup.
pub fn bind_keys(cx: &mut App) {
    let ctx = Some(KEY_CONTEXT);
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, ctx),
        KeyBinding::new("shift-backspace", Backspace, ctx),
        KeyBinding::new("delete", Delete, ctx),
        KeyBinding::new("left", Left, ctx),
        KeyBinding::new("right", Right, ctx),
        KeyBinding::new("up", Up, ctx),
        KeyBinding::new("down", Down, ctx),
        KeyBinding::new("shift-left", SelectLeft, ctx),
        KeyBinding::new("shift-right", SelectRight, ctx),
        KeyBinding::new("shift-up", SelectUp, ctx),
        KeyBinding::new("shift-down", SelectDown, ctx),
        KeyBinding::new("home", Home, ctx),
        KeyBinding::new("end", End, ctx),
        KeyBinding::new("shift-home", SelectHome, ctx),
        KeyBinding::new("shift-end", SelectEnd, ctx),
        KeyBinding::new("enter", Enter, ctx),
        KeyBinding::new("shift-enter", NewLine, ctx),
    ]);
    // Turns what is being written to the other direction, and back to automatic.
    let toggle = if cfg!(target_os = "macos") { "cmd-shift-d" } else { "ctrl-shift-d" };
    cx.bind_keys([KeyBinding::new(toggle, ToggleDirection, ctx)]);
    if cfg!(target_os = "macos") {
        cx.bind_keys([
            KeyBinding::new("cmd-a", SelectAll, ctx),
            KeyBinding::new("cmd-c", Copy, ctx),
            KeyBinding::new("cmd-x", Cut, ctx),
            KeyBinding::new("cmd-v", Paste, ctx),
            KeyBinding::new("cmd-z", Undo, ctx),
            KeyBinding::new("cmd-shift-z", Redo, ctx),
            KeyBinding::new("alt-left", WordLeft, ctx),
            KeyBinding::new("alt-right", WordRight, ctx),
            KeyBinding::new("alt-shift-left", SelectWordLeft, ctx),
            KeyBinding::new("alt-shift-right", SelectWordRight, ctx),
            KeyBinding::new("alt-backspace", DeleteWordLeft, ctx),
            KeyBinding::new("alt-delete", DeleteWordRight, ctx),
            KeyBinding::new("cmd-left", Home, ctx),
            KeyBinding::new("cmd-right", End, ctx),
            KeyBinding::new("alt-enter", NewLine, ctx),
            KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, ctx),
        ]);
    } else {
        cx.bind_keys([
            KeyBinding::new("ctrl-a", SelectAll, ctx),
            KeyBinding::new("ctrl-c", Copy, ctx),
            KeyBinding::new("ctrl-insert", Copy, ctx),
            KeyBinding::new("ctrl-x", Cut, ctx),
            KeyBinding::new("shift-delete", Cut, ctx),
            KeyBinding::new("ctrl-v", Paste, ctx),
            KeyBinding::new("shift-insert", Paste, ctx),
            KeyBinding::new("ctrl-z", Undo, ctx),
            KeyBinding::new("ctrl-shift-z", Redo, ctx),
            KeyBinding::new("ctrl-y", Redo, ctx),
            KeyBinding::new("ctrl-left", WordLeft, ctx),
            KeyBinding::new("ctrl-right", WordRight, ctx),
            KeyBinding::new("ctrl-shift-left", SelectWordLeft, ctx),
            KeyBinding::new("ctrl-shift-right", SelectWordRight, ctx),
            KeyBinding::new("ctrl-backspace", DeleteWordLeft, ctx),
            KeyBinding::new("ctrl-delete", DeleteWordRight, ctx),
            KeyBinding::new("ctrl-enter", NewLine, ctx),
        ]);
    }
}

/// Events for the owner of the editor.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SmartInputEvent {
    /// The text changed.
    Change,
    /// Enter was pressed (Shift+Enter inserts a new line instead).
    PressEnter,
    /// The line count, or a line count from [`SmartInput::set_width_probes`], changed at the
    /// last layout: whatever sizes itself around the editor should render again.
    Reflow,
}

#[derive(Clone)]
struct Snapshot {
    content: String,
    selection: Range<usize>,
    reversed: bool,
    affinity: Affinity,
    aim: Aim,
    session: Option<Session>,
    forced_direction: Option<bool>,
    shown_directions: Vec<bool>,
    islands: Vec<bidi::Island>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum EditKind {
    Typing,
    Deleting,
    Other,
}

/// Which character the caret belongs to. One offset has two places on screen where runs of
/// different directions meet (and at a soft line wrap): the caret stands next to the
/// character it belongs to, so it always shows where the last typed or deleted character was,
/// or where the user clicked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Affinity {
    /// The character before the caret (the one Backspace removes next).
    Before,
    /// The character after the caret (the one Delete removes next).
    After,
    /// As `Before`, right after typing or deleting: spaces and punctuation just typed after a
    /// word stay with that word's run, so the caret stays where the next letter of the run
    /// appears instead of jumping to where the paragraph's direction puts a trailing space.
    Typed,
}

impl Affinity {
    /// `Typed` belongs to the character before, as `Before` does.
    fn before(self) -> bool {
        self != Affinity::After
    }
}

/// Where a caret is drawn: an offset, and the character it is drawn against.
type DrawnCaret = (usize, Affinity);

/// What the caret stands for (`hushpeer_core::bidi_caret`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Aim {
    /// The gap on screen the person pointed at (a click, the arrow keys): what is typed appears
    /// there, wherever in the text that puts it.
    Gap,
    /// The place in the text the person is writing on from (after typing, Home, End): the caret
    /// is drawn where the next letter of the language being typed will appear.
    Flow,
    /// The place in the text where something was just deleted, or that an input method set: the
    /// caret is drawn against the character it belongs to, the one Backspace or Delete removes
    /// next.
    Still,
}

/// One glyph cluster of a laid-out line, for caret placement and hit testing.
#[derive(Clone, Debug)]
struct CaretGlyph {
    /// Byte range in the content.
    start: usize,
    end: usize,
    /// Left edge and width, relative to the line's left edge.
    x: Pixels,
    width: Pixels,
    rtl: bool,
}

#[derive(Clone)]
struct InputLine {
    /// Byte range in the content (no newline).
    range: Range<usize>,
    shaped: ShapedLine,
    rtl: bool,
    /// Alignment offset inside the editor.
    x: Pixels,
    /// Glyph clusters, left to right.
    glyphs: Vec<CaretGlyph>,
}

#[derive(Clone)]
struct InputLayout {
    content: String,
    lines: Vec<InputLine>,
    line_height: Pixels,
    width: Pixels,
    /// Window position of the editor's top-left corner (set at paint).
    origin: Point<Pixels>,
    placeholder: bool,
    /// Line counts at `width` plus each of `SmartInput::width_probes`.
    probe_lines: Vec<usize>,
}

/// `text` with its line breaks as spaces, without one at its end.
fn one_line(text: &str) -> String {
    text.trim_end_matches(['\n', '\r']).replace("\r\n", " ").replace(['\n', '\r'], " ")
}

type LayoutMemo = Rc<RefCell<Option<(u64, InputLayout)>>>;

pub struct SmartInput {
    focus_handle: FocusHandle,
    /// One line that scrolls sideways, in the text style around it (a search box, a name),
    /// instead of the composer's lines.
    single_line: bool,
    /// How far the single line is moved sideways to keep the caret in view.
    slide: Pixels,
    /// What a screen reader calls the editor (its placeholder when this is empty).
    label: SharedString,
    content: String,
    placeholder: SharedString,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    // Range in the undo snapshot from immediately before IME composition began.
    composition_origin: Option<(Range<usize>, Option<bool>)>,
    is_selecting: bool,
    /// The word a double click selected: dragging on selects whole words from it.
    selected_word: Option<Range<usize>>,
    undo_stack: Vec<Snapshot>,
    redo_stack: Vec<Snapshot>,
    last_edit: Option<(Instant, EditKind)>,
    layout: Option<Rc<InputLayout>>,
    /// The last layout and the hash of everything it was made from.
    layout_memo: LayoutMemo,
    scroll: ScrollHandle,
    max_lines: usize,
    /// Which character the caret belongs to (see [`Affinity`]).
    affinity: Affinity,
    /// What the caret stands for (see [`Aim`]).
    aim: Aim,
    /// What is being typed into the gap the person pointed at, until the caret moves (`hushpeer_core::bidi_caret::Session`).
    session: Option<Session>,
    /// While characters are deleted at a gap, the side of it Backspace removes from (`true`: the
    /// right), until the caret moves or something is typed.
    erasing: Option<bool>,
    /// The last answer of [`SmartInput::flowing_caret`], and what it was found for.
    flowing: Cell<Option<(u64, Option<DrawnCaret>)>>,
    /// Extra widths (relative to the editor's current width) at which the line count is also
    /// measured, so the composer can choose a layout that changes the editor's width.
    width_probes: Vec<Pixels>,
    preferred_x: Option<Pixels>,
    scroll_to_cursor: bool,
    emoji: EmojiFonts,
    /// The direction the person set by hand ([`ToggleDirection`]), until the text is cleared.
    forced_direction: Option<bool>,
    /// The direction each paragraph is shown in: the model's, held steady while the paragraph is
    /// written (`bidi::composer_directions`).
    shown_directions: Vec<bool>,
    /// Phrases with something of the other direction typed inside them
    /// (`hushpeer_core::bidi_islands`), in `content`.
    islands: Vec<bidi::Island>,
    /// The direction of the language being typed: that of the last letter typed, or of the
    /// keyboard layout after a switch (before a letter is typed with it). Numbers typed follow
    /// it (`bidi_islands::typed_number_island`).
    typing_rtl: Option<bool>,
    /// The direction of the keyboard's language, where the platform tells it.
    keyboard_rtl: Option<bool>,
    _keyboard_watch: Subscription,
}

impl EventEmitter<SmartInputEvent> for SmartInput {}

impl Focusable for SmartInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

impl SmartInput {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            single_line: false,
            slide: px(0.0),
            label: "".into(),
            layout_memo: Rc::new(RefCell::new(None)),
            content: String::new(),
            placeholder: "".into(),
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            composition_origin: None,
            is_selecting: false,
            selected_word: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            last_edit: None,
            layout: None,
            scroll: ScrollHandle::new(),
            max_lines: 6,
            affinity: Affinity::Before,
            aim: Aim::Flow,
            session: None,
            erasing: None,
            flowing: Cell::new(None),
            width_probes: Vec::new(),
            preferred_x: None,
            scroll_to_cursor: false,
            emoji: EmojiFonts {
                flag: crate::flag_font_family(),
                color: crate::color_emoji_font_family(),
            },
            forced_direction: None,
            shown_directions: Vec::new(),
            islands: Vec::new(),
            typing_rtl: keyboard_direction(cx),
            keyboard_rtl: keyboard_direction(cx),
            _keyboard_watch: {
                let this = cx.entity().downgrade();
                cx.on_keyboard_layout_change(move |cx| {
                    let rtl = keyboard_direction(cx);
                    let _ = this.update(cx, |input, cx| {
                        input.keyboard_changed(rtl);
                        cx.notify();
                    });
                })
            },
        }
    }

    /// The person switched the keyboard to a language of direction `rtl` (`None`: not known).
    fn keyboard_changed(&mut self, rtl: Option<bool>) {
        self.keyboard_rtl = rtl;
        if rtl.is_none() {
            return;
        }
        self.typing_rtl = rtl;
        // The next letter is of the new language, wherever that one goes.
        if self.aim == Aim::Still {
            self.aim = Aim::Flow;
        }
        if let Some((_, original_language)) = &mut self.composition_origin {
            *original_language = rtl;
        }
    }

    pub fn placeholder(mut self, placeholder: impl Into<SharedString>) -> Self {
        self.placeholder = placeholder.into();
        self
    }

    /// Lines shown before the editor scrolls.
    pub fn max_lines(mut self, lines: usize) -> Self {
        self.max_lines = lines.max(1);
        self
    }

    /// An editor of one line, in the text style of the element it is put in.
    pub fn single_line(cx: &mut Context<Self>) -> Self {
        let mut input = Self::new(cx);
        input.single_line = true;
        input.max_lines = 1;
        input.focus_handle = input.focus_handle.tab_stop(true);
        input
    }

    /// What a screen reader calls the editor.
    pub fn set_label(&mut self, label: impl Into<SharedString>) {
        self.label = label.into();
    }

    /// The text, in logical order.
    pub fn value(&self) -> &str {
        &self.content
    }

    /// Number of laid-out lines at the last paint (1 when empty).
    pub fn line_count(&self) -> usize {
        self.layout.as_ref().map_or(1, |l| l.lines.len().max(1))
    }

    /// Changes the number of lines shown before the editor scrolls.
    pub fn set_max_lines(&mut self, lines: usize, cx: &mut Context<Self>) {
        let lines = lines.max(1);
        if lines != self.max_lines {
            self.max_lines = lines;
            self.scroll_to_cursor = true;
            cx.notify();
        }
    }

    /// Lines shown before the editor scrolls.
    pub fn visible_line_limit(&self) -> usize {
        self.max_lines
    }

    /// Asks the next layouts to also count lines at the editor's width plus each of `deltas`.
    pub fn set_width_probes(&mut self, deltas: Vec<Pixels>) {
        self.width_probes = deltas;
    }

    /// Line counts measured at the last paint for the widths set with [`Self::set_width_probes`]
    /// (in the same order), if that paint used the current probes.
    pub fn probe_lines(&self) -> Option<&[usize]> {
        let layout = self.layout.as_ref()?;
        (layout.probe_lines.len() == self.width_probes.len()).then_some(layout.probe_lines.as_slice())
    }

    /// True when the text is taller than `max_lines` and scrolls.
    pub fn is_scrolling(&self) -> bool {
        self.line_count() > self.max_lines
    }

    /// Scrolls the multiline text box smoothly from a mouse wheel or trackpad gesture.
    pub fn scroll_by_wheel(&mut self, delta: ScrollDelta, cx: &mut Context<Self>) {
        let max_scroll = f32::from(self.scroll.max_offset().y).max(0.0);
        if max_scroll <= 0.5 {
            return;
        }
        let step = match delta {
            ScrollDelta::Lines(d) => -d.y * 28.0,
            ScrollDelta::Pixels(d) => -f32::from(d.y),
        };
        if step.abs() < 0.01 {
            return;
        }
        let cur_y = (-f32::from(self.scroll.offset().y)).clamp(0.0, max_scroll);
        let next_y = (cur_y + step).clamp(0.0, max_scroll);
        self.scroll
            .set_offset(point(self.scroll.offset().x, px(-next_y)));
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
    }

    /// Replaces the whole text and puts the caret at its end.
    /// The direction the person set by hand, if any (see [`ToggleDirection`]).
    pub fn forced_direction(&self) -> Option<bool> {
        self.forced_direction
    }

    /// Sets (or, with `None`, clears) the direction set by hand.
    pub fn set_forced_direction(&mut self, forced: Option<bool>, cx: &mut Context<Self>) {
        if self.forced_direction != forced {
            self.forced_direction = forced;
            cx.notify();
        }
    }

    /// Phrases with an insertion of the other direction, in [`SmartInput::value`].
    pub fn islands(&self) -> &[bidi::Island] {
        &self.islands
    }

    /// Sets the islands of the current value (after [`SmartInput::set_value`], for editing a
    /// message that carried them).
    pub fn set_islands(&mut self, islands: Vec<bidi::Island>, cx: &mut Context<Self>) {
        self.islands = islands;
        cx.notify();
    }

    /// The direction of each paragraph as shown.
    pub fn directions(&self) -> Vec<bool> {
        if self.content.is_empty() && self.forced_direction.is_none() && self.typing_rtl.is_none() {
            // No keyboard says what is coming. The composer begins on the side the conversation
            // is written from; a box of its own, like a search, on the side of its placeholder.
            return vec![if self.single_line {
                self.placeholder.chars().find_map(bidi::strong_direction).unwrap_or(false)
            } else {
                bidi::conversation_prior() > 0.3
            }];
        }
        let shown: Vec<Option<bool>> = self.shown_directions.iter().copied().map(Some).collect();
        let caret = self.content.floor_char_boundary(self.cursor());
        let paragraph = self.content[..caret].matches('\n').count();
        self.directions_of(&self.content, self.forced_direction, &shown, paragraph)
    }

    /// The directions of the paragraphs of `text`, with the caret in number `paragraph`.
    fn directions_of(&self, text: &str, forced: Option<bool>, shown: &[Option<bool>], paragraph: usize) -> Vec<bool> {
        let next = self.typing_rtl.map(|rtl| bidi::NextLetter { paragraph, rtl, sure: self.keyboard_rtl.is_some() });
        if self.single_line {
            bidi::field_directions(text, forced, shown, next)
        } else {
            bidi::composer_directions(text, forced, shown, next)
        }
    }

    /// Settles the paragraphs' directions after an edit that starts in paragraph `edited`.
    fn settle_directions(&mut self, edited: usize) {
        let count = self.content.matches('\n').count() + 1;
        let kept = hushpeer_core::bidi_intent::directions_after_edit(&self.shown_directions, edited, count);
        self.shown_directions = self.directions_of(&self.content, None, &kept, edited);
    }

    pub fn set_value(&mut self, text: impl Into<String>, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.on_one_line(text.into());
        if text == self.content {
            return;
        }
        self.push_undo(EditKind::Other);
        self.content = text;
        // Another text: nothing was shown of it yet.
        self.shown_directions = self.directions_of(&self.content, None, &[], usize::MAX);
        self.islands.clear();
        self.selected_range = self.content.len()..self.content.len();
        self.selection_reversed = false;
        self.marked_range = None;
        self.preferred_x = None;
        self.affinity = Affinity::Before;
        self.aim = Aim::Flow;
        self.session = None;
        self.erasing = None;
        self.composition_origin = None;
        self.changed(window, cx);
    }

    /// Inserts `text` at the caret (replacing the selection).
    pub fn insert(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        let range = self.selected_range.clone();
        self.begin_session(&range);
        self.push_undo(EditKind::Other);
        let language = self.typing_rtl;
        self.replace(range, text, window, cx);
        self.typing_rtl = language.or(self.typing_rtl);
    }

    // -----------------------------------------------------------------------------------------
    // Editing primitives.
    // -----------------------------------------------------------------------------------------

    fn push_undo(&mut self, kind: EditKind) {
        let now = Instant::now();
        let grouped = matches!(
            self.last_edit,
            Some((t, k)) if k == kind && kind != EditKind::Other && now - t < Duration::from_millis(900)
        );
        if !grouped {
            self.undo_stack.push(Snapshot {
                content: self.content.clone(),
                selection: self.selected_range.clone(),
                reversed: self.selection_reversed,
                affinity: self.affinity,
                aim: self.aim,
                session: self.session.clone(),
                forced_direction: self.forced_direction,
                shown_directions: self.shown_directions.clone(),
                islands: self.islands.clone(),
            });
            if self.undo_stack.len() > 200 {
                self.undo_stack.remove(0);
            }
        }
        self.redo_stack.clear();
        self.last_edit = Some((now, kind));
    }

    /// Replaces `range` with `text`; returns where `text` begins (with a caret in a gap it can
    /// go in elsewhere than at `range`, see [`Aim::Gap`]).
    fn replace(&mut self, range: Range<usize>, text: &str, window: &mut Window, cx: &mut Context<Self>) -> usize {
        let start = self.apply_edit(range, text);
        self.changed(window, cx);
        start
    }

    /// `text` as this editor takes it: line breaks are spaces in one of a single line.
    fn on_one_line(&self, text: String) -> String {
        if self.single_line && text.contains(['\n', '\r']) { one_line(&text) } else { text }
    }

    /// Before `range` is replaced: when the caret is in a gap the person pointed at, what is
    /// typed from here on until the caret moves goes there. The gap is found on the layout they
    /// saw, so this comes before anything changes.
    ///
    /// What replaces a selection takes its place in the sentence, which in the other language
    /// can be on the other side of a neighbour on screen ("GPT-4 Turbo" with "Turbo" replaced by
    /// an Arabic word reads GPT-4 first); the rest stays where it was.
    fn begin_session(&mut self, range: &Range<usize>) {
        if self.session.as_ref().is_some_and(|session| session.holds(range) || session.starts_over(range)) {
            return;
        }
        self.session = None;
        if !range.is_empty() && *range == self.selected_range && self.marked_range.is_none() {
            let Some(layout) = self.layout.clone() else {
                return;
            };
            self.session = bidi::with_phrase_memory(|memory| {
                let line = self.caret_line(&layout, memory)?;
                let mut without = self.content.clone();
                without.replace_range(range.clone(), "");
                let mut islands = self.islands.clone();
                hushpeer_core::bidi_islands::follow_edit(&mut islands, &without, range.clone(), 0, line.rtl, memory);
                Session::over_selection(&line, range, islands)
            });
            return;
        }
        if !range.is_empty() || *range != self.selected_range || self.aim != Aim::Gap {
            return;
        }
        let Some(layout) = self.layout.clone() else {
            return;
        };
        self.session = bidi::with_phrase_memory(|memory| {
            Session::at_caret(&self.caret_line(&layout, memory)?, range.start, self.affinity.before())
        });
    }

    /// [`SmartInput::replace`] without telling anyone.
    fn apply_edit(&mut self, range: Range<usize>, text: &str) -> usize {
        let one_line;
        let text = if self.single_line && text.contains(['\n', '\r']) {
            one_line = self.on_one_line(text.to_string());
            &one_line
        } else {
            text
        };
        self.composition_origin = None;
        self.erasing = None;
        let range = self.clamp(range.start)..self.clamp(range.end);
        // The language being typed: a letter says it (else the keyboard's, or the last letter's).
        // What is pasted is placed by its own language, and [`SmartInput::paste`] takes this back.
        if let Some(rtl) = text.chars().rev().find_map(bidi::strong_direction) {
            self.typing_rtl = Some(rtl);
        }
        let paragraph = self.content[..range.start].matches('\n').count();
        self.marked_range = None;
        if text.is_empty() && range.is_empty() {
            // Nothing changes (a composition was cancelled): nor does what the caret stands for.
            self.selected_range = range.clone();
            return range.start;
        }
        self.begin_session(&range);
        self.preferred_x = None;
        self.selection_reversed = false;
        let over = !text.is_empty() && self.session.as_ref().is_some_and(|session| session.starts_over(&range));
        let edited = if over { range.start..range.start } else { range.clone() };
        if let Some(edited) = self.edit_in_session(&edited, paragraph, text) {
            let at = edited.caret - text.len();
            let pointed = edited.session.run().is_empty();
            let (caret, before) = if pointed { edited.session.caret() } else { (edited.caret, true) };
            self.content = edited.text;
            self.settle_directions(paragraph);
            self.islands = edited.islands;
            self.session = Some(edited.session);
            self.selected_range = caret..caret;
            (self.aim, self.affinity) = match (pointed, before) {
                // Nothing typed there (any more): the caret is back in the gap.
                (true, true) => (Aim::Gap, Affinity::Before),
                (true, false) => (Aim::Gap, Affinity::After),
                (false, _) => (Aim::Flow, Affinity::Typed),
            };
            return at;
        }
        let session = self.session.take().and_then(|session| session.follow(&range, text.len()));
        let at = range.start;
        if text.is_empty() {
            self.content.replace_range(range.clone(), "");
            self.settle_directions(paragraph);
            self.islands_follow(range, paragraph);
        } else {
            // Typing: islands for insertions into phrases, numbers in the language being typed,
            // and what is typed appearing where the caret is drawn
            // (`bidi_islands::islands_after_typing`). A selection is deleted first.
            let rtl_before = self.directions().get(paragraph).copied().unwrap_or(false);
            let caret_before = !range.is_empty() || self.affinity != Affinity::After;
            if !range.is_empty() {
                self.content.replace_range(range.clone(), "");
                self.islands_follow(range, paragraph);
            }
            let before = std::mem::take(&mut self.content);
            let mut after = before.clone();
            after.insert_str(at, text);
            self.content = after;
            self.settle_directions(paragraph);
            let rtl_after = self.directions().get(paragraph).copied().unwrap_or(rtl_before);
            let (content, islands, typing) = (&self.content, &self.islands, self.typing_rtl);
            let next = bidi::with_phrase_memory(|memory| {
                hushpeer_core::bidi_islands::islands_after_typing(
                    &before, content, islands, at, text, (rtl_before, rtl_after), typing, caret_before, memory,
                )
            });
            self.islands = next;
        }
        let caret = at + text.len();
        self.selected_range = caret..caret;
        // The caret stays with the text just typed, or with the character Backspace removes
        // next, wherever the bidi layout puts it.
        self.affinity = if caret == 0 { Affinity::After } else { Affinity::Typed };
        self.aim = if text.is_empty() { Aim::Still } else { Aim::Flow };
        // The line turned around under the session: it goes on when the line turns back.
        let shown = self.directions().get(paragraph).copied();
        self.session = session.filter(|session| shown.is_some_and(|rtl| rtl != session.rtl()));
        at
    }

    /// The islands after `removed` was deleted from paragraph number `paragraph` of the text.
    fn islands_follow(&mut self, removed: Range<usize>, paragraph: usize) {
        let rtl = self.directions().get(paragraph).copied().unwrap_or(false);
        let (islands, content) = (&mut self.islands, &self.content);
        bidi::with_phrase_memory(|memory| {
            hushpeer_core::bidi_islands::follow_edit(islands, content, removed, 0, rtl, memory);
        });
    }

    /// The edit of `range` in the session there is, when it is one of what was typed in it.
    fn edit_in_session(&self, range: &Range<usize>, paragraph: usize, text: &str) -> Option<Edited> {
        let session = self.session.as_ref()?;
        let shown: Vec<Option<bool>> = self.shown_directions.iter().copied().map(Some).collect();
        bidi::with_phrase_memory(|memory| {
            session.edit(&self.content, range.clone(), text, self.typing_rtl, memory, |after| {
                self.directions_of(after, self.forced_direction, &shown, paragraph).get(paragraph).copied().unwrap_or(false)
            })
        })
    }

    /// The displayed line the caret is on, when the layout is of the current text.
    fn caret_line<'a>(&'a self, layout: &InputLayout, memory: Option<&'a bidi::PhraseMemory>) -> Option<bidi::Line<'a>> {
        if layout.placeholder || layout.content != self.content {
            return None;
        }
        let line = layout.lines.get(Self::line_index(layout, self.cursor(), self.affinity))?;
        Some(bidi::Line { text: &self.content, range: line.range.clone(), rtl: line.rtl, islands: &self.islands, memory })
    }

    /// The caret of [`Aim::Flow`]: against the character next to which the next letter of the
    /// language being typed will appear, when the line mixes directions
    /// (`hushpeer_core::bidi_caret::landing`).
    fn flowing_caret(&self, layout: &InputLayout) -> Option<DrawnCaret> {
        let typing_rtl = self.typing_rtl?;
        if self.aim != Aim::Flow || !self.selected_range.is_empty() || self.marked_range.is_some() {
            return None;
        }
        let cursor = self.cursor();
        bidi::with_phrase_memory(|memory| {
            let line = self.caret_line(layout, memory)?;
            let shown = &line.text[line.range.clone()];
            if line.rtl == typing_rtl && shown.chars().filter_map(bidi::strong_direction).all(|rtl| rtl == typing_rtl) {
                return None;
            }
            let key = {
                use std::hash::{Hash, Hasher};
                let mut h = std::collections::hash_map::DefaultHasher::new();
                (shown, &line.range, line.rtl, line.islands, cursor, self.affinity.before(), typing_rtl).hash(&mut h);
                self.session.as_ref().map(Session::run).hash(&mut h);
                bidi::context_fingerprint(shown).hash(&mut h);
                h.finish()
            };
            if let Some((k, found)) = self.flowing.get()
                && k == key
            {
                return found;
            }
            let next = self
                .session
                .as_ref()
                .filter(|session| session.rtl() == line.rtl)
                .and_then(|session| session.landing(&self.content, typing_rtl, memory))
                .or_else(|| hushpeer_core::bidi_caret::landing(&line, cursor, self.affinity.before(), typing_rtl));
            let found = next.and_then(|(offset, right)| {
                // On the caret's own line: a word typed at a wrap can have moved to the next one.
                let line = &layout.lines[Self::line_index(layout, cursor, self.affinity)];
                let glyph = line.glyphs.iter().find(|g| g.start <= offset && offset < g.end)?;
                // The edge of that character, as a caret that belongs to it.
                Some(if right != glyph.rtl { (glyph.end, Affinity::Before) } else { (glyph.start, Affinity::After) })
            });
            self.flowing.set(Some((key, found)));
            found
        })
    }

    /// The direction of the text characters are being deleted from at a gap: the caret stands
    /// against what stays, on the other side.
    fn erased_direction(&self, line: &InputLine, x: Pixels) -> Option<bool> {
        let right = self.erasing?;
        let at = |edge: Pixels| (line.x + edge - x).abs() < px(0.5);
        line.glyphs.iter().filter(|g| g.width > px(0.0)).find(|g| at(if right { g.x } else { g.x + g.width })).map(|g| g.rtl)
    }

    /// Moves a single line that is longer than its box sideways, as little as brings the caret
    /// into view.
    fn slide_into_view(&mut self, layout: &mut InputLayout) {
        if !self.single_line || layout.placeholder || layout.lines.is_empty() {
            self.slide = px(0.0);
            return;
        }
        let (offset, affinity) = self.drawn_caret(layout);
        let caret = Self::caret_x(layout, 0, offset, affinity);
        // Room for the caret itself after the last character.
        let shown = layout.width - px(2.0);
        let line = &mut layout.lines[0];
        let hidden = (line.shaped.width - shown).max(px(0.0));
        let (least, most) = if line.rtl { (px(0.0), hidden) } else { (-hidden, px(0.0)) };
        self.slide = self.slide.max(-caret).min(shown - caret).clamp(least, most);
        line.x += self.slide;
    }

    /// Where the caret is drawn now, whatever it stands for.
    fn drawn_caret(&self, layout: &InputLayout) -> DrawnCaret {
        self.flowing_caret(layout).unwrap_or_else(|| (self.cursor(), self.effective_affinity(layout)))
    }

    /// The way the flag on the caret points (`true` to the left), when it has one.
    fn caret_flag(&self, layout: &InputLayout) -> Option<bool> {
        let (cursor, affinity) = self.drawn_caret(layout);
        let ix = Self::line_index(layout, cursor, affinity);
        let line = layout.lines.get(ix)?;
        // What is typed next is the keyboard's language; where the platform does not tell it, a
        // caret put somewhere else in the text stands for the text there.
        let next = self.typing_rtl.filter(|_| self.keyboard_rtl.is_some() || self.flowing_caret(layout).is_some());
        let mixed = line.glyphs.iter().any(|g| g.rtl) && line.glyphs.iter().any(|g| !g.rtl);
        if !mixed {
            return next.filter(|&rtl| rtl != line.rtl);
        }
        next.or_else(|| self.erased_direction(line, Self::caret_x(layout, ix, cursor, affinity)))
            .or_else(|| Some(Self::caret_direction(layout, line, cursor, affinity)))
    }

    // Re-evaluate each revision against the same original caret and islands.
    // Otherwise an IME that sends several previews followed by a commit would
    // produce different phrase structure from a keyboard that commits once.
    fn composition_range(&mut self, range: Range<usize>, kind: EditKind) -> Range<usize> {
        if self.marked_range.as_ref() == Some(&range)
            && let Some((original, language)) = self.composition_origin.take()
            && let Some(snapshot) = self.undo_stack.last()
        {
            self.content.clone_from(&snapshot.content);
            self.islands.clone_from(&snapshot.islands);
            self.affinity = snapshot.affinity;
            self.aim = snapshot.aim;
            self.session.clone_from(&snapshot.session);
            self.forced_direction = snapshot.forced_direction;
            self.shown_directions.clone_from(&snapshot.shown_directions);
            self.typing_rtl = language;
            return original;
        }
        self.begin_session(&range);
        self.push_undo(kind);
        range
    }

    fn changed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // A direction set by hand belongs to what was written; a new message starts automatic.
        if self.content.is_empty() {
            self.forced_direction = None;
        }
        self.scroll_to_cursor = true;
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(SmartInputEvent::Change);
        cx.notify();
    }

    fn clamp(&self, offset: usize) -> usize {
        let mut o = offset.min(self.content.len());
        while !self.content.is_char_boundary(o) {
            o -= 1;
        }
        o
    }

    fn cursor(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn move_to(&mut self, offset: usize, keep_x: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.last_edit = None;
        self.session = None;
        self.erasing = None;
        let o = self.clamp(offset);
        // A logical move forward ends after the characters it passed, a move back before them.
        let c = self.cursor();
        if o > c {
            self.affinity = Affinity::Before;
        } else if o < c {
            self.affinity = Affinity::After;
        }
        self.aim = Aim::Gap;
        self.selected_range = o..o;
        self.selection_reversed = false;
        if !keep_x {
            self.preferred_x = None;
        }
        self.scroll_to_cursor = true;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn select_to(&mut self, offset: usize, keep_x: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.last_edit = None;
        self.session = None;
        let o = self.clamp(offset);
        let c = self.cursor();
        if o > c {
            self.affinity = Affinity::Before;
        } else if o < c {
            self.affinity = Affinity::After;
        }
        if self.selection_reversed {
            self.selected_range.start = o;
        } else {
            self.selected_range.end = o;
        }
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        if !keep_x {
            self.preferred_x = None;
        }
        self.scroll_to_cursor = true;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn next_boundary(&self, offset: usize) -> usize {
        next_cluster(&self.content, offset)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        previous_cluster(&self.content, offset)
    }

    fn previous_word_boundary(&self, offset: usize) -> usize {
        previous_word(&self.content, offset)
    }

    fn next_word_boundary(&self, offset: usize) -> usize {
        next_word(&self.content, offset)
    }

    // -----------------------------------------------------------------------------------------
    // Layout queries (last paint).
    // -----------------------------------------------------------------------------------------

    /// The line the caret is on. At a soft wrap, where one offset ends a line and starts the
    /// next, a caret that belongs to the character before stays at the end of the first line.
    fn line_index(layout: &InputLayout, offset: usize, affinity: Affinity) -> usize {
        let mut ix = layout
            .lines
            .iter()
            .rposition(|l| l.range.start <= offset)
            .unwrap_or(0)
            .min(layout.lines.len().saturating_sub(1));
        if affinity.before()
            && ix > 0
            && layout.lines[ix].range.start == offset
            && layout.lines[ix - 1].range.end == offset
            && layout.lines[ix - 1].range.start < offset
        {
            ix -= 1;
        }
        ix
    }

    /// The glyph the caret at `offset` belongs to on `line`, if the line has one there.
    fn attached_glyph(line: &InputLine, offset: usize, affinity: Affinity) -> Option<&CaretGlyph> {
        let inside = line.glyphs.iter().find(|g| g.start < offset && offset < g.end);
        let before = line.glyphs.iter().find(|g| g.end == offset);
        let after = line.glyphs.iter().find(|g| g.start == offset);
        if affinity.before() { inside.or(before).or(after) } else { inside.or(after).or(before) }
    }

    /// Caret x (in editor coordinates) of `offset` on line `ix`: at the visual edge of the
    /// character the caret belongs to (its trailing edge for the character before, its leading
    /// edge for the character after).
    fn caret_x(layout: &InputLayout, ix: usize, offset: usize, affinity: Affinity) -> Pixels {
        let Some(line) = layout.lines.get(ix) else {
            return px(0.0);
        };
        if line.glyphs.is_empty() {
            return if line.rtl { layout.width } else { px(0.0) };
        }
        if let Some(g) = line.glyphs.iter().find(|g| g.start < offset && offset < g.end) {
            let span = (g.end - g.start).max(1) as f32;
            let frac = (offset - g.start) as f32 / span;
            let x = if g.rtl { g.x + g.width * (1.0 - frac) } else { g.x + g.width * frac };
            return line.x + x;
        }
        if affinity == Affinity::Typed
            && let Some(g) = Self::typed_run_end(layout, line, offset)
        {
            return line.x + if g.rtl { g.x } else { g.x + g.width };
        }
        match Self::attached_glyph(line, offset, affinity) {
            // Trailing edge of the character before.
            Some(g) if g.end == offset => line.x + if g.rtl { g.x } else { g.x + g.width },
            // Leading edge of the character after.
            Some(g) => line.x + if g.rtl { g.x + g.width } else { g.x },
            // Past the line's characters (a caret after its last one, or before its first).
            None => {
                let last = line.glyphs.iter().filter(|g| g.start < offset).max_by_key(|g| g.start);
                match last {
                    Some(g) => line.x + if g.rtl { g.x } else { g.x + g.width },
                    None => match line.glyphs.iter().min_by_key(|g| g.start) {
                        Some(g) if g.rtl => line.x + g.x + g.width,
                        Some(g) => line.x + g.x,
                        None => line.x,
                    },
                }
            }
        }
    }

    /// Where the caret goes right after typing or deleting when only spaces and punctuation
    /// follow the last letter before it, and the paragraph's direction put them on the other
    /// side of the screen: at the end of that letter's run (its trailing edge), where the next
    /// letter of that run will appear.
    fn typed_run_end<'a>(layout: &InputLayout, line: &'a InputLine, offset: usize) -> Option<&'a CaretGlyph> {
        let text = layout.content.get(line.range.start..offset)?;
        let mut neutral = None;
        for (i, cluster) in graphemes(text).rev() {
            let c = cluster.chars().next()?;
            if c.is_numeric() || is_symbol_gesture(cluster) {
                return None;
            }
            match bidi::strong_direction(c) {
                None => neutral = Some(line.range.start + i),
                Some(letter_rtl) => {
                    let first_neutral = neutral?;
                    let at = line.range.start + i;
                    let letter = line.glyphs.iter().find(|g| g.start <= at && at < g.end)?;
                    let space = line.glyphs.iter().find(|g| g.start <= first_neutral && first_neutral < g.end)?;
                    if space.rtl == letter_rtl {
                        return None;
                    }
                    return Some(letter);
                }
            }
        }
        None
    }

    fn effective_affinity(&self, layout: &InputLayout) -> Affinity {
        let offset = self.cursor();
        if self.affinity == Affinity::Typed
            && let Some(line) = layout.lines.get(Self::line_index(layout, offset, self.affinity))
            && let Some(word) = Self::typed_run_end(layout, line, offset)
            && self.typing_rtl.is_some_and(|rtl| rtl != word.rtl)
        {
            return Affinity::Before;
        }
        self.affinity
    }

    fn caret_direction(layout: &InputLayout, line: &InputLine, offset: usize, affinity: Affinity) -> bool {
        if affinity == Affinity::Typed
            && let Some(word) = Self::typed_run_end(layout, line, offset)
        {
            return word.rtl;
        }
        Self::attached_glyph(line, offset, affinity).map_or(line.rtl, |g| g.rtl)
    }

    /// One visual step of the caret to the right or left: it crosses exactly one character on
    /// screen and stays with it, whatever the directions of the runs around it. Past the end of
    /// a line it continues on the next or previous line in that line's reading direction.
    fn visual_step(layout: &InputLayout, offset: usize, affinity: Affinity, right: bool) -> Option<(usize, Affinity)> {
        let ix = Self::line_index(layout, offset, affinity);
        let line = layout.lines.get(ix)?;
        let x = Self::caret_x(layout, ix, offset, affinity) - line.x;
        let centre = |g: &CaretGlyph| g.x + g.width / 2.0;
        let crossed = if right {
            line.glyphs
                .iter()
                .filter(|g| g.width > px(0.0) && centre(g) > x)
                .min_by(|a, b| f32::from(a.x).total_cmp(&f32::from(b.x)))
        } else {
            line.glyphs
                .iter()
                .filter(|g| g.width > px(0.0) && centre(g) < x)
                .max_by(|a, b| f32::from(a.x + a.width).total_cmp(&f32::from(b.x + b.width)))
        };
        if let Some(g) = crossed {
            // Land on the far edge of the character crossed, belonging to it.
            return Some(match (right, g.rtl) {
                (true, false) => (g.end, Affinity::Before),
                (true, true) => (g.start, Affinity::After),
                (false, false) => (g.start, Affinity::After),
                (false, true) => (g.end, Affinity::Before),
            });
        }
        // Off the end of the line: forwards in reading order goes to the next line's start,
        // backwards to the previous line's end.
        let forwards = right != line.rtl;
        if forwards {
            let next = layout.lines.get(ix + 1)?;
            Some((next.range.start, Affinity::After))
        } else {
            let prev = layout.lines.get(ix.checked_sub(1)?)?;
            Some((prev.range.end, Affinity::Before))
        }
    }

    /// Offset under editor-relative point `(x, y)`, and the character the caret belongs to
    /// there (the one clicked).
    fn offset_at(layout: &InputLayout, x: Pixels, y: Pixels) -> (usize, Affinity) {
        if layout.lines.is_empty() || layout.placeholder {
            return (0, Affinity::After);
        }
        let ix = ((y / layout.line_height).floor().max(0.0) as usize).min(layout.lines.len() - 1);
        Self::offset_on_line(layout, ix, x)
    }

    /// [`SmartInput::offset_at`], and what the caret stands for there: a gap between characters,
    /// or, in the blank space past either end of a line, that end (as Home and End).
    fn hit(layout: &InputLayout, x: Pixels, y: Pixels) -> (DrawnCaret, Aim) {
        if layout.lines.is_empty() || layout.placeholder {
            return ((0, Affinity::After), Aim::Flow);
        }
        let ix = ((y / layout.line_height).floor().max(0.0) as usize).min(layout.lines.len() - 1);
        Self::hit_on_line(layout, ix, x)
    }

    fn hit_on_line(layout: &InputLayout, ix: usize, x: Pixels) -> (DrawnCaret, Aim) {
        /// A click this near the last character is still one at its edge.
        const NEAR: Pixels = px(8.0);
        let line = &layout.lines[ix];
        if let (Some(first), Some(last)) = (line.glyphs.first(), line.glyphs.last()) {
            let lx = x - line.x;
            let past_left = lx < first.x - NEAR;
            let past_right = lx > last.x + last.width + NEAR;
            if past_left || past_right {
                let end = if past_left == line.rtl {
                    (line.range.end, Affinity::Before)
                } else {
                    (line.range.start, Affinity::After)
                };
                return (end, Aim::Flow);
            }
        }
        (Self::offset_on_line(layout, ix, x), Aim::Gap)
    }

    fn offset_on_line(layout: &InputLayout, ix: usize, x: Pixels) -> (usize, Affinity) {
        let line = &layout.lines[ix];
        if line.glyphs.is_empty() {
            return (line.range.start, Affinity::After);
        }
        let lx = x - line.x;
        let g = line
            .glyphs
            .iter()
            .find(|g| lx >= g.x && lx < g.x + g.width)
            .or_else(|| {
                if lx < line.glyphs[0].x {
                    line.glyphs.first()
                } else {
                    line.glyphs.last()
                }
            });
        let Some(g) = g else {
            return (line.range.start, Affinity::After);
        };
        let left_half = lx < g.x + g.width / 2.0;
        // The caret goes to the clicked side of the character and belongs to it.
        let (offset, affinity) = match (g.rtl, left_half) {
            (false, true) | (true, false) => (g.start, Affinity::After),
            (false, false) | (true, true) => (g.end, Affinity::Before),
        };
        (offset.clamp(line.range.start, line.range.end), affinity)
    }

    /// Direction of the text the caret belongs to.
    fn rtl_at(&self, offset: usize) -> bool {
        let Some(layout) = self.layout.as_ref() else {
            return self.directions().first().copied().unwrap_or(false);
        };
        let ix = Self::line_index(layout, offset, self.affinity);
        let line = &layout.lines[ix];
        if offset == self.cursor()
            && let Some((offset, affinity)) = self.flowing_caret(layout)
        {
            return Self::caret_direction(layout, line, offset, affinity);
        }
        Self::caret_direction(layout, line, offset, self.effective_affinity(layout))
    }

    fn vertical_target(&mut self, down: bool) -> Option<(DrawnCaret, Aim)> {
        let layout = self.layout.clone()?;
        let cursor = self.cursor();
        let ix = Self::line_index(&layout, cursor, self.affinity);
        let x = self.preferred_x.unwrap_or_else(|| {
            let (offset, affinity) = self.drawn_caret(&layout);
            Self::caret_x(&layout, ix, offset, affinity)
        });
        self.preferred_x = Some(x);
        if down {
            if ix + 1 >= layout.lines.len() {
                return Some(((self.content.len(), Affinity::Before), Aim::Flow));
            }
            Some(Self::hit_on_line(&layout, ix + 1, x))
        } else {
            if ix == 0 {
                return Some(((0, Affinity::After), Aim::Flow));
            }
            Some(Self::hit_on_line(&layout, ix - 1, x))
        }
    }

    fn visual_line_bounds(&self, offset: usize) -> Range<usize> {
        match self.layout.as_ref() {
            Some(layout) if !layout.lines.is_empty() => {
                layout.lines[Self::line_index(layout, offset, self.affinity)].range.clone()
            }
            _ => 0..self.content.len(),
        }
    }

    /// The caret after one visual step (`Some(None)` at the edge of the text), or `None`
    /// without an up-to-date layout.
    fn step_target(&self, right: bool) -> Option<Option<(usize, Affinity)>> {
        let layout = self.layout.as_ref()?;
        if layout.content != self.content || layout.placeholder {
            return None;
        }
        let (offset, affinity) = self.drawn_caret(layout);
        Some(Self::visual_step(layout, offset, affinity, right))
    }

    // -----------------------------------------------------------------------------------------
    // Actions.
    // -----------------------------------------------------------------------------------------

    /// Moves the caret to `offset`, belonging to the character `affinity` names.
    fn place(&mut self, (offset, affinity): (usize, Affinity), keep_x: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(offset, keep_x, window, cx);
        self.affinity = affinity;
    }

    /// Extends the selection to `offset`, the caret belonging to the character `affinity` names.
    fn extend(&mut self, (offset, affinity): (usize, Affinity), keep_x: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(offset, keep_x, window, cx);
        self.affinity = affinity;
    }

    /// Left and Right move the caret visually, one character on screen at a time, even across
    /// runs of the other direction; without a layout yet they move logically.
    fn horizontal(&mut self, right: bool, select: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !select && !self.selected_range.is_empty() {
            // Collapse the selection to its edge on that side of the screen.
            let rtl = self.rtl_at(self.cursor());
            let start_side = right == rtl;
            let edge = if start_side { self.selected_range.start } else { self.selected_range.end };
            return self.move_to(edge, false, window, cx);
        }
        let target = match self.step_target(right) {
            Some(Some(target)) => target,
            // At the edge of the text: stay.
            Some(None) => return,
            None => {
                let c = self.cursor();
                if right != self.rtl_at(c) {
                    (self.next_boundary(c), Affinity::Before)
                } else {
                    (self.previous_boundary(c), Affinity::After)
                }
            }
        };
        if select {
            self.extend(target, false, window, cx);
        } else {
            self.place(target, false, window, cx);
        }
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        self.horizontal(false, false, window, cx);
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        self.horizontal(true, false, window, cx);
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.horizontal(false, true, window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.horizontal(true, true, window, cx);
    }

    fn word_left(&mut self, _: &WordLeft, window: &mut Window, cx: &mut Context<Self>) {
        let c = self.cursor();
        let target =
            if self.rtl_at(c) { self.next_word_boundary(c) } else { self.previous_word_boundary(c) };
        self.move_to(target, false, window, cx);
    }

    fn word_right(&mut self, _: &WordRight, window: &mut Window, cx: &mut Context<Self>) {
        let c = self.cursor();
        let target =
            if self.rtl_at(c) { self.previous_word_boundary(c) } else { self.next_word_boundary(c) };
        self.move_to(target, false, window, cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        let c = self.cursor();
        let target =
            if self.rtl_at(c) { self.next_word_boundary(c) } else { self.previous_word_boundary(c) };
        self.select_to(target, false, window, cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, window: &mut Window, cx: &mut Context<Self>) {
        let c = self.cursor();
        let target =
            if self.rtl_at(c) { self.previous_word_boundary(c) } else { self.next_word_boundary(c) };
        self.select_to(target, false, window, cx);
    }

    fn up(&mut self, _: &Up, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((t, aim)) = self.vertical_target(false) {
            self.place(t, true, window, cx);
            self.aim = aim;
        }
    }

    fn down(&mut self, _: &Down, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((t, aim)) = self.vertical_target(true) {
            self.place(t, true, window, cx);
            self.aim = aim;
        }
    }

    fn select_up(&mut self, _: &SelectUp, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((t, _)) = self.vertical_target(false) {
            self.extend(t, true, window, cx);
        }
    }

    fn select_down(&mut self, _: &SelectDown, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((t, _)) = self.vertical_target(true) {
            self.extend(t, true, window, cx);
        }
    }

    // Home and End go to the start and end of the line in its reading direction.
    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        let r = self.visual_line_bounds(self.cursor());
        self.place((r.start, Affinity::After), false, window, cx);
        self.aim = Aim::Flow;
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        let r = self.visual_line_bounds(self.cursor());
        self.place((r.end, Affinity::Before), false, window, cx);
        self.aim = Aim::Flow;
    }

    fn select_home(&mut self, _: &SelectHome, window: &mut Window, cx: &mut Context<Self>) {
        let r = self.visual_line_bounds(self.cursor());
        self.extend((r.start, Affinity::After), false, window, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, window: &mut Window, cx: &mut Context<Self>) {
        let r = self.visual_line_bounds(self.cursor());
        self.extend((r.end, Affinity::Before), false, window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.session = None;
        self.selected_range = 0..self.content.len();
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    /// What a deleting key removes with the caret in a gap the person pointed at, or (Delete)
    /// after a word they typed into one: what is next to the caret on screen
    /// (`hushpeer_core::bidi_caret::erase`). `None` where the caret is a place in the text.
    fn erase_at_gap(&self, backspace: bool) -> Option<Erase> {
        if !self.selected_range.is_empty() || self.marked_range.is_some() {
            return None;
        }
        let layout = self.layout.as_ref().filter(|layout| layout.content == self.content && !layout.placeholder);
        let typed_there = self.aim == Aim::Flow && !backspace && self.session.as_ref().is_some_and(|s| !s.run().is_empty());
        let ((at, affinity), last) = match self.aim {
            Aim::Gap => ((self.cursor(), self.affinity), None),
            _ if typed_there => (self.drawn_caret(layout?), Some(self.previous_boundary(self.cursor()))),
            _ => return None,
        };
        bidi::with_phrase_memory(|memory| {
            let line = layout.and_then(|layout| self.caret_line(layout, memory)).unwrap_or_else(|| {
                // Pressed again before the last press was drawn: the paragraph as one line.
                let from = self.content[..at].rfind('\n').map_or(0, |i| i + 1);
                let to = self.content[at..].find('\n').map_or(self.content.len(), |i| at + i);
                let rtl = self.directions().get(self.content[..at].matches('\n').count()).copied().unwrap_or(false);
                bidi::Line { text: &self.content, range: from..to, rtl, islands: &self.islands, memory }
            });
            erase(&line, at, affinity.before(), backspace, self.typing_rtl, self.erasing, last)
        })
    }

    /// Removes `range`, which [`SmartInput::erase_at_gap`] found; the caret stays in the gap.
    fn erase_there(&mut self, erase: Erase, range: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        if range.is_empty() {
            return;
        }
        self.apply_edit(range.clone(), "");
        let (offset, before) = match erase.stays {
            Some((offset, before)) if offset >= range.end => (offset - range.len(), before),
            Some((offset, before)) if offset <= range.start => (offset, before),
            _ => (range.start, erase.back),
        };
        self.selected_range = offset..offset;
        self.affinity = if before && offset > 0 { Affinity::Before } else { Affinity::After };
        self.aim = Aim::Gap;
        self.session = None;
        self.erasing = Some(erase.side);
        self.changed(window, cx);
    }

    /// Backspace or Delete at the caret (nothing is selected).
    fn erase_character(&mut self, backspace: bool, kind: EditKind, window: &mut Window, cx: &mut Context<Self>) {
        let c = self.cursor();
        if let Some(erase) = self.erase_at_gap(backspace) {
            let range = match (erase.back, backspace) {
                (true, true) => backspace_start(&self.content, erase.from)..erase.from,
                (true, false) => self.previous_boundary(erase.from)..erase.from,
                (false, _) => erase.from..self.next_boundary(erase.from),
            };
            if !range.is_empty() {
                self.push_undo(kind);
            }
            return self.erase_there(erase, range, window, cx);
        }
        self.push_undo(kind);
        if backspace {
            if c > 0 {
                self.replace(backspace_start(&self.content, c)..c, "", window, cx);
            }
        } else {
            self.replace(c..self.next_boundary(c), "", window, cx);
            // The caret stays with the character Delete removes next.
            if c < self.content.len() {
                self.affinity = Affinity::After;
            }
        }
    }

    /// Ctrl+Backspace or Ctrl+Delete.
    fn erase_word(&mut self, backspace: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            return self.erase_selection(EditKind::Other, window, cx);
        }
        let c = self.cursor();
        if let Some(erase) = self.erase_at_gap(backspace) {
            let range = if erase.back {
                self.previous_word_boundary(erase.from)..erase.from
            } else {
                erase.from..self.next_word_boundary(erase.from)
            };
            if !range.is_empty() {
                self.push_undo(EditKind::Other);
            }
            return self.erase_there(erase, range, window, cx);
        }
        self.push_undo(EditKind::Other);
        if backspace {
            self.replace(self.previous_word_boundary(c)..c, "", window, cx);
        } else {
            self.replace(c..self.next_word_boundary(c), "", window, cx);
            // The caret stays with what follows, as with Delete.
            if c < self.content.len() {
                self.affinity = Affinity::After;
            }
        }
    }

    fn erase_selection(&mut self, kind: EditKind, window: &mut Window, cx: &mut Context<Self>) {
        self.push_undo(kind);
        let range = self.selected_range.clone();
        self.replace(range, "", window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.erase_character(true, EditKind::Deleting, window, cx);
        } else {
            self.erase_selection(EditKind::Deleting, window, cx);
        }
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.erase_character(false, EditKind::Deleting, window, cx);
        } else {
            self.erase_selection(EditKind::Deleting, window, cx);
        }
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.erase_word(true, window, cx);
    }

    fn delete_word_right(&mut self, _: &DeleteWordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.erase_word(false, window, cx);
    }

    /// What [`direction_button`] shows: the direction at the caret, and whether the person set
    /// it. `None` while there is nothing to choose, in a text of one direction.
    pub fn direction_choice(&self) -> Option<(bool, bool)> {
        if self.forced_direction.is_none() && !bidi::has_two_directions(&self.content) {
            return None;
        }
        let paragraph = self.content[..self.cursor()].matches('\n').count();
        let shown = self.directions().get(paragraph).copied();
        Some((shown.or(self.forced_direction).unwrap_or(false), self.forced_direction.is_some()))
    }

    fn toggle_direction(&mut self, _: &ToggleDirection, window: &mut Window, cx: &mut Context<Self>) {
        self.switch_direction(window, cx);
    }

    /// Automatic → the other direction than the one shown at the caret → automatic.
    pub fn switch_direction(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let forced = match self.forced_direction {
            Some(_) => None,
            None => {
                let c = self.cursor();
                let paragraph = self.content[..c].matches('\n').count();
                let shown = self.directions().get(paragraph).copied().unwrap_or(false);
                Some(!shown)
            }
        };
        self.forced_direction = forced;
        self.session = None;
        self.preferred_x = None;
        self.scroll_to_cursor = true;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn enter(&mut self, _: &Enter, _: &mut Window, cx: &mut Context<Self>) {
        cx.emit(SmartInputEvent::PressEnter);
    }

    fn new_line(&mut self, _: &NewLine, window: &mut Window, cx: &mut Context<Self>) {
        if self.single_line {
            cx.emit(SmartInputEvent::PressEnter);
            return;
        }
        self.push_undo(EditKind::Other);
        let r = self.selected_range.clone();
        self.replace(r, "\n", window, cx);
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let r = self.selected_range.clone();
            self.begin_session(&r);
            self.push_undo(EditKind::Other);
            // Text copied from a message can carry its phrases as invisible isolates: they
            // become islands here, so the caret never stops at a character nobody sees.
            // Direction marks and overrides are left behind for the same reason.
            let text = self.on_one_line(text.replace("\r\n", "\n"));
            let text = hushpeer_core::bidi_islands::without_overrides(&text);
            let (text, islands) = hushpeer_core::bidi_islands::extract(&bidi::strip_direction_marks(&text).0);
            let language = self.typing_rtl;
            let start = self.apply_edit(r, &text);
            // Pasting says nothing about the letter typed next.
            self.typing_rtl = language.or(self.typing_rtl);
            if !islands.is_empty() {
                self.islands.extend(
                    islands.into_iter().map(|i| bidi::Island { range: i.range.start + start..i.range.end + start, rtl: i.rtl }),
                );
                // The phrases came with the text: it is not placed again without them.
                self.session = None;
            }
            self.changed(window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }

    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.push_undo(EditKind::Other);
            let r = self.selected_range.clone();
            self.replace(r, "", window, cx);
        }
    }

    fn restore(&mut self, mut snapshot: Snapshot, window: &mut Window, cx: &mut Context<Self>) -> Snapshot {
        std::mem::swap(&mut self.content, &mut snapshot.content);
        std::mem::swap(&mut self.islands, &mut snapshot.islands);
        std::mem::swap(&mut self.selected_range, &mut snapshot.selection);
        std::mem::swap(&mut self.selection_reversed, &mut snapshot.reversed);
        std::mem::swap(&mut self.affinity, &mut snapshot.affinity);
        std::mem::swap(&mut self.aim, &mut snapshot.aim);
        std::mem::swap(&mut self.session, &mut snapshot.session);
        std::mem::swap(&mut self.forced_direction, &mut snapshot.forced_direction);
        std::mem::swap(&mut self.shown_directions, &mut snapshot.shown_directions);
        self.last_edit = None;
        self.erasing = None;
        self.marked_range = None;
        self.composition_origin = None;
        self.preferred_x = None;
        self.changed(window, cx);
        snapshot
    }

    fn undo(&mut self, _: &Undo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(snapshot) = self.undo_stack.pop() {
            let redo = self.restore(snapshot, window, cx);
            self.redo_stack.push(redo);
        }
    }

    fn redo(&mut self, _: &Redo, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(snapshot) = self.redo_stack.pop() {
            let undo = self.restore(snapshot, window, cx);
            self.undo_stack.push(undo);
        }
    }

    fn show_character_palette(&mut self, _: &ShowCharacterPalette, window: &mut Window, _: &mut Context<Self>) {
        window.show_character_palette();
    }

    fn on_mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        window.focus(&self.focus_handle, cx);
        window.request_virtual_keyboard();
        let Some(layout) = self.layout.clone() else {
            return;
        };
        self.last_edit = None;
        self.session = None;
        let local = event.position - layout.origin;
        let ((offset, affinity), aim) = Self::hit(&layout, local.x, local.y);
        self.selected_word = None;
        match event.click_count {
            2 => {
                let word = self.word_at((offset, affinity));
                self.is_selecting = true;
                self.selected_word = Some(word.clone());
                self.selected_range = word;
                self.selection_reversed = false;
                window.notify_text_selection_changed(&self.focus_handle);
                cx.notify();
            }
            n if n >= 3 => {
                let r = self.visual_line_bounds(offset);
                self.selected_range = r;
                self.selection_reversed = false;
                cx.notify();
            }
            _ => {
                self.is_selecting = true;
                if event.modifiers.shift {
                    self.extend((offset, affinity), false, window, cx);
                } else {
                    self.place((offset, affinity), false, window, cx);
                    self.aim = aim;
                }
            }
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(&mut self, event: &MouseMoveEvent, window: &mut Window, cx: &mut Context<Self>) {
        if !self.is_selecting {
            return;
        }
        let Some(layout) = self.layout.clone() else {
            return;
        };
        self.last_edit = None;
        let local = event.position - layout.origin;
        let (hit, _) = Self::hit(&layout, local.x, local.y);
        let Some(first) = self.selected_word.clone() else {
            return self.extend(hit, false, window, cx);
        };
        let word = self.word_at(hit);
        self.selected_range = first.start.min(word.start)..first.end.max(word.end);
        self.selection_reversed = word.start < first.start;
        self.scroll_to_cursor = true;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    /// The word, or the spaces, of the character the pointer is on.
    fn word_at(&self, (offset, affinity): DrawnCaret) -> Range<usize> {
        word_around(&self.content, if affinity.before() { self.previous_boundary(offset) } else { offset })
    }

    // UTF-16 helpers for the platform input handler.
    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8 = 0;
        let mut utf16 = 0;
        for ch in self.content.chars() {
            if utf16 >= offset {
                break;
            }
            utf16 += ch.len_utf16();
            utf8 += ch.len_utf8();
        }
        utf8
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        self.content[..self.clamp(offset)].encode_utf16().count()
    }

    fn range_to_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(r.start)..self.offset_to_utf16(r.end)
    }

    fn range_from_utf16(&self, r: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(r.start)..self.offset_from_utf16(r.end)
    }
}

/// A soft keyboard can ask to erase just the last scalar of a family emoji.
/// Honour larger requested ranges and apply the hardware-key policy at the caret.
fn ime_deletion(text: &str, range: Range<usize>, caret: usize) -> Range<usize> {
    if range.is_empty() {
        return range;
    }
    if range.end == caret {
        range.start.min(backspace_start(text, caret))..caret
    } else if range.start == caret {
        caret..range.end.max(next_cluster(text, caret))
    } else {
        range
    }
}

/// What a character is to word steps, word deletion and double-click selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WordClass {
    Space,
    /// Right-to-left letters.
    Rtl,
    /// Left-to-right letters.
    Ltr,
    /// Digits: part of the word they touch ("iPhone15", "عدد٣").
    Digit,
    /// Punctuation and symbols: a word of their own (", " after "hello").
    Punct,
    /// One emoji (a whole sequence): a word of its own.
    Emoji,
}

fn word_class(c: char) -> WordClass {
    if c.is_whitespace() {
        WordClass::Space
    } else if c.is_numeric() {
        WordClass::Digit
    } else {
        match bidi::strong_direction(c) {
            Some(true) => WordClass::Rtl,
            Some(false) => WordClass::Ltr,
            None => WordClass::Punct,
        }
    }
}

/// Characters that join the letters on both sides of them into one word: "don't", "e-mail",
/// "snake_case".
fn is_word_joiner(c: char) -> bool {
    matches!(c, '\'' | '’' | '-' | '_' | '\u{05F3}' | '\u{05F4}' | '\u{2010}' | '\u{2011}')
}

/// The clusters of `text` with their word classes (a cluster's class is its first character's).
fn word_clusters(text: &str) -> Vec<(Range<usize>, WordClass)> {
    let spans = emoji_spans(text);
    let mut emoji = spans.iter().peekable();
    graphemes(text)
        .map(|(start, cluster)| {
            while emoji.peek().is_some_and(|(r, _)| r.end <= start) {
                emoji.next();
            }
            let class = if emoji.peek().is_some_and(|(r, _)| r.contains(&start)) {
                WordClass::Emoji
            } else {
                cluster.chars().next().map_or(WordClass::Punct, word_class)
            };
            (start..start + cluster.len(), class)
        })
        .collect()
}

/// Whether a word of letters of `class` (or digits, `None` so far) goes on with `next`.
fn continues_word(class: &mut Option<WordClass>, next: WordClass) -> bool {
    match (next, *class) {
        (WordClass::Digit, _) => true,
        (WordClass::Rtl | WordClass::Ltr, None) => {
            *class = Some(next);
            true
        }
        (WordClass::Rtl | WordClass::Ltr, Some(c)) => c == next,
        _ => false,
    }
}

/// The run of clusters `clusters[from..]` (stepping by `step`, ±1) that makes one word: letters
/// of one direction with their digits and inner joiners, a run of punctuation, or one emoji.
/// Returns the index of its last cluster.
fn word_run(text: &str, clusters: &[(Range<usize>, WordClass)], from: usize, forward: bool) -> usize {
    let at = |i: usize| clusters.get(i).map(|c| c.1);
    let step = |i: usize| if forward { i.checked_add(1) } else { i.checked_sub(1) };
    let Some(first) = at(from) else {
        return from;
    };
    let mut last = from;
    match first {
        WordClass::Emoji | WordClass::Space => {}
        WordClass::Punct => {
            while let Some(n) = step(last).filter(|&n| at(n) == Some(WordClass::Punct)) {
                last = n;
            }
        }
        WordClass::Rtl | WordClass::Ltr | WordClass::Digit => {
            let mut letters = (first != WordClass::Digit).then_some(first);
            while let Some((n, class)) = step(last).and_then(|n| Some((n, at(n)?))) {
                let mut probe = letters;
                if continues_word(&mut probe, class) {
                    letters = probe;
                    last = n;
                    continue;
                }
                // A joiner between two letters of the same word ("don't", not "ב-10").
                let joiner = class == WordClass::Punct
                    && clusters.get(n).is_some_and(|(r, _)| text[r.clone()].chars().all(is_word_joiner));
                let here = at(last);
                let after = step(n).and_then(at);
                if joiner && matches!(here, Some(WordClass::Rtl | WordClass::Ltr)) && after == here {
                    last = n;
                    continue;
                }
                break;
            }
        }
    }
    last
}

/// Where a word step back (or word deletion) from `offset` ends: back over spaces, then over one
/// word (see [`word_run`]).
fn previous_word(text: &str, offset: usize) -> usize {
    let clusters = word_clusters(text);
    let mut i = clusters.partition_point(|(r, _)| r.end <= offset);
    while i > 0 && clusters[i - 1].1 == WordClass::Space {
        i -= 1;
    }
    if i == 0 {
        return 0;
    }
    let first = word_run(text, &clusters, i - 1, false);
    clusters[first].0.start
}

/// Where a word step forward (or forward word deletion) from `offset` ends: over spaces, then
/// over one word.
fn next_word(text: &str, offset: usize) -> usize {
    let clusters = word_clusters(text);
    let mut i = clusters.partition_point(|(r, _)| r.start < offset);
    while i < clusters.len() && clusters[i].1 == WordClass::Space {
        i += 1;
    }
    if i >= clusters.len() {
        return text.len();
    }
    let last = word_run(text, &clusters, i, true);
    clusters[last].0.end
}

/// The word (or the run of spaces) that the character at `offset` is in.
fn word_around(text: &str, offset: usize) -> Range<usize> {
    let clusters = word_clusters(text);
    let Some(at) = clusters.iter().position(|(r, _)| offset < r.end) else {
        return text.len()..text.len();
    };
    let space = |k: usize| clusters[k].1 == WordClass::Space;
    let (first, last) = if space(at) {
        ((0..at).rev().take_while(|&k| space(k)).last().unwrap_or(at), (at..clusters.len()).take_while(|&k| space(k)).last().unwrap_or(at))
    } else {
        // A number between two words belongs to the one before it.
        let first = word_run(text, &clusters, at, false);
        let last = word_run(text, &clusters, first, true);
        if last < at { (at, word_run(text, &clusters, at, true)) } else { (first, last) }
    };
    clusters[first].0.start..clusters[last].0.end
}

impl EntityInputHandler for SmartInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(&mut self, range_utf16: Range<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let r = self.range_from_utf16(&range_utf16);
        if r != self.selected_range {
            self.last_edit = None;
            self.session = None;
            self.erasing = None;
            self.preferred_x = None;
            self.affinity = if r.end >= self.cursor() { Affinity::Before } else { Affinity::After };
            self.aim = Aim::Still;
        }
        self.selected_range = self.clamp(r.start)..self.clamp(r.end);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked_range.as_ref().map(|r| self.range_to_utf16(r))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        self.composition_origin = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let range = if new_text.is_empty() && self.marked_range.is_none() && self.selected_range.is_empty() {
            // A software keyboard's Backspace or Delete is the key's: in a gap it removes what is
            // next to the caret on screen, which the keyboard cannot know.
            let c = self.cursor();
            let one_back = range.end == c && (self.previous_boundary(c)..c).contains(&range.start);
            let one_on = range.start == c && (c + 1..=self.next_boundary(c)).contains(&range.end);
            if self.aim == Aim::Gap && (one_back || one_on) {
                return self.erase_character(one_back, EditKind::Deleting, window, cx);
            }
            ime_deletion(&self.content, range, c)
        } else {
            range
        };
        let range = self.composition_range(range, EditKind::Typing);
        self.replace(range, new_text, window, cx);
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|r| self.range_from_utf16(r))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());
        let range = self.clamp(range.start)..self.clamp(range.end);
        let range = self.composition_range(range, EditKind::Other);
        let original_language = self.typing_rtl;
        // In a gap the text can go in elsewhere than at `range`.
        let start = self.apply_edit(range.clone(), new_text);
        if new_text.is_empty() {
            // The composition was cancelled: the caret is where the edit left it.
            self.changed(window, cx);
            return;
        }
        self.composition_origin = Some((range, original_language));
        self.marked_range = Some(start..start + new_text.len());
        let start16 = self.offset_to_utf16(start);
        let len16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|s| {
                self.range_from_utf16(&(start16 + s.start.min(len16)..start16 + s.end.min(len16)))
            })
            .unwrap_or_else(|| start + new_text.len()..start + new_text.len());
        self.selection_reversed = false;
        // The caret stays with the text being composed.
        self.affinity = Affinity::Typed;
        self.changed(window, cx);
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        _bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let layout = self.layout.as_ref()?;
        if layout.content != self.content {
            return None;
        }
        let r = self.range_from_utf16(&range_utf16);
        // An IME candidate window for the active caret needs the same edge as
        // the painted caret, including its side of a soft wrap.
        let active = r.is_empty() && r.start == self.cursor();
        let (offset, affinity) = if active { self.drawn_caret(layout) } else { (r.start, Affinity::After) };
        let ix = Self::line_index(layout, offset, affinity);
        let x0 = Self::caret_x(layout, ix, offset, affinity);
        let x1 = if r.is_empty() { x0 } else { Self::caret_x(layout, ix, r.end, Affinity::Before) };
        let y = layout.line_height * ix as f32;
        Some(Bounds::from_corners(
            layout.origin + point(x0.min(x1), y),
            layout.origin + point(x0.max(x1).max(x0.min(x1) + px(1.0)), y + layout.line_height),
        ))
    }

    fn character_index_for_point(&mut self, point: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        let layout = self.layout.as_ref()?;
        if layout.content != self.content {
            return None;
        }
        let local = point - layout.origin;
        Some(self.offset_to_utf16(Self::offset_at(layout, local.x, local.y).0))
    }
}

impl Render for SmartInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let line_height = px(21.0);
        let scrolling = self.is_scrolling();
        let thumb: Rgba = color(ColorRole::ON_SURFACE_VARIANT).opacity(0.45).into();
        let thumb_hover: Rgba = color(ColorRole::ON_SURFACE_VARIANT).opacity(0.7).into();
        let single_line = self.single_line;
        let label = if self.label.is_empty() { self.placeholder.clone() } else { self.label.clone() };
        div()
            .id(("smart-input", cx.entity_id()))
            .role(if single_line { Role::TextInput } else { Role::MultilineTextInput })
            .aria_label(label)
            .aria_value(self.content.clone())
            .on_a11y_action(AccessibleAction::Focus, {
                let input = cx.entity().downgrade();
                move |_, window, cx| {
                    let _ = input.update(cx, |input, cx| input.focus(window, cx));
                }
            })
            .key_context(KEY_CONTEXT)
            .track_focus(&self.focus_handle)
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::up))
            .on_action(cx.listener(Self::down))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_up))
            .on_action(cx.listener(Self::select_down))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_action(cx.listener(Self::undo))
            .on_action(cx.listener(Self::redo))
            .on_action(cx.listener(Self::enter))
            .on_action(cx.listener(Self::new_line))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::toggle_direction))
            .on_action(cx.listener(Self::delete_word_right))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            // Keep wheel/trackpad scrolling inside the editor (including at top/bottom bounds)
            // so hovering the composer never leaks scroll into the chat timeline behind it.
            .when(!single_line, |d| {
                d.on_scroll(|_, _, cx| cx.stop_propagation()).text_size(px(15.0)).line_height(line_height)
            })
            .relative()
            .w_full()
            .when(single_line, |d| d.overflow_hidden().child(SmartInputElement { input: cx.entity() }))
            .when(!single_line, |d| d.child(
                div()
                    .id("smart-input-scroll")
                    .w_full()
                    .max_h(line_height * self.max_lines as f32)
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .pr(if scrolling { px(10.0) } else { px(0.0) })
                    .child(SmartInputElement { input: cx.entity() }),
            ))
            .when(scrolling && !single_line, |d| {
                d.child(
                    div().absolute().inset_0().child(
                        PrecisionScrollbar::handle("smart-input-scrollbar", &self.scroll)
                            .track_width(10.0)
                            .thumb_widths(3.5, 5.0)
                            .min_thumb_len(18.0)
                            .vertical_insets(2.0, 2.0)
                            .right_margin(0.0)
                            .always_visible(true)
                            .colors(thumb, thumb_hover, thumb_hover, rgba(0x00000000)),
                    ),
                )
            })
    }
}

/// The Material search bar around a single-line `input`.
pub fn search_field(id: impl Into<ElementId>, input: &Entity<SmartInput>, cx: &App) -> SearchField {
    SearchField::around(id, input.read(cx).focus_handle.clone(), input.clone())
}

/// The Material text field around a single-line `input`, with a [`direction_button`] at its end
/// while there is a direction to choose.
pub fn text_field(id: impl Into<ElementId>, input: &Entity<SmartInput>, cx: &App) -> TextField {
    let state = input.read(cx);
    let id = id.into();
    let field = TextField::around(id.clone(), state.focus_handle.clone(), state.content.clone(), input.clone());
    match direction_button((id, "direction"), input, cx) {
        Some(button) => field.trailing_icon(button),
        None => field,
    }
}

/// Changes the direction `input` is written in, for a finger or a mouse (the keyboard has
/// [`ToggleDirection`]). It shows the present direction, filled when the person set it, and is
/// there only while the text has words of both directions or a direction set by hand.
pub fn direction_button(id: impl Into<ElementId>, input: &Entity<SmartInput>, cx: &App) -> Option<IconButton> {
    let (rtl, by_hand) = input.read(cx).direction_choice()?;
    let (name, label) = match (rtl, by_hand) {
        (true, false) => ("format_textdirection_r_to_l", "Written from right to left. Change direction"),
        (false, false) => ("format_textdirection_l_to_r", "Written from left to right. Change direction"),
        (true, true) => ("format_textdirection_r_to_l", "Written from right to left, by you. Back to automatic"),
        (false, true) => ("format_textdirection_l_to_r", "Written from left to right, by you. Back to automatic"),
    };
    let input = input.clone();
    let button = IconButton::new(id, Symbol::named(name)?, label)
        .button_size(ButtonSize::ExtraSmall)
        .variant(if by_hand { IconButtonVariant::Tonal } else { IconButtonVariant::Standard })
        // Tab goes from field to field.
        .tab_stop(false)
        .on_click(move |_, window, cx| {
            input.update(cx, |input, cx| {
                input.switch_direction(window, cx);
                // Keep writing; on a phone the keyboard stays up.
                input.focus(window, cx);
            });
        });
    Some(button)
}

/// Lays out the editor's text: the same line breaking, direction and isolation as a chat
/// bubble, with the trailing spaces of each line kept so the caret can stand after them. Also
/// counts the lines at `width` plus each of `probes`.
#[allow(clippy::too_many_arguments)]
fn layout_text(
    content: &str,
    placeholder: &SharedString,
    marked: Option<Range<usize>>,
    style: &TextStyle,
    emoji: &EmojiFonts,
    width: Pixels,
    probes: &[Pixels],
    directions: &[bool],
    islands: &[bidi::Island],
    single_line: bool,
    window: &mut Window,
) -> InputLayout {
    let _span = crate::perf_spans::span("composer layout");
    let rem = window.rem_size();
    let font_size = style.font_size.to_pixels(rem);
    let line_height = style.line_height_in_pixels(rem);

    let is_placeholder = content.is_empty();
    let shown: &str = if is_placeholder { placeholder.as_ref() } else { content };
    let starts: Vec<usize> = std::iter::once(0)
        .chain(shown.match_indices('\n').map(|(b, _)| b + 1))
        .collect();
    let direction_at = |o: usize| {
        let ix = starts.partition_point(|&s| s <= o).saturating_sub(1);
        directions.get(ix).copied().unwrap_or(false)
    };

    let base = {
        let mut run = style.to_run(0);
        if is_placeholder {
            run.color = run.color.opacity(0.55);
        }
        run
    };
    let islands: &[bidi::Island] = if is_placeholder { &[] } else { islands };
    let shape = |r: Range<usize>, rtl: bool, marked: Option<Range<usize>>, window: &mut Window| {
        let display = DisplayLine::new_in(shown, r, rtl, islands);
        let mut runs = runs_with_overrides(
            display.text.len(),
            &base,
            font_overrides(&display.text, &base.font.family, emoji, false),
        );
        if let Some(m) = marked {
            runs = underline_range(runs, display.to_display(m.start)..display.to_display(m.end));
        }
        let shaped = window.text_system().shape_line(display.text.clone(), font_size, &runs, None);
        (shaped, display)
    };

    let ranges = wrap_lines(shown, (!single_line).then_some(width), false, |r| {
        let rtl = direction_at(r.start);
        shape(r, rtl, None, window).0.width
    });
    // Shaped lines are cached by the text system, so the probes mostly reuse the shapes above.
    let probe_lines = probes
        .iter()
        .map(|&delta| {
            if is_placeholder {
                return 1;
            }
            let probe_width = (width + delta).max(px(1.0));
            wrap_lines(shown, Some(probe_width), false, |r| {
                let rtl = direction_at(r.start);
                shape(r, rtl, None, window).0.width
            })
            .len()
            .max(1)
        })
        .collect();

    let mut lines = Vec::with_capacity(ranges.len());
    for (ix, range) in ranges.iter().enumerate() {
        // Keep trailing spaces inside the line (the caret can stand after them), except the
        // spaces a soft wrap moved to the line end are not drawn on the next line.
        let range = range.clone();
        let rtl = direction_at(range.start);
        let line_marked = marked.as_ref().and_then(|m| {
            let s = m.start.max(range.start);
            let e = m.end.min(range.end);
            (s < e).then(|| (s - range.start)..(e - range.start))
        });
        let (shaped, display) = shape(range.clone(), rtl, line_marked, window);
        let width_used = shaped.width;
        let glyphs = caret_glyphs(&shaped, &display, &range, shown, rtl);
        // A single line can be longer than the box: it begins at its own side of it.
        let x = if rtl && single_line {
            width - width_used
        } else if rtl {
            (width - width_used).max(px(0.0))
        } else {
            px(0.0)
        };
        let _ = ix;
        lines.push(InputLine { range, shaped, rtl, x, glyphs });
    }
    if lines.is_empty() {
        let (shaped, _) = shape(0..0, directions.first().copied().unwrap_or(false), None, window);
        lines.push(InputLine { range: 0..0, shaped, rtl: directions.first().copied().unwrap_or(false), x: px(0.0), glyphs: Vec::new() });
    }
    if is_placeholder {
        // The placeholder is only shown; the caret stands at the paragraph start.
        for line in &mut lines {
            line.range = 0..0;
            line.glyphs.clear();
        }
    }
    InputLayout {
        content: content.to_string(),
        lines,
        line_height,
        width,
        origin: point(px(0.0), px(0.0)),
        placeholder: is_placeholder,
        probe_lines,
    }
}

/// Splits `runs` so that `range` (display bytes) is underlined (IME composition).
fn underline_range(runs: Vec<TextRun>, range: Range<usize>) -> Vec<TextRun> {
    if range.is_empty() {
        return runs;
    }
    let mut out = Vec::with_capacity(runs.len() + 2);
    let mut pos = 0;
    for run in runs {
        let (s, e) = (pos, pos + run.len);
        pos = e;
        let cut = |a: usize, b: usize, under: bool| {
            let mut r = run.clone();
            r.len = b - a;
            if under {
                r.underline = Some(UnderlineStyle { color: Some(run.color), thickness: px(1.0), wavy: false });
            }
            r
        };
        let us = range.start.clamp(s, e);
        let ue = range.end.clamp(s, e);
        if us > s {
            out.push(cut(s, us, false));
        }
        if ue > us {
            out.push(cut(us, ue, true));
        }
        if e > ue {
            out.push(cut(ue, e, false));
        }
    }
    out.retain(|r| r.len > 0);
    out
}

/// The letters drawn by one glyph ("لا", "ffi"), each with its share of the glyph's width, so that
/// the caret can stand between them; what nobody sees stays with the letter before it.
fn letters_of(glyph: CaretGlyph, text: &str) -> Vec<CaretGlyph> {
    let unseen = |c: char| matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{061C}' | '\u{FEFF}');
    let starts: Vec<usize> = graphemes(&text[glyph.start..glyph.end])
        .filter(|(i, g)| *i == 0 || !g.chars().all(unseen))
        .map(|(i, _)| glyph.start + i)
        .collect();
    if starts.len() < 2 {
        return vec![glyph];
    }
    let (count, share) = (starts.len(), glyph.width / starts.len() as f32);
    (0..count)
        .map(|i| CaretGlyph {
            start: starts[i],
            end: starts.get(i + 1).copied().unwrap_or(glyph.end),
            x: glyph.x + share * if glyph.rtl { count - 1 - i } else { i } as f32,
            width: share,
            rtl: glyph.rtl,
        })
        .collect()
}

/// Glyph clusters of a shaped line in visual order, with content offsets and direction.
fn caret_glyphs(shaped: &ShapedLine, display: &DisplayLine, range: &Range<usize>, text: &str, rtl_line: bool) -> Vec<CaretGlyph> {
    // (x, content offset) for every glyph that belongs to a character of the line (glyphs of
    // inserted controls and marks are skipped).
    let starts: Vec<_> = graphemes(&text[range.clone()]).map(|(i, _)| i).collect();
    let mut raw: Vec<(Pixels, usize)> = Vec::new();
    for run in shaped.runs.iter() {
        for g in &run.glyphs {
            let line_off = display.to_line(g.index);
            if display.to_display(line_off) != g.index {
                continue;
            }
            if line_off >= range.len() { continue; }
            let cluster = starts.partition_point(|&s| s <= line_off) - 1;
            raw.push((g.position.x, range.start + starts[cluster]));
        }
    }
    raw.sort_by(|a, b| f32::from(a.0).total_cmp(&f32::from(b.0)));
    // Merge glyphs of one cluster (base and marks share the offset).
    let mut glyphs: Vec<CaretGlyph> = Vec::new();
    for (i, &(x, start)) in raw.iter().enumerate() {
        let next_x = raw[i + 1..]
            .iter()
            .map(|g| g.0)
            .find(|&nx| nx > x)
            .unwrap_or(shaped.width);
        let w = next_x - x;
        if let Some(g) = glyphs.iter_mut().find(|g| g.start == start) {
            let right = (g.x + g.width).max(x + w);
            g.x = g.x.min(x);
            g.width = right - g.x;
            continue;
        }
        glyphs.push(CaretGlyph { start, end: start, x, width: w, rtl: rtl_line });
    }
    // Cluster ends: the next start in logical order, else the line end.
    let mut starts: Vec<usize> = glyphs.iter().map(|g| g.start).collect();
    starts.sort_unstable();
    for g in &mut glyphs {
        let next = starts.iter().copied().find(|&s| s > g.start).unwrap_or(range.end);
        g.end = next.max(g.start + text[g.start..].chars().next().map_or(0, char::len_utf8));
    }
    // Direction: a strong letter's own; else from its neighbours' order (digits and
    // punctuation in a right-to-left run run right to left when their neighbours do).
    let n = glyphs.len();
    // The resolved level when the line has one (digits next to Arabic read as they are drawn);
    // else a strong letter's own direction.
    let mut dirs: Vec<Option<bool>> = glyphs
        .iter()
        .map(|g| {
            display
                .level_at(g.start.saturating_sub(range.start))
                .map(|l| l % 2 == 1)
                .or_else(|| text[g.start..].chars().next().and_then(bidi::strong_direction))
        })
        .collect();
    for i in 0..n {
        if dirs[i].is_none() {
            let left = (i > 0).then(|| glyphs[i - 1].start);
            let right = (i + 1 < n).then(|| glyphs[i + 1].start);
            let s = glyphs[i].start;
            dirs[i] = match (left, right) {
                (Some(l), _) if l > s && glyphs[i - 1].start == glyphs[i].end => Some(true),
                (_, Some(r)) if r < s && glyphs[i + 1].end == s => Some(true),
                (Some(l), _) if l < s && glyphs[i - 1].end == s => Some(false),
                (_, Some(r)) if r > s && glyphs[i].end == r => Some(false),
                _ => None,
            };
        }
    }
    for (g, d) in glyphs.iter_mut().zip(dirs) {
        g.rtl = d.unwrap_or(rtl_line);
    }
    let mut glyphs = glyphs.into_iter().flat_map(|g| letters_of(g, text)).collect::<Vec<_>>();
    glyphs.sort_by(|a, b| f32::from(a.x).total_cmp(&f32::from(b.x)));
    glyphs
}

struct SmartInputElement {
    input: Entity<SmartInput>,
}

impl Element for SmartInputElement {
    type RequestLayoutState = Rc<RefCell<Option<InputLayout>>>;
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
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let input = self.input.read(cx);
        // The person's own direction model, or the direction they set; the text is sent with
        // marks wherever a bubble would not show the same (`bidi::prepare_for_send`).
        let directions = input.directions();
        let islands = input.islands.clone();
        let content = input.content.clone();
        let placeholder = input.placeholder.clone();
        let marked = input.marked_range.clone();
        let emoji = input.emoji.clone();
        let probes = input.width_probes.clone();
        let (single_line, memo) = (input.single_line, input.layout_memo.clone());
        let style = window.text_style();
        let state: Rc<RefCell<Option<InputLayout>>> = Rc::new(RefCell::new(None));
        let slot = state.clone();
        let mut layout_style = Style::default();
        layout_style.size.width = relative(1.).into();
        let id = window.request_measured_layout(layout_style, move |known, available, window, _| {
            let width = known.width.unwrap_or(match available.width {
                AvailableSpace::Definite(w) => w,
                _ => px(400.0),
            });
            // The composer re-renders on every frame of its spring animations: reuse the last
            // layout while nothing that shapes it changed.
            let key = {
                use crate::layout_cache::{hash_f32, hash_width, hasher};
                use std::hash::{Hash, Hasher};
                let rem = window.rem_size();
                let mut h = hasher();
                (&content, &placeholder, &marked).hash(&mut h);
                style.font().hash(&mut h);
                hash_f32(&mut h, f32::from(style.font_size.to_pixels(rem)));
                hash_f32(&mut h, f32::from(style.line_height_in_pixels(rem)));
                for c in [style.color.h, style.color.s, style.color.l, style.color.a] {
                    hash_f32(&mut h, c);
                }
                hash_width(&mut h, Some(f32::from(width)));
                for p in probes.iter() {
                    hash_width(&mut h, Some(f32::from(*p)));
                }
                (emoji.flag.clone(), emoji.color.clone()).hash(&mut h);
                bidi::context_fingerprint(&content).hash(&mut h);
                directions.hash(&mut h);
                islands.hash(&mut h);
                h.finish()
            };
            let cached = memo.borrow().as_ref().filter(|(k, _)| *k == key).map(|(_, l)| l.clone());
            let layout = match cached {
                Some(layout) => layout,
                None => {
                    let layout = layout_text(
                        &content, &placeholder, marked.clone(), &style, &emoji, width, &probes, &directions, &islands,
                        single_line, window,
                    );
                    *memo.borrow_mut() = Some((key, layout.clone()));
                    layout
                }
            };
            let h = layout.line_height * layout.lines.len().max(1) as f32;
            *slot.borrow_mut() = Some(layout);
            size(width, h)
        });
        (id, state)
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _state: &mut Self::RequestLayoutState,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        state: &mut Self::RequestLayoutState,
        _: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(mut layout) = state.borrow_mut().take() else {
            return;
        };
        layout.origin = bounds.origin;
        self.input.update(cx, |input, _| input.slide_into_view(&mut layout));
        let (focus, selection, (cursor, affinity), flag, stale, wants_scroll, scroll) = {
            let input = self.input.read(cx);
            (
                input.focus_handle.clone(),
                input.selected_range.clone(),
                input.drawn_caret(&layout),
                input.caret_flag(&layout),
                layout.content != input.content,
                input.scroll_to_cursor,
                input.scroll.clone(),
            )
        };
        let focused = focus.is_focused(window);
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.input.clone()), cx);

        let lh = layout.line_height;
        // Selection.
        if !selection.is_empty() && !stale {
            let tint = color(ColorRole::PRIMARY).opacity(0.28);
            for (ix, line) in layout.lines.iter().enumerate() {
                let y = bounds.origin.y + lh * ix as f32;
                let mut spans: Vec<(Pixels, Pixels)> = line
                    .glyphs
                    .iter()
                    .filter(|g| g.start < selection.end && g.end > selection.start)
                    .map(|g| (line.x + g.x, line.x + g.x + g.width))
                    .collect();
                // The line's newline is selected too: a small block at its end.
                if selection.end > line.range.end && selection.start <= line.range.end
                    && layout.content[line.range.end..].starts_with('\n')
                {
                    let edge = if line.rtl {
                        line.x + line.glyphs.first().map_or(px(0.0), |g| g.x) - px(6.0)
                    } else {
                        line.x + line.glyphs.last().map_or(px(0.0), |g| g.x + g.width)
                    };
                    spans.push((edge, edge + px(6.0)));
                }
                spans.sort_by(|a, b| f32::from(a.0).total_cmp(&f32::from(b.0)));
                let mut merged: Vec<(Pixels, Pixels)> = Vec::new();
                for (a, b) in spans {
                    match merged.last_mut() {
                        Some(last) if a <= last.1 + px(0.5) => last.1 = last.1.max(b),
                        _ => merged.push((a, b)),
                    }
                }
                for (a, b) in merged {
                    window.paint_quad(fill(
                        Bounds::from_corners(
                            point(bounds.origin.x + a, y),
                            point(bounds.origin.x + b, y + lh),
                        ),
                        tint,
                    ));
                }
            }
        }
        // Text.
        for (ix, line) in layout.lines.iter().enumerate() {
            let origin = point(bounds.origin.x + line.x, bounds.origin.y + lh * ix as f32);
            let _ = line.shaped.paint(origin, lh, TextAlign::Left, None, window, cx);
        }
        // Caret.
        if focused && selection.is_empty() && !stale {
            let ix = SmartInput::line_index(&layout, cursor, affinity);
            let x = SmartInput::caret_x(&layout, ix, cursor, affinity)
                .clamp(px(0.0), (layout.width - px(2.0)).max(px(0.0)));
            let y = bounds.origin.y + lh * ix as f32;
            let ink = color(ColorRole::PRIMARY);
            window.paint_quad(fill(
                Bounds::new(point(bounds.origin.x + x, y + px(2.0)), size(px(2.0), lh - px(4.0))),
                ink,
            ));
            // A small flag on top of the caret points the way the next letter will run.
            if let Some(rtl) = flag {
                let flag_x = if rtl { x - px(3.0) } else { x + px(2.0) };
                window.paint_quad(fill(
                    Bounds::new(point(bounds.origin.x + flag_x, y + px(2.0)), size(px(3.0), px(2.0))),
                    ink,
                ));
            }
        }
        // Keep the caret inside the scroll viewport.
        let caret_line = SmartInput::line_index(&layout, cursor, affinity);
        let layout = Rc::new(layout);
        // The composer around the editor sizes itself from these counts: tell it when they
        // change (a refresh requested while drawing would be ignored).
        self.input.update(cx, |input, cx| {
            let reshaped = input.layout.as_ref().is_none_or(|old| {
                old.lines.len() != layout.lines.len() || old.probe_lines != layout.probe_lines
            });
            input.layout = Some(layout.clone());
            input.scroll_to_cursor = false;
            if reshaped {
                cx.emit(SmartInputEvent::Reflow);
            }
        });
        if wants_scroll {
            let viewport = scroll.bounds();
            let caret_top = bounds.origin.y + lh * caret_line as f32;
            let caret_bottom = caret_top + lh;
            let mut offset = scroll.offset();
            if caret_bottom > viewport.bottom() {
                offset.y -= caret_bottom - viewport.bottom();
                scroll.set_offset(offset);
                window.refresh();
            } else if caret_top < viewport.top() {
                offset.y += viewport.top() - caret_top;
                scroll.set_offset(offset);
                window.refresh();
            }
        }
    }
}

#[cfg(test)]
mod caret_tests {
    use super::{Affinity, CaretGlyph, InputLayout, InputLine, SmartInput, letters_of};
    use gpui::{ShapedLine, point, px};

    /// The owner's case in miniature: the right-to-left line "عن hi بل" (an Arabic word, an
    /// English phrase, an Arabic word), drawn left to right as ل ب ␠ h i ␠ ن ع, 10 px per
    /// character. Byte offsets: ع 0, ن 2, ␠ 4, h 5, i 6, ␠ 7, ب 8, ل 10, end 12.
    fn mixed_line() -> InputLayout {
        let glyph = |start: usize, end: usize, slot: usize, rtl: bool| CaretGlyph {
            start,
            end,
            x: px(10.0 * slot as f32),
            width: px(10.0),
            rtl,
        };
        let glyphs = vec![
            glyph(10, 12, 0, true), // ل
            glyph(8, 10, 1, true),  // ب
            glyph(7, 8, 2, true),   // space, right to left here
            glyph(5, 6, 3, false),  // h
            glyph(6, 7, 4, false),  // i
            glyph(4, 5, 5, true),   // space
            glyph(2, 4, 6, true),   // ن
            glyph(0, 2, 7, true),   // ع
        ];
        InputLayout {
            content: "عن hi بل".to_string(),
            lines: vec![InputLine { range: 0..12, shaped: ShapedLine::default(), rtl: true, x: px(0.0), glyphs }],
            line_height: px(20.0),
            width: px(80.0),
            origin: point(px(0.0), px(0.0)),
            placeholder: false,
            probe_lines: Vec::new(),
        }
    }

    fn x_of(layout: &InputLayout, offset: usize, affinity: Affinity) -> f32 {
        f32::from(SmartInput::caret_x(layout, 0, offset, affinity))
    }

    #[test]
    fn the_caret_stays_with_the_english_word_being_edited() {
        let layout = mixed_line();
        // After typing (or Backspacing in) "hi", the caret stands right of the "i", where the
        // English word ends, not on the other side of the English phrase.
        assert_eq!(x_of(&layout, 7, Affinity::Before), 50.0);
        // The same offset belonging to the space after it is the other visual place.
        assert_eq!(x_of(&layout, 7, Affinity::After), 30.0);
        // Inside the Arabic words the two agree.
        assert_eq!(x_of(&layout, 2, Affinity::Before), 70.0);
        assert_eq!(x_of(&layout, 2, Affinity::After), 70.0);
        // Line ends.
        assert_eq!(x_of(&layout, 0, Affinity::After), 80.0);
        assert_eq!(x_of(&layout, 12, Affinity::Before), 0.0);
    }

    #[test]
    fn arrows_cross_one_character_on_screen_in_their_direction() {
        let layout = mixed_line();
        // Walk left from the line start (right edge) to its end (left edge).
        let mut at = (0, Affinity::After);
        let mut xs = vec![x_of(&layout, at.0, at.1)];
        while let Some(next) = SmartInput::visual_step(&layout, at.0, at.1, false) {
            at = next;
            xs.push(x_of(&layout, at.0, at.1));
        }
        assert_eq!(xs, vec![80.0, 70.0, 60.0, 50.0, 40.0, 30.0, 20.0, 10.0, 0.0]);
        assert_eq!(at, (12, Affinity::Before));
        // And back to the right, through the English word in the other direction.
        let mut xs = vec![x_of(&layout, at.0, at.1)];
        while let Some(next) = SmartInput::visual_step(&layout, at.0, at.1, true) {
            at = next;
            xs.push(x_of(&layout, at.0, at.1));
        }
        assert_eq!(xs, vec![0.0, 10.0, 20.0, 30.0, 40.0, 50.0, 60.0, 70.0, 80.0]);
        assert_eq!(at, (0, Affinity::After));
    }

    #[test]
    fn a_space_typed_after_an_english_word_keeps_the_caret_at_the_word() {
        let layout = mixed_line();
        // Typed "hi " (offset 8, after the space): the space is laid out right to left, on the
        // far side of the English word, but the caret stays at the word's end, where the next
        // English letter will appear.
        assert_eq!(x_of(&layout, 8, Affinity::Typed), 50.0);
        assert!(!SmartInput::caret_direction(&layout, &layout.lines[0], 8, Affinity::Typed));
        // Moving with the arrows, the same offset is the space's own edge.
        assert_eq!(x_of(&layout, 8, Affinity::Before), 20.0);
        assert!(SmartInput::caret_direction(&layout, &layout.lines[0], 8, Affinity::Before));
        // After a letter, typing behaves as `Before`.
        assert_eq!(x_of(&layout, 7, Affinity::Typed), 50.0);
        assert_eq!(x_of(&layout, 4, Affinity::Typed), x_of(&layout, 4, Affinity::Before));
    }

    #[test]
    fn the_caret_can_stand_between_letters_drawn_as_one() {
        let glyph = |end: usize, rtl: bool| CaretGlyph { start: 0, end, x: px(10.0), width: px(20.0), rtl };
        let parts = |g: CaretGlyph, text: &str| -> Vec<(usize, usize, f32, f32)> {
            letters_of(g, text).iter().map(|g| (g.start, g.end, f32::from(g.x), f32::from(g.width))).collect()
        };
        // The lam of "لا" is the right half, the f of "fi" the left one.
        assert_eq!(parts(glyph(4, true), "لا"), [(0, 2, 20.0, 10.0), (2, 4, 10.0, 10.0)]);
        assert_eq!(parts(glyph(2, false), "fi"), [(0, 1, 10.0, 10.0), (1, 2, 20.0, 10.0)]);
        // A letter with its vowel mark is one, and what nobody sees has no place of its own.
        assert_eq!(parts(glyph(4, true), "بَ"), [(0, 4, 10.0, 20.0)]);
        assert_eq!(parts(glyph(5, true), "ب\u{200F}"), [(0, 5, 10.0, 20.0)]);
    }

    #[test]
    fn a_click_puts_the_caret_where_it_was_clicked() {
        let layout = mixed_line();
        for click in [3.0, 18.0, 27.0, 33.0, 48.0, 52.0, 79.0] {
            let (offset, affinity) = SmartInput::offset_on_line(&layout, 0, px(click));
            let x = x_of(&layout, offset, affinity);
            assert!((x - click).abs() <= 5.0, "click at {click} put the caret at {x}");
        }
    }

    #[test]
    fn at_a_soft_wrap_the_caret_can_stay_at_the_end_of_the_first_line() {
        let mut layout = mixed_line();
        let mut second = layout.lines[0].clone();
        second.range = 12..12;
        second.glyphs.clear();
        layout.lines[0].range = 0..12;
        layout.lines.push(second);
        assert_eq!(SmartInput::line_index(&layout, 12, Affinity::Before), 0);
        assert_eq!(SmartInput::line_index(&layout, 12, Affinity::After), 1);
    }
}

#[cfg(test)]
mod tests {
    use super::{backspace_start, next_cluster, next_word, previous_cluster, previous_word, underline_range, word_around};
    use gpui::{Font, FontFeatures, FontStyle, FontWeight, TextRun, black};

    #[test]
    fn arrows_step_over_a_letter_with_all_its_diacritics() {
        // بَّ = beh + fatha + shadda; שָׁ = shin + qamats + shin dot.
        let t = "بَّا שָׁל";
        assert_eq!(next_cluster(t, 0), "بَّ".len());
        assert_eq!(previous_cluster(t, "بَّ".len()), 0);
        let shin = "بَّا ".len();
        assert_eq!(next_cluster(t, shin), shin + "שָׁ".len());
        // Cantillation is part of the cluster too.
        let g = "רֵ֖א";
        assert_eq!(next_cluster(g, 0), "רֵ֖".len());
    }

    #[test]
    fn backspace_removes_one_diacritic_at_a_time() {
        let t = "בָּ";
        let end = t.len();
        // dagesh first, then qamats, then the letter.
        let s1 = backspace_start(t, end);
        assert_eq!(&t[s1..end], "\u{05BC}");
        let t2 = &t[..s1];
        let s2 = backspace_start(t2, t2.len());
        assert_eq!(&t2[s2..], "\u{05B8}");
        let t3 = &t2[..s2];
        assert_eq!(backspace_start(t3, t3.len()), 0);
        // Emoji sequences go as a whole, skin tone and ZWJ included.
        let e = "hi 👩🏽‍💻";
        assert_eq!(backspace_start(e, e.len()), 3);
    }

    #[test]
    fn software_keyboard_deletions_match_the_hardware_keys() {
        use super::ime_deletion;
        for cluster in ["1️⃣", "👨‍👩‍👧", "👩🏽‍💻", "🇮🇱", "क्ष"] {
            let line = format!("שלום{cluster}ok");
            let start = "שלום".len();
            let end = start + cluster.len();
            let last = line[..end].char_indices().next_back().unwrap().0;
            assert_eq!(ime_deletion(&line, last..end, end), start..end);
            assert_eq!(
                ime_deletion(
                    &line,
                    start..start + cluster.chars().next().unwrap().len_utf8(),
                    start
                ),
                start..end
            );
        }
        let text = "بَّ";
        let mark = text.char_indices().next_back().unwrap().0;
        assert_eq!(ime_deletion(text, mark..text.len(), text.len()), mark..text.len());
    }

    #[test]
    fn word_steps_skip_spaces() {
        let t = "مرحبا  بكم hello";
        assert_eq!(next_word(t, 0), "مرحبا".len());
        assert_eq!(previous_word(t, t.len()), "مرحبا  بكم ".len());
        assert_eq!(previous_word(t, "مرحبا  بكم".len()), "مرحبا  ".len());
    }

    /// The pieces successive word deletions take off the end of `t`.
    fn deleted_words(t: &str) -> Vec<String> {
        let mut t = t.to_string();
        let mut out = Vec::new();
        while !t.is_empty() {
            let start = previous_word(&t, t.len());
            out.push(t[start..].to_string());
            t.truncate(start);
        }
        out
    }

    #[test]
    fn words_end_where_the_writing_direction_or_punctuation_changes() {
        // An Arabic word typed into an English one is a word of its own ...
        assert_eq!(deleted_words("eعديb"), ["b", "عدي", "e"]);
        let caret = "eعدي".len();
        assert_eq!(previous_word("eعديb", caret), 1);
        assert_eq!(next_word("eعديb", 1), caret);
        // ... digits and inner joiners belong to their word ...
        assert_eq!(deleted_words("iPhone15 don't e-mail"), ["e-mail", "don't ", "iPhone15 "]);
        assert_eq!(deleted_words("عدد٣ قطع"), ["قطع", "عدد٣ "]);
        // ... punctuation and each emoji are words of their own, diacritics stay on their letter.
        assert_eq!(deleted_words("hello, world!"), ["!", "world", ", ", "hello"]);
        assert_eq!(deleted_words("يا 🎉🎉"), ["🎉", "🎉", "يا "]);
        assert_eq!(deleted_words("مَرْحَبًا"), ["مَرْحَبًا"]);
        assert_eq!(deleted_words("👨‍👩‍👧 ok"), ["ok", "👨‍👩‍👧 "]);
        // A hyphen before a number is not inside a word: "ב-10" is "ב", "-", "10".
        assert_eq!(deleted_words("ב-10"), ["10", "-", "ב"]);
    }

    #[test]
    fn a_box_of_one_line_takes_line_breaks_as_spaces() {
        assert_eq!(super::one_line("سهرة\r\nmusic\n"), "سهرة music");
        assert_eq!(super::one_line("a\nb\rc"), "a b c");
    }

    #[test]
    fn a_double_click_selects_the_word_it_is_on() {
        let word = |text: &'static str, at: &str| &text[word_around(text, text.find(at).unwrap())];
        assert_eq!(word("say hello there", "hello"), "hello");
        assert_eq!(word("say hello there", "o there"), "hello");
        assert_eq!(word("say  hello", " hello"), "  ");
        assert_eq!(word("عندي meeting بكرة", "m"), "meeting");
        assert_eq!(word("عندي meeting بكرة", "ة"), "بكرة");
        assert_eq!(word("iPhone15 pro", "5"), "iPhone15");
        assert_eq!(word("don't stop", "t"), "don't");
        assert_eq!(word_around("", 0), 0..0);
        assert_eq!(word_around("hi", 2), 2..2);
    }

    #[test]
    fn composition_underline_splits_runs() {
        let font = Font {
            family: "x".into(),
            features: FontFeatures::default(),
            fallbacks: None,
            weight: FontWeight::NORMAL,
            style: FontStyle::Normal,
        };
        let run = TextRun { len: 10, font, color: black(), background_color: None, underline: None, strikethrough: None };
        let out = underline_range(vec![run], 3..6);
        assert_eq!(out.iter().map(|r| r.len).collect::<Vec<_>>(), vec![3, 3, 4]);
        assert!(out[1].underline.is_some() && out[0].underline.is_none());
    }
}
