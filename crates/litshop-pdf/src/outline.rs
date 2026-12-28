//! Bounded native PDFium bookmark traversal, local navigation only.
//! No action is executed, and external URI/file/action payloads are never read.
use super::*;
use crate::viewport::{ViewportCancellation, ViewportSource};
use anyhow::bail;
use pdfium_render::prelude::PdfiumLibraryBindingsAccessor;
use pdfium_render::prelude::{
    PdfiumLibraryBindings, FPDF_BOOKMARK, FPDF_DEST, FPDF_DOCUMENT, FPDF_FILEACCESS, FPDF_PAGE,
};
use std::{
    collections::HashSet,
    io::{Seek, SeekFrom},
    os::raw::{c_int, c_uchar, c_ulong, c_void},
};

pub const OUTLINE_MAX_NODES: u32 = 10_000;
pub const OUTLINE_MAX_DEPTH: u16 = 64;
const TITLE_MAX_BYTES: usize = 4096; // native UTF16 bytes before allocation
const TITLE_TOTAL_MAX_BYTES: usize = 4 * 1024 * 1024;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct OutlineLimits {
    pub max_nodes: u32,
    pub max_depth: u16,
}
impl Default for OutlineLimits {
    fn default() -> Self {
        Self {
            max_nodes: OUTLINE_MAX_NODES,
            max_depth: OUTLINE_MAX_DEPTH,
        }
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OutlineView {
    Unspecified,
    Position,
    FitPage,
    FitWidth,
    FitHeight,
    FitRectangle,
    FitBounds,
    FitBoundsWidth,
    FitBoundsHeight,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OutlineInertReason {
    NoDestination,
    InvalidLocalDestination,
    ExternalDocument,
    ExternalUri,
    Launch,
    UnsupportedAction,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum OutlineDestination {
    Local {
        page: u32,
        view: OutlineView,
        point: Option<[f32; 2]>,
        rect: Option<Rect>,
        zoom: Option<f32>,
    },
    Inert {
        reason: OutlineInertReason,
    },
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OutlineEntry {
    pub id: u32,
    pub parent: Option<u32>,
    pub depth: u16,
    pub title: Option<String>,
    pub title_omitted: bool,
    pub destination: OutlineDestination,
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OutlineIssue {
    NodeLimit,
    DepthLimit,
    CycleOrDuplicate,
    TitleOmitted,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PdfOutline {
    pub source: ViewportSource,
    pub entries: Vec<OutlineEntry>,
    pub complete: bool,
    pub issues: Vec<OutlineIssue>,
}

struct ReadContext {
    file: Mutex<File>,
    len: u64,
    cancel: Option<ViewportCancellation>,
}
/// PDFium supplies a writable buffer of size requested and the pointer passed
/// by the caller. File and callback context outlive the document guard.
/// No native path string (supports Windows Unicode paths), no source writes.
unsafe extern "C" fn get_block(
    param: *mut c_void,
    position: c_ulong,
    buf: *mut c_uchar,
    size: c_ulong,
) -> c_int {
    if param.is_null() || buf.is_null() || size == 0 {
        return 0;
    }
    let ctx = unsafe { &*(param.cast::<ReadContext>()) };
    if ctx
        .cancel
        .as_ref()
        .is_some_and(ViewportCancellation::is_cancelled)
    {
        return 0;
    }
    let offset = position as u64;
    let len = size as u64;
    if offset.checked_add(len).is_none_or(|end| end > ctx.len) {
        return 0;
    }
    let Ok(n) = usize::try_from(size) else {
        return 0;
    };
    if n > isize::MAX as usize {
        return 0;
    }
    let Ok(mut file) = ctx.file.lock() else {
        return 0;
    };
    // SAFETY: PDFium's callback contract provides a writable buffer of
    // exactly size bytes, checked against usize/isize and source extent.
    let out = unsafe { std::slice::from_raw_parts_mut(buf, n) };
    if file.seek(SeekFrom::Start(offset)).is_err() || file.read_exact(out).is_err() {
        return 0;
    }
    1
}
struct NativeDoc<'a> {
    b: &'a dyn PdfiumLibraryBindings,
    handle: FPDF_DOCUMENT,
}
impl Drop for NativeDoc<'_> {
    fn drop(&mut self) {
        unsafe { self.b.FPDF_CloseDocument(self.handle) }
    }
}
struct NativePage<'a> {
    b: &'a dyn PdfiumLibraryBindings,
    handle: FPDF_PAGE,
}
impl Drop for NativePage<'_> {
    fn drop(&mut self) {
        unsafe { self.b.FPDF_ClosePage(self.handle) }
    }
}
fn cancelled(cancel: Option<&ViewportCancellation>) -> Result<()> {
    ensure!(
        !cancel.is_some_and(ViewportCancellation::is_cancelled),
        "PDF outline cancelled"
    );
    Ok(())
}
fn issue(list: &mut Vec<OutlineIssue>, i: OutlineIssue) {
    if !list.contains(&i) {
        list.push(i);
    }
}
fn read_title(
    b: &dyn PdfiumLibraryBindings,
    bookmark: FPDF_BOOKMARK,
    remaining: &mut usize,
) -> (Option<String>, bool) {
    // Wrapper title() allocates the entire reported size before checking.
    // Query native length and enforce bounds before allocation.
    let n = unsafe { b.FPDFBookmark_GetTitle(bookmark, std::ptr::null_mut(), 0) };
    if n == 0 {
        return (None, false);
    }
    let Ok(n) = usize::try_from(n) else {
        return (None, true);
    };
    if n > TITLE_MAX_BYTES || n % 2 != 0 || n < 2 || n > *remaining {
        return (None, true);
    }
    let mut bytes = vec![0u8; n];
    let got = unsafe { b.FPDFBookmark_GetTitle(bookmark, bytes.as_mut_ptr().cast(), n as c_ulong) };
    if got as usize != n || bytes[n - 2..] != [0, 0] {
        return (None, true);
    }
    let units = bytes[..n - 2]
        .chunks_exact(2)
        .map(|p| u16::from_le_bytes([p[0], p[1]]))
        .collect::<Vec<_>>();
    let Ok(mut title) = String::from_utf16(&units) else {
        return (None, true);
    };
    // Titles are inert display text. Do not expose obvious URL credentials
    // even if a malformed source repeats them in the display title itself.
    if title.contains("://") && (title.contains('@') || title.contains('?')) {
        return (None, true);
    }
    title = title
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    if title.len() > *remaining {
        return (None, true);
    }
    *remaining -= title.len();
    if title.trim().is_empty() {
        (None, false)
    } else {
        (Some(title), false)
    }
}
fn valid_coord(n: f32) -> bool {
    n.is_finite() && n.abs() <= 1_000_000.
}
/// Map complete native point/rectangle to normalized visible top-left canvas
/// using the same PDFium PageToDevice transform and virtual geometry scale as
/// existing selection/annotation conversion. Never guess missing axes.
fn point(page: &NativePage<'_>, x: f32, y: f32) -> Option<[f32; 2]> {
    if !valid_coord(x) || !valid_coord(y) {
        return None;
    }
    let (w, h) = unsafe {
        (
            page.b.FPDF_GetPageWidthF(page.handle),
            page.b.FPDF_GetPageHeightF(page.handle),
        )
    };
    if !w.is_finite() || !h.is_finite() || w <= 0. || h <= 0. {
        return None;
    }
    let scale = 10_000. / w.max(h) as f64;
    let w = (w as f64 * scale).round().max(1.) as i32;
    let h = (h as f64 * scale).round().max(1.) as i32;
    let (mut px, mut py) = (0, 0);
    if unsafe {
        page.b.FPDF_PageToDevice(
            page.handle,
            0,
            0,
            w,
            h,
            0,
            x as f64,
            y as f64,
            &mut px,
            &mut py,
        )
    } == 0
    {
        return None;
    }
    if px < -1 || py < -1 || px > w + 1 || py > h + 1 {
        return None;
    }
    Some([
        (px as f32 / w as f32).clamp(0., 1.),
        (py as f32 / h as f32).clamp(0., 1.),
    ])
}
fn rect(page: &NativePage<'_>, p: [f32; 4]) -> Option<Rect> {
    let [left, bottom, right, top] = p;
    if !(left < right && bottom < top) {
        return None;
    }
    let mut out = [1.0f32, 1., 0., 0.];
    for (x, y) in [(left, bottom), (left, top), (right, bottom), (right, top)] {
        let [x, y] = point(page, x, y)?;
        out = [out[0].min(x), out[1].min(y), out[2].max(x), out[3].max(y)];
    }
    if validate_rect(out).is_ok() {
        Some(out)
    } else {
        None
    }
}
fn inert(reason: OutlineInertReason) -> OutlineDestination {
    OutlineDestination::Inert { reason }
}
fn local_destination(doc: &NativeDoc<'_>, dest: FPDF_DEST, page_count: u32) -> OutlineDestination {
    if dest.is_null() {
        return inert(OutlineInertReason::InvalidLocalDestination);
    }
    let index = unsafe { doc.b.FPDFDest_GetDestPageIndex(doc.handle, dest) };
    if index < 0 || index as u32 >= page_count {
        return inert(OutlineInertReason::InvalidLocalDestination);
    }
    let ordinal = index as u32 + 1;
    let mut count = 0 as c_ulong;
    let mut params = [0f32; 4];
    let mode = unsafe {
        doc.b
            .FPDFDest_GetView(dest, &mut count, params.as_mut_ptr())
    };
    // Public PDFium fpdf_doc.h constants. Unknown/malformed view modes
    // do not change verified page identity or fabricate coordinates.
    let view = match (mode, count) {
        (1, 3) => OutlineView::Position,
        (2, 0) => OutlineView::FitPage,
        (3, 0 | 1) => OutlineView::FitWidth,
        (4, 0 | 1) => OutlineView::FitHeight,
        (5, 4) => OutlineView::FitRectangle,
        (6, 0) => OutlineView::FitBounds,
        (7, 0 | 1) => OutlineView::FitBoundsWidth,
        (8, 0 | 1) => OutlineView::FitBoundsHeight,
        _ => OutlineView::Unspecified,
    };
    let mut normalized_point = None;
    let mut normalized_rect = None;
    let mut zoom = None;
    if matches!(view, OutlineView::Position | OutlineView::FitRectangle) {
        let handle = unsafe { doc.b.FPDF_LoadPage(doc.handle, index) };
        if !handle.is_null() {
            let page = NativePage { b: doc.b, handle };
            if view == OutlineView::Position {
                let (mut hx, mut hy, mut hz) = (0, 0, 0);
                let (mut x, mut y, mut z) = (0f32, 0f32, 0f32);
                if unsafe {
                    doc.b.FPDFDest_GetLocationInPage(
                        dest, &mut hx, &mut hy, &mut hz, &mut x, &mut y, &mut z,
                    )
                } != 0
                {
                    if hx != 0 && hy != 0 {
                        normalized_point = point(&page, x, y);
                    }
                    if hz != 0 && z.is_finite() && z > 0. && z <= 64. {
                        zoom = Some(z);
                    }
                }
            } else {
                normalized_rect = rect(&page, params);
            }
        }
    }
    OutlineDestination::Local {
        page: ordinal,
        view,
        point: normalized_point,
        rect: normalized_rect,
        zoom,
    }
}
fn destination(
    doc: &NativeDoc<'_>,
    bookmark: FPDF_BOOKMARK,
    page_count: u32,
) -> OutlineDestination {
    let action = unsafe { doc.b.FPDFBookmark_GetAction(bookmark) };
    if action.is_null() {
        let dest = unsafe { doc.b.FPDFBookmark_GetDest(doc.handle, bookmark) };
        if dest.is_null() {
            inert(OutlineInertReason::NoDestination)
        } else {
            local_destination(doc, dest, page_count)
        }
    } else {
        // PDFium public action constants. For a bookmark with any nonlocal
        // action never inspect URI/file/launch parameters, never fall back
        // to a competing direct Dest, never invoke an external handler.
        match unsafe { doc.b.FPDFAction_GetType(action) } {
            1 => local_destination(
                doc,
                unsafe { doc.b.FPDFAction_GetDest(doc.handle, action) },
                page_count,
            ),
            2 | 5 => inert(OutlineInertReason::ExternalDocument),
            3 => inert(OutlineInertReason::ExternalUri),
            4 => inert(OutlineInertReason::Launch),
            _ => inert(OutlineInertReason::UnsupportedAction),
        }
    }
}
impl PdfEngine {
    /// Native source outline, pre-order hierarchy; no invented bookmarks.
    /// Per-operation exact source SHA/size and source page count checked;
    /// cancellation during complete hashes, callback reads and between nodes.
    /// The global native lock covers raw PDFium lifetimes; no action execution.
    pub fn read_outline(
        &self,
        path: &Path,
        source: &ViewportSource,
        limits: OutlineLimits,
        cancel: Option<&ViewportCancellation>,
    ) -> Result<PdfOutline> {
        ensure!(
            (1..=OUTLINE_MAX_NODES).contains(&limits.max_nodes)
                && (1..=OUTLINE_MAX_DEPTH).contains(&limits.max_depth),
            "invalid outline limits"
        );
        ensure!(
            (1..=MAX_PAGES).contains(&source.page_count),
            "invalid outline source page count"
        );
        cancelled(cancel)?;
        let before = crate::index_read::check_source(path, &source.sha256, source.bytes, cancel)?;
        let len = c_ulong::try_from(source.bytes)
            .context("PDF source exceeds native custom reader address range")?;
        let context = Box::new(ReadContext {
            file: Mutex::new(File::open(&before.path)?),
            len: source.bytes,
            cancel: cancel.cloned(),
        });
        let mut access = Box::new(FPDF_FILEACCESS {
            m_FileLen: len,
            m_GetBlock: Some(get_block),
            m_Param: (&*context as *const ReadContext).cast_mut().cast(),
        });
        let (entries, issues) = {
            let runtime = RUNTIME
                .lock()
                .map_err(|_| anyhow!("PDF runtime lock poisoned"))?;
            let b = runtime
                .as_ref()
                .context("PDFium runtime not initialized")?
                .engine
                .bindings();
            cancelled(cancel)?;
            let handle = unsafe { b.FPDF_LoadCustomDocument(&mut *access, None) };
            if handle.is_null() {
                cancelled(cancel)?;
                bail!("cannot open PDF outline source");
            }
            let doc = NativeDoc { b, handle };
            cancelled(cancel)?;
            let count = unsafe { b.FPDF_GetPageCount(handle) };
            ensure!(
                count > 0 && count as u32 == source.page_count,
                "exact outline page count differs"
            );
            let mut entries = Vec::new();
            let mut issues = Vec::new();
            let mut visited = HashSet::new();
            let first = unsafe { b.FPDFBookmark_GetFirstChild(handle, std::ptr::null_mut()) };
            let mut stack = Vec::<(FPDF_BOOKMARK, Option<u32>, u16)>::new();
            if !first.is_null() {
                stack.push((first, None, 0));
            }
            let mut title_budget = TITLE_TOTAL_MAX_BYTES;
            while let Some((bookmark, parent, depth)) = stack.pop() {
                cancelled(cancel)?;
                if entries.len() >= limits.max_nodes as usize {
                    issue(&mut issues, OutlineIssue::NodeLimit);
                    break;
                }
                if !visited.insert(bookmark as usize) {
                    issue(&mut issues, OutlineIssue::CycleOrDuplicate);
                    continue;
                }
                let id = entries.len() as u32;
                let (title, title_omitted) = read_title(b, bookmark, &mut title_budget);
                if title_omitted {
                    issue(&mut issues, OutlineIssue::TitleOmitted);
                }
                let destination = destination(&doc, bookmark, source.page_count);
                entries.push(OutlineEntry {
                    id,
                    parent,
                    depth,
                    title,
                    title_omitted,
                    destination,
                });
                let sibling = unsafe { b.FPDFBookmark_GetNextSibling(handle, bookmark) };
                if !sibling.is_null() {
                    stack.push((sibling, parent, depth));
                }
                let child = unsafe { b.FPDFBookmark_GetFirstChild(handle, bookmark) };
                if !child.is_null() {
                    if depth + 1 >= limits.max_depth {
                        issue(&mut issues, OutlineIssue::DepthLimit);
                    } else {
                        stack.push((child, Some(id), depth + 1));
                    }
                }
            }
            (entries, issues)
        }; // doc closed before callback context/access freed
        let after = crate::index_read::check_source(path, &source.sha256, source.bytes, cancel)?;
        ensure!(
            before == after,
            "PDF source identity changed during outline read"
        );
        cancelled(cancel)?;
        Ok(PdfOutline {
            source: source.clone(),
            entries,
            complete: issues.is_empty(),
            issues,
        })
    }
}
