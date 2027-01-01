//! Actual owner workflow against the existing isolated HTTP loopback fixture.
#![cfg(target_os = "linux")]
use litshop_network::{ProxyRoute, ResolvedRoute};
use litshop_research::{
    study_project::StudyProject, study_workspace::RelativePath, workspace_sync_service::*,
};
use litshop_sync::workspace_webdav::{
    WorkspaceSnapshotRef, WorkspaceTransferPhase, DEFAULT_WORKSPACE_CHUNK_SIZE,
};
use std::{
    fs,
    sync::Arc,
    thread,
    time::{Duration, Instant},
};
use uuid::Uuid;
#[path = "../../litshop-sync/tests/support/webdav.rs"]
mod fixture;
use fixture::Server;

struct Local {
    _root: tempfile::TempDir,
    project: StudyProject,
    id: Uuid,
    generation: u64,
}
impl Local {
    fn new() -> Self { Self::new_with_workspace(false) }
    fn new_with_workspace(external: bool) -> Self {
        let root = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
        let lib = root.path().join("library");
        fs::create_dir(&lib).unwrap();
        let selected = root.path().join("owner-selected-workspace");
        let project = StudyProject::create_with_workspace(
            &root.path().join("projects"),
            &lib,
            "Controlled research",
            "Evidence",
            external.then_some(selected.as_path()),
        )
        .unwrap();
        let state = project.snapshot().unwrap();
        let id = Uuid::parse_str(&state.id).unwrap();
        fs::create_dir(project.workspace().join("data")).unwrap();
        fs::create_dir(project.workspace().join("empty")).unwrap();
        fs::write(project.workspace().join("data/result.txt"), b"exact result").unwrap();
        fs::write(
            project.workspace().join("not-selected.txt"),
            b"not selected",
        )
        .unwrap();
        fs::write(project.workspace().join(".env"), b"not transferable").unwrap();
        Self {
            _root: root,
            project,
            id,
            generation: state.generation,
        }
    }
    fn upload(
        &self,
        remote: Arc<WorkspaceRemoteSession>,
        expected: Option<WorkspaceSnapshotRef>,
    ) -> WorkspaceUploadOperation {
        WorkspaceUploadOperation::prepare(
            remote,
            self.project.clone(),
            self.id,
            self.generation,
            vec![RelativePath::new("data/result.txt").unwrap()],
            vec![RelativePath::new("empty").unwrap()],
            DEFAULT_WORKSPACE_CHUNK_SIZE,
            expected,
            true,
        )
        .unwrap()
    }
}
fn remote_session(server: &Server) -> Arc<WorkspaceRemoteSession> {
    // A configured explicit proxy has no listener; loopback bypass is an
    // existing reviewed ResolvedRoute behavior. No other address is contacted.
    let route = ResolvedRoute::from_route(&ProxyRoute::Explicit {
        endpoint: "http://127.0.0.1:9".into(),
        bypass: vec![],
    })
    .unwrap();
    WorkspaceRemoteSession::new(
        &server.addr,
        Some("synthetic-account"),
        Some("synthetic-secret"),
        &route,
    )
    .unwrap()
}

