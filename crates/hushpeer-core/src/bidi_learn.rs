//! On-device learning of the writing-direction model.
//!
//! The direction model ([`MODEL`]) is the same for everyone, so a message reads the same on
//! every device. [`Personal`] adapts it to the person typing, on their device only, from two
//! kinds of lesson:
//!
//! - **Corrections.** The person set the direction of what they were writing by hand (the
//!   composer's direction shortcut). The corrected paragraph is learnt until the model agrees
//!   with it, and its typing states (each prefix ending at a word) a little.
//! - **Sent paragraphs.** Every typing state of a sent paragraph should have shown the direction
//!   the whole paragraph got, so the composer does not show one direction while a sentence is
//!   typed and another once it is finished. Each state that the composer showed the other way
//!   ([`settled_direction`]) is learnt a little; states it showed right teach nothing, so
//!   ordinary use does not move the model.
//!
//! What is learnt is a number for the bias and one for every feature but the reader's, added to the shared model's bias and weights, each
//! bounded by [`MAX_ADJUSTMENT`] (and all together by [`MAX_TOTAL_ADJUSTMENT`]) and pulled back
//! towards zero with every lesson, so no run of lessons can take the model far from the shared one. No words, text or counts of words are kept.
//!
//! Where the personal model and the shared one disagree on a paragraph being sent, the composer
//! starts that paragraph with a direction mark (`bidi_intent::direction_mark`), so the receiver
//! sees the direction the sender saw.

use crate::bidi_intent::{FEATURES, Features, MODEL, Model, mixed_features, paragraph_intent_with, settled_direction};

/// The largest adjustment of the bias or of any weight.
pub const MAX_ADJUSTMENT: f32 = 1.5;
/// The largest adjustment as a whole (the length of the vector of all of them), so that many
/// small ones cannot add up to a different model.
const MAX_TOTAL_ADJUSTMENT: f32 = 2.0;
/// Learning rate and step limit of a correction: it is repeated until the model gives the
/// corrected direction at least [`CORRECTION_MARGIN`].
const CORRECTION_RATE: f32 = 0.4;
const CORRECTION_STEPS: usize = 25;
const CORRECTION_MARGIN: f32 = 0.6;
/// Learning rate of each typing state of a corrected or of a sent paragraph.
const CORRECTION_STATE_RATE: f32 = 0.1;
const SENT_STATE_RATE: f32 = 0.08;
/// How sure the model must stay of a sent paragraph's direction after learning its states.
const FINISHED_MARGIN: f32 = 0.6;
/// Pull of the adjustments towards zero (the shared model) with every step.
const DECAY: f32 = 0.002;
/// How freely what is not a habit moves, beside what is (`step`).
const NO_HABIT: f32 = 0.35;
/// At most this many typing states are learnt from one paragraph.
const MAX_STATES: usize = 40;

