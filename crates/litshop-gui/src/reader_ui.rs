use super::*;
use gpui::{AnyElement, MouseButton, Pixels, Point, canvas, img, rgba};

/// Only use a deliberately retained exact authored RGBA after validation.
/// Legacy annotations keep the existing default opacity.
fn reviewed_external_rgba(anchor: &serde_json::Value) -> Option<[u8; 4]> {
    let values = anchor.get("external_rgba")?.as_array()?;
    if values.len() != 4 {
        return None;
    }
    let mut rgba = [0u8; 4];
    for (output, input) in rgba.iter_mut().zip(values) {
        *output = u8::try_from(input.as_u64()?).ok()?;
    }
    (rgba[3] > 0).then_some(rgba)
}

/// Compact swatches retain an explicit non-color selection marker and
/// localized tooltip. Post-gesture swatches edit the same sidecar; the sidebar
/// and composer use the same graphic for filter and draft selection.
fn annotation_swatch(id:impl Into<gpui::ElementId>,color:u32,label:&str,selected:bool)->gpui::Stateful<Div> {
    use crate::design_system as ds;
    let tip=gpui::SharedString::from(crate::i18n::text(label));
    div().id(id).tab_index(0).size(px(19.)).flex_shrink_0().rounded_sm().p(px(1.))
        .border_1().border_color(rgb(if selected{ds::ACCENT}else{ds::LINE}))
        .cursor_pointer().focus(|s|s.border_color(rgb(ds::ACCENT))).hover(|s|s.border_color(rgb(ds::INK)))
        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
        .child(div().size_full().rounded_sm().bg(gpui::rgb(color)).flex().items_center().justify_center()
            .children(selected.then(||ds::icon("check",ds::INK,12.))))
}

