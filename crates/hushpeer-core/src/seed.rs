//! Realistic Direct & Group chat seed data + 50,000-message synthetic benchmark chat.

use crate::arena::TextArena;
use crate::model::{
    AttachmentData, ChatStore, ConvKind, Conversation, DeliveryState, GroupRole, MsgKind,
    ReactionEntry, User, UserId,
};
use crate::virtual_index::PrefixHeightIndex;
use std::collections::BTreeMap;

pub fn create_seeded_store(wrap_width_px: f32) -> ChatStore {
    let me = UserId(1);
    let jasmine = UserId(2);
    let mia = UserId(3);
    let elena = UserId(4);
    let marcus = UserId(5);
    let aria = UserId(6);
    let devon = UserId(7);
    let leo = UserId(8);
    let sam = UserId(9);

    let users = vec![
        User {
            id: me,
            name: "You".into(),
            handle: "@alex".into(),
            initials: "AX".into(),
            tone_slot: 0,
            online: true,
            status_text: "Listening to lo-fi ☕".into(),
        },
        User {
            id: jasmine,
            name: "Jasmine".into(),
            handle: "@jasmine_k".into(),
            initials: "JK".into(),
            tone_slot: 1,
            online: true,
            status_text: "Making shared albums 📸".into(),
        },
        User {
            id: mia,
            name: "Mia".into(),
            handle: "@mia_r".into(),
            initials: "MR".into(),
            tone_slot: 2,
            online: true,
            status_text: "At the coffee shop".into(),
        },
        User {
            id: elena,
            name: "Elena Vance".into(),
            handle: "@elena.v".into(),
            initials: "EV".into(),
            tone_slot: 1,
            online: true,
            status_text: "Weekend hikes & iced matcha 🍵".into(),
        },
        User {
            id: marcus,
            name: "Marcus Chen".into(),
            handle: "@mchen".into(),
            initials: "MC".into(),
            tone_slot: 2,
            online: true,
            status_text: "Cooking pasta tonight 🍝".into(),
        },
        User {
            id: aria,
            name: "Aria Patel".into(),
            handle: "@aria.p".into(),
            initials: "AP".into(),
            tone_slot: 3,
            online: false,
            status_text: "Last seen 14m ago".into(),
        },
        User {
            id: devon,
            name: "Devon Brooks".into(),
            handle: "@devonb".into(),
            initials: "DB".into(),
            tone_slot: 4,
            online: true,
            status_text: "Out for a run 🏃".into(),
        },
        User {
            id: leo,
            name: "Leo Ortiz".into(),
            handle: "@leoo".into(),
            initials: "LO".into(),
            tone_slot: 4,
            online: true,
            status_text: "Vinyl & chill night 🎧".into(),
        },
        User {
            id: sam,
            name: "Sam Kim".into(),
            handle: "@samk".into(),
            initials: "SK".into(),
            tone_slot: 5,
            online: false,
            status_text: "In a jam session 🎸".into(),
        },
    ];

    let arena = TextArena::with_capacity(2_300_000);
    let mut store = ChatStore::new(me, users, arena);

    // 1. Default Featured Group: "Music night out" (directly inspired by M3 Expressive showcase!)
    let music_id = store.alloc_conv_id();
    store.convs.push(Conversation {
        id: music_id,
        title: "Music night out".into(),
        kind: ConvKind::Group {
            description: "Shared photos, setlists & late-night taxi tracks".into(),
            members: vec![
                (me, GroupRole::Owner),
                (jasmine, GroupRole::Admin),
                (mia, GroupRole::Member),
                (leo, GroupRole::Member),
                (sam, GroupRole::Member),
                (elena, GroupRole::Member),
            ],
            typing_users: Vec::new(),
        },
        messages: Vec::new(),
        height_index: PrefixHeightIndex::default(),
        reactions: BTreeMap::new(),
        pinned_msg_ids: Vec::new(),
        unread_count: 0,
        is_pinned_conv: true,
        is_muted: false,
        mute_duration: None,
        mute_until_epoch_sec: None,
        is_blocked: false,
        is_left: false,
        is_read_only: false,
        invite_rev: 1,
        user_created: false,
        draft: String::new(),
    });

    store.append_message(
        music_id,
        jasmine,
        "I'm torn! What was the artist we listened to in the taxi?",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    store.append_message(
        music_id,
        me,
        "Oohh! One of my faves",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    store.append_message(
        music_id,
        me,
        "Who's got that group photo?",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    let album_msg = store.append_message(
        music_id,
        jasmine,
        "Hang tight! I'm making a shared album now for everything",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    store.append_message(
        music_id,
        jasmine,
        "Shared album is live here: https://album.hushpeer.app/music-night-out",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    let (photo1_kind, photo1_payload) = AttachmentData::Photo {
        path: String::new(),
        name: "Stage_Lights.jpg".into(),
        size_label: "2.1 MB".into(),
    }
    .encode("Crowd went wild during the opener ✨");
    store.append_message(
        music_id,
        jasmine,
        &photo1_payload,
        photo1_kind,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    let (photo2_kind, photo2_payload) = AttachmentData::Photo {
        path: String::new(),
        name: "Backstage_Synth.png".into(),
        size_label: "1.6 MB".into(),
    }
    .encode("Right beside the synth rack");
    store.append_message(
        music_id,
        mia,
        &photo2_payload,
        photo2_kind,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    store.append_message(
        music_id,
        me,
        "NICE",
        MsgKind::FunkySlant,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    let (vid_kind, vid_payload) = AttachmentData::Video {
        path: String::new(),
        name: "Encore_Solo_4K.mp4".into(),
        size_label: "14.2 MB".into(),
        duration_sec: 24,
    }
    .encode("Front-row encore clip!");
    store.append_message(
        music_id,
        me,
        &vid_payload,
        vid_kind,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    let (voice_kind, voice_payload) = AttachmentData::Voice {
        duration_sec: 18,
        bars: [5, 9, 14, 11, 7, 15, 13, 8, 6, 12, 16, 10, 8, 13, 9, 5],
    }
    .encode("");
    store.append_message(
        music_id,
        jasmine,
        &voice_payload,
        voice_kind,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    if let Some(keepers_id) = store.append_message(
        music_id,
        jasmine,
        "Oh I've got some keepers 📸",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    ) {
        if let Some(conv) = store.conv_mut(music_id) {
            if let Some(idx) = conv.find_msg_index(keepers_id) {
                conv.messages[idx].set_badge_highlight(true);
            }
            if let Some(alb) = album_msg {
                conv.pinned_msg_ids.push(alb.0);
                if let Some(aidx) = conv.find_msg_index(alb) {
                    conv.messages[aidx].set_pinned(true);
                }
            }
        }
    }
    store.append_message(
        music_id,
        mia,
        "Post them up!",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    if let Some(mia_last) = store.append_message(
        music_id,
        mia,
        "I got some nice shots too",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    ) {
        if let Some(conv) = store.conv_mut(music_id) {
            conv.reactions.insert(
                mia_last.0,
                vec![
                    ReactionEntry {
                        emoji_idx: 1,
                        count: 3,
                        reacted_by_me: true,
                    },
                    ReactionEntry {
                        emoji_idx: 2,
                        count: 2,
                        reacted_by_me: false,
                    },
                ],
            );
            if let Some(idx) = conv.find_msg_index(mia_last) {
                conv.messages[idx].set_has_reactions(true);
            }
        }
    }
    store.append_message(
        music_id,
        me,
        "LET'S GO!",
        MsgKind::FunkyExtrude,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    store.mark_read(music_id);

    // 2. Direct Chat: Elena Vance
    let elena_cid = store.alloc_conv_id();
    store.convs.push(Conversation {
        id: elena_cid,
        title: "Elena Vance".into(),
        kind: ConvKind::Direct {
            peer: elena,
            typing: false,
        },
        messages: Vec::new(),
        height_index: PrefixHeightIndex::default(),
        reactions: BTreeMap::new(),
        pinned_msg_ids: Vec::new(),
        unread_count: 0,
        is_pinned_conv: true,
        is_muted: false,
        mute_duration: None,
        mute_until_epoch_sec: None,
        is_blocked: false,
        is_left: false,
        is_read_only: false,
        invite_rev: 1,
        user_created: false,
        draft: String::new(),
    });
    let m1 = store.append_message(
        elena_cid,
        elena,
        "Hey! Just got back from that little bakery downtown 🥐",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    store.append_message(
        elena_cid,
        elena,
        "Their pistachio croissant is unreal, saved you one if you're around later",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    store.append_message(
        elena_cid,
        me,
        "No way, I'll swing by in 20!! Putting the kettle on ☕",
        MsgKind::Regular,
        m1,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    let (elena_v_kind, elena_v_payload) = AttachmentData::Voice {
        duration_sec: 12,
        bars: [4, 8, 12, 15, 10, 6, 11, 14, 9, 7, 13, 11, 8, 5, 9, 6],
    }
    .encode("");
    store.append_message(
        elena_cid,
        elena,
        &elena_v_payload,
        elena_v_kind,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    let (elena_p_kind, elena_p_payload) = AttachmentData::Photo {
        path: String::new(),
        name: "Sunset_Boardwalk.jpg".into(),
        size_label: "1.2 MB".into(),
    }
    .encode("Golden hour walk by the water earlier ✨");
    store.append_message(
        elena_cid,
        elena,
        &elena_p_payload,
        elena_p_kind,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    store.append_message(
        elena_cid,
        elena,
        "Also are we still on for grabbing tacos on Friday?",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );

    // 3. Group: Weekend Roadtrip
    let roadtrip_cid = store.alloc_conv_id();
    store.convs.push(Conversation {
        id: roadtrip_cid,
        title: "Weekend Roadtrip".into(),
        kind: ConvKind::Group {
            description: "Coast highway playlist, coffee stops & cabin plans 🚗🌊".into(),
            members: vec![
                (me, GroupRole::Owner),
                (elena, GroupRole::Admin),
                (marcus, GroupRole::Admin),
                (devon, GroupRole::Member),
                (aria, GroupRole::Member),
            ],
            typing_users: Vec::new(),
        },
        messages: Vec::new(),
        height_index: PrefixHeightIndex::default(),
        reactions: BTreeMap::new(),
        pinned_msg_ids: Vec::new(),
        unread_count: 0,
        is_pinned_conv: false,
        is_muted: false,
        mute_duration: None,
        mute_until_epoch_sec: None,
        is_blocked: false,
        is_left: false,
        is_read_only: false,
        invite_rev: 1,
        user_created: false,
        draft: String::new(),
    });
    let pin_m = store.append_message(
        roadtrip_cid,
        elena,
        "Booked the cabin by the coast for Saturday! Check-in is at 2pm and there's a firepit outside 🏕️",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    if let Some(pm) = pin_m {
        store.toggle_pin_message(roadtrip_cid, pm);
    }
    store.append_message(
        roadtrip_cid,
        marcus,
        "I'm bringing the portable speaker and way too many snacks for the drive 🔥",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    store.append_message(
        roadtrip_cid,
        me,
        "ROADTRIP!",
        MsgKind::FunkyWave,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );

    // 4. Direct Chat: Marcus Chen
    let marcus_cid = store.alloc_conv_id();
    store.convs.push(Conversation {
        id: marcus_cid,
        title: "Marcus Chen".into(),
        kind: ConvKind::Direct {
            peer: marcus,
            typing: false,
        },
        messages: Vec::new(),
        height_index: PrefixHeightIndex::default(),
        reactions: BTreeMap::new(),
        pinned_msg_ids: Vec::new(),
        unread_count: 0,
        is_pinned_conv: false,
        is_muted: false,
        mute_duration: None,
        mute_until_epoch_sec: None,
        is_blocked: false,
        is_left: false,
        is_read_only: false,
        invite_rev: 1,
        user_created: false,
        draft: String::new(),
    });
    store.append_message(
        marcus_cid,
        marcus,
        "Just tried that new ramen spot on 5th, the spicy miso broth hits different 🍜",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    store.append_message(
        marcus_cid,
        me,
        "Adding it to the list immediately, we have to go this week",
        MsgKind::Regular,
        None,
        DeliveryState::Delivered,
        false,
        wrap_width_px,
    );

    // 5. Group: Friday Movie Night
    let movie_cid = store.alloc_conv_id();
    store.convs.push(Conversation {
        id: movie_cid,
        title: "Friday Movie Night".into(),
        kind: ConvKind::Group {
            description: "Popcorn, late-night movies & zero spoilers 🎬🍿".into(),
            members: vec![
                (me, GroupRole::Owner),
                (devon, GroupRole::Admin),
                (marcus, GroupRole::Member),
                (sam, GroupRole::Member),
            ],
            typing_users: Vec::new(),
        },
        messages: Vec::new(),
        height_index: PrefixHeightIndex::default(),
        reactions: BTreeMap::new(),
        pinned_msg_ids: Vec::new(),
        unread_count: 0,
        is_pinned_conv: false,
        is_muted: false,
        mute_duration: None,
        mute_until_epoch_sec: None,
        is_blocked: false,
        is_left: false,
        is_read_only: false,
        invite_rev: 1,
        user_created: false,
        draft: String::new(),
    });
    store.append_message(
        movie_cid,
        devon,
        "Are we watching Dune tonight or going with a chill comedy?",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    store.append_message(
        movie_cid,
        sam,
        "Down for whatever as long as we order pizza before 8 🍕",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );

    // 6. Group: College Crew (long chat history — 50,000 messages pre-seeded)
    let crew_cid = store.alloc_conv_id();
    store.convs.push(Conversation {
        id: crew_cid,
        title: "College Crew".into(),
        kind: ConvKind::Group {
            description: "Years of group chat memories, coffee runs & weekend plans".into(),
            members: vec![
                (me, GroupRole::Owner),
                (marcus, GroupRole::Admin),
                (devon, GroupRole::Member),
                (elena, GroupRole::Member),
                (mia, GroupRole::Member),
            ],
            typing_users: Vec::new(),
        },
        messages: Vec::new(),
        height_index: PrefixHeightIndex::default(),
        reactions: BTreeMap::new(),
        pinned_msg_ids: Vec::new(),
        unread_count: 0,
        is_pinned_conv: false,
        is_muted: false,
        mute_duration: None,
        mute_until_epoch_sec: None,
        is_blocked: false,
        is_left: false,
        is_read_only: false,
        invite_rev: 1,
        user_created: false,
        draft: String::new(),
    });
    store.inject_stress_messages(crew_cid, 50_000, wrap_width_px);
    store.append_message(
        crew_cid,
        marcus,
        "Can't believe this group chat goes all the way back to freshman year 😂",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );
    store.mark_read(crew_cid);

    // 7. Direct Chat: Aria Patel
    let aria_cid = store.alloc_conv_id();
    store.convs.push(Conversation {
        id: aria_cid,
        title: "Aria Patel".into(),
        kind: ConvKind::Direct {
            peer: aria,
            typing: false,
        },
        messages: Vec::new(),
        height_index: PrefixHeightIndex::default(),
        reactions: BTreeMap::new(),
        pinned_msg_ids: Vec::new(),
        unread_count: 0,
        is_pinned_conv: false,
        is_muted: false,
        mute_duration: None,
        mute_until_epoch_sec: None,
        is_blocked: false,
        is_left: false,
        is_read_only: false,
        invite_rev: 1,
        user_created: false,
        draft: String::new(),
    });
    store.append_message(
        aria_cid,
        aria,
        "Just finished that book you recommended, the ending had me speechless 📚✨",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );

    // 8. Direct Chat: Devon Brooks
    let devon_cid = store.alloc_conv_id();
    store.convs.push(Conversation {
        id: devon_cid,
        title: "Devon Brooks".into(),
        kind: ConvKind::Direct {
            peer: devon,
            typing: false,
        },
        messages: Vec::new(),
        height_index: PrefixHeightIndex::default(),
        reactions: BTreeMap::new(),
        pinned_msg_ids: Vec::new(),
        unread_count: 0,
        is_pinned_conv: false,
        is_muted: true,
        mute_duration: Some(crate::model::MuteDuration::Forever),
        mute_until_epoch_sec: None,
        is_blocked: false,
        is_left: false,
        is_read_only: false,
        invite_rev: 1,
        user_created: false,
        draft: String::new(),
    });
    store.append_message(
        devon_cid,
        devon,
        "Morning! Heading out for a trail run, catch up with you this afternoon 🌲",
        MsgKind::Regular,
        None,
        DeliveryState::Read,
        false,
        wrap_width_px,
    );

    store
}

pub fn ensure_conv_indices(store: &mut ChatStore, wrap_width_px: f32) {
    for c in &mut store.convs {
        c.ensure_width(&store.arena, wrap_width_px);
    }
}
