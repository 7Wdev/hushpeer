//! Verbs of right-to-left languages, recognised by their form.
//!
//! In a message that mixes languages the verb belongs to the language the message is written in
//! (`bidi_intent`, `RTL_CLAUSE`), but a list of words cannot hold it: Arabic, Hebrew and Persian
//! write who does it, when, and often to whom, in the verb itself. "سكرتهم" is سكر + ت + هم (I
//! closed them), "بتعقد" is بت + عقد, "ושכחנו" is ו + שכח + נו. [`is_verb`] takes such a word apart
//! and looks for a common root.
//!
//! Many roots are nouns too: "شغلي" is "my work" or "turn on", "كتبه" "his books" or "he wrote it".
//! A form counts only when its endings and beginnings are those of a verb; a root alone, or one
//! with an ending nouns take as well, does not.

use std::collections::HashSet;
use std::sync::OnceLock;

/// Common Arabic verbs, normalised (`normalize_rtl`): the form of "he did", and of "he does" where
/// its letters differ.
const ARABIC: &[&str] = &[
    "راح", "روح", "رجع", "طلع", "نزل", "دخل", "خرج", "وصل", "وقف", "قعد", "قام", "قوم", "نام", "صحي", "فاق", "فيق", "اكل", "شرب",
    "طبخ", "لبس", "غسل", "نظف", "كتب", "قرا", "قري", "درس", "حفظ", "فهم", "عرف", "سمع", "شاف", "شوف", "حكي", "قال", "قول", "سال",
    "جاوب", "رد", "طلب", "اخذ", "اخد", "خذ", "خد", "عطي", "اعطي", "جاب", "جيب", "حط", "شال", "شيل", "ترك", "مسك", "رمي", "كسر",
    "صلح", "خرب", "فتح", "سكر", "قفل", "غلق", "شغل", "طفي", "بعت", "بعث", "رسل", "ارسل", "اتصل", "تصل", "كلم", "تكلم", "دق",
    "خبر", "اشتري", "شتري", "باع", "بيع", "دفع", "صرف", "لاقي", "لقي", "ضيع", "ضاع", "ضيع", "نسي", "تذكر", "ذكر", "فكر",
    "حس", "حب", "كره", "زعل", "فرح", "ضحك", "بكي", "تعب", "مرض", "مات", "موت", "عاش", "عيش", "سافر", "حجز", "زار", "زور",
    "قابل", "التقي", "لتقي", "انتظر", "نتظر", "استني", "ستني", "نطر", "لحق", "تاخر", "بدا", "بلش", "خلص", "انتهي", "نتهي", "كمل",
    "وعد", "حاول", "قدر", "لعب", "ركض", "مشي", "ساق", "سوق", "وقع", "ساعد", "احتاج", "حتاج", "وافق", "رفض", "قرر", "غير",
    "لغي", "نجح", "رسب", "اشتغل", "شتغل", "سوي", "عمل", "صور", "حمل", "حذف", "مسح", "رتب", "جهز", "حضر", "عزم", "تزوج",
    "تجوز", "تقابل", "خطب", "صدق", "كذب", "سرق", "ضرب", "هرب", "ضل", "ظل", "صار", "صير", "كان", "كون", "بقي", "عجب", "وجع", "خاف",
    "سكت", "صرخ", "رقص", "غني", "سبح", "حلم", "دور", "لف", "ركب", "تفرج", "شرح", "علم", "تعلم", "سكن", "انتقل", "نتقل", "سهر",
    "عقد", "جنن", "طول", "تمني", "انبسط", "نبسط", "استخدم", "ستخدم", "جرب", "اختار", "ختار", "ربح", "خسر", "شارك", "تواصل",
    "اتفق", "تفق", "حصل", "صلي", "صوم", "صام", "وصي", "طلق", "خاصم", "سامح", "هني", "بارك", "شكر", "اعتذر", "عتذر", "ازعج",
    "زعج", "ارتاح", "رتاح", "ريح", "اخر", "سجل", "قدم", "رن", "نط", "حبس", "كبر", "سال", "عاد", "عود", "ساوي", "خلي", "فضل",
    "جي", "جا", "اجي", "قص", "عد", "مر", "مد", "شد", "فك", "زهق", "مل", "نقل", "حرق", "نشر", "وزع", "وضح", "وثق",
    "توقع", "استعمل", "ستعمل", "استاهل", "ستاهل", "اقدر", "قرب", "بعد", "ابغي", "بغي", "ريد", "ارجع",
    // North African: speak, do, look for, ask, work, fall, go down, get up, pull out, manage, sleep, find, remove, pass, ...
    "هدر", "هضر", "دير", "دار", "حوس", "سقسي", "خدم", "طيح", "طاح", "هبط", "نوض", "ناض", "جبد", "قلع", "دبر", "رقد", "زيد", "زاد",
    "خمم", "صيب", "صاب", "نحي", "فوت", "فات", "شري", "خلع", "قصر", "سمي", "ستنا", "نسا", "لقا", "عيط", "بدل",
    "سحق", "سيفط", "صيفط", "بلوكي",
    // Borrowed.
    "كنسل", "فرمت",
];

