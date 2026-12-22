//! Root HushpeerApp view: adaptive multiplatform shell (<640px NavigationBar,
//! 640..1040px NavigationRail + 2-pane, >=1040px NavigationRail + 3-pane)
//! with M3 Expressive motion, attachments, emoji picker, and rich pointer gestures.

use crate::call_ui::{render_minimized_call_bar, render_voice_call_overlay};
use crate::camera_ui::{CameraCaptureState, render_camera_overlay, write_live_snapshot_png};
use crate::dialogs::{
    render_add_contacts_dialog, render_forward_message_dialog, render_invite_link_dialog,
    render_new_chat_dialog, render_read_receipts_dialog,
};
use crate::frame_pace;
use crate::info_drawer::render_info_drawer;
use crate::lru_strings::SharedStringCache;
use crate::media_lightbox::render_media_lightbox_overlay;
use crate::settings_page::render_settings_page;
use crate::sidebar::{render_chat_context_menu_overlay, render_sidebar};
use crate::theme_state::{FEATURED_WORLDS, ThemeController};
use crate::timeline::render_timeline_pane;
use gpui::{prelude::*, *};
use gpui_kit::base::input::{InputEvent, InputState};
use gpui_kit_material::color::ColorRole;
use gpui_kit_material::icons::Symbol;
use gpui_kit_material::motion::{self, MotionScheme};
use gpui_kit_material::prelude::*;
use gpui_kit_material::theme::{blend, color};
use gpui_kit_material::tokens::elevation;
use hushpeer_core::{
    AttachmentData, ChatFilter, ChatStore, ComposerFxMode, ConvId, ConvKind, DeliveryState,
    FunkyStyle, MsgId, MuteDuration, UserId, create_seeded_store, format_bytes, load_state,
    save_state, search_conversation,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Supported audio playback speeds (`1x`, `1.5x`, `2x`) for listening to voice recordings.
pub const VOICE_PLAYBACK_SPEEDS: [f32; 3] = [1.0, 1.5, 2.0];

pub fn voice_speed_label(idx: usize) -> &'static str {
    match idx % VOICE_PLAYBACK_SPEEDS.len() {
        1 => "1.5×",
        2 => "2×",
        _ => "1×",
    }
}

const REPLY_VARIATIONS: [&str; 10] = [
    "Haha honestly same, love that vibe 🙌",
    "For real!! Let's definitely do that soon ☕",
    "No way 😂 tell me everything later",
    "Sounds super chill, I'm totally down ✨",
    "Wait that's actually such a good idea",
    "Just put some music on and relaxing now 🎧",
    "Haha I needed to hear that today tbh",
    "Count me in! Just say when 🌙",
    "So good!! Catch up properly tonight?",
    "Vibes are immaculate today ngl 😌",
];

#[derive(Clone, Debug)]
pub struct VoiceRecordingState {
    pub started_at: Instant,
    pub accumulated_ms: u64,
    pub paused: bool,
    pub mic: Option<std::sync::Arc<crate::mic_meter::MicMeter>>,
    pub preview_demo_voice: bool,
}

impl VoiceRecordingState {
    pub fn elapsed_ms(&self) -> u64 {
        if self.paused {
            self.accumulated_ms
        } else {
            self.accumulated_ms + self.started_at.elapsed().as_millis() as u64
        }
    }

    pub fn elapsed_secs(&self) -> u16 {
        (self.elapsed_ms() / 1000) as u16
    }

    pub fn elapsed_secs_f32(&self) -> f32 {
        if self.paused {
            (self.accumulated_ms as f32) * 0.001
        } else {
            (self.accumulated_ms as f32) * 0.001 + self.started_at.elapsed().as_secs_f32()
        }
    }

    pub fn live_voice_frame(&self) -> crate::mic_meter::MicVoiceFrame {
        let elapsed_sec = self.elapsed_secs_f32();
        if let Some(mic) = &self.mic {
            mic.sample_frame(self.paused, self.preview_demo_voice, elapsed_sec)
        } else {
            crate::mic_meter::MicVoiceFrame {
                level: 0.0,
                band_low: 0.0,
                band_high: 0.0,
                phase_time: elapsed_sec,
                live_mic: false,
            }
        }
    }
}

#[derive(Clone, Debug)]
pub struct VoicePlaybackState {
    pub msg_id: MsgId,
    pub duration_sec: u16,
    pub base_elapsed_ms: f32,
    pub last_started_at: Instant,
    pub playing: bool,
    pub seq: u64,
}

impl VoicePlaybackState {
    /// Continuous wall-clock playback position for native display-Hz playhead rendering (60/120/240/360Hz+).
    pub fn live_elapsed_ms(&self, speed: f32) -> f32 {
        let total = (self.duration_sec.max(1) as f32) * 1000.0;
        let ms = if self.playing {
            self.base_elapsed_ms + (self.last_started_at.elapsed().as_secs_f32() * 1000.0 * speed)
        } else {
            self.base_elapsed_ms
        };
        ms.clamp(0.0, total)
    }
}

#[derive(Clone, Debug)]
pub struct VideoPlaybackState {
    pub msg_id: MsgId,
    pub duration_sec: u16,
    pub base_elapsed_ms: f32,
    pub last_started_at: Instant,
    pub playing: bool,
}

impl VideoPlaybackState {
    pub fn live_elapsed_ms(&self) -> f32 {
        let total = (self.duration_sec.max(1) as f32) * 1000.0;
        let ms = if self.playing {
            self.base_elapsed_ms + (self.last_started_at.elapsed().as_secs_f32() * 1000.0)
        } else {
            self.base_elapsed_ms
        };
        if self.playing && total > 1.0 {
            ms % total
        } else {
            ms.clamp(0.0, total)
        }
    }

    pub fn progress(&self) -> f32 {
        let total = (self.duration_sec.max(1) as f32) * 1000.0;
        (self.live_elapsed_ms() / total).clamp(0.0, 1.0)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ScrubTarget {
    Voice { msg_id: MsgId, duration_sec: u16 },
    Video { msg_id: MsgId, duration_sec: u16 },
}

#[derive(Clone, Copy, Debug)]
pub struct ActiveScrubDrag {
    pub target: ScrubTarget,
    pub origin_x: f32,
    pub width: f32,
}

#[derive(Clone, Debug)]
pub enum LightboxMedia {
    Photo {
        path: String,
        name: String,
        size_label: String,
        is_out: bool,
    },
    Video {
        path: String,
        name: String,
        size_label: String,
        duration_sec: u16,
    },
}

#[derive(Clone, Debug)]
pub struct MediaLightboxState {
    pub msg_id: MsgId,
    pub media: LightboxMedia,
    pub zoom: f32,
    pub pan_x: f32,
    pub pan_y: f32,
    pub dragging_pan: Option<(f32, f32, f32, f32)>,
}

/// Display-Hz-independent smooth scroll integrator for both mouse wheels and precision trackpads.
#[derive(Clone, Debug, Default)]
pub struct SmoothScrollState {
    /// Remaining scroll distance in pixels (+ = scroll down, - = scroll up).
    pub remaining_y: f32,
    /// Wall-clock timestamp of the previous VSync step so speed is identical on 60Hz, 144Hz, 240Hz, or 360Hz+.
    pub last_tick: Option<Instant>,
    /// Exponential decay responsiveness (1/s): ~16.5 for silky mouse wheel glide, ~50.0 for crisp trackpad micro-smoothing.
    pub responsiveness: f32,
}

impl SmoothScrollState {
    #[inline]
    pub fn cancel(&mut self) {
        self.remaining_y = 0.0;
        self.last_tick = None;
    }

    /// Accumulates mouse wheel (`Lines`) or precision trackpad (`Pixels`) input and schedules next VSync frame.
    pub fn enqueue<T: 'static>(
        &mut self,
        delta: ScrollDelta,
        window: &mut Window,
        cx: &mut Context<T>,
    ) {
        let (impulse_down, resp) = match delta {
            ScrollDelta::Lines(d) => {
                // High-res free-spin mice / fractional wheel touchpads send sub-line packets;
                // standard detented mouse wheels send whole notches (typically ±3 lines on Windows).
                let r = if d.y.abs() < 0.9 { 38.0_f32 } else { 16.5_f32 };
                (-d.y * 36.0, r)
            }
            ScrollDelta::Pixels(d) => (-f32::from(d.y), 50.0_f32),
        };
        if impulse_down.abs() < 0.001 {
            return;
        }
        // Instant snappy reversal when changing scroll direction mid-glide
        if self.remaining_y != 0.0 && self.remaining_y.signum() != impulse_down.signum() {
            self.remaining_y = 0.0;
        }
        self.remaining_y = (self.remaining_y + impulse_down).clamp(-2800.0, 2800.0);
        self.responsiveness = resp;
        if self.last_tick.is_none() {
            self.last_tick = Some(Instant::now());
        }
        frame_pace::request_vsync_frame(window, cx);
        cx.notify();
    }

    /// Advances a `ScrollHandle` smoothly by exact wall-clock `dt` at native display VSync Hz.
    pub fn step_scroll_handle<T: 'static>(
        &mut self,
        handle: &ScrollHandle,
        window: &mut Window,
        cx: &Context<T>,
    ) {
        if self.remaining_y.abs() < 0.05 {
            self.cancel();
            return;
        }
        let dt = frame_pace::sample_dt(&mut self.last_tick);
        let resp = self.responsiveness.max(10.0);
        let alpha = frame_pace::exp_decay_alpha(resp, dt);
        let step = if self.remaining_y.abs() < 0.35 {
            let rest = self.remaining_y;
            self.remaining_y = 0.0;
            rest
        } else {
            let s = self.remaining_y * alpha;
            self.remaining_y -= s;
            s
        };

        let max_scroll = f32::from(handle.max_offset().y).max(0.0);
        if max_scroll <= 0.5 {
            self.cancel();
            return;
        }
        let cur_x = handle.offset().x;
        let cur_y = (-f32::from(handle.offset().y)).clamp(0.0, max_scroll);
        let next_y = (cur_y + step).clamp(0.0, max_scroll);

        if step < 0.0 && next_y <= 0.05 {
            handle.set_offset(point(cur_x, px(0.0)));
            self.remaining_y = 0.0;
        } else if step > 0.0 && next_y >= max_scroll - 0.5 {
            handle.set_offset(point(cur_x, px(-max_scroll)));
            self.remaining_y = 0.0;
        } else {
            handle.set_offset(point(cur_x, px(-next_y)));
        }

        if self.remaining_y.abs() >= 0.05 {
            frame_pace::request_vsync_frame(window, cx);
        } else {
            self.cancel();
        }
    }
}

#[derive(Clone, Debug)]
pub struct CallParticipant {
    pub user_id: UserId,
    pub name: String,
    pub initials: String,
    pub tone_slot: u8,
    pub muted: bool,
    pub speaking: bool,
}

#[derive(Clone, Debug)]
pub struct ActiveVoiceCall {
    pub conv_id: ConvId,
    pub title: String,
    pub is_group: bool,
    pub is_video: bool,
    pub camera_on: bool,
    pub started_at: Instant,
    pub connected: bool,
    pub muted: bool,
    pub speaker_on: bool,
    pub minimized: bool,
    pub participants: Vec<CallParticipant>,
    pub tick: u64,
    pub seq: u64,
}

impl ActiveVoiceCall {
    pub fn elapsed_secs(&self) -> u64 {
        if !self.connected {
            0
        } else {
            self.started_at.elapsed().as_secs()
        }
    }
}

#[derive(Clone, Debug)]
pub struct ContextMenuSnapshot {
    pub msg_id: MsgId,
    pub pos: Point<Pixels>,
    pub is_pinned: bool,
    pub is_outgoing: bool,
    pub can_edit: bool,
    pub can_forward: bool,
    pub read_hint: Option<SharedString>,
}

pub struct HushpeerApp {
    pub store: ChatStore,
    pub theme: ThemeController,
    pub theme_animating: bool,
    pub active_conv: ConvId,
    pub filter: ChatFilter,
    pub nav_tab: &'static str,
    pub chats_menu_open: bool,
    pub show_info_drawer: bool,
    pub settings_dialog_open: bool,
    pub settings_tab: SharedString,
    pub settings_scroll: ScrollHandle,
    pub mobile_in_chat: bool,

    pub search_query_state: Entity<InputState>,
    pub in_chat_search_open: bool,
    pub in_chat_search_state: Entity<InputState>,
    pub search_hits: Vec<usize>,
    pub search_cursor: usize,
    pub last_search_us: u64,

    pub composer_state: Entity<crate::smart_input::SmartInput>,
    pub composer_fx: ComposerFxMode,
    pub shoutout_lang_idx: usize,
    pub media_tray_open: bool,
    pub emoji_picker_open: bool,
    pub emoji_cat_idx: usize,
    pub emoji_search_state: Entity<InputState>,
    pub emoji_scroll: ScrollHandle,
    pub emoji_skin_tone: usize,
    pub recent_emojis: Vec<SharedString>,
    pub hovered_emoji: Option<(SharedString, SharedString)>,
    pub staged_attachments: Vec<AttachmentData>,
    pub reply_to: Option<MsgId>,
    pub last_reply_preview: Option<(String, String)>,
    pub editing_msg: Option<(ConvId, MsgId)>,
    pub last_edit_preview: Option<String>,
    pub forward_dialog_msg: Option<(ConvId, MsgId)>,
    pub forward_selected_convs: Vec<ConvId>,
    pub read_receipts_dialog_msg: Option<(ConvId, MsgId)>,

    pub animated_after_msg_id: u32,
    pub fresh_msg_times: HashMap<u32, Instant>,
    pub conv_switch_seq: u64,
    pub menu_open_seq: u64,
    pub send_pulse_seq: u64,
    pub last_typer_info: Option<(String, u8, String)>,
    pub context_menu: Option<(MsgId, Point<Pixels>)>,
    pub last_context_menu: Option<ContextMenuSnapshot>,
    pub chat_context_menu: Option<(ConvId, Point<Pixels>)>,
    pub last_chat_context_menu: Option<(ConvId, Point<Pixels>)>,
    pub chat_context_mute_expanded: bool,
    pub chat_ctx_seq: u64,
    pub info_media_tab: usize,
    pub quick_react_burst: Option<(MsgId, u64, Instant)>,
    pub active_swipe: Option<(MsgId, f32, f32)>,
    /// Direction a message may be swiped in: +1 (received, to the right) or -1 (sent, left).
    pub swipe_sign: f32,
    pub press_hold_seq: u64,
    pub active_press: Option<(u64, MsgId, Point<Pixels>)>,

    pub voice_playback: Option<VoicePlaybackState>,
    pub voice_playback_speed_idx: usize,
    pub voice_play_seq: u64,
    pub video_playback: Option<VideoPlaybackState>,
    pub active_scrub_drag: Option<ActiveScrubDrag>,
    pub media_lightbox: Option<MediaLightboxState>,
    pub last_media_lightbox: Option<MediaLightboxState>,
    pub info_media_cache: Option<crate::info_drawer::InfoMediaCache>,
    pub voice_recording: Option<VoiceRecordingState>,
    pub voice_rec_seq: u64,

    pub active_call: Option<ActiveVoiceCall>,
    pub call_seq: u64,
    pub camera_capture: Option<CameraCaptureState>,
    pub preview_press_group: bool,

    pub timeline_list: ListState,
    pub timeline_lists: HashMap<ConvId, ListState>,
    pub smooth_scroll: SmoothScrollState,
    pub sidebar_smooth_scroll: SmoothScrollState,
    pub info_drawer_smooth_scroll: SmoothScrollState,
    pub settings_smooth_scroll: SmoothScrollState,
    pub composer_bar_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub last_timeline_pads: (f32, f32),
    pub sidebar_scroll: ScrollHandle,
    pub sidebar_last_sel_y: f32,
    pub info_drawer_scroll: ScrollHandle,
    pub string_cache: SharedStringCache,
    /// (conversation, message count) the writing-direction prior was last computed for.
    pub direction_prior_key: Option<(ConvId, usize)>,
    /// Rows the composer's tool buttons are arranged in (1: a row, 2: a grid, more: a column).
    pub composer_tool_rows: std::cell::Cell<usize>,
    /// One press probe per composer tool, set by the tool while it is held (button-group
    /// press effect, `composer.rs`).
    pub composer_tool_probes: Vec<std::rc::Rc<std::cell::Cell<bool>>>,
    /// Preview only: show page `n` of the style matrix instead of the app (`style_matrix.rs`).
    pub style_matrix_page: Option<usize>,
    /// Preview only: a running frame-time measurement (`--preview-menu=perf-<kind>`).
    pub perf_run: Option<PerfRun>,
    pub rendered_counter: Rc<Cell<usize>>,
    pub last_viewport_w: f32,
    pub last_viewport_h: f32,

