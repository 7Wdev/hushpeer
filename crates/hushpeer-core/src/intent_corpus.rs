//! Training and evaluation data for the direction model of [`crate::bidi_intent`].
//!
//! - [`LABELLED`]: hand-written mixed-direction messages, labelled with the direction a reader
//!   expects (the matrix language's). Learnt from since round 14, as are the sets of
//!   `intent_blind.rs` that may be studied; the measure of the model is that file's sealed set.
//! - [`training_set`]: generated code-switched sentences: a matrix-language template with an
//!   embedded word, brand, phrase, number or link of the other direction, at the start, middle
//!   or end, and a random conversation prior.
//! - `train_intent_model` (ignored): fits the logistic model and prints `MODEL`.
//! - `intent_model_beats_baselines`: accuracy on [`LABELLED`] against UAX #9 (first strong
//!   letter) and the 40 % word-ratio rule.

use crate::bidi_intent::{
    FEATURES, Features, MODEL, Model, first_strong_baseline, mixed_evidence, mixed_features, paragraph_intent_with, word_ratio_baseline,
};

/// (message, right to left?)
pub const LABELLED: &[(&str, bool)] = &[
    // Right-to-left messages that start with an English word, brand or greeting.
    ("Hey حبيبي كيف حالك؟", true),
    ("OK يلا نروح", true),
    ("Zoom ב-10, אל תאחרו", true),
    ("iPhone שלי נפל לי במים", true),
    ("WhatsApp مش شغال عندي اليوم", true),
    ("Netflix فيه مسلسل جديد حلو كثير", true),
    ("Google Drive مليان، لازم أمسح ملفات", true),
    ("PDF הקובץ לא נפתח לי", true),
    ("Windows עשה לי עדכון באמצע העבודה", true),
    ("Meeting בעוד חמש דקות בחדר הגדול", true),
    ("Sorry، ما شفت رسالتك", true),
    ("Bro وين صرت؟", true),
    ("LOL هذا أغرب شي شفته", true),
    ("BTW אני מאחר קצת", true),
    ("Deadline يوم الخميس الساعة 5", true),
    ("Hushpeer هو أفضل تطبيق للمراسلة", true),
    ("AI راح يغير كل شي", true),
    ("Excel של הדוח מוכן, שלחתי לך", true),
    ("Happy birthday يا حبيبي، كل عام وأنت بخير", true),
    ("Thanks! תודה רבה על הכל", true),
    ("Instagram تبعك صار حلو", true),
    ("Python זה השפה הכי טובה ללמוד", true),
    ("Mac مالي بطيء كثير", true),
    ("Amazon دیر کرد و بسته هنوز نرسیده", true),
    ("Uber تو راه است", true),
    ("Wifi کام نہیں کر رہا", true),
    ("Okay، باشه فردا می‌بینمت", true),
    ("Gym אחרי העבודה?", true),
    ("YouTube لازم تشوف هالفيديو", true),
    ("Spotify שלי מלא שירים בעברית", true),
    // Right-to-left messages with English in the middle or at the end.
    ("شغل الـ API على Windows ما اشتغل", true),
    ("عندي meeting مع الفريق بكرة", true),
    ("אני ב-Zoom עכשיו, אחזור אליך", true),
    ("ה-deadline הוא מחר בבוקר", true),
    ("أرسلت لك الـ link على الإيميل", true),
    ("צריך לעשות update לאפליקציה", true),
    ("هل جربت الـ feature الجديدة؟", true),
    ("תשלח לי את ה-file בבקשה", true),
    ("اشتريت laptop جديد من Amazon", true),
    ("יש לי call עם הלקוח ב-3", true),
    ("الـ project خلص أخيرا", true),
    ("בוא נעשה brainstorming על זה", true),
    ("قلت له Hello, how are you ثم ذهب", true),
    ("شفت فيلم Avengers امبارح", true),
    ("דיברתי עם John והוא אמר שזה בסדר", true),
    ("من فضلك ابعت الـ password", true),
    ("الاجتماع على Google Meet الساعة 10:30", true),
    ("הסיסמה ל-wifi היא hushpeer2026", true),
    ("این feature خیلی خوبه", true),
    ("یہ app بہت اچھا ہے", true),
    // Left-to-right messages that start with an Arabic or Hebrew word or name.
    ("محمد said he'll be late", false),
    ("שלום everyone, the meeting is at 10", false),
    ("يلا let's go, we're late", false),
    ("مبروك on the new job, you deserve it", false),
    ("סבבה, I'll send it tonight", false),
    ("حبيبي you are the best", false),
    ("נועה is coming with us to the party", false),
    ("إن شاء الله we will win the game", false),
    ("מזל טוב on your wedding!", false),
    ("أحمد and I are going to the mall", false),
    ("יאללה let's start the meeting", false),
    ("سلام! How was your trip to Dubai?", false),
    ("תודה for the help yesterday", false),
    ("خلاص I'm done with this project", false),
    ("אחי you have to see this", false),
    ("يا جماعة the food is ready", false),
    ("حبيبتي I miss you so much", false),
    ("בסדר, we can meet at 5", false),
    ("ماشي، see you tomorrow", false),
    ("صباح الخير everyone, have a nice day", false),
    ("שבת שלום to all my friends", false),
    // Left-to-right messages with Arabic or Hebrew in the middle or at the end.
    ("I love the movie حبيبي", false),
    ("He said مرحبا بكم to everyone", false),
    ("The word for peace is שלום in Hebrew", false),
    ("We ordered شاورما and falafel", false),
    ("My grandma always says יהיה בסדר", false),
    ("Happy Eid! عيد مبارك to all of you", false),
    ("Can you send me the file? شكرا", false),
    ("That was amazing, ממש מדהים", false),
    ("Let's meet at the café near الجامعة", false),
    ("The restaurant is called בית קפה in Tel Aviv", false),
    ("Good morning يا جماعة، كيف الحال؟", true),
    // Numbers, links and mentions around one language.
    ("10:30 الاجتماع", true),
    ("https://hushpeer.app شوف هذا", true),
    ("@נועה תבדקי את זה", true),
    ("#Hushpeer is trending", false),
];

