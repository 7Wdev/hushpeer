//! Compact CRC32-verified binary persistence (`HUSH02`) with zero SQLite/JSON bloat.

use crate::model::{ChatStore, ConvId, ConvKind, DeliveryState, MsgKind, MuteDuration, UserId};
use std::fs;
use std::path::PathBuf;

const MAGIC: &[u8; 6] = b"HUSH02";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ThemePrefs {
    pub theme_idx: u8,
    pub dark_mode: bool,
    pub contrast_idx: u8,
}

impl Default for ThemePrefs {
    fn default() -> Self {
        Self {
            theme_idx: 5, // Expressive / vibrant preset
            dark_mode: true,
            contrast_idx: 0,
        }
    }
}

pub fn default_state_path() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .or_else(|| std::env::var_os("XDG_DATA_HOME"))
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("hushpeer").join("state.hush2")
}

pub fn save_state(store: &ChatStore, prefs: ThemePrefs) -> std::io::Result<()> {
    let path = default_state_path();
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let bytes = encode_state(store, prefs);
    fs::write(path, bytes)
}

pub fn load_state(store: &mut ChatStore, wrap_width_px: f32) -> Option<ThemePrefs> {
    let path = default_state_path();
    let bytes = fs::read(path).ok()?;
    decode_state(&bytes, store, wrap_width_px)
}

pub fn encode_state(store: &ChatStore, prefs: ThemePrefs) -> Vec<u8> {
    let mut body = Vec::with_capacity(1024);
    body.push(prefs.theme_idx);
    body.push(u8::from(prefs.dark_mode));
    body.push(prefs.contrast_idx);

    // Save user-created conversations
    let custom_convs: Vec<_> = store.convs.iter().filter(|c| c.user_created).collect();
    push_u32(&mut body, custom_convs.len() as u32);
    for c in custom_convs {
        body.push(u8::from(c.is_group()));
        push_str(&mut body, &c.title);
        let desc = match &c.kind {
            ConvKind::Direct { .. } => "",
            ConvKind::Group { description, .. } => description.as_str(),
        };
        push_str(&mut body, desc);
    }

    // Save user-created messages keyed by conversation title
    let mut custom_msgs = Vec::new();
    for c in &store.convs {
        for m in &c.messages {
            if m.is_user_created() {
                custom_msgs.push((c.title.as_str(), m));
            }
        }
    }
    push_u32(&mut body, custom_msgs.len() as u32);
    for (title, m) in custom_msgs {
        push_str(&mut body, title);
        let msg_flags = u8::from(m.is_outgoing())
            | (u8::from(m.is_edited()) << 1)
            | (u8::from(m.is_forwarded()) << 2);
        body.push(msg_flags);
        body.push(m.kind() as u8);
        push_str(&mut body, store.arena.get(m.text_span()));
    }

    // Save pin/mute/block/leave flags & mute duration tier per conversation title
    push_u32(&mut body, store.convs.len() as u32);
    for c in &store.convs {
        push_str(&mut body, &c.title);
        let dur_bits = c
            .mute_duration
            .map_or(0, MuteDuration::to_bits)
            & 0x07;
        let flags = (u8::from(c.is_pinned_conv))
            | (u8::from(c.is_effectively_muted()) << 1)
            | (u8::from(c.is_blocked) << 2)
            | (u8::from(c.is_left) << 3)
            | (dur_bits << 4)
            | (u8::from(c.is_read_only) << 7);
        body.push(flags);
    }

    let crc = crc32(&body);
    let mut out = Vec::with_capacity(MAGIC.len() + 4 + body.len());
    out.extend_from_slice(MAGIC);
    push_u32(&mut out, crc);
    out.extend_from_slice(&body);
    out
}

