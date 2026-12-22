//! Training data for the direction model of [`crate::bidi_intent`]: code-switched messages put
//! together from clauses and phrases of both kinds of language, the way people mix them.
//!
//! In a right-to-left message the foreign part is an opening ("by the way ..."), a noun phrase
//! in a slot, a subject ("the new phone ..."), or quoted speech; in a left-to-right message the
//! right-to-left part is a greeting or blessing, a name, a dish, a place, or a saying. The parts
//! were written for training only; none of the evaluation messages is among them.

use crate::intent_corpus::Rng;

/// Right-to-left clauses that stand on their own (after an opening or a foreign subject).
const RTL_CLAUSES: &[&str] = &[
    "ما عندي وقت اليوم", "لازم نخلص بسرعة", "كان أحلى يوم بحياتي", "تعال عندنا المسا", "شو صار معك",
    "بدي أنام", "طلعنا من البيت متأخرين", "مش قادر أركز", "وصلت قبل ساعة", "خربت مرة ثانية",
    "السوق زحمة كثير", "ما رد علي أحد", "إحنا بالطريق", "رجعوا امبارح", "جربها وخبرني",
    "وش رايك نروح البحر", "أبغى أغير الموعد", "ما فهمت شي", "الجو حار", "خلصت من زمان",
    "عايز أشتري واحد زيه", "إنت فين دلوقتي", "مفيش مشكلة خالص", "هنتقابل قدام السينما", "بحبك أوي",
    "راح أكون موجود", "شلونك شخبارك", "اني بالبيت هسه", "ماكو داعي تجي", "نشوفكم على خير",
    "كنت باغي نهضر معاك", "واش كاين شي جديد", "حنا غادين دابا", "ما بغاش يخدم", "راني عيان بزاف",
    "חזרתי הביתה מאוחר", "אין לי כוח לזה", "מתי אתם מגיעים", "זה לא עובד בכלל", "נדבר על זה מחר",
    "היה ממש כיף", "הם כבר יצאו", "צריך לקנות חלב", "תזכיר לי אחר כך", "שכחתי את המפתחות",
    "איחרתי לאוטובוס", "הילדים ישנים", "בוא לפה רגע", "מה קורה איתך", "עבר הרבה זמן",
    "من خونه نیستم", "خیلی خسته شدم", "کی می‌رسی", "هنوز تموم نشده", "فردا حرف می‌زنیم",
    "حالم خوب نیست", "دلم برات تنگ شده", "بیا بریم بیرون",
    "میں گھر پر ہوں", "تم کہاں ہو", "کل ملتے ہیں", "مجھے نہیں معلوم", "بہت مزہ آیا", "کام ختم ہو گیا",
];

/// Right-to-left sentences with one place for a foreign phrase.
const RTL_SLOTS: &[&str] = &[
    "حملت {} على الجوال", "نسيت {} في السيارة", "عندنا {} الأسبوع الجاي", "شفت {} الجديد؟", "وين أحط {}؟",
    "طلبت {} من النت", "صلحوا {} أخيرا", "ما يشتغل معي {} أبدا", "أخوي يبي {}", "كم سعر {} عندكم",
    "بدنا نعمل {} للكل", "هاد {} تبع أختي", "ضيعت {} تبعي", "احكيلي عن {}", "المدير طلب {} ضروري",
    "فين {} بتاعي", "عايزين {} قبل الجمعة", "شريت {} من المول", "دير {} وصافي", "عطيني {} عافاك",
    "חיכיתי ל {} שעה", "איבדתי את ה {} שלי", "יש {} חדש בשוק", "אפשר לקבל {}?", "סגרתי {} עם אבא",
    "הורדתי {} לטלפון", "המורה ביקש {} עד שני", "איפה ה {} של השולחן",
    "{} رو نصب کردم", "دنبال {} می‌گردم", "این {} مال کیه", "{} خراب شده دوباره",
    "مجھے {} چاہیے", "میرا {} گم ہو گیا", "یہ {} کتنے کا ہے",
];

/// Sentences that report speech: what follows is quoted in the other language.
const RTL_REPORTS: &[&str] = &[
    "رد علي", "كان مكتوب على الباب", "سألني", "صرخ", "أمي دايما تقول", "حكالي", "قالولي", "بعتلي رسالة",
    "הוא ענה לי", "היה כתוב שם", "היא שאלה", "صداش اومد گفت", "اس نے کہا",
];