const AR_TEMPLATES: &[&str] = &[
    "{} مش شغال عندي اليوم",
    "عندي {} مع الفريق بكرة",
    "أرسلت لك {} على الإيميل",
    "هل جربت {} الجديد؟",
    "اشتريت {} جديد امبارح",
    "{} راح يغير كل شي",
    "لازم نخلص {} قبل الخميس",
    "شو رأيك في {}؟",
    "الحين أنا في {} ورح أتأخر شوي",
    "ما عرفت أستخدم {} أبدا",
    "وين حطيت {} تبعي؟",
    "خلينا نحكي عن {} بعد الغدا",
    "{}، كيف حالك اليوم؟",
    "هذا {} أحسن من اللي قبله",
    "صديقي قال إن {} ممتاز",
    "{} يا شباب",
    "شكرا على {}",
];

const HE_TEMPLATES: &[&str] = &[
    "{} לא עובד לי היום",
    "יש לי {} עם הצוות מחר",
    "שלחתי לך את {} במייל",
    "ניסית את {} החדש?",
    "קניתי {} חדש אתמול",
    "{} ישנה את הכל",
    "צריך לסיים את {} לפני חמישי",
    "מה דעתך על {}?",
    "אני עכשיו ב-{} ואאחר קצת",
    "לא הצלחתי להשתמש ב-{} בכלל",
    "איפה שמת את {} שלי?",
    "בוא נדבר על {} אחרי הצהריים",
    "{}, מה שלומך היום?",
    "ה-{} הזה יותר טוב מהקודם",
    "חבר שלי אמר ש-{} מעולה",
    "{} חברים",
    "תודה על {}",
];

const FA_TEMPLATES: &[&str] = &[
    "{} امروز کار نمی‌کند",
    "فردا با تیم {} داریم",
    "{} را برایت فرستادم",
    "این {} خیلی خوبه",
    "من الان توی {} هستم",
    "{} واقعا عالی بود",
];

