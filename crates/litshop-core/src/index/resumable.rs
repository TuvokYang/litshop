//! Durable local plaintext continuation. The current projection transaction
//! owns segment rows, exact contiguous coverage and cursor publication.
use super::*;

const OVERLAP: u64 = 64 * 1024;
const MAX_STEP: u64 = 4 * 1024 * 1024;
const PARSER_VERSION: u32 = 1;
#[cfg(test)]
thread_local! { static FAIL_BEFORE_COMMIT:std::cell::Cell<bool>=const{std::cell::Cell::new(false)}; }

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlaintextIndexCursor {
    pub unit_id: String,
    pub unit_revision: u64,
    pub attachment_id: String,
    pub attachment_version: u64,
    pub attachment_sha256: String,
    pub source_bytes: u64,
    pub next_byte: u64,
    pub parser_version: u32,
    pub task_id: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PlaintextIndexProgress {
    pub coverage: SourceCoverage,
    pub next: Option<PlaintextIndexCursor>,
}
impl PlaintextIndexCursor {
    fn from_coverage(r: &SourceCoverage) -> Option<Self> {
        if r.kind != SourceCoverageKind::PlainText
            || r.state != SourceCoverageState::Partial
            || !r.verified_source
        {
            return None;
        }
        let v = r.continuation.as_ref()?;
        if v.get("parser_version")
            .is_some_and(|x| x.as_u64() != Some(PARSER_VERSION as u64))
        {
            return None;
        }
        let next_byte = v.get("byte_offset")?.as_u64()?;
        if next_byte >= r.source_bytes
            || !(r.ranges.is_empty() && next_byte == 0
                || r.ranges
                    == vec![SourceCoverageRange::Bytes {
                        start_byte: 0,
                        end_byte: next_byte,
                    }])
        {
            return None;
        }
        Some(Self {
            unit_id: r.unit_id.clone(),
            unit_revision: r.unit_revision,
            attachment_id: r.attachment_id.clone(),
            attachment_version: r.attachment_version,
            attachment_sha256: r.attachment_sha256.clone(),
            source_bytes: r.source_bytes,
            next_byte,
            parser_version: PARSER_VERSION,
            task_id: r
                .continuation
                .as_ref()?
                .get("task_id")
                .and_then(|v| v.as_str())
                .map(str::to_owned)
                .unwrap_or_else(|| {
                    format!(
                        "legacy:{}:{}:{}",
                        r.unit_id, r.unit_revision, r.attachment_id
                    )
                }),
        })
    }
}
pub(super) fn install_schema(db: &Connection) -> Result<()> {
    db.execute_batch("
        CREATE TABLE IF NOT EXISTS plaintext_resumed(unit_id TEXT NOT NULL,attachment_id TEXT NOT NULL,PRIMARY KEY(unit_id,attachment_id),FOREIGN KEY(unit_id,attachment_id) REFERENCES source_coverage(unit_id,attachment_id) ON DELETE CASCADE);
        CREATE TRIGGER IF NOT EXISTS plaintext_resume_delete AFTER DELETE ON source_coverage BEGIN DELETE FROM plaintext_resumed WHERE unit_id=old.unit_id AND attachment_id=old.attachment_id; END;
        CREATE INDEX IF NOT EXISTS search_docs_attachment_kind ON search_docs(unit_id,attachment_id,kind);
        UPDATE source_coverage SET coverage_json=json_set(coverage_json,'$.continuation.task_id',lower(hex(randomblob(16)))) WHERE state='partial' AND json_extract(coverage_json,'$.kind')='plain_text' AND json_extract(coverage_json,'$.continuation.byte_offset') IS NOT NULL AND json_extract(coverage_json,'$.continuation.task_id') IS NULL;
    ")?;
    Ok(())
}
pub(super) fn verify(db: &Connection) -> Result<()> {
    let bad:bool = db.query_row("SELECT EXISTS(SELECT 1 FROM plaintext_resumed p LEFT JOIN source_coverage c ON p.unit_id=c.unit_id AND p.attachment_id=c.attachment_id WHERE c.unit_id IS NULL OR json_extract(c.coverage_json,'$.kind')!='plain_text')",[],|r|r.get(0))?;
    ensure!(!bad, "resumed plaintext identity mismatch");
    let missing_marker:bool=db.query_row("SELECT EXISTS(SELECT 1 FROM source_coverage c WHERE json_extract(c.coverage_json,'$.kind')='plain_text' AND json_extract(c.coverage_json,'$.total_segments') IS NOT NULL AND NOT EXISTS(SELECT 1 FROM plaintext_resumed p WHERE p.unit_id=c.unit_id AND p.attachment_id=c.attachment_id))",[],|r|r.get(0))?;
    ensure!(!missing_marker, "resumed plaintext marker missing");
    let mut q=db.prepare("SELECT c.coverage_json FROM plaintext_resumed p JOIN source_coverage c ON p.unit_id=c.unit_id AND p.attachment_id=c.attachment_id")?;
    let mut rows = q.query([])?;
    while let Some(row) = rows.next()? {
        let r: SourceCoverage = serde_json::from_str(row.get_ref(0)?.as_str()?)?;
        verify_source_rows(db, &r, true, None)?;
    }
    Ok(())
}
/// Validate exact row closure and optional original bytes before a rebind.
fn verify_source_rows(
    db: &Connection,
    r: &SourceCoverage,
    resumed: bool,
    source: Option<(&Path, &Attachment)>,
) -> Result<()> {
    use std::io::{Seek, SeekFrom};
    let mut file = source
        .map(|(unit, a)| -> Result<File> { Ok(File::open(checked_file(unit, &a.relative_path)?)?) })
        .transpose()?;
    let mut bytes = Vec::<u8>::new();
    ensure!(
        r.verified_source
            && r.expected_fulltext
            && matches!(
                r.state,
                SourceCoverageState::Complete | SourceCoverageState::Partial
            ),
        "invalid resumed plaintext coverage state"
    );
    let asserted_end = match r.ranges.as_slice() {
        [] => 0,
        [SourceCoverageRange::Bytes {
            start_byte: 0,
            end_byte,
        }] => *end_byte,
        _ => bail!("resumed plaintext coverage is not a contiguous prefix"),
    };
    ensure!(
        asserted_end <= r.source_bytes
            && (r.state != SourceCoverageState::Complete
                || (asserted_end == r.source_bytes && r.continuation.is_none())),
        "resumed plaintext completion extent mismatch"
    );
    if let Some(v) = &r.continuation {
        ensure!(
            v["byte_offset"].as_u64() == Some(asserted_end),
            "resumed plaintext continuation/range mismatch"
        );
    }
    let mut seg=db.prepare_cached("SELECT d.source_id,d.body,d.anchor,d.folded,EXISTS(SELECT 1 FROM search_fts f WHERE f.rowid=d.rowid),EXISTS(SELECT 1 FROM search_trigram t WHERE t.rowid=d.rowid),d.page IS NULL,d.timestamp_ms IS NULL FROM search_docs d WHERE d.unit_id=?1 AND d.attachment_id=?2 AND d.kind='text_segment' ORDER BY d.rowid")?;
    let mut rs = seg.query(params![r.unit_id, r.attachment_id])?;
    let mut cursor = 0u64;
    let mut count = 0u64;
    let mut prior_tail = Vec::<u8>::new();
    while let Some(row) = rs.next()? {
        let sid = row.get_ref(0)?.as_str()?;
        let body = row.get_ref(1)?.as_str()?;
        let a: serde_json::Value = serde_json::from_str(row.get_ref(2)?.as_str()?)?;
        ensure!(
            a["kind"] == "text_segment"
                && a["attachment_version"].as_u64() == Some(r.attachment_version)
                && a["attachment_sha256"].as_str() == Some(r.attachment_sha256.as_str()),
            "resumed plaintext anchor/source identity mismatch"
        );
        let start = a["start_byte"]
            .as_u64()
            .ok_or_else(|| anyhow!("segment start missing"))?;
        let end = a["end_byte"]
            .as_u64()
            .ok_or_else(|| anyhow!("segment end missing"))?;
        let effective = a["covered_start_byte"].as_u64().unwrap_or(0);
        ensure!(
            row.get::<_, bool>(4)?
                && row.get::<_, bool>(5)?
                && row.get::<_, bool>(6)?
                && row.get::<_, bool>(7)?,
            "plaintext segment FTS membership or source fields invalid"
        );
        ensure!(
            end.saturating_sub(start) <= MAX_STEP + OVERLAP,
            "plaintext segment exceeds bounded size"
        );
        ensure!(
            start < end && end - start == body.len() as u64 && end <= asserted_end,
            "resumed plaintext segment body/extent mismatch"
        );
        if let Some(f) = file.as_mut() {
            f.seek(SeekFrom::Start(start))?;
            bytes.resize(body.len(), 0);
            f.read_exact(&mut bytes)?;
            ensure!(
                bytes == body.as_bytes(),
                "retained plaintext bytes differ from original"
            );
            let expected_fold = if resumed && body.contains('Σ') {
                let (unit, attachment) = source.unwrap();
                let w = verified_window(unit, attachment, start, end, effective)?;
                ensure!(w.body == body, "retained contextual plaintext differs");
                contextual_fold(body, w.left.unwrap_or(false), w.right.unwrap_or(false))
            } else {
                body.to_lowercase()
            };
            ensure!(
                row.get_ref(3)?.as_str()? == expected_fold,
                "retained plaintext folded bytes differ"
            );
        }

        // BOM bytes may be covered without searchable text. A first
        // initial prefix that consists only of BOM has no search row;
        // its first resumed row starts at byte3, as may an initial row.
        let bom_gap = count == 0 && cursor == 0 && start == 3 && (effective == 0 || effective == 3);
        ensure!(
            (effective == cursor || bom_gap) && (start <= effective || bom_gap) && end > effective,
            "resumed plaintext segment gap or nonadvancing extent"
        );
        if a.get("covered_start_byte").is_some() {
            ensure!(resumed, "initial-only source has appended segment");
            ensure!(
                sid == format!(
                    "{}:v{}:r{}",
                    r.attachment_id, r.attachment_version, effective
                ),
                "resumed plaintext segment ID mismatch"
            );
            ensure!(
                effective.saturating_sub(start) <= OVERLAP,
                "resumed plaintext overlap exceeds bound"
            );
            if effective > 0 && count > 0 {
                let overlap = (effective - start) as usize;
                ensure!(
                    overlap >= ((effective.min(OVERLAP)).saturating_sub(3)) as usize
                        && overlap <= prior_tail.len()
                        && overlap <= body.len()
                        && prior_tail[prior_tail.len() - overlap..] == body.as_bytes()[..overlap],
                    "resumed plaintext overlap mismatch"
                );
            }
        } else {
            ensure!(
                count == 0
                    && sid == format!("{}:v{}:t{}", r.attachment_id, r.attachment_version, start),
                "noncanonical initial text segment"
            );
        }
        let tail = (OVERLAP as usize).min(body.len());
        prior_tail = body.as_bytes()[body.len() - tail..].to_vec();
        cursor = end;
        count += 1;
    }
    if count == 0 && asserted_end == 3 {
        if let Some(f) = file.as_mut() {
            f.seek(SeekFrom::Start(0))?;
            let mut bom = [0u8; 3];
            f.read_exact(&mut bom)?;
            ensure!(
                bom == [0xef, 0xbb, 0xbf],
                "retained empty BOM coverage mismatch"
            );
        }
    }
    ensure!(
        (if resumed {
            Some(count) == r.total_segments
        } else {
            r.total_segments.is_none() && count <= 1
        }) && (cursor == asserted_end || (count == 0 && matches!(asserted_end, 0 | 3))),
        "resumed plaintext segment count or closure mismatch"
    );
    Ok(())
}

#[derive(Clone)]
pub(super) struct RetainedSource {
    pub coverage: SourceCoverage,
    pub resumed: bool,
}
impl RetainedSource {
    pub(super) fn kind(&self) -> SearchKind {
        if self.coverage.kind == SourceCoverageKind::PlainText {
            SearchKind::TextSegment
        } else {
            semantic_resumable::semantic_kind(&self.coverage.kind).expect("retained semantic kind")
        }
    }
    pub(super) fn marker_table(&self) -> &'static str {
        if self.coverage.kind == SourceCoverageKind::PlainText {
            "plaintext_resumed"
        } else {
            "semantic_resumed"
        }
    }
}

pub(super) fn plan_rebind(
    db: &Connection,
    root: &Path,
    m: &UnitManifest,
    old: Option<&ProjectionState>,
    previous: &Generation,
) -> Result<BTreeMap<String, RetainedSource>> {
    let mut retained = BTreeMap::new();
    let Some(old) = old else {
        return Ok(retained);
    };
    let same_revision = old.revision == m.revision;
    if m.deleted
        || !old.complete
        || old.signature.is_empty()
        || (!same_revision
            && (old.revision.checked_add(1) != Some(m.revision)
                || m.parent_revision != Some(old.revision)))
    {
        return Ok(retained);
    }
    let Ok(marker) = read_marker(root) else {
        return Ok(retained);
    };
    if marker.format != 1
        || marker.generation != previous.generation
        || stat_identity(&root.join("units"), true).ok().as_ref() != Some(&marker.units_identity)
    {
        return Ok(retained);
    }
    let unit = root.join("units").join(&m.id);
    let Ok((prior, digest)) = read_revision_with_hash(&unit, old.revision) else {
        return Ok(retained);
    };
    if prior.deleted || prior.id != m.id || digest != old.manifest_sha256 {
        return Ok(retained);
    }
    // Version 9 plaintext receipts use parser version 1. No row from a
    // different parser/schema is reusable; future migration must invalidate.
    let version: i64 = db.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version != INDEX_SCHEMA_VERSION {
        return Ok(retained);
    }
    for a in &m.attachments {
        let kind = SourceCoverageKind::for_attachment(a);
        let plaintext = kind == SourceCoverageKind::PlainText;
        if (!plaintext && semantic_resumable::semantic_kind(&kind).is_none())
            || !prior.attachments.iter().any(|before| before == a)
        {
            continue;
        }
        let marker_table = if plaintext {
            "plaintext_resumed"
        } else {
            "semantic_resumed"
        };
        let candidate = (|| -> Result<RetainedSource> {
            let sql=format!("SELECT c.unit_revision,c.attachment_version,c.attachment_sha256,c.state,c.coverage_json,EXISTS(SELECT 1 FROM {marker_table} p WHERE p.unit_id=c.unit_id AND p.attachment_id=c.attachment_id) FROM source_coverage c WHERE c.unit_id=?1 AND c.attachment_id=?2");
            let raw: Option<(u64, u64, String, String, String, bool)> = db
                .query_row(&sql, params![m.id, a.id], |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                    ))
                })
                .optional()?;
            let (rev, ver, sha, state, raw, resumed) =
                raw.ok_or_else(|| anyhow!("prior source receipt missing"))?;
            let mut r: SourceCoverage = serde_json::from_str(&raw)?;
            ensure!(
                rev == old.revision
                    && ver == a.version
                    && sha == a.sha256
                    && r.unit_id == m.id
                    && r.unit_revision == rev
                    && r.attachment_id == a.id
                    && r.attachment_version == a.version
                    && r.attachment_sha256 == a.sha256
                    && r.source_bytes == a.size
                    && r.kind == kind
                    && r.verified_source
                    && r.expected_fulltext
                    && match r.state {
                        SourceCoverageState::Complete => state == "complete",
                        SourceCoverageState::Partial => state == "partial",
                        _ => false,
                    },
                "prior source receipt identity/state mismatch"
            );
            if plaintext {
                if let Some(cursor) = &r.continuation {
                    ensure!(
                        cursor
                            .get("parser_version")
                            .is_none_or(|v| v.as_u64() == Some(PARSER_VERSION as u64))
                            && PlaintextIndexCursor::from_coverage(&r).is_some(),
                        "prior plaintext parser/cursor mismatch"
                    );
                }
            }
            // Complete SHA first, then exact bytes and contextual fold for
            // every retained segment. No speculative reuse on corruption.
            let path = checked_file(&unit, &a.relative_path)?;
            let identity = stat_identity(&path, false)?;
            source_coverage::verify_source(&unit, a)?;
            if plaintext {
                verify_source_rows(db, &r, resumed, Some((&unit, a)))?;
            } else {
                semantic_resumable::validate_rebind_source(db, &path, &r)?;
                // Re-read the original digest after the actual parser
                // traversal; don't retain if original source changed.
                source_coverage::verify_source(&unit, a)?;
            }
            ensure!(
                stat_identity(&path, false)? == identity,
                "original file identity changed during rebind"
            );
            r.unit_revision = m.revision;
            if !same_revision {
                if let Some(cursor) = r.continuation.as_mut() {
                    cursor["task_id"] = serde_json::json!(Uuid::new_v4().to_string());
                    if plaintext {
                        cursor["parser_version"] = serde_json::json!(PARSER_VERSION);
                    }
                }
            }
            Ok(RetainedSource {
                coverage: r,
                resumed,
            })
        })();
        if let Ok(candidate) = candidate {
            retained.insert(a.id.clone(), candidate);
        }
    }
    Ok(retained)
}

