//! Transient native-workbench messages and their in-memory, window-scoped inbox.
//! The caller owns the operation dialog state; closing it never deletes inbox records.
use std::{collections::VecDeque, time::{Duration, Instant}};

const HISTORY_LIMIT: usize = 64;
const TEXT_LIMIT: usize = 2048;

#[derive(Debug)]
pub(super) struct Entry {
    pub message: String,
    pub error: bool,
    unread: bool,
}

#[derive(Default)]
pub(super) struct Notify {
    entries: VecDeque<Entry>, // newest first
    until: Option<Instant>,
    pub open: bool,
}

impl Notify {
    pub fn record(&mut self, message: &str, error: bool, now: Instant) {
        let message = message.trim();
        if message.is_empty() { return; }
        let message = if message.len() <= TEXT_LIMIT { message.to_owned() } else {
            let mut end = TEXT_LIMIT - '…'.len_utf8();
            while !message.is_char_boundary(end) { end -= 1; }
            format!("{}…", &message[..end])
        };
        if self.entries.len() == HISTORY_LIMIT { self.entries.pop_back(); }
        self.entries.push_front(Entry { message, error, unread: !self.open });
        self.until = (!self.open).then(|| now + Duration::from_secs(if error { 20 } else { 5 }));
    }

    pub fn transient(&self, now: Instant) -> Option<&Entry> {
        if self.until.is_some_and(|end| now < end) { self.entries.front() } else { None }
    }

    /// Returns true only on the tick that needs a repaint.
    pub fn expire(&mut self, now: Instant) -> bool {
        if self.until.is_some_and(|end| now >= end) {
            self.until = None;
            true
        } else { false }
    }
    pub fn badge(&self) -> Option<bool> {
        let mut incoming = self.entries.iter().filter(|n| n.unread).peekable();
        incoming.peek()?;
        Some(incoming.any(|n| n.error))
    }
    pub fn toggle(&mut self) {
        self.open = !self.open;
        if self.open {
            for n in &mut self.entries { n.unread = false; }
            self.until = None;
        }
    }
    pub fn history(&self) -> impl ExactSizeIterator<Item = &Entry> { self.entries.iter() }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn expiry_preserves_results_and_severity() {
        let t = Instant::now();
        let mut n = Notify::default();
        n.record("rendering", false, t);
        assert_eq!(n.badge(), Some(false));
        assert!(n.transient(t + Duration::from_secs(4)).is_some());
        assert!(n.expire(t + Duration::from_secs(5)));
        assert!(n.transient(t + Duration::from_secs(5)).is_none());
        assert!(!n.expire(t + Duration::from_secs(6)));
        n.record("failed", true, t);
        n.record("ready", false, t);
        assert_eq!(n.badge(), Some(true));
        assert_eq!(n.history().count(), 3);
        n.record("failure", true, t);
        assert!(n.transient(t + Duration::from_secs(19)).is_some());
        assert!(n.expire(t + Duration::from_secs(20)));
        assert_eq!(n.history().next().unwrap().message, "failure");
    }
    #[test]
    fn reading_resets_unread_but_keeps_history() {
        let t = Instant::now();
        let mut n = Notify::default();
        n.record("first", true, t);
        n.toggle();
        assert_eq!(n.badge(), None);
        assert!(n.transient(t).is_none());
        n.record("while open", false, t);
        assert_eq!(n.badge(), None);
        n.toggle();
        n.record("later", false, t);
        assert_eq!(n.badge(), Some(false));
        assert_eq!(n.history().map(|x| x.message.as_str()).collect::<Vec<_>>(), ["later", "while open", "first"]);
    }
    #[test]
    fn history_is_bounded_and_does_not_split_non_ascii() {
        let t = Instant::now();
        let mut n = Notify::default();
        n.record("  ", false, t);
        assert_eq!(n.history().len(), 0);
        n.record("one error", true, t);
        for _ in 0..HISTORY_LIMIT { n.record(&"库".repeat(4000), false, t); }
        assert_eq!(n.history().len(), HISTORY_LIMIT);
        assert_eq!(n.badge(), Some(false));
        assert!(n.history().all(|x| x.message.len() <= TEXT_LIMIT && x.message.ends_with('…')));
    }
}
