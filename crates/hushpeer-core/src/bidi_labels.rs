//! People's text inside the interface's own lines: names, one-line previews of messages, and
//! labels made around a name ("ياسمين Khalil is typing...").
//!
//! A bubble holds one text by one writer. A line of the chat list holds several: who wrote it, a
//! file's name, the message. Put together as plain text they read as one text: in
//! "إيلينا: محمد said he'll be late" the two names become one Arabic phrase and trade places, and
//! "You: " in front of an Arabic message makes the line an English one. So every part is laid
//! out on its own (an isolate in its own direction), and the line takes its direction from the
//! part that decides it: a preview from its message, as its bubble has it; a label from the
//! interface's language.
//!
//! The results are texts for display, not for copying, editing or sending. They say all there is
//! to say about their layout, with isolates and a leading direction mark: [`laid_out`] follows
//! them to the letter, without looking for phrases again. (A message's rules keep a full stop or
//! a colon with the foreign phrase before it, which is wrong for a name in a label.)

use crate::bidi_intent::{Isolated, direction_mark, explicit_direction, message_intents, pin_levels, strong_direction};
use crate::bidi_islands::{PhraseMemory, extract, isolate_with_islands, line_islands, without_overrides};
use crate::model::{AttachmentData, FunkyStyle, MsgKind};
use std::ops::Range;

fn has_rtl_letters(text: &str) -> bool {
    text.chars().any(|c| c.is_alphabetic() && strong_direction(c) == Some(true))
}

fn is_mark(c: char) -> bool {
    matches!(c, '\u{200E}' | '\u{200F}' | '\u{061C}')
}

/// `text` with every phrase of its layout in a paragraph of direction `rtl` as an isolate. All of
/// them are closed, and its own marks and overrides are gone: nothing in it reaches the text
/// around it.
fn contained(text: &str, rtl: bool, memory: Option<&PhraseMemory>) -> String {
    let (bare, carried) = extract(&without_overrides(text.trim().trim_matches(is_mark)));
    let islands = line_islands(&bare, rtl, &carried, memory);
    isolate_with_islands(&bare, rtl, &islands).text
}

/// `inside` (from [`contained`]) as one unit of the direction `rtl` in a longer line.
fn unit(inside: &str, rtl: bool) -> String {
    format!("{}{inside}\u{2069}", if rtl { '\u{2067}' } else { '\u{2066}' })
}

/// `line`, one line made by this module (or a part of one, [`part_of_line`]), for drawing in a
/// paragraph of direction `rtl`: in the order its isolates and marks give, on every text engine.
pub fn laid_out(line: &str, rtl: bool) -> Isolated {
    pin_levels(line, rtl, Isolated { text: line.to_string(), ..Isolated::default() })
}

/// The direction of a line made by this module.
pub fn line_direction(line: &str) -> bool {
    explicit_direction(line).unwrap_or(false)
}

/// The part `range` of `line` as a line of its own, where the whole one is wrapped or cut short:
/// what is open where it begins is opened again, and what is open where it ends is closed.
pub fn part_of_line(line: &str, range: Range<usize>) -> String {
    let mut open: Vec<char> = Vec::new();
    follow_controls(&line[..range.start], &mut open);
    let part = &line[range];
    let mut out: String = open.iter().collect();
    follow_controls(part, &mut open);
    out.push_str(part);
    out.extend(open.iter().rev().map(|&c| if is_isolate(c) { '\u{2069}' } else { '\u{202C}' }));
    out
}

fn is_isolate(c: char) -> bool {
    matches!(c, '\u{2066}'..='\u{2068}')
}

/// Brings `open`, the isolates and overrides open before `text`, to its end.
fn follow_controls(text: &str, open: &mut Vec<char>) {
    for c in text.chars() {
        match c {
            '\u{2066}'..='\u{2068}' | '\u{202A}' | '\u{202B}' | '\u{202D}' | '\u{202E}' => open.push(c),
            '\u{2069}' => {
                if let Some(k) = open.iter().rposition(|&c| is_isolate(c)) {
                    open.truncate(k);
                }
            }
            '\u{202C}' if open.last().is_some_and(|&c| !is_isolate(c)) => {
                open.pop();
            }
            _ => {}
        }
    }
}