/// The short form some of them take before the endings of "I", "you" and "we": "رحت", "شفنا".
const ARABIC_SHORT: &[&str] = &[
    "رح", "قم", "نم", "فق", "شف", "قل", "جب", "شل", "بع", "ضع", "مت", "عش", "زر", "سق", "صر", "كن", "خف", "صم", "عد", "جي", "ج",
    "در", "طح", "نض", "زد", "صب", "فت",
];

/// Verbs whose first letter و is not written after the beginnings of the present: "سيصل".
const ARABIC_AFTER_BEGINNING: &[&str] = &["صل", "قف", "قع", "ضع", "جد", "صف", "ثق", "عد", "زن", "لد", "رث"];

/// Roots that are everyday nouns as well: "بشغل" is "at a job" as often as "I turn on".
const ARABIC_NOUNS: &[&str] = &[
    "شغل", "عمل", "علم", "درس", "فكر", "صور", "حمل", "سكر", "ذكر", "لعب", "طلب", "ضرب", "قدر", "عجب", "عقد", "اكل", "كتب",
    "دور", "سوق", "غير", "فضل", "بيع", "نوم", "حلم", "سهر", "تعب", "مرض", "فرح", "زعل", "ربح", "شكر", "خبر", "وعد", "حس",
    "عد", "بعد", "قرب", "طول", "موت", "دق", "خطب", "حضر", "وجع", "فهم", "سجل", "جهز", "مر", "مد", "رد", "حجز", "ريح", "اخر", "عود",
    "صرف", "نقل", "لف", "قص", "شد", "عيش", "كبر", "كذب", "صدق", "ضحك", "ركب", "كسر", "لبس", "مسك", "نشر", "فتح", "روح",
    "دار", "زيد", "زاد", "قصر", "بدل", "خدم", "شري", "نسا", "لقا", "سمي", "صيب", "دير", "فات",
];

/// Those with a noun in ة: "فكرتك" is "your idea".
const ARABIC_NOUNS_IN_T: &[&str] = &[
    "فكر", "صور", "لعب", "دور", "قدر", "ضرب", "حمل", "كسر", "فتح", "حضر", "عقد", "خطب", "مر", "مد", "رد", "شد", "تذكر", "كذب", "ضحك",
    "وعد", "نقل", "ركب", "فرح", "حب", "حلم", "طلق", "سجل", "ذكر", "خبر",
    "خدم", "هدر", "بدل", "دار",
];

/// Common Hebrew verbs without their endings: "I did", with final letters written as others.
const HEBREW_PAST: &[&str] = &[
    "הלכ", "אמר", "ראי", "עשי", "היי", "נת", "נתנ", "לקח", "קני", "כתב", "קרא", "שמע", "ידע", "רצי", "חשב", "חזר", "יצא", "נכנס",
    "הגע", "הגיע", "בא", "ישב", "עמד", "ישנ", "אכל", "שתי", "למד", "עבד", "שלח", "קיבל", "דיבר", "סיפר", "שאל", "עני", "שכח", "זכר",
    "נזכר", "אהב", "שנא", "פחד", "צחק", "בכי", "שיחק", "נסע", "טס", "חיכי", "ניסי", "הצלח", "הצליח", "התחל", "התחיל", "סיימ",
    "גמר", "פתח", "סגר", "מצא", "איבד", "שבר", "תיקנ", "ביקש", "הזמנ", "הזמינ", "שילמ", "מכר", "פגש", "נפגש", "הרגש", "הרגיש",
    "הבנ", "הבינ", "הסכמ", "הסכימ", "החלט", "החליט", "התקשר", "דאג", "עזר", "הי", "גר", "קמ", "שמ", "רצ", "התעורר", "נרדמ",
    "איחר", "בישל", "ניקי", "כיבי", "הדלק", "הוסיפ", "הוספ", "מחק", "בדק", "חיפש", "לבש", "שר", "רקד", "טייל", "ביקר", "הפסד",
    "ניצח", "השתמש", "התחתנ", "נפרד", "כעס", "הצטער", "התגעגע", "הפסק", "המשכ", "עבר", "נשאר", "הביא", "הבא", "הראי", "ירד", "עלי",
];