pub fn decode_state(
    bytes: &[u8],
    store: &mut ChatStore,
    wrap_width_px: f32,
) -> Option<ThemePrefs> {
    if bytes.len() < MAGIC.len() + 4 + 3 || &bytes[..6] != MAGIC {
        return None;
    }
    let expected_crc = u32::from_le_bytes(bytes[6..10].try_into().ok()?);
    let body = &bytes[10..];
    if crc32(body) != expected_crc {
        return None;
    }

    let mut cur = 0usize;
    let theme_idx = *body.get(cur)?;
    cur += 1;
    let dark_mode = *body.get(cur)? != 0;
    cur += 1;
    let contrast_idx = *body.get(cur)?;
    cur += 1;

    let conv_count = read_u32(body, &mut cur)? as usize;
    for _ in 0..conv_count {
        let is_group = *body.get(cur)? != 0;
        cur += 1;
        let title = read_str(body, &mut cur)?;
        let desc = read_str(body, &mut cur)?;
        if !store.convs.iter().any(|c| c.title == title) {
            if is_group {
                store.create_group_chat(&title, &desc, Vec::new());
            } else {
                store.create_direct_chat(&title, "", true);
            }
        }
    }

    let msg_count = read_u32(body, &mut cur)? as usize;
    for _ in 0..msg_count {
        let title = read_str(body, &mut cur)?;
        let msg_flags = *body.get(cur)?;
        cur += 1;
        let is_outgoing = (msg_flags & 0x01) != 0;
        let is_edited = (msg_flags & 0x02) != 0;
        let is_forwarded = (msg_flags & 0x04) != 0;
        let kind = MsgKind::from_bits(*body.get(cur)?);
        cur += 1;
        let text = read_str(body, &mut cur)?;
        if let Some(conv_idx) = store.convs.iter().position(|c| c.title == title) {
            let cid: ConvId = store.convs[conv_idx].id;
            let sender: UserId = if is_outgoing {
                store.me
            } else {
                match &store.convs[conv_idx].kind {
                    ConvKind::Direct { peer, .. } => *peer,
                    ConvKind::Group { members, .. } => members
                        .iter()
                        .find(|(u, _)| *u != store.me)
                        .map_or(store.me, |(u, _)| *u),
                }
            };
            // Avoid duplicating seed welcome lines on user-created convs
            let dup = store.convs[conv_idx]
                .messages
                .iter()
                .any(|m| store.arena.get(m.text_span()) == text);
            if !dup {
                if let Some(mid) = store.append_message(
                    cid,
                    sender,
                    &text,
                    kind,
                    None,
                    DeliveryState::Read,
                    true,
                    wrap_width_px,
                ) {
                    if is_edited || is_forwarded {
                        if let Some(conv) = store.conv_mut(cid) {
                            if let Some(idx) = conv.find_msg_index(mid) {
                                conv.messages[idx].set_edited(is_edited);
                                conv.messages[idx].set_forwarded(is_forwarded);
                            }
                        }
                    }
                }
            }
        }
    }

    let flag_count = read_u32(body, &mut cur)? as usize;
    for _ in 0..flag_count {
        let title = read_str(body, &mut cur)?;
        let flags = *body.get(cur)?;
        cur += 1;
        if let Some(c) = store.convs.iter_mut().find(|c| c.title == title) {
            c.is_pinned_conv = (flags & 1) != 0;
            let muted = (flags & 2) != 0;
            let dur = MuteDuration::from_bits((flags >> 4) & 0x07);
            if muted {
                c.set_mute(Some(dur.unwrap_or(MuteDuration::Forever)));
            } else {
                c.set_mute(None);
            }
            c.is_blocked = (flags & 4) != 0;
            c.is_left = (flags & 8) != 0;
            c.is_read_only = (flags & 0x80) != 0;
        }
    }

    Some(ThemePrefs {
        theme_idx,
        dark_mode,
        contrast_idx,
    })
}

fn push_u32(buf: &mut Vec<u8>, v: u32) {
    buf.extend_from_slice(&v.to_le_bytes());
}

fn push_str(buf: &mut Vec<u8>, s: &str) {
    let bytes = s.as_bytes();
    push_u32(buf, bytes.len() as u32);
    buf.extend_from_slice(bytes);
}

fn read_u32(buf: &[u8], cur: &mut usize) -> Option<u32> {
    let end = cur.checked_add(4)?;
    let slice = buf.get(*cur..end)?;
    *cur = end;
    Some(u32::from_le_bytes(slice.try_into().ok()?))
}

fn read_str(buf: &[u8], cur: &mut usize) -> Option<String> {
    let len = read_u32(buf, cur)? as usize;
    let end = cur.checked_add(len)?;
    let slice = buf.get(*cur..end)?;
    *cur = end;
    String::from_utf8(slice.to_vec()).ok()
}

pub(crate) fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            let mask = (crc & 1).wrapping_neg();
            crc = (crc >> 1) ^ (0xEDB8_8320 & mask);
        }
    }
    !crc
}
