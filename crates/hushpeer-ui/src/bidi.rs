//! Paragraph direction helpers.
//!
//! Hushpeer keeps text in logical (typing) order everywhere and lets the platform text system
//! reorder and shape it: CoreText on macOS and iOS, cosmic-text on Linux and Android, and
//! DirectWrite on Windows (through the patched `vendor/gpui-pre-windows`, whose upstream drew
//! right-to-left runs mirrored). The UI only needs to know a paragraph's direction, to align
//! bubbles, previews and inputs to the side the text starts from.
//!
//! This replaces the former `rtl_shaper`, which reversed Arabic and Hebrew into visual order and
//! substituted Arabic presentation forms. That workaround only worked on Windows (it reversed the
//! text a second time on every other platform), broke multi-line wrapping, and could not reach
//! the composer input.

/// Direction of a strong character: `Some(true)` right to left, `Some(false)` left to right,
/// `None` for weak and neutral characters (digits, punctuation, marks, spaces, emoji).
#[inline]
pub fn strong_direction(c: char) -> Option<bool> {
    let u = c as u32;
    match u {
        // Explicit marks and embeddings.
        0x200F | 0x202B | 0x202E | 0x2067 => Some(true),
        0x200E | 0x202A | 0x202D | 0x2066 => Some(false),
        // Weak or neutral characters inside the right-to-left blocks: Hebrew points, Arabic
        // marks and digits, Syriac, Thaana and N'Ko marks.
        0x0591..=0x05C7
        | 0x0600..=0x0605
        | 0x060C
        | 0x0610..=0x061A
        | 0x064B..=0x066C
        | 0x0670
        | 0x06D6..=0x06ED
        | 0x06F0..=0x06F9
        | 0x0711
        | 0x0730..=0x074A
        | 0x07A6..=0x07B0
        | 0x07EB..=0x07F3
        | 0x0816..=0x082D
        | 0x0859..=0x085B
        | 0x0898..=0x089F
        | 0x08CA..=0x08FF => None,
        0x0590..=0x08FF | 0xFB1D..=0xFDFF | 0xFE70..=0xFEFE => Some(true),
        0x10800..=0x10FFF | 0x1E800..=0x1EFFF => Some(true),
        _ if c.is_alphabetic() => Some(false),
        _ => None,
    }
}

/// Direction of the first strong character of `s` (UAX #9 rules P2-P3), if it has one.
pub fn first_strong_is_rtl(s: &str) -> Option<bool> {
    s.chars().find_map(strong_direction)
}

/// True when `s` is a right-to-left paragraph: its first strong character is right to left.
#[inline]
pub fn is_rtl_paragraph(s: &str) -> bool {
    first_strong_is_rtl(s) == Some(true)
}

/// True when `s` contains any right-to-left letter.
pub fn contains_rtl(s: &str) -> bool {
    s.chars().any(|c| strong_direction(c) == Some(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paragraph_direction_follows_the_first_strong_character() {
        assert!(is_rtl_paragraph("שלום 2026"));
        assert!(is_rtl_paragraph("  123 مرحبا Bob"));
        assert!(is_rtl_paragraph("ޝުކުރިއްޔާ"));
        assert!(is_rtl_paragraph("ߒߞߏ"));
        assert!(is_rtl_paragraph("ܫܠܡܐ"));
        assert!(!is_rtl_paragraph("Hello שלום"));
        assert!(!is_rtl_paragraph("УРА!"));
        assert!(!is_rtl_paragraph("すごい"));
        assert!(!is_rtl_paragraph("🎉 2026"));
        assert_eq!(first_strong_is_rtl("🎉 2026 !"), None);
        // Arabic-Indic digits and harakat are weak; the letter after them decides.
        assert!(is_rtl_paragraph("٢٠٢٦ يلا"));
        assert!(!is_rtl_paragraph("\u{064E}Go"));
        // Marks force a direction.
        assert!(is_rtl_paragraph("\u{200F}Hello"));
        assert!(!is_rtl_paragraph("\u{200E}שלום"));
    }

    #[test]
    fn contains_rtl_finds_any_rtl_letter() {
        assert!(contains_rtl("Hi שלום"));
        assert!(contains_rtl("ok يلا"));
        assert!(!contains_rtl("Hi 123 🎉"));
        assert!(!contains_rtl("٢٠٢٦"));
    }
}
