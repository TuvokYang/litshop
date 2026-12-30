//! Display-only grouping of a frozen coordinator preview. Never reorder the
//! preview itself or reconstruct an authority from a visual row number.
use litshop_sync::{LibrarySyncPreview, SyncAction, SyncUnitPreview};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum RowGroup {
    Conflicts,
    Ordinary,
}
impl RowGroup {
    pub(super) fn list_id(self) -> &'static str {
        match self {
            Self::Conflicts => "coordinator-conflict-list",
            Self::Ordinary => "coordinator-ordinary-list",
        }
    }
    pub(super) fn row_height(self, details: bool, diagnostics: bool) -> f32 {
        match self {
            Self::Conflicts if details => 220.,
            Self::Conflicts => 172.,
            Self::Ordinary if details || diagnostics => 104.,
            Self::Ordinary => 28.,
        }
    }
}

#[derive(Default)]
pub(super) struct PreviewGroups {
    pub(super) conflicts: Vec<usize>,
    pub(super) ordinary: Vec<usize>,
    pub(super) pushes: usize,
    pub(super) pulls: usize,
}
impl PreviewGroups {
    pub(super) fn gather(units: &[SyncUnitPreview], is_approved: impl Fn(&str) -> bool) -> Self {
        let mut groups = Self::default();
        let mut approved_conflicts = Vec::new();
        for (index, unit) in units.iter().enumerate() {
            match unit.action {
                SyncAction::Conflict if is_approved(&unit.unit_id) => {
                    approved_conflicts.push(index)
                }
                SyncAction::Conflict => groups.conflicts.push(index),
                action => {
                    groups.ordinary.push(index);
                    groups.pushes += usize::from(action == SyncAction::Push);
                    groups.pulls += usize::from(matches!(
                        action,
                        SyncAction::Pull | SyncAction::RecoverMissingLocal
                    ));
                }
            }
        }
        // Active/unresolved conflicts precede already verified approvals.
        // The original source ordinal remains unchanged in both groups.
        groups.conflicts.extend(approved_conflicts);
        groups
    }
}

/// Captured only while drawing an actual conflict row; both actions retain the
/// exact previously displayed preview and complete unit fingerprint/branches.
#[derive(Clone)]
pub(super) struct ReviewedConflictRow {
    preview_id: String,
    index: usize,
    unit: SyncUnitPreview,
}
impl ReviewedConflictRow {
    pub(super) fn new(preview_id: String, index: usize, unit: SyncUnitPreview) -> Self {
        Self {
            preview_id,
            index,
            unit,
        }
    }
    pub(super) fn unit_id(&self, current: Option<&LibrarySyncPreview>) -> Option<String> {
        let current = current?;
        if current.preview_id != self.preview_id || self.unit.action != SyncAction::Conflict {
            return None;
        }
        let exact = current.units.get(self.index)?;
        (exact == &self.unit).then(|| exact.unit_id.clone())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn unit(id: String, action: SyncAction) -> SyncUnitPreview {
        SyncUnitPreview {
            unit_id: id,
            base: None,
            local: None,
            remote: None,
            action,
            reason: "fixture".into(),
        }
    }
    fn preview(units: Vec<SyncUnitPreview>) -> LibrarySyncPreview {
        LibrarySyncPreview {
            preview_id: "preview-a".into(),
            device_id: "fixture".into(),
            library_identity_sha256: "fixture".into(),
            server: "fixture".into(),
            baseline_catalog_id: None,
            remote_catalog_id: None,
            units,
            metadata: None,
            pending_transaction_id: None,
            warnings: vec![],
        }
    }
    #[test]
    fn sync_preview_rows_prioritize_conflicts_and_keep_normal_rows_compact() {
        let mut units = (0..4096)
            .map(|i| unit(i.to_string(), SyncAction::Unchanged))
            .collect::<Vec<_>>();
        units[3097].action = SyncAction::Conflict;
        units[12].action = SyncAction::Push;
        units[100].action = SyncAction::Pull;
        units[101].action = SyncAction::RecoverMissingLocal;
        units[4095].action = SyncAction::Conflict;
        let groups = PreviewGroups::gather(&units, |id| id == "3097");
        assert_eq!(groups.conflicts, vec![4095, 3097]);
        assert_eq!(
            PreviewGroups::gather(&units, |_| false).conflicts,
            vec![3097, 4095]
        );
        assert_eq!(groups.pushes, 1);
        assert_eq!(groups.pulls, 2);
        assert_eq!(groups.ordinary.len(), 4094);
        assert!(groups.ordinary.windows(2).all(|pair| pair[0] < pair[1]));
        let mut all = groups.conflicts;
        all.extend(groups.ordinary);
        all.sort_unstable();
        assert_eq!(all, (0..4096).collect::<Vec<_>>());
        // Large unchanged groups are not inflated by the conflict layout.
        assert_eq!(RowGroup::Ordinary.row_height(false, false), 28.);
        assert_eq!(RowGroup::Ordinary.row_height(true, false), 104.);
        assert_eq!(RowGroup::Conflicts.row_height(false, false), 172.);
        assert_eq!(RowGroup::Conflicts.row_height(true, false), 220.);
        assert_ne!(RowGroup::Conflicts.list_id(), RowGroup::Ordinary.list_id());
    }
    #[test]
    fn sync_preview_conflict_click_requires_exact_frozen_unit_and_preview() {
        let mut p = preview(vec![
            unit("ordinary".into(), SyncAction::Unchanged),
            unit("exact-conflict".into(), SyncAction::Conflict),
        ]);
        let row = ReviewedConflictRow::new(p.preview_id.clone(), 1, p.units[1].clone());
        assert_eq!(row.unit_id(Some(&p)).as_deref(), Some("exact-conflict"));
        assert!(row.unit_id(None).is_none());
        p.preview_id = "preview-b".into();
        assert!(row.unit_id(Some(&p)).is_none());
        p.preview_id = "preview-a".into();
        p.units.swap(0, 1);
        assert!(row.unit_id(Some(&p)).is_none());
        p.units.swap(0, 1);
        p.units[1].local = Some(litshop_sync::LocalFingerprint {
            tree_sha256: "new-local-revision".into(),
            tombstone: false,
        });
        assert!(row.unit_id(Some(&p)).is_none());
        p.units[1].local = None;
        p.units[1].unit_id = "other-conflict".into();
        assert!(row.unit_id(Some(&p)).is_none());
        assert!(
            ReviewedConflictRow::new(p.preview_id.clone(), 0, p.units[0].clone())
                .unit_id(Some(&p))
                .is_none()
        );
    }
}
