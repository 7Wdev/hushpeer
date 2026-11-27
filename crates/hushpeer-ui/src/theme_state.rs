//! Material 3 Expressive theme presets, dark/light mode, contrast, and spring transitions.

use gpui::{App, Rgba, Window};
use gpui_kit_material::color::themes::{ALL as ALL_THEMES, Contrast, ThemeId, ThemeMode};
use gpui_kit_material::color::Scheme;
use gpui_kit_material::theme;
use hushpeer_core::ThemePrefs;

/// Curated showcase worlds inspired by the Material 3 Expressive gallery.
pub const FEATURED_WORLDS: [(ThemeId, &str, bool); 8] = [
    (ThemeId::Expressive, "Obsidian Plum", true),
    (ThemeId::Vibrant, "Electric Violet", true),
    (ThemeId::Ocean, "Deep Indigo", true),
    (ThemeId::Sunset, "Espresso Coral", true),
    (ThemeId::Forest, "Emerald Mint", true),
    (ThemeId::Spring, "Buttercream Lime", false),
    (ThemeId::Autumn, "Blush Peach", false),
    (ThemeId::Baseline, "Material Baseline", false),
];

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThemeController {
    pub theme_id: ThemeId,
    pub mode: ThemeMode,
    pub contrast: Contrast,
    pub scale: f32,
}

impl Default for ThemeController {
    fn default() -> Self {
        Self {
            theme_id: ThemeId::Expressive,
            mode: ThemeMode::Dark,
            contrast: Contrast::Standard,
            scale: 1.0,
        }
    }
}

impl ThemeController {
    pub fn from_prefs(prefs: ThemePrefs) -> Self {
        let theme_id = ALL_THEMES
            .get(prefs.theme_idx as usize)
            .copied()
            .unwrap_or(ThemeId::Expressive);
        let mode = if prefs.dark_mode {
            ThemeMode::Dark
        } else {
            ThemeMode::Light
        };
        let contrast = match prefs.contrast_idx {
            1 => Contrast::Medium,
            2 => Contrast::High,
            _ => Contrast::Standard,
        };
        Self {
            theme_id,
            mode,
            contrast,
            scale: 1.0,
        }
    }

    pub fn to_prefs(self) -> ThemePrefs {
        let theme_idx = ALL_THEMES
            .iter()
            .position(|t| *t == self.theme_id)
            .unwrap_or(5) as u8;
        let contrast_idx = match self.contrast {
            Contrast::Standard => 0,
            Contrast::Medium => 1,
            Contrast::High => 2,
        };
        ThemePrefs {
            theme_idx,
            dark_mode: self.mode == ThemeMode::Dark,
            contrast_idx,
        }
    }

    pub fn scheme(self) -> Scheme {
        self.theme_id.scheme(self.mode, self.contrast)
    }

    pub fn toggle_mode(&mut self) {
        self.mode = match self.mode {
            ThemeMode::Dark => ThemeMode::Light,
            ThemeMode::Light => ThemeMode::Dark,
        };
    }

    pub fn cycle_contrast(&mut self) {
        self.contrast = match self.contrast {
            Contrast::Standard => Contrast::Medium,
            Contrast::Medium => Contrast::High,
            Contrast::High => Contrast::Standard,
        };
    }

    pub fn contrast_label(self) -> &'static str {
        match self.contrast {
            Contrast::Standard => "Standard",
            Contrast::Medium => "Medium",
            Contrast::High => "High",
        }
    }

    pub fn all_themes() -> &'static [ThemeId] {
        &ALL_THEMES
    }

    /// Drives Material's animated theme blend across frames until settled.
    pub fn advance(&self, window: &mut Window, cx: &mut App) -> bool {
        theme::advance_component_theme(self.scheme(), self.scale, window, cx)
    }

    /// Clean human-readable name for the active world / preset.
    pub fn display_world_name(self) -> &'static str {
        let is_dark = self.mode == ThemeMode::Dark;
        for (tid, label, dark) in FEATURED_WORLDS {
            if tid == self.theme_id && dark == is_dark {
                return label;
            }
        }
        human_theme_name(self.theme_id)
    }
}