// Rust Unicode lowercase has a contextual Greek final sigma. Derive the
// cased/not-case-ignorable classification directly from the same standard
// library transform; no divergent Unicode database or arbitrary lookbehind.
fn boundary_context(c: char) -> Option<bool> {
    if c.is_ascii() {
        // ASCII apostrophe and full stop are case-ignorable per Unicode;
        // other punctuation is handled by the authoritative probe below.
        if c.is_ascii_alphabetic() {
            return Some(true);
        }
        if c.is_ascii_whitespace() || c.is_ascii_digit() {
            return Some(false);
        }
    }
    let a = format!("AΣ{c}A").to_lowercase().starts_with("aσ");
    let b = format!("AΣ{c} ").to_lowercase().starts_with("aσ");
    if a != b {
        None
    } else {
        Some(a)
    }
}
fn first_context(s: &str) -> Option<bool> {
    s.chars().find_map(boundary_context)
}
fn last_context(s: &str) -> Option<bool> {
    s.chars().rev().find_map(boundary_context)
}
fn contextual_fold(s: &str, left: bool, right: bool) -> String {
    let mut wrapped = String::with_capacity(s.len() + 2);
    wrapped.push(if left { 'A' } else { ' ' });
    wrapped.push_str(s);
    wrapped.push(if right { 'A' } else { ' ' });
    let mut lower = wrapped.to_lowercase();
    lower.pop();
    lower.remove(0);
    lower
}
#[derive(Default)]
struct Window {
    body: String,
    start: Option<u64>,
    end: u64,
    left: Option<bool>,
    right: Option<bool>,
    prior_right: Option<bool>,
    valid_until: u64,
    malformed: bool,
}
impl Window {
    fn consume(&mut self, text: &str, base: u64, from: u64, until: u64, prior_end: u64) {
        let len = text.len();
        let mut lo = from.saturating_sub(base).min(len as u64) as usize;
        let mut hi = until.saturating_sub(base).min(len as u64) as usize;
        while lo < len && !text.is_char_boundary(lo) {
            lo += 1;
        }
        while hi > 0 && !text.is_char_boundary(hi) {
            hi -= 1;
        }
        if self.start.is_none() {
            if let Some(v) = last_context(&text[..lo]) {
                self.left = Some(v);
            }
        }
        if lo < hi {
            self.start.get_or_insert(base + lo as u64);
            self.body.push_str(&text[lo..hi]);
            self.end = base + hi as u64;
        }
        if base + len as u64 > until && self.right.is_none() {
            self.right = first_context(&text[hi..]);
        }
        if base + len as u64 > prior_end && self.prior_right.is_none() {
            let mut i = prior_end.saturating_sub(base).min(len as u64) as usize;
            while i < len && !text.is_char_boundary(i) {
                i += 1;
            }
            self.prior_right = first_context(&text[i..]);
        }
        self.valid_until = base + len as u64;
    }
}
/// Full committed source bytes are hashed in the same streaming read which
/// supplies the window. Memory is bounded by one step, overlap and a 64KiB
/// read buffer. A malformed UTF-8 tail is not a checksum failure.
fn verified_window(
    unit: &Path,
    a: &Attachment,
    from: u64,
    until: u64,
    prior_end: u64,
) -> Result<Window> {
    let mut f = File::open(checked_file(unit, &a.relative_path)?)?;
    let mut sha = Sha256::new();
    let mut size = 0u64;
    let mut w = Window::default();
    let mut read = [0u8; 65536];
    let mut carry = Vec::<u8>::with_capacity(65540);
    loop {
        let n = f.read(&mut read)?;
        if n == 0 {
            break;
        }
        let base = size.saturating_sub(carry.len() as u64);
        size = size
            .checked_add(n as u64)
            .ok_or_else(|| anyhow!("source size overflow"))?;
        ensure!(size <= a.size, "source grew beyond committed size");
        sha.update(&read[..n]);
        if w.malformed {
            continue;
        }
        carry.extend_from_slice(&read[..n]);
        let (valid, bad) = match std::str::from_utf8(&carry) {
            Ok(_) => (carry.len(), false),
            Err(e) => (e.valid_up_to(), e.error_len().is_some()),
        };
        w.consume(
            std::str::from_utf8(&carry[..valid])?,
            base,
            from,
            until,
            prior_end,
        );
        if bad {
            w.malformed = true;
            carry.clear();
        } else {
            carry.drain(..valid);
        }
    }
    ensure!(
        size == a.size && hex::encode(sha.finalize()) == a.sha256,
        "attachment source checksum mismatch"
    );
    if !carry.is_empty() {
        w.malformed = true;
    }
    if let Some(start) = w.start {
        if start == 0 && w.body.starts_with('\u{feff}') {
            w.body.drain(..3);
            w.start = Some(3);
        }
    }
    Ok(w)
}

