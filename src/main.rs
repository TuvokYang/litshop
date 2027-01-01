mod continuation;
mod pdf_commands;
mod plugin_review_commands;
mod study_commands;
use anyhow::{anyhow, bail, ensure, Context, Result};
use clap::{Parser, Subcommand};
use litshop_core::Library;
use std::{
    env, fs,
    net::SocketAddr,
    path::{Path, PathBuf},
};

#[derive(Parser)]
#[command(
    name = "litshop",
    version,
    about = "Local-first literature library and .lit portable units"
)]
struct Cli {
    #[arg(long, env = "LIT_LIBRARY", global = true)]
    library: Option<PathBuf>,
    #[command(subcommand)]
    command: Command,
}
#[derive(Clone, Copy, clap::ValueEnum)]
enum DesktopField {
    Title,
    Creator,
    Year,
    ItemType,
    AttachmentStatus,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum DesktopDirection {
    Ascending,
    Descending,
}

#[derive(Subcommand)]
enum Command {
    /// Manually summarize a research conversation; review before preserving an immutable checkpoint.
    ContextCompact { #[arg(long,default_value_t=1)] keep_recent:usize },
    /// Report owner-local MXC prerequisites without launching a sandbox or opening a library.
    MxcStatus,
    /// Independent study projects, associations and durable task plans.
    Study {
        #[command(subcommand)]
        command: study_commands::StudyCommand,
    },
    /// Create/open a native library and rebuild its index.
    Init,
    /// Create a new self-contained literature unit.
    New { title: String },
    /// List literature units.
    List,
    /// Return a bounded, ordered library viewport; reuse returned next cursor.
    ListPage {
        #[arg(long, default_value_t = 200)]
        limit: usize,
        #[arg(long)]
        cursor: Option<PathBuf>,
    },
    /// Return a true globally sorted, generation-bound desktop library page.
    DesktopPage {
        #[arg(long, value_enum, default_value = "title")]
        field: DesktopField,
        #[arg(long, value_enum, default_value = "ascending")]
        direction: DesktopDirection,
        /// Optional exact stable collection ID.
        #[arg(long)]
        collection: Option<String>,
        #[arg(long, default_value_t = 200, value_parser = clap::value_parser!(u32).range(1..=1000))]
        limit: u32,
        #[arg(long)]
        cursor: Option<PathBuf>,
    },
    /// List a bounded Trash page without exposing deleted units in ordinary search/list views.
    ListDeletedPage {
        #[arg(long, default_value_t = 100, value_parser = clap::value_parser!(u32).range(1..=1000))]
        limit: u32,
        /// Reuse the previous page's next unit ID; no physical erasure is available.
        #[arg(long)]
        after: Option<String>,
    },
    /// Return a bounded page of true search results.
    SearchPage {
        query: String,
        #[arg(long, default_value_t = 200)]
        limit: usize,
        #[arg(long)]
        cursor: Option<PathBuf>,
    },
    /// Prepare metadata quickly, then complete up to a fixed number of full-text index units.
    IndexPrepare {
        #[arg(long, default_value_t = 1000)]
        batch: usize,
        #[arg(long, default_value_t = 1)]
        steps: u32,
    },
    /// Show a unit manifest.
    Show {
        id: String,
        #[arg(long)]
        revision: Option<u64>,
    },
    /// Restore a retained revision as a new revision (no history overwritten).
    RestoreRevision { id: String, revision: u64 },
    /// Move a unit to a tombstoned state, preserving files and history.
    Delete {
        id: String,
        #[arg(long)]
        confirm: bool,
    },
    /// Search metadata and notes.
    Search { query: String },
    /// Search typed metadata, notes, annotations and extracted text with source locations.
    SearchAdvanced {
        request: PathBuf,
        /// Match the entire supplied text as one exact case-insensitive literal phrase.
        #[arg(long)]
        literal_phrase: bool,
    },
    /// Inspect incremental index refresh statistics (new/changed/reused units).
    IndexStats,
    /// Rebuild an enabled optional absence certificate from complete committed search rows.
    IndexRefreshNegative,
    /// Inspect exact attachment source coverage and incomplete extraction reasons, separately from native data integrity.
    IndexSourceCoverage { id: Option<String> },
    /// List exact native plaintext projection continuations (derived, not sync authority).
    IndexPlaintextPending,
    /// Advance one reviewed exact plaintext cursor by a bounded UTF-8 source range.
    IndexPlaintextAdvance {
        cursor: PathBuf,
        #[arg(long, default_value_t = 1048576)]
        max_bytes: u64,
    },
    /// List exact native HTML/EPUB/subtitle continuation cursors (derived only).
    IndexSemanticPending,
    /// Advance one exact typed source cursor by a bounded semantic record budget.
    IndexSemanticAdvance {
        cursor: PathBuf,
        #[arg(long, default_value_t = 33554432)]
        max_bytes: u64,
        #[arg(long, default_value_t = 1000)]
        max_records: u32,
    },
    /// Continue verified local source cursors without remote access or cursor file management.
    IndexContinue {
        /// Restrict work to one native literature unit, otherwise all eligible local cursors.
        #[arg(long)]
        unit: Option<String>,
        #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u32).range(0..=128))]
        plaintext_steps: u32,
        #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u32).range(0..=128))]
        semantic_steps: u32,
        /// Optional PDF receipt transactions; zero retains existing tasks unchanged.
        #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(u32).range(0..=128))]
        pdf_steps: u32,
        #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u32).range(1..=64))]
        pdf_pages_per_step: u32,
        #[arg(long, env = "LIT_PDFIUM_PATH")]
        pdfium: Option<PathBuf>,
        #[arg(long, env = "LIT_TESSERACT_PATH")]
        tesseract: Option<PathBuf>,
        #[arg(long, env = "LIT_TESSDATA_DIR")]
        tessdata: Option<PathBuf>,
        #[arg(long, default_value = "eng", value_delimiter = '+')]
        ocr_languages: Vec<String>,
    },
    /// Inspect disposable local verification receipts, never remote state.
    VerificationCacheStatus,
    /// Consolidate recognized legacy receipt JSONs without trusting any old receipt.
    VerificationCacheConsolidate {
        #[arg(long)]
        confirm: bool,
    },
    /// Quarantine the disposable verification-cache database and start a fresh cache.
    VerificationCacheReset {
        #[arg(long)]
        confirm: bool,
    },
    /// Preview metadata changes against immutable revisions.
    MetadataPreview { patch: PathBuf, ids: Vec<String> },
    /// Inspect the effective canonical scholarly fields, including imports and explicit clears.
    BibliographicFields { id: String },
    /// Preview typed scholarly field edits; omitted fields stay unchanged, JSON null explicitly clears.
    /// Output is a reviewed metadata-change array suitable for metadata-apply --confirm.
    BibliographicPreview { id: String, patch: PathBuf },
    /// Apply previously reviewed changes, rejecting stale previews.
    MetadataApply {
        preview: PathBuf,
        #[arg(long)]
        confirm: bool,
    },
    /// List duplicate metadata candidates.
    Duplicates,
    /// Preview a duplicate merge without modifying the library.
    MergePreview {
        target: String,
        sources: Vec<String>,
    },
    /// Apply a previously reviewed duplicate merge, preserving source history.
    MergeApply {
        preview: PathBuf,
        #[arg(long)]
        confirm: bool,
    },
    /// Copy an immutable file into a literature unit.
    Attach { id: String, file: PathBuf },
    /// Add a webpage snapshot (the directory must contain its entry HTML).
    Snapshot { id: String, directory: PathBuf },
    /// Add a plain-text/Markdown note.
    Note { id: String, text: String },
    /// Add a typed rich note document with its owned resource files.
    RichNoteAdd {
        id: String,
        document: PathBuf,
        #[arg(long = "resource", value_name = "ID=PATH")]
        resources: Vec<String>,
    },
    /// Update a typed rich note using an explicit prior note revision.
    RichNoteUpdate {
        id: String,
        note_id: String,
        expected_revision: u64,
        document: PathBuf,
        #[arg(long = "resource", value_name = "ID=PATH")]
        resources: Vec<String>,
    },
    /// Retrieve the native structured rich note document.
    RichNoteShow { id: String, note_id: String },
    /// Find exact reverse links to a native item/note/source using bounded, resumable traversal.
    NoteBacklinks { query: PathBuf },
    /// Rebuild the derived reverse-note projection in the existing main SQLite database.
    NoteBacklinksRebuild,
    /// Revalidate a returned backlink against current authoritative note bytes before navigating.
    NoteBacklinkVerify { hit: PathBuf },
    /// Parse CommonMark/GFM or exact lossless note envelope into a typed note document.
    NoteMarkdownParse {
        input: PathBuf,
        #[arg(long, default_value = "Imported note")]
        title: String,
        #[arg(long)]
        lossless: bool,
    },
    /// Export a rich note as human-readable Markdown or exact lossless envelope.
    RichNoteMarkdown {
        id: String,
        note_id: String,
        #[arg(long)]
        lossless: bool,
    },
    /// Export one selected rich note with its verified images to a new static HTML file.
    RichNoteHtml {
        id: String,
        note_id: String,
        output: PathBuf,
    },
    /// Store an independent annotation; never modifies the attachment.
    Annotate {
        id: String,
        attachment_id: String,
        text: String,
        #[arg(long)]
        page: Option<u32>,
        #[arg(long)]
        timestamp_ms: Option<u64>,
        #[arg(long, default_value = "comment")]
        kind: String,
    },
    /// Store a separate PDF/attachment display change resource.
    AddDelta {
        id: String,
        attachment_id: String,
        path: PathBuf,
    },
    /// Materialize a read-only viewing copy instead of the original.
    ReadonlyCopy {
        id: String,
        attachment_id: String,
        directory: PathBuf,
    },
    /// Start an external PDF edit session. Open the readonly copy and Save As into the supplied folder.
    ExternalPrepare { id: String, attachment_id: String },
    /// Verify the disposable external-reader original copy and Save As session.
    ExternalInspect { session: PathBuf },
    /// Capture stable PDF files from a previously authorized session's Save As folder.
    ExternalCapture { session: PathBuf },
    /// Monitor a previously authorized session for new stable saved PDFs (Ctrl+C to stop).
    ExternalWatch {
        session: PathBuf,
        #[arg(long, default_value_t = 2)]
        interval_seconds: u64,
    },
    /// Verify original files and unit history.
    Verify { id: String },
    /// Export one complete self-contained .lit file.
    Export { id: String, output: PathBuf },
    /// Restore/import a .lit file.
    Import { input: PathBuf },
    /// Restore a standalone unit directory.
    RecoverUnit { directory: PathBuf },
    /// Review an interrupted import's current verified authority, or explicitly recover after review.
    ResolveImportRecovery {
        id: String,
        /// Adopt the current fully verified authority with this exact reviewed inventory SHA.
        #[arg(long, conflicts_with = "unpublished_collision")]
        accept_current_sha256: Option<String>,
        /// Verify and retain both intact authorities of a pre-rename collision.
        #[arg(long)]
        unpublished_collision: bool,
    },
    /// Export a verified complete library snapshot (including tombstones, excluding credentials).
    BackupLibrary { destination: PathBuf },
    /// Verify every unit of a standalone library snapshot.
    VerifyBackup { snapshot: PathBuf },
    /// Restore a snapshot to a new library directory, never overwrite an existing library.
    RestoreBackupNew {
        snapshot: PathBuf,
        destination: PathBuf,
    },
    /// Restore or fast-forward snapshot units in this library; conflicting histories are retained.
    RestoreBackupInto {
        snapshot: PathBuf,
        #[arg(long)]
        confirm: bool,
    },
    /// Rebuild derived SQLite data from the native units.
    RebuildIndex,
    /// Convert a Zotero directory or database read-only.
    ImportZotero {
        source: PathBuf,
        /// Explicit trusted PDFium runtime for native rectangular Zotero annotation geometry.
        #[arg(long, env = "LIT_PDFIUM_PATH")]
        pdfium: Option<PathBuf>,
        /// Authorize this explicit Zotero attachments: relative base mapping.
        #[arg(long)]
        linked_base: Option<PathBuf>,
        /// Explicitly approved linked-file root(s), not any path from the source DB.
        #[arg(long = "allow-linked-root")]
        approved_linked_roots: Vec<PathBuf>,
    },
    /// Resolve manuscript Zotero item URIs against a read-only source snapshot and migrated native units.
    ResolveZoteroCitationUris { source: PathBuf, request: PathBuf },
    /// Publish a complete .lit archive to an encrypted WebDAV revision.
    DavPush {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long, default_value_t = 64)]
        chunk_mib: usize,
        /// Required to advance an already-existing differing remote archive.
        #[arg(long)]
        expected_remote_plan: Option<String>,
    },
    /// Inspect the authenticated WebDAV revision before updating it.
    DavHead {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Restore a complete encrypted .lit archive from WebDAV.
    DavPull {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Publish a unit by changed immutable files, not by re-uploading the complete archive.
    DavPushUnit {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long, default_value_t = 64)]
        chunk_mib: usize,
        #[arg(long)]
        expected_remote_plan: Option<String>,
        /// Rehash all retained files before publication (explicit forensic verification).
        #[arg(long)]
        full_verify: bool,
    },
    /// Inspect the authenticated file-granular remote manifest.
    DavHeadUnit {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Restore a file-granular remote unit without overwriting a conflicting local history.
    DavPullUnit {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        /// Retrieve a complete independent recovery directory even if a local version exists.
        #[arg(long)]
        full: bool,
        /// Exact authenticated previous remote plan for packed suffix-only recovery.
        #[arg(long)]
        prior_plan: Option<String>,
    },
    /// Convert an existing legacy unit to the packed layout, preserving the complete original.
    MigrateUnitPack {
        id: String,
        #[arg(long)]
        confirm: bool,
    },
    /// Deep-check every remote encrypted chunk and whole file of a committed native unit.
    DavScrub {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Read-only inventory and preview: copy small authenticated remote metadata objects into containers.
    DavCompactPlan {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long, default_value_t = 64)]
        container_mib: usize,
        /// Explicitly review upgrade to the paged-map/direct-tail format gate.
        /// Older clients must be isolated/upgraded before publishing the plan.
        #[arg(long)]
        paged: bool,
    },
    /// Execute a reviewed V3 compaction copy plan. Does not reclaim/delete any source path.
    DavCompactExecute {
        plan: PathBuf,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        confirm: bool,
        /// Required for the explicitly reviewed paged-map upgrade.
        #[arg(long)]
        old_clients_isolated: bool,
    },
    /// Read-only exact inventory for one combined direct/legacy copy-only maintenance publication.
    DavCombinedPlan {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long, default_value_t = 64)]
        container_mib: usize,
    },
    /// Publish one reviewed combined storage map on an already upgraded unit. No deletions.
    DavCombinedExecute {
        plan: PathBuf,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        confirm: bool,
    },
    /// Deep-check a unit's authenticated relocation map and both copies.
    DavCompactInspect {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Read-only historical reference proof; not a deletion or reclaim plan.
    DavRetentionInspect {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Read-only authenticated per-unit compactability evidence and any eligible review plan.
    DavCompactability {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long, default_value_t = 64, value_parser = clap::value_parser!(u32).range(1..=64))]
        container_mib: u32,
    },
    /// Review a copy-only ancestry archive plan; no publication or deletion.
    DavAncestryPlan {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long, default_value_t = 64, value_parser = clap::value_parser!(u32).range(1..=64))]
        container_mib: u32,
    },
    /// Stage exact historical ciphertext using a reviewed immutable plan.
    DavAncestryStage {
        plan: PathBuf,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        confirm: bool,
    },
    /// Independently verify a staged ancestry archive without changing live storage.
    DavAncestryVerify {
        id: String,
        archive_id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Review the exact activation of a previously staged archive, without publication or deletion.
    DavAncestryActivatePlan {
        id: String,
        archive_id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Review a separately authenticated repair of an interrupted ancestry gate activation.
    DavAncestryGateRepairPlan {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Execute a reviewed ancestry activation or repair; retains all old source objects.
    DavAncestryActivate {
        plan: PathBuf,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        confirm: bool,
        /// Explicitly attest that old clients have been isolated from this unit.
        #[arg(long)]
        old_clients_isolated: bool,
    },
    /// Inspect exactly the archived ancestor originals eligible for separately reviewed gate5 maintenance.
    DavAncestryReclaimPlan {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Write an independent encrypted, offline-verifiable gate5 history backup. No remote deletion.
    DavAncestryReclaimBackup {
        plan: PathBuf,
        backup: PathBuf,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Independently verify an ancestry reclaim backup without WebDAV.
    DavAncestryReclaimVerify { plan: PathBuf, backup: PathBuf },
    /// Recover and verify the exact reviewed plan embedded in an encrypted standalone ancestry backup.
    DavAncestryReclaimBackupPlan { backup: PathBuf },
    /// Restore an exact independently verified retained revision from the offline ancestry backup.
    DavAncestryReclaimRestore {
        plan: PathBuf,
        backup: PathBuf,
        revision: String,
        destination: PathBuf,
    },
    /// Explicitly reclaim only the exact reviewed duplicate archived roots/pages; requires independent backup and durable journal.
    DavAncestryReclaimExecute {
        plan: PathBuf,
        backup: PathBuf,
        journal: PathBuf,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        confirm: bool,
        #[arg(long)]
        old_clients_isolated: bool,
    },
    /// Preview exact redundant source objects already covered by an authenticated relocation map.
    DavReclaimPlan {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Create a separate encrypted, independently verifiable backup before any reclaim.
    DavReclaimBackup {
        plan: PathBuf,
        backup: PathBuf,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Verify a reviewed reclaim backup without depending on WebDAV availability.
    DavReclaimVerify { plan: PathBuf, backup: PathBuf },
    /// Recover the authenticated reviewed plan from a self-contained encrypted reclaim backup.
    DavReclaimBackupPlan { backup: PathBuf },
    /// Restore the exact chosen transport revision from the standalone backup to a new directory.
    DavReclaimRestore {
        plan: PathBuf,
        backup: PathBuf,
        revision: String,
        destination: PathBuf,
    },
    /// Explicit maintenance: reclaim only authenticated duplicate source objects, never history.
    DavReclaimExecute {
        plan: PathBuf,
        backup: PathBuf,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        /// Operator confirms all old/out-of-protocol clients have been isolated.
        #[arg(long)]
        old_clients_isolated: bool,
        /// Confirm the exact reviewed deletion plan and independent verified backup.
        #[arg(long)]
        confirm: bool,
    },
    /// Preview exact committed direct containers for copy-only consolidation; no deletion.
    DavDirectConsolidatePlan {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long, default_value_t = 64)]
        container_mib: usize,
    },
    /// Publish an authenticated direct-container consolidation map and immutable bundles.
    DavDirectConsolidateExecute {
        plan: PathBuf,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        confirm: bool,
        #[arg(long)]
        old_clients_isolated: bool,
    },
    /// Preview a fully authenticated gate-only completion after loss of the local consolidation journal.
    DavDirectGateRepairPlan {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Explicitly finish only an authenticated partial gate3/root3 publish; never delete source data.
    DavDirectGateRepairExecute {
        plan: PathBuf,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        confirm: bool,
        #[arg(long)]
        old_clients_isolated: bool,
    },
    /// Preview exactly redundant direct-container copies; never obsolete history.
    DavDirectReclaimPlan {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Back up the complete authenticated committed history before direct-container reclaim.
    DavDirectReclaimBackup {
        plan: PathBuf,
        backup: PathBuf,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Verify full direct-source reconstruction with the standalone backup, offline.
    DavDirectReclaimVerify { plan: PathBuf, backup: PathBuf },
    /// Reclaim only exact direct-container duplicates after full independent proof and fencing.
    DavDirectReclaimExecute {
        plan: PathBuf,
        backup: PathBuf,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        confirm: bool,
        #[arg(long)]
        old_clients_isolated: bool,
    },
    /// Explicitly repair selected corrupt remote files without altering earlier revisions.
    DavRepair {
        id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        expected_remote_plan: String,
        #[arg(long = "path", required = true)]
        paths: Vec<String>,
        #[arg(long, default_value_t = 64)]
        chunk_mib: usize,
        #[arg(long)]
        confirm: bool,
    },
    /// Discover independently authenticated remote units; not a library-transaction snapshot.
    DavDiscover {
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Explicitly create a separate, new plaintext WebDAV library.
    DavInitPlaintext {
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        confirm: bool,
    },
    /// Test strict WebDAV conditionals and locking on an isolated random probe path.
    DavProbe {
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        confirm: bool,
    },
    /// Preview or recover every authenticated published unit to an independent native library.
    DavRecoverAll {
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        /// Explicitly execute after reviewing discovery.
        #[arg(long)]
        execute: bool,
        /// Recover healthy units even when discovery reports missing/unpublished/bad units.
        #[arg(long)]
        allow_partial: bool,
        /// Bounded automatic plaintext continuation steps (4MiB each); 0 leaves explicitly pending.
        #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u32).range(0..=128))]
        plaintext_steps: u32,
        /// Bounded automatic HTML/EPUB/subtitle steps (32MiB/1000 records each); 0 leaves explicitly pending.
        #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u32).range(0..=128))]
        semantic_steps: u32,
        /// Bounded PDF receipt transactions (0 leaves explicit pending work).
        #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u32).range(0..=128))]
        pdf_steps: u32,
        #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u32).range(1..=64))]
        pdf_pages_per_step: u32,
        /// Verified PDFium runtime for rebuilding full-text page indexes.
        #[arg(long, env = "LIT_PDFIUM_PATH")]
        pdfium: Option<PathBuf>,
        /// Explicit trusted Tesseract executable for scanned pages.
        #[arg(long, env = "LIT_TESSERACT_PATH")]
        tesseract: Option<PathBuf>,
        #[arg(long, env = "LIT_TESSDATA_DIR")]
        tessdata: Option<PathBuf>,
        #[arg(long, default_value = "eng", value_delimiter = '+')]
        ocr_languages: Vec<String>,
    },
    /// Inspect the authenticated atomic catalog and exact immutable unit references.
    CatalogHead {
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        historical: Option<String>,
    },
    /// Rebuild a new coherent catalog from independently authenticated heads
    /// after restoring all units/control. Does not recreate lost atomic history.
    CatalogRebuild {
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        confirm: bool,
    },
    /// Publish an atomic library catalog after committing selected local immutable unit versions.
    CatalogPublish {
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        expected_catalog: Option<String>,
        #[arg(long = "unit")]
        units: Vec<String>,
        /// Select every local unit (including retained tombstones).
        #[arg(long)]
        all: bool,
        #[arg(long)]
        confirm: bool,
        #[arg(long, default_value_t = 64)]
        chunk_mib: usize,
    },
    /// Preview or recover the exact consistent library catalog, not mutable unit HEADs.
    CatalogRestore {
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        historical: Option<String>,
        #[arg(long)]
        execute: bool,
    },
    /// Compute a durable-baseline library sync preview. Does not upload or apply units.
    SyncPreview {
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Inspect device baseline, pending transaction phase and scrub cadence.
    SyncStatus {
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Abandon an exact retained transaction, without removing any evidence or remote versions.
    SyncAbandon {
        transaction_id: String,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        confirm: bool,
    },
    /// Archive and reset the local device baseline, never delete data or remote versions.
    SyncResetDevice {
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        expected_identity: String,
        #[arg(long)]
        confirm: bool,
    },
    /// Configure persisted read-only catalog integrity verification cadence.
    SyncScrubInterval {
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        days: u32,
    },
    /// Verify every file in a frozen authenticated catalog when due (or explicitly forced).
    SyncScrubLibrary {
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long)]
        force: bool,
    },
    /// Bind reviewed merged units to their exact refreshed remote plan and local tree.
    /// Execute still independently checks complete native merge provenance.
    SyncMergeApprovals {
        preview: PathBuf,
        #[arg(long = "unit", required = true)]
        units: Vec<String>,
        #[arg(long)]
        confirm: bool,
    },
    /// Review stable-ID organization merge conflicts against the saved sync preview.
    /// Repeat with partial choices to discover additional structural conflicts.
    SyncOrganizationPreview {
        preview: PathBuf,
        #[arg(long)]
        choices: Option<PathBuf>,
    },
    /// Bind exact reviewed organization merge and explicit choices for execution.
    SyncOrganizationApprove {
        preview: PathBuf,
        reviewed: PathBuf,
        #[arg(long)]
        choices: Option<PathBuf>,
        #[arg(long)]
        confirm: bool,
    },
    /// Execute exactly a reviewed sync plan; preserve prior catalog until uploads verify.
    SyncExecute {
        preview: PathBuf,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long, default_value_t = 64)]
        chunk_mib: usize,
        #[arg(long)]
        merged_approvals: Option<PathBuf>,
        /// Explicitly choose one complete organization snapshot if both devices changed it.
        #[arg(long,value_parser=["local","remote"])]
        organization_choice: Option<String>,
        /// Replay a reviewed per-definition semantic organization merge.
        #[arg(long, conflicts_with = "organization_choice")]
        organization_merge: Option<PathBuf>,
        #[arg(long)]
        confirm: bool,
    },
    /// Resume an interrupted, previously approved durable sync transaction.
    SyncResume {
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
        #[arg(long, default_value_t = 64)]
        chunk_mib: usize,
        #[arg(long)]
        confirm: bool,
    },
    /// Stage the exact authenticated remote branch for conflict review, never overwrite local.
    SyncStageConflict {
        preview: PathBuf,
        unit: String,
        destination: PathBuf,
        #[arg(long, env = "LIT_DAV_URL")]
        url: String,
        #[arg(long, env = "LIT_DAV_USER")]
        username: Option<String>,
    },
    /// Preview semantic changes between native histories, using verified common ancestry.
    UnitMergePreview {
        id: String,
        remote_directory: PathBuf,
    },
    /// Resolve every reviewed three-way conflict and preserve both native histories.
    UnitMergeApply {
        preview: PathBuf,
        remote_directory: PathBuf,
        choices: PathBuf,
        #[arg(long)]
        confirm: bool,
    },
    /// Capture scholarly metadata and an authorized offline HTML snapshot.
    CaptureHtml {
        input: PathBuf,
        #[arg(long)]
        url: Option<String>,
    },
    /// Build an offline translator input from actual HTML and explicitly requested CSS selectors.
    TranslatorInputHtml {
        input: PathBuf,
        #[arg(long)]
        url: String,
        #[arg(long = "selector")]
        selectors: Vec<String>,
        #[arg(long = "selected-id")]
        selected_ids: Vec<String>,
        /// Produce a detection-only request; translation code is not invoked.
        #[arg(long)]
        detect_only: bool,
    },
    /// Import RIS, BibTeX, CSL JSON, EndNote, MODS, Zotero RDF or Citavi Exchange bibliography.
    ImportBibliography { input: PathBuf },
    /// Inspect a persisted metadata-only batch operation without retrying or changing authority.
    MetadataBatchInspect { operation_id: String },
    /// Explicitly resume an interrupted metadata-only bibliography batch using its original input.
    MetadataBatchRetry {
        input: PathBuf,
        operation_id: String,
        /// Zero-based starting record ordinal from the interrupted operation.
        start: usize,
        /// Exact record count of the original bounded batch (1–64).
        #[arg(value_parser = clap::value_parser!(u32).range(1..=64))]
        count: u32,
        #[arg(long)]
        confirm: bool,
    },
    /// Export exact selected native bibliographic records in a portable citation format (stdout).
    ExportBibliography {
        #[arg(long,value_parser=["csl-json","ris","bibtex","biblatex","bibtex-classic","endnote"])]
        format: String,
        /// Explicitly include private native notes. Default exports bibliographic metadata only.
        #[arg(long)]
        include_notes: bool,
        #[arg(required = true)]
        ids: Vec<String>,
    },
    /// View authoritative local organization definitions/revision, including empty folders.
    Organization,
    /// Create a stable empty or populated collection definition, independent of titles/paths.
    CollectionCreate {
        expected_revision: u64,
        name: String,
        #[arg(long)]
        parent: Option<String>,
    },
    /// Rename a stable collection definition at an exact organization revision.
    CollectionRename {
        expected_revision: u64,
        id: String,
        name: String,
    },
    /// Move a stable collection. Omit parent for top-level.
    CollectionMove {
        expected_revision: u64,
        id: String,
        #[arg(long)]
        parent: Option<String>,
    },
    /// Change a unit's membership at its exact native revision.
    CollectionMembership {
        unit_id: String,
        expected_unit_revision: u64,
        collection_id: String,
        #[arg(long)]
        remove: bool,
    },
    /// Save typed search definition, including actual query fields.
    SavedSearchCreate {
        expected_revision: u64,
        name: String,
        query: PathBuf,
    },
    /// Run a saved search by stable ID.
    SavedSearchRun { id: String },
    /// Capture a user-authorized HTML/metadata request into an independent literature unit.
    CaptureJson { input: PathBuf },
    /// Start the local browser Connector service. Supply secret with LIT_CONNECTOR_TOKEN.
    Connector {
        #[arg(long, default_value_t = 23120)]
        port: u16,
    },
    /// Resolve a public bibliographic identifier and save its metadata.
    ResolveIdentifier {
        #[arg(value_parser=["doi","isbn","pmid","arxiv"])]
        kind: String,
        value: String,
        /// Parse an explicitly supplied local registry response (no network).
        #[arg(long, requires = "response", value_parser=["crossref","datacite","open-library","pubmed","arxiv"])]
        provider: Option<String>,
        /// Local registry response JSON/XML, at most 16 MiB.
        #[arg(long, requires = "provider")]
        response: Option<PathBuf>,
    },
    /// Fetch an explicitly chosen RSS/Atom feed and preview entries.
    FeedPreview { url: String },
    /// Register a user-chosen feed (does not fetch automatically).
    FeedSubscribe {
        url: String,
        #[arg(long)]
        title: Option<String>,
    },
    /// List device-local RSS/Atom subscriptions.
    FeedList,
    /// Fetch only the explicitly configured feed, respecting ETag and enabled state.
    FeedRefresh { id: String },
    /// List stored feed entries.
    FeedEntries {
        id: String,
        #[arg(long)]
        unread_only: bool,
    },
    /// Mark a feed entry read or unread.
    FeedMark {
        id: String,
        entry_id: String,
        #[arg(long)]
        unread: bool,
    },
    /// Enable or disable a persisted feed.
    FeedEnable {
        id: String,
        #[arg(long)]
        disabled: bool,
    },
    /// Import one stored feed entry idempotently into the native library.
    FeedImport { id: String, entry_id: String },
    /// Render a PDF page to a new image using the native PDFium engine.
    PdfRender {
        input: PathBuf,
        output: PathBuf,
        #[arg(long, default_value_t = 1)]
        page: u32,
        #[arg(long, default_value_t = 1200)]
        width: u32,
        #[arg(long, env = "LIT_PDFIUM_PATH")]
        pdfium: Option<PathBuf>,
    },
    /// Inspect PDF page dimensions and rotation.
    PdfInfo {
        input: PathBuf,
        #[arg(long, env = "LIT_PDFIUM_PATH")]
        pdfium: Option<PathBuf>,
    },
    /// Search actual text and page geometry inside a PDF.
    PdfSearch {
        input: PathBuf,
        query: String,
        #[arg(long, env = "LIT_PDFIUM_PATH")]
        pdfium: Option<PathBuf>,
    },
    /// Extract page text from an immutable PDF attachment into a derived source index.
    PdfIndex {
        id: String,
        attachment_id: String,
        #[arg(long, env = "LIT_PDFIUM_PATH")]
        pdfium: Option<PathBuf>,
        #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u32).range(0..=128))]
        steps: u32,
        #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u32).range(1..=64))]
        pages_per_step: u32,
    },
    /// OCR the scanned pages of an immutable PDF and rebuild its derived text index.
    PdfOcrIndex {
        id: String,
        attachment_id: String,
        #[arg(long)]
        tesseract: PathBuf,
        #[arg(long)]
        tessdata: Option<PathBuf>,
        #[arg(long = "language", default_value = "eng")]
        languages: Vec<String>,
        #[arg(long, default_value_t = 300)]
        dpi: u16,
        #[arg(long)]
        force: bool,
        #[arg(long, env = "LIT_PDFIUM_PATH")]
        pdfium: Option<PathBuf>,
        #[arg(long, default_value_t = 128, value_parser = clap::value_parser!(u32).range(0..=128))]
        steps: u32,
        #[arg(long, default_value_t = 1, value_parser = clap::value_parser!(u32).range(1..=64))]
        pages_per_step: u32,
    },
    /// Inspect the exact durable PDF task queue without performing extraction.
    IndexPdfPending,
    /// Prepare a verified PDF/OCR task with an explicitly selected extraction policy.
    IndexPdfStart {
        id: String,
        attachment_id: String,
        #[arg(long, env = "LIT_PDFIUM_PATH")]
        pdfium: Option<PathBuf>,
        #[arg(long, env = "LIT_TESSERACT_PATH")]
        tesseract: Option<PathBuf>,
        #[arg(long, env = "LIT_TESSDATA_DIR")]
        tessdata: Option<PathBuf>,
        #[arg(long = "language", default_value = "eng")]
        languages: Vec<String>,
        #[arg(long, default_value_t = 300)]
        dpi: u16,
        #[arg(long)]
        force: bool,
    },
    /// Advance one exact durable PDF task using a bounded page budget.
    IndexPdfAdvance {
        cursor: PathBuf,
        #[arg(long, env = "LIT_PDFIUM_PATH")]
        pdfium: Option<PathBuf>,
        #[arg(long, env = "LIT_TESSERACT_PATH")]
        tesseract: Option<PathBuf>,
        #[arg(long, env = "LIT_TESSDATA_DIR")]
        tessdata: Option<PathBuf>,
        #[arg(long, default_value_t = 16, value_parser = clap::value_parser!(u32).range(1..=64))]
        max_pages: u32,
    },
    /// Reset derived PDF receipts only; retain authoritative human corrections.
    IndexPdfReset {
        id: String,
        attachment_id: String,
        #[arg(long)]
        confirm: bool,
    },
    /// Publish an explicit human correction using a reviewed current unit revision.
    OcrCorrectionStore {
        id: String,
        attachment_id: String,
        page: u32,
        text_file: PathBuf,
        #[arg(long)]
        expected_revision: u64,
        #[arg(long)]
        confirm: bool,
    },
    /// Run an explicitly selected translator in preview-only worker; no saving, no network.
    TranslatorPreview {
        source: PathBuf,
        input: PathBuf,
        #[arg(long, default_value = "node")]
        node: PathBuf,
        #[arg(long)]
        trusted: bool,
    },
    /// Validate a translator result and explicit authorized attachment resource map.
    TranslatorValidate { result: PathBuf, resources: PathBuf },
    /// Commit reviewed translator drafts and authorized local resources.
    TranslatorApply {
        result: PathBuf,
        resources: PathBuf,
        #[arg(long)]
        confirm: bool,
    },
    /// Reset one authoritative human OCR correction, retaining its revision history.
    OcrCorrectionReset {
        id: String,
        attachment_id: String,
        version: u64,
        page: u32,
        expected_revision: u64,
        #[arg(long)]
        confirm: bool,
    },
    /// Compare an original and external saved PDF; report independently renderable change evidence.
    PdfDiff {
        original: PathBuf,
        edited: PathBuf,
        #[arg(long, env = "LIT_PDFIUM_PATH")]
        pdfium: Option<PathBuf>,
    },
    /// Export standard PDF annotations in a separate PDF, never modify the original.
    PdfExportAnnotations {
        original: PathBuf,
        output: PathBuf,
        annotations: PathBuf,
        #[arg(long, env = "LIT_PDFIUM_PATH")]
        pdfium: Option<PathBuf>,
    },
    /// Generate a hash-verified resolution-specific visual patch or explicit full-display fallback.
    PdfVisualDelta {
        original: PathBuf,
        edited: PathBuf,
        output: PathBuf,
        #[arg(long, default_value_t = 1)]
        page: u32,
        #[arg(long, default_value_t = 1200)]
        width: u32,
        #[arg(long, env = "LIT_PDFIUM_PATH")]
        pdfium: Option<PathBuf>,
    },
    /// Independently apply a verified visual patch to the unchanged original raster.
    PdfRenderDelta {
        original: PathBuf,
        patch: PathBuf,
        output: PathBuf,
        #[arg(long, env = "LIT_PDFIUM_PATH")]
        pdfium: Option<PathBuf>,
    },
    /// Inspect a local media file with native in-process libmpv; audio muted.
    MediaInfo {
        input: PathBuf,
        #[arg(long, env = "LIT_MPV_PATH")]
        mpv: Option<PathBuf>,
    },
    /// Decode a silent video frame preview to a new PNG (no source mutation).
    MediaFrame {
        input: PathBuf,
        output: PathBuf,
        #[arg(long, default_value_t = 0.0)]
        seconds: f64,
        #[arg(long, default_value_t = 640)]
        width: u32,
        #[arg(long, default_value_t = 360)]
        height: u32,
        #[arg(long, env = "LIT_MPV_PATH")]
        mpv: Option<PathBuf>,
    },
    /// Read an offline EPUB/HTML publication safely as structured text.
    ReadPublication { input: PathBuf },
    /// Start the loopback document citation bridge; token lives in LIT_CITATION_TOKEN.
    CitationConnector {
        #[arg(long, default_value_t = 17654)]
        port: u16,
        #[arg(long, requires = "private_key")]
        certificate: Option<PathBuf>,
        #[arg(long, requires = "certificate")]
        private_key: Option<PathBuf>,
        /// Reserved legacy external backend; unavailable until MXC sandbox containment.
        #[arg(long)]
        pandoc: Option<PathBuf>,
    },
    /// Export one document's citation as CSL JSON, BibTeX or RIS.
    Cite {
        id: String,
        #[arg(long, default_value = "csl-json", value_parser = ["csl-json","bibtex","biblatex","bibtex-classic","ris","plain"])]
        format: String,
    },
    /// Render real CSL citation clusters + bibliography from a versioned JSON request.
    CslRender {
        request: PathBuf,
        /// Reserved legacy external backend; unavailable until MXC sandbox containment.
        #[arg(long)]
        pandoc: Option<PathBuf>,
    },
    /// List bundled CSL style names.
    CslStyles,
    /// Inspect an XPI's declared metadata, size and SHA-256 without installing or executing code.
    PluginInspect { package: PathBuf },
    /// Install a plugin package into the device-local registry without executing its code.
    PluginInstall {
        package: PathBuf,
        /// SHA-256 of an exact previously inspected package for explicitly reviewed quota.
        #[arg(long)]
        approved_sha256: Option<String>,
        #[arg(long)]
        max_expanded_mib: Option<u64>,
        #[arg(long)]
        max_member_mib: Option<u64>,
    },
    /// List device-local installed plugin metadata.
    PluginList,
    /// Run an installed plugin through the restricted Zotero-compatible host.
    PluginRun {
        id: String,
        version: String,
        #[arg(long, default_value = "node")]
        node: PathBuf,
        /// Explicitly trust known installed code outside OS isolation; never for an untrusted package.
        #[arg(long)]
        trusted: bool,
        /// Explicitly grant a declared library write capability.
        #[arg(long)]
        allow_write: bool,
        /// Explicitly grant the package's separate declared native citation export capability.
        #[arg(long)]
        allow_citation_export: bool,
    },
    /// Prepare an exact device-local read-only plugin scope for native review.
    PluginReview {
        id: String,
        version: String,
        /// Exact selected native unit UUID(s); at most 100, no implicit library scope.
        #[arg(long = "unit", required = true)]
        units: Vec<String>,
        /// Include the package-declared scoped citation export permission.
        #[arg(long)]
        allow_citation_export: bool,
    },
    /// Run one explicitly reviewed read-only selection in mandatory OS isolation.
    PluginRunReviewed {
        review: PathBuf,
        /// Exact review SHA-256 displayed by plugin-review.
        #[arg(long)]
        approved_review_sha256: String,
        #[arg(long, default_value = "node")]
        node: PathBuf,
        /// Confirm this exact reviewed authority and selection; no trusted fallback.
        #[arg(long)]
        confirm: bool,
    },
    /// Display installed package authority for explicit menu discovery review.
    PluginMenuAuthority { id: String, version: String },
    /// Discover plain declarative menu metadata in a fresh mandatory sandbox.
    PluginMenuDiscover {
        id: String,
        version: String,
        #[arg(long)]
        approved_authority_sha256: String,
        #[arg(long, default_value = "node")]
        node: PathBuf,
        #[arg(long)]
        confirm: bool,
    },
    /// Read device-local exact installed menu catalog; never executes plugin code.
    PluginMenuList { id: String, version: String },
    /// Prepare a one-shot exact native read-only menu action review.
    PluginMenuReview {
        id: String,
        version: String,
        entry_id: String,
        #[arg(long = "unit")]
        units: Vec<String>,
    },
    /// Invoke a reviewed menu command once in a fresh mandatory sandbox.
    PluginMenuRun {
        review: PathBuf,
        #[arg(long)]
        approved_review_sha256: String,
        #[arg(long, default_value = "node")]
        node: PathBuf,
        #[arg(long)]
        confirm: bool,
    },
    /// Remove an installed plugin version (not library data).
    PluginUninstall {
        id: String,
        version: String,
        #[arg(long)]
        confirm: bool,
    },
    /// Request an ACP literature summary of an explicitly supplied excerpt.
    AiSummary {
        id: String,
        #[arg(long)]
        agent: PathBuf,
        #[arg(long = "agent-arg")]
        agent_args: Vec<String>,
        #[arg(long)]
        excerpt: PathBuf,
        #[arg(
            long,
            default_value = "Summarize the provided source, identify evidence and limitations."
        )]
        question: String,
        #[arg(long)]
        locator: Option<String>,
        /// Allow the chosen executable to run with this user's OS permissions.
        #[arg(long)]
        trust_agent: bool,
    },
    /// Run the loopback MCP service. Authorization is decided locally.
    Mcp {
        #[arg(long, default_value = "127.0.0.1:8787")]
        listen: SocketAddr,
    },
}
fn is_lit(path: &Path) -> bool {
    path.extension()
        .is_some_and(|x| x.eq_ignore_ascii_case("lit"))
}
fn ensure_lit(path: &Path) -> Result<()> {
    if !is_lit(path) {
        bail!("Expected a file with .lit extension (litshop portable literature unit)")
    }
    Ok(())
}
fn print_json<T: serde::Serialize>(value: &T) -> Result<()> {
    println!("{}", serde_json::to_string_pretty(value)?);
    Ok(())
}
fn bounded_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    read_bounded_json(path, 64 * 1024 * 1024)
}
fn read_bounded_json<T: serde::de::DeserializeOwned>(path: &Path, limit: u64) -> Result<T> {
    use std::io::Read;
    let file = fs::File::open(path)?;
    let mut bytes = Vec::new();
    file.take(limit.checked_add(1).context("JSON input bound overflow")?)
        .read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        bail!("JSON input exceeds {limit} bytes")
    }
    // Windows PowerShell 5.1 redirection typically writes UTF-16LE+BOM,
    // while modern shells emit UTF-8. Accept explicit BOMs only; malformed
    // encodings fail rather than silently changing approved identifiers.
    if let Some(utf8) = bytes.strip_prefix(&[0xef, 0xbb, 0xbf]) {
        return Ok(serde_json::from_slice(utf8)?);
    }
    if bytes.starts_with(&[0xff, 0xfe]) || bytes.starts_with(&[0xfe, 0xff]) {
        let little = bytes.starts_with(&[0xff, 0xfe]);
        let body = &bytes[2..];
        ensure!(body.len() % 2 == 0, "malformed UTF-16 JSON input");
        let units: Vec<u16> = body
            .chunks_exact(2)
            .map(|pair| {
                if little {
                    u16::from_le_bytes([pair[0], pair[1]])
                } else {
                    u16::from_be_bytes([pair[0], pair[1]])
                }
            })
            .collect();
        return Ok(serde_json::from_str(&String::from_utf16(&units)?)?);
    }
    Ok(serde_json::from_slice(&bytes)?)
}
fn bounded_html(path: &Path) -> Result<String> {
    use std::io::Read;
    let mut bytes = Vec::new();
    fs::File::open(path)?
        .take(64 * 1024 * 1024 + 1)
        .read_to_end(&mut bytes)?;
    if bytes.len() > 64 * 1024 * 1024 {
        bail!("HTML input exceeds 64 MiB")
    }
    Ok(String::from_utf8(bytes)?)
}
#[cfg(test)]
mod cli_encoding_tests {
    use super::*;
    #[test]
    fn reviewed_json_accepts_windows_explicit_bom_and_rejects_invalid_utf16() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let path = dir.path().join("plan.json");
        let source = "{\"unit\":\"文献\",\"count\":64}";
        let expected: serde_json::Value = serde_json::from_str(source)?;
        fs::write(&path, source)?;
        assert_eq!(bounded_json::<serde_json::Value>(&path)?, expected);
        let mut utf8 = vec![0xef, 0xbb, 0xbf];
        utf8.extend_from_slice(source.as_bytes());
        fs::write(&path, utf8)?;
        assert_eq!(bounded_json::<serde_json::Value>(&path)?, expected);
        for little in [true, false] {
            let mut encoded = if little {
                vec![0xff, 0xfe]
            } else {
                vec![0xfe, 0xff]
            };
            for code in source.encode_utf16() {
                encoded.extend_from_slice(&if little {
                    code.to_le_bytes()
                } else {
                    code.to_be_bytes()
                });
            }
            fs::write(&path, encoded)?;
            assert_eq!(bounded_json::<serde_json::Value>(&path)?, expected);
        }
        fs::write(&path, [0xff, 0xfe, 0x22])?;
        assert!(bounded_json::<serde_json::Value>(&path).is_err());
        fs::write(&path, [0xff, 0xfe, 0x00, 0xd8])?;
        assert!(bounded_json::<serde_json::Value>(&path).is_err());
        Ok(())
    }
}
fn coordinator_options(
    chunk_mib: usize,
    key: litshop_sync::WireEncoding,
) -> Result<litshop_sync::SyncOptions<litshop_sync::WireEncoding>> {
    ensure!(
        (8..=256).contains(&chunk_mib),
        "chunk-mib must be between 8 and 256"
    );
    Ok(litshop_sync::SyncOptions {
        key,
        chunk_size: chunk_mib * 1024 * 1024,
    })
}
/// An explicitly supplied legacy key is an explicit encrypted-mode choice.
fn legacy_key() -> Result<Option<[u8; 32]>> {
    match env::var("LIT_DAV_KEY") {
        Ok(key) => Ok(Some(litshop_sync::hex_key(&key)?)),
        Err(env::VarError::NotPresent) => Ok(None),
        Err(error) => Err(error.into()),
    }
}
fn remote_client(
    url: &str,
    username: Option<&str>,
    password: Option<&str>,
) -> Result<(litshop_sync::DavClient, litshop_sync::WireEncoding)> {
    if let Some(key) = legacy_key()? {
        Ok((
            litshop_sync::DavClient::new(url, username, password)?,
            litshop_sync::WireEncoding::Encrypted(key),
        ))
    } else {
        let (client, token) = litshop_sync::DavClient::open_plaintext(url, username, password)?;
        Ok((client, litshop_sync::WireEncoding::Plaintext(token)))
    }
}
fn backup_wire_key(backup: &Path) -> Result<litshop_sync::WireEncoding> {
    let marker = backup.join("LIT-WIRE-V1.json");
    match fs::symlink_metadata(&marker) {
        Ok(_) => {
            ensure!(
                legacy_key()?.is_none(),
                "plaintext backup is not an encrypted library; unset LIT_DAV_KEY"
            );
            Ok(litshop_sync::WireEncoding::Plaintext(
                litshop_sync::PlaintextKey::from_backup(backup)?,
            ))
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok(litshop_sync::WireEncoding::Encrypted(legacy_key()?.context(
                "Encrypted backup requires its existing LIT_DAV_KEY",
            )?))
        }
        Err(e) => Err(e.into()),
    }
}
fn native_inventory(info: &litshop_core::UnitDirectoryInfo) -> Vec<litshop_sync::InventoryFile> {
    info.files
        .iter()
        .map(|f| litshop_sync::InventoryFile {
            relative_path: f.relative_path.clone(),
            size: f.size,
            sha256: f.sha256.clone(),
        })
        .collect()
}
fn native_physical_unit(
    lib: &Library,
    id: &str,
    full: bool,
) -> Result<(
    litshop_core::UnitDirectoryInfo,
    Option<litshop_sync::UnitTransportDescriptor>,
)> {
    if id == litshop_sync::ORGANIZATION_CONTROL_UNIT_ID {
        bail!("Reserved organization control is not a literature item");
    }
    if lib.is_unit_packed(id)? {
        Ok((
            lib.unit_pack_inventory(id, full)?,
            Some(litshop_sync::UnitTransportDescriptor {
                kind: litshop_sync::UnitTransportKind::PackedV2,
                tombstone: lib.load(id)?.deleted,
            }),
        ))
    } else {
        Ok((lib.unit_inventory(id, full)?, None))
    }
}
fn remote_inventory(info: &litshop_sync::DirectoryManifest) -> Vec<litshop_core::StoredFile> {
    info.files
        .iter()
        .map(|f| litshop_core::StoredFile {
            relative_path: f.relative_path.clone(),
            size: f.size,
            sha256: f.sha256.clone(),
        })
        .collect()
}
fn inventory_equal(a: &[litshop_core::StoredFile], b: &[litshop_core::StoredFile]) -> bool {
    let left = a
        .iter()
        .map(|f| (&f.relative_path, (f.size, &f.sha256)))
        .collect::<std::collections::BTreeMap<_, _>>();
    let right = b
        .iter()
        .map(|f| (&f.relative_path, (f.size, &f.sha256)))
        .collect::<std::collections::BTreeMap<_, _>>();
    left == right
}
fn note_resources(values: &[String]) -> Result<Vec<litshop_core::NoteResourceInput>> {
    values
        .iter()
        .map(|value| {
            let (key, path) = value
                .split_once('=')
                .context("Note resource must be specified as ID=PATH")?;
            if key.is_empty() || path.is_empty() {
                bail!("Empty note resource identifier or path")
            }
            Ok(litshop_core::NoteResourceInput {
                resource_id: key.into(),
                path: PathBuf::from(path),
            })
        })
        .collect()
}
fn read_note_document(path: &Path) -> Result<litshop_pdf::notes::NoteDocument> {
    if fs::metadata(path)?.len() > 64 * 1024 * 1024 {
        bail!("Note document exceeds input size limit")
    }
    litshop_pdf::notes::NoteDocument::from_json(&fs::read(path)?)
}
fn canonical_existing_or_new(path: &Path) -> Result<PathBuf> {
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            ensure!(
                !meta.file_type().is_symlink(),
                "maintenance location must not be a symbolic link"
            );
            Ok(path.canonicalize()?)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            let parent = path
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            Ok(parent.canonicalize()?.join(
                path.file_name()
                    .context("maintenance location must name a file or directory")?,
            ))
        }
        Err(e) => Err(e.into()),
    }
}
fn independent_ancestry_directory(root: &Path, path: &Path) -> Result<PathBuf> {
    if root.try_exists()? {
        return litshop_sync_native::independent_reclaim_location(root, path);
    }
    let location = canonical_existing_or_new(path)?;
    // Resolve the deepest existing ancestor of a not-yet-created library
    // before comparison; avoid treating a symlinked ancestor as a distinct
    // independent backup destination.
    let mut ancestor = std::path::absolute(root)?;
    let mut missing = Vec::new();
    while !ancestor.try_exists()? {
        let name = ancestor
            .file_name()
            .context("select a canonical future library directory")?
            .to_os_string();
        missing.push(name);
        ensure!(
            ancestor.pop(),
            "future library directory has no existing ancestor"
        );
    }
    let mut absolute_root = ancestor.canonicalize()?;
    for name in missing.into_iter().rev() {
        absolute_root.push(name);
    }
    // No local library is needed for the remote-only protocol. Even if a
    // library does not exist yet, don't intentionally place its backup inside
    // the selected future native root.
    ensure!(
        !location.starts_with(&absolute_root) && !absolute_root.starts_with(&location),
        "ancestry backup or restore must be separate from the native library"
    );
    Ok(location)
}
fn main() -> Result<()> {
    let cli = Cli::parse();
    if let Command::ContextCompact{keep_recent}=&cli.command {
        return litshop_plugins::context_compaction_cli::run(&mut std::io::stdin().lock(),&mut std::io::stdout().lock(),*keep_recent);
    }
    if matches!(&cli.command, Command::MxcStatus) {
        return print_json(&litshop_research::execution_availability::ExecutionDiagnostic::inspect());
    }
    let root = match cli.library {
        Some(path) => path,
        None => litshop_core::default_library_root()?,
    };
    match &cli.command {
        Command::Study { command } => return study_commands::run(&root, command),
        Command::DavAncestryPlan {
            id,
            url,
            username,
            container_mib,
        } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(url, username.as_deref(), password.as_deref())?;
            print_json(&client.plan_ancestry_archive(
                id,
                &key,
                *container_mib as usize * 1024 * 1024,
            )?)?;
            return Ok(());
        }
        Command::DavAncestryStage {
            plan,
            url,
            username,
            confirm,
        } => {
            ensure!(
                *confirm,
                "review plan and pass --confirm to stage copy-only archive"
            );
            let plan: litshop_sync::AncestryArchivePlan = bounded_json(plan)?;
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(url, username.as_deref(), password.as_deref())?;
            print_json(&client.stage_ancestry_archive(&plan, &key)?)?;
            return Ok(());
        }
        Command::DavAncestryVerify {
            id,
            archive_id,
            url,
            username,
        } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(url, username.as_deref(), password.as_deref())?;
            print_json(&client.verify_ancestry_archive(id, archive_id, &key)?)?;
            return Ok(());
        }
        Command::DavAncestryActivatePlan {
            id,
            archive_id,
            url,
            username,
        } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(url, username.as_deref(), password.as_deref())?;
            print_json(&client.plan_live_ancestry_activation(id, archive_id, &key)?)?;
            return Ok(());
        }
        Command::DavAncestryGateRepairPlan { id, url, username } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(url, username.as_deref(), password.as_deref())?;
            print_json(&client.plan_live_ancestry_gate_repair(id, &key)?)?;
            return Ok(());
        }
        Command::DavAncestryActivate {
            plan,
            url,
            username,
            confirm,
            old_clients_isolated,
        } => {
            ensure!(*confirm && *old_clients_isolated,
                "review the exact plan; pass both --confirm and --old-clients-isolated; no source objects will be deleted");
            let plan: litshop_sync::LiveAncestryActivationPlan = bounded_json(plan)?;
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(url, username.as_deref(), password.as_deref())?;
            print_json(&client.execute_live_ancestry_activation(
                &plan,
                &key,
                *old_clients_isolated,
            )?)?;
            return Ok(());
        }
        Command::DavAncestryReclaimPlan { id, url, username } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(url, username.as_deref(), password.as_deref())?;
            return print_json(&client.plan_ancestry_reclaim(id, &key)?);
        }
        Command::DavAncestryReclaimBackup {
            plan,
            backup,
            url,
            username,
        } => {
            let plan: litshop_sync::AncestryReclaimPlan = bounded_json(plan)?;
            independent_ancestry_directory(&root, backup)?;
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(url, username.as_deref(), password.as_deref())?;
            let report = client.create_ancestry_reclaim_backup(&plan, &key, backup)?;
            eprintln!("Retain this backup independently of WebDAV and the native library; encrypted backups also require their existing key. No remote source was deleted by backup.");
            return print_json(&report);
        }
        Command::DavAncestryReclaimVerify { plan, backup } => {
            let plan: litshop_sync::AncestryReclaimPlan = bounded_json(plan)?;
            return print_json(&litshop_sync::verify_ancestry_reclaim_backup(
                &plan,
                &backup_wire_key(backup.as_ref())?,
                backup,
            )?);
        }
        Command::DavAncestryReclaimBackupPlan { backup } => {
            let key = backup_wire_key(backup.as_ref())?;
            let plan = litshop_sync::read_ancestry_reclaim_backup_plan(&key, backup)?;
            litshop_sync::verify_ancestry_reclaim_backup(&plan, &key, backup)?;
            return print_json(&plan);
        }
        Command::DavAncestryReclaimRestore {
            plan,
            backup,
            revision,
            destination,
        } => {
            let plan: litshop_sync::AncestryReclaimPlan = bounded_json(plan)?;
            let key = backup_wire_key(backup.as_ref())?;
            ensure!(
                litshop_sync::read_ancestry_reclaim_backup_plan(&key, backup)? == plan,
                "backup internal plan differs from reviewed plan"
            );
            let backup = backup.canonicalize()?;
            let destination = independent_ancestry_directory(&root, destination)?;
            ensure!(
                !destination.starts_with(&backup) && !backup.starts_with(&destination),
                "restored revision and backup must be separate"
            );
            return print_json(&litshop_sync::restore_ancestry_reclaim_backup(
                &plan,
                &key,
                &backup,
                revision,
                &destination,
            )?);
        }
        Command::DavAncestryReclaimExecute {
            plan,
            backup,
            journal,
            url,
            username,
            confirm,
            old_clients_isolated,
        } => {
            ensure!(*confirm && *old_clients_isolated, "Reclaim requires the exact reviewed plan, independent verified offline backup and isolation of all old or non-cooperating clients; explicitly pass --confirm and --old-clients-isolated. Otherwise retain all copies.");
            let plan_path = plan.canonicalize()?;
            let plan: litshop_sync::AncestryReclaimPlan = bounded_json(plan)?;
            let backup_key = backup_wire_key(backup)?;
            // The protocol verifier receives the user-supplied original path
            // before resolving it for separation checks, so aliases/reparse
            // points cannot bypass the backup verifier.
            litshop_sync::verify_ancestry_reclaim_backup(&plan, &backup_key, backup)?;
            let backup = independent_ancestry_directory(&root, backup)?;
            let journal = canonical_existing_or_new(journal)?;
            ensure!(
                !journal.starts_with(&backup) && journal != plan_path,
                "reclaim journal must not overlap the immutable backup or reviewed plan"
            );
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(url, username.as_deref(), password.as_deref())?;
            ensure!(
                litshop_sync::WireKey::fingerprint(&key) == litshop_sync::WireKey::fingerprint(&backup_key),
                "backup and remote wire identity differ"
            );
            let report = client.execute_ancestry_reclaim(
                &plan,
                &key,
                &backup,
                &journal,
                *old_clients_isolated,
            )?;
            return print_json(&report);
        }
        Command::DavRetentionInspect { id, url, username } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(url, username.as_deref(), password.as_deref())?;
            let proof = client.inspect_unit_retention(id, &key)?;
            print_json(&proof)?;
            eprintln!("Read-only historical reference evidence, not authority to delete mappings, pages, or target objects.");
            return Ok(());
        }
        Command::DavCompactability {
            id,
            url,
            username,
            container_mib,
        } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(url, username.as_deref(), password.as_deref())?;
            print_json(&client.inspect_unit_compactability(
                id,
                &key,
                *container_mib as usize * 1024 * 1024,
            )?)?;
            eprintln!(
                "Read-only evidence and review candidates; no remote write or deletion performed."
            );
            return Ok(());
        }
        Command::DavInitPlaintext {
            url,
            username,
            confirm,
        } => {
            ensure!(
                *confirm,
                "Pass --confirm to create a new unencrypted WebDAV library"
            );
            ensure!(
                legacy_key()?.is_none(),
                "Unset LIT_DAV_KEY before creating a plaintext library"
            );
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (_, token) = litshop_sync::DavClient::create_plaintext(
                url,
                username.as_deref(),
                password.as_deref(),
            )?;
            return print_json(
                &serde_json::json!({"mode":"plaintext","library_id":token.library_id()}),
            );
        }
        Command::DavProbe {
            url,
            username,
            confirm,
        } => {
            if !confirm {
                bail!("This creates a disposable random remote probe; pass --confirm");
            }
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let client = litshop_sync::DavClient::new(url, username.as_deref(), password.as_deref())?;
            client.probe_webdav_write_capabilities()?;
            return print_json(
                &serde_json::json!({"write_capability_probe_passed":true,"units_and_catalog_not_touched":true,"scope":"current URL and credentials; real write sessions still re-probe"}),
            );
        }
        Command::NoteMarkdownParse {
            input,
            title,
            lossless,
        } => {
            let markdown = bounded_html(input)?;
            let doc = if *lossless {
                litshop_pdf::notes::NoteDocument::from_markdown_lossless(&markdown)?
            } else {
                litshop_pdf::notes::NoteDocument::from_markdown(title, &markdown)?
            };
            return print_json(&doc);
        }
        Command::ExternalWatch {
            session,
            interval_seconds,
        } => {
            if !(1..=120).contains(interval_seconds) {
                bail!("interval-seconds must be in 1..=120")
            }
            eprintln!("Watching exact authorized Save As folder. Original is not overwritten. Ctrl+C stops; writer lock released between polls.");
            let mut monitor = litshop_external::CaptureMonitor::new();
            loop {
                match Library::open(&root) {
                    Ok(mut lib) => print_json(&monitor.poll_saved(&mut lib, session)?)?,
                    Err(error)
                        if format!("{error:#}")
                            .contains("Library is already in use by another writer") =>
                    {
                        eprintln!("Native writer busy; retaining session and retrying")
                    }
                    Err(error) => return Err(error),
                }
                std::thread::sleep(std::time::Duration::from_secs(*interval_seconds));
            }
        }
        Command::Mcp { listen } => {
            if !listen.ip().is_loopback() {
                bail!("MCP listener must be loopback")
            }
            return litshop_mcp::serve(&root, *listen);
        }
        Command::Connector { port } => {
            let token=env::var("LIT_CONNECTOR_TOKEN").context("Set a secure session token in LIT_CONNECTOR_TOKEN, match it in the browser extension")?;
            return litshop_capture::serve_connector(&root, *port, &token);
        }
        Command::IndexPrepare { batch, steps } => {
            let mut staged = Library::open_metadata_ready(&root)?;
            let mut status = staged.index_status()?;
            for _ in 0..*steps {
                if status.complete || status.pending == 0 {
                    break;
                }
                status = staged.complete_index_step(*batch)?;
            }
            return print_json(&status);
        }
        Command::PluginInspect { package } => {
            return print_json(&litshop_plugin_host::inspect_package(package)?)
        }
        Command::VerifyBackup { snapshot } => {
            return print_json(&litshop_core::verify_library_snapshot(snapshot)?);
        }
        Command::DavReclaimVerify { plan, backup } => {
            let plan: litshop_sync::UnitReclaimPlan = bounded_json(plan)?;
            return print_json(&litshop_sync::verify_unit_reclaim_backup(
                &plan,
                &backup_wire_key(backup.as_ref())?,
                backup,
            )?);
        }
        Command::DavDirectReclaimVerify { plan, backup } => {
            let plan: litshop_sync::DirectContainerReclaimPlan = bounded_json(plan)?;
            return print_json(&litshop_sync::verify_direct_container_reclaim_backup(
                &plan,
                &backup_wire_key(backup.as_ref())?,
                backup,
            )?);
        }
        Command::DavReclaimBackupPlan { backup } => {
            let key = backup_wire_key(backup.as_ref())?;
            let plan = litshop_sync::read_unit_reclaim_backup_plan(&key, backup)?;
            // A recovered plan is useful only if its complete content can be
            // verified independently; do not emit an unverified receipt.
            litshop_sync::verify_unit_reclaim_backup(&plan, &key, backup)?;
            return print_json(&plan);
        }
        Command::DavReclaimRestore {
            plan,
            backup,
            revision,
            destination,
        } => {
            let plan: litshop_sync::UnitReclaimPlan = bounded_json(plan)?;
            // Let the protocol verifier reject links/reparse targets using the
            // original supplied path before resolving it for separation checks.
            ensure!(
                litshop_sync::read_unit_reclaim_backup_plan(
                    &backup_wire_key(backup.as_ref())?,
                    backup
                )? == plan,
                "backup internal plan differs from reviewed plan"
            );
            let backup = backup.canonicalize()?;
            let parent = destination
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            let destination = if root.exists() {
                litshop_sync_native::independent_reclaim_location(&root, destination)?
            } else {
                parent.canonicalize()?.join(
                    destination
                        .file_name()
                        .context("restore destination must name a directory")?,
                )
            };
            ensure!(
                !destination.starts_with(&backup) && !backup.starts_with(&destination),
                "restored revision and backup must be separate"
            );
            return print_json(&litshop_sync::restore_unit_reclaim_backup(
                &plan,
                &backup_wire_key(backup.as_ref())?,
                &backup,
                revision,
                &destination,
            )?);
        }
        Command::RestoreBackupNew {
            snapshot,
            destination,
        } => {
            return print_json(&Library::restore_snapshot_new(snapshot, destination)?);
        }
        Command::CitationConnector {
            port,
            certificate,
            private_key,
            pandoc,
        } => {
            let backend = pandoc
                .as_ref()
                .map(|path| litshop_citations::CitationBackend::Pandoc(path.clone()))
                .unwrap_or(litshop_citations::CitationBackend::Native);
            backend.validate()?;
            let token=env::var("LIT_CITATION_TOKEN").context("Set LIT_CITATION_TOKEN to a secure shared token for approved local document integration")?;
            let tls = certificate.as_deref().zip(private_key.as_deref());
            return litshop_citations::serve_document_connector_with_backend(
                &root, *port, &token, tls, backend,
            );
        }
        Command::MediaInfo { input, mpv } => {
            let opts = litshop_media::MediaOptions {
                audio_enabled: false,
                ..Default::default()
            };
            let mut player = litshop_media::MediaPlayer::open(input, mpv.as_deref(), opts)?;
            return print_json(&player.poll()?);
        }
        Command::MediaFrame {
            input,
            output,
            seconds,
            width,
            height,
            mpv,
        } => {
            let opts = litshop_media::MediaOptions {
                audio_enabled: false,
                ..Default::default()
            };
            let mut player = litshop_media::MediaPlayer::open(input, mpv.as_deref(), opts)?;
            if *seconds != 0.0 {
                player.seek(*seconds)?;
            }
            // Wait a bounded interval for decoder events, rather than blocking indefinitely.
            let end = std::time::Instant::now() + std::time::Duration::from_secs(3);
            loop {
                let _ = player.poll()?;
                if player.frame_pending()? || std::time::Instant::now() >= end {
                    break;
                }
                std::thread::sleep(std::time::Duration::from_millis(15));
            }
            let frame = player.render_frame(*width, *height)?;
            litshop_pdf::RenderedPage {
                width: frame.width,
                height: frame.height,
                rgba: frame.rgba,
            }
            .write_png(output)?;
            println!("Rendered media frame at {}", output.display());
            return Ok(());
        }
        Command::PdfRender {
            input,
            output,
            page,
            width,
            pdfium,
        } => {
            let engine = litshop_pdf::PdfEngine::bind(pdfium.as_deref())?;
            engine
                .render_page(input, *page, *width)?
                .write_png(output)?;
            println!("Rendered {}", output.display());
            return Ok(());
        }
        Command::PdfInfo { input, pdfium } => {
            let engine = litshop_pdf::PdfEngine::bind(pdfium.as_deref())?;
            return print_json(&engine.page_info(input)?);
        }
        Command::PdfSearch {
            input,
            query,
            pdfium,
        } => {
            let engine = litshop_pdf::PdfEngine::bind(pdfium.as_deref())?;
            return print_json(&engine.search(input, query)?);
        }
        _ => {}
    }
    let mut lib =
        Library::open(&root).with_context(|| format!("Open library {}", root.display()))?;
    for warning in lib.warnings() {
        eprintln!("Warning: {warning}");
    }
    match cli.command {
        Command::Init => {
            lib.rebuild_index()?;
            println!("Initialized {}", root.display());
        }
        Command::New { title } => println!("{}", lib.create(&title)?),
        Command::List => {
            for unit in lib.list()? {
                println!("{}\t{}", unit.id, unit.title);
            }
        }
        Command::ListPage { limit, cursor } => {
            let cursor: Option<litshop_core::ListCursor> = cursor
                .map(|p| -> Result<_> { Ok(serde_json::from_slice(&fs::read(p)?)?) })
                .transpose()?;
            print_json(&lib.list_page(cursor.as_ref(), limit)?)?;
        }
        Command::DesktopPage {
            field,
            direction,
            collection,
            limit,
            cursor,
        } => {
            use litshop_core::{DesktopCursor, DesktopSort, DesktopSortDirection, DesktopSortField};
            let field = match field {
                DesktopField::Title => DesktopSortField::Title,
                DesktopField::Creator => DesktopSortField::Creator,
                DesktopField::Year => DesktopSortField::Year,
                DesktopField::ItemType => DesktopSortField::ItemType,
                DesktopField::AttachmentStatus => DesktopSortField::AttachmentStatus,
            };
            let direction = match direction {
                DesktopDirection::Ascending => DesktopSortDirection::Ascending,
                DesktopDirection::Descending => DesktopSortDirection::Descending,
            };
            let cursor: Option<DesktopCursor> = cursor
                .as_ref()
                .map(|p| read_bounded_json(p, 64 * 1024))
                .transpose()?;
            print_json(&lib.desktop_page(
                DesktopSort { field, direction },
                collection.as_deref(),
                cursor.as_ref(),
                limit as usize,
            )?)?;
        }
        Command::SearchPage {
            query,
            limit,
            cursor,
        } => {
            let cursor: Option<litshop_core::ListCursor> = cursor
                .map(|p| -> Result<_> { Ok(serde_json::from_slice(&fs::read(p)?)?) })
                .transpose()?;
            print_json(&lib.search_page(&query, cursor.as_ref(), limit)?)?;
        }
        Command::ListDeletedPage { limit, after } => {
            print_json(&lib.list_deleted_page(after.as_deref(), limit as usize)?)?;
        }
        Command::Show { id, revision } => {
            if let Some(revision) = revision {
                print_json(&lib.load_revision(&id, revision)?)?;
            } else {
                print_json(&lib.load(&id)?)?;
            }
        }
        Command::RestoreRevision { id, revision } => {
            lib.restore_revision(&id, revision)?;
            println!("Restored as a new revision")
        }
        Command::Delete { id, confirm } => {
            if !confirm {
                bail!("This tombstones the unit. Specify --confirm after verifying the ID.")
            }
            lib.delete(&id)?;
            println!("Unit tombstoned; retained histories are not erased")
        }
        Command::Search { query } => {
            for item in lib.search(&query)? {
                println!("{}\t{}", item.id, item.title);
            }
        }
        Command::SearchAdvanced {
            request,
            literal_phrase,
        } => {
            let query: litshop_core::SearchQuery = serde_json::from_slice(&fs::read(request)?)?;
            let hits = if literal_phrase {
                lib.search_literal_phrase(&query)?
            } else {
                lib.search_advanced(&query)?
            };
            print_json(&hits)?;
        }
        Command::IndexSourceCoverage { id } => match id {
            Some(id) => print_json(&lib.source_coverage(&id)?)?,
            None => print_json(&lib.index_source_coverage_summary()?)?,
        },
        Command::IndexPlaintextPending => {
            print_json(&lib.pending_plaintext_indexes()?)?;
        }
        Command::IndexPlaintextAdvance { cursor, max_bytes } => {
            let cursor: litshop_core::PlaintextIndexCursor = bounded_json(&cursor)?;
            print_json(&lib.advance_plaintext_index(&cursor, max_bytes)?)?;
        }
        Command::IndexSemanticPending => {
            print_json(&lib.pending_semantic_indexes()?)?;
        }
        Command::IndexSemanticAdvance {
            cursor,
            max_bytes,
            max_records,
        } => {
            let cursor: litshop_core::SemanticIndexCursor = bounded_json(&cursor)?;
            print_json(&lib.advance_semantic_index(&cursor, max_bytes, max_records)?)?;
        }
        Command::IndexContinue {
            unit,
            plaintext_steps,
            semantic_steps,
            pdf_steps,
            pdf_pages_per_step,
            pdfium,
            tesseract,
            tessdata,
            ocr_languages,
        } => {
            let eligible = match unit.as_ref() {
                Some(id) => {
                    lib.load(id)?;
                    Some(std::collections::BTreeSet::from([id.clone()]))
                }
                None => None,
            };
            let (plain, semantic) =
                continuation::advance(&mut lib, eligible.as_ref(), plaintext_steps, semantic_steps);
            let pdf = if pdf_steps > 0 {
                let ids = match eligible.as_ref() {
                    Some(ids) => ids.iter().cloned().collect(),
                    None => lib.list_authoritative_unit_ids_for_recovery()?,
                };
                Some(pdf_commands::recover(
                    &mut lib,
                    &ids,
                    pdfium.as_deref(),
                    tesseract,
                    tessdata,
                    litshop_pdf::ocr::OcrOptions {
                        languages: ocr_languages,
                        ..Default::default()
                    },
                    pdf_steps,
                    pdf_pages_per_step,
                )?)
            } else {
                None
            };
            let structural_error = lib.verify_index().err().map(|error| format!("{error:#}"));
            let status = lib.index_status()?;
            let coverage = lib.index_source_coverage_summary()?;
            let selected_coverage = unit
                .as_ref()
                .map(|id| lib.source_coverage(id))
                .transpose()?;
            let success =
                plain.errors.is_empty() && semantic.errors.is_empty() && structural_error.is_none();
            print_json(&serde_json::json!({
                "unit": unit,
                "plaintext_continuation": plain,
                "semantic_continuation": semantic,
                "pdf_continuation": pdf,
                "structural_error": structural_error,
                "index_status": status,
                "source_coverage": coverage,
                "selected_unit_coverage": selected_coverage,
                "complete_library_index": status.complete && status.source_coverage_complete && success,
                "continuation_writes_authority": false,
            }))?;
            ensure!(success, "Local continuation encountered explicit errors; inspect exact report. Verified native data retained.");
        }
        Command::IndexStats => {
            print_json(lib.last_index_refresh())?;
        }
        Command::IndexRefreshNegative => {
            print_json(&serde_json::json!({"ready": lib.refresh_negative_certificate()?}))?;
        }
        Command::MetadataPreview { patch, ids } => {
            let patch: litshop_core::MetadataPatch = serde_json::from_slice(&fs::read(patch)?)?;
            print_json(&lib.preview_metadata_batch(&ids, &patch)?)?;
        }
        Command::BibliographicFields { id } => {
            let m = lib.load(&id)?;
            print_json(&serde_json::json!({
                "unit_id":m.id,"revision":m.revision,"deleted":m.deleted,
                "fields":litshop_citations::bibliographic_field_values(&m)
            }))?;
        }
        Command::BibliographicPreview { id, patch } => {
            let m = lib.load(&id)?;
            ensure!(
                !m.deleted,
                "item is deleted; restore a historical revision before editing"
            );
            let changes: std::collections::BTreeMap<
                litshop_citations::BibliographicField,
                Option<String>,
            > = bounded_json(&patch)?;
            let mut after = m.metadata.clone();
            litshop_citations::apply_bibliographic_field_overrides(&mut after, &changes)?;
            print_json(&[litshop_core::MetadataChange {
                id: m.id,
                expected_revision: m.revision,
                before_title: m.title.clone(),
                after_title: m.title,
                before: m.metadata,
                after,
            }])?;
        }
        Command::MetadataApply { preview, confirm } => {
            if !confirm {
                bail!("Review preview and use --confirm explicitly");
            }
            let changes: Vec<litshop_core::MetadataChange> =
                serde_json::from_slice(&fs::read(preview)?)?;
            let report = lib.apply_metadata_batch(&changes)?;
            print_json(&report)?;
            if !report.errors.is_empty() {
                bail!("Some metadata changes failed; committed revisions were retained")
            }
        }
        Command::Duplicates => {
            print_json(&lib.duplicate_groups()?)?;
        }
        Command::MergePreview { target, sources } => {
            print_json(&lib.preview_merge(&target, &sources)?)?;
        }
        Command::MergeApply { preview, confirm } => {
            if !confirm {
                bail!("Review merge preview and use --confirm explicitly")
            }
            let p: litshop_core::MergePreview = bounded_json(&preview)?;
            let report = lib.merge_duplicates(&p)?;
            print_json(&report)?;
            if !report.errors.is_empty() {
                bail!("Some duplicate cleanup failed; report contains preserved partial results")
            }
        }
        Command::Attach { id, file } => {
            lib.add_attachment(&id, &file)?;
            println!("Attached {}", file.display())
        }
        Command::Snapshot { id, directory } => {
            lib.add_snapshot(&id, &directory)?;
            println!("Saved snapshot");
        }
        Command::Note { id, text } => {
            lib.add_note(&id, &text)?;
            println!("Saved")
        }
        Command::RichNoteAdd {
            id,
            document,
            resources,
        } => {
            let doc = read_note_document(&document)?;
            let markdown = doc.to_markdown()?;
            let value = serde_json::to_value(&doc)?;
            let id =
                lib.add_structured_note(&id, &value, &markdown, &note_resources(&resources)?)?;
            println!("{id}");
        }
        Command::RichNoteUpdate {
            id,
            note_id,
            expected_revision,
            document,
            resources,
        } => {
            let doc = read_note_document(&document)?;
            let markdown = doc.to_markdown()?;
            let value = serde_json::to_value(&doc)?;
            lib.update_structured_note(
                &id,
                &note_id,
                expected_revision,
                &value,
                &markdown,
                &note_resources(&resources)?,
            )?;
            println!("Saved new version of structured note");
        }
        Command::RichNoteShow { id, note_id } => {
            print_json(
                &lib.load_note_document(&id, &note_id)?
                    .context("No structured document for this note")?,
            )?;
        }
        Command::NoteBacklinks { query } => {
            let query: litshop_core::NoteBacklinkQuery = read_bounded_json(&query, 64 * 1024)?;
            print_json(&lib.note_backlinks(&query)?)?;
        }
        Command::NoteBacklinksRebuild => print_json(&lib.rebuild_note_backlink_index()?)?,
        Command::NoteBacklinkVerify { hit } => {
            let hit: litshop_core::NoteBacklink = read_bounded_json(&hit, 512 * 1024)?;
            print_json(&lib.verify_note_backlink(&hit)?)?;
        }
        Command::RichNoteMarkdown {
            id,
            note_id,
            lossless,
        } => {
            let doc: litshop_pdf::notes::NoteDocument = serde_json::from_value(
                lib.load_note_document(&id, &note_id)?
                    .context("No structured document for this note")?,
            )?;
            print!(
                "{}",
                if lossless {
                    doc.to_markdown_lossless()?
                } else {
                    doc.to_markdown()?
                }
            );
        }
        Command::RichNoteHtml {
            id,
            note_id,
            output,
        } => {
            use std::io::Read;
            let parent = output
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            if fs::canonicalize(parent)?.starts_with(fs::canonicalize(lib.root())?) {
                bail!("Note HTML export must be outside the authoritative library");
            }
            let document: litshop_pdf::notes::NoteDocument = serde_json::from_value(
                lib.load_note_document(&id, &note_id)?
                    .context("No structured document for this note")?,
            )?;
            let report = document.export_html_to_new_file(&output, |resource_id| {
                const LIMIT: u64 = 16 * 1024 * 1024;
                let path = lib.note_resource_path(&id, &note_id, resource_id)?;
                let mut bytes = Vec::new();
                fs::File::open(path)?
                    .take(LIMIT + 1)
                    .read_to_end(&mut bytes)?;
                if bytes.len() as u64 > LIMIT {
                    bail!("Note HTML image exceeds export size limit");
                }
                Ok(bytes)
            })?;
            print_json(&report)?;
        }
        Command::Annotate {
            id,
            attachment_id,
            text,
            page,
            timestamp_ms,
            kind,
        } => {
            lib.add_annotation(
                &id,
                litshop_core::AnnotationInput {
                    attachment_id,
                    kind,
                    text,
                    comment: String::new(),
                    page,
                    timestamp_ms,
                    anchor: serde_json::Value::Null,
                    color: None,
                },
            )?;
            println!("Saved independent annotation");
        }
        Command::AddDelta {
            id,
            attachment_id,
            path,
        } => {
            lib.add_delta(&id, &attachment_id, &path)?;
            println!("Stored separate change resource");
        }
        Command::ReadonlyCopy {
            id,
            attachment_id,
            directory,
        } => {
            eprintln!("Original file is read-only; use Save As for changes.");
            println!(
                "{}",
                lib.open_readonly_attachment(&id, &attachment_id, &directory)?
                    .display()
            );
        }
        Command::ExternalPrepare { id, attachment_id } => {
            let session_dir = lib.root().join("external-edits");
            let session = litshop_external::prepare_session(&lib, &id, &attachment_id, &session_dir)?;
            eprintln!(
                "Original PDF is read-only. Open the display_path and Save As into save_as_dir."
            );
            print_json(&session)?;
        }
        Command::ExternalInspect { session } => {
            print_json(&litshop_external::inspect_session(&lib, &session)?)?;
        }
        Command::ExternalCapture { session } => {
            print_json(&litshop_external::capture_saved(&mut lib, &session)?)?;
        }
        Command::Verify { id } => {
            lib.verify_unit(&id)?;
            println!("Verified {}", id);
        }
        Command::Export { id, output } => {
            ensure_lit(&output)?;
            if output.exists() {
                bail!("Destination already exists; use a new path.");
            }
            lib.export_lit(&id, &output)?;
            println!("Exported {}", output.display());
        }
        Command::Import { input } => {
            ensure_lit(&input)?;
            println!("{}", lib.import_lit(&input)?);
        }
        Command::RecoverUnit { directory } => println!("{}", lib.recover_unit(&directory)?),
        Command::ResolveImportRecovery { id, accept_current_sha256, unpublished_collision } => {
            if unpublished_collision {
                lib.resolve_unpublished_import_collision(&id)?;
                println!("{}", id);
            } else if let Some(sha) = accept_current_sha256 {
                println!("{}", serde_json::to_string_pretty(&lib.accept_reviewed_pending_import(&id,&sha)?)?);
            } else {
                println!("{}", serde_json::to_string_pretty(&lib.review_pending_import(&id)?)?);
            }
        }
        Command::BackupLibrary { destination } => {
            print_json(&lib.export_library_snapshot(&destination)?)?;
        }
        Command::RestoreBackupInto { snapshot, confirm } => {
            if !confirm {
                bail!("Review snapshot verification then explicitly --confirm; divergent units are preserved")
            }
            let report = lib.restore_snapshot_into(&snapshot)?;
            print_json(&report)?;
            if !report.conflicts.is_empty() || report.organization_conflict.is_some() {
                bail!("Some unit or organization histories conflict; existing data preserved")
            }
        }
        Command::RebuildIndex => {
            lib.rebuild_index()?;
            println!("Index rebuilt");
        }
        Command::ImportZotero {
            source,
            linked_base,
            approved_linked_roots,
            pdfium,
        } => {
            if let (Some(explicit), Some(configured)) =
                (pdfium.as_ref(), env::var_os("LIT_PDFIUM_PATH"))
            {
                ensure!(fs::canonicalize(explicit)?==fs::canonicalize(PathBuf::from(configured))?,
                    "PDFium --pdfium path conflicts with LIT_PDFIUM_PATH; choose one trusted runtime before importing");
            }
            let _engine = pdfium
                .as_deref()
                .map(|p| litshop_pdf::PdfEngine::bind(Some(p)))
                .transpose()?;
            let options = litshop_import::ImportOptions {
                linked_base,
                approved_linked_roots,
            };
            print_json(&litshop_import::import_zotero_with_options(
                &mut lib, &source, &options,
            )?)?;
        }
        Command::ResolveZoteroCitationUris { source, request } => {
            ensure!(fs::metadata(&request)?.len() <= 8 * 1024 * 1024, "Document reference request too large");
            let req: litshop_import::DocumentReferenceRequest = serde_json::from_slice(&fs::read(request)?)?;
            print_json(&litshop_import::resolve_document_references(&lib, &source, &req)?)?;
        }
        Command::DavPush {
            id,
            url,
            username,
            chunk_mib,
            expected_remote_plan,
        } => {
            if !(8..=256).contains(&chunk_mib) {
                bail!("chunk-mib must be between 8 and 256")
            }
            lib.verify_unit(&id)?;
            let m = lib.load(&id)?;
            let outbox = lib.root().join("sync-outbox");
            fs::create_dir_all(&outbox)?;
            let archive = outbox.join(format!("{}-{}.lit", m.id, m.revision));
            if !archive.exists() {
                lib.export_lit(&id, &archive)?;
            }
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let opts = litshop_sync::SyncOptions {
                chunk_size: chunk_mib
                    .checked_mul(1024 * 1024)
                    .ok_or_else(|| anyhow!("chunk size overflow"))?,
                key,
            };
            let journal = archive.with_extension("lit.upload.json");
            let published = client.upload_lit_with_journal_expected(
                &id,
                &archive,
                &opts,
                &journal,
                expected_remote_plan.as_deref(),
            )?;
            println!("Remote plan: {}", published.plan_id);
            println!(
                "Uploaded and committed archive revision; local outbox retained for recovery: {}",
                archive.display()
            );
        }
        Command::DavHead { id, url, username } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            print_json(&client.read_remote_manifest(&id, &key)?)?;
        }
        Command::DavPull { id, url, username } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;

            let manifest = client
                .read_remote_manifest(&id, &key)?
                .context("No committed remote archive")?;
            // Remote unit and plan identifiers have already been validated by lit-sync.
            let inbox = lib.root().join("sync-inbox");
            fs::create_dir_all(&inbox)?;
            if manifest.unit_id != id
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
            {
                bail!("Invalid remote unit id");
            }
            let path = inbox.join(format!("{}-{}.lit", id, manifest.plan_id));
            if path.exists() {
                bail!("Downloaded archive already exists at {}. Inspect/import it explicitly; no overwrite.",path.display());
            }
            let actual = client.download_lit(&id, &path, &key)?;
            if actual.plan_id != manifest.plan_id {
                bail!("Remote changed while retrieving. Archive preserved at {}; inspect before importing.",path.display());
            }
            let result = lib
                .import_lit_expected(&path, &id)
                .with_context(|| format!("Archive kept for recovery: {}", path.display()))?;
            println!("{result}");
        }
        Command::DavPushUnit {
            id,
            url,
            username,
            chunk_mib,
            expected_remote_plan,
            full_verify,
        } => {
            if !(8..=256).contains(&chunk_mib) {
                bail!("chunk-mib must be between 8 and 256")
            }
            let (info, descriptor) = native_physical_unit(&lib, &id, full_verify)?;
            let inventory: Vec<_> = info
                .files
                .into_iter()
                .map(|f| litshop_sync::InventoryFile {
                    relative_path: f.relative_path,
                    size: f.size,
                    sha256: f.sha256,
                })
                .collect();
            let unit_root = lib.unit_path(&id)?;
            // The library writer lock remains held until publication so the declared
            // immutable revision cannot change under this inventory.
            let journal_dir = lib.root().join("sync-unit-journal");
            fs::create_dir_all(&journal_dir)?;
            let journal = journal_dir.join(format!("{}-{}.json", info.id, info.revision));
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (c, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let opts = litshop_sync::SyncOptions {
                chunk_size: chunk_mib * 1024 * 1024,
                key,
            };
            let published = if let Some(desc) = descriptor.as_ref() {
                c.upload_unit_inventory_typed(
                    &id,
                    &unit_root,
                    &inventory,
                    &opts,
                    &journal,
                    expected_remote_plan.as_deref(),
                    desc,
                )?
            } else {
                c.upload_unit_inventory(
                    &id,
                    &unit_root,
                    &inventory,
                    &opts,
                    &journal,
                    expected_remote_plan.as_deref(),
                )?
            };
            print_json(&published)?;
        }
        Command::DavHeadUnit { id, url, username } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (c, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            print_json(&c.read_remote_unit_manifest(&id, &key)?)?;
        }
        Command::DavPullUnit {
            id,
            url,
            username,
            full,
            prior_plan,
        } => {
            use litshop_sync::SyncLibrary;
            let parsed = id.len() == 36
                && id.bytes().enumerate().all(|(i, b)| {
                    if [8, 13, 18, 23].contains(&i) {
                        b == b'-'
                    } else {
                        b.is_ascii_digit() || (b'a'..=b'f').contains(&b)
                    }
                });
            if !parsed || id == litshop_sync::ORGANIZATION_CONTROL_UNIT_ID {
                bail!("Invalid/reserved unit ID");
            }
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (c, key) = remote_client(&url, username.as_deref(), password.as_deref())?;

            let expected = c
                .read_remote_unit_manifest(&id, &key)?
                .context("No committed remote unit")?;
            let inbox = lib.root().join("sync-unit-inbox");
            fs::create_dir_all(&inbox)?;
            let inv = expected
                .files
                .iter()
                .map(|f| litshop_sync::InventoryFile {
                    relative_path: f.relative_path.clone(),
                    size: f.size,
                    sha256: f.sha256.clone(),
                })
                .collect::<Vec<_>>();
            let packed = expected
                .transport
                .as_ref()
                .is_some_and(|d| d.kind == litshop_sync::UnitTransportKind::PackedV2);
            let mut adapter = litshop_sync_native::NativeSyncLibrary::new(&mut lib)?;
            let local = adapter.local_unit(&id)?;
            if let Some(local) = local.as_ref() {
                let current = litshop_sync::inventory_tree_sha256(&local.inventory)?;
                if current == expected.tree_sha256
                    && adapter.unit_transport_descriptor(&id)? == expected.transport
                {
                    println!("Already at authenticated remote unit revision");
                    return Ok(());
                }
                if !full {
                    if packed && adapter.unit_transport_descriptor(&id)?.is_some() {
                        if let Some(prior) =
                            prior_plan.as_deref().or(expected.parent_plan_id.as_deref())
                        {
                            let old = c.read_remote_unit_revision_manifest(&id, prior, &key)?;
                            if old.tree_sha256 == current
                                && old.transport.as_ref().is_some_and(|d| {
                                    d.kind == litshop_sync::UnitTransportKind::PackedV2
                                })
                            {
                                let dest =
                                    inbox.join(format!("{id}-{}-packed-sparse", expected.plan_id));
                                let (actual, offsets) = c.download_packed_unit_delta(
                                    &id,
                                    prior,
                                    &dest,
                                    &key,
                                    &local.inventory,
                                )?;
                                if actual != expected {
                                    bail!("Remote changed during packed sparse fetch; candidate retained")
                                }
                                adapter.apply_packed_sparse(
                                    &id,
                                    &dest,
                                    &local.inventory,
                                    &inv,
                                    &offsets,
                                    expected.transport.as_ref().unwrap().tombstone,
                                )?;
                                println!("{id}");
                                return Ok(());
                            }
                        }
                        bail!("No exact packed prior matches local content; specify --prior-plan or use --full for explicit candidate reconciliation");
                    }
                    if !packed && adapter.unit_transport_descriptor(&id)?.is_none() {
                        let dest = inbox.join(format!("{id}-{}-sparse", expected.plan_id));
                        let actual = c.download_unit_changes(&id, &dest, &key, &local.inventory)?;
                        if actual != expected {
                            bail!("Remote changed during sparse fetch; candidate retained")
                        }
                        // The legacy manifest's latest native record encodes deletion.
                        let deleted = litshop_sync_native::legacy_stage_tombstone(&dest, &inv)?;
                        adapter.apply_sparse(&id, &dest, &inv, deleted)?;
                        println!("{id}");
                        return Ok(());
                    }
                    bail!("Native layout differs; use --full for an authenticated migration/reconciliation candidate");
                }
            }
            let dest = inbox.join(format!("{id}-{}-full", expected.plan_id));
            let actual = c.download_unit_revision(&id, &expected.plan_id, &dest, &key)?;
            if actual != expected {
                bail!("Remote differs from exact reviewed manifest; candidate retained")
            }
            let deleted = if packed {
                expected.transport.as_ref().unwrap().tombstone
            } else {
                litshop_sync_native::legacy_stage_tombstone(&dest, &inv)?
            };
            if local.is_none() {
                adapter.recover_full(&id, &dest, &inv, deleted)?;
            } else if !packed && adapter.unit_transport_descriptor(&id)?.is_none() {
                drop(adapter);
                lib.recover_unit_expected(&dest, &id)?;
            } else {
                adapter
                    .adopt_merged(&id, &dest, &inv, deleted)
                    .with_context(|| {
                        format!(
                            "Full candidate retained at {}; review divergent history",
                            dest.display()
                        )
                    })?;
            }
            println!("{id}");
        }
        Command::VerificationCacheStatus => print_json(&lib.verification_cache_report()?)?,
        Command::VerificationCacheConsolidate { confirm } => {
            if !confirm {
                bail!("Review local verification-cache status and pass --confirm; recognized legacy cache files will be retired, no authority is removed");
            }
            print_json(&lib.consolidate_verification_cache()?)?;
        }
        Command::VerificationCacheReset { confirm } => {
            if !confirm {
                bail!("Pass --confirm to quarantine the local disposable verification cache, not the library or its index");
            }
            print_json(&lib.reset_verification_cache()?)?;
        }
        Command::MigrateUnitPack { id, confirm } => {
            if !confirm {
                bail!("Review verified legacy backup and pass --confirm for copy-on-write layout migration");
            }
            lib.migrate_unit_to_pack(&id)?;
            print_json(&lib.unit_pack_inventory(&id, true)?)?;
        }
        Command::DavScrub { id, url, username } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (c, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let report = c.scrub_remote_unit(&id, &key)?;
            print_json(&report)?;
            if !report.healthy || report.head_still_current != Some(true) {
                bail!(
                    "Remote integrity verification failed or HEAD changed; no repair was performed"
                )
            }
        }
        Command::DavCompactPlan {
            id,
            url,
            username,
            container_mib,
            paged,
        } => {
            if !(1..=64).contains(&container_mib) {
                bail!("container-mib must be between 1 and 64");
            }
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;

            let bytes = container_mib * 1024 * 1024;
            let plan = if paged {
                client.plan_unit_paged_compaction(&id, &key, bytes)?
            } else {
                client.plan_unit_compaction(&id, &key, bytes)?
            };
            print_json(&plan)?;
            eprintln!("Read-only candidate inventory. Phase A adds authenticated duplicate containers; old paths retained. No physical file-count reduction claimed.");
        }
        Command::DavCompactExecute {
            plan,
            url,
            username,
            confirm,
            old_clients_isolated,
        } => {
            if !confirm {
                bail!("Review exact compaction candidates and compatibility gate; pass --confirm to publish duplicate containers. Original paths are not deleted.");
            }
            let plan: litshop_sync::UnitCompactionPlan = bounded_json(&plan)?;
            ensure!(
                !plan.paged_map || old_clients_isolated,
                "Paged-map upgrade requires --old-clients-isolated after upgrading or isolating every incompatible client"
            );
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let journal = litshop_sync_native::unit_compaction_journal(
                &lib,
                &plan,
                &litshop_sync_native::maintenance_server_identity(&url, &key),
            )?;
            let report = client.execute_unit_compaction(&plan, &key, &journal)?;
            print_json(&report)?;
            ensure!(
                report.deleted_objects == 0,
                "unexpected compaction deletion; inspect remote integrity"
            );
        }
        Command::DavCombinedPlan {
            id,
            url,
            username,
            container_mib,
        } => {
            ensure!(
                (1..=64).contains(&container_mib),
                "container-mib must be between 1 and 64"
            );
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let plan = client.plan_combined_maintenance(&id, &key, container_mib * 1024 * 1024)?;
            print_json(&plan)?;
            eprintln!("Read-only plan, already upgraded direct/paged unit only. One copy-only publication; separately review both reclaim plans and verified backups. No deletions.");
        }
        Command::DavCombinedExecute {
            plan,
            url,
            username,
            confirm,
        } => {
            ensure!(confirm, "Review the exact combined copy plan, then pass --confirm. Original objects are not deleted.");
            let plan: litshop_sync::CombinedMaintenancePlan = bounded_json(&plan)?;
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let journal = litshop_sync_native::combined_maintenance_journal(
                &lib,
                &plan,
                &litshop_sync_native::maintenance_server_identity(&url, &key),
            )?;
            let report = client.execute_combined_maintenance(&plan, &key, &journal)?;
            print_json(&report)?;
            ensure!(
                report.deleted_objects == 0,
                "unexpected combined maintenance deletion; inspect remote integrity"
            );
        }
        Command::DavCompactInspect { id, url, username } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let report = client.inspect_unit_compaction(&id, &key)?;
            print_json(&report)?;
            if !report.map_and_containers_healthy {
                bail!("Relocation map or container integrity failed");
            }
            if !report.originals_intact {
                eprintln!("Some legacy original remote object paths differ or are missing. Verified mapped copies are distinct; review report. No automatic deletion or repair.");
            }
        }
        Command::DavReclaimPlan { id, url, username } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            print_json(&client.plan_unit_reclaim(&id, &key)?)?;
            eprintln!("Read-only review. These candidates are redundant exact source paths, not obsolete revisions. Create and independently verify a separate backup before considering any removal.");
        }
        Command::DavReclaimBackup {
            plan,
            backup,
            url,
            username,
        } => {
            let plan: litshop_sync::UnitReclaimPlan = bounded_json(&plan)?;
            let backup = litshop_sync_native::independent_reclaim_location(lib.root(), &backup)?;
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let receipt = client.create_unit_reclaim_backup(&plan, &key, &backup)?;
            print_json(&receipt)?;
            eprintln!("Backed up committed unit history. Keep this independent backup outside both the library and WebDAV; retain the existing key for encrypted backups. This is not a whole-library/catalog backup.");
        }
        Command::DavReclaimExecute {
            plan,
            backup,
            url,
            username,
            old_clients_isolated,
            confirm,
        } => {
            ensure!(confirm && old_clients_isolated,
                "Reclaim requires exact plan review and verified independent backup; explicitly pass --confirm and --old-clients-isolated only after isolating all obsolete or non-cooperating clients. Otherwise retain both copies.");
            let plan: litshop_sync::UnitReclaimPlan = bounded_json(&plan)?;
            let backup = litshop_sync_native::independent_reclaim_location(lib.root(), &backup)?;
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let journal = litshop_sync_native::unit_reclaim_journal(
                &lib,
                &plan,
                &litshop_sync_native::maintenance_server_identity(&url, &key),
            )?;
            let receipt = client.execute_unit_reclaim(
                &plan,
                &key,
                &backup,
                &journal,
                old_clients_isolated,
            )?;
            print_json(&receipt)?;
            eprintln!("Only authenticated redundant source files were eligible. No catalog, history identity, container, map, or unknown object was pruned.");
        }
        Command::DavDirectConsolidatePlan {
            id,
            url,
            username,
            container_mib,
        } => {
            ensure!(
                (1..=64).contains(&container_mib),
                "container-mib must be between 1 and 64"
            );
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let plan = client.plan_direct_container_consolidation(
                &id,
                &key,
                container_mib * 1024 * 1024,
            )?;
            print_json(&plan)?;
            eprintln!("Copy-only candidate inventory. All currently committed direct source containers remain. Older clients must be upgraded or isolated before this explicit storage format change.");
        }
        Command::DavDirectConsolidateExecute {
            plan,
            url,
            username,
            confirm,
            old_clients_isolated,
        } => {
            ensure!(confirm && old_clients_isolated, "Review and confirm the exact plan, and independently isolate incompatible clients before publishing gate4. No source deletion.");
            let plan: litshop_sync::DirectConsolidationPlan = bounded_json(&plan)?;
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let journal = litshop_sync_native::direct_container_journal(
                &lib,
                &plan.unit_id,
                &plan,
                &litshop_sync_native::maintenance_server_identity(&url, &key),
                false,
            )?;
            let report = client.execute_direct_container_consolidation(&plan, &key, &journal)?;
            ensure!(
                report.deleted_objects == 0,
                "Unexpected source deletion; preserve evidence and inspect remote integrity"
            );
            print_json(&report)?;
        }
        Command::DavDirectGateRepairPlan { id, url, username } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let plan = client.plan_direct_gate_repair(&id, &key)?;
            print_json(&plan)?;
            eprintln!("Read-only gate completion plan for a verified partial root3 publish. No history, source, storage root or bundle is removed or rewritten. Do not execute unless every incompatible or out-of-protocol client is isolated.");
        }
        Command::DavDirectGateRepairExecute {
            plan,
            url,
            username,
            confirm,
            old_clients_isolated,
        } => {
            ensure!(confirm && old_clients_isolated,
                "Gate completion requires exact plan review and explicit isolation of every incompatible or out-of-protocol client. Never force an unverified reset.");
            let plan: litshop_sync::DirectGateRepairPlan = bounded_json(&plan)?;
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let receipt = client.execute_direct_gate_repair(&plan, &key, old_clients_isolated)?;
            print_json(&receipt)?;
            eprintln!("Only the verified DIRHEAD compatibility gate was completed. No source deletion, history rewrite or storage-map replacement.");
        }
        Command::DavDirectReclaimPlan { id, url, username } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let plan = client.plan_direct_container_reclaim(&id, &key)?;
            print_json(&plan)?;
            eprintln!("Read-only exact duplicate plan. No source removal without independent full history backup, per-container reconstruction, and an explicitly reviewed fence.");
        }
        Command::DavDirectReclaimBackup {
            plan,
            backup,
            url,
            username,
        } => {
            let plan: litshop_sync::DirectContainerReclaimPlan = bounded_json(&plan)?;
            ensure!(
                plan.unit_id == plan.backup_plan.unit_id,
                "direct reclaim backup unit differs"
            );
            let backup = litshop_sync_native::independent_reclaim_location(lib.root(), &backup)?;
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;

            let receipt = client.create_unit_reclaim_backup(&plan.backup_plan, &key, &backup)?;
            ensure!(
                litshop_sync::verify_direct_container_reclaim_backup(&plan, &key, &backup)? == receipt,
                "direct source backup reconstruction differs"
            );
            print_json(&receipt)?;
            eprintln!("Complete authenticated unit history backed up. Keep backup and key in an independent failure domain; no source deletion performed.");
        }
        Command::DavDirectReclaimExecute {
            plan,
            backup,
            url,
            username,
            confirm,
            old_clients_isolated,
        } => {
            ensure!(confirm && old_clients_isolated, "Direct reclaim requires exact plan review, independently verified complete backup, and explicit isolation of every old/out-of-protocol client. Otherwise retain both copies.");
            let plan: litshop_sync::DirectContainerReclaimPlan = bounded_json(&plan)?;
            let backup = litshop_sync_native::independent_reclaim_location(lib.root(), &backup)?;
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let journal = litshop_sync_native::direct_container_journal(
                &lib,
                &plan.unit_id,
                &plan,
                &litshop_sync_native::maintenance_server_identity(&url, &key),
                true,
            )?;
            let receipt = client.execute_direct_container_reclaim(
                &plan,
                &key,
                &backup,
                &journal,
                old_clients_isolated,
            )?;
            print_json(&receipt)?;
            eprintln!("Only exact mapped direct-source duplicates eligible; no revision, unknown object, catalog, original media, or bundle target reclaimed.");
        }
        Command::DavRepair {
            id,
            url,
            username,
            expected_remote_plan,
            paths,
            chunk_mib,
            confirm,
        } => {
            if !confirm {
                bail!("Review deep-scrub report and pass --confirm explicitly")
            }
            if !(8..=256).contains(&chunk_mib) {
                bail!("chunk-mib must be between 8 and 256")
            }
            let (info, descriptor) = native_physical_unit(&lib, &id, true)?;
            let inventory: Vec<_> = info
                .files
                .into_iter()
                .map(|f| litshop_sync::InventoryFile {
                    relative_path: f.relative_path,
                    size: f.size,
                    sha256: f.sha256,
                })
                .collect();
            let journal_dir = lib.root().join("sync-unit-journal");
            fs::create_dir_all(&journal_dir)?;
            // Distinct from regular upload and tied to the expected remote revision. The
            // sync layer authenticates the repair path set in its resume journal.
            let journal = journal_dir.join(format!("{}-{}-repair.json", info.id, info.revision));
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let opts = litshop_sync::SyncOptions {
                chunk_size: chunk_mib * 1024 * 1024,
                key,
            };
            let result = if let Some(desc) = descriptor.as_ref() {
                client.upload_unit_inventory_typed_repair(
                    &id,
                    &lib.unit_path(&id)?,
                    &inventory,
                    &opts,
                    &journal,
                    &expected_remote_plan,
                    &paths,
                    desc,
                )?
            } else {
                client.upload_unit_inventory_repair(
                    &id,
                    &lib.unit_path(&id)?,
                    &inventory,
                    &opts,
                    &journal,
                    &expected_remote_plan,
                    &paths,
                )?
            };
            print_json(&result)?;
        }
        Command::DavDiscover { url, username } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (c, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            print_json(&c.list_remote_units(&key)?)?;
        }
        Command::DavRecoverAll {
            url,
            username,
            execute,
            allow_partial,
            plaintext_steps,
            semantic_steps,
            pdf_steps,
            pdf_pages_per_step,
            pdfium,
            tesseract,
            tessdata,
            ocr_languages,
        } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (c, key) = remote_client(&url, username.as_deref(), password.as_deref())?;

            let discovery = c.list_remote_units(&key)?;
            if !execute {
                print_json(&discovery)?;
                eprintln!("Preview only. Each independent unit head is authenticated; this is not an old atomic library snapshot. Use --execute to recover.");
                return Ok(());
            }
            let mut report = litshop_sync_native::recover_independent_units(
                &c,
                &mut lib,
                &key,
                &discovery,
                allow_partial,
            )?;
            let verified_ids = report
                .restored
                .iter()
                .chain(&report.unchanged)
                .cloned()
                .collect::<Vec<_>>();
            let text = match pdf_commands::recover(
                &mut lib,
                &verified_ids,
                pdfium.as_deref(),
                tesseract,
                tessdata,
                litshop_pdf::ocr::OcrOptions {
                    languages: ocr_languages,
                    ..Default::default()
                },
                pdf_steps,
                pdf_pages_per_step,
            ) {
                Ok(text) => text,
                Err(error) => litshop_index_native::pdf::PdfRecoveryReport {
                    pending: std::collections::BTreeMap::from([(
                        "derived-index".into(),
                        format!("Fulltext recovery interrupted: {error:#}"),
                    )]),
                    ..Default::default()
                },
            };
            // Advance only authenticated recovered/unchanged source identities.
            // The cursor is atomically published by Core after each bounded
            // step, so process interruption leaves the prior projection usable.
            let initial_index_warnings = report.index_warnings.clone();
            let verified_set: std::collections::BTreeSet<_> =
                verified_ids.iter().cloned().collect();
            let (plaintext_report, semantic_report) = continuation::advance(
                &mut lib,
                Some(&verified_set),
                plaintext_steps,
                semantic_steps,
            );
            // The adapter's first report captured the pre-extraction status.
            // Re-evaluate the live, committed index: don't let an old partial
            // warning mask successful continuation, nor drop any current error.
            report.index_warnings = match lib.refresh_projection(false) {
                Ok(refresh) => refresh.warnings,
                Err(error) => vec![format!("projection reconciliation: {error:#}")],
            };
            match lib.index_status() {
                Ok(status) if status.complete => {}
                Ok(status) => report.index_warnings.push(format!(
                    "projection incomplete: {} pending; expected source coverage={}",
                    status.pending, status.source_coverage_complete
                )),
                Err(error) => report
                    .index_warnings
                    .push(format!("projection status: {error:#}")),
            }
            if let Err(error) = lib.verify_index() {
                report
                    .index_warnings
                    .push(format!("projection integrity: {error:#}"));
            }
            report.index_verified = report.index_warnings.is_empty()
                && plaintext_report.errors.is_empty()
                && semantic_report.errors.is_empty();
            let (coverage, coverage_complete, coverage_error) =
                match lib.index_source_coverage_summary() {
                    Ok(summary) => {
                        let complete = summary.source_coverage_complete;
                        (Some(summary), complete, None)
                    }
                    Err(error) => (
                        None,
                        false,
                        Some(format!("Source coverage unavailable: {error:#}")),
                    ),
                };
            let full_index_complete = report.failures.is_empty()
                && report.discovery_errors.is_empty()
                && report.unpublished.is_empty()
                && report.organization_restored
                && report.index_verified
                && text.pending.is_empty()
                && coverage_complete;
            print_json(
                &serde_json::json!({"recovery":report,"fulltext":text,"initial_index_warnings":initial_index_warnings,"plaintext_continuation":plaintext_report,"semantic_continuation":semantic_report,"source_coverage":coverage,"source_coverage_error":coverage_error,"complete_discovered_index":full_index_complete,
                "atomic_library_snapshot":false,"scope":"all independently discovered and authenticated units only; missing unknown items cannot be inferred; audio/video metadata-only coverage does not assert speech transcription"}),
            )?;
            if !full_index_complete {
                bail!("Independent recovery preserved verified data, but complete index acceptance is pending; inspect exact report");
            }
        }
        Command::CatalogHead {
            url,
            username,
            historical,
        } => {
            let pw = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), pw.as_deref())?;

            if let Some(id) = historical {
                print_json(&client.read_library_catalog_revision(&id, &key)?)?;
            } else {
                print_json(&client.read_library_catalog(&key)?)?;
            }
        }
        Command::CatalogRebuild {
            url,
            username,
            confirm,
        } => {
            use litshop_sync::SyncLibrary;
            if !confirm {
                bail!("Review independent recovery report; pass --confirm explicitly to publish a new catalog");
            }
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (c, key) = remote_client(&url, username.as_deref(), password.as_deref())?;

            if c.read_library_catalog(&key)?.is_some() {
                bail!("An authenticated catalog already exists; use reviewed sync coordinator, never replace it here");
            }
            let discovery = c.list_remote_units(&key)?;
            if !discovery.errors.is_empty() || !discovery.unpublished.is_empty() {
                bail!("Incomplete independent discovery; cannot publish a complete new catalog");
            }
            let control = discovery.organization_control.as_ref().context(
                "Missing independent organization control; complete catalog cannot be rebuilt",
            )?;
            let org = lib.organization_snapshot()?;
            let temp = tempfile::tempdir_in(lib.root())?;
            let dest = temp.path().join("control");
            let fetched =
                c.download_unit_revision(&control.unit_id, &control.plan_id, &dest, &key)?;
            if &fetched != control
                || litshop_core::inspect_organization_control(&dest.join("organization.control"))?
                    .current
                    != org
            {
                bail!(
                    "Independent organization control differs from locally recovered definitions"
                );
            }
            // Full local inventory verification precedes publication.
            let ids = lib.list_unit_ids()?;
            for id in &ids {
                lib.verify_unit(id)?;
            }
            let adapter = litshop_sync_native::NativeSyncLibrary::new(&mut lib)?;
            let locals = adapter
                .list_units()?
                .into_iter()
                .map(|u| (u.unit_id.clone(), u))
                .collect::<std::collections::BTreeMap<_, _>>();
            if locals.len() != discovery.units.len() {
                bail!("Recovered local unit set differs from authenticated independent heads");
            }
            let mut tombstones = Vec::new();
            for manifest in &discovery.units {
                let local = locals
                    .get(&manifest.unit_id)
                    .context("Missing local recovered unit")?;
                if litshop_sync::inventory_tree_sha256(&local.inventory)? != manifest.tree_sha256
                    || adapter.unit_transport_descriptor(&manifest.unit_id)? != manifest.transport
                {
                    bail!("Recovered local tree/transport differs from independent remote head");
                }
                if local.tombstone {
                    tombstones.push(local.unit_id.clone());
                }
            }
            let metadata = litshop_sync_native::encode_organization(&org)?;
            let catalog = c.publish_library_catalog_with_control(
                &key,
                None,
                &discovery.units,
                &tombstones,
                &metadata,
                control,
            )?;
            print_json(
                &serde_json::json!({"new_catalog":catalog,"recovered_old_atomic_history":false}),
            )?;
        }
        Command::CatalogPublish {
            url,
            username,
            expected_catalog,
            mut units,
            all,
            confirm,
            chunk_mib,
        } => {
            if !confirm {
                bail!("Explicit --confirm is required to publish a library catalog")
            }
            if !(8..=256).contains(&chunk_mib) {
                bail!("chunk-mib must be between 8 and 256")
            }
            if all && !units.is_empty() {
                bail!("Choose --all or concrete --unit values")
            }
            if all {
                for entry in fs::read_dir(lib.root().join("units"))? {
                    let entry = entry?;
                    if !entry.file_type()?.is_dir() || entry.file_type()?.is_symlink() {
                        bail!("Unrecognized local unit entry")
                    }
                    units.push(
                        entry
                            .file_name()
                            .into_string()
                            .map_err(|_| anyhow!("Non UTF-8 unit ID"))?,
                    );
                }
            }
            if units.is_empty() {
                bail!("Specify at least one --unit, or --all")
            }
            units.sort();
            units.dedup();
            for id in &units {
                if lib.is_unit_packed(id)? {
                    bail!("Packed V2 library publication requires reviewed sync-preview/sync-execute (or catalog-rebuild after independent recovery), not the legacy selected-unit command");
                }
            }
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (c, key) = remote_client(&url, username.as_deref(), password.as_deref())?;

            let previous = c.read_library_catalog(&key)?;
            let local_organization = lib.organization_snapshot()?;
            let remote_organization = previous
                .as_ref()
                .and_then(|cat| cat.metadata.as_ref())
                .map(litshop_sync_native::decode_organization)
                .transpose()?;
            if local_organization != litshop_core::OrganizationSnapshot::default()
                && remote_organization.as_ref() != Some(&local_organization)
            {
                bail!("Library organization changed; use sync-preview and reviewed sync-execute to preserve authoritative collection/saved-search state")
            }
            let current = previous.as_ref().map(|c| c.catalog_id.as_str());
            if current != expected_catalog.as_deref() {
                bail!("Catalog changed; inspect authenticated current catalog and supply exact expected ID")
            }
            let prior: std::collections::BTreeMap<_, _> = previous
                .as_ref()
                .map(|cat| {
                    cat.entries
                        .iter()
                        .map(|e| (e.unit_id.as_str(), e))
                        .collect()
                })
                .unwrap_or_default();
            let opts = litshop_sync::SyncOptions {
                key,
                chunk_size: chunk_mib * 1024 * 1024,
            };
            let journals = lib.root().join("sync-unit-journal");
            fs::create_dir_all(&journals)?;
            let mut selected = Vec::new();
            let mut deleted = Vec::new();
            // Native Library writer lock freezes this selected local snapshot.
            // Per-unit heads may advance independently, but the library catalog
            // retains the exact authenticated immutable plan until final publication.
            for id in units {
                let m = lib.load(&id)?;
                let info = lib.unit_inventory(&id, false)?;
                let local = native_inventory(&info);
                let existing = c.read_remote_unit_manifest(&id, &key)?;
                let prior_plan = prior.get(id.as_str()).map(|e| e.plan_id.as_str());
                let actual = match existing {
                    Some(current) if inventory_equal(&info.files, &remote_inventory(&current)) => {
                        // Idempotent restart after prior attempt advanced a unit head but
                        // not catalog head. Exact same content is authenticated.
                        let journal =
                            journals.join(format!("{}-{}-catalog.json", id, info.revision));
                        c.upload_unit_inventory(
                            &id,
                            &lib.unit_path(&id)?,
                            &local,
                            &opts,
                            &journal,
                            Some(&current.plan_id),
                        )?
                    }
                    current => {
                        if current.as_ref().map(|r| r.plan_id.as_str()) != prior_plan {
                            bail!("Unit {} has an independently changed remote head; reconcile before catalog publication. Prior catalog unchanged.",id);
                        }
                        let journal =
                            journals.join(format!("{}-{}-catalog.json", id, info.revision));
                        c.upload_unit_inventory(
                            &id,
                            &lib.unit_path(&id)?,
                            &local,
                            &opts,
                            &journal,
                            prior_plan,
                        )?
                    }
                };
                eprintln!("Verified unit {} plan {}", id, actual.plan_id);
                if m.deleted {
                    deleted.push(id.clone());
                }
                selected.push(actual);
            }
            // Even if above interrupted, previous catalog remains valid and its immutable
            // references recoverable. Only one conditional catalog pointer update publishes.
            print_json(&c.publish_library_catalog(
                &key,
                expected_catalog.as_deref(),
                &selected,
                &deleted,
            )?)?;
        }
        Command::CatalogRestore {
            url,
            username,
            historical,
            execute,
        } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (c, key) = remote_client(&url, username.as_deref(), password.as_deref())?;

            let verified = c
                .open_library_catalog(historical.as_deref(), &key)?
                .context("No committed library catalog")?;
            if !execute {
                print_json(verified.catalog())?;
                return Ok(());
            }
            let old_organization = lib.organization_snapshot()?;
            let catalog_organization = verified
                .catalog()
                .metadata
                .as_ref()
                .map(litshop_sync_native::decode_organization)
                .transpose()?;
            if let Some(ref candidate) = catalog_organization {
                if old_organization != litshop_core::OrganizationSnapshot::default()
                    && &old_organization != candidate
                {
                    bail!("Catalog organization differs from existing native state; review coordinator sync conflict, or restore into a fresh library")
                }
            }
            let inbox = lib.root().join("catalog-recovery");
            fs::create_dir_all(&inbox)?;
            let mut installed = Vec::new();
            let mut failures = std::collections::BTreeMap::<String, String>::new();
            for entry in &verified.catalog().entries {
                use litshop_sync::SyncLibrary;
                let id = &entry.unit_id;
                let result = (|| -> Result<String> {
                    let expected = c.read_catalog_unit_manifest(&verified, id, &key, true)?;
                    let inv = expected
                        .files
                        .iter()
                        .map(|f| litshop_sync::InventoryFile {
                            relative_path: f.relative_path.clone(),
                            size: f.size,
                            sha256: f.sha256.clone(),
                        })
                        .collect::<Vec<_>>();
                    let mut adapter = litshop_sync_native::NativeSyncLibrary::new(&mut lib)?;
                    let local = adapter.local_unit(id)?;
                    if let Some(info) = local.as_ref() {
                        if litshop_sync::inventory_tree_sha256(&info.inventory)? == expected.tree_sha256
                            && adapter.unit_transport_descriptor(id)? == expected.transport
                        {
                            return Ok(id.clone());
                        }
                        if expected.transport.is_none()
                            && adapter.unit_transport_descriptor(id)?.is_none()
                        {
                            let dest = inbox.join(format!("{}-{}-sparse", id, entry.plan_id));
                            let actual = c.download_catalog_unit_changes(
                                &verified,
                                id,
                                &dest,
                                &key,
                                &info.inventory,
                                true,
                            )?;
                            if actual != expected {
                                bail!("Catalog exact version mismatch")
                            }
                            adapter.apply_sparse(id, &dest, &inv, entry.tombstone)?;
                            return Ok(id.clone());
                        }
                    }
                    // Historical packed catalog recovery is full candidate;
                    // normal coordinator sync remains suffix-only.
                    let dest = inbox.join(format!("{}-{}-full", id, entry.plan_id));
                    let actual = c.download_catalog_unit(&verified, id, &dest, &key, true)?;
                    if actual != expected {
                        bail!("Catalog exact version mismatch")
                    }
                    if local.is_none() {
                        adapter.recover_full(id, &dest, &inv, entry.tombstone)?;
                    } else {
                        adapter.adopt_merged(id, &dest, &inv, entry.tombstone)?;
                    }
                    Ok(id.clone())
                })();
                match result {
                    Ok(id) => installed.push(id),
                    Err(e) => {
                        failures.insert(id.clone(), format!("{e:#}"));
                    }
                }
            }
            if failures.is_empty() {
                if let Some(candidate) = catalog_organization.as_ref() {
                    if let Some(control) = verified.catalog().organization_control.as_ref() {
                        let dest = inbox.join(format!("organization-{}", control.plan_id));
                        let actual =
                            c.download_catalog_organization_control(&verified, &dest, &key)?;
                        if actual.plan_id != control.plan_id
                            || actual.tree_sha256 != control.tree_sha256
                        {
                            bail!("Catalog control exact version mismatch")
                        }
                        let path = dest.join("organization.control");
                        if litshop_core::inspect_organization_control(&path)?.current != *candidate {
                            bail!("Catalog control metadata differs")
                        }
                        if old_organization == litshop_core::OrganizationSnapshot::default() {
                            lib.restore_organization_control(&path)?;
                        } else {
                            lib.retain_organization_control(&path, candidate)?;
                        }
                    } else {
                        lib.apply_organization_snapshot(&old_organization, candidate)?;
                    }
                }
            }
            print_json(
                &serde_json::json!({"catalog":verified.catalog().catalog_id,"restored":installed,"failures":failures,"prior_local_data_preserved":true,"organization_restored":catalog_organization.is_some() && failures.is_empty()}),
            )?;
            if !failures.is_empty() {
                bail!("Catalog recovery completed with conflicts; candidate files retained")
            }
        }
        Command::SyncPreview { url, username } => {
            use litshop_sync::SyncLibrary;
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let adapter = litshop_sync_native::NativeSyncLibrary::new(&mut lib)?;
            let local = adapter.list_units()?;
            let metadata = adapter.read_library_metadata()?;
            print_json(&client.preview_library_sync_with_metadata(
                &adapter.state_dir(),
                adapter.identity(),
                &key,
                &local,
                metadata.as_ref(),
            )?)?;
        }
        Command::SyncStatus { url, username } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let adapter = litshop_sync_native::NativeSyncLibrary::new(&mut lib)?;
            let status = client.read_sync_status(&adapter.state_dir(), adapter.identity(), &key)?;
            print_json(
                &serde_json::json!({"local_device_identity":adapter.identity(),"status":status}),
            )?;
        }
        Command::SyncAbandon {
            transaction_id,
            url,
            username,
            confirm,
        } => {
            if !confirm {
                bail!("Abandon only after reviewing retained transaction; pass --confirm")
            }
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let adapter = litshop_sync_native::NativeSyncLibrary::new(&mut lib)?;
            client.abandon_library_sync(
                &adapter.state_dir(),
                adapter.identity(),
                &key,
                &transaction_id,
            )?;
            println!("Active transaction cleared; all evidence retained, inspect a new sync preview before continuing");
        }
        Command::SyncResetDevice {
            url,
            username,
            expected_identity,
            confirm,
        } => {
            if !confirm {
                bail!("Explicit --confirm is required; reset archives the device-only baseline and retained transaction files")
            }
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            {
                let adapter = litshop_sync_native::NativeSyncLibrary::new(&mut lib)?;
                if adapter.identity() != expected_identity {
                    bail!("Local device identity changed")
                }
                let status =
                    client.read_sync_status(&adapter.state_dir(), adapter.identity(), &key)?;
                if status.pending_transaction_id.is_some() {
                    bail!("Resume or explicitly abandon the pending transaction before resetting baseline")
                }
            }
            let archived = litshop_sync_native::archive_device_state(&mut lib, &expected_identity)?;
            print_json(
                &serde_json::json!({"archived_device_state":archived,"native_units_unchanged":true,"remote_unchanged":true,"next_preview_requires_new_baseline":true}),
            )?;
        }
        Command::SyncScrubInterval {
            url,
            username,
            days,
        } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let adapter = litshop_sync_native::NativeSyncLibrary::new(&mut lib)?;
            print_json(&client.configure_sync_scrub_interval(
                &adapter.state_dir(),
                adapter.identity(),
                &key,
                days,
            )?)?;
        }
        Command::SyncScrubLibrary {
            url,
            username,
            force,
        } => {
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let adapter = litshop_sync_native::NativeSyncLibrary::new(&mut lib)?;
            print_json(&client.scrub_library_if_due(
                &adapter.state_dir(),
                adapter.identity(),
                &key,
                force,
            )?)?;
        }
        Command::SyncMergeApprovals {
            preview,
            units,
            confirm,
        } => {
            use litshop_sync::SyncLibrary;
            if !confirm {
                bail!("Review merged native content and refreshed preview; pass --confirm to bind approved unit tree(s)")
            }
            let preview: litshop_sync::LibrarySyncPreview = bounded_json(&preview)?;
            if preview.pending_transaction_id.is_some() {
                bail!("Pending sync transaction must be recovered first")
            }
            let adapter = litshop_sync_native::NativeSyncLibrary::new(&mut lib)?;
            let mut approvals = Vec::new();
            let mut seen = std::collections::BTreeSet::new();
            for id in units {
                if !seen.insert(id.clone()) {
                    bail!("Duplicate merge-approved unit")
                }
                let unit = preview
                    .units
                    .iter()
                    .find(|u| u.unit_id == id && u.action == litshop_sync::SyncAction::Conflict)
                    .context("Unit has no conflict in refreshed preview")?;
                let local = unit.local.as_ref().context("No local merged content")?;
                let remote = unit
                    .remote
                    .as_ref()
                    .context("No authenticated remote conflict entry")?;
                let current = adapter.local_unit(&id)?.context("No current native unit")?;
                if litshop_sync::inventory_tree_sha256(&current.inventory)? != local.tree_sha256
                    || current.tombstone != local.tombstone
                {
                    bail!("Local merged content changed since preview")
                }
                approvals.push(litshop_sync::MergedPushApproval {
                    unit_id: id,
                    remote_plan_id: remote.plan_id.clone(),
                    local_tree_sha256: local.tree_sha256.clone(),
                });
            }
            print_json(&approvals)?;
        }
        Command::SyncOrganizationPreview { preview, choices } => {
            let preview: litshop_sync::LibrarySyncPreview = bounded_json(&preview)?;
            let adapter = litshop_sync_native::NativeSyncLibrary::new(&mut lib)?;
            adapter.validate_local_organization_preview(&preview)?;
            let choices: std::collections::BTreeMap<String, litshop_core::OrganizationMergeChoice> =
                choices
                    .map(|p| bounded_json(&p))
                    .transpose()?
                    .unwrap_or_default();
            print_json(&litshop_sync_native::preview_organization_merge(
                &preview, &choices,
            )?)?;
        }
        Command::SyncOrganizationApprove {
            preview,
            reviewed,
            choices,
            confirm,
        } => {
            if !confirm {
                bail!("Review the complete semantic organization merge and pass --confirm")
            }
            let preview: litshop_sync::LibrarySyncPreview = bounded_json(&preview)?;
            let adapter = litshop_sync_native::NativeSyncLibrary::new(&mut lib)?;
            adapter.validate_local_organization_preview(&preview)?;
            let reviewed: litshop_core::OrganizationMergePreview = bounded_json(&reviewed)?;
            let choices: std::collections::BTreeMap<String, litshop_core::OrganizationMergeChoice> =
                choices
                    .map(|p| bounded_json(&p))
                    .transpose()?
                    .unwrap_or_default();
            print_json(&litshop_sync_native::approve_organization_merge(
                &preview, &reviewed, &choices,
            )?)?;
        }
        Command::SyncExecute {
            preview,
            url,
            username,
            chunk_mib,
            merged_approvals,
            organization_choice,
            organization_merge,
            confirm,
        } => {
            if !confirm {
                bail!("Review exact preview and pass --confirm before syncing")
            }
            let preview: litshop_sync::LibrarySyncPreview = bounded_json(&preview)?;
            let approvals: Vec<litshop_sync::MergedPushApproval> = merged_approvals
                .map(|p| bounded_json(&p))
                .transpose()?
                .unwrap_or_default();
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let mut adapter = litshop_sync_native::NativeSyncLibrary::new(&mut lib)?;
            let state = adapter.state_dir();
            let choice = organization_choice.as_deref().map(|s| {
                if s == "local" {
                    litshop_sync::MetadataConflictChoice::Local
                } else {
                    litshop_sync::MetadataConflictChoice::Remote
                }
            });
            let options = coordinator_options(chunk_mib, key)?;
            let result = if let Some(path) = organization_merge {
                let merge: litshop_sync::MetadataMergeApproval = bounded_json(&path)?;
                client.execute_library_sync_with_metadata_merge(
                    &state,
                    &options,
                    &mut adapter,
                    &preview,
                    &approvals,
                    &merge,
                    None,
                )?
            } else {
                client.execute_library_sync_with_metadata_choice(
                    &state,
                    &options,
                    &mut adapter,
                    &preview,
                    &approvals,
                    choice,
                    None,
                )?
            };
            print_json(&result)?;
        }
        Command::SyncResume {
            url,
            username,
            chunk_mib,
            confirm,
        } => {
            if !confirm {
                bail!("Pass --confirm to resume the retained approved transaction")
            }
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            let mut adapter = litshop_sync_native::NativeSyncLibrary::new(&mut lib)?;
            let state = adapter.state_dir();
            print_json(&client.resume_library_sync(
                &state,
                &coordinator_options(chunk_mib, key)?,
                &mut adapter,
                None,
            )?)?;
        }
        Command::SyncStageConflict {
            preview,
            unit,
            destination,
            url,
            username,
        } => {
            let preview: litshop_sync::LibrarySyncPreview = bounded_json(&preview)?;
            if destination.exists() {
                bail!("Conflict staging destination must not exist")
            }
            let parent = destination
                .parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            if fs::canonicalize(parent)?.starts_with(lib.root().join("units")) {
                bail!("Conflict staging must be outside authoritative units directory")
            }
            let password = env::var("LIT_DAV_PASSWORD").ok();
            let (client, key) = remote_client(&url, username.as_deref(), password.as_deref())?;
            print_json(&client.stage_sync_conflict(&preview, &unit, &destination, &key)?)?;
        }
        Command::UnitMergePreview {
            id,
            remote_directory,
        } => {
            print_json(&lib.preview_unit_merge(&id, &remote_directory)?)?;
        }
        Command::UnitMergeApply {
            preview,
            remote_directory,
            choices,
            confirm,
        } => {
            if !confirm {
                bail!("Review all conflicts and pass --confirm before merging")
            }
            let preview: litshop_core::UnitMergePreview = bounded_json(&preview)?;
            let choices: std::collections::BTreeMap<String, litshop_core::UnitMergeChoice> =
                bounded_json(&choices)?;
            print_json(&lib.merge_unit(&preview, &remote_directory, &choices)?)?;
        }
        Command::CaptureHtml { input, url } => {
            println!(
                "{}",
                litshop_capture::html::capture_html(
                    &mut lib,
                    &bounded_html(&input)?,
                    url.as_deref(),
                    vec![]
                )?
            )
        }
        Command::TranslatorInputHtml {
            input,
            url,
            selectors,
            selected_ids,
            detect_only,
        } => {
            let mut request = litshop_capture::html::translator_web_input(
                &bounded_html(&input)?,
                &url,
                &selectors,
                selected_ids,
            )?;
            request.detect_only = detect_only;
            request.validate()?;
            print_json(&request)?;
        }
        Command::ImportBibliography { input } => {
            print_json(&litshop_capture::import_bibliography(&mut lib, &input)?)?;
        }
        Command::MetadataBatchInspect { operation_id } => {
            print_json(&lib.inspect_metadata_batch(&operation_id)?)?;
        }
        Command::MetadataBatchRetry {
            input,
            operation_id,
            start,
            count,
            confirm,
        } => {
            ensure!(
                confirm,
                "review the interrupted batch before explicitly retrying with --confirm"
            );
            print_json(&litshop_capture::retry_bibliography_metadata_batch(
                &mut lib,
                &input,
                &operation_id,
                start,
                count as usize,
            )?)?;
        }
        Command::ExportBibliography {
            format,
            include_notes,
            ids,
        } => {
            let format = match format.as_str() {
                "csl-json" => litshop_citations::BibliographyFormat::CslJson,
                "ris" => litshop_citations::BibliographyFormat::Ris,
                "bibtex" => litshop_citations::BibliographyFormat::BibTex,
                "biblatex" => litshop_citations::BibliographyFormat::BibLatex,
                "bibtex-classic" => litshop_citations::BibliographyFormat::BibTexClassic,
                "endnote" => litshop_citations::BibliographyFormat::EndNoteTagged,
                _ => unreachable!(),
            };
            print!(
                "{}",
                litshop_citations::export_bibliography_with_notes(&lib, &ids, format, include_notes)?
            );
        }
        Command::Organization => print_json(&lib.organization()?)?,
        Command::CollectionCreate {
            expected_revision,
            name,
            parent,
        } => println!(
            "{}",
            lib.create_collection(expected_revision, &name, parent.as_deref())?
        ),
        Command::CollectionRename {
            expected_revision,
            id,
            name,
        } => {
            lib.rename_collection(expected_revision, &id, &name)?;
            print_json(&lib.organization()?)?
        }
        Command::CollectionMove {
            expected_revision,
            id,
            parent,
        } => {
            lib.move_collection(expected_revision, &id, parent.as_deref())?;
            print_json(&lib.organization()?)?
        }
        Command::CollectionMembership {
            unit_id,
            expected_unit_revision,
            collection_id,
            remove,
        } => {
            lib.set_collection_membership(
                &unit_id,
                expected_unit_revision,
                &collection_id,
                !remove,
            )?;
            println!("Membership saved")
        }
        Command::SavedSearchCreate {
            expected_revision,
            name,
            query,
        } => println!(
            "{}",
            lib.create_saved_search(expected_revision, &name, bounded_json(&query)?)?
        ),
        Command::SavedSearchRun { id } => print_json(&lib.run_saved_search(&id)?)?,
        Command::CaptureJson { input } => {
            if fs::metadata(&input)?.len() > 96 * 1024 * 1024 {
                bail!("Capture JSON exceeds request limit")
            }
            let request: litshop_capture::CaptureRequest = serde_json::from_slice(&fs::read(&input)?)?;
            println!("{}", litshop_capture::capture(&mut lib, request)?);
        }
        Command::ResolveIdentifier {
            kind,
            value,
            provider,
            response,
        } => {
            use litshop_capture::{Identifier, IdentifierKind, IdentifierProvider};
            let kind = match kind.as_str() {
                "doi" => IdentifierKind::Doi,
                "isbn" => IdentifierKind::Isbn,
                "pmid" => IdentifierKind::Pmid,
                "arxiv" => IdentifierKind::Arxiv,
                _ => unreachable!(),
            };
            let identifier = Identifier { kind, value };
            let record = match (provider, response) {
                (Some(provider), Some(path)) => {
                    use std::io::Read;
                    const MAX_RESPONSE: u64 = 16 * 1024 * 1024;
                    let metadata = fs::metadata(&path)?;
                    ensure!(
                        metadata.is_file() && metadata.len() <= MAX_RESPONSE,
                        "Expected a regular local registry response file of at most 16 MiB"
                    );
                    let mut bytes = Vec::new();
                    fs::File::open(&path)?
                        .take(MAX_RESPONSE + 1)
                        .read_to_end(&mut bytes)?;
                    ensure!(
                        bytes.len() as u64 <= MAX_RESPONSE,
                        "Registry response exceeds 16 MiB"
                    );
                    let provider = match provider.as_str() {
                        "crossref" => IdentifierProvider::Crossref,
                        "datacite" => IdentifierProvider::Datacite,
                        "open-library" => IdentifierProvider::OpenLibrary,
                        "pubmed" => IdentifierProvider::Pubmed,
                        "arxiv" => IdentifierProvider::Arxiv,
                        _ => unreachable!(),
                    };
                    litshop_capture::parse_identifier_response(&identifier, provider, &bytes)?
                }
                (None, None) => litshop_capture::resolve_identifier(&identifier)?,
                _ => bail!("Specify both --provider and --response for offline identifier import"),
            };
            print_json(&litshop_capture::import_records(&mut lib, vec![record])?)?;
        }
        Command::FeedPreview { url } => {
            print_json(&litshop_capture::fetch_feed(&url)?)?;
        }
        Command::FeedSubscribe { url, title } => {
            print_json(&litshop_capture::feeds::subscribe(
                &mut lib,
                &url,
                title.as_deref(),
            )?)?;
        }
        Command::FeedList => {
            print_json(&litshop_capture::feeds::list_feeds(&lib)?)?;
        }
        Command::FeedRefresh { id } => {
            print_json(&litshop_capture::feeds::refresh(&mut lib, &id)?)?;
        }
        Command::FeedEntries { id, unread_only } => {
            print_json(&litshop_capture::feeds::entries(&lib, &id, unread_only)?)?;
        }
        Command::FeedMark {
            id,
            entry_id,
            unread,
        } => {
            print_json(&litshop_capture::feeds::mark_read(
                &mut lib, &id, &entry_id, !unread,
            )?)?;
        }
        Command::FeedEnable { id, disabled } => {
            print_json(&litshop_capture::feeds::set_enabled(&mut lib, &id, !disabled)?)?;
        }
        Command::FeedImport { id, entry_id } => {
            println!(
                "{}",
                litshop_capture::feeds::import_entry(&mut lib, &id, &entry_id)?
            );
        }
        Command::PdfIndex {
            id,
            attachment_id,
            pdfium,
            steps,
            pages_per_step,
        } => {
            let engine = litshop_pdf::PdfEngine::bind(pdfium.as_deref())?;
            let coverage = pdf_commands::run_selected(
                &mut lib,
                &id,
                &attachment_id,
                &engine,
                None,
                steps,
                pages_per_step,
            )?;
            if coverage.state != litshop_core::SourceCoverageState::Complete {
                eprintln!("PDF source coverage remains pending: {:?}", coverage.detail);
            }
            println!("Indexed {} pages; source unchanged", coverage.ranges.len());
        }
        Command::PdfOcrIndex {
            id,
            attachment_id,
            tesseract,
            tessdata,
            languages,
            dpi,
            force,
            pdfium,
            steps,
            pages_per_step,
        } => {
            let engine = litshop_pdf::PdfEngine::bind(pdfium.as_deref())?;
            let ocr = pdf_commands::bind_ocr(tesseract, tessdata)?;
            let options = litshop_pdf::ocr::OcrOptions {
                languages,
                dpi,
                force,
                ..Default::default()
            };
            let coverage = pdf_commands::run_selected(
                &mut lib,
                &id,
                &attachment_id,
                &engine,
                Some((&ocr, &options)),
                steps,
                pages_per_step,
            )?;
            if coverage.state != litshop_core::SourceCoverageState::Complete {
                eprintln!(
                    "PDF/OCR source coverage remains pending: {:?}",
                    coverage.detail
                );
            }
            println!(
                "Indexed {} OCR/native-text pages; immutable PDF unchanged",
                coverage.ranges.len()
            );
        }
        Command::IndexPdfPending => print_json(&lib.pending_pdf_indexes()?)?,
        Command::IndexPdfStart {
            id,
            attachment_id,
            pdfium,
            tesseract,
            tessdata,
            languages,
            dpi,
            force,
        } => {
            let engine = litshop_pdf::PdfEngine::bind(pdfium.as_deref())?;
            let ocr = tesseract
                .map(|path| pdf_commands::bind_ocr(path, tessdata))
                .transpose()?;
            let options = litshop_pdf::ocr::OcrOptions {
                languages,
                dpi,
                force,
                ..Default::default()
            };
            let cursor = litshop_index_native::pdf::prepare(
                &mut lib,
                &id,
                &attachment_id,
                &engine,
                ocr.as_ref().map(|e| (e, &options)),
            )?;
            let coverage = pdf_commands::coverage(&lib, &id, &attachment_id)?;
            print_json(&serde_json::json!({"cursor":cursor,"coverage":coverage}))?;
        }
        Command::IndexPdfAdvance {
            cursor,
            pdfium,
            tesseract,
            tessdata,
            max_pages,
        } => {
            let cursor: litshop_core::PdfIndexCursor = bounded_json(&cursor)?;
            let engine = litshop_pdf::PdfEngine::bind(pdfium.as_deref())?;
            let options = pdf_commands::cursor_ocr_options(&cursor);
            let ocr = match (options.as_ref(), tesseract) {
                (Some(_), Some(path)) => Some(pdf_commands::bind_ocr(path, tessdata)?),
                (Some(_), None) => bail!("Exact pending OCR policy requires a trusted runtime path"),
                (None, Some(_)) => bail!("Native-only task cannot change OCR policy during advance; start a new reviewed policy"),
                (None, None) => None,
            };
            let progress = litshop_index_native::pdf::advance(
                &mut lib,
                &cursor,
                &engine,
                ocr.as_ref().zip(options.as_ref()),
                max_pages,
                None,
                |_, _| Ok(()),
            )?;
            print_json(&progress)?;
        }
        Command::IndexPdfReset {
            id,
            attachment_id,
            confirm,
        } => {
            ensure!(confirm, "pass --confirm to reset only derived PDF receipts");
            let manifest = lib.load(&id)?;
            let attachment = manifest
                .attachments
                .iter()
                .find(|a| a.id == attachment_id)
                .context("PDF attachment not found")?;
            lib.reset_pdf_index(&id, &attachment_id, attachment.version)?;
            print_json(&pdf_commands::coverage(&lib, &id, &attachment_id)?)?;
        }
        Command::OcrCorrectionStore {
            id,
            attachment_id,
            page,
            text_file,
            expected_revision,
            confirm,
        } => {
            ensure!(confirm, "review human correction and pass --confirm");
            let manifest = lib.load(&id)?;
            ensure!(
                !manifest.deleted && manifest.revision == expected_revision,
                "unit revision changed; reload before correcting"
            );
            let attachment = manifest
                .attachments
                .iter()
                .find(|a| a.id == attachment_id)
                .context("PDF attachment not found")?;
            lib.verified_attachment_path(&id, &attachment_id)?;
            let current = lib
                .page_text(&id, &attachment_id, attachment.version)?
                .into_iter()
                .find(|p| p.page == page)
                .context("reviewed page text not found")?;
            use std::io::Read;
            let mut corrected = String::new();
            fs::File::open(text_file)?
                .take(8 * 1024 * 1024 + 1)
                .read_to_string(&mut corrected)?;
            ensure!(
                corrected.len() <= 8 * 1024 * 1024,
                "correction exceeds limit"
            );
            let correction = if litshop_pdf::ocr::is_corrected_extractor(&current.extractor) {
                let value = litshop_pdf::ocr::OcrCorrection::from_page_text(
                    attachment_id.clone(),
                    attachment.version,
                    page,
                    current.text,
                    &current.extractor,
                )?;
                value.verify_source(
                    &attachment_id,
                    attachment.version,
                    &attachment.sha256,
                    page,
                )?;
                value.replace(value.revision, corrected)?
            } else {
                litshop_pdf::ocr::OcrCorrection::new(
                    attachment_id.clone(),
                    attachment.version,
                    attachment.sha256.clone(),
                    page,
                    &current.text,
                    corrected,
                )?
            };
            let row = litshop_core::PageText {
                attachment_id,
                attachment_version: attachment.version,
                page,
                text: correction.corrected_text.clone(),
                extractor: correction.extractor()?,
            };
            lib.store_ocr_correction(&id, &row)?;
            print_json(&lib.load(&id)?)?;
        }
        Command::TranslatorPreview {
            source,
            input,
            node,
            trusted,
        } => {
            let typed: litshop_capture::translator::TranslatorInput =
                serde_json::from_slice(&fs::read(input)?)?;
            typed.validate()?;
            let mut opts = litshop_plugin_host::RunOptions::default();
            opts.node = node;
            if trusted {
                opts.policy = litshop_plugin_host::RuntimePolicy::TrustedUnsandboxed
            }
            let raw =
                litshop_plugin_host::preview_translator(&source, serde_json::to_value(typed)?, &opts)?;
            // Typed validation of shape. Preview never fetches missing resources or stores items.
            let result: litshop_capture::translator::TranslatorResult = serde_json::from_value(raw)?;
            print_json(&result)?;
        }
        Command::TranslatorValidate { result, resources } => {
            let r: litshop_capture::translator::TranslatorResult =
                serde_json::from_slice(&fs::read(result)?)?;
            let resources: std::collections::BTreeMap<String, PathBuf> =
                serde_json::from_slice(&fs::read(resources)?)?;
            print_json(&litshop_capture::translator::validate_translator_result(
                &r, &resources,
            )?)?;
        }
        Command::TranslatorApply {
            result,
            resources,
            confirm,
        } => {
            if !confirm {
                bail!("Review translator drafts/resources and use --confirm explicitly")
            }
            let r: litshop_capture::translator::TranslatorResult =
                serde_json::from_slice(&fs::read(result)?)?;
            let resources: std::collections::BTreeMap<String, PathBuf> =
                serde_json::from_slice(&fs::read(resources)?)?;
            print_json(&litshop_capture::translator::apply_translator_result(
                &mut lib, &r, &resources, true,
            )?)?;
        }
        Command::OcrCorrectionReset {
            id,
            attachment_id,
            version,
            page,
            expected_revision,
            confirm,
        } => {
            if !confirm {
                bail!("Explicit --confirm is required to reset the selected OCR correction")
            }
            lib.reset_ocr_correction(&id, &attachment_id, version, page, expected_revision)?;
            println!(
                "Correction reset as new revision; original PDF and correction history retained"
            );
        }
        Command::PdfDiff {
            original,
            edited,
            pdfium,
        } => {
            let engine = litshop_pdf::PdfEngine::bind(pdfium.as_deref())?;
            print_json(&engine.classify_external_edit(&original, &edited)?)?;
        }
        Command::PdfExportAnnotations {
            original,
            output,
            annotations,
            pdfium,
        } => {
            let engine = litshop_pdf::PdfEngine::bind(pdfium.as_deref())?;
            let a: Vec<litshop_pdf::ExportAnnotation> =
                serde_json::from_slice(&fs::read(annotations)?)?;
            print_json(&engine.export_annotated_pdf(&original, &output, &a)?)?;
        }
        Command::PdfVisualDelta {
            original,
            edited,
            output,
            page,
            width,
            pdfium,
        } => {
            let engine = litshop_pdf::PdfEngine::bind(pdfium.as_deref())?;
            let delta = engine.visual_delta(&original, &edited, page, width)?;
            let mut file = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&output)?;
            let result = serde_json::to_writer(&mut file, &delta)
                .map_err(anyhow::Error::from)
                .and_then(|_| file.sync_all().map_err(anyhow::Error::from));
            drop(file);
            if let Err(e) = result {
                let _ = fs::remove_file(&output);
                return Err(e);
            }
            match delta {
                litshop_pdf::VisualDeltaResult::Patch { .. } => {
                    println!("Saved verified visual patch at {}", output.display())
                }
                litshop_pdf::VisualDeltaResult::FullDisplayFallback { .. } => println!(
                    "Saved fallback report; retain full edited PDF separately at {}",
                    edited.display()
                ),
            }
        }
        Command::PdfRenderDelta {
            original,
            patch,
            output,
            pdfium,
        } => {
            if fs::metadata(&patch)?.len() > 80 * 1024 * 1024 {
                bail!("Visual patch exceeds safe input limit")
            }
            let result: litshop_pdf::VisualDeltaResult = serde_json::from_slice(&fs::read(&patch)?)?;
            let delta = match result {
                litshop_pdf::VisualDeltaResult::Patch { delta } => delta,
                litshop_pdf::VisualDeltaResult::FullDisplayFallback { reason } => {
                    bail!("Full edited PDF required: {reason}")
                }
            };
            let engine = litshop_pdf::PdfEngine::bind(pdfium.as_deref())?;
            engine
                .render_visual_delta(&original, &delta)?
                .write_png(&output)?;
        }
        Command::ReadPublication { input } => {
            let ext = input
                .extension()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_ascii_lowercase();
            match ext.as_str() {
                "epub" => print_json(&litshop_pdf::publication::read_epub(&input)?)?,
                "html" | "htm" => print_json(&litshop_pdf::publication::read_html(&input)?)?,
                _ => bail!("Expected local EPUB/HTML file"),
            }
        }
        Command::Cite { id, format } => {
            if format == "plain" {
                // Preserve the legacy simple author/date text presentation.
                // Structured exports use the shared canonical CSL authority,
                // including explicit typed corrections and clears.
                use litshop_plugins::citation::{format_reference, CitationRecord, CitationStyle};
                let m = lib.load(&id)?;
                let mut r = CitationRecord::new(m.id, m.title);
                r.authors = m.metadata.creators;
                r.doi = m.metadata.doi;
                r.url = m.metadata.url;
                r.publication = m.metadata.publication;
                r.item_type = m.metadata.item_type;
                r.year = m
                    .metadata
                    .date
                    .as_deref()
                    .and_then(|d| d.get(..4))
                    .and_then(|d| d.parse().ok());
                println!("{}", format_reference(&r, CitationStyle::PlainAuthorDate)?);
            } else {
                let kind = match format.as_str() {
                    "csl-json" => litshop_citations::BibliographyFormat::CslJson,
                    "bibtex" => litshop_citations::BibliographyFormat::BibTex,
                    "biblatex" => litshop_citations::BibliographyFormat::BibLatex,
                    "bibtex-classic" => litshop_citations::BibliographyFormat::BibTexClassic,
                    "ris" => litshop_citations::BibliographyFormat::Ris,
                    _ => unreachable!(),
                };
                println!("{}", litshop_citations::export_bibliography(&lib, &[id], kind)?);
            }
        }
        Command::CslRender { request, pandoc } => {
            if let Some(path)=pandoc.as_ref(){
                litshop_citations::CitationBackend::Pandoc(path.clone()).validate()?;
            }
            if fs::metadata(&request)?.len() > 8 * 1024 * 1024 {
                bail!("Citation request too large")
            }
            let req: litshop_citations::CitationRequest = serde_json::from_slice(&fs::read(request)?)?;
            let rendered=litshop_citations::render(&lib,&req)?;
            print_json(&rendered)?;
        }
        Command::CslStyles => {
            print_json(&litshop_citations::list_styles())?;
        }
        Command::PluginInstall {
            package,
            approved_sha256,
            max_expanded_mib,
            max_member_mib,
        } => {
            let registry =
                litshop_plugin_host::PluginRegistry::open(lib.root().join("device/plugins"))?;
            let installed=match (approved_sha256,max_expanded_mib,max_member_mib) {
                (None,None,None)=>registry.install_xpi(&package)?,
                (Some(sha),Some(expanded),Some(member))=>registry.install_xpi_with_quota(&package,&sha,litshop_plugin_host::PackageQuota{
                    max_expanded:expanded.checked_mul(1024*1024).context("quota overflow")?,
                    max_member:member.checked_mul(1024*1024).context("quota overflow")?,
                })?,
                _=>bail!("Reviewed package quota requires all of --approved-sha256, --max-expanded-mib and --max-member-mib; inspect exact package first")
            };
            print_json(&installed.manifest)?;
        }
        Command::PluginList => {
            let registry =
                litshop_plugin_host::PluginRegistry::open(lib.root().join("device/plugins"))?;
            print_json(&registry.list()?)?;
        }
        Command::PluginRun {
            id,
            version,
            node,
            trusted,
            allow_write,
            allow_citation_export,
        } => {
            use litshop_plugin_host::{LibraryBridge, PluginRegistry, RunOptions, RuntimePolicy};
            let registry = PluginRegistry::open(lib.root().join("device/plugins"))?;
            let mut opts = RunOptions::default();
            opts.node = node;
            if trusted {
                opts.policy = RuntimePolicy::TrustedUnsandboxed;
            }
            if allow_write {
                opts.permissions.insert("bibliography:write".into());
            }
            if allow_citation_export {
                opts.permissions
                    .insert(litshop_plugin_host::CITATION_EXPORT.into());
            }
            let report = if allow_write {
                let mut bridge = LibraryBridge::with_writer(&mut lib)?;
                registry.run(&id, &version, &mut bridge, &opts)?
            } else {
                registry.run_readonly(&id, &version, lib.root(), &opts)?
            };
            print_json(&report)?;
        }
        Command::PluginReview {
            id,
            version,
            units,
            allow_citation_export,
        } => {
            print_json(&plugin_review_commands::prepare(
                &lib,
                &id,
                &version,
                units,
                allow_citation_export,
            )?)?;
        }
        Command::PluginRunReviewed {
            review,
            approved_review_sha256,
            node,
            confirm,
        } => {
            ensure!(
                confirm,
                "Review the exact JSON and digest, then explicitly --confirm"
            );
            ensure!(
                fs::metadata(&review)?.len() <= 4 * 1024 * 1024,
                "Plugin review exceeds input budget"
            );
            let reviewed = bounded_json(&review)?;
            print_json(&plugin_review_commands::run(
                &lib,
                reviewed,
                &approved_review_sha256,
                node,
            )?)?;
        }
        Command::PluginMenuAuthority { id, version } => {
            let registry =
                litshop_plugin_host::PluginRegistry::open(lib.root().join("device/plugins"))?;
            let p = registry.get(&id, &version)?;
            print_json(
                &serde_json::json!({"manifest":p.manifest,"installed_authority_sha256":p.authority_sha256(),"discovery_permissions":[litshop_plugin_host::UI_REGISTER],"strict_os_sandbox":true}),
            )?;
        }
        Command::PluginMenuDiscover {
            id,
            version,
            approved_authority_sha256,
            node,
            confirm,
        } => {
            ensure!(
                confirm,
                "Review exact installed authority, then explicitly --confirm discovery"
            );
            let registry =
                litshop_plugin_host::PluginRegistry::open(lib.root().join("device/plugins"))?;
            let mut opts = litshop_plugin_host::RunOptions::default();
            opts.node = node;
            opts.permissions =
                std::collections::BTreeSet::from([litshop_plugin_host::UI_REGISTER.to_owned()]);
            print_json(&registry.discover_menu_reviewed(
                &lib,
                &id,
                &version,
                &approved_authority_sha256,
                &opts,
            )?)?;
        }
        Command::PluginMenuList { id, version } => {
            let registry =
                litshop_plugin_host::PluginRegistry::open(lib.root().join("device/plugins"))?;
            print_json(&registry.menu_catalog(&lib, &id, &version)?)?;
        }
        Command::PluginMenuReview {
            id,
            version,
            entry_id,
            units,
        } => {
            let registry =
                litshop_plugin_host::PluginRegistry::open(lib.root().join("device/plugins"))?;
            print_json(&registry.prepare_menu_action(&lib, &id, &version, &entry_id, units)?)?;
        }
        Command::PluginMenuRun {
            review,
            approved_review_sha256,
            node,
            confirm,
        } => {
            ensure!(
                confirm,
                "Review exact menu action and digest, then explicitly --confirm"
            );
            ensure!(
                fs::metadata(&review)?.len() <= 1024 * 1024,
                "Menu review exceeds input budget"
            );
            let reviewed: litshop_plugin_host::MenuReview = bounded_json(&review)?;
            let registry =
                litshop_plugin_host::PluginRegistry::open(lib.root().join("device/plugins"))?;
            print_json(&registry.run_menu_reviewed(
                &lib,
                reviewed,
                &approved_review_sha256,
                node,
            )?)?;
        }
        Command::PluginUninstall {
            id,
            version,
            confirm,
        } => {
            if !confirm {
                bail!("Use --confirm to remove this installed plugin version.")
            }
            let registry =
                litshop_plugin_host::PluginRegistry::open(lib.root().join("device/plugins"))?;
            registry.uninstall(&id, &version)?;
            println!("Removed installed plugin version; library data unchanged");
        }
        Command::AiSummary {
            id,
            agent,
            agent_args,
            excerpt,
            question,
            locator,
            trust_agent,
        } => {
            use litshop_plugins::acp::{AcpClient, AcpConfig, SourceExcerpt};
            if !trust_agent {
                bail!("ACP agents are external executables, not an OS sandbox. Pass --trust-agent only when you approve the agent and its data access.")
            }
            lib.load(&id)?;
            use std::io::Read;
            let mut bytes = Vec::new();
            fs::File::open(&excerpt)?
                .take(512 * 1024 + 1)
                .read_to_end(&mut bytes)?;
            if bytes.len() > 512 * 1024 {
                bail!("Excerpt exceeds 512 KiB limit");
            }
            let text = String::from_utf8(bytes).context("Read explicit UTF-8 source excerpt")?;
            let mut cfg = AcpConfig::new(agent, agent_args);
            cfg.trusted_external_process = true;
            let mut client = AcpClient::spawn(cfg)?;
            client.initialize()?;
            let session = client.new_session()?;
            let draft = client.summarize(
                &session,
                &question,
                &[SourceExcerpt {
                    item_id: id,
                    attachment_id: None,
                    locator,
                    text,
                }],
            )?;
            print_json(&draft)?;
        }
        Command::Mcp { .. }
        | Command::DavInitPlaintext { .. }
        | Command::DavProbe { .. }
        | Command::DavRetentionInspect { .. }
        | Command::DavCompactability { .. }
        | Command::DavAncestryPlan { .. }
        | Command::DavAncestryStage { .. }
        | Command::DavAncestryVerify { .. }
        | Command::DavAncestryActivatePlan { .. }
        | Command::DavAncestryGateRepairPlan { .. }
        | Command::DavAncestryActivate { .. }
        | Command::DavAncestryReclaimPlan { .. }
        | Command::DavAncestryReclaimBackup { .. }
        | Command::DavAncestryReclaimVerify { .. }
        | Command::DavAncestryReclaimBackupPlan { .. }
        | Command::DavAncestryReclaimRestore { .. }
        | Command::DavAncestryReclaimExecute { .. }
        | Command::NoteMarkdownParse { .. }
        | Command::ExternalWatch { .. }
        | Command::Connector { .. }
        | Command::CitationConnector { .. }
        | Command::PluginInspect { .. }
        | Command::VerifyBackup { .. }
        | Command::RestoreBackupNew { .. }
        | Command::IndexPrepare { .. }
        | Command::MediaInfo { .. }
        | Command::MediaFrame { .. }
        | Command::PdfRender { .. }
        | Command::PdfInfo { .. }
        | Command::PdfSearch { .. }
        | Command::DavDirectReclaimVerify { .. }
        | Command::DavReclaimVerify { .. }
        | Command::DavReclaimBackupPlan { .. }
        | Command::DavReclaimRestore { .. }
        | Command::Study { .. }
        | Command::ContextCompact{..} | Command::MxcStatus => unreachable!(),
    }
    Ok(())
}