#[test]
fn owner_exact_approval_new_device_restore_and_no_live_overwrite() {
    assert_reviewed_roundtrip(Local::new());
}
#[test]
fn selected_workspace_syncs_only_reviewed_files_and_restores_to_fresh_path() {
    assert_reviewed_roundtrip(Local::new_with_workspace(true));
}
fn assert_reviewed_roundtrip(local: Local) {
    let server = Server::start();
    let remote = remote_session(&server);
    assert!(remote.review().route_summary().contains("127.0.0.1:9"));
    let mut upload = local.upload(remote.clone(), None);
    let handle = upload.handle();
    let id = handle.status().unwrap().operation_id;
    assert_eq!(
        handle.status().unwrap().state,
        WorkspaceOperationState::AwaitingApproval
    );
    assert_eq!(upload.source_generation(), local.generation);
    assert_eq!(upload.inventory().files.len(), 1);
    assert!(server.state.lock().unwrap().files.is_empty());
    assert!(upload.execute(Uuid::new_v4(), true).is_err());
    assert!(upload.execute(id, false).is_err());
    assert!(remote.review_restore(local.id, None, false).is_err());
    assert!(server.state.lock().unwrap().gets.is_empty());
    // Later source edit does not change reviewed captured bytes.
    fs::write(
        local.project.workspace().join("data/result.txt"),
        b"live edited result",
    )
    .unwrap();
    let published = upload.execute(id, true).unwrap();
    assert_eq!(
        handle.status().unwrap().state,
        WorkspaceOperationState::Published
    );
    assert_eq!(
        handle.status().unwrap().snapshot,
        Some(published.snapshot.clone())
    );
    assert!(!handle.cancel().unwrap());
    let status = format!("{:?}", handle.status().unwrap());
    assert!(
        !status.contains("synthetic-secret")
            && !status.contains("synthetic-account")
            && !status.contains(&server.addr)
    );
    drop(remote);
    drop(upload);
    let remote2 = remote_session(&server);
    let mut restore = remote2
        .review_restore(local.id, None, true)
        .unwrap()
        .unwrap();
    assert_eq!(restore.snapshot(), &published.snapshot);
    assert_eq!(restore.inventory().files.len(), 1);
    let restore_handle = restore.handle();
    let restore_id = restore_handle.status().unwrap().operation_id;
    assert!(restore.execute(restore_id, false).is_err());
    let binding = restore.execute(restore_id, true).unwrap();
    assert_eq!(
        restore_handle.status().unwrap().state,
        WorkspaceOperationState::AwaitingBindingReview
    );
    let mut wrong = binding.clone();
    wrong.operation_id = Uuid::new_v4();
    assert!(restore.retain(&wrong, true).is_err());
    assert!(restore.retain(&binding, false).is_err());
    let fresh = restore.retain(&binding, true).unwrap();
    assert_eq!(fresh.review(), &binding);
    assert_ne!(fresh.path(), local.project.workspace());
    assert_eq!(
        fs::read(fresh.path().join("data/result.txt")).unwrap(),
        b"exact result"
    );
    assert!(fresh.path().join("empty").is_dir());
    assert!(!fresh.path().join(".env").exists() && !fresh.path().join("not-selected.txt").exists());
    assert_eq!(
        fs::read(local.project.workspace().join("data/result.txt")).unwrap(),
        b"live edited result"
    );
    assert_eq!(
        restore_handle.status().unwrap().state,
        WorkspaceOperationState::RetainedFreshWorkspace
    );
    fs::remove_dir_all(fresh.path()).unwrap(); // test's staged copy only
}

