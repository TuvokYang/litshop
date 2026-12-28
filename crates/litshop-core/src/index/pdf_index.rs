//! Durable exact-source PDF extraction tasks in the consolidated local
//! page cache. The primary projection dirty marker MUST precede each cache
//! transaction; cache unit-generation then makes startup reconciliation
//! deterministic. No multi-database WAL atomicity is assumed.
use super::*;
mod incremental;

const FORMAT: u32 = 1;
const MAX_PAGES: u32 = 1_000_000;
const MAX_BATCH_PAGES: usize = 64;
const MAX_BATCH_TEXT: usize = 16 * 1024 * 1024;
const MAX_SOURCE_TEXT: u64 = 64 * 1024 * 1024;
#[cfg(test)]
thread_local! {static FAIL_AFTER_CACHE:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};static FAIL_BEFORE_CACHE:std::cell::Cell<bool>=const{std::cell::Cell::new(false)};}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PdfIndexOcrOptions {
    pub engine: String,
    pub languages: Vec<String>,
    pub dpi: u16,
    pub force: bool,
    pub page_segmentation_mode: u8,
    pub min_native_text_chars: usize,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PdfIndexOptions {
    pub reader: String,
    pub ocr: Option<PdfIndexOcrOptions>,
}
impl PdfIndexOptions {
    fn validate(&self) -> Result<()> {
        ensure!(
            !self.reader.trim().is_empty()
                && self.reader.len() <= 512
                && !self.reader.chars().any(char::is_control),
            "invalid PDF reader identity"
        );
        if let Some(o) = &self.ocr {
            ensure!(
                !o.engine.trim().is_empty()
                    && o.engine.len() <= 512
                    && !o.engine.chars().any(char::is_control),
                "invalid OCR engine identity"
            );
            ensure!(
                !o.languages.is_empty()
                    && o.languages.len() <= 8
                    && o.languages.iter().all(|l| (1..=32).contains(&l.len())
                        && l.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')),
                "invalid OCR language options"
            );
            ensure!(
                (72..=600).contains(&o.dpi)
                    && (3..=13).contains(&o.page_segmentation_mode)
                    && (1..=1024).contains(&o.min_native_text_chars),
                "invalid OCR policy"
            );
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PdfPageReceiptKind {
    NativeText,
    OcrText,
    VerifiedEmpty,
    PendingOcr,
    RuntimeUnavailable,
}
impl PdfPageReceiptKind {
    fn terminal(self) -> bool {
        matches!(self, Self::NativeText | Self::OcrText | Self::VerifiedEmpty)
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PdfPageReceipt {
    pub page: u32,
    pub text: String,
    pub kind: PdfPageReceiptKind,
    pub extractor: String,
}
impl PdfPageReceipt {
    fn validate(&self, task: &Task) -> Result<()> {
        ensure!(
            self.page > 0
                && self.page <= task.page_count
                && self.text.len() <= MAX_BATCH_TEXT
                && !self.extractor.trim().is_empty()
                && self.extractor.len() <= 512
                && !self.extractor.chars().any(char::is_control),
            "invalid PDF page receipt"
        );
        ensure!(
            !crate::ocr_corrections::is_corrected_extractor(&self.extractor),
            "machine receipt cannot impersonate authoritative human correction"
        );
        match self.kind {
            PdfPageReceiptKind::NativeText => {
                ensure!(
                    !self.text.trim().is_empty() && self.extractor == task.options.reader,
                    "native text receipt does not match reader provenance"
                );
                if let Some(o) = &task.options.ocr {
                    ensure!(
                        !o.force
                            && self.text.chars().filter(|c| c.is_alphanumeric()).count()
                                >= o.min_native_text_chars,
                        "native receipt does not meet declared OCR policy"
                    );
                }
            }
            PdfPageReceiptKind::OcrText => {
                let o = task
                    .options
                    .ocr
                    .as_ref()
                    .context("OCR receipt needs declared OCR policy")?;
                let engine = o.engine.split(":sha256:").next().unwrap_or(&o.engine);
                ensure!(
                    !self.text.trim().is_empty()
                        && self.extractor == format!("{engine}:{}", o.languages.join("+")),
                    "OCR receipt text/provenance does not match declared policy"
                );
            }
            PdfPageReceiptKind::VerifiedEmpty => {
                let reader = task.options.reader.split(':').next().unwrap_or("");
                ensure!(
                    self.text.is_empty()
                        && self.extractor
                            == format!(
                                "{reader}:verified-empty:zero_objects_zero_annotations_white_raster"
                            ),
                    "blank PDF page needs explicit renderer proof"
                );
            }
            PdfPageReceiptKind::PendingOcr | PdfPageReceiptKind::RuntimeUnavailable => ensure!(
                self.text.is_empty(),
                "pending PDF page cannot claim extracted text"
            ),
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PdfIndexCursor {
    pub unit_id: String,
    pub unit_revision: u64,
    pub attachment_id: String,
    pub attachment_version: u64,
    pub attachment_sha256: String,
    pub source_bytes: u64,
    pub page_count: u32,
    pub next_page: u32,
    pub task_id: String,
    pub options: PdfIndexOptions,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PdfIndexProgress {
    pub coverage: SourceCoverage,
    pub next: Option<PdfIndexCursor>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct Task {
    format: u32,
    unit_id: String,
    attachment_id: String,
    attachment_version: u64,
    attachment_sha256: String,
    source_bytes: u64,
    page_count: u32,
    options: PdfIndexOptions,
    seed: String,
    sequence: u64,
}
impl Task {
    fn new(
        m: &UnitManifest,
        a: &Attachment,
        page_count: u32,
        options: PdfIndexOptions,
    ) -> Result<Self> {
        ensure!(
            (1..=MAX_PAGES).contains(&page_count),
            "PDF page count outside index limit"
        );
        options.validate()?;
        Ok(Self {
            format: FORMAT,
            unit_id: m.id.clone(),
            attachment_id: a.id.clone(),
            attachment_version: a.version,
            attachment_sha256: a.sha256.clone(),
            source_bytes: a.size,
            page_count,
            options,
            seed: Uuid::new_v4().to_string(),
            sequence: 0,
        })
    }
    fn validate(&self, id: &str, a: &Attachment) -> Result<()> {
        ensure!(
            self.format == FORMAT
                && self.unit_id == id
                && self.attachment_id == a.id
                && self.attachment_version == a.version
                && self.attachment_sha256 == a.sha256
                && self.source_bytes == a.size
                && (1..=MAX_PAGES).contains(&self.page_count)
                && validate_id(&self.seed).is_ok(),
            "stale or damaged PDF task identity"
        );
        self.options.validate()
    }
    fn token(&self, revision: u64) -> String {
        hex::encode(Sha256::digest(
            format!(
                "lit-pdf-index-v1:{}:{}:{}",
                self.seed, self.sequence, revision
            )
            .as_bytes(),
        ))
    }
}
pub(super) struct TaskView {
    task: Task,
    receipts: BTreeMap<u32, PdfPageReceipt>,
}
impl TaskView {
    pub(super) fn page_count(&self) -> u32 {
        self.task.page_count
    }
    pub(super) fn terminal_pages(&self) -> Vec<PageText> {
        self.receipts
            .values()
            .filter(|p| p.kind.terminal())
            .map(|p| PageText {
                attachment_id: self.task.attachment_id.clone(),
                attachment_version: self.task.attachment_version,
                page: p.page,
                text: p.text.clone(),
                extractor: p.extractor.clone(),
            })
            .collect()
    }
    fn corrected_pages(&self, m: &UnitManifest) -> BTreeSet<u32> {
        m.ocr_corrections
            .iter()
            .filter(|c| {
                c.attachment_id == self.task.attachment_id
                    && c.attachment_version == self.task.attachment_version
                    && c.source_sha256 == self.task.attachment_sha256
                    && c.page <= self.task.page_count
                    && !c.corrected_text.trim().is_empty()
            })
            .map(|c| c.page)
            .collect()
    }
    fn resolved(&self, page: u32, corrected: &BTreeSet<u32>) -> bool {
        corrected.contains(&page) || self.receipts.get(&page).is_some_and(|r| r.kind.terminal())
    }
    pub(super) fn is_complete(&self, m: &UnitManifest) -> bool {
        let corrected = self.corrected_pages(m);
        !m.ocr_corrections.iter().any(|c| {
            c.attachment_id == self.task.attachment_id
                && c.attachment_version == self.task.attachment_version
                && c.page > self.task.page_count
        }) && (1..=self.task.page_count).all(|p| self.resolved(p, &corrected))
    }
    pub(super) fn pending_detail(&self, m: &UnitManifest) -> String {
        let corrected = self.corrected_pages(m);
        let mut missing = 0;
        let mut pending = 0;
        let mut unavailable = 0;
        for p in 1..=self.task.page_count {
            if self.resolved(p, &corrected) {
                continue;
            }
            match self.receipts.get(&p).map(|r| r.kind) {
                None => missing += 1,
                Some(PdfPageReceiptKind::RuntimeUnavailable) => unavailable += 1,
                _ => pending += 1,
            }
        }
        format!(
            "PDF page receipts incomplete: {missing} not extracted, {pending} pending OCR, {unavailable} runtime unavailable"
        )
    }
    pub(super) fn cursor(&self, m: &UnitManifest) -> Option<PdfIndexCursor> {
        let corrected = self.corrected_pages(m);
        let next_page = (1..=self.task.page_count)
            .find(|p| !self.receipts.contains_key(p) && !corrected.contains(p))
            .or_else(|| (1..=self.task.page_count).find(|p| !self.resolved(*p, &corrected)))?;
        Some(PdfIndexCursor {
            unit_id: m.id.clone(),
            unit_revision: m.revision,
            attachment_id: self.task.attachment_id.clone(),
            attachment_version: self.task.attachment_version,
            attachment_sha256: self.task.attachment_sha256.clone(),
            source_bytes: self.task.source_bytes,
            page_count: self.task.page_count,
            next_page,
            task_id: self.task.token(m.revision),
            options: self.task.options.clone(),
        })
    }
}
pub(super) fn install_schema(db: &Connection) -> Result<()> {
    db.execute_batch("
      CREATE TABLE IF NOT EXISTS pdf_index_tasks(unit_id TEXT NOT NULL,attachment_id TEXT NOT NULL,attachment_version INTEGER NOT NULL,payload BLOB NOT NULL,payload_sha256 TEXT NOT NULL,PRIMARY KEY(unit_id,attachment_id,attachment_version));
      CREATE TABLE IF NOT EXISTS pdf_index_receipts(unit_id TEXT NOT NULL,attachment_id TEXT NOT NULL,attachment_version INTEGER NOT NULL,page INTEGER NOT NULL CHECK(page>0),payload BLOB NOT NULL,payload_sha256 TEXT NOT NULL,PRIMARY KEY(unit_id,attachment_id,attachment_version,page),
      FOREIGN KEY(unit_id,attachment_id,attachment_version) REFERENCES pdf_index_tasks(unit_id,attachment_id,attachment_version) ON DELETE CASCADE);
      PRAGMA user_version=2;
    ")?;
    Ok(())
}
fn checked_payload<T: serde::de::DeserializeOwned>(
    raw: Vec<u8>,
    sha: String,
    limit: u64,
) -> Result<T> {
    ensure!(
        raw.len() as u64 <= limit && hex::encode(Sha256::digest(&raw)) == sha,
        "PDF receipt/task payload checksum mismatch"
    );
    Ok(serde_json::from_slice(&raw)?)
}
fn read_task_db(db: &Connection, id: &str, a: &Attachment) -> Result<Option<TaskView>> {
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < 2 {
        return Ok(None);
    }
    let raw:Option<(Option<Vec<u8>>,String)>=db.query_row("SELECT CASE WHEN length(payload)<=65536 THEN payload ELSE NULL END,payload_sha256 FROM pdf_index_tasks WHERE unit_id=?1 AND attachment_id=?2 AND attachment_version=?3",params![id,a.id,a.version],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
    let Some((raw, sha)) = raw else {
        return Ok(None);
    };
    let task: Task = checked_payload(raw.context("PDF task payload exceeds limit")?, sha, 65536)?;
    task.validate(id, a)?;
    let mut q=db.prepare("SELECT page,CASE WHEN length(payload)<=?4 THEN payload ELSE NULL END,payload_sha256 FROM pdf_index_receipts WHERE unit_id=?1 AND attachment_id=?2 AND attachment_version=?3 ORDER BY page")?;
    let mut rows = q.query(params![
        id,
        a.id,
        a.version,
        (MAX_BATCH_TEXT * 6 + 4096) as u64
    ])?;
    let mut receipts = BTreeMap::new();
    let mut total = 0u64;
    while let Some(row) = rows.next()? {
        let page: u32 = row.get(0)?;
        let r: PdfPageReceipt = checked_payload(
            row.get::<_, Option<Vec<u8>>>(1)?
                .context("PDF receipt payload exceeds limit")?,
            row.get(2)?,
            (MAX_BATCH_TEXT * 6 + 4096) as u64,
        )?;
        r.validate(&task)?;
        ensure!(
            r.page == page && receipts.len() < task.page_count as usize,
            "PDF receipt page closure mismatch"
        );
        total = total
            .checked_add(r.text.len() as u64)
            .context("PDF receipt text size overflow")?;
        ensure!(
            total <= MAX_SOURCE_TEXT,
            "PDF aggregate receipt text exceeds projection budget"
        );
        ensure!(
            receipts.insert(page, r).is_none(),
            "duplicate PDF page receipt"
        );
    }
    Ok(Some(TaskView { task, receipts }))
}
pub(super) fn read_task(root: &Path, id: &str, a: &Attachment) -> Result<Option<TaskView>> {
    if a.media_type != "application/pdf" {
        return Ok(None);
    }
    let Some(db) = cache_db(root, false)? else {
        return Ok(None);
    };
    with_search_snapshot(&db, |snapshot| read_task_db(snapshot, id, a))
}
/// Remove only tasks whose exact attachment version no longer belongs to
/// the current authoritative unit. Called after native dirty intent and
/// before projecting that revision; no original or correction is removed.
pub(super) fn prune_obsolete(root: &Path, m: &UnitManifest) -> Result<()> {
    let Ok(Some(db)) = cache_db(root, false) else {
        return Ok(());
    };
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < 2 {
        return Ok(());
    }
    let mut q = db
        .prepare("SELECT attachment_id,attachment_version FROM pdf_index_tasks WHERE unit_id=?1")?;
    let keys = q
        .query_map([&m.id], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, u64>(1)?))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(q);
    drop(db);
    let stale = keys
        .into_iter()
        .filter(|(aid, version)| {
            m.deleted
                || !m.attachments.iter().any(|a| {
                    a.id == *aid && a.version == *version && a.media_type == "application/pdf"
                })
        })
        .collect::<Vec<_>>();
    if stale.is_empty() {
        return Ok(());
    }
    let mut db = cache_db(root, true)?.context("PDF task cache unavailable")?;
    let tx = db.transaction()?;
    for (aid, version) in stale {
        tx.execute("DELETE FROM pdf_index_receipts WHERE unit_id=?1 AND attachment_id=?2 AND attachment_version=?3",params![m.id,aid,version])?;
        tx.execute("DELETE FROM pdf_index_tasks WHERE unit_id=?1 AND attachment_id=?2 AND attachment_version=?3",params![m.id,aid,version])?;
    }
    bump_generation(&tx, &m.id)?;
    tx.commit()?;
    Ok(())
}
fn bump_generation(db: &Connection, id: &str) -> Result<()> {
    db.execute("INSERT INTO unit_generation(unit_id,generation) VALUES(?1,1) ON CONFLICT(unit_id) DO UPDATE SET generation=generation+1",[id])?;
    Ok(())
}
fn save_task(db: &Connection, t: &Task) -> Result<()> {
    let raw = serde_json::to_vec(t)?;
    let sha = hex::encode(Sha256::digest(&raw));
    db.execute("INSERT INTO pdf_index_tasks(unit_id,attachment_id,attachment_version,payload,payload_sha256) VALUES(?1,?2,?3,?4,?5) ON CONFLICT(unit_id,attachment_id,attachment_version) DO UPDATE SET payload=excluded.payload,payload_sha256=excluded.payload_sha256",params![t.unit_id,t.attachment_id,t.attachment_version,raw,sha])?;
    Ok(())
}
fn save_receipt(db: &Connection, t: &Task, r: &PdfPageReceipt) -> Result<()> {
    let raw = serde_json::to_vec(r)?;
    let sha = hex::encode(Sha256::digest(&raw));
    db.execute("INSERT INTO pdf_index_receipts(unit_id,attachment_id,attachment_version,page,payload,payload_sha256) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(unit_id,attachment_id,attachment_version,page) DO UPDATE SET payload=excluded.payload,payload_sha256=excluded.payload_sha256",params![t.unit_id,t.attachment_id,t.attachment_version,r.page,raw,sha])?;
    Ok(())
}
fn delete_task(db: &Connection, id: &str, a: &Attachment) -> Result<()> {
    db.execute("DELETE FROM pdf_index_receipts WHERE unit_id=?1 AND attachment_id=?2 AND attachment_version=?3",params![id,a.id,a.version])?;
    db.execute("DELETE FROM pdf_index_tasks WHERE unit_id=?1 AND attachment_id=?2 AND attachment_version=?3",params![id,a.id,a.version])?;
    Ok(())
}
fn attachment<'a>(m: &'a UnitManifest, id: &str, version: u64) -> Result<&'a Attachment> {
    ensure!(!m.deleted, "PDF unit is deleted");
    let a = m
        .attachments
        .iter()
        .find(|a| a.id == id && a.version == version)
        .context("PDF attachment version not found")?;
    ensure!(a.media_type == "application/pdf", "attachment is not PDF");
    Ok(a)
}
fn compatible_receipt(r: &PdfPageReceipt, old: &Task, new: &Task) -> bool {
    if old.options.reader != new.options.reader || old.page_count != new.page_count {
        return false;
    }
    match r.kind {
        PdfPageReceiptKind::VerifiedEmpty => true,
        PdfPageReceiptKind::NativeText => new.options.ocr.as_ref().is_none_or(|o| {
            !o.force
                && r.text.chars().filter(|c| c.is_alphanumeric()).count() >= o.min_native_text_chars
        }),
        PdfPageReceiptKind::OcrText => old.options.ocr == new.options.ocr,
        PdfPageReceiptKind::PendingOcr | PdfPageReceiptKind::RuntimeUnavailable => false,
    }
}
impl Library {
    fn ensure_pdf_target_projection(&mut self, m: &UnitManifest) -> Result<()> {
        if !projection_state(&self.db, &m.id)?
            .is_some_and(|p| p.complete && p.revision == m.revision)
        {
            self.begin_mutation()?;
            self.project(m)?;
        }
        Ok(())
    }
    pub fn start_pdf_index(
        &mut self,
        id: &str,
        attachment_id: &str,
        version: u64,
        page_count: u32,
        options: PdfIndexOptions,
    ) -> Result<Option<PdfIndexCursor>> {
        open_refresh(&mut self.db, &self.root, true)?;
        let m = self.load(id)?;
        self.ensure_pdf_target_projection(&m)?;
        let a = attachment(&m, attachment_id, version)?;
        source_coverage::verify_source(&self.unit_path(id)?, a)?;
        let task = Task::new(&m, a, page_count, options)?;
        let old = read_task(&self.root, id, a)?;
        if let Some(old) = &old {
            ensure!(
                old.task.page_count == page_count,
                "PDF runtime reported a different page count; explicit reset required"
            );
            if old.task.options == task.options {
                let next = old.cursor(&m);
                if next.is_none() {
                    let coverage = self
                        .source_coverage(id)?
                        .into_iter()
                        .find(|r| r.attachment_id == a.id)
                        .context("PDF task coverage missing")?;
                    ensure!(
                        old.is_complete(&m)
                            && coverage.state == SourceCoverageState::Complete
                            && coverage.verified_source,
                        "PDF task has no pending cursor but coverage incomplete; review/reset derived cache"
                    );
                }
                return Ok(next);
            }
        }
        let mut receipts = BTreeMap::new();
        if let Some(old) = old {
            for (page, r) in old.receipts {
                if compatible_receipt(&r, &old.task, &task) {
                    receipts.insert(page, r);
                }
            }
        }
        let view = TaskView {
            task: task.clone(),
            receipts,
        };
        let next = view.cursor(&m);
        self.begin_mutation()?;
        let mut db = cache_db(&self.root, true)?.context("PDF receipt cache unavailable")?;
        let tx = db.transaction()?;
        delete_task(&tx, id, a)?;
        save_task(&tx, &task)?;
        for r in view.receipts.values() {
            save_receipt(&tx, &task, r)?;
        }
        bump_generation(&tx, id)?;
        tx.commit()?;
        drop(db);
        self.project(&m)?;
        if next.is_none() {
            let coverage = self
                .source_coverage(id)?
                .into_iter()
                .find(|r| r.attachment_id == a.id)
                .context("PDF task coverage missing")?;
            ensure!(
                view.is_complete(&m)
                    && coverage.state == SourceCoverageState::Complete
                    && coverage.verified_source,
                "PDF task coverage incomplete despite no remaining cursor"
            );
        }
        Ok(next)
    }
    pub fn prepare_pdf_index(
        &mut self,
        id: &str,
        attachment_id: &str,
        version: u64,
        page_count: u32,
        options: PdfIndexOptions,
    ) -> Result<Option<PdfIndexCursor>> {
        self.start_pdf_index(id, attachment_id, version, page_count, options)
    }
    /// Enumerate active tasks only for current exact native attachments.
    /// Unstarted PDFs (e.g. no PDFium runtime) remain extraction-pending
    /// coverage, not fabricated page counts.
    pub fn pending_pdf_indexes(&self) -> Result<Vec<PdfIndexCursor>> {
        ensure!(
            !generation(&self.db)?.dirty,
            "reconcile PDF projection before reading its cursor"
        );
        let Some(db) = cache_db(&self.root, false)? else {
            return Ok(vec![]);
        };
        let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
        if version < 2 {
            return Ok(vec![]);
        }
        let mut q=db.prepare("SELECT unit_id,attachment_id,attachment_version FROM pdf_index_tasks ORDER BY unit_id,attachment_id,attachment_version")?;
        let keys = q
            .query_map([], |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, u64>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        drop(q);
        let mut out = vec![];
        for (id, aid, ver) in keys {
            let m = match fs::symlink_metadata(self.root.join("units").join(&id)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e.into()),
                Ok(_) => self.load(&id)?,
            };
            let Ok(a) = attachment(&m, &aid, ver) else {
                continue;
            };
            if !projection_state(&self.db, &id)?
                .is_some_and(|p| p.complete && p.revision == m.revision)
            {
                continue;
            }
            if let Some(v) = read_task_db(&db, &id, a)? {
                if let Some(c) = v.cursor(&m) {
                    let projected = self
                        .source_coverage(&m.id)?
                        .into_iter()
                        .find(|r| r.attachment_id == a.id)
                        .context("PDF coverage missing")?;
                    ensure!(
                        projected.verified_source
                            && projected
                                .continuation
                                .as_ref()
                                .and_then(|v| v.get("task_id"))
                                .and_then(|v| v.as_str())
                                == Some(c.task_id.as_str())
                            && projected
                                .continuation
                                .as_ref()
                                .and_then(|v| v.get("next_page"))
                                .and_then(|v| v.as_u64())
                                == Some(c.next_page as u64),
                        "PDF cache and searchable projection cursor differ; reconcile/index reset"
                    );
                    out.push(c);
                }
            }
        }
        Ok(out)
    }
    pub fn pdf_index_batch_limit(&self, expected: &PdfIndexCursor, max: u32) -> Result<u32> {
        ensure!(
            max > 0 && max <= MAX_BATCH_PAGES as u32,
            "PDF batch limit must be 1..64"
        );
        ensure!(
            !generation(&self.db)?.dirty,
            "reconcile PDF projection before reading batch"
        );
        let m = self.load(&expected.unit_id)?;
        let a = attachment(&m, &expected.attachment_id, expected.attachment_version)?;
        let view = read_task(&self.root, &m.id, a)?.context("PDF task missing")?;
        ensure!(
            view.cursor(&m).as_ref() == Some(expected),
            "stale PDF task cursor"
        );
        let corrected = view.corrected_pages(&m);
        let mut count = 0;
        for page in expected.next_page..=view.task.page_count {
            if count == max || view.resolved(page, &corrected) {
                break;
            }
            count += 1;
        }
        ensure!(count > 0, "PDF cursor has no unresolved page");
        Ok(count)
    }
    pub fn advance_pdf_index(
        &mut self,
        expected: &PdfIndexCursor,
        receipts: &[PdfPageReceipt],
    ) -> Result<PdfIndexProgress> {
        ensure!(
            !receipts.is_empty() && receipts.len() <= MAX_BATCH_PAGES,
            "PDF receipt batch must have 1..64 pages"
        );
        let total = receipts.iter().try_fold(0usize, |n, p| {
            n.checked_add(p.text.len())
                .context("PDF batch text overflow")
        })?;
        ensure!(
            total <= MAX_BATCH_TEXT,
            "PDF receipt batch exceeds 16MiB text budget"
        );
        open_refresh(&mut self.db, &self.root, true)?;
        let m = self.load(&expected.unit_id)?;
        self.ensure_pdf_target_projection(&m)?;
        let a = attachment(&m, &expected.attachment_id, expected.attachment_version)?;
        let mut view = read_task(&self.root, &m.id, a)?.context("PDF index task missing")?;
        ensure!(
            view.cursor(&m).as_ref() == Some(expected),
            "stale PDF task cursor; inspect current task"
        );
        if let Err(e) = source_coverage::verify_source(&self.unit_path(&m.id)?, a) {
            self.begin_mutation()?;
            let mut db = cache_db(&self.root, true)?.context("PDF cache unavailable")?;
            let tx = db.transaction()?;
            delete_task(&tx, &m.id, a)?;
            bump_generation(&tx, &m.id)?;
            tx.commit()?;
            drop(db);
            self.project(&m)?;
            return Err(e.context("PDF source changed; obsolete task invalidated"));
        }
        let before = incremental::capture(self, &m, a, &view).ok().flatten();
        let corrected = view.corrected_pages(&m);
        let mut changed = vec![];
        for (i, r) in receipts.iter().enumerate() {
            ensure!(
                r.page
                    == expected
                        .next_page
                        .checked_add(i as u32)
                        .context("PDF page ordinal overflow")?,
                "PDF receipts must be contiguous from exact cursor"
            );
            r.validate(&view.task)?;
            if view.resolved(r.page, &corrected) {
                continue;
            }
            if view.receipts.get(&r.page) == Some(r) {
                continue;
            }
            changed.push(r.clone());
            view.receipts.insert(r.page, r.clone());
        }
        let total = view.receipts.values().try_fold(0u64, |n, r| {
            n.checked_add(r.text.len() as u64)
                .context("PDF aggregate text overflow")
        })?;
        ensure!(
            total <= MAX_SOURCE_TEXT,
            "PDF source exceeds 64MiB aggregate derived text budget; prior receipts retained"
        );
        if !changed.is_empty() {
            view.task.sequence = view
                .task
                .sequence
                .checked_add(1)
                .context("PDF task sequence overflow")?;
            self.begin_mutation()?;
            let mut db = cache_db(&self.root, true)?.context("PDF cache unavailable")?;
            let tx = db.transaction()?;
            save_task(&tx, &view.task)?;
            for r in &changed {
                save_receipt(&tx, &view.task, r)?;
            }
            bump_generation(&tx, &m.id)?;
            #[cfg(test)]
            ensure!(
                !FAIL_BEFORE_CACHE.with(|v| v.replace(false)),
                "injected PDF cache rollback"
            );
            tx.commit()?;
            drop(db);
            #[cfg(test)]
            ensure!(
                !FAIL_AFTER_CACHE.with(|v| v.replace(false)),
                "injected cache committed before projection"
            );
            let appended = if let Some(before) = &before {
                incremental::publish(self, &m, a, before, &view, &changed)?
            } else {
                false
            };
            if !appended {
                self.project(&m)?;
            }
        }
        let coverage = self
            .source_coverage(&m.id)?
            .into_iter()
            .find(|r| r.attachment_id == a.id)
            .context("PDF coverage missing")?;
        Ok(PdfIndexProgress {
            coverage,
            next: view.cursor(&m),
        })
    }
    pub fn reset_pdf_index(&mut self, id: &str, attachment_id: &str, version: u64) -> Result<()> {
        let m = self.load(id)?;
        let a = attachment(&m, attachment_id, version)?;
        let legacy = read_page_cache(&self.root, id, a);
        self.begin_mutation()?;
        let mut db = cache_db(&self.root, true)?.context("PDF cache unavailable")?;
        let tx = db.transaction()?;
        delete_task(&tx, id, a)?;
        // Preserve validated legacy-only correction markers. An explicit
        // derived reset may discard a corrupt (not authoritative) payload.
        if let Ok(Some(mut legacy)) = legacy {
            legacy
                .pages
                .retain(|p| crate::ocr_corrections::is_corrected_extractor(&p.extractor));
            legacy.expected_page_count = None;
            let raw = serde_json::to_vec(&legacy)?;
            let sha = hex::encode(Sha256::digest(&raw));
            tx.execute("INSERT INTO page_cache(unit_id,attachment_id,attachment_version,attachment_sha256,payload,payload_sha256) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(unit_id,attachment_id,attachment_version) DO UPDATE SET attachment_sha256=excluded.attachment_sha256,payload=excluded.payload,payload_sha256=excluded.payload_sha256",params![id,a.id,a.version,a.sha256,raw,sha])?;
        } else {
            // A verified empty legacy cache shadows any old damaged JSON.
            let cache = PageTextFile {
                format_version: PAGE_TEXT_FORMAT,
                attachment_sha256: a.sha256.clone(),
                attachment_id: a.id.clone(),
                attachment_version: a.version,
                pages: vec![],
                expected_page_count: None,
            };
            let raw = serde_json::to_vec(&cache)?;
            let sha = hex::encode(Sha256::digest(&raw));
            tx.execute("INSERT INTO page_cache(unit_id,attachment_id,attachment_version,attachment_sha256,payload,payload_sha256) VALUES(?1,?2,?3,?4,?5,?6) ON CONFLICT(unit_id,attachment_id,attachment_version) DO UPDATE SET attachment_sha256=excluded.attachment_sha256,payload=excluded.payload,payload_sha256=excluded.payload_sha256",params![id,a.id,a.version,a.sha256,raw,sha])?;
        }
        bump_generation(&tx, id)?;
        tx.commit()?;
        drop(db);
        self.project(&m)?;
        Ok(())
    }
}

/// Explicit index verification additionally checks typed PDF receipt payloads,
/// exact current source hashes and search-projection page closure.
pub(super) fn verify_library(lib: &Library) -> Result<()> {
    let Some(db) = cache_db(&lib.root, false)? else {
        return Ok(());
    };
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version < 2 {
        return Ok(());
    }
    let mut q=db.prepare("SELECT unit_id,attachment_id,attachment_version FROM pdf_index_tasks ORDER BY unit_id,attachment_id,attachment_version")?;
    let keys = q
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, u64>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(q);
    for (id, aid, ver) in keys {
        let m = match fs::symlink_metadata(lib.root.join("units").join(&id)) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
            Ok(_) => lib.load(&id)?,
        };
        let Ok(a) = attachment(&m, &aid, ver) else {
            continue;
        };
        let view = read_task_db(&db, &id, a)?.context("PDF receipt task missing")?;
        source_coverage::verify_source(&lib.unit_path(&id)?, a)?;
        let records = lib.source_coverage(&id)?;
        let r = records
            .iter()
            .find(|r| r.attachment_id == aid)
            .context("PDF receipt coverage missing")?;
        // Metadata-ready projection is deliberately incomplete. No
        // searchable page closure is promised until projection completes.
        if !projection_state(&lib.db, &id)?.is_some_and(|p| p.complete) {
            continue;
        }
        ensure!(
            r.verified_source && r.total_segments == Some(view.page_count() as u64),
            "PDF task/coverage identity mismatch"
        );
        ensure!(
            (r.state == SourceCoverageState::Complete) == view.is_complete(&m),
            "PDF task/coverage completion mismatch"
        );
        let mut pages = view.terminal_pages();
        if let Some(cache) = read_page_cache(&lib.root, &id, a)? {
            for p in cache
                .pages
                .into_iter()
                .filter(|p| crate::ocr_corrections::is_corrected_extractor(&p.extractor))
            {
                if !pages.iter().any(|x| x.page == p.page) {
                    pages.push(p);
                }
            }
        }
        overlay_corrections(&m, a, &mut pages);
        pages.retain(|p| p.page <= view.page_count());
        let mut rows=lib.db.prepare("SELECT page,body,anchor FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind='pdf_page' ORDER BY page")?;
        let found = rows
            .query_map(params![id, aid], |r| {
                Ok((
                    r.get::<_, u32>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, String>(2)?,
                ))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        ensure!(
            found.len() == pages.len() && r.ranges.len() == pages.len(),
            "PDF task search page count mismatch"
        );
        for ((page, body, anchor), expected) in found.iter().zip(&pages) {
            let anchor: serde_json::Value = serde_json::from_str(anchor)?;
            ensure!(
                *page == expected.page
                    && body == &expected.text
                    && anchor["kind"] == "pdf_page"
                    && anchor["attachment_version"].as_u64() == Some(a.version)
                    && anchor["attachment_sha256"].as_str() == Some(a.sha256.as_str())
                    && anchor["page"].as_u64() == Some(*page as u64),
                "PDF task page row/source anchor mismatch"
            );
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    mod pdf_fixture {
        include!(concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/tests/support/reuse_pdf.rs"
        ));
    }
    const READER: &str = "pdfium-test:sha256:synthetic-trusted-adapter";
    fn options(ocr: bool, force: bool) -> PdfIndexOptions {
        PdfIndexOptions {
            reader: READER.into(),
            ocr: ocr.then(|| PdfIndexOcrOptions {
                engine: "tesseract-5.test:sha256:synthetic".into(),
                languages: vec!["eng".into()],
                dpi: 300,
                force,
                page_segmentation_mode: 3,
                min_native_text_chars: 1,
            }),
        }
    }
    fn r(page: u32, text: &str, kind: PdfPageReceiptKind) -> PdfPageReceipt {
        let extractor = match kind {
            PdfPageReceiptKind::NativeText => READER,
            PdfPageReceiptKind::OcrText => "tesseract-5.test:eng",
            PdfPageReceiptKind::VerifiedEmpty => {
                "pdfium-test:verified-empty:zero_objects_zero_annotations_white_raster"
            }
            PdfPageReceiptKind::PendingOcr => "pdfium-test:no-native-text",
            PdfPageReceiptKind::RuntimeUnavailable => "tesseract-5.test:worker-failed",
        };
        PdfPageReceipt {
            page,
            text: text.into(),
            kind,
            extractor: extractor.into(),
        }
    }
    #[test]
    fn mixed_pdf_append_keeps_plaintext_and_semantic_continuation_exact() -> Result<()> {
        let td = tempfile::tempdir()?;
        let root = td.path().join("library");
        let mut lib = Library::open(&root)?;
        let id = lib.create("mixed exact source continuation")?;
        let plain = td.path().join("large.txt");
        let mut bytes = vec![b' '; 4 * 1024 * 1024];
        bytes.extend_from_slice(b" plaintexttailwitnessomega");
        fs::write(&plain, bytes)?;
        let html = td.path().join("paper.html");
        fs::write(
            &html,
            "<html><body><h2 id='one'>htmlfirstwitnessomega</h2><h2 id='two'>htmltailwitnessomega</h2></body></html>",
        )?;
        let path = td.path().join("native.pdf");
        let actual = pdf_fixture::write_text_pdf(&path, 2, 4)?;
        for p in [&plain, &html, &path] {
            lib.add_attachment(&id, p)?;
        }
        lib.refresh_projection(true)?;
        let p = lib
            .pending_plaintext_indexes()?
            .into_iter()
            .find(|c| c.unit_id == id)
            .unwrap();
        assert!(
            lib.advance_plaintext_index(&p, 4 * 1024 * 1024)?
                .next
                .is_none()
        );
        assert_eq!(lib.search("plaintexttailwitnessomega")?.len(), 1);
        let h = lib
            .pending_semantic_indexes()?
            .into_iter()
            .find(|c| c.unit_id == id)
            .unwrap();
        let next_html = lib.advance_semantic_index(&h, 1024, 1)?.next.unwrap();
        assert_eq!(lib.search("htmlfirstwitnessomega")?.len(), 1);
        let m = lib.load(&id)?;
        let a = m
            .attachments
            .iter()
            .find(|a| a.file_name == "native.pdf")
            .unwrap()
            .clone();
        let c = lib
            .start_pdf_index(&id, &a.id, a.version, 2, options(false, false))?
            .unwrap();
        let view = read_task(&root, &id, &a)?.unwrap();
        assert!(
            incremental::capture(&lib, &lib.load(&id)?, &a, &view)?.is_some(),
            "mixed unit eligible for exact append fast path"
        );
        assert_eq!(lib.pending_semantic_indexes()?, vec![next_html.clone()]);
        let rows = |lib: &Library| -> Result<Vec<(String, i64)>> {
            let mut q=lib.db.prepare("SELECT source_id,rowid FROM search_docs WHERE unit_id=?1 AND kind IN ('html_section','text_segment') ORDER BY source_id")?;
            let values = q
                .query_map([&id], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<rusqlite::Result<Vec<_>>>()?;
            Ok(values)
        };
        let before = rows(&lib)?;
        let next = lib
            .advance_pdf_index(&c, &[r(1, &actual[0], PdfPageReceiptKind::NativeText)])?
            .next
            .unwrap();
        assert_eq!(lib.pending_semantic_indexes()?, vec![next_html.clone()]);
        assert_eq!(rows(&lib)?, before);
        assert_eq!(lib.search("plaintexttailwitnessomega")?.len(), 1);
        // Later independent rows distinguish append from delete/reinsert.
        lib.create("mixed independent append sentinel")?;
        let page_row = |lib: &Library| -> Result<i64> {
            Ok(lib.db.query_row(
                "SELECT rowid FROM search_docs WHERE unit_id=?1 AND kind='pdf_page' AND page=1",
                [&id],
                |r| r.get(0),
            )?)
        };
        let prior_page_row = page_row(&lib)?;
        assert!(
            lib.advance_pdf_index(&next, &[r(2, &actual[1], PdfPageReceiptKind::NativeText)])?
                .next
                .is_none()
        );
        assert_eq!(lib.pending_semantic_indexes()?, vec![next_html.clone()]);
        assert_eq!(rows(&lib)?, before);
        assert_eq!(
            page_row(&lib)?,
            prior_page_row,
            "mixed PDF append must retain previous page row"
        );
        assert!(
            lib.advance_semantic_index(&next_html, 1024, 1)?
                .next
                .is_none()
        );
        assert_eq!(lib.search("htmltailwitnessomega")?.len(), 1);
        assert!(lib.index_status()?.source_coverage_complete);
        lib.verify_index()?;
        lib.verify_unit(&id)?;
        Ok(())
    }

    #[test]
    fn mixed_append_rejects_unverified_pair_rows_and_corrupt_other_source() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("library");
        let mut lib = Library::open(&root)?;
        let id = lib.create("mixed exact pair fallback")?;
        let plain = d.path().join("source.txt");
        let source = b"mixedplainbytewitnessalpha";
        fs::write(&plain, source)?;
        let pdf = d.path().join("native.pdf");
        let actual = pdf_fixture::write_text_pdf(&pdf, 3, 4)?;
        lib.add_attachment(&id, &plain)?;
        lib.add_attachment(&id, &pdf)?;
        let m = lib.load(&id)?;
        let a = m
            .attachments
            .iter()
            .find(|a| a.file_name == "native.pdf")
            .unwrap()
            .clone();
        let text = m
            .attachments
            .iter()
            .find(|a| a.file_name == "source.txt")
            .unwrap()
            .clone();
        let c = lib
            .start_pdf_index(&id, &a.id, a.version, 3, options(false, false))?
            .unwrap();
        let next = lib
            .advance_pdf_index(&c, &[r(1, &actual[0], PdfPageReceiptKind::NativeText)])?
            .next
            .unwrap();
        // Synthetic derived corruption: unverified (PDF id, text kind) row.
        // This must NOT be hidden by the pair exclusion. The regular oracle
        // falls back and removes the bogus row instead of publishing append.
        lib.db.execute("INSERT INTO search_docs(unit_id,kind,source_id,attachment_id,body,folded,anchor) SELECT unit_id,kind,'injected-wrong-pair',?1,body,folded,anchor FROM search_docs WHERE unit_id=?2 AND kind='text_segment'",params![a.id,id])?;
        let wrong = lib.db.last_insert_rowid();
        lib.db.execute(
            "INSERT INTO search_fts(rowid,body) SELECT rowid,body FROM search_docs WHERE rowid=?1",
            [wrong],
        )?;
        lib.db.execute("INSERT INTO search_trigram(rowid,body) SELECT rowid,folded FROM search_docs WHERE rowid=?1",[wrong])?;
        let next = lib
            .advance_pdf_index(&next, &[r(2, &actual[1], PdfPageReceiptKind::NativeText)])?
            .next
            .unwrap();
        let n:i64 = lib.db.query_row("SELECT count(*) FROM search_docs WHERE unit_id=?1 AND kind='text_segment' AND attachment_id=?2",params![id,a.id],|row|row.get(0))?;
        assert_eq!(n, 0, "wrong pair must be repaired rather than retained");
        assert_eq!(lib.search("mixedplainbytewitnessalpha")?.len(), 1);
        lib.verify_index()?;
        // Same-size tamper of unrelated original deliberately injected only
        // in disposable fixture. No verified receipt may survive its bad SHA.
        let path = root.join("units").join(&id).join(&text.relative_path);
        let mut corrupt = source.to_vec();
        corrupt[0] ^= 1;
        fs::write(&path, &corrupt)?;
        let progress =
            lib.advance_pdf_index(&next, &[r(3, &actual[2], PdfPageReceiptKind::NativeText)]);
        // Exact native PDF receipt itself may be valid (ordinary fallback
        // records corrupt unrelated source), but not complete full coverage.
        if let Ok(progress) = progress {
            assert!(progress.next.is_none());
            let coverage = lib.source_coverage(&id)?;
            let stale = coverage
                .iter()
                .find(|r| r.attachment_id == text.id)
                .unwrap();
            assert_eq!(stale.state, SourceCoverageState::SourceCorrupt);
            assert!(!stale.verified_source);
            assert!(lib.search("mixedplainbytewitnessalpha")?.is_empty());
            assert!(!lib.index_status()?.source_coverage_complete);
        }
        assert!(lib.verify_unit(&id).is_err());
        fs::write(&path, source)?;
        assert_eq!(fs::read(&path)?, source);
        lib.refresh_projection(true)?;
        lib.verify_unit(&id)?;
        lib.verify_index()?;
        assert_eq!(lib.search("mixedplainbytewitnessalpha")?.len(), 1);
        Ok(())
    }

    #[test]
    fn exact_single_pdf_append_preserves_old_rows_and_falls_back_on_inconsistent_row() -> Result<()>
    {
        let d = tempfile::tempdir()?;
        let root = d.path().join("library");
        let mut lib = Library::open(&root)?;
        let id = lib.create("single PDF append oracle")?;
        let path = d.path().join("synthetic.pdf");
        let actual = pdf_fixture::write_text_pdf(&path, 6, 8)?;
        let original = fs::read(&path)?;
        lib.add_attachment(&id, &path)?;
        let a = lib.load(&id)?.attachments[0].clone();
        let initial = lib
            .start_pdf_index(&id, &a.id, a.version, 6, options(false, false))?
            .unwrap();
        let next = lib
            .advance_pdf_index(
                &initial,
                &[r(1, &actual[0], PdfPageReceiptKind::NativeText)],
            )?
            .next
            .unwrap();
        // A different live unit has higher row IDs. Delete-and-reinsert
        // would therefore relocate the target unit's old rows.
        let sentinel = lib.create("unrelated high-row-id sentinel")?;
        lib.add_note(&sentinel, "sentinelqueryomega")?;
        fn rows(lib: &Library, id: &str) -> Result<BTreeMap<(String, String), i64>> {
            let mut q = lib
                .db
                .prepare("SELECT kind,source_id,rowid FROM search_docs WHERE unit_id=?1")?;
            let pairs = q
                .query_map([id], |r| {
                    Ok((
                        (r.get::<_, String>(0)?, r.get::<_, String>(1)?),
                        r.get::<_, i64>(2)?,
                    ))
                })?
                .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
            Ok(pairs)
        }
        let old = rows(&lib, &id)?;
        let unrelated = rows(&lib, &sentinel)?;
        let m = lib.load(&id)?;
        let view = read_task(&root, &id, &a)?.unwrap();
        ensure!(
            incremental::capture(&lib, &m, &a, &view)?.is_some(),
            "eligible single PDF append was not proved"
        );
        let step = lib.advance_pdf_index(
            &next,
            &[
                r(2, &actual[1], PdfPageReceiptKind::NativeText),
                r(3, "", PdfPageReceiptKind::VerifiedEmpty),
            ],
        )?;
        let after = rows(&lib, &id)?;
        assert_eq!(after.len(), old.len() + 2);
        for (key, row) in &old {
            assert_eq!(
                after.get(key),
                Some(row),
                "old FTS document row moved despite exact append"
            );
        }
        assert_eq!(rows(&lib, &sentinel)?, unrelated);
        assert_eq!(lib.search("pagebenchmark0001")?.len(), 1);
        assert_eq!(lib.search("pagebenchmark0002")?.len(), 1);
        lib.verify_index()?;
        let next = step.next.unwrap();
        assert!(
            lib.advance_pdf_index(
                &initial,
                &[r(1, &actual[0], PdfPageReceiptKind::NativeText)]
            )
            .is_err()
        );
        // Simulate an inconsistent disposable old body. The exact plan may
        // not silently retain it. Its transaction must fall back to the
        // existing complete primary writer; the cache is still authoritative.
        lib.db.execute("UPDATE search_docs SET body='forgedderivedpage' WHERE unit_id=?1 AND attachment_id=?2 AND kind='pdf_page' AND page=1",params![id,a.id])?;
        let after_fallback =
            lib.advance_pdf_index(&next, &[r(4, &actual[3], PdfPageReceiptKind::NativeText)])?;
        assert_eq!(lib.search("pagebenchmark0001")?.len(), 1);
        assert!(lib.search("forgedderivedpage")?.is_empty());
        assert_eq!(rows(&lib, &sentinel)?, unrelated);
        lib.verify_index()?;
        let next = after_fallback.next.unwrap();
        // Cache transaction can commit before primary append. Dirty state
        // must prohibit visible cursor publication and restart must replay.
        FAIL_AFTER_CACHE.with(|v| v.set(true));
        assert!(
            lib.advance_pdf_index(&next, &[r(5, &actual[4], PdfPageReceiptKind::NativeText)])
                .is_err()
        );
        assert!(lib.pending_pdf_indexes().is_err());
        drop(lib);
        let mut lib = Library::open(&root)?;
        let resumed = lib
            .pending_pdf_indexes()?
            .into_iter()
            .find(|c| c.unit_id == id)
            .unwrap();
        assert_eq!(resumed.next_page, 6);
        assert_eq!(lib.search("pagebenchmark0005")?.len(), 1);
        assert!(
            lib.advance_pdf_index(
                &resumed,
                &[r(6, &actual[5], PdfPageReceiptKind::NativeText)]
            )?
            .next
            .is_none()
        );
        assert!(lib.index_status()?.source_coverage_complete);
        lib.verify_index()?;
        lib.verify_unit(&id)?;
        assert_eq!(fs::read(lib.attachment_path(&id, &a.id)?)?, original);
        Ok(())
    }

    #[test]
    fn durable_pdf_receipt_protocol_rollback_restart_correction_policy_and_independent_restore()
    -> Result<()> {
        // Core tests the storage protocol with authored PDF and simulated
        // trusted native adapter receipts; actual PDFium/Tesseract evidence
        // belongs to lit-pdf / native CLI integration.
        let td = tempfile::tempdir()?;
        let root = td.path().join("lib");
        let mut lib = Library::open(&root)?;
        let id = lib.create("PDF receipt lifecycle")?;
        let path = td.path().join("fixture.pdf");
        let actual = pdf_fixture::write_text_pdf(&path, 4, 2)?;
        let original = fs::read(&path)?;
        lib.add_attachment(&id, &path)?;
        let a = lib.load(&id)?.attachments[0].clone();
        let c = lib
            .start_pdf_index(&id, &a.id, a.version, 4, options(false, false))?
            .unwrap();
        assert_eq!(c.next_page, 1);
        assert_eq!(lib.pdf_index_batch_limit(&c, 64)?, 4);
        assert!(!lib.index_status()?.source_coverage_complete);
        let mut fake = r(1, "", PdfPageReceiptKind::NativeText);
        assert!(lib.advance_pdf_index(&c, &[fake.clone()]).is_err());
        fake.kind = PdfPageReceiptKind::VerifiedEmpty;
        assert!(lib.advance_pdf_index(&c, &[fake]).is_err());
        let first = [
            r(1, &actual[0], PdfPageReceiptKind::NativeText),
            r(2, "", PdfPageReceiptKind::PendingOcr),
        ];
        let out = lib.advance_pdf_index(&c, &first)?;
        let next = out.next.unwrap();
        assert_eq!(next.next_page, 3);
        assert_ne!(next.task_id, c.task_id);
        assert_eq!(out.coverage.total_segments, Some(4));
        assert_eq!(out.coverage.state, SourceCoverageState::Partial);
        assert!(lib.advance_pdf_index(&c, &first).is_err());
        assert_eq!(lib.search("pagebenchmark0001")?.len(), 1);
        assert!(lib.search("pagebenchmark0004")?.is_empty());
        let last = [
            r(3, "", PdfPageReceiptKind::VerifiedEmpty),
            r(4, &actual[3], PdfPageReceiptKind::NativeText),
        ];
        FAIL_BEFORE_CACHE.with(|v| v.set(true));
        assert!(lib.advance_pdf_index(&next, &last).is_err());
        drop(lib);
        let mut lib = Library::open(&root)?;
        assert_eq!(lib.pending_pdf_indexes()?, vec![next.clone()]);
        assert!(lib.search("pagebenchmark0004")?.is_empty());
        FAIL_AFTER_CACHE.with(|v| v.set(true));
        assert!(lib.advance_pdf_index(&next, &last).is_err());
        assert!(
            lib.pending_pdf_indexes().is_err(),
            "dirty projection must not expose committed cache as searchable progress"
        );
        drop(lib);
        let mut lib = Library::open(&root)?;
        let retry = lib.pending_pdf_indexes()?.pop().unwrap();
        assert_eq!(retry.next_page, 2);
        assert!(lib.advance_pdf_index(&next, &last).is_err());
        assert_eq!(lib.search("pagebenchmark0004")?.len(), 1);
        assert!(!lib.index_status()?.source_coverage_complete);
        lib.add_note(&id, "new immutable native revision")?;
        let rebound = lib.pending_pdf_indexes()?.pop().unwrap();
        assert_eq!(rebound.next_page, 2);
        assert!(rebound.unit_revision > retry.unit_revision);
        assert_ne!(rebound.task_id, retry.task_id);
        let ocr = lib
            .start_pdf_index(&id, &a.id, a.version, 4, options(true, false))?
            .unwrap();
        assert_eq!(ocr.next_page, 2);
        assert_eq!(lib.pdf_index_batch_limit(&ocr, 64)?, 1);
        let machine = r(2, "ocrmachineword", PdfPageReceiptKind::OcrText);
        assert!(
            lib.advance_pdf_index(&ocr, &[r(2, "", PdfPageReceiptKind::RuntimeUnavailable)])?
                .next
                .is_some()
        );
        let current = lib.pending_pdf_indexes()?.pop().unwrap();
        assert!(lib.advance_pdf_index(&ocr, &[machine.clone()]).is_err());
        let done = lib.advance_pdf_index(&current, &[machine.clone()])?;
        assert!(done.next.is_none());
        assert_eq!(done.coverage.state, SourceCoverageState::Complete);
        assert!(lib.index_status()?.source_coverage_complete);
        assert!(
            lib.start_pdf_index(&id, &a.id, a.version, 4, options(true, false))?
                .is_none()
        );
        assert!(
            lib.replace_page_text_complete(&id, &a.id, a.version, &[], 4)
                .is_err()
        );
        let p = PageText {
            attachment_id: a.id.clone(),
            attachment_version: a.version,
            page: 2,
            text: "humanreviewedpdfword".into(),
            extractor: format!(
                "{}{}:{}:1",
                crate::ocr_corrections::CORRECTED_EXTRACTOR,
                a.sha256,
                hex::encode(Sha256::digest(machine.text.as_bytes()))
            ),
        };
        lib.store_ocr_correction(&id, &p)?;
        assert_eq!(lib.search("humanreviewedpdfword")?.len(), 1);
        assert!(lib.search("ocrmachineword")?.is_empty());
        assert!(lib.index_status()?.source_coverage_complete);
        let forced = lib
            .start_pdf_index(&id, &a.id, a.version, 4, options(true, true))?
            .unwrap();
        assert_eq!(forced.next_page, 1);
        let first_force = lib
            .advance_pdf_index(&forced, &[r(1, "forceone", PdfPageReceiptKind::OcrText)])?
            .next
            .unwrap();
        assert_eq!(
            first_force.next_page, 4,
            "correction and verified-empty receipts persist across policy upgrade"
        );
        assert!(
            lib.advance_pdf_index(
                &first_force,
                &[r(4, "forcefour", PdfPageReceiptKind::OcrText)]
            )?
            .next
            .is_none()
        );
        assert_eq!(lib.search("humanreviewedpdfword")?.len(), 1);
        lib.verify_index()?;
        lib.verify_unit(&id)?;
        assert_eq!(fs::read(lib.attachment_path(&id, &a.id)?)?, original);
        let archive = td.path().join("unit.lit");
        lib.export_lit(&id, &archive)?;
        let dst = td.path().join("restored");
        let mut restored = Library::open(&dst)?;
        restored.import_lit(&archive)?;
        assert!(restored.pending_pdf_indexes()?.is_empty()); // no cache/task in archive
        assert!(!restored.index_status()?.source_coverage_complete);
        assert_eq!(restored.search("humanreviewedpdfword")?.len(), 1);
        let c = restored
            .start_pdf_index(&id, &a.id, a.version, 4, options(false, false))?
            .unwrap();
        assert_eq!(c.next_page, 1);
        let n = restored
            .advance_pdf_index(&c, &[r(1, &actual[0], PdfPageReceiptKind::NativeText)])?
            .next
            .unwrap();
        assert_eq!(n.next_page, 3); // authoritative correction handles page2
        assert!(restored.advance_pdf_index(&n, &last)?.next.is_none());
        restored.verify_index()?;
        restored.verify_unit(&id)?;
        assert_eq!(restored.search("humanreviewedpdfword")?.len(), 1);
        assert!(restored.index_status()?.source_coverage_complete);
        restored.reset_pdf_index(&id, &a.id, a.version)?;
        assert!(!restored.index_status()?.source_coverage_complete);
        assert_eq!(restored.search("humanreviewedpdfword")?.len(), 1);
        let c = restored
            .start_pdf_index(&id, &a.id, a.version, 4, options(false, false))?
            .unwrap();
        let path = restored.attachment_path(&id, &a.id)?;
        let mut perm = fs::metadata(&path)?.permissions();
        perm.set_readonly(false);
        fs::set_permissions(&path, perm)?;
        let mut corrupt = original.clone();
        corrupt[0] = b'!';
        fs::write(&path, &corrupt)?;
        assert!(
            restored
                .advance_pdf_index(&c, &[r(1, &actual[0], PdfPageReceiptKind::NativeText)])
                .is_err()
        );
        assert_eq!(
            restored.source_coverage(&id)?[0].state,
            SourceCoverageState::SourceCorrupt
        );
        assert!(restored.list_unit_ids().is_err());
        fs::write(&path, &original)?;
        restored.refresh_projection(true)?;
        assert_eq!(restored.search("humanreviewedpdfword")?.len(), 1);
        restored.verify_unit(&id)?;
        Ok(())
    }
}
