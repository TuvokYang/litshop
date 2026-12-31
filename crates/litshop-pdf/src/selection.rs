//! Page-native glyph-based selections. The PDF text layer defines logical
//! character order; selection geometry is independent of zoom and DPI.
//! A region spanning multiple lines is represented by constituent rectangles,
//! never by a single enclosing highlight that paints unrelated text.
use super::*;
const MAX_MARKS: usize = 10_000;
const MAX_SELECTION_TEXT: usize = 64 * 1024;

pub(crate) fn union_rects(rects: &[Rect]) -> Result<Rect> {
    ensure!(
        !rects.is_empty() && rects.len() <= MAX_MARKS,
        "invalid selection rectangle count"
    );
    let mut result = rects[0];
    for r in rects {
        validate_rect(*r)?;
        result[0] = result[0].min(r[0]);
        result[1] = result[1].min(r[1]);
        result[2] = result[2].max(r[2]);
        result[3] = result[3].max(r[3]);
    }
    Ok(result)
}
impl PdfAnchor {
    pub fn from_rects(page: u32, rects: Vec<Rect>, quote: Option<String>) -> Result<Self> {
        let rect = union_rects(&rects)?;
        let anchor = Self {
            page,
            rect,
            rects,
            quote,
            prefix: None,
            suffix: None,
        };
        anchor.validate_geometry()?;
        Ok(anchor)
    }
    /// The single enclosing rectangle remains useful for scroll/focus; only
    /// these constituent rectangles should be painted or exported.
    pub fn effective_rects(&self) -> &[Rect] {
        if self.rects.is_empty() {
            std::slice::from_ref(&self.rect)
        } else {
            &self.rects
        }
    }
    pub fn validate_geometry(&self) -> Result<()> {
        ensure!(self.page > 0, "invalid PDF page");
        validate_rect(self.rect)?;
        let bounds = union_rects(self.effective_rects())?;
        let eps = 0.000_02;
        ensure!(
            bounds[0] >= self.rect[0] - eps
                && bounds[1] >= self.rect[1] - eps
                && bounds[2] <= self.rect[2] + eps
                && bounds[3] <= self.rect[3] + eps,
            "constituent selection outside bounding rectangle"
        );
        Ok(())
    }
}
fn center(r: Rect) -> [f32; 2] {
    [(r[0] + r[2]) / 2., (r[1] + r[3]) / 2.]
}
fn point_distance(p: [f32; 2], r: Rect, scale: [f32; 2]) -> f32 {
    let dx = (p[0] - p[0].clamp(r[0], r[2])) * scale[0];
    let dy = (p[1] - p[1].clamp(r[1], r[3])) * scale[1];
    dx * dx + dy * dy
}
fn nearest(glyphs: &[TextGlyph], p: [f32; 2], scale: [f32; 2]) -> Option<usize> {
    glyphs
        .iter()
        .enumerate()
        .filter_map(|(i, g)| {
            g.rect
                .filter(|r| validate_rect(*r).is_ok() && !g.character.is_whitespace())
                .map(|r| (i, point_distance(p, r, scale), center(r)))
        })
        .min_by(|(_, a, ac), (_, b, bc)| {
            a.total_cmp(b).then_with(|| {
                let da = ((p[0] - ac[0]) * scale[0]).powi(2) + ((p[1] - ac[1]) * scale[1]).powi(2);
                let db = ((p[0] - bc[0]) * scale[0]).powi(2) + ((p[1] - bc[1]) * scale[1]).powi(2);
                da.total_cmp(&db)
            })
        })
        .map(|(i, _, _)| i)
}
fn overlap(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    (a1.min(b1) - a0.max(b0)).max(0.)
}
fn gap(a0: f32, a1: f32, b0: f32, b1: f32) -> f32 {
    (a0.max(b0) - a1.min(b1)).max(0.)
}
/// Adjacent glyphs within the same horizontal or vertical visual line.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Axis {
    Horizontal,
    Vertical,
}
fn visual_line(a: Rect, b: Rect, scale: [f32; 2], previous_axis: Option<Axis>) -> Option<Axis> {
    let aw = (a[2] - a[0]) * scale[0];
    let ah = (a[3] - a[1]) * scale[1];
    let bw = (b[2] - b[0]) * scale[0];
    let bh = (b[3] - b[1]) * scale[1];
    let horizontal = overlap(a[1], a[3], b[1], b[3]) * scale[1] >= ah.min(bh) * 0.4
        && gap(a[0], a[2], b[0], b[2]) * scale[0] <= ah.max(bh) * 1.25;
    let vertical = overlap(a[0], a[2], b[0], b[2]) * scale[0] >= aw.min(bw) * 0.4
        && gap(a[1], a[3], b[1], b[3]) * scale[1] <= aw.max(bw) * 1.25;
    match previous_axis {
        Some(Axis::Horizontal) => horizontal.then_some(Axis::Horizontal),
        Some(Axis::Vertical) => vertical.then_some(Axis::Vertical),
        None => match (horizontal, vertical) {
            (true, false) => Some(Axis::Horizontal),
            (false, true) => Some(Axis::Vertical),
            (true, true) => {
                let a = center(a);
                let b = center(b);
                if (a[0] - b[0]).abs() * scale[0] >= (a[1] - b[1]).abs() * scale[1] {
                    Some(Axis::Horizontal)
                } else {
                    Some(Axis::Vertical)
                }
            }
            _ => None,
        },
    }
}
fn combine(a: Rect, b: Rect) -> Rect {
    [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[2].max(b[2]),
        a[3].max(b[3]),
    ]
}
fn push_mark(rects: &mut Vec<Rect>, current: &mut Option<Rect>) -> Result<()> {
    if let Some(r) = current.take() {
        ensure!(rects.len() < MAX_MARKS, "too many text selection regions");
        rects.push(r)
    }
    Ok(())
}
fn assemble(
    page: u32,
    glyphs: &[TextGlyph],
    selected: &[bool],
    scale: [f32; 2],
) -> Result<Option<PdfAnchor>> {
    ensure!(
        glyphs.len() == selected.len(),
        "selection glyph flags mismatch"
    );
    let mut rects = Vec::new();
    let mut current = None;
    let mut previous = None;
    let mut axis = None;
    let mut quote = String::new();
    let mut pending = String::new();
    let mut last_index = None;
    let mut first_index = None;
    for (i, g) in glyphs.iter().enumerate() {
        if g.character.is_whitespace() {
            if last_index.is_some() && pending.len() < 4096 {
                pending.push(g.character);
            }
            if matches!(g.character, '\n' | '\r') {
                push_mark(&mut rects, &mut current)?;
                previous = None;
                axis = None;
            }
            continue;
        }
        let r = if selected[i] {
            g.rect.filter(|r| validate_rect(*r).is_ok())
        } else {
            None
        };
        if let Some(r) = r {
            if first_index.is_none() {
                first_index = Some(i);
            }
            if let Some(prev) = previous {
                if let Some(direction) = visual_line(prev, r, scale, axis) {
                    axis = Some(direction);
                    current = Some(current.map_or(r, |c| combine(c, r)));
                } else {
                    push_mark(&mut rects, &mut current)?;
                    current = Some(r);
                    axis = None;
                    if !quote.is_empty() && pending.is_empty() {
                        pending.push('\n');
                    }
                }
            } else {
                current = Some(r);
            }
            if !quote.is_empty() {
                quote.push_str(&pending);
            }
            quote.push(g.character);
            pending.clear();
            ensure!(
                quote.len() <= MAX_SELECTION_TEXT,
                "selection text exceeds limit"
            );
            previous = Some(r);
            last_index = Some(i);
        } else {
            // Non-selected content separates marks and cannot leak through
            // an enclosing rectangle. Missing geometry is conservative too.
            push_mark(&mut rects, &mut current)?;
            previous = None;
            axis = None;
            if last_index.is_some() {
                pending.clear();
                pending.push('\n');
            }
        }
    }
    push_mark(&mut rects, &mut current)?;
    if rects.is_empty() {
        return Ok(None);
    }
    let mut anchor = PdfAnchor::from_rects(page, rects, Some(quote))?;
    if let (Some(first), Some(last)) = (first_index, last_index) {
        anchor.prefix = Some(
            glyphs[first.saturating_sub(60)..first]
                .iter()
                .map(|g| g.character)
                .collect(),
        );
        anchor.suffix = Some(
            glyphs[last + 1..(last + 61).min(glyphs.len())]
                .iter()
                .map(|g| g.character)
                .collect(),
        );
    }
    Ok(Some(anchor))
}
/// One verified page of immutable text geometry per reader worker. A cache hit
/// never uses size/mtime alone: fresh bytes must hash to the original digest.
/// No PDFium/document handles are retained.
#[derive(Default)]
pub struct VerifiedSelectionPage {
    cached: Option<(String, u32, PageInfo, Vec<TextGlyph>)>,
}

