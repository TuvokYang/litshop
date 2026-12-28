//! Bounded, durable-index reader adapter. No Core dependency: the caller
//! maps exact-source receipts into Core's independently verified task.
use super::*;
use crate::ocr::{OcrCancellation, OcrEngine, OcrOptions};

const MAX_BATCH_PAGES: u32 = 64;
const MAX_BATCH_TEXT: usize = 32 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PdfIndexSource {
    pub sha256: String,
    pub bytes: u64,
    pub page_count: u32,
    pub reader: String,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum PdfIndexPageReceiptKind {
    NativeText,
    OcrText,
    VerifiedEmpty,
    PendingOcr,
    RuntimeUnavailable,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PdfIndexPageReceipt {
    pub page: u32,
    pub text: String,
    pub kind: PdfIndexPageReceiptKind,
    pub extractor: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PdfIndexBatch {
    pub source: PdfIndexSource,
    pub pages: Vec<PdfIndexPageReceipt>,
    /// Exact executable/language-data identity actually verified during this
    /// batch. The durable Core adapter must compare this to its task policy.
    pub ocr_engine_identity: Option<String>,
    /// Next sequential ordinal not returned by this bounded read. Core
    /// owns unresolved-page retry scheduling and durable task identity.
    pub next_page: Option<u32>,
    /// Human-readable diagnostic for a local OCR worker failure, if any.
    /// No failed/unrecognized page is fabricated into a verified blank.
    pub warning: Option<String>,
}
fn cancelled(cancel: Option<&OcrCancellation>) -> Result<()> {
    ensure!(
        !cancel.is_some_and(OcrCancellation::is_cancelled),
        "PDF index extraction cancelled"
    );
    Ok(())
}
/// Same complete SHA-256 proof, with bounded cancellation points during
/// source/runtime/model reads. No receipt can be returned for a cancelled
/// hash; the caller must retry the identical verified source.
pub(crate) fn hash_index_file(path: &Path, cancel: Option<&OcrCancellation>) -> Result<String> {
    let mut file = File::open(path)?;
    let mut digest = Sha256::new();
    let mut buffer = vec![0u8; 1024 * 1024];
    loop {
        cancelled(cancel)?;
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
    }
    cancelled(cancel)?;
    Ok(format!("{:x}", digest.finalize()))
}
pub(super) fn check_source(
    path: &Path,
    sha: &str,
    bytes: u64,
    cancel: Option<&OcrCancellation>,
) -> Result<FileStamp> {
    ensure!(
        sha.len() == 64
            && sha
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)),
        "invalid expected PDF SHA-256"
    );
    let stamp = FileStamp::read(path)?;
    ensure!(
        stamp.size == bytes && hash_index_file(&stamp.path, cancel)? == sha,
        "PDF source checksum/size differs from committed attachment"
    );
    ensure!(
        FileStamp::read(&stamp.path)? == stamp,
        "PDF source changed during exact verification"
    );
    Ok(stamp)
}
impl PdfEngine {
    /// Durable tasks require a provably identified, explicitly selected or
    /// adjacent PDFium binary. Anonymous system-loader bindings remain
    /// usable for ordinary reading, but not durable proof production.
    pub fn index_runtime_identity(&self) -> Result<String> {
        self.index_runtime_identity_with_cancel(None)
    }
    /// Runtime is bound once for the life of the process; copy the pinned
    /// path/digest under the PDFium mutex, then hash outside it so a long
    /// proof read cannot hold the global native render lock.
    pub fn index_runtime_identity_with_cancel(
        &self,
        cancel: Option<&OcrCancellation>,
    ) -> Result<String> {
        cancelled(cancel)?;
        let (path, digest) = {
            let guard = RUNTIME
                .lock()
                .map_err(|_| anyhow!("PDF runtime lock poisoned"))?;
            let runtime = guard.as_ref().context("PDFium runtime not initialized")?;
            let path=runtime.source.clone().context("durable PDF indexing requires an explicit or adjacent trusted PDFium library path; system-loader binary identity is unknown")?;
            let digest = runtime
                .source_sha256
                .clone()
                .context("durable PDFium digest unavailable")?;
            (path, digest)
        };
        ensure!(
            hash_index_file(&path, cancel)? == digest,
            "bound PDFium library changed on disk; restart with trusted runtime"
        );
        Ok(format!("pdfium-{PDFIUM_BUILD}:sha256:{digest}"))
    }
    pub fn inspect_index_source(
        &self,
        path: &Path,
        expected_sha256: &str,
        expected_bytes: u64,
    ) -> Result<PdfIndexSource> {
        let reader = self.index_runtime_identity()?;
        let stamp = check_source(path, expected_sha256, expected_bytes, None)?;
        let page_count = self.with_document(&stamp.path, |doc| {
            ensure!(
                doc.permissions().can_extract_text_and_graphics()?,
                "PDF does not permit text extraction"
            );
            let n = doc.pages().len() as u32;
            ensure!(
                n > 0 && n <= MAX_PAGES,
                "PDF source has unsupported or zero page count"
            );
            Ok(n)
        })?;
        ensure!(
            check_source(&stamp.path, expected_sha256, expected_bytes, None)? == stamp,
            "PDF changed while establishing page count"
        );
        ensure!(
            self.index_runtime_identity()? == reader,
            "PDFium runtime identity changed"
        );
        Ok(PdfIndexSource {
            sha256: expected_sha256.into(),
            bytes: expected_bytes,
            page_count,
            reader,
        })
    }

    /// A native batch uses one PDFium document open for text and structural
    /// empty-page evidence. OCR is optional, explicit and operates on fresh
    /// raster reads only, with verified executable/model identities. Every
    /// returned receipt is contiguous, bounded and belongs to the same
    /// byte-exact immutable source. Errors/cancellation publish no receipts.
    pub fn extract_index_batch(
        &self,
        path: &Path,
        source: &PdfIndexSource,
        start_page: u32,
        max_pages: u32,
        max_text_bytes: usize,
        ocr: Option<(&OcrEngine, &OcrOptions)>,
        cancel: Option<&OcrCancellation>,
        mut progress: impl FnMut(u32, u32) -> Result<()>,
    ) -> Result<PdfIndexBatch> {
        ensure!(
            (1..=MAX_BATCH_PAGES).contains(&max_pages)
                && (1..=MAX_BATCH_TEXT).contains(&max_text_bytes),
            "PDF index batch budget exceeds limit"
        );
        ensure!(
            start_page > 0 && start_page <= source.page_count && source.page_count <= MAX_PAGES,
            "PDF index cursor outside source page count"
        );
        cancelled(cancel)?;
        ensure!(
            self.index_runtime_identity_with_cancel(cancel)? == source.reader,
            "PDFium runtime differs from durable task"
        );
        let stamp = check_source(path, &source.sha256, source.bytes, cancel)?;
        let ocr_evidence = ocr
            .map(|(engine, options)| engine.index_evidence_with_cancel(options, cancel))
            .transpose()?;
        progress(start_page - 1, source.page_count)?;
        // Native extraction is single-open and fresh, no viewer cache.
        // Retain the bounded native prefix; OCR may reduce that prefix
        // further if its recognized text consumes the remaining budget.
        let native = self.with_document(&stamp.path, |doc| {
            ensure!(
                doc.permissions().can_extract_text_and_graphics()?,
                "PDF does not permit text extraction"
            );
            ensure!(
                doc.pages().len() as u32 == source.page_count,
                "PDF page count differs from verified task"
            );
            let until = start_page
                .saturating_add(max_pages - 1)
                .min(source.page_count);
            let mut rows = Vec::with_capacity(max_pages as usize);
            let mut bytes = 0usize;
            for page in start_page..=until {
                cancelled(cancel)?;
                let p = get_page(doc, page)?;
                let text = page_text(&p)?;
                let cost = text
                    .len()
                    .checked_add(256)
                    .context("PDF text budget overflow")?;
                if bytes.saturating_add(cost) > max_text_bytes {
                    break;
                }
                // Positive, deliberately conservative empty-page evidence:
                // no native text, zero PDFium page objects, zero annotations
                // including widgets, and a fresh all-white opaque raster.
                // A white image object, vector drawing or OCR no-text result
                // can never satisfy it. Render failure leaves unresolved.
                let empty = text.trim().is_empty()
                    && p.objects().is_empty()
                    && p.annotations().is_empty()
                    && render(&p, 256, true)
                        .map(|r| {
                            r.rgba
                                .chunks_exact(4)
                                .all(|pixel| pixel == [255, 255, 255, 255])
                        })
                        .unwrap_or(false);
                rows.push((page, text, empty));
                bytes += cost;
            }
            Ok(rows)
        })?;
        ensure!(
            !native.is_empty(),
            "PDF index text budget cannot hold next whole page; increase bounded step"
        );
        let mut pages = Vec::with_capacity(native.len());
        let mut bytes = 0usize;
        let mut warning = None;
        for (page, native, verified_empty) in native {
            cancelled(cancel)?;
            let receipt = if verified_empty {
                PdfIndexPageReceipt{page,text:String::new(),kind:PdfIndexPageReceiptKind::VerifiedEmpty,extractor:format!("pdfium-{PDFIUM_BUILD}:verified-empty:zero_objects_zero_annotations_white_raster")}
            } else {
                let meaningful = native.chars().filter(|c| c.is_alphanumeric()).count();
                let want_ocr = ocr.is_some_and(|(_, options)| {
                    options.force || meaningful < options.min_native_text_chars
                });
                if want_ocr {
                    let (engine, options) = ocr.expect("OCR policy");
                    let evidence = ocr_evidence.as_ref().expect("verified OCR runtime");
                    match engine.ocr_index_page_fresh(
                        self,
                        &stamp.path,
                        page,
                        options,
                        &evidence.tessdata_dir,
                        cancel,
                    ) {
                        Ok(result) if !result.text.trim().is_empty() => PdfIndexPageReceipt {
                            page,
                            text: result.text,
                            kind: PdfIndexPageReceiptKind::OcrText,
                            extractor: result.extractor,
                        },
                        Ok(result) => PdfIndexPageReceipt {
                            page,
                            text: String::new(),
                            kind: PdfIndexPageReceiptKind::PendingOcr,
                            extractor: format!("{}:no-recognized-text", result.extractor),
                        },
                        Err(error) => {
                            cancelled(cancel)?;
                            warning = Some(format!("Local OCR failed for page {page}: {error:#}"));
                            PdfIndexPageReceipt {
                                page,
                                text: String::new(),
                                kind: PdfIndexPageReceiptKind::RuntimeUnavailable,
                                extractor: format!("tesseract-{}:worker-failed", engine.version()),
                            }
                        }
                    }
                } else if !native.trim().is_empty() {
                    PdfIndexPageReceipt {
                        page,
                        text: native,
                        kind: PdfIndexPageReceiptKind::NativeText,
                        extractor: source.reader.clone(),
                    }
                } else {
                    PdfIndexPageReceipt {
                        page,
                        text: String::new(),
                        kind: PdfIndexPageReceiptKind::PendingOcr,
                        extractor: format!("pdfium-{PDFIUM_BUILD}:no-native-text"),
                    }
                }
            };
            ensure!(
                receipt.text.len() <= MAX_PAGE_TEXT,
                "OCR/native page text exceeds durable page limit"
            );
            let cost = receipt
                .text
                .len()
                .checked_add(receipt.extractor.len())
                .and_then(|n| n.checked_add(128))
                .context("PDF receipt budget overflow")?;
            if bytes.saturating_add(cost) > max_text_bytes {
                break;
            }
            bytes += cost;
            pages.push(receipt);
            progress(page, source.page_count)?;
        }
        ensure!(
            !pages.is_empty(),
            "PDF index budget cannot hold next whole receipt; increase bounded step"
        );
        cancelled(cancel)?;
        ensure!(
            check_source(&stamp.path, &source.sha256, source.bytes, cancel)? == stamp,
            "PDF source changed during extraction"
        );
        ensure!(
            self.index_runtime_identity_with_cancel(cancel)? == source.reader,
            "PDFium runtime changed during extraction"
        );
        if let (Some((engine, options)), Some(before)) = (ocr, ocr_evidence.as_ref()) {
            let after = engine.index_evidence_with_cancel(options, cancel)?;
            ensure!(
                after.identity == before.identity && after.tessdata_dir == before.tessdata_dir,
                "Tesseract executable or language data changed during extraction"
            );
        }
        let next_page = pages
            .last()
            .and_then(|r| r.page.checked_add(1))
            .filter(|p| *p <= source.page_count);
        Ok(PdfIndexBatch {
            source: source.clone(),
            pages,
            ocr_engine_identity: ocr_evidence.map(|e| e.identity),
            next_page,
            warning,
        })
    }
}
