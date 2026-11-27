//! Hushpeer Core — Ultra-low-RAM arena storage, O(log N) prefix-sum virtualizer, and search.

pub mod arena;
pub mod model;
pub mod search;
pub mod seed;
pub mod storage;
pub mod virtual_index;

pub use arena::{TextArena, TextSpan};
pub use model::{
    AttachmentData, ChainPos, ChatFilter, ChatStore, CompactMessage, ComposerFxMode, ConvId,
    ConvKind, Conversation, DeliveryState, GroupRole, MemoryStats, MsgId, MsgKind, REACTION_EMOJIS,
    ReactionEntry, User, UserId, format_bytes, should_auto_funky, summarize_message_preview,
};
pub use search::search_conversation;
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
            .find(|c| c.title.contains("50k"))
            .expect("bench chat exists")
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
        let hits = search_conversation(&store.arena, &conv.messages, "vulkan", 500);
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
}