    pub new_chat_dialog_open: bool,
    pub new_chat_is_group: bool,
    pub dialog_name_state: Entity<InputState>,
    pub dialog_desc_state: Entity<InputState>,
    pub dialog_selected_members: Vec<UserId>,

    pub invite_link_dialog_open: bool,
    pub invite_link_copied: bool,
    pub add_contacts_dialog_open: bool,
    pub add_contacts_selected: Vec<UserId>,
    pub header_shape_step: usize,
    pub constellation_anim_started: Option<Instant>,
    pub featured_world_idx: usize,
    pub auto_reply_enabled: bool,
    pub sound_notifications: bool,
    pub desktop_notifications: bool,
    pub read_receipts_enabled: bool,
    pub typing_indicators_enabled: bool,
    pub reply_variation_step: usize,
}

/// Breakpoint below which Hushpeer switches to animated single-pane compact navigation.
pub const COMPACT_BREAKPOINT_PX: f32 = 780.0;

/// Fluid sidebar width for 2-pane / 3-pane desktop layouts so the chat pane always has generous room.
pub fn sidebar_width_for(vp_w: f32) -> f32 {
    if vp_w < 980.0 { 276.0 } else { 332.0 }
}

impl HushpeerApp {
    pub fn new(initial_theme: ThemeController, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let mut store = create_seeded_store(560.0);
        let loaded_prefs = load_state(&mut store, 560.0);
        // The person's own writing-direction learning, kept beside the state.
        crate::bidi::init_learning(crate::bidi::default_learning_path());
        let theme = loaded_prefs
            .map(ThemeController::from_prefs)
            .unwrap_or(initial_theme);

        if loaded_prefs.is_some() {
            gpui_kit_material::theme::advance_component_theme(
                theme.scheme(),
                theme.scale,
                window,
                cx,
            );
        }

        let active_conv = store.convs.first().map(|c| c.id).unwrap_or(ConvId(1));
        let initial_msg_count = store.conv(active_conv).map_or(0, |c| c.messages.len());
        let animated_after_msg_id = store.max_msg_id();

        let timeline_list = Self::build_timeline_list(initial_msg_count, cx);
        let mut timeline_lists = HashMap::new();
        timeline_lists.insert(active_conv, timeline_list.clone());

        let search_query_state = cx.new(|cx| InputState::new(window, cx).placeholder("Search chats"));
        let in_chat_search_state =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search in conversation..."));
        let composer_state = cx.new(|cx| {
            crate::smart_input::SmartInput::new(cx)
                .placeholder("Message")
                .max_lines(6)
        });
        let emoji_search_state =
            cx.new(|cx| InputState::new(window, cx).placeholder("Search emojis..."));
        let dialog_name_state = cx.new(|cx| InputState::new(window, cx));
        let dialog_desc_state = cx.new(|cx| InputState::new(window, cx));

        cx.subscribe_in(&emoji_search_state, window, |this, state, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                let cur = state.read(cx).value().to_string();
                if let std::borrow::Cow::Owned(enc) = crate::encode_emojis_for_input(&cur) {
                    state.update(cx, |s, cx| s.set_value(enc, window, cx));
                }
                this.emoji_scroll.set_offset(point(px(0.0), px(0.0)));
                cx.notify();
            }
        })
        .detach();

        cx.subscribe_in(&dialog_name_state, window, |this, _, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit_new_chat_dialog(window, cx);
            }
        })
        .detach();

        cx.subscribe_in(&search_query_state, window, |_, state, event: &InputEvent, window, cx| {
            if matches!(event, InputEvent::Change) {
                let cur = state.read(cx).value().to_string();
                if let std::borrow::Cow::Owned(enc) = crate::encode_emojis_for_input(&cur) {
                    state.update(cx, |s, cx| s.set_value(enc, window, cx));
                }
                cx.notify();
            }
        })
        .detach();

        cx.subscribe_in(
            &in_chat_search_state,
            window,
            |this, state, event: &InputEvent, window, cx| {
                if matches!(event, InputEvent::Change | InputEvent::PressEnter { .. }) {
                    if matches!(event, InputEvent::Change) {
                        let cur = state.read(cx).value().to_string();
                        if let std::borrow::Cow::Owned(enc) = crate::encode_emojis_for_input(&cur) {
                            state.update(cx, |s, cx| s.set_value(enc, window, cx));
                        }
                    }
                    this.run_in_chat_search(cx);
                }
            },
        )
        .detach();

        // The composer draws emoji itself (colour font, flags), so its text is stored as typed;
        // no private-use emoji encoding is needed.
        cx.subscribe_in(
            &composer_state,
            window,
            |this, _state, event: &crate::smart_input::SmartInputEvent, window, cx| match event {
                crate::smart_input::SmartInputEvent::PressEnter => {
                    this.send_current_message(window, cx);
                }
                crate::smart_input::SmartInputEvent::Change
                | crate::smart_input::SmartInputEvent::Reflow => cx.notify(),
            },
        )
        .detach();

        Self {
            store,
            theme,
            theme_animating: false,
            active_conv,
            filter: ChatFilter::All,
            nav_tab: "all",
            chats_menu_open: true,
            show_info_drawer: false,
            settings_dialog_open: false,
            settings_tab: "appearance".into(),
            settings_scroll: ScrollHandle::new(),
            mobile_in_chat: false,
            search_query_state,
            in_chat_search_open: false,
            in_chat_search_state,
            search_hits: Vec::new(),
            search_cursor: 0,
            last_search_us: 0,
            composer_state,
            composer_fx: ComposerFxMode::Auto,
            shoutout_lang_idx: 0,
            media_tray_open: false,
            emoji_picker_open: false,
            emoji_cat_idx: 0,
            emoji_search_state,
            emoji_scroll: ScrollHandle::new(),
            emoji_skin_tone: 0,
            recent_emojis: vec![
                "❤️".into(),
                "🔥".into(),
                "😂".into(),
                "🙌".into(),
                "🥳".into(),
                "✨".into(),
                "👍".into(),
                "🎉".into(),
            ],
            hovered_emoji: None,
            staged_attachments: Vec::new(),
            reply_to: None,
            last_reply_preview: None,
            editing_msg: None,
            last_edit_preview: None,
            forward_dialog_msg: None,
            forward_selected_convs: Vec::new(),
            read_receipts_dialog_msg: None,
            animated_after_msg_id,
            fresh_msg_times: HashMap::new(),
            conv_switch_seq: 0,
            menu_open_seq: 0,
            send_pulse_seq: 0,
            last_typer_info: None,
            context_menu: None,
            last_context_menu: None,
            chat_context_menu: None,
            last_chat_context_menu: None,
            chat_context_mute_expanded: false,
            chat_ctx_seq: 0,
            info_media_tab: 0,
            quick_react_burst: None,
            active_swipe: None,
            swipe_sign: 1.0,
            press_hold_seq: 0,
            active_press: None,
            voice_playback: None,
            voice_playback_speed_idx: 0,
            voice_play_seq: 0,
            video_playback: None,
            active_scrub_drag: None,
            media_lightbox: None,
            last_media_lightbox: None,
            info_media_cache: None,
            voice_recording: None,
            voice_rec_seq: 0,
            active_call: None,
            call_seq: 0,
            camera_capture: None,
            preview_press_group: false,
            timeline_list,
            timeline_lists,
            smooth_scroll: SmoothScrollState::default(),
            sidebar_smooth_scroll: SmoothScrollState::default(),
            info_drawer_smooth_scroll: SmoothScrollState::default(),
            settings_smooth_scroll: SmoothScrollState::default(),
            composer_bar_bounds: Rc::new(Cell::new(None)),
            last_timeline_pads: (0.0, 0.0),
            sidebar_scroll: ScrollHandle::new(),
            sidebar_last_sel_y: 28.0,
            info_drawer_scroll: ScrollHandle::new(),
            string_cache: SharedStringCache::with_default_capacity(),
            direction_prior_key: None,
            composer_tool_rows: std::cell::Cell::new(1),
            composer_tool_probes: (0..4).map(|_| std::rc::Rc::default()).collect(),
            style_matrix_page: None,
            perf_run: None,
            rendered_counter: Rc::new(Cell::new(0)),
            last_viewport_w: 1220.0,
            last_viewport_h: 800.0,
            new_chat_dialog_open: false,
            new_chat_is_group: false,
            dialog_name_state,
            dialog_desc_state,
            dialog_selected_members: Vec::new(),
            invite_link_dialog_open: false,
            invite_link_copied: false,
            add_contacts_dialog_open: false,
            add_contacts_selected: Vec::new(),
            header_shape_step: 0,
            constellation_anim_started: None,
            featured_world_idx: 0,
            auto_reply_enabled: true,
            sound_notifications: true,
            desktop_notifications: true,
            read_receipts_enabled: true,
            typing_indicators_enabled: true,
            reply_variation_step: 0,
        }
    }

    pub fn current_wrap_width(&self) -> f32 {
        if self.last_viewport_w < COMPACT_BREAKPOINT_PX {
            (self.last_viewport_w - 64.0).max(240.0)
        } else {
            let sb_w = if self.chats_menu_open {
                sidebar_width_for(self.last_viewport_w) + 8.0
            } else {
                0.0
            };
            let drawer_w = if self.show_info_drawer && self.last_viewport_w >= 1100.0 {
                352.0
            } else {
                0.0
            };
            (self.last_viewport_w - 96.0 - sb_w - drawer_w - 64.0).max(280.0)
        }
    }

    fn build_timeline_list(count: usize, cx: &mut Context<Self>) -> ListState {
        let base = ListState::new(count, ListAlignment::Bottom, px(360.0));
        // Measure all items upfront for normal chats (< 250 msgs) so tall media/voice cards
        // never shift or jump after first paint; keep uniform hints for 50k stress chats.
        let list_state = if count < 250 {
            base.measure_all()
        } else {
            base.with_uniform_item_height(px(54.0))
        };
        list_state.set_follow_mode(FollowMode::Tail);
        let weak_self = cx.weak_entity();
        list_state.set_scroll_handler(move |_, _, cx| {
            let weak_self = weak_self.clone();
            cx.defer(move |cx| {
                let _ = weak_self.update(cx, |_, cx| cx.notify());
            });
        });
        list_state
    }

    fn mark_fresh_message(&mut self, msg_id: MsgId) {
        let now = Instant::now();
        self.fresh_msg_times
            .retain(|_, at| now.saturating_duration_since(*at) < Duration::from_secs(2));
        self.fresh_msg_times.insert(msg_id.0, now);
    }

    pub fn select_conversation(
        &mut self,
        conv_id: ConvId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let switching = self.active_conv != conv_id;
        let was_mobile_in_chat = self.mobile_in_chat;
        self.active_conv = conv_id;
        self.cancel_chat_smooth_scroll();
        self.info_drawer_smooth_scroll.cancel();
        self.info_drawer_scroll.set_offset(point(px(0.0), px(0.0)));
        self.last_timeline_pads = (0.0, 0.0);
        // Clear fresh-message animation timestamps so closing/reopening a chat never replays
        // entrance jumps on previously sent or received messages.
        self.fresh_msg_times.clear();
        self.animated_after_msg_id = self.store.max_msg_id();
        self.store.mark_read(conv_id);
        self.reply_to = None;
        if self.editing_msg.take().is_some() {
            self.composer_state
                .update(cx, |s, cx| s.set_value("", window, cx));
        }
        self.forward_dialog_msg = None;
        self.forward_selected_convs.clear();
        self.read_receipts_dialog_msg = None;
        self.context_menu = None;
        self.chat_context_menu = None;
        self.chat_context_mute_expanded = false;
        self.info_media_tab = 0;
        self.invite_link_dialog_open = false;
        self.invite_link_copied = false;
        self.add_contacts_dialog_open = false;
        self.add_contacts_selected.clear();
        self.emoji_picker_open = false;
        self.media_tray_open = false;
        self.active_swipe = None;
        self.mobile_in_chat = true;
        if (switching || !was_mobile_in_chat)
            && self.store.conv(conv_id).is_some_and(|c| c.is_group())
        {
            self.constellation_anim_started = None;
        }
        if self.last_viewport_w < COMPACT_BREAKPOINT_PX {
            self.show_info_drawer = false;
        }
        if switching {
            self.conv_switch_seq = self.conv_switch_seq.wrapping_add(1);
            if self.in_chat_search_open {
                self.in_chat_search_open = false;
                self.in_chat_search_state
                    .update(cx, |s, cx| s.set_value("", window, cx));
            }
            self.search_hits.clear();
            self.search_cursor = 0;
            self.string_cache.clear();
        }

        let count = self.store.conv(conv_id).map_or(0, |c| c.messages.len());
        let needs_new = self
            .timeline_lists
            .get(&conv_id)
            .is_none_or(|ls| ls.item_count() != count);
        let target_list = if needs_new {
            let fresh = Self::build_timeline_list(count, cx);
            fresh.scroll_to_end();
            self.timeline_lists.insert(conv_id, fresh.clone());
            fresh
        } else {
            self.timeline_lists[&conv_id].clone()
        };
        self.timeline_list = target_list;
        let _ = window;
        cx.notify();
    }

    pub fn insert_emoji(
        &mut self,
        glyph: String,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let shared: SharedString = glyph.clone().into();
        self.recent_emojis.retain(|e| e != &shared);
        self.recent_emojis.insert(0, shared);
        self.recent_emojis.truncate(16);
        self.composer_state.update(cx, |s, cx| {
            s.insert(&glyph, window, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub fn start_reply_to(&mut self, msg_id: MsgId, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(conv) = self.store.conv(self.active_conv) {
            if let Some(idx) = conv.find_msg_index(msg_id) {
                let m = &conv.messages[idx];
                let sender_name = self
                    .store
                    .user(m.sender_id())
                    .map_or("Someone", |u| u.name.as_str())
                    .to_string();
                let raw = self.store.arena.get(m.text_span());
                let snippet = hushpeer_core::summarize_message_preview(m.kind(), raw);
                self.last_reply_preview = Some((sender_name, snippet));
            }
        }
        self.reply_to = Some(msg_id);
        self.editing_msg = None;
        self.context_menu = None;
        self.active_swipe = None;
        self.composer_state.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub fn start_edit_message(
        &mut self,
        msg_id: MsgId,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let conv_id = self.active_conv;
        let Some(editable) = self.store.editable_text(conv_id, msg_id) else {
            self.context_menu = None;
            cx.notify();
            return;
        };
        let preview = self
            .store
            .conv(conv_id)
            .and_then(|c| c.find_msg_index(msg_id).map(|i| &c.messages[i]))
            .map(|m| {
                let raw = self.store.arena.get(m.text_span());
                hushpeer_core::summarize_message_preview(m.kind(), raw)
            })
            .unwrap_or_else(|| editable.clone());

        self.reply_to = None;
        self.staged_attachments.clear();
        self.context_menu = None;
        self.emoji_picker_open = false;
        self.media_tray_open = false;
        self.editing_msg = Some((conv_id, msg_id));
        self.last_edit_preview = Some(preview);

        let (editable, forced) = crate::bidi::strip_direction_marks(&editable);
        let (editable, islands) = hushpeer_core::bidi_islands::extract(&editable);
        self.composer_state.update(cx, |s, cx| {
            s.set_value(editable.clone(), window, cx);
            s.set_islands(islands, cx);
            s.set_forced_direction(forced, cx);
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub fn cancel_edit_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.editing_msg.take().is_some() {
            self.composer_state.update(cx, |s, cx| {
                s.set_value("", window, cx);
            });
            cx.notify();
        }
    }

    pub fn open_forward_dialog(&mut self, msg_id: MsgId, cx: &mut Context<Self>) {
        self.context_menu = None;
        self.forward_selected_convs.clear();
        self.forward_dialog_msg = Some((self.active_conv, msg_id));
        cx.notify();
    }

    pub fn toggle_forward_conv(&mut self, conv_id: ConvId, cx: &mut Context<Self>) {
        if let Some(pos) = self.forward_selected_convs.iter().position(|c| *c == conv_id) {
            self.forward_selected_convs.remove(pos);
        } else {
            self.forward_selected_convs.push(conv_id);
        }
        cx.notify();
    }

    pub fn submit_forward_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((from_conv, msg_id)) = self.forward_dialog_msg.take() else {
            return;
        };
        let targets = std::mem::take(&mut self.forward_selected_convs);
        if targets.is_empty() {
            cx.notify();
            return;
        }
        let wrap_w = self.current_wrap_width();
        let old_lens: Vec<(ConvId, usize)> = targets
            .iter()
            .filter_map(|&cid| self.store.conv(cid).map(|c| (cid, c.messages.len())))
            .collect();

        let created = self
            .store
            .forward_message(from_conv, msg_id, &targets, wrap_w);

        for (target_cid, new_mid) in &created {
            let old_len = old_lens
                .iter()
                .find(|(c, _)| c == target_cid)
                .map_or(0, |(_, l)| *l);
            if let Some(ls) = self.timeline_lists.get(target_cid).cloned() {
                if old_len > 0 {
                    ls.remeasure_items((old_len - 1)..old_len);
                }
                ls.splice(old_len..old_len, 1);
                if ls.is_following_tail() {
                    ls.scroll_to_end();
                }
            }
            if *target_cid == self.active_conv {
                self.mark_fresh_message(*new_mid);
            }
        }
        self.persist_now();
        if created.len() == 1 {
            let (target_cid, new_mid) = created[0];
            if target_cid != self.active_conv {
                self.select_conversation(target_cid, window, cx);
                self.mark_fresh_message(new_mid);
                self.timeline_list.scroll_to_end();
            } else {
                self.timeline_list.set_follow_mode(FollowMode::Tail);
                self.timeline_list.scroll_to_end();
            }
        }
        cx.notify();
    }

    pub fn open_read_receipts_dialog(&mut self, msg_id: MsgId, cx: &mut Context<Self>) {
        self.context_menu = None;
        if self
            .store
            .message_read_receipts(self.active_conv, msg_id)
            .is_some()
        {
            self.read_receipts_dialog_msg = Some((self.active_conv, msg_id));
        }
        cx.notify();
    }

    pub fn context_menu_snapshot(
        &self,
        msg_id: MsgId,
        pos: Point<Pixels>,
    ) -> Option<ContextMenuSnapshot> {
        let conv = self.store.conv(self.active_conv)?;
        let idx = conv.find_msg_index(msg_id)?;
        let msg = conv.messages[idx];
        let is_outgoing = msg.is_outgoing();
        let read_hint = if is_outgoing {
            self.store
                .message_read_receipts(self.active_conv, msg_id)
                .map(|r| r.summary_hint(conv.is_group()).into())
        } else {
            None
        };
        Some(ContextMenuSnapshot {
            msg_id,
            pos,
            is_pinned: msg.is_pinned(),
            is_outgoing,
            can_edit: msg.is_editable(),
            can_forward: msg.kind() != hushpeer_core::MsgKind::SystemEvent,
            read_hint,
        })
    }

    pub fn copy_message_text(&mut self, msg_id: MsgId, cx: &mut Context<Self>) {
        if let Some(conv) = self.store.conv(self.active_conv) {
            if let Some(idx) = conv.find_msg_index(msg_id) {
                let m = &conv.messages[idx];
                let raw = self.store.arena.get(m.text_span());
                let text = hushpeer_core::summarize_message_preview(m.kind(), raw);
                cx.write_to_clipboard(ClipboardItem::new_string(text));
            }
        }
        self.context_menu = None;
        cx.notify();
    }

    pub fn open_context_menu(
        &mut self,
        msg_id: MsgId,
        pos: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        let snap = self.context_menu_snapshot(msg_id, pos);
        self.menu_open_seq = self.menu_open_seq.wrapping_add(1);
        self.context_menu = Some((msg_id, pos));
        self.last_context_menu = snap;
        self.emoji_picker_open = false;
        self.media_tray_open = false;
        self.active_press = None;
        self.active_swipe = None;
        cx.notify();
    }

    pub fn trigger_double_tap_heart(&mut self, msg_id: MsgId, cx: &mut Context<Self>) {
        self.press_hold_seq = self.press_hold_seq.wrapping_add(1);
        let seq = self.press_hold_seq;
        self.quick_react_burst = Some((msg_id, seq, Instant::now()));
        self.toggle_reaction(msg_id, 1, cx);

        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(640))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this
                    .quick_react_burst
                    .is_some_and(|(_, cur_seq, _)| cur_seq == seq)
                {
                    this.quick_react_burst = None;
                    cx.notify();
                }
            });
        })
        .detach();
    }

    pub fn begin_message_press(
        &mut self,
        msg_id: MsgId,
        pos: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.press_hold_seq = self.press_hold_seq.wrapping_add(1);
        let seq = self.press_hold_seq;
        self.active_press = Some((seq, msg_id, pos));
        self.active_swipe = Some((msg_id, f32::from(pos.x), 0.0));
        // A message swipes towards the middle of the chat only: received messages to the
        // right, sent ones to the left, so the reply badge opens up right beside the bubble.
        self.swipe_sign = self
            .store
            .conv(self.active_conv)
            .and_then(|c| c.find_msg_index(msg_id).map(|ix| c.messages[ix].is_outgoing()))
            .map_or(1.0, |outgoing| if outgoing { -1.0 } else { 1.0 });

        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(450))
                .await;
            let _ = this.update(cx, |this, cx| {
                if let Some((cur_seq, cur_id, cur_pos)) = this.active_press {
                    if cur_seq == seq {
                        this.active_press = None;
                        this.active_swipe = None;
                        this.open_context_menu(cur_id, cur_pos, cx);
                    }
                }
            });
        })
        .detach();
    }

    pub fn update_pointer_move(
        &mut self,
        pos: Point<Pixels>,
        pressed_left: bool,
        cx: &mut Context<Self>,
    ) {
        if !pressed_left {
            if self.active_swipe.is_some() || self.active_press.is_some() {
                self.active_press = None;
                self.active_swipe = None;
                cx.notify();
            }
            return;
        }
        if let Some((msg_id, start_x, prev_dx)) = self.active_swipe {
            let raw_dx = f32::from(pos.x) - start_x;
            if raw_dx.abs() > 8.0 {
                self.active_press = None;
                let damped = (raw_dx * 0.65 * self.swipe_sign).clamp(0.0, 64.0) * self.swipe_sign;
                if (damped - prev_dx).abs() >= 1.5 {
                    self.active_swipe = Some((msg_id, start_x, damped));
                    cx.notify();
                }
            }
        }
    }

    pub fn end_pointer_press(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.active_press = None;
        if let Some((msg_id, _, dx)) = self.active_swipe.take() {
            if dx.abs() >= 40.0 {
                self.start_reply_to(msg_id, window, cx);
                return;
            }
            cx.notify();
        }
    }

    pub fn pick_media_files(
        &mut self,
        video_mode: bool,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some(if video_mode {
                "Select videos to send".into()
            } else {
                "Select photos to send".into()
            }),
        });
        cx.spawn(async move |this, cx| {
            if let Ok(Ok(Some(paths))) = rx.await {
                let mut picked = Vec::new();
                for path in paths {
                    let name = path
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or("media")
                        .to_string();
                    let ext = path
                        .extension()
                        .and_then(|e| e.to_str())
                        .unwrap_or("")
                        .to_ascii_uppercase();
                    let byte_len = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    let size_label = if byte_len > 0 {
                        format_bytes(byte_len)
                    } else if video_mode {
                        "Video".into()
                    } else {
                        "Photo".into()
                    };
                    let is_video = matches!(
                        ext.as_str(),
                        "MP4" | "MOV" | "WEBM" | "MKV" | "AVI" | "M4V"
                    ) || (video_mode
                        && !matches!(
                            ext.as_str(),
                            "PNG" | "JPG" | "JPEG" | "WEBP" | "GIF" | "BMP"
                        ));
                    let is_photo = matches!(
                        ext.as_str(),
                        "PNG" | "JPG" | "JPEG" | "WEBP" | "GIF" | "BMP"
                    ) || !video_mode;

                    if is_video {
                        let est_sec = ((byte_len / 550_000) as u16).clamp(6, 180);
                        picked.push(AttachmentData::Video {
                            path: path.to_string_lossy().to_string(),
                            name,
                            size_label,
                            duration_sec: est_sec,
                        });
                    } else if is_photo {
                        picked.push(AttachmentData::Photo {
                            path: path.to_string_lossy().to_string(),
                            name,
                            size_label,
                        });
                    }
                }
                if !picked.is_empty() {
                    let _ = this.update(cx, |this, cx| {
                        this.staged_attachments.extend(picked);
                        this.media_tray_open = false;
                        cx.notify();
                    });
                }
            }
        })
        .detach();
    }

    pub fn stage_attachment(
        &mut self,
        att: AttachmentData,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.staged_attachments.push(att);
        self.media_tray_open = false;
        self.composer_state.update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
    }

    pub fn remove_staged_attachment(&mut self, idx: usize, cx: &mut Context<Self>) {
        if idx < self.staged_attachments.len() {
            self.staged_attachments.remove(idx);
            cx.notify();
        }
    }

    pub fn start_voice_recording(&mut self, cx: &mut Context<Self>) {
        self.start_voice_recording_inner(false, cx);
    }

    /// Preview hook for `--preview-menu=voice-rec` captures (skips hardware mic, drives demo cadence).
    pub fn start_voice_recording_preview(&mut self, cx: &mut Context<Self>) {
        self.start_voice_recording_inner(true, cx);
    }

    fn start_voice_recording_inner(&mut self, demo_preview: bool, cx: &mut Context<Self>) {
        self.media_tray_open = false;
        self.emoji_picker_open = false;
        if let Some(prev) = self.voice_recording.take() {
            if let Some(mic) = prev.mic {
                mic.stop();
            }
        }
        self.voice_rec_seq = self.voice_rec_seq.wrapping_add(1);
        // Live timer & real-time mic-reactive GPU Rambler shader render continuously on native
        // display VSync (60/120/144/240/360Hz+) inside `render_voice_recording_toolbar`.
        self.voice_recording = Some(VoiceRecordingState {
            started_at: Instant::now(),
            accumulated_ms: 0,
            paused: false,
            mic: Some(crate::mic_meter::MicMeter::start(demo_preview)),
            preview_demo_voice: demo_preview,
        });
        cx.notify();
    }

    pub fn toggle_pause_voice_recording(&mut self, cx: &mut Context<Self>) {
        if let Some(rec) = self.voice_recording.as_mut() {
            if rec.paused {
                rec.started_at = Instant::now();
                rec.paused = false;
            } else {
                rec.accumulated_ms += rec.started_at.elapsed().as_millis() as u64;
                rec.paused = true;
            }
            if let Some(mic) = &rec.mic {
                mic.set_paused(rec.paused);
            }
            cx.notify();
        }
    }

    pub fn cancel_voice_recording(&mut self, cx: &mut Context<Self>) {
        if let Some(rec) = self.voice_recording.take() {
            if let Some(mic) = rec.mic {
                mic.stop();
            }
        }
        cx.notify();
    }

    pub fn finish_voice_recording(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(rec) = self.voice_recording.take() else {
            return;
        };
        let elapsed_sec = (rec.elapsed_ms() as f32) / 1000.0;
        let duration_sec = rec.elapsed_secs().max(1);
        let recorded_bars = rec.mic.as_ref().and_then(|m| {
            m.stop();
            m.recorded_waveform_bars()
        });
        let bars = recorded_bars.unwrap_or_else(|| {
            let mut fallback = [4u8; 16];
            for (i, slot) in fallback.iter_mut().enumerate() {
                let level = frame_pace::live_voice_bar_level(elapsed_sec, i, 16);
                *slot = (3.0 + level * 13.0).round().clamp(3.0, 16.0) as u8;
            }
            fallback
        });
        let voice = AttachmentData::Voice { duration_sec, bars };
        let (kind, encoded) = voice.encode("");
        self.dispatch_outgoing(&encoded, kind, window, cx);
    }

    /// A tap on a control inside a bubble (play, seek): cancels the bubble's pending long-press
    /// so the tap never opens the message menu. Returns false when the press already became a
    /// long-press and opened the menu, so the control ignores the release.
    pub fn take_bubble_tap(&mut self) -> bool {
        self.active_press = None;
        self.active_swipe = None;
        self.context_menu.is_none()
    }

    pub fn toggle_voice_play(&mut self, msg_id: MsgId, duration_sec: u16, cx: &mut Context<Self>) {
        if !self.take_bubble_tap() {
            return;
        }
        let speed =
            VOICE_PLAYBACK_SPEEDS[self.voice_playback_speed_idx % VOICE_PLAYBACK_SPEEDS.len()];
        if let Some(pb) = self.voice_playback.as_mut() {
            if pb.msg_id == msg_id {
                if pb.playing {
                    pb.base_elapsed_ms = pb.live_elapsed_ms(speed);
                    pb.playing = false;
                } else {
                    pb.last_started_at = Instant::now();
                    pb.playing = true;
                }
                cx.notify();
                return;
            }
        }
        self.voice_play_seq = self.voice_play_seq.wrapping_add(1);
        let seq = self.voice_play_seq;
        self.voice_playback = Some(VoicePlaybackState {
            msg_id,
            duration_sec: duration_sec.max(1),
            base_elapsed_ms: 0.0,
            last_started_at: Instant::now(),
            playing: true,
            seq,
        });
        cx.notify();
    }

    pub fn seek_voice_playback(
        &mut self,
        msg_id: MsgId,
        duration_sec: u16,
        frac: f32,
        cx: &mut Context<Self>,
    ) {
        let dur = duration_sec.max(1);
        let target_ms = (frac.clamp(0.0, 0.995) * (dur as f32) * 1000.0).max(0.0);
        if let Some(pb) = self.voice_playback.as_mut() {
            if pb.msg_id == msg_id {
                pb.base_elapsed_ms = target_ms;
                pb.last_started_at = Instant::now();
                cx.notify();
                return;
            }
        }
        self.voice_play_seq = self.voice_play_seq.wrapping_add(1);
        let seq = self.voice_play_seq;
        self.voice_playback = Some(VoicePlaybackState {
            msg_id,
            duration_sec: dur,
            base_elapsed_ms: target_ms,
            last_started_at: Instant::now(),
            playing: true,
            seq,
        });
        cx.notify();
    }

    pub fn cycle_voice_speed(&mut self, cx: &mut Context<Self>) {
        let old_speed =
            VOICE_PLAYBACK_SPEEDS[self.voice_playback_speed_idx % VOICE_PLAYBACK_SPEEDS.len()];
        if let Some(pb) = self.voice_playback.as_mut() {
            if pb.playing {
                pb.base_elapsed_ms = pb.live_elapsed_ms(old_speed);
                pb.last_started_at = Instant::now();
            }
        }
        self.voice_playback_speed_idx =
            (self.voice_playback_speed_idx + 1) % VOICE_PLAYBACK_SPEEDS.len();
        cx.notify();
    }

    pub fn set_voice_speed(&mut self, idx: usize, cx: &mut Context<Self>) {
        let old_speed =
            VOICE_PLAYBACK_SPEEDS[self.voice_playback_speed_idx % VOICE_PLAYBACK_SPEEDS.len()];
        if let Some(pb) = self.voice_playback.as_mut() {
            if pb.playing {
                pb.base_elapsed_ms = pb.live_elapsed_ms(old_speed);
                pb.last_started_at = Instant::now();
            }
        }
        self.voice_playback_speed_idx = idx % VOICE_PLAYBACK_SPEEDS.len();
        cx.notify();
    }

    pub fn toggle_video_play(
        &mut self,
        msg_id: MsgId,
        duration_sec: u16,
        cx: &mut Context<Self>,
    ) {
        if !self.take_bubble_tap() {
            return;
        }
        let dur = duration_sec.max(1);
        if let Some(vp) = self.video_playback.as_mut() {
            if vp.msg_id == msg_id {
                if vp.playing {
                    vp.base_elapsed_ms = vp.live_elapsed_ms();
                    vp.playing = false;
                } else {
                    let total_ms = (vp.duration_sec.max(1) as f32) * 1000.0;
                    if vp.base_elapsed_ms >= total_ms - 60.0 {
                        vp.base_elapsed_ms = 0.0;
                    }
                    vp.last_started_at = Instant::now();
                    vp.playing = true;
                }
                cx.notify();
                return;
            }
        }
        self.video_playback = Some(VideoPlaybackState {
            msg_id,
            duration_sec: dur,
            base_elapsed_ms: 0.0,
            last_started_at: Instant::now(),
            playing: true,
        });
        cx.notify();
    }

    pub fn seek_video_playback(
        &mut self,
        msg_id: MsgId,
        duration_sec: u16,
        frac: f32,
        cx: &mut Context<Self>,
    ) {
        let dur = duration_sec.max(1);
        let target_ms = (frac.clamp(0.0, 0.998) * (dur as f32) * 1000.0).max(0.0);
        if let Some(vp) = self.video_playback.as_mut() {
            if vp.msg_id == msg_id {
                vp.base_elapsed_ms = target_ms;
                vp.last_started_at = Instant::now();
                cx.notify();
                return;
            }
        }
        self.video_playback = Some(VideoPlaybackState {
            msg_id,
            duration_sec: dur,
            base_elapsed_ms: target_ms,
            last_started_at: Instant::now(),
            playing: true,
        });
        cx.notify();
    }

    pub fn begin_scrub_drag(
        &mut self,
        target: ScrubTarget,
        origin_x: f32,
        width: f32,
        mouse_x: f32,
        cx: &mut Context<Self>,
    ) {
        self.active_press = None;
        self.active_swipe = None;
        let w = width.max(1.0);
        self.active_scrub_drag = Some(ActiveScrubDrag {
            target,
            origin_x,
            width: w,
        });
        self.update_scrub_drag(mouse_x, cx);
    }

    pub fn update_scrub_drag(&mut self, mouse_x: f32, cx: &mut Context<Self>) {
        let Some(drag) = self.active_scrub_drag else {
            return;
        };
        let frac = ((mouse_x - drag.origin_x) / drag.width).clamp(0.0, 0.996);
        match drag.target {
            ScrubTarget::Voice {
                msg_id,
                duration_sec,
            } => self.seek_voice_playback(msg_id, duration_sec, frac, cx),
            ScrubTarget::Video {
                msg_id,
                duration_sec,
            } => self.seek_video_playback(msg_id, duration_sec, frac, cx),
        }
    }

    pub fn end_scrub_drag(&mut self, cx: &mut Context<Self>) {
        if self.active_scrub_drag.take().is_some() {
            cx.notify();
        }
    }

    pub fn open_media_lightbox(
        &mut self,
        msg_id: MsgId,
        media: LightboxMedia,
        cx: &mut Context<Self>,
    ) {
        if !self.take_bubble_tap() {
            return;
        }
        self.context_menu = None;
        self.chat_context_menu = None;
        let state = MediaLightboxState {
            msg_id,
            media,
            zoom: 1.0,
            pan_x: 0.0,
            pan_y: 0.0,
            dragging_pan: None,
        };
        self.last_media_lightbox = Some(state.clone());
        self.media_lightbox = Some(state);
        cx.notify();
    }

    pub fn close_media_lightbox(&mut self, cx: &mut Context<Self>) {
        if let Some(lb) = self.media_lightbox.take() {
            self.last_media_lightbox = Some(lb);
            cx.notify();
        }
    }

    pub fn set_lightbox_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        if let Some(lb) = self.media_lightbox.as_mut() {
            lb.zoom = zoom.clamp(1.0, 4.0);
            if lb.zoom <= 1.02 {
                lb.zoom = 1.0;
                lb.pan_x = 0.0;
                lb.pan_y = 0.0;
            } else {
                let max_pan = (lb.zoom - 1.0) * 340.0;
                lb.pan_x = lb.pan_x.clamp(-max_pan, max_pan);
                lb.pan_y = lb.pan_y.clamp(-max_pan, max_pan);
            }
            cx.notify();
        }
    }

    pub fn start_voice_call(&mut self, conv_id: ConvId, cx: &mut Context<Self>) {
        self.start_call(conv_id, false, cx);
    }

    pub fn start_video_call(&mut self, conv_id: ConvId, cx: &mut Context<Self>) {
        self.start_call(conv_id, true, cx);
    }

    pub fn start_call(&mut self, conv_id: ConvId, is_video: bool, cx: &mut Context<Self>) {
        // If already in a call for this conversation, simply expand it (or upgrade to video)
        if let Some(call) = self.active_call.as_mut() {
            if call.conv_id == conv_id {
                call.minimized = false;
                if is_video {
                    call.is_video = true;
                    call.camera_on = true;
                }
                cx.notify();
                return;
            }
        }
        let Some(conv) = self.store.conv(conv_id) else {
            return;
        };
        let is_group = conv.is_group();
        let title = conv.title.clone();
        let participants: Vec<CallParticipant> = match &conv.kind {
            ConvKind::Direct { peer, .. } => {
                let mut list = Vec::new();
                if let Some(u) = self.store.user(*peer) {
                    list.push(CallParticipant {
                        user_id: u.id,
                        name: u.name.clone(),
                        initials: u.initials.clone(),
                        tone_slot: u.tone_slot,
                        muted: false,
                        speaking: false,
                    });
                }
                if let Some(me) = self.store.user(self.store.me) {
                    list.push(CallParticipant {
                        user_id: me.id,
                        name: me.name.clone(),
                        initials: me.initials.clone(),
                        tone_slot: me.tone_slot,
                        muted: false,
                        speaking: false,
                    });
                }
                list
            }
            ConvKind::Group { members, .. } => members
                .iter()
                .take(6)
                .filter_map(|(uid, _)| {
                    self.store.user(*uid).map(|u| CallParticipant {
                        user_id: u.id,
                        name: u.name.clone(),
                        initials: u.initials.clone(),
                        tone_slot: u.tone_slot,
                        muted: false,
                        speaking: false,
                    })
                })
                .collect(),
        };

        self.media_tray_open = false;
        self.emoji_picker_open = false;
        self.camera_capture = None;
        self.context_menu = None;
        self.call_seq = self.call_seq.wrapping_add(1);
        let seq = self.call_seq;
        self.active_call = Some(ActiveVoiceCall {
            conv_id,
            title,
            is_group,
            is_video,
            camera_on: is_video,
            started_at: Instant::now(),
            connected: false,
            muted: false,
            speaker_on: true,
            minimized: false,
            participants,
            tick: 0,
            seq,
        });
        cx.notify();

        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(950))
                .await;
            let still_active = this
                .update(cx, |this, cx| {
                    let Some(call) = this.active_call.as_mut() else {
                        return false;
                    };
                    if call.seq != seq {
                        return false;
                    }
                    call.connected = true;
                    call.started_at = Instant::now();
                    if let Some(first_peer) = call.participants.iter_mut().find(|p| p.name != "You")
                    {
                        first_peer.speaking = true;
                    }
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !still_active {
                return;
            }
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(650))
                    .await;
                let keep = this
                    .update(cx, |this, cx| {
                        let Some(call) = this.active_call.as_mut() else {
                            return false;
                        };
                        if call.seq != seq {
                            return false;
                        }
                        call.tick = call.tick.wrapping_add(1);
                        let p_len = call.participants.len();
                        if p_len > 0 {
                            let active_idx = (call.tick as usize) % p_len;
                            for (i, p) in call.participants.iter_mut().enumerate() {
                                p.speaking = i == active_idx && !p.muted && (call.tick % 4 != 3);
                            }
                        }
                        cx.notify();
                        true
                    })
                    .unwrap_or(false);
                if !keep {
                    break;
                }
            }
        })
        .detach();
    }

    pub fn toggle_call_mute(&mut self, cx: &mut Context<Self>) {
        if let Some(call) = self.active_call.as_mut() {
            call.muted = !call.muted;
            let muted = call.muted;
            for p in &mut call.participants {
                if p.user_id == self.store.me {
                    p.muted = muted;
                    if muted {
                        p.speaking = false;
                    }
                }
            }
            cx.notify();
        }
    }

    pub fn toggle_call_speaker(&mut self, cx: &mut Context<Self>) {
        if let Some(call) = self.active_call.as_mut() {
            call.speaker_on = !call.speaker_on;
            cx.notify();
        }
    }

    pub fn toggle_call_camera(&mut self, cx: &mut Context<Self>) {
        if let Some(call) = self.active_call.as_mut() {
            if !call.is_video {
                call.is_video = true;
                call.camera_on = true;
            } else {
                call.camera_on = !call.camera_on;
            }
            cx.notify();
        }
    }

    pub fn toggle_call_minimize(&mut self, cx: &mut Context<Self>) {
        if let Some(call) = self.active_call.as_mut() {
            call.minimized = !call.minimized;
            cx.notify();
        }
    }

    pub fn open_camera_capture(&mut self, cx: &mut Context<Self>) {
        self.media_tray_open = false;
        self.emoji_picker_open = false;
        self.context_menu = None;
        self.camera_capture = Some(CameraCaptureState::default());
        cx.notify();
    }

    pub fn close_camera_capture(&mut self, cx: &mut Context<Self>) {
        self.camera_capture = None;
        cx.notify();
    }

    pub fn snap_live_camera_photo(&mut self, cx: &mut Context<Self>) {
        let Some(cam) = self.camera_capture.as_mut() else {
            return;
        };
        cam.shot_counter = cam.shot_counter.wrapping_add(1);
        cam.last_shutter_at = Some(Instant::now());
        if let Ok(photo) = write_live_snapshot_png(
            cam.filter,
            cam.zoom,
            cam.front_camera,
            cam.flash_on,
            cam.shot_counter,
        ) {
            cam.captured = Some(photo);
        }
        cx.notify();
    }

    pub fn send_captured_camera_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(photo) = self.camera_capture.take().and_then(|c| c.captured) else {
            return;
        };
        let att = AttachmentData::Photo {
            path: photo.path.to_string_lossy().to_string(),
            name: photo.name,
            size_label: photo.size_label,
        };
        let (kind, encoded) = att.encode("");
        self.dispatch_outgoing(&encoded, kind, window, cx);
    }

    pub fn attach_captured_camera_photo(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(photo) = self.camera_capture.take().and_then(|c| c.captured) else {
            return;
        };
        self.staged_attachments.push(AttachmentData::Photo {
            path: photo.path.to_string_lossy().to_string(),
            name: photo.name,
            size_label: photo.size_label,
        });
        self.composer_state.update(cx, |s, cx| {
            s.focus(window, cx);
        });
        cx.notify();
    }

    pub fn end_voice_call(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(call) = self.active_call.take() else {
            return;
        };
        let secs = call.elapsed_secs();
        let kind_word = if call.is_video { "video" } else { "voice" };
        let cap_word = if call.is_video { "Video" } else { "Voice" };
        let summary = if !call.connected {
            if call.is_group {
                format!("Left group {kind_word} call")
            } else {
                format!("Cancelled {kind_word} call")
            }
        } else {
            let m = secs / 60;
            let s = secs % 60;
            if call.is_group {
                format!("Group {kind_word} call · {m}:{s:02}")
            } else {
                format!("{cap_word} call · {m}:{s:02}")
            }
        };
        let conv_id = call.conv_id;
        let wrap_w = self.current_wrap_width();
        let me = self.store.me;
        let old_len = self.store.conv(conv_id).map_or(0, |c| c.messages.len());
        if let Some(sys_mid) = self.store.append_message(
            conv_id,
            me,
            &summary,
            hushpeer_core::MsgKind::SystemEvent,
            None,
            DeliveryState::Read,
            true,
            wrap_w,
        ) {
            if self.active_conv == conv_id {
                self.mark_fresh_message(sys_mid);
            }
            if let Some(ls) = self.timeline_lists.get(&conv_id).cloned() {
                if old_len > 0 {
                    ls.remeasure_items((old_len - 1)..old_len);
                }
                ls.splice(old_len..old_len, 1);
                if ls.is_following_tail() {
                    ls.scroll_to_end();
                }
            }
        }
        self.persist_now();
        cx.notify();
    }

    pub fn send_current_message(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self
            .store
            .conv(self.active_conv)
            .is_some_and(|c| !c.can_user_send(self.store.me))
        {
            return;
        }
        let (raw_buf, forced, directions) = {
            let input = self.composer_state.read(cx);
            // Phrases with an insertion typed inside them go out as Unicode isolates, so every
            // reader sees them as the writer did (`hushpeer_core::bidi_islands`).
            let directions = input.directions();
            let with_islands = crate::bidi::with_shown_islands(input.value(), input.islands(), &directions);
            (with_islands, input.forced_direction(), directions)
        };
        let raw = crate::decode_emojis_from_input(&raw_buf).into_owned();
        // Each paragraph goes out in the direction the composer showed it (with a direction
        // mark where the receiver's model would not give it), and the person's model learns.
        let body = raw.trim_start();
        let above = raw[..raw.len() - body.len()].matches('\n').count();
        let trimmed =
            crate::bidi::prepare_for_send(body.trim_end(), forced, directions.get(above..).unwrap_or(&[]));

        if let Some((edit_cid, edit_mid)) = self.editing_msg {
            let is_media = self
                .store
                .conv(edit_cid)
                .and_then(|c| c.find_msg_index(edit_mid).map(|i| c.messages[i].kind()))
                == Some(hushpeer_core::MsgKind::MediaAttachment);
            if !is_media && trimmed.is_empty() {
                return;
            }
            let wrap_w = self.current_wrap_width();
            let updated = self.store.edit_message(edit_cid, edit_mid, &trimmed, wrap_w);
            self.editing_msg = None;
            self.emoji_picker_open = false;
            self.media_tray_open = false;
            self.composer_state.update(cx, |s, cx| {
                s.set_value("", window, cx);
            });
            if updated {
                self.string_cache.invalidate(edit_mid.0);
                if let Some(idx) = self
                    .store
                    .conv(edit_cid)
                    .and_then(|c| c.find_msg_index(edit_mid))
                {
                    if let Some(ls) = self.timeline_lists.get(&edit_cid).cloned() {
                        ls.remeasure_items(idx..(idx + 1));
                    }
                }
                self.persist_now();
            }
            cx.notify();
            return;
        }

        let attachments = std::mem::take(&mut self.staged_attachments);

        if attachments.is_empty() {
            if trimmed.is_empty() {
                return;
            }
            let (kind, payload) = self.composer_fx.encode_outgoing(&trimmed);
            self.composer_state.update(cx, |s, cx| {
                s.set_value("", window, cx);
            });
            self.emoji_picker_open = false;
            self.media_tray_open = false;
            self.dispatch_outgoing(&payload, kind, window, cx);
            return;
        }

        self.composer_state.update(cx, |s, cx| {
            s.set_value("", window, cx);
        });
        self.emoji_picker_open = false;
        self.media_tray_open = false;
        let last_idx = attachments.len() - 1;
        for (i, att) in attachments.into_iter().enumerate() {
            let cap = if i == last_idx { trimmed.as_str() } else { "" };
            let (kind, encoded) = att.encode(cap);
            self.dispatch_outgoing(&encoded, kind, window, cx);
        }
    }

    pub fn send_quick_funky(
        &mut self,
        word: &str,
        style: FunkyStyle,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (kind, payload) = style.encode(word);
        self.dispatch_outgoing(&payload, kind, window, cx);
    }

    fn dispatch_outgoing(
        &mut self,
        text: &str,
        kind: hushpeer_core::MsgKind,
        _window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let conv_id = self.active_conv;
        if self
            .store
            .conv(conv_id)
            .is_none_or(|c| c.is_blocked || c.is_left)
        {
            return;
        }
        let reply = self.reply_to.take();
        let wrap_w = self.current_wrap_width();
        let me = self.store.me;
        let old_len = self.store.conv(conv_id).map_or(0, |c| c.messages.len());

        let Some(msg_id) = self.store.append_message(
            conv_id,
            me,
            text,
            kind,
            reply,
            DeliveryState::Sent,
            true,
            wrap_w,
        ) else {
            return;
        };

        if old_len > 0 {
            self.timeline_list.remeasure_items((old_len - 1)..old_len);
        }
        self.mark_fresh_message(msg_id);
        self.send_pulse_seq = self.send_pulse_seq.wrapping_add(1);
        self.timeline_list.splice(old_len..old_len, 1);
        self.timeline_list.set_follow_mode(FollowMode::Tail);
        self.timeline_list.scroll_to_end();
        self.persist_now();
        cx.notify();

        if !self.auto_reply_enabled {
            return;
        }

        let responder = match self.store.conv(conv_id).map(|c| &c.kind) {
            Some(ConvKind::Direct { peer, .. }) => Some(*peer),
            Some(ConvKind::Group { members, .. }) => members
                .iter()
                .find(|(u, _)| *u != me)
                .map(|(u, _)| *u),
            None => None,
        };

        let reply_seed = text.to_string();
        let is_media = matches!(
            kind,
            hushpeer_core::MsgKind::MediaAttachment | hushpeer_core::MsgKind::VoiceNote
        );

        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(Duration::from_millis(280))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.store
                    .set_delivery(conv_id, msg_id, DeliveryState::Delivered);
                if let Some(uid) = responder {
                    this.store.set_typing(conv_id, uid, true);
                }
                cx.notify();
            });

            cx.background_executor()
                .timer(Duration::from_millis(1350))
                .await;
            let _ = this.update(cx, |this, cx| {
                this.store.set_delivery(conv_id, msg_id, DeliveryState::Read);
                if let Some(uid) = responder {
                    this.store.set_typing(conv_id, uid, false);
                    let w = this.current_wrap_width();
                    let step = this.reply_variation_step;
                    this.reply_variation_step = step.wrapping_add(1);

                    let reply_text = if is_media {
                        "Aww love that!! Looks so good ✨"
                    } else if reply_seed.to_lowercase().contains("photo")
                        || reply_seed.to_lowercase().contains("video")
                    {
                        "Sending over the pics right now 📸"
                    } else {
                        REPLY_VARIATIONS[step % REPLY_VARIATIONS.len()]
                    };

                    let old_r_len = this.store.conv(conv_id).map_or(0, |c| c.messages.len());
                    if let Some(reply_mid) = this.store.append_message(
                        conv_id,
                        uid,
                        reply_text,
                        hushpeer_core::MsgKind::Regular,
                        None,
                        DeliveryState::Read,
                        true,
                        w,
                    ) {
                        if this.active_conv == conv_id {
                            this.store.mark_read(conv_id);
                            this.mark_fresh_message(reply_mid);
                        }
                        if let Some(ls) = this.timeline_lists.get(&conv_id).cloned() {
                            if old_r_len > 0 {
                                ls.remeasure_items((old_r_len - 1)..old_r_len);
                            }
                            ls.splice(old_r_len..old_r_len, 1);
                            if ls.is_following_tail() {
                                ls.scroll_to_end();
                            }
                        }
                    }
                    this.persist_now();
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn toggle_reaction(&mut self, msg_id: MsgId, emoji_idx: u8, cx: &mut Context<Self>) {
        let w = self.current_wrap_width();
        self.store
            .toggle_reaction(self.active_conv, msg_id, emoji_idx, w);
        if let Some(idx) = self
            .store
            .conv(self.active_conv)
            .and_then(|c| c.find_msg_index(msg_id))
        {
            self.timeline_list.remeasure_items(idx..(idx + 1));
        }
        self.context_menu = None;
        cx.notify();
    }

    pub fn toggle_pin_message(&mut self, msg_id: MsgId, cx: &mut Context<Self>) {
        self.store.toggle_pin_message(self.active_conv, msg_id);
        if let Some(idx) = self
            .store
            .conv(self.active_conv)
            .and_then(|c| c.find_msg_index(msg_id))
        {
            self.timeline_list.remeasure_items(idx..(idx + 1));
        }
        self.context_menu = None;
        cx.notify();
    }

    pub fn delete_message(&mut self, msg_id: MsgId, cx: &mut Context<Self>) {
        let w = self.current_wrap_width();
        let idx = self
            .store
            .conv(self.active_conv)
            .and_then(|c| c.find_msg_index(msg_id));
        self.store.delete_message(self.active_conv, msg_id, w);
        self.string_cache.invalidate(msg_id.0);
        if self.editing_msg == Some((self.active_conv, msg_id)) {
            self.editing_msg = None;
        }
        if self.forward_dialog_msg == Some((self.active_conv, msg_id)) {
            self.forward_dialog_msg = None;
            self.forward_selected_convs.clear();
        }
        if self.read_receipts_dialog_msg == Some((self.active_conv, msg_id)) {
            self.read_receipts_dialog_msg = None;
        }
        if let Some(ix) = idx {
            let new_len = self
                .store
                .conv(self.active_conv)
                .map_or(0, |c| c.messages.len());
            self.timeline_list.splice(ix..(ix + 1), 0);
            if new_len > 0 {
                let start = ix.saturating_sub(1);
                let end = (ix + 1).min(new_len);
                self.timeline_list.remeasure_items(start..end);
            }
        }
        self.context_menu = None;
        cx.notify();
    }

    pub fn run_in_chat_search(&mut self, cx: &mut Context<Self>) {
        let raw_q = self.in_chat_search_state.read(cx).value().to_string();
        let query = crate::decode_emojis_from_input(&raw_q).into_owned();
        let t0 = Instant::now();
        if let Some(conv) = self.store.conv(self.active_conv) {
            self.search_hits = search_conversation(&self.store.arena, &conv.messages, &query, 500);
        } else {
            self.search_hits.clear();
        }
        self.last_search_us = t0.elapsed().as_micros() as u64;
        self.search_cursor = self.search_hits.len().saturating_sub(1);
        if let Some(&idx) = self.search_hits.get(self.search_cursor) {
            self.jump_to_message_index(idx, cx);
        } else {
            cx.notify();
        }
    }

    pub fn close_in_chat_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.in_chat_search_open = false;
        self.search_hits.clear();
        self.search_cursor = 0;
        self.in_chat_search_state
            .update(cx, |s, cx| s.set_value("", window, cx));
        cx.notify();
    }

    pub fn step_search_hit(&mut self, delta: isize, cx: &mut Context<Self>) {
        if self.search_hits.is_empty() {
            return;
        }
        let len = self.search_hits.len() as isize;
        let next = ((self.search_cursor as isize + delta).rem_euclid(len)) as usize;
        self.search_cursor = next;
        let idx = self.search_hits[next];
        self.jump_to_message_index(idx, cx);
    }

    pub fn cancel_chat_smooth_scroll(&mut self) {
        self.smooth_scroll.cancel();
    }

    /// Accumulates mouse wheel (`Lines`) or precision trackpad (`Pixels`) scroll input into
    /// our display-Hz-independent smooth scroll integrator for the chat timeline.
    pub fn enqueue_chat_scroll(
        &mut self,
        delta: ScrollDelta,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.smooth_scroll.enqueue(delta, window, cx);
    }

    pub fn enqueue_sidebar_scroll(
        &mut self,
        delta: ScrollDelta,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.sidebar_smooth_scroll.enqueue(delta, window, cx);
    }

    pub fn step_sidebar_smooth_scroll(&mut self, window: &mut Window, cx: &Context<Self>) {
        self.sidebar_smooth_scroll
            .step_scroll_handle(&self.sidebar_scroll, window, cx);
    }

    pub fn enqueue_info_drawer_scroll(
        &mut self,
        delta: ScrollDelta,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.info_drawer_smooth_scroll.enqueue(delta, window, cx);
    }

    pub fn step_info_drawer_smooth_scroll(&mut self, window: &mut Window, cx: &Context<Self>) {
        self.info_drawer_smooth_scroll
            .step_scroll_handle(&self.info_drawer_scroll, window, cx);
    }

    pub fn enqueue_settings_scroll(
        &mut self,
        delta: ScrollDelta,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.settings_smooth_scroll.enqueue(delta, window, cx);
    }

    pub fn step_settings_smooth_scroll(&mut self, window: &mut Window, cx: &Context<Self>) {
        self.settings_smooth_scroll
            .step_scroll_handle(&self.settings_scroll, window, cx);
    }

    /// Advances smooth chat scrolling by exact wall-clock `dt` on every native display VSync frame
    /// (works smoothly at 60Hz, 120Hz, 144Hz, 240Hz, 360Hz+ with zero FPS cap).
    pub fn step_chat_smooth_scroll(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.smooth_scroll.remaining_y.abs() < 0.05 {
            self.smooth_scroll.remaining_y = 0.0;
            self.smooth_scroll.last_tick = None;
            return;
        }
        let dt = frame_pace::sample_dt(&mut self.smooth_scroll.last_tick);

        let resp = self.smooth_scroll.responsiveness.max(10.0);
        let alpha = frame_pace::exp_decay_alpha(resp, dt);
        let step = if self.smooth_scroll.remaining_y.abs() < 0.35 {
            let rest = self.smooth_scroll.remaining_y;
            self.smooth_scroll.remaining_y = 0.0;
            rest
        } else {
            let s = self.smooth_scroll.remaining_y * alpha;
            self.smooth_scroll.remaining_y -= s;
            s
        };

        let max_scroll = f32::from(self.timeline_list.max_offset_for_scrollbar().y).max(0.0);
        if max_scroll <= 0.5 {
            self.smooth_scroll.remaining_y = 0.0;
            self.smooth_scroll.last_tick = None;
            return;
        }
        let cur_y = (-f32::from(self.timeline_list.scroll_px_offset_for_scrollbar().y))
            .clamp(0.0, max_scroll);
        let next_y = (cur_y + step).clamp(0.0, max_scroll);

        if step < 0.0 && next_y <= 0.05 {
            self.timeline_list.scroll_to(ListOffset {
                item_ix: 0,
                offset_in_item: px(0.0),
            });
            self.smooth_scroll.remaining_y = 0.0;
        } else if step > 0.0 && next_y >= max_scroll - 0.5 {
            self.timeline_list.set_follow_mode(FollowMode::Tail);
            self.timeline_list.scroll_to_end();
            self.smooth_scroll.remaining_y = 0.0;
        } else if step < 0.0 && next_y > max_scroll - 1.15 {
            // GPUI's `ListState` re-engages `FollowMode::Tail` whenever `scroll_offset >= max - 1.0px`.
            // On 240Hz/360Hz+ displays, frame-1 upward sub-pixel steps can sit inside that 1px band;
            // break cleanly past 1.15px while conserving exact total travel distance.
            let target_end = cur_y + step + self.smooth_scroll.remaining_y;
            if target_end <= max_scroll - 1.15 {
                let break_y = (max_scroll - 1.15).max(0.0);
                let extra_up = break_y - next_y; // negative
                self.smooth_scroll.remaining_y -= extra_up;
                self.timeline_list
                    .set_offset_from_scrollbar(point(px(0.0), px(-break_y)));
            } else {
                // Sub-1.15px micro-impulse upward at the bottom: settle cleanly at tail
                self.smooth_scroll.remaining_y = 0.0;
            }
        } else {
            self.timeline_list
                .set_offset_from_scrollbar(point(px(0.0), px(-next_y)));
        }

        if self.smooth_scroll.remaining_y.abs() >= 0.05 {
            frame_pace::request_vsync_frame(window, cx);
        } else {
            self.smooth_scroll.remaining_y = 0.0;
            self.smooth_scroll.last_tick = None;
        }
    }

    pub fn jump_to_message_index(&mut self, msg_idx: usize, cx: &mut Context<Self>) {
        self.cancel_chat_smooth_scroll();
        self.timeline_list.scroll_to_reveal_item(msg_idx);
        if self.last_viewport_w < 1100.0 {
            self.show_info_drawer = false;
        }
        cx.notify();
    }

    pub fn inject_50k_stress(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let w = self.current_wrap_width();
        self.store
            .inject_stress_messages(self.active_conv, 50_000, w);
        self.string_cache.clear();
        let new_len = self
            .store
            .conv(self.active_conv)
            .map_or(0, |c| c.messages.len());
        self.fresh_msg_times.clear();
        self.animated_after_msg_id = self.store.max_msg_id();
        self.cancel_chat_smooth_scroll();
        self.last_timeline_pads = (0.0, 0.0);
        let fresh_list = Self::build_timeline_list(new_len, cx);
        fresh_list.scroll_to_end();
        self.timeline_lists.insert(self.active_conv, fresh_list.clone());
        self.timeline_list = fresh_list;
        cx.notify();
    }

    pub fn open_new_chat_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.new_chat_dialog_open = true;
        self.dialog_name_state
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.dialog_desc_state
            .update(cx, |s, cx| s.set_value("", window, cx));
        self.dialog_selected_members.clear();
        cx.notify();
    }

    pub fn submit_new_chat_dialog(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let name = crate::decode_emojis_from_input(&self.dialog_name_state.read(cx).value())
            .into_owned();
        let desc = crate::decode_emojis_from_input(&self.dialog_desc_state.read(cx).value())
            .into_owned();
        let members = std::mem::take(&mut self.dialog_selected_members);
        let new_id = if self.new_chat_is_group {
            self.store.create_group_chat(&name, &desc, members)
        } else {
            self.store.create_direct_chat(&name, &desc, true)
        };
        self.new_chat_dialog_open = false;
        self.persist_now();
        self.select_conversation(new_id, window, cx);
    }

    pub fn set_group_read_only(
        &mut self,
        conv_id: ConvId,
        read_only: bool,
        cx: &mut Context<Self>,
    ) {
        let old_len = self.store.conv(conv_id).map_or(0, |c| c.messages.len());
        if !self.store.set_group_read_only(conv_id, read_only) {
            return;
        }
        let new_len = self.store.conv(conv_id).map_or(0, |c| c.messages.len());
        if new_len > old_len {
            if let Some(ls) = self.timeline_lists.get(&conv_id).cloned() {
                if old_len > 0 {
                    ls.remeasure_items((old_len - 1)..old_len);
                }
                ls.splice(old_len..old_len, new_len - old_len);
                if ls.is_following_tail() {
                    ls.scroll_to_end();
                }
            }
        }
        self.persist_now();
        cx.notify();
    }

    pub fn open_invite_link_dialog(&mut self, cx: &mut Context<Self>) {
        self.invite_link_copied = false;
        self.add_contacts_dialog_open = false;
        self.invite_link_dialog_open = true;
        cx.notify();
    }

    pub fn copy_active_invite_link(&mut self, cx: &mut Context<Self>) {
        if let Some(url) = self
            .store
            .conv(self.active_conv)
            .filter(|c| c.is_group())
            .map(|c| c.invite_link())
        {
            cx.write_to_clipboard(ClipboardItem::new_string(url));
            self.invite_link_copied = true;
            cx.notify();
        }
    }

    pub fn reset_active_invite_link(&mut self, cx: &mut Context<Self>) {
        if self.store.reset_group_invite_link(self.active_conv).is_some() {
            self.invite_link_copied = false;
            cx.notify();
        }
    }

    pub fn open_add_contacts_dialog(&mut self, cx: &mut Context<Self>) {
        self.add_contacts_selected.clear();
        self.invite_link_dialog_open = false;
        self.add_contacts_dialog_open = true;
        cx.notify();
    }

    pub fn toggle_add_contact_selection(&mut self, uid: UserId, cx: &mut Context<Self>) {
        if let Some(pos) = self.add_contacts_selected.iter().position(|id| *id == uid) {
            self.add_contacts_selected.remove(pos);
        } else {
            self.add_contacts_selected.push(uid);
        }
        cx.notify();
    }

    pub fn submit_add_contacts(&mut self, cx: &mut Context<Self>) {
        let selected = std::mem::take(&mut self.add_contacts_selected);
        self.add_contacts_dialog_open = false;
        if selected.is_empty() {
            cx.notify();
            return;
        }
        let conv_id = self.active_conv;
        let old_len = self.store.conv(conv_id).map_or(0, |c| c.messages.len());
        let added = self.store.add_group_contacts(conv_id, &selected);
        if added > 0 {
            let new_len = self.store.conv(conv_id).map_or(0, |c| c.messages.len());
            if new_len > old_len {
                if old_len > 0 {
                    self.timeline_list.remeasure_items((old_len - 1)..old_len);
                }
                self.timeline_list.splice(old_len..old_len, new_len - old_len);
                self.timeline_list.set_follow_mode(FollowMode::Tail);
                self.timeline_list.scroll_to_end();
            }
            self.persist_now();
        }
        cx.notify();
    }

    pub fn cycle_featured_world(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.featured_world_idx = (self.featured_world_idx + 1) % FEATURED_WORLDS.len();
        let (tid, _, dark) = FEATURED_WORLDS[self.featured_world_idx];
        self.theme.theme_id = tid;
        self.theme.mode = if dark {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        self.start_theme_transition(window, cx);
    }

    pub fn start_theme_transition(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let running = self.theme.advance(window, cx);
        self.theme_animating = running;
        self.persist_now();
        if running {
            self.schedule_theme_frame(window, cx);
        }
        cx.notify();
    }

    pub fn preview_theme_transition(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let running = self.theme.advance(window, cx);
        self.theme_animating = running;
        if running {
            self.schedule_theme_frame(window, cx);
        }
        cx.notify();
    }

    fn schedule_theme_frame(&self, window: &mut Window, cx: &mut Context<Self>) {
        let entity = cx.entity().downgrade();
        window.on_next_frame(move |window, cx| {
            let _ = entity.update(cx, |this, cx| {
                let running = this.theme.advance(window, cx);
                this.theme_animating = running;
                if running {
                    this.schedule_theme_frame(window, cx);
                }
            });
        });
    }

    pub fn open_chat_context_menu(
        &mut self,
        conv_id: ConvId,
        pos: Point<Pixels>,
        cx: &mut Context<Self>,
    ) {
        self.chat_ctx_seq = self.chat_ctx_seq.wrapping_add(1);
        self.chat_context_menu = Some((conv_id, pos));
        self.last_chat_context_menu = Some((conv_id, pos));
        self.chat_context_mute_expanded = false;
        self.context_menu = None;
        self.emoji_picker_open = false;
        self.media_tray_open = false;
        cx.notify();
    }

    pub fn close_chat_context_menu(&mut self, cx: &mut Context<Self>) {
        self.chat_context_menu = None;
        self.chat_context_mute_expanded = false;
        cx.notify();
    }

    pub fn mark_all_chats_read(&mut self, cx: &mut Context<Self>) {
        self.store.mark_all_read();
        self.chat_context_menu = None;
        self.chat_context_mute_expanded = false;
        self.persist_now();
        cx.notify();
    }

    pub fn mark_conv_read(&mut self, conv_id: ConvId, cx: &mut Context<Self>) {
        self.store.mark_read(conv_id);
        self.chat_context_menu = None;
        self.chat_context_mute_expanded = false;
        self.persist_now();
        cx.notify();
    }

    pub fn toggle_conv_pin(&mut self, conv_id: ConvId, cx: &mut Context<Self>) {
        if let Some(c) = self.store.conv_mut(conv_id) {
            c.is_pinned_conv = !c.is_pinned_conv;
        }
        self.chat_context_menu = None;
        self.chat_context_mute_expanded = false;
        self.persist_now();
        cx.notify();
    }

    pub fn set_conv_mute(
        &mut self,
        conv_id: ConvId,
        duration: Option<MuteDuration>,
        cx: &mut Context<Self>,
    ) {
        if let Some(c) = self.store.conv_mut(conv_id) {
            c.set_mute(duration);
        }
        self.chat_context_menu = None;
        self.chat_context_mute_expanded = false;
        self.persist_now();
        cx.notify();
    }

    pub fn clear_chat(&mut self, conv_id: ConvId, cx: &mut Context<Self>) {
        let wrap_w = self.current_wrap_width();
        if !self.store.clear_conversation(conv_id, wrap_w) {
            return;
        }
        let fresh = Self::build_timeline_list(0, cx);
        self.timeline_lists.insert(conv_id, fresh.clone());
        if self.active_conv == conv_id {
            self.timeline_list = fresh;
            self.cancel_chat_smooth_scroll();
            self.last_timeline_pads = (0.0, 0.0);
            self.reply_to = None;
            self.editing_msg = None;
            self.context_menu = None;
            self.search_hits.clear();
            self.fresh_msg_times.clear();
            self.video_playback = None;
            self.active_scrub_drag = None;
            self.media_lightbox = None;
            self.voice_playback = None;
        }
        self.chat_context_menu = None;
        self.chat_context_mute_expanded = false;
        self.persist_now();
        cx.notify();
    }

    pub fn delete_chat(&mut self, conv_id: ConvId, window: &mut Window, cx: &mut Context<Self>) {
        self.chat_context_menu = None;
        self.chat_context_mute_expanded = false;
        if self
            .active_call
            .as_ref()
            .is_some_and(|c| c.conv_id == conv_id)
        {
            self.active_call = None;
        }
        self.timeline_lists.remove(&conv_id);
        let next = self.store.delete_conversation(conv_id);
        if self.active_conv == conv_id {
            if let Some(next_id) = next {
                self.select_conversation(next_id, window, cx);
            } else {
                self.cancel_chat_smooth_scroll();
                self.timeline_list = Self::build_timeline_list(0, cx);
                self.last_timeline_pads = (0.0, 0.0);
                self.show_info_drawer = false;
                self.reply_to = None;
                self.editing_msg = None;
                self.context_menu = None;
                self.mobile_in_chat = false;
                self.search_hits.clear();
            }
        }
        self.persist_now();
        cx.notify();
    }

    pub fn leave_group_chat(&mut self, conv_id: ConvId, cx: &mut Context<Self>) {
        let wrap_w = self.current_wrap_width();
        let old_len = self.store.conv(conv_id).map_or(0, |c| c.messages.len());
        if let Some(sys_mid) = self.store.leave_group(conv_id, wrap_w) {
            if self.active_conv == conv_id {
                self.mark_fresh_message(sys_mid);
                self.reply_to = None;
                self.media_tray_open = false;
                self.emoji_picker_open = false;
            }
            if let Some(ls) = self.timeline_lists.get(&conv_id).cloned() {
                if old_len > 0 {
                    ls.remeasure_items((old_len - 1)..old_len);
                }
                ls.splice(old_len..old_len, 1);
                if ls.is_following_tail() {
                    ls.scroll_to_end();
                }
            }
            self.persist_now();
        }
        self.chat_context_menu = None;
        self.chat_context_mute_expanded = false;
        cx.notify();
    }

    pub fn toggle_block_contact(&mut self, conv_id: ConvId, cx: &mut Context<Self>) {
        let wrap_w = self.current_wrap_width();
        let old_len = self.store.conv(conv_id).map_or(0, |c| c.messages.len());
        if let Some((now_blocked, sys_mid)) = self.store.toggle_block(conv_id, wrap_w) {
            if self.active_conv == conv_id {
                self.mark_fresh_message(sys_mid);
                if now_blocked {
                    self.reply_to = None;
                    self.media_tray_open = false;
                    self.emoji_picker_open = false;
                }
            }
            if let Some(ls) = self.timeline_lists.get(&conv_id).cloned() {
                if old_len > 0 {
                    ls.remeasure_items((old_len - 1)..old_len);
                }
                ls.splice(old_len..old_len, 1);
                if ls.is_following_tail() {
                    ls.scroll_to_end();
                }
            }
            self.persist_now();
        }
        self.chat_context_menu = None;
        self.chat_context_mute_expanded = false;
        cx.notify();
    }

    pub fn persist_now(&self) {
        let _ = save_state(&self.store, self.theme.to_prefs());
    }

    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    fn render_desktop_title_bar(&self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let active_title: SharedString = if self.settings_dialog_open {
            "Settings".into()
        } else {
            self.store
                .conv(self.active_conv)
                .map(|c| c.title.clone().into())
                .unwrap_or_else(|| "Hushpeer".into())
        };
        let is_dark = self.theme.mode == ThemeMode::Dark;
        let mode_symbol = if is_dark {
            Symbol::named("light_mode").unwrap_or(Symbol::AUTO_AWESOME)
        } else {
            Symbol::named("dark_mode").unwrap_or(Symbol::AUTO_AWESOME)
        };

        let (theme_fx, theme_st) = frame_pace::sample_interactive("tb-theme-toggle", window, cx);
        let (set_fx, set_st) = frame_pace::sample_interactive("tb-settings-btn", window, cx);
        let (set_sel_s, set_sel_e) =
            frame_pace::sample_selected("tb-settings-sel", self.settings_dialog_open, window, cx);

        let on_surf = color(ColorRole::ON_SURFACE);
        let on_surf_var = color(ColorRole::ON_SURFACE_VARIANT);
        let sec_cont = color(ColorRole::SECONDARY_CONTAINER);
        let on_sec_cont = color(ColorRole::ON_SECONDARY_CONTAINER);
        let tb_base = color(ColorRole::SURFACE_CONTAINER_LOWEST);

        let theme_bg = blend(tb_base, on_surf, theme_fx.state_layer_alpha());
        let theme_r = theme_fx.morph_radius(8.0, 5.0);

        let set_base = blend(tb_base, sec_cont, set_sel_e);
        let set_bg = blend(set_base, on_surf, set_fx.state_layer_alpha());
        let set_fg = blend(on_surf_var, on_sec_cont, set_sel_e);
        let set_r = set_fx.morph_radius(8.0 + 5.0 * set_sel_s.clamp(0.0, 1.0), 5.0);

        let labels = CaptionLabels {
            minimize: "Minimize".into(),
            maximize: "Maximize".into(),
            restore: "Restore".into(),
            close: "Close".into(),
        };

        TitleBar::new("hushpeer-titlebar", px(crate::TITLE_BAR_HEIGHT), labels)
            .w_full()
            .bg(tb_base)
            .gap(px(10.0))
            // Left: Embedded Hushpeer logo + brand name
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .gap(px(8.0))
                    .child(
                        img(crate::app_logo_image())
                            .size(px(18.0))
                            .rounded(px(5.0))
                            .object_fit(ObjectFit::Contain),
                    )
                    .child(
                        div()
                            .font_family(crate::brand_font_family())
                            .text_size(px(14.5))
                            .font_weight(FontWeight::EXTRA_BOLD)
                            .text_color(on_surf)
                            .child("Hushpeer"),
                    ),
            )
            // Center: Discord-style active conversation indicator (auto-hides on ultra-narrow windows to stay crisp!)
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_center()
                    .flex_1()
                    .min_w_0()
                    .px(px(10.0))
                    .when(self.last_viewport_w >= 540.0, |d| {
                        d.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(7.0))
                                .max_w(px(300.0))
                                .px(px(10.0))
                                .py(px(3.0))
                                .rounded_full()
                                .bg(color(ColorRole::SURFACE_CONTAINER_LOW).opacity(0.75))
                                .child(
                                    div()
                                        .flex_shrink_0()
                                        .size(px(6.5))
                                        .rounded_full()
                                        .bg(color(ColorRole::PRIMARY)),
                                )
                                .child(
                                    div()
                                        .overflow_hidden()
                                        .whitespace_nowrap()
                                        .text_ellipsis()
                                        .text_size(px(11.5))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(on_surf_var)
                                        .child(active_title),
                                ),
                        )
                    }),
            )
            // Right quick utility icons right beside Windows caption buttons (display-Hz hover/press/selection)
            .child(
                div()
                    .flex()
                    .items_center()
                    .flex_shrink_0()
                    .gap(px(2.0))
                    .child(title_bar_control(
                        frame_pace::bind_interactive(
                            div()
                                .id("tb-theme-toggle")
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(26.0))
                                .rounded(px(theme_r))
                                .bg(theme_bg)
                                .cursor_pointer()
                                .child(
                                    gpui_kit_material::icons::Icon::from(mode_symbol)
                                        .size(px(15.5))
                                        .color(blend(on_surf_var, on_surf, theme_fx.hover * 0.4)),
                                )
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.theme.toggle_mode();
                                    this.start_theme_transition(window, cx);
                                })),
                            theme_st,
                        ),
                    ))
                    .child(title_bar_control(
                        frame_pace::bind_interactive(
                            div()
                                .id("tb-settings-btn")
                                .flex()
                                .items_center()
                                .justify_center()
                                .size(px(26.0))
                                .rounded(px(set_r))
                                .bg(set_bg)
                                .cursor_pointer()
                                .child(
                                    gpui_kit_material::icons::Icon::from(Symbol::SETTINGS)
                                        .size(px(15.5))
                                        .color(set_fg),
                                )
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.settings_dialog_open = !this.settings_dialog_open;
                                    cx.notify();
                                })),
                            set_st,
                        ),
                    )),
            )
            .into_any_element()
    }
}

