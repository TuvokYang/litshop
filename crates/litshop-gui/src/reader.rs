//! The native page renderer keeps one PDFium engine on its own worker thread.
//! GPUI receives only owned bitmaps/text, never a mutable PDF handle.
use anyhow::{Context, Result, anyhow, ensure};
use futures::channel::oneshot;
use gpui::{Bounds, Pixels, Point, RenderImage, ListState, ListAlignment, ListOffset, px};
use image::{Frame, RgbaImage};
use smallvec::smallvec;
use std::{
    cell::Cell,
    env,
    path::PathBuf,
    rc::Rc,
    sync::{Arc, mpsc},
};

/// Normalized visible top-left page coordinates, independent of zoom and DPI.
pub type Rect = [f32; 4];

pub fn normalized_position(bounds: Bounds<Pixels>, point: Point<Pixels>) -> Option<[f32; 2]> {
    let w = f32::from(bounds.size.width);
    let h = f32::from(bounds.size.height);
    if w <= 0.0 || h <= 0.0 {
        return None;
    }
    Some([
        (f32::from(point.x - bounds.origin.x) / w).clamp(0., 1.),
        (f32::from(point.y - bounds.origin.y) / h).clamp(0., 1.),
    ])
}
/// Strict, full-page normalized percentage rectangle. No guessing, clamping,
/// swapping corners, or screen-coordinate interpretation for typed input.
pub fn parse_percent_rect(raw: &str) -> Result<Rect> {
    let parts = raw
        .split(|c: char| c.is_whitespace() || matches!(c, ',' | '，' | ';' | '；'))
        .filter(|p| !p.is_empty())
        .collect::<Vec<_>>();
    ensure!(
        parts.len() == 4,
        "请输入四个百分比坐标：左、上、右、下（如 5,5,70,25）"
    );
    let mut rect = [0f32; 4];
    for (i, text) in parts.into_iter().enumerate() {
        let n = text
            .strip_suffix('%')
            .unwrap_or(text)
            .parse::<f64>()
            .context("坐标必须为数字百分比")?;
        ensure!(
            n.is_finite() && (0.0..=100.0).contains(&n),
            "坐标范围为 0–100%（有限数字）"
        );
        rect[i] = (n / 100.) as f32;
    }
    ensure!(valid_rect(rect), "左 < 右，上 < 下，且范围均在整页之内");
    Ok(rect)
}
pub fn format_percent_rect(rect: Rect) -> String {
    format!(
        "{:.3}, {:.3}, {:.3}, {:.3}",
        rect[0] * 100.,
        rect[1] * 100.,
        rect[2] * 100.,
        rect[3] * 100.
    )
}
/// Keyboard adjustment in normalized coordinates. Movement preserves size;
/// resize changes only the lower-right corner and cannot invert the rectangle.
pub fn adjust_rect(rect: Rect, dx: f32, dy: f32, resize: bool) -> Result<Rect> {
    ensure!(
        valid_rect(rect) && dx.is_finite() && dy.is_finite(),
        "无效矩形或调整值"
    );
    let next = if resize {
        [
            rect[0],
            rect[1],
            (rect[2] + dx).clamp((rect[0] + 0.002).min(rect[2]), 1.),
            (rect[3] + dy).clamp((rect[1] + 0.002).min(rect[3]), 1.),
        ]
    } else {
        let dx = dx.clamp(-rect[0], 1. - rect[2]);
        let dy = dy.clamp(-rect[1], 1. - rect[3]);
        [rect[0] + dx, rect[1] + dy, rect[2] + dx, rect[3] + dy].map(|v| v.clamp(0., 1.))
    };
    ensure!(valid_rect(next), "调整后区域无效");
    Ok(next)
}
pub fn drag_rect(a: [f32; 2], b: [f32; 2]) -> Option<Rect> {
    let rect = [
        a[0].min(b[0]),
        a[1].min(b[1]),
        a[0].max(b[0]),
        a[1].max(b[1]),
    ];
    (rect[2] - rect[0] > 0.002 && rect[3] - rect[1] > 0.002).then_some(rect)
}
pub fn valid_rect(rect: Rect) -> bool {
    rect.iter().all(|n| n.is_finite() && *n >= 0. && *n <= 1.)
        && rect[0] < rect[2]
        && rect[1] < rect[3]
}
pub fn rects_from_anchor(anchor: &serde_json::Value) -> Vec<Rect> {
    let precise: Option<Vec<Rect>> = anchor
        .get("rects")
        .and_then(|v| serde_json::from_value(v.clone()).ok());
    if let Some(rects) =
        precise.filter(|r| !r.is_empty() && r.len() <= 10000 && r.iter().all(|x| valid_rect(*x)))
    {
        return rects;
    }
    rect_from_anchor(anchor).into_iter().collect()
}
pub fn rect_from_anchor(anchor: &serde_json::Value) -> Option<Rect> {
    let rect: Rect = serde_json::from_value(anchor.get("rect")?.clone()).ok()?;
    valid_rect(rect).then_some(rect)
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Source {
    pub unit_id: String,
    pub attachment_id: String,
    pub attachment_version: u64,
    pub delta_id: Option<String>,
    pub path: PathBuf,
    pub display_name: String,
    pub sha256: String,
    pub bytes: u64,
}
pub fn parse_reader_page(value:&str,pages:u32)->Result<u32>{
    let page=value.parse::<u32>().map_err(|_|anyhow::anyhow!("页码无效"))?;
    ensure!((1..=pages).contains(&page),"页码超出范围：1–{pages}");
    Ok(page)
}
/// Rebind before creating a sidecar: add_annotation binds the current
/// attachment version. A stale reader must not mark up a replacement version.
pub fn current_annotation_source(source:&Source, manifest:&litshop_core::UnitManifest)->bool {
    if manifest.deleted || manifest.id!=source.unit_id{return false;}
    let Some(attachment)=manifest.attachments.iter().find(|a|
        a.id==source.attachment_id&&a.version==source.attachment_version) else {return false;};
    match source.delta_id.as_deref(){
        None=>attachment.sha256==source.sha256&&attachment.size==source.bytes,
        Some(id)=>manifest.deltas.iter().any(|d|d.id==id&&d.attachment_id==source.attachment_id
            &&d.attachment_version==source.attachment_version&&d.sha256==source.sha256&&d.size==source.bytes),
    }
}
/// The same source predicate is used for sidebar, page overlays and jumps.
pub fn annotation_matches_source(source:&Source, unit:&str, a:&litshop_core::Annotation)->bool {
    unit==source.unit_id&&litshop_core::reader_annotation_scope_matches(a,&source.attachment_id,source.attachment_version,source.delta_id.as_deref())
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
pub enum AnnotationStyle { Highlight, Underline, Strikeout, Region, Comment, Other }
impl AnnotationStyle {
    pub const FILTERS:[Self;5]=[Self::Highlight,Self::Underline,Self::Strikeout,Self::Region,Self::Comment];
    pub const TEXT:[Self;3]=[Self::Highlight,Self::Underline,Self::Strikeout];
    pub fn from_kind(kind:&str)->Self { match kind {
        "highlight"=>Self::Highlight,"underline"=>Self::Underline,"strikeout"=>Self::Strikeout,
        "region"|"square"|"image"=>Self::Region,"comment"|"text"|"note"=>Self::Comment,_=>Self::Other,
    }}
    pub fn kind(self)->&'static str { match self {
        Self::Highlight=>"highlight",Self::Underline=>"underline",Self::Strikeout=>"strikeout",
        Self::Region=>"square",Self::Comment=>"comment",Self::Other=>"other",
    }}
    pub fn icon(self)->&'static str { match self {
        Self::Highlight=>"highlight",Self::Underline=>"underline",Self::Strikeout=>"strikeout",
        Self::Region=>"region",Self::Comment=>"note",Self::Other=>"note",
    }}
    pub fn label(self)->&'static str { match self {
        Self::Highlight=>"reader-highlight",Self::Underline=>"reader.annotation.underline",
        Self::Strikeout=>"reader.annotation.strikeout",Self::Region=>"reader.annotation.region",
        Self::Comment=>"reader-comment",Self::Other=>"reader.annotation.other",
    }}
}
pub const ANNOTATION_COLORS:[(u32,&str);8]=[
    (0xF6CB38,"reader.color.yellow"),(0xFF6666,"reader.color.red"),(0x5FB236,"reader.color.green"),
    (0x2EA8E5,"reader.color.blue"),(0xA28AE5,"reader.color.purple"),(0xE56EEE,"reader.color.pink"),
    (0xF19837,"reader.color.orange"),(0xAAAAAA,"reader.color.gray"),
];
pub fn annotation_color(a:&litshop_core::Annotation)->Option<u32> {
    let hex=a.color.as_deref()?.strip_prefix('#')?;
    if hex.len()!=6 || !hex.bytes().all(|c|c.is_ascii_hexdigit()) {return None;}
    u32::from_str_radix(hex,16).ok()
}
#[derive(Clone,Copy,Debug,Default,Eq,PartialEq)]
pub struct AnnotationFilter {pub style:Option<AnnotationStyle>,pub color:Option<u32>}
impl AnnotationFilter {
    pub fn matches(self,a:&litshop_core::Annotation)->bool {
        self.style.is_none_or(|style|style==AnnotationStyle::from_kind(&a.kind)) &&
            self.color.is_none_or(|color|annotation_color(a)==Some(color))
    }
}
/// Read-only projection of the exact opened PDF source. Never mix units,
/// history or display deltas; visual filters affect navigation, not storage.
pub fn sidebar_annotations<'a>(source:&Source,unit:&str,annotations:&'a [litshop_core::Annotation],query:&str,page:Option<u32>,filter:AnnotationFilter)->Vec<&'a litshop_core::Annotation>{
    let query=query.trim().to_lowercase();
    let mut rows=annotations.iter().filter(|a|{
        annotation_matches_source(source,unit,a) && filter.matches(a) &&
            page.is_none_or(|p|a.page.and_then(|n|n.checked_add(1))==Some(p))&&
            (query.is_empty()||a.text.to_lowercase().contains(&query)||a.comment.to_lowercase().contains(&query))
    }).collect::<Vec<_>>();
    rows.sort_by(|a,b|a.page.unwrap_or(u32::MAX).cmp(&b.page.unwrap_or(u32::MAX)).then_with(||a.id.cmp(&b.id)));
    rows
}
pub fn sidebar_page(a:&litshop_core::Annotation,pages:u32)->Option<u32>{
    a.page?.checked_add(1).filter(|p|*p<=pages)
}
/// Distinct matching annotated pages, strictly before and after the current
/// page. Invalid ordinals and unanchored comments never become destinations.
pub fn sidebar_neighbor_pages(rows: &[&litshop_core::Annotation], pages: u32, current: u32) -> (Option<u32>, Option<u32>) {
    let mut previous = None;
    let mut next = None;
    for a in rows {
        if let Some(page) = sidebar_page(a, pages) {
            if page < current && previous.is_none_or(|p| page > p) { previous = Some(page); }
            if page > current && next.is_none_or(|p| page < p) { next = Some(page); }
        }
    }
    (previous, next)
}
/// The topmost verified normalized region in a stored annotation. Keep a
/// little context above it; invalid or nonvisual anchors jump to page top.
pub fn sidebar_anchor_fraction(a: &litshop_core::Annotation) -> f32 {
    rects_from_anchor(&a.anchor).into_iter().map(|r| r[1]).reduce(f32::min)
        .map(|y| (y - 0.04).clamp(0., 1.)).unwrap_or(0.)
}
#[cfg(test)]
mod sidebar_tests{
    use super::*;
    fn ann(id:&str,page:Option<u32>,delta:serde_json::Value)->litshop_core::Annotation{
        litshop_core::Annotation{id:id.into(),attachment_id:"a".into(),attachment_version:2,kind:"highlight".into(),text:"中文 Alpha".into(),comment:"Résumé".into(),page,timestamp_ms:None,anchor:delta,color:None,relative_path:"unused".into(),sha256:"unused".into(),size:0}
    }
    #[test]
    fn distinct_filtered_neighbor_pages_and_anchor_fraction() {
        let rows = vec![
            ann("first", Some(0), serde_json::json!({"rect":[0.1,0.4,0.8,0.5]})),
            ann("duplicate", Some(0), serde_json::json!({})),
            ann("middle", Some(2), serde_json::json!({"rects":[[0.1,0.7,0.8,0.8],[0.1,0.3,0.8,0.4]]})),
            ann("last", Some(5), serde_json::json!({"rect":[0.8,0.4,0.1,0.5]})),
            ann("unanchored", None, serde_json::json!({})),
            ann("overflow", Some(u32::MAX), serde_json::json!({})),
        ];
        let refs = rows.iter().collect::<Vec<_>>();
        assert_eq!(sidebar_neighbor_pages(&refs, 6, 1), (None, Some(3)));
        assert_eq!(sidebar_neighbor_pages(&refs, 6, 3), (Some(1), Some(6)));
        assert_eq!(sidebar_neighbor_pages(&refs, 5, 3), (Some(1), None));
        assert_eq!(sidebar_neighbor_pages(&refs, 6, 6), (Some(3), None));
        assert_eq!(sidebar_neighbor_pages(&refs[..2], 6, 1), (None, None));
        assert!((sidebar_anchor_fraction(&rows[0]) - 0.36).abs() < 0.0001);
        assert!((sidebar_anchor_fraction(&rows[2]) - 0.26).abs() < 0.0001);
        assert_eq!(sidebar_anchor_fraction(&rows[3]), 0.);
    }
    #[test]
    fn page_submission_is_one_based_and_never_silently_clamped() {
        assert_eq!(parse_reader_page("4",15).unwrap(),4);
        for (value,pages) in [("0",15),("16",15),("",15),("1.2",15),("1",0)] {
            assert!(parse_reader_page(value,pages).is_err());
        }
    }
    #[test]
    fn tools_preserve_color_and_disarm_without_saving_plain_text() {
        let src=Source{unit_id:"u".into(),attachment_id:"a".into(),attachment_version:1,
            delta_id:None,path:PathBuf::new(),display_name:"PDF".into(),sha256:"x".into(),bytes:1};
        let mut reader=Reader::new(src,1,1);
        assert!(!reader.markup_armed);
        reader.annotation_color=0x228844;
        for style in AnnotationStyle::TEXT {
            reader.toggle_markup(style);
            assert!(reader.markup_armed && !reader.select_region);
            assert_eq!(reader.annotation_kind,style.kind());
            assert_eq!(reader.annotation_color,0x228844);
            reader.saved_markup=Some("stable".into());
            let token=reader.selection_token;
            reader.toggle_markup(style);
            assert!(!reader.markup_armed && reader.saved_markup.is_none());
            assert_ne!(reader.selection_token,token);
        }
        reader.toggle_markup(AnnotationStyle::Region);
        assert!(reader.markup_armed && reader.select_region);
        assert_eq!(reader.annotation_kind,"square");
    }
    #[test]
    fn claim_region_is_nonmutating_and_exclusive_of_ordinary_markup() {
        let src=Source{unit_id:"u".into(),attachment_id:"a".into(),attachment_version:1,delta_id:None,path:PathBuf::new(),display_name:"PDF".into(),sha256:"x".into(),bytes:1};
        let mut reader=Reader::new(src,1,1);
        reader.toggle_markup(AnnotationStyle::Region);
        reader.saved_markup=Some("existing annotation".into());
        let token=reader.selection_token;
        reader.toggle_claim_region();
        assert!(reader.claim_region_mode&&reader.select_region&&!reader.markup_armed);
        assert!(reader.saved_markup.is_none());assert_ne!(reader.selection_token,token);
        reader.clear_selection();assert!(reader.claim_region_mode&&reader.select_region&&!reader.markup_armed);
        reader.toggle_markup(AnnotationStyle::Region);
        assert!(!reader.claim_region_mode&&reader.select_region&&reader.markup_armed);
        reader.toggle_claim_region();reader.toggle_claim_region();
        assert!(!reader.claim_region_mode&&!reader.select_region&&!reader.markup_armed);
        reader.source.delta_id=Some("corrected".into());reader.toggle_claim_region();assert!(!reader.claim_region_mode&&!reader.select_region);
    }
    #[test]
    fn stale_reader_cannot_bind_annotation_to_replacement() {
        let mut source=Source{unit_id:"u".into(),attachment_id:"a".into(),attachment_version:2,delta_id:None,path:PathBuf::new(),display_name:"PDF".into(),sha256:"original".into(),bytes:42};
        let mut m:litshop_core::UnitManifest=serde_json::from_value(serde_json::json!({
            "format_version":1,"id":"u","title":"paper","revision":1,"parent_revision":null,
            "attachments":[{"id":"a","version":2,"file_name":"paper.pdf","relative_path":"paper.pdf","sha256":"original","size":42,"media_type":"application/pdf"}],
            "deltas":[{"id":"d","attachment_id":"a","attachment_version":2,"file_name":"display.pdf","relative_path":"display.pdf","sha256":"display","size":43}]
        })).unwrap();
        assert!(current_annotation_source(&source,&m));
        m.attachments[0].version=3;
        assert!(!current_annotation_source(&source,&m));
        m.attachments[0].version=2;
        source.delta_id=Some("d".into());source.sha256="display".into();source.bytes=43;
        assert!(current_annotation_source(&source,&m));
        m.deltas[0].attachment_version=1;
        assert!(!current_annotation_source(&source,&m));
        m.deltas[0].attachment_version=2;m.deleted=true;
        assert!(!current_annotation_source(&source,&m));
    }
    #[test]
    fn kind_color_search_page_intersect_and_navigation_agree() {
        let source=Source{unit_id:"u".into(),attachment_id:"a".into(),attachment_version:2,delta_id:None,path:PathBuf::new(),display_name:"PDF".into(),sha256:String::new(),bytes:0};
        let mut rows=vec![ann("first",Some(0),serde_json::json!({})),ann("second",Some(2),serde_json::json!({})),ann("third",Some(4),serde_json::json!({})),ann("bad-color",Some(6),serde_json::json!({})),ann("wrong-delta",Some(7),serde_json::json!({"delta_id":1}))];
        for row in &mut rows {row.kind="underline".into();row.color=Some("#f6cb38".into());}
        rows[2].kind="strikeout".into();rows[3].color=Some("#F6CB3800".into());
        let filter=AnnotationFilter{style:Some(AnnotationStyle::Underline),color:Some(0xF6CB38)};
        let matching=sidebar_annotations(&source,"u",&rows,"alpha",None,filter);
        assert_eq!(matching.iter().map(|a|a.id.as_str()).collect::<Vec<_>>(),["first","second"]);
        assert_eq!(sidebar_neighbor_pages(&matching,9,2),(Some(1),Some(3)));
        assert_eq!(sidebar_annotations(&source,"u",&rows,"alpha",Some(3),filter).len(),1);
        assert!(sidebar_annotations(&source,"u",&rows,"missing",None,filter).is_empty());
        assert!(!annotation_matches_source(&source,"other",&rows[0]));
        assert!(!annotation_matches_source(&source,"u",&rows[4]));
        assert_eq!(AnnotationStyle::from_kind("image"),AnnotationStyle::Region);
        assert_eq!(annotation_color(&rows[3]),None);
    }
    #[test]
    fn exact_sidebar_filter_scope_search_and_page(){
        let source=Source{unit_id:"u".into(),attachment_id:"a".into(),attachment_version:2,delta_id:None,path:PathBuf::new(),display_name:"PDF".into(),sha256:String::new(),bytes:0};
        let mut rows=vec![ann("c",None,serde_json::json!({})),ann("b",Some(1),serde_json::json!({})),ann("a",Some(0),serde_json::json!({})),
            ann("different-delta",Some(0),serde_json::json!({"delta_id":"d"})),ann("bad-delta",Some(0),serde_json::json!({"delta_id":1})),ann("old-version",Some(0),serde_json::json!({}))];
        rows[5].attachment_version=1;
        let ids=|r:Vec<&litshop_core::Annotation>|r.into_iter().map(|a|a.id.clone()).collect::<Vec<_>>();
        assert_eq!(ids(sidebar_annotations(&source,"u",&rows,"ALPHA",None,Default::default())),vec!["a","b","c"]);
        assert_eq!(ids(sidebar_annotations(&source,"u",&rows,"résumé",Some(2),Default::default())),vec!["b"]);
        assert_eq!(ids(sidebar_annotations(&source,"u",&rows,"中文",Some(1),Default::default())),vec!["a"]);
        assert!(sidebar_annotations(&source,"another",&rows,"",None,Default::default()).is_empty());
        assert!(sidebar_annotations(&source,"u",&rows,"missing",None,Default::default()).is_empty());
        let mut delta=source.clone();delta.delta_id=Some("d".into());
        assert_eq!(ids(sidebar_annotations(&delta,"u",&rows,"",None,Default::default())),vec!["different-delta"]);
        assert_eq!(sidebar_page(&rows[1],2),Some(2));assert_eq!(sidebar_page(&rows[1],1),None);
        assert_eq!(sidebar_page(&rows[0],2),None);
        assert_eq!(sidebar_page(&ann("overflow",Some(u32::MAX),serde_json::json!({})),u32::MAX),None);
    }
}
pub struct PageReply {
    pub page: u32,
    pub pages: u32,
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub text: String,
}
pub struct ViewportReply {
    pub source:litshop_pdf::ViewportSource,
    pub geometry:Vec<litshop_pdf::PageInfo>,
    pub batch:litshop_pdf::ViewportBatch,
    pub focus:u32,
    pub thumbnails:bool,
}
pub enum Job {
    Outline {
        source:Source,
        inspected:litshop_pdf::ViewportSource,
        cancel:litshop_pdf::ViewportCancellation,
    },
    VerifyOutlineNavigation {
        source:Source,
        inspected:litshop_pdf::ViewportSource,
        page:u32,
        cancel:litshop_pdf::ViewportCancellation,
    },
    Viewport {
        source:Source,
        inspected:Option<litshop_pdf::ViewportSource>,
        page:u32,
        width:u32,
        geometry_needed:bool,
        thumbnails:bool,
        cancel:litshop_pdf::ViewportCancellation,
    },
    Select {
        source:Source,
        page: u32,
        rect: Rect,
        start: [f32; 2],
        end: [f32; 2],
        region: bool,
        claim:Option<crate::reader_assistant_selection::PdfClaimRegionRequest>,
        claim_required:bool,
    },
    Export {
        source:Source,
        library_root:PathBuf,
        readonly_view:bool,
        output: PathBuf,
        annotations: Vec<litshop_pdf::ExportAnnotation>,
    },
    Search {
        source:Source,
        query: String,
    },
}
pub enum Reply {
    Outline(litshop_pdf::PdfOutline),
    OutlineNavigation(litshop_pdf::ViewportSource,u32),
    Viewport(ViewportReply),
    Region{anchor:litshop_pdf::PdfAnchor,claim:Option<crate::reader_assistant_selection::PdfClaimRegion>},
    Search(Vec<litshop_pdf::SearchHit>),
    Exported(litshop_pdf::AnnotationExportReport),
}

