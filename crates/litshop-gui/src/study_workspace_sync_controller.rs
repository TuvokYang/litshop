//! Owner-side adapter for workspace sync dialog. No Agent or library sync
//! data paths. Local scan is explicit, bounded, confined and does not select
//! anything automatically. Network operations reuse the reviewed service.
use anyhow::{ensure, Result};
use litshop_network::{resolve_device_route, ProxyTarget};
use litshop_research::{
    study_project::StudyProject,
    study_workspace::{EntryKind, RelativePath, WorkspaceLease, WorkspaceRights, MAX_LIST_ENTRIES},
    workspace_sync_service::{WorkspaceRemoteSession, WorkspaceUploadOperation},
};
use litshop_sync::workspace_webdav::{
    validate_workspace_snapshot_path, WorkspaceSnapshotRef, MAX_WORKSPACE_SNAPSHOT_FILE_BYTES,
};
use std::{collections::BTreeSet, path::PathBuf, sync::Arc};
use uuid::Uuid;

pub(super) const SCAN_LIMIT: usize = 4096;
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
            let page = lease.list_after(dir.as_ref(), after.as_ref(), MAX_LIST_ENTRIES)?;
            // The unsafe count applies to the directory, not each page.
            if first {
                scan.excluded = scan.excluded.saturating_add(page.skipped_unsafe);
                first = false;
            }
            for entry in &page.entries {
                if validate_workspace_snapshot_path(&entry.path).is_err()
                    || entry
                        .size
                        .is_some_and(|n| n > MAX_WORKSPACE_SNAPSHOT_FILE_BYTES as u64)
                {
                    scan.excluded = scan.excluded.saturating_add(1);
                    continue;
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
pub(super) fn split_selection(
    scan: &Scan,
    selected: &BTreeSet<String>,
) -> Result<(Vec<RelativePath>, Vec<RelativePath>)> {
    let mut files = Vec::new();
    let mut dirs = Vec::new();
    for row in &scan.rows {
        if selected.contains(row.path.as_str()) {
            match row.kind {
                EntryKind::File => files.push(row.path.clone()),
                EntryKind::Directory => dirs.push(row.path.clone()),
            }
        }
    }
    ensure!(
        !selected.is_empty() && files.len() + dirs.len() == selected.len(),
        "Workspace selection is empty or differs from scan"
    );
    Ok((files, dirs))
}
pub(super) fn prepare(
    binding: &Binding,
    remote: Arc<WorkspaceRemoteSession>,
    scan: &Scan,
    selected: &BTreeSet<String>,
    chunk_mib: usize,
    parent: Option<WorkspaceSnapshotRef>,
) -> Result<WorkspaceUploadOperation> {
    let (files, dirs) = split_selection(scan, selected)?;
    let chunk = chunk_mib
        .checked_mul(1024 * 1024)
        .ok_or_else(|| anyhow::anyhow!("Invalid workspace chunk size"))?;
    WorkspaceUploadOperation::prepare(
        remote,
        binding.open()?,
        binding.id,
        binding.generation,
        files,
        dirs,
        chunk,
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
        assert!(split_selection(&scanned, &BTreeSet::from([".env".into()])).is_err());
        let (files, dirs) =
            split_selection(&scanned, &BTreeSet::from(["src/main.rs".into()])).unwrap();
        assert_eq!(files[0].as_str(), "src/main.rs");
        assert!(dirs.is_empty());
        p.update_metadata(s.generation, "Changed", "").unwrap();
        assert!(scan(&binding).is_err());
    }
}