/// Owner's exact painted document/gesture. A completed old-page write may
/// update the unit but cannot latch onto a different selection or reader.
#[derive(Clone)]
struct MarkupTicket {
    source: reader::Source,
    open_serial:u64,
    selection_token:u64,
    page:u32,
    has_rect:bool,
    comment:String,
}
impl MarkupTicket {
    fn same_reader(&self,r:&reader::Reader)->bool {
        r.source_matches(&self.source)&&r.open_serial==self.open_serial
    }
    fn same_gesture(&self,r:&reader::Reader)->bool {
        self.same_reader(r)&&r.selection_token==self.selection_token
            &&if self.has_rect{r.page==self.page}else{r.visible_page==self.page}
    }
}
pub(super) struct MarkupCompletion {
    ticket: MarkupTicket,
    result: Result<litshop_core::ReaderMarkupReceipt>,
}
pub(super) struct AnnotationClearCompletion{
    source:reader::Source,serial:u64,
    result:Result<litshop_core::ReaderAnnotationClearReceipt>,
}
#[derive(Clone)]
struct AnnotationClearReview{
    root:PathBuf,epoch:Arc<()>,source:reader::Source,serial:u64,
    request:litshop_core::ReaderAnnotationClearRequest,
}
struct AnnotationClearDialog{
    owner:crate::owned_dialog::DialogOwner<Workbench>,
    review:Option<AnnotationClearReview>,
    message:String,error:Option<String>,
}
impl AnnotationClearDialog{
    fn confirm(&mut self,window:&mut Window,cx:&mut Context<Self>){
        let Some(review)=self.review.clone()else{return;};
        let result=self.owner.update_entity(cx,move|this,cx|this.commit_reader_annotation_clear(review,cx)).and_then(|r|r);
        match result{
            Ok(())=>{
                // One owner admission only, even if native child teardown
                // temporarily fails. Closing/cancelling never starts a job.
                self.review=None;
                window.defer(cx,|w,cx|if crate::owned_dialog::prepare_child_close(w,cx){w.remove_window()});
                cx.notify();
            }
            Err(e)=>{self.error=Some(format!("{e:#}"));cx.notify();}
        }
    }
}
impl Render for AnnotationClearDialog{
    fn render(&mut self,window:&mut Window,cx:&mut Context<Self>)->impl IntoElement{
        use crate::design_system as ds;
        use crate::desktop_ui::{inner_width,measured_width};
        // Keep the reviewed dialog's cross-axis allocation definite even
        // inside native Root's flex/scroll layout. This is the actual viewport
        // less the same physical padding applied below, not a modal-size guess.
        let width=f32::from(window.viewport_size().width);
        let padding=12.;
        let inner=inner_width(width,padding*2.);
        measured_width(div().h_full(),width).flex().flex_col().p(px(padding)).gap_2()
            .child(measured_width(div(),inner).text_sm().child(crate::i18n::text("reader.annotation.clear-saved")))
            .child(measured_width(div().id("annotation-clear-review-text"),inner).flex_1().min_h_0().overflow_y_scroll()
                .child(measured_width(div(),inner).text_sm().whitespace_normal().child(self.message.clone())))
            .children(self.error.as_ref().map(|e|measured_width(div(),inner).text_xs().text_color(rgb(ds::DANGER)).whitespace_normal().child(display_untrusted(e,512))))
            .child(measured_width(div(),inner).flex_shrink_0().flex().items_center().justify_end().gap_2()
                .child(ds::dialog_button("annotation-clear-cancel",crate::i18n::data(crate::i18n::compact("pdf.external.cancel")))
                    .on_click(cx.listener(|_,_,w,cx|w.defer(cx,|w,cx|if crate::owned_dialog::prepare_child_close(w,cx){w.remove_window()}))))
                .child(ds::dialog_button("annotation-clear-confirm",crate::i18n::action("reader.annotation.clear-saved"))
                    .when(self.review.is_none(),|d|d.opacity(0.45))
                    .when(self.review.is_some(),|d|d.on_click(cx.listener(|this,_,w,cx|this.confirm(w,cx))))))
    }
}
// A read-only attachment completion must not invalidate catalog pages/selection.
fn pdf_opened_outcome(source:reader::Source,page:u32,viewport:Option<reader::ViewportReply>)->jobs::Outcome{
    jobs::Outcome{
        reader:Some((source,page)),reader_viewport:viewport,skip_refresh:true,
        ..jobs::Outcome::message(crate::i18n::text("reader-label.reader.rendering"))
    }
}
impl Workbench {
    pub(super) fn open_pdf(
        &mut self,
        attachment_id: String,
        delta_id: Option<String>,
        page: u32,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.open_pdf_checked(attachment_id, delta_id, page, None, cx)
    }
    pub(super) fn open_pdf_checked(
        &mut self,
        attachment_id: String,
        delta_id: Option<String>,
        page: u32,
        expected: Option<(u64, Option<String>)>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        self.open_pdf_checked_inner(attachment_id,delta_id,page,expected,None,cx)
    }
    /// Exact owner content-island admission uses the same verified PDF job,
    /// but additionally pins unit revision, original and displayed delta.
    pub(super) fn open_pdf_host_checked(
        &mut self,attachment_id:String,delta_id:Option<String>,page:u32,
        host:crate::native_reader_host::ReaderSourceWitness,cx:&mut Context<Self>,
    )->Result<()>{
        self.open_pdf_checked_inner(attachment_id,delta_id,page,None,Some(host),cx)
    }
    fn open_pdf_checked_inner(
        &mut self,attachment_id:String,delta_id:Option<String>,page:u32,
        expected:Option<(u64,Option<String>)>,host:Option<crate::native_reader_host::ReaderSourceWitness>,
        cx:&mut Context<Self>,
    )->Result<()>{
        let unit_id = self.selected_id()?;
        let tab_part = format!("pdf:{}", delta_id.as_deref().unwrap_or("original"));
        self.prepare_reader_open(&unit_id, &attachment_id, &tab_part)?;
        let memory=self.tabs.pending_memory.clone();
        // Fit is clamped to 250%; sample the initial screen once at that
        // ceiling so the first layout can reuse the exact verified pixels.
        let width=if let Some(reader_tabs::Location{cursor:reader_tabs::Cursor::Pdf{zoom,fit:false,..},..})=self.tabs.pending_location.as_ref(){(620.*(*zoom as f32)/100.).round() as u32}else{1550};
        if !self.reader_comment_input.read(cx).value().trim().is_empty() {
            return Err(anyhow!("{}",crate::i18n::text("reader-label.reader.pending-draft")));
        }
        self.start_reader_open_job(
            crate::i18n::text("reader-label.reader.open-verifying"),
            true,
            (unit_id.clone(),attachment_id.clone(),delta_id.clone()),
            move |lib, control| {
                let item = lib.load(&unit_id)?;
                let a = item
                    .attachments
                    .iter()
                    .find(|a| a.id == attachment_id)
                    .context("缺失原始附件")?;
                if let Some(witness)=host.as_ref(){
                    witness.verify(&item,a,delta_id.as_deref())?;
                    if delta_id.is_some(){lib.verified_attachment_path(&unit_id,&attachment_id)?;}
                }
                if let Some((version, sha256)) = expected.as_ref() {
                    anyhow::ensure!(
                        *version == a.version && sha256.as_ref().is_none_or(|sha| *sha == a.sha256),
                        "PDF 搜索来源属于不同原件版本，请重建索引"
                    );
                }
                let (name,sha256,bytes) = if let Some(delta) = delta_id.as_ref() {
                    let d = item
                        .deltas
                        .iter()
                        .find(|d| &d.id == delta && d.attachment_id == attachment_id && d.attachment_version == a.version)
                        .context("显示版本不属于当前 PDF")?;
                    (
                        crate::i18n::format_text("dynamic.reader.external-version",&[("name",format!("{}",d.file_name))]),d.sha256.clone(),d.size,
                    )
                } else {
                    (
                        a.file_name.clone(),a.sha256.clone(),a.size,
                    )
                };
                if let Some(memory)=&memory{memory.match_original(&unit_id,&attachment_id,a,delta_id.as_deref(),&sha256)?;}
                let path=lib.check_pdf_reader_binding(&unit_id,&attachment_id,a.version,delta_id.as_deref(),&sha256,bytes)?;
                control.check()?;
                let runtime=env::var_os("LIT_PDFIUM_PATH").map(PathBuf::from);
                let pdf=litshop_pdf::PdfEngine::bind(runtime.as_deref())?;
                let cancel=litshop_pdf::ViewportCancellation::from_flag(control.flag());
                let (focus,batch)=pdf.render_reader_viewport(&path,&sha256,bytes,None,page,width,false,false,Some(&cancel))?;
                control.check()?;
                anyhow::ensure!(path==lib.check_pdf_reader_binding(&unit_id,&attachment_id,a.version,delta_id.as_deref(),&sha256,bytes)?,"PDF binding changed during open");
                let viewport=reader::ViewportReply{source:batch.source.clone(),geometry:batch.pages.iter().map(|p|p.geometry.clone()).collect(),batch,focus,thumbnails:false};
                let source = reader::Source {
                    unit_id,
                    attachment_id,
                    attachment_version: a.version,
                    delta_id,
                    path,
                    display_name: name,sha256,bytes,
                };
                Ok(pdf_opened_outcome(source,page,Some(viewport)))
            },
            cx,
        )
    }
    pub(super) fn launch_reader(
        &mut self,
        source: reader::Source,
        page: u32,
        initial:Option<reader::ViewportReply>,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        if self.reader_worker.is_none() {
            self.reader_worker = Some(reader::Worker::start()?);
        }
        self.reader_serial = self.reader_serial.wrapping_add(1);
        let mut viewer = reader::Reader::new(source, page, self.reader_serial);
        if self.literature_default_probe_pending(){viewer.right_open=true;}
        if let Some(reader_tabs::Location {
            cursor: reader_tabs::Cursor::Pdf { zoom, fit, offset_milli,.. },
            ..
        }) = self.tabs.pending_location.as_ref()
        {
            viewer.zoom_percent = *zoom;
            viewer.restore_fraction=*offset_milli;
            viewer.fit_pending=*fit;viewer.auto_fit=*fit;
        }
        let has_initial=initial.is_some();
        if let Some(viewport)=initial{
            viewer.accept_viewport(viewport,false)?;
            viewer.initial_fit_raster=viewer.fit_pending;
        }
        let weak=cx.weak_entity();let open_serial=viewer.open_serial;
        viewer.list.set_scroll_handler(move|event,_,app|{
            // GPUI 0.2 reports the pre-scroll range while holding its list borrow. Read exact
            // committed logical top after dispatch; never reenter ListState in this handler.
            let len=event.visible_range.len().max(1);let weak=weak.clone();
            app.defer(move|app|{let _=weak.update(app,|this,cx|{
                let Some(r)=this.reader.as_ref().filter(|r|r.open_serial==open_serial)else{return;};
                let start=r.list.logical_scroll_top().item_ix;let end=start.saturating_add(len+1).min(r.pages as usize);
                this.reader_viewport_scrolled(start..end,cx);
            });});
        });
        let weak=cx.weak_entity();
        viewer.thumbnail_list.set_scroll_handler(move|_,_,app|{
            let weak=weak.clone();app.defer(move|app|{let _=weak.update(app,|this,cx|{
                let Some(r)=this.reader.as_ref().filter(|r|r.open_serial==open_serial)else{return;};
                let first=r.thumbnail_list.logical_scroll_top().item_ix as u32+1;let _=this.request_reader_thumbnails(first,cx);
            });});
        });
        let fit_pending=viewer.fit_pending;
        // Every successfully installed viewer is a new reader generation,
        // including reopening exactly the same attachment/version.
        self.reader_assistant.clear();
        self.reader = Some(viewer);
        if !has_initial&&!fit_pending{self.request_page(page,cx)?;}
        self.finish_reader_open();
        Ok(())
    }
    /// Called from the native window render before composing the reader.
    /// Default opens at actual available fit width; tab revisit retains reviewed zoom.
    pub(super) fn reader_fit_initial(&mut self,window:&mut Window,cx:&mut Context<Self>){
        use gpui::Focusable as _;
        if let Some(comment)=self.reader.as_mut().and_then(|r|r.markup_comment_reset.take()){
            if self.reader_comment_input.read(cx).value().as_ref()==comment.as_str(){
                self.reader_comment_input.update(cx,|s,cx|s.set_value("",window,cx));
            }
        }
        if let Some(r)=self.reader.as_ref(){
            let value=r.visible_page.to_string();
            if (self.reset_reader_page_input || !self.reader_page_input.read(cx).focus_handle(cx).is_focused(window))
                && self.reader_page_input.read(cx).value().as_ref()!=value {
                self.reader_page_input.update(cx,|s,cx|s.set_value(value,window,cx));
            }
            self.reset_reader_page_input=false;
        }
        if !self.pdf_reader_in_center() || cx.has_active_drag() || self.desktop.split_drag.is_some() { return; }
        let (panes,total,_)=self.library_split_metrics(window);
        let width=panes.pdf_document_fit_width(total,self.reader.as_ref().is_some_and(|r|r.sidebar_open));
        let desired=((width/620.*100.).floor() as u32).clamp(35,250);
        let Some(r)=self.reader.as_mut() else{return;};
        // A live auto-fit follows constrained/clamped pane widths and actual
        // window resize. A manually zoomed document keeps its reviewed zoom.
        if (!r.fit_pending&&(!r.auto_fit||r.zoom_percent==desired))
            ||r.loading||r.selection.is_some()||r.region_loading||!self.reader_comment_input.read(cx).value().trim().is_empty(){return;}
        let page=r.visible_page;let fraction=(f32::from(r.list.logical_scroll_top().offset_in_item)/r.page_size(page).1.max(1.)).clamp(0.,1.);
        let old=r.zoom_percent;let changed=old!=desired;
        r.zoom_percent=desired;r.fit_pending=false;
        let initial_reused=r.reuse_initial_fit(old,desired);
        if changed&&r.pages>0{r.list.reset(r.pages as usize);r.list.scroll_to(gpui::ListOffset{item_ix:(page-1) as usize,offset_in_item:px(fraction*r.page_size(page).1)});}
        if !initial_reused{if let Err(e)=self.request_viewport_page(page,false,cx){self.report(Err(e),"");}}
    }
    pub(super) fn submit_reader_page(&mut self,cx:&mut Context<Self>)->Result<()> {
        let pages = self.reader.as_ref().context(crate::i18n::text("reader-label.reader.no-pdf"))?.pages;
        let page = reader::parse_reader_page(self.reader_page_input.read(cx).value().trim(),pages)?;
        self.request_page(page,cx)
    }
    pub(super) fn request_page(&mut self,page:u32,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(!self.ocr_editing,"{}",crate::i18n::text("reader-label.reader.ocr-draft"));
        anyhow::ensure!(self.reader_comment_input.read(cx).value().trim().is_empty(),"{}",crate::i18n::text("reader-label.reader.save-annotation"));
        let r=self.reader.as_mut().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        anyhow::ensure!(!r.loading,"{}",crate::i18n::text("reader-label.reader.render-pending"));
        let page=if r.pages>0{page.clamp(1,r.pages)}else{page.max(1)};
        let previous=(r.pages>0).then(||r.view());
        r.clear_selection();r.visible_page=page;r.jump_to(page);
        self.request_viewport_page(page,false,cx)?;
        if let (Some(previous),Some(r))=(previous,self.reader.as_mut()){
            if previous.page!=page || previous.offset_millionths!=0 {r.view_history.visit(previous);}
        }
        Ok(())
    }
    fn request_viewport_page(&mut self,page:u32,preserve_active:bool,cx:&mut Context<Self>)->Result<()>{
        let r=self.reader.as_mut().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        if r.loading{r.requested_visible=Some(page);return Ok(());}
        if r.pages>0 && r.image_for(page).is_some() && (preserve_active||r.text_ready.contains(&(page,r.zoom_percent))){
            if !preserve_active{r.show_cached(page);r.visible_page=page;}
            cx.notify();return Ok(());
        }
        self.reader_serial=self.reader_serial.wrapping_add(1);
        let serial=self.reader_serial;r.viewport_request_serial=serial;
        if !preserve_active{r.serial=serial;}
        let cancel=litshop_pdf::ViewportCancellation::default();
        let job=reader::Job::Viewport{source:r.source.clone(),inspected:r.viewport_source.clone(),page,width:(r.logical_width().round() as u32).clamp(256,4096),geometry_needed:!r.geometry.contains_key(&page),thumbnails:false,cancel:cancel.clone()};
        let receiver=self.reader_worker.as_ref().context(crate::i18n::text("reader-label.reader.worker-off"))?.submit(job)?;
        r.loading=true;r.active_viewport_cancel=Some(cancel);r.error=None;
        cx.spawn(async move |weak,cx|{
            let outcome=receiver.await.map_err(|_|anyhow!("{}",crate::i18n::text("reader-label.reader.worker-closed"))).and_then(|r|r);
            let _=weak.update(cx,|this,cx|{
                let mut pending=None;let mut thumbs=None;let mut outline=false;
                if let Some(r)=this.reader.as_mut().filter(|r|r.viewport_request_serial==serial){
                    r.loading=false;r.active_viewport_cancel=None;
                    match outcome{
                        Ok(reader::Reply::Viewport(reply))=>{if let Err(e)=r.accept_viewport(reply,preserve_active){r.error=Some(format!("{e:#}"));}},
                        Ok(_)=>r.error=Some("PDF 页面响应无效".into()),
                        Err(e)=>r.error=Some(format!("{e:#}")),
                    }
                    pending=r.requested_visible.take();
                    if r.sidebar_open&&r.sidebar_tab==reader::ReaderSidebar::Thumbnails{thumbs=Some(r.visible_page.saturating_sub(2).max(1));}
                    outline=r.sidebar_open&&r.sidebar_tab==reader::ReaderSidebar::Outline;
                }
                if let Some(p)=pending{let preserve=this.reader.as_ref().is_some_and(|r|r.selection.is_some()||r.drag_start.is_some())||!this.reader_comment_input.read(cx).value().trim().is_empty();let _=this.request_viewport_page(p,preserve,cx);}
                else if let Some(p)=thumbs{let _=this.request_reader_thumbnails(p,cx);}
                else if outline{let _=this.request_reader_outline(cx);}
                cx.notify();
            });
        }).detach();
        Ok(())
    }
    fn reader_viewport_scrolled(&mut self,range:std::ops::Range<usize>,cx:&mut Context<Self>){
        let Some(r)=self.reader.as_mut()else{return;};
        if r.pages==0||range.is_empty(){return;}
        let visible=(range.start as u32+1).min(r.pages);
        r.visible_page=visible;
        let active=r.page;r.page_bounds_map.retain(|p,_|p.abs_diff(visible)<=12||*p==active);
        let draft=r.selection.is_some()||r.drag_start.is_some()||r.region_loading||!self.reader_comment_input.read(cx).value().trim().is_empty();
        if !draft && !r.loading && r.image_for(visible).is_some(){r.show_cached(visible);}
        let missing=if !draft&&!r.text_ready.contains(&(visible,r.zoom_percent)){Some(visible)}else{range.take(8).map(|i|i as u32+1).find(|&p|p<=r.pages&&r.image_for(p).is_none())};
        if let Some(p)=missing{let _=self.request_viewport_page(p,draft||p!=visible,cx);}
        cx.notify();
    }
    pub(super) fn request_reader_thumbnails(&mut self,page:u32,cx:&mut Context<Self>)->Result<()>{
        if !self.pdf_reader_in_center(){return Ok(());}
        let r=self.reader.as_mut().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        if !r.sidebar_open||r.sidebar_tab!=reader::ReaderSidebar::Thumbnails{return Ok(());}
        if r.loading||r.thumb_loading{r.requested_thumb=Some(page);return Ok(());}
        let Some(identity)=r.viewport_source.clone()else{return Ok(());};
        let Some(start)=(page.max(1)..=page.saturating_add(5).min(r.pages)).find(|p|!r.thumb_cache.contains_key(p))else{return Ok(());};
        self.reader_serial=self.reader_serial.wrapping_add(1);let serial=self.reader_serial;r.thumb_request_serial=serial;
        let cancel=litshop_pdf::ViewportCancellation::default();
        let job=reader::Job::Viewport{source:r.source.clone(),inspected:Some(identity),page:start,width:150,geometry_needed:false,thumbnails:true,cancel:cancel.clone()};
        let receiver=self.reader_worker.as_ref().context(crate::i18n::text("reader-label.reader.worker-off"))?.submit(job)?;
        r.thumb_loading=true;r.thumb_cancel=Some(cancel);
        cx.spawn(async move|weak,cx|{let result=receiver.await;
            let _=weak.update(cx,|this,cx|{
                let mut pending=None;
                if let Some(r)=this.reader.as_mut().filter(|r|r.thumb_request_serial==serial){r.thumb_loading=false;r.thumb_cancel=None;pending=r.requested_thumb.take();
                    match result{Ok(Ok(reader::Reply::Viewport(reply)))=>{if let Err(e)=r.accept_viewport(reply,true){r.error=Some(format!("{e:#}"));}},Ok(Err(e))=>r.error=Some(format!("{e:#}")),_=>{}}
                }
                if let Some(p)=pending{let _=this.request_reader_thumbnails(p,cx);}
                let _=this.request_reader_outline(cx);cx.notify();
            });
        }).detach();Ok(())
    }
    /// Schedule one native outline read for the exact current PDF source.
    /// Deferred while page/thumbnail work is active; callbacks check both
    /// open-tab and per-request serial plus the complete exact source proof.
    pub(super) fn request_reader_outline(&mut self,cx:&mut Context<Self>)->Result<()>{
        if !self.pdf_reader_in_center(){return Ok(());}
        let r=self.reader.as_mut().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        if !r.sidebar_open||r.sidebar_tab!=reader::ReaderSidebar::Outline||r.outline.is_some()||r.outline_loading||r.loading||r.thumb_loading{return Ok(());}
        let Some(identity)=r.viewport_source.clone()else{return Ok(());};
        self.reader_serial=self.reader_serial.wrapping_add(1);
        let serial=self.reader_serial;let open_serial=r.open_serial;
        let cancel=litshop_pdf::ViewportCancellation::default();
        let job=reader::Job::Outline{source:r.source.clone(),inspected:identity.clone(),cancel:cancel.clone()};
        let receiver=match self.reader_worker.as_ref().context(crate::i18n::text("reader-label.reader.worker-off"))?.submit(job){
            Ok(v)=>v,Err(e)=>{r.outline_error=Some(format!("{e:#}"));return Ok(());}
        };
        r.outline_request_serial=serial;r.outline_loading=true;r.outline_cancel=Some(cancel);r.outline_error=None;
        cx.spawn(async move|weak,cx|{
            let result=receiver.await;
            let _=weak.update(cx,|this,cx|{
                if let Some(r)=this.reader.as_mut().filter(|r|r.open_serial==open_serial&&r.outline_request_serial==serial&&r.viewport_source.as_ref()==Some(&identity)&&r.source.sha256==identity.sha256&&r.source.bytes==identity.bytes){
                    r.outline_loading=false;r.outline_cancel=None;
                    match result{
                        Ok(Ok(reader::Reply::Outline(outline))) if outline.source==identity=>{
                            r.outline=Some(outline);r.outline_error=None;r.outline_collapsed.clear();r.outline_row_limit=100;
                        }
                        Ok(Err(e))=>r.outline_error=Some(format!("{e:#}")),
                        _=>r.outline_error=Some(crate::i18n::text("reader.outline.invalid-reply").into()),
                    }
                }
                cx.notify();
            });
        }).detach();Ok(())
    }
    /// PDF's existing navigation control switches the contents of the
    /// single outer left slot. The separate literature-pane control owns
    /// visibility, so thumbnails/outline/annotations are never a fourth pane.
    pub(super) fn toggle_reader_navigation(&mut self,cx:&mut Context<Self>){
        if self.pdf_reader_in_center(){
            let page=if let Some(r)=self.reader.as_mut(){
                r.sidebar_open=!r.sidebar_open;r.fit_pending=r.auto_fit;
                if !r.sidebar_open{r.cancel_outline();}
                r.visible_page
            }else{return;};
            self.desktop.split_drag=None;
            let _=self.request_reader_thumbnails(page,cx);let _=self.request_reader_outline(cx);
        }else{
            self.toggle_library_pane(cx);
        }
        cx.notify();
    }
    fn show_reader_sidebar_tab(&mut self,tab:reader::ReaderSidebar,cx:&mut Context<Self>){
        if let Some(r)=self.reader.as_mut(){
            if tab!=reader::ReaderSidebar::Outline{r.cancel_outline();}
            r.sidebar_tab=tab;
            let page=r.visible_page.saturating_sub(2).max(1);
            if tab==reader::ReaderSidebar::Thumbnails{let _=self.request_reader_thumbnails(page,cx);}
            if tab==reader::ReaderSidebar::Outline{let _=self.request_reader_outline(cx);}
        }
        cx.notify();
    }
    fn jump_reader_outline(&mut self,node:u32,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(!self.ocr_editing,"{}",crate::i18n::text("reader-label.reader.ocr-draft"));
        anyhow::ensure!(self.reader_comment_input.read(cx).value().trim().is_empty(),"{}",crate::i18n::text("reader-label.reader.save-annotation"));
        // Resolve the node against the exact current native outline; never
        // accept a raw page/URL supplied by an event. Freshly recheck source
        // bytes before jumping even if the destination raster is cached.
        let r=self.reader.as_mut().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        anyhow::ensure!(!r.loading&&!r.outline_loading,"{}",crate::i18n::text("reader-label.reader.render-pending"));
        let o=r.outline.as_ref().context(crate::i18n::text("reader.outline.invalid-reply"))?;
        anyhow::ensure!(r.viewport_source.as_ref()==Some(&o.source)&&r.source.sha256==o.source.sha256&&r.source.bytes==o.source.bytes,"{}",crate::i18n::text("reader.outline.invalid-reply"));
        let e=o.entries.get(node as usize).filter(|e|e.id==node).context(crate::i18n::text("reader.outline.invalid-reply"))?;
        let litshop_pdf::OutlineDestination::Local{page,point,rect,..}=&e.destination else{return Ok(());};
        anyhow::ensure!(*page>=1&&*page<=r.pages,"{}",crate::i18n::text("reader.outline.invalid-reply"));
        let page=*page;
        let fraction=point.map(|p|p[1]).or_else(||rect.map(|p|p[1])).filter(|y|y.is_finite()&&(0.0..=1.0).contains(y)).unwrap_or(0.);
        let identity=o.source.clone();
        self.reader_serial=self.reader_serial.wrapping_add(1);
        let serial=self.reader_serial;let open_serial=r.open_serial;let viewport_serial=r.viewport_request_serial;let visible_before=r.visible_page;
        let cancel=litshop_pdf::ViewportCancellation::default();
        let job=reader::Job::VerifyOutlineNavigation{source:r.source.clone(),inspected:identity.clone(),page,cancel:cancel.clone()};
        let receiver=self.reader_worker.as_ref().context(crate::i18n::text("reader-label.reader.worker-off"))?.submit(job)?;
        r.outline_request_serial=serial;r.outline_loading=true;r.outline_cancel=Some(cancel);r.outline_error=None;
        cx.spawn(async move|weak,cx|{
            let result=receiver.await;
            let _=weak.update(cx,|this,cx|{
                let mut verified=false;
                if let Some(r)=this.reader.as_mut().filter(|r|r.open_serial==open_serial&&r.outline_request_serial==serial&&r.viewport_source.as_ref()==Some(&identity)){
                    r.outline_loading=false;r.outline_cancel=None;
                    match result{
                        Ok(Ok(reader::Reply::OutlineNavigation(actual,ordinal))) if actual==identity&&ordinal==page=>verified=r.viewport_request_serial==viewport_serial&&r.visible_page==visible_before,
                        Ok(Err(e))=>{r.outline=None;r.outline_error=Some(format!("{e:#}"));},
                        _=>{r.outline=None;r.outline_error=Some(crate::i18n::text("reader.outline.invalid-reply").into());},
                    }
                }
                if verified{
                    // Recheck current draft and render guards after async read.
                    match this.request_page(page,cx){
                        Ok(())=>{if let Some(r)=this.reader.as_mut(){r.list.scroll_to(gpui::ListOffset{item_ix:(page-1) as usize,offset_in_item:px(fraction*r.page_size(page).1)});}},
                        Err(e)=>this.report(Err(e),""),
                    }
                }
                cx.notify();
            });
        }).detach();
        cx.notify();Ok(())
    }
    fn move_reader_view(&mut self,direction:crate::pdf_view_history::Direction,cx:&mut Context<Self>)->Result<()> {
        anyhow::ensure!(!self.ocr_editing && self.reader_comment_input.read(cx).value().trim().is_empty(),"{}",crate::i18n::text("reader-label.reader.save-annotation"));
        let r=self.reader.as_mut().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        anyhow::ensure!(!r.loading && !r.region_loading,"{}",crate::i18n::text("reader-label.reader.render-pending"));
        let Some(target)=r.view_history.target(direction) else{return Ok(());};
        let previous=r.view();
        r.clear_selection();r.fit_pending=false;r.auto_fit=target.fit;
        if r.zoom_percent!=target.zoom {r.zoom_percent=target.zoom;r.list.reset(r.pages as usize);}
        r.visible_page=target.page;
        r.list.scroll_to(gpui::ListOffset{item_ix:(target.page-1) as usize,
            offset_in_item:px(target.offset_millionths as f32/1_000_000.*r.page_size(target.page).1)});
        self.request_viewport_page(target.page,false,cx)?;
        if let Some(r)=self.reader.as_mut(){r.view_history.moved(direction,previous);}
        cx.notify();Ok(())
    }
    fn change_page(&mut self, delta: i32, cx: &mut Context<Self>) -> Result<()> {
        let current = self.reader.as_ref().context(crate::i18n::text("reader-label.reader.no-pdf"))?.visible_page;
        self.request_page(current.saturating_add_signed(delta).max(1), cx)
    }
    fn change_zoom(&mut self, delta: i32, cx: &mut Context<Self>) -> Result<()> {
        let r = self.reader.as_mut().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        if r.loading {
            return Err(anyhow!("{}",crate::i18n::text("reader-label.reader.render-wait")));
        }
        let previous=r.view();
        r.auto_fit=false;r.fit_pending=false;
        let before = r.zoom_percent;
        let page = r.visible_page;
        let previous_height=r.page_size(page).1;
        let old_offset=f32::from(r.list.logical_scroll_top().offset_in_item);
        r.zoom_percent = r.zoom_percent.saturating_add_signed(delta).clamp(35, 250);
        if r.zoom_percent == before {
            return Ok(());
        }
        r.list.reset(r.pages as usize);
        let new_height=r.page_size(page).1;
        let fraction=(old_offset/previous_height.max(1.)).clamp(0.,1.);
        r.list.scroll_to(gpui::ListOffset{item_ix:(page-1) as usize,offset_in_item:px(fraction*new_height)});
        if let Err(e) = self.request_viewport_page(page,false,cx) {
            if let Some(r) = self.reader.as_mut() {
                r.zoom_percent = before;
            }
            return Err(e);
        }
        if let Some(r)=self.reader.as_mut(){r.view_history.visit(previous);}
        Ok(())
    }
    pub(super) fn focus_reader_rect(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        let r = self.reader.as_mut().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        anyhow::ensure!(!r.loading, "{}",crate::i18n::text("reader-label.reader.wait-render"));
        anyhow::ensure!(
            self.reader_comment_input.read(cx).value().trim().is_empty(),
            "请先保存或清空阅读批注草稿"
        );
        if !r.select_region {
            r.clear_selection();
            r.select_region = true;
            r.markup_armed = true;
            r.annotation_kind="square".into();
        }
        if let Some(rect) = r.selection {
            self.reader_rect_input.update(cx, |s, cx| {
                s.set_value(reader::format_percent_rect(rect), window, cx)
            });
        }
        self.reader_rect_input
            .update(cx, |s, cx| s.focus(window, cx));
        cx.notify();
        Ok(())
    }
    pub(super) fn apply_reader_rect(&mut self, cx: &mut Context<Self>) -> Result<()> {
        anyhow::ensure!(
            !self.services.open && !self.rich_visible,
            "请返回 PDF 阅读器"
        );
        anyhow::ensure!(
            self.reader_comment_input.read(cx).value().trim().is_empty(),
            "请先保存或清空阅读批注草稿"
        );
        let rect = reader::parse_percent_rect(self.reader_rect_input.read(cx).value().as_ref())?;
        self.reader
            .as_mut()
            .context(crate::i18n::text("reader-label.reader.no-pdf"))?
            .set_region(rect)?;
        cx.notify();
        Ok(())
    }
    pub(super) fn adjust_reader_rect(
        &mut self,
        dx: f32,
        dy: f32,
        resize: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        anyhow::ensure!(
            self.reader_comment_input.read(cx).value().trim().is_empty(),
            "请先保存或清空阅读批注草稿"
        );
        let r = self.reader.as_mut().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        anyhow::ensure!(r.select_region, "{}",crate::i18n::text("reader-label.reader.switch-region"));
        let rect = reader::adjust_rect(r.selection.context(crate::i18n::text("reader-label.reader.select-region"))?, dx, dy, resize)?;
        r.set_region(rect)?;
        self.reader_rect_input.update(cx, |s, cx| {
            s.set_value(reader::format_percent_rect(rect), window, cx)
        });
        cx.notify();
        Ok(())
    }
    fn begin_region(&mut self, page:u32,position: Point<Pixels>, cx: &mut Context<Self>) {
        if !self.reader_comment_input.read(cx).value().trim().is_empty() {
            return;
        }
        let writer_busy=self.job.is_some();
        if let Some(r) = self.reader.as_mut().filter(|r| !r.loading && !r.region_loading
            && !r.markup_pending && (!r.markup_armed || (!r.markup_reopen_required && !writer_busy))) {
            // Color toolbar overlays the same paper surface. A click there must not
            // begin a new selection and discard the quotation before saving it.
            if page==r.page && !r.region_loading && r.drag_start.is_none() && (r.saved_markup.is_some() || !r.selected_text.trim().is_empty()){
                if let (Some(rect),Some(bounds))=(r.selection,r.page_bounds()){
                    let(w,h)=r.page_size(page);let x=(rect[0]*w).min((w-188.).max(0.));let y=(rect[3]*h+8.).min((h-64.).max(0.));
                    let local_x=f32::from(position.x-bounds.origin.x);let local_y=f32::from(position.y-bounds.origin.y);
                    if local_x>=x && local_x<=x+188. && local_y>=y && local_y<=y+72.{return;}
                }
            }
            if !r.show_cached(page){return;}
            if let Some(point) = r.page_position(position, true) {
                r.clear_selection();
                r.drag_start = Some(point);
                cx.notify();
            }
        }
    }
    fn drag_region(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        if let Some(r) = self.reader.as_mut() {
            if let (Some(start), Some(end)) = (r.drag_start, r.page_position(position, false)) {
                r.selection = reader::drag_rect(start, end).or_else(|| {
                    if r.select_region
                        || ((start[0] - end[0]).abs() + (start[1] - end[1]).abs()) < 0.002
                    {
                        return None;
                    }
                    let x0 = start[0].min(end[0]).min(0.998);
                    let y0 = start[1].min(end[1]).min(0.998);
                    Some([
                        x0,
                        y0,
                        start[0].max(end[0]).max(x0 + 0.002).min(1.),
                        start[1].max(end[1]).max(y0 + 0.002).min(1.),
                    ])
                });
                r.selection_rects = if r.select_region {
                    r.selection.into_iter().collect()
                } else {
                    vec![]
                };
                cx.notify();
            }
        }
    }
    fn end_region(&mut self, position: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.drag_region(position, cx);
        let Some(r) = self.reader.as_mut() else {
            return;
        };
        let Some(start) = r.drag_start.take() else {
            return;
        };
        let Some(end) = r.page_position(position, false) else {
            return;
        };
        let Some(rect) = r.selection else {
            cx.notify();
            return;
        };
        if r.select_region {
            if let Err(e) = r.set_region(rect) {
                self.report(Err(e), "");
            } else {
                self.reader_rect_input.update(cx, |s, cx| {
                    s.set_value(reader::format_percent_rect(rect), window, cx)
                });
                if self.reader.as_ref().is_some_and(|r|r.markup_armed) {
                    if let Err(error)=self.persist_reader_annotation("",cx){self.report(Err(error),"");}
                }else if self.reader.as_ref().is_some_and(|r|r.claim_region_mode){
                    if let Err(error)=self.extract_numeric_region_text(cx){self.report(Err(error),"");}
                }
            }
        } else if let Err(e) = self.extract_selection_text(rect, start, end, false, cx) {
            self.report(Err(e), "");
        }
        cx.notify();
    }
    fn extract_numeric_region_text(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let r = self.reader.as_ref().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        anyhow::ensure!(r.select_region, "{}",crate::i18n::text("reader-label.reader.select-region"));
        let rect = r.selection.context(crate::i18n::text("reader-label.reader.select-region"))?;
        self.extract_selection_text(rect, [rect[0], rect[1]], [rect[2], rect[3]], true, cx)
    }
    fn extract_selection_text(
        &mut self,
        rect: reader::Rect,
        start: [f32; 2],
        end: [f32; 2],
        region: bool,
        cx: &mut Context<Self>,
    ) -> Result<()> {
        // Only unsaved original regions create claim receipts. Ordinary text
        // and annotated-delta extraction retain their existing geometry.
        let claim_root=if region&&self.reader.as_ref().is_some_and(|r|r.select_region&&r.saved_markup.is_none()&&r.source.delta_id.is_none()){
            self.lib().ok().map(|lib|lib.root().to_path_buf())
        }else{None};
        let r = self.reader.as_mut().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        anyhow::ensure!(!r.loading && !r.region_loading, "请等待页面或文字提取完成");
        r.claim_region=None;
        let rect=if claim_root.is_some(){
            let rect=crate::reader_assistant_selection::quantized_pdf_claim_region(rect)
                .context("Original region is too small or invalid")?;
            r.selection=Some(rect);
            r.selection_rects=vec![rect];
            // No previously extracted quote is a receipt for this geometry.
            r.selected_text.clear();
            rect
        }else{rect};
        // Capture only the already displayed immutable manifest. Any I/O,
        // including opening/loading the current manifest, is on the reader
        // worker and cannot retarget this queued request to a newer revision.
        let claim=claim_root.as_ref().zip(self.item.as_ref()).and_then(|(root,item)|
            crate::reader_assistant_selection::PdfClaimRegionRequest::capture(r,root,item).ok());
        let dedicated_claim=r.claim_region_mode&&region;
        anyhow::ensure!(!dedicated_claim||claim.is_some(),"{}",crate::i18n::text("study.resident.claim-region-failed"));
        let source=r.source.clone();
        let open_serial=r.open_serial;
        let serial = r.serial;
        let token = r.selection_token;
        let selected_page = r.page;
        let automatic = !region && r.markup_armed;
        let job = reader::Job::Select {
            source:r.source.clone(),
            page: r.page,
            rect,
            start,
            end,
            region,
            claim,
            claim_required:dedicated_claim,
        };
        let result = self
            .reader_worker
            .as_ref()
            .context(crate::i18n::text("reader-label.reader.worker-off"))
            .and_then(|w| w.submit(job));
        match result {
            Ok(receiver) => {
                r.region_loading = true;
                cx.spawn(async move |weak, cx| {
                    let outcome = receiver
                        .await
                        .map_err(|_| anyhow!("PDF 文本选区任务已取消"))
                        .and_then(|r| r);
                    let _ = weak.update(cx, |this, cx| {
                        if let Some(r) = this
                            .reader
                            .as_mut()
                            .filter(|r| r.open_serial==open_serial&&r.source_matches(&source)
                                &&r.serial == serial && r.selection_token == token && r.page == selected_page)
                        {
                            r.region_loading = false;
                            match outcome {
                                Ok(reader::Reply::Region{anchor,claim}) => {
                                    if !region {
                                        r.selection = Some(anchor.rect);
                                        r.selection_rects = anchor.effective_rects().to_vec();
                                    }
                                    let observed_page=anchor.page;
                                    r.selected_text = anchor.quote.unwrap_or_default();
                                    r.claim_region=claim.and_then(|claim|claim.finish(r,observed_page));
                                    if dedicated_claim&&r.claim_region.is_none(){this.notifications.warn_from(crate::notify::Source::Research,crate::i18n::text("study.resident.claim-region-failed"),std::time::Instant::now());}
                                    if automatic && !r.selected_text.trim().is_empty() {
                                        if let Err(error)=this.persist_reader_annotation("",cx){this.report(Err(error),"");}
                                    }
                                }
                                Ok(_) => r.error = Some("选区返回了错误的响应类型".into()),
                                Err(e) => {
                                    if dedicated_claim{this.notifications.warn_from(crate::notify::Source::Research,crate::i18n::text("study.resident.claim-region-failed"),std::time::Instant::now());}
                                    if !region {
                                        r.selection = None;
                                        r.selection_rects.clear();
                                    }
                                    r.error = Some(crate::i18n::format_text("dynamic.reader.selection-text-error",&[("error",format!("{e:#}"))]));
                                }
                            }
                            cx.notify();
                        }
                    });
                })
                .detach();
            }
            Err(e) => {if dedicated_claim{self.notifications.warn_from(crate::notify::Source::Research,crate::i18n::text("study.resident.claim-region-failed"),std::time::Instant::now());}else{r.error=Some(format!("{e:#}"));}},
        }
        cx.notify();
        Ok(())
    }
    fn reader_annotation(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let comment = self.reader_comment_input.read(cx).value().to_string();
        self.persist_reader_annotation(&comment,cx)
    }
    fn persist_reader_annotation(&mut self, comment: &str, cx: &mut Context<Self>) -> Result<()> {
        let r = self.reader.as_ref().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        anyhow::ensure!(!r.claim_region_mode,"{}",crate::i18n::text("study.resident.claim-region"));
        if r.committed_comment_awaiting_reset(comment){return Ok(());}
        anyhow::ensure!(!r.markup_reopen_required,"{}",crate::i18n::text("reader.annotation.reopen-required"));
        anyhow::ensure!(!r.markup_pending&&self.job.is_none(),"{}",crate::i18n::text("reader.annotation.saving"));
        if r.region_loading || (r.loading && r.selection.is_none()) {
            return Err(anyhow!("请等待页面或文本选区完成"));
        }
        let text = r.selected_text.clone();
        let rect = r.selection;
        if rect.is_none() && comment.trim().is_empty() {
            return Err(anyhow!("请先拖动选区或输入批注内容"));
        }
        let source = r.source.clone();
        let page = if rect.is_some(){r.page}else{r.visible_page};
        anyhow::ensure!(page>0&&page<=r.pages,crate::i18n::text("reader.annotation.stale"));
        let kind = if rect.is_none() {
            "comment".to_owned()
        } else {
            r.annotation_kind.clone()
        };
        let rects = if matches!(kind.as_str(), "highlight" | "underline" | "strikeout") {
            r.selection_rects.clone()
        } else {
            rect.into_iter().collect::<Vec<_>>()
        };
        let color = format!("#{:06X}", r.annotation_color);
        let anchor = serde_json::json!({
            "source":"pdf-reader","coordinate_space":"normalized-visible-top-left-v1",
            "rect":rect,"rects":rects,"delta_id":source.delta_id,"quote":text
        });
        let saved = r.saved_markup.clone();
        let ticket=MarkupTicket{source:source.clone(),open_serial:r.open_serial,
            selection_token:r.selection_token,page,has_rect:rect.is_some(),comment:comment.to_owned()};
        let input=AnnotationInput {
            attachment_id:source.attachment_id.clone(),kind,text,comment:comment.to_owned(),
            page:Some(page-1),timestamp_ms:None,anchor,color:Some(color)
        };
        self.start_job(crate::i18n::text("reader.annotation.saving"),false,move|lib,_|{
            let result=lib.save_verified_reader_markup_receipt(&source.unit_id,saved.as_deref(),input,&source.path,
                |m|reader::current_annotation_source(&source,m));
            // Do not route an uncertain save through generic refresh/retry.
            // A receipt contains the exact authoritative manifest, even when
            // SQLite projection failed after publication.
            let changed=result.as_ref().is_ok_and(|receipt|receipt.changed);
            Ok(jobs::Outcome{skip_refresh:true,index_changed:changed,
                reader_markup:Some(MarkupCompletion{ticket,result}),..Default::default()})
        },cx)?;
        if let Some(r)=self.reader.as_mut(){r.markup_pending=true;}
        cx.notify();
        Ok(())
    }