impl HushpeerApp {
    /// Sets the writing-direction prior (`bidi::set_conversation_prior`) from the last 30 text
    /// messages of the open conversation: +1 for each right-to-left message, -1 for each
    /// left-to-right one, averaged. It only breaks ties in messages whose own evidence is
    /// balanced, and decides messages without letters (emoji, numbers).
    fn refresh_direction_prior(&mut self) {
        let Some(conv) = self.store.conv(self.active_conv) else {
            return;
        };
        let key = (self.active_conv, conv.messages.len());
        if self.direction_prior_key == Some(key) {
            return;
        }
        self.direction_prior_key = Some(key);
        let mut sum = 0.0f32;
        let mut n = 0.0f32;
        // The conversation's word pairs, for phrases that come back with an insertion
        // (`bidi_islands::PhraseMemory`; in memory only).
        let mut phrases = hushpeer_core::bidi_islands::PhraseMemory::new();
        for (i, m) in conv.messages.iter().rev().take(300).enumerate() {
            let raw = self.store.arena.get(m.text_span());
            let text = match hushpeer_core::FunkyStyle::decode(m.kind(), raw) {
                Some((_, body)) => body,
                None if m.kind() == hushpeer_core::MsgKind::Regular => raw,
                None => continue,
            };
            phrases.remember(text);
            if i >= 60 || n >= 30.0 {
                continue;
            }
            let intent = hushpeer_core::bidi_intent::paragraph_intent(&text.replace('\n', " "), 0.0);
            if intent.source == hushpeer_core::bidi_intent::DirectionSource::Prior {
                continue;
            }
            sum += if intent.rtl { 1.0 } else { -1.0 };
            n += 1.0;
        }
        crate::bidi::set_conversation_prior(if n > 0.0 { sum / n } else { 0.0 });
        crate::bidi::set_conversation_phrases(phrases);
    }
}

