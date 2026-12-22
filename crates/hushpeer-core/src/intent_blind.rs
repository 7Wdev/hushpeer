//! Messages written to measure the direction model, not to design it (2026-12-22): natural
//! chat lines that switch between a right-to-left language (Gulf, Levantine, Egyptian, Iraqi and
//! Maghrebi Arabic, Hebrew, Persian, Urdu) and a left-to-right one (English, French, a little
//! Spanish, German and Turkish), written before looking at any prediction. `true`: the message
//! is written in the right-to-left language.
//!
//! [`DEVELOPMENT`] may be studied: its mistakes guided the changes of that day. [`SEALED`] is
//! only ever scored as a total. Do not tune against it; when it has to be opened, write a new one.

/// May be studied.
pub const DEVELOPMENT: &[(&str, bool)] = &[
    // Arabic sentences with foreign words.
    ("meeting الساعة 3 ولا 4؟", true),
    ("deadline المشروع بكرة", true),
    ("Netflix مش شغال عندي", true),
    ("laptop جديد؟ مبروك!", true),
    ("ابعتلي ال location", true),
    ("ال wifi باسوورد شو؟", true),
    ("sorry ما شفت رسالتك", true),
    ("ok تمام بكلمك بعدين", true),
    ("please لا تنسى الملف", true),
    ("Sara and Omar جايين معنا الليلة", true),
    ("the weather اليوم مرة حلو", true),
    ("thank you حبيبي ما قصرت", true),
    ("I think لازم نطلع بدري", true),
    ("good luck في الامتحان", true),
    ("bro وينك صار لي ساعة أنتظر", true),
    ("Real Madrid فازوا امبارح 3-1", true),
    ("iPhone 17 Pro Max نازل عليه عرض", true),
    ("شغل Google Maps وامشي وراي", true),
    ("خلصت ال assignment الأخير وسلمته online", true),
    ("سوي restart للجهاز وجرب مرة ثانية", true),
    ("بعثت لك email فيه كل ال details", true),
    ("عندي interview مع Microsoft يوم الأحد", true),
    ("نزلت update جديد for the app وخربت الدنيا", true),
    ("قال لي we need to talk وخوفني", true),
    ("كتب لي I will call you later وما اتصل", true),
    ("honestly مالي خلق أطلع", true),
    ("by the way نسيت أقولك عن الحفلة", true),
    ("wallah مدري شسوي", true),
    ("bonjour كيفك اليوم", true),
    ("je t'aime يا قلبي", true),
    ("ça va؟ لاباس عليك", true),
    ("rendez-vous غدوة مع الطبيب", true),
    ("voiture ديالي خاسرة", true),
    ("نتلاقاو f la gare على 8", true),
    ("smart TV بنص السعر، تاخذها؟", true),
    // Hebrew.
    ("meeting ב-10 או ב-11?", true),
    ("שלחתי לך את ה-link במייל", true),
    ("sorry אני מאחר", true),
    ("Netflix נתקע לי שוב", true),
    ("תעשה לי forward לזה", true),
    ("wow איזה תמונה יפה", true),
    ("the best המבורגר בעיר", true),
    ("הוא אמר לי let it go והלך", true),
    ("weekend בצפון, מי בא?", true),
    // Persian and Urdu.
    ("meeting ساعت چنده؟", true),
    ("لطفا file رو برام email کن", true),
    ("ok فردا می‌بینمت", true),
    ("kal meeting hai یا نہیں؟", true),
    ("یار please جلدی آؤ", true),
    // Left-to-right sentences with right-to-left words.
    ("Can you translate شكرا for me?", false),
    ("My name in Arabic is محمد", false),
    ("He said والله and laughed", false),
    ("Let's meet at مطعم السلام at 8", false),
    ("محمد and Sara are getting married!", false),
    ("خالد is late again", false),
    ("مبروك bro you deserve it", false),
    ("سلام guys, are we still on for tonight?", false),
    ("يلا let's go, we're late", false),
    ("How do you spell חברים in English?", false),
    ("Going to תל אביב this weekend", false),
    ("אמא is calling me", false),
    ("The recipe calls for زعتر and olive oil", false),
    ("I finally watched باب الحارة last night, so good", false),
    ("Did you see what أحمد posted?", false),
    ("What does إن شاء الله mean exactly?", false),
    ("الحمد لله I passed the exam!", false),
    ("Je mange du كسكس ce soir", false),
    ("On se retrouve à ساحة الأمير demain", false),
    ("شكرا so much for yesterday", false),
    ("Turn left after شارع الملك فهد then park", false),
    ("Text me when you get to المطار", false),
    ("مامא wait that's not right lol", false),
    ("Nuestro profesor dijo مرحبا al entrar", false),
    ("Das Wort شلال heißt Wasserfall", false),
    ("Bugün سلام dedi ve gitti", false),
    ("خلاص I'm done with this", false),
    ("Happy birthday يا قمر! See you tonight", false),
    ("סבבה see you there", false),
    ("The sign said ممنوع التدخين but nobody cared", false),
    ("I love how he says حبيبتي every time", false),
    ("Your code prints שלום instead of the name", false),
];

