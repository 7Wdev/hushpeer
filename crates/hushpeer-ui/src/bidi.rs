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
//!
//! What the person types is laid out with their own adjustment of that model
//! (`hushpeer_core::bidi_learn`), learnt on this device from their direction corrections and
//! from the messages they send. Where it and the shared model disagree on a paragraph being
//! sent, the paragraph starts with a direction mark, so every receiver sees what the sender saw.

use std::path::PathBuf;
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, RwLock};

pub use hushpeer_core::bidi_intent::{Isolated, display_line, isolate_line, strong_direction};
pub use hushpeer_core::bidi_caret::Line;
pub use hushpeer_core::bidi_islands::{Island, PhraseMemory};
use hushpeer_core::bidi_intent::{
    ParagraphIntent, SentLines, direction_mark, explicit_direction, message_intents, message_prior, paragraph_intent,
    paragraph_intent_with, prior_of_messages, reads_two_ways, settled_directions,
};
pub use hushpeer_core::bidi_intent::NextLetter;
use hushpeer_core::bidi_learn::Personal;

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

/// Word pairs of the conversation on screen (`hushpeer_core::bidi_islands::PhraseMemory`), in
/// memory only, and a fingerprint of them for layout caches.
static PHRASES: RwLock<Option<PhraseMemory>> = RwLock::new(None);
static PHRASES_FINGERPRINT: AtomicU64 = AtomicU64::new(0);

/// Sets the word pairs of the conversation on screen, from its recent messages.
pub fn set_conversation_phrases(memory: PhraseMemory) {
    PHRASES_FINGERPRINT.store(memory.fingerprint(), Ordering::Relaxed);
    *PHRASES.write().unwrap_or_else(|e| e.into_inner()) = Some(memory);
}

/// The lines the person sent in the conversation on screen, in memory only.
static SENT_LINES: RwLock<Option<Arc<SentLines>>> = RwLock::new(None);

/// Sets the lines the person sent in the conversation on screen.
pub fn set_conversation_lines(lines: SentLines) {
    *SENT_LINES.write().unwrap_or_else(|e| e.into_inner()) = Some(Arc::new(lines));
}

fn conversation_lines() -> Arc<SentLines> {
    SENT_LINES.read().unwrap_or_else(|e| e.into_inner()).clone().unwrap_or_default()
}

/// Runs `f` with the conversation's word pairs.
pub fn with_phrase_memory<R>(f: impl FnOnce(Option<&PhraseMemory>) -> R) -> R {
    let guard = PHRASES.read().unwrap_or_else(|e| e.into_inner());
    f(guard.as_ref())
}

/// Changes whenever the conversation context that shapes the layout of `text` does: the prior,
/// and for text with letters of both directions the word pairs. Part of the text layout cache
/// keys, so a new message re-lays out only the mixed-direction lines it can affect.
pub fn context_fingerprint(text: &str) -> u64 {
    let prior = (CONVERSATION_PRIOR.load(Ordering::Relaxed) as u64).rotate_left(17);
    let mut directions = text.chars().filter_map(strong_direction);
    let mixed = directions.next().is_some_and(|first| directions.any(|d| d != first));
    if mixed { prior ^ PHRASES_FINGERPRINT.load(Ordering::Relaxed) } else { prior }
}

/// A message as one line of a list, a quote or a pin (`hushpeer_core::bidi_labels::preview`), for
/// `crate::render_preview`: laid out as its bubble in the conversation on screen.
pub fn preview(kind: hushpeer_core::MsgKind, raw: &str) -> String {
    preview_in(kind, raw, None, None)
}

