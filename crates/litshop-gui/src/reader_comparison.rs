//! Host-only controller for two ordinary read-only comparison viewports.
//! A pane owns a real Reader or Publication, never a clone of the active
//! Workbench renderer's mutable cursor, selection, ListState or callbacks.
//! The surrounding Workbench remains the sole library owner. A pending
//! loader uses that owner's existing read-only job path, not a second writer.
use super::{reader,reader_tabs::{Cursor,Location},publication_ui::{Publication,PublicationViewport}};
use anyhow::{ensure,Context,Result};
use futures::channel::oneshot;
use litshop_core::{Library,UnitManifest};
use std::{path::PathBuf,sync::{Arc,atomic::{AtomicBool,Ordering}}};

#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) enum PaneId{Left,Right}
impl PaneId{pub(super) fn index(self)->usize{match self{Self::Left=>0,Self::Right=>1}}}
pub(super) fn supports(location:&Location)->bool{
    matches!(&location.cursor,Cursor::Pdf{..}|Cursor::Publication{epub:false,..})
}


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
#[derive(Clone,Debug)]
pub(super) struct OpenTicket{token:PaneToken,stamp:SourceStamp,location:Location,encoding:Option<litshop_publication::text_encoding::TextEncoding>,cancel:Arc<AtomicBool>}
impl PartialEq for OpenTicket{
    fn eq(&self,other:&Self)->bool{
        self.token==other.token&&self.stamp==other.stamp&&self.location==other.location&&self.encoding==other.encoding&&Arc::ptr_eq(&self.cancel,&other.cancel)
    }
}
impl Eq for OpenTicket{}
impl OpenTicket{
    pub(super) fn token(&self)->PaneToken{self.token}
    pub(super) fn chosen_encoding(&self)->Option<litshop_publication::text_encoding::TextEncoding>{self.encoding}
    fn cancel(&self){self.cancel.store(true,Ordering::Release);}
    fn cancelled(&self)->bool{self.cancel.load(Ordering::Acquire)}
    pub(super) fn load(self,lib:&Library,current:&dyn Fn()->bool)->Result<LoadedDocument>{
        let current=||!self.cancelled()&&current();
        ensure!(current(),"Comparison open cancelled");
        self.stamp.recheck(lib,&self.location)?;
        let content=match &self.location.cursor{
            Cursor::Pdf{..}=>LoadedContent::Pdf(self.stamp.verified_pdf(lib,&self.location)?),
            Cursor::Publication{..}=>{
                let p=match self.encoding{
                    Some(encoding)=>Publication::open_with_encoding(lib,&self.location,&self.stamp.original_sha256,encoding,&current)?,
                    None=>Publication::open_comparison(lib,&self.location,&self.stamp.original_sha256,&current)?,
                };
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
    Publication{publication:Publication,viewport:PublicationViewport},
}
pub(super) struct PaneView{ticket:OpenTicket,document:Document,verified_path:PathBuf,worker:Option<reader::Worker>}
impl PaneView{
    fn install(loaded:LoadedDocument)->Self{
        let LoadedDocument{ticket,content}=loaded;
        let document=match content{
            LoadedContent::Pdf(source)=>{
                let Cursor::Pdf{page,zoom,fit,offset_milli,..}=&ticket.location.cursor else{unreachable!()};
                let mut r=reader::Reader::new(source,*page,ticket.token.generation);
                r.zoom_percent=(*zoom).clamp(25,400);
                r.restore_fraction=(*offset_milli).min(1000);r.fit_pending=*fit;r.auto_fit=*fit;
                Document::Pdf(r)
            }
            LoadedContent::Publication(publication)=>Document::Publication{
                publication,viewport:PublicationViewport::default(),
            },
        };
        let verified_path=match &document{
            Document::Pdf(r)=>r.source.path.clone(),
            Document::Publication{publication:p,..}=>p.path.clone(),
        };
        Self{ticket,document,verified_path,worker:None}
    }
    fn source_current(&self)->bool{
        let source=&self.ticket.stamp;
        match &self.document{
            Document::Pdf(r)=>r.source.unit_id==source.unit&&r.source.attachment_id==source.attachment
                &&r.source.attachment_version==source.version&&r.source.delta_id==source.delta
                &&r.source.sha256==source.display_sha256&&r.source.bytes==source.display_bytes&&r.source.path==self.verified_path,
            Document::Publication{publication:p,..}=>p.unit_id==source.unit&&p.attachment_id==source.attachment
                &&p.version==source.version&&p.sha256==source.original_sha256&&p.path==self.verified_path,
        }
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
        }else if let Document::Publication{publication:p,..}=&mut self.document{p.suspend_comparison_source();}
    }
    pub(super) fn location(&self)->Location{
        let mut location=self.ticket.location.clone();
        location.cursor=match &self.document{
            Document::Pdf(r)=>{
                let view=r.view();
                Cursor::Pdf{delta:r.source.delta_id.clone(),page:view.page,zoom:view.zoom,fit:view.fit,
                    offset_milli:if r.viewport_source.is_none(){r.restore_fraction}else{(view.offset_millionths/1000).min(1000) as u16}}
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
    fn request_pdf_viewport(&mut self,page:u32,jump:bool)->Result<PdfViewportJob>{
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
        Ok(PdfViewportJob{ticket:PdfViewportTicket{pane:self.ticket.token,request:serial,page,zoom:r.zoom_percent,jump},receiver})
    }
    fn request_pdf_selection(&mut self,page:u32,geometry:SelectionGeometry)->Result<PdfSelectionJob>{
        let Document::Pdf(r)=&mut self.document else{anyhow::bail!("Not a PDF comparison pane")};
        ensure!(!r.loading&&r.viewport_source.is_some()&&r.image_for(page).is_some(),"Comparison page not rendered");
        let (rect,start,end,region)=match geometry{
            SelectionGeometry::Region(rect)=>{
                ensure!(reader::valid_rect(rect),"Invalid comparison selection area");
                (rect,[rect[0],rect[1]],[rect[2],rect[3]],true)
            }
            SelectionGeometry::Between{start,end}=>{
                ensure!(start!=end&&start.into_iter().chain(end).all(|v|v.is_finite()&&(0.0..=1.0).contains(&v)),
                    "Invalid comparison text selection");
                // Only Between endpoints reach the existing PDF engine for
                // text selection; the preview rectangle is not source evidence.
                let rect=reader::drag_rect(start,end).unwrap_or([0.,0.,1.,1.]);
                (rect,start,end,false)
            }
        };
        ensure!(r.show_cached(page),"Comparison page no longer cached");
        r.clear_selection();r.markup_armed=false;r.claim_region_mode=false;r.select_region=region;
        if region{r.selection=Some(rect);r.selection_rects=vec![rect];}
        let job=reader::Job::Select{source:r.source.clone(),page,rect,start,end,region,claim:None,claim_required:false};
        let receiver=self.worker.as_ref().context("Comparison PDF worker unavailable")?.submit(job)?;
        r.region_loading=true;
        Ok(PdfSelectionJob{ticket:PdfSelectionTicket{pane:self.ticket.token,viewport:r.viewport_request_serial,
            gesture:r.selection_token,page,zoom:r.zoom_percent,region},receiver})
    }
}
/// Ephemeral local region/text selection only. No annotation, evidence
/// claim, export or write request can be created by the comparison controller.
#[derive(Clone,Copy,Debug)]
pub(super) enum SelectionGeometry{Region(reader::Rect),Between{start:[f32;2],end:[f32;2]}}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) struct PdfSelectionTicket{pane:PaneToken,viewport:u64,gesture:u64,page:u32,zoom:u32,region:bool}
pub(super) struct PdfSelectionJob{pub ticket:PdfSelectionTicket,pub receiver:oneshot::Receiver<Result<reader::Reply>>}
#[derive(Clone,Copy,Debug,PartialEq,Eq)]
pub(super) struct PdfViewportTicket{pane:PaneToken,request:u64,page:u32,zoom:u32,jump:bool}
pub(super) struct PdfViewportJob{
    pub ticket:PdfViewportTicket,pub receiver:oneshot::Receiver<Result<reader::Reply>>,
}

#[derive(Default)]
struct Slot{pending:Option<OpenTicket>,ready:Option<PaneView>}
#[derive(Clone,Copy)]
struct DividerPress{id:uuid::Uuid,left:PaneToken,right:PaneToken,start_x:f32,total:f32,start_left:f32}

pub(super) struct ComparisonViews{
    controller:uuid::Uuid,next:u64,slots:[Slot;2],active:PaneId,focus_after_load:Option<PaneToken>,divider_press:Option<DividerPress>,ratio:f32,root:Option<PathBuf>,
}
impl Default for ComparisonViews{
    fn default()->Self{Self{controller:uuid::Uuid::new_v4(),next:0,slots:Default::default(),active:PaneId::Left,focus_after_load:None,divider_press:None,ratio:0.5,root:None}}
}
impl ComparisonViews{
    fn slot(&self,pane:PaneId)->&Slot{&self.slots[pane.index()]}
    fn slot_mut(&mut self,pane:PaneId)->&mut Slot{&mut self.slots[pane.index()]}
    pub(super) fn begin(&mut self,pane:PaneId,lib:&Library,location:Location)->Result<OpenTicket>{
        self.begin_encoded(pane,lib,location,None)
    }
    pub(super) fn begin_encoded(&mut self,pane:PaneId,lib:&Library,location:Location,encoding:Option<litshop_publication::text_encoding::TextEncoding>)->Result<OpenTicket>{
        ensure!(encoding.is_none()||matches!(location.cursor,Cursor::Publication{epub:false,..}),"Selected encoding is not a text document");
        ensure!(self.root.as_deref().is_none_or(|root|root==lib.root()),"Comparison library switched; close comparison before reopening");
        let stamp=SourceStamp::from_manifest(lib.root().to_path_buf(),&lib.load(&location.unit)?,&location)?;
        self.next=self.next.checked_add(1).context("Comparison open sequence exhausted")?;
        let ticket=OpenTicket{token:PaneToken{controller:self.controller,pane,generation:self.next},stamp,location,encoding,cancel:Arc::new(AtomicBool::new(false))};
        self.root=Some(lib.root().to_path_buf());
        self.divider_press=None;
        if self.focus_after_load.is_some_and(|token|token.pane==pane){self.focus_after_load=None;}
        let slot=self.slot_mut(pane);
        if let Some(old)=slot.ready.as_mut(){old.suspend();}
        if let Some(old)=slot.pending.take(){old.cancel();}
        slot.pending=Some(ticket.clone());
        Ok(ticket)
    }
    /// Adopt only the exact outstanding load. Failure/cancel keeps the
    /// prior viewed document and never silently substitutes another version.
    pub(super) fn finish(&mut self,ticket:&OpenTicket,result:Result<LoadedDocument>,lib:&Library)->Result<bool>{
        if self.slot(ticket.token.pane).pending.as_ref()!=Some(ticket)||ticket.cancelled(){return Ok(false)}
        let focus=self.focus_after_load==Some(ticket.token);
        if focus{self.focus_after_load=None;}
        let slot=self.slot_mut(ticket.token.pane);
        slot.pending=None;
        let loaded=result?;
        ensure!(&loaded.ticket==ticket,"Comparison loader returned a different pane or attachment");
        ticket.stamp.recheck(lib,&ticket.location)?;
        slot.ready=Some(PaneView::install(loaded));
        if focus{self.active=ticket.token.pane;}
        Ok(true)
    }
    pub(super) fn close(&mut self,pane:PaneId){
        self.divider_press=None;
        if self.focus_after_load.is_some_and(|token|token.pane==pane){self.focus_after_load=None;}
        let slot=self.slot_mut(pane);
        if let Some(pending)=slot.pending.take(){pending.cancel();}
        *slot=Slot::default();
        if self.slots.iter().all(|slot|slot.pending.is_none()&&slot.ready.is_none()){
            self.root=None;self.active=PaneId::Left;self.focus_after_load=None;
        }else if self.active==pane{
            self.active=match pane{PaneId::Left=>PaneId::Right,PaneId::Right=>PaneId::Left};
        }
    }
    pub(super) fn clear(&mut self){self.close(PaneId::Left);self.close(PaneId::Right);}
    /// A loading request does not become the selected visual tab. Keep the
    /// last ready focus until this exact ticket is accepted, unless an
    /// explicit newer focus choice supersedes it.
    pub(super) fn request_focus_after_load(&mut self,ticket:&OpenTicket){
        if self.slot(ticket.token.pane).pending.as_ref()==Some(ticket){self.focus_after_load=Some(ticket.token);}
    }
    pub(super) fn focus_ready(&mut self,token:PaneToken)->bool{
        if self.loading(token.pane)||!self.view(token.pane).is_some_and(|view|view.token()==token){return false;}
        self.focus_after_load=None;
        let changed=self.active!=token.pane;self.active=token.pane;changed
    }
    /// Arm on the divider's capture-phase left press, before either pane's
    /// selection listeners run. Retire only unfinished pointer selections;
    /// completed raw/rendered/PDF selections and both scroll positions stay.
    pub(super) fn begin_divider_press(&mut self,left:PaneToken,right:PaneToken,start_x:f32,total:f32)->bool{
        if !start_x.is_finite()||!total.is_finite()||total<=0.||left.pane!=PaneId::Left||right.pane!=PaneId::Right
            ||self.loading(PaneId::Left)||self.loading(PaneId::Right)
            ||!self.view(PaneId::Left).is_some_and(|view|view.token()==left)
            ||!self.view(PaneId::Right).is_some_and(|view|view.token()==right){return false;}
        let start_left=self.split_layout(total).left;
        self.divider_press=Some(DividerPress{id:uuid::Uuid::new_v4(),left,right,start_x,total,start_left});
        for token in [left,right]{
            let Some(view)=self.view_mut(token)else{continue};
            match view.document_mut(){
                Document::Pdf(r)=>if r.drag_start.is_some(){r.clear_selection();},
                Document::Publication{publication,..}=>publication.clear_pending_comparison_gesture(),
            }
        }
        true
    }
    pub(super) fn divider_pressed(&self)->bool{self.divider_press.is_some()}
    pub(super) fn divider_press_id(&self)->Option<uuid::Uuid>{self.divider_press.map(|press|press.id)}
    pub(super) fn divider_origin(&self,left:PaneToken,right:PaneToken)->Option<f32>{
        self.divider_press.filter(|press|press.left==left&&press.right==right
            &&self.view(PaneId::Left).is_some_and(|view|view.token()==left)
            &&self.view(PaneId::Right).is_some_and(|view|view.token()==right)).map(|press|press.start_x)
    }
    /// All pointer positions are absolute logical pixels, not incremental
    /// deltas. Keep the measured width at the physical press across redraws.
    pub(super) fn drag_pressed_divider(&mut self,x:f32)->bool{
        let Some(press)=self.divider_press else{return false;};
        if !x.is_finite()||self.divider_origin(press.left,press.right).is_none(){return false;}
        self.drag_divider(press.total,press.start_left+x-press.start_x);true
    }
    pub(super) fn finish_divider_press(&mut self,id:uuid::Uuid)->bool{
        if self.divider_press_id()!=Some(id){return false;}self.divider_press=None;true
    }
    pub(super) fn focused_tab_key(&self)->Option<String>{self.view(self.active).map(|view|view.ticket.location.key())}
    pub(super) fn matching_ready_token(&self,pane:PaneId,location:&Location)->Option<PaneToken>{
        if self.loading(pane){return None;}
        self.view(pane).filter(|view|view.ticket.location.key()==location.key()).map(PaneView::token)
    }
    pub(super) fn pending_token(&self,pane:PaneId)->Option<PaneToken>{self.slot(pane).pending.as_ref().map(OpenTicket::token)}
    pub(super) fn active(&self)->PaneId{self.active}
    pub(super) fn is_open(&self)->bool{self.slots.iter().any(|slot|slot.pending.is_some()||slot.ready.is_some())}
    pub(super) fn any_loading(&self)->bool{self.slots.iter().any(|slot|slot.pending.is_some())}
    pub(super) fn view(&self,pane:PaneId)->Option<&PaneView>{self.slot(pane).ready.as_ref().filter(|view|view.source_current())}
    pub(super) fn loading(&self,pane:PaneId)->bool{self.slot(pane).pending.is_some()}
    pub(super) fn view_mut(&mut self,token:PaneToken)->Option<&mut PaneView>{
        let slot=self.slot_mut(token.pane);
        if slot.pending.is_some(){return None}
        slot.ready.as_mut().filter(|view|view.token()==token&&view.source_current())
    }
    pub(super) fn request_pdf_viewport(&mut self,token:PaneToken,page:u32,jump:bool)->Result<PdfViewportJob>{
        self.view_mut(token).context("Stale comparison pane")?.request_pdf_viewport(page,jump)
    }
    pub(super) fn request_pdf_zoom(&mut self,token:PaneToken,zoom:u32)->Result<PdfViewportJob>{
        let view=self.view_mut(token).context("Stale comparison pane")?;
        let Document::Pdf(r)=view.document_mut()else{anyhow::bail!("Not a PDF comparison pane")};
        ensure!((25..=400).contains(&zoom),"Comparison zoom out of range");
        let page=r.visible_page;let previous=(r.zoom_percent,r.fit_pending,r.auto_fit);
        r.zoom_percent=zoom;r.fit_pending=false;r.auto_fit=false;
        let result=view.request_pdf_viewport(page,true);
        if result.is_err(){
            if let Document::Pdf(r)=view.document_mut(){(r.zoom_percent,r.fit_pending,r.auto_fit)=previous;}
        }
        result
    }
    /// Width fit is independent per pane and preserves the page-relative
    /// scroll anchor. Manual zoom switches that pane out of this mode.
    pub(super) fn request_pdf_fit(&mut self,token:PaneToken,zoom:u32)->Result<PdfViewportJob>{
        let view=self.view_mut(token).context("Stale comparison pane")?;
        let Document::Pdf(r)=view.document_mut()else{anyhow::bail!("Not a PDF comparison pane")};
        ensure!(r.auto_fit&&!r.loading&&(25..=250).contains(&zoom),"Comparison fit unavailable");
        let page=r.visible_page;let fraction=r.view().offset_millionths as f32/1_000_000.;
        let previous=r.zoom_percent;let changed=previous!=zoom;
        r.zoom_percent=zoom;r.fit_pending=false;
        let result=view.request_pdf_viewport(page,false);
        let Document::Pdf(r)=view.document_mut()else{unreachable!()};
        if result.is_err(){
            // Do not retry a rejected worker submission on every render.
            r.zoom_percent=previous;r.auto_fit=false;r.fit_pending=false;
        }else if changed&&r.pages>0{
            r.list.reset(r.pages as usize);
            r.list.scroll_to(gpui::ListOffset{item_ix:(page-1) as usize,offset_in_item:gpui::px(fraction*r.page_size(page).1)});
        }
        result
    }
    pub(super) fn finish_pdf_viewport(&mut self,ticket:PdfViewportTicket,result:Result<reader::Reply>)->Result<bool>{
        let Some(view)=self.view_mut(ticket.pane)else{return Ok(false)};
        let Document::Pdf(r)=view.document_mut()else{return Ok(false)};
        if !r.loading||r.viewport_request_serial!=ticket.request||r.zoom_percent!=ticket.zoom{return Ok(false)}
        r.active_viewport_cancel=None;r.loading=false;
        let reply=match result{Ok(reply)=>reply,Err(error)=>{r.error=Some(format!("{error:#}"));return Err(error)}};
        let reader::Reply::Viewport(reply)=reply else{anyhow::bail!("Invalid comparison viewport reply")};
        ensure!(!reply.thumbnails&&reply.focus==ticket.page,"Unexpected comparison page or thumbnail reply");
        let initial=r.viewport_source.is_none();
        r.accept_viewport(reply,false)?;
        if ticket.jump&&!initial{r.jump_to(ticket.page);}
        Ok(true)
    }
    pub(super) fn request_pdf_selection(&mut self,token:PaneToken,page:u32,geometry:SelectionGeometry)->Result<PdfSelectionJob>{
        self.view_mut(token).context("Stale comparison pane")?.request_pdf_selection(page,geometry)
    }
    pub(super) fn finish_pdf_selection(&mut self,ticket:PdfSelectionTicket,result:Result<reader::Reply>)->Result<bool>{
        let Some(view)=self.view_mut(ticket.pane)else{return Ok(false)};
        let Document::Pdf(r)=view.document_mut()else{return Ok(false)};
        if !r.region_loading||r.loading||r.viewport_request_serial!=ticket.viewport||r.selection_token!=ticket.gesture
            ||r.page!=ticket.page||r.zoom_percent!=ticket.zoom{return Ok(false)}
        r.region_loading=false;
        let reader::Reply::Region{anchor,claim:None}=result? else{anyhow::bail!("Invalid comparison selection reply")};
        ensure!(anchor.page==ticket.page,"Comparison selection belongs to a different page");
        if !ticket.region{
            ensure!(reader::valid_rect(anchor.rect)&&anchor.effective_rects().iter().all(|rect|reader::valid_rect(*rect)),
                "Invalid returned comparison selection geometry");
            r.selection=Some(anchor.rect);r.selection_rects=anchor.effective_rects().to_vec();
        }
        r.selected_text=anchor.quote.unwrap_or_default();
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
/// Match Reader::logical_width (620px at 100%) and the comparison page row's
/// explicit 24px horizontal gutter; do not subtract global panes twice.
pub(super) fn fit_zoom_for_pane(width:f32)->u32{
    let available=((if width.is_finite(){width}else{0.})-24.).max(0.);
    ((available/620.*100.).floor() as u32).clamp(25,250)
}
const MIN_PANE:f32=240.;
// Wider transparent pointer band; the visible center rule remains 1px.
const DIVIDER:f32=8.;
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

/// Test the exact physical horizontal hit band of an already measured
/// container. Coordinates are window-logical pixels, never screen pixels or
/// stale requested widths. The end edges are half-open; adjacent bands and
/// clipped descendants cannot claim the same point.
pub(super) fn pointer_hits_horizontal_band(bounds:[f32;4],clip:[f32;4],band_offset:f32,band_width:f32,point:[f32;2])->bool{
    if bounds.into_iter().chain(clip).chain([band_offset,band_width]).chain(point).any(|v|!v.is_finite())
        ||band_offset<0.||band_width<=0.{return false;}
    let left=bounds[0]+band_offset;
    let right=(left+band_width).min(bounds[2]);
    point[0]>=left&&point[0]<right&&point[1]>=bounds[1]&&point[1]<bounds[3]
        &&point[0]>=clip[0]&&point[0]<clip[2]&&point[1]>=clip[1]&&point[1]<clip[3]
}

#[cfg(test)]
mod tests{
    use super::*;
    use std::io::Write;
    /// Minimal two-page PDF with real distinct native text, used only in an
    /// isolated temporary test library. Never modifies a user document.
    fn pdf()->Vec<u8>{
        let stream=|text:&str|{
            let commands=format!("BT /F1 12 Tf 10 70 Td ({text}) Tj ET\n");
            format!("<< /Length {} >>\nstream\n{}endstream",commands.len(),commands)
        };
        let objects=[
            "<< /Type /Catalog /Pages 2 0 R >>".to_owned(),
            "<< /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >>".to_owned(),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 160 140] /Resources << /Font << /F1 7 0 R >> >> /Contents 4 0 R >>".to_owned(),
            stream("First source page"),
            "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 160 140] /Resources << /Font << /F1 7 0 R >> >> /Contents 6 0 R >>".to_owned(),
            stream("Second source page"),
            "<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>".to_owned(),
        ];
        let mut out=b"%PDF-1.4\n".to_vec();let mut offsets=Vec::new();
        for (i,obj) in objects.iter().enumerate(){
            offsets.push(out.len());writeln!(&mut out,"{} 0 obj\n{}\nendobj",i+1,obj).unwrap();
        }
        let xref=out.len();write!(&mut out,"xref\n0 {}\n0000000000 65535 f \n",objects.len()+1).unwrap();
        for offset in offsets{writeln!(&mut out,"{offset:010} 00000 n ").unwrap();}
        write!(&mut out,"trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref}\n%%EOF\n",objects.len()+1).unwrap();
        out
    }
    fn library()->Result<(tempfile::TempDir,Library,Location,Vec<u8>)>{
        let dir=tempfile::tempdir()?;
        let source=dir.path().join("paper.pdf");let bytes=pdf();
        std::fs::write(&source,&bytes)?;
        let mut lib=Library::open(dir.path().join("library"))?;
        let unit=lib.create("Comparison fixture")?;lib.add_attachment(&unit,&source)?;
        let m=lib.load(&unit)?;let a=m.attachments.first().context("Fixture attachment missing")?;
        let location=Location{unit,attachment:a.id.clone(),version:a.version,title:m.title.clone(),
            cursor:Cursor::Pdf{delta:None,page:1,zoom:100,fit:false,offset_milli:0}};
        Ok((dir,lib,location,bytes))
    }
    fn open(views:&mut ComparisonViews,lib:&Library,pane:PaneId,location:Location)->Result<PaneToken>{
        let t=views.begin(pane,lib,location)?;
        let loaded=t.clone().load(lib,&||true)?;
        assert!(views.finish(&t,Ok(loaded),lib)?);Ok(t.token())
    }
    fn pdf_reader(view:&PaneView)->&reader::Reader{
        match view.document(){Document::Pdf(r)=>r,_=>panic!("Expected native PDF reader")}
    }
    #[test]
    fn comparison_focus_follows_only_accepted_exact_ready_tabs_and_repeated_key_preserves_view()->Result<()>{
        let (_tmp,mut lib,a,bytes)=library()?;
        let path=_tmp.path().join("second.pdf");std::fs::write(&path,&bytes)?;
        let unit=lib.create("Other fixture")?;lib.add_attachment(&unit,&path)?;
        let manifest=lib.load(&unit)?;let attachment=manifest.attachments.first().unwrap();
        let mut b=a.clone();b.unit=unit;b.attachment=attachment.id.clone();b.version=attachment.version;
        let mut views=ComparisonViews::default();
        let left=open(&mut views,&lib,PaneId::Left,a.clone())?;
        let pending=views.begin(PaneId::Right,&lib,b.clone())?;
        views.request_focus_after_load(&pending);
        assert_eq!(views.focused_tab_key(),Some(a.key()));
        assert!(!views.focus_ready(pending.token()),"pending must not select a tab");
        let loaded=pending.clone().load(&lib,&||true)?;
        assert!(views.finish(&pending,Ok(loaded),&lib)?);
        let right=pending.token();assert_eq!(views.active(),PaneId::Right);
        assert_eq!(views.focused_tab_key(),Some(b.key()));
        assert!(views.focus_ready(left));assert_eq!(views.focused_tab_key(),Some(a.key()));
        let replacement=views.begin(PaneId::Right,&lib,a.clone())?;
        views.request_focus_after_load(&replacement);
        assert_eq!(views.focused_tab_key(),Some(a.key()));
        // An explicit newer click on the ready left pane cancels requested
        // right autofocus, even if left is already the focused pane.
        assert!(!views.focus_ready(left));
        let loaded=replacement.clone().load(&lib,&||true)?;
        assert!(views.finish(&replacement,Ok(loaded),&lib)?);
        assert_eq!(views.active(),PaneId::Left);
        assert!(!views.focus_ready(right));
        assert!(views.focus_ready(replacement.token()));
        assert_eq!(views.focused_tab_key(),Some(a.key()));
        let Document::Pdf(r)=views.view_mut(replacement.token()).unwrap().document_mut()else{unreachable!()};
        r.zoom_percent=137;r.selected_text="Local selection".into();
        assert_eq!(views.matching_ready_token(PaneId::Right,&a),Some(replacement.token()));
        let r=pdf_reader(views.view(PaneId::Right).unwrap());
        assert_eq!(r.zoom_percent,137);assert_eq!(r.selected_text,"Local selection");
        views.clear();assert_eq!(views.focused_tab_key(),None);assert!(!views.is_open());
        Ok(())
    }
    #[test]
    fn comparison_auto_fit_uses_own_page_gutter_and_retains_manual_zoom_intent()->Result<()>{
        let (_tmp,lib,manual,_)=library()?;
        let mut auto=manual.clone();auto.cursor=Cursor::Pdf{delta:None,page:2,zoom:183,fit:true,offset_milli:320};
        assert_eq!(auto.key(),manual.key());
        let mut views=ComparisonViews::default();
        let left=open(&mut views,&lib,PaneId::Left,auto)?;
        let right=open(&mut views,&lib,PaneId::Right,manual)?;
        let l=pdf_reader(views.view(PaneId::Left).unwrap());
        let r=pdf_reader(views.view(PaneId::Right).unwrap());
        assert!(l.auto_fit&&l.fit_pending);assert_eq!(l.restore_fraction,320);
        assert!(!r.auto_fit&&!r.fit_pending);assert_eq!(r.zoom_percent,100);
        assert_ne!(left,right);
        // Default fixture app center is 410px per pane; 183% was a
        // full-window fit, not a deliberately selected enlarged view.
        assert_eq!(fit_zoom_for_pane(410.),62);
        assert!(620.*fit_zoom_for_pane(410.) as f32/100.+24.<=410.);
        assert_eq!(fit_zoom_for_pane(900.),141);
        assert_eq!(fit_zoom_for_pane(f32::NAN),25);
        assert_eq!(fit_zoom_for_pane(0.),25);
        Ok(())
    }
    #[test]
    fn actual_verified_same_attachment_has_independent_native_panes()->Result<()>{
        let (_tmp,lib,location,bytes)=library()?;let mut views=ComparisonViews::default();
        let left=open(&mut views,&lib,PaneId::Left,location.clone())?;
        let mut other=location.clone();other.cursor=Cursor::Pdf{delta:None,page:2,zoom:80,fit:false,offset_milli:320};
        let right=open(&mut views,&lib,PaneId::Right,other.clone())?;
        assert_ne!(left,right);
        assert_eq!(views.view(PaneId::Right).unwrap().location(),other);
        let right_before=views.view(PaneId::Right).unwrap().location();
        let r=views.view_mut(left).unwrap();
        let Document::Pdf(r)=r.document_mut()else{unreachable!()};
        r.zoom_percent=140;r.selected_text="Left local selection".into();r.selection=Some([0.,0.,0.5,0.5]);
        assert_eq!(views.view(PaneId::Right).unwrap().location(),right_before);
        assert!(pdf_reader(views.view(PaneId::Right).unwrap()).selected_text.is_empty());
        assert!(pdf_reader(views.view(PaneId::Right).unwrap()).selection.is_none());
        assert_eq!(pdf_reader(views.view(PaneId::Left).unwrap()).source,pdf_reader(views.view(PaneId::Right).unwrap()).source);
        assert_eq!(std::fs::read(lib.verified_attachment_path(&location.unit,&location.attachment)?)?,bytes);
        views.close(PaneId::Left);
        assert!(views.view_mut(left).is_none()&&views.view_mut(right).is_some());
        Ok(())
    }
    #[test]
    fn actual_markdown_html_comparison_has_independent_render_source_scroll_and_verified_bytes()->Result<()>{
        let dir=tempfile::tempdir()?;let mut lib=Library::open(dir.path().join("library"))?;
        let unit=lib.create("Publication comparison")?;
        let raw="# 研究

中**译**文 😀
";let md=dir.path().join("paper.md");std::fs::write(&md,raw)?;
        lib.add_attachment(&unit,&md)?;
        let html_raw="<p>Visible comparison</p><script>inert script</script>";
        let html=dir.path().join("page.html");std::fs::write(&html,html_raw)?;lib.add_attachment(&unit,&html)?;
        let manifest=lib.load(&unit)?;let revision=manifest.revision;
        let location=|name:&str|->Location{
            let a=manifest.attachments.iter().find(|a|a.file_name==name).unwrap();
            Location{unit:unit.clone(),attachment:a.id.clone(),version:a.version,title:name.into(),
                cursor:Cursor::Publication{epub:false,streamed:false,chapter:1,offset:0,fragment:None}}
        };
        let mut views=ComparisonViews::default();
        let left=open(&mut views,&lib,PaneId::Left,location("paper.md"))?;
        let right=open(&mut views,&lib,PaneId::Right,location("paper.md"))?;
        let Document::Publication{publication:p,viewport}=views.view_mut(left).unwrap().document_mut()else{unreachable!()};
        viewport.handle(p).set_offset(gpui::point(gpui::px(0.),gpui::px(-48.)));
        let mut next=p.clone().load_source_view(lib.root(),0,&||true)?;
        assert_eq!(next.source_view_text().unwrap().0,raw);
        viewport.handle(&next).set_offset(gpui::point(gpui::px(0.),gpui::px(-16.)));
        next.set_rendered();
        assert_eq!(viewport.handle(&next).offset().y,gpui::px(-48.));*p=next;
        let Document::Publication{publication:p,viewport}=views.view_mut(right).unwrap().document_mut()else{unreachable!()};
        assert!(!p.source_mode());assert_eq!(viewport.handle(p).offset().y,gpui::px(0.));
        viewport.handle(p).set_offset(gpui::point(gpui::px(0.),gpui::px(-12.)));
        let next=p.clone().load_source_view(lib.root(),0,&||true)?;
        assert!(next.source_mode());*p=next;
        let Document::Publication{publication:p,viewport}=views.view(PaneId::Left).unwrap().document()else{unreachable!()};
        assert!(!p.source_mode());assert_eq!(viewport.handle(p).offset().y,gpui::px(-48.));
        let replacement=open(&mut views,&lib,PaneId::Right,location("page.html"))?;
        assert!(views.view_mut(right).is_none()&&views.view_mut(left).is_some());
        let Document::Publication{publication:p,..}=views.view_mut(replacement).unwrap().document_mut()else{unreachable!()};
        let visible=p.comparison_blocks().iter().flat_map(|block|block.runs.iter().map(|run|run.text.as_str())).collect::<String>();
        assert!(visible.contains("Visible comparison")&&!visible.contains("inert script"));
        let next=p.clone().load_source_view(lib.root(),0,&||true)?;assert_eq!(next.source_view_text().unwrap().0,html_raw);*p=next;
        assert_eq!(lib.load(&unit)?.revision,revision);
        for (name,expected) in [("paper.md",raw),("page.html",html_raw)]{
            let loc=location(name);assert_eq!(std::fs::read(lib.verified_attachment_path(&loc.unit,&loc.attachment)?)?,expected.as_bytes());
        }
        Ok(())
    }
    #[test]
    fn comparison_denies_stale_cross_pane_and_changed_physical_source()->Result<()>{
        let (_tmp,lib,location,bytes)=library()?;let mut views=ComparisonViews::default();
        let first=views.begin(PaneId::Left,&lib,location.clone())?;
        let prior=first.clone().load(&lib,&||true)?;
        let newer=views.begin(PaneId::Left,&lib,location.clone())?;
        assert!(first.cancelled()&&first.clone().load(&lib,&||true).is_err());
        assert!(!views.finish(&first,Ok(prior),&lib)?);
        assert!(views.view(PaneId::Left).is_none());
        let against_right=newer.clone().load(&lib,&||true)?;
        let right=views.begin(PaneId::Right,&lib,location.clone())?;
        assert!(views.finish(&right,Ok(against_right),&lib).is_err());
        assert!(views.view(PaneId::Right).is_none());
        let loaded=newer.clone().load(&lib,&||true)?;
        assert!(views.finish(&newer,Ok(loaded),&lib)?);
        let mut wrong=location.clone();wrong.version+=1;
        assert!(views.begin(PaneId::Right,&lib,wrong).is_err());
        let t=views.begin(PaneId::Right,&lib,location.clone())?;
        let path=lib.verified_attachment_path(&location.unit,&location.attachment)?;
        let mut changed=bytes.clone();changed[8]^=1;
        // Tamper only this isolated fixture even if a platform stores
        // imported originals with read-only file permissions.
        let mut permissions=std::fs::metadata(&path)?.permissions();permissions.set_readonly(false);
        std::fs::set_permissions(&path,permissions)?;
        std::fs::write(&path,&changed)?;
        assert!(t.clone().load(&lib,&||true).is_err(),"same-size changed PDF must fail actual hash");
        assert_eq!(std::fs::read(&path)?,changed,"comparison never repairs/modifies source");
        assert!(views.finish(&t,Err(anyhow::anyhow!("Source verification failed")),&lib).is_err());
        assert!(views.view(PaneId::Right).is_none());
        assert!(views.view_mut(newer.token()).is_some());
        Ok(())
    }
    #[test]
    fn divider_press_is_exact_and_retires_only_unfinished_pointer_selection()->Result<()>{
        let (_tmp,lib,location,bytes)=library()?;
        let mut views=ComparisonViews::default();
        let left=open(&mut views,&lib,PaneId::Left,location.clone())?;
        let right=open(&mut views,&lib,PaneId::Right,location.clone())?;
        let rect=[0.1,0.1,0.2,0.2];
        let Document::Pdf(l)=views.view_mut(left).unwrap().document_mut()else{unreachable!()};
        l.selected_text="Completed selection".into();l.selection=Some(rect);l.selection_rects=vec![rect];
        let Document::Pdf(r)=views.view_mut(right).unwrap().document_mut()else{unreachable!()};
        r.drag_start=Some([0.1,0.1]);r.selection=Some(rect);r.selection_rects=vec![rect];
        assert!(!views.begin_divider_press(right,left,480.,1000.));
        assert!(views.begin_divider_press(left,right,480.,1000.));
        let first=views.divider_press_id().unwrap();assert!(views.divider_pressed());
        assert_eq!(views.divider_origin(left,right),Some(480.));
        assert_eq!(views.divider_origin(right,left),None);
        let l=pdf_reader(views.view(PaneId::Left).unwrap());
        assert_eq!(l.selected_text,"Completed selection");assert_eq!(l.selection,Some(rect));
        let r=pdf_reader(views.view(PaneId::Right).unwrap());
        assert!(r.drag_start.is_none()&&r.selection.is_none()&&r.selection_rects.is_empty());
        // An old deferred mouse-up cannot clear a newer physical press.
        assert!(views.begin_divider_press(left,right,555.,1000.));
        let second=views.divider_press_id().unwrap();assert_ne!(first,second);
        assert!(!views.finish_divider_press(first));assert_eq!(views.divider_origin(left,right),Some(555.));
        assert!(views.finish_divider_press(second));assert!(!views.divider_pressed());
        assert_eq!(views.divider_origin(left,right),None);
        assert!(views.begin_divider_press(left,right,620.,1000.));
        let pending=views.begin(PaneId::Right,&lib,location.clone())?;
        assert!(!views.divider_pressed());assert!(!views.begin_divider_press(left,right,620.,1000.));
        views.clear();assert!(!views.divider_pressed());assert!(pending.cancelled());
        assert_eq!(std::fs::read(lib.verified_attachment_path(&location.unit,&location.attachment)?)?,bytes);
        Ok(())
    }
    #[test]
    fn measured_divider_band_accepts_only_real_window_local_visible_pixels(){
        // Actual inspector-open geometry in local window coordinates:
        // screenshot x556 minus the native window's desktop x82.
        let bounds=[63.,70.,885.,750.];
        let split=SplitLayout::new(822.,0.5);
        let hit=|p|pointer_hits_horizontal_band(bounds,bounds,split.left,split.divider,p);
        assert!(hit([474.,400.]));assert!(hit([470.,70.]));
        assert!(!hit([469.99,400.]));assert!(!hit([478.,400.]));
        assert!(!hit([474.,69.99]));assert!(!hit([474.,750.]));
        // A nested clip can hide the whole band or just one portion.
        assert!(!pointer_hits_horizontal_band(bounds,[63.,70.,470.,750.],split.left,split.divider,[474.,400.]));
        assert!(pointer_hits_horizontal_band(bounds,[473.,100.,885.,600.],split.left,split.divider,[474.,400.]));
        assert!(!pointer_hits_horizontal_band(bounds,[473.,100.,885.,600.],split.left,split.divider,[470.,400.]));
        assert!(!pointer_hits_horizontal_band(bounds,bounds,split.left,split.divider,[f32::NAN,400.]));
    }
    #[test]
    fn physical_divider_pointer_reuses_press_width_and_preserves_completed_selection()->Result<()>{
        let (_tmp,lib,location,bytes)=library()?;
        let mut views=ComparisonViews::default();
        let left=open(&mut views,&lib,PaneId::Left,location.clone())?;
        let right=open(&mut views,&lib,PaneId::Right,location.clone())?;
        views.focus_ready(left);
        let rect=[0.1,0.1,0.2,0.2];
        let Document::Pdf(l)=views.view_mut(left).unwrap().document_mut()else{unreachable!()};
        l.selected_text="Completed selection".into();l.selection=Some(rect);l.selection_rects=vec![rect];
        assert!(!views.drag_pressed_divider(760.));
        assert!(views.begin_divider_press(left,right,716.,1142.));
        let id=views.divider_press_id().unwrap();
        for (x,w) in [(724.,575.),(760.,611.),(796.,647.),(796.,647.)]{
            assert!(views.drag_pressed_divider(x));
            assert!((views.split_layout(1142.).left-w).abs()<0.01);
        }
        assert!(!views.drag_pressed_divider(f32::NAN));
        assert!((views.split_layout(1142.).right-487.).abs()<0.01);
        assert_eq!(views.active(),PaneId::Left);
        let l=pdf_reader(views.view(PaneId::Left).unwrap());
        assert_eq!(l.selected_text,"Completed selection");assert_eq!(l.selection,Some(rect));
        assert!(views.finish_divider_press(id));
        assert!(!views.drag_pressed_divider(900.));
        assert!((views.split_layout(1142.).left-647.).abs()<0.01);
        // A new press uses its own measured width; neither a stale release
        // nor a replaced pane may mutate the current split.
        assert!(views.begin_divider_press(left,right,796.,1142.));
        assert!(!views.finish_divider_press(id));
        assert!(views.drag_pressed_divider(756.));
        assert!((views.split_layout(1142.).left-607.).abs()<0.01);
        let pending=views.begin(PaneId::Right,&lib,location.clone())?;
        assert!(!views.divider_pressed());assert!(!views.drag_pressed_divider(900.));
        assert!(!views.begin_divider_press(left,right,756.,1142.));
        views.clear();assert!(pending.cancelled());
        assert_eq!(std::fs::read(lib.verified_attachment_path(&location.unit,&location.attachment)?)?,bytes);
        Ok(())
    }
    #[test]
    fn center_divider_clamps_without_modifying_global_panes(){
        let mut views=ComparisonViews::default();
        for total in [0.,4.,220.,485.,800.,1600.]{
            let p=views.split_layout(total);
            assert!((p.left+p.divider+p.right-total).abs()<0.01&&p.left>=0.&&p.right>=0.);
        }
        views.drag_divider(1000.,650.);let p=views.split_layout(1000.);
        assert!((p.left-650.).abs()<0.01&&(p.right-342.).abs()<0.01);
        let narrow=views.split_layout(300.);assert_eq!(narrow.left,narrow.right);
        assert!((views.split_layout(1000.).left-650.).abs()<0.01);
        views.drag_divider(1000.,900.);assert_eq!(views.split_layout(1000.).right,MIN_PANE);
    }
    #[test]
    #[ignore="requires actual pinned PDFium runtime"]
    fn actual_native_comparison_workers_render_and_select_two_pages_without_writes()->Result<()>{
        use futures::executor::block_on;
        let (_tmp,lib,location,bytes)=library()?;
        let revision=lib.load(&location.unit)?.revision;
        let mut views=ComparisonViews::default();
        let mut fit_location=location.clone();fit_location.cursor=Cursor::Pdf{delta:None,page:1,zoom:183,fit:true,offset_milli:0};
        let left=open(&mut views,&lib,PaneId::Left,fit_location)?;
        let mut other=location.clone();other.cursor=Cursor::Pdf{delta:None,page:2,zoom:80,fit:false,offset_milli:0};
        let right=open(&mut views,&lib,PaneId::Right,other)?;
        let a=views.request_pdf_fit(left,fit_zoom_for_pane(410.))?;
        let b=views.request_pdf_viewport(right,2,true)?;
        assert!(views.finish_pdf_viewport(a.ticket,block_on(a.receiver)?)?);
        assert!(views.finish_pdf_viewport(b.ticket,block_on(b.receiver)?)?);
        let l=pdf_reader(views.view(PaneId::Left).unwrap());
        let r=pdf_reader(views.view(PaneId::Right).unwrap());
        assert_eq!((l.page,r.page),(1,2));assert!(l.text.contains("First source page")&&r.text.contains("Second source page"));
        assert_eq!(l.zoom_percent,62);assert!(l.auto_fit&&l.logical_width()+24.<=410.);
        assert_eq!(r.zoom_percent,80);assert!(!r.auto_fit);
        let a=views.request_pdf_selection(left,1,SelectionGeometry::Region([0.,0.,1.,1.]))?;
        let b=views.request_pdf_selection(right,2,SelectionGeometry::Region([0.,0.,1.,1.]))?;
        assert!(views.finish_pdf_selection(a.ticket,block_on(a.receiver)?)?);
        assert!(views.finish_pdf_selection(b.ticket,block_on(b.receiver)?)?);
        assert!(pdf_reader(views.view(PaneId::Left).unwrap()).selected_text.contains("First source page"));
        assert!(pdf_reader(views.view(PaneId::Right).unwrap()).selected_text.contains("Second source page"));
        assert_eq!(lib.load(&location.unit)?.revision,revision);
        assert_eq!(std::fs::read(lib.verified_attachment_path(&location.unit,&location.attachment)?)?,bytes);
        Ok(())
    }
}
