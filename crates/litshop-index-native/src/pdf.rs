use anyhow::{anyhow, ensure, Context, Result};
use litshop_core::{
    Library, PdfIndexCursor, PdfIndexOcrOptions, PdfIndexOptions, PdfIndexProgress, PdfPageReceipt,
    PdfPageReceiptKind, SourceCoverageKind, SourceCoverageRange, SourceCoverageState,
};
use litshop_pdf::{
    ocr::{OcrCancellation, OcrEngine, OcrOptions},
    PdfEngine, PdfIndexPageReceiptKind, PdfIndexSource,
};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};

pub type OcrRuntime<'a> = Option<(&'a OcrEngine, &'a OcrOptions)>;
const MAX_TEXT_BYTES: usize = 16 * 1024 * 1024;

fn ocr_task_options(
    ocr: OcrRuntime<'_>,
    cancel: Option<&OcrCancellation>,
) -> Result<Option<PdfIndexOcrOptions>> {
    ocr.map(|(engine, opts)| -> Result<PdfIndexOcrOptions> {
        Ok(PdfIndexOcrOptions {
            engine: engine.index_identity_with_cancel(opts, cancel)?,
            languages: opts.languages.clone(),
            dpi: opts.dpi,
            force: opts.force,
            page_segmentation_mode: opts.page_segmentation_mode,
            min_native_text_chars: opts.min_native_text_chars,
        })
    })
    .transpose()
}
pub fn task_options(pdf: &PdfEngine, ocr: OcrRuntime<'_>) -> Result<PdfIndexOptions> {
    Ok(PdfIndexOptions {
        reader: pdf.index_runtime_identity()?,
        ocr: ocr_task_options(ocr, None)?,
    })
}

/// Initialize or resume the exact current source + runtime policy. No-op
/// only when Core proves the same task already complete, never by merely
/// observing a legacy complete flag or by matching an error string.
pub fn prepare(
    lib: &mut Library,
    id: &str,
    attachment_id: &str,
    pdf: &PdfEngine,
    ocr: OcrRuntime<'_>,
) -> Result<Option<PdfIndexCursor>> {
    let manifest = lib.load(id)?;
    ensure!(!manifest.deleted, "deleted source is not indexable");
    let attachment = manifest
        .attachments
        .iter()
        .find(|a| a.id == attachment_id)
        .context("PDF attachment not found")?;
    ensure!(
        attachment.media_type == "application/pdf",
        "attachment is not PDF"
    );
    // Contained native read-only reference; the reader independently
    // hashes the exact original before/after establishing page count, and
    // Core independently verifies it before creating the durable task.
    // Avoid a third redundant full-file hash at this adapter boundary.
    let path = lib.attachment_path(id, attachment_id)?;
    let source = pdf.inspect_index_source(&path, &attachment.sha256, attachment.size)?;
    let options = PdfIndexOptions {
        reader: source.reader.clone(),
        ocr: ocr_task_options(ocr, None)?,
    };
    lib.start_pdf_index(
        id,
        attachment_id,
        attachment.version,
        source.page_count,
        options,
    )
}

/// Extract and commit one bounded page batch. The supplied cursor must
/// still match source, task and actual runtime policy. Cancellation before
/// publication returns an error without advancing the durable cursor.
pub fn advance(
    lib: &mut Library,
    cursor: &PdfIndexCursor,
    pdf: &PdfEngine,
    ocr: OcrRuntime<'_>,
    max_pages: u32,
    cancel: Option<&OcrCancellation>,
    progress: impl FnMut(u32, u32) -> Result<()>,
) -> Result<PdfIndexProgress> {
    ensure!(
        (1..=64).contains(&max_pages),
        "PDF batch must be 1–64 pages"
    );
    ensure!(
        !cancel.is_some_and(OcrCancellation::is_cancelled),
        "PDF index extraction cancelled before batch"
    );
    // Explicit OCR policy must match BEFORE any OCR execution; the
    // reader additionally verifies executable/model evidence during and
    // after the batch. PDFium's exact expected binary identity is checked
    // by the reader before and after native extraction.
    ensure!(
        ocr_task_options(ocr, cancel)? == cursor.options.ocr,
        "reader/OCR policy changed; explicitly prepare current policy"
    );
    let limit = lib.pdf_index_batch_limit(cursor, max_pages)?;
    ensure!(
        limit > 0 && limit <= max_pages,
        "invalid unresolved page range"
    );
    // Scoped native reference only. Reader performs two full SHA/size
    // proofs and Core performs a separate exact verification at commit;
    // the former adapter pre-check duplicated those reads.
    let path = lib.attachment_path(&cursor.unit_id, &cursor.attachment_id)?;
    let source = PdfIndexSource {
        sha256: cursor.attachment_sha256.clone(),
        bytes: cursor.source_bytes,
        page_count: cursor.page_count,
        reader: cursor.options.reader.clone(),
    };
    let batch = pdf.extract_index_batch(
        &path,
        &source,
        cursor.next_page,
        limit,
        MAX_TEXT_BYTES,
        ocr,
        cancel,
        progress,
    )?;
    ensure!(
        batch.ocr_engine_identity.as_deref()
            == cursor.options.ocr.as_ref().map(|o| o.engine.as_str()),
        "OCR executable or language model identity changed during bounded extraction"
    );
    ensure!(
        batch.source.sha256 == source.sha256
            && batch.source.bytes == source.bytes
            && batch.source.page_count == source.page_count
            && batch.source.reader == source.reader,
        "reader batch identity changed"
    );
    if batch.pages.is_empty() {
        return Err(anyhow!(
            "{}",
            batch.warning.unwrap_or_else(|| {
                "PDF budget did not fit an unresolved page; explicit review required".into()
            })
        ));
    }
    let mut receipts = Vec::with_capacity(batch.pages.len());
    for p in batch.pages {
        let kind = match p.kind {
            PdfIndexPageReceiptKind::NativeText => PdfPageReceiptKind::NativeText,
            PdfIndexPageReceiptKind::OcrText => PdfPageReceiptKind::OcrText,
            PdfIndexPageReceiptKind::VerifiedEmpty => PdfPageReceiptKind::VerifiedEmpty,
            PdfIndexPageReceiptKind::PendingOcr => PdfPageReceiptKind::PendingOcr,
            PdfIndexPageReceiptKind::RuntimeUnavailable => PdfPageReceiptKind::RuntimeUnavailable,
        };
        receipts.push(PdfPageReceipt {
            page: p.page,
            text: p.text,
            kind,
            extractor: p.extractor,
        });
    }
    // Cancellation observed before the atomic Core transaction must not
    // publish the batch. Core owns atomicity once the transaction starts.
    ensure!(
        !cancel.is_some_and(OcrCancellation::is_cancelled),
        "PDF index extraction cancelled before durable commit"
    );
    lib.advance_pdf_index(cursor, &receipts)
}

