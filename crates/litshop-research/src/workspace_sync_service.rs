//! Owner-side workspace sync application service. No Agent tool, UI timer,
//! background scheduler, automatic remote discovery, or persistent secrets.
//! Drivers run the blocking operation on their own worker, query the handle,
//! and request cooperative cancellation. Every network attempt requires a
//! fresh explicit confirmation of the same immutable operation ID.
use crate::{
    study_project::StudyProject,
    study_workspace::{RelativePath, WorkspaceRights},
    workspace_sync::prepare_workspace_snapshot_with_links,
};
use anyhow::{anyhow, ensure, Context, Result};
use litshop_network::ResolvedRoute;
use litshop_sync::{
    workspace_webdav::{
        PreparedWorkspaceSnapshot, StagedWorkspaceRestore, WorkspacePublication,
        WorkspaceSnapshotManifest, WorkspaceSnapshotRef, WorkspaceTransferPhase,
    },
    DavClient,
};
use std::{
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use url::Url;
use uuid::Uuid;

/// Deliberately neither Debug nor Serialize. The exact endpoint and effective
/// route are owner-visible only; passwords/usernames are never in the review,
/// operation status, error strings, manifest or result receipt.
pub struct WorkspaceRemoteReview {
    endpoint: String,
    route: String,
    authenticated: bool,
}
impl WorkspaceRemoteReview {
    pub fn endpoint(&self) -> &str {
        &self.endpoint
    }
    pub fn route_summary(&self) -> &str {
        &self.route
    }
    pub fn authenticated(&self) -> bool {
        self.authenticated
    }
}
/// The client is bound to its immutable reviewed endpoint, credentials and
/// route. Constructing it does not connect or probe. Changing any of them
/// requires constructing a new session and an independent owner review.
pub struct WorkspaceRemoteSession {
    client: DavClient,
    review: WorkspaceRemoteReview,
}
impl WorkspaceRemoteSession {
    pub fn new(
        endpoint: &str,
        username: Option<&str>,
        password: Option<&str>,
        route: &ResolvedRoute,
    ) -> Result<Arc<Self>> {
        // Parse generically and return a safe error: a third-party URL or
        // reqwest error may contain private path/user information.
        let authority = endpoint
            .split_once("://")
            .map(|(_, s)| s.split(['/', '?', '#']).next().unwrap_or(""))
            .unwrap_or("");
        ensure!(
            !authority.contains('@'),
            "Workspace WebDAV URL must not contain account credentials"
        );
        let safe = Url::parse(endpoint).map_err(|_| anyhow!("Invalid workspace WebDAV URL"))?;
        ensure!(
            safe.query().is_none()
                && safe.fragment().is_none()
                && safe.username().is_empty()
                && safe.password().is_none(),
            "Invalid workspace WebDAV endpoint"
        );
        let client=DavClient::for_workspace(safe.as_str(),username,password,route)
            .map_err(|_|anyhow!("Invalid workspace WebDAV endpoint, authentication fields, or reviewed proxy route"))?;
        Ok(Arc::new(Self {
            client,
            review: WorkspaceRemoteReview {
                endpoint: safe.to_string(),
                route: route.summary(),
                authenticated: username.is_some(),
            },
        }))
    }
    pub fn review(&self) -> &WorkspaceRemoteReview {
        &self.review
    }

    /// Exact workspace discovery (no global enumeration). Absence is distinct
    /// from an unavailable/corrupt remote. Requires explicit read approval.
    /// The caller can use an approved archived pin instead of current HEAD.
    pub fn review_restore(
        self: &Arc<Self>,
        workspace_id: Uuid,
        pin: Option<WorkspaceSnapshotRef>,
        approved_read: bool,
    ) -> Result<Option<WorkspaceRestoreOperation>> {
        ensure!(
            approved_read,
            "Workspace remote metadata read approval required"
        );
        ensure!(!workspace_id.is_nil(), "Invalid workspace UUID");
        let pin = match pin {
            Some(pin) => {
                pin.validate()?;
                ensure!(
                    pin.workspace_id == workspace_id,
                    "Workspace snapshot belongs to a different workspace"
                );
                pin
            }
            None => match self.client.workspace_snapshot_head(workspace_id) {
                Ok(Some(pin)) => pin,
                Ok(None) => return Ok(None),
                Err(_) => {
                    return Err(anyhow!(
                        "Workspace remote HEAD unavailable or invalid; absence not established"
                    ))
                }
            },
        };
        let manifest = self.client.workspace_snapshot_manifest(&pin).map_err(|_| {
            anyhow!("Workspace snapshot manifest unavailable or invalid; no restore started")
        })?;
        Ok(Some(WorkspaceRestoreOperation {
            remote: self.clone(),
            control: WorkspaceOperationHandle::new(workspace_id, pin.revision_id),
            pin,
            manifest,
            stage: None,
        }))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceOperationState {
    AwaitingApproval,
    Running,
    CancelRequested,
    Cancelled,
    RetryableFailure,
    ReconciliationRequired,
    SourceReviewExpired,
    Abandoned,
    Published,
    AwaitingBindingReview,
    RetainingFreshWorkspace,
    RetainedFreshWorkspace,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorkspaceOperationFailure {
    CancelledBeforeCommit,
    SourceReviewExpired,
    RemoteOrIntegrityFailure,
    PublicationUnconfirmed,
    StageRetentionFailure,
    OperationDropped,
}
/// Safe polling DTO: no absolute paths, endpoints, credentials, remote error
/// bodies or authority. Only an explicitly obtained handle can cancel.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceOperationStatus {
    pub operation_id: Uuid,
    pub workspace_id: Uuid,
    pub revision_id: Uuid,
    pub attempt: u32,
    pub state: WorkspaceOperationState,
    pub phase: Option<WorkspaceTransferPhase>,
    pub failure: Option<WorkspaceOperationFailure>,
    pub snapshot: Option<WorkspaceSnapshotRef>,
}
#[derive(Debug)]
struct Control {
    status: WorkspaceOperationStatus,
    cancelled: bool,
    head_commit_possible: bool,
}
#[derive(Clone)]
pub struct WorkspaceOperationHandle(Arc<Mutex<Control>>);
impl WorkspaceOperationHandle {
    fn new(workspace_id: Uuid, revision_id: Uuid) -> Self {
        Self(Arc::new(Mutex::new(Control {
            status: WorkspaceOperationStatus {
                operation_id: Uuid::new_v4(),
                workspace_id,
                revision_id,
                attempt: 0,
                state: WorkspaceOperationState::AwaitingApproval,
                phase: None,
                failure: None,
                snapshot: None,
            },
            cancelled: false,
            head_commit_possible: false,
        })))
    }
    pub fn status(&self) -> Result<WorkspaceOperationStatus> {
        Ok(self
            .0
            .lock()
            .map_err(|_| anyhow!("Workspace operation state unavailable"))?
            .status
            .clone())
    }
    /// Cooperative cancellation. An HTTP request already in flight may
    /// complete. A possibly committed HEAD is never labelled rolled back.
    pub fn cancel(&self) -> Result<bool> {
        let mut c = self
            .0
            .lock()
            .map_err(|_| anyhow!("Workspace operation state unavailable"))?;
        match c.status.state {
            WorkspaceOperationState::Running | WorkspaceOperationState::CancelRequested => {
                c.cancelled = true;
                c.status.state = WorkspaceOperationState::CancelRequested;
                Ok(true)
            }
            WorkspaceOperationState::AwaitingApproval
            | WorkspaceOperationState::AwaitingBindingReview => {
                c.cancelled = true;
                c.status.state = WorkspaceOperationState::Cancelled;
                c.status.failure = Some(WorkspaceOperationFailure::CancelledBeforeCommit);
                c.status.snapshot = None;
                Ok(true)
            }
            _ => Ok(false),
        }
    }
    fn begin(&self, reviewed_id: Uuid, approved: bool) -> Result<()> {
        ensure!(
            approved,
            "Explicit workspace network attempt approval required"
        );
        let mut c = self
            .0
            .lock()
            .map_err(|_| anyhow!("Workspace operation state unavailable"))?;
        ensure!(
            reviewed_id == c.status.operation_id,
            "Workspace operation review differs"
        );
        ensure!(
            matches!(
                c.status.state,
                WorkspaceOperationState::AwaitingApproval
                    | WorkspaceOperationState::Cancelled
                    | WorkspaceOperationState::RetryableFailure
                    | WorkspaceOperationState::ReconciliationRequired
            ),
            "Workspace operation is not awaiting an attempt"
        );
        c.status.attempt = c
            .status
            .attempt
            .checked_add(1)
            .ok_or_else(|| anyhow!("Workspace attempt limit exceeded"))?;
        c.status.state = WorkspaceOperationState::Running;
        c.status.phase = None;
        c.status.failure = None;
        c.status.snapshot = None;
        c.cancelled = false;
        Ok(())
    }
    fn check(&self, phase: WorkspaceTransferPhase) -> Result<()> {
        let mut c = self
            .0
            .lock()
            .map_err(|_| anyhow!("Workspace operation state unavailable"))?;
        // Observing the exact candidate HEAD during retry means an earlier
        // attempt may have committed, even if the readback is cancelled.
        if phase == WorkspaceTransferPhase::ConfirmPublished {
            c.head_commit_possible = true;
        }
        ensure!(!c.cancelled, "Workspace transfer cancellation requested");
        c.status.phase = Some(phase);
        if phase == WorkspaceTransferPhase::CommitHead {
            c.head_commit_possible = true;
        }
        Ok(())
    }
    fn fail(&self, source_expired: bool) -> Result<()> {
        let mut c = self
            .0
            .lock()
            .map_err(|_| anyhow!("Workspace operation state unavailable"))?;
        let (state, failure) = if c.head_commit_possible {
            (
                WorkspaceOperationState::ReconciliationRequired,
                WorkspaceOperationFailure::PublicationUnconfirmed,
            )
        } else if source_expired {
            (
                WorkspaceOperationState::SourceReviewExpired,
                WorkspaceOperationFailure::SourceReviewExpired,
            )
        } else if c.cancelled {
            (
                WorkspaceOperationState::Cancelled,
                WorkspaceOperationFailure::CancelledBeforeCommit,
            )
        } else {
            (
                WorkspaceOperationState::RetryableFailure,
                WorkspaceOperationFailure::RemoteOrIntegrityFailure,
            )
        };
        c.status.state = state;
        c.status.failure = Some(failure);
        Ok(())
    }
    fn published(&self, pin: WorkspaceSnapshotRef) -> Result<()> {
        let mut c = self
            .0
            .lock()
            .map_err(|_| anyhow!("Workspace operation state unavailable"))?;
        c.status.state = WorkspaceOperationState::Published;
        c.status.snapshot = Some(pin);
        c.status.failure = None;
        Ok(())
    }
    fn staged(&self, pin: WorkspaceSnapshotRef) -> Result<bool> {
        let mut c = self
            .0
            .lock()
            .map_err(|_| anyhow!("Workspace operation state unavailable"))?;
        if c.cancelled {
            c.status.state = WorkspaceOperationState::Cancelled;
            c.status.failure = Some(WorkspaceOperationFailure::CancelledBeforeCommit);
            return Ok(false);
        }
        c.status.state = WorkspaceOperationState::AwaitingBindingReview;
        c.status.snapshot = Some(pin);
        c.status.failure = None;
        Ok(true)
    }
    fn begin_retention(&self, id: Uuid, approved: bool) -> Result<()> {
        let mut c = self
            .0
            .lock()
            .map_err(|_| anyhow!("Workspace operation state unavailable"))?;
        ensure!(
            approved
                && id == c.status.operation_id
                && c.status.state == WorkspaceOperationState::AwaitingBindingReview
                && !c.cancelled,
            "Explicit fresh workspace binding review required"
        );
        // Atomically fence cancellation before releasing the private stage.
        // Local verification may take time; do not claim a successful cancel
        // after the exact retention operation has started.
        c.status.state = WorkspaceOperationState::RetainingFreshWorkspace;
        Ok(())
    }
    fn abandon(&self) {
        if let Ok(mut c) = self.0.lock() {
            if matches!(
                c.status.state,
                WorkspaceOperationState::Published
                    | WorkspaceOperationState::RetainedFreshWorkspace
                    | WorkspaceOperationState::SourceReviewExpired
            ) {
                return;
            }
            if c.head_commit_possible {
                c.status.state = WorkspaceOperationState::ReconciliationRequired;
                c.status.failure = Some(WorkspaceOperationFailure::PublicationUnconfirmed);
            } else {
                c.status.state = WorkspaceOperationState::Abandoned;
                c.status.failure = Some(WorkspaceOperationFailure::OperationDropped);
                c.status.snapshot = None;
            }
        }
    }
    fn may_have_committed(&self) -> Result<bool> {
        Ok(self
            .0
            .lock()
            .map_err(|_| anyhow!("Workspace operation state unavailable"))?
            .head_commit_possible)
    }
    fn mark_retained(&self, retained: bool) -> Result<()> {
        let mut c = self
            .0
            .lock()
            .map_err(|_| anyhow!("Workspace operation state unavailable"))?;
        if retained {
            c.status.state = WorkspaceOperationState::RetainedFreshWorkspace;
            c.status.failure = None;
        } else {
            c.status.state = WorkspaceOperationState::RetryableFailure;
            c.status.failure = Some(WorkspaceOperationFailure::StageRetentionFailure);
        }
        Ok(())
    }
}

/// Owner-reviewed upload. Snapshot bytes cannot be changed by later source
/// edits or callers. The project revision and exact predecessor are pinned.
/// Local capture uses a newly approved confined lease of the *managed* project
/// workspace only; a provider-supplied path/lease cannot be substituted.
pub struct WorkspaceUploadOperation {
    remote: Arc<WorkspaceRemoteSession>,
    project: StudyProject,
    source_generation: u64,
    expected_parent: Option<WorkspaceSnapshotRef>,
    prepared: PreparedWorkspaceSnapshot,
    control: WorkspaceOperationHandle,
}
impl WorkspaceUploadOperation {
    pub fn prepare(
        remote: Arc<WorkspaceRemoteSession>,
        project: StudyProject,
        reviewed_workspace_id: Uuid,
        reviewed_generation: u64,
        files: Vec<RelativePath>,
        directories: Vec<RelativePath>,
        chunk_size: usize,
        expected_parent: Option<WorkspaceSnapshotRef>,
        approved_capture: bool,
    ) -> Result<Self> {
        Self::prepare_with_dependency_links(remote,project,reviewed_workspace_id,reviewed_generation,files,
            directories,Vec::new(),chunk_size,expected_parent,approved_capture)
    }
    pub fn prepare_with_dependency_links(
        remote:Arc<WorkspaceRemoteSession>,project:StudyProject,reviewed_workspace_id:Uuid,reviewed_generation:u64,
        files:Vec<RelativePath>,directories:Vec<RelativePath>,links:Vec<litshop_sync::workspace_webdav::WorkspaceDependencyLink>,
        chunk_size:usize,expected_parent:Option<WorkspaceSnapshotRef>,approved_capture:bool,
    )->Result<Self>{
        ensure!(
            approved_capture,
            "Explicit workspace local capture approval required"
        );
        let check = || {
            let state = project.snapshot()?;
            ensure!(
                state.id == reviewed_workspace_id.to_string()
                    && state.generation == reviewed_generation,
                "Workspace source review expired"
            );
            Ok::<_, anyhow::Error>(())
        };
        check()?;
        if let Some(parent) = &expected_parent {
            parent.validate()?;
            ensure!(
                parent.workspace_id == reviewed_workspace_id,
                "Workspace predecessor belongs to a different workspace"
            );
        }
        let lease = project
            .review_workspace()?
            .approve(true, WorkspaceRights::READ_ONLY)?;
        let prepared = prepare_workspace_snapshot_with_links(&lease,files,directories,links,chunk_size)?;
        drop(lease);
        check()?;
        ensure!(
            prepared.review().workspace_id == reviewed_workspace_id,
            "Captured workspace identity differs"
        );
        Ok(Self {
            remote,
            project,
            source_generation: reviewed_generation,
            expected_parent,
            control: WorkspaceOperationHandle::new(
                reviewed_workspace_id,
                prepared.review().revision_id,
            ),
            prepared,
        })
    }
    pub fn handle(&self) -> WorkspaceOperationHandle {
        self.control.clone()
    }
    pub fn remote_review(&self) -> &WorkspaceRemoteReview {
        self.remote.review()
    }
    pub fn inventory(&self) -> &WorkspaceSnapshotManifest {
        self.prepared.review()
    }
    pub fn source_generation(&self) -> u64 {
        self.source_generation
    }
    pub fn expected_parent(&self) -> Option<&WorkspaceSnapshotRef> {
        self.expected_parent.as_ref()
    }
    fn source_current(&self) -> bool {
        self.project.try_snapshot().is_ok_and(|s| {
            s.id == self.inventory().workspace_id.to_string()
                && s.generation == self.source_generation
        })
    }
    /// A worker calls this after each fresh explicit approval. Retry uses
    /// exactly the same prepared UUID, bytes, parent and endpoint, never
    /// silently adopts a newer remote or recaptures newer local source.
    pub fn execute(&mut self, reviewed_id: Uuid, approved: bool) -> Result<WorkspacePublication> {
        self.control.begin(reviewed_id, approved)?;
        if !self.control.may_have_committed()? && !self.source_current() {
            self.control.fail(true)?;
            return Err(anyhow!(
                "Workspace source review expired; no network request started"
            ));
        }
        let expired = std::sync::atomic::AtomicBool::new(false);
        let check = |phase| {
            // A retry may reconcile already-published immutable bytes even
            // after a source generation changed. It must not issue new writes.
            if matches!(
                phase,
                WorkspaceTransferPhase::PrepareRemote | WorkspaceTransferPhase::CommitHead
            ) && !self.source_current()
            {
                expired.store(true, std::sync::atomic::Ordering::Release);
                return Err(anyhow!("Workspace source review expired"));
            }
            self.control.check(phase)
        };
        let result = self.remote.client.publish_workspace_snapshot_guarded(
            &self.prepared,
            self.expected_parent.as_ref(),
            true,
            &check,
        );
        match result {
            Ok(published) => {
                self.control.published(published.snapshot.clone())?;
                Ok(published)
            }
            Err(_) => {
                self.control
                    .fail(expired.load(std::sync::atomic::Ordering::Acquire))?;
                Err(anyhow!("Workspace publication not confirmed; inspect operation status before exact retry"))
            }
        }
    }
}

/// A separately reviewed remote manifest. Download stages a completely new
/// private directory; no project or literature root is accepted as a target.
pub struct WorkspaceRestoreOperation {
    remote: Arc<WorkspaceRemoteSession>,
    pin: WorkspaceSnapshotRef,
    manifest: WorkspaceSnapshotManifest,
    control: WorkspaceOperationHandle,
    stage: Option<StagedWorkspaceRestore>,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FreshWorkspaceBindingReview {
    pub operation_id: Uuid,
    pub snapshot: WorkspaceSnapshotRef,
    pub inventory: WorkspaceSnapshotManifest,
    pub unresolved_links:Vec<String>,
}
/// This is a fresh verified candidate, not a project binding or a claim of
/// scientific reproduction. No credentials/path are serializable or Debug.
pub struct FreshWorkspaceCandidate {
    path: PathBuf,
    review: FreshWorkspaceBindingReview,
}
impl FreshWorkspaceCandidate {
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn review(&self) -> &FreshWorkspaceBindingReview {
        &self.review
    }
}
impl WorkspaceRestoreOperation {
    pub fn handle(&self) -> WorkspaceOperationHandle {
        self.control.clone()
    }
    pub fn remote_review(&self) -> &WorkspaceRemoteReview {
        self.remote.review()
    }
    pub fn snapshot(&self) -> &WorkspaceSnapshotRef {
        &self.pin
    }
    pub fn inventory(&self) -> &WorkspaceSnapshotManifest {
        &self.manifest
    }
    pub fn execute(
        &mut self,
        reviewed_id: Uuid,
        approved: bool,
    ) -> Result<FreshWorkspaceBindingReview> {
        self.control.begin(reviewed_id, approved)?;
        self.stage.take(); // a cancelled prior unpublished stage is disposable
        let result =
            self.remote
                .client
                .stage_workspace_restore_guarded(&self.pin, true, &|phase| {
                    self.control.check(phase)
                });
        match result {
            Ok(stage) if stage.manifest() == &self.manifest && stage.snapshot() == &self.pin => {
                if !self.control.staged(self.pin.clone())? {
                    return Err(anyhow!("Workspace restoration cancelled before acceptance"));
                }
                self.stage = Some(stage);
                self.binding_review()
            }
            _ => {
                self.control.fail(false)?;
                Err(anyhow!(
                    "Workspace restoration unavailable or invalid; no workspace changed"
                ))
            }
        }
    }
    pub fn binding_review(&self) -> Result<FreshWorkspaceBindingReview> {
        let status = self.control.status()?;
        ensure!(
            status.state == WorkspaceOperationState::AwaitingBindingReview && self.stage.is_some(),
            "No verified workspace candidate awaiting binding review"
        );
        Ok(FreshWorkspaceBindingReview {
            operation_id: status.operation_id,
            snapshot: self.pin.clone(),
            inventory: self.manifest.clone(),
            unresolved_links:self.stage.as_ref().context("Workspace stage unavailable")?.unresolved_links().to_vec(),
        })
    }
    /// Separately approved release of the new verified directory. Actual
    /// project attachment/migration needs another owner review by the caller.
    pub fn retain(
        &mut self,
        reviewed: &FreshWorkspaceBindingReview,
        approved: bool,
    ) -> Result<FreshWorkspaceCandidate> {
        ensure!(
            self.binding_review()? == *reviewed,
            "Fresh workspace review changed"
        );
        self.control
            .begin_retention(reviewed.operation_id, approved)?;
        let stage = self
            .stage
            .take()
            .ok_or_else(|| anyhow!("Workspace restore stage unavailable"))?;
        match stage.retain(true) {
            Ok(path) => {
                self.control.mark_retained(true)?;
                Ok(FreshWorkspaceCandidate {
                    path,
                    review: reviewed.clone(),
                })
            }
            Err(_) => {
                self.control.mark_retained(false)?;
                Err(anyhow!("Workspace restore stage failed final verification"))
            }
        }
    }
}

impl Drop for WorkspaceUploadOperation {
    fn drop(&mut self) {
        self.control.abandon();
    }
}
impl Drop for WorkspaceRestoreOperation {
    fn drop(&mut self) {
        self.control.abandon();
    }
}