/// A preview-only performance run: the active conversation is filled with thousands of
/// messages and scrolled continuously while the CPU time of every frame (from the start of the
/// app's render to the end of paint, without the GPU) is recorded; the statistics are printed
/// at the end and the app quits.
pub struct PerfRun {
    pub label: String,
    pub started: std::time::Instant,
    pub duration: std::time::Duration,
    /// Pixels scrolled per frame (towards older messages; the direction flips at the ends).
    pub step: f32,
    pub frame_start: std::rc::Rc<std::cell::Cell<Option<std::time::Instant>>>,
    pub samples: std::rc::Rc<std::cell::RefCell<Vec<f32>>>,
    pub done: bool,
}

impl PerfRun {
    /// Frame-time statistics in milliseconds: count, mean, p50, p95, p99, max.
    pub fn summary(samples: &[f32]) -> (usize, f32, f32, f32, f32, f32) {
        if samples.is_empty() {
            return (0, 0.0, 0.0, 0.0, 0.0, 0.0);
        }
        let mut sorted = samples.to_vec();
        sorted.sort_by(f32::total_cmp);
        let pct = |p: f32| sorted[((sorted.len() - 1) as f32 * p).round() as usize];
        let mean = sorted.iter().sum::<f32>() / sorted.len() as f32;
        (sorted.len(), mean, pct(0.5), pct(0.95), pct(0.99), sorted[sorted.len() - 1])
    }
}

