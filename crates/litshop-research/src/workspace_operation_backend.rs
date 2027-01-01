//! Host-only storage port shared by research and independent chat tools.
//! A backend is created from an already-reviewed WorkspaceLease, not a
//! model-provided absolute path. Preparing a write is not permission to
//! commit: the caller must still obtain its exact, current owner decision.
//! Keep native receipts, range/page bounds and revocation in WorkspaceLease.
use super::{Invocation, Value, json};
use crate::study_workspace::{
    DeleteReview, DirectoryReview, MutationReceipt, RelativePath, RestoreReview,
    TransactionList, WorkspaceArtifactVerification, WorkspaceLease, WorkspaceList,
    WorkspaceRead, WriteExpectation, WriteReview,
};
use crate::workspace_cleanup::CleanupCandidate;
use anyhow::Result;
use uuid::Uuid;

/// Requests contain only typed relative paths and reviewed digest expectations.
/// No process execution, ambient filesystem handle, or scope creation here.
pub(super) enum MutationRequest {
    CreateDirectory { path: RelativePath },
    Write { path: RelativePath, expected: WriteExpectation, data: Vec<u8> },
    Delete { path: RelativePath, sha: String },
    Restore { receipt_id: Uuid, path: RelativePath, sha: String },
}

pub(super) trait PreparedWorkspaceMutation {
    fn receipt(&self) -> &MutationReceipt;
    fn bytes(&self) -> Option<&[u8]>;
    /// Only call after the scope-specific exact review authorizes this
    /// immutable preview. The backend must recheck its own lease and current
    /// guard at the mutation boundary; the prepared token is consumed.
    fn apply(self, current: &dyn Fn() -> bool) -> Result<MutationReceipt>;
}

pub(super) trait WorkspaceOperationBackend {
    type Prepared: PreparedWorkspaceMutation;
    fn list_after(&self, directory: Option<&RelativePath>, after: Option<&RelativePath>, limit: usize) -> Result<WorkspaceList>;
    fn read(&self, path: &RelativePath, offset: u64, max: usize) -> Result<WorkspaceRead>;
    fn inspect_cleanup(&self, path: &RelativePath, current: &dyn Fn()->bool) -> Result<CleanupCandidate>;
    fn verify_artifact(&self, receipt_id: Uuid, path: &RelativePath, sha: &str, expected_previous: Option<&str>, current: &dyn Fn()->bool) -> Result<WorkspaceArtifactVerification>;
    fn transactions_after(&self, after: Option<Uuid>, limit: usize) -> Result<TransactionList>;
    fn prepare(&self, request: MutationRequest) -> Result<Self::Prepared>;
}

/// The only selected production adapter. Scope identity and rights are
/// those of the same pinned WorkspaceLease used by the original handlers.
pub(super) struct NativeWorkspaceOperations<'a> {
    lease: &'a WorkspaceLease,
}
pub(super) fn workspace_operations(lease: &WorkspaceLease) -> NativeWorkspaceOperations<'_> {
    NativeWorkspaceOperations { lease }
}
enum NativeReview {
    CreateDirectory(DirectoryReview),
    Write(WriteReview),
    Delete(DeleteReview),
    Restore(RestoreReview),
}

/// The preview retains its exact originating lease, so the dispatcher cannot
/// commit a token from one study/chat against another workspace.
pub(super) struct NativePreparedMutation<'a> {
    lease: &'a WorkspaceLease,
    review: NativeReview,
}
impl PreparedWorkspaceMutation for NativePreparedMutation<'_> {
    fn receipt(&self) -> &MutationReceipt {
        match &self.review {
            NativeReview::CreateDirectory(r) => r.receipt(),
            NativeReview::Write(r) => r.receipt(),
            NativeReview::Delete(r) => r.receipt(),
            NativeReview::Restore(r) => r.receipt(),
        }
    }
    fn bytes(&self) -> Option<&[u8]> {
        match &self.review {
            NativeReview::Write(r) => Some(r.data()),
            _ => None,
        }
    }
    fn apply(self, current: &dyn Fn() -> bool) -> Result<MutationReceipt> {
        match self.review {
            NativeReview::CreateDirectory(r) => self.lease.apply_create_dir_guarded(r, true, current),
            NativeReview::Write(r) => self.lease.apply_write_guarded(r, true, current),
            NativeReview::Delete(r) => self.lease.apply_delete_guarded(r, true, current),
            NativeReview::Restore(r) => self.lease.apply_restore_guarded(r, true, current),
        }
    }
}
impl<'a> WorkspaceOperationBackend for NativeWorkspaceOperations<'a> {
    type Prepared = NativePreparedMutation<'a>;
    fn list_after(&self, directory: Option<&RelativePath>, after: Option<&RelativePath>, limit: usize) -> Result<WorkspaceList> {
        self.lease.list_after(directory, after, limit)
    }
    fn read(&self, path: &RelativePath, offset: u64, max: usize) -> Result<WorkspaceRead> {
        self.lease.read(path, offset, max)
    }
    fn inspect_cleanup(&self, path: &RelativePath, current: &dyn Fn()->bool) -> Result<CleanupCandidate> {
        crate::workspace_cleanup::inspect(self.lease, path, current)
    }
    fn verify_artifact(&self, receipt_id: Uuid, path: &RelativePath, sha: &str, expected_previous: Option<&str>, current: &dyn Fn()->bool) -> Result<WorkspaceArtifactVerification> {
        self.lease.verify_committed_artifact(receipt_id, path, sha, expected_previous, current)
    }
    fn transactions_after(&self, after: Option<Uuid>, limit: usize) -> Result<TransactionList> {
        self.lease.transactions_after(after, limit)
    }
    fn prepare(&self, request: MutationRequest) -> Result<Self::Prepared> {
        let review = match request {
            MutationRequest::CreateDirectory { path } => NativeReview::CreateDirectory(self.lease.review_create_dir(&path)?),
            MutationRequest::Write { path, expected, data } => NativeReview::Write(self.lease.review_write(&path, expected, data)?),
            MutationRequest::Delete { path, sha } => NativeReview::Delete(self.lease.review_delete(&path, &sha)?),
            MutationRequest::Restore { receipt_id, path, sha } => NativeReview::Restore(self.lease.review_restore(receipt_id, &path, &sha)?),
        };
        Ok(NativePreparedMutation { lease: self.lease, review })
    }
}