/// The direction of a name (a person's, a chat's, a file's): that of its first letter, as in the
/// box it was written in. A name is not a sentence: the message model has nothing to go by, and
/// a name must not turn around with the conversation on screen.
pub fn name_direction(name: &str) -> bool {
    explicit_direction(name)
        .or_else(|| name.chars().find_map(|c| strong_direction(c).filter(|_| c.is_alphabetic())))
        .unwrap_or(false)
}

/// `name` as it is kept: with a direction mark in front when the box it was written in showed it
/// in another direction (`rtl`) than its first letter gives, because the person set that one by
/// hand or because they put a word in front of it later. [`name_direction`] reads the mark.
pub fn name_as_written(name: &str, rtl: bool) -> String {
    as_written(name, rtl, name_direction)
}

/// The same for a few words ([`embed_words`]).
pub fn words_as_written(words: &str, rtl: bool) -> String {
    as_written(words, rtl, |w| crate::bidi_intent::paragraph_intent(w, 0.0).rtl)
}

fn as_written(text: &str, rtl: bool, read: impl Fn(&str) -> bool) -> String {
    let bare = text.trim().trim_start_matches(is_mark);
    // Without a letter of a right-to-left script there is one order only ([`name_line`]).
    if !has_rtl_letters(bare) || read(bare) == rtl {
        return bare.to_string();
    }
    format!("{}{bare}", direction_mark(rtl))
}

/// A name on a line of its own.
pub fn name_line(name: &str) -> String {
    if !has_rtl_letters(name) {
        return name.to_string();
    }
    let rtl = name_direction(name);
    format!("{}{}", direction_mark(rtl), contained(name, rtl, None))
}

/// A name inside a label or a preview.
pub fn embed_name(name: &str) -> String {
    embed(name, name_direction(name))
}

/// A few words by a person (a status, a group's description) inside a label.
pub fn embed_words(words: &str) -> String {
    embed(words, crate::bidi_intent::paragraph_intent(words, 0.0).rtl)
}

fn embed(text: &str, rtl: bool) -> String {
    unit(&contained(text, rtl, None), rtl)
}

/// A line of the interface, which is in English, with names put in by [`embed_name`].
pub fn label(text: &str) -> String {
    if has_rtl_letters(text) {
        format!("{}{text}", direction_mark(false))
    } else {
        // Nothing to keep apart: plain text, for the text path without bidi layout.
        extract(text).0
    }
}

/// A message as one line of the chat list, a quote or a pin, with who sent it in front when
/// `sender` is given: [`crate::summarize_message_preview`] with every part laid out on its own.
///
/// Its direction is the message's, with its conversation's `prior`, as in its bubble; that of a
/// file without a caption is its name's. `memory` holds that conversation's word pairs.
pub fn preview(kind: MsgKind, raw: &str, sender: Option<&str>, prior: f32, memory: Option<&PhraseMemory>) -> String {
    if kind == MsgKind::SystemEvent && explicit_direction(raw).is_some() {
        // A notice with a name in it, made by [`label`].
        return raw.to_string();
    }
    let attachment = AttachmentData::decode(kind, raw);
    let styled = FunkyStyle::decode(kind, raw);
    let (head, body) = match (&attachment, &styled) {
        (Some((attachment, caption)), _) => (Some(attachment.short_label_with(embed_name)), *caption),
        (None, Some((_, body))) => (Some("✦".to_string()), *body),
        (None, None) => (None, raw),
    };
    // Each paragraph in its own direction, one after another.
    let intents = message_intents(body, prior);
    let paragraphs: Vec<(String, bool)> = body
        .split('\n')
        .zip(intents)
        .filter(|(p, _)| !p.trim_matches(|c: char| c.is_whitespace() || is_mark(c)).is_empty())
        .map(|(p, intent)| (contained(p, intent.rtl, memory), intent.rtl))
        .collect();
    let named = match &attachment {
        Some((AttachmentData::Photo { name, .. } | AttachmentData::Video { name, .. }, _)) => name_direction(name),
        _ => prior > 0.0,
    };
    let rtl = paragraphs.first().map_or(named, |p| p.1);

    let mut line = String::with_capacity(raw.len() + 48);
    if let Some(sender) = sender {
        line.push_str(&embed_name(sender));
        line.push_str(": ");
    }
    if let Some(head) = &head {
        line.push_str(head);
    }
    if head.is_some() && !paragraphs.is_empty() {
        line.push_str(if attachment.is_some() { " — " } else { " " });
    }
    // Alone on the line it is laid out as the line is; beside anything else it is a unit.
    let alone = sender.is_none() && head.is_none() && paragraphs.len() == 1;
    for (i, (paragraph, direction)) in paragraphs.iter().enumerate() {
        if i > 0 {
            line.push(' ');
        }
        if alone {
            line.push_str(paragraph);
        } else {
            line.push_str(&unit(paragraph, *direction));
        }
    }
    if has_rtl_letters(&line) {
        format!("{}{line}", direction_mark(rtl))
    } else {
        extract(&line).0
    }
}

