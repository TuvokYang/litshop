//! Transient native-workbench messages and their in-memory, window-scoped inbox.
//! The caller owns the operation dialog state; closing it never deletes inbox records.
use std::{collections::VecDeque, sync::Arc, time::{Duration, Instant, SystemTime}};

const HISTORY_LIMIT: usize = 64;
const TEXT_LIMIT: usize = 2048;

#[derive(Copy, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub(super) enum Severity { Normal, Warning, Error }

/// Captured at ingestion; never inferred from whichever page is being rendered.
#[derive(Copy, Clone, Debug, PartialEq, Eq)]
pub(super) enum Source { Workbench, Library, Research, Index }

#[derive(Debug)]
pub(super) struct Entry {
    pub id: usize,
    pub source: Source,
    pub timestamp: SystemTime,
    pub message: String,
    pub severity: Severity,
    unread: bool,
}
impl Entry { pub(super) fn unread(&self)->bool { self.unread } }

#[derive(Default)]
pub(super) struct Notify {
    // Unserialized owner identity, not an inbox record or authority grant.
    identity: Arc<()>,
    entries: VecDeque<Entry>, // newest first
    next_id: usize,
    until: Option<Instant>,
    pub open: bool,
    pub muted: bool,
}

impl Notify {
    pub(super) fn identity(&self)->Arc<()> { self.identity.clone() }
    #[allow(dead_code)]
    pub fn record(&mut self, message: &str, error: bool, now: Instant) {
        self.record_from(Source::Workbench, message, error, now);
    }
    pub fn record_from(&mut self, source: Source, message: &str, error: bool, now: Instant) {
        self.push(source, message, if error { Severity::Error } else { Severity::Normal }, now);
    }

    #[allow(dead_code)]
    pub fn warn(&mut self, message: &str, now: Instant) {
        self.warn_from(Source::Workbench, message, now);
    }
    pub fn warn_from(&mut self, source: Source, message: &str, now: Instant) {
        self.push(source, message, Severity::Warning, now);
    }

    fn push(&mut self, source: Source, message: &str, severity: Severity, now: Instant) {
        let message = message.trim();
        if message.is_empty() { return; }
        let message = if message.len() <= TEXT_LIMIT { message.to_owned() } else {
            let mut end = TEXT_LIMIT - '…'.len_utf8();
            while !message.is_char_boundary(end) { end -= 1; }
            format!("{}…", &message[..end])
        };
        if self.entries.len() == HISTORY_LIMIT { self.entries.pop_back(); }
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        self.entries.push_front(Entry { id, source, timestamp: SystemTime::now(), message, severity, unread: !self.open });
        self.until = (!self.open && !self.muted).then(|| now + Duration::from_secs(match severity { Severity::Error => 20, Severity::Warning => 8, Severity::Normal => 5 }));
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
    pub fn badge(&self) -> Option<Severity> {
        self.entries.iter().filter(|n| n.unread).map(|n| n.severity).max()
    }
    /// Mute only transient presentation. No events or unread severity are lost.
    pub fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        if self.muted { self.until = None; }
    }
    pub fn clear(&mut self) {
        self.entries.clear();
        self.until = None;
    }
    pub fn remove(&mut self, id: usize) {
        if self.entries.front().is_some_and(|n| n.id == id) {
            self.until = None;
        }
        self.entries.retain(|n| n.id != id);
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
        assert_eq!(n.badge(), Some(Severity::Normal));
        assert!(n.transient(t + Duration::from_secs(4)).is_some());
        assert!(n.expire(t + Duration::from_secs(5)));
        assert!(n.transient(t + Duration::from_secs(5)).is_none());
        assert!(!n.expire(t + Duration::from_secs(6)));
        n.record("failed", true, t);
        n.record("ready", false, t);
        assert_eq!(n.badge(), Some(Severity::Error));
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
        assert_eq!(n.badge(), Some(Severity::Normal));
        assert_eq!(n.history().map(|x| x.message.as_str()).collect::<Vec<_>>(), ["later", "while open", "first"]);
    }
    #[test]
    fn warning_is_transient_but_remains_in_history() {
        let t = Instant::now();
        let mut n = Notify::default();
        n.warn("部分正文暂未索引", t);
        assert_eq!(n.badge(), Some(Severity::Warning));
        assert!(n.expire(t + Duration::from_secs(8)));
        assert!(n.transient(t + Duration::from_secs(8)).is_none());
        assert_eq!(n.history().next().unwrap().severity, Severity::Warning);
        n.toggle();
        assert_eq!(n.history().len(), 1);
        assert_eq!(n.badge(), None);
    }
    #[test]
    fn removing_one_or_all_updates_unread_and_never_replays_a_previous_toast() {
        let t = Instant::now();
        let mut n = Notify::default();
        n.warn("one", t);
        n.record("two", true, t);
        let error = n.history().next().unwrap().id;
        n.record("three", false, t);
        let normal = n.history().next().unwrap().id;
        assert_eq!(n.badge(), Some(Severity::Error));
        n.remove(error);
        assert_eq!(n.badge(), Some(Severity::Warning));
        assert_eq!(n.transient(t).unwrap().message, "three");
        n.remove(normal);
        assert!(n.transient(t).is_none());
        n.toggle();
        n.clear();
        assert!(n.open);
        assert_eq!(n.history().len(), 0);
        assert_eq!(n.badge(), None);
        n.toggle();
        n.record("new", true, t);
        assert_eq!(n.transient(t).unwrap().message, "new");
        assert!(n.history().all(|e| e.id != error && e.id != normal));
    }
    #[test]
    fn mute_preserves_new_notifications_severity_and_original_source() {
        let t = Instant::now();
        let mut n = Notify::default();
        n.record_from(Source::Research, "one", false, t);
        n.toggle_mute();
        assert!(n.muted && n.transient(t).is_none());
        let before = SystemTime::now();
        n.warn_from(Source::Index, "two", t);
        n.record_from(Source::Library, "three", true, t);
        let after = SystemTime::now();
        assert_eq!(n.badge(), Some(Severity::Error));
        assert!(n.transient(t).is_none());
        let history: Vec<_> = n.history().collect();
        assert_eq!(history.iter().map(|e| e.source).collect::<Vec<_>>(),
            [Source::Library, Source::Index, Source::Research]);
        assert!((before..=after).contains(&history[0].timestamp));
        assert!((before..=after).contains(&history[1].timestamp));
        n.toggle_mute();
        assert!(!n.muted && n.transient(t).is_none());
        n.record("next", false, t);
        assert_eq!(n.transient(t).unwrap().source, Source::Workbench);
        n.toggle();
        n.clear();
        assert!(!n.muted && n.open);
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
        assert_eq!(n.badge(), Some(Severity::Normal));
        assert!(n.history().all(|x| x.message.len() <= TEXT_LIMIT && x.message.ends_with('…')));
    }
}
