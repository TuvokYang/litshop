use super::*;
use crate::design_system as ds;
use gpui::{AnyElement, ClipboardItem, img};
use litshop_pdf::publication::{
    EpubLinkTarget, EpubNavigation, EpubReader, LayoutBlock, LayoutKind, read_html_image, parse_markdown_layout,
    HtmlReaderLayout,VerifiedHtmlPages,SourceEncoding,SourceLineEnding,SourceTextStatus,SOURCE_TEXT_RANGE_BYTES,
};
use std::collections::BTreeMap;
use litshop_publication::text_encoding::{TextEncoding,DecodedText};
use sha2::{Digest,Sha256};
use std::sync::atomic::{AtomicBool,Ordering};
use uuid::Uuid;
/// Comparison owns a measured horizontal pane width. Fixing both the
/// scroll viewport and its text blocks avoids min-content measurement when
/// a flex column contains a horizontal toolbar scroller and vertical
/// document scroller. Ordinary publication layout remains unchanged.
#[derive(Clone,Copy,Debug,PartialEq)]
struct ComparisonPublicationGeometry{viewport:f32,gutter:f32,body:f32}
impl ComparisonPublicationGeometry{
    fn new(pane_width:f32)->Self{
        let viewport=if pane_width.is_finite(){pane_width.max(0.)}else{0.};
        let gutter=16.0_f32.min(viewport*0.5);
        Self{viewport,gutter,body:(viewport-2.*gutter).max(0.)}
    }
}
#[derive(Clone)]
pub struct Publication {
    pub path: PathBuf,
    pub name: String,
    pub page: u32,
    pub count: u32,
    pub epub: bool,
    pub unit_id: String,
    pub attachment_id: String,
    pub version: u64,
    pub sha256: String,
    bytes:u64,
    // Exact current source-coordinate text facts: original raw UTF-8 or
    // the accepted explicit decoder's internal Unicode buffer, never mixed.
    text_status:Option<SourceTextStatus>,
    encoded_text:Option<Arc<DecodedText>>,
    undecoded_original:bool,
    html_pages:Option<Arc<VerifiedHtmlPages>>,
    pub markdown: bool,
    markdown_ranges: Arc<Vec<(usize,usize)>>,
    markdown_raw:Arc<String>,
    assistant_selection:Option<BlockSelection>,
    source_view:PublicationSourceView,
    view_id:Uuid,
    render_scroll_epoch:u64,
    pub offset: usize,
    blocks: Arc<Vec<LayoutBlock>>,
    fragments: Arc<BTreeMap<String, usize>>,
    navigation: Option<Arc<EpubNavigation>>,
    navigation_issue: Option<String>,
    navigation_visible: bool,
    anchor_hint: Option<(usize, String)>,
    search_excerpt: Option<(usize, String)>,
    images: BTreeMap<String, reader::PageImage>,
}
/// UI-only handles; Publication is transferred through a background
/// jobs::Outcome and must remain Send. ScrollHandle is Rc<RefCell<_>>.
/// Only the owning Workbench retains these two independent positions.
#[derive(Default)]
pub(super) struct PublicationViewport{state:std::cell::RefCell<Option<PublicationScrollState>>}
struct PublicationScrollState{
    view:Uuid,render_key:(u32,usize,u64),source_offset:u64,
    render:gpui::ScrollHandle,source:gpui::ScrollHandle,
    source_ready_epoch:Option<u64>,
    saved_source:Option<(u64,gpui::Point<gpui::Pixels>)>,
}
impl PublicationViewport{
    /// Existing mounted handle only. Do not manufacture a position for a
    /// loading page or a viewport that has not been rendered yet.
    pub(super) fn memory_scroll(&self,p:&Publication)->Option<u32>{
        if p.epub{return None;}
        let slot=self.state.borrow();let state=slot.as_ref()?;
        if state.view!=p.view_id||state.render_key!=(p.page,p.offset,p.render_scroll_epoch){return None;}
        let handle=if p.source_mode(){
            if p.memory_source_offset()!=Some(state.source_offset)||state.source_ready_epoch!=Some(p.source_view.epoch){return None;}
            &state.source
        }else{&state.render};
        let y=-f32::from(handle.offset().y);
        (y.is_finite()&&y>=0.&&y<=100_000_000.).then_some(y.round() as u32)
    }
    pub(super) fn restore_memory_scroll(&self,p:&Publication,scroll:u32){
        if !p.epub&&scroll<=100_000_000{
            self.handle(p).set_offset(gpui::point(px(0.),px(-(scroll as f32))));
        }
    }
    pub(super) fn handle(&self,p:&Publication)->gpui::ScrollHandle{
        let render_key=(p.page,p.offset,p.render_scroll_epoch);
        let source_offset=p.source_view.offset;
        let source_ready=p.source_mode()&&p.source_view.pending.is_none()&&!p.source_view.error
            &&p.source_view.page.as_ref().is_some_and(|page|page.offset==source_offset
                &&page.length==p.source_display_bytes().saturating_sub(source_offset).min(SOURCE_VIEW_BYTES));
        let ready_epoch=source_ready.then_some(p.source_view.epoch);
        let mut slot=self.state.borrow_mut();
        if slot.as_ref().is_none_or(|state|state.view!=p.view_id){
            *slot=Some(PublicationScrollState{view:p.view_id,render_key,source_offset,render:Default::default(),source:Default::default(),
                source_ready_epoch:None,saved_source:None});
        }
        let state=slot.as_mut().expect("Publication viewport initialized");
        if state.render_key!=render_key{state.render_key=render_key;state.render=Default::default();}
        if state.source_offset!=source_offset{
            // Navigating to another byte range starts a different scroll
            // position; never apply a retained offset to that range.
            state.source_offset=source_offset;state.source=Default::default();
            state.source_ready_epoch=None;state.saved_source=None;
        }
        if state.source_ready_epoch!=ready_epoch{
            if let Some(epoch)=state.source_ready_epoch.take(){
                // Capture the actual last mounted source position before
                // leaving this exact view/range/epoch. Detach the old
                // handle so late prepaint/scroll input cannot change it.
                state.saved_source=Some((epoch,state.source.offset()));
                state.source=Default::default();
            }
            if let Some(epoch)=ready_epoch{
                if let Some((old_epoch,position))=state.saved_source.take(){
                    if old_epoch!=epoch{state.source.set_offset(position);}
                }
                state.source_ready_epoch=Some(epoch);
            }
        }
        if source_ready{
            // GPUI's first prepaint clamps to the actual new content and
            // container geometry. It receives the remembered position only
            // on the exact verified *ready* byte range, never a loading row.
            state.source.clone()
        }else if p.source_mode(){
            // Loading/unavailable content is short. Mounting it on the
            // real source handle would clamp the retained offset to zero.
            gpui::ScrollHandle::default()
        }else{state.render.clone()}
    }
}
#[derive(Clone,Copy,Debug,Eq,PartialEq)]
enum PublicationOwner{
    Primary(Uuid),
    Comparison(crate::reader_comparison::PaneToken,Uuid),
}
impl PublicationOwner{
    fn view(self)->Uuid{match self{Self::Primary(view)|Self::Comparison(_,view)=>view}}
    fn comparison(self)->bool{matches!(self,Self::Comparison(..))}
}
#[derive(Clone,Copy)]
struct PublicationTarget{
    owner:PublicationOwner,page:u32,offset:usize,render_epoch:u64,source:bool,source_offset:u64,source_epoch:u64,
}
impl PublicationTarget{
    fn new(owner:PublicationOwner,p:&Publication)->Self{
        Self{owner,page:p.page,offset:p.offset,render_epoch:p.render_scroll_epoch,source:p.source_mode(),source_offset:p.source_view.offset,source_epoch:p.source_view.epoch}
    }
    fn matches(self,p:&Publication)->bool{
        p.view_id==self.owner.view()&&p.page==self.page&&p.offset==self.offset&&p.render_scroll_epoch==self.render_epoch
            &&p.source_mode()==self.source&&p.source_view.offset==self.source_offset&&p.source_view.epoch==self.source_epoch
    }
}
enum ComparisonPublicationChange{Page(Publication),Image(String,reader::PageImage)}
pub(super) struct ComparisonPublicationUpdate{target:PublicationTarget,change:ComparisonPublicationChange}

const BLOCK_PAGE: usize = 48;
const SOURCE_VIEW_BYTES:u64=SOURCE_TEXT_RANGE_BYTES;
/// Presentation only: count the parts reachable with the existing previous /
/// next steps, not the byte or block offsets. A selected anchor may begin
/// between normal part boundaries; preserve that actual viewport and do not
/// silently align it to another block. A single complete view needs no pager.
fn publication_parts(start:u64,end:u64,total:u64,step:u64)->Option<(u64,u64)>{
    let before=start.div_ceil(step);
    let after=total.saturating_sub(end).div_ceil(step);
    let parts=before+1+after;
    (parts>1).then_some((before+1,parts))
}
#[derive(Clone)]
struct SourceViewPage{offset:u64,length:u64,display:String,escaped:bool}
#[derive(Clone)]
struct SourceViewPending{request:Uuid,offset:u64,live:Arc<AtomicBool>}
#[derive(Clone)]
struct SourceSelection{start:usize,end:usize,dragging:bool}
impl SourceSelection{fn range(&self)->std::ops::Range<usize>{self.start.min(self.end)..self.start.max(self.end)}}
#[derive(Clone,Default)]
struct PublicationSourceView{
    active:bool,error:bool,offset:u64,page:Option<SourceViewPage>,pending:Option<SourceViewPending>,epoch:u64,
    selection:Option<SourceSelection>,
}
impl PublicationSourceView{
    fn cancel(&mut self){if let Some(p)=self.pending.take(){p.live.store(false,Ordering::Release);}}
    fn rendered(&mut self){if self.active{self.epoch=self.epoch.wrapping_add(1);}self.cancel();self.active=false;self.error=false;}
    fn selected_text(&self)->Option<&str>{
        let selection=self.selection.as_ref().filter(|s|!s.dragging&&!s.range().is_empty())?;
        let page=self.page.as_ref().filter(|p|self.active&&!p.escaped&&p.offset==self.offset)?;
        page.display.get(selection.range())
    }
    fn request(&mut self,offset:u64)->SourceViewPending{
        self.cancel();self.active=true;self.error=false;self.offset=offset;self.page=None;self.selection=None;
        self.epoch=self.epoch.wrapping_add(1);
        let p=SourceViewPending{request:Uuid::new_v4(),offset,live:Arc::new(AtomicBool::new(true))};
        self.pending=Some(p.clone());p
    }
    fn finish(&mut self,request:Uuid,offset:u64,result:Result<SourceViewPage>)->bool{
        if !self.active||!self.pending.as_ref().is_some_and(|p|p.request==request&&p.offset==offset&&p.live.load(Ordering::Acquire)){return false;}
        self.pending=None;
        match result{Ok(page)=>self.page=Some(page),Err(_)=>self.error=true}true
    }
}
/// A bounded literal original slice. If bytes are not safe exact UTF-8
/// text (including an isolated chunk-boundary partial code point), show
/// reversible per-byte escapes instead of lossy decoding or active markup.
fn source_view_page(offset:u64,bytes:Vec<u8>)->SourceViewPage{
    let length=bytes.len() as u64;
    if let Ok(text)=std::str::from_utf8(&bytes){
        if text.chars().all(|c|!c.is_control()||matches!(c,'\n'|'\r'|'\t')){
            return SourceViewPage{offset,length,display:text.to_owned(),escaped:false}
        }
    }
    use std::fmt::Write;
    fn escaped_valid(display:&mut String,text:&str){
        for c in text.chars(){
            if c=='\\'{display.push_str("\\\\");}
            else if c.is_control()&&!matches!(c,'\n'|'\r'|'\t'){
                let mut utf8=[0u8;4];for b in c.encode_utf8(&mut utf8).as_bytes(){let _=write!(display,"\\x{b:02X}");}
            }else{display.push(c);}
        }
    }
    let mut display=String::with_capacity(bytes.len());let mut rest=bytes.as_slice();
    while !rest.is_empty(){
        match std::str::from_utf8(rest){
            Ok(text)=>{escaped_valid(&mut display,text);break;}
            Err(error)=>{
                let valid=error.valid_up_to();
                if valid>0{if let Ok(text)=std::str::from_utf8(&rest[..valid]){escaped_valid(&mut display,text);}}
                let invalid=error.error_len().unwrap_or(rest.len()-valid);
                for b in &rest[valid..valid+invalid]{let _=write!(display,"\\x{b:02X}");}
                rest=&rest[valid+invalid..];
            }
        }
    }
    SourceViewPage{offset,length,display,escaped:true}
}
fn read_source_view(root:&Path,unit:&str,attachment:&str,version:u64,sha:&str,size:u64,offset:u64,current:&dyn Fn()->bool)->Result<SourceViewPage>{
    anyhow::ensure!(current()&&offset%SOURCE_VIEW_BYTES==0&&(offset<size||size==0&&offset==0),"Invalid or cancelled publication source page");
    let reader=litshop_core::LibraryReader::open(root)?;
    anyhow::ensure!(reader.root()==root,"Publication reader library changed");
    let item=reader.load(unit)?;
    anyhow::ensure!(!item.deleted&&item.attachments.iter().any(|a|a.id==attachment&&a.version==version&&a.sha256==sha&&a.size==size),"Publication source changed");
    let length=(size-offset).min(SOURCE_VIEW_BYTES) as u32;
    let range=reader.read_publication_source_range(unit,item.revision,attachment,version,sha,offset,length,current)?;
    anyhow::ensure!(current()&&range.offset==offset&&range.resource.size==size&&range.resource.sha256==sha&&range.bytes.len()==length as usize,"Publication source page changed");
    Ok(source_view_page(offset,range.bytes))
}

fn read_decoded_source_view(root:&Path,unit:&str,attachment:&str,version:u64,sha:&str,size:u64,decoded:&DecodedText,offset:u64,current:&dyn Fn()->bool)->Result<SourceViewPage>{
    // Reuse the existing original-byte broker's full checksum and identity
    // check (even a first range verifies the complete underlying original).
    let _=read_source_view(root,unit,attachment,version,sha,size,0,current)?;
    let total=decoded.text.len() as u64;
    anyhow::ensure!(current()&&offset%SOURCE_VIEW_BYTES==0&&(offset<total||offset==0&&total==0),"Invalid decoded source range");
    let end=(offset+SOURCE_VIEW_BYTES).min(total);
    Ok(source_view_page(offset,decoded.text.as_bytes()[offset as usize..end as usize].to_vec()))
}

#[derive(Clone,Debug)]
struct BlockSelection{block:usize,start:usize,end:usize,dragging:bool}
impl BlockSelection{
    fn range(&self)->std::ops::Range<usize>{self.start.min(self.end)..self.start.max(self.end)}
}
fn block_text(b:&LayoutBlock)->Option<String>{
    if !matches!(b.kind,LayoutKind::Paragraph|LayoutKind::Heading{..}|LayoutKind::Quote|LayoutKind::Code|LayoutKind::ListItem{..})||b.runs.iter().any(|r|r.text.chars().count()>12000){return None;}
    let text=b.runs.iter().map(|r|r.text.as_str()).collect::<String>();
    (!text.trim().is_empty()&&text.len()<=128*1024).then_some(text)
}
/// A new rendered Markdown selection has two independent coordinates:
/// immutable raw block source span and exact rendered UTF-8 text interval.
/// Never search for a matching substring in source or reassign an occurrence.
fn rendered_markdown_anchor(index:usize,raw:&str,source_span:(usize,usize),rendered:&str,range:std::ops::Range<usize>)->Option<litshop_core::reader_assistant::ReaderAssistantAnchor>{
    use litshop_core::reader_assistant::ReaderAssistantAnchor;
    if range.is_empty()||source_span.0>=source_span.1{return None;}
    raw.get(source_span.0..source_span.1)?;
    rendered.get(range.clone())?;
    let anchor=ReaderAssistantAnchor::MarkdownRendered{
        block_ordinal:u64::try_from(index).ok()?,
        source_start:u64::try_from(source_span.0).ok()?,
        source_end:u64::try_from(source_span.1).ok()?,
        rendered_start:u64::try_from(range.start).ok()?,
        rendered_end:u64::try_from(range.end).ok()?,
        rendered_block_sha256:format!("{:x}",Sha256::digest(rendered.as_bytes())),
    };
    anchor.validate().ok()?;
    Some(anchor)
}
/// Legacy literal anchors predate rendered-byte positions. Resolve only a
/// unique exact match for those existing records; new records never use this.
fn unique_raw_range(raw:&str,span:(usize,usize),selected:&str)->Option<(usize,usize)>{
    if selected.is_empty(){return None;}
    let slice=raw.get(span.0..span.1)?;
    let start=slice.find(selected)?;
    // Include overlapping matches (e.g. "aaa" in "aaaa"), which
    // match_indices would otherwise silently skip.
    let after=start+slice[start..].chars().next()?.len_utf8();
    if slice[after..].contains(selected){return None;}
    Some((span.0+start,span.0+start+selected.len()))
}
fn valid_layout_index(layout:&gpui::TextLayout,position:gpui::Point<gpui::Pixels>,text:&str)->usize{
    let mut index=layout.index_for_position(position).unwrap_or_else(|i|i).min(text.len());
    while !text.is_char_boundary(index){index-=1;}index
}

