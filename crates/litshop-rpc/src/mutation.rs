//! Explicit owner-reviewed single-unit metadata changes. The sole native
//! Library writer and its durable create/edit operation journals are reused.
//! Stdio is inherited privately; the owner token is connection-bound, not a
//! substitute for OS process ownership or future authenticated host transport.
use crate::{
    review_metadata_mutation::Operation,
    roots::{RootBinding, WriterProof},
    *,
};
use litshop_core::{
    Library, LibraryReader, Metadata, MetadataBatchEntryState, MetadataBatchOrigin,
    MetadataBatchRecord, MetadataChange, MetadataEditState, MetadataEditTerminal, UnitManifest,
};
use prost::Message;
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet, VecDeque},
    fs, io,
    path::Path,
};
use uuid::Uuid;

type Wire<T> = Result<T, RpcError>;
mod recovery;
const MAX_REVIEWS: usize = 16;
const MAX_EVENTS: usize = 128;
fn invalid() -> RpcError {
    RpcError::new(-32602, "Invalid metadata mutation parameters")
}
fn unauthorized() -> RpcError {
    RpcError::new(-32020, "Reviewed metadata writer unavailable or revoked")
}
fn stale() -> RpcError {
    RpcError::new(
        -32021,
        "Metadata changed or review expired; obtain a fresh review",
    )
}
fn conflict() -> RpcError {
    RpcError::new(
        -32022,
        "Operation ID or durable mutation disposition conflicts",
    )
}
fn unavailable() -> RpcError {
    RpcError::new(-32010, "Reviewed storage unavailable; inspect before retry")
}
fn uuid(v: &str) -> bool {
    Uuid::parse_str(v).is_ok_and(|u| u.to_string() == v)
}
fn digest(v: &[u8]) -> String {
    hex::encode(Sha256::digest(v))
}
fn hash_value(v: &str) -> bool {
    v.len() == 64
        && v.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}