/// The same verbs after the beginnings of the future: "אלך", "תגידי", "נראה".
const HEBREW_FUTURE: &[&str] = &[
    "לכ", "גיד", "אמר", "ראה", "רא", "עשה", "עש", "תנ", "קח", "קנה", "קנ", "כתוב", "כתב", "קרא", "שמע", "דע", "רצה", "רצ", "חשוב",
    "חשב", "חזור", "חזר", "צא", "כנס", "יכנס", "גיע", "בוא", "שב", "עמוד", "שנ", "ישנ", "אכל", "וכל", "שתה", "שת", "למד", "עבוד", "עבד",
    "שלח", "קבל", "דבר", "ספר", "שאל", "ענה", "ענ", "שכח", "זכור", "זכר", "אהב", "פחד", "צחק", "שחק", "סע", "טוס", "חכה", "חכ",
    "נסה", "צליח", "תחיל", "סיימ", "גמור", "פתח", "סגור", "סגר", "מצא", "תקנ", "בקש", "זמינ", "שלמ", "מכור", "יפגש", "פגש",
    "רגיש", "בינ", "סכימ", "חליט", "תקשר", "דאג", "עזור", "עזר", "הייה", "היה", "הי", "גור", "קומ", "שימ", "רוצ", "תעורר", "ירדמ",
    "בשל", "דליק", "כבה", "כב", "וסיפ", "מחק", "בדוק", "בדק", "חפש", "לבש", "רקוד", "טייל", "בקר", "שתמש", "תחתנ", "פסיק", "משיכ",
    "עבור", "עבר", "ישאר", "שאר", "ביא", "זיז", "פעיל", "ראי", "רד", "עלה", "על",
];

/// The present, which is a verb with any ending ("הולכת", "יודעים"); words that are mainly nouns
/// ("אוכל", "משחק", "מספר") are left out.
const HEBREW_PRESENT: &[&str] = &[
    "הולכ", "רואה", "רוא", "עושה", "עוש", "נותנ", "לוקח", "קונה", "קונ", "כותב", "קורא", "שומע", "יודע", "רוצה", "רוצ", "חושב", "חוזר",
    "יוצא", "נכנס", "מגיע", "יושב", "עומד", "שותה", "שות", "לומד", "שולח", "מקבל", "מדבר", "שואל", "עונה", "שוכח", "זוכר", "שונא",
    "מפחד", "צוחק", "בוכה", "נוסע", "מחכה", "מחכ", "מנסה", "מנס", "מצליח", "מתחיל", "מסיימ", "פותח", "סוגר", "מוצא", "מבקש",
    "מזמינ", "משלמ", "מוכר", "פוגש", "נפגש", "מרגיש", "מבינ", "מסכימ", "מחליט", "מתקשר", "דואג", "עוזר", "גר", "מתעורר", "נרדמ",
    "מאחר", "מבשל", "מנקה", "מחפש", "מתגעגע", "ממשיכ", "נשאר", "מביא", "יכול", "צריכ", "חייב", "מתכוונ", "אומר", "יורד",
];

/// Persian past stems: "he did" as it stands, "کردم", "رفتیم" with an ending.
const PERSIAN_PAST: &[&str] = &[
    "کرد", "رفت", "گفت", "امد", "اومد", "دید", "داد", "گرفت", "خورد", "نوشت", "خواند", "خوند", "شنید", "خرید", "فروخت", "موند",
    "ماند", "رسید", "زد", "برد", "اورد", "گذاشت", "ذاشت", "خواست", "دانست", "دونست", "تونست", "توانست", "فهمید", "پرسید", "خوابید",
    "نشست", "ایستاد", "ساخت", "شکست", "پوشید", "انداخت", "فرستاد", "ریخت", "بست", "داشت", "برگشت", "دیدم", "شد", "بود",
];