pub(super) fn is_markdown(media_type:&str,name:&str)->bool {
    media_type.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("text/markdown")
      || Path::new(name).extension().and_then(|e|e.to_str()).is_some_and(|e| e.eq_ignore_ascii_case("md")||e.eq_ignore_ascii_case("markdown"))
}

#[derive(Clone)]
enum SearchLocator {
    Epub {
        version: u64,
        sha256: String,
        chapter_path: String,
    },
    Html {
        version: u64,
        sha256: String,
        block_index: usize,
        fragment: Option<String>,
        byte_range: (usize, usize),
        heading_level: Option<u8>,
        match_offset: Option<usize>,
    },
}

impl Publication {
    pub(super) fn is_streamed(&self)->bool{self.html_pages.is_some()}
    pub(super) fn source_mode(&self)->bool{self.source_view.active}
    pub(super) fn memory_source_offset(&self)->Option<u64>{
        let s=&self.source_view;
        (s.active&&s.pending.is_none()&&!s.error&&s.page.as_ref().is_some_and(|page|page.offset==s.offset&&page.length==self.source_display_bytes().saturating_sub(s.offset).min(SOURCE_VIEW_BYTES))).then_some(s.offset)
    }
    /// The selected strict decoder's actual content, not an inferred encoding
    /// or original byte coordinate. Editing and footer may use this DTO.
    pub(super) fn decoded_text(&self)->Option<&DecodedText>{self.encoded_text.as_deref()}
    pub(super) fn selected_encoding(&self)->Option<TextEncoding>{self.decoded_text().map(|d|d.encoding)}
    pub(super) fn source_display_bytes(&self)->u64{self.decoded_text().map_or(self.bytes,|d|d.text.len() as u64)}
    pub(super) fn set_rendered(&mut self){self.source_view.rendered();}
    pub(super) fn clear_pending_comparison_gesture(&mut self){
        if self.assistant_selection.as_ref().is_some_and(|selection|selection.dragging){self.assistant_selection=None;}
        if self.source_view.selection.as_ref().is_some_and(|selection|selection.dragging){self.source_view.selection=None;}
    }
    pub(super) fn suspend_comparison_source(&mut self){
        if self.source_view.pending.is_some(){self.source_view.cancel();self.source_view.error=true;}
    }
    pub(super) fn comparison_blocks(&self)->&[LayoutBlock]{&self.blocks}
    /// Independent pane worker may read a real source page without touching
    /// Workbench::publication. The caller must still fence the result by its
    /// own current pane identity/generation.
    pub(super) fn load_source_view(mut self,root:&Path,offset:u64,current:&dyn Fn()->bool)->Result<Self>{
        anyhow::ensure!(!self.epub&&current(),"Publication source view not available");
        let page=if let Some(decoded)=self.decoded_text(){read_decoded_source_view(root,&self.unit_id,&self.attachment_id,self.version,&self.sha256,self.bytes,decoded,offset,current)?}
            else{read_source_view(root,&self.unit_id,&self.attachment_id,self.version,&self.sha256,self.bytes,offset,current)?};
        let request=self.source_view.request(offset);
        anyhow::ensure!(current()&&self.source_view.finish(request.request,offset,Ok(page)),"Publication source view cancelled");
        Ok(self)
    }
    pub(super) fn source_view_text(&self)->Option<(&str,bool,u64,u64)>{
        if !self.source_mode(){return None;}let page=self.source_view.page.as_ref()?;
        Some((&page.display,page.escaped,page.offset,page.length))
    }
    fn fresh(path:PathBuf,name:String,epub:bool,unit_id:String,attachment_id:String,version:u64,sha256:String,bytes:u64,markdown:bool)->Self{
        Self{path,name,page:1,count:1,epub,unit_id,attachment_id,version,sha256,bytes,encoded_text:None,undecoded_original:false,html_pages:None,markdown,
            markdown_ranges:Arc::new(vec![]),markdown_raw:Arc::new(String::new()),assistant_selection:None,
            text_status:None,source_view:PublicationSourceView::default(),view_id:Uuid::new_v4(),render_scroll_epoch:0,offset:0,blocks:Arc::new(vec![]),
            fragments:Arc::new(BTreeMap::new()),navigation:None,navigation_issue:None,navigation_visible:false,anchor_hint:None,search_excerpt:None,images:BTreeMap::new()}
    }
    /// Read the reviewed bounded original once, and verify the copied
    /// in-memory bytes as well as the source binding. No transcoded file is
    /// written to the library or mistaken for the immutable original.
    fn verified_text_bytes(lib:&Library,location:&reader_tabs::Location,sha:&str,cap:u64,current:&dyn Fn()->bool)->Result<(PathBuf,Vec<u8>)>{
        use std::io::Read;
        anyhow::ensure!(current(),"Text open cancelled");
        let item=lib.load(&location.unit)?;
        let a=item.attachments.iter().find(|a|a.id==location.attachment&&a.version==location.version&&a.sha256==sha).context("Exact text attachment changed")?;
        anyhow::ensure!(!item.deleted&&a.size<=cap,"Selected encoding exceeds bounded native text size");
        let path=lib.verified_attachment_path(&location.unit,&location.attachment)?;
        let mut file=std::fs::File::open(&path)?;
        let mut raw=Vec::with_capacity(a.size as usize);let mut buffer=[0u8;64*1024];
        loop{
            anyhow::ensure!(current(),"Text open cancelled");
            let n=file.read(&mut buffer)?;if n==0{break;}
            anyhow::ensure!((raw.len()+n) as u64<=a.size,"Text source changed while reading");
            raw.extend_from_slice(&buffer[..n]);
        }
        anyhow::ensure!(current()&&raw.len() as u64==a.size&&format!("{:x}",Sha256::digest(&raw))==sha,"Text original digest differs");
        anyhow::ensure!(lib.load(&location.unit)?==item,"Text attachment changed before decode");
        Ok((path,raw))
    }
    fn install_decoded(mut self,decoded:DecodedText)->Result<Self>{
        let cap=if self.markdown{litshop_publication::MAX_MARKDOWN_SOURCE_BYTES}else{16*1024*1024};
        anyhow::ensure!(decoded.text.len()<=cap,"Decoded text exceeds bounded native reader limit");
        let base=self.name.as_str();
        if self.markdown{
            let parsed=parse_markdown_layout(decoded.text.as_bytes(),base)?;
            anyhow::ensure!(parsed.layout.blocks.len()==parsed.locations.len(),"Decoded Markdown source map unavailable");
            self.blocks=Arc::new(parsed.layout.blocks);
            self.markdown_ranges=Arc::new(parsed.locations.iter().map(|l|(l.byte_start,l.byte_end)).collect());
            self.markdown_raw=Arc::new(decoded.text.clone());
            self.fragments=Arc::new(parsed.layout.fragment_targets);
        }else{
            let parsed=litshop_publication::parse_html_layout(decoded.text.as_bytes(),base)?;
            self.blocks=Arc::new(parsed.blocks);self.fragments=Arc::new(parsed.fragment_targets);
        }
        self.text_status=Some(SourceTextStatus::from_decoded_text(&decoded.text));
        self.encoded_text=Some(Arc::new(decoded));self.page=1;self.count=1;
        Ok(self)
    }
    fn install_undecoded(mut self,raw:&[u8])->Result<Self>{
        // This is a real original-byte viewer, not a successful semantic
        // decode. It remains a registered tab so the owner can choose a codec.
        anyhow::ensure!(raw.len() as u64==self.bytes,"Undecoded original size changed");
        self.text_status=Some(SourceTextStatus::from_bytes(raw));
        self.undecoded_original=true;self.page=1;self.count=1;
        let pending=self.source_view.request(0);
        anyhow::ensure!(self.source_view.finish(pending.request,0,Ok(source_view_page(0,raw[..raw.len().min(SOURCE_VIEW_BYTES as usize)].to_vec()))),"Could not open original byte view");
        Ok(self)
    }
    pub(super) fn open_with_encoding(lib:&Library,location:&reader_tabs::Location,expected_sha:&str,encoding:TextEncoding,current:&dyn Fn()->bool)->Result<Self>{
        let reader_tabs::Cursor::Publication{epub:false,..}=&location.cursor else{anyhow::bail!("Encoding is available only for native text documents")};
        let item=lib.load(&location.unit)?;
        let a=item.attachments.iter().find(|a|a.id==location.attachment&&a.version==location.version&&a.sha256==expected_sha).context("Exact text attachment changed")?;
        let markdown=is_markdown(&a.media_type,&a.file_name);
        anyhow::ensure!(markdown||crate::html_attachment::is_html(&a.media_type,&a.file_name),"Encoding is available only for native Markdown or HTML");
        let cap=if markdown{litshop_publication::MAX_MARKDOWN_SOURCE_BYTES as u64}else{16*1024*1024};
        let (path,raw)=Self::verified_text_bytes(lib,location,expected_sha,cap,current)?;
        let decoded=encoding.decode_strict(&raw)?;
        let p=Self::fresh(path,a.file_name.clone(),false,location.unit.clone(),location.attachment.clone(),a.version,a.sha256.clone(),a.size,markdown).install_decoded(decoded)?;
        anyhow::ensure!(current(),"Text open cancelled");Ok(p)
    }
    fn default_html_utf8(status:&SourceTextStatus)->bool{
        matches!(status.encoding(),SourceEncoding::Utf8|SourceEncoding::Utf8Bom)
    }
    fn install_undecoded_html(mut self,status:SourceTextStatus,page:SourceViewPage)->Result<Self>{
        anyhow::ensure!(status.bytes()==self.bytes&&!Self::default_html_utf8(&status)
            &&page.offset==0&&page.length==self.bytes.min(SOURCE_VIEW_BYTES),"Default HTML raw source mismatch");
        self.text_status=Some(status);self.undecoded_original=true;
        let pending=self.source_view.request(0);
        anyhow::ensure!(self.source_view.finish(pending.request,0,Ok(page)),"Could not open original HTML byte view");
        Ok(self)
    }
    fn open_undecoded_html(lib:&Library,location:&reader_tabs::Location,sha:&str,current:&dyn Fn()->bool)->Result<Self>{
        // Recovery after parser failure, including unsupported large-source
        // encoding. Scan and hash the complete original, retaining only the
        // first literal source page and the bounded scanner checkpoints.
        use std::io::Read;
        let item=lib.load(&location.unit)?;
        let a=item.attachments.iter().find(|a|a.id==location.attachment&&a.version==location.version&&a.sha256==sha).context("Exact HTML attachment changed")?;
        anyhow::ensure!(current()&&a.size<=litshop_publication::MAX_HTML_SOURCE_BYTES,"HTML raw source cancelled or exceeds limit");
        let path=lib.check_html_reader_binding(&location.unit,&location.attachment,a.version,sha,a.size)?;
        let mut file=std::fs::File::open(&path)?;
        let mut digest=Sha256::new();let mut scan=litshop_publication::SourceTextScan::default();
        let mut first=Vec::new();let mut count=0u64;let mut buffer=[0u8;64*1024];
        loop{
            anyhow::ensure!(current(),"HTML raw open cancelled");
            let n=file.read(&mut buffer)?;if n==0{break;}
            count+=n as u64;anyhow::ensure!(count<=a.size,"HTML original grew while reading");
            let bytes=&buffer[..n];digest.update(bytes);scan.update(bytes);
            let keep=(SOURCE_VIEW_BYTES as usize-first.len()).min(n);first.extend_from_slice(&bytes[..keep]);
        }
        anyhow::ensure!(current()&&count==a.size&&format!("{:x}",digest.finalize())==sha
            &&lib.load(&location.unit)?==item&&lib.check_html_reader_binding(&location.unit,&location.attachment,a.version,sha,a.size)?==path,
            "HTML original changed or raw open cancelled");
        let status=scan.finish();
        Self::fresh(path,a.file_name.clone(),false,location.unit.clone(),location.attachment.clone(),a.version,a.sha256.clone(),a.size,false)
            .install_undecoded_html(status,source_view_page(0,first))
    }
    /// Only the native default reader changes encoding policy. The existing
    /// library/index parser may correctly interpret an explicit HTML charset,
    /// but that is not the owner's selected opening encoding. Never publish
    /// its semantic result when the verified original is not strict UTF-8.
    fn open_default_html(lib:&Library,location:&reader_tabs::Location,sha:&str,bytes:u64,
        chapter:u32,allow_raw:bool,current:&dyn Fn()->bool)->Result<Self>{
        match lib.read_html_publication_with_text_status(&location.unit,&location.attachment,location.version,sha,bytes,current){
            Ok((path,layout,status))=>{
                let p=Self::fresh(path,location.title.clone(),false,location.unit.clone(),location.attachment.clone(),location.version,sha.into(),bytes,false);
                if Self::default_html_utf8(&status){return p.install_html(layout,status,chapter,current);}
                anyhow::ensure!(allow_raw,"HTML default UTF-8 failed; open the original directly and choose its encoding");
                drop(layout);
                let page=read_source_view(lib.root(),&location.unit,&location.attachment,location.version,sha,bytes,0,current)?;
                p.install_undecoded_html(status,page)
            }
            Err(error)=>{
                if allow_raw&&current(){if let Ok(raw)=Self::open_undecoded_html(lib,location,sha,current){return Ok(raw);}}
                Err(error)
            }
        }
    }
    /// Verified independent comparison loader; never installs into the
    /// primary Workbench or reuses its live selection/render/source state.
    pub(super) fn open_comparison(lib:&Library,location:&reader_tabs::Location,expected_sha:&str,current:&dyn Fn()->bool)->Result<Self>{
        let reader_tabs::Cursor::Publication{epub,streamed,chapter,offset,fragment}=&location.cursor else{anyhow::bail!("Publication comparison source required")};
        anyhow::ensure!(current(),"Comparison load cancelled");
        let item=lib.load(&location.unit)?;
        anyhow::ensure!(!item.deleted,"Comparison source deleted");
        let a=item.attachments.iter().find(|a|a.id==location.attachment&&a.version==location.version&&a.sha256==expected_sha).context("Comparison publication source changed")?;
        let markdown=!*epub&&is_markdown(&a.media_type,&a.file_name);
        let html=!*epub&&!markdown&&crate::html_attachment::is_html(&a.media_type,&a.file_name);
        if (markdown||html)&&let Some(encoding)=crate::reader_encoding::preferred_encoding(lib.root(),&location.unit,&location.attachment,a.version,&a.sha256)?{
            let mut p=Self::open_with_encoding(lib,location,expected_sha,encoding,current)?;
            p.offset=(*offset).min(p.blocks.len().saturating_sub(1));return Ok(p);
        }
        anyhow::ensure!(*epub||markdown||html,"Unsupported comparison publication source");
        let mut p=if html{
            Self::open_default_html(lib,location,&a.sha256,a.size,*chapter,!*streamed&&fragment.is_none(),current)?
        }else{
            Self::fresh(lib.verified_attachment_path(&location.unit,&location.attachment)?,a.file_name.clone(),*epub,location.unit.clone(),location.attachment.clone(),a.version,a.sha256.clone(),a.size,markdown).load(*chapter)?
        };
        anyhow::ensure!(current()&&(!*streamed||p.is_streamed()),"Comparison viewport changed or cancelled");
        if p.is_streamed(){anyhow::ensure!(fragment.is_none(),"Streamed document has no native fragment coordinate");}
        p.offset=if let Some(fragment)=fragment.as_ref(){p.fragments.get(fragment.strip_prefix('#').unwrap_or(fragment)).copied().filter(|i|*i<p.blocks.len()).context("Comparison fragment unavailable")?}
            else{(*offset).min(p.blocks.len().saturating_sub(1))};
        if let Some(fragment)=fragment.as_ref(){p.anchor_hint=Some((p.offset,fragment.strip_prefix('#').unwrap_or(fragment).to_owned()));}
        Ok(p)
    }
    pub fn current_fragment(&self) -> Option<String> {
        if self.is_streamed(){return None;}
        if let Some((index, id)) = self.anchor_hint.as_ref() {
            if *index == self.offset && self.fragments.get(id) == Some(index) {
                return Some(id.clone());
            }
        }
        self.blocks
            .get(self.offset)
            .and_then(|b| b.anchor.as_ref())
            .filter(|id| self.fragments.get(*id) == Some(&self.offset))
            .cloned()
            .or_else(|| {
                self.fragments
                    .iter()
                    .find(|(_, index)| **index == self.offset)
                    .map(|(id, _)| id.clone())
            })
    }
    pub(super) fn assistant_source(&self)->Option<litshop_core::reader_assistant::ReaderAssistantSource>{
        (!self.epub&&!self.is_streamed()&&!self.undecoded_original&&self.decoded_text().is_none_or(|d|d.encoding==TextEncoding::Utf8&&!d.bom)).then(||litshop_core::reader_assistant::ReaderAssistantSource{unit_id:self.unit_id.clone(),attachment_id:self.attachment_id.clone(),attachment_version:self.version,delta_id:None,sha256:self.sha256.clone()})
    }
    /// Read actual completed original-source selection coordinates, never a
    /// rendered HTML/PDF occurrence or guessed quote. The domain rereads
    /// the complete bounded original against this exact attachment witness.
    fn quick_material_source_excerpt(&self,item:&UnitManifest)->Option<crate::quick_assistant_ui::QuickExcerptSelection>{
        use litshop_research::quick_assistant_materials::{MAX_MANAGED_TEXT_BYTES,MAX_EXCERPT_BYTES};
        if self.epub||self.undecoded_original||self.bytes>MAX_MANAGED_TEXT_BYTES||!self.source_mode()
            ||self.decoded_text().is_some_and(|d|d.encoding!=TextEncoding::Utf8||d.bom)||item.deleted||item.id!=self.unit_id{return None;}
        let attachment=item.attachments.iter().find(|a|a.id==self.attachment_id&&a.version==self.version&&a.sha256==self.sha256&&a.size==self.bytes)?;
        let page=self.source_view.page.as_ref().filter(|p|!p.escaped&&p.offset==self.source_view.offset)?;
        let selection=self.source_view.selection.as_ref().filter(|s|!s.dragging)?;
        let range=selection.range();let selected=self.source_view.selected_text()?;
        if selected.trim().is_empty()||selected.len()>MAX_EXCERPT_BYTES{return None;}
        let offset=usize::try_from(page.offset).ok()?;let start=offset.checked_add(range.start)?;let end=offset.checked_add(range.end)?;
        if start>=end||end as u64>self.bytes||start==0&&end as u64==self.bytes{return None;}
        Some(crate::quick_assistant_ui::QuickExcerptSelection::Managed{unit:item.id.clone(),revision:item.revision,attachment:attachment.id.clone(),
            version:attachment.version,sha256:attachment.sha256.clone(),range:start..end,quote:selected.to_owned()})
    }
    pub(super) fn assistant_selection(&self,index:usize)->Option<crate::reader_assistant_selection::Selection>{
        use litshop_core::reader_assistant::ReaderAssistantAnchor;
        if self.source_mode(){return None;}
        let source=self.assistant_source()?;
        let selected=self.assistant_selection.as_ref().filter(|s|s.block==index&&!s.dragging)?;
        let rendered=block_text(self.blocks.get(index)?)?;
        let range=selected.range();let text=rendered.get(range.clone())?.to_owned();
        let anchor=if self.markdown{
            rendered_markdown_anchor(index,&self.markdown_raw,*self.markdown_ranges.get(index)?,&rendered,range.clone())?
        }else{ReaderAssistantAnchor::Html{block_id:format!("block:{index}"),start:range.start as u64,end:range.end as u64}};
        crate::reader_assistant_selection::Selection::new(source,anchor,text).ok()
    }
    /// Existing completed rendered selection only, with the actual reader
    /// instance and navigation identity. Source-mode/streamed/undecoded
    /// content still follows the original selection authority restrictions.
    pub(super) fn native_translation_selection(&self)->Option<crate::native_reader_translation_bridge::NativeReaderSelection>{
        use crate::native_reader_translation_bridge::{NativeReaderSelection,NativeReaderSelectionView};
        let block=self.assistant_selection.as_ref()?.block;
        if block<self.offset||block>=self.offset.saturating_add(BLOCK_PAGE).min(self.blocks.len()){return None;}
        let selection=self.assistant_selection(block)?;
        Some(NativeReaderSelection{view:NativeReaderSelectionView::Publication{view:self.view_id,render_epoch:self.render_scroll_epoch,
            page:self.page,offset:self.offset,block},selection})
    }
    pub(super) fn assistant_jump(&mut self,key:&litshop_core::reader_assistant::ReaderAssistantKey)->Result<()>{
        use litshop_core::reader_assistant::ReaderAssistantAnchor;
        anyhow::ensure!(self.assistant_source().as_ref()==Some(&key.source),"Reading source changed");
        let (index,range)=match &key.anchor{
            ReaderAssistantAnchor::Html{block_id,start,end} if !self.epub&&!self.markdown=>{
                let index=block_id.strip_prefix("block:").and_then(|s|s.parse::<usize>().ok()).context("Unknown document block")?;
                (index,usize::try_from(*start)?..usize::try_from(*end)?)
            }
            ReaderAssistantAnchor::MarkdownRendered{block_ordinal,source_start,source_end,rendered_start,rendered_end,rendered_block_sha256:_} if self.markdown=>{
                let index=usize::try_from(*block_ordinal)?;
                let span=(usize::try_from(*source_start)?,usize::try_from(*source_end)?);
                anyhow::ensure!(self.markdown_ranges.get(index)==Some(&span),"Markdown source block changed");
                let range=usize::try_from(*rendered_start)?..usize::try_from(*rendered_end)?;
                let rendered=block_text(self.blocks.get(index).context("Unknown Markdown block")?).context("No selectable text")?;
                // Check the independently validated raw span, then use the
                // shared Core block/selection digest verifier. No quotation
                // search or guessed occurrence is part of a new record jump.
                self.markdown_raw.get(span.0..span.1).context("Invalid Markdown source range")?;
                key.verify_markdown_rendered_block(*block_ordinal,*source_start,*source_end,&rendered)?;
                (index,range)
            }
            ReaderAssistantAnchor::Markdown{start,end} if self.markdown=>{
                let start=usize::try_from(*start)?;let end=usize::try_from(*end)?;
                let index=self.markdown_ranges.iter().position(|&(x,y)|x<=start&&end<=y).context("Unknown Markdown range")?;
                let original=self.markdown_raw.get(start..end).context("Invalid Markdown range")?;
                key.validate_selection(original)?;
                let text=block_text(self.blocks.get(index).context("Unknown Markdown block")?).context("No selectable text")?;
                let (a,b)=unique_raw_range(&text,(0,text.len()),original).context("Ambiguous rendered Markdown anchor")?;
                (index,a..b)
            }
            _=>anyhow::bail!("Reader anchor is unavailable")
        };
        let text=block_text(self.blocks.get(index).context("Unknown document block")?).context("No selectable text")?;
        key.validate_selection(text.get(range.clone()).context("Reader anchor is not a UTF-8 text range")?)?;
        self.set_rendered();
        self.assistant_selection=Some(BlockSelection{block:index,start:range.start,end:range.end,dragging:false});
        self.offset=index;self.render_scroll_epoch=self.render_scroll_epoch.wrapping_add(1);self.anchor_hint=None;self.search_excerpt=None;Ok(())
    }
    fn install_html(mut self,layout:HtmlReaderLayout,status:SourceTextStatus,page:u32,current:&dyn Fn()->bool)->Result<Self>{
        anyhow::ensure!(status.bytes()==self.bytes,"HTML text status source mismatch");self.text_status=Some(status);
        match layout{
            HtmlReaderLayout::Native(layout)=>{
                anyhow::ensure!(page==1,"HTML native layout has one document section");
                self.page=1;self.count=1;self.blocks=Arc::new(layout.blocks);self.fragments=Arc::new(layout.fragment_targets);Ok(self)
            }
            HtmlReaderLayout::Stream(pages)=>{
                self.html_pages=Some(Arc::new(pages));self.load_stream_page(page,current)
            }
        }
    }
    fn load_stream_page(mut self,page:u32,current:&dyn Fn()->bool)->Result<Self>{
        self.set_rendered();self.render_scroll_epoch=self.render_scroll_epoch.wrapping_add(1);let pages=self.html_pages.as_ref().context("No verified HTML viewport")?;
        anyhow::ensure!(pages.completion().source_sha256==self.sha256&&pages.completion().source_bytes==self.bytes,"HTML reader identity changed");
        let view=pages.read_page(page,current)?;self.page=page;self.count=pages.page_count();
        self.blocks=Arc::new(view.blocks);self.offset=0;
        // Stream ordinals are never old native HTML anchors or globally
        // unique fragments. Until that separate index exists, only exact
        // attachment-level research links and page reading are allowed.
        self.fragments=Arc::new(BTreeMap::new());self.assistant_selection=None;self.anchor_hint=None;self.search_excerpt=None;self.images.clear();Ok(self)
    }
    fn load(mut self, page: u32) -> Result<Self> {
        self.set_rendered();self.render_scroll_epoch=self.render_scroll_epoch.wrapping_add(1);if self.markdown {
            use std::io::Read;
            let cap=litshop_publication::MAX_MARKDOWN_SOURCE_BYTES as u64;
            let mut bytes=Vec::new();
            std::fs::File::open(&self.path)?.take(cap+1).read_to_end(&mut bytes)?;
            anyhow::ensure!(bytes.len() as u64<=cap&&bytes.len() as u64==self.bytes&&format!("{:x}",Sha256::digest(&bytes))==self.sha256,"Markdown original changed or exceeds native reader limit");
            let default=TextEncoding::default_for_bytes(&bytes);
            let decoded=match default.decode_strict(&bytes){Ok(d)=>d,Err(_)=>return self.install_undecoded(&bytes)};
            if default!=TextEncoding::Utf8{return self.install_decoded(decoded);}
            let raw=decoded.text;
            let base=self.path.file_name().and_then(|s|s.to_str()).unwrap_or("document.md");
            let parsed=parse_markdown_layout(raw.as_bytes(),base)?;
            anyhow::ensure!(parsed.source_sha256==self.sha256&&parsed.source_bytes==raw.len()&&raw.len() as u64==self.bytes,"Markdown selection source changed");
            self.text_status=Some(SourceTextStatus::from_bytes(raw.as_bytes()));
            anyhow::ensure!(parsed.layout.blocks.len()==parsed.locations.len(),"Markdown source map unavailable");
            self.blocks=Arc::new(parsed.layout.blocks);
            self.markdown_ranges=Arc::new(parsed.locations.iter().map(|l|(l.byte_start,l.byte_end)).collect());
            self.markdown_raw=Arc::new(raw);
            self.assistant_selection=None;
            self.fragments=Arc::new(parsed.layout.fragment_targets);self.offset=0;self.page=1;self.count=1;self.anchor_hint=None;self.search_excerpt=None;self.images.clear();return Ok(self);
        }
        let layout = if self.epub {
            let mut reader = EpubReader::open(&self.path)?;
            self.count = reader.chapter_count();
            anyhow::ensure!(page >= 1 && page <= self.count, "无效章节");
            self.page = page;
            if self.navigation.is_none() && self.navigation_issue.is_none() {
                match reader.navigation() {
                    Ok(n) => self.navigation = Some(Arc::new(n)),
                    Err(e) => self.navigation_issue = Some(format!("{e:#}")),
                }
            }
            reader.read_chapter_layout(page)?
        } else {
            anyhow::bail!("HTML reader requires the exact default or explicitly selected encoding route")
        };
        self.fragments = Arc::new(layout.fragment_targets);
        self.blocks = Arc::new(layout.blocks);
        self.assistant_selection=None;
        self.offset = 0;
        self.anchor_hint = None;
        self.search_excerpt = None;
        self.images.clear();
        Ok(self)
    }
    fn load_epub_target(
        mut self,
        reader: &mut EpubReader,
        target: &EpubLinkTarget,
    ) -> Result<Self> {
        self.set_rendered();let (layout, resolved) = reader.read_target_layout(target)?;
        self.page = resolved.target.chapter;
        self.count = reader.chapter_count();
        self.offset = resolved.block_index.unwrap_or(0);
        self.anchor_hint = resolved.target.fragment.map(|id| (self.offset, id));
        self.search_excerpt = None;
        self.fragments = Arc::new(layout.fragment_targets);
        self.blocks = Arc::new(layout.blocks);
        self.images.clear();
        Ok(self)
    }
}
fn verify_publication(lib: &Library, p: &Publication) -> Result<()> {
    let item = lib.load(&p.unit_id)?;
    anyhow::ensure!(
        item.attachments
            .iter()
            .any(|a| a.id == p.attachment_id && a.version == p.version && a.sha256 == p.sha256),
        "出版物原始版本已变化，不自动替换"
    );
    anyhow::ensure!(
        lib.verified_attachment_path(&p.unit_id, &p.attachment_id)? == p.path,
        "原件路径与阅读版本不一致"
    );
    Ok(())
}
/// The one source/render control always names its destination, including
/// while a source request is loading or failed. Kept separate from the
/// actual owner-bound callbacks so independent comparison panes can reuse it.
pub(super) fn publication_mode_toggle_spec(source:bool)->(&'static str,&'static str){
    if source{("publication-preview","reader.publication.view-rendered")}
    else{("publication-code","reader.publication.view-source")}
}
/// Neutral icon-only publication command. Current mode is indicated by
/// glyph contrast, never a colored tile; disabled controls are not clickable.
fn publication_toolbar_icon(id:impl Into<ElementId>,icon:&'static str,label:i18n::ActionText,enabled:bool,current:bool)->Stateful<Div>{
    let tip=label.full;
    let row=div().id(id).size(px(28.)).flex_shrink_0().flex().items_center().justify_center().rounded_md()
        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
        .child(ds::icon(icon,if current{ds::INK}else{ds::MUTED},17.));
    if enabled{row.tab_index(0).cursor_pointer().hover(|s|s.bg(rgb(ds::HOVER)))}else{row}
}
fn text_status_encoding(encoding:SourceEncoding)->&'static str{
    match encoding{
        SourceEncoding::Utf8=>"UTF-8",SourceEncoding::Utf8Bom=>"UTF-8 BOM",
        SourceEncoding::Utf16LeBom=>"UTF-16 LE BOM",SourceEncoding::Utf16BeBom=>"UTF-16 BE BOM",
        SourceEncoding::Utf32LeBom=>"UTF-32 LE BOM",SourceEncoding::Utf32BeBom=>"UTF-32 BE BOM",
        SourceEncoding::InvalidUtf8=>i18n::compact("reader.text-status.invalid-utf8"),
        SourceEncoding::InvalidUtf8Bom=>i18n::compact("reader.text-status.invalid-utf8-bom"),
        SourceEncoding::Unknown=>"—",
    }
}
fn text_status_line_ending(ending:Option<SourceLineEnding>)->&'static str{
    match ending{
        Some(SourceLineEnding::Lf)=>"LF",Some(SourceLineEnding::Crlf)=>"CRLF",Some(SourceLineEnding::Cr)=>"CR",
        Some(SourceLineEnding::Mixed)=>i18n::compact("reader.text-status.mixed-endings"),
        Some(SourceLineEnding::None)=>i18n::compact("reader.text-status.no-endings"),None=>"—",
    }
}
fn text_status_size(bytes:u64)->String{
    let mut value=bytes as f64;let mut unit=0;
    let units=["B","kB","MB","GB","TB","PB"];
    while unit+1<units.len()&&(value*100.).round()>=100_000.{value/=1000.;unit+=1;}
    format!("{value:.2} {}",units[unit])
}
fn text_status_cursor(position:Option<(u64,u64)>)->String{
    position.map_or_else(||"Ln —, Col —".into(),|(line,column)|format!("Ln {line}, Col {column}"))
}
impl Publication{
    /// Metadata coordinates match the displayed literal source: adopted
    /// decoded Unicode or verified original bytes, never raw bytes under a
    /// non-UTF-8 decoder. File size is still the physical original size.
    pub(super) fn text_coordinate_status(&self)->Option<&SourceTextStatus>{
        self.text_status.as_ref().filter(|meta|meta.bytes()==self.source_display_bytes())
    }
    pub(super) fn text_display_encoding(&self)->&'static str{
        if let Some(decoded)=self.decoded_text(){
            return match (decoded.encoding,decoded.bom){
                (TextEncoding::Utf16Le,true)=>"UTF-16 LE BOM",
                (TextEncoding::Utf16Be,true)=>"UTF-16 BE BOM",
                _=>decoded.encoding.label(),
            };
        }
        text_status_encoding(self.text_coordinate_status().map_or(SourceEncoding::Unknown,SourceTextStatus::encoding))
    }
    fn source_cursor_position(&self)->Option<(u64,u64)>{
        if !self.source_mode()||self.source_view.pending.is_some()||self.source_view.error{return None;}
        let page=self.source_view.page.as_ref().filter(|page|!page.escaped&&page.offset==self.source_view.offset)?;
        let selection=self.source_view.selection.as_ref()?;
        self.text_coordinate_status()?.cursor(page.offset,&page.display,selection.end)
    }
}
impl Workbench {
    pub(super) fn quick_managed_excerpt(&self)->Option<crate::quick_assistant_ui::QuickExcerptSelection>{
        if !self.reader_in_center()||self.comparison_open()||self.editable_text.active(){return None;}
        let p=self.publication.as_ref()?;
        let item=self.item.as_ref().filter(|m|self.selected.as_deref()==Some(m.id.as_str()))?;
        p.quick_material_source_excerpt(item)
    }
    /// Native, read-only projection of the *actual focused* publication.
    /// No document-body or index scan/IO here; reuse the existing exact
    /// visible-pane check; rendered text has no source cursor. A clicked
    /// source endpoint must match the exact current raw or decoded range.
    pub(super) fn reader_text_status(&self)->Option<Stateful<Div>>{
        if self.mode!=WorkbenchMode::Library||self.profiles.superseded_target().is_some(){return None;}
        let p=if self.comparison_open(){
            let pane=self.comparison.active();if self.comparison.loading(pane){return None;}
            let view=self.comparison.view(pane)?;
            let crate::reader_comparison::Document::Publication{publication,..}=view.document()else{return None};
            publication
        }else{self.publication.as_ref()?};
        if p.epub{return None;}
        let status=p.text_coordinate_status();
        let encoding=p.text_display_encoding();
        let ending=text_status_line_ending(status.and_then(SourceTextStatus::line_ending));
        let lines=status.and_then(SourceTextStatus::lines).map_or_else(||"—".into(),|n|n.to_string());
        let cursor=text_status_cursor(p.source_cursor_position());
        let line_label=i18n::format_text("reader.text-status.lines",&[("count",lines.clone())]);
        let language=if p.markdown{"Markdown"}else{"HTML"};
        // A read-only source view has no editor indentation setting. Avoid
        // guessing Spaces/Tab Size from content; show actual line endings.
        let visible=format!("{cursor}    {encoding}    {ending}    {language}    {line_label}    {}",text_status_size(p.bytes));
        let tip=i18n::format_text(if p.decoded_text().is_some(){"reader.text-status.decoded-tooltip"}else{"reader.text-status.tooltip"},&[("encoding",encoding.into()),("ending",ending.into()),
            ("lines",lines),("cursor",cursor),("bytes",p.bytes.to_string())]);
        Some(div().id("reader-text-status").min_w_0().max_w(gpui::relative(0.60)).flex_shrink_0().truncate().text_xs()
            .text_color(rgb(ds::MUTED)).child(visible)
            .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx)))
    }
    fn publication_owned(&self,owner:PublicationOwner)->Option<&Publication>{
        let p=match owner{
            PublicationOwner::Primary(_)=>self.publication.as_ref()?,
            PublicationOwner::Comparison(token,_)=>{
                let view=self.comparison.view(token.pane()).filter(|view|view.token()==token)?;
                let crate::reader_comparison::Document::Publication{publication,..}=view.document()else{return None};
                publication
            }
        };
        (p.view_id==owner.view()).then_some(p)
    }
    fn publication_owned_mut(&mut self,owner:PublicationOwner)->Option<&mut Publication>{
        let p=match owner{
            PublicationOwner::Primary(_)=>self.publication.as_mut()?,
            PublicationOwner::Comparison(token,_)=>{
                let view=self.comparison.view_mut(token)?;
                let crate::reader_comparison::Document::Publication{publication,..}=view.document_mut()else{return None};
                publication
            }
        };
        (p.view_id==owner.view()).then_some(p)
    }
    fn publication_at(&self,target:PublicationTarget)->Option<&Publication>{
        if !target.owner.comparison()&&self.comparison_open(){return None}
        self.publication_owned(target.owner).filter(|p|target.matches(p))
    }
    fn publication_at_mut(&mut self,target:PublicationTarget)->Option<&mut Publication>{
        if !target.owner.comparison()&&self.comparison_open(){return None}
        self.publication_owned_mut(target.owner).filter(|p|target.matches(p))
    }
    fn focus_publication(&mut self,owner:PublicationOwner,cx:&mut Context<Self>){
        if let PublicationOwner::Comparison(token,_)=owner{
            if self.publication_owned(owner).is_some(){self.focus_reader_comparison(token,cx);}
        }
    }
    pub(super) fn finish_comparison_publication_update(&mut self,update:ComparisonPublicationUpdate,cx:&mut Context<Self>){
        let Some(p)=self.publication_at_mut(update.target)else{return};
        match update.change{
            ComparisonPublicationChange::Page(next)=>{
                if (p.view_id,p.unit_id.as_str(),p.attachment_id.as_str(),p.version,p.sha256.as_str(),&p.path)
                    ==(next.view_id,next.unit_id.as_str(),next.attachment_id.as_str(),next.version,next.sha256.as_str(),&next.path){
                    *p=next;
                }else{return}
            }
            ComparisonPublicationChange::Image(key,image)=>{
                if p.images.len()>=8{p.images.clear();}
                p.images.insert(key,image);
            }
        }
        cx.notify();
    }
    fn publication_chapter_at(&mut self,target:PublicationTarget,page:u32,cx:&mut Context<Self>)->Result<()>{
        self.focus_publication(target.owner,cx);
        let current=self.publication_at(target).context("Stale publication viewport")?.clone();
        if !target.owner.comparison(){return self.publication_chapter(page,cx)}
        anyhow::ensure!(!current.epub&&current.is_streamed()&&(1..=current.count).contains(&page),"Invalid comparison document page");
        self.start_job(i18n::text("reader-label.publication.chapter-job"),true,move|lib,control|{
            anyhow::ensure!(lib.check_html_reader_binding(&current.unit_id,&current.attachment_id,current.version,&current.sha256,current.bytes)?==current.path,
                "Comparison HTML source changed");
            let publication=current.load_stream_page(page,&||!control.cancelled())?;control.check()?;
            Ok(jobs::Outcome{comparison_publication_update:Some(ComparisonPublicationUpdate{target,change:ComparisonPublicationChange::Page(publication)}),skip_refresh:true,..Default::default()})
        },cx)
    }

    pub fn open_publication(
        &mut self,
        id: String,
        name: String,
        epub: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.open_publication_at(id, name, epub, 1, cx)
    }
    pub fn open_publication_at(
        &mut self,
        id: String,
        name: String,
        epub: bool,
        chapter: u32,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.open_publication_checked(id, name, epub, chapter, None, cx)
    }
    pub(super) fn open_epub_search_chapter(
        &mut self,
        id: String,
        name: String,
        chapter: u32,
        attachment_version: u64,
        attachment_sha256: String,
        chapter_path: String,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.open_publication_checked(
            id,
            name,
            true,
            chapter,
            Some(SearchLocator::Epub {
                version: attachment_version,
                sha256: attachment_sha256,
                chapter_path,
            }),
            cx,
        )
    }
    pub(super) fn open_html_search_block(
        &mut self,
        id: String,
        name: String,
        version: u64,
        sha256: String,
        block_index: usize,
        fragment: Option<String>,
        byte_range: (usize, usize),
        heading_level: Option<u8>,
        match_offset: Option<usize>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.open_publication_checked(
            id,
            name,
            false,
            1,
            Some(SearchLocator::Html {
                version,
                sha256,
                block_index,
                fragment,
                byte_range,
                heading_level,
                match_offset,
            }),
            cx,
        )
    }
    fn open_publication_checked(
        &mut self,
        id: String,
        name: String,
        epub: bool,
        chapter: u32,
        expected: Option<SearchLocator>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.open_publication_checked_inner(id,name,epub,chapter,expected,None,cx)
    }
    /// Ordinary exact original-source admission (not a fabricated search
    /// hit). The existing parser, explicit encoding and renderer are reused.
    pub(super) fn open_publication_host_checked(
        &mut self,id:String,name:String,epub:bool,chapter:u32,
        host:crate::native_reader_host::ReaderSourceWitness,cx:&mut Context<Self>,
    )->Result<()>{
        self.open_publication_checked_inner(id,name,epub,chapter,None,Some(host),cx)
    }
    fn open_publication_checked_inner(
        &mut self,id:String,name:String,epub:bool,chapter:u32,
        expected:Option<SearchLocator>,host:Option<crate::native_reader_host::ReaderSourceWitness>,
        cx:&mut Context<Self>,
    )->Result<()>{
        let unit_id = self.selected_id()?;
        self.prepare_reader_open(&unit_id, &id, &format!("publication:{epub}"))?;
        let memory=self.tabs.pending_memory.clone();
        let (offset, fragment, prior_stream) = self
            .tabs
            .pending_location
            .as_ref()
            .and_then(|t| match &t.cursor {
                reader_tabs::Cursor::Publication {
                    offset, fragment, streamed, ..
                } => Some((*offset, fragment.clone(),*streamed)),
                _ => None,
            })
            .unwrap_or((0, None,false));
        let (offset, fragment) = if expected.is_some() {
            (0, None)
        } else {
            (offset, fragment)
        };
        self.start_reader_open_job(
            crate::i18n::text("reader-label.publication.parse-job"),
            true,
            (unit_id.clone(),id.clone(),None),
            move |lib, control| {
                control.check()?;let item = lib.load(&unit_id)?;
                let attachment = item
                    .attachments
                    .iter()
                    .find(|a| a.id == id)
                    .context("缺少出版物附件")?;
                if let Some(witness)=host.as_ref(){witness.verify(&item,attachment,None)?;}
                let version = attachment.version;
                if let Some(memory)=&memory{memory.match_original(&unit_id,&id,attachment,None,&attachment.sha256)?;}
                let markdown=!epub&&is_markdown(&attachment.media_type,&attachment.file_name);
                let html=!epub&&!markdown&&crate::html_attachment::is_html(&attachment.media_type,&attachment.file_name);
                if (markdown||html)&&let Some(encoding)=crate::reader_encoding::preferred_encoding(lib.root(),&unit_id,&id,version,&attachment.sha256)?{
                    anyhow::ensure!(expected.is_none(),"Open the attachment directly; indexed locations are unavailable for an explicit alternate decoding");
                    let location=reader_tabs::Location{unit:unit_id.clone(),attachment:id.clone(),version,title:name.clone(),cursor:reader_tabs::Cursor::Publication{epub:false,streamed:false,chapter:1,offset,fragment:None}};
                    let mut p=Publication::open_with_encoding(lib,&location,&attachment.sha256,encoding,&||!control.cancelled())?;
                    p.offset=offset.min(p.blocks.len().saturating_sub(1));
                    if let Some(memory)=&memory{let (source,_)=memory.publication_state(&p)?;if let Some(source)=source{p=p.load_source_view(lib.root(),source,&||!control.cancelled())?;}}
                    control.check()?;
                    return Ok(jobs::Outcome{publication:Some(p),skip_refresh:true,..Default::default()});
                }
                let html_publication=if html{
                    let location=reader_tabs::Location{unit:unit_id.clone(),attachment:id.clone(),version,title:name.clone(),cursor:reader_tabs::Cursor::Publication{epub:false,streamed:prior_stream,chapter,offset,fragment:fragment.clone()}};
                    let p=Publication::open_default_html(lib,&location,&attachment.sha256,attachment.size,chapter,expected.is_none()&&!prior_stream&&fragment.is_none(),&||!control.cancelled())?;
                    control.check()?;Some(p)
                }else{None};
                let path=if let Some(p)=html_publication.as_ref(){p.path.clone()}else{lib.verified_attachment_path(&unit_id,&id)?};
                match expected.as_ref() {
                    Some(SearchLocator::Epub {
                        version: target_version,
                        sha256,
                        chapter_path,
                    }) => {
                        anyhow::ensure!(
                            version == *target_version && attachment.sha256 == *sha256 && epub,
                            "EPUB 搜索命中属于不同原件版本；请重建索引，不自动跳转"
                        );
                        let chapter_info = EpubReader::open(&path)?.read_chapter(chapter)?;
                        anyhow::ensure!(
                            chapter_info.path == *chapter_path,
                            "EPUB 索引章节路径与原件不匹配；请重建索引"
                        );
                    }
                    Some(SearchLocator::Html {
                        version: target_version,
                        sha256,
                        ..
                    }) => {
                        anyhow::ensure!(
                            version == *target_version && attachment.sha256 == *sha256 && !epub,
                            "HTML 搜索命中属于不同原件版本；请重建索引，不自动跳转"
                        );
                    }
                    None => {}
                }
                let mut publication=match html_publication{
                    Some(p)=>p,
                    None=>Publication::fresh(path,name,epub,unit_id,id,version,attachment.sha256.clone(),attachment.size,markdown).load(chapter)?,
                };
                control.check()?;anyhow::ensure!(!prior_stream||publication.is_streamed(),"HTML streaming reading location no longer available");
                if publication.is_streamed(){
                    anyhow::ensure!(expected.is_none()&&fragment.is_none()&&(prior_stream||(chapter==1&&offset==0)),"Existing HTML index/fragment is not a verified stream location; open the attachment directly");
                }

                if let Some(SearchLocator::Html {
                    block_index,
                    fragment,
                    byte_range,
                    heading_level,
                    match_offset,
                    ..
                }) = expected.as_ref()
                {
                    anyhow::ensure!(
                        *block_index < publication.blocks.len(),
                        "HTML 索引块不存在；请重建索引"
                    );
                    if let Some(fragment) = fragment.as_ref() {
                        anyhow::ensure!(
                            publication.fragments.get(fragment) == Some(block_index),
                            "HTML 索引锚点与原件块不匹配、重复或不可见；请重建索引"
                        );
                        publication.anchor_hint = Some((*block_index, fragment.clone()));
                    }
                    let block = &publication.blocks[*block_index];
                    let actual_heading = match &block.kind {
                        LayoutKind::Heading { level } => Some(*level),
                        _ => None,
                    };
                    anyhow::ensure!(
                        actual_heading == *heading_level,
                        "HTML 索引标题级别与原件块不匹配"
                    );
                    let canonical = litshop_pdf::publication::html_index_block_text(block);
                    anyhow::ensure!(byte_range.0 < byte_range.1, "HTML 索引字节区间为空或倒置");
                    let excerpt = canonical
                        .get(byte_range.0..byte_range.1)
                        .context("HTML 索引字节范围越界或切断 UTF-8；请重建索引")?;
                    let (from,to,preview)=crate::workbench_ui::bounded_text_view(excerpt,*match_offset)?;
                    let label=if from==0&&to==excerpt.len(){crate::i18n::format_text("dynamic.publication.verified-block",&[("version",format!("{}",version)),("block",format!("{}",block_index)),("start",format!("{}",byte_range.0)),("end",format!("{}",byte_range.1))])}else{crate::i18n::format_text("dynamic.publication.verified-window",&[("version",format!("{}",version)),("block",format!("{}",block_index)),("start",format!("{}",byte_range.0)),("end",format!("{}",byte_range.1)),("from",format!("{}",byte_range.0+from)),("to",format!("{}",byte_range.0+to))])};
                    publication.search_excerpt=Some((*block_index,format!("{label}：\n{preview}")));
                    publication.offset = *block_index;
                    return Ok(jobs::Outcome {
                        publication: Some(publication),
                        skip_refresh: true,
                        ..Default::default()
                    });
                }
                publication.offset = if let Some(fragment) = fragment.as_ref() {
                    publication
                        .fragments
                        .get(fragment.strip_prefix('#').unwrap_or(fragment))
                        .copied()
                        .filter(|i| *i < publication.blocks.len())
                        .context("指定篇章锚点缺失、重复或不在可见内容中，不自动跳转")?
                } else {
                    offset.min(publication.blocks.len().saturating_sub(1))
                };
                if let Some(fragment) = fragment.as_ref() {
                    publication.anchor_hint = Some((
                        publication.offset,
                        fragment.strip_prefix('#').unwrap_or(fragment).to_owned(),
                    ));
                }
                if let Some(memory)=&memory{let (source,_)=memory.publication_state(&publication)?;if let Some(source)=source{publication=publication.load_source_view(lib.root(),source,&||!control.cancelled())?;}}
                control.check()?;
                Ok(jobs::Outcome {
                    publication: Some(publication),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn publication_chapter(&mut self, page: u32, cx: &mut Context<Self>) -> Result<()> {
        let current = self.publication.clone().context("未打开电子书")?;
        self.prepare_reader_open(
            &current.unit_id,
            &current.attachment_id,
            &format!("publication:{}", current.epub),
        )?;
        self.start_job(
            crate::i18n::text("reader-label.publication.chapter-job"),
            true,
            move |lib, control| {
                let publication=if current.is_streamed(){
                    anyhow::ensure!(lib.check_html_reader_binding(&current.unit_id,&current.attachment_id,current.version,&current.sha256,current.bytes)?==current.path,"HTML reader source binding changed");
                    let result=current.load_stream_page(page,&||!control.cancelled());control.check()?;result?
                }else{verify_publication(lib,&current)?;current.load(page)?};
                control.check()?;Ok(jobs::Outcome {
                    publication: Some(publication),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn publication_target(&mut self, target: EpubLinkTarget, cx: &mut Context<Self>) -> Result<()> {
        let current = self.publication.clone().context("未打开出版物")?;
        anyhow::ensure!(current.epub, "仅支持 EPUB 内部目录目标");
        self.prepare_reader_open(&current.unit_id, &current.attachment_id, "publication:true")?;
        self.start_job(
            crate::i18n::text("reader-label.publication.toc-job"),
            false,
            move |lib, _| {
                verify_publication(lib, &current)?;
                let mut reader = EpubReader::open(&current.path)?;
                Ok(jobs::Outcome {
                    publication: Some(current.load_epub_target(&mut reader, &target)?),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn publication_link(&mut self, link: String, cx: &mut Context<Self>) -> Result<()> {
        let current = self.publication.clone().context("未打开出版物")?;
        anyhow::ensure!(current.epub, "网页外部链接保持惰性显示");
        self.prepare_reader_open(&current.unit_id, &current.attachment_id, "publication:true")?;
        self.start_job(
            crate::i18n::text("reader-label.publication.link-job"),
            false,
            move |lib, _| {
                verify_publication(lib, &current)?;
                let mut reader = EpubReader::open(&current.path)?;
                let target = reader.resolve_layout_link(current.page, &link)?;
                Ok(jobs::Outcome {
                    publication: Some(current.load_epub_target(&mut reader, &target)?),
                    skip_refresh: true,
                    ..Default::default()
                })
            },
            cx,
        )
    }
    fn publication_image_at(&mut self,target:PublicationTarget,resource:String,cx:&mut Context<Self>)->Result<()>{
        self.focus_publication(target.owner,cx);
        let mut current=self.publication_at(target).context("Stale publication viewport")?.clone();
        self.start_job(i18n::text("reader-label.publication.image-job"),false,move|lib,_|{
                let data = if current.epub {
                    let mut epub = EpubReader::open(&current.path)?;
                    epub.read_image(&resource)?
                } else {
                    // No arbitrary local HTML links. Read only a resource listed in this exact attachment,
                    // and verify its original byte hash before handing it to the decoder.
                    let m = lib.load(&current.unit_id)?;
                    let attachment = m
                        .attachments
                        .iter()
                        .find(|a| a.id == current.attachment_id && a.version == current.version)
                        .context("附件不存在")?;
                    let root = current.path.parent().context("网页没有父目录")?;
                    let path = Path::new(&attachment.relative_path)
                        .parent()
                        .unwrap_or(Path::new(""))
                        .join(&resource);
                    let relative = path.to_string_lossy().replace('\\', "/");
                    let declared = attachment
                        .resources
                        .iter()
                        .find(|f| f.relative_path == relative)
                        .context("图片不属于此已保存网页快照")?;
                    anyhow::ensure!(attachment.sha256==current.sha256,"Publication source changed");
                    let data = read_html_image(&current.path, root, &resource)?;
                    use sha2::{Digest, Sha256};
                    let hash = Sha256::digest(&data.bytes)
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>();
                    anyhow::ensure!(
                        hash == declared.sha256 && data.bytes.len() as u64 == declared.size,
                        "网页图片资源校验失败"
                    );
                    data
                };
                let mut decoder = image::ImageReader::new(std::io::Cursor::new(data.bytes))
                    .with_guessed_format()?;
                let mut limits = image::Limits::default();
                limits.max_image_width = Some(8192);
                limits.max_image_height = Some(8192);
                limits.max_alloc = Some(48 * 1024 * 1024);
                decoder.limits(limits);
                let image = decoder.decode()?.thumbnail(900, 1000).to_rgba8();
                let mut reply = reader::PageReply {
                    page: 1,
                    pages: 1,
                    width: image.width(),
                    height: image.height(),
                    rgba: image.into_raw(),
                    text: String::new(),
                };
                let image=reader::PageImage::from_reply(&mut reply)?;
                if target.owner.comparison(){
                    return Ok(jobs::Outcome{comparison_publication_update:Some(ComparisonPublicationUpdate{target,change:ComparisonPublicationChange::Image(resource,image)}),skip_refresh:true,..Default::default()});
                }
                if current.images.len()>=8{current.images.clear();}
                current.images.insert(resource,image);
                Ok(jobs::Outcome{publication:Some(current),skip_refresh:true,..Default::default()})
        },cx)
    }
    fn publication_source_page_at(&mut self,target:PublicationTarget,offset:u64,cx:&mut Context<Self>)->Result<()>{
        self.profiles.require_current()?;
        self.focus_publication(target.owner,cx);
        let root=self.root.clone();let root_for_job=root.clone();
        let p=self.publication_at_mut(target).context("Publication not open")?;
        anyhow::ensure!(!p.epub&&offset%SOURCE_VIEW_BYTES==0&&(offset<p.source_display_bytes()||p.source_display_bytes()==0&&offset==0),"Invalid publication source page");
        let pending=p.source_view.request(offset);
        let owner=target.owner;let request=pending.request;let live=Arc::downgrade(&pending.live);
        let unit=p.unit_id.clone();let attachment=p.attachment_id.clone();
        let version=p.version;let sha=p.sha256.clone();let bytes=p.bytes;let decoded=p.encoded_text.clone();
        let executor=cx.background_executor().clone();
        cx.spawn(async move|weak,cx|{
            let result=executor.spawn(async move{
                let current=||live.upgrade().is_some_and(|l|l.load(Ordering::Acquire));
                if let Some(decoded)=decoded{read_decoded_source_view(&root_for_job,&unit,&attachment,version,&sha,bytes,&decoded,offset,&current)}
                else{read_source_view(&root_for_job,&unit,&attachment,version,&sha,bytes,offset,&current)}
            }).await;
            let _=weak.update(cx,|this,cx|{
                // An old worker cannot reopen a closed tab, switch a later
                // source/preview request or replace another attachment.
                if this.root==root{
                    if let Some(p)=this.publication_owned_mut(owner){
                        if p.source_view.finish(request,offset,result){cx.notify();}
                    }
                }
            });
        }).detach();cx.notify();Ok(())
    }
    fn selectable_publication_text(&self,p:&Publication,b:&LayoutBlock,index:usize,target:PublicationTarget,cx:&mut Context<Self>)->Option<Div>{
        let source=p.assistant_source();
        if !target.owner.comparison()&&source.is_none()&&p.decoded_text().is_none(){return None}

        let text=block_text(b)?;
        let selection=p.assistant_selection.as_ref().filter(|s|s.block==index).map(BlockSelection::range);
        // Non-overlapping highlight runs, split at the current selection
        // boundaries. Bold/italic/code/link visual emphasis survives selection.
        let mut highlights=Vec::new();let mut start=0usize;
        for run in &b.runs{
            let end=start+run.text.len();if end==start{continue;}
            let mut points=vec![start,end];
            if let Some(range)=selection.as_ref(){
                if range.start>start&&range.start<end{points.push(range.start);}
                if range.end>start&&range.end<end{points.push(range.end);}
            }
            points.sort_unstable();points.dedup();
            for pair in points.windows(2){let selected=selection.as_ref().is_some_and(|s|s.start<=pair[0]&&pair[1]<=s.end);
                highlights.push((pair[0]..pair[1],gpui::HighlightStyle{
                    font_weight:run.bold.then_some(gpui::FontWeight::BOLD),
                    font_style:run.italic.then_some(gpui::FontStyle::Italic),
                    background_color:if selected{Some(rgb(ds::SELECTED).into())}else if run.code{Some(rgb(0xE9EDF1).into())}else{None},
                    color:run.link.as_ref().map(|_|rgb(ACCENT).into()),
                    underline:run.link.as_ref().map(|_|gpui::UnderlineStyle{thickness:px(1.),color:None,wavy:false}),
                    ..Default::default()
                }));
            }
            start=end;
        }
        let styled=gpui::StyledText::new(text.clone()).with_highlights(highlights);
        let layout=styled.layout().clone();let move_layout=layout.clone();let end_layout=layout.clone();let out_layout=layout.clone();
        let source_missing=source.is_none();
        let move_source=source.clone();let end_source=source.clone();let out_source=source.clone();
        let text=Arc::new(text);let move_text=text.clone();let end_text=text.clone();let out_text=text.clone();
        let mut row=div().w_full().min_w_0().flex().flex_col().gap_1()
            .child(div().id((SharedString::from(format!("publication-selectable-{}",target.owner.view())),index)).w_full().min_w_0().cursor(gpui::CursorStyle::IBeam)
                .child(styled)
                .on_mouse_down(gpui::MouseButton::Left,cx.listener(move|this,event:&gpui::MouseDownEvent,_,cx|{
                    if target.owner.comparison()&&(this.comparison.divider_pressed()||cx.has_active_drag()){return;}
                    this.focus_publication(target.owner,cx);
                    let Some(p)=this.publication_at_mut(target).filter(|p|!p.source_mode()&&(target.owner.comparison()||p.assistant_source()==source))else{return;};
                    let at=valid_layout_index(&layout,event.position,&text);
                    p.assistant_selection=Some(BlockSelection{block:index,start:at,end:at,dragging:true});cx.notify();
                }))
                .on_mouse_move(cx.listener(move|this,event:&gpui::MouseMoveEvent,_,cx|{
                    if target.owner.comparison()&&(this.comparison.divider_pressed()||cx.has_active_drag()){return;}
                    if !event.dragging(){return;}
                    let Some(s)=this.publication_at_mut(target).filter(|p|!p.source_mode()&&(target.owner.comparison()||p.assistant_source()==move_source)).and_then(|p|p.assistant_selection.as_mut()).filter(|s|s.block==index&&s.dragging)else{return;};
                    let at=valid_layout_index(&move_layout,event.position,&move_text);
                    if at!=s.end{s.end=at;cx.notify();}
                }))
                .on_mouse_up(gpui::MouseButton::Left,cx.listener(move|this,event:&gpui::MouseUpEvent,_,cx|{
                    if target.owner.comparison()&&(this.comparison.divider_pressed()||cx.has_active_drag()){return;}
                    let Some(s)=this.publication_at_mut(target).filter(|p|!p.source_mode()&&(target.owner.comparison()||p.assistant_source()==end_source)).and_then(|p|p.assistant_selection.as_mut()).filter(|s|s.block==index&&s.dragging)else{return;};
                    s.end=valid_layout_index(&end_layout,event.position,&end_text);s.dragging=false;cx.notify();
                }))
                .on_mouse_up_out(gpui::MouseButton::Left,cx.listener(move|this,event:&gpui::MouseUpEvent,_,cx|{
                    if target.owner.comparison()&&(this.comparison.divider_pressed()||cx.has_active_drag()){return;}
                    let Some(s)=this.publication_at_mut(target).filter(|p|!p.source_mode()&&(target.owner.comparison()||p.assistant_source()==out_source)).and_then(|p|p.assistant_selection.as_mut()).filter(|s|s.block==index&&s.dragging)else{return;};
                    s.end=valid_layout_index(&out_layout,event.position,&out_text);s.dragging=false;cx.notify();
                })));
        if target.owner.comparison()||p.decoded_text().is_some()&&source_missing{
            if let Some(selection)=p.assistant_selection.as_ref().filter(|s|s.block==index&&!s.dragging&&!s.range().is_empty()){
                if let Some(selected)=block_text(b).and_then(|text|text.get(selection.range()).map(str::to_owned)){
                    row=row.child(div().flex().justify_end().child(ds::action((SharedString::from(format!("compare-publication-copy-{}",target.owner.view())),index),"copy",i18n::action("reader.compare.copy-selection"),false)
                        .on_click(cx.listener(move|this,_,_,cx|{
                            if this.publication_at(target).and_then(|p|p.assistant_selection.as_ref().filter(|s|s.block==index&&!s.dragging)
                                .and_then(|s|p.blocks.get(index).and_then(block_text).and_then(|text|text.get(s.range()).map(str::to_owned)))).as_ref()==Some(&selected){
                                cx.write_to_clipboard(ClipboardItem::new_string(selected.clone()));
                            }
                        }))));
                }
            }
        }else if let Some(selection)=p.assistant_selection(index){
            row=row.child(div().flex().justify_end().gap_1().children(
                crate::reader_assistant_ui::reader_selection_actions().into_iter().map(|(purpose,id,icon,label)|{
                    let selection=selection.clone();
                    ds::action((id,index),icon,crate::i18n::action(label),false)
                        .on_click(cx.listener(move|this,_,window,cx|{
                            if this.publication.as_ref().and_then(|p|p.assistant_selection(index)).as_ref()==Some(&selection){
                                if let Err(e)=this.open_reader_assistant(selection.clone(),purpose,window,cx){this.report(Err(e),"");}
                            }cx.notify();
                        }))
                })));
        }else if p.markdown&&p.assistant_selection.as_ref().is_some_and(|s|s.block==index&&!s.dragging&&!s.range().is_empty()){
            row=row.child(muted(crate::i18n::text("reader.assistant.selection-unavailable")));
        }
        Some(row)
    }
    fn pub_block(&self, p: &Publication, b: &LayoutBlock, i: usize,target:PublicationTarget, cx: &mut Context<Self>) -> Div {
        let mut row = div().w_full().min_w_0().flex_shrink_0().flex().flex_col().gap_1().p_1();
        match &b.kind {
            LayoutKind::Heading { level } => {
                row = row
                    .text_size(px((23. - *level as f32 * 2.).max(14.)))
                    .font_weight(gpui::FontWeight::BOLD);
            }
            LayoutKind::Quote => {
                row = row.border_l_2().border_color(rgb(BORDER)).pl_3().italic();
            }
            LayoutKind::Code => {
                row = row.bg(rgb(0xE9EDF1)).font_family("monospace").p_2();
            }
            LayoutKind::ListItem { ordered } => {
                row = row
                    .pl_3()
                    .child(muted(if *ordered { "编号条目" } else { "•" }));
            }
            LayoutKind::TableRow => {
                if !b.table_cells.is_empty() {
                    return row.child(div().flex().children(b.table_cells.iter().map(|cell| {
                        let mut col = div()
                            .flex_grow()
                            .border_1()
                            .border_color(rgb(BORDER))
                            .p_2()
                            .child(cell.text.clone());
                        if cell.header {
                            col = col.font_weight(gpui::FontWeight::BOLD).bg(rgb(0xE9EDF1));
                        }
                        col
                    })));
                }
                row = row.border_b_1().border_color(rgb(BORDER)).p_2();
            }
            LayoutKind::Formula {
                expression,
                notation,
            } => {
                return row.child(
                    div()
                        .font_family("monospace")
                        .p_2()
                        .bg(rgb(0xF2F6F8))
                        .child(format!("{notation}: {expression}")),
                );
            }
            LayoutKind::Media {
                resource,
                media_type,
                label,
            } => {
                return row.child(muted(crate::i18n::format_text("dynamic.publication.embedded-media",&[("label",format!("{label}")),("media_type",format!("{media_type}")),("resource",format!("{resource}"))])));
            }
            LayoutKind::Divider => {
                return row.border_b_1().border_color(rgb(BORDER));
            }
            LayoutKind::Image { resource, alt } => {
                let key = resource.clone();
                if let Some(frame) = p.images.get(resource) {
                    let w = frame.width.min(640) as f32;
                    let h = w * frame.height as f32 / frame.width as f32;
                    return row
                        .child(img(frame.image.clone()).w(px(w)).h(px(h)))
                        .child(muted(alt.clone()));
                }
                return row.child(muted(crate::i18n::format_text("dynamic.publication.image",&[("alt",format!("{alt}"))]))).child(
                    button((SharedString::from(format!("pub-image-{}",target.owner.view())), i), crate::i18n::action("pub-image")).on_click(cx.listener(
                        move |this, _, _, cx| {
                            if let Err(e) = this.publication_image_at(target,key.clone(), cx) {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        },
                    )),
                );
            }
            _ => {}
        }
        if let Some(text)=self.selectable_publication_text(p,b,i,target,cx){return row.child(text);}
        if !p.epub{
            // Streamed HTML and non-selectable long blocks still render
            // continuous actual text runs, not min-content flex fragments.
            let mut text=String::new();let mut highlights=Vec::new();
            for run in &b.runs{
                let part=if p.is_streamed(){run.text.clone()}else{run.text.chars().take(12000).collect::<String>()};
                let from=text.len();text.push_str(&part);if from==text.len(){continue;}
                highlights.push((from..text.len(),gpui::HighlightStyle{
                    font_weight:run.bold.then_some(gpui::FontWeight::BOLD),
                    font_style:run.italic.then_some(gpui::FontStyle::Italic),
                    background_color:run.code.then_some(rgb(0xE9EDF1).into()),
                    color:run.link.as_ref().map(|_|rgb(ACCENT).into()),
                    underline:run.link.as_ref().map(|_|gpui::UnderlineStyle{thickness:px(1.),color:None,wavy:false}),..Default::default()
                }));
            }
            return row.child(div().w_full().min_w_0().whitespace_normal().child(gpui::StyledText::new(text).with_highlights(highlights)));
        }
        row.child(
            div()
                .flex()
                .flex_wrap()
                .gap_1()
                .children(b.runs.iter().enumerate().map(|(run_index, run)| {
                    let display=if p.is_streamed(){run.text.clone()}else{run.text.chars().take(12000).collect::<String>()};
                    let mut text = div().min_w_0().whitespace_normal().child(display);
                    if run.bold {
                        text = text.font_weight(gpui::FontWeight::BOLD)
                    }
                    if run.italic {
                        text = text.italic()
                    }
                    if run.code {
                        text = text.font_family("monospace").bg(rgb(0xE9EDF1));
                    }
                    if let Some(link) = &run.link {
                        text = text
                            .text_color(rgb(ACCENT))
                            .underline()
                            .child(muted(format!(
                                " [{}]",
                                link.chars().take(300).collect::<String>()
                            )));
                        if p.epub
                            && !link.contains(':')
                            && !link.starts_with('/')
                            && !link.contains('?')
                        {
                            let target = link.clone();
                            text = text.child(
                                button(
                                    SharedString::from(format!("pub-link-{i}-{run_index}")),
                                    crate::i18n::action("pub-link"),
                                )
                                .on_click(cx.listener(
                                    move |this, _, _, cx| {
                                        if let Err(e) = this.publication_link(target.clone(), cx) {
                                            this.report(Err(e), "");
                                        }
                                        cx.notify();
                                    },
                                )),
                            );
                        }
                    }
                    text
                })),
        )
    }
    fn selectable_comparison_source(&self,p:&Publication,page:&SourceViewPage,target:PublicationTarget,cx:&mut Context<Self>)->Div{
        // Only exact UTF-8 source bytes. Escaped malformed/split data stays
        // visible literal text, never selected/copied as though it were UTF-8.
        let row=div().w_full().min_w_0().flex_shrink_0().font_family("monospace").text_sm().line_height(px(20.)).whitespace_normal();
        if page.escaped{return row.child(gpui::StyledText::new(page.display.clone()))}
        let highlights=p.source_view.selection.as_ref().map(SourceSelection::range).filter(|range|
            !range.is_empty()&&page.display.get(range.clone()).is_some()).map(|range|vec![(range,gpui::HighlightStyle{
                background_color:Some(rgb(ds::SELECTED).into()),..Default::default()
            })]).unwrap_or_default();
        let styled=gpui::StyledText::new(page.display.clone()).with_highlights(highlights);
        let layout=styled.layout().clone();let move_layout=layout.clone();let end_layout=layout.clone();let out_layout=layout.clone();
        let text=Arc::new(page.display.clone());let moved=text.clone();let ended=text.clone();let outside=text.clone();
        row.child(div().id(SharedString::from(format!("compare-source-select-{}-{}",target.owner.view(),page.offset))).w_full().min_w_0().whitespace_normal().cursor(gpui::CursorStyle::IBeam)
            .child(styled)
            .on_mouse_down(gpui::MouseButton::Left,cx.listener(move|this,event:&gpui::MouseDownEvent,_,cx|{
                if target.owner.comparison()&&(this.comparison.divider_pressed()||cx.has_active_drag()){return;}
                if this.publication_at_mut(target).is_none(){return;}
                this.focus_publication(target.owner,cx);
                let Some(p)=this.publication_at_mut(target).filter(|p|p.source_view.page.as_ref().is_some_and(|pg|!pg.escaped))else{return};
                let at=valid_layout_index(&layout,event.position,&text);
                p.source_view.selection=Some(SourceSelection{start:at,end:at,dragging:true});cx.notify();
            }))
            .on_mouse_move(cx.listener(move|this,event:&gpui::MouseMoveEvent,_,cx|{
                if target.owner.comparison()&&(this.comparison.divider_pressed()||cx.has_active_drag()){return;}
                if !event.dragging(){return}
                let Some(s)=this.publication_at_mut(target).and_then(|p|p.source_view.selection.as_mut()).filter(|s|s.dragging)else{return};
                s.end=valid_layout_index(&move_layout,event.position,&moved);cx.notify();
            }))
            .on_mouse_up(gpui::MouseButton::Left,cx.listener(move|this,event:&gpui::MouseUpEvent,_,cx|{
                if target.owner.comparison()&&(this.comparison.divider_pressed()||cx.has_active_drag()){return;}
                let Some(s)=this.publication_at_mut(target).and_then(|p|p.source_view.selection.as_mut()).filter(|s|s.dragging)else{return};
                s.end=valid_layout_index(&end_layout,event.position,&ended);s.dragging=false;cx.notify();
            }))
            .on_mouse_up_out(gpui::MouseButton::Left,cx.listener(move|this,event:&gpui::MouseUpEvent,_,cx|{
                if target.owner.comparison()&&(this.comparison.divider_pressed()||cx.has_active_drag()){return;}
                let Some(s)=this.publication_at_mut(target).and_then(|p|p.source_view.selection.as_mut()).filter(|s|s.dragging)else{return};
                s.end=valid_layout_index(&out_layout,event.position,&outside);s.dragging=false;cx.notify();
            })))
    }
    fn render_document_publication(&self,p:&Publication,owner:PublicationOwner,viewport:&PublicationViewport,comparison:Option<ComparisonPublicationGeometry>,cx:&mut Context<Self>)->AnyElement{
        let view=p.view_id;let source=p.source_mode();let target=PublicationTarget::new(owner,p);
        // Retain the verified original identity for the tab and exact reopen;
        // undecoded byte diagnostics are not a readable document or a source
        // viewer, and must not expose controls that imply otherwise.
        let unresolved=p.undecoded_original;
        let start=p.offset.min(p.blocks.len());let end=(start+BLOCK_PAGE).min(p.blocks.len());
        let busy=p.source_view.pending.is_some();
        let offset=p.source_view.offset;let display_size=p.source_display_bytes();let source_end=(offset+SOURCE_VIEW_BYTES).min(display_size);
        let (prev,next,parts)=if unresolved{(false,false,None)}else if source{
            (offset>0&&!busy,source_end<display_size&&!busy,publication_parts(offset,source_end,display_size,SOURCE_VIEW_BYTES))
        }else if p.is_streamed(){
            (p.page>1,p.page<p.count,(p.count>1).then_some((u64::from(p.page),u64::from(p.count))))
        }else{
            (start>0,end<p.blocks.len(),publication_parts(start as u64,end as u64,p.blocks.len() as u64,BLOCK_PAGE as u64))
        };
        let show_navigation=parts.is_some();
        let indicator=parts.map(|(part,parts)|i18n::format_text("reader.publication.part",&[("part",part.to_string()),("parts",parts.to_string())]));
        let previous_page=p.page.saturating_sub(1);let next_page=p.page.saturating_add(1);
        let streamed=p.is_streamed();
        let copied=if unresolved{None}else if source{
            p.source_view.page.as_ref().filter(|page|!page.escaped).map(|page|p.source_view.selected_text().unwrap_or(&page.display).to_owned())
        }else{Some(p.blocks[start..end].iter().map(|block|block.runs.iter().map(|run|run.text.as_str()).collect::<String>()).collect::<Vec<_>>().join("\n"))};
        let can_copy=copied.is_some();
        let (toggle_icon,toggle_label)=publication_mode_toggle_spec(source);
        let toolbar=div().w_full().min_w_0().when(owner.comparison(),|d|d.min_w(px(320.)))
            .h(px(36.)).flex_shrink_0().px_3().flex().items_center().gap_1()
            .border_b_1().border_color(rgb(ds::LINE))
            .child(div().min_w_0().max_w(px(180.)).when(owner.comparison(),|d|d.flex_1()).truncate().text_sm().child(p.name.clone()))
            .children(show_navigation.then(||publication_toolbar_icon("publication-previous","chevron-left",i18n::action("reader.publication.previous-part"),prev,false)
                .when(prev,|d|d.on_click(cx.listener(move|this,_,_,cx|{
                    if this.publication_at(target).is_none(){return;}this.focus_publication(owner,cx);
                    if source{let result=this.publication_source_page_at(target,offset.saturating_sub(SOURCE_VIEW_BYTES),cx);this.report(result,"");}
                    else if streamed{let result=this.publication_chapter_at(target,previous_page,cx);this.report(result,"");}
                    else if let Some(p)=this.publication_at_mut(target){p.offset=start.saturating_sub(BLOCK_PAGE);p.render_scroll_epoch=p.render_scroll_epoch.wrapping_add(1);p.assistant_selection=None;}
                    cx.notify();
                })))))
             .children(indicator.map(|indicator|div().min_w_0().text_xs().text_color(rgb(ds::MUTED))
                .when(owner.comparison(),|d|d.flex_shrink_0().whitespace_nowrap())
                .when(!owner.comparison(),|d|d.max_w(px(250.)).truncate()).child(indicator)))
            .children(show_navigation.then(||publication_toolbar_icon("publication-next","chevron-right",i18n::action("reader.publication.next-part"),next,false)
                .when(next,|d|d.on_click(cx.listener(move|this,_,_,cx|{
                    if this.publication_at(target).is_none(){return;}this.focus_publication(owner,cx);
                    if source{let result=this.publication_source_page_at(target,offset+SOURCE_VIEW_BYTES,cx);this.report(result,"");}
                    else if streamed{let result=this.publication_chapter_at(target,next_page,cx);this.report(result,"");}
                    else if let Some(p)=this.publication_at_mut(target){p.offset=end;p.render_scroll_epoch=p.render_scroll_epoch.wrapping_add(1);p.assistant_selection=None;}
                    cx.notify();
                })))))
            .child(div().flex_1().min_w_0())
            .children(p.assistant_source().filter(|_|!owner.comparison()).map(|_|publication_toolbar_icon("publication-reader-assistant-history","list",i18n::action("reader.assistant.history"),true,false)
                .on_click(cx.listener(move|this,_,_,cx|{if this.publication.as_ref().is_some_and(|p|p.view_id==view){this.toggle_reader_assistant_history(cx);}}))))
            .children((!unresolved).then(||publication_toolbar_icon("copy-pub","copy",i18n::action(if source&&p.source_view.selected_text().is_some(){"reader.compare.copy-selection"}else if source{"reader.publication.copy-source"}else{"copy-pub"}),can_copy,false)
                .when(can_copy,|d|d.on_click(cx.listener(move|this,_,_,cx|{
                    if let Some(p)=this.publication_at(target).filter(|p|!source||p.source_view.page.as_ref().is_some_and(|page|page.offset==offset&&!page.escaped)){
                        let current=if source{p.source_view.page.as_ref().filter(|page|!page.escaped)
                            .map(|page|p.source_view.selected_text().unwrap_or(&page.display).to_owned())}else{copied.clone()};
                        if let Some(text)=current{cx.write_to_clipboard(ClipboardItem::new_string(text));}
                    }
                })))))
            .children((!unresolved).then(||publication_toolbar_icon("publication-view-toggle",toggle_icon,i18n::action(toggle_label),true,false)
                .on_click(cx.listener(move|this,_,_,cx|{
                    // Primary and both comparison panes use the same one
                    // destination action. A queued input from an old pane,
                    // replacement, page or same-offset mode cycle is inert.
                    if this.publication_at_mut(target).is_none(){return;}
                    if source{
                        this.focus_publication(owner,cx);
                        if let Some(p)=this.publication_at_mut(target){p.set_rendered();cx.notify();}
                    }else{
                        let result=this.publication_source_page_at(target,offset,cx);this.report(result,"");
                    }
                }))));
        let mut content=div().w_full().min_w_0().flex_shrink_0().px_4().py_3().flex().flex_col().gap_3()
            .when_some(comparison,|d,g|d.w(px(g.viewport)).pl(px(g.gutter)).pr(px(g.gutter)));
        if unresolved{
            content=content.child(div().w_full().min_w_0().whitespace_normal().text_sm().text_color(rgb(ds::MUTED))
                .child(i18n::text("reader.encoding.original-only"))
                .when_some(comparison,|d,g|d.w(px(g.body))));
        }else if source{
            if let Some(encoding)=p.selected_encoding(){content=content.child(muted(format!("{} · {}",i18n::text("reader.encoding.decoded-text"),encoding.label())));}
            if busy{content=content.child(div().w_full().text_sm().text_color(rgb(ds::MUTED)).child(i18n::text("reader.publication.source-loading")));}
            else if p.source_view.error{content=content.child(div().w_full().text_sm().text_color(rgb(ds::MUTED)).child(i18n::text("reader.publication.source-unavailable")));}
            else if let Some(page)=p.source_view.page.as_ref(){
                if page.escaped{content=content.child(div().w_full().text_sm().text_color(rgb(ds::MUTED)).child(i18n::text("reader.publication.source-escaped")));}
                if page.length==0{content=content.child(muted(i18n::text("reader.publication.source-empty")));}
                else{content=content.child(self.selectable_comparison_source(p,page,target,cx)
                    .when_some(comparison,|d,g|d.w(px(g.body))));}
            }
        }else{
            content=content.children(p.search_excerpt.as_ref().filter(|(block,_)|*block>=start&&*block<end)
                .map(|(_,excerpt)|div().w_full().min_w_0().flex_shrink_0().text_color(rgb(ds::MUTED)).child(excerpt.clone())
                    .when_some(comparison,|d,g|d.w(px(g.body)))))
                .children(p.blocks[start..end].iter().enumerate().map(|(i,b)|self.pub_block(p,b,i+start,target,cx)
                    .when_some(comparison,|d,g|d.w(px(g.body)))));
        }
        // Fixed toolbar; all remaining center area is the reading viewport.
        // No inset card, border, max-width paper or artificial blank spacer.
        let scroll=viewport.handle(p);
        let toolbar=if owner.comparison(){
            div().w_full().min_w_0().flex_shrink_0().flex().items_center()
                .when_some(comparison,|d,g|d.w(px(g.viewport)))
                .child(div().id(SharedString::from(format!("compare-publication-toolbar-{view}"))).flex_1().min_w_0().overflow_x_scroll().child(toolbar))
                .children(matches!(owner,PublicationOwner::Comparison(token,_) if token.pane()==crate::reader_comparison::PaneId::Right)
                    .then(||ds::action("compare-publication-close","close",i18n::action("reader.compare.close"),false)
                        .on_click(cx.listener(move|this,_,_,cx|{if this.publication_at(target).is_some(){this.comparison.clear();cx.notify();}}))))
        }else{toolbar};
        div().id(SharedString::from(format!("publication-reader-{view}"))).min_w_0().min_h_0().flex_1().h_full().flex().flex_col().bg(rgb(ds::SURFACE)).overflow_hidden()
            .when_some(comparison,|d,g|d.w(px(g.viewport)))
            .child(toolbar)
            .child(div().id(SharedString::from(format!("publication-document-scroll-{view}-{source}-{}",if source{offset}else{p.offset as u64}))).w_full().min_w_0().flex_1().min_h_0().overflow_y_scroll().track_scroll(&scroll).flex().flex_col()
                .when_some(comparison,|d,g|d.w(px(g.viewport))).child(content))
            .into_any_element()
    }
    pub(super) fn render_comparison_publication(&self,token:crate::reader_comparison::PaneToken,p:&Publication,viewport:&PublicationViewport,pane_width:f32,cx:&mut Context<Self>)->AnyElement{
        self.render_document_publication(p,PublicationOwner::Comparison(token,p.view_id),viewport,Some(ComparisonPublicationGeometry::new(pane_width)),cx)
    }
    pub fn render_publication(&self, cx: &mut Context<Self>) -> AnyElement {
        let p = self.publication.as_ref().unwrap();
        let owner=PublicationOwner::Primary(p.view_id);
        if !p.epub{return self.render_document_publication(p,owner,&self.publication_viewport,None,cx);}
        let target=PublicationTarget::new(owner,p);
        let start = p.offset.min(p.blocks.len());
        let end = (start + BLOCK_PAGE).min(p.blocks.len());
        let copied = p.blocks[start..end]
            .iter()
            .map(|b| {
                b.runs
                    .iter()
                    .map(|r| r.text.as_str())
                    .collect::<Vec<_>>()
                    .join("")
            })
            .collect::<Vec<_>>()
            .join("\n");
        let prev = p.page.saturating_sub(1);
        let next = p.page + 1;
        div().id("publication-reader").flex_1().min_w_0().h_full().overflow_y_scroll().p_4().flex().flex_col().gap_2()
           .child(heading(p.name.clone()))
           .child(muted(crate::i18n::text(if p.markdown{"reader.assistant.markdown-layout"}else if p.is_streamed(){"reader.html-stream.layout"}else{"ui.publication-ui.offline-semantic-layout-of-headings-paragraphs-lists-link-markers-code-a"})))
           .child(div().flex().flex_wrap().gap_2()
              .child(button("close-pub",crate::i18n::action("close-pub")).on_click(cx.listener(|this,_,_,cx|{this.close_active_view();cx.notify();})))
              .children((p.page>1).then(||button("prev-chapter",crate::i18n::action(if p.is_streamed(){"reader-prev"}else{"prev-chapter"})).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.publication_chapter(prev,cx){this.report(Err(e),"");}cx.notify();}))))
              .child(muted(if p.is_streamed(){crate::i18n::format_text("reader.html-stream.page",&[("page",p.page.to_string()),("pages",p.count.to_string())])}else{crate::i18n::format_text("dynamic.publication.chapter-block",&[("chapter",format!("{}",p.page)),("chapters",format!("{}",p.count)),("start",format!("{}",start)),("end",format!("{}",end)),("total",format!("{}",p.blocks.len()))])}))
              .children((p.page<p.count).then(||button("next-chapter",crate::i18n::action(if p.is_streamed(){"reader-next"}else{"next-chapter"})).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.publication_chapter(next,cx){this.report(Err(e),"");}cx.notify();}))))
              .children((start>0).then(||button("prev-chunk",crate::i18n::action("prev-chunk")).on_click(cx.listener(move|this,_,_,cx|{if let Some(p)=this.publication.as_mut(){p.offset=start.saturating_sub(BLOCK_PAGE);p.assistant_selection=None;}cx.notify();}))))
              .children((end<p.blocks.len()).then(||button("next-chunk",crate::i18n::action("next-chunk")).on_click(cx.listener(move|this,_,_,cx|{if let Some(p)=this.publication.as_mut(){p.offset=end;p.assistant_selection=None;}cx.notify();}))))
              .children(p.assistant_source().map(|_|crate::design_system::action("publication-reader-assistant-history","list",crate::i18n::action("reader.assistant.history"),false).on_click(cx.listener(|this,_,_,cx|this.toggle_reader_assistant_history(cx)))))
              .child(button("copy-pub",crate::i18n::action("copy-pub")).on_click(cx.listener(move|_,_,_,cx|cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))))))
           .children(p.epub.then(||card()
             .child(button("epub-toc-toggle",if p.navigation_visible{crate::i18n::action("epub-toc-toggle-collapse")}else{crate::i18n::action("epub-toc-toggle")}).on_click(cx.listener(|this,_,_,cx|{if let Some(p)=this.publication.as_mut(){p.navigation_visible=!p.navigation_visible;}cx.notify();})))
             .children(p.navigation_issue.as_ref().map(|e|muted(crate::i18n::format_text("dynamic.publication.toc-error",&[("error",format!("{e}"))]))))
             .children(p.navigation_visible.then(||p.navigation.as_ref().map(|nav|{
                 div().flex().flex_col().gap_1().child(muted(crate::i18n::format_text("dynamic.publication.toc-source",&[("source",format!("{:?}",nav.source)),("count",format!("{}",nav.entries.len()))])))
                    .children(nav.warnings.iter().take(12).map(|w|muted(w.chars().take(200).collect::<String>())))
                    .child(uniform_list("epub-navigation",nav.entries.len(),cx.processor(|this:&mut Workbench,range:std::ops::Range<usize>,_,cx|{
                       range.filter_map(|i|this.publication.as_ref()?.navigation.as_ref()?.entries.get(i).cloned().map(|entry|{
                          let text=entry.label.clone();
                          div().h(px(48.)).pl(px(entry.depth.min(14) as f32*12.)).flex().flex_col().gap_1()
                            .children(entry.target.clone().map(|destination|button(("toc-target",i),crate::i18n::data(text.clone())).on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.publication_target(destination.clone(),cx){this.report(Err(e),"");}cx.notify();}))))
                            .children(entry.target.is_none().then(||muted(format!("{} · {}",text,entry.unresolved_reason.unwrap_or_else(||crate::i18n::text("reader-label.annotation.unmapped").into())))))
                       })).collect::<Vec<_>>()
                    })).h(px(190.)))
             })).flatten())
           ))
           .children(p.search_excerpt.as_ref().filter(|(block,_)|*block>=start&&*block<end).map(|(_,excerpt)|card().child(muted(excerpt.clone()))))
           .child(card().children(p.blocks[start..end].iter().enumerate().map(|(i,b)|self.pub_block(p,b,i+start,target,cx))))
           .into_any_element()
    }
}

#[cfg(test)]mod reader_selection_tests{
    use super::*;
    use litshop_core::reader_assistant::{ReaderAssistantAnchor,ReaderAssistantKey,ReaderAssistantKind};
    #[test]fn comparison_publication_geometry_uses_exact_pane_width(){
        for (pane,body) in [(0.,0.),(20.,0.),(240.,208.),(300.,268.),(570.,538.)]{
            let g=ComparisonPublicationGeometry::new(pane);
            assert_eq!(g.viewport,pane);assert_eq!(g.body,body);
            assert_eq!(g.body+2.*g.gutter,g.viewport);
        }
        let narrow=ComparisonPublicationGeometry::new(300.);
        let wide=ComparisonPublicationGeometry::new(570.);
        assert_eq!(wide.body-narrow.body,wide.viewport-narrow.viewport);
        assert_eq!(ComparisonPublicationGeometry::new(f32::NAN).viewport,0.);
    }
    fn markdown_file(path:PathBuf,raw:&str,version:u64)->Result<Publication>{
        let sha256=format!("{:x}",Sha256::digest(raw.as_bytes()));
        Publication::fresh(path,"paper.md".into(),false,"00000000-0000-4000-8000-000000000001".into(),"00000000-0000-4000-8000-000000000002".into(),version,sha256,raw.len() as u64,true).load(1)
    }
    fn key(p:&Publication,block:usize,range:std::ops::Range<usize>)->Result<ReaderAssistantKey>{
        let mut p=p.clone();
        p.assistant_selection=Some(BlockSelection{block,start:range.start,end:range.end,dragging:false});
        let s=p.assistant_selection(block).context("Exact selection unavailable")?;
        ReaderAssistantKey::new(s.source,s.anchor,&s.text,None,"a".repeat(64),ReaderAssistantKind::Conversation)
    }
    #[test]fn native_translation_selection_retains_exact_rendered_text_and_view_epoch()->Result<()>{
        let td=tempfile::tempdir()?;let path=td.path().join("fixture.md");
        let raw="# Heading\n\nTranslation target 中文 only.\n";std::fs::write(&path,raw)?;
        let mut p=markdown_file(path.clone(),raw,1)?;
        let (block,rendered)=p.blocks.iter().enumerate().find_map(|(i,b)|{
            let text=block_text(b)?;text.contains("中文").then_some((i,text))
        }).context("Missing actual rendered fixture block")?;
        let start=rendered.find("中文").unwrap();let end=start+"中文".len();
        p.assistant_selection=Some(BlockSelection{block,start,end,dragging:false});
        let current=p.native_translation_selection().context("Missing actual rendered selection")?;
        assert_eq!(current.selection.text,"中文");
        assert!(matches!(current.selection.anchor,ReaderAssistantAnchor::MarkdownRendered{..}));
        p.render_scroll_epoch=p.render_scroll_epoch.wrapping_add(1);
        let next=p.native_translation_selection().context("Missing refreshed selection")?;
        assert_ne!(current.view,next.view);assert_eq!(current.selection,next.selection);
        p.assistant_selection.as_mut().unwrap().dragging=true;
        assert!(p.native_translation_selection().is_none());
        p.assistant_selection.as_mut().unwrap().dragging=false;
        p.source_view.active=true;assert!(p.native_translation_selection().is_none());
        p.source_view.active=false;p.offset=block+1;assert!(p.native_translation_selection().is_none());
        assert_eq!(std::fs::read_to_string(path)?,raw);Ok(())
    }
    #[test]fn divider_admission_preserves_completed_publication_selection_and_clears_pending_only()->Result<()>{
        let dir=tempfile::tempdir()?;let mut lib=Library::open(dir.path().join("library"))?;
        let unit=lib.create("Divider source fixture")?;
        let path=dir.path().join("fixture.md");std::fs::write(&path,"# Heading\n\nA selection fixture\n")?;lib.add_attachment(&unit,&path)?;
        let a=lib.load(&unit)?.attachments[0].clone();
        let location=reader_tabs::Location{unit,attachment:a.id,version:a.version,title:a.file_name,
            cursor:reader_tabs::Cursor::Publication{epub:false,streamed:false,chapter:1,offset:0,fragment:None}};
        let mut p=Publication::open_comparison(&lib,&location,&a.sha256,&||true)?;
        p.assistant_selection=Some(BlockSelection{block:0,start:0,end:2,dragging:false});
        p.source_view.selection=Some(SourceSelection{start:1,end:3,dragging:true});
        p.clear_pending_comparison_gesture();
        assert_eq!(p.assistant_selection.as_ref().unwrap().range(),0..2);
        assert!(p.source_view.selection.is_none());
        p.assistant_selection.as_mut().unwrap().dragging=true;
        p.source_view.selection=Some(SourceSelection{start:1,end:3,dragging:false});
        p.clear_pending_comparison_gesture();
        assert!(p.assistant_selection.is_none());
        assert_eq!(p.source_view.selection.as_ref().unwrap().range(),1..3);
        Ok(())
    }
    #[test]fn publication_navigation_only_shows_reachable_reader_parts(){
        assert_eq!(publication_parts(0,0,0,BLOCK_PAGE as u64),None);
        assert_eq!(publication_parts(0,3,3,BLOCK_PAGE as u64),None);
        assert_eq!(publication_parts(0,514,514,SOURCE_VIEW_BYTES),None);
        assert_eq!(publication_parts(0,SOURCE_VIEW_BYTES,SOURCE_VIEW_BYTES+1,SOURCE_VIEW_BYTES),Some((1,2)));
        assert_eq!(publication_parts(SOURCE_VIEW_BYTES,SOURCE_VIEW_BYTES+1,SOURCE_VIEW_BYTES+1,SOURCE_VIEW_BYTES),Some((2,2)));
        assert_eq!(publication_parts(0,48,96,48),Some((1,2)));
        assert_eq!(publication_parts(48,96,96,48),Some((2,2)));
        // A precise jump can expose an off-boundary window with content
        // on both sides. Keep the actual previous and next reachability.
        assert_eq!(publication_parts(1,49,96,48),Some((2,3)));
        assert_eq!(publication_parts(49,96,96,48),Some((3,3)));
        assert_eq!(publication_parts(1,4,4,48),Some((2,2)));
    }
    #[test]fn comparison_source_selection_preserves_exact_utf8_and_retires_same_offset_callbacks()->Result<()>{
        let raw="A 中 😀 B";let mut state=PublicationSourceView::default();let old=state.request(0);
        assert!(state.finish(old.request,0,Ok(source_view_page(0,raw.as_bytes().to_vec()))));
        let start=raw.find('中').unwrap();let end=start+"中 😀".len();
        state.selection=Some(SourceSelection{start,end,dragging:false});
        assert_eq!(state.selected_text(),Some("中 😀"));
        state.selection=Some(SourceSelection{start:start+1,end,dragging:false});assert!(state.selected_text().is_none());
        state.selection=Some(SourceSelection{start,end,dragging:true});assert!(state.selected_text().is_none());
        let old_epoch=state.epoch;state.rendered();let request=state.request(0);
        assert_ne!(state.epoch,old_epoch);assert!(state.selection.is_none());
        assert!(!state.finish(old.request,0,Ok(source_view_page(0,b"stale".to_vec()))));
        assert!(state.finish(request.request,0,Ok(source_view_page(0,vec![0x80]))));
        state.selection=Some(SourceSelection{start:0,end:1,dragging:false});assert!(state.selected_text().is_none());
        Ok(())
    }
    #[test]fn publication_toggle_icon_matches_destination_and_can_cancel_source_request(){
        let mut state=PublicationSourceView::default();
        assert_eq!(publication_mode_toggle_spec(state.active),("publication-code","reader.publication.view-source"));
        let pending=state.request(0);
        assert_eq!(publication_mode_toggle_spec(state.active),("publication-preview","reader.publication.view-rendered"));
        state.rendered();
        assert!(!pending.live.load(Ordering::Acquire));
        assert!(!state.finish(pending.request,0,Ok(source_view_page(0,b"late".to_vec()))));
        assert_eq!(publication_mode_toggle_spec(state.active),("publication-code","reader.publication.view-source"));
        let failed=state.request(0);
        assert!(state.finish(failed.request,0,Err(anyhow::anyhow!("fixture read failure"))));
        assert!(state.error);
        assert_eq!(publication_mode_toggle_spec(state.active),("publication-preview","reader.publication.view-rendered"));
        state.rendered();
        assert!(!state.error);
        assert_eq!(publication_mode_toggle_spec(state.active),("publication-code","reader.publication.view-source"));
    }
    #[test]fn comparison_toggle_target_retires_same_mode_callback_and_keeps_other_pane()->Result<()>{
        use crate::reader_comparison::{ComparisonViews,Document,PaneId};
        let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;
        let unit=lib.create("Mode toggle fixture")?;let path=td.path().join("fixture.md");
        let raw="# Heading\n\nExact comparison selection\n";
        std::fs::write(&path,raw)?;lib.add_attachment(&unit,&path)?;
        let a=lib.load(&unit)?.attachments[0].clone();
        let location=reader_tabs::Location{unit,attachment:a.id,version:a.version,title:a.file_name,
            cursor:reader_tabs::Cursor::Publication{epub:false,streamed:false,chapter:1,offset:0,fragment:None}};
        let mut views=ComparisonViews::default();
        let left=views.begin(PaneId::Left,&lib,location.clone())?;
        let right=views.begin(PaneId::Right,&lib,location)?;
        assert!(views.finish(&left,left.clone().load(&lib,&||true),&lib)?);
        assert!(views.finish(&right,right.clone().load(&lib,&||true),&lib)?);
        let Document::Publication{publication:p,viewport}=views.view_mut(right.token()).unwrap().document_mut()else{unreachable!()};
        let right_target=PublicationTarget::new(PublicationOwner::Comparison(right.token(),p.view_id),p);
        viewport.handle(p).set_offset(gpui::point(px(0.),px(-12.)));
        assert_eq!(publication_mode_toggle_spec(p.source_mode()).0,"publication-code");
        let Document::Publication{publication:p,viewport}=views.view_mut(left.token()).unwrap().document_mut()else{unreachable!()};
        let owner=PublicationOwner::Comparison(left.token(),p.view_id);
        let rendered=PublicationTarget::new(owner,p);
        assert!(rendered.matches(p)&&!right_target.matches(p));
        viewport.handle(p).set_offset(gpui::point(px(0.),px(-48.)));
        let mut next=p.clone().load_source_view(lib.root(),0,&||true)?;
        assert_eq!(next.source_view_text().unwrap().0,raw);
        let source=PublicationTarget::new(owner,&next);
        assert_eq!(publication_mode_toggle_spec(next.source_mode()).0,"publication-preview");
        viewport.handle(&next).set_offset(gpui::point(px(0.),px(-16.)));
        next.set_rendered();
        assert!(!rendered.matches(&next),"same render mode still has a different epoch");
        assert!(!source.matches(&next));
        assert_eq!(viewport.handle(&next).offset().y,px(-48.));
        next=next.load_source_view(lib.root(),0,&||true)?;
        assert!(!source.matches(&next),"same source offset still has a different epoch");
        assert_eq!(viewport.handle(&next).offset().y,px(-16.));
        *p=next;
        let Document::Publication{publication:p,viewport}=views.view(PaneId::Right).unwrap().document()else{unreachable!()};
        assert!(right_target.matches(p)&&!rendered.matches(p)&&!source.matches(p));
        assert!(!p.source_mode());
        assert_eq!(viewport.handle(p).offset().y,px(-12.));
        views.close(PaneId::Left);
        assert!(views.view_mut(left.token()).is_none()&&views.view_mut(right.token()).is_some());
        Ok(())
    }
    #[test]fn verified_source_scroll_survives_loading_error_and_stale_handle_clamp()->Result<()>{
        let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;
        let unit=lib.create("Scroll fixture")?;let path=td.path().join("fixture.md");
        let raw=(0..1600).map(|i|format!("Paragraph {i:04}: Exact source scroll fixture.\n\n")).collect::<String>();
        assert!(raw.len() as u64>SOURCE_VIEW_BYTES);
        std::fs::write(&path,&raw)?;lib.add_attachment(&unit,&path)?;
        let a=lib.load(&unit)?.attachments[0].clone();
        let location=reader_tabs::Location{unit,attachment:a.id,version:a.version,title:a.file_name,
            cursor:reader_tabs::Cursor::Publication{epub:false,streamed:false,chapter:1,offset:0,fragment:None}};
        let mut p=Publication::open_comparison(&lib,&location,&a.sha256,&||true)?;
        let other=Publication::open_comparison(&lib,&location,&a.sha256,&||true)?;
        let viewport=PublicationViewport::default();let other_viewport=PublicationViewport::default();
        let pos=|y|gpui::point(px(0.),px(y));
        viewport.handle(&p).set_offset(pos(-48.));
        other_viewport.handle(&other).set_offset(pos(-12.));
        p=p.load_source_view(lib.root(),0,&||true)?;
        let old_ready=viewport.handle(&p);old_ready.set_offset(pos(-562.));
        p.set_rendered();assert_eq!(viewport.handle(&p).offset(),pos(-48.));
        // A stale previous element can be clamped without touching the
        // now saved position. Model the actual GPUI loading-row clamp.
        old_ready.set_offset(pos(0.));
        let pending=p.source_view.request(0);
        let loading=viewport.handle(&p);assert_eq!(loading.offset(),pos(0.));
        loading.set_offset(pos(0.));
        let page=read_source_view(lib.root(),&p.unit_id,&p.attachment_id,p.version,&p.sha256,p.bytes,0,&||true)?;
        assert!(p.source_view.finish(pending.request,0,Ok(page)));
        let restored=viewport.handle(&p);assert_eq!(restored.offset(),pos(-562.));
        loading.set_offset(pos(0.));assert_eq!(viewport.handle(&p).offset(),pos(-562.));
        p.set_rendered();assert_eq!(viewport.handle(&p).offset(),pos(-48.));
        let failed=p.source_view.request(0);assert_eq!(viewport.handle(&p).offset(),pos(0.));
        assert!(p.source_view.finish(failed.request,0,Err(anyhow::anyhow!("fixture read failure"))));
        let error=viewport.handle(&p);assert_eq!(error.offset(),pos(0.));
        p.set_rendered();assert_eq!(viewport.handle(&p).offset(),pos(-48.));
        let cancelled=p.source_view.request(0);let _=viewport.handle(&p);
        p.set_rendered();let _=viewport.handle(&p);
        let fresh=p.source_view.request(0);let _=viewport.handle(&p);
        assert!(!p.source_view.finish(cancelled.request,0,Ok(source_view_page(0,b"stale".to_vec()))));
        let page=read_source_view(lib.root(),&p.unit_id,&p.attachment_id,p.version,&p.sha256,p.bytes,0,&||true)?;
        assert!(p.source_view.finish(fresh.request,0,Ok(page)));
        assert_eq!(viewport.handle(&p).offset(),pos(-562.));
        error.set_offset(pos(0.));restored.set_offset(pos(0.));
        assert_eq!(viewport.handle(&p).offset(),pos(-562.));
        // Different exact byte range starts at zero; other view is untouched.
        let next=p.source_view.request(SOURCE_VIEW_BYTES);assert_eq!(viewport.handle(&p).offset(),pos(0.));
        let page=read_source_view(lib.root(),&p.unit_id,&p.attachment_id,p.version,&p.sha256,p.bytes,SOURCE_VIEW_BYTES,&||true)?;
        assert!(p.source_view.finish(next.request,SOURCE_VIEW_BYTES,Ok(page)));
        assert_eq!(viewport.handle(&p).offset(),pos(0.));
        assert_eq!(other_viewport.handle(&other).offset(),pos(-12.));
        assert!(!other.source_mode());
        // A different actual publication view cannot inherit source or
        // render positions even when it has the exact same attachment.
        assert_eq!(viewport.handle(&other).offset(),pos(0.));
        Ok(())
    }
    #[test]fn reader_text_status_cursor_is_unambiguous(){
        assert_eq!(text_status_cursor(Some((3,15))),"Ln 3, Col 15");
        assert_eq!(text_status_cursor(None),"Ln —, Col —");
    }
    #[test]fn reader_text_status_uses_decimal_bytes_two_decimals(){
        for (bytes,label) in [(0,"0.00 B"),(514,"514.00 B"),(1234,"1.23 kB"),(1_000_000,"1.00 MB"),
            (1_000_000_000,"1.00 GB"),(1_000_000_000_000,"1.00 TB"),(1_000_000_000_000_000,"1.00 PB")]{
            assert_eq!(text_status_size(bytes),label);
        }
    }
    #[test]fn publication_worker_data_stays_send(){
        fn require_send<T:Send>(){}require_send::<Publication>();
    }
    #[test]fn explicit_encoding_opens_verified_original_without_overwriting_or_forging_anchors()->Result<()>{
        let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;
        let unit=lib.create("Encoding fixture")?;
        let md=td.path().join("fixture.md");let text="# 中文\n\n原文内容\n";
        let bytes=TextEncoding::Gbk.encode_strict(text,false)?;std::fs::write(&md,&bytes)?;lib.add_attachment(&unit,&md)?;
        let m=lib.load(&unit)?;let a=m.attachments[0].clone();
        let location=reader_tabs::Location{unit:unit.clone(),attachment:a.id.clone(),version:a.version,title:a.file_name.clone(),
            cursor:reader_tabs::Cursor::Publication{epub:false,streamed:false,chapter:1,offset:0,fragment:None}};
        let original=lib.verified_attachment_path(&unit,&a.id)?;
        // UTF8 failure is an honest raw-byte tab, not fabricated rendering.
        let raw=Publication::fresh(original.clone(),a.file_name.clone(),false,unit.clone(),a.id.clone(),a.version,a.sha256.clone(),a.size,true).load(1)?;
        assert!(raw.undecoded_original&&raw.source_mode()&&raw.blocks.is_empty());
        assert!(raw.source_view_text().unwrap().1);assert!(raw.assistant_source().is_none());
        assert_eq!(raw.text_coordinate_status().unwrap().encoding(),SourceEncoding::InvalidUtf8);
        assert!(raw.source_cursor_position().is_none());
        assert!(Publication::open_with_encoding(&lib,&location,&a.sha256,TextEncoding::Utf8,&||true).is_err());
        let p=Publication::open_with_encoding(&lib,&location,&a.sha256,TextEncoding::Gbk,&||true)?;
        assert!(!p.undecoded_original&&!p.source_mode());assert_eq!(p.selected_encoding(),Some(TextEncoding::Gbk));
        assert_eq!(p.decoded_text().unwrap().text,text);assert_eq!(p.source_display_bytes(),text.len() as u64);
        assert_eq!(p.text_display_encoding(),"GBK");assert_eq!(p.bytes,bytes.len() as u64);
        let decoded_status=p.text_coordinate_status().unwrap();
        assert_eq!(decoded_status.bytes(),text.len() as u64);assert_eq!(decoded_status.lines(),Some(4));
        assert_eq!(decoded_status.line_ending(),Some(SourceLineEnding::Lf));assert!(p.source_cursor_position().is_none());
        assert!(p.assistant_source().is_none(),"decoded offsets cannot masquerade as original Markdown evidence");
        let visible=p.blocks.iter().flat_map(|block|block.runs.iter().map(|run|run.text.as_str())).collect::<String>();assert!(visible.contains("原文内容"));
        let mut p=p.load_source_view(lib.root(),0,&||true)?;assert_eq!(p.source_view_text().unwrap().0,text);
        let endpoint=text.find("内容").unwrap();p.source_view.selection=Some(SourceSelection{start:endpoint,end:endpoint,dragging:false});
        assert_eq!(p.source_cursor_position(),Some((3,3)));assert_eq!(p.text_display_encoding(),"GBK");
        p.set_rendered();assert!(p.source_cursor_position().is_none());
        assert_eq!(std::fs::read(&original)?,bytes);assert_eq!(lib.load(&unit)?.revision,m.revision);
        let html=td.path().join("fixture.html");let markup="<meta charset=big5><p>中文內容</p><script>inert</script>";
        let raw=TextEncoding::Big5.encode_strict(markup,false)?;std::fs::write(&html,&raw)?;lib.add_attachment(&unit,&html)?;
        let m=lib.load(&unit)?;let h=m.attachments.iter().find(|a|a.file_name=="fixture.html").unwrap();
        let loc=reader_tabs::Location{unit:unit.clone(),attachment:h.id.clone(),version:h.version,title:h.file_name.clone(),
            cursor:reader_tabs::Cursor::Publication{epub:false,streamed:false,chapter:1,offset:0,fragment:None}};
        // The library/index parser still accepts the declared Big5; the
        // actual native default open must never adopt it without selection.
        let (_,layout,status)=lib.read_html_publication_with_text_status(&unit,&h.id,h.version,&h.sha256,h.size,&||true)?;
        assert!(matches!(layout,HtmlReaderLayout::Native(_)));
        assert_eq!(status.encoding(),SourceEncoding::InvalidUtf8);
        let fallback=Publication::open_comparison(&lib,&loc,&h.sha256,&||true)?;
        assert!(fallback.undecoded_original&&fallback.source_mode()&&fallback.blocks.is_empty());
        assert_eq!(fallback.text_display_encoding(),text_status_encoding(SourceEncoding::InvalidUtf8));
        assert!(fallback.source_view_text().unwrap().1&&fallback.assistant_source().is_none());
        assert!(Publication::open_default_html(&lib,&loc,&h.sha256,h.size,1,false,&||true).is_err());
        // Same exact fallback works when the semantic parser has refused.
        let raw_fallback=Publication::open_undecoded_html(&lib,&loc,&h.sha256,&||true)?;
        assert_eq!(raw_fallback.source_view_text(),fallback.source_view_text());
        let p=Publication::open_with_encoding(&lib,&loc,&h.sha256,TextEncoding::Big5,&||true)?;
        assert_eq!(p.text_display_encoding(),"Big5");assert_eq!(p.text_coordinate_status().unwrap().lines(),Some(1));assert_eq!(p.bytes,raw.len() as u64);
        let visible=p.blocks.iter().flat_map(|block|block.runs.iter().map(|run|run.text.as_str())).collect::<String>();
        assert!(visible.contains("中文內容")&&!visible.contains("inert"));
        assert_eq!(std::fs::read(lib.verified_attachment_path(&unit,&h.id)?)?,raw);assert_eq!(lib.load(&unit)?.revision,m.revision);
        Ok(())
    }

    #[test]fn default_html_utf8_ignores_charset_and_recognizes_physical_bom()->Result<()>{
        let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;
        let unit=lib.create("Default HTML encoding fixture")?;
        let cases=[
            ("utf8.html",TextEncoding::Utf8,false,"<meta charset=big5><p>中文 UTF-8</p>",SourceEncoding::Utf8,true),
            ("utf8-bom.html",TextEncoding::Utf8Bom,true,"<meta charset=big5><p>中文 UTF-8</p>",SourceEncoding::Utf8Bom,true),
            ("utf16-bom.html",TextEncoding::Utf16Le,true,"<p>中文 UTF-8</p>",SourceEncoding::Utf16LeBom,false),
            ("no-meta-big5.html",TextEncoding::Big5,false,"<p>中文內容</p>",SourceEncoding::InvalidUtf8,false),
        ];
        for (name,encoding,bom,markup,expected,semantic) in cases{
            let path=td.path().join(name);let original=encoding.encode_strict(markup,bom)?;
            std::fs::write(&path,&original)?;lib.add_attachment(&unit,&path)?;
            let m=lib.load(&unit)?;let a=m.attachments.iter().find(|a|a.file_name==name).unwrap();
            let location=reader_tabs::Location{unit:unit.clone(),attachment:a.id.clone(),version:a.version,title:name.into(),
                cursor:reader_tabs::Cursor::Publication{epub:false,streamed:false,chapter:1,offset:0,fragment:None}};
            let p=Publication::open_default_html(&lib,&location,&a.sha256,a.size,1,true,&||true)?;
            assert_eq!(p.text_coordinate_status().unwrap().encoding(),expected);
            assert_eq!(p.undecoded_original,!semantic);assert_eq!(p.source_mode(),!semantic);
            if semantic{
                let visible=p.blocks.iter().flat_map(|b|b.runs.iter().map(|r|r.text.as_str())).collect::<String>();
                assert!(visible.contains("中文 UTF-8"));
            }else{
                assert!(p.blocks.is_empty()&&p.assistant_source().is_none());
                let picked=Publication::open_with_encoding(&lib,&location,&a.sha256,encoding,&||true)?;
                assert_eq!(picked.decoded_text().unwrap().text,markup);assert!(!picked.undecoded_original);
            }
            assert_eq!(std::fs::read(lib.verified_attachment_path(&unit,&a.id)?)?,original);
            assert_eq!(lib.load(&unit)?.revision,m.revision);
        }Ok(())
    }

    #[test]fn verified_source_mode_restores_rendered_anchor_and_independent_comparison()->Result<()>{
        let td=tempfile::tempdir()?;let mut lib=Library::open(td.path().join("library"))?;let root=lib.root().to_owned();
        let unit=lib.create("Source fixture")?;let file=td.path().join("fixture.md");
        let raw="# Heading\n\n中**译**文 😀 重复 重复\n\n尾段\n";
        std::fs::write(&file,raw)?;lib.add_attachment(&unit,&file)?;
        let a=lib.load(&unit)?.attachments[0].clone();
        let loc=reader_tabs::Location{unit:unit.clone(),attachment:a.id.clone(),version:a.version,title:"fixture.md".into(),
            cursor:reader_tabs::Cursor::Publication{epub:false,streamed:false,chapter:1,offset:0,fragment:None}};
        let p=Publication::open_comparison(&lib,&loc,&a.sha256,&||true)?;
        let second=Publication::open_comparison(&lib,&loc,&a.sha256,&||true)?;
        assert_ne!(p.view_id,second.view_id);assert!(!p.source_mode()&&!second.source_mode());
        let metadata=p.text_status.as_ref().context("Missing verified Markdown text metadata")?;
        assert_eq!(metadata.encoding(),SourceEncoding::Utf8);assert_eq!(metadata.bytes(),raw.len() as u64);
        assert_eq!(metadata.lines(),Some(raw.bytes().filter(|b|*b==b'\n').count() as u64+1));
        assert!(p.source_cursor_position().is_none());
        let (index,rendered)=p.comparison_blocks().iter().enumerate().find_map(|(i,b)|block_text(b).filter(|x|x.contains("重复")).map(|x|(i,x))).unwrap();
        let at=rendered.rfind("重复").unwrap();let selection=key(&p,index,at..at+"重复".len())?;
        let mut p=p;p.assistant_jump(&selection)?;
        let mut source=p.load_source_view(&root,0,&||true)?;
        let (text,escaped,offset,length)=source.source_view_text().unwrap();
        assert_eq!(text,raw);assert!(!escaped);assert_eq!(offset,0);assert_eq!(length,raw.len() as u64);
        assert!(source.assistant_selection(index).is_none());assert!(!second.source_mode()&&second.assistant_selection(index).is_none());
        assert!(source.source_cursor_position().is_none());
        let at=raw.find("重复").unwrap();source.source_view.selection=Some(SourceSelection{start:at,end:at,dragging:false});
        assert_eq!(source.source_cursor_position(),Some((3,11)));
        assert!(second.source_cursor_position().is_none());
        source.set_rendered();assert_eq!(source.assistant_selection(index).unwrap().anchor,selection.anchor);
        assert!(source.source_cursor_position().is_none());
        assert!(source.clone().load_source_view(&root,1,&||true).is_err());
        assert!(source.clone().load_source_view(&root,0,&||false).is_err());
        assert!(Publication::open_comparison(&lib,&loc,&"a".repeat(64),&||true).is_err());
        let html=td.path().join("fixture.html");let bytes=b"<html><script>inert script</script><p>Visible paragraph</p></html>";
        std::fs::write(&html,bytes)?;lib.add_attachment(&unit,&html)?;
        let a=lib.load(&unit)?.attachments.into_iter().find(|a|a.file_name=="fixture.html").unwrap();
        let loc=reader_tabs::Location{unit,attachment:a.id,version:a.version,title:a.file_name,
            cursor:reader_tabs::Cursor::Publication{epub:false,streamed:false,chapter:1,offset:0,fragment:None}};
        let p=Publication::open_comparison(&lib,&loc,&a.sha256,&||true)?;
        let visible=p.comparison_blocks().iter().flat_map(|b|b.runs.iter().map(|r|r.text.as_str())).collect::<String>();
        assert!(visible.contains("Visible paragraph")&&!visible.contains("inert script"));
        let status=p.text_status.as_ref().context("Missing verified HTML text metadata")?;
        assert_eq!(status.bytes(),bytes.len() as u64);assert_eq!(status.lines(),Some(1));assert_eq!(status.encoding(),SourceEncoding::Utf8);
        let source=p.load_source_view(&root,0,&||true)?;
        assert_eq!(source.source_view_text().unwrap().0,std::str::from_utf8(bytes)?);
        let escaped=source_view_page(16,vec![0x80,0x00,0x41]);assert!(escaped.escaped);assert_eq!(escaped.display,"\\x80\\x00A");
        let mut state=PublicationSourceView::default();let first=state.request(0);let last=state.request(SOURCE_VIEW_BYTES);
        assert!(!first.live.load(Ordering::Acquire));
        assert!(!state.finish(first.request,0,Ok(source_view_page(0,b"old".to_vec()))));
        assert!(state.finish(last.request,SOURCE_VIEW_BYTES,Ok(source_view_page(SOURCE_VIEW_BYTES,b"new".to_vec()))));
        state.rendered();assert!(!state.active);
        assert!(!state.finish(last.request,SOURCE_VIEW_BYTES,Ok(source_view_page(SOURCE_VIEW_BYTES,b"late".to_vec()))));
        Ok(())
    }
    #[test]fn markdown_rendered_reopens_exact_second_occurrence_cross_style_and_unicode()->Result<()>{
        let raw="# 阅读\n\n中**译**文 😀 重复 重复\n\n尾段\n";
        let temp=tempfile::tempdir()?;let path=temp.path().join("paper.md");std::fs::write(&path,raw)?;
        let p=markdown_file(path.clone(),raw,1)?;
        let (block,rendered)=p.blocks.iter().enumerate().find_map(|(i,b)|block_text(b).filter(|s|s.contains("中译文")).map(|s|(i,s))).context("Missing actual Markdown paragraph")?;
        let start=rendered.find("中译文").unwrap();let end=start+"中译文 😀".len();
        assert_eq!(&rendered[start..end],"中译文 😀");
        let cross=key(&p,block,start..end)?;
        assert!(matches!(&cross.anchor,ReaderAssistantAnchor::MarkdownRendered{..}));
        let first=rendered.find("重复").unwrap();let second=rendered.rfind("重复").unwrap();
        assert!(first<second);
        let first_key=key(&p,block,first..first+"重复".len())?;let second_key=key(&p,block,second..second+"重复".len())?;
        assert_eq!(first_key.selection_sha256,second_key.selection_sha256);
        assert_ne!(first_key.anchor,second_key.anchor);
        let mut reopened=markdown_file(path.clone(),raw,1)?;
        reopened.assistant_jump(&cross)?;
        assert_eq!(reopened.assistant_selection(block).unwrap().text,"中译文 😀");
        reopened.assistant_jump(&second_key)?;
        assert_eq!(reopened.assistant_selection.as_ref().unwrap().range(),second..second+"重复".len());
        assert_eq!(reopened.assistant_selection(block).unwrap().text,"重复");
        assert_eq!(reopened.assistant_selection(block).unwrap().anchor,second_key.anchor);
        // Mid-codepoint Unicode positions cannot become an anchor.
        assert!(key(&p,block,second+1..second+"重复".len()).is_err());
        // Same stored quotation, wrong whole-block hash, source span or
        // attachment version is never silently located by fuzzy search.
        let mut wrong=second_key.clone();
        if let ReaderAssistantAnchor::MarkdownRendered{rendered_block_sha256,..}=&mut wrong.anchor{*rendered_block_sha256="b".repeat(64);}
        assert!(reopened.assistant_jump(&wrong).is_err());
        let mut wrong=second_key.clone();
        if let ReaderAssistantAnchor::MarkdownRendered{source_start,..}=&mut wrong.anchor{*source_start+=1;}
        assert!(reopened.assistant_jump(&wrong).is_err());
        let mut changed_version=markdown_file(path.clone(),raw,2)?;
        assert!(changed_version.assistant_jump(&second_key).is_err());
        let modified=raw.replace("中**译**文","再**译**文");std::fs::write(&path,&modified)?;
        let mut changed_source=markdown_file(path,&modified,1)?;
        assert!(changed_source.assistant_jump(&second_key).is_err());
        Ok(())
    }
    #[test]fn legacy_literal_anchors_remain_exact_and_ambiguous_rejected()->Result<()>{
        let raw="# 文献 **测量**\r\n结果";
        let start=raw.find("测量").unwrap();
        assert_eq!(unique_raw_range(raw,(0,raw.len()),"测量"),Some((start,start+"测量".len())));
        assert!(unique_raw_range(raw,(0,raw.len()),"文献 测量").is_none());
        assert!(unique_raw_range("aaaa",(0,4),"aaa").is_none());
        assert!(unique_raw_range("same same",(0,9),"same").is_none());
        assert!(unique_raw_range("中文",(1,6),"文").is_none());
        let temp=tempfile::tempdir()?;let path=temp.path().join("old.md");std::fs::write(&path,raw)?;
        let mut p=markdown_file(path,raw,1)?;
        let old=ReaderAssistantKey::new(p.assistant_source().unwrap(),ReaderAssistantAnchor::Markdown{start:start as u64,end:(start+"测量".len()) as u64},"测量",None,"a".repeat(64),ReaderAssistantKind::Conversation)?;
        p.assistant_jump(&old)?;
        assert_eq!(p.assistant_selection(p.offset).unwrap().text,"测量");
        Ok(())
    }
}
