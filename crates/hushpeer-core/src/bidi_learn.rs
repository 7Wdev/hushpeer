//! On-device learning of the writing-direction model.
//!
//! The direction model ([`MODEL`]) is the same for everyone, so a message reads the same on
//! every device. [`Personal`] adapts it to the person typing, on their device only, from two
//! kinds of lesson:
//!
//! - **Corrections.** The person set the direction of what they were writing by hand (the
//!   composer's direction shortcut or button).
//! - **Sent paragraphs.** Every typing state of a sent paragraph (each prefix ending at a word)
//!   should have shown the direction the whole paragraph got, so the composer does not show one
//!   direction while a sentence is typed and another once it is finished. Each state that the
//!   composer showed the other way ([`settled_direction`]) is learnt a little; states it showed right
//!   teach nothing, so ordinary use does not move the model.
//!
//! A lesson moves the model as far as one such observation justifies and no further
//! ([`Personal::lesson`]), so one message that is an exception does not spoil the others; a habit is
//! learnt because its lessons agree.
//!
//! What is learnt is a number for the bias and one for every feature but the reader's, added to the
//! shared model's bias and weights, each bounded by [`MAX_ADJUSTMENT`] (and all together by
//! [`MAX_TOTAL_ADJUSTMENT`]) and pulled back towards zero with every lesson, so no run of lessons can
//! take the model far from the shared one. No words, text or counts of words are kept.
//!
//! Where the personal model and the shared one disagree on a paragraph being sent, the composer
//! starts that paragraph with a direction mark (`bidi_intent::direction_mark`), so the receiver
//! sees the direction the sender saw.

use crate::bidi_intent::{
    FEATURES, Features, MODEL, Model, WRITING, mixed_evidence, mixed_features, paragraph_intent_with, settled_direction,
};

/// The largest adjustment of the bias or of any weight.
pub const MAX_ADJUSTMENT: f32 = 1.5;
/// The largest adjustment as a whole (the length of the vector of all of them), so that many
/// small ones cannot add up to a different model.
const MAX_TOTAL_ADJUSTMENT: f32 = 2.0;
/// How far the person's own bias and weights may be from the shared ones before any lesson: the
/// standard deviation of what shows a habit, and the share of that variance for all else
/// ([`Personal::lesson`]). Chosen on real messages, for people who write in all kinds of ways to lose
/// nothing by correcting the odd one (`docs/ui/bidi-intent.md`, section 2, round 22).
const HABIT_SPREAD: f32 = 0.4;
const NO_HABIT: f32 = 0.1;
/// What a typing state of a sent paragraph says, beside a correction by hand (1). A person sends
/// thousands of messages: 30 times as much, until round 21, spoiled the model of those who open in
/// English and go on in Arabic most of all (`docs/ui/bidi-intent.md`, section 2).
const SENT_STATE: f32 = 0.015;/// Pull of the adjustments towards zero (the shared model) with every lesson.
const DECAY: f32 = 0.002;
/// At most this many typing states are learnt from one paragraph.
const MAX_STATES: usize = 40;

/// The person's adjustment of the shared direction model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Personal {
    bias: f32,
    weights: [f32; FEATURES],
    /// Lessons learnt (saturating).
    lessons: u32,
    /// How many of the lessons were corrections by hand.
    corrections: u32,
}

impl Personal {
    /// No adjustment: the shared model.
    pub fn new() -> Self {
        Self::default()
    }

    /// The shared model with this person's adjustment.
    pub fn model(&self) -> Model {
        let mut weights = MODEL.weights;
        for (w, d) in weights.iter_mut().zip(self.weights) {
            *w += d;
        }
        Model { bias: MODEL.bias + self.bias, weights }
    }

    /// Lessons learnt so far.
    pub fn lessons(&self) -> u32 {
        self.lessons
    }