/// Persian present stems, after "می" or "ب" and before an ending: "می‌روم", "بخوریم".
const PERSIAN_PRESENT: &[&str] = &[
    "رو", "ر", "گو", "گ", "خور", "خر", "گیر", "بین", "نویس", "خوان", "خون", "ای", "ا", "یا", "ده", "د", "دار", "زن", "بر", "اور", "یار",
    "گذار", "ذار", "خواه", "خوا", "دان", "دون", "توان", "تون", "فهم", "پرس", "خواب", "شین", "ساز", "مان", "مون", "رس", "شو", "ش", "کن",
    "فرست", "باش", "گرد", "رسون", "شناس", "ترس", "خند", "مون",
];

/// Words that only look like a verb, normalised.
const OTHER_WORDS: &[&str] = &[
    // Arabic
    "بكره", "بارد", "الفين", "بريد", "بريدي", "تلفون", "تلفوني", "جوالي", "جوالك", "تمرين", "تحسين", "تذكرتي", "تذكرتك", "تذكره", "هياكل",
    "مياه", "فندق", "بعدين", "وبعدين", "حلاقين", "سامر", "يزن", "منصور", "صامت", "تعود", "سنين", "سنه", "تعبان", "نهار",
    "تشرين", "نصيب", "نصيبي", "نصيبك", "نصاب", "سويتش", "كيفهم",
    // Persian
    "میان", "بازار", "هزار", "صورت", "درست", "درسته", "قدرت", "قدمت", "مدت", "شدت", "شدید", "دقت", "وزارت", "ملت", "برند", "بیان", "باند",
    "باخبر", "نمره", "ساختار", "بسال", "بنام", "برنج",
    // Hebrew, with final letters as they are written
    "אשתי", "אשתו", "אוכל", "האוכל", "שישים", "נשים", "יצחק", "עלינו", "אתנו", "איתנו", "ארצי", "אקראי", "מתחילת",
];

struct Roots {
    other: HashSet<&'static str>,
    arabic: HashSet<&'static str>,
    /// Those that end in "ي", without it: "مشوا" is مشي + وا.
    arabic_cut: HashSet<&'static str>,
    arabic_short: HashSet<&'static str>,
    arabic_after_beginning: HashSet<&'static str>,
    arabic_nouns: HashSet<&'static str>,
    arabic_nouns_in_t: HashSet<&'static str>,
    hebrew_past: HashSet<&'static str>,
    hebrew_future: HashSet<&'static str>,
    hebrew_present: HashSet<&'static str>,
    persian_past: HashSet<&'static str>,
    persian_present: HashSet<&'static str>,
}

fn roots() -> &'static Roots {
    static ROOTS: OnceLock<Roots> = OnceLock::new();
    ROOTS.get_or_init(|| {
        let set = |list: &[&'static str]| list.iter().copied().collect::<HashSet<_>>();
        Roots {
            other: set(OTHER_WORDS),
            arabic: set(ARABIC),
            arabic_cut: ARABIC.iter().filter_map(|w| w.strip_suffix('ي')).collect(),
            arabic_short: set(ARABIC_SHORT),
            arabic_after_beginning: set(ARABIC_AFTER_BEGINNING),
            arabic_nouns: set(ARABIC_NOUNS),
            arabic_nouns_in_t: set(ARABIC_NOUNS_IN_T),
            hebrew_past: set(HEBREW_PAST),
            hebrew_future: set(HEBREW_FUTURE),
            hebrew_present: set(HEBREW_PRESENT),
            persian_past: set(PERSIAN_PAST),
            persian_present: set(PERSIAN_PRESENT),
        }
    })
}

/// True for a word, normalised by `normalize_rtl`, whose form is that of a verb.
pub(crate) fn is_verb(word: &str) -> bool {
    if roots().other.contains(word) {
        return false;
    }
    match word.chars().next() {
        Some('\u{0590}'..='\u{05FF}') => is_hebrew_verb(word),
        Some('\u{0600}'..='\u{06FF}') => is_arabic_verb(word) || is_persian_verb(word),
        _ => false,
    }
}

/// Beginnings of the Arabic present and future, with the dialects' "بـ", "هـ" and "حـ" and the
/// Moroccan "كـ" and "غـ"; the longer ones first. "بـ" alone is also the preposition.
const ARABIC_BEGINNINGS: &[&str] =
    &["بي", "بت", "بن", "با", "هي", "هت", "هن", "ها", "حي", "حت", "حن", "حا", "سي", "ست", "سن", "سا", "من", "كي", "كت", "كن", "غي", "غت", "غن", "ي", "ت", "ن", "ا", "ب", "ه", "ح"];

