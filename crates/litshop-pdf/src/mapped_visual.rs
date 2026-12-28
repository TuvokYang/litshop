//! Review-only raster sidecars for unique pages in independently saved editions.
use super::*;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MappedVisualReview {
    pub original_sha256: String,
    pub edited_sha256: String,
    pub original_page: u32,
    pub edited_page: Option<u32>,
    /// Exact requested-resolution base raster equality, not semantic identity.
    pub base_raster_matched: bool,
    pub result: VisualDeltaResult,
    pub keep_full_display: bool,
}

impl PdfEngine {
    /// Resolve a page using unique sampled unchanged-body correspondence.
    /// At requested resolution, verify both *unannotated* rasters match before
    /// generating the composite patch. Unknown custom annotation appearances
    /// can be preserved visually but are never asserted to be semantic edits.
    /// The edited full PDF remains authoritative; the sparse patch is only
    /// a display approximation at this resolution. No original is written.
    pub fn review_mapped_visual_delta(
        &self,
        original: &Path,
        edited: &Path,
        original_page: u32,
        width: u32,
    ) -> Result<MappedVisualReview> {
        ensure!(
            original_page > 0 && original_page <= MAX_PAGES,
            "invalid original page"
        );
        ensure!(width > 0 && width <= MAX_DIMENSION, "invalid raster width");
        let original_stamp = FileStamp::read(original)?;
        let edited_stamp = FileStamp::read(edited)?;
        let report = self.classify_external_edit(original, edited)?;
        if let Some(n) = report.original_pages {
            ensure!(original_page <= n, "original page out of range");
        }
        let mapped = if report.class == DiffClass::IdenticalBytes {
            ensure!(
                original_page <= self.page_count(original)?,
                "original page out of range"
            );
            Some(original_page)
        } else {
            report
                .page_correspondences
                .iter()
                .find(|p| p.original_page == original_page)
                .map(|p| p.edited_page)
        };
        let mut review = MappedVisualReview {
            original_sha256: report.original_sha256,
            edited_sha256: report.edited_sha256,
            original_page,
            edited_page: mapped,
            base_raster_matched: false,
            result: VisualDeltaResult::FullDisplayFallback {
                reason: "No unique unchanged sampled-content page correspondence; review full external PDF.".into()
            },
            keep_full_display: report.keep_full_display,
        };
        if let Some(edited_page) = mapped {
            // Use fresh uncached renders within the same runtime lock. No
            // stale cache entry can establish an identity for this operation.
            let guard = RUNTIME
                .lock()
                .map_err(|_| anyhow!("PDF runtime lock poisoned"))?;
            let native = guard.as_ref().context("PDFium not initialized")?;
            let original_doc = native
                .engine
                .load_pdf_from_file(&original_stamp.path, None)?;
            let edited_doc = native.engine.load_pdf_from_file(&edited_stamp.path, None)?;
            let a = get_page(&original_doc, original_page)?;
            let b = get_page(&edited_doc, edited_page)?;
            let a_info = page_info(original_page, &a)?;
            let b_info = page_info(edited_page, &b)?;
            let geometry_same = a_info.width_points.to_bits() == b_info.width_points.to_bits()
                && a_info.height_points.to_bits() == b_info.height_points.to_bits()
                && a_info.rotation_degrees == b_info.rotation_degrees;
            // Avoid retaining four rasters at once when high-resolution
            // rendering: body comparison is complete before composites.
            let body_same = if geometry_same {
                let digest = raster_hash(&render(&a, width, false)?);
                digest == raster_hash(&render(&b, width, false)?)
            } else {
                false
            };
            review.base_raster_matched = body_same;
            if body_same {
                review.result = compare_page_rasters(
                    original_page,
                    &render(&a, width, true)?,
                    &render(&b, width, true)?,
                )?;
                if let VisualDeltaResult::Patch { delta } = &mut review.result {
                    delta.base_pdf_sha256 = Some(review.original_sha256.clone());
                    delta.target_pdf_sha256 = Some(review.edited_sha256.clone());
                }
            } else {
                review.result = VisualDeltaResult::FullDisplayFallback {
                    reason: "Unannotated page raster or geometry differs at requested resolution; use complete edited edition.".into()
                };
            }
        }
        ensure!(
            FileStamp::read(original)? == original_stamp
                && FileStamp::read(edited)? == edited_stamp
                && sha256_file(&original_stamp.path)? == review.original_sha256
                && sha256_file(&edited_stamp.path)? == review.edited_sha256,
            "PDF identity changed during mapped visual review"
        );
        Ok(review)
    }

    /// Reconstruct the raster patch and verify exact edited-file identity
    /// before returning it to a caller reviewing that file. Full saved
    /// edition must still be retained beside the sidecar.
    pub fn render_reviewed_visual_delta(
        &self,
        original: &Path,
        edited: &Path,
        review: &MappedVisualReview,
    ) -> Result<RenderedPage> {
        ensure!(
            review.base_raster_matched && review.edited_page.is_some(),
            "no verified mapped raster"
        );
        let VisualDeltaResult::Patch { delta } = &review.result else {
            anyhow::bail!("review requires full external display")
        };
        ensure!(
            delta.page == review.original_page
                && delta.base_pdf_sha256.as_deref() == Some(review.original_sha256.as_str())
                && delta.target_pdf_sha256.as_deref() == Some(review.edited_sha256.as_str()),
            "mapped visual identity mismatch"
        );
        let stamp = FileStamp::read(edited)?;
        ensure!(
            sha256_file(&stamp.path)? == review.edited_sha256,
            "edited PDF hash mismatch"
        );
        // Verify the claimed edited ordinal, not just the two file hashes.
        // This catches tampered external review metadata.
        let target =
            self.render_page_shared(&stamp.path, review.edited_page.unwrap(), delta.width, true)?;
        ensure!(
            raster_hash(&target) == delta.target_raster_sha256,
            "mapped edited ordinal/raster mismatch"
        );
        let output = self.render_visual_delta(original, delta)?;
        ensure!(
            FileStamp::read(edited)? == stamp && sha256_file(&stamp.path)? == review.edited_sha256,
            "edited PDF changed during review"
        );
        Ok(output)
    }
}

