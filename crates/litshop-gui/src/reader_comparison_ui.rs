//! Actual native split PDF view. All UI callbacks are explicitly scoped to
//! a PaneToken; neither pane calls the primary Workbench reader's navigation,
//! selection, annotation, assistant or export methods.
use super::*;
use crate::{design_system as ds,reader_comparison::{self as compare,Document,PaneId,PaneToken,OpenTicket,LoadedDocument,SelectionGeometry}};
use gpui::{AnyElement,MouseButton,Point,Pixels,canvas,img,rgba,ClipboardItem};

pub(super) struct ComparisonBatch{
    initial:bool,results:Vec<(OpenTicket,Result<LoadedDocument>)>,
}
impl Workbench{
    pub(super) fn comparison_open(&self)->bool{self.comparison.is_open()}
    /// Explicit compare with the current actual PDF tab. Initial left/right
    /// source verification runs in one existing owner-held library job.
    /// Markdown/HTML use the same verified publication renderer with
    /// explicit pane-target callbacks; EPUB/media stay ordinary-only.
    pub(super) fn open_reader_comparison(&mut self,right:reader_tabs::Location,cx:&mut Context<Self>)->Result<()>{
        if self.comparison_open(){return self.replace_comparison_pane(PaneId::Right,right,cx)}
        anyhow::ensure!(self.guard_switch(cx),"Finish current reader draft or job before comparison");
        let left=self.current_location().context("Current reader unavailable")?;
        anyhow::ensure!(self.tabs.contains_location(&left)&&self.tabs.contains_location(&right),"Comparison requires registered reader tabs");
        anyhow::ensure!(compare::supports(&left)&&compare::supports(&right),
            "Comparison supports PDF, Markdown and HTML documents");
        self.profiles.require_current()?;
        let lib=self.library.as_ref().context("Library unavailable")?;
        let a=self.comparison.begin(PaneId::Left,lib,left)?;
        let b=match self.comparison.begin(PaneId::Right,lib,right){Ok(b)=>b,Err(e)=>{self.comparison.clear();return Err(e)}};
        self.comparison.request_focus_after_load(&b);
        if let Err(e)=self.start_comparison_batch(vec![a,b],true,cx){self.comparison.clear();return Err(e)}
        Ok(())
    }
    pub(super) fn replace_focused_comparison(&mut self,location:reader_tabs::Location,cx:&mut Context<Self>)->Result<()>{
        self.replace_comparison_pane(self.comparison.active(),location,cx)
    }
    fn replace_comparison_pane(&mut self,pane:PaneId,location:reader_tabs::Location,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.comparison_open()&&compare::supports(&location)&&self.tabs.contains_location(&location),
            "Comparison document or registered reader tab unavailable");
        // Selecting a document already shown in this pane only focuses it.
        // Do not rebuild its worker, ListState, selection or source viewport.
        if let Some(token)=self.comparison.matching_ready_token(pane,&location){
            self.focus_reader_comparison(token,cx);return Ok(());
        }
        anyhow::ensure!(self.job.is_none(),"Comparison owner job unavailable");
        self.profiles.require_current()?;
        let lib=self.library.as_ref().context("Library unavailable")?;
        let ticket=self.comparison.begin(pane,lib,location)?;
        self.comparison.request_focus_after_load(&ticket);
        if let Err(e)=self.start_comparison_batch(vec![ticket.clone()],false,cx){
            if let Some(lib)=self.library.as_ref(){let _=self.comparison.finish(&ticket,Err(anyhow!("Comparison open refused")),lib);}
            return Err(e)
        }
        Ok(())
    }
    pub(super) fn reopen_comparison_encoding(&mut self,location:reader_tabs::Location,encoding:litshop_publication::text_encoding::TextEncoding,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.comparison_open()&&self.job.is_none()&&self.tabs.contains_location(&location),"Comparison text tab unavailable");
        self.profiles.require_current()?;
        let lib=self.library.as_ref().context("Library unavailable")?;
        let pane=self.comparison.active();let ticket=self.comparison.begin_encoded(pane,lib,location,Some(encoding))?;
        self.comparison.request_focus_after_load(&ticket);
        if let Err(e)=self.start_comparison_batch(vec![ticket.clone()],false,cx){
            if let Some(lib)=self.library.as_ref(){let _=self.comparison.finish(&ticket,Err(anyhow!("Comparison encoding open refused")),lib);}
            return Err(e);
        }
        Ok(())
    }
    fn start_comparison_batch(&mut self,tickets:Vec<OpenTicket>,initial:bool,cx:&mut Context<Self>)->Result<()>{
        self.start_job(crate::i18n::text("reader.compare.loading"),true,move|lib,control|{
            let results=tickets.into_iter().map(|ticket|{
                let result=ticket.clone().load(lib,&||!control.cancelled());
                (ticket,result)
            }).collect();
            let mut result=jobs::Outcome::message("");
            result.skip_refresh=true;
            result.reader_comparison=Some(ComparisonBatch{initial,results});
            Ok(result)
        },cx)
    }
    pub(super) fn focus_reader_comparison(&mut self,token:PaneToken,cx:&mut Context<Self>){
        if self.comparison.divider_pressed(){return;}
        if self.comparison.focus_ready(token){self.reveal_comparison_focus_tab();cx.notify();}
    }
    pub(super) fn finish_comparison_batch(&mut self,batch:ComparisonBatch,cancelled:bool,cx:&mut Context<Self>){
        let previous=self.comparison.focused_tab_key();
        let mut opened=Vec::new();let mut failed=false;
        for (ticket,result) in batch.results{
            let Some(lib)=self.library.as_ref()else{self.comparison.clear();return};
            let result=if cancelled{Err(anyhow!("Comparison open cancelled"))}else{result};
            match self.comparison.finish(&ticket,result,lib){
                Ok(true)=>{
                    opened.push(ticket.token());
                    if let Some(encoding)=ticket.chosen_encoding(){
                        let remember=(||->Result<()>{
                            self.profiles.require_current()?;
                            anyhow::ensure!(self.root==lib.root(),"Comparison device library changed");
                            let view=self.comparison.view(ticket.token().pane()).filter(|view|view.token()==ticket.token()).context("Comparison text pane changed")?;
                            let Document::Publication{publication:p,..}=view.document()else{anyhow::bail!("Comparison text pane changed")};
                            anyhow::ensure!(p.selected_encoding()==Some(encoding),"Comparison decoder receipt differs");
                            crate::reader_encoding::remember_encoding(lib.root(),&p.unit_id,&p.attachment_id,p.version,&p.sha256,encoding)
                        })();
                        if let Err(e)=remember{self.report(Err(e.context(crate::i18n::text("reader.encoding.preference-failed"))),"");}
                    }
                },
                Ok(false)=>{}, // canceled/replaced actual pane
                Err(error)=>{failed=true;self.report(Err(error),"");}
            }
        }
        if batch.initial&&failed{self.comparison.clear();return}
        if self.comparison.focused_tab_key()!=previous{self.reveal_comparison_focus_tab();}
        for token in opened{
            let page=if let Some(view)=self.comparison.view_mut(token){
                if let Document::Pdf(r)=view.document_mut(){
                    let weak=cx.weak_entity();
                    r.list.set_scroll_handler(move|_,_,app|{
                        let weak=weak.clone();
                        // GPUI ListState holds its scroll borrow during this
                        // callback. Read committed top after dispatch.
                        app.defer(move|app|{let _=weak.update(app,|this,cx|this.comparison_scrolled(token,cx));});
                    });
                    (!r.fit_pending).then_some(r.page)
                }else{None}
            }else{None};
            if let Some(page)=page{
                if let Err(e)=self.comparison_request_page(token,page,true,cx){self.report(Err(e),"");}
            }
        }
    }
    /// Called before drawing both actual split viewports. Auto-fit follows
    /// only the owning pane's measured width; explicit zoom stays untouched.
    pub(super) fn fit_reader_comparison(&mut self,total_center:f32,cx:&mut Context<Self>){
        if cx.has_active_drag()||self.comparison.divider_pressed(){return;}
        let layout=self.comparison.split_layout(total_center);
        for (pane,width) in [(PaneId::Left,layout.left),(PaneId::Right,layout.right)]{
            let Some(view)=self.comparison.view(pane)else{continue;};
            let Document::Pdf(r)=view.document()else{continue;};
            let desired=compare::fit_zoom_for_pane(width);
            if self.comparison.loading(pane)||!r.auto_fit||r.loading||r.selection.is_some()||r.region_loading||r.drag_start.is_some()
                ||(!r.fit_pending&&r.zoom_percent==desired){continue;}
            let token=view.token();
            match self.comparison.request_pdf_fit(token,desired){
                Ok(job)=>self.wait_comparison_viewport(token,job,cx),
                Err(error)=>self.report(Err(error),""),
            }
        }
    }
    fn comparison_request_page(&mut self,token:PaneToken,page:u32,jump:bool,cx:&mut Context<Self>)->Result<()>{
        let job=self.comparison.request_pdf_viewport(token,page,jump)?;
        self.wait_comparison_viewport(token,job,cx);
        Ok(())
    }
    fn comparison_zoom(&mut self,token:PaneToken,zoom:u32,cx:&mut Context<Self>)->Result<()>{
        self.focus_reader_comparison(token,cx);
        let job=self.comparison.request_pdf_zoom(token,zoom)?;
        self.wait_comparison_viewport(token,job,cx);
        Ok(())
    }
    fn wait_comparison_viewport(&self,token:PaneToken,job:compare::PdfViewportJob,cx:&mut Context<Self>){
        cx.spawn(async move|weak,cx|{
            let result=job.receiver.await.map_err(|_|anyhow!("Comparison PDF worker closed")).and_then(|r|r);
            let _=weak.update(cx,|this,cx|{
                match this.comparison.finish_pdf_viewport(job.ticket,result){
                    Ok(true)=>{
                        let requested=this.comparison.view_mut(token).and_then(|view|match view.document_mut(){
                            Document::Pdf(r)=>r.requested_visible.take().filter(|page|*page!=r.visible_page),_=>None,
                        });
                        if let Some(page)=requested{if let Err(e)=this.comparison_request_page(token,page,false,cx){this.report(Err(e),"");}}
                    }
                    Ok(false)=>{},Err(e)=>this.report(Err(e),""),
                }
                cx.notify();
            });
        }).detach();
    }
    fn comparison_scrolled(&mut self,token:PaneToken,cx:&mut Context<Self>){
        let request={
            let Some(view)=self.comparison.view_mut(token)else{return};
            let Document::Pdf(r)=view.document_mut()else{return};
            if r.pages==0{return}
            let page=(r.list.logical_scroll_top().item_ix as u32+1).min(r.pages);
            if r.loading{r.requested_visible=Some(page);return}
            if page==r.visible_page&&r.image_for(page).is_some()&&r.text_ready.contains(&(page,r.zoom_percent)){return}
            r.visible_page=page;
            if r.image_for(page).is_some()&&r.text_ready.contains(&(page,r.zoom_percent)){
                r.clear_selection();r.show_cached(page);false
            }else{true}
        };
        if request{
            let page=self.comparison.view_mut(token).and_then(|v|match v.document(){
                Document::Pdf(r)=>Some(r.visible_page),_=>None,
            });
            if let Some(page)=page{if let Err(e)=self.comparison_request_page(token,page,false,cx){self.report(Err(e),"");}}
        }
        cx.notify();
    }
    fn compare_begin_selection(&mut self,token:PaneToken,page:u32,point:Point<Pixels>,cx:&mut Context<Self>){
        if self.comparison.divider_pressed()||cx.has_active_drag(){return;}
        self.focus_reader_comparison(token,cx);
        let Some(view)=self.comparison.view_mut(token)else{return};
        let Document::Pdf(r)=view.document_mut()else{return};
        if r.loading||!r.show_cached(page){return}
        let Some(bounds)=r.page_bounds_map.get(&page).and_then(|b|b.get())else{return};
        if !bounds.contains(&point){return}
        let Some(start)=reader::normalized_position(bounds,point)else{return};
        r.clear_selection();r.drag_start=Some(start);r.markup_armed=false;
        cx.notify();
    }
    fn compare_drag_selection(&mut self,token:PaneToken,point:Point<Pixels>,cx:&mut Context<Self>){
        if self.comparison.divider_pressed()||cx.has_active_drag(){return;}
        let Some(view)=self.comparison.view_mut(token)else{return};let Document::Pdf(r)=view.document_mut()else{return};
        let Some(start)=r.drag_start else{return};
        let Some(bounds)=r.page_bounds_map.get(&r.page).and_then(|b|b.get())else{return};
        let Some(end)=reader::normalized_position(bounds,point)else{return};
        r.selection=reader::drag_rect(start,end);r.selection_rects=r.selection.into_iter().collect();cx.notify();
    }
    fn compare_end_selection(&mut self,token:PaneToken,point:Point<Pixels>,cx:&mut Context<Self>){
        if self.comparison.divider_pressed()||cx.has_active_drag(){return;}
        let selection={
            let Some(view)=self.comparison.view_mut(token)else{return};let Document::Pdf(r)=view.document_mut()else{return};
            let Some(start)=r.drag_start.take()else{return};
            let Some(bounds)=r.page_bounds_map.get(&r.page).and_then(|b|b.get())else{return};
            let Some(end)=reader::normalized_position(bounds,point)else{return};
            if start==end{r.clear_selection();cx.notify();return}
            let geometry=if r.select_region{
                let Some(rect)=reader::drag_rect(start,end)else{r.clear_selection();cx.notify();return};
                SelectionGeometry::Region(rect)
            }else{SelectionGeometry::Between{start,end}};
            (r.page,geometry)
        };
        match self.comparison.request_pdf_selection(token,selection.0,selection.1){
            Ok(job)=>{cx.spawn(async move|weak,cx|{
                let result=job.receiver.await.map_err(|_|anyhow!("Comparison selection worker closed")).and_then(|r|r);
                let _=weak.update(cx,|this,cx|{
                    if let Err(e)=this.comparison.finish_pdf_selection(job.ticket,result){this.report(Err(e),"");}
                    cx.notify();
                });
            }).detach();}
            Err(e)=>self.report(Err(e),""),
        }
        cx.notify();
    }
    fn render_comparison_page(&mut self,token:PaneToken,ix:usize,cx:&mut Context<Self>)->AnyElement{
        let page=ix as u32+1;
        let Some(view)=self.comparison.view_mut(token)else{return div().into_any_element()};
        let Document::Pdf(r)=view.document_mut()else{return div().into_any_element()};
        let (w,h)=r.page_size(page);
        let bounds=r.page_bounds_map.entry(page).or_insert_with(||std::rc::Rc::new(std::cell::Cell::new(None))).clone();
        let mut paper=div().id((gpui::SharedString::from(format!("compare-paper-{:?}",token.pane())),ix)).relative().w(px(w)).h(px(h))
            .flex_shrink_0().bg(rgb(crate::native_palette::PAPER)).shadow_sm();
        if let Some(image)=r.image_for(page).cloned(){
            paper=paper.child(img(image.image).w(px(w)).h(px(h)))
                .children((r.page==page).then(||r.selection_rects.clone()).into_iter().flatten().map(|rect|
                    div().absolute().left(px(rect[0]*w)).top(px(rect[1]*h)).w(px((rect[2]-rect[0])*w)).h(px((rect[3]-rect[1])*h))
                        .bg(rgba(0x4488FF70))))
                .child(div().id((gpui::SharedString::from(format!("compare-hit-{:?}",token.pane())),ix)).absolute().top_0().left_0().w(px(w)).h(px(h))
                    .cursor(if r.select_region{gpui::CursorStyle::Crosshair}else{gpui::CursorStyle::IBeam}).block_mouse_except_scroll()
                    .child(canvas(move|b,_,_|bounds.set(Some(b)),|_,_,_,_|{}).absolute().top_0().left_0().w(px(w)).h(px(h)))
                    .on_mouse_down(MouseButton::Left,cx.listener(move|this,event:&gpui::MouseDownEvent,_,cx|this.compare_begin_selection(token,page,event.position,cx)))
                    .on_mouse_move(cx.listener(move|this,event:&gpui::MouseMoveEvent,_,cx|this.compare_drag_selection(token,event.position,cx)))
                    .on_mouse_up(MouseButton::Left,cx.listener(move|this,event:&gpui::MouseUpEvent,_,cx|this.compare_end_selection(token,event.position,cx)))
                    .on_mouse_up_out(MouseButton::Left,cx.listener(move|this,event:&gpui::MouseUpEvent,_,cx|this.compare_end_selection(token,event.position,cx))));
        }else{paper=paper.child(div().size_full().flex().items_center().justify_center().text_sm().child(page.to_string()));}
        div().w_full().h(px(h+16.)).flex().justify_center().items_start().pt(px(8.)).child(paper).into_any_element()
    }
    fn render_comparison_pane(&self,pane:PaneId,width:f32,cx:&mut Context<Self>)->AnyElement{
        let mut root=div().id(("compare-pane",pane.index())).flex_shrink_0().w(px(width)).h_full().min_h_0().min_w_0()
            .overflow_hidden().flex().flex_col().bg(crate::native_theme::pdf_surround());
        if let Some(pending)=self.comparison.pending_token(pane){
            return root.child(div().p_2().flex().items_center().child(div().flex_1().child(muted(crate::i18n::text("reader.compare.loading"))))
                .children((pane==PaneId::Right).then(||ds::action("comparison-loading-close","close",crate::i18n::action("reader.compare.close"),false)
                    .on_click(cx.listener(move|this,_,_,cx|{if this.comparison.pending_token(pane)==Some(pending){this.comparison.clear();cx.notify();}}))))).into_any_element()
        }
        let Some(view)=self.comparison.view(pane)else{return root.into_any_element()};
        let token=view.token();
        root=root.on_mouse_down(MouseButton::Left,cx.listener(move|this,_,_,cx|this.focus_reader_comparison(token,cx)));
        if let Document::Publication{publication,viewport}=view.document(){
            return root.child(self.render_comparison_publication(token,publication,viewport,width,cx)).into_any_element();
        }
        let Document::Pdf(r)=view.document()else{unreachable!()};
        let idx=pane.index();let current=r.visible_page;let pages=r.pages;let zoom=r.zoom_percent;
        let ready=!r.loading&&pages>0;
        let title=div().id(("cmp-title",idx)).flex_1().min_w_0().truncate().text_sm().cursor_pointer()
            .text_color(rgb(if self.comparison.active()==pane{ds::INK}else{ds::MUTED})).child(display_untrusted(view.title(),120))
            .on_click(cx.listener(move|this,_,_,cx|{this.focus_reader_comparison(token,cx);}));
        let controls=div().id(("cmp-controls",idx)).h(px(33.)).min_w_0().px_1().flex().items_center().gap_1().overflow_x_scroll()
            .child(ds::action(("cmp-prev",idx),"chevron-left",crate::i18n::action("reader-prev"),false)
                .when(!ready||current<=1,|d|d.opacity(0.4))
                .when(ready&&current>1,|d|d.on_click(cx.listener(move|this,_,_,cx|{
                    this.focus_reader_comparison(token,cx);if let Err(e)=this.comparison_request_page(token,current-1,true,cx){this.report(Err(e),"");}cx.notify();
                }))))
            .child(div().flex_shrink_0().text_xs().child(if pages>0{format!("{current}/{pages}")}else{"—".into()}))
            .child(ds::action(("cmp-next",idx),"chevron-right",crate::i18n::action("reader-next"),false)
                .when(!ready||current>=pages,|d|d.opacity(0.4))
                .when(ready&&current<pages,|d|d.on_click(cx.listener(move|this,_,_,cx|{
                    this.focus_reader_comparison(token,cx);if let Err(e)=this.comparison_request_page(token,current+1,true,cx){this.report(Err(e),"");}cx.notify();
                }))))
            .child(ds::action(("cmp-zoom-out",idx),"zoom-out",crate::i18n::action("reader-zoom-out"),false)
                .when(!ready||zoom<=25,|d|d.opacity(0.4))
                .when(ready&&zoom>25,|d|d.on_click(cx.listener(move|this,_,_,cx|{
                    if let Err(e)=this.comparison_zoom(token,zoom.saturating_sub(10).max(25),cx){this.report(Err(e),"");}cx.notify();
                }))))
            .child(div().flex_shrink_0().text_xs().child(format!("{zoom}%")))
            .child(ds::action(("cmp-zoom-in",idx),"zoom-in",crate::i18n::action("reader-zoom-in"),false)
                .when(!ready||zoom>=400,|d|d.opacity(0.4))
                .when(ready&&zoom<400,|d|d.on_click(cx.listener(move|this,_,_,cx|{
                    if let Err(e)=this.comparison_zoom(token,(zoom+10).min(400),cx){this.report(Err(e),"");}cx.notify();
                }))))
            .child(ds::action(("cmp-fit",idx),"expand",crate::i18n::action("reader-fit"),false)
                .bg(rgb(if r.auto_fit{ds::SELECTED}else{ds::APP_BG})).when(!ready,|d|d.opacity(0.4))
                .when(ready,|d|d.on_click(cx.listener(move|this,_,_,cx|{
                    this.focus_reader_comparison(token,cx);
                    if let Some(view)=this.comparison.view_mut(token){if let Document::Pdf(r)=view.document_mut(){
                        r.clear_selection();r.auto_fit=true;r.fit_pending=true;
                    }}cx.notify();
                }))))
            .child(ds::action(("cmp-region",idx),"region",crate::i18n::action("reader.annotation.region"),false)
                .bg(rgb(if r.select_region{ds::SELECTED}else{ds::APP_BG})).on_click(cx.listener(move|this,_,_,cx|{
                    if let Some(view)=this.comparison.view_mut(token){if let Document::Pdf(r)=view.document_mut(){
                        let region=!r.select_region;r.clear_selection();r.select_region=region;
                    }}cx.notify();
                })))
            .children((!r.selected_text.is_empty()).then(||ds::action(("cmp-copy",idx),"copy",crate::i18n::action("reader.compare.copy-selection"),false)
                .on_click(cx.listener(move|this,_,_,cx|{
                    if let Some(view)=this.comparison.view(token.pane()).filter(|view|view.token()==token){
                        if let Document::Pdf(r)=view.document(){cx.write_to_clipboard(ClipboardItem::new_string(r.selected_text.clone()));}
                    }
                }))));
        let close=(pane==PaneId::Right).then(||ds::action(("cmp-close",idx),"close",crate::i18n::action("reader.compare.close"),false)
            .on_click(cx.listener(move|this,_,_,cx|{if this.comparison.view(pane).is_some_and(|view|view.token()==token)&&!this.comparison.loading(pane){this.comparison.clear();cx.notify();}})));
        // Narrow comparison panes must retain a readable title and a
        // reachable close button, not crop the action row or overlap it.
        let header=if width>=500.{
            div().h(px(33.)).px_1().flex().items_center().gap_1().bg(rgb(ds::APP_BG)).child(title).child(controls).children(close)
        }else{
            div().flex().flex_col().bg(rgb(ds::APP_BG))
                .child(div().h(px(29.)).px_1().flex().items_center().child(title).children(close))
                .child(controls)
        };
        root=root.child(header.flex_shrink_0())
            .children(r.error.as_ref().map(|e|div().p_2().text_xs().child(display_untrusted(e,180))))
            .children((r.loading&&r.viewport_source.is_none()).then(||muted(crate::i18n::text("reader.compare.loading"))))
            .child(div().id(("compare-horizontal",idx)).flex_1().min_h_0().min_w_0().overflow_x_scroll().flex()
                .child(gpui::list(r.list.clone(),cx.processor(move|this:&mut Workbench,ix,_,cx|this.render_comparison_page(token,ix,cx)))
                    .flex_1().min_h_0().min_w(px(r.logical_width()+24.))));
        root.into_any_element()
    }
    pub(super) fn render_reader_comparison(&self,total_center:f32,cx:&mut Context<Self>)->AnyElement{
        let layout=self.comparison.split_layout(total_center);
        let left=self.comparison.view(PaneId::Left).map(|view|view.token());
        let right=self.comparison.view(PaneId::Right).map(|view|view.token());
        // Keep the same 8px layout band, but paint its handle above both
        // clipped viewports so a document's selection hitbox cannot cover it.
        let divider=div().id("compare-divider").absolute().left(px(layout.left)).top_0()
            .w(px(layout.divider)).h_full().cursor(gpui::CursorStyle::ResizeLeftRight)
            .block_mouse_except_scroll().flex().justify_center().child(div().w(px(1.)).h_full().bg(rgb(ds::LINE)));
        // The drawing band above and the physical capture below share the
        // same layout offset. GPUI hitbox.hovered can be false even on the
        // visible seam; use the actual measured/clipped canvas bounds in
        // window-local coordinates instead. Register before either pane.
        let weak=cx.weak_entity();
        let pressed=self.comparison.divider_pressed();
        let capture=canvas(|_,_,_|(),move|bounds,(),window,_|{
            if pressed{window.set_window_cursor_style(gpui::CursorStyle::ResizeLeftRight);}
            let rectangle=|b:gpui::Bounds<Pixels>|[f32::from(b.left()),f32::from(b.top()),f32::from(b.right()),f32::from(b.bottom())];
            let measured=rectangle(bounds);
            let clip=rectangle(window.content_mask().bounds);
            let down=weak.clone();
            window.on_mouse_event(move|event:&gpui::MouseDownEvent,phase,window,app|{
                if !phase.capture()||event.button!=MouseButton::Left{return;}
                let point=[f32::from(event.position.x),f32::from(event.position.y)];
                let covered=down.read_with(app,|this,_|this.quick_assistant_blocks_divider(point)).unwrap_or(false);
                let hit=!covered&&compare::pointer_hits_horizontal_band(measured,clip,layout.left,layout.divider,point);
                if !hit&&!down.read_with(app,|this,_|this.comparison.divider_pressed()).unwrap_or(false){return;}
                let blocked=app.has_active_drag()||crate::owned_dialog::active(window,app);
                let _=down.update(app,|this,cx|{
                    // Recover a lost release before examining this new press.
                    let retired=this.comparison.divider_press_id().is_some_and(|id|this.comparison.finish_divider_press(id));
                    let mut armed=false;
                    if hit&&!blocked&&!this.notifications.open&&this.mode==WorkbenchMode::Library{
                        if let (Some(left),Some(right))=(left,right){
                            armed=this.comparison.begin_divider_press(left,right,point[0],total_center);
                        }
                    }
                    if armed{
                        // Only the exact measured band and live pair receive
                        // pointer ownership. No pane focus or selection.
                        window.prevent_default();cx.stop_propagation();
                    }
                    if armed||retired{cx.notify();}
                });
            });
            let motion=weak.clone();
            window.on_mouse_event(move|event:&gpui::MouseMoveEvent,phase,_,app|{
                if !phase.capture()||!motion.read_with(app,|this,_|this.comparison.divider_pressed()).unwrap_or(false){return;}
                let _=motion.update(app,|this,cx|{
                    if let Some(id)=this.comparison.divider_press_id(){
                        if event.dragging(){this.comparison.drag_pressed_divider(f32::from(event.position.x));}
                        else{this.comparison.finish_divider_press(id);}
                        // This move belonged to the held divider, never to
                        // a PDF, rendered publication or raw-source selection.
                        cx.stop_propagation();cx.notify();
                    }
                });
            });
            window.on_mouse_event(move|event:&gpui::MouseUpEvent,phase,_,app|{
                if !phase.capture()||event.button!=MouseButton::Left
                    ||!weak.read_with(app,|this,_|this.comparison.divider_pressed()).unwrap_or(false){return;}
                let _=weak.update(app,|this,cx|{
                    if let Some(id)=this.comparison.divider_press_id(){
                        this.comparison.drag_pressed_divider(f32::from(event.position.x));
                        // We never armed GPUI's on_drag or a click, so there
                        // is no native pending-down cleanup to allow through.
                        // Consume release before any document callback runs.
                        this.comparison.finish_divider_press(id);
                        cx.stop_propagation();cx.notify();
                    }
                });
            });
        }).absolute().top_0().left_0().size_full();
        div().relative().size_full().min_w_0().min_h_0().flex().overflow_hidden()
            .child(capture)
            .child(self.render_comparison_pane(PaneId::Left,layout.left,cx))
            .child(div().flex_shrink_0().w(px(layout.divider)).h_full())
            .child(self.render_comparison_pane(PaneId::Right,layout.right,cx))
            .child(divider)
            .into_any_element()
    }
}
