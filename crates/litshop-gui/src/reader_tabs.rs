//! Lightweight native tabs: inactive tabs retain cursor/source identity, not
//! PDF bitmaps or live media decoders. Every activation revalidates immutable
//! version and runs the same native viewer path as ordinary attachment opening.
use super::*;
#[path = "reader_tab_actions.rs"]
mod actions;
#[path = "reader_tab_transition.rs"]
mod transition;
use actions::CloseScope;
use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;
/// A 20px line box with 20% vertical padding; all tab titles stay fixed.
pub(super) const TAB_HEIGHT: f32 = 24.;
const TAB_WIDTH: f32 = 200.;
const TAB_LINE_HEIGHT: f32 = 20.;
const TAB_FLARE: f32 = 6.;

/// The filled surface closes for the tessellator only. The separate stroke
/// never closes across the bottom, and both lower sides curve *outwards*
/// tangent to the header/page seam. A single contour is painted for a reader
/// transition, not one animated background per tab.
fn paint_tab_shape(bounds: gpui::Bounds<gpui::Pixels>, left: f32, right: f32,
                   surface: u32, window: &mut Window) {
    let top=f32::from(bounds.top())+0.5;
    let bottom=f32::from(bounds.bottom());
    let radius=5.;
    let left=left+TAB_FLARE+0.5;
    let right=right-TAB_FLARE-0.5;
    if right-left<radius*2. || bottom-top<TAB_FLARE+radius ||
        right+TAB_FLARE<f32::from(bounds.left()) || left-TAB_FLARE>f32::from(bounds.right()) {return;}
    let trace=|path:&mut gpui::PathBuilder,seam:f32| {
        let point=|x:f32,y:f32|gpui::point(px(x),px(y));
        path.move_to(point(left-TAB_FLARE,seam));
        path.curve_to(point(left,seam-TAB_FLARE),point(left,seam));
        path.line_to(point(left,top+radius));
        path.curve_to(point(left+radius,top),point(left,top));
        path.line_to(point(right-radius,top));
        path.curve_to(point(right,top+radius),point(right,top));
        path.line_to(point(right,seam-TAB_FLARE));
        path.curve_to(point(right+TAB_FLARE,seam),point(right,seam));
    };
    window.with_content_mask(Some(gpui::ContentMask{bounds}), |window| {
        let mut fill=gpui::PathBuilder::fill();
        trace(&mut fill,bottom);fill.close();
        if let Ok(path)=fill.build(){window.paint_path(path,rgb(surface));}
        let mut border=gpui::PathBuilder::stroke(px(1.));
        trace(&mut border,bottom-0.5);
        if let Ok(path)=border.build(){window.paint_path(path,rgb(design_system::LINE));}
    });
}