const EN_TEMPLATES: &[&str] = &[
    "{} said he'll be late",
    "{}, I'll send it tonight",
    "We're having {} for dinner tonight",
    "My friend {} is coming with us",
    "{} let's go, we're late",
    "I love the song {} so much",
    "Can you ask {} about the meeting?",
    "{} on the new job, you deserve it",
    "The word for thanks is {} in our language",
    "See you tomorrow {}",
    "{} you are the best",
    "I'm meeting {} at the café at 5",
    "Did you try the {} place downtown?",
    "{}! How was your trip?",
    "My grandma always says {}",
    "{}, on se voit demain",
    "Mi amigo {} viene con nosotros",
];

const LTR_FILLERS: &[&str] = &[
    "Zoom", "iPhone", "WhatsApp", "Windows", "Netflix", "Google Drive", "API", "PDF",
    "meeting", "deadline", "update", "feature", "laptop", "link", "password", "project", "file",
    "call", "OK", "Sorry", "Bro", "LOL", "BTW", "Hushpeer", "the new app", "Excel", "Python",
    "YouTube", "Spotify", "Uber", "wifi", "brainstorming", "Happy birthday", "Thanks",
    "good morning", "no problem", "by the way", "https://hushpeer.app", "10:30",
    "test@mail.com", "@john", "v2.0", "Google Meet", "Instagram", "the report", "Amazon",
];

const RTL_FILLERS: &[&str] = &[
    "محمد", "حبيبي", "يلا", "مبروك", "إن شاء الله", "شكرا", "سلام", "شاورما", "أحمد",
    "يا جماعة", "שלום", "סבבה", "יאללה", "מזל טוב", "נועה", "תודה", "אחי", "בסדר",
    "יהיה בסדר", "ماشي", "خلاص", "مرحبا", "צהריים טובים", "فاطمة", "دانيال",
];

/// Deterministic pseudo-random numbers (xorshift).
pub(crate) struct Rng(pub(crate) u64);

impl Rng {
    pub(crate) fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }
    pub(crate) fn pick<'a>(&mut self, xs: &[&'a str]) -> &'a str {
        xs[(self.next() % xs.len() as u64) as usize]
    }
}

/// Generated code-switched sentences with their matrix direction and a conversation prior.
///
/// Both directions get the same number of samples. The prior agrees with the label 60 % of the
/// time, is neutral 25 % and disagrees 15 % (people mostly write in the chat's language, but
/// not always), so the model learns to use it as a tie-breaker only.
pub fn training_set() -> Vec<(String, bool, f32)> {
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut out = Vec::new();
    for (templates, rtl, fillers, per_template) in [
        (AR_TEMPLATES, true, LTR_FILLERS, 20),
        (HE_TEMPLATES, true, LTR_FILLERS, 20),
        (FA_TEMPLATES, true, LTR_FILLERS, 20),
        (EN_TEMPLATES, false, RTL_FILLERS, 60),
    ] {
        for template in templates {
            for _ in 0..per_template {
                let filler = rng.pick(fillers);
                let text = template.replacen("{}", filler, 1);
                let sign = if rtl { 1.0 } else { -1.0 };
                let magnitude = [0.3, 0.45, 0.6][(rng.next() % 3) as usize];
                let prior = match rng.next() % 20 {
                    0..=11 => sign * magnitude,
                    12..=16 => 0.0,
                    _ => -sign * magnitude,
                };
                out.push((text, rtl, prior));
            }
        }
    }
    out
}

fn accuracy(f: impl Fn(&str) -> bool) -> f32 {
    let right = LABELLED.iter().filter(|(t, rtl)| f(t) == *rtl).count();
    right as f32 / LABELLED.len() as f32
}