/// True for a form of the Arabic verbs of saying: "بيقولك", "قالولي", "نقولكو", "حكتله". `word` is
/// normalised by `normalize_rtl`.
pub(crate) fn is_arabic_saying(word: &str) -> bool {
    // Whom it is said to; in the dialects one "ل" is enough: "قالي", "بيقولك".
    const TO: &[&str] = &["", "لي", "لك", "له", "لو", "لها", "لهم", "لنا", "لكم", "لكو", "ي", "ك", "ه", "ها", "هم", "نا", "كم", "كو"];
    let past = |rest: &str| ["قالت", "قالوا", "قالو", "قال", "قلت", "قلنا", "حكت", "حكيت", "حكي"].iter().any(|v| rest.strip_prefix(v).is_some_and(|to| TO.contains(&to)));
    let present = |rest: &str| {
        ["قولوا", "قولو", "قول", "حكوا", "حكو", "حكي"].iter().any(|v| rest.strip_prefix(v).is_some_and(|to| TO.contains(&to)))
    };
    // "حقول" is "fields" far more often than "I will say".
    word != "حقول" && ["و", "ف"].iter().filter_map(|and| word.strip_prefix(and)).chain([word]).any(|word| {
        past(word) || present(word) || ARABIC_BEGINNINGS.iter().any(|b| *b != "من" && word.strip_prefix(b).is_some_and(present))
    })
}

fn is_arabic_verb(word: &str) -> bool {
    // "و" and "ف" (and, so) are written with the next word.
    ["و", "ف"].iter().filter_map(|and| word.strip_prefix(and)).chain([word]).any(|word| {
        // Whom it is done to: "ساعدني", "سكرتهم", "بعتلي".
        const TO: &[&str] = &["ني", "لي", "لك", "له", "لها", "لهم", "لنا", "لكم", "هم", "ها", "كم", "نا", "ه", "ك"];
        let form = |word: &str| {
            let objects = TO.iter().filter_map(|to| Some((word.strip_suffix(to)?, *to)));
            objects.chain([(word, "")]).any(|(rest, to)| arabic_form(rest, to))
        };
        // The dialects' "not" stands around the verb or, after "ما", behind it: "معرفتش", "ما يقدروش".
        let denied = word.strip_suffix('ش').filter(|w| !roots().other.contains(w)).is_some_and(|w| {
            let around = ["ما", "م"].iter().filter_map(|not| w.strip_prefix(not));
            let bare = |w: &str| w.chars().count() >= 3 && roots().arabic.contains(w);
            form(w) || around.into_iter().any(|w| form(w) || bare(w) || w.strip_suffix('و').is_some_and(bare))
        });
        denied || form(word)
    })
}

/// `word` without the object `to` (empty: none).
fn arabic_form(word: &str, to: &str) -> bool {
    let r = roots();
    // Verbs that end in ي or a doubled letter: "حكيت", "مشوا", "حبيت".
    // (Two letters at least, and no root is longer than six.)
    let known = |stem: &str| (4..=12).contains(&stem.len()) && r.arabic.contains(stem);
    // "I/you/we did". On a root that is a noun too, "نا" may be "our", "تي" and "تك" "my" and
    // "your".
    let (none, in_t) = (HashSet::new(), &r.arabic_nouns_in_t);
    let after_t = if to.is_empty() { &none } else { in_t };
    for (ending, nouns) in [("توا", &none), ("تو", &none), ("تم", &none), ("تي", in_t), ("ت", after_t), ("نا", &r.arabic_nouns)] {
        let Some(stem) = word.strip_suffix(ending) else { continue };
        let long = known(stem) || stem.strip_suffix('ي').is_some_and(|s| known(s) && s.chars().count() == 2);
        if long && !nouns.contains(stem) || r.arabic_short.contains(stem) && stem.chars().count() >= 2 {
            return true;
        }
    }
    // "They did": "طلعوا", "مشوا".
    if word.strip_suffix("وا").is_some_and(|stem| known(stem) || r.arabic_cut.contains(stem)) {
        return true;
    }
    // "ني" (me) follows only verbs: "ساعدني", "عجبني".
    if to == "ني" && known(word) {
        return true;
    }
    ARABIC_BEGINNINGS.iter().any(|beginning| {
        let Some(rest) = word.strip_prefix(beginning) else { return false };
        ["", "وا", "ون", "ين", "و", "ي"].iter().any(|ending| {
            let Some(stem) = rest.strip_suffix(ending) else { return false };
            if r.arabic_after_beginning.contains(stem) && beginning.contains(['ي', 'ت', 'ن']) && *beginning != "من" {
                return true;
            }
            let weak = matches!(*ending, "وا" | "ون" | "و" | "ين") && r.arabic_cut.contains(stem);
            (known(stem) || weak) && stem.chars().count() >= if beginning.starts_with(['ك', 'غ']) { 3 } else { 2 }
                // "بشغل", "اكل", "حرق": nouns, or roots of their own.
                && !(matches!(*beginning, "ب" | "ا" | "ه" | "ح") && ending.len() < 4 && (r.arabic_nouns.contains(stem) || stem.chars().count() < 3 && stem != "حب"))
        })
    })
}