#[derive(Debug, Default, Serialize)]
pub struct PdfRecoveryReport {
    pub indexed_pdf_attachments: usize,
    pub indexed_pages: usize,
    pub pending: BTreeMap<String, String>,
    pub committed_steps: u32,
    pub cancelled: bool,
}

fn label(id: &str, attachment: &str, version: u64) -> String {
    format!("{id}/{attachment}/v{version}")
}

/// Verify local identities, prepare eligible PDF tasks, then fairly advance
/// up to max_steps bounded batches. Existing exact completed sources are
/// counted without re-extracting; no runtime means explicit pending for
/// unindexed sources. Only the caller's authenticated unit scope is
/// eligible. The caller controls whether to retry after a pending OCR page.
pub fn recover(
    lib: &mut Library,
    ids: &[String],
    pdf: Option<&PdfEngine>,
    ocr: OcrRuntime<'_>,
    max_steps: u32,
    max_pages: u32,
    cancel: Option<&OcrCancellation>,
    mut progress: impl FnMut(&str, &str, u32, u32) -> Result<()>,
) -> Result<PdfRecoveryReport> {
    ensure!(
        max_steps <= 128 && (1..=64).contains(&max_pages),
        "invalid PDF recovery job budget"
    );
    let mut report = PdfRecoveryReport::default();
    let mut sources = Vec::new();
    let mut eligible = BTreeSet::new();
    let mut failed_preparation = BTreeSet::new();
    // Recovery is not a policy reset. Keep an already complete exact source,
    // and don't implicitly downgrade a pending OCR task to native-only when
    // its trusted OCR runtime was not configured on this process.
    let prior_pending = lib.pending_pdf_indexes()?;
    for id in ids {
        let m = match lib.load(id) {
            Ok(m) => m,
            Err(e) => {
                report.pending.insert(
                    id.clone(),
                    format!("Current native source unreadable: {e:#}"),
                );
                continue;
            }
        };
        if m.deleted {
            continue;
        }
        for a in m
            .attachments
            .into_iter()
            .filter(|a| a.media_type == "application/pdf")
        {
            let task_label = label(id, &a.id, a.version);
            if let Some(engine) = pdf {
                if max_steps > 0 && !cancel.is_some_and(OcrCancellation::is_cancelled) {
                    let complete = lib.source_coverage(id).is_ok_and(|rows| {
                        rows.into_iter().any(|r| {
                            r.kind == SourceCoverageKind::Pdf
                                && r.attachment_id == a.id
                                && r.attachment_version == a.version
                                && r.attachment_sha256 == a.sha256
                                && r.source_bytes == a.size
                                && r.verified_source
                                && r.state == SourceCoverageState::Complete
                        })
                    });
                    let pending_ocr = prior_pending.iter().find(|c| {
                        c.unit_id == *id
                            && c.attachment_id == a.id
                            && c.attachment_version == a.version
                            && c.options.ocr.is_some()
                    });
                    if complete {
                        // Re-verify the exact original below, but don't rotate
                        // a complete policy just because recovery ran again.
                    } else if pending_ocr.is_some() && ocr.is_none() {
                        report.pending.insert(task_label.clone(),"Existing PDF task requires its trusted OCR runtime/options; retained prior page receipts".into());
                    } else if let Some(old) = pending_ocr {
                        // Automatic recovery is not consent to replace an
                        // already chosen OCR engine/model or extraction policy.
                        // The explicit prepare/start operation can rotate it.
                        match task_options(engine, ocr) {
                            Ok(current) if current == old.options => {
                                eligible.insert((id.clone(), a.id.clone()));
                            }
                            Ok(_) => {
                                report.pending.insert(task_label.clone(), "Existing OCR task policy differs; explicitly start a reviewed PDF policy to change it".into());
                            }
                            Err(e) => {
                                report.pending.insert(
                                    task_label.clone(),
                                    format!("Existing OCR task runtime unavailable: {e:#}"),
                                );
                            }
                        }
                    } else {
                        match prepare(lib, id, &a.id, engine, ocr) {
                            Ok(Some(_)) => {
                                eligible.insert((id.clone(), a.id.clone()));
                            }
                            Ok(None) => {}
                            Err(e) => {
                                failed_preparation.insert(task_label.clone());
                                report.pending.insert(task_label.clone(), format!("{e:#}"));
                            }
                        }
                    }
                }
            }
            sources.push((id.clone(), a.id, a.version, a.sha256, a.size));
        }
    }
    let mut previous: Option<String> = None;
    let mut blocked = BTreeSet::new();
    if let Some(engine) = pdf {
        for _ in 0..max_steps {
            if cancel.is_some_and(OcrCancellation::is_cancelled) {
                report.cancelled = true;
                break;
            }
            let mut queue = lib.pending_pdf_indexes()?;
            queue.retain(|c| {
                eligible.contains(&(c.unit_id.clone(), c.attachment_id.clone()))
                    && !blocked.contains(&label(&c.unit_id, &c.attachment_id, c.attachment_version))
            });
            let key =
                |c: &PdfIndexCursor| label(&c.unit_id, &c.attachment_id, c.attachment_version);
            queue.sort_by_cached_key(key);
            let pos = previous
                .as_ref()
                .and_then(|p| queue.iter().position(|c| key(c) > *p))
                .unwrap_or(0);
            let Some(cursor) = queue.into_iter().nth(pos) else {
                break;
            };
            let task_label = key(&cursor);
            previous = Some(task_label.clone());
            match advance(
                lib,
                &cursor,
                engine,
                ocr,
                max_pages,
                cancel,
                |page, total| progress(&cursor.unit_id, &cursor.attachment_id, page, total),
            ) {
                Ok(result) => {
                    report.committed_steps += 1;
                    if result.next.as_ref() == Some(&cursor) {
                        blocked.insert(task_label.clone());
                        report.pending.insert(
                            task_label,
                            "Unresolved page remains; review OCR/runtime or retry explicitly"
                                .into(),
                        );
                    }
                }
                Err(e) => {
                    blocked.insert(task_label.clone());
                    report.pending.insert(task_label, format!("{e:#}"));
                    if cancel.is_some_and(OcrCancellation::is_cancelled) {
                        report.cancelled = true;
                        break;
                    }
                }
            }
        }
    }
    report.cancelled |= cancel.is_some_and(OcrCancellation::is_cancelled);
    // Re-read current exact coverage after all commits. No stale initial
    // warning can turn a now-completed verified source into a false failure;
    // likewise an error/unfinished source can never be marked complete.
    for (id, aid, version, sha, size) in sources {
        let task_label = label(&id, &aid, version);
        let row = match lib.source_coverage(&id) {
            Ok(rows) => rows.into_iter().find(|c| {
                c.kind == SourceCoverageKind::Pdf
                    && c.attachment_id == aid
                    && c.attachment_version == version
                    && c.attachment_sha256 == sha
                    && c.source_bytes == size
            }),
            Err(e) => {
                report.pending.insert(
                    task_label.clone(),
                    format!("Exact coverage unavailable: {e:#}"),
                );
                None
            }
        };
        let Some(row) = row else {
            report
                .pending
                .entry(task_label)
                .or_insert_with(|| "Exact PDF source coverage unavailable".into());
            continue;
        };
        if row.verified_source {
            report.indexed_pages += row
                .ranges
                .iter()
                .filter(|r| matches!(r, SourceCoverageRange::PdfPage { .. }))
                .count();
        }
        if row.state == SourceCoverageState::Complete
            && row.verified_source
            && !failed_preparation.contains(&task_label)
        {
            match lib.verified_attachment_path(&id, &aid) {
                Ok(_) => {
                    report.indexed_pdf_attachments += 1;
                    report.pending.remove(&task_label);
                }
                Err(e) => {
                    report.pending.insert(
                        task_label,
                        format!("Completed PDF no longer verifies: {e:#}"),
                    );
                }
            }
        } else {
            let reason = if pdf.is_none() {
                "PDFium runtime unavailable; provide a trusted local library".into()
            } else if max_steps == 0 {
                "PDF continuation paused by zero step budget".into()
            } else {
                row.detail
                    .unwrap_or_else(|| "PDF page/OCR continuation pending".into())
            };
            report.pending.entry(task_label).or_insert(reason);
        }
    }
    Ok(report)
}
