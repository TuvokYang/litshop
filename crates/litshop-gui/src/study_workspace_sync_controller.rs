//! Owner-side adapter for workspace sync dialog. No Agent or library sync
//! data paths. Local scan is explicit, bounded, confined and does not select
//! anything automatically. Network operations reuse the reviewed service.
use anyhow::{ensure, Result};
use litshop_network::{resolve_device_route, ProxyTarget};
use litshop_research::{
    study_project::StudyProject,
    study_workspace::{EntryKind, RelativePath, WorkspaceLease, WorkspaceRights, MAX_LIST_ENTRIES},
    workspace_sync_service::{
        WorkspaceOperationState, WorkspaceOperationStatus, WorkspaceRemoteSession,
        WorkspaceUploadOperation,
    },
};
use litshop_sync::workspace_webdav::{
    validate_workspace_snapshot_path, WorkspacePublication, WorkspaceSnapshotRef,
    MAX_WORKSPACE_SNAPSHOT_FILE_BYTES,MAX_WORKSPACE_SNAPSHOT_FILES,WorkspaceDependencyLink,
};
use std::{collections::BTreeSet, path::PathBuf, sync::Arc};
use uuid::Uuid;

/// Advance the displayed, last-confirmed remote HEAD only from the actual
/// successful publication receipt and its matching terminal operation status.
/// A cancellation, conflict, interrupted commit, stale/foreign receipt or a
/// staged restore never manufactures a new remote HEAD in the UI.
pub(super) fn accept_publication_head(
    head: &mut Option<WorkspaceSnapshotRef>,
    receipt: Option<&WorkspacePublication>,
    status: Option<&WorkspaceOperationStatus>,
    workspace_id: Uuid,
    revision_id: Uuid,
) -> bool {
    let (Some(receipt), Some(status)) = (receipt, status) else {
        return false;
    };
    let pin = &receipt.snapshot;
    if status.state != WorkspaceOperationState::Published
        || status.snapshot.as_ref() != Some(pin)
        || status.workspace_id != workspace_id
        || status.revision_id != revision_id
        || pin.workspace_id != workspace_id
        || pin.revision_id != revision_id
        || pin.validate().is_err()
    {
        return false;
    }
    *head = Some(pin.clone());
    true
}