    /// The person set `paragraph`'s direction to `rtl` by hand. `prior` is the prior the
    /// paragraph was resolved with (`bidi_intent::message_prior`). Both readings the composer goes by
    /// learn from it: that of the finished message and that of the unfinished one.
    pub fn learn_correction(&mut self, paragraph: &str, prior: f32, rtl: bool) {
        if let Some(evidence) = mixed_evidence(paragraph, prior) {
            self.lesson(&evidence.features, &MODEL, rtl, 1.0);
            self.lesson(&evidence.so_far, &WRITING, rtl, 1.0);
        }
        self.lessons = self.lessons.saturating_add(1);
        self.corrections = self.corrections.saturating_add(1);
    }

    /// `paragraph` was sent showing direction `rtl`, and the person never touched it. The whole
    /// paragraph got `rtl` from this model, so learning it would only confirm it; its typing states
    /// that end at a word and were shown the other way are learnt.
    pub fn learn_sent(&mut self, paragraph: &str, prior: f32, rtl: bool) {
        let ends = paragraph.char_indices().filter(|&(i, c)| c == ' ' && i > 0).map(|(i, _)| i);
        let mut shown = None;
        for state in ends.take(MAX_STATES).filter_map(|end| paragraph.get(..end)) {
            let model = self.model();
            let read = |text: &str| paragraph_intent_with(&model, text, prior);
            shown = Some(settled_direction(shown, state, &read(state), read));
            if shown != Some(rtl)
                && let Some(f) = mixed_features(state, prior)
            {
                self.lesson(&f, &MODEL, rtl, SENT_STATE);
            }
        }
        // Someone who turns lines by hand left this one as the shared model reads it: where their own
        // model has become less sure of it, that is a lesson back, as good as a correction. (It never
        // makes a guess surer than the shared model is of it. Of those who never use the button it says
        // nothing: they leave wrong lines too.)
        if self.corrections > 0
            && let Some(evidence) = mixed_evidence(paragraph, prior)
        {
            for (f, by) in [(&evidence.features, &MODEL), (&evidence.so_far, &WRITING)] {
                let shared = by.bias + by.weights.iter().zip(f.as_array()).map(|(w, x)| w * x).sum::<f32>();
                let x = Features { reader: 0.0, ..*f }.as_array();
                let own = self.bias + self.weights.iter().zip(x).map(|(w, x)| w * x).sum::<f32>();
                if (shared > 0.0) == rtl && (own > 0.0) != rtl {
                    self.lesson(f, by, rtl, 1.0);
                }
            }
        }
        self.lessons = self.lessons.saturating_add(1);
    }