#[test]
fn in_flight_cancel_before_head_then_exact_retry() {
    let server = Server::start_parallel();
    let local = Local::new();
    let remote = remote_session(&server);
    let mut upload = local.upload(remote.clone(), None);
    let handle = upload.handle();
    let id = handle.status().unwrap().operation_id;
    let candidate = upload.inventory().revision_id;
    server.state.lock().unwrap().hold_manifest_ack = true;
    let worker = thread::spawn(move || {
        let result = upload.execute(id, true);
        (upload, result)
    });
    let deadline = Instant::now() + Duration::from_secs(15);
    loop {
        if server.state.lock().unwrap().manifest_ack_waiting {
            break;
        }
        if Instant::now() > deadline {
            server.state.lock().unwrap().release_manifest_ack = true;
            let _ = worker.join();
            panic!("workspace manifest request did not reach loopback hold");
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert_eq!(
        handle.status().unwrap().phase,
        Some(WorkspaceTransferPhase::PublishManifest)
    );
    assert!(handle.cancel().unwrap());
    assert_eq!(
        handle.status().unwrap().state,
        WorkspaceOperationState::CancelRequested
    );
    server.state.lock().unwrap().release_manifest_ack = true;
    let (mut upload, result) = worker.join().unwrap();
    assert!(result.is_err());
    assert_eq!(
        handle.status().unwrap().state,
        WorkspaceOperationState::Cancelled
    );
    assert_eq!(
        server.state.lock().unwrap().successful_conditional_commits,
        0
    );
    assert!(remote
        .review_restore(local.id, None, true)
        .unwrap()
        .is_none());
    let published = upload.execute(id, true).unwrap();
    assert_eq!(published.snapshot.revision_id, candidate);
    assert_eq!(handle.status().unwrap().attempt, 2);
    assert_eq!(
        handle.status().unwrap().state,
        WorkspaceOperationState::Published
    );
}
#[test]
fn interrupted_commit_requires_reconciliation_and_retry_does_not_recapture() {
    let server = Server::start();
    let local = Local::new();
    let remote = remote_session(&server);
    let mut upload = local.upload(remote.clone(), None);
    let handle = upload.handle();
    let id = handle.status().unwrap().operation_id;
    let candidate = upload.inventory().revision_id;
    server
        .state
        .lock()
        .unwrap()
        .drop_workspace_head_before_commit = true;
    assert!(upload.execute(id, true).is_err());
    assert_eq!(
        handle.status().unwrap().state,
        WorkspaceOperationState::ReconciliationRequired
    );
    assert_eq!(
        handle.status().unwrap().failure,
        Some(WorkspaceOperationFailure::PublicationUnconfirmed)
    );
    assert!(!handle.cancel().unwrap());
    assert!(remote
        .review_restore(local.id, None, true)
        .unwrap()
        .is_none());
    {
        let mut s = server.state.lock().unwrap();
        s.drop_workspace_head_before_commit = false;
        s.drop_workspace_head_after_commit = true;
    }
    let published = upload.execute(id, true).unwrap();
    assert_eq!(published.snapshot.revision_id, candidate);
    assert_eq!(handle.status().unwrap().attempt, 2);
    assert_eq!(
        handle.status().unwrap().state,
        WorkspaceOperationState::Published
    );
    assert_eq!(
        server.state.lock().unwrap().successful_conditional_commits,
        1
    );
}
#[test]
fn invalid_identity_stale_generation_and_unapproved_selection_do_no_network() {
    let server = Server::start();
    let local = Local::new();
    let remote = remote_session(&server);
    let files = vec![RelativePath::new("data/result.txt").unwrap()];
    assert!(WorkspaceUploadOperation::prepare(
        remote.clone(),
        local.project.clone(),
        Uuid::new_v4(),
        local.generation,
        files.clone(),
        vec![],
        DEFAULT_WORKSPACE_CHUNK_SIZE,
        None,
        true
    )
    .is_err());
    assert!(WorkspaceUploadOperation::prepare(
        remote.clone(),
        local.project.clone(),
        local.id,
        local.generation,
        files.clone(),
        vec![],
        DEFAULT_WORKSPACE_CHUNK_SIZE,
        None,
        false
    )
    .is_err());
    assert!(WorkspaceUploadOperation::prepare(
        remote.clone(),
        local.project.clone(),
        local.id,
        local.generation,
        vec![RelativePath::new(".env").unwrap()],
        vec![],
        DEFAULT_WORKSPACE_CHUNK_SIZE,
        None,
        true
    )
    .is_err());
    let pin = WorkspaceSnapshotRef {
        workspace_id: Uuid::new_v4(),
        revision_id: Uuid::new_v4(),
        manifest_sha256: "0".repeat(64),
    };
    assert!(remote.review_restore(local.id, Some(pin), true).is_err());
    let mut upload = local.upload(remote, None);
    let h = upload.handle();
    let id = h.status().unwrap().operation_id;
    local
        .project
        .update_metadata(local.generation, "Changed", "New generation")
        .unwrap();
    assert!(upload.execute(id, true).is_err());
    assert_eq!(
        h.status().unwrap().state,
        WorkspaceOperationState::SourceReviewExpired
    );
    let s = server.state.lock().unwrap();
    assert!(s.files.is_empty() && s.gets.is_empty() && s.puts.is_empty());
    let err = WorkspaceRemoteSession::new(
        "https://account:DO_NOT_REVEAL@example.invalid",
        None,
        None,
        &ResolvedRoute::direct(),
    )
    .err()
    .unwrap();
    assert!(!err.to_string().contains("DO_NOT_REVEAL"));
}

#[test]
fn dropped_driver_never_leaves_running_status_and_keeps_reconciliation_identity() {
    let server = Server::start();
    let local = Local::new();
    let remote = remote_session(&server);
    let pending = local.upload(remote.clone(), None);
    let h = pending.handle();
    let revision = pending.inventory().revision_id;
    assert_eq!(h.status().unwrap().revision_id, revision);
    drop(pending);
    assert_eq!(
        h.status().unwrap().state,
        WorkspaceOperationState::Abandoned
    );
    assert_eq!(
        h.status().unwrap().failure,
        Some(WorkspaceOperationFailure::OperationDropped)
    );
    assert!(server.state.lock().unwrap().gets.is_empty());
    let mut committing = local.upload(remote.clone(), None);
    let h = committing.handle();
    let revision = committing.inventory().revision_id;
    let id = h.status().unwrap().operation_id;
    server
        .state
        .lock()
        .unwrap()
        .drop_workspace_head_before_commit = true;
    assert!(committing.execute(id, true).is_err());
    drop(committing);
    assert_eq!(
        h.status().unwrap().state,
        WorkspaceOperationState::ReconciliationRequired
    );
    assert_eq!(h.status().unwrap().revision_id, revision);
    assert!(remote
        .review_restore(local.id, None, true)
        .unwrap()
        .is_none());
    // Previous authoritative HEAD remains absent, but the exact candidate
    // manifest exists; new process must deliberately rediscover/review.
    assert!(server
        .state
        .lock()
        .unwrap()
        .files
        .keys()
        .any(|p| p.contains(&revision.to_string()) && p.ends_with("/manifest.json")));
}