fn is_hebrew_verb(word: &str) -> bool {
    let r = roots();
    // Final letters written as those inside a word.
    let word: String = word
        .chars()
        .map(|c| match c {
            'ך' => 'כ',
            'ם' => 'מ',
            'ן' => 'נ',
            'ף' => 'פ',
            'ץ' => 'צ',
            c => c,
        })
        .collect();
    // "and", "that", "when" are written with the next word.
    ["וש", "כש", "ו", "ש"].iter().filter_map(|and| word.strip_prefix(and)).chain([word.as_str()]).any(|word| {
        let ends = |set: &HashSet<&str>, endings: &[&str]| endings.iter().any(|e| word.strip_suffix(e).is_some_and(|s| set.contains(s)));
        ends(&r.hebrew_past, &["תי", "נו", "תמ"])
            || ends(&r.hebrew_present, &["", "ת", "ימ", "ות"])
            || ["א", "ת", "י", "נ"].iter().filter_map(|b| word.strip_prefix(b)).any(|rest| {
                let long = |s: &str| s.chars().count() >= 3;
                r.hebrew_future.contains(rest) && long(rest)
                    || ["י", "ו"].iter().filter_map(|e| rest.strip_suffix(e)).any(|s| r.hebrew_future.contains(s) && s.chars().count() >= 2)
            })
    })
}

