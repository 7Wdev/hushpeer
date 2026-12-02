//! Unthrottled, display-Hz-native precision vertical scrollbar for both `ListState` and `ScrollHandle`.
//!
//! - Runs at the display's full hardware VSync refresh rate (60Hz, 120Hz, 144Hz, 240Hz, 360Hz+)
//!   with zero artificial FPS clamping on drags or hover transitions.
//! - Decouples visual track corner insets (`inset_top`, `inset_bottom`) from the underlying scroll
//!   viewport so dragging 0%..100% reaches the exact top pixel and exact bottom pixel with zero
//!   dead margin, and cleanly re-engages `FollowMode::Tail` at 100% on bottom-aligned chat lists.

use gpui::{
    App, Bounds, ContentMask, CursorStyle, DispatchPhase, Element, ElementId, FollowMode,
    GlobalElementId, Hitbox, HitboxBehavior, InspectorElementId, LayoutId, ListOffset, ListState,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, Pixels, Position, Rgba,
    ScrollHandle, Style, Window, fill, point, px, relative, size,
};
use gpui_kit_material::motion::{self, MotionToken};
use gpui_kit_material::theme::blend;
use std::{cell::Cell, rc::Rc};

#[derive(Clone)]
pub enum ScrollTarget {
    List(ListState),
    Handle(ScrollHandle),
}

impl ScrollTarget {
    fn metrics(&self) -> (f32, f32, f32) {
        match self {
            Self::List(list) => {
                let vp_h = f32::from(list.viewport_bounds().size.height).max(0.0);
                let max_s = f32::from(list.max_offset_for_scrollbar().y).max(0.0);
                let cur_s = (-f32::from(list.scroll_px_offset_for_scrollbar().y)).clamp(0.0, max_s);
                (vp_h, max_s, cur_s)
            }
            Self::Handle(handle) => {
                let vp_h = f32::from(handle.bounds().size.height).max(0.0);
                let max_s = f32::from(handle.max_offset().y).max(0.0);
                let cur_s = (-f32::from(handle.offset().y)).clamp(0.0, max_s);
                (vp_h, max_s, cur_s)
            }
        }
    }

    fn start_drag(&self) {
        if let Self::List(list) = self {
            list.scrollbar_drag_started();
        }
    }

    fn end_drag(&self) {
        if let Self::List(list) = self {
            list.scrollbar_drag_ended();
        }
    }

