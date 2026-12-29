//! Hushpeer Core — Ultra-low-RAM arena storage, O(log N) prefix-sum virtualizer, and search.

pub mod arena;
pub mod bidi_caret;
pub mod bidi_intent;
pub mod bidi_islands;
pub mod bidi_labels;
pub mod edit_units;
#[cfg(test)]
mod bidi_stress;
pub mod bidi_learn;
mod bidi_phrases;
pub mod bidi_reader;
mod bidi_verbs;
#[cfg(test)]
mod intent_blind;
#[cfg(test)]
mod intent_corpus;
#[cfg(test)]
mod intent_training;
pub mod model;
pub mod search;
pub mod seed;
pub mod storage;
pub mod virtual_index;

pub use arena::{TextArena, TextSpan};
pub use model::{
    AttachmentData, ChainPos, ChatFilter, ChatStore, CompactMessage, ComposerFxMode, ConvId,
    ConvKind, Conversation, DeliveryState, FunkyStyle, GroupRole, MemoryStats,
    Language, MessageReadReceipts, MsgId, MsgKind, MuteDuration, REACTION_EMOJIS, ReactionEntry,
    SUPPORTED_LANGUAGES, ScriptKind, User, UserId, detect_dominant_script, format_bytes,
    script_of, scripts_in, should_auto_funky, summarize_message_preview,
};
pub use search::{search_conversation, search_key};
pub use seed::create_seeded_store;
pub use storage::{ThemePrefs, decode_state, encode_state, load_state, save_state};
pub use virtual_index::{PrefixHeightIndex, VisibleSlice, date_day_bucket, estimate_row_height};

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn compact_message_is_exactly_24_bytes() {
        assert_eq!(std::mem::size_of::<CompactMessage>(), 24);
    }

    #[test]
    fn benchmark_100k_messages_memory_virtualization_and_search() {
        let mut store = create_seeded_store(520.0);
        let bench_cid = store
            .convs
            .iter()
            .find(|c| c.messages.len() >= 50_000)
            .expect("long history chat exists")
            .id;

        let t_inject = Instant::now();
        store.inject_stress_messages(bench_cid, 50_000, 520.0);
        let inject_elapsed = t_inject.elapsed();

        let conv = store.conv(bench_cid).unwrap();
        assert!(conv.messages.len() >= 100_000);

        let stats = store.memory_stats();
        println!(
            "100k+ stats: total_msgs={} arena_used={}KB total_ram={}KB ({:.2} MB) inject={:?}",
            stats.total_messages,
            stats.arena_used_bytes / 1024,
            stats.total_bytes / 1024,
            stats.total_bytes as f64 / (1024.0 * 1024.0),
            inject_elapsed
        );
        // Entire 100k+ store must stay well under 10 MB!
        assert!(stats.total_bytes < 10 * 1024 * 1024);

        // O(log N) viewport slicing across start, middle, and bottom
        let total_h = conv.height_index.total_height_px();
        let t_slice = Instant::now();
        let top_slice = conv.height_index.visible_range(0.0, 720.0, 6);
        let mid_slice = conv.height_index.visible_range(total_h * 0.5, 720.0, 6);
        let end_slice = conv.height_index.visible_range(total_h - 720.0, 720.0, 6);
        let slice_elapsed = t_slice.elapsed();

        println!(
            "slice top={:?} mid={:?} end={:?} elapsed={:?}",
            top_slice.range, mid_slice.range, end_slice.range, slice_elapsed
        );
        assert!(top_slice.range.len() < 45);
        assert!(mid_slice.range.len() < 45);
        assert!(end_slice.range.len() < 45);
        assert!(slice_elapsed.as_micros() < 1000);

        // Full-text search across 100k+ messages
        let t_search = Instant::now();
        let hits = search_conversation(&store.arena, &conv.messages, "coffee", 500);
        let search_elapsed = t_search.elapsed();
        println!("search hits={} elapsed={:?}", hits.len(), search_elapsed);
        assert_eq!(hits.len(), 500);
        assert!(search_elapsed.as_millis() < 25);
    }

    #[test]
    fn binary_persistence_round_trip() {
        let mut store = create_seeded_store(520.0);
        let cid = store.create_group_chat("Weekend Jam", "Synths & coffee", Vec::new());
        store.append_message(
            cid,
            store.me,
            "Ready for group voice call!",
            MsgKind::Regular,
            None,
            DeliveryState::Sent,
            true,
            520.0,
        );
        let prefs = ThemePrefs {
            theme_idx: 12,
            dark_mode: false,
            contrast_idx: 1,
        };
        let encoded = encode_state(&store, prefs);

        let mut fresh = create_seeded_store(520.0);
        let decoded_prefs = decode_state(&encoded, &mut fresh, 520.0).expect("valid crc");
        assert_eq!(decoded_prefs, prefs);
        let loaded = fresh.convs.iter().find(|c| c.title == "Weekend Jam").unwrap();
        assert!(loaded
            .messages
            .iter()
            .any(|m| fresh.arena.get(m.text_span()) == "Ready for group voice call!"));
    }

    #[test]
    fn attachment_payload_round_trip() {
        let img = AttachmentData::Photo {
            path: "C:/pics/encore.jpg".into(),
            name: "encore.jpg".into(),
            size_label: "1.4 MB".into(),
        };
        let (kind, encoded) = img.encode("Front row view!");
        assert_eq!(kind, MsgKind::MediaAttachment);
        let (decoded, cap) = AttachmentData::decode(kind, &encoded).unwrap();
        assert_eq!(decoded, img);
        assert_eq!(cap, "Front row view!");
        assert_eq!(
            summarize_message_preview(kind, &encoded),
            "📷 encore.jpg — Front row view!"
        );

        let vid = AttachmentData::Video {
            path: "C:/vids/encore.mp4".into(),
            name: "encore.mp4".into(),
            size_label: "14.2 MB".into(),
            duration_sec: 24,
        };
        let (vdkind, vdencoded) = vid.encode("Live encore");
        assert_eq!(vdkind, MsgKind::MediaAttachment);
        let (vddecoded, vdcap) = AttachmentData::decode(vdkind, &vdencoded).unwrap();
        assert_eq!(vddecoded, vid);
        assert_eq!(vdcap, "Live encore");
        assert_eq!(
            summarize_message_preview(vdkind, &vdencoded),
            "🎬 encore.mp4 (0:24) — Live encore"
        );

        let voice = AttachmentData::Voice {
            duration_sec: 14,
            bars: [4, 7, 11, 14, 9, 6, 12, 15, 10, 8, 5, 11, 13, 7, 4, 3],
        };
        let (vkind, vencoded) = voice.encode("");
        assert_eq!(vkind, MsgKind::VoiceNote);
        let (vdecoded, vcap) = AttachmentData::decode(vkind, &vencoded).unwrap();
        assert_eq!(vdecoded, voice);
        assert_eq!(vcap, "");
        assert_eq!(summarize_message_preview(vkind, &vencoded), "🎤 0:14");
    }

    #[test]
    fn chat_management_actions_and_persistence() {
        let mut store = create_seeded_store(520.0);
        let group_id = store.convs.iter().find(|c| c.is_group()).unwrap().id;
        let dm_id = store.convs.iter().find(|c| !c.is_group()).unwrap().id;

        // Mark all as read clears unread counts across every conversation
        store.conv_mut(group_id).unwrap().unread_count = 3;
        store.conv_mut(dm_id).unwrap().unread_count = 5;
        assert!(store.total_unread() >= 8);
        store.mark_all_read();
        assert_eq!(store.total_unread(), 0);

        // Mute durations (4h, 1 day, 6 months, Forever, and unmute)
        for (dur, short) in [
            (MuteDuration::Hours4, "4h"),
            (MuteDuration::Day1, "1d"),
            (MuteDuration::Months6, "6m"),
            (MuteDuration::Forever, "∞"),
        ] {
            let c = store.conv_mut(dm_id).unwrap();
            c.set_mute(Some(dur));
            assert!(c.is_effectively_muted());
            assert_eq!(c.mute_duration, Some(dur));
            assert_eq!(c.mute_badge_short(), Some(short));
        }
        store.conv_mut(dm_id).unwrap().set_mute(Some(MuteDuration::Months6));

        // Block DM & verify groups cannot be blocked
        assert!(store.toggle_block(group_id, 520.0).is_none());
        let (blocked, _) = store.toggle_block(dm_id, 520.0).expect("DM block");
        assert!(blocked);
        assert!(store.conv(dm_id).unwrap().is_blocked);

        // Leave group removes `me` and flags `is_left`
        let left_mid = store.leave_group(group_id, 520.0);
        assert!(left_mid.is_some());
        let g = store.conv(group_id).unwrap();
        assert!(g.is_left);
        if let ConvKind::Group { members, .. } = &g.kind {
            assert!(!members.iter().any(|(u, _)| *u == store.me));
        }

        // Binary persistence round-trip preserves mute_duration, is_blocked, and is_left
        let prefs = ThemePrefs {
            theme_idx: 2,
            dark_mode: true,
            contrast_idx: 0,
        };
        let encoded = encode_state(&store, prefs);
        let mut reloaded = create_seeded_store(520.0);
        decode_state(&encoded, &mut reloaded, 520.0).expect("valid decode");
        let r_dm = reloaded.conv(dm_id).unwrap();
        assert!(r_dm.is_effectively_muted());
        assert_eq!(r_dm.mute_duration, Some(MuteDuration::Months6));
        assert!(r_dm.is_blocked);
        let r_grp = reloaded.conv(group_id).unwrap();
        assert!(r_grp.is_left);

        // Clear chat & delete chat
        assert!(store.clear_conversation(group_id, 520.0));
        assert!(store.conv(group_id).unwrap().messages.is_empty());
        assert!(store.conv(group_id).unwrap().pinned_msg_ids.is_empty());

        let prev_len = store.convs.len();
        let next_cid = store.delete_conversation(group_id);
        assert!(next_cid.is_some());
        assert_eq!(store.convs.len(), prev_len - 1);
        assert!(store.conv(group_id).is_none());
    }

    #[test]
    fn message_edit_forward_and_read_receipts() {
        let mut store = create_seeded_store(520.0);
        let group_id = store.convs.iter().find(|c| c.is_group()).unwrap().id;
        let dm_id = store.convs.iter().find(|c| !c.is_group()).unwrap().id;
        let me = store.me;

        // Outgoing regular message can be edited and sets FLAG_EDITED
        let out_mid = store
            .append_message(
                group_id,
                me,
                "Original draft text",
                MsgKind::Regular,
                None,
                DeliveryState::Read,
                true,
                520.0,
            )
            .unwrap();
        assert_eq!(
            store.editable_text(group_id, out_mid).as_deref(),
            Some("Original draft text")
        );
        assert!(store.edit_message(group_id, out_mid, "Updated message text!", 520.0));
        let g = store.conv(group_id).unwrap();
        let idx = g.find_msg_index(out_mid).unwrap();
        assert!(g.messages[idx].is_edited());
        assert_eq!(store.arena.get(g.messages[idx].text_span()), "Updated message text!");

        // Media attachment caption edit preserves photo metadata
        let photo = AttachmentData::Photo {
            path: "C:/pics/stage.png".into(),
            name: "stage.png".into(),
            size_label: "2.1 MB".into(),
        };
        let (p_kind, p_enc) = photo.encode("Old caption");
        let media_mid = store
            .append_message(
                group_id,
                me,
                &p_enc,
                p_kind,
                None,
                DeliveryState::Read,
                true,
                520.0,
            )
            .unwrap();
        assert_eq!(store.editable_text(group_id, media_mid).as_deref(), Some("Old caption"));
        assert!(store.edit_message(group_id, media_mid, "New caption", 520.0));
        let g = store.conv(group_id).unwrap();
        let m_idx = g.find_msg_index(media_mid).unwrap();
        assert!(g.messages[m_idx].is_edited());
        let (dec_att, dec_cap) =
            AttachmentData::decode(p_kind, store.arena.get(g.messages[m_idx].text_span())).unwrap();
        assert_eq!(dec_att, photo);
        assert_eq!(dec_cap, "New caption");

        // Incoming message cannot be edited and has no self-sent read receipts
        let incoming_mid = store
            .conv(group_id)
            .unwrap()
            .messages
            .iter()
            .find(|m| !m.is_outgoing() && m.kind() == MsgKind::Regular)
            .unwrap()
            .msg_id();
        assert!(store.editable_text(group_id, incoming_mid).is_none());
        assert!(!store.edit_message(group_id, incoming_mid, "Hacked", 520.0));
        assert!(store.message_read_receipts(group_id, incoming_mid).is_none());

        // Read receipts on outgoing group message
        let grp_receipts = store.message_read_receipts(group_id, out_mid).expect("group receipts");
        assert!(!grp_receipts.read_by.is_empty());
        assert!(grp_receipts.summary_hint(true).contains('/'));

        // Forward message to DM & verify FLAG_FORWARDED + DM read receipts
        let forwarded = store.forward_message(group_id, out_mid, &[dm_id, dm_id], 520.0);
        assert_eq!(forwarded.len(), 1);
        let (fwd_cid, fwd_mid) = forwarded[0];
        assert_eq!(fwd_cid, dm_id);
        assert!(store.set_delivery(dm_id, fwd_mid, DeliveryState::Read));
        let dm_conv = store.conv(dm_id).unwrap();
        let f_idx = dm_conv.find_msg_index(fwd_mid).unwrap();
        assert!(dm_conv.messages[f_idx].is_forwarded());
        assert_eq!(store.arena.get(dm_conv.messages[f_idx].text_span()), "Updated message text!");
        let dm_receipts = store.message_read_receipts(dm_id, fwd_mid).expect("dm receipts");
        assert_eq!(dm_receipts.read_by.len(), 1);
        assert_eq!(dm_receipts.summary_hint(false), "Read");

        // Persistence round-trip preserves is_edited and is_forwarded
        let encoded = encode_state(&store, ThemePrefs::default());
        let mut reloaded = create_seeded_store(520.0);
        decode_state(&encoded, &mut reloaded, 520.0).expect("valid decode");
        let r_grp = reloaded.conv(group_id).unwrap();
        assert!(r_grp
            .messages
            .iter()
            .any(|m| reloaded.arena.get(m.text_span()) == "Updated message text!" && m.is_edited()));
        let r_dm = reloaded.conv(dm_id).unwrap();
        assert!(r_dm
            .messages
            .iter()
            .any(|m| reloaded.arena.get(m.text_span()) == "Updated message text!" && m.is_forwarded()));
    }

    #[test]
    fn multilingual_funky_styles_scripts_and_persistence() {
        // 1. All 12 FunkyStyle variants encode/decode cleanly and summarize cleanly
        for style in FunkyStyle::ALL {
            let sample = "שלום يا سلام!";
            let (kind, payload) = style.encode(sample);
            assert!(kind.is_funky());
            let (dec_style, dec_body) = FunkyStyle::decode(kind, &payload).expect("decode funky");
            assert_eq!(dec_style, style);
            assert_eq!(dec_body, sample);
            assert_eq!(summarize_message_preview(kind, &payload), format!("✦ {sample}"));
        }
        // An unknown style code from a newer client still decodes (as Neon) with its text.
        assert_eq!(
            FunkyStyle::decode(MsgKind::FunkyStyled, "FX|hologram|hi"),
            Some((FunkyStyle::Neon, "FX|hologram|hi"))
        );
        // Every composer mode except Auto maps to a distinct style, and cycling visits all.
        let mut seen = Vec::new();
        let mut mode = ComposerFxMode::Auto;
        for _ in 0..ComposerFxMode::ALL.len() {
            seen.push(mode);
            mode = mode.cycle();
        }
        assert_eq!(mode, ComposerFxMode::Auto);
        for m in ComposerFxMode::ALL {
            assert!(seen.contains(&m), "{m:?} not reached by cycle()");
        }
        let styles: Vec<_> = ComposerFxMode::ALL.iter().filter_map(|m| m.funky_style()).collect();
        assert_eq!(styles, FunkyStyle::ALL.to_vec());

        // 2. Dominant script detection
        assert_eq!(detect_dominant_script("LET'S GO!"), ScriptKind::Latin);
        assert_eq!(detect_dominant_script("יאללה מדהים!"), ScriptKind::Hebrew);
        assert_eq!(detect_dominant_script("يا سلام رهيب!"), ScriptKind::Arabic);
        assert_eq!(detect_dominant_script("عالی دمت گرم!"), ScriptKind::Arabic);
        assert_eq!(detect_dominant_script("УРА СУПЕР!"), ScriptKind::Cyrillic);
        assert_eq!(detect_dominant_script("ΜΠΡΑΒΟ!"), ScriptKind::Greek);
        assert_eq!(detect_dominant_script("すごい最高!"), ScriptKind::Kana);
        assert_eq!(detect_dominant_script("最高!"), ScriptKind::Han);
        assert_eq!(detect_dominant_script("대박 최고!"), ScriptKind::Hangul);
        assert_eq!(detect_dominant_script("शानदार वाह!"), ScriptKind::Devanagari);
        assert_eq!(detect_dominant_script("สุดยอด!"), ScriptKind::Thai);
        assert_eq!(detect_dominant_script("მაგარია!"), ScriptKind::Georgian);
        assert_eq!(detect_dominant_script("ԲՐԱՎՈ!"), ScriptKind::Armenian);
        assert_eq!(detect_dominant_script("ጎበዝ!"), ScriptKind::Ethiopic);
        // Mixed-language text: a non-Latin script with at least half the letters wins.
        assert_eq!(detect_dominant_script("يلا GO!"), ScriptKind::Arabic);
        assert_eq!(detect_dominant_script("Hello שלום"), ScriptKind::Hebrew);
        assert_eq!(detect_dominant_script("Good morning everyone, שלום"), ScriptKind::Latin);
        assert_eq!(
            scripts_in("Hi שלום مرحبا 你好 🎉"),
            vec![ScriptKind::Latin, ScriptKind::Hebrew, ScriptKind::Arabic, ScriptKind::Han]
        );
        assert_eq!(script_of('7'), None);
        assert_eq!(script_of('🎉'), None);
        assert!(ScriptKind::Hebrew.is_rtl());
        assert!(ScriptKind::Arabic.is_rtl());
        assert!(ScriptKind::Thaana.is_rtl());
        assert!(!ScriptKind::Latin.is_rtl());
        assert!(ScriptKind::Arabic.is_cursive_or_complex());
        assert!(ScriptKind::Devanagari.is_cursive_or_complex());
        assert!(!ScriptKind::Hebrew.is_cursive_or_complex());
        assert!(!ScriptKind::Georgian.supports_uppercase());
        for (i, script) in ScriptKind::ALL.into_iter().enumerate() {
            assert_eq!(script as usize, i, "ScriptKind::ALL must follow declaration order");
        }

        // 3. Multilingual Auto-FX triggers across English, Hebrew, Arabic, and global languages
        assert_eq!(should_auto_funky("NICE!"), Some(FunkyStyle::Slant));
        assert_eq!(should_auto_funky("LET'S GO!"), Some(FunkyStyle::Extrude));
        assert_eq!(should_auto_funky("יאללה!"), Some(FunkyStyle::Sticker));
        assert_eq!(should_auto_funky("מדהים!"), Some(FunkyStyle::Extrude));
        assert_eq!(should_auto_funky("שלום!"), Some(FunkyStyle::Brush));
        assert_eq!(should_auto_funky("يا سلام!"), Some(FunkyStyle::Brush));
        assert_eq!(should_auto_funky("رهيب!"), Some(FunkyStyle::Extrude));
        assert_eq!(should_auto_funky("يلا!"), Some(FunkyStyle::Sticker));
        assert_eq!(should_auto_funky("¡VAMOS!"), Some(FunkyStyle::Extrude));
        assert_eq!(should_auto_funky("УРА!"), Some(FunkyStyle::Ribbon));
        assert_eq!(should_auto_funky("すごい!"), Some(FunkyStyle::Ribbon));
        assert_eq!(should_auto_funky("대박!"), Some(FunkyStyle::Ribbon));
        assert_eq!(should_auto_funky("वाह!"), Some(FunkyStyle::Ribbon));
        assert_eq!(should_auto_funky("สุดยอด!"), Some(FunkyStyle::Ribbon));
        assert_eq!(should_auto_funky("ΜΠΡΑΒΟ!"), Some(FunkyStyle::Ribbon));

        // 4. Editing and binary persistence preserve extended FunkyStyled payloads
        let mut store = create_seeded_store(520.0);
        let cid = store.convs[0].id;
        let (kind, payload) = FunkyStyle::Brush.encode("يا سلام!");
        let mid = store
            .append_message(cid, store.me, &payload, kind, None, DeliveryState::Read, true, 520.0)
            .unwrap();
        assert_eq!(store.editable_text(cid, mid).as_deref(), Some("يا سلام!"));
        assert!(store.edit_message(cid, mid, "أهلاً وسهلاً!", 520.0));
        let conv = store.conv(cid).unwrap();
        let idx = conv.find_msg_index(mid).unwrap();
        let (st, body) = FunkyStyle::decode(conv.messages[idx].kind(), store.arena.get(conv.messages[idx].text_span())).unwrap();
        assert_eq!(st, FunkyStyle::Brush);
        assert_eq!(body, "أهلاً وسهلاً!");

        let encoded = encode_state(&store, ThemePrefs::default());
        let mut reloaded = create_seeded_store(520.0);
        decode_state(&encoded, &mut reloaded, 520.0).expect("valid decode");
        let r_conv = reloaded.conv(cid).unwrap();
        assert!(r_conv.messages.iter().any(|m| {
            FunkyStyle::decode(m.kind(), reloaded.arena.get(m.text_span()))
                == Some((FunkyStyle::Brush, "أهلاً وسهلاً!"))
        }));
    }

    #[test]
    fn supported_languages_cover_forty_plus_languages_and_every_script() {
        assert!(SUPPORTED_LANGUAGES.len() > 40);
        let mut codes: Vec<&str> = SUPPORTED_LANGUAGES.iter().map(|l| l.code).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), SUPPORTED_LANGUAGES.len(), "duplicate language code");
        for language in SUPPORTED_LANGUAGES {
            assert_eq!(
                detect_dominant_script(language.sample),
                language.script,
                "{} sample {:?}",
                language.name,
                language.sample
            );
            // "日本語" is written in Kanji only, so it reads as Han; every other native name
            // is in the language's own script.
            let native = detect_dominant_script(language.native);
            assert!(
                native == language.script
                    || (language.script == ScriptKind::Kana && native == ScriptKind::Han),
                "{} native name {:?} detected as {native:?}",
                language.name,
                language.native
            );
            // Every sample also survives the styled-message round trip unchanged.
            for style in FunkyStyle::ALL {
                let (kind, payload) = style.encode(language.sample);
                assert_eq!(FunkyStyle::decode(kind, &payload), Some((style, language.sample)));
            }
        }
        for script in ScriptKind::ALL {
            assert!(
                SUPPORTED_LANGUAGES.iter().any(|l| l.script == script),
                "no language for {script:?}"
            );
        }
    }
}