    pub(super) fn finish_reader_markup(&mut self,completion:MarkupCompletion,cx:&mut Context<Self>){
        let MarkupCompletion{ticket,result}=completion;
        match result {
            Ok(receipt)=>{
                let warning=receipt.projection_warning.is_some();
                if receipt.changed{self.plaintext_index.invalidate();}
                if let Some(r)=self.reader.as_mut().filter(|r|ticket.same_reader(r)){
                    r.markup_pending=false;
                    r.markup_reopen_required=warning;
                    if ticket.same_gesture(r){
                        if ticket.has_rect{r.saved_markup=Some(receipt.annotation_id);}
                    }
                    // A changed draft is never cleared; a saved old-page draft
                    // is not offered for a second submission on this reader.
                    if !ticket.comment.is_empty(){r.markup_comment_reset=Some(ticket.comment);}
                }
                if self.selected.as_deref()==Some(ticket.source.unit_id.as_str())
                    &&self.item.as_ref().is_none_or(|m|m.id!=receipt.manifest.id||m.revision<=receipt.manifest.revision){
                    self.item=Some(receipt.manifest);
                }
                if warning {
                    self.notifications.warn_from(crate::notify::Source::Index,
                        crate::i18n::text("reader.annotation.saved-index-warning"),std::time::Instant::now());
                }else{
                    self.report(Ok(()),crate::i18n::text("status.independent-pdf-annotation-saved"));
                }
            }
            Err(error)=>{
                if let Some(r)=self.reader.as_mut().filter(|r|ticket.same_reader(r)){
                    r.markup_pending=false;
                    r.markup_reopen_required=true;
                }
                self.report(Err(error.context(crate::i18n::text("reader.annotation.reopen-required"))),"");
            }
        }
        cx.notify();
    }
    /// Review all saved sidecars for this exact displayed PDF, deliberately
    /// independent of the current search, page filter and temporary selection.
    fn review_clear_reader_annotations(&mut self,serial:u64,window:&mut Window,cx:&mut Context<Self>)->Result<()>{
        self.profiles.require_current()?;
        anyhow::ensure!(self.pdf_reader_in_center()&&self.job.is_none()&&!self.records.active()&&!self.ocr_editing
            &&self.reader_comment_input.read(cx).value().trim().is_empty(),crate::i18n::text("reader.annotation.clear-busy"));
        let r=self.reader.as_ref().filter(|r|r.open_serial==serial&&!r.markup_pending&&!r.markup_reopen_required&&!r.region_loading)
            .context(crate::i18n::text("reader.annotation.clear-busy"))?;
        let source=r.source.clone();
        anyhow::ensure!(self.selected.as_deref()==Some(source.unit_id.as_str()),crate::i18n::text("reader.annotation.clear-changed"));
        // Read the current authoritative manifest, not a float-roundtripped
        // paint snapshot. The exact set and revision travel to the sole writer.
        let item=self.lib()?.load(&source.unit_id)?;
        anyhow::ensure!(reader::current_annotation_source(&source,&item),crate::i18n::text("reader.annotation.clear-changed"));
        let reviewed_annotations=item.annotations.iter().filter(|a|reader::annotation_matches_source(&source,&item.id,a)).cloned().collect::<Vec<_>>();
        if reviewed_annotations.is_empty(){self.report(Ok(()),crate::i18n::text("reader.annotation.clear-empty"));return Ok(());}
        let count=reviewed_annotations.len();
        let request=litshop_core::ReaderAnnotationClearRequest{unit_id:source.unit_id.clone(),revision:item.revision,
            attachment_id:source.attachment_id.clone(),attachment_version:source.attachment_version,delta_id:source.delta_id.clone(),
            source_path:source.path.clone(),source_sha256:source.sha256.clone(),source_bytes:source.bytes,reviewed_annotations};
        let label=display_untrusted(&source.display_name,160);
        let message=crate::i18n::format_text("reader.annotation.clear-review",&[("count",count.to_string()),("source",label)]);
        let review=AnnotationClearReview{root:self.root.clone(),epoch:self.library_open_epoch.clone(),source,serial,request};
        // Use the application's native owner-bound GPUI modal. No optional
        // external desktop dialog executable is needed for confirmation.
        crate::owned_dialog::open(window,cx,crate::owned_dialog::DialogSpec::new(crate::i18n::text("reader.annotation.clear-saved"),460.,210.).min_size(420.,180.),
            move|owner,_,_|AnnotationClearDialog{owner,review:Some(review),message,error:None})?;
        Ok(())
    }
    fn commit_reader_annotation_clear(&mut self,review:AnnotationClearReview,cx:&mut Context<Self>)->Result<()>{
        self.profiles.require_current()?;
        let AnnotationClearReview{root,epoch,source,serial,request}=review;
        anyhow::ensure!(self.root==root&&Arc::ptr_eq(&self.library_open_epoch,&epoch)
            &&self.pdf_reader_in_center()&&self.job.is_none()&&!self.records.active()&&!self.ocr_editing
            &&self.selected.as_deref()==Some(source.unit_id.as_str())
            &&self.reader.as_ref().is_some_and(|r|r.open_serial==serial&&r.source_matches(&source)&&!r.markup_pending&&!r.markup_reopen_required&&!r.region_loading)
            &&self.reader_comment_input.read(cx).value().trim().is_empty(),crate::i18n::text("reader.annotation.clear-changed"));
        let item=self.lib()?.load(&source.unit_id)?;
        anyhow::ensure!(request.matches_source(&item)&&item.annotations.iter().filter(|a|reader::annotation_matches_source(&source,&item.id,a))
            .eq(request.reviewed_annotations.iter()),crate::i18n::text("reader.annotation.clear-changed"));
        self.start_job(crate::i18n::text("reader.annotation.clear-saved"),false,move|lib,_|{
            let result=lib.clear_verified_reader_annotations(&request);
            let changed=result.as_ref().is_ok_and(|receipt|!receipt.removed_ids.is_empty());
            Ok(jobs::Outcome{skip_refresh:true,index_changed:changed,
                reader_annotation_clear:Some(AnnotationClearCompletion{source,serial,result}),..Default::default()})
        },cx)?;
        if let Some(r)=self.reader.as_mut(){r.markup_pending=true;}
        cx.notify();Ok(())
    }
    pub(super) fn finish_reader_annotation_clear(&mut self,completion:AnnotationClearCompletion,cx:&mut Context<Self>){
        let AnnotationClearCompletion{source,serial,result}=completion;
        match result{
            Ok(receipt)=>{
                let warning=receipt.projection_warning.is_some();
                let count=receipt.removed_ids.len();
                if count>0{self.plaintext_index.invalidate();}
                if let Some(r)=self.reader.as_mut().filter(|r|r.open_serial==serial&&r.source_matches(&source)){
                    r.markup_pending=false;r.markup_reopen_required=warning;
                    r.retire_cleared_annotations(&receipt.removed_ids);
                }
                if self.selected.as_deref()==Some(source.unit_id.as_str())
                    &&self.item.as_ref().is_none_or(|m|m.id!=receipt.manifest.id||m.revision<=receipt.manifest.revision){
                    self.item=Some(receipt.manifest);
                }
                self.report(Ok(()),crate::i18n::format_text("reader.annotation.clear-result",&[("count",count.to_string())]));
                if warning{self.notifications.warn_from(crate::notify::Source::Index,
                    crate::i18n::text("reader.annotation.clear-index-warning"),std::time::Instant::now());}
            }
            Err(error)=>{
                if let Some(r)=self.reader.as_mut().filter(|r|r.open_serial==serial&&r.source_matches(&source)){
                    r.markup_pending=false;r.markup_reopen_required=true;
                }
                self.report(Err(error.context(crate::i18n::text("reader.annotation.reopen-required"))),"");
            }
        }
        cx.notify();
    }
    fn note_from_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Result<()> {
        let r = self.reader.as_ref().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        if r.selected_text.trim().is_empty() {
            return Err(anyhow!("{}",crate::i18n::text("reader-label.reader.no-selection-text")));
        }
        let source = r.source.clone();
        let reference = serde_json::json!({"item_id":source.unit_id,"attachment_id":source.attachment_id,
            "page":r.page,"rect":r.selection,"delta_id":source.delta_id});
        let prior = self.note_input.read(cx).value().to_string();
        let excerpt = format!(
            "{}\n\n> {}\n\n[来源：{} · 第 {} 页]\n\n```lit-source\n{}\n```",
            prior,
            r.selected_text.replace('\n', "\n> "),
            source.display_name,
            r.page,
            reference
        );
        self.note_input
            .update(cx, |s, cx| s.set_value(excerpt, window, cx));
        Ok(())
    }
    /// Save an explicitly selected PDF region as a new native note with an
    /// independent PNG resource and exact original-version source locator.
    /// The display is never written back to either original or saved PDF.
    fn note_from_region_image(&mut self, cx: &mut Context<Self>) -> Result<()> {
        let r = self.reader.as_ref().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        anyhow::ensure!(
            r.select_region && !r.loading && !r.region_loading,
            "{}",crate::i18n::text("reader-label.reader.region-select")
        );
        let rect = r.selection.context(crate::i18n::text("reader-label.reader.choose-screenshot"))?;
        let source = r.source.clone();
        let page = r.page;
        let width = r.render_width().clamp(600, 2400);
        self.start_job(crate::i18n::text("reader-label.reader.screenshot-job"),false,move|lib,control|{
            use litshop_pdf::notes::{BlockContent,NoteBlock,NoteDocument,SourceLink};
            let item=lib.load(&source.unit_id)?;
            anyhow::ensure!(!item.deleted,"文献已删除");
            let attachment=item.attachments.iter().find(|a|a.id==source.attachment_id && a.version==source.attachment_version).context("PDF 原始版本已变化；重新打开")?;
            let (path,expected_hash)=if let Some(id)=source.delta_id.as_ref(){
                let delta=item.deltas.iter().find(|d|&d.id==id && d.attachment_id==source.attachment_id && d.attachment_version==source.attachment_version).context("外部展示版本不再匹配原附件")?;
                (lib.verified_delta_path(&source.unit_id,id)?,delta.sha256.clone())
            }else{(lib.verified_attachment_path(&source.unit_id,&source.attachment_id)?,attachment.sha256.clone())};
            let runtime=env::var_os("LIT_PDFIUM_PATH").map(PathBuf::from);
            let pdf=litshop_pdf::PdfEngine::bind(runtime.as_deref())?;
            control.report(crate::i18n::text("reader-label.reader.screenshot-progress"));
            let capture=pdf.capture_region(&path,page,rect,width,true)?;
            anyhow::ensure!(capture.source_sha256==expected_hash,"截图源身份不匹配；未修改笔记或 PDF");
            let temp=tempfile::tempdir()?;
            let mut image=NoteBlock::paragraph("");
            let resource_id=image.id.to_string();
            let output=temp.path().join(format!("{resource_id}.png"));
            capture.image.write_png(&output)?;
            anyhow::ensure!(std::fs::metadata(&output)?.len()<=16*1024*1024,"截图大于 16 MiB，缩小选择区域后再试");
            let mut locator=SourceLink::new(source.unit_id.clone(),format!("{} · 第 {page} 页 · 图像区域",source.display_name));
            locator.attachment_id=Some(source.attachment_id.clone());
            locator.attachment_version=Some(source.attachment_version);
            locator.delta_id=source.delta_id.clone();
            locator.page=Some(page);
            locator.anchor=Some(capture.anchor);
            image.content=BlockContent::Image{resource_id:resource_id.clone(),alt:format!("{} · 第 {page} 页区域截图，{} × {} px",source.display_name,capture.image.width,capture.image.height),source:Some(locator)};
            let mut note=NoteDocument::new(format!("PDF 区域截图 · 第 {page} 页"));
            note.revision=1;
            note.blocks=vec![image,NoteBlock::paragraph(format!("独立区域截图；PDF SHA-256：{}；以页面宽 {} px 渲染，采样范围 [{},{},{},{}]，包含原文件自带批注，不包含工作台独立覆盖层。",expected_hash,capture.page_width,capture.pixel_rect[0],capture.pixel_rect[1],capture.pixel_rect[2],capture.pixel_rect[3]))];
            note.validate()?;
            let markdown=note.to_markdown()?;
            let value=serde_json::to_value(&note)?;
            let id=lib.add_structured_note(&source.unit_id,&value,&markdown,&[litshop_core::NoteResourceInput{resource_id,path:output}])?;
            Ok(jobs::Outcome::message(crate::i18n::format_text("dynamic.reader.region-note-saved",&[("id",format!("{id}"))])))
        },cx)
    }
    fn pdf_search(&mut self, query: String, cx: &mut Context<Self>) -> Result<()> {
        let r = self.reader.as_mut().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        if r.search_loading || r.loading {
            return Err(anyhow!("{}",crate::i18n::text("reader-label.reader.worker-busy")));
        }
        if query.trim().is_empty() {
            r.search_hits.clear();
            return Ok(());
        }
        let source = r.source.clone();
        let serial = r.open_serial;
        let job = reader::Job::Search {
            source:source.clone(),
            query,
        };
        let receiver = self
            .reader_worker
            .as_ref()
            .context(crate::i18n::text("reader-label.reader.worker-off"))?
            .submit(job)?;
        r.search_loading = true;
        cx.spawn(async move |weak, cx| {
            let outcome = receiver
                .await
                .map_err(|_| anyhow!("PDF 搜索任务已取消"))
                .and_then(|r| r);
            let _ = weak.update(cx, |this, cx| {
                if let Some(r) = this.reader.as_mut().filter(|r|r.open_serial==serial&&r.source_matches(&source)) {
                    r.search_loading = false;
                    match outcome {
                        Ok(reader::Reply::Search(hits)) => r.search_hits = hits,
                        Ok(_) => r.error = Some("阅读后台返回了非搜索结果".into()),
                        Err(e) => r.error = Some(format!("{e:#}")),
                    }
                    if r.serial == serial {
                        cx.notify();
                    } else {
                        cx.notify();
                    }
                }
            });
        })
        .detach();
        Ok(())
    }
    pub(super) fn begin_annotated_export(&mut self,output:PathBuf,annotations:Vec<litshop_pdf::ExportAnnotation>,omitted:usize,readonly_view:bool,cx:&mut Context<Self>)->Result<()>{
        let r=self.reader.as_mut().context(crate::i18n::text("reader-label.reader.no-pdf"))?;
        anyhow::ensure!(!r.loading&&!r.exporting,"{}",crate::i18n::text("pdf.external.busy"));
        let output=crate::pdf_external_ui::export_target(&self.root,output,readonly_view)?;
        if annotations.is_empty(){
            return Err(anyhow!("{}",crate::i18n::format_text("dynamic.reader.no-exportable-annotations",&[("omitted",omitted.to_string())])));
        }
        let path = r.source.clone();
        let open_serial=r.open_serial;
        let export_root=self.root.clone();
        let receiver = self
            .reader_worker
            .as_ref()
            .context(crate::i18n::text("reader-label.reader.worker-off"))?
            .submit(reader::Job::Export {
                source:path.clone(),
                library_root:export_root.clone(),
                readonly_view,
                output,
                annotations,
            })?;
        r.exporting = true;
        cx.spawn(async move |weak, cx| {
            let result = receiver
                .await
                .map_err(|_| anyhow!("导出任务已中断"))
                .and_then(|r| r);
            let _ = weak.update(cx, |this, cx| {
                let still_current=this.root==export_root&&this.reader.as_ref().is_some_and(|r|r.open_serial==open_serial&&r.source_matches(&path));
                if let Some(r) = this.reader.as_mut().filter(|r|r.open_serial==open_serial&&r.source_matches(&path)){r.exporting=false;}
                match result{
                    Ok(reader::Reply::Exported(report))=>{
                        if readonly_view&&still_current{
                            // This path is the verified independent, read-only output.
                            cx.open_with_system(&report.output);
                        }
                        this.report(Ok(()),if omitted==0{crate::i18n::format_text("dynamic.reader.annotated-pdf-exported",&[("count",report.annotations_written.to_string()),("path",crate::path_display::visible_path(&report.output))])}
                            else{crate::i18n::format_text("dynamic.reader.annotated-pdf-partial",&[("count",report.annotations_written.to_string()),("omitted",omitted.to_string()),("path",crate::path_display::visible_path(&report.output))])});
                    }
                    Ok(_) => this.report(Err(anyhow!("PDF 后台返回非导出结果")), ""),
                    Err(e) => this.report(Err(e), ""),
                }
                cx.notify();
            });
        })
        .detach();
        Ok(())
    }