// ---------------------------------------------------------------------------------------------
// Short forms of names.
// ---------------------------------------------------------------------------------------------

/// Words that are no name without the next one: "عبد الرحمن" is not "عبد", nor "أم كلثوم" "أم".
/// Titles too. Right-to-left ones as [`crate::bidi_intent::normalize_rtl`] writes them.
const LEADING_PARTS: &[&str] = &[
    // Arabic
    "عبد", "ابو", "ابا", "ابي", "ام", "ابن", "بنت", "ال", "بن", "ولد", "ست", "شيخ", "الشيخ", "شيخه", "الشيخه", "حاج", "الحاج", "حاجه", "الحاجه",
    "حجه", "الحجه", "دكتور", "الدكتور", "دكتوره", "الدكتوره", "د", "د.", "م.", "ا.", "استاذ", "الاستاذ", "استاذه", "الاستاذه", "مهندس", "المهندس",
    "السيد", "السيده", "سيد", "عمو", "عمي", "عمه", "عمتي", "عمتو", "خالو", "خالي", "خاله", "خالتي", "خالتو", "تيتا", "جدو",
    // Hebrew
    "אבו", "אום", "בן", "בת", "ד\"ר", "ד״ר", "ד'", "דודה", "סבא", "סבתא", "הרב", "מר", "גברת",
    // Persian and Urdu
    "دکتر", "اقای", "خانم", "مهندس", "ڈاکٹر",
    // Left to right
    "dr", "dr.", "mr", "mr.", "mrs", "mrs.", "ms", "ms.", "prof", "prof.", "aunt", "auntie", "uncle", "abu", "abou", "umm", "oum", "um", "abd",
    "abdel", "abdul", "abdal", "el", "ibn", "bin", "bint", "sheikh", "shaikh", "st", "st.", "saint", "sir", "tante", "tio", "tía", "tia", "don", "doña",
];

/// Words that end the name before them: "نور الدين", "نصر الله".
const CLOSING_PARTS: &[&str] = &["الله", "الدين", "الاسلام", "الحق", "الدوله", "eddine", "el-din", "al-din", "eldin", "aldin", "ud-din", "uddin", "allah"];

fn is_wordlike(word: &str) -> bool {
    word.chars().any(char::is_alphanumeric)
}