    /// Learns that a text with the features `f`, read by the shared model `by` with this person's
    /// adjustment, is written in direction `rtl`; `says` is how much that counts.
    ///
    /// The step is the one Bayes' rule asks for (its most probable value): what the person wants is
    /// taken to lie around the present adjustment with the spread [`HABIT_SPREAD`], and one
    /// observation `y` moves it by `g` times each feature's variance and value, where
    /// `g = says * (y - p(after the step))`. So a surprising lesson moves the model by a bounded amount
    /// and one that says what the model already knew hardly at all. Until round 22 a correction was
    /// repeated until the model agreed with it, whatever that cost other messages.
    fn lesson(&mut self, f: &Features, by: &Model, rtl: bool, says: f32) {
        // A person teaches habits ("after an English opener I go on in Arabic"): they show in how
        // a message begins and ends and in the chat it is written in. What its words say of its
        // grammar moves less, and how they are read not at all.
        let habits = Features {
            first: 1.0,
            last: 1.0,
            prior: 1.0,
            rtl_opening: 1.0,
            ltr_opening: 1.0,
            rtl_first_of_quiet: 1.0,
            ltr_first_of_quiet: 1.0,
            quiet_prior: 1.0,
            ..Features::default()
        }
        .as_array();
        let x = Features { reader: 0.0, ..*f }.as_array();
        let variance = |habit: f32| HABIT_SPREAD * HABIT_SPREAD * if habit > 0.0 { 1.0 } else { NO_HABIT };
        let own: f32 = self.weights.iter().zip(x).map(|(w, x)| w * x).sum();
        let shared: f32 = by.weights.iter().zip(f.as_array()).map(|(w, x)| w * x).sum();
        let before = by.bias + self.bias + shared + own;
        let spread = variance(1.0) + x.iter().zip(habits).map(|(x, habit)| variance(habit) * x * x).sum::<f32>();
        // `g` lies between 0 and what the lesson would ask for if the step changed nothing; the
        // difference falls steadily, so halving finds it.
        let asked = |g: f32| says * (f32::from(u8::from(rtl)) - 1.0 / (1.0 + (-(before + g * spread)).exp()));
        let (mut low, mut high) = (asked(0.0).min(0.0), asked(0.0).max(0.0));
        for _ in 0..24 {
            let g = 0.5 * (low + high);
            if asked(g) > g { low = g } else { high = g }
        }
        let g = 0.5 * (low + high);
        let keep = 1.0 - DECAY;
        self.bias = (self.bias * keep + g * variance(1.0)).clamp(-MAX_ADJUSTMENT, MAX_ADJUSTMENT);
        for ((w, x), habit) in self.weights.iter_mut().zip(x).zip(habits) {
            *w = (*w * keep + g * variance(habit) * x).clamp(-MAX_ADJUSTMENT, MAX_ADJUSTMENT);
        }
        let total = self.weights.iter().chain([&self.bias]).map(|w| w * w).sum::<f32>().sqrt();
        if total > MAX_TOTAL_ADJUSTMENT {
            let scale = MAX_TOTAL_ADJUSTMENT / total;
            self.bias *= scale;
            self.weights.iter_mut().for_each(|w| *w *= scale);
        }
    }

    /// The stored form: magic, version, lessons, bias, weights and corrections (little endian), CRC-32.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(ENCODED_LEN);
        out.extend_from_slice(MAGIC);
        out.push(VERSION);
        out.extend_from_slice(&self.lessons.to_le_bytes());
        out.extend_from_slice(&self.bias.to_le_bytes());
        for w in self.weights {
            out.extend_from_slice(&w.to_le_bytes());
        }
        out.extend_from_slice(&self.corrections.to_le_bytes());
        let crc = crate::storage::crc32(&out);
        out.extend_from_slice(&crc.to_le_bytes());
        out
    }

    /// Reads [`Personal::encode`]'s form, and that of version 6, which had no number of corrections.
    /// Anything else is rejected: another length, magic or version, a wrong checksum, or a value that
    /// is not finite or out of bounds. Versions 1 to 5 are too: what sent messages taught them was wrong more often than right, and it cannot be told
    /// from what corrections did.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        if bytes.len() < MAGIC.len() + 5 {
            return Err(DecodeError::Length);
        }
        let (body, crc) = bytes.split_at(bytes.len() - 4);
        if body.get(..MAGIC.len()) != Some(&MAGIC[..]) {
            return Err(DecodeError::Magic);
        }
        let length = match body.get(MAGIC.len()) {
            Some(&VERSION) => ENCODED_LEN,
            Some(&6) => ENCODED_LEN - 4,
            _ => return Err(DecodeError::Version),
        };
        if bytes.len() != length {
            return Err(DecodeError::Length);
        }
        if crc != crate::storage::crc32(body).to_le_bytes() {
            return Err(DecodeError::Checksum);
        }
        let word = |i: usize| -> Result<[u8; 4], DecodeError> {
            let at = MAGIC.len() + 1 + 4 * i;
            body.get(at..at + 4).and_then(|b| b.try_into().ok()).ok_or(DecodeError::Length)
        };
        let value = |i: usize| -> Result<f32, DecodeError> {
            let v = f32::from_le_bytes(word(i)?);
            if v.is_finite() && v.abs() <= MAX_ADJUSTMENT { Ok(v) } else { Err(DecodeError::Value) }
        };
        let lessons = u32::from_le_bytes(word(0)?);
        let bias = value(1)?;
        let mut weights = [0.0; FEATURES];
        for (i, w) in weights.iter_mut().enumerate() {
            *w = value(2 + i)?;
        }
        let corrections = if length == ENCODED_LEN { u32::from_le_bytes(word(2 + FEATURES)?) } else { 0 };
        Ok(Self { bias, weights, lessons, corrections })
    }
}

