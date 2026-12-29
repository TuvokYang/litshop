//! Narrow same-revision PDF receipt append path.
//!
//! The secondary receipt transaction still follows the primary durable
//! dirty intent. We deliberately keep the existing fully prepared
//! projection (including independent post-cache source SHA validation)
//! as the exact oracle. Independently replayed textual/semantic source rows
//! are compared once in the same transaction. Only when unchanged rows, old coverage, manifest,
//! public metadata and newly terminal page identities prove an append-only
//! change do we avoid deleting/recreating previously committed FTS rows.
//! Any doubt before writing falls back to the ordinary full projection.
use super::*;

pub(super) struct Snapshot {
    old: ProjectionState,
    generation: String,
    pages: BTreeSet<u32>,
    other_coverage: Vec<SourceCoverage>,
}

fn page_set(r: &SourceCoverage) -> Option<BTreeSet<u32>> {
    let mut set = BTreeSet::new();
    for range in &r.ranges {
        let SourceCoverageRange::PdfPage { page } = range else {
            return None;
        };
        if *page == 0 || !set.insert(*page) {
            return None;
        }
    }
    Some(set)
}
fn continuation(view: &TaskView, m: &UnitManifest) -> Option<serde_json::Value> {
    view.cursor(m).map(|c| {
        serde_json::json!({
            "next_page":c.next_page,"page_count":c.page_count,"task_id":c.task_id,"parser_version":1
        })
    })
}

/// This gate runs while the prior primary projection is clean, after the
/// ordinary cursor and independent source verification. No DB mutation.
pub(super) fn capture(
    lib: &Library,
    m: &UnitManifest,
    a: &Attachment,
    view: &TaskView,
) -> Result<Option<Snapshot>> {
    // One PDF plus independently replayable textual/semantic sources. Other
    // PDF/media/unsupported sources keep ordinary fallback.
    if m.deleted
        || !m.attachments.iter().any(|candidate| candidate == a)
        || m.attachments.iter().any(|candidate| {
            candidate.id != a.id && {
                let kind = SourceCoverageKind::for_attachment(candidate);
                kind != SourceCoverageKind::PlainText
                    && semantic_resumable::semantic_kind(&kind).is_none()
            }
        })
    {
        return Ok(None);
    }
    let g = generation(&lib.db)?;
    if g.dirty {
        return Ok(None);
    }
    let Some(old) = projection_state(&lib.db, &m.id)? else {
        return Ok(None);
    };
    if !old.complete
        || old.revision != m.revision
        || old.signature.is_empty()
        || signature(&lib.root, &m.id, m.revision)? != old.signature
    {
        return Ok(None);
    }
    let (disk, digest) = read_revision_with_hash(&lib.root.join("units").join(&m.id), m.revision)?;
    if disk != *m || digest != old.manifest_sha256 {
        return Ok(None);
    }
    let marker = read_marker(&lib.root)?;
    if marker.format != 1
        || marker.generation != g.generation
        || marker.units_identity != stat_identity(&lib.root.join("units"), true)?
    {
        return Ok(None);
    }
    let prefix = format!("{} ", m.id);
    let prefix2 = format!("{}:", m.id);
    let mut unit_warnings: Vec<_> = g
        .warnings
        .iter()
        .filter(|w| w.starts_with(&prefix) || w.starts_with(&prefix2))
        .cloned()
        .collect();
    unit_warnings.sort();
    let mut old_warnings = old.warnings.clone();
    old_warnings.sort();
    if unit_warnings != old_warnings {
        return Ok(None);
    }
    if !public_metadata::can_retain_exact_unit(&lib.db, m, &digest)? {
        return Ok(None);
    }
    let coverage = source_coverage::for_unit(&lib.db, &lib.root, &m.id)?;
    if coverage.len() != m.attachments.len() {
        return Ok(None);
    }
    let Some(r) = coverage.iter().find(|r| r.attachment_id == a.id) else {
        return Ok(None);
    };
    if r.kind != SourceCoverageKind::Pdf
        || !r.verified_source
        || !r.expected_fulltext
        || r.attachment_id != a.id
        || r.attachment_sha256 != a.sha256
        || r.source_bytes != a.size
        || r.attachment_version != a.version
        || r.total_segments != Some(view.page_count() as u64)
        || r.continuation != continuation(view, m)
        || !matches!(
            r.state,
            SourceCoverageState::Partial | SourceCoverageState::ExtractionPending
        )
    {
        return Ok(None);
    }
    let Some(pages) = page_set(r) else {
        return Ok(None);
    };
    let mut expected: BTreeSet<u32> = view
        .receipts
        .values()
        .filter(|r| r.kind.terminal())
        .map(|r| r.page)
        .collect();
    for c in &m.ocr_corrections {
        if c.attachment_id == a.id && c.attachment_version == a.version {
            if c.source_sha256 != a.sha256 || c.page > view.page_count() {
                return Ok(None);
            }
            expected.insert(c.page);
        }
    }
    // Legacy-only corrected cache rows can differ from typed receipt
    // coverage. Do not infer a missing source; use full projection.
    if pages != expected {
        return Ok(None);
    }
    let invalid_marker: bool = lib.db.query_row("SELECT EXISTS(SELECT 1 FROM plaintext_resumed WHERE unit_id=?1 AND attachment_id=?2) OR EXISTS(SELECT 1 FROM semantic_resumed WHERE unit_id=?1 AND attachment_id=?2)",params![m.id,a.id],|r|r.get(0))?;
    if invalid_marker {
        return Ok(None);
    }
    let count:i64=lib.db.query_row("SELECT count(*) FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind='pdf_page'",params![m.id,a.id],|r|r.get(0))?;
    if count != pages.len() as i64 {
        return Ok(None);
    }
    Ok(Some(Snapshot {
        old,
        generation: g.generation,
        pages,
        other_coverage: coverage
            .into_iter()
            .filter(|r| r.attachment_id != a.id)
            .collect(),
    }))
}

