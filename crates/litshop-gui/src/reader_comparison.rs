//! Host-only controller for two ordinary read-only comparison viewports.
//! A pane owns a real Reader or Publication, never a clone of the active
//! Workbench renderer's mutable cursor, selection, ListState or callbacks.
//! The surrounding Workbench remains the sole library owner. A pending
//! loader uses that owner's existing read-only job path, not a second writer.
use super::{reader,reader_tabs::{Cursor,Location},publication_ui::Publication};
use anyhow::{ensure,Context,Result};
use futures::channel::oneshot;
use gpui::ScrollHandle;
use litshop_core::{Library,UnitManifest};
use std::path::PathBuf;

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum PaneId{Left,Right}
impl PaneId{fn index(self)->usize{match self{Self::Left=>0,Self::Right=>1}}}

/// A generation belongs to one controller instance and one explicit pane.
/// Captured UI/worker callbacks must target this exact viewport.
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) struct PaneToken{
    controller:uuid::Uuid,pane:PaneId,generation:u64,
}
impl PaneToken{pub(super) fn pane(self)->PaneId{self.pane}}

#[derive(Clone,Debug,PartialEq,Eq)]
struct SourceStamp{
    root:PathBuf,unit:String,attachment:String,version:u64,
    original_sha256:String,original_bytes:u64,delta:Option<String>,
    display_sha256:String,display_bytes:u64,display_name:String,
}
impl SourceStamp{
    fn from_manifest(root:PathBuf,m:&UnitManifest,location:&Location)->Result<Self>{
        ensure!(!m.deleted&&m.id==location.unit,"Comparison source is unavailable");
        let a=m.attachments.iter().find(|a|a.id==location.attachment&&a.version==location.version)
            .context("Exact comparison attachment version unavailable")?;
        let media=a.media_type.split(';').next().unwrap_or("").trim();
        let delta=match &location.cursor{
            Cursor::Pdf{delta,..}=>{
                ensure!(media.eq_ignore_ascii_case("application/pdf"),"Comparison source is not a PDF");
                delta.clone()
            }
            Cursor::Publication{epub,..}=>{
                let is_epub=media.eq_ignore_ascii_case("application/epub+zip")||a.file_name.to_ascii_lowercase().ends_with(".epub");
                let is_text=super::publication_ui::is_markdown(&a.media_type,&a.file_name)
                    ||super::html_attachment::is_html(&a.media_type,&a.file_name);
                ensure!(if *epub{is_epub}else{!is_epub&&is_text},"Comparison source is not the selected publication type");
                None
            }
            Cursor::Media{..}=>anyhow::bail!("Media is not a document comparison viewport"),
        };
        let (display_sha256,display_bytes,display_name)=match delta.as_deref(){
            Some(id)=>{
                let d=m.deltas.iter().find(|d|d.id==id&&d.attachment_id==a.id&&d.attachment_version==a.version)
                    .context("Exact PDF display revision unavailable")?;
                (d.sha256.clone(),d.size,d.file_name.clone())
            }
            None=>(a.sha256.clone(),a.size,a.file_name.clone()),
        };
        Ok(Self{root,unit:m.id.clone(),attachment:a.id.clone(),version:a.version,
            original_sha256:a.sha256.clone(),original_bytes:a.size,delta,
            display_sha256,display_bytes,display_name})
    }
    fn recheck(&self,lib:&Library,location:&Location)->Result<()>{
        ensure!(lib.root()==self.root&&Self::from_manifest(lib.root().to_path_buf(),&lib.load(&self.unit)?,location)?==*self,
            "Comparison source or library changed after selection");
        Ok(())
    }
    fn verified_pdf(&self,lib:&Library,location:&Location)->Result<reader::Source>{
        self.recheck(lib,location)?;
        let path=if let Some(delta)=self.delta.as_deref(){lib.verified_delta_path(&self.unit,delta)?}
            else{lib.verified_attachment_path(&self.unit,&self.attachment)?};
        // For a displayed revision also verify the exact original belongs to
        // this immutable version. Neither attachment is changed.
        if self.delta.is_some(){lib.verified_attachment_path(&self.unit,&self.attachment)?;}
        self.recheck(lib,location)?;
        Ok(reader::Source{unit_id:self.unit.clone(),attachment_id:self.attachment.clone(),
            attachment_version:self.version,delta_id:self.delta.clone(),path,display_name:self.display_name.clone(),
            sha256:self.display_sha256.clone(),bytes:self.display_bytes})
    }
}