const MAGIC: &[u8; 6] = b"HPDIR1";
const VERSION: u8 = 7;
/// Magic, version, lessons, bias, weights, corrections, CRC-32.
pub const ENCODED_LEN: usize = MAGIC.len() + 1 + 4 + 4 + 4 * FEATURES + 4 + 4;

/// Why stored learning was rejected.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DecodeError {
    Length,
    Magic,
    Version,
    Checksum,
    Value,
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::intent_blind::{DEVELOPMENT, DEVELOPMENT_14, ROUND_17, ROUND_18, ROUND_18_CHOICE};
    use crate::intent_corpus::LABELLED;

    fn accuracy(model: &Model) -> f32 {
        let right =
            LABELLED.iter().filter(|(t, rtl)| paragraph_intent_with(model, t, 0.0).rtl == *rtl).count();
        right as f32 / LABELLED.len() as f32
    }

    #[test]
    fn a_fresh_personal_model_is_the_shared_model() {
        assert_eq!(Personal::new().model(), MODEL);
    }

    #[test]
    fn the_stored_form_round_trips_and_rejects_anything_else() {
        let mut p = Personal::new();
        p.learn_correction("محمد said he'll be late today", 0.0, true);
        let bytes = p.encode();
        assert_eq!(bytes.len(), ENCODED_LEN);
        assert_eq!(Personal::decode(&bytes), Ok(p.clone()));

        let mut long = bytes.clone();
        long.push(0);
        assert_eq!(Personal::decode(&long), Err(DecodeError::Length));
        assert_eq!(Personal::decode(&bytes[..ENCODED_LEN - 1]), Err(DecodeError::Length));
        let mut magic = bytes.clone();
        magic[0] ^= 1;
        assert_eq!(Personal::decode(&magic), Err(DecodeError::Magic));
        let mut version = bytes.clone();
        version[6] = VERSION + 1;
        assert_eq!(Personal::decode(&version), Err(DecodeError::Version));
        // A record of version 6 is read; it did not count the corrections.
        let mut six = bytes[..bytes.len() - 8].to_vec();
        six[6] = 6;
        six.extend_from_slice(&crate::storage::crc32(&six).to_le_bytes());
        assert_eq!(Personal::decode(&six), Ok(Personal { corrections: 0, ..p.clone() }));
        assert_eq!(Personal::decode(&six[..six.len() - 1]), Err(DecodeError::Length));
        // Records of versions 1 to 5 start afresh, whatever their length (they had 10 to 24 weights).
        for (old_version, weights) in [(1, 10), (2, 16), (3, 18), (4, 22), (5, FEATURES)] {
            let mut old = bytes[..MAGIC.len() + 9 + 4 * weights].to_vec();
            old[6] = old_version;
            old.extend_from_slice(&crate::storage::crc32(&old).to_le_bytes());
            assert_eq!(Personal::decode(&old), Err(DecodeError::Version));
        }
        assert_eq!(Personal::decode(b""), Err(DecodeError::Length));
        let mut flipped = bytes.clone();
        flipped[20] ^= 0x40;
        assert_eq!(Personal::decode(&flipped), Err(DecodeError::Checksum));
        // A well-formed record with a value out of bounds.
        let mut wild = Personal::new();
        wild.bias = 9.0;
        assert_eq!(Personal::decode(&wild.encode()), Err(DecodeError::Value));
        wild.bias = f32::NAN;
        assert_eq!(Personal::decode(&wild.encode()), Err(DecodeError::Value));
    }

    #[test]
    fn a_correction_teaches_the_corrected_kind_of_paragraph() {
        // Someone who writes Arabic after a name or an English opener, and wants it read right
        // to left, corrects three such messages ...
        let mut p = Personal::new();
        for text in [
            "Ahmed قال إنه جاي بعد شوي",
            "Sara بتسأل وين الملف",
            "Zoom الساعة ثمانية بالليل",
        ] {
            p.learn_correction(text, 0.0, true);
            assert!(paragraph_intent_with(&p.model(), text, 0.0).rtl, "{text}");
        }
        // ... and a new one of that kind now follows, while English stays English.
        assert!(paragraph_intent_with(&p.model(), "Omar جاب الأكل معه", 0.0).rtl);
        assert!(!paragraph_intent_with(&p.model(), "I love this song so much", 0.0).rtl);
        assert!(accuracy(&p.model()) >= 0.95, "{}", accuracy(&p.model()));
    }

    #[test]
    fn learning_stays_close_to_the_shared_model() {
        // A long history of ordinary sent messages keeps every labelled message right.
        let mut p = Personal::new();
        for _ in 0..20 {
            for (text, rtl) in LABELLED {
                p.learn_sent(text, 0.0, *rtl);
            }
        }
        assert_eq!(accuracy(&p.model()), 1.0);
        // Thirty wrong corrections in a row move it, but only within bounds, and most messages
        // still read right.
        let mut q = Personal::new();
        for (text, rtl) in LABELLED.iter().take(30) {
            q.learn_correction(text, 0.0, !*rtl);
        }
        assert!(q.bias.abs() <= MAX_ADJUSTMENT && q.weights.iter().all(|w| w.abs() <= MAX_ADJUSTMENT));
        println!("accuracy after 30 wrong corrections: {}", accuracy(&q.model()));
        // Those messages all open in English and go on in Arabic or Hebrew, so the lessons are
        // consistent and are followed; messages of other kinds keep their direction.
        let right = |set: &[(&str, bool)]| {
            set.iter().filter(|(t, rtl)| paragraph_intent_with(&q.model(), t, 0.0).rtl == *rtl).count()
        };
        println!("{} of 30 not learnt, {} of 56 left", right(&LABELLED[..30]), right(&LABELLED[30..]));
        assert!(right(&LABELLED[..30]) <= 3, "{} not learnt", right(&LABELLED[..30]));
        assert!(right(&LABELLED[30..]) >= 54, "{} of 56 left", right(&LABELLED[30..]));
        assert!(accuracy(&q.model()) >= 0.6);
    }

    #[test]
    fn a_guess_does_not_confirm_itself() {
        // Messages that can be read either way, sent the way the line happened to stand. Nobody
        // touched the direction, so they say nothing of what the person wants ...
        let open = ["movie night فيلم", "old photos الجامعة", "best friend تمام"];
        // ... of a message like this one above all.
        let other = "my new phone خربان من امبارح";
        let read = |p: &Personal, text: &str| paragraph_intent_with(&p.model(), text, 0.3).p_rtl;
        let (mut p, fresh) = (Personal::new(), Personal::new());
        for _ in 0..100 {
            for text in open {
                p.learn_sent(text, 0.3, false);
            }
        }
        for text in open.into_iter().chain([other]) {
            assert!((read(&p, text) - read(&fresh, text)).abs() < 0.01, "{text}: {} was {}", read(&p, text), read(&fresh, text));
        }
    }

    #[test]
    fn sent_paragraphs_teach_their_typing_states() {
        // Disagreements between a typing state the model decides (one with words of both
        // directions) and the direction its paragraph was sent with.
        let sent: &[(&str, bool)] = &[
            // Someone who greets in Arabic or Hebrew and then writes English.
            ("يا جماعة the food is ready", false),
            ("שלום לכולם the party is tonight", false),
            ("يا شباب the match starts at nine", false),
            ("مرحبا everyone the meeting moved to Monday", false),
            ("حبيبي the car is outside", false),
        ];
        // How far the states shown the other way are on the wrong side, all together.
        let wrong = |m: &Model| -> f32 {
            sent.iter()
                .flat_map(|(text, rtl)| {
                    let words: Vec<&str> = text.split(' ').collect();
                    (2..=words.len())
                        .map(|n| words[..n].join(" "))
                        .filter(|state| mixed_features(state, 0.0).is_some())
                        .map(|state| paragraph_intent_with(m, &state, 0.0).p_rtl)
                        .map(|p| if *rtl { 0.5 - p } else { p - 0.5 })
                        .collect::<Vec<_>>()
                })
                .map(|p| p.max(0.0))
                .sum()
        };
        let mut p = Personal::new();
        let mut history = vec![wrong(&p.model())];
        for _ in 0..4 {
            for _ in 0..20 {
                for (text, rtl) in sent {
                    p.learn_sent(text, 0.0, *rtl);
                }
            }
            history.push(wrong(&p.model()));
        }
        // Each sent message is weak evidence: it takes hundreds of such messages, not one. (Until
        // round 21 a hundred were enough, and as many ordinary ones spoiled the model.)
        println!("typing states on the wrong side after 0, 100, 200, 300, 400 sent: {history:.3?}");
        assert!(history[0] > 0.0 && history.windows(2).all(|w| w[1] < w[0]), "{history:?}");
        assert!(history[4] < 0.5 * history[0], "{history:?}");
        assert!(accuracy(&p.model()) >= 0.95);
    }

    #[test]
    fn a_long_history_does_no_harm() {
        // Someone who sends two thousand messages and never touches the direction: the model reads
        // other messages as well as the shared one does.
        let all = [DEVELOPMENT, DEVELOPMENT_14, ROUND_17, ROUND_18, ROUND_18_CHOICE].concat();
        let right = |m: &Model, set: &[&(&str, bool)]| {
            set.iter().filter(|(text, rtl)| paragraph_intent_with(m, text, 0.0).rtl == *rtl).count()
        };
        // They send every other message, the rest are read.
        let sent: Vec<_> = all.iter().step_by(2).collect();
        let others: Vec<_> = all.iter().skip(1).step_by(2).collect();
        let fresh = right(&MODEL, &others);
        let mut p = Personal::new();
        for (text, _) in sent.iter().cycle().take(2000) {
            let shown = paragraph_intent_with(&p.model(), text, 0.0).rtl;
            p.learn_sent(text, 0.0, shown);
        }
        let after = right(&p.model(), &others);
        println!("other messages read right, of {}: {fresh} before, {after} after 2000 sent", others.len());
        assert!(after >= fresh, "{after} of {fresh}");
    }

    #[test]
    fn exceptions_cost_the_other_messages_little() {
        // Someone who turns one line in twenty the other way than its words say, of every kind, a
        // thousand lines long. An exception teaches no habit: the others are read as before.
        let all = [DEVELOPMENT, DEVELOPMENT_14, ROUND_17, ROUND_18, ROUND_18_CHOICE].concat();
        for chat in [-0.5, 0.5] {
            let reads = |m: &Model, text: &str| paragraph_intent_with(m, text, chat).rtl;
            let right = |m: &Model| all.iter().skip(1).step_by(2).filter(|(text, rtl)| reads(m, text) == *rtl).count();
            let (fresh, mut worst) = (right(&MODEL), usize::MAX);
            let mut p = Personal::new();
            for (n, (text, rtl)) in all.iter().step_by(2).cycle().take(1000).enumerate() {
                let wanted = *rtl != (n % 20 == 19);
                if reads(&p.model(), text) == wanted {
                    p.learn_sent(text, chat, wanted);
                } else {
                    p.learn_correction(text, chat, wanted);
                }
                if n % 20 == 19 {
                    worst = worst.min(right(&p.model()));
                }
            }
            println!("chat {chat}: {fresh} right before, at worst {worst}");
            assert!(100 * worst >= 98 * fresh, "{worst} of {fresh}");
        }
    }
}