// Hand-authored evaluation only. The label describes the sentence containing the
// quotation. The final four cases exercise drafts and text with no outer sentence.
#[test]
fn quoted_speech_and_typing_prefixes() {
    let cases = [
        ("הוא כתב «the last train has already left»", true),
        ("وصلني “please check if the room is open”", true),
        ("«we have to change the date» היא אמרה", true),
        ("“are you on the way home” كانت رسالته", true),
        ("שמעת “the lights are on in the hall”?", true),
        ("كتب «the green key is in the lock» اليوم", true),
        ("She replied «אני כבר עומדת ליד הכניסה לתחנה»", false),
        ("Read “هل من الممكن أن نصل إلى هناك”", false),
        ("«אנחנו כבר בדרך אל הבית החדש» sounded familiar", false),
        ("“لا أستطيع أن أجد هذا المكان” means what?", false),
        ("Transcribe «יש לי הרבה זמן עד הערב» please", false),
        ("He muttered “لا أعرف أين ذهب الجميع” twice", false),
        ("היא שאלה “do we have enough time to", true),
        ("They wrote «יש עוד כמה דקות עד סוף", false),
        ("«هل يمكنك أن تصل قبل الغروب؟»", true),
        ("“the room is already open”", false),
    ];
    let correct = cases
        .iter()
        .filter(|(t, rtl)| paragraph_intent_with(&MODEL, t, 0.0).rtl == *rtl)
        .count();
    println!("Quoted-speech challenge: {correct}/{}", cases.len());
    assert_eq!(correct, cases.len());
}

#[test]
fn intent_model_beats_baselines() {
    let model = accuracy(|t| paragraph_intent_with(&MODEL, t, 0.0).rtl);
    let first = accuracy(first_strong_baseline);
    let ratio = accuracy(word_ratio_baseline);
    println!(
        "{} labelled messages: intent model {:.1} %, first strong letter (UAX #9) {:.1} %, \
         40 % word ratio {:.1} %",
        LABELLED.len(),
        model * 100.0,
        first * 100.0,
        ratio * 100.0
    );
    for (t, rtl) in LABELLED {
        let p = paragraph_intent_with(&MODEL, t, 0.0);
        if p.rtl != *rtl {
            println!("  miss: {t:?} expected rtl={rtl} p_rtl={:.2}", p.p_rtl);
        }
    }
    assert!(model >= 0.95, "model accuracy {model}");
    assert!(model > first && model > ratio);
}

/// Messages around quoted speech, straight and curly quotes and guillemets, from sentences and
/// quotations that the quoted-speech evaluation does not contain.
fn quoted_messages() -> Vec<(String, bool, f32)> {
    let mut out = Vec::new();
    for (rtl, frames, bodies) in [
        (
            true,
            &["אמרו {}", "{} כך כתוב", "قالت لي {}", "تقول {} الآن", "הודעה מ Dana {}", "أرسل Sam لي {}"][..],
            &[
                "this is the end of the road",
                "we need to get back now",
                "I can do it if you want",
                "the appointment starts at six",
            ][..],
        ),
        (
            false,
            &["Remember {}", "{} was his answer", "Whisper {}", "It says {} here", "Ask רון about {}", "I heard علي repeat {}"][..],
            &["מה יש לעשות אם זה כבר נסגר", "لم أكن أعرف أن هذا صحيح", "הם באו אלינו ממש בזמן", "كان من المفترض أن نعود معا"][..],
        ),
    ] {
        for frame in frames {
            for body in bodies {
                for (open, close) in [("“", "”"), ("«", "»"), ("\"", "\"")] {
                    for prior in [-0.6, 0.0, 0.6] {
                        out.push((frame.replace("{}", &format!("{open}{body}{close}")), rtl, prior));
                    }
                }
            }
        }
    }
    out
}

/// Where [`Features::prior`] and [`Features::quiet_prior`] are in [`Features::as_array`].
const PRIORS: [usize; 2] = [9, 21];

/// Where [`Features::reader`] is.
const READER: usize = 23;
/// How much its score counts in a finished message and in one being written. Chosen on messages
/// neither the reader nor the evidence had learnt from (`docs/ui/bidi-intent.md`, section 1,
/// rounds 18 to 20): more in a finished one reads more of them right; more in one being written
/// only turns the line more often.
const READER_WEIGHTS: [f32; 2] = [2.0 * crate::bidi_intent::READER_SURE, 0.9 * crate::bidi_intent::READER_SURE];