type Request = (Job, oneshot::Sender<Result<Reply>>);
pub struct Worker {
    tx: mpsc::SyncSender<Request>,
}
impl Worker {
    pub fn start() -> Result<Self> {
        let (tx, rx) = mpsc::sync_channel::<Request>(2);
        std::thread::Builder::new().name("lit-pdf-reader".into()).spawn(move || {
            // Bind lazily so an unavailable PDFium runtime does not prevent all other UI workflows.
            let mut engine = None;
            let mut selection_page = litshop_pdf::VerifiedSelectionPage::default();
            while let Ok((job, answer)) = rx.recv() {
                if answer.is_canceled() { continue; }
                let result = (|| {
                    if engine.is_none() {
                        let configured = env::var_os("LIT_PDFIUM_PATH").map(PathBuf::from);
                        engine = Some(litshop_pdf::PdfEngine::bind(configured.as_deref()).context(
                            "无法载入 PDFium。请安装随程序发布的 pdfium.dll / libpdfium.so，或设置 LIT_PDFIUM_PATH"
                        )?);
                    }
                    let engine = engine.as_ref().expect("engine initialized");
                    match job {
                        Job::Outline{source,inspected,cancel}=>{
                            ensure!(inspected.sha256==source.sha256&&inspected.bytes==source.bytes,"PDF outline source identity differs");
                            Ok(Reply::Outline(engine.read_outline(&source.path,&inspected,litshop_pdf::OutlineLimits::default(),Some(&cancel))?))
                        }
                        Job::VerifyOutlineNavigation{source,inspected,page,cancel}=>{
                            ensure!(inspected.sha256==source.sha256&&inspected.bytes==source.bytes,"PDF outline source identity differs");
                            let actual=engine.inspect_viewport_source(&source.path,&source.sha256,source.bytes,Some(&cancel))?;
                            ensure!(actual==inspected&&(1..=actual.page_count).contains(&page),"PDF outline destination source changed");
                            Ok(Reply::OutlineNavigation(actual,page))
                        }
                        Job::Viewport{source,inspected,page,width,geometry_needed,thumbnails,cancel}=>{
                            let identity=match inspected{Some(v)=>{ensure!(v.sha256==source.sha256&&v.bytes==source.bytes,"PDF viewport identity changed");v},
                                None=>engine.inspect_viewport_source(&source.path,&source.sha256,source.bytes,Some(&cancel))?};
                            let focus=page.clamp(1,identity.page_count);
                            let geometry=if geometry_needed{
                                let first=((focus-1)/512)*512+1;
                                engine.viewport_geometry_range(&source.path,&identity,first,512,Some(&cancel))?.pages
                            }else{vec![]};
                            let mut requests=Vec::new();
                            if thumbnails{
                                for p in focus..=focus.saturating_add(5).min(identity.page_count){
                                    requests.push(litshop_pdf::ViewportPageRequest{page:p,width:150,embedded_annotations:true,include_text:false});
                                }
                            }else{
                                // Reserve text/three native frames from the 64MiB API budget.
                                // The logical page remains at the user zoom; only its sampled raster is bounded.
                                let ratio=geometry.iter().find(|g|g.page==focus).map(|g|g.height_points/g.width_points).unwrap_or(2.).max(0.01);
                                let bounded=((38.*1024.*1024./(12.*ratio)).sqrt().floor() as u32).max(64);
                                requests.push(litshop_pdf::ViewportPageRequest{page:focus,width:width.min(bounded).clamp(64,4096),embedded_annotations:true,include_text:true});
                                // Adjacent page prefetch only where the exact current geometry and remaining peak budget permit.
                                if let Some(g)=geometry.iter().find(|g|g.page==focus.saturating_add(1)){
                                    let requested=width.min(bounded).clamp(64,4096);
                                    let first_bytes=requests[0].width as f64*requests[0].width as f64*ratio as f64*4.;
                                    let next_ratio=(g.height_points/g.width_points) as f64;
                                    let next_bytes=requested as f64*requested as f64*next_ratio*4.;
                                    if first_bytes+3.*next_bytes < 36.*1024.*1024. {
                                        requests.push(litshop_pdf::ViewportPageRequest{page:g.page,width:requested,embedded_annotations:true,include_text:false});
                                    }
                                }
                            }
                            // Extreme portrait pages or missing geometries may exceed the preflight;
                            // retry at lower *raster* scale only. Never substitute a page or ignore hash errors.
                            let mut attempts=0;
                            let batch=loop{
                                match engine.render_viewport_batch(&source.path,&identity,&requests,64*1024*1024,Some(&cancel),|_,_|Ok(())){
                                    Ok(v)=>break v,
                                    Err(e) if !thumbnails && attempts<4 && format!("{e:#}").contains("viewport aggregate exceeds byte budget")=>{
                                        attempts+=1;requests.truncate(1);requests[0].width=(requests[0].width*3/4).max(64);
                                    }
                                    Err(e)=>return Err(e),
                                }
                            };
                            Ok(Reply::Viewport(ViewportReply{source:identity,geometry,batch,focus,thumbnails}))
                        }
                        Job::Select{source,page,rect,start,end,region,claim,claim_required}=>{
                            let claim=match claim{
                                Some(request)=>match request.prepare(&source,page,rect,region){
                                    Ok(prepared)=>Some(prepared),
                                    Err(error) if claim_required=>return Err(error),
                                    Err(_)=>None, // ordinary selection can still render without an evidence receipt
                                },
                                None=>{ensure!(!claim_required,"Missing exact PDF claim preflight");None}
                            };
                            let geometry = if region { litshop_pdf::SelectionGeometry::Region(rect) }
                                else { litshop_pdf::SelectionGeometry::Between(start, end) };
                            let anchor = selection_page.select(engine, &source.path, &source.sha256, source.bytes, page, geometry)?;
                            Ok(Reply::Region{anchor,claim})
                        },
                        Job::Export{source,library_root,readonly_view,output,annotations}=>{
                            let output=crate::pdf_external_ui::export_target(&library_root,output,readonly_view)?;
                            let identity=engine.inspect_viewport_source(&source.path,&source.sha256,source.bytes,None)?;
                            let report=engine.export_annotated_pdf(&source.path,&output,&annotations)?;
                            ensure!(report.original_sha256==source.sha256&&report.output==output&&identity==engine.inspect_viewport_source(&source.path,&source.sha256,source.bytes,None)?,"PDF export source changed");
                            if readonly_view{crate::pdf_external_ui::seal_viewer_export(&report)?;}
                            Ok(Reply::Exported(report))
                        },
                        Job::Search{source,query}=>{
                            let identity=engine.inspect_viewport_source(&source.path,&source.sha256,source.bytes,None)?;
                            let hits=engine.search(&source.path,&query)?;
                            ensure!(identity==engine.inspect_viewport_source(&source.path,&source.sha256,source.bytes,None)?,"PDF search source changed");
                            Ok(Reply::Search(hits))
                        },

                    }
                })();
                // A switched/closed reader drops or ignores stale replies.
                let _ = answer.send(result);
            }
        })?;
        Ok(Self { tx })
    }
    pub fn submit(&self, job: Job) -> Result<oneshot::Receiver<Result<Reply>>> {
        let (tx, rx) = oneshot::channel();
        self.tx
            .try_send((job, tx))
            .map_err(|err| anyhow!("PDF 后台任务暂不可用：{err}"))?;
        Ok(rx)
    }
}