/// Clean Title Case labels for all 20 Material 3 Expressive presets.
pub const fn human_theme_name(tid: ThemeId) -> &'static str {
    match tid {
        ThemeId::Autumn => "Autumn",
        ThemeId::Baseline => "Baseline",
        ThemeId::Brownbeige => "Brown Beige",
        ThemeId::Content => "Content",
        ThemeId::Desert => "Desert",
        ThemeId::Expressive => "Expressive",
        ThemeId::Fidelity => "Fidelity",
        ThemeId::Forest => "Forest",
        ThemeId::FruitSalad => "Fruit Salad",
        ThemeId::Highcontrast => "High Contrast",
        ThemeId::Monochrome => "Monochrome",
        ThemeId::Neutral => "Neutral",
        ThemeId::Ocean => "Ocean",
        ThemeId::Rainbow => "Rainbow",
        ThemeId::Sageivory => "Sage Ivory",
        ThemeId::Spring => "Spring",
        ThemeId::Summer => "Summer",
        ThemeId::Sunset => "Sunset",
        ThemeId::Tealcaramel => "Teal Caramel",
        ThemeId::Vibrant => "Vibrant",
    }
}

/// Live 4-dot M3 swatch preview `[PRIMARY, SECONDARY, TERTIARY, SURFACE_CONTAINER_HIGH]`.
pub fn scheme_preview_swatches(tid: ThemeId, mode: ThemeMode, contrast: Contrast) -> [Rgba; 4] {
    use gpui_kit_material::color::ColorRole;
    let s = tid.scheme(mode, contrast);
    [
        theme::rgba(s.get(ColorRole::PRIMARY)),
        theme::rgba(s.get(ColorRole::SECONDARY)),
        theme::rgba(s.get(ColorRole::TERTIARY)),
        theme::rgba(s.get(ColorRole::SURFACE_CONTAINER_HIGH)),
    ]
}

/// Distinct high-contrast M3 tonal avatar `(background, foreground)` pairs per member slot.
pub fn avatar_tone_colors(tone_slot: u8) -> (Rgba, Rgba) {
    use gpui_kit_material::color::ColorRole::*;
    use gpui_kit_material::theme::color;
    match tone_slot % 6 {
        0 => (color(PRIMARY_CONTAINER), color(ON_PRIMARY_CONTAINER)),
        1 => (color(TERTIARY_CONTAINER), color(ON_TERTIARY_CONTAINER)),
        2 => (color(SECONDARY_CONTAINER), color(ON_SECONDARY_CONTAINER)),
        3 => (color(PRIMARY), color(ON_PRIMARY)),
        4 => (color(TERTIARY), color(ON_TERTIARY)),
        _ => (color(SECONDARY), color(ON_SECONDARY)),
    }
}

/// Harmonious M3 tonal bubble & ink pair for each group member `tone_slot` (0..=5),
/// inspired by the multi-pastel / dark-tonal group bubbles in the M3 Expressive showcase.
pub fn member_bubble_colors(tone_slot: u8) -> (Rgba, Rgba, Rgba) {
    use gpui_kit_material::color::ColorRole::*;
    use gpui_kit_material::theme::color;
    match tone_slot % 5 {
        0 => (
            color(SURFACE_CONTAINER_HIGH),
            color(ON_SURFACE),
            color(PRIMARY),
        ),
        1 => (
            color(SECONDARY_CONTAINER),
            color(ON_SECONDARY_CONTAINER),
            color(SECONDARY),
        ),
        2 => (
            color(TERTIARY_CONTAINER),
            color(ON_TERTIARY_CONTAINER),
            color(TERTIARY),
        ),
        3 => (
            color(SURFACE_CONTAINER_HIGHEST),
            color(ON_SURFACE),
            color(TERTIARY),
        ),
        _ => (
            color(PRIMARY_CONTAINER),
            color(ON_PRIMARY_CONTAINER),
            color(PRIMARY),
        ),
    }
}