/// Shared projection and mutation preparation. Neither this dispatcher nor
/// the adapter can choose an owner decision, change a reviewed root or grant
/// a tool. Both existing callers remain responsible for their distinct
/// live session fences, exact review callbacks and commit locks.
pub(super) fn dispatch_operation<B: WorkspaceOperationBackend>(
    backend: &B,
    call: Invocation,
    value: &mut Value,
    cleanup_current: &dyn Fn() -> bool,
    verify_current: &dyn Fn() -> bool,
) -> Result<Option<B::Prepared>> {
    match call {
        Invocation::List {
            directory,
            after,
            limit,
        } => {
            let page = backend.list_after(directory.as_ref(), after.as_ref(), limit)?;
            let next = if page.truncated {
                page.entries.last().map(|e| e.path.clone())
            } else {
                None
            };
            value["entries"] = json!(page.entries);
            value["truncated"] = json!(page.truncated);
            value["skipped_unsafe"] = json!(page.skipped_unsafe.saturating_add(page.skipped_sensitive));
            value["next_after"] = json!(next);
        }
        Invocation::Read {
            path,
            offset,
            max,
            encoding,
        } => {
            let read = backend.read(&path, offset, max)?;
            let next = read
                .offset
                .checked_add(read.bytes.len() as u64)
                .filter(|n| *n < read.total_bytes && !read.bytes.is_empty());
            value["path"] = json!(read.path);
            value["offset"] = json!(read.offset);
            value["total_bytes"] = json!(read.total_bytes);
            value["sha256"] = json!(read.sha256);
            value["encoding"] = json!(encoding.name());
            value["data"] = json!(encoding.encode(read.bytes)?);
            value["next_offset"] = json!(next);
        }
        Invocation::InspectCleanup{path}=>{
            let candidate=backend.inspect_cleanup(&path, cleanup_current)?;
            value["path"]=json!(candidate.path);
            value["size"]=json!(candidate.size);
            value["sha256"]=json!(candidate.sha256);
            value["disposable_proven"]=json!(false);
            // Existing reviewed delete retains original bytes in
            // transaction history. A move cannot claim freed storage.
            value["frees_disk_space"]=json!(false);
        }
        Invocation::VerifyArtifact{receipt_id,path,sha,expected_previous}=>{
            let proof=backend.verify_artifact(receipt_id,&path,&sha,expected_previous.as_deref(),verify_current)?;
            // The internally scoped low-level proof already checks the
            // exact intent/commit markers, current bytes and retained
            // replacement bytes. Return only explicit digest metadata.
            value["receipt_id"]=json!(proof.receipt.id);
            value["kind"]=json!(proof.receipt.kind);
            value["path"]=json!(proof.receipt.target);
            value["committed_receipt_verified"]=json!(true);
            value["current_sha256"]=json!(proof.receipt.after_sha256);
            value["current_bytes"]=json!(proof.current_bytes);
            value["current_digest_verified"]=json!(true);
            value["previous_sha256"]=json!(proof.receipt.before_sha256);
            value["previous_bytes"]=json!(proof.previous_bytes);
            value["previous_digest_verified"]=json!(proof.previous_bytes.is_some());
            value["restore_lineage_verified"]=json!(false);
            value["execution_verified"]=json!(false);
            value["scientific_validity_verified"]=json!(false);
        }
        Invocation::Transactions { after, limit } => {
            let page = backend.transactions_after(after, limit)?;
            let next = if page.truncated {
                page.entries.last().map(|e| e.receipt.id)
            } else {
                None
            };
            value["entries"] = json!(page.entries);
            value["truncated"] = json!(page.truncated);
            value["skipped_invalid"] = json!(page.skipped_invalid);
            value["next_after"] = json!(next);
        }
        Invocation::CreateDirectory { path } => return backend.prepare(MutationRequest::CreateDirectory { path }).map(Some),
        Invocation::Write { path, expected, data } => return backend.prepare(MutationRequest::Write { path, expected, data }).map(Some),
        Invocation::Delete { path, sha } => return backend.prepare(MutationRequest::Delete { path, sha }).map(Some),
        Invocation::Restore { receipt_id, path, sha } => return backend.prepare(MutationRequest::Restore { receipt_id, path, sha }).map(Some),
    }
    Ok(None)
}