/// [`preview`], with who sent it in front, of a message in another conversation when `prior` (that
/// conversation's, [`prior_of`]) is given.
pub fn preview_in(kind: hushpeer_core::MsgKind, raw: &str, sender: Option<&str>, prior: Option<f32>) -> String {
    use std::hash::{Hash, Hasher};
    thread_local! {
        // The chat list asks for the same lines on every frame.
        static PREVIEWS: std::cell::RefCell<crate::layout_cache::LayoutCache<String>> =
            std::cell::RefCell::new(crate::layout_cache::LayoutCache::new(512));
    }
    let mut h = crate::layout_cache::hasher();
    (kind as u8).hash(&mut h);
    raw.hash(&mut h);
    sender.hash(&mut h);
    let here = prior.is_none();
    let prior = prior.unwrap_or_else(conversation_prior);
    crate::layout_cache::hash_f32(&mut h, prior);
    if here {
        PHRASES_FINGERPRINT.load(Ordering::Relaxed).hash(&mut h);
    }
    let key = h.finish();
    if let Some(line) = PREVIEWS.with(|c| c.borrow_mut().get(key)) {
        return line;
    }
    let make = |memory: Option<&PhraseMemory>| hushpeer_core::bidi_labels::preview(kind, raw, sender, prior, memory);
    let line = if here { with_phrase_memory(make) } else { make(None) };
    PREVIEWS.with(|c| c.borrow_mut().insert(key, line.clone()));
    line
}

/// The direction prior of a conversation, from its last messages with words
/// ([`prior_of_messages`]): what the person wrote here lately counts most, then what the others
/// did. It only breaks ties in messages whose own evidence is balanced, and decides messages
/// without letters (emoji, numbers).
pub fn prior_of(store: &hushpeer_core::ChatStore, conv: &hushpeer_core::Conversation) -> f32 {
    use hushpeer_core::bidi_intent::DirectionSource;
    // Older messages than the last twelve of a side have faded; they are not even read.
    let mut left = [12usize; 2];
    prior_of_messages(conv.messages.iter().rev().take(60).filter_map(|m| {
        let mine = m.sender_id() == store.me;
        let left = &mut left[usize::from(mine)];
        let text = message_text(store, m).filter(|_| *left > 0)?;
        let intent = paragraph_intent(&text.replace('\n', " "), 0.0);
        let says = intent.source != DirectionSource::Prior;
        *left -= usize::from(says);
        says.then_some((mine, intent.rtl))
    }))
}

/// What the person wrote in a text message; `None` for any other message.
pub fn message_text<'a>(store: &'a hushpeer_core::ChatStore, m: &hushpeer_core::CompactMessage) -> Option<&'a str> {
    let raw = store.arena.get(m.text_span());
    match hushpeer_core::FunkyStyle::decode(m.kind(), raw) {
        Some((_, body)) => Some(body),
        None => (m.kind() == hushpeer_core::MsgKind::Regular).then_some(raw),
    }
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

// ---------------------------------------------------------------------------------------------
// The person's own direction model.
// ---------------------------------------------------------------------------------------------

/// The person's adjustment of the direction model, and where it is kept (none in tests).
static PERSONAL: Mutex<Option<Personal>> = Mutex::new(None);
static PERSONAL_PATH: Mutex<Option<PathBuf>> = Mutex::new(None);

fn with_personal<R>(f: impl FnOnce(&mut Personal) -> R) -> R {
    let mut guard = PERSONAL.lock().unwrap_or_else(|e| e.into_inner());
    f(guard.get_or_insert_with(Personal::new))
}

/// Where the person's direction learning is kept: next to the app's state.
pub fn default_learning_path() -> PathBuf {
    hushpeer_core::storage::default_state_path().with_file_name("direction.hpdir")
}

/// Loads the direction learning kept at `path` (a missing or unreadable record starts afresh)
/// and keeps later lessons there. Call once at startup.
pub fn init_learning(path: PathBuf) {
    let personal = std::fs::read(&path).ok().and_then(|b| Personal::decode(&b).ok()).unwrap_or_default();
    *PERSONAL.lock().unwrap_or_else(|e| e.into_inner()) = Some(personal);
    *PERSONAL_PATH.lock().unwrap_or_else(|e| e.into_inner()) = Some(path);
}