pub enum SelectionGeometry {
    Region(Rect),
    Between([f32; 2], [f32; 2]),
}

impl SelectionGeometry {
    fn validate(&self) -> Result<()> {
        match self {
            Self::Region(rect) => validate_rect(*rect),
            Self::Between(start, end) => {
                ensure!(
                    start.iter().chain(end).all(|v| v.is_finite() && (0.0..=1.0).contains(v)),
                    "invalid selection endpoint"
                );
                Ok(())
            }
        }
    }
}

impl VerifiedSelectionPage {
    pub fn select(
        &mut self,
        engine: &PdfEngine,
        path: &Path,
        sha: &str,
        bytes: u64,
        page: u32,
        geometry: SelectionGeometry,
    ) -> Result<PdfAnchor> {
        geometry.validate()?;
        ensure!((1..=MAX_PAGES).contains(&page), "invalid PDF page");
        let before = crate::index_read::check_source(path, sha, bytes, None)?;
        if !self.cached.as_ref().is_some_and(|(key, ordinal, _, _)| key == sha && *ordinal == page) {
            let (info, glyphs) = engine.selection_page(&before.path, page)?;
            ensure!(
                crate::index_read::check_source(path, sha, bytes, None)? == before,
                "PDF source identity changed during selection"
            );
            self.cached = Some((sha.to_owned(), page, info, glyphs));
        }
        // All calculations from this point read immutable verified geometry;
        // no file or native page access can race the prior content check.
        let (_, _, info, glyphs) = self.cached.as_ref().context("verified PDF page missing")?;
        match geometry {
            SelectionGeometry::Region(rect) => select_region(info, glyphs, rect),
            SelectionGeometry::Between(start, end) => select_between(info, glyphs, start, end),
        }
    }
}

