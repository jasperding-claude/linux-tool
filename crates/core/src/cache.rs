use std::collections::{HashMap, VecDeque};

pub const MAX_ENTRIES: usize = 256;
pub const MAX_BYTES: usize = 32 * 1024 * 1024;

#[derive(Clone)]
pub(crate) struct CacheEntry {
    pub(crate) etag: Option<String>,
    pub(crate) body: Vec<u8>,
    pub(crate) link: Option<String>,
}

#[derive(Clone, Hash, PartialEq, Eq)]
pub(crate) struct CacheKey {
    pub(crate) generation: u64,
    pub(crate) url: String,
}

pub(crate) struct CacheStore {
    map: HashMap<CacheKey, CacheEntry>,
    order: VecDeque<CacheKey>,
    bytes: usize,
}

impl CacheStore {
    pub(crate) fn new() -> Self {
        Self {
            map: HashMap::new(),
            order: VecDeque::new(),
            bytes: 0,
        }
    }

    pub(crate) fn get(&mut self, key: &CacheKey) -> Option<CacheEntry> {
        let value = self.map.get(key).cloned()?;
        self.touch(key);
        Some(value)
    }

    pub(crate) fn insert(&mut self, key: CacheKey, value: CacheEntry) {
        let size = entry_size(&key, &value);
        if size > MAX_BYTES {
            return;
        }
        if let Some(previous) = self.map.remove(&key) {
            self.bytes = self.bytes.saturating_sub(entry_size(&key, &previous));
            self.order.retain(|existing| existing != &key);
        }
        while self.map.len() >= MAX_ENTRIES || self.bytes.saturating_add(size) > MAX_BYTES {
            let Some(oldest) = self.order.pop_front() else {
                break;
            };
            if let Some(removed) = self.map.remove(&oldest) {
                self.bytes = self.bytes.saturating_sub(entry_size(&oldest, &removed));
            }
        }
        self.bytes = self.bytes.saturating_add(size);
        self.order.push_back(key.clone());
        self.map.insert(key, value);
    }

    pub(crate) fn clear(&mut self) {
        self.map.clear();
        self.order.clear();
        self.bytes = 0;
    }

    fn touch(&mut self, key: &CacheKey) {
        self.order.retain(|existing| existing != key);
        self.order.push_back(key.clone());
    }
}

fn entry_size(key: &CacheKey, value: &CacheEntry) -> usize {
    key.url
        .len()
        .saturating_add(value.body.len())
        .saturating_add(value.etag.as_ref().map_or(0, String::len))
        .saturating_add(value.link.as_ref().map_or(0, String::len))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn key(n: usize) -> CacheKey {
        CacheKey {
            generation: 0,
            url: format!("/{n}"),
        }
    }
    fn entry(size: usize) -> CacheEntry {
        CacheEntry {
            etag: None,
            body: vec![0; size],
            link: None,
        }
    }
    #[test]
    fn lru_has_entry_and_byte_caps() {
        let mut cache = CacheStore::new();
        for n in 0..(MAX_ENTRIES + 10) {
            cache.insert(key(n), entry(1));
        }
        assert_eq!(cache.map.len(), 256);
        cache.insert(key(999), entry(MAX_BYTES));
        assert_eq!(cache.map.len(), 256);
        let mut bounded = CacheStore::new();
        bounded.insert(key(1), entry(20 * 1024 * 1024));
        bounded.insert(key(2), entry(20 * 1024 * 1024));
        assert_eq!(bounded.map.len(), 1);
    }

    #[test]
    fn recently_used_entry_is_retained_when_capacity_is_full() {
        let mut cache = CacheStore::new();
        for n in 0..MAX_ENTRIES {
            cache.insert(key(n), entry(1));
        }

        assert!(cache.get(&key(0)).is_some());
        cache.insert(key(999), entry(1));

        assert!(cache.get(&key(0)).is_some());
        assert!(cache.get(&key(1)).is_none());
        assert!(cache.get(&key(999)).is_some());
    }
}