/// Immutable reviewed source + exact original location. Cloning a ticket
/// for the background job doesn't create another pane or consume authority.
#[derive(Clone,Debug,PartialEq,Eq)]
pub(super) struct OpenTicket{token:PaneToken,stamp:SourceStamp,location:Location}
impl OpenTicket{
    pub(super) fn token(&self)->PaneToken{self.token}
    pub(super) fn load(self,lib:&Library,current:&dyn Fn()->bool)->Result<LoadedDocument>{
        ensure!(current(),"Comparison open cancelled");
        self.stamp.recheck(lib,&self.location)?;
        let content=match &self.location.cursor{
            Cursor::Pdf{..}=>LoadedContent::Pdf(self.stamp.verified_pdf(lib,&self.location)?),
            Cursor::Publication{..}=>{
                let p=Publication::open_comparison(lib,&self.location,&self.stamp.original_sha256,current)?;
                ensure!(p.unit_id==self.stamp.unit&&p.attachment_id==self.stamp.attachment&&p.version==self.stamp.version
                    &&p.sha256==self.stamp.original_sha256,"Comparison publication returned a different source");
                LoadedContent::Publication(p)
            }
            Cursor::Media{..}=>anyhow::bail!("Media comparison unavailable"),
        };
        ensure!(current(),"Comparison open cancelled");
        self.stamp.recheck(lib,&self.location)?;
        Ok(LoadedDocument{ticket:self,content})
    }
}
enum LoadedContent{Pdf(reader::Source),Publication(Publication)}
/// Background result owns the real verified native document, not cursor
/// data that could be interpreted against a different active Workbench.
pub(super) struct LoadedDocument{ticket:OpenTicket,content:LoadedContent}

