//! Native, self-contained literature units. SQLite is a disposable projection;
//! immutable revision manifests and files under units/<UUID> are authoritative.
use anyhow::{anyhow, bail, ensure, Context, Result};
use rusqlite::{params, Connection};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, BTreeSet},
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};
use uuid::Uuid;
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

mod adoption;
mod agent_source;
mod agent_pdf_original;
pub use agent_pdf_original::{AgentPdfOriginalProof,AgentPdfOriginalStage,MAX_AGENT_PDF_ORIGINAL};
pub use agent_source::{AgentSourceLocator, AgentSourceSelection, AgentSourceSnapshot};
mod evidence_note;
pub use evidence_note::{EvidenceNoteReceipt, VerifiedSourceReceipt, EvidenceSourceCheck, EvidenceVerificationReport, RecordedAnnotationLocation};
pub mod editable_text;
mod attachment_resources;
mod attachment_ingest;
mod import_unit;
mod strict_lit_restore;
pub use strict_lit_restore::StrictLitRestore;
mod import_recovery;
pub use import_recovery::{ImportRecoveryReview,ImportRecoveryReceiptKind,ImportRecoveryItem,ImportRecoveryState,ImportRecoverySummary};
mod writer_lock;
use writer_lock::WriterLock;
pub use import_unit::{ImportUnitStage, PreparedImportUnit};
pub use attachment_ingest::{AttachmentIngestPlan, AttachmentIngestResult, MAX_DIRECT_ATTACHMENT_BYTES, MAX_STAGED_ATTACHMENT_BYTES, original_attachment_media_type};
pub use attachment_resources::{AttachmentResource, AttachmentRange, MAX_ATTACHMENT_RESOURCE_RANGE, MAX_ATTACHMENT_RESOURCE_SOURCE};
mod library_location;
pub use library_location::{default_library_root,library_location_config_path,read_library_location_config,read_library_location_config_at,preferred_library_root_at,LibraryLocationConfig,LibraryLocationProfile,MAX_LIBRARY_LOCATIONS};
mod backup;
mod library_transfer;
pub use library_transfer::{LibraryTransferMode, LibraryTransferReview, LibraryTransferApplied, NestedLibraryTarget, export_existing_library_snapshot, validate_existing_library_root, normalize_library_location};
pub use adoption::{AdoptMergedPreview, AdoptMergedResult};
pub mod identifier;
mod index;
mod maintenance;
mod metadata_ingest;
mod metadata_edit_batch;
pub use metadata_edit_batch::{MetadataEditState, MetadataEditTerminal, MetadataEditEntryStatus, MetadataEditBatchStatus, METADATA_EDIT_BATCH_MAX};
#[cfg(test)]
mod durable_resource_tests;
pub use metadata_ingest::{new_metadata_batch_operation_id, MetadataBatchEntry, MetadataBatchEntryState, MetadataBatchOrigin, MetadataBatchReceipt, MetadataBatchRecord, MetadataBatchStatus, METADATA_BATCH_MAX_ITEMS, METADATA_BATCH_MAX_BYTES};
mod organization;
mod organization_merge;
pub use organization::{
    canonical_organization_snapshot, collection_id_from_membership, collection_membership_key,
    collection_path_hint, inspect_organization_control, organization_content_digest,
    CollectionDefinition, LibraryOrganization, OrganizationControlInfo,
    OrganizationControlMergeRequest, OrganizationMergeAudit, OrganizationSnapshot,
    SavedSearchDefinition, SourceSavedSearchReceipt, FeedArchiveCell,
    SourceFeedSubscriptionFields, SourceFeedSubscriptionReceipt,
};
pub use organization_merge::{
    preview_organization_merge, preview_organization_merge_with_choices,
    resolve_organization_merge, OrganizationConflict, OrganizationConflictKind,
    OrganizationMergeChoice, OrganizationMergePreview,
};
mod semantic_merge;
pub use semantic_merge::{
    inspect_unit_head, unit_inventory_digest, MergeBaseSide, MergeBranch, UnitConflict,
    UnitConflictKind, UnitMergeChoice, UnitMergePreview, UnitMergeResult,
};
pub mod ocr_corrections;
mod rich_notes;
pub mod reader_assistant;
mod reader_annotation_clear;
pub use reader_annotation_clear::{reader_annotation_scope_matches,ReaderAnnotationClearRequest,ReaderAnnotationClearReceipt};
pub mod literature_validation;
mod note_backlinks;
pub use note_backlinks::{BacklinkIndexReport,NoteLinkTarget, NoteBacklinkQuery, NoteBacklinkCursor, NoteBacklink, NoteBacklinkPage};
pub use ocr_corrections::OcrCorrectionRecord;
mod sparse;
pub use sparse::VerificationCacheReport;
mod unit_pack;
pub use backup::{
    verify_library_snapshot, LibraryRestoreReport, LibrarySnapshotCatalog, SnapshotUnit,
};
pub use index::{ResearchResultCandidateCursor,ResearchResultCandidates,MAX_RESEARCH_RESULT_CANDIDATES,CurrentManifestWitness,DesktopSortField,DesktopSortDirection,DesktopSort,DesktopCursor,DesktopItemRow,DesktopItemPage,TagFacetCursor,TagFacetPage,
    public_item_url,
    InitialProjectionProfile, IndexProfile, IndexRefresh, IndexStatus, ItemPage, DeletedItemPage, ListCursor, PageText, PdfIndexOptions, PdfIndexOcrOptions, PdfIndexCursor, PdfIndexProgress, PdfPageReceipt, PdfPageReceiptKind, SearchHit, SearchKind,
    SearchQuery, PlaintextIndexCursor, PlaintextIndexProgress, SemanticIndexCursor, SemanticIndexProgress, SemanticPosition, SourceCoverage, SourceCoverageKind, SourceCoverageState, SourceCoverageRange, SourceCoverageSummary,
};
pub use maintenance::{
    inspect_unit_directory, BatchMetadataReport, DuplicateGroup, FacetKind, FacetValue,
    MergePreview, MergeReport, MetadataChange, MetadataPatch, UnitDirectoryInfo,
};
pub use rich_notes::{NoteHistoryEntry, NoteResource, NoteResourceInput};
pub use unit_pack::{
    inspect_unit_pack_directory, inspect_unit_pack_head, inspect_unit_pack_logical_inventory,
    inspect_unit_pack_transport_inventory, unit_pack_inventory_digest, UNIT_HEAD_FILE,
    UNIT_META_FILE,
};

