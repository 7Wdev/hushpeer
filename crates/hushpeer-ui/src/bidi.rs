//! Writing direction for display.
//!
//! Hushpeer keeps text in logical (typing) order everywhere and lets the platform text system
//! reorder and shape it: CoreText on macOS and iOS, cosmic-text on Linux and Android, and
//! DirectWrite on Windows (through the patched `vendor/gpui-pre-windows`, whose upstream drew
//! right-to-left runs mirrored).
//!
//! What the platform cannot know is what the writer meant: Unicode takes a paragraph's direction
//! from its first letter, so "Hey حبيبي كيف حالك؟" would be laid out left to right. Direction
//! here comes from `hushpeer_core::bidi_intent`: the paragraph's matrix language (function words,
//! prefixes, punctuation, word balance) with the conversation's recent direction as a prior, and
//! each displayed line gets Unicode isolates around embedded phrases, numbers and links.

use std::sync::atomic::{AtomicI32, Ordering};

pub use hushpeer_core::bidi_intent::{Isolated, isolate_line, strong_direction};
use hushpeer_core::bidi_intent::{message_intents, paragraph_intent};

/// Conversation prior in thousandths (-1000 left to right ... +1000 right to left).
static CONVERSATION_PRIOR: AtomicI32 = AtomicI32::new(0);

/// Sets the direction prior of the conversation on screen (-1 left to right ... +1 right to
/// left), from the direction of its recent messages.
pub fn set_conversation_prior(prior: f32) {
    let v = (prior.clamp(-1.0, 1.0) * 1000.0).round() as i32;
    CONVERSATION_PRIOR.store(v, Ordering::Relaxed);
}

/// The conversation prior set by [`set_conversation_prior`].
pub fn conversation_prior() -> f32 {
    CONVERSATION_PRIOR.load(Ordering::Relaxed) as f32 / 1000.0
}

/// Direction of the first strong character of `s` (UAX #9 rules P2-P3), if it has one.
pub fn first_strong_is_rtl(s: &str) -> Option<bool> {
    s.chars().find_map(strong_direction)
}

/// True when `text` (one paragraph, or a whole message read as one) is meant right to left.
pub fn is_rtl_paragraph(text: &str) -> bool {
    paragraph_intent(&text.replace('\n', " "), conversation_prior()).rtl
}

/// The intended direction of each paragraph of `text` (split at `\n`).
pub fn paragraph_directions(text: &str) -> Vec<bool> {
    message_intents(text, conversation_prior()).into_iter().map(|p| p.rtl).collect()
}

/// True when `s` contains any right-to-left letter.
pub fn contains_rtl(s: &str) -> bool {
    s.chars().any(|c| strong_direction(c) == Some(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn direction_follows_the_writer_not_the_first_letter() {
        set_conversation_prior(0.0);
        assert!(is_rtl_paragraph("שלום 2026"));
        assert!(is_rtl_paragraph("Hey حبيبي كيف حالك؟"));
        assert!(!is_rtl_paragraph("محمد said he'll be late"));
        assert!(!is_rtl_paragraph("УРА!"));
        assert!(!is_rtl_paragraph("すごい"));
        assert!(is_rtl_paragraph("ޝުކުރިއްޔާ"));
        // No letters: the conversation decides.
        set_conversation_prior(0.8);
        assert!(is_rtl_paragraph("🎉 2026"));
        set_conversation_prior(-0.8);
        assert!(!is_rtl_paragraph("🎉 2026"));
        set_conversation_prior(0.0);
        assert_eq!(paragraph_directions("Hello there\nمرحبا بكم"), vec![false, true]);
    }

    #[test]
    fn contains_rtl_finds_any_rtl_letter() {
        assert!(contains_rtl("Hi שלום"));
        assert!(contains_rtl("ok يلا"));
        assert!(!contains_rtl("Hi 123 🎉"));
        assert!(!contains_rtl("٢٠٢٦"));
    }
}