fn is_persian_verb(word: &str) -> bool {
    let r = roots();
    const ENDINGS: &[&str] = &["یم", "ید", "ین", "ند", "م", "ی", "ن", "ه", "د"];
    let with = |rest: &str, set: &HashSet<&str>| ENDINGS.iter().any(|e| rest.strip_suffix(e).is_some_and(|s| set.contains(s)));
    let past = |word: &str| ["یم", "ید", "ند", "م"].iter().any(|e| word.strip_suffix(e).is_some_and(|s| r.persian_past.contains(s)));
    if past(word) || word.strip_prefix('ن').is_some_and(|w| w.chars().count() >= 4 && past(w)) {
        return true;
    }
    for prefix in ["نمی", "می", "نمي", "مي"] {
        if let Some(rest) = word.strip_prefix(prefix) {
            // Written with the joiner that keeps the parts apart, only a verb looks so.
            if let Some(rest) = rest.strip_prefix('\u{200C}') {
                return !rest.is_empty();
            }
            return rest.chars().count() >= 2 && (with(rest, &r.persian_present) || r.persian_past.contains(rest) || past(rest));
        }
    }
    word.strip_prefix('ب').is_some_and(|rest| rest.chars().count() >= 3 && with(rest, &r.persian_present))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bidi_intent::normalize_rtl;

    /// Everyday nouns, names, numbers and adjectives, which people put into English sentences.
    const NOT_VERBS: &str = "بيت بيتي بيتنا بيتك بيتها باب شباك كرسي طاولة غرفة مطبخ حمام شارع شارعنا مدينة قرية بلد بلدنا سوق السوق محل دكان مطعم \
        مقهى قهوة شاي ماء خبز لحم دجاج سمك رز خضار فواكه تفاح برتقال موز ليمون سكر ملح زيت زيتون جبنة حليب بيض عسل كنافة بقلاوة تبولة \
        حمص فلافل شاورما ملوخية منسف كبسة برياني عصير صحن فنجان كاسة اكلة اكلات طبخة ام امي امك ابوي ابوك اب اخ اخوي اخوك اخت اختي اختك \
        ابن ابني بنت بنتي بنات ولد ولدي اولاد عم عمي عمتي خال خالي خالتي جد جدي جدتي ستي زوج زوجي زوجتي مرتي عيلة عائلتي صاحبي صاحبتي \
        صديق صديقي صديقتي اصدقاء حبيب حبيبي حبيبتي جار جيران استاذ معلم دكتور مهندس مدير مديري شركة مكتب مكتبي مدرسة جامعة صف طالب \
        كتاب كتابي كتابك كتبه قلم دفتر امتحان شغل شغلي شغلك عمله علمه درس دروس واجب سؤال جواب فكرة فكرتي فكرتك مشكلة مشكلتي حل موضوع \
        خبر اخبار صورة صورتي صور فيديو فيلم اغنية موسيقى لعبة لعبتي كرة ملعب فريق سيارة سيارتي باص قطار طيارة مطار سفر سفرة رحلة رحلتي \
        فندق بحر جبل نهر شمس قمر نجمة سماء ارض هوا مطر ثلج برد حر صيف شتا ربيع خريف يوم يومين يومي ايام اسبوع شهر سنة سنتين ساعة ساعتين \
        دقيقة دقايق صباح صباحك مساء ليل ليلة ليلتك نهار بكره بكرا بكير مبارح امبارح الجمعة السبت الاحد رمضان عيد عيدكم ميلاد عرس حفلة هدية \
        هديتك وردة قلب قلبي قلبك روحي روحك حياتي حياتك عيوني عيونك عين ايد ايدي راس راسي بطن ظهر وجع دوا مستشفى صحة صحتك سلامة سلامتك \
        سلام سلامي تحياتي مرحبا اهلا هلا شكرا عفوا مبروك يسلمو بركة نعمة نور نورك جميل جميلة حلو حلوة كبير كبيرة صغير جديد قديم طويل قصير \
        سريع بطيء سهل صعب غالي رخيص احمر ازرق اخضر اصفر ابيض اسود بارد حار نظيف وسخ تعبان جوعان نعسان زعلان فرحان مبسوط مشغول فاضي \
        واحد اثنين ثلاثة اربعة خمسة ستة سبعة ثمانية تسعة عشرة عشرين ثلاثين خمسين مية الف الفين مليون اول ثاني ثالث اخر نص ربع \
        احمد محمد محمود علي حسن حسين عمر خالد يوسف ابراهيم ياسر ياسين ياسمين نادر نادية ندى نورا نوال هاني هناء هدى هادي هيثم سامر سامي \
        سارة سمر سمير سعيد تامر تمارا تسنيم بلال باسم باسل بشار بهاء حازم حاتم حنان حنين ايمن ايمان امل اميرة امين انس اسامة يارا يزن \
        يحيى يعقوب نبيل نجلاء ناصر نسرين بدر بيان بيروت بغداد تونس سوريا اليمن الاردن مصر عمان حلب حيفا يافا نابلس القدس بنغازي \
        بنك بريد تلفون جوال جوالي جوالك تلفزيون كمبيوتر انترنت رقم رقمي رقمك عنوان عنواني موعد موعدنا اجتماع تقرير تمرين تحسين تصميم \
        تطبيق تفاصيل تاريخ تذكرة تذكرتي نتيجة نتيجتي نسخة نهاية بداية بدلة بلوزة بنطلون جاكيت حذاء شنطة حقيبة خاتم ساعته بيانات بطاقة \
        بطارية ترتيب تعليم تنظيم هياكل مياه سياحة سياسة ستارة حساب حسابي حديقة هواية هوية باقة بهارات بسكوت حبة حبوب حبل \
        دار داري دارنا داره ديار خدمة خدمتي خدمتك هدرة كيف كيفك كيلو كندا كنز كنيسة كتف كتير كيك كيس غيوم غنم غيمة غيرة مشمش مدهش منعش مفروش \
        منقوش مراكش جيش قماش فراش نقاش وحش حشيش درويش شاويش قريش عطش ريش زيادة قصر قصور طريق لقاء نساء مدير ادارة شراء بنت بنتك يورو اوريو ستوري نيون \
        تعاون تشرين نصيب نصيبي بدوي يدوي تدوين بأنني بأننا آفات درستش ساختارش سويتش كيفهم \
        خانه خونه مادر مادرم پدر پدرم برادر برادرم خواهر خواهرم دوست دوستم دوستان همسر بچه پسر دختر مرد زن کار کارم کتاب کتابم ماشین \
        ماشینم میز میزبان میوه میدان میان میهن میلاد مینا میل بازار هزار صورت درست قدرت مدت شدت دقت وزارت ملت باران برف برنج بستنی بلیط \
        برنامه برند بیمارستان بیان بدن بهار شهر شب روز نان آب چای قهوه غذا شیر گوشت مرغ ماهی سیب شیرین خوشمزه خوب بد بزرگ کوچک \
        گھر بھائی بہن ماں باپ دوست کھانا پانی چائے کتاب گاڑی سڑک شہر بازار دن رات صبح شام آج کل پیسے کمرہ بچے لڑکا لڑکی اچھا برا بڑا \
        בית ביתי בבית אמא אבא אח אחי אחות אחותי בן בת בנות ילד ילדה ילדים ילדות סבא סבתא דוד דודה חבר חברי חברה חברתי חברות משפחה אישה \
        אשתי אשתו בעלי מורה רופא עבודה משרד בוס פגישה ישיבה פרויקט ספר ספרים עט שולחן כיסא חדר מטבח רחוב עיר ארץ ישראל ירושלים חיפה \
        אילת ים הר שמש ירח גשם שלג חום קיץ חורף יום יומיים שבוע חודש שנה שעה דקה בוקר ערב לילה מחר אתמול שבת ראשון שני שלישי אוכל לחם \
        גבינה חלב ביצים בשר דגים עוף אורז סלט חומוס פלאפל שווארמה קפה תה מים מיץ יין בירה עוגה שוקולד תפוח תפוז בננה מתנה יום_הולדת \
        חתונה מסיבה שיר שירים סרט סרטים משחק משחקים כדור טלפון מחשב מספר כתובת תמונה תמונות אוטו רכב רכבת אוטובוס מטוס כרטיס דרכון \
        מלון חופש חופשה טיול בריאות כאב ראש לב נשמה חיים מזל טוב טובה גדול קטן חדש ישן יפה מתוק חמוד קר חם מהיר איטי יקר זול אדום כחול \
        ירוק צהוב לבן שחור אחד שתיים שלוש ארבע חמש שש שבע שמונה תשע עשר עשרים שישים מאה אלף נשים אנשים שלום תודה בבקשה סליחה להתראות \
        יצחק יעקב יוסף יונתן יעל יובל ירדן נועה נועם נטע נדב ניר תמר תמרה תום תומר איתן אורי אביב אבי אלון אריה אסף אשר שרה שירה שירי \
        שני שלמה עדי עומר עלינו אצלנו איתנו אתנו שלנו אותנו לנו";

    #[test]
    fn a_verb_is_known_by_its_form() {
        let mut missed = Vec::new();
        for word in "سكرتهم بتعقد طلعوا مشوا حكيت حبيت رحت رحنا شفنا قلتلهم بعتلي بنروح بيرجعوا هنتقابل هيروح سيرجع وسيصل ساعدني عجبني يعجبني \
            حكيتلها اشتريتها نسيتوا بيشتغل يكتبون تلعبين وشفتها فرجعت ضيعتي وصلوا اتصلت بحبك تعبت نمت زرناكم اعطيتك يخلصوا بتعرفي منلحق \
            نهدرو نحوس نديرو درت دارت كنقول كيدير كتعرفي غنمشي معرفتش ماعرفتش منعرفش مقدروش متهدرش مكانش مبحبش يقدروش ماتفرجهمش سقسيتها نستناو \
            הלכתי שכחתי ושכחנו אמרנו קניתם הולכת יודעים אגיד תגידי נראה תשלחי שראיתי כשהגעתי ונסענו תתקשרו מחכים רוצות אחזור נדבר \
            می‌روم نمی‌دونم میخوام میرم بخوریم ببینم رفتیم گفتم نرفتم نمیاد دیدیم خوردیم بریم"
            .split_whitespace()
        {
            if !is_verb(&normalize_rtl(word)) {
                missed.push(word);
            }
        }
        let taken = Vec::from_iter(NOT_VERBS.split_whitespace().filter(|w| is_verb(&normalize_rtl(w))));
        assert!(missed.is_empty() && taken.is_empty(), "missed {missed:?}, taken {taken:?}");
    }

    #[test]
    fn verbs_of_saying_are_known_by_their_form() {
        for word in ["بيقولك", "قالولي", "نقولكو", "حكتله", "وقالتلي", "هقولك", "بتحكي", "بقولكم", "قلتلهم", "يقولوا"] {
            assert!(is_arabic_saying(&normalize_rtl(word)), "{word}");
        }
        for word in ["قالب", "مقال", "حقول", "عقول", "قلب", "قلم", "كتبي", "حكومه", "حكم", "قوله تعالى", "منقول"] {
            assert!(!is_arabic_saying(&normalize_rtl(word)), "{word}");
        }
    }
}
