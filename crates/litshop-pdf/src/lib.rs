//! Native PDFium reader. Original bytes are opened read-only. Page rendering
//! and text geometry use PDFium; sidecar annotation export publishes only a
//! new separate file. This is not a PDF sanitization/security sandbox.
use anyhow::{anyhow, ensure, Context, Result};
use pdfium_render::prelude::*;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    fs::{self, File},
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::SystemTime,
};

mod annotation_metadata;
mod stored_annotation_export;
pub use stored_annotation_export::project_stored_annotation;
mod index_read;
mod reader_document;
pub use reader_document::{ReaderPdfTextPage,MAX_READER_PDF_MEMORY_BYTES,MAX_READER_PDF_CONTEXT_TEXT_BYTES,MAX_READER_PDF_CONTEXT_PAGES};
mod mapped_visual;
pub mod viewport;
pub mod outline;
pub use outline::{PdfOutline, OutlineEntry, OutlineDestination, OutlineLimits, OutlineIssue, OutlineView, OutlineInertReason};
pub use viewport::{ViewportSource, ViewportGeometryRange, ViewportPageRequest, ViewportPage, ViewportBatch, ViewportCancellation};
pub use index_read::{PdfIndexBatch, PdfIndexPageReceipt, PdfIndexPageReceiptKind, PdfIndexSource};
pub use mapped_visual::{ManualVisualReview, MappedVisualReview};
mod note_table_edit;
pub mod notes;
pub use note_table_edit::TableEdit;
pub mod ocr;
/// Pure offline publication reader, also used directly by core indexing.
pub use litshop_publication as publication;
mod selection;
pub use annotation_metadata::AnnotationAppearance;
pub use selection::{AnchorRebaseCandidate, AnchorRebaseClass, AnchorRebaseReview, SelectionGeometry, VerifiedSelectionPage};

pub const PDFIUM_BUILD: &str = "8179";
const MAX_PAGES: u32 = 100_000;
const MAX_DIMENSION: u32 = 8192;
const MAX_RENDER_PIXELS: u64 = 24_000_000;
const MAX_PAGE_TEXT: usize = 8 * 1024 * 1024;
const MAX_DOCUMENT_TEXT: usize = 256 * 1024 * 1024;
const MAX_GLYPHS: usize = 250_000;
const MAX_SEARCH_HITS: usize = 20_000;
const MAX_DIFF_PAGES: u32 = 1000;
const DEFAULT_CACHE_BYTES: usize = 64 * 1024 * 1024;

pub type Rect = [f32; 4];