/// The person's adjustment of the shared direction model.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Personal {
    bias: f32,
    weights: [f32; FEATURES],
    /// Lessons learnt (saturating).
    lessons: u32,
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
    /// paragraph was resolved with (`bidi_intent::message_prior`).
    pub fn learn_correction(&mut self, paragraph: &str, prior: f32, rtl: bool) {
        if let Some(f) = mixed_features(paragraph, prior) {
            for _ in 0..CORRECTION_STEPS {
                let p = self.model().probability_rtl(&f);
                if (if rtl { p } else { 1.0 - p }) >= CORRECTION_MARGIN {
                    break;
                }
                self.step(&f, rtl, CORRECTION_RATE);
            }
        }
        self.learn_states(paragraph, prior, rtl, CORRECTION_STATE_RATE, true);
        self.lessons = self.lessons.saturating_add(1);
    }

    /// `paragraph` was sent showing direction `rtl`. Only its typing states are learnt: the
    /// whole paragraph got `rtl` from this model, and learning it would only confirm it. But a
    /// lesson about half a sentence must not cost the finished one: where it did, the whole
    /// paragraph is learnt until it reads right again.
    pub fn learn_sent(&mut self, paragraph: &str, prior: f32, rtl: bool) {
        self.learn_states(paragraph, prior, rtl, SENT_STATE_RATE, false);
        if let Some(f) = mixed_features(paragraph, prior) {
            for _ in 0..CORRECTION_STEPS {
                let p = self.model().probability_rtl(&f);
                if (if rtl { p } else { 1.0 - p }) >= FINISHED_MARGIN {
                    break;
                }
                self.step(&f, rtl, SENT_STATE_RATE);
            }
        }
        self.lessons = self.lessons.saturating_add(1);
    }

    /// Learns `rtl` for the typing states of `paragraph` that end at a word: with `whole` (a
    /// correction) all of them and the whole paragraph, else those shown the other way.
    fn learn_states(&mut self, paragraph: &str, prior: f32, rtl: bool, rate: f32, whole: bool) {
        let ends = paragraph
            .char_indices()
            .filter(|&(i, c)| c == ' ' && i > 0)
            .map(|(i, _)| i)
            .chain(whole.then_some(paragraph.len()));
        let mut shown = None;
        for end in ends.take(MAX_STATES) {
            let Some(state) = paragraph.get(..end) else { continue };
            let model = self.model();
            let read = |text: &str| paragraph_intent_with(&model, text, prior);
            shown = Some(settled_direction(shown, state, &read(state), read));
            if (whole || shown != Some(rtl))
                && let Some(f) = mixed_features(state, prior)
            {
                self.step(&f, rtl, rate);
            }
        }
    }

    /// One step of logistic regression towards `rtl`, with the pull towards the shared model.
    fn step(&mut self, f: &Features, rtl: bool, rate: f32) {
        let error = self.model().probability_rtl(f) - if rtl { 1.0 } else { 0.0 };
        let keep = 1.0 - DECAY;
        self.bias = (self.bias * keep - rate * error).clamp(-MAX_ADJUSTMENT, MAX_ADJUSTMENT);
        // A person teaches habits ("after an English opener I go on in Arabic"): they show in how
        // a message begins and ends and in the chat it is written in. What its words say of its
        // grammar moves less, and how they are read not at all.
        let grammar = Features {
            first: 0.0,
            last: 0.0,
            prior: 0.0,
            rtl_opening: 0.0,
            ltr_opening: 0.0,
            rtl_first_of_quiet: 0.0,
            ltr_first_of_quiet: 0.0,
            quiet_prior: 0.0,
            reader: 0.0,
            ..*f
        };
        let all = Features { reader: 0.0, ..*f };
        for ((w, x), grammar) in self.weights.iter_mut().zip(all.as_array()).zip(grammar.as_array()) {
            let x = x - (1.0 - NO_HABIT) * grammar;
            *w = (*w * keep - rate * error * x).clamp(-MAX_ADJUSTMENT, MAX_ADJUSTMENT);
        }
        let total = self.weights.iter().chain([&self.bias]).map(|w| w * w).sum::<f32>().sqrt();
        if total > MAX_TOTAL_ADJUSTMENT {
            let scale = MAX_TOTAL_ADJUSTMENT / total;
            self.bias *= scale;
            self.weights.iter_mut().for_each(|w| *w *= scale);
        }
    }

    /// The stored form: magic, version, lessons, bias and weights (little endian), CRC-32.
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(ENCODED_LEN);
        out.extend_from_slice(MAGIC);
        out.push(VERSION);
        out.extend_from_slice(&self.lessons.to_le_bytes());
        out.extend_from_slice(&self.bias.to_le_bytes());
        for w in self.weights {
            out.extend_from_slice(&w.to_le_bytes());
        }
        let crc = crate::storage::crc32(&out);
        out.extend_from_slice(&crc.to_le_bytes());
        out
    }

    /// Reads [`Personal::encode`]'s form, and those of versions 1 to 4, whose models had the first
    /// ten, sixteen, eighteen and twenty-two of today's weights (the others start unadjusted). Anything else is
    /// rejected: another length, magic or version, a wrong checksum, or a value that is not finite or out of
    /// bounds.
    pub fn decode(bytes: &[u8]) -> Result<Self, DecodeError> {
        if ![ENCODED_LEN, ENCODED_LEN_V4, ENCODED_LEN_V3, ENCODED_LEN_V2, ENCODED_LEN_V1].contains(&bytes.len()) {
            return Err(DecodeError::Length);
        }
        let (body, crc) = bytes.split_at(bytes.len() - 4);
        if body.get(..MAGIC.len()) != Some(&MAGIC[..]) {
            return Err(DecodeError::Magic);
        }
        let stored = match body.get(MAGIC.len()) {
            Some(&VERSION) => FEATURES,
            Some(4) => FEATURES_V4,
            Some(3) => FEATURES_V3,
            Some(2) => FEATURES_V2,
            Some(1) => FEATURES_V1,
            _ => return Err(DecodeError::Version),
        };
        if bytes.len() != encoded_len(stored) {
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
        for (i, w) in weights.iter_mut().take(stored).enumerate() {
            *w = value(2 + i)?;
        }
        Ok(Self { bias, weights, lessons })
    }
}