pub(crate) fn manifest_digest(m: &UnitManifest) -> Wire<String> {
    serde_json::to_vec(m)
        .map(|bytes| digest(&bytes))
        .map_err(|_| unavailable())
}
fn optional(v: &Option<String>) -> Option<OptionalString> {
    v.as_ref().map(|s| OptionalString { value: s.clone() })
}
pub(crate) fn editable(m: &UnitManifest) -> EditableMetadata {
    EditableMetadata {
        title: m.title.clone(),
        creators: m.metadata.creators.clone(),
        tags: m.metadata.tags.clone(),
        collections: m.metadata.collections.clone(),
        doi: optional(&m.metadata.doi),
        date: optional(&m.metadata.date),
        publication: optional(&m.metadata.publication),
        item_type: optional(&m.metadata.item_type),
        url: optional(&m.metadata.url),
        abstract_text: optional(&m.metadata.abstract_text),
    }
}
fn validate(v: &EditableMetadata) -> Wire<()> {
    let printable = |s: &str, max: usize| s.len() <= max && !s.chars().any(char::is_control);
    if v.title.is_empty() || v.title.trim() != v.title || !printable(&v.title, 8192) {
        return Err(invalid());
    }
    for list in [&v.creators, &v.tags, &v.collections] {
        if list.len() > 128 {
            return Err(invalid());
        }
        let mut seen = BTreeSet::new();
        for s in list {
            if s.is_empty()
                || s.trim() != s
                || !printable(s, 4096)
                || !seen.insert(s.to_lowercase())
            {
                return Err(invalid());
            }
        }
    }
    for s in [&v.doi, &v.date, &v.publication, &v.item_type, &v.url] {
        if s.as_ref().is_some_and(|s| !printable(&s.value, 8192)) {
            return Err(invalid());
        }
    }
    if v.abstract_text.as_ref().is_some_and(|s| {
        s.value.len() > 64 * 1024
            || s.value
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
    }) {
        return Err(invalid());
    }
    // A preview echoes before and after; independently cap each editable view.
    if v.encoded_len() > MAX_FRAME_BYTES / 3 {
        return Err(invalid());
    }
    Ok(())
}
fn after_metadata(v: &EditableMetadata, old: Option<&Metadata>) -> Metadata {
    let val = |s: &Option<OptionalString>| s.as_ref().map(|x| x.value.clone());
    Metadata {
        creators: v.creators.clone(),
        tags: v.tags.clone(),
        collections: v.collections.clone(),
        doi: val(&v.doi),
        date: val(&v.date),
        publication: val(&v.publication),
        item_type: val(&v.item_type),
        url: val(&v.url),
        abstract_text: val(&v.abstract_text),
        extra: old.map(|m| m.extra.clone()).unwrap_or_default(),
    }
}
fn present(p: &Path) -> Wire<bool> {
    match fs::symlink_metadata(p) {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => {
            #[cfg(windows)]
            {
                use std::os::windows::fs::MetadataExt;
                if m.file_attributes() & 0x400 != 0 {
                    return Err(conflict());
                }
            }
            Ok(true)
        }
        Ok(_) => Err(conflict()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(_) => Err(unavailable()),
    }
}
fn summary(m: UnitManifest) -> ItemSummary {
    ItemSummary {
        id: m.id,
        title: m.title,
        revision: m.revision,
    }
}
fn operation_digest(operation_id: &str, operation: &Operation) -> String {
    // Protobuf generated encoding has stable field order and these messages
    // contain no maps. Scope token is excluded so a reconnect can inspect
    // the identical prior operation; exact before digest remains included.
    let bytes = ReviewMetadataMutation {
        owner_session: String::new(),
        operation_id: operation_id.into(),
        operation: Some(operation.clone()),
    }
    .encode_to_vec();
    let mut h = Sha256::new();
    h.update(b"litshop-metadata-rpc-v1\0");
    h.update(bytes);
    hex::encode(h.finalize())
}
#[derive(Clone)]
enum Plan {
    Create(MetadataBatchRecord),
    Edit {
        change: MetadataChange,
        core_digest: String,
    },
}
struct Pending {
    operation_id: String,
    review_sha256: String,
    plan: Plan,
}
pub(crate) struct Engine {
    library: Library,
    proof: WriterProof,
    owner_session: String,
    reviews: BTreeMap<String, Pending>,
    recovery_reviews: BTreeMap<String, recovery::PendingRecovery>,
    sequence: u64,
    events: VecDeque<CommittedEvent>,
}
impl Engine {
    pub(crate) fn open(root: &RootBinding) -> anyhow::Result<Self> {
        root.verify_write()?;
        let library = Library::open_metadata_ready(root.path())?;
        let proof = WriterProof::capture(root)?;
        Ok(Self {
            library,
            proof,
            owner_session: Uuid::new_v4().to_string(),
            reviews: BTreeMap::new(),
            recovery_reviews: BTreeMap::new(),
            sequence: 0,
            events: VecDeque::new(),
        })
    }
    pub(crate) fn owner(&self) -> &str {
        &self.owner_session
    }
    pub(crate) fn authorize(&self, owner: &str) -> Wire<()> {
        if owner != self.owner_session {
            return Err(unauthorized());
        }
        Ok(())
    }
    fn receipt(
        &self,
        op: &str,
        digest: &str,
        disposition: MutationDisposition,
        item: Option<ItemSummary>,
    ) -> MutationReceipt {
        MutationReceipt {
            operation_id: op.into(),
            disposition: disposition as i32,
            item,
            review_sha256: digest.into(),
        }
    }
    fn historical(&self, id: &str, rev: u64) -> Wire<ItemSummary> {
        self.library.verify_unit(id).map_err(|_| conflict())?;
        self.library
            .load_revision(id, rev)
            .map(summary)
            .map_err(|_| conflict())
    }
    fn prior_create(&self, id: &str, digest: &str) -> Wire<Option<MutationReceipt>> {
        if !present(&self.library.root().join("metadata-ingest").join(id))? {
            return Ok(None);
        }
        let status = self
            .library
            .inspect_metadata_batch(id)
            .map_err(|_| conflict())?;
        let origin = MetadataBatchOrigin {
            source_sha256: digest.into(),
            start_ordinal: 0,
        };
        if status.receipt.origin.as_ref() != Some(&origin)
            || status.receipt.entries.len() != 1
            || status.states.len() != 1
        {
            return Err(conflict());
        }
        let unit = &status.receipt.entries[0].unit_id;
        match status.states[0] {
            MetadataBatchEntryState::Conflict => Err(conflict()),
            MetadataBatchEntryState::Unpublished if !status.receipt.complete => Ok(None),
            MetadataBatchEntryState::Published => {
                let item = self.historical(unit, 1)?;
                let disposition = if status.receipt.complete {
                    MutationDisposition::AlreadyCommitted
                } else {
                    MutationDisposition::AuthorityProjectionPending
                };
                Ok(Some(self.receipt(id, digest, disposition, Some(item))))
            }
            _ => Err(conflict()),
        }
    }
    fn prior_edit(
        &self,
        id: &str,
        digest: &str,
        change: &MetadataChange,
    ) -> Wire<Option<(String, Option<MutationReceipt>)>> {
        let reader = LibraryReader::open(self.library.root()).map_err(|_| unavailable())?;
        if !reader
            .metadata_edit_batch_exists(id)
            .map_err(|_| conflict())?
        {
            return Ok(None);
        }
        let (s, changes) = reader
            .review_metadata_edit_batch(id)
            .map_err(|_| conflict())?;
        if changes.as_slice() != std::slice::from_ref(change) || s.entries.len() != 1 {
            return Err(conflict());
        }
        let disposition = match s.entries[0].state {
            MetadataEditState::Pending if s.terminal.is_none() => None,
            MetadataEditState::Committed => Some(MutationDisposition::AlreadyCommitted),
            MetadataEditState::ObservedExactAfter => Some(MutationDisposition::ObservedEquivalent),
            MetadataEditState::AuthorityCommittedProjectionPending => {
                Some(MutationDisposition::AuthorityProjectionPending)
            }
            _ => return Err(conflict()),
        };
        let prior = disposition
            .map(|d| {
                self.historical(&change.id, change.expected_revision + 1)
                    .map(|item| self.receipt(id, digest, d, Some(item)))
            })
            .transpose()?;
        Ok(Some((s.plan_sha256, prior)))
    }
    pub(crate) fn review(
        &mut self,
        root: &RootBinding,
        req: ReviewMetadataMutation,
    ) -> Wire<MutationReview> {
        self.authorize(&req.owner_session)?;
        self.proof.verify(root).map_err(|_| unavailable())?;
        if !uuid(&req.operation_id) {
            return Err(invalid());
        }
        let op = req.operation.ok_or_else(invalid)?;
        let id = req.operation_id;
        let d = operation_digest(&id, &op);
        let mut answer = MutationReview {
            operation_id: id.clone(),
            review_sha256: d.clone(),
            ..Default::default()
        };
        let plan = match op {
            Operation::Create(c) => {
                let v = c.after.ok_or_else(invalid)?;
                validate(&v)?;
                answer.after = Some(v.clone());
                if present(&self.library.root().join("metadata-edit-batches").join(&id))? {
                    return Err(conflict());
                }
                if let Some(prior) = self.prior_create(&id, &d)? {
                    answer.existing = Some(prior);
                    return Ok(answer);
                }
                if present(&self.library.root().join("metadata-ingest").join(&id))? {
                    return Err(RpcError::new(
                        -32024,
                        "Unresolved native operation requires explicit recovery review",
                    ));
                }
                Plan::Create(MetadataBatchRecord {
                    title: v.title.clone(),
                    metadata: after_metadata(&v, None),
                })
            }
            Operation::Edit(e) => {
                let after = e.after.ok_or_else(invalid)?;
                validate(&after)?;
                if !uuid(&e.item_id)
                    || e.expected_revision == 0
                    || e.expected_revision == u64::MAX
                    || !hash_value(&e.expected_manifest_sha256)
                {
                    return Err(invalid());
                }
                if present(&self.library.root().join("metadata-ingest").join(&id))? {
                    return Err(conflict());
                }
                self.library.verify_unit(&e.item_id).map_err(|_| stale())?;
                let before = self
                    .library
                    .load_revision(&e.item_id, e.expected_revision)
                    .map_err(|_| stale())?;
                if before.deleted || manifest_digest(&before)? != e.expected_manifest_sha256 {
                    return Err(stale());
                }
                // Do not create an approval token or preview for an immutable
                // published result, even when a native caller independently
                // knows its exact revision and digest. The Core mutation
                // boundary remains a separate final defense.
                if litshop_core::is_sealed_research_result(&before) {
                    return Err(RpcError::new(-32020,"Archived research result is immutable; publish a new result version"));
                }
                let bv = editable(&before);
                validate(&bv)?;
                let ch = MetadataChange {
                    id: before.id.clone(),
                    expected_revision: before.revision,
                    before_title: before.title.clone(),
                    after_title: after.title.clone(),
                    before: before.metadata.clone(),
                    after: after_metadata(&after, Some(&before.metadata)),
                };
                if ch.before == ch.after && ch.before_title == ch.after_title {
                    return Err(invalid());
                }
                answer.before = Some(bv);
                answer.after = Some(after);
                answer.item_id = e.item_id;
                answer.expected_revision = e.expected_revision;
                answer.expected_manifest_sha256 = e.expected_manifest_sha256;
                if let Some((core_digest, prior)) = self.prior_edit(&id, &d, &ch)? {
                    if let Some(prior) = prior {
                        answer.existing = Some(prior);
                        return Ok(answer);
                    }
                    // A durable but unresolved native operation needs the
                    // explicit recovery state review, not ordinary retry.
                    let _ = core_digest;
                    return Err(RpcError::new(
                        -32024,
                        "Unresolved native operation requires explicit recovery review",
                    ));
                } else {
                    let reader = LibraryReader::open(root.path()).map_err(|_| unavailable())?;
                    let plan = reader
                        .preview_metadata_edit_batch(&id, std::slice::from_ref(&ch))
                        .map_err(|_| stale())?;
                    Plan::Edit {
                        change: ch,
                        core_digest: plan.plan_sha256,
                    }
                }
            }
        };
        self.proof.verify(root).map_err(|_| unavailable())?;
        // Reject concurrent review tokens for the same operation ID. The
        // owner must cancel/dispose before refreshing an uncommitted plan.
        if self.reviews.len() + self.recovery_reviews.len() >= MAX_REVIEWS
            || self.reviews.values().any(|p| p.operation_id == id)
            || self
                .recovery_reviews
                .values()
                .any(|p| p.operation_id() == id)
        {
            return Err(RpcError::new(
                -32023,
                "Pending metadata review limit or duplicate operation",
            ));
        }
        let review_id = Uuid::new_v4().to_string();
        self.reviews.insert(
            review_id.clone(),
            Pending {
                operation_id: id,
                review_sha256: d,
                plan,
            },
        );
        answer.review_id = review_id;
        Ok(answer)
    }
    pub(crate) fn cancel(&mut self, req: CancelMutationReview) -> Wire<Empty> {
        self.authorize(&req.owner_session)?;
        if self.reviews.remove(&req.review_id).is_none()
            && self.recovery_reviews.remove(&req.review_id).is_none()
        {
            return Err(stale());
        }
        Ok(Empty {})
    }
    pub(crate) fn commit(
        &mut self,
        root: &RootBinding,
        req: CommitMetadataMutation,
    ) -> Wire<MutationReceipt> {
        self.authorize(&req.owner_session)?;
        // Consume exact once; a changed digest invalidates the token too.
        let p = self.reviews.remove(&req.review_id).ok_or_else(stale)?;
        if p.review_sha256 != req.review_sha256 {
            return Err(stale());
        }
        self.proof.verify(root).map_err(|_| unavailable())?;
        let id = &p.operation_id;
        let d = &p.review_sha256;
        let result = match p.plan {
            Plan::Create(record) => {
                if present(&root.path().join("metadata-edit-batches").join(id))? {
                    return Err(conflict());
                }
                if let Some(prior) = self.prior_create(id, d)? {
                    return Ok(prior);
                }
                if present(&root.path().join("metadata-ingest").join(id))? {
                    return Err(RpcError::new(
                        -32024,
                        "Unresolved native operation requires explicit recovery review",
                    ));
                }
                let origin = MetadataBatchOrigin {
                    source_sha256: d.clone(),
                    start_ordinal: 0,
                };
                let result = self
                    .library
                    .ingest_metadata_batch_with_origin(id, &[record], &origin);
                match result {
                    Ok(r) if r.complete && r.entries.len() == 1 => {
                        match self.historical(&r.entries[0].unit_id, 1) {
                            Ok(item) => {
                                self.receipt(id, d, MutationDisposition::Committed, Some(item))
                            }
                            Err(_) => self.receipt(id, d, MutationDisposition::InDoubt, None),
                        }
                    }
                    _ => self.receipt(id, d, MutationDisposition::InDoubt, None),
                }
            }
            Plan::Edit {
                change,
                core_digest,
            } => {
                if present(&root.path().join("metadata-ingest").join(id))? {
                    return Err(conflict());
                }
                if let Some((_, Some(prior))) = self.prior_edit(id, d, &change)? {
                    return Ok(prior);
                }
                // Current revision/metadata and physical initial manifest
                // revalidated by the native journal immediately before commit.
                let current = self.library.load(&change.id).map_err(|_| stale())?;
                if current.deleted
                    || current.revision != change.expected_revision
                    || current.title != change.before_title
                    || current.metadata != change.before
                {
                    return Err(stale());
                }
                if self.prior_edit(id, d, &change)?.is_some() {
                    return Err(RpcError::new(
                        -32024,
                        "Unresolved native operation requires explicit recovery review",
                    ));
                }
                self.library
                    .prepare_metadata_edit_batch_guarded(
                        id,
                        std::slice::from_ref(&change),
                        Some(&core_digest),
                        || self.proof.verify(root),
                    )
                    .map_err(|_| stale())?;
                let r = self.library.resume_metadata_edit_batch_guarded(
                    id,
                    &core_digest,
                    false,
                    |_| self.proof.verify(root),
                );
                match r {
                    Ok(s)
                        if s.entries.len() == 1
                            && s.entries[0].state == MetadataEditState::Committed
                            && s.terminal == Some(MetadataEditTerminal::Completed) =>
                    {
                        match self.historical(&change.id, change.expected_revision + 1) {
                            Ok(item) => {
                                self.receipt(id, d, MutationDisposition::Committed, Some(item))
                            }
                            Err(_) => self.receipt(id, d, MutationDisposition::InDoubt, None),
                        }
                    }
                    Ok(s)
                        if s.entries.len() == 1
                            && s.entries[0].state
                                == MetadataEditState::AuthorityCommittedProjectionPending =>
                    {
                        self.receipt(
                            id,
                            d,
                            MutationDisposition::AuthorityProjectionPending,
                            self.historical(&change.id, change.expected_revision + 1)
                                .ok(),
                        )
                    }
                    _ => self.receipt(id, d, MutationDisposition::InDoubt, None),
                }
            }
        };
        if self.proof.verify(root).is_err() {
            return Ok(self.receipt(id, d, MutationDisposition::InDoubt, None));
        }
        if result.disposition == MutationDisposition::Committed as i32 {
            if self.record_committed(&result).is_err() {
                return Ok(self.receipt(id, d, MutationDisposition::InDoubt, None));
            }
        }
        Ok(result)
    }
    fn record_committed(&mut self, receipt: &MutationReceipt) -> Wire<()> {
        if self.sequence == MAX_SAFE_ID {
            return Err(RpcError::new(
                -32025,
                "Event cursor exhausted; reconnect and reload",
            ));
        }
        self.sequence += 1;
        self.events.push_back(CommittedEvent {
            sequence: self.sequence,
            receipt: Some(receipt.clone()),
        });
        while self.events.len() > MAX_EVENTS {
            self.events.pop_front();
        }
        Ok(())
    }
    pub(crate) fn poll(&self, req: PollCommittedEvents) -> Wire<CommittedEvents> {
        self.authorize(&req.owner_session)?;
        if !(1..=MAX_PAGE).contains(&req.limit) {
            return Err(invalid());
        }
        let cursor = |seq| {
            Some(EventCursor {
                epoch: self.owner_session.clone(),
                sequence: seq,
            })
        };
        let reset = || CommittedEvents {
            cursor: cursor(self.sequence),
            reset_required: true,
            events: vec![],
        };
        let Some(after) = req.after else {
            return Ok(reset());
        };
        if after.epoch != self.owner_session
            || after.sequence > self.sequence
            || self
                .events
                .front()
                .is_some_and(|e| after.sequence.saturating_add(1) < e.sequence)
        {
            return Ok(reset());
        }
        let events = self
            .events
            .iter()
            .filter(|e| e.sequence > after.sequence)
            .take(req.limit as usize)
            .cloned()
            .collect::<Vec<_>>();
        Ok(CommittedEvents {
            cursor: cursor(events.last().map(|e| e.sequence).unwrap_or(after.sequence)),
            reset_required: false,
            events,
        })
    }
}
