//! HTML results kept for a while, so that the preview, the PDF and the publish check of a report
//! nobody changed share one render.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use tokio::sync::OnceCell;

use crate::host::HtmlResult;

const KEEP: Duration = Duration::from_secs(600);
/// Size of all finished results together.
const MAX_BYTES: usize = 64 << 20;

/// Filled by whoever asks first; the others wait for the result.
pub type Cell = Arc<OnceCell<Arc<HtmlResult>>>;

struct Entry {
    created: Instant,
    cell: Cell,
}

impl Entry {
    fn bytes(&self) -> usize {
        self.cell.get().map_or(0, |r| r.bytes())
    }
}

#[derive(Default)]
pub struct HtmlCache {
    entries: Mutex<HashMap<String, Entry>>,
}

impl HtmlCache {
    pub fn cell(&self, key: &str) -> Cell {
        let mut entries = self.entries.lock().expect("cache lock");
        entries.retain(|_, e| e.created.elapsed() < KEEP);
        entries
            .entry(key.to_string())
            .or_insert_with(|| Entry {
                created: Instant::now(),
                cell: Cell::default(),
            })
            .cell
            .clone()
    }

    /// Called with the filled cell: forgets a result that may be different the next time or
    /// needs too much room, and the oldest ones when there are too many.
    pub fn settle(&self, key: &str, cell: &Cell) {
        let mut entries = self.entries.lock().expect("cache lock");
        let keep = cell
            .get()
            .is_some_and(|r| r.is_final() && r.bytes() <= MAX_BYTES);
        if !keep && entries.get(key).is_some_and(|e| Arc::ptr_eq(&e.cell, cell)) {
            entries.remove(key);
        }
        let mut bytes: usize = entries.values().map(Entry::bytes).sum();
        while bytes > MAX_BYTES {
            let oldest = entries
                .iter()
                .filter(|(_, e)| e.bytes() > 0)
                .min_by_key(|(_, e)| e.created)
                .map(|(k, _)| k.clone());
            let Some(entry) = oldest.and_then(|k| entries.remove(&k)) else {
                break;
            };
            bytes -= entry.bytes();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fill(cache: &HtmlCache, key: &str, bytes: usize) {
        let cell = cache.cell(key);
        let result = HtmlResult {
            status: "ok".into(),
            html: "x".repeat(bytes),
            ..Default::default()
        };
        cell.set(Arc::new(result)).expect("empty cell");
        cache.settle(key, &cell);
    }

    fn has(cache: &HtmlCache, key: &str) -> bool {
        cache.cell(key).get().is_some()
    }

    #[test]
    fn large_results_make_room() {
        let cache = HtmlCache::default();
        for i in 0..40 {
            fill(&cache, &format!("small {i}"), 1000);
        }
        assert!(has(&cache, "small 0"));
        fill(&cache, "a", MAX_BYTES / 2);
        fill(&cache, "b", MAX_BYTES / 2);
        assert!(!has(&cache, "small 0"), "the oldest ones make room");
        assert!(has(&cache, "b"));
        fill(&cache, "c", MAX_BYTES + 1);
        assert!(!has(&cache, "c"), "larger than the whole cache");
        assert!(has(&cache, "b"), "and the others stay");
    }
}