/// Bounded import geometry work. One native document and one page transform
/// per distinct page within each call, with an independent result per input.
pub const PDF_POINT_ANCHOR_BATCH_ITEMS:usize=16;
pub const PDF_POINT_ANCHOR_BATCH_RECTS:usize=20_000;
pub struct PdfPointAnchorRequest {
    pub page:u32,
    pub rects:Vec<Rect>,
    pub quote:Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageInfo {
    pub page: u32,
    pub width_points: f32,
    pub height_points: f32,
    pub rotation_degrees: u16,
    pub label: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ExtractedPage {
    pub page: u32,
    pub text: String,
    pub extractor: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TextGlyph {
    pub character: char,
    /// Normalized visible page [x0,y0,x1,y1] with top-left origin. None for
    /// glyphs whose geometry is unavailable, e.g. generated line breaks.
    pub rect: Option<Rect>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SearchHit {
    pub page: u32,
    pub text: String,
    pub rects: Vec<Rect>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PdfAnchor {
    /// 1-based page index.
    pub page: u32,
    /// Normalized visible page rectangle, top-left origin.
    pub rect: Rect,
    /// Optional precise constituent rectangles. Legacy single-region anchors
    /// deserialize with an empty list and use rect as their single region.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rects: Vec<Rect>,
    pub quote: Option<String>,
    pub prefix: Option<String>,
    pub suffix: Option<String>,
}

#[derive(Debug, Clone)]
pub struct RenderedPage {
    pub width: u32,
    pub height: u32,
    /// Row-major RGBA, four bytes per pixel.
    pub rgba: Vec<u8>,
}

impl RenderedPage {
    /// Save a complete new PNG atomically in its destination directory,
    /// never overwrite an existing path. A failed encode leaves no partial
    /// published image; file bytes are synced before no-clobber publication.
    pub fn write_png(&self, path: &Path) -> Result<()> {
        validate_raster(self)?;
        let parent = path
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()?;
        let target = parent.join(path.file_name().context("invalid PNG destination")?);
        ensure!(!target.exists(), "PNG output already exists");
        let mut staged = tempfile::Builder::new()
            .prefix(".lit-png-")
            .suffix(".tmp")
            .tempfile_in(&parent)?;
        {
            let mut encoder = png::Encoder::new(staged.as_file_mut(), self.width, self.height);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header()?;
            writer.write_image_data(&self.rgba)?;
            writer.finish()?;
        }
        staged.as_file().sync_all()?;
        staged
            .persist_noclobber(&target)
            .context("publish PNG without overwriting")?;
        #[cfg(unix)]
        {
            let _ = File::open(&parent).and_then(|f| f.sync_all());
        }
        Ok(())
    }
}

/// Independent region snapshot from an exact PDF identity. The normalized
/// anchor denotes the user's selected region; pixel_rect records its
/// enclosing pixel bounds at this raster resolution. No text is invented.
#[derive(Debug, Clone)]
pub struct PdfRegionCapture {
    pub source_sha256: String,
    pub anchor: PdfAnchor,
    pub page_width: u32,
    pub page_height: u32,
    /// [x,y,width,height], top-left pixel origin in the full page raster.
    pub pixel_rect: [u32; 4],
    pub embedded_annotations: bool,
    pub image: RenderedPage,
}

struct Runtime {
    engine: Pdfium,
    source: Option<PathBuf>,
    source_sha256: Option<String>,
}
/// PDFium is a process-wide native library. Serialize ALL use within this
/// crate and keep a single binding alive. Never switch ABI at runtime.
static RUNTIME: Mutex<Option<Runtime>> = Mutex::new(None);

#[derive(Debug, Clone, PartialEq, Eq)]
struct FileStamp {
    path: PathBuf,
    size: u64,
    modified: SystemTime,
}
impl FileStamp {
    fn read(path: &Path) -> Result<Self> {
        let path = path.canonicalize()?;
        let meta = fs::metadata(&path)?;
        ensure!(meta.is_file(), "PDF input is not a regular file");
        Ok(Self {
            path,
            size: meta.len(),
            modified: meta.modified()?,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct CacheKey {
    file: FileStamp,
    page: u32,
    width: u32,
    embedded_annotations: bool,
}

#[derive(Debug, Default, Clone, Copy, Serialize, Deserialize, Eq, PartialEq)]
pub struct CacheStats {
    pub hits: u64,
    pub misses: u64,
    pub entries: usize,
    pub resident_bytes: usize,
    pub max_bytes: usize,
}

struct RenderCache {
    items: VecDeque<(CacheKey, Arc<RenderedPage>)>,
    resident_bytes: usize,
    max_bytes: usize,
    hits: u64,
    misses: u64,
}
impl RenderCache {
    fn new(max_bytes: usize) -> Self {
        Self {
            items: VecDeque::new(),
            resident_bytes: 0,
            max_bytes,
            hits: 0,
            misses: 0,
        }
    }
    fn get(&mut self, key: &CacheKey) -> Option<Arc<RenderedPage>> {
        if let Some(i) = self.items.iter().position(|(k, _)| k == key) {
            let pair = self.items.remove(i).unwrap();
            let page = pair.1.clone();
            self.items.push_back(pair);
            self.hits = self.hits.saturating_add(1);
            Some(page)
        } else {
            self.misses = self.misses.saturating_add(1);
            None
        }
    }
    fn insert(&mut self, key: CacheKey, page: Arc<RenderedPage>) {
        let n = page.rgba.len();
        if n > self.max_bytes {
            return;
        }
        // Remove any preexisting key, and stale entries for the same file.
        self.items.retain(|(k, p)| {
            let drop = k == &key || (k.file.path == key.file.path && k.file != key.file);
            if drop {
                self.resident_bytes = self.resident_bytes.saturating_sub(p.rgba.len());
            }
            !drop
        });
        while self.resident_bytes > self.max_bytes.saturating_sub(n) || self.items.len() >= 32 {
            if let Some((_, old)) = self.items.pop_front() {
                self.resident_bytes -= old.rgba.len();
            } else {
                break;
            }
        }
        self.items.push_back((key, page));
        self.resident_bytes += n;
    }
    fn stats(&self) -> CacheStats {
        CacheStats {
            hits: self.hits,
            misses: self.misses,
            entries: self.items.len(),
            resident_bytes: self.resident_bytes,
            max_bytes: self.max_bytes,
        }
    }
}

pub struct PdfEngine {
    cache: Mutex<RenderCache>,
}

fn library_file(path: &Path) -> Result<PathBuf> {
    let candidate = if path.is_dir() {
        Pdfium::pdfium_platform_library_name_at_path(path)
    } else {
        path.to_path_buf()
    };
    let file = candidate
        .canonicalize()
        .with_context(|| format!("Locate PDFium library {}", candidate.display()))?;
    ensure!(file.is_file(), "PDFium runtime must be a library file");
    Ok(file)
}

impl PdfEngine {
    /// Bind to the pinned PDFium branch's trusted dynamic library. Discovery:
    /// explicit path, LIT_PDFIUM_PATH, executable-adjacent library, or the OS
    /// loader on non-Windows platforms. Do not load from an arbitrary CWD.
    pub fn bind(path: Option<&Path>) -> Result<Self> {
        Self::bind_with_cache_bytes(path, DEFAULT_CACHE_BYTES)
    }

    pub fn bind_with_cache_bytes(path: Option<&Path>, cache_bytes: usize) -> Result<Self> {
        ensure!(
            cache_bytes <= 512 * 1024 * 1024,
            "PDF render cache exceeds maximum"
        );
        let mut runtime = RUNTIME
            .lock()
            .map_err(|_| anyhow!("native PDF runtime lock poisoned"))?;
        let explicit = path
            .map(Path::to_path_buf)
            .or_else(|| std::env::var_os("LIT_PDFIUM_PATH").map(PathBuf::from))
            .map(|p| library_file(&p))
            .transpose()?;
        if let Some(old) = runtime.as_ref() {
            if let Some(ref p) = explicit {
                ensure!(
                    old.source.as_ref() == Some(p),
                    "PDFium is already initialized from a different runtime path"
                );
            }
        } else {
            let adjacent = std::env::current_exe()
                .ok()
                .and_then(|p| p.parent().map(Pdfium::pdfium_platform_library_name_at_path))
                .filter(|p| p.is_file())
                .map(|p| library_file(&p))
                .transpose()?;
            let source = explicit.or(adjacent);
            let source_sha256 = source.as_deref().map(sha256_file).transpose()?;
            let bindings = if let Some(ref p) = source {
                Pdfium::bind_to_library(p).with_context(|| {
                    format!("Load PDFium branch {PDFIUM_BUILD} at {}", p.display())
                })?
            } else {
                #[cfg(windows)]
                anyhow::bail!("PDFium runtime missing: put branch {PDFIUM_BUILD} pdfium.dll beside the executable or set LIT_PDFIUM_PATH");
                #[cfg(not(windows))]
                Pdfium::bind_to_system_library().context(
                    "PDFium runtime missing; set LIT_PDFIUM_PATH to a trusted compatible library",
                )?
            };
            ensure!(
                source.as_deref().map(sha256_file).transpose()? == source_sha256,
                "PDFium library changed during native bind"
            );
            *runtime = Some(Runtime {
                engine: Pdfium::new(bindings),
                source,
                source_sha256,
            });
        }
        Ok(Self {
            cache: Mutex::new(RenderCache::new(cache_bytes)),
        })
    }

    pub fn runtime_path(&self) -> Option<PathBuf> {
        RUNTIME
            .lock()
            .ok()
            .and_then(|r| r.as_ref().and_then(|r| r.source.clone()))
    }

    fn with_document<T>(
        &self,
        path: &Path,
        f: impl FnOnce(&PdfDocument<'_>) -> Result<T>,
    ) -> Result<T> {
        let stamp = FileStamp::read(path)?;
        let guard = RUNTIME
            .lock()
            .map_err(|_| anyhow!("PDF runtime lock poisoned"))?;
        let runtime = guard.as_ref().context("PDFium runtime not initialized")?;
        let document = runtime
            .engine
            .load_pdf_from_file(&stamp.path, None)
            .with_context(|| {
                format!(
                    "Open PDF {} (password-protected or invalid PDF may be unsupported)",
                    stamp.path.display()
                )
            })?;
        let n = document.pages().len();
        ensure!(
            n >= 0 && n as u32 <= MAX_PAGES,
            "unsupported PDF page count"
        );
        let result = f(&document)?;
        // Detect ordinary external edits while reading.
        ensure!(
            FileStamp::read(&stamp.path)? == stamp,
            "PDF changed during read; reopen after editing"
        );
        Ok(result)
    }

    pub fn page_info(&self, path: &Path) -> Result<Vec<PageInfo>> {
        self.with_document(path, |doc| {
            let mut result = Vec::new();
            for (i, p) in doc.pages().iter().enumerate() {
                result.push(page_info(i as u32 + 1, &p)?);
            }
            Ok(result)
        })
    }
    /// Inspect just one page without opening/rendering the entire document.
    pub fn page_metadata(&self, path: &Path, page: u32) -> Result<PageInfo> {
        self.with_document(path, |doc| page_info(page, &get_page(doc, page)?))
    }
    pub fn page_count(&self, path: &Path) -> Result<u32> {
        self.with_document(path, |doc| Ok(doc.pages().len() as u32))
    }

    pub fn extract_text(&self, path: &Path, page: u32) -> Result<String> {
        self.with_document(path, |doc| {
            ensure!(
                doc.permissions().can_extract_text_and_graphics()?,
                "PDF does not permit text extraction"
            );
            page_text(&get_page(doc, page)?)
        })
    }

    /// Extract one document with a single PDF open, avoiding per-page I/O.
    /// Text order follows PDFium's document order, not guaranteed reading order.
    pub fn extract_document_text(&self, path: &Path) -> Result<Vec<ExtractedPage>> {
        self.extract_document_text_with_progress(path, |_, _| Ok(()))
    }

    /// Callback receives (pages finished, total pages), initially (0,total).
    /// It may return an error to cancel immediately between pages. Do not
    /// reenter PDFium methods from the callback (the native lock is held).
    pub fn extract_document_text_with_progress(
        &self,
        path: &Path,
        mut progress: impl FnMut(u32, u32) -> Result<()>,
    ) -> Result<Vec<ExtractedPage>> {
        self.with_document(path, |doc| {
            ensure!(
                doc.permissions().can_extract_text_and_graphics()?,
                "PDF does not permit text extraction"
            );
            let count = doc.pages().len() as u32;
            progress(0, count)?;
            let mut result = Vec::with_capacity(count as usize);
            let mut total = 0usize;
            for (i, p) in doc.pages().iter().enumerate() {
                let text = page_text(&p)?;
                total = total
                    .checked_add(text.len())
                    .context("document text overflow")?;
                ensure!(
                    total <= MAX_DOCUMENT_TEXT,
                    "PDF extracted text exceeds document budget"
                );
                result.push(ExtractedPage {
                    page: i as u32 + 1,
                    text,
                    extractor: format!("pdfium-{PDFIUM_BUILD}"),
                });
                progress(i as u32 + 1, count)?;
            }
            Ok(result)
        })
    }

    pub fn text_in_rect(&self, path: &Path, page: u32, rect: Rect) -> Result<String> {
        validate_rect(rect)?;
        self.with_document(path, |doc| {
            let p = get_page(doc, page)?;
            ensure!(
                doc.permissions().can_extract_text_and_graphics()?,
                "PDF does not permit text extraction"
            );
            let text = p.text()?;
            ensure!(
                text.len() >= 0 && (text.len() as usize) <= MAX_PAGE_TEXT,
                "PDF page text exceeds limit"
            );
            Ok(text.inside_rect(normalized_to_pdf(&p, rect)?))
        })
    }

    pub fn anchor(&self, path: &Path, page: u32, rect: Rect) -> Result<PdfAnchor> {
        let quote = self.text_in_rect(path, page, rect)?;
        let all = self.extract_text(path, page)?;
        let mut prefix = None;
        let mut suffix = None;
        if !quote.is_empty() {
            if let Some(start) = all.find(&quote) {
                prefix = Some(
                    all[..start]
                        .chars()
                        .rev()
                        .take(60)
                        .collect::<Vec<_>>()
                        .into_iter()
                        .rev()
                        .collect(),
                );
                suffix = Some(all[start + quote.len()..].chars().take(60).collect());
            }
        }
        Ok(PdfAnchor {
            page,
            rect,
            rects: vec![],
            quote: if quote.is_empty() { None } else { Some(quote) },
            prefix,
            suffix,
        })
    }

    /// Convert absolute PDF page coordinates (left,bottom,right,top;
    /// lower-left PDF origin, not normalized) to visible page coordinates.
    /// Intrinsic rotation and crop are resolved by PDFium's actual native
    /// points-to-pixels transform. Reject invalid, partially off-page or
    /// unverifiable geometry instead of silently clipping migrated marks.
    /// Caller must verify exact source attachment identity first.
    pub fn anchor_from_pdf_points(
        &self,
        path: &Path,
        page: u32,
        rects: &[[f32; 4]],
        quote: Option<String>,
    ) -> Result<PdfAnchor> {
        validate_pdf_point_request(rects,quote.as_deref())?;
        self.with_document(path, |doc| {
            let native=get_page(doc,page)?;
            let (w,h,cfg)=geometry_canvas(&native)?;
            normalize_pdf_points(&native,page,rects,quote,w,h,&cfg)
        })
    }

    /// Exact native geometry for several records of the same already
    /// verified attachment. The existing FileStamp check covers the entire
    /// bounded open; a failed document open/source change rejects the batch.
    /// Invalid individual page/rectangle requests do not poison other items.
    pub fn anchors_from_pdf_points(&self,path:&Path,requests:&[PdfPointAnchorRequest])->Result<Vec<Result<PdfAnchor>>>{
        ensure!(!requests.is_empty()&&requests.len()<=PDF_POINT_ANCHOR_BATCH_ITEMS,"invalid PDF point batch count");
        let mut results:Vec<Option<Result<PdfAnchor>>>=std::iter::repeat_with(||None).take(requests.len()).collect();
        let mut by_page=std::collections::BTreeMap::<u32,Vec<usize>>::new();
        let mut rect_count=0usize;
        for (i,request) in requests.iter().enumerate(){
            if let Err(error)=validate_pdf_point_request(&request.rects,request.quote.as_deref()){
                results[i]=Some(Err(error));continue;
            }
            rect_count=rect_count.checked_add(request.rects.len()).context("PDF point batch rectangle overflow")?;
            ensure!(rect_count<=PDF_POINT_ANCHOR_BATCH_RECTS,"PDF point batch rectangle limit");
            by_page.entry(request.page).or_default().push(i);
        }
        if by_page.is_empty(){
            return results.into_iter().collect::<Option<Vec<_>>>().context("incomplete PDF point batch");
        }
        self.with_document(path,|doc|{
            for (page,indices) in by_page{
                let geometry=(||->Result<_>{
                    let native=get_page(doc,page)?;
                    let canvas=geometry_canvas(&native)?;
                    Ok((native,canvas))
                })();
                match geometry{
                    Ok((native,(w,h,cfg)))=>{
                        for i in indices{
                            let r=&requests[i];
                            results[i]=Some(normalize_pdf_points(&native,page,&r.rects,r.quote.clone(),w,h,&cfg));
                        }
                    }
                    Err(error)=>{
                        let message=format!("{error:#}");
                        for i in indices{results[i]=Some(Err(anyhow!(message.clone())));}
                    }
                }
            }
            results.into_iter().collect::<Option<Vec<_>>>().context("incomplete PDF point batch")
        })
    }

    pub fn glyphs(&self, path: &Path, page: u32) -> Result<Vec<TextGlyph>> {
        self.selection_page(path, page).map(|(_, glyphs)| glyphs)
    }

    fn selection_page(&self, path: &Path, page: u32) -> Result<(PageInfo, Vec<TextGlyph>)> {
        self.with_document(path, |doc| {
            ensure!(
                doc.permissions().can_extract_text_and_graphics()?,
                "PDF does not permit text extraction"
            );
            let p = get_page(doc, page)?;
            let info = page_info(page, &p)?;
            let (w, h, cfg) = geometry_canvas(&p)?;
            let text = p.text()?;
            ensure!(
                text.len() >= 0 && (text.len() as usize) <= MAX_GLYPHS,
                "PDF glyph count exceeds limit"
            );
            let chars = text.chars();
            let mut result = Vec::with_capacity(chars.len());
            for c in chars.iter() {
                if let Some(character) = c.unicode_char() {
                    let rect = c
                        .tight_bounds()
                        .ok()
                        .and_then(|r| pdf_to_normalized_canvas(&p, r, w, h, &cfg).ok());
                    result.push(TextGlyph { character, rect });
                }
            }
            Ok((info, result))
        })
    }

    pub fn search(&self, path: &Path, query: &str) -> Result<Vec<SearchHit>> {
        ensure!(
            !query.trim().is_empty() && query.len() <= 4096,
            "invalid PDF search query"
        );
        self.with_document(path, |doc| {
            ensure!(
                doc.permissions().can_extract_text_and_graphics()?,
                "PDF does not permit text extraction"
            );
            let mut hits = Vec::new();
            for (i, p) in doc.pages().iter().enumerate() {
                let text = p.text()?;
                ensure!(
                    text.len() >= 0 && (text.len() as usize) <= MAX_PAGE_TEXT,
                    "PDF page text exceeds limit"
                );
                let search = text.search(query, &PdfSearchOptions::new())?;
                for matched in search.iter(PdfSearchDirection::SearchForward) {
                    let mut hit = SearchHit {
                        page: i as u32 + 1,
                        text: String::new(),
                        rects: Vec::new(),
                    };
                    for segment in matched.iter() {
                        hit.text.push_str(&segment.text());
                        if let Ok(rect) = pdf_to_normalized(&p, segment.bounds()) {
                            hit.rects.push(rect);
                        }
                    }
                    if hit.text.is_empty() {
                        hit.text = query.to_owned();
                    }
                    hits.push(hit);
                    ensure!(
                        hits.len() <= MAX_SEARCH_HITS,
                        "PDF search produced too many matches; refine the query"
                    );
                }
            }
            Ok(hits)
        })
    }

    pub fn render_page(&self, path: &Path, page: u32, width: u32) -> Result<RenderedPage> {
        self.render_page_with_annotations(path, page, width, true)
    }
    pub fn render_page_with_annotations(
        &self,
        path: &Path,
        page: u32,
        width: u32,
        embedded_annotations: bool,
    ) -> Result<RenderedPage> {
        Ok((*self.render_page_shared(path, page, width, embedded_annotations)?).clone())
    }
    /// Shared immutable cached raster avoids copying large page buffers.
    pub fn render_page_shared(
        &self,
        path: &Path,
        page: u32,
        width: u32,
        embedded_annotations: bool,
    ) -> Result<Arc<RenderedPage>> {
        ensure!(
            page > 0 && width > 0 && width <= MAX_DIMENSION,
            "invalid page or render width"
        );
        let file = FileStamp::read(path)?;
        let key = CacheKey {
            file: file.clone(),
            page,
            width,
            embedded_annotations,
        };
        if let Some(image) = self
            .cache
            .lock()
            .map_err(|_| anyhow!("PDF cache lock poisoned"))?
            .get(&key)
        {
            return Ok(image);
        }
        let image = Arc::new(self.with_document(&file.path, |doc| {
            render(&get_page(doc, page)?, width, embedded_annotations)
        })?);
        ensure!(
            FileStamp::read(&file.path)? == file,
            "PDF changed during render"
        );
        self.cache
            .lock()
            .map_err(|_| anyhow!("PDF cache lock poisoned"))?
            .insert(key, image.clone());
        Ok(image)
    }

    /// A tile view of a cached, bounded whole-page raster. This does not
    /// allocate a full-resolution document-wide image or cache unlimited zoom.
    pub fn render_tile(
        &self,
        path: &Path,
        page: u32,
        page_width: u32,
        x: u32,
        y: u32,
        width: u32,
        height: u32,
    ) -> Result<RenderedPage> {
        let raster = self.render_page_shared(path, page, page_width, true)?;
        ensure!(
            width > 0
                && height > 0
                && x.checked_add(width).is_some_and(|v| v <= raster.width)
                && y.checked_add(height).is_some_and(|v| v <= raster.height),
            "tile outside page"
        );
        let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
        for row in y..y + height {
            let start = (row as usize * raster.width as usize + x as usize) * 4;
            rgba.extend_from_slice(&raster.rgba[start..start + width as usize * 4]);
        }
        Ok(RenderedPage {
            width,
            height,
            rgba,
        })
    }

    /// Capture a user-selected visible rectangle as independent RGBA image
    /// bytes, with exact PDF source identity. Rendering is bounded and fresh,
    /// not a potentially stale cache entry. Caller may save the new PNG into
    /// an independent note resource and store the typed source anchor.
    /// This is a screenshot, not semantic extraction or secure redaction.
    pub fn capture_region(
        &self,
        path: &Path,
        page: u32,
        rect: Rect,
        page_width: u32,
        embedded_annotations: bool,
    ) -> Result<PdfRegionCapture> {
        validate_rect(rect)?;
        ensure!(
            page > 0 && page_width > 0 && page_width <= MAX_DIMENSION,
            "invalid PDF capture dimensions"
        );
        let stamp = FileStamp::read(path)?;
        let source_sha256 = sha256_file(&stamp.path)?;
        let raster = self.with_document(&stamp.path, |doc| {
            render(&get_page(doc, page)?, page_width, embedded_annotations)
        })?;
        validate_raster(&raster)?;
        let (w, h) = (raster.width, raster.height);
        // Floor the top-left and ceil the bottom-right to include every
        // selected edge pixel. f64 math avoids f32 multiplication rounding
        // outside the finite already-validated normalized bounds.
        let x0 = ((rect[0] as f64 * w as f64).floor() as u32).min(w);
        let y0 = ((rect[1] as f64 * h as f64).floor() as u32).min(h);
        let x1 = ((rect[2] as f64 * w as f64).ceil() as u32).min(w);
        let y1 = ((rect[3] as f64 * h as f64).ceil() as u32).min(h);
        ensure!(
            x0 < x1 && y0 < y1,
            "selected region does not contain pixels"
        );
        let (width, height) = (x1 - x0, y1 - y0);
        let image = if x0 == 0 && y0 == 0 && x1 == w && y1 == h {
            raster
        } else {
            let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
            for row in y0..y1 {
                let start = (row as usize * w as usize + x0 as usize) * 4;
                rgba.extend_from_slice(&raster.rgba[start..start + width as usize * 4]);
            }
            RenderedPage {
                width,
                height,
                rgba,
            }
        };
        ensure!(
            FileStamp::read(&stamp.path)? == stamp && sha256_file(&stamp.path)? == source_sha256,
            "PDF identity changed during region capture"
        );
        Ok(PdfRegionCapture {
            source_sha256,
            anchor: PdfAnchor::from_rects(page, vec![rect], None)?,
            page_width: w,
            page_height: h,
            pixel_rect: [x0, y0, width, height],
            embedded_annotations,
            image,
        })
    }

    pub fn cache_stats(&self) -> Result<CacheStats> {
        Ok(self
            .cache
            .lock()
            .map_err(|_| anyhow!("PDF cache lock poisoned"))?
            .stats())
    }
    /// Explicitly invalidate after an external file transition; normal core
    /// attachment paths are immutable. Cache identity uses file path/size/mtime,
    /// not a full digest on every warm request.
    pub fn clear_cache(&self) -> Result<()> {
        let mut c = self
            .cache
            .lock()
            .map_err(|_| anyhow!("PDF cache lock poisoned"))?;
        c.items.clear();
        c.resident_bytes = 0;
        Ok(())
    }
}

fn get_page<'a>(doc: &PdfDocument<'a>, page: u32) -> Result<PdfPage<'a>> {
    ensure!(
        page > 0 && page <= doc.pages().len() as u32,
        "PDF page out of range (pages are 1-based)"
    );
    Ok(doc.pages().get((page - 1) as i32)?)
}
fn page_info(page: u32, p: &PdfPage<'_>) -> Result<PageInfo> {
    let (width_points, height_points) = (p.width().value, p.height().value);
    ensure!(
        width_points.is_finite()
            && height_points.is_finite()
            && width_points > 0.0
            && height_points > 0.0,
        "invalid PDF page dimensions"
    );
    Ok(PageInfo {
        page,
        width_points,
        height_points,
        rotation_degrees: p.rotation()?.as_degrees() as u16,
        label: p.label().map(str::to_owned),
    })
}
fn page_text(page: &PdfPage<'_>) -> Result<String> {
    let text = page.text()?;
    ensure!(
        text.len() >= 0 && (text.len() as usize) <= MAX_PAGE_TEXT,
        "PDF page text exceeds limit"
    );
    let result = text.all();
    ensure!(
        result.len() <= MAX_PAGE_TEXT,
        "PDF page text exceeds byte limit"
    );
    Ok(result)
}
fn dimensions(page: &PdfPage<'_>, requested_width: u32) -> Result<(u32, u32)> {
    ensure!(
        requested_width > 0 && requested_width <= MAX_DIMENSION,
        "invalid render size"
    );
    let info = page_info(1, page)?;
    let height = (requested_width as f64 * info.height_points as f64 / info.width_points as f64)
        .round()
        .max(1.0);
    ensure!(
        height.is_finite() && height <= MAX_DIMENSION as f64,
        "page height exceeds render bounds; use lower zoom"
    );
    let height = height as u32;
    ensure!(
        requested_width as u64 * height as u64 <= MAX_RENDER_PIXELS,
        "PDF render exceeds pixel budget"
    );
    Ok((requested_width, height))
}
fn raster_config(width: u32, height: u32, annotations: bool) -> PdfRenderConfig {
    PdfRenderConfig::new()
        .set_target_width(width as i32)
        .set_target_height(height as i32)
        .set_format(PdfBitmapFormat::BGRA)
        .set_clear_color(PdfColor::WHITE)
        .render_annotations(annotations)
        .render_form_data(annotations)
}
fn render(page: &PdfPage<'_>, width: u32, annotations: bool) -> Result<RenderedPage> {
    let (width, height) = dimensions(page, width)?;
    let bitmap = page.render_with_config(&raster_config(width, height, annotations))?;
    let (w, h) = (
        u32::try_from(bitmap.width())?,
        u32::try_from(bitmap.height())?,
    );
    ensure!(
        w > 0 && h > 0 && w as u64 * h as u64 <= MAX_RENDER_PIXELS,
        "PDFium returned invalid bitmap dimensions"
    );
    let rgba = bitmap.as_rgba_bytes();
    ensure!(
        rgba.len() as u64 == w as u64 * h as u64 * 4,
        "PDFium bitmap stride/format mismatch"
    );
    Ok(RenderedPage {
        width: w,
        height: h,
        rgba,
    })
}
fn validate_rect(rect: Rect) -> Result<()> {
    ensure!(
        rect.iter()
            .all(|v| v.is_finite() && (0.0..=1.0).contains(v))
            && rect[0] < rect[2]
            && rect[1] < rect[3],
        "rectangle must be normalized increasing [x0,y0,x1,y1]"
    );
    Ok(())
}
fn geometry_canvas(page: &PdfPage<'_>) -> Result<(u32, u32, PdfRenderConfig)> {
    let info = page_info(1, page)?;
    // Geometry transforms need no bitmap allocation. Large virtual pixel
    // dimensions give stable normalized coordinates through PDFium's integer API.
    let scale = 10000.0f64 / (info.width_points.max(info.height_points) as f64);
    let w = (info.width_points as f64 * scale).round().max(1.0) as u32;
    let h = (info.height_points as f64 * scale).round().max(1.0) as u32;
    Ok((w, h, raster_config(w, h, false)))
}
fn validate_pdf_point_request(rects:&[Rect],quote:Option<&str>)->Result<()>{
    ensure!(!rects.is_empty()&&rects.len()<=10_000,"invalid PDF point rectangle count");
    ensure!(quote.is_none_or(|q|q.len()<=64*1024),"oversized migrated quote");
    Ok(())
}
/// Both single and batch conversion use this same PDFium-native transform,
/// including identical integer rounding and strict visible crop checks.
fn normalize_pdf_points(native:&PdfPage<'_>,page:u32,rects:&[Rect],quote:Option<String>,
    w:u32,h:u32,cfg:&PdfRenderConfig)->Result<PdfAnchor>{
    let mut normalized = Vec::with_capacity(rects.len());
    for &[left, bottom, right, top] in rects {
        ensure!(
            [left, bottom, right, top].into_iter().all(f32::is_finite)
                && left < right
                && bottom < top
                && [left, bottom, right, top]
                    .into_iter()
                    .all(|n| n.abs() <= 1_000_000.0),
            "invalid absolute PDF point rectangle"
        );
        let mut out = [1.0f32, 1.0, 0.0, 0.0];
        for (x, y) in [(left, bottom), (left, top), (right, bottom), (right, top)] {
            let (x, y) =
                native.points_to_pixels(PdfPoints::new(x), PdfPoints::new(y), cfg)?;
            // Integer native geometry conversion may round by one
            // virtual pixel at the visible crop boundary.
            ensure!(
                x >= -1 && y >= -1 && x <= w as i32 + 1 && y <= h as i32 + 1,
                "absolute PDF point rectangle is outside visible page crop"
            );
            let (nx, ny) = (
                (x as f32 / w as f32).clamp(0.0, 1.0),
                (y as f32 / h as f32).clamp(0.0, 1.0),
            );
            out[0] = out[0].min(nx);
            out[1] = out[1].min(ny);
            out[2] = out[2].max(nx);
            out[3] = out[3].max(ny);
        }
        validate_rect(out)?;
        normalized.push(out);
    }
    PdfAnchor::from_rects(page, normalized, quote)
}

fn normalized_to_pdf(page: &PdfPage<'_>, rect: Rect) -> Result<PdfRect> {
    validate_rect(rect)?;
    let (w, h, cfg) = geometry_canvas(page)?;
    let mut minx = f32::INFINITY;
    let mut miny = f32::INFINITY;
    let mut maxx = f32::NEG_INFINITY;
    let mut maxy = f32::NEG_INFINITY;
    for (x, y) in [
        (rect[0], rect[1]),
        (rect[2], rect[1]),
        (rect[0], rect[3]),
        (rect[2], rect[3]),
    ] {
        let (x, y) = page.pixels_to_points(
            (x * w as f32).round() as i32,
            (y * h as f32).round() as i32,
            &cfg,
        )?;
        minx = minx.min(x.value);
        maxx = maxx.max(x.value);
        miny = miny.min(y.value);
        maxy = maxy.max(y.value);
    }
    ensure!(
        minx.is_finite()
            && miny.is_finite()
            && maxx.is_finite()
            && maxy.is_finite()
            && minx < maxx
            && miny < maxy,
        "invalid PDF geometry"
    );
    Ok(PdfRect::new_from_values(miny, minx, maxy, maxx))
}
fn pdf_to_normalized(page: &PdfPage<'_>, rect: PdfRect) -> Result<Rect> {
    let (w, h, cfg) = geometry_canvas(page)?;
    pdf_to_normalized_canvas(page, rect, w, h, &cfg)
}
fn pdf_to_normalized_canvas(
    page: &PdfPage<'_>,
    rect: PdfRect,
    w: u32,
    h: u32,
    cfg: &PdfRenderConfig,
) -> Result<Rect> {
    let mut minx = f32::INFINITY;
    let mut miny = f32::INFINITY;
    let mut maxx = f32::NEG_INFINITY;
    let mut maxy = f32::NEG_INFINITY;
    for (x, y) in [
        (rect.left(), rect.bottom()),
        (rect.right(), rect.bottom()),
        (rect.left(), rect.top()),
        (rect.right(), rect.top()),
    ] {
        let (x, y) = page.points_to_pixels(x, y, cfg)?;
        let x = (x as f32 / w as f32).clamp(0.0, 1.0);
        let y = (y as f32 / h as f32).clamp(0.0, 1.0);
        minx = minx.min(x);
        maxx = maxx.max(x);
        miny = miny.min(y);
        maxy = maxy.max(y);
    }
    let r = [minx, miny, maxx, maxy];
    validate_rect(r)?;
    Ok(r)
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum AnnotationKind {
    Highlight,
    Underline,
    Strikeout,
    Square,
    TextComment,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ExportAnnotation {
    pub kind: AnnotationKind,
    pub anchor: PdfAnchor,
    /// RGBA (alpha is respected if supported by the target annotation type).
    pub color: [u8; 4],
    pub comment: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct AnnotationExportReport {
    pub output: PathBuf,
    pub original_sha256: String,
    pub output_sha256: String,
    pub annotations_written: usize,
}

fn sha256_file(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut buf = vec![0u8; 1024 * 1024];
    let mut digest = Sha256::new();
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        digest.update(&buf[..n]);
    }
    Ok(format!("{:x}", digest.finalize()))
}

/// Text-markup QuadPoints in the interoperable Adobe/PDF reader Z order
/// (upper-left, upper-right, lower-left, lower-right). PDFium and the
/// independent MuPDF renderer are both checked by native regression tests;
/// the wrapper's generic CCW rectangle constructor can render with clipped
/// corners in other readers.
fn markup_quad(rect: &PdfRect) -> PdfQuadPoints {
    PdfQuadPoints::new(
        rect.left(),
        rect.top(),
        rect.right(),
        rect.top(),
        rect.left(),
        rect.bottom(),
        rect.right(),
        rect.bottom(),
    )
}

fn configure_common(
    a: &mut impl PdfPageAnnotationCommon,
    rect: PdfRect,
    color: PdfColor,
    comment: Option<&str>,
) -> Result<()> {
    a.set_bounds(rect)?;
    a.set_stroke_color(color)?;
    if let Some(comment) = comment {
        a.set_contents(comment)?;
    }
    Ok(())
}

impl PdfEngine {
    /// Export standard editable annotations into a separate PDF. Signed or
    /// annotation-restricted inputs are refused instead of silently damaging
    /// or circumventing them. The original PDF remains untouched.
    pub fn export_annotated_pdf(
        &self,
        original: &Path,
        output: &Path,
        annotations: &[ExportAnnotation],
    ) -> Result<AnnotationExportReport> {
        ensure!(
            !annotations.is_empty() && annotations.len() <= 20_000,
            "expected 1–20000 annotations"
        );
        ensure!(
            !output.exists(),
            "output already exists; export requires a separate new PDF"
        );
        let parent = output
            .parent()
            .filter(|p| !p.as_os_str().is_empty())
            .unwrap_or(Path::new("."))
            .canonicalize()?;
        let name = output.file_name().context("invalid output PDF path")?;
        let target = parent.join(name);
        ensure!(
            target
                .extension()
                .is_some_and(|x| x.eq_ignore_ascii_case("pdf")),
            "output must have .pdf extension"
        );
        ensure!(!target.exists(), "output already exists");
        let before = sha256_file(original)?;
        let mut staged = tempfile::Builder::new()
            .prefix("lit-pdf-export-")
            .suffix(".pdf")
            .tempfile_in(&parent)?;
        let mut grouped = std::collections::BTreeMap::<u32, Vec<&ExportAnnotation>>::new();
        for annotation in annotations {
            grouped
                .entry(annotation.anchor.page)
                .or_default()
                .push(annotation);
        }
        let expected = self.with_document(original, |doc| {
            let mut expected = std::collections::BTreeMap::new();
            ensure!(
                doc.signatures().is_empty(),
                "annotated export of signed PDF refused (would invalidate signatures)"
            );
            ensure!(
                doc.permissions().can_add_or_modify_text_annotations()?,
                "PDF does not permit annotation"
            );
            for (page_number, group) in grouped {
                let mut page = get_page(doc, page_number)?;
                let count = page.annotations().len() as usize;
                expected.insert(
                    page_number,
                    (
                        count
                            .checked_add(group.len())
                            .context("annotation count overflow")?,
                        group.clone(),
                    ),
                );
                for annotation in group {
                    annotation.anchor.validate_geometry()?;
                    let marks = annotation.anchor.effective_rects();
                    ensure!(
                        marks.len() == 1
                            || matches!(
                                annotation.kind,
                                AnnotationKind::Highlight
                                    | AnnotationKind::Underline
                                    | AnnotationKind::Strikeout
                            ),
                        "only text-markup annotations support multiple rectangles"
                    );
                    ensure!(
                        annotation
                            .comment
                            .as_ref()
                            .or(annotation.anchor.quote.as_ref())
                            .is_none_or(|s| s.len() <= 64 * 1024 && !s.contains(char::from(0u8))),
                        "annotation comment too large"
                    );

                    let rect = normalized_to_pdf(&page, selection::union_rects(marks)?)?;
                    let native_marks = marks
                        .iter()
                        .map(|r| normalized_to_pdf(&page, *r))
                        .collect::<Result<Vec<_>>>()?;
                    let [r, g, b, a] = annotation.color;
                    let color = PdfColor::new(r, g, b, a);
                    let comment = annotation
                        .comment
                        .as_deref()
                        .or(annotation.anchor.quote.as_deref());
                    match annotation.kind {
                        AnnotationKind::Highlight => {
                            let mut ann = page.annotations_mut().create_highlight_annotation()?;
                            configure_common(&mut ann, rect, color, comment)?;
                            for mark in &native_marks {
                                ann.attachment_points_mut()
                                    .create_attachment_point_at_end(markup_quad(mark))?;
                            }
                        }
                        AnnotationKind::Underline => {
                            let mut ann = page.annotations_mut().create_underline_annotation()?;
                            configure_common(&mut ann, rect, color, comment)?;
                            for mark in &native_marks {
                                ann.attachment_points_mut()
                                    .create_attachment_point_at_end(markup_quad(mark))?;
                            }
                        }
                        AnnotationKind::Strikeout => {
                            let mut ann = page.annotations_mut().create_strikeout_annotation()?;
                            configure_common(&mut ann, rect, color, comment)?;
                            for mark in &native_marks {
                                ann.attachment_points_mut()
                                    .create_attachment_point_at_end(markup_quad(mark))?;
                            }
                        }
                        AnnotationKind::Square => {
                            let mut ann = page.annotations_mut().create_square_annotation()?;
                            configure_common(&mut ann, rect, color, comment)?;
                        }
                        AnnotationKind::TextComment => {
                            let mut ann = page
                                .annotations_mut()
                                .create_text_annotation(comment.unwrap_or(""))?;
                            configure_common(&mut ann, rect, color, comment)?;
                        }
                    }
                }
                ensure!(
                    page.annotations().len() as usize == expected[&page_number].0,
                    "annotation insertion count mismatch"
                );
            }
            doc.save_to_writer(staged.as_file_mut())?;
            Ok(expected)
        })?;
        staged.as_file_mut().flush()?;
        staged.as_file().sync_all()?;
        ensure!(
            sha256_file(original)? == before,
            "original PDF changed during export"
        );
        let after = sha256_file(staged.path())?;
        // Verify the generated PDF is readable before publication.
        self.with_document(staged.path(), |doc| {
            for (page_number, (count, group)) in expected {
                let page = get_page(doc, page_number)?;
                ensure!(
                    page.annotations().len() as usize == count,
                    "exported PDF annotation count mismatch"
                );
                // Newly appended text-markup annotations must retain every
                // rectangle as a distinct actual PDF QuadPoints entry.
                for (i, annotation) in group.iter().enumerate() {
                    if !matches!(
                        annotation.kind,
                        AnnotationKind::Highlight
                            | AnnotationKind::Underline
                            | AnnotationKind::Strikeout
                    ) {
                        continue;
                    }
                    let native = page.annotations().get(count - group.len() + i)?;
                    let points = native.attachment_points();
                    let marks = annotation.anchor.effective_rects();
                    ensure!(
                        points.len() == marks.len(),
                        "exported PDF attachment point count mismatch"
                    );
                    for (q, expected) in points.iter().zip(marks) {
                        ensure!(
                            axis_aligned_quad(&q),
                            "exported PDF nonrectangular geometry"
                        );
                        let actual = pdf_to_normalized(&page, q.to_rect())?;
                        ensure!(
                            actual
                                .iter()
                                .zip(expected)
                                .all(|(a, b)| (a - b).abs() <= 0.001),
                            "exported PDF annotation geometry mismatch"
                        );
                    }
                }
            }
            Ok(())
        })?;
        staged.persist_noclobber(&target).map_err(|e| e.error)?;
        Ok(AnnotationExportReport {
            output: target,
            original_sha256: before,
            output_sha256: after,
            annotations_written: annotations.len(),
        })
    }

    pub fn annotation_count(&self, path: &Path, page: u32) -> Result<usize> {
        self.with_document(path, |doc| {
            Ok(get_page(doc, page)?.annotations().len() as usize)
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DiffClass {
    IdenticalBytes,
    AnnotationOnlyCandidate,
    EquivalentAtSampledResolution,
    FullDisplayFallback,
    UnverifiedFallback,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageChange {
    pub page: u32,
    pub geometry_changed: bool,
    pub extracted_text_changed: bool,
    pub sampled_visible_content_changed: bool,
    pub annotation_metadata_changed: bool,
}
/// An unambiguous sampled-content match across independently saved PDF
/// editions. Original/edited ordinals may differ after page insertion or
/// reordering. This is review evidence, not proof of semantic identity.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PageCorrespondence {
    pub original_page: u32,
    pub edited_page: u32,
    pub content_sha256: String,
    #[serde(default)]
    pub annotation_metadata_verified: bool,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PdfDiffReport {
    pub class: DiffClass,
    pub original_sha256: String,
    pub edited_sha256: String,
    pub original_pages: Option<u32>,
    pub edited_pages: Option<u32>,
    pub sampled_width: u32,
    pub page_changes: Vec<PageChange>,
    #[serde(default)]
    pub page_correspondences: Vec<PageCorrespondence>,
    #[serde(default)]
    pub unmatched_original_pages: Vec<u32>,
    #[serde(default)]
    pub unmatched_edited_pages: Vec<u32>,
    #[serde(default)]
    pub annotation_metadata_verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub annotation_metadata_detail: Option<String>,
    /// The complete saved edition must be kept for every non-identical file.
    pub keep_full_display: bool,
    pub detail: String,
}
fn paired_raw<'a>(
    raw: Option<&'a Vec<annotation_metadata::RawAnnotation>>,
    index: usize,
    count: usize,
    a: &PdfPageAnnotation<'_>,
) -> Option<&'a annotation_metadata::RawAnnotation> {
    let raw = raw.filter(|r| r.len() == count)?.get(index)?;
    let native = format!("{:?}", a.annotation_type());
    let raw_native = match raw.subtype.as_str() {
        "Redact" => "Redacted",
        "StrikeOut" => "Strikeout",
        "PolyLine" => "Polyline",
        "3D" => "ThreeD",
        other => other,
    };
    if raw_native != native {
        return None;
    }
    let r = raw.rect?;
    let b = a.bounds().ok()?;
    let native = [
        b.left().value as f64,
        b.bottom().value as f64,
        b.right().value as f64,
        b.top().value as f64,
    ];
    if native.iter().zip(r).all(|(a, b)| (a - b).abs() <= 0.05) {
        Some(raw)
    } else {
        None
    }
}
fn annotation_signature(
    page: &PdfPage<'_>,
    raw: Option<&Vec<annotation_metadata::RawAnnotation>>,
) -> Result<(String, bool)> {
    let mut dig = Sha256::new();
    let annotations = page.annotations();
    let count = annotations.len() as usize;
    ensure!(
        count <= MAX_EMBEDDED_ANNOTATIONS,
        "annotation page budget exceeded"
    );
    let mut verified = raw.is_some_and(|r| r.len() == count);
    for (index, a) in annotations.iter().enumerate() {
        let rect = a.bounds()?;
        let metadata = paired_raw(raw, index, count, &a);
        if metadata.is_none() {
            verified = false;
        }
        let points = a.attachment_points();
        ensure!(
            points.len() <= 10_000,
            "annotation geometry exceeds comparison budget"
        );
        let quads = points
            .iter()
            .map(|q| {
                [
                    q.x1().value,
                    q.y1().value,
                    q.x2().value,
                    q.y2().value,
                    q.x3().value,
                    q.y3().value,
                    q.x4().value,
                    q.y4().value,
                ]
            })
            .collect::<Vec<_>>();
        // Never call wrapper stroke_color()/fill_color() on input AP
        // annotations: its invalid handle-cast fallback is unsafe.
        dig.update(serde_json::to_vec(&serde_json::json!({
            "type":format!("{:?}",a.annotation_type()),
            "bounds":[rect.left().value,rect.bottom().value,rect.right().value,rect.top().value],
            "metadata":metadata,"quads":quads
        }))?);
    }
    Ok((format!("{:x}", dig.finalize()), verified))
}
struct PageEvidence {
    info: PageInfo,
    text_sha: String,
    raster_sha: String,
    annotation_sha: String,
    annotation_verified: bool,
    content_sha: String,
}
fn page_evidence(
    page: u32,
    p: &PdfPage<'_>,
    raw: Option<&Vec<annotation_metadata::RawAnnotation>>,
    width: u32,
) -> Result<PageEvidence> {
    let info = page_info(page, p)?;
    let text_sha = format!("{:x}", Sha256::digest(page_text(p)?.as_bytes()));
    let raster = render(p, width, false)?;
    let raster_sha = raster_hash(&raster);
    let (annotation_sha, annotation_verified) = annotation_signature(p, raw)?;
    // Use exact finite geometry, dimensions and text/raster hashes. Exact
    // matching may reject a harmless resave; never match ambiguous pages.
    let content_sha = format!(
        "{:x}",
        Sha256::digest(serde_json::to_vec(&(
            info.width_points.to_bits(),
            info.height_points.to_bits(),
            info.rotation_degrees,
            raster.width,
            raster.height,
            &text_sha,
            &raster_sha
        ))?)
    );
    Ok(PageEvidence {
        info,
        text_sha,
        raster_sha,
        annotation_sha,
        annotation_verified,
        content_sha,
    })
}
fn unique_page_matches(a: &[PageEvidence], b: &[PageEvidence]) -> Vec<PageCorrespondence> {
    use std::collections::BTreeMap;
    let mut old = BTreeMap::<&str, Vec<u32>>::new();
    let mut new = BTreeMap::<&str, Vec<u32>>::new();
    for p in a {
        old.entry(&p.content_sha).or_default().push(p.info.page);
    }
    for p in b {
        new.entry(&p.content_sha).or_default().push(p.info.page);
    }
    let mut result = Vec::new();
    for (digest, pages) in old {
        if let ([original_page], Some([edited_page])) =
            (pages.as_slice(), new.get(digest).map(Vec::as_slice))
        {
            result.push(PageCorrespondence {
                original_page: *original_page,
                edited_page: *edited_page,
                content_sha256: digest.into(),
                annotation_metadata_verified: a[(*original_page - 1) as usize].annotation_verified
                    && b[(*edited_page - 1) as usize].annotation_verified,
            });
        }
    }
    result.sort_by_key(|p| p.edited_page);
    result
}
impl PdfEngine {
    /// Compare page geometry, exact extracted text hash and sampled raster
    /// WITHOUT annotations, then map only unique matching content pages.
    /// Complete edited edition remains mandatory for every differing file.
    pub fn classify_external_edit(&self, original: &Path, edited: &Path) -> Result<PdfDiffReport> {
        let before = FileStamp::read(original)?;
        let after = FileStamp::read(edited)?;
        let original_sha256 = sha256_file(&before.path)?;
        let edited_sha256 = sha256_file(&after.path)?;
        let mut report = PdfDiffReport {
            class: DiffClass::UnverifiedFallback,
            keep_full_display: original_sha256 != edited_sha256,
            original_sha256,
            edited_sha256,
            original_pages: None,
            edited_pages: None,
            sampled_width: 768,
            page_changes: vec![],
            page_correspondences: vec![],
            unmatched_original_pages: vec![],
            unmatched_edited_pages: vec![],
            annotation_metadata_verified: false,
            annotation_metadata_detail: None,
            detail: String::new(),
        };
        if !report.keep_full_display {
            report.class = DiffClass::IdenticalBytes;
            report.detail =
                "SHA-256 exact byte equality; no modified display resource required.".into();
            ensure!(
                FileStamp::read(&before.path)? == before && FileStamp::read(&after.path)? == after,
                "PDF changed during comparison"
            );
            return Ok(report);
        }
        let raw_a = annotation_metadata::read(&before.path);
        let raw_b = annotation_metadata::read(&after.path);
        if raw_a.is_err() || raw_b.is_err() {
            report.annotation_metadata_detail = Some(format!(
                "Annotation metadata unavailable (original: {}; edited: {}).",
                raw_a
                    .as_ref()
                    .err()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "verified".into()),
                raw_b
                    .as_ref()
                    .err()
                    .map(ToString::to_string)
                    .unwrap_or_else(|| "verified".into())
            ));
        }
        let result: Result<()> = (|| {
            let guard = RUNTIME
                .lock()
                .map_err(|_| anyhow!("PDF runtime lock poisoned"))?;
            let r = guard
                .as_ref()
                .context("native PDF runtime not initialized")?;
            let a = r.engine.load_pdf_from_file(&before.path, None)?;
            let b = r.engine.load_pdf_from_file(&after.path, None)?;
            let (n1, n2) = (a.pages().len(), b.pages().len());
            ensure!(n1 >= 0 && n2 >= 0, "invalid document page count");
            report.original_pages = Some(n1 as u32);
            report.edited_pages = Some(n2 as u32);
            ensure!(
                n1 as u32 <= MAX_DIFF_PAGES && n2 as u32 <= MAX_DIFF_PAGES,
                "document exceeds per-comparison page limit"
            );
            ensure!(
                a.permissions().can_extract_text_and_graphics()?
                    && b.permissions().can_extract_text_and_graphics()?,
                "document prohibits comparison text extraction"
            );
            let collect = |doc: &PdfDocument<'_>,
                           raw: Option<&annotation_metadata::RawAnnotationDocument>|
             -> Result<Vec<PageEvidence>> {
                let mut result = Vec::with_capacity(doc.pages().len() as usize);
                for (i, page) in doc.pages().iter().enumerate() {
                    let number = i as u32 + 1;
                    let page_raw = raw.and_then(|r| r.pages.get(&number));
                    result.push(page_evidence(
                        number,
                        &page,
                        page_raw,
                        report.sampled_width,
                    )?);
                }
                Ok(result)
            };
            let old = collect(&a, raw_a.as_ref().ok())?;
            let new = collect(&b, raw_b.as_ref().ok())?;
            report.annotation_metadata_verified =
                old.iter().chain(&new).all(|p| p.annotation_verified);
            if !report.annotation_metadata_verified && report.annotation_metadata_detail.is_none() {
                report.annotation_metadata_detail=Some("Independent dictionary and native annotation inventories could not be paired exactly.".into());
            }
            report.page_correspondences = unique_page_matches(&old, &new);
            let matched_old = report
                .page_correspondences
                .iter()
                .map(|p| p.original_page)
                .collect::<std::collections::HashSet<_>>();
            let matched_new = report
                .page_correspondences
                .iter()
                .map(|p| p.edited_page)
                .collect::<std::collections::HashSet<_>>();
            report.unmatched_original_pages = old
                .iter()
                .filter(|p| !matched_old.contains(&p.info.page))
                .map(|p| p.info.page)
                .collect();
            report.unmatched_edited_pages = new
                .iter()
                .filter(|p| !matched_new.contains(&p.info.page))
                .map(|p| p.info.page)
                .collect();
            for (p, q) in old.iter().zip(&new) {
                let geometry_changed = (p.info.width_points - q.info.width_points).abs() > 0.001
                    || (p.info.height_points - q.info.height_points).abs() > 0.001
                    || p.info.rotation_degrees != q.info.rotation_degrees;
                let extracted_text_changed = p.text_sha != q.text_sha;
                let sampled_visible_content_changed = p.raster_sha != q.raster_sha;
                let annotation_metadata_changed = p.annotation_sha != q.annotation_sha;
                if geometry_changed
                    || extracted_text_changed
                    || sampled_visible_content_changed
                    || annotation_metadata_changed
                {
                    report.page_changes.push(PageChange {
                        page: p.info.page,
                        geometry_changed,
                        extracted_text_changed,
                        sampled_visible_content_changed,
                        annotation_metadata_changed,
                    });
                }
            }
            if n1 != n2
                || report.page_changes.iter().any(|p| {
                    p.geometry_changed
                        || p.extracted_text_changed
                        || p.sampled_visible_content_changed
                })
            {
                report.class = DiffClass::FullDisplayFallback;
                report.detail=format!("Page order/count, text or sampled base raster differs. {} unique unchanged-content page correspondences are available for explicit annotation review; complete edited display required.",report.page_correspondences.len());
            } else if !report.annotation_metadata_verified {
                report.class = DiffClass::UnverifiedFallback;
                report.detail="Page base content matched, but independent annotation metadata inspection was incomplete. Preserve full external display.".into();
            } else if report
                .page_changes
                .iter()
                .any(|p| p.annotation_metadata_changed)
            {
                report.class = DiffClass::AnnotationOnlyCandidate;
                report.detail="Sampled base raster/text match and annotation metadata differs; heuristic review evidence, not proof of annotation-only edits. Preserve full external display.".into();
            } else {
                report.class = DiffClass::EquivalentAtSampledResolution;
                report.detail="No difference detected in sampled geometry/text/base raster/annotation metadata. Structural, tiny visual, form or metadata differences may still exist; preserve full display.".into();
            }
            Ok(())
        })();
        if let Err(error) = result {
            report.class = DiffClass::UnverifiedFallback;
            report.page_correspondences.clear();
            report.annotation_metadata_verified = false;
            report.detail = format!(
                "Comparison incomplete: {error}. Preserve full external display for manual review."
            );
        }
        ensure!(
            FileStamp::read(&before.path)? == before && FileStamp::read(&after.path)? == after,
            "PDF changed while comparing; retry on stable files"
        );
        Ok(report)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RasterPatch {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PageVisualDelta {
    pub format_version: u32,
    pub page: u32,
    pub width: u32,
    pub height: u32,
    pub tile_size: u32,
    #[serde(default)]
    pub base_pdf_sha256: Option<String>,
    #[serde(default)]
    pub target_pdf_sha256: Option<String>,
    pub base_raster_sha256: String,
    pub target_raster_sha256: String,
    pub changed_pixels: u64,
    pub patches: Vec<RasterPatch>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VisualDeltaResult {
    Patch { delta: PageVisualDelta },
    FullDisplayFallback { reason: String },
}

const VISUAL_TILE_SIZE: u32 = 128;
const MAX_VISUAL_PATCH_BYTES: usize = 16 * 1024 * 1024;

fn validate_raster(r: &RenderedPage) -> Result<()> {
    ensure!(
        r.width > 0
            && r.height > 0
            && r.width <= MAX_DIMENSION
            && r.height <= MAX_DIMENSION
            && r.width as u64 * r.height as u64 <= MAX_RENDER_PIXELS
            && r.rgba.len() as u64 == r.width as u64 * r.height as u64 * 4,
        "invalid/oversized RGBA raster"
    );
    Ok(())
}
fn raster_hash(r: &RenderedPage) -> String {
    let mut h = Sha256::new();
    h.update(r.width.to_le_bytes());
    h.update(r.height.to_le_bytes());
    h.update(&r.rgba);
    format!("{:x}", h.finalize())
}
/// Create a bounded replacement-tile delta from two exact raster buffers.
/// Return complete-display fallback if dimensions differ or patch storage
/// exceeds the budget. It detects changes only at the chosen resolution.
pub fn compare_page_rasters(
    page: u32,
    base: &RenderedPage,
    edited: &RenderedPage,
) -> Result<VisualDeltaResult> {
    ensure!(page > 0, "page is 1-based");
    validate_raster(base)?;
    validate_raster(edited)?;
    if (base.width, base.height) != (edited.width, edited.height) {
        return Ok(VisualDeltaResult::FullDisplayFallback {
            reason: "Page raster dimensions differ".into(),
        });
    }
    let (w, h) = (base.width, base.height);
    let mut patches = Vec::new();
    let mut changed_pixels = 0u64;
    let mut stored_bytes = 0usize;
    for y in (0..h).step_by(VISUAL_TILE_SIZE as usize) {
        for x in (0..w).step_by(VISUAL_TILE_SIZE as usize) {
            let width = VISUAL_TILE_SIZE.min(w - x);
            let height = VISUAL_TILE_SIZE.min(h - y);
            let mut changed = 0u64;
            for row in y..y + height {
                let start = (row as usize * w as usize + x as usize) * 4;
                let end = start + width as usize * 4;
                let a = &base.rgba[start..end];
                let b = &edited.rgba[start..end];
                if a != b {
                    changed += a
                        .chunks_exact(4)
                        .zip(b.chunks_exact(4))
                        .filter(|(a, b)| a != b)
                        .count() as u64;
                }
            }
            if changed == 0 {
                continue;
            }
            changed_pixels += changed;
            stored_bytes = stored_bytes
                .checked_add(width as usize * height as usize * 4)
                .context("visual patch byte overflow")?;
            // If most of the raster would be replaced, a full saved display
            // is a better representation (especially for page changes).
            if stored_bytes > MAX_VISUAL_PATCH_BYTES
                || stored_bytes as u64 * 10 > base.rgba.len() as u64 * 7
            {
                return Ok(VisualDeltaResult::FullDisplayFallback {
                    reason: "Changed tile coverage exceeds sparse patch budget".into(),
                });
            }
            let mut rgba = Vec::with_capacity(width as usize * height as usize * 4);
            for row in y..y + height {
                let start = (row as usize * w as usize + x as usize) * 4;
                rgba.extend_from_slice(&edited.rgba[start..start + width as usize * 4]);
            }
            patches.push(RasterPatch {
                x,
                y,
                width,
                height,
                rgba,
            });
        }
    }
    Ok(VisualDeltaResult::Patch {
        delta: PageVisualDelta {
            format_version: 1,
            page,
            width: w,
            height: h,
            tile_size: VISUAL_TILE_SIZE,
            base_pdf_sha256: None,
            target_pdf_sha256: None,
            base_raster_sha256: raster_hash(base),
            target_raster_sha256: raster_hash(edited),
            changed_pixels,
            patches,
        },
    })
}
/// Apply a delta only to the exact base raster and verify the exact target
/// digest. A delta cannot write out of bounds or overlap another tile.
pub fn apply_visual_delta(base: &RenderedPage, delta: &PageVisualDelta) -> Result<RenderedPage> {
    validate_raster(base)?;
    ensure!(
        delta.format_version == 1 && delta.page > 0 && delta.tile_size == VISUAL_TILE_SIZE,
        "unsupported visual delta format"
    );
    ensure!(
        (base.width, base.height) == (delta.width, delta.height)
            && raster_hash(base) == delta.base_raster_sha256,
        "visual delta base raster mismatch"
    );
    let mut out = base.clone();
    let mut tiles = std::collections::BTreeSet::new();
    let mut bytes = 0usize;
    for p in &delta.patches {
        ensure!(
            p.x < base.width
                && p.y < base.height
                && p.x % VISUAL_TILE_SIZE == 0
                && p.y % VISUAL_TILE_SIZE == 0,
            "invalid visual delta tile position"
        );
        ensure!(
            p.width == VISUAL_TILE_SIZE.min(base.width - p.x)
                && p.height == VISUAL_TILE_SIZE.min(base.height - p.y)
                && p.rgba.len() == p.width as usize * p.height as usize * 4
                && tiles.insert((p.x, p.y)),
            "invalid or duplicate visual delta tile"
        );
        bytes = bytes
            .checked_add(p.rgba.len())
            .context("visual patch byte overflow")?;
        ensure!(
            bytes <= MAX_VISUAL_PATCH_BYTES && bytes as u64 * 10 <= base.rgba.len() as u64 * 7,
            "visual delta exceeds patch size budget"
        );
        for row in 0..p.height {
            let to = ((p.y + row) as usize * base.width as usize + p.x as usize) * 4;
            let from = row as usize * p.width as usize * 4;
            let len = p.width as usize * 4;
            out.rgba[to..to + len].copy_from_slice(&p.rgba[from..from + len]);
        }
    }
    ensure!(
        raster_hash(&out) == delta.target_raster_sha256,
        "visual delta target raster verification failed"
    );
    ensure!(
        base.rgba
            .chunks_exact(4)
            .zip(out.rgba.chunks_exact(4))
            .filter(|(a, b)| a != b)
            .count() as u64
            == delta.changed_pixels,
        "visual delta changed pixel count mismatch"
    );
    Ok(out)
}
impl PdfEngine {
    /// Compare a pair of PDF page composites at one zoom and produce an
    /// independent sparse raster display patch if suitable. Original and
    /// modified PDF files are both opened read-only and never changed.
    pub fn visual_delta(
        &self,
        original: &Path,
        edited: &Path,
        page: u32,
        width: u32,
    ) -> Result<VisualDeltaResult> {
        let original_stamp = FileStamp::read(original)?;
        let edited_stamp = FileStamp::read(edited)?;
        let base_hash = sha256_file(&original_stamp.path)?;
        let target_hash = sha256_file(&edited_stamp.path)?;
        let mut result = {
            let guard = RUNTIME
                .lock()
                .map_err(|_| anyhow!("PDF runtime lock poisoned"))?;
            let native = guard.as_ref().context("PDFium not initialized")?;
            let a = native
                .engine
                .load_pdf_from_file(&original_stamp.path, None)?;
            let b = native.engine.load_pdf_from_file(&edited_stamp.path, None)?;
            let count_a = a.pages().len();
            let count_b = b.pages().len();
            ensure!(
                count_a >= 0
                    && count_b >= 0
                    && count_a as u32 <= MAX_PAGES
                    && count_b as u32 <= MAX_PAGES,
                "invalid page count"
            );
            if count_a != count_b {
                VisualDeltaResult::FullDisplayFallback {
                    reason: "Page counts differ, use complete edited PDF".into(),
                }
            } else {
                let a = get_page(&a, page)?;
                let b = get_page(&b, page)?;
                let a_info = page_info(page, &a)?;
                let b_info = page_info(page, &b)?;
                if (a_info.width_points - b_info.width_points).abs() > 0.001
                    || (a_info.height_points - b_info.height_points).abs() > 0.001
                    || a_info.rotation_degrees != b_info.rotation_degrees
                {
                    VisualDeltaResult::FullDisplayFallback {
                        reason: "Page size or intrinsic rotation changed".into(),
                    }
                } else {
                    compare_page_rasters(
                        page,
                        &render(&a, width, true)?,
                        &render(&b, width, true)?,
                    )?
                }
            }
        };
        ensure!(
            FileStamp::read(original)? == original_stamp
                && FileStamp::read(edited)? == edited_stamp,
            "PDF changed during visual delta computation"
        );
        if let VisualDeltaResult::Patch { delta } = &mut result {
            delta.base_pdf_sha256 = Some(base_hash);
            delta.target_pdf_sha256 = Some(target_hash);
        }
        Ok(result)
    }
    /// Reconstruct visual output from an independent patch and the original
    /// at the exact recorded resolution. A matching file hash and base raster
    /// digest are mandatory; otherwise use the complete external version.
    pub fn render_visual_delta(
        &self,
        original: &Path,
        delta: &PageVisualDelta,
    ) -> Result<RenderedPage> {
        let stamp = FileStamp::read(original)?;
        let expected = delta
            .base_pdf_sha256
            .as_ref()
            .context("visual patch has no original PDF identity")?;
        ensure!(
            sha256_file(&stamp.path)? == *expected,
            "visual patch original PDF hash mismatch"
        );
        ensure!(
            delta
                .target_pdf_sha256
                .as_ref()
                .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| b.is_ascii_hexdigit())),
            "visual patch missing edited PDF identity"
        );
        let base = self.render_page_shared(&stamp.path, delta.page, delta.width, true)?;
        ensure!(
            FileStamp::read(original)? == stamp,
            "original changed during visual patch rendering"
        );
        apply_visual_delta(&base, delta)
    }
}

#[cfg(test)]
mod visual_tests {
    use super::*;
    #[test]
    fn sparse_patch_roundtrip_and_tamper_rejection() {
        let a = RenderedPage {
            width: 300,
            height: 300,
            rgba: vec![255; 300 * 300 * 4],
        };
        let mut b = a.clone();
        let at = (42 * 300 + 20) * 4;
        b.rgba[at] = 0;
        let VisualDeltaResult::Patch { mut delta } = compare_page_rasters(1, &a, &b).unwrap()
        else {
            panic!("expected sparse patch");
        };
        assert_eq!(delta.changed_pixels, 1);
        assert_eq!(apply_visual_delta(&a, &delta).unwrap().rgba, b.rgba);
        delta.patches[0].rgba[0] ^= 1;
        assert!(apply_visual_delta(&a, &delta).is_err());
    }
    #[test]
    fn visual_delta_fallback_for_large_changes() {
        let a = RenderedPage {
            width: 300,
            height: 300,
            rgba: vec![255; 300 * 300 * 4],
        };
        let b = RenderedPage {
            width: 300,
            height: 300,
            rgba: vec![0; 300 * 300 * 4],
        };
        assert!(matches!(
            compare_page_rasters(1, &a, &b).unwrap(),
            VisualDeltaResult::FullDisplayFallback { .. }
        ));
    }
}

/// Read-only structured extraction of an embedded PDF annotation. A known
/// standard type with mapped geometry can be offered for a user-approved
/// sidecar merge; all other appearances remain in the complete saved version.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EmbeddedAnnotation {
    pub page: u32,
    pub annotation_type: String,
    pub export_kind: Option<AnnotationKind>,
    pub name: Option<String>,
    pub creator: Option<String>,
    pub contents: Option<String>,
    pub selected_text: Option<String>,
    pub color: Option<[u8; 4]>,
    pub rects: Vec<Rect>,
    #[serde(default)]
    pub appearance: AnnotationAppearance,
    #[serde(default)]
    pub metadata_verified: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub metadata_reason: Option<String>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmbeddedAnnotationChange {
    pub original: EmbeddedAnnotation,
    pub edited: EmbeddedAnnotation,
    pub reason: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EmbeddedAnnotationDiff {
    pub compatible_page_geometry: bool,
    pub added_candidates: Vec<EmbeddedAnnotation>,
    pub removed_candidates: Vec<EmbeddedAnnotation>,
    #[serde(default)]
    pub modified_candidates: Vec<EmbeddedAnnotationChange>,
    #[serde(default)]
    pub page_correspondences: Vec<PageCorrespondence>,
    pub requires_review: bool,
    pub keep_full_display: bool,
    pub detail: String,
}
const MAX_EMBEDDED_ANNOTATIONS: usize = 50_000;
/// Only quadrilaterals whose vertices match all four rectangle corners can
/// be faithfully represented by this sidecar. Other appearances stay in the
/// authoritative full edition; do not approximate skewed/diagonal geometry.
fn axis_aligned_quad(q: &PdfQuadPoints) -> bool {
    let points = [
        (q.x1().value, q.y1().value),
        (q.x2().value, q.y2().value),
        (q.x3().value, q.y3().value),
        (q.x4().value, q.y4().value),
    ];
    if points.iter().any(|(x, y)| !x.is_finite() || !y.is_finite()) {
        return false;
    }
    let r = q.to_rect();
    let (l, b, t, h) = (
        r.left().value,
        r.bottom().value,
        r.right().value,
        r.top().value,
    );
    if t - l <= 0.0001 || h - b <= 0.0001 {
        return false;
    }
    let eps = 0.001_f32.min((t - l).min(h - b) * 0.1);
    let mut corners = 0_u8;
    for (x, y) in points {
        let x = if (x - l).abs() <= eps {
            0
        } else if (x - t).abs() <= eps {
            1
        } else {
            return false;
        };
        let y = if (y - b).abs() <= eps {
            0
        } else if (y - h).abs() <= eps {
            1
        } else {
            return false;
        };
        let bit = 1 << (x + 2 * y);
        if corners & bit != 0 {
            return false;
        }
        corners |= bit;
    }
    corners == 15
}
fn read_embedded(
    doc: &PdfDocument<'_>,
    raw: Option<&annotation_metadata::RawAnnotationDocument>,
) -> Result<Vec<EmbeddedAnnotation>> {
    let mut result = Vec::new();
    let allow_text = doc
        .permissions()
        .can_extract_text_and_graphics()
        .unwrap_or(false);
    ensure!(
        doc.pages().len() as u32 <= MAX_DIFF_PAGES,
        "annotation review page budget exceeded"
    );
    for (i, page) in doc.pages().iter().enumerate() {
        let number = i as u32 + 1;
        let annotations = page.annotations();
        let raw_page = raw.and_then(|r| r.pages.get(&number));
        for (index, a) in annotations.iter().enumerate() {
            let metadata = paired_raw(raw_page, index, annotations.len() as usize, &a);
            ensure!(
                result.len() < MAX_EMBEDDED_ANNOTATIONS,
                "too many embedded annotations"
            );
            let export_kind = match a.annotation_type() {
                PdfPageAnnotationType::Highlight => Some(AnnotationKind::Highlight),
                PdfPageAnnotationType::Underline => Some(AnnotationKind::Underline),
                PdfPageAnnotationType::Strikeout => Some(AnnotationKind::Strikeout),
                PdfPageAnnotationType::Square => Some(AnnotationKind::Square),
                PdfPageAnnotationType::Text => Some(AnnotationKind::TextComment),
                _ => None,
            };
            let mut rects = Vec::new();
            let mut native_rects = Vec::new();
            let mut precise_geometry = true;
            if a.has_attachment_points() {
                let points = a.attachment_points();
                let count = points.len();
                if count > 10_000 {
                    precise_geometry = false;
                }
                for quad in points.iter().take(10_000) {
                    if !axis_aligned_quad(&quad) {
                        precise_geometry = false;
                        continue;
                    }
                    let rect = quad.to_rect();
                    if let Ok(normalized) = pdf_to_normalized(&page, rect) {
                        rects.push(normalized);
                        native_rects.push(rect);
                    } else {
                        precise_geometry = false;
                    }
                }
                if rects.len() != count {
                    precise_geometry = false;
                }
            } else if matches!(
                export_kind,
                Some(
                    AnnotationKind::Highlight
                        | AnnotationKind::Underline
                        | AnnotationKind::Strikeout
                )
            ) {
                // A text-markup annotation with no quad points has no precise
                // selection geometry. Its bounding box alone is not faithful.
                precise_geometry = false;
            }
            if rects.is_empty() {
                if let Ok(rect) = a.bounds() {
                    if let Ok(normalized) = pdf_to_normalized(&page, rect) {
                        rects.push(normalized);
                        native_rects.push(rect);
                    }
                }
            }
            let selected_text = if allow_text
                && precise_geometry
                && matches!(
                    export_kind,
                    Some(
                        AnnotationKind::Highlight
                            | AnnotationKind::Underline
                            | AnnotationKind::Strikeout
                    )
                ) {
                let text = page.text()?;
                ensure!(
                    text.len() >= 0 && (text.len() as usize) <= MAX_PAGE_TEXT,
                    "PDF text extraction limit"
                );
                let mut found = String::new();
                for rect in native_rects {
                    let s = text.inside_rect(rect);
                    if !s.trim().is_empty() {
                        if !found.is_empty() {
                            found.push('\n');
                        }
                        ensure!(
                            found.len().saturating_add(s.len()) <= 64 * 1024,
                            "annotation selected text exceeds size limit"
                        );
                        found.push_str(&s);
                    }
                }
                if found.is_empty() {
                    None
                } else {
                    Some(found)
                }
            } else {
                None
            };
            result.push(EmbeddedAnnotation {
                page: i as u32 + 1,
                annotation_type: format!("{:?}", a.annotation_type()),
                export_kind: if rects.is_empty()
                    || !precise_geometry
                    || !metadata.is_some_and(|m| {
                        m.visible && m.metadata_reason.is_none() && m.appearance.supported()
                    }) {
                    None
                } else {
                    export_kind
                },
                name: metadata.and_then(|m| m.name.clone()),
                creator: metadata.and_then(|m| m.creator.clone()),
                contents: metadata.and_then(|m| m.contents.clone()),
                selected_text: if metadata.is_some_and(|m| m.visible) {
                    selected_text
                } else {
                    None
                },
                color: metadata.and_then(|m| m.color),
                rects,
                appearance: metadata
                    .map(|m| m.appearance.clone())
                    .unwrap_or(AnnotationAppearance::Unverified),
                metadata_verified: metadata.is_some(),
                metadata_reason: metadata
                    .and_then(|m| m.metadata_reason.clone())
                    .or_else(|| {
                        metadata.is_none().then(|| {
                            "Native annotation and independent dictionary could not be paired"
                                .into()
                        })
                    }),
            });
        }
    }
    Ok(result)
}
struct MappedAnnotationDiff {
    added: Vec<(usize, EmbeddedAnnotation)>,
    removed: Vec<EmbeddedAnnotation>,
    modified: Vec<EmbeddedAnnotationChange>,
    unresolved_pages: std::collections::HashSet<u32>,
    duplicate_edited_names: std::collections::HashSet<(u32, String)>,
}
fn mapped_annotation_diff(
    original: Vec<EmbeddedAnnotation>,
    edited: Vec<EmbeddedAnnotation>,
    links: &[PageCorrespondence],
) -> Result<MappedAnnotationDiff> {
    use std::collections::{BTreeMap, HashMap, HashSet};
    let map = links
        .iter()
        .map(|p| (p.edited_page, p.original_page))
        .collect::<HashMap<_, _>>();
    let original_mapped = links
        .iter()
        .map(|p| p.original_page)
        .collect::<HashSet<_>>();
    let mut old_used = vec![false; original.len()];
    let mut new_used = vec![false; edited.len()];
    // Match exact structured metadata as a multiset on aligned ORIGINAL page.
    let mut exact = BTreeMap::<String, Vec<usize>>::new();
    for (i, a) in original.iter().enumerate() {
        if original_mapped.contains(&a.page) {
            exact.entry(serde_json::to_string(a)?).or_default().push(i);
        }
    }
    for (i, a) in edited.iter().enumerate() {
        let Some(page) = map.get(&a.page) else {
            continue;
        };
        let mut normalized = a.clone();
        normalized.page = *page;
        if let Some(bucket) = exact.get_mut(&serde_json::to_string(&normalized)?) {
            if let Some(j) = bucket.pop() {
                old_used[j] = true;
                new_used[i] = true;
            }
        }
    }
    // Stable unique /NM identifies an existing annotation changed by a
    // different editor. Never treat arbitrary unnamed edits as new additions.
    let mut old_names = HashMap::<(u32, String), Vec<usize>>::new();
    let mut new_names = HashMap::<(u32, String), Vec<usize>>::new();
    for (i, a) in original.iter().enumerate() {
        if original_mapped.contains(&a.page) {
            if let Some(name) = a.name.as_ref().filter(|s| !s.is_empty()) {
                old_names.entry((a.page, name.clone())).or_default().push(i);
            }
        }
    }
    for (i, a) in edited.iter().enumerate() {
        if let Some(page) = map.get(&a.page) {
            if let Some(name) = a.name.as_ref().filter(|s| !s.is_empty()) {
                new_names.entry((*page, name.clone())).or_default().push(i);
            }
        }
    }
    let duplicate_edited_names = new_names
        .iter()
        .filter(|(_, ids)| ids.len() != 1)
        .map(|(k, _)| k.clone())
        .collect();
    let mut modified = Vec::new();
    for (key, ids) in &old_names {
        if let ([old], Some([new])) = (ids.as_slice(), new_names.get(key).map(Vec::as_slice)) {
            if !old_used[*old] && !new_used[*new] {
                old_used[*old] = true;
                new_used[*new] = true;
                modified.push(EmbeddedAnnotationChange{original:original[*old].clone(),edited:edited[*new].clone(),reason:"Same unique annotation /NM on an unchanged-content page, but metadata differs; preserve both editions and do not overwrite.".into()});
            }
        }
    }
    modified.sort_by(|a, b| {
        (a.edited.page, a.edited.name.as_deref()).cmp(&(b.edited.page, b.edited.name.as_deref()))
    });
    let mut removed = Vec::new();
    let mut unresolved_pages = HashSet::new();
    for (i, a) in original.into_iter().enumerate() {
        if !old_used[i] {
            if original_mapped.contains(&a.page) {
                unresolved_pages.insert(a.page);
            }
            removed.push(a);
        }
    }
    let added = edited
        .into_iter()
        .enumerate()
        .filter(|(i, _)| !new_used[*i])
        .collect();
    Ok(MappedAnnotationDiff {
        added,
        removed,
        modified,
        unresolved_pages,
        duplicate_edited_names,
    })
}
impl PdfEngine {
    pub fn embedded_annotations(&self, path: &Path) -> Result<Vec<EmbeddedAnnotation>> {
        let raw = annotation_metadata::read(path);
        self.with_document(path, |doc| read_embedded(doc, raw.as_ref().ok()))
    }
    fn compare_annotations_for_report(
        &self,
        original: &Path,
        edited: &Path,
        diff: &PdfDiffReport,
    ) -> Result<MappedAnnotationDiff> {
        if diff.class == DiffClass::IdenticalBytes {
            return Ok(MappedAnnotationDiff {
                added: vec![],
                removed: vec![],
                modified: vec![],
                unresolved_pages: Default::default(),
                duplicate_edited_names: Default::default(),
            });
        }
        // No expensive/unbounded annotation walk on oversized documents:
        // retain full edition, report lack of proof.
        if diff.original_pages.is_some_and(|n| n > MAX_DIFF_PAGES)
            || diff.edited_pages.is_some_and(|n| n > MAX_DIFF_PAGES)
        {
            return Ok(MappedAnnotationDiff {
                added: vec![],
                removed: vec![],
                modified: vec![],
                unresolved_pages: Default::default(),
                duplicate_edited_names: Default::default(),
            });
        }
        let a = self.embedded_annotations(original)?;
        let b = self.embedded_annotations(edited)?;
        mapped_annotation_diff(a, b, &diff.page_correspondences)
    }
    /// Review-only comparison using unique, unchanged sampled content pages.
    /// Different page ordinals may be mapped; ambiguous pages remain in the
    /// exact external edition. No annotations are deleted automatically.
    pub fn compare_embedded_annotations(
        &self,
        original: &Path,
        edited: &Path,
    ) -> Result<EmbeddedAnnotationDiff> {
        let diff = self.classify_external_edit(original, edited)?;
        let mapped = self.compare_annotations_for_report(original, edited, &diff)?;
        ensure!(
            sha256_file(original)? == diff.original_sha256
                && sha256_file(edited)? == diff.edited_sha256,
            "PDF changed during annotation comparison"
        );
        let compatible = diff.class == DiffClass::IdenticalBytes
            || (diff.original_pages == diff.edited_pages
                && diff
                    .original_pages
                    .is_some_and(|n| n as usize == diff.page_correspondences.len())
                && diff
                    .page_correspondences
                    .iter()
                    .all(|p| p.original_page == p.edited_page));
        Ok(EmbeddedAnnotationDiff{compatible_page_geometry:compatible,
            added_candidates:mapped.added.into_iter().map(|(_,a)|a).collect(),removed_candidates:mapped.removed,
            modified_candidates:mapped.modified,page_correspondences:diff.page_correspondences,
            requires_review:diff.keep_full_display,keep_full_display:diff.keep_full_display,
            detail:"Unique same-content page mapping and metadata evidence only; full external PDF remains authoritative. Existing edits/removals require explicit review and are never auto-merged.".into()})
    }
}
/// A reviewable external-edit reconciliation record. The complete external
/// edition remains authoritative; candidates are not a proof of equivalent
/// appearance, and removed/modified annotations must never be auto-deleted.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnnotationMergeCandidate {
    pub id: String,
    pub embedded: EmbeddedAnnotation,
    /// Mapped original page, absent for changed/ambiguous base content.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub original_page: Option<u32>,
    /// Present only for a supported standard annotation with an
    /// explicit color and unchanged sampled page content.
    pub import: Option<ExportAnnotation>,
    pub reason: String,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AnnotationMergePlan {
    pub original_sha256: String,
    pub edited_sha256: String,
    pub candidates: Vec<AnnotationMergeCandidate>,
    pub removed_for_review: Vec<EmbeddedAnnotation>,
    #[serde(default)]
    pub modified_for_review: Vec<EmbeddedAnnotationChange>,
    #[serde(default)]
    pub page_correspondences: Vec<PageCorrespondence>,
    #[serde(default)]
    pub unmatched_original_pages: Vec<u32>,
    #[serde(default)]
    pub unmatched_edited_pages: Vec<u32>,
    pub keep_full_display: bool,
    pub diff_class: DiffClass,
}
impl PdfEngine {
    /// Two-phase explicit review. Additions may be recovered from uniquely
    /// unchanged-content pages even when other pages changed or moved.
    /// Existing annotation updates/removals, ambiguous pages and unsupported
    /// APs remain in the full edited edition and are never auto-deleted.
    pub fn plan_annotation_merge(
        &self,
        original: &Path,
        edited: &Path,
    ) -> Result<AnnotationMergePlan> {
        let diff = self.classify_external_edit(original, edited)?;
        let mapped = self.compare_annotations_for_report(original, edited, &diff)?;
        ensure!(
            sha256_file(original)? == diff.original_sha256
                && sha256_file(edited)? == diff.edited_sha256,
            "PDF changed during annotation review"
        );
        let pages = diff
            .page_correspondences
            .iter()
            .map(|p| (p.edited_page, p))
            .collect::<std::collections::HashMap<_, _>>();
        let mut candidates = Vec::new();
        for (i, embedded) in mapped.added {
            let correspondence = pages.get(&embedded.page).copied();
            let original_page = correspondence.map(|p| p.original_page);
            let id = format!(
                "{:x}",
                Sha256::digest(serde_json::to_vec(&(
                    &diff.original_sha256,
                    &diff.edited_sha256,
                    i,
                    original_page,
                    &embedded
                ))?)
            );
            let (import, reason) = if let Some(link) = correspondence {
                if !link.annotation_metadata_verified || !embedded.metadata_verified {
                    (None,"Independent/native annotation metadata incomplete on this page; full edited edition retained".into())
                } else if mapped.unresolved_pages.contains(&link.original_page) {
                    (None,"Unmatched existing annotation(s) on mapped page make additions ambiguous; full edition retained".into())
                } else if embedded.name.as_ref().is_some_and(|n| {
                    mapped
                        .duplicate_edited_names
                        .contains(&(link.original_page, n.clone()))
                }) {
                    (
                        None,
                        "Duplicate annotation /NM makes identity ambiguous".into(),
                    )
                } else if let (Some(kind), Some(color)) = (embedded.export_kind, embedded.color) {
                    let supported = !embedded.rects.is_empty()
                        && (embedded.rects.len() == 1
                            || matches!(
                                kind,
                                AnnotationKind::Highlight
                                    | AnnotationKind::Underline
                                    | AnnotationKind::Strikeout
                            ));
                    if !supported {
                        (
                            None,
                            "Unsupported multi-region geometry; full edited edition retained"
                                .into(),
                        )
                    } else {
                        let reason=match &embedded.appearance{
                            AnnotationAppearance::StandardDefault=>format!("Review standard addition: edited page {} maps to original page {}.",link.edited_page,link.original_page),
                            AnnotationAppearance::SimpleVector{..}=>format!("Review declared standard geometry/color from vector AP: edited page {} maps to original page {}; exact external appearance retained.",link.edited_page,link.original_page),
                            _=>"Unsupported appearance".into()
                        };
                        (
                            Some(ExportAnnotation {
                                kind,
                                color,
                                anchor: PdfAnchor::from_rects(
                                    link.original_page,
                                    embedded.rects.clone(),
                                    embedded.selected_text.clone(),
                                )?,
                                comment: embedded.contents.clone(),
                            }),
                            reason,
                        )
                    }
                } else {
                    let detail = embedded
                        .metadata_reason
                        .clone()
                        .or_else(|| match &embedded.appearance {
                            AnnotationAppearance::Unsupported { reason } => Some(reason.clone()),
                            _ => None,
                        })
                        .unwrap_or_else(|| "Unsupported kind, geometry or declared color".into());
                    (
                        None,
                        format!("{detail}; preserved in complete edited edition"),
                    )
                }
            } else {
                (None,"Edited page has no unique unchanged-content correspondence; complete edited edition retained".into())
            };
            candidates.push(AnnotationMergeCandidate {
                id,
                embedded,
                original_page,
                import,
                reason,
            });
        }
        Ok(AnnotationMergePlan {
            original_sha256: diff.original_sha256,
            edited_sha256: diff.edited_sha256,
            candidates,
            removed_for_review: mapped.removed,
            modified_for_review: mapped.modified,
            page_correspondences: diff.page_correspondences,
            unmatched_original_pages: diff.unmatched_original_pages,
            unmatched_edited_pages: diff.unmatched_edited_pages,
            keep_full_display: diff.keep_full_display,
            diff_class: diff.class,
        })
    }
    /// Recompute the review plan from the exact files; resolve only user
    /// selected IDs. This does not write to either PDF or to the library.
    /// Caller must store returned records atomically, deduplicating IDs.
    pub fn confirm_annotation_merge(
        &self,
        original: &Path,
        edited: &Path,
        original_sha256: &str,
        edited_sha256: &str,
        selected: &[String],
    ) -> Result<Vec<(String, ExportAnnotation)>> {
        ensure!(
            !selected.is_empty() && selected.len() <= 20_000,
            "expected explicit selected annotation IDs"
        );
        let plan = self.plan_annotation_merge(original, edited)?;
        ensure!(
            plan.original_sha256 == original_sha256 && plan.edited_sha256 == edited_sha256,
            "PDF edition changed after review"
        );
        let mut ids = std::collections::HashSet::new();
        let mut available = plan
            .candidates
            .into_iter()
            .map(|c| (c.id, c.import))
            .collect::<std::collections::HashMap<_, _>>();
        let mut out = Vec::new();
        for id in selected {
            ensure!(ids.insert(id), "duplicate selected annotation ID");
            let annotation = available
                .remove(id)
                .flatten()
                .context("selected annotation is missing or unsupported")?;
            out.push((id.clone(), annotation));
        }
        Ok(out)
    }
}