#[derive(Clone)]
pub struct PageImage {
    pub image: Arc<RenderImage>,
    pub width: u32,
    pub height: u32,
}
impl PageImage {
    pub fn from_reply(reply: &mut PageReply) -> Result<Self> {
        let expected = (reply.width as usize)
            .checked_mul(reply.height as usize)
            .and_then(|n| n.checked_mul(4))
            .context("页面像素尺寸超过限制")?;
        ensure!(
            reply.width > 0 && reply.height > 0 && reply.rgba.len() == expected,
            "PDFium 页面像素无效"
        );
        // GPUI's RenderImage expects BGRA frames. PDFium crate returns straight RGBA.
        for pixel in reply.rgba.chunks_exact_mut(4) {
            pixel.swap(0, 2);
        }
        let image = RgbaImage::from_raw(reply.width, reply.height, std::mem::take(&mut reply.rgba))
            .context("页面图像创建失败")?;
        Ok(Self {
            image: Arc::new(RenderImage::new(smallvec![Frame::new(image)])),
            width: reply.width,
            height: reply.height,
        })
    }
}

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub enum ReaderSidebar{Thumbnails,Annotations,Outline}
pub struct Reader {
    pub source: Source,
    pub page: u32,
    pub pages: u32,
    pub zoom_percent: u32,
    pub view_history: crate::pdf_view_history::History,
    pub image: Option<PageImage>,
    pub text: String,
    pub selected_text: String,
    pub selection: Option<Rect>,
    pub selection_rects: Vec<Rect>,
    pub select_region: bool,
    /// Non-mutating selection specifically for an already reviewed verifier.
    pub claim_region_mode:bool,
    pub tools_expanded: bool,
    pub search_open:bool,
    pub composer_open:bool,
    pub sidebar_open:bool,
    pub sidebar_tab:ReaderSidebar,
    pub right_open:bool,
    pub fit_pending:bool,
    pub restore_fraction:u16,
    pub auto_fit:bool,
    pub sidebar_ann_limit:usize,
    pub sidebar_ann_page_only:bool,
    pub sidebar_ann_filter:AnnotationFilter,
    pub sidebar_ann_selected:std::collections::BTreeMap<String,String>,
    pub outline:Option<litshop_pdf::PdfOutline>,
    pub outline_loading:bool,
    pub outline_error:Option<String>,
    pub outline_cancel:Option<litshop_pdf::ViewportCancellation>,
    pub outline_request_serial:u64,
    pub outline_collapsed:std::collections::BTreeSet<u32>,
    pub outline_row_limit:usize,
    pub list:ListState,
    pub thumbnail_list:ListState,
    pub viewport_source:Option<litshop_pdf::ViewportSource>,
    pub geometry:std::collections::BTreeMap<u32,litshop_pdf::PageInfo>,
    pub thumb_cache:std::collections::BTreeMap<u32,PageImage>,
    pub active_viewport_cancel:Option<litshop_pdf::ViewportCancellation>,
    pub thumb_cancel:Option<litshop_pdf::ViewportCancellation>,
    pub requested_thumb:Option<u32>,
    pub open_serial:u64,
    pub viewport_request_serial:u64,
    pub thumb_loading:bool,
    pub thumb_request_serial:u64,
    pub visible_page:u32,
    pub requested_visible:Option<u32>,
    pub page_bounds_map:std::collections::BTreeMap<u32,Rc<Cell<Option<Bounds<Pixels>>>>>,