fn same_old(a: &ProjectionState, b: &ProjectionState) -> bool {
    a.revision == b.revision
        && a.signature == b.signature
        && a.manifest_sha256 == b.manifest_sha256
        && a.warnings == b.warnings
        && a.complete == b.complete
}

/// Compare only rows that have NOT already undergone independent exact
/// source replay in this transaction. A pair (attachment id, search kind)
/// below can originate only from plan_rebind's verified map, never from
/// caller input, a stale cache, or a guessed kind. All other rows must
/// exactly match current prepared docs; their closure is checked by the
/// caller against newly terminal pages. No materialization/copy of long
/// verified plaintext bodies solely to re-compare them.
fn plan_append(
    db: &Connection,
    p: &PreparedProjection,
    old: &ProjectionState,
    disk: &UnitManifest,
) -> Result<Option<(BTreeSet<usize>, usize)>> {
    const MAX_VERIFIED_PAIRS: usize = 256;
    const MAX_VERIFIED_DOCS: usize = 10_000;
    if p.docs.len() > REUSE_DOC_LIMIT || p.retained_sources.len() > MAX_VERIFIED_PAIRS {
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
        *rev != old.revision || title != &disk.title || text != title
    }) {
        return Ok(None);
    }
    let mut expected = BTreeMap::<&str, BTreeMap<&str, usize>>::new();
    for (i, doc) in p.docs.iter().enumerate() {
        if expected
            .entry(doc.doc.kind.as_str())
            .or_default()
            .insert(&doc.doc.source_id, i)
            .is_some()
        {
            return Ok(None);
        }
    }
    let mut args = vec![p.id.clone()];
    let mut verified_count = 0usize;
    for (aid, kept) in &p.retained_sources {
        let kind = kept.kind();
        let n: usize = db.query_row(
            "SELECT count(*) FROM search_docs WHERE unit_id=?1 AND attachment_id=?2 AND kind=?3",
            params![p.id, aid, kind.as_str()],
            |r| r.get(0),
        )?;
        verified_count = verified_count.saturating_add(n);
        if verified_count > MAX_VERIFIED_DOCS {
            return Ok(None);
        }
        args.push(aid.clone());
        args.push(kind.as_str().to_string());
    }
    // Bind exact pair values in a CTE (bounded SQLite parameter count).
    // Unrelated IDs, mixed kinds, NULL attachments and duplicate/unexpected
    // rows cannot slip through the filter. plan_rebind checked exact row
    // closure, body, fold, source anchor, both FTS memberships for each
    // excluded pair in this same primary transaction.
    let mut sql = "SELECT d.rowid,d.kind,d.source_id,d.attachment_id,d.page,d.body,d.folded,d.anchor,d.timestamp_ms,EXISTS(SELECT 1 FROM search_fts f WHERE f.rowid=d.rowid),EXISTS(SELECT 1 FROM search_trigram t WHERE t.rowid=d.rowid) FROM search_docs d WHERE d.unit_id=?1".to_string();
    if !p.retained_sources.is_empty() {
        let values = (0..p.retained_sources.len())
            .map(|i| format!("(?{},?{})", 2 * i + 2, 2 * i + 3))
            .collect::<Vec<_>>()
            .join(",");
        sql = format!(
            "WITH verified(aid,kind) AS (VALUES {values}) {sql} AND NOT EXISTS(SELECT 1 FROM verified v WHERE v.aid=d.attachment_id AND v.kind=d.kind)"
        );
    }
    let mut q = db.prepare_cached(&sql)?;
    let mut rows = q.query(params_from_iter(args.iter()))?;
    let mut matched = BTreeSet::new();
    while let Some(row) = rows.next()? {
        if matched.len().saturating_add(verified_count) >= REUSE_DOC_LIMIT
            || row.get::<_, i64>(0)? <= 0
            || !row.get::<_, bool>(9)?
            || !row.get::<_, bool>(10)?
        {
            return Ok(None);
        }
        let kind = row.get_ref(1)?.as_str()?;
        let source = row.get_ref(2)?.as_str()?;
        let Some(&i) = expected.get(kind).and_then(|docs| docs.get(source)) else {
            return Ok(None);
        };
        if !matched.insert(i) || !exact_prepared_doc(row, &p.docs[i])? {
            return Ok(None);
        }
    }
    drop(rows);
    drop(q);
    let mut q = db.prepare_cached("SELECT kind,value,folded FROM facets WHERE unit_id=?1")?;
    let actual = q
        .query_map([&p.id], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?
        .collect::<rusqlite::Result<BTreeSet<_>>>()?;
    let expected_facets = p
        .facets
        .iter()
        .map(|(k, v, f)| (k.to_string(), v.clone(), f.clone()))
        .collect::<BTreeSet<_>>();
    if actual != expected_facets {
        return Ok(None);
    }
    Ok(Some((matched, verified_count)))
}