/// Scored as a total only.
pub const SEALED: &[(&str, bool)] = &[
    ("presentation بكرة وأنا ما جهزت شي", true),
    ("coffee؟ أنا عازمك", true),
    ("Instagram علق عندي من الصبح", true),
    ("charger السيارة معك؟", true),
    ("حطه على ال desk وروح", true),
    ("ال link ما يفتح معي", true),
    ("congrats على الشغل الجديد", true),
    ("nice صورة حلوة كثير", true),
    ("no way صدق؟ متى صار هذا", true),
    ("John and Mike وصلوا الفندق قبل شوي", true),
    ("the food كان لذيذ بس غالي", true),
    ("happy birthday عقبال مية سنة", true),
    ("I swear ما كنت أدري", true),
    ("see you بكرة عند الباب", true),
    ("dude شوف هالفيديو بسرعة", true),
    ("Manchester City خسروا ومحد مصدق", true),
    ("PlayStation 5 مستعمل للبيع بسعر حلو", true),
    ("افتح Excel وعدل الجدول اللي أرسلته", true),
    ("سجلت في ال course الجديد وبيبدأ next week", true),
    ("اعمل logout وادخل من جديد", true),
    ("وصلني invoice من Amazon بمبلغ غريب", true),
    ("رايحين camping يوم الخميس مع الشباب", true),
    ("ركبت update for windows وصار الجهاز بطيء", true),
    ("قالت لي don't worry about it وسكرت", true),
    ("أرسل لي it is what it is وضحك", true),
    ("actually غيرت رأيي بخصوص السفر", true),
    ("anyway خلينا نحكي بعدين", true),
    ("seriously شو هالحكي", true),
    ("merci بزاف خويا", true),
    ("bon appétit يا جماعة، صحتين", true),
    ("désolé ما قدرتش نجي", true),
    ("examen ديال الماط كان صعيب", true),
    ("tomobile خسرات ليا فالطريق", true),
    ("غنمشيو l'aéroport مع 6 دالصباح", true),
    ("black Friday وصلت، شو بدك تشتري؟", true),
    ("zoom ב-9 בבוקר, אל תשכח", true),
    ("תפתח את ה-PDF ותגיד לי מה דעתך", true),
    ("ok אני בדרך", true),
    ("Spotify לא עובד לי באוטו", true),
    ("תשלחי לי screenshot של זה", true),
    ("omg איזה פחד היה אתמול", true),
    ("the worst סרט שראיתי השנה", true),
    ("היא כתבה לי talk to you soon ונעלמה", true),
    ("birthday של נועה ביום שישי, מביאים עוגה", true),
    ("deadline پروژه فرداست", true),
    ("لپ‌تاپم restart نمیشه", true),
    ("sorry دیر جواب دادم", true),
    ("office میں ہوں، بعد میں بات کرتے ہیں", true),
    ("bhai یہ link دیکھو", true),
    ("Could you explain what معليش means?", false),
    ("Her last name is written الخطيب on the form", false),
    ("She yelled يا الله when she saw the price", false),
    ("Dinner at مطعم البيت around 9?", false),
    ("أحمد and I will be there by six", false),
    ("ليلى just sent the photos", false),
    ("مبروك on the new job!", false),
    ("مرحبا everyone, quick reminder about Friday", false),
    ("يلا hurry up, the movie starts soon", false),
    ("Is שבת dinner at your place this week?", false),
    ("We drove through באר שבע on the way south", false),
    ("אבא says hi", false),
    ("Add some سمّاق on top, trust me", false),
    ("Everyone keeps quoting طاش ما طاش at work", false),
    ("Has anyone heard from فاطمة today?", false),
    ("Why do people say على راسي so often?", false),
    ("ما شاء الله your kids are so big now", false),
    ("J'ai acheté du زيت زيتون au marché", false),
    ("Rendez-vous devant مقهى الوداد à midi", false),
    ("شكراً again for all your help yesterday", false),
    ("The office is right behind برج المملكة now", false),
    ("Call me once you land in جدة", false),
    ("بس honestly I don't think he's coming back", false),
    ("La palabra سوق significa mercado", false),
    ("Wir treffen uns bei قهوة عربية um acht", false),
    ("Dün babam ما شاء الله dedi", false),
    ("كفاية seriously, stop spamming the group", false),
    ("Good night حبيبتي, sleep well and see you tomorrow", false),
    ("יאללה talk later, I have to run", false),
    ("The email subject was عاجل جداً so I opened it", false),
    ("My grandma always calls me يا روحي on the phone", false),
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bidi_intent::{first_strong_baseline, paragraph_intent, word_ratio_baseline};

    fn right(set: &[(&str, bool)], f: impl Fn(&str) -> bool) -> usize {
        set.iter().filter(|(t, rtl)| f(t) == *rtl).count()
    }

    #[test]
    fn direction_on_messages_written_blind() {
        for (name, set) in [("development", DEVELOPMENT), ("sealed", SEALED)] {
            println!(
                "BLIND {name}: model {}/{n}, first letter {}/{n}, word ratio {}/{n}",
                right(set, |t| paragraph_intent(t, 0.0).rtl),
                right(set, first_strong_baseline),
                right(set, word_ratio_baseline),
                n = set.len(),
            );
        }
        for (t, rtl) in DEVELOPMENT {
            let i = paragraph_intent(t, 0.0);
            if i.rtl != *rtl {
                println!("DEV MISS {} p={:.2} {t}", if *rtl { "R" } else { "L" }, i.p_rtl);
            }
        }
    }
}