impl HushpeerApp {
    /// Starts a performance run (preview only). `styled`: half the messages are styled, in
    /// every style and many languages; otherwise plain multilingual messages only.
    pub fn start_perf_run(&mut self, styled: bool, seconds: u64, cx: &mut Context<Self>) {
        use hushpeer_core::{DeliveryState, FunkyStyle};
        const COUNT: usize = 4000;
        let cid = self.active_conv;
        let me = self.store.me;
        let peer = self
            .store
            .conv(cid)
            .and_then(|c| match &c.kind {
                hushpeer_core::ConvKind::Direct { peer, .. } => Some(*peer),
                hushpeer_core::ConvKind::Group { members, .. } => {
                    members.iter().find(|(u, _)| *u != me).map(|(u, _)| *u)
                }
            })
            .unwrap_or(me);
        let wrap_w = self.current_wrap_width();
        let plain = [
            "Hey حبيبي كيف حالك؟ اشتقتلك كثير",
            "Zoom ב-10:30, אל תאחרו! הקישור: https://meet.example/abc",
            "The new build renders every frame in well under a millisecond on my laptop.",
            "تجربة الكتابة مع انجليزي hello madam بل",
            "שלום! זו הודעה ארוכה בעברית כדי לבדוק שהשורות נשברות בסדר הנכון מימין לשמאל.",
            "Mixed: hello مرحبا שלום नमस्ते 你好 こんにちは 안녕하세요 🎉🇨🇦",
            "Pneumonoultramicroscopicsilicovolcanoconiosisandsomemorelettersthatneverend",
            "سلام دوستان، امروز ساعت ۸ همدیگر را ببینیم؟ 🙂",
        ];
        let samples: Vec<&str> = crate::style_matrix::PAGES
            .iter()
            .flat_map(|page| page.iter().map(|(_, text)| *text))
            .chain(["GGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGG", "Let's go! 🎉"])
            .collect();
        for i in 0..COUNT {
            let sender = if i % 3 == 0 { me } else { peer };
            if styled && i % 2 == 0 {
                let style = FunkyStyle::ALL[(i / 2) % FunkyStyle::ALL.len()];
                let text = samples[(i / 2 / FunkyStyle::ALL.len()) % samples.len()];
                let (kind, payload) = style.encode(text);
                let _ = self.store.append_message(
                    cid, sender, &payload, kind, None, DeliveryState::Read, false, wrap_w,
                );
            } else {
                let _ = self.store.append_message(
                    cid,
                    sender,
                    plain[i % plain.len()],
                    hushpeer_core::MsgKind::Regular,
                    None,
                    DeliveryState::Read,
                    false,
                    wrap_w,
                );
            }
        }
        self.string_cache.clear();
        let new_len = self.store.conv(cid).map_or(0, |c| c.messages.len());
        self.fresh_msg_times.clear();
        self.animated_after_msg_id = self.store.max_msg_id();
        self.cancel_chat_smooth_scroll();
        self.last_timeline_pads = (0.0, 0.0);
        let fresh_list = Self::build_timeline_list(new_len, cx);
        fresh_list.scroll_to_end();
        self.timeline_lists.insert(cid, fresh_list.clone());
        self.timeline_list = fresh_list;
        crate::perf_spans::enable(true);
        self.perf_run = Some(PerfRun {
            label: if styled { "styled".into() } else { "plain".into() },
            started: std::time::Instant::now(),
            duration: std::time::Duration::from_secs(seconds),
            step: 9.0,
            frame_start: std::rc::Rc::default(),
            samples: std::rc::Rc::default(),
            done: false,
        });
        cx.notify();
    }