    pub selection_token: u64,
    pub(crate) claim_region:Option<crate::reader_assistant_selection::PdfClaimReceipt>,
    pub drag_start: Option<[f32; 2]>,
    pub bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    pub loading: bool,
    pub region_loading: bool,
    pub search_loading: bool,
    pub exporting: bool,
    /// None of the persistent markup tools is armed when the reader first opens.
    pub markup_armed: bool,
    /// Stable ID for the current gesture, cleared by page/tool/source/selection change.
    pub saved_markup: Option<String>,
    /// Exclusive background writer owns this save until a real receipt.
    pub markup_pending: bool,
    /// An unreceipted/partially published save must be reconciled by reopening
    /// the reader, rather than being retried as a new annotation.
    pub markup_reopen_required: bool,
    pub markup_comment_reset: Option<String>,
    pub annotation_kind: String,
    pub annotation_color: u32,
    cache: std::collections::VecDeque<(u32, u32, PageImage, String)>,
    cache_bytes: u64,
    pub text_ready:std::collections::BTreeSet<(u32,u32)>,

    pub search_hits: Vec<litshop_pdf::SearchHit>,
    pub error: Option<String>,
    pub serial: u64,
}
impl Reader {
    pub fn new(source: Source, page: u32, serial: u64) -> Self {
        Self {
            source,
            page: page.max(1),
            pages: 0,
            zoom_percent: 100,
            view_history: Default::default(),
            image: None,
            text: String::new(),
            selected_text: String::new(),
            selection: None,
            selection_rects: vec![],
            select_region: false,
            claim_region_mode:false,
            tools_expanded: false,
            search_open:false,composer_open:false,sidebar_open:false,sidebar_tab:ReaderSidebar::Annotations,right_open:false,restore_fraction:0,fit_pending:true,auto_fit:true,sidebar_ann_limit:100,sidebar_ann_page_only:false,sidebar_ann_filter:Default::default(),sidebar_ann_selected:Default::default(),
            list:ListState::new(0,ListAlignment::Top,px(240.)),
            thumbnail_list:ListState::new(0,ListAlignment::Top,px(120.)),
            outline:None,outline_loading:false,outline_error:None,outline_cancel:None,outline_request_serial:0,outline_collapsed:Default::default(),outline_row_limit:100,
            viewport_source:None,geometry:Default::default(),thumb_cache:Default::default(),
            active_viewport_cancel:None,thumb_cancel:None,requested_thumb:None,open_serial:serial,viewport_request_serial:0,thumb_loading:false,thumb_request_serial:0,visible_page:page.max(1),requested_visible:None,page_bounds_map:Default::default(),

            selection_token: 0,
            claim_region:None,
            drag_start: None,
            bounds: Rc::new(Cell::new(None)),
            loading: false,
            region_loading: false,
            search_loading: false,
            exporting: false,
            markup_armed: false,
            saved_markup: None,
            markup_pending: false,
            markup_reopen_required: false,
            markup_comment_reset: None,
            annotation_kind: "highlight".into(),
            annotation_color: 0xF6CB38,
            cache: std::collections::VecDeque::new(),
            cache_bytes: 0,
            text_ready:Default::default(),
            search_hits: vec![],
            error: None,
            serial,
        }
    }
    pub fn view(&self)->crate::pdf_view_history::View {
        let page = self.visible_page.max(1);
        let fraction = (f32::from(self.list.logical_scroll_top().offset_in_item) / self.page_size(page).1.max(1.)).clamp(0.,1.);
        crate::pdf_view_history::View { page,offset_millionths:(fraction*1_000_000.).round() as u32,zoom:self.zoom_percent,fit:self.auto_fit }
    }
    pub fn logical_width(&self) -> f32 {
        620.0 * self.zoom_percent as f32 / 100.0
    }
    pub fn render_width(&self) -> u32 {
        (self.logical_width() * 1.5).round() as u32
    }
    pub fn source_matches(&self, source:&Source) -> bool { self.source==*source }
    pub fn toggle_claim_region(&mut self) {
        let enabled=!self.claim_region_mode&&self.source.delta_id.is_none();
        self.clear_selection();
        self.claim_region_mode=enabled;
        self.markup_armed=false;
        self.select_region=enabled;
    }
    pub fn toggle_markup(&mut self, style: AnnotationStyle) {
        let armed = !(self.markup_armed && self.annotation_kind == style.kind());
        self.clear_selection();
        self.claim_region_mode=false;
        self.markup_armed = armed;
        self.select_region = armed && style == AnnotationStyle::Region;
        self.annotation_kind = if armed { style.kind() } else { "highlight" }.into();
    }
    /// A comment-only save has no selection-sidecar latch. Until the
    /// deferred input reset runs, do not enqueue the exact committed draft
    /// a second time. An edited draft or empty color action is independent.
    pub fn committed_comment_awaiting_reset(&self,comment:&str)->bool{
        !comment.is_empty()&&self.markup_comment_reset.as_deref()==Some(comment)
    }
    /// Keep exactly unrelated draft/palette state; removed saved records may
    /// never be edited or shown as a selected stale annotation again.
    pub fn retire_cleared_annotations(&mut self,removed_ids:&[String]){
        let removed=removed_ids.iter().map(String::as_str).collect::<std::collections::BTreeSet<_>>();
        self.sidebar_ann_selected.retain(|id,_|!removed.contains(id.as_str()));
        if self.saved_markup.as_ref().is_some_and(|id|removed.contains(id.as_str())){self.clear_selection();}
    }
    pub fn clear_selection(&mut self) {
        self.saved_markup = None;
        self.claim_region=None;
        self.selection = None;
        self.selection_rects.clear();
        self.selection_token = self.selection_token.wrapping_add(1);
        self.selected_text.clear();
        self.drag_start = None;
        self.region_loading = false;
    }
    pub fn image_for(&self,page:u32)->Option<&PageImage>{
        self.cache.iter().rev().find(|(p,z,_,_)|*p==page&&*z==self.zoom_percent).map(|(_,_,im,_)|im)
    }
    pub fn page_size(&self,page:u32)->(f32,f32){
        let w=self.logical_width();
        let ratio=self.image_for(page).map(|im|im.height as f32/im.width as f32)
            .or_else(||self.geometry.get(&page).map(|g|g.height_points/g.width_points)).filter(|r|r.is_finite()&&*r>0.).unwrap_or(1.414);
        (w,w*ratio)
    }
    pub fn page_bounds(&self)->Option<Bounds<Pixels>>{
        // A ListState row spans the exact measured full page. The page is horizontally centered
        // within the row and begins after a fixed 8px top gutter. This does not rely on a clipped canvas.
        let (w,h)=self.page_size(self.page);
        self.list.bounds_for_item((self.page-1) as usize).map(|row|Bounds{
            origin:gpui::point(row.origin.x+(row.size.width-px(w))/2.,row.origin.y+px(8.)),
            size:gpui::size(px(w),px(h)),
        }).filter(|_|self.image_for(self.page).is_some())
            .or_else(||self.page_bounds_map.get(&self.page).and_then(|b|b.get()).filter(|b|(f32::from(b.size.width)-w).abs()<2.&&(f32::from(b.size.height)-h).abs()<2.))
    }
    pub fn page_position(&self,point:Point<Pixels>,strict:bool)->Option<[f32;2]>{
        let b=self.page_bounds()?;if strict&&!b.contains(&point){return None;} normalized_position(b,point)
    }
    pub fn cancel_outline(&mut self){
        if let Some(c)=self.outline_cancel.take(){c.cancel();}
        self.outline_loading=false;
        self.outline_request_serial=0;
    }
    /// Flat native pre-order data; skip collapsed descendants without
    /// modifying their source IDs or inventing a hierarchy.
    pub fn visible_outline_entries(&self)->Vec<(usize,bool)>{
        let Some(outline)=self.outline.as_ref()else{return vec![];};
        let mut rows=Vec::new();let mut hidden_depth=None;
        for (i,e) in outline.entries.iter().enumerate(){
            if let Some(depth)=hidden_depth{if e.depth>depth{continue;}hidden_depth=None;}
            let has_child=outline.entries.get(i+1).is_some_and(|n|n.parent==Some(e.id));
            rows.push((i,has_child));
            if has_child&&self.outline_collapsed.contains(&e.id){hidden_depth=Some(e.depth);}
        }
        rows
    }
    pub fn jump_to(&mut self,page:u32){
        if self.pages>0 {self.list.scroll_to(ListOffset{item_ix:(page.saturating_sub(1)) as usize,offset_in_item:px(0.)});}
    }
    pub fn accept_viewport(&mut self,reply:ViewportReply,preserve_active:bool)->Result<()>{
        ensure!(reply.source.sha256==self.source.sha256&&reply.source.bytes==self.source.bytes&&reply.batch.source==reply.source,"PDF viewport source mismatch");
        let prior=if preserve_active{Some((self.page,self.image.clone(),self.text.clone(),self.error.clone()))}else{None};
        let initial=self.viewport_source.is_none();
        let top=self.list.logical_scroll_top();
        let anchor_page=(top.item_ix as u32+1).min(reply.source.page_count);
        let fraction=(f32::from(top.offset_in_item)/self.page_size(anchor_page).1.max(1.)).clamp(0.,1.);
        let mut geometry_changed=Vec::new();
        let mut focus_warning=None;
        self.viewport_source=Some(reply.source.clone());self.pages=reply.source.page_count;
        for g in reply.geometry {
            if self.geometry.get(&g.page)!=Some(&g){geometry_changed.push(g.page);}
            self.geometry.insert(g.page,g);
        }
        for p in reply.batch.pages {
            let page=p.request.page;if self.geometry.get(&page)!=Some(&p.geometry){geometry_changed.push(page);};self.geometry.insert(page,p.geometry.clone());
            if p.request.include_text && (p.text.is_some()||p.text_warning.is_some()){self.text_ready.insert((page,self.zoom_percent));}
            if page==reply.focus{focus_warning=p.text_warning.clone();}
            let mut page_reply=PageReply{page,pages:self.pages,width:p.raster.width,height:p.raster.height,rgba:p.raster.rgba.clone(),text:p.text.unwrap_or_default()};
            if reply.thumbnails{
                let im=PageImage::from_reply(&mut page_reply)?;self.thumb_cache.insert(page,im);
            }else{
                let prev=self.page; self.accept_page(page_reply)?;
                if page!=reply.focus { self.page=prev; }

            }
        }
        if reply.thumbnails{
            // Keep a bounded thumbnail neighborhood distinct from page raster cache.
            while self.thumb_cache.len()>48 {if let Some(key)=self.thumb_cache.keys().max_by_key(|k|k.abs_diff(self.visible_page)).copied(){self.thumb_cache.remove(&key);}else{break;}}
        }else{
            self.show_cached(reply.focus);
            if let Some((p,image,text,error))=prior{self.page=p;self.image=image;self.text=text;self.error=error;}else{self.visible_page=reply.focus;self.error=focus_warning.map(|w|crate::i18n::format_text("dynamic.reader.text-unavailable",&[("warning",format!("{w}"))]));}
            self.loading=false;
        }
        if initial{self.list.reset(self.pages as usize);self.thumbnail_list.reset(self.pages as usize);self.list.scroll_to(ListOffset{item_ix:(reply.focus-1) as usize,offset_in_item:px(self.page_size(reply.focus).1*self.restore_fraction as f32/1000.)});self.restore_fraction=0;}
        else if !geometry_changed.is_empty(){
            geometry_changed.sort_unstable();geometry_changed.dedup();
            for p in geometry_changed{let i=(p-1) as usize;self.list.splice(i..i+1,1);}
            self.list.scroll_to(ListOffset{item_ix:(anchor_page-1) as usize,offset_in_item:px(fraction*self.page_size(anchor_page).1)});
        }
        Ok(())
    }
    /// A rectangle is valid without text extraction (scans, graphs and tables).
    /// Invalid input never changes the previous selection or reader page.
    pub fn set_region(&mut self, rect: Rect) -> Result<()> {
        ensure!(valid_rect(rect), "矩形区域无效");
        ensure!(!self.loading && self.image.is_some(), "请等待当前页面渲染");
        self.clear_selection();
        self.select_region = true;
        self.selection = Some(rect);
        self.selection_rects = vec![rect];
        self.error = None;
        Ok(())
    }
    pub fn accept_page(&mut self, mut reply: PageReply) -> Result<()> {
        let image = PageImage::from_reply(&mut reply)?;
        self.page = reply.page;
        self.pages = reply.pages;
        self.text = reply.text;
        let bytes = image.width as u64 * image.height as u64 * 4;
        if bytes <= 64 * 1024 * 1024 {
            if let Some(pos) = self
                .cache
                .iter()
                .position(|(page, zoom, _, _)| *page == self.page && *zoom == self.zoom_percent)
            {
                if let Some((_, _, old, _)) = self.cache.remove(pos) {
                    self.cache_bytes = self
                        .cache_bytes
                        .saturating_sub(old.width as u64 * old.height as u64 * 4);
                }
            }
            self.cache.push_back((
                self.page,
                self.zoom_percent,
                image.clone(),
                self.text.clone(),
            ));
            self.cache_bytes += bytes;
            while self.cache.len() > 8 || self.cache_bytes > 64 * 1024 * 1024 {
                if let Some((p,z,image, _)) = self.cache.pop_front() {
                    self.text_ready.remove(&(p,z));
                    self.cache_bytes = self
                        .cache_bytes
                        .saturating_sub(image.width as u64 * image.height as u64 * 4);
                } else {
                    break;
                }
            }
        }
        self.image = Some(image);
        self.loading = false;
        self.error = None;
        self.bounds.set(None);
        Ok(())
    }
    pub fn show_cached(&mut self, page: u32) -> bool {
        let Some(pos) = self
            .cache
            .iter()
            .position(|(p, z, _, _)| *p == page && *z == self.zoom_percent)
        else {
            return false;
        };
        let Some(entry) = self.cache.remove(pos) else {
            return false;
        };
        self.page = page;
        self.image = Some(entry.2.clone());
        self.text = entry.3.clone();
        self.cache.push_back(entry);
        self.error = None;
        self.bounds.set(None);
        true
    }
    pub fn display_dimensions(&self) -> Option<(f32, f32)> {
        let image = self.image.as_ref()?;
        let w = self.logical_width();
        let h = w * image.height as f32 / image.width as f32;
        Some((w, h))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn region_drag_is_order_independent_and_bounded() {
        assert_eq!(
            drag_rect([0.9, 0.8], [0.1, 0.2]),
            Some([0.1, 0.2, 0.9, 0.8])
        );
        assert!(drag_rect([0.1, 0.2], [0.1, 0.2]).is_none());
        assert!(!valid_rect([0.2, 0.4, 1.1, 0.8]));
        assert!(valid_rect([0., 0., 1., 1.]));
    }
}

#[cfg(test)]
mod region_input_tests {
    use super::*;
    #[test]
    fn strict_percent_input_and_unicode_separators() {
        assert_eq!(
            parse_percent_rect("5， 10%; 70 25").unwrap(),
            [0.05, 0.1, 0.7, 0.25]
        );
        assert!(parse_percent_rect("100,0,5,50").is_err());
        assert!(parse_percent_rect("0,0,NaN,50").is_err());
        assert!(parse_percent_rect("0,0,101,50").is_err());
        assert!(parse_percent_rect("1,1,1,5").is_err());
        assert!(parse_percent_rect("1 2 3").is_err());
        assert!(parse_percent_rect("5%%,5,70,25").is_err());
    }
    #[test]
    fn keyboard_rect_preserves_size_clamps_and_never_inverts() {
        let r = [0.2, 0.3, 0.6, 0.8];
        let moved = adjust_rect(r, 0.7, -0.8, false).unwrap();
        assert!((moved[2] - 1.).abs() < 1e-6 && moved[1] == 0.);
        assert!(((moved[2] - moved[0]) - (r[2] - r[0])).abs() < 1e-6);
        let sized = adjust_rect(r, -1., 1., true).unwrap();
        assert!(valid_rect(sized) && sized[0] == r[0] && sized[1] == r[1] && sized[3] == 1.);
    }
}

impl Drop for Reader { fn drop(&mut self){self.cancel_outline();if let Some(c)=self.active_viewport_cancel.take(){c.cancel();}if let Some(c)=self.thumb_cancel.take(){c.cancel();}} }

#[cfg(test)]
mod cleared_annotation_latch_tests{
    use super::*;
    #[test]
    fn removed_saved_latch_retires_selection_but_unrelated_draft_stays(){
        let source=Source{unit_id:"unit".into(),attachment_id:"attachment".into(),attachment_version:1,
            delta_id:None,path:PathBuf::from("fixture.pdf"),display_name:"PDF".into(),sha256:"digest".into(),bytes:42};
        let mut r=Reader::new(source,1,7);
        r.selection=Some([0.1,0.2,0.4,0.5]);r.selected_text="quoted".into();r.saved_markup=Some("saved".into());
        r.sidebar_ann_selected.insert("saved".into(),"sha".into());
        r.sidebar_ann_selected.insert("other".into(),"sha2".into());
        r.retire_cleared_annotations(&["foreign".into()]);
        assert_eq!(r.saved_markup.as_deref(),Some("saved"));assert!(r.selection.is_some());
        r.retire_cleared_annotations(&["saved".into()]);
        assert!(r.saved_markup.is_none()&&r.selection.is_none()&&r.selected_text.is_empty());
        assert!(!r.sidebar_ann_selected.contains_key("saved"));assert!(r.sidebar_ann_selected.contains_key("other"));
        r.selection=Some([0.1,0.2,0.3,0.4]);r.selected_text="new unsaved".into();
        r.retire_cleared_annotations(&["other".into()]);
        assert!(r.selection.is_some());assert_eq!(r.selected_text,"new unsaved");
    }
}
