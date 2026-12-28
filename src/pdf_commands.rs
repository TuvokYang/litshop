//! CLI bindings for shared durable PDF extraction. Cursor options contain
//! identities, never executable/model paths; explicit trusted runtime paths
//! are supplied by the operator on each process invocation.
use anyhow::{ensure, Context, Result};
use litshop_core::{Library, PdfIndexCursor, SourceCoverageKind, SourceCoverageState};
use litshop_index_native::pdf::{self, OcrRuntime, PdfRecoveryReport};
use litshop_pdf::{
    ocr::{OcrConfig, OcrEngine, OcrOptions},
    PdfEngine,
};
use std::path::{Path, PathBuf};

pub fn bind_ocr(executable: PathBuf, tessdata: Option<PathBuf>) -> Result<OcrEngine> {
    let mut config = OcrConfig::new(executable);
    config.tessdata_dir = tessdata;
    OcrEngine::new(config)
}
pub fn cursor_ocr_options(cursor: &PdfIndexCursor) -> Option<OcrOptions> {
    cursor.options.ocr.as_ref().map(|o| OcrOptions {
        languages: o.languages.clone(),
        dpi: o.dpi,
        force: o.force,
        page_segmentation_mode: o.page_segmentation_mode,
        min_native_text_chars: o.min_native_text_chars,
    })
}
pub fn coverage(lib: &Library, id: &str, aid: &str) -> Result<litshop_core::SourceCoverage> {
    let m = lib.load(id)?;
    let a = m
        .attachments
        .iter()
        .find(|a| a.id == aid)
        .context("PDF attachment not found")?;
    lib.source_coverage(id)?
        .into_iter()
        .find(|r| {
            r.kind == SourceCoverageKind::Pdf
                && r.attachment_id == aid
                && r.attachment_version == a.version
                && r.attachment_sha256 == a.sha256
                && r.source_bytes == a.size
        })
        .context("Exact current PDF source coverage unavailable")
}

/// Legacy user-facing pdf-index / pdf-ocr-index now use the same bounded
/// durable task adapter, not whole-document in-memory cache replacement.
pub fn run_selected(
    lib: &mut Library,
    id: &str,
    aid: &str,
    engine: &PdfEngine,
    ocr: OcrRuntime<'_>,
    steps: u32,
    pages: u32,
) -> Result<litshop_core::SourceCoverage> {
    ensure!(
        steps <= 128 && (1..=64).contains(&pages),
        "invalid bounded PDF job budget"
    );
    if steps == 0 {
        return coverage(lib, id, aid);
    }
    if ocr.is_none() {
        let current = coverage(lib, id, aid)?;
        if current.state == SourceCoverageState::Complete && current.verified_source {
            // Plain native indexing does not implicitly replace trusted OCR
            // results. An explicit reset or chosen OCR policy can redo work.
            lib.verified_attachment_path(id, aid)?;
            return Ok(current);
        }
        if lib
            .pending_pdf_indexes()?
            .into_iter()
            .any(|c| c.unit_id == id && c.attachment_id == aid && c.options.ocr.is_some())
        {
            eprintln!("An existing PDF task requires its trusted OCR runtime/options. Use index-pdf-advance or an explicit reset; prior verified receipts retained.");
            return Ok(current);
        }
    }
    let mut next = pdf::prepare(lib, id, aid, engine, ocr)?;
    for _ in 0..steps {
        let Some(cursor) = next else {
            break;
        };
        let progress = pdf::advance(lib, &cursor, engine, ocr, pages, None, |_, _| Ok(()))?;
        next = progress.next;
        if next.as_ref() == Some(&cursor) {
            break;
        }
    }
    coverage(lib, id, aid)
}

/// Independent recovery is scoped to authenticated recovered/unchanged IDs.
/// It never implicitly changes a completed source's reader/OCR policy.
pub fn recover(
    lib: &mut Library,
    ids: &[String],
    pdfium: Option<&Path>,
    tesseract: Option<PathBuf>,
    tessdata: Option<PathBuf>,
    options: OcrOptions,
    steps: u32,
    pages: u32,
) -> Result<PdfRecoveryReport> {
    let pdf = PdfEngine::bind(pdfium);
    let engine = pdf.as_ref().ok();
    // Missing reader runtime does not block original/other source recovery.
    // Avoid starting any selected OCR process when zero budget is deliberate.
    let ocr = tesseract
        .filter(|_| engine.is_some() && steps > 0)
        .map(|path| bind_ocr(path, tessdata));
    let ocr_error = ocr
        .as_ref()
        .and_then(|o| o.as_ref().err())
        .map(|e| format!("OCR runtime unavailable: {e:#}"));
    let ocr_runtime = ocr
        .as_ref()
        .and_then(|o| o.as_ref().ok())
        .map(|e| (e, &options));
    let mut report = pdf::recover(
        lib,
        ids,
        engine,
        ocr_runtime,
        if ocr_error.is_some() { 0 } else { steps },
        pages,
        None,
        |_, _, _, _| Ok(()),
    )?;
    let runtime_error = ocr_error.or_else(|| {
        pdf.err()
            .map(|e| format!("PDFium runtime unavailable: {e:#}"))
    });
    if let Some(error) = runtime_error {
        for message in report.pending.values_mut() {
            if message.contains("runtime unavailable") || message.contains("zero step budget") {
                *message = error.clone();
            }
        }
    }
    Ok(report)
}