pub(super) const SCAN_LIMIT: usize = MAX_WORKSPACE_SNAPSHOT_FILES;
#[derive(Clone)]
pub(super) struct Binding {
    pub root: PathBuf,
    pub library: PathBuf,
    pub id: Uuid,
    pub generation: u64,
}
impl Binding {
    pub fn open(&self) -> Result<StudyProject> {
        let project = StudyProject::open(&self.root, &self.library)?;
        let snapshot = project.snapshot()?;
        ensure!(
            project.root() == self.root
                && snapshot.id == self.id.to_string()
                && snapshot.generation == self.generation,
            "Workspace owner review expired"
        );
        Ok(project)
    }
    /// Resolve the device's dedicated WebDAV route; no existing storage
    /// account credentials or endpoint are loaded, no request is made.
    pub fn endpoint(
        &self,
        url: &str,
        user: &str,
        password: &str,
    ) -> Result<Arc<WorkspaceRemoteSession>> {
        self.open()?;
        let route = resolve_device_route(&ProxyTarget::WebDav(format!("workspace-{}", self.id)))?;
        let auth = !user.is_empty() || !password.is_empty();
        WorkspaceRemoteSession::new(url, auth.then_some(user), auth.then_some(password), &route)
    }
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Candidate {
    pub path: RelativePath,
    pub kind: EntryKind,
    pub bytes: Option<u64>,
    pub dependency_link:Option<WorkspaceDependencyLink>,
}
#[derive(Debug, Clone, Default)]
pub(super) struct Scan {
    pub rows: Vec<Candidate>,
    pub excluded: usize,
    pub limited: bool,
}
fn scan_lease(lease: &WorkspaceLease) -> Result<Scan> {
    let mut scan = Scan::default();
    let mut pending = vec![None::<RelativePath>];
    'scan: while let Some(dir) = pending.pop() {
        let mut after = None;
        let mut first = true;
        loop {
            let page = lease.portable_list_after(dir.as_ref(), after.as_ref(), MAX_LIST_ENTRIES)?;
            // The unsafe count applies to the directory, not each page.
            if first {
                scan.excluded = scan.excluded.saturating_add(page.skipped_unsafe);
                first = false;
            }
            scan.excluded=scan.excluded.saturating_add(page.skipped_sensitive);
            for link in &page.dependency_links{
                if validate_workspace_snapshot_path(&link.relative_path).is_err(){scan.excluded+=1;continue}
                if scan.rows.len()>=SCAN_LIMIT{scan.limited=true;break 'scan;}
                scan.rows.push(Candidate{path:RelativePath::new(&link.relative_path)?,kind:EntryKind::File,
                    bytes:None,dependency_link:Some(link.clone())});
            }
            for entry in &page.entries {
                if validate_workspace_snapshot_path(&entry.path).is_err(){
                    scan.excluded = scan.excluded.saturating_add(1);
                    continue;
                }
                if entry.size.is_some_and(|n|n>MAX_WORKSPACE_SNAPSHOT_FILE_BYTES as u64){
                    // A normal file exceeds the current bounded sync reader.
                    // Stop rather than let Select All publish a silent subset.
                    scan.limited=true;break 'scan;
                }
                let path = RelativePath::new(&entry.path)?;
                if scan.rows.len() == SCAN_LIMIT {
                    scan.limited = true;
                    break 'scan;
                }
                if entry.kind == EntryKind::Directory {
                    pending.push(Some(path.clone()));
                }
                scan.rows.push(Candidate {
                    path,
                    kind: entry.kind.clone(),
                    bytes: entry.size,
                    dependency_link:None,
                });
            }
            if !page.truncated {
                break;
            }
            let last = page
                .entries
                .last()
                .ok_or_else(|| anyhow::anyhow!("Workspace listing cursor unavailable"))?;
            let next = RelativePath::new(&last.path)?;
            ensure!(
                after.as_ref() != Some(&next),
                "Workspace scan cursor did not advance"
            );
            after = Some(next);
        }
    }
    scan.rows
        .sort_by(|a, b| a.path.as_str().cmp(b.path.as_str()));
    Ok(scan)
}
pub(super) fn scan(binding: &Binding) -> Result<Scan> {
    let project = binding.open()?;
    let lease = project
        .review_workspace()?
        .approve(true, WorkspaceRights::READ_ONLY)?;
    let scan = scan_lease(&lease)?;
    drop(lease);
    binding.open()?;
    Ok(scan)
}
/// The user must select each path (or explicitly select all eligible rows).
/// The immutable scan prevents adding an unseen hand-typed or excluded path.
fn split_selection_with_links(scan:&Scan,selected:&BTreeSet<String>)
    ->Result<(Vec<RelativePath>,Vec<RelativePath>,Vec<WorkspaceDependencyLink>)>{
    ensure!(!scan.limited,"Workspace inventory exceeds the safe transfer limit; no partial snapshot was prepared");
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    let mut links=Vec::new();
    for row in &scan.rows {
        if selected.contains(row.path.as_str()) {
            if let Some(link)=&row.dependency_link{links.push(link.clone());continue}
            match row.kind {
                EntryKind::File => files.push(row.path.clone()),
                EntryKind::Directory => dirs.push(row.path.clone()),
            }
        }
    }
    ensure!(
        !selected.is_empty() && files.len() + dirs.len()+links.len() == selected.len(),
        "Workspace selection is empty or differs from scan"
    );
    Ok((files,dirs,links))
}
#[cfg(test)]
fn split_selection(scan:&Scan,selected:&BTreeSet<String>)->Result<(Vec<RelativePath>,Vec<RelativePath>)>{
    let (files,dirs,links)=split_selection_with_links(scan,selected)?;
    ensure!(links.is_empty(),"fixture selection contains links");Ok((files,dirs))
}
pub(super) fn prepare(
    binding: &Binding,
    remote: Arc<WorkspaceRemoteSession>,
    scan: &Scan,
    selected: &BTreeSet<String>,
    chunk_mib: usize,
    parent: Option<WorkspaceSnapshotRef>,
) -> Result<WorkspaceUploadOperation> {
    let (files,dirs,links)=split_selection_with_links(scan,selected)?;
    let chunk = chunk_mib
        .checked_mul(1024 * 1024)
        .ok_or_else(|| anyhow::anyhow!("Invalid workspace chunk size"))?;
    WorkspaceUploadOperation::prepare_with_dependency_links(
        remote,
        binding.open()?,
        binding.id,
        binding.generation,
        files,
        dirs,
        links,chunk,
        parent,
        true,
    )
}
#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::fs;
    #[test]
    fn scan_exact_project_excludes_hidden_links_and_requires_explicit_seen_selection() {
        let temp = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let lib = temp.path().join("library");
        fs::create_dir(&lib).unwrap();
        let p = StudyProject::create(&temp.path().join("projects"), &lib, "Study", "").unwrap();
        fs::create_dir(p.workspace().join("src")).unwrap();
        fs::write(p.workspace().join("src/main.rs"), b"fn main(){}").unwrap();
        fs::write(p.workspace().join(".env"), b"credential").unwrap();
        let outside = lib.join("outside");
        fs::write(&outside, b"outside").unwrap();
        std::os::unix::fs::symlink(&outside, p.workspace().join("link")).unwrap();
        let s = p.snapshot().unwrap();
        let binding = Binding {
            root: p.root().to_owned(),
            library: lib,
            id: Uuid::parse_str(&s.id).unwrap(),
            generation: s.generation,
        };
        let scanned = scan(&binding).unwrap();
        assert_eq!(
            scanned
                .rows
                .iter()
                .map(|r| r.path.as_str())
                .collect::<Vec<_>>(),
            vec!["src", "src/main.rs"]
        );
        assert!(scanned.excluded >= 1);
        assert!(split_selection(&scanned, &BTreeSet::new()).is_err());
        let mut incomplete=scanned.clone();incomplete.limited=true;
        assert!(split_selection(&incomplete,&BTreeSet::from(["src/main.rs".into()])).is_err());
        assert!(split_selection(&scanned, &BTreeSet::from([".env".into()])).is_err());
        let (files, dirs) =
            split_selection(&scanned, &BTreeSet::from(["src/main.rs".into()])).unwrap();
        assert_eq!(files[0].as_str(), "src/main.rs");
        assert!(dirs.is_empty());
        p.update_metadata(s.generation, "Changed", "").unwrap();
        assert!(scan(&binding).is_err());
    }
}

