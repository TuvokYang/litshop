//! Fresh exact-source bounded viewport rendering for native continuous reader.
//! No path/stat-only raster cache is consulted. All native work happens in one
//! PDFium document per call; no full-document bitmap and no source mutations.
use super::*;
use crate::ocr::OcrCancellation;
use std::collections::BTreeSet;

pub const VIEWPORT_MAX_PAGES: usize = 8;
pub const VIEWPORT_MAX_BYTES: usize = 64 * 1024 * 1024;
pub const GEOMETRY_MAX_PAGES: u32 = 512;
const MAX_LABEL_BYTES: usize = 4096;
const MAX_TEXT_WARN_BYTES: usize = 4096;

/// Alias of the existing cooperative cancellation token. Cancellation
/// checks during complete SHA reads and between native page operations.
/// One native PDFium render cannot be interrupted mid-call.
pub type ViewportCancellation = OcrCancellation;
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ViewportSource {
    pub sha256: String,
    pub bytes: u64,
    pub page_count: u32,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ViewportGeometryRange {
    pub source: ViewportSource,
    pub pages: Vec<PageInfo>,
    /// Next 1-based geometry ordinal, or None at exact document end.
    pub next_page: Option<u32>,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct ViewportPageRequest {
    pub page: u32,
    /// Requested native bitmap width, not GPUI logical viewport pixels.
    pub width: u32,
    /// Original PDF embedded annotations/form appearance only. Application
    /// sidecars must be rendered separately using normalized page geometry.
    pub embedded_annotations: bool,
    /// At most one active page per batch. Thumbnail requests should be false.
    pub include_text: bool,
}
#[derive(Debug, Clone)]
pub struct ViewportPage {
    pub request: ViewportPageRequest,
    pub geometry: PageInfo,
    pub raster: Arc<RenderedPage>,
    /// None when not requested or extraction failed; never silently conflate
    /// a text permission/error with a successfully extracted empty page.
    pub text: Option<String>,
    pub text_warning: Option<String>,
}
#[derive(Debug, Clone)]
pub struct ViewportBatch {
    pub source: ViewportSource,
    /// Caller order retained exactly. Never clamp a stale page request or
    /// substitute a different ordinal.
    pub pages: Vec<ViewportPage>,
    pub rgba_bytes: usize,
    pub text_bytes: usize,
}
fn check_cancel(cancel: Option<&ViewportCancellation>) -> Result<()> {
    ensure!(
        !cancel.is_some_and(OcrCancellation::is_cancelled),
        "PDF viewport cancelled"
    );
    Ok(())
}
fn verify(
    path: &Path,
    sha: &str,
    bytes: u64,
    cancel: Option<&ViewportCancellation>,
) -> Result<FileStamp> {
    check_cancel(cancel)?;
    crate::index_read::check_source(path, sha, bytes, cancel)
}
fn ensure_source(source: &ViewportSource) -> Result<()> {
    ensure!(
        (1..=MAX_PAGES).contains(&source.page_count),
        "invalid exact viewport page count"
    );
    Ok(())
}
fn bounded_page_info(ordinal: u32, p: &PdfPage<'_>) -> Result<PageInfo> {
    let info = page_info(ordinal, p)?;
    ensure!(
        info.label
            .as_ref()
            .is_none_or(|s| s.len() <= MAX_LABEL_BYTES),
        "PDF page label exceeds bounded geometry"
    );
    Ok(info)
}
fn finish(
    path: &Path,
    stamp: &FileStamp,
    source: &ViewportSource,
    cancel: Option<&ViewportCancellation>,
) -> Result<()> {
    let after = verify(path, &source.sha256, source.bytes, cancel)?;
    ensure!(
        after == *stamp,
        "PDF source identity changed during viewport read"
    );
    check_cancel(cancel)
}
fn validate_requests(
    source: &ViewportSource,
    requests: &[ViewportPageRequest],
    max_bytes: usize,
) -> Result<()> {
    ensure_source(source)?;
    ensure!(
        !requests.is_empty() && requests.len() <= VIEWPORT_MAX_PAGES,
        "viewport request count must be 1–8 pages"
    );
    ensure!(
        (1..=VIEWPORT_MAX_BYTES).contains(&max_bytes),
        "invalid viewport byte budget"
    );
    let mut pages = BTreeSet::new();
    let mut text = 0;
    for r in requests {
        ensure!(
            (1..=source.page_count).contains(&r.page) && pages.insert(r.page),
            "duplicate or invalid exact PDF page"
        );
        ensure!(
            (1..=MAX_DIMENSION).contains(&r.width),
            "invalid viewport raster width"
        );
        text += usize::from(r.include_text);
    }
    ensure!(text <= 1, "at most one active text page per viewport batch");
    Ok(())
}
// Helper executes only inside an operation's already verified document and
// returns no data until the caller completes its post-read SHA/stamp check.
fn render_document_batch(
    doc:&PdfDocument<'_>,
    source:&ViewportSource,
    requests:&[ViewportPageRequest],
    max_bytes:usize,
    cancel:Option<&ViewportCancellation>,
    progress:&mut impl FnMut(usize,usize)->Result<()>,
)->Result<ViewportBatch>{
    validate_requests(source,requests,max_bytes)?;
            let mut prepared = Vec::with_capacity(requests.len());
            let reserve_text = if requests.iter().any(|r| r.include_text) {
                MAX_PAGE_TEXT * 3 + MAX_TEXT_WARN_BYTES
            } else {
                0
            };
            let mut retained = reserve_text;
            for r in requests {
                check_cancel(cancel)?;
                let p = get_page(doc, r.page)?;
                let geometry = bounded_page_info(r.page, &p)?;
                let (w, h) = dimensions(&p, r.width)?;
                let image_bytes = usize::try_from(w as u64 * h as u64 * 4)?;
                // PDFium-render 0.9.8 makes a raw BGRA copy, then
                // converts to a separate RGBA Vec while native bitmap lives. Never schedule an oversized prefix.
                let peak = retained
                    .checked_add(
                        image_bytes
                            .checked_mul(3)
                            .context("viewport bitmap overflow")?,
                    )
                    .context("viewport aggregate overflow")?;
                ensure!(
                    peak <= max_bytes,
                    "viewport aggregate exceeds byte budget; reduce zoom or visible page count"
                );
                retained = retained
                    .checked_add(image_bytes)
                    .context("viewport aggregate overflow")?;
                prepared.push((geometry, w, h, image_bytes));
            }
            check_cancel(cancel)?;
            progress(0, requests.len())?;
            let mut pages = Vec::with_capacity(requests.len());
            let mut rgba_bytes = 0usize;
            let mut text_bytes = 0usize;
            for (i, (r, (geometry, w, h, image_bytes))) in requests.iter().zip(prepared).enumerate()
            {
                check_cancel(cancel)?;
                let page = get_page(doc, r.page)?;
                let image = render(&page, r.width, r.embedded_annotations)?;
                ensure!(
                    image.width == w && image.height == h && image.rgba.len() == image_bytes,
                    "PDFium raster differs from preflight dimensions"
                );
                rgba_bytes = rgba_bytes
                    .checked_add(image.rgba.len())
                    .context("viewport aggregate overflow")?;
                let (text, text_warning) = if r.include_text {
                    match (|| -> Result<String> {
                        ensure!(
                            doc.permissions().can_extract_text_and_graphics()?,
                            "PDF does not permit text extraction"
                        );
                        page_text(&page)
                    })() {
                        Ok(s) => {
                            text_bytes = text_bytes
                                .checked_add(s.len())
                                .context("viewport text overflow")?;
                            (Some(s), None)
                        }
                        Err(e) => {
                            let diagnostic = format!("{e:#}");
                            let end = diagnostic
                                .char_indices()
                                .take_while(|(p, _)| *p + 4 <= MAX_TEXT_WARN_BYTES)
                                .last()
                                .map_or(0, |(p, c)| p + c.len_utf8());
                            (None, Some(diagnostic[..end].to_owned()))
                        }
                    }
                } else {
                    (None, None)
                };
                ensure!(
                    rgba_bytes.saturating_add(text_bytes) <= max_bytes,
                    "viewport returned bytes exceed budget"
                );
                pages.push(ViewportPage {
                    request: *r,
                    geometry,
                    raster: Arc::new(image),
                    text,
                    text_warning,
                });
                check_cancel(cancel)?;
                progress(i + 1, requests.len())?;
            }
            Ok(ViewportBatch {
                source: source.clone(),
                pages,
                rgba_bytes,
                text_bytes,
            })
}

impl PdfEngine {
    /// Establish exact source identity and actual page count for a new reader
    /// tab. Does not rely on a caller's path-only cached page count.
    pub fn inspect_viewport_source(
        &self,
        path: &Path,
        expected_sha256: &str,
        expected_bytes: u64,
        cancel: Option<&ViewportCancellation>,
    ) -> Result<ViewportSource> {
        let stamp = verify(path, expected_sha256, expected_bytes, cancel)?;
        let page_count = self.with_document(&stamp.path, |doc| {
            check_cancel(cancel)?;
            let n = u32::try_from(doc.pages().len())?;
            ensure!(
                (1..=MAX_PAGES).contains(&n),
                "unsupported PDF viewport page count"
            );
            Ok(n)
        })?;
        let source = ViewportSource {
            sha256: expected_sha256.into(),
            bytes: expected_bytes,
            page_count,
        };
        finish(path, &stamp, &source, cancel)?;
        Ok(source)
    }
    /// Read a bounded sequential geometry range from one freshly verified
    /// PDFium document. Suitable for variable-height virtualized scroll;
    /// repeated calls continue at next_page with identical source identity.
    pub fn viewport_geometry_range(
        &self,
        path: &Path,
        source: &ViewportSource,
        start_page: u32,
        max_pages: u32,
        cancel: Option<&ViewportCancellation>,
    ) -> Result<ViewportGeometryRange> {
        ensure_source(source)?;
        ensure!(
            (1..=source.page_count).contains(&start_page)
                && (1..=GEOMETRY_MAX_PAGES).contains(&max_pages),
            "invalid PDF geometry range"
        );
        let stamp = verify(path, &source.sha256, source.bytes, cancel)?;
        let stop = start_page
            .saturating_add(max_pages - 1)
            .min(source.page_count);
        let pages = self.with_document(&stamp.path, |doc| {
            ensure!(
                u32::try_from(doc.pages().len())? == source.page_count,
                "exact viewport page count changed"
            );
            let mut pages = Vec::with_capacity((stop - start_page + 1) as usize);
            for n in start_page..=stop {
                check_cancel(cancel)?;
                pages.push(bounded_page_info(n, &get_page(doc, n)?)?);
            }
            Ok(pages)
        })?;
        finish(path, &stamp, source, cancel)?;
        Ok(ViewportGeometryRange {
            source: source.clone(),
            pages,
            next_page: (stop < source.page_count).then_some(stop + 1),
        })
    }
    /// Fresh one-document viewport batch, all-or-error. The byte budget
    /// accounts for retained RGBA/text plus simultaneous native BGRA, copied BGRA and
    /// converted RGBA of the current page; the PDFium engine's own internal
    /// allocations are not a process RSS guarantee. No shared raster cache
    /// is used, even if size/mtime matches a previous file. Per-page native
    /// dimensions and total request budget are preflighted before rasterizing.
    pub fn render_viewport_batch(
        &self,
        path: &Path,
        source: &ViewportSource,
        requests: &[ViewportPageRequest],
        max_bytes: usize,
        cancel: Option<&ViewportCancellation>,
        mut progress: impl FnMut(usize, usize) -> Result<()>,
    ) -> Result<ViewportBatch> {
        validate_requests(source, requests, max_bytes)?;
        let stamp = verify(path, &source.sha256, source.bytes, cancel)?;
        let batch = self.with_document(&stamp.path, |doc| {
            ensure!(
                u32::try_from(doc.pages().len())? == source.page_count,
                "exact viewport page count changed"
            );
            render_document_batch(doc,source,requests,max_bytes,cancel,&mut progress)
        })?;
        finish(path, &stamp, source, cancel)?;
        Ok(batch)
    }

    /// Native reading operation: derive actual page count, check the previous
    /// exact identity (if supplied), and render the focused pages before any
    /// off-screen geometry scan. The complete file is verified before AND
    /// after this single PDFium document session; no cached digest or stat-only
    /// shortcut. Unseen page dimensions are resolved as they enter viewport.
    pub fn render_reader_viewport(
        &self,
        path:&Path,
        expected_sha256:&str,
        expected_bytes:u64,
        prior:Option<&ViewportSource>,
        page:u32,
        width:u32,
        thumbnails:bool,
        probe:bool,
        cancel:Option<&ViewportCancellation>,
    )->Result<(u32,ViewportBatch)>{
        let stamp=verify(path,expected_sha256,expected_bytes,cancel)?;
        let (focus,batch)=self.with_document(&stamp.path,|doc|{
            let source=ViewportSource{sha256:expected_sha256.into(),bytes:expected_bytes,page_count:u32::try_from(doc.pages().len())?};
            ensure_source(&source)?;
            ensure!(prior.is_none_or(|p|p==&source),"PDF viewport identity changed");
            let focus=page.clamp(1,source.page_count);
            let mut requests=Vec::new();
            if thumbnails{
                for p in focus..=focus.saturating_add(5).min(source.page_count){
                    requests.push(ViewportPageRequest{page:p,width:150,embedded_annotations:true,include_text:false});
                }
            }else if probe{
                requests.push(ViewportPageRequest{page:focus,width:64,embedded_annotations:true,include_text:false});
            }else{
                let geometry=bounded_page_info(focus,&get_page(doc,focus)?)?;
                let ratio=(geometry.height_points/geometry.width_points).max(0.01);
                let cap=((38.*1024.*1024./(12.*ratio)).sqrt().floor() as u32).max(64);
                let width=width.min(cap).clamp(64,4096);
                requests.push(ViewportPageRequest{page:focus,width,embedded_annotations:true,include_text:true});
                // One adjacent page may be prefetched on the same proof.
                if prior.is_some()&&focus<source.page_count{
                    // The first screen is independent of the rest of the
                    // document. On later scrolls an unreadable neighbor must
                    // not prevent the valid focused page from being rendered.
                    if let Ok(next)=get_page(doc,focus+1).and_then(|p|bounded_page_info(focus+1,&p)){
                        let a=width as f64*width as f64*ratio as f64*4.;
                        let b=width as f64*width as f64*(next.height_points/next.width_points) as f64*4.;
                        if a+3.*b<36.*1024.*1024.{
                            requests.push(ViewportPageRequest{page:focus+1,width,embedded_annotations:true,include_text:false});
                        }
                    }
                }
            }
            let mut attempts=0;
            let batch=loop{
                match render_document_batch(doc,&source,&requests,VIEWPORT_MAX_BYTES,cancel,&mut |_,_|Ok(())){
                    Ok(batch)=>break batch,
                    Err(e) if !thumbnails&&!probe&&attempts<4&&format!("{e:#}").contains("viewport aggregate exceeds byte budget")=>{
                        attempts+=1;
                        requests.truncate(1);
                        requests[0].width=(requests[0].width*3/4).max(64);
                    }
                    Err(e)=>return Err(e),
                }
            };
            Ok((focus,batch))
        })?;
        finish(path,&stamp,&batch.source,cancel)?;
        Ok((focus,batch))
    }

}