/// Independently selected page pair, including pages whose body changed.
/// This is an explicit user's visual comparison, never an inferred semantic
/// correspondence or an instruction to modify the original document.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ManualVisualReview {
    pub original_sha256: String,
    pub edited_sha256: String,
    pub original_page: u32,
    pub edited_page: u32,
    pub result: VisualDeltaResult,
    pub keep_full_display: bool,
}
impl PdfEngine {
    /// Compare an explicitly selected page pair even if the document was
    /// inserted/reordered or body text changed. Exact page dimensions and
    /// intrinsic rotation must agree. A sparse patch is a fixed-resolution
    /// display artifact, not editable semantic content or safe redaction.
    pub fn review_manual_visual_delta(
        &self,
        original: &Path,
        edited: &Path,
        original_page: u32,
        edited_page: u32,
        width: u32,
    ) -> Result<ManualVisualReview> {
        ensure!(
            original_page > 0
                && edited_page > 0
                && original_page <= MAX_PAGES
                && edited_page <= MAX_PAGES,
            "invalid page pair"
        );
        ensure!(width > 0 && width <= MAX_DIMENSION, "invalid raster width");
        let a_stamp = FileStamp::read(original)?;
        let b_stamp = FileStamp::read(edited)?;
        let original_sha256 = sha256_file(&a_stamp.path)?;
        let edited_sha256 = sha256_file(&b_stamp.path)?;
        let mut result = {
            let guard = RUNTIME
                .lock()
                .map_err(|_| anyhow!("PDF runtime lock poisoned"))?;
            let native = guard.as_ref().context("PDFium not initialized")?;
            let a_doc = native.engine.load_pdf_from_file(&a_stamp.path, None)?;
            let b_doc = native.engine.load_pdf_from_file(&b_stamp.path, None)?;
            ensure!(
                a_doc.pages().len() >= 0
                    && b_doc.pages().len() >= 0
                    && a_doc.pages().len() as u32 <= MAX_PAGES
                    && b_doc.pages().len() as u32 <= MAX_PAGES,
                "unsupported PDF page count"
            );
            let a = get_page(&a_doc, original_page)?;
            let b = get_page(&b_doc, edited_page)?;
            let x = page_info(original_page, &a)?;
            let y = page_info(edited_page, &b)?;
            if x.width_points.to_bits() != y.width_points.to_bits()
                || x.height_points.to_bits() != y.height_points.to_bits()
                || x.rotation_degrees != y.rotation_degrees
            {
                VisualDeltaResult::FullDisplayFallback{reason:"Selected page dimensions or intrinsic rotation differ; retain complete edited PDF.".into()}
            } else {
                compare_page_rasters(
                    original_page,
                    &render(&a, width, true)?,
                    &render(&b, width, true)?,
                )?
            }
        };
        ensure!(
            FileStamp::read(original)? == a_stamp
                && FileStamp::read(edited)? == b_stamp
                && sha256_file(&a_stamp.path)? == original_sha256
                && sha256_file(&b_stamp.path)? == edited_sha256,
            "PDF identity changed during manual visual review"
        );
        if let VisualDeltaResult::Patch { delta } = &mut result {
            delta.base_pdf_sha256 = Some(original_sha256.clone());
            delta.target_pdf_sha256 = Some(edited_sha256.clone());
        }
        let keep_full_display = original_sha256 != edited_sha256;
        Ok(ManualVisualReview {
            original_sha256,
            edited_sha256,
            original_page,
            edited_page,
            result,
            keep_full_display,
        })
    }
    /// Verify exact originals, edited edition and selected target page raster
    /// before returning an independently reconstructed visual composite.
    pub fn render_manual_visual_delta(
        &self,
        original: &Path,
        edited: &Path,
        review: &ManualVisualReview,
    ) -> Result<RenderedPage> {
        let VisualDeltaResult::Patch { delta } = &review.result else {
            anyhow::bail!("manual review requires complete external display")
        };
        ensure!(
            review.edited_page > 0
                && delta.page == review.original_page
                && review.keep_full_display == (review.original_sha256 != review.edited_sha256)
                && delta.base_pdf_sha256.as_deref() == Some(review.original_sha256.as_str())
                && delta.target_pdf_sha256.as_deref() == Some(review.edited_sha256.as_str()),
            "manual visual identity mismatch"
        );
        let stamp = FileStamp::read(edited)?;
        ensure!(
            sha256_file(&stamp.path)? == review.edited_sha256,
            "edited PDF hash mismatch"
        );
        let target = self.render_page_shared(&stamp.path, review.edited_page, delta.width, true)?;
        ensure!(
            raster_hash(&target) == delta.target_raster_sha256,
            "selected edited ordinal/raster mismatch"
        );
        let out = self.render_visual_delta(original, delta)?;
        ensure!(
            FileStamp::read(edited)? == stamp && sha256_file(&stamp.path)? == review.edited_sha256,
            "edited PDF changed during manual visual rendering"
        );
        Ok(out)
    }
}