    /// One frame of a performance run: starts the frame's clock, scrolls, and ends the run.
    fn perf_frame(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(run) = self.perf_run.as_mut() else {
            return;
        };
        if run.done {
            return;
        }
        if run.started.elapsed() >= run.duration {
            run.done = true;
            let samples = run.samples.borrow().clone();
            // Skip the first frames (the list measuring its first items, caches filling).
            let steady = if samples.len() > 30 { &samples[30..] } else { &samples[..] };
            let (n, mean, p50, p95, p99, max) = PerfRun::summary(steady);
            let report = format!(
                "PERF {}: {n} frames, cpu ms per frame: mean {mean:.2} p50 {p50:.2} p95 {p95:.2} p99 {p99:.2} max {max:.2}\nPERF sections (whole run):\n{}",
                run.label,
                crate::perf_spans::report(samples.len()),
            );
            println!("{report}");
            // Release builds on Windows have no console: keep a copy next to where it was run.
            let _ = std::fs::write("hushpeer-perf.txt", format!("{report}\n"));
            cx.quit();
            return;
        }
        run.frame_start.set(Some(std::time::Instant::now()));
        let top = self.timeline_list.logical_scroll_top();
        if top.item_ix == 0 && top.offset_in_item <= px(1.0) {
            run.step = -run.step.abs();
        } else if self.timeline_list.is_scrolled_to_end() == Some(true) {
            run.step = run.step.abs();
        }
        self.timeline_list.scroll_by(px(-run.step));
        crate::frame_pace::request_vsync_frame(window, cx);
    }