    fn set_fraction(&self, frac: f32, max_scroll: f32) {
        let f = frac.clamp(0.0, 1.0);
        let target_y = f * max_scroll;
        match self {
            Self::List(list) => {
                if f <= 0.0001 || target_y <= 0.5 {
                    list.scroll_to(ListOffset {
                        item_ix: 0,
                        offset_in_item: px(0.0),
                    });
                } else if f >= 0.9999 || target_y >= max_scroll - 0.5 {
                    list.set_follow_mode(FollowMode::Tail);
                    list.scroll_to_end();
                } else {
                    list.set_offset_from_scrollbar(point(px(0.0), px(-target_y)));
                }
            }
            Self::Handle(handle) => {
                let y = if f <= 0.0001 || target_y <= 0.5 {
                    0.0
                } else if f >= 0.9999 || target_y >= max_scroll - 0.5 {
                    max_scroll
                } else {
                    target_y
                };
                handle.set_offset(point(handle.offset().x, px(-y)));
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct DragStateInner {
    dragging: bool,
    hovered: bool,
    grab_offset: f32,
    drag_max_scroll: f32,
}

#[derive(Clone, Default)]
struct DragState(Rc<Cell<DragStateInner>>);

type InteractCallback = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct PrecisionScrollbar {
    id: ElementId,
    target: ScrollTarget,
    track_width: f32,
    thumb_width_idle: f32,
    thumb_width_active: f32,
    min_thumb_len: f32,
    inset_top: f32,
    inset_bottom: f32,
    right_margin: f32,
    always_visible: bool,
    thumb_idle: Rgba,
    thumb_hover: Rgba,
    thumb_active: Rgba,
    track_hover: Rgba,
    on_interact: Option<InteractCallback>,
}

impl PrecisionScrollbar {
    pub fn list(id: impl Into<ElementId>, list: &ListState) -> Self {
        Self::new(id, ScrollTarget::List(list.clone()))
    }

    pub fn handle(id: impl Into<ElementId>, handle: &ScrollHandle) -> Self {
        Self::new(id, ScrollTarget::Handle(handle.clone()))
    }

    fn new(id: impl Into<ElementId>, target: ScrollTarget) -> Self {
        Self {
            id: id.into(),
            target,
            track_width: 12.0,
            thumb_width_idle: 5.0,
            thumb_width_active: 7.5,
            min_thumb_len: 36.0,
            inset_top: 10.0,
            inset_bottom: 10.0,
            right_margin: 3.0,
            always_visible: true,
            thumb_idle: gpui::rgba(0xFFFFFF4D),
            thumb_hover: gpui::rgba(0xFFFFFFB8),
            thumb_active: gpui::rgba(0xFFFFFFFF),
            track_hover: gpui::rgba(0x00000000),
            on_interact: None,
        }
    }

    pub fn track_width(mut self, w: f32) -> Self {
        self.track_width = w.max(6.0);
        self
    }

    pub fn thumb_widths(mut self, idle: f32, active: f32) -> Self {
        self.thumb_width_idle = idle;
        self.thumb_width_active = active;
        self
    }

    pub fn min_thumb_len(mut self, len: f32) -> Self {
        self.min_thumb_len = len.max(18.0);
        self
    }

    pub fn vertical_insets(mut self, top: f32, bottom: f32) -> Self {
        self.inset_top = top.max(0.0);
        self.inset_bottom = bottom.max(0.0);
        self
    }

    pub fn right_margin(mut self, margin: f32) -> Self {
        self.right_margin = margin.max(0.0);
        self
    }

    pub fn always_visible(mut self, always: bool) -> Self {
        self.always_visible = always;
        self
    }

    pub fn colors(mut self, idle: Rgba, hover: Rgba, active: Rgba, track_hover: Rgba) -> Self {
        self.thumb_idle = idle;
        self.thumb_hover = hover;
        self.thumb_active = active;
        self.track_hover = track_hover;
        self
    }

    pub fn on_interact(mut self, cb: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        self.on_interact = Some(Rc::new(cb));
        self
    }
}

pub struct PrecisionScrollbarPrepaint {
    bar_hitbox: Option<Hitbox>,
    bar_bounds: Bounds<Pixels>,
    thumb_bounds: Bounds<Pixels>,
    track_top: f32,
    travel: f32,
    thumb_len: f32,
    max_scroll: f32,
    hover_t: f32,
    drag_t: f32,
    state: DragState,
}

impl Element for PrecisionScrollbar {
    type RequestLayoutState = ();
    type PrepaintState = PrecisionScrollbarPrepaint;

    fn id(&self) -> Option<ElementId> {
        Some(self.id.clone())
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.position = Position::Absolute;
        style.size.width = relative(1.0).into();
        style.size.height = relative(1.0).into();
        (window.request_layout(style, None, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let state = window
            .use_state(cx, |_, _| DragState::default())
            .read(cx)
            .clone();

        let (vp_h, max_scroll, cur_scroll) = self.target.metrics();
        let avail_h = f32::from(bounds.size.height);
        let track_len = (avail_h - self.inset_top - self.inset_bottom).max(0.0);
        if max_scroll <= 0.5 || vp_h <= 1.0 || track_len <= 16.0 {
            return PrecisionScrollbarPrepaint {
                bar_hitbox: None,
                bar_bounds: Bounds::default(),
                thumb_bounds: Bounds::default(),
                track_top: 0.0,
                travel: 0.0,
                thumb_len: 0.0,
                max_scroll: 0.0,
                hover_t: 0.0,
                drag_t: 0.0,
                state,
            };
        }

        let content_h = vp_h + max_scroll;
        let thumb_len = ((vp_h / content_h) * track_len).clamp(self.min_thumb_len, track_len);
        let travel = (track_len - thumb_len).max(0.0);
        let frac = (cur_scroll / max_scroll).clamp(0.0, 1.0);

        let track_top = f32::from(bounds.origin.y) + self.inset_top;
        let bar_x = f32::from(bounds.origin.x + bounds.size.width) - self.track_width;
        let bar_bounds = Bounds::new(
            point(px(bar_x), px(track_top)),
            size(px(self.track_width), px(track_len)),
        );

        let inner = state.0.get();
        let active_target = if inner.dragging || inner.hovered { 1.0 } else { 0.0 };
        let width_t = motion::token_value(
            (self.id.clone(), "sb-w"),
            active_target,
            MotionToken::FastSpatial,
            window,
            cx,
        );
        let hover_t = motion::token_value(
            (self.id.clone(), "sb-h"),
            active_target,
            MotionToken::FastEffects,
            window,
            cx,
        )
        .clamp(0.0, 1.0);
        let drag_t = motion::token_value(
            (self.id.clone(), "sb-d"),
            if inner.dragging { 1.0 } else { 0.0 },
            MotionToken::FastEffects,
            window,
            cx,
        )
        .clamp(0.0, 1.0);
        let thumb_w = (self.thumb_width_idle
            + (self.thumb_width_active - self.thumb_width_idle) * width_t)
            .clamp(self.thumb_width_idle.min(self.thumb_width_active), self.track_width);
        let thumb_x = f32::from(bounds.origin.x + bounds.size.width) - self.right_margin - thumb_w;
        let thumb_y = track_top + frac * travel;
        let thumb_bounds = Bounds::new(point(px(thumb_x), px(thumb_y)), size(px(thumb_w), px(thumb_len)));

        let bar_hitbox = window.with_content_mask(Some(ContentMask { bounds: bar_bounds }), |window| {
            window.insert_hitbox(bar_bounds, HitboxBehavior::Normal)
        });

        PrecisionScrollbarPrepaint {
            bar_hitbox: Some(bar_hitbox),
            bar_bounds,
            thumb_bounds,
            track_top,
            travel,
            thumb_len,
            max_scroll,
            hover_t,
            drag_t,
            state,
        }
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        _: &mut App,
    ) {
        let Some(bar_hitbox) = prepaint.bar_hitbox.clone() else {
            return;
        };

        let inner = prepaint.state.0.get();
        let show_thumb = self.always_visible || prepaint.hover_t > 0.01 || inner.dragging;
        if inner.hovered || inner.dragging {
            window.set_cursor_style(CursorStyle::PointingHand, &bar_hitbox);
        }

        if prepaint.hover_t > 0.005 && self.track_hover.a > 0.001 {
            window.paint_quad(
                fill(
                    prepaint.bar_bounds,
                    self.track_hover.opacity(prepaint.hover_t),
                )
                .corner_radii(px(self.track_width * 0.5)),
            );
        }
        if show_thumb {
            let base_col = blend(self.thumb_idle, self.thumb_hover, prepaint.hover_t);
            let thumb_col = blend(base_col, self.thumb_active, prepaint.drag_t);
            let thumb_col = if self.always_visible {
                thumb_col
            } else {
                thumb_col.opacity(prepaint.hover_t.max(prepaint.drag_t))
            };
            let r = (f32::from(prepaint.thumb_bounds.size.width) * 0.5).max(2.0);
            window.paint_quad(fill(prepaint.thumb_bounds, thumb_col).corner_radii(px(r)));
        }

        let view_id = window.current_view();
        let track_top = prepaint.track_top;
        let travel = prepaint.travel;
        let thumb_len = prepaint.thumb_len;
        let max_scroll = prepaint.max_scroll;
        let thumb_bounds = prepaint.thumb_bounds;

        // 1. Mouse Down: grab thumb or jump track cleanly (0%..100% exact reach!)
        {
            let state = prepaint.state.clone();
            let target = self.target.clone();
            let bar_hitbox = bar_hitbox.clone();
            let on_interact = self.on_interact.clone();
            window.on_mouse_event(move |event: &MouseDownEvent, phase, window, cx| {
                if !phase.bubble()
                    || event.button != MouseButton::Left
                    || !bar_hitbox.is_hovered(window)
                {
                    return;
                }
                cx.stop_propagation();
                if let Some(cb) = &on_interact {
                    cb(window, cx);
                }
                let mouse_y = f32::from(event.position.y);
                let thumb_top = f32::from(thumb_bounds.origin.y);
                let on_thumb = mouse_y >= thumb_top && mouse_y <= thumb_top + thumb_len;
                let grab_offset = if on_thumb {
                    mouse_y - thumb_top
                } else {
                    thumb_len * 0.5
                };
                target.start_drag();
                let mut s = state.0.get();
                s.dragging = true;
                s.hovered = true;
                s.grab_offset = grab_offset;
                s.drag_max_scroll = max_scroll;
                state.0.set(s);

                if !on_thumb && travel > 0.0 {
                    let frac = ((mouse_y - track_top - grab_offset) / travel).clamp(0.0, 1.0);
                    target.set_fraction(frac, max_scroll);
                }
                cx.notify(view_id);
            });
        }

        // 2. Mouse Move: zero-throttle native display-Hz drag tracking (capture phase so overlays
        //    never steal an active drag) + hover highlight (bubble phase when idle)
        {
            let state = prepaint.state.clone();
            let target = self.target.clone();
            let bar_hitbox = bar_hitbox.clone();
            let on_interact = self.on_interact.clone();
            window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                let mut s = state.0.get();
                if s.dragging {
                    if phase != DispatchPhase::Capture {
                        return;
                    }
                    if !event.dragging() {
                        target.end_drag();
                        s.dragging = false;
                        state.0.set(s);
                        cx.notify(view_id);
                        return;
                    }
                    cx.stop_propagation();
                    if let Some(cb) = &on_interact {
                        cb(window, cx);
                    }
                    let mouse_y = f32::from(event.position.y);
                    let eff_max = if s.drag_max_scroll > 0.0 {
                        s.drag_max_scroll
                    } else {
                        max_scroll
                    };
                    let frac = if travel > 0.0 {
                        ((mouse_y - track_top - s.grab_offset) / travel).clamp(0.0, 1.0)
                    } else {
                        0.0
                    };
                    target.set_fraction(frac, eff_max);
                    cx.notify(view_id);
                } else if phase.bubble() {
                    let now_hovered = bar_hitbox.is_hovered(window);
                    if now_hovered != s.hovered {
                        s.hovered = now_hovered;
                        state.0.set(s);
                        cx.notify(view_id);
                    }
                }
            });
        }

        // 3. Mouse Up: release scrollbar drag cleanly in capture phase regardless of hovered overlay
        {
            let state = prepaint.state.clone();
            let target = self.target.clone();
            window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                    return;
                }
                let mut s = state.0.get();
                if s.dragging {
                    cx.stop_propagation();
                    target.end_drag();
                    s.dragging = false;
                    state.0.set(s);
                    cx.notify(view_id);
                }
            });
        }
    }
}
