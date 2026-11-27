//! Fixed-capacity SharedString LRU/ring cache so 100k+ messages never allocate 100k Arc<str>s.

use gpui::SharedString;
use std::collections::VecDeque;

const CAPACITY: usize = 256;

#[derive(Default)]
pub struct SharedStringCache {
    order: VecDeque<u32>,
    entries: Vec<(u32, SharedString)>,
}

impl SharedStringCache {
    pub fn with_default_capacity() -> Self {
        Self {
            order: VecDeque::with_capacity(CAPACITY),
            entries: Vec::with_capacity(CAPACITY),
        }
    }

    /// Returns a cached `SharedString` for `msg_id`, interning `text` only on cache miss.
    pub fn get_or_insert(&mut self, msg_id: u32, text: &str) -> SharedString {
        if let Some((_, existing)) = self.entries.iter().find(|(id, _)| *id == msg_id) {
            return existing.clone();
        }
        if self.entries.len() >= CAPACITY {
            if let Some(evict_id) = self.order.pop_front() {
                if let Some(pos) = self.entries.iter().position(|(id, _)| *id == evict_id) {
                    self.entries.swap_remove(pos);
                }
            }
        }
        let s: SharedString = text.to_owned().into();
        self.order.push_back(msg_id);
        self.entries.push((msg_id, s.clone()));
        s
    }

    pub fn invalidate(&mut self, msg_id: u32) {
        if let Some(pos) = self.entries.iter().position(|(id, _)| *id == msg_id) {
            self.entries.swap_remove(pos);
        }
        self.order.retain(|id| *id != msg_id);
    }

    pub fn clear(&mut self) {
        self.order.clear();
        self.entries.clear();
    }
}