    /// Capture-phase window mouse listener active strictly while scrubbing a voice/video bar
    /// or panning a zoomed lightbox image/video. Runs in `DispatchPhase::Capture` so releasing
    /// over any child (`on_click`, `.occlude()`, buttons) or outside the window never leaves
    /// a drag stuck to the cursor.
    fn drag_capture_guard(&self, cx: &mut Context<Self>) -> Option<AnyElement> {
        let is_scrubbing = self.active_scrub_drag.is_some();
        let is_panning = self
            .media_lightbox
            .as_ref()
            .is_some_and(|lb| lb.dragging_pan.is_some());
        if !is_scrubbing && !is_panning {
            return None;
        }
        let view = cx.entity().clone();
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let v_move = view.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase != DispatchPhase::Capture {
                            return;
                        }
                        if !event.dragging() {
                            v_move.update(cx, |this, cx| {
                                this.end_scrub_drag(cx);
                                if let Some(lb) = this.media_lightbox.as_mut() {
                                    if lb.dragging_pan.take().is_some() {
                                        cx.notify();
                                    }
                                }
                            });
                            return;
                        }
                        let pos = event.position;
                        let handled = v_move.update(cx, |this, cx| {
                            if this.active_scrub_drag.is_some() {
                                this.update_scrub_drag(f32::from(pos.x), cx);
                                true
                            } else if let Some(lb) = this.media_lightbox.as_mut() {
                                if let Some((sx, sy, px0, py0)) = lb.dragging_pan {
                                    let max_pan = (lb.zoom - 1.0).max(0.0) * 340.0;
                                    lb.pan_x = (px0 + f32::from(pos.x) - sx).clamp(-max_pan, max_pan);
                                    lb.pan_y = (py0 + f32::from(pos.y) - sy).clamp(-max_pan, max_pan);
                                    cx.notify();
                                    true
                                } else {
                                    false
                                }
                            } else {
                                false
                            }
                        });
                        if handled {
                            cx.stop_propagation();
                        }
                    });

                    let v_up = view.clone();
                    window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                        if phase != DispatchPhase::Capture || event.button != MouseButton::Left {
                            return;
                        }
                        let handled = v_up.update(cx, |this, cx| {
                            let mut ended = false;
                            if this.active_scrub_drag.take().is_some() {
                                ended = true;
                            }
                            if let Some(lb) = this.media_lightbox.as_mut() {
                                if lb.dragging_pan.take().is_some() {
                                    ended = true;
                                }
                            }
                            if ended {
                                cx.notify();
                            }
                            ended
                        });
                        if handled {
                            cx.stop_propagation();
                        }
                    });
                },
            )
            .absolute()
            .size_0()
            .into_any_element(),
        )
    }

    /// The probe painted last in the window: records the frame's CPU time.
    fn perf_probe(&self) -> Option<AnyElement> {
        let run = self.perf_run.as_ref().filter(|run| !run.done)?;
        let (start, samples) = (run.frame_start.clone(), run.samples.clone());
        Some(
            canvas(|_, _, _| {}, move |_, _, _, _| {
                if let Some(t0) = start.take() {
                    samples.borrow_mut().push(t0.elapsed().as_secs_f32() * 1000.0);
                }
            })
            .absolute()
            .size_0()
            .into_any_element(),
        )
    }
}

