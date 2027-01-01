//! Revision-aware disposable indexing. Source data remains in each unit;
//! SQLite and extracted page-text caches may be rebuilt independently.
use super::*;
use rusqlite::{params_from_iter, types::Value as SqlValue, OpenFlags, OptionalExtension};
use std::sync::atomic::{AtomicU64, Ordering as AtomicOrdering};
use std::time::UNIX_EPOCH;

static REUSE_PUBLICATIONS: AtomicU64 = AtomicU64::new(0);
static REUSE_RETAINED: AtomicU64 = AtomicU64::new(0);
static REUSE_REPLACED: AtomicU64 = AtomicU64::new(0);

#[cfg(test)]
thread_local! {
    static TEST_REUSE_SETTING: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}
fn reuse_unchanged_enabled(annotation_edit: bool) -> bool {
    #[cfg(test)]
    if let Some(value) = TEST_REUSE_SETTING.with(|v| v.get()) {
        return value;
    }
    std::env::var("LIT_INDEX_REUSE_UNCHANGED").map_or(annotation_edit, |v| v == "1")
}

mod desktop;
pub use desktop::{DesktopSortField,DesktopSortDirection,DesktopSort,DesktopCursor,DesktopItemRow,DesktopItemPage,TagFacetCursor,TagFacetPage};
mod negative;
mod pdf_index;
mod public_metadata;
mod scoped_reader;
pub use scoped_reader::{CurrentManifestWitness,ResearchResultCandidateCursor,ResearchResultCandidates,MAX_RESEARCH_RESULT_CANDIDATES};
pub use public_metadata::public_item_url;
mod resumable;
pub use pdf_index::{
    PdfIndexCursor, PdfIndexOcrOptions, PdfIndexOptions, PdfIndexProgress, PdfPageReceipt,
    PdfPageReceiptKind,
};
mod semantic_resumable;
pub use semantic_resumable::{SemanticIndexCursor, SemanticIndexProgress, SemanticPosition};
mod source_coverage;
pub use resumable::{PlaintextIndexCursor, PlaintextIndexProgress};
use source_coverage::Budget as SourceBudget;
pub use source_coverage::{
    SourceCoverage, SourceCoverageKind, SourceCoverageRange, SourceCoverageState,
    SourceCoverageSummary,
};
const INDEX_SCHEMA_VERSION: i64 = 15;
const SCRUB_AFTER_SECONDS: u64 = 300;
const GENERATION_FILE: &str = "index-projection.json";
const MAX_SEARCH_LIMIT: usize = 500;
const MAX_QUERY_BYTES: usize = 4096;
const INDEX_TEXT_BUDGET: u64 = 4 * 1024 * 1024;
const EPUB_INDEX_CHAPTER_BUDGET: u32 = 5000;
const PAGE_TEXT_FORMAT: u32 = 1;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "snake_case")]
pub enum SearchKind {
    Metadata,
    Note,
    Annotation,
    Attachment,
    PdfPage,
    EpubChapter,
    HtmlSection,
    TextSegment,
    SubtitleCue,
}
impl SearchKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::Metadata => "metadata",
            Self::Note => "note",
            Self::Annotation => "annotation",
            Self::Attachment => "attachment",
            Self::PdfPage => "pdf_page",
            Self::EpubChapter => "epub_chapter",
            Self::HtmlSection => "html_section",
            Self::TextSegment => "text_segment",
            Self::SubtitleCue => "subtitle_cue",
        }
    }
    fn from_str(s: &str) -> Result<Self> {
        match s {
            "metadata" => Ok(Self::Metadata),
            "note" => Ok(Self::Note),
            "annotation" => Ok(Self::Annotation),
            "attachment" => Ok(Self::Attachment),
            "pdf_page" => Ok(Self::PdfPage),
            "epub_chapter" => Ok(Self::EpubChapter),
            "html_section" => Ok(Self::HtmlSection),
            "text_segment" => Ok(Self::TextSegment),
            "subtitle_cue" => Ok(Self::SubtitleCue),
            _ => bail!("invalid search kind: {s}"),
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchQuery {
    pub text: String,
    /// Exact, Unicode case-insensitive facet names; all specified values must match.
    pub tags: Vec<String>,
    pub collections: Vec<String>,
    pub creators: Vec<String>,
    /// An empty list means all source kinds (or metadata only for an empty text query).
    pub kinds: Vec<SearchKind>,
    pub limit: usize,
}
impl Default for SearchQuery {
    fn default() -> Self {
        Self {
            text: String::new(),
            tags: vec![],
            collections: vec![],
            creators: vec![],
            kinds: vec![],
            limit: 50,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ListCursor {
    pub title: String,
    pub id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ItemPage {
    pub items: Vec<ItemSummary>,
    pub next: Option<ListCursor>,
}
/// Bounded explicit Trash viewport, ordered by stable unit UUID.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DeletedItemPage {
    pub items: Vec<ItemSummary>,
    pub next: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchHit {
    pub item_id: String,
    pub title: String,
    pub revision: u64,
    pub kind: SearchKind,
    pub source_id: String,
    pub attachment_id: Option<String>,
    /// PDF page ordinals are 1-based; imported annotation records retain their source page.
    pub page: Option<u32>,
    /// UTF-8 byte offset in the indexed source body, if a literal text match is present.
    pub start_offset: Option<usize>,
    pub snippet: String,
    pub anchor: Option<serde_json::Value>,
    pub timestamp_ms: Option<u64>,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageText {
    pub attachment_id: String,
    pub attachment_version: u64,
    pub page: u32,
    pub text: String,
    pub extractor: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct PageTextFile {
    format_version: u32,
    attachment_sha256: String,
    attachment_id: String,
    attachment_version: u64,
    pages: Vec<PageText>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    expected_page_count: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexProfile {
    pub workers: usize,
    pub scan_micros: u64,
    /// Sum across bounded workers; may exceed wall time when parallel.
    pub preparation_work_micros: u64,
    #[serde(default)]
    pub initial_proof: InitialProjectionProfile,
    pub sqlite_write_micros: u64,
    /// Subset of SQLite writer time spent inserting FTS word/trigram batches.
    #[serde(default)]
    pub fts_write_micros: u64,
    /// Number of new source projections written through the bounded relational batch.
    #[serde(default)]
    pub relational_batch_units: usize,
    pub commit_micros: u64,
    pub elapsed_micros: u64,
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexRefresh {
    pub fast_path: bool,
    pub scanned: usize,
    pub reused: usize,
    pub reindexed: usize,
    pub removed: usize,
    pub pending: usize,
    pub warnings: Vec<String>,
    #[serde(default)]
    pub profile: IndexProfile,
}

#[derive(Debug, Clone)]
pub(crate) struct ProjectionState {
    pub revision: u64,
    pub signature: String,
    pub manifest_sha256: String,
    pub warnings: Vec<String>,
    pub complete: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IndexStatus {
    pub units: usize,
    pub pending: usize,
    pub complete: bool,
    /// All expected extractable sources have exact validated coverage; not a media transcript claim.
    #[serde(default)]
    pub source_coverage_complete: bool,
}

pub(crate) fn is_corruption(err: &anyhow::Error) -> bool {
    err.chain().any(|e| {
        if let Some(rusqlite::Error::SqliteFailure(f, _)) = e.downcast_ref::<rusqlite::Error>() {
            return matches!(
                f.code,
                rusqlite::ErrorCode::DatabaseCorrupt | rusqlite::ErrorCode::NotADatabase
            );
        }
        false
    })
}

pub(crate) fn open_db(path: &Path) -> Result<Connection> {
    let db = Connection::open(path)?;
    db.busy_timeout(std::time::Duration::from_secs(5))?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(version<=INDEX_SCHEMA_VERSION,"index schema {version} is newer than supported {INDEX_SCHEMA_VERSION}; refusing to replace");
    // WAL readers observe complete projection transactions. Never run database-wide quick_check
    // on routine open; explicit verify_index is available for full integrity verification.
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL; PRAGMA foreign_keys=ON;")?;
    if matches!(version, 5 | 6 | 7) {
        // Additive coverage migration: old pending units and all prior
        // complete attachment-bearing units need exact typed source receipts
        // and new semantic text rows. Clear their disposable signatures so
        // even metadata-ready refresh creates explicit pending receipts.
        // No-attachment complete units and authority remain untouched.
        let tx = db.unchecked_transaction()?;
        negative::install_schema(&tx)?;
        source_coverage::install_schema(&tx)?;
        resumable::install_schema(&tx)?;
        semantic_resumable::install_schema(&tx)?;
        let affected=tx.execute("UPDATE unit_projection SET complete=0,signature='' WHERE complete=0 OR EXISTS(SELECT 1 FROM search_docs d WHERE d.unit_id=unit_projection.id AND d.kind='attachment')",[])?;
        if affected > 0 {
            tx.execute("UPDATE index_generation SET dirty=1,pending=(SELECT count(*) FROM unit_projection WHERE complete=0) WHERE singleton=1",[])?;
            tx.execute(
                "UPDATE search_negative_state SET ready=0,tracking=0,changes=0 WHERE singleton=1",
                [],
            )?;
        }
        public_metadata::install_schema(&tx, false)?;
        tx.execute_batch("PRAGMA user_version=14;")?;
        tx.commit()?;
    } else if matches!(version, 8 | 9) {
        let tx = db.unchecked_transaction()?;
        resumable::install_schema(&tx)?;
        semantic_resumable::install_schema(&tx)?;
        semantic_resumable::migrate_legacy_html(&tx)?;
        public_metadata::install_schema(&tx, false)?;
        tx.execute_batch("UPDATE source_coverage SET coverage_json=json_set(coverage_json,'$.continuation',json_object('next_chapter',json_array_length(coverage_json,'$.ranges')+1,'task_id',lower(hex(randomblob(16))),'parser_version',1)) WHERE state='partial' AND json_extract(coverage_json,'$.kind')='epub' AND json_extract(coverage_json,'$.verified_source')=1 AND json_extract(coverage_json,'$.continuation') IS NULL AND (json_extract(coverage_json,'$.detail')='aggregate EPUB projection budget exhausted' OR json_extract(coverage_json,'$.detail') LIKE 'EPUB chapter projection incomplete:%budget%' OR json_extract(coverage_json,'$.detail') LIKE 'EPUB chapter projection incomplete: chapter limit%'); PRAGMA user_version=14;")?;
        tx.commit()?;
    } else if matches!(version, 10 | 11 | 12 | 13) {
        let tx = db.unchecked_transaction()?;
        public_metadata::install_schema(&tx, false)?;
        tx.execute_batch("PRAGMA user_version=14;")?;
        tx.commit()?;
    } else if !matches!(version, 14 | INDEX_SCHEMA_VERSION) {
        let tx = db.unchecked_transaction()?;
        negative::drop_schema(&tx)?;
        // The old schema is derived only. It is safe to discard its projection, never unit data.
        tx.execute_batch("
            DROP TABLE IF EXISTS public_metadata_items;
            DROP TABLE IF EXISTS public_metadata_state;
            DROP TABLE IF EXISTS semantic_resumed;
            DROP TABLE IF EXISTS plaintext_resumed;
            DROP TABLE IF EXISTS source_coverage;
            DROP TABLE IF EXISTS search_fts;
            DROP TABLE IF EXISTS search_trigram;
            DROP TABLE IF EXISTS search_docs;
            DROP TABLE IF EXISTS facets;
            DROP TABLE IF EXISTS unit_projection;
            DROP TABLE IF EXISTS index_generation;
            DROP TABLE IF EXISTS items;
            CREATE TABLE items(id TEXT PRIMARY KEY,title TEXT NOT NULL,revision INTEGER NOT NULL,search_text TEXT NOT NULL);
            CREATE INDEX items_title_order ON items(title COLLATE NOCASE,id);
            CREATE TABLE unit_projection(id TEXT PRIMARY KEY,revision INTEGER NOT NULL,signature TEXT NOT NULL,manifest_sha256 TEXT NOT NULL,warnings TEXT NOT NULL,complete INTEGER NOT NULL CHECK(complete IN (0,1)));
            CREATE INDEX unit_projection_pending ON unit_projection(id) WHERE complete=0;
            CREATE TABLE facets(unit_id TEXT NOT NULL,kind TEXT NOT NULL,value TEXT NOT NULL,folded TEXT NOT NULL,PRIMARY KEY(unit_id,kind,folded,value));
            CREATE INDEX facets_lookup ON facets(kind,folded,unit_id);
            CREATE TABLE search_docs(rowid INTEGER PRIMARY KEY,unit_id TEXT NOT NULL,kind TEXT NOT NULL,source_id TEXT NOT NULL,attachment_id TEXT,page INTEGER,body TEXT NOT NULL,folded TEXT NOT NULL,anchor TEXT,timestamp_ms INTEGER,UNIQUE(unit_id,kind,source_id));
            CREATE INDEX search_docs_unit ON search_docs(unit_id);
            CREATE INDEX search_docs_kind ON search_docs(kind,unit_id);
            CREATE VIRTUAL TABLE search_fts USING fts5(body, content='', contentless_delete=1, tokenize='unicode61 remove_diacritics 2');
            CREATE VIRTUAL TABLE search_trigram USING fts5(body, content='', contentless_delete=1, tokenize='trigram');
            CREATE TABLE index_generation(singleton INTEGER PRIMARY KEY CHECK(singleton=1),generation TEXT NOT NULL,dirty INTEGER NOT NULL CHECK(dirty IN (0,1)),unit_count INTEGER NOT NULL,pending INTEGER NOT NULL,last_scrub INTEGER NOT NULL,warnings TEXT NOT NULL);
            INSERT INTO index_generation VALUES (1,'uninitialized',1,0,0,0,'[]');
            PRAGMA user_version=15;
        ")?;
        negative::install_schema(&tx)?;
        source_coverage::install_schema(&tx)?;
        resumable::install_schema(&tx)?;
        semantic_resumable::install_schema(&tx)?;
        public_metadata::install_schema(&tx, true)?;
        tx.commit()?;
    }
    // v14 imposed a 16 MiB raw HTML markup limit. The newer parser can
    // handle larger snapshots without changing the authoritative attachment.
    // Invalidate only units whose exact verified-source receipt reports that
    // old limit. Never drop the library index or retry unrelated parser errors.
    if db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))? == 14 {
        let tx = db.unchecked_transaction()?;
        let affected = tx.execute(
            "UPDATE unit_projection SET complete=0, signature=''
             WHERE EXISTS (SELECT 1 FROM source_coverage c
               WHERE c.unit_id=unit_projection.id
               AND c.state='unsupported'
               AND json_extract(c.coverage_json,'$.kind')='html'
               AND json_extract(c.coverage_json,'$.verified_source')=1
               AND json_extract(c.coverage_json,'$.detail')=?1)",
            ["HTML source exceeds parser markup limit; no partial raw-markup projection"],
        )?;
        if affected > 0 {
            tx.execute("UPDATE index_generation SET dirty=1,pending=(SELECT count(*) FROM unit_projection WHERE complete=0) WHERE singleton=1", [])?;
            tx.execute("UPDATE search_negative_state SET ready=0,tracking=0,changes=0 WHERE singleton=1", [])?;
        }
        tx.execute_batch("PRAGMA user_version=15;")?;
        tx.commit()?;
    }
    // Additive secondary index: existing V1 projections need only create this index,
    // not rebuild authoritative metadata or full text.
    db.execute_batch(
        "CREATE INDEX IF NOT EXISTS items_title_order ON items(title COLLATE NOCASE,id)",
    )?;
    // Detect unreadable current schema/table roots before returning.
    let _: Option<String> = db
        .query_row("SELECT id FROM unit_projection LIMIT 1", [], |r| r.get(0))
        .optional()?;
    negative::ensure_schema_on_open(&db)?;
    negative::build_on_open(&db)?;
    public_metadata::ensure_schema(&db)?;
    crate::note_backlinks::indexed::install_schema(&db)?;
    Ok(db)
}
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CleanMarker {
    format: u32,
    generation: String,
    units_identity: String,
}
#[derive(Debug)]
struct Generation {
    generation: String,
    dirty: bool,
    unit_count: usize,
    pending: usize,
    last_scrub: u64,
    warnings: Vec<String>,
}
fn generation(db: &Connection) -> Result<Generation> {
    let (generation,dirty,unit_count,pending,last_scrub,raw):(String,bool,usize,usize,u64,String)=db.query_row("SELECT generation,dirty,unit_count,pending,last_scrub,warnings FROM index_generation WHERE singleton=1",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?)))?;
    Ok(Generation {
        generation,
        dirty,
        unit_count,
        pending,
        last_scrub,
        warnings: serde_json::from_str(&raw)?,
    })
}
fn status(db: &Connection) -> Result<IndexStatus> {
    let g = generation(db)?;
    let complete = g.pending == 0 && !g.dirty && g.warnings.is_empty();
    Ok(IndexStatus {
        units: g.unit_count,
        pending: g.pending,
        complete,
        source_coverage_complete: complete && !source_coverage::incomplete_expected(db)?,
    })
}
fn now_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}
fn read_marker(root: &Path) -> Result<CleanMarker> {
    read_json(&checked_file(root, GENERATION_FILE)?)
}
fn publish_marker(root: &Path, generation: &str) -> Result<()> {
    // The clean marker never precedes the committed SQLite generation. Any crash
    // between them causes a generation mismatch and a reconciliation scan.
    let target = root.join(GENERATION_FILE);
    if target.exists() {
        stat_identity(&target, false)?;
    }
    let marker = CleanMarker {
        format: 1,
        generation: generation.into(),
        units_identity: stat_identity(&root.join("units"), true)?,
    };
    let temp = root.join(format!(".index-marker-{}.tmp", Uuid::new_v4()));
    let result = (|| -> Result<()> {
        write_json_new(&temp, &marker)?;
        fs::rename(&temp, &target)?;
        sync_dir(root)
    })();
    if result.is_err() {
        let _ = fs::remove_file(temp);
    }
    result
}
pub(crate) fn open_refresh(
    db: &mut Connection,
    root: &Path,
    metadata_only: bool,
) -> Result<IndexRefresh> {
    let state = generation(db)?;
    let now = now_secs();
    if !state.dirty
        && (metadata_only || state.pending == 0)
        && now >= state.last_scrub
        && now - state.last_scrub < SCRUB_AFTER_SECONDS
    {
        if let Ok(marker) = read_marker(root) {
            if marker.format == 1
                && marker.generation == state.generation
                && stat_identity(&root.join("units"), true)
                    .is_ok_and(|s| s == marker.units_identity)
            {
                let _ = public_metadata::ensure_ready(db, root);
                return Ok(IndexRefresh {
                    fast_path: true,
                    scanned: 0,
                    reused: state.unit_count,
                    reindexed: 0,
                    removed: 0,
                    pending: state.pending,
                    warnings: state.warnings,
                    profile: IndexProfile::default(),
                });
            }
        }
    }
    refresh_internal(db, root, false, true, !metadata_only)
}
/// One cheap generation/root marker check before import dedup. A prior
/// failed live writer may have durable units absent from the SQLite view.
pub(crate) fn import_retry_needs_reconciliation(db:&Connection,root:&Path)->Result<bool>{
    let state=generation(db)?;
    if state.dirty{return Ok(true);}
    let matching=read_marker(root).is_ok_and(|marker|marker.format==1
        &&marker.generation==state.generation
        &&stat_identity(&root.join("units"),true).is_ok_and(|identity|identity==marker.units_identity));
    Ok(!matching)
}

pub(crate) fn begin_mutation(db: &mut Connection, root: &Path) -> Result<()> {
    // Also reconcile missing/stale marker or externally added/removed unit directories
    // before publishing a fresh generation from a long-lived library instance.
    open_refresh(db, root, true)?;
    db.execute("UPDATE index_generation SET dirty=1 WHERE singleton=1", [])?;
    Ok(())
}
fn read_only_db(root: &Path) -> Result<Connection> {
    read_only_db_with_timeout(root,std::time::Duration::from_secs(3))
}
fn read_only_db_with_timeout(root:&Path,timeout:std::time::Duration)->Result<Connection>{
    let db = Connection::open_with_flags(
        root.join("library.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )?;
    db.busy_timeout(timeout)?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(
        version == INDEX_SCHEMA_VERSION,
        "projection needs rebuilding"
    );
    Ok(db)
}
fn fold(s: &str) -> String {
    s.trim().to_lowercase()
}
pub(crate) fn title_key(title: &str) -> String {
    title
        .chars()
        .filter(|c| c.is_alphanumeric())
        .flat_map(char::to_lowercase)
        .collect()
}

pub(crate) fn stat_identity(path: &Path, directory: bool) -> Result<String> {
    let m = fs::symlink_metadata(path)?;
    stat_identity_metadata(path, &m, directory)
}
pub(crate) fn stat_identity_metadata(path: &Path, m: &fs::Metadata, directory: bool) -> Result<String> {
    ensure!(
        !m.file_type().is_symlink() && if directory { m.is_dir() } else { m.is_file() },
        "not an ordinary expected path: {}",
        path.display()
    );
    let modified = m
        .modified()?
        .duration_since(UNIX_EPOCH)
        .map(|x| x.as_nanos().to_string())
        .unwrap_or_else(|e| format!("-{}", e.duration().as_nanos()));
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        return Ok(format!(
            "{modified}:{}:{}:{}:{}:{}",
            m.len(),
            m.dev(),
            m.ino(),
            m.ctime(),
            m.ctime_nsec()
        ));
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        return Ok(format!(
            "{modified}:{}:{}:{}",
            m.len(),
            m.creation_time(),
            m.last_write_time()
        ));
    }
    #[cfg(not(any(unix, windows)))]
    {
        Ok(format!("{modified}:{}", m.len()))
    }
}
fn derived_unit_dir(root: &Path, id: &str) -> PathBuf {
    root.join("indexes").join("page-text").join(id)
}
pub(crate) fn signature(root: &Path, id: &str, revision: u64) -> Result<String> {
    validate_id(id)?;
    let unit = root.join("units").join(id);
    let mut values = if unit_pack::is_packed(&unit) {
        vec![stat_identity(&unit, true)?, unit_pack::signature(&unit)?]
    } else {
        let revdir = unit.join("revisions");
        let manifest_dir = revdir.join(format!("{revision:020}"));
        vec![
            stat_identity(&unit, true)?,
            stat_identity(&unit.join("unit.json"), false)?,
            stat_identity(&revdir, true)?,
            stat_identity(&manifest_dir, true)?,
            stat_identity(&manifest_dir.join("manifest.json"), false)?,
        ]
    };
    append_derived_signature(root, id, &mut values)?;
    Ok(values.join("|"))
}
fn append_derived_signature(root: &Path, id: &str, values: &mut Vec<String>) -> Result<()> {
    let mut derived = root.to_path_buf();
    let mut exists = true;
    for c in ["indexes", "page-text", id] {
        derived.push(c);
        match fs::symlink_metadata(&derived) {
            Ok(m) => ensure!(
                m.is_dir() && !m.file_type().is_symlink(),
                "invalid derived index directory"
            ),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                exists = false;
                break;
            }
            Err(e) => return Err(e.into()),
        }
    }
    values.push(if exists {
        stat_identity(&derived, true)?
    } else {
        "none".into()
    });
    // The consolidated derived cache tracks *per-unit* generations. A
    // refreshed PDF in one unit must not dirty every other unit's index.
    values.push(match cache_unit_generation(root, id) {
        Ok(v) => v.unwrap_or_else(|| "cache:none".into()),
        Err(_) => format!(
            "cache:unreadable:{}",
            stat_identity(&root.join(PAGE_CACHE_DB), false)
                .unwrap_or_else(|_| "invalid-path".into())
        ),
    });
    Ok(())
}
fn state_from_row(r: &rusqlite::Row<'_>, offset: usize) -> rusqlite::Result<ProjectionState> {
    let warning_json: String = r.get(offset + 3)?;
    let warnings = serde_json::from_str(&warning_json).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(
            offset + 3,
            rusqlite::types::Type::Text,
            Box::new(e),
        )
    })?;
    Ok(ProjectionState {
        revision: r.get(offset)?,
        signature: r.get(offset + 1)?,
        manifest_sha256: r.get(offset + 2)?,
        warnings,
        complete: r.get(offset + 4)?,
    })
}
pub(crate) fn projection_state(db: &Connection, id: &str) -> Result<Option<ProjectionState>> {
    Ok(db
        .query_row(
            "SELECT revision,signature,manifest_sha256,warnings,complete FROM unit_projection WHERE id=?1",
            [id],
            |r| state_from_row(r, 0),
        )
        .optional()?)
}
fn read_revision_with_hash(unit: &Path, revision: u64) -> Result<(UnitManifest, String)> {
    let bytes = read_unit_bytes(unit, &revision_path(revision), MAX_JSON_BYTES)?;
    let m: UnitManifest = serde_json::from_slice(&bytes)?;
    validate_manifest(&m)?;
    ensure!(m.revision == revision, "manifest revision mismatch");
    Ok((m, hex::encode(Sha256::digest(&bytes))))
}
pub(crate) fn load_current(
    root: &Path,
    id: &str,
    previous: Option<ProjectionState>,
) -> Result<UnitManifest> {
    Ok(load_current_digest(root, id, previous)?.0)
}
pub(crate) fn load_current_digest(
    root: &Path,
    id: &str,
    previous: Option<ProjectionState>,
) -> Result<(UnitManifest, String)> {
    validate_id(id)?;
    import_recovery::guard_unit(root,id)?;
    let unit = root.join("units").join(id);
    if let Some(previous) = &previous {
        if signature(root, id, previous.revision).is_ok_and(|sig| sig == previous.signature) {
            let (m, digest) = read_revision_with_hash(&unit, previous.revision)?;
            ensure!(
                m.id == id && digest == previous.manifest_sha256,
                "indexed immutable manifest was modified; verify/recover the unit"
            );
            return Ok((m, digest));
        }
    }
    let (m, digest) = if unit_pack::is_packed(&unit) {
        let (m, digest, _) = unit_pack::current_manifest(&unit, id)?;
        (m, digest)
    } else {
        let h = read_header(&unit)?;
        ensure!(h.id == id, "unit header ID mismatch");
        let revision = *revisions(&unit)?.last().unwrap();
        read_revision_with_hash(&unit, revision)?
    };
    ensure!(m.id == id, "unit directory ID mismatch");
    if let Some(previous) = previous {
        ensure!(
            m.revision >= previous.revision,
            "unit history regressed; verify/recover the unit"
        );
        let old_digest = if m.revision == previous.revision {
            digest.clone()
        } else {
            read_revision_with_hash(&unit, previous.revision)?.1
        };
        ensure!(
            old_digest == previous.manifest_sha256,
            "previously indexed immutable manifest was modified; verify/recover the unit"
        );
    }
    Ok((m, digest))
}
fn cached_execute<P: rusqlite::Params>(db: &Connection, sql: &str, params: P) -> Result<usize> {
    Ok(db.prepare_cached(sql)?.execute(params)?)
}
fn delete_projection(db: &Connection, id: &str) -> Result<()> {
    delete_projection_inner(db, id, true)
}
fn delete_projection_inner(db: &Connection, id: &str, delete_public: bool) -> Result<()> {
    if delete_public {
        desktop::delete(db,id)?;
        public_metadata::delete(db, id)?;
    }
    source_coverage::delete(db, id)?;
    cached_execute(
        db,
        "DELETE FROM search_fts WHERE rowid IN (SELECT rowid FROM search_docs WHERE unit_id=?1)",
        [id],
    )?;
    cached_execute(db,"DELETE FROM search_trigram WHERE rowid IN (SELECT rowid FROM search_docs WHERE unit_id=?1)",[id])?;
    cached_execute(db, "DELETE FROM search_docs WHERE unit_id=?1", [id])?;
    cached_execute(db, "DELETE FROM facets WHERE unit_id=?1", [id])?;
    cached_execute(db, "DELETE FROM items WHERE id=?1", [id])?;
    cached_execute(db, "DELETE FROM unit_projection WHERE id=?1", [id])?;
    Ok(())
}

#[derive(Debug, Clone)]
struct Doc {
    kind: SearchKind,
    source_id: String,
    attachment_id: Option<String>,
    page: Option<u32>,
    body: String,
    anchor: Option<serde_json::Value>,
    timestamp_ms: Option<u64>,
}
pub(crate) fn invalidate_units(db: &Connection, ids: &[String]) -> Result<()> {
    let tx = db.unchecked_transaction()?;
    let public_seal = public_metadata::begin(&tx, false)?;
    for id in ids {
        validate_id(id)?;
        delete_projection(&tx, id)?;
    }
    tx.execute("UPDATE index_generation SET dirty=1 WHERE singleton=1", [])?;
    public_metadata::finish(&tx, public_seal)?;
    tx.commit()?;
    Ok(())
}
fn is_epub_attachment(a: &Attachment) -> bool {
    a.media_type.eq_ignore_ascii_case("application/epub+zip")
        || a.file_name.to_ascii_lowercase().ends_with(".epub")
}
/// Chapters are independently recoverable from the exact immutable EPUB,
/// not a PDF page cache or a renderer-specific sidecar. Use the shared
/// bounded parser and verify original source bytes before/after extraction.
fn project_epub(
    unit: &Path,
    a: &Attachment,
    max_bytes: usize,
    max_chapters: u32,
    max_markup_bytes: u64,
) -> Result<Result<litshop_publication::EpubIndexExtraction>> {
    let path = checked_file(unit, &a.relative_path)?;
    ensure!(
        hash_file(&path, &a.relative_path)? == a.stored_file(),
        "EPUB source checksum mismatch"
    );
    // Budget exhaustion is a verified-source derivation limitation, not
    // corrupt authority. No parsing is attempted; the exact source was
    // already checked. For parser attempts check again even on failure.
    let extracted = (|| -> Result<litshop_publication::EpubIndexExtraction> {
        let mut epub = litshop_publication::EpubReader::open(&path)?;
        let extracted = epub.extract_index_chapters_with_markup_budget(
            max_bytes,
            max_chapters,
            max_markup_bytes,
        )?;
        ensure!(
            extracted.consumed_bytes <= max_bytes
                && extracted.chapters.len() <= max_chapters as usize
                && extracted.consumed_markup_bytes <= max_markup_bytes,
            "EPUB parser exceeded requested aggregate projection budget"
        );
        Ok(extracted)
    })();
    ensure!(
        hash_file(&path, &a.relative_path)? == a.stored_file(),
        "EPUB source changed during extraction"
    );
    Ok(extracted)
}
const VERIFIED_DERIVED_EPUB_TAG: &str = "[verified-derived-epub]";
fn derived_epub_warning(unit: &str, attachment: &str, text: &str) -> String {
    format!("{unit} {VERIFIED_DERIVED_EPUB_TAG} {attachment}: {text}")
}
fn is_verified_derived_epub_warning(w: &str) -> bool {
    let mut parts = w.splitn(4, ' ');
    let Some(unit) = parts.next() else {
        return false;
    };
    let Some(tag) = parts.next() else {
        return false;
    };
    let Some(attachment) = parts.next().and_then(|s| s.strip_suffix(':')) else {
        return false;
    };
    tag == VERIFIED_DERIVED_EPUB_TAG
        && validate_id(unit).is_ok()
        && validate_id(attachment).is_ok()
        && parts.next().is_some_and(|s| !s.trim().is_empty())
}
fn docs_for(
    root: &Path,
    m: &UnitManifest,
    full: bool,
    retained: &BTreeMap<String, resumable::RetainedSource>,
    import_proof: Option<&sparse::ImportSourceProof<'_>>,
) -> Result<(Vec<Doc>, Vec<String>, Vec<SourceCoverage>)> {
    let unit = root.join("units").join(&m.id);
    let metadata = serde_json::to_string(&m.metadata)?;
    let mut out = vec![Doc {
        kind: SearchKind::Metadata,
        source_id: m.id.clone(),
        attachment_id: None,
        page: None,
        body: format!("{}\n{metadata}", m.title),
        anchor: None,
        timestamp_ms: None,
    }];
    let mut warnings = Vec::new();
    let mut coverage = Vec::new();
    if !full {
        coverage.extend(m.attachments.iter().map(|a| SourceCoverage::new(m, a)));
        return Ok((out, warnings, coverage));
    }
    for n in &m.notes {
        out.push(Doc {
            kind: SearchKind::Note,
            source_id: n.id.clone(),
            attachment_id: None,
            page: None,
            body: n.text.clone(),
            anchor: None,
            timestamp_ms: None,
        });
    }
    for a in &m.annotations {
        out.push(Doc {
            kind: SearchKind::Annotation,
            source_id: a.id.clone(),
            attachment_id: Some(a.attachment_id.clone()),
            page: a.page,
            body: format!("{}\n{}", a.text, a.comment),
            anchor: Some(a.anchor.clone()),
            timestamp_ms: a.timestamp_ms,
        });
    }
    let mut budget = SourceBudget::default();
    for a in &m.attachments {
        let kind = SourceCoverageKind::for_attachment(a);
        out.push(Doc {
            kind: SearchKind::Attachment,
            source_id: a.id.clone(),
            attachment_id: Some(a.id.clone()),
            page: None,
            body: a.file_name.clone(),
            anchor: None,
            timestamp_ms: None,
        });
        if let Some(kept) = retained.get(&a.id) {
            ensure!(kind == kept.coverage.kind, "retained source kind mismatch");
            let r = kept.coverage.clone();
            if let Some(detail) = &r.detail {
                warnings.push(if kind == SourceCoverageKind::Epub {
                    derived_epub_warning(&m.id, &a.id, detail)
                } else {
                    source_coverage::derived_warning(m, a, detail)
                });
            }
            coverage.push(r);
            continue;
        }
        if matches!(
            kind,
            SourceCoverageKind::PlainText
                | SourceCoverageKind::Html
                | SourceCoverageKind::SubtitleVtt
                | SourceCoverageKind::SubtitleSrt
        ) {
            let (docs, r, w) = source_coverage::project_textual(m, &unit, a, &mut budget);
            out.extend(docs);
            coverage.push(r);
            if let Some(w) = w {
                warnings.push(w);
            }
            continue;
        }
        let mut r = SourceCoverage::new(m, a);
        if kind == SourceCoverageKind::Epub {
            match project_epub(
                &unit,
                a,
                budget.text as usize,
                budget.epub_chapters,
                budget.markup,
            ) {
                Ok(Ok(extracted)) => {
                    budget.text -= extracted.consumed_bytes as u64;
                    budget.epub_chapters -= extracted.chapters.len() as u32;
                    budget.markup -= extracted.consumed_markup_bytes;
                    r.total_segments = Some(extracted.chapter_count as u64);
                    r.continuation=extracted.next_chapter.map(|chapter|serde_json::json!({"next_chapter":chapter,"task_id":Uuid::new_v4().to_string(),"parser_version":1}));
                    let detail = if extracted.complete && extracted.warning.is_none() {
                        None
                    } else {
                        Some(
                            extracted
                                .warning
                                .unwrap_or_else(|| "chapter projection incomplete".into()),
                        )
                    };
                    r.set(
                        if detail.is_none() {
                            SourceCoverageState::Complete
                        } else {
                            SourceCoverageState::Partial
                        },
                        true,
                        detail.clone(),
                    );
                    if let Some(detail) = detail {
                        warnings.push(derived_epub_warning(&m.id, &a.id, &detail));
                    }
                    for chapter in extracted.chapters {
                        r.ranges.push(SourceCoverageRange::EpubChapter {
                            chapter: chapter.chapter,
                            path: chapter.path.clone(),
                        });
                        out.push(Doc{kind:SearchKind::EpubChapter,source_id:format!("{}:v{}:c{}",a.id,a.version,chapter.chapter),
                            attachment_id:Some(a.id.clone()),page:None,body:chapter.text,anchor:Some(serde_json::json!({
                            "kind":"epub_chapter","attachment_version":a.version,"attachment_sha256":a.sha256,"chapter":chapter.chapter,"path":chapter.path
                        })),timestamp_ms:None});
                    }
                }
                Ok(Err(e)) => {
                    budget.markup = 0;
                    let detail = format!("{e:#}");
                    r.set(SourceCoverageState::Partial, true, Some(detail.clone()));
                    warnings.push(derived_epub_warning(&m.id, &a.id, &detail));
                }
                Err(e) => warnings.push(source_coverage::source_error(m, a, &mut r, e)),
            }
        } else if kind == SourceCoverageKind::Pdf {
            // Verify the source for expected PDF extraction coverage, even
            // when no page cache exists; don't equate a cached ordinal with
            // complete text or silently trust corrupted source bytes.
            let verified = import_proof.and_then(|proof| proof.verified_pdf_path(root, m, &unit, a));
            match verified.map_or_else(|| source_coverage::verify_source(&unit, a), Ok) {
                Err(e) => warnings.push(source_coverage::source_error(m, a, &mut r, e)),
                Ok(_) => {
                    let task = pdf_index::read_task(root, &m.id, a);
                    let legacy = read_page_cache(root, &m.id, a);
                    let (mut pages, expected, typed_complete, typed_detail) = match (task, legacy) {
                        (Ok(Some(t)), Ok(legacy)) => {
                            let mut pages = t.terminal_pages();
                            if let Some(cache) = legacy {
                                for p in cache.pages.into_iter().filter(|p| {
                                    crate::ocr_corrections::is_corrected_extractor(&p.extractor)
                                }) {
                                    if !pages.iter().any(|x| x.page == p.page) {
                                        pages.push(p);
                                    }
                                }
                            }
                            let complete = t.is_complete(m);
                            r.continuation=t.cursor(m).map(|c|serde_json::json!({"next_page":c.next_page,"page_count":c.page_count,"task_id":c.task_id,"parser_version":1}));
                            let detail = (!complete).then(|| t.pending_detail(m));
                            (pages, Some(t.page_count()), Some(complete), detail)
                        }
                        (Ok(None), Ok(legacy)) => match legacy {
                            Some(c) => (c.pages, c.expected_page_count, None, None),
                            None => (vec![], None, None, None),
                        },
                        (Err(e), _) | (_, Err(e)) => {
                            let detail = format!("PDF derived cache: {e:#}");
                            warnings.push(source_coverage::derived_warning(m, a, &detail));
                            r.set(SourceCoverageState::Partial, true, Some(detail));
                            (vec![], None, None, None)
                        }
                    };
                    overlay_corrections(m, a, &mut pages);
                    if typed_complete.is_some()
                        && expected.is_some_and(|n| pages.iter().any(|p| p.page > n))
                    {
                        let n = expected.unwrap();
                        pages.retain(|p| p.page <= n);
                        let detail="PDF authoritative correction lies outside verified page count; correction preserved, invalid page anchor not indexed".to_string();
                        warnings.push(source_coverage::derived_warning(m, a, &detail));
                        r.set(SourceCoverageState::Partial, true, Some(detail));
                    }
                    r.total_segments = expected.map(u64::from);
                    if r.state != SourceCoverageState::Partial {
                        // Legacy dense receipts never prove visual blankness.
                        let complete = typed_complete.unwrap_or_else(|| {
                            expected.is_some_and(|n| {
                                dense_pages(&pages, n)
                                    && pages.iter().all(|p| !p.text.trim().is_empty())
                            })
                        });
                        let state = if complete {
                            SourceCoverageState::Complete
                        } else if pages.is_empty() {
                            SourceCoverageState::ExtractionPending
                        } else {
                            SourceCoverageState::Partial
                        };
                        let detail = if complete {
                            None
                        } else {
                            typed_detail.or_else(||Some(if pages.is_empty(){"PDF text extraction pending; no full-page extent receipt".into()}else{"PDF extracted/corrected pages available; whole page extent or visual empty evidence not validated".into()}))
                        };
                        r.set(state, true, detail);
                    }
                    for page in pages {
                        r.ranges
                            .push(SourceCoverageRange::PdfPage { page: page.page });
                        out.push(Doc {
                            kind: SearchKind::PdfPage,
                            source_id: format!("{}:v{}:p{}", a.id, a.version, page.page),
                            attachment_id: Some(a.id.clone()),
                            page: Some(page.page),
                            body: page.text,
                            anchor: Some(serde_json::json!({
                                "kind":"pdf_page","attachment_version":a.version,
                                "attachment_sha256":a.sha256,"page":page.page
                            })),
                            timestamp_ms: None,
                        });
                    }
                }
            }
        } else {
            // No automatic media transcript claim. Metadata-only source is
            // not a supported expected fulltext source. Check existence/size
            // cheaply, but do not claim a SHA receipt for opaque media.
            match (|| -> Result<()> {
                let path = checked_file(&unit, &a.relative_path)?;
                ensure!(
                    fs::metadata(path)?.len() == a.size,
                    "attachment size mismatch"
                );
                Ok(())
            })() {
                Ok(()) => r.set(
                    SourceCoverageState::MetadataOnly,
                    false,
                    Some(if kind == SourceCoverageKind::Media {
                        "audio/video metadata only; no automatic transcript claimed".into()
                    } else {
                        "unsupported binary fulltext; attachment metadata only".into()
                    }),
                ),
                Err(e) => warnings.push(source_coverage::source_error(m, a, &mut r, e)),
            }
        }
        coverage.push(r);
    }
    Ok((out, warnings, coverage))
}
struct PreparedDoc {
    doc: Doc,
    folded: String,
    anchor: Option<String>,
}
struct PreparedProjection {
    id: String,
    title: String,
    revision: u64,
    deleted: bool,
    complete: bool,
    signature: String,
    digest: String,
    facets: Vec<(&'static str, String, String)>,
    docs: Vec<PreparedDoc>,
    warnings: Vec<String>,
    coverage: Vec<SourceCoverage>,
    retained_sources: BTreeMap<String, resumable::RetainedSource>,
    public_payload: Option<public_metadata::Payload>,
    desktop_payload:Option<desktop::Prepared>,
    initial_guard: Option<InitialProjectionGuard>,
    initial_profile: InitialProjectionProfile,
}
fn prepare_projection(
    root: &Path,
    m: &UnitManifest,
    digest: &str,
    full: bool,
) -> Result<PreparedProjection> {
    prepare_projection_with_retained(root, m, digest, full, BTreeMap::new(), None)
}
fn prepare_projection_with_retained(
    root: &Path,
    m: &UnitManifest,
    digest: &str,
    full: bool,
    retained_sources: BTreeMap<String, resumable::RetainedSource>,
    import_proof: Option<&sparse::ImportSourceProof<'_>>,
) -> Result<PreparedProjection> {
    let signature = signature(root, &m.id, m.revision)?;
    prepare_projection_with_signature(root,m,digest,full,retained_sources,signature,None,import_proof)
}
fn prepare_projection_with_signature(
    root: &Path, m: &UnitManifest, digest: &str, full: bool,
    retained_sources: BTreeMap<String,resumable::RetainedSource>, signature:String,
    initial_guard: Option<InitialProjectionGuard>,
    import_proof: Option<&sparse::ImportSourceProof<'_>>,
) -> Result<PreparedProjection> {
    let complete = full || m.deleted;
    let (raw_docs, warnings, coverage) = if m.deleted {
        (vec![], vec![], vec![])
    } else {
        docs_for(root, m, full, &retained_sources, import_proof)?
    };
    let mut facets = Vec::new();
    if !m.deleted {
        for (kind, values) in [
            ("tag", &m.metadata.tags),
            ("collection", &m.metadata.collections),
            ("creator", &m.metadata.creators),
        ] {
            for value in values {
                let f = fold(value);
                if !f.is_empty() {
                    facets.push((kind, value.clone(), f));
                }
            }
        }
        if let Some(doi) = &m.metadata.doi {
            if let Some(f) = crate::identifier::normalize_doi(doi) {
                facets.push(("doi", doi.clone(), f));
            }
        }
        let key = title_key(&m.title);
        if !key.is_empty() {
            facets.push(("title_key", m.title.clone(), key));
        }
    }
    let docs = raw_docs
        .into_iter()
        .map(|doc| {
            let anchor = doc.anchor.as_ref().map(serde_json::to_string).transpose()?;
            let folded = doc.body.to_lowercase();
            Ok(PreparedDoc {
                doc,
                folded,
                anchor,
            })
        })
        .collect::<Result<Vec<_>>>()?;
    Ok(PreparedProjection {
        id: m.id.clone(),
        title: m.title.clone(),
        revision: m.revision,
        deleted: m.deleted,
        complete,
        signature,
        digest: digest.into(),
        facets,
        docs,
        warnings,
        coverage,
        retained_sources,
        desktop_payload:desktop::prepare(m,digest),
        initial_guard,
        initial_profile: InitialProjectionProfile::default(),
        public_payload: if m.deleted {
            None
        } else {
            public_metadata::Payload::from_manifest(m).ok()
        },
    })
}
// Keep FTS population inside the same SQLite transaction as source rows,
// but amortize virtual-table statement overhead over bounded row batches.
// Rowids are read back from search_docs rather than duplicating text buffers.
const FTS_WRITE_BATCH: usize = 512;
#[derive(Default)]
struct FtsWriteBatch {
    rows: Vec<i64>,
    write_micros: u64,
    negative: negative::Writer,
    new_public: public_metadata::NewPublicBatch,
}
impl FtsWriteBatch {
    fn begin(db: &Connection, defer_negative: bool) -> Result<Self> {
        Ok(Self {
            negative: negative::Writer::begin(db, defer_negative)?,
            ..Default::default()
        })
    }
    fn add(&mut self, db: &Connection, rowid: i64) -> Result<()> {
        self.rows.push(rowid);
        if self.rows.len() >= FTS_WRITE_BATCH {
            self.flush(db)?;
        }
        Ok(())
    }
    fn flush(&mut self, db: &Connection) -> Result<()> {
        self.new_public.flush(db)?;
        if self.rows.is_empty() {
            return Ok(());
        }
        let started = std::time::Instant::now();
        let placeholders = vec!["?"; self.rows.len()].join(",");
        for table in ["search_fts", "search_trigram"] {
            let sql=format!("INSERT INTO {table}(rowid,body) SELECT rowid,body FROM search_docs WHERE rowid IN ({placeholders}) ORDER BY rowid");
            let changed = cached_execute(db, &sql, params_from_iter(self.rows.iter()))?;
            ensure!(changed == self.rows.len(), "FTS batch/source row mismatch");
        }
        self.rows.clear();
        self.write_micros += micros(started.elapsed());
        Ok(())
    }
}
fn insert_prepared_docs(
    db: &Connection,
    id: &str,
    docs: Vec<PreparedDoc>,
    complete: bool,
    fts: &mut FtsWriteBatch,
    prior: Option<&negative::PriorFolded>,
) -> Result<()> {
    let mut insert_doc=db.prepare_cached("INSERT INTO search_docs(unit_id,kind,source_id,attachment_id,page,body,folded,anchor,timestamp_ms) VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)")?;
    for prepared in docs {
        let doc = prepared.doc;
        fts.negative.observe_replacement(
            &prepared.folded,
            prior,
            doc.kind.as_str(),
            &doc.source_id,
        );
        insert_doc.execute(params![
            id,
            doc.kind.as_str(),
            doc.source_id,
            doc.attachment_id,
            doc.page,
            doc.body,
            prepared.folded,
            prepared.anchor,
            doc.timestamp_ms
        ])?;
        if complete {
            fts.add(db, db.last_insert_rowid())?;
        }
    }
    Ok(())
}
fn write_projection_batched(
    db: &Connection,
    p: PreparedProjection,
    replace: bool,
    fts: &mut FtsWriteBatch,
) -> Result<Vec<String>> {
    if let Some(guard) = &p.initial_guard { guard.check()?; }
    let retaining = !p.retained_sources.is_empty();
    ensure!(
        !retaining || (replace && !p.deleted && p.complete),
        "invalid retained source publication"
    );
    let prior = if retaining {
        // Delete only old rows not proved retained. The actual rowids of
        // retained text and both FTS tables remain untouched.
        let mut removed = Vec::<i64>::new();
        let mut stmt =
            db.prepare_cached("SELECT rowid,kind,attachment_id FROM search_docs WHERE unit_id=?1")?;
        let mut rows = stmt.query([&p.id])?;
        while let Some(row) = rows.next()? {
            let kind = row.get_ref(1)?.as_str()?;
            let keep = row
                .get::<_, Option<String>>(2)?
                .as_ref()
                .and_then(|a| p.retained_sources.get(a))
                .is_some_and(|kept| kept.kind().as_str() == kind);
            if !keep {
                removed.push(row.get(0)?);
            }
        }
        drop(rows);
        drop(stmt);
        let prior = fts.negative.capture_prior_rows(db, &p.id, &removed);
        for ids in removed.chunks(FTS_WRITE_BATCH) {
            let placeholders = vec!["?"; ids.len()].join(",");
            for table in ["search_fts", "search_trigram", "search_docs"] {
                let sql = format!("DELETE FROM {table} WHERE rowid IN ({placeholders})");
                ensure!(
                    cached_execute(db, &sql, params_from_iter(ids.iter()))? == ids.len(),
                    "retention delete mismatch"
                );
            }
        }
        // Coverage deletion cascades old markers. Reinsert the re-bound
        // receipts and markers below, in this same transaction.
        source_coverage::delete(db, &p.id)?;
        for table in ["facets", "items", "unit_projection"] {
            let col = if table == "facets" { "unit_id" } else { "id" };
            db.execute(&format!("DELETE FROM {table} WHERE {col}=?1"), [&p.id])?;
        }
        prior
    } else {
        let prior = if replace && !p.deleted {
            fts.negative.capture_prior(db, &p.id)
        } else {
            None
        };
        if replace {
            delete_projection_inner(db, &p.id, p.deleted)?;
        }
        prior
    };
    cached_execute(db,"INSERT INTO unit_projection(id,revision,signature,manifest_sha256,warnings,complete) VALUES (?1,?2,?3,?4,?5,?6)",params![p.id,p.revision,p.signature,p.digest,serde_json::to_string(&p.warnings)?,p.complete])?;
    source_coverage::insert(db, &p.coverage)?;
    for (id, kept) in &p.retained_sources {
        if kept.resumed {
            db.execute(
                &format!(
                    "INSERT INTO {}(unit_id,attachment_id) VALUES(?1,?2)",
                    kept.marker_table()
                ),
                params![p.id, id],
            )?;
        }
    }
    desktop::write(db,p.desktop_payload.as_ref(),&p.id)?;
    if p.deleted {
        return Ok(p.warnings);
    }
    if replace {
        public_metadata::write(db, &p.id, p.revision, &p.digest, p.public_payload.as_ref())?;
    } else {
        fts.new_public.push(db, &p.id, p.revision, &p.digest, p.public_payload.as_ref())?;
    }
    cached_execute(
        db,
        "INSERT INTO items(id,title,revision,search_text) VALUES (?1,?2,?3,?4)",
        params![p.id, p.title, p.revision, p.title],
    )?;
    let mut insert_facet = db.prepare_cached(
        "INSERT OR IGNORE INTO facets(unit_id,kind,value,folded) VALUES (?1,?2,?3,?4)",
    )?;
    for (kind, value, folded) in p.facets {
        insert_facet.execute(params![p.id, kind, value, folded])?;
    }
    drop(insert_facet);
    insert_prepared_docs(db, &p.id, p.docs, p.complete, fts, prior.as_ref())?;
    Ok(p.warnings)
}

// Cold, newly projected units may batch ordinary relational inserts before
// FTS indexing. Changed units, interactive commits and pending completion keep
// the original exact writer. Bound the buffer by both units and text bytes.
const RELATIONAL_BATCH_UNITS: usize = 64;
const RELATIONAL_BATCH_BYTES: usize = 4 * 1024 * 1024;
const RELATIONAL_SQL_ROWS: usize = 64;
#[derive(Default)]
struct NewProjectionBatch {
    pending: Vec<PreparedProjection>,
    bytes: usize,
    written: usize,
}
fn sql_int(n: u64) -> Result<SqlValue> {
    Ok(SqlValue::Integer(i64::try_from(n)?))
}
fn sql_text(s: Option<String>) -> SqlValue {
    s.map(SqlValue::Text).unwrap_or(SqlValue::Null)
}
fn sql_optional_int(n: Option<u64>) -> Result<SqlValue> {
    Ok(n.map(sql_int).transpose()?.unwrap_or(SqlValue::Null))
}
fn insert_rows(
    db: &Connection,
    statement_prefix: &str,
    columns: usize,
    rows: &[Vec<SqlValue>],
    allow_ignored: bool,
) -> Result<()> {
    let one = format!("({})", vec!["?"; columns].join(","));
    for rows in rows.chunks(RELATIONAL_SQL_ROWS) {
        ensure!(
            rows.iter().all(|row| row.len() == columns),
            "relational batch column mismatch"
        );
        let sql = format!(
            "{statement_prefix} {}",
            vec![one.as_str(); rows.len()].join(",")
        );
        let changed = cached_execute(db, &sql, params_from_iter(rows.iter().flatten()))?;
        ensure!(
            allow_ignored || changed == rows.len(),
            "relational batch/source row mismatch"
        );
    }
    Ok(())
}
impl NewProjectionBatch {
    fn approximate_bytes(p: &PreparedProjection) -> usize {
        let mut total = p.title.len() + p.signature.len() + p.digest.len() + p.id.len() + 256;
        for d in &p.docs {
            total = total
                .saturating_add(d.doc.body.len())
                .saturating_add(d.folded.len())
                .saturating_add(d.anchor.as_ref().map_or(0, String::len))
                .saturating_add(d.doc.source_id.len())
                .saturating_add(128);
        }
        for record in &p.coverage {
            total = total
                .saturating_add(serde_json::to_vec(record).map_or(1024, |v| v.len()))
                .saturating_add(128);
        }
        if let Some(public) = &p.public_payload {
            total = total.saturating_add(public.bytes());
        }
        if let Some(desktop)=&p.desktop_payload { total=total.saturating_add(desktop.bytes()); }
        for (_, value, folded) in &p.facets {
            total = total
                .saturating_add(value.len())
                .saturating_add(folded.len())
                .saturating_add(96);
        }
        total
    }
    fn push(
        &mut self,
        db: &Connection,
        p: PreparedProjection,
        fts: &mut FtsWriteBatch,
    ) -> Result<Vec<String>> {
        let bytes = Self::approximate_bytes(&p);
        if self.pending.len() >= RELATIONAL_BATCH_UNITS
            || self.bytes.saturating_add(bytes) > RELATIONAL_BATCH_BYTES
        {
            self.flush(db, fts)?;
        }
        if bytes > RELATIONAL_BATCH_BYTES {
            return write_projection_batched(db, p, false, fts);
        }
        let warnings = p.warnings.clone();
        self.bytes += bytes;
        self.pending.push(p);
        Ok(warnings)
    }
    fn flush(&mut self, db: &Connection, fts: &mut FtsWriteBatch) -> Result<()> {
        if self.pending.is_empty() {
            return Ok(());
        }
        let pending = std::mem::take(&mut self.pending);
        self.bytes = 0;
        let count = pending.len();
        let mut projections = Vec::with_capacity(count);
        let mut items = Vec::with_capacity(count);
        let mut facets = Vec::new();
        let mut docs = Vec::new();
        let mut indexed_rowids = Vec::new();
        // SQLite's normal implicit ROWID selection is max+1; use the same
        // sequence explicitly so FTS references remain exact and rowids are
        // never inferred from a bulk INSERT's last_insert_rowid value.
        let mut rowid: i64 =
            db.query_row("SELECT COALESCE(MAX(rowid),0) FROM search_docs", [], |r| {
                r.get(0)
            })?;
        ensure!(rowid >= 0, "invalid source rowid");
        for p in pending {
            if let Some(guard) = &p.initial_guard { guard.check()?; }
            desktop::write(db,p.desktop_payload.as_ref(),&p.id)?;
            if !p.deleted {
                fts.new_public.push(
                    db,
                    &p.id,
                    p.revision,
                    &p.digest,
                    p.public_payload.as_ref(),
                )?;
            }
            let revision = sql_int(p.revision)?;
            projections.push(vec![
                SqlValue::Text(p.id.clone()),
                revision.clone(),
                SqlValue::Text(p.signature),
                SqlValue::Text(p.digest),
                SqlValue::Text(serde_json::to_string(&p.warnings)?),
                SqlValue::Integer(i64::from(p.complete)),
            ]);
            source_coverage::insert(db, &p.coverage)?;
            if p.deleted {
                continue;
            }
            items.push(vec![
                SqlValue::Text(p.id.clone()),
                SqlValue::Text(p.title.clone()),
                revision,
                SqlValue::Text(p.title),
            ]);
            for (kind, value, folded) in p.facets {
                facets.push(vec![
                    SqlValue::Text(p.id.clone()),
                    SqlValue::Text(kind.into()),
                    SqlValue::Text(value),
                    SqlValue::Text(folded),
                ]);
            }
            for prepared in p.docs {
                fts.negative.observe(&prepared.folded);
                rowid = rowid
                    .checked_add(1)
                    .ok_or_else(|| anyhow!("source rowid overflow"))?;
                let d = prepared.doc;
                docs.push(vec![
                    SqlValue::Integer(rowid),
                    SqlValue::Text(p.id.clone()),
                    SqlValue::Text(d.kind.as_str().into()),
                    SqlValue::Text(d.source_id),
                    sql_text(d.attachment_id),
                    sql_optional_int(d.page.map(u64::from))?,
                    SqlValue::Text(d.body),
                    SqlValue::Text(prepared.folded),
                    sql_text(prepared.anchor),
                    sql_optional_int(d.timestamp_ms)?,
                ]);
                if p.complete {
                    indexed_rowids.push(rowid);
                }
            }
        }
        insert_rows(db,"INSERT INTO unit_projection(id,revision,signature,manifest_sha256,warnings,complete) VALUES",6,&projections,false)?;
        insert_rows(
            db,
            "INSERT INTO items(id,title,revision,search_text) VALUES",
            4,
            &items,
            false,
        )?;
        insert_rows(
            db,
            "INSERT OR IGNORE INTO facets(unit_id,kind,value,folded) VALUES",
            4,
            &facets,
            true,
        )?;
        insert_rows(db,"INSERT INTO search_docs(rowid,unit_id,kind,source_id,attachment_id,page,body,folded,anchor,timestamp_ms) VALUES",10,&docs,false)?;
        for rowid in indexed_rowids {
            fts.add(db, rowid)?;
        }
        self.written += count;
        Ok(())
    }
}
// Experimental inner-transaction reuse for ordinary next-revision native
// publication only. A clean prior projection is still disposable: explicit
// rebuild, startup reconciliation, pending completion, same-revision reader
// indexing, tombstones, and any suspect row retain the full writer.
const REUSE_DOC_LIMIT: usize = 100_000;
struct ReusePlan {
    retained: BTreeSet<usize>,
    removed: Vec<i64>,
    same_facets: bool,
}

/// Compare canonical projected row identity as exact fields, not a
/// probabilistic hash or source ID alone. Anchor is the actual prepared
/// serialization. Borrow body/folded from SQLite; avoid copying long pages.
fn exact_prepared_doc(row: &rusqlite::Row<'_>, doc: &PreparedDoc) -> Result<bool> {
    Ok(row.get::<_, Option<String>>(3)? == doc.doc.attachment_id
        && row.get::<_, Option<u32>>(4)? == doc.doc.page
        && row.get_ref(5)?.as_str()? == doc.doc.body
        && row.get_ref(6)?.as_str()? == doc.folded
        && row.get::<_, Option<String>>(7)? == doc.anchor
        && row.get::<_, Option<u64>>(8)? == doc.doc.timestamp_ms)
}
fn plan_reuse(
    db: &Connection,
    p: &PreparedProjection,
    old: &ProjectionState,
    prior_manifest: &UnitManifest,
) -> Result<Option<ReusePlan>> {
    if p.deleted
        || !p.complete
        || !p.warnings.is_empty()
        || p.docs.len() > REUSE_DOC_LIMIT
        || prior_manifest.deleted
        || prior_manifest.id != p.id
        || prior_manifest.revision != old.revision
    {
        return Ok(None);
    }
    let prior_item: Option<(u64, String, String)> = db
        .query_row(
            "SELECT revision,title,search_text FROM items WHERE id=?1",
            [&p.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    if prior_item.as_ref().is_none_or(|(rev, title, text)| {
        *rev != old.revision || title != &prior_manifest.title || text != title
    }) {
        return Ok(None);
    }
    let mut new_docs = BTreeMap::<&str, BTreeMap<&str, usize>>::new();
    for (i, doc) in p.docs.iter().enumerate() {
        if new_docs
            .entry(doc.doc.kind.as_str())
            .or_default()
            .insert(&doc.doc.source_id, i)
            .is_some()
        {
            return Ok(None);
        }
    }
    // Ensure the prior authoritative non-page source closure is present.
    // Derived pages must also belong to a prior attachment/version. Missing
    // page rows not visible in the old cache can only be added, never skipped
    // unless their exact new row exists. Explicit FTS rebuild still repairs
    // structural/content corruption beyond ordinary projection trust.
    let mut old_keys = BTreeMap::<&str, BTreeSet<&str>>::new();
    old_keys
        .entry("metadata")
        .or_default()
        .insert(&prior_manifest.id);
    for note in &prior_manifest.notes {
        old_keys.entry("note").or_default().insert(&note.id);
    }
    for annotation in &prior_manifest.annotations {
        old_keys
            .entry("annotation")
            .or_default()
            .insert(&annotation.id);
    }
    let mut versions = BTreeMap::<&str, u64>::new();
    for attachment in &prior_manifest.attachments {
        old_keys
            .entry("attachment")
            .or_default()
            .insert(&attachment.id);
        versions.insert(&attachment.id, attachment.version);
    }
    let mut retained = BTreeSet::new();
    let mut removed = Vec::new();
    let mut stmt = db.prepare_cached(
        "SELECT d.rowid,d.kind,d.source_id,d.attachment_id,d.page,d.body,d.folded,d.anchor,d.timestamp_ms,
            EXISTS(SELECT 1 FROM search_fts f WHERE f.rowid=d.rowid),
            EXISTS(SELECT 1 FROM search_trigram t WHERE t.rowid=d.rowid)
         FROM search_docs d WHERE d.unit_id=?1"
    )?;
    let mut rows = stmt.query([&p.id])?;
    let mut old_count = 0usize;
    while let Some(row) = rows.next()? {
        old_count += 1;
        if old_count > REUSE_DOC_LIMIT {
            return Ok(None);
        }
        let rowid: i64 = row.get(0)?;
        let kind = row.get_ref(1)?.as_str()?;
        let source = row.get_ref(2)?.as_str()?;
        if rowid <= 0 || !row.get::<_, bool>(9)? || !row.get::<_, bool>(10)? {
            return Ok(None);
        }
        if kind == "pdf_page" {
            let attachment: Option<String> = row.get(3)?;
            let page: Option<u32> = row.get(4)?;
            let Some(attachment) = attachment.as_deref() else {
                return Ok(None);
            };
            let Some(&version) = versions.get(attachment) else {
                return Ok(None);
            };
            if !page.is_some_and(|page| {
                page > 0 && source == format!("{attachment}:v{version}:p{page}")
            }) {
                return Ok(None);
            }
        } else if kind == "epub_chapter" {
            let attachment: Option<String> = row.get(3)?;
            let page: Option<u32> = row.get(4)?;
            let anchor: Option<String> = row.get(7)?;
            let Some(a) = prior_manifest
                .attachments
                .iter()
                .find(|a| Some(a.id.as_str()) == attachment.as_deref() && is_epub_attachment(a))
            else {
                return Ok(None);
            };
            let Some(anchor) = anchor else {
                return Ok(None);
            };
            let anchor: serde_json::Value = serde_json::from_str(&anchor)?;
            let Some(chapter) = anchor
                .get("chapter")
                .and_then(|v| v.as_u64())
                .and_then(|v| u32::try_from(v).ok())
                .filter(|n| *n > 0)
            else {
                return Ok(None);
            };
            if page.is_some()
                || anchor.get("kind").and_then(|v| v.as_str()) != Some("epub_chapter")
                || anchor.get("attachment_version").and_then(|v| v.as_u64()) != Some(a.version)
                || anchor.get("attachment_sha256").and_then(|v| v.as_str())
                    != Some(a.sha256.as_str())
                || anchor
                    .get("path")
                    .and_then(|v| v.as_str())
                    .is_none_or(str::is_empty)
                || source != format!("{}:v{}:c{chapter}", a.id, a.version)
            {
                return Ok(None);
            }
        } else if matches!(kind, "html_section" | "text_segment" | "subtitle_cue") {
            let attachment: Option<String> = row.get(3)?;
            let anchor: Option<String> = row.get(7)?;
            let Some(a) = prior_manifest
                .attachments
                .iter()
                .find(|a| Some(a.id.as_str()) == attachment.as_deref())
            else {
                return Ok(None);
            };
            let Some(anchor) = anchor else {
                return Ok(None);
            };
            let anchor: serde_json::Value = serde_json::from_str(&anchor)?;
            if anchor.get("kind").and_then(|v| v.as_str()) != Some(kind)
                || anchor.get("attachment_version").and_then(|v| v.as_u64()) != Some(a.version)
                || anchor.get("attachment_sha256").and_then(|v| v.as_str())
                    != Some(a.sha256.as_str())
            {
                return Ok(None);
            }
        } else if !old_keys
            .get_mut(kind)
            .is_some_and(|keys| keys.remove(source))
        {
            return Ok(None);
        }
        match new_docs.get(kind).and_then(|docs| docs.get(source)) {
            Some(&i) if exact_prepared_doc(row, &p.docs[i])? => {
                retained.insert(i);
            }
            _ => removed.push(rowid),
        }
    }
    drop(rows);
    drop(stmt);
    if old_keys.values().any(|keys| !keys.is_empty()) || retained.is_empty() {
        return Ok(None);
    }
    let mut stmt = db.prepare_cached("SELECT kind,value,folded FROM facets WHERE unit_id=?1")?;
    let actual = stmt
        .query_map([&p.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<BTreeSet<_>>>()?;
    let expected = p
        .facets
        .iter()
        .map(|(k, v, f)| (k.to_string(), v.clone(), f.clone()))
        .collect::<BTreeSet<_>>();
    Ok(Some(ReusePlan {
        retained,
        removed,
        same_facets: actual == expected,
    }))
}

/// Delete only changed or removed document rows, never retained ones.
/// All mutations and FTS inserts remain part of the existing transaction.
fn apply_reuse(
    db: &Connection,
    p: PreparedProjection,
    old: &ProjectionState,
    plan: ReusePlan,
    fts: &mut FtsWriteBatch,
) -> Result<Vec<String>> {
    // Capture actual changed/removed old folded bytes in this transaction,
    // for optional negative proof delta. Retained rows are simply covered by
    // the previous certificate; neither their SQL INSERT nor observe executes.
    let prior = fts.negative.capture_prior_rows(db, &p.id, &plan.removed);
    for ids in plan.removed.chunks(FTS_WRITE_BATCH) {
        let placeholders = vec!["?"; ids.len()].join(",");
        for table in ["search_fts", "search_trigram", "search_docs"] {
            let sql = format!("DELETE FROM {table} WHERE rowid IN ({placeholders})");
            let changed = cached_execute(db, &sql, params_from_iter(ids.iter()))?;
            ensure!(
                changed == ids.len(),
                "retained-row replacement changed unexpectedly"
            );
        }
    }
    let updated = cached_execute(db,
        "UPDATE unit_projection SET revision=?1,signature=?2,manifest_sha256=?3,warnings=?4,complete=1
         WHERE id=?5 AND revision=?6 AND signature=?7 AND manifest_sha256=?8 AND complete=1",
        params![p.revision,p.signature,p.digest,serde_json::to_string(&p.warnings)?,p.id,old.revision,old.signature,old.manifest_sha256])?;
    ensure!(
        updated == 1,
        "prior projection changed during retained-row publication"
    );
    let updated = cached_execute(
        db,
        "UPDATE items SET title=?1,revision=?2,search_text=?1 WHERE id=?3 AND revision=?4",
        params![p.title, p.revision, p.id, old.revision],
    )?;
    ensure!(
        updated == 1,
        "prior item changed during retained-row publication"
    );
    if !plan.same_facets {
        cached_execute(db, "DELETE FROM facets WHERE unit_id=?1", [&p.id])?;
        let mut facet = db.prepare_cached(
            "INSERT OR IGNORE INTO facets(unit_id,kind,value,folded) VALUES(?1,?2,?3,?4)",
        )?;
        for (kind, value, folded) in p.facets {
            facet.execute(params![p.id, kind, value, folded])?;
        }
    }
    source_coverage::delete(db, &p.id)?;
    source_coverage::insert(db, &p.coverage)?;
    desktop::write(db,p.desktop_payload.as_ref(),&p.id)?;
    public_metadata::write(db, &p.id, p.revision, &p.digest, p.public_payload.as_ref())?;
    let retained_count = plan.retained.len();
    let replaced_count = p.docs.len() - retained_count;
    let docs = p
        .docs
        .into_iter()
        .enumerate()
        .filter_map(|(i, doc)| (!plan.retained.contains(&i)).then_some(doc))
        .collect();
    insert_prepared_docs(db, &p.id, docs, true, fts, prior.as_ref())?;
    // Diagnostics only (attempts inside the transaction; benchmark also
    // checks actual committed row IDs and exact post-commit oracle).
    REUSE_PUBLICATIONS.fetch_add(1, AtomicOrdering::Relaxed);
    REUSE_RETAINED.fetch_add(retained_count as u64, AtomicOrdering::Relaxed);
    REUSE_REPLACED.fetch_add(replaced_count as u64, AtomicOrdering::Relaxed);
    Ok(p.warnings)
}

/// Prove this is our own ordinary next-revision write from the prior clean
/// generation receipt, with the old immutable manifest still exact. Any
/// mismatch falls back to ordinary full projection, not partial reuse.
fn prior_reuse_manifest(
    root: &Path,
    m: &UnitManifest,
    old: &ProjectionState,
    previous: &Generation,
    annotation_edit: bool,
) -> Option<UnitManifest> {
    if !reuse_unchanged_enabled(annotation_edit)
        || m.deleted
        || !old.complete
        || old.signature.is_empty()
        || !old.warnings.is_empty()
        || !previous.warnings.is_empty()
        || previous.pending != 0
        || old.revision.checked_add(1) != Some(m.revision)
        || m.parent_revision != Some(old.revision)
    {
        return None;
    }
    let marker = read_marker(root).ok()?;
    if marker.format != 1
        || marker.generation != previous.generation
        || stat_identity(&root.join("units"), true).ok()? != marker.units_identity
    {
        return None;
    }
    let (prior, digest) =
        read_revision_with_hash(&root.join("units").join(&m.id), old.revision).ok()?;
    if digest != old.manifest_sha256 || prior.deleted || prior.id != m.id {
        return None;
    }
    Some(prior)
}
fn write_projection(
    db: &Connection,
    p: PreparedProjection,
    replace: bool,
    defer_negative: bool,
    reuse: Option<(&ProjectionState, &UnitManifest)>,
) -> Result<(Vec<String>, negative::Writer)> {
    let mut fts = FtsWriteBatch::begin(db, defer_negative)?;
    let warnings = if !p.retained_sources.is_empty() {
        write_projection_batched(db, p, replace, &mut fts)?
    } else if let Some((old, prior)) = reuse {
        // Plan has no side effects; uncertain prior rows fall back BEFORE
        // mutating any source rows. Once application starts, an unexpected
        // failure rolls the entire SQLite transaction back, as before.
        match plan_reuse(db, &p, old, prior).ok().flatten() {
            Some(plan) => apply_reuse(db, p, old, plan, &mut fts)?,
            None => write_projection_batched(db, p, replace, &mut fts)?,
        }
    } else {
        write_projection_batched(db, p, replace, &mut fts)?
    };
    fts.flush(db)?;
    Ok((warnings, fts.negative))
}
/// Complete a metadata-ready row without deleting/recreating its metadata and
/// facets when its source identity and actual metadata projection still match.
/// A stale, incomplete or unexpected row falls back to the full safe writer.
fn complete_prepared_projection(
    db: &Connection,
    mut p: PreparedProjection,
    old: &ProjectionState,
    fts: &mut FtsWriteBatch,
) -> Result<Vec<String>> {
    if old.complete
        || !p.complete
        || p.deleted
        || old.revision != p.revision
        || old.signature != p.signature
        || old.manifest_sha256 != p.digest
        || p.docs
            .first()
            .is_none_or(|d| d.doc.kind != SearchKind::Metadata)
    {
        return write_projection_batched(db, p, true, fts);
    }
    let meta = &p.docs[0];
    let rowid:Option<i64>=db.query_row("SELECT d.rowid FROM search_docs d JOIN items i ON i.id=d.unit_id WHERE d.unit_id=?1 AND d.kind='metadata' AND d.source_id=?1 AND d.body=?2 AND d.folded=?3 AND i.title=?4 AND i.revision=?5 AND d.attachment_id IS NULL AND d.page IS NULL AND d.anchor IS NULL AND d.timestamp_ms IS NULL AND NOT EXISTS(SELECT 1 FROM search_docs extra WHERE extra.unit_id=d.unit_id AND extra.rowid<>d.rowid) AND NOT EXISTS(SELECT 1 FROM search_fts f WHERE f.rowid=d.rowid) AND NOT EXISTS(SELECT 1 FROM search_trigram t WHERE t.rowid=d.rowid)",params![p.id,meta.doc.body,meta.folded,p.title,p.revision],|r|r.get(0)).optional()?;
    let Some(rowid) = rowid else {
        return write_projection_batched(db, p, true, fts);
    };
    // Compare every exact facet, including case variants, before reusing it.
    let mut stmt = db.prepare_cached("SELECT kind,value,folded FROM facets WHERE unit_id=?1")?;
    let actual = stmt
        .query_map([&p.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<BTreeSet<_>>>()?;
    let expected = p
        .facets
        .iter()
        .map(|(k, v, f)| (k.to_string(), v.clone(), f.clone()))
        .collect::<BTreeSet<_>>();
    drop(stmt);
    if actual != expected {
        return write_projection_batched(db, p, true, fts);
    }
    let updated=cached_execute(db,"UPDATE unit_projection SET warnings=?1,complete=1 WHERE id=?2 AND revision=?3 AND signature=?4 AND manifest_sha256=?5 AND complete=0",params![serde_json::to_string(&p.warnings)?,p.id,p.revision,p.signature,p.digest])?;
    ensure!(
        updated == 1,
        "pending projection changed during transaction"
    );
    source_coverage::delete(db, &p.id)?;
    source_coverage::insert(db, &p.coverage)?;
    desktop::write(db,p.desktop_payload.as_ref(),&p.id)?;
    public_metadata::write(db, &p.id, p.revision, &p.digest, p.public_payload.as_ref())?;
    p.docs.remove(0);
    fts.add(db, rowid)?;
    insert_prepared_docs(db, &p.id, p.docs, true, fts, None)?;
    Ok(p.warnings)
}
fn project_row(
    db: &Connection,
    m: &UnitManifest,
    root: &Path,
    digest: &str,
    replace: bool,
    full: bool,
    defer_negative: bool,
    reuse: Option<(&ProjectionState, &UnitManifest)>,
    retained_sources: BTreeMap<String, resumable::RetainedSource>,
    import_proof: Option<&sparse::ImportSourceProof<'_>>,
) -> Result<(Vec<String>, negative::Writer)> {
    write_projection(
        db,
        prepare_projection_with_retained(root, m, digest, full, retained_sources, import_proof)?,
        replace,
        defer_negative,
        reuse,
    )
}
struct ProjectionTask {
    id: String,
    old: Option<ProjectionState>,
}
fn micros(elapsed: std::time::Duration) -> u64 {
    elapsed.as_micros().min(u64::MAX as u128) as u64
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct InitialProjectionProfile {
    pub units: usize,
    pub verify_micros: u64,
    pub derived_signature_micros: u64,
    pub doc_prepare_micros: u64,
}
impl InitialProjectionProfile {
    fn add(&mut self, other: &Self) {
        self.units += other.units;
        self.verify_micros += other.verify_micros;
        self.derived_signature_micros += other.derived_signature_micros;
        self.doc_prepare_micros += other.doc_prepare_micros;
    }
}
fn initial_projection_enabled() -> bool {
    std::env::var("LIT_INDEX_INITIAL_PROOF").is_ok_and(|v| v == "1")
}
struct InitialProjectionGuard {
    proof: unit_pack::InitialMetadataGuard,
    root: PathBuf,
    id: String,
    derived: Vec<String>,
}
impl InitialProjectionGuard {
    fn check(&self) -> Result<()> {
        self.proof.check()?;
        let mut actual = Vec::new();
        append_derived_signature(&self.root, &self.id, &mut actual)?;
        ensure!(
            actual == self.derived,
            "derived index identity changed before initial projection"
        );
        Ok(())
    }
}
fn prepare_initial_projection(
    root: &Path,
    id: &str,
    expected_sha: Option<&str>,
    full: bool,
) -> Result<Option<PreparedProjection>> {
    validate_id(id)?;
    let started = std::time::Instant::now();
    let unit = root.join("units").join(id);
    let Some(proof) = unit_pack::try_initial_metadata(&unit, id)? else {
        return Ok(None);
    };
    let verify_micros = micros(started.elapsed());
    if let Some(expected) = expected_sha {
        ensure!(
            proof.digest == expected,
            "metadata batch authoritative head differs"
        );
    }
    let started = std::time::Instant::now();
    let mut derived = Vec::new();
    append_derived_signature(root, id, &mut derived)?;
    let mut values = proof.guard.signature_parts();
    values.extend(derived.iter().cloned());
    let signature = values.join("|");
    let guard = InitialProjectionGuard {
        proof: proof.guard,
        root: root.to_owned(),
        id: id.to_owned(),
        derived,
    };
    let signature_micros = micros(started.elapsed());
    let started = std::time::Instant::now();
    let mut prepared = prepare_projection_with_signature(
        root,
        &proof.manifest,
        &proof.digest,
        full,
        BTreeMap::new(),
        signature,
        Some(guard),
        None,
    )?;
    prepared.initial_profile = InitialProjectionProfile {
        units: 1,
        verify_micros,
        derived_signature_micros: signature_micros,
        doc_prepare_micros: micros(started.elapsed()),
    };
    Ok(Some(prepared))
}

fn prepare_task(root: &Path, task: &ProjectionTask, full: bool) -> Result<PreparedProjection> {
    import_recovery::guard_unit(root,&task.id)?;
    if task.old.is_none() && initial_projection_enabled() {
        if let Some(p)=prepare_initial_projection(root,&task.id,None,full)? {return Ok(p);}
    }
    let (m, digest) = load_current_digest(root, &task.id, task.old.clone())?;
    prepare_projection(root, &m, &digest, full)
}
/// Bounded parallel filesystem/JSON/normalization work, single SQLite writer.
fn prepared_tasks(
    root: &Path,
    tasks: &[ProjectionTask],
    full: bool,
    profile: &mut IndexProfile,
    mut consume: impl FnMut(&ProjectionTask, Result<PreparedProjection>) -> Result<()>,
) -> Result<()> {
    if tasks.is_empty() {
        return Ok(());
    }
    // SQLite FTS appends dominate measured cold work. Keep serial preparation
    // as the measured safer default; opt in only for workloads where filesystem
    // latency or JSON/text preparation benefits from bounded concurrency.
    let requested = std::env::var("LIT_INDEX_PREPARATION_WORKERS")
        .ok()
        .and_then(|n| n.parse::<usize>().ok())
        .unwrap_or(1)
        .clamp(1, 4);
    let workers = if tasks.len() >= 64 {
        std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(1)
            .min(requested)
    } else {
        1
    };
    profile.workers = workers;
    if workers == 1 {
        for task in tasks {
            let start = std::time::Instant::now();
            let result = prepare_task(root, task, full);
            profile.preparation_work_micros += micros(start.elapsed());
            if let Ok(p)=&result{profile.initial_proof.add(&p.initial_profile);}
            let start = std::time::Instant::now();
            consume(task, result)?;
            profile.sqlite_write_micros += micros(start.elapsed());
        }
        return Ok(());
    }
    let cursor = std::sync::atomic::AtomicUsize::new(0);
    std::thread::scope(|scope| {
        let (send, receive) = std::sync::mpsc::sync_channel(workers);
        for _ in 0..workers {
            let send = send.clone();
            let cursor = &cursor;
            scope.spawn(move || loop {
                let i = cursor.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                let Some(task) = tasks.get(i) else {
                    break;
                };
                let start = std::time::Instant::now();
                let result = prepare_task(root, task, full);
                if send.send((i, result, micros(start.elapsed()))).is_err() {
                    break;
                }
            });
        }
        drop(send);
        // On SQL failure drop receiver before joining workers so a bounded queue
        // cannot deadlock. No worker accesses SQLite or mutates source files.
        let result = (|| -> Result<()> {
            for _ in 0..tasks.len() {
                let (i, prepared, elapsed) = receive
                    .recv()
                    .context("index preparation worker stopped unexpectedly")?;
                profile.preparation_work_micros += elapsed;
                if let Ok(p)=&prepared{profile.initial_proof.add(&p.initial_profile);}
                let start = std::time::Instant::now();
                consume(&tasks[i], prepared)?;
                profile.sqlite_write_micros += micros(start.elapsed());
            }
            Ok(())
        })();
        drop(receive);
        result
    })
}
pub(crate) fn refresh(db: &mut Connection, root: &Path, force: bool) -> Result<IndexRefresh> {
    refresh_internal(db, root, force, true, true)
}
pub(crate) fn refresh_memory(db: &mut Connection, root: &Path) -> Result<IndexRefresh> {
    refresh_internal(db, root, true, false, true)
}
fn refresh_internal(
    db: &mut Connection,
    root: &Path,
    force: bool,
    publish: bool,
    full: bool,
) -> Result<IndexRefresh> {
    let overall_start = std::time::Instant::now();
    if publish {
        db.execute("UPDATE index_generation SET dirty=1 WHERE singleton=1", [])?;
    }
    let mut report = IndexRefresh::default();
    let mut states: BTreeMap<String, ProjectionState> = {
        let mut stmt = db.prepare(
            "SELECT id,revision,signature,manifest_sha256,warnings,complete FROM unit_projection",
        )?;
        let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, state_from_row(r, 1)?)))?;
        rows.collect::<rusqlite::Result<BTreeMap<_, _>>>()?
    };
    let scan_start = std::time::Instant::now();
    let mut tasks = Vec::new();
    for ent in fs::read_dir(root.join("units"))? {
        let ent = ent?;
        let ft = ent.file_type()?;
        if !ft.is_dir() || ft.is_symlink() {
            continue;
        }
        let id = ent.file_name().to_string_lossy().to_string();
        report.scanned += 1;
        let old = states.remove(&id);
        if !force && !import_recovery::active_for_id(root,&id).unwrap_or(true) {
            if let Some(old) = &old {
                if (!full || old.complete)
                    && signature(root, &id, old.revision).is_ok_and(|s| s == old.signature)
                {
                    report.reused += 1;
                    report.warnings.extend(old.warnings.clone());
                    continue;
                }
            }
        }
        tasks.push(ProjectionTask { id, old });
    }
    report.profile.scan_micros = micros(scan_start.elapsed());
    let tx = db.transaction()?;
    let public_seal = public_metadata::begin(&tx, force)?;
    if force {
        negative::drop_schema(&tx)?;
        negative::install_schema(&tx)?;
        public_metadata::clear(&tx)?;
        tx.execute_batch("DELETE FROM source_coverage; DELETE FROM search_fts; DELETE FROM search_trigram; DELETE FROM search_docs; DELETE FROM facets; DELETE FROM items; DELETE FROM unit_projection;")?;
    }
    let mut profile = std::mem::take(&mut report.profile);
    let defer_negative = !full && (!tasks.is_empty() || generation(&tx)?.pending > 0);
    let mut fts = FtsWriteBatch::begin(&tx, defer_negative)?;
    let mut relational = NewProjectionBatch::default();
    // Explicit experimental opt-in until same-fixture cold benchmarks justify
    // selecting a new default.
    let batch_new = std::env::var("LIT_INDEX_RELATIONAL_BATCH").is_ok_and(|v| v == "1");
    prepared_tasks(root, &tasks, full, &mut profile, |task, result| {
        let id = &task.id;
        match result {
            Ok(prepared) => {
                let replace = !force && task.old.is_some();
                if batch_new && !replace {
                    report
                        .warnings
                        .extend(relational.push(&tx, prepared, &mut fts)?);
                } else {
                    relational.flush(&tx, &mut fts)?;
                    report
                        .warnings
                        .extend(write_projection_batched(&tx, prepared, replace, &mut fts)?);
                }
                report.reindexed += 1;
            }
            Err(e) => {
                if !force && task.old.is_some() {
                    delete_projection(&tx, id)?;
                }
                let warning = format!("{id}: {e:#}");
                report.warnings.push(warning.clone());
                if let Some(old) = &task.old {
                    cached_execute(&tx,"INSERT INTO unit_projection(id,revision,signature,manifest_sha256,warnings,complete) VALUES (?1,?2,'',?3,?4,1)",params![id,old.revision,old.manifest_sha256,serde_json::to_string(&vec![warning])?])?;
                }
            }
        }
        Ok(())
    })?;
    let fts_start = std::time::Instant::now();
    relational.flush(&tx, &mut fts)?;
    fts.flush(&tx)?;
    profile.sqlite_write_micros += micros(fts_start.elapsed());
    profile.fts_write_micros = fts.write_micros;
    profile.relational_batch_units = relational.written;
    report.profile = profile;
    for id in states.keys() {
        if !force {
            delete_projection(&tx, id)?;
        }
        report.removed += 1;
    }
    let gen = Uuid::new_v4().to_string();
    let count: usize = tx.query_row("SELECT count(*) FROM unit_projection", [], |r| r.get(0))?;
    report.pending = tx.query_row(
        "SELECT count(*) FROM unit_projection WHERE complete=0",
        [],
        |r| r.get(0),
    )?;
    let negative_start = std::time::Instant::now();
    fts.negative.finish(&tx, &gen, report.pending)?;
    report.profile.sqlite_write_micros += micros(negative_start.elapsed());
    tx.execute("UPDATE index_generation SET generation=?1,dirty=0,unit_count=?2,pending=?3,last_scrub=?4,warnings=?5 WHERE singleton=1",params![gen,count,report.pending,now_secs(),serde_json::to_string(&report.warnings)?])?;
    report.warnings.sort();
    let commit_start = std::time::Instant::now();
    public_metadata::finish(&tx, public_seal)?;
    tx.commit()?;
    if publish {
        publish_marker(root, &gen)?;
        let _ = public_metadata::ensure_ready(db, root);
    }
    report.profile.commit_micros = micros(commit_start.elapsed());
    report.profile.elapsed_micros = micros(overall_start.elapsed());
    Ok(report)
}
/// An explicitly retried already-published unit must have a current exact
/// projection after reconciliation, without replaying its later edits.
pub(crate) fn verify_retried_metadata_projection(
    db: &Connection,
    root: &Path,
    id: &str,
) -> Result<()> {
    let g = generation(db)?;
    ensure!(!g.dirty, "metadata retry index remains dirty");
    let state = projection_state(db, id)?.context("metadata retry projection absent")?;
    let (m, sha) = load_current_digest(root, id, None)?;
    ensure!(
        state.revision == m.revision && state.manifest_sha256 == sha && !state.signature.is_empty(),
        "metadata retry current projection differs"
    );
    ensure!(
        state
            .warnings
            .iter()
            .all(|w| is_verified_derived_epub_warning(w)
                || source_coverage::is_verified_derived_warning(w)),
        "metadata retry authority requires independent recovery"
    );
    Ok(())
}

/// One durable projection transaction for an already published bounded
/// metadata-only batch. Never replaces an existing projection or revision.
pub(crate) fn project_new_metadata_batch(
    db: &Connection,
    root: &Path,
    expected: &[(String, String)],
    checkpoint: &mut impl FnMut(&str) -> Result<()>,
    profile: &mut crate::metadata_ingest::MetadataBatchProfile,
) -> Result<Vec<String>> {
    ensure!(
        (1..=crate::METADATA_BATCH_MAX_ITEMS).contains(&expected.len()),
        "metadata projection batch limit"
    );
    let sql_start = std::time::Instant::now();
    let tx = db.unchecked_transaction()?;
    let previous = generation(&tx)?;
    ensure!(previous.dirty, "missing durable metadata batch intent");
    let seal = public_metadata::begin(&tx, false)?;
    let mut fts = FtsWriteBatch::begin(&tx, previous.pending > 0)?;
    let mut relational = NewProjectionBatch::default();
    let batch_new = std::env::var("LIT_INDEX_RELATIONAL_BATCH").is_ok_and(|v| v == "1");
    let mut warnings = previous.warnings;
    let mut seen = BTreeSet::new();
    profile.projection_sql_micros += micros(sql_start.elapsed());
    for (id, expected_sha) in expected {
        import_recovery::guard_unit(root,id)?;
        let prepare_start = std::time::Instant::now();
        ensure!(seen.insert(id), "duplicate new metadata projection ID");
        ensure!(
            projection_state(&tx, id)?.is_none(),
            "metadata batch projection already exists"
        );
        let initial = if initial_projection_enabled() { prepare_initial_projection(root,id,Some(expected_sha),true)? } else {None};
        let prepared = if let Some(p)=initial { p } else {
        validate_id(id)?;
        let unit = root.join("units").join(id);
        // Verify the actually renamed bytes, not the staging memory or
        // stat-cache hint. A metadata batch has at most one initial frame
        // and ≤8MiB aggregate manifest bytes.
        let mut budget = unit_pack::PackReadBudget {
            bytes: 64 * 1024 * 1024,
            frames: 3,
        };
        let proof = unit_pack::verify_fresh_bounded(&unit, &mut budget)?;
        proof.require_exact_first_metadata()?;
        let h: UnitHeader = serde_json::from_slice(&proof.read("unit.json", &mut budget)?)?;
        ensure!(
            h.id == *id && h.format == UNIT_FORMAT_MAGIC && h.format_version == FORMAT_VERSION,
            "metadata batch header differs"
        );
        let raw = proof.read(&revision_path(1), &mut budget)?;
        let digest = hex::encode(Sha256::digest(&raw));
        let m: UnitManifest = serde_json::from_slice(&raw)?;
        validate_manifest(&m)?;
        ensure!(m.id == *id, "metadata batch manifest ID differs");
        let pack_sig = proof.cache_signature_hint()?;
        ensure!(
            m.revision == 1
                && !m.deleted
                && m.attachments.is_empty()
                && m.notes.is_empty()
                && m.annotations.is_empty()
                && m.deltas.is_empty()
                && m.merge_branches.is_empty()
                && m.ocr_corrections.is_empty()
                && &digest == expected_sha,
            "metadata batch authoritative head differs"
        );
        let prepared = prepare_projection(root, &m, &digest, true)?;
        ensure!(
            prepared.signature.starts_with(&format!(
                "{}|{}|",
                stat_identity(&unit, true)?,
                pack_sig
            )) && proof.revision()? == 1,
            "metadata batch physical identity changed during projection"
        );
        prepared
        };
        profile.initial_proof.add(&prepared.initial_profile);
        profile.projection_prepare_micros += micros(prepare_start.elapsed());
        let write_start = std::time::Instant::now();
        if batch_new {
            warnings.extend(relational.push(&tx, prepared, &mut fts)?);
        } else {
            warnings.extend(write_projection_batched(&tx, prepared, false, &mut fts)?);
        }
        profile.projection_sql_micros += micros(write_start.elapsed());
    }
    let flush_start = std::time::Instant::now();
    relational.flush(&tx, &mut fts)?;
    fts.flush(&tx)?;
    profile.projection_sql_micros += micros(flush_start.elapsed());
    profile.fts_write_micros = fts.write_micros;
    let commit_start = std::time::Instant::now();
    let gen = Uuid::new_v4().to_string();
    fts.negative.finish(&tx, &gen, previous.pending)?;
    let count = previous
        .unit_count
        .checked_add(expected.len())
        .context("metadata index unit count overflow")?;
    warnings.sort();
    tx.execute("UPDATE index_generation SET generation=?1,dirty=0,unit_count=?2,pending=?3,warnings=?4 WHERE singleton=1",params![gen,count,previous.pending,serde_json::to_string(&warnings)?])?;
    public_metadata::finish(&tx, seal)?;
    tx.commit()?;
    profile.seal_commit_micros = micros(commit_start.elapsed());
    checkpoint("sqlite_commit")?;
    let marker_start = std::time::Instant::now();
    publish_marker(root, &gen)?;
    profile.index_marker_micros = micros(marker_start.elapsed());
    checkpoint("index_marker")?;
    Ok(warnings)
}

pub(crate) fn project(db: &Connection, m: &UnitManifest, root: &Path) -> Result<Vec<String>> {
    project_inner(db,m,root,None,false)
}
/// A changed annotation should not rewrite identical PDF page postings. The
/// prior generation, source digest, row contents and FTS closure are still
/// checked; uncertain, pending or incomplete projections take the full route.
pub(crate) fn project_annotation(db: &Connection, m: &UnitManifest, root: &Path) -> Result<Vec<String>> {
    project_inner(db,m,root,None,true)
}
pub(crate) fn project_import(db: &Connection, m: &UnitManifest, root: &Path, proof: &sparse::ImportSourceProof<'_>) -> Result<Vec<String>> {
    project_inner(db,m,root,Some(proof),false)
}
fn project_inner(db: &Connection, m: &UnitManifest, root: &Path, import_proof:Option<&sparse::ImportSourceProof<'_>>, annotation_edit: bool) -> Result<Vec<String>> {
    import_recovery::guard_unit(root,&m.id)?;
    let tx = db.unchecked_transaction()?;
    let public_seal = public_metadata::begin(&tx, false)?;
    let previous = generation(&tx)?;
    ensure!(previous.dirty, "missing durable source mutation intent");
    let old = projection_state(&tx, &m.id)?;
    let (disk, digest) = read_revision_with_hash(&root.join("units").join(&m.id), m.revision)?;
    if &disk != m {
        // serde_json's default float parser may round a just-serialized f64
        // by one ulp (real PDF geometry uses such values). The authoritative
        // exact bytes, not a lossy parsed/in-memory float comparison, prove
        // this native publication. Imported raw manifests normally take the
        // equality path; never canonicalize or rewrite their original bytes.
        let expected = unit_pack::serialize_manifest(m)?;
        ensure!(
            hex::encode(Sha256::digest(&expected)) == digest,
            "manifest changed before projection"
        );
    }
    pdf_index::prune_obsolete(root, &disk)?;
    let pending = previous
        .pending
        .saturating_sub(usize::from(old.as_ref().is_some_and(|o| !o.complete)));
    let prior = old
        .as_ref()
        .and_then(|old| prior_reuse_manifest(root, &disk, old, &previous, annotation_edit));
    let reuse = old.as_ref().zip(prior.as_ref());
    let retained_sources = resumable::plan_rebind(&tx, root, &disk, old.as_ref(), &previous)?;
    let (warnings, negative) = project_row(
        &tx,
        &disk,
        root,
        &digest,
        old.is_some(),
        true,
        pending > 0,
        reuse,
        retained_sources,
        import_proof.filter(|_|old.is_none()),
    )?;
    let gen = Uuid::new_v4().to_string();
    negative.finish(&tx, &gen, pending)?;
    let mut accumulated = previous.warnings;
    let prefix = format!("{} ", m.id);
    let prefix2 = format!("{}:", m.id);
    accumulated.retain(|w| !w.starts_with(&prefix) && !w.starts_with(&prefix2));
    accumulated.extend(warnings.clone());
    tx.execute("UPDATE index_generation SET generation=?1,dirty=0,unit_count=?2,pending=?3,warnings=?4 WHERE singleton=1",params![gen,previous.unit_count+usize::from(old.is_none()),pending,serde_json::to_string(&accumulated)?])?;
    public_metadata::finish(&tx, public_seal)?;
    tx.commit()?;
    publish_marker(root, &gen)?;
    Ok(accumulated)
}
fn complete_step(db: &mut Connection, root: &Path, limit: usize) -> Result<IndexStatus> {
    ensure!(
        limit > 0 && limit <= 1000,
        "index completion batch must be 1..1000"
    );
    // Reconcile dirty/marker state before processing pending units.
    open_refresh(db, root, true)?;
    if generation(db)?.pending == 0 {
        return status(db);
    }
    db.execute("UPDATE index_generation SET dirty=1 WHERE singleton=1", [])?;
    let tx = db.transaction()?;
    let public_seal = public_metadata::begin(&tx, false)?;
    let mut g = generation(&tx)?;
    let ids = {
        let mut stmt =
            tx.prepare("SELECT id FROM unit_projection WHERE complete=0 ORDER BY id LIMIT ?1")?;
        let rows = stmt.query_map([limit], |r| r.get::<_, String>(0))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    let tasks = ids
        .into_iter()
        .map(|id| {
            let old = projection_state(&tx, &id)?
                .ok_or_else(|| anyhow!("missing pending index state"))?;
            Ok(ProjectionTask { id, old: Some(old) })
        })
        .collect::<Result<Vec<_>>>()?;
    let mut profile = IndexProfile::default();
    let mut fts = FtsWriteBatch::begin(&tx, g.pending > tasks.len())?;
    prepared_tasks(root, &tasks, true, &mut profile, |task, result| {
        let id = &task.id;
        let old = task
            .old
            .as_ref()
            .ok_or_else(|| anyhow!("missing pending projection state"))?;
        let prefix = format!("{id} ");
        let prefix2 = format!("{id}:");
        g.warnings
            .retain(|w| !w.starts_with(&prefix) && !w.starts_with(&prefix2));
        match result {
            Ok(prepared) => g
                .warnings
                .extend(complete_prepared_projection(&tx, prepared, old, &mut fts)?),
            Err(e) => {
                delete_projection(&tx, id)?;
                let warning = format!("{id}: {e:#}");
                g.warnings.push(warning.clone());
                cached_execute(&tx,"INSERT INTO unit_projection(id,revision,signature,manifest_sha256,warnings,complete) VALUES (?1,?2,'',?3,?4,1)",params![id,old.revision,old.manifest_sha256,serde_json::to_string(&vec![warning])?])?;
            }
        }
        g.pending = g.pending.saturating_sub(1);
        Ok(())
    })?;
    fts.flush(&tx)?;
    g.warnings.sort();
    let gen = Uuid::new_v4().to_string();
    fts.negative.finish(&tx, &gen, g.pending)?;
    tx.execute("UPDATE index_generation SET generation=?1,dirty=0,pending=?2,warnings=?3 WHERE singleton=1",params![gen,g.pending,serde_json::to_string(&g.warnings)?])?;
    public_metadata::finish(&tx, public_seal)?;
    tx.commit()?;
    publish_marker(root, &gen)?;
    status(db)
}
pub(crate) fn verify_index(db: &Connection) -> Result<()> {
    let mut stmt = db.prepare("PRAGMA quick_check")?;
    let errors = stmt
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(
        errors == ["ok"],
        "SQLite integrity problems: {}",
        errors.join("; ")
    );
    db.execute(
        "INSERT INTO search_fts(search_fts) VALUES('integrity-check')",
        [],
    )?;
    db.execute(
        "INSERT INTO search_trigram(search_trigram) VALUES('integrity-check')",
        [],
    )?;
    let missing:i64=db.query_row("SELECT count(*) FROM search_docs d JOIN unit_projection p ON p.id=d.unit_id AND p.complete=1 WHERE NOT EXISTS(SELECT 1 FROM search_fts f WHERE f.rowid=d.rowid)",[],|r|r.get(0))?;
    let excess:i64=db.query_row("SELECT count(*) FROM search_fts f WHERE NOT EXISTS(SELECT 1 FROM search_docs d WHERE d.rowid=f.rowid)",[],|r|r.get(0))?;
    let trig_missing:i64=db.query_row("SELECT count(*) FROM search_docs d JOIN unit_projection p ON p.id=d.unit_id AND p.complete=1 WHERE NOT EXISTS(SELECT 1 FROM search_trigram f WHERE f.rowid=d.rowid)",[],|r|r.get(0))?;
    let trig_excess:i64=db.query_row("SELECT count(*) FROM search_trigram f WHERE NOT EXISTS(SELECT 1 FROM search_docs d WHERE d.rowid=f.rowid)",[],|r|r.get(0))?;
    ensure!(
        missing == 0 && excess == 0 && trig_missing == 0 && trig_excess == 0,
        "FTS/source row mismatch"
    );
    source_coverage::verify(db)?;
    resumable::verify(db)?;
    semantic_resumable::verify(db)?;
    negative::verify(db)?;
    Ok(())
}

fn query_terms(text: &str) -> Result<Vec<String>> {
    ensure!(text.len() <= MAX_QUERY_BYTES, "query too long");
    let terms = text
        .split_whitespace()
        .map(ToOwned::to_owned)
        .collect::<Vec<_>>();
    ensure!(terms.len() <= 32, "too many search terms");
    Ok(terms)
}
fn contains_cjk(text: &str) -> bool {
    text.chars().any(
        |c| matches!(c as u32,0x2e80..=0x9fff|0xac00..=0xd7af|0xf900..=0xfaff|0x20000..=0x2ffff),
    )
}
fn fts_match(terms: &[String]) -> String {
    // Every term quoted, including any operator-like punctuation. No user expression reaches MATCH.
    terms
        .iter()
        .map(|t| format!("\"{}\"", t.replace('"', "\"\"")))
        .collect::<Vec<_>>()
        .join(" AND ")
}
fn facets_clause(query: &SearchQuery, sql: &mut String, params: &mut Vec<SqlValue>) -> Result<()> {
    let count = query.tags.len() + query.collections.len() + query.creators.len();
    ensure!(count <= 64, "too many facet filters");
    for (kind, values) in [
        ("tag", &query.tags),
        ("collection", &query.collections),
        ("creator", &query.creators),
    ] {
        for value in values {
            let f = fold(value);
            ensure!(!f.is_empty() && f.len() <= 1024, "invalid facet filter");
            sql.push_str(" AND EXISTS (SELECT 1 FROM facets x WHERE x.unit_id=i.id AND x.kind=? AND x.folded=?)");
            params.push(SqlValue::Text(kind.into()));
            params.push(SqlValue::Text(f));
        }
    }
    if !query.kinds.is_empty() {
        let kinds = query.kinds.iter().copied().collect::<BTreeSet<_>>();
        sql.push_str(" AND d.kind IN (");
        sql.push_str(&vec!["?"; kinds.len()].join(","));
        sql.push(')');
        params.extend(kinds.iter().map(|k| SqlValue::Text(k.as_str().into())));
    } else if query.text.trim().is_empty() {
        sql.push_str(" AND d.kind='metadata'");
    }
    Ok(())
}
/// Exact integration prefilter. Scope is applied before any backend
/// existence probe or resumed-source grouping, so private matches cannot
/// choose a different mode for the permitted result stream.
pub(super) struct QueryScope {
    approved: Option<String>,
    live_keys: Option<String>,
}
impl QueryScope {
    fn new(approved: Option<&[String]>, live: Option<&[String]>) -> Result<Self> {
        if let Some(ids) = approved {
            for id in ids {
                validate_id(id)?;
            }
        }
        let approved = approved.map(serde_json::to_string).transpose()?;
        let live_keys = live.map(serde_json::to_string).transpose()?;
        ensure!(
            approved.as_ref().is_none_or(|s| s.len() <= 8 * 1024 * 1024)
                && live_keys
                    .as_ref()
                    .is_none_or(|s| s.len() <= 8 * 1024 * 1024),
            "source scope exceeds query budget"
        );
        Ok(Self {
            approved,
            live_keys,
        })
    }
    pub(super) fn clause(&self, sql: &mut String, args: &mut Vec<SqlValue>) {
        if let Some(ids) = &self.approved {
            sql.push_str(" AND i.id IN (SELECT value FROM json_each(?))");
            args.push(SqlValue::Text(ids.clone()));
        }
        if let Some(keys) = &self.live_keys {
            sql.push_str(" AND EXISTS(SELECT 1 FROM public_metadata_membership cm WHERE cm.unit_id=i.id AND cm.raw_key IN (SELECT value FROM json_each(?)))");
            args.push(SqlValue::Text(keys.clone()));
        }
    }
}
fn search_rows(
    db: &Connection,
    query: &SearchQuery,
    terms: &[String],
    fts_table: Option<&'static str>,
    limit: Option<usize>,
    summaries: bool,
    after: Option<&ListCursor>,
) -> Result<Vec<RawHit>> {
    search_rows_scoped(db, query, terms, fts_table, limit, summaries, after, None)
}
// All row retrieval and global backend-existence probes use the same
// joins, literal/FTS predicates, resumed-source exclusion and exact scope.
fn search_match_clause(
    query: &SearchQuery,
    terms: &[String],
    fts_table: Option<&'static str>,
    after: Option<&ListCursor>,
    scope: Option<&QueryScope>,
) -> Result<(String, Vec<SqlValue>)> {
    let mut values = Vec::<SqlValue>::new();
    let mut sql = " FROM items i JOIN search_docs d ON d.unit_id=i.id".to_string();
    if let Some(table) = fts_table {
        sql.push_str(&format!(
            " JOIN {table} ON {table}.rowid=d.rowid WHERE {table} MATCH ?"
        ));
        values.push(SqlValue::Text(fts_match(terms)));
    } else {
        sql.push_str(" WHERE 1=1");
    }
    document_match_predicates(&mut sql, &mut values, terms, fts_table.is_none());
    facets_clause(query, &mut sql, &mut values)?;
    if let Some(scope) = scope {
        scope.clause(&mut sql, &mut values);
    }
    if let Some(after) = after {
        validate_id(&after.id)?;
        sql.push_str(" AND (i.title COLLATE NOCASE,i.id) > (?,?)");
        values.push(SqlValue::Text(after.title.clone()));
        values.push(SqlValue::Text(after.id.clone()));
    }
    Ok((sql, values))
}

/// Keep the literal document and resumed-source predicates identical for
/// the ordinary join and the bounded local summary optimization.
fn document_match_predicates(
    sql: &mut String,
    values: &mut Vec<SqlValue>,
    terms: &[String],
    literal: bool,
) {
    if literal {
        for term in terms {
            sql.push_str(" AND instr(d.folded, ?) > 0");
            values.push(SqlValue::Text(term.to_lowercase()));
        }
    }
    if !terms.is_empty() {
        sql.push_str(" AND NOT (d.kind='text_segment' AND EXISTS(SELECT 1 FROM plaintext_resumed p WHERE p.unit_id=d.unit_id AND p.attachment_id=d.attachment_id))");
    }
}

fn search_rows_exist(
    db: &Connection,
    query: &SearchQuery,
    terms: &[String],
    fts_table: &'static str,
    scope: Option<&QueryScope>,
) -> Result<bool> {
    let (clause, values) = search_match_clause(query, terms, Some(fts_table), None, scope)?;
    // Mode selection is global, never limited to the remaining title range.
    // EXISTS avoids ordering/de-duplicating an entire broad matching set
    // just to discover whether at least one eligible document exists.
    let sql = format!("SELECT EXISTS(SELECT 1{clause} LIMIT 1)");
    Ok(db.query_row(&sql, params_from_iter(values), |r| r.get(0))?)
}

fn search_rows_scoped(
    db: &Connection,
    query: &SearchQuery,
    terms: &[String],
    fts_table: Option<&'static str>,
    limit: Option<usize>,
    summaries: bool,
    after: Option<&ListCursor>,
    scope: Option<&QueryScope>,
) -> Result<Vec<RawHit>> {
    let (clause, mut values) = search_match_clause(query, terms, fts_table, after, scope)?;
    let mut sql = if summaries {
        "SELECT DISTINCT i.id,i.title,i.revision,'metadata',i.id,NULL,NULL,'',NULL,NULL".to_string()
    } else {
        "SELECT i.id,i.title,i.revision,d.kind,d.source_id,d.attachment_id,d.page,d.body,d.anchor,d.timestamp_ms".to_string()
    };
    sql.push_str(&clause);
    if let Some(table) = fts_table.filter(|_| !summaries) {
        sql.push_str(&format!(
            " ORDER BY bm25({table}), i.title COLLATE NOCASE,i.id,d.kind,d.source_id"
        ));
    } else if summaries {
        sql.push_str(" ORDER BY i.title COLLATE NOCASE,i.id");
    } else {
        sql.push_str(" ORDER BY i.title COLLATE NOCASE,i.id,d.kind,d.source_id");
    }
    if let Some(limit) = limit {
        sql.push_str(" LIMIT ?");
        values.push(SqlValue::Integer(limit as i64));
    }
    let mut stmt = db.prepare_cached(&sql)?;
    let rows = stmt.query_map(params_from_iter(values), read_raw_hit)?;
    Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
}
fn read_raw_hit(r: &rusqlite::Row<'_>) -> rusqlite::Result<RawHit> {
    Ok(RawHit {
        id: r.get(0)?,
        title: r.get(1)?,
        revision: r.get(2)?,
        kind: r.get(3)?,
        source_id: r.get(4)?,
        attachment_id: r.get(5)?,
        page: r.get(6)?,
        body: r.get(7)?,
        anchor: r.get(8)?,
        timestamp_ms: r.get(9)?,
        exact_offset: None,
    })
}
struct RawHit {
    id: String,
    title: String,
    revision: u64,
    kind: String,
    source_id: String,
    attachment_id: Option<String>,
    page: Option<u32>,
    body: String,
    anchor: Option<String>,
    timestamp_ms: Option<u64>,
    exact_offset: Option<usize>,
}
/// Exact cursor-bounded prefix of the global title order. The budget CTE
/// either certifies the whole selected prefix or rejects it, never a subset.
fn literal_prefix_ctes(
    after: Option<&ListCursor>,
    cap: usize,
    document_cap: usize,
    source_bytes_cap: Option<usize>,
) -> Result<(String, Vec<SqlValue>)> {
    let mut sql = "WITH prefix AS MATERIALIZED (SELECT id,title,revision FROM items INDEXED BY items_title_order".to_string();
    let mut values = Vec::new();
    if let Some(after) = after {
        validate_id(&after.id)?;
        sql.push_str(" WHERE (title COLLATE NOCASE,id) > (?,?)");
        values.extend([
            SqlValue::Text(after.title.clone()),
            SqlValue::Text(after.id.clone()),
        ]);
    }
    // Bound the prefix's total candidate documents independently of how
    // many long PDF/text sources each unit contains. The count stops at
    // document_cap+1. For source-hit work, additionally bound the input
    // text bytes. Bundled SQLite supports octet_length(column) from record
    // metadata without reading long TEXT overflow pages into a buffer.
    // Neither budget is a filter: over-budget declines the optimization.
    // The calling query CROSS JOINs budget first to gate predicate scans.
    sql.push_str(" ORDER BY title COLLATE NOCASE,id LIMIT ?)");
    values.push(SqlValue::Integer(cap as i64));
    if let Some(bytes_cap) = source_bytes_cap {
        sql.push_str(", budget(ok) AS MATERIALIZED (SELECT count(*)<=? AND coalesce(sum(text_bytes),0)<=? FROM (SELECT octet_length(d.body)+octet_length(d.folded) AS text_bytes FROM prefix p CROSS JOIN search_docs d INDEXED BY search_docs_unit ON d.unit_id=p.id LIMIT ?))");
        values.extend([
            SqlValue::Integer(document_cap as i64),
            SqlValue::Integer(bytes_cap as i64),
            SqlValue::Integer((document_cap + 1) as i64),
        ]);
    } else {
        // The summary probe only needs an index-only document-count budget.
        sql.push_str(", budget(ok) AS MATERIALIZED (SELECT count(*)<=? FROM (SELECT 1 FROM prefix p CROSS JOIN search_docs d INDEXED BY search_docs_unit ON d.unit_id=p.id LIMIT ?))");
        values.extend([
            SqlValue::Integer(document_cap as i64),
            SqlValue::Integer((document_cap + 1) as i64),
        ]);
    }
    Ok((sql, values))
}

/// An exact prefix of the global title order, materialized before any
/// document predicates. The EXISTS stops on the first qualifying document
/// per candidate unit. Filling all requested output slots proves that no
/// later item could precede them; otherwise discard the probe and perform
/// the established whole-library query. No FTS mode, scope, facet, ranking,
/// negative proof or resumed-source merge is changed.
fn literal_summary_prefix_query(
    terms: &[String],
    after: Option<&ListCursor>,
    limit: usize,
    cap: usize,
    document_cap: usize,
) -> Result<(String, Vec<SqlValue>)> {
    let (mut sql, mut values) = literal_prefix_ctes(after, cap, document_cap, None)?;
    sql.push_str(" SELECT i.id,i.title,i.revision,'metadata',i.id,NULL,NULL,'',NULL,NULL FROM budget CROSS JOIN prefix i WHERE budget.ok AND EXISTS(SELECT 1 FROM search_docs d WHERE d.unit_id=i.id");
    document_match_predicates(&mut sql, &mut values, terms, true);
    sql.push_str(") ORDER BY i.title COLLATE NOCASE,i.id LIMIT ?");
    values.push(SqlValue::Integer(limit as i64));
    Ok((sql, values))
}

fn literal_summary_prefix(
    db: &Connection,
    terms: &[String],
    after: Option<&ListCursor>,
    limit: usize,
) -> Result<Option<Vec<RawHit>>> {
    // A rare term must not trigger an unbounded preliminary library scan.
    // Bound both candidate units and document-count work. Individual
    // document body lengths can still vary; this is not a time deadline.
    let cap = limit.saturating_mul(4).clamp(64, 1024);
    let document_cap = cap.saturating_mul(16).clamp(512, 8192);
    let (sql, values) = literal_summary_prefix_query(terms, after, limit, cap, document_cap)?;
    let mut stmt = db.prepare_cached(&sql)?;
    let rows = stmt
        .query_map(params_from_iter(values), |r| {
            let id: String = r.get(0)?;
            Ok(RawHit {
                source_id: id.clone(),
                id,
                title: r.get(1)?,
                revision: r.get(2)?,
                kind: "metadata".into(),
                attachment_id: None,
                page: None,
                body: String::new(),
                anchor: None,
                timestamp_ms: None,
                exact_offset: None,
            })
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((rows.len() == limit).then_some(rows))
}

/// Maximum aggregate text bytes in the opportunistic detail prefix,
/// counting both stored body and folded text. A single huge source can
/// decline this route; the established literal query remains authoritative.
const LITERAL_SOURCE_PREFIX_BYTES: usize = 32 * 1024 * 1024;

/// A complete prefix of the existing *literal* source-hit order:
/// (title COLLATE NOCASE, id, kind, source_id). The selected CTE sorts
/// identity keys/rowids only, then fetches bodies, anchors and timestamps
/// for the bounded returned hits. The same read snapshot covers both CTEs.
/// Unlike FTS ranking, literal ordering puts all documents of an earlier
/// unit before any document of a later unit. A filled prefix therefore
/// proves the first N hits exactly, including multiple hits per item.
/// No partially filled result is returned.
fn literal_source_prefix_query(
    terms: &[String],
    after: Option<&ListCursor>,
    limit: usize,
    cap: usize,
    document_cap: usize,
    source_bytes_cap: usize,
) -> Result<(String, Vec<SqlValue>)> {
    let (mut sql, mut values) =
        literal_prefix_ctes(after, cap, document_cap, Some(source_bytes_cap))?;
    sql.push_str(", selected AS MATERIALIZED (SELECT i.id,i.title,i.revision,d.kind,d.source_id,d.rowid AS doc_rowid FROM budget CROSS JOIN prefix i CROSS JOIN search_docs d INDEXED BY search_docs_unit ON d.unit_id=i.id WHERE budget.ok");
    document_match_predicates(&mut sql, &mut values, terms, true);
    sql.push_str(" ORDER BY i.title COLLATE NOCASE,i.id,d.kind,d.source_id LIMIT ?) SELECT s.id,s.title,s.revision,d.kind,d.source_id,d.attachment_id,d.page,d.body,d.anchor,d.timestamp_ms FROM selected s CROSS JOIN search_docs d ON d.rowid=s.doc_rowid ORDER BY s.title COLLATE NOCASE,s.id,s.kind,s.source_id");
    values.push(SqlValue::Integer(limit as i64));
    Ok((sql, values))
}

fn literal_source_prefix(
    db: &Connection,
    terms: &[String],
    after: Option<&ListCursor>,
    limit: usize,
) -> Result<Option<Vec<RawHit>>> {
    let cap = limit.saturating_mul(4).clamp(64, 1024);
    let document_cap = cap.saturating_mul(16).clamp(512, 8192);
    let (sql, values) = literal_source_prefix_query(
        terms,
        after,
        limit,
        cap,
        document_cap,
        LITERAL_SOURCE_PREFIX_BYTES,
    )?;
    let mut stmt = db.prepare_cached(&sql)?;
    let rows = stmt
        .query_map(params_from_iter(values), read_raw_hit)?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    Ok((rows.len() == limit).then_some(rows))
}

fn unfiltered_local_literal(query: &SearchQuery, terms: &[String], g: &Generation) -> bool {
    g.unit_count >= 4096
        && !terms.is_empty()
        // An explicit whitespace-only phrase has a nonempty terms vector
        // but the existing facets clause still restricts it to metadata.
        // Preserve that special route instead of scanning all source kinds.
        && !query.text.trim().is_empty()
        && query.kinds.is_empty()
        && query.tags.is_empty()
        && query.collections.is_empty()
        && query.creators.is_empty()
}

fn local_literal_summary_prefix_eligible(
    query: &SearchQuery,
    terms: &[String],
    limit: Option<usize>,
    summaries: bool,
    g: &Generation,
) -> bool {
    summaries
        && limit.is_some_and(|n| (8..=256).contains(&n))
        && unfiltered_local_literal(query, terms, g)
}

fn local_literal_source_prefix_eligible(
    query: &SearchQuery,
    terms: &[String],
    limit: Option<usize>,
    summaries: bool,
    g: &Generation,
) -> bool {
    !summaries
        && limit.is_some_and(|n| (8..=MAX_SEARCH_LIMIT).contains(&n))
        && !g.dirty
        && g.pending == 0
        && unfiltered_local_literal(query, terms, g)
}

/// SQLite can already choose a cheap ordered item traversal when ANALYZE
/// statistics describe the underlying tables. Avoid adding a bounded
/// preliminary scan in that case. This is a conservative planner hint,
/// not an EXPLAIN-text heuristic, schema mutation, or result predicate.
/// Normal litshop-derived databases currently do not run ANALYZE.
fn prefer_unanalyzed_literal_source_prefix(db: &Connection) -> Result<bool> {
    let has_stats: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name='sqlite_stat1')",
        [],
        |r| r.get(0),
    )?;
    if !has_stats {
        return Ok(true);
    }
    let relevant: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_stat1 WHERE tbl IN ('items','search_docs'))",
        [],
        |r| r.get(0),
    )?;
    Ok(!relevant)
}

// A negative proof is used only when the original mode selection chooses
// literal fallback. Preserve the original facets/cursor validation even when
// the proven result is empty.
fn literal_rows(
    db: &Connection,
    query: &SearchQuery,
    terms: &[String],
    limit: Option<usize>,
    summaries: bool,
    after: Option<&ListCursor>,
    g: &Generation,
) -> Result<Vec<RawHit>> {
    if negative::proves_absent(db, g, terms) {
        facets_clause(query, &mut String::new(), &mut Vec::new())?;
        if let Some(cursor) = after {
            validate_id(&cursor.id)?;
        }
        return Ok(vec![]);
    }
    if let Some(page_limit) = limit {
        let prefix = if local_literal_summary_prefix_eligible(query, terms, limit, summaries, g) {
            literal_summary_prefix(db, terms, after, page_limit)?
        } else if local_literal_source_prefix_eligible(query, terms, limit, summaries, g)
            && prefer_unanalyzed_literal_source_prefix(db)?
        {
            literal_source_prefix(db, terms, after, page_limit)?
        } else {
            None
        };
        if let Some(rows) = prefix {
            return Ok(rows);
        }
    }
    search_rows(db, query, terms, None, limit, summaries, after)
}
fn with_search_snapshot<T>(
    db: &Connection,
    read: impl FnOnce(&Connection) -> Result<T>,
) -> Result<T> {
    if !db.is_autocommit() {
        return read(db);
    }
    let tx = db.unchecked_transaction()?;
    let result = read(&tx)?;
    tx.commit()?;
    Ok(result)
}
fn choose_rows(
    db: &Connection,
    query: &SearchQuery,
    limit: Option<usize>,
    summaries: bool,
) -> Result<Vec<RawHit>> {
    with_search_snapshot(db, |snapshot| {
        resumable::merge_search(snapshot, query, limit, summaries, None, || {
            choose_rows_snapshot(snapshot, query, limit, summaries)
        })
    })
}
fn choose_rows_snapshot(
    db: &Connection,
    query: &SearchQuery,
    limit: Option<usize>,
    summaries: bool,
) -> Result<Vec<RawHit>> {
    let terms = query_terms(&query.text)?;
    if terms.is_empty() {
        return search_rows(db, query, &terms, None, limit, summaries, None);
    }
    let g = generation(db)?;
    if g.pending > 0 {
        return search_rows(db, query, &terms, None, limit, summaries, None);
    }
    let trigram = terms.iter().all(|s| s.chars().count() >= 3);
    let ordinary = !contains_cjk(&query.text) && query.text.chars().any(char::is_alphanumeric);
    if ordinary {
        let rows = search_rows(
            db,
            query,
            &terms,
            Some("search_fts"),
            limit,
            summaries,
            None,
        )?;
        if !rows.is_empty() {
            return Ok(rows);
        }
    }
    // Trigram provides indexed CJK/partial-token matches (3+ code points). Short
    // CJK terms still need a literal substring scan, with bound parameters only.
    if trigram {
        let rows = search_rows(
            db,
            query,
            &terms,
            Some("search_trigram"),
            limit,
            summaries,
            None,
        )?;
        if !rows.is_empty() {
            return Ok(rows);
        }
    }
    literal_rows(db, query, &terms, limit, summaries, None, &g)
}
fn literal_offset(body: &str, terms: &[String]) -> Option<usize> {
    for term in terms {
        if let Some(i) = body.find(term) {
            return Some(i);
        }
    }
    let folded = body.to_lowercase();
    for term in terms {
        let needle = term.to_lowercase();
        if let Some(index) = folded.find(&needle) {
            // Lowercasing may change UTF-8 lengths. Map folded offset back to original char.
            let mut bytes = 0;
            for (offset, c) in body.char_indices() {
                let len = c.to_lowercase().map(|x| x.len_utf8()).sum::<usize>();
                if index < bytes + len {
                    return Some(offset);
                }
                bytes += len;
            }
        }
    }
    None
}
fn snippet(body: &str, offset: Option<usize>) -> String {
    let offset = offset.unwrap_or(0);
    let start = body[..offset]
        .char_indices()
        .rev()
        .nth(48)
        .map(|(i, _)| i)
        .unwrap_or(0);
    let end = body[offset..]
        .char_indices()
        .nth(128)
        .map(|(i, _)| offset + i)
        .unwrap_or(body.len());
    format!(
        "{}{}{}",
        if start > 0 { "…" } else { "" },
        body[start..end].trim(),
        if end < body.len() { "…" } else { "" }
    )
}
pub(crate) fn search_hits(db: &Connection, query: &SearchQuery) -> Result<Vec<SearchHit>> {
    let terms = query_terms(&query.text)?;
    let rows = choose_rows(
        db,
        query,
        Some(query.limit.clamp(1, MAX_SEARCH_LIMIT)),
        false,
    )?;
    hits_from_rows(rows, &terms)
}
fn search_phrase_hits(db: &Connection, query: &SearchQuery) -> Result<Vec<SearchHit>> {
    ensure!(
        !query.text.is_empty() && query.text.len() <= MAX_QUERY_BYTES,
        "literal phrase must contain 1..4096 bytes"
    );
    let terms = vec![query.text.clone()];
    let limit = Some(query.limit.clamp(1, MAX_SEARCH_LIMIT));
    let rows = with_search_snapshot(db, |db| {
        let g = generation(db)?;
        resumable::merge_search_terms(db, query, &terms, limit, false, None, || {
            literal_rows(db, query, &terms, limit, false, None, &g)
        })
    })?;
    hits_from_rows(rows, &terms)
}
fn hits_from_rows(rows: Vec<RawHit>, terms: &[String]) -> Result<Vec<SearchHit>> {
    rows.into_iter()
        .map(|r| {
            let offset = r.exact_offset.or_else(|| literal_offset(&r.body, terms));
            Ok(SearchHit {
                item_id: r.id,
                title: r.title,
                revision: r.revision,
                kind: SearchKind::from_str(&r.kind)?,
                source_id: r.source_id,
                attachment_id: r.attachment_id,
                page: r.page,
                start_offset: offset,
                snippet: snippet(&r.body, offset),
                anchor: r.anchor.map(|a| serde_json::from_str(&a)).transpose()?,
                timestamp_ms: r.timestamp_ms,
            })
        })
        .collect()
}
pub(crate) fn search_items(db: &Connection, text: &str) -> Result<Vec<ItemSummary>> {
    if text.trim().is_empty() {
        let mut stmt =
            db.prepare("SELECT id,title,revision FROM items ORDER BY title COLLATE NOCASE,id")?;
        let rows = stmt.query_map([], |r| {
            Ok(ItemSummary {
                id: r.get(0)?,
                title: r.get(1)?,
                revision: r.get(2)?,
            })
        })?;
        return Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?);
    }
    let query = SearchQuery {
        text: text.to_owned(),
        ..Default::default()
    };
    Ok(choose_rows(db, &query, None, true)?
        .into_iter()
        .map(|r| ItemSummary {
            id: r.id,
            title: r.title,
            revision: r.revision,
        })
        .collect())
}
fn page_result(mut items: Vec<ItemSummary>, limit: usize) -> ItemPage {
    let has_more = items.len() > limit;
    if has_more {
        items.pop();
    }
    let next = if has_more {
        items.last().map(|item| ListCursor {
            title: item.title.clone(),
            id: item.id.clone(),
        })
    } else {
        None
    };
    ItemPage { items, next }
}
fn bounded_list(db: &Connection, after: Option<&ListCursor>, limit: usize) -> Result<ItemPage> {
    ensure!(limit > 0 && limit <= 1000, "page limit must be 1..1000");
    let sql = if after.is_some() {
        "SELECT id,title,revision FROM items WHERE (title COLLATE NOCASE,id) > (?1,?2) ORDER BY title COLLATE NOCASE,id LIMIT ?3"
    } else {
        "SELECT id,title,revision FROM items ORDER BY title COLLATE NOCASE,id LIMIT ?1"
    };
    let mut stmt = db.prepare_cached(sql)?;
    let read = |r: &rusqlite::Row<'_>| {
        Ok(ItemSummary {
            id: r.get(0)?,
            title: r.get(1)?,
            revision: r.get(2)?,
        })
    };
    let items = if let Some(after) = after {
        validate_id(&after.id)?;
        let rows = stmt.query_map(params![after.title, after.id, (limit + 1) as i64], read)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    } else {
        let rows = stmt.query_map([(limit + 1) as i64], read)?;
        rows.collect::<rusqlite::Result<Vec<_>>>()?
    };
    Ok(page_result(items, limit))
}
fn bounded_search(
    db: &Connection,
    text: &str,
    after: Option<&ListCursor>,
    limit: usize,
) -> Result<ItemPage> {
    with_search_snapshot(db, |snapshot| {
        bounded_search_snapshot(snapshot, text, after, limit)
    })
}
fn bounded_search_snapshot(
    db: &Connection,
    text: &str,
    after: Option<&ListCursor>,
    limit: usize,
) -> Result<ItemPage> {
    ensure!(limit > 0 && limit <= 1000, "page limit must be 1..1000");
    if text.trim().is_empty() {
        return bounded_list(db, after, limit);
    }
    let query = SearchQuery {
        text: text.into(),
        ..Default::default()
    };
    bounded_query_snapshot(db, &query, after, limit, true, None)
}
/// Shared keyset mode selection; filters are applied to each exact probe
/// before choosing a search backend. Restricted callers must not consult a
/// whole-library negative certificate that also covers hidden raw metadata.
fn bounded_query_snapshot(
    db: &Connection,
    query: &SearchQuery,
    after: Option<&ListCursor>,
    limit: usize,
    allow_negative: bool,
    scope: Option<&QueryScope>,
) -> Result<ItemPage> {
    ensure!((1..=1000).contains(&limit), "page limit must be 1..1000");
    let terms = query_terms(&query.text)?;
    ensure!(!terms.is_empty(), "empty filtered text query");
    let mut mode = None;
    let mut first_page = None;
    let g = generation(db)?;
    if g.pending == 0 {
        // For the initial page the probe is itself the exact bounded
        // result. On later pages ask only for global presence; an ordered
        // DISTINCT query with LIMIT 1 can still sort all matching documents.
        let ordinary = !contains_cjk(&query.text) && query.text.chars().any(char::is_alphanumeric);
        let trigram = terms.iter().all(|s| s.chars().count() >= 3);
        for table in [ordinary.then_some("search_fts"), trigram.then_some("search_trigram")]
            .into_iter()
            .flatten()
        {
            if after.is_none() {
                let rows = search_rows_scoped(
                    db, query, &terms, Some(table), Some(limit + 1), true, None, scope,
                )?;
                if !rows.is_empty() {
                    mode = Some(table);
                    first_page = Some(rows);
                    break;
                }
            } else if search_rows_exist(db, query, &terms, table, scope)? {
                mode = Some(table);
                break;
            }
        }
    }
    // Choose tokenizer backend globally, not depending on whether the current cursor
    // happens to run out of rows. This prevents later pages wandering into another mode.
    let rows = match first_page {
        Some(rows) => rows,
        None if mode.is_none() && allow_negative && scope.is_none() => {
            literal_rows(db, query, &terms, Some(limit + 1), true, after, &g)?
        }
        None if mode.is_none() => {
            search_rows_scoped(db, query, &terms, None, Some(limit + 1), true, after, scope)?
        }
        None => search_rows_scoped(db, query, &terms, mode, Some(limit + 1), true, after, scope)?,
    };
    let rows = resumable::merge_search_terms_scoped(
        db,
        query,
        &terms,
        Some(limit + 1),
        true,
        after,
        scope,
        || Ok(rows),
    )?;
    let items = rows
        .into_iter()
        .map(|r| ItemSummary {
            id: r.id,
            title: r.title,
            revision: r.revision,
        })
        .collect();
    Ok(page_result(items, limit))
}
pub(crate) fn reader_db(root: &Path) -> Option<Connection> {
    read_only_db(root).ok()
}

fn page_cache_path(root: &Path, id: &str, a: &Attachment) -> PathBuf {
    derived_unit_dir(root, id).join(format!("{}-v{}.json", a.id, a.version))
}
const PAGE_CACHE_DB: &str = "indexes/page-text.sqlite";
const PAGE_CACHE_APP_ID: i64 = 0x4c504354; // LPCT
fn cache_db(root: &Path, write: bool) -> Result<Option<Connection>> {
    let path = root.join(PAGE_CACHE_DB);
    let dir = root.join("indexes");
    match fs::symlink_metadata(&dir) {
        Ok(_) => checked_dir(&dir)?,
        Err(e) if e.kind() == io::ErrorKind::NotFound && !write => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            fs::create_dir(&dir)?;
            sync_dir(root)?;
        }
        Err(e) => return Err(e.into()),
    }
    match fs::symlink_metadata(&path) {
        Ok(_) => {
            checked_file(root, PAGE_CACHE_DB)?;
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound && !write => return Ok(None),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {
            // Initialize a disposable complete SQLite file before atomic
            // publication; readers cannot observe an empty half-created DB.
            let stage = Stage {
                path: dir.join(format!(".page-cache-{}", Uuid::new_v4())),
            };
            fs::create_dir(&stage.path)?;
            let temp = stage.path.join("cache.sqlite");
            create_new(&temp)?.sync_all()?;
            {
                let db = Connection::open_with_flags(
                    &temp,
                    OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                )?;
                db.execute_batch("PRAGMA journal_mode=DELETE;PRAGMA synchronous=FULL;
                    BEGIN IMMEDIATE;
                    CREATE TABLE instance(id TEXT NOT NULL PRIMARY KEY);
                    CREATE TABLE unit_generation(unit_id TEXT PRIMARY KEY,generation INTEGER NOT NULL CHECK(generation>0));
                    CREATE TABLE page_cache(unit_id TEXT NOT NULL,attachment_id TEXT NOT NULL,attachment_version INTEGER NOT NULL,
                        attachment_sha256 TEXT NOT NULL,payload BLOB NOT NULL,payload_sha256 TEXT NOT NULL,
                        PRIMARY KEY(unit_id,attachment_id,attachment_version));
                    PRAGMA application_id=1280328532;PRAGMA user_version=1;")?;
                db.execute(
                    "INSERT INTO instance(id) VALUES(?1)",
                    [Uuid::new_v4().to_string()],
                )?;
                db.execute_batch("COMMIT;")?;
            }
            File::open(&temp)?.sync_all()?;
            sync_dir(&stage.path)?;
            ensure!(!path.exists(), "page cache unexpectedly appeared");
            fs::rename(&temp, &path)?;
            sync_dir(&dir)?;
        }
        Err(e) => return Err(e.into()),
    };
    for suffix in ["-journal", "-wal", "-shm"] {
        let rel = format!("{PAGE_CACHE_DB}{suffix}");
        match fs::symlink_metadata(root.join(&rel)) {
            Ok(_) => {
                checked_file(root, &rel)?;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e.into()),
        }
    }
    let flags = OpenFlags::SQLITE_OPEN_NO_MUTEX
        | if write {
            OpenFlags::SQLITE_OPEN_READ_WRITE
        } else {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        };
    let db = Connection::open_with_flags(&path, flags)?;
    db.busy_timeout(std::time::Duration::from_secs(3))?;
    let app: i64 = db.query_row("PRAGMA application_id", [], |r| r.get(0))?;
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    ensure!(
        app == PAGE_CACHE_APP_ID && matches!(version, 1 | 2),
        "unsupported or damaged derived page-text database"
    );
    let count: i64 = db.query_row("SELECT count(*) FROM instance", [], |r| r.get(0))?;
    ensure!(count == 1, "invalid derived page-cache identity");
    if write {
        db.execute_batch(
            "PRAGMA journal_mode=DELETE;PRAGMA synchronous=FULL;PRAGMA foreign_keys=ON;",
        )?;
        if version == 1 {
            let tx = db.unchecked_transaction()?;
            pdf_index::install_schema(&tx)?;
            tx.commit()?;
        }
    }
    Ok(Some(db))
}
fn cache_unit_generation(root: &Path, id: &str) -> Result<Option<String>> {
    let Some(db) = cache_db(root, false)? else {
        return Ok(None);
    };
    let row:Option<(String,i64)>=db.query_row("SELECT instance.id,generation FROM unit_generation CROSS JOIN instance WHERE unit_id=?1",
        [id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    Ok(row.map(|(instance, generation)| format!("cache:{instance}:{generation}")))
}
fn dense_pages(pages: &[PageText], expected: u32) -> bool {
    expected > 0
        && pages.len() == expected as usize
        && pages.iter().all(|p| p.page > 0 && p.page <= expected)
        && pages.iter().map(|p| p.page).collect::<BTreeSet<_>>().len() == pages.len()
}
fn validate_page_cache(cache: &PageTextFile, a: &Attachment) -> Result<()> {
    ensure!(
        cache.format_version == PAGE_TEXT_FORMAT
            && cache.attachment_id == a.id
            && cache.attachment_version == a.version
            && cache.attachment_sha256 == a.sha256,
        "stale PDF page-text cache"
    );
    let mut seen = BTreeSet::new();
    for p in &cache.pages {
        ensure!(
            p.attachment_id == a.id
                && p.attachment_version == a.version
                && p.page > 0
                && seen.insert(p.page),
            "invalid or duplicate PDF page"
        );
        ensure!(
            !p.extractor.trim().is_empty() && p.extractor.len() <= 512,
            "invalid extractor"
        );
        ensure!(p.text.len() <= 16 * 1024 * 1024, "PDF page text too large");
    }
    if let Some(expected) = cache.expected_page_count {
        ensure!(
            dense_pages(&cache.pages, expected),
            "PDF complete-page receipt does not match dense page coverage"
        );
    }
    Ok(())
}
fn read_page_cache(root: &Path, id: &str, a: &Attachment) -> Result<Option<PageTextFile>> {
    if a.media_type != "application/pdf" {
        return Ok(None);
    }
    if let Some(db) = cache_db(root, false)? {
        let version = i64::try_from(a.version)?;
        let row:Option<(String,Option<Vec<u8>>,String)>=db.query_row(
            "SELECT attachment_sha256,CASE WHEN length(payload)<=?4 THEN payload ELSE NULL END,payload_sha256 FROM page_cache WHERE unit_id=?1 AND attachment_id=?2 AND attachment_version=?3",
            params![id,a.id,version,MAX_JSON_BYTES as i64],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).optional()?;
        if let Some((source, raw, sha)) = row {
            let raw = raw.context("page cache payload exceeds size budget")?;
            ensure!(
                source == a.sha256
                    && raw.len() as u64 <= MAX_JSON_BYTES
                    && hex::encode(Sha256::digest(&raw)) == sha,
                "page cache payload/source checksum differs"
            );
            let cache: PageTextFile = serde_json::from_slice(&raw)?;
            validate_page_cache(&cache, a)?;
            return Ok(Some(cache));
        }
    }
    // Legacy per-attachment JSON remains readable until a verified replacement
    // is written to the consolidated database. Not a synchronized authority.
    let path = page_cache_path(root, id, a);
    if !path.exists() {
        return Ok(None);
    }
    let rel = format!("indexes/page-text/{id}/{}-v{}.json", a.id, a.version);
    let cache: PageTextFile = read_json(&checked_file(root, &rel)?)?;
    validate_page_cache(&cache, a)?;
    Ok(Some(cache))
}
fn overlay_corrections(m: &UnitManifest, a: &Attachment, pages: &mut Vec<PageText>) {
    for correction in m
        .ocr_corrections
        .iter()
        .filter(|c| c.attachment_id == a.id && c.attachment_version == a.version)
    {
        pages.retain(|p| p.page != correction.page);
        pages.push(correction.page_text());
    }
    pages.sort_by_key(|p| p.page);
}
fn write_consolidated_page_cache(
    root: &Path,
    id: &str,
    a: &Attachment,
    cache: &PageTextFile,
) -> Result<()> {
    let raw = serde_json::to_vec(cache)?;
    ensure!(
        raw.len() as u64 <= MAX_JSON_BYTES,
        "page text exceeds cache budget"
    );
    let sha = hex::encode(Sha256::digest(&raw));
    let version = i64::try_from(a.version)?;
    let mut db = cache_db(root, true)?.context("derived cache database unavailable")?;
    let tx = db.transaction()?;
    tx.execute("INSERT INTO page_cache(unit_id,attachment_id,attachment_version,attachment_sha256,payload,payload_sha256)
        VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(unit_id,attachment_id,attachment_version)
        DO UPDATE SET attachment_sha256=excluded.attachment_sha256,payload=excluded.payload,payload_sha256=excluded.payload_sha256",
        params![id,a.id,version,a.sha256,raw,sha])?;
    tx.execute(
        "INSERT INTO unit_generation(unit_id,generation) VALUES(?1,1)
        ON CONFLICT(unit_id) DO UPDATE SET generation=generation+1",
        [id],
    )?;
    tx.commit()?;
    drop(db);
    let exact = read_page_cache(root, id, a)?.context("new page cache missing")?;
    ensure!(
        serde_json::to_vec(&exact)? == raw,
        "new page cache did not read back exactly"
    );
    // Legacy cached extraction (not authoritative) is retired only after
    // committed verified replacement. Explicit correction logic above has
    // already retained all human-edited legacy pages except reviewed reset.
    let legacy = page_cache_path(root, id, a);
    if legacy.exists() {
        let rel = format!("indexes/page-text/{id}/{}-v{}.json", a.id, a.version);
        let old = checked_file(root, &rel)?;
        fs::remove_file(old)?;
        let dir = derived_unit_dir(root, id);
        sync_dir(&dir)?;
        if fs::read_dir(&dir)?.next().is_none() {
            fs::remove_dir(&dir)?;
            sync_dir(&root.join("indexes/page-text"))?;
        }
    }
    Ok(())
}
impl Library {
    pub fn list_page(&self, after: Option<&ListCursor>, limit: usize) -> Result<ItemPage> {
        bounded_list(&self.db, after, limit)
    }
    /// Explicit tombstone navigation; active search/list semantics stay
    /// unchanged. Check candidate authoritative heads, not merely absence
    /// from the active items projection.
    pub fn list_deleted_page(&self, after: Option<&str>, limit: usize) -> Result<DeletedItemPage> {
        ensure!(
            (1..=1000).contains(&limit),
            "deleted page limit must be 1..1000"
        );
        if let Some(id) = after {
            validate_id(id)?;
        }
        let g = generation(&self.db)?;
        ensure!(
            !g.dirty && g.pending == 0,
            "index projection incomplete; reconcile before Trash navigation"
        );
        if !g.warnings.is_empty() {
            // Rare degraded case retains the existing strict authoritative
            // closure check; blocked units are not silently reported as Trash.
            self.list_unit_ids()?;
        }
        let mut stmt=self.db.prepare_cached("SELECT p.id,p.revision,p.manifest_sha256 FROM unit_projection p LEFT JOIN items i ON i.id=p.id WHERE i.id IS NULL AND p.complete=1 AND p.id>?1 ORDER BY p.id LIMIT ?2")?;
        let rows = stmt
            .query_map(params![after.unwrap_or(""), (limit + 1) as u64], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, u64>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        let more = rows.len() > limit;
        let mut items = Vec::with_capacity(rows.len().min(limit));
        for (id, revision, digest) in rows.into_iter().take(limit) {
            let (m, actual) = load_current_digest(&self.root, &id, None)?;
            ensure!(
                m.deleted && m.revision == revision && actual == digest,
                "Trash candidate does not match exact tombstoned head; reconcile projection"
            );
            items.push(ItemSummary {
                id,
                title: m.title,
                revision,
            });
        }
        let next = if more {
            items.last().map(|i| i.id.clone())
        } else {
            None
        };
        Ok(DeletedItemPage { items, next })
    }

    pub fn search_page(
        &self,
        text: &str,
        after: Option<&ListCursor>,
        limit: usize,
    ) -> Result<ItemPage> {
        bounded_search(&self.db, text, after, limit)
    }
    pub fn summary_count(&self) -> Result<u64> {
        Ok(self
            .db
            .query_row("SELECT count(*) FROM items", [], |r| r.get(0))?)
    }
    pub fn search_advanced(&self, query: &SearchQuery) -> Result<Vec<SearchHit>> {
        search_hits(&self.db, query)
    }
    /// Explicit contiguous literal phrase, including spaces; default advanced
    /// search remains the established whitespace-term AND.
    pub fn search_literal_phrase(&self, query: &SearchQuery) -> Result<Vec<SearchHit>> {
        search_phrase_hits(&self.db, query)
    }
    /// Process-local negative certificate diagnostics (checks, proven-empty skips).
    /// Useful for controlled benchmarks; not authoritative library state.
    pub fn search_negative_diagnostics(&self) -> (u64, u64) {
        negative::counters()
    }
    /// Process-local experimental projection diagnostics: attempted reuse
    /// publications, retained rows, and inserted/replaced rows.
    pub fn index_reuse_diagnostics(&self) -> (u64, u64, u64) {
        (
            REUSE_PUBLICATIONS.load(AtomicOrdering::Relaxed),
            REUSE_RETAINED.load(AtomicOrdering::Relaxed),
            REUSE_REPLACED.load(AtomicOrdering::Relaxed),
        )
    }
    pub fn verify_index(&self) -> Result<()> {
        verify_index(&self.db)?;
        public_metadata::verify(&self.db, &self.root)?;
        pdf_index::verify_library(self)
    }
    pub fn index_status(&self) -> Result<IndexStatus> {
        let mut result=status(&self.db)?;
        // An unresolved recovery unit may be deliberately outside units/,
        // so ordinary SQLite counts alone cannot claim complete coverage.
        if import_recovery::guard_sync(&self.root).is_err(){
            result.complete=false;
            result.source_coverage_complete=false;
        }
        Ok(result)
    }
    /// Sparse read for notification observers. Reports missing expected text and
    /// any observed original-file corruption, including for metadata-only media.
    /// Healthy rows and attachment files are not walked or enqueued for retry.
    pub fn index_actionable_coverage_gaps(&self) -> Result<Vec<(SourceCoverageState, u64)>> {
        source_coverage::actionable_gap_counts(&self.db)
    }
    pub fn index_source_coverage_summary(&self) -> Result<SourceCoverageSummary> {
        source_coverage::summary(&self.db)
    }
    pub fn source_coverage(&self, item_id: &str) -> Result<Vec<SourceCoverage>> {
        validate_id(item_id)?;
        source_coverage::for_unit(&self.db, &self.root, item_id)
    }
    /// True only for a clean, nonpending projection whose every actual
    /// persisted warning is a verified-source EPUB derivation limitation.
    /// This is not a complete text index or an inventory verification.
    pub fn projection_has_only_verified_derived_source_warnings(&self) -> Result<bool> {
        let g = generation(&self.db)?;
        Ok(!g.dirty
            && g.pending == 0
            && !g.warnings.is_empty()
            && g.warnings.iter().all(|w| {
                is_verified_derived_epub_warning(w)
                    || source_coverage::is_verified_derived_warning(w)
            }))
    }
    pub fn projection_has_only_verified_derived_epub_warnings(&self) -> Result<bool> {
        let g = generation(&self.db)?;
        Ok(!g.dirty
            && g.pending == 0
            && !g.warnings.is_empty()
            && g.warnings
                .iter()
                .all(|w| is_verified_derived_epub_warning(w)))
    }
    /// Enumerate current authoritative native unit IDs (including tombstones)
    /// independently of any disposable index. Verify each exact native head
    /// manifest and canonical identity; callers still verify each complete
    /// media/history inventory before syncing or sharing.
    pub fn list_authoritative_unit_ids_for_recovery(&self) -> Result<Vec<String>> {
        let units = self.root.join("units");
        checked_dir(&units)?;
        let mut ids = Vec::new();
        for entry in fs::read_dir(&units)? {
            let entry = entry?;
            let typ = entry.file_type()?;
            let name = entry.file_name();
            let name = name
                .to_str()
                .ok_or_else(|| anyhow!("non-UTF8 entry under native units"))?;
            if !typ.is_dir() || typ.is_symlink() {
                // Ordinary unrelated root files (e.g. desktop.ini) aren't
                // native authority; a symlink or canonical ID file is suspect.
                ensure!(
                    typ.is_file() && !typ.is_symlink() && validate_id(name).is_err(),
                    "unexpected authoritative unit entry {name}"
                );
                continue;
            }
            validate_id(name)?;
            let (m, _digest) = load_current_digest(&self.root, name, None)?;
            ensure!(m.id == name, "native unit head identity mismatch");
            ids.push(name.to_owned());
        }
        ids.sort();
        Ok(ids)
    }
    pub fn complete_index_step(&mut self, limit: usize) -> Result<IndexStatus> {
        let status = complete_step(&mut self.db, &self.root, limit)?;
        self.warnings = generation(&self.db)?.warnings;
        Ok(status)
    }
    /// Explicit reconciliation statistics. force=true reprojects the complete library;
    /// false only reprojects changed/missing revisions or page-text caches.
    pub fn refresh_projection(&mut self, force: bool) -> Result<IndexRefresh> {
        // Explicit owner recovery/rebuild is the supported re-verification
        // entrance after repairing the precise retained authority.
        let pending=import_recovery::recover_pending(&self.root)?;
        if !pending.affected.is_empty(){invalidate_units(&self.db,&pending.affected)?;}
        let mut report = refresh(&mut self.db, &self.root, force)?;
        report.warnings.extend(pending.warnings.iter()
            .filter(|warning|!import_recovery::is_nonblocking_notice(warning)).cloned());
        report.warnings.sort();
        report.warnings.dedup();
        self.warnings = report.warnings.clone();
        self.warnings.extend(pending.warnings.into_iter().filter(|w|import_recovery::is_nonblocking_notice(w)));
        self.warnings.sort();
        self.warnings.dedup();
        self.last_refresh = report.clone();
        Ok(report)
    }
    pub fn replace_page_text(
        &mut self,
        id: &str,
        attachment_id: &str,
        version: u64,
        pages: &[PageText],
    ) -> Result<()> {
        self.replace_page_text_internal(id, attachment_id, version, pages, None)
    }
    /// Record actual completed native extraction for a verified attachment
    /// when the reader/CLI has independently established its exact total
    /// page count. Blank pages still need their dense ordinal row.
    pub fn replace_page_text_complete(
        &mut self,
        id: &str,
        attachment_id: &str,
        version: u64,
        pages: &[PageText],
        expected_page_count: u32,
    ) -> Result<()> {
        ensure!(
            dense_pages(pages, expected_page_count)
                && pages
                    .iter()
                    .all(|p| p.attachment_id == attachment_id && p.attachment_version == version),
            "completed PDF extraction must contain exact dense page IDs 1..N for this version"
        );
        self.replace_page_text_internal(
            id,
            attachment_id,
            version,
            pages,
            Some(expected_page_count),
        )
    }
    fn replace_page_text_internal(
        &mut self,
        id: &str,
        attachment_id: &str,
        version: u64,
        pages: &[PageText],
        expected_page_count: Option<u32>,
    ) -> Result<()> {
        let m = self.load_live_for_edit(id)?;
        let a = m
            .attachments
            .iter()
            .find(|a| a.id == attachment_id && a.version == version)
            .ok_or_else(|| anyhow!("PDF attachment version not found"))?;
        ensure!(a.media_type == "application/pdf", "attachment is not PDF");
        // Explicit extraction/index operation verifies the source bytes once.
        let source = checked_file(&self.unit_path(id)?, &a.relative_path)?;
        ensure!(
            hash_file(&source, &a.relative_path)? == a.stored_file(),
            "PDF source checksum mismatch"
        );
        ensure!(pdf_index::read_task(&self.root,id,a)?.is_none(),"active typed PDF index task; continue or explicitly reset it instead of replacing legacy cache");
        let previous_cache = read_page_cache(&self.root, id, a)?;
        let prior_count = previous_cache.as_ref().and_then(|c| c.expected_page_count);
        let previous = previous_cache.map(|c| c.pages).unwrap_or_default();
        let corrected = |p: &PageText| crate::ocr_corrections::is_corrected_extractor(&p.extractor);
        // Automatic machine extraction must not erase human correction. Authoritative
        // corrections live in manifest; only machine text remains in the derived cache.
        // Legacy derived-only corrected pages are conservatively retained, not promoted
        // without an explicit revisioned correction save.
        let mut next = pages
            .iter()
            .filter(|p| !corrected(p))
            .cloned()
            .collect::<Vec<_>>();
        for old in previous {
            if corrected(&old)
                && !m.ocr_corrections.iter().any(|c| {
                    c.attachment_id == a.id
                        && c.attachment_version == a.version
                        && c.page == old.page
                })
            {
                next.retain(|p| p.page != old.page);
                next.push(old);
            } else if !corrected(&old)
                && pages.iter().any(|p| corrected(p) && p.page == old.page)
                && !next.iter().any(|p| p.page == old.page)
            {
                next.push(old);
            }
        }
        // The old exact extent receipt, when present, survives a local
        // page edit only if the resulting machine cache is still dense.
        // An explicit complete extraction must actually satisfy its receipt.
        let expected =
            expected_page_count.or_else(|| prior_count.filter(|n| dense_pages(&next, *n)));
        if let Some(n) = expected_page_count {
            ensure!(
                dense_pages(&next, n),
                "completed PDF cache has missing or duplicate page after correction merge"
            );
        }
        let mut cache = PageTextFile {
            format_version: PAGE_TEXT_FORMAT,
            attachment_sha256: a.sha256.clone(),
            attachment_id: a.id.clone(),
            attachment_version: a.version,
            pages: next,
            expected_page_count: expected,
        };
        validate_page_cache(&cache, a)?;
        cache.pages.sort_by_key(|p| p.page);
        self.begin_mutation()?;
        write_consolidated_page_cache(&self.root, id, a, &cache)?;
        self.project(&m)?;
        Ok(())
    }
    /// Remove a legacy derived-only corrected marker during explicit reset of
    /// an authoritative correction. The active authority remains intact until
    /// the caller publishes its reset revision.
    pub(crate) fn clear_legacy_corrected_page(
        &mut self,
        id: &str,
        attachment_id: &str,
        version: u64,
        page: u32,
    ) -> Result<()> {
        let m = self.load_live_for_edit(id)?;
        let a = m
            .attachments
            .iter()
            .find(|a| a.id == attachment_id && a.version == version)
            .ok_or_else(|| anyhow!("PDF attachment version not found"))?;
        let Some(cache) = read_page_cache(&self.root, id, a)? else {
            return Ok(());
        };
        if !cache
            .pages
            .iter()
            .any(|p| p.page == page && crate::ocr_corrections::is_corrected_extractor(&p.extractor))
        {
            return Ok(());
        }
        let pages = cache
            .pages
            .into_iter()
            .filter(|p| {
                p.page != page || !crate::ocr_corrections::is_corrected_extractor(&p.extractor)
            })
            .collect::<Vec<_>>();
        if pdf_index::read_task(&self.root, id, a)?.is_some() {
            let mut cache = PageTextFile {
                format_version: PAGE_TEXT_FORMAT,
                attachment_sha256: a.sha256.clone(),
                attachment_id: a.id.clone(),
                attachment_version: a.version,
                pages,
                expected_page_count: None,
            };
            validate_page_cache(&cache, a)?;
            cache.pages.sort_by_key(|p| p.page);
            self.begin_mutation()?;
            write_consolidated_page_cache(&self.root, id, a, &cache)?;
            self.project(&m)?;
            Ok(())
        } else {
            self.replace_page_text(id, attachment_id, version, &pages)
        }
    }
    pub fn store_page_text(&mut self, id: &str, page: &PageText) -> Result<()> {
        if crate::ocr_corrections::is_corrected_extractor(&page.extractor) {
            return self.store_ocr_correction(id, page);
        }
        let m = self.load_live_for_edit(id)?;
        let a = m
            .attachments
            .iter()
            .find(|a| a.id == page.attachment_id && a.version == page.attachment_version)
            .ok_or_else(|| anyhow!("PDF attachment version not found"))?;
        let mut pages = read_page_cache(&self.root, id, a)?
            .map(|cache| cache.pages)
            .unwrap_or_default();
        pages.retain(|p| p.page != page.page);
        pages.push(page.clone());
        self.replace_page_text(id, &page.attachment_id, page.attachment_version, &pages)
    }
    pub fn page_text(&self, id: &str, attachment_id: &str, version: u64) -> Result<Vec<PageText>> {
        let m = self.load(id)?;
        let a = m
            .attachments
            .iter()
            .find(|a| a.id == attachment_id && a.version == version)
            .ok_or_else(|| anyhow!("attachment version not found"))?;
        let mut pages = read_page_cache(&self.root, id, a)?
            .map(|c| c.pages)
            .unwrap_or_default();
        if let Some(task) = pdf_index::read_task(&self.root, id, a)? {
            let mut typed = task.terminal_pages();
            for p in pages
                .into_iter()
                .filter(|p| crate::ocr_corrections::is_corrected_extractor(&p.extractor))
            {
                if !typed.iter().any(|x| x.page == p.page) {
                    typed.push(p);
                }
            }
            pages = typed;
        }
        overlay_corrections(&m, a, &mut pages);
        Ok(pages)
    }
}
impl LibraryReader {
    /// Host-side immutable historical metadata projection. This does not
    /// prove identical attachments, nor authorize agent source access.
    pub fn historical_manifest(&self,id:&str,revision:u64)->Result<UnitManifest>{
        validate_id(id)?;
        import_recovery::guard_unit(&self.root,id)?;
        let current=self.load(id)?;
        ensure!(revision>0&&revision<=current.revision,"Reference revision is absent");
        let unit=self.root.join("units").join(id);
        let m:UnitManifest=read_unit_json(&unit,&revision_path(revision))?;
        ensure!(m.id==id&&m.revision==revision,"Reference revision identity differs");
        validate_manifest(&m)?;
        Ok(m)
    }
    /// A missing direct UUID is not equivalent to an unavailable recovery
    /// unit or lost library volume. Canonical root and guard are checked first.
    pub fn reference_unit(&self,id:&str)->Result<Option<UnitManifest>>{
        validate_id(id)?;
        checked_dir(&self.root)?;
        checked_dir(&self.root.join("units"))?;
        import_recovery::guard_unit(&self.root,id)?;
        match fs::symlink_metadata(self.root.join("units").join(id)){
            Ok(_)=>{checked_dir(&self.root.join("units").join(id))?;Ok(Some(self.load(id)?))},
            Err(e) if e.kind()==io::ErrorKind::NotFound=>Ok(None),
            Err(e)=>Err(e.into()),
        }
    }
    /// Bind an indexed candidate pass to an exact clean library generation.
    /// Never implicitly reconstruct the entire library or claim absence from
    /// stale/missing SQLite metadata. This is a derived index, not authority.
    pub fn reference_lookup_generation(&self)->Result<String>{
        self.reference_lookup_generation_with_timeout(std::time::Duration::from_secs(3))
    }
    /// Actor environment may check a known background observation without
    /// waiting on the library SQLite writer. Busy or unclean means unknown.
    pub fn try_reference_lookup_generation(&self)->Result<String>{
        self.reference_lookup_generation_with_timeout(std::time::Duration::ZERO)
    }
    fn reference_lookup_generation_with_timeout(&self,timeout:std::time::Duration)->Result<String>{
        let db=read_only_db_with_timeout(&self.root,timeout)?;
        import_recovery::guard_sync(&self.root)?;
        let g=generation(&db)?;
        ensure!(g.pending==0&&!g.dirty&&g.warnings.is_empty()&&!import_retry_needs_reconciliation(&db,&self.root)?,
            "Library reference lookup index is unavailable or requires reconciliation");
        Ok(g.generation)
    }
}

impl LibraryReader {
    pub fn list_page(&self, after: Option<&ListCursor>, limit: usize) -> Result<ItemPage> {
        self.search_page("", after, limit)
    }
    /// Restricted callers must never implicitly reconstruct a potentially
    /// out-of-scope collection of native units merely to enumerate summaries.
    pub fn list_page_indexed_only(
        &self,
        after: Option<&ListCursor>,
        limit: usize,
    ) -> Result<ItemPage> {
        let db = read_only_db(&self.root)?;
        with_search_snapshot(&db, |db| {
            ensure!(
                !generation(db)?.dirty,
                "projection dirty; indexed list unavailable"
            );
            bounded_list(db, after, limit)
        })
    }

    pub fn search_page(
        &self,
        text: &str,
        after: Option<&ListCursor>,
        limit: usize,
    ) -> Result<ItemPage> {
        if let Ok(db) = read_only_db(&self.root) {
            return bounded_search(&db, text, after, limit);
        }
        let mut db = open_db(Path::new(":memory:"))?;
        refresh_memory(&mut db, &self.root)?;
        bounded_search(&db, text, after, limit)
    }
    /// Restricted integration search: excludes raw native metadata
    /// (including arbitrary extra fields) before mode selection and keyset
    /// pagination. Only matches existing derived non-metadata sources.
    /// Deliberately no transient whole-library rebuild or global gram proof.
    pub fn search_page_non_metadata(
        &self,
        text: &str,
        after: Option<&ListCursor>,
        limit: usize,
    ) -> Result<ItemPage> {
        self.search_page_non_metadata_scoped(text, after, limit, None, None)
    }
    pub fn search_page_non_metadata_scoped(
        &self,
        text: &str,
        after: Option<&ListCursor>,
        limit: usize,
        approved_ids: Option<&[String]>,
        live_collection_keys: Option<&[String]>,
    ) -> Result<ItemPage> {
        let db = read_only_db(&self.root)?;
        self.search_page_non_metadata_on(&db,text,after,limit,approved_ids,live_collection_keys)
    }
    fn search_page_non_metadata_on(
        &self, db:&Connection, text:&str, after:Option<&ListCursor>, limit:usize,
        approved_ids:Option<&[String]>, live_collection_keys:Option<&[String]>,
    )->Result<ItemPage>{
        let scope = QueryScope::new(approved_ids, live_collection_keys)?;
        let query = SearchQuery {
            text: text.into(),
            kinds: vec![
                SearchKind::Note,
                SearchKind::Annotation,
                SearchKind::Attachment,
                SearchKind::PdfPage,
                SearchKind::EpubChapter,
                SearchKind::HtmlSection,
                SearchKind::TextSegment,
                SearchKind::SubtitleCue,
            ],
            ..Default::default()
        };
        with_search_snapshot(db, |db| {
            ensure!(
                !generation(db)?.dirty,
                "projection dirty; restricted source search unavailable"
            );
            if live_collection_keys.is_some() {
                ensure!(
                    public_metadata::ready(db)?,
                    "live collection projection unavailable"
                );
            }
            ensure!((1..=1000).contains(&limit), "page limit must be 1..1000");
            ensure!(!query_terms(text)?.is_empty(), "empty filtered text query");
            if let Some(c) = after {
                validate_id(&c.id)?;
            }
            let any: bool = if approved_ids.is_none() && live_collection_keys.is_none() {
                db.query_row("SELECT EXISTS(SELECT 1 FROM search_docs WHERE kind IN('note','annotation','attachment','pdf_page','epub_chapter','html_section','text_segment','subtitle_cue') LIMIT 1)",[],|r|r.get(0))?
            } else {
                // Exact scope and kinds before deciding whether any source
                // backend can produce a hit. Never infer from FTS absence.
                let mut sql="SELECT EXISTS(SELECT 1 FROM search_docs d INDEXED BY search_docs_kind CROSS JOIN items i ON i.id=d.unit_id WHERE d.kind IN('note','annotation','attachment','pdf_page','epub_chapter','html_section','text_segment','subtitle_cue')".to_string();
                let mut args = Vec::new();
                scope.clause(&mut sql, &mut args);
                sql.push_str(" LIMIT 1)");
                db.query_row(&sql, params_from_iter(args), |r| r.get(0))?
            };
            if !any {
                return Ok(ItemPage {
                    items: vec![],
                    next: None,
                });
            }
            bounded_query_snapshot(db, &query, after, limit, false, Some(&scope))
        })
    }
    /// Exact public field literal AND, scoped collection keys only.
    /// A failed/stale derived projection returns an error, never a raw
    /// metadata fallback. Caller may perform its own safe source scan.
    pub fn search_page_visible_metadata(
        &self,
        text: &str,
        after: Option<&ListCursor>,
        limit: usize,
        visible_collection_keys: Option<&[String]>,
    ) -> Result<ItemPage> {
        let db = read_only_db(&self.root)?;
        public_metadata::search(
            &db,
            &self.root,
            text,
            after,
            limit,
            visible_collection_keys,
            None,
        )
    }
    pub fn search_page_visible_metadata_scoped(
        &self,
        text: &str,
        after: Option<&ListCursor>,
        limit: usize,
        visible_collection_keys: Option<&[String]>,
        approved_ids: Option<&[String]>,
    ) -> Result<ItemPage> {
        let db = read_only_db(&self.root)?;
        public_metadata::search(
            &db,
            &self.root,
            text,
            after,
            limit,
            visible_collection_keys,
            approved_ids,
        )
    }
    /// Indexed public metadata plus request-local opaque witnesses of eligible
    /// exact genesis results. Absence means the caller must fully re-read.
    pub fn search_page_visible_metadata_scoped_with_witness(
        &self,text:&str,after:Option<&ListCursor>,limit:usize,
        visible_collection_keys:Option<&[String]>,approved_ids:Option<&[String]>,
    )->Result<(ItemPage,BTreeMap<String,CurrentManifestWitness>)>{
        ensure!(limit<=100 && visible_collection_keys.is_some()==approved_ids.is_some(),"invalid scoped witness page");
        let db=read_only_db(&self.root)?;
        public_metadata::search_with_witness(&db,&self.root,text,after,limit,visible_collection_keys,approved_ids,true)
    }
    /// Paired request-local read: when both independent keyset streams need
    /// a page, open one read-only database and use a single SQLite snapshot.
    /// Public projection and source-mode predicates still run independently,
    /// and all native manifest/digest/physical guards retain their original
    /// checks. There is no handle or result cached across requests.
    /// Metadata failure (outer Err) permits the same authoritative fallback
    /// as the standalone metadata call; source failure (inner Err) does not.
    pub fn search_paired_metadata_source_pages_with_witness(
        &self,text:&str,metadata_after:Option<&ListCursor>,source_after:Option<&ListCursor>,
        limit:usize,visible_collection_keys:Option<&[String]>,approved_ids:Option<&[String]>,
    )->Result<((ItemPage,BTreeMap<String,CurrentManifestWitness>),Result<ItemPage>)>{
        ensure!(limit<=100 && visible_collection_keys.is_some()==approved_ids.is_some(),"invalid scoped witness page");
        let db=read_only_db(&self.root)?;
        with_search_snapshot(&db,|db|{
            let metadata=public_metadata::search_with_witness(db,&self.root,text,metadata_after,limit,visible_collection_keys,approved_ids,true)?;
            let sources=self.search_page_non_metadata_on(db,text,source_after,limit,approved_ids,visible_collection_keys);
            Ok((metadata,sources))
        })
    }
    pub fn summary_count(&self) -> Result<u64> {
        if let Ok(db) = read_only_db(&self.root) {
            return Ok(db.query_row("SELECT count(*) FROM items", [], |r| r.get(0))?);
        }
        Ok(self.list()?.len() as u64)
    }
    pub fn index_status(&self) -> Result<IndexStatus> {
        if let Ok(db) = read_only_db(&self.root) {
            let mut result=status(&db)?;
            if import_recovery::guard_sync(&self.root).is_err(){
                result.complete=false;
                result.source_coverage_complete=false;
            }
            return Ok(result);
        }
        Ok(IndexStatus {
            units: 0,
            pending: 0,
            complete: false,
            source_coverage_complete: false,
        })
    }
    pub fn index_source_coverage_summary(&self) -> Result<SourceCoverageSummary> {
        if let Ok(db) = read_only_db(&self.root) {
            return source_coverage::summary(&db);
        }
        let mut db = open_db(Path::new(":memory:"))?;
        refresh_memory(&mut db, &self.root)?;
        source_coverage::summary(&db)
    }
    /// Narrow read-only coverage for an already-authorized item. No
    /// whole-library transient extraction fallback if index is unavailable;
    /// callers can report coverage unavailable rather than scan other units.
    pub fn indexed_source_coverage(&self, item_id: &str) -> Result<Vec<SourceCoverage>> {
        validate_id(item_id)?;
        let db = read_only_db(&self.root)?;
        source_coverage::for_unit(&db, &self.root, item_id)
    }
    pub fn source_coverage(&self, item_id: &str) -> Result<Vec<SourceCoverage>> {
        validate_id(item_id)?;
        if let Ok(db) = read_only_db(&self.root) {
            return source_coverage::for_unit(&db, &self.root, item_id);
        }
        let mut db = open_db(Path::new(":memory:"))?;
        refresh_memory(&mut db, &self.root)?;
        source_coverage::for_unit(&db, &self.root, item_id)
    }
    pub fn search_literal_phrase(&self, query: &SearchQuery) -> Result<Vec<SearchHit>> {
        if let Ok(db) = read_only_db(&self.root) {
            return search_phrase_hits(&db, query);
        }
        let mut db = open_db(Path::new(":memory:"))?;
        refresh_memory(&mut db, &self.root)?;
        search_phrase_hits(&db, query)
    }
    pub fn search_advanced(&self, query: &SearchQuery) -> Result<Vec<SearchHit>> {
        if let Ok(db) = read_only_db(&self.root) {
            return search_hits(&db, query);
        }
        // No writable DB, e.g. a portable library copied without its projection. Build a
        // temporary in-memory index from immutable manifests, not on-disk user files.
        let mut db = open_db(Path::new(":memory:"))?;
        refresh_memory(&mut db, &self.root)?;
        search_hits(&db, query)
    }
}

#[cfg(test)]
mod pagination_probe_tests {
    use super::*;
    use rusqlite::StatementStatus;

    fn id(n: usize) -> String {
        format!("00000000-0000-4000-8000-{n:012x}")
    }

    // Synthetic projection rows only, to isolate the same SQLite statement
    // work from unrelated file hashing, projection building and fsync.
    fn add_doc(
        db: &Connection,
        unit: &str,
        source: &str,
        kind: &str,
        attachment: Option<&str>,
        body: &str,
    ) -> Result<()> {
        db.execute(
            "INSERT INTO search_docs(unit_id,kind,source_id,attachment_id,body,folded) VALUES(?1,?2,?3,?4,?5,?6)",
            params![unit, kind, source, attachment, body, body.to_lowercase()],
        )?;
        let rowid = db.last_insert_rowid();
        for table in ["search_fts", "search_trigram"] {
            db.execute(&format!("INSERT INTO {table}(rowid,body) VALUES(?1,?2)"), params![rowid, body])?;
        }
        Ok(())
    }

    fn add_item(db: &Connection, n: usize, title: &str) -> Result<String> {
        let unit = id(n);
        db.execute(
            "INSERT INTO items(id,title,revision,search_text) VALUES(?1,?2,1,'')",
            params![unit, title],
        )?;
        Ok(unit)
    }

    #[test]
    fn global_presence_matches_ordered_probe_across_scope_facets_and_resumed_exclusion() -> Result<()> {
        let db = open_db(Path::new(":memory:"))?;
        let a = add_item(&db, 1, "A resumed only exact")?;
        let b = add_item(&db, 2, "B allowed partial")?;
        let c = add_item(&db, 3, "C private exact")?;
        let d = add_item(&db, 4, "D moved exact")?;
        add_doc(&db, &a, "1", "text_segment", Some("source"), "collisionword")?;
        db.execute("INSERT INTO source_coverage(unit_id,unit_revision,attachment_id,attachment_version,attachment_sha256,expected_fulltext,state,coverage_json) VALUES(?1,1,'source',1,'sha',1,'partial','{}')", [&a])?;
        db.execute("INSERT INTO plaintext_resumed VALUES(?1,'source')", [&a])?;
        add_doc(&db, &b, "2", "note", None, "prefixcollisionwordsuffix")?;
        add_doc(&db, &c, "3", "note", None, "collisionword")?;
        add_doc(&db, &d, "4", "note", None, "collisionword")?;
        for unit in [&a, &b, &c] {
            db.execute("INSERT INTO public_metadata_membership(raw_key,unit_id) VALUES('live',?1)", [unit])?;
        }
        db.execute("INSERT INTO public_metadata_membership(raw_key,unit_id) VALUES('removed',?1)", [&d])?;
        db.execute("INSERT INTO facets(unit_id,kind,value,folded) VALUES(?1,'tag','Case','case')", [&b])?;
        let approved = vec![a.clone(), b.clone(), d.clone()];
        let live = vec!["live".to_owned()];
        let scope = QueryScope::new(Some(&approved), Some(&live))?;
        let q = SearchQuery {
            text: "collisionword".into(),
            kinds: vec![SearchKind::Note, SearchKind::TextSegment],
            ..Default::default()
        };
        let scoped = |q: &SearchQuery, query_scope: Option<&QueryScope>, table| -> Result<bool> {
            let terms = query_terms(&q.text)?;
            let expected = !search_rows_scoped(&db, q, &terms, Some(table), Some(1), true, None, query_scope)?.is_empty();
            let actual = search_rows_exist(&db, q, &terms, table, query_scope)?;
            assert_eq!(actual, expected);
            Ok(actual)
        };
        assert!(scoped(&q, None, "search_fts")?);
        // Neither an out-of-scope exact token nor an already-resumed exact
        // segment may choose ordinary FTS for the remaining approved source.
        assert!(!scoped(&q, Some(&scope), "search_fts")?);
        assert!(scoped(&q, Some(&scope), "search_trigram")?);
        let facet = SearchQuery { tags: vec!["CASE".into()], ..q.clone() };
        assert!(!scoped(&facet, None, "search_fts")?);
        assert!(scoped(&facet, Some(&scope), "search_trigram")?);
        let impossible = SearchQuery { tags: vec!["missing".into()], ..q.clone() };
        assert!(!scoped(&impossible, Some(&scope), "search_trigram")?);
        let absent = SearchQuery { text: "absentneedle".into(), ..q.clone() };
        assert!(!scoped(&absent, Some(&scope), "search_fts")?);
        assert!(!scoped(&absent, Some(&scope), "search_trigram")?);
        let invalid = SearchQuery { tags: vec!["".into()], ..q };
        assert!(search_rows_exist(&db, &invalid, &query_terms(&invalid.text)?, "search_fts", Some(&scope)).is_err());
        Ok(())
    }

    #[test]
    fn bounded_literal_summary_prefix_matches_whole_query_and_defers_rare_misses() -> Result<()> {
        let db = open_db(Path::new(":memory:"))?;
        let tx = db.unchecked_transaction()?;
        // Intentionally scrambled ID vs NOCASE title order, including ties.
        // A few units have no current matching document because their sole
        // evidence is an already-resumed text segment.
        for n in 1..=4096 {
            let label = match n % 19 {
                0 => "中文",
                1 => "É",
                2 => "é",
                _ if n % 2 == 0 => "A",
                _ => "a",
            };
            let title = format!("{label} {:04}", (4097 - n) % 307);
            let unit = add_item(&tx, n, &title)?;
            let resumed = n % 17 == 0;
            for j in 0..6 {
                let body = if n % 173 == 0 {
                    "文 RESEARCH rare"
                } else if n % 13 == 0 {
                    // Terms in separate documents do not satisfy the
                    // established per-document AND.
                    if j % 2 == 0 {
                        "文"
                    } else {
                        "RESEARCH"
                    }
                } else {
                    "文 RESEARCH"
                };
                tx.execute(
                    "INSERT INTO search_docs(unit_id,kind,source_id,attachment_id,body,folded) VALUES(?1,?2,?3,?4,?5,?6)",
                    params![unit, if resumed {"text_segment"} else {"note"}, j.to_string(),
                        if resumed { Some("resumed") } else {None}, body, body.to_lowercase()],
                )?;
            }
            if resumed {
                tx.execute("INSERT INTO source_coverage(unit_id,unit_revision,attachment_id,attachment_version,attachment_sha256,expected_fulltext,state,coverage_json) VALUES(?1,1,'resumed',1,'sha',1,'partial','{}')", [&unit])?;
                tx.execute(
                    "INSERT INTO plaintext_resumed VALUES(?1,'resumed')",
                    [&unit],
                )?;
            }
        }
        tx.commit()?;
        let comparable = |rows: &[RawHit]| {
            rows.iter()
                .map(|r| {
                    (
                        r.id.clone(),
                        r.title.clone(),
                        r.revision,
                        r.kind.clone(),
                        r.source_id.clone(),
                        r.attachment_id.clone(),
                        r.page,
                        r.body.clone(),
                        r.anchor.clone(),
                        r.timestamp_ms,
                        r.exact_offset,
                    )
                })
                .collect::<Vec<_>>()
        };
        let q = SearchQuery {
            text: "文 research".into(),
            ..Default::default()
        };
        let terms = query_terms(&q.text)?;
        let g = Generation {
            unit_count: 4096,
            ..generation(&db)?
        };
        assert!(local_literal_summary_prefix_eligible(
            &q,
            &terms,
            Some(64),
            true,
            &g
        ));
        for (candidate, summaries) in [
            (
                SearchQuery {
                    tags: vec!["x".into()],
                    ..q.clone()
                },
                true,
            ),
            (
                SearchQuery {
                    collections: vec!["x".into()],
                    ..q.clone()
                },
                true,
            ),
            (
                SearchQuery {
                    creators: vec!["x".into()],
                    ..q.clone()
                },
                true,
            ),
            (
                SearchQuery {
                    kinds: vec![SearchKind::Note],
                    ..q.clone()
                },
                true,
            ),
            (q.clone(), false),
        ] {
            assert!(!local_literal_summary_prefix_eligible(
                &candidate,
                &terms,
                Some(64),
                summaries,
                &g
            ));
        }
        let mut cursor = None;
        for page in 0..3 {
            let old = search_rows(&db, &q, &terms, None, Some(64), true, cursor.as_ref())?;
            let new = literal_summary_prefix(&db, &terms, cursor.as_ref(), 64)?
                .context("dense prefix did not fill page")?;
            assert_eq!(comparable(&old), comparable(&new));
            let routed = literal_rows(&db, &q, &terms, Some(64), true, cursor.as_ref(), &g)?;
            assert_eq!(comparable(&old), comparable(&routed));
            assert_eq!(old.len(), 64);
            if page == 0 {
                let (clause, mut args) = search_match_clause(&q, &terms, None, None, None)?;
                args.push(SqlValue::Integer(64));
                let mut before = db.prepare(&format!("SELECT DISTINCT i.id,i.title,i.revision,'metadata',i.id,NULL,NULL,'',NULL,NULL{clause} ORDER BY i.title COLLATE NOCASE,i.id LIMIT ?"))?;
                let exact = before
                    .query_map(params_from_iter(args), |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                let (query, args) = literal_summary_prefix_query(&terms, None, 64, 256, 4096)?;
                let mut after = db.prepare(&query)?;
                let prefix = after
                    .query_map(params_from_iter(args), |r| r.get::<_, String>(0))?
                    .collect::<rusqlite::Result<Vec<_>>>()?;
                assert_eq!(exact, prefix);
                let (old_steps, new_steps) = (
                    before.get_status(StatementStatus::VmStep),
                    after.get_status(StatementStatus::VmStep),
                );
                eprintln!("local_literal_prefix units=4096 docs=24576 old_steps={old_steps} prefix_steps={new_steps}");
                assert!(
                    old_steps > new_steps * 4,
                    "the dense bounded probe must avoid global materialization"
                );
            }
            let last = old.last().unwrap();
            cursor = Some(ListCursor {
                title: last.title.clone(),
                id: last.id.clone(),
            });
        }
        let unicode = ListCursor {
            title: "É 0010".into(),
            id: id(4096),
        };
        let old = search_rows(&db, &q, &terms, None, Some(64), true, Some(&unicode))?;
        let new = literal_rows(&db, &q, &terms, Some(64), true, Some(&unicode), &g)?;
        assert_eq!(comparable(&old), comparable(&new));
        // A cursor beyond all UTF-8 title keys must not create a new page.
        let tail = ListCursor {
            title: "🦉".into(),
            id: id(4096),
        };
        assert!(literal_summary_prefix(&db, &terms, Some(&tail), 64)?.is_none());
        let invalid = ListCursor {
            title: "a".into(),
            id: "not-a-unit".into(),
        };
        assert!(literal_summary_prefix(&db, &terms, Some(&invalid), 64).is_err());
        for text in ["rare", "不存在"] {
            let q = SearchQuery {
                text: text.into(),
                ..Default::default()
            };
            let terms = query_terms(&q.text)?;
            assert!(literal_summary_prefix(&db, &terms, None, 64)?.is_none());
            let historical = search_rows(&db, &q, &terms, None, Some(64), true, None)?;
            let fallback = literal_rows(&db, &q, &terms, Some(64), true, None, &g)?;
            assert_eq!(comparable(&historical), comparable(&fallback));
        }
        // A single unit with a very large page/segment count must not make
        // an opportunistic prefix duplicate unbounded full-library work.
        // The cap is a route decision only, never a filtering criterion.
        let first: String = db.query_row(
            "SELECT id FROM items ORDER BY title COLLATE NOCASE,id LIMIT 1",
            [],
            |r| r.get(0),
        )?;
        let tx = db.unchecked_transaction()?;
        for j in 0..4097 {
            tx.execute("INSERT INTO search_docs(unit_id,kind,source_id,body,folded) VALUES(?1,'note',?2,'extra','extra')",
                params![first,format!("extra-{j}")])?;
        }
        tx.commit()?;
        let q = SearchQuery {
            text: "文 research".into(),
            ..Default::default()
        };
        let terms = query_terms(&q.text)?;
        assert!(literal_summary_prefix(&db, &terms, None, 64)?.is_none());
        let historical = search_rows(&db, &q, &terms, None, Some(64), true, None)?;
        let fallback = literal_rows(&db, &q, &terms, Some(64), true, None, &g)?;
        assert_eq!(comparable(&historical), comparable(&fallback));
        Ok(())
    }

    fn set_clean_fixture_generation(db: &Connection, units: usize) -> Result<Generation> {
        // Isolated synthetic projection only: query-order oracle, not a
        // claim that fake rows came from authoritative native units.
        db.execute(
            "UPDATE index_generation SET generation='source-prefix-fixture',dirty=0,unit_count=?1,pending=0,warnings='[]' WHERE singleton=1",
            [units as u64],
        )?;
        generation(db)
    }

    fn source_hits_for(
        db: &Connection,
        query: &SearchQuery,
        terms: &[String],
        after: Option<&ListCursor>,
        limit: usize,
    ) -> Result<Vec<SearchHit>> {
        hits_from_rows(
            search_rows(db, query, terms, None, Some(limit), false, after)?,
            terms,
        )
    }

    #[test]
    fn literal_source_prefix_exact_advanced_phrase_and_ordered_source_identity() -> Result<()> {
        negative::with_test_setting(false, || -> Result<()> {
            let db = open_db(Path::new(":memory:"))?;
            let tx = db.unchecked_transaction()?;
            for n in 1..=4096 {
                let label = match n % 19 {
                    0 => "中文",
                    1 => "É",
                    2 => "é",
                    _ if n % 2 == 0 => "A",
                    _ => "a",
                };
                let unit = add_item(&tx, n, &format!("{label} {:04}", (4097 - n) % 307))?;
                // Deliberately insert in a different order from native
                // (kind,source_id), including two same-kind sources.
                for j in [5usize, 2, 0, 4, 1, 3] {
                    let kind = [
                        "annotation",
                        "note",
                        "pdf_page",
                        "note",
                        "subtitle_cue",
                        "text_segment",
                    ][j];
                    let attachment = (j != 1 && j != 3).then(|| format!("att-{n}"));
                    let page = (j == 2 || j == 0).then_some((j + 1) as u32);
                    let anchor = attachment.as_ref().map(|a| {
                        serde_json::json!({
                            "fixture_source":a,"ordinal":j,"offset":j*17
                        })
                        .to_string()
                    });
                    let timestamp_ms = (j == 4).then_some((n * 1000 + j) as u64);
                    let body = if n % 173 == 0 {
                        format!("İΣ 罕 文 RESEARCH source {n} {j}")
                    } else if n % 13 == 0 {
                        if j % 2 == 0 {
                            format!("文 source {n} {j}")
                        } else {
                            format!("RESEARCH source {n} {j}")
                        }
                    } else {
                        format!(
                            "{} İΣ 文 RESEARCH source {n} {j}",
                            "context before ".repeat(6)
                        )
                    };
                    tx.execute(
                        "INSERT INTO search_docs(unit_id,kind,source_id,attachment_id,page,body,folded,anchor,timestamp_ms) VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                        params![unit,kind,format!("source-{j}"),attachment,page,body,body.to_lowercase(),anchor,timestamp_ms],
                    )?;
                }
            }
            tx.commit()?;
            let g = set_clean_fixture_generation(&db, 4096)?;
            assert!(prefer_unanalyzed_literal_source_prefix(&db)?);
            let q = SearchQuery {
                text: "文 research".into(),
                limit: 64,
                ..Default::default()
            };
            let terms = query_terms(&q.text)?;
            assert!(local_literal_source_prefix_eligible(
                &q,
                &terms,
                Some(64),
                false,
                &g
            ));
            assert!(!local_literal_source_prefix_eligible(
                &q,
                &terms,
                Some(64),
                true,
                &g
            ));
            assert!(!local_literal_source_prefix_eligible(
                &q, &terms, None, false, &g
            ));
            assert!(!local_literal_source_prefix_eligible(
                &q,
                &terms,
                Some(501),
                false,
                &g
            ));
            for candidate in [
                SearchQuery {
                    tags: vec!["case".into()],
                    ..q.clone()
                },
                SearchQuery {
                    collections: vec!["scope".into()],
                    ..q.clone()
                },
                SearchQuery {
                    creators: vec!["author".into()],
                    ..q.clone()
                },
                SearchQuery {
                    kinds: vec![SearchKind::Note],
                    ..q.clone()
                },
            ] {
                assert!(!local_literal_source_prefix_eligible(
                    &candidate,
                    &terms,
                    Some(64),
                    false,
                    &g
                ));
            }
            let mut dirty = generation(&db)?;
            dirty.dirty = true;
            assert!(!local_literal_source_prefix_eligible(
                &q,
                &terms,
                Some(64),
                false,
                &dirty
            ));
            dirty.dirty = false;
            dirty.pending = 1;
            assert!(!local_literal_source_prefix_eligible(
                &q,
                &terms,
                Some(64),
                false,
                &dirty
            ));

            let expected = search_rows(&db, &q, &terms, None, Some(64), false, None)?;
            let selected = literal_source_prefix(&db, &terms, None, 64)?
                .context("dense literal source prefix did not fill")?;
            assert_eq!(expected.len(), 64);
            // Compare complete body and anchor before snippet conversion.
            assert!(expected.iter().zip(&selected).all(|(a, b)| {
                a.id == b.id
                    && a.title == b.title
                    && a.revision == b.revision
                    && a.kind == b.kind
                    && a.source_id == b.source_id
                    && a.attachment_id == b.attachment_id
                    && a.page == b.page
                    && a.body == b.body
                    && a.anchor == b.anchor
                    && a.timestamp_ms == b.timestamp_ms
                    && a.exact_offset == b.exact_offset
            }));
            // Unlike whitespace-tokenized ordinary queries, the explicit
            // phrase API accepts a single space. Historical facets_clause
            // restricts that special case to metadata, regardless of the
            // number of note/attachment sources that contain a space.
            add_doc(&db, &id(1), "metadata", "metadata", None, "metadata evidence")?;
            let whitespace = SearchQuery {
                text: " ".into(),
                ..q.clone()
            };
            let phrase_terms = vec![" ".to_owned()];
            assert!(!local_literal_source_prefix_eligible(
                &whitespace, &phrase_terms, Some(64), false, &g
            ));
            let meta_only = source_hits_for(&db, &whitespace, &phrase_terms, None, 64)?;
            assert_eq!(meta_only.len(), 1);
            assert_eq!(meta_only[0].kind, SearchKind::Metadata);
            assert_eq!(search_phrase_hits(&db, &whitespace)?, meta_only);
            let first_cursor = ListCursor {
                title: expected[0].title.clone(),
                id: expected[0].id.clone(),
            };
            let expected = hits_from_rows(expected, &terms)?;
            // Genuine search_hits entrypoint (normal advanced search) chooses
            // the short CJK literal fallback. All fields, offsets, snippets,
            // identity and order must match the old full source-row query.
            assert_eq!(search_hits(&db, &q)?, expected);
            let phrase = SearchQuery {
                text: "文 RESEARCH".into(),
                ..q.clone()
            };
            assert_eq!(
                search_phrase_hits(&db, &phrase)?,
                source_hits_for(&db, &phrase, &[phrase.text.clone()], None, 64)?
            );
            for cursor in [
                first_cursor,
                ListCursor {
                    title: "É 0010".into(),
                    id: id(4096),
                },
            ] {
                let old = source_hits_for(&db, &q, &terms, Some(&cursor), 64)?;
                let routed = hits_from_rows(
                    literal_rows(&db, &q, &terms, Some(64), false, Some(&cursor), &g)?,
                    &terms,
                )?;
                assert_eq!(old, routed);
            }
            let tail = ListCursor {
                title: "🦉".into(),
                id: id(4096),
            };
            assert!(literal_source_prefix(&db, &terms, Some(&tail), 64)?.is_none());
            let invalid = ListCursor {
                title: "A".into(),
                id: "bad-id".into(),
            };
            assert!(literal_source_prefix(&db, &terms, Some(&invalid), 64).is_err());

            // Execute the old/new actual statements separately to measure
            // deterministic SQLite work, not wall-clock application speed.
            let (clause, mut args) = search_match_clause(&q, &terms, None, None, None)?;
            args.push(SqlValue::Integer(64));
            let mut old=db.prepare(&format!("SELECT i.id,i.title,i.revision,d.kind,d.source_id,d.attachment_id,d.page,d.body,d.anchor,d.timestamp_ms{clause} ORDER BY i.title COLLATE NOCASE,i.id,d.kind,d.source_id LIMIT ?"))?;
            let old_rows = old
                .query_map(params_from_iter(args), read_raw_hit)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            let (sql, args) = literal_source_prefix_query(
                &terms,
                None,
                64,
                256,
                4096,
                LITERAL_SOURCE_PREFIX_BYTES,
            )?;
            let mut new = db.prepare(&sql)?;
            let new_rows = new
                .query_map(params_from_iter(args), read_raw_hit)?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            assert_eq!(
                hits_from_rows(old_rows, &terms)?,
                hits_from_rows(new_rows, &terms)?
            );
            let old_steps = old.get_status(StatementStatus::VmStep);
            let new_steps = new.get_status(StatementStatus::VmStep);
            eprintln!("local_literal_source_prefix units=4096 docs=24576 old_steps={old_steps} prefix_steps={new_steps}");
            assert!(
                old_steps > new_steps * 3,
                "dense bounded source prefix must avoid full-library sorting/materialization"
            );

            // Misses and selective terms must fall back to the complete
            // former query, never return the incomplete prefix.
            for text in ["罕", "完全不存在的字串"] {
                let rare = SearchQuery {
                    text: text.into(),
                    ..q.clone()
                };
                let terms = query_terms(&rare.text)?;
                assert!(literal_source_prefix(&db, &terms, None, 64)?.is_none());
                assert_eq!(
                    search_hits(&db, &rare)?,
                    source_hits_for(&db, &rare, &terms, None, 64)?
                );
            }

            // Untouched ordinary and trigram backend mode selection, with
            // original bm25 ordering (not the literal title order).
            add_doc(
                &db,
                &id(4095),
                "rank1",
                "note",
                None,
                "rankneedle rankneedle rankneedle",
            )?;
            add_doc(
                &db,
                &id(1),
                "rank2",
                "note",
                None,
                "rankneedle less evidence longer note",
            )?;
            add_doc(
                &db,
                &id(2),
                "partial1",
                "note",
                None,
                "prefixtrimidtailsuffix",
            )?;
            for (text, table) in [("rankneedle", "search_fts"), ("trimid", "search_trigram")] {
                let ranked = SearchQuery {
                    text: text.into(),
                    ..q.clone()
                };
                let terms = query_terms(&ranked.text)?;
                let expected = hits_from_rows(
                    search_rows(&db, &ranked, &terms, Some(table), Some(64), false, None)?,
                    &terms,
                )?;
                assert!(!expected.is_empty());
                assert_eq!(search_hits(&db, &ranked)?, expected);
            }

            // Filtered exact result streams retain the established backend.
            for value in ["case", "second"] {
                db.execute(
                    "INSERT INTO facets(unit_id,kind,value,folded) VALUES(?1,'tag',?2,?2)",
                    params![id(1), value],
                )?;
            }
            let filtered = SearchQuery {
                tags: vec!["CASE".into(), "second".into()],
                ..q.clone()
            };
            assert_eq!(
                search_hits(&db, &filtered)?,
                source_hits_for(&db, &filtered, &terms, None, 64)?
            );
            let filtered_kind = SearchQuery {
                kinds: vec![SearchKind::Note],
                ..q.clone()
            };
            assert_eq!(
                search_hits(&db, &filtered_kind)?,
                source_hits_for(&db, &filtered_kind, &terms, None, 64)?
            );

            // Exercise the exact resumed-source exclusion here without
            // fabricating a source-wide resumable task for its later merge.
            let (unit,attachment):(String,String)=db.query_row(
                "SELECT d.unit_id,d.attachment_id FROM search_docs d JOIN items i ON i.id=d.unit_id WHERE d.kind='text_segment' AND instr(d.folded,'文')>0 AND instr(d.folded,'research')>0 ORDER BY i.title COLLATE NOCASE,i.id LIMIT 1",[],|r|Ok((r.get(0)?,r.get(1)?)))?;
            db.execute("INSERT INTO source_coverage(unit_id,unit_revision,attachment_id,attachment_version,attachment_sha256,expected_fulltext,state,coverage_json) VALUES(?1,1,?2,1,'sha',1,'partial','{}')",params![unit,attachment])?;
            db.execute(
                "INSERT INTO plaintext_resumed VALUES(?1,?2)",
                params![unit, attachment],
            )?;
            let old = source_hits_for(&db, &q, &terms, None, 64)?;
            let new = hits_from_rows(
                literal_source_prefix(&db, &terms, None, 64)?.context("expected dense prefix")?,
                &terms,
            )?;
            assert_eq!(old, new);
            assert!(!new.iter().any(|h| h.item_id == unit
                && h.kind == SearchKind::TextSegment
                && h.attachment_id.as_deref() == Some(attachment.as_str())));
            // A database with actual planner statistics may already obtain
            // these same hits cheaply by natural ordered traversal. Do not
            // perform the opportunistic prefix on that analyzed database.
            db.execute_batch("ANALYZE items; ANALYZE search_docs;")?;
            assert!(!prefer_unanalyzed_literal_source_prefix(&db)?);
            let historical = source_hits_for(&db, &q, &terms, None, 64)?;
            let analyzed = hits_from_rows(
                literal_rows(&db, &q, &terms, Some(64), false, None, &g)?,
                &terms,
            )?;
            assert_eq!(historical, analyzed);
            Ok(())
        })
    }

    #[test]
    fn literal_source_prefix_declines_document_and_long_text_budgets() -> Result<()> {
        negative::with_test_setting(false, || -> Result<()> {
            let db = open_db(Path::new(":memory:"))?;
            let tx = db.unchecked_transaction()?;
            for n in 1..=4096 {
                let unit = add_item(&tx, n, &format!("title {n:04}"))?;
                if n <= 256 {
                    tx.execute("INSERT INTO search_docs(unit_id,kind,source_id,body,folded) VALUES(?1,'note','normal','文 research','文 research')",[unit])?;
                }
            }
            tx.commit()?;
            let g = set_clean_fixture_generation(&db, 4096)?;
            let q = SearchQuery {
                text: "文 research".into(),
                limit: 64,
                ..Default::default()
            };
            let terms = query_terms(&q.text)?;
            assert!(literal_source_prefix(&db, &terms, None, 64)?.is_some());

            // A single early unit containing thousands of segments must
            // disable the entire opportunistic prefix, not omit that unit.
            let tx = db.unchecked_transaction()?;
            for n in 0..4097 {
                tx.execute("INSERT INTO search_docs(unit_id,kind,source_id,body,folded) VALUES(?1,'note',?2,'文 research','文 research')",
                    params![id(1),format!("oversized-{n:05}")])?;
            }
            tx.commit()?;
            assert!(literal_source_prefix(&db, &terms, None, 64)?.is_none());
            let old = source_hits_for(&db, &q, &terms, None, 64)?;
            assert_eq!(
                hits_from_rows(
                    literal_rows(&db, &q, &terms, Some(64), false, None, &g)?,
                    &terms
                )?,
                old
            );
            db.execute(
                "DELETE FROM search_docs WHERE unit_id=?1 AND source_id LIKE 'oversized-%'",
                [id(1)],
            )?;
            assert!(literal_source_prefix(&db, &terms, None, 64)?.is_some());

            // Actual byte cap, not only the document-count cap: two stored
            // >16 MiB text columns in one matching row exceed 32 MiB even
            // though the prefix has only 257 documents. Exact fallback must
            // retain this earliest source, including its bounded snippet.
            let body = format!(
                "文 research {}",
                "x".repeat(LITERAL_SOURCE_PREFIX_BYTES / 2)
            );
            db.execute("INSERT INTO search_docs(unit_id,kind,source_id,body,folded) VALUES(?1,'note','a-long',?2,?2)",params![id(1),body])?;
            assert!(literal_source_prefix(&db, &terms, None, 64)?.is_none());
            let old = source_hits_for(&db, &q, &terms, None, 64)?;
            let routed = hits_from_rows(
                literal_rows(&db, &q, &terms, Some(64), false, None, &g)?,
                &terms,
            )?;
            assert_eq!(old, routed);
            assert_eq!(routed.first().map(|h| h.source_id.as_str()), Some("a-long"));
            assert_eq!(routed.first().and_then(|h| h.start_offset), Some(0));
            Ok(())
        })
    }

    #[test]
    fn literal_source_prefix_matches_native_readers_and_authoritative_rebuild() -> Result<()> {
        negative::with_test_setting(false, || -> Result<()> {
            let td = tempfile::tempdir()?;
            let root = td.path().join("library");
            let mut lib = Library::open(&root)?;
            let mut units = Vec::new();
            let mut originals = Vec::new();
            for n in 0..4 {
                let file = td.path().join(format!("research-{n}.txt"));
                let body = format!("Native evidence {n} 文 RESEARCH important text.");
                fs::write(&file, &body)?;
                originals.push((file.clone(), body));
                let id = lib.create(&format!("文 RESEARCH native study {n}"))?;
                lib.add_attachment(&id, &file)?;
                lib.add_note(&id, &format!("文 RESEARCH note {n}"))?;
                let attachment = lib.load(&id)?.attachments[0].id.clone();
                lib.add_annotation(
                    &id,
                    AnnotationInput {
                        attachment_id: attachment,
                        kind: "highlight".into(),
                        text: format!("文 RESEARCH annotated source {n}"),
                        comment: "Independent note".into(),
                        page: None,
                        timestamp_ms: None,
                        anchor: serde_json::json!({"kind":"text","start":0,"end":10}),
                        color: Some("#ffff00".into()),
                    },
                )?;
                units.push(id);
            }
            lib.verify_index()?;
            let query = SearchQuery {
                text: "文 research".into(),
                limit: 8,
                ..Default::default()
            };
            let terms = query_terms(&query.text)?;
            // Small real library intentionally uses the established route
            // normally. Compare the exact new bounded source selector to
            // both native writer and reader APIs, including source IDs,
            // revisions, offsets, anchors and actual note/text content.
            assert!(!local_literal_source_prefix_eligible(
                &query,
                &terms,
                Some(8),
                false,
                &generation(&lib.db)?
            ));
            let expected = lib.search_advanced(&query)?;
            assert_eq!(expected.len(), 8);
            let check = |lib: &Library| -> Result<()> {
                let rows = literal_source_prefix(&lib.db, &terms, None, 8)?
                    .context("native source prefix did not fill")?;
                assert_eq!(hits_from_rows(rows, &terms)?, expected);
                assert_eq!(
                    LibraryReader::open(&root)?.search_advanced(&query)?,
                    expected
                );
                let phrase = SearchQuery {
                    text: "文 RESEARCH".into(),
                    ..query.clone()
                };
                let phrase_terms = vec![phrase.text.clone()];
                let prefix = literal_source_prefix(&lib.db, &phrase_terms, None, 8)?
                    .context("native phrase prefix did not fill")?;
                assert_eq!(
                    hits_from_rows(prefix, &phrase_terms)?,
                    lib.search_literal_phrase(&phrase)?
                );
                Ok(())
            };
            check(&lib)?;
            lib.rebuild_index()?;
            lib.verify_index()?;
            check(&lib)?;
            for id in &units {
                lib.verify_unit(id)?;
            }
            for (file, body) in originals {
                assert_eq!(fs::read_to_string(file)?, body);
            }
            Ok(())
        })
    }

    #[test]
    fn broad_global_probe_eliminates_ordered_distinct_work() -> Result<()> {
        let db = open_db(Path::new(":memory:"))?;
        let tx = db.unchecked_transaction()?;
        for n in 1..=4096 {
            let unit = add_item(&tx, n, &format!("Synthetic {:04}", 4097 - n))?;
            for j in 0..3 {
                add_doc(&tx, &unit, &j.to_string(), "note", None, "commonneedle repeated evidence")?;
            }
        }
        tx.commit()?;
        let q = SearchQuery { text: "commonneedle".into(), ..Default::default() };
        let terms = query_terms(&q.text)?;
        for table in ["search_fts", "search_trigram"] {
            let (clause, args) = search_match_clause(&q, &terms, Some(table), None, None)?;
            let mut old = db.prepare(&format!(
                "SELECT DISTINCT i.id,i.title,i.revision,'metadata',i.id,NULL,NULL,'',NULL,NULL{clause} ORDER BY i.title COLLATE NOCASE,i.id LIMIT 1"
            ))?;
            let legacy = old.query_map(params_from_iter(args.iter()), |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            assert_eq!(legacy.len(), 1);
            let mut exists = db.prepare(&format!("SELECT EXISTS(SELECT 1{clause} LIMIT 1)"))?;
            assert!(exists.query_row(params_from_iter(args.iter()), |r| r.get::<_, bool>(0))?);
            assert!(search_rows_exist(&db, &q, &terms, table, None)?);
            let old_steps = old.get_status(StatementStatus::VmStep);
            let new_steps = exists.get_status(StatementStatus::VmStep);
            let old_sorts = old.get_status(StatementStatus::Sort);
            let new_sorts = exists.get_status(StatementStatus::Sort);
            eprintln!("broad_probe table={table} units=4096 docs=12288 old_steps={old_steps} exists_steps={new_steps} old_sorts={old_sorts} exists_sorts={new_sorts}");
            assert!(old_steps > new_steps, "global presence must not sort/materialize broad matches");
            assert_eq!(new_sorts, 0);
        }
        Ok(())
    }
}

#[cfg(test)]
mod reuse_tests {
    use super::*;
    mod pdf_fixture {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/support/reuse_pdf.rs"
        ));
    }
    fn setting<T>(on: bool, f: impl FnOnce() -> T) -> T {
        struct Reset(Option<bool>);
        impl Drop for Reset {
            fn drop(&mut self) {
                TEST_REUSE_SETTING.with(|v| v.set(self.0));
            }
        }
        let old = TEST_REUSE_SETTING.with(|v| v.replace(Some(on)));
        let _reset = Reset(old);
        f()
    }
    fn row_ids(root: &Path, id: &str) -> Result<BTreeMap<(String, String), i64>> {
        let db = read_only_db(root)?;
        let mut stmt =
            db.prepare("SELECT kind,source_id,rowid FROM search_docs WHERE unit_id=?1")?;
        let rows = stmt.query_map([id], |r| Ok(((r.get(0)?, r.get(1)?), r.get(2)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    fn annotation_input(attachment: &Attachment, text: &str, page: u32, x: f64) -> AnnotationInput {
        AnnotationInput {
            attachment_id: attachment.id.clone(),
            kind: "highlight".into(),
            text: text.into(),
            comment: "an annotation comment 中文".into(),
            page: Some(page),
            timestamp_ms: None,
            anchor: serde_json::json!({"page":page,"x":x,"rects":[[0.12,0.2,0.3,0.4]]}),
            color: Some("#ffff00".into()),
        }
    }
    fn oracle(lib: &Library) -> Result<Vec<(Vec<ItemSummary>, ItemPage, Vec<SearchHit>)>> {
        let mut all = Vec::new();
        for text in [
            "reproducible",
            "pagebenchmark0012",
            "updated note 研究",
            "中文",
            "🧪",
            "absent-🦄",
            "new annotation",
            "retained title",
            "other item",
            "",
            "evidence",
        ] {
            let q = SearchQuery {
                text: text.into(),
                limit: 100,
                ..Default::default()
            };
            all.push((
                lib.search(text)?,
                lib.search_page(text, None, 25)?,
                lib.search_advanced(&q)?,
            ));
        }
        let q = SearchQuery {
            text: "reproducible".into(),
            tags: vec!["new-tag".into()],
            kinds: vec![SearchKind::PdfPage, SearchKind::Note],
            limit: 100,
            ..Default::default()
        };
        all.push((
            lib.search(&q.text)?,
            lib.search_page(&q.text, None, 25)?,
            lib.search_advanced(&q)?,
        ));
        Ok(all)
    }

    #[test]
    fn native_retained_rows_exact_large_pdf_note_annotation_and_full_rebuild_oracle() -> Result<()>
    {
        negative::with_test_setting(true, || {
            setting(false, || -> Result<()> {
                let td = tempfile::tempdir()?;
                let root = td.path().join("library");
                let mut lib = Library::open(&root)?;
                let id = lib.create("original title")?;
                lib.add_note(
                    &id,
                    &format!(
                        "unique unchanged note 中文🧪 {}",
                        "reproducible evidence ".repeat(1000)
                    ),
                )?;
                lib.add_note(
                    &id,
                    &format!("old note 研究 {}", "ordinary text ".repeat(500)),
                )?;
                lib.add_note(&id, "removed note marker")?;
                let pdf = td.path().join("valid-text.pdf");
                let page_strings = pdf_fixture::write_text_pdf(&pdf, 24, 48)?;
                assert!(fs::metadata(&pdf)?.len() > 100_000);
                lib.add_attachment(&id, &pdf)?;
                let attachment = lib.load(&id)?.attachments[0].clone();
                lib.add_annotation(
                    &id,
                    annotation_input(&attachment, "old annotation", 2, 0.10213333368301392),
                )?;
                let pages = page_strings
                    .into_iter()
                    .enumerate()
                    .map(|(i, text)| PageText {
                        attachment_id: attachment.id.clone(),
                        attachment_version: attachment.version,
                        page: i as u32 + 1,
                        text,
                        extractor: "exact-authored-fixture".into(),
                    })
                    .collect::<Vec<_>>();
                lib.replace_page_text(&id, &attachment.id, attachment.version, &pages)?;
                // Put a second item's rowids after all first-item docs so full
                // delete/reinsert cannot coincidentally preserve the old IDs.
                let other = lib.create("other item reproducible")?;
                lib.add_note(&other, "same common evidence other item")?;
                lib.verify_index()?;
                let before = row_ids(&root, &id)?;
                let m = lib.load(&id)?;
                let note = m.notes[1].id.clone();
                let removed = m.notes[2].id.clone();
                let annotation = m.annotations[0].id.clone();
                let original = fs::read(&pdf)?;
                setting(true, || -> Result<()> {
                    lib.set_title(&id, "retained title new")?;
                    let after = row_ids(&root, &id)?;
                    assert_eq!(before.len(), after.len());
                    for (key, rowid) in &before {
                        if key.0 != "metadata" {
                            assert_eq!(
                                after.get(key),
                                Some(rowid),
                                "did not retain exact row {key:?}"
                            );
                        }
                    }
                    lib.update_note(&id, &note, "updated note 研究 reproducible")?;
                    lib.remove_note(&id, &removed)?;
                    lib.update_annotation(
                        &id,
                        &annotation,
                        annotation_input(&attachment, "new annotation", 12, 0.325678987),
                    )?;
                    lib.set_metadata(
                        &id,
                        Metadata {
                            tags: vec!["new-tag".into()],
                            ..Default::default()
                        },
                    )?;
                    let latest = row_ids(&root, &id)?;
                    assert_eq!(
                        latest.get(&(
                            "pdf_page".into(),
                            format!("{}:v{}:p12", attachment.id, attachment.version)
                        )),
                        before.get(&(
                            "pdf_page".into(),
                            format!("{}:v{}:p12", attachment.id, attachment.version)
                        ))
                    );
                    assert!(!latest.contains_key(&("note".into(), removed.clone())));
                    lib.verify_index()?;
                    assert_eq!(
                        fs::read(lib.attachment_path(&id, &attachment.id)?)?,
                        original
                    );
                    lib.verify_unit(&id)?;
                    let exact = oracle(&lib)?;
                    lib.rebuild_index()?;
                    assert_eq!(
                        oracle(&lib)?,
                        exact,
                        "retained projection differs from full rebuild"
                    );
                    lib.verify_index()?;
                    Ok(())
                })?;
                Ok(())
            })
        })
    }

    #[test]
    fn missing_fts_membership_and_same_revision_derived_edit_fail_back_to_full() -> Result<()> {
        negative::with_test_setting(true, || {
            setting(false, || -> Result<()> {
                let td = tempfile::tempdir()?;
                let root = td.path().join("lib");
                let mut lib = Library::open(&root)?;
                let id = lib.create("old title")?;
                lib.add_note(&id, "retained note unicode 中文")?;
                let pdf = td.path().join("small.pdf");
                let texts = pdf_fixture::write_text_pdf(&pdf, 2, 3)?;
                lib.add_attachment(&id, &pdf)?;
                let a = lib.load(&id)?.attachments[0].clone();
                let mut pages = texts
                    .into_iter()
                    .enumerate()
                    .map(|(i, text)| PageText {
                        attachment_id: a.id.clone(),
                        attachment_version: a.version,
                        page: i as u32 + 1,
                        text,
                        extractor: "fixture".into(),
                    })
                    .collect::<Vec<_>>();
                lib.replace_page_text(&id, &a.id, a.version, &pages)?;
                lib.create("newer rowid sentinel")?;
                let before = row_ids(&root, &id)?;
                let note = lib.load(&id)?.notes[0].id.clone();
                // Deliberately corrupt only FTS virtual row membership. Plan must
                // refuse reuse before any partial edits and full writer repairs.
                let db = Connection::open(root.join("library.sqlite"))?;
                db.execute(
                    "DELETE FROM search_trigram WHERE rowid=?1",
                    [before[&("note".into(), note.clone())]],
                )?;
                drop(db);
                setting(true, || -> Result<()> {
                    lib.set_title(&id, "retained title repaired")?;
                    let repaired = row_ids(&root, &id)?;
                    assert_ne!(
                        repaired[&("note".into(), note.clone())],
                        before[&("note".into(), note.clone())],
                        "missing membership should force full writer"
                    );
                    lib.verify_index()?;
                    assert!(!lib.search("中文")?.is_empty());
                    lib.create("second newer rowid sentinel")?;
                    let before_derived = row_ids(&root, &id)?;
                    // Same-revision derived page edit is intentionally full path.
                    pages[0].text = "newly indexed machine replacement".into();
                    lib.replace_page_text(&id, &a.id, a.version, &pages)?;
                    let after = row_ids(&root, &id)?;
                    assert_ne!(
                        after[&("note".into(), note.clone())],
                        before_derived[&("note".into(), note)]
                    );
                    assert!(lib
                        .search("newly indexed machine replacement")?
                        .iter()
                        .any(|x| x.id == id));
                    lib.verify_index()?;
                    let exact = oracle(&lib)?;
                    lib.rebuild_index()?;
                    assert_eq!(oracle(&lib)?, exact);
                    Ok(())
                })
            })
        })
    }
}

#[cfg(test)]
mod epub_index_tests {
    use super::*;
    fn fixture_epub(path: &Path) -> Result<()> {
        use zip::{write::SimpleFileOptions, CompressionMethod, ZipWriter};
        let mut zip = ZipWriter::new(File::create(path)?);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
        let package = r#"<package xmlns="http://www.idpf.org/2007/opf" xmlns:dc="http://purl.org/dc/elements/1.1/"><metadata><dc:title>Native research book</dc:title><dc:creator>Author</dc:creator></metadata><manifest><item id="c2" href="chapter2.xhtml" media-type="application/xhtml+xml"/><item id="c1" href="chapter1.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="c1"/><itemref idref="c2"/></spine></package>"#;
        for (name,value) in [
            ("mimetype","application/epub+zip"),
            ("META-INF/container.xml",r#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OPS/book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#),
            ("OPS/book.opf",package),
            ("OPS/chapter1.xhtml","<html><body><h1>First</h1><p>epubchapteralpha unique scientific evidence</p><script>hiddenbadmarker</script></body></html>"),
            ("OPS/chapter2.xhtml","<html><body><h1>Second</h1><p>第二章节研究结论 epubchapterbeta</p></body></html>"),
        ] {
            zip.start_file(name,opts)?;
            zip.write_all(value.as_bytes())?;
        }
        zip.finish()?;
        Ok(())
    }
    fn epub_query(text: &str) -> SearchQuery {
        SearchQuery {
            text: text.into(),
            kinds: vec![SearchKind::EpubChapter],
            ..Default::default()
        }
    }
    #[test]
    fn epub_fulltext_source_anchor_independent_import_rebuild_and_v6_selective_upgrade(
    ) -> Result<()> {
        negative::with_test_setting(false, || -> Result<()> {
            let td = tempfile::tempdir()?;
            let root = td.path().join("lib");
            let epub = td.path().join("source.epub");
            fixture_epub(&epub)?;
            let bytes = fs::read(&epub)?;
            let mut lib = Library::open(&root)?;
            let plain = lib.create("unaffected plain title")?;
            let id = lib.create("Native EPUB")?;
            lib.add_attachment(&id, &epub)?;
            let a = lib.load(&id)?.attachments[0].clone();
            let first = lib.search_advanced(&epub_query("epubchapteralpha"))?;
            assert_eq!(first.len(), 1);
            let hit = &first[0];
            assert_eq!(hit.item_id, id);
            assert_eq!(hit.kind, SearchKind::EpubChapter);
            assert_eq!(hit.attachment_id.as_deref(), Some(a.id.as_str()));
            assert!(hit.page.is_none());
            assert_eq!(hit.source_id, format!("{}:v{}:c1", a.id, a.version));
            assert_eq!(
                hit.anchor,
                Some(serde_json::json!({
                    "kind":"epub_chapter","attachment_version":a.version,
                    "attachment_sha256":a.sha256,"chapter":1,"path":"OPS/chapter1.xhtml"
                }))
            );
            let second = lib.search_advanced(&epub_query("第二章节研究结论"))?;
            assert_eq!(second.len(), 1);
            assert_eq!(second[0].anchor.as_ref().unwrap()["chapter"], 2);
            assert!(lib.search("hiddenbadmarker")?.is_empty());
            assert!(lib.index_status()?.complete);
            assert_eq!(fs::read(lib.attachment_path(&id, &a.id)?)?, bytes);
            lib.verify_unit(&id)?;
            lib.verify_index()?;
            let archive = td.path().join("book.lit");
            lib.export_lit(&id, &archive)?;
            let mut recovered = Library::open(td.path().join("recovered"))?;
            assert_eq!(recovered.import_lit(&archive)?, id);
            assert_eq!(
                recovered.search_advanced(&epub_query("epubchapteralpha"))?,
                first
            );
            recovered.rebuild_index()?;
            recovered.verify_index()?;
            assert_eq!(
                recovered.search_advanced(&epub_query("第二章节研究结论"))?,
                second
            );
            assert_eq!(fs::read(recovered.attachment_path(&id, &a.id)?)?, bytes);
            drop(recovered);
            // Same original authority; simulate a clean old v6 projection
            // which had only filename attachment docs, not chapter rows.
            let db = Connection::open(root.join("library.sqlite"))?;
            let plain_row: i64 = db.query_row(
                "SELECT rowid FROM search_docs WHERE unit_id=?1 AND kind='metadata'",
                [&plain],
                |r| r.get(0),
            )?;
            drop(db);
            drop(lib);
            let db = Connection::open(root.join("library.sqlite"))?;
            let tx = db.unchecked_transaction()?;
            for table in ["search_fts", "search_trigram"] {
                tx.execute(&format!("DELETE FROM {table} WHERE rowid IN (SELECT rowid FROM search_docs WHERE kind='epub_chapter')"),[])?;
            }
            tx.execute("DELETE FROM search_docs WHERE kind='epub_chapter'", [])?;
            tx.execute_batch("PRAGMA user_version=6")?;
            tx.commit()?;
            drop(db);
            let reader = LibraryReader::open(&root)?;
            assert_eq!(
                reader.search_advanced(&epub_query("epubchapteralpha"))?,
                first,
                "old schema read-only must rebuild in memory, not silently miss chapters"
            );
            let mut lib = Library::open_metadata_ready(&root)?;
            let status = lib.index_status()?;
            assert_eq!(status.pending, 1);
            assert!(!status.complete);
            assert!(lib
                .search_advanced(&epub_query("epubchapteralpha"))?
                .is_empty());
            assert!(lib.complete_index_step(1)?.complete);
            assert_eq!(lib.search_advanced(&epub_query("epubchapteralpha"))?, first);
            assert_eq!(
                lib.search_advanced(&epub_query("第二章节研究结论"))?,
                second
            );
            let db = read_only_db(&root)?;
            assert_eq!(
                db.query_row(
                    "SELECT rowid FROM search_docs WHERE unit_id=?1 AND kind='metadata'",
                    [&plain],
                    |r| r.get::<_, i64>(0)
                )?,
                plain_row
            );
            assert_eq!(
                db.query_row("PRAGMA user_version", [], |r| r.get::<_, i64>(0))?,
                INDEX_SCHEMA_VERSION
            );
            drop(db);
            lib.verify_index()?;
            lib.verify_unit(&id)?;
            Ok(())
        })
    }

    #[test]
    fn verified_epub_derived_warning_degrades_search_not_authority_and_corrupt_source_blocks_sync(
    ) -> Result<()> {
        negative::with_test_setting(false, || -> Result<()> {
            let td = tempfile::tempdir()?;
            let root = td.path().join("lib");
            let bad = td.path().join("malformed.epub");
            let original = b"not a zip; genuine immutable bytes";
            fs::write(&bad, original)?;
            let mut lib = Library::open(&root)?;
            let bad_id = lib.create("malformed EPUB")?;
            let good_id = lib.create("other recoverable unit")?;
            lib.add_note(&good_id, "independent authority")?;
            lib.add_attachment(&bad_id, &bad)?;
            let a = lib.load(&bad_id)?.attachments[0].clone();
            let status = lib.index_status()?;
            assert_eq!(status.pending, 0);
            assert!(!status.complete);
            assert!(lib.projection_has_only_verified_derived_epub_warnings()?);
            let mut ids = vec![bad_id.clone(), good_id.clone()];
            ids.sort();
            assert_eq!(lib.list_authoritative_unit_ids_for_recovery()?, ids);
            assert_eq!(lib.list_unit_ids()?, ids);
            let report = lib.refresh_projection(false)?;
            assert!(report
                .warnings
                .iter()
                .all(|w| is_verified_derived_epub_warning(w)));
            assert!(
                lib.rebuild_index().is_err(),
                "degraded text projection not complete"
            );
            assert_eq!(lib.list_unit_ids()?, ids);
            // Delete only disposable projection and exercise the staged
            // public completion path: warning cache must match committed
            // degraded projection as soon as completion returns.
            drop(lib);
            fs::remove_file(root.join("library.sqlite"))?;
            fs::remove_file(root.join(GENERATION_FILE))?;
            let mut lib = Library::open_metadata_ready(&root)?;
            assert_eq!(lib.index_status()?.pending, 2);
            assert!(lib.warnings().is_empty());
            let status = lib.complete_index_step(2)?;
            assert_eq!(status.pending, 0);
            assert!(!status.complete);
            assert!(!lib.warnings().is_empty());
            assert!(lib
                .warnings()
                .iter()
                .all(|w| is_verified_derived_epub_warning(w)));
            assert_eq!(lib.list_unit_ids()?, ids);
            // A missing authoritative directory cannot be excused by a derived
            // warning; independent enumeration still recovers other good IDs.
            let good_path = lib.unit_path(&good_id)?;
            let moved = td.path().join("moved-good");
            fs::rename(&good_path, &moved)?;
            assert!(lib.list_unit_ids().is_err());
            assert_eq!(
                lib.list_authoritative_unit_ids_for_recovery()?,
                vec![bad_id.clone()]
            );
            fs::rename(&moved, &good_path)?;
            assert_eq!(lib.list_unit_ids()?, ids);
            // Source corruption must not become a verified-derived warning.
            let path = lib.attachment_path(&bad_id, &a.id)?;
            let mut perm = fs::metadata(&path)?.permissions();
            perm.set_readonly(false);
            fs::set_permissions(&path, perm)?;
            fs::write(&path, b"tampered original EPUB source")?;
            let report = lib.refresh_projection(true)?;
            assert!(report
                .warnings
                .iter()
                .any(|w| w.contains("source integrity") && !is_verified_derived_epub_warning(w)));
            assert!(!lib.projection_has_only_verified_derived_epub_warnings()?);
            assert!(lib.list_unit_ids().is_err());
            assert!(lib.verify_unit(&bad_id).is_err());
            assert_eq!(
                lib.list_authoritative_unit_ids_for_recovery()?,
                ids,
                "recovery enumeration verifies heads but does not pretend corrupt media is healthy"
            );
            fs::write(&path, original)?;
            lib.refresh_projection(true)?;
            assert!(lib.projection_has_only_verified_derived_epub_warnings()?);
            assert_eq!(lib.list_unit_ids()?, ids);
            lib.verify_unit(&bad_id)?;
            Ok(())
        })
    }
}

#[cfg(test)]
mod initial_projection_tests;