    fn render_continuous_page(&mut self,ix:usize,cx:&mut Context<Self>)->AnyElement{
        use crate::design_system as ds;
        let page=ix as u32+1;
        // Capture exact selection/owner before borrowing page layout mutably.
        // A retained action still has to consume its current native receipt.
        let reading_actions=self.reader.as_ref().filter(|r|r.page==page&&!r.claim_region_mode)
            .and_then(crate::reader_assistant_selection::pdf_selection).map(|selection|
                crate::reader_assistant_ui::reader_selection_actions().into_iter().filter_map(|(purpose,id,icon,label)|{
                    let handoff=crate::native_reader_translation_bridge::NativeReaderAssistantHandoff::capture(self,&selection,purpose)?;
                    Some((id,icon,label,handoff))
                }).collect::<Vec<_>>()).unwrap_or_default();
        let Some(r)=self.reader.as_mut()else{return div().into_any_element();};
        let available=crate::reader_assistant_selection::pdf_claim_identity(r).is_some_and(|(id,revision)|self.embedded_agent.as_ref().is_some_and(|a|a.read(cx).resident_claim_selection_available(id,Some(revision))));
        let (w,h)=r.page_size(page);
        let bounds=r.page_bounds_map.entry(page).or_insert_with(||std::rc::Rc::new(std::cell::Cell::new(None))).clone();
        let image=r.image_for(page).cloned();
        let mut paper=div().id(("pdf-paper",page as usize)).relative().w(px(w)).h(px(h)).flex_shrink_0().bg(gpui::rgb(crate::native_palette::PAPER)).shadow_sm();
        if let Some(image)=image{
            paper=paper.child(img(image.image).w(px(w)).h(px(h)));
            let source=&r.source;
            let ann=self.item.as_ref().into_iter().flat_map(|m|m.annotations.iter().filter(move|a|
                reader::annotation_matches_source(source,&m.id,a)&&a.page==Some(page-1)));
            let overlay=|rect:reader::Rect,color:u32,kind:&str|{
                let mut x=div().absolute().left(px(rect[0]*w)).top(px(rect[1]*h)).w(px((rect[2]-rect[0])*w)).h(px((rect[3]-rect[1])*h));
                if kind=="underline"{x=x.border_b_2().border_color(rgba(color|0xff));}
                else if kind=="strikeout"{x=x.child(div().absolute().top(px((rect[3]-rect[1])*h/2.)).h(px(2.)).w_full().bg(rgba(color|0xff)));}
                else if matches!(kind,"square"|"region"){x=x.border_2().border_color(rgba(color|0xff));}
                else{x=x.bg(rgba(color));}
                x
            };
            paper=paper.children(ann.flat_map(|a|{let color=reviewed_external_rgba(&a.anchor).map(u32::from_be_bytes)
                .or_else(||reader::annotation_color(a).map(|c|(c<<8)|0x60)).unwrap_or(0xF6CB3860);
                reader::rects_from_anchor(&a.anchor).into_iter().map(move|rect|(rect,color,a.kind.as_str()))}).map(|(rect,color,kind)|overlay(rect,color,kind)))
                .children(r.search_hits.iter().filter(|a|a.page==page).flat_map(|a|a.rects.iter().copied()).filter(|rect|reader::valid_rect(*rect)).map(|rect|overlay(rect,0x26B6BD60,"highlight")))
                .children((r.page==page && r.saved_markup.is_none()).then(||if r.selection_rects.is_empty(){r.selection.into_iter().collect::<Vec<_>>()}else{r.selection_rects.clone()}).into_iter().flatten().map(|rect|if r.markup_armed{overlay(rect,(r.annotation_color<<8)|0x60,&r.annotation_kind)}else{overlay(rect,0x4488FF70,"highlight")}))
                .child(div().id(("pdf-hit",page as usize)).cursor(if r.select_region{gpui::CursorStyle::Crosshair}else{gpui::CursorStyle::IBeam}).absolute().top(px(0.)).left(px(0.)).w(px(w)).h(px(h)).block_mouse_except_scroll()
                    .child(canvas(move|b,_,_|bounds.set(Some(b)),|_,_,_,_|{}).absolute().top(px(0.)).left(px(0.)).w(px(w)).h(px(h)))
                    .on_mouse_down(MouseButton::Left,cx.listener(move|this,event:&gpui::MouseDownEvent,_,cx|this.begin_region(page,event.position,cx)))
                    .on_mouse_move(cx.listener(|this,event:&gpui::MouseMoveEvent,_,cx|this.drag_region(event.position,cx)))
                    .on_mouse_up(MouseButton::Left,cx.listener(|this,event:&gpui::MouseUpEvent,window,cx|this.end_region(event.position,window,cx)))
                    .on_mouse_up_out(MouseButton::Left,cx.listener(|this,event:&gpui::MouseUpEvent,window,cx|this.end_region(event.position,window,cx))));
            // The palette remains attached after commit; swatches never append a second annotation.
            if r.page==page && !r.region_loading && r.drag_start.is_none() && !r.markup_pending {
                if let Some(rect)=r.selection.filter(|_|r.saved_markup.is_some() || !r.selected_text.trim().is_empty()){
                    let show_reading=!reading_actions.is_empty();
                    let palette_height=64.+(if show_reading{32.}else{0.})+(if r.claim_region_mode||available{32.}else{0.});
                    let x=(rect[0]*w).min((w-188.).max(0.));let y=(rect[3]*h+8.).min((h-palette_height).max(0.));
                    let palette_source=(r.open_serial,r.selection_token,page);
                    paper=paper.child(div().id(("selection-palette",page as usize)).block_mouse_except_scroll().absolute().left(px(x)).top(px(y)).w(px(188.)).bg(rgb(0xffffff)).border_1().border_color(rgb(0xBBBBBB)).rounded_md().shadow_md().p_1().flex().flex_col().gap_1()
                        .children((!r.claim_region_mode&&!r.markup_reopen_required).then(||div().flex().gap_1().items_center().justify_center().children(reader::ANNOTATION_COLORS.into_iter().enumerate().map(|(i,(color,label))|annotation_swatch(("palette",i),color,label,r.annotation_color==color).on_click(cx.listener(move|this,_,_,cx|{
                            let Some(r)=this.reader.as_mut().filter(|r|(r.open_serial,r.selection_token,r.page)==palette_source)else{return;};
                            let old=r.annotation_color;
                            r.annotation_color=color;
                            let res=this.persist_reader_annotation("",cx);
                            if res.is_err(){if let Some(r)=this.reader.as_mut(){r.annotation_color=old;}}
                            if let Err(error)=res{this.report(Err(error),"");}cx.notify();
                        }))))))
                        .children((!r.claim_region_mode).then(||div().flex().gap_1().items_center().justify_center()
                            .children(reader::AnnotationStyle::TEXT.into_iter().filter(|_|r.saved_markup.is_none()).enumerate().map(|(i,style)|ds::action(("palette-style",i),style.icon(),crate::i18n::action(style.label()),false).bg(rgb(if r.annotation_kind==style.kind(){ds::SELECTED}else{ds::APP_BG})).on_click(cx.listener(move|this,_,_,cx|{if let Some(r)=this.reader.as_mut(){r.annotation_kind=style.kind().into();}cx.notify();}))))
                            .children((!r.selected_text.is_empty()).then(||ds::action("palette-excerpt","quote",crate::i18n::action("palette-excerpt"),false).on_click(cx.listener(|this,_,window,cx|{let res=this.note_from_selection(window,cx);this.report(res,crate::i18n::text("status.excerpt-and-source-added-to-note-draft"));cx.notify();}))))
                        ))
                        .children(show_reading.then(||div().flex().gap_1().items_center().justify_center()
                            .children(reading_actions.into_iter().map(|(id,icon,label,handoff)|
                                ds::action(id,icon,crate::i18n::action(label),false).on_click(cx.listener(move|this,_,window,cx|{
                                    if let Err(e)=handoff.open(this,window,cx){this.report(Err(e),"");}
                                    cx.notify();
                                }))
                            ))))
                        .children((r.claim_region_mode||available).then(||ds::action("reader-resident-claim-send","agent-verifier",crate::i18n::action(if available{"study.resident.claim-send"}else{"study.resident.claim-no-verifier"}),available)
                            .when(!available,|d|d.opacity(0.4)).when(available,|d|d.on_click(cx.listener(move|this,_,window,cx|{
                                let result:anyhow::Result<()>=(||{let r=this.reader.as_ref().filter(|r|(r.open_serial,r.selection_token,r.page)==palette_source).context(crate::i18n::text("study.resident.claim-region-failed"))?;
                                    let seed=crate::reader_assistant_selection::pdf_claim_seed(r,&this.root)?;
                                    let agent=this.embedded_agent.clone().context(crate::i18n::text("study.resident.claim-no-verifier"))?;let origin=cx.weak_entity();
                                    agent.update(cx,|a,acx|a.open_resident_claim_from_selection(seed.source,seed.quote,origin,window,acx))?;Ok(())})();
                                if result.is_err(){if let Some(r)=this.reader.as_mut(){r.claim_region=None;}this.report(Err(anyhow!("{}",crate::i18n::text("study.resident.claim-region-failed"))),"");}cx.notify();
                            }))))));
                }
            }
        }else{paper=paper.child(div().size_full().flex().items_center().justify_center().text_sm().text_color(gpui::rgb(0x707070)).child(format!("{page}")));}
        div().w_full().h(px(h+16.)).flex().justify_center().items_start().pt(px(8.)).child(paper).into_any_element()
    }
    fn render_thumbnail(&mut self,ix:usize,cx:&mut Context<Self>)->AnyElement{
        let page=ix as u32+1;let Some(r)=self.reader.as_ref()else{return div().into_any_element();};
        let active=r.visible_page==page;
        let im=r.thumb_cache.get(&page).cloned();
        let ratio=im.as_ref().map(|i|i.height as f32/i.width as f32).or_else(||r.geometry.get(&page).map(|g|g.height_points/g.width_points)).unwrap_or(1.414).clamp(0.2,5.);
        div().w_full().flex().flex_col().items_center().py_2().gap_1().child(div().id(("pdf-thumb",page as usize)).w(px(124.)).h(px((120.*ratio).min(300.)+4.)).rounded_sm().border_2().border_color(rgb(if active{0x8AB4F8}else{0xF0F0F0})).bg(gpui::rgb(crate::native_palette::PAPER)).cursor_pointer()
            .children(im.map(|im|img(im.image).w(px(120.)).h(px((120.*ratio).min(300.)))))
            .on_click(cx.listener(move|this,_,_,cx|{let res=this.request_page(page,cx);if let Err(e)=res{this.report(Err(e),"");}cx.notify();})))
            .child(div().text_xs().child(page.to_string())).into_any_element()
    }
    fn render_reader_outline(&self,cx:&mut Context<Self>)->AnyElement{
        let Some(r)=self.reader.as_ref()else{return div().into_any_element();};
        let mut body=div().id("reader-outline-list").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_1().px_1();
        if r.outline_loading{return body.child(muted(crate::i18n::text("reader.outline.loading"))).into_any_element();}
        if let Some(error)=r.outline_error.as_ref(){
            return body.child(muted(crate::i18n::text("reader.outline.failed")))
                .child(muted(display_untrusted(error,240)))
                .child(button("pdf-outline-retry",crate::i18n::action("pdf-outline-retry")).on_click(cx.listener(|this,_,_,cx|{let result=this.request_reader_outline(cx);this.report(result,"");cx.notify();}))).into_any_element();
        }
        let Some(outline)=r.outline.as_ref()else{return body.child(muted(crate::i18n::text("reader.outline.pending"))).into_any_element();};
        if !outline.complete{body=body.child(muted(crate::i18n::text("reader.outline.incomplete")));}
        if outline.entries.is_empty(){return body.child(muted(crate::i18n::text("reader.outline.empty"))).into_any_element();}
        let rows=r.visible_outline_entries();let count=rows.len();
        body=body.children(rows.into_iter().take(r.outline_row_limit).map(|(i,has_child)|{
            let e=&outline.entries[i];let id=e.id;
            let collapsed=r.outline_collapsed.contains(&id);
            let title=e.title.as_deref().map(|s|display_untrusted(s,256)).unwrap_or_else(||crate::i18n::text(if e.title_omitted{"reader.outline.title-omitted"}else{"reader.outline.untitled"}).into());
            let local=match &e.destination{litshop_pdf::OutlineDestination::Local{page,..}=>Some(*page),_=>None};
            let heading=matches!(&e.destination,litshop_pdf::OutlineDestination::Inert{reason:litshop_pdf::OutlineInertReason::NoDestination});
            let caret=if collapsed{"▸"}else{"▾"};
            let mut row=div().flex().items_center().gap_1().pl(px(4.+(e.depth.min(7) as f32)*10.)).pr_1().h(px(25.))
                .children(has_child.then(||div().id(("reader-outline-toggle",id as usize)).w(px(16.)).flex_shrink_0().cursor_pointer().child(caret).on_click(cx.listener(move|this,_,_,cx|{
                    if let Some(r)=this.reader.as_mut(){if !r.outline_collapsed.remove(&id){r.outline_collapsed.insert(id);}}cx.notify();
                }))))
                .children((!has_child).then(||div().w(px(16.)).flex_shrink_0()));
            if let Some(page)=local{
                let tip=title.clone();
                row=row.child(div().id(("reader-outline-jump",id as usize)).flex_1().min_w_0().flex().items_center().gap_1().cursor_pointer().text_xs()
                    .text_color(rgb(if r.visible_page==page{ACCENT}else{0x202124}))
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .child(div().flex_shrink_0().text_color(rgb(MUTED)).child(page.to_string()))
                    .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx))
                    .on_click(cx.listener(move|this,_,_,cx|{let result=this.jump_reader_outline(id,cx);this.report(result,"");cx.notify();})));
            }else{
                let tip=format!("{}\n{}",title,crate::i18n::text("reader.outline.inert"));
                row=row.child(div().id(("reader-outline-inert",id as usize)).flex_1().min_w_0().flex().items_center().gap_1().text_xs().text_color(rgb(MUTED))
                    .child(div().flex_1().min_w_0().truncate().child(title))
                    .children((!heading).then(||div().flex_shrink_0().child(crate::i18n::compact("reader.outline.inert"))))
                    .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(tip.clone()).build(window,cx)));
            }
            row
        }));
        body.children((count>r.outline_row_limit).then(||button("pdf-outline-more",crate::i18n::action("pdf-outline-more")).on_click(cx.listener(|this,_,_,cx|{if let Some(r)=this.reader.as_mut(){r.outline_row_limit=r.outline_row_limit.saturating_add(100).min(litshop_pdf::outline::OUTLINE_MAX_NODES as usize);}cx.notify();})))).into_any_element()
    }
    fn step_annotated_page(&mut self, serial: u64, forward: bool, cx: &mut Context<Self>) -> Result<()> {
        let target = self.reader.as_ref().filter(|r| r.open_serial == serial && !r.sidebar_ann_page_only)
            .and_then(|r| self.item.as_ref().map(|m| {
                let query = self.reader_annotation_search_input.read(cx).value();
                let rows = reader::sidebar_annotations(&r.source, &m.id, &m.annotations, query.as_ref(), None, r.sidebar_ann_filter);
                let (previous, next) = reader::sidebar_neighbor_pages(&rows, r.pages, r.visible_page);
                if forward { next } else { previous }
            })).flatten();
        if let Some(page) = target { self.request_page(page, cx)?; }
        Ok(())
    }
    fn jump_reader_annotation(&mut self, serial: u64, id: &str, cx: &mut Context<Self>) -> Result<()> {
        let target = self.reader.as_ref().filter(|r| r.open_serial == serial).and_then(|r| {
            let m = self.item.as_ref()?;
            let query = self.reader_annotation_search_input.read(cx).value();
            let rows = reader::sidebar_annotations(&r.source, &m.id, &m.annotations, query.as_ref(),
                r.sidebar_ann_page_only.then_some(r.visible_page), r.sidebar_ann_filter);
            let a = rows.into_iter().find(|a| a.id == id)?;
            Some((reader::sidebar_page(a, r.pages)?, reader::sidebar_anchor_fraction(a)))
        });
        if let Some((page, fraction)) = target {
            self.request_page(page, cx)?;
            if let Some(r) = self.reader.as_mut().filter(|r| r.open_serial == serial) {
                r.list.scroll_to(gpui::ListOffset { item_ix: (page - 1) as usize, offset_in_item: px(fraction * r.page_size(page).1) });
            }
        }
        Ok(())
    }
    pub(super) fn render_reader_sidebar(&self,width:f32,cx:&mut Context<Self>)->gpui::Stateful<Div>{
        use crate::design_system as ds;
        use crate::desktop_ui::{inner_width,measured_width,measured_input_row};
        let Some(r)=self.reader.as_ref()else{return div().id("pdf-page-navigation-empty");};
        // The actual inner page-navigation width is independent of the
        // outer library pane. Reserve only its real 1px border and padding.
        let body_width=inner_width(width,1.);
        let inner=inner_width(body_width,8.);
        let search=measured_input_row(inner,1);
        let mut panel=measured_width(div().id("pdf-page-navigation"),width).h_full().min_h_0().flex_shrink_0().overflow_hidden().border_r_1().border_color(rgb(BORDER)).bg(rgb(ds::SIDEBAR)).flex().flex_col()
            .child(div().flex().items_center().gap_1().h(px(40.)).px_1()
                .child(ds::action("pdf-thumbs","grid",crate::i18n::action("pdf-thumbs"),false).bg(rgb(if r.sidebar_tab==reader::ReaderSidebar::Thumbnails{ds::SELECTED}else{ds::SIDEBAR})).on_click(cx.listener(|this,_,_,cx|this.show_reader_sidebar_tab(reader::ReaderSidebar::Thumbnails,cx))))
                .child(ds::action("pdf-annotations","note",crate::i18n::action("pdf-annotations"),false).bg(rgb(if r.sidebar_tab==reader::ReaderSidebar::Annotations{ds::SELECTED}else{ds::SIDEBAR})).on_click(cx.listener(|this,_,_,cx|this.show_reader_sidebar_tab(reader::ReaderSidebar::Annotations,cx))))
                .child(ds::action("pdf-outline","bookmark",crate::i18n::action("pdf-outline"),false).bg(rgb(if r.sidebar_tab==reader::ReaderSidebar::Outline{ds::SELECTED}else{ds::SIDEBAR})).on_click(cx.listener(|this,_,_,cx|this.show_reader_sidebar_tab(reader::ReaderSidebar::Outline,cx)))));
        if r.sidebar_tab==reader::ReaderSidebar::Thumbnails{
            panel=panel.child(gpui::list(r.thumbnail_list.clone(),cx.processor(|this:&mut Workbench,i,_,cx|this.render_thumbnail(i,cx))).flex_1().min_h_0());
        }else if r.sidebar_tab==reader::ReaderSidebar::Outline{
            panel=panel.child(self.render_reader_outline(cx));
        }else{
            let query=self.reader_annotation_search_input.read(cx).value();
            let page=r.sidebar_ann_page_only.then_some(r.visible_page);
            let annotations=self.item.as_ref().map(|m|reader::sidebar_annotations(&r.source,&m.id,&m.annotations,query.as_ref(),page,r.sidebar_ann_filter)).unwrap_or_default();
            let count=annotations.len();
            let saved_total=self.item.as_ref().map_or(0,|m|m.annotations.iter().filter(|a|reader::annotation_matches_source(&r.source,&m.id,a)).count());
            let (previous, next) = reader::sidebar_neighbor_pages(&annotations, r.pages, r.visible_page);
            let can_step = !r.sidebar_ann_page_only && !r.loading && !self.ocr_editing
                && self.reader_comment_input.read(cx).value().trim().is_empty();
            let serial = r.open_serial;
            panel=panel.child(measured_width(div(),body_width).flex_shrink_0().flex().items_center().gap(px(search.gap)).px(px(4.))
                .child(measured_width(div(),search.field).flex_shrink_0().child(measured_width(Input::new(&self.reader_annotation_search_input).appearance(true),search.field)))
                .child(measured_width(ds::action("reader-ann-clear","close",crate::i18n::action("reader-ann-clear"),false).px_0(),search.control).flex_shrink_0().overflow_hidden().on_click(cx.listener(|this,_,window,cx|{
                    this.reader_annotation_search_input.update(cx,|s,cx|s.set_value("",window,cx));cx.notify();
                }))))
                .child(measured_width(div(),body_width).flex_shrink_0().px(px(4.)).child(measured_width(ds::dialog_button("reader-clear-saved-annotations",crate::i18n::action("reader.annotation.clear-saved")).px_1(),inner)
                    .flex_shrink_0().justify_center().overflow_hidden().when(saved_total==0||r.markup_pending||r.markup_reopen_required||self.job.is_some(),|d|d.opacity(0.45))
                     .when(saved_total>0&&!r.markup_pending&&!r.markup_reopen_required&&self.job.is_none(),|d|d.on_click(cx.listener(move|this,_,window,cx|{
                        if let Err(e)=this.review_clear_reader_annotations(serial,window,cx){this.report(Err(e),"");}cx.notify();
                    })))))
                .child(div().flex().items_center().gap_1().px_1()
                    .child(ds::action("reader-ann-page-only","filter",crate::i18n::action("reader-ann-page-only"),false)
                        .bg(rgb(if r.sidebar_ann_page_only{ds::SELECTED}else{ds::SIDEBAR}))
                        .on_click(cx.listener(|this,_,_,cx|{if let Some(r)=this.reader.as_mut(){r.sidebar_ann_page_only=!r.sidebar_ann_page_only;r.sidebar_ann_limit=100;}cx.notify();})))
                    .child(div().flex_1().text_xs().text_color(rgb(MUTED)).child(count.to_string()))
                    .child(if can_step && previous.is_some() {
                        ds::chat_action("reader-ann-previous-page","chevron-left",crate::i18n::action("reader-ann-previous-page"),true)
                            .on_click(cx.listener(move|this,_,_,cx|{let result=this.step_annotated_page(serial,false,cx);this.report(result,"");cx.notify();}))
                    } else {
                        ds::chat_action("reader-ann-previous-page","chevron-left",crate::i18n::action("reader-ann-previous-page"),false)
                    })
                    .child(if can_step && next.is_some() {
                        ds::chat_action("reader-ann-next-page","chevron-right",crate::i18n::action("reader-ann-next-page"),true)
                            .on_click(cx.listener(move|this,_,_,cx|{let result=this.step_annotated_page(serial,true,cx);this.report(result,"");cx.notify();}))
                    } else {
                        ds::chat_action("reader-ann-next-page","chevron-right",crate::i18n::action("reader-ann-next-page"),false)
                    }));
            panel=panel.child(div().w_full().min_w_0().flex().flex_wrap().gap_1().items_center().px_1()
                .children(reader::AnnotationStyle::FILTERS.into_iter().enumerate().map(|(i,style)|ds::action(("ann-style",i),style.icon(),crate::i18n::action(style.label()),false)
                    .bg(rgb(if r.sidebar_ann_filter.style==Some(style){ds::SELECTED}else{ds::SIDEBAR}))
                    .on_click(cx.listener(move|this,_,_,cx|{if let Some(r)=this.reader.as_mut(){r.sidebar_ann_filter.style=if r.sidebar_ann_filter.style==Some(style){None}else{Some(style)};r.sidebar_ann_limit=100;}cx.notify();}))))
                .child(div().flex_1())
                .children((r.sidebar_ann_filter!=Default::default()).then(||ds::action("ann-filter-reset","close",crate::i18n::action("reader.annotation.reset"),false)
                    .on_click(cx.listener(|this,_,_,cx|{if let Some(r)=this.reader.as_mut(){r.sidebar_ann_filter=Default::default();r.sidebar_ann_limit=100;}cx.notify();})))))
                .child(div().w_full().min_w_0().flex().flex_wrap().gap_1().items_center().px_2().pb_1()
                    .children(reader::ANNOTATION_COLORS.into_iter().enumerate().map(|(i,(color,label))|annotation_swatch(("ann-filter-color",i),color,label,r.sidebar_ann_filter.color==Some(color)).on_click(cx.listener(move|this,_,_,cx|{
                        if let Some(r)=this.reader.as_mut(){r.sidebar_ann_filter.color=if r.sidebar_ann_filter.color==Some(color){None}else{Some(color)};r.sidebar_ann_limit=100;}cx.notify();
                    })))));
            if !r.sidebar_ann_selected.is_empty(){
                panel=panel.child(div().flex().items_center().gap_1().px_1().py_1()
                    .child(div().flex_1().text_xs().text_color(rgb(ds::MUTED)).child(format!("{} {}",crate::i18n::compact("reader.annotation-note.selected"),r.sidebar_ann_selected.len())))
                    .child(ds::action("annotation-note-clear","close",crate::i18n::action("reader.annotation-note.clear"),false).on_click(cx.listener(|this,_,_,cx|{
                        if let Some(r)=this.reader.as_mut(){r.sidebar_ann_selected.clear();}cx.notify();
                    })))
                    .child(ds::action("annotation-note-create","note",crate::i18n::action("reader.annotation-note.title"),false).on_click(cx.listener(|this,_,window,cx|{
                        let result=this.open_annotation_note(window,cx);this.report(result,"");cx.notify();
                    }))));
            }
            panel=panel.child(div().id("reader-side-annotations").flex_1().min_h_0().overflow_y_scroll().flex().flex_col().gap_1().px_1()
                .children((count==0).then(||muted(crate::i18n::text(if query.trim().is_empty()&&page.is_none()&&r.sidebar_ann_filter==Default::default(){"reader.empty-annotations"}else{"reader.no-results"}))))
                .children(annotations.into_iter().take(r.sidebar_ann_limit).enumerate().map(|(i,a)|{
                    let p=reader::sidebar_page(a,r.pages);
                    let id=a.id.clone();let serial=r.open_serial;
                    let select_id=a.id.clone();let sha=a.sha256.clone();let checked=r.sidebar_ann_selected.get(&a.id)==Some(&a.sha256);
                    let style=reader::AnnotationStyle::from_kind(&a.kind);
                    let color=reader::annotation_color(a);
                    let mut card=div().border_1().border_color(rgb(BORDER)).bg(rgb(0xffffff)).rounded_md().p_2().flex().flex_col().gap_1();
                    card=card.child(div().flex().items_center().gap_1()
                        .child(div().id(("annotation-note-check",i)).size(px(19.)).rounded_sm().border_1().border_color(rgb(if checked{ds::ACCENT}else{BORDER}))
                            .bg(rgb(if checked{ds::ACCENT}else{ds::SURFACE})).flex().items_center().justify_center().cursor_pointer().tab_index(0)
                            .children(checked.then(||ds::icon("check",0xFFFFFF,13.)))
                            .tooltip(|w,cx|gpui_component::tooltip::Tooltip::new(crate::i18n::text("reader.annotation-note.select")).build(w,cx))
                            .on_click(cx.listener(move|this,_,_,cx|this.toggle_annotation_note(serial,select_id.clone(),sha.clone(),cx))))
                        .child(ds::state_icon(style.icon(),color.unwrap_or(ds::MUTED),17.))
                        .child(div().flex_1().text_sm().child(p.map(|p|format!("{} {p}",crate::i18n::text("text-page"))).unwrap_or_else(||crate::i18n::text("text-annotations").into())))
                        .children(color.map(|color| annotation_swatch(("ann-card-color",i),color,"reader.annotation.filter.color",r.sidebar_ann_filter.color==Some(color)).on_click(cx.listener(move|this,_,_,cx|{
                            if let Some(r)=this.reader.as_mut().filter(|r|r.open_serial==serial){r.sidebar_ann_filter.color=if r.sidebar_ann_filter.color==Some(color){None}else{Some(color)};r.sidebar_ann_limit=100;}cx.notify();
                        }))))
                        .child(ds::action(("reader-ann-more",i),"more",crate::i18n::action("reader-ann-more"),false).on_click(cx.listener(move|this,_,_,cx|{
                            if this.reader.as_ref().is_some_and(|r|r.open_serial==serial){this.desktop.inspector=crate::desktop_ui::Inspector::Annotations;if let Some(r)=this.reader.as_mut(){r.right_open=true;r.fit_pending=r.auto_fit;}}cx.notify();
                        }))));
                    if p.is_some(){
                        card=card.child(div().id(("reader-ann-jump",i)).text_xs().cursor_pointer().child(display_untrusted(if a.text.is_empty(){&a.comment}else{&a.text},400)).on_click(cx.listener(move|this,_,_,cx|{
                            let result=this.jump_reader_annotation(serial,&id,cx);this.report(result,"");cx.notify();
                        })));
                    }else{card=card.child(div().text_xs().child(display_untrusted(&a.text,400)));}
                    card.children((!a.comment.is_empty()&&(!a.text.is_empty()||p.is_none())).then(||div().text_xs().text_color(rgb(MUTED)).child(display_untrusted(&a.comment,200))))
                }))
                .children((count>r.sidebar_ann_limit).then(||button("reader-annotations-more",crate::i18n::action("reader-annotations-more")).on_click(cx.listener(|this,_,_,cx|{if let Some(r)=this.reader.as_mut(){r.sidebar_ann_limit=r.sidebar_ann_limit.saturating_add(100);}cx.notify();})))));

        }
        panel
    }

    pub(super) fn render_reader(&self,center_width:f32,cx: &mut Context<Self>) -> AnyElement {
        let Some(r) = self.reader.as_ref() else {
            return div().into_any_element();
        };
        let pages=r.pages;
        let sidebar_visible=r.sidebar_open;
        let page_navigation_width=crate::library_split::pdf_navigation_width(center_width,sidebar_visible);
        use crate::{design_system as ds,pdf_view_history::Direction};
        let toolbar=div().min_w_0().flex_shrink_0().flex().flex_col().bg(rgb(0xF7F7F7)).border_b_1().border_color(rgb(BORDER))
            .child(div().id("pdf-core-toolbar").w_full().min_w_0().overflow_x_scroll().h(px(41.)).items_center().flex().gap_1().px_1()
                .child(ds::action("reader-sidebar","layout",crate::i18n::action("reader-sidebar"),false).bg(rgb(if sidebar_visible{ds::SELECTED}else{ds::APP_BG})).on_click(cx.listener(|this,_,_,cx|this.toggle_reader_navigation(cx))))
                .child(ds::action("reader-zoom-out","zoom-out",crate::i18n::action("reader-zoom-out"),false).on_click(cx.listener(|this,_,_,cx|{let res=this.change_zoom(-15,cx);if let Err(e)=res{this.report(Err(e),"");}cx.notify();})))
                .child(ds::action("reader-zoom-in","zoom-in",crate::i18n::action("reader-zoom-in"),false).on_click(cx.listener(|this,_,_,cx|{let res=this.change_zoom(15,cx);if let Err(e)=res{this.report(Err(e),"");}cx.notify();})))
                .child(ds::action("reader-fit","expand",crate::i18n::action("reader-fit"),false).on_click(cx.listener(|this,_,_,cx|{if let Some(r)=this.reader.as_mut(){if !r.auto_fit && r.pages>0{let previous=r.view();r.view_history.visit(previous);}r.auto_fit=true;r.fit_pending=true;}cx.notify();})))
                .children([(Direction::Back,"reader-view-back","chevron-left"),(Direction::Forward,"reader-view-forward","chevron-right")].into_iter().map(|(direction,key,icon)|{
                    let enabled=r.view_history.target(direction).is_some() && !r.loading;
                    ds::action(key,icon,crate::i18n::action(key),false)
                        .when(!enabled,|d|d.opacity(0.4)).when(enabled,|d|d.on_click(cx.listener(move|this,_,_,cx|{
                            if let Err(error)=this.move_reader_view(direction,cx){this.report(Err(error),"");}
                        })))
                }))
                .child(div().flex().items_center()
                    .child(div().w(px(48.)).child(Input::new(&self.reader_page_input)))
                    .child(div().flex().flex_col().children([(-1,"reader-prev","chevron-up"),(1,"reader-next","chevron-down")].into_iter().map(|(delta,key,icon)|{
                        let enabled=!r.loading && if delta<0{r.visible_page>1}else{r.visible_page<pages};
                        let tip=crate::i18n::action(key).full;
                        div().id(key).w(px(21.)).h(px(16.)).rounded_sm().flex().items_center().justify_center()
                            .child(ds::icon(icon,ds::MUTED,14.)).tooltip(move|w,c|gpui_component::tooltip::Tooltip::new(tip.clone()).build(w,c))
                            .when(!enabled,|el|el.opacity(0.4)).when(enabled,|el|el.tab_index(0).cursor_pointer().hover(|s|s.bg(rgb(ds::HOVER)))
                                .on_click(cx.listener(move|this,_,_,cx|{if let Err(e)=this.change_page(delta,cx){this.report(Err(e),"");}cx.notify();})))
                    }))))
                .child(div().text_xs().text_color(rgb(MUTED)).child(format!("/ {pages}")))
                .child(div().flex_1())
                .children(reader::AnnotationStyle::TEXT.into_iter().enumerate().map(|(i,style)|ds::action(("reader-style",i),style.icon(),crate::i18n::action(style.label()),false)
                    .bg(rgb(if r.markup_armed&&!r.select_region&&r.annotation_kind==style.kind(){ds::SELECTED}else{ds::APP_BG})).on_click(cx.listener(move|this,_,_,cx|{
                        if let Some(r)=this.reader.as_mut(){r.toggle_markup(style);}cx.notify();
                    }))))
                .child(ds::action("selection-mode","region",crate::i18n::action("reader.annotation.region"),false).bg(rgb(if r.select_region&&r.markup_armed{ds::SELECTED}else{ds::APP_BG})).on_click(cx.listener(|this,_,_,cx|{if let Some(r)=this.reader.as_mut(){r.toggle_markup(reader::AnnotationStyle::Region);}cx.notify();})))
                .children((r.claim_region_mode||(r.source.delta_id.is_none()&&self.embedded_agent.as_ref().is_some_and(|a|a.read(cx).resident_claim_selection_available(&r.source.unit_id,None)))).then(||ds::action("reader-resident-claim-region","agent-verifier",crate::i18n::action("study.resident.claim-region"),false).bg(rgb(if r.claim_region_mode{ds::SELECTED}else{ds::APP_BG})).on_click(cx.listener(|this,_,_,cx|{if let Some(r)=this.reader.as_mut(){r.toggle_claim_region();}cx.notify();}))))
                .child(ds::action("reader-comment","note",crate::i18n::action("reader-comment"),false).bg(rgb(if r.composer_open{ds::SELECTED}else{ds::APP_BG})).on_click(cx.listener(|this,_,_,cx|{if let Some(r)=this.reader.as_mut(){r.composer_open=!r.composer_open;}cx.notify();})))
                );
        // Page-specific auxiliary tools belong to the PDF viewport, not the
        // document-tab strip or global sidebar. Keep the core page/markup
        // toolbar above and constrain the auxiliary row to the actual center.
        let page_tools=div().min_w_0().flex_shrink_0().flex().flex_col().bg(rgb(0xF7F7F7))
            .child(div().id("pdf-expanded-page-tools").w_full().min_w_0().max_h(px(240.)).overflow_y_scroll().flex().flex_col()
            .children((r.search_open || r.tools_expanded || r.search_loading).then(|| {
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().child(Input::new(&self.reader_search_input)))
                    .child(
                        button("reader-search", crate::i18n::action("reader-search")).on_click(cx.listener(
                            |this, _, _, cx| {
                                let query = this.reader_search_input.read(cx).value().to_string();
                                let res = this.pdf_search(query, cx);
                                if let Err(e) = res {
                                    this.report(Err(e), "");
                                }
                                cx.notify();
                            },
                        )),
                    )
                    .child(
                        button(
                            "reader-index",
                            crate::i18n::action("reader-index"),
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            let res = this.start_reader_pdf_index(false, cx);
                            if let Err(e) = res {
                                this.report(Err(e), "");
                            }
                            cx.notify();
                        })),
                    )
            }))
            .children(r.tools_expanded.then(|| {
                card()
                    .child(muted(crate::i18n::text("reader.ocr-trust")))
                    .child(muted(match &self.ocr_exe {
                        Some(path)=>format!("{}: {}",crate::i18n::text("reader.ocr-trusted-path"),crate::path_display::visible_path(path)),
                        None=>crate::i18n::text("reader.ocr-untrusted").into(),
                    }))
                    .child(div().flex().gap_1().items_center()
                        .child(div().flex_1().child(Input::new(&self.ocr_program)))
                        .child(button("ocr-trust-path",crate::i18n::action("ocr-trust-path")).on_click(cx.listener(|this,_,_,cx|{
                            let path=PathBuf::from(this.ocr_program.read(cx).value().trim());
                            let result=this.trust_ocr_program(path);
                            this.report(result,crate::i18n::text("status.trusted-for-this-session-runs-only-on-explicit-ocr-request"));
                            cx.notify();
                        }))))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap_1()
                            .items_center()
                            .child(
                                button(
                                    "ocr-choose",
                                    if self.ocr_exe.is_some() {
                                        crate::i18n::action("ocr-choose-replace")
                                    } else {
                                        crate::i18n::action("ocr-choose")
                                    },
                                )
                                .on_click(cx.listener(
                                    |this, _, window, cx| {
                                        if let Err(e) = this.choose_ocr(window,cx) {
                                            this.report(Err(e), "");
                                        }
                                        cx.notify();
                                    },
                                )),
                            )
                            .child(div().w(px(130.)).child(Input::new(&self.ocr_languages)))
                            .child(button("ocr-entire", crate::i18n::action("ocr-entire")).on_click(cx.listener(
                                |this, _, _, cx| {
                                    if let Err(e) = this.start_reader_pdf_index(true, cx) {
                                        this.report(Err(e), "");
                                    }
                                    cx.notify();
                                },
                            )))
                            .child(button("ocr-review", crate::i18n::action("ocr-review")).on_click(
                                cx.listener(|this, _, _, cx| {
                                    if let Err(e) = this.review_ocr_page(cx) {
                                        this.report(Err(e), "");
                                    }
                                    cx.notify();
                                }),
                            )),
                    )
            }))
            .children((r.tools_expanded&&r.source.delta_id.is_none()&&self.job.is_none()).then(||{
                let target=(r.source.unit_id.clone(),r.source.attachment_id.clone(),r.source.attachment_version);
                let reviewed=self.pdf_index_reset_review.as_ref()==Some(&target);
                div().flex().flex_col().gap_1()
                    .child(button("review-reader-pdf-reset",crate::i18n::action("review-reader-pdf-reset")).on_click(cx.listener(move|this,_,_,cx|{
                        this.pdf_index_reset_review=Some(target.clone());cx.notify();
                    })))
                    .children(reviewed.then(||div().p_2().bg(rgb(0xFFF6D9)).flex().flex_col().gap_1()
                        .child(muted(crate::i18n::text("ui.reader-ui.remove-only-derived-page-receipts-and-continuation-cursor-for-this-origi")))
                        .child(div().flex().gap_2()
                            .child(button("cancel-reader-pdf-reset",crate::i18n::action("cancel-reader-pdf-reset")).on_click(cx.listener(|this,_,_,cx|{this.pdf_index_reset_review=None;cx.notify();})))
                            .child(button("confirm-reader-pdf-reset",crate::i18n::action("confirm-reader-pdf-reset")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.reset_reader_pdf_index(cx){this.report(Err(e),"");}cx.notify();}))))))
            }))
            .children(self.render_ocr_review(cx)))
            .child(div().id("pdf-page-tools").w_full().min_w_0().h(px(34.)).flex_shrink_0()
                .overflow_x_scroll().border_t_1().border_color(rgb(BORDER)).flex().items_center().gap_1().px_1()
                .child(div().flex_1())
                .child(ds::action("reader-assistant-history","list",crate::i18n::action("reader.assistant.history"),false).bg(rgb(if self.reader_assistant.history_visible{ds::SELECTED}else{ds::APP_BG})).on_click(cx.listener(|this,_,_,cx|this.toggle_reader_assistant_history(cx))))
                .child(ds::action("reader-search-toggle","search",crate::i18n::action("reader-search-toggle"),false).bg(rgb(if r.search_open{ds::SELECTED}else{ds::APP_BG})).on_click(cx.listener(|this,_,_,cx|{if let Some(r)=this.reader.as_mut(){r.search_open=!r.search_open;}cx.notify();})))
                .child(ds::action("reader-external-pdf","popout",crate::i18n::action("pdf.external.open"),false).when(r.loading||r.exporting,|d|d.opacity(0.4)).on_click(cx.listener(|this,_,window,cx|{let res=this.review_external_reader(window,cx);this.report(res,"");cx.notify();})))
                .child(ds::action("reader-export-annotated","export",crate::i18n::action("annotated-export"),false).when(r.loading||r.exporting,|d|d.opacity(0.4)).on_click(cx.listener(|this,_,window,cx|{
                    if let Err(e)=this.review_save_annotated(window,cx){this.report(Err(e),"");}cx.notify();
                })))
                .child(ds::action("reader-tools-toggle","more",crate::i18n::action("reader-tools-toggle"),false).bg(rgb(if r.tools_expanded{ds::SELECTED}else{ds::APP_BG})).on_click(cx.listener(|this,_,_,cx|{if let Some(r)=this.reader.as_mut(){r.tools_expanded=!r.tools_expanded;}cx.notify();})))
            );


        let results = if r.search_hits.is_empty() {
            muted(if r.search_loading {
                crate::i18n::text("reader.search-running")
            } else {
                crate::i18n::text("reader.no-results")
            })
            .into_any_element()
        } else {
            div()
                .id("pdf-search-results")
                .max_h(px(145.))
                .overflow_y_scroll()
                .flex()
                .flex_col()
                .gap_1()
                .children(r.search_hits.iter().take(200).enumerate().map(|(i, hit)| {
                    let p = hit.page;
                    button(
                        SharedString::from(format!("reader-hit-{i}")),
                        crate::i18n::data(format!(
                            "{} {p}: {}",
                            crate::i18n::text("text-page"),hit.text.chars().take(90).collect::<String>()
                        )),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let res = this.request_page(p, cx);
                        if let Err(e) = res {
                            this.report(Err(e), "");
                        }
                        cx.notify();
                    }))
                }))
                .into_any_element()
        };
        div().flex_1().min_w_0().h_full().flex().flex_col().bg(rgb(BG))
            .child(toolbar)
            .children(r.error.as_ref().map(|e|div().p_2().text_color(rgb(0xB42318)).child(e.clone())))
             .children((r.loading && r.viewport_source.is_none()).then(||muted(crate::i18n::text("ui.reader-ui.loading-page-in-the-background"))))
            .child(div().flex().flex_1().min_h_0().min_w_0().relative()
                .children((page_navigation_width>0.).then(||self.render_reader_sidebar(page_navigation_width,cx)))
                .child(div().id("pdf-horizontal").bg(crate::native_theme::pdf_surround()).flex_1().min_w_0().min_h_0().overflow_x_scroll().flex().child(gpui::list(r.list.clone(),cx.processor(|this:&mut Workbench,i,_,cx|this.render_continuous_page(i,cx))).flex_1().min_h_0().min_w(px(r.logical_width()+24.)))))
            .children((r.composer_open||r.select_region||!self.reader_comment_input.read(cx).value().trim().is_empty()).then(||div().border_t_1().border_color(rgb(BORDER)).p_1().bg(rgb(0xffffff)).flex().flex_col().gap_1()
                .children(r.select_region.then(||div().flex().flex_col().gap_1()
                    .child(div().flex().gap_1().items_center().child(div().flex_1().min_w_0().child(Input::new(&self.reader_rect_input)))
                        .child(button("reader-rect-apply",crate::i18n::action("reader-rect-apply")).on_click(cx.listener(|this,_,_,cx|{let res=this.apply_reader_rect(cx);this.report(res,crate::i18n::text("status.exact-full-page-percentage-region-selected"));cx.notify();})))
                        .children((r.selection.is_some()&&!r.region_loading).then(||button("reader-region-extract",crate::i18n::action("reader-region-extract")).on_click(cx.listener(|this,_,_,cx|{if let Err(e)=this.extract_numeric_region_text(cx){this.report(Err(e),"");}cx.notify();})))))))
                .children(r.selection.filter(|_|r.select_region).map(|rect|muted(format!("{}: {} %",crate::i18n::compact("selection-mode"),reader::format_percent_rect(rect)))))
                .children((r.selection.is_some()||r.region_loading).then(||div().id("selected-quote").max_h(px(90.)).overflow_y_scroll()
                    .child(if r.region_loading{crate::i18n::text("reader.selection-loading").to_owned()}else if r.selected_text.is_empty(){if r.select_region{crate::i18n::text("reader.selection-area").to_owned()}else{crate::i18n::text("reader.selection-empty").to_owned()}}else{r.selected_text.clone()})))
                .children((!r.claim_region_mode).then(||Input::new(&self.reader_comment_input)))
                .children((!r.claim_region_mode).then(||div().flex().items_center().gap_1()
                    .children(reader::ANNOTATION_COLORS.into_iter().enumerate().map(|(i,(color,label))|annotation_swatch(("draft-color",i),color,label,r.annotation_color==color).on_click(cx.listener(move|this,_,_,cx|{if let Some(r)=this.reader.as_mut(){r.annotation_color=color;}cx.notify();}))))))
                .children((!r.claim_region_mode).then(||div().flex().flex_wrap().gap_1()
                    .child(crate::design_system::action("reader-annotation",if r.selection.is_none(){"note"}else{reader::AnnotationStyle::from_kind(&r.annotation_kind).icon()},crate::i18n::action("reader-annotation"),true)
                        .when(r.markup_pending||r.markup_reopen_required,|d|d.opacity(0.4))
                        .when(!r.markup_pending&&!r.markup_reopen_required,|d|d.on_click(cx.listener(|this,_,_,cx|{
                            if let Err(error)=this.reader_annotation(cx){this.report(Err(error),"");}cx.notify();
                        }))))
                    .child(crate::design_system::action("reader-excerpt","quote",crate::i18n::action("reader-excerpt"),true).on_click(cx.listener(|this,_,window,cx|{
                        let res=this.note_from_selection(window,cx);this.report(res,crate::i18n::text("status.excerpt-and-source-added-to-note-draft"));cx.notify();
                    })))
                    .children((r.select_region && r.selection.is_some() && !r.loading && !r.region_loading && self.job.is_none()).then(||button("reader-area-image-note",crate::i18n::action("reader-area-image-note")).on_click(cx.listener(|this,_,_,cx|{
                        if let Err(e)=this.note_from_region_image(cx){this.report(Err(e),"");}cx.notify();
                    }))))
                    .child(crate::design_system::action("reader-clear","close",crate::i18n::action("reader-clear"),true).on_click(cx.listener(|this,_,window,cx|{
                        if let Some(r)=this.reader.as_mut(){r.clear_selection();}
                        this.reader_comment_input.update(cx,|s,cx|s.set_value("",window,cx));cx.notify();
                    })))))
                ))
            .children((r.search_open||r.search_loading).then_some(results))
            .child(page_tools)
            .into_any_element()
    }
}