/// How much the conversation counts, at most ([`crate::bidi_intent::prior_of_messages`]). It cannot
/// be learnt here: the training messages stand alone. More of it (0.7 in round 20) reads more right
/// in a chat of the message's own language and more wrong in one of the other; with this much the
/// other chat costs about what it did in round 19 (`docs/ui/bidi-intent.md`, section 1, round 21).
const CHAT_WEIGHT: f32 = 0.45;

/// A training message: its evidence, its direction (1 for right to left) and its weight.
type Sample = ([f32; FEATURES], f32, f64);

fn sample(features: Features, rtl: bool, weight: f64) -> Sample {
    // The reader has learnt from these messages already; what it says of them proves nothing.
    let features = Features { reader: 0.0, ..features };
    (features.as_array(), f32::from(u8::from(rtl)), weight)
}

/// Newton's method on the logistic loss with an L2 penalty (convex: one optimum).
fn fit(data: &[Sample], l2: f64) -> Model {
    const N: usize = FEATURES + 1;
    let l2 = l2 * data.iter().map(|x| x.2).sum::<f64>();
    let mut w = [0.0f64; N];
    for _ in 0..20 {
        let mut g = [0.0f64; N];
        let mut h = [[0.0f64; N]; N];
        for (x, y, weight) in data {
            let row: [f64; N] = std::array::from_fn(|k| if k == FEATURES { 1.0 } else { f64::from(x[k]) });
            let p = 1.0 / (1.0 + (-row.iter().zip(&w).map(|(a, b)| a * b).sum::<f64>()).exp());
            for i in 0..N {
                g[i] += weight * (p - f64::from(*y)) * row[i];
                for j in 0..N {
                    h[i][j] += weight * p * (1.0 - p) * row[i] * row[j];
                }
            }
        }
        for i in 0..N {
            // The bias is not penalised.
            let penalty = if i == FEATURES { 1e-6 } else { l2 };
            g[i] += penalty * w[i];
            h[i][i] += penalty;
        }
        // Solve h · step = g by elimination.
        for i in 0..N {
            for j in i + 1..N {
                let f = h[j][i] / h[i][i];
                for k in i..N {
                    h[j][k] -= f * h[i][k];
                }
                g[j] -= f * g[i];
            }
        }
        for i in (0..N).rev() {
            let known: f64 = (i + 1..N).map(|k| h[i][k] * g[k]).sum();
            g[i] = (g[i] - known) / h[i][i];
            w[i] -= g[i];
        }
    }
    Model { bias: w[FEATURES] as f32, weights: std::array::from_fn(|k| w[k] as f32) }
}

/// The beginnings of `text` as someone writes it: up to the middle of each word, its end, and the
/// space after it.
fn beginnings(text: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    for word in text.split_inclusive(' ') {
        let middle = word.char_indices().map(|(i, _)| i).nth(word.chars().count() / 2).unwrap_or(0);
        out.extend([middle, word.trim_end().len(), word.len()].into_iter().filter_map(|n| text.get(..start + n)));
        start += word.len();
    }
    out
}

/// [`sample`]s of the beginnings of a message, which together weigh `weight`. The conversation
/// is left out: half a sentence says little, so a model told what the chat is written in would
/// learn to go by that, and hold "Sara and Omar جايين معنا" left to right in an English chat.
fn begun(text: &str, rtl: bool, _prior: f32, weight: f64) -> Vec<Sample> {
    let mut all: Vec<Sample> = beginnings(text).into_iter().filter_map(|t| mixed_evidence(t, 0.0))
        .map(|ev| sample(ev.so_far, rtl, 1.0)).collect();
    let share = weight / all.len().max(1) as f64;
    all.iter_mut().for_each(|s| s.2 = share);
    all
}