/// Later lessons are used in this run but no longer kept.
pub(crate) fn stop_saving_learning() {
    *PERSONAL_PATH.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

fn save_learning(personal: &Personal) {
    let path = PERSONAL_PATH.lock().unwrap_or_else(|e| e.into_inner()).clone();
    if let Some(path) = path {
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        // Written aside and renamed, so a crash never leaves half a record.
        let tmp = path.with_extension("tmp");
        if std::fs::write(&tmp, personal.encode()).is_ok() {
            let _ = std::fs::rename(&tmp, &path);
        }
    }
}

/// The direction to show each paragraph of `text` in while the person writes it: `forced` when
/// they set one by hand, else that of the same line sent in this conversation before
/// ([`SentLines`]), else their own model's, held steady against the one each paragraph was shown in
/// before (`shown`; `hushpeer_core::bidi_intent::settled_direction`).
pub fn composer_directions(
    text: &str,
    forced: Option<bool>,
    shown: &[Option<bool>],
    next: Option<NextLetter>,
) -> Vec<bool> {
    // The composer asks several times in every frame, for the same text until the next key.
    struct Read {
        text: String,
        forced: Option<bool>,
        shown: Vec<Option<bool>>,
        next: Option<NextLetter>,
        prior: f32,
        personal: Personal,
        lines: Arc<SentLines>,
        directions: Vec<bool>,
    }
    thread_local! {
        static LAST: std::cell::RefCell<Option<Read>> = const { std::cell::RefCell::new(None) };
    }
    let personal = with_personal(|p| p.clone());
    let (prior, lines) = (conversation_prior(), conversation_lines());
    LAST.with_borrow_mut(|last| {
        if let Some(l) = last
            && l.text == text
            && l.forced == forced
            && l.shown == shown
            && l.next == next
            && l.prior == prior
            && l.personal == personal
            && l.lines == lines
        {
            return l.directions.clone();
        }
        let directions = directions_with(&personal, text, forced, prior, &lines, shown, next);
        *last = Some(Read {
            text: text.to_string(),
            forced,
            shown: shown.to_vec(),
            next,
            prior,
            personal,
            lines,
            directions: directions.clone(),
        });
        directions
    })
}

/// True when a paragraph of `text` has letters of both directions, so that the direction it is
/// written in changes the order of its words.
pub fn has_two_directions(text: &str) -> bool {
    !text.is_ascii()
        && text.split('\n').any(|p| {
            let has = |rtl: bool| p.chars().any(|c| c.is_alphanumeric() && strong_direction(c) == Some(rtl));
            has(true) && has(false)
        })
}

/// The direction of each paragraph of a box of its own (a search, a name) while it is written:
/// `forced` when the person set one by hand, else the one it began in (`shown`) for as long as a
/// letter of that direction is left, else that of its first letter, else that of the language
/// being typed (`next`). A few words are not a
/// sentence: the message model, and the conversation on screen, would turn the box over after
/// its second word.
pub fn field_directions(
    text: &str,
    forced: Option<bool>,
    shown: &[Option<bool>],
    next: Option<NextLetter>,
) -> Vec<bool> {
    text.split('\n')
        .enumerate()
        .map(|(i, p)| {
            let kept = shown.get(i).copied().flatten();
            explicit_direction(p)
                .or(forced)
                .or_else(|| kept.filter(|rtl| p.chars().any(|c| strong_direction(c) == Some(*rtl))))
                .or_else(|| p.chars().find_map(strong_direction))
                .or(next.map(|n| n.rtl))
                .unwrap_or(false)
        })
        .collect()
}

fn directions_with(
    personal: &Personal,
    text: &str,
    forced: Option<bool>,
    prior: f32,
    lines: &SentLines,
    shown: &[Option<bool>],
    next: Option<NextLetter>,
) -> Vec<bool> {
    if let Some(rtl) = forced {
        return text.split('\n').map(|p| explicit_direction(p).unwrap_or(rtl)).collect();
    }
    let mut directions = settled_directions(&personal.model(), text, prior, shown, next);
    // A line the person sent here before, or its beginning, is shown as it was sent.
    for (rtl, paragraph) in directions.iter_mut().zip(text.split('\n')) {
        if let Some(sent) = lines.direction(paragraph).filter(|_| explicit_direction(paragraph).is_none()) {
            *rtl = sent;
        }
    }
    directions
}

/// `text` with its `islands` as Unicode isolates, and with those the composer showed only because
/// of the conversation's word pairs: a receiver whose copy of the conversation differs would not
/// find them. (Islands that grammar gives are found by every receiver.)
pub fn with_shown_islands(text: &str, islands: &[Island], directions: &[bool]) -> String {
    use hushpeer_core::bidi_islands::{line_islands, serialize};
    let mut all = islands.to_vec();
    with_phrase_memory(|memory| {
        if memory.is_none() {
            return;
        }
        let mut start = 0;
        for (i, paragraph) in text.split('\n').enumerate() {
            let rtl = directions.get(i).copied().unwrap_or(false);
            let end = start + paragraph.len();
            let own: Vec<Island> = islands
                .iter()
                .filter(|i| start <= i.range.start && i.range.end <= end)
                .map(|i| Island { range: i.range.start - start..i.range.end - start, rtl: i.rtl })
                .collect();
            let anywhere = line_islands(paragraph, rtl, &own, None);
            for island in line_islands(paragraph, rtl, &own, memory) {
                if !anywhere.contains(&island) {
                    all.push(Island { range: island.range.start + start..island.range.end + start, rtl: island.rtl });
                }
            }
            start = end + 1;
        }
    });
    serialize(text, &all)
}

/// The text to send for what the composer shows, its paragraphs in the directions `shown`: each
/// whose direction the shared model would not give starts with a direction mark. Learns from it:
/// a correction when the person set the direction by hand (`forced`), else the sent paragraphs'
/// typing states.
pub fn prepare_for_send(text: &str, forced: Option<bool>, shown: &[bool]) -> String {
    let prior = conversation_prior();
    with_personal(|personal| {
        let out = prepare_with(personal, text, forced, prior, shown);
        save_learning(personal);
        out
    })
}

fn prepare_with(personal: &mut Personal, text: &str, forced: Option<bool>, prior: f32, shown: &[bool]) -> String {
    // A receiver reads the message in another conversation than the sender: what they wrote there
    // themselves counts most, and it changes with every message. So a direction that any
    // conversation could turn is marked.
    let in_any_chat = [-1.0, 1.0].map(|prior| message_intents(text, prior));
    let model = personal.model();
    let paragraph_prior = if text.contains('\n') {
        let whole = || paragraph_intent_with(&model, &text.replace('\n', " "), prior).rtl;
        message_prior(prior, forced.unwrap_or_else(whole))
    } else {
        prior
    };
    let mut out = String::with_capacity(text.len() + 8);
    for (i, paragraph) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let rtl = shown.get(i).copied().unwrap_or(false);
        let has_letters = paragraph.chars().any(|c| strong_direction(c).is_some());
        let differs = |v: &[ParagraphIntent]| v.get(i).is_some_and(|s| s.rtl != rtl);
        if (has_letters || reads_two_ways(paragraph)) && in_any_chat.iter().any(|read| differs(read)) {
            out.push(direction_mark(rtl));
        }
        out.push_str(paragraph);
        if has_letters && explicit_direction(paragraph).is_none() {
            if forced.is_some() {
                personal.learn_correction(paragraph, paragraph_prior, rtl);
            } else {
                personal.learn_sent(paragraph, paragraph_prior, rtl);
            }
        }
    }
    out
}