const LTR_OPENINGS: &[&str] = &[
    "hello", "Hi guys", "so", "well", "my friend", "listen", "oh no", "finally", "to be honest",
    "good night", "for real", "sure", "maybe", "no problem", "of course", "I hope", "I guess", "the problem",
    "one minute", "wait", "cool", "perfect", "exactly", "basically", "at least", "last night", "right now",
    "so sorry", "never mind", "good job", "salut", "voilà", "d'accord", "en fait", "ma chérie", "à demain",
    "hola", "amigo", "danke", "abi",
];

const LTR_SUBJECTS: &[&str] = &[
    "the new phone", "my laptop", "the bus", "Adam and Lina", "Tom", "the group chat", "FaceTime", "Samsung Galaxy",
    "the kids", "my brother", "the exam", "Toyota Corolla", "TikTok", "the teacher", "Barcelona", "the internet",
    "le prof", "la voiture", "iPad Air", "the second season", "eBay", "Outlook", "my phone number",
];

const LTR_PHRASES: &[&str] = &[
    "Bluetooth", "headphones", "phone case", "power bank", "gym membership", "team building", "Dropbox",
    "backup", "the old version", "customer service", "hard disk", "parking", "birthday cake", "job offer",
    "screen protector", "report for the boss", "AirDrop", "USB cable", "break", "part time", "credit card",
    "final exam", "group project", "black coffee", "road trip", "playlist", "dossier", "carte bancaire",
    "salon", "the blue one", "driver", "router", "Adobe Photoshop", "LinkedIn", "crash", "refund",
];

const LTR_SPEECH: &[&str] = &[
    "where have you been", "I'm on my way", "do not enter", "you can do it", "call me back", "good things take time",
    "who is this", "stop talking", "the shop is closed", "I love you", "get out of here", "nothing personal",
    "are you kidding me", "c'est la vie", "we are open today",
];

/// Left-to-right clauses that stand on their own (after a greeting or a name).
const LTR_CLAUSES: &[&str] = &[
    "how are you doing", "I can't find my keys", "where did you go", "we need to leave now", "it was so much fun",
    "I just got home", "the food was great", "call me when you're free", "don't forget the milk", "I'm so tired",
    "that's too expensive", "see you on Monday", "is anyone there", "I miss you", "I'm not sure about it",
    "thanks for coming", "what a day", "we did it", "get well soon", "I have a question", "stop it",
    "comment tu vas", "on arrive bientôt", "je suis fatigué", "qué tal todo", "wie geht es dir", "nasılsın bugün",
    "is on the phone", "wants to talk to you", "forgot his wallet again", "will pick us up", "sent me a message",
    "called this morning", "has a new job", "lives next door", "loves this song", "and I grew up together",
];

const LTR_SLOTS: &[&str] = &[
    "I bought some {} at the market", "We are going to {} tomorrow", "She keeps saying {} to everyone",
    "Do you know {} by any chance?", "My uncle lives near {}", "The song is called {}", "What is the meaning of {}?",
    "I asked {} to bring the chairs", "Have you ever tried {}?", "He writes {} on every wall", "They named the cat {}",
    "{} was my favourite show", "Say {} to your parents for me", "The taxi stopped at {}", "We had {} for lunch",
    "Tell {} I said hi", "I grew up in {}", "Look, {} is here", "Is {} open on Sunday?", "In class we learned the word {}",
    "On a mangé {} hier soir", "J'habite près de {}", "Me gusta mucho {}", "Ich wohne in {}", "Akşam {} yedik",
];

const RTL_GREETINGS: &[&str] = &[
    "السلام عليكم", "صباح النور", "مساء الخير", "أهلا وسهلا", "هلا", "الله يسلمك", "بسم الله", "ألف مبروك",
    "تصبح على خير", "رمضان كريم", "يا صديقي", "يا أمي", "يا شباب", "طيب", "تمام", "والله", "عفوا", "لا", "نعم",
    "היי", "בוקר טוב", "לילה טוב", "חג שמח", "תודה רבה", "אהלן", "נו", "די", "בטח", "סליחה",
    "سلام", "ممنون", "مرسی", "شکریہ", "جی", "الحمدلله",
];

const RTL_NAMES: &[&str] = &[
    "ياسمين", "علي", "حسن", "أبو علي", "مريم", "خالتي", "جدي", "يوسف", "دكتور سامي", "דוד", "מיכל", "סבתא",
    "רון", "יעל", "رضا", "مینا", "عائشہ", "كريم", "أم كلثوم", "فيروز",
];

