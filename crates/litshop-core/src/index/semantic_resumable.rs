//! Durable continuation of exact immutable HTML/EPUB/caption semantic sources.
//! Each bounded parse operates on the original local bytes, verified before
//! and after. Only committed coverage and matching derived rows are resumed.
use super::*;
use litshop_publication::{
    CaptionFormat, DerivedParseStatus, EpubReader, HtmlIndexCursor, HTML_INDEX_SCOPE,
};

const PARSER_VERSION: u32 = 1;
const MAX_STEP_BYTES: u64 = 32 * 1024 * 1024;
const MAX_STEP_RECORDS: u32 = 10_000;
const MAX_SOURCE_RANGES: usize = 200_000;
const MAX_MARKUP_WORK: u64 = 128 * 1024 * 1024;
#[cfg(test)]
thread_local! { static FAIL_BEFORE_COMMIT:std::cell::Cell<bool>=const{std::cell::Cell::new(false)}; }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, PartialOrd, Ord)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SemanticPosition {
    Html { block_index: u32, byte_offset: u32 },
    Epub { chapter: u32 },
    Subtitle { cue: u32 },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SemanticIndexCursor {
    pub unit_id: String,
    pub unit_revision: u64,
    pub attachment_id: String,
    pub attachment_version: u64,
    pub attachment_sha256: String,
    pub source_bytes: u64,
    pub kind: SourceCoverageKind,
    pub parser_version: u32,
    pub task_id: String,
    pub position: SemanticPosition,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SemanticIndexProgress {
    pub coverage: SourceCoverage,
    pub next: Option<SemanticIndexCursor>,
}
pub(super) fn semantic_kind(k: &SourceCoverageKind) -> Option<SearchKind> {
    match k {
        SourceCoverageKind::Html => Some(SearchKind::HtmlSection),
        SourceCoverageKind::Epub => Some(SearchKind::EpubChapter),
        SourceCoverageKind::SubtitleVtt | SourceCoverageKind::SubtitleSrt => {
            Some(SearchKind::SubtitleCue)
        }
        _ => None,
    }
}
fn get_position(k: &SourceCoverageKind, value: &serde_json::Value) -> Option<SemanticPosition> {
    let u32_field = |key| u32::try_from(value.get(key)?.as_u64()?).ok();
    match k {
        SourceCoverageKind::Html => Some(SemanticPosition::Html {
            block_index: u32_field("block_index")?,
            byte_offset: u32_field("byte_offset")?,
        }),
        SourceCoverageKind::Epub => Some(SemanticPosition::Epub {
            chapter: u32_field("next_chapter")?,
        }),
        SourceCoverageKind::SubtitleVtt | SourceCoverageKind::SubtitleSrt => {
            Some(SemanticPosition::Subtitle {
                cue: u32_field("next_cue")?,
            })
        }
        _ => None,
    }
}
fn continuation(pos: &SemanticPosition, task: &str) -> serde_json::Value {
    match pos {
        SemanticPosition::Html {
            block_index,
            byte_offset,
        } => {
            serde_json::json!({"block_index":block_index,"byte_offset":byte_offset,"task_id":task,"parser_version":PARSER_VERSION})
        }
        SemanticPosition::Epub { chapter } => {
            serde_json::json!({"next_chapter":chapter,"task_id":task,"parser_version":PARSER_VERSION})
        }
        SemanticPosition::Subtitle { cue } => {
            serde_json::json!({"next_cue":cue,"task_id":task,"parser_version":PARSER_VERSION})
        }
    }
}
impl SemanticIndexCursor {
    fn from_coverage(r: &SourceCoverage) -> Option<Self> {
        if r.state != SourceCoverageState::Partial || !r.verified_source {
            return None;
        }
        let v = r.continuation.as_ref()?;
        let task_id = v.get("task_id")?.as_str()?;
        if task_id.is_empty()
            || task_id.len() > 128
            || v.get("parser_version")?.as_u64() != Some(PARSER_VERSION as u64)
        {
            return None;
        }
        let position = get_position(&r.kind, v)?;
        if matches!(&position,SemanticPosition::Html{byte_offset,..} if *byte_offset!=0) {
            return None;
        }
        if !position_matches_ranges(&position, &r.ranges) {
            return None;
        }
        Some(Self {
            unit_id: r.unit_id.clone(),
            unit_revision: r.unit_revision,
            attachment_id: r.attachment_id.clone(),
            attachment_version: r.attachment_version,
            attachment_sha256: r.attachment_sha256.clone(),
            source_bytes: r.source_bytes,
            kind: r.kind.clone(),
            parser_version: PARSER_VERSION,
            task_id: task_id.into(),
            position,
        })
    }
}
/// Empty semantic HTML blocks are deliberately omitted. All parts within
/// one reported block must be contiguous; a later block cursor starts at 0.
fn position_matches_ranges(p: &SemanticPosition, ranges: &[SourceCoverageRange]) -> bool {
    let last = ranges.last();
    match (p, last) {
        (SemanticPosition::Html { byte_offset, .. }, None) => *byte_offset == 0,
        (
            SemanticPosition::Html {
                block_index,
                byte_offset,
            },
            Some(SourceCoverageRange::HtmlSegment { block_index: b, .. }),
        ) => block_index > b && *byte_offset == 0,
        (SemanticPosition::Epub { chapter }, None) => *chapter == 1,
        (
            SemanticPosition::Epub { chapter },
            Some(SourceCoverageRange::EpubChapter { chapter: c, .. }),
        ) => c.checked_add(1) == Some(*chapter),
        (SemanticPosition::Subtitle { cue }, None) => *cue == 1,
        (
            SemanticPosition::Subtitle { cue },
            Some(SourceCoverageRange::SubtitleCue { cue: c, .. }),
        ) => c.checked_add(1) == Some(*cue),
        _ => false,
    }
}
pub(super) fn install_schema(db: &Connection) -> Result<()> {
    // Migration for early HTML/caption cursors: attach a fresh local task
    // token. No legacy cursor can override the verified source identity.
    db.execute_batch("
        CREATE TABLE IF NOT EXISTS semantic_resumed(unit_id TEXT NOT NULL,attachment_id TEXT NOT NULL,PRIMARY KEY(unit_id,attachment_id));
        CREATE TRIGGER IF NOT EXISTS semantic_resume_delete AFTER DELETE ON source_coverage BEGIN DELETE FROM semantic_resumed WHERE unit_id=old.unit_id AND attachment_id=old.attachment_id; END;
        UPDATE source_coverage SET coverage_json=json_set(coverage_json,'$.continuation.task_id',lower(hex(randomblob(16))),'$.continuation.parser_version',1)
        WHERE state='partial' AND json_extract(coverage_json,'$.kind') IN ('html','epub','subtitle_vtt','subtitle_srt')
        AND json_extract(coverage_json,'$.continuation') IS NOT NULL AND json_extract(coverage_json,'$.continuation.task_id') IS NULL;
    ")?;
    Ok(())
}
/// Older HTML projections split arbitrary UTF-8 ranges. Remove only the
/// affected source's disposable rows and mark it as an explicit new
/// whole-block continuation. Unaffected plaintext/EPUB/subtitles and native
/// authority remain unchanged. Called inside the additive schema migration.
pub(super) fn migrate_legacy_html(db: &Connection) -> Result<()> {
    let mut q=db.prepare("SELECT c.coverage_json FROM source_coverage c WHERE json_extract(c.coverage_json,'$.kind')='html' AND json_extract(c.coverage_json,'$.verified_source')=1 AND (json_extract(c.coverage_json,'$.continuation.byte_offset')>0 OR EXISTS(SELECT 1 FROM search_docs d WHERE d.unit_id=c.unit_id AND d.attachment_id=c.attachment_id AND d.kind='html_section' AND json_extract(d.anchor,'$.start_byte')>0))")?;
    let affected = q
        .query_map([], |row| row.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    drop(q);
    if affected.is_empty() {
        return Ok(());
    }
    let mut g = generation(db)?;
    for raw in affected {
        let mut r: SourceCoverage = serde_json::from_str(&raw)?;
        for table in ["search_fts", "search_trigram"] {
            db.execute(&format!("DELETE FROM {table} WHERE rowid IN(SELECT rowid FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind='html_section')"),params![r.unit_id,r.attachment_id])?;
        }
        db.execute(
            "DELETE FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind='html_section'",
            params![r.unit_id, r.attachment_id],
        )?;
        db.execute(
            "DELETE FROM semantic_resumed WHERE unit_id=?1 AND attachment_id=?2",
            params![r.unit_id, r.attachment_id],
        )?;
        let detail =
            "HTML legacy split records invalidated; verified whole-block re-projection pending"
                .to_string();
        r.ranges.clear();
        r.total_segments = None;
        r.continuation = Some(continuation(
            &SemanticPosition::Html {
                block_index: 0,
                byte_offset: 0,
            },
            &Uuid::new_v4().to_string(),
        ));
        r.set(SourceCoverageState::Partial, true, Some(detail.clone()));
        db.execute("UPDATE source_coverage SET state='partial',coverage_json=?1 WHERE unit_id=?2 AND attachment_id=?3",params![serde_json::to_string(&r)?,r.unit_id,r.attachment_id])?;
        let prefix = format!(
            "{} [verified-derived-source] {}: ",
            r.unit_id, r.attachment_id
        );
        let warning = format!("{prefix}{detail}");
        let raw: String = db.query_row(
            "SELECT warnings FROM unit_projection WHERE id=?1",
            [&r.unit_id],
            |row| row.get(0),
        )?;
        let mut warnings: Vec<String> = serde_json::from_str(&raw)?;
        warnings.retain(|w| !w.starts_with(&prefix));
        warnings.push(warning.clone());
        warnings.sort();
        g.warnings.retain(|w| !w.starts_with(&prefix));
        g.warnings.push(warning);
        db.execute(
            "UPDATE unit_projection SET warnings=?1 WHERE id=?2",
            params![serde_json::to_string(&warnings)?, r.unit_id],
        )?;
    }
    g.warnings.sort();
    db.execute(
        "UPDATE index_generation SET warnings=?1 WHERE singleton=1",
        params![serde_json::to_string(&g.warnings)?],
    )?;
    db.execute(
        "UPDATE search_negative_state SET ready=0,tracking=0,changes=0 WHERE singleton=1",
        [],
    )?;
    Ok(())
}
fn semantic_rows(db: &Connection) -> Result<Vec<SemanticIndexCursor>> {
    let mut q=db.prepare("SELECT coverage_json FROM source_coverage WHERE state='partial' AND json_extract(coverage_json,'$.kind') IN ('html','epub','subtitle_vtt','subtitle_srt') AND json_extract(coverage_json,'$.continuation.task_id') IS NOT NULL ORDER BY unit_id,attachment_id")?;
    let mut rows = q.query([])?;
    let mut out = vec![];
    while let Some(row) = rows.next()? {
        let r: SourceCoverage = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
        let c = SemanticIndexCursor::from_coverage(&r)
            .ok_or_else(|| anyhow!("invalid semantic continuation identity/range"))?;
        out.push(c);
    }
    Ok(out)
}
fn check_ranges(r: &SourceCoverage) -> Result<()> {
    ensure!(
        r.ranges.len() <= MAX_SOURCE_RANGES,
        "semantic source range limit"
    );
    let mut prior_html: Option<(u32, u32, Option<&str>)> = None;
    for (i, range) in r.ranges.iter().enumerate() {
        match (&r.kind, range) {
            (
                SourceCoverageKind::Html,
                SourceCoverageRange::HtmlSegment {
                    block_index,
                    fragment,
                    start_byte,
                    end_byte,
                },
            ) => {
                ensure!(start_byte < end_byte, "empty semantic HTML range");
                ensure!(
                    *start_byte == 0,
                    "HTML search record must cover a whole canonical block"
                );
                if let Some((b, _, _)) = prior_html {
                    ensure!(*block_index > b, "duplicate or unordered HTML block");
                }
                prior_html = Some((*block_index, *end_byte, fragment.as_deref()));
                if let Some(total) = r.total_segments {
                    ensure!(
                        (*block_index as u64) < total,
                        "HTML block outside declared layout"
                    );
                }
            }
            (SourceCoverageKind::Epub, SourceCoverageRange::EpubChapter { chapter, path }) => {
                ensure!(
                    *chapter as usize == i + 1 && !path.is_empty(),
                    "EPUB chapter coverage gap"
                );
            }
            (
                SourceCoverageKind::SubtitleVtt | SourceCoverageKind::SubtitleSrt,
                SourceCoverageRange::SubtitleCue {
                    cue,
                    start_ms,
                    end_ms,
                },
            ) => {
                ensure!(
                    *cue as usize == i + 1 && start_ms < end_ms,
                    "subtitle cue coverage gap or invalid time"
                );
            }
            _ => bail!("semantic coverage kind mismatch"),
        }
    }
    if r.state == SourceCoverageState::Complete {
        ensure!(
            r.verified_source && r.continuation.is_none() && r.total_segments.is_some(),
            "semantic completion without verified terminal extent"
        );
        if r.kind != SourceCoverageKind::Html {
            ensure!(
                r.total_segments == Some(r.ranges.len() as u64),
                "semantic terminal count mismatch"
            );
        }
    }
    if r.continuation.is_some() && r.state == SourceCoverageState::Partial {
        ensure!(
            SemanticIndexCursor::from_coverage(r).is_some(),
            "semantic cursor outside committed range"
        );
    }
    Ok(())
}
fn row_expected(
    r: &SourceCoverage,
    range: &SourceCoverageRange,
) -> (String, serde_json::Value, Option<u64>) {
    let kind = semantic_kind(&r.kind).expect("semantic coverage");
    let mut v = serde_json::json!({"kind":kind.as_str(),"attachment_version":r.attachment_version,"attachment_sha256":r.attachment_sha256});
    let (suffix, time) = match range {
        SourceCoverageRange::HtmlSegment {
            block_index,
            fragment,
            start_byte,
            end_byte,
        } => {
            v["block_index"] = serde_json::json!(block_index);
            v["fragment"] = serde_json::json!(fragment);
            v["start_byte"] = serde_json::json!(start_byte);
            v["end_byte"] = serde_json::json!(end_byte);
            v["scope"] = serde_json::json!(HTML_INDEX_SCOPE);
            (format!("h{block_index}:{start_byte}"), None)
        }
        SourceCoverageRange::EpubChapter { chapter, path } => {
            v["chapter"] = serde_json::json!(chapter);
            v["path"] = serde_json::json!(path);
            (format!("c{chapter}"), None)
        }
        SourceCoverageRange::SubtitleCue {
            cue,
            start_ms,
            end_ms,
        } => {
            v["cue"] = serde_json::json!(cue);
            v["start_ms"] = serde_json::json!(start_ms);
            v["end_ms"] = serde_json::json!(end_ms);
            (format!("s{cue}"), Some(*start_ms))
        }
        _ => unreachable!("semantic range"),
    };
    (
        format!("{}:v{}:{suffix}", r.attachment_id, r.attachment_version),
        v,
        time,
    )
}
/// Verify the exact structural closure of one resumed projection: committed
/// range records, typed anchors, row counts, source IDs and matching extent.
/// HTML canonical offsets rely on parser-verified source identity; no hidden
/// blocks or invented chapter/cue ordinals are synthesized here.
fn verify_rows(db: &Connection, r: &SourceCoverage) -> Result<()> {
    check_ranges(r)?;
    let kind = semantic_kind(&r.kind).ok_or_else(|| anyhow!("nonsemantic marker"))?;
    let mut q=db.prepare_cached("SELECT source_id,body,anchor,page,timestamp_ms FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind=?3 ORDER BY rowid")?;
    let mut rows = q.query(params![r.unit_id, r.attachment_id, kind.as_str()])?;
    for range in &r.ranges {
        let row = rows
            .next()?
            .ok_or_else(|| anyhow!("missing semantic derived row"))?;
        let (id, expected, time) = row_expected(r, range);
        ensure!(
            row.get_ref(0)?.as_str()? == id,
            "semantic source ID mismatch"
        );
        let body = row.get_ref(1)?.as_str()?;
        let actual: serde_json::Value = serde_json::from_str(row.get_ref(2)?.as_str()?)?;
        for (k, value) in expected.as_object().unwrap() {
            ensure!(
                actual.get(k) == Some(value),
                "semantic source anchor mismatch: {k}"
            );
        }
        ensure!(
            row.get::<_, Option<u32>>(3)?.is_none() && row.get::<_, Option<u64>>(4)? == time,
            "semantic page/time mismatch"
        );
        if let SourceCoverageRange::HtmlSegment {
            start_byte,
            end_byte,
            ..
        } = range
        {
            let heading = actual
                .get("heading_level")
                .ok_or_else(|| anyhow!("HTML heading field absent"))?;
            ensure!(
                heading.is_null() || heading.as_u64().is_some_and(|n| (1..=6).contains(&n)),
                "invalid HTML heading level"
            );
            ensure!(
                body.len() as u64 == (*end_byte as u64 - *start_byte as u64),
                "semantic HTML body byte extent mismatch"
            );
        }
    }
    ensure!(rows.next()?.is_none(), "extra semantic derived row");
    Ok(())
}
pub(super) fn verify(db: &Connection) -> Result<()> {
    let bad:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM semantic_resumed s LEFT JOIN source_coverage c ON s.unit_id=c.unit_id AND s.attachment_id=c.attachment_id WHERE c.unit_id IS NULL OR json_extract(c.coverage_json,'$.kind') NOT IN ('html','epub','subtitle_vtt','subtitle_srt'))",[],|r|r.get(0))?;
    ensure!(!bad, "semantic resumed marker identity mismatch");
    let mut q=db.prepare("SELECT coverage_json FROM source_coverage WHERE json_extract(coverage_json,'$.kind') IN ('html','epub','subtitle_vtt','subtitle_srt') AND json_extract(coverage_json,'$.verified_source')=1")?;
    let mut rows = q.query([])?;
    while let Some(row) = rows.next()? {
        let r: SourceCoverage = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
        ensure!(r.verified_source, "semantic resumed source unverified");
        verify_rows(db, &r)?;
    }
    Ok(())
}

struct Batch {
    docs: Vec<PreparedDoc>,
    ranges: Vec<SourceCoverageRange>,
    total: Option<u64>,
    next: Option<SemanticPosition>,
    state: SourceCoverageState,
    detail: Option<String>,
}
fn prepare(
    r: &SourceCoverage,
    range: SourceCoverageRange,
    body: String,
    extra: serde_json::Value,
) -> Result<(PreparedDoc, SourceCoverageRange)> {
    let kind = semantic_kind(&r.kind).ok_or_else(|| anyhow!("not semantic source"))?;
    let (source_id, mut anchor, timestamp_ms) = row_expected(r, &range);
    for (k, v) in extra
        .as_object()
        .ok_or_else(|| anyhow!("invalid semantic extra anchor"))?
    {
        ensure!(anchor.get(k).is_none(), "semantic anchor overwrite");
        anchor[k] = v.clone();
    }
    let folded = body.to_lowercase();
    let doc = Doc {
        kind,
        source_id,
        attachment_id: Some(r.attachment_id.clone()),
        page: None,
        body,
        anchor: Some(anchor.clone()),
        timestamp_ms,
    };
    Ok((
        PreparedDoc {
            doc,
            folded,
            anchor: Some(serde_json::to_string(&anchor)?),
        },
        range,
    ))
}
fn state(status: DerivedParseStatus, complete: bool) -> SourceCoverageState {
    match (status, complete) {
        (DerivedParseStatus::Complete, true) => SourceCoverageState::Complete,
        (DerivedParseStatus::Unsupported, _) => SourceCoverageState::Unsupported,
        _ => SourceCoverageState::Partial,
    }
}
fn derive(
    path: &Path,
    r: &SourceCoverage,
    pos: &SemanticPosition,
    max_bytes: u64,
    max_records: u32,
) -> Result<Batch> {
    let mut batch = Batch {
        docs: vec![],
        ranges: vec![],
        total: r.total_segments,
        next: None,
        state: SourceCoverageState::Partial,
        detail: None,
    };
    match pos {
        SemanticPosition::Html {
            block_index,
            byte_offset,
        } => {
            let x = litshop_publication::extract_html_index_whole_blocks(
                path,
                Some(HtmlIndexCursor {
                    block_index: *block_index,
                    byte_offset: *byte_offset,
                }),
                max_bytes as usize,
                MAX_MARKUP_WORK,
                max_records,
            )?;
            ensure!(
                x.consumed_bytes as u64 <= max_bytes
                    && x.consumed_markup_bytes <= MAX_MARKUP_WORK
                    && x.segments.len() <= max_records as usize
                    && x.scope == HTML_INDEX_SCOPE,
                "HTML parser exceeded projection contract"
            );
            for s in x.segments {
                let range = SourceCoverageRange::HtmlSegment {
                    block_index: s.block_index,
                    fragment: s.fragment,
                    start_byte: s.start_byte,
                    end_byte: s.end_byte,
                };
                let (doc, range) = prepare(
                    r,
                    range,
                    s.text,
                    serde_json::json!({"heading_level":s.heading_level}),
                )?;
                batch.docs.push(doc);
                batch.ranges.push(range);
            }
            if x.consumed_markup_bytes > 0 || x.complete {
                batch.total = Some(x.total_blocks as u64);
            }
            batch.next = x.next_cursor.map(|c| SemanticPosition::Html {
                block_index: c.block_index,
                byte_offset: c.byte_offset,
            });
            batch.state = state(x.status, x.complete);
            batch.detail = x.warning;
        }
        SemanticPosition::Epub { chapter } => {
            let mut reader = match EpubReader::open(path) {
                Ok(reader) => reader,
                Err(e)
                    if e.chain()
                        .any(|cause| cause.downcast_ref::<std::io::Error>().is_some()) =>
                {
                    return Err(e)
                }
                Err(e) => {
                    batch.state = SourceCoverageState::Unsupported;
                    batch.detail = Some(format!("EPUB semantic parser unavailable: {e:#}"));
                    return Ok(batch);
                }
            };
            let x = reader.extract_index_chapters_from(
                *chapter,
                max_bytes as usize,
                max_records.min(5000),
                MAX_MARKUP_WORK,
            )?;
            ensure!(
                x.consumed_bytes as u64 <= max_bytes
                    && x.consumed_markup_bytes <= MAX_MARKUP_WORK
                    && x.chapters.len() <= max_records as usize,
                "EPUB parser exceeded projection contract"
            );
            for c in x.chapters {
                let range = SourceCoverageRange::EpubChapter {
                    chapter: c.chapter,
                    path: c.path,
                };
                let (doc, range) = prepare(r, range, c.text, serde_json::json!({}))?;
                batch.docs.push(doc);
                batch.ranges.push(range);
            }
            batch.total = Some(x.chapter_count as u64);
            batch.next = x
                .next_chapter
                .map(|chapter| SemanticPosition::Epub { chapter });
            batch.state = if x.complete {
                SourceCoverageState::Complete
            } else {
                SourceCoverageState::Partial
            };
            batch.detail = x.warning;
        }
        SemanticPosition::Subtitle { cue } => {
            let format = if r.kind == SourceCoverageKind::SubtitleVtt {
                CaptionFormat::WebVtt
            } else {
                CaptionFormat::Srt
            };
            let x = litshop_publication::extract_caption_index(
                path,
                format,
                Some(*cue),
                max_bytes as usize,
                MAX_MARKUP_WORK,
                max_records,
            )?;
            ensure!(
                x.consumed_bytes as u64 <= max_bytes
                    && x.consumed_source_bytes <= MAX_MARKUP_WORK
                    && x.cues.len() <= max_records as usize,
                "subtitle parser exceeded projection contract"
            );
            for c in x.cues {
                let range = SourceCoverageRange::SubtitleCue {
                    cue: c.cue,
                    start_ms: c.start_ms,
                    end_ms: c.end_ms,
                };
                let (doc, range) = prepare(r, range, c.text, serde_json::json!({"cue_id":c.id}))?;
                batch.docs.push(doc);
                batch.ranges.push(range);
            }
            batch.total = x.total_cues.map(u64::from).or(batch.total);
            batch.next = x.next_cue.map(|cue| SemanticPosition::Subtitle { cue });
            batch.state = state(x.status, x.complete);
            batch.detail = x.warning;
        }
    }
    ensure!(
        batch.next.as_ref().is_none_or(|p| p > pos),
        "semantic budget cannot advance cursor; select a larger bounded step"
    );
    ensure!(
        (batch.state == SourceCoverageState::Complete)
            == (batch.next.is_none() && batch.detail.is_none()),
        "inconsistent semantic parse terminal state"
    );
    if let Some(first) = batch.ranges.first() {
        match (pos, first) {
            (
                SemanticPosition::Html {
                    block_index,
                    byte_offset,
                },
                SourceCoverageRange::HtmlSegment {
                    block_index: b,
                    start_byte: s,
                    ..
                },
            ) => ensure!(
                (b == block_index && s == byte_offset)
                    || (b > block_index && *byte_offset == 0 && *s == 0),
                "HTML batch skipped part of prior block"
            ),
            (
                SemanticPosition::Epub { chapter },
                SourceCoverageRange::EpubChapter { chapter: c, .. },
            ) => ensure!(chapter == c, "EPUB batch skipped chapter"),
            (
                SemanticPosition::Subtitle { cue },
                SourceCoverageRange::SubtitleCue { cue: c, .. },
            ) => ensure!(cue == c, "subtitle batch skipped cue"),
            _ => bail!("semantic batch position mismatch"),
        }
    }
    Ok(batch)
}
fn state_name(state: &SourceCoverageState) -> &'static str {
    match state {
        SourceCoverageState::Complete => "complete",
        SourceCoverageState::Partial => "partial",
        SourceCoverageState::Unsupported => "unsupported",
        SourceCoverageState::SourceCorrupt => "source_corrupt",
        _ => unreachable!("semantic committed state"),
    }
}
fn warning_for(m: &UnitManifest, a: &Attachment, detail: &str) -> String {
    if SourceCoverageKind::for_attachment(a) == SourceCoverageKind::Epub {
        derived_epub_warning(&m.id, &a.id, detail)
    } else {
        source_coverage::derived_warning(m, a, detail)
    }
}
fn update_warnings(
    tx: &Connection,
    g: &mut Generation,
    m: &UnitManifest,
    a: &Attachment,
    mut warnings: Vec<String>,
    warning: Option<String>,
) -> Result<()> {
    let general = source_coverage::derived_warning(m, a, "");
    let epub = derived_epub_warning(&m.id, &a.id, "");
    let retain = |w: &String| !w.starts_with(&general) && !w.starts_with(&epub);
    warnings.retain(retain);
    g.warnings.retain(retain);
    if let Some(w) = warning {
        warnings.push(w.clone());
        g.warnings.push(w);
    }
    warnings.sort();
    g.warnings.sort();
    tx.execute(
        "UPDATE unit_projection SET warnings=?1 WHERE id=?2",
        params![serde_json::to_string(&warnings)?, m.id],
    )?;
    Ok(())
}
/// Re-derive the previously certified semantic prefix/extent using the
/// exact current parser. Compare every retained body, fold, complete anchor
/// and FTS membership, not only source hashes or range IDs. Read-only and
/// bounded per batch; any uncertainty declines retention for this source.
pub(super) fn validate_rebind_source(
    db: &Connection,
    path: &Path,
    r: &SourceCoverage,
) -> Result<()> {
    ensure!(
        r.verified_source
            && matches!(
                r.state,
                SourceCoverageState::Complete | SourceCoverageState::Partial
            ),
        "semantic retention requires verified complete/partial receipt"
    );
    verify_rows(db, r)?;
    let kind = semantic_kind(&r.kind).context("nonsemantic retention source")?;
    let mut position = match r.kind {
        SourceCoverageKind::Html => SemanticPosition::Html {
            block_index: 0,
            byte_offset: 0,
        },
        SourceCoverageKind::Epub => SemanticPosition::Epub { chapter: 1 },
        SourceCoverageKind::SubtitleVtt | SourceCoverageKind::SubtitleSrt => {
            SemanticPosition::Subtitle { cue: 1 }
        }
        _ => bail!("not a semantic source"),
    };
    let expected_cursor = if r.state == SourceCoverageState::Partial {
        Some(
            SemanticIndexCursor::from_coverage(r)
                .context("partial semantic source has no valid resume cursor")?
                .position,
        )
    } else {
        None
    };
    let mut at = 0usize;
    let mut q=db.prepare_cached("SELECT d.body,d.folded,d.anchor,d.page,d.timestamp_ms,EXISTS(SELECT 1 FROM search_fts f WHERE f.rowid=d.rowid),EXISTS(SELECT 1 FROM search_trigram f WHERE f.rowid=d.rowid) FROM search_docs d WHERE d.unit_id=?1 AND d.attachment_id=?2 AND d.kind=?3 AND d.source_id=?4")?;
    loop {
        let remaining = r.ranges.len().saturating_sub(at);
        let records = remaining.min(MAX_STEP_RECORDS as usize) as u32;
        let batch = derive(path, r, &position, MAX_STEP_BYTES, records)?;
        ensure!(
            batch.docs.len() == batch.ranges.len() && batch.ranges.len() <= remaining,
            "reparsed semantic extent exceeds certified prefix"
        );
        for (doc, range) in batch.docs.iter().zip(&batch.ranges) {
            ensure!(
                r.ranges.get(at) == Some(range),
                "semantic reparsed range differs"
            );
            let mut rows = q.query(params![
                r.unit_id,
                r.attachment_id,
                kind.as_str(),
                doc.doc.source_id
            ])?;
            let row = rows.next()?.context("semantic retained row missing")?;
            let actual: serde_json::Value = serde_json::from_str(row.get_ref(2)?.as_str()?)?;
            let expected: serde_json::Value =
                serde_json::from_str(doc.anchor.as_ref().context("semantic anchor missing")?)?;
            ensure!(
                row.get_ref(0)?.as_str()? == doc.doc.body
                    && row.get_ref(1)?.as_str()? == doc.folded
                    && actual == expected
                    && row.get::<_, Option<u32>>(3)?.is_none()
                    && row.get::<_, Option<u64>>(4)? == doc.doc.timestamp_ms
                    && row.get::<_, bool>(5)?
                    && row.get::<_, bool>(6)?,
                "semantic retained body/fold/anchor/FTS differs"
            );
            ensure!(rows.next()?.is_none(), "duplicate retained semantic row");
            at += 1;
        }
        if at == r.ranges.len() {
            if r.state == SourceCoverageState::Complete {
                ensure!(
                    batch.state == SourceCoverageState::Complete
                        && batch.next.is_none()
                        && batch.total == r.total_segments,
                    "semantic replay does not establish complete source extent"
                );
            } else {
                ensure!(
                    batch.next == expected_cursor
                        && (r.total_segments.is_none() || batch.total == r.total_segments),
                    "semantic replay does not establish exact next cursor"
                );
            }
            return Ok(());
        }
        let next = batch
            .next
            .context("semantic replay stopped before certified prefix")?;
        ensure!(
            !batch.ranges.is_empty() && next > position,
            "semantic replay made no progress"
        );
        position = next;
    }
}

impl Library {
    pub fn pending_semantic_indexes(&self) -> Result<Vec<SemanticIndexCursor>> {
        with_search_snapshot(&self.db, |db| {
            ensure!(
                !generation(db)?.dirty,
                "projection needs reconciliation before semantic continuation"
            );
            semantic_rows(db)
        })
    }
    pub fn advance_semantic_index(
        &mut self,
        expected: &SemanticIndexCursor,
        max_bytes: u64,
        max_records: u32,
    ) -> Result<SemanticIndexProgress> {
        ensure!(
            (1..=MAX_STEP_BYTES).contains(&max_bytes)
                && (1..=MAX_STEP_RECORDS).contains(&max_records),
            "semantic step must be 1..=33554432 bytes and 1..=10000 records"
        );
        open_refresh(&mut self.db, &self.root, true)?;
        let old = projection_state(&self.db, &expected.unit_id)?
            .ok_or_else(|| anyhow!("source projection missing"))?;
        let (m, digest) = load_current_digest(&self.root, &expected.unit_id, None)?;
        ensure!(
            !m.deleted
                && old.complete
                && old.revision == m.revision
                && old.manifest_sha256 == digest,
            "source revision changed; inspect fresh cursor"
        );
        let a = m
            .attachments
            .iter()
            .find(|a| a.id == expected.attachment_id)
            .ok_or_else(|| anyhow!("source attachment removed"))?;
        let mut r = source_coverage::for_unit(&self.db, &self.root, &m.id)?
            .into_iter()
            .find(|r| r.attachment_id == a.id)
            .ok_or_else(|| anyhow!("source coverage missing"))?;
        ensure!(
            SemanticIndexCursor::from_coverage(&r).as_ref() == Some(expected),
            "stale or invalid semantic cursor; inspect fresh cursor"
        );
        verify_rows(&self.db, &r)?;
        let unit = self.root.join("units").join(&m.id);
        let path = match source_coverage::verify_source(&unit, a) {
            Ok(path) => path,
            Err(e) => {
                self.invalidate_semantic_source(&m, a, r, old, &e)?;
                return Err(e.context(
                    "semantic source verification failed; obsolete derived rows invalidated",
                ));
            }
        };
        let batch = derive(&path, &r, &expected.position, max_bytes, max_records);
        if let Err(e) = source_coverage::verify_source(&unit, a) {
            self.invalidate_semantic_source(&m, a, r, old, &e)?;
            return Err(e.context(
                "semantic source changed during parse; obsolete derived rows invalidated",
            ));
        }
        let batch = batch?;
        ensure!(
            r.ranges.len().saturating_add(batch.ranges.len()) <= MAX_SOURCE_RANGES,
            "semantic source range hard limit; cannot publish complete coverage"
        );
        r.ranges.extend(batch.ranges);
        if let (Some(old), Some(new)) = (r.total_segments, batch.total) {
            ensure!(
                old == new || old == 0,
                "semantic source terminal count changed"
            );
        }
        r.total_segments = batch.total;
        r.continuation = batch
            .next
            .as_ref()
            .map(|p| continuation(p, &expected.task_id));
        r.set(batch.state, true, batch.detail);
        check_ranges(&r)?;
        let warning = r.detail.as_deref().map(|s| warning_for(&m, a, s));
        let mut g = generation(&self.db)?;
        let tx = self.db.transaction()?;
        let mut fts = FtsWriteBatch::begin(&tx, false)?;
        insert_prepared_docs(&tx, &m.id, batch.docs, true, &mut fts, None)?;
        let changed=tx.execute("UPDATE source_coverage SET state=?1,coverage_json=?2 WHERE unit_id=?3 AND attachment_id=?4 AND unit_revision=?5 AND attachment_version=?6 AND attachment_sha256=?7",
            params![state_name(&r.state),serde_json::to_string(&r)?,m.id,a.id,m.revision,a.version,a.sha256])?;
        ensure!(changed == 1, "source coverage row changed");
        tx.execute(
            "INSERT OR IGNORE INTO semantic_resumed(unit_id,attachment_id) VALUES(?1,?2)",
            params![m.id, a.id],
        )?;
        update_warnings(&tx, &mut g, &m, a, old.warnings, warning)?;
        verify_rows(&tx, &r)?;
        fts.flush(&tx)?;
        let gen = Uuid::new_v4().to_string();
        fts.negative.finish(&tx, &gen, g.pending)?;
        tx.execute(
            "UPDATE index_generation SET generation=?1,dirty=0,warnings=?2 WHERE singleton=1",
            params![gen, serde_json::to_string(&g.warnings)?],
        )?;
        #[cfg(test)]
        ensure!(
            !FAIL_BEFORE_COMMIT.with(|f| f.replace(false)),
            "injected semantic transaction rollback"
        );
        tx.commit()?;
        self.warnings = g.warnings;
        publish_marker(&self.root, &gen)?;
        Ok(SemanticIndexProgress {
            next: SemanticIndexCursor::from_coverage(&r),
            coverage: r,
        })
    }
    fn invalidate_semantic_source(
        &mut self,
        m: &UnitManifest,
        a: &Attachment,
        mut r: SourceCoverage,
        old: ProjectionState,
        error: &anyhow::Error,
    ) -> Result<()> {
        let kind = semantic_kind(&r.kind).ok_or_else(|| anyhow!("not semantic source"))?;
        let mut g = generation(&self.db)?;
        let tx = self.db.transaction()?;
        let fts = FtsWriteBatch::begin(&tx, true)?;
        for table in ["search_fts", "search_trigram"] {
            tx.execute(&format!("DELETE FROM {table} WHERE rowid IN(SELECT rowid FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind=?3)"),params![m.id,a.id,kind.as_str()])?;
        }
        tx.execute(
            "DELETE FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind=?3",
            params![m.id, a.id, kind.as_str()],
        )?;
        tx.execute(
            "DELETE FROM semantic_resumed WHERE unit_id=?1 AND attachment_id=?2",
            params![m.id, a.id],
        )?;
        r.ranges.clear();
        r.continuation = None;
        r.total_segments = None;
        let warning = source_coverage::source_error(m, a, &mut r, anyhow!("{error:#}"));
        tx.execute("UPDATE source_coverage SET state='source_corrupt',coverage_json=?1 WHERE unit_id=?2 AND attachment_id=?3",params![serde_json::to_string(&r)?,m.id,a.id])?;
        update_warnings(&tx, &mut g, m, a, old.warnings, Some(warning))?;
        let gen = Uuid::new_v4().to_string();
        fts.negative.finish(&tx, &gen, g.pending)?;
        tx.execute(
            "UPDATE index_generation SET generation=?1,dirty=0,warnings=?2 WHERE singleton=1",
            params![gen, serde_json::to_string(&g.warnings)?],
        )?;
        tx.commit()?;
        self.warnings = g.warnings;
        publish_marker(&self.root, &gen)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use zip::{write::SimpleFileOptions, ZipWriter};

    fn epub(path: &Path) -> Result<()> {
        let mut zip = ZipWriter::new(File::create(path)?);
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
        zip.start_file("mimetype", opts)?;
        zip.write_all(b"application/epub+zip")?;
        zip.start_file("META-INF/container.xml", opts)?;
        zip.write_all(br#"<container xmlns="urn:oasis:names:tc:opendocument:xmlns:container"><rootfiles><rootfile full-path="OPS/book.opf" media-type="application/oebps-package+xml"/></rootfiles></container>"#)?;
        zip.start_file("OPS/book.opf", opts)?;
        zip.write_all(br#"<package xmlns="http://www.idpf.org/2007/opf"><metadata xmlns:dc="http://purl.org/dc/elements/1.1/"><dc:title>Semantic fixture</dc:title></metadata><manifest><item id="a" href="a.xhtml" media-type="application/xhtml+xml"/><item id="b" href="b.xhtml" media-type="application/xhtml+xml"/><item id="c" href="c.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="a"/><itemref idref="b"/><itemref idref="c"/></spine></package>"#)?;
        for (name, text) in [
            ("a", "epubalphaomega"),
            ("b", "epubbetaomega"),
            ("c", "epubtailomega"),
        ] {
            zip.start_file(format!("OPS/{name}.xhtml"), opts)?;
            write!(zip, "<html><body><p>{text} 文献</p></body></html>")?;
        }
        zip.finish()?;
        Ok(())
    }
    fn query(lib: &Library, text: &str, kind: SearchKind) -> Result<Vec<SearchHit>> {
        lib.search_advanced(&SearchQuery {
            text: text.into(),
            kinds: vec![kind],
            ..Default::default()
        })
    }
    #[test]
    fn semantic_restart_rollback_all_formats_and_exact_source() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("library");
        let pad = d.path().join("budget.txt");
        fs::write(&pad, vec![b' '; 4 * 1024 * 1024])?;
        let html = d.path().join("paper.html");
        let source=format!("<html><body><h2 id='start'>htmlalphaomega</h2><p hidden>hiddenomega</p><p id='mixed'>{}</p><h2 id='tail'>htmltailomega</h2></body></html>","中 α evidence ".repeat(200));
        fs::write(&html, source.as_bytes())?;
        let book = d.path().join("book.epub");
        epub(&book)?;
        let vtt = d.path().join("captions.vtt");
        fs::write(&vtt,"WEBVTT\n\nfirst\n00:00.100 --> 00:01.300\nvttalphaomega\n\nsecond\n00:01.200 --> 00:02.300\nvtttailomega 文献\n")?;
        let srt = d.path().join("captions.srt");
        fs::write(&srt,"1\n00:00:00,125 --> 00:00:01,500\nsrtalphaomega\n\n2\n00:00:01,250 --> 00:00:02,000\nsrttailomega\n")?;
        let mut lib = Library::open(&root)?;
        let unit = lib.create("semantic fixtures")?;
        for f in [&pad, &html, &book, &vtt, &srt] {
            lib.add_attachment(&unit, f)?;
        }
        let original = lib.load(&unit)?;
        lib.refresh_projection(true)?;
        let old = lib.pending_semantic_indexes()?;
        assert_eq!(
            old.len(),
            4,
            "all exact semantic tasks must be queued after shared prefix budget"
        );
        assert!(
            !lib.index_source_coverage_summary()?
                .source_coverage_complete
        );
        let first = old
            .iter()
            .find(|c| c.kind == SourceCoverageKind::Html)
            .unwrap();
        FAIL_BEFORE_COMMIT.with(|f| f.set(true));
        assert!(lib.advance_semantic_index(first, 4096, 1).is_err());
        assert_eq!(lib.pending_semantic_indexes()?, old);
        assert!(query(&lib, "htmlalphaomega", SearchKind::HtmlSection)?.is_empty());
        let progress = lib.advance_semantic_index(first, 4096, 1)?;
        assert!(progress.next.is_some());
        assert_eq!(progress.next.as_ref().unwrap().task_id, first.task_id);
        assert!(lib.advance_semantic_index(first, 4096, 1).is_err());
        assert_eq!(
            query(&lib, "htmlalphaomega", SearchKind::HtmlSection)?.len(),
            1
        );
        let saved = lib.pending_semantic_indexes()?;
        drop(lib);
        let mut lib = Library::open(&root)?;
        assert_eq!(lib.pending_semantic_indexes()?, saved);
        for n in 0..128 {
            let pending = lib.pending_semantic_indexes()?;
            if pending.is_empty() {
                break;
            }
            let c = &pending[0];
            let p = lib.advance_semantic_index(c, 4096, 1)?;
            if let Some(next) = p.next {
                assert!(next.position > c.position);
                assert_eq!(next.task_id, c.task_id);
            }
            assert!(n < 127, "semantic continuation did not converge");
        }
        assert!(lib.pending_semantic_indexes()?.is_empty());
        let summary = lib.index_source_coverage_summary()?;
        assert!(summary.source_coverage_complete && summary.complete == 5);
        let samples = [
            ("htmltailomega", SearchKind::HtmlSection),
            ("epubtailomega", SearchKind::EpubChapter),
            ("vtttailomega", SearchKind::SubtitleCue),
            ("srttailomega", SearchKind::SubtitleCue),
        ];
        for (text, kind) in samples {
            let hits = query(&lib, text, kind)?;
            assert_eq!(hits.len(), 1, "{text}");
            assert_eq!(hits[0].page, None);
            let a = hits[0].anchor.as_ref().unwrap();
            if text.starts_with("html") {
                assert_eq!(a["fragment"], "tail");
            }
            if text.starts_with("epub") {
                assert_eq!(a["chapter"], 3);
                assert_eq!(a["path"], "OPS/c.xhtml");
            }
            if text.starts_with("vtt") {
                assert_eq!(a["start_ms"], 1200);
                assert_eq!(a["end_ms"], 2300);
                assert_eq!(a["cue_id"], "second");
            }
            if text.starts_with("srt") {
                assert_eq!(a["start_ms"], 1250);
                assert_eq!(a["end_ms"], 2000);
            }
        }
        assert!(query(&lib, "hiddenomega", SearchKind::HtmlSection)?.is_empty());
        assert_eq!(lib.load(&unit)?, original);
        lib.verify_unit(&unit)?;
        verify(&lib.db)?;
        assert_eq!(fs::read(&html)?, source.as_bytes());
        Ok(())
    }
    #[test]
    fn unchanged_semantic_rebind_exact_parser_rows_tokens_and_only_changed_source_fallback(
    ) -> Result<()> {
        let td = tempfile::tempdir()?;
        let root = td.path().join("library");
        let mut lib = Library::open(&root)?;
        let id = lib.create("semantic rebind fixture")?;
        let pad = td.path().join("pad.txt");
        fs::write(&pad, vec![b' '; 4 * 1024 * 1024])?;
        let html = td.path().join("paper.html");
        fs::write(&html,"<html><body><h2 id='alpha'>htmlalphaomega</h2><p hidden>hiddenmarker</p><p id='tail'>htmltailomega 文献</p></body></html>")?;
        let book = td.path().join("book.epub");
        epub(&book)?;
        let vtt = td.path().join("paper.vtt");
        fs::write(&vtt,"WEBVTT\n\na\n00:00.100 --> 00:01.300\nvttalphaomega\n\nb\n00:01.200 --> 00:02.300\nvtttailomega\n")?;
        let srt = td.path().join("paper.srt");
        fs::write(&srt,"1\n00:00:00,125 --> 00:00:01,500\nsrtalphaomega\n\n2\n00:00:01,250 --> 00:00:02,000\nsrttailomega\n")?;
        for p in [&pad, &html, &book, &vtt, &srt] {
            lib.add_attachment(&id, p)?;
        }
        // Explicit rebuild reproduces the shared initial extraction budget,
        // so every semantic source has a resumable cursor.
        lib.refresh_projection(true)?;
        let initial = lib.pending_semantic_indexes()?;
        assert_eq!(initial.len(), 4);
        for c in &initial {
            assert!(lib.advance_semantic_index(c, 8192, 1)?.next.is_some());
        }
        let old = lib.pending_semantic_indexes()?;
        assert_eq!(old.len(), 4);
        let rowids = |l: &Library, aid: &str| -> Result<Vec<i64>> {
            let mut s=l.db.prepare("SELECT rowid FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind IN('html_section','epub_chapter','subtitle_cue') ORDER BY rowid")?;
            let rows = s.query_map(params![id, aid], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        };
        let all_rows =
            |l: &Library, cs: &[SemanticIndexCursor]| -> Result<BTreeMap<String, Vec<i64>>> {
                cs.iter()
                    .map(|c| Ok((c.attachment_id.clone(), rowids(l, &c.attachment_id)?)))
                    .collect()
            };
        let before = all_rows(&lib, &old)?;
        assert!(before.values().all(|r| r.len() == 1));
        let original = lib.load(&id)?;
        let mut meta = original.metadata.clone();
        meta.tags.push("rebound-semantic".into());
        lib.set_metadata(&id, meta)?;
        let new = lib.pending_semantic_indexes()?;
        assert_eq!(new.len(), 4);
        for prior in &old {
            let current = new
                .iter()
                .find(|c| c.attachment_id == prior.attachment_id)
                .unwrap();
            assert_eq!(
                current.position, prior.position,
                "semantic cursor reset on metadata edit"
            );
            assert_ne!(current.task_id, prior.task_id);
            assert!(current.unit_revision > prior.unit_revision);
            assert!(lib.advance_semantic_index(prior, 8192, 1).is_err());
        }
        assert_eq!(
            all_rows(&lib, &new)?,
            before,
            "exact semantic projection rows should survive revision"
        );
        lib.add_note(&id, "reviewed semantic note")?;
        let rebound = lib.pending_semantic_indexes()?;
        assert_eq!(all_rows(&lib, &rebound)?, before);
        for prior in &new {
            let current = rebound
                .iter()
                .find(|c| c.attachment_id == prior.attachment_id)
                .unwrap();
            assert_eq!(current.position, prior.position);
            assert_ne!(current.task_id, prior.task_id);
        }
        drop(lib);
        let mut lib = Library::open(&root)?;
        assert_eq!(lib.pending_semantic_indexes()?, rebound);
        loop {
            let pending = lib.pending_semantic_indexes()?;
            let Some(c) = pending.first() else { break };
            lib.advance_semantic_index(c, 8192, 1)?;
        }
        assert!(lib.index_status()?.source_coverage_complete);
        let complete = all_rows(&lib, &rebound)?;
        for (aid, ids) in &before {
            assert!(complete[aid].starts_with(ids));
        }
        let samples = [
            ("htmltailomega", SearchKind::HtmlSection),
            ("epubtailomega", SearchKind::EpubChapter),
            ("vtttailomega", SearchKind::SubtitleCue),
            ("srttailomega", SearchKind::SubtitleCue),
        ];
        let prior_hits = samples
            .iter()
            .map(|(q, k)| Ok(query(&lib, q, *k)?.remove(0)))
            .collect::<Result<Vec<_>>>()?;
        // Unrelated attachment removal must retain all four complete semantic
        // sources, including exact query body, anchor and original identity.
        let pad_id = lib
            .load(&id)?
            .attachments
            .iter()
            .find(|a| a.file_name == "pad.txt")
            .unwrap()
            .id
            .clone();
        lib.remove_attachment(&id, &pad_id, true)?;
        assert_eq!(all_rows(&lib, &rebound)?, complete);
        for ((q, k), prior) in samples.iter().zip(&prior_hits) {
            let hits = query(&lib, q, *k)?;
            assert_eq!(hits.len(), 1);
            assert_eq!(hits[0].anchor, prior.anchor);
            assert_eq!(hits[0].snippet, prior.snippet);
        }
        // Damaged disposable body/fold must disagree with reparse. Other
        // exact sources retain rows; only the affected HTML reprojects.
        let ha = rebound
            .iter()
            .find(|c| c.kind == SourceCoverageKind::Html)
            .unwrap()
            .attachment_id
            .clone();
        let bad = complete[&ha][0];
        lib.db.execute(
            "UPDATE search_docs SET body='fabricatedbody',folded='fabricatedbody' WHERE rowid=?1",
            [bad],
        )?;
        lib.add_note(&id, "repair semantic projection")?;
        assert!(query(&lib, "fabricatedbody", SearchKind::HtmlSection)?.is_empty());
        assert_eq!(
            query(&lib, "htmlalphaomega", SearchKind::HtmlSection)?.len(),
            1
        );
        let after = all_rows(&lib, &rebound)?;
        for (aid, rows) in &complete {
            if aid != &ha {
                assert_eq!(&after[aid], rows, "unaffected semantic rows changed");
            }
        }
        lib.verify_index()?;
        lib.verify_unit(&id)?;
        let current = lib.load(&id)?;
        let archive = td.path().join("native.lit");
        lib.export_lit(&id, &archive)?;
        let mut restored = Library::open(td.path().join("restored"))?;
        restored.import_lit(&archive)?;
        while let Some(c) = restored.pending_semantic_indexes()?.first().cloned() {
            restored.advance_semantic_index(&c, 8192, 1)?;
        }
        assert!(restored.index_status()?.source_coverage_complete);
        assert_eq!(restored.load(&id)?, current);
        for (q, k) in samples {
            assert_eq!(query(&restored, q, k)?, query(&lib, q, k)?);
        }
        for a in &current.attachments {
            assert_eq!(
                fs::read(restored.attachment_path(&id, &a.id)?)?,
                fs::read(lib.attachment_path(&id, &a.id)?)?
            );
        }
        restored.verify_unit(&id)?;
        restored.verify_index()?;
        Ok(())
    }
}

#[cfg(test)]
mod migration_tests {
    use super::*;
    #[test]
    fn legacy_split_html_migration_retains_other_sources_and_rebuilds_exact_block() -> Result<()> {
        let d = tempfile::tempdir()?;
        let root = d.path().join("library");
        let plain = d.path().join("plain.txt");
        fs::write(&plain, "plaintext retained witness")?;
        let html = d.path().join("paper.html");
        fs::write(
            &html,
            "<html><body><p id='witness'>legacycross phrase witness</p></body></html>",
        )?;
        let mut lib = Library::open(&root)?;
        let id = lib.create("migration case")?;
        lib.add_attachment(&id, &plain)?;
        lib.add_attachment(&id, &html)?;
        let manifest = lib.load(&id)?;
        let mut r = source_coverage::for_unit(&lib.db, &root, &id)?
            .into_iter()
            .find(|r| r.kind == SourceCoverageKind::Html)
            .unwrap();
        let body = "legacycross phrase witness";
        let cut = 6;
        let old = [
            SourceCoverageRange::HtmlSegment {
                block_index: 0,
                fragment: Some("witness".into()),
                start_byte: 0,
                end_byte: cut as u32,
            },
            SourceCoverageRange::HtmlSegment {
                block_index: 0,
                fragment: Some("witness".into()),
                start_byte: cut as u32,
                end_byte: body.len() as u32,
            },
        ];
        let qp = SearchQuery {
            text: "plaintext retained witness".into(),
            kinds: vec![SearchKind::TextSegment],
            ..Default::default()
        };
        let before = lib.search_advanced(&qp)?;
        assert_eq!(before.len(), 1);
        let tx = lib.db.transaction()?;
        for table in ["search_fts", "search_trigram"] {
            tx.execute(&format!("DELETE FROM {table} WHERE rowid IN(SELECT rowid FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind='html_section')"),params![id,r.attachment_id])?;
        }
        tx.execute(
            "DELETE FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind='html_section'",
            params![id, r.attachment_id],
        )?;
        let mut batch = FtsWriteBatch::begin(&tx, true)?;
        let (a, _) = prepare(
            &r,
            old[0].clone(),
            body[..cut].into(),
            serde_json::json!({"heading_level":null}),
        )?;
        let (b, _) = prepare(
            &r,
            old[1].clone(),
            body[cut..].into(),
            serde_json::json!({"heading_level":null}),
        )?;
        insert_prepared_docs(&tx, &id, vec![a, b], true, &mut batch, None)?;
        batch.flush(&tx)?;
        r.ranges = old.to_vec();
        tx.execute(
            "UPDATE source_coverage SET coverage_json=?1 WHERE unit_id=?2 AND attachment_id=?3",
            params![serde_json::to_string(&r)?, id, r.attachment_id],
        )?;
        // Exercise the real selective migration against a legacy coherent
        // split projection, without touching original files.
        migrate_legacy_html(&tx)?;
        tx.commit()?;
        let p = lib.pending_semantic_indexes()?;
        assert_eq!(p.len(), 1);
        assert_eq!(
            p[0].position,
            SemanticPosition::Html {
                block_index: 0,
                byte_offset: 0
            }
        );
        assert_eq!(lib.search_advanced(&qp)?, before);
        let qh = SearchQuery {
            text: "legacycross phrase".into(),
            kinds: vec![SearchKind::HtmlSection],
            ..Default::default()
        };
        assert!(lib.search_literal_phrase(&qh)?.is_empty());
        let advanced = lib.advance_semantic_index(&p[0], 1024, 10)?;
        assert!(advanced.next.is_none());
        assert_eq!(advanced.coverage.ranges.len(), 1);
        let hits = lib.search_literal_phrase(&qh)?;
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].anchor.as_ref().unwrap()["fragment"], "witness");
        assert_eq!(lib.load(&id)?, manifest);
        lib.verify_unit(&id)?;
        Ok(())
    }
}