/// Selection belongs to these independent actual native document objects.
/// Publication render and source have separate ScrollHandles; PDF uses its
/// existing ListState/geometry/cache/selection token and the native worker.
pub(super) enum Document{
    Pdf(reader::Reader),
    Publication{publication:Publication,render_scroll:ScrollHandle,source_scroll:ScrollHandle},
}
pub(super) struct PaneView{ticket:OpenTicket,document:Document,worker:Option<reader::Worker>}
impl PaneView{
    fn install(loaded:LoadedDocument)->Self{
        let LoadedDocument{ticket,content}=loaded;
        let document=match content{
            LoadedContent::Pdf(source)=>{
                let Cursor::Pdf{page,zoom,offset_milli,..}=&ticket.location.cursor else{unreachable!()};
                let mut r=reader::Reader::new(source,*page,ticket.token.generation);
                r.zoom_percent=(*zoom).clamp(25,400);
                r.restore_fraction=(*offset_milli).min(1000);r.fit_pending=false;r.auto_fit=false;
                Document::Pdf(r)
            }
            LoadedContent::Publication(publication)=>Document::Publication{
                publication,render_scroll:ScrollHandle::new(),source_scroll:ScrollHandle::new(),
            },
        };
        Self{ticket,document,worker:None}
    }
    pub(super) fn token(&self)->PaneToken{self.ticket.token}
    pub(super) fn title(&self)->&str{&self.ticket.location.title}
    pub(super) fn document(&self)->&Document{&self.document}
    pub(super) fn document_mut(&mut self)->&mut Document{&mut self.document}
    fn suspend(&mut self){
        if let Document::Pdf(r)=&mut self.document{
            if let Some(c)=r.active_viewport_cancel.take(){c.cancel();}
            r.viewport_request_serial=r.viewport_request_serial.saturating_add(1);
            r.loading=false;r.clear_selection();
        }
    }
    pub(super) fn location(&self)->Location{
        let mut location=self.ticket.location.clone();
        location.cursor=match &self.document{
            Document::Pdf(r)=>{
                let view=r.view();
                Cursor::Pdf{delta:r.source.delta_id.clone(),page:view.page,zoom:view.zoom,
                    offset_milli:(view.offset_millionths/1000).min(1000) as u16}
            }
            Document::Publication{publication:p,..}=>Cursor::Publication{
                epub:p.epub,streamed:p.is_streamed(),chapter:p.page,offset:p.offset,fragment:p.current_fragment(),
            },
        };
        location
    }
    /// Start the same bounded PDFium viewport request as the ordinary PDF
    /// reader. Worker, selection cache, ListState and cancellation are per
    /// pane even when both panes view the same attachment/version.
    fn request_pdf_viewport(&mut self,page:u32)->Result<PdfViewportJob>{
        let Document::Pdf(r)=&mut self.document else{anyhow::bail!("Not a PDF comparison pane")};
        ensure!(page>0&&(r.pages==0||page<=r.pages),"Comparison page out of range");
        let serial=r.viewport_request_serial.checked_add(1).context("Comparison viewport sequence exhausted")?;
        if let Some(c)=r.active_viewport_cancel.take(){c.cancel();}
        r.loading=false;r.clear_selection();r.viewport_request_serial=serial;
        let cancel=litshop_pdf::ViewportCancellation::default();
        let job=reader::Job::Viewport{source:r.source.clone(),inspected:r.viewport_source.clone(),page,
            width:(r.logical_width().round() as u32).clamp(256,4096),geometry_needed:!r.geometry.contains_key(&page),
            thumbnails:false,cancel:cancel.clone()};
        if self.worker.is_none(){self.worker=Some(reader::Worker::start()?);}
        let receiver=self.worker.as_ref().expect("comparison worker").submit(job)?;
        r.active_viewport_cancel=Some(cancel);r.loading=true;
        Ok(PdfViewportJob{ticket:PdfViewportTicket{pane:self.ticket.token,request:serial,page,zoom:r.zoom_percent},receiver})
    }
}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) struct PdfViewportTicket{pane:PaneToken,request:u64,page:u32,zoom:u32}
pub(super) struct PdfViewportJob{
    pub ticket:PdfViewportTicket,pub receiver:oneshot::Receiver<Result<reader::Reply>>,
}

