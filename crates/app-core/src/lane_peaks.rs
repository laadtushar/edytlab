//! The lanes' outlines, kept between calls (#1207).
//!
//! A lane asks for its track's outline every time its audio changes, and an
//! edit to one track leaves the others' files as they were, so most asks
//! repeat. Bounded by bytes, because on a server each workspace is a user,
//! and emptied when a project opens.

use std::collections::VecDeque;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::SystemTime;

use tools::LanePeaks;

/// The most the cache holds, in bytes of peaks: about 16 lanes of an hour
/// at 100 buckets a second, stereo.
const BUDGET_BYTES: usize = 48 * 1024 * 1024;

/// A file as it was read: its path, length and modification time, and the
/// resolution asked for. A file rewritten in place gets a new entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub path: PathBuf,
    pub len: u64,
    pub modified: Option<SystemTime>,
    pub per_sec: u32,
}

/// Least recently used first.
#[derive(Default)]
pub struct PeaksCache {
    entries: Mutex<VecDeque<(Key, std::sync::Arc<LanePeaks>)>>,
}

fn size_of(p: &LanePeaks) -> usize {
    p.peaks.iter().map(|c| c.len() * 4).sum()
}

impl PeaksCache {
    /// The entry for `key`, moved to most recently used.
    pub fn get(&self, key: &Key) -> Option<std::sync::Arc<LanePeaks>> {
        let mut e = self.entries.lock().expect("peaks cache mutex poisoned");
        let i = e.iter().position(|(k, _)| k == key)?;
        let hit = e.remove(i)?;
        let value = hit.1.clone();
        e.push_back(hit);
        Some(value)
    }

    /// Keep `value` under `key`, dropping the least recently used entries
    /// over the budget. One entry larger than the whole budget is not kept.
    pub fn put(&self, key: Key, value: std::sync::Arc<LanePeaks>) {
        let mut e = self.entries.lock().expect("peaks cache mutex poisoned");
        e.retain(|(k, _)| k != &key);
        if size_of(&value) > BUDGET_BYTES {
            return;
        }
        e.push_back((key, value));
        let mut total: usize = e.iter().map(|(_, v)| size_of(v)).sum();
        while total > BUDGET_BYTES {
            match e.pop_front() {
                Some((_, v)) => total -= size_of(&v),
                None => break,
            }
        }
    }

    /// Empty it, as a project opens.
    pub fn clear(&self) {
        self.entries
            .lock()
            .expect("peaks cache mutex poisoned")
            .clear();
    }

    #[cfg(test)]
    fn len(&self) -> usize {
        self.entries.lock().unwrap().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn key(n: u32) -> Key {
        Key {
            path: PathBuf::from(format!("/a/{n}.wav")),
            len: 1,
            modified: None,
            per_sec: 100,
        }
    }
    fn peaks(floats: usize) -> Arc<LanePeaks> {
        Arc::new(LanePeaks {
            duration_sec: 1.0,
            peaks: vec![vec![0.0; floats]],
        })
    }

    #[test]
    fn the_least_recently_used_go_first_once_over_budget() {
        let c = PeaksCache::default();
        let quarter = BUDGET_BYTES / 4 / 4;
        for n in 0..4 {
            c.put(key(n), peaks(quarter));
        }
        assert!(c.get(&key(0)).is_some()); // 0 is now the most recent
        c.put(key(4), peaks(quarter));
        assert_eq!(c.len(), 4);
        assert!(c.get(&key(1)).is_none(), "1 was the least recent");
        assert!(c.get(&key(0)).is_some());
    }

    #[test]
    fn an_entry_over_the_whole_budget_is_not_kept_and_clear_empties() {
        let c = PeaksCache::default();
        c.put(key(0), peaks(BUDGET_BYTES / 4 + 1));
        assert!(c.get(&key(0)).is_none());
        c.put(key(1), peaks(10));
        c.clear();
        assert!(c.get(&key(1)).is_none());
    }
}