/// Fixed library entrance retains its existing position and action. It uses
/// the same seam geometry, without animating across independent history/
/// scrollbar controls (reader-to-reader uses the one moving shape below).
pub(super) fn library_tab_background() -> gpui::Canvas<()> {
    gpui::canvas(|_,_,_|(),|bounds,_,window,_| {
        paint_tab_shape(bounds,f32::from(bounds.left()),f32::from(bounds.right()),0xF7F7F7,window);
    }).absolute().left_0().right_0().bottom_0().h(px(TAB_HEIGHT))
}
fn reader_tab_surface(location:&Location)->u32 {
    match location.cursor {
        Cursor::Pdf{..}=>0xF7F7F7, // native PDF toolbar
        Cursor::Publication{epub:false,..}=>design_system::SURFACE,
        _=>design_system::APP_BG,
    }
}
const MAX_TABS: usize = 32;
const MAX_HISTORY: usize = 128;
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Cursor {
    Pdf {
        delta: Option<String>,
        page: u32,
        zoom: u32,
        fit: bool,
        offset_milli:u16,
    },
    Publication {
        epub: bool,
        streamed:bool,
        chapter: u32,
        offset: usize,
        fragment: Option<String>,
    },
    Media {
        time_ms: u64,
    },
}
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    pub unit: String,
    pub attachment: String,
    pub version: u64,
    pub title: String,
    pub cursor: Cursor,
}
impl Location {
    pub fn key(&self) -> String {
        let mode = match &self.cursor {
            Cursor::Pdf { delta, .. } => format!("pdf:{}", delta.as_deref().unwrap_or("original")),
            Cursor::Publication { epub, .. } => format!("publication:{epub}"),
            Cursor::Media { .. } => "media".into(),
        };
        format!("{}:{}:{}:{mode}", self.unit, self.attachment, self.version)
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum HistoryMode {
    Normal,
    Back,
    Forward,
}
#[derive(Default)]
pub struct Tabs {
    pub items: Vec<Location>,
    pub active: Option<String>,
    strip_scroll: gpui::ScrollHandle,
    transition: Rc<RefCell<transition::Transition>>,
    back: Vec<Location>,
    forward: Vec<Location>,
    pending_previous: Option<Location>,
    pending_mode: Option<HistoryMode>,
    pub pending_location: Option<Location>,
    pub(super) pending_memory:Option<crate::reader_view_memory::Memory>,
    // Native host projections cannot survive a close/reopen ABA, even
    // when the reopened attachment has the same logical Location key.
    host_generation:u64,
}
impl Tabs {
    pub(super) fn host_generation(&self)->u64{self.host_generation}
    fn bump_host_generation(&mut self){self.host_generation=self.host_generation.saturating_add(1);}
    pub(super) fn reveal_editable_text(&self){self.strip_scroll.scroll_to_item(self.items.len());}
    pub(super) fn contains_location(&self,location:&Location)->bool{
        let key=location.key();self.items.iter().any(|item|item.key()==key)
    }
    /// Count actual open literature, not attachment tabs, history or library rows.
    pub(super) fn open_literature_count(&self) -> usize {
        self.items.iter().map(|location| location.unit.as_str())
            .collect::<std::collections::BTreeSet<_>>().len()
    }

    /// An accepted background open may temporarily remove the old reader
    /// while its tab remains registered. Hold its contour until the new
    /// real tab commits (or the open aborts), rather than flash an empty bar.
    fn visual_index(&self, order:&[String])->Option<usize> {
        if let Some(active)=&self.active {
            return order.iter().position(|key|key==active);
        }
        if self.pending_mode.is_some() {
            let key=self.pending_previous.as_ref()?.key();
            return order.iter().position(|candidate|candidate==&key);
        }
        None
    }
    fn record(&mut self, location: Location) {
        let key = location.key();
        if let Some(existing) = self.items.iter_mut().find(|v| v.key() == key) {
            *existing = location.clone();
        } else {
            if self.items.len() >= MAX_TABS {
                return;
            }
            self.items.push(location.clone());
        }
        self.active = Some(key);
        self.bump_host_generation();
    }
    fn commit(&mut self, location: Location) {
        let old = self.pending_previous.take().filter(|r| r != &location);
        match self.pending_mode.take().unwrap_or(HistoryMode::Normal) {
            HistoryMode::Normal => {
                if let Some(old) = old {
                    self.back.push(old);
                    self.forward.clear();
                }
            }
            HistoryMode::Back => {
                self.back.pop();
                if let Some(old) = old {
                    self.forward.push(old);
                }
            }
            HistoryMode::Forward => {
                self.forward.pop();
                if let Some(old) = old {
                    self.back.push(old);
                }
            }
        }
        if self.back.len() > MAX_HISTORY {
            self.back.remove(0);
        }
        if self.forward.len() > MAX_HISTORY {
            self.forward.remove(0);
        }
        self.pending_location = None;
        self.pending_memory = None;
        self.record(location);
        if let Some(index) = self.items.iter().position(|t| self.active.as_deref() == Some(t.key().as_str())) {
            self.strip_scroll.scroll_to_item(index);
        }
    }
    pub(super) fn stage_default_previous(&mut self,previous:Option<Location>){self.pending_previous=previous;self.pending_mode=Some(HistoryMode::Normal);self.bump_host_generation();}
    pub fn abort(&mut self) {
        self.bump_host_generation();
        self.pending_previous = None;
        self.pending_mode = None;
        self.pending_location = None;
        self.pending_memory = None;
    }
}
impl Workbench {
    pub fn current_location(&self) -> Option<Location> {
        if let Some(r)=self.reader.as_ref(){
            let visible=if r.viewport_source.is_some(){(r.list.logical_scroll_top().item_ix as u32+1).min(r.pages)}else{r.page};
            let fraction=(f32::from(r.list.logical_scroll_top().offset_in_item)/r.page_size(visible).1.max(1.)).clamp(0.,1.);
            let title=self.item.as_ref().filter(|m|m.id==r.source.unit_id).map(|m|m.title.clone()).unwrap_or_else(||r.source.display_name.clone());
            return Some(Location {
                unit: r.source.unit_id.clone(),
                attachment: r.source.attachment_id.clone(),
                version: r.source.attachment_version,
                title,
                cursor: Cursor::Pdf {
                    delta: r.source.delta_id.clone(),
                    page: visible,
                    zoom: r.zoom_percent,
                    fit: r.auto_fit,
                    offset_milli:(fraction*1000.).round() as u16,
                },
            });
        }
        if let Some(p) = self.publication.as_ref() {
            return Some(Location {
                unit: p.unit_id.clone(),
                attachment: p.attachment_id.clone(),
                version: p.version,
                title: p.name.clone(),
                cursor: Cursor::Publication {
                    epub: p.epub,streamed:p.is_streamed(),
                    chapter: p.page,
                    offset: p.offset,
                    fragment: p.current_fragment(),
                },
            });
        }
        self.media.as_ref().map(|m| m.location())
    }
    pub fn remember_reader_tab(&mut self) {
        self.remember_literature_view();
        if let Some(location) = self.current_location() {
            self.tabs.record(location);
        }
    }
    pub fn prepare_reader_open(&mut self, unit: &str, attachment: &str, part: &str) -> Result<()> {
        // Enforce a bounded cursor table. Never silently evict a user's tab.
        let existing = self
            .tabs
            .items
            .iter()
            .any(|t| t.unit == unit && t.attachment == attachment && t.key().ends_with(part));
        anyhow::ensure!(
            self.tabs.items.len() < MAX_TABS || existing,
            "阅读标签已达 32 个，请先关闭一个标签"
        );
        // Actual ordinary document opening (e.g. from an attachment in
        // the global inspector) exits compare. Comparison opens never use
        // this primary reader/tab-history path.
        self.remember_reader_tab();
        self.comparison.clear();
        if self.tabs.pending_mode.is_none() {
            self.tabs.pending_previous = self.current_location();
            self.tabs.pending_mode = Some(HistoryMode::Normal);
        }
        Ok(())
    }
    pub fn finish_reader_open(&mut self) {
        if let (Some(memory),Some(p))=(self.tabs.pending_memory.as_ref(),self.publication.as_ref()){
            if let Some(scroll)=memory.publication_scroll(p){self.publication_viewport.restore_memory_scroll(p,scroll);}
        }
        if let Some(mut loc) = self.current_location() {
            if let Some(pending) = self.tabs.pending_location.as_ref() {
                if let (Cursor::Media { time_ms }, Cursor::Media { time_ms: expected }) =
                    (&mut loc.cursor, &pending.cursor)
                {
                    if *time_ms == 0 {
                        *time_ms = *expected;
                    }
                }
            }
            self.tabs.commit(loc);
            self.cancel_literature_default();
            self.remember_literature_view();
        }
    }
    pub fn close_active_view(&mut self) {
        self.cancel_literature_default();
        self.remember_reader_tab();
        self.editable_text.deactivate();
        self.comparison.clear();
        self.library_results=None;
        self.pdf_index_reset_review = None;
        self.reader_assistant.clear();
        self.reader = None;
        self.publication = None;
        self.search_source = None;
        self.media = None;
        self.tabs.active = None;
        // Management/detail pages do not overwrite the last reading cursor.
        // A close/reopen also retires the exact native host generation.
        self.tabs.bump_host_generation();
    }
    pub fn navigate_location(&mut self, location: Location, cx: &mut Context<Self>) -> Result<()> {
        self.navigate_location_inner(location,None,cx)
    }
    pub(super) fn navigate_location_host_checked(&mut self,location:Location,host:crate::native_reader_host::ReaderSourceWitness,cx:&mut Context<Self>)->Result<()>{
        self.navigate_location_inner(location,Some(host),cx)
    }
    fn navigate_location_inner(&mut self,location:Location,host:Option<crate::native_reader_host::ReaderSourceWitness>,cx:&mut Context<Self>)->Result<()>{
        anyhow::ensure!(self.guard_switch(cx), "先处理当前草稿或后台任务");
        let m = self.lib()?.load(&location.unit)?;
        let attach = m
            .attachments
            .iter()
            .find(|a| a.id == location.attachment && a.version == location.version)
            .context("阅读标签绑定的原始附件版本不存在；不会替换为其他版本")?;
        if let Cursor::Pdf {
            delta: Some(id), ..
        } = &location.cursor
        {
            anyhow::ensure!(
                m.deltas.iter().any(|d| &d.id == id
                    && d.attachment_id == attach.id
                    && d.attachment_version == attach.version),
                "显示修订不存在或不属于原件版本"
            );
        }
        if let Some(witness)=host.as_ref(){
            let delta=match &location.cursor{Cursor::Pdf{delta,..}=>delta.as_deref(),Cursor::Publication{..}=>None,
                Cursor::Media{..}=>anyhow::bail!("Native host media admission unavailable")};
            witness.verify(&m,attach,delta)?;
        }
        self.remember_reader_tab();
        self.tabs.pending_previous = self.current_location();
        self.tabs.pending_mode.get_or_insert(HistoryMode::Normal);
        self.tabs.pending_location = Some(location.clone());
        self.tabs.bump_host_generation();
        self.services.open = false;
        self.organization.management = false;
        if host.is_some(){self.select_loaded(m)?;}else{self.select(location.unit.clone())?;}
        let result = match (location.cursor.clone(),host) {
            (Cursor::Pdf { delta,page,.. },Some(witness))=>self.open_pdf_host_checked(location.attachment,delta,page,witness,cx),
            (Cursor::Publication {epub,chapter,..},Some(witness))=>self.open_publication_host_checked(location.attachment,location.title,epub,chapter,witness,cx),
            (Cursor::Media{..},Some(_))=>Err(anyhow!("Native host media admission unavailable")),
            (Cursor::Pdf { delta, page, .. },None) => self.open_pdf(location.attachment, delta, page, cx),
            (Cursor::Publication { epub, chapter, .. },None) => {
                self.open_publication_at(location.attachment, location.title, epub, chapter, cx)
            }
            (Cursor::Media { .. },None) => self.open_media(location.attachment, location.title, cx),
        };
        if result.is_err() {
            self.tabs.abort()
        }
        result
    }
    pub fn tab_history(&mut self, back: bool, cx: &mut Context<Self>) -> Result<()> {
        let loc = if back {
            self.tabs.back.last()
        } else {
            self.tabs.forward.last()
        }
        .cloned()
        .context("没有此方向的阅读历史")?;
        self.tabs.pending_mode = Some(if back {
            HistoryMode::Back
        } else {
            HistoryMode::Forward
        });
        let res = self.navigate_location(loc, cx);
        if res.is_err() {
            self.tabs.abort()
        }
        res
    }
    pub(super) fn close_reader_tabs_from_host(&mut self,key:&str,scope:crate::native_reader_host::ReaderHostCloseScope,
        witnesses:&std::collections::BTreeMap<String,crate::native_reader_host::ReaderSourceWitness>,cx:&mut Context<Self>)->Result<()>{
        use crate::native_reader_host::ReaderHostCloseScope as S;
        let scope=match scope{S::This=>CloseScope::This,S::Others=>CloseScope::Others,S::All=>CloseScope::All,S::Left=>CloseScope::Left,S::Right=>CloseScope::Right};
        self.close_reader_tabs_inner(key,scope,Some(witnesses),cx)
    }
    fn close_reader_tabs(&mut self,key:&str,scope:CloseScope,cx:&mut Context<Self>)->Result<()>{
        self.close_reader_tabs_inner(key,scope,None,cx)
    }
    fn close_reader_tabs_inner(&mut self,key:&str,scope:CloseScope,host:Option<&std::collections::BTreeMap<String,crate::native_reader_host::ReaderSourceWitness>>,cx:&mut Context<Self>)->Result<()>{
        let Some(clicked) = self.tabs.items.iter().position(|t| t.key() == key) else {
            return Ok(()); // A stale menu cannot close a different tab.
        };
        let text_index=self.tabs.items.len();
        if !scope.enabled(clicked,text_index+usize::from(self.editable_text.has_tab())) { return Ok(()); }
        let closes_text=self.editable_text.has_tab()&&scope.includes(clicked,text_index);
        if closes_text&&(self.editable_text.dirty(cx)||self.editable_text.saving()){
            self.request_close_editable_text(cx);
            // Do not retain an old close-range authority while the editor
            // is independently reviewed. Explain that a fresh range action
            // is required after saving or discarding this tab.
            anyhow::bail!("{}",i18n::text("reader.text.close-range-first"));
        }
        anyhow::ensure!(self.tabs.pending_mode.is_none() && self.tabs.pending_location.is_none(),
            "正在打开附件，请稍后关闭标签");
        let active_index=self.tabs.items.iter().position(|t|self.tabs.active.as_deref()==Some(t.key().as_str()));
        let closes_active=active_index.is_some_and(|i|scope.includes(clicked,i));
        // After closing the visible tab, prefer its next surviving neighbor,
        // then the previous one. Closing all still returns to the library.
        let replacement=if closes_active{
            let old=active_index.unwrap_or(clicked);
            self.tabs.items.iter().enumerate().skip(old+1).find(|(i,_)|!scope.includes(clicked,*i))
                .or_else(||self.tabs.items.iter().enumerate().take(old).rev().find(|(i,_)|!scope.includes(clicked,*i)))
                .map(|(_,location)|location.clone())
        }else{None};
        // A native-host close may reopen the surviving neighbour only
        // from its exact reviewed supported source. Verify before changing
        // any tabs; ordinary native close keeps its existing path.
        let replacement_host=match (host,replacement.as_ref()){
            (Some(witnesses),Some(location))=>{
                let witness=witnesses.get(&location.key()).context("Exact replacement reader unavailable")?.clone();
                let m=self.lib()?.load(&location.unit)?;
                witness.verify_location(&m,location)?;
                Some(witness)
            },
            _=>None,
        };
        if closes_active || self.comparison_open(){
            // Check once, before removing even an inactive tab in the range.
            if !self.guard_switch(cx) { return Ok(()); }
            self.comparison.clear();
            if closes_active{self.close_active_view();}
        }
        if closes_text&&!self.request_close_editable_text(cx){return Ok(());}
        let mut i = 0;
        self.tabs.items.retain(|_| {
            let keep = !scope.includes(clicked,i);
            i += 1;
            keep
        });
        self.tabs.bump_host_generation();
        if let Some(location)=replacement{
            if let Some(witness)=replacement_host{self.navigate_location_host_checked(location,witness,cx)?;}
            else{self.navigate_location(location,cx)?;}
        }
        Ok(())
    }
    pub fn cycle_reader_tab(&mut self, reverse: bool, cx: &mut Context<Self>) -> Result<()> {
        if self.comparison_open(){
            if self.comparison.any_loading(){return Ok(());}
            let key=self.comparison.focused_tab_key();
            if let Some(location)=comparison_cycle_target(&self.tabs.items,key.as_deref(),reverse){
                return self.replace_focused_comparison(location,cx);
            }
            return Ok(());
        }
        let n = self.tabs.items.len();
        if n == 0 {
            if self.editable_text.has_tab(){return self.activate_editable_text(cx);}
            return Ok(());
        }
        if self.editable_text.active(){return self.navigate_location(self.tabs.items[if reverse{n-1}else{0}].clone(),cx);}
        let i = self
            .tabs
            .active
            .as_ref()
            .and_then(|id| self.tabs.items.iter().position(|l| l.key() == *id));
        if self.editable_text.has_tab()&&(if reverse{i.is_none_or(|v|v==0)}else{i==Some(n-1)}){
            return self.activate_editable_text(cx);
        }
        let next = match i {
            None => {
                if reverse {
                    n - 1
                } else {
                    0
                }
            }
            Some(i) => {
                if reverse {
                    (i + n - 1) % n
                } else {
                    (i + 1) % n
                }
            }
        };
        self.navigate_location(self.tabs.items[next].clone(), cx)
    }
    pub(super) fn reveal_comparison_focus_tab(&self){
        if let Some(key)=self.comparison.focused_tab_key(){
            if let Some(index)=self.tabs.items.iter().position(|location|location.key()==key){
                self.tabs.strip_scroll.scroll_to_item(index);
            }
        }
    }
    pub(super) fn library_tab_selected(&self,reading:bool)->bool {
        !reading && self.tabs.visual_index(&self.tabs.items.iter().map(Location::key).collect::<Vec<_>>()).is_none()
    }
    fn open_reader_tab_context(&mut self,key:&str,position:gpui::Point<gpui::Pixels>,window:&mut Window,cx:&mut Context<Self>){
        use crate::reader_cascade_menu::{CascadeMenu,MenuItem};
        if self.mode!=WorkbenchMode::Library||self.profiles.superseded_target().is_some()||self.pending_native_review(){return;}
        let Some(index)=self.tabs.items.iter().position(|loc|loc.key()==key)else{return};
        let location=self.tabs.items[index].clone();let count=self.tabs.items.len()+usize::from(self.editable_text.has_tab());
        let root=self.root.clone();let order=self.reader_cascade_order();
        // A later owner project/tab change cannot turn the old row into an
        // operation against a different document or the new tab order.
        let binding_root=root.clone();let binding_order=order.clone();
        let current=move|this:&Workbench|this.mode==WorkbenchMode::Library&&this.root==binding_root
            &&this.profiles.superseded_target().is_none()&&!this.pending_native_review()
            &&this.reader_cascade_order()==binding_order;
        let current=std::rc::Rc::new(current);
        let mut studies=Vec::new();
        for (study,title) in self.recent_reader_studies().into_iter().take(5){
            let weak=cx.weak_entity();let doc=location.clone();let current=current.clone();
            studies.push(MenuItem::action(display_untrusted(&title,120),false,move|_,app|{
                let _=weak.update(app,|this,cx|{
                    if !current(this){return;}
                    if let Err(e)=this.link_reader_tab_to_study(&doc,&study,cx){this.report(Err(e),"");}cx.notify();
                });
            }));
        }
        if !studies.is_empty(){studies.push(MenuItem::separator());}
        let weak=cx.weak_entity();let doc=location.clone();let more_current=current.clone();
        studies.push(MenuItem::action(i18n::text("reader.tabs.more"),false,move|window,app|{
            let _=weak.update(app,|this,cx|{
                if !more_current(this){return;}
                if let Err(e)=this.add_reader_tab_to_research(&doc,window,cx){this.report(Err(e),"");}cx.notify();
            });
        }));
        let mut items=vec![MenuItem::submenu(i18n::text("reader.tabs.link-research"),false,studies),MenuItem::separator()];
        // Explicit owner choice only. The encoding host performs the real
        // exact-source decode and remembers it only after accepting the view.
        if let Some(choices)=crate::reader_encoding::encoding_choices(&location){
            let mut encodings=Vec::with_capacity(choices.len());
            for &encoding in choices{
                let weak=cx.weak_entity();let doc=location.clone();let current=current.clone();
                encodings.push(MenuItem::action(encoding.label(),false,move|_,app|{
                    let _=weak.update(app,|this,cx|{
                        if !current(this){return;}
                        if let Err(e)=this.reopen_reader_with_encoding(doc.clone(),encoding,cx){this.report(Err(e),"");}
                        cx.notify();
                    });
                }));
            }
            if !encodings.is_empty(){
                items.push(MenuItem::submenu(i18n::text("reader.encoding.reopen"),false,encodings));
                items.push(MenuItem::separator());
            }
        }
        let compare_eligible=crate::reader_comparison::supports(&location)
            &&(self.comparison_open()||self.current_location().as_ref().is_some_and(crate::reader_comparison::supports));
        if compare_eligible{
            let weak=cx.weak_entity();let doc=location.clone();let current=current.clone();
            items.push(MenuItem::action(i18n::text("reader.compare.open"),false,move|_,app|{
                let _=weak.update(app,|this,cx|{
                    if !current(this){return;}
                    if let Err(e)=this.open_reader_comparison(doc.clone(),cx){this.report(Err(e),"");}cx.notify();
                });
            }));
            items.push(MenuItem::separator());
        }
        for (scope,label) in CloseScope::MENU{
            if scope==CloseScope::Others{items.push(MenuItem::separator());}
            let weak=cx.weak_entity();let key=key.to_owned();let current=current.clone();
            items.push(MenuItem::action(i18n::text(label),!scope.enabled(index,count),move|_,app|{
                let _=weak.update(app,|this,cx|{
                    if !current(this){return;}
                    if let Err(e)=this.close_reader_tabs(&key,scope,cx){this.report(Err(e),"");}cx.notify();
                });
            }));
        }
        if let Some(old)=self.reader_cascade_menu.take(){old.update(cx,|menu,cx|menu.dismiss(window,cx));}
        self.reader_cascade_menu=Some(CascadeMenu::open(root,key.to_owned(),order,items,position,window,cx));cx.notify();
    }
    fn open_editable_text_tab_context(&mut self,tab:uuid::Uuid,position:gpui::Point<gpui::Pixels>,window:&mut Window,cx:&mut Context<Self>){
        use crate::reader_cascade_menu::{CascadeMenu,MenuItem,editable_menu_key};
        if self.mode!=WorkbenchMode::Library||self.profiles.superseded_target().is_some()||self.pending_native_review()
            ||self.editable_text.stamp()!=Some(tab){return;}
        let root=self.root.clone();let order=self.reader_cascade_order();
        let binding_root=root.clone();let binding_order=order.clone();
        let current=std::rc::Rc::new(move|this:&Workbench|
            this.mode==WorkbenchMode::Library&&this.root==binding_root
            &&this.profiles.superseded_target().is_none()&&!this.pending_native_review()
            &&this.reader_cascade_order()==binding_order&&this.editable_text.stamp()==Some(tab));
        // The actual editor owns codec eligibility and a source/revision
        // witness. Dirty or saving drafts cannot change encoding. Every
        // child callback rechecks this same editor identity and the host
        // revalidates the opaque encoding witness before any decode/write.
        let choices=self.editable_text_encoding_choices(tab,cx);
        let mut encodings=Vec::new();
        if let Some((stamp,choices))=choices{
            for &encoding in choices{
                let weak=cx.weak_entity();let stamp=stamp.clone();let current=current.clone();
                encodings.push(MenuItem::action(encoding.label(),false,move|window,app|{
                    let _=weak.update(app,|this,cx|{
                        if !current(this){return;}
                        if let Err(e)=this.change_text_encoding(&stamp,encoding,window,cx){this.report(Err(e),"");}
                        cx.notify();
                    });
                }));
            }
        }
        let disabled=encodings.is_empty();
        let weak=cx.weak_entity();
        let items=vec![
            MenuItem::submenu(i18n::text("reader.encoding.reopen"),disabled,encodings),
            MenuItem::separator(),
            // Preserve the editor's existing guarded close/discard dialog.
            MenuItem::action(i18n::text("reader.text.close"),false,move|_,app|{
                let _=weak.update(app,|this,cx|{
                    if current(this){this.request_close_editable_text(cx);cx.notify();}
                });
            }),
        ];
        if let Some(old)=self.reader_cascade_menu.take(){old.update(cx,|menu,cx|menu.dismiss(window,cx));}
        self.reader_cascade_menu=Some(CascadeMenu::open(root,editable_menu_key(tab),order,items,position,window,cx));cx.notify();
    }
    pub fn render_reader_tabs(&self, cx: &mut Context<Self>) -> Option<Div> {
        use crate::design_system as ds;
        use gpui_component::scroll::{Scrollbar, ScrollbarShow};
        let order=self.tabs.items.iter().map(Location::key).collect::<Vec<_>>();
        let target=if self.editable_text.active(){None}else if self.comparison_open(){
            match self.comparison.focused_tab_key(){
                Some(key)=>order.iter().position(|candidate|candidate==&key),
                // Initial comparison has not installed either pane yet. The
                // retained primary is the last genuinely selected reader.
                None=>self.tabs.visual_index(&order),
            }
        }else{self.tabs.visual_index(&order)};
        self.tabs.transition.borrow_mut().retarget(&order,target);
        if self.tabs.items.is_empty()&&!self.editable_text.has_tab() { return None; }
        let selected_surface=target.and_then(|index|self.tabs.items.get(index)).map(reader_tab_surface);
        let scroll=self.tabs.strip_scroll.clone();
        let clock=self.tabs.transition.clone();
        let contour=selected_surface.map(|surface|
            gpui::canvas(|_,_,_|(),move|bounds,_,window,_| {
                // Retained GPUI elements receive a fresh paint after the
                // native request_animation_frame invalidates their view.
                // Read the shared clock here, not a stale render-time sample.
                let Some(sample)=clock.borrow_mut().paint(Instant::now())else{return;};
                // GPUI records these unscrolled child rectangles in prepaint.
                // Sample them and the current offset during paint, after
                // any scroll-to-active or resize. Do not cache pixel x.
                let lo=sample.position.floor() as usize;
                let hi=sample.position.ceil() as usize;
                if let (Some(a),Some(b))=(scroll.bounds_for_item(lo),scroll.bounds_for_item(hi)) {
                    let t=sample.position-lo as f32;
                    let mix=|a:gpui::Pixels,b:gpui::Pixels|f32::from(a)+(f32::from(b)-f32::from(a))*t+f32::from(scroll.offset().x);
                    paint_tab_shape(bounds,mix(a.left(),b.left()),mix(a.right(),b.right()),surface,window);
                }
                if sample.moving {window.request_animation_frame();}
            }).absolute().left_0().right_0().bottom_0().h(px(TAB_HEIGHT)));
        let history = |back, id, icon| {
            ds::action(id, icon, crate::i18n::action(id), false)
                .on_click(cx.listener(move |this, _, _, cx| {
                    if let Err(e) = this.tab_history(back,cx) { this.report(Err(e),""); }
                    cx.notify();
                }))
        };
        let strip = div().id("reader-tabs-scroll").size_full().min_w_0().overflow_x_scroll()
            .track_scroll(&self.tabs.strip_scroll).flex().items_center().gap_1()
            .children(self.tabs.items.iter().enumerate().map(|(i,loc)| {
                let key = loc.key();
                let active = self.tabs.active.as_deref()==Some(&key);
                let visual = target==Some(i);
                let icon = match &loc.cursor { Cursor::Pdf{..}=>"pdf", Cursor::Publication{..}=>"book", Cursor::Media{..}=>"document" };
                let title = loc.title.clone();
                let open = loc.clone();
                // Stable per-tab parent identity retains ordinary tab behavior.
                div().id(gpui::SharedString::from(format!("reader-tab-host:{key}"))).w(px(TAB_WIDTH)).h(px(TAB_HEIGHT)).flex_shrink_0()
                    .child(div().id(("reader-tab",i)).size_full().flex().items_center().gap_1().px_3()
                        .cursor_pointer().text_sm().line_height(px(TAB_LINE_HEIGHT))
                        .text_color(rgb(if visual{ds::INK}else{ds::MUTED}))
                        .hover(|s|s.text_color(rgb(ds::INK)))
                        .child(ds::icon(icon,ds::ACCENT,14.))
                        .child(div().flex_1().min_w_0().truncate().child(display_untrusted(&title,120)))
                        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(title.clone()).build(window,cx))
                        .on_click(cx.listener(move|this,_,_,cx|{
                            if this.comparison_open()&&crate::reader_comparison::supports(&open){
                                if let Err(e)=this.replace_focused_comparison(open.clone(),cx){this.report(Err(e),"");}
                            }else if !active { if let Err(e)=this.navigate_location(open.clone(),cx){this.report(Err(e),"");} }
                            cx.notify();
                        }))
                        .on_mouse_down(gpui::MouseButton::Right,cx.listener(move|this,event:&gpui::MouseDownEvent,window,cx|{
                            this.open_reader_tab_context(&key,event.position,window,cx);
                            cx.stop_propagation();
                        })))
            }))
            .children(self.editable_text.title().zip(self.editable_text.stamp()).map(|(title,stamp)|{
                let active=self.editable_text.active();let dirty=self.editable_text.dirty(cx);
                div().id("editable-document-tab-host").relative().w(px(TAB_WIDTH)).h(px(TAB_HEIGHT)).flex_shrink_0()
                    .children(active.then(||gpui::canvas(|_,_,_|(),|bounds,_,window,_|{
                        paint_tab_shape(bounds,f32::from(bounds.left()),f32::from(bounds.right()),design_system::SURFACE,window);
                    }).absolute().left_0().right_0().bottom_0().h(px(TAB_HEIGHT))))
                    .child(div().id("editable-document-tab").size_full().flex().items_center().gap_1().px_3()
                        .cursor_pointer().text_sm().line_height(px(TAB_LINE_HEIGHT))
                        .text_color(rgb(if active{ds::INK}else{ds::MUTED}))
                        .child(ds::icon("document",ds::ACCENT,14.))
                        .child(div().flex_1().min_w_0().truncate().child(display_untrusted(&title,120)))
                        .children(dirty.then(||div().flex_shrink_0().child("*")))
                        .tooltip(move|window,cx|gpui_component::tooltip::Tooltip::new(title.clone()).build(window,cx))
                        .on_click(cx.listener(move|this,_,_,cx|{
                            if this.editable_text.stamp()==Some(stamp){let r=this.activate_editable_text(cx);if let Err(e)=r{this.report(Err(e),"");}}
                            cx.notify();
                        }))
                        .on_mouse_down(gpui::MouseButton::Right,cx.listener(move|this,event:&gpui::MouseDownEvent,window,cx|{
                            this.open_editable_text_tab_context(stamp,event.position,window,cx);cx.stop_propagation();
                        })))
            }));
        Some(div().flex().items_center().gap_1().flex_1().min_w_0().h_full()
            .children((!self.tabs.back.is_empty()).then(||history(true,"read-history-back","chevron-left")))
            .children((!self.tabs.forward.is_empty()).then(||history(false,"read-history-forward","chevron-right")))
            .child(div().flex().items_end().flex_1().min_w_0().h_full()
                .child(div().relative().group("reader-tab-strip").flex_1().min_w_0().h(px(TAB_HEIGHT)).overflow_hidden()
                .children(contour).child(strip)
                .child(div().absolute().inset_0().invisible().group_hover("reader-tab-strip",|s|s.visible())
                    .child(Scrollbar::horizontal(&self.tabs.strip_scroll).id("reader-tab-scrollbar")
                        .scrollbar_show(ScrollbarShow::Always))))))
    }

}
fn comparison_cycle_target(items:&[Location],current:Option<&str>,reverse:bool)->Option<Location>{
    let eligible=items.iter().filter(|location|crate::reader_comparison::supports(location)).collect::<Vec<_>>();
    let n=eligible.len();if n==0{return None;}
    let active=current.and_then(|key|eligible.iter().position(|location|location.key()==key));
    let next=match (active,reverse){
        (Some(i),true)=>(i+n-1)%n,(Some(i),false)=>(i+1)%n,
        (None,true)=>n-1,(None,false)=>0,
    };
    Some((*eligible[next]).clone())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn open_literature_count_tracks_unique_units_and_closed_tabs() {
        let mut tabs = Tabs::default();
        let location = |unit: &str, attachment: &str, version: u64| Location {
            unit: unit.into(), attachment: attachment.into(), version,
            title: "document".into(), cursor: Cursor::Pdf {
                delta: None, page: 1, zoom: 100, fit:false, offset_milli: 0,
            },
        };
        assert_eq!(tabs.open_literature_count(), 0);
        tabs.record(location("unit-a", "attachment-1", 1));
        assert_eq!(tabs.open_literature_count(), 1);
        tabs.record(location("unit-a", "attachment-2", 1));
        tabs.record(location("unit-a", "attachment-1", 2));
        assert_eq!(tabs.items.len(), 3);
        assert_eq!(tabs.open_literature_count(), 1);
        tabs.record(location("unit-b", "attachment-1", 1));
        assert_eq!(tabs.open_literature_count(), 2);
        // Closing one of several tabs of a unit must not remove that unit.
        let mut index = 0;
        tabs.items.retain(|_| {
            let keep = !CloseScope::This.includes(0, index);
            index += 1;
            keep
        });
        assert_eq!(tabs.open_literature_count(), 2);
        // Closing the final tabs of unit-a drops the count; history and
        // in-flight locations are intentionally not open registered tabs.
        tabs.back.push(location("closed-unit", "old", 1));
        tabs.pending_location = Some(location("pending-unit", "new", 1));
        tabs.items.retain(|tab| tab.unit != "unit-a");
        assert_eq!(tabs.open_literature_count(), 1);
        tabs.items.clear();
        assert_eq!(tabs.open_literature_count(), 0);
    }

    #[test]
    fn host_tab_generation_retires_prior_same_location_projection(){
        let mut tabs=Tabs::default();let loc=Location{unit:"u".into(),attachment:"a".into(),version:1,
            title:"document".into(),cursor:Cursor::Pdf{delta:None,page:1,zoom:100,fit:true,offset_milli:0}};
        tabs.record(loc.clone());let first=tabs.host_generation();
        tabs.record(loc.clone());assert!(tabs.host_generation()>first);
        let before=tabs.host_generation();tabs.abort();assert!(tabs.host_generation()>before);
        assert_eq!(tabs.items[0],loc);
    }
    #[test]
    fn opening_keeps_prior_visual_tab_until_actual_commit_or_abort() {
        let mut tabs=Tabs::default();
        let loc=|unit:&str|Location{unit:unit.into(),attachment:"a".into(),version:1,
            title:unit.into(),cursor:Cursor::Pdf{delta:None,page:1,zoom:100,fit:false,offset_milli:0}};
        let a=loc("a");let b=loc("b");
        tabs.record(b.clone());tabs.record(a.clone());
        let order=tabs.items.iter().map(Location::key).collect::<Vec<_>>();
        assert_eq!(tabs.visual_index(&order),Some(1));
        tabs.pending_mode=Some(HistoryMode::Normal);
        tabs.pending_previous=Some(a.clone());tabs.pending_location=Some(b.clone());
        tabs.active=None; // select_loaded closes the previous native reader
        assert_eq!(tabs.visual_index(&order),Some(1));
        tabs.commit(b.clone());
        assert_eq!(tabs.visual_index(&order),Some(0));
        tabs.pending_mode=Some(HistoryMode::Normal);tabs.pending_previous=Some(b);
        tabs.active=None;tabs.abort();
        assert_eq!(tabs.visual_index(&order),None);
    }

    #[test]
    fn comparison_keyboard_cycles_only_registered_supported_tabs_in_same_pane(){
        let location=|unit:&str,cursor:Cursor|Location{unit:unit.into(),attachment:"a".into(),version:1,title:unit.into(),cursor};
        let pdf=location("pdf",Cursor::Pdf{delta:None,page:1,zoom:100,fit:false,offset_milli:0});
        let media=location("media",Cursor::Media{time_ms:0});
        let md=location("md",Cursor::Publication{epub:false,streamed:false,chapter:1,offset:0,fragment:None});
        let html=location("html",Cursor::Publication{epub:false,streamed:false,chapter:1,offset:0,fragment:None});
        let items=vec![pdf.clone(),media,md.clone(),html.clone()];
        assert_eq!(comparison_cycle_target(&items,Some(&pdf.key()),false),Some(md.clone()));
        assert_eq!(comparison_cycle_target(&items,Some(&pdf.key()),true),Some(html));
        assert_eq!(comparison_cycle_target(&items,Some(&md.key()),true),Some(pdf.clone()));
        assert_eq!(comparison_cycle_target(&[pdf.clone()],Some(&pdf.key()),false),Some(pdf));
    }

    #[test]
    fn tab_key_binds_immutable_version_and_delta() {
        let mut l = Location {
            unit: "u".into(),
            attachment: "a".into(),
            version: 1,
            title: "file".into(),
            cursor: Cursor::Pdf {
                delta: None,
                page: 1,
                zoom: 100,
                fit:false,
                offset_milli:0,
            },
        };
        let first = l.key();
        l.cursor = Cursor::Pdf {
            delta: None,
            page: 33,
            zoom: 125,
            fit:true,
            offset_milli:450,
        };
        assert_eq!(l.key(), first);
        l.version = 2;
        assert_ne!(l.key(), first);
        l.version = 1;
        l.cursor = Cursor::Pdf {
            delta: Some("d".into()),
            page: 1,
            zoom: 100,
            fit:false,
            offset_milli:0,
        };
        assert_ne!(l.key(), first);
    }
}