#[derive(Default)]
struct Slot{pending:Option<OpenTicket>,ready:Option<PaneView>}
pub(super) struct ComparisonViews{
    controller:uuid::Uuid,next:u64,slots:[Slot;2],active:PaneId,ratio:f32,
}
impl Default for ComparisonViews{
    fn default()->Self{Self{controller:uuid::Uuid::new_v4(),next:0,slots:Default::default(),active:PaneId::Left,ratio:0.5}}
}
impl ComparisonViews{
    fn slot(&self,pane:PaneId)->&Slot{&self.slots[pane.index()]}
    fn slot_mut(&mut self,pane:PaneId)->&mut Slot{&mut self.slots[pane.index()]}
    pub(super) fn begin(&mut self,pane:PaneId,lib:&Library,location:Location)->Result<OpenTicket>{
        let stamp=SourceStamp::from_manifest(lib.root().to_path_buf(),&lib.load(&location.unit)?,&location)?;
        self.next=self.next.checked_add(1).context("Comparison open sequence exhausted")?;
        let ticket=OpenTicket{token:PaneToken{controller:self.controller,pane,generation:self.next},stamp,location};
        let slot=self.slot_mut(pane);
        if let Some(old)=slot.ready.as_mut(){old.suspend();}
        slot.pending=Some(ticket.clone());
        Ok(ticket)
    }
    /// Adopt only the exact outstanding load. Failure/cancel keeps the
    /// prior viewed document and never silently substitutes another version.
    pub(super) fn finish(&mut self,ticket:&OpenTicket,result:Result<LoadedDocument>,lib:&Library)->Result<bool>{
        let slot=self.slot_mut(ticket.token.pane);
        if slot.pending.as_ref()!=Some(ticket){return Ok(false)}
        slot.pending=None;
        let loaded=result?;
        ensure!(&loaded.ticket==ticket,"Comparison loader returned a different pane or attachment");
        ticket.stamp.recheck(lib,&ticket.location)?;
        slot.ready=Some(PaneView::install(loaded));
        Ok(true)
    }
    pub(super) fn close(&mut self,pane:PaneId){*self.slot_mut(pane)=Slot::default();}
    pub(super) fn clear(&mut self){self.close(PaneId::Left);self.close(PaneId::Right);}
    pub(super) fn focus(&mut self,pane:PaneId){self.active=pane;}
    pub(super) fn active(&self)->PaneId{self.active}
    pub(super) fn view(&self,pane:PaneId)->Option<&PaneView>{self.slot(pane).ready.as_ref()}
    pub(super) fn loading(&self,pane:PaneId)->bool{self.slot(pane).pending.is_some()}
    pub(super) fn view_mut(&mut self,token:PaneToken)->Option<&mut PaneView>{
        let slot=self.slot_mut(token.pane);
        if slot.pending.is_some(){return None}
        slot.ready.as_mut().filter(|view|view.token()==token)
    }
    pub(super) fn request_pdf_viewport(&mut self,token:PaneToken,page:u32)->Result<PdfViewportJob>{
        self.view_mut(token).context("Stale comparison pane")?.request_pdf_viewport(page)
    }
    pub(super) fn finish_pdf_viewport(&mut self,ticket:PdfViewportTicket,result:Result<reader::Reply>)->Result<bool>{
        let Some(view)=self.view_mut(ticket.pane)else{return Ok(false)};
        let Document::Pdf(r)=view.document_mut()else{return Ok(false)};
        if r.viewport_request_serial!=ticket.request||r.zoom_percent!=ticket.zoom{return Ok(false)}
        r.active_viewport_cancel=None;r.loading=false;
        let reader::Reply::Viewport(reply)=result? else{anyhow::bail!("Invalid comparison viewport reply")};
        ensure!(!reply.thumbnails&&reply.focus==ticket.page,"Unexpected comparison page or thumbnail reply");
        r.accept_viewport(reply,false)?;
        Ok(true)
    }
    /// Only the center width after global pane/rail layout. Dragging this
    /// divider cannot change global Collections/inspector widths.
    pub(super) fn split_layout(&self,total_center:f32)->SplitLayout{SplitLayout::new(total_center,self.ratio)}
    pub(super) fn drag_divider(&mut self,total_center:f32,left_pixels:f32){
        let available=SplitLayout::new(total_center,self.ratio).available();
        if available>=2.*MIN_PANE&&left_pixels.is_finite(){
            self.ratio=(left_pixels/available).clamp(MIN_PANE/available,1.-MIN_PANE/available);
        }
    }
}
const MIN_PANE:f32=240.;
const DIVIDER:f32=5.;
#[derive(Clone,Copy,Debug,PartialEq)]
pub(super) struct SplitLayout{pub left:f32,pub divider:f32,pub right:f32}
impl SplitLayout{
    fn available(self)->f32{self.left+self.right}
    fn new(total:f32,ratio:f32)->Self{
        let total=if total.is_finite(){total.max(0.)}else{0.};
        let divider=DIVIDER.min(total);let available=total-divider;
        let min=MIN_PANE.min(available*0.5);
        let left=(available*ratio.clamp(0.,1.)).clamp(min,available-min);
        Self{left,divider,right:available-left}
    }
}
