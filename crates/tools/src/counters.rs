//! Process-wide usage totals for an operator (#1358): how often each tool
//! ran, and which limits refused work. A server writes them to its own log
//! now and then (`web_server::counters`); the desktop counts and never
//! reads them.
//!
//! A count is named only by `&'static str` parts, so nothing a user typed or
//! owns (an id, an email, a project or file name, a path, error text) can
//! become a name: the type rules it out, not a review. Names are
//! `group.name`, both parts constants in the code that counts.
//!
//! Counts start at zero when the process starts and only grow; a restart
//! starts them again.

use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};

/// A count's name: its group (`tool_ok`, `refused`) and its name within it
/// (a tool's name, a reason).
pub type Key = (&'static str, &'static str);

/// A set of totals. The process has one ([`global`]); tests make their own.
#[derive(Debug, Default)]
pub struct Counters {
    counts: Mutex<BTreeMap<Key, u64>>,
}

impl Counters {
    /// An empty set.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds `n` to `group.name`.
    pub fn add(&self, group: &'static str, name: &'static str, n: u64) {
        let mut counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        let count = counts.entry((group, name)).or_insert(0);
        *count = count.saturating_add(n);
    }

    /// Adds one to `group.name`.
    pub fn bump(&self, group: &'static str, name: &'static str) {
        self.add(group, name, 1);
    }

    /// Every count so far, sorted by name.
    pub fn snapshot(&self) -> Vec<(Key, u64)> {
        let counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        counts.iter().map(|(k, v)| (*k, *v)).collect()
    }

    /// One count, zero if it was never bumped.
    pub fn get(&self, group: &'static str, name: &'static str) -> u64 {
        let counts = self.counts.lock().unwrap_or_else(|e| e.into_inner());
        counts.get(&(group, name)).copied().unwrap_or(0)
    }
}

/// The process's totals.
pub fn global() -> &'static Counters {
    static GLOBAL: OnceLock<Counters> = OnceLock::new();
    GLOBAL.get_or_init(Counters::new)
}

/// Adds one to `group.name` in the process's totals.
pub fn bump(group: &'static str, name: &'static str) {
    global().bump(group, name);
}

/// Adds `n` to `group.name` in the process's totals.
pub fn add(group: &'static str, name: &'static str, n: u64) {
    global().add(group, name, n);
}

/// The group every refusal of work is counted in; the name is the reason.
pub const REFUSED: &str = "refused";

/// Counts a refusal of work in the process's totals: `refused.<reason>`.
/// The word for a memory or edit-slot refusal in a tool's or a command's
/// answer, known by the one sentence each such refusal carries
/// ([`crate::audio_budget::BUSY`], [`crate::audio_budget::TOO_LARGE`],
/// [`crate::edit_slot::BUSY`]); `None` for any other answer.
pub fn budget_refusal(text: &str) -> Option<&'static str> {
    if text.contains(crate::audio_budget::BUSY) {
        Some("budget_busy")
    } else if text.contains(crate::audio_budget::TOO_LARGE) {
        Some("too_large")
    } else if text.contains(crate::edit_slot::BUSY) {
        Some("edit_busy")
    } else {
        None
    }
}

pub fn refused(reason: &'static str) {
    bump(REFUSED, reason);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_add_up_by_name_and_list_sorted() {
        let c = Counters::new();
        c.bump("tool_ok", "split_clip");
        c.bump("tool_ok", "split_clip");
        c.add("audio_secs", "render", 90);
        c.bump("refused", "budget_busy");
        assert_eq!(c.get("tool_ok", "split_clip"), 2);
        assert_eq!(c.get("tool_ok", "never"), 0);
        assert_eq!(
            c.snapshot(),
            vec![
                (("audio_secs", "render"), 90),
                (("refused", "budget_busy"), 1),
                (("tool_ok", "split_clip"), 2),
            ]
        );
    }

    #[test]
    fn a_count_saturates_rather_than_wrapping() {
        let c = Counters::new();
        c.add("g", "n", u64::MAX);
        c.bump("g", "n");
        assert_eq!(c.get("g", "n"), u64::MAX);
    }
}