/// The name to call a person by where there is no room for all of it: the first one, with what
/// belongs to it ("عبد الرحمن", "أبو عبد الله", "نور الدين", "Dr. Sara").
pub fn first_name(name: &str) -> &str {
    // The whole name's kept direction ([`name_as_written`]) says nothing about its first word.
    let name = name.trim_start_matches(is_mark);
    let normal = |w: &str| {
        let w = w.trim_matches(['"', '(', ')', '«', '»', '“', '”', ',', '،']);
        crate::bidi_intent::normalize_rtl(&w.to_lowercase()).replace('ة', "ه")
    };
    let offset = |w: &str| w.as_ptr() as usize - name.as_ptr() as usize;
    let mut words = name.split_whitespace().skip_while(|w| !is_wordlike(w)).peekable();
    let Some(first) = words.next() else {
        return name.split_whitespace().next().unwrap_or(name);
    };
    let mut last = first;
    while LEADING_PARTS.contains(&normal(last).as_str()) {
        match words.next_if(|w| is_wordlike(w)) {
            Some(next) => last = next,
            None => break,
        }
    }
    if let Some(next) = words.next_if(|w| CLOSING_PARTS.contains(&normal(w).as_str())) {
        last = next;
    }
    name[offset(first)..offset(last) + last.len()].trim_end_matches([',', '،', ':', ';', '-'])
}

/// The one or two letters that stand for a name in an avatar: the first letter or digit of its
/// first two words that have one, and for a name of emoji its first emoji. What a name says in
/// brackets is a note, not a part of it: "مايا (Work)" is "م". Two letters that would join into
/// a word are kept apart.
pub fn initials(name: &str) -> String {
    let before_note = name.split(['(', '[', '{']).next().filter(|n| is_wordlike(n)).unwrap_or(name);
    let mut letters = before_note
        .split(|c: char| c.is_whitespace() || matches!(c, '-' | '_' | '/' | '|' | '·' | '(' | '.' | '،' | ','))
        .filter_map(|word| word.chars().find(|c| c.is_alphanumeric()));
    let Some(first) = letters.next() else {
        let symbol = name.split_whitespace().next().and_then(|w| crate::edit_units::graphemes(w).next());
        return symbol.map_or("?", |(_, g)| g).to_string();
    };
    let mut out = String::from(capital(first));
    if let Some(second) = letters.next() {
        if [first, second].iter().all(|&c| strong_direction(c) == Some(true)) {
            out.push('\u{200C}');
        }
        out.push(capital(second));
    }
    out
}

