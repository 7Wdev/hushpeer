//! Training and evaluation data for the direction model of [`crate::bidi_intent`].
//!
//! - [`LABELLED`]: hand-written mixed-direction messages, labelled with the direction a reader
//!   expects (the matrix language's). Used only for evaluation, never for training.
//! - [`training_set`]: generated code-switched sentences: a matrix-language template with an
//!   embedded word, brand, phrase, number or link of the other direction, at the start, middle
//!   or end, and a random conversation prior.
//! - `train_intent_model` (ignored): fits the logistic model and prints `MODEL`.
//! - `intent_model_beats_baselines`: accuracy on [`LABELLED`] against UAX #9 (first strong
//!   letter) and the 40 % word-ratio rule.

use crate::bidi_intent::{
    FEATURES, MODEL, Model, first_strong_baseline, mixed_features, paragraph_intent_with, word_ratio_baseline,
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

#[test]
#[ignore]
fn train_intent_model() {
    // Mixed-direction samples only: uniform text never reaches the model.
    let mut messages = training_set();
    messages.extend(crate::intent_training::messages(6000, 0x5EED_2026));
    messages.extend(quoted_messages());
    let vectors = |messages: &[(String, bool, f32)]| -> Vec<([f32; FEATURES], f32)> {
        messages
            .iter()
            .filter_map(|(text, rtl, prior)| mixed_features(text, *prior).map(|f| (f.as_array(), f32::from(u8::from(*rtl)))))
            .collect()
    };
    let data = vectors(&messages);
    // Newton's method on the logistic loss with an L2 penalty (convex: one optimum).
    let l2 = 0.003 * data.len() as f64;
    const N: usize = FEATURES + 1;
    let mut w = [0.0f64; N];
    for _ in 0..30 {
        let mut g = [0.0f64; N];
        let mut h = [[0.0f64; N]; N];
        for (x, y) in &data {
            let row: [f64; N] = std::array::from_fn(|k| if k == FEATURES { 1.0 } else { f64::from(x[k]) });
            let p = 1.0 / (1.0 + (-row.iter().zip(&w).map(|(a, b)| a * b).sum::<f64>()).exp());
            for i in 0..N {
                g[i] += (p - f64::from(*y)) * row[i];
                for j in 0..N {
                    h[i][j] += p * (1.0 - p) * row[i] * row[j];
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
    let m = Model { bias: w[FEATURES] as f32, weights: std::array::from_fn(|k| w[k] as f32) };
    let fits = |data: &[([f32; FEATURES], f32)]| {
        let right = data
            .iter()
            .filter(|(x, y)| (m.bias + m.weights.iter().zip(x).map(|(w, v)| w * v).sum::<f32>() >= 0.0) == (*y > 0.5))
            .count();
        100.0 * right as f32 / data.len() as f32
    };
    println!("{} mixed training messages, {:.1} % right", data.len(), fits(&data));
    // The same parts, put together differently.
    println!("newly generated messages: {:.1} % right", fits(&vectors(&crate::intent_training::messages(4000, 77))));
    println!(
        "pub const MODEL: Model = Model {{\n    bias: {:.3},\n    weights: [{}],\n}};",
        m.bias,
        m.weights.iter().map(|w| format!("{w:.3}")).collect::<Vec<_>>().join(", ")
    );
    for (name, set) in [("labelled", LABELLED), ("development", crate::intent_blind::DEVELOPMENT)] {
        let miss: Vec<&str> =
            set.iter().filter(|(t, rtl)| paragraph_intent_with(&m, t, 0.0).rtl != *rtl).map(|x| x.0).collect();
        println!("{name}: {}/{}, misses {miss:?}", set.len() - miss.len(), set.len());
    }
}