const RTL_NOUNS: &[&str] = &[
    "ملوخية", "كنافة", "بابا غنوج", "سوق الخميس", "بيت لحم", "المدينة القديمة", "البحر الميت", "شارع الحمرا",
    "مسجد النور", "تبولة", "قهوة", "الجزائر", "على مهلك", "الصبر مفتاح الفرج", "كل شي تمام", "مش مشكلة",
    "חומוס", "ירושלים", "קפה הפוך", "חלה", "רחוב הרצל", "הכל לטובה", "שוק הכרמל", "לאט לאט",
    "قورمه سبزی", "تهران", "نوروز", "بریانی", "لاہور",
];

const RTL_SPEECH: &[&str] = &[
    "الوقت من ذهب", "لا تقلق كل شي بخير", "ممنوع الوقوف هنا", "وين كنت امبارح", "اللي فات مات", "ما في مستحيل",
    "אין כניסה", "אל תדאג יהיה טוב", "מה אתה רוצה ממני", "هر چه بادا باد",
];

const LTR_REPORTS: &[&str] = &[
    "He answered", "It was written on the door", "She asked me", "My dad always says", "They were shouting",
    "The message said", "She wrote", "Il a dit", "The title is", "Google translates it as",
];

const RTL_TAILS: &[&str] = &["وراح", "وسكت", "بصوت عالي", "وما فهمت شي", "ואז הלך", "ולא הבנתי", "و رفت"];
const LTR_TAILS: &[&str] = &["and left", "all day long", "twice", "when I was little", "but I didn't get it", "on the phone"];

fn sentence(rng: &mut Rng, rtl: bool) -> String {
    let kind = rng.next() % 100;
    let maybe = |rng: &mut Rng, percent: u64, s: &str| if rng.next() % 100 < percent { format!(" {s}") } else { String::new() };
    if rtl {
        let clause = rng.pick(RTL_CLAUSES);
        match kind {
            0..=24 => {
                let comma = if rng.next().is_multiple_of(3) { "،" } else { "" };
                format!("{}{comma} {clause}", rng.pick(LTR_OPENINGS))
            }
            25..=39 => format!("{} {clause}", rng.pick(LTR_SUBJECTS)),
            40..=69 => rng.pick(RTL_SLOTS).replace("{}", rng.pick(LTR_PHRASES)),
            70..=79 => {
                let one = rng.pick(RTL_SLOTS).replace("{}", rng.pick(LTR_PHRASES));
                let two = rng.pick(LTR_PHRASES);
                format!("{one} و{two} {clause}")
            }
            80..=92 => {
                let tail = rng.pick(RTL_TAILS);
                format!("{} {}{}", rng.pick(RTL_REPORTS), rng.pick(LTR_SPEECH), maybe(rng, 70, tail))
            }
            _ => format!("{clause} {}", rng.pick(LTR_OPENINGS)),
        }
    } else {
        let clause = rng.pick(LTR_CLAUSES);
        match kind {
            0..=24 => {
                let comma = if rng.next().is_multiple_of(3) { "," } else { "" };
                format!("{}{comma} {clause}", rng.pick(RTL_GREETINGS))
            }
            25..=39 => format!("{} {clause}", rng.pick(RTL_NAMES)),
            40..=64 => rng.pick(LTR_SLOTS).replace("{}", if rng.next().is_multiple_of(3) { rng.pick(RTL_NAMES) } else { rng.pick(RTL_NOUNS) }),
            65..=74 => {
                let one = rng.pick(LTR_SLOTS).replace("{}", rng.pick(RTL_NOUNS));
                format!("{one} {clause} {}", rng.pick(RTL_NAMES))
            }
            75..=87 => {
                let tail = rng.pick(LTR_TAILS);
                format!("{} {}{}", rng.pick(LTR_REPORTS), rng.pick(RTL_SPEECH), maybe(rng, 70, tail))
            }
            _ => format!("{clause} {}", if rng.next().is_multiple_of(2) { rng.pick(RTL_GREETINGS) } else { rng.pick(RTL_NAMES) }),
        }
    }
}

/// `n` generated messages, half in each direction, each with a conversation prior that agrees
/// with it 60 % of the time, is neutral 25 % and disagrees 15 %, so that the model learns to use
/// the prior to break ties only.
pub fn messages(n: usize, seed: u64) -> Vec<(String, bool, f32)> {
    let mut rng = Rng(seed);
    (0..n)
        .map(|k| {
            let rtl = k % 2 == 0;
            let text = sentence(&mut rng, rtl);
            let sign = if rtl { 1.0 } else { -1.0 };
            let magnitude = [0.3, 0.45, 0.6][(rng.next() % 3) as usize];
            let prior = match rng.next() % 20 {
                0..=11 => sign * magnitude,
                12..=16 => 0.0,
                _ => -sign * magnitude,
            };
            (text, rtl, prior)
        })
        .collect()
}