impl PdfEngine {
    /// Rectangular selection of glyph centers, with constituent geometry.
    /// If the page has no selectable glyphs, retain the user's exact region
    /// (for scanned images/square annotations), without inventing text.
    pub fn select_text_region(&self, path: &Path, page: u32, rect: Rect) -> Result<PdfAnchor> {
        validate_rect(rect)?;
        let (info, glyphs) = self.selection_page(path, page)?;
        select_region(&info, &glyphs, rect)
    }
    /// Logical reading-order range between nearest native glyph endpoints.
    /// PDF logical order is provided by PDFium and can differ on complex
    /// multi-column/bidirectional pages. No semantic reading-order inference.
    pub fn select_text_between(
        &self,
        path: &Path,
        page: u32,
        start: [f32; 2],
        end: [f32; 2],
    ) -> Result<PdfAnchor> {
        SelectionGeometry::Between(start, end).validate()?;
        let (info, glyphs) = self.selection_page(path, page)?;
        select_between(&info, &glyphs, start, end)
    }
}

fn select_region(info: &PageInfo, glyphs: &[TextGlyph], rect: Rect) -> Result<PdfAnchor> {
    let selected = glyphs
        .iter()
        .map(|g| {
            g.rect.is_some_and(|r| {
                let [x, y] = center(r);
                x >= rect[0] && x <= rect[2] && y >= rect[1] && y <= rect[3]
            })
        })
        .collect::<Vec<_>>();
    Ok(assemble(
        info.page,
        glyphs,
        &selected,
        [info.width_points, info.height_points],
    )?
    .unwrap_or(PdfAnchor::from_rects(info.page, vec![rect], None)?))
}

fn select_between(info: &PageInfo, glyphs: &[TextGlyph], start: [f32; 2], end: [f32; 2]) -> Result<PdfAnchor> {
    let scale = [info.width_points, info.height_points];
    let a = nearest(glyphs, start, scale).context("page has no selectable text")?;
    let b = nearest(glyphs, end, scale).context("page has no selectable text")?;
    let selected = (0..glyphs.len())
        .map(|i| (a.min(b)..=a.max(b)).contains(&i))
        .collect::<Vec<_>>();
    assemble(info.page, glyphs, &selected, scale)?.context("no selectable text regions")
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_lines_and_unselected_gap() {
        let glyphs = vec![
            TextGlyph {
                character: 'A',
                rect: Some([0.1, 0.1, 0.2, 0.2]),
            },
            TextGlyph {
                character: ' ',
                rect: None,
            },
            TextGlyph {
                character: 'B',
                rect: Some([0.22, 0.1, 0.3, 0.2]),
            },
            TextGlyph {
                character: 'X',
                rect: Some([0.35, 0.1, 0.45, 0.2]),
            },
            TextGlyph {
                character: 'C',
                rect: Some([0.5, 0.1, 0.6, 0.2]),
            },
            TextGlyph {
                character: '\n',
                rect: None,
            },
            TextGlyph {
                character: 'D',
                rect: Some([0.1, 0.4, 0.2, 0.5]),
            },
        ];
        let a = assemble(
            1,
            &glyphs,
            &[true, false, true, false, true, false, true],
            [600., 800.],
        )
        .unwrap()
        .unwrap();
        assert_eq!(a.rects.len(), 3);
        assert_eq!(a.quote.as_deref(), Some("A B\nC\nD"));
        assert_eq!(a.rect, [0.1, 0.1, 0.6, 0.5]);
        assert!(!a
            .effective_rects()
            .iter()
            .any(|r| r[0] < 0.35 && r[2] > 0.45));
        let legacy: PdfAnchor = serde_json::from_str(
            r#"{"page":1,"rect":[0.1,0.1,0.3,0.2],"quote":null,"prefix":null,"suffix":null}"#,
        )
        .unwrap();
        assert_eq!(legacy.effective_rects().len(), 1);
        assert!(PdfAnchor::from_rects(1, vec![[0.9, 0.1, 0.2, 0.3]], None).is_err());
    }
}