/// Prints [`MODEL`] and [`WRITING`]. They learn from generated messages and, each weighing as much
/// as forty of those, from the hand-written ones that may be studied: a model trained on
/// generated messages alone learnt how the generator opens a sentence, and read messages by
/// someone else worse than counting words does (88 against 96 of 100). How well they read
/// messages they have not learnt from is measured by leaving out one tenth of the hand-written
/// ones at a time, and by `intent_blind::SEALED`.
#[test]
#[ignore]
fn train_intent_model() {
    use crate::bidi_intent::{paragraph_intent_by, settled_direction, strong_direction};
    const HAND_WEIGHT: f64 = 40.0;
    const OTHERS: f64 = 14000.0;
    // The finished reading is made this much less sure of itself, which changes none of its
    // decisions, so that a person's corrections (`bidi_learn.rs`) still reach it.
    const SURE: f32 = 0.27;
    // Penalties on large weights. With a weaker one the finished reading is so sure of itself that
    // a person's corrections no longer reach it; with a stronger one they carry it too far.
    const FINISHED_L2: f64 = 0.0005;
    const WRITING_L2: f64 = 0.0003;
    let generated = generated_messages();
    let sets = studied_sets();
    let hand: Vec<(&str, &str, bool)> = sets
        .iter()
        .flat_map(|(name, set)| set.iter().map(move |(t, rtl)| (*name, *t, *rtl)))
        .filter(|(_, t, _)| mixed_features(t, 0.0).is_some())
        .collect();
    // The conversation is of one language, as most are, and wrong about the message often enough
    // to be a hint only: at 15 % wrong the model followed the chat against a clear sentence.
    let priors = |rtl: bool| {
        let agrees = if rtl { 0.9 } else { -0.9 };
        [(agrees, 0.45), (0.0, 0.25), (-agrees, 0.3)]
    };
    let whole = |t: &str, rtl: bool, prior: f32, weight: f64| {
        // Mixed-direction messages only: uniform text never reaches the model.
        mixed_features(t, prior).map(|f| sample(f, rtl, weight)).into_iter().collect::<Vec<_>>()
    };
    // The two models, learnt from all but the hand-written messages of one tenth.
    let samples = |of: &dyn Fn(&str, bool, f32, f64) -> Vec<Sample>| {
        let shared: Vec<Sample> = generated.iter().flat_map(|(t, rtl, prior)| of(t, *rtl, *prior, 1.0)).collect();
        let own: Vec<Vec<Sample>> = hand
            .iter()
            .map(|&(_, t, rtl)| priors(rtl).into_iter().flat_map(|(p, share)| of(t, rtl, p, HAND_WEIGHT * share)).collect())
            .collect();
        (shared, own)
    };
    let (mut finished, mut writing) = (samples(&whole), samples(&begun));
    // Text of others (`score_texts_of_others`): every set and direction weighs the same, all of it
    // together as much as `OTHERS` generated messages.
    if let Ok(path) = std::env::var("HUSHPEER_TRAIN") {
        let texts = std::fs::read_to_string(path).unwrap();
        let mut sets: std::collections::BTreeMap<(bool, &str), Vec<&str>> = Default::default();
        for line in texts.lines() {
            let mut parts = line.splitn(3, '\t');
            let (Some(set), Some(rtl), Some(text)) = (parts.next(), parts.next(), parts.next()) else { continue };
            if mixed_features(text, 0.0).is_some() {
                sets.entry((rtl == "1", set)).or_default().push(text);
            }
        }
        for (&(rtl, set), texts) in &sets {
            let weight = OTHERS / 2.0 / sets.keys().filter(|(r, _)| *r == rtl).count() as f64;
            for (out, of, most) in [
                (&mut finished.0, &whole as &dyn Fn(&str, bool, f32, f64) -> Vec<Sample>, 700),
                (&mut writing.0, &begun, 250),
            ] {
                let step = texts.len().div_ceil(most);
                let texts: Vec<&&str> = texts.iter().step_by(step).collect();
                let each = weight / texts.len() as f64;
                out.extend(texts.iter().flat_map(|t| priors(rtl).into_iter().flat_map(|(p, share)| of(t, rtl, p, each * share))));
            }
            println!("learnt from {set}: {} messages", texts.len());
        }
    }
    let without = |(shared, own): &(Vec<Sample>, Vec<Vec<Sample>>), tenth: Option<usize>, l2: f64| {
        let mut data = shared.clone();
        data.extend(own.iter().enumerate().filter(|(k, _)| Some(k % 10) != tenth).flat_map(|(_, s)| s));
        fit(&data, l2)
    };

    let both = |tenth: Option<usize>| {
        let mut m = without(&finished, tenth, FINISHED_L2);
        m.bias *= SURE;
        m.weights[READER] = READER_WEIGHTS[0];
        m.weights.iter_mut().for_each(|w| *w *= SURE);
        m.weights[PRIORS[0]] = CHAT_WEIGHT;
        let mut w = without(&writing, tenth, WRITING_L2);
        // The conversation counts for as much as in a finished message.
        PRIORS.iter().for_each(|&i| w.weights[i] = m.weights[i]);
        w.weights[READER] = READER_WEIGHTS[1];
        (m, w)
    };

    let mut misses: Vec<(&str, &str)> = Vec::new();
    // Written letter by letter, as the composer shows it, in a chat written in the message's own
    // language, in one that says nothing, and in one of the other language: where the message
    // ends, and the turns it did not need.
    let mut typed = [("its own", 1.0f32, [0usize; 3]), ("no", 0.0, [0; 3]), ("the other", -1.0, [0; 3])];
    let left_out: Vec<(Model, Model)> = std::thread::scope(|scope| {
        let both = &both;
        let fits = Vec::from_iter((0..10).map(|tenth| scope.spawn(move || both(Some(tenth)))));
        fits.into_iter().map(|fit| fit.join().unwrap()).collect()
    });
    for (tenth, (m, w)) in left_out.into_iter().enumerate() {
        for (_, &(name, text, rtl)) in hand.iter().enumerate().filter(|(k, _)| k % 10 == tenth) {
            if paragraph_intent_by(&m, &w, text, 0.0).rtl != rtl {
                misses.push((name, text));
            }
            for (_, chat, [ends, turns, turning]) in &mut typed {
                let prior = if rtl { *chat } else { -*chat };
                let mut shown = None;
                let mut turned = 0usize;
                for (i, c) in text.char_indices() {
                    let state = &text[..i + c.len_utf8()];
                    let read = |text: &str| paragraph_intent_by(&m, &w, text, prior);
                    let now = settled_direction(shown, state, &read(state), read);
                    turned += usize::from(shown.is_some_and(|s| s != now));
                    shown = Some(now);
                }
                let opened = text.chars().find_map(strong_direction);
                let needless = turned.saturating_sub(usize::from(opened != Some(rtl)));
                *ends += usize::from(shown == Some(rtl));
                *turns += needless;
                *turning += usize::from(needless > 0);
            }
        }
    }
    println!("left out one tenth at a time: {}/{} right, misses {misses:?}", hand.len() - misses.len(), hand.len());
    for (chat, _, [ends, turns, turning]) in typed {
        println!("typed in a chat of {chat} language: {ends}/{} end right, {turns} needless turns in {turning} lines", hand.len());
    }
    let (m, w) = both(None);
    for (name, set) in sets {
        let right = set.iter().filter(|(t, rtl)| paragraph_intent_by(&m, &w, t, 0.0).rtl == *rtl).count();
        println!("{name}, learnt from: {right}/{}", set.len());
    }
    if let Ok(path) = std::env::var("HUSHPEER_TEXTS") {
        score_others(&m, &w, &path);
    }
    for (name, m) in [("MODEL", m), ("WRITING", w)] {
        println!(
            "pub const {name}: Model = Model {{\n    bias: {:.3},\n    weights: [{}],\n}};",
            m.bias,
            m.weights.iter().map(|w| format!("{w:.3}")).collect::<Vec<_>>().join(", ")
        );
    }
}

