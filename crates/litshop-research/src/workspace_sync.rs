//! Owner-only bridge from confined research workspace leases to independent
//! WebDAV snapshot preparation. Neither this module nor the sync crate is a
//! native Agent tool. Publication and restoration are separate explicit steps.
use crate::study_workspace::{RelativePath, WorkspaceLease};
use anyhow::{ensure, Result};
use litshop_sync::workspace_webdav::{validate_workspace_snapshot_path, PreparedWorkspaceSnapshot};
use sha2::{Digest, Sha256};

pub use litshop_sync::workspace_webdav::{
    StagedWorkspaceRestore, WorkspacePublication, WorkspaceSnapshotManifest, WorkspaceSnapshotRef,
    DEFAULT_WORKSPACE_CHUNK_SIZE,
};

/// Capture *only* the selected relative files and explicitly selected
/// directories. Unselected files, hidden/internal state, databases and
/// credential/cache names do not enter the spool. The caller presents the
/// returned exact inventory and immutable digests for separate upload review.
/// This is not an OS-wide point-in-time snapshot of a running process.
pub fn prepare_workspace_snapshot(
    lease: &WorkspaceLease,
    files: Vec<RelativePath>,
    directories: Vec<RelativePath>,
    chunk_size: usize,
) -> Result<PreparedWorkspaceSnapshot> {
    prepare_workspace_snapshot_with_links(lease,files,directories,Vec::new(),chunk_size)
}
pub fn prepare_workspace_snapshot_with_links(
    lease:&WorkspaceLease,files:Vec<RelativePath>,directories:Vec<RelativePath>,
    links:Vec<litshop_sync::workspace_webdav::WorkspaceDependencyLink>,chunk_size:usize,
)->Result<PreparedWorkspaceSnapshot>{
    lease.check_current()?;
    // Exact owner-visible link records are re-observed without following the
    // link, both before and after the regular-file snapshot.
    let verify_links=||->Result<()>{
        for link in &links{
            let path=RelativePath::new(&link.relative_path)?;
            ensure!(lease.inspect_dependency_link(&path)?==*link,"dependency link review changed");
        }
        Ok(())
    };
    verify_links()?;
    // Validate the complete requested scope before accessing any bytes.
    for path in files.iter().chain(&directories) {
        validate_workspace_snapshot_path(path.as_str())?;
    }
    for dir in &directories {
        // Existing secure list operation proves the selected directory.
        lease.list(Some(dir), 1)?;
    }
    let prepared = PreparedWorkspaceSnapshot::prepare_with_dependency_links(
        lease.project_id(),
        files.iter().map(|p| p.as_str().to_owned()).collect(),
        directories.iter().map(|p| p.as_str().to_owned()).collect(),
        links.clone(),chunk_size,
        |path| {
            let path = RelativePath::new(path)?;
            let read = lease.snapshot_read_file(&path)?;
            ensure!(
                read.offset == 0
                    && read.total_bytes == read.bytes.len() as u64
                    && read.sha256 == format!("{:x}", Sha256::digest(&read.bytes)),
                "workspace selection changed or incomplete"
            );
            Ok(read.bytes)
        },
    )?;
    verify_links()?;
    lease.check_current()?;
    Ok(prepared)
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::study_workspace::{WorkspaceRights, WorkspaceRootReview};
    use std::fs;
    use std::os::unix::fs::{symlink, DirBuilderExt};
    use uuid::Uuid;
    fn p(path: &str) -> RelativePath {
        RelativePath::new(path).unwrap()
    }
    #[test]
    fn owner_webdav_snapshot_confined_to_inner_workspace_not_outer_ptc()->Result<()>{
        let t=tempfile::tempdir_in(std::env::current_dir()?)?;
        let study=t.path().join("study");let workspace=study.join("workspace");let library=t.path().join("library");
        let private=|p:&std::path::Path|{fs::DirBuilder::new().mode(0o700).recursive(true).create(p)};
        private(&workspace)?;private(&library)?;
        fs::write(study.join("source.txt"),b"outer-only data")?;fs::write(workspace.join("source.txt"),b"inner selection")?;
        for root in [&study,&workspace]{private(&root.join(".agents/tools/ptc_demo"))?;fs::write(root.join(".agents/tools/ptc_demo/main.py"),b"not selected")?;}
        private(&study.join(".agents/tools/.litshop-ptc-copy-ptc_demo"))?;
        fs::write(study.join(".agents/tools/.litshop-ptc-copy-ptc_demo/intent.json"),b"retained intent")?;
        let lease=WorkspaceRootReview::new(Uuid::new_v4(),&workspace,&library)?.approve(true,WorkspaceRights::READ_ONLY)?;
        let prepared=prepare_workspace_snapshot(&lease,vec![p("source.txt")],vec![],DEFAULT_WORKSPACE_CHUNK_SIZE)?;
        assert_eq!(prepared.review().files.len(),1);
        assert_eq!(prepared.review().files[0].sha256,format!("{:x}",Sha256::digest(b"inner selection")));
        assert!(RelativePath::new("../.agents/tools/ptc_demo/main.py").is_err());
        assert!(validate_workspace_snapshot_path(".agents/tools/ptc_demo/main.py").is_err());
        assert!(validate_workspace_snapshot_path(".agents/tools/.litshop-ptc-copy-ptc_demo/intent.json").is_err());
        assert_eq!(fs::read(study.join("source.txt"))?,b"outer-only data");
        assert_eq!(fs::read(study.join(".agents/tools/.litshop-ptc-copy-ptc_demo/intent.json"))?,b"retained intent");Ok(())
    }
    #[test]
    fn owner_snapshot_scope_actual_confined_lease_and_revoke() {
        let temp = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let root = temp.path().join("workspace");
        let lib = temp.path().join("library");
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        fs::DirBuilder::new().mode(0o700).create(&lib).unwrap();
        fs::create_dir(root.join("data")).unwrap();
        fs::create_dir(root.join("empty")).unwrap();
        fs::write(root.join("data/result.txt"), b"exact scientific artifact").unwrap();
        fs::write(root.join(".env"), b"not selected and not transferable").unwrap();
        fs::write(root.join("omitted.txt"), b"not selected").unwrap();
        let external = lib.join("outside");
        fs::write(&external, b"outside evidence").unwrap();
        symlink(&external, root.join("data/link")).unwrap();
        fs::hard_link(&external, root.join("data/hard")).unwrap();
        let id = Uuid::new_v4();
        let lease = WorkspaceRootReview::new(id, &root, &lib)
            .unwrap()
            .approve(true, WorkspaceRights::READ_ONLY)
            .unwrap();
        let snapshot = prepare_workspace_snapshot(
            &lease,
            vec![p("data/result.txt")],
            vec![p("empty")],
            DEFAULT_WORKSPACE_CHUNK_SIZE,
        )
        .unwrap();
        assert_eq!(snapshot.review().workspace_id, id);
        assert_eq!(snapshot.review().files.len(), 1);
        assert_eq!(snapshot.review().directories, vec!["data", "empty"]);
        assert_eq!(
            snapshot.review().files[0].sha256,
            format!("{:x}", Sha256::digest(b"exact scientific artifact"))
        );
        assert_eq!(fs::read(&external).unwrap(), b"outside evidence");
        assert!(RelativePath::new(".env").is_err());
        for name in ["data/link", "data/hard"] {
            assert!(
                prepare_workspace_snapshot(
                    &lease,
                    vec![p(name)],
                    vec![],
                    DEFAULT_WORKSPACE_CHUNK_SIZE
                )
                .is_err(),
                "{name}"
            );
        }
        lease.revoke();
        assert!(prepare_workspace_snapshot(
            &lease,
            vec![p("data/result.txt")],
            vec![],
            DEFAULT_WORKSPACE_CHUNK_SIZE
        )
        .is_err());
        assert_eq!(
            fs::read(root.join("data/result.txt")).unwrap(),
            b"exact scientific artifact"
        );
    }
    #[test]
    fn denies_unreviewed_workspace_read_right() {
        let temp = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let root = temp.path().join("ws");
        let lib = temp.path().join("library");
        fs::DirBuilder::new().mode(0o700).create(&root).unwrap();
        fs::DirBuilder::new().mode(0o700).create(&lib).unwrap();
        fs::write(root.join("a.txt"), b"no authority").unwrap();
        let lease = WorkspaceRootReview::new(Uuid::new_v4(), &root, &lib)
            .unwrap()
            .approve(
                true,
                WorkspaceRights {
                    list: true,
                    read: false,
                    write: false,
                    delete: false,
                },
            )
            .unwrap();
        assert!(prepare_workspace_snapshot(
            &lease,
            vec![p("a.txt")],
            vec![],
            DEFAULT_WORKSPACE_CHUNK_SIZE
        )
        .is_err());
    }
}