/// Source-anchor review only. Exact original note/source binding remains
/// unchanged; caller must explicitly choose a target edition/candidate.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AnchorRebaseClass {
    IdenticalBytes,
    UniqueSampledPage,
    QuoteReviewCandidates,
    FullEditionOnly,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AnchorRebaseCandidate {
    pub anchor: PdfAnchor,
    pub reason: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct AnchorRebaseReview {
    pub original_sha256: String,
    pub edited_sha256: String,
    pub class: AnchorRebaseClass,
    pub original_anchor: PdfAnchor,
    pub candidates: Vec<AnchorRebaseCandidate>,
    pub detail: String,
}
impl PdfEngine {
    /// Review possible source navigation in an independently saved edition.
    /// Unchanged unique content pages preserve exact normalized regions even
    /// after page reordering. Changed pages can only yield explicit exact-text
    /// search suggestions; never silently relocate a citation or annotation.
    pub fn review_anchor_rebase(
        &self,
        original: &Path,
        edited: &Path,
        anchor: &PdfAnchor,
    ) -> Result<AnchorRebaseReview> {
        anchor.validate_geometry()?;
        ensure!(
            anchor.page <= self.page_count(original)?,
            "source anchor page out of range"
        );
        let diff = self.classify_external_edit(original, edited)?;
        let mut review = AnchorRebaseReview {
            original_sha256: diff.original_sha256,
            edited_sha256: diff.edited_sha256,
            class: AnchorRebaseClass::FullEditionOnly,
            original_anchor: anchor.clone(),
            candidates: vec![],
            detail: String::new(),
        };
        if diff.class == DiffClass::IdenticalBytes {
            review.class = AnchorRebaseClass::IdenticalBytes;
            review.candidates.push(AnchorRebaseCandidate {
                anchor: anchor.clone(),
                reason: "Both files have identical SHA-256 bytes.".into(),
            });
            review.detail = "Exact original source anchor remains valid.".into();
        } else if let Some(page) = diff
            .page_correspondences
            .iter()
            .find(|p| p.original_page == anchor.page)
        {
            let mut mapped = anchor.clone();
            mapped.page = page.edited_page;
            mapped.validate_geometry()?;
            review.class = AnchorRebaseClass::UniqueSampledPage;
            review.candidates.push(AnchorRebaseCandidate{anchor:mapped,reason:format!("Unique exact sampled base-raster/text/geometry correspondence: original page {} → edited page {}.",page.original_page,page.edited_page)});
            review.detail =
                "Explicit page correspondence review; original source reference remains unchanged."
                    .into();
        } else if let Some(quote) = anchor
            .quote
            .as_ref()
            .filter(|q| !q.trim().is_empty() && q.len() <= 4096)
        {
            // No full-document search on unverified/oversized comparisons.
            if diff.edited_pages.is_some_and(|n| n <= MAX_DIFF_PAGES)
                && diff.class != DiffClass::UnverifiedFallback
            {
                // PDFium search follows native logical text order. Turn
                // CRLF/newline into spaces for multiline extracted excerpts;
                // matching is only a suggestion, never a new source identity.
                let query = quote.split_whitespace().collect::<Vec<_>>().join(" ");
                if !query.is_empty() {
                    if let Ok(hits) = self.search(edited, &query) {
                        // Keep ambiguity explicit. An oversized result is
                        // refused rather than truncating the candidate set.
                        if hits.len() <= 100 {
                            for hit in hits {
                                if hit.rects.is_empty() {
                                    continue;
                                }
                                let candidate =
                                    PdfAnchor::from_rects(hit.page, hit.rects, Some(hit.text))?;
                                review.candidates.push(AnchorRebaseCandidate{anchor:candidate,reason:"Exact text search suggestion; page content/location changed or page identity ambiguous. Review manually.".into()});
                            }
                        }
                    }
                }
            }
            if !review.candidates.is_empty() {
                review.class = AnchorRebaseClass::QuoteReviewCandidates;
                review.detail="Review exact quote suggestions; no citation relocation is automatically accepted.".into();
            }
        }
        if review.candidates.is_empty() {
            review.detail="No unambiguous page or bounded quote evidence. Keep the original reference and exact external edition.".into();
        }
        ensure!(
            sha256_file(original)? == review.original_sha256
                && sha256_file(edited)? == review.edited_sha256,
            "PDF changed during source-anchor review"
        );
        Ok(review)
    }
}