impl Render for HushpeerApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        motion::set_motion_scheme(MotionScheme::Expressive);
        if let Some(page) = self.style_matrix_page {
            return crate::style_matrix::render_style_matrix(page);
        }
        self.perf_frame(window, cx);
        let _render_span = crate::perf_spans::span("app render (views only)");

        let vp = window.viewport_size();
        self.last_viewport_w = f32::from(vp.width).max(320.0);
        self.last_viewport_h = f32::from(vp.height).max(400.0);

        let compact = self.last_viewport_w < COMPACT_BREAKPOINT_PX;
        let expanded = self.last_viewport_w >= 1100.0;
        let wrap_w = self.current_wrap_width();
        self.refresh_direction_prior();

        // Advance active video & voice playback smoothly at native display VSync Hz
        // (covers inline timeline players, Info Drawer voice list, compact mode, and lightbox alike).
        if let Some(vp) = &mut self.video_playback {
            if vp.playing {
                let total_ms = (vp.duration_sec.max(1) as f32) * 1000.0;
                if vp.live_elapsed_ms() >= total_ms {
                    vp.base_elapsed_ms = total_ms;
                    vp.playing = false;
                } else {
                    frame_pace::request_vsync_frame(window, cx);
                }
            }
        }
        if let Some(pb) = &self.voice_playback {
            if pb.playing {
                let speed =
                    VOICE_PLAYBACK_SPEEDS[self.voice_playback_speed_idx % VOICE_PLAYBACK_SPEEDS.len()];
                let total_ms = (pb.duration_sec.max(1) as f32) * 1000.0;
                if pb.live_elapsed_ms(speed) >= total_ms {
                    self.voice_playback = None;
                } else {
                    frame_pace::request_vsync_frame(window, cx);
                }
            }
        }

        let unread_all = self.store.total_unread();
        let unread_dm = self.store.unread_direct();
        let unread_grp = self.store.unread_groups();

        let nav_items = vec![
            NavItem::new("all", "All", NavIcon::symbol(Symbol::FORUM))
                .badge(if unread_all > 0 {
                    NavBadge::Large(format!("{unread_all}").into())
                } else {
                    NavBadge::None
                }),
            NavItem::new("direct", "Direct", NavIcon::symbol(Symbol::PERSON))
                .badge(if unread_dm > 0 {
                    NavBadge::Large(format!("{unread_dm}").into())
                } else {
                    NavBadge::None
                }),
            NavItem::new("groups", "Groups", NavIcon::symbol(Symbol::GROUPS))
                .badge(if unread_grp > 0 {
                    NavBadge::Large(format!("{unread_grp}").into())
                } else {
                    NavBadge::None
                }),
            NavItem::new("settings", "Settings", NavIcon::symbol(Symbol::SETTINGS)),
        ];

        let root_bg = color(ColorRole::SURFACE_CONTAINER_LOWEST);
        let selected_nav = if self.settings_dialog_open {
            "settings"
        } else {
            self.nav_tab
        };

        if compact {
            let vp_w = self.last_viewport_w;
            let chat_t = motion::token_value(
                "compact-chat-t",
                if self.mobile_in_chat { 1.0 } else { 0.0 },
                motion::MotionToken::DefaultSpatial,
                window,
                cx,
            );
            let chat_a = motion::token_value(
                "compact-chat-a",
                if self.mobile_in_chat { 1.0 } else { 0.0 },
                motion::MotionToken::FastEffects,
                window,
                cx,
            )
            .clamp(0.0, 1.0);
            let info_t = motion::token_value(
                "compact-info-t",
                if self.mobile_in_chat && self.show_info_drawer {
                    1.0
                } else {
                    0.0
                },
                motion::MotionToken::DefaultSpatial,
                window,
                cx,
            );
            let info_a = motion::token_value(
                "compact-info-a",
                if self.mobile_in_chat && self.show_info_drawer {
                    1.0
                } else {
                    0.0
                },
                motion::MotionToken::FastEffects,
                window,
                cx,
            )
            .clamp(0.0, 1.0);

            let show_list = chat_t < 0.995;
            let show_chat = chat_t > 0.005;
            let show_info = info_t > 0.005;

            let list_el = show_list.then(|| render_sidebar(self, true, window, cx));
            let chat_el = show_chat.then(|| render_timeline_pane(self, true, wrap_w, window, cx));
            let info_el = show_info.then(|| render_info_drawer(self, true, window, cx));

            let mut compact_root = div()
                .relative()
                .flex()
                .flex_col()
                .size_full()
                .bg(root_bg)
                .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                    if this.active_scrub_drag.is_some() {
                        if e.dragging() {
                            this.update_scrub_drag(f32::from(e.position.x), cx);
                        } else {
                            this.end_scrub_drag(cx);
                        }
                    } else if let Some(lb) = this.media_lightbox.as_mut() {
                        if let Some((sx, sy, px0, py0)) = lb.dragging_pan {
                            if e.dragging() {
                                let max_pan = (lb.zoom - 1.0).max(0.0) * 340.0;
                                lb.pan_x = (px0 + f32::from(e.position.x) - sx).clamp(-max_pan, max_pan);
                                lb.pan_y = (py0 + f32::from(e.position.y) - sy).clamp(-max_pan, max_pan);
                                cx.notify();
                            } else {
                                lb.dragging_pan = None;
                                cx.notify();
                            }
                        }
                    }
                }))
                .capture_any_mouse_up(cx.listener(|this, e: &MouseUpEvent, _, cx| {
                    if e.button == MouseButton::Left {
                        this.end_scrub_drag(cx);
                        if let Some(lb) = this.media_lightbox.as_mut() {
                            if lb.dragging_pan.take().is_some() {
                                cx.notify();
                            }
                        }
                    }
                }))
                .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                    this.end_scrub_drag(cx);
                    if let Some(lb) = this.media_lightbox.as_mut() {
                        if lb.dragging_pan.take().is_some() {
                            cx.notify();
                        }
                    }
                }))
                .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                    if e.keystroke.key == "escape" {
                        if this.media_lightbox.is_some() {
                            this.close_media_lightbox(cx);
                            return;
                        }
                        if let Some(call) = this.active_call.as_mut() {
                            if !call.minimized {
                                call.minimized = true;
                                cx.notify();
                                return;
                            }
                        }
                        if this.camera_capture.is_some() {
                            this.camera_capture = None;
                            cx.notify();
                            return;
                        }
                        if this.in_chat_search_open {
                            this.close_in_chat_search(window, cx);
                            return;
                        }
                        if this.forward_dialog_msg.is_some()
                            || this.read_receipts_dialog_msg.is_some()
                        {
                            this.forward_dialog_msg = None;
                            this.forward_selected_convs.clear();
                            this.read_receipts_dialog_msg = None;
                            cx.notify();
                            return;
                        }
                        if this.editing_msg.is_some() {
                            this.cancel_edit_message(window, cx);
                            return;
                        }
                        if this.context_menu.is_some()
                            || this.chat_context_menu.is_some()
                            || this.emoji_picker_open
                            || this.media_tray_open
                            || this.voice_recording.is_some()
                        {
                            this.context_menu = None;
                            this.chat_context_menu = None;
                            this.chat_context_mute_expanded = false;
                            this.emoji_picker_open = false;
                            this.media_tray_open = false;
                            this.voice_recording = None;
                        } else if this.settings_dialog_open {
                            this.settings_dialog_open = false;
                        } else if this.show_info_drawer {
                            this.show_info_drawer = false;
                        } else if this.mobile_in_chat {
                            this.mobile_in_chat = false;
                        }
                        cx.notify();
                    }
                }));
            #[cfg(not(any(target_os = "android", target_os = "ios")))]
            {
                compact_root = compact_root.child(self.render_desktop_title_bar(window, cx));
            }
            let set_t = motion::token_value(
                "compact-settings-t",
                if self.settings_dialog_open { 1.0 } else { 0.0 },
                motion::MotionToken::DefaultSpatial,
                window,
                cx,
            );
            let set_a = motion::token_value(
                "compact-settings-a",
                if self.settings_dialog_open { 1.0 } else { 0.0 },
                motion::MotionToken::FastEffects,
                window,
                cx,
            )
            .clamp(0.0, 1.0);
            let show_settings_layer = set_t > 0.005 || set_a > 0.005;
            let show_chats_layer = set_t < 0.995 || set_a < 0.995;

            let chats_stage = show_chats_layer.then(|| {
                div()
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .overflow_hidden()
                    // Layer 1: Chats Menu + Bottom NavigationBar as one flush full-height screen
                    .when_some(list_el, |stage, el| {
                        let shift_x = -vp_w * 0.24 * chat_t.clamp(0.0, 1.15);
                        stage.child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(px(shift_x))
                                .w_full()
                                .flex()
                                .flex_col()
                                .opacity((1.0 - 0.42 * chat_a).clamp(0.0, 1.0))
                                .child(div().flex_1().min_h_0().w_full().child(el))
                                .child(
                                    NavigationBar::new("mobile-nav-bar", "Navigation")
                                        .items(nav_items.clone())
                                        .selected(selected_nav)
                                        .on_change(cx.listener(
                                            |this, val: &SharedString, _, cx| {
                                                if val.as_ref() == "settings" {
                                                    this.settings_dialog_open = true;
                                                } else {
                                                    this.settings_dialog_open = false;
                                                    this.nav_tab = match val.as_ref() {
                                                        "direct" => "direct",
                                                        "groups" => "groups",
                                                        _ => "all",
                                                    };
                                                    this.mobile_in_chat = false;
                                                }
                                                cx.notify();
                                            },
                                        )),
                                ),
                        )
                    })
                    // Layer 2: Active Chat (pure horizontal right -> left slide at constant full height!)
                    .when_some(chat_el, |stage, el| {
                        let enter_x = vp_w * (1.0 - chat_t);
                        let shift_info = -vp_w * 0.20 * info_t.clamp(0.0, 1.15);
                        let x = enter_x + shift_info;
                        let moving = chat_t < 0.99 || info_t > 0.01;
                        stage.child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(px(x))
                                .w_full()
                                .opacity((1.0 - 0.35 * info_a).clamp(0.0, 1.0))
                                .when(moving, |d| d.shadow(elevation::level(4)))
                                .child(el),
                        )
                    })
                    // Layer 3: Conversation Info (pure horizontal right -> left slide over active chat)
                    .when_some(info_el, |stage, el| {
                        let x = vp_w * (1.0 - info_t);
                        stage.child(
                            div()
                                .absolute()
                                .top_0()
                                .bottom_0()
                                .left(px(x))
                                .w_full()
                                .shadow(elevation::level(4))
                                .child(el),
                        )
                    })
            });

            let settings_stage = show_settings_layer.then(|| {
                let lift_y = ((1.0 - set_t) * 18.0).clamp(-8.0, 22.0);
                div()
                    .absolute()
                    .inset_0()
                    .top(px(lift_y))
                    .opacity(set_a)
                    .flex()
                    .flex_col()
                    .bg(root_bg)
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .w_full()
                            .child(render_settings_page(self, true, window, cx)),
                    )
                    .child(
                        NavigationBar::new("mobile-nav-bar-settings", "Navigation")
                            .items(nav_items.clone())
                            .selected(selected_nav)
                            .on_change(cx.listener(|this, val: &SharedString, _, cx| {
                                if val.as_ref() == "settings" {
                                    this.settings_dialog_open = true;
                                } else {
                                    this.settings_dialog_open = false;
                                    this.nav_tab = match val.as_ref() {
                                        "direct" => "direct",
                                        "groups" => "groups",
                                        _ => "all",
                                    };
                                    this.mobile_in_chat = false;
                                }
                                cx.notify();
                            })),
                    )
            });

            let compact_body = div()
                .relative()
                .flex_1()
                .min_h_0()
                .w_full()
                .flex()
                .flex_col()
                .overflow_hidden()
                .children(chats_stage)
                .children(settings_stage);
            return compact_root
                .children(render_minimized_call_bar(self, window, cx))
                .child(compact_body)
                .children(render_chat_context_menu_overlay(self, window, cx))
                .children(render_voice_call_overlay(self, window, cx))
                .children(render_camera_overlay(self, window, cx))
                .children(render_media_lightbox_overlay(self, window, cx))
                .child(render_new_chat_dialog(self, window, cx))
                .child(render_invite_link_dialog(self, cx))
                .child(render_add_contacts_dialog(self, window, cx))
                .child(render_forward_message_dialog(self, window, cx))
                .child(render_read_receipts_dialog(self, cx))
                .children(self.drag_capture_guard(cx))
                .children(self.perf_probe())
                .into_any_element();
        }

        let sidebar_t = motion::token_value(
            "chats-menu-open-t",
            if self.chats_menu_open { 1.0 } else { 0.0 },
            motion::MotionToken::DefaultSpatial,
            window,
            cx,
        );
        let sidebar_a = motion::token_value(
            "chats-menu-open-a",
            if self.chats_menu_open { 1.0 } else { 0.0 },
            motion::MotionToken::FastEffects,
            window,
            cx,
        )
        .clamp(0.0, 1.0);
        let sb_full_w = sidebar_width_for(self.last_viewport_w);

        let drawer_t = motion::token_value(
            "info-drawer-open",
            if self.show_info_drawer { 1.0 } else { 0.0 },
            motion::MotionToken::DefaultSpatial,
            window,
            cx,
        );
        let drawer_alpha = motion::token_value(
            "info-drawer-alpha",
            if self.show_info_drawer { 1.0 } else { 0.0 },
            motion::MotionToken::FastEffects,
            window,
            cx,
        )
        .clamp(0.0, 1.0);

        let rail = NavigationRail::new("hushpeer-rail", "Main navigation")
            .container(ColorRole::SURFACE_CONTAINER_LOWEST)
            .items(nav_items)
            .selected(selected_nav)
            .fab(
                Fab::new("rail-new-fab", Symbol::ADD, "New chat")
                    .color(FabColor::TertiaryContainer)
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.open_new_chat_dialog(window, cx);
                    })),
            )
            .on_change(cx.listener(|this, val: &SharedString, _, cx| {
                if val.as_ref() == "settings" {
                    this.settings_dialog_open = true;
                } else {
                    this.settings_dialog_open = false;
                    this.chats_menu_open = true;
                    this.nav_tab = match val.as_ref() {
                        "direct" => "direct",
                        "groups" => "groups",
                        _ => "all",
                    };
                }
                cx.notify();
            }));

        let mut root = div()
            .relative()
            .flex()
            .flex_col()
            .size_full()
            .bg(root_bg)
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.active_scrub_drag.is_some() {
                    if e.dragging() {
                        this.update_scrub_drag(f32::from(e.position.x), cx);
                    } else {
                        this.end_scrub_drag(cx);
                    }
                } else if let Some(lb) = this.media_lightbox.as_mut() {
                    if let Some((sx, sy, px0, py0)) = lb.dragging_pan {
                        if e.dragging() {
                            let max_pan = (lb.zoom - 1.0).max(0.0) * 340.0;
                            lb.pan_x = (px0 + f32::from(e.position.x) - sx).clamp(-max_pan, max_pan);
                            lb.pan_y = (py0 + f32::from(e.position.y) - sy).clamp(-max_pan, max_pan);
                            cx.notify();
                        } else {
                            lb.dragging_pan = None;
                            cx.notify();
                        }
                    }
                }
            }))
            .capture_any_mouse_up(cx.listener(|this, e: &MouseUpEvent, _, cx| {
                if e.button == MouseButton::Left {
                    this.end_scrub_drag(cx);
                    if let Some(lb) = this.media_lightbox.as_mut() {
                        if lb.dragging_pan.take().is_some() {
                            cx.notify();
                        }
                    }
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.end_scrub_drag(cx);
                if let Some(lb) = this.media_lightbox.as_mut() {
                    if lb.dragging_pan.take().is_some() {
                        cx.notify();
                    }
                }
            }))
            .on_key_down(cx.listener(|this, e: &KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" && this.media_lightbox.is_some() {
                    this.close_media_lightbox(cx);
                    return;
                }
                if (e.keystroke.modifiers.control || e.keystroke.modifiers.platform)
                    && e.keystroke.key == "b"
                {
                    this.chats_menu_open = !this.chats_menu_open;
                    cx.notify();
                    return;
                }
                if (e.keystroke.modifiers.control || e.keystroke.modifiers.platform)
                    && e.keystroke.key == "f"
                {
                    if this.in_chat_search_open {
                        this.close_in_chat_search(window, cx);
                    } else {
                        this.in_chat_search_open = true;
                        this.in_chat_search_state.update(cx, |s, cx| {
                            s.focus(window, cx);
                        });
                        cx.notify();
                    }
                    return;
                }
                if e.keystroke.key == "escape" {
                    if this.camera_capture.is_some() {
                        this.camera_capture = None;
                        cx.notify();
                        return;
                    }
                    if let Some(call) = this.active_call.as_mut() {
                        if !call.minimized {
                            call.minimized = true;
                            cx.notify();
                            return;
                        }
                    }
                    if this.settings_dialog_open {
                        this.settings_dialog_open = false;
                        cx.notify();
                        return;
                    }
                    if this.in_chat_search_open {
                        this.close_in_chat_search(window, cx);
                        return;
                    }
                    if this.forward_dialog_msg.is_some()
                        || this.read_receipts_dialog_msg.is_some()
                    {
                        this.forward_dialog_msg = None;
                        this.forward_selected_convs.clear();
                        this.read_receipts_dialog_msg = None;
                        cx.notify();
                        return;
                    }
                    if this.editing_msg.is_some() {
                        this.cancel_edit_message(window, cx);
                        return;
                    }
                    if this.context_menu.is_some()
                        || this.chat_context_menu.is_some()
                        || this.emoji_picker_open
                        || this.media_tray_open
                        || this.voice_recording.is_some()
                    {
                        this.context_menu = None;
                        this.chat_context_menu = None;
                        this.chat_context_mute_expanded = false;
                        this.emoji_picker_open = false;
                        this.media_tray_open = false;
                        this.voice_recording = None;
                        cx.notify();
                    }
                }
            }));

        #[cfg(not(any(target_os = "android", target_os = "ios")))]
        {
            root = root.child(self.render_desktop_title_bar(window, cx));
        }

        let settings_t = motion::token_value(
            "desktop-settings-t",
            if self.settings_dialog_open { 1.0 } else { 0.0 },
            motion::MotionToken::DefaultSpatial,
            window,
            cx,
        );
        let settings_a = motion::token_value(
            "desktop-settings-a",
            if self.settings_dialog_open { 1.0 } else { 0.0 },
            motion::MotionToken::FastEffects,
            window,
            cx,
        )
        .clamp(0.0, 1.0);
        let show_settings_pane = settings_t > 0.005 || settings_a > 0.005;
        let show_chats_pane = settings_t < 0.995 || settings_a < 0.995;

        let chats_workspace = show_chats_pane.then(|| {
            let chat_shift_x = -(settings_t * 16.0).clamp(-4.0, 20.0);
            div()
                .relative()
                .left(px(chat_shift_x))
                .opacity((1.0 - settings_a).clamp(0.0, 1.0))
                .flex()
                .flex_row()
                .flex_1()
                .min_w_0()
                .h_full()
                .min_h_0()
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .min_h_0()
                        .when(sidebar_t > 0.005, |d| {
                            let slot_w = ((sb_full_w + 8.0) * sidebar_t)
                                .clamp(0.0, sb_full_w + 26.0);
                            let slide_x = -((1.0 - sidebar_t) * 24.0).clamp(-10.0, 28.0);
                            d.child(
                                div()
                                    .flex_shrink_0()
                                    .w(px(slot_w))
                                    .h_full()
                                    .min_h_0()
                                    .overflow_hidden()
                                    .opacity(sidebar_a)
                                    .child(
                                        div()
                                            .relative()
                                            .left(px(slide_x))
                                            .w(px(sb_full_w + 8.0))
                                            .h_full()
                                            .min_h_0()
                                            .pr(px(8.0))
                                            .child(render_sidebar(self, false, window, cx)),
                                    ),
                            )
                        })
                        .child(render_timeline_pane(self, false, wrap_w, window, cx)),
                )
                .when(drawer_t > 0.005 && expanded, |d| {
                    let cur_w = (352.0 * drawer_t).clamp(0.0, 368.0);
                    d.child(
                        div()
                            .w(px(cur_w))
                            .h_full()
                            .overflow_hidden()
                            .opacity(drawer_alpha)
                            .child(
                                div()
                                    .w(px(352.0))
                                    .h_full()
                                    .pl(px(8.0))
                                    .child(render_info_drawer(self, false, window, cx)),
                            ),
                    )
                })
                .when(drawer_t > 0.005 && !expanded, |d| {
                    let slide_x = ((1.0 - drawer_t) * 368.0).max(-12.0);
                    d.child(
                        div()
                            .id("drawer-scrim")
                            .occlude()
                            .absolute()
                            .inset_0()
                            .bg(gpui::black().opacity(0.28 * drawer_alpha))
                            .on_scroll(|_, _, cx| cx.stop_propagation())
                            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                                this.show_info_drawer = false;
                                cx.notify();
                            }))
                            .child(
                                div()
                                    .absolute()
                                    .top_0()
                                    .right(px(8.0 - slide_x))
                                    .bottom(px(8.0))
                                    .w(px(344.0))
                                    .rounded(px(26.0))
                                    .shadow_xl()
                                    .on_mouse_down(MouseButton::Left, |_, _, cx| {
                                        cx.stop_propagation()
                                    })
                                    .child(render_info_drawer(self, false, window, cx)),
                            ),
                    )
                })
        });

        let settings_workspace = show_settings_pane.then(|| {
            let enter_x = ((1.0 - settings_t) * 22.0).clamp(-8.0, 26.0);
            div()
                .absolute()
                .inset_0()
                .left(px(enter_x))
                .opacity(settings_a)
                .flex()
                .flex_row()
                .bg(root_bg)
                .child(render_settings_page(self, false, window, cx))
        });

        let main_workspace = div()
            .relative()
            .flex()
            .flex_row()
            .flex_1()
            .min_w_0()
            .h_full()
            .min_h_0()
            .overflow_hidden()
            .children(chats_workspace)
            .children(settings_workspace);

        root.children(render_minimized_call_bar(self, window, cx)).child(
            div()
                .relative()
                .flex()
                .flex_row()
                .flex_1()
                .min_h_0()
                .w_full()
                .pr(px(8.0))
                .pb(px(8.0))
                .child(rail)
                .child(main_workspace),
        )
        .children(render_chat_context_menu_overlay(self, window, cx))
        .children(render_voice_call_overlay(self, window, cx))
        .children(render_camera_overlay(self, window, cx))
        .children(render_media_lightbox_overlay(self, window, cx))
        .child(render_new_chat_dialog(self, window, cx))
        .child(render_invite_link_dialog(self, cx))
        .child(render_add_contacts_dialog(self, window, cx))
        .child(render_forward_message_dialog(self, window, cx))
        .child(render_read_receipts_dialog(self, cx))
        .children(self.drag_capture_guard(cx))
        .children(self.perf_probe())
        .into_any_element()
    }
}