/// Reserved metadata carried by a complete portable research-result unit.
pub const RESEARCH_RESULT_MANIFEST_KEY:&str="litshop.research-result/v1";
pub const RESEARCH_RESULT_DIGEST_KEY:&str="litshop.research-result/sha256";
pub const RESEARCH_RESULT_ITEM_TYPE:&str="researchResult";
pub const MAX_RESEARCH_RESULT_MANIFEST_BYTES:usize=4*1024*1024;
fn has_research_result_marker(metadata:&Metadata)->bool{
    metadata.extra.contains_key(RESEARCH_RESULT_MANIFEST_KEY)||metadata.extra.contains_key(RESEARCH_RESULT_DIGEST_KEY)
}
pub fn is_sealed_research_result(m:&UnitManifest)->bool{has_research_result_marker(&m.metadata)}
fn validate_research_result_seal(m:&UnitManifest)->Result<()>{
    if !is_sealed_research_result(m){return Ok(());}
    let manifest=m.metadata.extra.get(RESEARCH_RESULT_MANIFEST_KEY).context("Research result manifest is missing")?;
    let digest=m.metadata.extra.get(RESEARCH_RESULT_DIGEST_KEY).context("Research result digest is missing")?;
    ensure!(manifest.len()<=MAX_RESEARCH_RESULT_MANIFEST_BYTES&&hex::encode(Sha256::digest(manifest.as_bytes()))==*digest,
        "Research result seal digest differs");
    let data:serde_json::Value=serde_json::from_str(manifest)?;
    ensure!(data["schema"].as_u64()==Some(1)&&data["unit_id"].as_str()==Some(m.id.as_str())&&data["unit_revision"].as_u64()==Some(m.revision)&&
        !m.deleted&&m.metadata.item_type.as_deref()==Some(RESEARCH_RESULT_ITEM_TYPE)&&m.merge_branches.is_empty(),
        "Research result seal does not match immutable unit revision");
    Ok(())
}
pub const FORMAT_VERSION: u32 = 1;
pub const UNIT_FORMAT_MAGIC: &str = "LIT-LITERATURE-UNIT";
const MAX_PACKAGE_BYTES: u64 = 128 * 1024 * 1024 * 1024;
/// New local HTML attachments and snapshot documents: 10240 MiB, separate
/// from ZIP64/unit history, model tool payloads and parser memory budgets.
pub const MAX_HTML_ATTACHMENT_BYTES: u64 = litshop_publication::MAX_HTML_SOURCE_BYTES;
const MAX_PACKAGE_ENTRIES: usize = 200_000;
const MAX_JSON_BYTES: u64 = 64 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
#[serde(default)]
pub struct Metadata {
    pub creators: Vec<String>,
    pub tags: Vec<String>,
    pub collections: Vec<String>,
    pub doi: Option<String>,
    pub date: Option<String>,
    pub publication: Option<String>,
    pub item_type: Option<String>,
    pub url: Option<String>,
    pub abstract_text: Option<String>,
    pub extra: BTreeMap<String, String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct StoredFile {
    pub relative_path: String,
    pub sha256: String,
    pub size: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Attachment {
    pub id: String,
    pub file_name: String,
    pub relative_path: String,
    pub sha256: String,
    pub size: u64,
    pub media_type: String,
    #[serde(default = "one")]
    pub version: u64,
    /// The files required for an offline HTML snapshot; includes the entry file.
    #[serde(default)]
    pub resources: Vec<StoredFile>,
}
fn one() -> u64 {
    1
}
impl Attachment {
    fn stored_file(&self) -> StoredFile {
        StoredFile {
            relative_path: self.relative_path.clone(),
            sha256: self.sha256.clone(),
            size: self.size,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Note {
    pub id: String,
    pub text: String,
    pub relative_path: String,
    pub sha256: String,
    pub size: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub document: Option<StoredFile>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub resources: Vec<NoteResource>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub evidence: Option<EvidenceNoteReceipt>,
    /// Dedicated, tightly bounded reader-assistant descriptor. Full messages
    /// remain in the immutable structured document, not the manifest.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reader_assistant: Option<reader_assistant::ReaderAssistantDescriptor>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AnnotationInput {
    pub attachment_id: String,
    #[serde(default)]
    pub kind: String,
    pub text: String,
    #[serde(default)]
    pub comment: String,
    #[serde(default)]
    pub page: Option<u32>,
    #[serde(default)]
    pub timestamp_ms: Option<u64>,
    #[serde(default)]
    pub anchor: serde_json::Value,
    #[serde(default)]
    pub color: Option<String>,
}
/// Exact authority-publication receipt for a PDF reader gesture. A failed
/// derived-index projection is not a failed annotation publication.
pub struct ReaderMarkupReceipt {
    pub annotation_id: String,
    pub manifest: UnitManifest,
    pub changed: bool,
    pub projection_warning: Option<anyhow::Error>,
}
impl ReaderMarkupReceipt {
    fn legacy_result(self) -> Result<String> {
        match self.projection_warning {
            Some(error) => Err(error),
            None => Ok(self.annotation_id),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Annotation {
    pub id: String,
    pub attachment_id: String,
    pub attachment_version: u64,
    pub kind: String,
    pub text: String,
    pub comment: String,
    pub page: Option<u32>,
    pub timestamp_ms: Option<u64>,
    pub anchor: serde_json::Value,
    pub color: Option<String>,
    pub relative_path: String,
    pub sha256: String,
    pub size: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Delta {
    pub id: String,
    pub attachment_id: String,
    pub attachment_version: u64,
    pub file_name: String,
    pub relative_path: String,
    pub sha256: String,
    pub size: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct UnitManifest {
    pub format_version: u32,
    pub id: String,
    pub title: String,
    pub revision: u64,
    pub parent_revision: Option<u64>,
    #[serde(default)]
    pub deleted: bool,
    #[serde(default)]
    pub metadata: Metadata,
    #[serde(default)]
    pub attachments: Vec<Attachment>,
    #[serde(default)]
    pub notes: Vec<Note>,
    #[serde(default)]
    pub annotations: Vec<Annotation>,
    #[serde(default)]
    pub deltas: Vec<Delta>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub merge_branches: Vec<MergeBranch>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ocr_corrections: Vec<OcrCorrectionRecord>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ItemSummary {
    pub id: String,
    pub title: String,
    pub revision: u64,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct UnitHeader {
    format: String,
    format_version: u32,
    id: String,
}

/// Concurrent read-only view of finalized unit manifests. Does not open SQLite,
/// acquire the exclusive writer lock, or create files.
pub struct LibraryReader {
    root: PathBuf,
}
impl LibraryReader {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        let root = fs::canonicalize(path.as_ref())?;
        checked_dir(&root.join("units"))?;
        Ok(Self { root })
    }
    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn load(&self, id: &str) -> Result<UnitManifest> {
        let state = index::reader_db(&self.root)
            .and_then(|db| index::projection_state(&db, id).ok().flatten());
        index::load_current(&self.root, id, state)
    }
    pub fn list(&self) -> Result<Vec<ItemSummary>> {
        self.search("")
    }
    pub fn validation_status(&self,id:&str)->Result<Option<literature_validation::ValidationStatus>>{literature_validation::current_status(&self.root,id)}
    pub fn search(&self, query: &str) -> Result<Vec<ItemSummary>> {
        if let Some(db) = index::reader_db(&self.root) {
            return index::search_items(&db, query);
        }
        let mut db = index::open_db(Path::new(":memory:"))?;
        index::refresh_memory(&mut db, &self.root)?;
        index::search_items(&db, query)
    }
}
pub struct Library {
    // Stop the bounded local worker before releasing the writer/root handles.
    validation_worker:Option<literature_validation::ValidationWorker>,
    root: PathBuf,
    // Declaration order is teardown order: the SQLite connection MUST
    // close before releasing the lifetime writer lock.
    db: Connection,
    _writer_lock: WriterLock,
    warnings: Vec<String>,
    last_refresh: IndexRefresh,
    // True only inside the narrow, Core-owned import stage wrapper. Its
    // authority is disposable and never directly opened as a public library.
    private_import_stage: bool,
}
impl Library {
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_mode(path.as_ref(), false)
    }
    /// First actionable startup: project only metadata/facets of missing units.
    /// Call complete_index_step in bounded batches; until then full-text results are incomplete.
    pub fn open_metadata_ready(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_mode(path.as_ref(), true)
    }
    fn open_mode(path: &Path, metadata_only: bool) -> Result<Self> {
        fs::create_dir_all(path)?;
        let root = fs::canonicalize(path)?;
        fs::create_dir_all(root.join("units"))?;
        fs::create_dir_all(root.join("staging"))?;
        checked_dir(&root.join("units"))?;
        checked_dir(&root.join("staging"))?;
        let lock = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(root.join(".writer.lock"))?;
        let lock = WriterLock::try_acquire(lock)
            .context("Library is already in use by another writer")?;
        let imports = import_recovery::recover_pending(&root)?;
        let migrated = unit_pack::recover_migrations(&root)?;
        let recovered = adoption::recover_pending(&root)?;
        let dbpath = root.join("library.sqlite");
        let mut db = open_index_recover(&dbpath)?;
        if !recovered.is_empty() || !migrated.is_empty() || !imports.affected.is_empty() {
            let ids = recovered
                .iter()
                .map(|r| r.unit_id.clone())
                .chain(migrated.into_iter())
                .chain(imports.affected.iter().cloned())
                .collect::<Vec<_>>();
            if let Err(e) = index::invalidate_units(&db, &ids) {
                if !index::is_corruption(&e) {
                    return Err(e);
                }
                drop(db);
                preserve_index(&dbpath)?;
                db = index::open_db(&dbpath)?;
                index::invalidate_units(&db, &ids)?;
            }
        }
        let mut lib = Self {
            validation_worker:None,
            root,
            db,
            _writer_lock: lock,
            warnings: Vec::new(),
            last_refresh: IndexRefresh::default(),
            private_import_stage: false,
        };
        if let Err(e) = lib.open_index_refresh(metadata_only) {
            if !index::is_corruption(&e) {
                return Err(e);
            }
            // Drop SQLite handles before moving the damaged derived database (Windows).
            lib.db = Connection::open_in_memory()?;
            preserve_index(&dbpath)?;
            lib.db = index::open_db(&dbpath)?;
            lib.open_index_refresh(metadata_only)?;
        }
        adoption::finish_pending(&lib.root, &recovered)?;
        lib.last_refresh.warnings.extend(imports.warnings.iter()
            .filter(|warning|!import_recovery::is_nonblocking_notice(warning)).cloned());
        lib.last_refresh.warnings.sort();
        lib.last_refresh.warnings.dedup();
        lib.warnings.extend(imports.warnings);
        lib.warnings.sort();
        lib.warnings.dedup();
        for recovery in &recovered {
            if !recovery.adopted {
                lib.warnings.push(format!("canonical adoption for {} rolled back; staged evidence preserved in recovery/rolled-back",recovery.unit_id));
            }
        }
        lib.validation_worker=literature_validation::ValidationWorker::start(lib.root.clone());
        Ok(lib)
    }

    pub fn validation_worker_state(&self)->literature_validation::ValidationWorkerState{
        self.validation_worker.as_ref().map_or(literature_validation::ValidationWorkerState::Unavailable,|w|w.state())
    }
    pub fn validation_status(&self,id:&str)->Result<Option<literature_validation::ValidationStatus>>{literature_validation::current_status(&self.root,id)}
    /// Request a durable pause/resume for the single library validator. Wait
    /// for the returned acknowledgment on a background lane, not the writer.
    pub fn request_validation_pause(&self,paused:bool)->Result<std::sync::mpsc::Receiver<Result<()>>>{
        self.validation_worker.as_ref().context("Validation worker unavailable")?.request_pause(paused)
    }
    fn notify_validation(&self,m:&UnitManifest){if !m.deleted&&!self.private_import_stage{if let Some(w)=&self.validation_worker{w.notice(&m.id,m.revision);}}}

    pub fn root(&self) -> &Path {
        &self.root
    }
    pub fn warnings(&self) -> &[String] {
        &self.warnings
    }
    pub fn last_index_refresh(&self) -> &IndexRefresh {
        &self.last_refresh
    }
    pub fn unit_path(&self, id: &str) -> Result<PathBuf> {
        validate_id(id)?;
        import_recovery::guard_unit(&self.root,id)?;
        let p = self.root.join("units").join(id);
        checked_dir(&p)?;
        Ok(p)
    }

    pub fn create(&mut self, title: &str) -> Result<String> {
        self.create_with_metadata(title, Metadata::default())
    }
    pub fn create_with_metadata(&mut self, title: &str, metadata: Metadata) -> Result<String> {
        self.create_with_metadata_and_id(title, metadata, &Uuid::new_v4().to_string())
    }

    /// Create a new, never-before-existing canonical unit identity. Intended
    /// for a caller that already durably assigned an operation identity before
    /// publication (e.g. an authenticated browser capture retry). It uses the
    /// same immutable stage publication and exclusive library writer lock as
    /// ordinary creation; it never edits, adopts or resurrects existing units.
    pub fn create_with_metadata_and_id(
        &mut self,
        title: &str,
        metadata: Metadata,
        id: &str,
    ) -> Result<String> {
        self.create_with_metadata_and_id_checked(title, metadata, id, &|| Ok(()))
    }

    /// Import-only cooperative pre-publication checkpoint. The ordinary
    /// metadata-only revision history is preserved; a cancellation before
    /// authority rename publishes nothing, while a committed unit finishes
    /// its projection.
    pub fn create_import_metadata_checked(
        &mut self, title: &str, metadata: Metadata, check: &dyn Fn() -> Result<()>,
    ) -> Result<String> {
        self.create_with_metadata_and_id_checked(title, metadata, &Uuid::new_v4().to_string(), check)
    }

    fn create_with_metadata_and_id_checked(
        &mut self, title: &str, metadata: Metadata, id: &str, check: &dyn Fn() -> Result<()>,
    ) -> Result<String> {
        check()?;
        validate_id(id)?;
        let id = id.to_owned();
        import_recovery::guard_unit(&self.root,&id)?;
        let target = self.root.join("units").join(&id);
        let ensure_absent = || -> Result<()> {
            match fs::symlink_metadata(&target) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                Ok(_) => bail!("native unit identity already exists"),
                Err(e) => Err(e.into()),
            }
        };
        ensure_absent()?;
        ensure!(!title.trim().is_empty(), "title cannot be empty");
        ensure!(
            !metadata.extra.keys().any(|k| k.starts_with("lit.merge/"))&&!has_research_result_marker(&metadata),
            "reserved metadata keys"
        );
        let stage = Stage::new(&self.root)?;
        unit_pack::initialize(&stage.path)?;
        let header = UnitHeader {
            format: UNIT_FORMAT_MAGIC.into(),
            format_version: FORMAT_VERSION,
            id: id.clone(),
        };
        let mut raw = serde_json::to_vec_pretty(&header)?;
        raw.push(b'\n');
        store_bytes(&stage.path, "unit.json", &raw)?;
        for subdir in ["attachments", "notes", "annotations", "changes"] {
            fs::create_dir_all(stage.path.join(subdir))?;
        }
        let m = UnitManifest {
            format_version: FORMAT_VERSION,
            id: id.clone(),
            title: title.trim().to_owned(),
            revision: 1,
            parent_revision: None,
            deleted: false,
            metadata,
            attachments: Vec::new(),
            notes: Vec::new(),
            annotations: Vec::new(),
            deltas: Vec::new(),
            merge_branches: Vec::new(),
            ocr_corrections: Vec::new(),
        };
        publish_revision(&stage.path, &m)?;
        sync_tree_directories(&stage.path)?;
        // Recheck the exact authority path under the writer lock before the
        // immutable directory rename. A symlink/dangling link or tombstone
        // is an existing identity, never a new local unit.
        ensure_absent()?;
        check()?;
        self.begin_mutation()?;
        self.check_import_commit_guard(check)?;
        fs::rename(&stage.path, &target)?;
        sync_dir(&self.root.join("units"))?;
        self.project(&m)?;
        Ok(id)
    }

    /// Indexed IDs of native units, including tombstones. The caller must verify each
    /// unit inventory before transport; corrupt/blocked entries are not silently skipped.
    pub fn list_unit_ids(&self) -> Result<Vec<String>> {
        import_recovery::guard_sync(&self.root)?;
        let status = self.index_status()?;
        let derived_only = self.projection_has_only_verified_derived_source_warnings()?;
        ensure!(
            status.complete || derived_only,
            "index projection incomplete; reconcile before syncing"
        );
        if !derived_only {
            ensure!(
                self.warnings.iter().all(|w|import_recovery::is_nonblocking_notice(w)),
                "index contains blocked unit warnings; reconcile before syncing"
            );
        }
        let ids = {
            let mut stmt = self.db.prepare("SELECT id FROM unit_projection ORDER BY id")?;
            let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
            rows.collect::<rusqlite::Result<Vec<_>>>()?
        };
        if derived_only {
            ensure!(
                ids == self.list_authoritative_unit_ids_for_recovery()?,
                "derived source warning with incomplete authoritative unit identity; reconcile before syncing"
            );
        }
        Ok(ids)
    }
    pub fn list(&self) -> Result<Vec<ItemSummary>> {
        let mut s = self
            .db
            .prepare("SELECT id,title,revision FROM items ORDER BY title COLLATE NOCASE,id")?;
        let rows = s.query_map([], |r| {
            Ok(ItemSummary {
                id: r.get(0)?,
                title: r.get(1)?,
                revision: r.get(2)?,
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
    }

    /// Token-ranked and exact CJK fallback search over the native projection.
    pub fn search(&self, query: &str) -> Result<Vec<ItemSummary>> {
        index::search_items(&self.db, query)
    }
    pub fn load(&self, id: &str) -> Result<UnitManifest> {
        let projection = if self.private_import_stage {
            None
        } else {
            index::projection_state(&self.db, id)?
        };
        index::load_current(&self.root, id, projection)
    }
    /// Ordinary edits must never mutate a tombstoned current unit, even
    /// by creating an uncommitted resource before the revision is rejected.
    /// Explicit restore and authenticated merge use their own reviewed path.
    fn load_live_for_edit(&self, id: &str) -> Result<UnitManifest> {
        let m = self.load(id)?;
        ensure!(!m.deleted, "unit is deleted; restore a historical revision before editing");
        ensure!(!is_sealed_research_result(&m),"Archived research result is immutable; create a new result version");
        Ok(m)
    }

    /// Load an immutable historical revision.
    pub fn load_revision(&self, id: &str, revision: u64) -> Result<UnitManifest> {
        let unit = self.unit_path(id)?;
        let m: UnitManifest = read_unit_json(&unit, &revision_path(revision))?;
        ensure!(
            m.id == id && m.revision == revision,
            "historical manifest identity mismatch"
        );
        validate_manifest(&m)?;
        Ok(m)
    }
    /// Soft deletion: preserve this unit and its retained history but remove it from active indexes.
    pub fn delete(&mut self, id: &str) -> Result<()> {
        let mut m = self.load(id)?;
        if m.deleted {
            return Ok(());
        }
        m.deleted = true;
        self.commit(m)
    }
    /// Restore a historical state as a new immutable revision. Never deletes newer revisions.
    pub fn restore_revision(&mut self, id: &str, revision: u64) -> Result<()> {
        self.verify_unit(id)?;
        let latest = self.load(id)?;
        let mut m = self.load_revision(id, revision)?;
        m.revision = latest.revision;
        m.parent_revision = latest.parent_revision;
        m.deleted = false;
        m.merge_branches = latest.merge_branches;
        self.commit(m)
    }

    pub fn set_metadata(&mut self, id: &str, metadata: Metadata) -> Result<()> {
        let mut m = self.load_live_for_edit(id)?;
        let receipts = |d: &Metadata| {
            d.extra
                .iter()
                .filter(|(k, _)| k.starts_with("lit.merge/"))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<BTreeMap<_, _>>()
        };
        ensure!(
            receipts(&m.metadata) == receipts(&metadata),
            "reserved merge receipts cannot be changed"
        );
        m.metadata = metadata;
        self.commit(m)
    }
    /// Atomically replace title/metadata at the expected native unit revision.
    /// Used by versioned plugin calls to prevent split saves and stale writes.
    pub fn set_item_fields(
        &mut self,
        id: &str,
        expected_revision: u64,
        title: Option<&str>,
        metadata: Metadata,
    ) -> Result<()> {
        let mut m = self.load(id)?;
        ensure!(
            !m.deleted && m.revision == expected_revision,
            "stale item revision"
        );
        let receipts = |d: &Metadata| {
            d.extra
                .iter()
                .filter(|(k, _)| k.starts_with("lit.merge/"))
                .map(|(k, v)| (k.clone(), v.clone()))
                .collect::<BTreeMap<_, _>>()
        };
        ensure!(
            receipts(&m.metadata) == receipts(&metadata),
            "reserved merge receipts cannot be changed"
        );
        if let Some(title) = title {
            ensure!(!title.trim().is_empty(), "title cannot be empty");
            m.title = title.trim().into();
        }
        m.metadata = metadata;
        self.commit(m)
    }
    pub fn set_title(&mut self, id: &str, title: &str) -> Result<()> {
        ensure!(!title.trim().is_empty(), "title cannot be empty");
        let mut m = self.load_live_for_edit(id)?;
        m.title = title.trim().to_owned();
        self.commit(m)
    }
    pub fn add_attachment(&mut self, id: &str, path: &Path) -> Result<()> {
        self.add_attachment_checked(id, path, &|| Ok(()))
    }
    fn add_attachment_checked(&mut self, id: &str, path: &Path, check: &dyn Fn() -> Result<()>) -> Result<()> {
        check()?;
        let root = self.unit_path(id)?;
        let mut m = self.load_live_for_edit(id)?;
        let original_name = file_name(path)?;
        let aid = Uuid::new_v4().to_string();
        let relative_path = format!("attachments/{aid}-v1{}", safe_extension(path));
        let f = store_new_attachment_file(&root, &relative_path, path, false, check)?;
        m.attachments.push(Attachment {
            id: aid,
            file_name: original_name,
            relative_path,
            sha256: f.sha256,
            size: f.size,
            version: 1,
            media_type: mime_guess::from_path(path)
                .first_or_octet_stream()
                .to_string(),
            resources: Vec::new(),
        });
        check()?;
        self.commit(m)
    }

    /// Import a directory containing an index.html, preserving relative resource paths.
    /// If given an HTML file with a parent folder, import that folder as its snapshot.
    /// Callers must pass a dedicated snapshot directory rather than a broad user directory.
    pub fn add_snapshot(&mut self, id: &str, path: &Path) -> Result<()> {
        let mut m = self.load_live_for_edit(id)?;
        let entry = if path.is_dir() {
            path.join("index.html")
        } else {
            path.to_path_buf()
        };
        ensure!(entry.is_file(), "snapshot HTML entry is missing");
        let source_root = entry
            .parent()
            .ok_or_else(|| anyhow!("snapshot has no parent directory"))?;
        checked_dir(source_root)?;
        let entry_name = file_name(&entry)?;
        let prefix = format!("attachments/{}-v1", Uuid::new_v4());
        let root = self.unit_path(id)?;
        let mut source_files = Vec::new();
        collect_source_files(source_root, source_root, &mut source_files)?;
        ensure!(!source_files.is_empty(), "empty HTML snapshot");
        ensure!(
            source_files.len() <= MAX_PACKAGE_ENTRIES,
            "too many snapshot files"
        );
        let mut resources = Vec::new();
        for (rel, src) in source_files {
            resources.push(store_new_attachment_file(&root, &format!("{prefix}/{rel}"), &src, rel == entry_name, &|| Ok(()))?);
        }
        let relative_path = format!("{prefix}/{entry_name}");
        let primary = resources
            .iter()
            .find(|f| f.relative_path == relative_path)
            .ok_or_else(|| anyhow!("snapshot entry was not imported"))?
            .clone();
        m.attachments.push(Attachment {
            id: prefix
                .trim_start_matches("attachments/")
                .trim_end_matches("-v1")
                .to_owned(),
            file_name: entry_name,
            relative_path,
            sha256: primary.sha256,
            size: primary.size,
            version: 1,
            media_type: "text/html".into(),
            resources,
        });
        self.commit(m)
    }

    pub fn add_note(&mut self, id: &str, text: &str) -> Result<()> {
        let root = self.unit_path(id)?;
        let mut m = self.load_live_for_edit(id)?;
        let nid = Uuid::new_v4().to_string();
        let f = store_bytes(&root, &format!("notes/{nid}.md"), text.as_bytes())?;
        m.notes.push(Note {
            id: nid,
            text: text.to_owned(),
            relative_path: f.relative_path,
            sha256: f.sha256,
            size: f.size,
            document: None,
            resources: vec![],
            evidence: None,
            reader_assistant: None,
        });
        self.commit(m)
    }

    pub fn update_note(&mut self, id: &str, note_id: &str, text: &str) -> Result<()> {
        self.update_note_guarded(id,note_id,text,&||true)
    }
    fn update_note_guarded(&mut self,id:&str,note_id:&str,text:&str,guard:&dyn Fn()->bool)->Result<()> {
        ensure!(guard(),"reviewed note edit revoked");
        let root = self.unit_path(id)?;
        let mut m = self.load_live_for_edit(id)?;
        let note = m
            .notes
            .iter_mut()
            .find(|n| n.id == note_id)
            .ok_or_else(|| anyhow!("unknown note"))?;
        ensure!(
            note.document.is_none(),
            "structured note requires update_structured_note"
        );
        let f = store_bytes(
            &root,
            &format!("notes/{note_id}-{}.md", Uuid::new_v4()),
            text.as_bytes(),
        )?;
        if !guard(){
            discard_uncommitted_generated_record(&root,&f.relative_path)?;
            bail!("reviewed note edit revoked before commit");
        }
        if note.text != text { note.evidence = None; }
        note.text = text.to_owned();
        note.relative_path = f.relative_path;
        note.sha256 = f.sha256;
        note.size = f.size;
        self.commit(m)
    }

    pub fn add_annotation(&mut self, id: &str, input: AnnotationInput) -> Result<()> {
        self.add_annotation_with_id(id, input).map(|_| ())
    }

    /// Return the committed stable ID, not a list offset or guessed last item.
    fn add_annotation_with_id(&mut self, id: &str, input: AnnotationInput) -> Result<String> {
        let m = self.load_live_for_edit(id)?;
        self.append_reader_annotation(m, input)
    }
    fn append_reader_annotation(&mut self, m: UnitManifest, input: AnnotationInput) -> Result<String> {
        self.append_reader_annotation_receipt(m,input)?.legacy_result()
    }
    fn append_reader_annotation_receipt(&mut self, mut m: UnitManifest, input: AnnotationInput) -> Result<ReaderMarkupReceipt> {
        let root = self.unit_path(&m.id)?;
        let attachment = m
            .attachments
            .iter()
            .find(|a| a.id == input.attachment_id)
            .ok_or_else(|| anyhow!("unknown attachment"))?;
        let aid = Uuid::new_v4().to_string();
        let av = attachment.version;
        let f = store_bytes(
            &root,
            &format!("annotations/{aid}.json"),
            &serde_json::to_vec_pretty(&input)?,
        )?;
        m.annotations.push(Annotation {
            id: aid.clone(),
            attachment_id: input.attachment_id,
            attachment_version: av,
            kind: input.kind,
            text: input.text,
            comment: input.comment,
            page: input.page,
            timestamp_ms: input.timestamp_ms,
            anchor: input.anchor,
            color: input.color,
            relative_path: f.relative_path,
            sha256: f.sha256,
            size: f.size,
        });
        let (manifest,projection)=self.commit_revision(m)?;
        Ok(ReaderMarkupReceipt{annotation_id:aid,manifest,changed:true,projection_warning:projection.err()})
    }

    /// Insert a completed gesture, or edit the same sidecar ID without rebinding
    /// its quote, geometry or original attachment version. Check the painted
    /// source against the *same manifest* that is committed, not a stale UI copy.
    pub fn save_reader_markup(&mut self, id: &str, existing: Option<&str>, input: AnnotationInput,
        source_matches: impl FnOnce(&UnitManifest) -> bool) -> Result<String> {
        self.save_reader_markup_receipt(id,existing,input,source_matches)?.legacy_result()
    }

    /// Background reader admission: verify the *actual* bytes of the
    /// exact attachment/delta before writing any annotation sidecar. The
    /// verified path must be the same path originally displayed, and the
    /// existing same-manifest source predicate is checked again at commit.
    /// This is a fresh bounded streaming proof, not a lock against unrelated
    /// external writers after verification.
    pub fn save_verified_reader_markup_receipt(&mut self,id:&str,existing:Option<&str>,
        input:AnnotationInput,expected_path:&Path,
        source_matches:impl Fn(&UnitManifest)->bool)->Result<ReaderMarkupReceipt>{
        let delta=match input.anchor.get("delta_id"){
            None|Some(serde_json::Value::Null)=>None,
            Some(v)=>Some(v.as_str().context("invalid PDF display delta")?.to_owned()),
        };
        let attachment=input.attachment_id.clone();
        let matches=|m:&UnitManifest|source_matches(m)&&delta.as_ref().is_none_or(|delta|m.deltas.iter().any(|d|
            &d.id==delta&&d.attachment_id==attachment&&m.attachments.iter().any(|a|
                a.id==attachment&&a.version==d.attachment_version)));
        ensure!(matches(&self.load_live_for_edit(id)?),"PDF annotation source has changed");
        let path=match &delta{
            Some(delta)=>self.verified_delta_path(id,delta)?,
            None=>self.verified_attachment_path(id,&input.attachment_id)?,
        };
        ensure!(path.as_os_str()==expected_path.as_os_str(),"PDF annotation display path changed");
        self.save_reader_markup_receipt(id,existing,input,matches)
    }

    /// Like save_reader_markup, but retains the exact committed manifest even
    /// if SQLite projection or its publication marker fails after authority
    /// publication. A returned Err establishes no receipt; callers must
    /// reconcile the library before retrying an uncertain publication.
    pub fn save_reader_markup_receipt(&mut self, id: &str, existing: Option<&str>, input: AnnotationInput,
        source_matches: impl FnOnce(&UnitManifest) -> bool) -> Result<ReaderMarkupReceipt> {
        let m = self.load_live_for_edit(id)?;
        ensure!(source_matches(&m), "PDF annotation source has changed");
        let Some(existing) = existing else { return self.append_reader_annotation_receipt(m, input) };
        let a = m.annotations.iter().find(|a|a.id==existing).context("PDF annotation has been removed")?;
        ensure!(a.attachment_id==input.attachment_id && a.page==input.page
            && a.anchor.get("delta_id")==input.anchor.get("delta_id")
            && m.attachments.iter().any(|t|t.id==a.attachment_id && t.version==a.attachment_version),
            "PDF annotation target has changed");
        let comment=if input.comment.is_empty(){a.comment.clone()}else{input.comment};
        if a.color==input.color && a.comment==comment {
            return Ok(ReaderMarkupReceipt{annotation_id:existing.into(),manifest:m,changed:false,projection_warning:None});
        }
        let update=AnnotationInput{attachment_id:a.attachment_id.clone(),kind:a.kind.clone(),
            text:a.text.clone(),comment,page:a.page,timestamp_ms:a.timestamp_ms,
            anchor:a.anchor.clone(),color:input.color};
        let (manifest,projection)=self.update_annotation_receipt(m,existing,update,&||true)?;
        Ok(ReaderMarkupReceipt{annotation_id:existing.into(),manifest,changed:true,projection_warning:projection.err()})
    }

    /// Edit a stable annotation ID; write a new immutable annotation record.
    pub fn update_annotation(
        &mut self,
        id: &str,
        annotation_id: &str,
        input: AnnotationInput,
    ) -> Result<()> {
        self.update_annotation_guarded(id,annotation_id,input,&||true)
    }
    fn update_annotation_guarded(&mut self,id:&str,annotation_id:&str,input:AnnotationInput,guard:&dyn Fn()->bool)->Result<()> {
        ensure!(guard(),"reviewed annotation edit revoked");
        let m = self.load(id)?;
        ensure!(!m.deleted, "unit is deleted");
        self.update_annotation_in_manifest(m,annotation_id,input,guard)
    }
    fn update_annotation_in_manifest(&mut self,m:UnitManifest,annotation_id:&str,input:AnnotationInput,guard:&dyn Fn()->bool)->Result<()> {
        self.update_annotation_receipt(m,annotation_id,input,guard)?.1
    }
    fn update_annotation_receipt(&mut self,mut m:UnitManifest,annotation_id:&str,input:AnnotationInput,guard:&dyn Fn()->bool)->Result<(UnitManifest,Result<()>)> {
        let root = self.unit_path(&m.id)?;
        let av = m
            .attachments
            .iter()
            .find(|a| a.id == input.attachment_id)
            .ok_or_else(|| anyhow!("unknown attachment"))?
            .version;
        let index = m
            .annotations
            .iter()
            .position(|a| a.id == annotation_id)
            .ok_or_else(|| anyhow!("unknown annotation"))?;
        let f = store_bytes(
            &root,
            &format!("annotations/{annotation_id}-{}.json", Uuid::new_v4()),
            &serde_json::to_vec_pretty(&input)?,
        )?;
        if !guard(){
            discard_uncommitted_generated_record(&root,&f.relative_path)?;
            bail!("reviewed annotation edit revoked before commit");
        }
        m.annotations[index] = Annotation {
            id: annotation_id.into(),
            attachment_id: input.attachment_id,
            attachment_version: av,
            kind: input.kind,
            text: input.text,
            comment: input.comment,
            page: input.page,
            timestamp_ms: input.timestamp_ms,
            anchor: input.anchor,
            color: input.color,
            relative_path: f.relative_path,
            sha256: f.sha256,
            size: f.size,
        };
        self.commit_revision(m)
    }
    pub fn remove_annotation(&mut self, id: &str, annotation_id: &str) -> Result<()> {
        let mut m = self.load(id)?;
        ensure!(!m.deleted, "unit is deleted");
        let len = m.annotations.len();
        m.annotations.retain(|a| a.id != annotation_id);
        ensure!(m.annotations.len() != len, "unknown annotation");
        self.commit(m)
    }
    pub fn remove_note(&mut self, id: &str, note_id: &str) -> Result<()> {
        let mut m = self.load(id)?;
        ensure!(!m.deleted, "unit is deleted");
        ensure!(m.notes.iter().find(|n|n.id==note_id).is_none_or(|n|n.reader_assistant.is_none()),
            "Use the reading-assistant record removal operation");
        let len = m.notes.len();
        m.notes.retain(|n| n.id != note_id);
        ensure!(m.notes.len() != len, "unknown note");
        self.commit(m)
    }
    /// Explicitly remove an attachment and its dependent current annotations/deltas.
    /// All prior bytes and records remain in historical revisions.
    pub fn remove_attachment(
        &mut self,
        id: &str,
        attachment_id: &str,
        include_dependents: bool,
    ) -> Result<()> {
        let mut m = self.load(id)?;
        ensure!(!m.deleted, "unit is deleted");
        ensure!(
            m.attachments.iter().any(|a| a.id == attachment_id),
            "unknown attachment"
        );
        if !include_dependents {
            ensure!(
                !m.annotations
                    .iter()
                    .any(|a| a.attachment_id == attachment_id)
                    && !m.deltas.iter().any(|d| d.attachment_id == attachment_id)
                    && !m
                        .ocr_corrections
                        .iter()
                        .any(|c| c.attachment_id == attachment_id),
                "attachment has dependents; explicit choice required"
            );
        } else {
            m.annotations.retain(|a| a.attachment_id != attachment_id);
            m.deltas.retain(|d| d.attachment_id != attachment_id);
            m.ocr_corrections
                .retain(|c| c.attachment_id != attachment_id);
        }
        m.attachments.retain(|a| a.id != attachment_id);
        self.commit(m)
    }

    /// Record a separate display version or modification artifact. No PDF bytes are mutated or rewritten.
    pub fn add_delta(&mut self, id: &str, attachment_id: &str, path: &Path) -> Result<()> {
        let root = self.unit_path(id)?;
        let mut m = self.load_live_for_edit(id)?;
        let a = m
            .attachments
            .iter()
            .find(|a| a.id == attachment_id)
            .ok_or_else(|| anyhow!("unknown attachment"))?;
        let did = Uuid::new_v4().to_string();
        let f = store_file(
            &root,
            &format!("changes/{did}{}", safe_extension(path)),
            path,
        )?;
        m.deltas.push(Delta {
            id: did,
            attachment_id: attachment_id.into(),
            attachment_version: a.version,
            file_name: file_name(path)?,
            relative_path: f.relative_path,
            sha256: f.sha256,
            size: f.size,
        });
        self.commit(m)
    }

    /// Export a complete immutable history to a new .lit ZIP64 container.
    /// Exports never silently overwrite an existing file.
    pub fn export_lit(&self, id: &str, path: &Path) -> Result<()> {
        self.export_lit_using(id,path,library_transfer::publish_new_file)
    }
    fn export_lit_using(&self,id:&str,path:&Path,
        publish:impl FnOnce(&Path,&Path)->Result<library_transfer::FilePublication>)->Result<()> {
        ensure!(
            path.extension()
                .and_then(|s| s.to_str())
                .is_some_and(|s| s.eq_ignore_ascii_case("lit")),
            "export requires .lit suffix"
        );
        let (parent_path, destination_path) = protected_unit_export_target(&self.root, path)?;
        let parent = parent_path.as_path();
        let path = destination_path.as_path();
        let unit = self.unit_path(id)?;
        let (_, logical) = verify_directory(&unit)?;
        let inventory = if unit_pack::is_packed(&unit) {
            unit_pack::physical_inventory(&unit, &logical, true)?
        } else {
            logical
        };
        let temp = parent.join(format!(".{}.lit.tmp", Uuid::new_v4()));
        let mut temp_owned=false;
        let result = (|| -> Result<()> {
            let file = create_new(&temp)?;
            temp_owned=true;
            let mut zip = ZipWriter::new(file);
            let mut buffer = vec![0u8; 1024 * 1024];
            for (rel, expected) in &inventory {
                let mime = mime_guess::from_path(rel).first_or_octet_stream();
                // Keep the compressed representation admissible under our own
                // expanded-size/ratio limits even for highly repetitive text.
                let ext = Path::new(rel)
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let compress = expected.size <= 64 * 1024 * 1024
                    && (mime.type_().as_str() == "text"
                        || matches!(
                            ext.as_str(),
                            "json"
                                | "md"
                                | "xml"
                                | "svg"
                                | "js"
                                | "mjs"
                                | "css"
                                | "html"
                                | "htm"
                                | "yaml"
                                | "yml"
                                | "csv"
                                | "toml"
                        ));
                let method = if compress {
                    CompressionMethod::Deflated
                } else {
                    CompressionMethod::Stored
                };
                zip.start_file(
                    rel,
                    SimpleFileOptions::default()
                        .compression_method(method)
                        .large_file(true),
                )?;
                let mut input = unit_file_reader(&unit, rel)?.take(expected.size.saturating_add(
                    if rel == UNIT_META_FILE || rel == UNIT_HEAD_FILE {
                        0
                    } else {
                        1
                    },
                ));
                let mut sha = Sha256::new();
                let mut copied = 0u64;
                loop {
                    let n = input.read(&mut buffer)?;
                    if n == 0 {
                        break;
                    }
                    copied = copied
                        .checked_add(n as u64)
                        .ok_or_else(|| anyhow!("export size overflow"))?;
                    ensure!(copied <= expected.size, "unit file changed during export");
                    sha.update(&buffer[..n]);
                    zip.write_all(&buffer[..n])?;
                }
                ensure!(
                    copied == expected.size && hex::encode(sha.finalize()) == expected.sha256,
                    "unit file changed during export"
                );
            }
            zip.finish()?.sync_all()?;
            ensure!(!path.exists(), "export destination already exists");
            // Publish only the already synchronized complete archive. If
            // a filesystem cannot create hard links, use a native atomic
            // no-replace rename, never stream a partial file under .lit.
            let publication=publish(&temp,path)?;
            if publication==library_transfer::FilePublication::Moved{temp_owned=false;}
            sync_dir(parent).context("Complete .lit published but directory sync failed; verify before retry")?;
            Ok(())
        })();
        if temp_owned{let _=fs::remove_file(&temp);}
        result
    }

    pub fn import_lit(&mut self, path: &Path) -> Result<String> {
        self.import_lit_checked(path, None, &mut || Ok(()))
    }
    /// Cancellable during private staging, never after publication begins.
    pub fn import_lit_with_cancel(&mut self, path: &Path, mut check: impl FnMut() -> Result<()>) -> Result<String> {
        self.import_lit_checked(path, None, &mut check)
    }
    /// Verify and import a package only if its authenticated/expected unit identity agrees.
    /// The expected ID must come from the caller's trusted commit or transport metadata.
    pub fn import_lit_expected(&mut self, path: &Path, expected_id: &str) -> Result<String> {
        validate_id(expected_id)?;
        self.import_lit_checked(path, Some(expected_id), &mut || Ok(()))
    }
    fn import_lit_checked(&mut self, path: &Path, expected_id: Option<&str>, check: &mut dyn FnMut() -> Result<()>) -> Result<String> {
        let (stage, latest, inventory) = self.stage_lit_checked(path,expected_id,check)?;
        check()?; // last cancellation boundary, before any unit/index mutation
        self.install_stage(stage, latest, inventory)
    }
    fn stage_lit_checked(&self, path: &Path, expected_id: Option<&str>, check: &mut dyn FnMut() -> Result<()>) -> Result<(Stage,UnitManifest,BTreeMap<String,StoredFile>)> {
        check()?;
        let stage = Stage::new(&self.root)?;
        let mut source = File::open(path)?;
        let mut magic = [0u8; 4];
        source
            .read_exact(&mut magic)
            .context("not a LIT file (truncated header)")?;
        ensure!(&magic == b"PK\x03\x04", "not a LIT literature unit (expected ZIP local file header; legacy Microsoft Reader .lit is unsupported)");
        drop(source);
        let mut zip = ZipArchive::new(File::open(path)?)?;
        ensure!(zip.len() <= MAX_PACKAGE_ENTRIES, "too many archive entries");
        let mut total = 0u64;
        let mut seen = BTreeSet::new();
        let mut actual_files = BTreeSet::new();
        let mut buf = [0u8; 64 * 1024];
        for idx in 0..zip.len() {
            check()?;
            let mut entry = zip.by_index(idx)?;
            let raw = entry.name().to_string();
            let is_dir = entry.is_dir();
            let rel = if is_dir {
                raw.strip_suffix('/').unwrap_or(&raw)
            } else {
                &raw
            };
            validate_relative(rel)?;
            ensure!(
                seen.insert(rel.to_lowercase()),
                "duplicate ZIP entry: {rel}"
            );
            // No symlinks or device nodes even if the ZIP tries to mark an entry as such.
            if let Some(mode) = entry.unix_mode() {
                let kind = mode & 0o170000;
                ensure!(
                    kind == 0 || kind == 0o100000 || (is_dir && kind == 0o040000),
                    "unsupported ZIP entry type"
                );
            }
            let dest = stage.path.join(rel);
            if is_dir {
                fs::create_dir_all(&dest)?;
                continue;
            }
            total = total
                .checked_add(entry.size())
                .ok_or_else(|| anyhow!("archive size overflow"))?;
            ensure!(
                total <= MAX_PACKAGE_BYTES,
                "archive exceeds expanded size limit"
            );
            ensure!(
                entry.size() <= 64 * 1024 * 1024
                    || entry.size() / entry.compressed_size().max(1) <= 1000,
                "archive compression ratio exceeds limit"
            );
            fs::create_dir_all(dest.parent().unwrap())?;
            let mut file = create_new(&dest)?;
            let limit = entry.size();
            let mut bounded = (&mut entry).take(limit.saturating_add(1));
            let mut copied = 0u64;
            loop {
                check()?;
                let n = match bounded.read(&mut buf) {
                    Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                    result => result?,
                };
                if n == 0 { break; }
                file.write_all(&buf[..n])?;
                copied += n as u64;
            }
            ensure!(copied == limit, "archive entry size mismatch");
            file.sync_all()?;
            actual_files.insert(rel.to_owned());
        }
        let (latest, inventory) = verify_directory(&stage.path)?;
        if let Some(expected_id) = expected_id {
            ensure!(
                latest.id == expected_id,
                "package unit ID differs from expected remote identity"
            );
        }
        let expected: BTreeSet<String> = if unit_pack::is_packed(&stage.path) {
            unit_pack::physical_inventory(&stage.path, &inventory, true)?
                .into_keys()
                .collect()
        } else {
            inventory.keys().cloned().collect()
        };
        ensure!(
            actual_files == expected,
            "package contains undeclared or missing files"
        );
        check()?;
        Ok((stage,latest,inventory))
    }

    /// Recover directly from an intact self-contained unit directory (or .lit via import_lit).
    pub fn recover_unit(&mut self, path: &Path) -> Result<String> {
        self.recover_unit_checked(path, None)
    }
    fn recover_unit_checked(&mut self, path: &Path, expected_id: Option<&str>) -> Result<String> {
        let (latest, inventory) = verify_directory(path)?;
        if let Some(id) = expected_id {
            ensure!(latest.id == id, "unit identity mismatch");
        }
        let stage = Stage::new(&self.root)?;
        if unit_pack::is_packed(path) {
            unit_pack::copy_physical(path, &stage.path, &inventory)?;
        } else {
            for rel in inventory.keys() {
                copy_unit_file(&stage.path, rel, path, rel)?;
            }
        }
        let (stage_latest, stage_inventory) = verify_directory(&stage.path)?;
        ensure!(
            stage_latest == latest && stage_inventory == inventory,
            "unit changed during recovery"
        );
        self.install_stage(stage, latest, inventory)
    }

    pub fn verify_unit(&self, id: &str) -> Result<()> {
        let mut identities = BTreeMap::new();
        let (m, files) =
            directory_inventory_record(&self.unit_path(id)?, true, Some(&mut identities))?;
        ensure!(m.id == id, "unit ID mismatch");
        sparse::remember_verified(&self.root, id, &files, &identities);
        Ok(())
    }

    /// Creates a disposable, read-only display copy; never exposes the original as writable.
    pub fn open_readonly_attachment(
        &self,
        id: &str,
        attachment_id: &str,
        dir: &Path,
    ) -> Result<PathBuf> {
        let unit = self.unit_path(id)?;
        let m = self.load(id)?;
        let a = m
            .attachments
            .iter()
            .find(|a| a.id == attachment_id)
            .ok_or_else(|| anyhow!("attachment not found"))?;
        ensure!(
            a.resources.is_empty(),
            "open HTML snapshot via isolated viewer; a single copy would omit resources"
        );
        self.copy_readonly_source(&unit,&a.relative_path,&a.file_name,&a.sha256,a.size,dir)
    }

    /// Open a reviewed current PDF original or independent display version.
    /// Exact attachment identity/version and source digest must still match.
    /// No capture session is created and no managed source path is returned.
    pub fn open_readonly_pdf_version(&self,id:&str,attachment_id:&str,version:u64,delta_id:Option<&str>,expected_sha256:&str,expected_size:u64,dir:&Path)->Result<PathBuf>{
        let m=self.load(id)?;
        ensure!(!m.deleted,"PDF source is deleted");
        let a=m.attachments.iter().find(|a|a.id==attachment_id&&a.version==version&&a.media_type=="application/pdf").context("reviewed PDF attachment changed")?;
        let (relative_path,file_name,sha,size)=if let Some(delta_id)=delta_id{
            let d=m.deltas.iter().find(|d|d.id==delta_id&&d.attachment_id==attachment_id&&d.attachment_version==version).context("reviewed PDF display version changed")?;
            (&d.relative_path,&d.file_name,&d.sha256,d.size)
        }else{(&a.relative_path,&a.file_name,&a.sha256,a.size)};
        ensure!(Path::new(file_name).extension().is_some_and(|e|e.eq_ignore_ascii_case("pdf")),"reviewed source is not a PDF filename");
        ensure!(sha==expected_sha256&&size==expected_size,"reviewed PDF digest changed");
        // This API always hands the system a PDF, never a filename-controlled executable extension.
        self.copy_readonly_source(&self.unit_path(id)?,relative_path,"source.pdf",sha,size,dir)
    }
    fn copy_readonly_source(&self,unit:&Path,relative_path:&str,file_name:&str,expected_sha256:&str,expected_size:u64,dir:&Path)->Result<PathBuf>{
        // Output directories may be newly created; first protect the nearest
        // existing canonical ancestor so no new path is created in authority.
        let units = fs::canonicalize(self.root.join("units"))?;
        ensure!(
            !dir.components()
                .any(|c| matches!(c, std::path::Component::ParentDir)),
            "display directory must not contain parent traversal"
        );
        let mut ancestor = dir;
        loop {
            let candidate = if ancestor.as_os_str().is_empty() {
                Path::new(".")
            } else {
                ancestor
            };
            match fs::symlink_metadata(candidate) {
                Ok(_) => {
                    ensure!(
                        !fs::canonicalize(candidate)?.starts_with(&units),
                        "display directory is inside authoritative units"
                    );
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    ancestor = ancestor
                        .parent()
                        .ok_or_else(|| anyhow!("display directory missing ancestor"))?
                }
                Err(e) => return Err(e.into()),
            }
        }
        fs::create_dir_all(dir)?;
        let dir = fs::canonicalize(dir)?;
        checked_dir(&dir)?;
        ensure!(
            !dir.starts_with(&units),
            "display directory is inside authoritative units"
        );
        let name = format!(
            "{}{}",
            Uuid::new_v4(),
            safe_extension(Path::new(file_name))
        );
        let target = dir.join(&name);
        let original = checked_file(unit, relative_path)?;
        let identity = unit_file_identity(unit, relative_path)?;
        // Create exclusively before claiming ownership of the output. A
        // random-name collision is not permission to replace/delete it.
        let mut out = create_new(&target)?;
        let result = (|| -> Result<()> {
            // Verify exactly the bytes copied, rather than verifying the
            // original in a separate earlier read then trusting a later copy.
            let mut input = File::open(original)?;
            let mut hash = Sha256::new();
            let mut size = 0u64;
            let mut buf = vec![0u8; 1024 * 1024];
            loop {
                let n = input.read(&mut buf)?;
                if n == 0 {
                    break;
                }
                size = size
                    .checked_add(n as u64)
                    .ok_or_else(|| anyhow!("display size overflow"))?;
                ensure!(size <= expected_size, "original attachment grew during copying");
                hash.update(&buf[..n]);
                out.write_all(&buf[..n])?;
            }
            out.sync_all()?;
            ensure!(
                size == expected_size
                    && hex::encode(hash.finalize()) == expected_sha256
                    && unit_file_identity(unit, relative_path)? == identity,
                "original attachment changed or display checksum mismatch"
            );
            Ok(())
        })();
        drop(out);
        if let Err(e) = result {
            // Only remove the file successfully created exclusively above.
            let _ = fs::remove_file(&target);
            return Err(e);
        }
        let mut perm = fs::metadata(&target)?.permissions();
        perm.set_readonly(true);
        fs::set_permissions(&target, perm)?;
        sync_dir(&dir)?;
        Ok(target)
    }

    /// Rebuild the disposable projection from authority. Damaged units are reported and
    /// healthy units still indexed, never overwritten or removed.
    pub fn rebuild_index(&mut self) -> Result<()> {
        let report=self.refresh_projection(true)?;
        ensure!(
            report.warnings.is_empty(),
            "some units could not be indexed: {}",
            report.warnings.join("; ")
        );
        Ok(())
    }
    /// Bounded owner-local diagnostic listing without exposing marker contents.
    pub fn import_recovery_summary(&self)->Result<ImportRecoverySummary>{
        import_recovery::summary(&self.root)
    }
    /// Apply only the exact GUI-reviewed current authority and raw receipt.
    /// The core independently rehashes the actual current unit before accepting.
    pub fn accept_import_recovery_review(&mut self,review:&ImportRecoveryReview)->Result<ImportRecoveryReview>{
        ensure!(!self.private_import_stage,"owner recovery requires destination writer");
        let accepted=import_recovery::accept_exact_review(&self.root,review)?;
        index::invalidate_units(&self.db,&[accepted.unit_id.clone()])?;
        self.refresh_projection(false)?;
        Ok(accepted)
    }

    /// Review the complete actual current authority without trusting an
    /// ambiguous/malformed pending import receipt.
    pub fn review_pending_import(&self,id:&str)->Result<ImportRecoveryReview>{
        import_recovery::review_current(&self.root,id)
    }
    /// Owner adopts this precise fully verified version instead of the
    /// unknown intended original; preserve the old receipt verbatim.
    pub fn accept_reviewed_pending_import(&mut self,id:&str,inventory_sha256:&str)->Result<ImportRecoveryReview>{
        ensure!(!self.private_import_stage,"owner recovery requires destination writer");
        let review=import_recovery::accept_current(&self.root,id,inventory_sha256)?;
        index::invalidate_units(&self.db,&[id.to_owned()])?;
        self.refresh_projection(false)?;
        Ok(review)
    }

    /// Explicitly resolve an unpublished initial-import collision. Both the
    /// retained private stage and the existing same-ID canonical authority
    /// undergo independent complete verification; no original files move.
    pub fn resolve_unpublished_import_collision(&mut self,id:&str)->Result<()> {
        ensure!(!self.private_import_stage,"collision recovery requires destination writer");
        import_recovery::resolve_unpublished_collision(&self.root,id)?;
        index::invalidate_units(&self.db,&[id.to_owned()])?;
        self.refresh_projection(false)?;
        Ok(())
    }
    fn open_index_refresh(&mut self, metadata_only: bool) -> Result<()> {
        self.last_refresh = index::open_refresh(&mut self.db, &self.root, metadata_only)?;
        self.warnings = self.last_refresh.warnings.clone();
        Ok(())
    }
    fn begin_mutation(&mut self) -> Result<()> {
        if self.private_import_stage {
            return Ok(());
        }
        ensure!(
            !adoption::has_pending(&self.root)?,
            "pending canonical adoption; reopen library to recover"
        );
        index::begin_mutation(&mut self.db, &self.root)
    }
    fn check_import_commit_guard(&mut self, check: &dyn Fn() -> Result<()>) -> Result<()> {
        if let Err(error) = check() {
            // Intent was marked dirty but no authority changed. Reconcile
            // before returning the writer; do not leave healthy readers
            // blocked solely because the owner cancelled at that boundary.
            if !self.private_import_stage {
                self.refresh_index().context("import stopped before authority rename; index recovery failed")?;
            }
            return Err(error);
        }
        Ok(())
    }
    fn refresh_index(&mut self) -> Result<()> {
        self.last_refresh = index::refresh(&mut self.db, &self.root, false)?;
        self.warnings = self.last_refresh.warnings.clone();
        Ok(())
    }
    fn project(&mut self, m: &UnitManifest) -> Result<()> {
        if self.private_import_stage {
            return Ok(());
        }
        self.notify_validation(m);
        self.warnings=index::project(&self.db,m,&self.root)?;
        Ok(())
    }
    fn commit(&mut self, m: UnitManifest) -> Result<()> {
        self.commit_revision(m)?.1
    }
    fn commit_revision(&mut self, mut m: UnitManifest) -> Result<(UnitManifest,Result<()>)> {
        let root = self.unit_path(&m.id)?;
        let prior = self.load(&m.id)?;
        ensure!(prior.revision == m.revision, "stale unit revision");
        ensure!(!is_sealed_research_result(&prior),"Archived research result is immutable; create a new result version");
        ensure!(!is_sealed_research_result(&m)||self.private_import_stage,"Research result seal requires private atomic import stage");
        m.parent_revision = Some(m.revision);
        m.revision = m
            .revision
            .checked_add(1)
            .ok_or_else(|| anyhow!("revision overflow"))?;
        validate_manifest(&m)?;
        self.begin_mutation()?;
        publish_revision(&root, &m)?;
        #[cfg(test)] metadata_edit_batch::crash_point("authority_published");
        let result = if !self.private_import_stage
            && !m.deleted && !prior.deleted
            && prior.annotations != m.annotations && prior.attachments == m.attachments
        {
            self.notify_validation(&m);
            index::project_annotation(&self.db, &m, &self.root).map(|warnings| self.warnings = warnings)
        } else {
            self.project(&m)
        };
        Ok((m,result.context("revision stored safely, SQLite projection needs rebuilding")))
    }

    fn install_stage(
        &mut self,
        stage: Stage,
        latest: UnitManifest,
        inventory: BTreeMap<String, StoredFile>,
    ) -> Result<String> {
        let unit = self.root.join("units").join(&latest.id);
        let exact_restoration=import_recovery::prepare_quarantine_restore(&self.root,&stage.path,&latest,&inventory)?;
        if unit.exists() {
            let (current, existing) = verify_directory(&unit)?;
            if existing == inventory {
                self.begin_mutation()?;
                self.project(&current)?;
                return Ok(latest.id);
            }
            // An authenticated transport still may have an older/conflicting branch.
            // Only a byte-identical prefix of the verified existing history may advance.
            ensure!(
                latest.revision > current.revision
                    && existing
                        .iter()
                        .all(|(rel, f)| inventory.get(rel) == Some(f)),
                "unit {} already exists with divergent or newer history; refusing to overwrite",
                latest.id
            );
            self.begin_mutation()?;
            let result = fast_forward_unit(
                &unit,
                &stage.path,
                &current,
                &latest,
                &existing,
                &inventory,
                None,
            );
            if let Err(error) = result {
                // A partial fast-forward can only commit a valid prefix (all resources first,
                // then individual manifest renames). Refresh projection and preserve every file.
                let _ = self.refresh_index();
                return Err(error
                    .context("fast-forward interrupted; any finalized revision is recoverable"));
            }
            self.project(&latest)?;
            self.verify_unit(&latest.id)?;
            return Ok(latest.id);
        }
        sync_tree_directories(&stage.path)?;
        self.begin_mutation()?;
        if let Some(receipt)=exact_restoration {
            import_recovery::install_exact_restoration(&stage.path,&unit)?;
            sync_dir(&self.root.join("units"))?;
            import_recovery::verify_and_resolve_restoration(&self.root,&receipt)?;
            self.project(&latest)?;
            return Ok(latest.id);
        }
        fs::rename(&stage.path, &unit)?;
        sync_dir(&self.root.join("units"))?;
        self.project(&latest)?;
        self.verify_unit(&latest.id)?;
        Ok(latest.id)
    }
}

/// Fast-forward without replacing any existing bytes. Incoming and existing inventories
/// have already been completely verified; incoming contains exactly the same earlier manifests.
fn fast_forward_unit(
    unit: &Path,
    incoming: &Path,
    current: &UnitManifest,
    latest: &UnitManifest,
    existing: &BTreeMap<String, StoredFile>,
    inventory: &BTreeMap<String, StoredFile>,
    receipt: Option<&sparse::VerifiedReceipt>,
) -> Result<()> {
    ensure!(!is_sealed_research_result(current),"Archived research result cannot fast-forward to a different revision");
    for (rel, expected) in inventory {
        if existing.contains_key(rel) || rel.starts_with("revisions/") {
            continue;
        }
        // A prior interrupted fast-forward might have written this immutable resource
        // but not yet published a manifest. Reuse only a byte-identical regular file.
        let staged = unit_pack::staging_rel(rel);
        if unit.join(rel).exists() || (unit_pack::is_packed(unit) && unit.join(&staged).exists()) {
            let actual = if unit.join(rel).exists() {
                hash_file(&checked_file(unit, rel)?, rel)?
            } else {
                hash_file(&checked_file(unit, &staged)?, rel)?
            };
            ensure!(actual == *expected, "uncommitted resource collides: {rel}");
        } else {
            ensure!(
                copy_unit_file(unit, rel, incoming, rel)? == *expected,
                "copied resource mismatch"
            );
        }
    }
    if let Some(receipt) = receipt {
        receipt.recheck(unit)?;
    }
    for rev in (current.revision + 1)..=latest.revision {
        let rel = revision_path(rev);
        let expected = inventory
            .get(&rel)
            .ok_or_else(|| anyhow!("missing incoming revision"))?;
        if unit_pack::is_packed(unit) {
            let bytes = read_unit_bytes(incoming, &rel, MAX_JSON_BYTES)?;
            ensure!(
                bytes.len() as u64 == expected.size
                    && hex::encode(Sha256::digest(&bytes)) == expected.sha256,
                "incoming revision changed"
            );
            let m: UnitManifest = serde_json::from_slice(&bytes)?;
            validate_manifest(&m)?;
            unit_pack::publish_revision_raw(unit, &m, bytes)?;
            continue;
        }
        let parent = unit.join("revisions");
        let temp = parent.join(format!(".staging-{}", Uuid::new_v4()));
        fs::create_dir(&temp)?;
        let result = (|| -> Result<()> {
            let copied = copy_unit_file(&temp, "manifest.json", incoming, &rel)?;
            ensure!(
                copied.size == expected.size && copied.sha256 == expected.sha256,
                "incoming revision changed"
            );
            sync_dir(&temp)?;
            let final_dir = parent.join(format!("{rev:020}"));
            ensure!(!final_dir.exists(), "immutable revision already exists");
            fs::rename(&temp, &final_dir)?;
            sync_dir(&parent)?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_dir_all(&temp);
        }
        result?;
    }
    Ok(())
}

fn preserve_index(path: &Path) -> Result<()> {
    let root = path
        .parent()
        .ok_or_else(|| anyhow!("index path missing parent"))?;
    let backup = root.join(format!("library.sqlite.corrupt-{}", Uuid::new_v4()));
    fs::rename(path, &backup)?;
    for suffix in ["-wal", "-shm", "-journal"] {
        let old = root.join(format!("library.sqlite{suffix}"));
        if old.exists() {
            fs::rename(
                old,
                backup.with_file_name(format!(
                    "{}{suffix}",
                    backup.file_name().unwrap().to_string_lossy()
                )),
            )?;
        }
    }
    sync_dir(root)?;
    Ok(())
}
fn open_index_recover(path: &Path) -> Result<Connection> {
    match index::open_db(path) {
        Ok(db) => Ok(db),
        Err(e) if path.exists() && index::is_corruption(&e) => {
            preserve_index(path).context(format!("preserve corrupt projection: {e:#}"))?;
            index::open_db(path)
        }
        Err(e) => Err(e),
    }
}

struct Stage {
    path: PathBuf,
}
impl Stage {
    fn new(root: &Path) -> Result<Self> {
        let path = root.join("staging").join(Uuid::new_v4().to_string());
        fs::create_dir(&path)?;
        Ok(Self { path })
    }
}
impl Drop for Stage {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.path);
    }
}
fn revision_path(rev: u64) -> String {
    format!("revisions/{rev:020}/manifest.json")
}

fn publish_revision(unit: &Path, m: &UnitManifest) -> Result<()> {
    validate_manifest(m)?;
    if unit_pack::is_packed(unit) {
        return unit_pack::publish_revision_raw(unit, m, unit_pack::serialize_manifest(m)?);
    }
    let parent = unit.join("revisions");
    fs::create_dir_all(&parent)?;
    let final_dir = parent.join(format!("{:020}", m.revision));
    ensure!(!final_dir.exists(), "revision already present");
    let tmp = parent.join(format!(".staging-{}", Uuid::new_v4()));
    fs::create_dir(&tmp)?;
    let result = (|| -> Result<()> {
        write_json_new(&tmp.join("manifest.json"), m)?;
        sync_dir(&tmp)?;
        fs::rename(&tmp, &final_dir)?;
        sync_dir(&parent)
    })();
    if result.is_err() {
        let _ = fs::remove_dir_all(&tmp);
    }
    result
}

fn read_header(unit: &Path) -> Result<UnitHeader> {
    checked_dir(unit)?;
    let h: UnitHeader = read_unit_json(unit, "unit.json")?;
    ensure!(h.format == UNIT_FORMAT_MAGIC, "not a LIT literature unit");
    ensure!(
        h.format_version == FORMAT_VERSION,
        "unsupported unit format {}",
        h.format_version
    );
    validate_id(&h.id)?;
    Ok(h)
}
fn revisions(unit: &Path) -> Result<Vec<u64>> {
    if unit_pack::is_packed(unit) {
        return unit_pack::revisions(unit);
    }
    let dir = unit.join("revisions");
    checked_dir(&dir)?;
    let mut out = Vec::new();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with(".staging-") {
            continue;
        }
        ensure!(
            entry.file_type()?.is_dir()
                && !entry.file_type()?.is_symlink()
                && name.len() == 20
                && name.bytes().all(|b| b.is_ascii_digit()),
            "unexpected revision directory entry"
        );
        let rev: u64 = name.parse()?;
        ensure!(rev > 0, "invalid revision");
        out.push(rev);
    }
    out.sort_unstable();
    ensure!(!out.is_empty(), "unit has no committed revision");
    for (i, n) in out.iter().enumerate() {
        ensure!(*n == i as u64 + 1, "missing unit revision");
    }
    Ok(out)
}
fn validate_manifest(m: &UnitManifest) -> Result<()> {
    validate_research_result_seal(m)?;
    ensure!(
        m.format_version == FORMAT_VERSION,
        "unsupported manifest format"
    );
    validate_id(&m.id)?;
    ensure!(
        m.revision > 0
            && m.parent_revision
                == if m.revision == 1 {
                    None
                } else {
                    Some(m.revision - 1)
                },
        "invalid revision ancestry"
    );
    ensure!(!m.title.trim().is_empty(), "invalid empty title");
    let mut ids = BTreeSet::new();
    for a in &m.attachments {
        validate_id(&a.id)?;
        ensure!(ids.insert(a.id.clone()), "duplicate attachment ID");
        ensure!(a.version > 0, "invalid attachment version");
        validate_stored(&a.stored_file(), "attachments/")?;
        for f in &a.resources {
            validate_stored(f, "attachments/")?;
        }
    }
    let mut note_ids = BTreeSet::new();
    for n in &m.notes {
        validate_id(&n.id)?;
        ensure!(note_ids.insert(n.id.clone()), "duplicate note ID");
        validate_stored(
            &StoredFile {
                relative_path: n.relative_path.clone(),
                sha256: n.sha256.clone(),
                size: n.size,
            },
            "notes/",
        )?;
        rich_notes::validate_note_manifest(n)?;
        reader_assistant::validate_note_manifest(n)?;
        if let Some(desc)=&n.reader_assistant{
            ensure!(desc.key.source.unit_id==m.id,"Reading-assistant record belongs to a different literature unit");
        }
        evidence_note::validate_receipt(n)?;
        ensure!(
            n.size == n.text.len() as u64
                && n.sha256 == hex::encode(Sha256::digest(n.text.as_bytes())),
            "note text integrity mismatch"
        );
    }
    let mut ann_ids = BTreeSet::new();
    for a in &m.annotations {
        validate_id(&a.id)?;
        ensure!(ann_ids.insert(a.id.clone()), "duplicate annotation ID");
        ensure!(
            m.attachments
                .iter()
                .any(|x| x.id == a.attachment_id && x.version == a.attachment_version),
            "annotation references nonexistent attachment version"
        );
        validate_stored(
            &StoredFile {
                relative_path: a.relative_path.clone(),
                sha256: a.sha256.clone(),
                size: a.size,
            },
            "annotations/",
        )?;
    }
    let mut delta_ids = BTreeSet::new();
    for d in &m.deltas {
        validate_id(&d.id)?;
        ensure!(delta_ids.insert(d.id.clone()), "duplicate delta ID");
        ensure!(
            m.attachments
                .iter()
                .any(|x| x.id == d.attachment_id && x.version == d.attachment_version),
            "delta references nonexistent attachment version"
        );
        validate_stored(
            &StoredFile {
                relative_path: d.relative_path.clone(),
                sha256: d.sha256.clone(),
                size: d.size,
            },
            "changes/",
        )?;
    }
    semantic_merge::validate_merge_branches(m)?;
    ocr_corrections::validate_corrections(m)?;
    Ok(())
}
fn validate_stored(f: &StoredFile, prefix: &str) -> Result<()> {
    validate_relative(&f.relative_path)?;
    ensure!(
        f.relative_path.starts_with(prefix),
        "resource outside expected directory"
    );
    ensure!(
        f.sha256.len() == 64
            && f.sha256.bytes().all(|b| b.is_ascii_hexdigit())
            && f.sha256 == f.sha256.to_ascii_lowercase(),
        "invalid content checksum"
    );
    ensure!(f.size <= MAX_PACKAGE_BYTES, "resource exceeds maximum size");
    Ok(())
}
fn collect_manifest_files(
    m: &UnitManifest,
    files: &mut BTreeMap<String, StoredFile>,
) -> Result<()> {
    let mut add = |f: StoredFile| -> Result<()> {
        if let Some(old) = files.get(&f.relative_path) {
            ensure!(
                old == &f,
                "immutable file metadata changed across revisions"
            );
        } else {
            files.insert(f.relative_path.clone(), f);
        }
        Ok(())
    };
    for a in &m.attachments {
        add(a.stored_file())?;
        for f in &a.resources {
            add(f.clone())?;
        }
    }
    for n in &m.notes {
        add(StoredFile {
            relative_path: n.relative_path.clone(),
            sha256: n.sha256.clone(),
            size: n.size,
        })?;
        if let Some(document) = &n.document {
            add(document.clone())?;
        }
        for resource in &n.resources {
            add(resource.stored_file())?;
        }
    }
    for a in &m.annotations {
        add(StoredFile {
            relative_path: a.relative_path.clone(),
            sha256: a.sha256.clone(),
            size: a.size,
        })?;
    }
    for d in &m.deltas {
        add(StoredFile {
            relative_path: d.relative_path.clone(),
            sha256: d.sha256.clone(),
            size: d.size,
        })?;
    }
    for branch in &m.merge_branches {
        add(branch.archive.clone())?;
    }
    for correction in &m.ocr_corrections {
        add(correction.stored_file())?;
    }
    Ok(())
}
/// Returns latest revision and the complete set of validated files (manifest + actual contents).
fn verify_directory(unit: &Path) -> Result<(UnitManifest, BTreeMap<String, StoredFile>)> {
    directory_inventory(unit, true)
}
fn directory_inventory(
    unit: &Path,
    full_verify: bool,
) -> Result<(UnitManifest, BTreeMap<String, StoredFile>)> {
    directory_inventory_record(unit, full_verify, None)
}
fn directory_inventory_record(
    unit: &Path,
    full_verify: bool,
    mut identities: Option<&mut BTreeMap<String, String>>,
) -> Result<(UnitManifest, BTreeMap<String, StoredFile>)> {
    let packed = unit_pack::is_packed(unit);
    if full_verify && packed {
        unit_pack::verify_fresh(unit)?;
    }
    let h = read_header(unit)?;
    let mut verifier = ProjectionVerifier::default();
    let mut inventory = BTreeMap::new();
    let mut latest = None;
    let mut verified_branches = BTreeMap::<String, MergeBranch>::new();
    let mut packed_paths = BTreeSet::from(["unit.json".to_owned()]);
    let mut result_sealed=false;
    let header = hash_unit_file(unit, "unit.json")?;
    inventory.insert("unit.json".to_owned(), header);
    for rev in revisions(unit)? {
        let rel = revision_path(rev);
        let m: UnitManifest = read_unit_json(unit, &rel)?;
        validate_manifest(&m)?;
        ensure!(!result_sealed,"Archived research result contains a forbidden descendant revision");
        result_sealed=is_sealed_research_result(&m);
        ensure!(
            m.id == h.id && m.revision == rev,
            "revision identity mismatch"
        );
        collect_manifest_files(&m, &mut inventory)?;
        if unit_pack::is_packed(unit) {
            unit_pack::validate_metadata_separation(&m)?;
        }
        packed_paths.insert(rel.clone());
        packed_paths.extend(unit_pack::metadata_refs(&m).into_keys());
        if full_verify {
            verifier.verify(unit, &m, packed)?;
        }
        for old in verified_branches.values() {
            ensure!(
                m.merge_branches.iter().any(|b| b == old),
                "immutable merge provenance disappeared from history"
            );
        }
        for branch in &m.merge_branches {
            if let Some(old) = verified_branches.get(&branch.remote_inventory_sha256) {
                ensure!(
                    old == branch,
                    "immutable merge provenance changed across revisions"
                );
            } else {
                ensure!(
                    branch.merge_revision == m.revision,
                    "merge provenance appeared outside its originating revision"
                );
                if full_verify {
                    semantic_merge::verify_branch_record(unit, &m.id, branch)?;
                }
                verified_branches.insert(branch.remote_inventory_sha256.clone(), branch.clone());
            }
        }
        inventory.insert(rel.clone(), hash_unit_file(unit, &rel)?);
        latest = Some(m);
    }
    ensure!(
        inventory.len() <= MAX_PACKAGE_ENTRIES,
        "unit contains too many files"
    );
    let mut size = 0u64;
    let mut check_paths = BTreeSet::new();
    for (rel, expected) in &inventory {
        ensure!(
            check_paths.insert(rel.to_lowercase()),
            "case-folded path collision"
        );
        size = size
            .checked_add(expected.size)
            .ok_or_else(|| anyhow!("unit size overflow"))?;
        ensure!(size <= MAX_PACKAGE_BYTES, "unit exceeds package limit");
        if full_verify {
            let before = unit_file_identity(unit, rel)?;
            let actual = hash_unit_file(unit, rel)?;
            ensure!(actual == *expected, "checksum or size mismatch: {rel}");
            ensure!(
                unit_file_identity(unit, rel)? == before,
                "file changed while verifying: {rel}"
            );
            if let Some(identities) = identities.as_deref_mut() {
                identities.insert(rel.clone(), before);
            }
        } else {
            ensure!(
                unit_file_size(unit, rel)? == expected.size,
                "file length mismatch: {rel}"
            );
        }
    }
    if unit_pack::is_packed(unit) {
        ensure!(
            unit_pack::record_paths(unit)? == packed_paths,
            "packed record closure differs from logical manifests"
        );
    }
    // Manifests contain an annotation text projection; check against separately stored
    // annotation records to reject a contradictory repository.
    let latest = latest.unwrap();
    Ok((latest, inventory))
}
// Cache only repeated, immutable small sidecars within this single sequential
// verification traversal. Every revision still compares its projection against
// the verified record. Nothing survives across independent verification calls.
#[derive(Default)]
struct ProjectionVerifier {
    annotations: BTreeMap<String, AnnotationInput>,
    documents: BTreeMap<String, serde_json::Value>,
    corrections: BTreeMap<String, StoredFile>,
}
impl ProjectionVerifier {
    fn verify(&mut self, unit: &Path, m: &UnitManifest, packed: bool) -> Result<()> {
        let ann_paths = m
            .annotations
            .iter()
            .map(|a| a.relative_path.as_str())
            .collect::<BTreeSet<_>>();
        self.annotations
            .retain(|p, _| ann_paths.contains(p.as_str()));
        let docs = m
            .notes
            .iter()
            .filter_map(|n| n.document.as_ref().map(|d| d.relative_path.as_str()))
            .collect::<BTreeSet<_>>();
        self.documents.retain(|p, _| docs.contains(p.as_str()));
        let correction_paths = m
            .ocr_corrections
            .iter()
            .map(|c| c.relative_path.as_str())
            .collect::<BTreeSet<_>>();
        self.corrections
            .retain(|p, _| correction_paths.contains(p.as_str()));
        for ann in &m.annotations {
            if let Some(input) = self.annotations.get(&ann.relative_path) {
                verify_annotation_projection(input, ann)?;
            } else {
                let input: AnnotationInput = read_unit_json(unit, &ann.relative_path)?;
                verify_annotation_projection(&input, ann)?;
                if ann.size <= 256 * 1024 && self.annotations.len() < 128 {
                    self.annotations.insert(ann.relative_path.clone(), input);
                }
            }
        }
        // validate_manifest already verifies every correction's canonical body
        // SHA against its projected fields. Compare the immutable file once.
        for correction in &m.ocr_corrections {
            let expected = correction.stored_file();
            if self.corrections.get(&expected.relative_path) != Some(&expected) {
                ocr_corrections::verify_correction_record_unit(unit, correction)?;
                self.corrections
                    .insert(expected.relative_path.clone(), expected);
            }
        }
        for note in &m.notes {
            if let Some(doc) = &note.document {
                if let Some(data) = self.documents.get(&doc.relative_path) {
                    rich_notes::verify_note_document_value(data, note)?;
                } else {
                    let data: serde_json::Value = read_unit_json(unit, &doc.relative_path)?;
                    rich_notes::verify_note_document_value(&data, note)?;
                    if doc.size <= 256 * 1024 && self.documents.len() < 128 {
                        self.documents.insert(doc.relative_path.clone(), data);
                    }
                }
            }
            if packed {
                // Fresh frame scanning already verifies the exact record bytes;
                // compare the manifest text projection to the same declared hash.
                ensure!(
                    note.text.len() as u64 == note.size
                        && hex::encode(Sha256::digest(note.text.as_bytes())) == note.sha256,
                    "packed note text/body mismatch"
                );
            }
        }
        Ok(())
    }
}
fn verify_annotation_projection(input: &AnnotationInput, ann: &Annotation) -> Result<()> {
    ensure!(
        input.attachment_id == ann.attachment_id
            && input.text == ann.text
            && input.comment == ann.comment
            && input.kind == ann.kind
            && input.page == ann.page
            && input.anchor == ann.anchor
            && input.color == ann.color
            && input.timestamp_ms == ann.timestamp_ms,
        "annotation record and projection differ"
    );
    Ok(())
}
fn validate_id(id: &str) -> Result<()> {
    let parsed = Uuid::parse_str(id)?;
    ensure!(
        parsed.to_string() == id,
        "ID must use canonical lowercase UUID"
    );
    Ok(())
}
fn validate_relative(rel: &str) -> Result<()> {
    ensure!(
        !rel.is_empty() && rel.len() <= 4096 && !rel.starts_with('/') && !rel.contains('\\'),
        "invalid relative path"
    );
    for c in rel.split('/') {
        ensure!(
            !c.is_empty()
                && c != "."
                && c != ".."
                && !c.ends_with('.')
                && !c.ends_with(' ')
                && c.len() <= 255,
            "invalid path component"
        );
        ensure!(
            !c.chars().any(|x| x.is_control() || "<>:\"|?*".contains(x)),
            "invalid character in path component"
        );
        let base = c.split('.').next().unwrap_or("").trim_end().to_uppercase();
        ensure!(
            ![
                "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$", "COM¹", "COM²", "COM³", "LPT¹",
                "LPT²", "LPT³", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
                "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9"
            ]
            .contains(&base.as_str()),
            "reserved device path"
        );
    }
    Ok(())
}
fn reject_reparse(md: &fs::Metadata) -> Result<()> {
    ensure!(!md.file_type().is_symlink(), "symlink in native unit path");
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        ensure!(
            md.file_attributes() & 0x400 == 0,
            "reparse point in native unit path"
        );
    }
    Ok(())
}
fn checked_dir(p: &Path) -> Result<()> {
    let md = fs::symlink_metadata(p)?;
    reject_reparse(&md)?;
    ensure!(
        md.is_dir() && !md.file_type().is_symlink(),
        "expected ordinary directory: {}",
        p.display()
    );
    Ok(())
}
// Virtual authoritative metadata files retain original V1 bytes and logical hashes.
fn read_unit_bytes(unit: &Path, rel: &str, limit: u64) -> Result<Vec<u8>> {
    if let Some(bytes) = unit_pack::read(unit, rel)? {
        ensure!(
            bytes.len() as u64 <= limit,
            "logical metadata exceeds read limit"
        );
        return Ok(bytes);
    }
    let f = File::open(checked_file(unit, rel)?)?;
    ensure!(
        f.metadata()?.len() <= limit,
        "logical file exceeds read limit"
    );
    let mut bytes = Vec::new();
    f.take(limit.saturating_add(1)).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= limit,
        "logical file exceeds read limit"
    );
    Ok(bytes)
}
fn read_unit_json<T: serde::de::DeserializeOwned>(unit: &Path, rel: &str) -> Result<T> {
    Ok(serde_json::from_slice(&read_unit_bytes(
        unit,
        rel,
        MAX_JSON_BYTES,
    )?)?)
}
fn unit_file_reader(unit: &Path, rel: &str) -> Result<Box<dyn Read>> {
    if let Some(bytes) = unit_pack::read(unit, rel)? {
        return Ok(Box::new(std::io::Cursor::new(bytes)));
    }
    Ok(Box::new(File::open(checked_file(unit, rel)?)?))
}
fn hash_unit_file(unit: &Path, rel: &str) -> Result<StoredFile> {
    if let Some(stored) = unit_pack::stored(unit, rel)? {
        return Ok(stored);
    }
    hash_file(&checked_file(unit, rel)?, rel)
}
fn unit_file_identity(unit: &Path, rel: &str) -> Result<String> {
    if let Some(stored) = unit_pack::stored(unit, rel)? {
        return Ok(format!("pack-record:{}:{}", stored.size, stored.sha256));
    }
    index::stat_identity(&checked_file(unit, rel)?, false)
}
fn unit_file_size(unit: &Path, rel: &str) -> Result<u64> {
    if let Some(stored) = unit_pack::stored(unit, rel)? {
        return Ok(stored.size);
    }
    Ok(fs::metadata(checked_file(unit, rel)?)?.len())
}
fn copy_unit_file(dest: &Path, dest_rel: &str, src: &Path, src_rel: &str) -> Result<StoredFile> {
    store_stream(dest, dest_rel, unit_file_reader(src, src_rel)?)
}
fn protected_unit_export_target(root: &Path, path: &Path) -> Result<(PathBuf, PathBuf)> {
    let supplied = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let parent =
        fs::canonicalize(supplied).context("export parent directory missing or inaccessible")?;
    checked_dir(&parent)?;
    let units = fs::canonicalize(root.join("units"))?;
    ensure!(
        !parent.starts_with(&units),
        "export destination is inside authoritative library units"
    );
    let name = path
        .file_name()
        .ok_or_else(|| anyhow!("export destination requires a filename"))?;
    let dest = parent.join(name);
    match fs::symlink_metadata(&dest) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
        Ok(_) => bail!("export destination already exists"),
    }
    Ok((parent, dest))
}
fn checked_file(root: &Path, rel: &str) -> Result<PathBuf> {
    validate_relative(rel)?;
    checked_dir(root)?;
    let mut p = root.to_path_buf();
    let parts: Vec<_> = rel.split('/').collect();
    for (i, part) in parts.iter().enumerate() {
        p.push(part);
        let md = fs::symlink_metadata(&p)?;
        reject_reparse(&md)?;
        if i + 1 == parts.len() {
            ensure!(md.is_file(), "expected ordinary file");
        } else {
            ensure!(md.is_dir(), "expected ordinary directory");
        }
    }
    Ok(p)
}
fn collect_source_files(root: &Path, dir: &Path, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    checked_dir(dir)?;
    for entry in fs::read_dir(dir)? {
        let ent = entry?;
        let p = ent.path();
        let md = fs::symlink_metadata(&p)?;
        reject_reparse(&md)?;
        let ft = md.file_type();
        if ft.is_dir() {
            collect_source_files(root, &p, out)?;
        } else if ft.is_file() {
            let rel = p
                .strip_prefix(root)?
                .components()
                .map(|c| {
                    c.as_os_str()
                        .to_str()
                        .ok_or_else(|| anyhow!("snapshot path is not UTF-8"))
                })
                .collect::<Result<Vec<_>>>()?
                .join("/");
            validate_relative(&rel)?;
            out.push((rel, p));
            ensure!(out.len() <= MAX_PACKAGE_ENTRIES, "too many snapshot files");
        } else {
            bail!("unsupported file type in snapshot");
        }
    }
    Ok(())
}
fn file_name(path: &Path) -> Result<String> {
    path.file_name()
        .and_then(|s| s.to_str())
        .map(str::to_owned)
        .ok_or_else(|| anyhow!("file name is not UTF-8"))
}
fn safe_extension(path: &Path) -> String {
    let ext = path.extension().and_then(|s| s.to_str()).unwrap_or("");
    if !ext.is_empty() && ext.len() <= 16 && ext.bytes().all(|b| b.is_ascii_alphanumeric()) {
        format!(".{}", ext.to_ascii_lowercase())
    } else {
        String::new()
    }
}
fn hash_file(path: &Path, rel: &str) -> Result<StoredFile> {
    let mut input = File::open(path)?;
    let mut sha = Sha256::new();
    let mut size = 0u64;
    let mut buf = vec![0u8; 1024 * 1024];
    loop {
        let n = input.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size = size
            .checked_add(n as u64)
            .ok_or_else(|| anyhow!("file too large"))?;
        ensure!(size <= MAX_PACKAGE_BYTES, "file exceeds size limit");
        sha.update(&buf[..n]);
    }
    Ok(StoredFile {
        relative_path: rel.into(),
        sha256: hex::encode(sha.finalize()),
        size,
    })
}
fn create_new(path: &Path) -> Result<File> {
    Ok(OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .with_context(|| format!("create {}", path.display()))?)
}
fn store_file(root: &Path, rel: &str, source: &Path) -> Result<StoredFile> {
    store_file_checked(root, rel, source, &|| Ok(()))
}
fn store_file_checked(root: &Path, rel: &str, source: &Path, check: &dyn Fn() -> Result<()>) -> Result<StoredFile> {
    check()?;
    let md = fs::symlink_metadata(source)?;
    ensure!(
        md.is_file() && !md.file_type().is_symlink(),
        "source must be an ordinary file"
    );
    ensure!(md.len() <= MAX_PACKAGE_BYTES, "source exceeds size limit");
    let input = File::open(source)?;
    store_stream_checked(root, rel, input, check)
}
/// Limit only newly added local attachment/snapshot bytes. Existing
/// authority, recovery, ZIP64 and transport retain their original limits.
fn html_attachment_limit(source: &Path, is_html_entry: bool) -> u64 {
    if is_html_entry || source.extension().and_then(|e| e.to_str())
        .is_some_and(|e| ["html", "htm", "xht", "xhtml"].iter().any(|kind| e.eq_ignore_ascii_case(kind)))
    { MAX_HTML_ATTACHMENT_BYTES } else { MAX_PACKAGE_BYTES }
}
struct BoundedAttachmentRead<R> { input: R, remaining: u64 }
impl<R: Read> Read for BoundedAttachmentRead<R> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if buffer.is_empty() { return Ok(0); }
        if self.remaining == 0 {
            let mut extra = [0u8; 1];
            if self.input.read(&mut extra)? != 0 {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "attachment grew beyond size limit"));
            }
            return Ok(0);
        }
        let n = buffer.len().min(self.remaining.min(usize::MAX as u64) as usize);
        let received = self.input.read(&mut buffer[..n])?;
        self.remaining -= received as u64;
        Ok(received)
    }
}
fn store_new_attachment_file(root: &Path, rel: &str, source: &Path, is_html_entry: bool, check: &dyn Fn() -> Result<()>) -> Result<StoredFile> {
    check()?;
    let md = fs::symlink_metadata(source)?;
    ensure!(md.is_file() && !md.file_type().is_symlink(), "source must be an ordinary file");
    let limit = html_attachment_limit(source, is_html_entry);
    ensure!(md.len() <= limit, "attachment exceeds size limit ({} MiB)", limit / (1024 * 1024));
    // The streaming guard independently checks growth between stat/open/copy;
    // it errors rather than treating an over-limit prefix as a full original.
    let input = BoundedAttachmentRead { input: File::open(source)?, remaining: limit };
    store_stream_checked(root, rel, input, check)
}

#[cfg(test)]
mod html_limit_tests {
    use super::*;
    #[test]
    fn local_html_admission_and_stream_growth_are_bounded() -> Result<()> {
        assert_eq!(MAX_HTML_ATTACHMENT_BYTES, 10_240 * 1024 * 1024);
        for name in ["paper.HTML", "paper.htm", "paper.xht", "paper.xhtml"] {
            assert_eq!(html_attachment_limit(Path::new(name), false), MAX_HTML_ATTACHMENT_BYTES);
        }
        assert_eq!(html_attachment_limit(Path::new("snapshot"), true), MAX_HTML_ATTACHMENT_BYTES);
        assert_eq!(html_attachment_limit(Path::new("video.mp4"), false), MAX_PACKAGE_BYTES);
        let mut exact = BoundedAttachmentRead { input: &b"abc"[..], remaining: 3 };
        let mut out = vec![];
        exact.read_to_end(&mut out)?;
        assert_eq!(&out, b"abc");
        let mut oversized = BoundedAttachmentRead { input: &b"abcd"[..], remaining: 3 };
        let mut out = vec![];
        assert!(oversized.read_to_end(&mut out).is_err());
        assert_eq!(&out, b"abc");
        Ok(())
    }
}
// Only the new UUID-named resource from this exclusive writer operation
// may be discarded; packed generated metadata lives in the staging path.
fn discard_uncommitted_generated_record(root:&Path,rel:&str)->Result<()> {
    ensure!(unit_pack::generated_metadata_path(rel),"not generated metadata");
    let staged;
    let actual=if unit_pack::is_packed(root){staged=unit_pack::staging_rel(rel);staged.as_str()}else{rel};
    fs::remove_file(checked_file(root,actual)?)?;
    Ok(())
}
fn store_bytes(root: &Path, rel: &str, bytes: &[u8]) -> Result<StoredFile> {
    store_stream(root, rel, bytes)
}
fn store_stream(root: &Path, rel: &str, input: impl Read) -> Result<StoredFile> {
    store_stream_checked(root, rel, input, &|| Ok(()))
}
fn store_stream_checked(root: &Path, rel: &str, input: impl Read, check: &dyn Fn() -> Result<()>) -> Result<StoredFile> {
    if unit_pack::is_packed(root) && unit_pack::generated_metadata_path(rel) {
        ensure!(
            unit_pack::stored(root, rel)?.is_none(),
            "immutable packed resource already exists"
        );
        let f = store_stream_physical_checked(root, &unit_pack::staging_rel(rel), input, check)?;
        return Ok(StoredFile {
            relative_path: rel.into(),
            sha256: f.sha256,
            size: f.size,
        });
    }
    store_stream_physical_checked(root, rel, input, check)
}
/// Walk resource ancestors using the same no-reparse/type rule as native
/// files. Every directory entry must be durable in its *parent* before
/// descending. Even an already-existing ancestor may be an orphan left
/// after a crash before its original parent sync; existence alone is not
/// proof of durability. This operates under the caller's exclusive native
/// writer/staging protocol, not an ambient attacker-controlled directory.
fn durable_resource_parent(root: &Path, rel: &str) -> Result<(PathBuf, PathBuf)> {
    validate_relative(rel)?;
    checked_dir(root)?;
    let mut parent = root.to_path_buf();
    let parts = rel.split('/').collect::<Vec<_>>();
    for c in &parts[..parts.len() - 1] {
        let next = parent.join(c);
        match fs::symlink_metadata(&next) {
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::create_dir(&next)?;
                durability_checkpoint("ancestor_created")?;
            }
            Err(e) => return Err(e.into()),
        }
        checked_dir(&next)?;
        // Sync parent even for an already-visible child: it could be a
        // directory from an interrupted operation, never acknowledged.
        sync_dir(&parent)?;
        durability_checkpoint("ancestor_parent_synced")?;
        checked_dir(&next)?;
        parent = next;
    }
    let target = parent.join(parts.last().unwrap());
    Ok((parent, target))
}
fn require_resource_absent(path: &Path) -> Result<()> {
    match fs::symlink_metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e.into()),
        Ok(_) => bail!("immutable resource already exists"),
    }
}
// This checkpoint is compiled out of production. Tests use a separate
// subprocess that parks at a real durability boundary, then OS-kill it.
#[cfg(not(test))]
#[inline(always)]
fn durability_checkpoint(_point: &str) -> Result<()> {
    Ok(())
}
#[cfg(test)]
fn durability_checkpoint(point: &str) -> Result<()> {
    if std::env::var("LIT_TEST_RESOURCE_DURABILITY_POINT")
        .ok()
        .as_deref()
        == Some(point)
    {
        static SEEN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let occurrence = std::env::var("LIT_TEST_RESOURCE_DURABILITY_OCCURRENCE")
            .unwrap_or_else(|_| "1".into())
            .parse::<usize>()?;
        if SEEN.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1 != occurrence {
            return Ok(());
        }
        let ready = std::env::var("LIT_TEST_RESOURCE_DURABILITY_READY")?;
        let mut f = create_new(Path::new(&ready))?;
        f.write_all(point.as_bytes())?;
        f.sync_all()?;
        loop {
            std::thread::sleep(std::time::Duration::from_secs(1));
        }
    }
    Ok(())
}
fn store_stream_physical(root: &Path, rel: &str, input: impl Read) -> Result<StoredFile> {
    store_stream_physical_checked(root, rel, input, &|| Ok(()))
}
fn store_stream_physical_checked(root: &Path, rel: &str, mut input: impl Read, check: &dyn Fn() -> Result<()>) -> Result<StoredFile> {
    check()?;
    let (parent, target) = durable_resource_parent(root, rel)?;
    require_resource_absent(&target)?;
    let temp = parent.join(format!(".staging-{}", Uuid::new_v4()));
    let result = (|| -> Result<StoredFile> {
        let mut out = create_new(&temp)?;
        let mut sha = Sha256::new();
        let mut size = 0u64;
        let mut buf = vec![0u8; 1024 * 1024];
        loop {
            check()?;
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            size = size
                .checked_add(n as u64)
                .ok_or_else(|| anyhow!("input size overflow"))?;
            ensure!(size <= MAX_PACKAGE_BYTES, "input exceeds size limit");
            sha.update(&buf[..n]);
            out.write_all(&buf[..n])?;
        }
        check()?;
        out.sync_all()?;
        drop(out);
        check()?;
        // Unique generated names under the writer lock. A crash before manifest publication
        // can leave an unreferenced immutable file, never an incomplete committed revision.
        checked_dir(&parent)?;
        require_resource_absent(&target)?;
        fs::rename(&temp, &target)?;
        sync_dir(&parent)?;
        durability_checkpoint("resource_file_parent_synced")?;
        Ok(StoredFile {
            relative_path: rel.into(),
            sha256: hex::encode(sha.finalize()),
            size,
        })
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

fn write_json_new(path: &Path, value: &impl Serialize) -> Result<()> {
    let mut file = create_new(path)?;
    let data = serde_json::to_vec_pretty(value)?;
    ensure!(
        data.len() as u64 + 1 <= MAX_JSON_BYTES,
        "JSON manifest exceeds size limit"
    );
    file.write_all(&data)?;
    file.write_all(b"\n")?;
    file.sync_all()?;
    Ok(())
}
fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let file = File::open(path)?;
    ensure!(
        file.metadata()?.len() <= MAX_JSON_BYTES,
        "JSON exceeds size limit"
    );
    Ok(serde_json::from_reader(file)?)
}
fn sync_tree_directories(path: &Path) -> Result<()> {
    for ent in fs::read_dir(path)? {
        let ent = ent?;
        if ent.file_type()?.is_dir() {
            sync_tree_directories(&ent.path())?;
        }
    }
    sync_dir(path)
}
#[cfg(unix)]
fn sync_dir(path: &Path) -> Result<()> {
    File::open(path)?.sync_all()?;
    Ok(())
}
#[cfg(not(unix))]
fn sync_dir(_path: &Path) -> Result<()> {
    Ok(())
}

#[cfg(test)]
mod reader_markup_receipt_tests {
    use super::*;

    #[test]
    fn projection_failure_keeps_exact_published_annotation_receipt() -> Result<()> {
        let dir=tempfile::tempdir()?;
        let mut lib=Library::open(dir.path().join("lib"))?;
        let unit=lib.create("PDF reader receipt")?;
        let input_path=dir.path().join("source.pdf");
        let original=b"%PDF-1.7\nimmutable original\n";
        fs::write(&input_path,original)?;
        lib.add_attachment(&unit,&input_path)?;
        let before=lib.load(&unit)?;
        let attachment=before.attachments[0].clone();
        let input=AnnotationInput{attachment_id:attachment.id.clone(),kind:"highlight".into(),
            text:"quote".into(),comment:String::new(),page:Some(0),timestamp_ms:None,
            anchor:serde_json::json!({"delta_id":null,"rect":[0.1,0.2,0.5,0.3]}),
            color:Some("#F6CB38".into())};
        // Actual SQLite fault only when publishing a newer projection: the
        // source revision must already have been durably published first.
        lib.db.execute_batch(&format!(
            "CREATE TEMP TRIGGER reject_reader_insert BEFORE INSERT ON unit_projection
                 WHEN NEW.revision>{0} BEGIN SELECT RAISE(ABORT,'reader projection test'); END;
             CREATE TEMP TRIGGER reject_reader_update BEFORE UPDATE OF revision ON unit_projection
                 WHEN NEW.revision>{0} BEGIN SELECT RAISE(ABORT,'reader projection test'); END;",
            before.revision))?;
        let check=|m:&UnitManifest|m.attachments.iter().any(|a|a.id==attachment.id
            &&a.version==attachment.version&&a.sha256==attachment.sha256);
        let receipt=lib.save_reader_markup_receipt(&unit,None,input.clone(),check)?;
        assert!(receipt.changed&&receipt.projection_warning.is_some());
        assert_eq!(receipt.manifest.revision,before.revision+1);
        assert_eq!(receipt.manifest.annotations.len(),1);
        let saved=receipt.annotation_id;
        assert_eq!(receipt.manifest.annotations[0].id,saved);
        let actual=lib.load_revision(&unit,receipt.manifest.revision)?;
        assert_eq!(actual.annotations[0].id,saved);
        assert_eq!(fs::read(lib.verified_attachment_path(&unit,&attachment.id)?)?,original);
        drop(lib); // drops TEMP triggers, re-open repairs the dirty index
        let mut lib=Library::open(dir.path().join("lib"))?;
        let unchanged=lib.save_reader_markup_receipt(&unit,Some(&saved),input.clone(),check)?;
        assert!(!unchanged.changed&&unchanged.projection_warning.is_none());
        assert_eq!(unchanged.annotation_id,saved);
        assert_eq!(unchanged.manifest.annotations.len(),1);
        let mut recolor=input;recolor.color=Some("#112233".into());
        let changed=lib.save_reader_markup_receipt(&unit,Some(&saved),recolor,check)?;
        assert!(changed.changed&&changed.projection_warning.is_none());
        assert_eq!(changed.annotation_id,saved);
        assert_eq!(changed.manifest.annotations.len(),1);
        assert_eq!(changed.manifest.revision,actual.revision+1);
        Ok(())
    }
}
