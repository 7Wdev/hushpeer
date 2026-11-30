//! A small least-recently-used cache for text layouts that are expensive to recompute every
//! frame (line breaking and shaping of bidi paragraphs and styled text). Layout passes measure
//! an element several times per frame (min-content, max-content, the final width), and a
//! scrolling timeline lays out the same messages frame after frame.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};

pub struct LayoutCache<V> {
    map: HashMap<u64, (V, u64)>,
    tick: u64,
    capacity: usize,
}

impl<V: Clone> LayoutCache<V> {
    pub fn new(capacity: usize) -> Self {
        Self { map: HashMap::new(), tick: 0, capacity: capacity.max(8) }
    }

    pub fn get(&mut self, key: u64) -> Option<V> {
        self.tick += 1;
        let tick = self.tick;
        self.map.get_mut(&key).map(|(value, used)| {
            *used = tick;
            value.clone()
        })
    }

    pub fn insert(&mut self, key: u64, value: V) {
        self.tick += 1;
        if self.map.len() >= self.capacity {
            // Drop the least recently used quarter at once (amortised O(1) per insert).
            let mut ages: Vec<u64> = self.map.values().map(|(_, used)| *used).collect();
            ages.sort_unstable();
            let cutoff = ages[ages.len() / 4];
            self.map.retain(|_, (_, used)| *used > cutoff);
        }
        self.map.insert(key, (value, self.tick));
    }

    pub fn len(&self) -> usize {
        self.map.len()
    }

    pub fn is_empty(&self) -> bool {
        self.map.is_empty()
    }
}

/// A hasher for building cache keys.
pub fn hasher() -> DefaultHasher {
    DefaultHasher::new()
}

/// Hashes a width the way layouts depend on it: `None` (unbounded) or quarter pixels.
pub fn hash_width(h: &mut impl Hasher, width: Option<f32>) {
    width.map(|w| (w * 4.0).round() as i64).hash(h);
}

/// Hashes a float by its bits (colours, sizes).
pub fn hash_f32(h: &mut impl Hasher, v: f32) {
    v.to_bits().hash(h);
}

#[cfg(test)]
mod tests {
    use super::LayoutCache;

    #[test]
    fn keeps_recent_entries_and_evicts_old_ones() {
        let mut cache = LayoutCache::new(8);
        for k in 0..8u64 {
            cache.insert(k, k * 10);
        }
        // Touch the first two, then overflow: the least recently used go first.
        assert_eq!(cache.get(0), Some(0));
        assert_eq!(cache.get(1), Some(10));
        cache.insert(100, 1000);
        assert!(cache.len() <= 8);
        assert_eq!(cache.get(0), Some(0));
        assert_eq!(cache.get(1), Some(10));
        assert_eq!(cache.get(100), Some(1000));
        assert_eq!(cache.get(2), None);
    }
}
