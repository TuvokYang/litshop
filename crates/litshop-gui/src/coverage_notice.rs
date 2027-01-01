//! The notification inbox is a history of events, not a second status bar.
//! Observe the worker's read-only receipt and emit only a changed, settled issue.
use litshop_core::{IndexStatus, Library, SourceCoverageState};
use std::{collections::BTreeMap, path::PathBuf};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum Issue {
    // Extraction pending, partial text, unsupported extraction, failed source
    // integrity, metadata only (for a source expected to have text).
    Gaps([u64; 5]),
    Projection,
    Unavailable,
}
impl Issue {
    pub fn is_error(&self) -> bool {
        matches!(self, Self::Unavailable) || matches!(self, Self::Gaps(counts) if counts[3] != 0)
    }
    pub fn message(&self) -> String {
        use crate::i18n::{format_text, text};
        match self {
            Self::Gaps(counts) => {
                let keys = ["pending", "partial", "unsupported", "integrity", "metadata"];
                let detail = keys.into_iter().zip(counts).filter(|(_, n)| **n != 0)
                    .map(|(key, n)| format_text(&format!("notify.coverage.{key}"), &[("n", n.to_string())]))
                    .collect::<Vec<_>>().join(" / ");
                format_text("notify.coverage.detail", &[("counts", detail)])
            }
            Self::Projection => text("notify.coverage.projection").to_owned(),
            Self::Unavailable => text("notify.coverage.unavailable").to_owned(),
        }
    }
}

pub(super) enum Observation { Pending, Healthy, Issue(Issue) }
pub(super) struct Snapshot {
    pub root: PathBuf,
    pub status: Option<IndexStatus>,
    pub observation: Observation,
}
impl Snapshot {
    // Called on the writer worker, not in GPUI's render loop or timer tick.
    pub fn read(lib: &Library) -> Self {
        let status = lib.index_status().ok();
        let observation = match &status {
            None => Observation::Issue(Issue::Unavailable),
            Some(s) if s.pending != 0 => Observation::Pending,
            Some(s) if s.complete && s.source_coverage_complete => Observation::Healthy,
            Some(_) => match lib.index_actionable_coverage_gaps() {
                Err(_) => Observation::Issue(Issue::Unavailable),
                Ok(gaps) if gaps.is_empty() => Observation::Issue(Issue::Projection),
                Ok(gaps) => {
                    let mut counts = [0; 5];
                    for (state, n) in gaps {
                        let i = match state {
                            SourceCoverageState::ExtractionPending => 0,
                            SourceCoverageState::Partial => 1,
                            SourceCoverageState::Unsupported => 2,
                            SourceCoverageState::SourceCorrupt => 3,
                            SourceCoverageState::MetadataOnly => 4,
                            SourceCoverageState::Complete => continue,
                        };
                        counts[i] += n;
                    }
                    Observation::Issue(Issue::Gaps(counts))
                }
            },
        };
        Self { root: lib.root().to_owned(), status, observation }
    }
}

#[derive(Default)]
pub(super) struct Observer {
    // Kept separately from the clearable inbox; clearing a message does
    // not cause the next ordinary library operation to deliver it again.
    last: BTreeMap<PathBuf, Issue>,
}
impl Observer {
    pub fn observe(&mut self, root: PathBuf, observation: Observation) -> Option<Issue> {
        match observation {
            Observation::Pending => None,
            Observation::Healthy => { self.last.remove(&root); None }
            Observation::Issue(issue) if self.last.get(&root) == Some(&issue) => None,
            Observation::Issue(issue) => {
                self.last.insert(root, issue.clone());
                Some(issue)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn real_library_media_is_not_missing_text_and_invalid_text_warns_once() {
        let temp = tempfile::tempdir().unwrap();
        let mut lib = Library::open(temp.path().join("library")).unwrap();
        let unit = lib.create("mixed media").unwrap();
        let mut observer = Observer::default();
        let observe = |lib: &Library, observer: &mut Observer| {
            let shot = Snapshot::read(lib);
            observer.observe(shot.root, shot.observation)
        };
        let media = temp.path().join("clip.mp4");
        std::fs::write(&media, b"metadata-only fixture").unwrap();
        lib.add_attachment(&unit, &media).unwrap();
        lib.refresh_projection(false).unwrap();
        assert!(lib.index_status().unwrap().source_coverage_complete);
        assert_eq!(observe(&lib, &mut observer), None);

        let invalid = temp.path().join("invalid.txt");
        std::fs::write(&invalid, [0xff, 0xff, 0xff]).unwrap();
        lib.add_attachment(&unit, &invalid).unwrap();
        lib.refresh_projection(false).unwrap();
        assert!(!lib.index_status().unwrap().source_coverage_complete);
        assert_eq!(observe(&lib, &mut observer), Some(Issue::Gaps([0, 0, 1, 0, 0])));
        assert_eq!(observe(&lib, &mut observer), None);
    }
    #[test]
    fn pending_does_not_spam_or_mask_a_recurrence_after_real_recovery() {
        let mut observer = Observer::default();
        let root = PathBuf::from("A");
        let gap = Issue::Gaps([2,0,1,0,0]);
        assert!(!gap.is_error());
        assert!(Issue::Gaps([0,0,0,1,0]).is_error());
        assert!(Issue::Unavailable.is_error());
        let warning = || Observation::Issue(gap.clone());
        assert_eq!(observer.observe(root.clone(), warning()), Some(gap.clone()));
        assert_eq!(observer.observe(root.clone(), Observation::Pending), None);
        assert_eq!(observer.observe(root.clone(), warning()), None);
        assert_eq!(observer.observe(PathBuf::from("B"), warning()), Some(gap.clone()));
        assert_eq!(observer.observe(root.clone(), warning()), None);
        assert_eq!(observer.observe(root.clone(), Observation::Issue(Issue::Projection)), Some(Issue::Projection));
        assert_eq!(observer.observe(root.clone(), Observation::Healthy), None);
        assert_eq!(observer.observe(root.clone(), warning()), Some(gap));
        let new_counts = Issue::Gaps([1,0,1,0,0]);
        assert_eq!(observer.observe(root, Observation::Issue(new_counts.clone())), Some(new_counts));
    }
}