#[cfg(test)]
mod publication_head_tests {
    use super::*;
    use litshop_research::workspace_sync_service::WorkspaceOperationFailure;
    fn pin(workspace_id: Uuid, revision_id: Uuid, char_hex: char) -> WorkspaceSnapshotRef {
        WorkspaceSnapshotRef {
            workspace_id,
            revision_id,
            manifest_sha256: char_hex.to_string().repeat(64),
        }
    }
    fn status(
        pin: &WorkspaceSnapshotRef,
        state: WorkspaceOperationState,
    ) -> WorkspaceOperationStatus {
        WorkspaceOperationStatus {
            operation_id: Uuid::new_v4(),
            workspace_id: pin.workspace_id,
            revision_id: pin.revision_id,
            attempt: 2,
            state,
            phase: None,
            failure: None,
            snapshot: Some(pin.clone()),
        }
    }
    #[test]
    fn only_matching_verified_publish_receipt_updates_last_confirmed_head() {
        let workspace = Uuid::new_v4();
        let rev = Uuid::new_v4();
        let old = pin(workspace, Uuid::new_v4(), 'a');
        let candidate = pin(workspace, rev, 'b');
        let receipt = WorkspacePublication {
            snapshot: candidate.clone(),
            new_chunks: 0,
            reused_chunks: 0,
            already_published: false,
        };
        let mut head = Some(old.clone());
        let mut failed = status(&candidate, WorkspaceOperationState::RetryableFailure);
        failed.snapshot = None;
        failed.failure = Some(WorkspaceOperationFailure::RemoteOrIntegrityFailure);
        // Stale HEAD conflict or a failed request never updates from candidate.
        assert!(!accept_publication_head(
            &mut head,
            None,
            Some(&failed),
            workspace,
            rev
        ));
        assert_eq!(head, Some(old.clone()));
        for state in [
            WorkspaceOperationState::Cancelled,
            WorkspaceOperationState::ReconciliationRequired,
            WorkspaceOperationState::AwaitingBindingReview,
            WorkspaceOperationState::RetainedFreshWorkspace,
        ] {
            assert!(!accept_publication_head(
                &mut head,
                Some(&receipt),
                Some(&status(&candidate, state)),
                workspace,
                rev
            ));
            assert_eq!(head, Some(old.clone()));
        }
        let mut different = status(&candidate, WorkspaceOperationState::Published);
        different.snapshot = Some(old.clone());
        assert!(!accept_publication_head(
            &mut head,
            Some(&receipt),
            Some(&different),
            workspace,
            rev
        ));
        assert!(!accept_publication_head(
            &mut head,
            Some(&receipt),
            Some(&status(&candidate, WorkspaceOperationState::Published)),
            workspace,
            Uuid::new_v4()
        ));
        assert_eq!(head, Some(old));
        let confirmed = status(&candidate, WorkspaceOperationState::Published);
        assert!(accept_publication_head(
            &mut head,
            Some(&receipt),
            Some(&confirmed),
            workspace,
            rev
        ));
        assert_eq!(head, Some(candidate.clone()));
        // Reconciliation after a lost ACK can also carry a real verified
        // already-published receipt, including the first remote snapshot.
        let mut empty = None;
        let reconciled = WorkspacePublication {
            already_published: true,
            ..receipt
        };
        assert!(accept_publication_head(
            &mut empty,
            Some(&reconciled),
            Some(&confirmed),
            workspace,
            rev
        ));
        assert_eq!(empty, Some(candidate));
    }
}