/// Returns false only before modifying primary rows, allowing the
/// ordinary safe full projection. Once writes start, errors propagate;
/// the transaction rolls back and the dirty marker remains for recovery.
pub(super) fn publish(
    lib: &mut Library,
    m: &UnitManifest,
    a: &Attachment,
    before: &Snapshot,
    view: &TaskView,
    changed: &[PdfPageReceipt],
) -> Result<bool> {
    let root = &lib.root;
    let tx = lib.db.unchecked_transaction()?;
    let g = generation(&tx)?;
    if !g.dirty || g.generation != before.generation {
        return Ok(false);
    }
    let Some(old) = projection_state(&tx, &m.id)? else {
        return Ok(false);
    };
    if !same_old(&old, &before.old) {
        return Ok(false);
    }
    // Re-establish exact current manifest and unchanged public payload.
    let (disk, digest) = read_revision_with_hash(&root.join("units").join(&m.id), m.revision)?;
    if disk != *m || digest != old.manifest_sha256 {
        return Ok(false);
    }
    let marker = read_marker(root)?;
    if marker.format != 1
        || marker.generation != g.generation
        || marker.units_identity != stat_identity(&root.join("units"), true)?
    {
        return Ok(false);
    }
    if !public_metadata::can_retain_exact_unit(&tx, &disk, &digest)? {
        return Ok(false);
    }
    // Actual previous complete prepare remains the authority: includes
    // source SHA verification AFTER durable receipt-cache publication,
    // exact typed cache validation, correction overlay and every note/
    // annotation/facet/metadata row. No independent proof removed.
    // Replay retained plaintext/semantic sources using the ordinary exact source
    // validators, including SHA, parser/segment body, contextual folded text,
    // anchors, FTS membership and coverage/cursor closure. Bound the added
    // temporary row oracle and source traversal scope; fall back on excess.
    const MAX_OTHER_SOURCE_BYTES: u64 = 128 * 1024 * 1024;
    let other_bytes = disk
        .attachments
        .iter()
        .filter(|x| x.id != a.id)
        .try_fold(0u64, |n, x| n.checked_add(x.size));
    if other_bytes.is_none_or(|n| n > MAX_OTHER_SOURCE_BYTES) {
        return Ok(false);
    }
    let retained = resumable::plan_rebind(&tx, root, &disk, Some(&old), &g)?;
    if retained.len() != before.other_coverage.len()
        || before.other_coverage.iter().any(|r| {
            retained
                .get(&r.attachment_id)
                .is_none_or(|kept| kept.coverage != *r)
        })
    {
        return Ok(false);
    }
    let p = prepare_projection_with_retained(root, &disk, &digest, true, retained, None)?;
    let mut expected_warnings = old.warnings.clone();
    expected_warnings.sort();
    let mut actual_warnings = p.warnings.clone();
    actual_warnings.sort();
    if !p.complete
        || p.deleted
        || actual_warnings != expected_warnings
        || p.coverage.len() != disk.attachments.len()
        || p.signature == old.signature
    {
        return Ok(false);
    }
    let Some(r) = p.coverage.iter().find(|r| r.attachment_id == a.id) else {
        return Ok(false);
    };
    if r.kind != SourceCoverageKind::Pdf
        || !r.verified_source
        || !r.expected_fulltext
        || r.attachment_id != a.id
        || r.attachment_version != a.version
        || r.attachment_sha256 != a.sha256
        || r.source_bytes != a.size
        || r.total_segments != Some(view.page_count() as u64)
        || r.continuation != continuation(view, m)
    {
        return Ok(false);
    }
    let complete = view.is_complete(m);
    if complete != (r.state == SourceCoverageState::Complete)
        || r.detail != (!complete).then(|| view.pending_detail(m))
    {
        return Ok(false);
    }
    let new_pages: BTreeSet<u32> = changed
        .iter()
        .filter(|r| r.kind.terminal() && !before.pages.contains(&r.page))
        .map(|r| r.page)
        .collect();
    let mut expected = before.pages.clone();
    expected.extend(new_pages.iter().copied());
    if page_set(r) != Some(expected) {
        return Ok(false);
    }
    // Keep unrelated coverage and resume markers untouched. Already-replayed
    // source rows do not need to be copied into the prepared oracle or
    // compared a second time. The bounded pair filter proves all remaining
    // rows against current authoritative prepare and exact changed receipts.
    let target_coverage = r.clone();
    let Some((matched, verified_count)) = plan_append(&tx, &p, &old, &disk).ok().flatten() else {
        return Ok(false);
    };
    // Every old row has exact prepared body, anchor, folded text and a
    // corresponding word/trigram FTS row. The only additional prepared
    // rows must be the actual newly terminal page receipts for this task.
    let mut inserted_pages = BTreeSet::new();
    for (i, doc) in p.docs.iter().enumerate() {
        if matched.contains(&i) {
            continue;
        }
        let Some(page) = doc.doc.page else {
            return Ok(false);
        };
        if doc.doc.kind != SearchKind::PdfPage
            || doc.doc.attachment_id.as_deref() != Some(a.id.as_str())
            || !new_pages.contains(&page)
            || !inserted_pages.insert(page)
        {
            return Ok(false);
        }
        // New machine text must be exactly the validated changed receipt,
        // unless a correction already projected it (in which case it
        // belonged to before.pages and would not be newly appended).
        if !changed
            .iter()
            .any(|r| r.page == page && r.kind.terminal() && r.text == doc.doc.body)
        {
            return Ok(false);
        }
    }
    if inserted_pages != new_pages {
        return Ok(false);
    }
    let retained_count = matched.len().saturating_add(verified_count);
    let mut fts = FtsWriteBatch::begin(&tx, g.pending > 0)?;
    let updated = cached_execute(
        &tx,
        "UPDATE unit_projection SET signature=?1 WHERE id=?2 AND revision=?3 AND signature=?4 AND manifest_sha256=?5 AND complete=1",
        params![
            p.signature,
            m.id,
            old.revision,
            old.signature,
            old.manifest_sha256
        ],
    )?;
    ensure!(updated == 1, "prior PDF projection changed during append");
    // Replace ONLY the PDF coverage row; FK-cascading deletion of other
    // source rows would silently remove their durable resume markers.
    ensure!(
        cached_execute(
            &tx,
            "DELETE FROM source_coverage WHERE unit_id=?1 AND attachment_id=?2",
            params![m.id, a.id]
        )? == 1,
        "prior PDF coverage changed during append"
    );
    source_coverage::insert(&tx, &[target_coverage])?;
    let docs = p
        .docs
        .into_iter()
        .enumerate()
        .filter_map(|(i, doc)| (!matched.contains(&i)).then_some(doc))
        .collect();
    insert_prepared_docs(&tx, &m.id, docs, true, &mut fts, None)?;
    fts.flush(&tx)?;
    let generation = Uuid::new_v4().to_string();
    fts.negative.finish(&tx, &generation, g.pending)?;
    let changed = cached_execute(
        &tx,
        "UPDATE index_generation SET generation=?1,dirty=0 WHERE singleton=1 AND generation=?2 AND dirty=1",
        params![generation, g.generation],
    )?;
    ensure!(
        changed == 1,
        "primary PDF publication generation changed unexpectedly"
    );
    // No items/facets/public-metadata row rewrite: same exact manifest and
    // all prior rows were proved unchanged. Counter semantics match existing
    // reuse diagnostics (attempt within transaction).
    REUSE_PUBLICATIONS.fetch_add(1, AtomicOrdering::Relaxed);
    REUSE_RETAINED.fetch_add(retained_count as u64, AtomicOrdering::Relaxed);
    REUSE_REPLACED.fetch_add(inserted_pages.len() as u64, AtomicOrdering::Relaxed);
    tx.commit()?;
    publish_marker(root, &generation)?;
    lib.warnings = g.warnings;
    Ok(true)
}