fn capital(c: char) -> char {
    // Georgian's capitals are for whole words in capitals, and few fonts have them.
    if matches!(c, '\u{10D0}'..='\u{10FF}') { c } else { c.to_uppercase().next().unwrap_or(c) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bidi_intent::{display_line, paragraph_intent};
    use unicode_bidi::{BidiInfo, Level};

    /// The visible characters of `shown` from left to right in a paragraph of direction `rtl`,
    /// by the Unicode algorithm.
    fn left_to_right(shown: &str, rtl: bool) -> String {
        let info = BidiInfo::new(shown, Some(if rtl { Level::rtl() } else { Level::ltr() }));
        let levels: Vec<Level> = shown.char_indices().map(|(i, _)| info.levels[i]).collect();
        let chars: Vec<char> = shown.chars().collect();
        let mirror = |c: char| match c {
            '(' => ')',
            ')' => '(',
            _ => c,
        };
        BidiInfo::reorder_visual(&levels)
            .into_iter()
            .map(|i| if levels[i].is_rtl() { mirror(chars[i]) } else { chars[i] })
            .filter(|c| !matches!(c, '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2060}'..='\u{2069}' | '\u{061C}'))
            .collect()
    }

    /// What a line of this module looks like, and its direction.
    fn on_screen(line: &str) -> (String, bool) {
        let rtl = line_direction(line);
        // What the text says and what is handed to the text engine agree.
        let shown = left_to_right(line, rtl);
        assert_eq!(left_to_right(&laid_out(line, rtl).text, rtl), shown, "{line:?}");
        (shown, rtl)
    }

    /// What a message looks like on one line in its bubble, and its direction.
    fn in_bubble(message: &str) -> (String, bool) {
        let rtl = paragraph_intent(message, 0.0).rtl;
        (left_to_right(&display_line(message, rtl).text, rtl), rtl)
    }

    fn mirrored(s: &str) -> String {
        s.chars().rev().collect()
    }

    #[test]
    fn a_sender_and_a_message_do_not_trade_places() {
        // Left to right: the sender first, then the message.
        let line = preview(MsgKind::Regular, "محمد said he'll be late, start without him please", Some("إيلينا"), 0.0, None);
        let (shown, rtl) = on_screen(&line);
        assert!(!rtl);
        assert_eq!(shown, format!("{}: {} said he'll be late, start without him please", mirrored("إيلينا"), mirrored("محمد")));
    }

    #[test]
    fn who_sent_it_does_not_turn_the_message_around() {
        for (message, sender) in [
            ("جربت iPhone 15 Pro؟", "You"),
            ("تمام! بكرة الساعة 8 عند Café Milano وبعدها نروح السينما كلنا", "You"),
            ("Hey حبيبي كيف حالك؟ اشتقتلك كثير والله", "Marcus"),
            ("The movie was رائع!", "إيلينا"),
            ("שלום everyone, the meeting moved to Thursday", "سارة"),
            ("8", "ليو"),
        ] {
            let alone = in_bubble(message);
            let (with, rtl) = on_screen(&preview(MsgKind::Regular, message, Some(sender), 0.0, None));
            assert_eq!(rtl, alone.1, "{message}");
            let who = if has_rtl_letters(sender) { mirrored(sender) } else { sender.to_string() };
            let expected = if rtl { format!("{} :{who}", alone.0) } else { format!("{who}: {}", alone.0) };
            assert_eq!(with, expected, "{message}");
        }
    }

    #[test]
    fn a_preview_looks_like_its_bubble() {
        let mut mixed = 0;
        use crate::intent_blind::{DEVELOPMENT, DEVELOPMENT_14, ROUND_13, ROUND_17, ROUND_18, ROUND_18_CHOICE};
        let studied = [crate::intent_corpus::LABELLED, DEVELOPMENT, ROUND_13, DEVELOPMENT_14, ROUND_17, ROUND_18, ROUND_18_CHOICE];
        for &(case, _) in studied.iter().copied().flatten() {
            if case.contains('\n') {
                continue;
            }
            for prior in [-0.8, 0.0, 0.8] {
                let rtl = message_intents(case, prior)[0].rtl;
                let bubble = left_to_right(&display_line(case, rtl).text, rtl);
                let has_rtl = has_rtl_letters(case);
                let line = preview(MsgKind::Regular, case, None, prior, None);
                if has_rtl {
                    assert_eq!(on_screen(&line), (bubble.trim().to_string(), rtl), "{case}");
                }
                // The same beside a sender.
                let (line, direction) = on_screen(&preview(MsgKind::Regular, case, Some("ليلى Ann"), prior, None));
                assert_eq!(direction, rtl, "{case}");
                assert!(if rtl { line.starts_with(bubble.trim()) } else { line.ends_with(bubble.trim()) }, "{case}: {line}");
                mixed += 1;
            }
        }
        assert!(mixed > 600, "{mixed}");
    }

    #[test]
    fn paragraphs_of_both_directions_read_one_after_another() {
        let (shown, rtl) = on_screen(&preview(MsgKind::Regular, "See you at 8\nنلتقي عند الباب", None, 0.0, None));
        assert!(!rtl);
        assert_eq!(shown, format!("See you at 8 {}", mirrored("نلتقي عند الباب")));
        assert_eq!(preview(MsgKind::Regular, "one\n\ntwo", None, 0.0, None), "one two");
    }

    #[test]
    fn a_file_name_stays_whole() {
        let photo = |name: &str, caption: &str| {
            let (kind, raw) =
                AttachmentData::Photo { path: String::new(), name: name.into(), size_label: "1 MB".into() }.encode(caption);
            on_screen(&preview(kind, &raw, None, 0.0, None))
        };
        assert_eq!(photo("beach.jpg", "ما أحلى البحر"), (format!("{} — beach.jpg 📷", mirrored("ما أحلى البحر")), true));
        let (line, rtl) = photo("إجازة (دبي) 2041", "a picture from the last day");
        assert!(!rtl);
        assert_eq!(line, format!("📷 2041 ({}) {} — a picture from the last day", mirrored("دبي"), mirrored("إجازة")));
        // Without a caption the name decides.
        assert!(photo("إجازة دبي", "").1);
        assert!(!photo("beach.jpg", "").1);
    }

    #[test]
    fn a_label_stays_english_around_any_name() {
        let line = label(&format!("{} is typing...", embed_name("ياسمين Khalil")));
        assert_eq!(on_screen(&line), (format!("Khalil {} is typing...", mirrored("ياسمين")), false));
        let line = label(&format!("Group voice · {} ({}) · 00:21", embed_name("سهرة (Music night) 2026"), 6));
        assert_eq!(on_screen(&line), (format!("Group voice · 2026 (Music night) {} (6) · 00:21", mirrored("سهرة")), false));
        let line = label(&format!("{} · {}", embed_words("@elena.v"), embed_words("رحلات نهاية الأسبوع")));
        assert_eq!(on_screen(&line), (format!("@elena.v · {}", mirrored("رحلات نهاية الأسبوع")), false));
        // Names without right-to-left letters leave no trace.
        assert_eq!(label(&format!("Block {}", embed_name("Marcus Chen"))), "Block Marcus Chen");
        assert_eq!(name_line("Marcus Chen"), "Marcus Chen");
    }

    #[test]
    fn a_notice_keeps_its_names_whole() {
        let mut store = crate::create_seeded_store(520.0);
        let chat = store.create_direct_chat("ليلى (Work) 2", "", true);
        store.toggle_block(chat, 520.0);
        let last = store.conv(chat).unwrap().last_message().copied().unwrap();
        let raw = store.arena.get(last.text_span()).to_string();
        assert_eq!(on_screen(&raw), (format!("You blocked 2 (Work) {}", mirrored("ليلى")), false));
        assert_eq!(preview(last.kind(), &raw, None, 0.9, None), raw);
        // Without right-to-left letters it is plain text, as before.
        let chat = store.create_direct_chat("Marcus", "", true);
        store.toggle_block(chat, 520.0);
        let last = store.conv(chat).unwrap().last_message().copied().unwrap();
        assert_eq!(store.arena.get(last.text_span()), "You blocked Marcus");
        // A group, its name and who was added.
        let people: Vec<_> = store.users.iter().filter(|u| u.id != store.me).map(|u| u.id).take(3).collect();
        store.users.iter_mut().find(|u| u.id == people[1]).unwrap().name = "سارة (Lab)".into();
        let notice = |store: &crate::ChatStore, id| {
            let last = store.conv(id).unwrap().last_message().copied().unwrap();
            store.arena.get(last.text_span()).to_string()
        };
        let group = store.create_group_chat("رحلة 2026", "", people[..1].to_vec());
        assert_eq!(on_screen(&notice(&store, group)), (format!("Created group \"2026 {}\"", mirrored("رحلة")), false));
        store.add_group_contacts(group, &people[1..2]);
        assert_eq!(on_screen(&notice(&store, group)), (format!("You added (Lab) {} to the group", mirrored("سارة")), false));
        store.add_group_contacts(group, &people[2..3]);
        assert!(notice(&store, group).starts_with("You added "), "{:?}", notice(&store, group));
        store.add_group_member(group, "نور");
        assert_eq!(on_screen(&notice(&store, group)), (format!("{} joined the group", mirrored("نور")), false));
    }

    #[test]
    fn a_name_cannot_reach_the_text_around_it() {
        // A stray PDI, an unclosed isolate, an override, a mark.
        for name in ["ليلى\u{2069}\u{2069}", "ليلى\u{2067}", "\u{202E}ليلى", "\u{200F}ليلى", "\u{2066}ليلى\u{2069}"] {
            let line = label(&format!("You blocked {}. Unblock?", embed_name(name)));
            assert_eq!(on_screen(&line), (format!("You blocked {}. Unblock?", mirrored("ليلى")), false), "{name:?}");
        }
        let (kind, raw) = (MsgKind::Regular, "they said he is\u{2069}\u{2069} مشغول\u{2067}");
        let (line, _) = on_screen(&preview(kind, raw, Some("Leo"), 0.0, None));
        assert!(line.starts_with("Leo: they said"), "{line}");
    }

    #[test]
    fn a_part_of_a_line_keeps_its_isolates() {
        let line = label(&format!("Shared by {} · 8:30", embed_name("سهرة (Music night) 2026")));
        let at = line.find("Music").unwrap();
        let first = part_of_line(&line, 0..at);
        assert_eq!(left_to_right(&format!("{first}…"), false), format!("Shared by ) {}…", mirrored("سهرة")));
        let second = part_of_line(&line, at..line.len());
        assert_eq!(left_to_right(&second, false), "2026 (Music night · 8:30");
        assert_eq!(part_of_line(&line, 0..line.len()), line);
    }

    #[test]
    fn a_name_keeps_the_direction_it_was_written_in() {
        // Written so by default: nothing to keep.
        for (name, rtl) in [("Yasmin خليل", false), ("ياسمين Khalil", true), ("Jordan Lee", false), ("Jordan Lee", true), ("", true), ("42", true)] {
            assert_eq!(name_as_written(name, rtl), name);
        }
        for (name, rtl) in [("Yasmin خليل", true), ("ياسمين Khalil", false), ("خليل 7", false)] {
            let kept = name_as_written(name, rtl);
            assert_ne!(kept, name);
            assert_eq!(name_direction(&kept), rtl);
            assert_eq!(line_direction(&name_line(&kept)), rtl);
            // The same person to a search, on a badge, in the box when it is written again.
            assert_eq!(crate::search_key(&kept), crate::search_key(name));
            assert_eq!(initials(&kept), initials(name));
            assert_eq!(name_as_written(&kept, !rtl), name);
            assert_eq!(first_name(&kept), first_name(name));
        }
        // In a label the kept direction gives the order of its words.
        assert_eq!(on_screen(&label(&format!("{} is typing...", embed_name(&name_as_written("Yasmin X خ", true))))).0, "خ Yasmin X is typing...");
    }

    #[test]
    fn a_first_name_is_a_whole_name() {
        for (name, first) in [
            ("ياسمين خليل", "ياسمين"),
            ("عبد الرحمن خالد", "عبد الرحمن"),
            ("عبدالله سعيد", "عبدالله"),
            ("أبو عبد الله الشامي", "أبو عبد الله"),
            ("أم كلثوم إبراهيم", "أم كلثوم"),
            ("نور الدين زنكي", "نور الدين"),
            ("نصر الله قاسم", "نصر الله"),
            ("الدكتورة سارة علي", "الدكتورة سارة"),
            ("🎸 ليو", "ليو"),
            ("Marcus Chen", "Marcus"),
            ("Dr. Sara Haddad", "Dr. Sara"),
            ("Abu Bakr Salim", "Abu Bakr"),
            ("מאיה (עבודה)", "מאיה"),
            ("Khalil, Yasmin", "Khalil"),
            ("أبو", "أبو"),
            ("🎸🎸", "🎸🎸"),
            ("", ""),
        ] {
            assert_eq!(first_name(name), first, "{name}");
        }
    }

    #[test]
    fn initials_are_letters() {
        for (name, letters) in [
            ("Elena Vance", "EV"),
            ("marcus", "M"),
            ("مايا (Work)", "م"),
            ("(Work) Maya", "WM"),
            ("Devon - ديفون 2", "Dد"),
            ("ליו 🎸", "ל"),
            ("محمد خالد", "م\u{200C}خ"),
            ("إِيلينا", "إ"),
            ("أحمد-رامي", "أ\u{200C}ر"),
            ("борис николаев", "БН"),
            ("გიორგი", "გ"),
            ("2026 party", "2P"),
            ("👨‍👩‍👧 🎉", "👨‍👩‍👧"),
            ("🇨🇦", "🇨🇦"),
            ("", "?"),
        ] {
            assert_eq!(initials(name), letters, "{name}");
        }
    }
}