/// The generated messages both trainers learn from.
fn generated_messages() -> Vec<(String, bool, f32)> {
    training_set()
        .into_iter()
        .chain(crate::intent_training::messages(6000, 0x5EED_2026))
        .chain(quoted_messages())
        .collect()
}

/// The hand-written messages that may be learnt from.
fn studied_sets() -> [(&'static str, &'static [(&'static str, bool)]); 7] {
    use crate::intent_blind::{DEVELOPMENT, DEVELOPMENT_14, ROUND_13, ROUND_17, ROUND_18, ROUND_18_CHOICE};
    [
        ("labelled", LABELLED),
        ("development", DEVELOPMENT),
        ("round 13", ROUND_13),
        ("round 14", DEVELOPMENT_14),
        ("round 17", ROUND_17),
        ("round 18", ROUND_18),
        ("round 18, choice", ROUND_18_CHOICE),
    ]
}

/// Writes the messages of this crate that the word reader learns from (`tools/bidi-reader`) to
/// the file named by `HUSHPEER_OWN`, in the form of [`score_texts_of_others`].
#[test]
#[ignore]
fn write_reader_texts() {
    let hand = studied_sets().into_iter().flat_map(|(_, set)| set).map(|(t, rtl)| ("hand", (*t).to_string(), *rtl));
    let generated = generated_messages().into_iter().map(|(t, rtl, _)| ("gen", t, rtl));
    let lines = hand.chain(generated).filter(|(_, t, _)| mixed_features(t, 0.0).is_some());
    let text: String = lines.map(|(set, t, rtl)| format!("{set}\t{}\t{t}\n", u8::from(rtl))).collect();
    std::fs::write(std::env::var("HUSHPEER_OWN").expect("HUSHPEER_OWN"), text).unwrap();
}

/// Scores the shared model on text that other people wrote, which is not kept here: a file named
/// by `HUSHPEER_TEXTS` with one message a line, `set<TAB>1 or 0<TAB>text` (1: right to left).
/// `HUSHPEER_MISSES=1` prints what is read wrong with no conversation; leave it out for a set
/// that is only to be scored.
#[test]
#[ignore]
fn score_texts_of_others() {
    score_others(&MODEL, &crate::bidi_intent::WRITING, &std::env::var("HUSHPEER_TEXTS").expect("HUSHPEER_TEXTS"));
}

fn score_others(model: &Model, writing: &Model, path: &str) {
    use crate::bidi_intent::{paragraph_intent_by, settled_direction};
    let texts = std::fs::read_to_string(path).unwrap();
    let show = std::env::var("HUSHPEER_MISSES").is_ok();
    // All, counting words, then read in no chat, in one of its language and in one of the other,
    // then as typed word by word in no chat.
    let mut sets: std::collections::BTreeMap<&str, [usize; 6]> = Default::default();
    for line in texts.lines() {
        let mut parts = line.splitn(3, '\t');
        let (Some(set), Some(rtl), Some(text)) = (parts.next(), parts.next(), parts.next()) else { continue };
        let rtl = rtl == "1";
        if mixed_features(text, 0.0).is_none() {
            continue;
        }
        let intent = |text: &str, prior: f32| paragraph_intent_by(model, writing, text, prior);
        let own = if rtl { 1.0 } else { -1.0 };
        let read = |prior: f32| intent(text, prior).rtl == rtl;
        let mut shown = None;
        for end in text.char_indices().filter(|(_, c)| *c == ' ').map(|(i, _)| i).chain([text.len()]) {
            let state = &text[..end];
            let read = |text: &str| intent(text, 0.0);
            shown = Some(settled_direction(shown, state, &read(state), read));
        }
        let right = [true, word_ratio_baseline(text) == rtl, read(0.0), read(own), read(-own), shown == Some(rtl)];
        let counts = sets.entry(set).or_default();
        counts.iter_mut().zip(right).for_each(|(n, right)| *n += usize::from(right));
        if show && !right[2] {
            println!("MISS {set}: {text}");
        }
    }
    println!("{:<12}{:>8}{:>12}{:>10}{:>10}{:>12}{:>8}", "set", "all", "word count", "no chat", "own chat", "other chat", "typed");
    let total = sets.values().fold([0; 6], |a, b| std::array::from_fn(|i| a[i] + b[i]));
    for (set, [all, ratio, none, own, other, typed]) in sets.into_iter().chain([("TOTAL", total)]) {
        println!("{set:<12}{all:>8}{ratio:>12}{none:>10}{own:>10}{other:>12}{typed:>8}");
    }
}
