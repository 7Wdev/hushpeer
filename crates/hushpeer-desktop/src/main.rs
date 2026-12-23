//! Hushpeer — Unified Multiplatform Desktop Runner (Windows, Linux, macOS).

#![cfg_attr(
    all(target_os = "windows", not(debug_assertions)),
    windows_subsystem = "windows"
)]

use gpui::{px, size};
use gpui_kit::prelude::*;
use gpui_kit_material::components::title_bar_window_options;
use hushpeer_core::MsgKind;
use hushpeer_ui::{HushpeerApp, ThemeController};
use std::time::Duration;

/// Preview only: names, statuses, files and messages that mix writing directions.
fn mixed_names(app: &mut HushpeerApp) {
    use hushpeer_core::{AttachmentData, DeliveryState};
    let people = [
        ("ياسمين Khalil", "في الاجتماع until 5"),
        ("مايا (Work)", "عند Café Milano (وسط البلد)"),
        ("إيلينا فانس", "رحلات نهاية الأسبوع 🍵"),
        ("Marcus شين", "Busy مشغول"),
        ("אריה כהן", "בפגישה ב-Zoom עד 17:30"),
        ("Devon - ديفون 2", "Gym ثم البيت!"),
        ("ليو 🎸", "بروفة at 9 PM"),
        ("סם (Zoom)", "זמין"),
    ];
    let me = app.store.me;
    for (user, (name, status)) in app.store.users.iter_mut().filter(|u| u.id != me).zip(people) {
        user.name = name.into();
        user.status_text = status.into();
        user.initials = hushpeer_core::model::make_initials(name);
    }
    let titles = [
        "سهرة الموسيقى (Music night) 2026",
        "إيلينا فانس",
        "Roadtrip رحلة العقبة!",
        "Marcus شين",
        "ערב סרטים (Friday)",
        "شلة الجامعة - College crew من 2019",
        "אריה כהן",
        "Devon - ديفون 2",
    ];
    let messages = [
        "تمام! بكرة الساعة 8 عند Café Milano وبعدها نروح السينما كلنا",
        "Hey حبيبي كيف حالك؟ اشتقتلك كثير والله",
        "محمد said he'll be late, start without him please",
        "جربت iPhone 15 Pro؟",
        "שלום everyone, the meeting moved to Thursday",
        "",
        "נתראה ב-8:30 (אל תאחר!)",
        "The movie was رائع!",
    ];
    let wrap = app.current_wrap_width();
    let shown = |app: &HushpeerApp| app.store.conv(app.active_conv).map_or(0, |c| c.messages.len());
    let before = shown(app);
    let convs: Vec<_> = app.store.convs.iter().map(|c| c.id).collect();
    for (k, cid) in convs.into_iter().enumerate().take(titles.len()) {
        let peer = app.store.conv_mut(cid).and_then(|c| {
            c.title = titles[k].into();
            match &c.kind {
                hushpeer_core::ConvKind::Direct { peer, .. } => Some(*peer),
                hushpeer_core::ConvKind::Group { members, .. } => members.iter().map(|m| m.0).find(|u| *u != me),
            }
        });
        let sender = if k % 3 == 0 { me } else { peer.unwrap_or(me) };
        if k == 0 {
            // What the full-screen viewer (`--preview-menu=lightbox-photo`, `-video`) opens.
            let video = AttachmentData::Video {
                path: String::new(),
                name: "حفلة التخرج 2024-05-12 (final cut).mp4".into(),
                size_label: "18 MB".into(),
                duration_sec: 74,
            };
            let photo = AttachmentData::Photo {
                path: String::new(),
                name: "غروب_الشمس_في_العقبة_from the new hotel's roof with everyone we met on the trip last summer_IMG_2041.jpg".into(),
                size_label: "2.4 MB".into(),
            };
            for (media, from) in [(video, me), (photo, peer.unwrap_or(me))] {
                let (kind, text) = media.encode("");
                let _ = app.store.append_message(cid, from, &text, kind, None, DeliveryState::Read, false, wrap);
            }
        }
        let (kind, text) = if messages[k].is_empty() {
            let photo = AttachmentData::Photo {
                path: String::new(),
                name: "إجازة (دبي) IMG_2041.jpg".into(),
                size_label: "2.4 MB".into(),
            };
            photo.encode("صورة من the last day")
        } else {
            (MsgKind::Regular, messages[k].to_string())
        };
        let sent = app.store.append_message(cid, sender, &text, kind, None, DeliveryState::Read, false, wrap);
        // In the first chat, an answer to it and a pin; in the next, a photo with a caption.
        if let (0, Some(sent)) = (k, sent) {
            let answer = "أكيد! I'll book the tickets";
            let _ = app.store.append_message(cid, peer.unwrap_or(me), answer, MsgKind::Regular, Some(sent), DeliveryState::Read, false, wrap);
            app.store.toggle_pin_message(cid, sent);
            app.store.add_group_member(cid, "نور الدين (Work) 2");
        }
    }
    app.timeline_list.splice(before..before, shown(app) - before);
    app.timeline_list.scroll_to_end();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let smoke_test = args.iter().any(|a| a == "--smoke-test");
    let preview_menu = args
        .iter()
        .find_map(|a| a.strip_prefix("--preview-menu=").map(str::to_string));
    let preview_theme = args
        .iter()
        .find_map(|a| a.strip_prefix("--preview-theme=").map(str::to_string));
    // `--preview-names=mixed`: people, chats, files and last messages with names in Arabic, Hebrew
    // and mixed text, together with any `--preview-menu`.
    let mixed = args.iter().any(|a| a == "--preview-names=mixed");
    // `--window-size=WIDTHxHEIGHT`, for screenshots of long showcases.
    let window_size = args
        .iter()
        .find_map(|a| a.strip_prefix("--window-size="))
        .and_then(|v| v.split_once('x'))
        .and_then(|(w, h)| Some((w.parse::<f32>().ok()?, h.parse::<f32>().ok()?)))
        .unwrap_or((1220.0, 800.0));

    gpui_kit::application()
        .with_assets(hushpeer_ui::material_assets())
        .run(move |cx| {
            let initial_theme = ThemeController::default();
            hushpeer_ui::init_hushpeer(cx, initial_theme);

            let options = title_bar_window_options(
                "Hushpeer",
                px(hushpeer_ui::TITLE_BAR_HEIGHT),
                size(px(window_size.0), px(window_size.1)),
                cx,
            );
            let (_win_handle, app_entity) = gpui_kit::open_window(
                options,
                cx,
                |window, cx| cx.new(|cx| HushpeerApp::new(initial_theme, window, cx)),
            )
            .expect("failed to open Hushpeer desktop window");

            if mixed || preview_menu.is_some() {
                app_entity.update(cx, |app, _| app.keep_nothing());
            }
            if mixed {
                app_entity.update(cx, |app, cx| {
                    mixed_names(app);
                    cx.notify();
                });
            }
            if preview_menu.is_some() || preview_theme.is_some() {
                let win_handle = _win_handle;
                let app_for_menu = app_entity.clone();
                let menu_opt = preview_menu.clone();
                let theme_opt = preview_theme.clone();
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(350))
                        .await;
                    let _ = win_handle.update(cx, |_, window, cx| {
                        let _ = app_for_menu.update(cx, |app, cx| {
                            if let Some(t) = theme_opt.as_deref() {
                                use gpui_kit_material::color::themes::{ThemeId, ThemeMode};
                                match t {
                                    "light" => {
                                        app.theme.theme_id = ThemeId::Baseline;
                                        app.theme.mode = ThemeMode::Light;
                                    }
                                    "dark" => {
                                        app.theme.theme_id = ThemeId::Expressive;
                                        app.theme.mode = ThemeMode::Dark;
                                    }
                                    _ => {}
                                }
                                app.preview_theme_transition(window, cx);
                            }
                            if let Some(menu_kind) = menu_opt.as_deref() {
                                match menu_kind {
                                    "emoji" => {
                                        app.emoji_picker_open = true;
                                        cx.notify();
                                    }
                                    "emoji-flags" => {
                                        app.emoji_cat_idx = 9;
                                        app.emoji_picker_open = true;
                                        cx.notify();
                                    }
                                    "emoji-flags-bottom" => {
                                        app.emoji_cat_idx = 9;
                                        app.emoji_picker_open = true;
                                        app.emoji_scroll.set_offset(gpui::point(gpui::px(0.0), gpui::px(-1400.0)));
                                        cx.notify();
                                    }
                                    "emoji-symbols" => {
                                        app.emoji_cat_idx = 8;
                                        app.emoji_picker_open = true;
                                        cx.notify();
                                    }
                                    "emoji-smileys" => {
                                        app.emoji_cat_idx = 1;
                                        app.emoji_picker_open = true;
                                        cx.notify();
                                    }
                                    "emoji-mid" => {
                                        app.emoji_picker_open = true;
                                        cx.notify();
                                    }
                                    "attach" => {
                                        app.mobile_in_chat = true;
                                        app.media_tray_open = true;
                                        cx.notify();
                                    }
                                    "attach-he" => {
                                        app.mobile_in_chat = true;
                                        app.shoutout_lang_idx = 1;
                                        app.media_tray_open = true;
                                        cx.notify();
                                    }
                                    "attach-ar" => {
                                        app.mobile_in_chat = true;
                                        app.shoutout_lang_idx = 2;
                                        app.media_tray_open = true;
                                        cx.notify();
                                    }
                                    m if m.starts_with("perf-") => {
                                        // perf-styled-<seconds> or perf-plain-<seconds>
                                        let mut parts = m["perf-".len()..].split('-');
                                        let styled = parts.next() == Some("styled");
                                        let seconds = parts.next().and_then(|s| s.parse().ok()).unwrap_or(20);
                                        app.mobile_in_chat = true;
                                        app.start_perf_run(styled, seconds, cx);
                                    }
                                    m if m.starts_with("funky-matrix-") => {
                                        app.style_matrix_page = m["funky-matrix-".len()..].parse().ok();
                                        cx.notify();
                                    }
                                    m if m.starts_with("funky-showcase-") || m.starts_with("chat-showcase-") => {
                                        use hushpeer_core::{DeliveryState, FunkyStyle, MsgKind, SUPPORTED_LANGUAGES};
                                        app.mobile_in_chat = true;
                                        let cid = app.active_conv;
                                        let wrap_w = app.current_wrap_width();
                                        let me = app.store.me;
                                        let peer = app
                                            .store
                                            .conv(cid)
                                            .and_then(|c| match &c.kind {
                                                hushpeer_core::ConvKind::Direct { peer, .. } => Some(*peer),
                                                hushpeer_core::ConvKind::Group { members, .. } => {
                                                    members.iter().find(|(u, _)| *u != me).map(|(u, _)| *u)
                                                }
                                            })
                                            .unwrap_or(me);
                                        // Every style once, with emoji in the text.
                                        let all_styles: Vec<(&str, FunkyStyle, bool)> = {
                                            let words = [
                                                "NICE 🔥", "GHG 🇨🇦", "BOOM 💥!", "Neon 🌙", "FIRE! 🧡",
                                                "Vibes ✨", "Issue Nº 7", "RETRO 📼", "SYS::OK 🤖",
                                                "Party 🎉", "GLITCH 👾", "Candy 🍭!",
                                            ];
                                            FunkyStyle::ALL
                                                .into_iter()
                                                .zip(words)
                                                .enumerate()
                                                .map(|(i, (st, w))| (w, st, i % 2 == 0))
                                                .collect()
                                        };
                                        // One page of 12 languages, each in a different style.
                                        let world_page: Vec<(&str, FunkyStyle, bool)> = menu_kind
                                            .strip_prefix("funky-showcase-world-")
                                            .and_then(|p| p.parse::<usize>().ok())
                                            .map(|page| {
                                                SUPPORTED_LANGUAGES
                                                    .iter()
                                                    .enumerate()
                                                    .skip(page * 12)
                                                    .take(12)
                                                    .map(|(i, l)| (l.sample, FunkyStyle::ALL[i % 12], i % 2 == 0))
                                                    .collect()
                                            })
                                            .unwrap_or_default();
                                        // Mixed-language and mixed-direction messages.
                                        let mixed: Vec<(&str, FunkyStyle, bool)> = vec![
                                            ("يلا GO! 🎉", FunkyStyle::Extrude, true),
                                            ("Hello שלום 2026", FunkyStyle::Sticker, false),
                                            ("東京 Tokyo ✈️", FunkyStyle::Neon, true),
                                            ("नमस्ते Hello 🙏", FunkyStyle::Wave, false),
                                            ("مرحبا Bob! كيف الحال؟", FunkyStyle::Ribbon, true),
                                            ("Ура! Μπράβο! ¡Olé!", FunkyStyle::Retro, false),
                                            ("שלום عليكم 🇮🇱🇵🇸", FunkyStyle::Rainbow, true),
                                            ("대박 すごい 太棒了", FunkyStyle::Glitch, false),
                                        ];
                                        let diacritics: Vec<(&str, FunkyStyle, bool)> = vec![
                                            ("مَبْرُوكٌ!", FunkyStyle::Extrude, true),
                                            ("يَلَّا بِنَا", FunkyStyle::Sticker, false),
                                            ("بِسْمِ ٱللَّهِ", FunkyStyle::Editorial, true),
                                            ("حُبِّي ❤️", FunkyStyle::Neon, false),
                                            ("שָׁלוֹם!", FunkyStyle::Extrude, true),
                                            ("מַזָּל טוֹב 🎉", FunkyStyle::Rainbow, false),
                                            ("בְּרֵאשִׁ֖ית", FunkyStyle::Brush, true),
                                            ("סַבָּבָּה", FunkyStyle::Glitch, false),
                                        ];
                                        // Words longer than a bubble: they must break between letters.
                                        let long_words: Vec<(&str, FunkyStyle, bool)> = vec![
                                            ("GGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGGG", FunkyStyle::Slant, true),
                                            ("HAHAHAHAHAHAHAHAHAHAHAHAHAHAHAHAHAHAHAHAHAHAHAHA", FunkyStyle::Neon, false),
                                            ("هههههههههههههههههههههههههههههههههههههههههههههههه", FunkyStyle::Wave, true),
                                            ("YESSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSSS", FunkyStyle::Retro, false),
                                        ];
                                        let samples: &[(&str, FunkyStyle, bool)] = match menu_kind {
                                            "chat-showcase-long" => &long_words,
                                            "funky-showcase-styles" => &all_styles,
                                            "funky-showcase-diacritics" => &diacritics,
                                            "funky-showcase-mixed" => &mixed,
                                            m if m.starts_with("funky-showcase-world-") => &world_page,
                                            "funky-showcase-he" => &[
                                                ("מדהים!", FunkyStyle::Extrude, true),
                                                ("יאללה!", FunkyStyle::Sticker, false),
                                                ("שלום ואהבה", FunkyStyle::Brush, true),
                                                ("מזל טוב", FunkyStyle::Editorial, false),
                                                ("אש לילה!", FunkyStyle::Neon, true),
                                                ("מטורף!", FunkyStyle::Retro, false),
                                                ("קוד נקי", FunkyStyle::Mono, true),
                                                ("חבל על הזמן", FunkyStyle::Ribbon, false),
                                            ],
                                            "funky-showcase-ar" => &[
                                                ("رهيب!", FunkyStyle::Extrude, true),
                                                ("يلا بينا!", FunkyStyle::Sticker, false),
                                                ("يا سلام عليك", FunkyStyle::Brush, true),
                                                ("مبروك يا بطل", FunkyStyle::Editorial, false),
                                                ("نار يا حبيبي", FunkyStyle::Neon, true),
                                                ("ولعت الليلة", FunkyStyle::Wave, false),
                                                ("خرافي!", FunkyStyle::Retro, true),
                                                ("كفو والله", FunkyStyle::Ribbon, false),
                                            ],
                                            "funky-showcase-global" => &[
                                                ("¡VAMOS!", FunkyStyle::Extrude, true),
                                                ("УРА СУПЕР!", FunkyStyle::Retro, false),
                                                ("すごい最高!", FunkyStyle::Ribbon, true),
                                                ("대박!", FunkyStyle::Sticker, false),
                                                ("शानदार वाह!", FunkyStyle::Brush, true),
                                                ("ΜΠΡΑΒΟ!", FunkyStyle::Editorial, false),
                                                ("สุดยอด!", FunkyStyle::Neon, true),
                                                ("მაგარია!", FunkyStyle::Mono, false),
                                            ],
                                            _ => &[
                                                ("NEON GLOW", FunkyStyle::Neon, true),
                                                ("STICKER!", FunkyStyle::Sticker, false),
                                                ("Midnight Vibes", FunkyStyle::Brush, true),
                                                ("Editorial Issue", FunkyStyle::Editorial, false),
                                                ("RETRO POP", FunkyStyle::Retro, true),
                                                ("SYS::OK", FunkyStyle::Mono, false),
                                                ("M3 Expressive", FunkyStyle::Ribbon, true),
                                            ],
                                        };
                                        // Plain chat bubbles in many languages and directions.
                                        let plain: Vec<(&str, bool)> = vec![
                                            ("مرحبا! هذه رسالة طويلة باللغة العربية لنتأكد من أن الأسطر تلتف بالترتيب الصحيح من اليمين إلى اليسار.", false),
                                            ("שלום! זו הודעה ארוכה בעברית כדי לבדוק שהשורות נשברות בסדר הנכון מימין לשמאל, גם עם 2026 ו-Hushpeer.", true),
                                            ("Mixed: hello مرحبا שלום नमस्ते 你好 こんにちは 안녕하세요 🎉🇨🇦", false),
                                            ("سلام دوستان، امروز ساعت ۸ همدیگر را ببینیم؟ 🙂", true),
                                            ("ہم کل ملیں گے، ان شاء اللہ", false),
                                            ("नमस्ते दोस्तों! आज शाम मिलते हैं।", true),
                                            ("สวัสดีครับ วันนี้อากาศดีมาก", false),
                                            ("ሰላም! እንዴት ነህ?", true),
                                            ("Γεια σας! Привет! Բարեւ! გამარჯობა!", false),
                                        ];
                                        // Context-aware direction: messages whose first word is in the other
                                        // language, and numbers, links and phrases that used to scramble.
                                        let intent: Vec<(&str, bool)> = vec![
                                            ("Hey حبيبي كيف حالك؟ اشتقتلك كثير", false),
                                            ("Zoom ב-10:30, אל תאחרו! הקישור: https://meet.example/abc", true),
                                            ("محمد said he'll be late, start without him", false),
                                            ("שלום everyone, the meeting moved to Thursday", true),
                                            ("قلت له Hello, how are you ثم ذهب", false),
                                            ("תתקשר אליי ל +972 50 123 4567 אחרי 18:00", true),
                                            ("شغل الـ API على Windows 11 ما اشتغل، جرب v2.0", false),
                                            ("He said مرحبا بكم to everyone (and smiled)", true),
                                            ("😂😂", false),
                                        ];
                                        // Every Arabic and Hebrew diacritic.
                                        let marks: Vec<(&str, bool)> = vec![
                                            ("بِسْمِ ٱللَّهِ ٱلرَّحْمَٰنِ ٱلرَّحِيمِ", false),
                                            ("ٱلْحَمْدُ لِلَّهِ رَبِّ ٱلْعَٰلَمِينَ ۝٢", true),
                                            ("ذَٰلِكَ ٱلْكِتَٰبُ لَا رَيْبَ ۛ فِيهِ ۛ هُدًى لِّلْمُتَّقِينَ", false),
                                            ("שָׁלוֹם עֲלֵיכֶם, מַה שְּׁלוֹמְךָ?", true),
                                            ("בְּרֵאשִׁ֖ית בָּרָ֣א אֱלֹהִ֑ים אֵ֥ת הַשָּׁמַ֖יִם וְאֵ֥ת הָאָֽרֶץ׃", false),
                                            ("كَيْفَ حَالُكَ؟ I'm fine, شُكْرًا!", true),
                                        ];
                                        let long_plain: Vec<(&str, bool)> = vec![
                                            ("Pneumonoultramicroscopicsilicovolcanoconiosisandthensomemorelettersthatkeepgoingforeverandever", true),
                                            ("ههههههههههههههههههههههههههههههههههههههههههههههههههههههههههههههههههههههههه", false),
                                            ("https://example.com/a/very/long/path/without/any/spaces/that/should/still/wrap/inside/the/bubble?x=1", true),
                                            ("Normal text then aloooooooooooooooooooooooooooooooooooooooooooooooooooooooongword then normal", false),
                                        ];
                                        let plain: Vec<(&str, bool)> = match menu_kind {
                                            "chat-showcase-long" => long_plain,
                                            "chat-showcase-intent" => intent,
                                            "chat-showcase-diacritics" => marks,
                                            _ => plain,
                                        };
                                        let old_len = app.store.conv(cid).map_or(0, |c| c.messages.len());
                                        if menu_kind.starts_with("chat-showcase-") {
                                            for &(txt, is_me) in &plain {
                                                let sender = if is_me { me } else { peer };
                                                let _ = app.store.append_message(
                                                    cid,
                                                    sender,
                                                    txt,
                                                    MsgKind::Regular,
                                                    None,
                                                    DeliveryState::Read,
                                                    false,
                                                    wrap_w,
                                                );
                                            }
                                        }
                                        let samples: &[(&str, FunkyStyle, bool)] =
                                            if menu_kind.starts_with("chat-") && menu_kind != "chat-showcase-long" {
                                                &[]
                                            } else {
                                                samples
                                            };
                                        for &(txt, style, is_me) in samples {
                                            let (k, enc) = style.encode(txt);
                                            let sender = if is_me { me } else { peer };
                                            let _ = app.store.append_message(
                                                cid,
                                                sender,
                                                &enc,
                                                k,
                                                None,
                                                DeliveryState::Read,
                                                false,
                                                wrap_w,
                                            );
                                        }
                                        let new_len = app.store.conv(cid).map_or(0, |c| c.messages.len());
                                        if new_len > old_len {
                                            if old_len > 0 {
                                                app.timeline_list.remeasure_items((old_len - 1)..old_len);
                                            }
                                            app.timeline_list.splice(old_len..old_len, new_len - old_len);
                                            app.timeline_list.scroll_to_end();
                                        }
                                        cx.notify();
                                    }
                                    m if m.starts_with("composer-") => {
                                        app.mobile_in_chat = true;
                                        let text = match m {
                                            "composer-ar" => "السلام عليكم يا شباب 👋 الساعة 8",
                                            "composer-he" => "שלום לכולם! נתראה ב-8 🎉",
                                            "composer-intent" => "Hey حبيبي كيف حالك؟ الاجتماع على Zoom الساعة 10:30",
                                            "composer-long" => "مرحبا يا جماعة! حبيت أذكركم إن الاجتماع بكرة الساعة 10:30 على Zoom، والرابط هو https://meet.example/abc. لا تتأخروا لو سمحتم 🙏",
                                            "composer-overflow" => "שורה 1\nשורה 2: Zoom ב-10:30\nLine 3 in English\nسطر 4 بالعربي\nשורה 5\nLine 6\nسطر 7\nשורה 8 אחרונה",
                                            "composer-marks" => "بِسْمِ ٱللَّهِ ٱلرَّحْمَٰنِ ٱلرَّحِيمِ — שָׁלוֹם עֲלֵיכֶם",
                                            _ => "Hi שלום مرحبا नमस्ते 你好 🇨🇦",
                                        };
                                        app.composer_state.update(cx, |s, cx| {
                                            s.set_value(text, window, cx);
                                            s.focus(window, cx);
                                        });
                                        cx.notify();
                                    }
                                    "call-group" => {
                                        let cid = app.active_conv;
                                        app.start_voice_call(cid, cx);
                                    }
                                    "call-video" => {
                                        if let Some(dm_id) = app
                                            .store
                                            .convs
                                            .iter()
                                            .find(|c| !c.is_group())
                                            .map(|c| c.id)
                                        {
                                            app.select_conversation(dm_id, window, cx);
                                            app.start_video_call(dm_id, cx);
                                        }
                                    }
                                    "camera" => {
                                        app.open_camera_capture(cx);
                                    }
                                    "btn-group-press" => {
                                        app.preview_press_group = true;
                                        cx.notify();
                                    }
                                    "call-private" => {
                                        if let Some(dm_id) = app
                                            .store
                                            .convs
                                            .iter()
                                            .find(|c| !c.is_group())
                                            .map(|c| c.id)
                                        {
                                            app.select_conversation(dm_id, window, cx);
                                            app.start_voice_call(dm_id, cx);
                                        }
                                    }
                                    "call-mini" => {
                                        let cid = app.active_conv;
                                        app.start_voice_call(cid, cx);
                                        app.toggle_call_minimize(cx);
                                    }
                                    "voice-rec" => {
                                        app.mobile_in_chat = true;
                                        app.start_voice_recording_preview(cx);
                                    }
                                    "voice-playing" => {
                                        app.mobile_in_chat = true;
                                        if let Some((mid, dur)) = app
                                            .store
                                            .conv(app.active_conv)
                                            .and_then(|c| {
                                                c.messages
                                                    .iter()
                                                    .rev()
                                                    .find(|m| m.kind() == MsgKind::VoiceNote)
                                                    .and_then(|m| {
                                                        let raw = app.store.arena.get(m.text_span());
                                                        hushpeer_core::AttachmentData::decode(
                                                            m.kind(),
                                                            raw,
                                                        )
                                                        .and_then(|(att, _)| match att {
                                                            hushpeer_core::AttachmentData::Voice {
                                                                duration_sec,
                                                                ..
                                                            } => Some((m.msg_id(), duration_sec)),
                                                            _ => None,
                                                        })
                                                    })
                                            })
                                        {
                                            app.seek_voice_playback(mid, dur, 0.44, cx);
                                        }
                                    }
                                    "media-dm" => {
                                        app.mobile_in_chat = true;
                                        if let Some(dm_id) = app
                                            .store
                                            .convs
                                            .iter()
                                            .find(|c| c.title == "Elena Vance")
                                            .or_else(|| app.store.convs.iter().find(|c| !c.is_group()))
                                            .map(|c| c.id)
                                        {
                                            app.select_conversation(dm_id, window, cx);
                                        }
                                    }
                                    "media-playing" => {
                                        app.mobile_in_chat = true;
                                        let mut found_vid = None;
                                        let mut found_vid_idx = None;
                                        let mut found_voice = None;
                                        if let Some(c) = app.store.conv(app.active_conv) {
                                            for (idx, m) in c.messages.iter().enumerate().rev() {
                                                let raw = app.store.arena.get(m.text_span());
                                                if let Some((att, _)) =
                                                    hushpeer_core::AttachmentData::decode(m.kind(), raw)
                                                {
                                                    match att {
                                                        hushpeer_core::AttachmentData::Video {
                                                            duration_sec,
                                                            ..
                                                        } if found_vid.is_none() => {
                                                            found_vid =
                                                                Some((m.msg_id(), duration_sec));
                                                            found_vid_idx = Some(idx);
                                                        }
                                                        hushpeer_core::AttachmentData::Voice {
                                                            duration_sec,
                                                            ..
                                                        } if found_voice.is_none() => {
                                                            found_voice =
                                                                Some((m.msg_id(), duration_sec));
                                                        }
                                                        _ => {}
                                                    }
                                                }
                                            }
                                        }
                                        if let Some(vidx) = found_vid_idx {
                                            app.jump_to_message_index(vidx.saturating_sub(1), cx);
                                        }
                                        if let Some((mid, dur)) = found_vid {
                                            app.seek_video_playback(mid, dur, 0.44, cx);
                                        }
                                        if let Some((mid, dur)) = found_voice {
                                            app.seek_voice_playback(mid, dur, 0.48, cx);
                                        }
                                    }
                                    "media-video-idle" => {
                                        app.mobile_in_chat = true;
                                        let vid_idx = app.store.conv(app.active_conv).and_then(|c| {
                                            c.messages.iter().enumerate().rev().find_map(|(idx, m)| {
                                                let raw = app.store.arena.get(m.text_span());
                                                matches!(
                                                    hushpeer_core::AttachmentData::decode(m.kind(), raw),
                                                    Some((hushpeer_core::AttachmentData::Video { .. }, _))
                                                )
                                                .then_some(idx)
                                            })
                                        });
                                        if let Some(vidx) = vid_idx {
                                            app.jump_to_message_index(vidx.saturating_sub(1), cx);
                                        }
                                    }
                                    "lightbox-photo" => {
                                        app.mobile_in_chat = true;
                                        let photo_found = app
                                            .store
                                            .convs
                                            .iter()
                                            .flat_map(|c| c.messages.iter().rev())
                                            .find_map(|m| {
                                                let raw = app.store.arena.get(m.text_span());
                                                hushpeer_core::AttachmentData::decode(m.kind(), raw)
                                                    .and_then(|(att, _)| match att {
                                                        hushpeer_core::AttachmentData::Photo {
                                                            path,
                                                            name,
                                                            size_label,
                                                        } => Some((
                                                            m.msg_id(),
                                                            hushpeer_ui::app::LightboxMedia::Photo {
                                                                path,
                                                                name,
                                                                size_label,
                                                                is_out: m.is_outgoing(),
                                                            },
                                                        )),
                                                        _ => None,
                                                    })
                                            });
                                        if let Some((mid, media)) = photo_found {
                                            app.open_media_lightbox(mid, media, cx);
                                            app.set_lightbox_zoom(1.75, cx);
                                        }
                                    }
                                    "lightbox-video" => {
                                        app.mobile_in_chat = true;
                                        let video_found = app
                                            .store
                                            .convs
                                            .iter()
                                            .flat_map(|c| c.messages.iter().rev())
                                            .find_map(|m| {
                                                let raw = app.store.arena.get(m.text_span());
                                                hushpeer_core::AttachmentData::decode(m.kind(), raw)
                                                    .and_then(|(att, _)| match att {
                                                        hushpeer_core::AttachmentData::Video {
                                                            path,
                                                            name,
                                                            size_label,
                                                            duration_sec,
                                                        } => Some((
                                                            m.msg_id(),
                                                            duration_sec,
                                                            hushpeer_ui::app::LightboxMedia::Video {
                                                                path,
                                                                name,
                                                                size_label,
                                                                duration_sec,
                                                            },
                                                        )),
                                                        _ => None,
                                                    })
                                            });
                                        if let Some((mid, dur, media)) = video_found {
                                            app.seek_video_playback(mid, dur, 0.42, cx);
                                            app.open_media_lightbox(mid, media, cx);
                                        }
                                    }
                                    "send-jelly" => {
                                        app.composer_state.update(cx, |s, cx| {
                                            s.set_value("hi", window, cx);
                                        });
                                        app.send_current_message(window, cx);
                                    }
                                    "send-flags" => {
                                        app.composer_state.update(cx, |s, cx| {
                                            s.set_value("Flags test 🇪🇬 🇺🇸 🇯🇵 🇵🇸 🏴󠁧󠁢󠁥󠁮󠁧󠁿 🏴󠁧󠁢󠁳󠁣󠁴󠁿 🏴󠁧󠁢󠁷󠁬󠁳󠁿", window, cx);
                                        });
                                        app.send_current_message(window, cx);
                                    }
                                    "emoji-input-chat" => {
                                        let chat_msg = hushpeer_ui::encode_emojis_for_input(
                                            "🇻🇦🇻🇨🇹🇿 🏴󠁧󠁢󠁥󠁮󠁧󠁿🏴󠁧󠁢󠁳󠁣󠁴󠁿🏴󠁧󠁢󠁷󠁬󠁳󠁿 🏴‍☠️ 🏳️‍🌈 1️⃣#️⃣♠️♥️©️ ✈️☀️⚠️ 🩷🫨🐦‍🔥🍋‍🟩🙂‍↔️👨‍👩‍👧‍👦",
                                        )
                                        .into_owned();
                                        app.composer_state.update(cx, |s, cx| {
                                            s.set_value(chat_msg, window, cx);
                                        });
                                        app.send_current_message(window, cx);
                                        let draft_msg = hushpeer_ui::encode_emojis_for_input(
                                            "🇻🇦🇻🇨🇹🇿 🏴󠁧󠁢󠁥󠁮󠁧󠁿🏴󠁧󠁢󠁳󠁣󠁴󠁿🏴󠁧󠁢󠁷󠁬󠁳󠁿 🏴‍☠️ 1️⃣#️⃣©️♠️ ✈️☀️ 🩷🫨🐦‍🔥 Hi 123",
                                        )
                                        .into_owned();
                                        app.composer_state.update(cx, |s, cx| {
                                            s.set_value(draft_msg, window, cx);
                                        });
                                    }
                                    "typing" => {
                                        let cid = app.active_conv;
                                        let peer = app
                                            .store
                                            .conv(cid)
                                            .and_then(|c| match &c.kind {
                                                hushpeer_core::ConvKind::Direct { peer, .. } => {
                                                    Some(*peer)
                                                }
                                                hushpeer_core::ConvKind::Group {
                                                    members, ..
                                                } => members
                                                    .iter()
                                                    .find(|(u, _)| *u != app.store.me)
                                                    .map(|(u, _)| *u),
                                            });
                                        if let Some(uid) = peer {
                                            app.store.set_typing(cid, uid, true);
                                            cx.notify();
                                        }
                                    }
                                    "sidebar-closed" => {
                                        app.chats_menu_open = false;
                                        cx.notify();
                                    }
                                    "context" | "context-out" => {
                                        app.mobile_in_chat = true;
                                        if let Some(mid) = app
                                            .store
                                            .conv(app.active_conv)
                                            .and_then(|c| {
                                                c.messages
                                                    .iter()
                                                    .rev()
                                                    .find(|m| m.is_outgoing() && m.kind() == MsgKind::Regular)
                                                    .or_else(|| c.messages.iter().rev().find(|m| m.is_outgoing()))
                                                    .or_else(|| c.messages.last())
                                                    .map(|m| m.msg_id())
                                            })
                                        {
                                            app.open_context_menu(
                                                mid,
                                                gpui::point(px(220.0), px(250.0)),
                                                cx,
                                            );
                                        }
                                    }
                                    "context-in" => {
                                        app.mobile_in_chat = true;
                                        if let Some(mid) = app
                                            .store
                                            .conv(app.active_conv)
                                            .and_then(|c| {
                                                c.messages
                                                    .iter()
                                                    .rev()
                                                    .find(|m| !m.is_outgoing() && m.kind() == MsgKind::Regular)
                                                    .map(|m| m.msg_id())
                                            })
                                        {
                                            app.open_context_menu(
                                                mid,
                                                gpui::point(px(200.0), px(280.0)),
                                                cx,
                                            );
                                        }
                                    }
                                    "edit-msg" => {
                                        app.mobile_in_chat = true;
                                        if let Some(mid) = app
                                            .store
                                            .conv(app.active_conv)
                                            .and_then(|c| {
                                                c.messages
                                                    .iter()
                                                    .rev()
                                                    .find(|m| m.is_outgoing() && m.kind() == MsgKind::Regular)
                                                    .or_else(|| c.messages.iter().rev().find(|m| m.is_editable()))
                                                    .map(|m| m.msg_id())
                                            })
                                        {
                                            app.start_edit_message(mid, window, cx);
                                        }
                                    }
                                    "edited-fwd" => {
                                        app.mobile_in_chat = true;
                                        let active = app.active_conv;
                                        let wrap_w = app.current_wrap_width();
                                        if let Some(mid) = app
                                            .store
                                            .conv(active)
                                            .and_then(|c| {
                                                c.messages
                                                    .iter()
                                                    .rev()
                                                    .find(|m| m.is_outgoing() && m.kind() == MsgKind::Regular)
                                                    .or_else(|| c.messages.iter().rev().find(|m| m.is_editable()))
                                                    .map(|m| m.msg_id())
                                            })
                                        {
                                            let _ = app.store.edit_message(
                                                active,
                                                mid,
                                                "Soundcheck starts at 8:30 PM — bring earplugs!",
                                                wrap_w,
                                            );
                                            let old_len = app.store.conv(active).map_or(0, |c| c.messages.len());
                                            let created = app.store.forward_message(active, mid, &[active], wrap_w);
                                            if let Some(idx) = app
                                                .store
                                                .conv(active)
                                                .and_then(|c| c.find_msg_index(mid))
                                            {
                                                app.timeline_list.remeasure_items(idx..(idx + 1));
                                            }
                                            if !created.is_empty() {
                                                let (_, fwd_mid) = created[0];
                                                let _ = app.store.edit_message(
                                                    active,
                                                    fwd_mid,
                                                    "Soundcheck starts at 8:30 PM — bring earplugs! (updated)",
                                                    wrap_w,
                                                );
                                                if old_len > 0 {
                                                    app.timeline_list.remeasure_items((old_len - 1)..old_len);
                                                }
                                                app.timeline_list.splice(old_len..old_len, created.len());
                                                app.timeline_list.scroll_to_end();
                                            }
                                            cx.notify();
                                        }
                                    }
                                    "forward-dialog" => {
                                        app.mobile_in_chat = true;
                                        if let Some(mid) = app
                                            .store
                                            .conv(app.active_conv)
                                            .and_then(|c| {
                                                c.messages
                                                    .iter()
                                                    .rev()
                                                    .find(|m| m.kind() == MsgKind::Regular)
                                                    .map(|m| m.msg_id())
                                            })
                                        {
                                            app.open_forward_dialog(mid, cx);
                                            if let Some(target) = app
                                                .store
                                                .convs
                                                .iter()
                                                .find(|c| c.id != app.active_conv && c.can_user_send(app.store.me))
                                                .map(|c| c.id)
                                            {
                                                app.toggle_forward_conv(target, cx);
                                            }
                                        }
                                    }
                                    "read-by-dialog" => {
                                        app.mobile_in_chat = true;
                                        if let Some(mid) = app
                                            .store
                                            .conv(app.active_conv)
                                            .and_then(|c| {
                                                c.messages
                                                    .iter()
                                                    .rev()
                                                    .find(|m| m.is_outgoing() && m.kind() == MsgKind::Regular)
                                                    .or_else(|| c.messages.iter().rev().find(|m| m.is_outgoing()))
                                                    .map(|m| m.msg_id())
                                            })
                                        {
                                            app.open_read_receipts_dialog(mid, cx);
                                        }
                                    }
                                    "double-tap-heart" => {
                                        app.mobile_in_chat = true;
                                        if let Some(mid) = app
                                            .store
                                            .conv(app.active_conv)
                                            .and_then(|c| {
                                                c.messages
                                                    .iter()
                                                    .rev()
                                                    .find(|m| {
                                                        !m.is_outgoing()
                                                            && m.kind() == MsgKind::Regular
                                                            && !m.has_reactions()
                                                    })
                                                    .or_else(|| {
                                                        c.messages
                                                            .iter()
                                                            .rev()
                                                            .find(|m| !m.is_outgoing() && m.kind() == MsgKind::Regular)
                                                    })
                                                    .map(|m| m.msg_id())
                                            })
                                        {
                                            app.trigger_double_tap_heart(mid, cx);
                                        }
                                    }
                                    "info" | "info-group" => {
                                        app.show_info_drawer = true;
                                        cx.notify();
                                    }
                                    "info-group-ro" => {
                                        let cid = app.active_conv;
                                        app.set_group_read_only(cid, true, cx);
                                        app.show_info_drawer = true;
                                        cx.notify();
                                    }
                                    "invite-link" => {
                                        app.show_info_drawer = true;
                                        app.open_invite_link_dialog(cx);
                                    }
                                    "add-contacts" => {
                                        app.show_info_drawer = true;
                                        app.open_add_contacts_dialog(cx);
                                        if let Some(uid) = app.store.users.iter().find(|u| u.name == "Marcus Chen").map(|u| u.id) {
                                            app.toggle_add_contact_selection(uid, cx);
                                        }
                                    }
                                    "info-muted" => {
                                        let cid = app.active_conv;
                                        if let Some(c) = app.store.conv_mut(cid) {
                                            c.set_mute(Some(hushpeer_core::MuteDuration::Forever));
                                        }
                                        app.show_info_drawer = true;
                                        cx.notify();
                                    }
                                    "in-chat-search" => {
                                        app.in_chat_search_open = true;
                                        app.in_chat_search_state.update(cx, |s, cx| {
                                            s.focus(window, cx);
                                        });
                                        cx.notify();
                                    }
                                    "info-dm" | "info-dm-voice" | "info-dm-links" => {
                                        if let Some(dm_id) = app
                                            .store
                                            .convs
                                            .iter()
                                            .find(|c| !c.is_group())
                                            .map(|c| c.id)
                                        {
                                            app.select_conversation(dm_id, window, cx);
                                            app.info_media_tab = match menu_kind {
                                                "info-dm-voice" => 1,
                                                "info-dm-links" => 2,
                                                _ => 0,
                                            };
                                            app.show_info_drawer = true;
                                            cx.notify();
                                        }
                                    }
                                    "chat-ctx" => {
                                        if let Some(cid) = app.store.convs.first().map(|c| c.id) {
                                            app.open_chat_context_menu(
                                                cid,
                                                gpui::point(px(210.0), px(230.0)),
                                                cx,
                                            );
                                            app.chat_context_mute_expanded = true;
                                            cx.notify();
                                        }
                                    }
                                    "settings" => {
                                        app.settings_dialog_open = true;
                                        cx.notify();
                                    }
                                    "newchat" => {
                                        app.open_new_chat_dialog(window, cx);
                                    }
                                    _ => {}
                                }
                            }
                        });
                    });
                })
                .detach();
            }

            if smoke_test {
                let win_handle = _win_handle;
                cx.spawn(async move |cx| {
                    cx.background_executor()
                        .timer(Duration::from_millis(650))
                        .await;
                    let _ = win_handle.update(cx, |_, window, cx| {
                        let _ = app_entity.update(cx, |app, cx| {
                            let bench_cid = app
                                .store
                                .convs
                                .iter()
                                .find(|c| c.messages.len() >= 50_000)
                                .map(|c| c.id)
                                .expect("50k history chat present");
                            app.select_conversation(bench_cid, window, cx);
                            app.inject_50k_stress(window, cx);
                            let stats = app.store.memory_stats();
                            let conv = app.store.conv(bench_cid).unwrap();
                            let slice = conv.height_index.visible_range(1_200_000.0, 760.0, 6);
                            let has_voice = app
                                .store
                                .convs
                                .first()
                                .unwrap()
                                .messages
                                .iter()
                                .any(|m| m.kind() == MsgKind::VoiceNote);
                            let has_media = app
                                .store
                                .convs
                                .first()
                                .unwrap()
                                .messages
                                .iter()
                                .any(|m| m.kind() == MsgKind::MediaAttachment);
                            let line = format!(
                                "HUSHPEER_SMOKE_OK msgs={} ram_kb={} slice={}..{} voice={} media={} font={}",
                                stats.total_messages,
                                stats.total_bytes / 1024,
                                slice.range.start,
                                slice.range.end,
                                has_voice,
                                has_media,
                                hushpeer_ui::brand_font_family()
                            );
                            let _ = std::fs::write(
                                std::env::temp_dir().join("hushpeer_smoke.txt"),
                                &line,
                            );
                            println!("{line}");
                        });
                    });
                    cx.background_executor()
                        .timer(Duration::from_millis(200))
                        .await;
                    let _ = cx.update(|cx| cx.quit());
                })
                .detach();
            }
        });
}