fn cursor_rows(db: &Connection) -> Result<Vec<PlaintextIndexCursor>> {
    let mut stmt=db.prepare("SELECT coverage_json FROM source_coverage WHERE state='partial' AND json_extract(coverage_json,'$.kind')='plain_text' AND json_extract(coverage_json,'$.continuation.byte_offset') IS NOT NULL ORDER BY unit_id,attachment_id")?;
    let rows = stmt.query_map([], |r| r.get::<_, String>(0))?;
    let mut out = vec![];
    for row in rows {
        let r: SourceCoverage = serde_json::from_str(&row?)?;
        if let Some(c) = PlaintextIndexCursor::from_coverage(&r) {
            out.push(c);
        }
    }
    Ok(out)
}
impl Library {
    pub fn pending_plaintext_indexes(&self) -> Result<Vec<PlaintextIndexCursor>> {
        with_search_snapshot(&self.db, |db| {
            let g = generation(db)?;
            ensure!(
                !g.dirty,
                "projection needs reconciliation before continuation"
            );
            cursor_rows(db)
        })
    }
    pub fn advance_plaintext_index(
        &mut self,
        expected: &PlaintextIndexCursor,
        max_bytes: u64,
    ) -> Result<PlaintextIndexProgress> {
        ensure!(
            (4..=MAX_STEP).contains(&max_bytes),
            "plaintext step must be 4..=4194304 bytes"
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
        let mut coverage = source_coverage::for_unit(&self.db, &self.root, &m.id)?
            .into_iter()
            .find(|r| r.attachment_id == a.id)
            .ok_or_else(|| anyhow!("source coverage missing"))?;
        ensure!(
            PlaintextIndexCursor::from_coverage(&coverage).as_ref() == Some(expected),
            "stale or invalid plaintext cursor; inspect fresh cursor"
        );
        let unit = self.root.join("units").join(&m.id);
        let from = expected.next_byte.saturating_sub(OVERLAP);
        let until = expected.next_byte.saturating_add(max_bytes).min(a.size);
        let w = match verified_window(&unit, a, from, until, expected.next_byte) {
            Ok(w) => w,
            Err(error) => {
                self.invalidate_plaintext_source(&m, a, coverage, old, &error)?;
                return Err(error.context(
                    "plaintext source verification failed; obsolete derived rows invalidated",
                ));
            }
        };
        ensure!(
            w.valid_until >= expected.next_byte,
            "prior plaintext coverage invalid"
        );
        let reached = w.end.max(expected.next_byte);
        let malformed_end = w.malformed && reached >= w.valid_until;
        ensure!(
            reached > expected.next_byte || malformed_end,
            "plaintext cursor cannot advance"
        );
        let mut g = generation(&self.db)?;
        let tx = self.db.transaction()?;
        let mut fts = FtsWriteBatch::begin(&tx, false)?;
        let first:bool=tx.query_row("SELECT NOT EXISTS(SELECT 1 FROM plaintext_resumed WHERE unit_id=?1 AND attachment_id=?2)",params![m.id,a.id],|r|r.get(0))?;
        // The original bounded prefix was folded without right context.
        // Correct it before any source-wide query can observe the new rows.
        if first && expected.next_byte > 0 {
            let prior:Option<(i64,String)>=tx.query_row("SELECT rowid,body FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind='text_segment'",params![m.id,a.id],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            if let Some((rowid, body)) = prior {
                let folded = contextual_fold(&body, false, w.prior_right.unwrap_or(false));
                tx.execute(
                    "UPDATE search_docs SET folded=?1 WHERE rowid=?2",
                    params![folded, rowid],
                )?;
                fts.negative.observe(&folded);
            }
        }
        let old_segments: u64=tx.query_row("SELECT count(*) FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind='text_segment'",params![m.id,a.id],|r|r.get(0))?;
        let mut segments = old_segments;
        if reached > expected.next_byte && !w.body.is_empty() {
            let start = w
                .start
                .ok_or_else(|| anyhow!("missing UTF8 window start"))?;
            let anchor = serde_json::json!({"kind":"text_segment","attachment_version":a.version,"attachment_sha256":a.sha256,"start_byte":start,"end_byte":w.end,"covered_start_byte":expected.next_byte});
            let folded =
                contextual_fold(&w.body, w.left.unwrap_or(false), w.right.unwrap_or(false));
            let doc = Doc {
                kind: SearchKind::TextSegment,
                source_id: format!("{}:v{}:r{}", a.id, a.version, expected.next_byte),
                attachment_id: Some(a.id.clone()),
                page: None,
                body: w.body,
                anchor: Some(anchor.clone()),
                timestamp_ms: None,
            };
            insert_prepared_docs(
                &tx,
                &m.id,
                vec![PreparedDoc {
                    doc,
                    folded,
                    anchor: Some(serde_json::to_string(&anchor)?),
                }],
                true,
                &mut fts,
                None,
            )?;
            segments += 1;
        }
        let done = reached == a.size && !w.malformed;
        let detail = if done {
            None
        } else if malformed_end {
            Some("source is not wholly valid UTF-8; only verified valid prefix indexed".into())
        } else {
            Some("plaintext continuation pending; verified UTF-8 prefix only".into())
        };
        coverage.ranges = if reached == 0 {
            vec![]
        } else {
            vec![SourceCoverageRange::Bytes {
                start_byte: 0,
                end_byte: reached,
            }]
        };
        coverage.total_segments = Some(segments);
        coverage.continuation = if done || malformed_end {
            None
        } else {
            Some(
                serde_json::json!({"byte_offset":reached,"task_id":expected.task_id,"parser_version":PARSER_VERSION}),
            )
        };
        coverage.set(
            if done {
                SourceCoverageState::Complete
            } else {
                SourceCoverageState::Partial
            },
            true,
            detail.clone(),
        );
        let changed=tx.execute("UPDATE source_coverage SET state=?1,coverage_json=?2 WHERE unit_id=?3 AND attachment_id=?4 AND unit_revision=?5 AND attachment_version=?6 AND attachment_sha256=?7",params![if done{"complete"}else{"partial"},serde_json::to_string(&coverage)?,m.id,a.id,m.revision,a.version,a.sha256])?;
        ensure!(changed == 1, "source coverage row changed");
        tx.execute(
            "INSERT OR IGNORE INTO plaintext_resumed(unit_id,attachment_id) VALUES(?1,?2)",
            params![m.id, a.id],
        )?;
        let warning_prefix = source_coverage::derived_warning(&m, a, "");
        let mut warnings = old.warnings;
        warnings.retain(|x| !x.starts_with(&warning_prefix));
        if let Some(detail) = detail {
            warnings.push(source_coverage::derived_warning(&m, a, &detail));
        }
        tx.execute(
            "UPDATE unit_projection SET warnings=?1 WHERE id=?2",
            params![serde_json::to_string(&warnings)?, m.id],
        )?;
        g.warnings.retain(|x| !x.starts_with(&warning_prefix));
        g.warnings.extend(
            warnings
                .iter()
                .filter(|x| x.starts_with(&warning_prefix))
                .cloned(),
        );
        g.warnings.sort();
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
            "injected plaintext transaction rollback"
        );
        tx.commit()?;
        self.warnings = g.warnings;
        publish_marker(&self.root, &gen)?;
        Ok(PlaintextIndexProgress {
            next: PlaintextIndexCursor::from_coverage(&coverage),
            coverage,
        })
    }

    fn invalidate_plaintext_source(
        &mut self,
        m: &UnitManifest,
        a: &Attachment,
        mut coverage: SourceCoverage,
        old: ProjectionState,
        error: &anyhow::Error,
    ) -> Result<()> {
        let mut g = generation(&self.db)?;
        let tx = self.db.transaction()?;
        let fts = FtsWriteBatch::begin(&tx, true)?;
        for table in ["search_fts", "search_trigram"] {
            tx.execute(&format!("DELETE FROM {table} WHERE rowid IN(SELECT rowid FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind='text_segment')"),params![m.id,a.id])?;
        }
        tx.execute(
            "DELETE FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind='text_segment'",
            params![m.id, a.id],
        )?;
        tx.execute(
            "DELETE FROM plaintext_resumed WHERE unit_id=?1 AND attachment_id=?2",
            params![m.id, a.id],
        )?;
        coverage.ranges.clear();
        coverage.continuation = None;
        coverage.total_segments = None;
        let warning = source_coverage::source_error(m, a, &mut coverage, anyhow!("{error:#}"));
        tx.execute("UPDATE source_coverage SET state='source_corrupt',coverage_json=?1 WHERE unit_id=?2 AND attachment_id=?3",params![serde_json::to_string(&coverage)?,m.id,a.id])?;
        let prefix = source_coverage::derived_warning(m, a, "");
        let mut warnings = old.warnings;
        warnings.retain(|x| !x.starts_with(&prefix));
        warnings.push(warning.clone());
        g.warnings.retain(|x| !x.starts_with(&prefix));
        g.warnings.push(warning);
        tx.execute(
            "UPDATE unit_projection SET warnings=?1 WHERE id=?2",
            params![serde_json::to_string(&warnings)?, m.id],
        )?;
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

// For a resumed source a query is one **source-wide** literal AND, not
// independently matching arbitrary chunks. Each literal term has at most
// 4096 source query bytes, Unicode lowercase expands a scalar to at most 3
// scalars; each matching original scalar consumes at most four UTF-8 bytes.
// 64KiB overlap (minus at most 3 alignment bytes) therefore contains every
// possible cross-window literal, including lowercasing expansion. All
// segments carry globally contextual lowercase, including final sigma.
fn resumed_rows(
    db: &Connection,
    query: &SearchQuery,
    terms: &[String],
    limit: Option<usize>,
    summaries: bool,
    after: Option<&ListCursor>,
    scope: Option<&QueryScope>,
) -> Result<Vec<RawHit>> {
    if terms.is_empty()
        || (!query.kinds.is_empty() && !query.kinds.contains(&SearchKind::TextSegment))
    {
        return Ok(vec![]);
    }
    let first = terms[0].to_lowercase();
    let mut args = vec![SqlValue::Text(first.clone())];
    let mut sql = if summaries {
        "SELECT DISTINCT i.id,i.title,i.revision,'metadata',i.id,NULL,NULL,'',NULL,NULL,''"
            .to_string()
    } else {
        "SELECT i.id,i.title,i.revision,d.kind,d.source_id,d.attachment_id,d.page,d.body,d.anchor,d.timestamp_ms,d.folded".to_string()
    };
    sql.push_str(" FROM plaintext_resumed p JOIN items i ON i.id=p.unit_id JOIN search_docs d ON d.rowid=(SELECT min(t.rowid) FROM search_docs t WHERE t.unit_id=p.unit_id AND t.attachment_id=p.attachment_id AND t.kind='text_segment' AND instr(t.folded,?)>0) WHERE 1=1");
    for term in &terms[1..] {
        sql.push_str(" AND EXISTS(SELECT 1 FROM search_docs t WHERE t.unit_id=p.unit_id AND t.attachment_id=p.attachment_id AND t.kind='text_segment' AND instr(t.folded,?)>0)");
        args.push(SqlValue::Text(term.to_lowercase()));
    }
    facets_clause(query, &mut sql, &mut args)?;
    if let Some(scope) = scope {
        scope.clause(&mut sql, &mut args);
    }
    if let Some(after) = after {
        validate_id(&after.id)?;
        sql.push_str(" AND (i.title COLLATE NOCASE,i.id) > (?,?)");
        args.push(SqlValue::Text(after.title.clone()));
        args.push(SqlValue::Text(after.id.clone()));
    }
    sql.push_str(" ORDER BY i.title COLLATE NOCASE,i.id");
    if !summaries {
        sql.push_str(",d.kind,d.source_id");
    }
    if let Some(limit) = limit {
        sql.push_str(" LIMIT ?");
        args.push(SqlValue::Integer(limit as i64));
    }
    let mut stmt = db.prepare(&sql)?;
    let mut rows = stmt.query(params_from_iter(args))?;
    let mut out = vec![];
    while let Some(row) = rows.next()? {
        let mut body: String = row.get(7)?;
        let mut anchor: Option<String> = row.get(8)?;
        let mut exact_offset = None;
        let mut source_id: String = row.get(4)?;
        if !summaries {
            let folded = row.get_ref(10)?.as_str()?;
            let index = folded
                .find(&first)
                .ok_or_else(|| anyhow!("plaintext literal row mismatch"))?;
            let mut lo = None;
            let mut hi = None;
            let mut pos = 0usize;
            for (i, c) in body.char_indices() {
                let len = c.to_lowercase().map(|x| x.len_utf8()).sum::<usize>();
                if lo.is_none() && index < pos + len {
                    lo = Some(i);
                }
                if index + first.len() <= pos + len {
                    hi = Some(i + c.len_utf8());
                    break;
                }
                pos += len;
            }
            let lo = lo.ok_or_else(|| anyhow!("plaintext match start mapping failed"))?;
            let hi = hi.ok_or_else(|| anyhow!("plaintext match end mapping failed"))?;
            // Stable exact-match range independent of step sizes/overlap.
            // Advanced hits contain the matched original substring, not
            // an arbitrary chunk's surrounding context or internal row ID.
            let mut v: serde_json::Value = serde_json::from_str(
                anchor
                    .as_ref()
                    .ok_or_else(|| anyhow!("plaintext anchor missing"))?,
            )?;
            let start = v["start_byte"]
                .as_u64()
                .ok_or_else(|| anyhow!("plaintext anchor invalid"))?;
            let version = v["attachment_version"]
                .as_u64()
                .ok_or_else(|| anyhow!("plaintext version invalid"))?;
            let aid: String = row.get(5)?;
            source_id = format!("{aid}:v{version}:plaintext");
            v["start_byte"] = serde_json::json!(start + lo as u64);
            v["end_byte"] = serde_json::json!(start + hi as u64);
            v.as_object_mut().unwrap().remove("covered_start_byte");
            anchor = Some(serde_json::to_string(&v)?);
            body = body[lo..hi].to_owned();
            exact_offset = Some(0);
        }
        out.push(RawHit {
            id: row.get(0)?,
            title: row.get(1)?,
            revision: row.get(2)?,
            kind: row.get(3)?,
            source_id,
            attachment_id: row.get(5)?,
            page: row.get(6)?,
            body,
            anchor,
            timestamp_ms: row.get(9)?,
            exact_offset,
        });
    }
    Ok(out)
}
pub(super) fn merge_search(
    db: &Connection,
    query: &SearchQuery,
    limit: Option<usize>,
    summaries: bool,
    after: Option<&ListCursor>,
    normal: impl FnOnce() -> Result<Vec<RawHit>>,
) -> Result<Vec<RawHit>> {
    let terms = query_terms(&query.text)?;
    merge_search_terms(db, query, &terms, limit, summaries, after, normal)
}
pub(super) fn merge_search_terms(
    db: &Connection,
    query: &SearchQuery,
    terms: &[String],
    limit: Option<usize>,
    summaries: bool,
    after: Option<&ListCursor>,
    normal: impl FnOnce() -> Result<Vec<RawHit>>,
) -> Result<Vec<RawHit>> {
    merge_search_terms_scoped(db, query, terms, limit, summaries, after, None, normal)
}
pub(super) fn merge_search_terms_scoped(
    db: &Connection,
    query: &SearchQuery,
    terms: &[String],
    limit: Option<usize>,
    summaries: bool,
    after: Option<&ListCursor>,
    scope: Option<&QueryScope>,
    normal: impl FnOnce() -> Result<Vec<RawHit>>,
) -> Result<Vec<RawHit>> {
    let mut rows = normal()?;
    if terms.is_empty()
        || !db.query_row("SELECT EXISTS(SELECT 1 FROM plaintext_resumed)", [], |r| {
            r.get::<_, bool>(0)
        })?
    {
        return Ok(rows);
    }
    let extra = resumed_rows(db, query, terms, limit, summaries, after, scope)?;
    if extra.is_empty() {
        return Ok(rows);
    }
    rows.extend(extra);
    // The source-wide literal rows are merged in stable title/identity order.
    // Nonresumed results keep original query semantics, and no duplicate
    // item appears in summary pages when both sources matched.
    rows.sort_by(|a, b| {
        a.title
            .to_ascii_lowercase()
            .cmp(&b.title.to_ascii_lowercase())
            .then_with(|| a.id.cmp(&b.id))
            .then_with(|| a.kind.cmp(&b.kind))
            .then_with(|| a.source_id.cmp(&b.source_id))
    });
    if summaries {
        rows.dedup_by(|a, b| a.id == b.id);
    }
    if let Some(limit) = limit {
        rows.truncate(limit);
    }
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn query(text: &str) -> SearchQuery {
        SearchQuery {
            text: text.into(),
            kinds: vec![SearchKind::TextSegment],
            ..Default::default()
        }
    }
    fn advance_all(lib: &mut Library) -> Result<()> {
        loop {
            let queue = lib.pending_plaintext_indexes()?;
            let Some(c) = queue.first() else { break };
            lib.advance_plaintext_index(c, MAX_STEP)?;
        }
        Ok(())
    }
    #[test]
    fn durable_multi_source_continuation_exact_phrase_and_restart_rollback_restore() -> Result<()> {
        super::super::negative::with_test_setting(true, || -> Result<()> {
            let td = tempfile::tempdir()?;
            let root = td.path().join("library");
            let mut lib = Library::open(&root)?;
            let id = lib.create("resumable source oracle")?;
            let mut body = b"left_only_marker ".to_vec();
            body.resize(MAX_STEP as usize - 5, b' ');
            body.extend_from_slice(b"cross phrase contiguous_mid ");
            // Distinct terms on distant segments, with UTF8 cut at later boundary.
            body.resize(MAX_STEP as usize + 131070, b' ');
            let long_start = body.len() - 4093;
            body[long_start..].fill(b'x');
            body.extend_from_slice("中tail_only_marker İSTANBUL AΣ".as_bytes());
            body.extend_from_slice("\u{301}".repeat(32769).as_bytes());
            body.extend_from_slice(b"A finish_marker");
            let p = td.path().join("large.txt");
            fs::write(&p, &body)?;
            lib.add_attachment(&id, &p)?;
            let a = lib.load(&id)?.attachments[0].clone();
            let p2 = td.path().join("other.txt");
            fs::write(&p2, b"other_only_marker independent source")?;
            lib.add_attachment(&id, &p2)?;
            lib.refresh_projection(true)?;
            let a2 = lib.load(&id)?.attachments[1].clone();
            let initial = lib.pending_plaintext_indexes()?;
            assert_eq!(initial.len(), 2);
            let c = initial
                .iter()
                .find(|c| c.attachment_id == a.id)
                .unwrap()
                .clone();
            assert_eq!(c.next_byte, MAX_STEP);
            assert_eq!(
                initial
                    .iter()
                    .find(|c| c.attachment_id == a2.id)
                    .unwrap()
                    .next_byte,
                0
            );
            assert!(lib
                .search_literal_phrase(&query("cross phrase"))?
                .is_empty());
            assert!(!lib.index_status()?.source_coverage_complete);
            assert!(!lib
                .db
                .query_row("SELECT ready FROM search_negative_state", [], |r| r
                    .get::<_, bool>(0))?);
            // A real transaction is staged then deliberately rolled back;
            // neither appended rows nor new cursor become visible after restart.
            FAIL_BEFORE_COMMIT.with(|f| f.set(true));
            assert!(lib.advance_plaintext_index(&c, 131072).is_err());
            assert_eq!(lib.pending_plaintext_indexes()?, initial);
            assert!(lib
                .search_literal_phrase(&query("cross phrase"))?
                .is_empty());
            drop(lib);
            // Simulate additive v8 projection upgrade with exact old rows.
            let db = Connection::open(root.join("library.sqlite"))?;
            db.execute_batch("DROP TRIGGER plaintext_resume_delete; DROP TABLE plaintext_resumed; PRAGMA user_version=8;")?;
            drop(db);
            let mut lib = Library::open(&root)?;
            assert_eq!(lib.pending_plaintext_indexes()?, initial);
            let first = lib.advance_plaintext_index(&c, 131072)?;
            let next = first.next.clone().unwrap();
            assert!(next.next_byte > c.next_byte && next.next_byte < c.source_bytes);
            assert_eq!(next.next_byte, MAX_STEP + 131070); // UTF8 boundary
            assert_eq!(next.task_id, c.task_id);
            assert!(lib.advance_plaintext_index(&c, 131072).is_err());
            let phrase = lib.search_literal_phrase(&query("cross phrase"))?;
            assert_eq!(phrase.len(), 1);
            let h = &phrase[0];
            let offset = h.anchor.as_ref().unwrap()["start_byte"].as_u64().unwrap()
                + h.start_offset.unwrap() as u64;
            assert_eq!(offset, MAX_STEP - 5);
            assert_eq!(
                &body[offset as usize..offset as usize + 12],
                b"cross phrase"
            );
            assert!(lib
                .search_advanced(&query("left_only_marker tail_only_marker"))?
                .is_empty());
            drop(lib);
            let mut lib = Library::open(&root)?;
            assert!(lib.pending_plaintext_indexes()?.contains(&next));
            advance_all(&mut lib)?;
            assert!(lib.pending_plaintext_indexes()?.is_empty());
            assert!(lib.index_status()?.source_coverage_complete);
            let rows = lib.source_coverage(&id)?;
            let r = rows.iter().find(|r| r.attachment_id == a.id).unwrap();
            assert_eq!(
                r.ranges,
                vec![SourceCoverageRange::Bytes {
                    start_byte: 0,
                    end_byte: body.len() as u64
                }]
            );
            assert_eq!(r.state, SourceCoverageState::Complete);
            for q in [
                "left_only_marker tail_only_marker",
                "tail_only_marker",
                "i\u{307}stanbul",
                "aσ",
                "finish_marker",
                "中tail",
            ] {
                let hits = lib.search_advanced(&query(q))?;
                assert_eq!(hits.len(), 1, "missing/duplicate source query {q}");
                assert_eq!(hits[0].attachment_id.as_deref(), Some(a.id.as_str()));
                assert_eq!(lib.search(q)?.len(), 1);
                assert_eq!(lib.search_page(q, None, 1)?.items.len(), 1);
            }
            assert!(
                lib.search_literal_phrase(&query("aς"))?.is_empty(),
                "contextual sigma false positive"
            );
            assert!(
                lib.search_advanced(&query("left_only_marker other_only_marker"))?
                    .is_empty(),
                "AND crossed attachment boundaries"
            );
            assert!(lib.search_advanced(&query("other_only_marker"))?.len() == 1);
            let long = lib.search_literal_phrase(&query(&format!("{}中", "x".repeat(4093))))?;
            assert_eq!(long.len(), 1);
            assert_eq!(
                long[0].anchor.as_ref().unwrap()["start_byte"].as_u64(),
                Some(long_start as u64)
            );
            assert_eq!(
                long[0].anchor.as_ref().unwrap()["end_byte"].as_u64(),
                Some(long_start as u64 + 4096)
            );
            let reader = LibraryReader::open(&root)?;
            assert_eq!(
                reader.search_literal_phrase(&query("cross phrase"))?,
                lib.search_literal_phrase(&query("cross phrase"))?
            );
            lib.verify_index()?;
            lib.verify_unit(&id)?;
            assert_eq!(fs::read(lib.attachment_path(&id, &a.id)?)?, body);
            let archive = td.path().join("unit.lit");
            lib.export_lit(&id, &archive)?;
            let restored_root = td.path().join("restored");
            let mut restored = Library::open(&restored_root)?;
            restored.import_lit(&archive)?;
            assert!(!restored.index_status()?.source_coverage_complete);
            assert!(restored
                .search_advanced(&query("tail_only_marker"))?
                .is_empty());
            assert!(
                restored.advance_plaintext_index(&c, MAX_STEP).is_err(),
                "task from another projection rejected"
            );
            advance_all(&mut restored)?;
            assert!(restored.index_status()?.source_coverage_complete);
            // Different step sizes may create different internal window IDs,
            // but identical semantic queries, matches, exact source offsets.
            for q in [
                "left_only_marker tail_only_marker",
                "tail_only_marker",
                "cross phrase",
                "aσ",
                "中tail",
            ] {
                let l = lib.search_literal_phrase(&query(q))?;
                let r = restored.search_literal_phrase(&query(q))?;
                let offsets = |hits: &[SearchHit]| {
                    hits.iter()
                        .map(|h| {
                            (
                                h.attachment_id.clone(),
                                h.anchor.as_ref().unwrap()["start_byte"].as_u64().unwrap()
                                    + h.start_offset.unwrap() as u64,
                            )
                        })
                        .collect::<Vec<_>>()
                };
                assert_eq!(offsets(&l), offsets(&r), "{q}");
            }
            restored.verify_index()?;
            restored.verify_unit(&id)?;
            // Deliberately erase one actual segment and its FTS counterparts;
            // the coverage remains complete, but closure verification refuses.
            let bad:i64=restored.db.query_row("SELECT max(rowid) FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind='text_segment'",params![id,a.id],|r|r.get(0))?;
            restored
                .db
                .execute("DELETE FROM search_fts WHERE rowid=?1", [bad])?;
            restored
                .db
                .execute("DELETE FROM search_trigram WHERE rowid=?1", [bad])?;
            restored
                .db
                .execute("DELETE FROM search_docs WHERE rowid=?1", [bad])?;
            assert!(
                restored.verify_index().is_err(),
                "missing resumed segment must not verify"
            );
            Ok(())
        })
    }
    #[test]
    fn contextual_fold_matches_entire_unicode_source_and_hash_invalidation() -> Result<()> {
        let text = "leftAΣ\u{301}'\u{301}A end AΣ\u{301} ! AΣΣΣA İ中Σ";
        let full = text.to_lowercase();
        for (lo, _) in text.char_indices() {
            for hi in text
                .char_indices()
                .map(|(i, _)| i)
                .chain(std::iter::once(text.len()))
                .filter(|x| *x >= lo)
            {
                let left = last_context(&text[..lo]).unwrap_or(false);
                let right = first_context(&text[hi..]).unwrap_or(false);
                let a = text[..lo].to_lowercase().len();
                let b = a + text[lo..hi].to_lowercase().len();
                assert_eq!(
                    contextual_fold(&text[lo..hi], left, right),
                    full[a..b],
                    "window {lo}..{hi}"
                );
            }
        }
        let td = tempfile::tempdir()?;
        let root = td.path().join("library");
        let mut lib = Library::open(&root)?;
        let id = lib.create("corruption")?;
        // Consume initial shared unit budget, so the second attachment has
        // a pending zero-byte cursor and cheap native continuation.
        let p = td.path().join("padding.txt");
        fs::write(&p, vec![b' '; MAX_STEP as usize])?;
        lib.add_attachment(&id, &p)?;
        let p = td.path().join("small.txt");
        fs::write(&p, b"exact first marker and second byte tail")?;
        lib.add_attachment(&id, &p)?;
        lib.refresh_projection(true)?;
        let c = lib.pending_plaintext_indexes()?.pop().unwrap();
        let next = lib.advance_plaintext_index(&c, 18)?.next.unwrap();
        assert!(!lib.search("exact")?.is_empty());
        let path = lib.attachment_path(&id, &c.attachment_id)?;
        let mut perm = fs::metadata(&path)?.permissions();
        perm.set_readonly(false);
        fs::set_permissions(&path, perm)?;
        fs::write(&path, b"wrong first marker and second byte tail")?;
        assert!(lib.advance_plaintext_index(&next, MAX_STEP).is_err());
        let rows = lib.source_coverage(&id)?;
        assert_eq!(
            rows.iter()
                .find(|r| r.attachment_id == c.attachment_id)
                .unwrap()
                .state,
            SourceCoverageState::SourceCorrupt
        );
        assert!(
            lib.search("exact")?.is_empty(),
            "obsolete source text must be removed"
        );
        assert!(lib.list_unit_ids().is_err());
        assert!(lib.verify_unit(&id).is_err());
        assert!(lib.pending_plaintext_indexes()?.is_empty());
        Ok(())
    }
    #[test]
    fn native_revision_rebind_preserves_exact_plaintext_rows_and_only_invalidates_changed_sources(
    ) -> Result<()> {
        let td = tempfile::tempdir()?;
        let root = td.path().join("library");
        let mut lib = Library::open(&root)?;
        let id = lib.create("rebind native text")?;
        let mut body = b"first_plain_marker ".to_vec();
        body.resize(MAX_STEP as usize + 128 * 1024, b' ');
        body.extend_from_slice(b"rebind_tail_marker");
        let p = td.path().join("long.txt");
        fs::write(&p, &body)?;
        lib.add_attachment(&id, &p)?;
        let a = lib.load(&id)?.attachments[0].clone();
        let first = lib.pending_plaintext_indexes()?.into_iter().next().unwrap();
        let progressed = lib
            .advance_plaintext_index(&first, 64 * 1024)?
            .next
            .unwrap();
        assert!(progressed.next_byte > first.next_byte);
        let row_ids = |l: &Library, aid: &str| -> Result<Vec<i64>> {
            let mut q=l.db.prepare("SELECT rowid FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind='text_segment' ORDER BY rowid")?;
            let rows = q.query_map(params![id, aid], |r| r.get(0))?;
            Ok(rows.collect::<rusqlite::Result<Vec<_>>>()?)
        };
        let before = row_ids(&lib, &a.id)?;
        assert_eq!(before.len(), 2);
        let mut meta = lib.load(&id)?.metadata;
        meta.tags.push("rebind-tag".into());
        lib.set_metadata(&id, meta)?;
        let rebound = lib
            .pending_plaintext_indexes()?
            .into_iter()
            .find(|c| c.attachment_id == a.id)
            .unwrap();
        assert_eq!(rebound.next_byte, progressed.next_byte);
        assert!(
            rebound.unit_revision > progressed.unit_revision
                && rebound.task_id != progressed.task_id
        );
        assert_eq!(row_ids(&lib, &a.id)?, before);
        assert!(lib.advance_plaintext_index(&progressed, MAX_STEP).is_err());
        lib.add_note(&id, "retained native independent note")?;
        let rebound2 = lib
            .pending_plaintext_indexes()?
            .into_iter()
            .find(|c| c.attachment_id == a.id)
            .unwrap();
        assert_eq!(rebound2.next_byte, progressed.next_byte);
        assert_ne!(rebound2.task_id, rebound.task_id);
        assert_eq!(row_ids(&lib, &a.id)?, before);
        assert_eq!(lib.search("retained native independent note")?.len(), 1);
        drop(lib);
        let mut lib = Library::open(&root)?;
        assert_eq!(
            lib.pending_plaintext_indexes()?
                .into_iter()
                .find(|c| c.attachment_id == a.id)
                .unwrap(),
            rebound2
        );
        // Add another large source (new source gets the current extraction
        // budget; already validated source consumes no new text work).
        let bpath = td.path().join("second.txt");
        let mut bbody = vec![b' '; MAX_STEP as usize + 256];
        bbody.extend_from_slice(b"other_tail_marker");
        fs::write(&bpath, &bbody)?;
        lib.add_attachment(&id, &bpath)?;
        let b = lib
            .load(&id)?
            .attachments
            .iter()
            .find(|x| x.id != a.id)
            .unwrap()
            .clone();
        let queue = lib.pending_plaintext_indexes()?;
        assert_eq!(queue.len(), 2);
        assert_eq!(row_ids(&lib, &a.id)?, before);
        let bc = queue
            .iter()
            .find(|c| c.attachment_id == b.id)
            .unwrap()
            .clone();
        lib.advance_plaintext_index(&bc, MAX_STEP)?;
        assert_eq!(lib.search("other_tail_marker")?.len(), 1);
        let ac = lib
            .pending_plaintext_indexes()?
            .into_iter()
            .find(|c| c.attachment_id == a.id)
            .unwrap();
        lib.advance_plaintext_index(&ac, MAX_STEP)?;
        assert!(lib.index_status()?.source_coverage_complete);
        let final_a = row_ids(&lib, &a.id)?;
        assert!(final_a.starts_with(&before));
        lib.remove_attachment(&id, &b.id, true)?;
        assert_eq!(row_ids(&lib, &a.id)?, final_a);
        assert!(row_ids(&lib, &b.id)?.is_empty());
        assert!(lib.search("other_tail_marker")?.is_empty());
        assert_eq!(lib.search("rebind_tail_marker")?.len(), 1);
        assert!(lib.index_status()?.source_coverage_complete);
        assert!(lib.warnings().is_empty());
        assert_eq!(lib.list_unit_ids()?, vec![id.clone()]);
        // A current partial warning must become visible on the native
        // mutation, and must disappear when that partial attachment is removed.
        lib.add_attachment(&id, &bpath)?;
        let extra = lib
            .load(&id)?
            .attachments
            .iter()
            .find(|x| x.id != a.id)
            .unwrap()
            .clone();
        assert!(!lib.index_status()?.source_coverage_complete);
        assert!(!lib.warnings().is_empty());
        assert_eq!(lib.list_unit_ids()?, vec![id.clone()]);
        lib.remove_attachment(&id, &extra.id, true)?;
        assert!(lib.index_status()?.source_coverage_complete);
        assert!(lib.warnings().is_empty());
        assert_eq!(lib.list_unit_ids()?, vec![id.clone()]);
        assert_eq!(row_ids(&lib, &a.id)?, final_a);
        lib.verify_index()?;
        // Inject row corruption in a disposable projection. Rebind must
        // refuse the suspect source and safely reconstruct from bytes.
        let bad = final_a[0];
        lib.db.execute(
            "UPDATE search_docs SET folded='invalid folded text' WHERE rowid=?1",
            [bad],
        )?;
        lib.add_note(&id, "projection repairs suspect source")?;
        assert!(
            lib.search("rebind_tail_marker")?.is_empty(),
            "invalid prior rows must not be retained"
        );
        let reset = lib
            .pending_plaintext_indexes()?
            .into_iter()
            .find(|c| c.attachment_id == a.id)
            .unwrap();
        assert_eq!(reset.next_byte, MAX_STEP);
        lib.advance_plaintext_index(&reset, MAX_STEP)?;
        assert_eq!(lib.search("rebind_tail_marker")?.len(), 1);
        lib.verify_index()?;
        lib.verify_unit(&id)?;
        assert_eq!(fs::read(lib.attachment_path(&id, &a.id)?)?, body);
        lib.refresh_projection(true)?;
        assert!(
            !lib.index_status()?.source_coverage_complete,
            "explicit reset drops retained progress"
        );
        let stale = lib
            .pending_plaintext_indexes()?
            .into_iter()
            .find(|c| c.attachment_id == a.id)
            .unwrap();
        // Construct the same immutable native publication used by source
        // version migration/merge; old bytes remain in committed history.
        let p = td.path().join("replacement.txt");
        fs::write(&p, b"newsourceversionmarker")?;
        let mut m = lib.load(&id)?;
        let target = m.attachments.iter_mut().find(|x| x.id == a.id).unwrap();
        let rel = format!("attachments/{}-v2.txt", a.id);
        let f = store_file(&lib.unit_path(&id)?, &rel, &p)?;
        target.version = 2;
        target.relative_path = rel;
        target.sha256 = f.sha256;
        target.size = f.size;
        lib.commit(m)?;
        assert!(lib.advance_plaintext_index(&stale, MAX_STEP).is_err());
        assert!(lib.pending_plaintext_indexes()?.is_empty());
        assert!(lib.search("first_plain_marker")?.is_empty());
        assert_eq!(lib.search("newsourceversionmarker")?.len(), 1);
        assert_eq!(
            fs::read(checked_file(&lib.unit_path(&id)?, &a.relative_path)?)?,
            body
        );
        lib.verify_unit(&id)?;
        lib.verify_index()?;
        Ok(())
    }
}