/// `text` without the direction marks [`prepare_for_send`] put at its paragraphs' starts, and
/// the direction the first one forced, when the person's own model would not give it (for
/// editing a sent message in the composer).
pub fn strip_direction_marks(text: &str) -> (String, Option<bool>) {
    let personal = with_personal(|p| p.clone());
    strip_with(&personal, text, conversation_prior())
}

fn strip_with(personal: &Personal, text: &str, prior: f32) -> (String, Option<bool>) {
    let mut forced = None;
    let mut out = String::with_capacity(text.len());
    for (i, paragraph) in text.split('\n').enumerate() {
        if i > 0 {
            out.push('\n');
        }
        let bare = paragraph.trim_start_matches(['\u{200E}', '\u{200F}', '\u{061C}']);
        if i == 0
            && let Some(rtl) = explicit_direction(paragraph)
            && paragraph_intent_with(&personal.model(), bare, prior).rtl != rtl
        {
            forced = Some(rtl);
        }
        out.push_str(bare);
    }
    (out, forced)
}

/// The direction of a keyboard layout, from the id and name the platform gives it (`None` when
/// unknown): a Windows layout id ("00000401") by its language, a macOS input source
/// ("com.apple.keylayout.Arabic") or a Linux layout ("ara", "Hebrew") by name.
pub fn keyboard_rtl(id: &str, name: &str) -> Option<bool> {
    let both = format!("{id} {name}").to_lowercase();
    if [id, name].iter().all(|s| s.trim().is_empty() || s.eq_ignore_ascii_case("unknown")) {
        return None;
    }
    // Windows: the language is the low 10 bits of the layout id's low word.
    if id.len() == 8
        && let Ok(klid) = u32::from_str_radix(id, 16)
    {
        // Arabic, Hebrew, Urdu, Persian, Yiddish, Sindhi, Syriac, Pashto, Dhivehi, Uyghur, Dari,
        // Central Kurdish.
        return Some(matches!(klid & 0x3FF, 0x01 | 0x0D | 0x20 | 0x29 | 0x3D | 0x59 | 0x5A | 0x63 | 0x65 | 0x80 | 0x8C | 0x92));
    }
    let layout = id.trim().to_ascii_lowercase();
    let mut subtags = layout.split(['-', '_']);
    let language = subtags.next().unwrap_or("");
    if let Some(script) = subtags.next().filter(|s| s.len() == 4 && s.bytes().all(|c| c.is_ascii_alphabetic())) {
        match script {
            "arab" | "hebr" | "syrc" | "thaa" | "nkoo" | "adlm" | "rohg" | "mand" | "samr" => return Some(true),
            "latn" | "cyrl" | "deva" | "guru" | "beng" | "grek" | "thai" | "hans" | "hant" => return Some(false),
            _ => {}
        }
    }
    if matches!(language, "ar" | "fa" | "he" | "iw" | "ur" | "ps" | "yi" | "dv" | "ug" | "ckb" | "nqo") {
        return Some(true);
    }
    const NAMES: &[&str] = &[
        "arab", "hebrew", "persian", "farsi", "urdu", "pashto", "sorani", "uyghur", "sindhi", "dhivehi", "thaana",
        "syriac", "yiddish", "dari", "adlam", "n'ko", "n’ko", "rohingya",
    ];
    const CODES: &[&str] = &["ara", "il", "ir", "pk", "af", "syc", "mv", "iq"];
    // An XKB layout can be named for a country. The region in a language tag
    // describes where the language is used and cannot determine direction.
    Some(NAMES.iter().any(|n| both.contains(n)) || CODES.contains(&layout.as_str()) || CODES.contains(&name.trim()))
}

