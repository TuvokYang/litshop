//! Disposable, exact attachment-version source coverage. Records are written
//! in the same transaction as search docs and never uploaded as authority.
use super::*;
use litshop_publication::DerivedParseStatus;
use std::io::Read;

pub(super) const TEXT_BUDGET: u64 = INDEX_TEXT_BUDGET;
const MARKUP_BUDGET: u64 = 128 * 1024 * 1024;
const HTML_SEGMENTS: u32 = 10_000;
const CAPTION_CUES: u32 = 20_000;
const CAPTION_SOURCE_BUDGET: u64 = 32 * 1024 * 1024;
const VERIFIED_DERIVED_TAG: &str = "[verified-derived-source]";

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceCoverageKind {
    PlainText,
    Html,
    SubtitleVtt,
    SubtitleSrt,
    Epub,
    Pdf,
    Media,
    Other,
}
impl SourceCoverageKind {
    pub(super) fn for_attachment(a: &Attachment) -> Self {
        let mime = a.media_type.to_ascii_lowercase();
        let name = a.file_name.to_ascii_lowercase();
        if is_epub_attachment(a) {
            Self::Epub
        } else if mime == "application/pdf" || name.ends_with(".pdf") {
            Self::Pdf
        } else if mime == "text/html"
            || mime == "application/xhtml+xml"
            || name.ends_with(".html")
            || name.ends_with(".htm")
            || name.ends_with(".xhtml")
            || name.ends_with(".xht")
        {
            Self::Html
        } else if mime == "text/vtt" || name.ends_with(".vtt") {
            Self::SubtitleVtt
        } else if mime == "application/x-subrip" || name.ends_with(".srt") {
            Self::SubtitleSrt
        } else if mime.starts_with("text/")
            || name.ends_with(".txt")
            || name.ends_with(".md")
            || name.ends_with(".markdown")
        {
            Self::PlainText
        } else if mime.starts_with("audio/") || mime.starts_with("video/") {
            Self::Media
        } else {
            Self::Other
        }
    }
    pub(super) fn expected(self) -> bool {
        !matches!(self, Self::Media | Self::Other)
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SourceCoverageState {
    Complete,
    Partial,
    Unsupported,
    SourceCorrupt,
    ExtractionPending,
    MetadataOnly,
}
impl SourceCoverageState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Complete => "complete",
            Self::Partial => "partial",
            Self::Unsupported => "unsupported",
            Self::SourceCorrupt => "source_corrupt",
            Self::ExtractionPending => "extraction_pending",
            Self::MetadataOnly => "metadata_only",
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SourceCoverageRange {
    Bytes {
        start_byte: u64,
        end_byte: u64,
    },
    HtmlSegment {
        block_index: u32,
        fragment: Option<String>,
        start_byte: u32,
        end_byte: u32,
    },
    SubtitleCue {
        cue: u32,
        start_ms: u64,
        end_ms: u64,
    },
    EpubChapter {
        chapter: u32,
        path: String,
    },
    PdfPage {
        page: u32,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceCoverage {
    pub unit_id: String,
    pub unit_revision: u64,
    pub attachment_id: String,
    pub attachment_version: u64,
    pub attachment_sha256: String,
    pub source_bytes: u64,
    pub kind: SourceCoverageKind,
    pub state: SourceCoverageState,
    pub expected_fulltext: bool,
    /// True only when exact committed source size and SHA were verified for
    /// this derivation. Metadata-only and staged pending records do not claim it.
    pub verified_source: bool,
    pub ranges: Vec<SourceCoverageRange>,
    pub total_segments: Option<u64>,
    pub continuation: Option<serde_json::Value>,
    pub detail: Option<String>,
}
impl SourceCoverage {
    pub(super) fn new(m: &UnitManifest, a: &Attachment) -> Self {
        let kind = SourceCoverageKind::for_attachment(a);
        Self {
            unit_id: m.id.clone(),
            unit_revision: m.revision,
            attachment_id: a.id.clone(),
            attachment_version: a.version,
            attachment_sha256: a.sha256.clone(),
            source_bytes: a.size,
            kind,
            state: SourceCoverageState::ExtractionPending,
            expected_fulltext: kind.expected(),
            verified_source: false,
            ranges: vec![],
            total_segments: None,
            continuation: None,
            detail: Some("source projection pending".into()),
        }
    }
    pub(super) fn set(
        &mut self,
        state: SourceCoverageState,
        verified: bool,
        detail: Option<String>,
    ) {
        self.state = state;
        self.verified_source = verified;
        self.detail = detail;
    }
    fn validate(&self) -> Result<()> {
        validate_id(&self.unit_id)?;
        validate_id(&self.attachment_id)?;
        ensure!(
            self.unit_revision > 0
                && self.attachment_version > 0
                && self.attachment_sha256.len() == 64
                && self
                    .attachment_sha256
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                && self.expected_fulltext == self.kind.expected(),
            "invalid derived source identity"
        );
        ensure!(
            self.state != SourceCoverageState::Complete || self.verified_source,
            "complete coverage without verified source"
        );
        ensure!(
            self.state != SourceCoverageState::SourceCorrupt || !self.verified_source,
            "corrupt source claimed verified"
        );
        for range in &self.ranges {
            match range {
                SourceCoverageRange::Bytes {
                    start_byte,
                    end_byte,
                } => ensure!(
                    self.kind == SourceCoverageKind::PlainText
                        && start_byte <= end_byte
                        && *end_byte <= self.source_bytes,
                    "invalid covered byte range"
                ),
                SourceCoverageRange::HtmlSegment {
                    start_byte,
                    end_byte,
                    ..
                } => ensure!(
                    self.kind == SourceCoverageKind::Html && start_byte <= end_byte,
                    "invalid HTML range"
                ),
                SourceCoverageRange::SubtitleCue {
                    cue,
                    start_ms,
                    end_ms,
                } => ensure!(
                    matches!(
                        self.kind,
                        SourceCoverageKind::SubtitleVtt | SourceCoverageKind::SubtitleSrt
                    ) && *cue > 0
                        && start_ms <= end_ms,
                    "invalid subtitle range"
                ),
                SourceCoverageRange::EpubChapter { chapter, path } => ensure!(
                    self.kind == SourceCoverageKind::Epub && *chapter > 0 && !path.is_empty(),
                    "invalid EPUB range"
                ),
                SourceCoverageRange::PdfPage { page } => ensure!(
                    self.kind == SourceCoverageKind::Pdf && *page > 0,
                    "invalid PDF range"
                ),
            }
        }
        Ok(())
    }
}
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct SourceCoverageSummary {
    pub generation: String,
    pub dirty: bool,
    pub pending_units: usize,
    pub source_coverage_complete: bool,
    pub total_sources: u64,
    pub expected_sources: u64,
    pub expected_incomplete: u64,
    pub complete: u64,
    pub partial: u64,
    pub unsupported: u64,
    pub source_corrupt: u64,
    pub extraction_pending: u64,
    pub metadata_only: u64,
}
pub(super) fn install_schema(db: &Connection) -> Result<()> {
    db.execute_batch("
        CREATE TABLE IF NOT EXISTS source_coverage(
            unit_id TEXT NOT NULL,unit_revision INTEGER NOT NULL,attachment_id TEXT NOT NULL,
            attachment_version INTEGER NOT NULL,attachment_sha256 TEXT NOT NULL,
            expected_fulltext INTEGER NOT NULL CHECK(expected_fulltext IN(0,1)),
            state TEXT NOT NULL CHECK(state IN('complete','partial','unsupported','source_corrupt','extraction_pending','metadata_only')),
            coverage_json TEXT NOT NULL,
            PRIMARY KEY(unit_id,attachment_id,attachment_version,attachment_sha256),
            UNIQUE(unit_id,attachment_id)
        );
        CREATE INDEX IF NOT EXISTS source_coverage_expected_incomplete ON source_coverage(expected_fulltext,state)
            WHERE expected_fulltext=1 AND state!='complete';
        CREATE INDEX IF NOT EXISTS source_coverage_other_corrupt ON source_coverage(state)
            WHERE expected_fulltext=0 AND state='source_corrupt';
    ")?;
    Ok(())
}
pub(super) fn delete(db: &Connection, id: &str) -> Result<()> {
    cached_execute(db, "DELETE FROM source_coverage WHERE unit_id=?1", [id])?;
    Ok(())
}
pub(super) fn insert(db: &Connection, records: &[SourceCoverage]) -> Result<()> {
    if records.is_empty() {
        return Ok(());
    }
    let mut stmt=db.prepare_cached("INSERT INTO source_coverage(unit_id,unit_revision,attachment_id,attachment_version,attachment_sha256,expected_fulltext,state,coverage_json) VALUES(?1,?2,?3,?4,?5,?6,?7,?8)")?;
    for r in records {
        r.validate()?;
        stmt.execute(params![
            r.unit_id,
            r.unit_revision,
            r.attachment_id,
            r.attachment_version,
            r.attachment_sha256,
            r.expected_fulltext,
            r.state.as_str(),
            serde_json::to_string(r)?
        ])?;
    }
    Ok(())
}
pub(super) fn incomplete_expected(db: &Connection) -> Result<bool> {
    Ok(db.query_row("SELECT EXISTS(SELECT 1 FROM source_coverage WHERE expected_fulltext=1 AND state!='complete')",[],|r|r.get(0))?)
}
pub(super) fn actionable_gap_counts(db: &Connection) -> Result<Vec<(SourceCoverageState, u64)>> {
    let mut stmt = db.prepare_cached("SELECT state, count(*) FROM source_coverage WHERE expected_fulltext=1 AND state!='complete' GROUP BY state
        UNION ALL SELECT state, count(*) FROM source_coverage
        WHERE expected_fulltext=0 AND state='source_corrupt' GROUP BY state")?;
    let mut rows = stmt.query([])?;
    let mut counts = Vec::new();
    while let Some(row) = rows.next()? {
        let state = match row.get::<_, String>(0)?.as_str() {
            "partial" => SourceCoverageState::Partial,
            "unsupported" => SourceCoverageState::Unsupported,
            "source_corrupt" => SourceCoverageState::SourceCorrupt,
            "extraction_pending" => SourceCoverageState::ExtractionPending,
            "metadata_only" => SourceCoverageState::MetadataOnly,
            _ => bail!("invalid incomplete source coverage state"),
        };
        counts.push((state, row.get(1)?));
    }
    Ok(counts)
}
pub(super) fn summary(db: &Connection) -> Result<SourceCoverageSummary> {
    with_search_snapshot(db, |db| {
        let g = generation(db)?;
        let mut s = SourceCoverageSummary {
            generation: g.generation,
            dirty: g.dirty,
            pending_units: g.pending,
            ..Default::default()
        };
        let mut stmt=db.prepare("SELECT state,expected_fulltext,count(*) FROM source_coverage GROUP BY state,expected_fulltext")?;
        let mut rows = stmt.query([])?;
        while let Some(r) = rows.next()? {
            let state: String = r.get(0)?;
            let expected: bool = r.get(1)?;
            let n: u64 = r.get(2)?;
            s.total_sources += n;
            if expected {
                s.expected_sources += n;
                if state != "complete" {
                    s.expected_incomplete += n;
                }
            }
            match state.as_str() {
                "complete" => s.complete += n,
                "partial" => s.partial += n,
                "unsupported" => s.unsupported += n,
                "source_corrupt" => s.source_corrupt += n,
                "extraction_pending" => s.extraction_pending += n,
                "metadata_only" => s.metadata_only += n,
                _ => bail!("unknown source coverage state"),
            }
        }
        s.source_coverage_complete = !g.dirty
            && g.pending == 0
            && g.warnings.is_empty()
            && s.expected_incomplete == 0
            && s.source_corrupt == 0;
        Ok(s)
    })
}
fn from_row(row: &rusqlite::Row<'_>) -> Result<SourceCoverage> {
    let record: SourceCoverage = serde_json::from_str(row.get_ref(7)?.as_str()?)?;
    record.validate()?;
    ensure!(
        record.unit_id == row.get_ref(0)?.as_str()?
            && record.unit_revision == row.get::<_, u64>(1)?
            && record.attachment_id == row.get_ref(2)?.as_str()?
            && record.attachment_version == row.get::<_, u64>(3)?
            && record.attachment_sha256 == row.get_ref(4)?.as_str()?
            && record.expected_fulltext == row.get::<_, bool>(5)?
            && record.state.as_str() == row.get_ref(6)?.as_str()?,
        "source coverage record/identity mismatch"
    );
    Ok(record)
}
pub(super) fn for_unit(db: &Connection, root: &Path, id: &str) -> Result<Vec<SourceCoverage>> {
    let (m, digest) = load_current_digest(root, id, None)?;
    with_search_snapshot(db, |db| {
        let g = generation(db)?;
        let old = projection_state(db, id)?;
        // If an authoritative revision is ahead of the visible projection,
        // do not report its prior attachment coverage as current.
        if g.dirty
            || old.as_ref().is_none_or(|p| {
                p.revision != m.revision || p.manifest_sha256 != digest || !p.complete
            })
        {
            return Ok(if m.deleted {
                vec![]
            } else {
                m.attachments
                    .iter()
                    .map(|a| SourceCoverage::new(&m, a))
                    .collect()
            });
        }
        let mut stmt=db.prepare("SELECT unit_id,unit_revision,attachment_id,attachment_version,attachment_sha256,expected_fulltext,state,coverage_json FROM source_coverage WHERE unit_id=?1 ORDER BY attachment_id")?;
        let mut rows = stmt.query([id])?;
        let mut found = Vec::new();
        while let Some(row) = rows.next()? {
            found.push(from_row(row)?);
        }
        ensure!(
            found.len() == if m.deleted { 0 } else { m.attachments.len() },
            "current source coverage closure mismatch"
        );
        for r in &found {
            let a = m
                .attachments
                .iter()
                .find(|a| a.id == r.attachment_id)
                .ok_or_else(|| anyhow!("unexpected covered attachment"))?;
            ensure!(
                r.unit_revision == m.revision
                    && r.attachment_version == a.version
                    && r.attachment_sha256 == a.sha256
                    && r.source_bytes == a.size
                    && r.kind == SourceCoverageKind::for_attachment(a),
                "stale source coverage identity"
            );
        }
        Ok(found)
    })
}
pub(super) fn verify(db: &Connection) -> Result<()> {
    let bad:i64=db.query_row("SELECT count(*) FROM source_coverage c LEFT JOIN unit_projection p ON p.id=c.unit_id WHERE p.id IS NULL OR p.revision!=c.unit_revision",[],|r|r.get(0))?;
    let missing:i64=db.query_row("SELECT count(*) FROM search_docs d JOIN unit_projection p ON p.id=d.unit_id AND p.complete=1 WHERE d.kind='attachment' AND NOT EXISTS(SELECT 1 FROM source_coverage c WHERE c.unit_id=d.unit_id AND c.attachment_id=d.source_id)",[],|r|r.get(0))?;
    let excess:i64=db.query_row("SELECT count(*) FROM source_coverage c JOIN unit_projection p ON p.id=c.unit_id AND p.complete=1 WHERE NOT EXISTS(SELECT 1 FROM search_docs d WHERE d.unit_id=c.unit_id AND d.kind='attachment' AND d.source_id=c.attachment_id)",[],|r|r.get(0))?;
    ensure!(
        bad == 0 && missing == 0 && excess == 0,
        "source coverage/projection closure mismatch"
    );
    let mut stmt=db.prepare("SELECT unit_id,unit_revision,attachment_id,attachment_version,attachment_sha256,expected_fulltext,state,coverage_json FROM source_coverage")?;
    let mut rows = stmt.query([])?;
    while let Some(r) = rows.next()? {
        from_row(r)?;
    }
    Ok(())
}
pub(super) fn derived_warning(m: &UnitManifest, a: &Attachment, text: &str) -> String {
    format!("{} {VERIFIED_DERIVED_TAG} {}: {text}", m.id, a.id)
}
pub(super) fn is_verified_derived_warning(w: &str) -> bool {
    let mut p = w.splitn(4, ' ');
    let Some(unit) = p.next() else {
        return false;
    };
    let Some(tag) = p.next() else {
        return false;
    };
    let Some(att) = p.next().and_then(|s| s.strip_suffix(':')) else {
        return false;
    };
    tag == VERIFIED_DERIVED_TAG
        && validate_id(unit).is_ok()
        && validate_id(att).is_ok()
        && p.next().is_some_and(|s| !s.trim().is_empty())
}
pub(super) struct Budget {
    pub text: u64,
    pub markup: u64,
    pub epub_chapters: u32,
    html_segments: u32,
    caption_source: u64,
    caption_cues: u32,
}
impl Default for Budget {
    fn default() -> Self {
        Self {
            text: TEXT_BUDGET,
            markup: MARKUP_BUDGET,
            epub_chapters: EPUB_INDEX_CHAPTER_BUDGET,
            html_segments: HTML_SEGMENTS,
            caption_source: CAPTION_SOURCE_BUDGET,
            caption_cues: CAPTION_CUES,
        }
    }
}
pub(super) fn verify_source(unit: &Path, a: &Attachment) -> Result<PathBuf> {
    let path = checked_file(unit, &a.relative_path)?;
    ensure!(
        hash_file(&path, &a.relative_path)? == a.stored_file(),
        "attachment source checksum mismatch"
    );
    Ok(path)
}
pub(super) fn source_error(
    m: &UnitManifest,
    a: &Attachment,
    r: &mut SourceCoverage,
    e: anyhow::Error,
) -> String {
    let detail = format!("{e:#}");
    r.set(
        SourceCoverageState::SourceCorrupt,
        false,
        Some(detail.clone()),
    );
    format!("{} attachment {} source integrity: {detail}", m.id, a.id)
}
fn anchor(a: &Attachment, kind: &str) -> serde_json::Value {
    serde_json::json!({"kind":kind,"attachment_version":a.version,"attachment_sha256":a.sha256})
}
fn doc(
    a: &Attachment,
    kind: SearchKind,
    id: String,
    text: String,
    anchor: serde_json::Value,
    timestamp_ms: Option<u64>,
) -> Doc {
    Doc {
        kind,
        source_id: id,
        attachment_id: Some(a.id.clone()),
        page: None,
        body: text,
        anchor: Some(anchor),
        timestamp_ms,
    }
}
/// One stream both verifies all original bytes and retains a bounded prefix.
/// No lossy re-decoding unverified bytes or claim beyond UTF8 boundary.
fn verified_prefix(unit: &Path, a: &Attachment, limit: u64) -> Result<Vec<u8>> {
    let path = checked_file(unit, &a.relative_path)?;
    let mut file = File::open(path)?;
    let mut sha = Sha256::new();
    let mut size = 0u64;
    let mut prefix = Vec::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        size = size
            .checked_add(n as u64)
            .ok_or_else(|| anyhow!("source length overflow"))?;
        ensure!(
            size <= a.size,
            "attachment source grew beyond committed size"
        );
        sha.update(&buf[..n]);
        let take = ((limit.saturating_sub(prefix.len() as u64)).min(n as u64)) as usize;
        prefix.extend_from_slice(&buf[..take]);
    }
    ensure!(
        size == a.size && hex::encode(sha.finalize()) == a.sha256,
        "attachment source checksum mismatch"
    );
    Ok(prefix)
}
fn bounded_plain(
    m: &UnitManifest,
    unit: &Path,
    a: &Attachment,
    budget: &mut Budget,
) -> (Vec<Doc>, SourceCoverage, Option<String>) {
    let mut r = SourceCoverage::new(m, a);
    let bytes = match verified_prefix(unit, a, budget.text) {
        Ok(x) => x,
        Err(e) => {
            let w = source_error(m, a, &mut r, e);
            return (vec![], r, Some(w));
        }
    };
    budget.text -= bytes.len() as u64;
    let (valid, invalid) = match std::str::from_utf8(&bytes) {
        Ok(_) => (bytes.len(), false),
        Err(e) => (
            e.valid_up_to(),
            e.error_len().is_some() || bytes.len() as u64 == a.size,
        ),
    };
    let start = if valid >= 3 && bytes.starts_with(&[0xef, 0xbb, 0xbf]) {
        3
    } else {
        0
    };
    let mut docs = Vec::new();
    if valid > start {
        let text = std::str::from_utf8(&bytes[start..valid])
            .expect("validated UTF8 prefix")
            .to_owned();
        let mut v = anchor(a, "text_segment");
        v["start_byte"] = serde_json::json!(start as u64);
        v["end_byte"] = serde_json::json!(valid as u64);
        docs.push(doc(
            a,
            SearchKind::TextSegment,
            format!("{}:v{}:t{start}", a.id, a.version),
            text,
            v,
            None,
        ));
    }
    if valid > 0 {
        r.ranges.push(SourceCoverageRange::Bytes {
            start_byte: 0,
            end_byte: valid as u64,
        });
    }
    let state = if invalid {
        if valid == 0 {
            SourceCoverageState::Unsupported
        } else {
            SourceCoverageState::Partial
        }
    } else if valid as u64 == a.size {
        SourceCoverageState::Complete
    } else {
        SourceCoverageState::Partial
    };
    let detail = match state {
        SourceCoverageState::Complete => None,
        _ if invalid => {
            Some("source is not wholly valid UTF-8; only verified valid prefix indexed".into())
        }
        _ => Some("unit text budget exhausted; verified UTF-8 prefix only".into()),
    };
    if state != SourceCoverageState::Complete && !invalid {
        r.continuation = Some(
            serde_json::json!({"byte_offset":valid as u64,"task_id":Uuid::new_v4().to_string(),"parser_version":1}),
        );
    }
    r.set(state, true, detail.clone());
    let w = detail.as_ref().map(|x| derived_warning(m, a, x));
    (docs, r, w)
}
fn parser_state(status: DerivedParseStatus, complete: bool) -> SourceCoverageState {
    match (status, complete) {
        (DerivedParseStatus::Complete, true) => SourceCoverageState::Complete,
        (DerivedParseStatus::Unsupported, _) => SourceCoverageState::Unsupported,
        _ => SourceCoverageState::Partial,
    }
}
fn bounded_html(
    m: &UnitManifest,
    unit: &Path,
    a: &Attachment,
    budget: &mut Budget,
) -> (Vec<Doc>, SourceCoverage, Option<String>) {
    let mut r = SourceCoverage::new(m, a);
    let path = match verify_source(unit, a) {
        Ok(p) => p,
        Err(e) => {
            let w = source_error(m, a, &mut r, e);
            return (vec![], r, Some(w));
        }
    };
    let result = litshop_publication::extract_html_index_whole_blocks(
        &path,
        None,
        budget.text as usize,
        budget.markup,
        budget.html_segments,
    );
    if let Err(e) = verify_source(unit, a) {
        let w = source_error(m, a, &mut r, e);
        return (vec![], r, Some(w));
    }
    let result = match result {
        Ok(x)
            if x.consumed_bytes as u64 <= budget.text
                && x.consumed_markup_bytes <= budget.markup
                && x.segments.len() <= budget.html_segments as usize =>
        {
            x
        }
        other => {
            budget.markup = 0;
            let detail = match other {
                Ok(_) => "HTML extractor exceeded requested budget".into(),
                Err(e) => format!("HTML semantic parser: {e:#}"),
            };
            r.set(SourceCoverageState::Unsupported, true, Some(detail.clone()));
            return (vec![], r, Some(derived_warning(m, a, &detail)));
        }
    };
    budget.text -= result.consumed_bytes as u64;
    budget.markup -= result.consumed_markup_bytes;
    budget.html_segments -= result.segments.len() as u32;
    let scope = result.scope;
    let mut docs = Vec::new();
    for s in result.segments {
        let mut v = anchor(a, "html_section");
        v["block_index"] = serde_json::json!(s.block_index);
        v["fragment"] = serde_json::json!(s.fragment);
        v["heading_level"] = serde_json::json!(s.heading_level);
        v["start_byte"] = serde_json::json!(s.start_byte);
        v["end_byte"] = serde_json::json!(s.end_byte);
        v["scope"] = serde_json::json!(scope);
        r.ranges.push(SourceCoverageRange::HtmlSegment {
            block_index: s.block_index,
            fragment: s.fragment,
            start_byte: s.start_byte,
            end_byte: s.end_byte,
        });
        docs.push(doc(
            a,
            SearchKind::HtmlSection,
            format!(
                "{}:v{}:h{}:{}",
                a.id, a.version, s.block_index, s.start_byte
            ),
            s.text,
            v,
            None,
        ));
    }
    r.total_segments = Some(result.total_blocks as u64);
    r.continuation = result
        .next_cursor
        .map(|c| serde_json::json!({"block_index":c.block_index,"byte_offset":c.byte_offset,"task_id":Uuid::new_v4().to_string(),"parser_version":1}));
    let state = parser_state(result.status, result.complete);
    let detail = if state == SourceCoverageState::Complete {
        None
    } else {
        Some(
            result
                .warning
                .unwrap_or_else(|| "HTML semantic projection incomplete".into()),
        )
    };
    r.set(state, true, detail.clone());
    let w = detail.as_ref().map(|x| derived_warning(m, a, x));
    (docs, r, w)
}
fn bounded_caption(
    m: &UnitManifest,
    unit: &Path,
    a: &Attachment,
    budget: &mut Budget,
) -> (Vec<Doc>, SourceCoverage, Option<String>) {
    let mut r = SourceCoverage::new(m, a);
    let path = match verify_source(unit, a) {
        Ok(p) => p,
        Err(e) => {
            let w = source_error(m, a, &mut r, e);
            return (vec![], r, Some(w));
        }
    };
    let format = if r.kind == SourceCoverageKind::SubtitleVtt {
        litshop_publication::CaptionFormat::WebVtt
    } else {
        litshop_publication::CaptionFormat::Srt
    };
    let result = litshop_publication::extract_caption_index(
        &path,
        format,
        None,
        budget.text as usize,
        budget.caption_source,
        budget.caption_cues,
    );
    if let Err(e) = verify_source(unit, a) {
        let w = source_error(m, a, &mut r, e);
        return (vec![], r, Some(w));
    }
    let result = match result {
        Ok(x)
            if x.consumed_bytes as u64 <= budget.text
                && x.consumed_source_bytes <= budget.caption_source
                && x.cues.len() <= budget.caption_cues as usize =>
        {
            x
        }
        other => {
            budget.caption_source = 0;
            let detail = match other {
                Ok(_) => "caption extractor exceeded requested budget".into(),
                Err(e) => format!("caption parser: {e:#}"),
            };
            r.set(SourceCoverageState::Unsupported, true, Some(detail.clone()));
            return (vec![], r, Some(derived_warning(m, a, &detail)));
        }
    };
    budget.text -= result.consumed_bytes as u64;
    budget.caption_source -= result.consumed_source_bytes;
    budget.caption_cues -= result.cues.len() as u32;
    let mut docs = Vec::new();
    for c in result.cues {
        let mut v = anchor(a, "subtitle_cue");
        v["cue"] = serde_json::json!(c.cue);
        v["cue_id"] = serde_json::json!(c.id);
        v["start_ms"] = serde_json::json!(c.start_ms);
        v["end_ms"] = serde_json::json!(c.end_ms);
        r.ranges.push(SourceCoverageRange::SubtitleCue {
            cue: c.cue,
            start_ms: c.start_ms,
            end_ms: c.end_ms,
        });
        docs.push(doc(
            a,
            SearchKind::SubtitleCue,
            format!("{}:v{}:s{}", a.id, a.version, c.cue),
            c.text,
            v,
            Some(c.start_ms),
        ));
    }
    r.total_segments = result.total_cues.map(u64::from);
    r.continuation = result
        .next_cue
        .map(|cue| serde_json::json!({"next_cue":cue,"task_id":Uuid::new_v4().to_string(),"parser_version":1}));
    let state = parser_state(result.status, result.complete);
    let detail = if state == SourceCoverageState::Complete {
        None
    } else {
        Some(
            result
                .warning
                .unwrap_or_else(|| "caption projection incomplete".into()),
        )
    };
    r.set(state, true, detail.clone());
    let w = detail.as_ref().map(|x| derived_warning(m, a, x));
    (docs, r, w)
}
pub(super) fn project_textual(
    m: &UnitManifest,
    unit: &Path,
    a: &Attachment,
    budget: &mut Budget,
) -> (Vec<Doc>, SourceCoverage, Option<String>) {
    match SourceCoverageKind::for_attachment(a) {
        SourceCoverageKind::PlainText => bounded_plain(m, unit, a, budget),
        SourceCoverageKind::Html => bounded_html(m, unit, a, budget),
        SourceCoverageKind::SubtitleVtt | SourceCoverageKind::SubtitleSrt => {
            bounded_caption(m, unit, a, budget)
        }
        _ => unreachable!("text source classification"),
    }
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
    fn q(text: &str, kind: SearchKind) -> SearchQuery {
        SearchQuery {
            text: text.into(),
            kinds: vec![kind],
            ..Default::default()
        }
    }
    fn add(
        lib: &mut Library,
        id: &str,
        dir: &Path,
        name: &str,
        bytes: &[u8],
    ) -> Result<Attachment> {
        let path = dir.join(name);
        fs::write(&path, bytes)?;
        lib.add_attachment(id, &path)?;
        Ok(lib.load(id)?.attachments.last().unwrap().clone())
    }
    fn record<'a>(rows: &'a [SourceCoverage], a: &Attachment) -> &'a SourceCoverage {
        let r = rows.iter().find(|r| r.attachment_id == a.id).unwrap();
        assert_eq!(r.attachment_version, a.version);
        assert_eq!(r.attachment_sha256, a.sha256);
        r
    }
    fn ready(root: &Path) -> Result<bool> {
        let db = read_only_db(root)?;
        Ok(db.query_row(
            "SELECT ready FROM search_negative_state WHERE singleton=1",
            [],
            |r| r.get(0),
        )?)
    }
    #[test]
    fn mixed_visible_html_plain_caption_pdf_receipt_media_and_independent_restore() -> Result<()> {
        super::super::negative::with_test_setting(true, || -> Result<()> {
            let td = tempfile::tempdir()?;
            let root = td.path().join("lib");
            let mut lib = Library::open(&root)?;
            let id = lib.create("native mixed unit")?;
            let html=add(&mut lib,&id,td.path(),"source.html",br#"<html><head><style>.hide{display:none}</style></head><body><h1 id="intro">visiblehtmlmarker</h1><p>Semantic text</p><script>hiddenscriptmarker</script><div hidden>hiddenattrmarker</div><p style="display:none">hiddencssmarker</p></body></html>"#)?;
            let plain_bytes = "exactplainmarker 中文".as_bytes();
            let plain = add(&mut lib, &id, td.path(), "source.txt", plain_bytes)?;
            let vtt=add(&mut lib,&id,td.path(),"source.vtt",b"WEBVTT\n\nNOTE hiddennotemarker\n\ncue-one\n00:00:01.250 --> 00:00:02.750\nvisiblecaptionmarker\n\n00:00:03.000 --> 00:00:04.000\nsecondcue\n")?;
            let srt = add(
                &mut lib,
                &id,
                td.path(),
                "source.srt",
                b"1\r\n00:00:03,125 --> 00:00:04,250\r\nexactsubripmarker\r\n",
            )?;
            let pdf_path = td.path().join("source.pdf");
            let texts = pdf_fixture::write_text_pdf(&pdf_path, 2, 3)?;
            lib.add_attachment(&id, &pdf_path)?;
            let pdf = lib.load(&id)?.attachments.last().unwrap().clone();
            let media = add(
                &mut lib,
                &id,
                td.path(),
                "opaque.mp4",
                b"opaque media source bytes, not an invented transcript",
            )?;
            let rows = lib.source_coverage(&id)?;
            assert_eq!(rows.len(), 6);
            for a in [&html, &plain, &vtt, &srt] {
                let r = record(&rows, a);
                assert_eq!(r.state, SourceCoverageState::Complete);
                assert!(r.verified_source);
                assert!(r.expected_fulltext);
            }
            assert_eq!(
                record(&rows, &pdf).state,
                SourceCoverageState::ExtractionPending
            );
            assert_eq!(
                record(&rows, &media).state,
                SourceCoverageState::MetadataOnly
            );
            assert!(!record(&rows, &media).expected_fulltext);
            assert!(!record(&rows, &media).verified_source);
            assert_eq!(lib.index_actionable_coverage_gaps()?, vec![(SourceCoverageState::ExtractionPending, 1)]);
            assert!(
                lib.index_status()?.complete,
                "pending PDF extraction is typed, not structural index failure"
            );
            assert!(!lib.index_status()?.source_coverage_complete);
            assert!(
                !ready(&root)?,
                "no absence certificate during incomplete expected coverage"
            );
            let h = lib.search_advanced(&q("visiblehtmlmarker", SearchKind::HtmlSection))?;
            assert_eq!(h.len(), 1);
            let h = &h[0];
            assert_eq!(h.attachment_id.as_deref(), Some(html.id.as_str()));
            assert!(h.page.is_none());
            let anchor = h.anchor.as_ref().unwrap();
            assert_eq!(anchor["kind"], "html_section");
            assert_eq!(anchor["fragment"], "intro");
            assert_eq!(anchor["attachment_sha256"], html.sha256);
            for hidden in [
                "hiddenscriptmarker",
                "hiddenattrmarker",
                "hiddencssmarker",
                "hiddennotemarker",
            ] {
                assert!(lib.search(hidden)?.is_empty(), "{hidden} falsely indexed");
            }
            let p = lib.search_advanced(&q("exactplainmarker", SearchKind::TextSegment))?;
            assert_eq!(p.len(), 1);
            let pa = p[0].anchor.as_ref().unwrap();
            assert_eq!(pa["start_byte"], 0);
            assert_eq!(pa["end_byte"], plain_bytes.len());
            assert_eq!(pa["attachment_sha256"], plain.sha256);
            let v = lib.search_advanced(&q("visiblecaptionmarker", SearchKind::SubtitleCue))?;
            assert_eq!(v.len(), 1);
            let va = v[0].anchor.as_ref().unwrap();
            assert_eq!(va["cue"], 1);
            assert_eq!(va["cue_id"], "cue-one");
            assert_eq!(va["start_ms"], 1250);
            assert_eq!(va["end_ms"], 2750);
            assert_eq!(v[0].timestamp_ms, Some(1250));
            assert!(v[0].page.is_none());
            let s = lib.search_advanced(&q("exactsubripmarker", SearchKind::SubtitleCue))?;
            assert_eq!(s.len(), 1);
            assert_eq!(s[0].anchor.as_ref().unwrap()["start_ms"], 3125);
            assert_eq!(s[0].anchor.as_ref().unwrap()["end_ms"], 4250);
            let pages = texts
                .into_iter()
                .enumerate()
                .map(|(i, text)| PageText {
                    attachment_id: pdf.id.clone(),
                    attachment_version: pdf.version,
                    page: i as u32 + 1,
                    text,
                    extractor: "actual-authored-fixture".into(),
                })
                .collect::<Vec<_>>();
            assert!(lib
                .replace_page_text_complete(&id, &pdf.id, pdf.version, &pages[..1], 2)
                .is_err());
            lib.replace_page_text(&id, &pdf.id, pdf.version, &pages)?;
            assert_eq!(
                record(&lib.source_coverage(&id)?, &pdf).state,
                SourceCoverageState::Partial
            );
            lib.replace_page_text_complete(&id, &pdf.id, pdf.version, &pages, 2)?;
            let sum = lib.index_source_coverage_summary()?;
            assert!(sum.source_coverage_complete);
            assert_eq!(sum.expected_sources, 5);
            assert_eq!(sum.metadata_only, 1);
            assert!(lib.index_status()?.source_coverage_complete);
            assert!(ready(&root)?);
            let ph = lib.search_advanced(&q("pagebenchmark0002", SearchKind::PdfPage))?;
            assert_eq!(ph.len(), 1);
            assert_eq!(
                ph[0].anchor.as_ref().unwrap()["attachment_sha256"],
                pdf.sha256
            );
            let reader = LibraryReader::open(&root)?;
            assert_eq!(
                reader.indexed_source_coverage(&id)?,
                lib.source_coverage(&id)?
            );
            lib.verify_index()?;
            lib.verify_unit(&id)?;
            let archive = td.path().join("mixed.lit");
            lib.export_lit(&id, &archive)?;
            let dst = td.path().join("restored");
            let mut restored = Library::open(&dst)?;
            assert_eq!(restored.import_lit(&archive)?, id);
            let rrows = restored.source_coverage(&id)?;
            assert_eq!(record(&rrows, &html).state, SourceCoverageState::Complete);
            assert_eq!(
                record(&rrows, &vtt).ranges,
                record(&lib.source_coverage(&id)?, &vtt).ranges
            );
            assert_eq!(
                record(&rrows, &pdf).state,
                SourceCoverageState::ExtractionPending
            );
            assert!(!restored.index_status()?.source_coverage_complete);
            restored.replace_page_text_complete(&id, &pdf.id, pdf.version, &pages, 2)?;
            assert!(restored.index_status()?.source_coverage_complete);
            restored.rebuild_index()?;
            restored.verify_index()?;
            assert_eq!(
                restored.search_advanced(&q("visiblecaptionmarker", SearchKind::SubtitleCue))?,
                v
            );
            assert_eq!(
                fs::read(restored.attachment_path(&id, &plain.id)?)?,
                plain_bytes
            );
            restored.verify_unit(&id)?;
            Ok(())
        })
    }

    #[test]
    fn legacy_large_html_warning_retries_only_affected_unit_on_upgrade() -> Result<()> {
        super::super::negative::with_test_setting(false, || -> Result<()> {
            let td = tempfile::tempdir()?;
            let root = td.path().join("lib");
            let mut lib = Library::open(&root)?;
            let id = lib.create("large snapshot")?;
            let good = lib.create("unrelated literature")?;
            lib.add_note(&good, "unaffected independent evidence")?;
            // A real >16 MiB snapshot: opaque inline resource and visible
            // research text at the end. Never rewrite its original bytes.
            let mut bytes = b"<html><body><p>firstvisiblemarker</p><img src=\"data:image/png;base64,".to_vec();
            bytes.extend(std::iter::repeat_n(b'A', 17 * 1024 * 1024));
            bytes.extend_from_slice(b"\" alt=\"inline resource\"><p>largehtmltailmarker</p></body></html>");
            let a = add(&mut lib, &id, td.path(), "large.html", &bytes)?;
            let before = lib.source_coverage(&id)?;
            let mut legacy = record(&before, &a).clone();
            let revision = lib.load(&id)?.revision;
            let good_row: i64 = lib.db.query_row(
                "SELECT rowid FROM search_docs WHERE unit_id=?1 AND kind='metadata'",
                [&good], |r| r.get(0),
            )?;
            // Simulate exactly the v14 persisted parser limitation, whether
            // the linked publication parser is still old or already fixed.
            // This is a disposable index fixture, not an authority mutation.
            let detail = "HTML source exceeds parser markup limit; no partial raw-markup projection";
            legacy.ranges.clear();
            legacy.total_segments = Some(0);
            legacy.continuation = None;
            legacy.set(SourceCoverageState::Unsupported, true, Some(detail.into()));
            let warning = derived_warning(&lib.load(&id)?, &a, detail);
            let tx = lib.db.unchecked_transaction()?;
            for table in ["search_fts", "search_trigram"] {
                tx.execute(&format!("DELETE FROM {table} WHERE rowid IN (SELECT rowid FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind='html_section')"), params![id,a.id])?;
            }
            tx.execute("DELETE FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind='html_section'",params![id,a.id])?;
            tx.execute("UPDATE source_coverage SET state='unsupported',coverage_json=?1 WHERE unit_id=?2 AND attachment_id=?3",params![serde_json::to_string(&legacy)?,id,a.id])?;
            let warnings = serde_json::to_string(&vec![warning])?;
            tx.execute("UPDATE unit_projection SET warnings=?1 WHERE id=?2", params![warnings,id])?;
            tx.execute("UPDATE index_generation SET warnings=?1 WHERE singleton=1", [&warnings])?;
            tx.execute_batch("PRAGMA user_version=14;")?;
            tx.commit()?;
            let original = lib.attachment_path(&id, &a.id)?;
            drop(lib);

            let mut lib = Library::open_metadata_ready(&root)?;
            assert_eq!(lib.last_index_refresh().reindexed, 1);
            assert_eq!(lib.last_index_refresh().reused, 1);
            assert_eq!(lib.index_status()?.pending, 1);
            let status = lib.complete_index_step(1)?;
            assert!(status.complete && status.source_coverage_complete);
            assert_eq!(lib.load(&id)?.revision, revision);
            assert_eq!(fs::read(&original)?, bytes);
            assert_eq!(record(&lib.source_coverage(&id)?, &a).state, SourceCoverageState::Complete);
            assert_eq!(lib.search_advanced(&q("largehtmltailmarker", SearchKind::HtmlSection))?.len(),1);
            assert_eq!(lib.db.query_row("SELECT rowid FROM search_docs WHERE unit_id=?1 AND kind='metadata'",[&good],|r| r.get::<_,i64>(0))?,good_row);
            lib.verify_unit(&id)?;
            lib.verify_index()?;
            drop(lib);
            let reopened = Library::open(&root)?;
            assert!(reopened.last_index_refresh().fast_path);
            assert_eq!(reopened.summary_count()?, 2);
            Ok(())
        })
    }

    #[test]
    fn verified_plain_prefix_exact_utf8_boundary_and_malformed_source_sync_classification(
    ) -> Result<()> {
        super::super::negative::with_test_setting(true, || -> Result<()> {
            let td = tempfile::tempdir()?;
            let root = td.path().join("lib");
            let mut lib = Library::open(&root)?;
            let id = lib.create("bounded prefix")?;
            let bytes = "abc中TAIL".as_bytes();
            let a = add(&mut lib, &id, td.path(), "source.txt", bytes)?;
            let m = lib.load(&id)?;
            let mut budget = Budget::default();
            budget.text = 4;
            let (docs, r, w) = project_textual(&m, &lib.unit_path(&id)?, &a, &mut budget);
            assert_eq!(r.state, SourceCoverageState::Partial);
            assert!(r.verified_source);
            assert_eq!(docs[0].body, "abc");
            assert_eq!(
                r.ranges,
                vec![SourceCoverageRange::Bytes {
                    start_byte: 0,
                    end_byte: 3
                }]
            );
            assert_eq!(r.continuation.unwrap()["byte_offset"], 3);
            assert!(is_verified_derived_warning(&w.unwrap()));
            let bad = add(
                &mut lib,
                &id,
                td.path(),
                "malformed.txt",
                b"valid prefix\xffhiddenafterbad",
            );
            let bad = bad?;
            let rows = lib.source_coverage(&id)?;
            let r = record(&rows, &bad);
            assert_eq!(r.state, SourceCoverageState::Partial);
            assert!(r.verified_source);
            assert!(lib.search("hiddenafterbad")?.is_empty());
            assert!(!lib.index_status()?.complete);
            assert!(!lib.index_status()?.source_coverage_complete);
            assert!(!ready(&root)?);
            assert!(lib.projection_has_only_verified_derived_source_warnings()?);
            assert_eq!(lib.list_unit_ids()?, vec![id.clone()]);
            // Same-size source mutation must not be mistaken for a bounded
            // parser warning or indexed with declared original identity.
            let path = lib.attachment_path(&id, &a.id)?;
            let mut perm = fs::metadata(&path)?.permissions();
            perm.set_readonly(false);
            fs::set_permissions(&path, perm)?;
            let mut changed = bytes.to_vec();
            changed[0] = b'x';
            fs::write(&path, &changed)?;
            lib.refresh_projection(true)?;
            let r = lib.source_coverage(&id)?;
            assert_eq!(record(&r, &a).state, SourceCoverageState::SourceCorrupt);
            assert!(!record(&r, &a).verified_source);
            assert!(lib.list_unit_ids().is_err());
            assert!(lib.verify_unit(&id).is_err());
            fs::write(&path, bytes)?;
            lib.refresh_projection(true)?;
            assert!(lib.projection_has_only_verified_derived_source_warnings()?);
            assert_eq!(lib.list_unit_ids()?, vec![id]);
            Ok(())
        })
    }
}