#[cfg(test)]
mod markup_ticket_tests {
    use super::*;
    #[test]
    fn verified_pdf_open_does_not_refresh_catalog_or_change_selection(){
        let source=reader::Source{unit_id:"paper-b".into(),attachment_id:"pdf-b".into(),
            attachment_version:2,delta_id:None,path:PathBuf::from("paper.pdf"),
            display_name:"paper.pdf".into(),sha256:"0".repeat(64),bytes:72};
        let outcome=pdf_opened_outcome(source,4,None);
        assert!(outcome.skip_refresh&&!outcome.index_changed&&outcome.selected.is_none());
        let (source,page)=outcome.reader.unwrap();
        assert_eq!((source.unit_id.as_str(),source.attachment_id.as_str(),page),("paper-b","pdf-b",4));
    }
    #[test]
    fn exact_committed_comment_is_suppressed_only_until_deferred_reset(){
        let source=reader::Source{unit_id:"unit".into(),attachment_id:"attachment".into(),
            attachment_version:1,delta_id:None,path:PathBuf::from("fixture.pdf"),
            display_name:"PDF".into(),sha256:"digest".into(),bytes:42};
        let mut r=reader::Reader::new(source,1,7);
        assert!(!r.committed_comment_awaiting_reset("comment"));
        r.markup_comment_reset=Some("comment".into());
        assert!(r.committed_comment_awaiting_reset("comment"));
        assert!(!r.committed_comment_awaiting_reset("comment changed"));
        assert!(!r.committed_comment_awaiting_reset(""));
        r.clear_selection();
        // Changing selection before the UI can clear the input still cannot
        // submit the already committed draft a second time.
        assert!(r.committed_comment_awaiting_reset("comment"));
        r.markup_comment_reset.take();
        assert!(!r.committed_comment_awaiting_reset("comment"));
    }
    #[test]
    fn completion_cannot_attach_to_another_page_selection_or_open_reader() {
        let source=reader::Source{unit_id:"unit".into(),attachment_id:"attachment".into(),
            attachment_version:2,delta_id:None,path:PathBuf::from("fixture.pdf"),
            display_name:"PDF".into(),sha256:"digest".into(),bytes:42};
        let mut r=reader::Reader::new(source.clone(),3,7);
        let ticket=MarkupTicket{source,open_serial:7,selection_token:r.selection_token,
            page:3,has_rect:true,comment:String::new()};
        assert!(ticket.same_gesture(&r));
        r.page=4;
        assert!(ticket.same_reader(&r)&&!ticket.same_gesture(&r));
        r.page=3;r.clear_selection();
        assert!(ticket.same_reader(&r)&&!ticket.same_gesture(&r));
        r.open_serial+=1;
        assert!(!ticket.same_reader(&r));
        r.open_serial=7;r.source.attachment_version+=1;
        assert!(!ticket.same_reader(&r));
    }
}