const MAGIC: &[u8; 6] = b"HPDIR1";
const VERSION: u8 = 5;
/// The weights of a version 1 record.
const FEATURES_V1: usize = 10;
/// Those of a version 2 record.
const FEATURES_V2: usize = 16;
/// Those of a version 3 record.
const FEATURES_V3: usize = 18;
/// Those of a version 4 record.
const FEATURES_V4: usize = 22;
/// Magic, version, lessons, bias, weights, CRC-32.
const fn encoded_len(weights: usize) -> usize {
    MAGIC.len() + 1 + 4 + 4 + 4 * weights + 4
}
pub const ENCODED_LEN: usize = encoded_len(FEATURES);
const ENCODED_LEN_V1: usize = encoded_len(FEATURES_V1);
const ENCODED_LEN_V2: usize = encoded_len(FEATURES_V2);
const ENCODED_LEN_V3: usize = encoded_len(FEATURES_V3);
const ENCODED_LEN_V4: usize = encoded_len(FEATURES_V4);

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
        // Records of versions 1 to 4 keep what they learnt; their version on today's length is
        // rejected.
        for (old_version, weights) in [(1, FEATURES_V1), (2, FEATURES_V2), (3, FEATURES_V3), (4, FEATURES_V4)] {
            let mut old = bytes[..encoded_len(weights) - 4].to_vec();
            old[6] = old_version;
            old.extend_from_slice(&crate::storage::crc32(&old).to_le_bytes());
            let mut kept = p.clone();
            kept.weights[weights..].fill(0.0);
            assert_eq!(Personal::decode(&old), Ok(kept));
        }
        version[6] = 1;
        assert_eq!(Personal::decode(&version), Err(DecodeError::Length));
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
        let flips = |m: &Model| -> usize {
            sent.iter()
                .map(|(text, rtl)| {
                    let words: Vec<&str> = text.split(' ').collect();
                    (2..=words.len())
                        .map(|n| words[..n].join(" "))
                        .filter(|state| mixed_features(state, 0.0).is_some())
                        .filter(|state| paragraph_intent_with(m, state, 0.0).rtl != *rtl)
                        .count()
                })
                .sum()
        };
        let mut p = Personal::new();
        let before = flips(&p.model());
        let mut history = Vec::new();
        for _ in 0..4 {
            for _ in 0..5 {
                for (text, rtl) in sent {
                    p.learn_sent(text, 0.0, *rtl);
                }
            }
            history.push(flips(&p.model()));
        }
        // Each sent message is weak evidence: it takes a few weeks of such messages, not one.
        println!("typing states shown in the other direction: {before} before; after 25, 50, 75, 100 sent: {history:?}");
        assert!(history.windows(2).all(|w| w[1] <= w[0]));
        assert_eq!(history.last(), Some(&0));
        assert!(accuracy(&p.model()) >= 0.95);
    }
}