/// True when `s` contains any right-to-left letter.
pub fn contains_rtl(s: &str) -> bool {
    s.chars().any(|c| strong_direction(c) == Some(true))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_box_keeps_the_direction_it_began_in() {
        // As the box is typed in, each direction held against the one before it.
        let typed = |text: &str| {
            let mut shown = Vec::new();
            for end in text.char_indices().map(|(i, c)| i + c.len_utf8()) {
                shown = field_directions(&text[..end], None, &shown, None).into_iter().map(Some).collect();
            }
            shown
        };
        assert_eq!(typed("مرحبا hello how are you"), [Some(true)]);
        assert_eq!(typed("music ليلة موسيقى طويلة"), [Some(false)]);
        assert_eq!(typed("2026 سهرة"), [Some(true)]);
        // Something put in front of it does not turn it over; nothing left of it does.
        assert_eq!(field_directions("سهرة music", None, &[Some(false)], None), [false]);
        assert_eq!(field_directions("سهرة ", None, &[Some(false)], None), [true]);
        assert_eq!(field_directions("music", Some(true), &[Some(false)], None), [true]);
        // Nothing written yet: the side the first letter will begin on.
        for rtl in [true, false] {
            let next = Some(NextLetter { paragraph: 0, rtl, sure: true });
            assert_eq!(field_directions("", None, &[], next), [rtl]);
            assert_eq!(field_directions("7", None, &[Some(!rtl)], next), [rtl]);
        }
    }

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
    fn a_forced_direction_is_sent_with_a_mark_and_comes_back_for_editing() {
        let mut personal = Personal::new();
        // Agreeing with the shared model: nothing added.
        assert_eq!(prepare_with(&mut personal, "Hey حبيبي كيف حالك", None, 0.0, &[true]), "Hey حبيبي كيف حالك");
        // Forced against it: the paragraph carries the direction to every receiver ...
        let sent = prepare_with(&mut personal, "محمد said he'll be late", Some(true), 0.0, &[true]);
        assert_eq!(sent, "\u{200F}محمد said he'll be late");
        assert!(paragraph_intent(&sent, 0.0).rtl);
        // ... the correction was learnt ...
        assert!(personal.lessons() == 2 && personal.model() != Personal::new().model());
        // ... and an edit opens with the text alone, the direction forced only if the person's
        // model would not give it by now.
        let fresh = Personal::new();
        assert_eq!(strip_with(&fresh, &sent, 0.0), ("محمد said he'll be late".to_string(), Some(true)));
        assert_eq!(strip_with(&fresh, "plain\ntext", 0.0), ("plain\ntext".to_string(), None));
        // A paragraph with no letters carries no mark.
        assert_eq!(prepare_with(&mut personal, "🎉🎉", Some(true), 0.0, &[true]), "🎉🎉");
        // Numbers written with the Arabic keyboard keep the order the composer showed.
        assert_eq!(prepare_with(&mut personal, "12:30 - 14:00", None, 0.0, &[true]), "\u{200F}12:30 - 14:00");
        // (both ways: a receiver who writes Arabic would see the times change places)
        assert_eq!(prepare_with(&mut personal, "12:30 - 14:00", None, 0.0, &[false]), "\u{200E}12:30 - 14:00");
        assert_eq!(prepare_with(&mut personal, "+962 79 555 1234", None, 0.0, &[true]), "+962 79 555 1234");
        assert_eq!(directions_with(&fresh, "a\nب", Some(false), 0.0, &SentLines::default(), &[], None), vec![false, false]);
    }

    #[test]
    fn a_line_turned_by_hand_stands_so_when_it_is_written_again() {
        // Typed letter by letter, as the composer shows it.
        let typed = |personal: &Personal, lines: &SentLines, text: &str| {
            let mut shown = None;
            for (i, c) in text.char_indices() {
                shown = directions_with(personal, &text[..i + c.len_utf8()], None, 0.0, lines, &[shown], None).first().copied();
            }
            shown
        };
        let mut personal = Personal::new();
        let (text, other) = ("I will send you the ملف tomorrow", "I will bring you the كتاب tomorrow");
        assert_eq!(typed(&personal, &SentLines::default(), text), Some(false));
        // Turned over with the button and sent: one lesson is not enough to read an English sentence
        // from right to left, and must not be ...
        let sent = prepare_with(&mut personal, text, Some(true), 0.0, &[true]);
        assert_eq!(typed(&personal, &SentLines::default(), text), Some(false));
        // ... but this line is known now, and only this one.
        let mut lines = SentLines::default();
        lines.remember(&sent);
        assert_eq!(typed(&personal, &lines, text), Some(true));
        assert_eq!(typed(&personal, &lines, other), Some(false));
        // Turned back with the button, it is sent without a mark, for nothing could turn it; it is
        // the newest and counts.
        assert_eq!(directions_with(&personal, text, Some(false), 0.0, &lines, &[Some(true)], None), vec![false]);
        let back = prepare_with(&mut personal, text, Some(false), 0.0, &[false]);
        assert_eq!(back, text);
        let mut lines = SentLines::default();
        [&back, &sent].map(|line| lines.remember(line));
        assert_eq!(typed(&personal, &lines, text), Some(false));
    }

    /// A message that can be read either way: left to right by itself, right to left in a chat that
    /// is. Which one that is changes with every training, so it is looked for.
    fn undecided() -> &'static str {
        ["صور old pictures", "old photos الجامعة", "ملف new project", "new project ملف", "اليوم local events", "عربي English", "Yasmin خليل", "movie night فيلم"]
            .into_iter()
            .find(|text| !paragraph_intent(text, 0.0).rtl && paragraph_intent(text, 0.9).rtl)
            .expect("one of these leaves the choice to the chat")
    }

    #[test]
    fn a_message_is_sent_as_it_was_shown() {
        // A line held in the direction it was written in goes out with a mark when the finished
        // text alone would be read the other way, or when only the conversation says so.
        let mut personal = Personal::new();
        let text = "we are done خلصنا الحمد لله";
        assert!(!paragraph_intent(text, 0.0).rtl);
        // (A foreign opening of a Hebrew sentence is not such a case: it reads right by itself.)
        assert!(paragraph_intent("the best המבורגר בעיר", 0.0).rtl);
        assert_eq!(prepare_with(&mut personal, text, None, 0.0, &[true]), format!("\u{200F}{text}"));
        assert_eq!(prepare_with(&mut personal, text, None, 0.0, &[false]), text);
        let text = undecided();
        assert_eq!(prepare_with(&mut personal, text, None, 0.9, &[true]), format!("\u{200F}{text}"));
        // So it does when it reads so by itself: the receiver's chat, or this one next week, could
        // turn it. A sentence no chat can turn goes as it is.
        assert_eq!(prepare_with(&mut personal, text, None, 0.0, &[false]), format!("\u{200E}{text}"));
        let plain = "I will send you the ملف tomorrow morning";
        assert_eq!(prepare_with(&mut personal, plain, None, 0.9, &[false]), plain);
        // An island that only this conversation's words give is written into the message.
        let mut memory = PhraseMemory::new();
        memory.remember("hello world");
        set_conversation_phrases(memory);
        let sent = with_shown_islands("first\nكتبت hello عربي world هنا", &[], &[false, true]);
        set_conversation_phrases(PhraseMemory::new());
        assert_eq!(sent, "first\nكتبت \u{2066}hello عربي world\u{2069} هنا");
    }

    #[test]
    fn keyboard_layouts_say_their_direction() {
        // Windows layout ids.
        assert_eq!(keyboard_rtl("00000401", "Arabic (101)"), Some(true));
        assert_eq!(keyboard_rtl("00010401", "Arabic (102)"), Some(true));
        assert_eq!(keyboard_rtl("0000040D", "Hebrew"), Some(true));
        assert_eq!(keyboard_rtl("00000429", "Persian"), Some(true));
        assert_eq!(keyboard_rtl("00000420", "Urdu"), Some(true));
        assert_eq!(keyboard_rtl("00000409", "US"), Some(false));
        assert_eq!(keyboard_rtl("0000040C", "French"), Some(false));
        // macOS input sources and Linux layouts.
        assert_eq!(keyboard_rtl("com.apple.keylayout.Arabic-QWERTY", "Arabic - QWERTY"), Some(true));
        assert_eq!(keyboard_rtl("com.apple.keylayout.Hebrew", "Hebrew"), Some(true));
        assert_eq!(keyboard_rtl("com.apple.keylayout.ABC", "ABC"), Some(false));
        assert_eq!(keyboard_rtl("ara", "ara"), Some(true));
        assert_eq!(keyboard_rtl("us", "English (US)"), Some(false));
        assert_eq!(keyboard_rtl("unknown", "unknown"), None);
        assert_eq!(keyboard_rtl("", ""), None);
        for id in ["pa-Arab", "ff-Adlm", "nqo", "fa-IR", "he-IL", "az_Arab_IR"] {
            assert_eq!(keyboard_rtl(id, "unknown"), Some(true), "{id}");
        }
        for id in ["en-IL", "en-PK", "az-Latn", "pa-Guru", "sd-Deva"] {
            assert_eq!(keyboard_rtl(id, ""), Some(false), "{id}");
        }
    }

    #[test]
    fn a_direction_is_offered_only_where_there_is_one_to_choose() {
        for text in ["hello مرحبا", "one\nmeeting بكرة", "Yasmin خليل"] {
            assert!(has_two_directions(text), "{text}");
        }
        // One language, or a paragraph of each: turning them would change nothing.
        for text in ["", "hello", "café 7", "مرحبا 7!", "hello\nمرحبا", "🎉 ok"] {
            assert!(!has_two_directions(text), "{text}");
        }
    }

    #[test]
    fn the_composer_reads_again_when_anything_it_hangs_on_changes() {
        let text = "hello there مرحبا";
        for _ in 0..2 {
            assert_eq!(composer_directions(text, None, &[], None), vec![false]);
            assert_eq!(composer_directions(text, Some(true), &[], None), vec![true]);
            assert_eq!(composer_directions("مرحبا يا صديقي there", None, &[], None), vec![true]);
        }
    }

    #[test]
    fn a_preview_follows_its_own_chat() {
        // Can be read either way: the chat it is in decides, not the one on screen.
        let text = undecided();
        let first = |prior: Option<f32>| preview_in(hushpeer_core::MsgKind::Regular, text, Some("You"), prior).chars().next();
        assert_eq!(first(Some(0.9)), Some('\u{200F}'));
        assert_eq!(first(Some(-0.9)), Some('\u{200E}'));
        assert_eq!(first(Some(0.9)), Some('\u{200F}'));
        // The prior of a chat, from its messages.
        let mut store = hushpeer_core::create_seeded_store(520.0);
        let chat = store.create_group_chat("x", "", Vec::new());
        for text in ["كيف حالك", "وين رايحين اليوم", "👍", "on my way"] {
            store.append_message(chat, store.me, text, hushpeer_core::MsgKind::Regular, None, hushpeer_core::DeliveryState::Sent, true, 520.0);
        }
        let prior = prior_of(&store, store.conv(chat).unwrap());
        assert!(prior > 0.0 && prior < 1.0, "{prior}");
        // What the others write counts less than what the person writes.
        let other = store.users.iter().map(|c| c.id).find(|id| *id != store.me).expect("somebody else");
        for text in ["see you there", "sounds good to me", "what time", "I will bring the food"] {
            store.append_message(chat, other, text, hushpeer_core::MsgKind::Regular, None, hushpeer_core::DeliveryState::Sent, true, 520.0);
        }
        let with_others = prior_of(&store, store.conv(chat).unwrap());
        // (All seven alike would make it -0.43.)
        assert!(with_others > -0.1 && with_others < prior, "{with_others}");
    }

    #[test]
    fn contains_rtl_finds_any_rtl_letter() {
        assert!(contains_rtl("Hi שלום"));
        assert!(contains_rtl("ok يلا"));
        assert!(!contains_rtl("Hi 123 🎉"));
        assert!(!contains_rtl("٢٠٢٦"));
    }
}
